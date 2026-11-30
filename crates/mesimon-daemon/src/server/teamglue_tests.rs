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
        let backend =
            TmuxBackend::new(dir.path().join("tmux.sock"), &paths.state_dir, None).unwrap();
        let feed = FeedWriter::open(&paths.activity_log()).unwrap();
        let journal = crate::journal::Journal::open(&paths.daemon_log());
        let mut d = Daemon::assemble(Seed {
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
            sessions_written: String::new(),
            terminals: Default::default(),
            tx,
            self_exe: dir.path().join("mesimon"),
            paths,
        });
        let (jobs, rx) = channel();
        d.team = TeamCtx::with_jobs(jobs);
        d.team.device = Some(DeviceFile::fresh(
            "Dana".into(),
            RelayEndpoint::parse("relay.example:9000").unwrap(),
        ));
        let author = DeviceKeys::generate();
        let mut state = TeamState::new(BoardId::random(), Role::Contributor, true, "Amit".into());
        state.pin_owner(author.public(), "Amit".into());
        let local = d.team.device.as_ref().unwrap().keys().unwrap();
        state.verified_members.insert(
            local.id().to_hex(),
            VerifiedMember {
                public: local.public(),
                display_name: "Dana".into(),
                role: Role::Contributor,
                active: true,
            },
        );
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
        // Exercise the receiver under the unchanged environment gate without
        // mutating the unit-test process's environment.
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
    b.d.team.state.as_mut().unwrap().verified_members.insert(
        b.author.id().to_hex(),
        VerifiedMember {
            public: b.author.public(),
            display_name: "Peer".into(),
            role: Role::Contributor,
            active: true,
        },
    );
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
    assert!(!b.d.team_can_retain(&b.record(ulid::Ulid::new(), 1, 0, ticket("another"))));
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
    assert_eq!(b.note(t, n), "remote");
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
    assert_eq!(b.d.team_apply_record(&newer), ApplyOutcome::Deferred);
    b.apply(newer.clone());
    assert!(b.state().pending_records.iter().any(|p| p.matches(&newer)), "retained");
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
    b.d.team.state.as_mut().unwrap().outbox.retain(|o| o.object != ObjectId(BOARD_OBJECT).to_hex());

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
    let mut b = Bed::new();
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
    b.apply(right);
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
    b.d.team_finish_catch_up();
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
    let contributor = VerifiedMember {
        public: me.public(),
        display_name: "Dana".into(),
        role: Role::Contributor,
        active: true,
    };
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

    // A sibling's later vault replaces the key with its own.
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
    assert_eq!(b.d.team_apply_record(&record), ApplyOutcome::Applied);
    assert_eq!(b.state().seat_key(0), Some(theirs));
    assert!(b.d.team.vault_owed, "a vault that leaves an owner out is owed again");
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
}

/// Item 1: a claimer promoted to an owner reads the board again from its
/// first record (the relay withheld the seat plane while it was pending),
/// and a page in flight at the promotion neither moves the cursor nor
/// finishes the catch-up.
#[test]
fn a_promoted_claimer_reads_again_from_the_first_record() {
    let mut b = Bed::claimer();
    let me = b.local();
    let granter = DeviceKeys::from_seed(*b.author.seed());
    b.d.team.state.as_mut().unwrap().cursor = 7;
    b.d.team.inflight.insert(Tag::Sync);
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
    let contributor = VerifiedMember {
        public: me.public(),
        display_name: "Dana".into(),
        role: Role::Contributor,
        active: true,
    };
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

/// Item 4: a certified co-owner the relay lists as left (it refused the
/// board's repository) or revoked is revoked here too, and the key rotates,
/// so its certificate never counts toward a full seat again.
#[test]
fn a_co_owner_the_relay_lists_as_left_is_revoked_and_the_key_rotates() {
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
    assert!(!state.is_seat_owner(&stranger.id()));
    assert!(state.is_seat_owner(&laptop.id()), "an active sibling stays");
    let revocation = state.revocations.iter().find(|r| r.revoked == stranger.id()).unwrap();
    revocation.verify(&me.public()).unwrap();
    assert_eq!(revocation.new_epoch, 1);
    assert!(!state.verified_members[&stranger.id().to_hex()].active);
    assert!(b.requests().iter().any(|(t, _)| *t == Tag::Rotate));
    // Once is enough: the next member list revokes nothing more.
    let count = b.state().revocations.len();
    b.d.team.inflight.clear();
    b.d.team_accept_members(rows);
    assert_eq!(b.state().revocations.len(), count);
}
