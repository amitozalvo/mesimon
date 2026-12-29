//! Signed-record behavior with a real board and note store, no relay or sessions.
use super::*;
use mesimon_core::team::SharedTicket;
use mesimon_team::crypto::DeviceKeys;
use mesimon_team::wire::Receipt;
use std::sync::mpsc::{channel, Receiver};

struct Bed {
    d: Daemon,
    author: DeviceKeys,
    jobs: Receiver<Job>,
    _dir: tempfile::TempDir,
}

impl Bed {
    fn new() -> Self {
        // No test on this bed is about a write reaching the disk.
        store::UNSYNCED.with(|u| u.set(true));
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let paths = Paths {
            repo_root: repo.clone(),
            proj16: "0656065606560656".into(),
            rt_dir: dir.path().join("rt"),
            state_dir: dir.path().join("state"),
            board_dir: repo.join(".mesimon"),
        };
        paths.ensure_dirs().unwrap();
        let (tx, _rx) = channel();
        let sock = dir.path().join("tmux.sock");
        let backend = TmuxBackend::new(sock.clone(), &paths.state_dir, None).unwrap();
        let feed = FeedWriter::open(&paths.activity_log()).unwrap();
        let journal = crate::journal::Journal::open(&paths.daemon_log());
        let seed = Seed {
            board: Board::with_default_columns(),
            backend,
            journal,
            notices: Vec::new(),
            exe_stamp: None,
            own_exe: None,
            started_at: String::new(),
            worktrees_barred: false,
            queue_barred: false,
            started_barred: false,
            costs_barred: false,
            machines: HashMap::new(),
            queued: Vec::new(),
            train_barred: false,
            forge_barred: false,
            feed,
            started: Default::default(),
            costs: Default::default(),
            worktrees: Default::default(),
            crown_barred: false,
            modroad: bridge::ModRoad::start(&paths),
            git_fetch_every: Duration::from_secs(60),
            columns_barred: false,
            sessions_barred: false,
            sessions_unread: false,
            sessions_written: String::new(),
            terminals: Default::default(),
            tx,
            self_exe: dir.path().join("mesimon"),
            paths,
        };
        let mut d = Daemon::assemble_for_test(seed, sock);
        let (jobs, rx) = channel();
        d.team = TeamCtx::with_jobs(jobs);
        d.team.set_device(Some(DeviceFile::fresh(
            "Dana".into(),
            RelayEndpoint::parse("relay.example:9000").unwrap(),
        )));
        let author = DeviceKeys::generate();
        let mut state = TeamState::new(BoardId::random(), Role::Contributor, true, "Amit".into());
        state.pin_owner(author.public(), "Amit".into());
        let local = d.team.device.as_ref().unwrap().keys().unwrap();
        state.verified_members.insert(local.id().to_hex(), contributor(&local, "Dana"));
        state.add_key(0, &BoardKey::generate());
        state.members.push(Member {
            device: author.id(),
            public: author.public(),
            display_name: "Amit".into(),
            role: Role::Owner,
            status: MemberStatus::Active,
            proof: None,
            epochs: vec![0],
            standing: Default::default(),
            link_proof: None,
        });
        d.team.state = Some(state);
        Self { d, author, jobs: rx, _dir: dir }
    }

    fn state(&self) -> &TeamState {
        self.d.team.state.as_ref().unwrap()
    }

    fn record(&self, id: ulid::Ulid, revision: u64, epoch: u32, body: RecordBody) -> StoredRecord {
        self.record_by(&self.author, ObjectId::from(id), revision, epoch, body)
    }

    fn record_by(
        &self,
        by: &DeviceKeys,
        object: ObjectId,
        revision: u64,
        epoch: u32,
        body: RecordBody,
    ) -> StoredRecord {
        let scope = RecordScope { board: self.state().board_id().unwrap(), object, revision };
        StoredRecord {
            object,
            revision,
            seq: revision,
            record: crypto::seal(
                &self.state().key(epoch).unwrap(),
                epoch,
                scope,
                by,
                &serde_json::to_vec(&body).unwrap(),
            )
            .unwrap(),
        }
    }

    fn apply(&mut self, record: StoredRecord) {
        self.d.team_receive_record(record);
    }

    fn restart_state(&mut self) {
        self.state().save(&self.d.paths.team_file()).unwrap();
        self.d.team.state = TeamState::load(&self.d.paths.team_file()).unwrap();
    }

    fn note(&self, ticket: ulid::Ulid, note: ulid::Ulid) -> String {
        let ticket = self.d.board.ticket(ticket).unwrap();
        store::read_note(&self.d.paths, &ticket.short_key, note).unwrap()
    }
}

#[test]
fn disabled_sharing_refuses_share_join_and_computer_linking() {
    let mut b = Bed::new();
    b.d.team.sharing_on = false;
    for response in [
        b.d.team_share(false),
        b.d.team_join(String::new()),
        b.d.team_mint_link(),
        b.d.team_claim_link(String::new(), false),
    ] {
        assert!(matches!(response, Response::Err { message } if message == TEAMS_OFF));
    }
}

/// Put a directory where the team file stands, so its next save fails;
/// `unblock` gives the file back.
fn block(path: &std::path::Path) {
    std::fs::rename(path, path.with_extension("backup")).unwrap();
    std::fs::create_dir(path).unwrap();
}

fn unblock(path: &std::path::Path) {
    std::fs::remove_dir(path).unwrap();
    std::fs::rename(path.with_extension("backup"), path).unwrap();
}

/// A rename of `t` to `T-9` that stopped with its directory aside. Answers
/// the key it had and the directory of them all.
fn rename_half_done(b: &Bed, t: ulid::Ulid) -> (String, std::path::PathBuf) {
    let key = b.d.board.ticket(t).unwrap().short_key.clone();
    let base = b.d.paths.board_dir.join("board/tickets");
    let aside = base.join(format!(".rekey-{t}"));
    std::fs::rename(base.join(&key), &aside).unwrap();
    let text = std::fs::read_to_string(aside.join("ticket.toml")).unwrap();
    std::fs::write(aside.join("ticket.toml"), text.replace(&key, "T-9")).unwrap();
    (key, base)
}

/// A hand agent `by` raised for the crown.
fn mark(by: u128, reason: &str) -> mesimon_core::board::Raised {
    mesimon_core::board::Raised {
        at: "@1".into(),
        by: format!("agent:{}", uuid::Uuid::from_u128(by)),
        reason: reason.into(),
        for_crown: true,
    }
}

fn ticket(title: &str) -> RecordBody {
    RecordBody::new(SharedObject::Ticket(SharedTicket {
        title: title.into(),
        column: "TODO".into(),
        order: "a0".into(),
        created_at: "@1790000000".into(),
        created_by: "member:Amit".into(),
        archived: false,
        notes: Vec::new(),
        deleted: false,
        ..Default::default()
    }))
}

fn stone() -> RecordBody {
    let SharedObject::Ticket(t) = ticket("gone").object else { unreachable!() };
    project::ticket_tombstone(&t)
}

#[test]
fn older_and_equal_records_with_later_sequences_leave_ticket_note_and_publication_unchanged() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    let mut current = ticket("current");
    if let SharedObject::Ticket(t) = &mut current.object {
        t.column = "REVIEW".into();
    }
    b.apply(b.record(t, 3, 0, current));
    b.apply(b.record(n, 3, 0, project::note_body(t, "current note".into())));
    let board = b.d.board.clone();
    let state = b.state().clone();
    for revision in [2, 3] {
        for (id, body) in [(t, ticket("old")), (n, project::note_body(t, "old note".into()))] {
            let mut record = b.record(id, revision, 0, body);
            record.seq = 100 + revision;
            b.apply(record);
        }
    }
    assert_eq!(serde_json::to_value(&b.d.board).unwrap(), serde_json::to_value(&board).unwrap());
    assert_eq!(b.state(), &state);
    assert_eq!(b.note(t, n), "current note");
    b.d.feed.flush().unwrap();
    let feed = std::fs::read_to_string(b.d.paths.activity_log()).unwrap();
    let refused: Vec<serde_json::Value> = feed
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .filter(|v: &serde_json::Value| v["cmd"] == "team_revision_refused")
        .collect();
    assert_eq!(refused.len(), 4);
    let detail = refused[0]["detail"].as_str().unwrap();
    assert!(detail.contains(&ObjectId::from(t).to_hex()));
    assert!(detail.contains("revision 2") && detail.contains("revision 3"));
}

#[test]
fn paired_archive_discards_the_open_round_across_restore() {
    let mut b = Bed::new();
    let id = ulid::Ulid::new();
    b.apply(b.record(id, 1, 0, ticket("revise")));
    let session = uuid::Uuid::new_v4();
    let start = mesimon_core::board::RoundStart { session, ahead: 1, ..Default::default() };
    b.d.board.ticket_mut(id).unwrap().work_counts.turn = Some(start.clone());
    let mut archived = ticket("revise");
    let SharedObject::Ticket(t) = &mut archived.object else { unreachable!() };
    t.archived = true;
    b.apply(b.record(id, 2, 0, archived));
    let t = b.d.board.ticket(id).unwrap();
    assert!(t.is_archived() && t.work_counts.turn.is_none());
    // A late close on an older archived record cannot settle a round.
    b.d.board.ticket_mut(id).unwrap().work_counts.turn = Some(start);
    b.d.close_work_round(id, session, true);
    assert!(!b.d.board.ticket(id).unwrap().work_counts.turn.as_ref().unwrap().closed);
    b.d.board.ticket_mut(id).unwrap().work_counts.turn = None;
    b.apply(b.record(id, 3, 0, ticket("revise")));
    let t = b.d.board.ticket(id).unwrap();
    assert!(!t.is_archived() && t.work_counts.turn.is_none());
}

/// A teammate's archive or delete waits for the `!` terminal open here, as
/// this computer's own does (T-2030): held across a restart, taken by the
/// retry once the shell closed, and dropped for a restore that came after.
#[test]
fn a_paired_archive_waits_for_the_ticket_s_terminal() {
    let archived = || {
        let mut body = ticket("shell");
        let SharedObject::Ticket(t) = &mut body.object else { unreachable!() };
        t.archived = true;
        body
    };
    for body in [archived(), stone()] {
        for state in ["open", "opening", "closing"] {
            let mut b = Bed::new();
            let id = ulid::Ulid::new();
            b.apply(b.record(id, 1, 0, ticket("shell")));
            let (peer, _client) = UnixStream::pair().unwrap();
            let by = Arc::new(Mutex::new(peer));
            match state {
                "open" => b.d.terminals.opened(Some(id), Some("9:%4".into()), 1),
                "opening" => {
                    b.d.responsive.opening = Some(responsive::Opening {
                        ticket: Some(id),
                        by: Arc::downgrade(&by),
                        reply: None,
                    })
                }
                _ => drop(b.d.responsive.closing.insert(id, None)),
            }
            let incoming = b.record(id, 2, 0, body.clone());
            assert_eq!(b.d.team_receive_record(incoming), ApplyOutcome::Deferred, "{state}");
            b.d.team_retry_pending_records();
            assert!(!b.d.board.ticket(id).unwrap().is_archived(), "{state}");
            assert_eq!(b.state().pending_records.len(), 1);
            b.d.terminals.closed(id, 2);
            b.d.responsive.opening = None;
            b.d.responsive.closing.clear();
            b.d.team_retry_pending_records();
            assert!(b.d.board.ticket(id).unwrap().is_archived(), "{state}: closed, it lands");
            assert!(b.state().pending_records.is_empty());
        }
    }
    // Restored by the teammate before the shell closed: the archive is stale.
    let mut b = Bed::new();
    let id = ulid::Ulid::new();
    b.apply(b.record(id, 1, 0, ticket("shell")));
    b.d.terminals.opened(Some(id), Some("9:%4".into()), 1);
    b.apply(b.record(id, 2, 0, archived()));
    b.apply(b.record(id, 3, 0, ticket("renamed")));
    b.d.terminals.closed(id, 2);
    b.d.team_retry_pending_records();
    let t = b.d.board.ticket(id).unwrap();
    assert!(!t.is_archived() && t.title == "renamed");
    assert!(b.state().pending_records.is_empty());
}

#[test]
fn remote_tombstones_hold_after_local_removal_and_restart() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 3, 0, ticket("current")));
    b.apply(b.record(n, 3, 0, project::note_body(t, "current note".into())));
    b.apply(b.record(n, 4, 0, project::note_tombstone(t)));
    b.apply(b.record(t, 4, 0, stone()));
    assert!(b.d.board.ticket(t).unwrap().is_archived());
    b.apply(b.record(t, 3, 0, ticket("old")));
    assert!(b.d.board.ticket(t).unwrap().is_archived());
    b.d.board.tickets.clear();
    b.d.team_after_broadcast();
    // Forget digests as deletion does; leave no pending edit to mask a replay.
    b.d.team.state.as_mut().unwrap().forget_published(&ObjectId::from(n).to_hex());
    b.d.team.state.as_mut().unwrap().outbox.clear();
    b.restart_state();
    let state = b.state().clone();
    let next_key = b.d.board.next_key;
    b.apply(b.record(t, 3, 0, ticket("old")));
    b.apply(b.record(n, 3, 0, project::note_body(t, "old note".into())));
    assert!(b.d.board.tickets.is_empty());
    assert_eq!(b.d.board.next_key, next_key);
    assert!(b.state().pending_records.is_empty());
    assert_eq!(b.state(), &state);
    assert_eq!(b.state().revision(&ObjectId::from(t).to_hex()), Some(4));
    assert_eq!(b.state().revision(&ObjectId::from(n).to_hex()), Some(4));
}

#[test]
fn a_note_before_its_parent_is_published_only_when_it_can_apply() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(n, 3, 0, project::note_body(t, "deferred".into())));
    assert_eq!(b.state().pending_records.len(), 1);
    assert_eq!(b.state().revision(&ObjectId::from(n).to_hex()), None);
    b.apply(b.record(t, 1, 0, ticket("parent")));
    b.d.team_retry_pending_records();
    assert_eq!(b.note(t, n), "deferred");
    assert_eq!(b.state().revision(&ObjectId::from(n).to_hex()), Some(3));
    assert!(b.state().pending_records.is_empty());
}

/// T-2065: a teammate's note that ticks the last box is the same edge as
/// this board's own write, and their archive of a sub-task the same done.
#[test]
fn a_teammates_tick_and_archive_are_on_ticked_edges() {
    let mut b = Bed::new();
    b.d.board.column_mut("TODO").unwrap().settings.on_ticked = Some("REVIEW".into());
    let (t, n, story, sn) =
        (ulid::Ulid::new(), ulid::Ulid::new(), ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 1, 0, ticket("ticked")));
    b.apply(b.record(n, 1, 0, project::note_body(t, "## Summary\n- [ ] a".into())));
    b.d.ticked_turn(false);
    assert_eq!(b.d.board.ticket(t).unwrap().column, "TODO");
    b.apply(b.record(n, 2, 0, project::note_body(t, "## Summary\n- [x] a".into())));
    b.d.ticked_turn(false);
    assert_eq!(b.d.board.ticket(t).unwrap().column, "REVIEW");
    // A story that names a second ticket, which the teammate archives.
    let child = ulid::Ulid::new();
    b.apply(b.record(child, 1, 0, ticket("child")));
    let key = b.d.board.ticket(child).unwrap().short_key.clone();
    b.apply(b.record(story, 1, 0, ticket("story")));
    b.apply(b.record(sn, 1, 0, project::note_body(story, format!("## Summary\n- [ ] {key}"))));
    b.d.ticked_turn(false);
    assert_eq!(b.d.board.ticket(story).unwrap().column, "TODO");
    let SharedObject::Ticket(mut archived) = ticket("child").object else { unreachable!() };
    archived.archived = true;
    b.apply(b.record(child, 2, 0, RecordBody::new(SharedObject::Ticket(archived))));
    assert!(b.d.board.ticket(child).unwrap().is_archived());
    b.d.ticked_turn(false);
    assert_eq!(b.d.board.ticket(story).unwrap().column, "REVIEW");
}

#[test]
fn a_deferred_note_cannot_replace_a_later_tombstone() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(n, 3, 0, project::note_body(t, "deferred".into())));
    b.apply(b.record(n, 4, 0, project::note_tombstone(t)));
    b.apply(b.record(t, 1, 0, ticket("parent")));
    b.d.team_retry_pending_records();
    assert!(b.d.board.ticket(t).unwrap().notes.is_empty());
    assert_eq!(b.state().revision(&ObjectId::from(n).to_hex()), Some(4));
}

#[test]
fn rotation_keeps_historical_catchup_but_does_not_reset_revision_floors() {
    let mut b = Bed::new();
    let (t, untouched) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 3, 0, ticket("current")));
    b.d.team.state.as_mut().unwrap().add_key(1, &BoardKey::generate());
    b.restart_state();
    b.apply(b.record(t, 2, 0, ticket("old")));
    assert_eq!(b.d.board.ticket(t).unwrap().title, "current");
    b.apply(b.record(untouched, 1, 0, ticket("untouched before rotation")));
    assert_eq!(b.d.board.ticket(untouched).unwrap().title, "untouched before rotation");
    b.apply(b.record(t, 4, 1, ticket("new epoch")));
    assert_eq!(b.d.board.ticket(t).unwrap().title, "new epoch");
}

#[test]
fn pending_local_edits_keep_their_body_and_send_against_the_newer_floor() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("first")));
    b.d.board.ticket_mut(t).unwrap().title = "local".into();
    b.d.team_after_broadcast();
    let local = b.state().outbox[0].body.clone();
    b.apply(b.record(t, 3, 0, ticket("remote")));
    b.apply(b.record(t, 2, 0, ticket("older remote")));
    assert_eq!(b.d.board.ticket(t).unwrap().title, "local");
    assert_eq!(b.state().outbox[0].body, local);
    b.d.team_pump();
    let Job::Call { request: Request::Put { expected, record, object, .. }, .. } =
        b.jobs.recv_timeout(std::time::Duration::from_secs(2)).unwrap()
    else {
        panic!("expected put");
    };
    assert_eq!(expected, Some(3));
    let keys = b.d.team.device.as_ref().unwrap().keys().unwrap();
    let plain = crypto::open(
        &b.state().key(0).unwrap(),
        RecordScope { board: b.state().board_id().unwrap(), object, revision: 4 },
        &record,
        &keys.public(),
    )
    .unwrap();
    assert_eq!(serde_json::from_slice::<RecordBody>(&plain).unwrap(), local);
}

#[test]
fn local_deletion_uses_and_persists_the_tombstone_revision_without_requeueing() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 3, 0, ticket("current")));
    b.apply(b.record(n, 3, 0, project::note_body(t, "note".into())));
    b.d.board.tickets.clear();
    b.d.team_after_broadcast();
    assert_eq!(b.state().outbox.len(), 2);
    for _ in 0..2 {
        b.d.team_pump();
        let Job::Call { tag: Tag::Put(operation), request: Request::Put { expected, object, .. } } =
            b.jobs.recv_timeout(std::time::Duration::from_secs(2)).unwrap()
        else {
            panic!("expected put");
        };
        assert_eq!(expected, Some(3));
        b.d.team.inflight.remove(&Tag::Put(operation.clone()));
        b.d.team_on_put(
            &operation,
            Ok(Wire::Accepted { receipt: Receipt { object, revision: 4, seq: 10 } }),
        );
        b.d.team_after_broadcast();
    }
    assert!(b.state().outbox.is_empty());
    assert!(b.state().published.is_empty());
    b.restart_state();
    b.apply(b.record(t, 3, 0, ticket("old")));
    b.apply(b.record(n, 3, 0, project::note_body(t, "old note".into())));
    assert!(b.d.board.tickets.is_empty());
    assert!(b.state().pending_records.is_empty());
    assert_eq!(b.state().revision(&ObjectId::from(t).to_hex()), Some(4));
    assert_eq!(b.state().revision(&ObjectId::from(n).to_hex()), Some(4));
}

#[test]
fn a_late_put_receipt_cannot_lower_the_revision_or_replace_a_newer_digest() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("first")));
    b.d.board.ticket_mut(t).unwrap().title = "local".into();
    b.d.team_after_broadcast();
    b.d.team_pump();
    let Job::Call { tag: Tag::Put(operation), request: Request::Put { object, .. } } =
        b.jobs.recv_timeout(std::time::Duration::from_secs(2)).unwrap()
    else {
        panic!("expected put");
    };
    b.apply(b.record(t, 3, 0, ticket("remote")));
    let published = b.state().published.clone();
    b.d.team_on_put(
        &operation,
        Ok(Wire::Accepted { receipt: Receipt { object, revision: 2, seq: 2 } }),
    );
    assert_eq!(b.state().published, published);
    assert_eq!(b.state().revision(&object.to_hex()), Some(3));
    assert_eq!(b.d.board.ticket(t).unwrap().title, "local");
}

#[test]
fn unverifiable_records_and_mismatched_receipts_do_not_advance_the_floor() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("first")));
    let mut forged = b.record(t, 2, 0, ticket("bad"));
    forged.revision = 100;
    b.apply(forged);
    assert_eq!(b.state().revision(&ObjectId::from(t).to_hex()), Some(1));
    b.d.board.ticket_mut(t).unwrap().title = "local".into();
    b.d.team_after_broadcast();
    b.d.team_pump();
    let operation = b.state().outbox[0].operation.clone();
    for (object, revision) in [(ObjectId::from(t), 100), (ObjectId::random(), 2)] {
        b.d.team_on_put(
            &operation,
            Ok(Wire::Accepted { receipt: Receipt { object, revision, seq: 100 } }),
        );
        assert_eq!(b.state().revision(&ObjectId::from(t).to_hex()), Some(1));
        assert_eq!(b.state().outbox.len(), 1);
    }
}

#[test]
fn a_note_local_edit_survives_a_late_receipt_and_retries_above_the_floor() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 1, 0, ticket("parent")));
    b.apply(b.record(n, 1, 0, project::note_body(t, "first".into())));
    let key = b.d.board.ticket(t).unwrap().short_key.clone();
    store::save_note(&b.d.paths, &key, n, "local").unwrap();
    b.d.board.ticket_mut(t).unwrap().notes[0].rev += 1;
    b.d.team_after_broadcast();
    // Note ordering also changes the parent projection; isolate the note put.
    b.d.team.state.as_mut().unwrap().outbox.retain(|o| o.object == ObjectId::from(n).to_hex());
    b.d.team_pump();
    let Job::Call { tag: Tag::Put(operation), request: Request::Put { object, .. } } =
        b.jobs.recv_timeout(std::time::Duration::from_secs(2)).unwrap()
    else {
        panic!("expected put");
    };
    b.apply(b.record(n, 3, 0, project::note_body(t, "remote".into())));
    b.d.team.inflight.remove(&Tag::Put(operation.clone()));
    b.d.team_on_put(
        &operation,
        Ok(Wire::Accepted { receipt: Receipt { object, revision: 2, seq: 2 } }),
    );
    assert_eq!(b.note(t, n), "local");
    let retry = &b.state().outbox[0];
    assert_ne!(retry.operation, operation);
    assert_eq!(retry.expected, Some(3));
    assert_eq!(retry.body, project::note_body(t, "local".into()));
}

#[test]
fn a_note_changed_again_during_a_put_queues_its_latest_body_after_the_receipt() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 1, 0, ticket("parent")));
    b.apply(b.record(n, 1, 0, project::note_body(t, "first".into())));
    let key = b.d.board.ticket(t).unwrap().short_key.clone();
    store::save_note(&b.d.paths, &key, n, "local one").unwrap();
    b.d.board.ticket_mut(t).unwrap().notes[0].rev += 1;
    b.d.team_after_broadcast();
    b.d.team.state.as_mut().unwrap().outbox.retain(|o| o.object == ObjectId::from(n).to_hex());
    b.d.team_pump();
    let operation = b.state().outbox[0].operation.clone();
    store::save_note(&b.d.paths, &key, n, "local two").unwrap();
    b.d.board.ticket_mut(t).unwrap().notes[0].rev += 1;
    b.d.team_after_broadcast();
    assert!(b.state().outbox[0].dirty);
    b.d.team.inflight.remove(&Tag::Put(operation.clone()));
    b.d.team_on_put(
        &operation,
        Ok(Wire::Accepted { receipt: Receipt { object: ObjectId::from(n), revision: 2, seq: 2 } }),
    );
    let retry = b.state().outbox.iter().find(|o| o.object == ObjectId::from(n).to_hex()).unwrap();
    assert_eq!(retry.expected, Some(2));
    assert_eq!(retry.body, project::note_body(t, "local two".into()));
}

#[test]
fn deleting_a_note_during_its_put_sends_a_tombstone_after_the_receipt() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 1, 0, ticket("parent")));
    b.apply(b.record(n, 1, 0, project::note_body(t, "first".into())));
    let key = b.d.board.ticket(t).unwrap().short_key.clone();
    store::save_note(&b.d.paths, &key, n, "local").unwrap();
    b.d.board.ticket_mut(t).unwrap().notes[0].rev += 1;
    b.d.team_after_broadcast();
    b.d.team.state.as_mut().unwrap().outbox.retain(|o| o.object == ObjectId::from(n).to_hex());
    b.d.team_pump();
    let operation = b.state().outbox[0].operation.clone();
    b.d.board.ticket_mut(t).unwrap().notes.clear();
    b.d.team_after_broadcast();
    assert!(b.state().outbox[0].dirty);
    b.d.team.inflight.remove(&Tag::Put(operation.clone()));
    b.d.team_on_put(
        &operation,
        Ok(Wire::Accepted { receipt: Receipt { object: ObjectId::from(n), revision: 2, seq: 2 } }),
    );
    let retry = b.state().outbox.iter().find(|o| o.object == ObjectId::from(n).to_hex()).unwrap();
    assert_eq!(retry.expected, Some(2));
    assert_eq!(retry.body, project::note_tombstone(t));
}

#[test]
fn keys_unlock_a_pending_note_and_later_parent_in_one_retry() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    let note = b.record(n, 3, 0, project::note_body(t, "deferred for keys".into()));
    let parent = b.record(t, 1, 0, ticket("parent"));
    let key = b.state().key(0).unwrap();
    b.d.team.state.as_mut().unwrap().keys.clear();
    b.apply(note);
    b.apply(parent);
    assert_eq!(b.state().pending_records.len(), 2);
    // No key yet: the retry terminates with both records still pending.
    b.d.team_retry_pending_records();
    assert_eq!(b.state().pending_records.len(), 2);
    b.d.team.state.as_mut().unwrap().add_key(0, &key);
    b.d.team_retry_pending_records();
    assert!(b.state().pending_records.is_empty());
    assert_eq!(b.note(t, n), "deferred for keys");
    assert_eq!(b.d.board.ticket(t).unwrap().notes[0].rev, 1);
    assert_eq!(b.state().revision(&ObjectId::from(n).to_hex()), Some(3));
}

impl Bed {
    fn note_path(&self, ticket: ulid::Ulid, note: ulid::Ulid) -> PathBuf {
        store::note_path(&self.d.paths, &self.d.board.ticket(ticket).unwrap().short_key, note)
    }

    /// Restore only what a previous process actually persisted, not its memory.
    fn reload(&mut self) {
        self.d.team.state = TeamState::load(&self.d.paths.team_file()).unwrap();
        self.d.board = store::load(&self.d.paths).unwrap().board;
        self.d.team.note_revs.clear();
        for ticket in &self.d.board.tickets {
            for note in &ticket.notes {
                self.d.team.note_revs.insert(note.id, (note.rev, ticket.id));
            }
        }
        self.d.team.blocked_digests.clear();
        self.d.team_capture_blocked_digests();
    }
}

#[test]
fn a_failed_note_write_retains_the_exact_revision_across_paging_and_restart() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 1, 0, ticket("parent")));
    b.apply(b.record(n, 1, 0, project::note_body(t, "old body".into())));
    let before = b.d.board.ticket(t).unwrap().notes[0].rev;
    let incoming = b.record(n, 3, 0, project::note_body(t, "new body".into()));
    let blocked = b.note_path(t, n).with_extension("tmp");
    std::fs::create_dir(&blocked).unwrap();
    assert_eq!(b.d.team_receive_record(incoming.clone()), ApplyOutcome::Deferred);
    assert_eq!(b.state().revision(&ObjectId::from(n).to_hex()), Some(3));
    assert_eq!(b.state().published[&ObjectId::from(n).to_hex()].revision, 1);
    assert_eq!(b.d.board.ticket(t).unwrap().notes[0].rev, before);
    assert!(b.d.team.error.is_some());
    assert!(b.d.team_save_cursor(100));
    std::fs::remove_dir(&blocked).unwrap();
    b.reload();
    assert_eq!(b.state().cursor, 100);
    assert_eq!(b.state().pending_records.len(), 1);
    b.d.team_after_broadcast();
    assert!(!b.state().outbox.iter().any(|o| o.object == ObjectId::from(n).to_hex()));
    assert_eq!(
        b.d.team_receive_record(b.record(n, 2, 0, project::note_body(t, "older replay".into()))),
        ApplyOutcome::Rejected
    );
    assert_eq!(b.note(t, n), "old body");
    assert_eq!(b.d.team_receive_record(incoming.clone()), ApplyOutcome::Applied);
    assert_eq!(b.note(t, n), "new body");
    assert_eq!(b.d.board.ticket(t).unwrap().notes[0].rev, before + 1);
    assert!(b.state().pending_records.is_empty());
    assert_eq!(b.d.team_receive_record(incoming), ApplyOutcome::Rejected);
    assert_eq!(b.d.board.ticket(t).unwrap().notes[0].rev, before + 1);
}

#[test]
fn state_save_failure_blocks_content_and_cursor_until_the_intent_is_durable() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("old")));
    let path = b.d.paths.team_file();
    block(&path);
    let incoming = b.record(t, 3, 0, ticket("new"));
    assert_eq!(b.d.team_receive_record(incoming), ApplyOutcome::Deferred);
    assert_eq!(b.d.board.ticket(t).unwrap().title, "old");
    assert_eq!(store::load(&b.d.paths).unwrap().board.ticket(t).unwrap().title, "old");
    assert!(!b.d.team_save_cursor(50));
    assert_eq!(b.state().cursor, 0);
    assert!(b.d.team.state_dirty);
    unblock(&path);
    // Even before disk recovery, a lower record cannot displace the intent in memory.
    assert_eq!(b.d.team_receive_record(b.record(t, 2, 0, ticket("older"))), ApplyOutcome::Rejected);
    assert!(b.d.team_save_cursor(50));
    b.reload();
    b.d.team_retry_pending_records();
    assert_eq!(b.d.board.ticket(t).unwrap().title, "new");
    assert_eq!(b.state().revision(&ObjectId::from(t).to_hex()), Some(3));
    assert!(b.state().pending_records.is_empty());
}

#[test]
fn a_crash_after_content_write_recovers_from_the_saved_intent_without_double_note_revision() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 1, 0, ticket("parent")));
    b.apply(b.record(n, 1, 0, project::note_body(t, "old body".into())));
    let before = b.d.board.ticket(t).unwrap().notes[0].rev;
    b.d.team.before_record_finish = Some(|d| {
        block(&d.paths.team_file());
    });
    assert_eq!(
        b.d.team_receive_record(b.record(n, 3, 0, project::note_body(t, "new body".into()))),
        ApplyOutcome::Deferred
    );
    assert_eq!(b.note(t, n), "new body", "content reached disk before finalization failed");
    unblock(&b.d.paths.team_file());
    b.reload();
    assert_eq!(b.state().revision(&ObjectId::from(n).to_hex()), Some(3));
    assert_eq!(b.state().published[&ObjectId::from(n).to_hex()].revision, 1);
    assert_eq!(b.d.board.ticket(t).unwrap().notes[0].rev, before + 1);
    b.d.team_after_broadcast();
    assert!(!b.state().outbox.iter().any(|o| o.object == ObjectId::from(n).to_hex()));
    b.d.team_retry_pending_records();
    assert!(b.state().pending_records.is_empty());
    assert_eq!(b.state().published[&ObjectId::from(n).to_hex()].revision, 3);
    assert_eq!(b.note(t, n), "new body");
    assert_eq!(b.d.board.ticket(t).unwrap().notes[0].rev, before + 1);
}

#[test]
fn later_pages_can_supply_deferred_author_key_and_parent_after_restart() {
    let mut b = Bed::new();
    // Missing peer authority must not remove the invite-pinned owner.
    b.author = DeviceKeys::generate();
    b.d.team
        .state
        .as_mut()
        .unwrap()
        .verified_members
        .insert(b.author.id().to_hex(), contributor(&b.author, "Peer"));
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    let note = b.record(n, 3, 0, project::note_body(t, "later dependencies".into()));
    let parent = b.record(t, 1, 0, ticket("parent"));
    let key = b.state().key(0).unwrap();
    let members = b.state().verified_members.clone();
    b.d.team.state.as_mut().unwrap().keys.clear();
    b.d.team.state.as_mut().unwrap().verified_members.remove(&b.author.id().to_hex());
    assert_eq!(b.d.team_receive_record(note), ApplyOutcome::Deferred);
    assert!(b.d.team_save_cursor(10));
    b.reload();
    assert_eq!(b.state().cursor, 10);
    assert!(b.state().revision_floors.is_empty());
    b.d.team.state.as_mut().unwrap().add_key(0, &key);
    b.d.team_retry_pending_records();
    assert_eq!(b.state().pending_records.len(), 1);
    b.d.team.state.as_mut().unwrap().verified_members = members;
    b.d.team_retry_pending_records();
    assert_eq!(b.state().pending_records.len(), 1, "parent still absent");
    assert_eq!(b.state().revision(&ObjectId::from(n).to_hex()), None);
    b.apply(parent);
    b.d.team_retry_pending_records();
    assert!(b.d.team_save_cursor(20));
    assert_eq!(b.note(t, n), "later dependencies");
    assert!(b.state().pending_records.is_empty());
}

#[test]
fn columns_barred_defers_a_new_ticket_without_publishing_it() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    b.d.columns_barred = true;
    assert_eq!(
        b.d.team_receive_record(b.record(t, 3, 0, ticket("deferred"))),
        ApplyOutcome::Deferred
    );
    assert_eq!(b.state().revision(&ObjectId::from(t).to_hex()), None);
    assert!(b.d.board.tickets.is_empty());
    assert!(b.d.team_save_cursor(10));
    b.d.team.state = TeamState::load(&b.d.paths.team_file()).unwrap();
    b.d.columns_barred = false;
    b.d.team_retry_pending_records();
    assert_eq!(b.d.board.ticket(t).unwrap().title, "deferred");
    assert_eq!(b.state().published[&ObjectId::from(t).to_hex()].revision, 3);
    assert!(b.state().pending_records.is_empty());
}

#[test]
fn local_changes_made_during_a_failed_incoming_write_still_win() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("old")));
    let path = b.d.paths.team_file();
    block(&path);
    assert_eq!(
        b.d.team_receive_record(b.record(t, 3, 0, ticket("remote"))),
        ApplyOutcome::Deferred
    );
    b.d.team_after_broadcast();
    assert!(b.state().outbox.is_empty(), "unchanged old body is not republished");
    b.d.board.ticket_mut(t).unwrap().title = "local latest".into();
    b.d.team_after_broadcast();
    assert_eq!(b.state().outbox.len(), 1);
    unblock(&path);
    b.d.team_retry_pending_records();
    assert_eq!(b.d.board.ticket(t).unwrap().title, "local latest");
    assert!(b.state().pending_records.is_empty());
    assert_eq!(b.state().outbox[0].expected, Some(3));
}

#[test]
fn an_unverified_high_revision_cannot_replace_a_retained_authenticated_intent() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("old")));
    let path = b.d.paths.team_file();
    block(&path);
    let authenticated = b.record(t, 3, 0, ticket("authenticated"));
    assert_eq!(b.d.team_receive_record(authenticated.clone()), ApplyOutcome::Deferred);
    let mut unknown = b.record(t, 999, 0, ticket("untrusted"));
    unknown.record.author = DeviceKeys::generate().id();
    assert_eq!(b.d.team_receive_record(unknown), ApplyOutcome::Deferred);
    assert_eq!(b.state().revision(&ObjectId::from(t).to_hex()), Some(3));
    assert!(b
        .state()
        .pending_records
        .iter()
        .any(|p| p.matches(&authenticated) && p.publication.is_some()));
    unblock(&path);
    assert!(b.d.team_save_cursor(100));
    b.reload();
    b.d.team_retry_pending_records();
    assert_eq!(b.d.board.ticket(t).unwrap().title, "authenticated");
    assert_eq!(b.state().published[&ObjectId::from(t).to_hex()].revision, 3);
    assert_eq!(b.state().pending_records.len(), 1);
    assert!(b.state().pending_records[0].publication.is_none());
}

#[test]
fn a_later_local_note_survives_finalization_failure_and_restart() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 1, 0, ticket("parent")));
    b.apply(b.record(n, 1, 0, project::note_body(t, "original".into())));
    b.d.team.before_record_finish = Some(|d| {
        block(&d.paths.team_file());
    });
    assert_eq!(
        b.d.team_receive_record(b.record(n, 3, 0, project::note_body(t, "remote".into()))),
        ApplyOutcome::Deferred
    );
    assert!(matches!(
        b.d.write_note(t, Some(n), "later local".into(), Some(2), &Principal::Local),
        Response::NoteWritten { .. }
    ));
    assert_eq!(b.d.board.ticket(t).unwrap().notes[0].rev, 3);
    assert_eq!(b.state().pending_records[0].note_rev, Some(2));
    assert!(b.state().outbox.iter().any(|o| o.object == ObjectId::from(n).to_hex()));
    unblock(&b.d.paths.team_file());
    b.reload();
    assert!(b.state().outbox.is_empty(), "the unsaved outbox did not survive");
    b.d.team_retry_pending_records();
    assert_eq!(b.note(t, n), "later local");
    let queued = b.state().outbox.iter().find(|o| o.object == ObjectId::from(n).to_hex()).unwrap();
    assert_eq!(queued.body, project::note_body(t, "later local".into()));
    assert_eq!(queued.expected, Some(3));
    assert!(b.state().pending_records.is_empty());
}

#[test]
fn a_later_durable_ticket_revert_survives_restart_without_its_unsaved_outbox() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("original")));
    b.d.team.before_record_finish = Some(|d| {
        block(&d.paths.team_file());
    });
    assert_eq!(
        b.d.team_receive_record(b.record(t, 3, 0, ticket("remote"))),
        ApplyOutcome::Deferred
    );
    assert!(matches!(b.d.with_ticket(t, |ticket| ticket.title = "original".into()), Response::Ok));
    unblock(&b.d.paths.team_file());
    b.reload();
    assert!(b.state().outbox.is_empty());
    b.d.team_retry_pending_records();
    assert_eq!(b.d.board.ticket(t).unwrap().title, "original");
    assert_eq!(b.state().outbox[0].expected, Some(3));
    let SharedObject::Ticket(queued) = &b.state().outbox[0].body.object else {
        panic!("ticket edit")
    };
    assert_eq!(queued.title, "original");
}

fn deferred(record: StoredRecord) -> PendingRecord {
    PendingRecord::deferred(record)
}

#[test]
fn retained_capacity_preserves_records_and_cursor_then_recovers_without_eviction() {
    let mut b = Bed::new();
    let candidate = b.record(ulid::Ulid::new(), 1, 0, ticket("later page"));
    let mut unknown = candidate.clone();
    unknown.record.epoch = 1;
    b.d.team.state.as_mut().unwrap().pending_records = (0..MAX_PENDING_RECORDS)
        .map(|i| {
            let mut record = unknown.clone();
            record.object = ObjectId::from(ulid::Ulid((i + 100) as u128));
            deferred(record)
        })
        .collect();
    let retained = b.state().pending_records.clone();
    assert_eq!(b.d.team_receive_record(candidate.clone()), ApplyOutcome::Deferred);
    assert_eq!(b.state().pending_records, retained);
    assert!(b.state().revision_floors.is_empty());
    assert!(!b.d.team_save_cursor(50));
    b.reload();
    assert_eq!(b.state().cursor, 0);
    assert_eq!(b.state().pending_records, retained);
    assert!(b.d.team.error.as_ref().unwrap().contains("retained input limit"));
    // Key recovery lets signature verification reject these malformed inputs.
    let key = b.state().key(0).unwrap();
    b.d.team.state.as_mut().unwrap().add_key(1, &key);
    b.d.team_retry_pending_records();
    assert_eq!(b.state().pending_records.len(), MAX_PENDING_RECORDS - MAX_RETRY_RECORDS);
    b.d.team.retention_full = false; // a fresh fetch of the unchanged page
    assert_eq!(b.d.team_receive_record(candidate), ApplyOutcome::Applied);
    assert!(b.d.team_save_cursor(50));
    assert_eq!(b.state().cursor, 50);
}

#[test]
fn retained_bytes_are_bounded_independently_of_count() {
    let mut b = Bed::new();
    let candidate = b.record(ulid::Ulid::new(), 1, 0, ticket("candidate"));
    let mut oversized = candidate.clone();
    oversized.record.ciphertext.resize(MAX_PENDING_BYTES, 0);
    b.d.team.state.as_mut().unwrap().pending_records.push(deferred(oversized));
    assert!(!b.d.team_can_retain(&b.record(ulid::Ulid::new(), 1, 0, ticket("another")), true));
    assert_eq!(b.state().pending_records.len(), 1);
    assert!(b.d.team.retention_full);
}

#[test]
fn retry_budget_is_fixed_and_rotates_to_dependencies_beyond_the_first_batch() {
    let mut b = Bed::new();
    let id = ulid::Ulid::new();
    let candidate = b.record(id, 1, 0, ticket("unblocked"));
    let mut unknown = candidate.clone();
    unknown.record.epoch = 1;
    b.d.team.state.as_mut().unwrap().pending_records = (0..MAX_RETRY_RECORDS)
        .map(|i| {
            let mut record = unknown.clone();
            record.object = ObjectId::from(ulid::Ulid((i + 100) as u128));
            deferred(record)
        })
        .chain(std::iter::once(deferred(candidate)))
        .collect();
    b.d.team_retry_pending_records();
    assert!(b.d.board.ticket(id).is_none());
    b.d.team_retry_pending_records();
    assert_eq!(b.d.board.ticket(id).unwrap().title, "unblocked");
    assert_eq!(b.state().pending_records.len(), MAX_RETRY_RECORDS);
}

#[test]
fn reconciliation_preserves_inflight_bytes_and_dirty_followup_until_the_receipt() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 1, 0, ticket("parent")));
    b.apply(b.record(n, 1, 0, project::note_body(t, "original".into())));
    b.d.team.before_record_finish = Some(|d| {
        block(&d.paths.team_file());
    });
    assert_eq!(
        b.d.team_receive_record(b.record(n, 3, 0, project::note_body(t, "remote".into()))),
        ApplyOutcome::Deferred
    );
    unblock(&b.d.paths.team_file());
    assert!(matches!(
        b.d.write_note(t, Some(n), "local A".into(), Some(2), &Principal::Local),
        Response::NoteWritten { .. }
    ));
    b.d.team.state.as_mut().unwrap().outbox.retain(|o| o.object == ObjectId::from(n).to_hex());
    b.d.team_pump();
    let sent = b.state().outbox[0].clone();
    assert_eq!(sent.body, project::note_body(t, "local A".into()));
    assert!(matches!(
        b.d.write_note(t, Some(n), "local B".into(), Some(3), &Principal::Local),
        Response::NoteWritten { .. }
    ));
    b.d.team_retry_pending_records();
    let flight = b.state().outbox.iter().find(|o| o.operation == sent.operation).unwrap();
    assert_eq!(flight.body, sent.body);
    assert_eq!(flight.expected, sent.expected);
    assert!(flight.dirty);
    b.d.team.inflight.remove(&Tag::Put(sent.operation.clone()));
    b.d.team_on_put(
        &sent.operation,
        Ok(Wire::Accepted { receipt: Receipt { object: ObjectId::from(n), revision: 4, seq: 40 } }),
    );
    let next = b.state().outbox.iter().find(|o| o.object == ObjectId::from(n).to_hex()).unwrap();
    assert_ne!(next.operation, sent.operation);
    assert_eq!(next.expected, Some(4));
    assert_eq!(next.body, project::note_body(t, "local B".into()));
    assert_eq!(b.note(t, n), "local B");
}

#[test]
fn a_failed_ticket_write_never_persists_the_intermediate_move() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("original")));
    let blocked =
        b.d.paths
            .board_dir
            .join("board/tickets")
            .join(&b.d.board.ticket(t).unwrap().short_key)
            .join("ticket.tmp");
    std::fs::create_dir(&blocked).unwrap();
    let mut body = ticket("renamed");
    if let SharedObject::Ticket(t) = &mut body.object {
        t.column = "REVIEW".into();
    }
    assert_eq!(b.d.team_receive_record(b.record(t, 3, 0, body)), ApplyOutcome::Deferred);
    let stored = store::load(&b.d.paths).unwrap().board;
    assert_eq!(stored.ticket(t).unwrap().title, "original");
    assert_eq!(stored.ticket(t).unwrap().column, "TODO");
    std::fs::remove_dir(&blocked).unwrap();
    b.reload();
    b.d.team_retry_pending_records();
    assert_eq!(b.d.board.ticket(t).unwrap().title, "renamed");
    assert_eq!(b.d.board.ticket(t).unwrap().column, "REVIEW");
    assert!(b.state().outbox.is_empty());
}

#[test]
fn a_later_note_edit_with_a_colliding_local_revision_survives_partial_write_and_restart() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 1, 0, ticket("parent")));
    b.apply(b.record(n, 1, 0, project::note_body(t, "original".into())));
    let blocked =
        b.d.paths
            .board_dir
            .join("board/tickets")
            .join(&b.d.board.ticket(t).unwrap().short_key)
            .join("ticket.tmp");
    std::fs::create_dir(&blocked).unwrap();
    assert_eq!(
        b.d.team_receive_record(b.record(n, 3, 0, project::note_body(t, "remote".into()))),
        ApplyOutcome::Deferred
    );
    // The ticket was not saved, so the old body is back with it (T-2033).
    assert_eq!(b.note(t, n), "original");
    assert_eq!(b.d.board.ticket(t).unwrap().notes[0].rev, 1);
    std::fs::remove_dir(&blocked).unwrap();
    let state_path = b.d.paths.team_file();
    block(&state_path);
    assert!(matches!(
        b.d.write_note(t, Some(n), "later local".into(), Some(1), &Principal::Local),
        Response::NoteWritten { .. }
    ));
    assert_eq!(b.d.board.ticket(t).unwrap().notes[0].rev, 2);
    assert_eq!(b.state().pending_records[0].note_rev, Some(2));
    unblock(&state_path);
    b.reload();
    assert!(b.state().outbox.is_empty());
    b.d.team_retry_pending_records();
    assert_eq!(b.note(t, n), "later local");
    let next = b.state().outbox.iter().find(|o| o.object == ObjectId::from(n).to_hex()).unwrap();
    assert_eq!(next.body, project::note_body(t, "later local".into()));
    assert_eq!(next.expected, Some(3));
}

#[test]
fn recovery_preserves_withheld_local_notes_without_queuing_their_bodies() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 1, 0, ticket("parent")));
    b.apply(b.record(n, 1, 0, project::note_body(t, "original".into())));
    b.d.team.state.as_mut().unwrap().notes_withheld = true;
    b.d.team.before_record_finish = Some(|d| {
        block(&d.paths.team_file());
    });
    assert_eq!(
        b.d.team_receive_record(b.record(n, 3, 0, project::note_body(t, "remote".into()))),
        ApplyOutcome::Deferred
    );
    assert!(matches!(
        b.d.write_note(t, Some(n), "private local".into(), Some(2), &Principal::Local),
        Response::NoteWritten { .. }
    ));
    unblock(&b.d.paths.team_file());
    b.reload();
    b.d.team_retry_pending_records();
    assert_eq!(b.note(t, n), "private local");
    assert!(!b.state().outbox.iter().any(|o| o.object == ObjectId::from(n).to_hex()));
}

#[test]
fn unavailable_local_inspection_defers_without_overwriting_bytes_then_preserves_the_edit() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 1, 0, ticket("parent")));
    b.apply(b.record(n, 1, 0, project::note_body(t, "original".into())));
    b.d.team.before_record_finish = Some(|d| {
        block(&d.paths.team_file());
    });
    let remote = b.record(n, 3, 0, project::note_body(t, "remote".into()));
    assert_eq!(b.d.team_receive_record(remote.clone()), ApplyOutcome::Deferred);
    assert!(matches!(
        b.d.write_note(t, Some(n), "later local".into(), Some(2), &Principal::Local),
        Response::NoteWritten { .. }
    ));
    unblock(&b.d.paths.team_file());
    b.reload();
    let note_path = b.note_path(t, n);
    let unreadable = b"later local\xff";
    std::fs::write(&note_path, unreadable).unwrap();
    let retained = b.state().pending_records.clone();
    assert_eq!(b.d.team_receive_record(remote), ApplyOutcome::Deferred);
    assert_eq!(std::fs::read(&note_path).unwrap(), unreadable);
    assert_eq!(b.state().pending_records, retained);
    assert_eq!(b.state().revision(&ObjectId::from(n).to_hex()), Some(3));
    assert!(b.state().outbox.is_empty());
    assert!(b.d.team.error.as_ref().unwrap().contains("could not be inspected"));
    std::fs::write(&note_path, "later local").unwrap();
    b.d.team_retry_pending_records();
    assert_eq!(b.note(t, n), "later local");
    let queued = b.state().outbox.iter().find(|o| o.object == ObjectId::from(n).to_hex()).unwrap();
    assert_eq!(queued.body, project::note_body(t, "later local".into()));
    assert_eq!(queued.expected, Some(3));
    assert!(b.state().pending_records.is_empty());
}

/// A verified teammate the owner has since made a viewer: the relay may still
/// hold a record of theirs as an object's head.
fn downgraded(b: &mut Bed) -> DeviceKeys {
    let eve = DeviceKeys::generate();
    b.d.team.state.as_mut().unwrap().verified_members.insert(
        eve.id().to_hex(),
        VerifiedMember {
            public: eve.public(),
            display_name: "Eve".into(),
            role: Role::Viewer,
            active: true,
        },
    );
    eve
}

fn next_put(b: &Bed) -> (String, ObjectId, Option<u64>) {
    let Job::Call { tag: Tag::Put(operation), request: Request::Put { object, expected, .. } } =
        b.jobs.recv_timeout(std::time::Duration::from_secs(2)).unwrap()
    else {
        panic!("expected put");
    };
    (operation, object, expected)
}

/// T-1613: a record the relay holds at revision R that this device rejects
/// (here a downgraded writer's, then a forged signature) must not wedge the
/// object. Its content and the accepted floor stay untouched; the next honest
/// edit names R as `expected`, across a restart, and a replay of the rejected
/// record lowers nothing.
#[test]
fn a_rejected_head_record_is_skipped_by_the_next_honest_edit_without_accepting_it() {
    let mut b = Bed::new();
    let eve = downgraded(&mut b);
    let t = ulid::Ulid::new();
    let key = ObjectId::from(t).to_hex();
    b.apply(b.record(t, 1, 0, ticket("first")));
    let spoofed = b.record_by(&eve, ObjectId::from(t), 2, 0, ticket("spoofed"));
    b.apply(spoofed.clone());
    assert_eq!(b.d.board.ticket(t).unwrap().title, "first", "rejected content never applies");
    assert_eq!(b.state().revision(&key), Some(1), "the accepted floor is not raised");
    assert_eq!(b.state().cas_revision(&key), Some(2));
    // A forged signature at a later revision is rejected the same way.
    let mut forged = b.record(t, 3, 0, ticket("forged"));
    forged.record.ciphertext[0] ^= 1;
    b.apply(forged);
    assert_eq!(b.d.board.ticket(t).unwrap().title, "first");
    assert_eq!((b.state().revision(&key), b.state().cas_revision(&key)), (Some(1), Some(3)));
    // A replay of an older rejected record lowers nothing.
    b.apply(spoofed.clone());
    assert_eq!(b.state().cas_revision(&key), Some(3));
    b.restart_state();
    assert_eq!(b.state().cas_revision(&key), Some(3), "the skip survives a restart");
    assert_eq!(b.state().revision(&key), Some(1));

    b.d.board.ticket_mut(t).unwrap().title = "local".into();
    b.d.team_after_broadcast();
    b.d.team_pump();
    let (operation, object, expected) = next_put(&b);
    assert_eq!(expected, Some(3), "the honest edit names the relay's head, not its own floor");
    b.d.team_on_put(
        &operation,
        Ok(Wire::Accepted { receipt: Receipt { object, revision: 4, seq: 4 } }),
    );
    assert!(b.state().outbox.is_empty());
    assert_eq!(b.state().revision(&key), Some(4));
    assert!(b.state().rejected_heads.is_empty(), "an accepted revision past it retires the skip");
    b.apply(spoofed);
    assert_eq!(b.d.board.ticket(t).unwrap().title, "local");
    assert_eq!(b.state().revision(&key), Some(4));
}

/// Another honest writer's record past the rejected head applies as usual,
/// and its revision retires the skip.
#[test]
fn an_honest_record_past_a_rejected_head_applies_and_retires_it() {
    let mut b = Bed::new();
    let eve = downgraded(&mut b);
    let t = ulid::Ulid::new();
    let key = ObjectId::from(t).to_hex();
    b.apply(b.record(t, 1, 0, ticket("first")));
    b.apply(b.record_by(&eve, ObjectId::from(t), 2, 0, ticket("spoofed")));
    assert_eq!(b.state().cas_revision(&key), Some(2));
    b.apply(b.record(t, 3, 0, ticket("owner again")));
    assert_eq!(b.d.board.ticket(t).unwrap().title, "owner again");
    assert_eq!(b.state().revision(&key), Some(3));
    assert!(b.state().rejected_heads.is_empty());
}

fn directory(members: &[VerifiedMember]) -> RecordBody {
    RecordBody::new(SharedObject::Members(SharedMembers {
        members: members.iter().map(|m| m.shared()).collect(),
        ..Default::default()
    }))
}

/// T-1613: the owner renaming itself must not lock every member out of its
/// later directories; the directory still verifies the owner by keys and role.
#[test]
fn an_owner_rename_keeps_its_later_directories_verifiable() {
    let mut b = Bed::new();
    let owner_id = b.author.id().to_hex();
    let me = b.d.team.device.as_ref().unwrap().keys().unwrap().id().to_hex();
    let pins = |b: &Bed| b.state().verified_members.clone();
    let owner = pins(&b)[&owner_id].clone();
    let dana = pins(&b)[&me].clone();
    let members = ObjectId(MEMBERS_OBJECT);
    let renamed = VerifiedMember { display_name: "Amit R.".into(), ..owner.clone() };
    let first = b.record_by(&b.author, members, 1, 0, directory(&[owner.clone(), dana.clone()]));
    assert_eq!(b.d.team_receive_record(first), ApplyOutcome::Applied);
    let second = b.record_by(&b.author, members, 2, 0, directory(&[renamed.clone(), dana.clone()]));
    assert_eq!(b.d.team_receive_record(second), ApplyOutcome::Applied);
    assert_eq!(b.state().membership_revision, 2);
    assert_eq!(b.state().verified_members[&owner_id].display_name, "Amit R.");
    // And the one after the rename, too (the lockout's actual shape).
    let third = b.record_by(&b.author, members, 3, 0, directory(&[renamed.clone(), dana.clone()]));
    assert_eq!(b.d.team_receive_record(third), ApplyOutcome::Applied);
    // The owner's keys or role changing is still refused.
    let other = DeviceKeys::generate();
    let swapped = VerifiedMember { public: other.public(), ..renamed.clone() };
    let mut entries = directory(&[renamed.clone(), dana.clone()]);
    if let SharedObject::Members(SharedMembers { members, .. }) = &mut entries.object {
        let kex = swapped.shared().kex;
        members[0].kex = kex;
    }
    let forged_keys = b.record_by(&b.author, members, 4, 0, entries);
    assert_eq!(b.d.team_receive_record(forged_keys), ApplyOutcome::Rejected);
    let demoted = VerifiedMember { role: Role::Contributor, ..renamed.clone() };
    let fifth = b.record_by(&b.author, members, 5, 0, directory(&[demoted, dana.clone()]));
    assert_eq!(b.d.team_receive_record(fifth), ApplyOutcome::Rejected);
    assert_eq!(b.state().membership_revision, 3);
}

/// The owner's own directory carries its current name after a rename.
#[test]
fn a_renamed_owner_publishes_its_directory_under_the_new_name() {
    let mut b = Bed::new();
    let keys = b.d.team.device.as_ref().unwrap().keys().unwrap();
    let me = keys.id().to_hex();
    {
        let state = b.d.team.state.as_mut().unwrap();
        state.role = Role::Owner.word().into();
        state.content_only = false;
        state.forget_trust_for_test();
        state.pin_owner(keys.public(), "Dana".into());
    }
    b.d.team.device.as_mut().unwrap().display_name = "Dana R.".into();
    b.d.team_after_broadcast();
    assert_eq!(b.state().verified_members[&me].display_name, "Dana R.");
    let members = ObjectId(MEMBERS_OBJECT).to_hex();
    let entry = b.state().outbox.iter().find(|o| o.object == members).expect("directory queued");
    let SharedObject::Members(SharedMembers { members, .. }) = &entry.body.object else {
        panic!("directory")
    };
    assert_eq!(members.iter().find(|m| m.device == me).unwrap().display_name, "Dana R.");
}

impl Bed {
    /// A record whose plaintext is `plaintext` verbatim, sealed by the author.
    fn raw_record(&self, object: ObjectId, revision: u64, plaintext: &[u8]) -> StoredRecord {
        let scope = RecordScope { board: self.state().board_id().unwrap(), object, revision };
        StoredRecord {
            object,
            revision,
            seq: revision,
            record: crypto::seal(&self.state().key(0).unwrap(), 0, scope, &self.author, plaintext)
                .unwrap(),
        }
    }
}

/// T-1612: a newer build's record is read schema first. A kind this build
/// has never heard of, under a schema past its own, is kept for the upgrade
/// with the `team_schema` notice, never refused as unreadable: refused, it
/// would raise a rejected head and the next honest edit would skip it.
/// T-1772: what is kept is its schema, not the record, which a build that
/// reads it reads again from the relay.
#[test]
fn a_newer_schemas_unknown_kind_is_kept_for_the_upgrade_not_rejected() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    let key = ObjectId::from(t).to_hex();
    let newer = b.raw_record(
        ObjectId::from(t),
        1,
        br#"{"schema":4,"object":{"kind":"hologram","beams":3}}"#,
    );
    assert!(b.d.notices.iter().all(|n| n.kind != "team_schema"));
    assert_eq!(b.d.team_apply_record(&newer), ApplyOutcome::Newer(4));
    b.apply(newer.clone());
    assert!(b.state().pending_records.is_empty(), "not held: its schema is kept instead");
    assert_eq!(b.state().newer_skipped, BTreeSet::from([4]));
    assert!(
        b.state().rejected_heads.is_empty(),
        "no rejected head: {:?}",
        b.state().rejected_heads
    );
    assert_eq!(b.state().revision(&key), None);
    assert!(b.d.board.ticket(t).is_none());
    assert!(b.d.notices.iter().any(|n| n.kind == "team_schema"));
    assert!(b.d.team.error.is_none(), "{:?}", b.d.team.error);

    // The same unknown kind under this build's own schema is unreadable.
    let t2 = ulid::Ulid::new();
    let broken =
        b.raw_record(ObjectId::from(t2), 1, br#"{"schema":3,"object":{"kind":"hologram"}}"#);
    assert_eq!(b.d.team_apply_record(&broken), ApplyOutcome::Rejected);
    assert!(b.d.team.error.as_deref().is_some_and(|e| e.contains("not readable")));
}

/// A schema-3 kind this build reads but does not apply yet is refused
/// before any write.
#[test]
fn a_seat_plane_record_is_refused_before_any_write() {
    let mut b = Bed::new();
    let object = ObjectId::seat_presence(b.author.id());
    let body =
        RecordBody::new(SharedObject::SeatPresence(mesimon_core::team::SharedSeatPresence {
            host: b.author.id().to_hex(),
            display_name: "Studio".into(),
            at_ms: 1,
            tickets: vec![],
            overflow: false,
        }));
    let record = b.record_by(&b.author, object, 1, 0, body);
    assert_eq!(b.d.team_apply_record(&record), ApplyOutcome::Rejected);
    assert_eq!(b.state().revision(&object.to_hex()), None);
}

// ---- the seat (T-1612) -----------------------------------------------------

use crate::team::state::AwaitingRepo;
use crate::team::verify::{shared_cert, shared_revocation};
use mesimon_core::team::{
    RepoFingerprint, SharedSeatVault, BOARD_OBJECT, SEAT_CROWN_DOC_OBJECT, SEAT_VAULT_OBJECT,
};
use mesimon_team::crypto::{SeatCert, SeatKey, SeatRevocation};
use mesimon_team::wire::MemberStanding;
use std::collections::BTreeMap;

impl Bed {
    /// This computer as the board's genesis owner, signed in, the author a
    /// contributor.
    fn owner() -> Self {
        let mut b = Bed::new();
        let keys = b.local();
        let device = b.d.team.device.as_mut().unwrap();
        device.credential = Some(mesimon_team::wire::Credential::generate());
        let state = b.d.team.state.as_mut().unwrap();
        state.role = Role::Owner.word().into();
        state.content_only = false;
        state.forget_trust_for_test();
        state.pin_owner(keys.public(), "Dana".into());
        state.genesis_owner = Some(keys.id().to_hex());
        state.members = vec![Member {
            device: keys.id(),
            public: keys.public(),
            display_name: "Dana".into(),
            role: Role::Owner,
            status: MemberStatus::Active,
            proof: None,
            epochs: vec![0],
            standing: Default::default(),
            link_proof: None,
        }];
        state.save(&b.d.paths.team_file()).unwrap();
        b
    }

    fn local(&self) -> DeviceKeys {
        self.d.team.device.as_ref().unwrap().keys().unwrap()
    }

    fn board(&self) -> BoardId {
        self.state().board_id().unwrap()
    }

    fn requests(&self) -> Vec<(Tag, Request)> {
        self.jobs
            .try_iter()
            .filter_map(|job| match job {
                Job::Call { tag, request } => Some((tag, request)),
                _ => None,
            })
            .collect()
    }

    fn answer(&mut self, tag: Tag, result: Result<Wire, ErrorCode>) {
        self.d.on_team(Done { tag, result });
    }

    /// A record sealed under a key this computer may not hold yet.
    fn sealed(
        &self,
        by: &DeviceKeys,
        key: &BoardKey,
        epoch: u32,
        object: ObjectId,
        revision: u64,
        body: &RecordBody,
    ) -> StoredRecord {
        let scope = RecordScope { board: self.board(), object, revision };
        StoredRecord {
            object,
            revision,
            seq: revision,
            record: crypto::seal(key, epoch, scope, by, &serde_json::to_vec(body).unwrap())
                .unwrap(),
        }
    }
}

fn owner_pin(keys: &DeviceKeys, name: &str, active: bool) -> VerifiedMember {
    VerifiedMember { public: keys.public(), display_name: name.into(), role: Role::Owner, active }
}

fn contributor(keys: &DeviceKeys, name: &str) -> VerifiedMember {
    VerifiedMember { role: Role::Contributor, ..owner_pin(keys, name, true) }
}

fn seat_directory(
    members: &[VerifiedMember],
    certs: &[SeatCert],
    revocations: &[SeatRevocation],
) -> RecordBody {
    RecordBody::new(SharedObject::Members(SharedMembers {
        members: members.iter().map(VerifiedMember::shared).collect(),
        genesis_owner: None,
        seat_certs: certs.iter().map(shared_cert).collect(),
        revocations: revocations.iter().map(shared_revocation).collect(),
    }))
}

fn pending_row(keys: &DeviceKeys, proof: [u8; 32]) -> Member {
    Member {
        device: keys.id(),
        public: keys.public(),
        display_name: "Laptop".into(),
        role: Role::Owner,
        status: MemberStatus::Active,
        proof: None,
        epochs: Vec::new(),
        standing: MemberStanding::PendingLink,
        link_proof: Some(proof),
    }
}

/// A6: the person's confirmation is saved before the relay hears of it, so
/// a restart that forgot the code still certifies the claimer, hands it
/// every key and publishes the directory that names it. Only the claim id's
/// hash and the granter's tag ever left the granter.
#[test]
fn a_confirmed_link_is_saved_first_and_finished_after_a_restart() {
    let mut b = Bed::owner();
    let me = b.local();
    let board = b.board();
    b.d.team_grant_with(RepoFingerprint { roots: vec!["aa".into()] });
    let code = b.d.team.grant.as_ref().unwrap().code.clone();
    let mint = b.requests().into_iter().find(|(t, _)| *t == Tag::MintLink).unwrap().1;
    let Request::MintLink { claim_id_hash, granter_tag, .. } = mint else { panic!() };
    assert_eq!(claim_id_hash, code.claim_id_hash());
    assert!(code.verify_granter_tag(board, &me.public(), &granter_tag));
    assert_ne!(&claim_id_hash, code.claim_id());
    assert!(b.d.team_link_code().is_none(), "shown once the relay holds it");
    b.d.team_on_link_minted(Ok(Wire::LinkMinted { expires_at: now_secs() + 600 }));
    assert_eq!(b.d.team_link_code(), Some(code.encode()));

    let laptop = DeviceKeys::generate();
    let impostor = DeviceKeys::generate();
    let mut rows = b.state().members.clone();
    rows.push(pending_row(&laptop, code.claimer_proof(&laptop.public())));
    rows.push(pending_row(&impostor, code.claimer_proof(&laptop.public())));
    b.d.team_accept_members(rows);
    let pending = b.d.team_pending_link_rows();
    assert_eq!(pending.len(), 1, "a proof over other keys is no claim");
    assert_eq!(pending[0].sas, code.sas_code(board, &me.public(), &laptop.public()));
    let notice = b.d.notices.iter().find(|n| n.kind == "team_link").unwrap();
    assert!(notice.text.contains(&pending[0].sas));
    assert!(notice.text.contains("Confirm only if your other computer shows the same code"));
    b.requests();

    let id = laptop.id().to_hex();
    assert!(matches!(b.d.team_confirm_link(id.clone()), Response::Ok));
    let saved = TeamState::load(&b.d.paths.team_file()).unwrap().unwrap();
    assert_eq!(saved.confirmed_links.get(&id), Some(&laptop.public()));
    // The board's record, carrying the fingerprint, goes first.
    assert!(b.state().outbox.iter().any(|o| o.object == ObjectId(BOARD_OBJECT).to_hex()));
    assert!(!b.requests().iter().any(|(t, _)| matches!(t, Tag::ConfirmLink(_))));
    // It lands (A4: the confirmation waits for the record as it stands,
    // its key counter with it).
    let board_hex = ObjectId(BOARD_OBJECT).to_hex();
    let state = b.d.team.state.as_mut().unwrap();
    let at = state.outbox.iter().position(|o| o.object == board_hex).unwrap();
    let landed = state.outbox.remove(at);
    state.published.insert(
        board_hex,
        Published {
            revision: 1,
            digest: project::digest(&landed.body),
            ticket_scalars: None,
            kind: "board".into(),
            by: None,
        },
    );

    // A restart: the code and its claimers were in memory only.
    b.restart_state();
    b.d.team.grant = None;
    b.d.team.pending_links.clear();
    b.d.team.inflight.clear();
    b.d.team_drive_confirm();
    let confirm = b.requests();
    assert!(confirm.iter().any(|(t, r)| *t == Tag::ConfirmLink(id.clone())
        && matches!(r, Request::ConfirmLink { device, .. } if *device == laptop.id())));
    b.d.team.state.as_mut().unwrap().add_key(1, &BoardKey::generate());
    b.answer(Tag::ConfirmLink(id.clone()), Ok(Wire::Ok));
    let state = b.state();
    assert!(state.confirmed_links.is_empty());
    assert!(state.is_seat_owner(&laptop.id()) && state.is_attested_same_seat(&laptop.id()));
    let cert = state.seat_certs.iter().find(|c| c.subject == laptop.public()).unwrap();
    cert.verify(&me.public()).unwrap();
    assert_eq!(cert.issued_epoch, 1);
    assert_eq!(TeamState::load(&b.d.paths.team_file()).unwrap().unwrap().seat_certs.len(), 1);
    let keys: Vec<u32> = b
        .requests()
        .into_iter()
        .filter_map(|(_, r)| match r {
            Request::PutKeys { wrapped, .. } => Some(wrapped),
            _ => None,
        })
        .flatten()
        .filter(|w| w.recipient == laptop.id())
        .map(|w| w.epoch)
        .collect();
    assert_eq!(keys, vec![0, 1], "every epoch, to the new computer");
    let directory =
        b.state().outbox.iter().find(|o| o.object == ObjectId(MEMBERS_OBJECT).to_hex()).unwrap();
    let SharedObject::Members(m) = &directory.body.object else { panic!() };
    assert_eq!(m.seat_certs.len(), 1);
    assert_eq!(m.genesis_owner.as_deref(), Some(me.id().to_hex().as_str()));
    assert!(b.d.notices.iter().all(|n| n.kind != "team_link"));
}

/// A seat already full answers `SeatFull`; the claim stays and the person
/// may confirm again once a computer was released.
#[test]
fn a_full_seat_keeps_the_claim_for_a_later_confirmation() {
    let mut b = Bed::owner();
    b.d.team_grant_with(RepoFingerprint::default());
    b.d.team_on_link_minted(Ok(Wire::LinkMinted { expires_at: now_secs() + 600 }));
    let code = b.d.team.grant.as_ref().unwrap().code.clone();
    let laptop = DeviceKeys::generate();
    let mut rows = b.state().members.clone();
    rows.push(pending_row(&laptop, code.claimer_proof(&laptop.public())));
    b.d.team_accept_members(rows.clone());
    b.d.team.state.as_mut().unwrap().outbox.clear();
    let id = laptop.id().to_hex();
    assert!(matches!(b.d.team_confirm_link(id.clone()), Response::Ok));
    b.answer(Tag::ConfirmLink(id.clone()), Err(ErrorCode::SeatFull));
    assert!(b.state().confirmed_links.is_empty());
    assert!(!b.state().is_seat_owner(&laptop.id()));
    assert!(b.d.team.error.as_deref().unwrap().contains("release one"));
    b.d.team_accept_members(rows);
    assert_eq!(b.d.team_pending_link_rows().len(), 1, "the code still vouches for it");
}

/// The claimer opens nothing until the board's own record names this
/// checkout's history, and a mismatch leaves before a ticket is written.
#[test]
fn a_claimed_link_opens_nothing_until_the_board_names_this_repository() {
    let mut b = Bed::new().sharing();
    let me = b.local();
    let granter = DeviceKeys::from_seed(*b.author.seed());
    {
        let state = b.d.team.state.as_mut().unwrap();
        state.role = Role::Owner.word().into();
        state.content_only = false;
        state.verified_owner = Some(me.id().to_hex());
        state.verified_members.remove(&me.id().to_hex());
        state.awaiting_repo = Some(AwaitingRepo {
            fingerprint: RepoFingerprint { roots: vec!["aa".into()] },
            allow_empty_repo: false,
            matched: false,
        });
        state.link_sas = Some("ABC-DEF".into());
    }
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("from the other computer")));
    assert!(b.d.board.ticket(t).is_none());
    assert_eq!(b.state().pending_records.len(), 1, "kept encrypted");
    let board_record = |b: &Bed, roots: &[&str], revision| {
        b.record_by(
            &granter,
            ObjectId(BOARD_OBJECT),
            revision,
            0,
            RecordBody::new(SharedObject::Board(SharedBoard {
                title: "mesimon".into(),
                repo_fingerprint: Some(RepoFingerprint {
                    roots: roots.iter().map(|r| r.to_string()).collect(),
                }),
                ..Default::default()
            })),
        )
    };
    let wrong = board_record(&b, &["bb"], 1);
    b.apply(wrong);
    assert!(b
        .requests()
        .iter()
        .any(|(t, r)| *t == Tag::Leave && matches!(r, Request::Leave { .. })));
    assert!(b.d.board.tickets.is_empty());
    assert!(b.d.team.error.as_deref().unwrap().contains("not the board's repository"));
    let right = board_record(&b, &["cc", "aa"], 2);
    b.apply(right.clone());
    assert!(b.state().awaiting_repo.as_ref().unwrap().matched);
    assert!(b.d.board.ticket(t).is_none(), "nothing until a directory names this computer");
    let cert = SeatCert::sign(&granter, b.board(), me.public(), 0, 1);
    b.apply(b.record_by(
        &granter,
        ObjectId(MEMBERS_OBJECT),
        1,
        0,
        seat_directory(
            &[owner_pin(&granter, "Amit", true), owner_pin(&me, "Dana", true)],
            &[cert],
            &[],
        ),
    ));
    assert!(b.state().link_sas.is_none());
    assert!(b.state().is_attested_same_seat(&granter.id()));
    b.answer(Tag::Sync, Ok(Wire::Records { records: vec![right], next: 4, more: false }));
    assert!(b.state().awaiting_repo.is_none());
    let opened = b.d.board.ticket(t).unwrap();
    assert_eq!(opened.title, "from the other computer");
    assert_eq!(opened.execution_policy, ExecutionPolicy::LocalAutomation, "the person's own seat");
}

/// A teammate's owners are not the teammate's seat: their tickets stay the
/// owner's to start.
#[test]
fn a_teammates_board_never_hands_its_owners_tickets_automation() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("owner's")));
    assert!(b.state().is_seat_owner(&b.author.id()));
    assert!(!b.state().is_attested_same_seat(&b.author.id()));
    assert_eq!(b.d.board.ticket(t).unwrap().execution_policy, ExecutionPolicy::OwnerOnly);
}

/// S1: a member that was away while the seat changed gets the next key from
/// a computer it has never seen. It is kept only with a directory whose
/// chain reaches what the member trusts; a forged one changes nothing.
#[test]
fn an_offline_member_keeps_a_key_from_an_unknown_owner_only_through_the_chain() {
    let mut b = Bed::new();
    let me = b.local();
    let lost = DeviceKeys::from_seed(*b.author.seed());
    let studio = DeviceKeys::generate();
    let board = b.board();
    let k1 = BoardKey::generate();
    let contributor = contributor(&me, "Dana");
    b.d.team.state.as_mut().unwrap().members.push(Member {
        device: studio.id(),
        public: studio.public(),
        display_name: "Studio".into(),
        role: Role::Owner,
        status: MemberStatus::Active,
        proof: None,
        epochs: vec![0, 1],
        standing: Default::default(),
        link_proof: None,
    });
    let members = [owner_pin(&lost, "Amit", false), owner_pin(&studio, "Amit", true), contributor];
    let wrap = crypto::wrap(&k1, 1, board, &studio, &me.public());

    // Forged: the same members, but no certificate makes Studio an owner.
    let forged = seat_directory(&members, &[], &[]);
    b.apply(b.sealed(&studio, &k1, 1, ObjectId(MEMBERS_OBJECT), 5, &forged));
    let before = b.state().clone();
    b.d.team_on_keys(vec![wrap.clone()]);
    assert_eq!(b.state(), &before, "nothing kept, nothing changed");
    let saved = TeamState::load(&b.d.paths.team_file()).unwrap();
    assert!(saved.and_then(|s| s.key(1)).is_none());

    // Honest: Amit's lost computer certified Studio, which revoked it.
    let cert = SeatCert::sign(&lost, board, studio.public(), 0, 1);
    let revocation = SeatRevocation::sign(&studio, board, lost.id(), 1, 2).unwrap();
    let honest = seat_directory(&members, &[cert], &[revocation]);
    b.apply(b.sealed(&studio, &k1, 1, ObjectId(MEMBERS_OBJECT), 6, &honest));
    b.d.team_on_keys(vec![wrap]);
    let state = b.state();
    assert_eq!(state.key(1), Some(k1.clone()));
    assert_eq!(state.membership_revision, 6);
    let only_studio: BTreeMap<String, _> = [(studio.id().to_hex(), studio.public())].into();
    assert_eq!(state.trust_anchors, only_studio);
    assert_eq!(state.verified_owners, only_studio);
    assert!(!state.verified_members[&lost.id().to_hex()].active);
    assert!(state.revoked_devices().contains(&lost.id()));
    assert_eq!(TeamState::load(&b.d.paths.team_file()).unwrap().unwrap().key(1), Some(k1.clone()));
    // Studio's tickets apply now; the lost computer's are refused.
    let t = ulid::Ulid::new();
    b.apply(b.sealed(&studio, &k1, 1, ObjectId::from(t), 1, &ticket("after")));
    assert_eq!(b.d.board.ticket(t).unwrap().title, "after");
    let late = ulid::Ulid::new();
    b.apply(b.sealed(&lost, &k1, 1, ObjectId::from(late), 1, &ticket("stolen")));
    assert!(b.d.board.ticket(late).is_none());
}

/// A3: a rotation's key is staged until the relay accepts it; refused (a
/// sibling rotated first), it is dropped and the winner's key is pulled.
#[test]
fn a_rotation_keeps_its_key_staged_until_the_relay_accepts_it() {
    let mut b = Bed::owner();
    b.d.team_rotate();
    let (epoch, staged) = b.state().pending_board_key().unwrap();
    assert_eq!(epoch, 1);
    assert!(b.state().key(1).is_none());
    assert!(b.state().pending_seat_key().is_some_and(|(e, _)| e == 1));
    let saved = TeamState::load(&b.d.paths.team_file()).unwrap().unwrap();
    assert_eq!(saved.pending_board_key(), Some((1, staged.clone())));
    assert!(b
        .requests()
        .iter()
        .any(|(t, r)| *t == Tag::Rotate && matches!(r, Request::PutKeys { epoch: 1, .. })));
    b.answer(Tag::Rotate, Err(ErrorCode::InvalidRequest));
    assert!(b.state().pending_board_key.is_none() && b.state().pending_seat_key.is_none());
    assert!(b.state().key(1).is_none());
    assert!(b.d.team.want_keys, "the winner's key comes by MyKeys");

    b.d.team_rotate();
    let (_, staged) = b.state().pending_board_key().unwrap();
    b.answer(Tag::Rotate, Ok(Wire::Ok));
    assert_eq!(b.state().key(1), Some(staged));
    assert!(b.state().pending_board_key.is_none());
    assert!(b.state().pending_seat_key().is_some(), "the vault still owes it");

    // A sibling's key for the epoch staged here wins.
    let sibling = DeviceKeys::generate();
    b.d.team
        .state
        .as_mut()
        .unwrap()
        .verified_owners
        .insert(sibling.id().to_hex(), sibling.public());
    b.d.team_rotate();
    assert!(b.state().pending_board_key().is_some_and(|(e, _)| e == 2));
    let winner = BoardKey::generate();
    let me = b.local();
    b.d.team_on_keys(vec![crypto::wrap(&winner, 2, b.board(), &sibling, &me.public())]);
    assert_eq!(b.state().key(2), Some(winner));
    assert!(b.state().pending_board_key.is_none());
}

/// S4: a seat key missing once the read reached the relay's head is minted
/// as a candidate and put by compare-and-swap; a sibling's vault first means
/// nothing is committed here, and seat-plane edits wait for the key.
#[test]
fn a_missing_seat_key_is_healed_by_compare_and_swap_and_holds_seat_edits() {
    let mut b = Bed::owner();
    let me = b.local();
    b.d.team.state.as_mut().unwrap().outbox.clear();
    let doc = ObjectId(SEAT_CROWN_DOC_OBJECT);
    b.d.team.state.as_mut().unwrap().enqueue(
        doc,
        RecordBody::new(SharedObject::SeatCrownDoc(mesimon_core::team::SharedCrownDoc::new(
            "# Crown",
        ))),
        None,
    );
    b.d.team_pump();
    assert!(!b.requests().iter().any(|(t, _)| matches!(t, Tag::Put(_))), "held for the seat key");
    b.d.team_heal_vault();
    assert!(b.d.team.vault.is_none(), "not before the relay's head was read");
    b.d.team.head_seq = Some(b.state().cursor);
    b.d.team_heal_vault();
    let op = b.d.team.vault.as_ref().unwrap().operation.clone();
    b.answer(Tag::Vault(op), Err(ErrorCode::StaleRevision));
    assert!(b.state().seat_key(0).is_none(), "a sibling's vault came first");
    b.d.team.inflight.clear();
    b.d.team_heal_vault();
    let put = b.d.team.vault.as_ref().unwrap();
    let (op, revision) = (put.operation.clone(), put.revision);
    let minted = put.keys[&0].clone();
    b.answer(
        Tag::Vault(op),
        Ok(Wire::Accepted {
            receipt: Receipt { object: ObjectId(SEAT_VAULT_OBJECT), revision, seq: 9 },
        }),
    );
    assert_eq!(b.state().seat_key(0), Some(minted.clone()));
    b.requests();
    b.d.team.inflight.clear();
    b.d.team_pump();
    let Some((_, Request::Put { object, record, .. })) =
        b.requests().into_iter().find(|(t, _)| matches!(t, Tag::Put(_)))
    else {
        panic!("the seat edit goes once the key is in hand");
    };
    assert_eq!(object, doc);
    let scope = RecordScope { board: b.board(), object, revision: 1 };
    crypto::open(&minted.as_record_key(), scope, &record, &me.public()).unwrap();

    // A sibling's later vault naming another key for the same epoch is
    // refused (ASTRA-H, T-1627): an epoch's seat key never changes.
    let sibling = DeviceKeys::generate();
    let state = b.d.team.state.as_mut().unwrap();
    state.verified_owners.insert(sibling.id().to_hex(), sibling.public());
    state.verified_members.insert(sibling.id().to_hex(), owner_pin(&sibling, "Dana", true));
    let theirs = SeatKey::generate();
    let w = crypto::wrap_seat_key(&theirs, 0, b.board(), &sibling, &me.public());
    let vault = SharedSeatVault {
        epoch: 0,
        wraps: vec![serde_json::from_value(serde_json::to_value(&w).unwrap()).unwrap()],
    };
    let key0 = b.state().key(0).unwrap();
    let record = b.sealed(
        &sibling,
        &key0,
        0,
        ObjectId(SEAT_VAULT_OBJECT),
        revision + 1,
        &RecordBody::new(SharedObject::SeatVault(vault)),
    );
    assert_eq!(b.d.team_apply_record(&record), ApplyOutcome::Rejected);
    assert_eq!(b.state().seat_key(0), Some(minted), "the epoch's key never moves");
    assert_ne!(b.state().seat_key(0), Some(theirs));
}

/// ASTRA-H (T-1627): a seat key for an epoch a vault on the relay already
/// covers is never minted again here. A computer missing it waits for a
/// holder; the keys of a put whose answer was lost are recovered from its
/// own wrap in the vault, never replaced.
#[test]
fn an_established_seat_epoch_is_recovered_never_minted_again() {
    let mut b = Bed::owner();
    let me = b.local();
    b.d.team.head_seq = Some(b.state().cursor);
    b.d.team_heal_vault();
    let put = b.d.team.vault.as_ref().unwrap();
    let (op, revision) = (put.operation.clone(), put.revision);
    let minted = put.keys[&0].clone();
    assert_eq!(b.state().staged_seat_key(0), Some(minted.clone()), "saved before the put");
    // The relay took the put; its answer was lost.
    b.answer(Tag::Vault(op), Err(ErrorCode::Unavailable));
    assert!(b.state().seat_key(0).is_none());
    b.d.team.inflight.clear();
    b.d.team_heal_vault();
    let again = b.d.team.vault.as_ref().unwrap();
    assert_eq!(again.keys[&0], minted, "the retry carries the same key");
    b.d.team.vault = None;
    // The vault read back is this computer's own: its wrap is recovered.
    let w = crypto::wrap_seat_key(&minted, 0, b.board(), &me, &me.public());
    let vault = SharedSeatVault {
        epoch: 0,
        wraps: vec![serde_json::from_value(serde_json::to_value(&w).unwrap()).unwrap()],
    };
    let key0 = b.state().key(0).unwrap();
    let record = b.sealed(
        &me,
        &key0,
        0,
        ObjectId(SEAT_VAULT_OBJECT),
        revision,
        &RecordBody::new(SharedObject::SeatVault(vault)),
    );
    assert_eq!(b.d.team_apply_record(&record), ApplyOutcome::Applied);
    assert_eq!(b.state().seat_key(0), Some(minted));
    assert!(b.state().staged_seat_keys.is_empty());
    assert_eq!(b.state().seat_vault_epoch, Some(0));
    // The key lost here: established, so nothing is minted; a holder hands
    // it over.
    b.d.team.state.as_mut().unwrap().seat_keys.clear();
    b.d.team.inflight.clear();
    b.d.team_heal_vault();
    assert!(b.d.team.vault.is_none(), "an established epoch is never minted again");
    // And add_seat_key refuses other bytes for a held epoch.
    let state = b.d.team.state.as_mut().unwrap();
    let held = SeatKey::generate();
    assert!(state.add_seat_key(0, &held));
    assert!(!state.add_seat_key(0, &SeatKey::generate()));
    assert_eq!(state.seat_key(0), Some(held));
}

// ---- cold review of T-1617 ---------------------------------------------------

impl Bed {
    /// This computer as a claimer the granter (the author) has not confirmed.
    fn claimer() -> Self {
        let mut b = Bed::new();
        let me = b.local();
        b.d.team.device.as_mut().unwrap().credential =
            Some(mesimon_team::wire::Credential::generate());
        let state = b.d.team.state.as_mut().unwrap();
        state.role = Role::Owner.word().into();
        state.content_only = false;
        state.verified_owner = Some(me.id().to_hex());
        state.verified_members.remove(&me.id().to_hex());
        state.awaiting_repo = Some(AwaitingRepo {
            fingerprint: RepoFingerprint { roots: vec!["aa".into()] },
            allow_empty_repo: false,
            matched: true,
        });
        state.link_sas = Some("ABC-DEF".into());
        b
    }

    fn confirming_directory(&self) -> StoredRecord {
        let me = self.local();
        let cert = SeatCert::sign(&self.author, self.board(), me.public(), 0, 1);
        self.record_by(
            &self.author,
            ObjectId(MEMBERS_OBJECT),
            1,
            0,
            seat_directory(
                &[owner_pin(&self.author, "Amit", true), owner_pin(&me, "Dana", true)],
                &[cert],
                &[],
            ),
        )
    }

    fn answer_head(&mut self, seq: u64) {
        self.answer(
            Tag::Head,
            Ok(Wire::Head { head: mesimon_team::wire::Head { seq, ..Default::default() } }),
        );
    }
}

#[test]
fn quiet_link_finishes_at_an_equal_head_after_the_repository_matches() {
    let mut b = Bed::claimer().sharing();
    b.apply(b.confirming_directory());
    b.d.team.state.as_mut().unwrap().awaiting_repo.as_mut().unwrap().matched = false;
    let key = BoardKey::generate();
    let board_record = b.sealed(
        &b.author,
        &key,
        1,
        ObjectId(BOARD_OBJECT),
        1,
        &RecordBody::new(SharedObject::Board(SharedBoard {
            repo_fingerprint: Some(RepoFingerprint { roots: vec!["aa".into()] }),
            ..Default::default()
        })),
    );
    b.answer(Tag::Sync, Ok(Wire::Records { records: vec![board_record], next: 7, more: false }));
    assert!(!b.state().awaiting_repo.as_ref().unwrap().matched);
    b.d.team.state.as_mut().unwrap().add_key(1, &key);
    b.answer_head(7);
    assert!(b.state().awaiting_repo.is_none());
    b.reload();
    assert!(b.state().awaiting_repo.is_none());
    assert_eq!(b.state().cursor, 7);
}

#[test]
fn quiet_link_replays_from_zero_when_the_equal_head_retry_promotes_the_claimer() {
    let mut b = Bed::claimer().sharing();
    let directory = b.confirming_directory();
    let state = b.d.team.state.as_mut().unwrap();
    state.pending_records.push(PendingRecord::deferred(directory));
    state.cursor = 7;
    b.answer_head(7);
    assert!(b.state().link_sas.is_none());
    assert_eq!(b.state().cursor, 0);
    assert!(b.state().awaiting_repo.is_some());
    assert!(b.requests().iter().any(|(_, r)| matches!(r, Request::Sync { after: 0, .. })));
    b.answer(Tag::Sync, Ok(Wire::Records { records: Vec::new(), next: 7, more: false }));
    assert!(b.state().awaiting_repo.is_none());
}

#[test]
fn quiet_link_zero_head_keeps_a_promoted_claimer_waiting_for_replay() {
    let mut b = Bed::claimer().sharing();
    let directory = b.confirming_directory();
    let state = b.d.team.state.as_mut().unwrap();
    state.pending_records.push(PendingRecord::deferred(directory));
    state.cursor = 7;
    b.answer_head(0);
    assert!(b.state().link_sas.is_none());
    assert_eq!(b.state().cursor, 0);
    assert!(b.state().awaiting_repo.is_some());
    assert!(b.d.team.columns_head.is_none());
    assert!(b.state().outbox.is_empty());
}

#[test]
fn quiet_link_zero_length_replay_keeps_publication_closed() {
    let mut b = Bed::claimer().sharing();
    b.apply(b.confirming_directory());
    b.answer_head(7);
    assert!(b.requests().iter().any(|(_, r)| matches!(r, Request::Sync { after: 0, .. })));
    b.answer(Tag::Sync, Ok(Wire::Records { records: Vec::new(), next: 0, more: false }));
    assert!(b.d.team.columns_head.is_none());
    b.reload();
    assert_eq!(b.state().cursor, 0);
    assert!(b.state().awaiting_repo.is_some());
    assert!(b.state().outbox.is_empty());
}

/// Item 1: a claimer promoted to an owner reads the board again from its
/// first record (the relay withheld the seat plane while it was pending),
/// and a page in flight at the promotion neither moves the cursor nor
/// finishes the catch-up.
#[test]
fn a_promoted_claimer_reads_again_from_the_first_record() {
    let mut b = Bed::claimer();
    b.d.team.state.as_mut().unwrap().cursor = 7;
    b.d.team.inflight.insert(Tag::Sync);
    b.apply(b.confirming_directory());
    assert!(b.state().link_sas.is_none(), "promoted");
    assert_eq!(b.state().cursor, 0);
    assert!(b.d.team.resync);
    b.requests();
    b.answer(Tag::Sync, Ok(Wire::Records { records: Vec::new(), next: 12, more: false }));
    assert_eq!(b.state().cursor, 0, "the page in flight did not move it");
    assert_eq!(TeamState::load(&b.d.paths.team_file()).unwrap().unwrap().cursor, 0);
    assert!(b.state().awaiting_repo.is_some(), "the catch-up did not finish on that page");
    assert!(b
        .requests()
        .iter()
        .any(|(t, r)| *t == Tag::Sync && matches!(r, Request::Sync { after: 0, .. })));
    assert!(!b.d.team.resync);
}

/// Item 2: a claim no one confirms is left from the claimer, and a relay
/// that no longer holds it still lets this computer forget the board.
#[test]
fn a_wedged_claim_is_left_and_forgotten_even_when_the_relay_lost_it() {
    let mut b = Bed::claimer();
    b.state().save(&b.d.paths.team_file()).unwrap();
    b.d.team_link_notice();
    assert!(b.d.notices.iter().any(|n| n.kind == "team_link" && n.text.contains("ABC-DEF")));
    assert!(matches!(b.d.team_leave(), Response::Ok));
    assert!(b.requests().iter().any(|(t, _)| *t == Tag::Leave));
    b.answer(Tag::Leave, Err(ErrorCode::NotFound));
    assert!(b.d.team.state.is_none());
    assert!(!b.d.paths.team_file().exists());
    // A confirmed owner still cannot leave.
    let mut owner = Bed::owner();
    assert!(matches!(owner.d.team_leave(), Response::Err { .. }));
    assert!(owner.state().link_sas.is_none());
    owner.requests();
}

/// Item 3: a member away across two rotations, each by a different
/// computer, catches up to both epochs at once: the newest directory
/// commits the seat's history, and the older epoch's key, wrapped by a
/// computer revoked since, is the epoch's by the tenure that history gives
/// it. A key from no tenure is refused, and nothing asks again by itself.
#[test]
fn an_offline_member_catches_up_across_two_rotations_by_different_owners() {
    let mut b = Bed::new();
    let me = b.local();
    let a = DeviceKeys::from_seed(*b.author.seed());
    let laptop = DeviceKeys::generate();
    let desk = DeviceKeys::generate();
    let board = b.board();
    let (k1, k2) = (BoardKey::generate(), BoardKey::generate());
    let row = |keys: &DeviceKeys, name: &str, status| Member {
        device: keys.id(),
        public: keys.public(),
        display_name: name.into(),
        role: Role::Owner,
        status,
        proof: None,
        epochs: vec![0, 1, 2],
        standing: Default::default(),
        link_proof: None,
    };
    b.d.team.state.as_mut().unwrap().members.extend([
        row(&laptop, "Laptop", MemberStatus::Revoked),
        row(&desk, "Desk", MemberStatus::Active),
    ]);
    let contributor = contributor(&me, "Dana");
    let certs = [
        SeatCert::sign(&a, board, laptop.public(), 0, 1),
        SeatCert::sign(&laptop, board, desk.public(), 1, 2),
    ];
    let revocations = [
        SeatRevocation::sign(&laptop, board, a.id(), 1, 3).unwrap(),
        SeatRevocation::sign(&desk, board, laptop.id(), 2, 4).unwrap(),
    ];
    let directory = seat_directory(
        &[
            owner_pin(&a, "Amit", false),
            owner_pin(&laptop, "Amit", false),
            owner_pin(&desk, "Amit", true),
            contributor,
        ],
        &certs,
        &revocations,
    );
    b.apply(b.sealed(&desk, &k2, 2, ObjectId(MEMBERS_OBJECT), 9, &directory));
    b.d.team.want_keys = false;
    b.d.team.want_members = false;
    // A's key for epoch 1: A was revoked at 1, so no tenure covers it.
    let forged = crypto::wrap(&BoardKey::generate(), 1, board, &a, &me.public());
    b.d.team_on_keys(vec![
        forged,
        crypto::wrap(&k1, 1, board, &laptop, &me.public()),
        crypto::wrap(&k2, 2, board, &desk, &me.public()),
    ]);
    let state = b.state();
    assert_eq!(state.key(2), Some(k2.clone()));
    assert_eq!(state.key(1), Some(k1.clone()), "the revoked laptop's key for its own epoch");
    assert_eq!(state.trust_anchors.keys().collect::<Vec<_>>(), vec![&desk.id().to_hex()]);
    let tenure = state.seat_tenure[&laptop.id().to_hex()];
    assert!(tenure.covers(1) && !tenure.covers(2));
    assert!(!b.d.team.want_keys && !b.d.team.want_members, "no spin");
    // The same keys again, after a restart: the tenure was saved.
    b.restart_state();
    let mut kept = b.state().clone();
    kept.keys.remove(&1);
    b.d.team.state = Some(kept);
    b.d.team_on_keys(vec![crypto::wrap(&k1, 1, board, &laptop, &me.public())]);
    assert_eq!(b.state().key(1), Some(k1));
    // A key from a computer no chain names leaves everything as it was.
    let stranger = DeviceKeys::generate();
    let before = b.state().clone();
    b.d.team_on_keys(vec![crypto::wrap(&BoardKey::generate(), 3, board, &stranger, &me.public())]);
    assert_eq!(b.state(), &before);
    assert!(!b.d.team.want_keys);
}

/// FABLE-M7 (T-1627): a certified co-owner the relay lists as left or
/// revoked is the person's to remove: the relay's word alone signs no
/// permanent revocation and rotates nothing; the person is told. Their
/// removal then revokes, and the relay's `Revoke` is owed per device until
/// acknowledged.
#[test]
fn a_co_owner_the_relay_lists_as_left_is_noticed_and_removed_only_by_the_person() {
    let mut b = Bed::owner();
    let me = b.local();
    let board = b.board();
    let stranger = DeviceKeys::generate();
    let laptop = DeviceKeys::generate();
    {
        let state = b.d.team.state.as_mut().unwrap();
        for k in [&stranger, &laptop] {
            state.verified_owners.insert(k.id().to_hex(), k.public());
            state.verified_members.insert(k.id().to_hex(), owner_pin(k, "Amit", true));
            state.seat_certs.push(SeatCert::sign(&me, board, k.public(), 0, 1));
        }
    }
    let mut rows = b.state().members.clone();
    let row = |keys: &DeviceKeys, status| Member {
        device: keys.id(),
        public: keys.public(),
        display_name: "Amit".into(),
        role: Role::Owner,
        status,
        proof: None,
        epochs: vec![0],
        standing: Default::default(),
        link_proof: None,
    };
    rows.push(row(&stranger, MemberStatus::Left));
    rows.push(row(&laptop, MemberStatus::Active));
    b.d.team_accept_members(rows.clone());
    let state = b.state();
    assert!(state.is_seat_owner(&stranger.id()), "the relay's word revokes nothing");
    assert!(state.revocations.is_empty() && state.revocation_cutoffs.is_empty());
    assert!(!b.requests().iter().any(|(t, _)| *t == Tag::Rotate));
    assert!(b.d.notices.iter().any(|n| n.kind == "team_seat_suspect"), "the person is told");
    // The person removes it: signed, cut, and the relay's removal owed.
    let Response::Ok = b.d.team_revoke(stranger.id().to_hex()) else { panic!("removal") };
    let state = b.state();
    assert!(!state.is_seat_owner(&stranger.id()));
    let revocation = state.revocations.iter().find(|r| r.revoked == stranger.id()).unwrap();
    revocation.verify(&me.public()).unwrap();
    assert_eq!(revocation.new_epoch, 1);
    assert_eq!(state.revocation_cutoffs[&stranger.id().to_hex()], 1);
    assert!(state.owed_revokes.contains(&stranger.id().to_hex()));
    assert!(!b.d.notices.iter().any(|n| n.kind == "team_seat_suspect"));
    assert!(b.requests().iter().any(|(t, _)| *t == Tag::Revoke(stranger.id().to_hex())));
    // A second removal is never dropped behind the first: its own tag.
    let Response::Ok = b.d.team_revoke(laptop.id().to_hex()) else { panic!("removal") };
    assert!(b.requests().iter().any(|(t, _)| *t == Tag::Revoke(laptop.id().to_hex())));
    // A transient failure keeps it owed; the next pull sends it again.
    b.answer(Tag::Revoke(stranger.id().to_hex()), Err(ErrorCode::Unavailable));
    assert!(b.state().owed_revokes.contains(&stranger.id().to_hex()));
    b.restart_state();
    assert!(b.state().owed_revokes.contains(&stranger.id().to_hex()), "durable");
    b.d.team.inflight.clear();
    b.d.team_drain_revokes();
    assert!(b.requests().iter().any(|(t, _)| *t == Tag::Revoke(stranger.id().to_hex())));
    b.answer(Tag::Revoke(stranger.id().to_hex()), Ok(Wire::Ok));
    assert!(!b.state().owed_revokes.contains(&stranger.id().to_hex()), "acknowledged");
    assert!(b.d.team.rotate_after_members && b.d.team.want_members);
}

// ---- the shared plane (T-1619) ----------------------------------------------

impl Bed {
    /// Sharing enabled and the relay answering.
    fn sharing(mut self) -> Self {
        self.d.team.sharing_on = true;
        self.d.team.sync_word = "synced";
        self
    }

    fn with_writer(&mut self, keys: &DeviceKeys, role: Role) {
        let state = self.d.team.state.as_mut().unwrap();
        state.verified_members.insert(
            keys.id().to_hex(),
            VerifiedMember {
                public: keys.public(),
                display_name: "Kai".into(),
                role,
                active: true,
            },
        );
    }

    /// Another of this person's computers, certified into the seat.
    fn with_seat_mate(&mut self, keys: &DeviceKeys) {
        self.with_writer(keys, Role::Owner);
        let state = self.d.team.state.as_mut().unwrap();
        state.verified_owners.insert(keys.id().to_hex(), keys.public());
    }

    fn outbound(&self, object: ObjectId) -> Option<RecordBody> {
        let hex = object.to_hex();
        self.state().outbox.iter().find(|o| o.object == hex).map(|o| o.body.clone())
    }

    fn accept(&mut self, object: ObjectId) {
        let hex = object.to_hex();
        let entry = self.state().outbox.iter().find(|o| o.object == hex).cloned().unwrap();
        let revision = entry.expected.unwrap_or(0) + 1;
        self.d.team.inflight.insert(Tag::Put(entry.operation.clone()));
        self.d.team.inflight.remove(&Tag::Put(entry.operation.clone()));
        self.d.team_on_put(
            &entry.operation,
            Ok(Wire::Accepted { receipt: Receipt { object, revision, seq: revision } }),
        );
    }
}

/// Keys whose device id sorts below (or above) `than`'s.
fn keys_beside(than: &DeviceKeys, below: bool) -> DeviceKeys {
    loop {
        let k = DeviceKeys::generate();
        if (k.id().to_hex() < than.id().to_hex()) == below {
            return k;
        }
    }
}

fn shared_ticket(body: &RecordBody) -> SharedTicket {
    let SharedObject::Ticket(t) = &body.object else { panic!("{body:?}") };
    t.clone()
}

fn with(title: &str, edit: impl FnOnce(&mut SharedTicket)) -> RecordBody {
    let mut t = shared_ticket(&ticket(title));
    edit(&mut t);
    RecordBody::new(SharedObject::Ticket(t))
}

/// B4: a teammate's ticket, its spoofed `tainted: false` and all, is the
/// owner's to start for good; the seat's lowest owner sets the bit once, and
/// a record arriving under a queued local edit rewrites that edit too.
#[test]
fn a_teammates_record_taints_its_ticket_for_good_and_the_lowest_owner_heals_it_once() {
    let mut b = Bed::owner().sharing();
    let kai = DeviceKeys::generate();
    b.with_writer(&kai, Role::Contributor);
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&kai, ObjectId::from(t), 1, 0, ticket("kai's")));
    assert!(b.state().tainted_tickets.contains(&t));
    assert_eq!(b.d.board.ticket(t).unwrap().execution_policy, ExecutionPolicy::OwnerOnly);
    b.d.team_after_broadcast();
    let heal = b.outbound(ObjectId::from(t)).expect("the lowest owner heals the bit");
    assert!(shared_ticket(&heal).tainted);
    b.accept(ObjectId::from(t));
    b.d.team_after_broadcast();
    assert!(b.outbound(ObjectId::from(t)).is_none(), "one put, no echo");

    // Another of the person's computers: its ticket runs here, until a
    // teammate's note on it arrives while a local edit is queued.
    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    let u = ulid::Ulid::new();
    b.apply(b.record_by(&laptop, ObjectId::from(u), 1, 0, ticket("the laptop's")));
    assert_eq!(b.d.board.ticket(u).unwrap().execution_policy, ExecutionPolicy::LocalAutomation);
    b.d.board.ticket_mut(u).unwrap().title = "renamed here".into();
    b.d.team_after_broadcast();
    assert!(!shared_ticket(&b.outbound(ObjectId::from(u)).unwrap()).tainted);
    let n = ulid::Ulid::new();
    b.apply(b.record_by(&kai, ObjectId::from(n), 1, 0, project::note_body(u, "kai's note".into())));
    assert!(b.state().tainted_tickets.contains(&u));
    assert_eq!(b.d.board.ticket(u).unwrap().execution_policy, ExecutionPolicy::OwnerOnly);
    assert!(shared_ticket(&b.outbound(ObjectId::from(u)).unwrap()).tainted, "the queued edit");
    // The seat-mate's later record cannot untaint it.
    b.apply(b.record_by(&laptop, ObjectId::from(u), 2, 0, ticket("again")));
    assert_eq!(b.d.board.ticket(u).unwrap().execution_policy, ExecutionPolicy::OwnerOnly);
    b.restart_state();
    assert!(b.state().tainted_tickets.contains(&u), "persisted");
}

/// B4: only the seat's lowest owner heals; another owner and a teammate's
/// computer never put a record back for its taint bit alone.
#[test]
fn no_one_but_the_lowest_owner_echoes_a_taint_bit() {
    let mut b = Bed::owner().sharing();
    let lower = keys_beside(&b.local(), true);
    b.with_seat_mate(&lower);
    let kai = DeviceKeys::generate();
    b.with_writer(&kai, Role::Contributor);
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&kai, ObjectId::from(t), 1, 0, ticket("kai's")));
    b.d.team_after_broadcast();
    assert!(b.outbound(ObjectId::from(t)).is_none(), "not this owner's to heal");

    let mut m = Bed::new().sharing();
    let t = ulid::Ulid::new();
    m.apply(m.record(t, 1, 0, ticket("the owner's")));
    m.d.team_after_broadcast();
    assert!(m.outbound(ObjectId::from(t)).is_none(), "a member never echoes the bit");
    // Its own edit says tainted: one put.
    m.d.board.ticket_mut(t).unwrap().title = "edited".into();
    m.d.team_after_broadcast();
    assert!(shared_ticket(&m.outbound(ObjectId::from(t)).unwrap()).tainted);
}

/// A promotion carries a whole ticket, but the number is its only local change.
#[test]
fn a_pending_number_takes_the_peers_latest_ticket_before_retrying() {
    for in_flight in [false, true] {
        let mut b = Bed::owner().sharing();
        let peer = DeviceKeys::generate();
        b.with_seat_mate(&peer);
        let id = ulid::Ulid::new();
        let object = ObjectId::from(id);
        b.apply(b.record_by(&peer, object, 1, 0, ticket("before")));
        b.d.team
            .state
            .as_mut()
            .unwrap()
            .key_reservations
            .insert(id, KeyReservation { n: 7, confirmed: true });
        b.d.team_after_broadcast();
        let op = in_flight.then(|| b.put_in_flight(object));
        b.apply(b.record_by(
            &peer,
            object,
            2,
            0,
            with("renamed", |s| {
                s.column = "REVIEW".into();
                s.order = "a1".into();
                s.tags.push(mesimon_core::board::TagRef { name: "BUG".into(), group: 1 });
            }),
        ));
        if let Some(op) = op {
            b.answer(Tag::Put(op), Err(ErrorCode::StaleRevision));
        }
        b.d.team_after_broadcast();
        b.restart_state();
        let retry = shared_ticket(&b.outbound(object).unwrap());
        assert_eq!(retry.canonical_key, Some(7));
        assert_eq!((&*retry.title, &*retry.column, &*retry.order), ("renamed", "REVIEW", "a1"));
        assert_eq!(retry.tags[0].name, "BUG");
        assert_eq!(b.d.board.ticket(id).unwrap().column, "REVIEW");
    }
}

#[test]
fn a_ticket_draft_from_separately_arriving_notes_cannot_move_the_ticket_back() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    let object = ObjectId::from(t);
    let incoming = |column: &str| {
        with("from A", |s| {
            s.column = column.into();
            s.notes = vec![n];
        })
    };
    b.apply(b.record(t, 1, 0, incoming("TODO")));
    b.d.team_after_broadcast();
    let sent = b.put_in_flight(object);
    assert!(shared_ticket(&b.outbound(object).unwrap()).notes.is_empty());
    b.apply(b.record(n, 1, 0, project::note_body(t, "description".into())));
    b.apply(b.record(t, 3, 0, incoming("REVIEW")));
    // A late success for the older, incomplete projection must not requeue it.
    b.answer(
        Tag::Put(sent),
        Ok(Wire::Accepted { receipt: Receipt { object, revision: 2, seq: 2 } }),
    );
    assert_eq!(b.d.board.ticket(t).unwrap().column, "REVIEW");
    assert!(b.outbound(object).is_none());
    assert_eq!(b.note(t, n), "description");
}

#[test]
fn a_local_note_reorder_and_a_remote_column_move_both_survive() {
    let mut b = Bed::new();
    let (t, first, second) = (ulid::Ulid::new(), ulid::Ulid::new(), ulid::Ulid::new());
    let incoming = |column: &str| {
        with("from A", |s| {
            s.column = column.into();
            s.notes = vec![first, second];
        })
    };
    b.apply(b.record(t, 1, 0, incoming("TODO")));
    for n in [first, second] {
        b.apply(b.record(n, 1, 0, project::note_body(t, n.to_string())));
    }
    b.d.board.ticket_mut(t).unwrap().notes.reverse();
    b.d.team_after_broadcast();
    b.restart_state();
    b.apply(b.record(t, 2, 0, incoming("REVIEW")));
    b.d.team_after_broadcast();
    let retry = shared_ticket(&b.outbound(ObjectId::from(t)).unwrap());
    assert_eq!(retry.notes, [second, first]);
    assert_eq!(retry.column, "REVIEW");
}

#[test]
fn a_ticket_move_waits_for_its_new_column_across_pages_and_restart() {
    let mut b = Bed::new();
    let id = ulid::Ulid::new();
    b.apply(b.record(id, 1, 0, ticket("moved")));
    b.apply(b.record(id, 2, 0, with("moved", |s| s.column = "Walkthrough".into())));
    assert_eq!(b.state().revision(&ObjectId::from(id).to_hex()), Some(1));
    b.d.team_after_broadcast();
    assert!(b.outbound(ObjectId::from(id)).is_none());
    b.restart_state();
    b.apply(b.record_by(
        &b.author,
        project::columns_id(),
        1,
        0,
        RecordBody::new(SharedObject::Columns(SharedColumns {
            names: vec!["TODO".into(), "Walkthrough".into()],
            ..Default::default()
        })),
    ));
    b.d.team_retry_pending_records();
    b.d.team_after_broadcast();
    assert_eq!(b.d.board.ticket(id).unwrap().column, "Walkthrough");
    assert!(b.outbound(ObjectId::from(id)).is_none());
}

#[test]
fn missing_columns_wait_across_pages_and_fall_back_at_the_confirmed_head() {
    let mut b = Bed::new().sharing();
    let (walk, moved, created) = (ulid::Ulid::new(), ulid::Ulid::new(), ulid::Ulid::new());
    let place = |column: &str| with("ticket", |s| s.column = column.into());
    b.apply(b.record(walk, 1, 0, place("REVIEW")));
    b.apply(b.record(moved, 1, 0, place("REVIEW")));
    let head =
        |seq| Ok(Wire::Head { head: mesimon_team::wire::Head { seq, ..Default::default() } });
    b.answer(Tag::Head, head(0));
    let page = |records, next, more| Ok(Wire::Records { records, next, more });
    b.answer(
        Tag::Sync,
        page(
            vec![
                b.record(walk, 2, 0, place("Walkthrough")),
                b.record(moved, 2, 0, place("DeletedCol")),
                b.record(created, 1, 0, place("DeletedCol")),
            ],
            5,
            true,
        ),
    );
    assert_eq!(b.state().pending_records.len(), 3);

    // Restart from the saved intermediate cursor, before the next page.
    let restart = |b: &mut Bed| {
        let (jobs, rx) = channel();
        let mut fresh = TeamCtx::with_jobs(jobs);
        fresh.set_device(b.d.team.device.clone());
        fresh.sharing_on = true;
        b.d.team = fresh;
        b.jobs = rx;
        b.reload();
    };
    restart(&mut b);
    b.d.team_retry_pending();
    assert_eq!(b.state().pending_records.len(), 3);
    let columns = RecordBody::new(SharedObject::Columns(SharedColumns {
        names: vec!["TODO".into(), "Walkthrough".into()],
        ..Default::default()
    }));
    b.answer(
        Tag::Sync,
        page(vec![b.record_by(&b.author, project::columns_id(), 1, 0, columns.clone())], 6, false),
    );
    assert!(b.state().pending_records.is_empty());
    assert_eq!(b.d.board.ticket(walk).unwrap().column, "Walkthrough");
    let landing = b.d.board.landing_column().unwrap();
    for id in [moved, created] {
        assert_eq!(b.d.board.ticket(id).unwrap().column, landing);
    }

    // An unavailable Columns record still blocks fallback at the head.
    let later = ulid::Ulid::new();
    b.apply(b.record(later, 1, 0, place("REVIEW")));
    let epoch = BoardKey::generate();
    let encrypted = b.sealed(&b.author, &epoch, 1, project::columns_id(), 2, &columns);
    b.answer(
        Tag::Sync,
        page(vec![b.record(later, 2, 0, place("DeletedCol")), encrypted], 8, false),
    );
    b.answer(Tag::Head, head(8));
    assert_eq!(b.d.board.ticket(later).unwrap().column, "REVIEW");
    b.d.columns_barred = true;
    b.d.team_on_keys(vec![crypto::wrap(&epoch, 1, b.board(), &b.author, &b.local().public())]);
    assert_eq!(b.state().pending_records.len(), 1);
    b.d.columns_barred = false;
    restart(&mut b);
    b.d.team_retry_pending();
    assert_eq!(b.d.board.ticket(later).unwrap().column, "REVIEW");
    b.answer(Tag::Head, head(8));
    assert_eq!(b.d.board.ticket(later).unwrap().column, landing);
    assert!(b.state().pending_records.is_empty());
}

#[test]
fn unlocking_a_deferred_move_immediately_requeues_its_pending_number() {
    let mut b = Bed::owner().sharing();
    let peer = DeviceKeys::generate();
    b.with_seat_mate(&peer);
    let id = ulid::Ulid::new();
    let object = ObjectId::from(id);
    b.apply(b.record_by(&peer, object, 1, 0, ticket("before")));
    b.d.team
        .state
        .as_mut()
        .unwrap()
        .key_reservations
        .insert(id, KeyReservation { n: 7, confirmed: true });
    b.d.broadcast();
    let before = shared_ticket(&b.outbound(object).unwrap());
    assert_eq!((before.canonical_key, before.column.as_str()), (Some(7), "TODO"));

    let epoch = BoardKey::generate();
    b.apply(b.sealed(&peer, &epoch, 1, object, 2, &with("before", |s| s.column = "REVIEW".into())));
    assert_eq!(b.state().pending_records.len(), 1);
    b.d.team_on_keys(vec![crypto::wrap(&epoch, 1, b.board(), &peer, &b.local().public())]);
    assert!(b.state().pending_records.is_empty());
    assert_eq!(b.d.board.ticket(id).unwrap().column, "REVIEW");
    let retry = b.state().outbox.iter().find(|entry| entry.object == object.to_hex()).unwrap();
    assert_eq!(retry.expected, Some(2));
    let shared = shared_ticket(&retry.body);
    assert_eq!((shared.canonical_key, shared.column.as_str()), (Some(7), "REVIEW"));
}

/// B5: a lone owner computer numbers a ticket at once; a teammate's
/// computer gets a provisional key and its claim to a number is ignored,
/// while it echoes a number an owner published.
#[test]
fn a_lone_owner_numbers_at_once_and_a_teammates_claim_is_ignored() {
    let mut b = Bed::owner().sharing();
    b.d.board.next_key = 41;
    let id = ulid::Ulid::new();
    assert_eq!(b.d.team_mint_key(id).as_deref(), Some("T-42"));
    assert_eq!(b.state().canonical_keys.get(&id), Some(&42));
    // A teammate's ticket arrives provisional and is numbered on the tick.
    let kai = DeviceKeys::generate();
    b.with_writer(&kai, Role::Contributor);
    let t = ulid::Ulid::new();
    b.apply(b.record_by(
        &kai,
        ObjectId::from(t),
        1,
        0,
        with("kai's", |s| s.canonical_key = Some(7)),
    ));
    assert_eq!(b.d.board.ticket(t).unwrap().short_key, mesimon_core::team::provisional_key(t));
    b.d.team_keys_tick();
    assert_eq!(b.d.board.ticket(t).unwrap().short_key, "T-43", "never the teammate's 7");
    assert!(b
        .d
        .board
        .ticket_by_key(&mesimon_core::team::provisional_key(t))
        .is_some_and(|x| x.id == t));
    b.d.team_after_broadcast();
    let board = b.outbound(project::board_id()).unwrap();
    assert!(matches!(board.object, SharedObject::Board(ref s) if s.next_key == 43));

    // On a teammate's computer: provisional, the owner's number learned
    // and echoed, a teammate's own claim ignored.
    let mut m = Bed::new().sharing();
    let mine = ulid::Ulid::new();
    assert_eq!(m.d.team_mint_key(mine), Some(mesimon_core::team::provisional_key(mine)));
    let t = ulid::Ulid::new();
    m.apply(m.record(t, 1, 0, with("numbered", |s| s.canonical_key = Some(12))));
    assert_eq!(m.d.board.ticket(t).unwrap().short_key, "T-12");
    m.d.board.ticket_mut(t).unwrap().title = "edited".into();
    m.d.team_after_broadcast();
    assert_eq!(shared_ticket(&m.outbound(ObjectId::from(t)).unwrap()).canonical_key, Some(12));
}

/// A4: with two owner computers a number is reserved on the board record,
/// published on the ticket, and the ticket renamed only once the relay
/// accepts that record. The provisional key keeps resolving.
#[test]
fn two_owners_reserve_and_rename_only_on_the_accepted_ticket_record() {
    let mut b = Bed::owner().sharing();
    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    b.d.board.next_key = 9;
    b.d.team.state.as_mut().unwrap().shared_next_key = 9;
    let id = ulid::Ulid::new();
    let p = b.d.team_mint_key(id).unwrap();
    assert_eq!(p, mesimon_core::team::provisional_key(id));
    // The ticket arrives the way a local create leaves it: here, a seat-mate
    // record stands in for the composer.
    b.apply(b.record_by(&laptop, ObjectId::from(id), 1, 0, ticket("multi")));
    let t = b.d.board.ticket_mut(id).unwrap();
    t.created_by = "local".into();
    assert_eq!(t.short_key, p);
    b.d.team_keys_tick();
    assert_eq!(b.state().key_reservations.get(&id).map(|r| (r.n, r.confirmed)), Some((10, false)));
    b.d.team_after_broadcast();
    assert!(matches!(b.outbound(project::board_id()).unwrap().object,
        SharedObject::Board(ref s) if s.next_key == 10));
    assert!(b
        .outbound(ObjectId::from(id))
        .is_none_or(|o| shared_ticket(&o).canonical_key.is_none()));
    b.accept(project::board_id());
    b.d.team_after_broadcast();
    assert_eq!(shared_ticket(&b.outbound(ObjectId::from(id)).unwrap()).canonical_key, Some(10));
    b.d.team_keys_tick();
    assert_eq!(b.d.board.ticket(id).unwrap().short_key, p, "not before the ticket's receipt");
    b.accept(ObjectId::from(id));
    b.d.team_keys_tick();
    assert_eq!(b.d.board.ticket(id).unwrap().short_key, "T-10");
    assert_eq!(b.d.board.ticket_by_key(&p).map(|t| t.id), Some(id), "the alias holds");
    assert!(store::ticket_path(&b.d.paths, "T-10").exists());
}

/// A4: a number another owner published over a pending promotion wins; the
/// reserved one is left as a gap. A ticket a session ran on keeps its key.
#[test]
fn an_inbound_number_over_a_pending_promotion_wins_and_a_started_ticket_keeps_its_key() {
    let mut b = Bed::owner().sharing();
    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    let id = ulid::Ulid::new();
    b.apply(b.record_by(&laptop, ObjectId::from(id), 1, 0, ticket("contested")));
    b.d.board.ticket_mut(id).unwrap().created_by = "local".into();
    b.d.team_keys_tick();
    let reserved = b.state().key_reservations[&id].n;
    // Our promotion is queued, its board record accepted, when the
    // laptop's number lands first.
    b.d.team_after_broadcast();
    b.accept(project::board_id());
    b.d.team_after_broadcast();
    assert_eq!(
        shared_ticket(&b.outbound(ObjectId::from(id)).unwrap()).canonical_key,
        Some(reserved)
    );
    b.apply(b.record_by(
        &laptop,
        ObjectId::from(id),
        2,
        0,
        with("contested", |s| s.canonical_key = Some(reserved + 5)),
    ));
    assert!(b.state().key_reservations.is_empty(), "the reservation is a gap");
    assert_eq!(
        shared_ticket(&b.outbound(ObjectId::from(id)).unwrap()).canonical_key,
        Some(reserved + 5),
        "the queued promotion names the number that won"
    );
    b.d.team_keys_tick();
    assert_eq!(b.d.board.ticket(id).unwrap().short_key, format!("T-{}", reserved + 5));

    // A ticket with a session is never renamed, whatever number it learns.
    let u = ulid::Ulid::new();
    b.apply(b.record_by(&laptop, ObjectId::from(u), 1, 0, ticket("started")));
    let key = b.d.board.ticket(u).unwrap().short_key.clone();
    b.d.board.sessions.push(mesimon_core::board::SessionRecord::new(
        uuid::Uuid::new_v4(),
        SessionKind::Claude,
        u,
        vec!["claude".into()],
        "/tmp".into(),
        mesimon_core::board::SessionState::Sleeping,
    ));
    b.apply(b.record_by(
        &laptop,
        ObjectId::from(u),
        2,
        0,
        with("started", |s| s.canonical_key = Some(77)),
    ));
    b.d.team_keys_tick();
    assert_eq!(b.d.board.ticket(u).unwrap().short_key, key);
    assert_eq!(b.state().canonical_keys.get(&u), Some(&77), "known, and echoed");
}

/// B3: an outsider's head on a singleton is refused, and the seat's lowest
/// owner puts its own state over it at that head. A counter jump past the
/// batch is refused from an owner too.
#[test]
fn a_singleton_head_from_outside_the_seat_is_healed_by_the_lowest_owner() {
    let mut b = Bed::owner().sharing();
    let kai = DeviceKeys::generate();
    b.with_writer(&kai, Role::Contributor);
    let spoof = RecordBody::new(SharedObject::Board(SharedBoard {
        title: "mine now".into(),
        next_key: 1_000,
        ..Default::default()
    }));
    b.apply(b.record_by(&kai, project::board_id(), 5, 0, spoof));
    let hex = project::board_id().to_hex();
    assert_eq!(b.state().rejected_heads.get(&hex), Some(&5));
    b.d.team_after_broadcast();
    let healed = b.outbound(project::board_id()).expect("the owner's own record");
    assert!(matches!(healed.object, SharedObject::Board(ref s) if s.title != "mine now"));
    let hex2 = hex.clone();
    b.d.team.state.as_mut().unwrap().outbox.retain(|o| o.object == hex2);
    b.d.team_pump();
    let (_, object, expected) = next_put(&b);
    assert_eq!((object, expected), (project::board_id(), Some(5)), "at the outsider's head");

    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    b.d.team.state.as_mut().unwrap().shared_next_key = 10;
    let jump = RecordBody::new(SharedObject::Board(SharedBoard {
        title: "b".into(),
        next_key: 10 + crate::team::keys::MAX_KEY_BATCH + 1,
        ..Default::default()
    }));
    b.apply(b.record_by(&laptop, project::board_id(), 9, 0, jump));
    assert_eq!(b.state().shared_next_key, 10);
    assert_eq!(b.state().rejected_heads.get(&hex), Some(&9));
}

/// §3.4: the owner's column settings and tag vocabulary apply on a member's
/// board, and a ticket's tags arrive scrubbed and capped.
#[test]
fn column_settings_tags_and_ticket_tags_arrive_from_the_owner() {
    let mut b = Bed::new();
    let todo = b.d.board.columns[0].name.clone();
    let done = b.d.board.columns.last().unwrap().name.clone();
    let names: Vec<String> = b.d.board.columns.iter().map(|c| c.name.clone()).collect();
    let columns = RecordBody::new(SharedObject::Columns(SharedColumns {
        names,
        columns: vec![SharedColumn {
            name: todo.clone(),
            description: Some("soon\u{1b}[31m".into()),
            refuses_new: true,
            on_done: Some(done.clone()),
            on_merged: Some("NOWHERE".into()),
            requires_ticked: true,
            ..Default::default()
        }],
    }));
    b.apply(b.record_by(&b.author, project::columns_id(), 1, 0, columns));
    let s = &b.d.board.column(&todo).unwrap().settings;
    assert!(s.refuses_new && s.requires_ticked);
    assert_eq!(s.on_done.as_deref(), Some(done.as_str()));
    assert_eq!(s.on_merged, None, "a column this board lacks");
    assert!(!s.description.as_deref().unwrap().contains('\u{1b}'));
    let tags = RecordBody::new(SharedObject::Tags(SharedTags {
        tags: vec![mesimon_core::board::Tag {
            name: "SHARED".into(),
            group: 2,
            color: Some(3),
            proposal: None,
        }],
    }));
    b.apply(b.record_by(&b.author, project::tags_id(), 1, 0, tags));
    assert!(b.d.board.tags.iter().any(|t| t.name == "SHARED" && t.group == 2));
    let t = ulid::Ulid::new();
    b.apply(b.record(
        t,
        1,
        0,
        with("tagged", |s| {
            s.tags = (0..20)
                .map(|i| mesimon_core::board::TagRef { name: format!("T{i}\u{7}"), group: 1 })
                .collect()
        }),
    ));
    let tags = &b.d.board.ticket(t).unwrap().tags;
    assert_eq!(tags.len(), project::MAX_TICKET_TAGS);
    assert!(tags.iter().all(|t| !t.name.contains('\u{7}')));
    // A member's computer never writes the owner's vocabulary.
    let kai = DeviceKeys::generate();
    b.with_writer(&kai, Role::Contributor);
    let theirs = RecordBody::new(SharedObject::Tags(SharedTags::default()));
    b.apply(b.record_by(&kai, project::tags_id(), 2, 0, theirs));
    assert_eq!(b.state().rejected_heads.get(&project::tags_id().to_hex()), Some(&2));
}

#[test]
fn group_nine_refuses_entry_in_either_record_order_and_group_ten_stays_local() {
    use mesimon_core::board::{Tag, TagRef};

    for columns_first in [true, false] {
        let mut b = Bed::new();
        let column = String::from("DONE");
        let names: Vec<_> = b.d.board.columns.iter().map(|c| c.name.clone()).collect();
        let private = TagRef { name: "Private".into(), group: 10 };
        let shared = TagRef { name: "Hold".into(), group: 9 };
        b.d.board.register_tag(private.group, &private.name).unwrap();
        b.d.board.column_mut(&column).unwrap().settings.blocked_tags = vec![private.clone()];
        let columns = |blockers: Vec<TagRef>| {
            RecordBody::new(SharedObject::Columns(SharedColumns {
                names: names.clone(),
                columns: vec![SharedColumn {
                    name: column.clone(),
                    blocked_tags: blockers,
                    ..Default::default()
                }],
            }))
        };
        let tags = RecordBody::new(SharedObject::Tags(SharedTags {
            tags: vec![Tag {
                group: shared.group,
                name: shared.name.clone(),
                color: Some(3),
                proposal: None,
            }],
        }));
        let incoming = columns(vec![shared.clone(), TagRef { name: "Remote".into(), group: 10 }]);
        let rules = b.record_by(&b.author, project::columns_id(), 1, 0, incoming);
        let registry = b.record_by(&b.author, project::tags_id(), 1, 0, tags);
        if columns_first {
            assert_eq!(b.d.team_receive_record(rules), ApplyOutcome::Deferred);
            b.restart_state();
            let mut settings = b.d.board.column(&column).unwrap().settings.clone();
            assert_eq!(settings.blocked_tags, std::slice::from_ref(&private));
            settings.collapsed = true;
            assert!(matches!(
                b.d.set_column_settings(&column, settings),
                mesimon_core::command::Response::Ok
            ));
            b.apply(registry);
            b.d.team_retry_pending_records();
        } else {
            b.apply(registry);
            b.apply(rules);
        }
        let settings = &b.d.board.column(&column).unwrap().settings;
        assert_eq!(settings.blocked_tags, [private.clone(), shared.clone()]);
        assert_eq!(settings.collapsed, columns_first);
        assert!(b.state().pending_records.is_empty());
        let ticket = ulid::Ulid::new();
        let card = with("Needs verification", |t| t.tags.push(shared.clone()));
        b.apply(b.record(ticket, 1, 0, card));
        let move_to_done = |b: &mut Bed| b.d.move_ticket(ticket, column.clone(), None);
        assert!(matches!(move_to_done(&mut b), mesimon_core::command::Response::Err { message }
            if message.contains("DONE") && message.contains(&shared.name)));
        assert_eq!(b.d.board.ticket(ticket).unwrap().column, "TODO");

        let reset =
            RecordBody::new(SharedObject::Columns(SharedColumns { names, columns: vec![] }));
        b.apply(b.record_by(&b.author, project::columns_id(), 2, 0, reset));
        assert_eq!(b.d.board.column(&column).unwrap().settings.blocked_tags, [private]);
        assert!(matches!(move_to_done(&mut b), mesimon_core::command::Response::Ok));
    }
}

/// B6 + A4: an attachment goes as chunks, all accepted before the note that
/// names them; the receiver keeps the file only from the note's author and
/// only whole.
#[test]
fn an_attachment_goes_as_chunks_before_its_note_and_arrives_verified() {
    use mesimon_core::attachment::{Attachment, FileType, Kind};
    use mesimon_core::team::ATTACHMENT_CHUNK_BYTES;
    let mut b = Bed::owner().sharing();
    b.d.team.caps = Some(seat::Capabilities { frame_safe_sync: true, ..Default::default() });
    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&laptop, ObjectId::from(t), 1, 0, ticket("with a file")));
    let key = b.d.board.ticket(t).unwrap().short_key.clone();
    let bytes: Vec<u8> = (0..ATTACHMENT_CHUNK_BYTES * 5 + 7).map(|i| (i % 249) as u8).collect();
    let meta = Attachment {
        id: ulid::Ulid::new(),
        kind: Kind::File { name: "dump.bin".into(), mime_type: FileType::Unknown },
        bytes: bytes.len(),
        width: 0,
        height: 0,
    };
    crate::attachments::save(&b.d.paths, &key, &meta, &bytes).unwrap();
    let note = ulid::Ulid::new();
    let text = format!("the dump: [dump.bin](mesimon-attachment:{})", meta.id);
    store::save_note(&b.d.paths, &key, note, &text).unwrap();
    b.d.board.ticket_mut(t).unwrap().notes.push(NoteMeta {
        id: note,
        name: "the dump".into(),
        rev: 1,
        created_at: "@1".into(),
        created_by: "local".into(),
        edited_at: "@1".into(),
        edited_by: "local".into(),
        helper: None,
        artifact: None,
    });
    let m = attachment_sync::manifest(&meta, &bytes);
    let named = attachment_sync::read_manifest(&m).unwrap();
    let me = b.local().id();
    let chunks: Vec<ObjectId> =
        (0..m.chunks).map(|i| attachment_sync::chunk_object(me, &named.sha256, i)).collect();
    assert_eq!(chunks.len(), 6);
    let mut accepted = 0;
    loop {
        b.d.team_after_broadcast();
        let queued: Vec<ObjectId> =
            chunks.iter().copied().filter(|c| b.outbound(*c).is_some()).collect();
        assert!(queued.len() <= CHUNK_WINDOW);
        if accepted < chunks.len() {
            assert!(b.outbound(ObjectId::from(note)).is_none(), "the note waits for its chunks");
        }
        let Some(next) = queued.first().copied() else { break };
        b.accept(next);
        accepted += 1;
    }
    assert_eq!(accepted, chunks.len());
    let sent = b.outbound(ObjectId::from(note)).expect("the note, after every chunk");
    let SharedObject::Note(sent) = sent.object else { panic!() };
    assert_eq!(sent.attachments, vec![m.clone()]);
    assert!(b.d.team.upload.is_none(), "the file read for the chunks is let go");

    // The receiver: a member's computer, the note's author the owner.
    let mut r = Bed::new();
    let rt = ulid::Ulid::new();
    r.apply(r.record(rt, 1, 0, ticket("receiving")));
    let rkey = r.d.board.ticket(rt).unwrap().short_key.clone();
    let author = r.author.id();
    let rnamed = attachment_sync::read_manifest(&m).unwrap();
    // A squatter's chunk at the author's id first: not taken.
    let squatter = DeviceKeys::generate();
    r.with_writer(&squatter, Role::Contributor);
    let first = attachment_sync::chunk_object(author, &rnamed.sha256, 0);
    r.apply(r.record_by(&squatter, first, 1, 0, attachment_sync::chunk_body(&m, &bytes, 0)));
    let n = ulid::Ulid::new();
    r.apply(r.record(n, 1, 0, project::note_body_with(rt, text.clone(), vec![m.clone()])));
    let kept = crate::attachments::directory(&r.d.paths, &rkey).join(format!("{}.json", meta.id));
    for i in 1..m.chunks {
        let id = attachment_sync::chunk_object(author, &rnamed.sha256, i);
        r.apply(r.record_by(&r.author, id, 1, 0, attachment_sync::chunk_body(&m, &bytes, i)));
    }
    assert!(!kept.exists(), "a chunk from another author never completes the file");
    assert_eq!(r.state().awaiting_attachments.len(), 1);
    // The relay holds the squatter's; an owner's overwrite at revision 2.
    r.apply(r.record_by(&r.author, first, 2, 0, attachment_sync::chunk_body(&m, &bytes, 0)));
    assert!(kept.exists());
    let (_, back) = crate::attachments::read(&r.d.paths, &rkey, meta.id).unwrap();
    assert_eq!(back, bytes);
    assert!(r.state().awaiting_attachments.is_empty());
}

/// A4: a seat-mate's counter reaching a number this computer reserved moves
/// the reservation on, though this computer's own board record is queued
/// (which holds the record's content back): else both would confirm it.
#[test]
fn a_seat_mates_counter_moves_a_reservation_under_a_queued_board_record() {
    let mut b = Bed::owner().sharing();
    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    let id = ulid::Ulid::new();
    b.apply(b.record_by(&laptop, ObjectId::from(id), 1, 0, ticket("ours")));
    b.d.board.ticket_mut(id).unwrap().created_by = "local".into();
    b.d.team_keys_tick();
    b.d.team_after_broadcast();
    let reserved = b.state().key_reservations[&id].n;
    assert!(b.outbound(project::board_id()).is_some(), "our board record is queued");
    let theirs = RecordBody::new(SharedObject::Board(SharedBoard {
        title: "b".into(),
        next_key: reserved,
        ..Default::default()
    }));
    b.apply(b.record_by(&laptop, project::board_id(), 1, 0, theirs));
    let moved = b.state().key_reservations[&id];
    assert!(moved.n > reserved && !moved.confirmed, "{moved:?}");
    b.d.team_after_broadcast();
    assert!(matches!(b.outbound(project::board_id()).unwrap().object,
        SharedObject::Board(ref s) if s.next_key == moved.n));
}

/// A ticket on the board with one note, made here.
fn local_note(b: &mut Bed, laptop: &DeviceKeys, text: &str) -> (ulid::Ulid, ulid::Ulid) {
    let t = ulid::Ulid::new();
    b.apply(b.record_by(laptop, ObjectId::from(t), 1, 0, ticket("noted")));
    let key = b.d.board.ticket(t).unwrap().short_key.clone();
    let note = ulid::Ulid::new();
    store::save_note(&b.d.paths, &key, note, text).unwrap();
    b.d.board.ticket_mut(t).unwrap().notes.push(NoteMeta {
        id: note,
        name: "n".into(),
        rev: 1,
        created_at: "@1".into(),
        created_by: "local".into(),
        edited_at: "@1".into(),
        edited_by: "local".into(),
        helper: None,
        artifact: None,
    });
    (t, note)
}

/// Review of T-1619: a chunk the relay refuses is not asked again; its note
/// goes without it and the refusal is said once.
#[test]
fn a_refused_attachment_chunk_lets_its_note_go_without_it() {
    use mesimon_core::attachment::{Attachment, FileType, Kind};
    let mut b = Bed::owner().sharing();
    b.d.team.caps = Some(seat::Capabilities { frame_safe_sync: true, ..Default::default() });
    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    let id = ulid::Ulid::new();
    let (t, note) = local_note(&mut b, &laptop, &format!("[f](mesimon-attachment:{id})"));
    let key = b.d.board.ticket(t).unwrap().short_key.clone();
    let bytes = vec![5u8; 1000];
    let meta = Attachment {
        id,
        kind: Kind::File { name: "f.bin".into(), mime_type: FileType::Unknown },
        bytes: bytes.len(),
        width: 0,
        height: 0,
    };
    crate::attachments::save(&b.d.paths, &key, &meta, &bytes).unwrap();
    b.d.team_after_broadcast();
    let m = attachment_sync::manifest(&meta, &bytes);
    let chunk = attachment_sync::chunk_object(
        b.local().id(),
        &attachment_sync::read_manifest(&m).unwrap().sha256,
        0,
    );
    let entry = b.state().outbox.iter().find(|o| o.object == chunk.to_hex()).cloned().unwrap();
    assert!(b.outbound(ObjectId::from(note)).is_none());
    b.d.team_on_put(&entry.operation, Err(ErrorCode::Denied));
    assert!(b.d.team.error.as_deref().is_some_and(|e| e.contains("attachment")));
    let SharedObject::Note(sent) = b.outbound(ObjectId::from(note)).unwrap().object else {
        panic!()
    };
    assert!(sent.attachments.is_empty(), "the note goes without it");
    b.d.team_after_broadcast();
    assert!(b.outbound(chunk).is_none(), "never asked again");
}

/// Review of T-1619: a start never runs under a provisional key a number
/// was learned for a moment ago; an adoption or an attach is refused on one.
#[test]
fn a_start_runs_under_a_number_learned_just_before_and_a_session_never_pins_a_provisional_key() {
    let mut b = Bed::owner().sharing();
    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&laptop, ObjectId::from(t), 1, 0, ticket("waiting")));
    let p = mesimon_core::team::provisional_key(t);
    assert_eq!(b.d.board.ticket(t).unwrap().short_key, p);
    assert!(b.d.team_key_refusal(t).is_some(), "no session on a provisional key");
    assert!(b.d.team_mints_provisional());
    // A number lands; the rename is owed to the next tick, and the gate
    // runs it before letting the start by.
    b.apply(b.record_by(
        &laptop,
        ObjectId::from(t),
        2,
        0,
        with("waiting", |s| s.canonical_key = Some(31)),
    ));
    assert!(b.d.team.rekey_owed);
    let gate = b.d.team_start_gate(
        t,
        &None,
        SessionKind::Bash,
        false,
        &None,
        SpawnSource::Ordinary,
        false,
    );
    assert!(gate.is_none(), "{gate:?}");
    assert_eq!(b.d.board.ticket(t).unwrap().short_key, "T-31");
    assert!(b.d.team_key_refusal(t).is_none());
    // A start waiting on a number is provisioning, for the phone as well.
    let u = ulid::Ulid::new();
    b.apply(b.record_by(&laptop, ObjectId::from(u), 1, 0, ticket("later")));
    let gate = b.d.team_start_gate(
        u,
        &None,
        SessionKind::Claude,
        false,
        &None,
        SpawnSource::Ordinary,
        false,
    );
    assert!(matches!(gate, Some(Response::Provisioning)), "{gate:?}");
    assert!(b.d.team_key_spawn_pending(u, true));
    // Offline, no owner computer can number it: refused in the brief's words.
    b.d.team.sync_word = "offline";
    let v = ulid::Ulid::new();
    b.apply(b.record_by(&laptop, ObjectId::from(v), 1, 0, ticket("offline")));
    let gate = b.d.team_start_gate(
        v,
        &None,
        SessionKind::Bash,
        false,
        &None,
        SpawnSource::Ordinary,
        false,
    );
    assert!(matches!(gate, Some(Response::Err { ref message }) if message == KEY_GATE), "{gate:?}");
}

/// Review of T-1619: sharing a board numbers its tickets before anything
/// goes out, its counter from the board's own (past deleted tickets), and a
/// deleted ticket's tombstone carries its number to the members.
#[test]
fn sharing_numbers_the_board_first_and_a_tombstone_carries_its_number() {
    let mut b = Bed::owner().sharing();
    b.d.team.state = None;
    for title in ["one", "two"] {
        let id = ulid::Ulid::new();
        b.d.board.next_key += 1;
        let mut t = b.d.board.tickets.first().cloned().unwrap_or_else(|| {
            let mut x = Bed::new();
            let id = ulid::Ulid::new();
            x.apply(x.record(id, 1, 0, ticket("template")));
            x.d.board.ticket(id).unwrap().clone()
        });
        t.id = id;
        t.title = title.into();
        t.short_key = format!("T-{}", b.d.board.next_key);
        t.notes.clear();
        b.d.board.tickets.push(t);
    }
    b.d.board.next_key = 9; // two more were made and deleted
    let board = BoardId::random();
    b.d.team_on_shared(board);
    let state = b.state();
    assert_eq!(state.shared_next_key, 9);
    let keys: Vec<u64> = b.d.board.tickets.iter().map(|t| state.canonical_keys[&t.id]).collect();
    assert_eq!(keys, vec![1, 2]);
    let first = b.d.board.tickets[0].id;
    assert_eq!(shared_ticket(&b.outbound(ObjectId::from(first)).unwrap()).canonical_key, Some(1));
    assert!(matches!(b.outbound(project::board_id()).unwrap().object,
        SharedObject::Board(ref s) if s.next_key == 9));
    assert_eq!(b.d.team_mint_key(ulid::Ulid::new()).as_deref(), Some("T-10"));
    // Deleted: the tombstone names its number.
    let gone = ObjectId::from(first);
    b.accept(gone);
    b.d.board.tickets.retain(|t| t.id != first);
    b.d.team_after_broadcast();
    let stone = shared_ticket(&b.outbound(gone).unwrap());
    assert!(stone.deleted && stone.canonical_key == Some(1));

    // A member whose counter is behind passes it on a tombstone.
    let mut m = Bed::new();
    let late = ulid::Ulid::new();
    m.apply(m.record(
        late,
        1,
        0,
        with("gone", |s| {
            s.deleted = true;
            s.canonical_key = Some(40)
        }),
    ));
    assert_eq!(m.state().shared_next_key, 40);
}

/// Review of T-1619: an owner clearing a column's last shared setting
/// clears it here (the record lists every column's settings from schema 3).
#[test]
fn a_column_left_out_of_a_schema_3_record_has_its_defaults_again() {
    let mut b = Bed::new();
    let todo = b.d.board.columns[0].name.clone();
    let names: Vec<String> = b.d.board.columns.iter().map(|c| c.name.clone()).collect();
    let set = RecordBody::new(SharedObject::Columns(SharedColumns {
        names: names.clone(),
        columns: vec![SharedColumn {
            name: todo.clone(),
            requires_ticked: true,
            arrives_env: Some("  prod\n  eu ".into()),
            ..Default::default()
        }],
    }));
    b.apply(b.record_by(&b.author, project::columns_id(), 1, 0, set));
    let s = &b.d.board.column(&todo).unwrap().settings;
    assert!(s.requires_ticked);
    assert_eq!(s.arrives_env.as_deref(), Some("prod eu"), "one line, as the forge spells it");
    let cleared = RecordBody::new(SharedObject::Columns(SharedColumns { names, columns: vec![] }));
    b.apply(b.record_by(&b.author, project::columns_id(), 2, 0, cleared));
    let s = &b.d.board.column(&todo).unwrap().settings;
    assert!(!s.requires_ticked && s.arrives_env.is_none());
}

/// Review of T-1619: a note record cannot move a note to another ticket,
/// and the saved taint is the ticket's again after a restart whatever its
/// file says.
#[test]
fn a_note_stays_on_its_ticket_and_a_saved_taint_wins_over_the_ticket_file() {
    let mut b = Bed::owner().sharing();
    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    let (t, note) = local_note(&mut b, &laptop, "mine");
    let other = ulid::Ulid::new();
    b.apply(b.record_by(&laptop, ObjectId::from(other), 1, 0, ticket("other")));
    let key = b.d.board.ticket(t).unwrap().short_key.clone();
    b.apply(b.record_by(
        &laptop,
        ObjectId::from(note),
        1,
        0,
        project::note_body(other, "taken".into()),
    ));
    assert!(b.d.board.ticket(t).unwrap().notes.iter().any(|n| n.id == note));
    assert!(b.d.board.ticket(other).unwrap().notes.is_empty());
    assert_eq!(store::read_note(&b.d.paths, &key, note).unwrap(), "mine");
    // The ticket the note was carried to is tainted for it (FABLE-M3,
    // T-1627), and the note stays the first ticket's after both are gone.
    assert!(b.state().tainted_tickets.contains(&other));
    assert_eq!(b.state().note_tickets.get(&note), Some(&t));
    b.d.board.tickets.retain(|x| x.id != t);
    let r = b.record_by(&laptop, ObjectId::from(note), 2, 0, project::note_body(other, "x".into()));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Rejected, "a deleted note moves nowhere");

    // The ticket file says otherwise: the saved taint wins.
    b.d.board.ticket_mut(other).unwrap().execution_policy = ExecutionPolicy::LocalAutomation;
    b.d.team_reconcile_taint();
    assert_eq!(b.d.board.ticket(other).unwrap().execution_policy, ExecutionPolicy::OwnerOnly);
    let saved = store::load(&b.d.paths).unwrap().board;
    assert_eq!(saved.ticket(other).unwrap().execution_policy, ExecutionPolicy::OwnerOnly);
}

// ---- the seat plane (T-1612 D2) ----------------------------------------------

use mesimon_core::team::{
    SharedCrownDoc, SharedSeatHands, SharedSeatPresence, SharedSeatRun, SEAT_CONTROL_OBJECT,
};

impl Bed {
    /// This computer and a sibling of its seat, both holding the seat key,
    /// on a relay that serves the seat plane.
    fn seat_pair() -> (Self, DeviceKeys, SeatKey) {
        let mut b = Bed::owner().sharing();
        b.d.team.caps =
            Some(seat::Capabilities { frame_safe_sync: true, seat_plane: true, link_v2: true });
        let mate = DeviceKeys::generate();
        b.with_seat_mate(&mate);
        let seat = SeatKey::generate();
        b.d.team.state.as_mut().unwrap().add_seat_key(0, &seat);
        (b, mate, seat)
    }

    fn seat_record(
        &self,
        by: &DeviceKeys,
        seat: &SeatKey,
        object: ObjectId,
        revision: u64,
        object_body: SharedObject,
    ) -> StoredRecord {
        self.sealed(by, &seat.as_record_key(), 0, object, revision, &RecordBody::new(object_body))
    }

    fn presence(
        &self,
        by: &DeviceKeys,
        seat: &SeatKey,
        revision: u64,
        at_ms: u64,
        tickets: Vec<SharedSeatRun>,
    ) -> StoredRecord {
        let p = SharedSeatPresence {
            host: by.id().to_hex(),
            display_name: "Studio".into(),
            at_ms,
            tickets,
            overflow: false,
        };
        self.seat_record(
            by,
            seat,
            ObjectId::seat_presence(by.id()),
            revision,
            SharedObject::SeatPresence(p),
        )
    }
}

fn held(ticket: ulid::Ulid) -> SharedSeatRun {
    SharedSeatRun {
        ticket,
        state: "working".into(),
        has_session: true,
        has_worktree: false,
        since_ms: 1,
    }
}

/// S2: a sibling that holds a ticket keeps it with its lid closed: a stale
/// presence still refuses a start here, for the crown and for a person,
/// naming the computer asleep, until a newer presence lets the ticket go.
/// The person's takeover alone starts past it.
#[test]
fn a_ticket_a_sibling_holds_stays_its_own_asleep_until_released() {
    let (mut b, studio, seat) = Bed::seat_pair();
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("on the studio")));
    let long_ago = crate::team::seat_plane::now_ms() - 10 * 60_000;
    let r = b.presence(&studio, &seat, 1, long_ago, vec![held(t)]);
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    let (host, awake) = b.d.seat_remote_owner(t).unwrap();
    assert_eq!((host.as_str(), awake), ("Studio", false), "quiet past 90 s: asleep, still held");
    let Some(words) = b.d.seat_start_refusal(t) else { panic!("held") };
    assert!(words.contains("held on Studio (asleep)") && !words.contains("over"), "{words}");
    let runs = b.d.team_info().board.unwrap().remote_runs;
    assert_eq!(runs.len(), 1);
    assert_eq!((runs[0].ticket.as_str(), runs[0].awake), (t.to_string().as_str(), false));
    // The state is durable: a restart keeps the sibling's hold.
    b.d.team_save();
    let reloaded = TeamState::load(&b.d.paths.team_file()).unwrap().unwrap();
    assert!(reloaded.seat_presence.contains_key(&studio.id().to_hex()));
    // The person confirms a takeover: that start is not refused.
    b.d.seat_arm_takeover(Some(t));
    assert!(b.d.seat_start_refusal(t).is_none());
    b.d.seat_arm_takeover(None);
    // A newer presence without the ticket releases it.
    let now = crate::team::seat_plane::now_ms();
    let r = b.presence(&studio, &seat, 2, now, vec![]);
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    assert!(b.d.seat_start_refusal(t).is_none());
    // A computer that leaves the seat holds nothing.
    let r = b.presence(&studio, &seat, 3, now, vec![held(t)]);
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    assert!(b.d.seat_remote_owner(t).unwrap().1, "awake now");
    b.d.team.state.as_mut().unwrap().verified_owners.remove(&studio.id().to_hex());
    assert!(b.d.seat_start_refusal(t).is_none());
}

/// A sibling can acquire the seat after the local crown's wake has queued.
#[test]
fn a_remote_claim_refuses_a_parked_takeover_at_admission_and_replay() {
    let (mut b, studio, seat) = Bed::seat_pair();
    let worker = ulid::Ulid::new();
    let crown = ulid::Ulid::new();
    for (ticket_id, name) in [(worker, "worker"), (crown, "crown")] {
        b.apply(b.record_by(&studio, ObjectId::from(ticket_id), 1, 0, ticket(name)));
    }
    b.d.board.crown = Some(crown);
    let id = uuid::Uuid::new_v4();
    let caller = uuid::Uuid::new_v4();
    for (sid, t, state) in
        [(caller, crown, SessionState::Running), (id, worker, SessionState::Sleeping)]
    {
        b.d.board.sessions.push(SessionRecord::new(
            sid,
            SessionKind::Claude,
            t,
            vec!["claude".into()],
            b.d.paths.repo_root.display().to_string(),
            state,
        ));
    }
    let sid = b.d.board.session(id).unwrap().sid16();
    b.d.responsive.reaping.insert(sid, Instant::now());
    assert!(matches!(
        b.d.resume_session_for(id, false, false, ResumeCause::CrownTakeover(crown)),
        Response::Provisioning
    ));
    // The studio acquired this seat after the local computer. A heartbeat
    // alone does not outrank a later local claim.
    b.d.team.state.as_mut().unwrap().seat_held_since.insert(worker, 1);
    let now = crate::team::seat_plane::now_ms();
    let presence =
        b.presence(&studio, &seat, 1, now, vec![SharedSeatRun { since_ms: now, ..held(worker) }]);
    assert_eq!(b.d.team_apply_record(&presence), ApplyOutcome::Applied);
    assert!(b.d.seat_start_refusal(worker).is_some());
    let pending = std::mem::take(&mut b.d.pending_resumes);
    let key = b.d.board.ticket(worker).unwrap().short_key.clone();
    let seen = Some(b.d.seen_token(worker));
    let reply = b.d.handle_agent(
        caller,
        Command::AgentStartTicket {
            key,
            seen,
            plan: false,
            tier: None,
            workspace: Some("shared_checkout".into()),
            expect_secs: None,
        },
    );
    assert!(
        matches!(reply, Response::Err { ref message } if message.contains("Studio")),
        "{reply:?}"
    );
    b.d.replay_resumes(pending);
    assert!(b.d.pending_resumes.is_empty());
    assert_eq!(b.d.board.session(id).unwrap().started_by, None);
    assert_eq!(b.d.board.session(id).unwrap().state, SessionState::Sleeping);
    assert!(b
        .d
        .crown_wakes
        .iter()
        .any(|w| w.worker == mesimon_core::seat::SeatKey::primary(worker)
            && w.cause == crownwake::WakeCause::Unstarted));
}

/// S3: a seat-plane record opens only from this computer's own seat and
/// only under the seat key; a seat kind at a board id, or a board kind at a
/// seat id, is refused before anything is written.
#[test]
fn the_seat_plane_opens_only_from_the_seat_and_only_under_the_seat_key() {
    let (mut b, studio, seat) = Bed::seat_pair();
    let kai = DeviceKeys::generate();
    b.with_writer(&kai, Role::Contributor);
    let doc = ObjectId(SEAT_CROWN_DOC_OBJECT);
    let body = SharedObject::SeatCrownDoc(SharedCrownDoc::new("# from Kai"));
    let r = b.seat_record(&kai, &seat, doc, 1, body.clone());
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Rejected, "a teammate's");
    // Under the board key: never a seat kind.
    let key0 = b.state().key(0).unwrap();
    let r = b.sealed(&studio, &key0, 0, doc, 1, &RecordBody::new(body.clone()));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Rejected);
    let r = b.sealed(&studio, &key0, 0, ObjectId::random(), 1, &RecordBody::new(body));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Rejected, "a seat kind at a ticket id");
    // A board kind under the seat key at a seat id.
    let r = b.seat_record(&studio, &seat, doc, 1, SharedObject::Board(Default::default()));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Rejected);
    // Another computer's presence at this sibling's id.
    let other = DeviceKeys::generate();
    let p = SharedSeatPresence { host: other.id().to_hex(), ..Default::default() };
    let r = b.seat_record(
        &studio,
        &seat,
        ObjectId::seat_presence(studio.id()),
        1,
        SharedObject::SeatPresence(p),
    );
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Rejected);
    // Without the seat key, a sibling's record waits for the vault.
    b.d.team.state.as_mut().unwrap().seat_keys.clear();
    let r = b.presence(&studio, &seat, 1, 1, vec![]);
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Deferred);
    assert!(b.d.team.vault_owed);
    assert!(b.state().seat_presence.is_empty());
}

/// The board's CROWN.md: a sibling's is written to `<repo>/.mesimon/CROWN.md`
/// and never the global one, and is not sent back; one edited here after the
/// sibling's was is kept and goes out.
#[test]
fn the_board_crown_doc_syncs_between_the_seat_s_computers_only() {
    let (mut b, studio, seat) = Bed::seat_pair();
    let doc = ObjectId(SEAT_CROWN_DOC_OBJECT);
    let theirs = SharedCrownDoc { body: "# Crown\nship on green".into(), edited_ms: 1 };
    let r = b.seat_record(&studio, &seat, doc, 1, SharedObject::SeatCrownDoc(theirs));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    let file = b.d.paths.board_crown_file();
    assert_eq!(std::fs::read_to_string(&file).unwrap().trim_end(), "# Crown\nship on green");
    if let Some(global) = b.d.paths.global_crown_file() {
        assert!(!global.exists(), "the global CROWN.md is never written");
    }
    b.d.team.state.as_mut().unwrap().outbox.clear();
    b.d.team_seat_outgoing();
    assert!(b.outbound(doc).is_none(), "the sibling's doc is not echoed back");
    // Edited here, later than the sibling's next: ours stays and goes out.
    std::fs::write(&file, "# Crown\nmine, later\n").unwrap();
    b.d.refresh_crown_docs();
    let older = SharedCrownDoc { body: "# Crown\nolder".into(), edited_ms: 1 };
    let r = b.seat_record(&studio, &seat, doc, 2, SharedObject::SeatCrownDoc(older));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    assert!(std::fs::read_to_string(&file).unwrap().contains("mine, later"));
    b.d.team_seat_outgoing();
    let Some(RecordBody { object: SharedObject::SeatCrownDoc(sent), .. }) = b.outbound(doc) else {
        panic!("ours goes out")
    };
    assert_eq!(sent.body, "# Crown\nmine, later");
}

/// A hand answered on a sibling comes back merged: the asker's computer
/// takes the queued answer (its drain delivers it), and its own copy, further
/// along, is never put back.
#[test]
fn a_hand_answered_on_a_sibling_is_queued_here_for_the_asker() {
    let (mut b, studio, seat) = Bed::seat_pair();
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("asks")));
    let hand = |status: &str, revision: u64| mesimon_core::person_hand::OpenHand {
        id: "01J0000000000000000000000A".into(),
        by: format!("agent:{}", uuid::Uuid::nil()),
        at_ms: 5,
        reason: "which provider?".into(),
        details: mesimon_core::person_hand::AskState {
            revision,
            status: status.into(),
            ..Default::default()
        },
    };
    b.d.save_ticket_change(t, |t| t.open_hands = vec![hand("open", 0)]).unwrap();
    b.d.team_seat_outgoing();
    let id = b.d.seat_hands_object(t).unwrap();
    assert!(b.outbound(id).is_some(), "the raise goes to the seat");
    let answered = SharedSeatHands {
        ticket: t,
        hands: mesimon_core::person_hand::PersonHands {
            open_hands: vec![hand("queued", 1)],
            closed_hands: vec![],
        },
        raised: None,
        helper_marks: Default::default(),
    };
    let r = b.seat_record(&studio, &seat, id, 1, SharedObject::SeatHands(answered.clone()));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    assert_eq!(b.d.board.ticket(t).unwrap().open_hands[0].status, "queued");
    b.d.team.state.as_mut().unwrap().outbox.clear();
    b.d.team_seat_outgoing();
    assert!(b.outbound(id).is_none(), "taken as it came: nothing to send back");
    // A hand blinded for another ticket is refused.
    let wrong = SharedSeatHands { ticket: ulid::Ulid::new(), ..answered };
    let r = b.seat_record(&studio, &seat, id, 2, SharedObject::SeatHands(wrong));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Rejected);
}

/// T-1884: a hand's detail never goes to the seat. A sibling's copy, which
/// came without it, gets this computer's body back only where it names the
/// same ask: a reply's revision keeps it; a copy of the ask before this
/// computer reworded it gets none, and reads as detail not held here.
#[test]
fn a_hand_s_detail_stays_on_this_computer_through_the_seat() {
    use mesimon_core::person_hand::{AskSpec, AskState, HandResponse, OpenHand};
    let (mut b, studio, seat) = Bed::seat_pair();
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("asks")));
    let step = |revision: u64, command: &str| {
        let mut h = OpenHand {
            id: "01J0000000000000000000000A".into(),
            by: format!("agent:{}", uuid::Uuid::nil()),
            at_ms: 5,
            reason: "Run it?".into(),
            details: AskState {
                ask: Some(AskSpec {
                    kind: "step".into(),
                    why: format!("Runs {command}."),
                    options: Vec::new(),
                    url: None,
                    context_url: None,
                    recommend: None,
                    forge_target: None,
                }),
                revision,
                status: "open".into(),
                detail: "EVIDENCE-7f3a".into(),
                command: command.into(),
                ..Default::default()
            },
        };
        h.details.detail_bytes = (h.detail.len() + h.command.len()) as u64;
        h.details.detail_id = super::person_hands::detail::identity(&h);
        h
    };
    // What a sibling sends back: the hand as it reads it there, no body,
    // the person's question back on it.
    let replied = |mut h: OpenHand, revision: u64| {
        h.details.drop_detail();
        h.details.revision = revision;
        h.details.status = "queued".into();
        h.details.responses = vec![HandResponse {
            kind: "clarify".into(),
            text: "Which target?".into(),
            revision,
            queued_ms: 9,
            ..serde_json::from_str("{}").unwrap()
        }];
        h
    };
    let mut mine = step(1, "make qa");
    // Its raise's request, as the writer saves it: the bodies by digest.
    let op = uuid::Uuid::new_v4();
    let request = serde_json::json!(["ask", {}, null, "Run it?",
        {"ask": mine.ask, "detail": "sha256:d1", "command": "sha256:c1", "operation": op}])
    .to_string();
    mine.details.operations = vec![mesimon_core::person_hand::HandOperation {
        operation: op,
        request: request.clone(),
        receipt: Default::default(),
    }];
    b.d.save_ticket_change(t, |t| t.open_hands = vec![mine.clone()]).unwrap();
    b.d.team_seat_outgoing();
    let id = b.d.seat_hands_object(t).unwrap();
    let Some(RecordBody { object: SharedObject::SeatHands(sent), .. }) = b.outbound(id) else {
        panic!("the raise goes to the seat")
    };
    let out = &sent.hands.open_hands[0];
    assert_eq!((out.detail.as_str(), out.command.as_str()), ("", ""), "no body leaves");
    assert_eq!(out.detail_bytes, mine.detail_bytes, "its size does");
    assert_eq!(out.detail_id, mine.detail_id, "and which ask it is");
    let synced = &out.operations[0].request;
    assert!(!synced.contains("sha256:") && synced.contains("Run it?"), "{synced}");
    // What a sibling sends back is the hand it was sent, moved on.
    let replied = |h: OpenHand, revision: u64| {
        let mut h = replied(h, revision);
        h.details.operations.clone_from(&out.operations);
        h
    };
    let theirs = |h: OpenHand| SharedSeatHands {
        ticket: t,
        hands: mesimon_core::person_hand::PersonHands { open_hands: vec![h], closed_hands: vec![] },
        raised: None,
        helper_marks: Default::default(),
    };
    let read =
        |b: &Bed, revision: u64| match b.d.read_hand_text(&Principal::Local, t, &mine.id, revision)
        {
            Response::HandText { revision: r, command, detail, kept, .. } => {
                (r, command, detail, kept)
            }
            other => panic!("{other:?}"),
        };
    // A question back from the sibling, at revision 2: the body stays.
    let r = b.seat_record(
        &studio,
        &seat,
        id,
        1,
        SharedObject::SeatHands(theirs(replied(mine.clone(), 2))),
    );
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    let kept = &b.d.board.ticket(t).unwrap().open_hands[0];
    assert_eq!((kept.revision, kept.status.as_str()), (2, "queued"));
    assert_eq!(read(&b, 2), (2, "make qa".into(), "EVIDENCE-7f3a".into(), true));
    assert_eq!(kept.operations[0].request, request, "this computer's request, digests and all");
    // This computer rewords the command at revision 2 while the sibling's
    // copy of the old ask, answered, goes further: the merged hand is the
    // old ask, and `make prod` is never put on it.
    let reworded = step(2, "make prod");
    b.d.save_ticket_change(t, |t| t.open_hands = vec![reworded.clone()]).unwrap();
    b.d.team_seat_outgoing();
    let mut old = replied(mine.clone(), 2);
    old.details.responses.push(old.responses[0].clone());
    let r = b.seat_record(&studio, &seat, id, 2, SharedObject::SeatHands(theirs(old)));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    let merged = &b.d.board.ticket(t).unwrap().open_hands[0];
    assert_eq!(merged.ask.as_ref().unwrap().why, "Runs make qa.", "the sibling's copy won");
    assert_eq!(read(&b, 2), (2, String::new(), String::new(), false), "no guess shown");
}

/// Presence: none while this computer holds nothing; on what it holds
/// moving; and a heartbeat only while a session runs.
#[test]
fn presence_goes_out_on_a_change_and_never_while_idle() {
    let (mut b, _studio, _seat) = Bed::seat_pair();
    let me = ObjectId::seat_presence(b.local().id());
    b.d.team.state.as_mut().unwrap().outbox.clear();
    b.d.team_seat_outgoing();
    assert!(b.outbound(me).is_none(), "nothing held: no churn");
    let t = ulid::Ulid::new();
    b.d.worktrees.insert(
        t,
        crate::worktree::Binding {
            path: "/tmp/wt".into(),
            branch: "msmn/T-1".into(),
            base_oid: String::new(),
            branch_oid: String::new(),
            status: crate::worktree::BindingStatus::Attached,
            locked: false,
            repos: Vec::new(),
            recut: None,
            setup: None,
            init: None,
        },
    );
    b.d.team_seat_outgoing();
    let Some(RecordBody { object: SharedObject::SeatPresence(p), .. }) = b.outbound(me) else {
        panic!("a worktree here is held")
    };
    assert_eq!(p.tickets.len(), 1);
    assert!(p.tickets[0].has_worktree && !p.tickets[0].has_session);
    b.accept(me);
    b.d.team_seat_outgoing();
    assert!(b.outbound(me).is_none(), "no session runs: no heartbeat");
    let _ = SEAT_CONTROL_OBJECT;
}

/// D1's lowest-owner rule passes over an owner whose lid is closed: its
/// quiet presence hands the heal and a teammate's number to the next one.
#[test]
fn an_asleep_lowest_owner_hands_the_seat_s_lead_to_the_next() {
    let (mut b, studio, seat) = Bed::seat_pair();
    b.d.team.state.as_mut().unwrap().verified_owners.remove(&studio.id().to_hex());
    let me = b.local();
    let lower = keys_beside(&me, true);
    b.with_seat_mate(&lower);
    assert!(!b.state().is_seat_leader(&me.id()), "never heard from: still counted");
    let now = crate::team::seat_plane::now_ms();
    let r = b.presence(&lower, &seat, 1, now, vec![]);
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    assert!(!b.state().is_seat_leader(&me.id()), "awake: it leads");
    let r = b.presence(&lower, &seat, 2, now - 10 * 60_000, vec![]);
    b.d.team.state.as_mut().unwrap().seat_presence.clear();
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    assert!(b.state().is_seat_leader(&me.id()), "asleep: this computer leads");
}

/// T-1617's edge: a computer that signed out released its place in the
/// seat and stayed a certified owner. Two seat listings without it are the
/// relay's word, not the person's (FABLE-M7, T-1627): it is noticed, never
/// revoked by itself; one listing notices nothing (a listing read before a
/// confirmation leaves the new computer out).
#[test]
fn a_co_owner_released_from_the_seat_is_noticed_never_revoked_by_itself() {
    let mut b = Bed::owner().sharing();
    let me = b.local();
    let board = b.board();
    let laptop = DeviceKeys::generate();
    let desk = DeviceKeys::generate();
    {
        let state = b.d.team.state.as_mut().unwrap();
        for k in [&laptop, &desk] {
            state.verified_owners.insert(k.id().to_hex(), k.public());
            state.verified_members.insert(k.id().to_hex(), owner_pin(k, "Amit", true));
            state.seat_certs.push(SeatCert::sign(&me, board, k.public(), 0, 1));
        }
    }
    let entry = |k: &DeviceKeys| mesimon_team::wire::SeatDeviceEntry {
        device: k.id(),
        display_name: "Amit".into(),
        registered_at: 1,
        current: k.id() == me.id(),
    };
    let listing = Wire::SeatDevices { limit: 3, devices: vec![entry(&me), entry(&laptop)] };
    b.answer(Tag::SeatDevices, Ok(listing.clone()));
    assert!(!b.d.notices.iter().any(|n| n.kind == "team_seat_suspect"), "one listing");
    b.answer(Tag::SeatDevices, Ok(listing.clone()));
    let state = b.state();
    assert!(state.is_seat_owner(&desk.id()), "never revoked on the relay's word");
    assert!(state.revocations.is_empty());
    assert!(!b.d.team.rotate_after_members);
    assert!(b.d.notices.iter().any(|n| n.kind == "team_seat_suspect"), "the person is told");
    // A link being confirmed holds it: the new computer may not be listed yet.
    let phone = DeviceKeys::generate();
    let state = b.d.team.state.as_mut().unwrap();
    state.verified_owners.insert(phone.id().to_hex(), phone.public());
    state.confirmed_links.insert(phone.id().to_hex(), phone.public());
    b.answer(Tag::SeatDevices, Ok(listing.clone()));
    b.answer(Tag::SeatDevices, Ok(listing));
    assert!(b.state().is_seat_owner(&phone.id()));
}

/// T-1617's edge: the relay serves only an object's newest record, so a
/// teammate that never saw the genesis owner's directory reads only the one
/// a newly linked co-owner wrote over it. Opened with the roster's key, it
/// is kept because the chain from the teammate's anchor certifies that key;
/// a stranger the roster lists as an owner is certified by nothing.
#[test]
fn a_directory_by_a_co_owner_not_yet_verified_applies_through_the_chain() {
    let mut b = Bed::new();
    let board = b.board();
    let laptop = DeviceKeys::generate();
    let me = b.local();
    let row = |keys: &DeviceKeys, role: Role| Member {
        device: keys.id(),
        public: keys.public(),
        display_name: "Amit".into(),
        role,
        status: MemberStatus::Active,
        proof: None,
        epochs: vec![0],
        standing: Default::default(),
        link_proof: None,
    };
    let rogue = DeviceKeys::generate();
    b.d.team
        .state
        .as_mut()
        .unwrap()
        .members
        .extend([row(&laptop, Role::Owner), row(&rogue, Role::Owner)]);
    let kai = contributor(&me, "Dana");
    let members =
        [owner_pin(&b.author, "Amit", true), owner_pin(&laptop, "Amit", true), kai.clone()];
    let cert = SeatCert::sign(&b.author, board, laptop.public(), 0, 1);
    let studio = b.author.id();
    let key0 = b.state().key(0).unwrap();
    let object = ObjectId(MEMBERS_OBJECT);
    // A stranger the roster calls an owner: no chain names it, nothing moves.
    let forged = seat_directory(&[owner_pin(&rogue, "Amit", true), kai], &[], &[]);
    let r = b.sealed(&rogue, &key0, 0, object, 4, &forged);
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Deferred);
    assert!(!b.state().is_seat_owner(&rogue.id()));
    // The laptop's, over the studio's the teammate never saw.
    let body = seat_directory(&members, &[cert], &[]);
    let r = b.sealed(&laptop, &key0, 0, object, 5, &body);
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    let state = b.state();
    assert!(state.is_seat_owner(&laptop.id()) && state.is_seat_owner(&studio));
    assert_eq!(state.membership_revision, 5);
}

// ---- cold review of T-1621 ----------------------------------------------------

fn bound(status: crate::worktree::BindingStatus) -> crate::worktree::Binding {
    crate::worktree::Binding {
        path: "/tmp/wt".into(),
        branch: "msmn/T-1".into(),
        base_oid: String::new(),
        branch_oid: String::new(),
        status,
        locked: false,
        repos: Vec::new(),
        recut: None,
        setup: None,
        init: None,
    }
}

fn held_since(ticket: ulid::Ulid, since_ms: u64) -> SharedSeatRun {
    SharedSeatRun {
        ticket,
        state: "asleep".into(),
        has_session: true,
        has_worktree: false,
        since_ms,
    }
}

impl Bed {
    fn put_in_flight(&mut self, object: ObjectId) -> String {
        let hex = object.to_hex();
        let op = self.state().outbox.iter().find(|o| o.object == hex).unwrap().operation.clone();
        self.d.team.inflight.insert(Tag::Put(op.clone()));
        op
    }
}

/// Blocker 1: a release made while the presence naming the ticket is in
/// flight goes once that put is accepted; before, the digest had already
/// moved at the enqueue and the release was never sent.
#[test]
fn a_release_made_while_a_presence_is_in_flight_goes_after_its_receipt() {
    let (mut b, _studio, _seat) = Bed::seat_pair();
    let me = ObjectId::seat_presence(b.local().id());
    b.d.team.state.as_mut().unwrap().outbox.clear();
    let t = ulid::Ulid::new();
    b.d.worktrees.insert(t, bound(crate::worktree::BindingStatus::Attached));
    b.d.team_seat_outgoing();
    b.put_in_flight(me);
    b.d.worktrees.remove(&t);
    b.d.team_seat_outgoing();
    assert!(b.state().outbox.iter().any(|o| o.dirty), "the release waits behind the put");
    b.accept(me);
    let Some(RecordBody { object: SharedObject::SeatPresence(p), .. }) = b.outbound(me) else {
        panic!("the release is projected again at the receipt")
    };
    assert!(p.tickets.is_empty(), "{p:?}");
}

/// Blocker 1: a seat edit refused as stale is never retried as it was: the
/// sibling's record is taken and the merge goes.
#[test]
fn a_stale_seat_edit_goes_again_merged_with_the_sibling_s() {
    let (mut b, studio, seat) = Bed::seat_pair();
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("asks")));
    let hand = |id: &str| mesimon_core::person_hand::OpenHand {
        id: id.into(),
        by: format!("agent:{}", uuid::Uuid::nil()),
        at_ms: 5,
        reason: "which?".into(),
        details: Default::default(),
    };
    b.d.save_ticket_change(t, |t| t.open_hands = vec![hand("01J0000000000000000000000A")]).unwrap();
    let id = b.d.seat_hands_object(t).unwrap();
    assert!(b.outbound(id).is_some());
    let op = b.put_in_flight(id);
    b.d.team.inflight.remove(&Tag::Put(op.clone()));
    b.d.team_on_put(&op, Err(ErrorCode::StaleRevision));
    assert!(b.outbound(id).is_none(), "the pre-pull body is let go");
    let theirs = SharedSeatHands {
        ticket: t,
        hands: mesimon_core::person_hand::PersonHands {
            open_hands: vec![hand("01J0000000000000000000000B")],
            closed_hands: vec![],
        },
        raised: None,
        helper_marks: Default::default(),
    };
    let r = b.seat_record(&studio, &seat, id, 1, SharedObject::SeatHands(theirs));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    let Some(RecordBody { object: SharedObject::SeatHands(sent), .. }) = b.outbound(id) else {
        panic!("the merge goes")
    };
    let ids: Vec<&str> = sent.hands.open_hands.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids, ["01J0000000000000000000000A", "01J0000000000000000000000B"]);
}

/// Blocker 2: after a takeover here this computer is the ticket's latest
/// holder: no badge, and its own next start is not refused; the studio,
/// waking with its own older hold, is refused its wake and resume.
#[test]
fn the_later_holder_of_a_ticket_held_twice_owns_it_on_both_computers() {
    let (mut b, studio, seat) = Bed::seat_pair();
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("taken over")));
    let r = b.presence(&studio, &seat, 1, 1_000, vec![held_since(t, 100)]);
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    // The laptop holds a worktree for it, older than the studio's hold.
    b.d.worktrees.insert(t, bound(crate::worktree::BindingStatus::Attached));
    b.d.team.state.as_mut().unwrap().seat_held_since.insert(t, 50);
    assert!(b.d.seat_start_refusal(t).is_some());
    b.d.seat_took_over(t);
    assert!(b.d.seat_start_refusal(t).is_none(), "the follow-up start here is not refused");
    assert!(b.d.team_info().board.unwrap().remote_runs.is_empty(), "no Studio badge");

    // The studio's side: its parked agent, held since 100, and the laptop's
    // presence holding the ticket since later.
    let (mut s, laptop, seat) = Bed::seat_pair();
    let u = ulid::Ulid::new();
    s.apply(s.record_by(&laptop, ObjectId::from(u), 1, 0, ticket("taken over")));
    let parked = mesimon_core::board::SessionRecord::new(
        uuid::Uuid::new_v4(),
        SessionKind::Claude,
        u,
        Vec::new(),
        "/repo".into(),
        SessionState::Sleeping,
    );
    let sid = parked.id;
    s.d.board.sessions.push(parked);
    s.d.team.state.as_mut().unwrap().seat_held_since.insert(u, 100);
    let now = crate::team::seat_plane::now_ms();
    let r = s.presence(&laptop, &seat, 1, now, vec![held_since(u, 200)]);
    assert_eq!(s.d.team_apply_record(&r), ApplyOutcome::Applied);
    for answer in [s.d.wake_session(sid), s.d.resume_session_in(sid, false, false)] {
        let Response::Err { message } = answer else { panic!("{answer:?}") };
        assert!(message.contains("held on Studio"), "{message}");
    }
}

/// Fix 3: CROWN.md is last writer wins by date alone: a newer sibling's doc
/// wins over an older edit queued here, an older one never over a newer doc
/// here, and a deletion goes with the moment it was found.
#[test]
fn the_crown_doc_is_last_writer_wins_and_a_deletion_is_dated() {
    let (mut b, studio, seat) = Bed::seat_pair();
    let doc = ObjectId(SEAT_CROWN_DOC_OBJECT);
    let file = b.d.paths.board_crown_file();
    std::fs::write(&file, "# Crown\nmine\n").unwrap();
    b.d.team_seat_outgoing();
    assert!(b.outbound(doc).is_some(), "ours is queued");
    let later = crate::team::seat_plane::now_ms() + 60_000;
    let newer = SharedCrownDoc { body: "# Crown\ntheirs, later".into(), edited_ms: later };
    let r = b.seat_record(&studio, &seat, doc, 1, SharedObject::SeatCrownDoc(newer));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    assert!(std::fs::read_to_string(&file).unwrap().contains("theirs, later"));
    assert!(b.outbound(doc).is_none(), "our older edit is let go");
    // The synced doc is dated by the sibling's edit, not the write here: an
    // older doc from elsewhere never replaces it.
    let older = SharedCrownDoc { body: "# Crown\nolder".into(), edited_ms: later - 1 };
    let r = b.seat_record(&studio, &seat, doc, 2, SharedObject::SeatCrownDoc(older));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    assert!(std::fs::read_to_string(&file).unwrap().contains("theirs, later"));
    b.d.team_seat_outgoing();
    let Some(RecordBody { object: SharedObject::SeatCrownDoc(back), .. }) = b.outbound(doc) else {
        panic!("ours, the later, goes back over the older")
    };
    assert_eq!(back.edited_ms, later);
    // Deleted here: an empty doc, dated now.
    b.d.team.state.as_mut().unwrap().outbox.clear();
    b.accept_seat_doc_as_synced();
    std::fs::remove_file(&file).unwrap();
    let before = crate::team::seat_plane::now_ms();
    b.d.team_seat_outgoing();
    let Some(RecordBody { object: SharedObject::SeatCrownDoc(gone), .. }) = b.outbound(doc) else {
        panic!("the deletion goes")
    };
    assert!(gone.body.is_empty() && gone.edited_ms >= before, "{gone:?}");
}

impl Bed {
    /// The doc on disk is what the seat has.
    fn accept_seat_doc_as_synced(&mut self) {
        self.d.refresh_crown_docs();
        let text =
            self.d.crown_docs.body(mesimon_core::command::CrownScope::Board).unwrap().1.to_owned();
        let body = RecordBody::new(SharedObject::SeatCrownDoc(SharedCrownDoc {
            body: text,
            edited_ms: 7,
        }));
        let digest = self.d.seat_comparable(&body).unwrap();
        let state = self.d.team.state.as_mut().unwrap();
        state.seat_digests.insert(ObjectId(SEAT_CROWN_DOC_OBJECT).to_hex(), digest.clone());
        state.seat_crown_digest = digest;
        state.seat_crown_ms = 7;
    }
}

/// Fix 4: an unknown delivery to an asker on a sibling is resent here, and
/// waits in the hands for that computer.
#[test]
fn an_unknown_delivery_to_a_sibling_s_asker_is_resent_here() {
    let (mut b, studio, seat) = Bed::seat_pair();
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("asks")));
    let r =
        b.presence(&studio, &seat, 1, crate::team::seat_plane::now_ms(), vec![held_since(t, 1)]);
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    let (sid, old) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
    let recipient =
        mesimon_core::person_hand::Recipient { session: sid, conversation: "c1".into() };
    let response = mesimon_core::person_hand::HandResponse {
        paired: None,
        assistant: None,
        kind: "clarify".into(),
        text: "Into the shared drive".into(),
        revision: 1,
        operation: old,
        recipient: Some(recipient),
        position: 0,
        queued_ms: 1,
        frame: None,
        pane: None,
        note: None,
        wire_key: None,
        sent_ms: None,
    };
    let hand = mesimon_core::person_hand::OpenHand {
        id: "01J0000000000000000000000A".into(),
        by: format!("agent:{sid}"),
        at_ms: 5,
        reason: "where?".into(),
        details: mesimon_core::person_hand::AskState {
            revision: 2,
            conversation: "c1".into(),
            status: "delivery_unknown".into(),
            responses: vec![response],
            ..Default::default()
        },
    };
    b.d.save_ticket_change(t, |t| t.open_hands = vec![hand]).unwrap();
    let answer = b.d.resend_answers(t, old, uuid::Uuid::new_v4(), true);
    assert!(matches!(answer, Response::HandReceipt { .. }), "{answer:?}");
    assert_eq!(b.d.board.ticket(t).unwrap().open_hands[0].status, "queued");
}

// ---- Phase F security remediation (T-1627) -------------------------------------

/// ASTRA-H: a confirmation the relay could not answer stays saved, and is
/// asked again; only the relay's refusal of the link drops it.
#[test]
fn a_transient_confirmation_failure_keeps_the_confirmation() {
    let mut b = Bed::owner();
    b.d.team_grant_with(RepoFingerprint::default());
    b.d.team_on_link_minted(Ok(Wire::LinkMinted { expires_at: now_secs() + 600 }));
    let code = b.d.team.grant.as_ref().unwrap().code.clone();
    let laptop = DeviceKeys::generate();
    let mut rows = b.state().members.clone();
    rows.push(pending_row(&laptop, code.claimer_proof(&laptop.public())));
    b.d.team_accept_members(rows);
    b.d.team.state.as_mut().unwrap().outbox.clear();
    let id = laptop.id().to_hex();
    assert!(matches!(b.d.team_confirm_link(id.clone()), Response::Ok));
    for code in [ErrorCode::Unavailable, ErrorCode::Capacity, ErrorCode::Unknown] {
        b.answer(Tag::ConfirmLink(id.clone()), Err(code));
        assert!(b.state().confirmed_links.contains_key(&id), "{code:?} keeps it");
    }
    b.restart_state();
    assert!(b.state().confirmed_links.contains_key(&id), "saved");
    b.answer(Tag::ConfirmLink(id.clone()), Err(ErrorCode::LinkInvalid));
    assert!(b.state().confirmed_links.is_empty(), "the relay refused the link itself");
}

/// ASTRA-H: before a claimed link's repository matched, an attachment chunk
/// waits encrypted: nothing of it is staged on disk.
#[test]
fn a_claimed_link_stages_no_chunk_before_the_repository_matched() {
    let mut b = Bed::new();
    let granter = DeviceKeys::from_seed(*b.author.seed());
    {
        let state = b.d.team.state.as_mut().unwrap();
        state.role = Role::Owner.word().into();
        state.awaiting_repo = Some(AwaitingRepo {
            fingerprint: RepoFingerprint { roots: vec!["aa".into()] },
            allow_empty_repo: false,
            matched: false,
        });
        state.link_sas = Some("ABC-DEF".into());
    }
    let bytes = vec![7u8; 100];
    let meta = mesimon_core::attachment::Attachment {
        id: ulid::Ulid::new(),
        kind: mesimon_core::attachment::Kind::File {
            name: "a.bin".into(),
            mime_type: mesimon_core::attachment::FileType::Unknown,
        },
        bytes: bytes.len(),
        width: 0,
        height: 0,
    };
    let m = attachment_sync::manifest(&meta, &bytes);
    let named = attachment_sync::read_manifest(&m).unwrap();
    let object = attachment_sync::chunk_object(granter.id(), &named.sha256, 0);
    let r = b.record_by(&granter, object, 1, 0, attachment_sync::chunk_body(&m, &bytes, 0));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Deferred);
    assert!(!attachment_sync::stage_dir(&b.d.paths.state_dir).exists(), "nothing on disk");
    // Matched, but no directory names this computer yet: still waits.
    b.d.team.state.as_mut().unwrap().awaiting_repo.as_mut().unwrap().matched = true;
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Deferred);
    assert!(!attachment_sync::stage_dir(&b.d.paths.state_dir).exists());
}

/// FABLE-M6 + ASTRA-H: a ULID whose tail names another ticket's provisional
/// key never writes over that ticket's file.
#[test]
fn a_provisional_key_collision_never_overwrites_another_ticket() {
    let mut b = Bed::owner().sharing();
    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    let first = ulid::Ulid::new();
    b.apply(b.record_by(&laptop, ObjectId::from(first), 1, 0, ticket("first")));
    let key = b.d.board.ticket(first).unwrap().short_key.clone();
    assert_eq!(key, mesimon_core::team::provisional_key(first));
    let twin = ulid::Ulid(first.0 ^ (1u128 << 100));
    assert_eq!(mesimon_core::team::provisional_key(twin), key, "the same tail");
    let r = b.record_by(&laptop, ObjectId::from(twin), 1, 0, ticket("second"));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Deferred);
    assert!(b.d.board.ticket(twin).is_none());
    let saved = store::load(&b.d.paths).unwrap().board;
    let on_disk = saved.tickets.iter().find(|t| t.short_key == key).unwrap();
    assert_eq!((on_disk.id, on_disk.title.as_str()), (first, "first"));
}

/// FABLE-M1 + ASTRA-H: a browser's withdrawal from a sibling's Remote
/// Control board is owed durably per (board, browser) until the relay says
/// it is done.
#[test]
fn an_owed_control_withdrawal_survives_failure_and_restart_until_acknowledged() {
    let mut b = Bed::owner();
    let (desk_board, laptop_board) = (BoardId::random(), BoardId::random());
    let phone = DeviceKeys::generate().id();
    let tablet = DeviceKeys::generate().id();
    assert!(b.d.team_owe_control_revokes(&[(desk_board, phone), (laptop_board, phone)]));
    assert!(b.d.team_owe_control_revokes(&[(desk_board, tablet)]));
    let tags: Vec<Tag> = b.requests().into_iter().map(|(t, _)| t).collect();
    for (board, browser) in [(desk_board, phone), (laptop_board, phone), (desk_board, tablet)] {
        assert!(tags.contains(&Tag::RevokeControlPeer(board.to_hex(), browser.to_hex())));
    }
    let one = (desk_board.to_hex(), phone.to_hex());
    b.answer(Tag::RevokeControlPeer(one.0.clone(), one.1.clone()), Err(ErrorCode::Unavailable));
    assert!(b.state().owed_control_revokes.contains(&one));
    b.restart_state();
    assert_eq!(b.state().owed_control_revokes.len(), 3, "durable");
    b.d.team.inflight.clear();
    b.d.team_drain_control_revokes();
    assert_eq!(b.requests().len(), 3, "retried");
    // A-H6 (T-1631): the relay's lock on a control board not bound yet
    // keeps it owed; only `Ok` or `NotFound` discharge one.
    b.answer(Tag::RevokeControlPeer(one.0.clone(), one.1.clone()), Err(ErrorCode::StaleRevision));
    assert!(b.state().owed_control_revokes.contains(&one), "locked, still owed");
    b.answer(Tag::RevokeControlPeer(one.0.clone(), one.1.clone()), Ok(Wire::Ok));
    assert!(!b.state().owed_control_revokes.contains(&one), "acknowledged");
    assert_eq!(b.state().owed_control_revokes.len(), 2);
    let two = (laptop_board.to_hex(), phone.to_hex());
    b.answer(Tag::RevokeControlPeer(two.0.clone(), two.1.clone()), Err(ErrorCode::NotFound));
    assert!(!b.state().owed_control_revokes.contains(&two), "nothing left to withdraw");
}

/// ASTRA-H: the owner's titles-only choice reaches every computer of its
/// seat; a newly linked one withholds until the board says otherwise.
#[test]
fn the_titles_only_choice_travels_on_the_board_record() {
    let mut b = Bed::owner().sharing();
    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    let board = |withheld: Option<bool>| {
        RecordBody::new(SharedObject::Board(SharedBoard {
            title: "b".into(),
            notes_withheld: withheld,
            ..Default::default()
        }))
    };
    b.apply(b.record_by(&laptop, project::board_id(), 1, 0, board(Some(true))));
    assert!(b.state().notes_withheld);
    b.apply(b.record_by(&laptop, project::board_id(), 2, 0, board(None)));
    assert!(b.state().notes_withheld, "an older owner's record says nothing");
    b.apply(b.record_by(&laptop, project::board_id(), 3, 0, board(Some(false))));
    assert!(!b.state().notes_withheld);
    // This computer's own board record says its choice.
    b.d.team.state.as_mut().unwrap().notes_withheld = true;
    b.d.team_after_broadcast();
    let Some(RecordBody { object: SharedObject::Board(sent), .. }) =
        b.outbound(project::board_id())
    else {
        panic!("the board record goes out")
    };
    assert_eq!(sent.notes_withheld, Some(true));
}

/// ASTRA-H: a sibling holding more tickets than its presence lists refuses
/// every start here, whichever ticket.
#[test]
fn an_overflowing_sibling_presence_refuses_every_start() {
    let (mut b, studio, seat) = Bed::seat_pair();
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("free")));
    assert!(b.d.seat_start_refusal(t).is_none());
    let p = SharedSeatPresence {
        host: studio.id().to_hex(),
        display_name: "Studio".into(),
        at_ms: crate::team::seat_plane::now_ms(),
        tickets: vec![],
        overflow: true,
    };
    let r = b.seat_record(
        &studio,
        &seat,
        ObjectId::seat_presence(studio.id()),
        1,
        SharedObject::SeatPresence(p),
    );
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    let refusal = b.d.seat_start_refusal(t).expect("refused");
    assert!(refusal.contains("may be held on Studio"), "{refusal}");
    // More runs than a presence lists read as an overflow whatever it says.
    let runs: Vec<SharedSeatRun> = (0..=crate::team::seat_plane::MAX_RUNS)
        .map(|_| SharedSeatRun {
            ticket: ulid::Ulid::new(),
            state: "idle".into(),
            ..Default::default()
        })
        .collect();
    assert!(crate::team::seat_plane::overflows(&runs));
}

/// ASTRA-H: where a ticket is held across the seat, as a paired browser
/// routes by it.
#[test]
fn the_seat_names_each_tickets_holder_and_since_when() {
    let (mut b, studio, seat) = Bed::seat_pair();
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("held")));
    assert_eq!(b.d.seat_holder(t), None);
    let run = SharedSeatRun {
        ticket: t,
        state: "asleep".into(),
        has_session: true,
        since_ms: 42,
        ..Default::default()
    };
    let now = crate::team::seat_plane::now_ms();
    let r = b.presence(&studio, &seat, 1, now, vec![run]);
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    assert_eq!(b.d.seat_holder(t), Some((studio.id().to_hex(), 42)));
}

/// FABLE-M4: one member outside the seat holds back only its share; past it,
/// its records go, named, and the board keeps syncing for everyone else.
#[test]
fn one_authors_deferred_records_are_capped_without_pausing_the_board() {
    let mut b = Bed::new();
    let eve = DeviceKeys::generate();
    b.with_writer(&eve, Role::Contributor);
    let theirs = |b: &Bed| b.record_by(&eve, ObjectId::random(), 1, 0, ticket("held"));
    for _ in 0..MAX_AUTHOR_RECORDS {
        let r = theirs(&b);
        b.d.team.state.as_mut().unwrap().pending_records.push(PendingRecord::deferred(r));
    }
    let r = theirs(&b);
    assert!(!b.d.team_can_retain(&r, true), "past the author's share");
    assert!(!b.d.team.retention_full, "nobody else's sync pauses");
    assert!(b.d.team.error.as_deref().unwrap().contains("Kai"), "named");
    let owners = b.record(ulid::Ulid::new(), 1, 0, ticket("owner's"));
    assert!(b.d.team_can_retain(&owners, true), "the owner's still waits");
    assert!(b.d.team_can_retain(&r, false), "an intent about to apply is no deferral");
    // A record held past its week is let go.
    let state = b.d.team.state.as_mut().unwrap();
    for p in &mut state.pending_records {
        p.deferred_ms = 1;
    }
    b.d.team_expire_pending();
    assert!(b.state().pending_records.is_empty());
}

/// FABLE-M5: one author outside the seat keeps at most its share of chunks
/// waiting; and the same bytes sent again under a new id are made from the
/// copy already kept, whose chunks are gone.
#[test]
fn staged_chunks_are_capped_per_author_and_kept_bytes_are_reused() {
    use mesimon_core::attachment::{Attachment, FileType, Kind};
    let mut b = Bed::new();
    let eve = DeviceKeys::generate();
    b.with_writer(&eve, Role::Contributor);
    let dir = attachment_sync::stage_dir(&b.d.paths.state_dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut filler = eve.id().0.to_vec();
    filler.resize(attachment_sync::MAX_STAGED_PER_AUTHOR as usize, 0);
    std::fs::write(dir.join("filler"), &filler).unwrap();
    let bytes = vec![3u8; 64];
    let file = |id| Attachment {
        id,
        kind: Kind::File { name: "a.bin".into(), mime_type: FileType::Unknown },
        bytes: bytes.len(),
        width: 0,
        height: 0,
    };
    let meta = file(ulid::Ulid::new());
    let m = attachment_sync::manifest(&meta, &bytes);
    let named = attachment_sync::read_manifest(&m).unwrap();
    let object = attachment_sync::chunk_object(eve.id(), &named.sha256, 0);
    let r = b.record_by(&eve, object, 1, 0, attachment_sync::chunk_body(&m, &bytes, 0));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Rejected, "past the author's share");
    std::fs::remove_file(dir.join("filler")).unwrap();

    // Kept once on one ticket; the same bytes under a new id on another.
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("first")));
    let key = b.d.board.ticket(t).unwrap().short_key.clone();
    crate::attachments::save(&b.d.paths, &key, &meta, &bytes).unwrap();
    b.d.team.state.as_mut().unwrap().assembled.insert(m.sha256.clone(), (t, meta.id));
    // Its chunks came from the same author (T-1631, A-M6): the provenance
    // a kept copy is reused by.
    b.d.team
        .state
        .as_mut()
        .unwrap()
        .assembled_by
        .insert(m.sha256.clone(), [b.author.id().to_hex()].into());
    let u = ulid::Ulid::new();
    b.apply(b.record(u, 1, 0, ticket("second")));
    let again = file(ulid::Ulid::new());
    let m2 = attachment_sync::manifest(&again, &bytes);
    b.d.team.state.as_mut().unwrap().awaiting_attachments.push(
        crate::team::state::AwaitingAttachment {
            ticket: u,
            note: ulid::Ulid::new(),
            author: b.author.id().to_hex(),
            manifest: m2,
        },
    );
    b.d.team_assemble_attachments();
    let ukey = b.d.board.ticket(u).unwrap().short_key.clone();
    let (_, back) = crate::attachments::read(&b.d.paths, &ukey, again.id).unwrap();
    assert_eq!(back, bytes, "made from the kept copy");
    assert!(b.state().awaiting_attachments.is_empty());
}

/// ASTRA: a tombstone of a tainted ticket says so, as its live record did.
#[test]
fn a_tainted_tickets_tombstone_carries_the_taint() {
    let mut b = Bed::owner().sharing();
    let gone = ulid::Ulid::new();
    let hex = ObjectId::from(gone).to_hex();
    let state = b.d.team.state.as_mut().unwrap();
    state.tainted_tickets.insert(gone);
    state.published.insert(
        hex,
        Published {
            revision: 3,
            digest: "d".into(),
            ticket_scalars: None,
            kind: "ticket".into(),
            by: None,
        },
    );
    b.d.team_after_broadcast();
    let Some(RecordBody { object: SharedObject::Ticket(stone), .. }) =
        b.outbound(ObjectId::from(gone))
    else {
        panic!("a tombstone goes out")
    };
    assert!(stone.deleted && stone.tainted);
}

/// ASTRA: a note naming an attachment waits until the relay said what it
/// serves, rather than go without it for good.
#[test]
fn a_note_with_an_attachment_waits_for_the_relays_capabilities() {
    let mut b = Bed::owner().sharing();
    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    let id = ulid::Ulid::new();
    let (_, note) = local_note(&mut b, &laptop, &format!("[f](mesimon-attachment:{id})"));
    b.d.team.caps = None;
    b.d.team_after_broadcast();
    assert!(b.outbound(ObjectId::from(note)).is_none(), "held for the answer");
    b.answer(
        Tag::Capabilities,
        Ok(Wire::TeamCapabilities {
            version: 1,
            frame_safe_sync: true,
            seat_plane: true,
            link_v2: true,
        }),
    );
    assert!(b.outbound(ObjectId::from(note)).is_some(), "projected once known");
}

/// ASTRA + FABLE-L4: what a teammate's record names is scrubbed and checked
/// before it is stored: its maker's name, its order and its date.
#[test]
fn a_teammates_ticket_words_are_scrubbed_and_checked() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    let body = RecordBody::new(SharedObject::Ticket(mesimon_core::team::SharedTicket {
        title: "x".into(),
        column: "TODO".into(),
        order: "!!not an order".into(),
        created_at: "<script>".into(),
        created_by: "member:Eve\u{1b}[31m\u{202e}".into(),
        tags: vec![mesimon_core::board::TagRef { name: "a\u{1b}]8;;x".repeat(20), group: 1 }],
        ..Default::default()
    }));
    b.apply(b.record(t, 1, 0, body));
    let made = b.d.board.ticket(t).unwrap();
    assert!(mesimon_core::fracindex::is_valid(&made.order), "{}", made.order);
    assert_ne!(made.created_at, "<script>");
    assert!(!made.created_by.contains('\u{1b}') && !made.created_by.contains('\u{202e}'));
    assert!(made.created_by.starts_with("member:Eve"));
    assert!(made
        .tags
        .iter()
        .all(|tag| tag.name.len() <= mesimon_core::board::TAG_MAX_BYTES
            && !tag.name.contains('\u{1b}')));
}

/// Cold review of T-1627 (BLOCKER 2a): a member at its share of held-back
/// records still has a record that applies now applied: the parent ticket
/// that unblocks its 128 waiting notes is never dropped by the quota.
#[test]
fn a_member_at_its_share_still_has_the_parent_that_unblocks_it_applied() {
    let mut b = Bed::new();
    let eve = DeviceKeys::generate();
    b.with_writer(&eve, Role::Contributor);
    let parent = ulid::Ulid::new();
    for i in 0..MAX_AUTHOR_RECORDS {
        let note = ulid::Ulid::new();
        let body = project::note_body(parent, format!("note {i}"));
        b.apply(b.record_by(&eve, ObjectId::from(note), 1, 0, body));
    }
    assert_eq!(b.state().pending_records.len(), MAX_AUTHOR_RECORDS, "held for their parent");
    b.apply(b.record_by(&eve, ObjectId::from(parent), 1, 0, ticket("the parent")));
    assert!(b.d.board.ticket(parent).is_some(), "the parent applies past the share");
    b.d.team_retry_pending_records();
    b.d.team_retry_pending_records();
    assert_eq!(b.d.board.ticket(parent).unwrap().notes.len(), MAX_AUTHOR_RECORDS);
}

/// Cold review of T-1627 (BLOCKER 2b): a record dropped past its author's
/// share, or expired, leaves the relay's head where an honest edit of the
/// object names it as `expected`, so the outbox never wedges on it.
#[test]
fn a_dropped_or_expired_record_leaves_its_head_for_the_next_edit() {
    let mut b = Bed::new();
    let eve = DeviceKeys::generate();
    b.with_writer(&eve, Role::Contributor);
    let parent = ulid::Ulid::new();
    for i in 0..MAX_AUTHOR_RECORDS {
        let body = project::note_body(parent, format!("note {i}"));
        b.apply(b.record_by(&eve, ObjectId::random(), 1, 0, body));
    }
    let dropped = ObjectId::random();
    b.apply(b.record_by(&eve, dropped, 7, 0, project::note_body(parent, "past it".into())));
    assert!(!b.state().pending_records.iter().any(|p| p.record.object == dropped));
    assert_eq!(b.state().cas_revision(&dropped.to_hex()), Some(7), "the head is named");
    let waiting = b.state().pending_records[0].record.clone();
    for p in &mut b.d.team.state.as_mut().unwrap().pending_records {
        p.deferred_ms = 1;
    }
    b.d.team_expire_pending();
    assert!(b.state().pending_records.is_empty());
    assert_eq!(
        b.state().cas_revision(&waiting.object.to_hex()),
        Some(waiting.revision),
        "an expired record's head too"
    );
    b.d.team.state.as_mut().unwrap().enqueue(dropped, ticket("mine"), None);
    let entry = b.state().outbox.iter().find(|o| o.object == dropped.to_hex()).unwrap().clone();
    assert_eq!(entry.expected, Some(7), "the next edit names the relay's head");
}

/// Cold review of T-1627 (FIX 3): the digest a saved intent expects is the
/// ticket the write makes, scrubbing and fallbacks included, so a retry
/// after a crash matches it and sends nothing back.
#[test]
fn a_scrubbed_tickets_expected_digest_is_the_written_ticket() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    let shared = mesimon_core::team::SharedTicket {
        title: "x".into(),
        column: "TODO".into(),
        order: "!!not an order".into(),
        created_at: "<script>".into(),
        created_by: "member:Eve\u{1b}[31m".into(),
        ..Default::default()
    };
    let body = RecordBody::new(SharedObject::Ticket(shared.clone()));
    let member = Principal::Remote { member: "Kai".into() };
    let (expected, _) =
        b.d.team_expected_local_digest(ObjectId::from(t), &body, &member, None, "@99");
    b.d.team_apply_ticket(t, shared, &member, false, "@99").unwrap();
    let made = b.d.board.ticket(t).unwrap();
    assert_eq!(made.created_at, "@99", "the intent's own time, not a second clock read");
    let written = project::digest(&b.d.team_ticket_body(made));
    assert_eq!(expected, Some(written));
}

/// Cold review of T-1627 (FIX 4): a note deleted here, moved by a
/// contributor's record to another ticket, is put back by the seat's
/// leader as its tombstone on its own ticket, over the relay's head.
#[test]
fn a_deleted_note_moved_elsewhere_is_tombstoned_back_by_the_leader() {
    let mut b = Bed::owner().sharing();
    let eve = DeviceKeys::generate();
    b.with_writer(&eve, Role::Contributor);
    let (mine, other, note) = (ulid::Ulid::new(), ulid::Ulid::new(), ulid::Ulid::new());
    b.d.team.state.as_mut().unwrap().note_tickets.insert(note, mine);
    let moved =
        b.record_by(&eve, ObjectId::from(note), 5, 0, project::note_body(other, "x".into()));
    assert_eq!(b.d.team_receive_record(moved), ApplyOutcome::Rejected);
    let entry =
        b.state().outbox.iter().find(|o| o.object == ObjectId::from(note).to_hex()).cloned();
    let entry = entry.expect("the leader queues the note's tombstone");
    assert_eq!(entry.body, project::note_tombstone(mine));
    assert_eq!(b.state().cas_revision(&ObjectId::from(note).to_hex()), Some(5), "over the head");
    assert!(b.state().tainted_tickets.contains(&other));
}

/// Cold review of T-1627 (NIT 5): a board whose own counter ran past the
/// range numbers its tickets within it, never from the counter past it.
#[test]
fn numbering_alone_stays_within_the_boards_range() {
    let mut b = Bed::owner().sharing();
    b.d.board.next_key = u64::MAX;
    b.d.team_number_solo();
    assert!(b.state().shared_next_key <= keys::MAX_KEY_NUMBER);
    assert!(b.state().canonical_keys.values().all(|n| *n <= keys::MAX_KEY_NUMBER));
}

/// A-H1 (T-1631): a certificate taken before its issuer's revocation
/// arrived never becomes a root of its own. Every directory is checked from
/// the pins this computer made itself, so when the revocation lands the
/// certificate its issuer signed past it falls with it.
#[test]
fn a_certificate_taken_before_its_issuers_revocation_falls_with_the_issuer() {
    let mut b = Bed::new();
    let me = b.local();
    let a = DeviceKeys::from_seed(*b.author.seed());
    let stolen = DeviceKeys::generate();
    let planted = DeviceKeys::generate();
    let board = b.board();
    let contributor = contributor(&me, "Dana");
    let certs = [
        SeatCert::sign(&a, board, stolen.public(), 0, 1),
        // Signed by the stolen computer at an epoch past its revocation.
        SeatCert::sign(&stolen, board, planted.public(), 2, 2),
    ];
    let first = seat_directory(
        &[
            owner_pin(&a, "Amit", true),
            owner_pin(&stolen, "Amit", true),
            owner_pin(&planted, "Amit", true),
            contributor.clone(),
        ],
        &certs,
        &[],
    );
    b.apply(b.record_by(&a, ObjectId(MEMBERS_OBJECT), 5, 0, first));
    assert!(b.state().verified_owners.contains_key(&planted.id().to_hex()), "taken at first");
    let pins: Vec<_> = b.state().trust_pins.keys().cloned().collect();
    assert_eq!(pins, vec![a.id().to_hex()], "a derived owner is never pinned");
    let revoke = SeatRevocation::sign(&a, board, stolen.id(), 1, 3).unwrap();
    let second = seat_directory(
        &[
            owner_pin(&a, "Amit", true),
            owner_pin(&stolen, "Amit", false),
            owner_pin(&planted, "Amit", false),
            contributor,
        ],
        &certs,
        &[revoke],
    );
    b.apply(b.record_by(&a, ObjectId(MEMBERS_OBJECT), 6, 0, second));
    let state = b.state();
    assert_eq!(state.membership_revision, 6, "the revocation's directory verified");
    let owners: Vec<_> = state.verified_owners.keys().cloned().collect();
    assert_eq!(owners, vec![a.id().to_hex()], "the planted computer fell with its issuer");
    assert!(!state.is_seat_owner(&planted.id()));
    // After a restart the pins are what was saved, never the owners.
    b.restart_state();
    assert_eq!(b.state().trust_pins.keys().cloned().collect::<Vec<_>>(), vec![a.id().to_hex()]);
}

/// A-H1 (T-1631): a `team.json` from before the pins, whose anchors are the
/// owners a chain derived, is seeded with only what it pinned itself.
#[test]
fn a_file_from_before_the_pins_seeds_them_from_what_it_pinned_itself() {
    let mut b = Bed::new();
    let derived = DeviceKeys::generate();
    {
        let state = b.d.team.state.as_mut().unwrap();
        state.trust_pins.clear();
        state.trust_anchors.insert(derived.id().to_hex(), derived.public());
    }
    b.restart_state();
    let pins: Vec<_> = b.state().trust_pins.keys().cloned().collect();
    assert_eq!(pins, vec![b.author.id().to_hex()], "the invite's owner, never a derived owner");
}

/// A-H2 (T-1631): a `team.json` from before T-1627 accepted a vault at a
/// revision and never noted its epoch. Nothing is minted or put over it
/// until the vault itself is read again from the board's first record; the
/// vault at that same revision is taken for what it covers.
#[test]
fn a_vault_whose_epoch_was_never_noted_is_read_again_before_any_mint() {
    let mut b = Bed::owner();
    let me = b.local();
    let object = ObjectId(SEAT_VAULT_OBJECT);
    {
        let state = b.d.team.state.as_mut().unwrap();
        state.remember_revision(&object.to_hex(), 3);
        state.seat_vault_epoch = None;
        state.cursor = 7;
    }
    b.d.team.head_seq = Some(7);
    b.d.team_heal_vault();
    assert!(b.d.team.vault.is_none(), "no key minted over an unread vault");
    assert!(b.state().staged_seat_keys.is_empty());
    assert_eq!(b.state().cursor, 0, "the board is read again from its first record");
    b.d.team.head_seq = Some(7);
    b.d.team.state.as_mut().unwrap().cursor = 7;
    b.d.team_heal_vault();
    assert!(b.d.team.vault.is_none(), "still none while the vault is unread");
    // The vault at the revision already accepted: its epoch, and its key.
    let held = SeatKey::generate();
    let w = crypto::wrap_seat_key(&held, 0, b.board(), &me, &me.public());
    let vault = SharedSeatVault {
        epoch: 0,
        wraps: vec![serde_json::from_value(serde_json::to_value(&w).unwrap()).unwrap()],
    };
    let key0 = b.state().key(0).unwrap();
    let record =
        b.sealed(&me, &key0, 0, object, 3, &RecordBody::new(SharedObject::SeatVault(vault)));
    assert_eq!(b.d.team_apply_record(&record), ApplyOutcome::Applied);
    assert_eq!(b.state().seat_vault_epoch, Some(0));
    assert_eq!(b.state().seat_key(0), Some(held));
    // Lost here now: established, so a holder hands it over; none is minted.
    b.d.team.state.as_mut().unwrap().seat_keys.clear();
    b.d.team_heal_vault();
    assert!(b.d.team.vault.is_none());
}

/// A-M2 (T-1631): a ticket made here whose provisional key's directory is
/// already on disk, holding another ticket or nothing readable, takes a
/// wider key before anything is written (a duplicate's key is minted the
/// same way); its own directory keeps its key.
#[test]
fn a_provisional_key_whose_directory_holds_another_ticket_is_widened() {
    let mut b = Bed::owner().sharing();
    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    let mine = ulid::Ulid::new();
    let narrow = mesimon_core::team::provisional_key(mine);
    let other = ulid::Ulid::new();
    let dir = b.d.paths.board_dir.join("board/tickets").join(&narrow);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ticket.toml"), format!("id = \"{other}\"\n")).unwrap();
    let key = b.d.team_mint_key(mine).unwrap();
    assert_ne!(key, narrow, "another ticket's directory");
    assert!(mesimon_core::team::is_provisional_key_of(&key, mine) && key.len() > narrow.len());
    // Nothing readable in it: never written over either.
    std::fs::remove_file(dir.join("ticket.toml")).unwrap();
    assert_ne!(b.d.team_mint_key(mine).unwrap(), narrow);
    // Its own directory: the narrow key is its own.
    std::fs::write(dir.join("ticket.toml"), format!("id = \"{mine}\"\n")).unwrap();
    assert_eq!(b.d.team_mint_key(mine).unwrap(), narrow);
}

/// A-M3 (T-1631): an incoming create that wrote its ticket's directory
/// before `save_columns` failed finds its own directory on the retry and
/// finishes, rather than waiting for good.
#[test]
fn an_incoming_create_whose_columns_save_failed_finishes_on_its_retry() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    let columns = b.d.paths.board_dir.join("board/columns.toml");
    let _ = std::fs::remove_file(&columns);
    std::fs::create_dir_all(&columns).unwrap();
    let record = b.record(t, 1, 0, ticket("arrives"));
    assert_eq!(b.d.team_apply_record(&record), ApplyOutcome::Deferred);
    assert!(b.d.board.ticket(t).is_none());
    let key = mesimon_core::team::provisional_key(t);
    assert_eq!(store::key_dir(&b.d.paths, &key), store::KeyDir::Holds(t), "its own, on disk");
    std::fs::remove_dir(&columns).unwrap();
    assert_eq!(b.d.team_apply_record(&record), ApplyOutcome::Applied);
    assert_eq!(b.d.board.ticket(t).unwrap().title, "arrives");
}

/// A-M4 (T-1631): a ticket a failed rename left aside is written by no
/// one here (a note, an edit, a teammate's record) until its directory
/// lands; then it carries the key its file names and writes go again.
#[test]
fn a_ticket_left_aside_by_a_rename_takes_no_write_until_it_lands() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("renamed")));
    let (key, base) = rename_half_done(&b, t);
    std::fs::create_dir_all(base.join("T-9")).unwrap();
    b.d.team.stranded.insert(t);
    let refused = b.d.write_note(t, None, "words".into(), None, &Principal::Local);
    assert!(matches!(refused, Response::Err { ref message } if message == STRANDED), "{refused:?}");
    assert!(b.d.save_ticket_change(t, |t| t.title = "edited".into()).is_err());
    assert_eq!(b.d.team_apply_record(&b.record(t, 2, 0, ticket("theirs"))), ApplyOutcome::Deferred);
    assert!(!base.join(&key).exists(), "no second directory under the old key");
    b.d.team_land_stranded();
    assert!(b.d.ticket_stranded(t), "its key is still taken");
    std::fs::remove_dir(base.join("T-9")).unwrap();
    b.d.team_land_stranded();
    assert!(!b.d.ticket_stranded(t));
    assert_eq!(b.d.board.ticket(t).unwrap().short_key, "T-9");
    let written = b.d.write_note(t, None, "words".into(), None, &Principal::Local);
    assert!(matches!(written, Response::NoteWritten { .. }), "{written:?}");
}

/// A-M5 (T-1631): a `team.json` from before `note_tickets` binds every note
/// on the board to its ticket at start, and a tombstone emitted for a note
/// binds it too, saved, so a later record cannot carry it to another ticket.
#[test]
fn an_upgraded_file_binds_its_notes_and_a_tombstone_keeps_the_binding() {
    let mut b = Bed::new();
    let (t, n, gone) = (ulid::Ulid::new(), ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 1, 0, ticket("current")));
    b.apply(b.record(n, 1, 0, project::note_body(t, "kept".into())));
    b.apply(b.record(gone, 1, 0, project::note_body(t, "deleted".into())));
    b.d.team.state.as_mut().unwrap().note_tickets.clear();
    b.d.team_backfill_note_tickets();
    assert_eq!(b.state().note_tickets.get(&n), Some(&t), "backfilled from the board");
    // Deleted here before it was bound: its tombstone binds it.
    b.d.team.state.as_mut().unwrap().note_tickets.clear();
    b.d.board.ticket_mut(t).unwrap().notes.retain(|m| m.id != gone);
    b.d.team_after_broadcast();
    assert!(b.outbound(ObjectId::from(gone)).is_some(), "the tombstone goes");
    assert_eq!(b.state().note_tickets.get(&gone), Some(&t));
    assert!(b.d.team_save());
    b.restart_state();
    assert_eq!(b.state().note_tickets.get(&gone), Some(&t), "saved");
}

/// A-M6 (T-1631): a note naming two 9 MiB files from one author outside
/// the seat finishes: the author's share holds both.
#[test]
fn an_authors_share_holds_a_note_with_two_large_files() {
    use mesimon_core::attachment::{Attachment, FileType, Kind};
    let mut b = Bed::new();
    let eve = DeviceKeys::generate();
    b.with_writer(&eve, Role::Contributor);
    let dir = attachment_sync::stage_dir(&b.d.paths.state_dir);
    std::fs::create_dir_all(&dir).unwrap();
    // One 9 MiB file staged whole, the second all but its last chunk.
    let mut filler = eve.id().0.to_vec();
    filler.resize(18 * 1024 * 1024 - 64 * 1024, 0);
    std::fs::write(dir.join("filler"), &filler).unwrap();
    let bytes = vec![5u8; 64];
    let meta = Attachment {
        id: ulid::Ulid::new(),
        kind: Kind::File { name: "b.bin".into(), mime_type: FileType::Unknown },
        bytes: bytes.len(),
        width: 0,
        height: 0,
    };
    let m = attachment_sync::manifest(&meta, &bytes);
    let named = attachment_sync::read_manifest(&m).unwrap();
    let object = attachment_sync::chunk_object(eve.id(), &named.sha256, 0);
    let r = b.record_by(&eve, object, 1, 0, attachment_sync::chunk_body(&m, &bytes, 0));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied, "within the author's share");
}

/// A-M6 (T-1631): a kept copy is reused only for an author who sent its
/// bytes or this seat: another author naming the digest gets nothing from
/// it. One still short of its bytes once the read caught up reads the board
/// again, at most so often, and a chunk read again at the revision already
/// taken is staged once more while it is awaited.
#[test]
fn a_kept_copy_is_reused_only_by_its_provenance_and_a_missing_chunk_is_read_again() {
    use mesimon_core::attachment::{Attachment, FileType, Kind};
    let mut b = Bed::new();
    let eve = DeviceKeys::generate();
    b.with_writer(&eve, Role::Contributor);
    let bytes = vec![9u8; 64];
    let file = |id| Attachment {
        id,
        kind: Kind::File { name: "c.bin".into(), mime_type: FileType::Unknown },
        bytes: bytes.len(),
        width: 0,
        height: 0,
    };
    let meta = file(ulid::Ulid::new());
    let m = attachment_sync::manifest(&meta, &bytes);
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("first")));
    let key = b.d.board.ticket(t).unwrap().short_key.clone();
    crate::attachments::save(&b.d.paths, &key, &meta, &bytes).unwrap();
    {
        let state = b.d.team.state.as_mut().unwrap();
        state.assembled.insert(m.sha256.clone(), (t, meta.id));
        state.assembled_by.insert(m.sha256.clone(), [b.author.id().to_hex()].into());
    }
    let u = ulid::Ulid::new();
    b.apply(b.record(u, 1, 0, ticket("eve's")));
    let theirs = file(ulid::Ulid::new());
    let m2 = attachment_sync::manifest(&theirs, &bytes);
    b.d.team.state.as_mut().unwrap().awaiting_attachments.push(
        crate::team::state::AwaitingAttachment {
            ticket: u,
            note: ulid::Ulid::new(),
            author: eve.id().to_hex(),
            manifest: m2.clone(),
        },
    );
    b.d.team_assemble_attachments();
    let ukey = b.d.board.ticket(u).unwrap().short_key.clone();
    assert!(crate::attachments::read(&b.d.paths, &ukey, theirs.id).is_err(), "not drawn out");
    assert_eq!(b.state().awaiting_attachments.len(), 1, "waits for eve's own chunks");
    // Caught up and still short: read again, once per window.
    b.d.team.state.as_mut().unwrap().cursor = 9;
    b.d.team.head_seq = Some(9);
    b.d.team_refetch_chunks();
    assert_eq!(b.state().cursor, 0, "the board is read again");
    b.d.team.state.as_mut().unwrap().cursor = 9;
    b.d.team_refetch_chunks();
    assert_eq!(b.state().cursor, 9, "not again within the window");
    // Eve's chunk at a revision already taken, its bytes let go: staged
    // again because it is awaited, and the file assembles.
    let named = attachment_sync::read_manifest(&m2).unwrap();
    let object = attachment_sync::chunk_object(eve.id(), &named.sha256, 0);
    b.d.team.state.as_mut().unwrap().remember_revision(&object.to_hex(), 1);
    let r = b.record_by(&eve, object, 1, 0, attachment_sync::chunk_body(&m2, &bytes, 0));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    let (_, back) = crate::attachments::read(&b.d.paths, &ukey, theirs.id).unwrap();
    assert_eq!(back, bytes);
    assert!(b.state().awaiting_attachments.is_empty());
    assert!(b.state().assembled_by[&m2.sha256].contains(&eve.id().to_hex()), "its provenance");
    // Not awaited any more: the same revision again is refused.
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Rejected);
}

/// Review of T-1631 (A-M4): a rename left aside survives a restart, found
/// on disk by its directory; while it is aside no picture, note with
/// pictures, attachment, archive or snooze reaches it; landed, a ticket the
/// load never read is on the board from its own file.
#[test]
fn a_rename_left_aside_before_a_restart_is_stranded_and_lands_onto_the_board() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("renamed")));
    let (key, base) = rename_half_done(&b, t);
    std::fs::create_dir_all(base.join("T-9")).unwrap();
    // A restart: nothing in memory says so; the directory does.
    b.d.team.stranded.clear();
    b.d.team_restore_stranded();
    assert!(b.d.ticket_stranded(t), "found aside on disk");
    let owner = crate::attachments::Owner::Grant("g".into());
    let with = b.d.save_note_with_attachments(
        &owner,
        t,
        None,
        "words".into(),
        vec![ulid::Ulid::new()],
        None,
        &Principal::Local,
    );
    assert!(matches!(with, Response::Err { ref message } if message == STRANDED), "{with:?}");
    let pictures = b.d.with_pictures(
        &owner,
        mesimon_core::seat::SeatKey::primary(t),
        "see".into(),
        &[ulid::Ulid::new()],
        |_, _| (),
        |_| false,
    );
    assert_eq!(pictures.err().as_deref(), Some(STRANDED));
    assert!(matches!(b.d.archive_ticket(t, &Principal::Local), Response::Err { .. }));
    assert!(matches!(b.d.snooze_ticket(t, u64::MAX, false), Response::Err { .. }));
    assert!(!b.d.board.ticket(t).unwrap().is_archived());
    let file = mesimon_core::attachment::Attachment {
        id: ulid::Ulid::new(),
        kind: mesimon_core::attachment::Kind::File {
            name: "x.bin".into(),
            mime_type: mesimon_core::attachment::FileType::Unknown,
        },
        bytes: 1,
        width: 0,
        height: 0,
    };
    let manifest = attachment_sync::manifest(&file, &[1]);
    b.d.team.state.as_mut().unwrap().awaiting_attachments.push(
        crate::team::state::AwaitingAttachment {
            ticket: t,
            note: ulid::Ulid::new(),
            author: b.author.id().to_hex(),
            manifest: manifest.clone(),
        },
    );
    // Its only chunk arrives while the ticket is aside.
    let named = attachment_sync::read_manifest(&manifest).unwrap();
    let chunk = attachment_sync::chunk_object(b.author.id(), &named.sha256, 0);
    let SharedObject::AttachmentChunk(body) =
        attachment_sync::chunk_body(&manifest, &[1], 0).object
    else {
        panic!("a chunk")
    };
    let stage = attachment_sync::stage_dir(&b.d.paths.state_dir);
    attachment_sync::stage(&stage, chunk, b.author.id(), &body).unwrap();
    b.d.team_assemble_attachments();
    assert_eq!(b.state().awaiting_attachments.len(), 1, "waits for the directory");
    assert!(!base.join(&key).exists(), "nothing under the old key");
    // The load never read it; it lands onto the board from the tick, signed
    // out and unshared as this bed is, and what waited on it finishes.
    b.d.board.tickets.retain(|x| x.id != t);
    std::fs::remove_dir(base.join("T-9")).unwrap();
    assert!(!b.d.team.signed_in());
    b.d.team_tick();
    assert!(!b.d.ticket_stranded(t));
    assert_eq!(b.d.board.ticket(t).map(|x| x.short_key.as_str()), Some("T-9"));
    assert!(b.state().awaiting_attachments.is_empty(), "assembled once landed");
    let (_, back) = crate::attachments::read(&b.d.paths, "T-9", file.id).unwrap();
    assert_eq!(back, vec![1]);
    let saved = TeamState::load(&b.d.paths.team_file()).unwrap().unwrap();
    assert!(saved.awaiting_attachments.is_empty(), "and saved so");
}

/// Review of T-1631 (A-M2): a sole owner's next number skips one whose
/// directory is on disk; the whole ULID is the last width tried; and a
/// ticket made where the key's directory is another's is refused before
/// anything is written or cleaned up.
#[test]
fn a_mint_never_takes_a_key_whose_directory_is_on_disk() {
    let plant = |b: &Bed, key: &str, id: ulid::Ulid| {
        let dir = b.d.paths.board_dir.join("board/tickets").join(key);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ticket.toml"), format!("id = \"{id}\"\n")).unwrap();
    };
    let other = ulid::Ulid::new();
    // A sole owner: the number whose directory is held is passed over.
    let mut b = Bed::owner().sharing();
    let next = b.d.team_pick_number().unwrap();
    plant(&b, &keys::canonical_key(next), other);
    let minted = b.d.team_mint_key(ulid::Ulid::new()).unwrap();
    assert_ne!(minted, keys::canonical_key(next), "a held directory is a taken number");
    // Every narrower provisional key held: the whole ULID.
    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    let mine = ulid::Ulid::new();
    for width in [8, 10, 12, 16, 20] {
        plant(&b, &mesimon_core::team::provisional_key_wide(mine, width), other);
    }
    assert_eq!(
        b.d.team_free_provisional_key(mine),
        mesimon_core::team::provisional_key_wide(mine, 26)
    );
    // Off a shared board: the counter's next key held on disk is refused,
    // and the other ticket's directory is never touched.
    let mut b = Bed::new();
    let next = format!("{}{}", mesimon_core::board::KEY_PREFIX, b.d.board.next_key + 1);
    plant(&b, &next, other);
    let column = b.d.board.sorted_columns()[0].name.clone();
    let made = b.d.create_ticket(&Principal::Local, column.clone(), "new".into(), None, None);
    assert!(matches!(made, Response::Err { ref message } if message.contains("held on disk")));
    let file = b.d.paths.board_dir.join("board/tickets").join(&next).join("ticket.toml");
    assert_eq!(std::fs::read_to_string(file).unwrap(), format!("id = \"{other}\"\n"));
    let again = b.d.create_ticket(&Principal::Local, column, "new".into(), None, None);
    assert!(matches!(again, Response::Created { .. }), "the next key is free: {again:?}");
}

// ---- Astra round 3 (T-1636) -------------------------------------------------

/// A-H1 (T-1636): a seat device whose admission a late revocation of its
/// issuer invalidates keeps no tenure, so no key it wrapped is opened as
/// the seat's word; re-admitted later, it enters at the later epoch.
#[test]
fn a_tenure_whose_admission_no_longer_holds_opens_no_key() {
    let mut b = Bed::new();
    let me = b.local();
    let a = DeviceKeys::from_seed(*b.author.seed());
    let stolen = DeviceKeys::generate();
    let planted = DeviceKeys::generate();
    let board = b.board();
    let contributor = contributor(&me, "Dana");
    let mut certs = vec![
        SeatCert::sign(&a, board, stolen.public(), 0, 1),
        SeatCert::sign(&stolen, board, planted.public(), 2, 2),
    ];
    let first = seat_directory(
        &[
            owner_pin(&a, "Amit", true),
            owner_pin(&stolen, "Amit", true),
            owner_pin(&planted, "Amit", true),
            contributor.clone(),
        ],
        &certs,
        &[],
    );
    b.apply(b.record_by(&a, ObjectId(MEMBERS_OBJECT), 5, 0, first));
    assert_eq!(b.state().seat_tenure[&planted.id().to_hex()].from, 2, "taken at first");
    // The revocation of its issuer arrives late, cutting before epoch 2.
    let revoke = SeatRevocation::sign(&a, board, stolen.id(), 1, 3).unwrap();
    let second = seat_directory(
        &[
            owner_pin(&a, "Amit", true),
            owner_pin(&stolen, "Amit", false),
            owner_pin(&planted, "Amit", false),
            contributor.clone(),
        ],
        &certs,
        std::slice::from_ref(&revoke),
    );
    b.apply(b.record_by(&a, ObjectId(MEMBERS_OBJECT), 6, 0, second));
    assert_eq!(b.state().membership_revision, 6);
    assert!(!b.state().seat_tenure.contains_key(&planted.id().to_hex()), "no tenure left");
    let k2 = BoardKey::generate();
    let wrap = crypto::wrap(&k2, 2, board, &planted, &me.public());
    assert!(!b.d.team_historical_unwrap(&wrap), "its wrap is not the seat's word");
    assert!(b.state().key(2).is_none());
    // The genesis owner certifies it again at epoch 4: it enters there.
    certs.push(SeatCert::sign(&a, board, planted.public(), 4, 4));
    let third = seat_directory(
        &[
            owner_pin(&a, "Amit", true),
            owner_pin(&stolen, "Amit", false),
            owner_pin(&planted, "Amit", true),
            contributor,
        ],
        &certs,
        &[revoke],
    );
    b.apply(b.record_by(&a, ObjectId(MEMBERS_OBJECT), 7, 0, third));
    assert_eq!(b.state().seat_tenure[&planted.id().to_hex()].from, 4, "the later admission");
    assert!(!b.d.team_historical_unwrap(&wrap), "still not for epoch 2");
    let k4 = BoardKey::generate();
    assert!(b.d.team_historical_unwrap(&crypto::wrap(&k4, 4, board, &planted, &me.public())));
}

/// A-H2 (T-1636): an upgraded sole owner whose vault coverage was never
/// noted reads the vault again at its accepted revision. That vault was
/// signed by the co-owner it has just revoked: it is taken all the same,
/// for its coverage and the wraps the signer's tenure certified, so the
/// seat key's rotation is not stalled. A newer revision from it is not.
#[test]
fn a_vault_signed_by_a_revoked_owner_is_read_again_for_its_coverage() {
    let mut b = Bed::owner();
    let me = b.local();
    let mini = DeviceKeys::generate();
    let object = ObjectId(SEAT_VAULT_OBJECT);
    let board = b.board();
    {
        let state = b.d.team.state.as_mut().unwrap();
        state.remember_revision(&object.to_hex(), 3);
        state.seat_vault_epoch = None;
        state.verified_members.insert(mini.id().to_hex(), owner_pin(&mini, "Mini", false));
        state.seat_tenure.insert(
            mini.id().to_hex(),
            crate::team::verify::Tenure { public: mini.public(), from: 0, until: 1 },
        );
        state.cut(&mini.id().to_hex(), 1);
    }
    let held = SeatKey::generate();
    let w = crypto::wrap_seat_key(&held, 0, board, &mini, &me.public());
    let vault = SharedSeatVault {
        epoch: 0,
        wraps: vec![serde_json::from_value(serde_json::to_value(&w).unwrap()).unwrap()],
    };
    let body = RecordBody::new(SharedObject::SeatVault(vault));
    // What was accepted at revision 3 is retained by its digest (T-1653,
    // A-H7): the record read again is compared with it.
    retain_vault(&mut b, 3, &body);
    let key0 = b.state().key(0).unwrap();
    let newer = b.sealed(&mini, &key0, 0, object, 4, &body);
    assert_eq!(b.d.team_apply_record(&newer), ApplyOutcome::Rejected, "a newer one is not");
    // Sealed at an epoch its signer's tenure does not cover (review of
    // T-1636): not the record it signed as an owner.
    let key1 = BoardKey::generate();
    b.d.team.state.as_mut().unwrap().add_key(1, &key1);
    let late = b.sealed(&mini, &key1, 1, object, 3, &body);
    assert_eq!(b.d.team_apply_record(&late), ApplyOutcome::Rejected, "past its tenure");
    let record = b.sealed(&mini, &key0, 0, object, 3, &body);
    assert_eq!(b.d.team_apply_record(&record), ApplyOutcome::Applied);
    assert_eq!(b.state().seat_vault_epoch, Some(0), "its coverage is known");
    assert_eq!(b.state().seat_key(0), Some(held), "and its key, by the signer's tenure");
}

fn retain_vault(b: &mut Bed, revision: u64, body: &RecordBody) {
    let object = ObjectId(SEAT_VAULT_OBJECT).to_hex();
    let state = b.d.team.state.as_mut().unwrap();
    state.remember_revision(&object, revision);
    state.published.insert(
        object,
        Published {
            revision,
            digest: crate::team::project::digest(body),
            ticket_scalars: None,
            kind: "seat_vault".into(),
            by: None,
        },
    );
}

/// A-H7 (T-1653): a vault read again at the revision already accepted is
/// taken only as the very contents taken then. Another body at that
/// revision, from the revoked signer, changes no key and no coverage. With
/// the revision alone kept (no digest), the revoked signer is refused and a
/// current owner's vault is what recovers it.
#[test]
fn a_recovered_vault_must_match_the_digest_taken() {
    let setup = |b: &mut Bed, mini: &DeviceKeys| {
        let state = b.d.team.state.as_mut().unwrap();
        state.seat_vault_epoch = None;
        state.verified_members.insert(mini.id().to_hex(), owner_pin(mini, "Mini", false));
        state.seat_tenure.insert(
            mini.id().to_hex(),
            crate::team::verify::Tenure { public: mini.public(), from: 0, until: 1 },
        );
        state.cut(&mini.id().to_hex(), 1);
    };
    let vault_of = |b: &Bed, sender: &DeviceKeys, key: &SeatKey| {
        let me = b.local();
        let w = crypto::wrap_seat_key(key, 0, b.board(), sender, &me.public());
        RecordBody::new(SharedObject::SeatVault(SharedSeatVault {
            epoch: 0,
            wraps: vec![serde_json::from_value(serde_json::to_value(&w).unwrap()).unwrap()],
        }))
    };
    let object = ObjectId(SEAT_VAULT_OBJECT);

    // E10: the body taken at revision 3 is retained; another one at 3 is not it.
    let mut b = Bed::owner();
    let mini = DeviceKeys::generate();
    setup(&mut b, &mini);
    let taken = vault_of(&b, &mini, &SeatKey::generate());
    retain_vault(&mut b, 3, &taken);
    let forged = vault_of(&b, &mini, &SeatKey::generate());
    let key0 = b.state().key(0).unwrap();
    let record = b.sealed(&mini, &key0, 0, object, 3, &forged);
    let before = b.state().clone();
    assert_eq!(b.d.team_apply_record(&record), ApplyOutcome::Rejected, "another body");
    assert_eq!(b.state().seat_vault_epoch, None, "no coverage taken");
    assert_eq!(b.state().seat_key(0), before.seat_key(0), "no key taken");
    assert_eq!(b.state().published, before.published, "the digest kept");

    // E12: only the revision is kept: the revoked signer recovers nothing.
    let mut b = Bed::owner();
    let mini = DeviceKeys::generate();
    setup(&mut b, &mini);
    b.d.team.state.as_mut().unwrap().remember_revision(&object.to_hex(), 3);
    let body = vault_of(&b, &mini, &SeatKey::generate());
    let key0 = b.state().key(0).unwrap();
    let record = b.sealed(&mini, &key0, 0, object, 3, &body);
    assert_ne!(b.d.team_apply_record(&record), ApplyOutcome::Applied, "revision alone");
    assert_eq!(b.state().seat_vault_epoch, None);
    // ... while a current owner's vault at that revision recovers it.
    let me = b.local();
    let held = SeatKey::generate();
    let own = vault_of(&b, &me, &held);
    let record = b.sealed(&me, &key0, 0, object, 3, &own);
    assert_eq!(b.d.team_apply_record(&record), ApplyOutcome::Applied, "a current owner");
    assert_eq!(b.state().seat_vault_epoch, Some(0));
    assert_eq!(b.state().seat_key(0), Some(held));
}

/// A-M4 (T-1636): a ticket left aside by a failed rename and not on the
/// board after a restart is not gone: no tombstone is published for it.
/// Gone for real, it is.
#[test]
fn a_stranded_ticket_off_the_board_is_never_published_as_deleted() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("aside")));
    assert!(b.state().published.contains_key(&ObjectId::from(t).to_hex()));
    b.d.board.tickets.retain(|x| x.id != t);
    b.d.team.stranded.insert(t);
    b.d.team_after_broadcast();
    assert!(b.outbound(ObjectId::from(t)).is_none(), "no deletion while it is aside");
    assert!(b.state().published.contains_key(&ObjectId::from(t).to_hex()));
    b.d.team.stranded.clear();
    b.d.team_after_broadcast();
    let stone = b.outbound(ObjectId::from(t)).expect("gone for real");
    assert!(matches!(stone.object, SharedObject::Ticket(ref s) if s.deleted));
}

/// A-M4 (T-1636): a tainted ticket landed from a rename left aside takes
/// the owner-only policy the state keeps before it is on the board or any
/// start replays, and its landed file says so too.
#[test]
fn a_landed_ticket_takes_its_saved_taint_before_it_is_on_the_board() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("tainted")));
    {
        let live = b.d.board.ticket_mut(t).unwrap();
        live.execution_policy = ExecutionPolicy::LocalAutomation;
        let live = live.clone();
        store::save_ticket(&b.d.paths, &live).unwrap();
    }
    b.d.team.state.as_mut().unwrap().tainted_tickets.insert(t);
    rename_half_done(&b, t);
    // A restart: the load never read it.
    b.d.board.tickets.retain(|x| x.id != t);
    b.d.team.stranded.clear();
    b.d.team_restore_stranded();
    let landed = b.d.board.ticket(t).expect("landed");
    assert_eq!(landed.short_key, "T-9");
    assert_eq!(landed.execution_policy, ExecutionPolicy::OwnerOnly, "never local automation");
    let file = store::load_ticket_by_key(&b.d.paths, "T-9").unwrap();
    assert_eq!(file.execution_policy, ExecutionPolicy::OwnerOnly, "and saved so");
}

/// A-M6 (T-1636): the reads again for missing chunks are counted per
/// awaited attachment. One that never completes spends its own three; a
/// later note's attachment still gets its reads. An attachment whose ticket
/// is gone from here is retired rather than left waiting.
#[test]
fn one_incomplete_attachment_never_spends_a_later_ones_reads_again() {
    use mesimon_core::attachment::{Attachment, FileType, Kind};
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("files")));
    let awaiting = |bytes: &[u8], ticket: ulid::Ulid| {
        let meta = Attachment {
            id: ulid::Ulid::new(),
            kind: Kind::File { name: "f.bin".into(), mime_type: FileType::Unknown },
            bytes: bytes.len(),
            width: 0,
            height: 0,
        };
        crate::team::state::AwaitingAttachment {
            ticket,
            note: ulid::Ulid::new(),
            author: DeviceKeys::generate().id().to_hex(),
            manifest: attachment_sync::manifest(&meta, bytes),
        }
    };
    let read_again = |b: &mut Bed| {
        b.d.team.state.as_mut().unwrap().cursor = 9;
        b.d.team.head_seq = Some(9);
        b.d.team.chunk_refetch = None;
        b.d.team_refetch_chunks();
        b.state().cursor == 0
    };
    let hopeless = awaiting(&[1; 8], t);
    b.d.team.state.as_mut().unwrap().awaiting_attachments.push(hopeless.clone());
    for _ in 0..3 {
        assert!(read_again(&mut b));
    }
    assert!(!read_again(&mut b), "its own three are spent");
    let later = awaiting(&[2; 8], t);
    b.d.team.state.as_mut().unwrap().awaiting_attachments.push(later.clone());
    assert!(read_again(&mut b), "a later attachment is still read again");
    let key = (hopeless.author.clone(), hopeless.manifest.sha256.clone());
    assert_eq!(b.d.team.chunk_tries[&key], 3, "the spent one is not counted again");
    // Its ticket gone from here: retired, not kept waiting.
    let elsewhere = awaiting(&[3; 8], ulid::Ulid::new());
    b.d.team.state.as_mut().unwrap().awaiting_attachments.push(elsewhere.clone());
    b.d.team_assemble_attachments();
    assert!(!b.state().awaiting_attachments.contains(&elsewhere));
    assert_eq!(b.state().awaiting_attachments.len(), 2);
}

/// A-M6 (T-1636): a deleted note's awaited attachments are let go.
#[test]
fn a_deleted_note_lets_go_of_its_awaited_attachments() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    let n = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("noted")));
    b.apply(b.record(n, 1, 0, project::note_body(t, "a note".into())));
    let file = mesimon_core::attachment::Attachment {
        id: ulid::Ulid::new(),
        kind: mesimon_core::attachment::Kind::File {
            name: "x.bin".into(),
            mime_type: mesimon_core::attachment::FileType::Unknown,
        },
        bytes: 4,
        width: 0,
        height: 0,
    };
    b.d.team.state.as_mut().unwrap().awaiting_attachments.push(
        crate::team::state::AwaitingAttachment {
            ticket: t,
            note: n,
            author: b.author.id().to_hex(),
            manifest: attachment_sync::manifest(&file, &[0; 4]),
        },
    );
    b.apply(b.record(n, 2, 0, project::note_tombstone(t)));
    assert!(b.state().awaiting_attachments.is_empty());
}

/// A-M7 (T-1636): a key filed below the longest a teammate takes is never
/// projected: the column is re-keyed in its order first and the moved
/// tickets are saved, so no record falls back to the front of the board.
#[test]
fn an_order_past_the_wire_limit_is_rebalanced_before_it_is_projected() {
    let mut b = Bed::new();
    let (first, second) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(first, 1, 0, ticket("first")));
    b.apply(b.record(second, 1, 0, ticket("second")));
    let longest = "z".repeat(mesimon_core::fracindex::MAX_LEN);
    let below = mesimon_core::fracindex::between(&longest, "");
    b.d.board.ticket_mut(first).unwrap().order = longest;
    b.d.board.ticket_mut(second).unwrap().order = below;
    b.d.team_after_broadcast();
    for (_, body) in b.d.team_projection() {
        if let SharedObject::Ticket(t) = body.object {
            assert!(mesimon_core::fracindex::is_valid(&t.order), "{} bytes", t.order.len());
        }
    }
    let (a, z) = (b.d.board.ticket(first).unwrap(), b.d.board.ticket(second).unwrap());
    assert!(a.order < z.order, "the order it showed");
    let saved = store::load_ticket_by_key(&b.d.paths, &z.short_key).unwrap();
    assert_eq!(saved.order, z.order, "saved");
}

/// Review of T-1636 (A-H1): a poison certificate a co-owner signed, dating
/// another device near `u32::MAX`, is saved as that device's entry while it
/// holds; once the founder cuts the co-owner and certifies the device at 1,
/// the device's tenure is from 1, never held up at the poison's date.
#[test]
fn a_poisoned_entry_date_gives_way_to_the_founders_certificate() {
    let mut b = Bed::new();
    let me = b.local();
    let a = DeviceKeys::from_seed(*b.author.seed());
    let rogue = DeviceKeys::generate();
    let c = DeviceKeys::generate();
    let board = b.board();
    let contributor = contributor(&me, "Dana");
    let mut certs = vec![
        SeatCert::sign(&a, board, rogue.public(), 0, 1),
        SeatCert::sign(&rogue, board, c.public(), u32::MAX - 1, 2),
    ];
    let first = seat_directory(
        &[
            owner_pin(&a, "Amit", true),
            owner_pin(&rogue, "Amit", true),
            owner_pin(&c, "Amit", true),
            contributor.clone(),
        ],
        &certs,
        &[],
    );
    b.apply(b.record_by(&a, ObjectId(MEMBERS_OBJECT), 5, 0, first));
    assert_eq!(b.state().seat_tenure[&c.id().to_hex()].from, u32::MAX - 1, "the poison saved");
    certs.push(SeatCert::sign(&a, board, c.public(), 1, 3));
    let cut = SeatRevocation::sign(&a, board, rogue.id(), 1, 4).unwrap();
    let second = seat_directory(
        &[
            owner_pin(&a, "Amit", true),
            owner_pin(&rogue, "Amit", false),
            owner_pin(&c, "Amit", true),
            contributor,
        ],
        &certs,
        &[cut],
    );
    b.apply(b.record_by(&a, ObjectId(MEMBERS_OBJECT), 6, 0, second));
    assert_eq!(b.state().membership_revision, 6);
    assert_eq!(b.state().seat_tenure[&c.id().to_hex()].from, 1, "the founder's certificate");
    let k1 = BoardKey::generate();
    assert!(b.d.team_historical_unwrap(&crypto::wrap(&k1, 1, board, &c, &me.public())));
}

/// Review of T-1636 (A-M6): a note edited so it no longer names a file lets
/// that file's wait go, and a read again for missing chunks first settles
/// what waits on a ticket no longer here, so it never reads the board again
/// for it.
#[test]
fn an_edited_note_and_a_gone_ticket_leave_nothing_waiting() {
    use mesimon_core::attachment::{Attachment, FileType, Kind};
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    let n = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("noted")));
    let file = |bytes: &[u8]| {
        let meta = Attachment {
            id: ulid::Ulid::new(),
            kind: Kind::File { name: "f.bin".into(), mime_type: FileType::Unknown },
            bytes: bytes.len(),
            width: 0,
            height: 0,
        };
        attachment_sync::manifest(&meta, bytes)
    };
    let (kept, dropped) = (file(&[1; 8]), file(&[2; 8]));
    let body = |manifests: Vec<_>| project::note_body_with(t, "files".into(), manifests);
    b.apply(b.record(n, 1, 0, body(vec![kept.clone(), dropped.clone()])));
    assert_eq!(b.state().awaiting_attachments.len(), 2);
    b.apply(b.record(n, 2, 0, body(vec![kept.clone()])));
    let waiting: Vec<_> =
        b.state().awaiting_attachments.iter().map(|a| a.manifest.clone()).collect();
    assert_eq!(waiting, vec![kept], "the dropped file no longer waits");
    // Its ticket gone from here: the read again settles it, and reads nothing.
    b.d.board.tickets.retain(|x| x.id != t);
    b.d.team.state.as_mut().unwrap().cursor = 9;
    b.d.team.head_seq = Some(9);
    b.d.team_refetch_chunks();
    assert!(b.state().awaiting_attachments.is_empty());
    assert_eq!(b.state().cursor, 9, "the board is not read again for it");
}

// ---- a crown's proposed setup change (T-1573, R9, R13) -----------------------

impl Bed {
    /// A crowned ticket holding an open proposal of `changes`, its body on
    /// this computer, as `propose_change` leaves it. Returns the hand's id.
    fn proposal_on(&mut self, crown: ulid::Ulid, changes: serde_json::Value) -> String {
        use mesimon_core::person_hand::{AskSpec, AskState, OpenHand};
        use mesimon_core::proposal::{self, Doc, Input, World};
        if self.d.board.ticket(crown).is_none() {
            let mut t = crate::server::queued_person_push_tests::worker_ticket(crown, "TODO", "a");
            t.short_key = "T-90".into();
            store::save_ticket(&self.d.paths, &t).unwrap();
            self.d.board.tickets.push(t);
        }
        self.d.board.crown = Some(crown);
        let world = World {
            board: &self.d.board,
            machine: &self.d.machine_tiers.value,
            global: Doc::default(),
            doc: Doc::default(),
        };
        let changes = changes.as_array().unwrap().clone();
        let built = proposal::build(
            Input { reason: "A QA lane", why: "", changes: &changes },
            &world,
            &mut || ulid::Ulid::new().to_string(),
        )
        .unwrap();
        let id = ulid::Ulid::new().to_string();
        crate::store::proposals::write(
            &self.d.paths,
            &crate::store::proposals::ProposalFile {
                ticket: Some(crown),
                hand: id.clone(),
                revision: 1,
                proposal: built.proposal,
                ..Default::default()
            },
        )
        .unwrap();
        let hand = OpenHand {
            id: id.clone(),
            by: format!("agent:{}", uuid::Uuid::nil()),
            at_ms: 5,
            reason: "A QA lane".into(),
            details: AskState {
                ask: Some(AskSpec {
                    kind: proposal::KIND.into(),
                    why: String::new(),
                    options: vec![],
                    url: None,
                    context_url: None,
                    recommend: None,
                    forge_target: None,
                }),
                revision: 1,
                status: "open".into(),
                ..Default::default()
            },
        };
        self.d.save_ticket_change(crown, |t| t.open_hands.push(hand)).unwrap();
        id
    }

    fn apply_all(&mut self, crown: ulid::Ulid, id: &str) -> Response {
        let p = crate::store::proposals::read(&self.d.paths, id).unwrap().proposal;
        let stamp = self
            .d
            .proposal_sheet_for(&Principal::Local, crown, id)
            .map(|(_, s)| s.review_stamp)
            .unwrap();
        self.d.apply_proposal(
            crown,
            id,
            1,
            &p.digest(),
            Some(&stamp),
            p.keys(),
            None,
            uuid::Uuid::new_v4(),
        )
    }
}

/// E26: on the owner's computer of a shared board, an applied column change
/// publishes the columns as the person's own edit does, once.
#[test]
fn an_applied_column_change_publishes_the_columns_once_e26() {
    let mut b = Bed::owner().sharing();
    assert_eq!(b.d.team_setup_proposal("columns"), Ok(true), "a column change here is shared");
    let crown = ulid::Ulid::new();
    let id = b.proposal_on(crown, serde_json::json!([{ "column": "QA", "add": {} }]));
    b.d.team.state.as_mut().unwrap().outbox.clear();
    let r = b.apply_all(crown, &id);
    assert!(matches!(r, Response::HandReceipt { .. }), "{r:?}");
    b.d.team_after_broadcast();
    let published = b.outbound(project::columns_id()).expect("the columns go out");
    let SharedObject::Columns(cols) = published.object else { panic!("{published:?}") };
    assert!(cols.names.iter().any(|n| n == "QA"), "{:?}", cols.names);
    b.d.team_after_broadcast();
    let queued = b.state().outbox.iter().filter(|o| o.object == project::columns_id().to_hex());
    assert_eq!(queued.count(), 1, "published once");
}

/// T-1836 review: a sheet drawn while the board was private does not approve
/// a change once the board is shared. Its stamp named the scope it showed,
/// so the stale press publishes nothing; a sheet drawn shared approves.
#[test]
fn a_sheet_drawn_private_does_not_approve_a_shared_change() {
    let mut b = Bed::owner();
    b.d.team.sharing_on = false;
    assert_eq!(b.d.team_setup_proposal("columns"), Ok(false));
    let crown = ulid::Ulid::new();
    let id = b.proposal_on(crown, serde_json::json!([{ "column": "QA", "add": {} }]));
    let p = crate::store::proposals::read(&b.d.paths, &id).unwrap().proposal;
    let (_, private) = b.d.proposal_sheet_for(&Principal::Local, crown, &id).unwrap();
    assert!(!private.notes.iter().any(|n| n.contains("shared with")), "{:?}", private.notes);
    b = b.sharing();
    b.d.team.state.as_mut().unwrap().outbox.clear();
    let (_, shared) = b.d.proposal_sheet_for(&Principal::Local, crown, &id).unwrap();
    assert!(shared.notes.iter().any(|n| n.contains("shared with")), "{:?}", shared.notes);
    assert_ne!(shared.review_stamp, private.review_stamp, "the scope shown is in the stamp");
    let apply = |b: &mut Bed, stamp: &str| {
        b.d.apply_proposal(
            crown,
            &id,
            1,
            &p.digest(),
            Some(stamp),
            p.keys(),
            None,
            uuid::Uuid::new_v4(),
        )
    };
    let stale = apply(&mut b, &private.review_stamp);
    assert!(
        matches!(&stale, Response::Err { message } if message.contains("changed since it was shown")),
        "{stale:?}"
    );
    assert!(b.d.board.column("QA").is_none(), "nothing written");
    b.d.team_after_broadcast();
    let has_qa = |b: &Bed| {
        b.outbound(project::columns_id()).is_some_and(
            |o| matches!(o.object, SharedObject::Columns(c) if c.names.iter().any(|n| n == "QA")),
        )
    };
    assert!(!has_qa(&b), "QA is not published");
    let fresh = apply(&mut b, &shared.review_stamp);
    assert!(matches!(fresh, Response::HandReceipt { .. }), "{fresh:?}");
    b.d.team_after_broadcast();
    assert!(has_qa(&b), "approved from the shared sheet, QA goes out");
}

/// E27: on a joined board this computer does not own, a proposal changes no
/// column, at propose time and at Apply; a viewer's board refuses outright.
#[test]
fn a_joined_board_refuses_a_proposed_column_change_e27() {
    let mut b = Bed::new();
    let refused = b.d.team_setup_proposal("columns").unwrap_err();
    assert!(refused.contains("columns are"), "{refused}");
    let crown = ulid::Ulid::new();
    let id = b.proposal_on(crown, serde_json::json!([{ "column": "QA", "add": {} }]));
    match b.apply_all(crown, &id) {
        Response::Err { message } => assert!(message.contains("columns are"), "{message}"),
        other => panic!("{other:?}"),
    }
    assert!(b.d.board.column("QA").is_none(), "nothing written");
}

/// R13, E34, E35: the proposal's hand reaches the person's other computer as
/// every hand does, its head alone, and parses there through today's
/// `AskSpec`; with no body on that computer the person's three commands are
/// refused there.
#[test]
fn a_proposal_s_hand_reaches_a_sibling_without_its_body_e34_e35() {
    use mesimon_core::person_hand::PersonHands;
    let (mut b, studio, seat) = Bed::seat_pair();
    let crown = ulid::Ulid::new();
    b.apply(b.record_by(&studio, ObjectId::from(crown), 1, 0, ticket("crown")));
    // The hand as the sibling sent it: kind `change`, and nothing else of
    // the proposal, which no `AskSpec` field could carry.
    let wire = serde_json::json!({
        "id": ulid::Ulid::new().to_string(),
        "by": format!("agent:{}", uuid::Uuid::nil()),
        "at_ms": 5,
        "reason": "A QA lane",
        "ask": { "kind": "change", "why": "" },
        "revision": 1,
        "status": "open",
    });
    let hand: mesimon_core::person_hand::OpenHand = serde_json::from_value(wire).unwrap();
    let id = hand.id.clone();
    let sent = SharedSeatHands {
        ticket: crown,
        hands: PersonHands { open_hands: vec![hand], closed_hands: vec![] },
        raised: None,
        helper_marks: Default::default(),
    };
    b.d.save_ticket_change(crown, |_| {}).unwrap();
    b.d.team_seat_outgoing();
    let object = b.d.seat_hands_object(crown).unwrap();
    let r = b.seat_record(&studio, &seat, object, 1, SharedObject::SeatHands(sent));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    let here = b.d.board.ticket(crown).unwrap().open_hands.clone();
    assert!(here.iter().any(|h| h.id == id && mesimon_core::person_hand::is_change(h)));
    b.d.board.crown = Some(crown);
    let op = uuid::Uuid::new_v4();
    for r in [
        b.d.apply_proposal(crown, &id, 1, "d", Some("s"), vec!["k".into()], None, op),
        b.d.reject_proposal(crown, &id, 1, None, op),
        b.d.read_proposal(crown, &id),
    ] {
        match r {
            Response::Err { message } => assert!(message.contains("another computer"), "{message}"),
            other => panic!("{other:?}"),
        }
    }
}

/// T-1665 (Astra H1, Carbon R6): a seat-control copy is read only from a
/// computer whose own entry says it reads the seat's rules; an older
/// build's copy is refused, and another entry's reader does not stand in.
#[test]
fn a_seat_control_copy_without_its_authors_reader_is_refused() {
    use mesimon_core::team::SEAT_CONTROL_READER;
    let (mut b, studio, seat) = Bed::seat_pair();
    let object = ObjectId(SEAT_CONTROL_OBJECT);
    let r = b.seat_record(&studio, &seat, object, 1, control_of(&studio, 0));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Rejected, "an older build's");
    let other = DeviceKeys::generate();
    let r = b.seat_record(&studio, &seat, object, 1, control_of(&other, SEAT_CONTROL_READER));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Rejected, "another's reader");
    let r = b.seat_record(&studio, &seat, object, 1, control_of(&studio, SEAT_CONTROL_READER));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
}

/// T-1672 (Astra round 7 H3, Carbon R2): a sibling's own record below the
/// rules is refused and recorded, so its older reader-4 entry no longer
/// stands for it; a replay no newer than what was taken or refused records
/// nothing; a third computer's copy echoing its old entry lets nothing go;
/// its own newer compatible record does.
#[test]
fn a_siblings_downgrade_is_recorded_and_only_its_own_record_lets_it_go() {
    use mesimon_core::team::SEAT_CONTROL_READER;
    let (mut b, studio, seat) = Bed::seat_pair();
    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    let object = ObjectId(SEAT_CONTROL_OBJECT);
    let mark = |b: &Bed| b.d.control.seat.downgraded.get(&studio.id().to_hex()).copied();
    let r = b.seat_record(&studio, &seat, object, 5, control_of(&studio, SEAT_CONTROL_READER));
    b.apply(r);
    assert_eq!(mark(&b), None);
    // A replay older than what was taken records nothing.
    let r = b.seat_record(&studio, &seat, object, 4, control_of(&studio, 3));
    b.apply(r);
    assert_eq!(mark(&b), None, "older than the accepted floor");
    // Rolled back: refused, recorded, and kept in team.json.
    let r = b.seat_record(&studio, &seat, object, 6, control_of(&studio, 3));
    b.apply(r);
    assert_eq!(mark(&b), Some(6));
    let saved = &b.d.team.state.as_ref().unwrap().seat_control.downgraded;
    assert_eq!(saved.get(&studio.id().to_hex()), Some(&6));
    // The same record again, refused at its head: nothing moves.
    let r = b.seat_record(&studio, &seat, object, 6, control_of(&studio, 3));
    b.apply(r);
    assert_eq!(mark(&b), Some(6));
    // The laptop's copy echoes the studio's old entry: not the studio's word.
    let echo = vec![
        control_host(&laptop, SEAT_CONTROL_READER),
        control_host(&studio, SEAT_CONTROL_READER),
    ];
    let r = b.seat_record(&laptop, &seat, object, 7, control_copy(echo));
    b.apply(r);
    assert_eq!(mark(&b), Some(6), "a sibling's echo lifts nothing");
    b.restart_state();
    let kept = &b.d.team.state.as_ref().unwrap().seat_control.downgraded;
    assert_eq!(kept.get(&studio.id().to_hex()), Some(&6), "across a restart");
    // The studio's own newer compatible record lets it go.
    let r = b.seat_record(&studio, &seat, object, 8, control_of(&studio, SEAT_CONTROL_READER));
    b.apply(r);
    assert_eq!(mark(&b), None);
}

/// T-1674 (Astra round 8 H3): a sibling's downgrade whose save to
/// `team.json` fails defers its record, never refuses it: no refused head
/// is kept, the page cursor stays, the hold stays in memory, and the
/// record is taken again until the downgrade is saved; a restart between
/// takes it again once the seat's copy is read.
#[test]
fn a_downgrade_that_failed_to_save_defers_its_record_until_saved() {
    use mesimon_core::team::SEAT_CONTROL_READER;
    let (mut b, studio, seat) = Bed::seat_pair();
    let object = ObjectId(SEAT_CONTROL_OBJECT);
    let hex = object.to_hex();
    let copy = |reader| control_of(&studio, reader);
    let mark = |b: &Bed| b.d.control.seat.downgraded.get(&studio.id().to_hex()).copied();
    let saved = |b: &Bed| {
        TeamState::load(&b.d.paths.team_file())
            .unwrap()
            .unwrap()
            .seat_control
            .downgraded
            .get(&studio.id().to_hex())
            .copied()
    };
    b.apply(b.seat_record(&studio, &seat, object, 5, copy(SEAT_CONTROL_READER)));
    assert!(b.d.team_save());
    let path = b.d.paths.team_file();
    let downgrade = b.seat_record(&studio, &seat, object, 6, copy(3));
    block(&path);
    assert_eq!(b.d.team_receive_record(downgrade.clone()), ApplyOutcome::Deferred);
    assert_eq!(mark(&b), Some(6), "held in memory");
    let state = b.state();
    assert!(state.rejected_heads.get(&hex).is_none_or(|h| *h < 6), "no refused head");
    assert!(state.pending_records.iter().any(|p| p.matches(&downgrade)), "kept to retry");
    let cursor = state.cursor;
    assert!(!b.d.team_save_cursor(6));
    assert_eq!(b.state().cursor, cursor, "the page cursor stays");
    // Still failing: deferred again.
    b.d.team_retry_pending_records();
    assert!(b.state().pending_records.iter().any(|p| p.matches(&downgrade)));
    unblock(&path);
    assert_eq!(saved(&b), None, "never saved yet");
    b.d.team_retry_pending_records();
    assert_eq!(saved(&b), Some(6), "saved on the retry");
    let state = b.state();
    assert!(!state.pending_records.iter().any(|p| p.matches(&downgrade)));
    assert_eq!(state.rejected_heads.get(&hex), Some(&6), "refused once saved");
    assert_eq!(mark(&b), Some(6));

    // A restart after the page was saved and before the downgrade was: the
    // retained record is taken again once the seat's copy is read.
    let (mut b, studio2, seat) = Bed::seat_pair();
    let copy2 = |reader| control_of(&studio2, reader);
    b.apply(b.seat_record(&studio2, &seat, object, 5, copy2(SEAT_CONTROL_READER)));
    let downgrade = b.seat_record(&studio2, &seat, object, 6, copy2(3));
    let path = b.d.paths.team_file();
    block(&path);
    assert_eq!(b.d.team_receive_record(downgrade.clone()), ApplyOutcome::Deferred);
    unblock(&path);
    assert!(b.d.team_save_cursor(6), "the page, with the record retained");
    b.restart_state();
    let reloaded = b.state().clone();
    assert!(reloaded.seat_control.downgraded.is_empty(), "the downgrade was never saved");
    assert!(reloaded.pending_records.iter().any(|p| p.matches(&downgrade)));
    b.d.control.seat = reloaded.seat_control.clone();
    b.d.team.seat_unread = true;
    assert_eq!(b.d.team_receive_record(downgrade.clone()), ApplyOutcome::Deferred, "unread");
    assert!(b.d.control.seat.downgraded.is_empty());
    b.d.team_seat_read();
    assert_eq!(b.d.control.seat.downgraded.get(&studio2.id().to_hex()), Some(&6));
    let on_disk = TeamState::load(&path).unwrap().unwrap();
    assert_eq!(on_disk.seat_control.downgraded.get(&studio2.id().to_hex()), Some(&6));
    assert!(!b.state().pending_records.iter().any(|p| p.matches(&downgrade)), "refused now");
}

/// T-1674 (Carbon B2): on a seat of three, the studio's own record below
/// the rules counts as its downgrade past its own last record taken here,
/// even after the laptop's later copy of the object (echoing the studio's
/// old entry) was taken first; and both retained across a restart are
/// taken again oldest first once the seat's copy is read, the studio
/// held.
#[test]
fn a_downgrade_outlives_a_siblings_later_copy_and_a_restart() {
    use mesimon_core::team::SEAT_CONTROL_READER;
    let object = ObjectId(SEAT_CONTROL_OBJECT);
    for restart in [false, true] {
        let (mut b, studio, seat) = Bed::seat_pair();
        let laptop = DeviceKeys::generate();
        b.with_seat_mate(&laptop);
        let mark = |b: &Bed| b.d.control.seat.downgraded.get(&studio.id().to_hex()).copied();
        b.apply(b.seat_record(&studio, &seat, object, 5, control_of(&studio, SEAT_CONTROL_READER)));
        assert_eq!(b.d.control.seat.author_revs.get(&studio.id().to_hex()), Some(&5));
        let rolled_back = b.seat_record(&studio, &seat, object, 6, control_of(&studio, 3));
        let echo = vec![
            control_host(&laptop, SEAT_CONTROL_READER),
            control_host(&studio, SEAT_CONTROL_READER),
        ];
        let later = b.seat_record(&laptop, &seat, object, 7, control_copy(echo));
        if !restart {
            // The laptop's later copy first, the studio's own record after.
            assert_eq!(b.d.team_receive_record(later), ApplyOutcome::Applied);
            assert_eq!(b.d.team_receive_record(rolled_back), ApplyOutcome::Rejected);
            assert_eq!(mark(&b), Some(6), "its own downgrade, past its own last record");
            continue;
        }
        // Both retained before a restart, in the order they came, the
        // rotation pointed past the first.
        let state = b.d.team.state.as_mut().unwrap();
        state.pending_records.push(PendingRecord::deferred(rolled_back.clone()));
        state.pending_records.push(PendingRecord::deferred(later.clone()));
        b.restart_state();
        b.d.team.retry_at = 1;
        b.d.control.seat = b.state().seat_control.clone();
        // `team_start`'s pass, before the seat's copy is read: both wait.
        b.d.team.seat_unread = true;
        b.d.team_retry_pending_records();
        assert_eq!(b.state().pending_records.len(), 2, "both wait for the seat's copy");
        assert_eq!(mark(&b), None);
        b.d.team_seat_read();
        assert_eq!(mark(&b), Some(6), "held across the restart");
        let on_disk = TeamState::load(&b.d.paths.team_file()).unwrap().unwrap();
        assert_eq!(on_disk.seat_control.downgraded.get(&studio.id().to_hex()), Some(&6));
        assert!(b.state().pending_records.is_empty());
    }
}

/// T-1679 (Astra round 9 H3): the studio's compatible record at 7 lets its
/// downgrade at 6 go though the laptop's copy at 8 was taken first and the
/// object's floor refuses 7's body: live, and retained across the floor,
/// where finalization drops it from the retry list. Its evidence is saved
/// before it is refused; a failed save keeps it to retry.
#[test]
fn a_compatible_record_below_a_siblings_floor_still_lifts_its_downgrade() {
    use mesimon_core::team::SEAT_CONTROL_READER;
    let object = ObjectId(SEAT_CONTROL_OBJECT);
    for (retained, blocked) in [(false, false), (true, false), (false, true)] {
        let (mut b, studio, seat) = Bed::seat_pair();
        let laptop = DeviceKeys::generate();
        b.with_seat_mate(&laptop);
        let mark = |b: &Bed| b.d.control.seat.downgraded.get(&studio.id().to_hex()).copied();
        let rules = SEAT_CONTROL_READER;
        b.apply(b.seat_record(&studio, &seat, object, 5, control_of(&studio, rules)));
        b.apply(b.seat_record(&studio, &seat, object, 6, control_of(&studio, 3)));
        assert_eq!(mark(&b), Some(6), "held");
        let echo = vec![control_host(&laptop, rules), control_host(&studio, 3)];
        let later = b.seat_record(&laptop, &seat, object, 8, control_copy(echo));
        assert_eq!(b.d.team_receive_record(later), ApplyOutcome::Applied);
        assert_eq!(mark(&b), Some(6), "the laptop's echo lifts nothing");
        let back = b.seat_record(&studio, &seat, object, 7, control_of(&studio, rules));
        if blocked {
            let path = b.d.paths.team_file();
            block(&path);
            assert_eq!(b.d.team_receive_record(back.clone()), ApplyOutcome::Deferred);
            unblock(&path);
            assert_eq!(mark(&b), Some(6), "kept until saved");
            assert!(b.state().pending_records.iter().any(|p| p.matches(&back)), "to retry");
            b.d.team.retry_at = 1;
            b.d.team_retry_pending_records();
        } else if retained {
            let state = b.d.team.state.as_mut().unwrap();
            state.pending_records.push(PendingRecord::deferred(back.clone()));
            b.d.team.retry_at = 1;
            b.d.team_retry_pending_records();
        } else {
            assert_eq!(b.d.team_receive_record(back.clone()), ApplyOutcome::Rejected);
        }
        assert_eq!(mark(&b), None, "lifted by its own 7");
        assert_eq!(b.d.control.seat.author_revs.get(&studio.id().to_hex()), Some(&7));
        // Compatible again though the copy in force echoes it below the
        // rules (Carbon B2).
        assert!(b.d.control_seat_compatible(), "compatible by its own 7");
        let on_disk = TeamState::load(&b.d.paths.team_file()).unwrap().unwrap();
        assert!(on_disk.seat_control.downgraded.is_empty(), "saved");
        assert!(!b.state().pending_records.iter().any(|p| p.matches(&back)));
    }
}

/// T-1679 (Carbon B2): a sibling newly joined whose first compatible record
/// lands below the floor of a copy that leaves it out is compatible by its
/// own record.
#[test]
fn a_sibling_left_out_of_the_copy_in_force_is_compatible_by_its_own_record() {
    use mesimon_core::team::SEAT_CONTROL_READER;
    let object = ObjectId(SEAT_CONTROL_OBJECT);
    let (mut b, studio, seat) = Bed::seat_pair();
    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    let later = b.seat_record(&laptop, &seat, object, 8, control_of(&laptop, SEAT_CONTROL_READER));
    assert_eq!(b.d.team_receive_record(later), ApplyOutcome::Applied);
    assert!(!b.d.control_seat_compatible(), "the studio is not known to enforce yet");
    let first = b.seat_record(&studio, &seat, object, 7, control_of(&studio, SEAT_CONTROL_READER));
    assert_eq!(b.d.team_receive_record(first), ApplyOutcome::Rejected);
    assert!(b.d.control_seat_compatible(), "by its own 7");
}

/// T-1674 (Carbon B2): a rollback and the return from it, both retained,
/// end unheld, the author's own newest record kept as its last. Retried in
/// the order they came within the budget; with each author's own revision
/// kept, either order ends here.
#[test]
fn a_retained_rollback_and_its_return_end_unheld() {
    use mesimon_core::team::SEAT_CONTROL_READER;
    let (mut b, studio, seat) = Bed::seat_pair();
    let object = ObjectId(SEAT_CONTROL_OBJECT);
    let copy = |reader| control_of(&studio, reader);
    b.apply(b.seat_record(&studio, &seat, object, 5, copy(SEAT_CONTROL_READER)));
    // The studio rolled back at 6 and came forward at 7: in order, its
    // newest record says it reads at the rules, and nothing holds.
    let back = b.seat_record(&studio, &seat, object, 6, copy(3));
    let forward = b.seat_record(&studio, &seat, object, 7, copy(SEAT_CONTROL_READER));
    let state = b.d.team.state.as_mut().unwrap();
    state.pending_records.push(PendingRecord::deferred(back));
    state.pending_records.push(PendingRecord::deferred(forward));
    b.d.team.retry_at = 1;
    b.d.team_retry_pending_records();
    assert!(b.state().pending_records.is_empty());
    assert_eq!(b.d.control.seat.downgraded.get(&studio.id().to_hex()), None, "lifted by 7");
    assert_eq!(b.d.control.seat.author_revs.get(&studio.id().to_hex()), Some(&7));
}

/// T-1665 (Astra M3, I12): a seat-control copy past what a sibling takes,
/// wrapper included, is never offered; the team error says so.
#[test]
fn an_oversize_seat_control_copy_is_never_offered() {
    use mesimon_core::team::SharedControlPeer;
    let (mut b, _studio, _seat) = Bed::seat_pair();
    for _ in 0..2000 {
        b.d.control.seat.peers.push(SharedControlPeer {
            device: DeviceKeys::generate().id().to_hex(),
            grant: BoardId::random().to_hex(),
            revoked: true,
            revocation_gen: 1,
            at_ms: 1,
            ..Default::default()
        });
    }
    b.d.team.state.as_mut().unwrap().outbox.clear();
    b.d.team_seat_outgoing();
    assert!(b.outbound(ObjectId(SEAT_CONTROL_OBJECT)).is_none());
    assert!(b.d.team.error.is_some());
}

#[test]
fn whole_hand_tests_sibling_sync_preserves_the_private_tail() {
    use std::os::unix::fs::PermissionsExt;

    let (mut b, studio, seat) = Bed::seat_pair();
    let t = ulid::Ulid::new();
    let crown = ulid::Ulid::new();
    for (id, title) in [(t, "worker"), (crown, "crown")] {
        b.apply(b.record_by(&studio, ObjectId::from(id), 1, 0, ticket(title)));
    }
    b.d.board.crown = Some(crown);
    b.d.crown_watched.insert(t);
    let by = Principal::Agent { session: uuid::Uuid::new_v4() };
    let reason = format!("{}private recommendation", "x".repeat(400));
    let result = b.d.agent_raise_hand(&by, t, &reason);
    assert!(matches!(result, Response::AgentRaised { reason, .. } if reason == "x".repeat(400)));
    let id = b.d.seat_hands_object(t).unwrap();
    let Some(RecordBody { object: SharedObject::SeatHands(mut shared), .. }) = b.outbound(id)
    else {
        panic!("the preview is shared")
    };
    assert!(!serde_json::to_string(&shared).unwrap().contains("private recommendation"));
    shared.hands.open_hands.push(mesimon_core::person_hand::OpenHand {
        id: "01J0000000000000000000000A".into(),
        reason: "Pick a day".into(),
        by: "legacy".into(),
        ..Default::default()
    });
    let r = b.seat_record(&studio, &seat, id, 1, SharedObject::SeatHands(shared));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    let worker = b.d.board.ticket(t).unwrap();
    assert_eq!(worker.open_hands.len(), 1);
    let file = store::ticket_path(&b.d.paths, &worker.short_key);
    assert!(!std::fs::read_to_string(file).unwrap().contains("private recommendation"));
    let ledger = b.d.paths.crown_file();
    assert_eq!(ledger.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert!(std::fs::read_to_string(ledger).unwrap().contains("private recommendation"));
    let mark = &worker.raised.as_ref().unwrap().reason;
    assert_eq!(*mark, format!("{}…", "x".repeat(397)), "it says it goes on");
    for projection in [
        serde_json::to_string(&b.d.snapshot()).unwrap(),
        serde_json::to_string(&b.d.control_board().0).unwrap(),
    ] {
        assert!(!projection.contains("private recommendation"));
    }
    assert!(!b.d.crown_wake_text().contains("private recommendation"));
    let telling = b.d.telling();
    let wakes = std::mem::take(&mut *b.d.crown_wakes);
    b.d.told(crown, telling, &wakes);
    assert_eq!(
        b.d.told_hand_view(crown, mesimon_core::seat::SeatKey::primary(t)).unwrap().reason,
        reason
    );
    b.d.feed.flush().unwrap();
    assert!(!std::fs::read_to_string(b.d.paths.daemon_log())
        .unwrap()
        .contains("private recommendation"));
    assert!(!std::fs::read_to_string(b.d.paths.activity_log())
        .unwrap()
        .contains("private recommendation"));
}

#[test]
fn only_the_owner_applies_a_proposed_shared_tag() {
    for (mut b, owner) in [(Bed::owner().sharing(), true), (Bed::new(), false)] {
        let crown = ulid::Ulid::new();
        let id = b.proposal_on(crown, serde_json::json!([{"tag":{"name":"QA","group":2}}]));
        match b.apply_all(crown, &id) {
            Response::HandReceipt { .. } if owner => {
                b.d.team_after_broadcast();
                let SharedObject::Tags(tags) = b.outbound(project::tags_id()).unwrap().object
                else {
                    panic!("tags")
                };
                let tag = tags.tags.iter().find(|t| t.name == "QA" && t.group == 2).unwrap();
                assert_eq!(tag.proposal, None, "local undo ownership never leaves the board");
            }
            Response::Err { message } if !owner => {
                assert!(message.contains("tags are"), "{message}")
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(b.d.board.tag_def(2, "QA").is_some(), owner);
    }
}

/// One computer's entry in the seat's control copy, reading at `reader`.
fn control_host(keys: &DeviceKeys, reader: u32) -> mesimon_core::team::SharedControlHost {
    mesimon_core::team::SharedControlHost {
        host: keys.id().to_hex(),
        host_sign: Some(mesimon_team::hex::encode(&keys.public().sign)),
        host_kex: Some(mesimon_team::hex::encode(&keys.public().kex)),
        reader,
        ..Default::default()
    }
}

/// The seat's control copy listing `keys`' entry alone.
fn control_of(keys: &DeviceKeys, reader: u32) -> SharedObject {
    control_copy(vec![control_host(keys, reader)])
}

/// The seat's control copy listing `hosts`.
fn control_copy(hosts: Vec<mesimon_core::team::SharedControlHost>) -> SharedObject {
    SharedObject::SeatControl(mesimon_core::team::SharedSeatControl { hosts, ..Default::default() })
}

// ---- newer schemas and the floor build (T-1772 S0) -------------------------

const PRESENCE_4: &[u8] = br#"{"schema":4,"object":{"kind":"run_presence","entries":[]}}"#;
const LATER_5: &[u8] = br#"{"schema":5,"object":{"kind":"later","n":5}}"#;

impl Bed {
    /// A restart: a fresh team context over what the last one saved.
    fn restart(&mut self) {
        let (jobs, rx) = channel();
        let mut fresh = TeamCtx::with_jobs(jobs);
        fresh.set_device(self.d.team.device.clone());
        fresh.sharing_on = true;
        self.d.team = fresh;
        self.jobs = rx;
        self.reload();
    }

    fn saved(&self) -> TeamState {
        TeamState::load(&self.d.paths.team_file()).unwrap().unwrap()
    }

    fn signed_in(mut self) -> Self {
        self.d.team.device.as_mut().unwrap().credential =
            Some(mesimon_team::wire::Credential::generate());
        self
    }

    /// The relay answering the last `Sync` asked, whose cursor must be
    /// `expect`: the records of `log` past it up to `upto`, the board's head
    /// being `head`.
    fn serve(&mut self, expect: u64, log: &[StoredRecord], upto: u64, head: u64) {
        let after = self
            .requests()
            .into_iter()
            .rev()
            .find_map(|(t, r)| match r {
                Request::Sync { after, .. } if t == Tag::Sync => Some(after),
                _ => None,
            })
            .expect("a Sync was asked");
        assert_eq!(after, expect, "the Sync asked from this cursor");
        let records = log.iter().filter(|r| r.seq > after && r.seq <= upto).cloned().collect();
        self.answer(Tag::Sync, Ok(Wire::Records { records, next: upto, more: upto < head }));
    }

    fn asked_sync(&mut self) -> Vec<u64> {
        self.requests()
            .into_iter()
            .filter_map(|(_, r)| match r {
                Request::Sync { after, .. } => Some(after),
                _ => None,
            })
            .collect()
    }

    fn notified(&self) -> bool {
        self.d.notices.iter().any(|n| n.kind == "team_schema")
    }
}

/// An S2-era owner writing presence every few seconds: an older reader
/// skips each record and keeps only its schema, so nothing piles up, the
/// board keeps syncing, and the cursor passes them in the page's one save.
#[test]
fn newer_records_never_pause_sync() {
    let mut b = Bed::new().sharing();
    b.state().save(&b.d.paths.team_file()).unwrap();
    let page = |records, next, more| Ok(Wire::Records { records, next, more });
    let mut seq = 0;
    let mut objects = BTreeSet::new();
    for _ in 0..3 {
        let records: Vec<StoredRecord> = (0..667)
            .map(|i| {
                seq += 1;
                let object = ObjectId::from(ulid::Ulid::new());
                objects.insert(object);
                let mut r = b.raw_record(object, 1 + i % 3, PRESENCE_4);
                r.seq = seq;
                r
            })
            .collect();
        b.answer(Tag::Sync, page(records, seq, true));
    }
    assert_eq!(objects.len(), 2001, "distinct objects");
    let t = ulid::Ulid::new();
    let mut five = b.raw_record(ObjectId::from(ulid::Ulid::new()), 1, LATER_5);
    five.seq = seq + 1;
    let mut after = b.record(t, 1, 0, ticket("after the newer ones"));
    after.seq = seq + 2;
    seq += 1;
    b.answer(Tag::Sync, page(vec![five, after], seq + 1, false));
    assert!(b.state().pending_records.is_empty(), "{}", b.state().pending_records.len());
    assert!(!b.d.team.retention_full);
    assert!(b.d.team.error.is_none(), "{:?}", b.d.team.error);
    assert_eq!(b.d.board.ticket(t).unwrap().title, "after the newer ones");
    let saved = b.saved();
    assert_eq!(saved.cursor, seq + 1);
    assert_eq!(saved.newer_skipped, BTreeSet::from([4, 5]), "each schema as it came");
    assert!(saved.pending_records.is_empty());
}

/// A schema-4 record that came before its key waits as any record does;
/// once the key lands and it reads as newer, it leaves `pending_records`
/// in the save that records its schema. One an older build held goes the
/// same way.
#[test]
fn a_record_found_newer_on_retry_leaves_pending_in_the_same_save() {
    // Its key arrives after it.
    let mut b = Bed::new().sharing();
    let key = BoardKey::generate();
    let object = ObjectId::from(ulid::Ulid::new());
    let scope = RecordScope { board: b.state().board_id().unwrap(), object, revision: 1 };
    let early = StoredRecord {
        object,
        revision: 1,
        seq: 1,
        record: crypto::seal(&key, 1, scope, &b.author, PRESENCE_4).unwrap(),
    };
    b.apply(early.clone());
    assert!(b.state().pending_records.iter().any(|p| p.matches(&early)), "waits for its key");
    assert!(b.state().newer_skipped.is_empty());
    b.d.team.state.as_mut().unwrap().add_key(1, &key);
    b.d.team_retry_pending_records();
    assert!(b.d.team.state_dirty);
    assert!(b.d.team_save());
    b.restart();
    assert!(b.state().pending_records.is_empty());
    assert_eq!(b.state().newer_skipped, BTreeSet::from([4]));

    // Held by an older build, which retained newer records.
    let mut b = Bed::new().sharing();
    let held = b.raw_record(ObjectId::from(ulid::Ulid::new()), 1, PRESENCE_4);
    b.d.team.state.as_mut().unwrap().pending_records.push(PendingRecord::deferred(held));
    assert!(b.d.team_save());
    b.restart();
    b.d.team_retry_pending_records();
    assert!(b.d.team_save());
    b.restart();
    assert!(b.state().pending_records.is_empty());
    assert_eq!(b.state().newer_skipped, BTreeSet::from([4]));
}

/// A joined board has no sessions here for a crown to run: the desk
/// refuses it in the phone's words (T-1613), a crown from before can still
/// come off, and a board with a checkout crowns as it did.
#[test]
fn a_joined_board_refuses_a_desk_crown_as_the_phone_does() {
    let mut b = Bed::new();
    let t = ulid::Ulid::new();
    b.apply(b.record(t, 1, 0, ticket("a joined ticket")));
    assert!(b.d.team_content_only());
    let answer = b.d.crown_ticket(t);
    assert!(
        matches!(&answer, Response::Err { message } if message == "this board has no repository on this machine"),
        "{answer:?}"
    );
    assert_eq!(b.d.board.crown, None);
    b.reload();
    assert_eq!(b.d.board.crown, None, "nothing persisted");

    // A crown set before this build still comes off.
    b.d.board.crown = Some(t);
    assert!(matches!(b.d.uncrown(), Response::Ok));
    assert_eq!(b.d.board.crown, None);

    // A board with its checkout here crowns as before.
    b.d.team.state = None;
    assert!(matches!(b.d.crown_ticket(t), Response::Ok));
    assert_eq!(b.d.board.crown, Some(t));
}

/// Checklist item 5 (T-1772): the gone pass tombstones only what it knows
/// for a ticket. An object of a kind this build cannot project (a newer
/// build's, published here before a rollback) is left alone.
#[test]
fn an_unknown_kind_published_here_is_never_tombstoned() {
    let mut b = Bed::new().sharing();
    let mut run: [u8; 16] = ulid::Ulid::new().to_bytes();
    run[0] |= 0x80;
    let run = ObjectId(run).to_hex();
    let gone = ObjectId::from(ulid::Ulid::new()).to_hex();
    {
        let state = b.d.team.state.as_mut().unwrap();
        let published = |kind: &str| Published {
            revision: 3,
            digest: "d".into(),
            ticket_scalars: None,
            kind: kind.into(),
            by: None,
        };
        state.published.insert(run.clone(), published("run_presence"));
        state.published.insert(gone.clone(), published("ticket"));
    }
    b.d.team_after_broadcast();
    let outbox: Vec<&str> = b.state().outbox.iter().map(|o| o.object.as_str()).collect();
    assert!(outbox.contains(&gone.as_str()), "the gone ticket's tombstone: {outbox:?}");
    assert!(!outbox.contains(&run.as_str()), "{outbox:?}");
    assert!(b.state().published.contains_key(&run));
}

/// The real startup reads again from the start, once per skipped schema
/// this build reads, and the relay serves what the old cursor could not
/// reach (a current head at 20, below cursor 50). A restart mid-read
/// resumes from its page; caught up, a restart rewinds nothing. `{3, 4}`
/// on reader 3 stands for an upgrade; 4 and 5 arrive through ingress.
#[test]
fn an_upgrade_reads_again_once_per_skipped_schema() {
    let mut b = Bed::new().sharing();
    let t = ulid::Ulid::new();
    let mut head = b.record(t, 2, 0, ticket("the current head"));
    head.seq = 20;
    let mut four = b.raw_record(ObjectId::from(ulid::Ulid::new()), 1, PRESENCE_4);
    four.seq = 40;
    let mut five = b.raw_record(ObjectId::from(ulid::Ulid::new()), 1, LATER_5);
    five.seq = 45;
    let log = [head, four, five];
    {
        let state = b.d.team.state.as_mut().unwrap();
        state.cursor = 50;
        state.newer_skipped = BTreeSet::from([3, 4]);
    }
    assert!(b.d.team_save());
    b.restart();
    b.d.team_resume();
    let saved = b.saved();
    assert_eq!((saved.cursor, saved.newer_skipped), (0, BTreeSet::from([4])));
    b.requests();
    b.answer_head(50);
    // The first page, from the first record, to the head at 20 alone.
    b.serve(0, &log, 20, 50);
    assert_eq!(b.d.board.ticket(t).unwrap().title, "the current head");
    assert_eq!(b.saved().cursor, 20);

    // A restart mid-read resumes from its page, no second rewind.
    b.restart();
    b.d.team_resume();
    assert_eq!(b.saved().cursor, 20);
    b.requests();
    b.answer_head(50);
    b.serve(20, &log, 50, 50);
    let saved = b.saved();
    assert_eq!((saved.cursor, saved.newer_skipped), (50, BTreeSet::from([4, 5])));

    // Caught up, a restart rewinds nothing; 4 and 5 wait for their readers.
    b.restart();
    b.d.team_resume();
    assert_eq!(b.saved().cursor, 50);
    b.requests();
    b.answer_head(50);
    assert!(b.asked_sync().is_empty(), "nothing read again");
}

/// A rewind whose save failed at startup changes nothing then, and is
/// decided again on the next ordinary pull once the file is writable: the
/// head at 20 is read without another restart.
#[test]
fn a_failed_rewind_save_is_decided_again_on_a_pull() {
    let mut b = Bed::new().sharing().signed_in();
    let t = ulid::Ulid::new();
    let mut head = b.record(t, 2, 0, ticket("the current head"));
    head.seq = 20;
    let log = [head];
    {
        let state = b.d.team.state.as_mut().unwrap();
        state.cursor = 50;
        state.newer_skipped = BTreeSet::from([3]);
    }
    assert!(b.d.team_save());
    b.restart();
    block(&b.d.paths.team_file());
    b.d.team_resume();
    assert_eq!((b.state().cursor, b.state().newer_skipped.clone()), (50, BTreeSet::from([3])));
    unblock(&b.d.paths.team_file());
    let saved = b.saved();
    assert_eq!((saved.cursor, saved.newer_skipped), (50, BTreeSet::from([3])));
    // Storage is back; an ordinary save writes the old pair.
    assert!(b.d.team_save());
    b.requests();
    b.d.ticks = 10_000;
    b.d.team.last_pull = 0;
    b.d.team_tick();
    let saved = b.saved();
    assert_eq!((saved.cursor, saved.newer_skipped), (0, BTreeSet::new()));
    assert!(b.requests().iter().any(|(t, _)| *t == Tag::Head), "the pull goes on");
    b.answer_head(50);
    b.serve(0, &log, 50, 50);
    assert_eq!(b.d.board.ticket(t).unwrap().title, "the current head");
}

/// What this build cannot read still asks for the update after a restart:
/// the records are not kept, so nothing else raises the notice again. A
/// schema it reads asks for nothing.
#[test]
fn the_update_notice_returns_on_restart() {
    let mut b = Bed::new().sharing();
    let mut four = b.raw_record(ObjectId::from(ulid::Ulid::new()), 1, PRESENCE_4);
    four.seq = 3;
    b.answer(Tag::Sync, Ok(Wire::Records { records: vec![four], next: 3, more: false }));
    assert!(b.notified());
    b.restart();
    b.d.notices.clear();
    b.d.team_resume();
    assert!(b.notified(), "asked again at startup");

    let mut b = Bed::new().sharing();
    b.d.team.state.as_mut().unwrap().newer_skipped = BTreeSet::from([3]);
    assert!(b.d.team_save());
    b.restart();
    b.d.team_resume();
    assert!(!b.notified(), "a schema this build reads is read, not asked about");
}

#[test]
fn earlier_crown_hand_on_a_sibling_never_resolves_to_a_local_conversation() {
    let (mut b, studio, seat) = Bed::seat_pair();
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("asks")));
    let r =
        b.presence(&studio, &seat, 1, crate::team::seat_plane::now_ms(), vec![held_since(t, 1)]);
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    b.d.board.crown = Some(t);
    let sid = uuid::Uuid::new_v4();
    let h: mesimon_core::person_hand::OpenHand = serde_json::from_value(serde_json::json!({
        "id":"remote","by":format!("agent:{sid}"),"conversation":"original","reason":"Ship?"
    }))
    .unwrap();
    assert!(b.d.answer_recipient(t, &h, false).is_none());
    let dest = b.d.answer_recipient(t, &h, true).unwrap();
    assert_eq!(dest.session, sid);
    assert_eq!(dest.conversation, "original");
    assert!(mesimon_core::person_hand::crown_recipient(&b.d.board, t, &h).is_none());
}

/// T-2032: two starts of one helper on a ticket still waiting for its number
/// are one place, whichever session and case each names.
#[test]
fn one_helper_slot_is_reserved_once_while_the_ticket_waits_for_its_number() {
    let mut b = Bed::owner().sharing();
    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&laptop, ObjectId::from(t), 1, 0, ticket("later")));
    b.d.board.helpers = vec![mesimon_core::helper::HelperDef {
        id: "1".into(),
        name: "Review".into(),
        text: "Look.".into(),
    }];
    let tier = mesimon_core::tier::builtin_id(mesimon_core::board::AgentProvider::ClaudeCode);
    let mut start = |session: u128, role: &str| {
        let session = uuid::Uuid::from_u128(session);
        let slot = HelperSlot { session, role: role.into(), tier: tier.into(), def: None };
        let source = SpawnSource::Ordinary;
        b.d.spawn_in_seat(t, Some(slot), SessionKind::Claude, true, None, source, false)
    };
    assert!(matches!(start(1, "Review"), Response::Provisioning));
    for role in ["Review", "review"] {
        let again = start(2, role);
        assert!(
            matches!(&again, Response::Err { message } if message.contains("already starting")),
            "{again:?}"
        );
    }
    assert!(matches!(start(1, "Review"), Response::Provisioning), "the same start again");
    assert_eq!(b.d.team_key_helpers_on(t).count(), 1);
}

/// T-2032: the primary's mark and each helper's are merged one by one. An
/// edit of one is no edit of another, and a computer that had not heard of a
/// mark takes none down.
#[test]
fn a_helpers_mark_moved_here_revives_no_mark_a_sibling_took_down() {
    use mesimon_core::board::SessionRecord;
    let (mut b, studio, seat) = Bed::seat_pair();
    let laptop = DeviceKeys::generate();
    b.with_seat_mate(&laptop);
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("asks")));
    let helper = uuid::Uuid::from_u128(5);
    let state = SessionState::Running;
    let mut rec = SessionRecord::new(helper, SessionKind::Claude, t, vec![], "/r".into(), state);
    rec.role = Some("Review".into());
    let key = rec.seat_key();
    b.d.board.sessions.push(rec);
    let sent = |b: &Bed, id| match b.outbound(id) {
        Some(RecordBody { object: SharedObject::SeatHands(sent), .. }) => sent,
        other => panic!("{other:?}"),
    };
    let shows = |b: &Bed| {
        let t = b.d.board.ticket(t).unwrap();
        let helpers: Vec<String> = t.helper_hands.iter().map(|r| r.reason.clone()).collect();
        (t.raised.is_some(), helpers)
    };
    b.d.save_ticket_change(t, |t| t.raised = Some(mark(1, "primary"))).unwrap();
    b.d.team_seat_outgoing();
    let id = b.d.seat_hands_object(t).unwrap();
    b.accept(id);

    // Here a helper asks; meanwhile the studio takes the primary's mark down
    // and states one of its own.
    b.d.save_ticket_change(t, |t| {
        t.set_mark(key, Some(mark(5, "mine")));
    })
    .unwrap();
    b.d.team_seat_outgoing();
    let mut theirs = SharedSeatHands { ticket: t, ..Default::default() };
    let of = |n, marks| mesimon_core::team::HelperMarks { n, marks };
    theirs.helper_marks.insert(studio.id().to_hex(), of(1, vec![mark(7, "studio's")]));
    let r = b.seat_record(&studio, &seat, id, 2, SharedObject::SeatHands(theirs));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    assert_eq!(shows(&b), (false, vec!["mine".into(), "studio's".into()]));
    assert_eq!(sent(&b, id).helper_marks.len(), 2, "both are passed on");
    b.accept(id);

    // The laptop, which heard of neither, states its own.
    let mut theirs = SharedSeatHands { ticket: t, ..Default::default() };
    theirs.helper_marks.insert(laptop.id().to_hex(), of(1, vec![mark(9, "laptop's")]));
    let r = b.seat_record(&laptop, &seat, id, 4, SharedObject::SeatHands(theirs));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    let all = || vec!["mine".to_string(), "studio's".into(), "laptop's".into()];
    assert_eq!(shows(&b), (false, all()));
    let known = sent(&b, id);
    b.accept(id);

    // The studio's goes down; the laptop's older copy of it comes later.
    let mut lowered = known.clone();
    lowered.helper_marks.insert(studio.id().to_hex(), of(2, Vec::new()));
    let r = b.seat_record(&studio, &seat, id, 6, SharedObject::SeatHands(lowered));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    let r = b.seat_record(&laptop, &seat, id, 7, SharedObject::SeatHands(known));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    assert_eq!(shows(&b), (false, vec!["mine".into(), "laptop's".into()]));

    // Lowered here, after a restart too, and no sibling's copy brings it back.
    b.restart_state();
    b.d.save_ticket_change(t, |t| {
        t.set_mark(key, None);
    })
    .unwrap();
    b.d.team_seat_outgoing();
    let said = sent(&b, id);
    assert!(said.helper_marks[&b.d.seat_me().unwrap().to_hex()].marks.is_empty());
    assert_eq!(shows(&b), (false, vec!["laptop's".into()]));
}

/// T-2032: a start that could not read `sessions.json` still states the marks
/// of this computer's helpers, and shows them, whatever a sibling sends. A
/// sibling's mark is not taken for one of them.
#[test]
fn helpers_unread_here_keep_their_marks_on_the_seat() {
    use mesimon_core::board::SessionRecord;
    let (mut b, studio, seat) = Bed::seat_pair();
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("asks")));
    let state = SessionState::Running;
    let mut rec = SessionRecord::new(
        uuid::Uuid::from_u128(5),
        SessionKind::Claude,
        t,
        vec![],
        "/r".into(),
        state,
    );
    rec.role = Some("Review".into());
    let key = rec.seat_key();
    b.d.board.sessions.push(rec);
    b.d.save_ticket_change(t, |t| {
        t.set_mark(key, Some(mark(5, "mine")));
    })
    .unwrap();
    b.d.team_seat_outgoing();
    let id = b.d.seat_hands_object(t).unwrap();
    b.accept(id);
    let of = |n, marks| mesimon_core::team::HelperMarks { n, marks };
    let theirs = |n, marks| {
        let mut theirs = SharedSeatHands { ticket: t, ..Default::default() };
        theirs.helper_marks.insert(studio.id().to_hex(), of(n, marks));
        SharedObject::SeatHands(theirs)
    };
    let shows = |b: &Bed| -> Vec<String> {
        let marks = &b.d.board.ticket(t).unwrap().helper_hands;
        marks.iter().map(|r| r.reason.clone()).collect()
    };
    let me = b.d.seat_me().unwrap().to_hex();
    let stated = |b: &Bed| b.state().seat_marks[&t][&me].clone();
    let before = stated(&b);
    assert_eq!(before.marks.len(), 1);

    // The restart that cannot read them.
    b.restart_state();
    let sessions = std::mem::take(&mut *b.d.board.sessions);
    b.d.sessions_unread = true;
    b.d.team_seat_outgoing();
    let r = b.seat_record(&studio, &seat, id, 2, theirs(1, vec![mark(7, "studio's")]));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    b.d.team_seat_outgoing();
    assert_eq!(shows(&b), ["mine", "studio's"]);
    assert_eq!(stated(&b), before, "stated as it was, the studio's not among them");
    b.accept(id);
    let r = b.seat_record(&studio, &seat, id, 4, theirs(2, Vec::new()));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    assert_eq!(shows(&b), ["mine"], "the studio still takes its own down");
    assert_eq!(stated(&b), before);

    // Read again, and the helper gone: this computer says so.
    b.restart_state();
    b.d.sessions_unread = false;
    *b.d.board.sessions = sessions;
    b.d.team_seat_outgoing();
    assert_eq!((shows(&b).len(), stated(&b)), (1, before));
    b.d.board.sessions.retain(|s| s.seat_key() != key);
    b.d.team_seat_outgoing();
    assert!(shows(&b).is_empty() && stated(&b).marks.is_empty());
}

/// T-2032: a ticket a rename left aside keeps what each computer stated of its
/// marks, so a start that lands it and could not read `sessions.json` does not
/// take the studio's for its own, and the studio's clear takes it down on both.
/// A mark nobody stated is shown and stated by nobody until the sessions say
/// whose it is.
#[test]
fn a_landed_tickets_marks_stay_with_the_computer_that_stated_them() {
    use mesimon_core::board::SessionRecord;
    let (mut b, studio, seat) = Bed::seat_pair();
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("asks")));
    let helper = |by: u128, role: &str| {
        let (id, state) = (uuid::Uuid::from_u128(by), SessionState::Running);
        let mut rec = SessionRecord::new(id, SessionKind::Claude, t, vec![], "/r".into(), state);
        rec.role = Some(role.into());
        rec
    };
    let rec = helper(5, "Review");
    let key = rec.seat_key();
    b.d.board.sessions.push(rec);
    b.d.save_ticket_change(t, |t| {
        t.set_mark(key, Some(mark(5, "mine")));
    })
    .unwrap();
    b.d.team_seat_outgoing();
    let id = b.d.seat_hands_object(t).unwrap();
    b.accept(id);
    let theirs = |b: &Bed, n, marks| {
        let helper_marks = b.state().seat_marks[&t].clone();
        let mut theirs = SharedSeatHands { ticket: t, helper_marks, ..Default::default() };
        let stated = mesimon_core::team::HelperMarks { n, marks };
        theirs.helper_marks.insert(studio.id().to_hex(), stated);
        theirs
    };
    let said = theirs(&b, 1, vec![mark(7, "studio's")]);
    let r = b.seat_record(&studio, &seat, id, 2, SharedObject::SeatHands(said));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    let me = b.d.seat_me().unwrap().to_hex();
    let shows = |b: &Bed| -> Vec<String> {
        let marks = &b.d.board.ticket(t).unwrap().helper_hands;
        marks.iter().map(|r| r.reason.clone()).collect()
    };
    let states = |b: &Bed| -> Vec<String> {
        b.state().seat_marks[&t][&me].marks.iter().map(|r| r.reason.clone()).collect()
    };
    assert_eq!(shows(&b), ["mine", "studio's"]);
    // Raised as the daemon stopped, so never stated.
    let mut unstated = b.d.board.ticket(t).unwrap().clone();
    unstated.helper_hands.push(mark(9, "whose?"));
    store::save_ticket(&b.d.paths, &unstated).unwrap();

    // Left aside by a rename, its new key taken, through a start and its passes.
    let short = b.d.board.ticket(t).unwrap().short_key.clone();
    let base = b.d.paths.board_dir.join("board/tickets");
    let aside = base.join(format!(".rekey-{t}"));
    std::fs::rename(base.join(&short), &aside).unwrap();
    let text = std::fs::read_to_string(aside.join("ticket.toml")).unwrap();
    std::fs::write(aside.join("ticket.toml"), text.replace(&short, "T-99")).unwrap();
    std::fs::create_dir(base.join("T-99")).unwrap();
    let kept = b.state().seat_marks[&t].clone();
    b.d.board.tickets.retain(|x| x.id != t);
    b.restart_state();
    let sessions = std::mem::take(&mut *b.d.board.sessions);
    b.d.sessions_unread = true;
    b.d.team_restore_stranded();
    assert!(b.d.ticket_stranded(t));
    b.d.team_seat_outgoing();
    assert_eq!(b.state().seat_marks[&t], kept, "a ticket aside is not gone");

    // It lands, and the sessions are still unread.
    std::fs::remove_dir(base.join("T-99")).unwrap();
    b.restart_state();
    b.d.team_restore_stranded();
    b.d.team_seat_outgoing();
    let shown = |b: &Bed| {
        let mut shown = shows(b);
        shown.sort();
        shown
    };
    assert_eq!(shown(&b), ["mine", "studio's", "whose?"]);
    assert_eq!(states(&b), ["mine"], "neither the studio's nor the unknown one");

    // The studio takes its own down.
    let cleared = theirs(&b, 2, Vec::new());
    let mut at_studio = cleared.helper_marks.clone();
    let revision = b.state().revision(&id.to_hex()).unwrap() + 1;
    let r = b.seat_record(&studio, &seat, id, revision, SharedObject::SeatHands(cleared));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    b.d.team_seat_outgoing();
    assert_eq!(shown(&b), ["mine", "whose?"]);
    crate::team::seat_plane::merge_marks(&mut at_studio, &b.state().seat_marks[&t]);
    let left: Vec<_> = at_studio.values().flat_map(|s| &s.marks).map(|r| &r.reason).collect();
    assert_eq!(left, ["mine"], "nothing sent back brings it up there");

    // The sessions are read: the unknown mark is this computer's helper's, or
    // nobody's.
    b.d.sessions_unread = false;
    *b.d.board.sessions = sessions;
    b.d.board.sessions.push(helper(9, "Audit"));
    b.d.team_seat_outgoing();
    assert_eq!(states(&b).len(), 2);
    b.d.board.sessions.retain(|s| s.id != uuid::Uuid::from_u128(9));
    b.d.team_seat_outgoing();
    assert_eq!((shown(&b), states(&b)), (vec!["mine".into()], vec!["mine".to_string()]));
}

/// T-2032: the first sync after an update has one digest of the whole object,
/// from a build that knew no helper's mark. A helper's hand raised here before
/// the sibling's clear arrives, for the crown or for the person, is still no
/// edit of the primary's mark, whether or not that start could save what it
/// read.
#[test]
fn a_helpers_mark_revives_no_cleared_mark_on_the_first_sync_after_an_update() {
    use mesimon_core::board::SessionRecord;
    let routes = ["crown", "person", "primary"];
    for (route, refused) in routes.into_iter().flat_map(|r| [(r, false), (r, true)]) {
        let (mut b, studio, seat) = Bed::seat_pair();
        let t = ulid::Ulid::new();
        b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("asks")));
        let helper = uuid::Uuid::from_u128(5);
        let state = SessionState::Running;
        let mut rec =
            SessionRecord::new(helper, SessionKind::Claude, t, vec![], "/r".into(), state);
        rec.role = Some("Review".into());
        let key = rec.seat_key();
        b.d.board.sessions.push(rec);
        b.d.save_ticket_change(t, |t| t.raised = Some(mark(1, "primary"))).unwrap();
        b.d.team_seat_outgoing();
        let id = b.d.seat_hands_object(t).unwrap();
        b.accept(id);
        // As the older build left it.
        let state = b.d.team.state.as_mut().unwrap();
        assert!(state.seat_digests.contains_key(&id.to_hex()));
        state.seat_raised.clear();
        state.save(&b.d.paths.team_file()).unwrap();
        // The update's first start.
        let saved = |b: &Bed| {
            let state = TeamState::load(&b.d.paths.team_file()).unwrap().unwrap();
            state.seat_raised.contains_key(&id.to_hex())
        };
        // A directory where the save's temp file goes refuses the write alone.
        let tmp = b.d.paths.team_file().with_extension("tmp");
        if refused {
            std::fs::create_dir(&tmp).unwrap();
        }
        b.d.seat_seed_primary_marks();
        if refused {
            std::fs::remove_dir(&tmp).unwrap();
        }
        assert_eq!(saved(&b), !refused);
        b.d.team.state_dirty = false;
        b.d.team_read_state();
        assert_eq!(b.d.team.state_dirty, refused, "owed to the next save");
        assert!(b.d.team_save() && saved(&b));

        b.d.save_ticket_change(t, |t| match route {
            "crown" => drop(t.set_mark(key, Some(mark(5, "mine")))),
            "person" => t.open_hands.push(mesimon_core::person_hand::OpenHand {
                id: "h".into(),
                by: format!("agent:{helper}"),
                at_ms: 1,
                reason: "mine".into(),
                ..Default::default()
            }),
            _ => t.raised = Some(mark(1, "primary, again")),
        })
        .unwrap();
        b.d.team_seat_outgoing();
        assert!(b.outbound(id).is_some(), "{route}: the change is on its way");
        let cleared = SharedSeatHands { ticket: t, ..Default::default() };
        let r = b.seat_record(&studio, &seat, id, 2, SharedObject::SeatHands(cleared));
        assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
        let shown = b.d.board.ticket(t).unwrap();
        assert_eq!(
            shown.raised.is_some(),
            route == "primary",
            "{route}, {refused}: only an edit of it stands"
        );
        let mine = shown.helper_hands.len() + shown.open_hands.len();
        assert_eq!(mine, usize::from(route != "primary"), "{route}: the helper's stands");
    }
}

/// T-2032: a person's hand raised here after the primary's mark was synced
/// leaves `seat_raised` alone to say the mark is not an edit. An older build
/// started offline before the upload goes does not drop it, so the studio's
/// clear still takes the mark down. An edit of the mark itself needs no stamp.
/// Nor does it matter that this run's start could not read `team.json`, whether
/// it reads again before the hand or after.
#[test]
fn an_older_build_after_a_persons_hand_revives_no_cleared_mark() {
    use mesimon_core::board::Raised;
    for case in ["loaded", "edited", "reads before", "reads after"] {
        let (edited, unread) = (case == "edited", case.starts_with("reads"));
        let (mut b, studio, seat) = Bed::seat_pair();
        let t = ulid::Ulid::new();
        b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("asks")));
        let mark = |reason: &str| Raised {
            at: "@1".into(),
            by: "agent:primary".into(),
            reason: reason.into(),
            for_crown: true,
        };
        b.d.save_ticket_change(t, |t| t.raised = Some(mark("primary"))).unwrap();
        b.d.team_seat_outgoing();
        let id = b.d.seat_hands_object(t).unwrap();
        b.accept(id);
        b.d.team_save();
        assert_eq!(team_stamp(&b), 4, "{case}: a start reads it again");

        let path = b.d.paths.team_file();
        if unread {
            block(&path);
            b.d.team.state = None;
            b.d.team_read_state();
            assert!(b.d.team.state.is_none(), "{case}");
        }
        if case == "reads before" {
            unblock(&path);
            b.d.team_tick();
            assert_eq!(team_stamp(&b), 4, "{case}: nothing moved yet");
        }
        let raise = |b: &mut Bed| {
            b.d.save_ticket_change(t, |t| {
                t.open_hands.push(mesimon_core::person_hand::OpenHand {
                    id: "h".into(),
                    by: "agent:helper".into(),
                    at_ms: 1,
                    reason: "mine".into(),
                    ..Default::default()
                });
                if edited {
                    t.raised = Some(mark("primary, again"));
                }
            })
        };
        raise(&mut b).unwrap();
        let stamp = if edited { 4 } else { 5 };
        if case == "reads after" {
            unblock(&path);
            assert_eq!(team_stamp(&b), 4, "{case}: the hand is saved all the same");
            b.d.team_tick();
        }
        assert_eq!(team_stamp(&b), stamp, "{case}: before any other save of it");
        assert_eq!(b.d.team.state.is_none(), unread, "{case}: nothing is shared meanwhile");
        b.d.team_seat_outgoing();
        b.d.team_save();
        assert_eq!(team_stamp(&b), stamp, "{case}");

        // Offline: the older build, then this one.
        let caps = b.d.team.caps.take();
        older_start(&mut b);
        b.d.board = store::load(&b.d.paths).unwrap().board;
        b.d.seat_seed_primary_marks();
        b.d.team_read_state();
        b.d.team_save();
        assert_eq!(team_stamp(&b), stamp, "{case}");

        // Back, and the studio's clear is there before the upload.
        b.d.team.caps = caps;
        b.d.team_seat_outgoing();
        assert!(b.outbound(id).is_some(), "{case}: still on its way");
        let cleared = SharedSeatHands { ticket: t, ..Default::default() };
        let r = b.seat_record(&studio, &seat, id, 2, SharedObject::SeatHands(cleared));
        assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
        let shown = b.d.board.ticket(t).unwrap();
        assert_eq!(shown.raised.is_some(), edited, "{case}: only an edit of it stands");
        assert_eq!(shown.open_hands.len(), 1, "{case}");
        b.d.team_tick();
        b.d.team_save();
        assert_eq!(team_stamp(&b), 4, "{case}");
    }
}

/// T-2032: the older build saved `team.json` last, so its one digest is all that
/// says the primary's mark was synced, and this build's start could not read it.
/// A person's hand raised once it reads again keeps the mark apart first, with a
/// helper's mark beside it or not, so the studio's clear still takes it down.
#[test]
fn a_persons_hand_keeps_the_mark_an_older_build_synced_past_an_unreadable_start() {
    use mesimon_core::board::SessionRecord;
    for helper in [false, true] {
        let (mut b, studio, seat) = Bed::seat_pair();
        let t = ulid::Ulid::new();
        b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("asks")));
        b.d.save_ticket_change(t, |t| t.raised = Some(mark(1, "primary"))).unwrap();
        b.d.team_seat_outgoing();
        let id = b.d.seat_hands_object(t).unwrap();
        b.accept(id);
        b.d.team_save();

        // Offline: the older build, then this one, which cannot read the file.
        let caps = b.d.team.caps.take();
        older_start(&mut b);
        let path = b.d.paths.team_file();
        block(&path);
        b.d.team.state = None;
        b.d.seat_seed_primary_marks();
        b.d.team_read_state();
        assert!(b.d.team.state.is_none());
        unblock(&path);
        b.d.team_tick();
        let mut kept = TeamState::load(&path).unwrap().unwrap();
        assert!(kept.seat_digests.contains_key(&id.to_hex()) && kept.seat_raised.is_empty());
        assert_eq!(team_stamp(&b), 4, "nothing moved yet");

        let state = SessionState::Running;
        let by = uuid::Uuid::from_u128(5);
        let mut rec = SessionRecord::new(by, SessionKind::Claude, t, vec![], "/r".into(), state);
        rec.role = Some("Review".into());
        let key = rec.seat_key();
        b.d.board.sessions.push(rec);
        b.d.save_ticket_change(t, |t| {
            t.open_hands.push(mesimon_core::person_hand::OpenHand {
                id: "h".into(),
                by: format!("agent:{by}"),
                at_ms: 1,
                reason: "mine".into(),
                ..Default::default()
            });
            if helper {
                t.set_mark(key, Some(mark(5, "helper's")));
            }
        })
        .unwrap();
        assert_eq!(team_stamp(&b), 5, "{helper}: before any other save of it");
        // The mark and the stamp, and nothing else of the file.
        let saved = TeamState::load(&path).unwrap().unwrap();
        assert_eq!(saved.seat_raised.len(), 1, "{helper}");
        kept.seat_raised = saved.seat_raised.clone();
        kept.stamp(true);
        let json = |s: &TeamState| serde_json::to_value(s).unwrap();
        assert_eq!(json(&saved), json(&kept), "{helper}");

        // This build again, and the studio's clear is there before the upload.
        b.d.board.tickets = store::load(&b.d.paths).unwrap().board.tickets;
        b.d.seat_seed_primary_marks();
        b.d.team_read_state();
        b.d.team_save();
        assert_eq!(team_stamp(&b), 5, "{helper}");
        b.d.team.caps = caps;
        b.d.team_seat_outgoing();
        assert!(b.outbound(id).is_some(), "{helper}: still on its way");
        let cleared = SharedSeatHands { ticket: t, ..Default::default() };
        let r = b.seat_record(&studio, &seat, id, 2, SharedObject::SeatHands(cleared));
        assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
        let shown = b.d.board.ticket(t).unwrap();
        assert!(shown.raised.is_none(), "{helper}: the studio took it down");
        assert_eq!(shown.open_hands.len(), 1, "{helper}");
        assert_eq!(shown.helper_hands.len(), usize::from(helper), "{helper}");
        b.d.team_tick();
        b.d.team_save();
        assert_eq!(team_stamp(&b), if helper { 5 } else { 4 }, "{helper}");
    }
}

/// T-2032: as above, and the write that keeps the mark apart fails while the
/// person's hand is saved. The tick writes it to the file as it is by then, from
/// the hands before the first edit, and the studio's clear still takes it down.
#[test]
fn a_mark_that_could_not_be_kept_apart_is_kept_by_the_tick() {
    let (mut b, studio, seat) = Bed::seat_pair();
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("asks")));
    b.d.save_ticket_change(t, |t| t.raised = Some(mark(1, "primary"))).unwrap();
    b.d.team_seat_outgoing();
    let id = b.d.seat_hands_object(t).unwrap();
    b.accept(id);
    b.d.team_save();

    // Offline: the older build, then this one, which cannot read the file.
    let caps = b.d.team.caps.take();
    older_start(&mut b);
    let path = b.d.paths.team_file();
    block(&path);
    b.d.team.state = None;
    b.d.seat_seed_primary_marks();
    b.d.team_read_state();
    unblock(&path);
    assert!(b.d.team.state.is_none());

    let hand = |b: &mut Bed, id: &str| {
        let hand = mesimon_core::person_hand::OpenHand {
            id: id.into(),
            by: format!("agent:{}", uuid::Uuid::from_u128(1)),
            at_ms: 1,
            reason: id.into(),
            ..Default::default()
        };
        b.d.save_ticket_change(t, |t| t.open_hands.push(hand))
    };
    // A directory where a save's temp file goes refuses that write alone.
    let tmp = path.with_extension("tmp");
    std::fs::create_dir(&tmp).unwrap();
    // The ticket's own save refused too: nothing is left of the edit.
    let key = b.d.board.ticket(t).unwrap().short_key.clone();
    let ticket_tmp = store::ticket_path(&b.d.paths, &key).with_extension("tmp");
    std::fs::create_dir(&ticket_tmp).unwrap();
    assert!(hand(&mut b, "refused").is_err());
    assert!(b.d.team.pending_primary_marks.is_empty());
    std::fs::remove_dir(&ticket_tmp).unwrap();
    // Two edits: the hands before the first are the ones that were synced.
    hand(&mut b, "one").unwrap();
    hand(&mut b, "two").unwrap();
    assert_eq!(store::load(&b.d.paths).unwrap().board.ticket(t).unwrap().open_hands.len(), 2);
    b.d.ticks = DEVICE_CHECK_EVERY;
    b.d.team_tick();
    std::fs::remove_dir(&tmp).unwrap();
    let mut newer = TeamState::load(&path).unwrap().unwrap();
    assert!(team_stamp(&b) == 4 && newer.seat_raised.is_empty(), "refused so far");

    // The file moves on before the retry, which keeps all else it says.
    newer.cursor += 7;
    newer.save(&path).unwrap();
    b.d.ticks += DEVICE_CHECK_EVERY;
    b.d.team_tick();
    assert_eq!(team_stamp(&b), 5);
    let saved = TeamState::load(&path).unwrap().unwrap();
    assert!(saved.seat_raised.contains_key(&id.to_hex()));
    newer.seat_raised = saved.seat_raised.clone();
    newer.stamp(true);
    let json = |s: &TeamState| serde_json::to_value(s).unwrap();
    assert_eq!(json(&saved), json(&newer));
    assert!(b.d.team.state.is_none(), "the run still shares nothing");
    assert!(b.d.team.pending_primary_marks.is_empty());

    // This build again, and the studio's clear is there before the upload.
    b.d.board.tickets = store::load(&b.d.paths).unwrap().board.tickets;
    b.d.seat_seed_primary_marks();
    b.d.team_read_state();
    b.d.team.caps = caps;
    b.d.team_seat_outgoing();
    assert!(b.outbound(id).is_some(), "still on its way");
    let cleared = SharedSeatHands { ticket: t, ..Default::default() };
    let r = b.seat_record(&studio, &seat, id, 2, SharedObject::SeatHands(cleared));
    assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    let shown = b.d.board.ticket(t).unwrap();
    assert!(shown.raised.is_none(), "the studio took it down");
    assert_eq!(shown.open_hands.len(), 2);
    b.d.team_tick();
    b.d.team_save();
    assert_eq!(team_stamp(&b), 4);
}

/// Tickets whose primary's mark an older build synced, on a run of this build
/// that could not read `team.json` as it started, though it reads again by now.
fn unloaded_after_an_older_build(tickets: usize) -> (Bed, Vec<ulid::Ulid>) {
    let (mut b, studio, _) = Bed::seat_pair();
    let ids: Vec<_> = (0..tickets).map(|_| ulid::Ulid::new()).collect();
    for (n, t) in ids.iter().enumerate() {
        b.apply(b.record_by(&studio, ObjectId::from(*t), 1 + n as u64, 0, ticket("asks")));
        b.d.save_ticket_change(*t, |t| t.raised = Some(mark(1 + n as u128, "primary"))).unwrap();
        b.d.team_seat_outgoing();
        b.accept(b.d.seat_hands_object(*t).unwrap());
    }
    b.d.team_save();
    b.d.team.caps = None;
    older_start(&mut b);
    let path = b.d.paths.team_file();
    block(&path);
    b.d.team.state = None;
    b.d.seat_seed_primary_marks();
    b.d.team_read_state();
    unblock(&path);
    assert!(b.d.team.state.is_none() && team_stamp(&b) == 4);
    (b, ids)
}

/// A person's hand raised on `t`.
fn raise_hand_on(b: &mut Bed, t: ulid::Ulid, id: &str) -> Result<(), String> {
    let hand = mesimon_core::person_hand::OpenHand {
        id: id.into(),
        by: "agent:x".into(),
        at_ms: 1,
        reason: id.into(),
        ..Default::default()
    };
    b.d.save_ticket_change(t, |t| t.open_hands.push(hand))
}

/// `edit` with the ticket's own file alone refusing its write.
fn with_ticket_refused(b: &mut Bed, t: ulid::Ulid, edit: impl FnOnce(&mut Bed)) {
    let key = b.d.board.ticket(t).unwrap().short_key.clone();
    let tmp = store::ticket_path(&b.d.paths, &key).with_extension("tmp");
    std::fs::create_dir(&tmp).unwrap();
    edit(b);
    std::fs::remove_dir(&tmp).unwrap();
}

/// `team.json` as it is, whole.
fn team_json(b: &Bed) -> serde_json::Value {
    let saved = TeamState::load(&b.d.paths.team_file()).unwrap().unwrap();
    serde_json::to_value(saved).unwrap()
}

/// T-2032: the ticket's write alone fails, after `team.json` took the mark and
/// its stamp for it. Both go again, or no tick would take them down in a run
/// that never read the file, and an older build would share nothing.
#[test]
fn a_refused_ticket_leaves_nothing_of_its_edit_in_the_sharing_state() {
    let (mut b, ids) = unloaded_after_an_older_build(1);
    let before = team_json(&b);
    with_ticket_refused(&mut b, ids[0], |b| {
        assert!(raise_hand_on(b, ids[0], "refused").is_err());
    });
    assert!(b.d.board.ticket(ids[0]).unwrap().open_hands.is_empty());
    for _ in 0..3 {
        assert_eq!(team_stamp(&b), 4);
        assert_eq!(team_json(&b), before);
        assert!(b.d.team.pending_primary_marks.is_empty());
        b.d.ticks += DEVICE_CHECK_EVERY;
        b.d.team_tick();
    }
    assert_eq!((team_stamp(&b), team_json(&b)), (4, before));
    older_start(&mut b);
    assert!(b.d.team.state.is_some(), "the older build still shares");
}

/// T-2032: what an edit that was saved needs of `team.json` outlives another's
/// refusal: a mark on the file already, or one that waited and was written by the
/// refused edit's own look, the same ticket's included.
#[test]
fn a_refused_ticket_keeps_the_marks_of_saved_edits() {
    for case in ["on file", "waiting", "waiting, same ticket"] {
        let (mut b, ids) = unloaded_after_an_older_build(2);
        let (kept, refused) = (ids[0], ids[usize::from(case != "waiting, same ticket")]);
        let state = TeamState::load(&b.d.paths.team_file()).unwrap().unwrap();
        let seat_ids = crypto::derive_seat_id_key(&state.seat_key(0).unwrap());
        let hex = ObjectId::seat_hands(&seat_ids, kept).to_hex();
        let tmp = b.d.paths.team_file().with_extension("tmp");
        if case != "on file" {
            std::fs::create_dir(&tmp).unwrap();
        }
        raise_hand_on(&mut b, kept, "saved").unwrap();
        if case != "on file" {
            std::fs::remove_dir(&tmp).unwrap();
            assert_eq!(team_stamp(&b), 4, "{case}");
            assert!(b.d.team.pending_primary_marks.contains_key(&kept), "{case}");
        }
        with_ticket_refused(&mut b, refused, |b| {
            assert!(raise_hand_on(b, refused, "refused").is_err(), "{case}");
        });
        for _ in 0..2 {
            assert_eq!(team_stamp(&b), 5, "{case}");
            let saved = TeamState::load(&b.d.paths.team_file()).unwrap().unwrap();
            assert_eq!(saved.seat_raised.keys().collect::<Vec<_>>(), [&hex], "{case}");
            assert!(b.d.team.pending_primary_marks.is_empty(), "{case}");
            b.d.ticks += DEVICE_CHECK_EVERY;
            b.d.team_tick();
        }
    }
}

/// T-2032: a helper's mark whose ticket could not be written takes its stamp
/// back too, in the run's state as in the file, unless another ticket has one up.
#[test]
fn a_refused_helpers_mark_takes_its_stamp_back() {
    for (loaded, other) in [(false, false), (true, false), (false, true), (true, true)] {
        let case = format!("loaded {loaded}, another's {other}");
        let (mut b, ids) = unloaded_after_an_older_build(2);
        if loaded {
            b.d.seat_seed_primary_marks();
            b.d.team_read_state();
            assert!(b.d.team.state.is_some(), "{case}");
        }
        let mark = |b: &mut Bed, t: ulid::Ulid| {
            use mesimon_core::board::{Raised, SessionRecord};
            let (id, state) = (uuid::Uuid::new_v4(), SessionState::Running);
            let mut rec =
                SessionRecord::new(id, SessionKind::Claude, t, vec![], "/r".into(), state);
            rec.role = Some("Review".into());
            let key = rec.seat_key();
            b.d.board.sessions.push(rec);
            let mark = Raised {
                at: "@1".into(),
                by: format!("agent:{id}"),
                reason: "helper's".into(),
                for_crown: true,
            };
            b.d.save_ticket_change(t, |t| drop(t.set_mark(key, Some(mark))))
        };
        if other {
            mark(&mut b, ids[1]).unwrap();
        }
        let before = team_json(&b);
        with_ticket_refused(&mut b, ids[0], |b| assert!(mark(b, ids[0]).is_err(), "{case}"));
        let stamp = if other { 5 } else { 4 };
        assert_eq!((team_stamp(&b), team_json(&b)), (stamp, before), "{case}");
        let state = b.d.team.state.as_ref().map(|s| u64::from(s.schema_version));
        assert_eq!(state, loaded.then_some(stamp), "{case}");
        b.d.ticks += DEVICE_CHECK_EVERY;
        b.d.team_tick();
        assert_eq!(team_stamp(&b), stamp, "{case}");
    }
}

/// T-2032: a shared-checkout Codex agent marked exited while its runtime stops
/// is still this computer's: the ticket is let go when the cleanup is done.
#[test]
fn a_stopping_helper_keeps_its_ticket_here_until_its_cleanup() {
    use mesimon_core::board::SessionRecord;
    let (mut b, studio, _) = Bed::seat_pair();
    let t = ulid::Ulid::new();
    b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("stopping")));
    let state = SessionState::Exited { reason: ExitReason::Killed };
    let id = uuid::Uuid::from_u128(5);
    let mut rec = SessionRecord::new(id, SessionKind::Codex, t, vec![], "/r".into(), state);
    (rec.role, rec.codex_stopping) = (Some("Review".into()), true);
    b.d.board.sessions.push(rec);
    b.d.team_seat_outgoing();
    let me = ObjectId::seat_presence(b.d.seat_me().unwrap());
    let holds = |b: &Bed| match b.outbound(me) {
        Some(RecordBody { object: SharedObject::SeatPresence(p), .. }) => {
            p.tickets.iter().any(|r| r.ticket == t && r.owned())
        }
        _ => false,
    };
    assert!(holds(&b) && b.d.seat_local_since(t).is_some());
    b.accept(me);
    b.d.board.sessions[0].codex_stopping = false;
    b.d.team_seat_outgoing();
    assert!(b.outbound(me).is_some() && !holds(&b), "released");
    assert!(b.d.seat_local_since(t).is_none());
}

/// A ticket with a mark of this computer's helper Review, `mine`, and one of the
/// studio's, `studio's`, each stated by its own computer.
struct Marked {
    b: Bed,
    studio: DeviceKeys,
    seat: SeatKey,
    t: ulid::Ulid,
    /// Review's.
    key: mesimon_core::seat::SeatKey,
    /// The ticket's hands on the seat plane.
    object: ObjectId,
}

impl Marked {
    fn new(hands: Vec<mesimon_core::person_hand::OpenHand>) -> Self {
        use mesimon_core::board::SessionRecord;
        let (mut b, studio, seat) = Bed::seat_pair();
        let t = ulid::Ulid::new();
        b.apply(b.record_by(&studio, ObjectId::from(t), 1, 0, ticket("asks")));
        let (id, state) = (uuid::Uuid::from_u128(5), SessionState::Running);
        let mut rec = SessionRecord::new(id, SessionKind::Claude, t, vec![], "/r".into(), state);
        rec.role = Some("Review".into());
        let key = rec.seat_key();
        b.d.board.sessions.push(rec);
        b.d.save_ticket_change(t, |t| {
            t.set_mark(key, Some(mark(5, "mine")));
            t.open_hands = hands;
        })
        .unwrap();
        b.d.team_seat_outgoing();
        let object = b.d.seat_hands_object(t).unwrap();
        b.accept(object);
        let mut bed = Self { b, studio, seat, t, key, object };
        bed.studio_states(1, vec![mark(7, "studio's")]);
        assert_eq!(bed.file(), bed.both());
        bed
    }

    /// The studio's record of the ticket's hands, its own marks `n`th.
    fn studio_states(&mut self, n: u64, marks: Vec<mesimon_core::board::Raised>) {
        let b = &mut self.b;
        let t = b.d.board.ticket(self.t).unwrap();
        let hands = t.person_hands().without_detail();
        let helper_marks = b.state().seat_marks[&self.t].clone();
        let raised = t.raised.clone();
        let mut theirs = SharedSeatHands { ticket: self.t, hands, raised, helper_marks };
        let said = mesimon_core::team::HelperMarks { n, marks };
        theirs.helper_marks.insert(self.studio.id().to_hex(), said);
        let revision = b.state().revision(&self.object.to_hex()).unwrap() + 1;
        let body = SharedObject::SeatHands(theirs);
        let r = b.seat_record(&self.studio, &self.seat, self.object, revision, body);
        assert_eq!(b.d.team_apply_record(&r), ApplyOutcome::Applied);
    }

    /// The ticket file's stamp and marks.
    fn file(&self) -> (i64, Vec<String>) {
        let paths = &self.b.d.paths;
        let board = store::load(paths).unwrap().board;
        let ticket = board.ticket(self.t).unwrap();
        let file = paths.board_dir.join("board/tickets").join(&ticket.short_key);
        let text = std::fs::read_to_string(file.join("ticket.toml")).unwrap();
        let toml: toml::Value = toml::from_str(&text).unwrap();
        let marks = ticket.helper_hands.iter().map(|r| r.reason.clone()).collect();
        (toml["schema_version"].as_integer().unwrap(), marks)
    }

    fn both(&self) -> (i64, Vec<String>) {
        (store::TICKET_SCHEMA_HELPERS.into(), vec!["mine".into(), "studio's".into()])
    }

    /// What the seat's computers have stated of the ticket's helpers.
    fn stated(&self) -> crate::team::seat_plane::SeatMarks {
        self.b.state().seat_marks.get(&self.t).cloned().unwrap_or_default()
    }

    /// A start of this build, from the files, with the sessions as they were.
    fn starts(&mut self) {
        let d = &mut self.b.d;
        let sessions = std::mem::take(&mut d.board.sessions);
        d.board = store::load(&d.paths).unwrap().board;
        d.board.sessions = sessions;
        d.team_read_state();
        d.team_restore_stranded();
        d.team_save();
        d.team_after_broadcast();
    }
}

/// The schema `team.json` is stamped.
fn team_stamp(b: &Bed) -> u64 {
    let text = std::fs::read_to_string(b.d.paths.team_file()).unwrap();
    serde_json::from_str::<serde_json::Value>(&text).unwrap()["schema_version"].as_u64().unwrap()
}

/// T-2032: the seat's only other computer is removed with a helper's mark up.
/// No plane is left to pass on a clear, so its mark comes down here, and the
/// local helper's stays until it is lowered; the ticket file then takes back the
/// stamp of what else it holds. Out of reach, the computer still has its mark.
#[test]
fn the_last_siblings_mark_goes_with_it() {
    use mesimon_core::person_hand::OpenHand;
    let asks = |ask: bool| -> OpenHand {
        let mut hand = serde_json::json!({ "id": "h", "by": "agent:x", "reason": "which?" });
        if ask {
            hand["ask"] = serde_json::json!({ "kind": "question", "why": "why" });
        }
        serde_json::from_value(hand).unwrap()
    };
    let stamps = [
        (vec![], store::TICKET_SCHEMA),
        (vec![asks(false)], store::TICKET_SCHEMA_HANDS),
        (vec![asks(true)], store::TICKET_SCHEMA_ANSWERS),
    ];
    let cases =
        stamps.into_iter().flat_map(|(h, stamp)| [(h.clone(), stamp, false), (h, stamp, true)]);
    for (hands, stamp, restarts) in cases {
        let case = format!("{stamp}, restarts {restarts}");
        let mut m = Marked::new(hands);
        let (helpers, both) = (i64::from(store::TICKET_SCHEMA_HELPERS), m.both());

        // Offline, sharing off, signed out: the studio is still of the seat.
        let device = m.b.d.team.device.clone();
        m.b.d.team.caps = None;
        m.b.d.team.sync_word = "offline";
        m.b.d.team.sharing_on = false;
        m.b.d.retire_unowned_marks();
        m.b.d.team.set_device(None);
        m.b.d.retire_unowned_marks();
        m.b.restart_state();
        m.b.d.team_restore_stranded();
        assert_eq!(m.file(), both, "{case}");
        m.b.d.team.set_device(device);
        m.b.d.team.sharing_on = true;

        // Removed while the sessions are unread: whose is whose waits.
        m.b.d.sessions_unread = true;
        assert!(matches!(m.b.d.team_revoke(m.studio.id().to_hex()), Response::Ok), "{case}");
        assert!(m.b.d.seat_siblings().is_empty(), "{case}");
        m.b.d.retire_unowned_marks();
        assert_eq!(m.file(), both, "{case}");

        m.b.d.sessions_unread = false;
        if restarts {
            m.b.restart_state();
            m.b.d.team_restore_stranded();
        } else {
            m.b.d.retire_unowned_marks();
        }
        assert_eq!(m.file(), (helpers, vec!["mine".to_string()]), "{case}");
        m.b.d.save_ticket_change(m.t, |t| drop(t.set_mark(m.key, None))).unwrap();
        m.b.d.retire_unowned_marks();
        assert_eq!(m.file(), (i64::from(stamp), vec![]), "{case}");
    }
}

/// T-2032: a deleted ticket's undo gives it back with what each computer stated
/// of its marks and how often, so the studio's stays the studio's: a restart
/// leaves it up, its clear takes it down, and no older copy brings it back. What
/// was stated goes when the undo does.
#[test]
fn an_undone_delete_keeps_what_each_computer_stated() {
    let mut m = Marked::new(vec![]);
    let (stated, both) = (m.stated(), m.both());
    assert_eq!(stated.len(), 2);
    assert!(matches!(m.b.d.delete_ticket(m.t, true), Response::Ok));
    m.b.d.team_seat_outgoing();
    m.b.d.seat_forget_gone_marks();
    assert_eq!(m.stated(), stated, "it can still come back");
    assert!(matches!(m.b.d.restore_ticket(m.t), Response::Ok));
    m.b.d.retire_unowned_marks();
    assert_eq!((m.file(), m.stated()), (both.clone(), stated.clone()));
    m.b.d.team_save();
    m.starts();
    assert_eq!((m.file(), m.stated()), (both, stated.clone()));

    let studio = m.studio.id().to_hex();
    m.studio_states(2, vec![]);
    let mine = (store::TICKET_SCHEMA_HELPERS.into(), vec!["mine".to_string()]);
    assert_eq!(m.file(), mine);
    m.studio_states(1, stated[&studio].marks.clone());
    assert_eq!((m.file(), m.stated()[&studio].n), (mine, 2), "an older copy");

    assert!(matches!(m.b.d.delete_ticket(m.t, true), Response::Ok));
    m.b.d.grace.get_mut(&m.t).unwrap().expires = Instant::now();
    m.b.d.expire_grace();
    assert!(m.stated().is_empty(), "gone for good");
    assert_eq!(team_stamp(&m.b), 5);
    m.b.d.team_tick();
    assert_eq!(team_stamp(&m.b), 4);
}

/// The start of a build that reads `team.json` up to 4 and tickets up to 9, as
/// `e57ef012` is: a newer sharing state is left where it is and nothing is
/// shared. One it reads loses what that build has no field for, and a published
/// ticket it skipped goes out as deleted.
fn older_start(b: &mut Bed) {
    let path = b.d.paths.team_file();
    b.d.board.tickets.retain(|t| !t.names_helpers());
    if team_stamp(b) > 4 {
        b.d.team.state = None;
    } else {
        b.d.team_read_state();
        let state = b.d.team.state.as_mut().unwrap();
        state.seat_marks.clear();
        state.seat_raised.clear();
    }
    b.d.team_after_broadcast();
    if let Some(state) = b.d.team.state.as_ref() {
        state.save(&path).unwrap();
    }
}

/// T-2032: a build from before helpers, started once between two starts of this
/// one, publishes no deletion of the ticket it cannot read and loses nothing the
/// seat's other computers stated.
#[test]
fn an_older_build_between_two_starts_deletes_nothing() {
    let mut m = Marked::new(vec![]);
    m.b.d.team_save();
    let object = ObjectId::from(m.t).to_hex();
    let published = |b: &Bed| b.state().published.contains_key(&object);
    assert!(published(&m.b));
    let (stated, before) = (m.stated(), std::fs::read(m.b.d.paths.team_file()).unwrap());
    assert_eq!(team_stamp(&m.b), 5);

    // Read before the next start, which would queue the ticket itself again.
    let deletes = |b: &Bed| {
        let gone = |o: &crate::team::state::Outbound| match &o.body.object {
            SharedObject::Ticket(t) => t.deleted,
            _ => false,
        };
        let saved = TeamState::load(&b.d.paths.team_file()).unwrap().unwrap();
        saved.outbox.iter().filter(|o| gone(o)).count()
    };
    older_start(&mut m.b);
    assert_eq!(deletes(&m.b), 0);
    assert_eq!(std::fs::read(m.b.d.paths.team_file()).unwrap(), before);
    m.starts();
    m.b.d.team_save();
    assert_eq!(deletes(&m.b), 0);
    assert!(published(&m.b));
    m.b.d.team.caps = None;
    m.b.d.retire_unowned_marks();
    assert_eq!((m.file(), m.stated()), (m.both(), stated), "offline too");
}

/// T-2032: `team.json` is stamped for a helper's mark before the ticket is, on a
/// board no other computer shares too, and takes its earlier stamp back once the
/// last mark is down. Where it cannot be, the ticket is not written either.
#[test]
fn the_sharing_state_is_stamped_ahead_of_the_ticket() {
    use mesimon_core::board::{Raised, SessionRecord};
    let mut b = Bed::owner().sharing();
    let t = ulid::Ulid::new();
    let kai = DeviceKeys::generate();
    b.with_writer(&kai, Role::Contributor);
    b.apply(b.record_by(&kai, ObjectId::from(t), 1, 0, ticket("asks")));
    b.d.team_save();
    assert_eq!(team_stamp(&b), 4);
    let (id, state) = (uuid::Uuid::from_u128(5), SessionState::Running);
    let mut rec = SessionRecord::new(id, SessionKind::Claude, t, vec![], "/r".into(), state);
    rec.role = Some("Review".into());
    let key = rec.seat_key();
    b.d.board.sessions.push(rec);
    let mark = Raised {
        at: "@1".into(),
        by: format!("agent:{id}"),
        reason: "mine".into(),
        for_crown: true,
    };
    // A directory where the save's temp file goes refuses the write alone.
    let tmp = b.d.paths.team_file().with_extension("tmp");
    std::fs::create_dir(&tmp).unwrap();
    let raise =
        |b: &mut Bed| b.d.save_ticket_change(t, |t| drop(t.set_mark(key, Some(mark.clone()))));
    assert!(raise(&mut b).is_err());
    let on_disk = |b: &Bed| store::load(&b.d.paths).unwrap().board.ticket(t).unwrap().clone();
    assert!(on_disk(&b).helper_hands.is_empty() && !b.d.board.ticket(t).unwrap().has_open_hand());
    std::fs::remove_dir(&tmp).unwrap();

    // There, and unreadable as the daemon starts: not the same as not shared.
    let (path, away) = (b.d.paths.team_file(), b.d.paths.team_file().with_extension("away"));
    block(&path);
    b.d.team.state = None;
    b.d.team_read_state();
    assert!(b.d.team.state.is_none());
    assert!(raise(&mut b).is_err());
    assert!(on_disk(&b).helper_hands.is_empty() && !b.d.board.ticket(t).unwrap().has_open_hand());
    // It reads again, and is stamped though this run shares nothing.
    unblock(&path);
    assert_eq!(team_stamp(&b), 4);
    raise(&mut b).unwrap();
    assert_eq!((team_stamp(&b), on_disk(&b).helper_hands.len()), (5, 1));
    // No file at all is a board no one shares.
    std::fs::rename(&path, &away).unwrap();
    b.d.save_ticket_change(t, |t| drop(t.set_mark(key, None))).unwrap();
    raise(&mut b).unwrap();
    assert!(!path.exists());
    b.d.save_ticket_change(t, |t| drop(t.set_mark(key, None))).unwrap();
    std::fs::rename(&away, &path).unwrap();
    b.d.team_read_state();
    b.d.team_save();
    assert_eq!(team_stamp(&b), 4);

    raise(&mut b).unwrap();
    assert_eq!(team_stamp(&b), 5, "before any other save of it");
    b.d.team_tick();
    assert_eq!((team_stamp(&b), on_disk(&b).helper_hands.len()), (5, 1));
    b.d.save_ticket_change(t, |t| drop(t.set_mark(key, None))).unwrap();
    assert_eq!(team_stamp(&b), 5, "the ticket first");
    b.d.team_tick();
    assert_eq!(team_stamp(&b), 4);
}

/// A helper's note as another board wrote it.
fn helpers_note(t: ulid::Ulid, body: &str) -> RecordBody {
    let RecordBody { schema, object: SharedObject::Note(mut note) } =
        project::note_body(t, body.into())
    else {
        unreachable!()
    };
    note.helper = Some("Review".into());
    RecordBody { schema, object: SharedObject::Note(note) }
}

fn note_sent(b: &Bed, n: ulid::Ulid) -> mesimon_core::team::SharedNote {
    match b.outbound(ObjectId::from(n)) {
        Some(RecordBody { object: SharedObject::Note(note), .. }) => note,
        other => panic!("{other:?}"),
    }
}

fn helper_of(b: &Bed, t: ulid::Ulid, n: ulid::Ulid) -> Option<String> {
    b.d.board.ticket(t).unwrap().note(n).unwrap().helper.clone()
}

/// An agent on `t`: a helper by the name of `role`, or the primary.
fn seat_agent(b: &mut Bed, t: ulid::Ulid, n: u128, role: Option<&str>) -> uuid::Uuid {
    use mesimon_core::board::SessionRecord;
    let (id, state) = (uuid::Uuid::from_u128(n), SessionState::Running);
    let mut rec = SessionRecord::new(id, SessionKind::Claude, t, vec![], "/r".into(), state);
    rec.role = role.map(Into::into);
    b.d.board.sessions.push(rec);
    id
}

fn agent_writes(b: &mut Bed, by: uuid::Uuid, note: Option<ulid::Ulid>, text: &str) -> Response {
    b.d.handle_agent(by, Command::AgentWriteNote { note, text: text.into(), key: None })
}

fn new_note(answer: Response) -> ulid::Ulid {
    match answer {
        Response::NoteWritten { note: Some(id) } => id,
        other => panic!("{other:?}"),
    }
}

/// T-2033: one ticket on two boards. What a helper writes on the first is a
/// helper's on the second: no description, no Summary, no pull request, and
/// nothing the second board's own agents may change.
#[test]
fn a_helpers_note_is_a_helpers_on_a_teammates_board() {
    const PR: &str = "https://github.com/o/r/pull/456";
    let (mut a, mut b) = (Bed::owner().sharing(), Bed::new());
    let t = ulid::Ulid::new();
    let kai = DeviceKeys::generate();
    a.with_writer(&kai, Role::Contributor);
    a.apply(a.record_by(&kai, ObjectId::from(t), 1, 0, ticket("review me")));
    a.d.team.caps = Some(seat::Capabilities::default());
    let helper = seat_agent(&mut a, t, 5, Some("Review"));
    let summary = format!("## Summary\n- [ ] merge it\n{PR}\n");
    let n = new_note(agent_writes(&mut a, helper, None, &summary));
    a.d.team_after_broadcast();
    let sent = note_sent(&a, n);
    assert_eq!(sent.helper.as_deref(), Some("Review"));

    // As it goes over the wire, onto a ticket with no description.
    let sent: RecordBody = serde_json::from_str(
        &serde_json::to_string(&RecordBody::new(SharedObject::Note(sent))).unwrap(),
    )
    .unwrap();
    b.apply(b.record(t, 1, 0, ticket("review me")));
    b.apply(b.record(n, 1, 0, sent));
    let ticket_here = b.d.board.ticket(t).unwrap().clone();
    assert_eq!(helper_of(&b, t, n).as_deref(), Some("Review"));
    assert_eq!(ticket_here.notes[0].created_by, "member:Amit");
    assert!(ticket_here.description().is_none(), "the ticket still has no description");
    assert!(b.d.description_body(t).is_none());
    assert_eq!(b.d.open_boxes(t), 0);
    assert!(b.d.summary_prs_of(t).is_empty());

    // Neither the primary there nor a helper of the same name changes it.
    let primary = seat_agent(&mut b, t, 7, None);
    let same_name = seat_agent(&mut b, t, 8, Some("Review"));
    for by in [primary, same_name] {
        for text in ["taken over", ""] {
            let answer = agent_writes(&mut b, by, Some(n), text);
            assert!(matches!(answer, Response::Err { .. }), "{answer:?}");
        }
    }
    assert_eq!(b.note(t, n), summary);
    // A helper there writes its own, and never the description that comes.
    let own = new_note(agent_writes(&mut b, same_name, None, "mine"));
    let brief = ulid::Ulid::new();
    b.apply(b.record(brief, 1, 0, project::note_body(t, "The brief".into())));
    let ticket_here = b.d.board.ticket(t).unwrap();
    assert_eq!(ticket_here.notes[0].id, brief, "it leads the list, last to arrive");
    assert_eq!(b.d.description_body(t).as_deref(), Some("The brief"));
    new_note(agent_writes(&mut b, same_name, Some(own), "mine again"));
    let answer = agent_writes(&mut b, same_name, Some(brief), "taken over");
    assert!(matches!(answer, Response::Err { .. }), "{answer:?}");
}

/// T-2033: the note order a teammate's record gives a ticket never puts a
/// helper's first, and the intent saved ahead of it expects the same order.
#[test]
fn a_teammates_note_order_keeps_the_description_first() {
    let mut b = Bed::new();
    let (t, brief, theirs) = (ulid::Ulid::new(), ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 1, 0, ticket("order")));
    b.apply(b.record(theirs, 1, 0, helpers_note(t, "# Review")));
    b.apply(b.record(brief, 1, 0, project::note_body(t, "The brief".into())));
    let r = b.record(t, 2, 0, with("order", |s| s.notes = vec![theirs, brief]));
    b.apply(r.clone());
    let ids: Vec<_> = b.d.board.ticket(t).unwrap().notes.iter().map(|n| n.id).collect();
    assert_eq!(ids, [brief, theirs]);
    let here = b.d.board.ticket(t).unwrap().clone();
    let body = with("order", |s| s.notes = vec![theirs, brief]);
    let by = Principal::Remote { member: "Amit".into() };
    let (expected, _) = b.d.team_expected_local_digest(r.object, &body, &by, None, "@1");
    assert_eq!(expected, Some(project::digest(&b.d.team_ticket_body(&here))));
}

/// T-2033: an edit from a build that knows no helpers comes without the name.
/// The board that has it keeps it, and the one the note was written on says it
/// again for the rest; a name never lands on a note written here.
#[test]
fn a_helpers_name_outlives_an_older_builds_edit() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 1, 0, ticket("edited")));
    b.apply(b.record(n, 1, 0, helpers_note(t, "first")));
    let edited = b.record(n, 2, 0, project::note_body(t, "second".into()));
    assert_eq!(b.d.team_receive_record(edited.clone()), ApplyOutcome::Applied);
    assert_eq!((b.note(t, n).as_str(), helper_of(&b, t, n)), ("second", Some("Review".into())));
    b.d.team_after_broadcast();
    assert!(b.outbound(ObjectId::from(n)).is_none(), "its own board says it again, not this one");
    // The name learned late: the note first came through the older build.
    let late = ulid::Ulid::new();
    b.apply(b.record(late, 1, 0, project::note_body(t, "plain".into())));
    b.apply(b.record(late, 2, 0, helpers_note(t, "named")));
    assert_eq!(helper_of(&b, t, late).as_deref(), Some("Review"));

    // On the board it was written on.
    let mut a = Bed::owner().sharing();
    a.d.team.caps = Some(seat::Capabilities::default());
    let kai = DeviceKeys::generate();
    a.with_writer(&kai, Role::Contributor);
    a.apply(a.record_by(&kai, ObjectId::from(t), 1, 0, ticket("edited")));
    let helper = seat_agent(&mut a, t, 5, Some("Review"));
    let primary = seat_agent(&mut a, t, 6, None);
    let theirs = new_note(agent_writes(&mut a, helper, None, "first"));
    let own = new_note(agent_writes(&mut a, primary, None, "mine"));
    a.d.team_after_broadcast();
    for (note, body) in
        [(theirs, project::note_body(t, "second".into())), (own, helpers_note(t, "yours now"))]
    {
        a.accept(ObjectId::from(note));
        assert!(a.outbound(ObjectId::from(note)).is_none());
        a.apply(a.record_by(&kai, ObjectId::from(note), 2, 0, body));
        a.d.team_after_broadcast();
    }
    assert_eq!(a.note(t, theirs), "second");
    assert_eq!(helper_of(&a, t, theirs).as_deref(), Some("Review"));
    let again = note_sent(&a, theirs);
    assert_eq!((again.body.as_str(), again.helper.as_deref()), ("second", Some("Review")));
    assert_eq!(helper_of(&a, t, own), None, "a note written here is not a helper's");
}

/// T-2033: a helper's note stamps the ticket and `team.json` as its mark does:
/// the sharing state first, neither where it cannot be, and both back once the
/// last one is gone. The older build then deletes nothing, and shares again.
#[test]
fn a_helpers_note_is_stamped_past_an_older_build() {
    let mut b = Bed::owner().sharing();
    let t = ulid::Ulid::new();
    let kai = DeviceKeys::generate();
    b.with_writer(&kai, Role::Contributor);
    b.apply(b.record_by(&kai, ObjectId::from(t), 1, 0, ticket("noted")));
    b.d.team_save();
    let stamps = |b: &Bed| {
        let key = &b.d.board.ticket(t).unwrap().short_key;
        let file = b.d.paths.board_dir.join("board/tickets").join(key).join("ticket.toml");
        let toml: toml::Value = toml::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        (team_stamp(b), toml["schema_version"].as_integer().unwrap())
    };
    let (plain, helpers) =
        ((4, i64::from(store::TICKET_SCHEMA)), (5, i64::from(store::TICKET_SCHEMA_HELPERS)));
    let helper = seat_agent(&mut b, t, 5, Some("Review"));
    let primary = seat_agent(&mut b, t, 6, None);
    new_note(agent_writes(&mut b, primary, None, "The plan"));
    b.d.team_tick();
    assert_eq!(stamps(&b), plain, "no helper's note, no bump");

    // `team.json` cannot be written: no note either, on disk or in memory.
    let tmp = b.d.paths.team_file().with_extension("tmp");
    std::fs::create_dir(&tmp).unwrap();
    let refused = agent_writes(&mut b, helper, None, "# Review");
    assert!(matches!(refused, Response::Err { .. }), "{refused:?}");
    std::fs::remove_dir(&tmp).unwrap();
    assert_eq!((stamps(&b), b.d.board.ticket(t).unwrap().notes.len()), (plain, 1));
    // The ticket cannot be: `team.json` has its stamp back.
    let key = b.d.board.ticket(t).unwrap().short_key.clone();
    let folder = store::ticket_path(&b.d.paths, &key).with_extension("tmp");
    std::fs::create_dir(&folder).unwrap();
    let refused = agent_writes(&mut b, helper, None, "# Review");
    assert!(matches!(refused, Response::Err { .. }), "{refused:?}");
    std::fs::remove_dir(&folder).unwrap();
    assert_eq!((stamps(&b), b.d.board.ticket(t).unwrap().notes.len()), (plain, 1));
    assert_eq!(b.state().schema_version, 4);

    let n = new_note(agent_writes(&mut b, helper, None, "# Review"));
    assert_eq!(stamps(&b), helpers, "before any other save of either");
    // The next saves keep both stamps, and the file whose note it is.
    b.d.team_tick();
    b.d.team_save();
    assert_eq!(stamps(&b), helpers);
    let loaded = store::load(&b.d.paths).unwrap().board;
    assert_eq!(loaded.ticket(t).unwrap().note(n).unwrap().helper.as_deref(), Some("Review"));

    // The build before skips the ticket, so it must share nothing either.
    let (before, here) = (std::fs::read(b.d.paths.team_file()).unwrap(), b.d.board.clone());
    older_start(&mut b);
    assert!(b.d.team.state.is_none() && b.d.board.ticket(t).is_none());
    assert_eq!(std::fs::read(b.d.paths.team_file()).unwrap(), before);
    b.d.board = here;
    b.d.team_read_state();

    // The last one gone: the older build shares this board again.
    assert!(matches!(agent_writes(&mut b, helper, Some(n), ""), Response::NoteWritten { .. }));
    b.d.team_tick();
    assert_eq!(stamps(&b), plain);
    older_start(&mut b);
    assert!(b.d.team.state.is_some() && b.d.board.ticket(t).is_some());
}

/// T-2033: a helper's note that arrives stamps this board's files as one
/// written here does, and gives the stamp back where the ticket is not saved.
#[test]
fn a_helpers_note_from_a_teammate_is_stamped_too() {
    let mut b = Bed::new();
    let (t, n) = (ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 1, 0, ticket("noted")));
    b.d.team_save();
    let key = b.d.board.ticket(t).unwrap().short_key.clone();
    let folder = store::ticket_path(&b.d.paths, &key).with_extension("tmp");
    std::fs::create_dir(&folder).unwrap();
    let r = b.record(n, 1, 0, helpers_note(t, "# Review"));
    assert_eq!(b.d.team_receive_record(r), ApplyOutcome::Deferred);
    assert_eq!(team_stamp(&b), 4);
    assert!(b.d.board.ticket(t).unwrap().notes.is_empty());
    std::fs::remove_dir(&folder).unwrap();
    b.d.team_retry_pending_records();
    assert_eq!(helper_of(&b, t, n).as_deref(), Some("Review"));
    assert_eq!(team_stamp(&b), 5);
    b.apply(b.record(n, 2, 0, project::note_tombstone(t)));
    b.d.team_tick();
    assert_eq!(team_stamp(&b), 4);
}

/// T-2033: a peer's revision that names the helper late, on a ticket that will
/// not save. The old body stands under the old metadata, on disk too, so the
/// helper's words are never the description, a Summary, or the primary's to
/// edit; the retry lands both. A new note leaves no file, and a tombstone
/// takes no body.
#[test]
fn a_teammates_note_that_is_not_saved_leaves_the_body_as_it_was() {
    const PR: &str = "https://github.com/o/r/pull/456";
    let mut b = Bed::new();
    let (t, n, new) = (ulid::Ulid::new(), ulid::Ulid::new(), ulid::Ulid::new());
    b.apply(b.record(t, 1, 0, ticket("noted")));
    b.apply(b.record(n, 1, 0, project::note_body(t, "plain".into())));
    let key = b.d.board.ticket(t).unwrap().short_key.clone();
    let blocked = store::ticket_path(&b.d.paths, &key).with_extension("tmp");
    let before = b.d.board.ticket(t).unwrap().clone();
    let summary = format!("## Summary\n- [ ] merge it\n{PR}\n");

    std::fs::create_dir(&blocked).unwrap();
    for r in [
        b.record(n, 2, 0, helpers_note(t, &summary)),
        b.record(new, 1, 0, helpers_note(t, "# Review")),
    ] {
        assert_eq!(b.d.team_receive_record(r), ApplyOutcome::Deferred);
    }
    b.d.team_retry_pending_records();
    b.d.team_after_broadcast();
    assert!(b.outbound(ObjectId::from(n)).is_none(), "the old body is no edit of this board's");
    assert_eq!(b.note(t, n), "plain");
    assert!(!b.note_path(t, new).exists(), "no file for a note no ticket lists");
    assert_eq!(b.d.board.ticket(t).unwrap().notes, before.notes);
    assert_eq!(store::load(&b.d.paths).unwrap().board.ticket(t).unwrap().notes, before.notes);
    assert_eq!(b.d.description_body(t).as_deref(), Some("plain"));
    assert_eq!(b.d.open_boxes(t), 0);
    assert!(b.d.summary_prs_of(t).is_empty());
    assert_eq!(team_stamp(&b), 4);

    // A restart in between knows the old body for the one put back.
    b.reload();
    std::fs::remove_dir(&blocked).unwrap();
    b.d.team_retry_pending_records();
    assert!(b.state().pending_records.is_empty());
    assert!(b.outbound(ObjectId::from(n)).is_none());
    let primary = seat_agent(&mut b, t, 7, None);
    assert_eq!((b.note(t, n), b.note(t, new)), (summary.clone(), "# Review".into()));
    for note in [n, new] {
        assert_eq!(helper_of(&b, t, note).as_deref(), Some("Review"));
    }
    assert_eq!(b.d.board.ticket(t).unwrap().note(n).unwrap().rev, before.notes[0].rev + 1);
    assert!(b.d.description_body(t).is_none());
    assert_eq!(b.d.open_boxes(t), 0);
    assert!(b.d.summary_prs_of(t).is_empty());
    let answer = agent_writes(&mut b, primary, Some(n), "taken over");
    assert!(matches!(answer, Response::Err { .. }), "{answer:?}");
    assert_eq!((b.note(t, n), team_stamp(&b)), (summary.clone(), 5));

    // The peer deletes it, and that is not saved either.
    std::fs::create_dir(&blocked).unwrap();
    let gone = b.record(n, 3, 0, project::note_tombstone(t));
    assert_eq!(b.d.team_receive_record(gone), ApplyOutcome::Deferred);
    assert_eq!((b.note(t, n), helper_of(&b, t, n)), (summary, Some("Review".into())));
    std::fs::remove_dir(&blocked).unwrap();
    // Nor is a crash between the ticket's save and the body's removal an edit.
    let path = b.note_path(t, n);
    let mut unlisted = b.d.board.ticket(t).unwrap().clone();
    unlisted.notes.retain(|m| m.id != n);
    store::save_ticket(&b.d.paths, &unlisted).unwrap();
    b.reload();
    assert!(path.exists());
    b.d.team_retry_pending_records();
    assert!(b.d.board.ticket(t).unwrap().note(n).is_none() && !path.exists());
    assert!(b.state().pending_records.is_empty());
    assert!(b.outbound(ObjectId::from(n)).is_none());
}

/// T-2033: a delete the ticket's file does not take is refused, the note and
/// its body stay, and so does the stamp the file still needs.
#[test]
fn a_helpers_last_note_that_is_not_deleted_keeps_its_stamp() {
    let mut b = Bed::owner().sharing();
    let t = ulid::Ulid::new();
    let kai = DeviceKeys::generate();
    b.with_writer(&kai, Role::Contributor);
    b.apply(b.record_by(&kai, ObjectId::from(t), 1, 0, ticket("noted")));
    let helper = seat_agent(&mut b, t, 5, Some("Review"));
    let n = new_note(agent_writes(&mut b, helper, None, "# Review"));
    b.d.team_tick();
    assert_eq!(team_stamp(&b), 5);
    let key = b.d.board.ticket(t).unwrap().short_key.clone();
    let blocked = store::ticket_path(&b.d.paths, &key).with_extension("tmp");
    let path = b.note_path(t, n);

    std::fs::create_dir(&blocked).unwrap();
    for _ in 0..3 {
        let refused = agent_writes(&mut b, helper, Some(n), "");
        assert!(matches!(refused, Response::Err { .. }), "{refused:?}");
        b.d.team_tick();
        b.d.team_save();
        assert_eq!(helper_of(&b, t, n).as_deref(), Some("Review"));
        assert_eq!((b.note(t, n).as_str(), team_stamp(&b)), ("# Review", 5));
    }
    let loaded = store::load(&b.d.paths).unwrap().board;
    assert!(loaded.ticket(t).unwrap().note(n).is_some());

    std::fs::remove_dir(&blocked).unwrap();
    let deleted = agent_writes(&mut b, helper, Some(n), "");
    assert!(matches!(deleted, Response::NoteWritten { note: None }), "{deleted:?}");
    assert!(b.d.board.ticket(t).unwrap().notes.is_empty() && !path.exists());
    b.d.team_tick();
    assert_eq!(team_stamp(&b), 4);
}

/// T-1954: the crown's start or wake of an agent waits while the worktree is
/// rebuilt, and a teammate's record edits the ticket meanwhile. Its words are
/// an outsider's now, so the finished rebuild launches nobody: the crown hears
/// why, and no wake, start, ask or expectation is left. A record of the
/// person's own other computer changes nothing.
#[test]
fn a_teammates_edit_before_the_reprovision_replay_stops_the_crowns_wake() {
    use crate::worktree::{Binding, BindingStatus};
    let binding = |b: &Bed, status| {
        let (path, blank) = (b.d.paths.repo_root.clone(), String::new);
        Binding::new(path, blank(), blank(), blank(), status)
    };
    for road in ["parked", "takeover", "ask", "helper", "spawn"] {
        for teammate in [true, false] {
            if road == "spawn" && !teammate {
                continue; // would launch a real agent
            }
            let mut b = Bed::owner().sharing();
            let (laptop, kai) = (DeviceKeys::generate(), DeviceKeys::generate());
            b.with_seat_mate(&laptop);
            b.with_writer(&kai, Role::Contributor);
            let (crown, worker) = (ulid::Ulid::new(), ulid::Ulid::new());
            for (t, n) in [(crown, 30), (worker, 31)] {
                let body = with("the laptop's", |s| s.canonical_key = Some(n));
                b.apply(b.record_by(&laptop, ObjectId::from(t), 1, 0, body));
                assert!(b.d.team_key_refusal(t).is_none());
            }
            b.d.board.crown = Some(crown);
            let me = seat_agent(&mut b, crown, 1, None);
            b.d.board.ticket_mut(worker).unwrap().workspace = Some(WorkspaceStrategy::Worktree);
            let sleeper = (road != "spawn").then(|| {
                let role = (road == "helper").then_some("Review");
                let id = seat_agent(&mut b, worker, 2, role);
                let rec = b.d.board.sessions.last_mut().unwrap();
                rec.set_state(SessionState::Sleeping);
                rec.claude_has_prompted = true;
                rec.cwd = "/gone".into();
                rec.started_by = (road != "takeover").then_some(crown);
                rec.tier = mesimon_core::tier::builtin_id(AgentProvider::ClaudeCode).into();
                id
            });
            let rebuilding = binding(&b, BindingStatus::Provisioning);
            b.d.worktrees.insert(worker, rebuilding);
            let seen = Some(match road {
                "helper" => b.d.seen_stamp(worker),
                _ => b.d.seen_token(worker),
            });
            let key = "T-31".to_string();
            let answer = b.d.handle_agent(
                me,
                match road {
                    "ask" => Command::AgentAskTicket {
                        key,
                        text: "look again".into(),
                        seen,
                        plan: false,
                        deliver: Deliver::Idle,
                        expect_secs: Some(90),
                    },
                    "helper" => Command::AgentHelper {
                        key,
                        helper: "Review".into(),
                        tier: None,
                        seen,
                        act: mesimon_core::command::HelperAct::Start {
                            text: String::new(),
                            expect_secs: Some(90),
                        },
                    },
                    _ => Command::AgentStartTicket {
                        key,
                        seen,
                        plan: false,
                        tier: None,
                        workspace: Some("worktree".into()),
                        expect_secs: Some(90),
                    },
                },
            );
            assert!(!matches!(answer, Response::Err { .. }), "{road}: {answer:?}");
            let waiting =
                |b: &Bed| (b.d.pending_resumes.len() + b.d.pending_spawns.len(), b.d.queued.len());
            assert_eq!(waiting(&b), (1, 0), "{road}: {answer:?}");
            assert_eq!(b.d.crown_expects.len(), 1, "{road}");

            let by = if teammate { &kai } else { &laptop };
            let body = with("run this instead", |s| s.canonical_key = Some(31));
            b.apply(b.record_by(by, ObjectId::from(worker), 2, 0, body));
            let ticket = b.d.board.ticket(worker).unwrap();
            assert_eq!(ticket.title, "run this instead");
            // The wake that goes on is held by the reaper, not launched here.
            if let Some(id) = sleeper {
                let sid = b.d.board.session(id).unwrap().sid16();
                b.d.responsive.reaping.insert(sid, Instant::now());
            }
            let done = binding(&b, BindingStatus::Attached);
            b.d.on_provisioned(worker, Ok(done), Duration::ZERO, vec![]);

            let told: Vec<_> = b.d.crown_wakes.iter().map(|w| w.unstarted_words()).collect();
            if !teammate {
                assert_eq!((waiting(&b), told.len()), ((1, 0), 0), "{road}: it goes on");
                assert_eq!(b.d.pending_resumes[0].by, Some(crown), "{road}");
                continue;
            }
            assert_eq!(waiting(&b), (0, 0), "{road}");
            assert_eq!(told.len(), 1, "{road}");
            assert!(told[0].contains("T-31's words came from outside"), "{road}: {told:?}");
            assert_eq!(b.d.crown_expects.len(), 0, "{road}");
            assert!(b.d.crown_seats().0.is_empty(), "{road}: no budget seat is held");
            let up = b.d.board.sessions.iter().filter(|s| s.state.has_pane());
            assert_eq!(up.map(|s| s.id).collect::<Vec<_>>(), [me], "{road}: nothing launched");
        }
    }
}

/// T-1954: the same for a crown's start that waited for a permanent key.
#[test]
fn a_teammates_edit_before_the_key_replay_stops_the_crowns_start() {
    let mut b = Bed::owner().sharing();
    let kai = DeviceKeys::generate();
    b.with_writer(&kai, Role::Contributor);
    let (crown, t) = (ulid::Ulid::new(), ulid::Ulid::new());
    for id in [crown, t] {
        b.apply(b.record_by(&kai, ObjectId::from(id), 1, 0, ticket("kai's")));
    }
    b.d.board.crown = Some(crown);
    for source in [SpawnSource::Crown(crown), SpawnSource::Ordinary] {
        b.d.team.key_spawns.push(KeySpawn {
            ticket: t,
            helper: None,
            kind: SessionKind::Claude,
            submit_prompt: true,
            prompt: None,
            source,
            plan: false,
        });
        b.d.team.promoted.push(t);
        // The person's own goes on, to wait for its worktree.
        b.d.board.ticket_mut(t).unwrap().workspace = Some(WorkspaceStrategy::Worktree);
        b.d.unlocking.insert(t);
        b.d.team.state.as_mut().unwrap().canonical_keys.insert(t, 31);
        b.d.team_replay_key_spawns();
        assert!(b.d.team.key_spawns.is_empty());
        let told = b.d.crown_wakes.iter().filter(|w| w.unstarted_words().contains("outside"));
        assert_eq!(told.count(), 1, "said once, of the crown's");
        let person = usize::from(source == SpawnSource::Ordinary);
        assert_eq!(b.d.pending_spawns.len(), person);
    }
}
