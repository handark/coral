//! The window: vertical tabs, each holding a tree of split panes, plus the
//! status bar.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use coral_config::{Config, ConfigError};
use coral_theme::Theme;
use gpui::{
    AnyElement, App, Context, Entity, Focusable, FontWeight, SharedString, Subscription, Window,
    WindowBackgroundAppearance, div, prelude::*, px, relative,
};

use crate::actions as act;
use crate::paint::{rgb, rgba};
use crate::pane_tree::{Axis, Direction, Node, PaneId};
use crate::session_store::{SavedTab, SavedWindow};
use crate::terminal_view::{Exited, TabInfo, TerminalView, group_thousands, short_duration};

/// The theme every part of the window paints with; it can change at any
/// moment (theme picker, macOS appearance).
fn theme() -> &'static Theme {
    coral_theme::current()
}
const UI_FONT: &str = ".SystemUIFont";
const SIDEBAR_WIDTH: f32 = 220.0;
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
}

struct Pane {
    view: Entity<TerminalView>,
    _subscriptions: [Subscription; 2],
}

pub struct Workspace {
    config: Rc<Config>,
    config_error: Option<ConfigError>,
    tabs: Vec<Tab>,
    active: usize,
    panes: HashMap<PaneId, Pane>,
    next_pane: PaneId,
    sidebar: bool,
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
            config_error,
            tabs: Vec::new(),
            active: 0,
            panes: HashMap::new(),
            next_pane: 1,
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
        match restore.filter(|r| !r.tabs.is_empty()) {
            Some(saved) => {
                ws.sidebar = saved.sidebar;
                for tab in saved.tabs {
                    ws.restore_tab(tab, window, cx);
                }
                ws.active = saved.active.min(ws.tabs.len() - 1);
            }
            None => ws.add_tab(cwd, window, cx),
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
            cx.subscribe_in(&view, window, move |ws, _, _: &Exited, window, cx| {
                ws.close_pane(id, window, cx);
            }),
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
        let id = self.spawn_pane(cwd, window, cx);
        let at = (self.active + 1).min(self.tabs.len());
        self.tabs.insert(
            at,
            Tab {
                tree: Node::Leaf(id),
                focused: id,
                zoomed: false,
            },
        );
        self.active = at;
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
        // `type:` while the palette is open goes to its search field.
        if let (Some(p), Some(text)) = (&self.palette, step.strip_prefix("type:")) {
            p.update(cx, |p, cx| p.demo_type(text, cx));
            return;
        }
        if let Some(p) = &self.theme_picker {
            if let Some(text) = step.strip_prefix("type:") {
                p.update(cx, |p, cx| p.demo_type(text, cx));
                return;
            }
            if let Some(key) = step.strip_prefix("key:") {
                p.update(cx, |p, cx| p.demo_key(key, cx));
                return;
            }
        }
        if let (Some(p), Some("enter")) = (&self.palette, step.strip_prefix("key:")) {
            p.update(cx, |p, cx| p.demo_enter(cx));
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
                })
                .collect(),
            active: self.active,
            sidebar: self.sidebar,
        }
    }

    pub fn set_theme_missing(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        if self.theme_missing != name {
            self.theme_missing = name;
            cx.notify();
        }
    }

    // ---- about ----------------------------------------------------------

    fn show_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.about.is_some() {
            return;
        }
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
        if self.theme_picker.take().is_some() {
            self._theme_picker_sub = None;
            crate::themes::sync(cx);
            self.focus_active(window, cx);
            return;
        }
        self.palette = None;
        self._palette_sub = None;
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
                        if let Err(e) = crate::themes::save(name, cx) {
                            ws.config_error = Some(ConfigError {
                                path: coral_config::default_path(),
                                message: format!("no pude guardar el tema: {e}"),
                            });
                        }
                        ws.theme_missing = None;
                    }
                    PickerEvent::Cancel => {
                        crate::themes::sync(cx);
                    }
                }
                ws.theme_picker = None;
                ws._theme_picker_sub = None;
                ws.focus_active(window, cx);
                cx.notify();
            },
        ));
        self.theme_picker = Some(picker);
        cx.notify();
    }

    // ---- palette --------------------------------------------------------

    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.take().is_some() {
            self._palette_sub = None;
            self.focus_active(window, cx);
            return;
        }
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

    fn render_node(&self, node: &Node) -> AnyElement {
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
                    .child(self.render_node(first));
                let b = div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .border_color(rgb(ui.border_subtle))
                    .when(horizontal, |d| d.h_full().border_l_1())
                    .when(!horizontal, |d| d.w_full().border_t_1())
                    .child(self.render_node(second));
                div()
                    .flex()
                    .size_full()
                    .when(horizontal, |d| d.flex_row())
                    .when(!horizontal, |d| d.flex_col())
                    .child(a)
                    .child(b)
                    .into_any_element()
            }
        }
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = theme().ui;
        let r = theme().radii;
        let opacity = self.config.window.opacity;
        let mut list = div().flex().flex_col().gap(px(4.0));
        for (i, tab) in self.tabs.iter().enumerate() {
            let info = self.tab_info(tab, cx);
            let selected = i == self.active;
            let panes = tab.tree.panes().len();
            let detail: SharedString = if info.running {
                match info.running_for.filter(|d| *d >= Duration::from_secs(10)) {
                    Some(d) => format!("{} · {}", info.process, human_duration(d)).into(),
                    None => format!("{} · corriendo", info.process).into(),
                }
            } else if let Some(code) = info.last_exit.filter(|c| *c != 0) {
                format!("falló · código {code}").into()
            } else if info.remote {
                format!("ssh · {}", info.subtitle).into()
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
            let group: SharedString = format!("tab-{i}").into();
            list = list.child(
                div()
                    .id(("tab", i))
                    .role(gpui::Role::Tab)
                    .aria_label(SharedString::from(format!("{}, {detail}", info.title)))
                    .aria_selected(selected)
                    .group(group.clone())
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .p(px(8.0))
                    .rounded(px(r.control))
                    .border_1()
                    .border_color(if selected {
                        rgba(ui.accent, 0.45)
                    } else {
                        rgba(ui.border_subtle, 0.0)
                    })
                    .when(selected, |d| d.bg(rgb(ui.accent_bg)))
                    .when(!selected, |d| d.hover(|s| s.bg(rgba(ui.bg_raised, 0.6))))
                    .on_click(cx.listener(move |ws, _, window, cx| ws.activate(i, window, cx)))
                    .child(
                        div()
                            .flex_none()
                            .mt(px(5.0))
                            .size(px(8.0))
                            .rounded_full()
                            .when(info.running, |d| {
                                d.bg(rgb(ui.accent))
                                    .border_2()
                                    .border_color(rgba(ui.accent, 0.18))
                            })
                            .when(!info.running, |d| {
                                d.bg(rgb(match info.last_exit {
                                    Some(0) => ui.success,
                                    Some(_) => ui.danger,
                                    None => ui.track_strong,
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
                                    .child(info.title.clone()),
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
                                        .text_color(rgb(ui.text_muted))
                                        .child(format!("{panes} paneles")),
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
                                        ws.close_tab_at(i, window, cx);
                                    })),
                            ),
                    ),
            );
        }

        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(SIDEBAR_WIDTH))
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
                    .child("Pestañas")
                    .child(kbd("⌘T")),
            )
            .child(
                div()
                    .id("tab-list")
                    .role(gpui::Role::TabList)
                    .aria_label("Pestañas")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(list),
            )
            .child(
                div()
                    .id("new-tab")
                    .role(gpui::Role::Button)
                    .aria_label("Nueva pestaña")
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
                    .child("Nueva pestaña")
                    .on_click(cx.listener(|ws, _, window, cx| {
                        let cwd = ws.focused_cwd(cx);
                        ws.add_tab(cwd, window, cx);
                        ws.focus_active(window, cx);
                    })),
            )
    }

    fn status_bar(&self, info: &TabInfo, tab: &Tab) -> impl IntoElement {
        let ui = theme().ui;
        let left: SharedString = match (info.searching_lines, &info.selected_block) {
            (Some(n), _) => format!("Buscando en {} líneas", group_thousands(n)).into(),
            (None, Some(b)) => {
                let mut s = format!("Comando: {}", b.command.lines().next().unwrap_or(""));
                if let Some(code) = b.exit.filter(|c| *c != 0) {
                    s.push_str(&format!(" · código {code}"));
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
                        .child(format!("Panel ampliado · {panes} paneles")),
                )
            })
            .child(div().flex_1())
            .when(info.searching_lines.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(kbd("↩"))
                        .child("anterior")
                        .child(kbd("⇧↩"))
                        .child("siguiente")
                        .child(kbd("esc"))
                        .child("cerrar"),
                )
            })
            .when(block_hints, |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(kbd("⌘⇧C"))
                        .child("copiar salida")
                        .child(kbd("⌘⌥C"))
                        .child("copiar comando")
                        .child(kbd("⌘F"))
                        .child("buscar aquí")
                        .child(kbd("esc"))
                        .child("soltar"),
                )
            })
            .when(info.searching_lines.is_none() && !block_hints, |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(kbd("⌘⇧P"))
                        .child("comandos"),
                )
            })
            .child("UTF-8")
            .when(info.cols > 0, |d| {
                d.child(format!("{}×{}", info.cols, info.rows))
            })
    }

    fn theme_banner(&self, name: &str) -> impl IntoElement {
        let ui = theme().ui;
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(8.0))
            .bg(rgba(ui.warning, 0.08))
            .border_b_1()
            .border_color(rgba(ui.warning, 0.3))
            .font_family(UI_FONT)
            .text_size(px(12.0))
            .text_color(rgb(ui.text_body))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(ui.warning))
                    .child(format!("No encuentro el tema «{name}»")),
            )
            .child(div().min_w_0().truncate().child(format!(
                "Uso {} mientras tanto. Elige otro con ⌘⌥T.",
                theme().name
            )))
    }

    fn config_banner(&self, e: &ConfigError) -> impl IntoElement {
        let ui = theme().ui;
        let first_line = e.message.lines().next().unwrap_or_default().to_owned();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(8.0))
            .bg(rgba(ui.danger, 0.08))
            .border_b_1()
            .border_color(rgba(ui.danger, 0.3))
            .font_family(UI_FONT)
            .text_size(px(12.0))
            .text_color(rgb(ui.text_body))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(ui.danger))
                    .child("config.toml tiene un error"),
            )
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .child(format!("{first_line}. Sigo con la configuración anterior.")),
            )
    }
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
        if self.palette.is_none() && self.theme_picker.is_none() && self.about.is_none() {
            self.sync_focus(window, cx);
        }
        let Some(tab) = self.tabs.get(self.active) else {
            return div().into_any_element();
        };

        // Dim the panes that don't have focus when a tab is split.
        let multi = tab.tree.panes().len() > 1;
        for id in tab.tree.panes() {
            if let Some(v) = self.view(id) {
                let dim = multi && id != tab.focused;
                v.update(cx, |t, _| t.set_dim(dim));
            }
        }

        let info = self.tab_info(tab, cx);
        window.set_window_title(&info.title);
        let opacity = self.config.window.opacity;
        let content = if tab.zoomed {
            self.render_node(&Node::Leaf(tab.focused))
        } else {
            self.render_node(&tab.tree)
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
                ws.focus_active(window, cx);
            }))
            .on_action(cx.listener(|ws, _: &act::ClosePane, window, cx| {
                if let Some(id) = ws.tabs.get(ws.active).map(|t| t.focused) {
                    ws.close_pane(id, window, cx);
                }
            }))
            .on_action(cx.listener(|ws, _: &act::CloseTab, window, cx| {
                ws.close_tab_at(ws.active, window, cx)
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
            .on_action(cx.listener(|ws, _: &act::SelectTheme, w, cx| ws.toggle_theme_picker(w, cx)))
            .on_action(cx.listener(|ws, _: &act::About, w, cx| ws.show_about(w, cx)))
            .on_action(cx.listener(|_, _: &act::Minimize, w, _| w.minimize_window()))
            .on_action(cx.listener(|_, _: &act::ToggleFullScreen, w, _| w.toggle_fullscreen()))
            .when(self.sidebar, |d| d.child(self.sidebar(cx)))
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
                        d.child(self.config_banner(e))
                    })
                    .when_some(self.theme_missing.as_ref(), |d, name| {
                        d.child(self.theme_banner(name))
                    })
                    .child(div().flex().flex_1().min_h_0().child(content))
                    .child(status),
            )
            .when_some(self.palette.clone(), |d, p| d.child(p))
            .when_some(self.theme_picker.clone(), |d, p| d.child(p))
            .when_some(self.about.clone(), |d, a| d.child(a))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::human_duration;
    use std::time::Duration;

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
