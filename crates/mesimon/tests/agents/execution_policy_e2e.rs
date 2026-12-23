//! Durable owner-only policy survives import, duplication, preferences and restart.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use common::*;
use mesimon_core::board::{ExecutionPolicy, SessionKind, WorkspaceStrategy};
use mesimon_core::command::{Command, Response};
use mesimon_core::content::{ImportOrigin, TicketContent};
use mesimon_core::Principal;
use mesimon_daemon::store;

#[test]
fn owner_only_import_is_inert_and_copies_keep_the_restriction() {
    if !require_tmux() {
        return;
    }
    let fixture = TestFixture::new("owner-only");
    let repo = fixture.dir.join("repo");
    std::fs::create_dir(&repo).unwrap();
    let paths = fixture.paths(&repo);
    std::fs::create_dir_all(paths.board_dir.join("board/tickets")).unwrap();
    let origin = ImportOrigin { source: ulid::Ulid::new(), item: ulid::Ulid::new() };
    let import = Command::ImportTicket {
        column: "TODO".into(),
        content: TicketContent {
            title: "Incoming question".into(),
            notes: vec!["Approved context".into()],
        },
        origin: origin.clone(),
    };

    let daemon = fixture.daemon(&repo);
    let mut c = TestClient::connect(&paths.orch_sock());
    for principal in [
        Principal::Agent { session: uuid::Uuid::nil() },
        Principal::Automation { rule: "remote".into() },
    ] {
        assert!(matches!(c.send(principal, import.clone()), Response::Err { .. }));
    }
    assert!(c.board().tickets.is_empty());
    let (id, key) = match c.request(import.clone()) {
        Response::Imported { id, key, created: true } => (id, key),
        other => panic!("{other:?}"),
    };
    match c.request(import.clone()) {
        Response::Imported { id: replay, key: replay_key, created: false } => {
            assert_eq!(replay, id);
            assert_eq!(replay_key, key);
        }
        other => panic!("{other:?}"),
    }
    assert!(c.board().sessions.is_empty());
    for on in [true, false] {
        assert!(matches!(c.request(Command::SetManualMerge { id, on }), Response::Ok));
    }
    let copy = match c.request(Command::DuplicateTicket { id }) {
        Response::Created { id } => id,
        response => panic!("{response:?}"),
    };
    let board = c.board();
    for id in [id, copy] {
        let ticket = board.ticket(id).unwrap();
        assert_eq!(ticket.execution_policy, ExecutionPolicy::OwnerOnly);
        assert_eq!(ticket.import_origin, Some(origin.clone()));
        assert_eq!(ticket.workspace, Some(WorkspaceStrategy::Worktree));
        assert!(!ticket.manual_merge);
        assert_eq!(
            store::read_note(&paths, &ticket.short_key, ticket.notes[0].id).unwrap(),
            "Approved context"
        );
    }
    assert!(board.sessions.is_empty());
    assert!(matches!(c.request(Command::Shutdown), Response::Ok));
    daemon.join().unwrap();
    drop(c);
    // Restart reads the actual persisted files, not a test-only snapshot.
    let daemon = fixture.daemon(&repo);
    let mut c = TestClient::connect(&paths.orch_sock());
    let board = c.board();
    assert!(board.sessions.is_empty());
    for id in [id, copy] {
        assert_eq!(board.ticket(id).unwrap().execution_policy, ExecutionPolicy::OwnerOnly);
        assert_eq!(board.ticket(id).unwrap().import_origin, Some(origin.clone()));
    }
    // Retries still identify the original after a copy, restart, local edits and
    // deletion. They cannot attach to a copy or recreate a deliberately removed card.
    let note = c.board().ticket(id).unwrap().notes[0].id;
    assert!(matches!(
        c.request(Command::WriteNote {
            ticket: id,
            note: Some(note),
            text: "Private working reply".into(),
            rev: None,
        }),
        Response::NoteWritten { .. }
    ));
    assert!(
        matches!(c.request(import.clone()), Response::Imported { id: original, created: false, .. } if original == id)
    );
    assert_eq!(store::read_note(&paths, &key, note).unwrap(), "Private working reply");
    let mut changed = import.clone();
    if let Command::ImportTicket { content, .. } = &mut changed {
        content.title = "Different request".into();
    }
    assert!(matches!(c.request(changed), Response::Err { .. }));
    assert!(matches!(
        c.request(Command::DeleteTicket { id, discard_worktree: false }),
        Response::Ok
    ));
    assert!(
        matches!(c.request(import.clone()), Response::Imported { id: original, created: false, .. } if original == id)
    );
    assert!(c.board().ticket(id).is_none());
    assert!(c.board().ticket(copy).is_some());
    assert!(c.board().sessions.is_empty());
    assert!(matches!(c.request(Command::Shutdown), Response::Ok));
    daemon.join().unwrap();
    drop(c);
    let daemon = fixture.daemon(&repo);
    let mut c = TestClient::connect(&paths.orch_sock());
    assert!(
        matches!(c.request(import), Response::Imported { id: original, created: false, .. } if original == id)
    );
    assert_eq!(c.board().tickets.len(), 1);
    assert!(c.board().ticket(id).is_none());
    let _ = c.request(Command::Shutdown);
    daemon.join().unwrap();
}

/// T-1954: a crowned agent's `start_agent` on an imported ticket is refused in
/// words that say why, with no session, worktree or budget taken, and an
/// ordinary ticket beside it starts. The person's own start then runs.
#[test]
fn a_crown_starts_no_agent_on_an_imported_ticket_and_the_person_does() {
    let Some(h) = Harness::boot_with_env(
        "crown_import",
        Some(RECORDING_STUB),
        &[("MESIMON_NO_TAG_SEED", "1"), ("MESIMON_PANE_QUIET_MS", "600000")],
    ) else {
        return;
    };
    init_repo(&h.repo, "a.txt", "hello\n");
    let mut c = h.client("crown_import");
    let crown = c.create_ticket("coordinate");
    let ours = c.create_ticket("filed here");
    let import = Command::ImportTicket {
        column: "TODO".into(),
        content: TicketContent { title: "Incoming question".into(), notes: vec!["Look.".into()] },
        origin: ImportOrigin { source: ulid::Ulid::new(), item: ulid::Ulid::new() },
    };
    let (theirs, key) = match c.request(import) {
        Response::Imported { id, key, created: true } => (id, key),
        other => panic!("{other:?}"),
    };
    let session = c.spawn_claude(crown);
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    let start = |c: &mut TestClient, key: &str| {
        let seen = c.agent_read(session, key).unwrap().seen;
        c.send(
            Principal::Agent { session },
            Command::AgentStartTicket {
                key: key.into(),
                seen,
                plan: false,
                tier: None,
                workspace: Some("worktree".into()),
                expect_secs: None,
            },
        )
    };
    match start(&mut c, &key) {
        Response::Err { message } => {
            assert!(message.contains(&key) && message.contains("came from outside"), "{message}");
            assert!(message.contains("only the person starts"), "{message}");
        }
        other => panic!("the crown's start of an import: {other:?}"),
    }
    let ordinary = c.key_of(ours);
    let started = start(&mut c, &ordinary);
    assert!(matches!(started, Response::AgentStarted { .. }), "{started:?}");
    wait_until(std::time::Duration::from_secs(15), "the ordinary ticket's agent", || {
        c.board().live_agent(ours).is_some()
    });
    assert!(c.board().live_agent(theirs).is_none(), "nothing came up on the import");

    let person = c.request(Command::SpawnSession {
        ticket: theirs,
        kind: SessionKind::Claude,
        submit_prompt: true,
        plan: false,
    });
    assert!(!matches!(person, Response::Err { .. }), "{person:?}");
    wait_until(std::time::Duration::from_secs(15), "the person's start", || {
        c.board().live_agent(theirs).is_some()
    });
    assert_eq!(c.board().live_agent(theirs).unwrap().started_by, None);
}
