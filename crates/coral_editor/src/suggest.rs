//! Grey autosuggestions from history, like zsh-autosuggestions and Warp:
//! the newest command with the same prefix, run in this folder first.

use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Past {
    pub command: String,
    pub cwd: Option<String>,
    pub exit: Option<i32>,
}

/// The full command to suggest for `typed`, newest-first `history`.
pub fn suggest<'a>(typed: &str, cwd: &Path, history: &'a [Past]) -> Option<&'a str> {
    if typed.trim().is_empty() || typed.contains('\n') {
        return None;
    }
    let cwd = cwd.to_str();
    let fits = |p: &&Past| p.command.starts_with(typed) && p.command.len() > typed.len();
    let ok = |p: &&Past| p.exit.is_none_or(|e| e == 0);
    let here = |p: &&Past| cwd.is_some() && p.cwd.as_deref() == cwd;
    let h = || history.iter().filter(fits);
    h().find(|p| here(p) && ok(p))
        .or_else(|| h().find(ok))
        .or_else(|| h().next())
        .map(|p| p.command.as_str())
}

/// The next word of a suggestion, for ⌥→.
pub fn next_word(rest: &str) -> &str {
    let start = rest.len() - rest.trim_start().len();
    let end = rest[start..]
        .find(|c: char| c.is_whitespace() || c == '/')
        .map_or(rest.len(), |j| {
            start + j + usize::from(rest[start + j..].starts_with('/'))
        });
    &rest[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn past(cmd: &str, cwd: &str, exit: i32) -> Past {
        Past {
            command: cmd.into(),
            cwd: Some(cwd.into()),
            exit: Some(exit),
        }
    }

    #[test]
    fn prefers_this_folder_and_successes() {
        let h = vec![
            past("npm run dev", "/other", 0),
            past("npm run build", "/app", 1),
            past("npm run test", "/app", 0),
            past("npm install", "/app", 0),
        ];
        let app = Path::new("/app");
        assert_eq!(suggest("npm r", app, &h), Some("npm run test"));
        assert_eq!(suggest("npm run b", app, &h), Some("npm run build"));
        assert_eq!(suggest("npm r", Path::new("/x"), &h), Some("npm run dev"));
        assert_eq!(suggest("npm install", app, &h), None);
        assert_eq!(suggest("", app, &h), None);
    }

    #[test]
    fn next_word_stops_at_spaces_and_slashes() {
        assert_eq!(next_word(" run dev"), " run");
        assert_eq!(next_word("src/main.rs"), "src/");
        assert_eq!(next_word("dev"), "dev");
    }
}
