//! Which theme is on screen: the one config.toml names (or its light and
//! dark pair, following macOS), or the one the theme picker is previewing.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{App, WindowAppearance};

use coral_config::Config;
use coral_theme::{CORAL_DARK, CORAL_LIGHT, Theme};

use crate::CurrentConfig;

pub fn system_dark(cx: &App) -> bool {
    matches!(
        cx.window_appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// The theme config asks for, or a built-in one when that name is unknown.
pub fn resolve(config: &Config, dark: bool) -> (&'static Theme, Option<String>) {
    let name = config.theme.wanted(dark);
    match coral_theme::find(name) {
        Some(t) => (t, None),
        None => {
            let fallback = if config.theme.follows_system() && !dark {
                &CORAL_LIGHT
            } else {
                &CORAL_DARK
            };
            (fallback, Some(name.to_owned()))
        }
    }
}

static HIGH_CONTRAST: AtomicBool = AtomicBool::new(false);

/// Whether macOS "Increase contrast" is on (Accessibility > Display).
/// `CORAL_HIGH_CONTRAST=1` turns it on for Coral alone.
fn system_high_contrast() -> bool {
    if let Some(v) = std::env::var_os("CORAL_HIGH_CONTRAST") {
        return v == "1";
    }
    std::process::Command::new("defaults")
        .args(["read", "com.apple.universalaccess", "increaseContrast"])
        .output()
        .is_ok_and(|o| o.status.success() && o.stdout.starts_with(b"1"))
}

/// `theme`, or its high-contrast twin when the system asks for one.
fn for_display(theme: &'static Theme) -> &'static Theme {
    static TWINS: Mutex<Option<HashMap<usize, &'static Theme>>> = Mutex::new(None);
    if !HIGH_CONTRAST.load(Ordering::Relaxed) {
        return theme;
    }
    let mut twins = TWINS.lock().unwrap_or_else(|e| e.into_inner());
    twins
        .get_or_insert_with(HashMap::new)
        .entry(theme as *const Theme as usize)
        .or_insert_with(|| Box::leak(Box::new(coral_theme::derive::high_contrast(theme))))
}

/// Paints every window with `theme`. Each terminal sends the new colors to
/// its shell the next time it draws, so this works from inside any update.
pub fn show(theme: &'static Theme, cx: &mut App) {
    let theme = for_display(theme);
    if std::ptr::eq(coral_theme::current(), theme) {
        return;
    }
    coral_theme::set_current(theme);
    cx.refresh_windows();
}

/// Back to the theme config asks for. Returns the name it could not find.
pub fn sync(cx: &mut App) -> Option<String> {
    HIGH_CONTRAST.store(system_high_contrast(), Ordering::Relaxed);
    let config = cx.global::<CurrentConfig>().0.clone();
    let (theme, missing) = resolve(&config, system_dark(cx));
    show(theme, cx);
    missing
}

/// Writes the chosen theme to config.toml. In light-and-dark mode it
/// replaces the one for the current macOS appearance.
pub fn save(name: &str, cx: &App) -> std::io::Result<()> {
    let config = cx.global::<CurrentConfig>().0.clone();
    let key = config.theme.key_to_save(system_dark(cx));
    let path = crate::ensure_config_file();
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    std::fs::write(&path, coral_config::set_theme_key(&text, key, name))
}
