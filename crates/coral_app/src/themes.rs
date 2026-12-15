//! Which theme is on screen: the one config.toml names (or its light and
//! dark pair, following macOS), or the one the theme picker is previewing.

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

/// Paints every window with `theme`. Each terminal sends the new colors to
/// its shell the next time it draws, so this works from inside any update.
pub fn show(theme: &'static Theme, cx: &mut App) {
    if std::ptr::eq(coral_theme::current(), theme) {
        return;
    }
    coral_theme::set_current(theme);
    cx.refresh_windows();
}

/// Back to the theme config asks for. Returns the name it could not find.
pub fn sync(cx: &mut App) -> Option<String> {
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
