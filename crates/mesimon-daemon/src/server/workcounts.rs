//! Count observed work on the ticket's branch, independently of crown ownership.
use super::*;
use mesimon_core::board::RoundStart;
use sha2::{Digest, Sha256};

/// This is also the identity used by older tickets' ask_landing_id.
fn touched_identity(legs: &[worktree::RepoFlags], base: bool) -> String {
    let mut tips: Vec<_> = legs
        .iter()
        .filter(|l| l.touched())
        .map(|l| (&l.name, if base { &l.base_tip } else { &l.tip }))
        .collect();
    tips.sort_unstable();
    hash_tips(tips)
}

fn hash_tips<'a>(tips: impl IntoIterator<Item = (&'a String, &'a String)>) -> String {
    let mut hash = Sha256::new();
    for (name, tip) in tips {
        hash.update(name.as_bytes());
        hash.update([0]);
        hash.update(tip.as_bytes());
        hash.update([0]);
    }
    format!("{:x}", hash.finalize())
}

impl Daemon {
    pub(super) fn open_work_round(&mut self, id: ulid::Ulid, session: uuid::Uuid) {
        let Some(ticket) = self.board.ticket(id).filter(|t| !t.is_archived()) else { return };
        let previous = ticket.work_counts.turn.as_ref();
        if previous.is_some_and(|r| r.closed) {
            // A new turn beat the settled-end sample. Its cache still describes
            // the preceding turn; neither turn owns a revision across this gap.
            self.incomplete_work_samples.insert(id);
        }
        let start = self.wt_repos.get(&id).and_then(|legs| {
            let binding = self.worktrees.get(&id)?;
            let a = self.wt_agg.get(&id)?;
            if a.merged
                || a.ahead == 0
                || binding.branch.is_empty()
                || legs.len() != binding.repos.len().max(1)
                || legs.iter().any(|l| l.unchecked || l.trouble.is_some() || l.tip.is_empty())
                || self.turn_asks.get(SeatKey::primary(id)) == Some(&crownwake::TurnAsk::Merge)
                || self.incomplete_work_samples.contains(&id)
            {
                return None;
            }
            Some(RoundStart {
                session,
                tips: touched_identity(legs, false),
                base: touched_identity(legs, true),
                ahead: a.ahead,
                needs_rebase: a.needs_rebase,
                closed: false,
            })
        });
        if previous.is_some() || start.is_some() {
            if let Err(e) = self.save_ticket_change(id, |t| t.work_counts.turn = start) {
                self.journal.line(&e);
            }
        }
        self.round_close_seq.remove(&id);
    }

    pub(super) fn close_work_round(
        &mut self,
        id: ulid::Ulid,
        session: uuid::Uuid,
        completed: bool,
    ) {
        let Some(r) = self
            .board
            .ticket(id)
            .filter(|t| !t.is_archived())
            .and_then(|t| t.work_counts.turn.as_ref())
        else {
            return;
        };
        if r.session != session || r.closed {
            return;
        }
        if let Err(e) = self.save_ticket_change(id, |t| {
            if completed {
                t.work_counts.turn.as_mut().expect("open round").closed = true;
            } else {
                t.work_counts.turn = None;
            }
        }) {
            self.journal.line(&e);
            return;
        }
        if completed {
            // Sequence numbers restart with the daemon. A recovered closed turn can
            // settle on its first fresh sample. No pre-restart read can arrive then.
            self.round_close_seq.insert(id, self.wt_seq.wrapping_add(1));
        }
    }

    pub(super) fn observe_work_counts(
        &mut self,
        id: ulid::Ulid,
        legs: &[worktree::RepoFlags],
        a: &worktree::Aggregate,
        seq: Option<u64>,
    ) -> bool {
        let Some(ticket) = self.board.ticket(id) else { return false };
        let active = !ticket.is_archived();
        let counts = &ticket.work_counts;
        let close = active
            && counts.turn.as_ref().is_some_and(|r| r.closed)
            && seq.is_some_and(|n| n >= self.round_close_seq.get(&id).copied().unwrap_or(0));
        let reopen = active
            && !a.merged
            && legs.iter().any(|l| l.touched() && !l.merged && l.ahead > 0)
            && ticket.ask_landing_id.as_deref().is_some_and(|l| !l.is_empty())
            && counts.consumed_landing != ticket.ask_landing_id;
        if !a.merged && !close && !reopen && ticket.ask_landing_id.is_some() {
            return false;
        }
        // Only a leg's own work can advance the landing identity. Other legs
        // can move to main while this ticket's previously landed work stands.
        let mut landed_legs = counts.landed_legs.clone();
        let mut landing = None;
        if a.merged {
            for leg in legs.iter().filter(|l| l.touched() && l.contributed) {
                landed_legs.insert(leg.name.clone(), leg.tip.clone());
            }
            if !landed_legs.is_empty() {
                landing = Some(hash_tips(&landed_legs));
            }
            if !close
                && ticket.ask_landing_id.is_some()
                && (landing.is_none() || landing == ticket.ask_landing_id)
                && (legs.len() == 1 || landed_legs == counts.landed_legs)
            {
                return false;
            }
        }
        let mut staged = ticket.clone();
        if legs.len() > 1 && a.merged {
            staged.work_counts.landed_legs = landed_legs;
        }
        if close {
            staged.work_counts.finish_round(
                &touched_identity(legs, false),
                &touched_identity(legs, true),
                a.ahead,
                a.needs_rebase,
                a.merged,
            );
        }
        if reopen {
            staged
                .work_counts
                .observe_unmerged(ticket.ask_landing_id.as_deref(), &touched_identity(legs, false));
        }
        let landed = staged.observe_ask_landing(landing);
        if !landed && staged.work_counts == *counts {
            return false;
        }
        let crossed = active && staged.work_counts.reasons().includes_new(counts.reasons());
        match store::save_ticket(&self.paths, &staged) {
            Ok(()) => *self.board.ticket_mut(id).expect("sampled ticket") = staged,
            Err(e) => {
                self.journal.line(&format!("saving work counts: {e:#}"));
                return false;
            }
        }
        if close {
            self.round_close_seq.remove(&id);
        }
        if crossed {
            self.hear_work_count(id, legs);
        }
        true
    }

    pub(super) fn untold_work_notice(&self, id: ulid::Ulid) -> Option<String> {
        self.board
            .ticket(id)
            .filter(|t| t.work_counts.reasons().includes_new(t.work_counts.told))?
            .work_notice()
    }

    pub(super) fn work_notice_told(
        &mut self,
        id: ulid::Ulid,
        seen: mesimon_core::board::WorkReasons,
    ) {
        if self.board.ticket(id).is_some_and(|t| seen.includes_new(t.work_counts.told)) {
            if let Err(e) = self.save_ticket_change(id, |t| t.work_counts.told.acknowledge(seen)) {
                self.journal.line(&e);
            }
        }
    }
}
