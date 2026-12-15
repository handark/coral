//! The libghostty-backed terminal.

use std::time::Instant;

use coral_theme::{Rgb, TerminalColors};
use libghostty_vt::fmt::{Format, Formatter, FormatterOptions};
use libghostty_vt::render::{CellIterator, CursorVisualStyle, RowIterator};
use libghostty_vt::screen::{CellWide, GridRef, Screen};
use libghostty_vt::selection::{FormatOptions, SelectLineOptions, SelectWordOptions, Selection};
use libghostty_vt::style::{RgbColor, Underline};
use libghostty_vt::terminal::{Mode, Point, PointCoordinate, PointSpace, ScrollViewport};
use libghostty_vt::{RenderState, Terminal, TerminalOptions};

use crate::blocks::Blocks;
use crate::grid::{Cell, CellFlags, CursorShape, GridSnapshot, ScreenPoint};
use crate::marks::MarkScanner;
use crate::mouse::{MouseInput, MouseReporter};

/// Bytes the terminal wants written back to the PTY (device reports, etc.).
pub type PtyWriter = Box<dyn FnMut(&[u8]) + Send>;

/// How a selection grows while the mouse is dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectUnit {
    Cell,
    Word,
    Line,
}

#[derive(Clone, Copy, Debug)]
struct SelectionState {
    unit: SelectUnit,
    anchor: ScreenPoint,
    head: ScreenPoint,
}

pub struct Vt {
    term: Terminal<'static, 'static>,
    render: RenderState<'static>,
    rows_it: RowIterator<'static>,
    cells_it: CellIterator<'static>,
    selection: Option<SelectionState>,
    fed_at: Instant,
    marks: MarkScanner,
    blocks: Blocks,
    /// Bumped whenever rows may move (output, resize, clear).
    epoch: u64,
    shell: std::sync::Arc<crate::grid::ShellInfo>,
    mouse: Option<MouseReporter>,
    /// The local shell's PATH and names, kept while an ssh session's shell
    /// is the one talking.
    local_shell: Option<(Option<String>, Vec<String>)>,
}

fn to_rgb(c: RgbColor) -> Rgb {
    Rgb::new(c.r, c.g, c.b)
}

fn to_vt(c: Rgb) -> RgbColor {
    RgbColor {
        r: c.r,
        g: c.g,
        b: c.b,
    }
}

fn coord(p: ScreenPoint) -> PointCoordinate {
    PointCoordinate { x: p.col, y: p.row }
}

/// libghostty's `max_scrollback` is a byte budget for scrollback pages, not a
/// line count, despite the crate docs (see ADR 0002). This converts lines to
/// bytes: 8 bytes per cell plus row metadata, with headroom for page rounding
/// and styles.
pub fn scrollback_bytes(lines: usize, cols: u16) -> usize {
    lines * (cols as usize * 8 + 16) * 3 / 2
}

impl Vt {
    /// Creates a terminal. `scrollback` is in lines.
    pub fn new(
        cols: u16,
        rows: u16,
        scrollback: usize,
        colors: &TerminalColors,
        mut pty_writer: PtyWriter,
    ) -> Self {
        // Budget the scrollback for a wide window so resizing up keeps it.
        let max_scrollback = scrollback_bytes(scrollback, cols.max(240));
        let mut term = Terminal::new(TerminalOptions {
            cols,
            rows,
            max_scrollback,
        })
        .expect("libghostty terminal");
        let _ = term.on_pty_write(move |_term, data| pty_writer(data));
        let mut vt = Self {
            term,
            render: RenderState::new().expect("render state"),
            rows_it: RowIterator::new().expect("row iterator"),
            cells_it: CellIterator::new().expect("cell iterator"),
            selection: None,
            fed_at: Instant::now(),
            marks: MarkScanner::new(),
            blocks: Blocks::default(),
            epoch: 0,
            shell: Default::default(),
            mouse: MouseReporter::new(),
            local_shell: None,
        };
        vt.set_colors(colors);
        vt
    }

    /// Applies a theme's terminal colors. Programs that set their own colors
    /// with OSC 4/10/11 keep them.
    pub fn set_colors(&mut self, colors: &TerminalColors) {
        let _ = self
            .term
            .set_default_fg_color(Some(to_vt(colors.foreground)));
        let _ = self
            .term
            .set_default_bg_color(Some(to_vt(colors.background)));
        let _ = self
            .term
            .set_default_cursor_color(Some(to_vt(colors.cursor)));
        if let Ok(mut palette) = self.term.default_color_palette() {
            for (i, c) in colors.ansi.iter().enumerate() {
                palette.0[i] = to_vt(*c);
            }
            let _ = self.term.set_default_color_palette(Some(palette));
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        // Feed up to each shell mark (and each screen wipe), then note
        // where the cursor is.
        let mut events: Vec<(usize, Option<crate::marks::Mark>)> = self
            .marks
            .scan(bytes)
            .into_iter()
            .map(|(end, m)| (end, Some(m)))
            .collect();
        events.extend(screen_wipes(bytes).map(|end| (end, None)));
        events.sort_by_key(|(end, _)| *end);
        let mut start = 0;
        for (end, mark) in events {
            self.term.vt_write(&bytes[start..end]);
            start = end;
            let alternate = matches!(self.term.active_screen(), Ok(Screen::Alternate));
            let Some(mark) = mark else {
                // `clear` and Ctrl+L erase the screen in place: drop the
                // blocks whose rows were wiped, so no bars are left behind.
                if !alternate {
                    self.blocks.screen_cleared(&self.term);
                }
                continue;
            };
            if let crate::marks::Mark::Meta(key, value) = &mark {
                let mut info = (*self.shell).clone();
                match key.as_str() {
                    "path" => info.path = Some(value.clone()),
                    "names" => info.names = value.split(' ').map(str::to_owned).collect(),
                    "remote" => {
                        let remote = Some(value.clone()).filter(|v| !v.is_empty());
                        if remote != info.remote {
                            // Keep the local shell's commands for when the
                            // ssh session ends: it only resends them when
                            // they change.
                            if info.remote.is_none() {
                                self.local_shell = Some((info.path.clone(), info.names.clone()));
                            } else if remote.is_none()
                                && let Some((path, names)) = self.local_shell.take()
                            {
                                info.path = path;
                                info.names = names;
                            }
                            info.remote = remote;
                        }
                    }
                    _ => {}
                }
                if info != *self.shell {
                    info.generation += 1;
                    self.shell = std::sync::Arc::new(info);
                }
            }
            if alternate {
                continue;
            }
            let pwd = self
                .term
                .pwd()
                .ok()
                .filter(|p| !p.is_empty())
                .map(str::to_owned);
            self.blocks.apply(mark, &self.term, pwd);
        }
        self.term.vt_write(&bytes[start..]);
        self.fed_at = Instant::now();
        self.epoch += 1;
    }

    /// Every command block still in history, oldest first.
    pub fn blocks(&mut self) -> std::sync::Arc<Vec<crate::BlockInfo>> {
        self.blocks.infos(self.epoch)
    }

    /// Clears the screen and history, like ⌘K.
    /// Encodes a mouse event for the running program, in the protocol and
    /// mode it asked for. Empty when it did not ask for this kind of event.
    pub fn mouse_report(&mut self, m: &MouseInput) -> Vec<u8> {
        match self.mouse.as_mut() {
            Some(r) => r.report(&self.term, m),
            None => Vec::new(),
        }
    }

    pub fn clear_history(&mut self) {
        // ED 3 clears scrollback; ED 2 + home clears the screen.
        self.term.vt_write(b"\x1b[H\x1b[2J\x1b[3J");
        self.blocks.clear();
        self.epoch += 1;
    }

    pub fn resize(&mut self, cols: u16, rows: u16, cell_w_px: u32, cell_h_px: u32) {
        let _ = self.term.resize(cols, rows, cell_w_px, cell_h_px);
        self.epoch += 1;
    }

    /// Scrolls the viewport by `delta` rows; negative goes up into history.
    pub fn scroll(&mut self, delta: i32) {
        self.term
            .scroll_viewport(ScrollViewport::Delta(delta as isize));
    }

    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_viewport(ScrollViewport::Bottom);
    }

    /// Puts `row` (a screen row) at the top of the viewport, clamped.
    pub fn scroll_to_row(&mut self, row: u32) {
        self.term.scroll_viewport(ScrollViewport::Row(row as usize));
    }

    /// Scrolls so `row` is visible, roughly centered, if it is not already.
    pub fn reveal_row(&mut self, row: u32) {
        let Ok(bar) = self.term.scrollbar() else {
            return;
        };
        let top = bar.offset as u32;
        let len = bar.len as u32;
        if row < top || row >= top + len {
            self.scroll_to_row(row.saturating_sub(len / 2));
        }
    }

    // ----- selection -------------------------------------------------------

    /// Starts a selection at `p`: a click (cell), double click (word) or
    /// triple click (line).
    pub fn select_start(&mut self, p: ScreenPoint, unit: SelectUnit) {
        self.selection = Some(SelectionState {
            unit,
            anchor: p,
            head: p,
        });
        self.apply_selection();
    }

    /// Moves the selection's free end to `p` while dragging.
    pub fn select_extend(&mut self, p: ScreenPoint) {
        if let Some(s) = &mut self.selection {
            s.head = p;
        }
        self.apply_selection();
    }

    pub fn select_all(&mut self) {
        self.selection = None;
        let term = &self.term;
        if let Ok(Some(all)) = term.select_all() {
            let _ = term.set_selection(Some(&all));
        }
    }

    pub fn clear_selection(&mut self) {
        self.selection = None;
        let _ = self.term.set_selection(None);
    }

    /// The selected text as plain text, soft wraps joined, trailing blanks
    /// trimmed (what ⌘C copies).
    pub fn selection_text(&self) -> Option<String> {
        let opts = FormatOptions::new()
            .with_emit_format(Format::Plain)
            .with_unwrap(true)
            .with_trim(true);
        let bytes = self.term.format_selection_alloc(None, opts).ok()??;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        (!text.is_empty()).then_some(text)
    }

    fn grid_ref(&self, p: ScreenPoint) -> Option<GridRef<'_>> {
        self.term.grid_ref(Point::Screen(coord(p))).ok()
    }

    fn screen_point(&self, r: &GridRef<'_>) -> Option<ScreenPoint> {
        self.term
            .point_from_grid_ref(r, PointSpace::Screen)
            .ok()
            .flatten()
            .map(|c| ScreenPoint::new(c.y, c.x))
    }

    /// The (start, end) of the unit around `p`, inclusive, in screen points.
    fn unit_bounds(&self, p: ScreenPoint, unit: SelectUnit) -> Option<(ScreenPoint, ScreenPoint)> {
        let r = self.grid_ref(p)?;
        let sel = match unit {
            SelectUnit::Cell => return Some((p, p)),
            SelectUnit::Word => self.term.select_word(SelectWordOptions::new(r)).ok()??,
            SelectUnit::Line => self.term.select_line(SelectLineOptions::new(r)).ok()??,
        };
        Some((
            self.screen_point(&sel.start())?,
            self.screen_point(&sel.end())?,
        ))
    }

    fn apply_selection(&mut self) {
        let Some(s) = self.selection else {
            let _ = self.term.set_selection(None);
            return;
        };
        let (Some(a), Some(h)) = (
            self.unit_bounds(s.anchor, s.unit),
            self.unit_bounds(s.head, s.unit),
        ) else {
            // Clicked on blank space with word/line units: fall back to cells.
            let (start, end) = (s.anchor.min(s.head), s.anchor.max(s.head));
            self.install(start, end);
            return;
        };
        let start = a.0.min(h.0);
        let end = a.1.max(h.1);
        // A plain click with no drag selects nothing.
        if s.unit == SelectUnit::Cell && s.anchor == s.head {
            let _ = self.term.set_selection(None);
            return;
        }
        self.install(start, end);
    }

    fn install(&self, start: ScreenPoint, end: ScreenPoint) {
        let (Some(a), Some(b)) = (self.grid_ref(start), self.grid_ref(end)) else {
            return;
        };
        let sel = Selection::new(a, b, false);
        let _ = self.term.set_selection(Some(&sel));
    }

    /// True while a selection is installed.
    pub fn has_selection(&self) -> bool {
        self.selection_text().is_some()
    }

    // ----- text ------------------------------------------------------------

    /// Every row of the active screen (scrollback included) as plain text,
    /// one entry per row, without joining soft wraps, so `lines[i]` is
    /// screen row `i`.
    pub fn screen_lines(&self) -> Vec<String> {
        let opts = FormatterOptions::new()
            .with_format(Format::Plain)
            .with_unwrap(false)
            .with_trim(true);
        let Ok(mut f) = Formatter::new(&self.term, opts) else {
            return Vec::new();
        };
        let Ok(bytes) = f.format_alloc(None) else {
            return Vec::new();
        };
        String::from_utf8_lossy(&bytes)
            .split('\n')
            .map(|l| l.trim_end_matches('\r').to_owned())
            .collect()
    }

    // ----- snapshot --------------------------------------------------------

    pub fn snapshot(&mut self) -> GridSnapshot {
        let title = self.term.title().ok().map(str::to_owned);
        let pwd = self
            .term
            .pwd()
            .ok()
            .filter(|p| !p.is_empty())
            .map(str::to_owned);
        let app_cursor = self.term.mode(Mode::DECCKM).unwrap_or(false);
        let bracketed_paste = self.term.mode(Mode::BRACKETED_PASTE).unwrap_or(false);
        let mouse_tracking = self.term.is_mouse_tracking().unwrap_or(false);
        let alt_screen = matches!(self.term.active_screen(), Ok(Screen::Alternate));
        let (viewport_top, total_rows) = self
            .term
            .scrollbar()
            .map(|b| (b.offset as u32, b.total as u32))
            .unwrap_or((0, 0));

        let snap = self.render.update(&self.term).expect("render update");
        let cols = snap.cols().unwrap_or(1);
        let rows = snap.rows().unwrap_or(1);
        let colors = snap.colors().expect("colors");
        let default_fg = to_rgb(colors.foreground);
        let default_bg = to_rgb(colors.background);

        let cursor = if snap.cursor_visible().unwrap_or(false) {
            snap.cursor_viewport().ok().flatten().map(|c| (c.x, c.y))
        } else {
            None
        };
        let cursor_shape = match snap.cursor_visual_style() {
            Ok(CursorVisualStyle::Bar) => CursorShape::Bar,
            Ok(CursorVisualStyle::Underline) => CursorShape::Underline,
            Ok(CursorVisualStyle::BlockHollow) => CursorShape::HollowBlock,
            _ => CursorShape::Block,
        };

        let mut cells = Vec::with_capacity(cols as usize * rows as usize);
        let mut text = String::new();
        let mut row_iter = self.rows_it.update(&snap).expect("rows");
        while let Some(row) = row_iter.next() {
            let selected = row.selection().ok().flatten().map(|s| (s.start_x, s.end_x));
            let mut cell_iter = self.cells_it.update(row).expect("cells");
            let mut x: u16 = 0;
            while let Some(cell) = cell_iter.next() {
                text.clear();
                let _ = cell.graphemes_utf8(&mut text);
                let style = cell.style().unwrap_or_default();
                let wide = cell
                    .raw_cell()
                    .and_then(|c| c.wide())
                    .unwrap_or(CellWide::Narrow);
                let mut fg = cell.fg_color().ok().flatten().map_or(default_fg, to_rgb);
                let mut bg = cell.bg_color().ok().flatten().map(to_rgb);
                if style.inverse {
                    let old_fg = fg;
                    fg = bg.unwrap_or(default_bg);
                    bg = Some(old_fg);
                }
                if style.invisible {
                    text.clear();
                }
                cells.push(Cell {
                    text: text.clone(),
                    fg,
                    bg,
                    flags: CellFlags {
                        bold: style.bold,
                        italic: style.italic,
                        underline: style.underline != Underline::None,
                        strikethrough: style.strikethrough,
                        dim: style.faint,
                        wide: wide == CellWide::Wide,
                        spacer: matches!(wide, CellWide::SpacerTail | CellWide::SpacerHead),
                        selected: selected.is_some_and(|(s, e)| x >= s && x <= e),
                    },
                });
                x += 1;
            }
            // Pad defensively so the grid is always rows * cols.
            for _ in x..cols {
                cells.push(Cell::blank(default_fg));
            }
            let _ = row.set_dirty(false);
        }
        cells.resize(cols as usize * rows as usize, Cell::blank(default_fg));

        GridSnapshot {
            cols,
            rows,
            cells,
            cursor,
            cursor_shape,
            title,
            pwd,
            viewport_top,
            total_rows,
            app_cursor,
            bracketed_paste,
            mouse_tracking,
            alt_screen,
            fed_at: self.fed_at,
            blocks: self.blocks.infos(self.epoch),
            shell: self.shell.clone(),
        }
    }
}

/// Offsets just past each "erase whole screen" (`ESC [ 2 J` / `ESC [ 3 J`).
fn screen_wipes(bytes: &[u8]) -> impl Iterator<Item = usize> + '_ {
    bytes.windows(4).enumerate().filter_map(|(i, w)| {
        (w[0] == 0x1b && w[1] == b'[' && (w[2] == b'2' || w[2] == b'3') && w[3] == b'J')
            .then_some(i + 4)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use coral_theme::CORAL_DARK;
    use std::time::Duration;

    fn vt(cols: u16, rows: u16) -> Vt {
        Vt::new(cols, rows, 1000, &CORAL_DARK.terminal, Box::new(|_| {}))
    }

    #[test]
    fn new_theme_recolors_text_already_on_screen() {
        let mut v = vt(20, 4);
        v.feed(b"\x1b[34mazul\x1b[0m normal");
        let before = v.snapshot();
        assert_eq!(before.row(0)[0].fg, CORAL_DARK.terminal.ansi[4]);
        let light = coral_theme::CORAL_LIGHT.terminal;
        v.set_colors(&light);
        let after = v.snapshot();
        assert_eq!(after.row(0)[0].fg, light.ansi[4]);
        assert_eq!(after.row(0)[6].fg, light.foreground);
    }

    #[test]
    fn local_commands_come_back_after_ssh() {
        let mut v = vt(40, 10);
        let meta = |k: &str, val: &str| format!("\x1b]7777;{k}={val}\x07");
        v.feed(meta("path", "/usr/bin").as_bytes());
        v.feed(meta("names", "gst ll").as_bytes());
        v.feed(meta("remote", "").as_bytes());
        let local = v.snapshot().shell;
        assert_eq!(local.remote, None);

        v.feed(meta("remote", "ana@srv").as_bytes());
        v.feed(meta("path", "/bin").as_bytes());
        v.feed(meta("names", "la").as_bytes());
        let remote = v.snapshot().shell;
        assert_eq!(remote.remote.as_deref(), Some("ana@srv"));
        assert_eq!(remote.names, ["la"]);

        // The local shell does not resend unchanged names: they come back.
        v.feed(meta("remote", "").as_bytes());
        let back = v.snapshot().shell;
        assert_eq!(back.remote, None);
        assert_eq!(back.names, ["gst", "ll"]);
        assert_eq!(back.path.as_deref(), Some("/usr/bin"));
        assert!(back.generation > remote.generation);
    }

    #[test]
    fn mouse_reports_follow_the_program_mode() {
        use crate::{MouseAction as A, MouseButton as B, MouseInput};
        let ev = |action, button, col, row| MouseInput {
            action,
            button,
            col,
            row,
            shift: false,
            alt: false,
            ctrl: false,
        };
        let mut t = vt(80, 24);
        // Nothing asked: nothing sent.
        assert!(
            t.mouse_report(&ev(A::Press, Some(B::Left), 2, 3))
                .is_empty()
        );
        // vim: normal tracking with SGR coordinates (1-based).
        t.feed(b"\x1b[?1000h\x1b[?1006h");
        assert_eq!(
            t.mouse_report(&ev(A::Press, Some(B::Left), 2, 3)),
            b"\x1b[<0;3;4M"
        );
        assert_eq!(
            t.mouse_report(&ev(A::Release, Some(B::Left), 2, 3)),
            b"\x1b[<0;3;4m"
        );
        assert_eq!(
            t.mouse_report(&ev(A::Press, Some(B::WheelDown), 10, 5)),
            b"\x1b[<65;11;6M"
        );
        // Motion only counts in button-event mode while a button is held.
        assert!(t.mouse_report(&ev(A::Motion, None, 4, 4)).is_empty());
        t.feed(b"\x1b[?1002h");
        t.mouse_report(&ev(A::Press, Some(B::Left), 1, 1));
        assert_eq!(
            t.mouse_report(&ev(A::Motion, Some(B::Left), 5, 1)),
            b"\x1b[<32;6;2M"
        );
        t.feed(b"\x1b[?1002l\x1b[?1000l");
        assert!(
            t.mouse_report(&ev(A::Press, Some(B::Left), 2, 3))
                .is_empty()
        );
    }

    #[test]
    fn prints_text_and_colors() {
        let mut t = vt(20, 4);
        t.feed(b"hola \x1b[31mrojo\x1b[0m");
        let s = t.snapshot();
        assert_eq!(s.text().lines().next(), Some("hola rojo"));
        let red = &s.row(0)[5];
        assert_eq!(red.text, "r");
        assert_eq!(red.fg, CORAL_DARK.terminal.ansi[1]);
        assert_eq!(s.cursor, Some((9, 0)));
    }

    #[test]
    fn scrollback_counts_and_scrolls() {
        let mut t = vt(20, 4);
        for i in 0..50 {
            t.feed(format!("linea {i}\r\n").as_bytes());
        }
        let s = t.snapshot();
        assert!(s.at_bottom());
        assert_eq!(s.total_rows, 51);
        t.scroll(-10);
        let s = t.snapshot();
        assert!(!s.at_bottom());
        assert_eq!(s.viewport_top, 37);
        t.scroll_to_row(0);
        assert_eq!(t.snapshot().text().lines().next(), Some("linea 0"));
        t.scroll_to_bottom();
        assert!(t.snapshot().at_bottom());
    }

    #[test]
    fn screen_lines_cover_scrollback_one_entry_per_row() {
        let mut t = vt(10, 3);
        // The second line wraps: it must stay two rows, not be joined.
        t.feed(b"uno\r\n0123456789abc\r\ntres\r\ncuatro");
        let lines = t.screen_lines();
        assert_eq!(&lines[..5], &["uno", "0123456789", "abc", "tres", "cuatro"]);
    }

    #[test]
    fn drag_selection_copies_text_across_rows() {
        let mut t = vt(20, 4);
        t.feed(b"primera linea\r\nsegunda linea");
        t.select_start(ScreenPoint::new(0, 8), SelectUnit::Cell);
        t.select_extend(ScreenPoint::new(1, 6));
        assert_eq!(t.selection_text().as_deref(), Some("linea\nsegunda"));
        let s = t.snapshot();
        assert!(s.row(0)[8].flags.selected);
        assert!(!s.row(0)[7].flags.selected);
        t.clear_selection();
        assert_eq!(t.selection_text(), None);
    }

    #[test]
    fn plain_click_selects_nothing() {
        let mut t = vt(20, 4);
        t.feed(b"texto");
        t.select_start(ScreenPoint::new(0, 2), SelectUnit::Cell);
        assert_eq!(t.selection_text(), None);
    }

    #[test]
    fn double_and_triple_click() {
        let mut t = vt(40, 4);
        t.feed(b"git switch feat/zoom-suave");
        t.select_start(ScreenPoint::new(0, 5), SelectUnit::Word);
        assert_eq!(t.selection_text().as_deref(), Some("switch"));
        t.select_start(ScreenPoint::new(0, 1), SelectUnit::Line);
        assert_eq!(
            t.selection_text().as_deref(),
            Some("git switch feat/zoom-suave")
        );
    }

    #[test]
    fn reports_modes() {
        let mut t = vt(20, 4);
        t.feed(b"\x1b[?2004h\x1b[?1h\x1b[?1049h");
        let s = t.snapshot();
        assert!(s.bracketed_paste);
        assert!(s.app_cursor);
        assert!(s.alt_screen);
    }

    fn run(t: &mut Vt, cmd: &str, output: &str, code: i32) {
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07");
        t.feed(format!("{cmd}\r\n\x1b]7777;cmd={cmd}\x07\x1b]133;C\x07").as_bytes());
        t.feed(output.as_bytes());
        t.feed(format!("\x1b]7777;dur_ms=1500\x07\x1b]133;D;{code}\x07").as_bytes());
    }

    #[test]
    fn clear_drops_the_blocks_it_wiped() {
        let mut t = vt(30, 8);
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]7777;cmd=ls\x07\x1b]133;C\x07a b\r\n\x1b]133;D;0\x07");
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07clear\r\n\x1b]7777;cmd=clear\x07\x1b]133;C\x07");
        assert_eq!(t.blocks().len(), 2);
        // The wipe, the end of `clear` and the next prompt in one read.
        t.feed(b"\x1b[H\x1b[2J\x1b[3J\x1b]133;D;0\x07\x1b]133;A\x07$ ");
        let blocks = t.blocks();
        assert_eq!(blocks.len(), 2, "{blocks:?}");
        assert_eq!(blocks[0].command, "clear");
        assert_eq!(blocks[0].prompt_row, blocks[1].prompt_row);
        assert_eq!(blocks[1].prompt_row, 0);
        assert_eq!(blocks[1].output_row, None);
    }

    #[test]
    fn blocks_follow_commands() {
        let mut t = vt(30, 6);
        run(&mut t, "ls", "a\r\nb\r\n", 0);
        run(&mut t, "false", "", 1);
        t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07");
        let b = t.blocks();
        assert_eq!(b.len(), 3);
        assert_eq!(b[0].command, "ls");
        assert_eq!(
            (b[0].prompt_row, b[0].output_row, b[0].end_row),
            (0, Some(1), Some(3))
        );
        assert_eq!(b[0].exit, Some(0));
        assert_eq!(b[0].duration, Some(Duration::from_millis(1500)));
        assert_eq!(b[1].command, "false");
        assert!(b[1].failed());
        assert_eq!((b[1].prompt_row, b[1].end_row), (3, Some(4)));
        assert!(b[2].command.is_empty() && b[2].output_row.is_none());
    }

    #[test]
    fn blocks_move_with_scrollback_and_redrawn_prompts_reuse_the_block() {
        let mut t = vt(30, 4);
        run(&mut t, "seq", &"x\r\n".repeat(20), 0);
        t.feed(b"\x1b]133;A\x07$ ");
        t.feed(b"\r\n\x1b]133;A\x07$ ");
        let b = t.blocks();
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].prompt_row, 0);
        assert_eq!(b[0].end_row, Some(21));
        assert_eq!(b[1].prompt_row, 22);
        t.clear_history();
        assert!(t.blocks().is_empty());
    }

    #[test]
    fn running_block_without_finish_is_closed_by_next_prompt() {
        let mut t = vt(30, 6);
        t.feed(b"\x1b]133;A\x07$ cat\r\n\x1b]133;C\x07");
        assert!(t.blocks()[0].running());
        t.feed(b"^C\r\n\x1b]133;A\x07$ ");
        let b = t.blocks();
        assert!(!b[0].running());
        assert_eq!(b[0].exit, None);
    }

    #[test]
    fn wide_characters_take_two_cells() {
        let mut t = vt(10, 2);
        t.feed("日本".as_bytes());
        let s = t.snapshot();
        assert!(s.row(0)[0].flags.wide);
        assert!(s.row(0)[1].flags.spacer);
        assert_eq!(s.cursor, Some((4, 0)));
    }
}
