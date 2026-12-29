//! Losing a UNIX socket's name does not close its listening descriptor.
//! Only an exhaustive negative inspection permits a replacement.
use anyhow::{ensure, Context, Result};
use std::path::Path;

pub fn owners(path: &Path) -> Result<Vec<i32>> {
    ensure!(path.is_absolute(), "relative listener path");
    platform::owners(path).context("inspect UNIX listeners")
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
            ensure!(bytes as usize % size_of::<T>() == 0, "partial process row");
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
            let mut fields = line.splitn(8, |c| *c == b' ');
            let flags = fields.nth(3);
            let kind = fields.next();
            let state = fields.next();
            let inode = fields.next();
            if fields.next() == Some(path.as_os_str().as_encoded_bytes())
                && flags == Some(b"00010000")
                && kind == Some(b"0001")
                && state == Some(b"01")
            {
                let ino = std::str::from_utf8(inode.unwrap())?.parse::<u64>()?;
                sockets.push(format!("socket:[{ino}]"));
            }
        }
        if sockets.is_empty() {
            return Ok(Vec::new());
        }
        let mut owners = Vec::new();
        for entry in fs::read_dir("/proc")? {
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
