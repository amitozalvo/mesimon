//! The two directory entries are a recoverable state machine. Both listeners
//! retain their original bind address, even after an exclusive rename.
use super::*;
use anyhow::ensure;
use std::collections::HashMap;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::time::{Duration, Instant};

const ALT: &str = "tmux-alt.sock";
fn alternate(path: &Path) -> PathBuf {
    path.with_file_name(ALT)
}

type FileId = (u64, u64);
fn entry(path: &Path) -> Result<Option<FileId>> {
    match path.symlink_metadata() {
        Ok(m) => {
            ensure!(
                m.file_type().is_socket() && m.nlink() == 1 && m.uid() == unsafe { libc::getuid() },
                "unsafe private server name"
            );
            Ok(Some((m.dev(), m.ino())))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Server {
    pub path: PathBuf,
    pub pid: i32,
    file: FileId,
}

impl Server {
    pub fn verify(&self) -> Result<()> {
        ensure!(
            entry(&self.path)? == Some(self.file)
                && server_pid(&self.path) == Some(self.pid as u32),
            "private server changed"
        );
        Ok(())
    }
}

fn probe(path: &Path, bound: &Path, owners: &[i32]) -> Result<Option<Server>> {
    let Some(file) = entry(path)? else { return Ok(None) };
    match connect_probe(path) {
        Ok(Ok(())) => (),
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => return Ok(None),
        Ok(Err(e)) => return Err(e.into()),
        Err(e) => bail!("cannot inspect private server: {e:?}"),
    }
    ensure!(answers(path), "private server is busy");
    let out =
        opening::output(client_at(path).args(["display-message", "-p", "#{pid} #{socket_path}"]))?;
    ensure!(out.status.success(), "private server did not answer");
    let text = std::str::from_utf8(&out.stdout)?;
    let (pid, reported) = text.trim_end().split_once(' ').context("missing server identity")?;
    let pid = pid.parse()?;
    ensure!(
        Path::new(reported) == bound && owners.contains(&pid),
        "the tmux server at {} is another board's",
        path.display()
    );
    let route = Server { path: path.to_owned(), pid, file };
    ensure!(entry(path)? == Some(file), "server name changed");
    Ok(Some(route))
}

struct Survey {
    main: Option<Server>,
    other: Option<Server>,
    missing: Option<i32>,
}

fn survey(sock: &Path) -> Result<Survey> {
    let owners = listener::owners_for(sock, ListenerKind::Tmux)?;
    ensure!(owners.len() <= 2, "more than two private servers");
    let main = probe(sock, sock, &owners)?;
    let other =
        if sock.ends_with("tmux.sock") { probe(&alternate(sock), sock, &owners)? } else { None };
    let known = main.iter().chain(&other).map(|s| s.pid).collect::<Vec<_>>();
    let mut unseen = owners.into_iter().filter(|p| !known.contains(p));
    let missing = unseen.next();
    ensure!(
        unseen.next().is_none() && !(known.len() == 2 && known[0] == known[1]),
        "ambiguous private servers"
    );
    Ok(Survey { main, other, missing })
}

impl Survey {
    // With one missing listener there can be at most one named neighbour.
    // Its route is usable even when the missing one cannot be recovered.
    fn neighbour(&self) -> Option<&Server> {
        self.missing?;
        self.main.as_ref().or(self.other.as_ref())
    }

    fn check_order(&self, pid: i32) -> Result<()> {
        if let Some(named) = self.neighbour() {
            ensure!(
                birth(pid)? < birth(named.pid)?,
                "alternate server lost or busy; refusing reverse recovery"
            );
        }
        Ok(())
    }
}

/// Inspect only. Never repair, rename, spawn or retire a server from doctor
/// or clean. A partial inventory cannot authorize a destructive clean.
pub fn inspect_servers(sock: &Path, state: &Path) -> Result<Vec<Server>> {
    let s = survey(sock)?;
    if let Some(pid) = s.missing {
        s.check_order(pid)?;
        rebind::check(pid, sock, &state.join("tmux.conf"), false)
            .with_context(|| format!("cannot verify live listener {pid}; retry after it exits"))?;
        ensure!(
            s.main.is_some() || entry(sock)?.is_none(),
            "live server {pid} unavailable or busy"
        );
        bail!("live server {pid} lost its name; retry after recovery or server exit");
    }
    let servers: Vec<_> = s.main.into_iter().chain(s.other).collect();
    session_routes(&servers)?;
    Ok(servers)
}

/// Used by readers that do not own the daemon's routing cache. Never guess
/// from a bare %pane, which both servers may have allocated.
pub fn socket_for_pane(sock: &Path, key: &str) -> Option<PathBuf> {
    let (pid, pane) = key.split_once(':')?;
    pane.strip_prefix('%')?.parse::<u32>().ok()?;
    let pid = pid.parse::<u32>().ok()?;
    [sock.to_owned(), alternate(sock)]
        .into_iter()
        .find(|p| listening(p) && server_pid(p) == Some(pid))
}

#[derive(Default, Clone)]
pub(super) struct Routes {
    servers: Vec<Server>,
    names: HashMap<String, i32>,
    // An incomplete inventory forbids starts and all board-wide reads.
    // Only exact targets on a positively identified neighbour are usable.
    incomplete: bool,
}

impl Routes {
    fn unchanged(&self, sock: &Path) -> bool {
        !self.incomplete
            && self.servers.len() == 1
            && self.servers.iter().all(|s| entry(&s.path).is_ok_and(|id| id == Some(s.file)))
            && (!sock.ends_with("tmux.sock") || {
                let unused =
                    if self.servers[0].path == sock { alternate(sock) } else { sock.to_owned() };
                !unused.exists()
            })
    }

    fn for_target(&self, target: &str) -> Result<&Server> {
        let raw = target.trim_start_matches('=');
        let pid = if let Some((pid, _)) = raw.split_once(":%") {
            Some(pid.parse::<i32>()?)
        } else {
            ensure!(!raw.starts_with('%') || self.servers.len() == 1, "ambiguous physical pane");
            self.names.get(raw.split(':').next().unwrap_or_default()).copied()
        };
        ensure!(!self.incomplete || pid.is_some(), "unverified session target");
        self.servers
            .iter()
            .find(|s| pid.is_none_or(|p| p == s.pid))
            .context("pane server unavailable")
    }
}

impl TmuxBackend {
    pub(super) fn remember_start(&self, pid: i32) -> Result<()> {
        let file = entry(&self.sock)?.context("new listener disappeared")?;
        let route = Server { path: self.sock.clone(), pid, file };
        route.verify()?;
        self.routes.write().unwrap_or_else(|e| e.into_inner()).servers = vec![route];
        Ok(())
    }

    fn routes(&self) -> Routes {
        self.routes.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(super) fn target_path(&self, target: &str) -> Result<PathBuf> {
        let routes = self.routes();
        if routes.servers.is_empty() && !routes.incomplete {
            return Ok(self.sock.clone());
        }
        let route = routes.for_target(target)?;
        ensure!(entry(&route.path)? == Some(route.file), "server name changed");
        Ok(route.path.clone())
    }

    pub(super) fn paths(&self) -> Result<Vec<PathBuf>> {
        let routes = self.routes();
        ensure!(!routes.incomplete, "private server under inspection");
        if routes.servers.is_empty() {
            return Ok(vec![self.sock.clone()]);
        }
        routes
            .servers
            .iter()
            .map(|s| {
                ensure!(entry(&s.path)? == Some(s.file), "private server name changed");
                Ok(s.path.clone())
            })
            .collect()
    }

    pub(super) fn recover(&self) -> Result<bool> {
        let cached = self.routes();
        if cached.unchanged(&self.sock) && cached.servers.iter().all(|s| answers(&s.path)) {
            return Ok(true);
        }
        let mut neighbour = None;
        let result = survey(&self.sock).and_then(|s| {
            neighbour = s.neighbour().cloned();
            self.discover(&cached, s)
        });
        let next = match result {
            Ok(next) => next,
            Err(e) => {
                // Never retain stale routes after a failed scan. A single
                // neighbour from this scan may still serve existing panes.
                let mut partial = Routes { incomplete: true, ..Routes::default() };
                if let Some(server) = neighbour {
                    if let Ok(names) = sessions(&server.path) {
                        partial.names = names.lines().map(|n| (n.to_owned(), server.pid)).collect();
                        partial.servers.push(server);
                    }
                }
                *self.routes.write().unwrap_or_else(|e| e.into_inner()) = partial;
                return Err(e);
            }
        };
        let alive = !next.servers.is_empty();
        *self.routes.write().unwrap_or_else(|e| e.into_inner()) = next;
        Ok(alive)
    }

    fn discover(&self, cached: &Routes, mut s: Survey) -> Result<Routes> {
        if let Some(pid) = s.missing {
            s.check_order(pid)?;
            ensure!(
                !cached.servers.iter().any(|r| r.pid == pid && r.path != self.sock),
                "alternate server lost"
            );
            if s.main.is_none() && entry(&self.sock)?.is_some() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "private server is busy",
                )
                .into());
            }
            opening::repairing();
            opening::check()?;
            self.private_runtime()?;
            rebind::check(pid, &self.sock, &self.conf, false)?;
            if let Some(second) = s.main.take() {
                ensure!(s.other.is_none(), "third server");
                rebind::check(second.pid, &self.sock, &self.conf, false)?;
                self.move_second(&second)?;
            }
            self.rebind(pid)?;
            s = survey(&self.sock)?;
            ensure!(
                s.missing.is_none() && s.main.as_ref().is_some_and(|m| m.pid == pid),
                "rebind changed owner"
            );
        }
        let servers: Vec<_> = s.main.into_iter().chain(s.other).collect();
        let names = session_routes(&servers)?;
        Ok(Routes { servers, names, incomplete: false })
    }

    fn move_second(&self, second: &Server) -> Result<()> {
        let alt = alternate(&self.sock);
        ensure!(entry(&alt)?.is_none(), "alternate name occupied");
        second.verify()?;
        if sessions(&second.path)?.is_empty() {
            let out = opening::output(client_at(&second.path).args([
                "set-option",
                "-s",
                "exit-empty",
                "on",
            ]))?;
            ensure!(out.status.success(), "cannot retire empty server");
            let until = opening::deadline(SERVER_START_WAIT);
            loop {
                if !listener::pid_owns(second.pid, &self.sock)? {
                    let Some(file) = entry(&self.sock)? else { return Ok(()) };
                    ensure!(file == second.file, "retired name changed");
                    // XNU sets P_LEXIT (ESRCH to proc_pidinfo) in exit1() before
                    // fdfree() closes the listening socket; wait out fdfree() on
                    // the verified inode before unlinking.
                    if !listening(&self.sock) {
                        std::fs::remove_file(&self.sock)?;
                        return Ok(());
                    }
                }
                if sessions(&self.sock).is_ok_and(|names| !names.is_empty()) {
                    break;
                }
                ensure!(Instant::now() < until, "empty server still present");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        second.verify()?;
        opening::check()?;
        rename_exclusive(&self.sock, &alt)?;
        let moved = Server { path: alt, ..second.clone() };
        moved.verify()
    }
}

fn sessions(path: &Path) -> Result<String> {
    let out = opening::output(client_at(path).args(["list-sessions", "-F", "#{session_name}"]))?;
    ensure!(out.status.success(), "incomplete session list");
    Ok(String::from_utf8(out.stdout)?)
}

fn rename_exclusive(src: &Path, dst: &Path) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let a = std::ffi::CString::new(src.as_os_str().as_bytes())?;
    let b = std::ffi::CString::new(dst.as_os_str().as_bytes())?;
    // SAFETY: both names are live C strings; neither syscall replaces a destination.
    // musl omits the renameat2 C wrapper and exposes only SYS_renameat2.
    #[cfg(target_os = "macos")]
    let rc = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let rc = unsafe {
        let flags: libc::c_uint = libc::RENAME_NOREPLACE;
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            flags,
        ) as libc::c_int
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn birth(pid: i32) -> Result<u64> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = std::mem::size_of_val(&info) as i32;
    // SAFETY: read only a complete BSD process record.
    let n = unsafe {
        libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size)
    };
    ensure!(n == size, "incomplete process identity");
    let info = unsafe { info.assume_init() };
    Ok(info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}
#[cfg(target_os = "linux")]
fn birth(pid: i32) -> Result<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    Ok(stat
        .rsplit_once(')')
        .and_then(|(_, s)| s.split_whitespace().nth(19))
        .context("missing process start")?
        .parse()?)
}

#[cfg(test)]
#[test]
fn a_pane_number_alone_cannot_choose_between_servers() {
    let routes = Routes {
        servers: vec![
            Server { path: "tmux.sock".into(), pid: 10, file: (1, 2) },
            Server { path: ALT.into(), pid: 11, file: (1, 3) },
        ],
        names: HashMap::from([("ticket".to_string(), 11)]),
        incomplete: false,
    };
    for name in ["=ticket:0.0", "ticket", "11:%0"] {
        assert_eq!(routes.for_target(name).unwrap().pid, 11);
    }
    assert_eq!(routes.for_target("10:%0").unwrap().pid, 10);
    assert!(routes.for_target("%0").is_err());
    assert!(routes.for_target("12:%0").is_err());
}

fn session_routes(servers: &[Server]) -> Result<HashMap<String, i32>> {
    let mut names = HashMap::new();
    if servers.len() > 1 {
        for server in servers {
            for name in sessions(&server.path)?.lines() {
                let prior = names.insert(name.to_string(), server.pid);
                ensure!(prior.is_none(), "duplicate session across private servers");
            }
        }
    }
    Ok(names)
}

#[cfg(test)]
#[test]
fn rename_exclusive_refuses_an_existing_destination() {
    let dir = std::env::temp_dir().join(format!(
        "msmn-rename-excl-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("src");
    let dst = dir.join("dst");
    std::fs::write(&src, "one").unwrap();
    std::fs::write(&dst, "two").unwrap();

    let err = rename_exclusive(&src, &dst).unwrap_err();
    assert_eq!(
        err.downcast_ref::<std::io::Error>().map(std::io::Error::kind),
        Some(std::io::ErrorKind::AlreadyExists)
    );
    assert_eq!(std::fs::read_to_string(&src).unwrap(), "one");
    assert_eq!(std::fs::read_to_string(&dst).unwrap(), "two");

    let fresh = dir.join("fresh");
    rename_exclusive(&src, &fresh).unwrap();
    assert!(!src.exists());
    assert_eq!(std::fs::read_to_string(&fresh).unwrap(), "one");
    std::fs::remove_dir_all(&dir).ok();
}
