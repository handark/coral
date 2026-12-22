//! ⌘, Settings: the options people change most, written to the same
//! config.toml that can be edited by hand. Every change applies at once.

use coral_ai::{KeySource, Provider, Tier};
use coral_config::{Config, CursorShape, toml_string};
use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    KeyDownEvent, ScrollHandle, SharedString, Stateful, Subscription, Window, div, prelude::*, px,
};

use crate::CurrentConfig;
use crate::paint::{rgb, rgba};
use crate::text_field::{FieldEvent, TextField};

fn theme() -> &'static coral_theme::Theme {
    coral_theme::current()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Look,
    Editor,
    Ai,
}

pub enum SettingsEvent {
    Close,
    /// Open the theme picker and come back.
    PickTheme,
    /// Open config.toml in the user's editor.
    OpenFile,
}

/// Fonts offered when they are installed; any other goes in config.toml.
const FONTS: &[&str] = &[
    "Menlo",
    "SF Mono",
    "Monaco",
    "JetBrains Mono",
    "Fira Code",
    "Cascadia Code",
    "Hack",
    "Iosevka",
    "IBM Plex Mono",
    "Source Code Pro",
    "Geist Mono",
    "MesloLGS NF",
    "JetBrainsMono Nerd Font",
];

const PROVIDERS: &[(Provider, &str, &str)] = &[
    (Provider::Anthropic, "anthropic", "Claude"),
    (Provider::OpenAi, "openai", "OpenAI"),
    (Provider::Gemini, "gemini", "Gemini"),
    (Provider::Ollama, "ollama", "Ollama"),
    (Provider::Compatible, "openai-compatible", "Otro"),
];

/// Writes one option to config.toml and returns the config that results.
/// A file with a mistake in it is left alone.
pub fn write(changes: &[(&str, &str, String)]) -> Result<Config, String> {
    let path = crate::ensure_config_file();
    let mut text =
        std::fs::read_to_string(&path).map_err(|e| format!("No puedo leer config.toml: {e}"))?;
    Config::parse(&text).map_err(|e| {
        format!("config.toml tiene un error ({e}). Corrígelo antes de cambiar nada.")
    })?;
    for (section, key, value) in changes {
        text = coral_config::set_key(&text, section, key, value);
    }
    let config = Config::parse(&text).map_err(|_| {
        "No puedo cambiar esta opción tal como está escrita en config.toml: hazlo a mano."
            .to_owned()
    })?;
    std::fs::write(&path, text).map_err(|e| format!("No puedo guardar config.toml: {e}"))?;
    Ok(config)
}

fn toml_list(items: &[String]) -> String {
    let quoted: Vec<String> = items.iter().map(|i| toml_string(i)).collect();
    format!("[{}]", quoted.join(", "))
}

/// A number without a tail of binary noise: 1.3, not 1.2999999.
fn number(v: f64) -> String {
    let v = (v * 100.0).round() / 100.0;
    if v.fract() == 0.0 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

pub struct SettingsView {
    focus: FocusHandle,
    section: Section,
    config: Config,
    scroll: ScrollHandle,
    /// One per box of options, to know which one Tab got to.
    groups: [FocusHandle; 4],
    fonts: Vec<SharedString>,
    error: Option<String>,
    key: Entity<TextField>,
    /// Where the current provider's key is; `None` while looking.
    key_source: Option<KeySource>,
    /// What happened to the last key pasted.
    key_note: Option<Result<(), String>>,
    base_url: Entity<TextField>,
    fast_model: Entity<TextField>,
    smart_model: Entity<TextField>,
    folder: Entity<TextField>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<SettingsEvent> for SettingsView {}

impl Focusable for SettingsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsView {
    pub fn new(section: Section, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let config = (*cx.global::<CurrentConfig>().0).clone();
        let installed = cx.text_system().all_font_names();
        let mut fonts: Vec<SharedString> = FONTS
            .iter()
            .filter(|f| installed.iter().any(|i| i == *f))
            .map(|f| SharedString::from(*f))
            .collect();
        if !fonts.iter().any(|f| f.as_ref() == config.font.family) {
            fonts.insert(0, config.font.family.clone().into());
        }
        let key = cx.new(|cx| TextField::new("Clave", "Pega tu clave", "", window, cx).secret());
        let base_url = cx.new(|cx| {
            TextField::new(
                "Dirección del servidor",
                "https://openrouter.ai/api/v1",
                &config.ai.base_url,
                window,
                cx,
            )
        });
        let fast_model =
            cx.new(|cx| TextField::new("Modelo rápido", "", &config.ai.fast_model, window, cx));
        let smart_model = cx.new(|cx| {
            TextField::new(
                "Modelo para errores",
                "",
                &config.ai.smart_model,
                window,
                cx,
            )
        });
        let folder = cx.new(|cx| {
            TextField::new(
                "Carpeta que no se envía",
                "~/trabajo/cliente",
                "",
                window,
                cx,
            )
        });
        let mut subs = vec![
            cx.subscribe_in(&key, window, |s, _, ev: &FieldEvent, window, cx| match ev {
                FieldEvent::Submit => s.save_key(cx),
                FieldEvent::Cancel => s.focus.focus(window, cx),
                _ => cx.notify(),
            }),
            cx.subscribe_in(
                &folder,
                window,
                |s, _, ev: &FieldEvent, window, cx| match ev {
                    FieldEvent::Submit => s.add_folder(cx),
                    FieldEvent::Cancel => s.focus.focus(window, cx),
                    _ => cx.notify(),
                },
            ),
            cx.observe_global::<CurrentConfig>(|s, cx| {
                s.config = (*cx.global::<CurrentConfig>().0).clone();
                cx.notify();
            }),
        ];
        for (field, name) in [
            (&base_url, "base_url"),
            (&fast_model, "fast_model"),
            (&smart_model, "smart_model"),
        ] {
            subs.push(cx.subscribe_in(
                field,
                window,
                move |s, field, ev: &FieldEvent, window, cx| match ev {
                    FieldEvent::Submit | FieldEvent::Blur => {
                        let text = field.read(cx).text().trim().to_owned();
                        s.set_text(name, &text, cx);
                    }
                    FieldEvent::Cancel => {
                        let old = s.text_of(name).to_owned();
                        field.update(cx, |f, cx| f.set_text(&old, cx));
                        s.focus.focus(window, cx);
                    }
                    FieldEvent::Changed => {}
                },
            ));
        }
        let mut s = Self {
            focus,
            section,
            config,
            scroll: ScrollHandle::new(),
            groups: std::array::from_fn(|_| cx.focus_handle()),
            fonts,
            error: None,
            key,
            key_source: None,
            key_note: None,
            base_url,
            fast_model,
            smart_model,
            folder,
            _subs: subs,
        };
        s.provider_changed(cx);
        s
    }

    fn provider(&self) -> Provider {
        Provider::parse(&self.config.ai.provider).unwrap_or(Provider::Anthropic)
    }

    fn text_of(&self, name: &str) -> &str {
        match name {
            "base_url" => &self.config.ai.base_url,
            "fast_model" => &self.config.ai.fast_model,
            _ => &self.config.ai.smart_model,
        }
    }

    // ---- changes ----------------------------------------------------------

    fn change(&mut self, changes: &[(&str, &str, String)], cx: &mut Context<Self>) {
        match write(changes) {
            Ok(c) => {
                self.config = c;
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    fn set(&mut self, section: &str, key: &str, value: String, cx: &mut Context<Self>) {
        self.change(&[(section, key, value)], cx);
    }

    fn set_text(&mut self, name: &str, text: &str, cx: &mut Context<Self>) {
        if self.text_of(name) == text {
            return;
        }
        let mut changes = vec![("ai", name, toml_string(text))];
        if name == "base_url" {
            // Someone else gets the questions now: show them again.
            changes.push(("ai", "confirm_send", "true".into()));
        }
        self.change(&changes, cx);
    }

    fn set_provider(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.provider() == Provider::parse(name).unwrap_or(Provider::Anthropic) {
            return;
        }
        // The address and the models belong to the provider being left.
        self.change(
            &[
                ("ai", "provider", toml_string(name)),
                ("ai", "base_url", toml_string("")),
                ("ai", "fast_model", toml_string("")),
                ("ai", "smart_model", toml_string("")),
                ("ai", "confirm_send", "true".into()),
            ],
            cx,
        );
        if self.error.is_none() {
            for f in [&self.base_url, &self.fast_model, &self.smart_model] {
                f.update(cx, |f, cx| f.set_text("", cx));
            }
            self.provider_changed(cx);
        }
    }

    fn provider_changed(&mut self, cx: &mut Context<Self>) {
        let p = self.provider();
        for (field, tier) in [
            (&self.fast_model, Tier::Fast),
            (&self.smart_model, Tier::Smart),
        ] {
            let usual = match p.default_model(tier) {
                "" if p == Provider::Ollama => "El primero instalado",
                "" => "Nombre del modelo",
                m => m,
            };
            field.update(cx, |f, cx| {
                f.set_placeholder(usual);
                cx.notify();
            });
        }
        self.key.update(cx, |f, cx| f.set_text("", cx));
        self.key_note = None;
        self.key_source = None;
        self.look_for_key(cx);
    }

    fn look_for_key(&mut self, cx: &mut Context<Self>) {
        let p = self.provider();
        let task = cx.background_spawn(async move { coral_ai::key_source(p) });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.provider() == p {
                    s.key_source = Some(found);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn save_key(&mut self, cx: &mut Context<Self>) {
        let p = self.provider();
        let key = self.key.read(cx).text().to_owned();
        let task = cx.background_spawn(async move { coral_ai::save_key(p, &key) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                if s.provider() != p {
                    return;
                }
                if result.is_ok() {
                    s.key.update(cx, |f, cx| f.set_text("", cx));
                    s.look_for_key(cx);
                }
                s.key_note = Some(result);
                cx.notify();
            });
        })
        .detach();
    }

    fn add_folder(&mut self, cx: &mut Context<Self>) {
        let text = self.folder.read(cx).text().trim().to_owned();
        let text = match text.trim_end_matches('/') {
            "" => return,
            t => t.to_owned(),
        };
        if !text.starts_with('/') && !text.starts_with("~/") {
            self.error = Some("Escribe la carpeta entera, desde / o desde ~/".into());
            cx.notify();
            return;
        }
        let mut all = self.config.ai.excluded_dirs.clone();
        if !all.contains(&text) {
            all.push(text);
        }
        self.set("ai", "excluded_dirs", toml_list(&all), cx);
        if self.error.is_none() {
            self.folder.update(cx, |f, cx| f.set_text("", cx));
        }
    }

    // ---- keyboard -----------------------------------------------------------

    fn go(&mut self, section: Section, cx: &mut Context<Self>) {
        self.section = section;
        self.error = None;
        self.scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev.keystroke.key.as_str() {
            "escape" => cx.emit(SettingsEvent::Close),
            "tab" => {
                let forward = !ev.keystroke.modifiers.shift;
                crate::a11y::step_focus(&self.focus, forward, window, cx);
                // The title is the first thing in the list.
                let at = |g: &FocusHandle| g.contains_focused(window, cx);
                if let Some(i) = self.groups.iter().position(at) {
                    self.scroll.scroll_to_item(i + 1);
                }
                cx.notify();
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    // ---- pieces -------------------------------------------------------------

    fn toggle(
        &self,
        label: &'static str,
        help: &'static str,
        on: bool,
        section: &'static str,
        key: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        let ui = theme().ui;
        let switch = control(key, label)
            .role(gpui::Role::Switch)
            .aria_toggled(if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .w(px(38.0))
            .h(px(22.0))
            .p(px(3.0))
            .rounded(px(theme().radii.toggle))
            .bg(rgb(if on { ui.success } else { ui.track_strong }))
            .flex()
            .when(on, |d| d.justify_end())
            .child(
                div()
                    .size(px(16.0))
                    .rounded(px(8.0))
                    .bg(rgb(coral_theme::Rgb::hex(0xffffff))),
            )
            .on_click(cx.listener(move |s, _, _, cx| {
                s.set(section, key, (!on).to_string(), cx);
            }));
        row(label, help, switch)
    }

    /// «− 13 +».
    #[allow(clippy::too_many_arguments)]
    fn stepper(
        &self,
        label: &'static str,
        help: &'static str,
        shown: String,
        (less, more): (Option<f64>, Option<f64>),
        section: &'static str,
        key: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        let ui = theme().ui;
        let button = |id: &'static str, mark: &'static str, to: Option<f64>| {
            let name = if id == "less" { "Bajar" } else { "Subir" };
            control(
                SharedString::from(format!("{key}-{id}")),
                format!("{name}: {label}, ahora {shown}"),
            )
            .size(px(24.0))
            .rounded(px(theme().radii.icon))
            .bg(rgb(ui.bg_raised))
            .flex()
            .items_center()
            .justify_center()
            .text_color(rgb(ui.text_primary))
            .when(to.is_none(), |d| d.opacity(0.35))
            .child(mark)
            .on_click(cx.listener(move |s, _, _, cx| {
                if let Some(v) = to {
                    s.set(section, key, number(v), cx);
                }
            }))
        };
        let control = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(button("less", "−", less))
            .child(
                div()
                    .min_w(px(56.0))
                    .flex()
                    .justify_center()
                    .text_color(rgb(ui.text_primary))
                    .child(shown.clone()),
            )
            .child(button("more", "+", more));
        row(label, help, control)
    }

    fn choice(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        on: bool,
        pick: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let ui = theme().ui;
        let label: SharedString = label.into();
        control(id, label.clone())
            .role(gpui::Role::RadioButton)
            .aria_toggled(if on {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .px(px(10.0))
            .py(px(4.0))
            .rounded(px(theme().radii.icon))
            .map(|d| {
                if on {
                    d.bg(rgb(ui.accent_bg))
                        .text_color(rgb(ui.accent_fg))
                        .font_weight(FontWeight::SEMIBOLD)
                } else {
                    d.text_color(rgb(ui.text_body))
                        .hover(|s| s.bg(rgb(ui.bg_raised)))
                }
            })
            .child(label)
            .on_click(cx.listener(move |s, _, _, cx| pick(s, cx)))
    }

    fn look(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let c = &self.config;
        let ui = theme().ui;
        let theme_name = if c.theme.follows_system() {
            format!("{} de día, {} de noche", c.theme.light, c.theme.dark)
        } else {
            theme().name.to_owned()
        };
        let opacity = f64::from(c.window.opacity);
        let (size, line) = (f64::from(c.font.size), f64::from(c.font.line_height));
        let pad = f64::from(c.window.padding);
        let mut fonts = seg().flex_wrap();
        for (i, f) in self.fonts.iter().enumerate() {
            let name = f.to_string();
            fonts = fonts.child(
                self.choice(
                    format!("font-{i}"),
                    f.clone(),
                    name == c.font.family,
                    move |s, cx| s.set("font", "family", toml_string(&name), cx),
                    cx,
                )
                .font_family(f.clone()),
            );
        }
        let mut cursors = seg();
        for (shape, value, label) in [
            (CursorShape::Block, "block", "Bloque"),
            (CursorShape::Bar, "bar", "Barra"),
            (CursorShape::Underline, "underline", "Subrayado"),
        ] {
            cursors = cursors.child(self.choice(
                value,
                label,
                c.cursor.shape == shape,
                move |s, cx| s.set("cursor", "shape", toml_string(value), cx),
                cx,
            ));
        }
        vec![
            group([
                row(
                    "Tema",
                    "",
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().text_color(rgb(ui.text_body)).child(theme_name))
                        .child(button("pick-theme", "Cambiar…").on_click(cx.listener(
                            |_, _, _, cx| {
                                cx.emit(SettingsEvent::PickTheme);
                            },
                        ))),
                ),
                self.stepper(
                    "Opacidad de la ventana",
                    "Por debajo de 100 % se ve lo que hay detrás",
                    format!("{:.0} %", opacity * 100.0),
                    steps(opacity, 0.05, 0.3, 1.0),
                    "window",
                    "opacity",
                    cx,
                ),
                self.toggle(
                    "Desenfocar el fondo",
                    "Solo se nota con la ventana transparente",
                    c.window.blur,
                    "window",
                    "blur",
                    cx,
                ),
                self.toggle(
                    "Barra de pestañas",
                    "También con ⌘\\",
                    c.window.sidebar,
                    "window",
                    "sidebar",
                    cx,
                ),
                self.toggle(
                    "Carpetas recientes",
                    "En cada pestaña nueva, hasta el primer comando",
                    c.window.recent_folders,
                    "window",
                    "recent_folders",
                    cx,
                ),
            ]),
            group([
                stacked("Fuente", "", fonts),
                self.stepper(
                    "Tamaño del texto",
                    "",
                    format!("{} pt", short(size)),
                    steps(size, 1.0, 6.0, 72.0),
                    "font",
                    "size",
                    cx,
                ),
                self.stepper(
                    "Altura de línea",
                    "",
                    short(line),
                    steps(line, 0.1, 0.8, 3.0),
                    "font",
                    "line_height",
                    cx,
                ),
                self.stepper(
                    "Margen",
                    "Espacio alrededor del texto",
                    format!("{} pt", short(pad)),
                    steps(pad, 2.0, 0.0, 80.0),
                    "window",
                    "padding",
                    cx,
                ),
            ]),
            group([
                row("Cursor", "", cursors),
                self.toggle("Parpadeo", "", c.cursor.blink, "cursor", "blink", cx),
            ]),
        ]
    }

    fn editor(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = &self.config.terminal;
        let mut lines = seg();
        for n in [1_000usize, 10_000, 50_000, 100_000] {
            lines = lines.child(self.choice(
                format!("lines-{n}"),
                crate::terminal_view::group_thousands(n),
                t.scrollback == n,
                move |s, cx| s.set("terminal", "scrollback", n.to_string(), cx),
                cx,
            ));
        }
        vec![
            group([
                self.toggle(
                    "Integración con la shell",
                    "Separa los comandos y sabe cuáles fallan. No toca tus archivos",
                    t.shell_integration,
                    "terminal",
                    "shell_integration",
                    cx,
                ),
                self.toggle(
                    "Editor de Coral",
                    "Colores, sugerencias y menú con ⇥ al escribir",
                    t.editor,
                    "terminal",
                    "editor",
                    cx,
                ),
                self.toggle(
                    "También por ssh",
                    "Sin instalar nada en el servidor",
                    t.ssh_integration,
                    "terminal",
                    "ssh_integration",
                    cx,
                ),
            ]),
            group([
                self.toggle(
                    "Copiar al seleccionar",
                    "",
                    t.copy_on_select,
                    "terminal",
                    "copy_on_select",
                    cx,
                ),
                self.toggle(
                    "Option como Meta",
                    "Déjalo apagado si escribes @ # [ ] con Option",
                    t.option_as_meta,
                    "terminal",
                    "option_as_meta",
                    cx,
                ),
                row("Líneas que se guardan", "Para pestañas nuevas", lines),
            ]),
        ]
    }

    fn ai(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let a = &self.config.ai;
        let ui = theme().ui;
        let p = self.provider();
        let mut providers = seg();
        for (each, name, label) in PROVIDERS {
            providers = providers.child(self.choice(
                *name,
                *label,
                *each == p,
                move |s, cx| s.set_provider(name, cx),
                cx,
            ));
        }
        let mut connection = vec![stacked("Quién responde", provider_help(p), providers)];
        if p == Provider::Compatible || !a.base_url.is_empty() {
            connection.push(stacked(
                "Dirección del servidor",
                "",
                field_box(&self.base_url),
            ));
        }
        if p.keychain_account().is_some() {
            connection.push(self.key_row(p, cx));
        }
        connection.push(stacked(
            "Modelo para preguntas",
            "Vacío usa el que aparece en gris",
            field_box(&self.fast_model),
        ));
        connection.push(stacked(
            "Modelo para explicar errores",
            "",
            field_box(&self.smart_model),
        ));
        let limit = a.monthly_limit_usd;
        let mut folders = div().w_full().flex().flex_col().gap(px(6.0));
        for (i, f) in a.excluded_dirs.iter().enumerate() {
            let gone = f.clone();
            folders = folders.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_color(rgb(ui.text_primary))
                    .child(f.clone())
                    .child(
                        control(
                            SharedString::from(format!("folder-{i}")),
                            format!("Quitar {f}"),
                        )
                        .px(px(6.0))
                        .rounded(px(theme().radii.icon))
                        .text_color(rgb(ui.text_muted))
                        .hover(|s| s.bg(rgb(ui.bg_raised)))
                        .child("✕")
                        .on_click(cx.listener(move |s, _, _, cx| {
                            let left: Vec<String> = s
                                .config
                                .ai
                                .excluded_dirs
                                .iter()
                                .filter(|d| **d != gone)
                                .cloned()
                                .collect();
                            s.set("ai", "excluded_dirs", toml_list(&left), cx);
                        })),
                    ),
            );
        }
        let folders = folders.child(
            div()
                .flex()
                .gap(px(8.0))
                .child(field_box(&self.folder))
                .child(
                    button("add-folder", "Añadir")
                        .on_click(cx.listener(|s, _, _, cx| s.add_folder(cx))),
                ),
        );
        vec![
            group([self.toggle(
                "Usar la IA",
                "Preguntar con # y explicar errores",
                a.enabled,
                "ai",
                "enabled",
                cx,
            )]),
            group(connection),
            group([
                self.toggle(
                    "Enseñarme lo que se envía",
                    "Antes de cada pregunta. Lo que va a este Mac no se pregunta",
                    a.confirm_send,
                    "ai",
                    "confirm_send",
                    cx,
                ),
                stacked("Carpetas que nunca se envían", "", folders),
                self.stepper(
                    "Límite al mes",
                    "Al llegar, la IA se detiene hasta el mes siguiente",
                    format!("{} $", short(limit)),
                    steps(limit, 1.0, 0.0, 500.0),
                    "ai",
                    "monthly_limit_usd",
                    cx,
                ),
                row(
                    "Gastado este mes",
                    "Calculado por Coral",
                    div()
                        .text_color(rgb(ui.text_primary))
                        .child(coral_ai::usd(coral_ai::usage::this_month())),
                ),
            ]),
            group([self.toggle(
                "Cómo arrancar un proyecto",
                "Una tarjeta al entrar en una carpeta nueva. No usa la IA",
                a.project_card,
                "ai",
                "project_card",
                cx,
            )]),
        ]
    }

    fn key_row(&self, p: Provider, cx: &mut Context<Self>) -> Div {
        let ui = theme().ui;
        let (text, color): (String, _) = match (&self.key_note, self.key_source) {
            (Some(Err(e)), _) => (e.clone(), ui.danger),
            (_, None) => ("Buscando la clave…".into(), ui.text_muted),
            (_, Some(KeySource::Variable(v))) => (
                format!("Conectado con la variable {v}, que manda sobre el llavero"),
                ui.success_bright,
            ),
            (Some(Ok(())), _) => ("Clave guardada en el llavero".into(), ui.success_bright),
            (_, Some(KeySource::Keychain)) => (
                "Conectado: la clave está en el llavero de macOS".into(),
                ui.success_bright,
            ),
            (_, Some(KeySource::Missing)) if p.needs_key() => ("Falta la clave".into(), ui.warning),
            (_, Some(KeySource::Missing)) => (
                "Sin clave. Algunos servidores no la piden".into(),
                ui.text_muted,
            ),
        };
        let mut line = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(field_box(&self.key))
            .child(
                button("save-key", "Guardar").on_click(cx.listener(|s, _, _, cx| {
                    s.save_key(cx);
                })),
            );
        if p.needs_key() {
            line = line.child(
                control("make-key", "Crear una clave en la web")
                    .role(gpui::Role::Link)
                    .flex_none()
                    .rounded(px(theme().radii.icon))
                    .text_color(rgb(ui.accent_fg))
                    .hover(|s| s.underline())
                    .child("Crear una clave ↗")
                    .on_click(move |_, _, cx| cx.open_url(&format!("https://{}", p.key_url()))),
            );
        }
        stacked(
            "Clave",
            "Se guarda en el llavero de macOS, no en config.toml",
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(line)
                .child(
                    crate::a11y::announce(div().id("key-status"), text.clone(), false)
                        .text_size(px(12.0))
                        .text_color(rgb(color))
                        .child(text),
                ),
        )
    }
}

fn provider_help(p: Provider) -> &'static str {
    match p {
        Provider::Ollama => "Modelos en este Mac: gratis y sin enviar nada fuera",
        Provider::Compatible => "OpenRouter, Groq, LM Studio y otros que hablan como OpenAI",
        _ => "",
    }
}

/// The values one step down and up, `None` at the ends.
fn steps(v: f64, by: f64, min: f64, max: f64) -> (Option<f64>, Option<f64>) {
    let tiny = by / 100.0;
    (
        (v > min + tiny).then(|| (v - by).max(min)),
        (v < max - tiny).then(|| (v + by).min(max)),
    )
}

/// 13, 1,3.
fn short(v: f64) -> String {
    format!("{}", (v * 100.0).round() / 100.0).replace('.', ",")
}

/// Anything the keyboard can reach: a ring when it does.
fn control(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    let ui = theme().ui;
    div()
        .id(gpui::ElementId::from(id.into()))
        .role(gpui::Role::Button)
        .aria_label(label)
        .tab_index(0)
        .flex_none()
        .cursor_pointer()
        .border_1()
        .border_color(rgba(ui.focus, 0.0))
        .focus_visible(|s| s.border_color(rgb(ui.focus)))
}

fn button(id: &'static str, label: &'static str) -> Stateful<Div> {
    let ui = theme().ui;
    control(id, label)
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(theme().radii.control))
        .bg(rgb(ui.bg_raised))
        .text_color(rgb(ui.text_primary))
        .hover(|s| s.opacity(0.85))
        .child(label)
}

fn seg() -> Div {
    div().flex().gap(px(2.0))
}

fn field_box(field: &Entity<TextField>) -> Div {
    let ui = theme().ui;
    div()
        .flex_1()
        .min_w_0()
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(theme().radii.control))
        .bg(rgb(ui.bg_base))
        .border_1()
        .border_color(rgb(ui.track))
        .child(field.clone())
}

fn names(label: &'static str, help: &'static str) -> Div {
    let ui = theme().ui;
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(ui.text_primary))
                .child(label),
        )
        .when(!help.is_empty(), |d| {
            d.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(ui.text_muted))
                    .child(help),
            )
        })
}

fn row(label: &'static str, help: &'static str, control: impl IntoElement) -> Div {
    div()
        .min_h(px(46.0))
        .px(px(14.0))
        .py(px(6.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .child(names(label, help))
        .child(div().flex_none().child(control))
}

/// Like `row`, for a control that needs the whole width.
fn stacked(label: &'static str, help: &'static str, control: impl IntoElement) -> Div {
    div()
        .px(px(14.0))
        .py(px(10.0))
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(names(label, help))
        .child(div().w_full().flex().child(control))
}

fn group(rows: impl IntoIterator<Item = Div>) -> AnyElement {
    let ui = theme().ui;
    let mut g = div()
        .flex()
        .flex_col()
        .flex_none()
        .rounded(px(theme().radii.card))
        .bg(rgb(ui.bg_surface))
        .border_1()
        .border_color(rgb(ui.border_subtle));
    for (i, r) in rows.into_iter().enumerate() {
        g = g.child(r.when(i > 0, |d| {
            d.border_t_1().border_color(rgb(ui.border_subtle))
        }));
    }
    g.into_any_element()
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = theme().ui;
        let r = theme().radii;
        let (title, body) = match self.section {
            Section::Look => ("Apariencia", self.look(cx)),
            Section::Editor => ("Editor y terminal", self.editor(cx)),
            Section::Ai => ("IA", self.ai(cx)),
        };
        let room = window.viewport_size();
        let mut nav = div()
            .flex_none()
            .w(px(170.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .p(px(12.0))
            .border_r_1()
            .border_color(rgb(ui.border_subtle));
        for (section, id, label) in [
            (Section::Look, "nav-look", "Apariencia"),
            (Section::Editor, "nav-editor", "Editor y terminal"),
            (Section::Ai, "nav-ai", "IA"),
        ] {
            let on = section == self.section;
            nav = nav.child(
                control(id, label)
                    .role(gpui::Role::Tab)
                    .aria_selected(on)
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(r.control))
                    .map(|d| {
                        if on {
                            d.bg(rgb(ui.accent_bg))
                                .text_color(rgb(ui.accent_fg))
                                .font_weight(FontWeight::SEMIBOLD)
                        } else {
                            d.hover(|s| s.bg(rgb(ui.bg_raised)))
                        }
                    })
                    .child(label)
                    .on_click(cx.listener(move |s, _, _, cx| s.go(section, cx))),
            );
        }
        div()
            .id("settings-scrim")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(ui.bg_base, 0.55))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close)))
            .child(
                div()
                    .id("settings")
                    .role(gpui::Role::Dialog)
                    .aria_label("Ajustes")
                    .track_focus(&self.focus)
                    .tab_group()
                    .on_key_down(cx.listener(Self::on_key))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .w(px(780.0).min(room.width - px(32.0)))
                    .h(px(600.0).min(room.height - px(32.0)))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .bg(rgb(ui.bg_base))
                    .border_1()
                    .border_color(rgb(ui.track))
                    .rounded(px(r.card))
                    .shadow_lg()
                    .font_family(".SystemUIFont")
                    .text_size(px(13.0))
                    .text_color(rgb(ui.text_body))
                    .child(
                        div().flex_1().min_h_0().flex().child(nav).child(
                            div()
                                .id("settings-body")
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .overflow_y_scroll()
                                .track_scroll(&self.scroll)
                                .p(px(18.0))
                                .flex()
                                .flex_col()
                                .gap(px(14.0))
                                .child(
                                    div()
                                        .id("settings-title")
                                        .role(gpui::Role::Heading)
                                        .aria_label(title)
                                        .flex_none()
                                        .text_size(px(18.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(ui.text_primary))
                                        .child(title),
                                )
                                .children(body.into_iter().zip(&self.groups).map(
                                    |(rows, focus)| {
                                        div().flex_none().track_focus(focus).child(rows)
                                    },
                                )),
                        ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .px(px(16.0))
                            .py(px(9.0))
                            .border_t_1()
                            .border_color(rgb(ui.border_subtle))
                            .text_size(px(12.0))
                            .child(match &self.error {
                                Some(e) => crate::a11y::announce(
                                    div().id("settings-error"),
                                    e.clone(),
                                    true,
                                )
                                .min_w_0()
                                .text_color(rgb(ui.danger))
                                .child(e.clone()),
                                None => div()
                                    .id("settings-note")
                                    .min_w_0()
                                    .text_color(rgb(ui.text_muted))
                                    .child("Los cambios se aplican al momento"),
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .gap(px(8.0))
                                    .child(button("open-file", "Abrir config.toml").on_click(
                                        cx.listener(|_, _, _, cx| {
                                            cx.emit(SettingsEvent::OpenFile);
                                        }),
                                    ))
                                    .child(button("settings-close", "Cerrar").on_click(
                                        cx.listener(|_, _, _, cx| cx.emit(SettingsEvent::Close)),
                                    )),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_valid_toml_and_read_well() {
        assert_eq!(number(f64::from(1.3f32) + 0.1), "1.4");
        assert_eq!(number(14.0), "14.0");
        assert_eq!(short(f64::from(1.3f32)), "1,3");
        assert_eq!(short(13.0), "13");
    }

    #[test]
    fn steps_stop_at_the_ends() {
        assert_eq!(steps(1.0, 0.05, 0.3, 1.0).1, None);
        assert_eq!(
            steps(f64::from(0.94f32), 0.05, 0.3, 1.0).1.map(number),
            Some("0.99".into())
        );
        assert_eq!(steps(6.0, 1.0, 6.0, 72.0).0, None);
    }

    #[test]
    fn folders_survive_the_trip_to_toml() {
        let dirs = vec!["~/a \"b\"".to_owned(), "/x".to_owned()];
        let text = coral_config::set_key("", "ai", "excluded_dirs", &toml_list(&dirs));
        assert_eq!(Config::parse(&text).unwrap().ai.excluded_dirs, dirs);
    }
}
