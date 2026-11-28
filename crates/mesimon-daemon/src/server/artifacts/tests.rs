//! T-1410: a published page or a user-facing agy artifact is a note on its
//! ticket, written through the shared hook ingress under the seat's own
//! principal, deduplicated by the artifact and never over a person's words.

use super::*;
use crate::server::queued_person_push_tests::{daemon, worker_ticket};
use mesimon_core::board::{NoteMeta, NoteOpens};
use std::os::unix::fs::PermissionsExt;

const PAGE: &str = "https://claude.ai/artifact/Q6FTXzzxjp32L5DRxM6KA1";
const OTHER: &str = "https://claude.ai/code/artifact/bafdd159-b720-494a-8c06-22635d5665fa";

struct Fixture {
    _dir: tempfile::TempDir,
    d: Daemon,
    rx: std::sync::mpsc::Receiver<Msg>,
    sid: uuid::Uuid,
    ticket: ulid::Ulid,
}

/// The fixture daemon's one Claude seat, its ticket `T-1` on the board.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, _, rx) = daemon(dir.path());
    let sid = d.board.sessions[0].id;
    let ticket = d.board.sessions[0].ticket;
    let column = d.board.columns[0].name.clone();
    d.board.tickets.push(worker_ticket(ticket, &column, "a0"));
    Fixture { _dir: dir, d, rx, sid, ticket }
}

fn post(sid: uuid::Uuid, road: Road, payload: serde_json::Value) -> HookFrame {
    HookFrame {
        session: sid.to_string(),
        event: "PostToolUse".into(),
        reason: None,
        pane: None,
        road,
        payload,
    }
}

/// A publish's `PostToolUse`, shaped as Claude Code's `Artifact` result is
/// in a real transcript (2.1.3xx: `url`, `title`, `seq`, `updated`).
fn publish(url: &str, title: &str, seq: u64) -> serde_json::Value {
    serde_json::json!({
        "tool_name": "Artifact",
        "tool_input": { "file_path": "/private/tmp/x/page.html", "icon": "note" },
        "tool_response": {
            "url": url, "path": "/private/tmp/x/page.html",
            "artifact_id": "bafdd159-b720-494a-8c06-22635d5665fa", "title": title,
            "updated": seq > 1, "owned": true, "audience": "owner", "seq": seq,
            "version": "1795532312-e579", "liveSubscription": "arming"
        }
    })
}

impl Fixture {
    fn notes(&self) -> Vec<NoteMeta> {
        self.d.board.ticket(self.ticket).unwrap().notes.clone()
    }

    fn marked(&self) -> Vec<NoteMeta> {
        self.notes().into_iter().filter(|n| n.artifact.is_some()).collect()
    }

    fn body(&self, note: ulid::Ulid) -> String {
        match self.d.read_note(self.ticket, note) {
            Response::Note { text, .. } => text,
            other => panic!("{other:?}"),
        }
    }

    fn hear(&mut self, payload: serde_json::Value) {
        self.d.on_hook(post(self.sid, Road::Hooks, payload));
    }

    /// The socket's road: `Msg::Hook` reaches `on_observed_hook`, never
    /// `on_hook`.
    fn hear_socket(&mut self, payload: serde_json::Value) {
        self.d.on_observed_hook(post(self.sid, Road::Hooks, payload), false);
    }
}

#[test]
fn a_publish_is_one_note_and_a_republish_revises_it() {
    let mut f = fixture();
    f.hear_socket(publish(PAGE, "Pending crown words", 1));
    let notes = f.marked();
    assert_eq!(notes.len(), 1);
    let first = notes[0].id;
    assert_eq!(notes[0].name, "Pending crown words");
    assert_eq!(notes[0].created_by, format!("agent:{}", f.sid));
    let mark = notes[0].artifact.clone().unwrap();
    assert_eq!(mark.opens.page(), Some(PAGE));
    assert_eq!(mark.rev, notes[0].rev);
    assert_eq!(f.body(first), format!("# Pending crown words\n\n{PAGE}\n\nVersion 1\n"));

    f.hear(publish(PAGE, "Pending crown words", 2));
    let notes = f.marked();
    assert_eq!(notes.len(), 1, "the same page revises its note");
    assert_eq!((notes[0].id, notes[0].rev), (first, 2));
    assert!(f.body(first).ends_with("Version 2\n"));

    // The same publish again (a replay, a frame read twice) writes nothing.
    f.hear(publish(PAGE, "Pending crown words", 2));
    assert_eq!(f.marked()[0].rev, 2);

    f.hear(publish(OTHER, "Another page", 1));
    assert_eq!(f.marked().len(), 2, "another page is another note");
}

/// A subagent's publish rides the lead's seat: the same note.
#[test]
fn a_subagents_publish_is_the_seats() {
    let mut f = fixture();
    f.hear(publish(PAGE, "Page", 1));
    let mut child = publish(PAGE, "Page", 2);
    child["agent_id"] = "a1b2c3".into();
    child["agent_type"] = "general-purpose".into();
    f.hear(child);
    let notes = f.marked();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].rev, 2);
}

/// The mod road's frames arrive through the bridge, the same ingress.
#[test]
fn a_mod_seats_publish_is_heard_through_the_bridge() {
    let mut f = fixture();
    f.d.board.sessions[0].road = Road::Mod;
    // A hook-set frame for a mod seat came from nothing mesimon launched.
    f.d.on_hook(post(f.sid, Road::Hooks, publish(PAGE, "Page", 1)));
    assert!(f.marked().is_empty());
    f.d.on_mod_hook(post(f.sid, Road::Mod, publish(PAGE, "Page", 1)));
    assert_eq!(f.marked().len(), 1);
}

#[test]
fn only_a_publish_with_an_accepted_address_is_a_note() {
    let mut f = fixture();
    let mut cases = Vec::new();
    for action in ["read", "list", "quickstart", "open", "delete"] {
        let mut p = publish(PAGE, "Page", 1);
        p["tool_input"]["action"] = action.into();
        cases.push(p);
    }
    let mut asset = publish(PAGE, "Page", 1);
    asset["tool_input"]["asset"] = true.into();
    cases.push(asset);
    let mut text = publish(PAGE, "Page", 1);
    text["tool_response"] = format!("Published at {PAGE}").into();
    cases.push(text);
    let mut other_tool = publish(PAGE, "Page", 1);
    other_tool["tool_name"] = "Write".into();
    cases.push(other_tool);
    for url in [
        "javascript:alert(1)",
        "https://evil.example/artifact/x",
        "https://claude.ai.evil.example/artifact/x",
        "https://claude.ai/artifact/x?next=https://evil.example",
        "https://claude.ai/artifact/x#",
        "-https://claude.ai/artifact/x",
        "file:///etc/passwd",
    ] {
        cases.push(publish(url, "Page", 1));
    }
    for payload in cases {
        f.hear(payload);
    }
    assert!(f.notes().is_empty(), "{:?}", f.notes());
    let mut explicit = publish(PAGE, "Page", 1);
    explicit["tool_input"]["action"] = "publish".into();
    f.hear(explicit);
    assert_eq!(f.marked().len(), 1);
}

/// A seat that is not Claude publishes no page, whatever its frame says.
#[test]
fn only_a_claude_seat_publishes_pages() {
    for kind in [SessionKind::Codex, SessionKind::Agy, SessionKind::Bash] {
        let mut f = fixture();
        f.d.board.sessions[0].kind = kind;
        f.hear(publish(PAGE, "Page", 1));
        assert!(f.marked().is_empty(), "{kind:?}");
    }
}

#[test]
fn a_sleeping_seats_late_publish_writes_nothing() {
    let mut f = fixture();
    f.d.board.sessions[0].set_state(SessionState::Sleeping);
    f.hear(publish(PAGE, "Page", 1));
    assert!(f.notes().is_empty());
}

/// A person's edit is never written over: the next publish is a new note,
/// and the person's keeps its words and still opens the page.
#[test]
fn a_persons_edit_makes_the_next_publish_a_new_note() {
    let mut f = fixture();
    f.hear(publish(PAGE, "Page", 1));
    let theirs = f.marked()[0].id;
    let Response::NoteWritten { .. } = f.d.write_note(
        f.ticket,
        Some(theirs),
        "# Page\n\nmy words".into(),
        None,
        &Principal::Local,
    ) else {
        panic!("the person's write")
    };
    let edited = f.notes().into_iter().find(|n| n.id == theirs).unwrap();
    assert_eq!(edited.artifact.as_ref().unwrap().opens.page(), Some(PAGE), "the mark stays");

    f.hear(publish(PAGE, "Page", 2));
    assert_eq!(f.body(theirs), "# Page\n\nmy words");
    let marked = f.marked();
    assert_eq!(marked.len(), 2);
    let ours = marked.iter().find(|n| n.id != theirs).unwrap().id;
    assert!(f.body(ours).ends_with("Version 2\n"));

    // From here the new note is the board's, and the person's is left be.
    f.hear(publish(PAGE, "Page", 3));
    assert_eq!(f.marked().len(), 2);
    assert!(f.body(ours).ends_with("Version 3\n"));
    assert_eq!(f.body(theirs), "# Page\n\nmy words");
}

/// An agent's own rewrite of the body keeps the mark the board set: a note
/// cannot be made to open somewhere else by its text.
#[test]
fn an_agents_rewrite_cannot_move_where_a_note_opens() {
    let mut f = fixture();
    f.hear(publish(PAGE, "Page", 1));
    let id = f.marked()[0].id;
    let by = Principal::Agent { session: f.sid };
    let forged = "# Page\n\njavascript:alert(1)\n".to_string();
    let Response::NoteWritten { .. } = f.d.write_note(f.ticket, Some(id), forged, None, &by) else {
        panic!("the agent's write")
    };
    let meta = f.notes().into_iter().find(|n| n.id == id).unwrap();
    assert_eq!(meta.artifact.unwrap().opens.page(), Some(PAGE));
    // And an agent's own new note carries no mark.
    let Response::NoteWritten { note: Some(plain) } =
        f.d.write_note(f.ticket, None, format!("# Mine\n\n{OTHER}"), None, &by)
    else {
        panic!("a new note")
    };
    assert!(f.notes().into_iter().find(|n| n.id == plain).unwrap().artifact.is_none());
}

#[test]
fn a_deleted_note_is_made_again_under_a_new_id() {
    let mut f = fixture();
    f.hear(publish(PAGE, "Page", 1));
    let gone = f.marked()[0].id;
    f.d.write_note(f.ticket, Some(gone), String::new(), None, &Principal::Local);
    assert!(f.notes().is_empty());
    f.hear(publish(PAGE, "Page", 2));
    let notes = f.marked();
    assert_eq!(notes.len(), 1);
    assert_ne!(notes[0].id, gone, "the old id is not brought back");
}

/// A body that could not be saved leaves the ticket as it was, and the next
/// publish writes it.
#[test]
fn a_failed_save_changes_nothing_and_the_next_publish_writes() {
    let mut f = fixture();
    let notes_dir = f.d.paths.board_dir.join("board/tickets/T-1/notes");
    std::fs::create_dir_all(&notes_dir).unwrap();
    std::fs::set_permissions(&notes_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    f.hear(publish(PAGE, "Page", 1));
    std::fs::set_permissions(&notes_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(f.notes().is_empty(), "no note listed without its body");
    f.hear(publish(PAGE, "Page", 1));
    assert_eq!(f.marked().len(), 1);
}

/// The mark is on the ticket's file: a restart reads it back, and the same
/// publish heard again then (a replayed frame) writes nothing.
#[test]
fn a_restart_keeps_the_mark_and_a_replay_writes_nothing() {
    let mut f = fixture();
    f.hear(publish(PAGE, "Page", 1));
    let before = f.marked();
    let loaded = crate::store::load(&f.d.paths).unwrap();
    let reread = loaded.board.ticket(f.ticket).unwrap().notes.clone();
    assert_eq!(reread, before, "the ticket file holds the mark");
    f.d.board.ticket_mut(f.ticket).unwrap().notes = reread;
    f.hear(publish(PAGE, "Page", 1));
    assert_eq!(f.marked(), before);
}

/// A copy of the ticket holds plain notes: the artifact stays the
/// original's.
#[test]
fn a_duplicate_carries_no_mark() {
    let mut f = fixture();
    f.hear(publish(PAGE, "Page", 1));
    let Response::Created { id } = f.d.duplicate_ticket(&Principal::Local, f.ticket) else {
        panic!("duplicate")
    };
    let copy = f.d.board.ticket(id).unwrap();
    assert_eq!(copy.notes.len(), 1);
    assert!(copy.notes.iter().all(|n| n.artifact.is_none()));
    assert_eq!(f.marked().len(), 1, "the original keeps its mark");
}

/// The phone's row names the page; an agy file's row names nothing.
#[test]
fn the_phone_row_carries_the_page_and_never_a_path() {
    let mut f = fixture();
    f.hear(publish(PAGE, "Page", 1));
    let meta = f.marked()[0].clone();
    let row = mesimon_core::mesophon::NoteRow::of(&meta, "agent".into());
    assert_eq!(row.opens.as_deref(), Some(PAGE));
    let mut agy = meta.clone();
    agy.artifact.as_mut().unwrap().opens =
        NoteOpens::AgyFile { lead: "8f1c".into(), name: "walkthrough.md".into() };
    let row = mesimon_core::mesophon::NoteRow::of(&agy, "agent".into());
    assert_eq!(row.opens, None);
    let json = serde_json::to_string(&row).unwrap();
    assert!(!json.contains("opens") && !json.contains("8f1c"), "{json}");
    let mut forged = meta;
    forged.artifact.as_mut().unwrap().opens = NoteOpens::Page { url: "javascript:x".into() };
    assert_eq!(mesimon_core::mesophon::NoteRow::of(&forged, "agent".into()).opens, None);
}

/// An agy seat's owed artifact is read by a worker and written as its note
/// when the read comes back; a second edge meanwhile waits behind it.
#[test]
fn an_agy_artifact_is_read_off_the_writer_and_written_on_return() {
    const LEAD: &str = "e491708f-fd93-4aec-9a23-1ad87af7c910";
    let mut f = fixture();
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("brain").join(LEAD);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("walkthrough.md"), "# Walkthrough\n\nColumns move.\n").unwrap();
    std::fs::write(dir.join("plan.md"), "# Plan\n").unwrap();
    f.d.board.sessions[0].kind = SessionKind::Agy;
    let entry =
        |name: &str| mesimon_core::board::AgyTouched { lead: LEAD.into(), name: name.into() };
    crate::agents::agy::with_test_home(home.path(), || {
        f.d.read_agy_artifacts(f.sid, vec![entry("walkthrough.md")]);
        f.d.read_agy_artifacts(f.sid, vec![entry("plan.md"), entry("plan.md")]);
    });
    assert_eq!(f.d.agy_reads.get(&f.sid), Some(&vec![entry("plan.md")]), "one worker at a time");
    let Msg::AgyArtifactsRead(id, read) =
        f.rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap()
    else {
        panic!("the worker's answer")
    };
    assert!(f.marked().is_empty(), "nothing is written before the read returns");
    crate::agents::agy::with_test_home(home.path(), || f.d.agy_artifacts_read(id, read));
    let notes = f.marked();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].name, "Walkthrough");
    let body = f.body(notes[0].id);
    assert!(body.ends_with("agy artifact: walkthrough.md\n"), "{body}");
    assert!(!body.contains(&home.path().display().to_string()), "no host path in the note");
    assert_eq!(
        notes[0].artifact.as_ref().unwrap().opens.agy_file(),
        Some((LEAD, "walkthrough.md"))
    );
    // The queue behind it is read next.
    let Msg::AgyArtifactsRead(id, read) =
        f.rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap()
    else {
        panic!("the queued read")
    };
    crate::agents::agy::with_test_home(home.path(), || f.d.agy_artifacts_read(id, read));
    assert_eq!(f.marked().len(), 2);
    assert!(f.d.agy_reads.is_empty());

    // A read that comes back for a seat no longer agy writes nothing.
    f.d.board.sessions[0].kind = SessionKind::Claude;
    f.d.agy_artifacts_read(f.sid, vec![(entry("late.md"), Some("# Late\n".into()))]);
    assert_eq!(f.marked().len(), 2);
}
