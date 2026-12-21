//! Duplicate a ticket below its source without starting an agent.
use super::*;

impl Daemon {
    /// Writer-side eligibility only. An active seat can keep working. It is a
    /// change to the tree itself that would race capture.
    fn duplicate_source(&self, ticket: &Ticket) -> Result<worktree::duplicate::Source, String> {
        let id = ticket.id;
        if self.worktrees_barred {
            return Err(self.barred_message("worktrees"));
        }
        if self.team_content_only() || self.team_mints_provisional() {
            return Err("worktree duplication needs a local repository and a permanent key".into());
        }
        if ticket.workspace_strategy() != WorkspaceStrategy::Worktree {
            return Err("worktree duplication needs a managed worktree".into());
        }
        let Some(binding) = self.worktrees.get(&id) else {
            return Err("worktree duplication needs a branch".into());
        };
        if self.tree_busy(&id)
            || self.pending_teardown.iter().any(|t| t.ticket == id)
            || !matches!(binding.status, BindingStatus::Attached | BindingStatus::Evicted)
        {
            return Err("worktree is busy or unavailable".into());
        }
        if !binding.branch.starts_with("msmn/") || self.wt_conflicts.contains(&binding.branch) {
            return Err("worktree needs an unconflicted managed branch".into());
        }
        let seen = self
            .wt_repos
            .get(&id)
            .into_iter()
            .flatten()
            .filter_map(|leg| Some((leg.name.clone(), leg.content.clone()?)))
            .collect();
        Ok(worktree::duplicate::Source {
            id,
            binding: binding.clone(),
            target: self.configured_worktree_base(),
            seen,
        })
    }

    pub(super) fn duplicate_ticket(&mut self, by: &Principal, id: ulid::Ulid) -> Response {
        self.duplicate_ticket_with_options(by, id, None, true, false)
    }

    /// Resolve every requested input before reserving a key. A legacy request
    /// takes its title from the same source ticket as the rest of the content.
    pub(super) fn duplicate_ticket_with_options(
        &mut self,
        by: &Principal,
        id: ulid::Ulid,
        title: Option<&str>,
        notes: bool,
        worktree: bool,
    ) -> Response {
        if self.columns_barred {
            return Response::Err { message: self.barred_message("columns") };
        }
        let Some(mut source) = self.board.ticket(id).cloned() else { return no_such_ticket() };
        if source.archived.is_some() {
            return Response::Err { message: "cannot duplicate an archived ticket".into() };
        }
        if self.ticket_stranded(id) {
            return Response::Err { message: teamglue::STRANDED.into() };
        }
        let title = mesimon_core::board::sanitize_title(title.unwrap_or(&source.title));
        if title.trim().is_empty() {
            return Response::Err { message: "a ticket needs a title".into() };
        }
        if worktree {
            if let Err(message) = self.duplicate_source(&source) {
                return Response::Err { message };
            }
            return Response::Err { message: "worktree duplication is unavailable".into() };
        }

        if !notes {
            source.notes.clear();
        }
        let mut bodies = Vec::with_capacity(source.notes.len());
        for note in &source.notes {
            match store::read_note(&self.paths, &source.short_key, note.id) {
                Ok(body) => bodies.push(body),
                Err(e) => {
                    return Response::Err { message: format!("could not copy the note: {e}") };
                }
            }
        }
        // Saved attachments can outlive the last note that referenced them.
        let attachments = if notes {
            match crate::attachments::collect(&self.paths, &source.short_key) {
                Ok(files) => files,
                Err(e) => {
                    return Response::Err { message: format!("could not copy attachments: {e:#}") };
                }
            }
        } else {
            Vec::new()
        };
        let column = self.board.column_tickets(&source.column);
        let next = column.iter().position(|t| t.id == id).and_then(|i| column.get(i + 1));
        let order = fracindex::between(&source.order, next.map_or("", |t| t.order.as_str()));
        // Reserve the key durably before any ticket files. A failed copy may
        // leave a gap, but a restart must never reuse a partially written key.
        let id = ulid::Ulid::new();
        let short_key = self.mint_key(id);
        if let Err(e) = self.write_columns() {
            return Response::Err { message: format!("could not reserve a ticket key: {e}") };
        }
        // Nothing is written, and so nothing cleaned up, under a key whose
        // directory is another's (T-1631).
        if !self.key_is_free(&short_key) {
            return Response::Err { message: key_held(&short_key) };
        }
        let mut ticket = Ticket {
            id,
            short_key,
            title,
            column: source.column,
            order,
            created_at: now_iso(),
            created_by: by.note_author(),
            created_from: None,
            entered_at: Some(now_iso()),
            previous_column: None,
            picked: None,
            last_agent_wake_at: None,
            woke_at: None,
            manual_merge: false,
            execution_policy: source.execution_policy,
            workspace_defaulted: source.workspace_defaulted,
            asks_sent: 0,
            ask_baseline: 0,
            first_ask_ms: None,
            ask_landing_id: Some(String::new()),
            work_counts: Default::default(),
            tier: source.tier,
            import_origin: source.import_origin,
            envelope: None,
            raised: None,
            open_hands: Vec::new(),
            closed_hands: Vec::new(),
            workspace: source.workspace,
            tags: source.tags,
            notes: source.notes,
            archived: None,
        };
        // Preserve note authorship and order, but give each copy its own identity.
        // A copy is a plain note (T-1410): the artifact the original was
        // kept for is the original ticket's, so its mark stays there.
        for note in &mut ticket.notes {
            note.id = ulid::Ulid::new();
            note.artifact = None;
        }
        let saved = (|| -> Result<()> {
            for (meta, bytes) in &attachments {
                crate::attachments::save(&self.paths, &ticket.short_key, meta, bytes)?;
            }
            for (note, body) in ticket.notes.iter().zip(bodies) {
                store::save_note(&self.paths, &ticket.short_key, note.id, &body)?;
            }
            store::save_ticket(&self.paths, &ticket)
        })();
        if let Err(e) = saved {
            let cleanup = store::delete_ticket_dir(&self.paths, &ticket.short_key);
            let detail = cleanup
                .err()
                .map(|e| format!("; could not clean up copy: {e}"))
                .unwrap_or_default();
            return Response::Err {
                message: format!("could not duplicate the ticket: {e}{detail}"),
            };
        }
        let id = ticket.id;
        self.board.tickets.push(ticket);
        self.broadcast();
        Response::Created { id }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_worktree_admission_needs_a_stable_managed_tree_and_permanent_key() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _) = queued_person_push_tests::daemon(dir.path());
        let repo = d.paths.repo_root.clone();
        crate::testrepo::init(&repo, "a", "hello");
        let Response::Created { id } = d.create_ticket(
            &Principal::Local,
            "TODO".into(),
            "Source".into(),
            Some(WorkspaceStrategy::Worktree),
            None,
        ) else {
            panic!("source")
        };
        let ticket = d.board.ticket(id).unwrap().clone();
        let next = d.board.next_key;
        assert!(d.duplicate_source(&ticket).is_err());
        let root = worktree::ensure_root(&d.paths).unwrap();
        let binding =
            worktree::provision(&repo, &root, id, &ticket.short_key, &ticket.title, false, None)
                .unwrap();
        d.worktrees.insert(id, binding.clone());
        let source = d.duplicate_source(&ticket).unwrap();
        let copy = source.capture(&repo, &root, "T-99", "Copy").unwrap();
        assert_eq!(copy.branch_oid, binding.base_oid);
        let request = |d: &mut Daemon| {
            let Response::Err { message } =
                d.duplicate_ticket_with_options(&Principal::Local, id, Some("Copy"), false, true)
            else {
                panic!("worktree command must still refuse")
            };
            assert_eq!(d.board.next_key, next);
            message
        };
        assert_eq!(request(&mut d), "worktree duplication is unavailable");
        for workspace in [WorkspaceStrategy::SharedCheckout, WorkspaceStrategy::AdoptExisting] {
            d.board.ticket_mut(id).unwrap().workspace = Some(workspace);
            assert!(request(&mut d).contains("managed worktree"));
        }
        d.board.ticket_mut(id).unwrap().workspace = ticket.workspace;
        d.wt_conflicts.push(binding.branch.clone());
        assert!(request(&mut d).contains("conflict"));
        d.wt_conflicts.clear();
        d.tearing_down.insert(id);
        assert!(request(&mut d).contains("busy"));
        d.tearing_down.remove(&id);
        d.worktrees.get_mut(&id).unwrap().status = BindingStatus::Provisioning;
        assert!(request(&mut d).contains("busy"));
        d.worktrees.insert(id, binding);
        d.worktrees_barred = true;
        assert_eq!(request(&mut d), d.barred_message("worktrees"));
        d.worktrees_barred = false;

        *d.team_state_for_test() = Some(crate::team::state::TeamState::new(
            mesimon_team::crypto::BoardId::random(),
            mesimon_team::wire::Role::Contributor,
            true,
            "Owner".into(),
        ));
        assert!(d.team_content_only() && !d.team_mints_provisional());
        assert!(request(&mut d).contains("local repository"));
        d.team_state_mut().unwrap().content_only = false;
        d.team.sharing_on = true;
        assert!(d.team_mints_provisional() && !d.team_content_only());
        assert!(request(&mut d).contains("permanent key"));
        d.team.stranded.insert(id);
        assert_eq!(request(&mut d), teamglue::STRANDED);
        assert!(matches!(d.duplicate_ticket(&Principal::Local, id),
            Response::Err { message } if message == teamglue::STRANDED));
        assert_eq!(d.board.next_key, next);
    }

    #[test]
    fn duplicate_options_authorize_the_source_and_respect_the_columns_bar() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _) = queued_person_push_tests::daemon(dir.path());
        let Response::Created { id } =
            d.create_ticket(&Principal::Local, "TODO".into(), "Source".into(), None, None)
        else {
            panic!("source")
        };
        let command = Command::DuplicateTicketWithOptions {
            id,
            title: "Another".into(),
            notes: false,
            worktree: false,
        };
        assert!(matches!(d.local_resource(&command), Resource::Ticket { id: t } if t == id));
        assert!(!mcp::agent_allows(&command));
        d.columns_barred = true;
        let next = d.board.next_key;
        assert!(matches!(
            d.duplicate_ticket_with_options(&Principal::Local, id, Some("Another"), false, false),
            Response::Err { message } if message == d.barred_message("columns")
        ));
        assert_eq!(d.board.next_key, next);
    }
}
