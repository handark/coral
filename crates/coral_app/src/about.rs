//! «Acerca de Coral»: who made it, the license and where the source is.
//! The GPL asks interactive programs to show these notices, and Coral's
//! additional terms ask modified versions to keep this attribution.

use gpui::{
    Context, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, Window, div,
    prelude::*, px,
};

use coral_theme::Theme;

use crate::paint::{rgb, rgba};

pub const AUTHOR: &str = "José Luis Orozco";
pub const REPO: &str = "https://github.com/handark/coral";
const YEAR: &str = "2026";

fn theme() -> &'static Theme {
    coral_theme::current()
}

pub struct Close;

pub struct About {
    focus: FocusHandle,
}

impl EventEmitter<Close> for About {}

impl Focusable for About {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl About {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self { focus }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev.keystroke.key.as_str() {
            "escape" => cx.emit(Close),
            // On a link, Enter opens it.
            "enter" if self.focus.is_focused(window) => cx.emit(Close),
            "enter" | "space" => return,
            "tab" => {
                let forward = !ev.keystroke.modifiers.shift;
                crate::a11y::step_focus(&self.focus, forward, window, cx);
            }
            _ => {}
        }
        cx.stop_propagation();
    }
}

/// The third-party license texts: in the app bundle, else on GitHub.
fn third_party_url() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            let p = exe
                .parent()?
                .parent()?
                .join("Resources/THIRD_PARTY_LICENSES.txt");
            p.exists().then(|| format!("file://{}", p.display()))
        })
        .unwrap_or_else(|| format!("{REPO}/blob/main/THIRD_PARTY_LICENSES.txt"))
}

impl Render for About {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = theme().ui;
        let r = theme().radii;
        let link = |id: &'static str, label: &'static str, url: String| {
            div()
                .id(id)
                .role(gpui::Role::Link)
                .aria_label(label)
                .tab_index(0)
                .rounded(px(r.icon))
                .border_1()
                .border_color(rgba(ui.focus, 0.0))
                .focus_visible(|s| s.border_color(rgb(ui.focus)))
                .cursor_pointer()
                .text_color(rgb(ui.accent_fg))
                .hover(|s| s.underline())
                .child(label)
                .on_click(move |_, _, cx| cx.open_url(&url))
        };
        div()
            .id("about-scrim")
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
                    .id("about")
                    .role(gpui::Role::Dialog)
                    .aria_label("Acerca de Coral")
                    .track_focus(&self.focus)
                    .tab_group()
                    .on_key_down(cx.listener(Self::on_key))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .w(px(400.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(14.0))
                    .px(px(32.0))
                    .py(px(28.0))
                    .bg(rgba(ui.bg_raised, 0.98))
                    .border_1()
                    .border_color(rgb(ui.track))
                    .rounded(px(r.card))
                    .shadow_lg()
                    .font_family(".SystemUIFont")
                    .text_size(px(13.0))
                    .text_color(rgb(ui.text_body))
                    // The icon's prompt, drawn in type.
                    .child(
                        div()
                            .size(px(64.0))
                            .rounded(px(15.0))
                            .bg(rgb(coral_theme::Rgb::hex(0x1c1d22)))
                            .border_1()
                            .border_color(rgba(ui.text_primary, 0.12))
                            .flex()
                            .items_center()
                            .justify_center()
                            .font_family("Menlo")
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(26.0))
                            .child(
                                div()
                                    .text_color(rgb(coral_theme::Rgb::hex(0xff9985)))
                                    .child(">"),
                            )
                            .child(
                                div()
                                    .text_color(rgb(coral_theme::Rgb::hex(0xf4f4f6)))
                                    .child("_"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(20.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(ui.text_primary))
                                    .child("Coral"),
                            )
                            .child(
                                div()
                                    .text_color(rgb(ui.text_muted))
                                    .child(format!("Versión {}", env!("CARGO_PKG_VERSION"))),
                            ),
                    )
                    .child(div().child(format!("© {YEAR} {AUTHOR}")))
                    .child(div().text_center().text_color(rgb(ui.text_muted)).child(
                        "Software libre bajo la licencia GPL-3.0-only, con términos \
                                 adicionales: las versiones modificadas conservan esta \
                                 atribución y usan otro nombre e icono. Se ofrece sin \
                                 ninguna garantía.",
                    ))
                    .child(
                        div()
                            .flex()
                            .gap(px(18.0))
                            .child(link("about-repo", "Código fuente", REPO.into()))
                            .child(link(
                                "about-license",
                                "Licencia",
                                format!("{REPO}/blob/main/LICENSE"),
                            ))
                            .child(link(
                                "about-third",
                                "Licencias de terceros",
                                third_party_url(),
                            )),
                    ),
            )
    }
}
