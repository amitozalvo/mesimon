//! Losing a UNIX socket's name does not close its listening descriptor.
//! Only an exhaustive negative inspection permits a replacement.
use anyhow::{ensure, Context, Result};
use std::path::Path;

pub fn owners(path: &Path) -> Result<Vec<i32>> {
    ensure!(path.is_absolute(), "relative listener path");
    complete_search(|| platform::owners(path)).context("inspect UNIX listeners")
}

// On macOS a process can change credentials or disappear between the
// same-UID list and its fd read. Never skip that PID or reuse a partial
// result. Allow one short retry of the entire inventory.
fn complete_search(mut scan: impl FnMut() -> Result<Vec<i32>>) -> Result<Vec<i32>> {
    match scan() {
        Err(e)
            if e.downcast_ref::<std::io::Error>().is_some_and(|e| {
                matches!(
                    e.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::Interrupted
                )
            }) =>
        {
            std::thread::sleep(std::time::Duration::from_millis(20));
            crate::opening::check()?;
            scan()
        }
        other => other,
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::ffi::CString;
    use std::io;
    use std::mem::{size_of, size_of_val};
    use std::os::unix::ffi::OsStrExt;

    extern "C" {
        fn mesimon_listener(pid: i32, fd: i32, path: *const libc::c_char) -> i32;
    }

    // Both libproc calls return a byte count. A full buffer is a partial
    // answer, even if it was sized from a successful earlier call.
    fn list<T: Copy>(
        blank: T,
        mut read: impl FnMut(*mut libc::c_void, i32) -> i32,
    ) -> Result<Vec<T>> {
        let mut rows = vec![blank; 512];
        loop {
            let size = size_of_val(rows.as_slice()) as i32;
            // proc_pidinfo returns zero both for no descriptors and on error.
            // SAFETY: __error is the calling thread's errno.
            unsafe {
                *libc::__error() = 0;
            }
            let bytes = read(rows.as_mut_ptr().cast(), size);
            if bytes <= 0 {
                let e = io::Error::last_os_error();
                if matches!(e.raw_os_error(), Some(0 | libc::ESRCH)) {
                    return Ok(Vec::new());
                }
                return Err(e.into());
            }
            ensure!((bytes as usize).is_multiple_of(size_of::<T>()), "partial process row");
            let n = bytes as usize / size_of::<T>();
            if n + 1 < rows.len() {
                rows.truncate(n);
                return Ok(rows);
            }
            ensure!(rows.len() < 1 << 20, "process list overflow");
            rows.resize(rows.len() * 2, blank);
        }
    }

    pub fn owners(path: &Path) -> Result<Vec<i32>> {
        const PROC_UID_ONLY: u32 = 4;
        let path = CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: list passes aligned writable storage of the specified size.
        let pids = list(0i32, |buf, len| unsafe {
            libc::proc_listpids(PROC_UID_ONLY, libc::getuid(), buf, len)
        })?;
        ensure!(!pids.is_empty(), "unavailable process list");
        let mut owners = Vec::new();
        for pid in pids {
            crate::opening::check()?;
            let blank = libc::proc_fdinfo { proc_fd: 0, proc_fdtype: 0 };
            let fds = list(blank, |buf, len| unsafe {
                libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, buf, len)
            })
            .with_context(|| format!("read descriptors of {pid}"))?;
            for fd in fds {
                if fd.proc_fdtype != libc::PROX_FDTYPE_SOCKET as u32 {
                    continue;
                }
                // SAFETY: path is NUL-terminated and lives through this call.
                match unsafe { mesimon_listener(pid, fd.proc_fd, path.as_ptr()) } {
                    1 => {
                        owners.push(pid);
                        break;
                    }
                    0 => {}
                    e => {
                        return Err(io::Error::from_raw_os_error(-e))
                            .with_context(|| format!("read socket of {pid}"))
                    }
                }
            }
        }
        Ok(owners)
    }
}

// /proc/net/unix pads small inodes to width five. Consume just the seven
// fixed columns, then compare the entire remaining absolute path as bytes.
#[cfg(any(target_os = "linux", test))]
fn listening_inode(mut row: &[u8], path: &Path) -> Result<Option<u64>> {
    let mut field = || {
        row = row.trim_ascii_start();
        let end = row.iter().position(u8::is_ascii_whitespace).unwrap_or(row.len());
        let (value, rest) = row.split_at(end);
        row = rest;
        value
    };
    // Num, RefCount, Protocol, Flags, Type, St, Inode
    let [_, _, _, flags, kind, state, inode] = std::array::from_fn(|_| field());
    if flags == b"00010000"
        && kind == b"0001"
        && state == b"01"
        && row.trim_ascii_start() == path.as_os_str().as_encoded_bytes()
    {
        return Ok(Some(std::str::from_utf8(inode)?.parse()?));
    }
    Ok(None)
}

#[test]
fn linux_listener_inodes_preserve_the_path_after_padding() {
    let path = Path::new("/tmp/mesimon-501/board/tmux.sock");
    let padded =
        b"00000000: 00000002 00000000 00010000 0001 01  4146 /tmp/mesimon-501/board/tmux.sock";
    assert_eq!(listening_inode(padded, path).unwrap(), Some(4146));
    let ordinary =
        b"00000000: 00000002 00000000 00010000 0001 01 123456 /tmp/mesimon-501/board/tmux.sock";
    assert_eq!(listening_inode(ordinary, path).unwrap(), Some(123456));
    let spaced = b"00000000: 00000002 00000000 00010000 0001 01  4146 /tmp/a  b/tmux.sock";
    assert_eq!(listening_inode(spaced, Path::new("/tmp/a  b/tmux.sock")).unwrap(), Some(4146));
    assert_eq!(listening_inode(spaced, Path::new("/tmp/a b/tmux.sock")).unwrap(), None);
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::fs;
    use std::io::ErrorKind;
    use std::os::unix::fs::MetadataExt;

    pub fn owners(path: &Path) -> Result<Vec<i32>> {
        // The socket table retains the bound name after unlink/rename. Its
        // inode is the socket object's, not the directory entry's.
        let mut sockets = Vec::new();
        for line in fs::read("/proc/net/unix")?.split(|&c| c == b'\n').skip(1) {
            if line.is_empty() {
                continue;
            }
            if let Some(ino) = listening_inode(line, path)? {
                sockets.push(format!("socket:[{ino}]"));
            }
        }
        if sockets.is_empty() {
            return Ok(Vec::new());
        }
        let mut owners = Vec::new();
        for entry in fs::read_dir("/proc")? {
            crate::opening::check()?;
            let entry = entry?;
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else { continue };
            let inspect = || -> std::io::Result<bool> {
                if entry.metadata()?.uid() != unsafe { libc::getuid() } {
                    return Ok(false);
                }
                for fd in fs::read_dir(entry.path().join("fd"))? {
                    match fs::read_link(fd?.path()) {
                        Ok(target) if sockets.iter().any(|s| target == Path::new(s)) => {
                            return Ok(true)
                        }
                        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
                        _ => {}
                    }
                }
                Ok(false)
            };
            match inspect() {
                Ok(true) => owners.push(pid),
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        ensure!(owners.len() == sockets.len(), "listener owner unknown");
        Ok(owners)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    use super::*;
    pub fn owners(_: &Path) -> Result<Vec<i32>> {
        anyhow::bail!("listener inspection unavailable")
    }
}

/// Why a socket probe could not be made: a path no `sockaddr_un` holds,
/// or the socket or its nonblocking flag refused.
#[derive(Debug)]
pub enum ProbeFail {
    Path,
    Socket(std::io::Error),
    NonBlock(std::io::Error),
}

/// A nonblocking connect to the Unix socket at `path`, sending nothing: the
/// inner result is the connect's, so a full accept backlog is never waited
/// on. Shared by the private server and Codex liveness checks.
pub fn connect_probe(path: &Path) -> std::result::Result<std::io::Result<()>, ProbeFail> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.contains(&0) || bytes.len() >= address.sun_path.len() {
        return Err(ProbeFail::Path);
    }
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    #[cfg(target_os = "macos")]
    {
        address.sun_len = std::mem::size_of_val(&address) as u8;
    }
    for (target, source) in address.sun_path.iter_mut().zip(bytes) {
        *target = *source as libc::c_char;
    }
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if fd < 0 {
        return Err(ProbeFail::Socket(std::io::Error::last_os_error()));
    }
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
        return Err(ProbeFail::NonBlock(std::io::Error::last_os_error()));
    }
    let result = unsafe {
        libc::connect(
            fd.as_raw_fd(),
            (&address as *const libc::sockaddr_un).cast(),
            std::mem::size_of_val(&address) as libc::socklen_t,
        )
    };
    Ok(if result == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) })
}

#[test]
fn a_denied_inventory_needs_a_complete_new_read() {
    let denied =
        || anyhow::Error::new(std::io::Error::from_raw_os_error(libc::EPERM)).context("fd read");
    let mut first = true;
    let owners =
        complete_search(|| if std::mem::take(&mut first) { Err(denied()) } else { Ok(vec![42]) })
            .unwrap();
    assert_eq!(owners, vec![42]);
    let mut attempts = 0;
    assert!(complete_search(|| {
        attempts += 1;
        Err(denied())
    })
    .is_err());
    assert_eq!(attempts, 2);
}
