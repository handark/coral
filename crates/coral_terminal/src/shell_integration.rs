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
const BASH_SCRIPT: &str = include_str!("../shell/bash/coral-integration.bash");
const BASH_RC: &str = include_str!("../shell/bash/rc.bash");
const SSH_BOOTSTRAP: &str = include_str!("../shell/ssh/bootstrap.sh");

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
    write_if_changed(&zdir.join("ssh-bootstrap.sh"), &ssh_command())?;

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

/// What the zsh `ssh` wrapper sends as the remote command. The remote login
/// shell may be anything (even fish), so it only runs `sh -c '<script>'`;
/// the scripts go inside in base64, which has no quotes to escape.
pub fn ssh_command() -> String {
    let script = SSH_BOOTSTRAP
        .replace("@ZSHENV@", &base64(ZSHENV.as_bytes()))
        .replace("@ZSH@", &base64(ZSH_SCRIPT.as_bytes()))
        .replace("@BASH@", &base64(BASH_SCRIPT.as_bytes()))
        .replace("@RC@", &base64(BASH_RC.as_bytes()));
    debug_assert!(
        !script.contains('\''),
        "bootstrap must not hold single quotes"
    );
    format!("exec sh -c '{script}'")
}

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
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
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn ssh_command_is_one_quoted_sh_script() {
        let cmd = ssh_command();
        assert!(cmd.starts_with("exec sh -c '") && cmd.ends_with('\''));
        assert_eq!(cmd.matches('\'').count(), 2);
        assert!(!cmd.contains('@'), "every payload was filled in");
    }

    #[test]
    fn bash_is_left_alone() {
        let mut o = SessionOptions::new("/bin/bash", coral_theme::CORAL_DARK.terminal);
        let dir = std::env::temp_dir().join(format!("coral-si-{}", std::process::id()));
        assert!(!apply(&mut o, &dir).unwrap());
        assert!(o.env.is_empty());
    }
}
