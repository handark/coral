//! ⌘⌥T theme picker: every built-in, user, Ghostty and Warp theme. Moving
//! through the list repaints the real terminal behind it; Enter keeps the
//! theme, Esc goes back to the one you had.

use gpui::{
    Context, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, ScrollEvent,
    SharedString, Window, div, prelude::*, px,
};

use coral_theme::{Entry, Source, Theme};

use crate::paint::{rgb, rgba, selection_line};

/// Rows shown at once.
const VISIBLE: usize = 11;

fn theme() -> &'static Theme {
    coral_theme::current()
}

pub enum PickerEvent {
    /// Show this theme now, without saving it.
    Preview(&'static Theme),
    /// Keep this theme.
    Choose(String),
    /// Go back to the theme from before.
    Cancel,
}

pub struct ThemePicker {
    focus: FocusHandle,
    query: String,
    entries: Vec<Entry>,
    matches: Vec<usize>,
    selected: usize,
    top: usize,
    /// The entry being shown, so a repeat does nothing.
    previewing: Option<usize>,
    /// Trackpad scrolling comes in small steps; this adds them up.
    scroll_px: f32,
}

impl EventEmitter<PickerEvent> for ThemePicker {}

impl Focusable for ThemePicker {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ThemePicker {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let entries = coral_theme::list();
        let current = theme().name;
        let mut p = Self {
            focus,
            query: String::new(),
            matches: (0..entries.len()).collect(),
            entries,
            selected: 0,
            top: 0,
            previewing: None,
            scroll_px: 0.0,
        };
        if let Some(i) = p
            .entries
            .iter()
            .position(|e| coral_theme::same_name(&e.name, current))
        {
            p.selected = i;
            p.previewing = Some(i);
        }
        p.keep_visible();
        p
    }

    fn refilter(&mut self) {
        let mut m: Vec<(usize, i32)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| crate::palette::score(&e.name, &self.query).map(|s| (i, s)))
            .collect();
        if !self.query.trim().is_empty() {
            m.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        }
        self.matches = m.into_iter().map(|(i, _)| i).collect();
        self.selected = 0;
        self.top = 0;
    }

    fn keep_visible(&mut self) {
        let last = self.matches.len().saturating_sub(1);
        self.selected = self.selected.min(last);
        self.top = crate::palette::scroll_to(self.selected, self.top, VISIBLE);
    }

    fn preview(&mut self, cx: &mut Context<Self>) {
        let Some(&i) = self.matches.get(self.selected) else {
            return;
        };
        if self.previewing == Some(i) {
            return;
        }
        if let Some(t) = coral_theme::load(&self.entries[i]) {
            self.previewing = Some(i);
            cx.emit(PickerEvent::Preview(t));
        }
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        let Some(&i) = self.matches.get(self.selected) else {
            return;
        };
        // A file that is not a theme cannot be kept.
        if coral_theme::load(&self.entries[i]).is_some() {
            cx.emit(PickerEvent::Choose(self.entries[i].name.clone()));
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let last = self.matches.len().saturating_sub(1) as isize;
        self.selected = (self.selected as isize + by).clamp(0, last.max(0)) as usize;
        self.keep_visible();
        self.preview(cx);
    }

    /// Adds text to the search field.
    pub fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        self.query.push_str(text);
        self.refilter();
        self.preview(cx);
        cx.notify();
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.insert(crate::palette::search_text(&text), cx);
        }
    }

    /// Scripted demos: a key press.
    pub fn demo_key(&mut self, key: &str, cx: &mut Context<Self>) {
        match key {
            "down" => self.step(1, cx),
            "up" => self.step(-1, cx),
            "enter" => self.choose(cx),
            "escape" => cx.emit(PickerEvent::Cancel),
            _ => {}
        }
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        match ks.key.as_str() {
            "escape" => cx.emit(PickerEvent::Cancel),
            "enter" => self.choose(cx),
            "down" => self.step(1, cx),
            "up" => self.step(-1, cx),
            "pagedown" => self.step(VISIBLE as isize, cx),
            "pageup" => self.step(-(VISIBLE as isize), cx),
            "v" if ks.modifiers.platform => self.paste(cx),
            "backspace" => {
                if ks.modifiers.alt || ks.modifiers.platform {
                    self.query.clear();
                } else {
                    self.query.pop();
                }
                self.refilter();
                self.preview(cx);
            }
            _ => {
                let typed = ks
                    .key_char
                    .as_deref()
                    .filter(|_| !ks.modifiers.control && !ks.modifiers.platform)
                    .filter(|c| c.chars().all(|ch| !ch.is_control()));
                let Some(text) = typed else { return };
                self.query.push_str(text);
                self.refilter();
                self.preview(cx);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_wheel(&mut self, ev: &ScrollEvent, _w: &mut Window, cx: &mut Context<Self>) {
        const ROW: f32 = 34.0;
        self.scroll_px += f32::from(ev.delta.pixel_delta(px(ROW)).y);
        let rows = (self.scroll_px / ROW).trunc() as isize;
        cx.stop_propagation();
        if rows == 0 {
            return;
        }
        self.scroll_px -= rows as f32 * ROW;
        let max = self.matches.len().saturating_sub(VISIBLE) as isize;
        self.top = (self.top as isize - rows).clamp(0, max.max(0)) as usize;
        cx.notify();
    }

    fn click(&mut self, row: usize, cx: &mut Context<Self>) {
        if row == self.selected {
            self.choose(cx);
        } else {
            self.selected = row;
            self.preview(cx);
            cx.notify();
        }
    }
}

/// The theme's background with its six main colors on it.
fn swatch(t: Option<&'static Theme>) -> impl IntoElement {
    let ui = theme().ui;
    let mut d = div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(3.0))
        .px(px(6.0))
        .h(px(20.0))
        .rounded(px(5.0))
        .border_1()
        .border_color(rgba(ui.text_muted, 0.25));
    match t {
        Some(t) => {
            d = d.bg(rgb(t.terminal.background));
            for i in [1, 2, 3, 4, 5, 6] {
                d = d.child(
                    div()
                        .size(px(7.0))
                        .rounded_full()
                        .bg(rgb(t.terminal.ansi[i])),
                );
            }
            d.child(
                div()
                    .ml(px(2.0))
                    .w(px(10.0))
                    .h(px(2.0))
                    .rounded_full()
                    .bg(rgb(t.terminal.foreground)),
            )
        }
        None => d.w(px(76.0)),
    }
}

fn source_label(s: Source) -> &'static str {
    s.label()
}

impl Render for ThemePicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = theme().ui;
        let r = theme().radii;
        // Scrolling may leave the selection off screen; only keep in range.
        self.selected = self.selected.min(self.matches.len().saturating_sub(1));
        self.top = self.top.min(self.matches.len().saturating_sub(VISIBLE));
        let query: SharedString = if self.query.is_empty() {
            "Busca un tema…".into()
        } else {
            self.query.clone().into()
        };
        let count = self.matches.len();
        let count_label: SharedString = match count {
            1 => "1 tema".into(),
            n => format!("{n} temas").into(),
        };

        let mut list = div().flex().flex_col().py(px(4.0));
        for row in self.top..(self.top + VISIBLE).min(count) {
            let i = self.matches[row];
            let e = &self.entries[i];
            let t = coral_theme::load(e);
            let on = row == self.selected;
            list = list.child(
                div()
                    .id(("theme", i))
                    .role(gpui::Role::ListBoxOption)
                    .aria_label(SharedString::from(e.name.clone()))
                    .aria_selected(on)
                    .when(on, |d| d.aria_active_descendant())
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(10.0))
                    .h(px(34.0))
                    .mx(px(4.0))
                    .rounded(px(r.control))
                    .border_1()
                    .border_color(rgba(ui.accent, 0.0))
                    .when(on, |d| {
                        d.bg(rgb(ui.accent_bg)).border_color(selection_line(&ui))
                    })
                    .when(!on, |d| d.hover(|s| s.bg(rgba(ui.bg_surface, 0.8))))
                    .child(swatch(t))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.0))
                            .text_color(match (on, t.is_some()) {
                                (_, false) => rgb(ui.text_muted),
                                (true, true) => rgb(ui.text_primary),
                                (false, true) => rgb(ui.text_body),
                            })
                            .child(if t.is_some() {
                                SharedString::from(e.name.clone())
                            } else {
                                format!("{} (no se pudo leer)", e.name).into()
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(11.0))
                            .text_color(rgb(if on { ui.accent_fg } else { ui.text_muted }))
                            .child(source_label(e.source)),
                    )
                    .on_click(cx.listener(move |p, _, _, cx| p.click(row, cx))),
            );
        }

        let key = |k: &'static str, what: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(
                    div()
                        .px(px(5.0))
                        .rounded(px(r.icon))
                        .bg(rgb(ui.bg_surface))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(ui.text_body))
                        .child(k),
                )
                .child(what)
        };

        // A clear scrim: the terminal behind it is the preview.
        div()
            .id("theme-scrim")
            .absolute()
            .inset_0()
            // The terminal behind must not take the mouse (and with it the
            // keyboard) while the picker is open.
            .occlude()
            .flex()
            .justify_end()
            .items_start()
            .pt(px(52.0))
            .pr(px(20.0))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(PickerEvent::Cancel)))
            .child(
                div()
                    .id("theme-picker")
                    .role(gpui::Role::Dialog)
                    .aria_label("Temas")
                    .track_focus(&self.focus)
                    .on_key_down(cx.listener(Self::on_key))
                    .on_action(cx.listener(|p, _: &crate::actions::Paste, _, cx| p.paste(cx)))
                    .on_scroll(cx.listener(Self::on_wheel))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|p, _, window, cx| p.focus.focus(window, cx)),
                    )
                    .w(px(380.0))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .bg(rgba(ui.bg_raised, 0.98))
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
                                    .flex()
                                    .items_center()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_color(if self.query.is_empty() {
                                                rgb(ui.text_muted)
                                            } else {
                                                rgb(ui.text_primary)
                                            })
                                            .child(query),
                                    )
                                    .child(
                                        div().ml(px(1.0)).w(px(1.5)).h(px(18.0)).bg(rgb(ui.accent)),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(12.0))
                                    .text_color(rgb(ui.text_muted))
                                    .child(count_label),
                            ),
                    )
                    .when(count == 0, |d| {
                        d.child(
                            div()
                                .px(px(14.0))
                                .py(px(12.0))
                                .text_size(px(13.0))
                                .text_color(rgb(ui.text_muted))
                                .child("Ningún tema se llama así. Prueba con otra palabra."),
                        )
                    })
                    .child(div().relative().child(list).when(count > VISIBLE, |d| {
                        // A slim thumb: where in the list you are.
                        let track = VISIBLE as f32 * 34.0;
                        let h = (track * VISIBLE as f32 / count as f32).max(24.0);
                        let y = (track - h) * self.top as f32 / (count - VISIBLE) as f32;
                        d.child(
                            div()
                                .absolute()
                                .right(px(3.0))
                                .top(px(4.0 + y))
                                .w(px(3.0))
                                .h(px(h))
                                .rounded_full()
                                .bg(rgba(ui.text_muted, 0.45)),
                        )
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.0))
                            .px(px(14.0))
                            .h(px(36.0))
                            .border_t_1()
                            .border_color(rgb(ui.track))
                            .text_size(px(11.0))
                            .text_color(rgb(ui.text_muted))
                            .child(key("↑↓", "probar"))
                            .child(key("↩", "guardar"))
                            .child(key("esc", "volver")),
                    ),
            )
    }
}
