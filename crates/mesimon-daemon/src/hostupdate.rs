//! Restarting mesimon, or installing a release and restarting onto it, from
//! the person's paired device (T-1994): the board's `U` and its update offer,
//! for a person away from the keyboard.
//!
//! The release check and its install belong to the board's release module
//! (`mesimon-tui`'s `release.rs`), which this crate cannot name. The `mesimon`
//! binary hands the two in as `mesimon daemon` starts ([`set_releases`]). A
//! daemon given none, the in-process e2e daemon or a unit test, offers no
//! release and installs nothing; a restart onto the file at its own path
//! works all the same.
//!
//! The restart itself is the daemon's ordinary shutdown, followed by a
//! detached successor on the same path once the lock and the sockets are
//! gone ([`respawn`]). A board attached to it reads `restarting` on its next
//! snapshot and takes its own `U` road; one that misses it finds the
//! successor when it reconnects, as after any daemon restart.

use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// The release this machine's board offers, as its release check last heard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub tag: String,
    /// Homebrew installed this binary: `brew upgrade mesimon` installs it,
    /// never a download.
    pub brew: bool,
}

/// The board's release check, as the `mesimon` binary hands it in.
#[derive(Debug, Clone, Copy)]
pub struct Releases {
    /// The offer now, read from the machine's shared stamp: no request.
    pub offer: fn() -> Option<Offer>,
    /// Fetch `tag`, verify its published checksum, prove it runs and put it
    /// at our own path: the board's own install, and the same refusals.
    pub install: fn(&str) -> Result<(), String>,
}

static RELEASES: OnceLock<Releases> = OnceLock::new();

/// Called once, before the daemon starts, by the binary that has the
/// release check. A second call is ignored.
pub fn set_releases(releases: Releases) {
    let _ = RELEASES.set(releases);
}

pub(crate) fn releases() -> Option<Releases> {
    RELEASES.get().copied()
}

/// How long the offer read off the stamp is reused: the board's own check
/// asks every half hour, and a phone's board is built far more often.
const OFFER_KEPT: Duration = Duration::from_secs(30);

/// How long a board attached here has to read `restarting` before the
/// daemon stops: a snapshot round trip, with room for a busy writer.
pub(crate) const BOARDS_TOLD: Duration = Duration::from_millis(800);

/// What a restart a person asked for is doing, and what became of the last.
#[derive(Debug, Default)]
pub(crate) struct Restart {
    /// The worker is fetching this release, or proving the binary runs.
    pub(crate) working: Option<Stage>,
    /// The binary was proven: stop at this moment, once boards were told.
    pub(crate) due: Option<Instant>,
    /// The shutdown under way is this restart's: a successor follows it.
    pub(crate) respawn: bool,
    /// Why the last restart restarted nothing, until the next one is asked.
    pub(crate) failed: Option<String>,
    /// The offer as last read, and when.
    offer: std::cell::RefCell<Option<(Instant, Option<Offer>)>>,
    /// The release check this daemon reads: the one handed in, or a test's.
    pub(crate) releases: Option<Releases>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    Installing,
    Restarting,
}

impl Stage {
    pub(crate) fn word(self) -> &'static str {
        match self {
            Stage::Installing => "installing",
            Stage::Restarting => "restarting",
        }
    }
}

impl Restart {
    pub(crate) fn releases(&self) -> Option<Releases> {
        self.releases.or_else(releases)
    }

    /// The offer, read again once [`OFFER_KEPT`] has passed.
    pub(crate) fn offer(&self) -> Option<Offer> {
        let releases = self.releases()?;
        let mut kept = self.offer.borrow_mut();
        if let Some((_, offer)) = kept.as_ref().filter(|(at, _)| at.elapsed() < OFFER_KEPT) {
            return offer.clone();
        }
        let offer = (releases.offer)();
        *kept = Some((Instant::now(), offer.clone()));
        offer
    }

    /// A restart is asked for or under way.
    pub(crate) fn busy(&self) -> bool {
        self.working.is_some() || self.due.is_some() || self.respawn
    }

    /// The word a phone's board shows for a restart under way.
    pub(crate) fn stage(&self) -> Option<Stage> {
        self.working.or((self.due.is_some() || self.respawn).then_some(Stage::Restarting))
    }
}

/// May this daemon restart itself? Only one mesimon started for itself,
/// as a board's own restart asks (`build_skew` in the board's client): a
/// person's foreground `mesimon daemon --repo` is never stopped under them,
/// and the seams that pin a test's daemon keep it pinned.
pub(crate) fn restartable(detached: bool) -> bool {
    detached
        && std::env::var_os("MESIMON_NO_DAEMON_RESTART").is_none()
        && std::env::var_os("MESIMON_DAEMON_EXE").is_none()
}

/// The worker's whole job: install `release` when one is named, then prove
/// the file at `exe` runs. From a phone there is no way back from a binary
/// that will not start, so nothing stops until this says yes.
pub(crate) fn prepare(
    exe: &Path,
    release: Option<(&str, Releases)>,
) -> Result<(), String> {
    if let Some((tag, releases)) = release {
        (releases.install)(tag)?;
    }
    runs(exe)
}

/// `exe --version`, and its status.
fn runs(exe: &Path) -> Result<(), String> {
    let out = std::process::Command::new(exe)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|_| "the new mesimon would not start".to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err("the new mesimon would not start".into())
    }
}

/// The successor: a detached daemon on the same path, started once this one
/// released its lock and removed its sockets, so it is not a flock loser.
/// It finds [`PAIRED_MARK`] beside its state and takes the press that asked
/// for it as the person's use of Remote Control ([`take_paired_mark`]).
pub(crate) fn respawn(repo_root: &Path, state_dir: &Path) {
    let _ = std::fs::write(state_dir.join(PAIRED_MARK), "");
    if let Err(e) = crate::spawn_detached(repo_root) {
        eprintln!("mesimon: restart could not start the next daemon: {e:#}");
    }
}

/// The file a restart asked from a paired device leaves for its successor:
/// that press was the person using Remote Control, so the successor holds
/// the machine awake as the daemon it replaces did (T-1994).
pub(crate) const PAIRED_MARK: &str = "restarted-for-paired";

/// How old a mark may be and still be this restart's: a successor starts
/// within seconds, and a mark a failed start left must not wake a later one.
const PAIRED_MARK_FRESH: Duration = Duration::from_secs(120);

/// Whether this daemon is the successor of a restart a paired device asked
/// for. The mark is taken: read once, whatever its age.
pub(crate) fn take_paired_mark(state_dir: &Path) -> bool {
    let path = state_dir.join(PAIRED_MARK);
    let Ok(meta) = std::fs::metadata(&path) else { return false };
    let _ = std::fs::remove_file(&path);
    meta.modified().ok().and_then(|at| at.elapsed().ok()).is_some_and(|age| age < PAIRED_MARK_FRESH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_binary_that_does_not_run_is_never_restarted_onto() {
        let dir = std::env::temp_dir().join(format!("msmn-hostupdate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ok = dir.join("ok");
        let bad = dir.join("bad");
        std::fs::write(&ok, "#!/bin/sh\necho mesimon 9.9.9\n").unwrap();
        std::fs::write(&bad, "#!/bin/sh\nexit 3\n").unwrap();
        for p in [&ok, &bad] {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(prepare(&ok, None), Ok(()));
        let refused = Releases { offer: || None, install: |_| Err("refused".into()) };
        assert_eq!(prepare(&ok, Some(("v1", refused))), Err("refused".into()));
        assert_eq!(prepare(&bad, None), Err("the new mesimon would not start".into()));
        assert!(prepare(&dir.join("gone"), None).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_fresh_mark_makes_a_successor_of_a_paired_restart() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!take_paired_mark(dir.path()), "an ordinary start");
        std::fs::write(dir.path().join(PAIRED_MARK), "").unwrap();
        assert!(take_paired_mark(dir.path()));
        assert!(!take_paired_mark(dir.path()), "taken once");
        let stale = dir.path().join(PAIRED_MARK);
        std::fs::write(&stale, "").unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(600);
        std::fs::File::options().write(true).open(&stale).unwrap().set_modified(old).unwrap();
        assert!(!take_paired_mark(dir.path()), "a mark a failed start left");
        assert!(!stale.exists(), "and it is gone");
    }

    #[test]
    fn a_restart_reads_restarting_from_its_proof_to_its_end() {
        let mut r = Restart::default();
        assert!(!r.busy() && r.stage().is_none());
        r.working = Some(Stage::Installing);
        assert_eq!(r.stage(), Some(Stage::Installing));
        r.working = None;
        r.due = Some(Instant::now());
        assert_eq!(r.stage().map(Stage::word), Some("restarting"));
        r.due = None;
        r.respawn = true;
        assert!(r.busy());
        assert_eq!(r.stage(), Some(Stage::Restarting));
    }
}
