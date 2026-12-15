//! PTY session and threading model.
//!
//! ```text
//!  reader thread ──bytes──► VT thread (owns the Vt) ──snapshot──► UI
//!        ▲                        │ commands ◄── UI
//!        └──── PTY ◄── writer ◄───┴── keystrokes, paste, VT replies
//! ```
//!
//! The VT thread coalesces output: it drains everything pending, feeds it,
//! and publishes at most one snapshot per frame interval, so a flood of
//! output never starves the UI.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use coral_theme::TerminalColors;
use coral_vt::{GridSnapshot, MouseInput, ScreenPoint, SelectUnit, Vt};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};

/// Snapshots are published at most this often (≈120 Hz).
const FRAME_INTERVAL: Duration = Duration::from_millis(8);
/// How long the UI waits for an answer from the VT thread.
const REPLY_TIMEOUT: Duration = Duration::from_millis(500);

/// What to start and how big.
#[derive(Clone, Debug)]
pub struct SessionOptions {
    pub cols: u16,
    pub rows: u16,
    /// Program to run, as a login shell.
    pub shell: String,
    /// Extra arguments; defaults to `-l` (login shell) when empty.
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// Lines of scrollback.
    pub scrollback: usize,
    pub colors: TerminalColors,
    /// Extra environment variables.
    pub env: Vec<(String, String)>,
}

impl SessionOptions {
    pub fn new(shell: impl Into<String>, colors: TerminalColors) -> Self {
        Self {
            cols: 100,
            rows: 30,
            shell: shell.into(),
            args: Vec::new(),
            cwd: std::env::var_os("HOME").map(PathBuf::from),
            scrollback: 10_000,
            colors,
            env: Vec::new(),
        }
    }
}

enum Msg {
    Output(Vec<u8>),
    Exited,
    Resize {
        cols: u16,
        rows: u16,
        cell_w: u32,
        cell_h: u32,
    },
    Scroll(i32),
    ScrollToBottom,
    ScrollToRow(u32),
    RevealRow(u32),
    SelectStart(ScreenPoint, SelectUnit),
    SelectExtend(ScreenPoint),
    SelectAll,
    ClearSelection,
    SetColors(Box<TerminalColors>),
    CopySelection(Sender<Option<String>>),
    ScreenLines(Sender<Vec<String>>),
    Mouse(MouseInput),
}

/// Handle the UI keeps for one terminal.
pub struct Session {
    tx: Sender<Msg>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    latest: Arc<Mutex<Option<GridSnapshot>>>,
    exited: Arc<AtomicBool>,
    pid: Option<u32>,
    /// PTY master, kept open by the VT thread for the session's lifetime.
    master_fd: Option<std::os::fd::RawFd>,
}

impl Session {
    /// Spawns the shell in a PTY and starts the threads.
    ///
    /// `on_frame` is called (from the VT thread) whenever a new snapshot is
    /// ready or the shell exits; the UI uses it to schedule a repaint.
    pub fn spawn(
        opts: SessionOptions,
        on_frame: impl Fn() + Send + 'static,
    ) -> std::io::Result<Self> {
        let pty = native_pty_system();
        let pair = pty
            .openpty(PtySize {
                rows: opts.rows,
                cols: opts.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(std::io::Error::other)?;

        let mut cmd = CommandBuilder::new(&opts.shell);
        if opts.args.is_empty() {
            cmd.arg("-l");
        } else {
            cmd.args(&opts.args);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "Coral");
        cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        // Launched from Finder the locale can be missing; zsh needs UTF-8.
        if std::env::var_os("LANG").is_none() {
            cmd.env("LANG", "en_US.UTF-8");
        }
        for (k, v) in &opts.env {
            cmd.env(k, v);
        }
        if let Some(cwd) = opts.cwd.as_ref().filter(|p| p.is_dir()) {
            cmd.cwd(cwd);
        }
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(std::io::Error::other)?;
        let pid = child.process_id();
        drop(pair.slave);

        let master: Box<dyn MasterPty + Send> = pair.master;
        let master_fd = master.as_raw_fd();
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

        // Reap the child so it does not linger as a zombie.
        thread::Builder::new()
            .name("pty-child".into())
            .spawn(move || {
                let _ = child.wait();
            })?;

        // VT thread: the Vt is created and lives here.
        let vt_writer = writer.clone();
        let mouse_writer = writer.clone();
        let vt_latest = latest.clone();
        let vt_exited = exited.clone();
        thread::Builder::new().name("vt".into()).spawn(move || {
            let reply_writer = vt_writer;
            let vt = Vt::new(
                opts.cols,
                opts.rows,
                opts.scrollback,
                &opts.colors,
                Box::new(move |bytes| {
                    if let Ok(mut w) = reply_writer.lock() {
                        let _ = w.write_all(bytes);
                        let _ = w.flush();
                    }
                }),
            );
            vt_loop(vt, rx, master, vt_latest, vt_exited, on_frame, mouse_writer);
        })?;

        Ok(Self {
            tx,
            writer,
            latest,
            exited,
            pid,
            master_fd,
        })
    }

    /// Process id of the shell.
    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// The foreground job (`vim`, `node`…) and its directory, falling back
    /// to the shell itself.
    pub fn process_info(&self) -> Option<crate::ProcessInfo> {
        if self.has_exited() {
            return None;
        }
        self.master_fd
            .and_then(crate::procinfo::foreground)
            .or_else(|| self.pid.map(|p| crate::procinfo::of_pid(p as libc::pid_t)))
    }

    /// Writes raw bytes to the shell (keystrokes, encoded paste).
    pub fn write(&self, bytes: &[u8]) {
        if let Ok(mut w) = self.writer.lock() {
            let _ = w.write_all(bytes);
            let _ = w.flush();
        }
    }

    /// Writes input typed by the user: jumps back to the live area first.
    pub fn type_input(&self, bytes: &[u8]) {
        self.send(Msg::ScrollToBottom);
        self.write(bytes);
    }

    fn send(&self, msg: Msg) {
        let _ = self.tx.send(msg);
    }

    pub fn resize(&self, cols: u16, rows: u16, cell_w: u32, cell_h: u32) {
        self.send(Msg::Resize {
            cols,
            rows,
            cell_w,
            cell_h,
        });
    }

    pub fn scroll(&self, delta: i32) {
        self.send(Msg::Scroll(delta));
    }

    pub fn scroll_to_bottom(&self) {
        self.send(Msg::ScrollToBottom);
    }

    pub fn scroll_to_row(&self, row: u32) {
        self.send(Msg::ScrollToRow(row));
    }

    /// Scrolls just enough to show `row`.
    pub fn reveal_row(&self, row: u32) {
        self.send(Msg::RevealRow(row));
    }

    pub fn select_start(&self, p: ScreenPoint, unit: SelectUnit) {
        self.send(Msg::SelectStart(p, unit));
    }

    pub fn select_extend(&self, p: ScreenPoint) {
        self.send(Msg::SelectExtend(p));
    }

    /// Sends a mouse event to the program, if it asked for mouse reports.
    pub fn mouse(&self, m: MouseInput) {
        self.send(Msg::Mouse(m));
    }

    pub fn select_all(&self) {
        self.send(Msg::SelectAll);
    }

    pub fn clear_selection(&self) {
        self.send(Msg::ClearSelection);
    }

    pub fn set_colors(&self, colors: TerminalColors) {
        self.send(Msg::SetColors(Box::new(colors)));
    }

    /// Selected text, or `None` when nothing is selected.
    pub fn selection_text(&self) -> Option<String> {
        let (tx, rx) = mpsc::channel();
        self.send(Msg::CopySelection(tx));
        rx.recv_timeout(REPLY_TIMEOUT).ok().flatten()
    }

    /// Every screen row as text (for search). Index = screen row.
    pub fn screen_lines(&self) -> Vec<String> {
        let (tx, rx) = mpsc::channel();
        self.send(Msg::ScreenLines(tx));
        rx.recv_timeout(REPLY_TIMEOUT).unwrap_or_default()
    }

    /// Takes the newest snapshot, if one arrived since the last call.
    pub fn take_snapshot(&self) -> Option<GridSnapshot> {
        self.latest.lock().ok()?.take()
    }

    pub fn has_exited(&self) -> bool {
        self.exited.load(Ordering::Relaxed)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Closing the PTY sends SIGHUP; make sure the shell goes away.
        if let Some(pid) = self.pid
            && !self.has_exited()
        {
            let _ = std::process::Command::new("kill")
                .args(["-HUP", &pid.to_string()])
                .status();
        }
    }
}

fn vt_loop(
    mut vt: Vt,
    rx: Receiver<Msg>,
    master: Box<dyn MasterPty + Send>,
    latest: Arc<Mutex<Option<GridSnapshot>>>,
    exited: Arc<AtomicBool>,
    on_frame: impl Fn(),
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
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
                Msg::Output(bytes) => vt.feed(&bytes),
                Msg::Exited => {
                    exited.store(true, Ordering::Relaxed);
                    on_frame();
                }
                Msg::Resize {
                    cols,
                    rows,
                    cell_w,
                    cell_h,
                } => {
                    let _ = master.resize(PtySize {
                        rows,
                        cols,
                        pixel_width: (u32::from(cols) * cell_w).min(u16::MAX as u32) as u16,
                        pixel_height: (u32::from(rows) * cell_h).min(u16::MAX as u32) as u16,
                    });
                    vt.resize(cols, rows, cell_w, cell_h);
                }
                Msg::Scroll(delta) => vt.scroll(delta),
                Msg::ScrollToBottom => vt.scroll_to_bottom(),
                Msg::ScrollToRow(row) => vt.scroll_to_row(row),
                Msg::RevealRow(row) => vt.reveal_row(row),
                Msg::SelectStart(p, unit) => vt.select_start(p, unit),
                Msg::SelectExtend(p) => vt.select_extend(p),
                Msg::SelectAll => vt.select_all(),
                Msg::ClearSelection => vt.clear_selection(),
                Msg::SetColors(c) => vt.set_colors(&c),
                Msg::CopySelection(reply) => {
                    let _ = reply.send(vt.selection_text());
                    continue;
                }
                Msg::ScreenLines(reply) => {
                    let _ = reply.send(vt.screen_lines());
                    continue;
                }
                Msg::Mouse(m) => {
                    let bytes = vt.mouse_report(&m);
                    if !bytes.is_empty()
                        && let Ok(mut w) = writer.lock()
                    {
                        let _ = w.write_all(&bytes);
                        let _ = w.flush();
                    }
                    continue;
                }
            }
            dirty = true;
        }
        if dirty && last_publish.elapsed() >= FRAME_INTERVAL {
            let snapshot = vt.snapshot();
            if let Ok(mut slot) = latest.lock() {
                *slot = Some(snapshot);
            }
            last_publish = Instant::now();
            dirty = false;
            on_frame();
        }
    }
}
