//! Minimal keystroke to byte encoding for the spike (xterm style).
//!
//! The real app will use libghostty's key encoder (Kitty protocol, modes).
//! This is enough to drive zsh, vim and htop for the comparison.

/// Encodes a key. `key` is GPUI's key name, `key_char` the typed text.
pub fn encode(
    key: &str,
    key_char: Option<&str>,
    ctrl: bool,
    alt: bool,
    shift: bool,
    app_cursor: bool,
) -> Option<Vec<u8>> {
    let csi = |s: &str| format!("\x1b[{s}").into_bytes();
    let arrow = |c: char| {
        if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        }
    };
    let named: Option<Vec<u8>> = match key {
        "enter" => Some(b"\r".to_vec()),
        "backspace" => Some(if alt {
            b"\x1b\x7f".to_vec()
        } else {
            b"\x7f".to_vec()
        }),
        "tab" if shift => Some(csi("Z")),
        "tab" => Some(b"\t".to_vec()),
        "escape" => Some(b"\x1b".to_vec()),
        "up" => Some(arrow('A')),
        "down" => Some(arrow('B')),
        "right" if alt => Some(b"\x1bf".to_vec()),
        "left" if alt => Some(b"\x1bb".to_vec()),
        "right" => Some(arrow('C')),
        "left" => Some(arrow('D')),
        "home" => Some(csi("H")),
        "end" => Some(csi("F")),
        "pageup" => Some(csi("5~")),
        "pagedown" => Some(csi("6~")),
        "delete" => Some(csi("3~")),
        "space" if ctrl => Some(vec![0]),
        _ => None,
    };
    if named.is_some() {
        return named;
    }

    if ctrl && key.len() == 1 {
        let c = key.as_bytes()[0].to_ascii_lowercase();
        let byte = match c {
            b'a'..=b'z' => c - b'a' + 1,
            b'[' => 0x1b,
            b'\\' => 0x1c,
            b']' => 0x1d,
            b'^' | b'6' => 0x1e,
            b'_' | b'-' => 0x1f,
            _ => return None,
        };
        return Some(if alt { vec![0x1b, byte] } else { vec![byte] });
    }

    // Option as Meta: send ESC + the unmodified key, like most terminals
    // configured with "Use Option as Meta key".
    if alt && key.len() == 1 {
        let mut out = vec![0x1b];
        out.extend_from_slice(key.as_bytes());
        return Some(out);
    }

    key_char
        .map(|s| s.as_bytes().to_vec())
        .or_else(|| (key == "space").then(|| b" ".to_vec()))
}

#[cfg(test)]
mod tests {
    use super::encode;

    #[test]
    fn plain_text_uses_key_char() {
        assert_eq!(
            encode("a", Some("a"), false, false, false, false),
            Some(b"a".to_vec())
        );
        assert_eq!(
            encode("é", Some("é"), false, false, false, false),
            Some("é".as_bytes().to_vec())
        );
    }

    #[test]
    fn control_keys() {
        assert_eq!(encode("c", None, true, false, false, false), Some(vec![3]));
        assert_eq!(
            encode("enter", None, false, false, false, false),
            Some(b"\r".to_vec())
        );
        assert_eq!(
            encode("tab", None, false, false, true, false),
            Some(b"\x1b[Z".to_vec())
        );
    }

    #[test]
    fn arrows_follow_cursor_mode() {
        assert_eq!(
            encode("up", None, false, false, false, false),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            encode("up", None, false, false, false, true),
            Some(b"\x1bOA".to_vec())
        );
    }

    #[test]
    fn option_is_meta() {
        assert_eq!(
            encode("b", Some("∫"), false, true, false, false),
            Some(b"\x1bb".to_vec())
        );
        assert_eq!(
            encode("left", None, false, true, false, false),
            Some(b"\x1bb".to_vec())
        );
    }
}
