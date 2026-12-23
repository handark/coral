//! ⌘⇧F: your favorite commands. Type part of the name or of the command
//! and press Enter to run it.

use coral_i18n::{t, tn};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, HighlightStyle,
    KeyDownEvent, ScrollEvent, SharedString, StyledText, Subscription, Window, div, prelude::*, px,
};

use crate::favorites::{self, Favorite};
use crate::paint::{rgb, rgba, selection_line};
use crate::palette::scroll_to;
use crate::terminal_view::highlighted;
use crate::text_field::{FieldEvent, TextField};

pub enum PanelEvent {
    /// Runs it; true in a new tab even if it is not set to.
    Run(Favorite, bool),
    Change(Favorite),
    Dismiss,
}

const VISIBLE: usize = 7;
const ROW: f32 = 50.0;
/// Characters of the command that fit in a row.
const FITS: usize = 52;

pub struct FavoritesPanel {
    query: Entity<TextField>,
    /// The family commands are written in.
    mono: SharedString,
    selected: usize,
    top: usize,
    scroll_px: f32,
    _query_sub: Subscription,
}

impl EventEmitter<PanelEvent> for FavoritesPanel {}

impl Focusable for FavoritesPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.query.read(cx).focus_handle(cx)
    }
}

impl FavoritesPanel {
    pub fn new(mono: SharedString, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| {
            TextField::new(
                t!("favorites.search"),
                t!("favorites.search"),
                "",
                window,
                cx,
            )
        });
        query.read(cx).focus_handle(cx).focus(window, cx);
        let sub = cx.subscribe(&query, |p, _, ev: &FieldEvent, cx| {
            if let FieldEvent::Changed = ev {
                p.selected = 0;
                p.top = 0;
                cx.notify();
            }
        });
        Self {
            query,
            mono,
            selected: 0,
            top: 0,
            scroll_px: 0.0,
            _query_sub: sub,
        }
    }

    fn hits(&self, cx: &App) -> Vec<favorites::Hit> {
        favorites::search(&favorites::all(), self.query.read(cx).text())
    }

    fn at(&self, row: usize, cx: &App) -> Option<Favorite> {
        let hit = self.hits(cx).into_iter().nth(row)?;
        favorites::all().get(hit.index).cloned()
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let last = self.hits(cx).len().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(by).min(last);
        self.top = scroll_to(self.selected, self.top, VISIBLE);
        cx.notify();
    }

    /// Scripted demos: text for the search field.
    pub fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        self.query.update(cx, |q, cx| q.insert(text, cx));
    }

    /// Returns true when the key was used; the rest go to the search field.
    pub fn key(&mut self, key: &str, cmd: bool, cx: &mut Context<Self>) -> bool {
        match key {
            "escape" => cx.emit(PanelEvent::Dismiss),
            "down" => self.step(1, cx),
            "up" => self.step(-1, cx),
            "pagedown" => self.step(VISIBLE as isize, cx),
            "pageup" => self.step(-(VISIBLE as isize), cx),
            "enter" => {
                if let Some(f) = self.at(self.selected, cx) {
                    cx.emit(PanelEvent::Run(f, cmd));
                }
            }
            "e" if cmd => {
                if let Some(f) = self.at(self.selected, cx) {
                    cx.emit(PanelEvent::Change(f));
                }
            }
            _ => return false,
        }
        true
    }

    /// Before the search field, which has its own use for the arrows.
    fn on_key(&mut self, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        // Enter and the arrows belong to an accent being composed.
        if self.query.read(cx).composing() || (ks.key == "enter" && ev.is_held) {
            return;
        }
        if self.key(&ks.key, ks.modifiers.platform, cx) {
            cx.stop_propagation();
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
        let max = self.hits(cx).len().saturating_sub(VISIBLE);
        self.top = self.top.saturating_add_signed(-rows).min(max);
        cx.notify();
    }

    fn row(
        &self,
        row: usize,
        hit: &favorites::Hit,
        f: &Favorite,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let ui = coral_theme::current().ui;
        let r = coral_theme::current().radii;
        let on = row == self.selected;
        let place = f.cwd.as_deref().map(crate::terminal_view::short_folder);
        let mut spoken = format!("{}, {}", f.name, f.command);
        for part in place
            .as_deref()
            .into_iter()
            .chain(f.new_tab.then(|| t!("favorites.new_tab")))
        {
            spoken.push_str(", ");
            spoken.push_str(part);
        }
        let (command, matched) = favorites::excerpt(&f.command, &hit.command, FITS);
        // One text and not one box per match, so a long command ends in «…».
        let marks: Vec<_> = command
            .char_indices()
            .enumerate()
            .filter(|(i, _)| matched.contains(i))
            .map(|(_, (at, ch))| {
                let style = HighlightStyle {
                    color: Some(rgb(ui.accent_fg).into()),
                    font_weight: Some(FontWeight::BOLD),
                    ..Default::default()
                };
                (at..at + ch.len_utf8(), style)
            })
            .collect();
        let change = f.clone();
        div()
            .id(("favorite", row))
            .group("favorite")
            .role(gpui::Role::ListBoxOption)
            .aria_label(SharedString::from(spoken))
            .aria_selected(on)
            .when(on, |d| d.aria_active_descendant())
            .flex()
            .items_center()
            .gap(px(12.0))
            .h(px(ROW))
            .mx(px(4.0))
            .px(px(12.0))
            .rounded(px(r.control))
            .border_1()
            .border_color(rgba(ui.accent, 0.0))
            .when(on, |d| {
                d.bg(rgb(ui.accent_bg)).border_color(selection_line(&ui))
            })
            .when(!on, |d| d.hover(|s| s.bg(rgba(ui.bg_surface, 0.8))))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .overflow_hidden()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .child(highlighted(
                                &f.name,
                                &hit.name,
                                rgb(ui.text_primary),
                                rgb(ui.accent_fg),
                            )),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_family(self.mono.clone())
                            .text_size(px(11.5))
                            .text_color(rgb(ui.text_muted))
                            .child(StyledText::new(command).with_highlights(marks)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .items_end()
                    .gap(px(2.0))
                    .max_w(px(170.0))
                    .text_size(px(11.5))
                    .text_color(rgb(ui.text_muted))
                    .children(place.map(|p| div().max_w(px(170.0)).truncate().child(p)))
                    .when(f.new_tab, |d| d.child(t!("favorites.new_tab"))),
            )
            .child(
                div()
                    .id(("favorite-change", row))
                    .role(gpui::Role::Button)
                    .aria_label(t!("favorites.change"))
                    .flex_none()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(r.icon))
                    .text_size(px(12.0))
                    .text_color(rgb(ui.text_body))
                    // Always there, so the row does not move.
                    .when(!on, |d| {
                        d.opacity(0.0).group_hover("favorite", |s| s.opacity(1.0))
                    })
                    .hover(|s| s.bg(rgb(ui.bg_surface)).text_color(rgb(ui.text_primary)))
                    .child(t!("favorites.edit"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(PanelEvent::Change(change.clone()));
                    })),
            )
            .on_click(cx.listener(move |p, _, _, cx| {
                if let Some(f) = p.at(row, cx) {
                    cx.emit(PanelEvent::Run(f, false));
                }
            }))
    }
}

/// How to save the first one.
fn nothing_yet() -> impl IntoElement {
    let ui = coral_theme::current().ui;
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.0))
        .px(px(40.0))
        .py(px(28.0))
        .text_size(px(13.0))
        .text_center()
        .child(
            div()
                .text_size(px(24.0))
                .text_color(rgb(ui.accent_fg))
                .child("☆"),
        )
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(ui.text_primary))
                .child(t!("favorites.none")),
        )
        .child(
            div()
                .line_height(px(19.0))
                .text_color(rgb(ui.text_muted))
                .child(t!("favorites.how")),
        )
}

impl Render for FavoritesPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = coral_theme::current().ui;
        let r = coral_theme::current().radii;
        let all = favorites::all();
        let hits = self.hits(cx);
        self.selected = self.selected.min(hits.len().saturating_sub(1));
        self.top = self.top.min(hits.len().saturating_sub(VISIBLE));
        let mut list = div().flex().flex_col().py(px(4.0));
        for (row, hit) in hits.iter().enumerate().skip(self.top).take(VISIBLE) {
            list = list.child(self.row(row, hit, &all[hit.index], cx));
        }
        div()
            .id("favorites-scrim")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(70.0))
            .bg(rgba(ui.bg_base, 0.35))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(PanelEvent::Dismiss)))
            .child(
                div()
                    .id("favorites")
                    .role(gpui::Role::Dialog)
                    .aria_label(t!("favorites.title"))
                    .capture_key_down(cx.listener(Self::on_key))
                    .on_scroll(cx.listener(Self::on_wheel))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .w(px(640.0))
                    .max_w(gpui::relative(0.94))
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
                            .gap(px(10.0))
                            .px(px(16.0))
                            .h(px(44.0))
                            .border_b_1()
                            .border_color(rgb(ui.track))
                            .text_size(px(14.0))
                            .child(div().text_color(rgb(ui.accent_fg)).child("★"))
                            .child(div().flex_1().min_w_0().child(self.query.clone()))
                            .when(!all.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.0))
                                        .text_color(rgb(ui.text_muted))
                                        .child(tn!("favorites.count", hits.len())),
                                )
                            }),
                    )
                    .when(all.is_empty(), |d| d.child(nothing_yet()))
                    .when(hits.is_empty() && !all.is_empty(), |d| {
                        d.child(
                            div()
                                .px(px(16.0))
                                .py(px(14.0))
                                .text_size(px(13.0))
                                .text_color(rgb(ui.text_muted))
                                .child(t!("favorites.no_match")),
                        )
                    })
                    .when(!hits.is_empty(), |d| {
                        d.child(list).child(
                            div()
                                .flex()
                                .items_center()
                                .h(px(30.0))
                                .px(px(16.0))
                                .border_t_1()
                                .border_color(rgb(ui.track))
                                .text_size(px(11.0))
                                .text_color(rgb(ui.text_muted))
                                .child(t!("favorites.keys")),
                        )
                    }),
            )
    }
}
