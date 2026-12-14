//! Plain-text search over terminal rows.
//!
//! Rows come from [`coral_vt::Vt::screen_lines`]-style text, one entry per
//! screen row. Matches are reported in cell columns, so a match after a CJK
//! character or an emoji lands on the right cells.

use unicode_width::UnicodeWidthChar;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
}

/// One hit: screen row and the half-open cell range `[start_col, end_col)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Match {
    pub row: u32,
    pub start_col: u16,
    pub end_col: u16,
}

/// Results plus which one is current, the way ⌘F/⌘G walks them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchState {
    pub query: String,
    pub options: SearchOptions,
    pub matches: Vec<Match>,
    pub current: Option<usize>,
}

impl SearchState {
    /// Runs `query` over `lines` and selects the last match at or above
    /// `near_row` (searching upward from the bottom feels natural in a
    /// terminal, where the newest output is at the bottom).
    pub fn run(query: &str, options: SearchOptions, lines: &[String], near_row: u32) -> Self {
        let matches = find_all(lines, query, options);
        let current = matches
            .iter()
            .rposition(|m| m.row <= near_row)
            .or_else(|| (!matches.is_empty()).then_some(0));
        Self {
            query: query.to_owned(),
            options,
            matches,
            current,
        }
    }

    pub fn current_match(&self) -> Option<Match> {
        self.current.map(|i| self.matches[i])
    }

    /// Moves to the next match (down), wrapping around.
    pub fn next_match(&mut self) -> Option<Match> {
        let n = self.matches.len();
        if n == 0 {
            return None;
        }
        self.current = Some(self.current.map_or(0, |i| (i + 1) % n));
        self.current_match()
    }

    /// Moves to the previous match (up), wrapping around.
    pub fn prev_match(&mut self) -> Option<Match> {
        let n = self.matches.len();
        if n == 0 {
            return None;
        }
        self.current = Some(self.current.map_or(n - 1, |i| (i + n - 1) % n));
        self.current_match()
    }
}

fn fold(c: char, case_sensitive: bool) -> char {
    if case_sensitive {
        c
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

/// Every non-overlapping occurrence of `query` in `lines`, in reading order.
pub fn find_all(lines: &[String], query: &str, options: SearchOptions) -> Vec<Match> {
    let needle: Vec<char> = query
        .chars()
        .map(|c| fold(c, options.case_sensitive))
        .collect();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut hay: Vec<char> = Vec::new();
    let mut col_of: Vec<u16> = Vec::new();
    for (row, line) in lines.iter().enumerate() {
        hay.clear();
        col_of.clear();
        let mut col: u16 = 0;
        for c in line.chars() {
            hay.push(fold(c, options.case_sensitive));
            col_of.push(col);
            col = col.saturating_add(c.width().unwrap_or(0) as u16);
        }
        col_of.push(col);
        let mut i = 0;
        while i + needle.len() <= hay.len() {
            if hay[i..i + needle.len()] == needle[..] {
                out.push(Match {
                    row: row as u32,
                    start_col: col_of[i],
                    end_col: col_of[i + needle.len()],
                });
                i += needle.len();
            } else {
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn finds_in_order_case_insensitive() {
        let l = lines(&["warning: one", "ok", "WARNING two warning"]);
        let m = find_all(&l, "warning", SearchOptions::default());
        assert_eq!(
            m,
            vec![
                Match {
                    row: 0,
                    start_col: 0,
                    end_col: 7
                },
                Match {
                    row: 2,
                    start_col: 0,
                    end_col: 7
                },
                Match {
                    row: 2,
                    start_col: 12,
                    end_col: 19
                },
            ]
        );
    }

    #[test]
    fn case_sensitive_skips_other_case() {
        let l = lines(&["Warning warning"]);
        let m = find_all(
            &l,
            "warning",
            SearchOptions {
                case_sensitive: true,
            },
        );
        assert_eq!(
            m,
            vec![Match {
                row: 0,
                start_col: 8,
                end_col: 15
            }]
        );
    }

    #[test]
    fn columns_account_for_wide_chars() {
        let l = lines(&["日本 error"]);
        let m = find_all(&l, "error", SearchOptions::default());
        assert_eq!(
            m,
            vec![Match {
                row: 0,
                start_col: 5,
                end_col: 10
            }]
        );
    }

    #[test]
    fn empty_query_finds_nothing() {
        assert!(find_all(&lines(&["abc"]), "", SearchOptions::default()).is_empty());
    }

    #[test]
    fn matches_do_not_overlap() {
        let m = find_all(&lines(&["aaaa"]), "aa", SearchOptions::default());
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn state_starts_near_bottom_and_wraps() {
        let l = lines(&["x", "x", "x", "x"]);
        let mut s = SearchState::run("x", SearchOptions::default(), &l, 2);
        assert_eq!(s.current_match().map(|m| m.row), Some(2));
        assert_eq!(s.next_match().map(|m| m.row), Some(3));
        assert_eq!(s.next_match().map(|m| m.row), Some(0));
        assert_eq!(s.prev_match().map(|m| m.row), Some(3));
    }

    #[test]
    fn state_with_no_matches() {
        let mut s = SearchState::run("zzz", SearchOptions::default(), &lines(&["a"]), 0);
        assert_eq!(s.current, None);
        assert_eq!(s.next_match(), None);
    }
}
