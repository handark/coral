//! Ctrl+R: search every command you have run, with where, when, how long
//! and how it ended. The view draws it; this holds the state and ranking.

use coral_i18n::{t, tn};
use std::time::{SystemTime, UNIX_EPOCH};

use coral_editor::fuzzy;
use coral_history::Entry;

const SHOWN: usize = 200;

pub struct HistoryPanel {
    pub query: String,
    /// Only commands run in this folder.
    pub here_only: bool,
    pub cwd: String,
    all: Vec<Entry>,
    here: Option<Vec<Entry>>,
    /// Index into the current list and the matched chars of each hit.
    pub hits: Vec<(usize, Vec<usize>)>,
    pub selected: usize,
}

impl HistoryPanel {
    pub fn new(cwd: String, query: String) -> Self {
        let mut p = Self {
            query,
            here_only: false,
            cwd,
            all: crate::history::unique(None),
            here: None,
            hits: Vec::new(),
            selected: 0,
        };
        p.refilter();
        p
    }

    #[cfg(test)]
    fn with(entries: Vec<Entry>, cwd: &str) -> Self {
        let mut p = Self {
            query: String::new(),
            here_only: false,
            cwd: cwd.into(),
            all: entries,
            here: None,
            hits: Vec::new(),
            selected: 0,
        };
        p.refilter();
        p
    }

    pub fn list(&self) -> &[Entry] {
        if self.here_only {
            self.here.as_deref().unwrap_or(&[])
        } else {
            &self.all
        }
    }

    pub fn toggle_scope(&mut self) {
        self.here_only = !self.here_only;
        if self.here_only && self.here.is_none() {
            let cwd = self.cwd.clone();
            self.here = Some(
                self.all
                    .iter()
                    .filter(|e| e.cwd.as_deref() == Some(cwd.as_str()))
                    .cloned()
                    .collect(),
            );
        }
        self.refilter();
    }

    pub fn refilter(&mut self) {
        let q = self.query.trim();
        let list = self.list();
        let mut hits: Vec<(i32, usize, Vec<usize>)> = list
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                let (s, m) = if q.is_empty() {
                    (0, Vec::new())
                } else if let Some((lower, at)) = {
                    let lower = e.command.to_lowercase();
                    lower.find(&q.to_lowercase()).map(|at| (lower, at))
                } {
                    // A literal substring beats a scattered match.
                    let start = lower[..at].chars().count();
                    (
                        2000 - at.min(500) as i32,
                        (start..start + q.chars().count()).collect(),
                    )
                } else {
                    fuzzy::score(&e.command, q)?
                };
                Some((s, i, m))
            })
            .collect();
        if !q.is_empty() {
            // Best match first; among equals, the newest.
            hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        }
        hits.truncate(SHOWN);
        self.hits = hits.into_iter().map(|(_, i, m)| (i, m)).collect();
        self.selected = 0;
    }

    pub fn type_text(&mut self, s: &str) {
        self.query.push_str(&s.replace(['\n', '\r'], " "));
        self.refilter();
    }

    pub fn backspace(&mut self, word: bool) {
        if word {
            let t = self.query.trim_end().len();
            let cut = self.query[..t].rfind(' ').map_or(0, |i| i + 1);
            self.query.truncate(cut);
        } else {
            self.query.pop();
        }
        self.refilter();
    }

    pub fn step(&mut self, down: bool) {
        let n = self.hits.len();
        if n == 0 {
            return;
        }
        self.selected = if down {
            (self.selected + 1).min(n - 1)
        } else {
            self.selected.saturating_sub(1)
        };
    }

    pub fn chosen(&self) -> Option<&Entry> {
        let (i, _) = self.hits.get(self.selected)?;
        self.list().get(*i)
    }
}

/// «hace 5 min», «hace 3 h», «ayer», «hace 4 días», or a date.
pub fn ago(unix: u64) -> String {
    if unix == 0 {
        return String::new();
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let s = now.saturating_sub(unix);
    match s {
        0..=59 => t!("ago.now").into(),
        60..=3599 => t!("ago.minutes", n = s / 60),
        3600..=86_399 => t!("ago.hours", n = s / 3600),
        86_400..=172_799 => t!("ago.yesterday").into(),
        _ if s < 30 * 86_400 => t!("ago.days", n = s / 86_400),
        _ if s < 365 * 86_400 => tn!("ago.months", (s / (30 * 86_400)) as usize),
        _ => tn!("ago.years", (s / (365 * 86_400)) as usize),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(cmd: &str, cwd: &str) -> Entry {
        Entry {
            command: cmd.into(),
            cwd: Some(cwd.into()),
            exit: Some(0),
            duration_ms: None,
            started_at: 0,
        }
    }

    #[test]
    fn substring_beats_fuzzy_and_scope_filters() {
        let mut p = HistoryPanel::with(
            vec![
                e("git status", "/a"),
                e("npm run dev", "/b"),
                e("grep -r todo src", "/a"),
            ],
            "/a",
        );
        assert_eq!(p.hits.len(), 3);
        p.type_text("run");
        assert_eq!(p.chosen().unwrap().command, "npm run dev");
        assert_eq!(p.hits[0].1, vec![4, 5, 6]);
        p.query.clear();
        p.type_text("gs");
        assert_eq!(p.chosen().unwrap().command, "git status");
        p.query.clear();
        p.toggle_scope();
        assert_eq!(p.hits.len(), 2);
        p.step(true);
        assert_eq!(p.chosen().unwrap().command, "grep -r todo src");
        p.backspace(true);
    }

    #[test]
    fn relative_times() {
        coral_i18n::set_for_thread(coral_i18n::Lang::Es);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert_eq!(ago(now - 10), "ahora");
        assert_eq!(ago(now - 600), "hace 10 min");
        assert_eq!(ago(now - 7200), "hace 2 h");
        assert_eq!(ago(now - 100_000), "ayer");
        assert_eq!(ago(0), "");
    }
}
