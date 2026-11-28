//! The boards open on this machine (T-733): every daemon under the runtime
//! root, asked who it is, for the Settings › Crown › Reaches boards picker.
//!
//! A board has no registry — the state root holds hundreds of `proj16`
//! directories, none of which names its repository — so the one fact worth
//! listing is which daemons are up right now: each has an `orch.sock` under
//! `/tmp/mesimon-<uid>/<proj16>/`, and its `Hello` says its repository's
//! root and whether a ticket there wears the crown. The walk runs off the
//! draw thread and answers once down a channel; a socket nobody listens on
//! refuses at once, and a daemon that does not answer inside the timeout is
//! left out of the list rather than waited for. Nothing is spawned: a board
//! that is closed is linked by its folder, and opens when the person opens
//! it. Resolved from the machine, so `lib.rs::run` hands `discover` to the
//! app and a test app lists nothing.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

use mesimon_core::command::{Command, Envelope, Response, PROTOCOL_VERSION};
use mesimon_core::Principal;

/// One board whose daemon answered: its name (the directory's), its
/// repository's canonical root and the key of its crown, when one is worn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenBoard {
    pub name: String,
    pub path: String,
    pub crown: Option<String>,
}

/// The app's seam to the walk: what `App::board_scanner` holds.
pub type Scanner = fn(PathBuf) -> Receiver<Vec<OpenBoard>>;

/// An open board and what its `columns.toml` holds (T-1532): a row Setup's
/// "Like another board" and Settings › Behaviour › Import choose from.
#[derive(Debug, Clone)]
pub struct Source {
    pub name: String,
    pub path: String,
    pub board: mesimon_core::board::Board,
    /// `structure::digest` of the board as read: what the press sends, so
    /// the daemon refuses a source changed since it was shown.
    pub digest: String,
}

/// What the switches say the board settings are, the ones a person would
/// notice first; `crown` names the crown's switches too, where there is
/// room for them.
pub fn settings_words(b: &mesimon_core::board::Board, crown: bool) -> String {
    use mesimon_core::board::MergeInto;
    // Where its branches land, as it says (round 1, B6): its integration
    // branch by name.
    let merge = match &b.merge_into {
        MergeInto::Main => "merge into main".to_string(),
        MergeInto::PullRequests => "through pull requests".to_string(),
        MergeInto::Branch(branch) => {
            format!("merge into {}", mesimon_core::text::scrub_cells(branch, false))
        }
    };
    let mut out = vec![merge];
    if b.workspace == Some(mesimon_core::board::WorkspaceStrategy::Worktree) {
        out.push("worktree per ticket".into());
    }
    if !b.prompts.is_default() {
        out.push("agent sentences".into());
    }
    if crown {
        out.push("crown switches".into());
    }
    out.join(" ∙ ")
}

/// The walk, then each board's own file, off the draw thread. A board whose
/// file this build cannot read is left out; nothing is written anywhere.
pub fn sources(walk: Scanner, me: PathBuf) -> Receiver<Vec<Source>> {
    let (tx, rx) = channel();
    let me_path = std::fs::canonicalize(&me).unwrap_or_else(|_| me.clone());
    let _ = std::thread::Builder::new().name("board sources".into()).spawn(move || {
        let open = walk(me).recv().unwrap_or_default();
        let found = open
            .into_iter()
            .filter_map(|o| {
                let src = mesimon_daemon::store::read_source(&o.path, &me_path).ok()?;
                Some(Source { name: o.name, path: o.path, board: src.board, digest: src.digest })
            })
            .collect();
        let _ = tx.send(found);
    });
    rx
}

/// Ask every daemon on this machine who it is, off the draw thread. The
/// answer comes down the channel once, sorted by name, this board left out.
pub fn discover(me: PathBuf) -> Receiver<Vec<OpenBoard>> {
    let (tx, rx) = channel();
    // No thread: the receiver reads disconnected, which the app takes as an
    // empty list.
    let _ = std::thread::Builder::new().name("boards".into()).spawn(move || {
        let _ = tx.send(scan(&me));
    });
    rx
}

fn scan(me: &Path) -> Vec<OpenBoard> {
    let root = mesimon_daemon::paths::runtime_root();
    let Ok(rd) = std::fs::read_dir(&root) else { return Vec::new() };
    let me = me.to_string_lossy();
    let mut out: Vec<OpenBoard> = Vec::new();
    for entry in rd.flatten() {
        let sock = entry.path().join("orch.sock");
        if !sock.exists() {
            continue;
        }
        let Some(b) = hello(&sock) else { continue };
        if b.path.is_empty() || b.path == me || out.iter().any(|o| o.path == b.path) {
            continue;
        }
        out.push(b);
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.path.cmp(&b.path)));
    out
}

/// One `Hello`, as the TUI's own client speaks it, with short timeouts.
fn hello(sock: &Path) -> Option<OpenBoard> {
    let env = Envelope {
        principal: Principal::Local,
        command: Command::Hello { version: PROTOCOL_VERSION, client: "mesimon-tui boards".into() },
    };
    let write = Some(Duration::from_millis(300));
    let read = Some(Duration::from_millis(800));
    match mesimon_daemon::oneshot::one_shot(sock, &env, write, read).ok()? {
        Response::Hello { repo_root, crown, .. } => Some(OpenBoard {
            name: mesimon_core::boardlink::board_name(&repo_root),
            path: repo_root,
            crown,
        }),
        _ => None,
    }
}

/// Two boards to import from, for the tests (T-1532): mesimon's own shape,
/// seven columns, two of them collapsed, and three tag groups; and a pull
/// request board to production with four tags. Their folders are outside
/// any home, so a golden reads the same on every machine.
#[cfg(test)]
pub(crate) fn sample_sources() -> Vec<Source> {
    use mesimon_core::board::{
        template_settings, Board, Column, MergeInto, Tag, Template, WorkspaceStrategy,
    };
    let tag =
        |name: &str, group: u8, color: u8| Tag { name: name.into(), group, color: Some(color) };
    let mut mesimon = Board::default();
    for (name, order) in [
        ("RAISE HAND V2", "P"),
        ("BACKLOG", "Q"),
        ("TODO", "S"),
        ("CROWN WORK", "a"),
        ("IN PROGRESS", "j"),
        ("REVIEW", "s"),
        ("DONE", "w"),
    ] {
        let mut c = Column::new(name, order);
        c.settings = template_settings(name).unwrap_or_default();
        c.settings.collapsed = order < "S";
        mesimon.columns.push(c);
    }
    mesimon.tags = vec![
        tag("BUG", 1, 0),
        tag("CHANGE", 1, 4),
        tag("IMPROVEMENT", 1, 6),
        tag("FEATURE", 1, 2),
        tag("MILESTONE", 1, 8),
        tag("MAINTENANCE", 1, 3),
        tag("RESEARCH", 2, 1),
        tag("READY", 2, 5),
        tag("BLOCKED", 2, 7),
        tag("REMOTE CONTROL", 3, 9),
        tag("RELAY", 3, 2),
        tag("HARNESS", 3, 6),
    ];
    mesimon.workspace = Some(WorkspaceStrategy::Worktree);
    mesimon.prompts.merged = Some("merged: carry on".into());
    let mut billing = Board::default();
    billing.apply_template(Template::PullRequestsProduction, "PR").expect("an empty board");
    billing.merge_into = MergeInto::PullRequests;
    billing.workspace = Some(WorkspaceStrategy::Worktree);
    billing.tags = vec![tag("BUG", 1, 0), tag("FEATURE", 1, 2), tag("P1", 2, 1), tag("P2", 2, 3)];
    vec![
        Source {
            name: "billing-api".into(),
            path: "/work/billing-api".into(),
            digest: mesimon_core::structure::digest(&billing),
            board: billing,
        },
        Source {
            name: "mesimon".into(),
            path: "/work/mesimon".into(),
            digest: mesimon_core::structure::digest(&mesimon),
            board: mesimon,
        },
    ]
}
