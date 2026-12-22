//! «¿Cerrar el panel?»: asked only when closing would stop a program.

use coral_i18n::{t, tn};
use gpui::{
    Context, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, SharedString, Window,
    div, prelude::*, px,
};

use crate::paint::{rgb, rgba};
use crate::pane_tree::PaneId;

/// What the user asked to close.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Pane(PaneId),
    /// The panes the tab had; its position may change while we ask.
    Tab(Vec<PaneId>),
    Window,
    Quit,
}

/// Title, explanation and button for closing `target` while `running` runs.
fn wording(target: &Target, running: &[String]) -> (&'static str, String, &'static str) {
    let (title, button) = match target {
        Target::Pane(_) => (t!("confirm.pane"), t!("confirm.close_pane")),
        Target::Tab(_) => (t!("confirm.tab"), t!("confirm.close_tab")),
        Target::Window => (t!("confirm.window"), t!("confirm.close_window")),
        Target::Quit => (t!("confirm.quit"), t!("confirm.quit_button")),
    };
    let body = match running {
        [one] => t!("confirm.running.one", names = one),
        many => {
            const NAMED: usize = 3;
            let mut names: Vec<String> = many
                .iter()
                .take(NAMED)
                .map(|n| t!("confirm.program", name = n))
                .collect();
            if many.len() > NAMED {
                names.push(t!("confirm.more", n = many.len() - NAMED));
            }
            tn!(
                "confirm.running",
                many.len(),
                names = coral_i18n::join(&names)
            )
        }
    };
    (title, body, button)
}

pub enum Answer {
    Close(Target),
    Cancel,
}

pub struct Confirm {
    focus: FocusHandle,
    target: Target,
    running: Vec<String>,
}

impl EventEmitter<Answer> for Confirm {}

impl Focusable for Confirm {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Confirm {
    pub fn new(
        target: Target,
        running: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            focus,
            target,
            running,
        }
    }

    pub fn key(&mut self, key: &str, cx: &mut Context<Self>) {
        match key {
            "enter" => cx.emit(Answer::Close(self.target.clone())),
            "escape" => cx.emit(Answer::Cancel),
            _ => {}
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        // A held key must not answer the question it has just opened.
        if !ev.is_held {
            self.key(ev.keystroke.key.as_str(), cx);
        }
        cx.stop_propagation();
    }
}

impl Render for Confirm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = coral_theme::current().ui;
        let r = coral_theme::current().radii;
        let (title, body, action) = wording(&self.target, &self.running);
        let button = |id: &'static str, label: &'static str, keys: &'static str| {
            div()
                .id(id)
                .role(gpui::Role::Button)
                .aria_label(label)
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(14.0))
                .py(px(6.0))
                .rounded(px(r.control))
                .border_1()
                .cursor_pointer()
                .font_weight(FontWeight::MEDIUM)
                .child(label)
                .child(div().text_size(px(11.0)).child(keys))
        };
        div()
            .id("confirm-scrim")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(ui.bg_base, 0.55))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Answer::Cancel)))
            .child(
                div()
                    .id("confirm")
                    .role(gpui::Role::Dialog)
                    .aria_label(SharedString::from(format!("{title} {body}")))
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .w(px(400.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .p(px(20.0))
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
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(ui.text_primary))
                            .child(title),
                    )
                    .child(div().line_height(px(19.0)).child(body))
                    .child(
                        div()
                            .flex()
                            .justify_end()
                            .gap(px(8.0))
                            .pt(px(10.0))
                            .child(
                                button("confirm-cancel", t!("confirm.cancel"), "esc")
                                    .bg(rgb(ui.bg_surface))
                                    .border_color(rgb(ui.track))
                                    .text_color(rgb(ui.text_body))
                                    .hover(|s| s.text_color(rgb(ui.text_primary)))
                                    .on_click(cx.listener(|c, _, _, cx| c.key("escape", cx))),
                            )
                            .child(
                                button("confirm-close", action, "↩")
                                    .bg(rgb(ui.accent))
                                    .border_color(rgb(ui.accent))
                                    .text_color(rgb(ui.on_accent))
                                    .hover(|s| s.opacity(0.9))
                                    .on_click(cx.listener(|c, _, _, cx| c.key("enter", cx))),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(running: &[&str]) -> String {
        let running: Vec<String> = running.iter().map(|s| s.to_string()).collect();
        wording(&Target::Quit, &running).1
    }

    #[test]
    fn names_what_would_stop() {
        coral_i18n::set_for_thread(coral_i18n::Lang::Es);
        assert_eq!(
            body(&["npm run dev"]),
            "«npm run dev» sigue en marcha y se detendrá."
        );
        assert_eq!(
            body(&["a", "b"]),
            "Hay 2 programas en marcha y se detendrán: «a» y «b»."
        );
        assert_eq!(
            body(&["a", "b", "c"]),
            "Hay 3 programas en marcha y se detendrán: «a», «b» y «c»."
        );
        assert_eq!(
            body(&["a", "b", "c", "d", "e"]),
            "Hay 5 programas en marcha y se detendrán: «a», «b», «c» y 2 más."
        );
    }
}
