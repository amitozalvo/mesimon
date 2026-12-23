//! The board's own merge, off the writer (T-2045): a person's `m`, the
//! crown's `merge_ticket` and the train share it. It held the writer 2.4 s at
//! the median and 4.9 s at worst, and with it every client.
//!
//! One merge at a time, in two trips to a worker. The first only reads git
//! (`Work::Look`). The writer then judges the branch and, again, everything
//! about the ticket that may have moved while the read was out, and only on
//! its word does the second fast-forward and sample what it left
//! (`Work::Land`). Board state, the feed, the column move and the notice are
//! the writer's, on the turn that hears the landing.
//!
//! What used to be impossible because the writer was busy is held instead:
//! nothing of ours is delivered to the ticket (`tree_held`), its flags are not
//! read by another road, and a request that would meet the merge waits for it
//! (`waits_for_merge`), in the order it came, a phone's among them. A stop
//! waits too, so a merge git has made is one the board heard of; a daemon
//! killed in between leaves a `record`, and the next one finishes it. A
//! landing the disk would not take is finished the same way, by this one.
use super::*;

mod notice;
mod record;
mod recovery;

pub(super) use notice::{NoticeJob, PaneRead, Permit};
pub(super) use record::{load as load_merges, Record};
use record::{Barred, By, Phase, Settled};

/// Who asked, and what their answer needs.
pub(super) enum Origin {
    Person,
    Crown {
        ticket: ulid::Ulid,
        session: uuid::Uuid,
        key: String,
        write: crownreceipt::Write,
        /// Read the branch's flags before judging them: the cached ones are
        /// being refreshed, or say it is behind (T-1183).
        fresh: bool,
    },
    /// The branch's tip as the pass read it: a refusal is remembered on it.
    Train {
        tip: String,
    },
    /// The last daemon was killed in it.
    Recovered(Box<Record>),
}

impl Origin {
    fn by(&self) -> Principal {
        match self {
            Origin::Person => Principal::Local,
            Origin::Crown { session, .. } => Principal::Agent { session: *session },
            Origin::Train { .. } => {
                Principal::Automation { rule: mesimon_core::train::RULE.into() }
            }
            Origin::Recovered(record) => record.by.principal(),
        }
    }
}

struct Merge {
    id: ulid::Ulid,
    origin: Origin,
    branch: String,
    workspace: bool,
    /// The base a sentence names, known once the look is in.
    base: String,
    /// `merge_target_gen` when it began.
    target: u64,
    /// The ticket's stamp when it began: one that moved since is not the
    /// ticket the crown read, and its answer carries no fresh stamp.
    stamp: String,
    /// Its stamp had moved by the time the merge landed.
    stale: bool,
    looked: Duration,
    /// The connection waiting for the outcome, and the session behind it.
    reply: Option<(Sender<ClientReply>, Option<uuid::Uuid>)>,
}

/// A request held for the merge in hand: a client's, as `Msg::Request`
/// carries it, or a paired phone's and the connection it came on.
pub(super) enum Held {
    Client(Envelope, u32, Sender<ClientReply>, Arc<Mutex<UnixStream>>),
    Phone(String, mesimon_core::mesophon::Command),
}

pub(super) struct Merges {
    active: Option<Merge>,
    /// The next trip, for the loop to start once the turn's reply is parked.
    due: Option<Work>,
    /// The request in hand began it: its reply is the merge's to send.
    unanswered: bool,
    held: Vec<Held>,
    /// The landed branch as the worker read it after the fast-forward, for
    /// the DONE gate of the `on_merged` move alone.
    landed: Option<(ulid::Ulid, Vec<gate_reads::LegRead>)>,
    /// Merged notices to type, each for the loop to hand to a worker.
    notices: Vec<NoticeJob>,
    /// Notices a worker has, by receipt. The merge is in hand until its agent
    /// has heard, or its pane goes from under the words.
    typing: HashMap<ulid::Ulid, notice::Typing>,
    /// Merges the last daemon was killed in, git not asked about yet.
    unfinished: std::collections::VecDeque<Record>,
    /// Landed merges whose card or record the disk refused, and ones git
    /// could not be asked about, each to be taken up as an unfinished one at
    /// its time.
    later: Vec<(u64, Record)>,
    /// Since when git could not say how a merge ended.
    unread: HashMap<ulid::Ulid, u64>,
    /// Notices for when their agent is at rest.
    owed: HashMap<ulid::Ulid, recovery::Due>,
    /// On disk until the notice on its way is settled, and since when.
    kept: HashMap<ulid::Ulid, (Record, u64)>,
    /// The feed has said the disk holds their notice up.
    unwritten: std::collections::HashSet<ulid::Ulid>,
    barred: Barred,
    born: u64,
}

impl Default for Merges {
    fn default() -> Self {
        Merges {
            active: None,
            due: None,
            unanswered: false,
            held: Vec::new(),
            landed: None,
            notices: Vec::new(),
            typing: HashMap::new(),
            unfinished: Default::default(),
            later: Vec::new(),
            unread: HashMap::new(),
            owed: HashMap::new(),
            kept: HashMap::new(),
            unwritten: Default::default(),
            barred: Default::default(),
            born: now_ms(),
        }
    }
}

impl Merges {
    pub(super) fn take_notices(&mut self) -> Vec<NoticeJob> {
        std::mem::take(&mut self.notices)
    }

    /// A phone's command that waits here already, by its id.
    pub(super) fn holds_phone(&self, peer: &str, id: u64) -> bool {
        self.held.iter().any(|h| matches!(h, Held::Phone(p, c) if p == peer && c.id == id))
    }

    pub(super) fn running(&self) -> bool {
        self.active.is_some()
    }

    /// A merge git is making, or one whose notice is being typed.
    fn in_hand(&self) -> bool {
        self.running() || !self.typing.is_empty()
    }

    /// Tickets whose merge is not over though no git runs for it. One waits
    /// for the disk, or behind the merge in hand, however long. One git
    /// cannot say of, and one whose notice has not left yet, by a restart's
    /// record or on a road that takes it at its next turn, waits a bounded
    /// while, once the disk takes the notice's record.
    fn unheard(&self) -> impl Iterator<Item = ulid::Ulid> + '_ {
        let now = now_ms();
        let owed = self.owed.iter().filter(move |(_, d)| now < d.holds_until).map(|(t, _)| *t);
        let kept = self
            .kept
            .iter()
            .filter(move |(_, (r, since))| r.phase == Phase::Landed && now < since + INFLIGHT_MS);
        let bound = recovery::OWED_HOLDS_MS;
        let asked = move |t: &ulid::Ulid| self.unread.get(t).is_none_or(|at| now < at + bound);
        let later = self.later.iter().map(|(_, r)| r.ticket).filter(asked);
        let unfinished = self.unfinished.iter().map(|r| r.ticket);
        owed.chain(kept.map(|(t, _)| *t)).chain(later).chain(unfinished)
    }

    /// Whether anything waits for a merge now.
    fn barrier(&self) -> bool {
        self.in_hand() || self.unheard().next().is_some()
    }

    fn holds(&self, id: ulid::Ulid) -> bool {
        self.active.as_ref().is_some_and(|m| m.id == id)
            || self.typing.values().any(|t| t.ticket == id)
            || self.unheard().any(|t| t == id)
    }

    /// Whether a stop waits: for git and for keys on their way, never for
    /// what the next daemon takes up from the record, and for a tmux that
    /// never answers only a prompt's own window.
    pub(super) fn holds_stop(&self) -> bool {
        self.active.as_ref().is_some_and(|m| !matches!(m.origin, Origin::Recovered(_)))
            || self.typing.values().any(|t| now_ms() < t.since + INFLIGHT_MS)
    }

    /// The card or the record of this ticket's landed merge waits for the disk.
    fn waits_for_disk(&self, id: ulid::Ulid) -> bool {
        self.later.iter().any(|(_, r)| r.ticket == id)
    }

    pub(super) fn take_due(&mut self) -> Option<Work> {
        self.due.take()
    }

    /// The request in hand began a merge, so its reply and its feed line wait.
    pub(super) fn unanswered(&self) -> bool {
        self.unanswered
    }

    pub(super) fn park(&mut self, reply: Sender<ClientReply>, caller: Option<uuid::Uuid>) {
        self.unanswered = false;
        if let Some(m) = &mut self.active {
            m.reply = Some((reply, caller));
        }
    }

    pub(super) fn hold(&mut self, request: Held) {
        self.held.push(request);
    }
}

/// A flags sample still to take on the worker (`sample_terms`).
pub(super) struct Sample {
    queries: Vec<worktree::RepoQuery>,
    uncached: std::collections::HashSet<String>,
}

impl Sample {
    fn read(mut self, base: Option<&String>) -> Vec<worktree::RepoSample> {
        sample_terms(&mut self.queries, base, &self.uncached);
        worktree::compute_repo_flags(&self.queries)
    }
}

pub(super) enum Work {
    Look {
        repo: std::path::PathBuf,
        base: Option<String>,
        query: gate_reads::BranchQuery,
        flags: Option<Sample>,
    },
    Land {
        base: Option<String>,
        legs: Vec<worktree::Leg>,
        query: gate_reads::BranchQuery,
        flags: Sample,
        /// Written before anything moves.
        record: Record,
        paths: Paths,
    },
    /// Did the last daemon's git make this merge?
    Recover {
        record: Record,
        paths: Paths,
        base: Option<String>,
        query: Option<gate_reads::BranchQuery>,
        flags: Sample,
    },
}

pub(super) enum Step {
    Looked {
        base: Option<String>,
        reads: Vec<gate_reads::LegRead>,
        samples: Vec<worktree::RepoSample>,
        took: Duration,
    },
    Landed {
        outcome: worktree::LegMerge,
        reads: Vec<gate_reads::LegRead>,
        samples: Vec<worktree::RepoSample>,
        took: Duration,
        record: Option<Record>,
    },
    Recovered {
        settled: Settled,
        base: Option<String>,
        reads: Vec<gate_reads::LegRead>,
        samples: Vec<worktree::RepoSample>,
    },
    /// The worker panicked. The merge ends all the same, or the ticket and
    /// every later merge would wait for it until a restart.
    Failed,
}

impl Work {
    pub(super) fn run(self) -> Step {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.trip()))
            .unwrap_or(Step::Failed)
    }

    fn trip(self) -> Step {
        let began = Instant::now();
        match self {
            Work::Look { repo, base, query, flags } => {
                let base = base.or_else(|| root_default_branch(&repo));
                let samples = flags.map(|f| f.read(base.as_ref())).unwrap_or_default();
                let reads = query.read(true);
                Step::Looked { base, reads, samples, took: began.elapsed() }
            }
            Work::Land { base, legs, query, flags, mut record, paths } => {
                let tips = record.aim(&legs);
                let noted = record.save(&paths).and_then(|()| Ok(record.hold(&paths)?));
                let (outcome, record) = match noted {
                    Ok(held) => (worktree::merge_legs(&legs, &tips, Some(&held)), Some(record)),
                    Err(e) => (unrecorded(&legs, &e, paths.state_dir), None),
                };
                let moved = match &outcome {
                    worktree::LegMerge::Merged(_) => true,
                    worktree::LegMerge::Refused { landed, .. } => !landed.is_empty(),
                    _ => false,
                };
                let (reads, samples) = if moved {
                    let whole = matches!(outcome, worktree::LegMerge::Merged(_));
                    let sent = |leg: &_, tip: &_| {
                        whole && record.as_ref().is_some_and(|r| r.sent(leg, tip))
                    };
                    (query.read_landed(sent), flags.read(base.as_ref()))
                } else {
                    Default::default()
                };
                Step::Landed { outcome, reads, samples, took: began.elapsed(), record }
            }
            Work::Recover { record, paths, base, query, flags } => {
                let settled = record.settle(&paths);
                let made = settled == Settled::Made;
                let base = base.or_else(|| root_default_branch(&paths.repo_root));
                let samples = if made { flags.read(base.as_ref()) } else { Vec::new() };
                // Judged on the bases it went into, not on today's target.
                let query = query.filter(|_| made).map(|q| q.against(|leg| record.base_of(leg)));
                // `settle` has just said those tips are in.
                let sent = |leg: &_, tip: &_| record.sent(leg, tip);
                let reads = query.map(|q| q.read_landed(sent)).unwrap_or_default();
                Step::Recovered { settled, base, reads, samples }
            }
        }
    }
}

/// A merge that could not be written down first is not made: a daemon killed
/// in it would leave a branch landed and a board that never heard.
fn unrecorded(
    legs: &[worktree::Leg],
    e: &anyhow::Error,
    state: std::path::PathBuf,
) -> worktree::LegMerge {
    let first = legs.first();
    let full = e.downcast_ref::<std::io::Error>().is_some_and(|e| {
        matches!(e.kind(), std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded)
    });
    worktree::LegMerge::Refused {
        landed: Vec::new(),
        leg: first.map(|l| l.name.clone()).unwrap_or_default(),
        base: first.map(|l| l.base.clone()).unwrap_or_default(),
        full_disk: full.then_some(state),
        error: format!("the board could not note the merge before making it: {e}"),
    }
}

/// Whether any word of a request is exactly one of `names`, or its `key` one
/// `keyed` takes.
fn names_any(value: &serde_json::Value, names: &[String], keyed: &impl Fn(&str) -> bool) -> bool {
    match value {
        serde_json::Value::String(s) => names.contains(s),
        serde_json::Value::Array(all) => all.iter().any(|v| names_any(v, names, keyed)),
        serde_json::Value::Object(all) => all.iter().any(|(field, v)| {
            (field == "key" && v.as_str().is_some_and(|k| keyed(k.trim())))
                || names_any(v, names, keyed)
        }),
        _ => false,
    }
}

/// How a merge ended, before whoever asked is told.
enum Verdict {
    Merged(String),
    Not(Response),
    /// Words `git` refused with for want of space, for the train's retry.
    Full(Response, std::path::PathBuf),
    /// The train's candidate is no longer one: nothing to say.
    Dropped,
}

impl From<Response> for Verdict {
    fn from(response: Response) -> Self {
        Verdict::Not(response)
    }
}

fn unmerged(outcome: MergeOutcome, detail: impl Into<String>) -> Response {
    Response::Merge { outcome, detail: detail.into(), notified: false }
}

fn refused(detail: impl Into<String>) -> Response {
    unmerged(MergeOutcome::Refused, detail)
}

/// A merge that ended, for `on_merge_step` to answer and clean up after.
pub(super) struct Done {
    id: ulid::Ulid,
    response: Option<Response>,
    reply: Option<(Sender<ClientReply>, Option<uuid::Uuid>)>,
    landed: bool,
    /// The train's candidate was refused: its pass goes on to the next.
    next: bool,
}

impl Daemon {
    /// The board is merging this ticket's branch.
    pub(super) fn merging(&self, id: ulid::Ulid) -> bool {
        self.merges.active.as_ref().is_some_and(|m| m.id == id)
    }

    /// Git is moving this ticket's branch or the base under it, by a re-cut
    /// or a merge: no words of ours go to it and nothing takes its tree.
    pub(super) fn tree_held(&self, id: ulid::Ulid) -> bool {
        self.recutting(id) || self.merging(id)
    }

    /// Whether the branch is in its base as the merge that is landing read it,
    /// where the DONE gate would ask git again on the writer: `false` where
    /// it has gone on since. `None` outside a landing.
    pub(super) fn landing_reads(&self, id: ulid::Ulid) -> Option<bool> {
        let (_, reads) = self.merges.landed.as_ref().filter(|(t, _)| *t == id)?;
        Some(self.reads_landed(id, reads, true))
    }

    /// The held requests that wait no longer, in the order they came.
    pub(super) fn released_requests(&mut self) -> Vec<Held> {
        let mut free = Vec::new();
        for held in std::mem::take(&mut self.merges.held) {
            let waits = match &held {
                Held::Client(env, ..) => self.waits_for_merge(env),
                Held::Phone(peer, command) => self.phone_waits_for_merge(peer, command),
            };
            if waits {
                self.merges.held.push(held);
            } else {
                free.push(held);
            }
        }
        free
    }

    /// Whether a request waits for the merge in hand, as every request did
    /// while the writer made it: another merge, a stop, what can move the
    /// merge target, a sweep of the whole board, and a change to the ticket
    /// being merged or to an agent on it. The rest of the board goes on, and
    /// so does reading this ticket. All but a stop and another ticket's merge
    /// wait for the notice too.
    pub(super) fn waits_for_merge(&self, env: &Envelope) -> bool {
        if !self.merges.barrier() {
            return false;
        }
        match &env.command {
            Command::Shutdown => return self.merges.holds_stop(),
            Command::MergeTicket { .. } | Command::AgentMergeTicket { .. }
                if self.merges.in_hand() =>
            {
                return true
            }
            Command::RestartServer
            | Command::PromoteMain
            | Command::SetMergeInto { .. }
            | Command::ApplySetup { .. }
            | Command::ApplySetupLike { .. }
            | Command::ImportBoard { .. }
            | Command::ApplyProposal { .. }
            | Command::UndoProposal { .. }
            | Command::ArchiveAll
            | Command::ReclaimAll => return true,
            Command::MoveTicket { id, .. } => return self.merges.holds(*id),
            // Where a person is looking, never what the ticket is.
            Command::SeenTicket { .. } | Command::OpenedTicket { .. } => return false,
            _ => {}
        }
        let meta = env.command.meta();
        if meta.action == Action::Read {
            return false;
        }
        if meta.subject.is_some_and(|id| self.merges.holds(id)) {
            return true;
        }
        if let Principal::Agent { session } = env.principal {
            if self.board.session(session).is_some_and(|s| self.merges.holds(s.ticket)) {
                return true;
            }
        }
        self.names_merging(&env.command)
    }

    /// `waits_for_merge` for a paired phone's command. One that asks after a
    /// command held here waits with it, or it would read as never received.
    pub(super) fn phone_waits_for_merge(
        &self,
        peer: &str,
        command: &mesimon_core::mesophon::Command,
    ) -> bool {
        use mesimon_core::mesophon::Request;
        if !self.merges.barrier() {
            return false;
        }
        match &command.request {
            Request::Status { command } => self.merges.holds_phone(peer, *command),
            Request::ApplyProposal { .. } | Request::UndoProposal { .. } => true,
            Request::Move { ticket, .. } => {
                ulid::Ulid::from_string(ticket).is_ok_and(|id| self.merges.holds(id))
            }
            request => request.is_write() && self.names_merging(request),
        }
    }

    /// Whether a request names a ticket whose merge is in hand: by its id, by
    /// any of its sessions, whichever field holds it, or by `key`.
    fn names_merging(&self, request: &impl serde::Serialize) -> bool {
        let Ok(value) = serde_json::to_value(request) else { return true };
        let sessions = self.board.sessions.iter().filter(|s| self.merges.holds(s.ticket));
        let tickets = self.board.tickets.iter().filter(|t| self.merges.holds(t.id));
        let names: Vec<String> =
            sessions.map(|s| s.id.to_string()).chain(tickets.map(|t| t.id.to_string())).collect();
        let keyed = |k: &str| self.board.ticket_by_key(k).is_some_and(|t| self.merges.holds(t.id));
        names_any(&value, &names, &keyed)
    }

    /// Why this ticket is not to be merged now, by what the board holds in
    /// memory. Asked as the merge begins and again before anything moves.
    fn merge_refused(&self, id: ulid::Ulid, by: &Principal) -> Option<Response> {
        if let Decision::Deny { .. } = authorize(by, &Action::Mutate, &Resource::Ticket { id }) {
            return Some(refused("not allowed"));
        }
        if self.board.ticket(id).is_some_and(|ticket| {
            mesimon_core::authorize::authorize_execution(by, ticket.effective_execution_policy())
                .denied()
        }) {
            return Some(refused("this ticket requires a human to merge it"));
        }
        // The owner's hold on an assistant-started agent's work (T-2050):
        // every merge passes here, the train's, the crown's and a person's,
        // as it begins and again before anything moves, and only the person
        // at this Mac is let through.
        if let Some(why) = self.merge_hold_refusal(id, by) {
            return Some(refused(why));
        }
        let Some(b) = self.worktrees.get(&id) else {
            return Some(refused("no worktree on this ticket"));
        };
        if b.branch.is_empty() {
            return Some(refused("worktree has no branch yet"));
        }
        // Git would move the base with nothing on disk to finish it by.
        if let Some(path) = self.merges.barred.get(&id).filter(|p| p.exists()) {
            return Some(refused(format!(
                "this mesimon cannot read the record of an earlier merge of this ticket: see \
                 whether that merge landed, then delete {}",
                path.display()
            )));
        }
        // The automatic notice is one-shot. Hold its destination before moving Git.
        if let Some(detail) = self.merge_input_wait(id, true) {
            if (!by.is_human() || self.crown_started(id)) && self.merged_notice_wanted() {
                return Some(refused(detail));
            }
        }
        // Quiet-tickets rule (author): never merge under a working agent.
        // A CLAUDE — a shell is pinned `Running` for the life of its pane
        // (D15), and an ff-merge never touches the worktree it sits in
        // (2026-09-04; it refused every `m` under a `!` shell before).
        self.board
            .sessions
            .iter()
            .any(|s| s.ticket == id && mesimon_core::quiet::is_working(s))
            .then(|| refused("sessions still working — wait for them to finish"))
    }

    /// Begin the merge (M4) or refuse it: `Provisioning` where it began and
    /// the outcome comes with `on_merge_step`. It merges only when clean and
    /// never resolves conflicts — that is MergeToAgent's job.
    pub(super) fn begin_merge(&mut self, id: ulid::Ulid, origin: Origin) -> Response {
        if self.recutting(id) || self.merges.running() {
            return Response::Err { message: WORKTREE_BUSY.into() };
        }
        let by = origin.by();
        let fresh = matches!(origin, Origin::Crown { fresh: true, .. });
        // A person's merge clears the train's memory of this ticket the way a
        // hand move clears the movegate's fuse.
        if by.is_human() {
            self.train.hand_touched(id);
        }
        // A crown whose flags are read first hears what they say first.
        if !fresh {
            if let Some(why) = self.merge_refused(id, &by) {
                return why;
            }
        }
        let Some(query) = self.branch_query(id) else {
            return refused("no worktree on this ticket");
        };
        let flags = fresh.then(|| self.merge_sample(id));
        self.merges.due = Some(Work::Look {
            repo: self.paths.repo_root.clone(),
            base: self.worktree_base_cached(),
            query,
            flags,
        });
        let b = &self.worktrees[&id];
        self.merges.active = Some(Merge {
            id,
            branch: b.branch.clone(),
            workspace: b.is_workspace(),
            base: String::new(),
            target: self.merge_target_gen,
            stamp: self.seen_token(id),
            stale: false,
            looked: Duration::ZERO,
            reply: None,
            origin,
        });
        Response::Provisioning
    }

    fn merge_sample(&mut self, id: ulid::Ulid) -> Sample {
        let queries = self.wt_queries(false, Some(id));
        let uncached = self.uncached_upstreams(&queries);
        Sample { queries, uncached }
    }

    fn absorb_merge_sample(&mut self, id: ulid::Ulid, samples: Vec<worktree::RepoSample>) {
        if samples.is_empty() {
            return;
        }
        for s in &samples {
            self.upstreams.entry(s.name.clone()).or_insert_with(|| s.upstream.clone());
        }
        // Under a number no older sample outranks.
        self.wt_seq = self.wt_seq.wrapping_add(1);
        let _ = self.absorb_worktree_flags(samples, self.wt_seq, Some(id));
    }

    /// The person's `m` (T-613), begun; `hand_merged` says how it ended.
    pub(super) fn hand_merge(&mut self, id: ulid::Ulid) -> Response {
        let begun = self.begin_merge(id, Origin::Person);
        self.merges.unanswered = matches!(begun, Response::Provisioning);
        begun
    }

    /// The crown's `merge_ticket` (T-613), begun. What is judged here first
    /// is whose merge it is and whether the branch is one a merge can take,
    /// each refusal in words naming the next step.
    pub(super) fn crown_merge(
        &mut self,
        ticket: ulid::Ulid,
        session: uuid::Uuid,
        key: String,
        target: ulid::Ulid,
        write: crownreceipt::Write,
    ) -> Response {
        if self.recutting(target) {
            return Response::Err { message: WORKTREE_BUSY.into() };
        }
        let by = Principal::Agent { session };
        // Before refusing, read this branch if the board is still refreshing
        // or the last sample had it behind (T-1183).
        let fresh = self.wt_refresh_pending
            || self.merge_state_word(target).as_deref() == Some("needs_rebase");
        if !fresh {
            if let Some(message) = self.crown_merge_refusal(target, &key) {
                // Fed as the merge road's own refusal is (T-782).
                self.feed.board_outcome(by.actor(), "merge_ticket", Some(target), "refused");
                return Response::Err { message };
            }
        }
        let origin = Origin::Crown { ticket, session, key: key.clone(), write, fresh };
        match self.begin_merge(target, origin) {
            begun @ Response::Provisioning => {
                self.merges.unanswered = true;
                begun
            }
            other => self.crown_unmerged(&by, target, &key, other),
        }
    }

    /// The crown's words for a merge that was not made, and its feed line.
    fn crown_unmerged(
        &mut self,
        by: &Principal,
        target: ulid::Ulid,
        key: &str,
        response: Response,
    ) -> Response {
        let Response::Merge { outcome, detail, .. } = response else { return response };
        let (word, message) = match outcome {
            MergeOutcome::NeedsRebase => {
                (Some("needs_rebase"), format!("{key}: {detail}: {}", rebase_first()))
            }
            MergeOutcome::Refused => (Some("refused"), format!("{key}: {detail}")),
            _ => (None, format!("{key}: {detail}")),
        };
        if let Some(word) = word {
            self.feed.board_outcome(by.actor(), "merge_ticket", Some(target), word);
        }
        Response::Err { message }
    }

    /// A worker's trip came back. The next one is due, or the merge is over:
    /// whoever asked is answered, and what waited behind it goes.
    pub(super) fn on_merge_step(&mut self, step: Step) {
        let before = self.session_saves.revision();
        // The notice's paste may be checked off the writer; the answer says
        // whether it went in, as a request's own does.
        self.steer_calls =
            self.merges.active.as_ref().is_some_and(|m| m.reply.is_some()).then(Vec::new);
        let done = self.merge_step(step);
        let steers = self.steer_calls.take().unwrap_or_default();
        let Some(done) = done else { return };
        self.persist_sessions();
        if let (Some((reply, caller)), Some(response)) = (done.reply, done.response) {
            let wait = self.session_saves.revision() != before;
            let (response, told) = self.caller_rules(caller, response);
            self.reply_after_steers(reply, response, told, wait, steers, Vec::new());
        }
        self.after_merge(done.id, done.landed, done.next);
    }

    /// What the merge held goes on: the starts, wakes and queued words of its
    /// ticket, after the merged notice, and the train's next candidate.
    fn after_merge(&mut self, id: ulid::Ulid, landed: bool, next: bool) {
        // A look at the ticket that landed meanwhile was dropped, and a turn
        // may be waiting to be judged on it. A landing sampled it itself.
        if !landed && self.awaiting_looks.contains_key(&id) {
            self.queue_ticket_flags(id);
        }
        if self.settle_looks() {
            self.broadcast();
        }
        self.recover_merge();
        self.replay_worktree_waiters(id);
        self.drain_queue();
        // A request held behind this one, a stop among them, goes first; the
        // train's own bucket comes round again.
        if next && self.merges.held.is_empty() {
            self.train_pass();
        }
        self.persist_sessions();
        self.broadcast();
    }

    fn merge_step(&mut self, step: Step) -> Option<Done> {
        match step {
            Step::Looked { base, reads, samples, took } => {
                let m = self.merges.active.as_mut()?;
                m.looked = took;
                match self.judge_merge(base, &reads, samples) {
                    Ok(work) => {
                        self.merges.due = Some(work);
                        None
                    }
                    Err(verdict) => {
                        let m = self.merges.active.take()?;
                        Some(self.conclude_merge(m, verdict, false))
                    }
                }
            }
            Step::Landed { outcome, reads, samples, took, record } => {
                let mut m = self.merges.active.take()?;
                // Before the board's own move of the card.
                m.stale = m.stamp != self.seen_token(m.id);
                let (mut verdict, unsaved) = self.merge_landed(&m, outcome, reads, samples, took);
                // Asked here and once: the record and the notice go by this.
                let tells = self.merge_tells(m.id, &m.origin);
                if let Some(mut record) = record {
                    record.notice = self.notice_pane(m.id, tells);
                    if let Verdict::Merged(detail) = &mut verdict {
                        if !self.merge_kept(&record, unsaved) {
                            detail.push_str(", and the board finishes it once its disk takes it");
                        }
                    } else {
                        Record::forget(&self.paths, m.id);
                    }
                }
                let done = self.conclude_merge(m, verdict, tells);
                self.forget_settled_notices();
                // The record says this was told: a kill before the tick's
                // flush would leave the feed without it for good.
                let _ = self.feed.flush();
                Some(done)
            }
            Step::Recovered { settled, base, reads, samples } => {
                let m = self.merges.active.take()?;
                let Origin::Recovered(record) = m.origin else { return None };
                let landed = self.merge_recovered(*record, settled, base, reads, samples);
                let _ = self.feed.flush();
                Some(Done { id: m.id, response: None, reply: None, landed, next: false })
            }
            Step::Failed => {
                let m = self.merges.active.take()?;
                self.journal.line("the merge worker stopped; its branch is read again");
                // It may have moved the base before it stopped: its record,
                // where it got that far, says what is left to do. One that
                // stops on that too leaves it to the next daemon.
                if !matches!(m.origin, Origin::Recovered(_)) {
                    let (records, _, barred) = load_merges(&self.paths);
                    self.merges.barred.extend(barred);
                    let left = |r: &Record| r.ticket == m.id && r.phase == Phase::Merging;
                    self.merges.unfinished.extend(records.into_iter().filter(left));
                }
                self.refresh_worktree_flags();
                let words = "the merge stopped before it could say how it ended";
                Some(self.conclude_merge(m, refused(words).into(), false))
            }
        }
    }

    /// The look is in: what git says of the branch, and whether the ticket is
    /// still one to merge. `Ok` is the only road to the fast-forward.
    fn judge_merge(
        &mut self,
        base: Option<String>,
        reads: &[gate_reads::LegRead],
        samples: Vec<worktree::RepoSample>,
    ) -> Result<Work, Verdict> {
        let m = self.merges.active.as_ref().expect("a merge is in hand");
        let (id, by, branch, workspace, target) =
            (m.id, m.origin.by(), m.branch.clone(), m.workspace, m.target);
        if target != self.merge_target_gen {
            let words = "the merge target changed during the request";
            return Err(Response::Err { message: words.into() }.into());
        }
        if self.worktree_base_cached().is_none() {
            self.base_branch = base;
        }
        stage!(self, "merge_preflight", self.absorb_merge_sample(id, samples));
        match &self.merges.active.as_ref().expect("a merge is in hand").origin {
            // A recovered one never comes here: git made it or did not.
            Origin::Person | Origin::Recovered(_) => {}
            Origin::Crown { ticket, session, key, .. } => {
                if !self.session_is_crown(*session) {
                    let message = self.crown_refusal(*ticket, key);
                    return Err(Response::Err { message }.into());
                }
                if let Some(message) = self.crown_merge_refusal(id, key) {
                    self.feed.board_outcome(by.actor(), "merge_ticket", Some(id), "refused");
                    return Err(Response::Err { message }.into());
                }
            }
            // The pass's own test, on the board as it stands now: a worker in
            // the shared checkout, a hand, a person who took the ticket back.
            Origin::Train { .. } => {
                if !self.train.is_armed()
                    || !self.train_busy().is_empty()
                    || self.rebase_look_out()
                    || !self.train_plan().merge.contains(&id)
                {
                    return Err(Verdict::Dropped);
                }
            }
        }
        if let Some(why) = self.merge_refused(id, &by) {
            return Err(why.into());
        }
        if self.worktrees[&id].branch != branch {
            return Err(Response::Err { message: WORKTREE_BUSY.into() }.into());
        }
        // A single-repo branch lands on the root's default branch; a
        // workspace leg on its own base (T-368), so a folder root with no
        // branch of its own refuses nothing there (T-754).
        let base = match self.worktree_base_cached() {
            Some(b) => b,
            None if workspace => String::new(),
            None => return Err(refused("no default branch found").into()),
        };
        let legs = self.legs_of(id);
        // The base a sentence names: the root's, or on a folder root the
        // legs' own.
        let base_word = if base.is_empty() {
            legs.iter()
                .map(|l| l.base.clone())
                .find(|b| !b.is_empty())
                .unwrap_or_else(|| "main".into())
        } else {
            base
        };
        // A branch whose tip never left the creation base is trivially an
        // ancestor of main — merge_check would call it "already merged".
        // Truth: there is nothing to merge yet (dogfood 2026-08-30).
        if !reads.iter().any(|r| !r.tip.is_empty() && r.leg.touched(&r.tip)) {
            return Err(refused("no commits on the branch yet — nothing to merge").into());
        }
        // The gate's own oracle (`ticket_merged`), so `m` never offers to
        // merge — or to rebase — a branch the card already calls merged: a PR
        // squashed into `origin/main` is merged without being an ancestor of
        // anything (T-267), and the ff check would answer "main moved" there.
        if self.open_pr(id).is_none() && self.reads_landed(id, reads, false) {
            let landed = self
                .wt_agg
                .get(&id)
                .map(|a| &a.merged_in)
                .filter(|s| !s.is_empty())
                .cloned()
                .unwrap_or(base_word);
            let words = format!("{branch} is already in {landed}");
            return Err(unmerged(MergeOutcome::AlreadyMerged, words).into());
        }
        // On a board whose branches land through pull requests (T-810) the
        // PR is the merge: the team reviews and presses the forge's button,
        // and mesimon never fast-forwards a worktree branch. `m`, the crown
        // and the train all hear this one sentence: the open PR's, the
        // forge's where every PR merged or closed (T-739, T-778), or that
        // one is to be opened.
        if self.through_prs() {
            return Err(refused(self.prs_refusal(id)).into());
        }
        let query = self.branch_query(id).expect("the binding was just read");
        let flags = self.merge_sample(id);
        let record = self.merge_record(id, &branch);
        // An earlier landing the disk still holds up is this one's to finish.
        self.merges.later.retain(|(_, r)| r.ticket != id);
        self.merges.owed.remove(&id);
        self.merges.unread.remove(&id);
        self.merges.active.as_mut().expect("a merge is in hand").base = base_word;
        // ff-only policy, leg by leg (T-368): every touched leg is judged
        // before any is moved — a base moved past the branch anywhere is the
        // agent's rebase + tests in its worktree first, and mesimon never
        // mints merge commits. Then each leg fast-forwards into its own
        // base, in order; a refusal midway leaves the ticket half landed and
        // says so, and the next `m` continues from there.
        let (base, paths) = (self.worktree_base_cached(), self.paths.clone());
        Ok(Work::Land { base, legs, query, flags, record, paths })
    }

    /// What the next daemon needs should this one be killed in the merge.
    fn merge_record(&self, id: ulid::Ulid, branch: &str) -> Record {
        let origin = &self.merges.active.as_ref().expect("a merge is in hand").origin;
        let by = match origin {
            Origin::Crown { session, .. } => By::Crown(*session),
            Origin::Train { .. } => By::Train,
            _ => By::Person,
        };
        let notice = self.notice_pane(id, self.merge_tells(id, origin));
        let column = self.board.ticket(id).map(|t| t.column.clone()).unwrap_or_default();
        Record::new(id, branch.to_owned(), column, self.board.merge_into.clone(), by, notice)
    }

    /// Whether the agent of a merge this one asked for is told of it, as the
    /// prefs stand. For a merge that landed it is asked once.
    fn merge_tells(&self, id: ulid::Ulid, origin: &Origin) -> bool {
        match origin {
            Origin::Crown { .. } => self.merged_notice_wanted(),
            Origin::Train { .. } => self.train.notice(),
            // A person's own worker is theirs to tell (`hand_merged`).
            _ => self.crown_started(id) && self.merged_notice_wanted(),
        }
    }

    fn notice_pane(&self, id: ulid::Ulid, tells: bool) -> Option<uuid::Uuid> {
        self.board.pane_target(id).filter(|_| tells).map(|s| s.id)
    }

    /// The base this ticket's landed merge went into, for its notice.
    pub(super) fn merged_base(&self, id: ulid::Ulid) -> Option<String> {
        let (record, _) = self.merges.kept.get(&id)?;
        record.base_words(self.worktrees.get(&id).is_some_and(Binding::is_workspace))
    }

    fn crown_started(&self, id: ulid::Ulid) -> bool {
        self.board.live_agent(id).is_some_and(|rec| rec.started_by.is_some())
    }

    /// The fast-forward is back: the board takes what it left, and the card
    /// moves on, or why its move could not be saved.
    fn merge_landed(
        &mut self,
        m: &Merge,
        outcome: worktree::LegMerge,
        reads: Vec<gate_reads::LegRead>,
        samples: Vec<worktree::RepoSample>,
        took: Duration,
    ) -> (Verdict, Option<String>) {
        let mut unsaved = None;
        let (id, branch, base) = (m.id, &m.branch, &m.base);
        let moved = !reads.is_empty();
        if moved {
            stage!(self, "merge_refresh", self.absorb_merge_sample(id, samples));
            stage!(self, "merge_refresh_all", self.refresh_worktree_flags());
            // The merge just moved the checkout's branch: the header's `↑`
            // should say so before the next 10 s bucket.
            self.queue_git_sample();
        }
        let verdict = match outcome {
            worktree::LegMerge::Nothing => {
                refused("no commits on the branch yet — nothing to merge").into()
            }
            worktree::LegMerge::Already => {
                let words = format!("{branch} is already in {base}");
                unmerged(MergeOutcome::AlreadyMerged, words).into()
            }
            worktree::LegMerge::NeedsRebase(moved) => {
                let which = if m.workspace {
                    moved.iter().map(|(n, _)| worktree::leg_word(n)).collect::<Vec<_>>().join(", ")
                } else {
                    base.clone()
                };
                unmerged(MergeOutcome::NeedsRebase, format!("{which} moved — rebase first")).into()
            }
            worktree::LegMerge::Merged(landed) => {
                self.journal.line(&format!(
                    "merged {} off the writer ∙ {} ms to read ∙ {} ms to land",
                    self.board.ticket(id).map(|t| t.short_key.as_str()).unwrap_or("a branch"),
                    m.looked.as_millis(),
                    took.as_millis()
                ));
                // What it landed on is no longer where the board's branches
                // land, so the card is not done and its agent hears nothing.
                if m.target != self.merge_target_gen {
                    let words = format!(
                        "{branch} merged into {base}, and the merge target has changed since"
                    );
                    return (refused(words).into(), None);
                }
                unsaved = stage!(self, "merge_move", self.move_landed(id, reads));
                stage!(self, "merge_save", self.persist_and_notify());
                Verdict::Merged(if m.workspace {
                    format!("{branch} merged into {}", worktree::landed_words(&landed))
                } else {
                    format!("{branch} merged into {base}")
                })
            }
            worktree::LegMerge::Refused { leg, base: leg_base, error, full_disk, .. } => {
                if moved {
                    // Some legs did land: the card must say so now.
                    self.persist_and_notify();
                }
                let detail = worktree::merge_refusal_detail(&error, &leg_base);
                let detail = if m.workspace {
                    format!("{}: {detail}", worktree::leg_word(&leg))
                } else {
                    detail
                };
                match full_disk {
                    Some(path) => Verdict::Full(refused(detail), path),
                    None => refused(detail).into(),
                }
            }
        };
        (verdict, unsaved)
    }

    /// Tell whoever asked, each in their own road's words, and the agent
    /// where `tells`.
    fn conclude_merge(&mut self, m: Merge, verdict: Verdict, tells: bool) -> Done {
        let Merge { id, origin, stale, reply, .. } = m;
        let by = origin.by();
        let landed = matches!(verdict, Verdict::Merged(_));
        let mut next = false;
        let response = match (origin, verdict) {
            (_, Verdict::Dropped) => None,
            // Only a worker that stopped twice.
            (Origin::Recovered(_), _) => None,
            (Origin::Person, Verdict::Merged(detail)) => Some(self.hand_merged(id, detail, tells)),
            (Origin::Person, Verdict::Not(r) | Verdict::Full(r, _)) => {
                if matches!(r, Response::Merge { outcome: MergeOutcome::AlreadyMerged, .. }) {
                    self.feed.board("local", "merge_ticket", Some(id));
                }
                Some(r)
            }
            (Origin::Crown { ticket, session, key, write, .. }, Verdict::Merged(detail)) => {
                let write = (!stale).then_some(write);
                let own = self.session_is_crown(session).then_some(ticket);
                Some(self.crown_merged(own, id, key, write, detail, &by, tells))
            }
            (Origin::Crown { key, .. }, Verdict::Not(r) | Verdict::Full(r, _)) => {
                Some(self.crown_unmerged(&by, id, &key, r))
            }
            (Origin::Train { .. }, Verdict::Merged(_)) => {
                self.train_merged(id, &by, tells);
                None
            }
            (Origin::Train { tip }, verdict) => {
                let (response, full_disk) = match verdict {
                    Verdict::Full(r, path) => (Some(r), Some(path)),
                    Verdict::Not(r) => (Some(r), None),
                    _ => (None, None),
                };
                // NeedsRebase / AlreadyMerged: the cached flags lagged git;
                // the refresh before the next pass will not.
                if let Some(Response::Merge { outcome: MergeOutcome::Refused, detail, .. }) =
                    response
                {
                    self.record_train_refusal(id, tip, &detail, full_disk);
                    next = true;
                }
                None
            }
        };
        Done { id, response, reply, landed, next }
    }

    /// A person's merge landed (T-613): for a worker the crown started the
    /// merged notice goes in the same step where the pref is on, so the
    /// crown's `merged` wake waits for that notice turn (T-596) and the
    /// person's second `m` is not owed — the dialog reads `notified` and
    /// skips its "tell the agent" stage. A person's own worker keeps the
    /// two steps: the one who started it is the one who tells it.
    fn hand_merged(&mut self, id: ulid::Ulid, detail: String, tells: bool) -> Response {
        let by = Principal::Local;
        let notified =
            stage!(self, "merge_notice", self.notice_after_merge(id, &by, tells)) == "sent";
        self.feed.board("local", "merge_ticket", Some(id));
        Response::Merge { outcome: MergeOutcome::Merged, detail, notified }
    }

    /// The crown's receipt. `write` is `None` where the ticket moved under
    /// the merge: a fresh stamp then would pass for a read of what the crown
    /// has not seen. `own` is `None` where the crown moved on during the
    /// landing: the merge is then news to the next one.
    #[allow(clippy::too_many_arguments)]
    fn crown_merged(
        &mut self,
        own: Option<ulid::Ulid>,
        target: ulid::Ulid,
        key: String,
        write: Option<crownreceipt::Write>,
        detail: String,
        by: &Principal,
        tells: bool,
    ) -> Response {
        self.feed.board_outcome(by.actor(), "merge_ticket", Some(target), "merged");
        let notice = stage!(self, "merge_notice", self.notice_after_merge(target, by, tells));
        let seen = match (own, write) {
            (None, _) => None,
            (Some(own), Some(write)) => self.crown_touched(own, target, "merged", write),
            (Some(own), None) => {
                self.crown_mark(own, target, "merged");
                self.crown_observed_merge(target);
                None
            }
        };
        if notice == "sent" {
            self.after_paste(target, move |d, pasted| {
                if pasted {
                    d.await_notice_turn(target);
                }
            });
        }
        if let Some(o) = self
            .owed
            .values()
            .find(|o| notice == "sent" && o.seat == target && o.asked == Some(TurnAsk::Merge))
        {
            let next = crownreceipt::Prompt::Delivery(o.receipt_id);
            self.allow_receipt_prompt(target, next);
        }
        Response::AgentMerged {
            key: self.board.ticket(target).map(|t| t.short_key.clone()).unwrap_or(key),
            detail,
            notice: notice.to_string(),
            seen,
        }
    }

    fn train_merged(&mut self, id: ulid::Ulid, by: &Principal, tells: bool) {
        self.train_acted_ms = mesimon_core::clock::now_ms();
        self.feed.board("automation", "merge_train_merged", Some(id));
        if tells {
            self.send_merged_notice(id, by, true);
        }
    }

    /// Paste the merged notice into `id`'s agent after a merge the board made
    /// (T-613), in the words of the road that made it. The word is the
    /// receipt's: `sent`, `no_pane` or `failed`.
    pub(super) fn send_merged_notice(
        &mut self,
        id: ulid::Ulid,
        by: &Principal,
        train: bool,
    ) -> &'static str {
        let (landed, sent, failed) = if train {
            let failed = "merge_train_refused:deliver_failed";
            ("merge_train_notice_landed", "merge_train_notified", failed)
        } else {
            ("merge_notice_landed", "merge_notified", "merge_notice_failed")
        };
        // It goes once the landing is on the disk, and not before.
        if self.merges.waits_for_disk(id) {
            return "failed";
        }
        if self.board.pane_target(id).is_none() {
            if train {
                self.feed.board("automation", "merge_train_refused:no_pane", Some(id));
            }
            return "no_pane";
        }
        let req = mesimon_core::command::MergeRequest::MergedNotice;
        let ack = Ack { by: "automation", word: landed, landed: true, ..Ack::PROMPT };
        if !matches!(self.merge_to_agent(id, req, by, ack), Response::Ok) {
            // The disk took no record of its leaving: said, and owed again.
            if self.merges.owed.contains_key(&id) {
                return "failed";
            }
            self.feed.board("automation", failed, Some(id));
            return "failed";
        }
        self.feed_after_paste(id, "automation", sent, failed);
        "sent"
    }

    /// Drive a merge a unit test began to its end, on this thread: what
    /// `begun` said, or the outcome.
    #[cfg(test)]
    pub(super) fn merge_to_end(&mut self, begun: Response) -> Response {
        self.merges.unanswered = false;
        let mut said = None;
        self.steer_calls = Some(Vec::new());
        while let Some(work) = self.merges.take_due() {
            if let Some(done) = self.merge_step(work.run()) {
                said = done.response.or(said);
                self.after_merge(done.id, done.landed, done.next);
            }
        }
        self.type_notices();
        let failed = self
            .steer_calls
            .take()
            .unwrap_or_default()
            .into_iter()
            .any(|call| call.try_recv().is_ok_and(|sent: Result<(), String>| sent.is_err()));
        match said.as_mut() {
            Some(Response::Merge { notified, .. }) if failed => *notified = false,
            Some(Response::AgentMerged { notice, .. }) if failed => *notice = "failed".into(),
            _ => {}
        }
        said.unwrap_or(begun)
    }

    /// The notices' workers, on this thread.
    #[cfg(test)]
    pub(super) fn type_notices(&mut self) {
        for job in self.merges.take_notices() {
            let (id, receipt) = job.names();
            let end = job.run(|read| self.notice_seen(id, receipt, read));
            if let Some(end) = end {
                self.notice_pasted(id, receipt, end);
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
