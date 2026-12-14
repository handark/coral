//! Phase 0 spike harness.
//!
//! Both spikes (libghostty-vt and alacritty_terminal) share everything here:
//! the PTY, the threading model, the GPUI view and the benchmark. Only the
//! [`VtBackend`] implementation differs, so the comparison is fair.

pub mod bench;
pub mod grid;
pub mod keys;
pub mod session;
pub mod view;

pub use grid::{Cell, CellFlags, CursorShape, GridSnapshot, VtBackend};

/// Entry point used by each spike binary.
///
/// `spike_x` opens a window running the login shell. `spike_x --bench`
/// prints throughput, snapshot and memory numbers as JSON instead.
pub fn main<B: VtBackend>() {
    if std::env::args().any(|a| a == "--bench") {
        bench::run::<B>();
    } else {
        view::run_app::<B>();
    }
}
