//! A merge the last daemon was killed in, finished by this one (`record`).
//! It is a merge in hand like any other until git has been asked, so what
//! would meet it waits; the notice then goes once the agent is at rest.
use super::*;

/// A Claude seat a restart left unread takes the notice after this long.
const UNREAD_SEAT_MS: u64 = 5_000;
/// How long the ticket waits for a notice whose agent's state is not known.
pub(super) const OWED_HOLDS_MS: u64 = 60_000;
/// How soon a step the disk refused is tried again.
const RETRY_MS: u64 = 5_000;

/// A merged notice to send once its agent is at rest.
pub(super) struct Due {
    record: Record,
    /// Not before this.
    after: u64,
    /// What would meet the merge waits until then, or until its agent turns
    /// out to be at work.
    pub(super) holds_until: u64,
}

/// A landed merge whose notice is on its way, its record on the disk.
pub(super) struct Kept {
    pub(super) record: Record,
    since: u64,
    /// The delivery its notice is, once it is owed to a seat.
    receipt: Option<ulid::Ulid>,
    /// The words have left and nothing says yet that the agent has them:
    /// until when a kill waits for that. A mod that never reports holds
    /// it no longer.
    leaving_until: Option<u64>,
}

impl Kept {
    fn new(record: Record, since: u64) -> Self {
        Kept { record, since, receipt: None, leaving_until: None }
    }

    /// Whether what would meet the merge still waits for its notice.
    pub(super) fn holds(&self, now: u64) -> bool {
        match self.record.phase {
            Phase::Landed => now < self.since + INFLIGHT_MS,
            _ => self.leaving_until.is_some_and(|until| now < until),
        }
    }
}

impl Merges {
    /// The agent has this delivery, or never will: no kill waits for it.
    pub(in crate::server) fn notice_arrived(&mut self, receipt: ulid::Ulid) {
        for kept in self.kept.values_mut().filter(|k| k.receipt == Some(receipt)) {
            kept.leaving_until = None;
        }
    }
}

impl Daemon {
    pub(in crate::server) fn restore_merges(&mut self, records: Vec<Record>, barred: Barred) {
        self.merges.barred = barred;
        for record in records {
            let id = record.ticket;
            match record.phase {
                _ if self.board.ticket(id).is_none() => Record::forget(&self.paths, id),
                Phase::Merging => self.merges.unfinished.push_back(record),
                Phase::Landed => self.owe_notice(record),
                // Its words may be in: said, and never said twice.
                Phase::Dispatched => {
                    self.feed.board("automation", "merge_notice_unconfirmed", Some(id));
                    Record::forget(&self.paths, id);
                }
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
        if self.board.ticket(id).is_none() {
            Record::forget(&self.paths, id);
            return self.recover_merge();
        }
        self.merges.due = Some(Work::Recover {
            record: record.clone(),
            paths: self.paths.clone(),
            base: self.worktree_base_cached(),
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
        settled: Settled,
        base: Option<String>,
        reads: Vec<gate_reads::LegRead>,
        samples: Vec<worktree::RepoSample>,
    ) -> bool {
        let id = record.ticket;
        if self.worktree_base_cached().is_none() {
            self.base_branch = base;
        }
        // That git may still make it: asked again, the ticket held meanwhile.
        if settled == Settled::AtWork {
            self.merges.unfinished.push_back(record);
            return false;
        }
        // Git was not asked, which is no answer: the record stands.
        if settled == Settled::Unread {
            let now = now_ms();
            if let std::collections::hash_map::Entry::Vacant(first) = self.merges.unread.entry(id) {
                first.insert(now);
                self.journal.line("git could not say how a merge ended; it is asked again");
            }
            self.merges.later.push((now + RETRY_MS, record));
            return false;
        }
        self.merges.unread.remove(&id);
        // A target changed by hand since is not the one this merge met. One
        // the board has told of already landed before that.
        let made =
            settled == Settled::Made && (record.told || record.into == self.board.merge_into);
        if !record.told {
            let key = self.board.ticket(id).map(|t| t.short_key.clone()).unwrap_or_default();
            self.journal.line(&format!(
                "the last daemon stopped while it merged {key} ∙ {}",
                if made { "git had made the merge" } else { "nothing to finish" }
            ));
        }
        if !made {
            Record::forget(&self.paths, id);
            self.refresh_worktree_flags();
            return false;
        }
        self.absorb_merge_sample(id, samples);
        self.refresh_worktree_flags();
        let moved = self.board.ticket(id).is_none_or(|t| t.column != record.column);
        let unsaved = if moved { None } else { self.move_landed(id, reads) };
        self.persist_and_notify();
        // A card that had moved already was told of before the kill.
        if !record.told && !moved {
            match &record.by {
                By::Train => self.feed.board("automation", "merge_train_merged", Some(id)),
                by => {
                    let by = by.principal();
                    self.feed.board_outcome(by.actor(), "merge_ticket", Some(id), "merged");
                }
            }
        }
        if self.merge_kept(&record, unsaved) {
            if let Some(Kept { record, .. }) = self.merges.kept.remove(&id) {
                self.owe_notice(record);
            }
        }
        true
    }

    /// The card's move after its merge landed, judged on the worker's
    /// reading; why it could not be made yet, by the disk or by a git that
    /// failed under that reading. A refusal is an answer, and is not one.
    pub(super) fn move_landed(
        &mut self,
        id: ulid::Ulid,
        reads: Vec<gate_reads::LegRead>,
    ) -> Option<String> {
        let gated = self
            .board
            .ticket(id)
            .and_then(|t| self.board.column(&t.column)?.settings.on_merged.as_deref())
            .and_then(|dest| self.board.column(dest))
            .is_some_and(|c| c.settings.requires_merge);
        if gated && self.reads_unsure(id, &reads) {
            return Some("git could not say whether the branch has gone on".into());
        }
        self.merges.landed = Some((id, reads));
        let unsaved = self.move_on_merged(id);
        self.merges.landed = None;
        unsaved
    }

    fn owe_notice(&mut self, record: Record) {
        if record.notice.is_some() {
            let (after, holds_until) = (0, now_ms() + OWED_HOLDS_MS);
            self.merges.owed.insert(record.ticket, Due { record, after, holds_until });
        } else {
            Record::forget(&self.paths, record.ticket);
        }
    }

    /// The landing is on the disk, card and record both, and only the notice
    /// is owed from here, or nothing is. Where the disk took one of them not
    /// (`unsaved`: the card), the whole step is tried again later and no
    /// notice goes before it.
    pub(super) fn merge_kept(&mut self, record: &Record, unsaved: Option<String>) -> bool {
        let id = record.ticket;
        let landed = Record { phase: Phase::Landed, told: true, ..record.clone() };
        let why = match unsaved {
            Some(why) => {
                // Said once: the tries after this one are the same refusal.
                if !record.told {
                    let from = self.board.column(&record.column);
                    let dest = from.and_then(|c| c.settings.on_merged.clone());
                    let outcome = format!("refused: {why}");
                    self.feed.movement_decision(id, &record.column, dest.as_deref(), &outcome);
                }
                why
            }
            None if record.notice.is_none() => {
                Record::forget(&self.paths, id);
                return true;
            }
            None => match landed.save(&self.paths) {
                Ok(()) => {
                    self.merges.kept.insert(id, Kept::new(landed, now_ms()));
                    return true;
                }
                Err(e) => format!("could not save the merge's record: {e}"),
            },
        };
        let again = Record { told: true, ..record.clone() };
        if !record.told {
            self.journal.line(&format!("a landed merge waits for the disk: {why}"));
            self.feed.board_outcome("daemon", "merge_landing_waits", Some(id), &why);
            // So the next daemon says nothing twice, where the disk takes it.
            let _ = again.save(&self.paths);
        }
        self.merges.later.push((now_ms() + RETRY_MS, again));
        false
    }

    /// The notice may leave for the agent now, and the record says so first:
    /// a daemon killed after that sends no second. `false` where the disk
    /// would not take it: nothing may be typed, and it is owed again.
    pub(in crate::server) fn notice_leaves(&mut self, ticket: ulid::Ulid) -> bool {
        let Some(kept) = self.merges.kept.get_mut(&ticket) else { return true };
        if kept.record.phase == Phase::Dispatched {
            return true;
        }
        kept.record.phase = Phase::Dispatched;
        let Err(e) = kept.record.save(&self.paths) else {
            // Gone from here is not heard there: `notice_told` says that.
            kept.leaving_until = Some(now_ms() + INFLIGHT_MS);
            return true;
        };
        kept.record.phase = Phase::Landed;
        let why = format!("could not save the merge's record: {e}");
        if let Some(Kept { record, .. }) = self.merges.kept.remove(&ticket) {
            let after = now_ms() + RETRY_MS;
            // Held however long the disk is, as for a card it refused: a
            // kill let through here would take the pane the words are for.
            self.merges.owed.insert(ticket, Due { record, after, holds_until: u64::MAX });
        }
        if self.merges.unwritten.insert(ticket) {
            self.journal.line(&format!("a merged notice waits for the disk: {why}"));
            self.feed.board_outcome("daemon", "merge_notice_waits", Some(ticket), &why);
        }
        false
    }

    /// `notice_leaves` for the words `session` is owed, where they are it.
    /// On `false` they are taken back, and none may go.
    pub(in crate::server) fn owed_notice_leaves(&mut self, session: uuid::Uuid) -> bool {
        let Some(o) = self.owed.get(&session).filter(|o| o.notice) else { return true };
        let (ticket, receipt, frame) = (o.ticket, o.receipt_id, o.frame.clone());
        if self.notice_leaves(ticket) {
            return true;
        }
        if let Some(frame) = frame {
            self.cancel_board_prompt(session, &frame);
            self.mod_unqueue(session, &frame);
        }
        self.codex_input_due.remove(&session);
        self.drop_owed(session);
        self.notice_told(receipt, false);
        false
    }

    /// Whether these words are a notice the next daemon sends by its record.
    pub(in crate::server) fn notice_kept(&self, o: &Owed) -> bool {
        o.notice && self.merges.kept.get(&o.ticket).is_some_and(|k| k.record.phase == Phase::Landed)
    }

    /// The landed merge's notice is this delivery.
    pub(in crate::server) fn notice_owed_as(&mut self, ticket: ulid::Ulid, receipt: ulid::Ulid) {
        if let Some(kept) = self.merges.kept.get_mut(&ticket) {
            kept.receipt = Some(receipt);
        }
    }

    /// Records whose notice is settled are over, one a restart left goes to
    /// its agent once it is at rest, and what the disk refused is tried again.
    pub(in crate::server) fn tick_merge_notices(&mut self, now: u64) {
        self.forget_settled_notices();
        let (again, later) =
            std::mem::take(&mut self.merges.later).into_iter().partition(|(at, _)| *at <= now);
        self.merges.later = later;
        self.merges.unfinished.extend(again.into_iter().map(|(_, record)| record));
        self.recover_merge();
        if self.merges.owed.is_empty() {
            return;
        }
        // The disk is asked again whatever the agent does.
        for (id, due) in &mut self.merges.owed {
            if due.after > now || !self.merges.unwritten.contains(id) {
                continue;
            }
            if due.record.save(&self.paths).is_ok() {
                self.merges.unwritten.remove(id);
                due.holds_until = now_ms() + OWED_HOLDS_MS;
            } else {
                due.after = now + RETRY_MS;
            }
        }
        // An agent found at a turn, or at a question of its own, has the
        // notice after it, and a person's hand on it does not wait for that.
        let busy: Vec<ulid::Ulid> = self
            .merges
            .owed
            .keys()
            .copied()
            .filter(|t| !self.merges.unwritten.contains(t))
            .filter(|t| {
                self.board.pane_target(*t).is_some_and(|s| {
                    !matches!(s.state, SessionState::Idle { .. } | SessionState::Unknown { .. })
                })
            })
            .collect();
        for id in busy {
            if let Some(due) = self.merges.owed.get_mut(&id) {
                due.holds_until = 0;
            }
        }
        let ready: Vec<ulid::Ulid> = self
            .merges
            .owed
            .iter()
            .filter(|(t, due)| due.after <= now && self.notice_ready(**t, now))
            .map(|(t, _)| *t)
            .collect();
        for id in ready {
            let Some(Due { record, .. }) = self.merges.owed.remove(&id) else { continue };
            let session = record.notice;
            let (by, train) = (record.by.principal(), record.by == By::Train);
            self.merges.kept.insert(id, Kept::new(record, now));
            if self.board.pane_target(id).map(|s| s.id) == session {
                self.send_merged_notice(id, &by, train);
            } else {
                let word =
                    if train { "merge_train_refused:no_pane" } else { "merge_notice_failed" };
                self.feed.board("automation", word, Some(id));
            }
        }
        self.forget_settled_notices();
    }

    /// A kept record with no notice on its way has nothing left to say.
    pub(super) fn forget_settled_notices(&mut self) {
        let over: Vec<ulid::Ulid> = self
            .merges
            .kept
            .keys()
            .copied()
            .filter(|t| !self.owed.values().any(|o| o.notice && o.ticket == *t))
            .collect();
        for id in over {
            let receipt = self.merges.kept.remove(&id).and_then(|k| k.receipt);
            self.merges.unwritten.remove(&id);
            Record::forget(&self.paths, id);
            // Its pane went, or its words were dropped, with nothing to say
            // the agent had them. A worker still at them says so itself.
            let Some(receipt) = receipt.filter(|r| !self.merges.typing.contains_key(r)) else {
                continue;
            };
            for apply in self.steer_effects.remove(&receipt).unwrap_or_default() {
                apply(self, false);
            }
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
