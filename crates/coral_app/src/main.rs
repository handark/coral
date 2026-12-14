//! Coral: a macOS terminal.

mod actions;
mod input;
mod paint;
mod terminal_view;
mod workspace;

use std::rc::Rc;

use coral_config::Config;
use futures::StreamExt;
use futures::channel::mpsc::unbounded;
use gpui::{
    App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, point, prelude::*, px, size,
};

use crate::actions as act;
use crate::workspace::{Workspace, background_for};

/// The config file as TOML with every option and its default, for ⌘, when
/// the user has none yet.
const CONFIG_TEMPLATE: &str = r#"# Coral: configuración. Los cambios se aplican al guardar.

[font]
family = "Menlo"      # cualquier fuente monoespaciada instalada
size = 13
line_height = 1.3

[window]
opacity = 0.94        # 0.3 a 1.0
blur = true
padding = 12
sidebar = true

[cursor]
shape = "block"       # block, bar o underline
blink = false

[terminal]
scrollback = 10000    # líneas
shell = ""            # vacío: tu $SHELL
copy_on_select = false
option_as_meta = false  # true: Option envía Meta (ESC) en vez de @ # | [ ] { }
"#;

fn main() {
    let path = coral_config::default_path();
    let (config, config_error) = match Config::load(&path) {
        Ok(c) => (c, None),
        Err(e) => (Config::default(), Some(e)),
    };

    gpui_platform::application().run(move |cx: &mut App| {
        act::bind_keys(cx);
        cx.set_menus(act::menus());
        cx.on_action(|_: &act::Quit, cx| cx.quit());
        cx.on_action(|_: &act::Hide, cx| cx.hide());
        cx.on_action(|_: &act::HideOthers, cx| cx.hide_other_apps());
        cx.on_action(|_: &act::ShowAll, cx| cx.unhide_other_apps());
        let config_path = path.clone();
        cx.on_action(move |_: &act::OpenConfig, cx| {
            if !config_path.exists() {
                if let Some(dir) = config_path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(&config_path, CONFIG_TEMPLATE);
            }
            cx.open_with_system(&config_path);
        });

        let bounds = Bounds::centered(None, size(px(1100.0), px(700.0)), cx);
        let background = background_for(&config);
        let config = Rc::new(config);
        let open = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("Coral".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(16.0), px(16.0))),
                }),
                window_background: background,
                window_min_size: Some(size(px(520.0), px(320.0))),
                ..Default::default()
            },
            |window, cx| {
                window.on_window_should_close(cx, |_, cx| {
                    cx.quit();
                    true
                });
                cx.new(|cx| Workspace::new(config, config_error, window, cx))
            },
        );

        cx.spawn(async move |cx| {
            let window = open.await?;
            cx.update(|cx| {
                cx.on_action(move |_: &act::Minimize, cx| {
                    let _ = window.update(cx, |_, w, _| w.minimize_window());
                });
                cx.on_action(move |_: &act::ToggleFullScreen, cx| {
                    let _ = window.update(cx, |_, w, _| w.toggle_fullscreen());
                });
            });

            // Live reload: the watcher thread sends results; apply them here.
            let (tx, mut rx) = unbounded();
            let _watcher = coral_config::watch(path, move |result| {
                let _ = tx.unbounded_send(result);
            });
            while let Some(result) = rx.next().await {
                if window
                    .update(cx, |ws, w, cx| ws.apply_config(result, w, cx))
                    .is_err()
                {
                    break;
                }
            }
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);

        cx.activate(true);
    });
}
