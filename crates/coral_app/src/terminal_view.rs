//! One terminal pane: header, grid, find bar. Owns its shell session.

use coral_i18n::{t, thousands, tn};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use coral_config::Config;
use coral_search::{SearchOptions, SearchState};
use coral_terminal::procinfo::tildify;
use coral_terminal::{ProcessInfo, Session, SessionOptions, paste};
use coral_theme::{Rgb, Theme};
use coral_vt::{
    BlockInfo, CursorShape, GridSnapshot, MouseAction, MouseButton as VtButton, MouseInput,
    ScreenPoint, SelectUnit,
};
use futures::StreamExt;
use futures::channel::mpsc::unbounded;
use gpui::{
    App, Bounds, ClipboardItem, Context, DispatchPhase, ElementInputHandler, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, ScrollEvent, SharedString, UTF16Selection, Window,
    canvas, div, prelude::*, px,
};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::actions as act;
use crate::context_menu::Item;
use crate::favorites::{self, Draft};
use crate::history_panel::HistoryPanel;
use crate::input::{KeyMods, Route, route};
use crate::paint::{self, Layout, Overlays, rgb, rgba, selection_line};
use crate::prompt::{EditorPaint, Effect, Problem, PromptEditor};

mod assist;
mod welcome;

/// Half a blink: on for this long, then off for as long.
const BLINK: Duration = Duration::from_millis(530);
/// An unknown command is explained once typing stops for this long.
const TYPING_PAUSE: Duration = Duration::from_millis(700);

/// `/home/ana/src` → `~/src` for a remote home we can only guess from the
/// path (`/home/<user>`, `/Users/<user>`, `/root`).
fn remote_tildify(dir: &str) -> String {
    let parts: Vec<&str> = dir.splitn(4, '/').collect();
    let home_len = match parts.as_slice() {
        ["", "root", ..] => 5,
        ["", "home" | "Users", user, ..] if !user.is_empty() => 2 + parts[1].len() + user.len(),
        _ => return dir.to_owned(),
    };
    match dir.get(home_len..) {
        Some("") => "~".into(),
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => dir.to_owned(),
    }
}

/// Whether a blinking cursor shows now. It stays on for a moment after a
/// key press so it is easy to find while typing.
fn blink_on(since_typed: Duration) -> bool {
    since_typed < BLINK || (since_typed.as_millis() / BLINK.as_millis()).is_multiple_of(2)
}

/// The theme every part of the window paints with; it can change at any
/// moment (theme picker, macOS appearance).
fn theme() -> &'static Theme {
    coral_theme::current()
}
const UI_FONT: &str = ".SystemUIFont";

/// Labels of the keys that pick a row of a card. ⌥ would clash with @ and #
/// on Spanish keyboards.
const NUMBER_KEYS: [&str; 9] = ["⌃1", "⌃2", "⌃3", "⌃4", "⌃5", "⌃6", "⌃7", "⌃8", "⌃9"];

/// ⌃1 → 0, ⌃2 → 1…
fn ctrl_number(key: &str, mods: KeyMods) -> Option<usize> {
    let alone = mods.ctrl && !mods.cmd && !mods.alt && !mods.shift;
    let n: usize = key.parse().ok().filter(|_| alone)?;
    n.checked_sub(1).filter(|n| *n < NUMBER_KEYS.len())
}
/// Shell names that mean "nothing running".
const SHELLS: &[&str] = &["zsh", "bash", "fish", "sh", "-zsh", "login"];

/// A shell started on its own (`bash`, `zsh -l`), as opposed to one running
/// a script: closing it loses nothing.
fn bare_shell(command: &str) -> bool {
    let mut words = command.split_whitespace();
    let name = words.next().unwrap_or("");
    let name = name.rsplit('/').next().unwrap_or(name);
    SHELLS.contains(&name) && words.all(|w| w.starts_with('-'))
}

/// What a terminal tells its window.
pub enum TerminalEvent {
    /// The shell ended, so its pane can close.
    Exited,
    /// A right click: the menu for that spot.
    Menu(gpui::Point<Pixels>, Vec<Item>),
    /// The AI needs a key: its settings.
    ConnectAi,
    /// A command to keep as a favorite, or a favorite to change.
    Favorite(Draft),
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Selecting,
    Scrollbar {
        grab: f32,
    },
    /// A button held down inside a program that reads the mouse (vim).
    Reporting(VtButton),
}

struct FindState {
    query: String,
    case_sensitive: bool,
    /// The next typed character replaces the query (it was prefilled).
    replace_on_type: bool,
    state: SearchState,
    lines: Vec<String>,
    /// Snapshot the lines were taken from, to know when to refresh them.
    lines_fed_at: Option<Instant>,
    /// Only search these screen rows (one command's block), if set.
    scope: Option<(u32, u32, String)>,
}

/// What the sidebar and status bar show for this terminal.
#[derive(Clone, Debug, Default)]
pub struct TabInfo {
    pub title: SharedString,
    /// The shell at the prompt is on another machine (ssh).
    pub remote: bool,
    pub subtitle: SharedString,
    pub process: SharedString,
    pub running: bool,
    pub cols: u16,
    pub rows: u16,
    pub searching_lines: Option<usize>,
    pub branch: Option<SharedString>,
    /// How long the foreground program has been running.
    pub running_for: Option<Duration>,
    /// Exit code of the last command that finished (shell integration).
    pub last_exit: Option<i32>,
    /// That command, to tell apart tabs in the same folder.
    pub last_command: Option<SharedString>,
    /// The block picked with ⌘↑/⌘↓, for the status bar.
    pub selected_block: Option<BlockSummary>,
}

#[derive(Clone, Debug)]
pub struct BlockSummary {
    pub command: SharedString,
    pub exit: Option<i32>,
    pub duration: Option<Duration>,
}

pub struct TerminalView {
    session: Rc<Session>,
    /// The theme whose colors the shell has; a new one is sent on render.
    colors_for: &'static Theme,
    /// The language its longer-lived texts were made in.
    lang: coral_i18n::Lang,
    snapshot: Option<Rc<GridSnapshot>>,
    focus: FocusHandle,
    config: Rc<Config>,
    font_size: f32,
    layout: Rc<RefCell<Layout>>,
    scroll_accum: f32,
    drag: Option<Drag>,
    has_selection: bool,
    hover_scrollbar: bool,
    marked: Option<String>,
    find: Option<FindState>,
    last_query: String,
    process: Option<ProcessInfo>,
    process_checked: Instant,
    branch: Option<String>,
    running_since: Option<Instant>,
    dim: bool,
    /// This pane has the focus of a split tab.
    lead: bool,
    exited: bool,
    selected_block: Option<u64>,
    hovered_block: Option<u64>,
    /// Newest finished block already written to history.
    recorded_block: u64,
    editor: PromptEditor,
    /// Where the editor was drawn last, for clicks and the Tab menu.
    editor_paint: Option<EditorPaint>,
    /// Last place the shell left its cursor at the prompt.
    editor_anchor: (u16, u16),
    history_panel: Option<HistoryPanel>,
    assist: assist::Assist,
    /// What is underlined in red, once it is worth explaining.
    problem: Option<Problem>,
    /// Whether its note goes below the prompt (else above).
    problem_below: Option<bool>,
    _pause: Option<gpui::Task<()>>,
    _commands_task: Option<gpui::Task<()>>,
    /// Command to run as soon as the shell shows its first prompt.
    run_at_prompt: Option<String>,
    /// It waits for a prompt newer than this block.
    run_after: u64,
    /// Folders offered in a new tab.
    welcome: Vec<welcome::Folder>,
    _welcome_task: Option<gpui::Task<()>>,
    /// Last key press: the cursor stays solid while typing.
    typed_at: std::time::Instant,
    _blink: Option<gpui::Task<()>>,
    _frames: gpui::Task<()>,
    _ticker: gpui::Task<()>,
}

impl EventEmitter<TerminalEvent> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TerminalView {
    pub fn new(
        config: Rc<Config>,
        cwd: Option<std::path::PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tx, mut rx) = unbounded::<()>();
        let pending = Arc::new(AtomicBool::new(false));
        let pending_vt = pending.clone();

        let mut opts = SessionOptions::new(config.shell(), theme().terminal);
        opts.scrollback = config.terminal.scrollback;
        if let Some(cwd) = cwd.filter(|p| p.is_dir()) {
            opts.cwd = Some(cwd);
        }
        if config.terminal.shell_integration {
            let dir = coral_terminal::shell_integration::default_dir();
            if let Err(e) = coral_terminal::shell_integration::apply(&mut opts, &dir) {
                eprintln!("{}", t!("log.integration", error = e));
            }
            if !config.terminal.ssh_integration {
                opts.env.push(("CORAL_SSH".into(), "0".into()));
            }
        }
        let start_dir = opts
            .cwd
            .clone()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| "/".into());
        let session = Session::spawn(opts, move || {
            // One wake-up in flight at a time; the UI takes the newest frame.
            if !pending_vt.swap(true, Ordering::AcqRel) {
                let _ = tx.unbounded_send(());
            }
        })
        .expect("failed to start the shell");

        let frames = cx.spawn(async move |this, cx| {
            while rx.next().await.is_some() {
                pending.store(false, Ordering::Release);
                if this.update(cx, |v, cx| v.check_exit(cx)).is_err() {
                    break;
                }
            }
        });

        // Panes in background tabs are never drawn, so keep their process,
        // folder and exit state fresh here for the sidebar.
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |v, cx| v.tick(cx)).is_err() {
                    break;
                }
            }
        });

        // A blinking cursor redraws twice a second, and only then.
        let blink = config.cursor.blink.then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(BLINK).await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            })
        });

        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let font_size = config.font.size;
        Self {
            session: Rc::new(session),
            colors_for: theme(),
            lang: coral_i18n::current(),
            snapshot: None,
            focus,
            config,
            font_size,
            layout: Rc::default(),
            scroll_accum: 0.0,
            drag: None,
            has_selection: false,
            hover_scrollbar: false,
            marked: None,
            find: None,
            last_query: String::new(),
            process: None,
            process_checked: Instant::now() - Duration::from_secs(1),
            branch: None,
            running_since: None,
            dim: false,
            lead: false,
            exited: false,
            selected_block: None,
            hovered_block: None,
            recorded_block: 0,
            editor: PromptEditor::new(start_dir),
            editor_paint: None,
            editor_anchor: (0, 0),
            history_panel: None,
            assist: assist::Assist::default(),
            problem: None,
            problem_below: None,
            _pause: None,
            _commands_task: None,
            run_at_prompt: None,
            run_after: 0,
            welcome: Vec::new(),
            _welcome_task: None,
            typed_at: std::time::Instant::now(),
            _blink: blink,
            _frames: frames,
            _ticker: ticker,
        }
    }

    pub fn set_config(&mut self, config: Rc<Config>, cx: &mut Context<Self>) {
        if config.font.size != self.config.font.size {
            self.font_size = config.font.size;
        }
        self.config = config;
        if self.lang != coral_i18n::current() {
            self.lang = coral_i18n::current();
            self.assist.translate();
        }
        cx.notify();
    }

    pub fn tab_info(&self) -> TabInfo {
        let snap = self.snapshot.as_deref();
        let process = self.process.as_ref();
        let name = process.map(|p| p.name.clone()).unwrap_or_default();
        let running = !name.is_empty() && !SHELLS.contains(&name.as_str());
        let cwd = process.and_then(|p| p.cwd.as_deref());
        let folder = match cwd.map(tildify) {
            Some(t) if t != "~" => cwd
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or(t),
            _ => "~".into(),
        };
        // Idle shells get the folder name (prompts often set a long
        // user@host title); a running program may name itself via OSC.
        let title = if running {
            snap.and_then(|s| s.title.clone())
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| name.clone())
        } else {
            folder.clone()
        };
        let path = cwd.map(tildify).unwrap_or_else(|| "~".into());
        let subtitle = if running {
            format!("{name} · {path}")
        } else {
            path
        };
        // Over ssh the local process is always `ssh`: name the host, and
        // count as running only while a remote command runs.
        let remote = snap.and_then(|s| s.shell.remote.clone());
        let mut process_name = name.clone();
        let mut branch = self.branch.clone().map(Into::into);
        let (title, subtitle, running, running_for) = match (&remote, &self.editor.remote) {
            (Some(host), Some((_, dir))) => {
                let at_prompt = self.editing();
                let dir = remote_tildify(dir);
                let sub = if at_prompt {
                    dir
                } else {
                    let cmd = snap
                        .and_then(|s| s.blocks.last())
                        .map(|b| b.command.split_whitespace().next().unwrap_or("").to_owned())
                        .unwrap_or_default();
                    process_name = cmd.clone();
                    format!("{cmd} · {dir}")
                };
                // The branch would be the local folder's.
                branch = None;
                (host.clone(), sub, !at_prompt, None)
            }
            _ => (
                title,
                subtitle,
                running,
                self.running_since.map(|t| t.elapsed()),
            ),
        };
        TabInfo {
            title: title.into(),
            subtitle: subtitle.into(),
            remote: remote.is_some(),
            process: if process_name.is_empty() {
                "zsh".into()
            } else {
                process_name.into()
            },
            running,
            cols: snap.map_or(0, |s| s.cols),
            rows: snap.map_or(0, |s| s.rows),
            searching_lines: self.find.as_ref().map(|f| f.lines.len()),
            branch,
            running_for,
            last_exit: snap.and_then(|s| {
                s.blocks
                    .iter()
                    .rev()
                    .find(|b| b.end_row.is_some())
                    .and_then(|b| b.exit)
            }),
            last_command: snap.and_then(|s| {
                s.blocks
                    .iter()
                    .rev()
                    .find(|b| b.end_row.is_some() && !b.command.trim().is_empty())
                    .map(|b| assist::one_line(b.command.trim(), 60).into())
            }),
            selected_block: self.selected().map(|b| BlockSummary {
                command: b.command.clone().into(),
                exit: b.exit,
                duration: b.duration,
            }),
        }
    }

    fn cwd_label(&self) -> String {
        self.process
            .as_ref()
            .and_then(|p| p.cwd.as_deref())
            .map(tildify)
            .unwrap_or_else(|| "~".into())
    }

    // ---- keyboard -------------------------------------------------------

    /// A key was pressed: the cursor stays solid, and the notes that wait
    /// for a pause get a repaint when it comes.
    fn typed(&mut self, cx: &mut Context<Self>) {
        self.typed_at = std::time::Instant::now();
        self._pause = self.editing().then(|| {
            cx.spawn(async move |this, cx| {
                let wait = TYPING_PAUSE + Duration::from_millis(20);
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
        });
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.typed(cx);
        self.pull_snapshot();
        self.sync_editor(cx);
        let ks = &ev.keystroke;
        let m = ks.modifiers;
        let mods = KeyMods {
            ctrl: m.control,
            alt: m.alt,
            shift: m.shift,
            cmd: m.platform,
        };
        if self.history_panel.is_some() {
            if self.history_key(&ks.key, mods, cx) {
                cx.stop_propagation();
            }
            return;
        }
        if self.find.is_none() && self.editing() {
            if self.editor_key(&ks.key, mods, cx) {
                cx.stop_propagation();
            }
            return;
        }
        if self.find.is_some() && !m.platform {
            if self.find_key(&ks.key, m.shift, m.alt, cx) {
                cx.stop_propagation();
            }
            return;
        }
        if ks.key == "escape" && self.selected_block.take().is_some() {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let app_cursor = self.snapshot.as_ref().is_some_and(|s| s.app_cursor);
        match route(
            &ks.key,
            ks.key_char.as_deref(),
            mods,
            app_cursor,
            self.config.terminal.option_as_meta,
        ) {
            Route::Send(bytes) => {
                self.send_input(&bytes);
                cx.stop_propagation();
            }
            Route::Text | Route::Ignore => {}
        }
    }

    /// Bytes typed by the user: drop any selection and go back to the live area.
    fn send_input(&mut self, bytes: &[u8]) {
        self.selected_block = None;
        if self.has_selection {
            self.session.clear_selection();
            self.has_selection = false;
        }
        self.session.type_input(bytes);
    }

    // ---- mouse ----------------------------------------------------------

    fn screen_point(&self, col: u16, row: i32) -> Option<ScreenPoint> {
        let snap = self.snapshot.as_ref()?;
        let max_row = i64::from(snap.total_rows.max(1)) - 1;
        let r = (i64::from(snap.viewport_top) + i64::from(row)).clamp(0, max_row);
        Some(ScreenPoint::new(r as u32, col))
    }

    /// The running program reads the mouse (vim, htop, less with --mouse).
    /// Shift keeps the mouse for selecting text, as in other terminals.
    fn reports_mouse(&self, shift: bool) -> bool {
        !shift && !self.editing() && self.snapshot.as_ref().is_some_and(|s| s.mouse_tracking)
    }

    fn send_mouse(
        &self,
        action: MouseAction,
        button: Option<VtButton>,
        position: gpui::Point<Pixels>,
        mods: &gpui::Modifiers,
    ) {
        let l = *self.layout.borrow();
        let (col, row) = l.cell_at(position).unwrap_or((0, 0));
        let row = row.clamp(0, i32::from(l.rows.max(1)) - 1) as u16;
        self.session.mouse(MouseInput {
            action,
            button,
            col,
            row,
            shift: mods.shift,
            alt: mods.alt,
            ctrl: mods.control,
        });
    }

    /// What a right click offers at `row`: the selection first, then the
    /// command under the pointer, then the pane.
    fn menu_items(&mut self, row: Option<u32>) -> Vec<Item> {
        let editing = self.editing();
        let selection =
            self.has_selection || (editing && self.editor.buf.selected_text().is_some());
        let block = row
            .and_then(|r| self.block_at(r))
            .filter(|b| b.end_row.is_some() && !b.command.is_empty());
        // The commands below act on the selected block: make it this one.
        self.selected_block = block.as_ref().map(|b| b.id);
        let mut items = vec![
            Item::new(t!("action.copy"), "⌘C", selection, act::Copy),
            Item::new(t!("action.paste"), "⌘V", true, act::Paste),
            Item::new(t!("action.select_all"), "⌘A", true, act::SelectAll),
            Item::Separator,
        ];
        if let Some(b) = &block {
            items.extend([
                Item::new(t!("action.copy_output"), "⌘⇧C", true, act::CopyBlockOutput),
                Item::new(
                    t!("action.copy_command"),
                    "⌘⌥C",
                    true,
                    act::CopyBlockCommand,
                ),
                Item::new(t!("action.rerun"), "⌘⌥R", self.at_prompt(), act::RerunBlock),
                Item::new(t!("menu.save_favorite"), "⌘⌥F", true, act::SaveFavorite),
            ]);
            if b.failed() {
                items.push(Item::new(
                    t!("action.explain"),
                    "⌘⌥E",
                    editing,
                    act::ExplainError,
                ));
            }
            items.push(Item::new(
                t!("action.find_in_command"),
                "⌘F",
                true,
                act::Find,
            ));
        } else {
            items.push(Item::new(t!("menu.find"), "⌘F", true, act::Find));
            // Over a program that is running: its command.
            if row
                .and_then(|r| self.block_at(r))
                .is_some_and(|b| b.running() && !b.command.trim().is_empty())
            {
                let save = act::SaveFavorite;
                items.push(Item::new(t!("menu.save_favorite"), "⌘⌥F", true, save));
            }
        }
        items.extend([
            Item::Separator,
            Item::new(t!("action.split_right"), "⌘D", true, act::SplitRight),
            Item::new(t!("action.split_down"), "⌘⇧D", true, act::SplitDown),
            Item::new(t!("action.close_pane"), "⌘W", true, act::ClosePane),
        ]);
        items
    }

    fn open_menu(&mut self, position: gpui::Point<Pixels>, cx: &mut Context<Self>) {
        self.pull_snapshot();
        let row = self
            .layout
            .borrow()
            .cell_at(position)
            .and_then(|(col, row)| self.screen_point(col, row))
            .map(|p| p.row);
        let items = self.menu_items(row);
        cx.emit(TerminalEvent::Menu(position, items));
        cx.notify();
    }

    /// Right and middle clicks go to programs that read the mouse; anywhere
    /// else the right one opens the menu.
    fn on_other_mouse_down(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        if ev.button == MouseButton::Right && !self.reports_mouse(ev.modifiers.shift) {
            self.open_menu(ev.position, cx);
            return;
        }
        if !self.reports_mouse(ev.modifiers.shift)
            || self.layout.borrow().cell_at(ev.position).is_none()
        {
            return;
        }
        let button = match ev.button {
            MouseButton::Right => VtButton::Right,
            MouseButton::Middle => VtButton::Middle,
            _ => return,
        };
        self.send_mouse(MouseAction::Press, Some(button), ev.position, &ev.modifiers);
        self.drag = Some(Drag::Reporting(button));
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        // ⌃ click is the Mac's other right click.
        if ev.modifiers.control && !self.reports_mouse(ev.modifiers.shift) {
            self.open_menu(ev.position, cx);
            return;
        }
        let layout = *self.layout.borrow();

        // Scrollbar: drag the thumb, or jump to where the track was clicked.
        if let (Some(sb), Some(snap)) = (layout.scrollbar, self.snapshot.clone())
            && ev.position.x >= sb.track.left() - px(6.0)
        {
            let grab = if sb.thumb.contains(&ev.position) {
                f32::from(ev.position.y - sb.thumb.top())
            } else {
                f32::from(sb.thumb.size.height) / 2.0
            };
            self.drag = Some(Drag::Scrollbar { grab });
            self.drag_scrollbar(ev.position.y, grab, &snap);
            cx.notify();
            return;
        }

        let Some((col, row)) = layout.cell_at(ev.position) else {
            return;
        };
        if self.reports_mouse(ev.modifiers.shift) {
            self.send_mouse(
                MouseAction::Press,
                Some(VtButton::Left),
                ev.position,
                &ev.modifiers,
            );
            self.drag = Some(Drag::Reporting(VtButton::Left));
            self.selected_block = None;
            self.session.clear_selection();
            self.has_selection = false;
            return;
        }
        let Some(p) = self.screen_point(col, row) else {
            return;
        };
        // Clicks on the command being typed move its cursor.
        if self.editing()
            && let Some(paint) = &self.editor_paint
            && row >= 0
            && let Some(&(_, start)) = paint.rows.iter().find(|r| i32::from(r.0) == row)
            && col >= start
            && let Some(off) = paint.offset_at(col, row as u16)
        {
            match ev.click_count {
                1 => self.editor.buf.move_to(off, ev.modifiers.shift),
                2 => self.editor.buf.select_word_at(off),
                _ => self.editor.buf.select_all(),
            }
            self.editor.menu = None;
            cx.notify();
            return;
        }
        // A click on a command's bar in the left margin selects the block.
        if ev.position.x < layout.origin.x
            && let Some(id) = self.block_at(p.row).map(|b| b.id)
        {
            self.selected_block = (self.selected_block != Some(id)).then_some(id);
            cx.notify();
            return;
        }
        self.selected_block = None;
        match ev.click_count {
            1 if ev.modifiers.shift && self.has_selection => self.session.select_extend(p),
            1 => {
                self.session.select_start(p, SelectUnit::Cell);
                self.has_selection = false;
            }
            2 => {
                self.session.select_start(p, SelectUnit::Word);
                self.has_selection = true;
            }
            _ => {
                self.session.select_start(p, SelectUnit::Line);
                self.has_selection = true;
            }
        }
        self.drag = Some(Drag::Selecting);
        cx.notify();
    }

    fn drag_scrollbar(&self, y: Pixels, grab: f32, snap: &GridSnapshot) {
        let Some(sb) = self.layout.borrow().scrollbar else {
            return;
        };
        let track_h = f32::from(sb.track.size.height);
        let thumb_h = f32::from(sb.thumb.size.height);
        let span = (track_h - thumb_h).max(1.0);
        let frac = ((f32::from(y - sb.track.top()) - grab) / span).clamp(0.0, 1.0);
        let max_top = snap.total_rows.saturating_sub(u32::from(snap.rows));
        self.session
            .scroll_to_row((frac * max_top as f32).round() as u32);
    }

    /// Mouse moved anywhere in the window (also outside the grid while dragging).
    fn on_window_mouse_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let layout = *self.layout.borrow();
        let hot = layout.scrollbar.is_some_and(|sb| {
            ev.position.x >= sb.track.left() - px(10.0) && layout.bounds.contains(&ev.position)
        });
        if hot != self.hover_scrollbar {
            self.hover_scrollbar = hot;
            cx.notify();
        }
        let hovered = if self.drag.is_none() && layout.bounds.contains(&ev.position) && !hot {
            layout
                .cell_at(ev.position)
                .and_then(|(col, row)| self.screen_point(col, row))
                .and_then(|p| Some((self.block_at(p.row)?, p.row)))
                // While it runs, only over the command itself: the rest of
                // the screen is the program's.
                .filter(|(b, row)| b.end_row.is_some() || b.output_row.is_some_and(|o| *row < o))
                .map(|(b, _)| b.id)
        } else {
            None
        };
        if hovered != self.hovered_block {
            self.hovered_block = hovered;
            cx.notify();
        }
        if let Some(Drag::Reporting(b)) = self.drag {
            self.send_mouse(MouseAction::Motion, Some(b), ev.position, &ev.modifiers);
            return;
        }
        if self.drag.is_none()
            && ev.pressed_button.is_none()
            && layout.bounds.contains(&ev.position)
            && self.reports_mouse(false)
        {
            // Any-event mode (some TUIs show hover); the encoder drops it
            // in the other modes.
            self.send_mouse(MouseAction::Motion, None, ev.position, &ev.modifiers);
        }
        if ev.pressed_button != Some(MouseButton::Left) {
            return;
        }
        match self.drag {
            Some(Drag::Scrollbar { grab }) => {
                if let Some(snap) = self.snapshot.clone() {
                    self.drag_scrollbar(ev.position.y, grab, &snap);
                }
            }
            Some(Drag::Selecting) => {
                let Some((col, row)) = layout.cell_at(ev.position) else {
                    return;
                };
                // Dragging past the edges scrolls the history.
                if ev.position.y < layout.origin.y {
                    self.session.scroll(-1);
                } else if ev.position.y > layout.grid_bottom() {
                    self.session.scroll(1);
                }
                let row = row.clamp(-1, i32::from(layout.rows));
                if let Some(p) = self.screen_point(col, row) {
                    self.session.select_extend(p);
                    self.has_selection = true;
                }
            }
            Some(Drag::Reporting(_)) | None => {}
        }
    }

    fn on_window_mouse_up(&mut self, ev: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        if let Drag::Reporting(b) = drag {
            self.send_mouse(MouseAction::Release, Some(b), ev.position, &ev.modifiers);
            return;
        }
        if ev.button != MouseButton::Left {
            self.drag = Some(drag);
            return;
        }
        if drag == Drag::Selecting
            && self.has_selection
            && self.config.terminal.copy_on_select
            && let Some(text) = self.session.selection_text()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        cx.notify();
    }

    fn on_scroll(&mut self, ev: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let line_h = f32::from(self.layout.borrow().cell_h).max(1.0);
        let dy: f32 = ev.delta.pixel_delta(px(line_h)).y.into();
        self.scroll_accum += dy / line_h;
        let lines = self.scroll_accum.trunc();
        if lines == 0.0 {
            return;
        }
        self.scroll_accum -= lines;
        let lines = lines as i32;
        if self.reports_mouse(ev.modifiers.shift) {
            let b = if lines > 0 {
                VtButton::WheelUp
            } else {
                VtButton::WheelDown
            };
            for _ in 0..lines.unsigned_abs().min(10) {
                self.send_mouse(MouseAction::Press, Some(b), ev.position, &ev.modifiers);
            }
            return;
        }
        let snap = self.snapshot.as_ref();
        if snap.is_some_and(|s| s.alt_screen) {
            // Full-screen programs (less, man, vim) scroll with arrow keys.
            let app_cursor = snap.is_some_and(|s| s.app_cursor);
            let key = match (lines > 0, app_cursor) {
                (true, false) => &b"\x1b[A"[..],
                (true, true) => b"\x1bOA",
                (false, false) => b"\x1b[B",
                (false, true) => b"\x1bOB",
            };
            for _ in 0..lines.unsigned_abs().min(10) {
                self.session.write(key);
            }
        } else {
            // Positive dy = wheel up = towards history.
            self.session.scroll(-lines);
        }
        cx.notify();
    }

    // ---- actions --------------------------------------------------------

    fn copy(&mut self, _: &act::Copy, _window: &mut Window, cx: &mut Context<Self>) {
        if self.editing()
            && let Some(t) = self.editor.buf.selected_text()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(t.to_owned()));
            return;
        }
        if let Some(text) = self.session.selection_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// ⌘Z, ⌘⇧Z and ⌘X only touch the command being typed.
    fn edit_command(&mut self, key: &str, shift: bool, cx: &mut Context<Self>) {
        self.pull_snapshot();
        if self.find.is_none() && self.history_panel.is_none() && self.editing() {
            let mods = KeyMods {
                cmd: true,
                shift,
                ..KeyMods::default()
            };
            self.editor_key(key, mods, cx);
        }
    }

    fn undo(&mut self, _: &act::Undo, _w: &mut Window, cx: &mut Context<Self>) {
        self.edit_command("z", false, cx);
    }

    fn redo(&mut self, _: &act::Redo, _w: &mut Window, cx: &mut Context<Self>) {
        self.edit_command("z", true, cx);
    }

    fn cut(&mut self, _: &act::Cut, _w: &mut Window, cx: &mut Context<Self>) {
        self.edit_command("x", false, cx);
    }

    fn rerun(&mut self, _: &act::RerunBlock, _w: &mut Window, cx: &mut Context<Self>) {
        if let Some(b) = self.target_block() {
            self.rerun_block(&b);
            cx.notify();
        }
    }

    fn paste(&mut self, _: &act::Paste, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.paste_text(&text, cx);
        }
    }

    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let line = crate::palette::search_text(text);
        if let Some(find) = self.find.as_mut() {
            if std::mem::take(&mut find.replace_on_type) {
                find.query.clear();
            }
            find.query.push_str(line);
            self.run_search(cx);
            return;
        }
        if let Some(p) = self.history_panel.as_mut() {
            p.type_text(line);
            cx.notify();
            return;
        }
        if self.editing() {
            self.editor.insert(&text.replace("\r\n", "\n"));
            self.editor_touched();
            cx.notify();
            return;
        }
        let bracketed = self.snapshot.as_ref().is_some_and(|s| s.bracketed_paste);
        self.send_input(&paste::encode(text, bracketed));
    }

    fn select_all(&mut self, _: &act::SelectAll, _window: &mut Window, cx: &mut Context<Self>) {
        if self.editing() && !self.editor.buf.is_empty() {
            self.editor.buf.select_all();
            cx.notify();
            return;
        }
        self.session.select_all();
        self.has_selection = true;
        cx.notify();
    }

    fn scroll_to_top(
        &mut self,
        _: &act::ScrollToTop,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.session.scroll_to_row(0);
        cx.notify();
    }

    fn scroll_to_bottom(
        &mut self,
        _: &act::ScrollToBottom,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.session.scroll_to_bottom();
        cx.notify();
    }

    fn page(&self, dir: i32) {
        let rows = self.snapshot.as_ref().map_or(20, |s| i32::from(s.rows));
        self.session.scroll(dir * (rows - 1).max(1));
    }

    fn page_up(&mut self, _: &act::ScrollPageUp, _window: &mut Window, _cx: &mut Context<Self>) {
        self.page(-1);
    }

    fn page_down(
        &mut self,
        _: &act::ScrollPageDown,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        self.page(1);
    }

    fn zoom(&mut self, delta: f32, cx: &mut Context<Self>) {
        self.font_size = if delta == 0.0 {
            self.config.font.size
        } else {
            (self.font_size + delta).clamp(8.0, 40.0)
        };
        cx.notify();
    }

    fn font_bigger(&mut self, _: &act::IncreaseFontSize, _w: &mut Window, cx: &mut Context<Self>) {
        self.zoom(1.0, cx);
    }

    fn font_smaller(&mut self, _: &act::DecreaseFontSize, _w: &mut Window, cx: &mut Context<Self>) {
        self.zoom(-1.0, cx);
    }

    fn font_reset(&mut self, _: &act::ResetFontSize, _w: &mut Window, cx: &mut Context<Self>) {
        self.zoom(0.0, cx);
    }

    // ---- command editor -------------------------------------------------

    /// True while the shell waits at its prompt and our editor takes keys.
    /// Takes the newest screen from the shell, so a key pressed before the
    /// next frame is drawn still sees whether the prompt is up.
    fn pull_snapshot(&mut self) {
        if let Some(s) = self.session.take_snapshot() {
            self.snapshot = Some(Rc::new(s));
        }
    }

    fn editing(&self) -> bool {
        self.config.terminal.editor && self.at_prompt()
    }

    /// True while the shell waits for a command, whoever edits it.
    fn at_prompt(&self) -> bool {
        self.config.terminal.shell_integration
            && self.snapshot.as_deref().is_some_and(|snap| {
                !snap.alt_screen && snap.blocks.last().is_some_and(|b| b.output_row.is_none())
            })
    }

    /// What closing this terminal would stop; nothing while at the prompt.
    pub fn running_program(&mut self) -> Option<String> {
        self.pull_snapshot();
        if self.exited || self.session.has_exited() || self.at_prompt() {
            return None;
        }
        let block = self.snapshot.as_deref().and_then(|s| s.blocks.last());
        if let Some(b) = block.filter(|b| b.running() && !b.command.trim().is_empty()) {
            let line = b.command.trim().lines().next().unwrap_or("");
            return (!bare_shell(&b.command)).then(|| assist::one_line(line, 48));
        }
        // No shell integration: go by the program in the foreground.
        let name = self.session.process_info()?.name;
        (!name.is_empty() && !SHELLS.contains(&name.as_str())).then_some(name)
    }

    /// After an edit: back to the live screen, new commands if the shell
    /// told us about them.
    fn editor_touched(&mut self) {
        if self.snapshot.as_ref().is_some_and(|s| !s.at_bottom()) {
            self.session.scroll_to_bottom();
        }
        if self.has_selection {
            self.session.clear_selection();
            self.has_selection = false;
        }
        self.selected_block = None;
    }

    fn editor_key(&mut self, key: &str, mods: KeyMods, cx: &mut Context<Self>) -> bool {
        if mods.cmd && key == "x" {
            if let Some(t) = self.editor.buf.selected_text() {
                cx.write_to_clipboard(ClipboardItem::new_string(t.to_owned()));
                self.editor.buf.backspace();
                cx.notify();
            }
            return true;
        }
        if self.assist_key(key, mods, cx) || self.welcome_key(key, mods, cx) {
            return true;
        }
        let recent = crate::history::recent();
        let Some(effect) = self.editor.key(key, mods, &recent) else {
            return false;
        };
        match effect {
            Effect::Redraw => self.editor_touched(),
            Effect::Submit(text) => {
                self.editor_touched();
                self.submit(&text);
            }
            Effect::Send(bytes) => {
                self.editor_touched();
                self.session.type_input(&bytes);
            }
            Effect::OpenHistory => self.open_history(),
        }
        cx.notify();
        true
    }

    /// Hands a whole command to the shell, as if typed and Enter pressed.
    /// Runs `command` once the shell is ready. Without our prompt editor
    /// there is no reliable signal, so it is typed ahead: zsh keeps it.
    pub fn run_when_ready(&mut self, command: String) {
        if self.config.terminal.editor && self.config.terminal.shell_integration {
            self.run_at_prompt = Some(command);
        } else {
            self.session.type_input(format!("{command}\r").as_bytes());
        }
    }

    fn last_block(&self) -> u64 {
        let blocks = self.snapshot.as_deref().map(|s| &s.blocks);
        blocks.and_then(|b| b.last()).map_or(0, |b| b.id)
    }

    /// The folder of the prompt, here or in the server.
    fn prompt_folder(&self) -> Option<String> {
        let snap = self.snapshot.as_deref()?;
        snap.blocks.last()?.cwd.as_deref().map(file_url_path)
    }

    fn is_remote(&self) -> bool {
        let snap = self.snapshot.as_deref();
        snap.is_some_and(|s| s.shell.remote.is_some())
    }

    /// Runs a favorite in this pane, going to its folder first. False when
    /// it cannot: a program is running, or the folder is not in this machine.
    pub fn run_here(&mut self, command: &str, folder: Option<&str>) -> bool {
        self.pull_snapshot();
        if self.exited || !self.at_prompt() || (folder.is_some() && self.is_remote()) {
            return false;
        }
        self.editor.reset();
        self.history_panel = None;
        self.editor_touched();
        let Some(dir) = folder.filter(|d| self.prompt_folder().as_deref() != Some(*d)) else {
            self.submit(command);
            return true;
        };
        let after = self.last_block();
        self.submit(&coral_editor::predict::cd_command(dir));
        // In a folder that is gone, only the shell's complaint.
        if std::path::Path::new(dir).is_dir() {
            self.run_when_ready(command.to_owned());
            self.run_after = after;
        }
        true
    }

    /// The form for `command`. What ran over ssh is tied to no folder: it
    /// would not be one of this Mac.
    fn favorite_draft(&self, command: &str, ran_in: Option<String>, stays: bool) -> Draft {
        if self.is_remote() {
            return Draft::of(command, None, None, false);
        }
        Draft::of(command, ran_in, self.prompt_folder(), stays)
    }

    fn favorite_block(&self, b: &BlockInfo) -> Draft {
        // Still running, or stopped with Ctrl+C: it holds the terminal.
        let stays = b.running() || b.exit == Some(130);
        self.favorite_draft(&b.command, b.cwd.as_deref().map(file_url_path), stays)
    }

    fn favorite_entry(&self, e: &coral_history::Entry) -> Draft {
        self.favorite_draft(&e.command, e.cwd.clone(), e.exit == Some(130))
    }

    /// ⌘⌥F: the command picked in the history or with ⌘↑, else what is
    /// typed at the prompt, else the last one that ran.
    fn save_favorite(&mut self, _: &act::SaveFavorite, _w: &mut Window, cx: &mut Context<Self>) {
        self.pull_snapshot();
        let typed = self.editor.buf.text().trim().to_owned();
        let draft = if let Some(p) = &self.history_panel {
            p.chosen().map(|e| self.favorite_entry(e))
        } else if let Some(b) = self.selected() {
            Some(self.favorite_block(&b))
        } else if self.editing() && !typed.is_empty() {
            Some(self.favorite_draft(&typed, self.prompt_folder(), false))
        } else {
            let last = self.command_blocks().into_iter().next_back();
            last.map(|b| self.favorite_block(&b))
        };
        if let Some(d) = draft.filter(|d| !d.command.is_empty()) {
            cx.emit(TerminalEvent::Favorite(d));
        }
    }

    fn submit(&mut self, text: &str) {
        if !text.trim().is_empty() {
            self.dismiss_welcome();
        }
        let bracketed = self.snapshot.as_ref().is_some_and(|s| s.bracketed_paste);
        // Ctrl+U first, in case anything was typed into zle before.
        let mut bytes = vec![0x15];
        if !text.is_empty() {
            bytes.extend(paste::encode(text, bracketed));
        }
        bytes.push(b'\r');
        self.session.type_input(&bytes);
    }

    fn open_history(&mut self) {
        let cwd = self
            .snapshot
            .as_deref()
            .and_then(|s| s.blocks.last())
            .and_then(|b| b.cwd.as_deref())
            .map(file_url_path)
            .unwrap_or_else(|| self.editor.cwd.to_string_lossy().into_owned());
        let query = self
            .editor
            .buf
            .text()
            .lines()
            .next()
            .unwrap_or("")
            .to_owned();
        self.history_panel = Some(HistoryPanel::new(cwd, query));
    }

    fn history_key(&mut self, key: &str, mods: KeyMods, cx: &mut Context<Self>) -> bool {
        let Some(p) = self.history_panel.as_mut() else {
            return false;
        };
        match key {
            "escape" => self.history_panel = None,
            "c" | "g" if mods.ctrl => self.history_panel = None,
            "up" => p.step(false),
            "down" => p.step(true),
            "r" if mods.ctrl => p.step(true),
            "p" if mods.ctrl => p.step(false),
            "n" if mods.ctrl => p.step(true),
            "tab" => p.toggle_scope(),
            "backspace" => p.backspace(mods.alt || mods.cmd),
            "enter" => {
                let chosen = p.chosen().map(|e| e.command.clone());
                self.history_panel = None;
                if let Some(cmd) = chosen {
                    if mods.cmd {
                        self.editor.reset();
                        self.submit(&cmd);
                    } else {
                        self.editor.buf.set_text(&cmd);
                        self.editor.menu = None;
                    }
                    self.editor_touched();
                }
            }
            _ if mods.cmd || mods.ctrl => return false,
            _ => return false,
        }
        cx.notify();
        true
    }

    /// Keeps the editor's folder and known commands in step with the shell.
    fn sync_editor(&mut self, cx: &mut Context<Self>) {
        let Some(snap) = self.snapshot.clone() else {
            return;
        };
        let shell = snap.shell.clone();
        let cwd = snap.blocks.last().and_then(|b| b.cwd.as_deref());
        if let Some(host) = shell.remote.clone() {
            let dir = cwd.map(file_url_path).unwrap_or_default();
            let remote = Some((host, dir));
            if self.editor.remote != remote {
                self.editor.remote = remote;
                self.editor.next = None;
            }
        } else {
            if self.editor.remote.take().is_some() {
                self.editor.next = None;
            }
            if let Some(cwd) = cwd {
                let dir = std::path::PathBuf::from(file_url_path(cwd));
                if dir != self.editor.cwd && dir.is_dir() {
                    self.editor.cwd = dir;
                }
            }
        }
        if shell.generation > 0 && self.editor.wants_commands(shell.generation) {
            self.editor.commands_generation = shell.generation;
            let task = cx.background_spawn(async move {
                crate::prompt::build_commands(
                    shell.path.as_deref(),
                    &shell.names,
                    shell.remote.is_some(),
                )
            });
            self._commands_task = Some(cx.spawn(async move |this, cx| {
                let set = task.await;
                let _ = this.update(cx, |v, cx| {
                    v.editor.commands = Arc::new(set);
                    cx.notify();
                });
            }));
        }
        if !self.editing() {
            if !self.editor.buf.is_empty() || self.editor.menu.is_some() {
                // A command started some other way (e.g. from another key).
                self.editor.reset();
            }
            self.history_panel = None;
        }
    }

    // ---- blocks ---------------------------------------------------------

    fn blocks(&self) -> Arc<Vec<BlockInfo>> {
        self.snapshot
            .as_ref()
            .map(|s| s.blocks.clone())
            .unwrap_or_default()
    }

    fn span(&self, b: &BlockInfo) -> Option<(u32, u32)> {
        paint::block_span(b, self.snapshot.as_deref()?)
    }

    fn selected(&self) -> Option<BlockInfo> {
        let id = self.selected_block?;
        self.blocks().iter().find(|b| b.id == id).cloned()
    }

    /// The command block covering screen row `row`.
    fn block_at(&self, row: u32) -> Option<BlockInfo> {
        let snap = self.snapshot.as_deref()?;
        snap.blocks
            .iter()
            .find(|b| paint::block_span(b, snap).is_some_and(|(s, e)| row >= s && row < e))
            .cloned()
    }

    /// Selects a block and scrolls so its first line is in view.
    fn select_block(&mut self, b: &BlockInfo, cx: &mut Context<Self>) {
        self.selected_block = Some(b.id);
        if let (Some(snap), Some((start, end))) = (self.snapshot.as_deref(), self.span(b)) {
            let top = snap.viewport_top;
            let bottom = top + u32::from(snap.rows);
            if start < top || end > bottom {
                self.session.scroll_to_row(start.saturating_sub(1));
            }
        }
        cx.notify();
    }

    /// Blocks that ran a command, oldest first.
    fn command_blocks(&self) -> Vec<BlockInfo> {
        self.blocks()
            .iter()
            .filter(|b| b.output_row.is_some())
            .cloned()
            .collect()
    }

    fn previous_block(&mut self, _: &act::PreviousBlock, _w: &mut Window, cx: &mut Context<Self>) {
        let list = self.command_blocks();
        let pick = match self.selected_block {
            Some(id) => {
                let i = list.iter().position(|b| b.id == id).unwrap_or(0);
                list.get(i.saturating_sub(1)).cloned()
            }
            None => list.last().cloned(),
        };
        match pick {
            Some(b) => self.select_block(&b, cx),
            // No integration: fall back to scrolling a page.
            None => self
                .session
                .scroll(-i32::from(self.layout.borrow().rows.max(1))),
        }
        cx.notify();
    }

    fn next_block(&mut self, _: &act::NextBlock, _w: &mut Window, cx: &mut Context<Self>) {
        let list = self.command_blocks();
        let next = self
            .selected_block
            .and_then(|id| list.iter().position(|b| b.id == id))
            .and_then(|i| list.get(i + 1).cloned());
        match next {
            Some(b) => self.select_block(&b, cx),
            None => {
                self.selected_block = None;
                self.session.scroll_to_bottom();
            }
        }
        cx.notify();
    }

    fn go_to_last_error(
        &mut self,
        _: &act::GoToLastError,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self
            .selected()
            .filter(BlockInfo::failed)
            .map_or(u64::MAX, |b| b.id);
        if let Some(b) = self
            .command_blocks()
            .into_iter()
            .rev()
            .find(|b| b.failed() && b.id < before)
        {
            self.select_block(&b, cx);
        }
    }

    /// The block the copy actions use: the selected one, else the last one
    /// that ran.
    fn target_block(&self) -> Option<BlockInfo> {
        self.selected().or_else(|| {
            self.command_blocks()
                .into_iter()
                .rev()
                .find(|b| b.end_row.is_some())
        })
    }

    fn block_output(&self, b: &BlockInfo) -> String {
        let (Some(start), Some((_, end))) = (b.output_row, self.span(b)) else {
            return String::new();
        };
        let lines = self.session.screen_lines();
        let end = (end as usize).min(lines.len());
        let start = (start as usize).min(end);
        lines[start..end].join("\n").trim_end().to_owned()
    }

    fn copy_block_output(
        &mut self,
        _: &act::CopyBlockOutput,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(b) = self.target_block() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.block_output(&b)));
        }
    }

    fn copy_block_command(
        &mut self,
        _: &act::CopyBlockCommand,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(b) = self.target_block().filter(|b| !b.command.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(b.command));
        }
    }

    /// Types `text` and Enter, as if the user had.
    pub fn type_line(&mut self, text: &str) {
        if self.editing() {
            self.editor.reset();
            self.submit(text);
            return;
        }
        self.send_input(text.as_bytes());
        self.send_input(b"\r");
    }

    /// Scripted user tests: `type:git ch` types into the editor and
    /// `key:ctrl-r` presses a key, as if from the keyboard.
    pub fn demo_step(&mut self, step: &str, cx: &mut Context<Self>) {
        self.pull_snapshot();
        self.sync_editor(cx);
        if let Some(t) = step.strip_prefix("type:") {
            self.insert_text(t, cx);
        } else if let Some(t) = step.strip_prefix("paste:") {
            self.paste_text(t, cx);
        } else if let Some((c, r)) = step.strip_prefix("click:").and_then(|t| t.split_once(',')) {
            // Scripted click at a cell, for programs that read the mouse.
            if self.reports_mouse(false) {
                for action in [MouseAction::Press, MouseAction::Release] {
                    self.session.mouse(MouseInput {
                        action,
                        button: Some(VtButton::Left),
                        col: c.parse().unwrap_or(0),
                        row: r.parse().unwrap_or(0),
                        shift: false,
                        alt: false,
                        ctrl: false,
                    });
                }
            }
        } else if let Some((c, r)) = step.strip_prefix("menu:").and_then(|t| t.split_once(',')) {
            // Scripted right click at a cell.
            let l = *self.layout.borrow();
            let at = l
                .cell_bounds(c.parse().unwrap_or(0), r.parse().unwrap_or(0), 1)
                .center();
            self.open_menu(at, cx);
        } else if step == "key:select-last" {
            self.selected_block = self
                .command_blocks()
                .into_iter()
                .rev()
                .find(|b| b.end_row.is_some())
                .map(|b| b.id);
        } else if let Some(k) = step.strip_prefix("key:") {
            let mut mods = KeyMods::default();
            let mut key = k;
            while let Some((m, rest)) = key.split_once('-').filter(|(_, r)| !r.is_empty()) {
                match m {
                    "ctrl" => mods.ctrl = true,
                    "alt" => mods.alt = true,
                    "shift" => mods.shift = true,
                    "cmd" => mods.cmd = true,
                    _ => break,
                }
                key = rest;
            }
            if self.find.is_some() {
                self.find_key(key, mods.shift, mods.alt, cx);
            } else if self.history_panel.is_some() {
                self.history_key(key, mods, cx);
            } else if self.editing() {
                self.editor_key(key, mods, cx);
            }
        }
        cx.notify();
    }

    /// Only at the prompt: anywhere else a program would get the keys.
    fn rerun_block(&mut self, b: &BlockInfo) {
        self.pull_snapshot();
        if b.command.is_empty() || !self.at_prompt() {
            return;
        }
        let bracketed = self.snapshot.as_ref().is_some_and(|s| s.bracketed_paste);
        // Ctrl-E Ctrl-U clears whatever is typed at the prompt first.
        self.send_input(b"\x05\x15");
        self.send_input(&paste::encode(&b.command, bracketed));
        self.send_input(b"\r");
    }

    /// Writes newly finished commands to history.
    fn record_history(&mut self) {
        let Some(snap) = self.snapshot.as_deref() else {
            return;
        };
        for b in snap.blocks.iter() {
            if b.id <= self.recorded_block || b.end_row.is_none() {
                continue;
            }
            self.recorded_block = b.id;
            if b.command.trim().is_empty() {
                continue;
            }
            crate::history::record(coral_history::Entry {
                command: b.command.clone(),
                cwd: b.cwd.as_deref().map(file_url_path),
                exit: b.exit,
                duration_ms: b.duration.map(|d| d.as_millis() as u64),
                started_at: b.started_at.unwrap_or_else(now_unix),
            });
        }
    }

    /// The card over a hovered or selected command: status, time and actions.
    fn block_card(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let id = self.hovered_block.or(self.selected_block)?;
        let snap = self.snapshot.as_deref()?;
        if snap.alt_screen || self.find.is_some() {
            return None;
        }
        let b = snap.blocks.iter().find(|b| b.id == id)?.clone();
        let (start, _) = paint::block_span(&b, snap)?;
        let running = b.running();
        if running && (start < snap.viewport_top || b.command.trim().is_empty()) {
            return None;
        }
        let layout = *self.layout.borrow();
        let row = start.max(snap.viewport_top);
        if row >= snap.viewport_top + u32::from(snap.rows) {
            return None;
        }
        let top = layout.origin.y - layout.bounds.origin.y
            + layout.cell_h * ((row - snap.viewport_top) as f32)
            + px(2.0);
        let right = layout.bounds.right()
            - (layout.origin.x + layout.cell_w * f32::from(snap.cols))
            + px(4.0);
        let ui = theme().ui;
        let r = theme().radii;
        let (icon, color) = match b.exit {
            Some(0) => ("✓", ui.success_bright),
            Some(_) => ("✕", ui.danger),
            None if running => ("•", ui.accent_fg),
            None => ("•", ui.text_muted),
        };
        let mut status = String::new();
        if running {
            status.push_str(t!("block.running"));
        }
        if let Some(code) = b.exit.filter(|c| *c != 0) {
            status.push_str(&t!("status.code", code = code));
        }
        if let Some(d) = b.duration {
            if !status.is_empty() {
                status.push_str(" · ");
            }
            status.push_str(&short_duration(d));
        }
        if let Some(t) = b.started_at {
            if !status.is_empty() {
                status.push_str(" · ");
            }
            status.push_str(&clock(t));
        }
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .role(gpui::Role::Button)
                .aria_label(label.trim_start_matches(['✦', '★', '☆', ' ']))
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(r.icon))
                .text_color(rgb(ui.text_body))
                .hover(|s| s.bg(rgb(ui.bg_surface)).text_color(rgb(ui.text_primary)))
                .child(label)
        };
        let (b1, b2, b3, b4, b5) = (b.clone(), b.clone(), b.clone(), b.clone(), b.clone());
        let cwd = b.cwd.as_deref().map(file_url_path);
        let saved = favorites::find(&b.command, cwd.as_deref()).is_some();
        let failed = b.failed() && self.editing();
        let at_prompt = self.at_prompt();
        let spoken = t!(
            "terminal.quoted",
            command = b.command.lines().next().unwrap_or(""),
            status = status
        );
        Some(
            div()
                .id("block-bar")
                .role(gpui::Role::Toolbar)
                .aria_label(SharedString::from(spoken))
                .absolute()
                .top(top)
                .right(right)
                .occlude()
                .flex()
                .items_center()
                .gap(px(2.0))
                .pl(px(8.0))
                .pr(px(2.0))
                .py(px(2.0))
                .rounded(px(r.control))
                .bg(rgba(ui.bg_raised, 0.96))
                .border_1()
                .border_color(rgb(ui.track))
                .shadow_md()
                .font_family(UI_FONT)
                .text_size(px(11.0))
                .child(
                    div()
                        .text_color(rgb(color))
                        .font_weight(FontWeight::BOLD)
                        .child(icon),
                )
                .child(
                    div()
                        .pl(px(4.0))
                        .pr(px(6.0))
                        .text_color(rgb(ui.text_muted))
                        .child(status),
                )
                .child(div().w(px(1.0)).h(px(14.0)).bg(rgb(ui.track)))
                .child(
                    button("blk-copy-cmd", t!("block.copy_command")).on_click(cx.listener(
                        move |_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(b1.command.clone()));
                        },
                    )),
                )
                .when(!running, |d| {
                    d.child(
                        button("blk-copy-out", t!("block.copy_output")).on_click(cx.listener(
                            move |v, _, _, cx| {
                                let output = v.block_output(&b2);
                                cx.write_to_clipboard(ClipboardItem::new_string(output));
                            },
                        )),
                    )
                })
                .when(at_prompt, |d| {
                    d.child(button("blk-rerun", t!("block.rerun")).on_click(cx.listener(
                        move |v, _, _, cx| {
                            v.rerun_block(&b3);
                            cx.notify();
                        },
                    )))
                })
                .when(!b.command.trim().is_empty(), |d| {
                    let label = if saved {
                        t!("block.saved")
                    } else {
                        t!("block.save")
                    };
                    d.child(
                        button("blk-favorite", label)
                            .when(saved, |d| d.text_color(rgb(ui.accent_fg)))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                cx.emit(TerminalEvent::Favorite(v.favorite_block(&b5)));
                            })),
                    )
                })
                .when(failed, |d| {
                    d.child(
                        button("blk-explain", t!("block.explain"))
                            .text_color(rgb(ui.accent_fg))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.explain_block(&b4, cx);
                            })),
                    )
                }),
        )
    }

    /// Pixel position of a viewport cell, relative to the grid element.
    fn cell_pos(&self, col: u16, row: u16) -> (Pixels, Pixels) {
        let l = *self.layout.borrow();
        (
            l.origin.x - l.bounds.origin.x + l.cell_w * f32::from(col),
            l.origin.y - l.bounds.origin.y + l.cell_h * f32::from(row),
        )
    }

    /// The Tab menu, under the cursor (or above it near the bottom).
    fn completion_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let menu = self.editor.menu.as_ref()?;
        let paint = self.editor_paint.as_ref()?;
        let ui = theme().ui;
        let r = theme().radii;
        let l = *self.layout.borrow();
        let items = &menu.completion.items;
        const VISIBLE: usize = 9;
        let row_h = 26.0;
        let first = menu.selected.saturating_sub(VISIBLE - 1);
        let shown = items.len().min(VISIBLE);
        let height = px(row_h * shown as f32 + 8.0 + 24.0);
        // Start the menu where the word being completed starts.
        let word_start = menu.completion.range.start;
        let (wc, wr) = paint
            .hits
            .iter()
            .find(|h| h.2 >= word_start)
            .map_or(paint.cursor, |h| (h.0, h.1));
        let (x, y) = self.cell_pos(wc, wr);
        let below = y + l.cell_h + height < l.bounds.size.height;
        let top = if below {
            y + l.cell_h + px(4.0)
        } else {
            y - height - px(4.0)
        };
        let left = (x - px(34.0)).max(px(8.0));
        let selected_detail = items
            .get(menu.selected)
            .map(|c| crate::prompt::kind_badge(c.kind).1);
        let mut list = div().flex().flex_col().p(px(4.0));
        for (i, c) in items.iter().enumerate().skip(first).take(VISIBLE) {
            let on = i == menu.selected;
            let (badge, _) = crate::prompt::kind_badge(c.kind);
            let badge_color = match c.kind {
                coral_editor::complete::CandKind::Dir => ui.focus,
                coral_editor::complete::CandKind::Branch
                | coral_editor::complete::CandKind::Tag => ui.success_bright,
                coral_editor::complete::CandKind::Script
                | coral_editor::complete::CandKind::Target => ui.warning,
                coral_editor::complete::CandKind::Command => ui.accent,
                _ => ui.text_muted,
            };
            list = list.child(
                div()
                    .id(("cmp", i))
                    .role(gpui::Role::ListBoxOption)
                    .aria_label(SharedString::from(if c.detail.is_empty() {
                        c.label.clone()
                    } else {
                        format!("{}, {}", c.label, c.detail)
                    }))
                    .aria_selected(on)
                    .aria_position_in_set(i + 1)
                    .aria_size_of_set(items.len())
                    .when(on, |d| d.aria_active_descendant())
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(row_h))
                    .px(px(8.0))
                    .rounded(px(r.icon))
                    .border_1()
                    .border_color(rgba(ui.accent, 0.0))
                    .when(on, |d| {
                        d.bg(rgb(ui.accent_bg)).border_color(selection_line(&ui))
                    })
                    .when(!on, |d| d.hover(|d| d.bg(rgb(ui.bg_surface))))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(16.0))
                            .rounded(px(4.0))
                            .bg(rgba(badge_color, 0.16))
                            .text_color(rgb(badge_color))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .child(badge),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .font_family(self.config.font.family.clone())
                            .text_size(px(13.0))
                            .child(highlighted(
                                &c.label,
                                &c.matched,
                                rgb(if on { ui.text_primary } else { ui.text_body }),
                                rgb(ui.accent_fg),
                            )),
                    )
                    .when(!c.detail.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .max_w(px(220.0))
                                .overflow_hidden()
                                .text_ellipsis()
                                .whitespace_nowrap()
                                .text_size(px(11.5))
                                .text_color(rgb(ui.text_muted))
                                .child(c.detail.clone()),
                        )
                    })
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if let Some(m) = v.editor.menu.as_mut() {
                            m.selected = i;
                        }
                        let recent = crate::history::recent();
                        let mods = KeyMods::default();
                        v.editor.key("enter", mods, &recent);
                        cx.notify();
                    })),
            );
        }
        let footer = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(24.0))
            .px(px(12.0))
            .border_t_1()
            .border_color(rgb(ui.track))
            .text_size(px(11.0))
            .text_color(rgb(ui.text_muted))
            .child(format!(
                "{}{}",
                t!(
                    "completions.position",
                    i = menu.selected + 1,
                    total = items.len()
                ),
                selected_detail
                    .map(|d| format!(" · {d}"))
                    .unwrap_or_default()
            ))
            .child(div().flex_1())
            .child(t!("completions.keys"));
        Some(
            div()
                .id("completions")
                .role(gpui::Role::ListBox)
                .aria_label(t!("completions.name"))
                .absolute()
                .top(top)
                .left(left)
                .w(px(440.0))
                .occlude()
                .flex()
                .flex_col()
                .bg(rgba(ui.bg_raised, 0.98))
                .border_1()
                .border_color(rgb(ui.track))
                .rounded(px(r.control))
                .shadow_lg()
                .font_family(UI_FONT)
                .child(list)
                .child(footer),
        )
    }

    /// The Ctrl+R panel, right above the prompt.
    fn history_view(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = self.history_panel.as_ref()?;
        let ui = theme().ui;
        let r = theme().radii;
        let l = *self.layout.borrow();
        let (_, cursor_y) = self.cell_pos(0, self.editor_anchor.1);
        let row_h = 30.0;
        // Header, list padding, footer and border.
        const CHROME: f32 = 48.0 + 8.0 + 30.0 + 2.0;
        // Fewer rows in a short window, so the panel never leaves it.
        let room = f32::from(l.bounds.size.height) - 16.0 - CHROME;
        let visible = ((room / row_h) as usize).clamp(3, 10);
        let height = px(CHROME + row_h * visible as f32);
        let space_above = cursor_y;
        let top = if space_above > height + px(8.0) {
            cursor_y - height - px(6.0)
        } else {
            (cursor_y + l.cell_h + px(6.0))
                .min((l.bounds.size.height - height - px(8.0)).max(px(8.0)))
        };
        let list = p.list();
        let first = p.selected.saturating_sub(visible - 1);
        let mono = self.config.font.family.clone();
        let mut rows = div()
            .flex()
            .flex_col()
            .p(px(4.0))
            .h(px(row_h * visible as f32 + 8.0));
        if p.hits.is_empty() {
            rows = rows.child(
                div()
                    .id("hist-empty")
                    .flex()
                    .items_center()
                    .justify_center()
                    .h_full()
                    .text_size(px(13.0))
                    .text_color(rgb(ui.text_muted))
                    .child(if list.is_empty() && p.here_only {
                        t!("history.empty_here")
                    } else if list.is_empty() {
                        t!("history.empty")
                    } else {
                        t!("history.no_match")
                    }),
            );
        }
        for (pos, (i, matched)) in p.hits.iter().enumerate().skip(first).take(visible) {
            let Some(e) = list.get(*i) else { continue };
            let on = pos == p.selected;
            let first_line = e.command.lines().next().unwrap_or("");
            let more = e.command.contains('\n');
            let (icon, icon_color) = match e.exit {
                Some(0) => ("✓", ui.success_bright),
                Some(_) => ("✕", ui.danger),
                None => ("·", ui.text_muted),
            };
            let mut meta: Vec<String> = Vec::new();
            if !p.here_only
                && let Some(c) = e.cwd.as_deref()
            {
                meta.push(tildify(std::path::Path::new(c)));
            }
            if let Some(code) = e.exit.filter(|c| *c != 0) {
                meta.push(t!("status.code", code = code));
            }
            if let Some(ms) = e.duration_ms.filter(|ms| *ms >= 1000) {
                meta.push(short_duration(Duration::from_millis(ms)));
            }
            let when = crate::history_panel::ago(e.started_at);
            if !when.is_empty() {
                meta.push(when);
            }
            let saved = favorites::find(&e.command, e.cwd.as_deref()).is_some();
            let entry = e.clone();
            let mut spoken = first_line.to_owned();
            if saved {
                spoken.push_str(", ");
                spoken.push_str(t!("favorites.is"));
            }
            if e.exit.is_some_and(|c| c != 0) {
                spoken.push_str(", ");
                spoken.push_str(t!("history.failed"));
            }
            for m in &meta {
                spoken.push_str(", ");
                spoken.push_str(m);
            }
            rows = rows.child(
                div()
                    .id(("hist", pos))
                    .group("hist-row")
                    .role(gpui::Role::ListBoxOption)
                    .aria_label(SharedString::from(spoken))
                    .aria_selected(on)
                    .aria_position_in_set(pos + 1)
                    .aria_size_of_set(p.hits.len())
                    .when(on, |d| d.aria_active_descendant())
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .h(px(row_h))
                    .px(px(10.0))
                    .rounded(px(r.icon))
                    .border_1()
                    .border_color(rgba(ui.accent, 0.0))
                    .when(on, |d| {
                        d.bg(rgb(ui.accent_bg)).border_color(selection_line(&ui))
                    })
                    .when(!on, |d| d.hover(|d| d.bg(rgb(ui.bg_surface))))
                    .child(
                        div()
                            .w(px(12.0))
                            .flex_none()
                            .text_color(rgb(icon_color))
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(12.0))
                            .child(icon),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .font_family(mono.clone())
                            .text_size(px(13.0))
                            .child(highlighted(
                                first_line,
                                matched,
                                rgb(if on { ui.text_primary } else { ui.text_body }),
                                rgb(ui.accent_fg),
                            ))
                            .when(more, |d| {
                                d.child(div().pl(px(4.0)).text_color(rgb(ui.text_muted)).child("…"))
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(300.0))
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_size(px(11.5))
                            .text_color(rgb(ui.text_muted))
                            .child(meta.join(" · ")),
                    )
                    .child(
                        div()
                            .id(("hist-star", pos))
                            .role(gpui::Role::Button)
                            .aria_label(if saved {
                                t!("favorites.change")
                            } else {
                                t!("favorites.save_title")
                            })
                            .flex_none()
                            .w(px(20.0))
                            .text_center()
                            .rounded(px(r.icon))
                            .text_size(px(14.0))
                            .text_color(rgb(if saved { ui.accent_fg } else { ui.text_muted }))
                            // Always there, so the row does not move.
                            .when(!saved && !on, |d| {
                                d.opacity(0.0).group_hover("hist-row", |s| s.opacity(1.0))
                            })
                            .hover(|s| s.text_color(rgb(ui.accent_fg)))
                            .child(if saved { "★" } else { "☆" })
                            .on_click(cx.listener(move |v, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(TerminalEvent::Favorite(v.favorite_entry(&entry)));
                            })),
                    )
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if let Some(p) = v.history_panel.as_mut() {
                            p.selected = pos;
                        }
                        v.history_key("enter", KeyMods::default(), cx);
                    })),
            );
        }
        let tab = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .role(gpui::Role::Tab)
                .aria_label(label)
                .aria_selected(on)
                .px(px(10.0))
                .py(px(3.0))
                .rounded(px(r.toggle))
                .text_size(px(12.0))
                .when(on, |d| {
                    d.bg(rgb(ui.bg_surface)).text_color(rgb(ui.text_primary))
                })
                .when(!on, |d| {
                    d.text_color(rgb(ui.text_muted))
                        .hover(|d| d.text_color(rgb(ui.text_body)))
                })
                .child(label)
        };
        let query: SharedString = if p.query.is_empty() {
            t!("history.search").into()
        } else {
            p.query.clone().into()
        };
        let header =
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .h(px(48.0))
                .px(px(14.0))
                .border_b_1()
                .border_color(rgb(ui.track))
                .child(
                    div()
                        .text_color(rgb(ui.accent_fg))
                        .text_size(px(13.0))
                        .child("⌃R"),
                )
                .child(
                    div()
                        .id("hist-query")
                        .role(gpui::Role::SearchInput)
                        .aria_label(t!("history.search"))
                        .aria_value(p.query.clone())
                        .when(p.hits.is_empty(), |d| d.aria_active_descendant())
                        .flex()
                        .flex_1()
                        .items_center()
                        .min_w_0()
                        .font_family(mono)
                        .text_size(px(14.0))
                        .child(
                            div()
                                .text_color(rgb(if p.query.is_empty() {
                                    ui.text_muted
                                } else {
                                    ui.text_primary
                                }))
                                .child(query),
                        )
                        .child(div().w(px(1.5)).h(px(16.0)).bg(rgb(ui.accent))),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(2.0))
                        .p(px(2.0))
                        .rounded(px(r.toggle))
                        .bg(rgb(ui.bg_base))
                        .child(tab("hist-here", t!("history.here"), p.here_only).on_click(
                            cx.listener(|v, _, _, cx| {
                                if let Some(p) = v.history_panel.as_mut()
                                    && !p.here_only
                                {
                                    p.toggle_scope();
                                }
                                cx.notify();
                            }),
                        ))
                        .child(tab("hist-all", t!("history.all"), !p.here_only).on_click(
                            cx.listener(|v, _, _, cx| {
                                if let Some(p) = v.history_panel.as_mut()
                                    && p.here_only
                                {
                                    p.toggle_scope();
                                }
                                cx.notify();
                            }),
                        )),
                );
        let footer = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .h(px(30.0))
            .px(px(14.0))
            .border_t_1()
            .border_color(rgb(ui.track))
            .text_size(px(11.0))
            .text_color(rgb(ui.text_muted))
            .child(tn!("history.count", list.len()))
            .child(div().flex_1())
            .child(t!("history.keys"));
        Some(
            div()
                .id("history")
                .role(gpui::Role::ListBox)
                .aria_label(t!("history.name"))
                .absolute()
                .top(top)
                .left(px(16.0))
                .right(px(16.0))
                .max_w(px(860.0))
                .occlude()
                .flex()
                .flex_col()
                .bg(rgba(ui.bg_raised, 0.98))
                .border_1()
                .border_color(rgba(ui.accent, 0.45))
                .rounded(px(r.card))
                .shadow_lg()
                .font_family(UI_FONT)
                .child(header)
                .child(rows)
                .child(footer),
        )
    }

    // ---- find -----------------------------------------------------------

    fn open_find(&mut self, _: &act::Find, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        if self.find.is_none() {
            let query = self.last_query.clone();
            self.find = Some(FindState {
                replace_on_type: !query.is_empty(),
                query,
                case_sensitive: false,
                state: SearchState::default(),
                lines: Vec::new(),
                lines_fed_at: None,
                scope: self.selected().and_then(|b| {
                    let (start, end) = self.span(&b)?;
                    Some((start, end, b.command.clone()))
                }),
            });
            self.run_search(cx);
        } else if let Some(f) = self.find.as_mut() {
            f.replace_on_type = !f.query.is_empty();
            // ⌘F again: from one command's output to everything.
            if f.scope.take().is_some() {
                self.run_search(cx);
            }
        }
        cx.notify();
    }

    fn close_find(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.find.take() {
            self.last_query = f.query;
        }
        cx.notify();
    }

    fn find_next(&mut self, _: &act::FindNext, _window: &mut Window, cx: &mut Context<Self>) {
        self.step_find(false, cx);
    }

    fn find_prev(&mut self, _: &act::FindPrevious, _window: &mut Window, cx: &mut Context<Self>) {
        self.step_find(true, cx);
    }

    /// `older` walks up into history; the other direction walks down.
    fn step_find(&mut self, older: bool, cx: &mut Context<Self>) {
        if self.find.is_none() {
            return;
        }
        if self.lines_are_stale() {
            self.run_search(cx);
        }
        let Some(f) = self.find.as_mut() else { return };
        f.replace_on_type = false;
        let m = if older {
            f.state.prev_match()
        } else {
            f.state.next_match()
        };
        if let Some(m) = m {
            self.session.reveal_row(m.row);
        }
        cx.notify();
    }

    fn lines_are_stale(&self) -> bool {
        match (&self.find, &self.snapshot) {
            (Some(f), Some(s)) => f.lines_fed_at != Some(s.fed_at),
            _ => false,
        }
    }

    fn run_search(&mut self, cx: &mut Context<Self>) {
        let stale =
            self.lines_are_stale() || self.find.as_ref().is_some_and(|f| f.lines.is_empty());
        let near_row = self
            .snapshot
            .as_ref()
            .map_or(0, |s| s.viewport_top + u32::from(s.rows).saturating_sub(1));
        let fed_at = self.snapshot.as_ref().map(|s| s.fed_at);
        let lines = stale.then(|| self.session.screen_lines());
        let Some(f) = self.find.as_mut() else { return };
        if let Some(lines) = lines {
            f.lines = lines;
            f.lines_fed_at = fed_at;
        }
        let opts = SearchOptions {
            case_sensitive: f.case_sensitive,
        };
        f.state = match &f.scope {
            // Blank every row outside the block, so rows keep their numbers.
            Some((start, end, _)) => {
                let scoped: Vec<String> = f
                    .lines
                    .iter()
                    .enumerate()
                    .map(|(i, l)| {
                        let i = i as u32;
                        if i >= *start && i < *end {
                            l.clone()
                        } else {
                            String::new()
                        }
                    })
                    .collect();
                SearchState::run(&f.query, opts, &scoped, near_row)
            }
            None => SearchState::run(&f.query, opts, &f.lines, near_row),
        };
        if let Some(m) = f.state.current_match() {
            self.session.reveal_row(m.row);
        }
        cx.notify();
    }

    fn toggle_case(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.find.as_mut() {
            f.case_sensitive = !f.case_sensitive;
            f.replace_on_type = false;
        }
        self.run_search(cx);
    }

    /// Keys while the find bar is open. Returns true when handled.
    fn find_key(&mut self, key: &str, shift: bool, alt: bool, cx: &mut Context<Self>) -> bool {
        match key {
            "escape" => self.close_find(cx),
            "enter" => self.step_find(shift, cx),
            "up" => self.step_find(true, cx),
            "down" => self.step_find(false, cx),
            "c" if alt => self.toggle_case(cx),
            "backspace" => {
                if let Some(f) = self.find.as_mut() {
                    if alt || std::mem::take(&mut f.replace_on_type) {
                        f.query.clear();
                    } else {
                        f.query.pop();
                    }
                }
                self.run_search(cx);
            }
            "tab" | "left" | "right" | "home" | "end" | "pageup" | "pagedown" => {}
            _ => return false,
        }
        true
    }

    fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.typed(cx);
        self.pull_snapshot();
        self.sync_editor(cx);
        if let Some(f) = self.find.as_mut() {
            if std::mem::take(&mut f.replace_on_type) {
                f.query.clear();
            }
            f.query.push_str(&text.replace(['\n', '\r'], " "));
            self.run_search(cx);
            return;
        }
        if let Some(p) = self.history_panel.as_mut() {
            p.type_text(text);
            cx.notify();
            return;
        }
        if self.editing() {
            self.editor.insert(text);
            self.editor_touched();
            cx.notify();
            return;
        }
        self.send_input(text.as_bytes());
    }

    // ---- rendering ------------------------------------------------------

    fn refresh_process(&mut self) {
        if self.process_checked.elapsed() < Duration::from_millis(400) {
            return;
        }
        self.process_checked = Instant::now();
        if let Some(info) = self.session.process_info() {
            let running = !SHELLS.contains(&info.name.as_str());
            match (running, self.running_since) {
                (true, None) => self.running_since = Some(Instant::now()),
                (false, Some(_)) => self.running_since = None,
                _ => {}
            }
            self.branch = info.cwd.as_deref().and_then(crate::git::branch);
            self.process = Some(info);
        }
    }

    fn check_exit(&mut self, cx: &mut Context<Self>) {
        if self.session.has_exited() && !self.exited {
            self.exited = true;
            cx.emit(TerminalEvent::Exited);
        }
        cx.notify();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let before = self.tab_info();
        self.process_checked = Instant::now() - Duration::from_secs(1);
        self.refresh_process();
        if self.session.has_exited() && !self.exited {
            self.exited = true;
            cx.emit(TerminalEvent::Exited);
        }
        let after = self.tab_info();
        // Running time shows in whole seconds, so a running program repaints.
        if before.title != after.title
            || before.subtitle != after.subtitle
            || before.branch != after.branch
            || before.running != after.running
            || before.last_exit != after.last_exit
            || after.running
        {
            cx.notify();
        }
    }

    /// Working directory of the foreground program, for new tabs and panes.
    pub fn cwd(&self) -> Option<std::path::PathBuf> {
        self.session
            .process_info()
            .and_then(|p| p.cwd)
            .or_else(|| self.process.as_ref().and_then(|p| p.cwd.clone()))
    }

    /// In a split tab the focused pane gets an accent line under its header
    /// and the others are drawn a little fainter.
    pub fn set_split(&mut self, split: bool, focused: bool) {
        self.dim = split && !focused;
        self.lead = split && focused;
    }

    pub fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    fn find_bar(&self, f: &FindState, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = theme().ui;
        let r = theme().radii;
        let total = f.state.matches.len();
        let count: SharedString = match (f.query.is_empty(), f.state.current) {
            (true, _) => "".into(),
            (false, Some(i)) => t!("find.position", i = i + 1, total = total).into(),
            (false, None) => t!("find.none").into(),
        };
        let button = |id: &'static str, label: &'static str, name: &'static str, on: bool| {
            div()
                .id(id)
                .role(gpui::Role::Button)
                // The name without its key: «Siguiente (↓)».
                .aria_label(name.split(" (").next().unwrap_or(name))
                .tooltip(crate::workspace::tip(name))
                .flex()
                .items_center()
                .justify_center()
                .size(px(24.0))
                .rounded(px(5.0))
                .border_1()
                .text_size(px(12.0))
                .border_color(if on {
                    rgba(ui.accent, 0.45)
                } else {
                    rgb(ui.border_subtle)
                })
                .bg(if on {
                    rgb(ui.accent_bg)
                } else {
                    rgb(ui.bg_surface)
                })
                .text_color(if on {
                    rgb(ui.accent_fg)
                } else {
                    rgb(ui.text_body)
                })
                .hover(|s| s.bg(rgb(ui.bg_raised)))
                .child(label)
        };
        let query_text: SharedString = if f.query.is_empty() {
            t!("find.placeholder").into()
        } else {
            f.query.clone().into()
        };
        let scope = f.scope.as_ref().map(|(_, _, cmd)| {
            let cmd: SharedString = cmd.lines().next().unwrap_or("").to_owned().into();
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .pt(px(6.0))
                .mt(px(6.0))
                .border_t_1()
                .border_color(rgb(ui.track))
                .text_size(px(12.0))
                .text_color(rgb(ui.text_muted))
                .child(t!("find.only_in"))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .font_family(self.config.font.family.clone())
                        .text_color(rgb(ui.text_body))
                        .child(cmd),
                )
                .child(
                    div()
                        .id("find-widen")
                        .role(gpui::Role::Button)
                        .aria_label(t!("find.everywhere"))
                        .flex()
                        .gap(px(6.0))
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded(px(r.icon))
                        .text_color(rgb(ui.accent_fg))
                        .hover(|s| s.bg(rgb(ui.bg_surface)))
                        .child(t!("find.everywhere"))
                        .child(crate::workspace::kbd("⌘F"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(f) = this.find.as_mut() {
                                f.scope = None;
                            }
                            this.run_search(cx);
                        })),
                )
        });
        let spoken_count = count.to_string();
        div()
            .id("find-bar")
            .role(gpui::Role::Search)
            .aria_label(t!("find.placeholder"))
            .absolute()
            .top(px(10.0))
            .right(px(16.0))
            .w(px(360.0))
            .flex()
            .flex_col()
            .pl(px(12.0))
            .pr(px(6.0))
            .py(px(6.0))
            .bg(rgba(ui.bg_raised, 0.97))
            .border_1()
            .border_color(rgba(ui.accent, 0.55))
            .rounded(px(r.control))
            .shadow_lg()
            .font_family(UI_FONT)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("find-query")
                            .role(gpui::Role::SearchInput)
                            .aria_label(t!("find.text"))
                            .aria_value(f.query.clone())
                            .aria_active_descendant()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .font_family(self.config.font.family.clone())
                            .text_size(px(13.0))
                            .child(
                                div()
                                    .when(f.replace_on_type, |d| {
                                        d.bg(rgba(ui.focus, 0.28)).rounded(px(2.0))
                                    })
                                    .text_color(if f.query.is_empty() {
                                        rgb(ui.text_muted)
                                    } else {
                                        rgb(ui.text_primary)
                                    })
                                    .child(query_text),
                            )
                            .when(!f.replace_on_type, |d| {
                                d.child(div().w(px(1.5)).h(px(16.0)).bg(rgb(ui.accent)))
                            }),
                    )
                    .child(
                        crate::a11y::announce(div().id("find-count"), spoken_count, false)
                            .flex_none()
                            .text_size(px(12.0))
                            .text_color(rgb(ui.text_muted))
                            .child(count),
                    )
                    .child(
                        button("find-case", "Aa", t!("find.case"), f.case_sensitive)
                            .aria_toggled(if f.case_sensitive {
                                gpui::Toggled::True
                            } else {
                                gpui::Toggled::False
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_case(cx))),
                    )
                    .child(
                        button("find-up", "↑", t!("find.previous"), false)
                            .on_click(cx.listener(|this, _, _, cx| this.step_find(true, cx))),
                    )
                    .child(
                        button("find-down", "↓", t!("find.next"), false)
                            .on_click(cx.listener(|this, _, _, cx| this.step_find(false, cx))),
                    )
                    .child(
                        button("find-close", "✕", t!("find.close"), false)
                            .on_click(cx.listener(|this, _, _, cx| this.close_find(cx))),
                    ),
            )
            .children(scope)
    }

    /// The command being written, as a text input where it is drawn. Coral
    /// paints it, so the screen's text does not have it.
    fn command_line_a11y(&self) -> Option<gpui::Stateful<gpui::Div>> {
        let paint = self.editor_paint.as_ref()?;
        let l = *self.layout.borrow();
        let rows = paint.rows.iter().map(|r| r.0);
        let first = rows.clone().min().unwrap_or(self.editor_anchor.1);
        let last = rows.max().unwrap_or(first).max(first);
        let (x, y) = self.cell_pos(0, first);
        let buf = &self.editor.buf;
        let at = buf.cursor();
        let from = buf
            .selection()
            .map_or(at, |r| if r.start == at { r.end } else { r.start });
        // Menus and searches take the keys while they are open.
        let writing =
            self.find.is_none() && self.history_panel.is_none() && self.editor.menu.is_none();
        Some(
            crate::a11y::editable(div().id("command-line"), buf.text().to_owned(), from, at)
                .aria_label(t!("terminal.command"))
                .when(writing, |d| d.aria_active_descendant())
                .absolute()
                .left(x)
                .top(y)
                .right(px(0.0))
                .h(l.cell_h * f32::from(last - first + 1)),
        )
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = theme().ui;
        let info = self.tab_info();
        let scrolled_up = self
            .snapshot
            .as_ref()
            .map(|s| {
                s.total_rows
                    .saturating_sub(s.viewport_top + u32::from(s.rows))
            })
            .filter(|n| *n > 0);
        // How the last command went, for who cannot see its color.
        let result = match (&info.last_command, info.last_exit) {
            _ if info.running => String::new(),
            (Some(c), Some(0)) => t!("terminal.ended_well", command = c),
            (Some(c), Some(n)) => t!("terminal.ended_badly", command = c, code = n),
            _ => String::new(),
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .h(px(40.0))
            .px(px(16.0))
            .border_b_1()
            .border_color(if self.lead {
                selection_line(&ui)
            } else {
                rgba(ui.border_subtle, 0.6)
            })
            .font_family(UI_FONT)
            .text_size(px(12.0))
            .text_color(rgb(ui.text_muted))
            .overflow_hidden()
            .when(!result.is_empty(), |d| {
                d.child(crate::a11y::announce(div().id("last-result"), result, false).size(px(0.0)))
            })
            .when(info.remote, |d| {
                d.child(chip(info.title.clone(), theme().terminal.ansi[6]))
            })
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(if self.dim {
                        ui.text_muted
                    } else {
                        ui.text_body
                    }))
                    .child(match &self.editor.remote {
                        Some((_, dir)) if info.remote => remote_tildify(dir),
                        _ => self.cwd_label(),
                    }),
            )
            .when_some(info.branch.clone(), |d, branch| {
                d.child(chip(branch, theme().terminal.ansi[5]))
            })
            .when(info.running, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(5.0))
                        .px(px(7.0))
                        .py(px(4.0))
                        .rounded(px(theme().radii.bar))
                        .bg(rgb(ui.bg_raised))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(ui.text_body))
                        .child(div().size(px(6.0)).rounded_full().bg(rgb(ui.accent)))
                        .child(info.process.clone()),
                )
            })
            .child(div().flex_1())
            .when_some(scrolled_up, |d, n| {
                d.child(
                    div()
                        .id("back-to-bottom")
                        .role(gpui::Role::Button)
                        .aria_label(t!("terminal.to_bottom"))
                        .aria_keyshortcuts("Command+Down")
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(theme().radii.control))
                        .text_color(rgb(ui.text_body))
                        .hover(|s| s.bg(rgb(ui.bg_raised)))
                        .child(t!("terminal.lines_below", n = thousands(n as usize)))
                        .child(
                            div()
                                .text_color(rgb(ui.accent_fg))
                                .child(t!("terminal.to_bottom_keys")),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session.scroll_to_bottom();
                            cx.notify();
                        })),
                )
            })
    }
}

/// Text with some characters (by char index) drawn in the accent color.
pub(crate) fn highlighted(
    text: &str,
    matched: &[usize],
    base: gpui::Rgba,
    hit: gpui::Rgba,
) -> gpui::Div {
    let mut row = div().flex().flex_none().whitespace_nowrap();
    let mut run = String::new();
    let mut run_hit = false;
    let flush = |row: gpui::Div, run: &mut String, is_hit: bool| {
        if run.is_empty() {
            return row;
        }
        let t = std::mem::take(run);
        row.child(
            div()
                .text_color(if is_hit { hit } else { base })
                .when(is_hit, |d| d.font_weight(FontWeight::BOLD))
                .child(t),
        )
    };
    for (i, ch) in text.chars().enumerate() {
        let h = matched.contains(&i);
        if h != run_hit {
            row = flush(row, &mut run, run_hit);
            run_hit = h;
        }
        run.push(ch);
    }
    flush(row, &mut run, run_hit)
}

/// A folder as people read it: `~/src`.
pub(crate) fn short_folder(dir: &str) -> String {
    tildify(std::path::Path::new(dir))
}

fn chip(label: SharedString, dot: coral_theme::Rgb) -> impl IntoElement {
    let ui = theme().ui;
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.0))
        .px(px(7.0))
        .py(px(4.0))
        .rounded(px(theme().radii.bar))
        .bg(rgb(ui.bg_raised))
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(ui.text_body))
        .child(div().size(px(6.0)).rounded_full().bg(rgb(dot)))
        .child(label)
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A new theme: the shell's colors follow, text already on screen too.
        if !std::ptr::eq(self.colors_for, theme()) {
            self.colors_for = theme();
            self.session.set_colors(theme().terminal);
        }
        self.pull_snapshot();
        self.check_exit(cx);
        self.refresh_process();
        self.record_history();
        self.sync_editor(cx);
        if self.editing()
            && self.last_block() > self.run_after
            && let Some(cmd) = self.run_at_prompt.take()
        {
            self.submit(&cmd);
        }
        self.assist_tick(cx);
        self.editor_paint = None;
        if self.editing()
            && let Some(snap) = self.snapshot.clone()
            // Scrolled up past the prompt: nothing to draw over the output.
            && (snap.cursor.is_some() || snap.at_bottom())
        {
            if let Some(c) = snap.cursor {
                self.editor_anchor = c;
            }
            let recent = crate::history::recent();
            let ghost = self.editor.suggestion(&recent);
            self.editor_paint = Some(self.editor.layout(
                self.editor_anchor,
                snap.cols,
                snap.rows,
                ghost.as_deref(),
                theme(),
            ));
        }
        self.update_problem();

        let ui = theme().ui;
        let entity = cx.entity();
        let snapshot = self.snapshot.clone();
        let session = self.session.clone();
        let layout = self.layout.clone();
        let family: SharedString = self.config.font.family.clone().into();
        let font_size = self.font_size;
        let line_height = self.config.font.line_height;
        let padding = self.config.window.padding;
        let focused = self.focus.is_focused(window);
        let cursor_on = !focused || !self.config.cursor.blink || blink_on(self.typed_at.elapsed());
        let focus = self.focus.clone();
        let cursor_override = match self.config.cursor.shape {
            coral_config::CursorShape::Block => None,
            coral_config::CursorShape::Bar => Some(CursorShape::Bar),
            coral_config::CursorShape::Underline => Some(CursorShape::Underline),
        };
        let (matches, current) = self
            .find
            .as_ref()
            .map(|f| (f.state.matches.clone(), f.state.current_match()))
            .unwrap_or_default();
        let preedit = self.marked.clone();
        let show_scrollbar = self.find.is_some()
            || self
                .drag
                .is_some_and(|d| matches!(d, Drag::Scrollbar { .. }))
            || self.hover_scrollbar
            || self.snapshot.as_ref().is_some_and(|s| !s.at_bottom());
        let scrollbar_hot =
            self.hover_scrollbar || matches!(self.drag, Some(Drag::Scrollbar { .. }));

        let editor_paint = self.editor_paint.clone();
        let editor_bg = (self.config.window.opacity >= 1.0).then(|| rgb(ui.bg_base));
        let selected_block = self.selected_block;
        let hovered_block = self.hovered_block;
        let card = self.block_card(cx);
        let prepaint_layout = layout.clone();
        let prepaint_snapshot = snapshot.clone();
        let grid = canvas(
            move |bounds, window, _cx| {
                let layout = &prepaint_layout;
                let snapshot = &prepaint_snapshot;
                let font = gpui::font(family.clone());
                let fs = px(font_size);
                let ts = window.text_system();
                let font_id = ts.resolve_font(&font);
                let cell_w = ts
                    .advance(font_id, fs, 'm')
                    .map(|s| s.width)
                    .unwrap_or(px(font_size * 0.6));
                let cell_h = px((font_size * line_height).round());
                let pad = px(padding);
                let inner_w: f32 = (bounds.size.width - pad * 2.0).into();
                let inner_h: f32 = (bounds.size.height - pad * 2.0).into();
                let cw: f32 = cell_w.into();
                let ch: f32 = cell_h.into();
                let cols = ((inner_w / cw).floor() as u16).max(10);
                let rows = ((inner_h / ch).floor() as u16).max(3);
                let mut l = layout.borrow_mut();
                if (l.cols, l.rows) != (cols, rows) {
                    let scale = window.scale_factor();
                    session.resize(cols, rows, (cw * scale) as u32, (ch * scale) as u32);
                }
                *l = Layout {
                    bounds,
                    origin: bounds.origin + gpui::point(pad, pad),
                    cell_w,
                    cell_h,
                    cols,
                    rows,
                    scrollbar: snapshot
                        .as_deref()
                        .and_then(|s| paint::scrollbar_for(s, bounds, pad)),
                };
                font
            },
            move |bounds, font, window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, entity.clone()), cx);
                let move_view = entity.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _window, cx| {
                    if phase == DispatchPhase::Bubble {
                        move_view.update(cx, |v, cx| v.on_window_mouse_move(ev, cx));
                    }
                });
                let up_view = entity.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _window, cx| {
                    if phase == DispatchPhase::Bubble {
                        up_view.update(cx, |v, cx| v.on_window_mouse_up(ev, cx));
                    }
                });
                let Some(snap) = snapshot else { return };
                let l = *layout.borrow();
                let ov = Overlays {
                    matches: &matches,
                    current,
                    focused,
                    cursor_on,
                    cursor_shape_override: cursor_override,
                    preedit: preedit.as_deref(),
                    show_scrollbar,
                    scrollbar_hot,
                    selected_block,
                    hovered_block,
                    editor: editor_paint.as_ref(),
                    editor_bg,
                };
                paint::paint_grid(&snap, &l, &font, px(font_size), theme(), &ov, window, cx);
            },
        )
        .size_full();

        div()
            .id("terminal-pane")
            // VoiceOver reads the visible screen as the terminal's value.
            .role(gpui::Role::Terminal)
            .aria_label(SharedString::from(t!(
                "terminal.name",
                title = self.cwd_label()
            )))
            .a11y_synthetic_children({
                let text = self.snapshot.as_ref().map(|s| s.text()).unwrap_or_default();
                move |b| b.parent_node().set_value(text.trim_end().to_owned())
            })
            .key_context("Terminal")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::rerun))
            .on_action(cx.listener(Self::save_favorite))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::open_find))
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_prev))
            .on_action(cx.listener(Self::scroll_to_top))
            .on_action(cx.listener(Self::previous_block))
            .on_action(cx.listener(Self::next_block))
            .on_action(cx.listener(Self::go_to_last_error))
            .on_action(cx.listener(Self::explain_last_error))
            .on_action(cx.listener(Self::show_project))
            .on_action(cx.listener(Self::copy_block_output))
            .on_action(cx.listener(Self::copy_block_command))
            .on_action(cx.listener(Self::scroll_to_bottom))
            .on_action(cx.listener(Self::page_up))
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::font_bigger))
            .on_action(cx.listener(Self::font_smaller))
            .on_action(cx.listener(Self::font_reset))
            .child(self.header(cx))
            .child(
                div()
                    .id("terminal-grid")
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .cursor_text()
                    .when(self.dim, |d| d.opacity(coral_theme::UNFOCUSED_OPACITY))
                    .bg(rgba(ui.bg_base, 0.0))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::on_other_mouse_down))
                    .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_other_mouse_down))
                    .on_scroll(cx.listener(Self::on_scroll))
                    .child(grid)
                    .children(card)
                    .children(self.command_line_a11y())
                    .children(self.welcome_view(cx))
                    .children(self.next_hint_view())
                    .children(self.project_card_view(cx))
                    .children(self.assist_panel_view(cx))
                    .children(self.problem_view(cx))
                    .children(self.completion_menu(cx))
                    .children(self.history_view(cx))
                    .when_some(self.find.as_ref(), |d, f| d.child(self.find_bar(f, cx))),
            )
    }
}

impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let marked = self.marked.as_deref().unwrap_or("");
        let utf16: Vec<u16> = marked.encode_utf16().collect();
        let end = range.end.min(utf16.len());
        let start = range.start.min(end);
        *adjusted_range = Some(start..end);
        Some(String::from_utf16_lossy(&utf16[start..end]))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let len = self
            .marked
            .as_deref()
            .map_or(0, |m| m.encode_utf16().count());
        Some(UTF16Selection {
            range: len..len,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked.as_deref().map(|m| 0..m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = None;
        if !text.is_empty() {
            self.insert_text(text, cx);
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked = (!new_text.is_empty()).then(|| new_text.to_owned());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // The IME candidate window goes under the cursor.
        let snap = self.snapshot.as_ref()?;
        let (x, y) = snap.cursor.unwrap_or((0, snap.rows.saturating_sub(1)));
        Some(self.layout.borrow().cell_bounds(x, y, 1))
    }

    fn character_index_for_point(
        &mut self,
        _point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// `file://host/Users/a%20b` → `/Users/a b`.
pub fn file_url_path(url: &str) -> String {
    let rest = url.strip_prefix("file://").unwrap_or(url);
    let path = rest.find('/').map_or(rest, |i| &rest[i..]);
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
            && let Ok(v) = u8::from_str_radix(&path[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `0,8 s`, `12 s`, `2 min 5 s`, `1 h 4 min`.
pub fn short_duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        return format!("{} ms", ms);
    }
    if ms < 10_000 {
        let tenths = (ms + 50) / 100;
        return coral_i18n::decimal(&format!("{}.{} s", tenths / 10, tenths % 10));
    }
    let s = d.as_secs();
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => {
            if s.is_multiple_of(60) {
                format!("{} min", s / 60)
            } else {
                format!("{} min {} s", s / 60, s % 60)
            }
        }
        _ => format!("{} h {} min", s / 3600, (s % 3600) / 60),
    }
}

/// Local wall-clock time `HH:MM:SS` for Unix seconds.
pub fn clock(unix: u64) -> String {
    let t = unix as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: localtime_r only writes into `tm`.
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return String::new();
    }
    format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
}

#[cfg(test)]
mod tests {
    use super::{Duration, blink_on, file_url_path, short_duration};

    #[test]
    fn a_shell_on_its_own_is_not_a_running_program() {
        use super::bare_shell as b;
        assert!(b("bash"));
        assert!(b("/bin/zsh -l"));
        assert!(!b("bash deploy.sh"));
        assert!(!b("npm run dev"));
        assert!(!b(""));
    }

    #[test]
    fn remote_home_reads_as_tilde() {
        use super::remote_tildify as t;
        assert_eq!(t("/home/ana"), "~");
        assert_eq!(t("/home/ana/src/app"), "~/src/app");
        assert_eq!(t("/root/x"), "~/x");
        assert_eq!(t("/Users/jo"), "~");
        assert_eq!(t("/var/log"), "/var/log");
        assert_eq!(t("/home"), "/home");
        assert_eq!(t("/rootfs"), "/rootfs");
    }

    #[test]
    fn blink_stays_on_while_typing() {
        assert!(blink_on(Duration::from_millis(0)));
        assert!(blink_on(Duration::from_millis(500)));
        assert!(!blink_on(Duration::from_millis(600)));
        assert!(blink_on(Duration::from_millis(1100)));
        assert!(!blink_on(Duration::from_millis(1600)));
    }

    #[test]
    fn file_urls_become_paths() {
        assert_eq!(
            file_url_path("file://mac/Users/ana/Mis%20Cosas"),
            "/Users/ana/Mis Cosas"
        );
        assert_eq!(file_url_path("file://mac/tmp/%E2%9C%93"), "/tmp/✓");
        assert_eq!(file_url_path("file://mac/a%2"), "/a%2");
    }

    #[test]
    fn durations_are_short_and_spanish() {
        coral_i18n::set_for_thread(coral_i18n::Lang::Es);
        assert_eq!(short_duration(Duration::from_millis(80)), "80 ms");
        assert_eq!(short_duration(Duration::from_millis(1240)), "1,2 s");
        assert_eq!(short_duration(Duration::from_secs(42)), "42 s");
        assert_eq!(short_duration(Duration::from_secs(125)), "2 min 5 s");
        assert_eq!(short_duration(Duration::from_secs(3900)), "1 h 5 min");
    }
}
