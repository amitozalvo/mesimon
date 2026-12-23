//! A merge on disk from just before git moves anything until the board has
//! moved the card and its notice has left for the agent. One file per ticket,
//! so the worker that lands a branch and the writer never share one. A daemon
//! that starts and finds one finishes what it says, and only that.
use super::*;
use serde::{Deserialize, Serialize};

const SCHEMA: u32 = 1;
/// How long a git the last daemon started may outlive it before its merge
/// counts as not made, and how long one is waited for that shows no sign.
const GIT_LINGERS: Duration = Duration::from_secs(15);
const GIT_STARTS: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum By {
    #[default]
    Person,
    Crown(uuid::Uuid),
    Train,
}

impl By {
    pub(super) fn principal(&self) -> Principal {
        match self {
            By::Person => Principal::Local,
            By::Crown(session) => Principal::Agent { session: *session },
            By::Train => Principal::Automation { rule: mesimon_core::train::RULE.into() },
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Leg {
    repo: std::path::PathBuf,
    base: String,
    /// The branch's tip as it was sent into `base`.
    tip: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(in crate::server) struct Record {
    schema_version: u32,
    pub(super) ticket: ulid::Ulid,
    pub(super) branch: String,
    /// Where the card stood: one that is elsewhere has been moved already.
    pub(super) column: String,
    pub(super) into: MergeInto,
    pub(super) by: By,
    /// The session the merged notice is for, where one is to go.
    pub(super) notice: Option<uuid::Uuid>,
    pub(super) legs: Vec<Leg>,
    /// The board has moved the card and saved it: the notice alone is owed.
    pub(super) landed: bool,
}

fn file(paths: &Paths, ticket: ulid::Ulid) -> std::path::PathBuf {
    paths.merges_dir().join(format!("{ticket}.json"))
}

impl Record {
    pub(super) fn new(
        ticket: ulid::Ulid,
        branch: String,
        column: String,
        into: MergeInto,
        by: By,
        notice: Option<uuid::Uuid>,
    ) -> Self {
        let schema_version = SCHEMA;
        let (legs, landed) = (Vec::new(), false);
        Record { schema_version, ticket, branch, column, into, by, notice, legs, landed }
    }

    /// The branches about to move, read where they are about to be moved.
    pub(super) fn aim(&mut self, legs: &[worktree::Leg]) {
        self.legs = legs
            .iter()
            .map(|leg| (leg, worktree::branch_tip(&leg.repo, &self.branch)))
            .filter(|(leg, tip)| !tip.is_empty() && leg.touched(tip))
            .map(|(leg, tip)| Leg { repo: leg.repo.clone(), base: leg.base.clone(), tip })
            .collect();
    }

    pub(super) fn save(&self, paths: &Paths) -> anyhow::Result<()> {
        std::fs::create_dir_all(paths.merges_dir())?;
        let text = serde_json::to_string_pretty(self)?;
        store::write_atomic(&file(paths, self.ticket), &text, store::PRIVATE)
    }

    /// Its work is done, and stays done through a power loss.
    pub(super) fn forget(paths: &Paths, ticket: ulid::Ulid) {
        if std::fs::remove_file(file(paths, ticket)).is_ok() {
            let _ = std::fs::File::open(paths.merges_dir()).and_then(|d| d.sync_all());
        }
    }

    /// Every branch it names is in its base.
    fn made(&self) -> bool {
        !self.legs.is_empty()
            && self
                .legs
                .iter()
                .all(|l| worktree::is_merged(&l.repo, &l.tip, &format!("refs/heads/{}", l.base)))
    }

    /// Whether git made the merge. A git outlives the daemon that started it,
    /// so one still at work is waited for before the answer is no.
    pub(super) fn settle(&self) -> bool {
        let began = Instant::now();
        loop {
            let waited = began.elapsed();
            let at_work = || self.legs.iter().any(|l| worktree::index_locked(&l.repo, &l.base));
            if self.made() {
                return true;
            }
            if waited >= GIT_LINGERS || (waited >= GIT_STARTS && !at_work()) {
                return self.made();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// The merges the last daemon did not finish, and the tickets whose file this
/// build may not write.
pub(in crate::server) fn load(
    paths: &Paths,
) -> (Vec<Record>, Vec<Notice>, std::collections::HashSet<ulid::Ulid>) {
    let (mut records, mut notices) = (Vec::new(), Vec::new());
    let mut barred = std::collections::HashSet::new();
    for entry in std::fs::read_dir(paths.merges_dir()).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let named = path.file_stem().and_then(|s| ulid::Ulid::from_string(s.to_str()?).ok());
        let Some(ticket) = named else { continue };
        let (record, said, bar) =
            store::load_versioned::<Record>(&path, SCHEMA, "a merge in hand", "");
        notices.extend(said);
        if bar {
            barred.insert(ticket);
        }
        records.extend(record.filter(|r| r.ticket == ticket));
    }
    (records, notices, barred)
}
