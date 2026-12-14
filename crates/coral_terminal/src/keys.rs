//! Keystroke to byte encoding, xterm style.
//!
//! Covers what shells and full-screen programs expect: control keys, Option
//! as Meta, cursor-key mode, and xterm modifier parameters on arrows and
//! function keys. The Kitty keyboard protocol comes later through
//! libghostty's key encoder.

/// Modifier keys held with a keystroke.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Mods {
    pub const NONE: Self = Self {
        ctrl: false,
        alt: false,
        shift: false,
    };

    /// xterm's modifier parameter: 1 + shift + 2·alt + 4·ctrl.
    fn param(self) -> u8 {
        1 + u8::from(self.shift) + 2 * u8::from(self.alt) + 4 * u8::from(self.ctrl)
    }

    fn any(self) -> bool {
        self.ctrl || self.alt || self.shift
    }
}

/// Encodes a key. `key` is the key name (GPUI naming: "a", "enter", "up",
/// "f5"…), `key_char` the text the keystroke would type, if any.
pub fn encode(key: &str, key_char: Option<&str>, m: Mods, app_cursor: bool) -> Option<Vec<u8>> {
    // Cursor keys and Home/End: SS3 in application mode, CSI otherwise, and
    // CSI 1;<mod> X when modified.
    let cursor = |c: char| -> Vec<u8> {
        if m.any() {
            format!("\x1b[1;{}{c}", m.param()).into_bytes()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    // Keys sent as CSI <n> ~, with ;<mod> when modified.
    let tilde = |n: u8| -> Vec<u8> {
        if m.any() {
            format!("\x1b[{n};{}~", m.param()).into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };

    let named: Option<Vec<u8>> = match key {
        "enter" if m.alt => Some(b"\x1b\r".to_vec()),
        "enter" => Some(b"\r".to_vec()),
        "backspace" if m.ctrl => Some(vec![0x08]),
        "backspace" if m.alt => Some(b"\x1b\x7f".to_vec()),
        "backspace" => Some(b"\x7f".to_vec()),
        "tab" if m.shift => Some(b"\x1b[Z".to_vec()),
        "tab" => Some(b"\t".to_vec()),
        "escape" => Some(b"\x1b".to_vec()),
        // Option+←/→ move by word in shells, like Terminal.app and iTerm.
        "left" if m.alt && !m.ctrl && !m.shift => Some(b"\x1bb".to_vec()),
        "right" if m.alt && !m.ctrl && !m.shift => Some(b"\x1bf".to_vec()),
        "up" => Some(cursor('A')),
        "down" => Some(cursor('B')),
        "right" => Some(cursor('C')),
        "left" => Some(cursor('D')),
        "home" => Some(cursor('H')),
        "end" => Some(cursor('F')),
        "insert" => Some(tilde(2)),
        "delete" => Some(tilde(3)),
        "pageup" => Some(tilde(5)),
        "pagedown" => Some(tilde(6)),
        "f1" | "f2" | "f3" | "f4" => {
            let c = (b'P' + key.as_bytes()[1] - b'1') as char;
            Some(if m.any() {
                format!("\x1b[1;{}{c}", m.param()).into_bytes()
            } else {
                format!("\x1bO{c}").into_bytes()
            })
        }
        "f5" => Some(tilde(15)),
        "f6" => Some(tilde(17)),
        "f7" => Some(tilde(18)),
        "f8" => Some(tilde(19)),
        "f9" => Some(tilde(20)),
        "f10" => Some(tilde(21)),
        "f11" => Some(tilde(23)),
        "f12" => Some(tilde(24)),
        "space" if m.ctrl => Some(vec![0]),
        _ => None,
    };
    if named.is_some() {
        return named;
    }

    if m.ctrl && key.chars().count() == 1 {
        let c = key.as_bytes()[0].to_ascii_lowercase();
        let byte = match c {
            b'a'..=b'z' => c - b'a' + 1,
            b'@' | b'2' => 0,
            b'[' | b'3' => 0x1b,
            b'\\' | b'4' => 0x1c,
            b']' | b'5' => 0x1d,
            b'^' | b'6' => 0x1e,
            b'_' | b'-' | b'7' => 0x1f,
            b'/' => 0x1f,
            b'8' | b'?' => 0x7f,
            _ => return None,
        };
        return Some(if m.alt { vec![0x1b, byte] } else { vec![byte] });
    }

    // Option as Meta: ESC + the key as typed without Option.
    if m.alt && key.chars().count() == 1 {
        let mut out = vec![0x1b];
        let base = if m.shift {
            key.to_uppercase()
        } else {
            key.to_owned()
        };
        out.extend_from_slice(base.as_bytes());
        return Some(out);
    }

    key_char
        .filter(|s| !s.is_empty())
        .map(|s| s.as_bytes().to_vec())
        .or_else(|| (key == "space").then(|| b" ".to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: Mods = Mods::NONE;
    const CTRL: Mods = Mods {
        ctrl: true,
        alt: false,
        shift: false,
    };
    const ALT: Mods = Mods {
        ctrl: false,
        alt: true,
        shift: false,
    };
    const SHIFT: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: true,
    };

    fn e(key: &str, ch: Option<&str>, m: Mods) -> Vec<u8> {
        encode(key, ch, m, false).unwrap_or_default()
    }

    #[test]
    fn plain_text_uses_key_char() {
        assert_eq!(e("a", Some("a"), N), b"a");
        assert_eq!(e("é", Some("é"), N), "é".as_bytes());
        assert_eq!(e("a", Some("A"), SHIFT), b"A");
        assert_eq!(e("space", None, N), b" ");
    }

    #[test]
    fn control_keys() {
        assert_eq!(e("c", None, CTRL), [3]);
        assert_eq!(e("[", None, CTRL), [0x1b]);
        assert_eq!(e("space", None, CTRL), [0]);
        assert_eq!(e("enter", None, N), b"\r");
        assert_eq!(e("tab", None, SHIFT), b"\x1b[Z");
        assert_eq!(e("backspace", None, N), b"\x7f");
    }

    #[test]
    fn arrows_follow_cursor_mode() {
        assert_eq!(e("up", None, N), b"\x1b[A");
        assert_eq!(encode("up", None, N, true).unwrap(), b"\x1bOA");
        // Modified arrows ignore cursor mode.
        assert_eq!(encode("up", None, CTRL, true).unwrap(), b"\x1b[1;5A");
        assert_eq!(e("right", None, SHIFT), b"\x1b[1;2C");
    }

    #[test]
    fn option_is_meta() {
        assert_eq!(e("b", Some("∫"), ALT), b"\x1bb");
        assert_eq!(e("left", None, ALT), b"\x1bb");
        assert_eq!(e("enter", None, ALT), b"\x1b\r");
    }

    #[test]
    fn function_keys() {
        assert_eq!(e("f1", None, N), b"\x1bOP");
        assert_eq!(e("f4", None, N), b"\x1bOS");
        assert_eq!(e("f5", None, N), b"\x1b[15~");
        assert_eq!(e("f12", None, N), b"\x1b[24~");
        assert_eq!(e("f2", None, SHIFT), b"\x1b[1;2Q");
        assert_eq!(e("delete", None, CTRL), b"\x1b[3;5~");
    }

    #[test]
    fn unknown_key_without_text_sends_nothing() {
        assert_eq!(encode("capslock", None, N, false), None);
    }
}
