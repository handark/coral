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
///
/// A past `cd` only counts if its folder exists from here, like fish and
/// Warp; with none left, the folders that do exist are suggested.
pub fn suggest(typed: &str, cwd: &Path, history: &[Past]) -> Option<String> {
    if typed.trim().is_empty() || typed.contains('\n') {
        return None;
    }
    let here_str = cwd.to_str();
    // Checking folders touches the disk, so only the newest matches count.
    let fitting: Vec<&Past> = history
        .iter()
        .filter(|p| p.command.starts_with(typed) && p.command.len() > typed.len())
        .take(200)
        .filter(|p| folders_exist(&p.command, cwd))
        .collect();
    let ok = |p: &&&Past| p.exit.is_none_or(|e| e == 0);
    let here = |p: &&&Past| here_str.is_some() && p.cwd.as_deref() == here_str;
    let h = || fitting.iter();
    h().find(|p| here(p) && ok(p))
        .or_else(|| h().find(ok))
        .or_else(|| h().next())
        .map(|p| p.command.clone())
        .or_else(|| folder_suggestion(typed, cwd))
}

/// Commands whose first argument is a folder to move into.
fn changes_dir(word: &str) -> bool {
    matches!(word, "cd" | "pushd")
}

/// Every `cd` in `command` goes to a folder that exists, following earlier
/// `cd`s in the same line (`cd a && cd b`).
/// For a shell on another machine: the newest command that worked and
/// starts with what is typed. Folders cannot be checked from here.
pub fn suggest_plain(typed: &str, history: &[Past]) -> Option<String> {
    if typed.trim().is_empty() || typed.contains('\n') {
        return None;
    }
    history
        .iter()
        .filter(|p| p.command.starts_with(typed) && p.command.len() > typed.len())
        .find(|p| p.exit.is_none_or(|e| e == 0))
        .map(|p| p.command.clone())
}

fn folders_exist(command: &str, cwd: &Path) -> bool {
    let mut dir = cwd.to_path_buf();
    for part in command.split(['&', '|', ';']) {
        let mut words = part.split_whitespace();
        if !words.next().is_some_and(changes_dir) {
            continue;
        }
        let Some(arg) = words.next() else {
            dir = dirs::home_dir().unwrap_or(dir);
            continue;
        };
        // Variables, quotes, globs and `cd -` can't be checked here.
        if arg == "-" || arg.starts_with('-') || arg.contains(['$', '`', '*', '"', '\'', '\\']) {
            return true;
        }
        let target = dir.join(crate::lex::expand_tilde(arg));
        if !target.is_dir() {
            return false;
        }
        dir = target;
    }
    true
}

/// `cd ne` → the first folder here whose name starts with `ne`.
fn folder_suggestion(typed: &str, cwd: &Path) -> Option<String> {
    let mut words = typed.split_whitespace();
    if !words.next().is_some_and(changes_dir) {
        return None;
    }
    let arg = words.next()?;
    if words.next().is_some()
        || typed.ends_with(char::is_whitespace)
        || arg.contains(['$', '`', '*', '"', '\'', '\\'])
    {
        return None;
    }
    let (base, name) = match arg.rfind('/') {
        Some(i) => (&arg[..=i], &arg[i + 1..]),
        None => ("", arg),
    };
    let dir = cwd.join(crate::lex::expand_tilde(base));
    let mut found: Vec<String> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.starts_with(name) && n.len() > name.len())
        .filter(|n| name.starts_with('.') || !n.starts_with('.'))
        .filter(|n| !n.contains(char::is_whitespace))
        .collect();
    found.sort();
    let first = found.into_iter().next()?;
    Some(format!("{typed}{}/", &first[name.len()..]))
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
    fn plain_suggestion_skips_failures_and_folders() {
        let h = vec![
            past("git push --force", "/a", 1),
            past("git pull", "/nowhere/at/all", 0),
        ];
        assert_eq!(suggest_plain("git p", &h).as_deref(), Some("git pull"));
        assert_eq!(suggest_plain("", &h), None);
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
        assert_eq!(suggest("npm r", app, &h).as_deref(), Some("npm run test"));
        assert_eq!(
            suggest("npm run b", app, &h).as_deref(),
            Some("npm run build")
        );
        assert_eq!(
            suggest("npm r", Path::new("/x"), &h).as_deref(),
            Some("npm run dev")
        );
        assert_eq!(suggest("npm install", app, &h), None);
        assert_eq!(suggest("", app, &h), None);
    }

    #[test]
    fn cd_only_suggests_folders_that_exist_from_here() {
        let root = std::env::temp_dir().join(format!("coral-sug-{}", std::process::id()));
        let proj = root.join("nexafirma");
        std::fs::create_dir_all(proj.join("nexafirma-node-api")).unwrap();
        std::fs::create_dir_all(proj.join("nexafirma-web")).unwrap();
        std::fs::create_dir_all(proj.join(".git")).unwrap();
        let h = vec![
            past(
                "cd nexafirma/nexafirma-node-api/",
                root.to_str().unwrap(),
                0,
            ),
            past("cd mensajerodigital-web", "/elsewhere", 0),
            past("cd nexafirma-web && ls", "/elsewhere", 0),
        ];
        // From inside nexafirma the old `cd nexafirma/...` doesn't exist.
        assert_eq!(
            suggest("cd ne", &proj, &h).as_deref(),
            Some("cd nexafirma-web && ls")
        );
        assert_eq!(
            suggest("cd ne", &root, &h).as_deref(),
            Some("cd nexafirma/nexafirma-node-api/")
        );
        // Nothing in history fits: real folders, never hidden ones.
        assert_eq!(suggest("cd me", &proj, &h), None);
        assert_eq!(
            suggest("cd nexafirma-n", &proj, &[]).as_deref(),
            Some("cd nexafirma-node-api/")
        );
        assert_eq!(suggest("cd ", &proj, &[]), None);
        assert_eq!(suggest("cd .g", &proj, &[]).as_deref(), Some("cd .git/"));
        assert_eq!(
            suggest("cd nexafirma/nexafirma-w", &root, &[]).as_deref(),
            Some("cd nexafirma/nexafirma-web/")
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn next_word_stops_at_spaces_and_slashes() {
        assert_eq!(next_word(" run dev"), " run");
        assert_eq!(next_word("src/main.rs"), "src/");
        assert_eq!(next_word("dev"), "dev");
    }
}
