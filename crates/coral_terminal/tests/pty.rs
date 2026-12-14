//! Integration tests against a real shell in a real PTY.

use std::time::{Duration, Instant};

use coral_terminal::{Session, SessionOptions, keys, paste};
use coral_theme::CORAL_DARK;
use coral_vt::{GridSnapshot, ScreenPoint, SelectUnit};

/// zsh without any user config, with a fixed prompt.
fn zsh(cols: u16, rows: u16) -> Session {
    let mut o = SessionOptions::new("/bin/zsh", CORAL_DARK.terminal);
    o.args = vec!["-f".into(), "-i".into()];
    o.cols = cols;
    o.rows = rows;
    o.env = vec![("PS1".into(), "$ ".into()), ("PROMPT".into(), "$ ".into())];
    o.cwd = Some(std::env::temp_dir());
    Session::spawn(o, || {}).expect("spawn zsh")
}

thread_local! {
    /// Newest snapshot seen, since `take_snapshot` hands each one out once.
    static LAST: std::cell::RefCell<Option<GridSnapshot>> = const { std::cell::RefCell::new(None) };
}

/// Polls snapshots until `pred` holds, or panics after a few seconds.
fn wait_for(s: &Session, what: &str, pred: impl Fn(&GridSnapshot) -> bool) -> GridSnapshot {
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut last = LAST.with(|l| l.borrow().clone());
    while Instant::now() < deadline {
        if let Some(snap) = s.take_snapshot() {
            last = Some(snap);
        }
        if let Some(snap) = last.as_ref().filter(|g| pred(g)) {
            LAST.with(|l| *l.borrow_mut() = Some(snap.clone()));
            return snap.clone();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!(
        "timed out waiting for {what}; screen was:\n{}",
        last.map(|s| s.text()).unwrap_or_default()
    );
}

fn run(s: &Session, line: &str) {
    s.type_input(line.as_bytes());
    s.type_input(b"\r");
}

#[test]
fn runs_a_command_and_shows_output() {
    let s = zsh(60, 10);
    wait_for(&s, "prompt", |g| g.text().contains("$"));
    run(&s, "echo coral-$((40+2))");
    let snap = wait_for(&s, "output", |g| g.text().contains("coral-42"));
    assert!(snap.cursor.is_some());
}

#[test]
fn reports_terminal_identity_to_programs() {
    let s = zsh(60, 10);
    wait_for(&s, "prompt", |g| g.text().contains("$"));
    run(&s, "echo \"$TERM|$COLORTERM|$TERM_PROGRAM\"");
    wait_for(&s, "env", |g| {
        g.text().contains("xterm-256color|truecolor|Coral")
    });
}

#[test]
fn resize_reaches_the_program() {
    let s = zsh(60, 10);
    wait_for(&s, "prompt", |g| g.text().contains("$"));
    s.resize(77, 13, 8, 16);
    wait_for(&s, "resized grid", |g| g.cols == 77 && g.rows == 13);
    run(&s, "stty size");
    wait_for(&s, "stty", |g| g.text().contains("13 77"));
}

#[test]
fn scrollback_selection_and_search_text() {
    let s = zsh(40, 8);
    wait_for(&s, "prompt", |g| g.text().contains("$"));
    run(&s, "for i in {1..60}; do echo fila-$i; done");
    let snap = wait_for(&s, "loop", |g| g.text().contains("fila-60"));
    assert!(snap.total_rows > 60);

    let lines = s.screen_lines();
    let row = lines
        .iter()
        .position(|l| l == "fila-7")
        .expect("fila-7 in history") as u32;

    s.select_start(ScreenPoint::new(row, 0), SelectUnit::Line);
    assert_eq!(s.selection_text().as_deref(), Some("fila-7"));
    s.clear_selection();
    assert_eq!(s.selection_text(), None);

    s.scroll_to_row(row);
    wait_for(&s, "scrolled to row", |g| {
        g.viewport_top == row && g.text().starts_with("fila-7")
    });
    // Typing returns to the live area.
    s.type_input(b" ");
    wait_for(&s, "back at bottom", |g| g.at_bottom());
}

#[test]
fn bracketed_paste_is_data_not_commands() {
    let s = zsh(60, 10);
    wait_for(&s, "prompt", |g| g.text().contains("$"));
    // zsh -f has bracketed paste on in its line editor.
    let snap = wait_for(&s, "bracketed mode", |g| g.bracketed_paste);
    assert!(snap.bracketed_paste);
    s.write(&paste::encode("echo pegado\necho segunda", true));
    // The newline did not run anything yet: nothing printed "pegado" alone.
    std::thread::sleep(Duration::from_millis(300));
    let text = wait_for(&s, "pasted text", |g| g.text().contains("echo segunda")).text();
    assert!(!text.lines().any(|l| l.trim() == "pegado"));
    s.type_input(b"\r");
    wait_for(&s, "both ran", |g| {
        let t = g.text();
        t.lines().any(|l| l.trim() == "pegado") && t.lines().any(|l| l.trim() == "segunda")
    });
}

#[test]
fn ctrl_c_interrupts() {
    let s = zsh(60, 10);
    wait_for(&s, "prompt", |g| g.text().contains("$"));
    run(&s, "sleep 30; echo no-deberia");
    std::thread::sleep(Duration::from_millis(200));
    let ctrl_c = keys::encode(
        "c",
        None,
        keys::Mods {
            ctrl: true,
            ..keys::Mods::NONE
        },
        false,
    )
    .unwrap();
    s.write(&ctrl_c);
    run(&s, "echo despues");
    let snap = wait_for(&s, "after interrupt", |g| {
        g.text().lines().any(|l| l.trim() == "despues")
    });
    assert!(!snap.text().lines().any(|l| l.trim() == "no-deberia"));
}

#[test]
fn reports_foreground_process_and_cwd() {
    let s = zsh(60, 10);
    wait_for(&s, "prompt", |g| g.text().contains("$"));
    let dir = std::env::temp_dir().join(format!("coral-cwd-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    run(&s, &format!("cd '{}'", dir.display()));
    let want = dir.canonicalize().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let info = s.process_info().expect("process info");
        if info.name == "zsh" && info.cwd.as_deref() == Some(want.as_path()) {
            break;
        }
        assert!(Instant::now() < deadline, "got {info:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    run(&s, "sleep 5");
    let deadline = Instant::now() + Duration::from_secs(5);
    while s.process_info().map(|i| i.name) != Some("sleep".into()) {
        assert!(Instant::now() < deadline, "sleep never became foreground");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn exit_is_reported() {
    let s = zsh(60, 10);
    wait_for(&s, "prompt", |g| g.text().contains("$"));
    run(&s, "exit");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !s.has_exited() {
        assert!(Instant::now() < deadline, "shell did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Starts the user's real login shell and prints the first screen. Run by
/// hand: `script/cargo test -p coral_terminal --test pty -- --ignored --nocapture`.
#[test]
#[ignore]
fn login_shell_first_screen() {
    let mut o = SessionOptions::new(
        std::env::var("SHELL").unwrap_or("/bin/zsh".into()),
        CORAL_DARK.terminal,
    );
    o.cols = 100;
    o.rows = 10;
    let s = Session::spawn(o, || {}).unwrap();
    std::thread::sleep(Duration::from_secs(4));
    let snap = wait_for(&s, "anything", |_| true);
    println!("---\n{}\n---", snap.text());
}
