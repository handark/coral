//! The window: vertical tabs, each holding a tree of split panes, plus the
//! status bar.

use coral_i18n::{t, thousands, tn};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use coral_config::{Config, ConfigError};
use coral_theme::Theme;
use gpui::{
    AnyElement, AnyView, App, Bounds, Context, Entity, Focusable, FontWeight, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, SharedString, Subscription, Window,
    WindowBackgroundAppearance, canvas, div, prelude::*, px, relative,
};

use crate::actions as act;
use crate::confirm::{Answer, Confirm, Target};
use crate::context_menu::{ContextMenu, Item, MenuEvent};
use crate::favorite_form::FavoriteForm;
use crate::favorites::{Draft, Favorite};
use crate::favorites_panel::{FavoritesPanel, PanelEvent};
use crate::paint::{rgb, rgba, selection_line};
use crate::pane_tree::{Axis, Direction, Node, PaneId};
use crate::session_store::{SavedTab, SavedWindow};
use crate::settings::{Section, SettingsEvent, SettingsView};
use crate::shortcuts::Shortcuts;
use crate::terminal_view::{TabInfo, TerminalEvent, TerminalView, short_duration};
use crate::text_field::{FieldEvent, TextField};

/// The theme every part of the window paints with; it can change at any
/// moment (theme picker, macOS appearance).
fn theme() -> &'static Theme {
    coral_theme::current()
}
const UI_FONT: &str = ".SystemUIFont";
const SIDEBAR_WIDTH: f32 = 220.0;
const SIDEBAR_MIN: f32 = 150.0;
const SIDEBAR_MAX: f32 = 420.0;
/// How wide the zone to grab a divider is.
const GRAB: f32 = 8.0;
const RESIZE_STEP: f32 = 0.05;

pub fn background_for(config: &Config) -> WindowBackgroundAppearance {
    if config.window.opacity >= 1.0 {
        WindowBackgroundAppearance::Opaque
    } else if config.window.blur {
        WindowBackgroundAppearance::Blurred
    } else {
        WindowBackgroundAppearance::Transparent
    }
}

struct Tab {
    tree: Node,
    focused: PaneId,
    zoomed: bool,
    /// The name the user gave it; else it is named after what it does.
    name: Option<String>,
}

/// A divider being dragged.
enum Resizing {
    Sidebar,
    Split {
        path: Vec<bool>,
        axis: Axis,
        /// The space both sides share.
        area: Bounds<Pixels>,
    },
}

/// A small label by the pointer.
struct Tip(SharedString);

/// For `.tooltip(tip("…"))`.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

impl Render for Tip {
    fn render(&mut self, _w: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let ui = theme().ui;
        div()
            .max_w(px(520.0))
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(theme().radii.icon))
            .bg(rgb(ui.bg_raised))
            .border_1()
            .border_color(rgb(ui.track))
            .shadow_md()
            .font_family(UI_FONT)
            .text_size(px(12.0))
            .text_color(rgb(ui.text_body))
            .child(self.0.clone())
    }
}

/// How a pane is doing, from least to most worth a look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum PaneState {
    Idle,
    Done,
    Running,
    Failed,
}

impl PaneState {
    fn of(info: &TabInfo) -> Self {
        match info.last_exit {
            _ if info.running => Self::Running,
            Some(0) => Self::Done,
            Some(_) => Self::Failed,
            None => Self::Idle,
        }
    }
}

/// «3 paneles · otro falló»: how many panes a tab has and what goes on in
/// the ones without focus, which its name and detail don't show.
fn panes_line(total: usize, others: &[PaneState]) -> String {
    let count = |s| others.iter().filter(|o| **o == s).count();
    let mut line = t!("tabs.panes", n = total);
    let (failed, running) = (count(PaneState::Failed), count(PaneState::Running));
    if failed > 0 {
        line.push_str(" · ");
        line.push_str(&tn!("tabs.others_failed", failed));
    }
    if running > 0 {
        line.push_str(" · ");
        line.push_str(&tn!("tabs.others_running", running));
    }
    line
}

struct Pane {
    view: Entity<TerminalView>,
    _subscriptions: [Subscription; 2],
}

pub struct Workspace {
    config: Rc<Config>,
    config_error: Option<ConfigError>,
    /// config.toml was broken when Coral started, so the defaults are in use.
    on_defaults: bool,
    /// Why the chosen theme could not be written to config.toml.
    theme_unsaved: Option<String>,
    /// The question before closing something with programs running.
    confirm: Option<Entity<Confirm>>,
    _confirm_sub: Option<Subscription>,
    tabs: Vec<Tab>,
    active: usize,
    panes: HashMap<PaneId, Pane>,
    next_pane: PaneId,
    sidebar: bool,
    sidebar_width: f32,
    resizing: Option<Resizing>,
    /// The tab whose name is being typed, by its first pane.
    renaming: Option<(PaneId, Entity<TextField>)>,
    _renaming_sub: Option<Subscription>,
    menu: Option<Entity<ContextMenu>>,
    _menu_sub: Option<Subscription>,
    settings: Option<Entity<SettingsView>>,
    _settings_sub: Option<Subscription>,
    /// The theme picker was opened from the settings: go back to them.
    back_to_settings: bool,
    /// The favorite being changed was picked in the list: go back to it.
    back_to_favorites: bool,
    shortcuts: Option<Entity<Shortcuts>>,
    _shortcuts_sub: Option<Subscription>,
    favorites: Option<Entity<FavoritesPanel>>,
    _favorites_sub: Option<Subscription>,
    favorite_form: Option<Entity<FavoriteForm>>,
    _favorite_form_sub: Option<Subscription>,
    palette: Option<Entity<crate::palette::Palette>>,
    _palette_sub: Option<Subscription>,
    theme_picker: Option<Entity<crate::theme_picker::ThemePicker>>,
    about: Option<Entity<crate::about::About>>,
    _about_sub: Option<Subscription>,
    _theme_picker_sub: Option<Subscription>,
    /// The theme config.toml names, when no such theme exists.
    theme_missing: Option<String>,
    _appearance: Option<Subscription>,
}

impl Workspace {
    pub fn new(
        config: Rc<Config>,
        config_error: Option<ConfigError>,
        restore: Option<SavedWindow>,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut ws = Self {
            sidebar: config.window.sidebar,
            config,
            on_defaults: config_error.is_some(),
            config_error,
            theme_unsaved: None,
            confirm: None,
            _confirm_sub: None,
            tabs: Vec::new(),
            active: 0,
            panes: HashMap::new(),
            next_pane: 1,
            sidebar_width: SIDEBAR_WIDTH,
            resizing: None,
            renaming: None,
            _renaming_sub: None,
            menu: None,
            _menu_sub: None,
            settings: None,
            _settings_sub: None,
            back_to_settings: false,
            back_to_favorites: false,
            shortcuts: None,
            _shortcuts_sub: None,
            favorites: None,
            _favorites_sub: None,
            favorite_form: None,
            _favorite_form_sub: None,
            palette: None,
            _palette_sub: None,
            theme_picker: None,
            about: None,
            _about_sub: None,
            _theme_picker_sub: None,
            theme_missing: None,
            _appearance: None,
        };
        // Light and dark themes follow macOS as it changes.
        ws._appearance = Some(cx.observe_window_appearance(window, |ws, _, cx| {
            if ws.theme_picker.is_none() {
                let missing = crate::themes::sync(cx);
                ws.set_theme_missing(missing, cx);
            }
        }));
        // The red button; ⌘W and ⌘Q ask through their actions.
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |ws, cx| ws.may_close(Target::Window, window, cx))
                .unwrap_or(true)
        });
        match restore.filter(|r| !r.tabs.is_empty()) {
            Some(saved) => {
                ws.sidebar = saved.sidebar;
                if let Some(w) = saved.sidebar_width.filter(|w| w.is_finite()) {
                    ws.sidebar_width = w.clamp(SIDEBAR_MIN, SIDEBAR_MAX);
                }
                for tab in saved.tabs {
                    ws.restore_tab(tab, window, cx);
                }
                ws.active = saved.active.min(ws.tabs.len() - 1);
            }
            None => {
                ws.add_tab(cwd, window, cx);
                ws.welcome(cx);
            }
        }
        ws.focus_active(window, cx);
        ws
    }

    // ---- panes and tabs -------------------------------------------------

    fn spawn_pane(
        &mut self,
        cwd: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PaneId {
        let id = self.next_pane;
        self.next_pane += 1;
        let config = self.config.clone();
        let view = cx.new(|cx| TerminalView::new(config, cwd, window, cx));
        let subscriptions = [
            cx.observe(&view, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &view,
                window,
                move |ws, _, ev: &TerminalEvent, window, cx| match ev {
                    TerminalEvent::Exited => ws.close_pane(id, window, cx),
                    TerminalEvent::Menu(at, items) => {
                        let items = items.iter().map(Item::copy).collect();
                        ws.open_menu(*at, items, window, cx);
                    }
                    TerminalEvent::Favorite(draft) => {
                        ws.open_favorite_form(draft.clone(), window, cx);
                    }
                    TerminalEvent::ConnectAi => ws.open_settings(Section::Ai, window, cx),
                },
            ),
        ];
        self.panes.insert(
            id,
            Pane {
                view,
                _subscriptions: subscriptions,
            },
        );
        id
    }

    /// Settings open in a new tab of Coral, in the user's editor, instead of
    /// whatever app macOS has for .toml files. Saving applies them live.
    fn open_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = crate::ensure_config_file();
        let dir = path.parent().map(PathBuf::from);
        self.open_tab_running(dir, config_editor_command(&path), window, cx);
    }

    /// A new tab that runs `command` as soon as its shell is ready.
    fn open_tab_running(
        &mut self,
        cwd: Option<PathBuf>,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.add_tab(cwd, window, cx);
        if let Some(view) = self
            .tabs
            .get(self.active)
            .and_then(|t| self.panes.get(&t.focused))
        {
            view.view.update(cx, |v, _| v.run_when_ready(command));
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    fn add_tab(&mut self, cwd: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.close_light();
        let id = self.spawn_pane(cwd, window, cx);
        let at = (self.active + 1).min(self.tabs.len());
        self.tabs.insert(
            at,
            Tab {
                tree: Node::Leaf(id),
                focused: id,
                zoomed: false,
                name: None,
            },
        );
        self.active = at;
    }

    /// The tab just added, if no command is on its way, offers folders.
    fn welcome(&self, cx: &mut Context<Self>) {
        let id = self.tabs.get(self.active).map(|t| t.focused);
        if let Some(p) = id.and_then(|id| self.panes.get(&id)) {
            p.view.update(cx, |v, cx| v.show_welcome(cx));
        }
    }

    fn restore_tab(&mut self, saved: SavedTab, window: &mut Window, cx: &mut Context<Self>) {
        // Panes get fresh ids; map the saved ones onto them in order.
        let old_ids = saved.tree.panes();
        let mut map = HashMap::new();
        for (i, old) in old_ids.iter().enumerate() {
            let cwd = saved.cwds.get(i).cloned().flatten();
            map.insert(*old, self.spawn_pane(cwd, window, cx));
        }
        let tree = saved.tree.map_ids(&|old| map[&old]);
        let focused = map.get(&saved.focused).copied();
        let focused = focused.unwrap_or_else(|| tree.panes()[0]);
        self.tabs.push(Tab {
            tree,
            focused,
            zoomed: false,
            name: saved.name,
        });
    }

    fn view(&self, id: PaneId) -> Option<&Entity<TerminalView>> {
        self.panes.get(&id).map(|p| &p.view)
    }

    fn focused_view(&self) -> Option<&Entity<TerminalView>> {
        let tab = self.tabs.get(self.active)?;
        self.view(tab.focused)
    }

    fn focused_cwd(&self, cx: &App) -> Option<PathBuf> {
        self.focused_view().and_then(|v| v.read(cx).cwd())
    }

    /// Working directory of the focused pane, for a new window.
    pub fn current_cwd(&self, cx: &App) -> Option<PathBuf> {
        self.focused_cwd(cx)
    }

    fn focus_active(&self, window: &mut Window, cx: &mut Context<Self>) {
        // A pane that ends behind the question must not take the keyboard.
        if let Some(c) = &self.confirm {
            let handle = c.read(cx).focus_handle(cx);
            handle.focus(window, cx);
            cx.notify();
            return;
        }
        if let Some(view) = self.focused_view() {
            let handle = view.read(cx).focus_handle(cx);
            handle.focus(window, cx);
        }
        cx.notify();
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index < self.tabs.len() {
            self.active = index;
            self.focus_active(window, cx);
        }
    }

    /// The programs that closing `target` would stop.
    fn programs_in(&self, target: &Target, cx: &mut Context<Self>) -> Vec<String> {
        let ids: Vec<PaneId> = match target {
            Target::Pane(id) => vec![*id],
            Target::Tab(ids) => ids.clone(),
            Target::Window | Target::Quit => {
                self.tabs.iter().flat_map(|t| t.tree.panes()).collect()
            }
        };
        ids.iter()
            .filter_map(|id| self.view(*id).cloned())
            .filter_map(|v| v.update(cx, |t, _| t.running_program()))
            .collect()
    }

    /// Every program running in this window.
    pub fn running_programs(&self, cx: &mut Context<Self>) -> Vec<String> {
        self.programs_in(&Target::Window, cx)
    }

    /// True when `target` can close right away; otherwise asks first.
    fn may_close(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let running = self.programs_in(&target, cx);
        if running.is_empty() {
            return true;
        }
        self.ask_close(target, running, window, cx);
        false
    }

    /// Asks before stopping `running`; Enter closes, Esc goes back.
    pub fn ask_close(
        &mut self,
        target: Target,
        running: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.palette = None;
        self._palette_sub = None;
        self.about = None;
        self._about_sub = None;
        self.close_light();
        self.end_rename();
        if self.theme_picker.take().is_some() {
            self._theme_picker_sub = None;
            crate::themes::sync(cx);
        }
        let confirm = cx.new(|cx| Confirm::new(target, running, window, cx));
        self._confirm_sub =
            Some(
                cx.subscribe_in(&confirm, window, |ws, _, answer: &Answer, window, cx| {
                    ws.confirm = None;
                    ws._confirm_sub = None;
                    match answer {
                        Answer::Cancel => ws.focus_active(window, cx),
                        Answer::Close(target) => ws.close(target, window, cx),
                    }
                }),
            );
        self.confirm = Some(confirm);
        cx.notify();
    }

    fn close(&mut self, target: &Target, window: &mut Window, cx: &mut Context<Self>) {
        match target {
            Target::Pane(id) => self.close_pane(*id, window, cx),
            Target::Tab(ids) => {
                let at = self
                    .tabs
                    .iter()
                    .position(|t| ids.iter().any(|id| t.tree.contains(*id)));
                if let Some(t) = at {
                    self.close_tab_at(t, window, cx);
                }
            }
            Target::Window => window.remove_window(),
            Target::Quit => cx.quit(),
        }
        // Whatever was asked about may have ended by itself meanwhile.
        if !self.tabs.is_empty() {
            self.focus_active(window, cx);
        }
    }

    /// ⌘W: the focused pane, or the whole tab when it is the only one.
    fn request_close_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        if tab.tree.panes().len() == 1 {
            self.request_close_tab(self.active, window, cx);
            return;
        }
        let target = Target::Pane(tab.focused);
        if self.may_close(target.clone(), window, cx) {
            self.close(&target, window, cx);
        }
    }

    fn request_close_tab(&mut self, t: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(t) else { return };
        let target = Target::Tab(tab.tree.panes());
        if self.may_close(target.clone(), window, cx) {
            self.close(&target, window, cx);
        }
    }

    fn close_pane(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.tabs.iter().position(|t| t.tree.contains(id)) else {
            return;
        };
        self.panes.remove(&id);
        let tab = &mut self.tabs[t];
        let order = tab.tree.panes();
        let pos = order.iter().position(|p| *p == id).unwrap_or(0);
        match tab.tree.clone().remove(id) {
            Some(tree) => {
                if tab.focused == id {
                    let rest = tree.panes();
                    tab.focused = rest[pos.saturating_sub(1).min(rest.len() - 1)];
                }
                tab.tree = tree;
                tab.zoomed = false;
            }
            None => {
                self.tabs.remove(t);
                if self.tabs.is_empty() {
                    window.remove_window();
                    return;
                }
                if self.active >= t && self.active > 0 {
                    self.active -= 1;
                }
            }
        }
        self.focus_active(window, cx);
    }

    fn close_tab_at(&mut self, t: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(t) else { return };
        for id in tab.tree.panes() {
            self.panes.remove(&id);
        }
        self.tabs.remove(t);
        if self.tabs.is_empty() {
            window.remove_window();
            return;
        }
        if self.active >= t && self.active > 0 {
            self.active -= 1;
        }
        self.focus_active(window, cx);
    }

    fn split(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        let cwd = self.focused_cwd(cx);
        let Some(target) = self.tabs.get(self.active).map(|t| t.focused) else {
            return;
        };
        let new = self.spawn_pane(cwd, window, cx);
        let tab = &mut self.tabs[self.active];
        tab.tree.split(target, axis, new);
        tab.focused = new;
        tab.zoomed = false;
        self.focus_active(window, cx);
    }

    fn move_focus(&mut self, dir: Direction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if let Some(next) = tab.tree.neighbor(tab.focused, dir) {
            tab.focused = next;
            tab.zoomed = false;
            self.focus_active(window, cx);
        }
    }

    fn cycle_pane(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        let order = tab.tree.panes();
        let pos = order.iter().position(|p| *p == tab.focused).unwrap_or(0) as isize;
        let next = (pos + step).rem_euclid(order.len() as isize) as usize;
        tab.focused = order[next];
        self.focus_active(window, cx);
    }

    fn grow(&mut self, dir: Direction, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.tree.resize(tab.focused, dir, RESIZE_STEP);
            cx.notify();
        }
    }

    /// Keeps `focused` in step with where keyboard focus really is (a click
    /// in another pane moves it without going through us).
    fn sync_focus(&mut self, window: &Window, cx: &App) {
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        for id in tab.tree.panes() {
            if let Some(p) = self.panes.get(&id)
                && p.view.read(cx).contains_focus(window, cx)
            {
                tab.focused = id;
                return;
            }
        }
    }

    /// A scripted keyboard step in the focused pane (see `demo_step`).
    pub fn demo_step(&self, step: &str, cx: &mut Context<Self>) {
        if let Some(c) = &self.confirm {
            if let Some(key) = step.strip_prefix("key:") {
                c.update(cx, |c, cx| c.key(key, cx));
            }
            return;
        }
        if let (Some(m), Some(key)) = (&self.menu, step.strip_prefix("key:")) {
            m.update(cx, |m, cx| m.key(key, cx));
            return;
        }
        if let (Some(s), Some(key)) = (&self.shortcuts, step.strip_prefix("key:")) {
            s.update(cx, |s, cx| s.key(key, cx));
            return;
        }
        if let Some((_, f)) = &self.renaming {
            if let Some(text) = step.strip_prefix("type:") {
                f.update(cx, |f, cx| f.insert(text, cx));
            } else if let Some(key) = step.strip_prefix("key:") {
                f.update(cx, |f, cx| f.key(key, gpui::Modifiers::default(), cx));
            }
            return;
        }
        if let Some(f) = &self.favorite_form {
            f.update(cx, |f, cx| f.demo_step(step, cx));
            return;
        }
        if let Some(p) = &self.favorites {
            if let Some(text) = step.strip_prefix("type:") {
                p.update(cx, |p, cx| p.insert(text, cx));
            } else if let Some(key) = step.strip_prefix("key:") {
                let plain = key.strip_prefix("cmd-");
                p.update(cx, |p, cx| p.key(plain.unwrap_or(key), plain.is_some(), cx));
            }
            return;
        }
        // `type:` while the palette is open goes to its search field.
        if let (Some(p), Some(text)) = (&self.palette, step.strip_prefix("type:")) {
            p.update(cx, |p, cx| p.insert(text, cx));
            return;
        }
        if let Some(p) = &self.theme_picker {
            if let Some(text) = step.strip_prefix("type:") {
                p.update(cx, |p, cx| p.insert(text, cx));
                return;
            }
            if let Some(key) = step.strip_prefix("key:") {
                p.update(cx, |p, cx| p.demo_key(key, cx));
                return;
            }
        }
        if let (Some(p), Some(key)) = (&self.palette, step.strip_prefix("key:")) {
            p.update(cx, |p, cx| p.demo_key(key, cx));
            return;
        }
        if let Some(v) = self.focused_view() {
            v.update(cx, |t, cx| t.demo_step(step, cx));
        }
    }

    /// Types a command and Enter into the focused pane (scripted demos).
    pub fn type_into_focused(&self, text: &str, cx: &mut Context<Self>) {
        if let Some(v) = self.focused_view() {
            v.update(cx, |t, _| t.type_line(text));
        }
    }

    // ---- config and session ---------------------------------------------

    pub fn apply_config(
        &mut self,
        result: Result<Config, ConfigError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(config) => {
                let config = Rc::new(config);
                window.set_background_appearance(background_for(&config));
                for pane in self.panes.values() {
                    let c = config.clone();
                    pane.view.update(cx, |t, cx| t.set_config(c, cx));
                }
                if config.window.sidebar != self.config.window.sidebar {
                    self.sidebar = config.window.sidebar;
                }
                self.config = config;
                self.config_error = None;
                self.on_defaults = false;
            }
            Err(e) => self.config_error = Some(e),
        }
        cx.notify();
    }

    /// What to save so this window can be reopened as it was.
    pub fn snapshot(&self, cx: &App) -> SavedWindow {
        SavedWindow {
            tabs: self
                .tabs
                .iter()
                .map(|t| SavedTab {
                    cwds: t
                        .tree
                        .panes()
                        .iter()
                        .map(|id| self.view(*id).and_then(|v| v.read(cx).cwd()))
                        .collect(),
                    tree: t.tree.clone(),
                    focused: t.focused,
                    name: t.name.clone(),
                })
                .collect(),
            active: self.active,
            sidebar: self.sidebar,
            sidebar_width: Some(self.sidebar_width),
        }
    }

    pub fn set_theme_missing(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        if self.theme_missing != name {
            self.theme_missing = name;
            cx.notify();
        }
    }

    /// Closes what a new overlay or tab would leave behind.
    fn close_light(&mut self) {
        self.menu = None;
        self._menu_sub = None;
        self.settings = None;
        self._settings_sub = None;
        self.shortcuts = None;
        self._shortcuts_sub = None;
        self.favorites = None;
        self._favorites_sub = None;
        self.favorite_form = None;
        self._favorite_form_sub = None;
    }

    // ---- favorite commands --------------------------------------------------

    fn toggle_favorites(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm.is_some() || self.theme_picker.is_some() {
            return;
        }
        let open = self.favorites.is_some();
        self.close_light();
        self.palette = None;
        self._palette_sub = None;
        if open {
            self.focus_active(window, cx);
            return;
        }
        let mono = self.config.font.family.clone().into();
        let panel = cx.new(|cx| FavoritesPanel::new(mono, window, cx));
        self._favorites_sub =
            Some(
                cx.subscribe_in(&panel, window, |ws, _, ev: &PanelEvent, window, cx| {
                    ws.favorites = None;
                    ws._favorites_sub = None;
                    ws.focus_active(window, cx);
                    match ev {
                        PanelEvent::Dismiss => {}
                        PanelEvent::Run(f, tab) => ws.run_favorite(f, *tab, window, cx),
                        PanelEvent::Change(f) => {
                            let here = ws.focused_cwd(cx);
                            let here = here.map(|d| d.to_string_lossy().into_owned());
                            ws.open_favorite_form(Draft::change(f, here), window, cx);
                            ws.back_to_favorites = true;
                        }
                    }
                }),
            );
        self.favorites = Some(panel);
        cx.notify();
    }

    fn open_favorite_form(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm.is_some() {
            return;
        }
        self.close_light();
        self.back_to_favorites = false;
        let mono = self.config.font.family.clone().into();
        let form = cx.new(|cx| FavoriteForm::new(draft, mono, window, cx));
        self._favorite_form_sub = Some(cx.subscribe_in(
            &form,
            window,
            |ws, _, _: &crate::favorite_form::Close, window, cx| {
                ws.favorite_form = None;
                ws._favorite_form_sub = None;
                ws.focus_active(window, cx);
                if std::mem::take(&mut ws.back_to_favorites) {
                    ws.toggle_favorites(window, cx);
                }
            },
        ));
        self.favorite_form = Some(form);
        cx.notify();
    }

    /// In the focused pane if it is free, else in a new tab.
    fn run_favorite(
        &mut self,
        f: &Favorite,
        new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = f.cwd.as_deref();
        if !(new_tab || f.new_tab)
            && let Some(view) = self.focused_view().cloned()
            && view.update(cx, |v, _| v.run_here(&f.command, folder))
        {
            self.focus_active(window, cx);
            return;
        }
        let dir = folder.map(PathBuf::from).or_else(|| self.focused_cwd(cx));
        let command = match folder {
            // Never in another folder: the shell says this one is gone.
            Some(d) if !std::path::Path::new(d).is_dir() => coral_editor::predict::cd_command(d),
            _ => f.command.clone(),
        };
        self.open_tab_running(dir, command, window, cx);
    }

    // ---- context menu and shortcuts ---------------------------------------

    fn open_menu(
        &mut self,
        at: gpui::Point<Pixels>,
        items: Vec<Item>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.confirm.is_some() {
            return;
        }
        let menu = cx.new(|cx| ContextMenu::new(at, items, window, cx));
        self._menu_sub =
            Some(
                cx.subscribe_in(&menu, window, |ws, _, ev: &MenuEvent, window, cx| {
                    ws.menu = None;
                    ws._menu_sub = None;
                    ws.focus_active(window, cx);
                    if let MenuEvent::Run(action) = ev {
                        let action = action.boxed_clone();
                        window.defer(cx, move |window, cx| window.dispatch_action(action, cx));
                    }
                }),
            );
        self.menu = Some(menu);
        cx.notify();
    }

    fn open_settings(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm.is_some() || self.theme_picker.is_some() {
            return;
        }
        self.close_light();
        self.palette = None;
        let view = cx.new(|cx| SettingsView::new(section, window, cx));
        self._settings_sub =
            Some(
                cx.subscribe_in(&view, window, |ws, _, ev: &SettingsEvent, window, cx| {
                    ws.settings = None;
                    ws._settings_sub = None;
                    ws.focus_active(window, cx);
                    match ev {
                        SettingsEvent::Close => {}
                        SettingsEvent::PickTheme => {
                            ws.toggle_theme_picker(window, cx);
                            ws.back_to_settings = ws.theme_picker.is_some();
                        }
                        SettingsEvent::OpenFile => ws.open_config(window, cx),
                    }
                    cx.notify();
                }),
            );
        self.settings = Some(view);
        cx.notify();
    }

    fn show_shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shortcuts.is_some() || self.confirm.is_some() {
            return;
        }
        self.close_light();
        let view = cx.new(|cx| Shortcuts::new(window, cx));
        self._shortcuts_sub = Some(cx.subscribe_in(
            &view,
            window,
            |ws, _, _: &crate::shortcuts::Close, window, cx| {
                ws.shortcuts = None;
                ws._shortcuts_sub = None;
                ws.focus_active(window, cx);
            },
        ));
        self.shortcuts = Some(view);
        cx.notify();
    }

    // ---- tab names --------------------------------------------------------

    /// The name of a tab: the user's, else what goes on in it.
    fn tab_title(&self, tab: &Tab, info: &TabInfo) -> SharedString {
        tab.name
            .clone()
            .map_or_else(|| info.title.clone(), Into::into)
    }

    /// Types a new name in place of the tab's. Empty goes back to the
    /// automatic one.
    fn rename_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(i) else { return };
        if self.confirm.is_some() {
            return;
        }
        let info = self.tab_info(tab, cx);
        let title = self.tab_title(tab, &info);
        let id = tab.tree.panes()[0];
        self.active = i;
        self.sidebar = true;
        let field = cx.new(|cx| {
            let mut f = TextField::new(t!("tabs.name"), info.title, &title, window, cx);
            f.select_all();
            f
        });
        field.read(cx).focus_handle(cx).focus(window, cx);
        self._renaming_sub =
            Some(
                cx.subscribe_in(&field, window, |ws, _, ev: &FieldEvent, window, cx| {
                    match ev {
                        FieldEvent::Changed => return,
                        FieldEvent::Cancel => ws.end_rename(),
                        FieldEvent::Submit | FieldEvent::Blur => ws.keep_name(cx),
                    }
                    if !matches!(ev, FieldEvent::Blur) {
                        ws.focus_active(window, cx);
                    }
                    cx.notify();
                }),
            );
        self.renaming = Some((id, field));
        cx.notify();
    }

    /// Gives the tab the name typed so far.
    fn keep_name(&mut self, cx: &App) {
        let Some((id, field)) = self.renaming.take() else {
            return;
        };
        self._renaming_sub = None;
        let text = field.read(cx).text().trim().to_owned();
        let Some(i) = self.tabs.iter().position(|t| t.tree.contains(id)) else {
            return;
        };
        // Unchanged, the automatic name stays automatic.
        let auto = self.tab_info(&self.tabs[i], cx).title;
        self.tabs[i].name = (!text.is_empty() && text != auto.as_ref()).then_some(text);
    }

    fn end_rename(&mut self) {
        self.renaming = None;
        self._renaming_sub = None;
    }

    // ---- dividers ---------------------------------------------------------

    fn sidebar_shown(&self, window: &Window) -> f32 {
        // A narrow window keeps at least half for the terminal.
        let half = f32::from(window.viewport_size().width) / 2.0;
        self.sidebar_width.min(half)
    }

    fn drag_divider(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        if ev.pressed_button != Some(MouseButton::Left) {
            self.resizing = None;
            cx.notify();
            return;
        }
        match &self.resizing {
            Some(Resizing::Sidebar) => {
                self.sidebar_width = f32::from(ev.position.x).clamp(SIDEBAR_MIN, SIDEBAR_MAX);
            }
            Some(Resizing::Split { path, axis, area }) => {
                let ratio = match axis {
                    Axis::Horizontal => (ev.position.x - area.left()) / area.size.width,
                    Axis::Vertical => (ev.position.y - area.top()) / area.size.height,
                };
                if ratio.is_finite()
                    && let Some(tab) = self.tabs.get_mut(self.active)
                {
                    tab.tree.set_ratio(path, ratio);
                }
            }
            None => return,
        }
        cx.notify();
    }

    /// The zone over a divider: drag to resize, double click to reset.
    fn divider(
        &self,
        id: impl Into<gpui::ElementId>,
        axis: Axis,
        label: &'static str,
        on_down: impl Fn(&mut Self, usize, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let ui = theme().ui;
        let side = axis == Axis::Horizontal;
        div()
            .id(id)
            .role(gpui::Role::Splitter)
            .aria_label(label)
            .group("divider")
            .absolute()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .when(side, |d| d.w(px(GRAB)).h_full().cursor_col_resize())
            .when(!side, |d| d.h(px(GRAB)).w_full().cursor_row_resize())
            .child(
                div()
                    .when(side, |d| d.w(px(2.0)).h_full())
                    .when(!side, |d| d.h(px(2.0)).w_full())
                    .group_hover("divider", |s| s.bg(rgba(ui.accent, 0.7))),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ws, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    on_down(ws, ev.click_count, cx);
                    cx.notify();
                }),
            )
    }

    /// While a divider moves, the whole window follows the pointer.
    fn drag_cover(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let side = match self.resizing.as_ref()? {
            Resizing::Sidebar => true,
            Resizing::Split { axis, .. } => *axis == Axis::Horizontal,
        };
        let done = |ws: &mut Self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>| {
            ws.resizing = None;
            cx.notify();
        };
        Some(
            div()
                .id("drag-cover")
                .absolute()
                .inset_0()
                .occlude()
                .when(side, |d| d.cursor_col_resize())
                .when(!side, |d| d.cursor_row_resize())
                .on_mouse_move(cx.listener(|ws, ev, _, cx| ws.drag_divider(ev, cx)))
                .on_mouse_up(MouseButton::Left, cx.listener(done))
                .on_mouse_up_out(MouseButton::Left, cx.listener(done)),
        )
    }

    // ---- about ----------------------------------------------------------

    fn show_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.about.is_some() || self.confirm.is_some() {
            return;
        }
        self.close_light();
        let about = cx.new(|cx| crate::about::About::new(window, cx));
        self._about_sub = Some(cx.subscribe_in(
            &about,
            window,
            |ws, _, _: &crate::about::Close, window, cx| {
                ws.about = None;
                ws._about_sub = None;
                ws.focus_active(window, cx);
                cx.notify();
            },
        ));
        self.about = Some(about);
        cx.notify();
    }

    // ---- theme picker ---------------------------------------------------

    fn toggle_theme_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm.is_some() {
            return;
        }
        if self.theme_picker.take().is_some() {
            self._theme_picker_sub = None;
            crate::themes::sync(cx);
            self.focus_active(window, cx);
            return;
        }
        self.palette = None;
        self._palette_sub = None;
        self.close_light();
        let picker = cx.new(|cx| crate::theme_picker::ThemePicker::new(window, cx));
        self._theme_picker_sub = Some(cx.subscribe_in(
            &picker,
            window,
            |ws, _, ev: &crate::theme_picker::PickerEvent, window, cx| {
                use crate::theme_picker::PickerEvent;
                match ev {
                    PickerEvent::Preview(t) => {
                        crate::themes::show(t, cx);
                        return;
                    }
                    PickerEvent::Choose(name) => {
                        ws.theme_unsaved =
                            crate::themes::save(name, cx).err().map(|e| e.to_string());
                        ws.theme_missing = None;
                    }
                    PickerEvent::Cancel => {
                        crate::themes::sync(cx);
                    }
                }
                ws.theme_picker = None;
                ws._theme_picker_sub = None;
                ws.focus_active(window, cx);
                if std::mem::take(&mut ws.back_to_settings) {
                    ws.open_settings(Section::Look, window, cx);
                }
                cx.notify();
            },
        ));
        self.theme_picker = Some(picker);
        cx.notify();
    }

    // ---- palette --------------------------------------------------------

    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm.is_some() {
            return;
        }
        if self.palette.take().is_some() {
            self._palette_sub = None;
            self.focus_active(window, cx);
            return;
        }
        self.close_light();
        let palette = cx.new(|cx| crate::palette::Palette::new(window, cx));
        self._palette_sub = Some(cx.subscribe_in(
            &palette,
            window,
            |ws, _, ev: &crate::palette::PaletteEvent, window, cx| {
                ws.palette = None;
                ws._palette_sub = None;
                ws.focus_active(window, cx);
                if let crate::palette::PaletteEvent::Run(action) = ev {
                    let action = action.boxed_clone();
                    window.defer(cx, move |window, cx| {
                        window.dispatch_action(action, cx);
                    });
                }
            },
        ));
        self.palette = Some(palette);
        cx.notify();
    }

    // ---- rendering ------------------------------------------------------

    fn tab_info(&self, tab: &Tab, cx: &App) -> TabInfo {
        self.view(tab.focused)
            .map(|v| v.read(cx).tab_info())
            .unwrap_or_default()
    }

    fn render_node(&self, node: &Node, path: &[bool], cx: &mut Context<Self>) -> AnyElement {
        let ui = theme().ui;
        match node {
            Node::Leaf(id) => match self.view(*id) {
                Some(v) => div()
                    .flex()
                    .size_full()
                    .min_w_0()
                    .min_h_0()
                    .child(v.clone())
                    .into_any_element(),
                None => div().into_any_element(),
            },
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let horizontal = *axis == Axis::Horizontal;
                let a = div()
                    .flex()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .when(horizontal, |d| d.h_full().w(relative(*ratio)))
                    .when(!horizontal, |d| d.w_full().h(relative(*ratio)))
                    .child(self.render_node(first, &[path, &[false]].concat(), cx));
                let b = div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .border_color(rgb(ui.border_subtle))
                    .when(horizontal, |d| d.h_full().border_l_1())
                    .when(!horizontal, |d| d.w_full().border_t_1())
                    .child(self.render_node(second, &[path, &[true]].concat(), cx));
                let area = Rc::new(std::cell::Cell::new(Bounds::default()));
                let measured = area.clone();
                let (axis, at) = (*axis, path.to_vec());
                let id = path.iter().fold(1usize, |n, b| n * 2 + usize::from(*b));
                let grab = self
                    .divider(
                        ("divider", id),
                        axis,
                        t!("tabs.divider"),
                        move |ws, clicks, _| {
                            if clicks > 1 {
                                if let Some(t) = ws.tabs.get_mut(ws.active) {
                                    t.tree.set_ratio(&at, 0.5);
                                }
                                ws.resizing = None;
                                return;
                            }
                            ws.resizing = Some(Resizing::Split {
                                path: at.clone(),
                                axis,
                                area: area.get(),
                            });
                        },
                        cx,
                    )
                    // Mostly over the second pane: the first one's
                    // scrollbar ends right before the divider.
                    .when(horizontal, |d| d.left(relative(*ratio)).ml(px(-2.0)))
                    .when(!horizontal, |d| d.top(relative(*ratio)).mt(px(-GRAB / 2.0)));
                div()
                    .flex()
                    .size_full()
                    .relative()
                    .when(horizontal, |d| d.flex_row())
                    .when(!horizontal, |d| d.flex_col())
                    .child(
                        canvas(move |b, _, _| measured.set(b), |_, _, _, _| {})
                            .absolute()
                            .size_full(),
                    )
                    .child(a)
                    .child(b)
                    .child(grab)
                    .into_any_element()
            }
        }
    }

    fn sidebar(&self, width: f32, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let ui = theme().ui;
        let r = theme().radii;
        let opacity = self.config.window.opacity;
        let titles: Vec<SharedString> = self
            .tabs
            .iter()
            .map(|t| self.tab_title(t, &self.tab_info(t, cx)))
            .collect();
        let mut list = div().flex().flex_col().gap(px(4.0));
        for (i, tab) in self.tabs.iter().enumerate() {
            let info = self.tab_info(tab, cx);
            let title = titles[i].clone();
            let repeated = titles.iter().filter(|t| **t == title).count() > 1;
            let renaming = self
                .renaming
                .as_ref()
                .filter(|(id, _)| tab.tree.contains(*id))
                .map(|(_, f)| f.clone());
            let selected = i == self.active;
            let panes = tab.tree.panes().len();
            let others: Vec<PaneState> = tab
                .tree
                .panes()
                .into_iter()
                .filter(|id| *id != tab.focused)
                .filter_map(|id| self.view(id))
                .map(|v| PaneState::of(&v.read(cx).tab_info()))
                .collect();
            let other_failed = others.contains(&PaneState::Failed);
            let state = others
                .iter()
                .copied()
                .fold(PaneState::of(&info), PaneState::max);
            let detail: SharedString = if info.running {
                match info.running_for.filter(|d| *d >= Duration::from_secs(10)) {
                    Some(d) => format!("{} · {}", info.process, human_duration(d)).into(),
                    None => t!("tabs.running", process = info.process).into(),
                }
            } else if let Some(code) = info.last_exit.filter(|c| *c != 0) {
                t!("tabs.failed", code = code).into()
            } else if info.remote {
                format!("ssh · {}", info.subtitle).into()
            } else if let Some(last) = info.last_command.clone().filter(|_| repeated) {
                // Two tabs in one folder: what they did tells them apart.
                last
            } else {
                match &info.branch {
                    Some(b) => format!("{b} · {}", info.subtitle).into(),
                    // Home folder: "~" twice says nothing; name the shell.
                    None if info.subtitle == info.title => info.process.clone(),
                    None => info.subtitle.clone(),
                }
            };
            let shortcut: SharedString = match i {
                0..=7 => format!("⌘{}", i + 1).into(),
                _ => "".into(),
            };
            let mut tip = title.to_string();
            if info.subtitle != title {
                tip.push_str(&format!(" · {}", info.subtitle));
            }
            if let Some(c) = &info.last_command {
                tip.push_str(" · ");
                tip.push_str(&t!("tabs.last", command = c));
            }
            let tip = SharedString::from(tip);
            let group: SharedString = format!("tab-{i}").into();
            list = list.child(
                div()
                    .id(("tab", i))
                    .role(gpui::Role::Tab)
                    .aria_label(SharedString::from(if panes > 1 {
                        format!("{title}, {detail}, {}", panes_line(panes, &others))
                    } else {
                        format!("{title}, {detail}")
                    }))
                    .aria_selected(selected)
                    .group(group.clone())
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .p(px(8.0))
                    .rounded(px(r.control))
                    .border_1()
                    .border_color(if selected {
                        selection_line(&ui)
                    } else {
                        rgba(ui.border_subtle, 0.0)
                    })
                    .when(selected, |d| d.bg(rgb(ui.accent_bg)))
                    .when(!selected, |d| d.hover(|s| s.bg(rgba(ui.bg_raised, 0.6))))
                    .on_click(cx.listener(move |ws, ev: &gpui::ClickEvent, window, cx| {
                        if ev.click_count() == 2 {
                            ws.rename_tab(i, window, cx);
                        } else if ev.click_count() == 1 {
                            ws.activate(i, window, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |ws, ev: &MouseDownEvent, window, cx| {
                            ws.activate(i, window, cx);
                            let items = vec![
                                Item::new(t!("action.rename"), "⌘⇧R", true, act::RenameTab),
                                Item::new(t!("action.new_tab"), "⌘T", true, act::NewTab),
                                Item::Separator,
                                Item::new(t!("action.close_tab"), "⌘⇧W", true, act::CloseTab),
                            ];
                            ws.open_menu(ev.position, items, window, cx);
                        }),
                    )
                    .when(renaming.is_none(), |d| d.tooltip(self::tip(tip.clone())))
                    .child(
                        div()
                            .flex_none()
                            .mt(px(5.0))
                            .size(px(8.0))
                            .rounded_full()
                            .when(state == PaneState::Running, |d| {
                                d.bg(rgb(ui.accent))
                                    .border_2()
                                    .border_color(rgba(ui.accent, 0.18))
                            })
                            .when(state != PaneState::Running, |d| {
                                d.bg(rgb(match state {
                                    PaneState::Failed => ui.danger,
                                    PaneState::Done => ui.success,
                                    _ => ui.track_strong,
                                }))
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .text_size(px(13.0))
                                    .line_height(px(17.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(ui.text_primary))
                                    .map(|d| match renaming {
                                        Some(field) => d
                                            .mx(px(-4.0))
                                            .px(px(3.0))
                                            .rounded(px(r.icon))
                                            .bg(rgb(ui.bg_base))
                                            .border_1()
                                            .border_color(rgb(ui.focus))
                                            .child(field),
                                        None => d.child(title),
                                    }),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .text_size(px(12.0))
                                    .line_height(px(16.0))
                                    .text_color(rgb(ui.text_muted))
                                    .child(detail),
                            )
                            .when(panes > 1, |d| {
                                d.child(
                                    div()
                                        .text_size(px(11.0))
                                        .line_height(px(15.0))
                                        .truncate()
                                        .text_color(rgb(if other_failed {
                                            ui.danger
                                        } else {
                                            ui.text_muted
                                        }))
                                        .child(panes_line(panes, &others)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .mt(px(1.0))
                            .child(
                                div()
                                    .group_hover(group.clone(), |s| s.invisible())
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(ui.text_muted))
                                    .child(shortcut),
                            )
                            .child(
                                div()
                                    .id(("close-tab", i))
                                    .role(gpui::Role::Button)
                                    .aria_label(t!("tabs.close"))
                                    .absolute()
                                    .invisible()
                                    .group_hover(group, |s| s.visible())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(18.0))
                                    .rounded(px(r.icon))
                                    .text_size(px(11.0))
                                    .text_color(rgb(ui.text_body))
                                    .hover(|s| s.bg(rgb(ui.bg_raised)))
                                    .child("✕")
                                    .on_click(cx.listener(move |ws, _, window, cx| {
                                        cx.stop_propagation();
                                        ws.request_close_tab(i, window, cx);
                                    })),
                            ),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .h_full()
            .pt(px(48.0))
            .px(px(8.0))
            .pb(px(12.0))
            .gap(px(4.0))
            .bg(rgba(ui.bg_surface, 0.55 * opacity))
            .border_r_1()
            .border_color(rgb(ui.border_subtle))
            .font_family(UI_FONT)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .mx(px(4.0))
                    .mb(px(4.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(ui.text_muted))
                    .child(t!("tabs.title"))
                    .child(kbd("⌘T")),
            )
            .child(
                div()
                    .id("tab-list")
                    .role(gpui::Role::TabList)
                    .aria_label(t!("tabs.title"))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(list),
            )
            .child(
                div()
                    .id("new-tab")
                    .role(gpui::Role::Button)
                    .aria_label(t!("tabs.new"))
                    .aria_keyshortcuts("Command+T")
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .p(px(8.0))
                    .rounded(px(r.control))
                    .border_1()
                    .border_dashed()
                    .border_color(rgb(ui.border_subtle))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(ui.text_muted))
                    .hover(|s| {
                        s.text_color(rgb(ui.text_primary))
                            .bg(rgba(ui.bg_raised, 0.5))
                    })
                    .child(
                        div()
                            .text_color(rgb(ui.accent))
                            .font_weight(FontWeight::BOLD)
                            .child("+"),
                    )
                    .child(t!("tabs.new"))
                    .on_click(cx.listener(|ws, _, window, cx| {
                        let cwd = ws.focused_cwd(cx);
                        ws.add_tab(cwd, window, cx);
                        ws.welcome(cx);
                        ws.focus_active(window, cx);
                    })),
            )
    }

    fn status_bar(&self, info: &TabInfo, tab: &Tab) -> impl IntoElement {
        let ui = theme().ui;
        let left: SharedString = match (info.searching_lines, &info.selected_block) {
            (Some(n), _) => t!("status.searching", n = thousands(n)).into(),
            (None, Some(b)) => {
                let mut s = t!(
                    "status.command",
                    command = b.command.lines().next().unwrap_or("")
                );
                if let Some(code) = b.exit.filter(|c| *c != 0) {
                    s.push_str(" · ");
                    s.push_str(&t!("status.code", code = code));
                }
                if let Some(d) = b.duration {
                    s.push_str(&format!(" · {}", short_duration(d)));
                }
                s.into()
            }
            (None, None) if info.remote => format!("ssh · {}", info.title).into(),
            (None, None) => info.process.clone(),
        };
        let block_hints = info.searching_lines.is_none() && info.selected_block.is_some();
        let panes = tab.tree.panes().len();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(16.0))
            .h(px(26.0))
            .px(px(16.0))
            .border_t_1()
            .border_color(rgb(ui.border_subtle))
            .bg(rgba(ui.bg_base, 0.6 * self.config.window.opacity))
            .font_family(UI_FONT)
            .text_size(px(12.0))
            .text_color(rgb(ui.text_muted))
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(left),
            )
            .when(tab.zoomed && panes > 1, |d| {
                d.child(
                    div()
                        .text_color(rgb(ui.accent_fg))
                        .child(t!("status.zoomed", n = panes)),
                )
            })
            .child(div().flex_1())
            .when(info.searching_lines.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(kbd("↩"))
                        .child(t!("status.next"))
                        .child(kbd("⇧↩"))
                        .child(t!("status.previous"))
                        .child(kbd("esc"))
                        .child(t!("status.close")),
                )
            })
            .when(block_hints, |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(kbd("⌘⇧C"))
                        .child(t!("status.copy_output"))
                        .child(kbd("⌘⌥C"))
                        .child(t!("status.copy_command"))
                        .child(kbd("⌘F"))
                        .child(t!("status.find_here"))
                        .child(kbd("esc"))
                        .child(t!("status.deselect")),
                )
            })
            .when(info.searching_lines.is_none() && !block_hints, |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(kbd("⌘⇧P"))
                        .child(t!("status.commands")),
                )
            })
            .child("UTF-8")
            .when(info.cols > 0, |d| {
                d.child(format!("{}×{}", info.cols, info.rows))
            })
    }

    fn theme_banner(&self, name: &str) -> impl IntoElement {
        banner(
            "theme-banner",
            theme().ui.warning,
            t!("banner.theme", name = name),
            t!("banner.theme_text", name = theme().name),
        )
    }

    fn config_banner(&self, e: &ConfigError, cx: &mut Context<Self>) -> impl IntoElement {
        let using = if self.on_defaults {
            t!("banner.on_defaults")
        } else {
            t!("banner.on_previous")
        };
        banner(
            "config-banner",
            theme().ui.danger,
            t!("banner.config").into(),
            format!("{}. {using}", capitalized(&e.message)),
        )
        .child(
            banner_button("config-open", t!("banner.open_config"))
                .on_click(cx.listener(|ws, _, window, cx| ws.open_config(window, cx))),
        )
    }

    fn unsaved_banner(&self, why: &str, cx: &mut Context<Self>) -> impl IntoElement {
        banner(
            "unsaved-banner",
            theme().ui.warning,
            t!("banner.unsaved").into(),
            t!("banner.unsaved_text", why = why),
        )
        .child(
            banner_button("unsaved-close", t!("banner.ok")).on_click(cx.listener(
                |ws, _, _, cx| {
                    ws.theme_unsaved = None;
                    cx.notify();
                },
            )),
        )
    }
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// A notice across the top of the window.
fn banner(
    id: &'static str,
    color: coral_theme::Rgb,
    title: String,
    text: String,
) -> gpui::Stateful<gpui::Div> {
    let ui = theme().ui;
    crate::a11y::announce(div().id(id), format!("{title}. {text}"), true)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.0))
        .px(px(16.0))
        .py(px(8.0))
        .bg(rgba(color, 0.08))
        .border_b_1()
        .border_color(rgba(color, 0.3))
        .font_family(UI_FONT)
        .text_size(px(12.0))
        .text_color(rgb(ui.text_body))
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(color))
                .child(title),
        )
        .child(div().flex_1().min_w_0().truncate().child(text))
}

fn banner_button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    let ui = theme().ui;
    div()
        .id(id)
        .role(gpui::Role::Button)
        .aria_label(label)
        .flex_none()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(theme().radii.icon))
        .border_1()
        .border_color(rgb(ui.track_strong))
        .cursor_pointer()
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(ui.text_primary))
        .hover(|s| s.bg(rgb(ui.bg_raised)))
        .child(label)
}

/// `75 s` → `1 min`, `2 h 5 min`.
pub fn human_duration(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s / 60),
        _ => {
            let m = (s % 3600) / 60;
            if m == 0 {
                format!("{} h", s / 3600)
            } else {
                format!("{} h {m} min", s / 3600)
            }
        }
    }
}

pub fn kbd(label: &'static str) -> impl IntoElement {
    let ui = theme().ui;
    div()
        .px(px(5.0))
        .rounded(px(theme().radii.icon))
        .bg(rgb(ui.bg_raised))
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(ui.text_muted))
        .child(label)
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = theme().ui;
        // A click elsewhere, or anything else that takes the keyboard.
        if let Some((_, f)) = &self.renaming
            && !f.read(cx).focus_handle(cx).is_focused(window)
        {
            self.keep_name(cx);
        }
        if self.palette.is_none()
            && self.theme_picker.is_none()
            && self.about.is_none()
            && self.confirm.is_none()
            && self.menu.is_none()
            && self.shortcuts.is_none()
            && self.settings.is_none()
            && self.favorites.is_none()
            && self.favorite_form.is_none()
            && self.renaming.is_none()
        {
            self.sync_focus(window, cx);
        }
        let Some(tab) = self.tabs.get(self.active) else {
            return div().into_any_element();
        };

        // Dim the panes that don't have focus when a tab is split.
        let multi = tab.tree.panes().len() > 1;
        for id in tab.tree.panes() {
            if let Some(v) = self.view(id) {
                let focused = id == tab.focused;
                v.update(cx, |t, _| t.set_split(multi, focused));
            }
        }

        let info = self.tab_info(tab, cx);
        window.set_window_title(&self.tab_title(tab, &info));
        let sidebar_width = self.sidebar_shown(window);
        let opacity = self.config.window.opacity;
        let content = if tab.zoomed {
            self.render_node(&Node::Leaf(tab.focused), &[], cx)
        } else {
            self.render_node(&tab.tree, &[], cx)
        };
        let status = self.status_bar(&info, tab);

        div()
            .key_context("Workspace")
            .flex()
            .size_full()
            .relative()
            .bg(rgba(ui.bg_base, opacity))
            .text_color(rgb(ui.text_primary))
            .on_action(cx.listener(|ws, _: &act::OpenConfig, window, cx| {
                ws.open_config(window, cx);
            }))
            .on_action(cx.listener(|ws, a: &act::ConnectSsh, window, cx| {
                ws.open_tab_running(None, format!("ssh {}", a.args), window, cx);
            }))
            .on_action(cx.listener(|ws, _: &act::NewTab, window, cx| {
                let cwd = ws.focused_cwd(cx);
                ws.add_tab(cwd, window, cx);
                ws.welcome(cx);
                ws.focus_active(window, cx);
            }))
            .on_action(cx.listener(|ws, _: &act::ClosePane, window, cx| {
                ws.request_close_pane(window, cx);
            }))
            .on_action(cx.listener(|ws, _: &act::CloseTab, window, cx| {
                ws.request_close_tab(ws.active, window, cx)
            }))
            .on_action(cx.listener(|ws, _: &act::NextTab, window, cx| {
                let n = ws.tabs.len();
                ws.activate((ws.active + 1) % n, window, cx)
            }))
            .on_action(cx.listener(|ws, _: &act::PreviousTab, window, cx| {
                let n = ws.tabs.len();
                ws.activate((ws.active + n - 1) % n, window, cx)
            }))
            .on_action(cx.listener(|ws, _: &act::ActivateTab1, w, cx| ws.activate(0, w, cx)))
            .on_action(cx.listener(|ws, _: &act::ActivateTab2, w, cx| ws.activate(1, w, cx)))
            .on_action(cx.listener(|ws, _: &act::ActivateTab3, w, cx| ws.activate(2, w, cx)))
            .on_action(cx.listener(|ws, _: &act::ActivateTab4, w, cx| ws.activate(3, w, cx)))
            .on_action(cx.listener(|ws, _: &act::ActivateTab5, w, cx| ws.activate(4, w, cx)))
            .on_action(cx.listener(|ws, _: &act::ActivateTab6, w, cx| ws.activate(5, w, cx)))
            .on_action(cx.listener(|ws, _: &act::ActivateTab7, w, cx| ws.activate(6, w, cx)))
            .on_action(cx.listener(|ws, _: &act::ActivateTab8, w, cx| ws.activate(7, w, cx)))
            .on_action(cx.listener(|ws, _: &act::ActivateLastTab, w, cx| {
                let last = ws.tabs.len().saturating_sub(1);
                ws.activate(last, w, cx)
            }))
            .on_action(
                cx.listener(|ws, _: &act::SplitRight, w, cx| ws.split(Axis::Horizontal, w, cx)),
            )
            .on_action(cx.listener(|ws, _: &act::SplitDown, w, cx| ws.split(Axis::Vertical, w, cx)))
            .on_action(
                cx.listener(|ws, _: &act::FocusLeft, w, cx| ws.move_focus(Direction::Left, w, cx)),
            )
            .on_action(
                cx.listener(|ws, _: &act::FocusRight, w, cx| {
                    ws.move_focus(Direction::Right, w, cx)
                }),
            )
            .on_action(
                cx.listener(|ws, _: &act::FocusUp, w, cx| ws.move_focus(Direction::Up, w, cx)),
            )
            .on_action(
                cx.listener(|ws, _: &act::FocusDown, w, cx| ws.move_focus(Direction::Down, w, cx)),
            )
            .on_action(cx.listener(|ws, _: &act::FocusNextPane, w, cx| ws.cycle_pane(1, w, cx)))
            .on_action(
                cx.listener(|ws, _: &act::FocusPreviousPane, w, cx| ws.cycle_pane(-1, w, cx)),
            )
            .on_action(cx.listener(|ws, _: &act::GrowLeft, _, cx| ws.grow(Direction::Left, cx)))
            .on_action(cx.listener(|ws, _: &act::GrowRight, _, cx| ws.grow(Direction::Right, cx)))
            .on_action(cx.listener(|ws, _: &act::GrowUp, _, cx| ws.grow(Direction::Up, cx)))
            .on_action(cx.listener(|ws, _: &act::GrowDown, _, cx| ws.grow(Direction::Down, cx)))
            .on_action(cx.listener(|ws, _: &act::EqualizePanes, _, cx| {
                if let Some(t) = ws.tabs.get_mut(ws.active) {
                    t.tree.equalize();
                }
                cx.notify();
            }))
            .on_action(cx.listener(|ws, _: &act::ToggleZoomPane, _, cx| {
                if let Some(t) = ws.tabs.get_mut(ws.active)
                    && t.tree.panes().len() > 1
                {
                    t.zoomed = !t.zoomed;
                }
                cx.notify();
            }))
            .on_action(cx.listener(|ws, _: &act::ToggleSidebar, _, cx| {
                ws.sidebar = !ws.sidebar;
                cx.notify();
            }))
            .on_action(cx.listener(|ws, _: &act::CommandPalette, w, cx| ws.toggle_palette(w, cx)))
            .on_action(cx.listener(|ws, _: &act::ShowFavorites, w, cx| ws.toggle_favorites(w, cx)))
            .on_action(cx.listener(|ws, a: &act::RunFavorite, w, cx| {
                ws.run_favorite(&a.favorite, false, w, cx);
            }))
            .on_action(cx.listener(|ws, _: &act::SelectTheme, w, cx| ws.toggle_theme_picker(w, cx)))
            .on_action(cx.listener(|ws, _: &act::RenameTab, w, cx| ws.rename_tab(ws.active, w, cx)))
            .on_action(cx.listener(|ws, _: &act::OpenSettings, w, cx| {
                ws.open_settings(Section::Look, w, cx);
            }))
            .on_action(cx.listener(|ws, _: &act::SetupAiKey, w, cx| {
                ws.open_settings(Section::Ai, w, cx);
            }))
            .on_action(cx.listener(|ws, _: &act::ShowShortcuts, w, cx| ws.show_shortcuts(w, cx)))
            .on_action(cx.listener(|ws, _: &act::About, w, cx| ws.show_about(w, cx)))
            .on_action(cx.listener(|_, _: &act::Minimize, w, _| w.minimize_window()))
            .on_action(cx.listener(|_, _: &act::ToggleFullScreen, w, _| w.toggle_fullscreen()))
            .when(self.sidebar, |d| d.child(self.sidebar(sidebar_width, cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    // Room for the traffic lights when the sidebar is hidden.
                    .when(!self.sidebar, |d| d.pt(px(28.0)))
                    .when_some(self.config_error.as_ref(), |d, e| {
                        d.child(self.config_banner(e, cx))
                    })
                    .when_some(self.theme_unsaved.as_ref(), |d, why| {
                        d.child(self.unsaved_banner(why, cx))
                    })
                    .when_some(self.theme_missing.as_ref(), |d, name| {
                        d.child(self.theme_banner(name))
                    })
                    .child(div().flex().flex_1().min_h_0().child(content))
                    .child(status),
            )
            .when(self.sidebar, |d| {
                let grab = self
                    .divider(
                        "sidebar-divider",
                        Axis::Horizontal,
                        t!("tabs.width"),
                        |ws, clicks, _| {
                            if clicks > 1 {
                                ws.sidebar_width = SIDEBAR_WIDTH;
                                ws.resizing = None;
                            } else {
                                ws.resizing = Some(Resizing::Sidebar);
                            }
                        },
                        cx,
                    )
                    .left(px(sidebar_width - GRAB / 2.0));
                d.child(grab)
            })
            .children(self.drag_cover(cx))
            .when_some(self.menu.clone(), |d, m| d.child(m))
            .when_some(self.settings.clone(), |d, s| d.child(s))
            .when_some(self.shortcuts.clone(), |d, s| d.child(s))
            .when_some(self.favorites.clone(), |d, f| d.child(f))
            .when_some(self.favorite_form.clone(), |d, f| d.child(f))
            .when_some(self.palette.clone(), |d, p| d.child(p))
            .when_some(self.theme_picker.clone(), |d, p| d.child(p))
            .when_some(self.about.clone(), |d, a| d.child(a))
            .when_some(self.confirm.clone(), |d, c| d.child(c))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::PaneState::{Done, Failed, Idle, Running};
    use super::{human_duration, panes_line};
    use std::time::Duration;

    #[test]
    fn a_tab_tells_what_its_other_panes_do() {
        coral_i18n::set_for_thread(coral_i18n::Lang::Es);
        assert_eq!(panes_line(2, &[Done]), "2 paneles");
        assert_eq!(panes_line(2, &[Failed]), "2 paneles · otro falló");
        assert_eq!(
            panes_line(4, &[Failed, Running, Failed]),
            "4 paneles · 2 fallaron · otro corre"
        );
        // The dot shows the state most worth a look.
        assert!(Failed > Running && Running > Done && Done > Idle);
    }

    #[test]
    fn durations_read_naturally() {
        assert_eq!(human_duration(Duration::from_secs(12)), "12 s");
        assert_eq!(human_duration(Duration::from_secs(75)), "1 min");
        assert_eq!(human_duration(Duration::from_secs(42 * 60)), "42 min");
        assert_eq!(human_duration(Duration::from_secs(3600)), "1 h");
        assert_eq!(human_duration(Duration::from_secs(7500)), "2 h 5 min");
    }
}

/// `$VISUAL`, else `$EDITOR`, else nano. The tab starts in the config
/// folder, so the file goes by its name and the tab reads «nano config.toml».
fn config_editor_command(path: &std::path::Path) -> String {
    let editor = ["VISUAL", "EDITOR"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "nano".into());
    config_editor_command_with(&editor, path)
}

fn config_editor_command_with(editor: &str, path: &std::path::Path) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let safe = name
        .chars()
        .all(|c| c.is_alphanumeric() || "._-".contains(c));
    if safe {
        format!("{editor} {name}")
    } else {
        format!("{editor} '{}'", name.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod config_editor_tests {
    use std::path::Path;

    #[test]
    fn opens_the_file_in_the_users_editor() {
        let p = Path::new("/Users/a b/.config/coral/config.toml");
        assert_eq!(
            super::config_editor_command_with("nano", p),
            "nano config.toml"
        );
        assert_eq!(
            super::config_editor_command_with("code -w", p),
            "code -w config.toml"
        );
    }
}
