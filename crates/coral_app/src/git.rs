//! The git branch of a folder, read from `.git/HEAD` without running git.

use std::path::{Path, PathBuf};

/// Branch name, or a short commit id when HEAD is detached.
pub fn branch(dir: &Path) -> Option<String> {
    let git = find_git_dir(dir)?;
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    let head = head.trim();
    if let Some(r) = head.strip_prefix("ref: ") {
        return Some(r.strip_prefix("refs/heads/").unwrap_or(r).to_owned());
    }
    (head.len() >= 7).then(|| head[..7].to_owned())
}

/// `.git` directory for `dir`, following worktree `.git` files.
fn find_git_dir(dir: &Path) -> Option<PathBuf> {
    for d in dir.ancestors() {
        let dot = d.join(".git");
        if dot.is_dir() {
            return Some(dot);
        }
        if dot.is_file() {
            let text = std::fs::read_to_string(&dot).ok()?;
            let target = text.trim().strip_prefix("gitdir: ")?;
            let p = Path::new(target);
            return Some(if p.is_absolute() {
                p.to_owned()
            } else {
                d.join(p)
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("coral-git-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn reads_branch_from_subfolder() {
        let d = tmp("branch");
        std::fs::create_dir_all(d.join(".git")).unwrap();
        std::fs::write(d.join(".git/HEAD"), "ref: refs/heads/feat/reportes\n").unwrap();
        std::fs::create_dir_all(d.join("src/deep")).unwrap();
        assert_eq!(
            branch(&d.join("src/deep")).as_deref(),
            Some("feat/reportes")
        );
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn detached_head_and_worktree_file() {
        let d = tmp("wt");
        let real = d.join("real-git");
        std::fs::create_dir_all(&real).unwrap();
        std::fs::write(real.join("HEAD"), "0123456789abcdef\n").unwrap();
        let wt = d.join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", real.display())).unwrap();
        assert_eq!(branch(&wt).as_deref(), Some("0123456"));
        std::fs::remove_dir_all(&d).ok();
    }

    #[test]
    fn no_repo() {
        assert_eq!(branch(Path::new("/")), None);
    }
}
