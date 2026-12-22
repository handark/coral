//! The menu of a right click (or ⌃ click). It only offers what can be done
//! at that spot; what does not apply right now shows dimmed.

use coral_i18n::t;
use gpui::{
    Action, Context, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, MouseButton,
    Pixels, Point, SharedString, Window, anchored, deferred, div, prelude::*, px,
};

use crate::paint::{rgb, rgba};

pub enum Item {
    Entry {
        label: SharedString,
        keys: &'static str,
        enabled: bool,
        action: Box<dyn Action>,
    },
    Separator,
}

impl Item {
    pub fn new(
        label: impl Into<SharedString>,
        keys: &'static str,
        enabled: bool,
        action: impl Action,
    ) -> Self {
        Self::Entry {
            label: label.into(),
            keys,
            enabled,
            action: Box::new(action),
        }
    }

    pub fn copy(&self) -> Self {
        match self {
            Self::Entry {
                label,
                keys,
                enabled,
                action,
            } => Self::Entry {
                label: label.clone(),
                keys,
                enabled: *enabled,
                action: action.boxed_clone(),
            },
            Self::Separator => Self::Separator,
        }
    }

    fn enabled(&self) -> bool {
        matches!(self, Self::Entry { enabled: true, .. })
    }
}

pub enum MenuEvent {
    Run(Box<dyn Action>),
    Dismiss,
}

pub struct ContextMenu {
    focus: FocusHandle,
    at: Point<Pixels>,
    items: Vec<Item>,
    selected: Option<usize>,
}

impl EventEmitter<MenuEvent> for ContextMenu {}

impl Focusable for ContextMenu {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The next entry that can be chosen, going round at the ends.
fn step(enabled: &[bool], from: Option<usize>, down: bool) -> Option<usize> {
    let n = enabled.len();
    let start = match (from, down) {
        (Some(i), _) => i,
        (None, true) => n.checked_sub(1)?,
        (None, false) => 0,
    };
    (1..=n)
        .map(|k| {
            if down {
                (start + k) % n
            } else {
                (start + n - k) % n
            }
        })
        .find(|&i| enabled[i])
}

impl ContextMenu {
    pub fn new(
        at: Point<Pixels>,
        items: Vec<Item>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            focus,
            at,
            items,
            selected: None,
        }
    }

    pub fn key(&mut self, key: &str, cx: &mut Context<Self>) {
        let enabled: Vec<bool> = self.items.iter().map(Item::enabled).collect();
        match key {
            "down" => self.selected = step(&enabled, self.selected, true),
            "up" => self.selected = step(&enabled, self.selected, false),
            "home" => self.selected = step(&enabled, None, true),
            "end" => self.selected = step(&enabled, None, false),
            "escape" => cx.emit(MenuEvent::Dismiss),
            "enter" | "space" => {
                if let Some(i) = self.selected {
                    self.run(i, cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn run(&self, i: usize, cx: &mut Context<Self>) {
        if let Some(Item::Entry {
            enabled: true,
            action,
            ..
        }) = self.items.get(i)
        {
            cx.emit(MenuEvent::Run(action.boxed_clone()));
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        self.key(ev.keystroke.key.as_str(), cx);
        cx.stop_propagation();
    }
}

impl Render for ContextMenu {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = coral_theme::current().ui;
        let r = coral_theme::current().radii;
        let mut list = div()
            .id("context-menu")
            .role(gpui::Role::Menu)
            .aria_label(t!("terminal.menu"))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .occlude()
            .min_w(px(230.0))
            .flex()
            .flex_col()
            .p(px(4.0))
            .bg(rgba(ui.bg_raised, 0.98))
            .border_1()
            .border_color(rgb(ui.track))
            .rounded(px(r.control))
            .shadow_lg()
            .font_family(".SystemUIFont")
            .text_size(px(13.0));
        for (i, item) in self.items.iter().enumerate() {
            let Item::Entry {
                label,
                keys,
                enabled,
                ..
            } = item
            else {
                list = list.child(div().h(px(1.0)).mx(px(8.0)).my(px(4.0)).bg(rgb(ui.track)));
                continue;
            };
            let on = self.selected == Some(i);
            list = list.child(
                div()
                    .id(("menu-item", i))
                    .role(gpui::Role::MenuItem)
                    .aria_label(label.clone())
                    .when(on, |d| d.aria_active_descendant())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(24.0))
                    .h(px(26.0))
                    .px(px(8.0))
                    .rounded(px(r.icon))
                    .text_color(rgb(if *enabled {
                        ui.text_primary
                    } else {
                        ui.text_muted
                    }))
                    .when(!*enabled, |d| d.opacity(0.6))
                    .when(on, |d| d.bg(rgb(ui.accent_bg)))
                    .when(*enabled, |d| {
                        d.on_mouse_move(cx.listener(move |m, _, _, cx| {
                            if m.selected != Some(i) {
                                m.selected = Some(i);
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |m, _, _, cx| m.run(i, cx)))
                    })
                    .child(label.clone())
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(ui.text_muted))
                            .child(*keys),
                    ),
            );
        }
        // Any click outside only closes the menu.
        let close = |button| {
            (
                button,
                cx.listener(|_, _: &gpui::MouseDownEvent, _, cx| {
                    cx.emit(MenuEvent::Dismiss);
                    cx.stop_propagation();
                }),
            )
        };
        let (left, on_left) = close(MouseButton::Left);
        let (right, on_right) = close(MouseButton::Right);
        div()
            .id("context-menu-scrim")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(left, on_left)
            .on_mouse_down(right, on_right)
            .child(deferred(
                anchored()
                    .position(self.at)
                    .snap_to_window_with_margin(px(8.0))
                    .child(
                        div()
                            .on_mouse_down(left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down(right, |_, _, cx| cx.stop_propagation())
                            .child(list),
                    ),
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::step;

    #[test]
    fn arrows_skip_what_cannot_be_chosen() {
        let e = [false, true, false, true];
        assert_eq!(step(&e, None, true), Some(1));
        assert_eq!(step(&e, Some(1), true), Some(3));
        assert_eq!(step(&e, Some(3), true), Some(1));
        assert_eq!(step(&e, None, false), Some(3));
        assert_eq!(step(&[false], None, true), None);
        assert_eq!(step(&[], None, false), None);
    }
}
