//! Losing a UNIX socket's name does not close its listening descriptor.
//! Only an exhaustive negative inspection permits a replacement.
use anyhow::{ensure, Context, Result};
use std::path::Path;

/// Which kind of Mesimon socket endpoint is being checked for live listeners.
/// On macOS, candidate processes are matched via `KERN_PROCARGS2`,
/// `PROC_PIDTBSDINFO`, and `proc_pidpath` before reading any descriptor table
/// so unrelated user applications never receive `PROC_PIDFDSOCKETINFO` probes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListenerKind {
    /// Private `tmux` / `mesimon-tmux` server socket (`tmux.sock` / `tmux-alt.sock`).
    Tmux,
    /// Per-repository `mesimon daemon` control socket (`orch.sock`).
    Daemon,
    /// Codex native relay (`agent-runtime`) or `codex app-server` Unix endpoint.
    Codex,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CandidateSpec {
    One(ListenerKind),
    AnyEndpoint,
}

pub fn owners(path: &Path) -> Result<Vec<i32>> {
    let spec = match path.file_name().and_then(|n| n.to_str()) {
        Some("orch.sock") => CandidateSpec::One(ListenerKind::Daemon),
        Some("tmux.sock" | "tmux-alt.sock") => CandidateSpec::One(ListenerKind::Tmux),
        _ => CandidateSpec::AnyEndpoint,
    };
    owners_spec(path, spec)
}

pub fn owners_for(path: &Path, kind: ListenerKind) -> Result<Vec<i32>> {
    owners_spec(path, CandidateSpec::One(kind))
}

fn owners_spec(path: &Path, spec: CandidateSpec) -> Result<Vec<i32>> {
    ensure!(path.is_absolute(), "relative listener path");
    complete_search(|| platform::owners(path, spec)).context("inspect UNIX listeners")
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
                ) || matches!(e.raw_os_error(), Some(libc::EIO | libc::EINVAL))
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
    use std::path::PathBuf;

    // <sys/proc_info.h>: PROC_PIDT_SHORTBSDINFO (13) reads credentials and
    // flags without failing EPERM on setuid/setgid processes (e.g. /bin/ps).
    const PROC_PIDT_SHORTBSDINFO: libc::c_int = 13;
    const PROC_FLAG_PSUGID: u32 = 0x2000;
    const PROC_FLAG_EXEC: u32 = 0x4000;
    const PATH_INFO_MAX: usize = 4096;
    const PROCARGS_INIT: usize = 1024 * 1024;
    const PROCARGS_MAX: usize = 4 * 1024 * 1024;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct ProcBsdShortInfo {
        pbsi_pid: u32,
        pbsi_ppid: u32,
        pbsi_pgid: u32,
        pbsi_status: u32,
        pbsi_comm: [libc::c_char; 16],
        pbsi_flags: u32,
        pbsi_uid: libc::uid_t,
        pbsi_gid: libc::gid_t,
        pbsi_ruid: libc::uid_t,
        pbsi_rgid: libc::gid_t,
        pbsi_svuid: libc::uid_t,
        pbsi_svgid: libc::gid_t,
        pbsi_rfu: u32,
    }
    const _: () = assert!(size_of::<ProcBsdShortInfo>() == 64);

    extern "C" {
        fn mesimon_listener(pid: i32, fd: i32, path: *const libc::c_char) -> i32;
        fn proc_pidpath(pid: i32, buffer: *mut libc::c_void, buffersize: u32) -> i32;
    }

    pub(super) struct ProcArgs {
        pub exec_path: Vec<u8>,
        pub argv: Vec<Vec<u8>>,
    }

    pub(super) struct PathNeedles {
        sock_variants: Vec<Vec<u8>>,
        tmux_sock_variants: Vec<Vec<u8>>,
        dir_variants: Vec<Vec<u8>>,
    }

    fn push_unique(out: &mut Vec<Vec<u8>>, candidate: Vec<u8>) {
        if !candidate.is_empty() && !out.contains(&candidate) {
            out.push(candidate);
        }
    }

    fn push_macos_aliases(out: &mut Vec<Vec<u8>>, raw: &[u8]) {
        let trimmed =
            if raw.len() > 1 && raw.ends_with(b"/") { &raw[..raw.len() - 1] } else { raw };
        push_unique(out, trimmed.to_vec());
        for (short, private) in
            [(b"/tmp".as_slice(), b"/private/tmp".as_slice()), (b"/var", b"/private/var")]
        {
            if trimmed == short
                || (trimmed.starts_with(short) && trimmed.get(short.len()) == Some(&b'/'))
            {
                let mut alt = private.to_vec();
                alt.extend_from_slice(&trimmed[short.len()..]);
                push_unique(out, alt);
            } else if trimmed == private
                || (trimmed.starts_with(private) && trimmed.get(private.len()) == Some(&b'/'))
            {
                let mut alt = short.to_vec();
                alt.extend_from_slice(&trimmed[private.len()..]);
                push_unique(out, alt);
            }
        }
    }

    fn push_path_variants(out: &mut Vec<Vec<u8>>, path: &Path) {
        push_macos_aliases(out, path.as_os_str().as_bytes());
        if let Ok(canon) = std::fs::canonicalize(path) {
            push_macos_aliases(out, canon.as_os_str().as_bytes());
        } else if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
            if let Ok(canon_parent) = std::fs::canonicalize(parent) {
                push_macos_aliases(out, canon_parent.join(name).as_os_str().as_bytes());
            }
        }
    }

    impl PathNeedles {
        pub(super) fn new(sock: &Path) -> Self {
            let mut sock_variants = Vec::new();
            push_path_variants(&mut sock_variants, sock);

            let mut tmux_sock_variants = sock_variants.clone();
            if sock.file_name().and_then(|n| n.to_str()) == Some("tmux-alt.sock") {
                push_path_variants(&mut tmux_sock_variants, &sock.with_file_name("tmux.sock"));
            }

            let mut dir_variants = Vec::new();
            if let Some(parent) = sock.parent() {
                push_path_variants(&mut dir_variants, parent);
            }
            Self { sock_variants, tmux_sock_variants, dir_variants }
        }

        fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
            !needle.is_empty()
                && haystack.len() >= needle.len()
                && haystack.windows(needle.len()).any(|w| w == needle)
        }

        fn in_dir(&self, arg: &[u8]) -> bool {
            self.dir_variants.iter().any(|dir| {
                arg == dir.as_slice()
                    || (arg.starts_with(dir.as_slice()) && arg.get(dir.len()) == Some(&b'/'))
            })
        }

        fn mentions_sock(&self, arg: &[u8]) -> bool {
            self.sock_variants.iter().any(|s| Self::contains_subslice(arg, s))
        }

        fn mentions_tmux_sock(&self, arg: &[u8]) -> bool {
            self.tmux_sock_variants.iter().any(|s| Self::contains_subslice(arg, s))
        }

        fn is_default_tmux_dir(&self) -> bool {
            self.dir_variants
                .iter()
                .any(|d| d.starts_with(b"/tmp/tmux-") || d.starts_with(b"/private/tmp/tmux-"))
        }
    }

    fn c_str_bytes(buf: &[libc::c_char]) -> &[u8] {
        // SAFETY: c_char and u8 have identical layout for initialized bytes.
        let bytes: &[u8] = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast(), buf.len()) };
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        &bytes[..end]
    }

    fn basename(path: &[u8]) -> &[u8] {
        path.rsplit(|&b| b == b'/').next().unwrap_or(path)
    }

    pub(super) fn allowed_tmux_names() -> Vec<Vec<u8>> {
        let mut names = vec![b"tmux".to_vec(), crate::BUNDLED_TMUX.as_bytes().to_vec()];
        if let Some(override_bin) = std::env::var_os("MESIMON_TMUX_BIN") {
            let p = PathBuf::from(override_bin);
            if let Some(name) = p.file_name() {
                push_unique(&mut names, name.as_bytes().to_vec());
            }
            if let Ok(canon) = std::fs::canonicalize(&p) {
                if let Some(name) = canon.file_name() {
                    push_unique(&mut names, name.as_bytes().to_vec());
                }
            }
        }
        names
    }

    pub(super) fn is_tmux_name(name: &[u8], allowed: &[Vec<u8>]) -> bool {
        !name.is_empty() && allowed.iter().any(|candidate| candidate.as_slice() == name)
    }

    fn proc_pidpath_basename(pid: i32) -> Option<Vec<u8>> {
        let mut buf = [0u8; PATH_INFO_MAX];
        // SAFETY: buf is writable for PATH_INFO_MAX bytes.
        let n = unsafe { proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
        if n <= 0 {
            return None;
        }
        let slice = &buf[..(n as usize).min(buf.len())];
        let base = basename(slice);
        (!base.is_empty()).then(|| base.to_vec())
    }

    fn read_proc_args(
        pid: i32,
        my_uid: libc::uid_t,
        buf: &mut Vec<u8>,
    ) -> Result<Option<ProcArgs>> {
        if buf.len() < PROCARGS_INIT {
            buf.resize(PROCARGS_INIT, 0);
        }
        let mut transient_retries = 0usize;
        loop {
            let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
            let mut len = buf.len();
            // SAFETY: __error is thread-local errno; buf is writable for len bytes.
            unsafe {
                *libc::__error() = 0;
            }
            let rc = unsafe {
                libc::sysctl(
                    mib.as_mut_ptr(),
                    3,
                    buf.as_mut_ptr().cast(),
                    &mut len,
                    std::ptr::null_mut(),
                    0,
                )
            };
            if rc == 0 {
                ensure!(len >= 4, "truncated process arguments for {pid}");
                let argc = u32::from_ne_bytes(buf[..4].try_into()?) as usize;
                let rest = &buf[4..len];
                let nul = rest
                    .iter()
                    .position(|&b| b == 0)
                    .with_context(|| format!("unterminated exec path for {pid}"))?;
                let exec_path = rest[..nul].to_vec();
                let mut cursor = &rest[nul..];
                while cursor.first() == Some(&0) {
                    cursor = &cursor[1..];
                }
                let mut argv = Vec::with_capacity(argc.min(64));
                for _ in 0..argc {
                    if cursor.is_empty() {
                        break;
                    }
                    let end = cursor.iter().position(|&b| b == 0).unwrap_or(cursor.len());
                    argv.push(cursor[..end].to_vec());
                    cursor = if end < cursor.len() { &cursor[end + 1..] } else { &[] };
                }
                return Ok(Some(ProcArgs { exec_path, argv }));
            }
            let err = io::Error::last_os_error();
            match err.raw_os_error() {
                Some(0 | libc::ESRCH) => return Ok(None),
                Some(libc::ENOMEM) if buf.len() < PROCARGS_MAX => {
                    buf.resize((buf.len() * 2).min(PROCARGS_MAX), 0);
                }
                Some(libc::EPERM | libc::EACCES) => {
                    // A process listed by PROC_UID_ONLY (real UID) may have just
                    // exec'd a setuid/setgid utility (e.g. /bin/ps or sudo).
                    // Re-check credentials via PROC_PIDT_SHORTBSDINFO; fail closed
                    // if a genuine same-UID unprivileged process denied inspection.
                    match short_bsd_info(pid)? {
                        None => return Ok(None),
                        Some(info) if is_foreign_privilege(&info, my_uid) => return Ok(None),
                        Some(_) => {
                            return Err(err)
                                .with_context(|| format!("read process arguments of {pid}"))
                        }
                    }
                }
                Some(libc::EIO | libc::EINVAL) => {
                    // XNU returns EIO or EINVAL when p->user_stack is unmapped
                    // during execve image activation, fork-before-exec, or exit1()
                    // VM teardown before SZOMB. Skip pre-exec children of live
                    // same-UID parents, allow transient transitions to settle,
                    // and fail closed if a live standalone process stays unreadable.
                    match short_bsd_info(pid)? {
                        None => return Ok(None),
                        Some(info) if is_foreign_privilege(&info, my_uid) => return Ok(None),
                        Some(info)
                            if info.pbsi_flags & PROC_FLAG_EXEC == 0
                                && has_live_same_uid_parent(&info, my_uid)? =>
                        {
                            return Ok(None);
                        }
                        Some(_) if transient_retries < 5 => {
                            transient_retries += 1;
                            std::thread::sleep(std::time::Duration::from_millis(2));
                            crate::opening::check()?;
                        }
                        Some(_) => {
                            return Err(err)
                                .with_context(|| format!("read process arguments of {pid}"))
                        }
                    }
                }
                _ => return Err(err).with_context(|| format!("read process arguments of {pid}")),
            }
        }
    }

    pub(super) fn matches_kind(
        kind: ListenerKind,
        names: &[&[u8]],
        args: &ProcArgs,
        needles: &PathNeedles,
        allowed_tmux: &[Vec<u8>],
    ) -> bool {
        match kind {
            ListenerKind::Tmux => {
                let named_tmux = names.iter().any(|n| is_tmux_name(n, allowed_tmux));
                if named_tmux && args.argv.get(1).is_some_and(|a| a.as_slice() == b"-N") {
                    return false;
                }
                if args.argv.windows(2).any(|w| w[0].as_slice() == b"-S" && needles.in_dir(&w[1])) {
                    return true;
                }
                if args.argv.iter().any(|arg| needles.mentions_tmux_sock(arg)) {
                    return true;
                }
                if named_tmux {
                    if let Some(w) = args.argv.windows(2).find(|w| w[0].as_slice() == b"-S") {
                        return needles.in_dir(&w[1]) || needles.mentions_tmux_sock(&w[1]);
                    }
                    return needles.is_default_tmux_dir();
                }
                false
            }
            ListenerKind::Daemon => {
                let named_mesimon = names.contains(&b"mesimon".as_slice());
                let client_subcmd = args.argv.iter().skip(1).any(|a| {
                    matches!(
                        a.as_slice(),
                        b"mcp"
                            | b"mod-bridge"
                            | b"hook"
                            | b"gate"
                            | b"approve"
                            | b"agent-brief"
                            | b"exec"
                            | b"agent-runtime"
                            | b"stop"
                            | b"doctor"
                            | b"clean"
                            | b"uninstall"
                            | b"open"
                    )
                });
                if named_mesimon && client_subcmd {
                    return false;
                }
                if args.argv.iter().any(|arg| needles.mentions_sock(arg)) {
                    return true;
                }
                args.argv.iter().skip(1).any(|a| a.as_slice() == b"daemon")
                    && (named_mesimon
                        || args.argv.iter().any(|a| a.as_slice() == b"--repo")
                        || needles.in_dir(args.argv.first().map(Vec::as_slice).unwrap_or(&[])))
            }
            ListenerKind::Codex => {
                if args.argv.iter().any(|arg| needles.mentions_sock(arg)) {
                    return true;
                }
                args.argv.iter().any(|a| a.as_slice() == b"agent-runtime")
                    || args
                        .argv
                        .windows(2)
                        .any(|w| w[0].as_slice() == b"--config" && w[1].ends_with(b".codex.json"))
            }
        }
    }

    fn matches_spec(
        spec: CandidateSpec,
        pid: i32,
        info: &ProcBsdShortInfo,
        args: &ProcArgs,
        needles: &PathNeedles,
        allowed_tmux: &[Vec<u8>],
    ) -> bool {
        let pidpath_base = proc_pidpath_basename(pid);
        let exec_base = basename(&args.exec_path);
        let argv0_base = args.argv.first().map(|a| basename(a)).unwrap_or(&[]);
        let pbsi_comm = c_str_bytes(&info.pbsi_comm);
        let mut names: Vec<&[u8]> = Vec::with_capacity(4);
        for candidate in [pidpath_base.as_deref().unwrap_or(&[]), exec_base, argv0_base, pbsi_comm]
        {
            if !candidate.is_empty() && !names.contains(&candidate) {
                names.push(candidate);
            }
        }
        match spec {
            CandidateSpec::One(kind) => matches_kind(kind, &names, args, needles, allowed_tmux),
            CandidateSpec::AnyEndpoint => {
                [ListenerKind::Tmux, ListenerKind::Daemon, ListenerKind::Codex]
                    .into_iter()
                    .any(|kind| matches_kind(kind, &names, args, needles, allowed_tmux))
            }
        }
    }

    fn short_bsd_info(pid: i32) -> Result<Option<ProcBsdShortInfo>> {
        if pid <= 0 {
            return Ok(None);
        }
        let mut info = MaybeUninit::<ProcBsdShortInfo>::zeroed();
        let size = size_of::<ProcBsdShortInfo>() as i32;
        // SAFETY: __error is the calling thread's errno; info is writable for size bytes.
        unsafe {
            *libc::__error() = 0;
        }
        let read = unsafe {
            libc::proc_pidinfo(pid, PROC_PIDT_SHORTBSDINFO, 0, info.as_mut_ptr().cast(), size)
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
        if info.pbsi_status == libc::SZOMB {
            return Ok(None);
        }
        Ok(Some(info))
    }

    fn is_foreign_privilege(info: &ProcBsdShortInfo, my_uid: libc::uid_t) -> bool {
        info.pbsi_uid != my_uid
            || info.pbsi_svuid != my_uid
            || (info.pbsi_flags & PROC_FLAG_PSUGID) != 0
    }

    fn has_live_same_uid_parent(info: &ProcBsdShortInfo, my_uid: libc::uid_t) -> Result<bool> {
        let Ok(ppid) = i32::try_from(info.pbsi_ppid) else { return Ok(false) };
        if ppid <= 1 || ppid as u32 == info.pbsi_pid {
            return Ok(false);
        }
        Ok(short_bsd_info(ppid)?.is_some_and(|p| !is_foreign_privilege(&p, my_uid)))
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
        let my_uid = unsafe { libc::geteuid() };
        let Some(info) = short_bsd_info(pid)? else { return Ok(false) };
        if is_foreign_privilege(&info, my_uid) {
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

    #[allow(clippy::too_many_arguments)]
    fn evaluate_pid(
        pid: i32,
        my_uid: libc::uid_t,
        info: &ProcBsdShortInfo,
        spec: CandidateSpec,
        needles: &PathNeedles,
        allowed_tmux: &[Vec<u8>],
        c_path: &CString,
        arg_buf: &mut Vec<u8>,
        evaluated: &mut HashSet<i32>,
        owners: &mut Vec<i32>,
    ) -> Result<()> {
        if !evaluated.insert(pid) {
            return Ok(());
        }
        let Some(args) = read_proc_args(pid, my_uid, arg_buf)? else { return Ok(()) };
        if !matches_spec(spec, pid, info, &args, needles, allowed_tmux) {
            return Ok(());
        }
        if pid_has_listener(pid, c_path)? {
            owners.push(pid);
        }
        Ok(())
    }

    pub fn owners(path: &Path, spec: CandidateSpec) -> Result<Vec<i32>> {
        const PROC_UID_ONLY: u32 = 4;
        let my_uid = unsafe { libc::geteuid() };
        let needles = PathNeedles::new(path);
        let c_path = CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: list passes aligned writable storage of the specified size.
        let pids = list(0i32, |buf, len| unsafe {
            libc::proc_listpids(PROC_UID_ONLY, libc::getuid(), buf, len)
        })?;
        ensure!(!pids.is_empty(), "unavailable process list");
        let allowed_tmux = allowed_tmux_names();
        let mut arg_buf = vec![0u8; PROCARGS_INIT];
        let mut owners = Vec::new();
        let mut evaluated = HashSet::with_capacity(pids.len());
        let mut deferred = Vec::new();
        for &pid in &pids {
            crate::opening::check()?;
            let Some(info) = short_bsd_info(pid)? else { continue };
            if is_foreign_privilege(&info, my_uid) {
                continue;
            }
            // Defer every embryonic pre-exec child whose same-UID parent (> 1)
            // is still alive and non-zombie before touching KERN_PROCARGS2 or
            // descriptors: fork1()/fdcopy() duplicates non-FD_CLOFORK sockets
            // into child_fp until exec's closeexec_locked() closes them (T-2185).
            if info.pbsi_flags & PROC_FLAG_EXEC == 0 && has_live_same_uid_parent(&info, my_uid)? {
                if let Ok(ppid) = i32::try_from(info.pbsi_ppid) {
                    deferred.push((pid, ppid));
                    continue;
                }
            }
            evaluate_pid(
                pid,
                my_uid,
                &info,
                spec,
                &needles,
                &allowed_tmux,
                &c_path,
                &mut arg_buf,
                &mut evaluated,
                &mut owners,
            )?;
        }
        for (pid, ppid) in deferred {
            crate::opening::check()?;
            let Some(info) = short_bsd_info(pid)? else { continue };
            if is_foreign_privilege(&info, my_uid) {
                continue;
            }
            if info.pbsi_flags & PROC_FLAG_EXEC == 0
                && i32::try_from(info.pbsi_ppid).ok() == Some(ppid)
            {
                if let Some(parent_info) =
                    short_bsd_info(ppid)?.filter(|p| !is_foreign_privilege(p, my_uid))
                {
                    // Ensure a parent spawned after proc_listpids is evaluated
                    // itself before skipping its pre-exec child.
                    if !evaluated.contains(&ppid) && parent_info.pbsi_flags & PROC_FLAG_EXEC != 0 {
                        evaluate_pid(
                            ppid,
                            my_uid,
                            &parent_info,
                            spec,
                            &needles,
                            &allowed_tmux,
                            &c_path,
                            &mut arg_buf,
                            &mut evaluated,
                            &mut owners,
                        )?;
                    }
                    if evaluated.contains(&ppid)
                        && short_bsd_info(ppid)?.is_some_and(|p| !is_foreign_privilege(&p, my_uid))
                    {
                        continue;
                    }
                }
            }
            evaluate_pid(
                pid,
                my_uid,
                &info,
                spec,
                &needles,
                &allowed_tmux,
                &c_path,
                &mut arg_buf,
                &mut evaluated,
                &mut owners,
            )?;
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

    pub fn owners(path: &Path, _spec: CandidateSpec) -> Result<Vec<i32>> {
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
    pub fn owners(_: &Path, _: CandidateSpec) -> Result<Vec<i32>> {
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
fn clofork_supported_on(raw: std::os::fd::RawFd) -> std::io::Result<bool> {
    const FD_CLOFORK: libc::c_int = 2;
    static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if let Some(&supported) = SUPPORTED.get() {
        return Ok(supported);
    }
    // SAFETY: F_GETFD and F_SETFD inspect and update only descriptor flags on raw.
    let flags = unsafe { libc::fcntl(raw, libc::F_GETFD) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error());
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
        if !supported
            && (readback & libc::FD_CLOEXEC) == 0
            && unsafe { libc::fcntl(raw, libc::F_SETFD, readback | libc::FD_CLOEXEC) } < 0
        {
            return Err(std::io::Error::last_os_error());
        }
        let _ = SUPPORTED.set(supported);
        return Ok(supported);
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
        return Ok(false);
    }
    Err(err)
}

/// Mark `fd` close-on-exec and (when the macOS kernel supports it) close-on-fork
/// so `fork1()`/`fdcopy()` in `posix_spawn` and `fork` never copies a live
/// socket into an embryonic child where a concurrent `PROC_PIDFDSOCKETINFO`
/// scan could race `closeexec_locked()` into setting `SS_DRAINING` (T-2185).
#[cfg(target_os = "macos")]
pub fn set_clofork(fd: &impl std::os::fd::AsFd) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    const FD_CLOFORK: libc::c_int = 2;
    let raw = fd.as_fd().as_raw_fd();
    let supported = clofork_supported_on(raw)?;
    let flags = unsafe { libc::fcntl(raw, libc::F_GETFD) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error());
    }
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
    let supported = clofork_supported_on(stream.as_raw_fd())?;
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
    use std::ffi::CString;
    use std::io::{ErrorKind, Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    const CHILD_FD_ENV: &str = "MESIMON_DRAIN2_CHILD_FD";
    const READY_FD_ENV: &str = "MESIMON_DRAIN2_READY_FD";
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
            drop(self.0.stdin.take());
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn spawn_listener_holder(exe: &Path, args: &[&str], listener: UnixListener) -> KillOnDrop {
        let dup_raw = unsafe { libc::dup(listener.as_raw_fd()) };
        assert!(dup_raw >= 0, "dup listener");
        let inherited = unsafe { OwnedFd::from_raw_fd(dup_raw) };
        let child = Command::new(exe)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn listener holder");
        drop(inherited);
        drop(listener);
        KillOnDrop(child)
    }

    #[test]
    fn clofork_unsupported_fallback_produces_valid_cloexec_clone() {
        const FD_CLOFORK: libc::c_int = 2;
        assert_eq!(
            clofork_supported_on(-1).expect_err("invalid fd must fail").raw_os_error(),
            Some(libc::EBADF)
        );
        let (a, mut b) = UnixStream::pair().expect("pair");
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
    fn endpoint_specific_absence_catches_busy_daemon_unlinked_codex_and_renamed_tmux() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        struct TempDir(PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = TempDir(PathBuf::from(format!(
            "/tmp/msmn-ep-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        )));
        std::fs::create_dir_all(&dir.0).expect("temp dir");

        // 1. Live `mesimon daemon` listener with a full backlog (128+ queued clients).
        let fake_mesimon = dir.0.join("mesimon");
        std::os::unix::fs::symlink("/bin/sh", &fake_mesimon).expect("symlink mesimon");
        let orch_sock = dir.0.join("orch.sock");
        let orch_listener = UnixListener::bind(&orch_sock).expect("bind orch.sock");
        let daemon_holder = spawn_listener_holder(&fake_mesimon, &["-s", "daemon"], orch_listener);
        let mut queued = Vec::new();
        for _ in 0..256 {
            match UnixStream::connect(&orch_sock) {
                Ok(s) => queued.push(s),
                Err(e) if e.kind() == ErrorKind::ConnectionRefused => break,
                // Sandbox blocks connect() on named paths with EPERM; backlog fill runs unsandboxed.
                Err(e) if e.kind() == ErrorKind::PermissionDenied => break,
                Err(e) => panic!("unexpected connect error filling backlog: {e}"),
            }
        }
        if !queued.is_empty() {
            assert!(
                matches!(
                    connect_probe(&orch_sock),
                    Ok(Err(ref e)) if e.kind() == ErrorKind::ConnectionRefused
                ),
                "128+ queued connections must saturate backlog"
            );
        }
        assert!(!crate::listener_absent_for(&orch_sock, ListenerKind::Daemon).unwrap());
        assert!(!crate::listener_absent(&orch_sock).unwrap());
        // Endpoint isolation: Codex and Tmux filters do not scan the daemon listener.
        assert!(crate::listener_absent_for(&orch_sock, ListenerKind::Codex).unwrap());
        drop(queued);
        drop(daemon_holder);
        let _ = std::fs::remove_file(&orch_sock);
        assert!(crate::listener_absent_for(&orch_sock, ListenerKind::Daemon).unwrap());

        // 2. Unlinked Codex app-server AND agent-runtime listeners (no test exemptions).
        let fake_codex = dir.0.join("codex");
        std::os::unix::fs::symlink("/bin/sh", &fake_codex).expect("symlink codex");
        let up_sock = dir.0.join("cdx-up.sock");
        let up_listener = UnixListener::bind(&up_sock).expect("bind cdx-up.sock");
        let listen_url = format!("unix://{}", up_sock.display());
        let codex_holder = spawn_listener_holder(
            &fake_codex,
            &["-s", "app-server", "--listen", &listen_url],
            up_listener,
        );
        std::fs::remove_file(&up_sock).expect("unlink cdx-up.sock");
        assert!(!crate::listener_absent_for(&up_sock, ListenerKind::Codex).unwrap());
        assert!(!crate::listener_absent(&up_sock).unwrap());
        drop(codex_holder);
        assert!(crate::listener_absent_for(&up_sock, ListenerKind::Codex).unwrap());

        let proxy_sock = dir.0.join("cdx-proxy.sock");
        let proxy_listener = UnixListener::bind(&proxy_sock).expect("bind cdx-proxy.sock");
        let cfg_arg = dir.0.join("session.codex.json");
        let runtime_holder = spawn_listener_holder(
            &fake_mesimon,
            &["-s", "agent-runtime", "--config", cfg_arg.to_str().unwrap()],
            proxy_listener,
        );
        std::fs::remove_file(&proxy_sock).expect("unlink cdx-proxy.sock");
        assert!(!crate::listener_absent_for(&proxy_sock, ListenerKind::Codex).unwrap());
        drop(runtime_holder);
        assert!(crate::listener_absent_for(&proxy_sock, ListenerKind::Codex).unwrap());

        // 3. Symlinked `tmux -> tmux-real` and removed custom binary after socket rename.
        let tmux_real = dir.0.join("tmux-real");
        std::fs::copy("/bin/sh", &tmux_real).expect("copy sh to tmux-real");
        let tmux_link = dir.0.join("tmux");
        std::os::unix::fs::symlink(&tmux_real, &tmux_link).expect("symlink tmux -> tmux-real");
        let tmux_sock = dir.0.join("tmux.sock");
        let tmux_listener = UnixListener::bind(&tmux_sock).expect("bind tmux.sock");
        let tmux_holder = spawn_listener_holder(
            &tmux_link,
            &["-s", "--", "-S", tmux_sock.to_str().unwrap(), "-f", "/dev/null", "-D"],
            tmux_listener,
        );
        // Remove the symlink AND rename the socket; KERN_PROCARGS2 `-S <dir>/tmux.sock` still matches.
        std::fs::remove_file(&tmux_link).expect("remove tmux symlink");
        let tmux_alt = dir.0.join("tmux-alt.sock");
        std::fs::rename(&tmux_sock, &tmux_alt).expect("rename tmux.sock");
        assert_eq!(
            owners_for(&tmux_sock, ListenerKind::Tmux).unwrap(),
            vec![tmux_holder.0.id() as i32]
        );
        assert!(!crate::listener_absent_for(&tmux_sock, ListenerKind::Tmux).unwrap());
        // Unrelated personal tmux without `-S` in this dir is never matched.
        let personal_args = platform::ProcArgs {
            exec_path: b"/opt/homebrew/bin/tmux".to_vec(),
            argv: vec![b"tmux".to_vec(), b"new-session".to_vec(), b"-s".to_vec(), b"work".to_vec()],
        };
        assert!(!platform::matches_kind(
            ListenerKind::Tmux,
            &[b"tmux"],
            &personal_args,
            &platform::PathNeedles::new(&tmux_sock),
            &platform::allowed_tmux_names(),
        ));
        drop(tmux_holder);
        assert!(crate::listener_absent_for(&tmux_sock, ListenerKind::Tmux).unwrap());
    }

    #[test]
    fn ss_draining_fail_before_and_two_prong_fix_after() {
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

        // 0. pid_owns check.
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
        // FD_CLOEXEC | FD_CLOFORK (0x3) on kernels supporting FD_CLOFORK and
        // strip the descriptors AT fork() BEFORE exec() (contrasted against a
        // plain FD_CLOEXEC-only descriptor).
        let (clofork_a, mut clofork_b) = UnixStream::pair().expect("clofork pair");
        let kernel_supports_clofork =
            clofork_supported_on(clofork_a.as_raw_fd()).expect("probe clofork support");
        set_clofork(&clofork_a).expect("set_clofork a");
        set_clofork(&clofork_b).expect("set_clofork b");
        let mut clofork_tx = try_clone_clofork(&clofork_a).expect("try_clone_clofork a");
        let expected_flags = if kernel_supports_clofork { BOTH } else { libc::FD_CLOEXEC };
        assert_eq!(
            unsafe { libc::fcntl(clofork_a.as_raw_fd(), libc::F_GETFD) } & expected_flags,
            expected_flags
        );
        assert_eq!(
            unsafe { libc::fcntl(clofork_tx.as_raw_fd(), libc::F_GETFD) } & expected_flags,
            expected_flags
        );

        let (mut plain_tx, mut plain_rx) = UnixStream::pair().expect("plain pair");
        plain_tx.set_write_timeout(Some(Duration::from_secs(2))).expect("plain write timeout");
        plain_tx.set_read_timeout(Some(Duration::from_secs(2))).expect("plain read timeout");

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

        // 3. PRONG 2 FIX-AFTER PROOF: run the EXACT SAME unguarded non-FD_CLOFORK
        // socket + exec'd dup+close child attack from step 1, while scanning with
        // production `owners_for` / `owners` across all endpoints. Assert every
        // scan returns `Ok(vec![])` (never ignoring scan errors!) and zero EBADF.
        plain_rx.set_read_timeout(Some(Duration::from_secs(5))).expect("plain rx timeout");
        clofork_b.set_read_timeout(Some(Duration::from_secs(5))).expect("clofork rx timeout");
        let attack_child = KillOnDrop(spawn_dup_close_child(&plain_tx));
        let target_scans = (scans_to_poison * 10).clamp(60, 150);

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
                let found = owners(&absent_path)
                    .unwrap_or_else(|e| panic!("round {round} owners scan failed: {e:#}"));
                assert!(found.is_empty(), "absent socket cannot have an owner");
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
