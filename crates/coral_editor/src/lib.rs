//! The command editor that replaces typing straight into zle while the shell
//! waits at its prompt: an editable buffer with undo, a shell lexer for
//! highlighting and error marks, Tab completion and history suggestions.
//!
//! Nothing here touches the UI or the PTY, so all of it is unit-tested.

pub mod buffer;
pub mod complete;
pub mod fuzzy;
pub mod lex;
pub mod predict;
pub mod suggest;
pub mod zsh_history;

pub use buffer::Buffer;
pub use lex::{CommandSet, Kind, Token};
