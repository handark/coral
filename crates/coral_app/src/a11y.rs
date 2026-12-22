//! What VoiceOver hears and what the Tab key reaches.

use gpui::accesskit::{Live, Node, TextPosition, TextSelection};
use gpui::{App, Div, FocusHandle, Stateful, Window, prelude::*};

/// Reads `text` aloud when the element appears and whenever it changes;
/// `urgent` interrupts what is being read.
pub fn announce(d: Stateful<Div>, text: String, urgent: bool) -> Stateful<Div> {
    d.role(if urgent {
        gpui::Role::Alert
    } else {
        gpui::Role::Status
    })
    .a11y_synthetic_children(move |b| {
        let node = b.parent_node();
        node.set_value(text);
        node.set_live(if urgent {
            Live::Assertive
        } else {
            Live::Polite
        });
    })
}

/// Gives a text input its text, cursor and selection (byte offsets), so
/// VoiceOver reads what is typed letter by letter.
pub fn editable(d: Stateful<Div>, text: String, anchor: usize, cursor: usize) -> Stateful<Div> {
    d.role(gpui::Role::TextInput)
        .a11y_synthetic_children(move |b| {
            let runs = runs(&text);
            let ids: Vec<_> = (0..runs.len()).map(|i| b.synthetic_node_id(i)).collect();
            let at = |byte| {
                let (run, character_index) = place(&text, byte);
                TextPosition {
                    node: ids[run],
                    character_index,
                }
            };
            let selection = TextSelection {
                anchor: at(anchor),
                focus: at(cursor),
            };
            for (id, line) in ids.iter().zip(&runs) {
                let mut node = Node::new(gpui::Role::TextRun);
                node.set_value(*line);
                node.set_character_lengths(
                    line.chars().map(|c| c.len_utf8() as u8).collect::<Vec<_>>(),
                );
                node.set_word_starts(word_starts(line));
                b.push_child(*id, node);
            }
            let node = b.parent_node();
            node.set_value(text.clone());
            node.set_text_selection(selection);
        })
}

/// One run per line, each with its line break. Never empty.
fn runs(text: &str) -> Vec<&str> {
    let mut all: Vec<&str> = text.split_inclusive('\n').collect();
    if text.is_empty() || text.ends_with('\n') {
        all.push("");
    }
    all
}

/// The run and the character in it where a byte offset falls.
fn place(text: &str, byte: usize) -> (usize, usize) {
    let before = &text[..byte.min(text.len())];
    let line = before.rfind('\n').map_or(0, |i| i + 1);
    (before.matches('\n').count(), before[line..].chars().count())
}

/// Characters where words start. The indices are bytes in accesskit, so
/// very long lines keep only the ones that fit.
fn word_starts(line: &str) -> Vec<u8> {
    let mut inside = false;
    let mut out = Vec::new();
    for (i, c) in line.chars().enumerate() {
        let word = !c.is_whitespace();
        if word && !inside {
            let Ok(i) = u8::try_from(i) else { break };
            out.push(i);
        }
        inside = word;
    }
    out
}

/// Moves the focus with Tab without leaving the window `root` holds.
pub fn step_focus(root: &FocusHandle, forward: bool, window: &mut Window, cx: &mut App) {
    // Enough for every stop in the app; more means there is none inside.
    for _ in 0..400 {
        if forward {
            window.focus_next(cx);
        } else {
            window.focus_prev(cx);
        }
        if root.contains_focused(window, cx) && !root.is_focused(window) {
            return;
        }
    }
    root.focus(window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_become_line_and_character() {
        let t = "echo ñu\nls";
        assert_eq!(runs(t), ["echo ñu\n", "ls"]);
        assert_eq!(place(t, 0), (0, 0));
        assert_eq!(place(t, "echo ñ".len()), (0, 6));
        assert_eq!(place(t, t.len()), (1, 2));
        assert_eq!(runs(""), [""]);
        assert_eq!(place("a\n", 2), (1, 0));
        assert_eq!(runs("a\n").len(), 2);
    }

    #[test]
    fn words_start_after_spaces() {
        assert_eq!(word_starts("git  commit -m"), [0, 5, 12]);
        assert!(word_starts(&"a ".repeat(400)).len() <= 128);
    }
}
