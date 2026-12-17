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
    d: Daemon,
    rx: std::sync::mpsc::Receiver<Msg>,
    sid: uuid::Uuid,
    ticket: ulid::Ulid,
    _dir: tempfile::TempDir,
}

/// The fixture daemon's one Claude seat, its ticket `T-1` on the board.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, _, rx) = daemon(dir.path());
    let sid = d.board.sessions[0].id;
    let ticket = d.board.sessions[0].ticket;
    let column = d.board.columns[0].name.clone();
    d.board.tickets.push(worker_ticket(ticket, &column, "a0"));
    // The counter a load recovers past `T-1` (T-1631): a mint here never
    // names the worker's own key, whose directory is on disk.
    d.board.next_key = d.board.next_key.max(1);
    Fixture { d, rx, sid, ticket, _dir: dir }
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

#[test]
fn passage_edits_preserve_artifact_marks_and_end_parked_plan_review() {
    let mut f = fixture();
    f.hear(publish(PAGE, "Page", 1));
    let note = f.marked()[0].clone();
    let rev = mesimon_core::board::note_revision(note.rev, &f.body(note.id));
    let seat = &mut f.d.board.sessions[0];
    seat.plan_note = Some(note.id);
    seat.agy_parked_review = Some("agy-plan/a/n:s/p.md".into());
    let edit = |rev, old: &str, new: &str| Command::AgentEditNote {
        note: note.id,
        rev,
        old_text: old.into(),
        new_text: new.into(),
        key: None,
    };
    let pr = "https://github.com/example/project/pull/42";
    let summary = format!("Version 2\n## Summary\n- [ ] left\n{pr}");
    assert!(f.d.summary_prs_of(f.ticket).is_empty());
    let result = f.d.handle_agent_for_reader(
        f.sid,
        edit(rev, "Version 1", &summary),
        mesimon_core::command::MCP_PROTOCOL,
    );
    let Response::AgentNoteWritten { rev: Some(next), .. } = result else { panic!("{result:?}") };
    assert_eq!(f.marked()[0].artifact, note.artifact);
    assert!(f.d.board.sessions[0].agy_parked_review.is_none());
    assert_eq!(f.d.open_boxes(f.ticket), 1);
    assert_eq!(&*f.d.summary_prs_of(f.ticket), &[pr]);
    let result = f.d.handle_agent_for_reader(
        f.sid,
        edit(next, &summary, "Version 3"),
        mesimon_core::command::MCP_PROTOCOL,
    );
    assert!(matches!(result, Response::AgentNoteWritten { .. }), "{result:?}");
    assert_eq!(f.d.open_boxes(f.ticket), 0);
    assert!(f.d.summary_prs_of(f.ticket).is_empty());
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

/// A ticket's file that cannot be saved fails the write whole: the note is
/// not listed, its body is not left behind, an older body is put back, and
/// the write is the caller's error. The next publish once it can be saved
/// writes it.
#[test]
fn a_ticket_save_that_fails_leaves_the_old_note_and_says_so() {
    let mut f = fixture();
    let ticket_dir = f.d.paths.board_dir.join("board/tickets/T-1");
    let notes_dir = ticket_dir.join("notes");
    std::fs::create_dir_all(&notes_dir).unwrap();
    let locked = |locked: bool| {
        let mode = if locked { 0o500 } else { 0o700 };
        std::fs::set_permissions(&ticket_dir, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    locked(true);
    f.hear(publish(PAGE, "Page", 1));
    locked(false);
    assert!(f.notes().is_empty(), "nothing listed");
    assert_eq!(std::fs::read_dir(&notes_dir).unwrap().count(), 0, "no body left behind");

    f.hear(publish(PAGE, "Page", 1));
    let id = f.marked()[0].id;
    locked(true);
    f.hear(publish(PAGE, "Page", 2));
    let by_person =
        f.d.write_note(f.ticket, Some(id), "# Page\n\nmine".into(), None, &Principal::Local);
    locked(false);
    assert!(matches!(by_person, Response::Err { .. }), "{by_person:?}");
    assert_eq!(f.marked()[0].rev, 1, "the metadata is as it was");
    assert!(f.body(id).ends_with("Version 1\n"), "the old body is back");
    let loaded = crate::store::load(&f.d.paths).unwrap();
    assert_eq!(loaded.board.ticket(f.ticket).unwrap().notes, f.notes(), "disk and memory agree");
    f.hear(publish(PAGE, "Page", 2));
    assert_eq!(f.marked()[0].rev, 2);
}

/// A crash between the body and the metadata leaves the new body under the
/// old mark: read back from disk, the next publish of those words knows the
/// body for its own and finishes the write on the same note.
#[test]
fn a_write_cut_between_its_two_files_is_finished_on_the_same_note() {
    let mut f = fixture();
    f.hear(publish(PAGE, "Page", 1));
    let id = f.marked()[0].id;
    let v2 = mesimon_core::artifact::page_note("Page", PAGE, Some(2));
    crate::store::save_note(&f.d.paths, "T-1", id, &v2).unwrap();
    let loaded = crate::store::load(&f.d.paths).unwrap();
    let notes = loaded.board.ticket(f.ticket).unwrap().notes.clone();
    f.d.board.ticket_mut(f.ticket).unwrap().notes = notes;
    f.hear(publish(PAGE, "Page", 2));
    let marked = f.marked();
    assert_eq!(marked.len(), 1, "{marked:?}");
    assert_eq!((marked[0].id, marked[0].rev), (id, 2));
    assert_eq!(marked[0].artifact.as_ref().unwrap().digest, mesimon_core::artifact::digest(&v2));
}

/// A body changed on disk under the board's mark (its metadata untouched)
/// is not the board's to write over: it keeps its id and its words, and the
/// publish is a new note.
#[test]
fn a_body_changed_under_the_mark_keeps_its_id_and_words() {
    let mut f = fixture();
    f.hear(publish(PAGE, "Page", 1));
    let id = f.marked()[0].id;
    crate::store::save_note(&f.d.paths, "T-1", id, "# Page\n\nsomeone else's words").unwrap();
    f.hear(publish(PAGE, "Page", 2));
    assert_eq!(f.body(id), "# Page\n\nsomeone else's words");
    let marked = f.marked();
    assert_eq!(marked.len(), 2);
    let new = marked.iter().find(|n| n.id != id).unwrap();
    assert!(f.body(new.id).ends_with("Version 2\n"));
}

/// A late frame of an older publish never rolls the note back, before a
/// reload or after one.
#[test]
fn an_older_publish_heard_late_writes_nothing() {
    let mut f = fixture();
    f.hear(publish(PAGE, "Page", 1));
    f.hear(publish(PAGE, "Page", 2));
    f.hear(publish(PAGE, "Page", 1));
    let id = f.marked()[0].id;
    assert_eq!(f.marked()[0].rev, 2);
    assert!(f.body(id).ends_with("Version 2\n"));
    let loaded = crate::store::load(&f.d.paths).unwrap();
    let notes = loaded.board.ticket(f.ticket).unwrap().notes.clone();
    assert_eq!(notes[0].artifact.as_ref().unwrap().seq, Some(2), "the sequence is on disk");
    f.d.board.ticket_mut(f.ticket).unwrap().notes = notes;
    f.hear(publish(PAGE, "Page", 1));
    assert_eq!(f.marked().len(), 1);
    assert!(f.body(id).ends_with("Version 2\n"));
    // Nor after a person's edit took the note off the board's hands.
    f.d.write_note(f.ticket, Some(id), "# Page\n\nmine".into(), None, &Principal::Local);
    f.hear(publish(PAGE, "Page", 1));
    assert_eq!(f.marked().len(), 1, "an old publish makes no new note either");
}

const LEAD: &str = "e491708f-fd93-4aec-9a23-1ad87af7c910";

/// The fixture's seat as an agy seat, with agy's home holding the lead's
/// conversation folder.
fn agy_seat(f: &mut Fixture) -> (tempfile::TempDir, std::path::PathBuf) {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join("brain").join(LEAD);
    std::fs::create_dir_all(&dir).unwrap();
    f.d.board.sessions[0].kind = SessionKind::Agy;
    (home, dir)
}

/// `name` in the conversation folder `dir` owed under witness `witness`,
/// bound to the file's revision now, replacing an older witness of it.
fn owe(f: &mut Fixture, dir: &std::path::Path, name: &str, witness: u64) {
    let brain = dir.parent().unwrap();
    let entry = mesimon_core::board::AgyTouched {
        lead: LEAD.into(),
        name: name.into(),
        witness,
        attempts: 0,
        rev: crate::agents::agy::artifacts::witnessed_revision(brain, LEAD, name),
    };
    let rec = &mut f.d.board.sessions[0];
    rec.agy_pending.retain(|p| !p.same_file(&entry));
    rec.agy_pending.push(entry);
}

type Read = Vec<(mesimon_core::board::AgyTouched, crate::agents::agy::AgyRead)>;

/// The next worker answer on the fixture's channel.
fn answer(f: &Fixture) -> (uuid::Uuid, Read) {
    loop {
        match f.rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Msg::AgyArtifactsRead(id, read)) => return (id, read),
            Ok(_) => continue,
            Err(e) => panic!("no worker answer: {e}"),
        }
    }
}

fn pending(f: &Fixture) -> Vec<(String, u64)> {
    f.d.board.sessions[0].agy_pending.iter().map(|p| (p.name.clone(), p.witness)).collect()
}

/// An owed artifact is read by a worker, one per seat, and written as its
/// note when the read comes back; only the written note acknowledges it,
/// and what came due while the read was out is read next.
#[test]
fn an_agy_artifact_is_read_off_the_writer_and_acknowledged_once_written() {
    let mut f = fixture();
    let (home, dir) = agy_seat(&mut f);
    std::fs::write(dir.join("walkthrough.md"), "# Walkthrough\n\nColumns move.\n").unwrap();
    std::fs::write(dir.join("plan.md"), "# Plan\n").unwrap();
    owe(&mut f, &dir, "walkthrough.md", 1);
    crate::agents::agy::with_test_home(home.path(), || f.d.read_agy_artifacts(f.sid, false));
    owe(&mut f, &dir, "plan.md", 2);
    crate::agents::agy::with_test_home(home.path(), || f.d.read_agy_artifacts(f.sid, false));
    assert!(f.d.agy_reads.contains(&f.sid), "one worker at a time");
    let (id, read) = answer(&f);
    assert_eq!(read.len(), 1);
    assert!(f.marked().is_empty(), "nothing is written before the read returns");
    assert_eq!(
        pending(&f),
        vec![("walkthrough.md".into(), 1), ("plan.md".into(), 2)],
        "still owed"
    );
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
    assert_eq!(pending(&f), vec![("plan.md".into(), 2)], "written, acknowledged");
    let (id, read) = answer(&f);
    crate::agents::agy::with_test_home(home.path(), || f.d.agy_artifacts_read(id, read));
    assert_eq!(f.marked().len(), 2);
    assert!(pending(&f).is_empty() && f.d.agy_reads.is_empty());
}

/// A daemon that stops with a read out (a handover, a crash) owes it still:
/// the next start reads it again, and the old read's answer, should it come
/// after, writes nothing more.
#[test]
fn a_restart_with_a_read_out_loses_nothing() {
    let mut f = fixture();
    let (home, dir) = agy_seat(&mut f);
    std::fs::write(dir.join("walkthrough.md"), "# Walkthrough\n").unwrap();
    owe(&mut f, &dir, "walkthrough.md", 1);
    crate::agents::agy::with_test_home(home.path(), || f.d.read_agy_artifacts(f.sid, false));
    let late = answer(&f);
    // The record as the next daemon reads it, and none of this one's reads.
    let saved = serde_json::to_string(&f.d.board.sessions[0]).unwrap();
    f.d.board.sessions[0] = serde_json::from_str(&saved).unwrap();
    assert_eq!(pending(&f), vec![("walkthrough.md".into(), 1)], "owed across the restart");
    f.d.agy_reads.clear();
    crate::agents::agy::with_test_home(home.path(), || f.d.resume_agy_artifact_reads());
    let (id, read) = answer(&f);
    crate::agents::agy::with_test_home(home.path(), || f.d.agy_artifacts_read(id, read));
    assert_eq!(f.marked().len(), 1);
    assert!(pending(&f).is_empty());
    let rev = f.marked()[0].rev;
    crate::agents::agy::with_test_home(home.path(), || f.d.agy_artifacts_read(late.0, late.1));
    assert_eq!(f.marked().len(), 1);
    assert_eq!(f.marked()[0].rev, rev, "the late answer is acknowledged as done");
}

/// A read that comes back for a write the seat no longer owes writes
/// nothing: withdrawn by a later write, or superseded by a newer one, whose
/// own read follows.
#[test]
fn a_read_for_a_withdrawn_or_older_write_writes_nothing() {
    let mut f = fixture();
    let (home, dir) = agy_seat(&mut f);
    std::fs::write(dir.join("report.md"), "# Old words\n").unwrap();
    owe(&mut f, &dir, "report.md", 1);
    crate::agents::agy::with_test_home(home.path(), || f.d.read_agy_artifacts(f.sid, false));
    let (id, read) = answer(&f);
    f.d.board.sessions[0].agy_pending.clear();
    crate::agents::agy::with_test_home(home.path(), || f.d.agy_artifacts_read(id, read));
    assert!(f.marked().is_empty(), "withdrawn while out");

    owe(&mut f, &dir, "report.md", 2);
    crate::agents::agy::with_test_home(home.path(), || f.d.read_agy_artifacts(f.sid, false));
    let (id, read) = answer(&f);
    std::fs::write(dir.join("report.md"), "# New words\n").unwrap();
    owe(&mut f, &dir, "report.md", 3);
    crate::agents::agy::with_test_home(home.path(), || f.d.agy_artifacts_read(id, read));
    assert!(f.marked().is_empty(), "superseded while out");
    let (id, read) = answer(&f);
    crate::agents::agy::with_test_home(home.path(), || f.d.agy_artifacts_read(id, read));
    let notes = f.marked();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].name, "New words");
}

/// A read that cannot finish stays owed for the next edge, and is let go
/// after its last attempt; it is never read again at once.
#[test]
fn a_read_that_cannot_finish_is_tried_again_then_let_go() {
    use crate::agents::agy::AgyRead;
    let mut f = fixture();
    let (_home, dir) = agy_seat(&mut f);
    owe(&mut f, &dir, "w.md", 1);
    let entry = f.d.board.sessions[0].agy_pending[0].clone();
    for attempt in 1..mesimon_core::board::AGY_READ_ATTEMPTS {
        f.d.agy_artifacts_read(f.sid, vec![(entry.clone(), AgyRead::Retry)]);
        assert_eq!(f.d.board.sessions[0].agy_pending[0].attempts, attempt);
        assert!(!f.d.agy_reads.contains(&f.sid), "not again at once");
    }
    f.d.agy_artifacts_read(f.sid, vec![(entry.clone(), AgyRead::Retry)]);
    assert!(pending(&f).is_empty(), "let go");
    owe(&mut f, &dir, "gone.md", 2);
    let gone = f.d.board.sessions[0].agy_pending[0].clone();
    f.d.agy_artifacts_read(f.sid, vec![(gone, AgyRead::Gone)]);
    assert!(pending(&f).is_empty(), "a file found gone is done");
}

/// No host path an artifact names reaches the phone: not on the live
/// note read, not on the shelf.
#[test]
fn host_paths_never_reach_the_phone_or_the_shelf() {
    let mut f = fixture();
    let (home, dir) = agy_seat(&mut f);
    let repo = f.d.paths.repo_root.display().to_string();
    let text = format!(
        "# Changes\n\nEdited [a.rs](file://{repo}/src/a.rs) and /Users/someone/.ssh/config.\n\n\
         See **/Users/alice/private/report.md** too, and **https://docs.test/guide/_/api/v1**.\n"
    );
    std::fs::write(dir.join("changes.md"), text).unwrap();
    owe(&mut f, &dir, "changes.md", 1);
    crate::agents::agy::with_test_home(home.path(), || f.d.read_agy_artifacts(f.sid, false));
    let (id, read) = answer(&f);
    crate::agents::agy::with_test_home(home.path(), || f.d.agy_artifacts_read(id, read));
    let note = f.marked()[0].id;
    let stored = f.body(note);
    assert!(stored.contains("[a.rs](src/a.rs)") && stored.contains("and config."), "{stored}");
    assert!(stored.contains("See **report.md** too"), "{stored}");
    assert!(
        stored.contains("**https://docs.test/guide/_/api/v1**"),
        "a web address whole: {stored}"
    );
    let ticket = f.ticket.to_string();
    let live = f.d.control_note(&Principal::Local, &ticket, &note.to_string());
    let t = f.d.board.ticket(f.ticket).unwrap().clone();
    let shelved = f.d.shelf_notes(&t).expect("the shelf's notes");
    for reply in [serde_json::to_string(&live).unwrap(), serde_json::to_string(&shelved).unwrap()] {
        assert!(reply.contains("Changes"), "{reply}");
        assert!(reply.contains("**https://docs.test/guide/_/api/v1**"), "{reply}");
        for leaked in [
            repo.as_str(),
            "/Users/someone",
            "/Users/alice",
            "file://",
            &home.path().display().to_string(),
        ] {
            assert!(!reply.contains(leaked), "{leaked} in {reply}");
        }
    }
}

/// Reload the ticket's notes from its file, as a restart reads them.
fn reload(f: &mut Fixture) {
    let loaded = crate::store::load(&f.d.paths).unwrap();
    let notes = loaded.board.ticket(f.ticket).unwrap().notes.clone();
    f.d.board.ticket_mut(f.ticket).unwrap().notes = notes;
}

/// After a body changed on disk made the next publish a replacement note,
/// that replacement is the board's: a replay of its publish writes nothing
/// and the next revises it, before a reload and after.
#[test]
fn a_replacement_note_answers_the_publishes_after_it() {
    let mut f = fixture();
    f.hear(publish(PAGE, "Page", 1));
    let first = f.marked()[0].id;
    crate::store::save_note(&f.d.paths, "T-1", first, "# Page\n\nedited on disk").unwrap();
    f.hear(publish(PAGE, "Page", 2));
    let second = f.marked().iter().find(|n| n.id != first).unwrap().id;
    f.hear(publish(PAGE, "Page", 2));
    assert_eq!(f.marked().len(), 2, "a replay of v2 makes no third note");
    f.hear(publish(PAGE, "Page", 3));
    assert_eq!(f.marked().len(), 2, "v3 revises the replacement");
    assert!(f.body(second).ends_with("Version 3\n"));
    reload(&mut f);
    f.hear(publish(PAGE, "Page", 3));
    f.hear(publish(PAGE, "Page", 4));
    assert_eq!(f.marked().len(), 2, "and after a reload");
    assert!(f.body(second).ends_with("Version 4\n"));
    assert_eq!(f.body(first), "# Page\n\nedited on disk");
}

/// A publish with no sequence keeps the highest one known, so a delayed
/// older one is still refused, before a reload and after.
#[test]
fn an_unsequenced_publish_keeps_the_highest_sequence() {
    let mut f = fixture();
    f.hear(publish(PAGE, "Page", 2));
    let mut bare = publish(PAGE, "Renamed page", 0);
    bare["tool_response"].as_object_mut().unwrap().remove("seq");
    f.hear(bare);
    let id = f.marked()[0].id;
    assert_eq!(f.marked()[0].name, "Renamed page");
    assert_eq!(f.marked()[0].artifact.as_ref().unwrap().seq, Some(2));
    f.hear(publish(PAGE, "Page", 1));
    assert_eq!(f.marked()[0].name, "Renamed page", "v1 does not come back");
    reload(&mut f);
    f.hear(publish(PAGE, "Page", 1));
    assert_eq!(f.marked().len(), 1);
    assert_eq!(f.marked()[0].name, "Renamed page");
    assert!(!f.body(id).contains("Version 1"));
}

/// A listed note whose body cannot be read is refused before anything is
/// written: nothing replaces it, and nothing removes it.
#[test]
fn a_note_whose_body_cannot_be_read_is_left_whole() {
    let mut f = fixture();
    f.hear(publish(PAGE, "Page", 1));
    let id = f.marked()[0].id;
    let file = f.d.paths.board_dir.join(format!("board/tickets/T-1/notes/{id}.md"));
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    let wrote =
        f.d.write_note(f.ticket, Some(id), "# Page\n\nmine".into(), None, &Principal::Local);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(
        matches!(&wrote, Response::Err { message } if message.contains("could not read")),
        "{wrote:?}"
    );
    assert!(f.body(id).ends_with("Version 1\n"), "the body is there, untouched");
    assert_eq!(f.marked()[0].rev, 1);
}

/// A revision says what it is writing before it writes it: cut after the
/// body (the intent and the new body on disk, the old metadata), the next
/// publish, even a newer one, finishes on the same note.
#[test]
fn an_interrupted_revision_is_finished_by_the_next_publish() {
    let mut f = fixture();
    f.hear(publish(PAGE, "Page", 1));
    let id = f.marked()[0].id;
    // The real road leaves the intent on disk when the body cannot be written.
    let notes_dir = f.d.paths.board_dir.join("board/tickets/T-1/notes");
    std::fs::set_permissions(&notes_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    f.hear(publish(PAGE, "Page", 2));
    std::fs::set_permissions(&notes_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let v2 = mesimon_core::artifact::page_note("Page", PAGE, Some(2));
    let on_disk = crate::store::load(&f.d.paths).unwrap();
    let mark = on_disk.board.ticket(f.ticket).unwrap().notes[0].artifact.clone().unwrap();
    assert_eq!(mark.intent, Some(mesimon_core::artifact::digest(&v2)), "the intent came first");
    // The crash: v2's body landed, its metadata did not.
    crate::store::save_note(&f.d.paths, "T-1", id, &v2).unwrap();
    reload(&mut f);
    f.hear(publish(PAGE, "Page", 3));
    let marked = f.marked();
    assert_eq!(marked.len(), 1, "{marked:?}");
    assert_eq!(marked[0].id, id);
    assert!(f.body(id).ends_with("Version 3\n"));
    assert_eq!(marked[0].artifact.as_ref().unwrap().intent, None, "finished");
}

/// The last daemon stopped after a turn's Stop and before that edge's
/// session save: the saved record still holds the witness on
/// `agy_touched`, its seat idle. The next start owes it and writes it.
#[test]
fn a_witness_saved_before_the_stop_is_owed_at_the_next_start() {
    let mut f = fixture();
    let (home, dir) = agy_seat(&mut f);
    std::fs::write(dir.join("walkthrough.md"), "# Walkthrough\n").unwrap();
    let rec = &mut f.d.board.sessions[0];
    rec.agy_conversation_id = Some(LEAD.into());
    rec.agy_touched.push(mesimon_core::board::AgyTouched {
        lead: LEAD.into(),
        name: "walkthrough.md".into(),
        witness: 1,
        attempts: 0,
        rev: crate::agents::agy::artifacts::witnessed_revision(
            dir.parent().unwrap(),
            LEAD,
            "walkthrough.md",
        ),
    });
    rec.agy_witness = 1;
    crate::store::save_sessions(&f.d.paths, &f.d.board).unwrap();
    let saved = crate::store::load(&f.d.paths).unwrap();
    f.d.board.sessions = saved.board.sessions;
    assert_eq!(f.d.board.sessions[0].agy_touched.len(), 1, "read back from the file");
    crate::agents::agy::with_test_home(home.path(), || f.d.resume_agy_artifact_reads());
    assert!(f.d.board.sessions[0].agy_touched.is_empty());
    let (id, read) = answer(&f);
    crate::agents::agy::with_test_home(home.path(), || f.d.agy_artifacts_read(id, read));
    assert_eq!(f.marked().len(), 1);
    assert!(pending(&f).is_empty());
}

/// An agy hook frame from the fixture's seat.
fn agy_frame(sid: uuid::Uuid, event: &str, payload: serde_json::Value) -> HookFrame {
    HookFrame {
        session: sid.to_string(),
        event: event.into(),
        reason: None,
        pane: None,
        road: Road::Hooks,
        payload,
    }
}

fn agy_write(sid: uuid::Uuid, dir: &std::path::Path, name: &str, public: bool) -> HookFrame {
    agy_frame(
        sid,
        crate::agents::agy::POST_TOOL_USE,
        serde_json::json!({
            "conversationId": LEAD,
            "artifactDirectoryPath": dir,
            "toolCall": { "id": "w", "name": "write_file", "args": {
                "Path": dir.join(name),
                "ArtifactMetadata": { "UserFacing": public, "RequestFeedback": false }
            }}
        }),
    )
}

fn agy_stop(sid: uuid::Uuid, lead: &str) -> HookFrame {
    agy_frame(
        sid,
        crate::agents::agy::STOP,
        serde_json::json!({
            "conversationId": lead, "terminationReason": "NO_TOOL_CALL", "fullyIdle": true
        }),
    )
}

/// Through the hook road: a read out for one write comes back after the
/// file's next public write was witnessed. It writes nothing; the next
/// write's own read, at its Stop, writes that write's text.
#[test]
fn a_read_out_when_the_next_write_lands_publishes_only_the_next() {
    let mut f = fixture();
    let (home, dir) = agy_seat(&mut f);
    f.d.board.sessions[0].agy_conversation_id = Some(LEAD.into());
    let dir = dir.canonicalize().unwrap();
    let hook = |f: &mut Fixture, frame| {
        crate::agents::agy::with_test_home(home.path(), || f.d.on_hook(frame))
    };
    std::fs::write(dir.join("w.md"), "# First words\n").unwrap();
    let frame = agy_write(f.sid, &dir, "w.md", true);
    hook(&mut f, frame);
    let frame = agy_stop(f.sid, LEAD);
    hook(&mut f, frame);
    let (id, read) = answer(&f);
    std::fs::write(dir.join("w.md"), "# Second words\n").unwrap();
    let frame = agy_write(f.sid, &dir, "w.md", true);
    hook(&mut f, frame);
    crate::agents::agy::with_test_home(home.path(), || f.d.agy_artifacts_read(id, read));
    assert!(f.marked().is_empty(), "the first read is no one's now");
    let frame = agy_stop(f.sid, LEAD);
    hook(&mut f, frame);
    let (id, read) = answer(&f);
    crate::agents::agy::with_test_home(home.path(), || f.d.agy_artifacts_read(id, read));
    let notes = f.marked();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].name, "Second words");
}

/// Through the hook road: the file is overwritten by a private write whose
/// hook has not come when the public write's read runs. The read finds
/// other bytes and publishes nothing; the private write's hook withdraws it.
#[test]
fn a_private_overwrite_before_its_hook_publishes_nothing() {
    let mut f = fixture();
    let (home, dir) = agy_seat(&mut f);
    f.d.board.sessions[0].agy_conversation_id = Some(LEAD.into());
    let dir = dir.canonicalize().unwrap();
    let hook = |f: &mut Fixture, frame| {
        crate::agents::agy::with_test_home(home.path(), || f.d.on_hook(frame))
    };
    std::fs::write(dir.join("w.md"), "# Public words\n").unwrap();
    let frame = agy_write(f.sid, &dir, "w.md", true);
    hook(&mut f, frame);
    std::fs::write(dir.join("w.md"), "# Private, and longer, words\n").unwrap();
    let frame = agy_stop(f.sid, LEAD);
    hook(&mut f, frame);
    let (id, read) = answer(&f);
    assert_eq!(read[0].1, crate::agents::agy::AgyRead::Retry, "other bytes than the witness's");
    crate::agents::agy::with_test_home(home.path(), || f.d.agy_artifacts_read(id, read));
    assert!(f.marked().is_empty());
    let frame = agy_write(f.sid, &dir, "w.md", false);
    hook(&mut f, frame);
    assert!(pending(&f).is_empty(), "withdrawn");
    assert!(f.marked().is_empty());
}

/// A read that could not finish is tried again at the lead conversation's
/// Stop alone: a child conversation's Stop, or fresh work arriving, spends
/// none of its attempts.
#[test]
fn a_failed_read_is_retried_at_the_leads_stop_alone() {
    let mut f = fixture();
    let (home, dir) = agy_seat(&mut f);
    f.d.board.sessions[0].agy_conversation_id = Some(LEAD.into());
    std::fs::write(dir.join("old.md"), "# Old\n").unwrap();
    std::fs::write(dir.join("new.md"), "# New\n").unwrap();
    owe(&mut f, &dir, "old.md", 1);
    f.d.board.sessions[0].agy_pending[0].attempts = 1;
    let hook = |f: &mut Fixture, frame| {
        crate::agents::agy::with_test_home(home.path(), || f.d.on_hook(frame))
    };
    let frame = agy_stop(f.sid, "0b5e6f1a-2c3d-4e5f-8a9b-0c1d2e3f4a5b");
    hook(&mut f, frame);
    assert!(!f.d.agy_reads.contains(&f.sid), "a child's Stop retries nothing");
    owe(&mut f, &dir, "new.md", 2);
    crate::agents::agy::with_test_home(home.path(), || f.d.read_agy_artifacts(f.sid, false));
    let (id, read) = answer(&f);
    let names: Vec<&str> = read.iter().map(|(e, _)| e.name.as_str()).collect();
    assert_eq!(names, vec!["new.md"]);
    crate::agents::agy::with_test_home(home.path(), || f.d.agy_artifacts_read(id, read));
    assert_eq!(pending(&f), vec![("old.md".into(), 1)]);
    assert_eq!(f.d.board.sessions[0].agy_pending[0].attempts, 1, "no attempt spent");
    let frame = agy_stop(f.sid, LEAD);
    hook(&mut f, frame);
    let (id, read) = answer(&f);
    let names: Vec<&str> = read.iter().map(|(e, _)| e.name.as_str()).collect();
    assert_eq!(names, vec!["old.md"]);
    crate::agents::agy::with_test_home(home.path(), || f.d.agy_artifacts_read(id, read));
    assert!(pending(&f).is_empty());
    assert_eq!(f.marked().len(), 2);
}

/// A note whose body cannot be read for now might be the board's: a
/// publish decides nothing on it and makes no second note beside it.
#[test]
fn an_unreadable_candidate_makes_no_second_note() {
    let mut f = fixture();
    f.hear(publish(PAGE, "Page", 1));
    let id = f.marked()[0].id;
    let file = f.d.paths.board_dir.join(format!("board/tickets/T-1/notes/{id}.md"));
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
    f.hear(publish(PAGE, "Page", 2));
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(f.notes().len(), 1, "no second note id");
    assert_eq!(f.marked()[0].rev, 1);
    f.hear(publish(PAGE, "Page", 2));
    assert_eq!(f.marked().len(), 1);
    assert_eq!((f.marked()[0].id, f.marked()[0].rev), (id, 2));
}

/// A handover while the seat works keeps its turn's witnesses for that
/// turn's own Stop: nothing is published at the start, and a private
/// rewrite before the Stop still withdraws the file.
#[test]
fn a_handover_mid_turn_publishes_nothing_before_the_stop() {
    let mut f = fixture();
    let (home, dir) = agy_seat(&mut f);
    let dir = dir.canonicalize().unwrap();
    std::fs::write(dir.join("w.md"), "# Draft words\n").unwrap();
    let rec = &mut f.d.board.sessions[0];
    rec.agy_conversation_id = Some(LEAD.into());
    rec.set_state(SessionState::Running);
    rec.agy_touched.push(mesimon_core::board::AgyTouched {
        lead: LEAD.into(),
        name: "w.md".into(),
        witness: 1,
        attempts: 0,
        rev: crate::agents::agy::artifacts::witnessed_revision(dir.parent().unwrap(), LEAD, "w.md"),
    });
    rec.agy_witness = 1;
    crate::store::save_sessions(&f.d.paths, &f.d.board).unwrap();
    f.d.board.sessions = crate::store::load(&f.d.paths).unwrap().board.sessions;
    crate::agents::agy::with_test_home(home.path(), || f.d.resume_agy_artifact_reads());
    assert_eq!(f.d.board.sessions[0].agy_touched.len(), 1, "kept for the turn's Stop");
    assert!(pending(&f).is_empty() && !f.d.agy_reads.contains(&f.sid), "nothing read at start");
    let hook = |f: &mut Fixture, frame| {
        crate::agents::agy::with_test_home(home.path(), || f.d.on_hook(frame))
    };
    std::fs::write(dir.join("w.md"), "# Private words\n").unwrap();
    let frame = agy_write(f.sid, &dir, "w.md", false);
    hook(&mut f, frame);
    assert!(f.d.board.sessions[0].agy_touched.is_empty(), "withdrawn before the Stop");
    let frame = agy_stop(f.sid, LEAD);
    hook(&mut f, frame);
    assert!(pending(&f).is_empty() && !f.d.agy_reads.contains(&f.sid));
    assert!(f.marked().is_empty(), "nothing published");
}
