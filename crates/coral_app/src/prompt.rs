//! The command editor shown at the shell prompt. While zsh waits for a
//! command, keys edit this buffer instead of going to zle one by one; Enter
//! sends the whole command. Highlighting, the Tab menu, grey suggestions and
//! ↑ history all live here. The view decides when it is active and paints
//! what [`PromptEditor::layout`] returns.

use coral_i18n::t;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;

use coral_editor::Buffer;
use coral_editor::complete::{self, CandKind, Completion};
use coral_editor::lex::{self, CommandSet, Kind};
use coral_editor::suggest::{self, Past};
use coral_theme::{Rgb, Theme};
use unicode_width::UnicodeWidthStr;

use crate::input::KeyMods;

/// What the view must do after a key.
#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    /// Only redraw.
    Redraw,
    /// Run this command.
    Submit(String),
    /// Bytes for the shell as they are (Ctrl+C, Ctrl+D, Ctrl+L).
    Send(Vec<u8>),
    OpenHistory,
}

pub struct Menu {
    pub completion: Completion,
    pub selected: usize,
}

/// Why part of the command is underlined in red.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub range: std::ops::Range<usize>,
    pub text: String,
    /// The command it most likely wanted to be.
    pub fix: Option<String>,
}

struct HistNav {
    prefix: String,
    items: Vec<String>,
    /// Index into `items` of what is shown.
    index: usize,
    saved: String,
}

pub struct PromptEditor {
    pub buf: Buffer,
    pub menu: Option<Menu>,
    hist: Option<HistNav>,
    pub commands: Arc<CommandSet>,
    pub commands_generation: u64,
    pub cwd: PathBuf,
    /// Shown in grey while nothing is typed: what to run next.
    pub next: Option<String>,
    /// `user@host` and folder while the shell at the prompt is reached over
    /// ssh. `cwd` then stays the last local folder.
    pub remote: Option<(String, String)>,
    /// The last unknown word and its likely fix, so it is worked out once.
    fix_for: RefCell<Option<(String, u64, Option<String>)>>,
}

/// One cell of the editor, in viewport coordinates.
#[derive(Clone, Debug)]
pub struct EdCell {
    pub col: u16,
    pub row: u16,
    pub text: String,
    pub wide: bool,
    pub color: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub error: bool,
    pub ghost: bool,
    pub selected: bool,
}

#[derive(Clone, Debug, Default)]
pub struct EditorPaint {
    pub cells: Vec<EdCell>,
    /// Viewport cell of the text cursor.
    pub cursor: (u16, u16),
    /// Rows the editor covers and the first column it covers on each; they
    /// are cleared to the background so leftovers of zle never show.
    pub rows: Vec<(u16, u16)>,
    /// (col, row, byte offset) of every cell, plus line ends, for clicks.
    pub hits: Vec<(u16, u16, usize)>,
}

impl EditorPaint {
    /// Byte offset nearest to a clicked cell.
    pub fn offset_at(&self, col: u16, row: u16) -> Option<usize> {
        let on_row: Vec<&(u16, u16, usize)> = self.hits.iter().filter(|h| h.1 == row).collect();
        if on_row.is_empty() {
            let last = self
                .hits
                .iter()
                .filter(|h| h.1 < row)
                .max_by_key(|h| (h.1, h.0))?;
            return Some(last.2);
        }
        on_row
            .iter()
            .filter(|h| h.0 <= col)
            .max_by_key(|h| h.0)
            .or_else(|| on_row.first())
            .map(|h| h.2)
    }
}

impl PromptEditor {
    pub fn new(cwd: PathBuf) -> Self {
        Self {
            buf: Buffer::new(),
            menu: None,
            hist: None,
            commands: Arc::new(CommandSet::default()),
            commands_generation: 0,
            cwd,
            next: None,
            remote: None,
            fix_for: RefCell::default(),
        }
    }

    pub fn reset(&mut self) {
        self.buf.clear();
        self.menu = None;
        self.hist = None;
    }

    /// Empties the editor without running anything; undo brings it back.
    pub fn set_aside(&mut self) {
        self.buf.set_text("");
        self.menu = None;
        self.hist = None;
    }

    fn ctx(&self) -> complete::Context<'_> {
        complete::Context {
            cwd: &self.cwd,
            commands: &self.commands,
            home: dirs::home_dir(),
        }
    }

    pub fn lexed(&self) -> lex::Lexed {
        lex::lex(self.buf.text(), &self.commands, &self.cwd)
    }

    /// The first thing underlined in red, explained.
    pub fn problem(&self) -> Option<Problem> {
        let text = self.buf.text();
        let t = self
            .lexed()
            .tokens
            .into_iter()
            .find(|t| matches!(t.kind, Kind::UnknownCommand | Kind::Error))?;
        let word = text.get(t.range.clone())?.to_owned();
        if t.kind == Kind::Error {
            let q = word.chars().next().unwrap_or('"');
            return Some(Problem {
                range: t.range,
                text: t!("problem.quote", quote = q),
                fix: None,
            });
        }
        if word.contains('/') {
            return Some(Problem {
                range: t.range,
                text: t!("problem.path", path = word),
                fix: None,
            });
        }
        let mut cache = self.fix_for.borrow_mut();
        let fix = match &*cache {
            Some((w, g, fix)) if *w == word && *g == self.commands_generation => fix.clone(),
            _ => {
                let fix = closest(&word, self.commands.names());
                *cache = Some((word.clone(), self.commands_generation, fix.clone()));
                fix
            }
        };
        Some(Problem {
            range: t.range,
            text: t!("problem.command", command = word),
            fix,
        })
    }

    /// Puts the likely command in place of the unknown one.
    pub fn apply_fix(&mut self) -> bool {
        let Some((range, fix)) = self.problem().and_then(|p| Some((p.range, p.fix?))) else {
            return false;
        };
        let at = self.buf.cursor();
        self.buf.break_undo();
        self.buf.replace(range.clone(), &fix);
        self.buf.break_undo();
        // The cursor stays where it was in the rest of the command.
        if at > range.end {
            self.buf.move_to(at - range.len() + fix.len(), false);
        }
        self.menu = None;
        self.hist = None;
        true
    }

    /// Esc has something of the editor's own to undo or close.
    pub fn uses_escape(&self) -> bool {
        self.menu.is_some() || self.hist.is_some() || self.buf.selection().is_some()
    }

    /// The rest of the suggested command, shown in grey after the cursor.
    pub fn suggestion(&self, recent: &[Past]) -> Option<String> {
        if self.menu.is_some()
            || self.hist.is_some()
            || self.buf.selection().is_some()
            || self.buf.cursor() != self.buf.text().len()
        {
            return None;
        }
        let typed = self.buf.text();
        if typed.is_empty() {
            return self.next.clone();
        }
        let s = if self.commands.is_remote() {
            suggest::suggest_plain(typed, recent)
        } else {
            suggest::suggest(typed, &self.cwd, recent)
        };
        s.map(|s| s[typed.len()..].to_owned())
    }

    /// Text typed (or pasted, or from the IME).
    pub fn insert(&mut self, text: &str) {
        self.hist = None;
        if text.chars().count() == 1 {
            self.buf.insert(text);
        } else {
            self.buf.insert_raw(text);
        }
        self.refresh_menu();
    }

    fn refresh_menu(&mut self) {
        if self.menu.is_none() {
            return;
        }
        let c = complete::complete(self.buf.text(), self.buf.cursor(), &self.ctx());
        self.menu = (!c.items.is_empty()).then_some(Menu {
            completion: c,
            selected: 0,
        });
    }

    fn open_menu(&mut self) {
        let c = complete::complete(self.buf.text(), self.buf.cursor(), &self.ctx());
        match c.items.len() {
            0 => {}
            1 => self.accept(&c, 0),
            _ => {
                // Insert what every option shares, like zsh does.
                let typed = &self.buf.text()[c.range.start..self.buf.cursor()];
                if let Some(common) = c.common_prefix()
                    && common.len() > typed.len()
                    && common.starts_with(typed)
                {
                    self.buf.replace(c.range.start..self.buf.cursor(), &common);
                    let c = complete::complete(self.buf.text(), self.buf.cursor(), &self.ctx());
                    self.menu = (!c.items.is_empty()).then_some(Menu {
                        completion: c,
                        selected: 0,
                    });
                    return;
                }
                self.menu = Some(Menu {
                    completion: c,
                    selected: 0,
                });
            }
        }
    }

    fn accept(&mut self, c: &Completion, i: usize) {
        let Some(item) = c.items.get(i) else { return };
        let mut value = item.value.clone();
        let next = self.buf.text()[c.range.end..].chars().next();
        if item.adds_space() && next.is_none_or(|n| n != ' ') {
            value.push(' ');
        }
        self.buf.replace(c.range.clone(), &value);
        self.buf.break_undo();
        self.menu = None;
    }

    fn history_step(&mut self, older: bool, recent: &[Past]) -> bool {
        if self.hist.is_none() {
            if !older {
                return false;
            }
            let prefix = self.buf.text().to_owned();
            let mut seen = std::collections::HashSet::new();
            let items: Vec<String> = recent
                .iter()
                .filter(|p| p.command.starts_with(&prefix) && p.command != prefix)
                .filter(|p| seen.insert(p.command.clone()))
                .take(500)
                .map(|p| p.command.clone())
                .collect();
            if items.is_empty() {
                return false;
            }
            self.hist = Some(HistNav {
                prefix: prefix.clone(),
                items,
                index: 0,
                saved: prefix,
            });
            let first = self
                .hist
                .as_ref()
                .map(|h| h.items[0].clone())
                .unwrap_or_default();
            self.buf.set_text(&first);
            return true;
        }
        let Some(h) = self.hist.as_mut() else {
            return false;
        };
        if older {
            if h.index + 1 < h.items.len() {
                h.index += 1;
            }
        } else if h.index == 0 {
            let saved = h.saved.clone();
            self.hist = None;
            self.buf.set_text(&saved);
            return true;
        } else {
            h.index -= 1;
        }
        let text = h.items[h.index].clone();
        let _ = &h.prefix;
        self.buf.set_text(&text);
        true
    }

    /// A key while the editor is active. `None` means "not mine": the view
    /// handles it as usual (shortcuts, actions).
    pub fn key(&mut self, key: &str, m: KeyMods, recent: &[Past]) -> Option<Effect> {
        let sel = m.shift;
        // The Tab menu first.
        if let Some(menu) = self.menu.as_mut() {
            let n = menu.completion.items.len();
            match key {
                "tab" if !m.shift => {
                    menu.selected = (menu.selected + 1) % n;
                    return Some(Effect::Redraw);
                }
                "tab" | "up" if !m.cmd => {
                    menu.selected = (menu.selected + n - 1) % n;
                    return Some(Effect::Redraw);
                }
                "down" if !m.cmd => {
                    menu.selected = (menu.selected + 1) % n;
                    return Some(Effect::Redraw);
                }
                "enter" | "right" if !m.shift && !m.cmd => {
                    let c = menu.completion.clone();
                    let i = menu.selected;
                    self.accept(&c, i);
                    return Some(Effect::Redraw);
                }
                "escape" => {
                    self.menu = None;
                    return Some(Effect::Redraw);
                }
                _ => {}
            }
        }

        if key == "tab" && m.alt && !m.cmd && !m.ctrl {
            return self.apply_fix().then_some(Effect::Redraw);
        }

        let had_menu = self.menu.is_some();
        let ctrl = m.ctrl && !m.alt && !m.cmd;
        let effect = match key {
            "enter" if m.shift || m.alt => {
                self.buf.insert_raw("\n");
                Effect::Redraw
            }
            "enter" if !m.cmd && !m.ctrl => {
                let text = self.buf.text().to_owned();
                if self.lexed().incomplete {
                    self.buf.insert_raw("\n");
                    Effect::Redraw
                } else {
                    self.reset();
                    Effect::Submit(text)
                }
            }
            "tab" if !m.shift && !m.ctrl && !m.cmd => {
                self.open_menu();
                Effect::Redraw
            }
            "escape" => {
                if self.hist.is_some() {
                    let saved = self.hist.take().map(|h| h.saved).unwrap_or_default();
                    self.buf.set_text(&saved);
                } else if self.buf.selection().is_some() {
                    self.buf.move_to(self.buf.cursor(), false);
                } else {
                    return None;
                }
                Effect::Redraw
            }
            "backspace" if m.cmd => {
                self.buf.kill_to_line_start();
                Effect::Redraw
            }
            "backspace" if m.alt || ctrl => {
                self.buf.delete_word_back();
                Effect::Redraw
            }
            "backspace" => {
                self.buf.backspace();
                Effect::Redraw
            }
            "delete" if m.alt => {
                self.buf.delete_word_forward();
                Effect::Redraw
            }
            "delete" => {
                self.buf.delete_forward();
                Effect::Redraw
            }
            "left" if m.cmd => {
                self.buf.home(sel);
                Effect::Redraw
            }
            "right" if m.cmd => {
                self.buf.end(sel);
                Effect::Redraw
            }
            "left" if m.alt => {
                self.buf.word_left_move(sel);
                Effect::Redraw
            }
            "right" if m.alt => {
                // ⌥→ at the end takes one word of the suggestion.
                if !sel && let Some(rest) = self.suggestion(recent) {
                    let word = suggest::next_word(&rest).to_owned();
                    self.buf.insert_raw(&word);
                } else {
                    self.buf.word_right_move(sel);
                }
                Effect::Redraw
            }
            "left" => {
                self.buf.left(sel);
                Effect::Redraw
            }
            "right" => {
                if !sel && let Some(rest) = self.suggestion(recent) {
                    self.buf.insert_raw(&rest);
                } else {
                    self.buf.right(sel);
                }
                Effect::Redraw
            }
            "home" => {
                self.buf.home(sel);
                Effect::Redraw
            }
            "end" => {
                if !sel && let Some(rest) = self.suggestion(recent) {
                    self.buf.insert_raw(&rest);
                } else {
                    self.buf.end(sel);
                }
                Effect::Redraw
            }
            "up" if !m.cmd && !m.alt => {
                if self.hist.is_some() || !self.buf.up(sel) {
                    self.history_step(true, recent);
                    return Some(Effect::Redraw);
                }
                Effect::Redraw
            }
            "down" if !m.cmd && !m.alt => {
                if self.hist.is_none() && self.buf.down(sel) {
                    Effect::Redraw
                } else {
                    self.history_step(false, recent);
                    return Some(Effect::Redraw);
                }
            }
            "z" if m.cmd && m.shift => {
                self.buf.redo();
                Effect::Redraw
            }
            "z" if m.cmd => {
                self.buf.undo();
                Effect::Redraw
            }
            "a" if ctrl => {
                self.buf.home(false);
                Effect::Redraw
            }
            "e" if ctrl => {
                if let Some(rest) = self.suggestion(recent) {
                    self.buf.insert_raw(&rest);
                } else {
                    self.buf.end(false);
                }
                Effect::Redraw
            }
            "f" if ctrl => {
                if let Some(rest) = self.suggestion(recent) {
                    self.buf.insert_raw(&rest);
                } else {
                    self.buf.right(false);
                }
                Effect::Redraw
            }
            "b" if ctrl => {
                self.buf.left(false);
                Effect::Redraw
            }
            "k" if ctrl => {
                self.buf.kill_to_line_end();
                Effect::Redraw
            }
            "u" if ctrl => {
                self.buf.kill_to_line_start();
                Effect::Redraw
            }
            "w" if ctrl => {
                self.buf.delete_word_back();
                Effect::Redraw
            }
            "c" if ctrl => {
                // Like zsh: drop what is typed and show a fresh prompt.
                self.reset();
                Effect::Send(vec![0x03])
            }
            "d" if ctrl => {
                if self.buf.is_empty() {
                    Effect::Send(vec![0x04])
                } else {
                    self.buf.delete_forward();
                    Effect::Redraw
                }
            }
            "l" if ctrl => Effect::Send(vec![0x0c]),
            "r" if ctrl => Effect::OpenHistory,
            "space" if ctrl => {
                self.open_menu();
                Effect::Redraw
            }
            _ => return None,
        };
        if !matches!(key, "up" | "down") {
            self.hist = None;
        }
        if had_menu && matches!(key, "backspace" | "delete") {
            self.menu = Some(Menu {
                completion: Completion::default(),
                selected: 0,
            });
            self.refresh_menu();
        } else if !matches!(key, "tab" | "space") {
            self.menu = None;
        }
        Some(effect)
    }

    /// Where every character goes on screen, starting at the shell's cursor.
    pub fn layout(
        &self,
        anchor: (u16, u16),
        cols: u16,
        rows: u16,
        ghost: Option<&str>,
        theme: &Theme,
    ) -> EditorPaint {
        let text = self.buf.text();
        let lexed = self.lexed();
        let style_at = {
            let mut kinds: Vec<Option<Kind>> = vec![None; text.len()];
            for t in &lexed.tokens {
                for k in kinds
                    .iter_mut()
                    .take(t.range.end.min(text.len()))
                    .skip(t.range.start)
                {
                    *k = Some(t.kind);
                }
            }
            kinds
        };
        let selection = self.buf.selection();
        let cols = cols.max(1);
        let (ax, ay) = anchor;
        let indent = if ax < cols / 2 { ax } else { 0 };

        // First pass in "virtual" rows from the anchor row.
        let mut cells: Vec<EdCell> = Vec::new();
        let mut hits = Vec::new();
        let (mut x, mut y) = (ax, 0u16);
        let mut cursor = (x, y);
        let mut row_starts = vec![(0u16, ax)];
        for (i, ch) in text.char_indices() {
            if i == self.buf.cursor() {
                cursor = (x, y);
            }
            if ch == '\n' {
                hits.push((x, y, i));
                y += 1;
                x = indent;
                row_starts.push((y, indent));
                continue;
            }
            let s = ch.to_string();
            let w = UnicodeWidthStr::width(s.as_str()).max(1) as u16;
            if x + w > cols {
                y += 1;
                x = 0;
                row_starts.push((y, 0));
                if i == self.buf.cursor() {
                    cursor = (x, y);
                }
            }
            let kind = style_at.get(i).copied().flatten();
            let (color, bold, italic) = kind_style(kind, theme);
            hits.push((x, y, i));
            cells.push(EdCell {
                col: x,
                row: y,
                text: s,
                wide: w > 1,
                color,
                bold,
                italic,
                error: matches!(kind, Some(Kind::UnknownCommand | Kind::Error)),
                ghost: false,
                selected: selection.as_ref().is_some_and(|r| r.contains(&i)),
            });
            x += w;
        }
        if self.buf.cursor() >= text.len() {
            cursor = (x, y);
            if x >= cols {
                y += 1;
                cursor = (0, y);
                row_starts.push((y, 0));
            }
        }
        hits.push((x.min(cols - 1), y, text.len()));
        if let Some(g) = ghost {
            let (mut gx, mut gy) = (x, y);
            for ch in g.chars() {
                if ch == '\n' {
                    break;
                }
                let s = ch.to_string();
                let w = UnicodeWidthStr::width(s.as_str()).max(1) as u16;
                if gx + w > cols {
                    gy += 1;
                    gx = 0;
                    row_starts.push((gy, 0));
                }
                cells.push(EdCell {
                    col: gx,
                    row: gy,
                    text: s,
                    wide: w > 1,
                    color: theme.ui.text_muted,
                    bold: false,
                    italic: false,
                    error: false,
                    ghost: true,
                    selected: false,
                });
                gx += w;
            }
        }

        // Shift up if it would run past the bottom of the screen.
        let used = row_starts.iter().map(|r| r.0).max().unwrap_or(0) + 1;
        let top = if ay + used > rows {
            rows.saturating_sub(used)
        } else {
            ay
        };
        let shift = |r: u16| (top + r).min(rows.saturating_sub(1));
        for c in &mut cells {
            c.row = shift(c.row);
        }
        for h in &mut hits {
            h.1 = shift(h.1);
        }
        let mut rows_out: Vec<(u16, u16)> = Vec::new();
        for (r, start) in row_starts {
            let r = shift(r);
            match rows_out.iter_mut().find(|e| e.0 == r) {
                Some(e) => e.1 = e.1.min(start),
                None => rows_out.push((r, start)),
            }
        }
        EditorPaint {
            cells,
            cursor: (cursor.0.min(cols - 1), shift(cursor.1)),
            rows: rows_out,
            hits,
        }
    }

    /// Recomputes known commands when the shell reports new ones (off the UI
    /// thread: scanning PATH can take a few milliseconds).
    pub fn wants_commands(&self, generation: u64) -> bool {
        generation != self.commands_generation
    }
}

/// The known command a mistyped `word` is closest to: one slip in short
/// words, two in longer ones. Swapped letters count as one slip.
fn closest<'a>(word: &str, names: impl Iterator<Item = &'a str>) -> Option<String> {
    let w: Vec<char> = word.chars().collect();
    let max = match w.len() {
        0..=2 => return None,
        3..=5 => 1,
        _ => 2,
    };
    names
        .filter(|n| n.chars().next().is_some_and(|c| c.is_alphanumeric()))
        .filter(|n| n.chars().count().abs_diff(w.len()) <= max)
        .map(|n| (slips(&w, &n.chars().collect::<Vec<_>>()), n))
        .filter(|(d, _)| *d <= max)
        // Short names are one letter away from many others («npm» and «nm»):
        // only swapped letters look like a slip there.
        .filter(|(_, n)| {
            w.len() > 3 || {
                let mut a: Vec<char> = n.chars().collect();
                let mut b = w.clone();
                a.sort_unstable();
                b.sort_unstable();
                a == b
            }
        })
        // Same first letter first: people rarely miss that one.
        .min_by_key(|(d, n)| (*d, n.chars().next() != w.first().copied(), n.len(), *n))
        .map(|(_, n)| n.to_owned())
}

/// Edits between two words (Damerau-Levenshtein, adjacent swaps only).
fn slips(a: &[char], b: &[char]) -> usize {
    let mut rows = vec![(0..=b.len()).collect::<Vec<_>>()];
    for i in 1..=a.len() {
        let mut row = vec![i];
        for j in 1..=b.len() {
            let same = usize::from(a[i - 1] != b[j - 1]);
            let mut d = (rows[i - 1][j] + 1)
                .min(row[j - 1] + 1)
                .min(rows[i - 1][j - 1] + same);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d = d.min(rows[i - 2][j - 2] + 1);
            }
            row.push(d);
        }
        rows.push(row);
    }
    rows[a.len()][b.len()]
}

pub fn build_commands(path: Option<&str>, names: &[String], remote: bool) -> CommandSet {
    if remote {
        return CommandSet::remote(names.iter().filter(|n| !n.is_empty()).cloned());
    }
    let path = path
        .map(str::to_owned)
        .or_else(|| std::env::var("PATH").ok())
        .unwrap_or_default();
    let mut all = CommandSet::scan_path(&path);
    all.extend(names.iter().filter(|n| !n.is_empty()).cloned());
    CommandSet::new(all)
}

fn kind_style(kind: Option<Kind>, theme: &Theme) -> (Rgb, bool, bool) {
    let a = &theme.terminal.ansi;
    let ui = &theme.ui;
    match kind {
        Some(Kind::Command) => (ui.accent, true, false),
        Some(Kind::UnknownCommand) => (ui.danger, true, false),
        Some(Kind::Keyword) => (a[5], true, false),
        Some(Kind::Flag) => (a[6], false, false),
        Some(Kind::String) => (a[2], false, false),
        Some(Kind::Variable) => (a[13], false, false),
        Some(Kind::Operator | Kind::Redirect) => (ui.text_muted, true, false),
        Some(Kind::Comment) => (ui.text_muted, false, true),
        Some(Kind::Assignment) => (a[3], false, false),
        Some(Kind::Error) => (a[2], false, false),
        Some(Kind::Arg) | None => (theme.terminal.foreground, false, false),
    }
}

/// One letter in the menu for each kind of option.
pub fn kind_badge(k: CandKind) -> (&'static str, &'static str) {
    match k {
        CandKind::Command => ("›", t!("kind.command")),
        CandKind::Subcommand => ("s", t!("kind.subcommand")),
        CandKind::Flag => ("-", t!("kind.flag")),
        CandKind::File => ("f", t!("kind.file")),
        CandKind::Dir => ("d", t!("kind.dir")),
        CandKind::Branch => ("b", t!("kind.branch")),
        CandKind::Tag => ("t", t!("kind.tag")),
        CandKind::Script => ("r", t!("kind.script")),
        CandKind::Target => ("m", t!("kind.target")),
        CandKind::Host => ("@", t!("kind.host")),
        CandKind::Service => ("c", t!("kind.service")),
    }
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
    const SHIFT: KeyMods = KeyMods {
        ctrl: false,
        alt: false,
        shift: true,
        cmd: false,
    };

    fn editor() -> PromptEditor {
        PromptEditor::new(std::env::temp_dir())
    }

    #[test]
    fn a_question_set_aside_comes_back_with_undo() {
        let mut e = editor();
        e.insert("# lista los puertos");
        e.set_aside();
        assert!(e.buf.is_empty());
        e.buf.undo();
        assert_eq!(e.buf.text(), "# lista los puertos");
    }

    fn past(c: &str) -> Past {
        Past {
            command: c.into(),
            cwd: None,
            exit: Some(0),
        }
    }

    #[test]
    fn enter_submits_complete_commands_and_continues_incomplete_ones() {
        let mut e = editor();
        e.insert("echo \"a");
        assert_eq!(e.key("enter", NONE, &[]), Some(Effect::Redraw));
        assert!(e.buf.text().contains('\n'));
        let mut e = editor();
        e.insert("ls -la");
        assert_eq!(
            e.key("enter", NONE, &[]),
            Some(Effect::Submit("ls -la".into()))
        );
        assert!(e.buf.is_empty());
        e.insert("a");
        e.key("enter", SHIFT, &[]);
        e.insert("b");
        assert_eq!(e.buf.text(), "a\nb");
    }

    #[test]
    fn tab_completes_a_folder_then_enter_runs() {
        let dir = std::env::temp_dir().join(format!("coral-tab-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("crates/coral_editor")).unwrap();
        std::fs::create_dir_all(dir.join("crates/coral_theme")).unwrap();
        std::fs::write(dir.join("crates/coral_editor/Cargo.toml"), "").unwrap();
        let mut e = PromptEditor::new(dir.clone());
        e.insert("ls -d crates/coral_e");
        assert_eq!(e.key("tab", NONE, &[]), Some(Effect::Redraw));
        assert_eq!(e.buf.text(), "ls -d crates/coral_editor/");
        assert!(
            e.menu.is_none(),
            "{:?}",
            e.menu.as_ref().map(|m| m
                .completion
                .items
                .iter()
                .map(|c| c.label.clone())
                .collect::<Vec<_>>())
        );
        assert_eq!(
            e.key("enter", NONE, &[]),
            Some(Effect::Submit("ls -d crates/coral_editor/".into()))
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_red_underline_says_why_and_fixes_it() {
        coral_i18n::set_for_thread(coral_i18n::Lang::Es);
        let mut e = editor();
        e.commands = Arc::new(CommandSet::new(
            ["docker", "git", "dockerd", "ls"].map(String::from),
        ));
        e.insert("dcoker ps");
        let p = e.problem().unwrap();
        assert_eq!(p.text, "No encuentro el comando «dcoker»");
        assert_eq!(p.fix.as_deref(), Some("docker"));
        let alt = KeyMods { alt: true, ..NONE };
        assert_eq!(e.key("tab", alt, &[]), Some(Effect::Redraw));
        assert_eq!(e.buf.text(), "docker ps");
        assert_eq!(e.buf.cursor(), 9);
        assert_eq!(e.problem(), None);
        assert_eq!(e.key("tab", alt, &[]), None);
        e.buf.undo();
        assert_eq!(e.buf.text(), "dcoker ps");

        let mut e = editor();
        e.commands = Arc::new(CommandSet::new(["git".to_owned()]));
        e.insert("zzzz");
        assert_eq!(e.problem().unwrap().fix, None);
        e.buf.set_text("./no-existe");
        assert_eq!(e.problem().unwrap().text, "No existe ./no-existe");
        e.buf.set_text("git commit -m 'a");
        assert_eq!(e.problem().unwrap().text, "Falta cerrar la comilla '");
    }

    #[test]
    fn right_arrow_accepts_the_suggestion() {
        let h = vec![past("git status --short")];
        let mut e = editor();
        e.insert("git s");
        assert_eq!(e.suggestion(&h).as_deref(), Some("tatus --short"));
        let alt = KeyMods { alt: true, ..NONE };
        e.key("right", alt, &h);
        assert_eq!(e.buf.text(), "git status");
        e.key("right", NONE, &h);
        assert_eq!(e.buf.text(), "git status --short");
        assert_eq!(e.suggestion(&h), None);
    }

    #[test]
    fn up_walks_history_by_prefix_and_down_restores() {
        let h = vec![
            past("npm run dev"),
            past("ls"),
            past("npm test"),
            past("npm run dev"),
        ];
        let mut e = editor();
        e.insert("npm");
        e.key("up", NONE, &h);
        assert_eq!(e.buf.text(), "npm run dev");
        e.key("up", NONE, &h);
        assert_eq!(e.buf.text(), "npm test");
        e.key("up", NONE, &h);
        assert_eq!(e.buf.text(), "npm test");
        e.key("down", NONE, &h);
        e.key("down", NONE, &h);
        assert_eq!(e.buf.text(), "npm");
    }

    #[test]
    fn ctrl_keys_reach_the_shell_when_they_should() {
        let ctrl = KeyMods { ctrl: true, ..NONE };
        let mut e = editor();
        e.insert("abc");
        assert_eq!(e.key("c", ctrl, &[]), Some(Effect::Send(vec![3])));
        assert!(e.buf.is_empty());
        assert_eq!(e.key("d", ctrl, &[]), Some(Effect::Send(vec![4])));
        assert_eq!(e.key("r", ctrl, &[]), Some(Effect::OpenHistory));
        // ⌘ shortcuts that are not editing are left to the app.
        let cmd = KeyMods { cmd: true, ..NONE };
        assert_eq!(e.key("t", cmd, &[]), None);
    }

    #[test]
    fn layout_wraps_and_stays_on_screen() {
        let mut e = editor();
        e.insert_raw_for_test("abcdefghij");
        let p = e.layout((6, 9), 10, 10, None, &coral_theme::CORAL_DARK);
        // 4 chars fit after the prompt, then it wraps; it would end below the
        // last row, so the whole editor moves up one row.
        assert_eq!(p.cells[0].col, 6);
        assert_eq!(p.cells[0].row, 8);
        assert_eq!(p.cells[4].col, 0);
        assert_eq!(p.cells[4].row, 9);
        assert_eq!(p.cursor, (6, 9));
        assert_eq!(p.offset_at(1, 9), Some(5));
    }

    impl PromptEditor {
        fn insert_raw_for_test(&mut self, s: &str) {
            self.buf.insert_raw(s);
        }
    }
}
