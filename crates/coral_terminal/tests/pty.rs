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

/// zsh with Coral's integration and an empty user config folder.
fn zsh_integrated(cols: u16, rows: u16) -> Session {
    zsh_integrated_with(cols, rows, "PS1='$ '\n")
}

/// Same, with `zshrc` as the user's `.zshrc`.
fn zsh_integrated_with(cols: u16, rows: u16, zshrc: &str) -> Session {
    let base = std::env::temp_dir().join(format!(
        "coral-int-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let user = base.join("user");
    std::fs::create_dir_all(&user).unwrap();
    std::fs::write(user.join(".zshrc"), zshrc).unwrap();
    let mut o = SessionOptions::new("/bin/zsh", CORAL_DARK.terminal);
    o.args = vec!["-i".into()];
    o.cols = cols;
    o.rows = rows;
    o.cwd = Some(std::env::temp_dir());
    o.env = vec![("ZDOTDIR".into(), user.to_string_lossy().into_owned())];
    assert!(coral_terminal::shell_integration::apply(&mut o, &base.join("shell")).unwrap());
    Session::spawn(o, || {}).expect("spawn zsh")
}

#[test]
fn shell_integration_makes_blocks_with_exit_codes_and_durations() {
    let s = zsh_integrated(60, 12);
    wait_for(&s, "first prompt block", |g| !g.blocks.is_empty());
    run(&s, "echo uno");
    run(&s, "false");
    run(&s, "sleep 0.3");
    let snap = wait_for(&s, "three finished commands", |g| {
        g.blocks.iter().filter(|b| b.end_row.is_some()).count() == 3
    });
    let b = &snap.blocks;
    assert_eq!(b[0].command, "echo uno");
    assert_eq!(b[0].exit, Some(0));
    assert_eq!(b[1].command, "false");
    assert_eq!(b[1].exit, Some(1));
    assert_eq!(b[2].command, "sleep 0.3");
    let d = b[2].duration.unwrap();
    assert!(
        d >= Duration::from_millis(290) && d < Duration::from_secs(3),
        "{d:?}"
    );
    // The output of `echo uno` sits between its output and end rows.
    let lines = s.screen_lines();
    let (o, e) = (
        b[0].output_row.unwrap() as usize,
        b[0].end_row.unwrap() as usize,
    );
    assert_eq!(lines[o..e].join("\n").trim(), "uno");
    // The shell reported its folder through OSC 7.
    assert!(
        b[0].cwd
            .as_deref()
            .is_some_and(|p| p.starts_with("file://"))
    );
}

#[test]
fn shell_integration_survives_multiline_and_hostile_commands() {
    let s = zsh_integrated(60, 12);
    wait_for(&s, "prompt", |g| !g.blocks.is_empty());
    // A command that prints an OSC terminator must not end our mark early.
    run(&s, "echo 'a\\a b' ; printf 'x\\n'");
    let snap = wait_for(&s, "finished", |g| {
        g.blocks.iter().any(|b| b.end_row.is_some())
    });
    assert_eq!(snap.blocks[0].command, "echo 'a\\a b' ; printf 'x\\n'");
}

#[test]
fn shell_integration_survives_prompt_frameworks_that_rebuild_ps1() {
    // Like powerlevel10k and starship: a precmd hook added after ours that
    // replaces PS1 on every prompt, with a two-line prompt.
    let zshrc = r#"
_fw_precmd() { PS1=$'%F{blue}%~%f\n%F{green}❯%f ' }
autoload -Uz add-zsh-hook
add-zsh-hook precmd _fw_precmd
"#;
    let s = zsh_integrated_with(60, 14, zshrc);
    wait_for(&s, "prompt", |g| !g.blocks.is_empty());
    run(&s, "true");
    run(&s, "(exit 3)");
    let snap = wait_for(&s, "two finished", |g| {
        g.blocks.iter().filter(|b| b.end_row.is_some()).count() == 2
    });
    assert_eq!(snap.blocks[0].exit, Some(0));
    assert_eq!(snap.blocks[1].exit, Some(3));
    assert_eq!(snap.blocks[1].command, "(exit 3)");
    // Each block starts on the first line of its two-line prompt.
    let lines = s.screen_lines();
    assert!(
        lines[snap.blocks[1].prompt_row as usize].starts_with('/'),
        "{lines:?}"
    );
}

/// Your real login shell and dotfiles with the integration on. Run by hand:
/// `script/cargo test -p coral_terminal --test pty real_config -- --ignored --nocapture`
#[test]
#[ignore]
fn real_config_blocks() {
    let mut o = SessionOptions::new(
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into()),
        CORAL_DARK.terminal,
    );
    o.cols = 100;
    o.rows = 30;
    let dir = std::env::temp_dir().join(format!("coral-real-{}", std::process::id()));
    coral_terminal::shell_integration::apply(&mut o, &dir).unwrap();
    let s = Session::spawn(o, || {}).expect("spawn");
    wait_for(&s, "prompt block", |g| !g.blocks.is_empty());
    run(&s, "ls /nope-coral");
    run(&s, "echo hola");
    let snap = wait_for(&s, "two finished", |g| {
        g.blocks.iter().filter(|b| b.end_row.is_some()).count() >= 2
    });
    println!("{}", snap.text());
    for b in snap.blocks.iter() {
        println!("{b:?}");
    }
    assert_eq!(snap.blocks[0].exit, Some(1));
    assert_eq!(snap.blocks[1].exit, Some(0));
}
