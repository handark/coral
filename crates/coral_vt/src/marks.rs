//! Finds shell-integration marks in the output stream: OSC 133 (prompt,
//! command, exit code) and Coral's own OSC 7777 `key=value` channel.
//!
//! The scanner runs over the bytes before they reach the VT, so we know the
//! exact byte where each mark ends and can read the cursor at that moment.
//! Sequences may be split across reads; the scanner keeps its state.

/// A mark the shell sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mark {
    /// `133;A`: a prompt starts here.
    PromptStart,
    /// `133;B`: the prompt ends; the user types after this.
    InputStart,
    /// `133;C`: the command was submitted; its output starts here.
    Executed,
    /// `133;D[;code]`: the command finished.
    Finished(Option<i32>),
    /// `7777;key=value` from Coral's zsh script (command line, duration…).
    Meta(String, String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Esc,
    Osc,
    OscEsc,
}

/// Longest OSC payload we keep; longer ones (images, clipboard) are skipped.
const MAX_PAYLOAD: usize = 64 * 1024;

pub struct MarkScanner {
    state: State,
    payload: Vec<u8>,
    overflow: bool,
}

impl Default for MarkScanner {
    fn default() -> Self {
        Self::new()
    }
}

impl MarkScanner {
    pub fn new() -> Self {
        Self {
            state: State::Ground,
            payload: Vec::new(),
            overflow: false,
        }
    }

    /// Scans `bytes`; returns each mark with the offset just past its
    /// terminator, in order.
    pub fn scan(&mut self, bytes: &[u8]) -> Vec<(usize, Mark)> {
        let mut out = Vec::new();
        for (i, &b) in bytes.iter().enumerate() {
            match self.state {
                State::Ground => {
                    if b == 0x1b {
                        self.state = State::Esc;
                    }
                }
                State::Esc => {
                    if b == b']' {
                        self.state = State::Osc;
                        self.payload.clear();
                        self.overflow = false;
                    } else if b == 0x1b {
                        self.state = State::Esc;
                    } else {
                        self.state = State::Ground;
                    }
                }
                State::Osc => match b {
                    0x07 => {
                        self.finish(i + 1, &mut out);
                    }
                    0x1b => self.state = State::OscEsc,
                    // CAN and SUB abort a sequence.
                    0x18 | 0x1a => self.state = State::Ground,
                    _ => {
                        if self.payload.len() < MAX_PAYLOAD {
                            self.payload.push(b);
                        } else {
                            self.overflow = true;
                        }
                    }
                },
                State::OscEsc => {
                    if b == b'\\' {
                        self.finish(i + 1, &mut out);
                    } else if b == b']' {
                        // ESC ] inside an OSC: a new OSC starts.
                        self.state = State::Osc;
                        self.payload.clear();
                        self.overflow = false;
                    } else {
                        self.state = State::Ground;
                    }
                }
            }
        }
        out
    }

    fn finish(&mut self, end: usize, out: &mut Vec<(usize, Mark)>) {
        self.state = State::Ground;
        if !self.overflow
            && let Some(m) = parse(&self.payload)
        {
            out.push((end, m));
        }
        self.payload.clear();
    }
}

/// Parses an OSC payload (without `ESC ]` and the terminator).
pub fn parse(payload: &[u8]) -> Option<Mark> {
    let text = std::str::from_utf8(payload).ok()?;
    if let Some(rest) = text.strip_prefix("133;") {
        let mut parts = rest.split(';');
        return match parts.next()? {
            "A" | "P" if !rest.contains("k=s") && !rest.contains("k=c") => Some(Mark::PromptStart),
            "B" => Some(Mark::InputStart),
            "C" => Some(Mark::Executed),
            "D" => Some(Mark::Finished(parts.next().and_then(|c| c.parse().ok()))),
            _ => None,
        };
    }
    let rest = text.strip_prefix("7777;")?;
    let (key, value) = rest.split_once('=')?;
    Some(Mark::Meta(key.to_owned(), unescape(value)))
}

/// Undoes the script's escaping: `\\` → `\`, `\n` → newline.
fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut chars = v.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_marks_with_both_terminators() {
        let mut s = MarkScanner::new();
        let bytes = b"\x1b]133;A\x07$ \x1b]133;B\x1b\\ls\r\n\x1b]133;C\x07out\x1b]133;D;2\x07";
        let marks = s.scan(bytes);
        let kinds: Vec<_> = marks.iter().map(|(_, m)| m.clone()).collect();
        assert_eq!(
            kinds,
            vec![
                Mark::PromptStart,
                Mark::InputStart,
                Mark::Executed,
                Mark::Finished(Some(2))
            ]
        );
        // Offsets point just past each terminator.
        assert_eq!(&bytes[..marks[0].0], b"\x1b]133;A\x07");
        assert_eq!(marks[3].0, bytes.len());
    }

    #[test]
    fn survives_splits_across_reads() {
        let mut s = MarkScanner::new();
        assert!(s.scan(b"hola \x1b]13").is_empty());
        assert!(s.scan(b"3;D;1").is_empty());
        let m = s.scan(b"27\x1b");
        assert!(m.is_empty());
        let m = s.scan(b"\\resto");
        assert_eq!(m, vec![(1, Mark::Finished(Some(127)))]);
    }

    #[test]
    fn meta_values_are_unescaped() {
        let mut s = MarkScanner::new();
        let m = s.scan(b"\x1b]7777;cmd=echo \\\\o/\\nls\x07");
        assert_eq!(m[0].1, Mark::Meta("cmd".into(), "echo \\o/\nls".into()));
    }

    #[test]
    fn ignores_other_oscs_and_continuation_prompts() {
        let mut s = MarkScanner::new();
        assert!(
            s.scan(b"\x1b]0;titulo\x07\x1b]7;file:///tmp\x07")
                .is_empty()
        );
        assert!(s.scan(b"\x1b]133;P;k=s\x07").is_empty());
        assert_eq!(s.scan(b"\x1b]133;D\x07")[0].1, Mark::Finished(None));
    }
}
