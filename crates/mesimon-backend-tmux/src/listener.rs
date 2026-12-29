//! Losing a UNIX socket's name does not close its listening descriptor.
//! Only an exhaustive negative inspection permits a replacement.
use anyhow::{ensure, Context, Result};
use std::path::Path;
use std::sync::atomic::{AtomicI32, Ordering};

static TEST_LISTENER_PID: AtomicI32 = AtomicI32::new(0);

#[doc(hidden)]
pub struct TestListenerPidGuard(i32);

impl Drop for TestListenerPidGuard {
    fn drop(&mut self) {
        TEST_LISTENER_PID.store(self.0, Ordering::Relaxed);
    }
}

/// Allow one synthetic test listener PID (unit/e2e fixtures that bind an
/// unlinked `UnixListener` in the test runner instead of launching `tmux`)
/// without opening production scans to non-tmux processes.
#[doc(hidden)]
pub fn allow_test_listener_pid(pid: i32) -> TestListenerPidGuard {
    TestListenerPidGuard(TEST_LISTENER_PID.swap(pid, Ordering::Relaxed))
}

#[cfg(target_os = "macos")]
fn allowed_test_pid() -> Option<i32> {
    let direct = TEST_LISTENER_PID.load(Ordering::Relaxed);
    if direct > 0 {
        return Some(direct);
    }
    std::env::var("MESIMON_TEST_LISTENER_PID")
        .ok()
        .and_then(|s| s.parse::<i32>().ok())
        .filter(|&pid| pid > 0)
}

pub fn owners(path: &Path) -> Result<Vec<i32>> {
    ensure!(path.is_absolute(), "relative listener path");
    complete_search(|| platform::owners(path)).context("inspect UNIX listeners")
}

pub fn pid_owns(pid: i32, path: &Path) -> Result<bool> {
    ensure!(path.is_absolute(), "relative listener path");
    complete_search(|| platform::pid_owns(pid, path)).context("inspect UNIX listener PID")
}

// On macOS a process can change credentials or disappear between the
// same-UID list and its fd read. Never skip that PID or reuse a partial
// result. Allow one short retry of the entire inventory.
fn complete_search<T>(mut scan: impl FnMut() -> Result<T>) -> Result<T> {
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
    use std::collections::HashSet;
    use std::ffi::CString;
    use std::io;
    use std::mem::{size_of, size_of_val, MaybeUninit};
    use std::os::unix::ffi::OsStrExt;

    // <sys/proc_info.h>: set once exec_activate_image completes (after closeexec_locked).
    const PROC_FLAG_EXEC: u32 = 0x4000;
    const PATH_INFO_MAX: usize = 4096;

    extern "C" {
        fn mesimon_listener(pid: i32, fd: i32, path: *const libc::c_char) -> i32;
        fn proc_pidpath(pid: i32, buffer: *mut libc::c_void, buffersize: u32) -> i32;
    }

    fn c_str_bytes(buf: &[libc::c_char]) -> &[u8] {
        // SAFETY: c_char and u8 have identical layout for initialized bytes.
        let bytes: &[u8] = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast(), buf.len()) };
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        &bytes[..end]
    }

    pub(super) fn allowed_tmux_names() -> Vec<Vec<u8>> {
        let mut names = vec![b"tmux".to_vec(), crate::BUNDLED_TMUX.as_bytes().to_vec()];
        if let Some(override_bin) = std::env::var_os("MESIMON_TMUX_BIN") {
            let p = std::path::PathBuf::from(override_bin);
            if let Some(name) = p.file_name() {
                let bytes = name.as_bytes().to_vec();
                if !bytes.is_empty() && !names.contains(&bytes) {
                    names.push(bytes);
                }
            }
            if let Ok(canon) = std::fs::canonicalize(&p) {
                if let Some(name) = canon.file_name() {
                    let bytes = name.as_bytes().to_vec();
                    if !bytes.is_empty() && !names.contains(&bytes) {
                        names.push(bytes);
                    }
                }
            }
        }
        names
    }

    pub(super) fn is_tmux_name(name: &[u8], allowed: &[Vec<u8>]) -> bool {
        !name.is_empty() && allowed.iter().any(|candidate| candidate.as_slice() == name)
    }

    fn exec_basename(pid: i32, info: &libc::proc_bsdinfo) -> Vec<u8> {
        let mut buf = [0u8; PATH_INFO_MAX];
        // SAFETY: buf is writable for PATH_INFO_MAX bytes.
        let n = unsafe { proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
        if n > 0 {
            let slice = &buf[..(n as usize).min(buf.len())];
            let base = slice.rsplit(|&b| b == b'/').next().unwrap_or(slice);
            if !base.is_empty() {
                return base.to_vec();
            }
        }
        // When a running tmux binary's keg/file is unlinked on disk during an
        // upgrade, proc_pidpath returns 0 while proc_bsdinfo retains pbi_name/pbi_comm.
        let name = c_str_bytes(&info.pbi_name);
        if !name.is_empty() {
            return name.to_vec();
        }
        c_str_bytes(&info.pbi_comm).to_vec()
    }

    fn bsd_info(pid: i32) -> Result<Option<libc::proc_bsdinfo>> {
        if pid <= 0 {
            return Ok(None);
        }
        let mut info = MaybeUninit::<libc::proc_bsdinfo>::zeroed();
        let size = size_of::<libc::proc_bsdinfo>() as i32;
        // SAFETY: __error is the calling thread's errno; info is writable for size bytes.
        unsafe {
            *libc::__error() = 0;
        }
        let read = unsafe {
            libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size)
        };
        if read <= 0 {
            let e = io::Error::last_os_error();
            if matches!(e.raw_os_error(), Some(0 | libc::ESRCH)) {
                return Ok(None);
            }
            return Err(e).with_context(|| format!("inspect process {pid}"));
        }
        ensure!(read == size, "partial process record for {pid}");
        // SAFETY: proc_pidinfo wrote all size bytes.
        let info = unsafe { info.assume_init() };
        if info.pbi_status == libc::SZOMB {
            return Ok(None);
        }
        Ok(Some(info))
    }

    pub(super) fn pid_has_listener(pid: i32, path: &CString) -> Result<bool> {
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
                1 => return Ok(true),
                0 => {}
                e => {
                    return Err(io::Error::from_raw_os_error(-e))
                        .with_context(|| format!("read socket of {pid}"))
                }
            }
        }
        Ok(false)
    }

    pub fn pid_owns(pid: i32, path: &Path) -> Result<bool> {
        if bsd_info(pid)?.is_none() {
            return Ok(false);
        }
        let path = CString::new(path.as_os_str().as_bytes())?;
        pid_has_listener(pid, &path)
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
        let allowed = allowed_tmux_names();
        let test_pid = allowed_test_pid();
        let mut owners = Vec::new();
        let mut scanned = HashSet::with_capacity(pids.len());
        let mut deferred = Vec::new();
        for &pid in &pids {
            crate::opening::check()?;
            let Some(info) = bsd_info(pid)? else { continue };
            // Never inspect sockets of unrelated processes on macOS: any
            // concurrent close(fd) — even in an already-exec'd child holding
            // an inherited copy — while PROC_PIDFDSOCKETINFO holds f_iocount > 1
            // triggers XNU's soo_drain() and permanently sets SS_DRAINING on
            // the shared struct socket (T-2185). Restrict strictly to tmux
            // server binaries (plus an explicit single-PID test fixture seam).
            let explicit_test = test_pid == Some(pid);
            if !explicit_test && !is_tmux_name(&exec_basename(pid, &info), &allowed) {
                continue;
            }
            // Also skip tmux's own embryonic pre-exec pane forks while their
            // same-UID parent (> 1) is in this inventory and alive; once a
            // pane child execs a shell/agent, exec_basename excludes it above.
            if !explicit_test && info.pbi_flags & PROC_FLAG_EXEC == 0 {
                if let Ok(ppid) = i32::try_from(info.pbi_ppid) {
                    if ppid > 1
                        && ppid != pid
                        && pids.contains(&ppid)
                        && unsafe { libc::kill(ppid, 0) } == 0
                    {
                        deferred.push((pid, ppid));
                        continue;
                    }
                }
            }
            if pid_has_listener(pid, &path)? {
                owners.push(pid);
            }
            scanned.insert(pid);
        }
        for (pid, ppid) in deferred {
            crate::opening::check()?;
            let Some(info) = bsd_info(pid)? else { continue };
            if !is_tmux_name(&exec_basename(pid, &info), &allowed) {
                continue;
            }
            if info.pbi_flags & PROC_FLAG_EXEC == 0
                && i32::try_from(info.pbi_ppid).ok() == Some(ppid)
                && scanned.contains(&ppid)
                && bsd_info(ppid)?.is_some()
                && unsafe { libc::kill(ppid, 0) } == 0
            {
                continue;
            }
            if pid_has_listener(pid, &path)? {
                owners.push(pid);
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
    use std::path::PathBuf;

    fn listening_targets(path: &Path) -> Result<Vec<String>> {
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
        Ok(sockets)
    }

    fn dir_owns(proc_dir: &Path, sockets: &[String]) -> std::io::Result<bool> {
        if fs::metadata(proc_dir)?.uid() != unsafe { libc::getuid() } {
            return Ok(false);
        }
        for fd in fs::read_dir(proc_dir.join("fd"))? {
            match fs::read_link(fd?.path()) {
                Ok(target) if sockets.iter().any(|s| target == Path::new(s)) => return Ok(true),
                Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(false)
    }

    pub fn pid_owns(pid: i32, path: &Path) -> Result<bool> {
        if pid <= 0 {
            return Ok(false);
        }
        let sockets = listening_targets(path)?;
        if sockets.is_empty() {
            return Ok(false);
        }
        crate::opening::check()?;
        let proc_dir = PathBuf::from(format!("/proc/{pid}"));
        match dir_owns(&proc_dir, &sockets) {
            Ok(found) => Ok(found),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    pub fn owners(path: &Path) -> Result<Vec<i32>> {
        let sockets = listening_targets(path)?;
        if sockets.is_empty() {
            return Ok(Vec::new());
        }
        let mut owners = Vec::new();
        for entry in fs::read_dir("/proc")? {
            crate::opening::check()?;
            let entry = entry?;
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else { continue };
            match dir_owns(&entry.path(), &sockets) {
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
    pub fn pid_owns(_: i32, _: &Path) -> Result<bool> {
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
    let _ = set_clofork(&fd);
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
    assert!(complete_search::<Vec<i32>>(|| {
        attempts += 1;
        Err(denied())
    })
    .is_err());
    assert_eq!(attempts, 2);
}

/// Mark `fd` close-on-exec and close-on-fork on macOS so `fork1()`/`fdcopy()`
/// in `posix_spawn` and `fork` never copies a live socket into an embryonic
/// child where a concurrent `PROC_PIDFDSOCKETINFO` scan (including external
/// `lsof`) could race `closeexec_locked()` into setting `SS_DRAINING` (T-2185).
#[cfg(target_os = "macos")]
pub fn set_clofork(fd: &impl std::os::fd::AsFd) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    const FD_CLOFORK: libc::c_int = 2;
    let raw = fd.as_fd().as_raw_fd();
    // SAFETY: F_GETFD and F_SETFD operate only on descriptor flags of a valid borrowed fd.
    let flags = unsafe { libc::fcntl(raw, libc::F_GETFD) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let wanted = flags | libc::FD_CLOEXEC | FD_CLOFORK;
    if flags == wanted || unsafe { libc::fcntl(raw, libc::F_SETFD, wanted) } == 0 {
        return Ok(());
    }
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::EINVAL) {
        let cloexec = flags | libc::FD_CLOEXEC;
        if flags == cloexec || unsafe { libc::fcntl(raw, libc::F_SETFD, cloexec) } == 0 {
            return Ok(());
        }
        return Err(std::io::Error::last_os_error());
    }
    Err(err)
}

#[cfg(not(target_os = "macos"))]
pub fn set_clofork(_fd: &impl std::os::fd::AsFd) -> std::io::Result<()> {
    Ok(())
}

/// Duplicate `stream` with `FD_CLOFORK` set atomically from creation via
/// `F_DUPFD_CLOFORK` on macOS, then add `FD_CLOEXEC` so in-place `exec` also
/// closes it (T-2185). Falls back to `F_DUPFD_CLOEXEC` if the kernel predates
/// `F_DUPFD_CLOFORK`.
#[cfg(target_os = "macos")]
pub fn try_clone_clofork(
    stream: &std::os::unix::net::UnixStream,
) -> std::io::Result<std::os::unix::net::UnixStream> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    const F_DUPFD_CLOFORK: libc::c_int = 115;
    // SAFETY: F_DUPFD_CLOFORK returns a new owned fd >= 0 or -1 with errno set.
    let dup = unsafe { libc::fcntl(stream.as_raw_fd(), F_DUPFD_CLOFORK, 0) };
    if dup >= 0 {
        let owned = unsafe { OwnedFd::from_raw_fd(dup) };
        set_clofork(&owned)?;
        return Ok(owned.into());
    }
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::EINVAL) {
        let cloned = stream.try_clone()?;
        set_clofork(&cloned)?;
        return Ok(cloned);
    }
    Err(err)
}

#[cfg(not(target_os = "macos"))]
pub fn try_clone_clofork(
    stream: &std::os::unix::net::UnixStream,
) -> std::io::Result<std::os::unix::net::UnixStream> {
    stream.try_clone()
}

#[cfg(all(test, target_os = "macos"))]
mod macos_clofork_tests {
    use super::*;
    use std::ffi::CString;
    use std::io::{ErrorKind, Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    const CHILD_FD_ENV: &str = "MESIMON_DRAIN2_CHILD_FD";
    const READY_FD_ENV: &str = "MESIMON_DRAIN2_READY_FD";
    const CHECK_CLOFORK_FD_ENV: &str = "MESIMON_CHECK_CLOFORK_FD";
    const TEST_NAME: &str =
        "listener::macos_clofork_tests::ss_draining_fail_before_and_two_prong_fix_after";

    /// Spawn an already-`exec`'d non-tmux child process that holds an inherited
    /// copy of `shared_sock` and loops `dup(fd)` + `close(d)` until killed
    /// (`drain2` pattern), returning only once the child is post-`exec` and
    /// inside its close loop.
    fn spawn_dup_close_child(shared_sock: &UnixStream) -> Child {
        let leaked_raw = unsafe { libc::dup(shared_sock.as_raw_fd()) };
        assert!(leaked_raw >= 0, "dup shared_sock");
        // SAFETY: leaked_raw is a fresh owned descriptor; F_SETFD(0) keeps it across fork+exec.
        let leaked = unsafe { OwnedFd::from_raw_fd(leaked_raw) };
        assert_eq!(unsafe { libc::fcntl(leaked.as_raw_fd(), libc::F_SETFD, 0) }, 0);

        let mut pipe_fds = [0i32; 2];
        assert_eq!(unsafe { libc::pipe(pipe_fds.as_mut_ptr()) }, 0, "pipe");
        let mut ready_rx = unsafe { std::fs::File::from_raw_fd(pipe_fds[0]) };
        let ready_tx = unsafe { OwnedFd::from_raw_fd(pipe_fds[1]) };
        assert_eq!(unsafe { libc::fcntl(ready_tx.as_raw_fd(), libc::F_SETFD, 0) }, 0);
        assert_eq!(
            unsafe { libc::fcntl(ready_rx.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) },
            0
        );

        let exe = mesimon_core::exe::current_exe().expect("current test binary");
        let mut child = Command::new(exe)
            .args(["--exact", TEST_NAME, "--nocapture"])
            .env(CHILD_FD_ENV, leaked.as_raw_fd().to_string())
            .env(READY_FD_ENV, ready_tx.as_raw_fd().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn dup+close child");
        drop(leaked);
        drop(ready_tx);

        let mut mark = [0u8; 1];
        ready_rx.read_exact(&mut mark).unwrap_or_else(|e| {
            let _ = child.kill();
            let _ = child.wait();
            panic!("dup+close child did not signal readiness: {e}");
        });
        assert_eq!(mark, *b"!");
        child
    }

    struct KillOnDrop(Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn ss_draining_fail_before_and_two_prong_fix_after() {
        if let Ok(raw) = std::env::var(CHECK_CLOFORK_FD_ENV) {
            let fd: i32 = raw.parse().expect("clofork fd");
            let rc = unsafe { libc::fcntl(fd, libc::F_GETFD) };
            let err = std::io::Error::last_os_error().raw_os_error();
            std::process::exit(if rc < 0 && err == Some(libc::EBADF) { 0 } else { 42 });
        }
        if let Ok(raw) = std::env::var(CHILD_FD_ENV) {
            let fd: i32 = raw.parse().expect("child fd");
            if let Ok(ready) = std::env::var(READY_FD_ENV) {
                let rfd: i32 = ready.parse().expect("ready fd");
                let mark = *b"!";
                let _ = unsafe { libc::write(rfd, mark.as_ptr().cast(), 1) };
                unsafe { libc::close(rfd) };
            }
            loop {
                let d = unsafe { libc::dup(fd) };
                if d >= 0 {
                    unsafe { libc::close(d) };
                } else {
                    break;
                }
            }
            return;
        }

        const FD_CLOFORK: libc::c_int = 2;
        const BOTH: libc::c_int = libc::FD_CLOEXEC | FD_CLOFORK;
        const SEND_SPACE: usize = 8_192;
        const PAYLOAD_LEN: usize = 11_306;
        let payload: Vec<u8> = (0..PAYLOAD_LEN).map(|i| (i % 251) as u8).collect();
        let absent_path =
            std::env::temp_dir().join(format!("msmn-drain2-absent-{}.sock", std::process::id()));
        let absent_c = CString::new(absent_path.to_str().expect("utf8 path")).expect("cstring");

        // 0. Candidate filter & pid_owns checks.
        let allowed = platform::allowed_tmux_names();
        assert!(platform::is_tmux_name(b"tmux", &allowed));
        assert!(platform::is_tmux_name(b"mesimon-tmux", &allowed));
        for unrelated in [b"claude".as_slice(), b"codex", b"agy", b"python3", b"mesimon", b"zsh"] {
            assert!(!platform::is_tmux_name(unrelated, &allowed), "must reject {unrelated:?}");
        }
        let pid_sock =
            std::env::temp_dir().join(format!("msmn-pid-owns-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&pid_sock);
        let bound = UnixListener::bind(&pid_sock).expect("bind pid_owns socket");
        assert!(pid_owns(std::process::id() as i32, &pid_sock).expect("pid_owns live"));
        drop(bound);
        let _ = std::fs::remove_file(&pid_sock);
        assert!(!pid_owns(std::process::id() as i32, &pid_sock).expect("pid_owns closed"));

        // 1. FAIL-BEFORE PROOF: unfiltered PROC_PIDLISTFDS + PROC_PIDFDSOCKETINFO
        // on an already-exec'd child closing inherited copies permanently poisons
        // an unguarded non-FD_CLOFORK socket with XNU's SS_DRAINING, breaking
        // BOTH waiting reads (EBADF) AND >8 KiB writes (8,192-byte delivery + EBADF).
        let (mut unguarded_tx, mut unguarded_rx) = UnixStream::pair().expect("unguarded pair");
        unguarded_tx
            .set_read_timeout(Some(Duration::from_millis(2)))
            .expect("unguarded read timeout");
        unguarded_tx.set_write_timeout(Some(Duration::from_secs(2))).expect("write timeout");
        unguarded_rx.set_nonblocking(true).expect("peer nonblocking drain");
        let child = KillOnDrop(spawn_dup_close_child(&unguarded_tx));
        let child_pid = child.0.id() as i32;
        let mut scans_to_poison = None;
        for batch in 1..=1_000usize {
            for _ in 0..8 {
                let _ = platform::pid_has_listener(child_pid, &absent_c);
            }
            match unguarded_tx.read(&mut [0u8; 16]) {
                Err(e) if e.raw_os_error() == Some(libc::EBADF) => {
                    scans_to_poison = Some(batch * 8);
                    break;
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                other => panic!("unexpected waiting-read result before poisoning: {other:?}"),
            }
        }
        let scans_to_poison = scans_to_poison
            .expect("unfiltered PROC_PIDFDSOCKETINFO must trigger SS_DRAINING EBADF");

        // Now verify >8 KiB write on the SS_DRAINING socket delivers 8,192 bytes + EBADF.
        let write_err = unguarded_tx
            .write_all(&payload)
            .expect_err(">8 KiB write on SS_DRAINING socket must fail");
        assert_eq!(
            write_err.raw_os_error(),
            Some(libc::EBADF),
            "expected EBADF from SS_DRAINING on >8 KiB write, got {write_err:?}"
        );
        let mut drain_buf = vec![0u8; PAYLOAD_LEN];
        let mut delivered = 0;
        loop {
            match unguarded_rx.read(&mut drain_buf[delivered..]) {
                Ok(0) => break,
                Ok(n) => delivered += n,
                Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                Err(err) => panic!("unexpected peer drain error: {err}"),
            }
        }
        assert_eq!(
            delivered, SEND_SPACE,
            "sosend Pass 1 must deliver exactly 8,192 bytes before Pass 2 sbwait EBADF"
        );
        drop(child);

        // 2. PRONG 1 FIX-AFTER PROOF: set_clofork + try_clone_clofork set
        // FD_CLOEXEC | FD_CLOFORK (0x3), preventing fdcopy across fork/spawn and
        // staying 100% healthy under unfiltered scans + concurrent child spawns.
        let (clofork_a, mut clofork_b) = UnixStream::pair().expect("clofork pair");
        set_clofork(&clofork_a).expect("set_clofork a");
        set_clofork(&clofork_b).expect("set_clofork b");
        let mut clofork_tx = try_clone_clofork(&clofork_a).expect("try_clone_clofork a");
        assert_eq!(unsafe { libc::fcntl(clofork_a.as_raw_fd(), libc::F_GETFD) } & BOTH, BOTH);
        assert_eq!(unsafe { libc::fcntl(clofork_tx.as_raw_fd(), libc::F_GETFD) } & BOTH, BOTH);

        // Verify a forked child never even receives the FD_CLOFORK descriptor.
        let probe_status = Command::new(mesimon_core::exe::current_exe().expect("exe"))
            .args(["--exact", TEST_NAME, "--nocapture"])
            .env(CHECK_CLOFORK_FD_ENV, clofork_tx.as_raw_fd().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("spawn clofork check child");
        assert!(probe_status.success(), "FD_CLOFORK fd must be absent (EBADF) in child");

        // 3. PRONG 2 FIX-AFTER PROOF: run the EXACT SAME unguarded non-FD_CLOFORK
        // socket + exec'd dup+close child attack from step 1, while scanning with
        // production `listener::owners(&absent_path)` (tmux-only candidate filter).
        // Neither >8 KiB writes nor waiting reads may hit EBADF across >=20x the
        // scan count that poisoned step 1.
        let (mut plain_tx, mut plain_rx) = UnixStream::pair().expect("plain pair");
        plain_tx.set_write_timeout(Some(Duration::from_secs(2))).expect("plain write timeout");
        plain_tx.set_read_timeout(Some(Duration::from_secs(2))).expect("plain read timeout");
        let attack_child = KillOnDrop(spawn_dup_close_child(&plain_tx));
        let target_scans = (scans_to_poison * 25).clamp(150, 600);

        std::thread::scope(|s| {
            let reader_peer = s.spawn(|| {
                let mut rx_buf = vec![0u8; PAYLOAD_LEN];
                let mut clofork_buf = vec![0u8; PAYLOAD_LEN];
                for round in 0..target_scans {
                    plain_rx
                        .read_exact(&mut rx_buf)
                        .unwrap_or_else(|e| panic!("round {round} plain >8 KiB read failed: {e}"));
                    assert_eq!(rx_buf, payload);
                    clofork_b.read_exact(&mut clofork_buf).unwrap_or_else(|e| {
                        panic!("round {round} clofork >8 KiB read failed: {e}")
                    });
                    assert_eq!(clofork_buf, payload);
                    if round % 25 == 0 {
                        std::thread::sleep(Duration::from_millis(2));
                        plain_rx.write_all(b"ok").expect("wake waiting plain read");
                        clofork_b.write_all(b"ok").expect("wake waiting clofork read");
                    }
                }
            });

            for round in 0..target_scans {
                if let Ok(found) = owners(&absent_path) {
                    assert!(found.is_empty(), "absent socket cannot have an owner");
                }
                plain_tx
                    .write_all(&payload)
                    .unwrap_or_else(|e| panic!("round {round} plain >8 KiB write failed: {e}"));
                clofork_tx
                    .write_all(&payload)
                    .unwrap_or_else(|e| panic!("round {round} clofork >8 KiB write failed: {e}"));
                if round % 25 == 0 {
                    let mut ack = [0u8; 2];
                    plain_tx
                        .read_exact(&mut ack)
                        .unwrap_or_else(|e| panic!("round {round} plain waiting read failed: {e}"));
                    assert_eq!(&ack, b"ok");
                    clofork_tx.read_exact(&mut ack).unwrap_or_else(|e| {
                        panic!("round {round} clofork waiting read failed: {e}")
                    });
                    assert_eq!(&ack, b"ok");
                }
            }
            reader_peer.join().expect("reader peer thread");
        });
        drop(attack_child);
    }
}
