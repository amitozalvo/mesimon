//! Explicit daemon control from the CLI.

use std::io::ErrorKind;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};
use mesimon_core::command::{Command, Envelope, Response};
use mesimon_core::text::scrub_text;
use mesimon_core::Principal;
use rustix::fs::{flock, open, FlockOperation, Mode, OFlags};
use rustix::io::Errno;

use crate::oneshot::{one_shot, Fault};
use crate::Paths;

const STOP_WAIT: Duration = Duration::from_secs(10);

/// Shut down an existing daemon and wait for its socket and lock to clear.
/// Returns `false` when there is no running daemon for this board.
pub fn stop(repo: &Path) -> Result<bool> {
    stop_at(&Paths::for_repo(repo)?)
}

/// [`stop`] for a board known by its runtime directory alone.
pub(crate) fn stop_at(paths: &Paths) -> Result<bool> {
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
    let request = Envelope { principal: Principal::Local, command: Command::Shutdown };
    match one_shot(&sock, &request, Some(STOP_WAIT), Some(STOP_WAIT)) {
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
