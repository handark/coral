//! Editable text with a cursor, a selection, undo and the usual macOS and
//! Emacs-style movements. Positions are byte offsets on char boundaries.

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Snapshot {
    text: String,
    cursor: usize,
}

/// What the last edit was, so a run of typing undoes as one step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditKind {
    Insert,
    Delete,
    Other,
}

#[derive(Clone, Debug, Default)]
pub struct Buffer {
    text: String,
    cursor: usize,
    /// The other end of the selection, when there is one.
    anchor: Option<usize>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_edit: Option<EditKind>,
}

const PAIRS: &[(char, char)] = &[
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('"', '"'),
    ('\'', '\''),
    ('`', '`'),
];

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Buffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// The selected byte range, if any and not empty.
    pub fn selection(&self) -> Option<std::ops::Range<usize>> {
        let a = self.anchor?;
        (a != self.cursor).then(|| a.min(self.cursor)..a.max(self.cursor))
    }

    pub fn selected_text(&self) -> Option<&str> {
        self.selection().map(|r| &self.text[r])
    }

    /// Replaces everything, as one undoable step (history, completion).
    pub fn set_text(&mut self, text: &str) {
        self.checkpoint(EditKind::Other);
        self.text = text.to_owned();
        self.cursor = self.text.len();
        self.anchor = None;
    }

    /// Empties the buffer and forgets its history (after running it).
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn checkpoint(&mut self, kind: EditKind) {
        let merge = self.last_edit == Some(kind) && kind != EditKind::Other;
        if !merge {
            self.undo.push(Snapshot {
                text: self.text.clone(),
                cursor: self.cursor,
            });
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.last_edit = Some(kind);
    }

    /// Ends the current typing run, so the next edit is its own undo step.
    pub fn break_undo(&mut self) {
        self.last_edit = None;
    }

    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else {
            return false;
        };
        self.redo.push(Snapshot {
            text: std::mem::replace(&mut self.text, s.text),
            cursor: self.cursor,
        });
        self.cursor = s.cursor.min(self.text.len());
        self.anchor = None;
        self.last_edit = None;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else {
            return false;
        };
        self.undo.push(Snapshot {
            text: std::mem::replace(&mut self.text, s.text),
            cursor: self.cursor,
        });
        self.cursor = s.cursor.min(self.text.len());
        self.anchor = None;
        self.last_edit = None;
        true
    }

    fn delete_selection(&mut self) -> bool {
        let Some(r) = self.selection() else {
            self.anchor = None;
            return false;
        };
        self.text.replace_range(r.clone(), "");
        self.cursor = r.start;
        self.anchor = None;
        true
    }

    /// Types `s` at the cursor, replacing the selection. Single characters
    /// get auto-pairing: an opening bracket or quote adds its closer, and
    /// typing a closer that is already next skips over it.
    pub fn insert(&mut self, s: &str) {
        self.checkpoint(if s.contains(char::is_whitespace) {
            EditKind::Other
        } else {
            EditKind::Insert
        });
        let mut chars = s.chars();
        let single = match (chars.next(), chars.next()) {
            (Some(c), None) => Some(c),
            _ => None,
        };
        if let Some(c) = single {
            let had_selection = self.selection().is_some();
            let next = self.text[self.cursor..].chars().next();
            let prev = self.text[..self.cursor].chars().next_back();
            // Skip over an auto-inserted closer.
            if !had_selection && next == Some(c) && PAIRS.iter().any(|&(_, close)| close == c) {
                self.cursor += c.len_utf8();
                return;
            }
            if let Some(&(open, close)) = PAIRS.iter().find(|&&(open, _)| open == c) {
                let quote = open == close;
                // Wrap a selection.
                if let Some(r) = self.selection() {
                    let inner = self.text[r.clone()].to_owned();
                    self.text
                        .replace_range(r.clone(), &format!("{open}{inner}{close}"));
                    self.cursor = r.start + open.len_utf8() + inner.len();
                    self.anchor = None;
                    return;
                }
                let next_ok = next.is_none_or(|n| n.is_whitespace() || ")]}".contains(n));
                let prev_ok = !quote || prev.is_none_or(|p| !is_word(p) && p != '\\');
                if next_ok && prev_ok {
                    self.text.insert_str(self.cursor, &format!("{open}{close}"));
                    self.cursor += open.len_utf8();
                    return;
                }
            }
        }
        self.delete_selection();
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    /// Inserts text as is (paste, completion), without auto-pairing.
    pub fn insert_raw(&mut self, s: &str) {
        self.checkpoint(EditKind::Other);
        self.delete_selection();
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    /// Replaces `range` with `s` and puts the cursor after it.
    pub fn replace(&mut self, range: std::ops::Range<usize>, s: &str) {
        self.checkpoint(EditKind::Other);
        let r = range.start.min(self.text.len())..range.end.min(self.text.len());
        self.text.replace_range(r.clone(), s);
        self.cursor = r.start + s.len();
        self.anchor = None;
    }

    pub fn backspace(&mut self) {
        self.checkpoint(EditKind::Delete);
        if self.delete_selection() || self.cursor == 0 {
            return;
        }
        let prev = self.prev_boundary(self.cursor);
        let removed = self.text[prev..self.cursor].chars().next();
        let next = self.text[self.cursor..].chars().next();
        // Deleting an opener right before its auto-inserted closer drops both.
        let pair = removed.and_then(|r| PAIRS.iter().find(|&&(o, _)| o == r));
        let end = match (pair, next) {
            (Some(&(_, close)), Some(n)) if n == close => self.cursor + close.len_utf8(),
            _ => self.cursor,
        };
        self.text.replace_range(prev..end, "");
        self.cursor = prev;
    }

    pub fn delete_forward(&mut self) {
        self.checkpoint(EditKind::Delete);
        if self.delete_selection() || self.cursor >= self.text.len() {
            return;
        }
        let next = self.next_boundary(self.cursor);
        self.text.replace_range(self.cursor..next, "");
    }

    /// Ctrl+W / ⌥⌫: delete the word before the cursor.
    pub fn delete_word_back(&mut self) {
        self.checkpoint(EditKind::Other);
        if self.delete_selection() {
            return;
        }
        let start = self.word_left(self.cursor);
        self.text.replace_range(start..self.cursor, "");
        self.cursor = start;
    }

    /// ⌥⌦: delete the word after the cursor.
    pub fn delete_word_forward(&mut self) {
        self.checkpoint(EditKind::Other);
        if self.delete_selection() {
            return;
        }
        let end = self.word_right(self.cursor);
        self.text.replace_range(self.cursor..end, "");
    }

    /// Ctrl+U / ⌘⌫: delete to the start of the line. Returns what was cut.
    pub fn kill_to_line_start(&mut self) -> String {
        self.checkpoint(EditKind::Other);
        if self.delete_selection() {
            return String::new();
        }
        let start = self.line_start(self.cursor);
        let start = if start == self.cursor && start > 0 {
            start - 1
        } else {
            start
        };
        let cut = self.text[start..self.cursor].to_owned();
        self.text.replace_range(start..self.cursor, "");
        self.cursor = start;
        cut
    }

    /// Ctrl+K: delete to the end of the line. Returns what was cut.
    pub fn kill_to_line_end(&mut self) -> String {
        self.checkpoint(EditKind::Other);
        let end = self.line_end(self.cursor);
        let end = if end == self.cursor && end < self.text.len() {
            end + 1
        } else {
            end
        };
        let cut = self.text[self.cursor..end].to_owned();
        self.text.replace_range(self.cursor..end, "");
        self.anchor = None;
        cut
    }

    // ---- movement --------------------------------------------------------

    fn prev_boundary(&self, i: usize) -> usize {
        self.text[..i]
            .char_indices()
            .next_back()
            .map_or(0, |(j, _)| j)
    }

    fn next_boundary(&self, i: usize) -> usize {
        self.text[i..]
            .chars()
            .next()
            .map_or(self.text.len(), |c| i + c.len_utf8())
    }

    fn word_left(&self, i: usize) -> usize {
        let before = &self.text[..i];
        let mut it = before.char_indices().rev().peekable();
        while it.peek().is_some_and(|&(_, c)| !is_word(c)) {
            it.next();
        }
        let mut pos = it.peek().map_or(0, |&(j, _)| j);
        while let Some(&(j, c)) = it.peek() {
            if !is_word(c) {
                break;
            }
            pos = j;
            it.next();
        }
        if it.peek().is_none() && before.chars().all(|c| !is_word(c)) {
            return 0;
        }
        pos
    }

    fn word_right(&self, i: usize) -> usize {
        let after = &self.text[i..];
        let mut it = after.char_indices().peekable();
        while it.peek().is_some_and(|&(_, c)| !is_word(c)) {
            it.next();
        }
        while it.peek().is_some_and(|&(_, c)| is_word(c)) {
            it.next();
        }
        it.peek().map_or(self.text.len(), |&(j, _)| i + j)
    }

    pub fn line_start(&self, i: usize) -> usize {
        self.text[..i].rfind('\n').map_or(0, |j| j + 1)
    }

    pub fn line_end(&self, i: usize) -> usize {
        self.text[i..].find('\n').map_or(self.text.len(), |j| i + j)
    }

    fn set_cursor(&mut self, to: usize, select: bool) {
        if select {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = to;
        self.last_edit = None;
    }

    /// Moves to a byte offset (mouse click), snapped to a char boundary.
    pub fn move_to(&mut self, mut to: usize, select: bool) {
        to = to.min(self.text.len());
        while !self.text.is_char_boundary(to) {
            to -= 1;
        }
        self.set_cursor(to, select);
    }

    pub fn left(&mut self, select: bool) {
        let to = match (select, self.selection()) {
            (false, Some(r)) => r.start,
            _ => self.prev_boundary(self.cursor),
        };
        self.set_cursor(to, select);
    }

    pub fn right(&mut self, select: bool) {
        let to = match (select, self.selection()) {
            (false, Some(r)) => r.end,
            _ => self.next_boundary(self.cursor),
        };
        self.set_cursor(to, select);
    }

    pub fn word_left_move(&mut self, select: bool) {
        self.set_cursor(self.word_left(self.cursor), select);
    }

    pub fn word_right_move(&mut self, select: bool) {
        self.set_cursor(self.word_right(self.cursor), select);
    }

    pub fn home(&mut self, select: bool) {
        self.set_cursor(self.line_start(self.cursor), select);
    }

    pub fn end(&mut self, select: bool) {
        self.set_cursor(self.line_end(self.cursor), select);
    }

    pub fn buffer_start(&mut self, select: bool) {
        self.set_cursor(0, select);
    }

    pub fn buffer_end(&mut self, select: bool) {
        self.set_cursor(self.text.len(), select);
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(0);
        self.cursor = self.text.len();
    }

    /// Selects the word under `i` (double click).
    pub fn select_word_at(&mut self, i: usize) {
        let i = i.min(self.text.len());
        let start = self.text[..i]
            .char_indices()
            .rev()
            .take_while(|&(_, c)| !c.is_whitespace())
            .last()
            .map_or(i, |(j, _)| j);
        let end = self.text[i..]
            .char_indices()
            .find(|&(_, c)| c.is_whitespace())
            .map_or(self.text.len(), |(j, _)| i + j);
        self.anchor = Some(start);
        self.cursor = end;
    }

    pub fn is_first_line(&self) -> bool {
        !self.text[..self.cursor].contains('\n')
    }

    pub fn is_last_line(&self) -> bool {
        !self.text[self.cursor..].contains('\n')
    }

    /// Line index and column (in chars) of a byte offset.
    pub fn line_col(&self, i: usize) -> (usize, usize) {
        let before = &self.text[..i];
        let line = before.matches('\n').count();
        let col = before[self.line_start(i)..].chars().count();
        (line, col)
    }

    /// ↑ inside a multi-line buffer: same column on the line above.
    pub fn up(&mut self, select: bool) -> bool {
        if self.is_first_line() {
            return false;
        }
        let (_, col) = self.line_col(self.cursor);
        let prev_end = self.line_start(self.cursor) - 1;
        let prev_start = self.line_start(prev_end);
        let to = Self::col_in(&self.text, prev_start, prev_end, col);
        self.set_cursor(to, select);
        true
    }

    pub fn down(&mut self, select: bool) -> bool {
        if self.is_last_line() {
            return false;
        }
        let (_, col) = self.line_col(self.cursor);
        let next_start = self.line_end(self.cursor) + 1;
        let next_end = self.line_end(next_start);
        let to = Self::col_in(&self.text, next_start, next_end, col);
        self.set_cursor(to, select);
        true
    }

    fn col_in(text: &str, start: usize, end: usize, col: usize) -> usize {
        text[start..end]
            .char_indices()
            .nth(col)
            .map_or(end, |(j, _)| start + j)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(s: &str) -> Buffer {
        let mut b = Buffer::new();
        for c in s.chars() {
            b.insert(&c.to_string());
        }
        b
    }

    #[test]
    fn typing_and_undo_as_one_word() {
        let mut b = typed("git");
        b.insert(" ");
        for c in "status".chars() {
            b.insert(&c.to_string());
        }
        assert_eq!(b.text(), "git status");
        b.undo();
        assert_eq!(b.text(), "git ");
        b.undo();
        assert_eq!(b.text(), "git");
        b.redo();
        assert_eq!(b.text(), "git ");
    }

    #[test]
    fn auto_pairs_and_skips_closers() {
        let mut b = typed("echo \"hi");
        assert_eq!(b.text(), "echo \"hi\"");
        b.insert("\"");
        assert_eq!(b.text(), "echo \"hi\"");
        assert_eq!(b.cursor(), b.text().len());
        let mut b = typed("f(");
        assert_eq!(b.text(), "f()");
        b.backspace();
        assert_eq!(b.text(), "f");
        // No pairing for an apostrophe inside a word.
        let b = typed("don't");
        assert_eq!(b.text(), "don't");
    }

    #[test]
    fn word_and_line_movement() {
        let mut b = typed("cd ~/my-dir && ls");
        b.word_left_move(false);
        assert_eq!(&b.text()[b.cursor()..], "ls");
        b.word_left_move(false);
        assert_eq!(&b.text()[b.cursor()..], "dir && ls");
        b.home(false);
        assert_eq!(b.cursor(), 0);
        b.word_right_move(false);
        assert_eq!(b.cursor(), 2);
        b.delete_word_forward();
        assert_eq!(b.text(), "cd-dir && ls");
        b.end(false);
        b.delete_word_back();
        assert_eq!(b.text(), "cd-dir && ");
        assert_eq!(b.kill_to_line_start(), "cd-dir && ");
        assert!(b.is_empty());
    }

    #[test]
    fn selection_replace_and_wrap() {
        let mut b = typed("echo hola");
        b.word_left_move(true);
        assert_eq!(b.selected_text(), Some("hola"));
        b.insert("\"");
        assert_eq!(b.text(), "echo \"hola\"");
        b.select_all();
        b.insert("x");
        assert_eq!(b.text(), "x");
    }

    #[test]
    fn multiline_up_down_keeps_column() {
        let mut b = Buffer::new();
        b.insert_raw("for f in *\ndo echo $f\ndone");
        assert!(!b.is_first_line());
        b.up(false);
        b.up(false);
        assert!(b.is_first_line());
        assert_eq!(b.line_col(b.cursor()), (0, 4));
        assert!(!b.up(false));
        b.down(false);
        assert_eq!(b.line_col(b.cursor()), (1, 4));
    }

    #[test]
    fn accents_and_emoji_move_by_char() {
        let mut b = typed("año 🎉");
        b.left(false);
        b.backspace();
        assert_eq!(b.text(), "año🎉");
        b.home(false);
        b.right(false);
        b.right(false);
        b.delete_forward();
        assert_eq!(b.text(), "añ🎉");
    }
}
