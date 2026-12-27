//! Duplicate a ticket below its source without starting an agent.
use super::*;

use anyhow::{bail, ensure};
use std::fs;
use ulid::Ulid;

#[derive(PartialEq)]
struct Content {
    notes: Vec<mesimon_core::board::NoteMeta>,
    bodies: Vec<String>,
    images: Images,
}

impl Content {
    fn read(paths: &Paths, source: &Ticket, notes: bool) -> Result<Self> {
        if !notes {
            return Ok(Self { notes: vec![], bodies: vec![], images: vec![] });
        }
        let bodies = source
            .notes
            .iter()
            .map(|n| {
                store::read_note(paths, &source.short_key, n.id).context("could not copy the note")
            })
            .collect::<Result<_>>()?;
        let mut images = crate::attachments::collect(paths, &source.short_key)
            .context("could not copy attachments")?;
        images.sort_by_key(|(meta, _)| meta.id);
        Ok(Self { notes: source.notes.clone(), bodies, images })
    }
}

pub(super) struct Job {
    command: Command,
    source: worktree::duplicate::Source,
    id: Ulid,
    key: String,
    title: String,
    notes: bool,
    content: Content,
}

impl Daemon {
    /// Writer-side eligibility only. An active seat can keep working. It is a
    /// change to the tree itself that would race capture.
    fn duplicate_binding(&self, ticket: &Ticket) -> Result<&Binding, String> {
        let id = ticket.id;
        if self.ticket_stranded(id) {
            return Err(teamglue::STRANDED.into());
        }
        if self.columns_barred {
            return Err(self.barred_message("columns"));
        }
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
        if let Some(message) = self.leg_trouble(&id) {
            return Err(message);
        }
        Ok(binding)
    }

    pub(super) fn duplicate_unavailable(&self, id: Ulid) -> Option<String> {
        if self.duplicate_busy {
            return Some("another worktree copy is in progress".into());
        }
        self.duplicate_binding(self.board.ticket(id)?).err()
    }

    fn duplicate_source(&self, ticket: &Ticket) -> Result<worktree::duplicate::Source, String> {
        let binding = self.duplicate_binding(ticket)?;
        let id = ticket.id;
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
        let Some(source) = self.board.ticket(id).cloned() else { return no_such_ticket() };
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
        let capture = if worktree {
            if *by != Principal::Local {
                return Response::Err {
                    message: "only the local person can copy a worktree".into(),
                };
            }
            if self.duplicate_busy {
                return Response::Err { message: "another worktree copy is in progress".into() };
            }
            match self.duplicate_source(&source) {
                Ok(s) => Some(s),
                Err(message) => return Response::Err { message },
            }
        } else {
            None
        };
        let content = match Content::read(&self.paths, &source, notes) {
            Ok(c) => c,
            Err(e) => return Response::Err { message: format!("{e:#}") },
        };
        // Reserve the key durably before any ticket files. A failed copy may
        // leave a gap, but a restart must never reuse a partially written key.
        let id = ulid::Ulid::new();
        let short_key = self.mint_key(id);
        if worktree && mesimon_core::team::parse_provisional_key(&short_key).is_some() {
            return Response::Err { message: "worktree duplication needs a permanent key".into() };
        }
        if let Err(e) = self.write_columns() {
            return Response::Err { message: format!("could not reserve a ticket key: {e}") };
        }
        // Nothing is written, and so nothing cleaned up, under a key whose
        // directory is another's (T-1631).
        if !self.key_is_free(&short_key) {
            return Response::Err { message: key_held(&short_key) };
        }
        if let Some(source) = capture {
            let command = Command::DuplicateTicketWithOptions {
                id: source.id,
                title: title.clone(),
                notes,
                worktree: true,
            };
            self.duplicate_wait =
                Some(Job { command, source, id, key: short_key, title, notes, content });
            return Response::Provisioning;
        }
        self.publish_copy(by, source, id, short_key, title, content)
    }

    fn publish_copy(
        &mut self,
        by: &Principal,
        source: Ticket,
        id: Ulid,
        short_key: String,
        title: String,
        content: Content,
    ) -> Response {
        // Compute the position on the committing turn, including any move or
        // insertion that took place while the Git worker was out.
        let column = self.board.column_tickets(&source.column);
        let next = column.iter().position(|t| t.id == source.id).and_then(|i| column.get(i + 1));
        let order = fracindex::between(&source.order, next.map_or("", |t| t.order.as_str()));
        let workspace = source.asked_workspace();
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
            prs_aside: Vec::new(),
            work_counts: Default::default(),
            tier: source.tier,
            import_origin: source.import_origin,
            assistant: source.assistant.copied(),
            envelope: None,
            raised: None,
            helper_hands: Vec::new(),
            open_hands: Vec::new(),
            closed_hands: Vec::new(),
            workspace,
            tags: source.tags,
            notes: content.notes,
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
            for (meta, bytes) in &content.images {
                crate::attachments::save(&self.paths, &ticket.short_key, meta, bytes)?;
            }
            for (note, body) in ticket.notes.iter().zip(content.bodies) {
                store::save_note(&self.paths, &ticket.short_key, note.id, &body)?;
            }
            Ok(())
        })()
        .and_then(|()| self.save_noted_ticket(&ticket).map_err(anyhow::Error::msg));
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
        self.subtasks.load(&ticket);
        self.board.tickets.push(ticket);
        self.broadcast();
        Response::Created { id }
    }
}

// One in-flight copy per board. The ticket metadata is the commit point.
// Nothing in the shared ticket or the v2 binding format records this journal.
#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Pending {
    id: Ulid,
    key: String,
    binding: Option<Binding>,
}

fn sidecar(paths: &Paths) -> std::path::PathBuf {
    paths.state_dir.join("duplicate-pending.json")
}

fn clear(paths: &Paths) -> Result<()> {
    fs::remove_file(sidecar(paths)).context("could not clear duplicate-pending.json")
}

fn rollback(paths: &Paths, id: Ulid, binding: &Binding) -> Result<()> {
    let kept = worktree::duplicate::rollback(&paths.repo_root, binding, id);
    // A failed compensating save still needs the journal on restart.
    ensure!(!worktree::load_bindings(paths)?.contains_key(&id), "duplicate binding needs recovery");
    clear(paths)?;
    ensure!(kept.is_empty(), "check retained branches ∙ {}", kept.join(", "));
    Ok(())
}

impl Job {
    fn prepare(&self, paths: &Paths) -> Result<Binding> {
        let file = sidecar(paths);
        ensure!(!file.try_exists()?, "previous duplicate needs recovery");
        let copy = self.source.capture(
            &paths.repo_root,
            &paths.worktrees_root(),
            &self.key,
            &self.title,
        )?;
        let pending = Pending { id: self.id, key: self.key.clone(), binding: Some(copy.clone()) };
        store::write_atomic(&file, &serde_json::to_string(&pending)?, store::PRIVATE)?;
        if let Err(e) = worktree::duplicate::create_refs(&paths.repo_root, &copy, self.id) {
            // create_refs has already unwound this attempt.
            clear(paths)?;
            return Err(e);
        }
        Ok(copy)
    }
}

pub(super) fn recover(
    paths: &Paths,
    board: &Board,
    bindings: &mut worktree::Bindings,
    barred: bool,
    notices: &mut Vec<Notice>,
) {
    if let Err(error) = reconcile(paths, board, bindings, barred) {
        notices.push(Notice::new("duplicate_recovery", format!("duplicate recovery ∙ {error:#}")));
    }
}

fn reconcile(
    paths: &Paths,
    board: &Board,
    bindings: &mut worktree::Bindings,
    barred: bool,
) -> Result<()> {
    let file = sidecar(paths);
    if !file.try_exists()? {
        return Ok(());
    }
    ensure!(!barred, "worktrees.json is protected");
    let Pending { id, key, binding } = serde_json::from_slice(&fs::read(file)?)?;
    let copy = binding.context("missing duplicate binding")?;
    let name = copy.branch.strip_prefix("msmn/").context("unknown branch")?;
    ensure!(
        id != Ulid::nil()
            && key.strip_prefix("T-").is_some_and(|n| n.parse::<u64>().is_ok())
            && name.starts_with(&format!("{key}-"))
            && !name.contains('/')
            && copy.path == paths.worktrees_root().join(name)
            && copy.status == BindingStatus::Evicted
            && copy.repos.iter().all(|r| !r.name.contains('/') && r.name != ".." && r.name != "."),
        "invalid pending duplicate"
    );
    if board.ticket(id).is_some() {
        bindings.entry(id).or_insert(copy);
        worktree::save_bindings(paths, bindings)?;
        return clear(paths);
    }
    // A key collision while capture was out cannot be our partial directory.
    // Only a durable binding allowed the writer to start saving ticket files.
    if let Some(saved) = bindings.get(&id) {
        ensure!(saved == &copy, "changed binding for {key}");
        let file = store::ticket_path(paths, &key);
        let dir = file.parent().context("missing ticket directory")?;
        if dir.try_exists()? {
            ensure!(
                !dir.is_symlink()
                    && fs::read_dir(dir)?.all(|e| e.is_ok_and(|e| matches!(
                        e.file_name().to_str(),
                        Some("notes" | "attachments" | "ticket.tmp")
                    ))),
                "check ticket files for {key}"
            );
        }
        store::delete_ticket_dir(paths, &key)?;
        bindings.remove(&id);
        worktree::save_bindings(paths, bindings)?;
    }
    rollback(paths, id, &copy)
}

impl Daemon {
    pub(super) fn start_duplicate(&mut self, job: Job, reply: Sender<ClientReply>) {
        self.duplicate_busy = true;
        let paths = self.paths.clone();
        self.off_writer(move || {
            let result = job.prepare(&paths);
            Msg::Duplicate(Box::new(move |d| {
                d.duplicate_busy = false;
                let id = job.id;
                let copy = match result {
                    Ok(copy) => copy,
                    Err(e) => return d.duplicate_error(reply, format!("{e:#}")),
                };
                if let Err(error) = d.commit_duplicate(job, &copy) {
                    d.duplicate_busy = true;
                    d.off_writer(move || {
                        let cleanup = rollback(&paths, id, &copy);
                        Msg::Duplicate(Box::new(move |d| {
                            d.duplicate_busy = false;
                            let detail =
                                cleanup.err().map(|e| format!(" ∙ {e:#}")).unwrap_or_default();
                            d.duplicate_error(reply, format!("{error:#}{detail}"));
                        }))
                    });
                    return;
                }
                d.session_reply(reply, Response::Created { id }, None, false);
            }))
        });
    }

    fn duplicate_error(&mut self, reply: Sender<ClientReply>, message: String) {
        self.broadcast();
        self.session_reply(reply, Response::Err { message }, None, false);
    }

    fn commit_duplicate(&mut self, job: Job, copy: &Binding) -> Result<()> {
        let source_id = job.source.id;
        let by = Principal::Local;
        if let Decision::Deny { reason } =
            authorize(&by, &job.command.meta().action, &self.local_resource(&job.command))
        {
            bail!("denied: {reason}");
        }
        if let Some(reason) = self.team_read_only(&job.command) {
            bail!("{reason}");
        }
        let source = self.board.ticket(source_id).context("no such ticket")?.clone();
        ensure!(!source.is_archived(), "cannot duplicate an archived ticket");
        ensure!(self.board.column(&source.column).is_some(), "source column is gone");
        let current = self.duplicate_binding(&source).map_err(anyhow::Error::msg)?;
        ensure!(
            current == &job.source.binding && self.configured_worktree_base() == job.source.target,
            "source worktree changed"
        );
        ensure!(
            Content::read(&self.paths, &source, job.notes)? == job.content,
            "source notes or attachments changed"
        );
        ensure!(self.key_is_free(&job.key), "{}", key_held(&job.key));
        self.worktrees.insert(job.id, copy.clone());
        if let Err(e) = worktree::save_bindings(&self.paths, &self.worktrees) {
            self.worktrees.remove(&job.id);
            return Err(e);
        }
        if let Response::Err { message } =
            self.publish_copy(&by, source, job.id, job.key.clone(), job.title, job.content)
        {
            self.worktrees.remove(&job.id);
            if self.key_is_free(&job.key) {
                worktree::save_bindings(&self.paths, &self.worktrees)?;
            }
            bail!("{message}");
        }
        if let Err(e) = clear(&self.paths) {
            self.notices.push(Notice::new("duplicate_recovery", e.to_string()));
        }
        self.feed.board("local", &job.command.wire_name(), Some(source_id));
        if self.binding_legs(copy).iter().any(|l| l.touched(&l.branch_oid)) {
            self.wt_answered.insert(job.id, false);
        }
        self.wt_gen = self.wt_gen.wrapping_add(1);
        self.queue_worktree_flags();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testrepo;

    /// Many saves and no crash: these tests read what a rename left, never
    /// what a disk kept.
    fn daemon(dir: &std::path::Path) -> (Daemon, String, std::sync::mpsc::Receiver<Msg>) {
        store::UNSYNCED.with(|u| u.set(true));
        queued_person_push_tests::daemon(dir)
    }

    // Seed the branch-only binding directly until the durable command is wired.
    fn branch_only_copy(d: &mut Daemon, workspace: bool) -> (ulid::Ulid, ulid::Ulid) {
        d.wt_inflight = true; // Keep unrelated flag samples out of the test channel.
        let repo = d.paths.repo_root.clone();
        testrepo::init(&repo, ".gitignore", "api/\n.mesimon/\n");
        let root = worktree::ensure_root(&d.paths).unwrap();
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
        let binding = if workspace {
            testrepo::init(&repo.join("api"), "file", "A");
            worktree::provision_workspace(
                &repo,
                &root,
                &["api".into()],
                true,
                id,
                &ticket.short_key,
                &ticket.title,
                false,
                None,
                &mut |_, _| {},
            )
        } else {
            worktree::provision(&repo, &root, id, &ticket.short_key, &ticket.title, false, None)
        }
        .unwrap();
        let leg = binding.legs(&repo, "main").pop().unwrap();
        testrepo::commit(&leg.path, "file", "B", "work");
        d.worktrees.insert(id, binding);
        let Response::Created { id: copy } = d.duplicate_ticket(&Principal::Local, id) else {
            panic!("copy")
        };
        let t = d.board.ticket(copy).unwrap();
        let saved = d
            .duplicate_source(&ticket)
            .unwrap()
            .capture(&repo, &root, &t.short_key, &t.title)
            .unwrap();
        worktree::duplicate::create_refs(&repo, &saved, copy).unwrap();
        d.worktrees.insert(copy, saved);
        (id, copy)
    }

    fn finish_provision(d: &mut Daemon, rx: &std::sync::mpsc::Receiver<Msg>, id: ulid::Ulid) {
        loop {
            if let Msg::Provisioned(ticket, result, took, inits) =
                rx.recv_timeout(Duration::from_secs(10)).unwrap()
            {
                assert_eq!(ticket, id);
                d.on_provisioned(ticket, result, took, inits);
                return;
            }
        }
    }

    fn request_copy(d: &mut Daemon, source: Ulid) -> Job {
        assert!(matches!(
            d.duplicate_ticket_with_options(&Principal::Local, source, Some("Copy"), true, true),
            Response::Provisioning
        ));
        d.duplicate_wait.take().unwrap()
    }

    #[test]
    fn duplicate_recovery_reopens_both_sides_of_the_ticket_commit_twice() {
        for crash in ["refs", "notes", "moved", "replaced", "committed"] {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, _, _rx) = daemon(dir.path());
            let (source, _) = branch_only_copy(&mut d, true);
            let job = request_copy(&mut d, source);
            let paths = &d.paths;
            worktree::save_bindings(paths, &d.worktrees).unwrap();
            let copy = job.prepare(paths).unwrap();
            let file = sidecar(paths);
            assert!(file.is_file());
            let api = paths.repo_root.join("api");
            let committed = crash == "committed";
            if crash != "refs" {
                d.worktrees.insert(job.id, copy.clone());
                worktree::save_bindings(paths, &d.worktrees).unwrap();
                store::save_note(paths, &job.key, Ulid::new(), "partial").unwrap();
            }
            if committed {
                let mut t = d.board.ticket(source).unwrap().clone();
                t.id = job.id;
                t.short_key.clone_from(&job.key);
                store::save_ticket(paths, &t).unwrap();
                // Recovery repairs an absent entry from the sidecar alone.
                d.worktrees.remove(&job.id);
                worktree::save_bindings(paths, &d.worktrees).unwrap();
            } else if crash == "moved" {
                testrepo::run(&api, &["branch", "-f", &copy.branch, "main"]);
            } else if crash == "replaced" {
                testrepo::run(&api, &["branch", "-D", &copy.branch]);
                testrepo::run(&api, &["branch", &copy.branch, &copy.repos[1].branch_oid]);
            }
            let uncertain = matches!(crash, "moved" | "replaced");
            for pass in 0..2 {
                let board = store::load(paths).unwrap().board;
                let (mut wt, mut notices, barred) = worktree::load_or_recover(paths);
                assert!(!barred);
                recover(paths, &board, &mut wt, barred, &mut notices);
                assert!(!file.exists(), "{crash}: {notices:?}");
                assert_eq!(!notices.is_empty(), uncertain && pass == 0, "{crash}: {notices:?}");
                assert_eq!(board.ticket(job.id).is_some(), committed);
                assert_eq!(wt.get(&job.id), committed.then_some(&copy));
                assert_eq!(store::key_dir(paths, &job.key) == store::KeyDir::Free, !committed);
                assert_eq!(
                    !worktree::branch_tip(&paths.repo_root, &copy.branch).is_empty(),
                    committed
                );
                let tip = worktree::branch_tip(&api, &copy.branch);
                assert_eq!(!tip.is_empty(), committed || uncertain);
                if crash == "moved" {
                    assert_eq!(tip, worktree::branch_tip(&api, "main"));
                }
                let disk: worktree::BindingsFile =
                    serde_json::from_slice(&fs::read(worktree::bindings_file(paths)).unwrap())
                        .unwrap();
                assert_eq!(disk.schema_version, 2);
                assert_eq!(disk.bindings, wt);
            }
        }
    }

    #[test]
    fn duplicate_held_worker_rechecks_authority_content_position_and_binding() {
        for race in [
            "delete",
            "archive",
            "viewer",
            "notes",
            "binding",
            "barred",
            "save_bindings",
            "save_ticket",
            "move",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, _, rx) = daemon(dir.path());
            let (source, _) = branch_only_copy(&mut d, false);
            assert!(matches!(
                d.write_note(source, None, "original".into(), None, &Principal::Local),
                Response::NoteWritten { .. }
            ));
            let job = request_copy(&mut d, source);
            let id = job.id;
            let key = job.key.clone();
            let branch = mesimon_core::workspace::branch_name(&key, &job.title);
            let (reply, result) = channel();
            let finish = || loop {
                if let Msg::Duplicate(f) = rx.recv_timeout(Duration::from_secs(10)).unwrap() {
                    break f;
                }
            };
            d.start_duplicate(job, reply);
            let commit = finish();
            assert!(d.duplicate_unavailable(source).is_some());
            assert!(sidecar(&d.paths).is_file());
            assert!(!worktree::branch_tip(&d.paths.repo_root, &branch).is_empty());
            assert!(result.try_recv().is_err() && d.board.ticket(id).is_none());
            match race {
                "delete" => assert!(matches!(d.delete_ticket(source, true), Response::Ok)),
                "archive" => {
                    assert!(matches!(d.archive_ticket(source, &Principal::Local), Response::Ok))
                }
                "viewer" => {
                    *d.team_state_for_test() = Some(crate::team::state::TeamState::new(
                        mesimon_team::crypto::BoardId::random(),
                        mesimon_team::wire::Role::Viewer,
                        false,
                        "Owner".into(),
                    ))
                }
                "notes" => assert!(matches!(
                    d.write_note(source, None, "changed".into(), None, &Principal::Local),
                    Response::NoteWritten { .. }
                )),
                "binding" => d.worktrees.get_mut(&source).unwrap().base_oid.clear(),
                "barred" => d.worktrees_barred = true,
                "save_bindings" => {
                    fs::create_dir(worktree::bindings_file(&d.paths).with_extension("tmp")).unwrap()
                }
                "save_ticket" => {
                    fs::create_dir(d.paths.board_dir.join(format!("board/tickets/.rekey-{id}")))
                        .unwrap()
                }
                "move" => d.board.ticket_mut(source).unwrap().column = "REVIEW".into(),
                _ => unreachable!(),
            }
            commit(&mut d);
            if race == "move" {
                assert!(
                    matches!(result.recv().unwrap().response, Response::Created { id: got } if got == id)
                );
                assert_eq!(d.board.column_tickets("REVIEW")[1].id, id);
                assert_eq!(d.wt_answered.get(&id), Some(&false));
            } else {
                finish()(&mut d);
                assert!(matches!(result.recv().unwrap().response, Response::Err { .. }), "{race}");
                assert!(!d.worktrees.contains_key(&id) && d.board.ticket(id).is_none());
                assert!(!worktree::load_bindings(&d.paths).unwrap().contains_key(&id));
                assert!(d.key_is_free(&key));
                assert!(worktree::branch_tip(&d.paths.repo_root, &branch).is_empty(), "{race}");
            }
            assert!(!sidecar(&d.paths).exists() && !d.duplicate_busy);
        }
    }

    #[test]
    fn duplicate_first_start_replays_saved_legs_after_waiting_for_a_slot() {
        for workspace in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, _, rx) = daemon(dir.path());
            let (_, copy) = branch_only_copy(&mut d, workspace);
            let saved = d.worktrees[&copy].clone();
            let blockers = [ulid::Ulid::new(), ulid::Ulid::new()];
            for id in blockers {
                d.worktrees.insert(
                    id,
                    Binding::new(
                        Default::default(),
                        String::new(),
                        String::new(),
                        String::new(),
                        BindingStatus::Provisioning,
                    ),
                );
            }
            assert_eq!(d.resolve_spawn_cwd(copy).unwrap(), None);
            assert_eq!(
                worktree::load_bindings(&d.paths).unwrap()[&copy].status,
                BindingStatus::Queued
            );
            assert!(!saved.path.exists());
            d.on_provisioned(
                blockers[0],
                Err(("add".into(), "busy".into())),
                Duration::ZERO,
                vec![],
            );
            finish_provision(&mut d, &rx, copy);
            let attached = &d.worktrees[&copy];
            assert_eq!(attached.status, BindingStatus::Attached);
            assert_eq!(attached.branch, saved.branch);
            assert!(worktree::verify_on_disk(copy, attached, &d.paths.repo_root));
            let legs = saved.legs(&d.paths.repo_root, "main");
            assert_eq!(legs.len(), if workspace { 2 } else { 1 });
            assert!(legs.iter().any(|leg| leg.branch_oid != leg.base_oid));
            for leg in legs {
                assert_eq!(
                    testrepo::read(&leg.path, &["rev-parse", "HEAD"]).trim(),
                    leg.branch_oid
                );
            }
        }
    }

    #[test]
    fn duplicate_first_start_retries_a_real_provision_error_on_the_same_branch() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, rx) = daemon(dir.path());
        let (_, copy) = branch_only_copy(&mut d, false);
        let saved = d.worktrees[&copy].clone();
        std::fs::create_dir(&saved.path).unwrap();
        assert_eq!(d.resolve_spawn_cwd(copy).unwrap(), None);
        finish_provision(&mut d, &rx, copy);
        assert!(matches!(d.worktrees[&copy].status, BindingStatus::Error { .. }));
        std::fs::remove_dir(&saved.path).unwrap();
        d.board.ticket_mut(copy).unwrap().title = "Renamed".into();
        assert_eq!(d.resolve_spawn_cwd(copy).unwrap(), None);
        finish_provision(&mut d, &rx, copy);
        let b = &d.worktrees[&copy];
        assert_eq!(b.status, BindingStatus::Attached);
        assert_eq!(b.branch, saved.branch);
        assert_eq!(testrepo::read(&b.path, &["rev-parse", "HEAD"]).trim(), saved.branch_oid);
    }

    #[test]
    fn duplicate_unstarted_archive_and_discard_only_reclaim_the_copy() {
        for landed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, _, rx) = daemon(dir.path());
            let (source, copy) = branch_only_copy(&mut d, true);
            let repo = d.paths.repo_root.clone();
            let original = d.worktrees[&source].clone();
            let saved = d.worktrees[&copy].clone();
            assert_eq!(saved.status, BindingStatus::Evicted);
            assert!(!saved.path.exists() && saved.init.is_none() && !saved.locked);
            assert!(!d.wt_init.contains(&copy));
            assert!(!d.board.sessions.iter().any(|s| s.ticket == copy));
            assert!(!d.train_flags()[&copy].attached);
            d.board.ticket_mut(copy).unwrap().column = "DONE".into();
            d.seed_column_evictions();
            assert!(!d.column_evictions.contains_key(&copy));

            if landed {
                testrepo::run(&repo.join("api"), &["merge", "--ff-only", &saved.branch]);
                // A reserved name alone does not give archive ownership of
                // a directory that appeared after capture.
                std::fs::create_dir(&saved.path).unwrap();
                std::fs::write(saved.path.join("unrelated"), "keep").unwrap();
            }
            let check = |d: &mut Daemon| {
                d.process_teardowns();
                loop {
                    if let Msg::TeardownChecked(job, query, reads) =
                        rx.recv_timeout(Duration::from_secs(10)).unwrap()
                    {
                        assert_eq!(job.ticket, copy);
                        d.teardown_checked(job, query, reads);
                        return;
                    }
                }
            };
            assert!(matches!(d.archive_ticket(copy, &Principal::Local), Response::Ok));
            check(&mut d);
            if !landed {
                assert!(!d.tearing_down.contains(&copy));
                d.reclaim_archived();
                assert!(d.pending_teardown.is_empty());
                for leg in saved.legs(&repo, "") {
                    assert_eq!(worktree::branch_tip(&leg.repo, &saved.branch), leg.branch_oid);
                }
                assert!(matches!(d.delete_ticket(copy, false), Response::Err { .. }));
                assert!(matches!(d.delete_ticket(copy, true), Response::Ok));
                d.grace.get_mut(&copy).unwrap().expires = Instant::now();
                d.expire_grace();
                check(&mut d);
            }
            loop {
                if let Msg::TornDown { ticket, archived, branch_kept, took } =
                    rx.recv_timeout(Duration::from_secs(10)).unwrap()
                {
                    assert_eq!(ticket, copy);
                    assert_eq!(archived, landed);
                    assert!(!branch_kept);
                    d.on_torn_down(ticket, archived, branch_kept, took);
                    break;
                }
            }
            assert!(!d.worktrees.contains_key(&copy));
            if landed {
                assert_eq!(std::fs::read_to_string(saved.path.join("unrelated")).unwrap(), "keep");
            } else {
                assert!(!saved.path.exists());
            }
            assert!(worktree::verify_on_disk(source, &d.worktrees[&source], &repo));
            for leg in saved.legs(&repo, "") {
                assert!(worktree::branch_tip(&leg.repo, &saved.branch).is_empty());
                assert_eq!(worktree::branch_tip(&leg.repo, &original.branch), leg.branch_oid);
            }
        }
    }

    #[test]
    fn duplicate_worktree_admission_needs_a_stable_managed_tree_and_permanent_key() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _) = daemon(dir.path());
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
                panic!("ineligible worktree")
            };
            assert_eq!(d.board.next_key, next);
            assert_eq!(
                d.worktree_item(&id, &d.worktrees[&id]).duplicate_unavailable.as_ref(),
                Some(&message)
            );
            message
        };
        assert!(d.worktree_item(&id, &binding).duplicate_unavailable.is_none());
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
        d.wt_repos.insert(
            id,
            vec![worktree::RepoFlags { trouble: Some("leg missing".into()), ..Default::default() }],
        );
        assert_eq!(request(&mut d), "leg missing");
        d.wt_repos.remove(&id);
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
        let (mut d, _, _) = daemon(dir.path());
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
