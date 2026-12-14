//! Spike A: libghostty-vt (Ghostty's terminal engine) behind the shared harness.

use coral_theme::{CORAL_DARK, Rgb};
use libghostty_vt::render::{CellIterator, CursorVisualStyle, RowIterator};
use libghostty_vt::screen::CellWide;
use libghostty_vt::style::{RgbColor, Underline};
use libghostty_vt::terminal::{Mode, ScrollViewport};
use libghostty_vt::{RenderState, Terminal, TerminalOptions};
use spike_common::grid::PtyWriter;
use spike_common::{Cell, CellFlags, CursorShape, GridSnapshot, VtBackend};

struct GhosttyBackend {
    term: Terminal<'static, 'static>,
    render: RenderState<'static>,
    rows_it: RowIterator<'static>,
    cells_it: CellIterator<'static>,
    fed_at: std::time::Instant,
}

fn to_rgb(c: RgbColor) -> Rgb {
    Rgb {
        r: c.r,
        g: c.g,
        b: c.b,
    }
}

fn to_vt(c: Rgb) -> RgbColor {
    RgbColor {
        r: c.r,
        g: c.g,
        b: c.b,
    }
}

impl VtBackend for GhosttyBackend {
    const NAME: &'static str = "libghostty-vt";

    fn new(cols: u16, rows: u16, scrollback: usize, mut pty_writer: PtyWriter) -> Self {
        // Despite the crate's docs, libghostty's `max_scrollback` is a byte
        // budget for scrollback pages, not a line count (PageList.max_size).
        // Convert lines to bytes: 8 bytes per cell plus row metadata, with
        // headroom for page rounding and styles.
        let max_scrollback = scrollback * (cols as usize * 8 + 16) * 3 / 2;
        let mut term = Terminal::new(TerminalOptions {
            cols,
            rows,
            max_scrollback,
        })
        .expect("libghostty terminal");
        let t = CORAL_DARK.terminal;
        let _ = term.set_default_fg_color(Some(to_vt(t.foreground)));
        let _ = term.set_default_bg_color(Some(to_vt(t.background)));
        let _ = term.set_default_cursor_color(Some(to_vt(t.cursor)));
        let mut palette = term.default_color_palette().expect("palette");
        for (i, c) in t.ansi.iter().enumerate() {
            palette.0[i] = to_vt(*c);
        }
        let _ = term.set_default_color_palette(Some(palette));
        let _ = term.on_pty_write(move |_term, data| pty_writer(data));
        Self {
            term,
            render: RenderState::new().expect("render state"),
            rows_it: RowIterator::new().expect("row iterator"),
            cells_it: CellIterator::new().expect("cell iterator"),
            fed_at: std::time::Instant::now(),
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.term.vt_write(bytes);
        self.fed_at = std::time::Instant::now();
    }

    fn resize(&mut self, cols: u16, rows: u16, cell_w: u32, cell_h: u32) {
        let _ = self.term.resize(cols, rows, cell_w, cell_h);
    }

    fn scroll(&mut self, delta: i32) {
        self.term
            .scroll_viewport(ScrollViewport::Delta(delta as isize));
    }

    fn scroll_to_bottom(&mut self) {
        self.term.scroll_viewport(ScrollViewport::Bottom);
    }

    fn snapshot(&mut self) -> GridSnapshot {
        let title = self.term.title().ok().map(str::to_owned);
        let app_cursor = self.term.mode(Mode::DECCKM).unwrap_or(false);
        let scrollback = self.term.scrollback_rows().unwrap_or(0);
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
            let mut cell_iter = self.cells_it.update(row).expect("cells");
            let mut in_row = 0;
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
                    },
                });
                in_row += 1;
            }
            // Pad defensively so the grid is always rows * cols.
            for _ in in_row..cols {
                cells.push(Cell {
                    text: String::new(),
                    fg: default_fg,
                    bg: None,
                    flags: CellFlags::default(),
                });
            }
            let _ = row.set_dirty(false);
        }
        cells.resize(
            cols as usize * rows as usize,
            Cell {
                text: String::new(),
                fg: default_fg,
                bg: None,
                flags: CellFlags::default(),
            },
        );

        GridSnapshot {
            cols,
            rows,
            cells,
            cursor,
            cursor_shape,
            title,
            scrollback,
            app_cursor,
            fed_at: self.fed_at,
        }
    }
}

fn main() {
    spike_common::main::<GhosttyBackend>();
}
