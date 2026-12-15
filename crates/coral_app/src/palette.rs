//! ⌘⇧P command palette: every action, searchable, with its shortcut.

use gpui::{
    Action, Context, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, SharedString,
    Window, div, prelude::*, px,
};

use crate::actions as act;
use crate::paint::{rgb, rgba};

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
    action: Box<dyn Fn() -> Box<dyn Action>>,
}

macro_rules! cmd {
    ($name:literal, $keys:literal, $action:expr) => {
        Command {
            name: $name.into(),
            keys: $keys.into(),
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
                name: format!("Conectar por SSH a {}", h.label).into(),
                keys: h.detail.into(),
                action: Box::new(move || Box::new(act::ConnectSsh { args: args.clone() })),
            }
        })
        .collect()
}

fn commands() -> Vec<Command> {
    vec![
        cmd!("Nueva pestaña", "⌘T", act::NewTab),
        cmd!("Nueva ventana", "⌘N", act::NewWindow),
        cmd!("Dividir a la derecha", "⌘D", act::SplitRight),
        cmd!("Dividir hacia abajo", "⌘⇧D", act::SplitDown),
        cmd!("Cerrar panel", "⌘W", act::ClosePane),
        cmd!("Cerrar pestaña", "⌘⇧W", act::CloseTab),
        cmd!("Pestaña siguiente", "⌃⇥", act::NextTab),
        cmd!("Pestaña anterior", "⌃⇧⇥", act::PreviousTab),
        cmd!("Panel siguiente", "⌘]", act::FocusNextPane),
        cmd!("Panel anterior", "⌘[", act::FocusPreviousPane),
        cmd!("Ir al panel de la izquierda", "⌘⌥←", act::FocusLeft),
        cmd!("Ir al panel de la derecha", "⌘⌥→", act::FocusRight),
        cmd!("Ir al panel de arriba", "⌘⌥↑", act::FocusUp),
        cmd!("Ir al panel de abajo", "⌘⌥↓", act::FocusDown),
        cmd!("Agrandar panel hacia la izquierda", "⌘⌃←", act::GrowLeft),
        cmd!("Agrandar panel hacia la derecha", "⌘⌃→", act::GrowRight),
        cmd!("Agrandar panel hacia arriba", "⌘⌃↑", act::GrowUp),
        cmd!("Agrandar panel hacia abajo", "⌘⌃↓", act::GrowDown),
        cmd!("Igualar paneles", "⌘⌃=", act::EqualizePanes),
        cmd!("Ampliar o reducir panel", "⌘⇧↩", act::ToggleZoomPane),
        cmd!("Mostrar u ocultar pestañas", "⌘\\", act::ToggleSidebar),
        cmd!("Buscar en la salida", "⌘F", act::Find),
        cmd!("Copiar selección", "⌘C", act::Copy),
        cmd!("Pegar", "⌘V", act::Paste),
        cmd!("Seleccionar todo", "⌘A", act::SelectAll),
        cmd!("Ir al principio del historial", "⌘↖", act::ScrollToTop),
        cmd!("Ir al final del historial", "⌘↘", act::ScrollToBottom),
        cmd!("Comando anterior", "⌘↑", act::PreviousBlock),
        cmd!("Comando siguiente", "⌘↓", act::NextBlock),
        cmd!("Ir al último error", "⌘⇧E", act::GoToLastError),
        cmd!("Copiar salida del comando", "⌘⇧C", act::CopyBlockOutput),
        cmd!("Explicar el último error con IA", "⌘⌥E", act::ExplainError),
        cmd!("Cómo arranco este proyecto", "", act::ShowProject),
        cmd!("Conectar Claude (API key)", "", act::SetupAiKey),
        cmd!("Copiar el comando", "⌘⌥C", act::CopyBlockCommand),
        cmd!("Aumentar texto", "⌘+", act::IncreaseFontSize),
        cmd!("Reducir texto", "⌘-", act::DecreaseFontSize),
        cmd!("Tamaño real del texto", "⌘0", act::ResetFontSize),
        cmd!("Abrir ajustes (config.toml)", "⌘,", act::OpenConfig),
        cmd!("Cambiar tema", "⌘⌥T", act::SelectTheme),
        cmd!("Pantalla completa", "⌘⌃F", act::ToggleFullScreen),
        cmd!("Minimizar ventana", "⌘M", act::Minimize),
        cmd!("Salir de Coral", "⌘Q", act::Quit),
    ]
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

pub struct Palette {
    focus: FocusHandle,
    query: String,
    selected: usize,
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
            commands: commands().into_iter().chain(ssh_commands()).collect(),
        }
    }

    fn matches(&self) -> Vec<usize> {
        let mut m: Vec<(usize, i32)> = self
            .commands
            .iter()
            .enumerate()
            .filter_map(|(i, c)| score(&c.name, &self.query).map(|s| (i, s)))
            .collect();
        if !self.query.trim().is_empty() {
            m.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        }
        m.into_iter().map(|(i, _)| i).collect()
    }

    /// Scripted demos: type into the search field.
    pub fn demo_type(&mut self, text: &str, cx: &mut Context<Self>) {
        self.query.push_str(text);
        self.selected = 0;
        cx.notify();
    }

    /// Scripted demos: run the highlighted command.
    pub fn demo_enter(&mut self, cx: &mut Context<Self>) {
        if let Some(&i) = self.matches().get(self.selected) {
            self.run(i, cx);
        }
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
            "down" => self.selected = (self.selected + 1).min(matches.len().saturating_sub(1)),
            "up" => self.selected = self.selected.saturating_sub(1),
            "backspace" => {
                if ks.modifiers.alt || ks.modifiers.platform {
                    self.query.clear();
                } else {
                    self.query.pop();
                }
                self.selected = 0;
            }
            _ => {
                let typed = ks
                    .key_char
                    .as_deref()
                    .filter(|_| !ks.modifiers.control && !ks.modifiers.platform)
                    .filter(|c| c.chars().all(|ch| !ch.is_control()));
                match typed {
                    Some(text) => {
                        self.query.push_str(text);
                        self.selected = 0;
                    }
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
        let query: SharedString = if self.query.is_empty() {
            "Escribe una acción…".into()
        } else {
            self.query.clone().into()
        };

        let mut list = div().flex().flex_col().py(px(4.0));
        for (row, &i) in matches.iter().enumerate().take(12) {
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
                    .py(px(7.0))
                    .mx(px(4.0))
                    .rounded(px(r.control))
                    .text_size(px(13.0))
                    .text_color(if on {
                        rgb(ui.text_primary)
                    } else {
                        rgb(ui.text_body)
                    })
                    .when(on, |d| d.bg(rgb(ui.accent_bg)))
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
                    .aria_label("Paleta de comandos")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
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
                            .child(div().w(px(1.5)).h(px(18.0)).bg(rgb(ui.accent))),
                    )
                    .when(matches.is_empty(), |d| {
                        d.child(
                            div()
                                .px(px(14.0))
                                .py(px(12.0))
                                .text_size(px(13.0))
                                .text_color(rgb(ui.text_muted))
                                .child("Ninguna acción coincide. Prueba con otra palabra."),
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
    fn ignores_accents_and_case() {
        assert!(score("Nueva pestaña", "PESTANA").is_some());
        assert!(score("Ir al panel de abajo", "abajo").is_some());
        assert!(score("Pegar", "xyz").is_none());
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
        assert!(without <= 2, "{without} comandos sin atajo");
    }
}
