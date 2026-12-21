//! Duplicate a ticket below its source without starting an agent.
use super::*;

impl Daemon {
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
        let title = mesimon_core::board::sanitize_title(title.unwrap_or(&source.title));
        if title.trim().is_empty() {
            return Response::Err { message: "a ticket needs a title".into() };
        }
        if worktree {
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
