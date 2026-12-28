//! The flags worker proposes at most one ticket. Only the board writer can
//! reserve it, journal its cuts, and dispatch the worker that moves Git.
use super::*;
use std::collections::HashSet;
use worktree::{Leg, Recut};

#[derive(Default)]
pub(super) struct Standing {
    active: HashSet<ulid::Ulid>,
    last: Option<ulid::Ulid>,
    refusals: HashMap<ulid::Ulid, HashMap<(String, Recut), String>>,
    pub(super) generation: HashMap<ulid::Ulid, u64>,
}

pub(super) struct Candidate {
    ticket: ulid::Ulid,
    branch: String,
    legs: Vec<Leg>,
    may_move: bool,
    refused: HashSet<(String, Recut)>,
}

pub(super) struct Proposal {
    ticket: ulid::Ulid,
    branch: String,
    legs: Vec<(Leg, Recut)>,
    recovery: bool,
    observation: bool,
    refusal: Option<(String, Recut, String)>,
}

fn reason(e: &anyhow::Error) -> String {
    let text = e
        .downcast_ref::<worktree::GitFailure>()
        .map(|f| f.stderr.clone())
        .unwrap_or_else(|| e.to_string());
    mesimon_core::text::scrub_text(text.lines().next().unwrap_or("worktree update failed"))
}

impl Candidate {
    pub(super) fn inspect(self, samples: &[worktree::RepoSample], prs: bool) -> Option<Proposal> {
        let recovery = self.legs.iter().any(|l| l.recut.is_some());
        if !recovery {
            // Use the board-wide ref read before doing checkout I/O.
            let mut behind = false;
            for leg in &self.legs {
                let sample = samples
                    .iter()
                    .find(|s| s.name == leg.name && (leg.base.is_empty() || s.base == leg.base))?;
                let row = sample.flags.flags.iter().find(|f| f.ticket == self.ticket)?;
                if row.tip != leg.base_oid || row.trouble.is_some() {
                    return None;
                }
                behind |= row.tip != sample.flags.base_tip;
            }
            if !behind {
                return None;
            }
        }
        let mut moving = Vec::new();
        let mut refusal = None;
        let mut observation = false;
        let mut ready = self.may_move;
        for l in &self.legs {
            let cut = if recovery {
                let Some(cut) = &l.recut else { continue };
                if l.settle_cut(&self.branch, cut, false).is_some() {
                    observation = true;
                }
                cut.clone()
            } else {
                l.fresh_cut(prs)?
            };
            if !recovery && self.refused.contains(&(l.name.clone(), cut.clone())) {
                ready = false;
            }
            if cut.from != cut.to {
                moving.push((l.clone(), cut));
            }
        }
        if moving.is_empty() || (!ready && !observation) {
            return None;
        }
        if !observation {
            for (leg, cut) in &moving {
                if let Err(e) = leg.recut_safe(cut) {
                    refusal = Some((leg.name.clone(), cut.clone(), reason(&e)));
                    break;
                }
            }
            if refusal.is_none() {
                match all_ready(&self.legs, &self.branch) {
                    Ok(true) => {}
                    Ok(false) => return None,
                    Err(e) => {
                        let (leg, cut) = moving.first()?;
                        refusal = Some((leg.name.clone(), cut.clone(), reason(&e)));
                    }
                }
            }
        }
        Some(Proposal {
            ticket: self.ticket,
            branch: self.branch,
            legs: moving,
            recovery,
            observation,
            refusal,
        })
    }
}

pub(super) struct Completed {
    ticket: ulid::Ulid,
    legs: Vec<(String, Recut, Option<bool>)>,
    refusal: Option<(String, Recut, String)>,
}

fn all_ready(legs: &[Leg], branch: &str) -> Result<bool> {
    for leg in legs {
        if !leg.recut_ready(branch)? {
            return Ok(false);
        }
    }
    Ok(true)
}

impl Proposal {
    fn run(self, all: Vec<Leg>) -> Completed {
        let mut reply = Completed { ticket: self.ticket, legs: Vec::new(), refusal: None };
        let ready = !self.observation
            && match all_ready(&all, &self.branch) {
                Ok(true) => true,
                Ok(false) => {
                    if let Some((leg, cut)) = self.legs.first() {
                        reply.refusal = Some((
                            leg.name.clone(),
                            cut.clone(),
                            "worktree changed during update".into(),
                        ));
                    }
                    false
                }
                Err(e) => {
                    if let Some((leg, cut)) = self.legs.first() {
                        reply.refusal = Some((leg.name.clone(), cut.clone(), reason(&e)));
                    }
                    false
                }
            };
        for (leg, cut) in self.legs {
            let mut exited = false;
            if ready && reply.refusal.is_none() {
                let run = leg.recut_safe(&cut).and_then(|()| {
                    anyhow::ensure!(
                        leg.recut_ready(&self.branch)?,
                        "worktree changed during update"
                    );
                    let result = leg.advance_cut(&self.branch, &cut);
                    exited = result.is_ok()
                        || result.as_ref().is_err_and(|e| {
                            e.downcast_ref::<worktree::GitFailure>().is_some()
                                && !e.to_string().contains("index.lock")
                        });
                    result
                });
                if let Err(e) = run {
                    reply.refusal = Some((leg.name.clone(), cut.clone(), reason(&e)));
                }
            }
            // Only a recovered intent might still have a Git child from another daemon.
            let settled = leg.settle_cut(&self.branch, &cut, !self.recovery || exited);
            reply.legs.push((leg.name, cut, settled));
        }
        reply
    }
}

impl Daemon {
    pub(super) fn recutting(&self, id: ulid::Ulid) -> bool {
        self.standing.active.contains(&id)
            || self.worktrees.get(&id).is_some_and(Binding::pending_recut)
    }

    // After restart an outstanding intent can still belong to a live Git
    // child. Its two-cut flag reads are safe while delivery and eviction wait.
    pub(super) fn flags_busy(&self, id: &ulid::Ulid) -> bool {
        self.tearing_down.contains(id) || self.standing.active.contains(id)
    }
    pub(super) fn tree_busy(&self, id: &ulid::Ulid) -> bool {
        self.tearing_down.contains(id) || self.recutting(*id)
    }

    pub(super) fn standing_admission(&self, id: ulid::Ulid) -> bool {
        let recovering = self.worktrees.get(&id).is_some_and(Binding::pending_recut);
        !self.worktrees_barred
            && !self.flags_busy(&id)
            && !self.merging(id)
            && self.board.ticket(id).is_some_and(|t| {
                t.workspace_strategy() == WorkspaceStrategy::Worktree
                    && t.archived.is_none()
                    && t.open_hands.is_empty()
                    && !t.has_open_hand()
                    && !t.answer_pending()
            })
            && self.worktrees.get(&id).is_some_and(|b| b.status == BindingStatus::Attached)
            && !matches!(self.train_seat(id), mesimon_core::train::Seat::Busy)
            && !self.ticket_asking(id)
            && (recovering || !self.pending_on(SeatKey::primary(id), None).words)
            && !self.terminal_opening(id)
            && !self.pending_teardown.iter().any(|t| t.ticket == id)
            && (recovering || !self.pending_spawns.iter().any(|s| s.ticket == id))
            && (recovering || !self.pending_resumes.iter().any(|s| s.ticket == id))
            && !self.column_evictions.get(&id).is_some_and(|e| e.probing)
    }

    pub(super) fn standing_candidates(&self) -> Vec<Candidate> {
        if self.worktrees_barred || !self.standing.active.is_empty() {
            return Vec::new();
        }
        let mut candidates: Vec<_> = self
            .worktrees
            .iter()
            .filter_map(|(&id, b)| {
                let may_move = self.standing_admission(id);
                if !may_move && !b.pending_recut() {
                    return None;
                }
                let legs = self.binding_legs(b);
                Some(Candidate {
                    ticket: id,
                    branch: b.branch.clone(),
                    legs,
                    may_move,
                    refused: self
                        .standing
                        .refusals
                        .get(&id)
                        .map(|m| m.keys().cloned().collect())
                        .unwrap_or_default(),
                })
            })
            .collect();
        candidates.sort_by_key(|c| (Some(c.ticket) <= self.standing.last, c.ticket));
        candidates
    }

    fn save_standing(&self) -> anyhow::Result<()> {
        anyhow::ensure!(!self.worktrees_barred, "worktree bindings are read-only");
        worktree::save_bindings(&self.paths, &self.worktrees)
    }

    pub(super) fn begin_recut(&mut self, p: Proposal) {
        let id = p.ticket;
        self.standing.last = Some(id);
        if !self.standing.active.is_empty()
            || (!p.observation && !self.standing_admission(id))
            || self.worktrees_barred
        {
            return;
        }
        let Some(b) = self.worktrees.get(&id) else { return };
        if b.branch != p.branch || b.pending_recut() != p.recovery {
            return;
        }
        let all = self.binding_legs(b);
        if !p.legs.iter().all(|(leg, _)| all.contains(leg)) {
            return;
        }
        if let Some((name, cut, msg)) = p.refusal {
            self.standing.refusals.entry(id).or_default().insert((name, cut), msg);
            self.broadcast();
            return;
        }
        let actor = Principal::Automation { rule: "recut_worktree".into() };
        if authorize(&actor, &Action::Mutate, &Resource::Ticket { id }) != Decision::Allow {
            return;
        }
        if !p.recovery {
            let prior = b.clone();
            let b = self.worktrees.get_mut(&id).expect("binding checked above");
            for (l, c) in &p.legs {
                b.record_cut(&l.name, Some(c.clone()), None);
            }
            if let Err(e) = self.save_standing() {
                self.worktrees.insert(id, prior);
                for (leg, cut) in p.legs {
                    self.standing
                        .refusals
                        .entry(id)
                        .or_default()
                        .insert((leg.name, cut), reason(&e));
                }
                self.broadcast();
                return;
            }
        }
        self.standing.active.insert(id);
        *self.standing.generation.entry(id).or_default() += 1;
        self.wt_gen = self.wt_gen.wrapping_add(1);
        self.off_writer(move || Msg::RecutDone(p.run(all)));
    }

    pub(super) fn end_recut(&mut self, done: Completed) {
        let id = done.ticket;
        self.standing.active.remove(&id);
        if let Some((name, cut, msg)) = done.refusal {
            self.standing.refusals.entry(id).or_default().insert((name, cut), msg);
        }
        let mut saved = true;
        if let Some(b) = self.worktrees.get_mut(&id) {
            let prior = b.clone();
            for (name, cut, result) in done.legs {
                if let Some(adopt) = result {
                    b.record_cut(&name, None, adopt.then_some(cut.to.as_str()));
                }
            }
            if let Err(e) = self.save_standing() {
                self.worktrees.insert(id, prior);
                saved = false;
                self.journal.line(&format!("worktree update: {e}"));
            }
        }
        *self.standing.generation.entry(id).or_default() += 1;
        if !self.recutting(id) {
            self.replay_worktree_waiters(id);
        }
        if saved && !self.recutting(id) {
            self.refresh_worktree_flags();
        } else {
            // Keep the durable intent visible. The next regular pass retries
            // after an index lock or a failed save, at the ordinary cadence.
            self.wt_gen = self.wt_gen.wrapping_add(1);
        }
        self.drain_queue();
        self.broadcast();
    }

    pub(super) fn recut_detail(&self, id: ulid::Ulid) -> Option<String> {
        let flags = self.wt_repos.get(&id)?;
        flags.iter().find_map(|leg| {
            let cut = leg
                .recut
                .clone()
                .unwrap_or_else(|| Recut { from: leg.tip.clone(), to: leg.base_tip.clone() });
            self.standing
                .refusals
                .get(&id)?
                .get(&(leg.name.clone(), cut))
                .map(|why| format!("worktree update: {why}"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_requires_every_leg_untouched_and_skips_a_refused_pair() {
        let dir = tempfile::tempdir().unwrap();
        let id = ulid::Ulid(1);
        let mut legs = Vec::new();
        let mut queries = Vec::new();
        for name in ["api", "web"] {
            let repo = dir.path().join(name);
            crate::testrepo::init(&repo, "base", "old");
            let path = dir.path().join(format!("{name}-review"));
            crate::testrepo::run(
                &repo,
                &["worktree", "add", "-qb", "topic", path.to_str().unwrap()],
            );
            let from = worktree::branch_tip(&repo, "main");

            legs.push(Leg {
                name: name.into(),
                repo: repo.clone(),
                path,
                base: "main".into(),
                base_oid: from.clone(),
                branch_oid: from.clone(),
                recut: None,
            });
            queries.push(worktree::RepoQuery {
                name: name.into(),
                repo,
                base: "main".into(),
                upstream: None,
                forge: false,
                inputs: vec![worktree::FlagInput {
                    landing_tip: None,
                    ticket: id,
                    branch: "topic".into(),
                    base_oid: from,
                    recut: None,
                    seen: None,
                    since: String::new(),
                }],
            });
        }
        let candidate = || Candidate {
            ticket: id,
            branch: "topic".into(),
            legs: legs.clone(),
            may_move: true,
            refused: Default::default(),
        };
        // A person's experiment descends from the cut but is not the ticket's base.
        crate::testrepo::run(&legs[0].repo, &["checkout", "-qb", "experiment"]);
        crate::testrepo::commit(&legs[0].repo, "experiment", "private", "experiment moves");
        assert!(candidate().inspect(&worktree::compute_repo_flags(&queries), false).is_none());
        // If a sibling triggers the full preflight, api still stays on its cut.
        crate::testrepo::commit(&legs[1].repo, "new", "base changes", "main moves");
        let plan = candidate().inspect(&worktree::compute_repo_flags(&queries), false).unwrap();
        assert_eq!(plan.legs.iter().map(|(l, _)| l.name.as_str()).collect::<Vec<_>>(), ["web"]);
        crate::testrepo::run(&legs[0].repo, &["checkout", "-q", "main"]);
        crate::testrepo::commit(&legs[0].repo, "new", "base changes", "main moves");
        let samples = worktree::compute_repo_flags(&queries);
        let plan = candidate().inspect(&samples, false).unwrap();
        assert_eq!(plan.legs.len(), 2);
        let mut cached = candidate();
        cached.refused.insert(("api".into(), plan.legs[0].1.clone()));
        assert!(cached.inspect(&samples, false).is_none());
        crate::testrepo::run(&legs[1].path, &["merge", "--ff-only", "main"]);
        let samples = worktree::compute_repo_flags(&queries);
        assert_eq!(samples[1].flags.flags[0].ahead, 0);
        assert!(candidate().inspect(&samples, false).is_none());
    }

    #[test]
    fn only_an_idle_owned_and_available_seat_can_be_reserved() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let id = d.board.sessions[0].ticket;
        let mut ticket = super::super::queued_person_push_tests::worker_ticket(id, "REVIEW", "a");
        ticket.workspace = Some(WorkspaceStrategy::Worktree);
        d.board.tickets.push(ticket);
        d.board.sessions[0].confidence = Confidence::High;
        d.worktrees.insert(
            id,
            Binding::new(
                dir.path().into(),
                "topic".into(),
                "old".into(),
                "old".into(),
                BindingStatus::Attached,
            ),
        );
        assert!(!d.standing_admission(id), "queued words");
        d.queued.clear();
        assert!(d.standing_admission(id));
        d.board.sessions[0].state = SessionState::Idle { stop_reason: StopReason::Background };
        assert!(!d.standing_admission(id));
        d.board.sessions[0].state = SessionState::RequiresAction { reason: Reason::Question };
        assert!(!d.standing_admission(id));
        d.board.sessions[0].state = SessionState::Sleeping;
        assert!(d.standing_admission(id));
        d.board.ticket_mut(id).unwrap().workspace = Some(WorkspaceStrategy::AdoptExisting);
        assert!(!d.standing_admission(id));
        d.board.ticket_mut(id).unwrap().workspace = Some(WorkspaceStrategy::Worktree);
        d.board.ticket_mut(id).unwrap().open_hands.push(Default::default());
        assert!(!d.standing_admission(id));
        d.board.ticket_mut(id).unwrap().open_hands.clear();
        d.standing.active.insert(id);
        assert!(!d.standing_admission(id));
        assert!(
            matches!(d.hand_merge(id), Response::Err { message } if message == "worktree is busy")
        );
        d.standing.active.clear();
        // A failed atomic rename must leave both the writer and Git at the old cut.
        let cut = Recut { from: "old".into(), to: "new".into() };
        let leg = d.binding_legs(&d.worktrees[&id]).remove(0);
        let tmp = worktree::bindings_file(&d.paths).with_extension("tmp");
        std::fs::create_dir(&tmp).unwrap();
        d.begin_recut(Proposal {
            ticket: id,
            branch: "topic".into(),
            legs: vec![(leg, cut.clone())],
            recovery: false,
            observation: false,
            refusal: None,
        });
        assert!(!d.recutting(id) && !d.worktrees[&id].pending_recut());
        assert!(d.standing.refusals[&id].contains_key(&(String::new(), cut.clone())));
        let repo = &d.paths.repo_root;
        crate::testrepo::init(repo, "base", "old");
        crate::testrepo::run(repo, &["branch", "topic"]);
        let from = worktree::branch_tip(repo, "topic");
        d.worktrees.get_mut(&id).unwrap().base_oid = from.clone();
        crate::testrepo::commit(repo, "new", "base changes", "main advances");
        let to = worktree::branch_tip(repo, "main");
        crate::testrepo::run(repo, &["branch", "-f", "topic", &to]);
        assert!(d.ticket_merged(id), "ancestry alone reads the new tip as landed");
        d.worktrees.get_mut(&id).unwrap().recut = Some(Recut { from, to });
        assert!(!d.ticket_merged(id));
        d.worktrees_barred = true;
        assert!(!d.standing_admission(id) && d.save_standing().is_err());
    }
}
