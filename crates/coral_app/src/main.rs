//! Coral: a macOS terminal.

mod a11y;
mod about;
mod actions;
mod confirm;
mod context_menu;
mod git;
mod history;
mod history_panel;
mod input;
mod paint;
mod palette;
mod pane_tree;
mod prompt;
mod session_store;
mod settings;
mod shortcuts;
mod terminal_view;
mod text_field;
mod theme_picker;
mod themes;
mod workspace;

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use coral_config::{Config, ConfigError};
use futures::StreamExt;
use futures::channel::mpsc::unbounded;
use gpui::{
    App, Bounds, TitlebarOptions, WindowBounds, WindowHandle, WindowOptions, point, prelude::*, px,
    size,
};

use crate::actions as act;
use crate::session_store::SavedWindow;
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
recent_folders = true # las últimas carpetas en cada pestaña nueva

[cursor]
shape = "block"       # block, bar o underline
blink = false

[terminal]
scrollback = 10000    # líneas
shell = ""            # vacío: tu $SHELL
copy_on_select = false
option_as_meta = false  # true: Option envía Meta (ESC) en vez de @ # | [ ] { }
shell_integration = true  # bloques, código de salida y carpeta (no toca tus dotfiles)
editor = true             # editor propio en el prompt: colores, Tab, sugerencias y Ctrl+R
ssh_integration = true    # bloques y editor también dentro de `ssh` (no instala nada en el servidor)

[theme]
name = "Coral Dark"   # ⌘⌥T elige con vista previa; vale cualquier tema de Ghostty o Warp
# Claro u oscuro según macOS (en vez de name):
# light = "Coral Light"
# dark = "Coral Dark"

[ai]
enabled = true
provider = "anthropic"  # anthropic, openai, gemini, openai-compatible u ollama
fast_model = ""         # vacío: el habitual del proveedor (# pregunta y proyectos)
smart_model = ""        # vacío: el habitual del proveedor (Explicar errores)
monthly_limit_usd = 5.0
confirm_send = true     # enseña lo que se envía antes de cada pregunta
# OpenRouter, Groq, LM Studio y otros: provider = "openai-compatible" y su dirección
# base_url = "https://openrouter.ai/api/v1"
# Ollama usa el primer modelo instalado si no eliges ninguno; nada sale de tu Mac.
"#;

fn open_workspace(
    config: Rc<Config>,
    config_error: Option<ConfigError>,
    restore: Option<SavedWindow>,
    cwd: Option<PathBuf>,
    cx: &mut App,
) {
    let mut bounds = Bounds::centered(None, size(px(1100.0), px(700.0)), cx);
    // Scripted UI tests: CORAL_WINDOW_ORIGIN=x,y puts the window where a
    // sliver stays visible, so macOS keeps drawing it behind other apps.
    if let Some((x, y)) = std::env::var("CORAL_WINDOW_ORIGIN")
        .ok()
        .and_then(|v| {
            v.split_once(',')
                .map(|(x, y)| (x.parse::<f32>(), y.parse::<f32>()))
        })
        .and_then(|(x, y)| Some((x.ok()?, y.ok()?)))
    {
        bounds.origin = point(px(x), px(y));
    }
    let background = background_for(&config);
    cx.open_window(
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
        |window, cx| cx.new(|cx| Workspace::new(config, config_error, restore, cwd, window, cx)),
    )
    .detach_and_log_err(cx);
}

pub(crate) fn workspaces(cx: &App) -> Vec<WindowHandle<Workspace>> {
    cx.windows()
        .into_iter()
        .filter_map(|w| w.downcast::<Workspace>())
        .collect()
}

/// ⌘Q: asks once, in the front window, when any program is still running.
fn request_quit(cx: &mut App) {
    let windows = workspaces(cx);
    let running: Vec<String> = windows
        .iter()
        .filter_map(|w| w.update(cx, |ws, _, cx| ws.running_programs(cx)).ok())
        .flatten()
        .collect();
    let front = cx
        .active_window()
        .and_then(|w| w.downcast::<Workspace>())
        .or_else(|| windows.first().copied());
    let Some(front) = front.filter(|_| !running.is_empty()) else {
        cx.quit();
        return;
    };
    let in_front = cx.active_window().is_some() || std::env::var_os("CORAL_BACKGROUND").is_some();
    let _ = front.update(cx, |ws, window, cx| {
        if !in_front {
            // Every window is minimized: the question must be seen.
            window.activate_window();
        }
        ws.ask_close(confirm::Target::Quit, running, window, cx);
    });
}

fn save_session(cx: &mut App) {
    let windows: Vec<SavedWindow> = workspaces(cx)
        .into_iter()
        .filter_map(|w| w.read(cx).ok().map(|ws| ws.snapshot(cx)))
        .collect();
    if let Err(e) = session_store::save(&session_store::default_path(), windows) {
        eprintln!("coral: no pude guardar la sesión: {e}");
    }
}

fn demo_key(keys: &str) -> Option<gpui::Keystroke> {
    // Leaked: the error of `parse` borrows its text for good.
    gpui::Keystroke::parse(Box::leak(keys.to_owned().into_boxed_str())).ok()
}

/// The events of a scripted click or drag (see `CORAL_DEMO_ACTIONS`).
fn demo_mouse(kind: &str, n: &[f32]) -> Vec<gpui::PlatformInput> {
    use gpui::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput as In};
    let &[x, y, ..] = n else { return Vec::new() };
    let from = point(px(x), px(y));
    let button = if kind == "rtap" {
        MouseButton::Right
    } else {
        MouseButton::Left
    };
    let to = match n {
        [_, _, x, y] => point(px(*x), px(*y)),
        _ => from,
    };
    let moved = |position, pressed_button| {
        In::MouseMove(MouseMoveEvent {
            position,
            pressed_button,
            ..Default::default()
        })
    };
    let mut out = vec![moved(from, None)];
    if kind == "hover" {
        return out;
    }
    let clicks = if n.len() == 3 { n[2] as usize } else { 1 };
    for click_count in 1..=clicks {
        out.push(In::MouseDown(MouseDownEvent {
            button,
            position: from,
            click_count,
            ..Default::default()
        }));
        if kind == "drag" {
            let mid = point((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
            out.push(moved(mid, Some(button)));
            out.push(moved(to, Some(button)));
        }
        out.push(In::MouseUp(MouseUpEvent {
            button,
            position: to,
            click_count,
            ..Default::default()
        }));
    }
    out
}

/// The config as it was last loaded, for new windows.
pub(crate) struct CurrentConfig(pub(crate) Rc<Config>);
impl gpui::Global for CurrentConfig {}

/// The config file, written from the template the first time.
pub fn ensure_config_file() -> std::path::PathBuf {
    let path = coral_config::default_path();
    if !path.exists() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&path, CONFIG_TEMPLATE);
    }
    path
}

fn main() {
    let path = coral_config::default_path();
    let (config, config_error) = match Config::load(&path) {
        Ok(c) => (c, None),
        Err(e) => (Config::default(), Some(e)),
    };
    let restore = session_store::load(&session_store::default_path());
    history::init();

    gpui_platform::application().run(move |cx: &mut App| {
        // Icons used by p10k, starship and friends (powerline, git branch…)
        // so they show without installing a Nerd Font.
        // The bundled copy maps a-z to a glyph: GPUI skips fonts without 'm'.
        let _ = cx.text_system().add_fonts(vec![std::borrow::Cow::Borrowed(
            include_bytes!("../assets/fonts/SymbolsNerdFontMono-Regular.ttf").as_slice(),
        )]);
        act::bind_keys(cx);
        cx.set_menus(act::menus());
        // Deferred: the window the key came from is busy until then.
        cx.on_action(|_: &act::Quit, cx| cx.defer(request_quit));
        cx.on_action(|_: &act::Hide, cx| cx.hide());
        cx.on_action(|_: &act::HideOthers, cx| cx.hide_other_apps());
        cx.on_action(|_: &act::ShowAll, cx| cx.unhide_other_apps());
        cx.on_action(|_: &act::OpenGuide, cx| cx.open_url("https://coralterm.app/docs/"));
        cx.on_action(|_: &act::ReportProblem, cx| {
            cx.open_url(&format!("{}/issues/new", about::REPO));
        });
        // With a window open, the workspace opens settings in a tab; this
        // only runs with no window, so TextEdit it is.
        cx.on_action(move |_: &act::OpenConfig, _cx| {
            let path = ensure_config_file();
            let _ = std::process::Command::new("/usr/bin/open")
                .arg("-e")
                .arg(&path)
                .spawn();
        });
        cx.on_action(|_: &act::NewWindow, cx| {
            let cwd = cx
                .active_window()
                .and_then(|w| w.downcast::<Workspace>())
                .and_then(|w| w.read(cx).ok().and_then(|ws| ws.current_cwd(cx)));
            let config = cx.global::<CurrentConfig>().0.clone();
            open_workspace(config, None, None, cwd, cx);
        });

        // Closing the last window quits; ⌘Q saves every window first.
        let quitting = Rc::new(Cell::new(false));
        let q = quitting.clone();
        cx.on_app_quit(move |cx| {
            q.set(true);
            save_session(cx);
            async {}
        })
        .detach();
        let q = quitting.clone();
        cx.on_window_closed(move |cx, _| {
            if !q.get() && workspaces(cx).is_empty() {
                // Closed on purpose: start fresh next time.
                let _ = session_store::save(&session_store::default_path(), Vec::new());
                cx.quit();
            }
        })
        .detach();

        let config = Rc::new(config);
        cx.set_global(CurrentConfig(config.clone()));
        let theme_missing = themes::sync(cx);
        match restore {
            Some(saved) => {
                for (i, w) in saved.windows.into_iter().enumerate() {
                    let err = if i == 0 { config_error.clone() } else { None };
                    open_workspace(config.clone(), err, Some(w), None, cx);
                }
            }
            None => open_workspace(config, config_error, None, None, cx),
        }
        for w in workspaces(cx) {
            let m = theme_missing.clone();
            let _ = w.update(cx, |ws, _, cx| ws.set_theme_missing(m, cx));
        }

        cx.spawn(async move |cx| {
            // Live reload: the watcher thread sends results; apply them to
            // every window.
            let (tx, mut rx) = unbounded();
            let _watcher = coral_config::watch(path, move |result| {
                let _ = tx.unbounded_send(result);
            });
            while let Some(result) = rx.next().await {
                cx.update(|cx| {
                    if let Ok(c) = &result {
                        cx.set_global(CurrentConfig(Rc::new(c.clone())));
                    }
                    let missing = if result.is_ok() {
                        themes::sync(cx)
                    } else {
                        None
                    };
                    for w in workspaces(cx) {
                        let r = result.clone();
                        let m = missing.clone();
                        let _ = w.update(cx, |ws, win, cx| {
                            ws.apply_config(r, win, cx);
                            ws.set_theme_missing(m, cx);
                        });
                    }
                });
            }
            anyhow::Ok(())
        })
        .detach_and_log_err(cx);

        // CORAL_DEMO_ACTIONS="SplitRight,NewTab" runs actions one by one at
        // startup, for scripted user tests and screenshots.
        if let Ok(list) = std::env::var("CORAL_DEMO_ACTIONS") {
            cx.spawn(async move |cx| {
                // One step per line (or comma-separated); `$ cmd` types a
                // command into the focused pane and presses Enter.
                let sep = if list.contains('\n') { '\n' } else { ',' };
                let steps: Vec<String> = list
                    .split(sep)
                    .map(|n| n.trim().to_owned())
                    .filter(|n| !n.is_empty())
                    .collect();
                let t0 = std::time::Instant::now();
                for name in steps {
                    // `wait:2.5` pauses longer, e.g. for a slow shell start.
                    let pause = name
                        .strip_prefix("wait:")
                        .and_then(|s| s.parse::<f64>().ok())
                        .map_or(Duration::from_millis(900), Duration::from_secs_f64);
                    cx.background_executor().timer(pause).await;
                    if std::env::var_os("CORAL_DEMO_LOG").is_some() {
                        eprintln!("demo {:?} {name}", t0.elapsed());
                    }
                    if name.starts_with("wait:") {
                        continue;
                    }
                    // Real mouse events in the window, a frame apart:
                    // `tap:x,y[,clicks]`, `rtap:x,y`, `drag:x1,y1,x2,y2`.
                    if let Some((kind, at)) = name.split_once(':')
                        && matches!(kind, "tap" | "rtap" | "drag" | "hover")
                    {
                        let n: Vec<f32> = at
                            .split(',')
                            .filter_map(|v| v.trim().parse().ok())
                            .collect();
                        for ev in demo_mouse(kind, &n) {
                            cx.update(|cx| {
                                if let Some(w) = workspaces(cx).into_iter().next() {
                                    let _ = w.update(cx, |_, window, cx| {
                                        window.defer(cx, move |window, cx| {
                                            window.dispatch_event(ev, cx);
                                            window.refresh();
                                        });
                                    });
                                }
                            });
                            let frame = Duration::from_millis(60);
                            cx.background_executor().timer(frame).await;
                        }
                        continue;
                    }
                    cx.update(|cx| {
                        let Some(w) = workspaces(cx).into_iter().next() else {
                            return;
                        };
                        if name.starts_with("type:")
                            || name.starts_with("key:")
                            || name.starts_with("paste:")
                            || name.starts_with("click:")
                            || name.starts_with("menu:")
                        {
                            let _ = w.update(cx, |ws, window, cx| {
                                ws.demo_step(&name, cx);
                                window.refresh();
                            });
                            return;
                        }
                        // A real key press, through the shortcuts.
                        if let Some(keys) = name.strip_prefix("press:") {
                            if let Some(k) = demo_key(keys) {
                                let _ = w.update(cx, |_, window, cx| {
                                    window.defer(cx, move |window, cx| {
                                        window.dispatch_keystroke(k.clone(), cx);
                                        // Buttons act when the key goes up.
                                        let up = gpui::KeyUpEvent { keystroke: k };
                                        window.dispatch_event(gpui::PlatformInput::KeyUp(up), cx);
                                    });
                                });
                            }
                            return;
                        }
                        if name == "refresh" {
                            let _ = w.update(cx, |_, window, _| window.refresh());
                            return;
                        }
                        if let Some(cmd) = name.strip_prefix("$ ") {
                            let _ = w.update(cx, |ws, _, cx| ws.type_into_focused(cmd, cx));
                            return;
                        }
                        match cx.build_action(&format!("coral::{name}"), None) {
                            Ok(action) => {
                                let _ = w
                                    .update(cx, |_, window, cx| window.dispatch_action(action, cx));
                            }
                            Err(e) => eprintln!("coral: acción desconocida {name}: {e}"),
                        }
                    });
                }
            })
            .detach();
        }

        // Save now and then, so a crash loses little.
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(20))
                    .await;
                cx.update(save_session);
            }
        })
        .detach();

        // CORAL_BACKGROUND=1 opens without taking focus from other apps.
        if std::env::var_os("CORAL_BACKGROUND").is_none() {
            cx.activate(true);
        }
    });
}
