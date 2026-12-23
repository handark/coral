//! The card that saves a command as a favorite, or changes one.

use coral_i18n::t;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    SharedString, Stateful, Subscription, Window, div, prelude::*, px,
};

use crate::favorites::{self, Draft, Favorite, suggest_name};
use crate::paint::{rgb, rgba};
use crate::settings::{control, field_box, seg};
use crate::text_field::{FieldEvent, TextField};

pub struct Close;

pub struct FavoriteForm {
    focus: FocusHandle,
    draft: Draft,
    mono: SharedString,
    name: Entity<TextField>,
    /// `None` for a command of several lines, which this field cannot hold.
    command: Option<Entity<TextField>>,
    /// Why it could not be saved.
    error: Option<String>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Close> for FavoriteForm {}

impl Focusable for FavoriteForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.name.read(cx).focus_handle(cx)
    }
}

impl FavoriteForm {
    pub fn new(
        draft: Draft,
        mono: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| {
            let mut f = TextField::new(
                t!("favorites.name"),
                t!("favorites.name_hint"),
                &draft.name,
                window,
                cx,
            );
            f.select_all();
            f
        });
        name.read(cx).focus_handle(cx).focus(window, cx);
        let command = (!draft.command.contains('\n')).then(|| {
            cx.new(|cx| TextField::new(t!("favorites.command"), "", &draft.command, window, cx))
        });
        let subs = std::iter::once(&name)
            .chain(&command)
            .map(|field| {
                cx.subscribe(field, |f, _, ev: &FieldEvent, cx| match ev {
                    FieldEvent::Submit => f.save(cx),
                    FieldEvent::Cancel => cx.emit(Close),
                    FieldEvent::Changed => cx.notify(),
                    FieldEvent::Blur => {}
                })
            })
            .collect();
        Self {
            focus: cx.focus_handle(),
            draft,
            mono,
            name,
            command,
            error: None,
            _subs: subs,
        }
    }

    fn command_text(&self, cx: &App) -> String {
        match &self.command {
            Some(c) => c.read(cx).text().trim().to_owned(),
            None => self.draft.command.clone(),
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let command = self.command_text(cx);
        if command.is_empty() {
            return;
        }
        let name = match self.name.read(cx).text().trim() {
            "" => suggest_name(&command),
            n => n.to_owned(),
        };
        let folder = self.draft.folder.clone();
        let result = favorites::save(Favorite {
            id: self.draft.id.unwrap_or(0),
            name,
            command,
            cwd: folder.filter(|_| self.draft.in_folder),
            new_tab: self.draft.new_tab,
        });
        self.done(result, cx);
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.draft.id {
            self.done(favorites::remove(id), cx);
        }
    }

    fn done(&mut self, result: std::io::Result<()>, cx: &mut Context<Self>) {
        match result {
            Ok(()) => {
                // The stars of every window.
                cx.refresh_windows();
                cx.emit(Close);
            }
            Err(e) => {
                self.error = Some(t!("favorites.unsaved", error = e));
                cx.notify();
            }
        }
    }

    /// Scripted demos.
    pub fn demo_step(&mut self, step: &str, cx: &mut Context<Self>) {
        if let Some(text) = step.strip_prefix("type:") {
            self.name.update(cx, |f, cx| f.insert(text, cx));
        } else if let Some(key) = step.strip_prefix("key:") {
            let m = gpui::Modifiers::default();
            self.name.update(cx, |f, cx| f.key(key, m, cx));
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev.keystroke.key.as_str() {
            "escape" => cx.emit(Close),
            "tab" => {
                let forward = !ev.keystroke.modifiers.shift;
                crate::a11y::step_focus(&self.focus, forward, window, cx);
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn folder_choice(
        &self,
        id: &'static str,
        label: SharedString,
        in_folder: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        let ui = coral_theme::current().ui;
        let on = self.draft.in_folder == in_folder;
        control(id, label.clone())
            .role(gpui::Role::RadioButton)
            .aria_toggled(if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .px(px(10.0))
            .py(px(4.0))
            .rounded(px(coral_theme::current().radii.icon))
            .max_w(px(250.0))
            .truncate()
            .map(|d| {
                if on {
                    d.bg(rgb(ui.accent_bg))
                        .text_color(rgb(ui.accent_fg))
                        .font_weight(FontWeight::SEMIBOLD)
                } else {
                    d.hover(|s| s.bg(rgb(ui.bg_surface)))
                }
            })
            .child(label)
            .on_click(cx.listener(move |f, _, _, cx| {
                f.draft.in_folder = in_folder;
                cx.notify();
            }))
    }

    fn tab_switch(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let ui = coral_theme::current().ui;
        let on = self.draft.new_tab;
        control("favorite-tab", t!("favorites.open_tab"))
            .role(gpui::Role::Switch)
            .aria_toggled(if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .w(px(38.0))
            .h(px(22.0))
            .p(px(3.0))
            .rounded(px(coral_theme::current().radii.toggle))
            .bg(rgb(if on { ui.success } else { ui.track_strong }))
            .flex()
            .when(on, |d| d.justify_end())
            .child(
                div()
                    .size(px(16.0))
                    .rounded(px(8.0))
                    .bg(rgb(coral_theme::Rgb::hex(0xffffff))),
            )
            .on_click(cx.listener(|f, _, _, cx| {
                f.draft.new_tab = !f.draft.new_tab;
                cx.notify();
            }))
    }
}

fn labelled(label: &'static str, content: impl IntoElement) -> gpui::Div {
    let ui = coral_theme::current().ui;
    div()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(ui.text_muted))
                .child(label),
        )
        .child(content)
}

impl Render for FavoriteForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = coral_theme::current().ui;
        let r = coral_theme::current().radii;
        let title = if self.draft.id.is_some() {
            t!("favorites.change")
        } else {
            t!("favorites.save_title")
        };
        let ready = !self.command_text(cx).is_empty();
        let command = match &self.command {
            Some(c) => field_box(c).font_family(self.mono.clone()),
            None => div()
                .max_h(px(110.0))
                .overflow_hidden()
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(r.control))
                .bg(rgb(ui.bg_base))
                .font_family(self.mono.clone())
                .text_size(px(12.0))
                .child(self.draft.command.clone()),
        };
        let action = |id: &'static str, label: &'static str, keys: &'static str| {
            control(id, label)
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(14.0))
                .py(px(6.0))
                .rounded(px(r.control))
                .font_weight(FontWeight::MEDIUM)
                .child(label)
                .when(!keys.is_empty(), |d| {
                    d.child(div().text_size(px(11.0)).child(keys))
                })
        };
        div()
            .id("favorite-form-scrim")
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
                    .id("favorite-form")
                    .role(gpui::Role::Dialog)
                    .aria_label(title)
                    .track_focus(&self.focus)
                    .tab_group()
                    .on_key_down(cx.listener(Self::on_key))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .w(px(500.0))
                    .max_w(gpui::relative(0.94))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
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
                    .child(labelled(t!("favorites.name"), field_box(&self.name)))
                    .child(labelled(t!("favorites.command"), command))
                    .when_some(self.draft.folder.as_deref(), |d, folder| {
                        let folder = crate::terminal_view::short_folder(folder);
                        d.child(labelled(
                            t!("favorites.folder"),
                            seg()
                                .child(self.folder_choice(
                                    "favorite-there",
                                    t!("favorites.always_in", folder = folder).into(),
                                    true,
                                    cx,
                                ))
                                .child(self.folder_choice(
                                    "favorite-here",
                                    t!("favorites.anywhere").into(),
                                    false,
                                    cx,
                                )),
                        ))
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(16.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(ui.text_primary))
                                            .child(t!("favorites.open_tab")),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(rgb(ui.text_muted))
                                            .child(t!("favorites.open_tab_help")),
                                    ),
                            )
                            .child(self.tab_switch(cx)),
                    )
                    .when_some(self.error.clone(), |d, e| {
                        d.child(
                            crate::a11y::announce(div().id("favorite-error"), e.clone(), true)
                                .text_size(px(12.0))
                                .text_color(rgb(ui.danger))
                                .child(e),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .pt(px(4.0))
                            .when(self.draft.id.is_some(), |d| {
                                d.child(
                                    action("favorite-remove", t!("favorites.remove"), "")
                                        .px(px(8.0))
                                        .text_color(rgb(ui.danger))
                                        .hover(|s| s.bg(rgb(ui.bg_surface)))
                                        .on_click(cx.listener(|f, _, _, cx| f.remove(cx))),
                                )
                            })
                            .child(div().flex_1())
                            .child(
                                action("favorite-cancel", t!("confirm.cancel"), "esc")
                                    .bg(rgb(ui.bg_surface))
                                    .border_color(rgb(ui.track))
                                    .hover(|s| s.text_color(rgb(ui.text_primary)))
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Close))),
                            )
                            .child(
                                action("favorite-save", t!("favorites.save"), "↩")
                                    .bg(rgb(ui.accent))
                                    .text_color(rgb(ui.on_accent))
                                    .when(!ready, |d| d.opacity(0.5))
                                    .hover(|s| s.opacity(0.9))
                                    .on_click(cx.listener(|f, _, _, cx| f.save(cx))),
                            ),
                    ),
            )
    }
}
