//! A merge on disk from just before git moves anything until the board has
//! moved the card and its notice has left for the agent. One file per ticket,
//! so the worker that lands a branch and the writer never share one. A daemon
//! that starts and finds one finishes what it says, and only that.
use super::*;
use serde::{Deserialize, Serialize};

const SCHEMA: u32 = 1;
/// How long one trip waits for a git that outlived the last daemon.
const GIT_LINGERS: Duration = Duration::from_secs(15);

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

/// How far a merge is, as the next daemon must take it up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    /// Git may have made it, and the card has not moved.
    #[default]
    Merging,
    /// The card has moved and is saved: the notice alone is owed.
    Landed,
    /// The notice's keys may have gone in: it is never sent again.
    Dispatched,
}

/// What the last daemon's git did, as far as can be said now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::server) enum Settled {
    Made,
    Never,
    /// It is alive and may still make it.
    AtWork,
    /// Git, or the lock on the record, could not be asked.
    Unread,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Leg {
    name: String,
    repo: std::path::PathBuf,
    base: String,
    /// The branch's tip as it was sent into `base`.
    tip: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(in crate::server) struct Record {
    pub(super) schema_version: u32,
    pub(super) ticket: ulid::Ulid,
    pub(super) branch: String,
    /// Where the card stood: one that is elsewhere has been moved already.
    pub(super) column: String,
    pub(super) into: MergeInto,
    pub(super) by: By,
    /// The session the merged notice is for, where one is to go.
    pub(super) notice: Option<uuid::Uuid>,
    pub(super) legs: Vec<Leg>,
    pub(super) phase: Phase,
    /// The feed has its line, and whoever asked their answer.
    pub(super) told: bool,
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
        let (legs, phase, told) = (Vec::new(), Phase::Merging, false);
        Record { schema_version, ticket, branch, column, into, by, notice, legs, phase, told }
    }

    /// The branches about to move, read once: the tips returned are the ones
    /// on record, and the only ones the merge may move a base to.
    pub(super) fn aim(&mut self, legs: &[worktree::Leg]) -> Vec<String> {
        let tips = worktree::leg_tips(legs, &self.branch);
        self.legs = legs
            .iter()
            .zip(&tips)
            .filter(|(leg, tip)| !tip.is_empty() && leg.touched(tip))
            .map(|(leg, tip)| Leg {
                name: leg.name.clone(),
                repo: leg.repo.clone(),
                base: leg.base.clone(),
                tip: tip.clone(),
            })
            .collect();
        tips
    }

    /// Whether `tip` is what this merge sent into the leg's base: in it, once
    /// git is known to have made the merge.
    pub(super) fn sent(&self, leg: &worktree::Leg, tip: &str) -> bool {
        self.legs.iter().any(|l| l.name == leg.name && l.base == leg.base && l.tip == tip)
    }

    /// The base this leg went into, whatever the board's target is now.
    pub(super) fn base_of(&self, leg: &worktree::Leg) -> Option<String> {
        self.legs.iter().find(|l| l.name == leg.name).map(|l| l.base.clone())
    }

    /// The base it went into, as its notice names it, whatever the board's
    /// target has become since.
    pub(super) fn base_words(&self, workspace: bool) -> Option<String> {
        let word = |l: &Leg| match workspace {
            true => format!("{} ({})", l.base, worktree::leg_word(&l.name)),
            false => l.base.clone(),
        };
        (!self.legs.is_empty()).then(|| self.legs.iter().map(word).collect::<Vec<_>>().join(", "))
    }

    pub(super) fn save(&self, paths: &Paths) -> anyhow::Result<()> {
        std::fs::create_dir_all(paths.merges_dir())?;
        let text = serde_json::to_string_pretty(self)?;
        store::write_atomic(&file(paths, self.ticket), &text, store::PRIVATE)
    }

    /// The saved record, locked for the gits of its merge to hold
    /// (`worktree::git_holding`): while one lives, so does the lock.
    pub(super) fn hold(&self, paths: &Paths) -> std::io::Result<std::fs::File> {
        let held = std::fs::File::open(file(paths, self.ticket))?;
        lock(&held)?;
        Ok(held)
    }

    /// Its work is done, and stays done through a power loss.
    pub(super) fn forget(paths: &Paths, ticket: ulid::Ulid) {
        if std::fs::remove_file(file(paths, ticket)).is_ok() {
            let _ = std::fs::File::open(paths.merges_dir()).and_then(|d| d.sync_all());
        }
    }

    /// Whether every branch it names is in its base; `None` where git could
    /// not say it of one and said no of none.
    fn made(&self) -> Option<bool> {
        let mut said = Some(!self.legs.is_empty());
        for leg in &self.legs {
            let base = format!("refs/heads/{}", leg.base);
            match worktree::ancestry(&leg.repo, &leg.tip, &base) {
                Some(true) => {}
                Some(false) => return Some(false),
                None => said = None,
            }
        }
        said
    }

    /// Whether git made the merge. A git outlives the daemon that started it,
    /// so the answer is no only once none holds the record, and only where
    /// git gave it.
    pub(super) fn settle(&self, paths: &Paths) -> Settled {
        let began = Instant::now();
        loop {
            if self.made() == Some(true) {
                return Settled::Made;
            }
            use std::io::ErrorKind::{NotFound, WouldBlock};
            let at_work = match std::fs::File::open(file(paths, self.ticket)).and_then(|f| lock(&f))
            {
                Ok(()) => false,
                Err(e) if e.kind() == NotFound => false,
                Err(e) if e.kind() == WouldBlock => true,
                Err(_) => return Settled::Unread,
            };
            if !at_work {
                // One that ended since the look above may have made it.
                return match self.made() {
                    Some(true) => Settled::Made,
                    Some(false) => Settled::Never,
                    None => Settled::Unread,
                };
            }
            if began.elapsed() >= GIT_LINGERS {
                return Settled::AtWork;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn lock(file: &std::fs::File) -> std::io::Result<()> {
    use rustix::fs::{flock, FlockOperation};
    Ok(flock(file, FlockOperation::NonBlockingLockExclusive)?)
}

/// The records no merge may be made over, by ticket: a newer build's, one that
/// could not be read, and one set aside for it. Deleting the file ends it.
pub(in crate::server) type Barred = HashMap<ulid::Ulid, std::path::PathBuf>;

/// The merges the last daemon did not finish, and the records it cannot read.
pub(in crate::server) fn load(paths: &Paths) -> (Vec<Record>, Vec<Notice>, Barred) {
    let (mut records, mut notices) = (Vec::new(), Vec::new());
    let mut barred = Barred::new();
    let named = || {
        let files = std::fs::read_dir(paths.merges_dir()).into_iter().flatten().flatten();
        let named = |path: std::path::PathBuf| {
            let name = path.file_name()?.to_str()?.to_owned();
            let (ticket, rest) = name.split_once('.')?;
            Some((ulid::Ulid::from_string(ticket).ok()?, rest.to_owned(), path))
        };
        files.filter_map(|f| named(f.path())).collect::<Vec<_>>()
    };
    for (ticket, _, path) in named().into_iter().filter(|(_, rest, _)| rest == "json") {
        let (record, said, bar) =
            store::load_versioned::<Record>(&path, SCHEMA, "a merge in hand", "");
        notices.extend(said);
        if bar {
            barred.insert(ticket, path);
        }
        records.extend(record.filter(|r| r.ticket == ticket));
    }
    for (ticket, _, path) in
        named().into_iter().filter(|(_, rest, _)| rest.starts_with("json.quarantine"))
    {
        barred.insert(ticket, path);
    }
    (records, notices, barred)
}
