//! `queue.json`: the ask queue's STARTS and WAKES, so a daemon restart does
//! not lose a column's worth of parked sessions (T-418: an agent's
//! `pkill -f "mesimon daemon"` after a rebuild dropped twenty queued BACKLOG
//! starts, silently).
//!
//! A person's queued words at a staged launch also survive, bound to its
//! session and birth time. After a restart they wait for explicit review.
//! Only the seats a restart can still honour are written. A `Pane` entry is
//! words owed to a pane the next daemon "no longer understands"
//! (`Daemon::owed`'s parked words): the pane's state is re-derived at
//! Low confidence and the paste may land in a box mid-turn, so it dies with
//! the process as before. A `Start` has no pane at all — the title and the
//! words are the whole entry — and a `Wake` names a parked record that
//! `sessions.json` carries across the same restart. Browser-owned wakes wait for review after restart.
//!
//! The file follows the other state files' contract: its own
//! `schema_version`, a newer build's bytes left untouched with writes
//! barred, an unparseable file quarantined rather than clobbered.

use std::path::PathBuf;

use anyhow::Result;
use mesimon_core::board::{AgentProvider, SessionRecord};
use mesimon_core::command::Notice;
use mesimon_core::seat::SeatKey;
use serde::{Deserialize, Serialize};

use crate::paths::Paths;

/// v2 (T-434) adds `plan` to an entry. A bump for the columns file's
/// `claude_mode` reason: a v1 build reading the file would drop the flag and
/// start the restored session in the column's mode — auto, where the person
/// queued a read-only planning turn — which is a widening.
pub const QUEUE_SCHEMA: u32 = 2;
/// The stamp of a queue holding an agy start, and the newest this build
/// reads: `store::COLUMNS_SCHEMA_AGY`'s reason, for this file.
pub const QUEUE_SCHEMA_AGY: u32 = 3;
const QUEUE_SCHEMA_STAGED_LAUNCH: u32 = 4;
const QUEUE_SCHEMA_RECIPIENT: u32 = 5;
// A v6 writer could confirm an ambiguous send from its next native step.
// An older writer must leave a queue carrying these dispatches for review.
const QUEUE_SCHEMA_STAGED: u32 = 7;
const QUEUE_SCHEMA_REVIEW_WAKE: u32 = 8;
/// The stamp of a queue holding a helper's start or its staged words, and the
/// newest this build reads: an older build would take either for the ticket's
/// primary agent's.
const QUEUE_SCHEMA_HELPER: u32 = 9;

/// The original recipient at the explicit send. A restarted writer can
/// offer the words for review even if that pane or conversation is gone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipient {
    pub pane: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatch: Option<Dispatch>,
}

/// Written before any keys. A successful Enter and an original native user
/// record after this dispatch's boundary are separate pieces of evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dispatch {
    pub id: ulid::Ulid,
    /// Older sends could be behind a person's input in the native queue.
    /// Their next transcript occurrence cannot identify the sender.
    #[serde(default)]
    pub from_idle: bool,
    #[serde(default)]
    pub transcript: Option<TranscriptBoundary>,
    #[serde(default)]
    pub entered: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptBoundary {
    pub device: u64,
    pub inode: u64,
    pub offset: u64,
    #[serde(default)]
    pub last_step: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueFile {
    pub schema_version: u32,
    #[serde(default)]
    pub entries: Vec<QueuedEntry>,
}

/// One parked start, wake, or personal ask accepted during a private launch. The checkout it waits on is not stored: a
/// `Start` waits on the shared root, a `Wake` on its record's own `cwd`, and
/// both are re-read at load so a moved checkout never pins a stale path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedEntry {
    pub ticket: ulid::Ulid,
    pub seat: PersistedSeat,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub queued_at: u64,
    /// The start or wake runs in plan mode (T-434).
    #[serde(default)]
    pub plan: bool,
    /// A tier switch queued the board's own prompt for the replacement Codex pane.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub board_relaunch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum PersistedSeat {
    /// Person-owned words accepted before this physical launch was published.
    Staged {
        session: uuid::Uuid,
        launched_at: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recipient: Option<Recipient>,
        /// The helper they are for, whose record may be gone at the next
        /// start; absent for the ticket's primary agent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        helper: Option<HelperSlot>,
    },
    /// A parked claude to wake and ask (T-294).
    Wake {
        session: uuid::Uuid,
        /// A browser grant lives only on the writer that accepted the words.
        /// Older queues did not distinguish its tier-switch wake from a local one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        review: Option<bool>,
    },
    /// An empty seat to start on the ticket's title (T-294, T-379).
    Start {
        provider: AgentProvider,
        /// The helper it starts; absent for the ticket's primary agent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        helper: Option<HelperSlot>,
    },
}

/// A helper's place on its ticket (T-2032): the session it has or, reserved
/// ahead of its record, will have, with the name and tier that identify it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperSlot {
    pub session: uuid::Uuid,
    pub role: String,
    pub tier: String,
    /// The definition a start was asked with (`HelperDef::id`, T-2033): the
    /// start runs only while the name is still that one's. `None` for a
    /// session already on the board, whose definition may be gone, and for a
    /// start an earlier build queued.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub def: Option<String>,
}

impl HelperSlot {
    /// The slot `rec` holds; `None` for a primary agent.
    pub fn of(rec: &SessionRecord) -> Option<Self> {
        let (role, tier) = (rec.role.clone()?, rec.tier_id().to_string());
        Some(Self { session: rec.id, role, tier, def: None })
    }

    /// Both are one place on a ticket, whichever session either is for.
    pub fn same_place(&self, role: &str, tier: &str) -> bool {
        mesimon_core::helper::same_name(&self.role, role) && self.tier == tier
    }

    pub fn key(ticket: ulid::Ulid, slot: Option<&Self>) -> SeatKey {
        SeatKey { ticket, helper: slot.map(|s| s.session) }
    }
}

pub fn queue_file(paths: &Paths) -> PathBuf {
    paths.queue_file()
}

/// Startup loader: the entries, any notices, and whether writes are barred.
/// A missing file is an empty queue. Barred means bytes we could not read
/// (or a newer build's) are still on disk, so a save would destroy the only
/// copy — the daemon then keeps its queue in memory for the run, as before.
pub fn load_or_recover(paths: &Paths) -> (Vec<QueuedEntry>, Vec<Notice>, bool) {
    let (file, notices, barred) = crate::store::load_versioned::<QueueFile>(
        &queue_file(paths),
        QUEUE_SCHEMA_HELPER,
        "queued asks",
        "",
    );
    (file.map(|f| f.entries).unwrap_or_default(), notices, barred)
}

pub fn save(paths: &Paths, entries: &[QueuedEntry]) -> Result<()> {
    let f = queue_file(paths);
    if entries.is_empty() {
        // An empty queue is no file: nothing to restore, nothing to parse.
        if f.exists() {
            std::fs::remove_file(&f)?;
        }
        return Ok(());
    }
    let schema_version = entries
        .iter()
        .map(|e| match &e.seat {
            PersistedSeat::Staged { helper: Some(_), .. }
            | PersistedSeat::Start { helper: Some(_), .. } => QUEUE_SCHEMA_HELPER,
            PersistedSeat::Staged { recipient: Some(r), .. } if r.dispatch.is_some() => {
                QUEUE_SCHEMA_STAGED
            }
            PersistedSeat::Staged { recipient: Some(_), .. } => QUEUE_SCHEMA_RECIPIENT,
            PersistedSeat::Staged { .. } => QUEUE_SCHEMA_STAGED_LAUNCH,
            PersistedSeat::Start { provider, .. } if crate::store::provider_is_agy(*provider) => {
                QUEUE_SCHEMA_AGY
            }
            PersistedSeat::Wake { review: Some(true), .. } => QUEUE_SCHEMA_REVIEW_WAKE,
            _ => QUEUE_SCHEMA,
        })
        .max()
        .unwrap_or(QUEUE_SCHEMA);
    let qf = QueueFile { schema_version, entries: entries.to_vec() };
    crate::store::write_atomic(&f, &serde_json::to_string_pretty(&qf)?, crate::store::PRIVATE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let mut p = Paths::for_repo(&repo).unwrap();
        p.state_dir = dir.path().join("state");
        std::fs::create_dir_all(&p.state_dir).unwrap();
        (dir, p)
    }

    fn entries() -> Vec<QueuedEntry> {
        vec![
            QueuedEntry {
                ticket: ulid::Ulid::new(),
                seat: PersistedSeat::Start { provider: AgentProvider::Codex, helper: None },
                text: "read the ticket".into(),
                queued_at: 7,
                plan: true,
                board_relaunch: false,
            },
            QueuedEntry {
                ticket: ulid::Ulid::new(),
                seat: PersistedSeat::Wake { session: uuid::Uuid::new_v4(), review: Some(false) },
                text: String::new(),
                queued_at: 8,
                plan: false,
                board_relaunch: true,
            },
        ]
    }

    #[test]
    fn round_trips_starts_and_wakes() {
        let (_d, p) = paths();
        let e = entries();
        save(&p, &e).unwrap();
        let (back, notices, barred) = load_or_recover(&p);
        assert!(notices.is_empty(), "{notices:?}");
        assert!(!barred);
        assert_eq!(back, e);
        let text = std::fs::read_to_string(queue_file(&p)).unwrap();
        assert!(text.contains(&format!("\"schema_version\": {QUEUE_SCHEMA}")), "{text}");
        assert!(text.contains("\"kind\": \"start\""), "{text}");
        assert!(text.contains("\"plan\": true"), "{text}");
    }

    #[test]
    fn a_wake_requiring_review_bars_readers_that_would_replay_it() {
        let (_d, paths) = paths();
        let mut entries = entries();
        entries[1].seat = PersistedSeat::Wake { session: uuid::Uuid::new_v4(), review: Some(true) };
        save(&paths, &entries).unwrap();
        let file: QueueFile =
            serde_json::from_slice(&std::fs::read(queue_file(&paths)).unwrap()).unwrap();
        assert!(file.schema_version > QUEUE_SCHEMA_STAGED);
        assert_eq!(file.entries, entries);
    }

    /// A v1 file (T-418) has no `plan`: it reads as false, never as a
    /// refusal — the bump is for the OTHER direction (an older build must
    /// not drop the flag and widen the start).
    #[test]
    fn a_v1_file_reads_with_plan_off() {
        let (_d, p) = paths();
        let text = r#"{"schema_version": 1, "entries": [{"ticket": "01ARZ3NDEKTSV4RRFFQ69G5FAV", "seat": {"kind": "start", "provider": "claude_code"}, "text": "x", "queued_at": 1}]}"#;
        std::fs::write(queue_file(&p), text).unwrap();
        let (back, notices, barred) = load_or_recover(&p);
        assert!(notices.is_empty(), "{notices:?}");
        assert!(!barred);
        assert_eq!(back.len(), 1);
        assert!(!back[0].plan);
    }

    #[test]
    fn a_missing_file_is_an_empty_queue_and_an_empty_save_removes_the_file() {
        let (_d, p) = paths();
        let (back, notices, barred) = load_or_recover(&p);
        assert!(back.is_empty() && notices.is_empty() && !barred);
        save(&p, &entries()).unwrap();
        assert!(queue_file(&p).is_file());
        save(&p, &[]).unwrap();
        assert!(!queue_file(&p).exists(), "an empty queue leaves no file behind");
    }

    /// T-1225: a queued agy start is stamped past the build before agy.
    #[test]
    fn an_agy_start_is_stamped_past_the_build_before_it() {
        let (_d, p) = paths();
        let mut e = entries();
        e[0].seat = PersistedSeat::Start { provider: AgentProvider::Agy, helper: None };
        save(&p, &e).unwrap();
        let text = std::fs::read_to_string(queue_file(&p)).unwrap();
        assert!(text.contains(&format!("\"schema_version\": {QUEUE_SCHEMA_AGY}")), "{text}");
        const { assert!(QUEUE_SCHEMA_AGY > QUEUE_SCHEMA) };
        let (back, notices, barred) = load_or_recover(&p);
        assert!(notices.is_empty() && !barred, "{notices:?}");
        assert_eq!(back, e);
    }

    #[test]
    fn a_newer_schema_is_left_untouched_and_bars_writes() {
        let (_d, p) = paths();
        let text = format!("{{\"schema_version\": {}, \"entries\": []}}", QUEUE_SCHEMA_HELPER + 1);
        std::fs::write(queue_file(&p), &text).unwrap();
        let (back, notices, barred) = load_or_recover(&p);
        assert!(back.is_empty());
        assert!(barred);
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].kind, "future_version");
        assert_eq!(std::fs::read_to_string(queue_file(&p)).unwrap(), text, "bytes untouched");
    }

    #[test]
    fn garbage_is_quarantined_and_the_queue_comes_up_empty_and_writable() {
        let (_d, p) = paths();
        std::fs::write(queue_file(&p), "{ not json").unwrap();
        let (back, notices, barred) = load_or_recover(&p);
        assert!(back.is_empty());
        assert!(!barred, "the bytes were set aside, so the path is free again");
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].kind, "quarantined");
        assert!(!queue_file(&p).exists());
        let kept = std::fs::read_dir(&p.state_dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("queue.json.quarantine-"));
        assert!(kept, "the bytes are preserved beside the file");
    }
}
