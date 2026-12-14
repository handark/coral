//! Spike B: alacritty_terminal (pure Rust) behind the shared harness.

use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{
    Color, CursorShape as AlaCursor, NamedColor, Processor, Rgb as AlaRgb,
};
use coral_theme::{CORAL_DARK, Rgb};
use spike_common::grid::PtyWriter;
use spike_common::{Cell, CellFlags, CursorShape, GridSnapshot, VtBackend};

struct Size {
    cols: usize,
    lines: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// Receives terminal events on the VT thread.
#[derive(Clone)]
struct Listener {
    writer: Arc<Mutex<PtyWriter>>,
    title: Arc<Mutex<Option<String>>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        match event {
            Event::PtyWrite(s) => {
                if let Ok(mut w) = self.writer.lock() {
                    w(s.as_bytes());
                }
            }
            Event::Title(t) => *self.title.lock().unwrap() = Some(t),
            Event::ResetTitle => *self.title.lock().unwrap() = None,
            _ => {}
        }
    }
}

struct AlacrittyBackend {
    term: Term<Listener>,
    parser: Processor,
    title: Arc<Mutex<Option<String>>>,
    fed_at: std::time::Instant,
}

fn to_rgb(c: AlaRgb) -> Rgb {
    Rgb {
        r: c.r,
        g: c.g,
        b: c.b,
    }
}

impl AlacrittyBackend {
    /// Resolves a cell color using terminal overrides (OSC 4/10/11) first,
    /// then the Coral palette, then the xterm 256-color cube.
    fn resolve(&self, color: Color) -> Rgb {
        let t = CORAL_DARK.terminal;
        let overrides = self.term.colors();
        match color {
            Color::Spec(rgb) => to_rgb(rgb),
            Color::Indexed(i) => {
                overrides[i as usize].map_or_else(|| xterm_256(i, &t.ansi), to_rgb)
            }
            Color::Named(n) => {
                if let Some(c) = overrides[n] {
                    return to_rgb(c);
                }
                match n {
                    NamedColor::Foreground | NamedColor::BrightForeground => t.foreground,
                    NamedColor::Background => t.background,
                    NamedColor::Cursor => t.cursor,
                    NamedColor::DimForeground => t.ansi[8],
                    other => {
                        let idx = other as usize;
                        if idx < 16 {
                            t.ansi[idx]
                        } else if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize)
                            .contains(&idx)
                        {
                            t.ansi[idx - NamedColor::DimBlack as usize]
                        } else {
                            t.foreground
                        }
                    }
                }
            }
        }
    }
}

fn xterm_256(i: u8, ansi: &[Rgb; 16]) -> Rgb {
    match i {
        0..=15 => ansi[i as usize],
        16..=231 => {
            let i = i - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Rgb {
                r: level(i / 36),
                g: level((i / 6) % 6),
                b: level(i % 6),
            }
        }
        _ => {
            let v = 8 + (i - 232) * 10;
            Rgb { r: v, g: v, b: v }
        }
    }
}

impl VtBackend for AlacrittyBackend {
    const NAME: &'static str = "alacritty_terminal";

    fn new(cols: u16, rows: u16, scrollback: usize, pty_writer: PtyWriter) -> Self {
        let title = Arc::new(Mutex::new(None));
        let listener = Listener {
            writer: Arc::new(Mutex::new(pty_writer)),
            title: title.clone(),
        };
        let config = Config {
            scrolling_history: scrollback,
            ..Config::default()
        };
        let term = Term::new(
            config,
            &Size {
                cols: cols as usize,
                lines: rows as usize,
            },
            listener,
        );
        Self {
            term,
            parser: Processor::new(),
            title,
            fed_at: std::time::Instant::now(),
        }
    }

    fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
        self.fed_at = std::time::Instant::now();
    }

    fn resize(&mut self, cols: u16, rows: u16, _cell_w: u32, _cell_h: u32) {
        self.term.resize(Size {
            cols: cols as usize,
            lines: rows as usize,
        });
    }

    fn scroll(&mut self, delta: i32) {
        // alacritty: positive delta scrolls up into history.
        self.term.scroll_display(Scroll::Delta(-delta));
    }

    fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    fn snapshot(&mut self) -> GridSnapshot {
        let t = CORAL_DARK.terminal;
        let cols = self.term.columns() as u16;
        let rows = self.term.screen_lines() as u16;
        let mode = *self.term.mode();
        let content = self.term.renderable_content();
        let offset = content.display_offset as i32;
        let mut cells = vec![
            Cell {
                text: String::new(),
                fg: t.foreground,
                bg: None,
                flags: CellFlags::default()
            };
            cols as usize * rows as usize
        ];

        let cursor_point = content.cursor.point;
        let cursor_shape = content.cursor.shape;
        let mut resolved = Vec::new();
        for indexed in content.display_iter {
            let line = indexed.point.line.0 + offset;
            if line < 0 || line >= i32::from(rows) {
                continue;
            }
            resolved.push((line as usize, indexed.point.column.0, indexed.cell.clone()));
        }

        for (line, col, cell) in resolved {
            let mut fg = self.resolve(cell.fg);
            let mut bg = match cell.bg {
                Color::Named(NamedColor::Background) => None,
                other => Some(self.resolve(other)),
            };
            if cell.flags.contains(Flags::INVERSE) {
                let old_fg = fg;
                fg = bg.unwrap_or(t.background);
                bg = Some(old_fg);
            }
            let mut text = String::new();
            if !cell.flags.contains(Flags::HIDDEN) && cell.c != ' ' {
                text.push(cell.c);
                if let Some(extra) = cell.zerowidth() {
                    text.extend(extra);
                }
            }
            cells[line * cols as usize + col] = Cell {
                text,
                fg,
                bg,
                flags: CellFlags {
                    bold: cell.flags.contains(Flags::BOLD),
                    italic: cell.flags.contains(Flags::ITALIC),
                    underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
                    strikethrough: cell.flags.contains(Flags::STRIKEOUT),
                    dim: cell.flags.contains(Flags::DIM),
                    wide: cell.flags.contains(Flags::WIDE_CHAR),
                    spacer: cell
                        .flags
                        .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER),
                },
            };
        }

        let cursor_line = cursor_point.line.0 + offset;
        let cursor = (cursor_shape != AlaCursor::Hidden
            && mode.contains(TermMode::SHOW_CURSOR)
            && (0..i32::from(rows)).contains(&cursor_line))
        .then_some((cursor_point.column.0 as u16, cursor_line as u16));

        GridSnapshot {
            cols,
            rows,
            cells,
            cursor,
            cursor_shape: match cursor_shape {
                AlaCursor::Beam => CursorShape::Bar,
                AlaCursor::Underline => CursorShape::Underline,
                AlaCursor::HollowBlock => CursorShape::HollowBlock,
                _ => CursorShape::Block,
            },
            title: self.title.lock().unwrap().clone(),
            scrollback: self.term.grid().history_size(),
            app_cursor: mode.contains(TermMode::APP_CURSOR),
            fed_at: self.fed_at,
        }
    }
}

fn main() {
    spike_common::main::<AlacrittyBackend>();
}
