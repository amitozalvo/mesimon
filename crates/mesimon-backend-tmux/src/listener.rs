//! Losing a UNIX socket's name does not close its listening descriptor.
//! Only an exhaustive negative inspection permits a replacement.
use anyhow::{ensure, Context, Result};
use std::path::Path;

pub fn owners(path: &Path) -> Result<Vec<i32>> {
    ensure!(path.is_absolute(), "relative listener path");
    complete_search(|| platform::owners(path)).context("inspect UNIX listeners")
}

pub fn pid_owns(pid: i32, path: &Path) -> Result<bool> {
    ensure!(path.is_absolute(), "relative listener path");
    complete_search(|| platform::pid_owns(pid, path)).context("inspect UNIX listener PID")
}

// A process can change credentials or exit between a kernel socket table read
// and its PID liveness check. Never skip an unresolved listener or reuse a
// partial result; allow one short retry of the entire inventory.
fn complete_search<T>(mut scan: impl FnMut() -> Result<T>) -> Result<T> {
    match scan() {
        Err(e)
            if e.downcast_ref::<std::io::Error>().is_some_and(|e| {
                matches!(
                    e.kind(),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::Interrupted
                ) || e.raw_os_error() == Some(libc::ESRCH)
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
    use std::os::unix::ffi::OsStrExt;

    extern "C" {
        fn mesimon_listeners(
            path: *const libc::c_char,
            out_pids: *mut libc::pid_t,
            out_cap: usize,
        ) -> libc::c_int;
    }

    pub fn owners(path: &Path) -> Result<Vec<i32>> {
        crate::opening::check()?;
        let c_path = CString::new(path.as_os_str().as_bytes())?;
        let mut pids = vec![0i32; 16];
        loop {
            // SAFETY: c_path is NUL-terminated and pids is writable for pids.len() elements.
            let n = unsafe { mesimon_listeners(c_path.as_ptr(), pids.as_mut_ptr(), pids.len()) };
            if n < 0 {
                return Err(io::Error::from_raw_os_error(-n)).context("read UNIX stream PCB table");
            }
            let count = n as usize;
            if count <= pids.len() {
                pids.truncate(count);
                return Ok(pids);
            }
            ensure!(count < 1 << 20, "listener owner list overflow");
            pids.resize(count.saturating_add(8), 0);
            crate::opening::check()?;
        }
    }

    pub fn pid_owns(pid: i32, path: &Path) -> Result<bool> {
        if pid <= 0 {
            return Ok(false);
        }
        Ok(owners(path)?.contains(&pid))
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

#[cfg(target_os = "macos")]
fn clofork_supported_on(raw: std::os::fd::RawFd) -> std::io::Result<(bool, libc::c_int)> {
    const FD_CLOFORK: libc::c_int = 2;
    static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // SAFETY: F_GETFD and F_SETFD inspect and update only descriptor flags on raw.
    // Validate `raw` BEFORE consulting OnceLock so an invalid fd always fails
    // with EBADF regardless of whether kernel support was already cached.
    let flags = unsafe { libc::fcntl(raw, libc::F_GETFD) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
    if let Some(&supported) = SUPPORTED.get() {
        return Ok((supported, flags));
    }
    let wanted = flags | libc::FD_CLOEXEC | FD_CLOFORK;
    if unsafe { libc::fcntl(raw, libc::F_SETFD, wanted) } == 0 {
        // Older macOS kernels (Sequoia / XNU 11215) silently mask bit 2 in F_SETFD;
        // verify actual support by reading F_GETFD back before using selector 115.
        let readback = unsafe { libc::fcntl(raw, libc::F_GETFD) };
        if readback < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let supported = (readback & FD_CLOFORK) != 0;
        let final_flags = if !supported && (readback & libc::FD_CLOEXEC) == 0 {
            let cloexec = readback | libc::FD_CLOEXEC;
            if unsafe { libc::fcntl(raw, libc::F_SETFD, cloexec) } < 0 {
                return Err(std::io::Error::last_os_error());
            }
            cloexec
        } else {
            readback
        };
        let _ = SUPPORTED.set(supported);
        return Ok((supported, final_flags));
    }
    let err = std::io::Error::last_os_error();
    if matches!(err.raw_os_error(), Some(libc::EINVAL | libc::EBADF))
        && unsafe { libc::fcntl(raw, libc::F_GETFD) } >= 0
    {
        let cloexec = flags | libc::FD_CLOEXEC;
        if flags != cloexec && unsafe { libc::fcntl(raw, libc::F_SETFD, cloexec) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let _ = SUPPORTED.set(false);
        return Ok((false, cloexec));
    }
    Err(err)
}

/// Mark `fd` close-on-exec and (when the macOS kernel supports it) close-on-fork
/// so `fork1()`/`fdcopy()` in `posix_spawn` and `fork` never copies a live
/// socket into an embryonic child where an external `lsof`/fd-info scan could
/// race `closeexec_locked()` into setting `SS_DRAINING` (T-2185).
#[cfg(target_os = "macos")]
pub fn set_clofork(fd: &impl std::os::fd::AsFd) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    const FD_CLOFORK: libc::c_int = 2;
    let raw = fd.as_fd().as_raw_fd();
    let (supported, flags) = clofork_supported_on(raw)?;
    let wanted =
        if supported { flags | libc::FD_CLOEXEC | FD_CLOFORK } else { flags | libc::FD_CLOEXEC };
    if flags == wanted || unsafe { libc::fcntl(raw, libc::F_SETFD, wanted) } == 0 {
        return Ok(());
    }
    Err(std::io::Error::last_os_error())
}

#[cfg(not(target_os = "macos"))]
pub fn set_clofork(_fd: &impl std::os::fd::AsFd) -> std::io::Result<()> {
    Ok(())
}

#[cfg(target_os = "macos")]
fn try_clone_clofork_mode(
    stream: &std::os::unix::net::UnixStream,
    use_clofork: bool,
) -> std::io::Result<std::os::unix::net::UnixStream> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    const F_DUPFD_CLOFORK: libc::c_int = 115;
    if !use_clofork {
        return stream.try_clone();
    }
    let raw = stream.as_raw_fd();
    // SAFETY: F_DUPFD_CLOFORK returns a new owned fd >= 0 or -1 with errno set.
    let dup = unsafe { libc::fcntl(raw, F_DUPFD_CLOFORK, 0) };
    if dup >= 0 {
        let owned = unsafe { OwnedFd::from_raw_fd(dup) };
        set_clofork(&owned)?;
        return Ok(owned.into());
    }
    let err = std::io::Error::last_os_error();
    // XNU 11215 lacks selector 115 and returns EBADF for unknown socket fcntl
    // commands; confirm raw itself is valid via F_GETFD before falling back.
    if matches!(err.raw_os_error(), Some(libc::EINVAL | libc::EBADF))
        && unsafe { libc::fcntl(raw, libc::F_GETFD) } >= 0
    {
        return stream.try_clone();
    }
    Err(err)
}

/// Duplicate `stream` with `FD_CLOFORK` set atomically from creation via
/// `F_DUPFD_CLOFORK` on macOS kernels that support `FD_CLOFORK`, then add
/// `FD_CLOEXEC` so in-place `exec` also closes it (T-2185). Uses ordinary
/// `F_DUPFD_CLOEXEC` cloning when `FD_CLOFORK` readback is unsupported.
#[cfg(target_os = "macos")]
pub fn try_clone_clofork(
    stream: &std::os::unix::net::UnixStream,
) -> std::io::Result<std::os::unix::net::UnixStream> {
    use std::os::fd::AsRawFd;
    let (supported, _) = clofork_supported_on(stream.as_raw_fd())?;
    try_clone_clofork_mode(stream, supported)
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
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    const CHILD_FD_ENV: &str = "MESIMON_DRAIN2_CHILD_FD";
    const READY_FD_ENV: &str = "MESIMON_DRAIN2_READY_FD";
    const TEST_NAME: &str =
        "listener::macos_clofork_tests::pcblist_owners_hammer_never_poisons_unguarded_socket";

    struct KillOnDrop(Child);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            drop(self.0.stdin.take());
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicUsize = AtomicUsize::new(0);
            let dir = PathBuf::from(format!(
                "/tmp/msmn-{tag}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&dir).expect("temp dir");
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Spawn an already-`exec`'d child holding an inherited copy of `shared_sock`
    /// that loops `dup(fd)` + `close(d)` until killed (`drain2` pattern).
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

    #[test]
    fn clofork_unsupported_fallback_and_warm_oncelock_invalid_fd_rejection() {
        const FD_CLOFORK: libc::c_int = 2;
        let (a, mut b) = UnixStream::pair().expect("pair");
        // Populate OnceLock first so subsequent invalid-fd assertions cannot be
        // bypassed by cached OnceLock state.
        set_clofork(&a).expect("warm OnceLock on valid socket");
        assert_eq!(
            clofork_supported_on(-1)
                .expect_err("invalid fd must fail after warm OnceLock")
                .raw_os_error(),
            Some(libc::EBADF)
        );
        struct BadFd;
        impl AsFd for BadFd {
            fn as_fd(&self) -> BorrowedFd<'_> {
                // SAFETY: i32::MAX (>= 0, above OPEN_MAX) satisfies BorrowedFd's
                // non-negative invariant and makes fcntl(F_GETFD) fail with EBADF.
                unsafe { BorrowedFd::borrow_raw(i32::MAX) }
            }
        }
        assert_eq!(
            set_clofork(&BadFd)
                .expect_err("set_clofork(i32::MAX) must fail after warm OnceLock")
                .raw_os_error(),
            Some(libc::EBADF)
        );

        let mut fallback = try_clone_clofork_mode(&a, false).expect("fallback clone");
        let flags = unsafe { libc::fcntl(fallback.as_raw_fd(), libc::F_GETFD) };
        assert!(flags >= 0);
        assert_ne!(flags & libc::FD_CLOEXEC, 0, "fallback clone must keep FD_CLOEXEC");
        assert_eq!(flags & FD_CLOFORK, 0, "fallback clone must not use selector 115");
        fallback.write_all(b"sequoia").expect("write on fallback clone");
        let mut got = [0u8; 7];
        b.read_exact(&mut got).expect("read from fallback clone");
        assert_eq!(&got, b"sequoia");
    }

    #[test]
    fn pcblist_parser_fails_closed_on_truncated_or_malformed_tlv_records() {
        extern "C" {
            fn mesimon_parse_pcblist(
                buf: *const u8,
                len: usize,
                path: *const libc::c_char,
                out_pids: *mut libc::pid_t,
                out_cap: usize,
                gen_mismatch: *mut libc::c_int,
            ) -> libc::c_int;
        }
        let path = std::ffi::CString::new("/tmp/test.sock").unwrap();
        let parse = |bytes: &[u8]| -> (i32, i32) {
            let mut out = [0i32; 4];
            let mut mismatch = 0i32;
            let rc = unsafe {
                mesimon_parse_pcblist(
                    bytes.as_ptr(),
                    bytes.len(),
                    path.as_ptr(),
                    out.as_mut_ptr(),
                    out.len(),
                    &mut mismatch,
                )
            };
            (rc, mismatch)
        };

        // 1. Valid empty head + tail xunpgen (24 + 24 = 48 bytes) succeeds with 0 owners.
        let mut valid_empty = vec![0u8; 48];
        valid_empty[..4].copy_from_slice(&24u32.to_ne_bytes());
        valid_empty[8..16].copy_from_slice(&7u64.to_ne_bytes());
        valid_empty[24..28].copy_from_slice(&24u32.to_ne_bytes());
        valid_empty[32..40].copy_from_slice(&7u64.to_ne_bytes());
        assert_eq!(parse(&valid_empty), (0, 0));

        // 2. Buffer shorter than two xunpgen records fails closed (-EIO).
        assert_eq!(parse(&valid_empty[..40]).0, -libc::EIO);

        // 3. Generation mismatch signals retry (gen_mismatch == 1).
        let mut mismatched = valid_empty.clone();
        mismatched[32..40].copy_from_slice(&8u64.to_ne_bytes());
        assert_eq!(parse(&mismatched), (0, 1));

        // 4. Short XSO_UNPCB (len < 588) fails closed (-EIO).
        let mut short_unpcb = vec![0u8; 24 + 64 + 24];
        short_unpcb[..4].copy_from_slice(&24u32.to_ne_bytes());
        short_unpcb[24..28].copy_from_slice(&64u32.to_ne_bytes());
        short_unpcb[28..32].copy_from_slice(&0x200u32.to_ne_bytes());
        short_unpcb[88..92].copy_from_slice(&24u32.to_ne_bytes());
        assert_eq!(parse(&short_unpcb).0, -libc::EIO);

        // 5. Full-size XSO_UNPCB (588 -> step 592) without following XSO_SOCKET fails closed (-EIO).
        let mut dangling_unpcb = vec![0u8; 24 + 592 + 24];
        dangling_unpcb[..4].copy_from_slice(&24u32.to_ne_bytes());
        dangling_unpcb[24..28].copy_from_slice(&588u32.to_ne_bytes());
        dangling_unpcb[28..32].copy_from_slice(&0x200u32.to_ne_bytes());
        dangling_unpcb[616..620].copy_from_slice(&24u32.to_ne_bytes());
        assert_eq!(parse(&dangling_unpcb).0, -libc::EIO);

        // 6. XSO_UNPCB followed by short XSO_SOCKET (len < 104) fails closed (-EIO).
        let mut short_sock = vec![0u8; 24 + 592 + 64 + 24];
        short_sock[..4].copy_from_slice(&24u32.to_ne_bytes());
        short_sock[24..28].copy_from_slice(&588u32.to_ne_bytes());
        short_sock[28..32].copy_from_slice(&0x200u32.to_ne_bytes());
        short_sock[616..620].copy_from_slice(&64u32.to_ne_bytes());
        short_sock[620..624].copy_from_slice(&0x1u32.to_ne_bytes());
        short_sock[680..684].copy_from_slice(&24u32.to_ne_bytes());
        assert_eq!(parse(&short_sock).0, -libc::EIO);
    }

    #[test]
    fn pcblist_finds_unlinked_path_free_listener_ignores_clients_and_fails_closed_on_orphan() {
        let dir = TempDir::new("pcb");

        // 1. Unlinked path-free listener: child receives path over stdin only
        // (zero mention of path or flags in argv/env).
        let unlinked_sock = dir.0.join("path-free.sock");
        let mut holder = KillOnDrop(
            Command::new("python3")
                .args([
                    "-c",
                    "import os,socket,sys\nos.closerange(3,1024)\np=sys.stdin.readline().strip()\ns=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM)\ns.bind(p)\ns.listen(4)\nos.unlink(p)\nsys.stdout.write('ok\\n')\nsys.stdout.flush()\nsys.stdin.readline()\n",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn path-free listener"),
        );
        writeln!(holder.0.stdin.as_mut().unwrap(), "{}", unlinked_sock.display()).unwrap();
        let mut ready = String::new();
        BufReader::new(holder.0.stdout.as_mut().unwrap()).read_line(&mut ready).unwrap();
        assert_eq!(ready.trim(), "ok");
        assert!(!unlinked_sock.exists());

        let holder_pid = holder.0.id() as i32;
        assert_eq!(owners(&unlinked_sock).unwrap(), vec![holder_pid]);
        assert!(pid_owns(holder_pid, &unlinked_sock).unwrap());
        assert!(!crate::listener_absent(&unlinked_sock).unwrap());
        let be = crate::TmuxBackend::new(unlinked_sock.clone(), &dir.0, None).unwrap();
        assert!(!be.endpoint_absent());
        assert!(be.spawn("lost", &dir.0, &["true".into()]).is_err());
        drop(holder);
        assert!(owners(&unlinked_sock).unwrap().is_empty());
        assert!(be.endpoint_absent());

        // 2. Connected client socket (xu_caddr) and accepted server stream
        // (xu_addr without SO_ACCEPTCONN) are NEVER reported as listeners.
        let active_sock = dir.0.join("clients.sock");
        let listener = UnixListener::bind(&active_sock).expect("bind clients.sock");
        let my_pid = std::process::id() as i32;
        let mut client_child = KillOnDrop(
            Command::new("python3")
                .args([
                    "-c",
                    "import os,socket,sys\nos.closerange(3,1024)\np=sys.stdin.readline().strip()\nc=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM)\nc.connect(p)\nsys.stdout.write('connected\\n')\nsys.stdout.flush()\nsys.stdin.readline()\n",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn connected client"),
        );
        writeln!(client_child.0.stdin.as_mut().unwrap(), "{}", active_sock.display()).unwrap();
        let (accepted_stream, _) = listener.accept().expect("accept client");
        ready.clear();
        BufReader::new(client_child.0.stdout.as_mut().unwrap()).read_line(&mut ready).unwrap();
        assert_eq!(ready.trim(), "connected");

        let client_pid = client_child.0.id() as i32;
        assert_ne!(client_pid, my_pid);
        assert_eq!(
            owners(&active_sock).unwrap(),
            vec![my_pid],
            "connected client must never appear in listener::owners"
        );
        assert!(!pid_owns(client_pid, &active_sock).unwrap());

        // Close the listener while BOTH connected streams stay open: owners must now be empty.
        drop(listener);
        let _ = std::fs::remove_file(&active_sock);
        assert!(
            owners(&active_sock).unwrap().is_empty(),
            "accepted server stream and connected client stream are not listeners"
        );
        drop(accepted_stream);
        drop(client_child);

        // 3. Orphaned live listener (binder forked grandchild inheriting listener
        // and binder exited + was reaped): owners(path) MUST fail closed (Err),
        // NEVER returning Ok(vec![]).
        let orphan_sock = dir.0.join("orphan.sock");
        let mut orphan_pipe = Command::new("python3")
            .args([
                "-c",
                "import os,socket,sys\nos.closerange(3,1024)\np=sys.stdin.readline().strip()\ns=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM)\ns.bind(p)\ns.listen(2)\nos.unlink(p)\npid=os.fork()\nif pid==0:\n    sys.stdout.write(f'{os.getpid()}\\n')\n    sys.stdout.flush()\n    sys.stdin.read()\n    os._exit(0)\nos._exit(0)\n",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn orphan binder");
        let mut hold_stdin = orphan_pipe.stdin.take().expect("orphan stdin");
        writeln!(hold_stdin, "{}", orphan_sock.display()).unwrap();
        hold_stdin.flush().unwrap();
        ready.clear();
        BufReader::new(orphan_pipe.stdout.as_mut().unwrap()).read_line(&mut ready).unwrap();
        let grandchild_pid: i32 = ready.trim().parse().expect("grandchild pid");
        // Child::wait() closes self.stdin; holding hold_stdin separately keeps
        // grandchild alive with the inherited listening socket after binder exits.
        let _ = orphan_pipe.wait();

        assert!(
            owners(&orphan_sock).is_err(),
            "orphaned live listener with dead binder PID must fail closed"
        );
        let orphan_be = crate::TmuxBackend::new(orphan_sock.clone(), &dir.0, None).unwrap();
        assert!(!orphan_be.endpoint_absent());

        drop(hold_stdin);
        unsafe { libc::kill(grandchild_pid, libc::SIGKILL) };
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !owners(&orphan_sock).is_ok_and(|v| v.is_empty()) {
            assert!(std::time::Instant::now() < deadline, "grandchild listener did not close");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn pcblist_owners_hammer_never_poisons_unguarded_socket() {
        if let Ok(raw) = std::env::var(CHILD_FD_ENV) {
            let fd: i32 = raw.parse().expect("child fd");
            let rfd: i32 =
                std::env::var(READY_FD_ENV).ok().and_then(|v| v.parse().ok()).unwrap_or(-1);
            // Close any sibling thread's pre-FIOCLEX descriptor inherited during
            // multi-threaded `cargo test` spawning.
            for cfd in 3..1024 {
                if cfd != fd && cfd != rfd {
                    unsafe { libc::close(cfd) };
                }
            }
            if rfd >= 0 {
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
        const PAYLOAD_LEN: usize = 11_306;
        const HAMMER_CALLS: usize = 1_200;
        let payload: Vec<u8> = (0..PAYLOAD_LEN).map(|i| (i % 251) as u8).collect();
        let absent_path =
            PathBuf::from(format!("/tmp/msmn-pcb-hammer-absent-{}.sock", std::process::id()));

        // 1. Prong 1 check: set_clofork + try_clone_clofork set FD_CLOEXEC | FD_CLOFORK
        // and strip descriptors at fork() before exec() on kernels supporting FD_CLOFORK.
        let (clofork_a, clofork_b) = UnixStream::pair().expect("clofork pair");
        let (kernel_supports_clofork, _) =
            clofork_supported_on(clofork_a.as_raw_fd()).expect("probe clofork");
        set_clofork(&clofork_a).expect("set_clofork a");
        set_clofork(&clofork_b).expect("set_clofork b");
        let clofork_tx = try_clone_clofork(&clofork_a).expect("try_clone_clofork a");
        let expected_flags = if kernel_supports_clofork { BOTH } else { libc::FD_CLOEXEC };
        assert_eq!(
            unsafe { libc::fcntl(clofork_a.as_raw_fd(), libc::F_GETFD) } & expected_flags,
            expected_flags
        );
        assert_eq!(
            unsafe { libc::fcntl(clofork_tx.as_raw_fd(), libc::F_GETFD) } & expected_flags,
            expected_flags
        );

        let (mut plain_tx, mut plain_rx) = UnixStream::pair().expect("plain unguarded pair");
        plain_tx.set_write_timeout(Some(Duration::from_secs(5))).expect("plain write timeout");
        plain_tx.set_read_timeout(Some(Duration::from_secs(5))).expect("plain read timeout");
        plain_rx.set_read_timeout(Some(Duration::from_secs(5))).expect("plain rx timeout");

        if kernel_supports_clofork {
            let plain_fd = plain_tx.as_raw_fd();
            let clofork_a_fd = clofork_a.as_raw_fd();
            let clofork_tx_fd = clofork_tx.as_raw_fd();
            // SAFETY: child calls only async-signal-safe fcntl() and _exit() with no exec().
            let forked = unsafe { libc::fork() };
            assert!(forked >= 0, "fork");
            if forked == 0 {
                let plain_inherited = unsafe { libc::fcntl(plain_fd, libc::F_GETFD) } >= 0;
                let a_absent = unsafe { libc::fcntl(clofork_a_fd, libc::F_GETFD) } < 0
                    && unsafe { *libc::__error() } == libc::EBADF;
                let tx_absent = unsafe { libc::fcntl(clofork_tx_fd, libc::F_GETFD) } < 0
                    && unsafe { *libc::__error() } == libc::EBADF;
                let code = if plain_inherited && a_absent && tx_absent { 0 } else { 42 };
                unsafe { libc::_exit(code) };
            }
            let mut wait_status = 0;
            assert_eq!(unsafe { libc::waitpid(forked, &mut wait_status, 0) }, forked);
            assert!(
                libc::WIFEXITED(wait_status) && libc::WEXITSTATUS(wait_status) == 0,
                "FD_CLOFORK fds must be absent (EBADF) immediately after fork() before exec(): {wait_status:#x}"
            );
        }

        // 2. Prong 2 hammer: 1,200+ concurrent listener::owners(&absent_path) calls
        // against an UNGUARDED (NO FD_CLOFORK) socket shared with Fable's `drain2`
        // post-exec dup+close child loop. Because pcblist_n never touches fileproc,
        // zero SS_DRAINING / EBADF occurs on waiting reads or >8,192-byte writes.
        let attack_child = KillOnDrop(spawn_dup_close_child(&plain_tx));

        std::thread::scope(|s| {
            let reader_peer = s.spawn(|| {
                let mut rx_buf = vec![0u8; PAYLOAD_LEN];
                for round in 0..HAMMER_CALLS {
                    plain_rx
                        .read_exact(&mut rx_buf)
                        .unwrap_or_else(|e| panic!("round {round} plain >8 KiB read failed: {e}"));
                    assert_eq!(rx_buf, payload);
                    if round % 50 == 0 {
                        std::thread::sleep(Duration::from_millis(1));
                        plain_rx.write_all(b"ok").expect("wake waiting plain read");
                    }
                }
            });

            for round in 0..HAMMER_CALLS {
                let found = owners(&absent_path)
                    .unwrap_or_else(|e| panic!("round {round} owners scan failed: {e:#}"));
                assert!(found.is_empty(), "absent socket cannot have an owner");
                plain_tx
                    .write_all(&payload)
                    .unwrap_or_else(|e| panic!("round {round} plain >8 KiB write failed: {e}"));
                if round % 50 == 0 {
                    let mut ack = [0u8; 2];
                    plain_tx
                        .read_exact(&mut ack)
                        .unwrap_or_else(|e| panic!("round {round} plain waiting read failed: {e}"));
                    assert_eq!(&ack, b"ok");
                }
            }
            reader_peer.join().expect("reader peer thread");
        });
        drop(attack_child);
    }
}
