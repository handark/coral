//! The window: vertical tab sidebar, the terminal pane and the status bar.

use std::rc::Rc;

use coral_config::{Config, ConfigError};
use coral_theme::{CORAL_DARK, Theme};
use gpui::{
    Context, Entity, FontWeight, SharedString, Subscription, Window, WindowBackgroundAppearance,
    div, prelude::*, px,
};

use crate::paint::{rgb, rgba};
use crate::terminal_view::{Exited, TabInfo, TerminalView, group_thousands};

const THEME: &Theme = &CORAL_DARK;
const UI_FONT: &str = ".SystemUIFont";
const SIDEBAR_WIDTH: f32 = 220.0;

pub fn background_for(config: &Config) -> WindowBackgroundAppearance {
    if config.window.opacity >= 1.0 {
        WindowBackgroundAppearance::Opaque
    } else if config.window.blur {
        WindowBackgroundAppearance::Blurred
    } else {
        WindowBackgroundAppearance::Transparent
    }
}

pub struct Workspace {
    config: Rc<Config>,
    config_error: Option<ConfigError>,
    terminal: Entity<TerminalView>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(
        config: Rc<Config>,
        config_error: Option<ConfigError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let terminal = cx.new(|cx| TerminalView::new(config.clone(), window, cx));
        let subscriptions = vec![
            cx.observe(&terminal, |_, _, cx| cx.notify()),
            // One tab for now: when its shell exits, the app is done.
            cx.subscribe(&terminal, |_, _, _: &Exited, cx| cx.quit()),
        ];
        Self {
            config,
            config_error,
            terminal,
            _subscriptions: subscriptions,
        }
    }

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
                self.terminal
                    .update(cx, |t, cx| t.set_config(config.clone(), cx));
                self.config = config;
                self.config_error = None;
            }
            Err(e) => self.config_error = Some(e),
        }
        cx.notify();
    }

    fn sidebar(&self, info: &TabInfo) -> impl IntoElement {
        let ui = THEME.ui;
        let r = THEME.radii;
        let opacity = self.config.window.opacity;
        let tab = |info: &TabInfo, index: usize, selected: bool| {
            div()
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
                .child(
                    div()
                        .flex_none()
                        .mt(px(6.0))
                        .size(px(8.0))
                        .rounded_full()
                        .when(info.running, |d| {
                            d.bg(rgb(ui.accent))
                                .border_2()
                                .border_color(rgba(ui.accent, 0.18))
                        })
                        .when(!info.running, |d| d.bg(rgb(ui.track_strong))),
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
                                .child(info.subtitle.clone()),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .mt(px(2.0))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(ui.text_muted))
                        .child(format!("⌘{index}")),
                )
        };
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
                    .mx(px(4.0))
                    .mb(px(4.0))
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(ui.text_muted))
                    .child("Pestañas"),
            )
            .child(tab(info, 1, true))
    }

    fn status_bar(&self, info: &TabInfo) -> impl IntoElement {
        let ui = THEME.ui;
        let left: SharedString = match info.searching_lines {
            Some(n) => format!("Buscando en {} líneas", group_thousands(n)).into(),
            None => info.process.clone(),
        };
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
            .child(left)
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
            .child("UTF-8")
            .when(info.cols > 0, |d| {
                d.child(format!("{}×{}", info.cols, info.rows))
            })
    }

    fn config_banner(&self, e: &ConfigError) -> impl IntoElement {
        let ui = THEME.ui;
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

fn kbd(label: &'static str) -> impl IntoElement {
    let ui = THEME.ui;
    div()
        .px(px(5.0))
        .rounded(px(THEME.radii.icon))
        .bg(rgb(ui.bg_raised))
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .child(label)
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = THEME.ui;
        let info = self.terminal.read(cx).tab_info();
        window.set_window_title(&info.title);
        let opacity = self.config.window.opacity;
        div()
            .flex()
            .size_full()
            .bg(rgba(ui.bg_base, opacity))
            .text_color(rgb(ui.text_primary))
            .when(self.config.window.sidebar, |d| d.child(self.sidebar(&info)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    // Room for the traffic lights when the sidebar is hidden.
                    .when(!self.config.window.sidebar, |d| d.pt(px(28.0)))
                    .when_some(self.config_error.as_ref(), |d, e| {
                        d.child(self.config_banner(e))
                    })
                    .child(self.terminal.clone())
                    .child(self.status_bar(&info)),
            )
    }
}
