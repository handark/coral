//! Coral's settings file: `~/.config/coral/config.toml`.
//!
//! Every key is optional; a missing file means defaults. A file that fails
//! to parse keeps the previous good config and reports the error, so a typo
//! while editing never breaks the running terminal.

use coral_i18n::t;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use notify::{RecursiveMode, Watcher};
use serde::Deserialize;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub general: GeneralConfig,
    pub font: FontConfig,
    pub window: WindowConfig,
    pub cursor: CursorConfig,
    pub terminal: TerminalConfig,
    pub theme: ThemeConfig,
    pub ai: AiConfig,
}

/// The language of Coral's own texts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    /// The Mac's.
    #[default]
    Auto,
    Es,
    En,
}

impl Language {
    /// The language a config file asks for, even when a mistake elsewhere in
    /// it keeps the rest from being used.
    pub fn in_file(path: &Path) -> Self {
        std::fs::read_to_string(path).map_or(Self::Auto, |text| Self::in_text(&text))
    }

    fn in_text(text: &str) -> Self {
        let mut section = "";
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                section = line.split('#').next().unwrap_or_default().trim();
            } else if section == "[general]"
                && let Some((key, value)) = line.split_once('=')
                && key.trim() == "language"
            {
                let value = value.split('#').next().unwrap_or_default().trim();
                return match value.trim_matches(['"', '\'']) {
                    "es" => Self::Es,
                    "en" => Self::En,
                    _ => Self::Auto,
                };
            }
        }
        Self::Auto
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GeneralConfig {
    pub language: Language,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FontConfig {
    /// Monospace family; any font installed on the Mac.
    pub family: String,
    /// Points.
    pub size: f32,
    /// Multiple of the font size.
    pub line_height: f32,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WindowConfig {
    /// 0.3 to 1.0. Below 1.0 the desktop shows through.
    pub opacity: f32,
    /// Blur what shows through when `opacity < 1`.
    pub blur: bool,
    /// Space around the grid, in points.
    pub padding: f32,
    /// Show the vertical tab sidebar.
    pub sidebar: bool,
    /// Offer the folders used last in a new tab.
    pub recent_folders: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorShape {
    Block,
    Bar,
    Underline,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CursorConfig {
    pub shape: CursorShape,
    pub blink: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerminalConfig {
    /// Lines kept above the screen.
    pub scrollback: usize,
    /// Program to run; empty means `$SHELL`, then `/bin/zsh`.
    pub shell: String,
    /// Keep the view where it is when new output arrives while scrolled up.
    pub scroll_on_output: bool,
    /// Copy to the clipboard as soon as text is selected.
    pub copy_on_select: bool,
    /// Send Option+key as Meta (ESC + key) instead of the character macOS
    /// types. Off by default: Spanish and other layouts need Option for
    /// `@ # | [ ] { } \ ~`.
    pub option_as_meta: bool,
    /// Load Coral's zsh integration (command blocks, exit codes, folder).
    /// Your dotfiles are never edited.
    pub shell_integration: bool,
    /// Coral's own command editor at the prompt (highlighting, Tab menu,
    /// suggestions, Ctrl+R). Needs `shell_integration`.
    pub editor: bool,
    /// `ssh host` brings the integration to the remote shell (zsh or
    /// bash) for that session, so blocks and the editor work there too.
    /// Nothing is installed on the server.
    pub ssh_integration: bool,
}

/// Claude in the terminal. Nothing is sent until you save an API key.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AiConfig {
    /// Off turns every AI feature off; the local ones (project card,
    /// next command from history) stay.
    pub enabled: bool,
    /// Who answers: anthropic, openai, gemini, openai-compatible or ollama.
    pub provider: String,
    /// Server address; empty uses the provider's. Required for
    /// openai-compatible (`https://openrouter.ai/api/v1`).
    pub base_url: String,
    /// Quick answers: `# pregunta` and unknown projects. Empty: the
    /// provider's usual one.
    pub fast_model: String,
    /// Error explanations.
    pub smart_model: String,
    /// No more requests this month once spent, in dollars.
    pub monthly_limit_usd: f64,
    /// Folders never sent to the AI (`~/work/cliente`).
    pub excluded_dirs: Vec<String>,
    /// Show how to start a project when entering a new one.
    pub project_card: bool,
    /// Show what will be sent, and to whom, before each request.
    pub confirm_send: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ThemeConfig {
    /// The theme to use, by name (built-in, `~/.config/coral/themes`,
    /// Ghostty or Warp).
    pub name: String,
    /// With `dark`, follow macOS: this theme in light mode.
    pub light: String,
    /// With `light`, follow macOS: this theme in dark mode.
    pub dark: String,
}

impl ThemeConfig {
    /// Whether the theme follows the macOS appearance.
    pub fn follows_system(&self) -> bool {
        !self.light.trim().is_empty() && !self.dark.trim().is_empty()
    }

    /// The theme name for the current macOS appearance.
    pub fn wanted(&self, system_dark: bool) -> &str {
        match (self.follows_system(), system_dark) {
            (true, true) => &self.dark,
            (true, false) => &self.light,
            _ => &self.name,
        }
    }

    /// The key a theme picker should write, given the macOS appearance.
    pub fn key_to_save(&self, system_dark: bool) -> &'static str {
        match (self.follows_system(), system_dark) {
            (true, true) => "dark",
            (true, false) => "light",
            _ => "name",
        }
    }
}

/// `value` as a TOML string.
pub fn toml_string(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `text` (a config file) with `[theme] key = "value"` set, keeping every
/// other line and comment as it was.
pub fn set_theme_key(text: &str, key: &str, value: &str) -> String {
    set_key(text, "theme", key, &toml_string(value))
}

/// Where the comment after a value starts, skipping `#` inside strings.
fn comment_at(line: &str) -> Option<usize> {
    let mut quote = None;
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (Some('"'), '\\') if !escaped => {
                escaped = true;
                continue;
            }
            (Some(q), c) if c == q && !escaped => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, '#') => return Some(i),
            _ => {}
        }
        escaped = false;
    }
    None
}

/// `text` (a config file) with `key = value` (already TOML) set in
/// `[section]`, keeping every other line and comment as it was.
pub fn set_key(text: &str, section: &str, key: &str, value: &str) -> String {
    let quoted = format!("{key} = {value}");
    let title = format!("[{section}]");
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let header = |l: &str| l.trim_start().starts_with('[');
    let bare = |l: &str| comment_at(l).map_or(l, |i| &l[..i]).trim().to_owned();
    let start = lines.iter().position(|l| bare(l) == title);
    match start {
        Some(s) => {
            let end = (s + 1..lines.len())
                .find(|&i| header(&lines[i]))
                .unwrap_or(lines.len());
            let existing = (s + 1..end).find(|&i| {
                let t = lines[i].trim_start();
                t.strip_prefix(key)
                    .is_some_and(|rest| rest.trim_start().starts_with('='))
            });
            match existing {
                Some(i) => {
                    // Keep a trailing comment after the value.
                    let comment = comment_at(&lines[i])
                        .map(|at| format!("   {}", &lines[i][at..]))
                        .unwrap_or_default();
                    lines[i] = format!("{quoted}{comment}");
                }
                None => {
                    // After the last key of the section, before blank lines.
                    let mut at = end;
                    while at > s + 1 && lines[at - 1].trim().is_empty() {
                        at -= 1;
                    }
                    lines.insert(at, quoted);
                }
            }
        }
        None => {
            if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                lines.push(String::new());
            }
            lines.push(title);
            lines.push(quoted);
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            family: "Menlo".into(),
            size: 13.0,
            line_height: 1.3,
        }
    }
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            opacity: 0.94,
            blur: true,
            padding: 12.0,
            sidebar: true,
            recent_folders: true,
        }
    }
}

impl Default for CursorConfig {
    fn default() -> Self {
        Self {
            shape: CursorShape::Block,
            blink: false,
        }
    }
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            scrollback: 10_000,
            shell: String::new(),
            scroll_on_output: false,
            copy_on_select: false,
            option_as_meta: false,
            shell_integration: true,
            editor: true,
            ssh_integration: true,
        }
    }
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            provider: "anthropic".into(),
            base_url: String::new(),
            fast_model: String::new(),
            smart_model: String::new(),
            monthly_limit_usd: 5.0,
            excluded_dirs: Vec::new(),
            project_card: true,
            confirm_send: true,
        }
    }
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            name: "Coral Dark".into(),
            light: String::new(),
            dark: String::new(),
        }
    }
}

/// A TOML error in one line people understand: where it is, what it says and why.
fn describe(text: &str, e: &toml::de::Error) -> String {
    let raw = e.message();
    let quoted = |after: &str| {
        let rest = &raw[raw.find(after)? + after.len()..];
        rest.split('`').next().map(str::to_owned)
    };
    let why = if let Some(key) = quoted("unknown field `") {
        t!("config.no_option", key = key)
    } else if let Some(value) = quoted("unknown variant `") {
        t!("config.bad_value", value = value)
    } else if raw.contains("invalid type") || raw.contains("invalid value") {
        t!("config.bad_type").to_owned()
    } else if raw.contains("duplicate key") {
        t!("config.repeated").to_owned()
    } else {
        t!("config.unreadable").to_owned()
    };
    let Some(span) = e.span() else { return why };
    let start = span.start.min(text.len());
    let number = text.as_bytes()[..start]
        .iter()
        .filter(|b| **b == b'\n')
        .count();
    match text.lines().nth(number).map(str::trim) {
        Some(line) if !line.is_empty() => {
            t!("config.line_text", n = number + 1, line = line, why = why)
        }
        _ => t!("config.line", n = number + 1, why = why),
    }
}

/// A config file that could not be used, with a message for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
    pub path: PathBuf,
    pub message: String,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.message)
    }
}

impl Config {
    /// Parses TOML and clamps values to safe ranges.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut c: Config = toml::from_str(text).map_err(|e| describe(text, &e))?;
        c.font.size = c.font.size.clamp(6.0, 72.0);
        c.font.line_height = c.font.line_height.clamp(0.8, 3.0);
        c.window.opacity = c.window.opacity.clamp(0.3, 1.0);
        c.window.padding = c.window.padding.clamp(0.0, 80.0);
        c.terminal.scrollback = c.terminal.scrollback.min(1_000_000);
        if c.font.family.trim().is_empty() {
            c.font.family = FontConfig::default().family;
        }
        const PROVIDERS: &[&str] = &[
            "",
            "anthropic",
            "claude",
            "openai",
            "gemini",
            "google",
            "openai-compatible",
            "compatible",
            "openai_compatible",
            "ollama",
        ];
        if !PROVIDERS.contains(&c.ai.provider.trim().to_ascii_lowercase().as_str()) {
            return Err(t!("config.provider", value = c.ai.provider));
        }
        Ok(c)
    }

    /// Reads `path`. A missing file is not an error: it means defaults.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map_err(|message| ConfigError {
                path: path.to_owned(),
                message,
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(ConfigError {
                path: path.to_owned(),
                message: t!("config.read", error = e),
            }),
        }
    }

    /// The program to start in new terminals.
    pub fn shell(&self) -> String {
        if !self.terminal.shell.trim().is_empty() {
            return self.terminal.shell.clone();
        }
        std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/bin/zsh".into())
    }
}

/// `$XDG_CONFIG_HOME/coral/config.toml`, else `~/.config/coral/config.toml`.
pub fn default_path() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| dirs::home_dir().map(|h| h.join(".config")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("coral")
        .join("config.toml")
}

/// Watches the config file and calls `on_change` with each new result.
///
/// Editors save in different ways (write in place, write-and-rename), so we
/// watch the directory and debounce bursts of events. Drop the returned
/// watcher to stop.
pub fn watch(
    path: PathBuf,
    on_change: impl Fn(Result<Config, ConfigError>) + Send + 'static,
) -> notify::Result<impl Watcher> {
    let dir = path.parent().map(Path::to_owned).unwrap_or_default();
    std::fs::create_dir_all(&dir).ok();
    let (tx, rx) = mpsc::channel::<()>();
    let file_name = path.file_name().map(|n| n.to_owned());
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(ev) = res
            && ev
                .paths
                .iter()
                .any(|p| p.file_name() == file_name.as_deref())
        {
            let _ = tx.send(());
        }
    })?;
    watcher.watch(&dir, RecursiveMode::NonRecursive)?;
    std::thread::Builder::new()
        .name("config-watch".into())
        .spawn(move || {
            while rx.recv().is_ok() {
                // Debounce: wait for the burst to settle.
                while rx.recv_timeout(Duration::from_millis(120)).is_ok() {}
                on_change(Config::load(&path));
            }
        })
        .map_err(|e| notify::Error::generic(&e.to_string()))?;
    Ok(watcher)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_file_keeps_its_language() {
        let of = Language::in_text;
        assert_eq!(
            of("[general]\nlanguage = \"en\"  # x\n[font]\nsize = \"big\""),
            Language::En
        );
        assert_eq!(of("[font\n[general]\nlanguage='es'"), Language::Es);
        assert_eq!(of("[font]\nlanguage = \"en\""), Language::Auto);
        assert_eq!(of("[general]\n# language = \"en\""), Language::Auto);
        assert_eq!(
            Config::parse("[general]\nlanguage = \"en\"")
                .unwrap()
                .general
                .language,
            Language::En
        );
        assert!(Config::parse("[general]\nlanguage = \"fr\"").is_err());
    }

    #[test]
    fn ai_provider_is_checked() {
        let c = Config::parse("[ai]\nprovider = \"ollama\"\n").unwrap();
        assert_eq!(c.ai.provider, "ollama");
        assert!(c.ai.fast_model.is_empty());
        let e = Config::parse("[ai]\nprovider = \"mistral\"\n").unwrap_err();
        assert!(e.contains("openai-compatible"));
    }

    #[test]
    fn empty_file_is_defaults() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn partial_file_keeps_other_defaults() {
        let c = Config::parse("[font]\nsize = 15\n[cursor]\nshape = \"bar\"").unwrap();
        assert_eq!(c.font.size, 15.0);
        assert_eq!(c.font.family, "Menlo");
        assert_eq!(c.cursor.shape, CursorShape::Bar);
        assert_eq!(c.window, WindowConfig::default());
    }

    #[test]
    fn values_are_clamped() {
        let c = Config::parse("[window]\nopacity = 0.0\n[font]\nsize = 500").unwrap();
        assert_eq!(c.window.opacity, 0.3);
        assert_eq!(c.font.size, 72.0);
    }

    #[test]
    fn unknown_keys_and_bad_types_are_errors() {
        coral_i18n::set_for_thread(coral_i18n::Lang::Es);
        assert!(
            Config::parse("[font]\nsise = 12")
                .unwrap_err()
                .contains("sise")
        );
        assert_eq!(
            Config::parse("[font]\nsize = \"grande\"").unwrap_err(),
            "línea 2, `size = \"grande\"`: el valor no es del tipo esperado"
        );
        assert_eq!(
            Config::parse("[font]\n\nsise = 12").unwrap_err(),
            "línea 3, `sise = 12`: la opción «sise» no existe"
        );
        assert!(
            Config::parse("[font\nsize = 12")
                .unwrap_err()
                .starts_with("línea 1")
        );
        assert!(Config::parse("[cursor]\nshape = \"triangle\"").is_err());
    }

    #[test]
    fn missing_file_is_defaults() {
        let p = std::env::temp_dir().join("coral-no-such-dir/config.toml");
        assert_eq!(Config::load(&p).unwrap(), Config::default());
    }

    #[test]
    fn shell_override() {
        let c = Config::parse("[terminal]\nshell = \"/opt/homebrew/bin/fish\"").unwrap();
        assert_eq!(c.shell(), "/opt/homebrew/bin/fish");
    }

    #[test]
    fn watch_reports_edits() {
        let dir = std::env::temp_dir().join(format!("coral-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "").unwrap();
        let (tx, rx) = mpsc::channel();
        let _w = watch(path.clone(), move |r| {
            let _ = tx.send(r);
        })
        .unwrap();
        // FSEvents may still deliver the creation of the file first, so
        // wait for the reload that reflects each edit.
        let wait = |pred: &dyn Fn(&Result<Config, ConfigError>) -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
                if let Ok(r) = rx.recv_timeout(left)
                    && pred(&r)
                {
                    return true;
                }
            }
            false
        };
        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(&path, "[font]\nsize = 18\n").unwrap();
        assert!(wait(&|r| r.as_ref().is_ok_and(|c| c.font.size == 18.0)));
        std::fs::write(&path, "[font\n").unwrap();
        assert!(wait(&|r| r.is_err()));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn theme_key_is_set_without_touching_the_rest() {
        let text = "[font]\nsize = 13\n\n[theme]\nname = \"coral-dark\"   # el de siempre\n\n[ai]\nfast_model = \"x\"\n";
        let out = set_theme_key(text, "name", "Dracula");
        assert!(out.contains("name = \"Dracula\"   # el de siempre"));
        assert!(out.contains("[font]\nsize = 13"));
        assert!(out.contains("[ai]\nfast_model = \"x\""));
        let c = Config::parse(&out).unwrap();
        assert_eq!(c.theme.name, "Dracula");

        let added = set_theme_key(text, "light", "Coral Light");
        let c = Config::parse(&added).unwrap();
        assert_eq!(c.theme.light, "Coral Light");
        assert_eq!(c.theme.name, "coral-dark");

        let fresh = set_theme_key("[font]\nsize = 14\n", "name", "One \"Dark\"");
        assert_eq!(Config::parse(&fresh).unwrap().theme.name, "One \"Dark\"");
    }

    #[test]
    fn theme_follows_macos_only_with_both_names() {
        let mut t = ThemeConfig::default();
        assert_eq!(t.wanted(false), "Coral Dark");
        t.light = "Coral Light".into();
        assert_eq!(t.wanted(false), "Coral Dark");
        t.dark = "Dracula".into();
        assert_eq!(t.wanted(false), "Coral Light");
        assert_eq!(t.wanted(true), "Dracula");
        assert_eq!(t.key_to_save(true), "dark");
    }

    #[test]
    fn any_key_can_be_set_without_touching_the_rest() {
        let text = "[font]\nsize = 13 # pt\n\n[ai] # la IA\nbase_url = \"http://a/#x\" # local\n";
        let out = set_key(text, "ai", "base_url", &toml_string("https://b"));
        assert!(out.contains("base_url = \"https://b\"   # local\n"));
        let out = set_key(&out, "ai", "confirm_send", "false");
        let out = set_key(&out, "font", "size", "15");
        let out = set_key(&out, "cursor", "blink", "true");
        assert!(out.contains("size = 15   # pt"));
        let c = Config::parse(&out).unwrap();
        assert!(c.cursor.blink && !c.ai.confirm_send);
        assert_eq!((c.font.size, c.ai.base_url.as_str()), (15.0, "https://b"));
        assert_eq!(toml_string("a\"b\\"), r#""a\"b\\""#);
    }
}
