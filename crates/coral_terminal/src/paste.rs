//! Paste encoding.
//!
//! With bracketed paste on, the shell receives `ESC[200~ text ESC[201~` and
//! treats the text as data, not keystrokes. Pasted text must never contain the
//! end marker itself, or a malicious clipboard could break out and run
//! commands, so we strip it (as Ghostty and others do).

const START: &str = "\x1b[200~";
const END: &str = "\x1b[201~";

/// Bytes to write to the PTY for pasting `text`.
pub fn encode(text: &str, bracketed: bool) -> Vec<u8> {
    // Terminals send CR for Enter; normalize line endings the same way.
    let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        let safe = normalized.replace(END, "").replace(START, "");
        format!("{START}{safe}{END}").into_bytes()
    } else {
        // Without brackets, drop ESC so pasted text cannot send sequences.
        normalized.replace('\x1b', "").into_bytes()
    }
}

/// True when pasting `text` unbracketed would run something right away,
/// which is worth a confirmation in the UI.
pub fn is_risky(text: &str, bracketed: bool) -> bool {
    !bracketed && (text.contains('\n') || text.contains('\r'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brackets_and_normalizes_newlines() {
        assert_eq!(encode("a\nb", true), b"\x1b[200~a\rb\x1b[201~".to_vec());
        assert_eq!(encode("a\r\nb", false), b"a\rb".to_vec());
    }

    #[test]
    fn strips_markers_so_paste_cannot_escape() {
        let evil = "ls\x1b[201~rm -rf ~\n";
        let out = String::from_utf8(encode(evil, true)).unwrap();
        assert_eq!(out.matches(END).count(), 1);
        assert!(out.ends_with(END));
    }

    #[test]
    fn unbracketed_drops_escape() {
        assert_eq!(encode("a\x1b[31mb", false), b"a[31mb".to_vec());
    }

    #[test]
    fn risk() {
        assert!(is_risky("rm -rf ~\n", false));
        assert!(!is_risky("rm -rf ~\n", true));
        assert!(!is_risky("ls", false));
    }
}
