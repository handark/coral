//! Decides where a keystroke goes: straight to the shell as bytes, or to
//! macOS text input (which composes accents and types `@` with Option on a
//! Spanish keyboard). Pure, so it is unit tested.

use coral_terminal::keys::{self, Mods};

/// Modifier state, independent of GPUI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyMods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub cmd: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    /// Write these bytes to the PTY now.
    Send(Vec<u8>),
    /// Let macOS text input deliver the character (dead keys, Option
    /// characters, emoji picker). It arrives as committed text.
    Text,
    /// Not for the terminal (⌘ shortcuts are key bindings).
    Ignore,
}

const NAMED: &[&str] = &[
    "enter",
    "backspace",
    "tab",
    "escape",
    "up",
    "down",
    "left",
    "right",
    "home",
    "end",
    "pageup",
    "pagedown",
    "insert",
    "delete",
    "f1",
    "f2",
    "f3",
    "f4",
    "f5",
    "f6",
    "f7",
    "f8",
    "f9",
    "f10",
    "f11",
    "f12",
];

pub fn route(
    key: &str,
    key_char: Option<&str>,
    m: KeyMods,
    app_cursor: bool,
    option_as_meta: bool,
) -> Route {
    if m.cmd {
        return Route::Ignore;
    }
    let mods = Mods {
        ctrl: m.ctrl,
        alt: m.alt,
        shift: m.shift,
    };
    let single = key.chars().count() == 1;
    let send =
        |mods| keys::encode(key, key_char, mods, app_cursor).map_or(Route::Ignore, Route::Send);
    if NAMED.contains(&key) || (key == "space" && m.ctrl) {
        return send(mods);
    }
    if m.ctrl && single {
        return send(mods);
    }
    if m.alt && option_as_meta && single {
        return send(mods);
    }
    Route::Text
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: KeyMods = KeyMods {
        ctrl: false,
        alt: false,
        shift: false,
        cmd: false,
    };

    fn with(f: impl FnOnce(&mut KeyMods)) -> KeyMods {
        let mut m = NONE;
        f(&mut m);
        m
    }

    #[test]
    fn printable_goes_through_text_input() {
        assert_eq!(route("a", Some("a"), NONE, false, false), Route::Text);
        assert_eq!(
            route("a", Some("A"), with(|m| m.shift = true), false, false),
            Route::Text
        );
        assert_eq!(route("space", Some(" "), NONE, false, false), Route::Text);
    }

    #[test]
    fn dead_key_goes_through_text_input() {
        // ´ on a Spanish keyboard has no character until the next key.
        assert_eq!(route("'", None, NONE, false, false), Route::Text);
    }

    #[test]
    fn option_types_characters_by_default() {
        // Option+2 is @ on a Spanish keyboard.
        let alt = with(|m| m.alt = true);
        assert_eq!(route("2", Some("@"), alt, false, false), Route::Text);
        // As Meta it becomes ESC 2.
        assert_eq!(
            route("2", Some("@"), alt, false, true),
            Route::Send(b"\x1b2".to_vec())
        );
    }

    #[test]
    fn option_arrows_still_jump_words() {
        let alt = with(|m| m.alt = true);
        assert_eq!(
            route("left", None, alt, false, false),
            Route::Send(b"\x1bb".to_vec())
        );
    }

    #[test]
    fn control_and_named_keys_are_sent() {
        let ctrl = with(|m| m.ctrl = true);
        assert_eq!(
            route("c", Some("c"), ctrl, false, false),
            Route::Send(vec![3])
        );
        assert_eq!(
            route("enter", Some("\r"), NONE, false, false),
            Route::Send(b"\r".to_vec())
        );
        assert_eq!(
            route("up", None, NONE, true, false),
            Route::Send(b"\x1bOA".to_vec())
        );
    }

    #[test]
    fn command_shortcuts_are_ignored() {
        let cmd = with(|m| m.cmd = true);
        assert_eq!(route("c", Some("c"), cmd, false, false), Route::Ignore);
    }
}
