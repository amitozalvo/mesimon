//! Where a start runs while no worktree can be cut in this folder (T-2134).
//!
//! Whether one can is git's to say, and the writer never waits for git
//! (T-857): a worker reads the folder, and what asked is handled when the
//! answer is in, against the seats and the checkout as they stand then. A
//! client's request waits whole, so its reply says what happened. A queued
//! start stays in the queue. A start from any other road is parked with those
//! waiting for a worktree. A folder last seen able to cut one is not read.

use super::*;
use crate::worktree::Folder;

#[derive(Default)]
pub(super) struct FolderReads {
    /// What a worker just read, for the turn that lands it, and with `next`
    /// for the turn after it, which handles the request it was read for.
    now: Option<Folder>,
    next: bool,
    /// The queue asked and has no answer yet.
    draining: bool,
    /// No git sample has landed since the daemon came up.
    unsampled: bool,
    /// Tickets whose parked start waits for a read.
    waits: Vec<ulid::Ulid>,
}

impl Daemon {
    /// Before each turn: a reading is for the turn it was made for.
    pub(super) fn folder_turn(&mut self) {
        if !std::mem::take(&mut self.folder.next) {
            self.folder.now = None;
        }
    }

    pub(super) fn folder_unsampled(&mut self, unsampled: bool) {
        self.folder.unsampled = unsampled;
    }

    /// The folder as this turn's reading has it, or as last sampled.
    pub(super) fn folder_here(&self) -> Folder {
        let root = &self.paths.repo_root;
        match self.folder.now {
            Some(folder) => folder,
            None if worktree::no_repo(root) => Folder::NoRepo,
            None if self.git_cache.no_worktree => Folder::NoCommits,
            None => Folder::Worktrees,
        }
    }

    /// No ticket's worktree can be cut in this folder now: no repository here
    /// or under it, or one with no commit.
    fn no_worktree_here(&self) -> bool {
        self.folder.now.map_or(self.git_cache.no_worktree, |f| f != Folder::Worktrees)
    }

    /// The folder may cut none, and this turn has not read it.
    fn folder_in_doubt(&self) -> bool {
        self.folder.now.is_none() && (self.git_cache.no_worktree || self.folder.unsampled)
    }

    /// A start on `ticket` waits for the folder to be read.
    pub(super) fn folder_unread(&self, ticket: ulid::Ulid) -> bool {
        self.folder_in_doubt() && self.asks_worktree(ticket) && self.could_be_cut(ticket)
    }

    /// `env` may start an agent, or needs to know the folder: it is handled
    /// once a worker has read it.
    pub(super) fn waits_for_folder(&self, env: &Envelope) -> bool {
        match &env.command {
            Command::ApplySetup { .. } | Command::ApplySetupLike { .. } => {
                self.folder.now.is_none()
            }
            Command::SpawnSession { ticket, .. }
            | Command::SpawnSessionTakeover { ticket, .. }
            | Command::StartHelper { ticket, .. }
            | Command::PromptSession { ticket, .. }
            | Command::SendQueuedAsk { ticket, .. } => self.folder_unread(*ticket),
            Command::PromptColumn { .. }
            | Command::AgentStartTicket { .. }
            | Command::AgentHelper { .. }
            | Command::AgentAskTicket { .. } => self.folder_in_doubt(),
            _ => false,
        }
    }

    /// Read the folder on a worker, for `request` or for what waits here.
    pub(super) fn read_folder(&self, request: Option<Msg>) {
        let root = self.paths.repo_root.clone();
        let request = request.map(Box::new);
        self.off_writer(move || Msg::FolderRead(worktree::folder(&root), request));
    }

    /// The queue's next start needs the folder read.
    pub(super) fn read_folder_for_queue(&mut self) {
        if !std::mem::replace(&mut self.folder.draining, true) {
            self.read_folder(None);
        }
    }

    /// A parked start of `ticket` needs the folder read.
    pub(super) fn read_folder_for(&mut self, ticket: ulid::Ulid) {
        if !self.folder.waits.contains(&ticket) {
            self.folder.waits.push(ticket);
            self.read_folder(None);
        }
    }

    /// A worker read the folder. The request it was read for is the caller's
    /// to handle next; without one, what waited here goes.
    pub(super) fn on_folder_read(
        &mut self,
        folder: Folder,
        request: Option<Box<Msg>>,
    ) -> Option<Msg> {
        (self.folder.now, self.folder.unsampled) = (Some(folder), false);
        let none = folder != Folder::Worktrees;
        if self.git_cache.no_worktree != none {
            self.git_cache.no_worktree = none;
            self.queue_git_sample();
            self.broadcast();
        }
        if let Some(request) = request {
            self.folder.next = true;
            return Some(*request);
        }
        self.folder.draining = false;
        for ticket in std::mem::take(&mut self.folder.waits) {
            self.replay_spawns(ticket);
        }
        self.drain_queue();
        self.persist_and_notify();
        None
    }

    /// Tickets whose parked start would run on the shared checkout, as the
    /// folder was last seen: they hold it as a queued start does.
    pub(super) fn folder_waits(&self) -> impl Iterator<Item = ulid::Ulid> + '_ {
        self.folder.waits.iter().copied().filter(|_| self.no_worktree_here())
    }

    fn asks_worktree(&self, ticket: ulid::Ulid) -> bool {
        self.board
            .ticket(ticket)
            .is_some_and(|t| t.workspace_strategy() == WorkspaceStrategy::Worktree)
    }

    /// The ticket has no worktree and never had one: no binding, or one a
    /// failed first cut left with nothing in it.
    fn never_cut(&self, ticket: ulid::Ulid) -> bool {
        self.worktrees.get(&ticket).is_none_or(|b| {
            matches!(b.status, BindingStatus::Error { .. })
                && b.branch.is_empty()
                && b.path.as_os_str().is_empty()
        })
    }

    /// The ticket has no worktree, and a start on it would cut one rather
    /// than wait (`resolve_spawn_cwd`).
    fn could_be_cut(&self, ticket: ulid::Ulid) -> bool {
        self.never_cut(ticket)
            && !self.tree_busy(&ticket)
            && !self.merging(ticket)
            && !self.unlocking.contains(&ticket)
            && !self.worktrees_barred
    }

    /// A start on this ticket now runs on the shared checkout although the
    /// ticket is set to a worktree. The setting stays, so the same ticket
    /// started after the first commit gets its worktree; one whose agent did
    /// start is stamped (`stamp_fallback`) and stays where it is.
    pub(super) fn start_falls_back(&self, ticket: ulid::Ulid) -> bool {
        self.asks_worktree(ticket) && self.worktree_out_of_reach(ticket)
    }

    /// The ticket has no worktree and this folder can cut it none.
    pub(super) fn worktree_out_of_reach(&self, ticket: ulid::Ulid) -> bool {
        self.no_worktree_here() && self.could_be_cut(ticket)
    }

    /// An agent started on `ticket` now runs on the shared checkout, by the
    /// ticket's setting or for want of a worktree.
    fn starts_on_checkout(&self, ticket: ulid::Ulid) -> bool {
        self.start_falls_back(ticket)
            || self
                .board
                .ticket(ticket)
                .is_some_and(|t| t.workspace_strategy() == WorkspaceStrategy::SharedCheckout)
    }

    /// Why the crown on `crown` puts no agent of `ticket` on the shared
    /// checkout now: another ticket's agent holds it. The ticket's own agents
    /// share its folder.
    pub(super) fn crown_checkout_refusal(
        &self,
        crown: ulid::Ulid,
        ticket: ulid::Ulid,
    ) -> Option<String> {
        let who = self.checkout_held(&[crown, ticket])?;
        let why = if self.start_falls_back(ticket) {
            "no worktree can be cut here before the folder has a git repository with a commit"
        } else {
            "its ticket works on the shared checkout"
        };
        Some(format!("{who}, where it would run: {why}; wait"))
    }

    /// Why the crown starts no new helper on `ticket`: it would run on a
    /// checkout another ticket's agent holds.
    pub(super) fn crown_helper_start_refusal(
        &self,
        crown: ulid::Ulid,
        ticket: ulid::Ulid,
    ) -> Option<String> {
        self.starts_on_checkout(ticket)
            .then(|| self.crown_checkout_refusal(crown, ticket))
            .flatten()
    }

    /// Why the crown wakes no helper `id`: the folder its conversation goes
    /// on in is a checkout another ticket's agent holds.
    pub(super) fn crown_helper_wake_refusal(
        &self,
        crown: ulid::Ulid,
        id: uuid::Uuid,
    ) -> Option<String> {
        let rec = self.board.session(id)?;
        if self.helper_on_root(rec.ticket) {
            return self.root_held(crown);
        }
        (std::path::Path::new(&rec.cwd) == self.paths.repo_root)
            .then(|| self.crown_checkout_refusal(crown, rec.ticket))
            .flatten()
    }

    /// An agent of `ticket` is up on the shared checkout: a ticket set to a
    /// worktree is a shared checkout ticket from here, so every later reader
    /// (the checkout's queue, a wake, the merge, the crown) finds what is so,
    /// and a repository made afterwards moves nobody. A binding a failed cut
    /// left goes with it. An agy still staged is not up yet: `agy_published`
    /// says so, or that it never came up and the ticket keeps its setting.
    pub(super) fn stamp_fallback(&mut self, ticket: ulid::Ulid, session: uuid::Uuid) {
        let on_root = self.board.session(session).is_some_and(|s| {
            !s.agy_starting() && std::path::Path::new(&s.cwd) == self.paths.repo_root
        });
        if !on_root || !self.asks_worktree(ticket) || !self.never_cut(ticket) {
            return;
        }
        if self.worktrees.remove(&ticket).is_some() {
            self.persist_worktrees();
            self.forget_ticket_flags(ticket);
        }
        // The agent runs either way, so a save that fails is said and the
        // board goes on with what is so.
        if let Err(message) = self.save_ticket_change(ticket, Ticket::fall_back) {
            eprintln!("mesimon: the shared checkout start was not saved: {message}");
            if let Some(t) = self.board.ticket_mut(ticket) {
                t.fall_back();
            }
        }
        self.feed.board("daemon", "worktree_fell_back", Some(ticket));
        self.broadcast();
    }
}

#[cfg(test)]
mod tests {
    use super::super::queued_person_push_tests::{daemon, worker_ticket};
    use super::*;

    /// Git commands this thread, the tests' writer, has made.
    fn forks() -> usize {
        crate::git::MADE.with(std::cell::Cell::get)
    }

    /// The reading a worker sent, its thread having run git.
    fn reading(rx: &std::sync::mpsc::Receiver<Msg>) -> Folder {
        loop {
            match rx.recv_timeout(Duration::from_secs(20)).expect("a worker's reading") {
                Msg::FolderRead(folder, None) => return folder,
                _ => continue,
            }
        }
    }

    fn unread(rx: &std::sync::mpsc::Receiver<Msg>) -> bool {
        !rx.try_iter().any(|m| matches!(m, Msg::FolderRead(..)))
    }

    /// A board in a repository with no commit, an agent at work in it, and a
    /// ticket set to a worktree whose start waits in the queue behind it.
    fn bed(dir: &std::path::Path) -> (Daemon, ulid::Ulid, std::sync::mpsc::Receiver<Msg>) {
        let (mut d, _, rx) = daemon(dir);
        let root = &d.paths.repo_root;
        crate::testrepo::run(root, &["init", "-q", "-b", "main"]);
        crate::testrepo::run(root, &["config", "user.email", "t@t"]);
        crate::testrepo::run(root, &["config", "user.name", "t"]);
        d.git_cache.no_worktree = true;
        let (ticket, first) = (ulid::Ulid::new(), d.board.sessions[0].ticket);
        d.board.tickets.push(worker_ticket(first, "TODO", "a"));
        let mut next = worker_ticket(ticket, "TODO", "b");
        next.short_key = "T-2".into();
        next.workspace = Some(WorkspaceStrategy::Worktree);
        d.board.tickets.push(next);
        d.board.sessions[0].set_state(SessionState::Running);
        d.queued.clear();
        let seat = QueuedSeat::Start(AgentProvider::ClaudeCode, None);
        let key = SeatKey::primary(ticket);
        d.park_ask(key, seat, "after you".into(), Asker::Person, false, false).unwrap();
        (d, ticket, rx)
    }

    fn at_rest(d: &mut Daemon, state: SessionState) {
        d.board.sessions[0].set_state(state);
    }

    const IDLE: SessionState = SessionState::Idle { stop_reason: StopReason::EndTurn };

    /// The queue hands a start over without one git command on the writer: a
    /// worker reads the folder, once however often the queue is drained, and
    /// the checkout is looked at again when the reading lands.
    #[test]
    fn the_queue_runs_no_git_and_looks_again_when_the_folder_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, ticket, rx) = bed(dir.path());
        let before = forks();
        d.drain_queue();
        assert!(unread(&rx), "nothing to read for while the checkout is held");
        at_rest(&mut d, IDLE);
        d.drain_queue();
        d.drain_queue();
        assert_eq!((forks(), d.queued.len()), (before, 1), "the words keep their place");
        assert_eq!(reading(&rx), Folder::NoCommits);
        assert!(unread(&rx), "one reading");

        // The first agent took a turn meanwhile.
        at_rest(&mut d, SessionState::Running);
        assert!(d.on_folder_read(Folder::NoCommits, None).is_none());
        d.folder_turn();
        assert_eq!((forks(), d.queued.len()), (before, 1), "still behind it");
        assert!(d.pending_spawns.is_empty() && d.board.agent_or_corpse(ticket).is_none());
        assert!(d.folder_unread(ticket), "a reading is for its own turn");
    }

    /// The first commit, made while the words waited: the same start has a
    /// worktree cut, and the writer still ran nothing.
    #[test]
    fn a_queued_start_gets_its_worktree_after_the_first_commit() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, ticket, rx) = bed(dir.path());
        crate::testrepo::commit(&d.paths.repo_root, "a.txt", "hello", "first");
        at_rest(&mut d, IDLE);
        let before = forks();
        d.drain_queue();
        let folder = reading(&rx);
        assert_eq!(folder, Folder::Worktrees);
        assert!(d.on_folder_read(folder, None).is_none());
        d.folder_turn();
        assert_eq!(forks(), before);
        assert!(d.queued.is_empty());
        let [start] = &d.pending_spawns[..] else { panic!("the start waits for its tree") };
        assert_eq!((start.ticket, start.prompt.as_deref()), (ticket, Some("after you")));
        assert!(d.worktrees.contains_key(&ticket), "and the tree is being cut");
        assert!(!d.git_cache.no_worktree && !d.folder_unread(ticket));
        assert_eq!(
            d.board.ticket(ticket).unwrap().workspace,
            Some(WorkspaceStrategy::Worktree),
            "a worktree ticket still"
        );
    }

    /// A request that may start an agent is handled whole on the reading, and
    /// one that cannot is not held up. No other turn sees the reading.
    #[test]
    fn a_request_waits_for_the_reading_and_no_other_turn_sees_it() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, ticket, _rx) = bed(dir.path());
        let env = |command| Envelope { principal: Principal::Local, command };
        let start = env(Command::SpawnSession {
            ticket,
            kind: SessionKind::Claude,
            submit_prompt: true,
            plan: false,
        });
        assert!(d.waits_for_folder(&start));
        assert!(!d.waits_for_folder(&env(Command::Snapshot)));
        assert!(d.on_folder_read(Folder::NoCommits, Some(Box::new(Msg::Tick))).is_some());
        d.folder_turn();
        assert!(!d.waits_for_folder(&start), "handled now");
        d.folder_turn();
        assert!(d.waits_for_folder(&start), "the next one reads afresh");
        // Where a worktree was seen to be possible, nothing waits.
        d.git_cache.no_worktree = false;
        assert!(!d.waits_for_folder(&start));
        d.folder_unsampled(true);
        assert!(d.waits_for_folder(&start), "the daemon has just come up");
    }

    /// The crown's start that waited for the reading finds another agent on
    /// the checkout: it does not join it.
    #[test]
    fn a_crown_start_looks_at_the_checkout_again_as_it_launches() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, ticket, _rx) = bed(dir.path());
        d.queued.clear();
        at_rest(&mut d, IDLE);
        let crown = ulid::Ulid::new();
        let source = SpawnSource::Crown(crown);
        let r = d.spawn_session(ticket, SessionKind::Claude, true, None, source, false);
        assert!(matches!(r, Response::Provisioning), "{r:?}");
        assert!(d.folder_waits().eq([ticket]), "it holds the checkout meanwhile");
        at_rest(&mut d, SessionState::Running);
        let _ = d.on_folder_read(Folder::NoCommits, None);
        assert!(d.pending_spawns.is_empty() && d.board.agent_or_corpse(ticket).is_none());
        let refusal = d.crown_checkout_refusal(crown, ticket).unwrap();
        assert!(refusal.contains("T-1") && refusal.contains("no worktree can be cut"), "{refusal}");
    }
}
