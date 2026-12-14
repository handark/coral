//! Backend-neutral grid snapshot and the trait each VT backend implements.

use coral_theme::Rgb;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CellFlags {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub dim: bool,
    /// The cell holds the left half of a double-width character.
    pub wide: bool,
    /// The cell is the right half of a double-width character; draw nothing.
    pub spacer: bool,
}

/// One cell with resolved colors (inverse and palette already applied).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    /// Grapheme cluster; empty for a blank cell.
    pub text: String,
    pub fg: Rgb,
    /// `None` means the default background.
    pub bg: Option<Rgb>,
    pub flags: CellFlags,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Block,
    Bar,
    Underline,
    HollowBlock,
}

/// The visible viewport, copied out of the VT so the UI never touches it.
#[derive(Clone, Debug)]
pub struct GridSnapshot {
    pub cols: u16,
    pub rows: u16,
    /// Row-major, `rows * cols` cells.
    pub cells: Vec<Cell>,
    /// Cursor position in viewport coordinates, when visible.
    pub cursor: Option<(u16, u16)>,
    pub cursor_shape: CursorShape,
    pub title: Option<String>,
    /// Lines of scrollback above the viewport.
    pub scrollback: usize,
    /// DECCKM: arrows send `ESC O x` instead of `ESC [ x`.
    pub app_cursor: bool,
    /// When the newest byte included in this snapshot was fed.
    pub fed_at: std::time::Instant,
}

impl GridSnapshot {
    pub fn row(&self, y: u16) -> &[Cell] {
        let start = y as usize * self.cols as usize;
        &self.cells[start..start + self.cols as usize]
    }

    /// Plain text of the viewport, one line per row, trailing blanks trimmed.
    pub fn text(&self) -> String {
        (0..self.rows)
            .map(|y| {
                let line: String = self
                    .row(y)
                    .iter()
                    .filter(|c| !c.flags.spacer)
                    .map(|c| {
                        if c.text.is_empty() {
                            " "
                        } else {
                            c.text.as_str()
                        }
                    })
                    .collect();
                line.trim_end().to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Bytes the VT wants written back to the PTY (device reports, etc.).
pub type PtyWriter = Box<dyn FnMut(&[u8]) + Send>;

/// A terminal emulation backend.
///
/// Implementations live on a dedicated thread and are never shared, so they
/// do not need to be `Send` themselves; [`VtBackend::new`] runs on that thread.
pub trait VtBackend: 'static {
    /// Short name shown in the status bar and benchmark output.
    const NAME: &'static str;

    fn new(cols: u16, rows: u16, scrollback: usize, pty_writer: PtyWriter) -> Self;
    fn feed(&mut self, bytes: &[u8]);
    fn resize(&mut self, cols: u16, rows: u16, cell_width_px: u32, cell_height_px: u32);
    /// Scrolls the viewport by `delta` lines; negative goes up into history.
    fn scroll(&mut self, delta: i32);
    /// Returns the viewport to the bottom.
    fn scroll_to_bottom(&mut self);
    fn snapshot(&mut self) -> GridSnapshot;
}
