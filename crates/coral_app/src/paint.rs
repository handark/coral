//! Painting the terminal grid: backgrounds, text runs, selection, search
//! highlights, cursor, IME preedit and the scrollbar.

use coral_search::Match;
use coral_theme::{Rgb, Theme};
use coral_vt::{BlockInfo, CursorShape, GridSnapshot};
use gpui::{
    App, Bounds, Font, FontStyle, FontWeight, Hsla, Pixels, Point, Rgba, TextAlign, TextRun,
    Window, fill, point, px, size,
};

pub fn rgb(c: Rgb) -> Rgba {
    gpui::rgb(c.to_hex())
}

pub fn rgba(c: Rgb, alpha: f32) -> Rgba {
    let mut out = gpui::rgb(c.to_hex());
    out.a = alpha;
    out
}

pub fn hsla(c: Rgb) -> Hsla {
    rgb(c).into()
}

/// Text on the current search hit (dark on warning yellow).
const ON_WARNING: Rgb = Rgb::hex(0x2a210e);

/// Where the grid sits in the window; written at prepaint, read by mouse
/// handlers and the IME.
#[derive(Clone, Copy, Debug, Default)]
pub struct Layout {
    pub bounds: Bounds<Pixels>,
    pub origin: Point<Pixels>,
    pub cell_w: Pixels,
    pub cell_h: Pixels,
    pub cols: u16,
    pub rows: u16,
    pub scrollbar: Option<Scrollbar>,
}

#[derive(Clone, Copy, Debug)]
pub struct Scrollbar {
    pub track: Bounds<Pixels>,
    pub thumb: Bounds<Pixels>,
}

impl Layout {
    /// Viewport cell under `pos`, clamped to the grid; `None` when the grid
    /// has not been laid out yet.
    pub fn cell_at(&self, pos: Point<Pixels>) -> Option<(u16, i32)> {
        if self.cols == 0 || self.rows == 0 {
            return None;
        }
        let cw: f32 = self.cell_w.into();
        let ch: f32 = self.cell_h.into();
        let x: f32 = (pos.x - self.origin.x).into();
        let y: f32 = (pos.y - self.origin.y).into();
        let col = (x / cw).floor().clamp(0.0, f32::from(self.cols - 1)) as u16;
        // Rows may fall outside the viewport while dragging; callers clamp.
        let row = (y / ch).floor() as i32;
        Some((col, row))
    }

    pub fn cell_bounds(&self, col: u16, row: u16, width: u16) -> Bounds<Pixels> {
        Bounds::new(
            self.origin + point(self.cell_w * f32::from(col), self.cell_h * f32::from(row)),
            size(self.cell_w * f32::from(width.max(1)), self.cell_h),
        )
    }

    pub fn grid_bottom(&self) -> Pixels {
        self.origin.y + self.cell_h * f32::from(self.rows)
    }
}

/// Scrollbar geometry for a snapshot, or `None` when everything fits.
pub fn scrollbar_for(
    snap: &GridSnapshot,
    bounds: Bounds<Pixels>,
    inset: Pixels,
) -> Option<Scrollbar> {
    let total = snap.total_rows as f32;
    let rows = f32::from(snap.rows);
    if total <= rows {
        return None;
    }
    let width = px(6.0);
    let track = Bounds::new(
        point(bounds.right() - width - px(3.0), bounds.top() + inset),
        size(width, bounds.size.height - inset * 2.0),
    );
    let track_h: f32 = track.size.height.into();
    let thumb_h = (track_h * rows / total).max(28.0).min(track_h);
    let max_top = (total - rows).max(1.0);
    let frac = (snap.viewport_top as f32 / max_top).clamp(0.0, 1.0);
    let thumb = Bounds::new(
        point(track.left(), track.top() + px((track_h - thumb_h) * frac)),
        size(width, px(thumb_h)),
    );
    Some(Scrollbar { track, thumb })
}

/// Bundled font with the Nerd Font icons (Private Use Area).
pub const ICON_FONT: &str = "Symbols Nerd Font Mono";

/// Cell text drawn with [`ICON_FONT`]: Nerd Font and powerline glyphs live
/// in Unicode's Private Use Areas, which normal fonts leave empty.
pub fn is_icon(text: &str) -> bool {
    text.chars().next().is_some_and(
        |c| matches!(c as u32, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD),
    )
}

/// Everything drawn on top of the cells.
pub struct Overlays<'a> {
    pub matches: &'a [Match],
    pub current: Option<Match>,
    pub focused: bool,
    /// Off during the dark half of a blink.
    pub cursor_on: bool,
    pub cursor_shape_override: Option<CursorShape>,
    pub preedit: Option<&'a str>,
    pub show_scrollbar: bool,
    pub scrollbar_hot: bool,
    /// Block picked with ⌘↑/⌘↓ or a click on its bar.
    pub selected_block: Option<u64>,
    /// Block under the mouse.
    pub hovered_block: Option<u64>,
    /// The command editor at the prompt, when it is active.
    pub editor: Option<&'a crate::prompt::EditorPaint>,
    /// Background used to hide zle's leftovers under the editor; `None`
    /// with a translucent window, where painting would darken it.
    pub editor_bg: Option<Rgba>,
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    None,
    Other,
    Current,
}

#[allow(clippy::too_many_arguments)]
pub fn paint_grid(
    snap: &GridSnapshot,
    layout: &Layout,
    font: &Font,
    font_size: Pixels,
    theme: &Theme,
    ov: &Overlays,
    window: &mut Window,
    cx: &mut App,
) {
    paint_blocks(snap, layout, theme, ov, window);
    let term = theme.terminal;
    let ui = theme.ui;
    let (cell_w, cell_h) = (layout.cell_w, layout.cell_h);
    let cols = snap.cols.min(layout.cols.max(snap.cols));
    let hit_other = rgba(ui.warning, 0.28);
    let hit_current = rgb(ui.warning);
    let selection = rgb(term.selection_bg);

    // Matches visible in this viewport, as per-row spans.
    let top = snap.viewport_top;
    let visible: Vec<&Match> = ov
        .matches
        .iter()
        .filter(|m| m.row >= top && m.row < top + u32::from(snap.rows))
        .collect();

    let mut hits = vec![Hit::None; cols as usize];
    for y in 0..snap.rows {
        let row = snap.row(y);
        let screen_row = top + u32::from(y);
        hits.iter_mut().for_each(|h| *h = Hit::None);
        for m in visible.iter().filter(|m| m.row == screen_row) {
            let kind = if Some(**m) == ov.current {
                Hit::Current
            } else {
                Hit::Other
            };
            for x in m.start_col..m.end_col.min(cols) {
                hits[x as usize] = kind;
            }
        }

        // Effective background per cell, merged into runs.
        let bg_of = |x: usize| -> Option<Rgba> {
            match hits[x] {
                Hit::Current => Some(hit_current),
                _ if row[x].flags.selected => Some(selection),
                _ => row[x].bg.map(rgb),
            }
        };
        let mut x = 0usize;
        while x < cols as usize {
            let Some(bg) = bg_of(x) else {
                x += 1;
                continue;
            };
            let start = x;
            while x < cols as usize && bg_of(x) == Some(bg) {
                x += 1;
            }
            let b = layout.cell_bounds(start as u16, y, (x - start) as u16);
            window.paint_quad(fill(b, bg));
        }
        // Non-current hits are a translucent wash over whatever is below.
        let mut x = 0usize;
        while x < cols as usize {
            if hits[x] != Hit::Other {
                x += 1;
                continue;
            }
            let start = x;
            while x < cols as usize && hits[x] == Hit::Other {
                x += 1;
            }
            let b = layout.cell_bounds(start as u16, y, (x - start) as u16);
            window.paint_quad(fill(b, hit_other).corner_radii(px(2.0)));
        }

        // Text in runs of identical style. Wide glyphs are painted alone so
        // the grid stays aligned.
        let fg_of = |x: usize| -> Rgb {
            if hits[x] == Hit::Current {
                ON_WARNING
            } else {
                row[x].fg
            }
        };
        let mut x = 0usize;
        while x < cols as usize {
            let cell = &row[x];
            if cell.flags.spacer || cell.text.is_empty() || cell.text == " " {
                x += 1;
                continue;
            }
            let start = x;
            let fg = fg_of(x);
            let symbols = is_icon(&cell.text);
            let mut text = String::new();
            if cell.flags.wide {
                text.push_str(&cell.text);
                x += 1;
            } else {
                while x < cols as usize {
                    let c = &row[x];
                    let same_style = c.flags.bold == cell.flags.bold
                        && c.flags.italic == cell.flags.italic
                        && c.flags.underline == cell.flags.underline
                        && c.flags.strikethrough == cell.flags.strikethrough
                        && c.flags.dim == cell.flags.dim;
                    if c.flags.wide
                        || c.flags.spacer
                        || fg_of(x) != fg
                        || !same_style
                        || is_icon(&c.text) != symbols
                    {
                        break;
                    }
                    text.push_str(if c.text.is_empty() { " " } else { &c.text });
                    x += 1;
                }
            }
            let mut run_font = font.clone();
            if symbols {
                run_font.family = ICON_FONT.into();
            }
            if cell.flags.bold {
                run_font.weight = FontWeight::BOLD;
            }
            if cell.flags.italic {
                run_font.style = FontStyle::Italic;
            }
            let mut color = hsla(fg);
            if cell.flags.dim {
                color.a = 0.6;
            }
            let run = TextRun {
                len: text.len(),
                font: run_font,
                color,
                background_color: None,
                underline: cell.flags.underline.then_some(gpui::UnderlineStyle {
                    thickness: px(1.0),
                    color: Some(color),
                    wavy: false,
                }),
                strikethrough: cell
                    .flags
                    .strikethrough
                    .then_some(gpui::StrikethroughStyle {
                        thickness: px(1.0),
                        color: Some(color),
                    }),
            };
            let force = (!cell.flags.wide).then_some(cell_w);
            let line = window
                .text_system()
                .shape_line(text.into(), font_size, &[run], force);
            let _ = line.paint(
                layout.cell_bounds(start as u16, y, 1).origin,
                cell_h,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }

    match ov.editor {
        Some(ed) => paint_editor(ed, layout, font, font_size, theme, ov, window, cx),
        None => paint_cursor(snap, layout, font, font_size, theme, ov, window, cx),
    }

    if ov.show_scrollbar
        && let Some(sb) = layout.scrollbar
    {
        paint_scrollbar(snap, &sb, theme, ov, window);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_cursor(
    snap: &GridSnapshot,
    layout: &Layout,
    font: &Font,
    font_size: Pixels,
    theme: &Theme,
    ov: &Overlays,
    window: &mut Window,
    cx: &mut App,
) {
    let term = theme.terminal;
    let Some((cx_, cy)) = snap.cursor else { return };
    if cx_ >= snap.cols || cy >= snap.rows {
        return;
    }
    let cell = &snap.row(cy)[cx_ as usize];
    let width = if cell.flags.wide { 2 } else { 1 };
    let o = layout.cell_bounds(cx_, cy, 1).origin;
    let accent = rgb(term.cursor);

    // IME composition replaces the cursor: show the pending text, underlined.
    if let Some(text) = ov.preedit.filter(|t| !t.is_empty()) {
        let color = hsla(theme.ui.text_primary);
        let run = TextRun {
            len: text.len(),
            font: font.clone(),
            color,
            background_color: None,
            underline: Some(gpui::UnderlineStyle {
                thickness: px(1.5),
                color: Some(hsla(theme.ui.accent)),
                wavy: false,
            }),
            strikethrough: None,
        };
        let line = window
            .text_system()
            .shape_line(text.to_owned().into(), font_size, &[run], None);
        let w = line.width.max(layout.cell_w);
        window.paint_quad(fill(
            Bounds::new(o, size(w, layout.cell_h)),
            rgb(theme.ui.bg_raised),
        ));
        let _ = line.paint(o, layout.cell_h, TextAlign::Left, None, window, cx);
        return;
    }

    let bounds = layout.cell_bounds(cx_, cy, width);
    if !ov.cursor_on {
        return;
    }
    if !ov.focused {
        window.paint_quad(gpui::outline(bounds, accent, gpui::BorderStyle::Solid));
        return;
    }
    let shape = match snap.cursor_shape {
        CursorShape::Block => ov.cursor_shape_override.unwrap_or(CursorShape::Block),
        other => other,
    };
    match shape {
        CursorShape::Block => {
            window.paint_quad(fill(bounds, accent));
            if !cell.text.is_empty() && cell.text != " " {
                let run = TextRun {
                    len: cell.text.len(),
                    font: font.clone(),
                    color: hsla(term.cursor_text),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let force = (!cell.flags.wide).then_some(layout.cell_w);
                let line = window.text_system().shape_line(
                    cell.text.clone().into(),
                    font_size,
                    &[run],
                    force,
                );
                let _ = line.paint(o, layout.cell_h, TextAlign::Left, None, window, cx);
            }
        }
        CursorShape::Bar => {
            window.paint_quad(fill(Bounds::new(o, size(px(2.0), layout.cell_h)), accent))
        }
        CursorShape::Underline => window.paint_quad(fill(
            Bounds::new(
                o + point(px(0.0), layout.cell_h - px(2.0)),
                size(bounds.size.width, px(2.0)),
            ),
            accent,
        )),
        CursorShape::HollowBlock => {
            window.paint_quad(gpui::outline(bounds, accent, gpui::BorderStyle::Solid))
        }
    }
}

fn paint_scrollbar(
    snap: &GridSnapshot,
    sb: &Scrollbar,
    theme: &Theme,
    ov: &Overlays,
    window: &mut Window,
) {
    let ui = theme.ui;
    window.paint_quad(fill(sb.track, rgba(ui.text_muted, 0.08)).corner_radii(px(3.0)));
    let alpha = if ov.scrollbar_hot { 0.6 } else { 0.35 };
    window.paint_quad(fill(sb.thumb, rgba(ui.text_muted, alpha)).corner_radii(px(3.0)));

    let total = snap.total_rows.max(1) as f32;
    let track_h: f32 = sb.track.size.height.into();
    // Failed commands as red marks on the left edge of the track.
    for b in snap.blocks.iter().filter(|b| b.failed()) {
        let y = (b.prompt_row as f32 / total * track_h).min(track_h - 4.0);
        window.paint_quad(
            fill(
                Bounds::new(
                    point(sb.track.left() - px(4.0), sb.track.top() + px(y)),
                    size(px(3.0), px(4.0)),
                ),
                rgb(ui.danger),
            )
            .corner_radii(px(1.0)),
        );
    }

    // Search hits as ticks along the track, so you can see where they are.
    if ov.matches.is_empty() {
        return;
    }
    let mut last_y = f32::NEG_INFINITY;
    let mut tick = |row: u32, color: Rgba, window: &mut Window, force: bool| {
        let y = (row as f32 / total * track_h).min(track_h - 3.0);
        if !force && (y - last_y).abs() < 2.0 {
            return;
        }
        last_y = y;
        window.paint_quad(
            fill(
                Bounds::new(
                    point(sb.track.left() - px(1.0), sb.track.top() + px(y)),
                    size(sb.track.size.width + px(2.0), px(3.0)),
                ),
                color,
            )
            .corner_radii(px(1.5)),
        );
    };
    for m in ov.matches {
        tick(m.row, rgb(ui.warning), window, false);
    }
    if let Some(cur) = ov.current {
        tick(cur.row, rgb(ui.accent), window, true);
    }
}

/// Rows a block covers (screen rows, end exclusive). A running block runs to
/// the cursor; a prompt still being typed has no output and is skipped.
pub fn block_span(b: &BlockInfo, snap: &GridSnapshot) -> Option<(u32, u32)> {
    b.output_row?;
    let end = match b.end_row {
        // Wiped by the screen clear it ran (`clear`): nothing to show.
        Some(e) if e <= b.prompt_row => return None,
        Some(e) => e,
        None => snap
            .cursor
            .map_or(snap.total_rows, |(_, y)| snap.screen_row(y) + 1),
    };
    Some((b.prompt_row, end.max(b.prompt_row + 1)))
}

pub fn block_color(b: &BlockInfo, theme: &Theme) -> Rgb {
    let ui = theme.ui;
    if b.running() {
        ui.accent
    } else if b.failed() {
        ui.danger
    } else {
        ui.success
    }
}

/// The color of the outline around a selected tab, row or command.
pub fn selection_line(ui: &coral_theme::UiColors) -> gpui::Rgba {
    rgb(coral_theme::derive::selection_line(ui))
}

/// The status bar left of each command, a wash on failed output, a line
/// between commands and an outline on the selected one.
fn paint_blocks(
    snap: &GridSnapshot,
    layout: &Layout,
    theme: &Theme,
    ov: &Overlays,
    window: &mut Window,
) {
    if snap.alt_screen || snap.blocks.is_empty() {
        return;
    }
    let ui = theme.ui;
    let top = snap.viewport_top;
    let bottom = top + u32::from(snap.rows);
    let cell_h = layout.cell_h;
    let width = layout.cell_w * f32::from(snap.cols);
    let y_of = |row: u32| layout.origin.y + cell_h * (row.saturating_sub(top) as f32);

    // Lines go between blocks, never above the first one on screen.
    let mut after_block = false;
    for b in snap.blocks.iter() {
        let Some((start, end)) = block_span(b, snap) else {
            // A fresh prompt still gets the line above it.
            if after_block && b.prompt_row > top && b.prompt_row < bottom {
                paint_separator(layout, y_of(b.prompt_row), width, theme, window);
            }
            continue;
        };
        let first = !after_block;
        after_block = true;
        if end <= top || start >= bottom {
            continue;
        }
        let (vs, ve) = (start.max(top), end.min(bottom));
        let y0 = y_of(vs);
        let y1 = y_of(ve);
        let color = block_color(b, theme);
        let selected = ov.selected_block == Some(b.id);
        let hovered = ov.hovered_block == Some(b.id);

        if !first && start >= top {
            paint_separator(layout, y_of(start), width, theme, window);
        }
        // The selected block gets its own look below; its bar stays red.
        if b.failed()
            && !selected
            && let Some(o) = b.output_row
        {
            let os = o.max(top);
            if os < ve {
                window.paint_quad(fill(
                    Bounds::new(
                        point(layout.origin.x - px(4.0), y_of(os)),
                        size(width + px(8.0), y1 - y_of(os)),
                    ),
                    rgba(ui.danger, 0.06),
                ));
            }
        }
        // The bar sits in the left padding, inset from the row edges.
        let bar_w = if selected || hovered {
            px(4.0)
        } else {
            px(3.0)
        };
        let alpha = if selected || hovered { 1.0 } else { 0.7 };
        window.paint_quad(
            fill(
                Bounds::new(
                    point(layout.origin.x - px(9.0), y0 + px(2.0)),
                    size(bar_w, (y1 - y0 - px(4.0)).max(px(4.0))),
                ),
                rgba(color, alpha),
            )
            .corner_radii(px(2.0)),
        );
        if selected {
            let b = Bounds::new(
                point(layout.origin.x - px(4.0), y0),
                size(width + px(8.0), y1 - y0),
            );
            window.paint_quad(fill(b, rgba(ui.text_primary, 0.06)).corner_radii(px(4.0)));
            window.paint_quad(
                gpui::outline(b, selection_line(&ui), gpui::BorderStyle::Solid)
                    .corner_radii(px(4.0)),
            );
        }
    }
}

fn paint_separator(layout: &Layout, y: Pixels, width: Pixels, theme: &Theme, window: &mut Window) {
    window.paint_quad(fill(
        Bounds::new(point(layout.origin.x, y), size(width, px(1.0))),
        rgba(theme.ui.border_subtle, 0.9),
    ));
}

/// The command being typed: cleared rows, coloured text, grey suggestion,
/// red wavy underline under errors, selection and a bar cursor.
#[allow(clippy::too_many_arguments)]
fn paint_editor(
    ed: &crate::prompt::EditorPaint,
    layout: &Layout,
    font: &Font,
    font_size: Pixels,
    theme: &Theme,
    ov: &Overlays,
    window: &mut Window,
    cx: &mut App,
) {
    let ui = theme.ui;
    // Hide whatever zle drew after the prompt (right prompt, old text).
    if let Some(bg) = ov.editor_bg
        && (ed.cells.iter().any(|c| !c.ghost) || ed.rows.len() > 1)
    {
        for &(row, start) in &ed.rows {
            if start < layout.cols {
                let b = layout.cell_bounds(start, row, layout.cols - start);
                window.paint_quad(fill(b, bg));
            }
        }
    }
    let selection = rgb(theme.terminal.selection_bg);
    for c in ed.cells.iter().filter(|c| c.selected) {
        let b = layout.cell_bounds(c.col, c.row, if c.wide { 2 } else { 1 });
        window.paint_quad(fill(b, selection));
    }
    for c in &ed.cells {
        if c.text == " " && !c.error {
            continue;
        }
        let mut f = font.clone();
        if c.bold {
            f.weight = FontWeight::BOLD;
        }
        if c.italic {
            f.style = FontStyle::Italic;
        }
        let color = hsla(if c.ghost {
            coral_theme::derive::ghost_text(&ui, theme.terminal.background)
        } else {
            c.color
        });
        let run = TextRun {
            len: c.text.len(),
            font: f,
            color,
            background_color: None,
            underline: c.error.then_some(gpui::UnderlineStyle {
                thickness: px(1.0),
                color: Some(hsla(ui.danger)),
                wavy: true,
            }),
            strikethrough: None,
        };
        let force = (!c.wide).then_some(layout.cell_w);
        let line = window
            .text_system()
            .shape_line(c.text.clone().into(), font_size, &[run], force);
        let _ = line.paint(
            layout.cell_bounds(c.col, c.row, 1).origin,
            layout.cell_h,
            TextAlign::Left,
            None,
            window,
            cx,
        );
    }

    let (x, y) = ed.cursor;
    let o = layout.cell_bounds(x, y, 1).origin;
    if let Some(text) = ov.preedit.filter(|t| !t.is_empty()) {
        let run = TextRun {
            len: text.len(),
            font: font.clone(),
            color: hsla(ui.text_primary),
            background_color: None,
            underline: Some(gpui::UnderlineStyle {
                thickness: px(1.5),
                color: Some(hsla(ui.accent)),
                wavy: false,
            }),
            strikethrough: None,
        };
        let line = window
            .text_system()
            .shape_line(text.to_owned().into(), font_size, &[run], None);
        window.paint_quad(fill(
            Bounds::new(o, size(line.width.max(layout.cell_w), layout.cell_h)),
            rgb(ui.bg_raised),
        ));
        let _ = line.paint(o, layout.cell_h, TextAlign::Left, None, window, cx);
        return;
    }
    let bar = Bounds::new(o, size(px(2.0), layout.cell_h));
    if ov.focused && ov.cursor_on {
        window.paint_quad(fill(bar, rgb(theme.terminal.cursor)));
    } else if !ov.focused {
        window.paint_quad(fill(bar, rgba(theme.terminal.cursor, 0.4)));
    }
}

#[cfg(test)]
mod icon_tests {
    #[test]
    fn nerd_font_glyphs_use_the_icon_font() {
        assert!(super::is_icon("\u{e0a0}")); // powerline branch
        assert!(super::is_icon("\u{f418}")); // nf-oct-git_branch
        assert!(super::is_icon("\u{f0001}"));
        assert!(!super::is_icon("a"));
        assert!(!super::is_icon("ñ"));
        assert!(!super::is_icon("📦"));
        assert!(!super::is_icon(""));
    }
}
