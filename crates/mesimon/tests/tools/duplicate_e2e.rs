//! Board duplication copies durable content, never session or automation state.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use common::*;
use mesimon_core::board::{SessionKind, WorkspaceStrategy};
use mesimon_core::command::{Command, Response};
use mesimon_core::Principal;

fn create(c: &mut TestClient, title: &str) -> ulid::Ulid {
    match c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: title.into(),
        workspace: Some(WorkspaceStrategy::SharedCheckout),
        tier: None,
    }) {
        Response::Created { id, .. } => id,
        other => panic!("{other:?}"),
    }
}

fn duplicate(c: &mut TestClient, id: ulid::Ulid) -> ulid::Ulid {
    match c.request(Command::DuplicateTicket { id }) {
        Response::Created { id } => id,
        other => panic!("{other:?}"),
    }
}

fn options(id: ulid::Ulid, title: &str, notes: bool, worktree: bool) -> Command {
    Command::DuplicateTicketWithOptions { id, title: title.into(), notes, worktree }
}

#[test]
fn duplicate_validates_choices_before_reserving_a_key() {
    let Some(h) = Harness::boot("duplicate-options", None) else { return };
    let mut c = h.client("duplicate-options");
    let source = create(&mut c, "Original");
    let texts = ["Description", "Other note"];
    for text in texts {
        assert!(matches!(
            c.request(Command::WriteNote {
                ticket: source,
                note: None,
                text: text.into(),
                rev: None
            }),
            Response::NoteWritten { .. }
        ));
    }
    let before = c.board();
    for notes in [true, false] {
        err_containing(
            c.request(options(source, " \x1b ", notes, false)),
            "a ticket needs a title",
        );
        err_containing(c.request(options(source, "Copy", notes, true)), "worktree duplication");
    }
    err_containing(c.request(options(ulid::Ulid::nil(), "Copy", false, false)), "no such ticket");
    assert_eq!(c.board().next_key, before.next_key);
    assert_eq!(c.board().tickets.len(), before.tickets.len());

    for notes in [true, false] {
        let Response::Created { id } = c.request(options(source, "New\x1b 日本語", notes, false))
        else {
            panic!("expected a duplicate")
        };
        let board = c.board();
        let copy = board.ticket(id).unwrap();
        let original = board.ticket(source).unwrap();
        assert_eq!(copy.title, "New 日本語");
        assert_eq!(original.title, "Original");
        assert_eq!(copy.workspace, original.workspace);
        assert_eq!(board.column_tickets("TODO")[1].id, id);
        assert_eq!(copy.notes.len(), if notes { 2 } else { 0 });
        for ((new, old), text) in copy.notes.iter().zip(&original.notes).zip(texts) {
            assert_ne!(new.id, old.id);
            assert_eq!(
                mesimon_daemon::store::read_note(&h.paths, &copy.short_key, new.id).unwrap(),
                text
            );
        }
        assert!(board.sessions.is_empty());
    }
    assert!(matches!(c.request(Command::ArchiveTicket { id: source }), Response::Ok));
    let next = c.board().next_key;
    err_containing(c.request(options(source, "Copy", false, false)), "archived ticket");
    assert_eq!(c.board().next_key, next);
}

#[test]
fn duplicate_copies_content_below_source_without_starting_an_agent() {
    let Some(h) = Harness::boot("duplicate", Some("#!/bin/sh\nwhile read -r line; do :; done\n"))
    else {
        return;
    };
    let mut c = h.client("duplicate");
    let source = create(&mut c, "Copy this 日本語");
    let following = create(&mut c, "Following card");
    for body in ["# Description\n\nExact **markdown**.\n", "# Plan\n\nSecond note ✓\n"] {
        assert!(matches!(
            c.request(Command::WriteNote {
                ticket: source,
                note: None,
                text: body.into(),
                rev: None
            }),
            Response::NoteWritten { .. }
        ));
    }
    assert!(matches!(
        c.request(Command::SetTag { id: source, group: 1, name: Some("FEATURE".into()) }),
        Response::Ok
    ));
    assert!(matches!(c.request(Command::SetManualMerge { id: source, on: true }), Response::Ok));
    let session = match c.request(Command::SpawnSession {
        ticket: source,
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    }) {
        Response::Spawned { id, .. } => id,
        other => panic!("{other:?}"),
    };
    // A live agent cannot reach the human duplication command.
    assert!(matches!(
        c.send(Principal::Agent { session }, Command::DuplicateTicket { id: source }),
        Response::Err { .. }
    ));
    err_containing(
        c.send(Principal::Agent { session }, options(source, "Agent copy", false, false)),
        "not available to an agent session",
    );
    let before = c.board();
    let original = before.ticket(source).unwrap();
    let copied = duplicate(&mut c, source);
    let board = c.board();
    let copy = board.ticket(copied).unwrap();
    assert_eq!(
        board.column_tickets("TODO").iter().map(|t| t.id).collect::<Vec<_>>(),
        vec![source, copied, following]
    );
    assert_ne!(copy.short_key, original.short_key);
    assert_eq!(copy.title, original.title);
    assert_eq!(copy.tags, original.tags);
    assert_eq!(copy.workspace, original.workspace);
    assert_eq!(copy.created_by, "local");
    assert!(
        copy.created_from.is_none()
            && copy.archived.is_none()
            && copy.raised.is_none()
            && copy.woke_at.is_none()
    );
    assert!(!copy.manual_merge);
    assert_eq!(board.sessions.len(), before.sessions.len());
    assert!(!board.sessions.iter().any(|s| s.ticket == copied));
    assert_eq!(copy.notes.len(), original.notes.len());
    for (new, old) in copy.notes.iter().zip(&original.notes) {
        assert_ne!(new.id, old.id);
        let mut expected = old.clone();
        expected.id = new.id;
        assert_eq!(*new, expected);
        let body = mesimon_daemon::store::read_note(&h.paths, &original.short_key, old.id).unwrap();
        match c.request(Command::ReadNote { ticket: copied, note: new.id }) {
            Response::Note { text, .. } => assert_eq!(text, body),
            other => panic!("{other:?}"),
        }
    }
    // A new store load sees the full copy and the reserved key.
    let loaded = mesimon_daemon::store::load(&h.paths).unwrap();
    assert_eq!(loaded.board.next_key, board.next_key);
    assert_eq!(loaded.board.ticket(copied).unwrap().notes, copy.notes);
    assert_eq!(loaded.board.ticket(copied).unwrap().order, copy.order);
    // Editing the copy leaves the source note unchanged.
    assert!(matches!(
        c.request(Command::WriteNote {
            ticket: copied,
            note: Some(copy.notes[0].id),
            text: "Changed copy".into(),
            rev: None,
        }),
        Response::NoteWritten { .. }
    ));
    assert_eq!(
        mesimon_daemon::store::read_note(&h.paths, &original.short_key, original.notes[0].id)
            .unwrap(),
        "# Description\n\nExact **markdown**.\n"
    );
    // A bare last card copies too, and starts nothing either.
    let last = duplicate(&mut c, following);
    let board = c.board();
    assert_eq!(board.column_tickets("TODO").last().unwrap().id, last);
    assert!(board.ticket(last).unwrap().notes.is_empty());
    assert!(!board.sessions.iter().any(|s| s.ticket == last));
    // A missing note refuses the entire copy before reserving a key.
    std::fs::remove_file(
        h.paths
            .board_dir
            .join("board/tickets")
            .join(&original.short_key)
            .join("notes")
            .join(format!("{}.md", original.notes[1].id)),
    )
    .unwrap();
    err_containing(c.request(Command::DuplicateTicket { id: source }), "could not copy the note");
    err_containing(c.request(options(source, "Copy", true, false)), "could not copy the note");
    assert_eq!(c.board().tickets.len(), board.tickets.len());
    assert_eq!(c.board().next_key, board.next_key);
    let Response::Created { id } = c.request(options(source, "Without notes", false, false)) else {
        panic!("an omitted note must not be read")
    };
    assert!(c.board().ticket(id).unwrap().notes.is_empty());
    err_containing(c.request(Command::DuplicateTicket { id: ulid::Ulid::nil() }), "no such ticket");
}

const STUB: &str = "#!/bin/sh\ntrap 'exit 0' TERM\nwhile true; do sleep 1; done\n";

fn copy_commits(c: &mut TestClient, source: ulid::Ulid, notes: bool) -> ulid::Ulid {
    let response = c.request(options(source, "Restart", notes, true));
    let Response::Created { id } = response else { panic!("{response:?}") };
    let row = wt_of(c, id).unwrap();
    assert_eq!(row.status, "evicted");
    assert!(row.path.is_none() && !row.merged);
    assert!(c.sessions_of(id).is_empty());
    id
}

fn start_copy(c: &mut TestClient, ticket: ulid::Ulid) -> std::path::PathBuf {
    let r = c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    });
    assert!(matches!(r, Response::Provisioning), "{r:?}");
    wait_attached(c, ticket).path.unwrap().into()
}

#[test]
fn duplicate_live_branch_survives_source_progress_and_restart() {
    use mesimon_core::command::DiffTarget;
    let Some(h) = Harness::boot("duplicate-live", Some(STUB)) else { return };
    init_repo(&h.repo, ".gitignore", ".mesimon/\nignored\n");
    let a = git(&h.repo, &["rev-parse", "HEAD"]);
    let mut c = h.client("live");
    let (source, seat, _, path) = ready(&mut c, "work");
    let b = git(&path, &["rev-parse", "HEAD"]);
    std::fs::write(path.join("work.txt"), "staged").unwrap();
    git(&path, &["add", "work.txt"]);
    for file in ["work.txt", "untracked", "ignored"] {
        std::fs::write(path.join(file), file).unwrap();
    }
    let dirty = git(&path, &["status", "--porcelain", "--ignored"]);
    assert!(matches!(
        c.request(Command::WriteNote {
            ticket: source,
            note: None,
            text: "resume".into(),
            rev: None
        }),
        Response::NoteWritten { .. }
    ));
    let copy = copy_commits(&mut c, source, true);
    assert!(!h.paths.state_dir.join("duplicate-pending.json").exists());
    wait_until(std::time::Duration::from_secs(5), "copy ahead", || {
        wt_of(&mut c, copy).unwrap().ahead == 1
    });
    assert_eq!(git(&path, &["status", "--porcelain", "--ignored"]), dirty);
    git(&path, &["commit", "--allow-empty", "--only", "-qm", "C"]);
    assert_ne!(git(&path, &["rev-parse", "HEAD"]), b);
    drop(c);
    h.restart();
    let mut c = h.client("restart");
    // Shutdown flushes the buffered feed.
    assert_eq!(feed_count(&h, "duplicate_ticket_with_options", source), 1);
    let ticket = c.board().ticket(copy).unwrap().clone();
    assert_eq!(
        mesimon_daemon::store::read_note(&h.paths, &ticket.short_key, ticket.notes[0].id).unwrap(),
        "resume"
    );
    let wt = start_copy(&mut c, copy);
    assert_eq!(git(&wt, &["rev-parse", "HEAD"]), b);
    assert!(git(&wt, &["status", "--porcelain", "--ignored"]).is_empty());
    let result = c.request(Command::DiffList { target: DiffTarget::Ticket { id: copy } });
    let Response::DiffList { base_oid, branch_oid, files, .. } = result else {
        panic!("{result:?}")
    };
    assert_eq!(base_oid, a.trim());
    assert_eq!(branch_oid, b.trim());
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "work.txt");
    assert_eq!(git(&path, &["status", "--porcelain", "--ignored"]), dirty);
    assert_eq!(git(&path, &["show", ":work.txt"]), "staged");
    assert!(c.board().session(seat).unwrap().state.has_pane());
}

#[test]
fn duplicate_live_workspace_restores_each_leg() {
    for meta in [true, false] {
        let Some(h) =
            Harness::boot(if meta { "duplicate-meta" } else { "duplicate-folder" }, Some(STUB))
        else {
            return;
        };
        if meta {
            init_repo(&h.repo, ".gitignore", "*/\n");
        } else {
            std::fs::write(h.repo.join("CLAUDE.md"), "folder").unwrap();
        }
        init_repo(&h.repo.join("api"), "a", "A");
        init_repo(&h.repo.join("web"), "w", "W");
        let mut c = h.client("workspace");
        let (source, _, _, path) = cut(&mut c, "work");
        commit(&path.join("api"), "B");
        if meta {
            commit(&path, "root");
        }
        let copy = copy_commits(&mut c, source, false);
        let wt = start_copy(&mut c, copy);
        if !meta {
            assert_eq!(std::fs::read_to_string(wt.join("CLAUDE.md")).unwrap(), "folder");
        }
        for name in ["api", "web", ""] {
            if !meta && name.is_empty() {
                continue;
            }
            assert_eq!(
                git(&wt.join(name), &["rev-parse", "HEAD"]),
                git(&path.join(name), &["rev-parse", "HEAD"])
            );
            assert_ne!(
                git(&wt.join(name), &["branch", "--show-current"]),
                git(&path.join(name), &["branch", "--show-current"])
            );
        }
    }
}

#[test]
fn duplicate_live_reclaimed_source_starts_clean() {
    let Some(h) = Harness::boot_with_env(
        "duplicate-reclaimed",
        Some(STUB),
        &[("MESIMON_WT_REFRESH_TICKS", "4")],
    ) else {
        return;
    };
    init_repo(&h.repo, ".gitignore", ".mesimon/\n");
    let mut c = h.client("reclaimed");
    let (source, seat, branch, path) = ready(&mut c, "landed");
    git(&h.repo, &["merge", "--ff-only", &branch]);
    quiet(&mut c, source, seat);
    assert!(matches!(
        c.request(Command::MoveTicket { id: source, column: "DONE".into(), before: None }),
        Response::Ok
    ));
    wait_until(std::time::Duration::from_secs(20), "eviction", || {
        wt_of(&mut c, source).unwrap().status == "evicted"
    });
    assert!(!path.exists());
    let copy = copy_commits(&mut c, source, false);
    let wt = start_copy(&mut c, copy);
    assert_eq!(git(&wt, &["rev-parse", "HEAD"]), git(&h.repo, &["rev-parse", &branch]));
    let b = mesimon_daemon::worktree::load_bindings(&h.paths).unwrap();
    assert_eq!(b[&copy].base_oid, b[&copy].branch_oid);
    let row = wt_of(&mut c, copy).unwrap();
    assert_eq!(row.status, "attached");
    assert!(!row.merged && row.ahead == 0);
}
