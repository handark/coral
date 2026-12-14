//! One terminal pane: header, grid, find bar. Owns its shell session.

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
use coral_theme::{CORAL_DARK, Theme};
use coral_vt::{CursorShape, GridSnapshot, ScreenPoint, SelectUnit};
use futures::StreamExt;
use futures::channel::mpsc::unbounded;
use gpui::{
    App, Bounds, ClipboardItem, Context, DispatchPhase, ElementInputHandler, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, ScrollEvent, SharedString, UTF16Selection, Window,
    canvas, div, prelude::*, px,
};

use crate::actions as act;
use crate::input::{KeyMods, Route, route};
use crate::paint::{self, Layout, Overlays, rgb, rgba};

const THEME: &Theme = &CORAL_DARK;
const UI_FONT: &str = ".SystemUIFont";
/// Shell names that mean "nothing running".
const SHELLS: &[&str] = &["zsh", "bash", "fish", "sh", "-zsh", "login"];

/// Emitted when the shell exits, so the window can close the tab.
pub struct Exited;

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Selecting,
    Scrollbar { grab: f32 },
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
}

/// What the sidebar and status bar show for this terminal.
#[derive(Clone, Debug, Default)]
pub struct TabInfo {
    pub title: SharedString,
    pub subtitle: SharedString,
    pub process: SharedString,
    pub running: bool,
    pub cols: u16,
    pub rows: u16,
    pub searching_lines: Option<usize>,
    pub branch: Option<SharedString>,
    /// How long the foreground program has been running.
    pub running_for: Option<Duration>,
}

pub struct TerminalView {
    session: Rc<Session>,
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
    exited: bool,
    _frames: gpui::Task<()>,
    _ticker: gpui::Task<()>,
}

impl EventEmitter<Exited> for TerminalView {}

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

        let mut opts = SessionOptions::new(config.shell(), THEME.terminal);
        opts.scrollback = config.terminal.scrollback;
        if let Some(cwd) = cwd.filter(|p| p.is_dir()) {
            opts.cwd = Some(cwd);
        }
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

        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let font_size = config.font.size;
        Self {
            session: Rc::new(session),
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
            exited: false,
            _frames: frames,
            _ticker: ticker,
        }
    }

    pub fn set_config(&mut self, config: Rc<Config>, cx: &mut Context<Self>) {
        if config.font.size != self.config.font.size {
            self.font_size = config.font.size;
        }
        self.config = config;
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
        TabInfo {
            title: title.into(),
            subtitle: subtitle.into(),
            process: if name.is_empty() {
                "zsh".into()
            } else {
                name.into()
            },
            running,
            cols: snap.map_or(0, |s| s.cols),
            rows: snap.map_or(0, |s| s.rows),
            searching_lines: self.find.as_ref().map(|f| f.lines.len()),
            branch: self.branch.clone().map(Into::into),
            running_for: self.running_since.map(|t| t.elapsed()),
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

    fn on_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let m = ks.modifiers;
        if self.find.is_some() && !m.platform {
            if self.find_key(&ks.key, m.shift, m.alt, cx) {
                cx.stop_propagation();
            }
            return;
        }
        let app_cursor = self.snapshot.as_ref().is_some_and(|s| s.app_cursor);
        let mods = KeyMods {
            ctrl: m.control,
            alt: m.alt,
            shift: m.shift,
            cmd: m.platform,
        };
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

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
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
        let Some(p) = self.screen_point(col, row) else {
            return;
        };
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
            None => {}
        }
    }

    fn on_window_mouse_up(&mut self, _ev: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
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
        if let Some(text) = self.session.selection_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, _: &act::Paste, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            return;
        };
        if let Some(find) = self.find.as_mut() {
            let line = text.lines().next().unwrap_or_default();
            if std::mem::take(&mut find.replace_on_type) {
                find.query.clear();
            }
            find.query.push_str(line);
            self.run_search(cx);
            return;
        }
        let bracketed = self.snapshot.as_ref().is_some_and(|s| s.bracketed_paste);
        self.send_input(&paste::encode(&text, bracketed));
    }

    fn select_all(&mut self, _: &act::SelectAll, _window: &mut Window, cx: &mut Context<Self>) {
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
            });
            self.run_search(cx);
        } else if let Some(f) = self.find.as_mut() {
            f.replace_on_type = !f.query.is_empty();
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
        self.step_find(true, cx);
    }

    fn find_prev(&mut self, _: &act::FindPrevious, _window: &mut Window, cx: &mut Context<Self>) {
        self.step_find(false, cx);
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
        f.state = SearchState::run(&f.query, opts, &f.lines, near_row);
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
            "enter" => self.step_find(!shift, cx),
            "up" => self.step_find(true, cx),
            "down" => self.step_find(false, cx),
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
        if let Some(f) = self.find.as_mut() {
            if std::mem::take(&mut f.replace_on_type) {
                f.query.clear();
            }
            f.query.push_str(&text.replace(['\n', '\r'], " "));
            self.run_search(cx);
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
            cx.emit(Exited);
        }
        cx.notify();
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let before = self.tab_info();
        self.process_checked = Instant::now() - Duration::from_secs(1);
        self.refresh_process();
        if self.session.has_exited() && !self.exited {
            self.exited = true;
            cx.emit(Exited);
        }
        let after = self.tab_info();
        // Running time shows in whole seconds, so a running program repaints.
        if before.title != after.title
            || before.subtitle != after.subtitle
            || before.branch != after.branch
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

    /// Dims the grid when another pane of the tab has focus.
    pub fn set_dim(&mut self, dim: bool) {
        self.dim = dim;
    }

    pub fn contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    fn find_bar(&self, f: &FindState, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = THEME.ui;
        let r = THEME.radii;
        let total = f.state.matches.len();
        let count: SharedString = match (f.query.is_empty(), f.state.current) {
            (true, _) => "".into(),
            (false, Some(i)) => format!("{} de {}", i + 1, total).into(),
            (false, None) => "Sin resultados".into(),
        };
        let button = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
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
            "Buscar en la salida".into()
        } else {
            f.query.clone().into()
        };
        div()
            .absolute()
            .top(px(10.0))
            .right(px(16.0))
            .w(px(360.0))
            .flex()
            .items_center()
            .gap(px(8.0))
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
                div()
                    .flex_none()
                    .text_size(px(12.0))
                    .text_color(rgb(ui.text_muted))
                    .child(count),
            )
            .child(
                button("find-case", "Aa", f.case_sensitive)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_case(cx))),
            )
            .child(
                button("find-up", "↑", false)
                    .on_click(cx.listener(|this, _, _, cx| this.step_find(true, cx))),
            )
            .child(
                button("find-down", "↓", false)
                    .on_click(cx.listener(|this, _, _, cx| this.step_find(false, cx))),
            )
            .child(
                button("find-close", "✕", false)
                    .on_click(cx.listener(|this, _, _, cx| this.close_find(cx))),
            )
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = THEME.ui;
        let info = self.tab_info();
        let scrolled_up = self
            .snapshot
            .as_ref()
            .map(|s| {
                s.total_rows
                    .saturating_sub(s.viewport_top + u32::from(s.rows))
            })
            .filter(|n| *n > 0);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .h(px(40.0))
            .px(px(16.0))
            .border_b_1()
            .border_color(rgba(ui.border_subtle, 0.6))
            .font_family(UI_FONT)
            .text_size(px(12.0))
            .text_color(rgb(ui.text_muted))
            .overflow_hidden()
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(ui.text_body))
                    .child(self.cwd_label()),
            )
            .when_some(info.branch.clone(), |d, branch| {
                d.child(chip(branch, THEME.terminal.ansi[5]))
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
                        .rounded(px(THEME.radii.bar))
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
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(THEME.radii.control))
                        .text_color(rgb(ui.text_body))
                        .hover(|s| s.bg(rgb(ui.bg_raised)))
                        .child(format!("{} líneas abajo", group_thousands(n as usize)))
                        .child(div().text_color(rgb(ui.accent_fg)).child("Ir al final ⌘↓"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session.scroll_to_bottom();
                            cx.notify();
                        })),
                )
            })
    }
}

fn chip(label: SharedString, dot: coral_theme::Rgb) -> impl IntoElement {
    let ui = THEME.ui;
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(5.0))
        .px(px(7.0))
        .py(px(4.0))
        .rounded(px(THEME.radii.bar))
        .bg(rgb(ui.bg_raised))
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(ui.text_body))
        .child(div().size(px(6.0)).rounded_full().bg(rgb(dot)))
        .child(label)
}

/// `12480` → `12 480`, as Spanish typography groups digits.
pub fn group_thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('\u{202f}');
        }
        out.push(ch);
    }
    out
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(s) = self.session.take_snapshot() {
            self.snapshot = Some(Rc::new(s));
        }
        self.check_exit(cx);
        self.refresh_process();

        let ui = THEME.ui;
        let entity = cx.entity();
        let snapshot = self.snapshot.clone();
        let session = self.session.clone();
        let layout = self.layout.clone();
        let family: SharedString = self.config.font.family.clone().into();
        let font_size = self.font_size;
        let line_height = self.config.font.line_height;
        let padding = self.config.window.padding;
        let focused = self.focus.is_focused(window);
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
                    if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left {
                        up_view.update(cx, |v, cx| v.on_window_mouse_up(ev, cx));
                    }
                });
                let Some(snap) = snapshot else { return };
                let l = *layout.borrow();
                let ov = Overlays {
                    matches: &matches,
                    current,
                    focused,
                    cursor_shape_override: cursor_override,
                    preedit: preedit.as_deref(),
                    show_scrollbar,
                    scrollbar_hot,
                };
                paint::paint_grid(&snap, &l, &font, px(font_size), THEME, &ov, window, cx);
            },
        )
        .size_full();

        div()
            .id("terminal-pane")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::open_find))
            .on_action(cx.listener(Self::find_next))
            .on_action(cx.listener(Self::find_prev))
            .on_action(cx.listener(Self::scroll_to_top))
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
                    .when(self.dim, |d| d.opacity(0.62))
                    .bg(rgba(ui.bg_base, 0.0))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_scroll(cx.listener(Self::on_scroll))
                    .child(grid)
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

#[cfg(test)]
mod tests {
    use super::group_thousands;

    #[test]
    fn groups_digits_with_thin_spaces() {
        assert_eq!(group_thousands(7), "7");
        assert_eq!(group_thousands(999), "999");
        assert_eq!(group_thousands(12480), "12\u{202f}480");
        assert_eq!(group_thousands(1234567), "1\u{202f}234\u{202f}567");
    }
}
