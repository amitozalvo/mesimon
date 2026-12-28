//! Explicit daemon control from the CLI.

use std::io::ErrorKind;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use mesimon_core::command::{Command, Envelope, Response, PROTOCOL_VERSION};
use mesimon_core::text::scrub_text;
use mesimon_core::Principal;
use rustix::fs::{flock, open, FlockOperation, Mode, OFlags};
use rustix::io::Errno;

use crate::oneshot::{Fault, Line};
use crate::paths::project_key;
use crate::Paths;

const STOP_WAIT: Duration = Duration::from_secs(10);

/// Shut down an existing daemon and wait for its socket and lock to clear.
/// Returns `false` when there is no running daemon for this board.
pub fn stop(repo: &Path) -> Result<bool> {
    stop_at(&Paths::for_repo(repo)?, false)
}

/// Why a daemon is not stopped by a caller that needs to know whose it is.
pub(crate) const UNNAMED: &str = "the background process there does not say which project it is \
     for; it may be from another version of mesimon";

/// [`stop`] for a board known by its runtime directory alone. One that says it
/// is another board's is never stopped; `named` refuses one that does not say,
/// as a daemon of another protocol does not.
pub(crate) fn stop_at(paths: &Paths, named: bool) -> Result<bool> {
    if !paths.private_runtime_exists()? {
        return Ok(false);
    }
    let sock = paths.orch_sock();
    match std::fs::symlink_metadata(&sock) {
        Ok(meta) => {
            ensure!(meta.file_type().is_socket(), "{} is not a socket", sock.display());
            // A second name for it is another board's own.
            ensure!(meta.nlink() == 1, "{} is a socket used elsewhere too", sock.display());
        }
        Err(e) if e.kind() == ErrorKind::NotFound => return no_listener(paths),
        Err(e) => return Err(e).context("inspect daemon socket"),
    }

    let deadline = Instant::now() + STOP_WAIT;
    match shut_down(paths, &sock, named)? {
        Ok(Response::Ok) => {}
        Err(Fault::Connect(e))
            if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) =>
        {
            return no_listener(paths);
        }
        Err(Fault::Closed) => {} // Another client may already be shutting it down.
        Err(Fault::Receive(e))
            if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) =>
        {
            bail!("daemon did not acknowledge shutdown within {} s", STOP_WAIT.as_secs());
        }
        Ok(Response::Err { message }) => bail!("daemon refused shutdown: {}", scrub_text(&message)),
        Ok(other) => bail!("unexpected shutdown response: {}", scrub_text(&format!("{other:?}"))),
        Err(fault) => bail!("shutdown request failed: {}", scrub_text(&format!("{fault:?}"))),
    }

    let lock = paths.lock_file();
    loop {
        if !sock.try_exists().context("check daemon socket after shutdown")? && !lock_held(&lock)? {
            return Ok(true);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(
            !remaining.is_zero(),
            "daemon did not finish shutting down in {} s",
            STOP_WAIT.as_secs()
        );
        std::thread::sleep(remaining.min(Duration::from_millis(50)));
    }
}

/// Whether a daemon that answered the hello is this board's, by its own word:
/// `false` where it does not say, as v0.1.0-beta.9 did not, or says it in
/// another protocol. One that names another project is an error.
pub(crate) fn is_ours(paths: &Paths, version: u32, repo_root: &str) -> Result<bool> {
    if repo_root.is_empty() {
        return Ok(false);
    }
    ensure!(
        project_key(Path::new(repo_root)) == paths.proj16,
        "the background process there is another board's, {}",
        scrub_text(repo_root)
    );
    Ok(version == PROTOCOL_VERSION)
}

/// Ask who listens, and tell that one to stop. The two go down one connection,
/// so a socket moved in between changes nothing.
fn shut_down(paths: &Paths, sock: &Path, named: bool) -> Result<Result<Response, Fault>> {
    let open = || Line::open(sock, Some(STOP_WAIT), Some(STOP_WAIT));
    let ask = |command| Envelope { principal: Principal::Local, command };
    let mut line = match open() {
        Ok(line) => line,
        Err(fault) => return Ok(Err(fault)),
    };
    let hello = Command::Hello { version: PROTOCOL_VERSION, client: "mesimon-stop".into() };
    match line.ask(&ask(hello)) {
        Ok(Response::Hello { version, repo_root, .. }) => {
            ensure!(is_ours(paths, version, &repo_root)? || !named, "{UNNAMED}");
        }
        Err(Fault::Closed) => return Ok(Err(Fault::Closed)), // It is going already.
        _ if named => bail!("{UNNAMED}"),
        // A daemon of another protocol hangs up on the hello.
        _ => match open() {
            Ok(again) => line = again,
            Err(fault) => return Ok(Err(fault)),
        },
    }
    Ok(line.ask(&ask(Command::Shutdown)))
}

fn no_listener(paths: &Paths) -> Result<bool> {
    ensure!(
        !lock_held(&paths.lock_file())?,
        "daemon holds the lock but is not accepting connections"
    );
    Ok(false)
}

fn lock_held(lock: &Path) -> Result<bool> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let file = match open(lock, flags, Mode::empty()) {
        Ok(file) => std::fs::File::from(file),
        Err(Errno::NOENT) => return Ok(false),
        Err(e) => return Err(e).context("open daemon lock"),
    };
    ensure!(file.metadata()?.is_file(), "{} is not a regular file", lock.display());
    // The daemon keeps the lockfile's inode across restarts. Probe its flock
    // with a shared lock and release it immediately, without changing the file.
    match flock(&file, FlockOperation::NonBlockingLockShared) {
        Ok(()) => {
            flock(&file, FlockOperation::Unlock).context("release daemon lock probe")?;
            Ok(false)
        }
        Err(Errno::WOULDBLOCK) => Ok(true),
        Err(e) => Err(e).context("probe daemon lock"),
    }
}
