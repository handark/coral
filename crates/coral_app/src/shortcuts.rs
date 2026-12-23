//! «Atajos de teclado» (⌘/): the shortcuts worth knowing, on one screen.

use coral_i18n::t;
use gpui::{
    Context, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, Window, div,
    prelude::*, px,
};

use crate::paint::{rgb, rgba};

/// The names of its texts in the catalog; keys that need words are names too.
type Group = (&'static str, &'static [(&'static str, &'static str)]);

const LEFT: &[Group] = &[
    (
        "shortcuts.typing",
        &[
            ("shortcuts.complete", "⇥"),
            ("shortcuts.accept", "→"),
            ("shortcuts.fix", "⌥⇥"),
            ("shortcuts.history", "⌃R"),
            ("shortcuts.favorites", "⌘⇧F"),
            ("shortcuts.newline", "⇧↩"),
            ("shortcuts.ask", "shortcuts.ask_keys"),
            ("shortcuts.pick", "⌃1 … ⌃9"),
        ],
    ),
    (
        "shortcuts.ran",
        &[
            ("shortcuts.previous_command", "⌘↑"),
            ("shortcuts.next_command", "⌘↓"),
            ("shortcuts.last_error", "⌘⇧E"),
            ("shortcuts.explain", "⌘⌥E"),
            ("shortcuts.rerun", "⌘⌥R"),
            ("shortcuts.save_favorite", "⌘⌥F"),
            ("shortcuts.copy_output", "⌘⇧C"),
            ("shortcuts.copy_command", "⌘⌥C"),
            ("shortcuts.find", "⌘F"),
        ],
    ),
];

const RIGHT: &[Group] = &[
    (
        "shortcuts.tabs",
        &[
            ("shortcuts.new_tab", "⌘T"),
            ("shortcuts.next_tab", "⌃⇥"),
            ("shortcuts.go_tab", "⌘1 … ⌘8"),
            ("shortcuts.rename", "⌘⇧R"),
            ("shortcuts.toggle_tabs", "⌘\\"),
            ("shortcuts.close_tab", "⌘⇧W"),
        ],
    ),
    (
        "shortcuts.panes",
        &[
            ("shortcuts.split_right", "⌘D"),
            ("shortcuts.split_down", "⌘⇧D"),
            ("shortcuts.other_pane", "shortcuts.other_pane_keys"),
            ("shortcuts.resize", "shortcuts.resize_keys"),
            ("shortcuts.equalize", "⌘⌃="),
            ("shortcuts.zoom", "⌘⇧↩"),
            ("shortcuts.close_pane", "⌘W"),
        ],
    ),
    (
        "Coral",
        &[
            ("shortcuts.all_actions", "⌘⇧P"),
            ("shortcuts.settings", "⌘,"),
            ("shortcuts.themes", "⌘⌥T"),
        ],
    ),
];

pub struct Close;

pub struct Shortcuts {
    focus: FocusHandle,
}

impl EventEmitter<Close> for Shortcuts {}

impl Focusable for Shortcuts {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Shortcuts {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self { focus }
    }

    pub fn key(&mut self, key: &str, cx: &mut Context<Self>) {
        if matches!(key, "escape" | "enter") {
            cx.emit(Close);
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        self.key(ev.keystroke.key.as_str(), cx);
        cx.stop_propagation();
    }
}

fn column(groups: &'static [Group]) -> gpui::Div {
    let ui = coral_theme::current().ui;
    let mut col = div().flex().flex_col().flex_1().min_w_0().gap(px(16.0));
    for (title, rows) in groups {
        let mut group = div().flex().flex_col().child(
            div()
                .mb(px(4.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(ui.text_muted))
                .child(coral_i18n::text(title)),
        );
        for (name, keys) in *rows {
            group = group.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .h(px(24.0))
                    .child(div().min_w_0().truncate().child(coral_i18n::text(name)))
                    .child(crate::workspace::kbd(coral_i18n::text(keys))),
            );
        }
        col = col.child(group);
    }
    col
}

/// The whole list as text, for VoiceOver.
fn spoken() -> String {
    LEFT.iter()
        .chain(RIGHT)
        .flat_map(|(title, rows)| {
            std::iter::once(format!("{title}."))
                .chain(rows.iter().map(|(name, keys)| format!("{name}: {keys}.")))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

impl Render for Shortcuts {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = coral_theme::current().ui;
        let r = coral_theme::current().radii;
        div()
            .id("shortcuts-scrim")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(ui.bg_base, 0.55))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Close)))
            .child(
                div()
                    .id("shortcuts")
                    .role(gpui::Role::Dialog)
                    .aria_label(t!("shortcuts.title"))
                    .aria_description(spoken())
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .w(px(700.0))
                    .max_w(gpui::relative(0.94))
                    .max_h(gpui::relative(0.94))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(16.0))
                    .p(px(24.0))
                    .bg(rgba(ui.bg_raised, 0.98))
                    .border_1()
                    .border_color(rgb(ui.track))
                    .rounded(px(r.card))
                    .shadow_lg()
                    .font_family(".SystemUIFont")
                    .text_size(px(13.0))
                    .text_color(rgb(ui.text_body))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(ui.text_primary))
                                    .child(t!("shortcuts.title")),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(rgb(ui.text_muted))
                                    .child(t!("shortcuts.close")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(32.0))
                            .child(column(LEFT))
                            .child(column(RIGHT)),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shortcut shown here must be the one the palette shows.
    #[test]
    fn shortcuts_match_the_palette() {
        let palette = crate::palette::shortcuts();
        for (_, rows) in LEFT.iter().chain(RIGHT) {
            for (name, keys) in *rows {
                let one = keys.starts_with('⌘') && !keys.contains(' ');
                assert!(
                    !one || *keys == "⌘⇧P"
                        || keys.starts_with("shortcuts.")
                        || palette.iter().any(|k| k == keys),
                    "«{name}» {keys} no está en la paleta"
                );
            }
        }
    }
}
