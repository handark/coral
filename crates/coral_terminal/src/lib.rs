//! A terminal session without any UI: the shell in a PTY, the VT on its own
//! thread, and the byte encoding for keys and paste.
//!
//! The UI holds a [`Session`], sends it input and commands, and draws the
//! [`coral_vt::GridSnapshot`]s it publishes.

pub mod keys;
pub mod paste;
pub mod procinfo;
mod session;
pub mod shell_integration;

pub use procinfo::ProcessInfo;
pub use session::{Session, SessionOptions};
