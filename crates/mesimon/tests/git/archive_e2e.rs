//! Archive (T-46): the gate refuses awake sessions, the header suggestion
//! prices an all-asleep DONE ticket past the (shrunk) hour, archive survives
//! the disk round-trip, the refusal guards hold, restore lands in the same
//! column, and a column's summary-box gate (T-735) holds an unticked ticket
//! only while it is on. Real tmux, in-process daemon, stub agent.

// Integration-test crate: `allow-unwrap-in-tests` only reaches items marked
// #[test], not the helpers beside them, so the D26 exemption is stated here.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use common::*;

use std::time::{Duration, Instant};

use mesimon_core::board::{ColumnOffers, SessionKind, SessionState, StopReason};
use mesimon_core::command::{Command, Response};

#[test]
fn archived_key_answers_and_snapshot_share_a_generation() {
    let Some(h) = Harness::boot("archive-key", None) else { return };
    let mut c = h.client("archive-key");
    let Response::Created { id } = c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: "referenced child".into(),
        workspace: None,
        tier: None,
    }) else {
        panic!("create")
    };
    let key = c.board().ticket(id).unwrap().short_key.clone();
    assert!(matches!(
        c.request(Command::WriteNote {
            ticket: id,
            note: None,
            text: "private note body".into(),
            rev: None,
        }),
        Response::NoteWritten { .. }
    ));
    let lookup = |c: &mut TestClient| {
        let reply = c.request(Command::ResolveTicketKeys { keys: vec![key.clone()] });
        let json = serde_json::to_string(&reply).unwrap();
        assert!(!json.contains("private note body") && !json.contains("\"notes\""));
        let Response::TicketKeys { found, archive_generation: Some(generation) } = reply else {
            panic!("key read")
        };
        (found, generation)
    };
    let snapshot = |c: &mut TestClient| {
        let Response::Board { board, archived: 1, archive_generation: Some(generation), .. } =
            c.request(Command::Snapshot)
        else {
            panic!("one archived ticket")
        };
        assert!(board.ticket(id).is_none());
        generation
    };
    let (live, before) = lookup(&mut c);
    assert!(live.is_empty());
    assert!(matches!(c.request(Command::ArchiveTicket { id }), Response::Ok));
    let archived = snapshot(&mut c);
    assert_ne!(archived, before);
    let (hits, generation) = lookup(&mut c);
    assert_eq!(generation, archived);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].title, "referenced child");
    assert_eq!(hits[0].column.as_deref(), Some("TODO"));
    assert_eq!(hits[0].snoozed, Some(false));

    // A miss can arrive late, after an intervening restore and re-archive.
    assert!(matches!(c.request(Command::UnarchiveTicket { id }), Response::Ok));
    let (missing, transient) = lookup(&mut c);
    assert!(missing.is_empty());
    assert!(matches!(c.request(Command::ArchiveTicket { id }), Response::Ok));
    assert_ne!(transient, snapshot(&mut c));
    assert!(matches!(c.request(Command::UnarchiveTicket { id }), Response::Ok));
    let until = mesimon_core::clock::now_ms() / 1000 + 600;
    assert!(matches!(
        c.request(Command::SnoozeTicket { id, until, needs_you: false }),
        Response::Ok
    ));
    let (hits, snooze) = lookup(&mut c);
    assert_eq!(snooze, snapshot(&mut c));
    assert_ne!(snooze, archived);
    assert_eq!(hits[0].snoozed, Some(true));
}

#[test]
fn archive_gates_suggests_and_restores() {
    if !common::require_tmux() {
        return;
    }
    let fixture = common::TestFixture::new("archive");
    let dir = fixture.dir.clone();
    std::fs::create_dir_all(&dir).unwrap();
    let repo = dir.join("repo");
    std::fs::create_dir_all(&repo).unwrap();

    let paths = fixture.paths(&repo);
    let sock = paths.orch_sock();
    let hook_sock = paths.hook_sock();

    let stub = dir.join("claude-stub.sh");
    std::fs::write(&stub, "#!/bin/sh\ntrap 'exit 0' TERM\nwhile true; do sleep 1; done\n").unwrap();
    std::fs::set_permissions(&stub, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    fixture.set_env("MESIMON_HOOK_BIN", env!("CARGO_BIN_EXE_mesimon"));
    fixture.set_env("MESIMON_CLAUDE_BIN", &stub);
    fixture.set_env("MESIMON_SLEEP_MIN_AGE_MS", "0");
    fixture.set_env("MESIMON_ARCHIVE_SUGGEST_MS", "1");

    let daemon_repo = repo.clone();
    let daemon = fixture.daemon(&daemon_repo);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !sock.exists() {
        assert!(Instant::now() < deadline, "daemon socket never appeared");
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut c = TestClient::connect(&sock);
    assert!(matches!(
        c.request(Command::Hello {
            version: mesimon_core::command::PROTOCOL_VERSION,
            client: "archive".into()
        }),
        Response::Hello { .. }
    ));

    let _ = c.request(Command::CreateTicket {
        column: "DONE".into(),
        title: "cold".into(),
        workspace: None,
        tier: None,
    });
    // A session-less DONE ticket: suggested once created_at ages past the
    // threshold, archivable any time.
    let _ = c.request(Command::CreateTicket {
        column: "DONE".into(),
        title: "empty".into(),
        workspace: None,
        tier: None,
    });
    let (board, _) = snapshot_of(c.request(Command::Snapshot));
    let cold = board.tickets.iter().find(|t| t.title == "cold").unwrap().id;
    let key = board.ticket(cold).unwrap().short_key.clone();
    let ticket_toml = repo.join(".mesimon/board/tickets").join(&key).join("ticket.toml");

    // One claude session, driven idle by real hooks.
    let sid = match c.request(Command::SpawnSession {
        ticket: cold,
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    }) {
        Response::Spawned { id, .. } => id,
        other => panic!("spawn failed: {other:?}"),
    };
    let transcript = dir.join("cold.jsonl");
    std::fs::write(
        &transcript,
        "{\"uuid\":\"u0\",\"type\":\"user\",\"message\":{}}\n\
         {\"uuid\":\"u1\",\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"hi\"}]}}\n",
    )
    .unwrap();
    hook_send(
        &hook_sock,
        &sid.to_string(),
        "SessionStart",
        &format!(r#"{{"session_id":"x","transcript_path":"{}"}}"#, transcript.display()),
    );
    // No prompt: a turn begun on a DONE ticket takes it to IN PROGRESS
    // (T-1239), and the archive gate is read where the ticket sits.
    hook_send(
        &hook_sock,
        &sid.to_string(),
        "Stop",
        r#"{"stop_hook_active":false,"background_tasks":[]}"#,
    );
    // SessionStart already reports idle. Price sleep only after Stop settles.
    c.await_state(sid, "the Stop to settle", |state| {
        *state == SessionState::Idle { stop_reason: StopReason::EndTurn }
    });

    // 1. Awake (idle still holds a pane): archive refuses.
    err_containing(c.request(Command::ArchiveTicket { id: cold }), "awake");

    // Independent column offers govern both the prices and the bulk actions.
    let set_offer = |c: &mut TestClient, offers| {
        let (board, _) = snapshot_of(c.request(Command::Snapshot));
        let mut settings = board.column("DONE").unwrap().settings.clone();
        settings.offers = Some(offers);
        assert!(matches!(
            c.request(Command::SetColumnSettings { name: "DONE".into(), settings }),
            Response::Ok
        ));
    };
    let wait_offer = |c: &mut TestClient, sleep, archive| {
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let (_, resources) = snapshot_of(c.request(Command::Snapshot));
            if (resources.reclaim_sessions, resources.archive_tickets) == (sleep, archive) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "offers did not become sleep={sleep}, archive={archive}: {resources:?}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    set_offer(&mut c, ColumnOffers::Archive);
    wait_offer(&mut c, 0, 1);
    assert!(matches!(c.request(Command::ReclaimAll), Response::Reclaimed { slept: 0, .. }));
    set_offer(&mut c, ColumnOffers::Sleep);
    wait_offer(&mut c, 1, 0);
    assert!(matches!(c.request(Command::ArchiveAll), Response::Archived { archived: 0, .. }));
    set_offer(&mut c, ColumnOffers::Both);

    // 2. Sleep it; the suggestion prices both tickets within the 1 s bucket
    // ("cold" all-asleep + the session-less "empty" past its created_at age).
    assert!(matches!(c.request(Command::SleepSession { id: sid }), Response::Ok));
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let (_, resources) = snapshot_of(c.request(Command::Snapshot));
        if resources.archive_tickets == 2 {
            break;
        }
        assert!(Instant::now() < deadline, "archive suggestion never priced");
        std::thread::sleep(Duration::from_millis(200));
    }

    // 2b. A summary box left unticked (T-713, T-735) holds a ticket only
    // where its column asks (`requires_ticked`, off by default, DONE too):
    // there the offer drops it, the archive refuses it, and so does the
    // column's door; ticked, it is offered again.
    let wait_archive = |c: &mut TestClient, archive| {
        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let (_, resources) = snapshot_of(c.request(Command::Snapshot));
            if resources.archive_tickets == archive {
                break;
            }
            assert!(Instant::now() < deadline, "offer did not become archive={archive}");
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let set_ticked = |c: &mut TestClient, on| {
        let (board, _) = snapshot_of(c.request(Command::Snapshot));
        let mut settings = board.column("DONE").unwrap().settings.clone();
        settings.requires_ticked = on;
        assert!(matches!(
            c.request(Command::SetColumnSettings { name: "DONE".into(), settings }),
            Response::Ok
        ));
    };
    let summary = |c: &mut TestClient, id, note, text: &str| match c.request(Command::WriteNote {
        ticket: id,
        note,
        text: text.into(),
        rev: None,
    }) {
        Response::NoteWritten { note } => note,
        other => panic!("note write failed: {other:?}"),
    };
    let empty = board.tickets.iter().find(|t| t.title == "empty").unwrap().id;
    let move_to = |c: &mut TestClient, column: &str| {
        c.request(Command::MoveTicket { id: empty, column: column.into(), before: None })
    };
    assert!(!board.column("DONE").unwrap().settings.requires_ticked, "off by default");
    let note = summary(&mut c, empty, None, "## Summary\n- [x] done\n- [ ] left\n");
    set_ticked(&mut c, true);
    wait_archive(&mut c, 1);
    err_containing(
        c.request(Command::ArchiveTicket { id: empty }),
        "1 summary box is unticked — tick it or take it out to archive from DONE",
    );
    assert!(matches!(move_to(&mut c, "TODO"), Response::Ok), "leaving is never held");
    err_containing(
        move_to(&mut c, "DONE"),
        "1 summary box is unticked — tick it or take it out before DONE",
    );
    summary(&mut c, empty, note, "## Summary\n- [x] done\n- [x] left\n");
    assert!(matches!(move_to(&mut c, "DONE"), Response::Ok));
    wait_archive(&mut c, 2);
    // Turned off, an unticked box holds nothing: step 6's X takes it.
    set_ticked(&mut c, false);
    summary(&mut c, empty, note, "## Summary\n- [x] done\n- [ ] left again\n");

    // 3. Archive: field on disk, off the board's columns, offer re-priced.
    assert!(matches!(c.request(Command::ArchiveTicket { id: cold }), Response::Ok));
    let (board, resources) = snapshot_of(c.request(Command::Snapshot));
    // Off the snapshot (T-842), listed by its own ask.
    assert!(board.ticket(cold).is_none(), "the snapshot leaves it out");
    assert!(c.is_archived(cold));
    let done: Vec<_> = board.column_tickets("DONE").iter().map(|t| t.title.clone()).collect();
    assert_eq!(done, vec!["empty"], "only the session-less ticket stays on the board");
    assert_eq!(resources.archive_tickets, 1, "cold re-priced away; empty still offered");
    let toml = std::fs::read_to_string(&ticket_toml).expect("ticket.toml");
    assert!(toml.contains("[archived]"), "field must persist: {toml}");
    // Its parked record stays off the snapshot (T-804) and comes on its own ask.
    assert!(!board.sessions.iter().any(|s| s.id == sid), "the snapshot leaves it out");
    match c.request(Command::TicketSessions { ticket: cold }) {
        Response::Sessions { sessions, .. } => {
            assert!(
                matches!(sessions.as_slice(), [s] if s.id == sid && s.state == SessionState::Sleeping),
                "{sessions:?}"
            );
        }
        other => panic!("ticket_sessions: {other:?}"),
    }

    // 4. The refusal guards.
    err_containing(
        c.request(Command::SpawnSession {
            ticket: cold,
            kind: SessionKind::Bash,
            submit_prompt: false,
            plan: false,
        }),
        "archived",
    );
    err_containing(c.request(Command::WakeSession { id: sid }), "archived");
    err_containing(
        c.request(Command::MoveTicket { id: cold, column: "TODO".into(), before: None }),
        "archived",
    );
    err_containing(c.request(Command::ArchiveTicket { id: cold }), "already archived");

    // 5. Restore: same column, field gone from disk.
    assert!(matches!(c.request(Command::UnarchiveTicket { id: cold }), Response::Ok));
    let (board, _) = snapshot_of(c.request(Command::Snapshot));
    assert!(board.sessions.iter().any(|s| s.id == sid), "restored, its record rides again");
    let (board, _) = snapshot_of(c.request(Command::Snapshot));
    let t = board.ticket(cold).unwrap();
    assert!(!t.is_archived());
    assert_eq!(t.column, "DONE", "restore must land in the archived-from column");
    assert_eq!(board.column_tickets("DONE").len(), 2, "cold back beside empty");
    let toml = std::fs::read_to_string(&ticket_toml).expect("ticket.toml");
    assert!(!toml.contains("[archived]"), "field must clear: {toml}");

    // 6. X takes the whole offer: both tickets re-price, ArchiveAll takes
    // exactly that set, the offer reads zero after.
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        let (_, resources) = snapshot_of(c.request(Command::Snapshot));
        if resources.archive_tickets == 2 {
            break;
        }
        assert!(Instant::now() < deadline, "offer never re-priced after restore");
        std::thread::sleep(Duration::from_millis(200));
    }
    set_offer(&mut c, ColumnOffers::Archive);
    match c.request(Command::ArchiveAll) {
        Response::Archived { archived, skipped } => assert_eq!((archived, skipped), (2, 0)),
        other => panic!("archive_all failed: {other:?}"),
    }
    let (board, resources) = snapshot_of(c.request(Command::Snapshot));
    assert!(board.column_tickets("DONE").is_empty());
    assert!(board.archived_tickets().is_empty(), "none on the snapshot");
    assert_eq!(c.archived().len(), 2);
    // The count rides beside the board, for the menu row and the picker.
    match c.request(Command::Snapshot) {
        Response::Board { archived, .. } => assert_eq!(archived, 2, "counted on the snapshot"),
        other => panic!("snapshot: {other:?}"),
    }
    assert_eq!(resources.archive_tickets, 0);

    assert!(matches!(c.request(Command::Shutdown), Response::Ok));
    daemon.join().unwrap();
}
