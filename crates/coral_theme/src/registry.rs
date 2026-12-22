//! Every theme Coral can show: the built-in ones, the user's own folder,
//! and the themes Ghostty and Warp have on this Mac. Files are only read
//! when a theme is picked; each one is loaded once and kept.

use coral_i18n::t;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use crate::{BUILT_IN, CORAL_DARK, RADII, Theme, derive, import};

static CURRENT: RwLock<&'static Theme> = RwLock::new(&CORAL_DARK);
static LOADED: Mutex<Option<HashMap<String, &'static Theme>>> = Mutex::new(None);

/// The theme every view paints with.
pub fn current() -> &'static Theme {
    *CURRENT.read().unwrap_or_else(|e| e.into_inner())
}

pub fn set_current(theme: &'static Theme) {
    *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = theme;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    BuiltIn,
    /// `~/.config/coral/themes`.
    User,
    Ghostty,
    Warp,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::BuiltIn => "Coral",
            Source::User => t!("themes.yours"),
            Source::Ghostty => "Ghostty",
            Source::Warp => "Warp",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub source: Source,
    path: Option<PathBuf>,
}

/// Folders searched, in order; the first theme with a name wins.
pub fn folders() -> Vec<(PathBuf, Source)> {
    let mut out = Vec::new();
    if let Some(dir) = std::env::var_os("CORAL_THEMES_DIR") {
        out.push((PathBuf::from(dir), Source::User));
    }
    if let Some(home) = dirs::home_dir() {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        out.push((config.join("coral/themes"), Source::User));
        out.push((config.join("ghostty/themes"), Source::Ghostty));
        out.push((home.join(".warp/themes"), Source::Warp));
    }
    out.push((
        PathBuf::from("/Applications/Ghostty.app/Contents/Resources/ghostty/themes"),
        Source::Ghostty,
    ));
    out
}

/// Names of every theme, built-in first, then alphabetical.
pub fn list() -> Vec<Entry> {
    list_in(&folders())
}

pub fn list_in(folders: &[(PathBuf, Source)]) -> Vec<Entry> {
    let mut out: Vec<Entry> = BUILT_IN
        .iter()
        .map(|t| Entry {
            name: t.name.to_owned(),
            source: Source::BuiltIn,
            path: None,
        })
        .collect();
    let mut found = Vec::new();
    for (dir, source) in folders {
        let Ok(rd) = std::fs::read_dir(dir) else {
            continue;
        };
        for e in rd.filter_map(Result::ok) {
            let path = e.path();
            if !path.is_file() {
                continue;
            }
            let file = e.file_name().to_string_lossy().into_owned();
            if file.starts_with('.') {
                continue;
            }
            let name = match path.extension().and_then(|x| x.to_str()) {
                Some("yaml" | "yml" | "conf" | "toml") => path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or(file),
                _ => file,
            };
            let source = match path.extension().and_then(|x| x.to_str()) {
                Some("yaml" | "yml") if *source == Source::Ghostty => Source::Warp,
                _ => *source,
            };
            found.push(Entry {
                name,
                source,
                path: Some(path),
            });
        }
    }
    found.sort_by_key(|a| a.name.to_lowercase());
    for e in found {
        if !out.iter().any(|o| same_name(&o.name, &e.name)) {
            out.push(e);
        }
    }
    out
}

/// `coral-dark`, `Coral Dark` and `coral_dark` are the same theme.
pub fn same_name(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        s.chars()
            .filter(|c| !matches!(c, ' ' | '-' | '_'))
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    norm(a) == norm(b)
}

/// The theme for an entry, read from disk the first time.
pub fn load(entry: &Entry) -> Option<&'static Theme> {
    if entry.source == Source::BuiltIn {
        return BUILT_IN.iter().find(|t| t.name == entry.name);
    }
    let path = entry.path.as_ref()?;
    let key = path.to_string_lossy().into_owned();
    let mut cache = LOADED.lock().unwrap_or_else(|e| e.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(t) = cache.get(&key) {
        return Some(t);
    }
    let theme: &'static Theme = Box::leak(Box::new(read_file(path, &entry.name)?));
    cache.insert(key, theme);
    Some(theme)
}

/// A theme by name, from everything [`list`] finds.
pub fn find(name: &str) -> Option<&'static Theme> {
    if let Some(t) = BUILT_IN.iter().find(|t| same_name(t.name, name)) {
        return Some(t);
    }
    list()
        .iter()
        .find(|e| same_name(&e.name, name))
        .and_then(load)
}

fn read_file(path: &Path, name: &str) -> Option<Theme> {
    // Theme files are small; anything big is not one.
    if std::fs::metadata(path).ok()?.len() > 256 * 1024 {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    let name: &'static str = Box::leak(name.to_owned().into_boxed_str());
    match path.extension().and_then(|x| x.to_str()) {
        Some("yaml" | "yml") => {
            let (colors, accent, _) = import::warp(&text)?;
            let mut t = derive::from_terminal(name, colors, RADII);
            if let Some(a) = accent {
                let surfaces = [t.ui.bg_base, t.ui.bg_surface, t.ui.bg_raised];
                t.ui.accent = derive::ensure(a, &surfaces, 4.5);
                t.ui.accent_bg = derive::mix(t.ui.bg_base, t.ui.accent, 0.16);
                t.ui.accent_fg = derive::ensure(t.ui.accent, &[t.ui.accent_bg], 4.5);
            }
            Some(t)
        }
        _ => Some(derive::from_terminal(name, import::ghostty(&text)?, RADII)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contrast_ratio;

    #[test]
    fn names_match_loosely() {
        assert!(same_name("coral-dark", "Coral Dark"));
        assert!(same_name("Coral_Light", "coral light"));
        assert!(!same_name("Coral Dark", "Coral Light"));
    }

    #[test]
    fn built_in_themes_are_found_by_any_spelling() {
        assert_eq!(find("coral-light").map(|t| t.name), Some("Coral Light"));
    }

    #[test]
    fn user_folder_wins_and_bad_files_are_skipped() {
        let d = std::env::temp_dir().join(format!("coral-themes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let mut ghostty = String::new();
        for i in 0..16 {
            ghostty.push_str(&format!("palette = {i}=#{:02x}4060\n", i * 15));
        }
        ghostty.push_str("background = #101010\nforeground = #eeeeee\n");
        std::fs::write(d.join("Mine"), &ghostty).unwrap();
        std::fs::write(d.join("Broken"), "not a theme").unwrap();
        let list = list_in(&[(d.clone(), Source::User)]);
        let mine = list.iter().find(|e| e.name == "Mine").unwrap();
        let t = load(mine).unwrap();
        assert_eq!(t.terminal.background, crate::Rgb::hex(0x101010));
        assert!(load(list.iter().find(|e| e.name == "Broken").unwrap()).is_none());
    }

    /// Every Ghostty theme on this Mac gives readable UI tokens.
    #[test]
    fn imported_ghostty_themes_meet_aa() {
        let dir = PathBuf::from("/Applications/Ghostty.app/Contents/Resources/ghostty/themes");
        let entries = list_in(&[(dir, Source::Ghostty)]);
        let mut checked = 0;
        for e in entries.iter().filter(|e| e.source != Source::BuiltIn) {
            let Some(t) = load(e) else { continue };
            let ui = t.ui;
            for (what, fg, bg, min) in [
                ("text_primary", ui.text_primary, ui.bg_surface, 4.5),
                ("text_muted", ui.text_muted, ui.bg_base, 4.5),
                ("text_muted", ui.text_muted, ui.bg_surface, 4.5),
                ("accent", ui.accent, ui.bg_surface, 4.5),
                ("accent_fg", ui.accent_fg, ui.accent_bg, 4.5),
                ("danger", ui.danger, ui.bg_base, 4.5),
                ("on_accent", ui.on_accent, ui.accent, 4.5),
            ] {
                let r = contrast_ratio(fg, bg);
                assert!(r >= min, "{}: {what} {r:.2}", e.name);
            }
            checked += 1;
        }
        eprintln!("{checked} Ghostty themes checked");
    }
}
