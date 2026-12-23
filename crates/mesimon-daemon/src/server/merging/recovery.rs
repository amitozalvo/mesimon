//! A merge the last daemon was killed in, finished by this one (`record`).
//! It is a merge in hand like any other until git has been asked, so what
//! would meet it waits; the notice then goes once the agent is at rest.
use super::*;

/// A Claude seat a restart left unread takes the notice after this long.
const UNREAD_SEAT_MS: u64 = 5_000;

impl Daemon {
    pub(in crate::server) fn restore_merges(
        &mut self,
        records: Vec<Record>,
        barred: std::collections::HashSet<ulid::Ulid>,
    ) {
        self.merges.barred = barred;
        for record in records {
            if self.board.ticket(record.ticket).is_none() {
                Record::forget(&self.paths, record.ticket);
            } else if record.landed {
                self.owe_notice(record);
            } else {
                self.merges.unfinished.push_back(record);
            }
        }
        self.recover_merge();
    }

    /// The next merge to ask git about, where none is in hand.
    pub(super) fn recover_merge(&mut self) {
        if self.merges.running() {
            return;
        }
        let Some(record) = self.merges.unfinished.pop_front() else { return };
        let id = record.ticket;
        self.merges.due = Some(Work::Recover {
            record: record.clone(),
            base: self.worktree_base_cached(),
            repo: self.paths.repo_root.clone(),
            query: self.branch_query(id),
            flags: self.merge_sample(id),
        });
        self.merges.active = Some(Merge {
            id,
            branch: record.branch.clone(),
            workspace: self.worktrees.get(&id).is_some_and(Binding::is_workspace),
            base: String::new(),
            target: self.merge_target_gen,
            stamp: String::new(),
            stale: true,
            looked: Duration::ZERO,
            reply: None,
            origin: Origin::Recovered(Box::new(record)),
        });
    }

    /// Git has said whether the merge was made: the card goes where it would
    /// have gone, unless it has been moved since.
    pub(super) fn merge_recovered(
        &mut self,
        record: Record,
        made: bool,
        base: Option<String>,
        reads: Vec<gate_reads::LegRead>,
        samples: Vec<worktree::RepoSample>,
    ) -> bool {
        let id = record.ticket;
        let key = self.board.ticket(id).map(|t| t.short_key.clone()).unwrap_or_default();
        if self.worktree_base_cached().is_none() {
            self.base_branch = base;
        }
        // A target changed by hand since is not the one this merge met.
        let made = made && record.into == self.board.merge_into;
        self.journal.line(&format!(
            "the last daemon stopped while it merged {key} ∙ {}",
            if made { "git had made the merge" } else { "nothing to finish" }
        ));
        if !made {
            Record::forget(&self.paths, id);
            self.refresh_worktree_flags();
            return false;
        }
        self.absorb_merge_sample(id, samples);
        self.refresh_worktree_flags();
        if self.board.ticket(id).is_some_and(|t| t.column == record.column) {
            self.merges.landed = Some((id, reads));
            self.move_on_merged(id);
            self.merges.landed = None;
        }
        self.persist_and_notify();
        self.keep_merge(record.clone());
        match &record.by {
            By::Train => self.feed.board("automation", "merge_train_merged", Some(id)),
            by => {
                let by = by.principal();
                self.feed.board_outcome(by.actor(), "merge_ticket", Some(id), "merged");
            }
        }
        if let Some(record) = self.merges.kept.remove(&id) {
            self.owe_notice(record);
        }
        true
    }

    fn owe_notice(&mut self, record: Record) {
        if record.notice.is_some() {
            self.merges.owed.insert(record.ticket, record);
        } else {
            Record::forget(&self.paths, record.ticket);
        }
    }

    /// The card has moved and is saved: from here the notice alone is owed,
    /// or nothing is.
    pub(super) fn keep_merge(&mut self, mut record: Record) {
        let id = record.ticket;
        record.landed = true;
        if record.notice.is_none() {
            return Record::forget(&self.paths, id);
        }
        if let Err(e) = record.save(&self.paths) {
            // The older file still says it all but this: the card's column
            // does, and it is not moved twice.
            self.journal.line(&format!("a merge's record could not be saved: {e}"));
        }
        self.merges.kept.insert(id, record);
    }

    /// The notice leaves for the agent now. Forgotten before its first key: a
    /// daemon killed between the two sends none, and never a second.
    pub(in crate::server) fn notice_leaves(&mut self, ticket: ulid::Ulid) {
        if self.merges.kept.remove(&ticket).is_some() {
            Record::forget(&self.paths, ticket);
        }
    }

    /// `notice_leaves` for the words `session` is owed, where they are it.
    pub(in crate::server) fn owed_notice_leaves(&mut self, session: uuid::Uuid) {
        if let Some(ticket) = self.owed.get(&session).filter(|o| o.notice).map(|o| o.ticket) {
            self.notice_leaves(ticket);
        }
    }

    /// Whether these words are a notice the next daemon sends by its record.
    pub(in crate::server) fn notice_kept(&self, o: &Owed) -> bool {
        o.notice && self.merges.kept.contains_key(&o.ticket)
    }

    /// Records whose notice went nowhere are over, and one a restart left
    /// goes to its agent once it is at rest.
    pub(in crate::server) fn tick_merge_notices(&mut self, now: u64) {
        self.forget_unsent_notices();
        // A tmux that never answers holds nobody past a prompt's own window.
        self.merges.typing.retain(|_, (_, since)| now < *since + INFLIGHT_MS);
        if self.merges.owed.is_empty() {
            return;
        }
        let ready: Vec<ulid::Ulid> =
            self.merges.owed.keys().copied().filter(|t| self.notice_ready(*t, now)).collect();
        for id in ready {
            let Some(record) = self.merges.owed.remove(&id) else { continue };
            let session = record.notice;
            let (by, train) = (record.by.principal(), record.by == By::Train);
            self.merges.kept.insert(id, record);
            if self.board.pane_target(id).map(|s| s.id) == session {
                self.send_merged_notice(id, &by, train);
            } else {
                let word =
                    if train { "merge_train_refused:no_pane" } else { "merge_notice_failed" };
                self.feed.board("automation", word, Some(id));
            }
        }
        self.forget_unsent_notices();
    }

    /// A kept record with no notice on its way has nothing left to say.
    pub(super) fn forget_unsent_notices(&mut self) {
        let over: Vec<ulid::Ulid> = self
            .merges
            .kept
            .keys()
            .copied()
            .filter(|t| !self.owed.values().any(|o| o.notice && o.ticket == *t))
            .collect();
        for id in over {
            self.notice_leaves(id);
        }
    }

    fn notice_ready(&self, ticket: ulid::Ulid, now: u64) -> bool {
        if self.tree_held(ticket) || self.merge_input_wait(ticket, true).is_some() {
            return false;
        }
        let Some(rec) = self.board.pane_target(ticket) else { return true };
        let unread = rec.kind == SessionKind::Claude
            && matches!(rec.state, SessionState::Unknown { .. })
            && now.saturating_sub(self.merges.born) > UNREAD_SEAT_MS
            && !self.bridge_awaited(rec.id, now);
        self.session_takes_words(rec.id) || unread
    }
}
