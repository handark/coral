//! Plain data the UI draws from. No libghostty types leak out of this crate.

use std::time::Instant;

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
    /// Inside the current mouse selection.
    pub selected: bool,
}

/// One cell with resolved colors (palette and inverse already applied).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    /// Grapheme cluster; empty for a blank cell.
    pub text: String,
    pub fg: Rgb,
    /// `None` means the default background.
    pub bg: Option<Rgb>,
    pub flags: CellFlags,
}

impl Cell {
    pub fn blank(fg: Rgb) -> Self {
        Self {
            text: String::new(),
            fg,
            bg: None,
            flags: CellFlags::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Block,
    Bar,
    Underline,
    HollowBlock,
}

/// A cell position counted from the oldest line kept in scrollback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScreenPoint {
    /// Row; first so the derived ordering is reading order.
    pub row: u32,
    pub col: u16,
}

impl ScreenPoint {
    pub const fn new(row: u32, col: u16) -> Self {
        Self { row, col }
    }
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
    /// Working directory reported by the shell (OSC 7), if any.
    pub pwd: Option<String>,
    /// Screen row shown at the top of the viewport.
    pub viewport_top: u32,
    /// Rows in scrollback plus the active area.
    pub total_rows: u32,
    /// DECCKM: arrows send `ESC O x` instead of `ESC [ x`.
    pub app_cursor: bool,
    /// Bracketed paste mode (2004) is on.
    pub bracketed_paste: bool,
    /// The program asked for mouse reports; plain clicks go to it.
    pub mouse_tracking: bool,
    /// The alternate screen (vim, htop) is active.
    pub alt_screen: bool,
    /// When the newest byte included in this snapshot was fed.
    pub fed_at: Instant,
    /// Command blocks from shell integration, oldest first, screen rows.
    pub blocks: std::sync::Arc<Vec<crate::BlockInfo>>,
    /// What the shell integration said about the shell's commands.
    pub shell: std::sync::Arc<ShellInfo>,
}

/// The shell's PATH and the aliases, functions and builtins it knows, so the
/// editor can tell a typo from a real command.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShellInfo {
    pub path: Option<String>,
    pub names: Vec<String>,
    /// `user@host` while the prompt comes from a shell reached over ssh.
    pub remote: Option<String>,
    /// Bumped on every change.
    pub generation: u64,
}

impl GridSnapshot {
    pub fn row(&self, y: u16) -> &[Cell] {
        let start = y as usize * self.cols as usize;
        &self.cells[start..start + self.cols as usize]
    }

    /// True when the viewport shows the live area, not history.
    pub fn at_bottom(&self) -> bool {
        self.viewport_top + u32::from(self.rows) >= self.total_rows
    }

    /// Converts a viewport row to a screen row.
    pub fn screen_row(&self, viewport_row: u16) -> u32 {
        self.viewport_top + u32::from(viewport_row)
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
