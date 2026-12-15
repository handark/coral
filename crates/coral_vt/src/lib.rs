//! Terminal emulation for Coral, on top of libghostty-vt.
//!
//! [`Vt`] owns one libghostty terminal. It is not `Send`: it lives on the
//! session's VT thread and the UI only ever sees [`GridSnapshot`]s.
//!
//! Coordinates:
//! - *viewport* rows are what is on screen right now (0 = top row shown);
//! - *screen* rows count from the oldest line kept in scrollback, so they do
//!   not move when the user scrolls. Selection and search use screen rows.

mod blocks;
mod grid;
pub mod marks;
mod mouse;
mod vt;

pub use blocks::BlockInfo;
pub use grid::{Cell, CellFlags, CursorShape, GridSnapshot, ScreenPoint, ShellInfo};
pub use mouse::{MouseAction, MouseButton, MouseInput};
pub use vt::{PtyWriter, SelectUnit, Vt, scrollback_bytes};
