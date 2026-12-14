//! Loads Coral's zsh integration without touching the user's dotfiles.
//!
//! zsh reads `$ZDOTDIR/.zshenv` first. We point `ZDOTDIR` at our own folder;
//! our `.zshenv` puts the user's `ZDOTDIR` back, sources their `.zshenv`
//! and then our script, and zsh goes on to load their `.zprofile` and
//! `.zshrc` as usual.

use std::io;
use std::path::{Path, PathBuf};

use crate::SessionOptions;

const ZSHENV: &str = include_str!("../shell/zsh/.zshenv");
const ZSH_SCRIPT: &str = include_str!("../shell/zsh/coral-integration.zsh");

/// The shells we can integrate with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell {
    Zsh,
}

/// Which supported shell `program` is, by its file name.
pub fn detect(program: &str) -> Option<Shell> {
    let name = Path::new(program).file_name()?.to_str()?;
    match name.trim_start_matches('-') {
        "zsh" => Some(Shell::Zsh),
        _ => None,
    }
}

/// `~/Library/Caches/Coral/shell` on macOS.
pub fn default_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("Coral")
        .join("shell")
}

/// Writes a file only when its content changed, so running shells that are
/// reading it are left alone.
fn write_if_changed(path: &Path, content: &str) -> io::Result<()> {
    if std::fs::read_to_string(path).ok().as_deref() == Some(content) {
        return Ok(());
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, content)?;
    std::fs::rename(tmp, path)
}

/// Sets up `opts` so the shell loads the integration. Does nothing for
/// shells we do not support. `dir` is where the scripts are written.
pub fn apply(opts: &mut SessionOptions, dir: &Path) -> io::Result<bool> {
    let Some(Shell::Zsh) = detect(&opts.shell) else {
        return Ok(false);
    };
    let zdir = dir.join("zsh");
    std::fs::create_dir_all(&zdir)?;
    write_if_changed(&zdir.join(".zshenv"), ZSHENV)?;
    let script = zdir.join("coral-integration.zsh");
    write_if_changed(&script, ZSH_SCRIPT)?;

    // The user's ZDOTDIR: one already set in `opts.env`, else ours.
    let user = match opts.env.iter().position(|(k, _)| k == "ZDOTDIR") {
        Some(i) => Some(opts.env.remove(i).1),
        None => std::env::var_os("ZDOTDIR").map(|v| v.to_string_lossy().into_owned()),
    };
    if let Some(user) = user {
        opts.env.push(("CORAL_USER_ZDOTDIR".into(), user));
    }
    opts.env
        .push(("ZDOTDIR".into(), zdir.to_string_lossy().into_owned()));
    opts.env.push((
        "CORAL_INTEGRATION".into(),
        script.to_string_lossy().into_owned(),
    ));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_zsh_by_name() {
        assert_eq!(detect("/bin/zsh"), Some(Shell::Zsh));
        assert_eq!(detect("/opt/homebrew/bin/zsh"), Some(Shell::Zsh));
        assert_eq!(detect("-zsh"), Some(Shell::Zsh));
        assert_eq!(detect("/bin/bash"), None);
    }

    #[test]
    fn bash_is_left_alone() {
        let mut o = SessionOptions::new("/bin/bash", coral_theme::CORAL_DARK.terminal);
        let dir = std::env::temp_dir().join(format!("coral-si-{}", std::process::id()));
        assert!(!apply(&mut o, &dir).unwrap());
        assert!(o.env.is_empty());
    }
}
