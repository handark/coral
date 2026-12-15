//! Coral's settings file: `~/.config/coral/config.toml`.
//!
//! Every key is optional; a missing file means defaults. A file that fails
//! to parse keeps the previous good config and reports the error, so a typo
//! while editing never breaks the running terminal.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use notify::{RecursiveMode, Watcher};
use serde::Deserialize;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub font: FontConfig,
    pub window: WindowConfig,
    pub cursor: CursorConfig,
    pub terminal: TerminalConfig,
    pub theme: ThemeConfig,
    pub ai: AiConfig,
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
    /// Quick answers: `# pregunta` and unknown projects.
    pub fast_model: String,
    /// Error explanations.
    pub smart_model: String,
    /// No more requests this month once spent, in dollars.
    pub monthly_limit_usd: f64,
    /// Folders never sent to the AI (`~/work/cliente`).
    pub excluded_dirs: Vec<String>,
    /// Show how to start a project when entering a new one.
    pub project_card: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ThemeConfig {
    pub name: String,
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
            fast_model: "claude-haiku-5-5".into(),
            smart_model: "claude-sonnet-5-5".into(),
            monthly_limit_usd: 5.0,
            excluded_dirs: Vec::new(),
            project_card: true,
        }
    }
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            name: "coral-dark".into(),
        }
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
        let mut c: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        c.font.size = c.font.size.clamp(6.0, 72.0);
        c.font.line_height = c.font.line_height.clamp(0.8, 3.0);
        c.window.opacity = c.window.opacity.clamp(0.3, 1.0);
        c.window.padding = c.window.padding.clamp(0.0, 80.0);
        c.terminal.scrollback = c.terminal.scrollback.min(1_000_000);
        if c.font.family.trim().is_empty() {
            c.font.family = FontConfig::default().family;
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
                message: e.to_string(),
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
        assert!(
            Config::parse("[font]\nsise = 12")
                .unwrap_err()
                .contains("sise")
        );
        assert!(Config::parse("[font]\nsize = \"grande\"").is_err());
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
}
