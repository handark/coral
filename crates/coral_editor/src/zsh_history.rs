//! Reads `~/.zsh_history` so Ctrl+R is useful from the first day.

/// One entry: Unix start time (extended history only), duration in seconds
/// and the command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub started_at: Option<u64>,
    pub duration_s: Option<u64>,
    pub command: String,
}

/// zsh "metafies" bytes 0x83..=0xA2 (and NUL): 0x83 then the byte ^ 32.
fn unmetafy(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut it = bytes.iter();
    while let Some(&b) = it.next() {
        if b == 0x83 {
            if let Some(&n) = it.next() {
                out.push(n ^ 32);
            }
        } else {
            out.push(b);
        }
    }
    out
}

pub fn parse(bytes: &[u8]) -> Vec<Entry> {
    let text = String::from_utf8_lossy(&unmetafy(bytes)).into_owned();
    let mut out = Vec::new();
    let mut pending: Option<Entry> = None;
    for line in text.split('\n') {
        if let Some(e) = pending.as_mut() {
            // A line ending in a backslash continues on the next one.
            e.command.push('\n');
            e.command.push_str(line);
        } else {
            let entry = match line.strip_prefix(": ").and_then(|r| r.split_once(';')) {
                Some((meta, cmd)) => {
                    let (ts, dur) = meta.split_once(':').unwrap_or((meta, ""));
                    Entry {
                        started_at: ts.trim().parse().ok(),
                        duration_s: dur.trim().parse().ok(),
                        command: cmd.to_owned(),
                    }
                }
                None => Entry {
                    started_at: None,
                    duration_s: None,
                    command: line.to_owned(),
                },
            };
            pending = Some(entry);
        }
        let continues = pending.as_ref().is_some_and(|e| {
            let trailing = e.command.len() - e.command.trim_end_matches('\\').len();
            trailing % 2 == 1
        });
        if continues {
            if let Some(e) = pending.as_mut() {
                e.command.pop();
            }
        } else if let Some(e) = pending.take()
            && !e.command.trim().is_empty()
        {
            out.push(e);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_plain_and_multiline() {
        let raw = b": 1700000000:3;npm run dev\nls -la\n: 1700000100:0;for f in *; do\\\necho $f\\\ndone\n\n";
        let e = parse(raw);
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].started_at, Some(1_700_000_000));
        assert_eq!(e[0].duration_s, Some(3));
        assert_eq!(e[0].command, "npm run dev");
        assert_eq!(e[1].command, "ls -la");
        assert_eq!(e[2].command, "for f in *; do\necho $f\ndone");
    }

    #[test]
    fn metafied_utf8() {
        // "á" is C3 A1; zsh stores A1 as 83 81.
        let raw = [b'e', b'c', b'h', b'o', b' ', 0xC3, 0x83, 0x81, b'\n'];
        assert_eq!(parse(&raw)[0].command, "echo á");
    }
}
