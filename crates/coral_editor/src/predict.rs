//! Guesses from history alone, no AI: the command you usually run next,
//! and the folder you mean by «ve al repo de enviared».

use std::collections::HashMap;

use crate::suggest::Past;

/// What usually follows `last`, if history agrees on it.
///
/// Looks at every earlier run of `last` (newest-first `history`) and what
/// came right after it. Runs in the same folder count double. Only a
/// follower seen at least twice and in at least half of the cases counts,
/// so a one-off never turns into a suggestion.
pub fn next_command(history: &[Past], last: &str, cwd: Option<&str>) -> Option<String> {
    let last = last.trim();
    if last.is_empty() {
        return None;
    }
    let mut votes: HashMap<&str, (u32, u32)> = HashMap::new();
    let mut total = 0u32;
    // history[i] is older than history[i - 1].
    for i in 1..history.len() {
        let (before, after) = (&history[i], &history[i - 1]);
        if before.command.trim() != last {
            continue;
        }
        let next = after.command.trim();
        if next == last || next.is_empty() || after.exit.is_some_and(|e| e != 0) {
            continue;
        }
        let same_dir = cwd.is_some() && before.cwd.as_deref() == cwd;
        let w = if same_dir { 2 } else { 1 };
        let e = votes.entry(next).or_default();
        e.0 += w;
        e.1 += 1;
        total += w;
    }
    let (cmd, (weight, seen)) = votes
        .into_iter()
        .max_by(|a, b| a.1.0.cmp(&b.1.0).then_with(|| b.0.cmp(a.0)))?;
    (seen >= 2 && weight * 2 >= total).then(|| cmd.to_owned())
}

const NAV_VERBS: &[&str] = &[
    "ve", "vé", "ir", "vamos", "voy", "llévame", "llevame", "lleva", "abre", "entra", "cambia",
    "salta", "muévete", "muevete", "cd", "go", "jump", "take", "open", "enter", "switch", "move",
];

const STOP: &[&str] = &[
    "a",
    "al",
    "la",
    "el",
    "los",
    "las",
    "de",
    "del",
    "en",
    "mi",
    "mis",
    "repo",
    "repositorio",
    "carpeta",
    "directorio",
    "proyecto",
    "to",
    "the",
    "folder",
    "dir",
    "my",
    "por",
    "favor",
    "que",
    "donde",
    "está",
    "esta",
    "me",
    "in",
    "into",
    "of",
    "repository",
    "directory",
    "project",
    "please",
    "where",
    "is",
];

/// The words of a «# ve al repo de X» request, or `None` if it is not one.
pub fn nav_keywords(ask: &str) -> Option<Vec<String>> {
    let lower = ask.trim().trim_start_matches('#').trim().to_lowercase();
    let mut words = lower
        .split(|c: char| c.is_whitespace() || c == ',' || c == '.')
        .filter(|w| !w.is_empty());
    let verb = words.next()?;
    if !NAV_VERBS.contains(&verb) {
        return None;
    }
    let keys: Vec<String> = words
        .filter(|w| !STOP.contains(w))
        .map(str::to_owned)
        .collect();
    (!keys.is_empty()).then_some(keys)
}

/// The folder from history that best matches `keys`, zoxide-style: every
/// word must be in the path, matches in the last part win, then the
/// folders you use most and most recently.
pub fn jump_target(keys: &[String], history: &[Past]) -> Option<String> {
    // Frecency: newer runs weigh more.
    let mut seen: HashMap<&str, f64> = HashMap::new();
    let n = history.len().max(1) as f64;
    for (i, p) in history.iter().enumerate() {
        if let Some(cwd) = p.cwd.as_deref() {
            *seen.entry(cwd).or_default() += 1.0 + (n - i as f64) / n;
        }
    }
    let norm = |s: &str| s.to_lowercase().replace(['-', '_', '.'], "");
    let keys: Vec<String> = keys.iter().map(|k| norm(k)).collect();
    seen.into_iter()
        .filter_map(|(dir, frecency)| {
            let path = norm(dir);
            if !keys.iter().all(|k| path.contains(k.as_str())) {
                return None;
            }
            let last = dir.rsplit('/').next().map(norm).unwrap_or_default();
            let in_last = keys.iter().filter(|k| last.contains(k.as_str())).count();
            // The folder named exactly after the words beats its children.
            let exact = keys.contains(&last);
            let score = in_last as f64 * 100.0 + f64::from(u8::from(exact)) * 50.0 + frecency;
            Some((dir, score))
        })
        .filter(|(dir, _)| std::path::Path::new(dir).is_dir())
        .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(a.0)))
        .map(|(d, _)| d.to_owned())
}

/// `cd` with quotes only when the path needs them.
pub fn cd_command(dir: &str) -> String {
    let home = dirs::home_dir().map(|h| h.to_string_lossy().into_owned());
    let shown = match home.as_deref().and_then(|h| dir.strip_prefix(h)) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => dir.to_owned(),
    };
    let safe = shown
        .chars()
        .all(|c| c.is_alphanumeric() || "/._-~+@".contains(c));
    if safe {
        format!("cd {shown}")
    } else if let Some(rest) = shown.strip_prefix("~/") {
        format!("cd ~/'{}'", rest.replace('\'', r"'\''"))
    } else {
        format!("cd '{}'", shown.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(cmd: &str, cwd: &str) -> Past {
        Past {
            command: cmd.into(),
            cwd: Some(cwd.into()),
            exit: Some(0),
        }
    }

    #[test]
    fn next_needs_a_habit_not_a_one_off() {
        // Newest first.
        let h = vec![
            p("git add .", "/app"),
            p("git push", "/app"),
            p("git commit -m b", "/app"),
            p("git add .", "/app"),
            p("git status", "/app"),
            p("git add .", "/app"),
            p("git push", "/app"),
            p("git commit -m a", "/app"),
            p("git add .", "/app"),
        ];
        // `git add .` was followed by commits twice and by status once.
        assert_eq!(next_command(&h, "git add .", Some("/app")), None);
        let h2 = vec![
            p("pnpm install", "/app"),
            p("pnpm dev", "/app"),
            p("pnpm install", "/app"),
            p("pnpm dev", "/app"),
            p("pnpm install", "/app"),
        ];
        assert_eq!(
            next_command(&h2, "pnpm install", Some("/app")),
            Some("pnpm dev".into())
        );
        // Seen once is not enough.
        assert_eq!(next_command(&h2[2..], "pnpm install", Some("/app")), None);
    }

    #[test]
    fn failures_do_not_count_as_what_comes_next() {
        let mut bad = p("npm test", "/app");
        bad.exit = Some(1);
        let h = vec![
            p("npm run build", "/app"),
            bad.clone(),
            p("npm run build", "/app"),
            bad,
            p("npm run build", "/app"),
        ];
        assert_eq!(next_command(&h, "npm run build", Some("/app")), None);
    }

    #[test]
    fn nav_requests_and_keywords() {
        assert_eq!(
            nav_keywords("# ve al repo de enviared"),
            Some(vec!["enviared".to_owned()])
        );
        assert_eq!(
            nav_keywords("#llévame a nexafirma web"),
            Some(vec!["nexafirma".to_owned(), "web".to_owned()])
        );
        assert_eq!(nav_keywords("# busca los ficheros .log"), None);
        assert_eq!(nav_keywords("# ve a la carpeta"), None);
        assert_eq!(
            nav_keywords("# take me to the enviared repository"),
            Some(vec!["enviared".to_owned()])
        );
        assert_eq!(nav_keywords("# find the .log files"), None);
    }

    #[test]
    fn jumps_to_the_best_folder_that_exists() {
        let root = std::env::temp_dir().join(format!("coral-jump-{}", std::process::id()));
        let a = root.join("enviared-web");
        let b = root.join("enviared-web/src/components");
        let c = root.join("old-enviared");
        for d in [&a, &b, &c] {
            std::fs::create_dir_all(d).unwrap();
        }
        let s = |d: &std::path::Path| d.to_string_lossy().into_owned();
        let h = vec![
            p("ls", &s(&b)),
            p("ls", &s(&b)),
            p("ls", &s(&a)),
            p("ls", &s(&c)),
            p("ls", "/gone/enviared"),
        ];
        let keys = |k: &[&str]| k.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(jump_target(&keys(&["enviared", "web"]), &h), Some(s(&a)));
        assert_eq!(jump_target(&keys(&["components"]), &h), Some(s(&b)));
        assert_eq!(jump_target(&keys(&["nada"]), &h), None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn cd_quotes_only_when_needed() {
        assert_eq!(cd_command("/tmp/a-b"), "cd /tmp/a-b");
        assert_eq!(cd_command("/tmp/Mis Cosas"), "cd '/tmp/Mis Cosas'");
        if let Some(h) = dirs::home_dir() {
            let h = h.to_string_lossy();
            assert_eq!(cd_command(&format!("{h}/GitHub/x")), "cd ~/GitHub/x");
            assert_eq!(cd_command(&format!("{h}/a b")), "cd ~/'a b'");
        }
    }
}
