//! ⌘⇧P command palette: every action, searchable, with its shortcut.

use coral_i18n::{t, tn};
use gpui::{
    Action, Context, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, ScrollEvent,
    SharedString, Window, div, prelude::*, px,
};

use crate::actions as act;
use crate::paint::{rgb, rgba, selection_line};

fn theme() -> &'static coral_theme::Theme {
    coral_theme::current()
}

pub enum PaletteEvent {
    Run(Box<dyn Action>),
    Dismiss,
}

struct Command {
    name: SharedString,
    /// The shortcut, or for an ssh host its address.
    keys: SharedString,
    /// Also found by this text, which is not shown: a favorite's command.
    also: SharedString,
    action: Box<dyn Fn() -> Box<dyn Action>>,
}

macro_rules! cmd {
    ($name:expr, $keys:literal, $action:expr) => {
        Command {
            name: $name.into(),
            keys: $keys.into(),
            also: "".into(),
            action: Box::new(|| Box::new($action)),
        }
    };
}

/// «Conectar por SSH a …» for each host in `~/.ssh/config`
/// (`CORAL_SSH_CONFIG` names another file).
fn ssh_commands() -> Vec<Command> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let custom = std::env::var_os("CORAL_SSH_CONFIG").map(std::path::PathBuf::from);
    let file = custom.clone().unwrap_or_else(|| home.join(".ssh/config"));
    let mut seen = std::collections::HashSet::new();
    coral_editor::complete::config_hosts(&file, &home)
        .into_iter()
        .filter(|h| seen.insert(h.label.clone()))
        .map(|h| {
            let mut args = coral_editor::complete::escape(&h.label);
            if let Some(f) = &custom {
                args = format!(
                    "-F {} {args}",
                    coral_editor::complete::escape(&f.to_string_lossy())
                );
            }
            Command {
                name: t!("action.ssh", host = h.label).into(),
                keys: h.detail.into(),
                also: "".into(),
                action: Box::new(move || Box::new(act::ConnectSsh { args: args.clone() })),
            }
        })
        .collect()
}

fn favorite_commands() -> Vec<Command> {
    crate::favorites::all()
        .iter()
        .cloned()
        .map(|favorite| Command {
            name: t!("action.run_favorite", name = favorite.name).into(),
            keys: "★".into(),
            also: favorite.command.clone().into(),
            action: Box::new(move || {
                let favorite = favorite.clone();
                Box::new(act::RunFavorite { favorite })
            }),
        })
        .collect()
}

fn commands() -> Vec<Command> {
    vec![
        cmd!(t!("action.new_tab"), "⌘T", act::NewTab),
        cmd!(t!("action.new_window"), "⌘N", act::NewWindow),
        cmd!(t!("action.split_right"), "⌘D", act::SplitRight),
        cmd!(t!("action.split_down"), "⌘⇧D", act::SplitDown),
        cmd!(t!("action.close_pane"), "⌘W", act::ClosePane),
        cmd!(t!("action.close_tab"), "⌘⇧W", act::CloseTab),
        cmd!(t!("action.rename_tab"), "⌘⇧R", act::RenameTab),
        cmd!(t!("action.next_tab"), "⌃⇥", act::NextTab),
        cmd!(t!("action.previous_tab"), "⌃⇧⇥", act::PreviousTab),
        cmd!(t!("action.next_pane"), "⌘]", act::FocusNextPane),
        cmd!(t!("action.previous_pane"), "⌘[", act::FocusPreviousPane),
        cmd!(t!("action.pane_left"), "⌘⌥←", act::FocusLeft),
        cmd!(t!("action.pane_right"), "⌘⌥→", act::FocusRight),
        cmd!(t!("action.pane_up"), "⌘⌥↑", act::FocusUp),
        cmd!(t!("action.pane_down"), "⌘⌥↓", act::FocusDown),
        cmd!(t!("action.grow_left"), "⌘⌃←", act::GrowLeft),
        cmd!(t!("action.grow_right"), "⌘⌃→", act::GrowRight),
        cmd!(t!("action.grow_up"), "⌘⌃↑", act::GrowUp),
        cmd!(t!("action.grow_down"), "⌘⌃↓", act::GrowDown),
        cmd!(t!("action.equalize"), "⌘⌃=", act::EqualizePanes),
        cmd!(t!("action.zoom_pane"), "⌘⇧↩", act::ToggleZoomPane),
        cmd!(t!("action.favorites"), "⌘⇧F", act::ShowFavorites),
        cmd!(t!("action.save_favorite"), "⌘⌥F", act::SaveFavorite),
        cmd!(t!("action.toggle_tabs"), "⌘\\", act::ToggleSidebar),
        cmd!(t!("action.find_output"), "⌘F", act::Find),
        cmd!(t!("action.copy_selection"), "⌘C", act::Copy),
        cmd!(t!("action.paste"), "⌘V", act::Paste),
        cmd!(t!("action.select_all"), "⌘A", act::SelectAll),
        cmd!(t!("action.history_top"), "⌘↖", act::ScrollToTop),
        cmd!(t!("action.history_bottom"), "⌘↘", act::ScrollToBottom),
        cmd!(t!("action.previous_command"), "⌘↑", act::PreviousBlock),
        cmd!(t!("action.next_command"), "⌘↓", act::NextBlock),
        cmd!(t!("action.last_error"), "⌘⇧E", act::GoToLastError),
        cmd!(
            t!("action.copy_command_output"),
            "⌘⇧C",
            act::CopyBlockOutput
        ),
        cmd!(t!("action.explain_last"), "⌘⌥E", act::ExplainError),
        cmd!(t!("action.project"), "", act::ShowProject),
        cmd!(t!("action.connect_ai"), "", act::SetupAiKey),
        cmd!(t!("action.copy_command"), "⌘⌥C", act::CopyBlockCommand),
        cmd!(t!("action.rerun"), "⌘⌥R", act::RerunBlock),
        cmd!(t!("action.bigger"), "⌘+", act::IncreaseFontSize),
        cmd!(t!("action.smaller"), "⌘-", act::DecreaseFontSize),
        cmd!(t!("action.actual_size"), "⌘0", act::ResetFontSize),
        cmd!(t!("action.settings"), "⌘,", act::OpenSettings),
        cmd!(t!("action.open_config"), "", act::OpenConfig),
        cmd!(t!("action.theme"), "⌘⌥T", act::SelectTheme),
        cmd!(t!("action.shortcuts"), "⌘/", act::ShowShortcuts),
        cmd!(t!("action.full_screen"), "⌘⌃F", act::ToggleFullScreen),
        cmd!(t!("action.minimize"), "⌘M", act::Minimize),
        cmd!(t!("action.quit"), "⌘Q", act::Quit),
    ]
}

/// Every shortcut the palette shows.
#[cfg(test)]
pub fn shortcuts() -> Vec<SharedString> {
    commands().into_iter().map(|c| c.keys).collect()
}

/// Lowercase without accents, so «pestana» finds «pestaña».
fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            c => c,
        })
        .collect()
}

/// Fuzzy score: every query character must appear in order. Matches at word
/// starts and consecutive runs score higher; `None` means no match.
pub fn score(name: &str, query: &str) -> Option<i32> {
    let name = fold(name);
    let query = fold(query);
    if query.trim().is_empty() {
        return Some(0);
    }
    let hay: Vec<char> = name.chars().collect();
    let mut score = 0;
    let mut i = 0;
    let mut prev: Option<usize> = None;
    for q in query.chars().filter(|c| !c.is_whitespace()) {
        let at_word = |j: usize| j == 0 || hay[j - 1] == ' ';
        // Prefer the next word that starts with it; otherwise the next hit.
        let found = (i..hay.len())
            .find(|&j| hay[j] == q && at_word(j) && prev.is_none_or(|p| p + 1 != j))
            .filter(|_| prev.is_none_or(|p| hay.get(p + 1) != Some(&q)))
            .or_else(|| (i..hay.len()).find(|&j| hay[j] == q))?;
        let word_start = at_word(found);
        score += if word_start { 10 } else { 1 };
        if prev.is_some_and(|p| p + 1 == found) {
            score += 5;
        }
        score -= (found - i) as i32 / 4;
        prev = Some(found);
        i = found + 1;
    }
    Some(score)
}

/// By name, or by any part of the text it is also known for, which counts
/// less than a good match of the name.
fn rank(name: &str, also: &str, query: &str) -> Option<i32> {
    let q = fold(query.trim());
    let hidden = (!q.is_empty() && fold(also).contains(&q)).then_some(q.chars().count() as i32 * 4);
    score(name, query).max(hidden)
}

/// Rows the palette shows at once; the rest scroll.
const VISIBLE: usize = 12;
const ROW: f32 = 35.0;

/// The first row to show so that `selected` is among the `visible` ones.
pub fn scroll_to(selected: usize, top: usize, visible: usize) -> usize {
    if selected < top {
        selected
    } else if selected >= top + visible {
        selected + 1 - visible
    } else {
        top
    }
}

/// What pasting `clip` adds to a one-line search field.
pub fn search_text(clip: &str) -> &str {
    clip.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default()
}

pub struct Palette {
    focus: FocusHandle,
    query: String,
    selected: usize,
    /// First row on screen.
    top: usize,
    scroll_px: f32,
    commands: Vec<Command>,
}

impl EventEmitter<PaletteEvent> for Palette {}

impl Focusable for Palette {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Palette {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            focus,
            query: String::new(),
            selected: 0,
            top: 0,
            scroll_px: 0.0,
            commands: commands()
                .into_iter()
                .chain(favorite_commands())
                .chain(ssh_commands())
                .collect(),
        }
    }

    fn matches(&self) -> Vec<usize> {
        let mut m: Vec<(usize, i32)> = self
            .commands
            .iter()
            .enumerate()
            .filter_map(|(i, c)| rank(&c.name, &c.also, &self.query).map(|s| (i, s)))
            .collect();
        if !self.query.trim().is_empty() {
            m.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        }
        m.into_iter().map(|(i, _)| i).collect()
    }

    /// Scripted demos: a key press.
    pub fn demo_key(&mut self, key: &str, cx: &mut Context<Self>) {
        match key {
            "down" => self.step(1),
            "up" => self.step(-1),
            "escape" => cx.emit(PaletteEvent::Dismiss),
            "enter" => {
                if let Some(&i) = self.matches().get(self.selected) {
                    self.run(i, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// Adds text to the search field.
    pub fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        self.query.push_str(text);
        self.selected = 0;
        self.top = 0;
        cx.notify();
    }

    fn step(&mut self, by: isize) {
        let last = self.matches().len().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(by).min(last);
        self.top = scroll_to(self.selected, self.top, VISIBLE);
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.insert(search_text(&text), cx);
        }
    }

    fn on_wheel(&mut self, ev: &ScrollEvent, _w: &mut Window, cx: &mut Context<Self>) {
        self.scroll_px += f32::from(ev.delta.pixel_delta(px(ROW)).y);
        let rows = (self.scroll_px / ROW).trunc() as isize;
        cx.stop_propagation();
        if rows == 0 {
            return;
        }
        self.scroll_px -= rows as f32 * ROW;
        let max = self.matches().len().saturating_sub(VISIBLE);
        self.top = self.top.saturating_add_signed(-rows).min(max);
        cx.notify();
    }

    fn run(&mut self, index: usize, cx: &mut Context<Self>) {
        let action = (self.commands[index].action)();
        cx.emit(PaletteEvent::Run(action));
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let matches = self.matches();
        match ks.key.as_str() {
            "escape" => cx.emit(PaletteEvent::Dismiss),
            "enter" => {
                if let Some(&i) = matches.get(self.selected) {
                    self.run(i, cx);
                }
            }
            "down" => self.step(1),
            "up" => self.step(-1),
            "pagedown" => self.step(VISIBLE as isize),
            "pageup" => self.step(-(VISIBLE as isize)),
            "v" if ks.modifiers.platform => self.paste(cx),
            "backspace" => {
                if ks.modifiers.alt || ks.modifiers.platform {
                    self.query.clear();
                } else {
                    self.query.pop();
                }
                self.selected = 0;
                self.top = 0;
            }
            _ => {
                let typed = ks
                    .key_char
                    .as_deref()
                    .filter(|_| !ks.modifiers.control && !ks.modifiers.platform)
                    .filter(|c| c.chars().all(|ch| !ch.is_control()));
                match typed {
                    Some(text) => self.insert(text, cx),
                    None => return,
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for Palette {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = theme().ui;
        let r = theme().radii;
        let matches = self.matches();
        self.selected = self.selected.min(matches.len().saturating_sub(1));
        // Scrolling may leave the selection off screen; only keep in range.
        self.top = self.top.min(matches.len().saturating_sub(VISIBLE));
        let count: SharedString = tn!("palette.count", matches.len()).into();
        let query: SharedString = if self.query.is_empty() {
            t!("palette.placeholder").into()
        } else {
            self.query.clone().into()
        };

        let mut list = div().flex().flex_col().py(px(4.0));
        for (row, &i) in matches.iter().enumerate().skip(self.top).take(VISIBLE) {
            let c = &self.commands[i];
            let on = row == self.selected;
            list = list.child(
                div()
                    .id(("cmd", i))
                    .role(gpui::Role::ListBoxOption)
                    .aria_label(c.name.clone())
                    .aria_selected(on)
                    .when(on, |d| d.aria_active_descendant())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .px(px(12.0))
                    .h(px(ROW))
                    .mx(px(4.0))
                    .rounded(px(r.control))
                    .border_1()
                    .border_color(rgba(ui.accent, 0.0))
                    .text_size(px(13.0))
                    .text_color(if on {
                        rgb(ui.text_primary)
                    } else {
                        rgb(ui.text_body)
                    })
                    .when(on, |d| {
                        d.bg(rgb(ui.accent_bg)).border_color(selection_line(&ui))
                    })
                    .when(!on, |d| d.hover(|s| s.bg(rgba(ui.bg_surface, 0.8))))
                    .child(c.name.clone())
                    .when(!c.keys.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px(px(6.0))
                                .rounded(px(r.icon))
                                .bg(rgb(ui.bg_surface))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(ui.text_muted))
                                .child(c.keys.clone()),
                        )
                    })
                    .on_click(cx.listener(move |p, _, _, cx| p.run(i, cx))),
            );
        }

        // Full-window scrim; clicking outside the card closes it.
        div()
            .id("palette-scrim")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .pt(px(70.0))
            .bg(rgba(ui.bg_base, 0.35))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(PaletteEvent::Dismiss)))
            .child(
                div()
                    .id("palette")
                    .role(gpui::Role::Dialog)
                    .aria_label(t!("palette.name"))
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .on_action(cx.listener(|p, _: &act::Paste, _, cx| p.paste(cx)))
                    .on_scroll(cx.listener(Self::on_wheel))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .w(px(520.0))
                    .max_h(px(480.0))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .bg(rgba(ui.bg_raised, 0.97))
                    .border_1()
                    .border_color(rgb(ui.track))
                    .rounded(px(r.card))
                    .shadow_lg()
                    .font_family(".SystemUIFont")
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(14.0))
                            .h(px(44.0))
                            .border_b_1()
                            .border_color(rgb(ui.track))
                            .text_size(px(14.0))
                            .child(
                                div()
                                    .text_color(if self.query.is_empty() {
                                        rgb(ui.text_muted)
                                    } else {
                                        rgb(ui.text_primary)
                                    })
                                    .child(query),
                            )
                            .child(div().w(px(1.5)).h(px(18.0)).bg(rgb(ui.accent)))
                            .child(div().flex_1())
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(11.0))
                                    .text_color(rgb(ui.text_muted))
                                    .child(count),
                            ),
                    )
                    .when(matches.is_empty(), |d| {
                        d.child(
                            div()
                                .px(px(14.0))
                                .py(px(12.0))
                                .text_size(px(13.0))
                                .text_color(rgb(ui.text_muted))
                                .child(t!("palette.empty")),
                        )
                    })
                    .child(list),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_stays_on_screen() {
        // Down past the last row shown, then back up past the first one.
        assert_eq!(scroll_to(11, 0, 12), 0);
        assert_eq!(scroll_to(12, 0, 12), 1);
        assert_eq!(scroll_to(42, 1, 12), 31);
        assert_eq!(scroll_to(35, 31, 12), 31);
        assert_eq!(scroll_to(5, 31, 12), 5);
    }

    #[test]
    fn pasting_takes_the_first_line_with_text() {
        assert_eq!(search_text("\n  git status \nls"), "git status");
        assert_eq!(search_text(""), "");
    }

    #[test]
    fn ignores_accents_and_case() {
        assert!(score("Nueva pestaña", "PESTANA").is_some());
        assert!(score("Ir al panel de abajo", "abajo").is_some());
        assert!(score("Pegar", "xyz").is_none());
    }

    #[test]
    fn a_favorite_is_found_by_its_command() {
        assert_eq!(rank("Pegar", "", "mysql"), None);
        assert!(rank("Ejecutar «Proxy»", "proxy a:mysql?port=1", "MySQL?p").is_some());
        assert!(rank("Ejecutar «Proxy»", "ls", "proxy") > rank("Otro", "ls proxy", "proxy"));
    }

    #[test]
    fn word_starts_rank_higher() {
        let a = score("Dividir a la derecha", "dd").unwrap();
        let b = score("Dividir hacia abajo", "dd").unwrap();
        assert!(a > b, "{a} vs {b}");
    }

    #[test]
    fn commands_have_unique_names_and_most_have_keys() {
        let list = commands();
        let mut names: Vec<_> = list.iter().map(|c| c.name.clone()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), list.len());
        let without = list.iter().filter(|c| c.keys.is_empty()).count();
        assert!(without <= 3, "{without} comandos sin atajo");
    }
}
