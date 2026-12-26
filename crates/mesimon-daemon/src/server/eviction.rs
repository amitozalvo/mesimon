//! Column arrival reclamation. The writer owns admission; a worker owns disk I/O.
//!
//! Nothing here forks on the writer (T-857). The tick runs the in-memory
//! checks and reads the merge verdict off the card's own flags, the ones the
//! worktree sampler last landed (`wt_repos`); the two tmux reads the verdict
//! needs — the live panes and their directories — ride the pane sampler and
//! are judged in [`Daemon::absorb_evictions`] as the sample lands. The git
//! reads (an unchanged tip, a clean tree) stay the eviction worker's, off
//! the writer: each leg carries the tip its merge verdict was read at, and
//! the worker refuses a tip that has moved since.
use super::*;

/// The card's word for a refused eviction, over the reason.
fn kept(why: &str) -> String {
    match why {
        "still in use" => "worktree kept ∙ still in use".into(),
        _ => format!("worktree kept: {why}"),
    }
}

/// How long an asked sample may stay out before the arrival is judged afresh.
const PROBE_GRACE: Duration = Duration::from_secs(10);
/// How soon a refused arrival is judged again.
const RETRY: Duration = Duration::from_secs(2);

impl Daemon {
    /// A ticket whose tree `column` frees: on the board, a worktree ticket,
    /// bound, and the column asks. The arrival's and the seed's one rule.
    fn frees_here(&self, t: &Ticket, column: &str) -> bool {
        !t.is_archived()
            && t.workspace_strategy() == WorkspaceStrategy::Worktree
            && self.board.column(column).is_some_and(|c| c.settings.free_worktree)
            && self.worktrees.contains_key(&t.id)
    }

    /// The arrival still wants its worktree freed: the ticket is still in
    /// the column it arrived in, and that column frees it.
    fn eviction_eligible(&self, id: ulid::Ulid) -> bool {
        let Some(column) = self.column_evictions.get(&id).map(|e| e.column.as_str()) else {
            return false;
        };
        self.board.ticket(id).is_some_and(|t| t.column == column && self.frees_here(t, column))
    }

    /// The session names whose pane would hold the worktree: the ticket's
    /// own, and any record whose cwd is under it.
    fn eviction_holders(&self, id: ulid::Ulid, b: &worktree::Binding) -> Vec<&SessionRecord> {
        self.board
            .sessions
            .iter()
            .filter(|s| s.ticket == id || std::path::Path::new(&s.cwd).starts_with(&b.path))
            .collect()
    }

    /// The in-memory admission, forking nothing: the binding and its legs,
    /// each leg's `branch_oid` stamped with the tip its merge verdict was
    /// read at, or the refusal in words.
    fn eviction_admission(
        &self,
        id: ulid::Ulid,
    ) -> Result<(worktree::Binding, Vec<worktree::Leg>), String> {
        let by = Principal::Automation { rule: "free_worktree".into() };
        let b = self.worktrees.get(&id).cloned().ok_or_else(|| "worktree is gone".to_string())?;
        if let Decision::Deny { reason } = authorize(&by, &Action::Mutate, &Resource::Ticket { id })
        {
            return Err(format!("denied: {reason}"));
        }
        if self.worktrees_barred {
            return Err(self.barred_message("worktrees"));
        }
        if self.tree_held(id)
            || self.terminal_opening(id)
            || b.status != BindingStatus::Attached
            || self.pending_teardown.iter().any(|t| t.ticket == id)
        {
            return Err(WORKTREE_BUSY.into());
        }
        if self
            .eviction_holders(id, &b)
            .iter()
            .any(|s| s.holds_process() || self.reaping.contains_key(&s.sid16()))
            || self.pending_spawns.iter().any(|s| s.ticket == id)
            || self.pending_resumes.iter().any(|s| s.ticket == id)
        {
            return Err("still in use".into());
        }
        // The merge verdict is the card's: the flags the sampler last landed
        // for every leg. `ticket_merged` would fork git here; the gates may,
        // on a keypress, a tick stage may not (T-857). A merge made since
        // the last sample is a bucket's wait, never a wrong answer, and the
        // worker refuses a tip moved since the verdict. The legs fold as the
        // card's do (`aggregate`, T-1147): a leg the branch never left is
        // silent, else a workspace whose ticket touched one repository of
        // thirteen was never merged.
        if self.open_pr(id).is_some() {
            return Err("branch is not merged".into());
        }
        let mut legs = self.binding_legs(&b);
        let flags = self.wt_repos.get(&id).ok_or_else(|| "merge state not read yet".to_string())?;
        let mut judged = Vec::with_capacity(legs.len());
        for leg in &mut legs {
            let f = flags
                .iter()
                .find(|f| f.name == leg.name)
                .filter(|f| !f.unchecked && !f.tip.is_empty())
                .ok_or_else(|| "merge state not read yet".to_string())?;
            leg.branch_oid = f.tip.clone();
            judged.push(f.clone());
        }
        // A branch that never left its cut has nothing unmerged (T-2065),
        // as the DONE gate reads it (`leg_lands`): a ticket with no commits
        // of its own, moved here by `on_ticked` or by hand, frees its tree
        // too. The worker still refuses a moved tip and a dirty tree.
        let untouched = judged.iter().all(|f| !f.touched());
        if !untouched && !worktree::aggregate(&judged).merged {
            return Err("branch is not merged".into());
        }
        Ok((b, legs))
    }

    /// Record the verdict on the arrival's card: true when the card changed.
    fn eviction_verdict(&mut self, id: ulid::Ulid, refusal: Option<String>, now: Instant) -> bool {
        let Some(e) = self.column_evictions.get_mut(&id) else { return false };
        e.due = now + RETRY;
        e.probing = false;
        let refusal = refusal.map(|why| kept(&why));
        let changed = e.refusal != refusal;
        e.refusal = refusal;
        changed
    }

    /// Drop an arrival that no longer wants freeing: true when a refusal it
    /// showed goes with it.
    fn eviction_dropped(&mut self, id: ulid::Ulid) -> bool {
        self.column_evictions.remove(&id).is_some_and(|e| e.refusal.is_some())
    }

    /// An arrival for every ticket already standing in a column that frees
    /// worktrees, with its tree still attached (T-1147). Arrivals are
    /// runtime state: without this, a daemon restart or the setting switched
    /// on left every tree there standing until its ticket moved again. A
    /// freed tree is `Evicted`, so success is still consumed.
    pub(super) fn seed_column_evictions(&mut self) {
        let now = Instant::now();
        let due: Vec<(ulid::Ulid, String)> = self
            .board
            .tickets
            .iter()
            .filter(|t| {
                !self.column_evictions.contains_key(&t.id)
                    && self.frees_here(t, &t.column)
                    && self
                        .worktrees
                        .get(&t.id)
                        .is_some_and(|b| b.status == BindingStatus::Attached)
            })
            .map(|t| (t.id, t.column.clone()))
            .collect();
        for (id, column) in due {
            self.column_evictions
                .insert(id, ColumnEviction { column, due: now, refusal: None, probing: false });
        }
    }

    /// The tick's half: in-memory admission, then the pane sample the
    /// verdict needs, asked of the sampler.
    pub(super) fn process_column_evictions(&mut self) {
        let now = Instant::now();
        let candidates: Vec<_> = self
            .column_evictions
            .iter()
            .filter(|(id, e)| e.due <= now && !self.tree_busy(id))
            .map(|(id, _)| *id)
            .collect();
        for id in candidates {
            if !self.eviction_eligible(id) {
                if self.eviction_dropped(id) {
                    self.broadcast();
                }
                continue;
            }
            if self.worktrees.get(&id).is_some_and(|b| b.status == BindingStatus::Evicted) {
                // A cleanup failure remains visible until the next arrival.
                continue;
            }
            match self.eviction_admission(id) {
                Err(why) => {
                    if self.eviction_verdict(id, Some(why), now) {
                        self.broadcast();
                    }
                }
                Ok(_) => {
                    // Sleeping is a record state, not proof that its live
                    // pane is gone: the sample says.
                    self.pane_due.facts = true;
                    self.pane_due.directories = true;
                    let e = self.column_evictions.get_mut(&id).expect("arrival exists");
                    e.probing = true;
                    e.due = now + PROBE_GRACE;
                }
            }
        }
    }

    /// The sample's half (T-857): the arrivals whose sample this is, judged
    /// against the panes and directories it read, and admitted to the
    /// worker. True when a card changed.
    pub(super) fn absorb_evictions(
        &mut self,
        facts: Option<&[mesimon_backend_tmux::PaneFacts]>,
        directories: Option<&Result<Vec<std::path::PathBuf>, ()>>,
    ) -> bool {
        let now = Instant::now();
        let probing: Vec<_> =
            self.column_evictions.iter().filter(|(_, e)| e.probing).map(|(id, _)| *id).collect();
        let mut changed = false;
        for id in probing {
            if self.tree_busy(&id) {
                continue;
            }
            if !self.eviction_eligible(id) {
                changed |= self.eviction_dropped(id);
                continue;
            }
            // Admission again, as the board stands: a record that moved on
            // while the read was out drops its answer.
            let verdict = self.eviction_admission(id).and_then(|(b, legs)| {
                let Some(facts) = facts else {
                    return Err("cannot verify panes are gone".to_string());
                };
                let holders: Vec<String> =
                    self.eviction_holders(id, &b).iter().map(|s| s.sid16()).collect();
                if facts.iter().any(|p| {
                    !p.pane_dead
                        && (p.session_name == terminal_name(Some(id))
                            || holders.contains(&p.session_name))
                }) {
                    return Err("a live pane holds the worktree".to_string());
                }
                match directories {
                    Some(Ok(paths)) if !paths.iter().any(|p| p.starts_with(&b.path)) => {}
                    Some(Ok(_)) => return Err("a live pane holds the worktree".to_string()),
                    _ => return Err("cannot verify pane directories".to_string()),
                }
                Ok((b, legs))
            });
            match verdict {
                Err(why) => changed |= self.eviction_verdict(id, Some(why), now),
                Ok((b, legs)) => {
                    changed |= self.eviction_verdict(id, None, now);
                    // All spawn roads, wakes and terminal opens now refuse or
                    // park until completion. No worker mutates board state,
                    // nor kills a live pane.
                    self.tearing_down.insert(id);
                    let root = self.paths.worktrees_root();
                    let repo = self.paths.repo_root.clone();
                    self.off_writer(move || {
                        let outcome = worktree::evict(&repo, &root, id, &b, &legs);
                        Msg::ColumnEvicted { ticket: id, outcome }
                    });
                }
            }
        }
        changed
    }

    pub(super) fn on_column_evicted(&mut self, ticket: ulid::Ulid, outcome: worktree::Eviction) {
        self.tearing_down.remove(&ticket);
        if outcome.evicted {
            if let Some(b) = self.worktrees.get_mut(&ticket) {
                b.status = BindingStatus::Evicted;
                b.locked = false;
            }
            self.feed.board("automation", "worktree_freed", Some(ticket));
            self.persist_worktrees();
        }
        if let Some(message) = outcome.trouble {
            self.feed.board_outcome(
                "automation",
                if outcome.evicted { "worktree_cleanup_failed" } else { "worktree_free_refused" },
                Some(ticket),
                &message,
            );
            if let Some(e) = self.column_evictions.get_mut(&ticket) {
                e.refusal = Some(if outcome.evicted { message } else { kept(&message) });
                e.due = Instant::now() + Duration::from_secs(10);
            }
        } else {
            self.column_evictions.remove(&ticket);
        }
        // A wake accepted during removal gets the existing branch rebuilt before
        // adapter preparation or pane spawn. On refusal, replay against the tree
        // still standing instead of provisioning over it.
        if outcome.evicted {
            self.after_tree_gone(ticket);
        } else {
            self.replay_worktree_waiters(ticket);
        }
        self.queue_worktree_flags();
        self.broadcast();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bed(dir: &std::path::Path) -> (Daemon, ulid::Ulid, std::sync::mpsc::Receiver<Msg>) {
        let (mut d, _, rx) = super::super::queued_person_push_tests::daemon(dir);
        crate::testrepo::init(&d.paths.repo_root, "file", "base");
        let id = match d.create_ticket(
            &Principal::Local,
            "TODO".into(),
            "eviction".into(),
            Some(WorkspaceStrategy::Worktree),
            None,
        ) {
            Response::Created { id } => id,
            other => panic!("{other:?}"),
        };
        let b = worktree::provision(
            &d.paths.repo_root,
            &d.paths.worktrees_root(),
            id,
            "T-1",
            "eviction",
            false,
            None,
        )
        .unwrap();
        d.board.sessions[0].ticket = id;
        d.board.sessions[0].cwd = b.path.display().to_string();
        d.board.sessions[0].set_state(SessionState::Sleeping);
        d.worktrees.insert(id, b);
        d.place_ticket(id, "DONE", Position::Top, &Principal::Local, None, "test").unwrap();
        (d, id, rx)
    }

    /// The card's flags for the bed's one root leg: merged or not, at `tip`.
    fn flags(d: &mut Daemon, id: ulid::Ulid, merged: bool, tip: &str) {
        d.wt_repos.insert(
            id,
            vec![worktree::RepoFlags {
                name: String::new(),
                merged,
                tip: tip.into(),
                ..Default::default()
            }],
        );
    }

    fn refusal(d: &Daemon, id: ulid::Ulid) -> String {
        d.column_evictions[&id].refusal.clone().unwrap_or_default()
    }

    /// T-857: the tick forks nothing. The merge verdict is the card's flags,
    /// the pane reads ride the sampler, and the worker gets the tip the
    /// verdict was read at.
    #[test]
    fn admission_reads_the_cards_flags_and_judges_the_panes_off_the_sample() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, id, rx) = bed(dir.path());
        let sid = d.board.sessions[0].sid16();
        let path = d.worktrees[&id].path.clone();
        let judge = |d: &mut Daemon| {
            d.column_evictions.get_mut(&id).unwrap().due = Instant::now();
            d.process_column_evictions();
        };
        judge(&mut d);
        assert_eq!(refusal(&d, id), "worktree kept: merge state not read yet");
        assert!(!d.pane_due.directories && !d.column_evictions[&id].probing);
        flags(&mut d, id, false, "abc");
        judge(&mut d);
        assert_eq!(refusal(&d, id), "worktree kept: branch is not merged");
        flags(&mut d, id, true, "abc");
        judge(&mut d);
        assert!(d.column_evictions[&id].probing, "admitted: the sample decides");
        assert!(d.pane_due.directories && d.pane_due.facts);
        assert!(!d.tearing_down.contains(&id), "nothing admitted before the sample");
        // The sample: a live pane of the holder, then one in the directory,
        // then reads that did not answer. Each keeps the tree.
        let live = |name: &str| mesimon_backend_tmux::PaneFacts {
            session_name: name.into(),
            ..Default::default()
        };
        let empty: Result<Vec<std::path::PathBuf>, ()> = Ok(Vec::new());
        for (facts, dirs, why) in [
            (Some(vec![live(&sid)]), Some(empty.clone()), "a live pane holds the worktree"),
            (Some(vec![]), Some(Ok(vec![path.join("sub")])), "a live pane holds the worktree"),
            (Some(vec![]), Some(Err(())), "cannot verify pane directories"),
            (None, Some(empty.clone()), "cannot verify panes are gone"),
        ] {
            d.column_evictions.get_mut(&id).unwrap().probing = true;
            let before = refusal(&d, id);
            let changed = d.absorb_evictions(facts.as_deref(), dirs.as_ref());
            assert_eq!(refusal(&d, id), format!("worktree kept: {why}"));
            assert_eq!(changed, before != refusal(&d, id), "a card changes once per new word");
            assert!(!d.column_evictions[&id].probing && !d.tearing_down.contains(&id));
        }
        // A clean sample admits the worker, with the verdict's tip on the leg:
        // the real branch is elsewhere, so the worker refuses the moved tip.
        d.column_evictions.get_mut(&id).unwrap().probing = true;
        d.absorb_evictions(Some(&[]), Some(&empty));
        assert!(d.tearing_down.contains(&id));
        let outcome = loop {
            match rx.recv_timeout(Duration::from_secs(20)).expect("the worker reports") {
                Msg::ColumnEvicted { ticket, outcome } if ticket == id => break outcome,
                _ => {}
            }
        };
        assert!(!outcome.evicted);
        assert!(outcome.trouble.as_deref().unwrap_or_default().contains("branch changed"));
        assert!(path.join("file").exists());
    }

    /// T-2065: a branch still at its cut has nothing unmerged, so its tree
    /// is freed as a merged one is. The worker's own checks stand: a dirty
    /// tree is kept, and a branch past its cut is refused as before.
    #[test]
    fn an_untouched_tree_is_freed_clean_and_kept_dirty() {
        for dirty in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, id, rx) = bed(dir.path());
            let b = d.worktrees[&id].clone();
            let at = |tip: &str| {
                vec![worktree::RepoFlags {
                    name: String::new(),
                    base_oid: b.base_oid.clone(),
                    tip: tip.into(),
                    ..Default::default()
                }]
            };
            let judge = |d: &mut Daemon| {
                d.column_evictions.get_mut(&id).unwrap().due = Instant::now();
                d.process_column_evictions();
            };
            d.wt_repos.insert(id, at("moved"));
            judge(&mut d);
            assert_eq!(refusal(&d, id), "worktree kept: branch is not merged");
            d.wt_repos.insert(id, at(&b.base_oid));
            if dirty {
                std::fs::write(b.path.join("stray"), "kept").unwrap();
            }
            judge(&mut d);
            assert!(d.column_evictions[&id].probing, "admitted, unmerged and untouched");
            let empty: Result<Vec<std::path::PathBuf>, ()> = Ok(Vec::new());
            d.absorb_evictions(Some(&[]), Some(&empty));
            let outcome = loop {
                match rx.recv_timeout(Duration::from_secs(20)).expect("the worker reports") {
                    Msg::ColumnEvicted { ticket, outcome } if ticket == id => break outcome,
                    _ => {}
                }
            };
            assert_eq!(outcome.evicted, !dirty, "{:?}", outcome.trouble);
            assert_eq!(b.path.exists(), dirty);
            if dirty {
                let why = outcome.trouble.unwrap_or_default();
                assert!(why.contains("uncommitted changes or untracked files"), "{why}");
            }
        }
    }

    /// T-1147: a workspace's legs fold as the card's do. A leg the branch
    /// never left is silent, so a ticket that touched one repository of
    /// several is admitted once that one is merged, and refused while it is
    /// not.
    #[test]
    fn an_untouched_workspace_leg_is_silent_as_on_the_card() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, id, _rx) = bed(dir.path());
        let leg = |name: &str, base_oid: &str| worktree::RepoBinding {
            recut: None,
            name: name.into(),
            base: "main".into(),
            default_base: String::new(),
            base_oid: base_oid.into(),
            branch_oid: base_oid.into(),
        };
        d.worktrees.get_mut(&id).unwrap().repos = vec![leg("", "b0"), leg("web", "b1")];
        let flags = |root_merged: bool, web_tip: &str, web_merged: bool| {
            vec![
                worktree::RepoFlags {
                    name: String::new(),
                    base_oid: "b0".into(),
                    tip: "t0".into(),
                    merged: root_merged,
                    ..Default::default()
                },
                worktree::RepoFlags {
                    name: "web".into(),
                    base_oid: "b1".into(),
                    tip: web_tip.into(),
                    merged: web_merged,
                    ..Default::default()
                },
            ]
        };
        let judge = |d: &mut Daemon| {
            let e = d.column_evictions.get_mut(&id).unwrap();
            e.due = Instant::now();
            e.probing = false;
            d.process_column_evictions();
        };
        // Root touched and unmerged, web untouched: kept.
        d.wt_repos.insert(id, flags(false, "b1", false));
        judge(&mut d);
        assert_eq!(refusal(&d, id), "worktree kept: branch is not merged");
        // Web touched too and unmerged: kept, though root is merged.
        d.wt_repos.insert(id, flags(true, "t1", false));
        judge(&mut d);
        assert_eq!(refusal(&d, id), "worktree kept: branch is not merged");
        // Root merged, web untouched: admitted, each leg at its verdict's tip.
        d.wt_repos.insert(id, flags(true, "b1", false));
        judge(&mut d);
        assert!(d.column_evictions[&id].probing, "admitted: the sample decides");
        let (_, legs) = d.eviction_admission(id).unwrap();
        let tips: Vec<_> = legs.iter().map(|l| l.branch_oid.as_str()).collect();
        assert_eq!(tips, ["t0", "b1"]);
    }

    /// T-1147: arrivals are runtime state, so a restart and the setting
    /// switched on queue the trees the column already holds; a freed tree
    /// and a column that does not free are left alone.
    #[test]
    fn a_restart_and_the_setting_switched_on_queue_the_trees_already_standing() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, id, _rx) = bed(dir.path());
        assert!(d.column_evictions.contains_key(&id), "the arrival queued it");
        // A restart: the arrival is gone, the ticket still stands in DONE.
        d.column_evictions.clear();
        d.seed_column_evictions();
        let e = &d.column_evictions[&id];
        assert_eq!(e.column, "DONE");
        assert!(e.refusal.is_none() && !e.probing);
        // A freed tree is not queued again.
        d.column_evictions.clear();
        d.worktrees.get_mut(&id).unwrap().status = BindingStatus::Evicted;
        d.seed_column_evictions();
        assert!(d.column_evictions.is_empty());
        d.worktrees.get_mut(&id).unwrap().status = BindingStatus::Attached;
        // The setting off queues nothing; switched on, it queues the tree.
        let mut settings = d.board.column("DONE").unwrap().settings.clone();
        settings.free_worktree = false;
        assert!(matches!(d.set_column_settings("DONE", settings.clone()), Response::Ok));
        d.seed_column_evictions();
        assert!(d.column_evictions.is_empty(), "a column that does not free");
        settings.free_worktree = true;
        assert!(matches!(d.set_column_settings("DONE", settings), Response::Ok));
        assert!(d.column_evictions.contains_key(&id), "switched on, it queues");
    }

    /// A sample out past its grace does not hold the arrival: the tick
    /// judges it afresh and asks again.
    #[test]
    fn an_unanswered_sample_is_asked_again_after_its_grace() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, id, _rx) = bed(dir.path());
        flags(&mut d, id, true, "abc");
        d.column_evictions.get_mut(&id).unwrap().due = Instant::now();
        d.process_column_evictions();
        assert!(d.column_evictions[&id].probing);
        d.pane_due.directories = false;
        d.process_column_evictions();
        assert!(!d.pane_due.directories, "within the grace the ask stands");
        d.column_evictions.get_mut(&id).unwrap().due = Instant::now();
        d.process_column_evictions();
        assert!(d.pane_due.directories, "past it the arrival is asked again");
    }

    #[test]
    fn column_eviction_waits_for_barred_bindings_process_ownership_and_the_reaper() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, id, _rx) = bed(dir.path());
        for guard in ["barred", "process", "reaper", "pending spawn", "pending resume"] {
            d.worktrees_barred = guard == "barred";
            d.board.sessions[0].codex_stopping = guard == "process";
            let sid = d.board.sessions[0].sid16();
            let session = d.board.sessions[0].id;
            d.reaping.clear();
            d.pending_spawns.clear();
            d.pending_resumes.clear();
            if guard == "reaper" {
                d.reaping.insert(sid, Instant::now() + Duration::from_secs(5));
            }
            if guard == "pending spawn" {
                d.pending_spawns.push(PendingSpawn {
                    ticket: id,
                    helper: None,
                    kind: SessionKind::Bash,
                    submit_prompt: false,
                    prompt: None,
                    source: SpawnSource::Ordinary,
                    plan: false,
                });
            }
            if guard == "pending resume" {
                d.pending_resumes.push(PendingResume {
                    cause: ResumeCause::ParkedWake,
                    by: None,
                    ticket: id,
                    session,
                    confirm: false,
                    prompt: None,
                    prompt_receipt: None,
                    brief: false,
                    plan: false,
                    ack: Ack::PROMPT,
                    ask: None,
                    assistant: None,
                    phone: None,
                });
            }
            let e = d.column_evictions.get_mut(&id).unwrap();
            e.due = Instant::now();
            e.refusal = None;
            let version = d.board_version;
            d.process_column_evictions();
            assert!(d.board_version > version, "the card must receive the refusal");
            let version = d.board_version;
            d.column_evictions.get_mut(&id).unwrap().due = Instant::now();
            d.process_column_evictions();
            assert_eq!(d.board_version, version, "an unchanged refusal is not a new frame");
            assert!(!d.tearing_down.contains(&id), "{guard}");
            if guard == "barred" {
                assert_eq!(refusal(&d, id), kept(&d.barred_message("worktrees")));
            } else {
                assert_eq!(refusal(&d, id), "worktree kept ∙ still in use", "{guard}");
            }
            assert!(d.worktrees[&id].path.join("file").exists(), "{guard}");
        }
        // Turning the setting off clears an already visible refusal as well as
        // cancelling the pending removal, even without another session event.
        d.board.columns.iter_mut().find(|c| c.name == "DONE").unwrap().settings.free_worktree =
            false;
        d.column_evictions.get_mut(&id).unwrap().due = Instant::now();
        let version = d.board_version;
        d.process_column_evictions();
        assert!(!d.column_evictions.contains_key(&id));
        assert!(d.board_version > version);
        assert!(d.worktrees[&id].path.join("file").exists());
    }

    #[test]
    fn teardown_seals_fresh_spawn_resume_and_terminal_even_while_the_directory_exists() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, id, _rx) = bed(dir.path());
        let sid = d.board.sessions[0].id;
        assert!(d.worktrees[&id].path.is_dir());
        d.tearing_down.insert(id);
        assert!(matches!(
            d.spawn_session(id, SessionKind::Bash, false, None, SpawnSource::Ordinary, false),
            Response::Provisioning
        ));
        assert_eq!(d.pending_spawns.len(), 1);
        d.pending_spawns.clear();
        for kind in [SessionKind::Claude, SessionKind::Codex] {
            d.board.sessions[0].kind = kind;
            d.pending_resumes.clear();
            assert!(
                matches!(d.resume_session_in(sid, true, false), Response::Provisioning),
                "{kind:?}"
            );
            assert_eq!(d.pending_resumes.len(), 1);
        }
        let (socket, _peer) = UnixStream::pair().unwrap();
        let by = Arc::new(Mutex::new(socket));
        assert!(matches!(d.open_terminal(Some(id), &by), Response::Err { .. }));
        // Completion must replay even a failed eviction, rather than leave the
        // accepted wake stranded. The replay below fails the archive gate; no
        // external process is needed to prove the waiter was consumed.
        d.board.ticket_mut(id).unwrap().archived = Some(mesimon_core::board::Archived {
            at: now_iso(),
            by: "local".into(),
            until: None,
            needs_you: false,
        });
        d.on_column_evicted(
            id,
            worktree::Eviction { evicted: false, trouble: Some("dirty".into()) },
        );
        assert!(!d.tearing_down.contains(&id));
        assert!(d.pending_resumes.is_empty());
        assert!(d.worktrees[&id].path.join("file").exists());
    }
}
