//! PTY session and threading model.
//!
//! ```text
//!  reader thread ──bytes──► VT thread (owns the backend) ──snapshot──► UI
//!        ▲                        │ resize / scroll ◄── UI
//!        └──── PTY ◄── writer ◄───┴── keystrokes, paste, VT replies
//! ```
//!
//! The VT thread coalesces output: it drains everything pending, feeds it,
//! and publishes at most one snapshot per frame interval, so a flood of
//! output never starves the UI.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::grid::{GridSnapshot, VtBackend};

/// Snapshots are published at most this often (≈120 Hz).
const FRAME_INTERVAL: Duration = Duration::from_millis(8);

enum Msg {
    Output(Vec<u8>),
    Resize {
        cols: u16,
        rows: u16,
        cell_w: u32,
        cell_h: u32,
    },
    Scroll(i32),
    ScrollToBottom,
    Exited,
}

/// Handle the UI keeps for one terminal.
pub struct Session {
    tx: Sender<Msg>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    latest: Arc<Mutex<Option<GridSnapshot>>>,
    exited: Arc<AtomicBool>,
}

impl Session {
    /// Spawns the user's login shell in a PTY and starts the threads.
    ///
    /// `on_frame` is called (from the VT thread) whenever a new snapshot is
    /// ready; the UI uses it to schedule a repaint.
    pub fn spawn<B: VtBackend>(
        cols: u16,
        rows: u16,
        on_frame: impl Fn() + Send + 'static,
    ) -> std::io::Result<Self> {
        let pty = native_pty_system();
        let pair = pty
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(std::io::Error::other)?;

        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
        let mut cmd = CommandBuilder::new(&shell);
        cmd.arg("-l");
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "Coral");
        if let Ok(home) = std::env::var("HOME") {
            cmd.cwd(home);
        }
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(std::io::Error::other)?;
        drop(pair.slave);

        let master: Box<dyn MasterPty + Send> = pair.master;
        let mut reader = master.try_clone_reader().map_err(std::io::Error::other)?;
        let writer: Arc<Mutex<Box<dyn Write + Send>>> = Arc::new(Mutex::new(
            master.take_writer().map_err(std::io::Error::other)?,
        ));

        let (tx, rx) = mpsc::channel::<Msg>();
        let latest = Arc::new(Mutex::new(None));
        let exited = Arc::new(AtomicBool::new(false));

        // Reader thread: blocking reads from the PTY.
        let reader_tx = tx.clone();
        thread::Builder::new()
            .name("pty-reader".into())
            .spawn(move || {
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if reader_tx.send(Msg::Output(buf[..n].to_vec())).is_err() {
                                break;
                            }
                        }
                    }
                }
                let _ = reader_tx.send(Msg::Exited);
            })?;

        // Child watcher so the process is reaped.
        thread::Builder::new()
            .name("pty-child".into())
            .spawn(move || {
                let _ = child.wait();
            })?;

        // VT thread.
        let vt_writer = writer.clone();
        let vt_latest = latest.clone();
        let vt_exited = exited.clone();
        thread::Builder::new().name("vt".into()).spawn(move || {
            let reply_writer = vt_writer.clone();
            let backend = B::new(
                cols,
                rows,
                10_000,
                Box::new(move |bytes| {
                    if let Ok(mut w) = reply_writer.lock() {
                        let _ = w.write_all(bytes);
                        let _ = w.flush();
                    }
                }),
            );
            vt_loop(backend, rx, master, vt_latest, vt_exited, on_frame);
        })?;

        Ok(Self {
            tx,
            writer,
            latest,
            exited,
        })
    }

    pub fn write(&self, bytes: &[u8]) {
        if let Ok(mut w) = self.writer.lock() {
            let _ = w.write_all(bytes);
            let _ = w.flush();
        }
        let _ = self.tx.send(Msg::ScrollToBottom);
    }

    pub fn resize(&self, cols: u16, rows: u16, cell_w: u32, cell_h: u32) {
        let _ = self.tx.send(Msg::Resize {
            cols,
            rows,
            cell_w,
            cell_h,
        });
    }

    pub fn scroll(&self, delta: i32) {
        let _ = self.tx.send(Msg::Scroll(delta));
    }

    /// Takes the newest snapshot, if one arrived since the last call.
    pub fn take_snapshot(&self) -> Option<GridSnapshot> {
        self.latest.lock().ok()?.take()
    }

    pub fn has_exited(&self) -> bool {
        self.exited.load(Ordering::Relaxed)
    }
}

fn vt_loop<B: VtBackend>(
    mut backend: B,
    rx: Receiver<Msg>,
    master: Box<dyn MasterPty + Send>,
    latest: Arc<Mutex<Option<GridSnapshot>>>,
    exited: Arc<AtomicBool>,
    on_frame: impl Fn(),
) {
    let mut dirty = true;
    let mut last_publish = Instant::now() - FRAME_INTERVAL;
    loop {
        // Wait for work, but wake up to flush a pending frame on time.
        let timeout = if dirty {
            FRAME_INTERVAL.saturating_sub(last_publish.elapsed())
        } else {
            Duration::from_secs(3600)
        };
        let first = match rx.recv_timeout(timeout) {
            Ok(msg) => Some(msg),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        for msg in first.into_iter().chain(rx.try_iter()) {
            match msg {
                Msg::Output(bytes) => backend.feed(&bytes),
                Msg::Resize {
                    cols,
                    rows,
                    cell_w,
                    cell_h,
                } => {
                    let _ = master.resize(PtySize {
                        rows,
                        cols,
                        pixel_width: cols.saturating_mul(cell_w as u16),
                        pixel_height: rows.saturating_mul(cell_h as u16),
                    });
                    backend.resize(cols, rows, cell_w, cell_h);
                }
                Msg::Scroll(delta) => backend.scroll(delta),
                Msg::ScrollToBottom => backend.scroll_to_bottom(),
                Msg::Exited => exited.store(true, Ordering::Relaxed),
            }
            dirty = true;
        }
        if dirty && last_publish.elapsed() >= FRAME_INTERVAL {
            let snapshot = backend.snapshot();
            if let Ok(mut slot) = latest.lock() {
                *slot = Some(snapshot);
            }
            last_publish = Instant::now();
            dirty = false;
            on_frame();
        }
    }
}
