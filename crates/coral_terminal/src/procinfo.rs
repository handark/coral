//! What the terminal is running right now: the foreground process and its
//! working directory, read from the kernel (no shell integration needed).

use std::ffi::CStr;
use std::os::fd::RawFd;
use std::path::PathBuf;

/// The foreground job of a terminal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProcessInfo {
    /// Process name, such as `zsh`, `vim` or `node`.
    pub name: String,
    pub cwd: Option<PathBuf>,
}

/// Foreground process group of the PTY whose master is `fd`.
pub fn foreground(fd: RawFd) -> Option<ProcessInfo> {
    // SAFETY: tcgetpgrp only reads the fd; a stale fd returns -1.
    let pgid = unsafe { libc::tcgetpgrp(fd) };
    (pgid > 0).then(|| of_pid(pgid))
}

/// Name and working directory of `pid`.
pub fn of_pid(pid: libc::pid_t) -> ProcessInfo {
    ProcessInfo {
        name: name(pid).unwrap_or_default(),
        cwd: cwd(pid),
    }
}

#[cfg(target_os = "macos")]
fn name(pid: libc::pid_t) -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: the buffer is valid for its full length.
    let n = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (n > 0).then(|| String::from_utf8_lossy(&buf[..n as usize]).into_owned())
}

#[cfg(target_os = "macos")]
fn cwd(pid: libc::pid_t) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut info = std::mem::MaybeUninit::<libc::proc_vnodepathinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    // SAFETY: the out-pointer is valid for `size` bytes.
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if n != size {
        return None;
    }
    // SAFETY: the kernel filled the struct.
    let info = unsafe { info.assume_init() };
    let raw = &info.pvi_cdir.vip_path;
    // SAFETY: vip_path is a NUL-terminated C string inside a fixed buffer.
    let path = unsafe { CStr::from_ptr(raw.as_ptr().cast()) };
    let bytes = path.to_bytes();
    (!bytes.is_empty()).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
}

#[cfg(not(target_os = "macos"))]
fn name(pid: libc::pid_t) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .ok()
        .map(|s| s.trim().to_owned())
}

#[cfg(not(target_os = "macos"))]
fn cwd(pid: libc::pid_t) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

/// `/Users/ana/src/app` → `~/src/app`, for display.
pub fn tildify(path: &std::path::Path) -> String {
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return if rest.as_os_str().is_empty() {
            "~".into()
        } else {
            format!("~/{}", rest.display())
        };
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_own_process() {
        let me = of_pid(std::process::id() as libc::pid_t);
        assert!(!me.name.is_empty());
        assert_eq!(me.cwd, std::env::current_dir().ok());
    }

    #[test]
    fn tildify_home() {
        let home = PathBuf::from(std::env::var("HOME").unwrap());
        assert_eq!(tildify(&home), "~");
        assert_eq!(tildify(&home.join("src/app")), "~/src/app");
        assert_eq!(tildify(std::path::Path::new("/tmp")), "/tmp");
    }
}
