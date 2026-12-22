use super::*;
use crate::server::queued_person_push_tests::{daemon, worker_ticket};
use mesimon_team::crypto::DeviceKeys;
use ulid::Ulid;

fn add(d: &mut Daemon, key: &str) -> Ulid {
    let id = Ulid::new();
    let mut t = worker_ticket(id, "TODO", "a0");
    t.short_key = key.into();
    d.board.tickets.push(t);
    id
}

fn save(d: &mut Daemon, story: Ulid, note: Option<Ulid>, text: &str) -> Ulid {
    match d.write_note(story, note, text.into(), None, &Principal::Local) {
        Response::NoteWritten { note: Some(id) } => id,
        other => panic!("{other:?}"),
    }
}

fn phone() -> Principal {
    Principal::Paired { device: "phone".into(), grant: "grant".into() }
}

fn rows(d: &Daemon, by: &Principal, story: Ulid) -> Vec<api::SubtaskRow> {
    let Reply::Notes { subtasks, .. } = d.control_notes(by, &story.to_string()) else { panic!() };
    subtasks
}

fn stamp(d: &Daemon, by: &Principal, story: Ulid) -> String {
    let (Reply::Board { tickets, .. }, _) = d.control_board_for(by) else { panic!() };
    tickets.into_iter().find(|t| t.id == story.to_string()).unwrap().noted
}

#[test]
fn only_saved_lines_authorize_answers_and_late_reads_cannot_revive_them() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, _, rx) = daemon(dir.path());
    let story = add(&mut d, "T-1");
    let child = add(&mut d, "T-2");
    let note = save(&mut d, story, None, "# Summary\n- [x] T-2\n- [ ] T-1\n- [ ] T-2: title");
    let other = save(&mut d, story, None, "# More\n- [ ] T-2\n# Summary\n- [ ] T-2");
    let before = d.control_notes(&phone(), &story.to_string());
    assert!(serde_json::to_value(&before).unwrap().get("subtasks").is_none());
    assert!(rows(&d, &phone(), story).is_empty());
    d.settle_subtasks(&rx);
    let answers = rows(&d, &phone(), story);
    assert_eq!(answers.len(), 3);
    assert_eq!(answers[0].note, note.to_string());
    assert_eq!((answers[0].rev, answers[0].line, answers[0].done), (1, 1, Some(false)));
    assert_eq!(answers[1].state, api::SubtaskState::ThisTicket);
    assert_eq!(answers[1].done, Some(false));
    assert_eq!((answers[2].note.clone(), answers[2].line), (other.to_string(), 3));
    save(&mut d, story, Some(note), "# Summary\n- [ ] T-99");
    save(&mut d, story, Some(note), "# Summary\n- [ ] T-2: title");
    assert_eq!(rows(&d, &phone(), story), answers[2..]);
    d.settle_subtasks(&rx);
    assert_eq!(rows(&d, &phone(), story), answers[2..]);
    save(&mut d, story, Some(other), "# Summary\n- [ ] T-99");
    d.settle_subtasks(&rx);
    let mut stale = before;
    d.attach_subtasks(&phone(), &mut stale);
    assert!(matches!(stale, Reply::Notes { subtasks, .. } if subtasks.is_empty()));
    assert_eq!(rows(&d, &phone(), story)[0].key, "T-99");
    assert!(matches!(
        d.control_notes(&Principal::Peer { board: "other".into() }, &story.to_string()),
        Reply::Revoked
    ));
    assert!(matches!(d.archive_ticket(child, &Principal::Local), Response::Ok));
    assert!(matches!(d.control_notes(&phone(), &child.to_string()), Reply::Rejected { .. }));
}

#[test]
fn copied_story_indexes_only_its_own_notes_and_drops_newly_attributed_helper_rows() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, _, rx) = daemon(dir.path());
    let story = add(&mut d, "T-1");
    add(&mut d, "T-2");
    let other = add(&mut d, "T-3");
    d.board.next_key = 3;
    d.board.ticket_mut(story).unwrap().order = "b0".into();
    save(&mut d, story, None, "# Summary\n- [ ] T-2");
    let body = "# Summary\n- [ ] T-3";
    let note = save(&mut d, story, None, body);
    d.settle_subtasks(&rx);
    assert_eq!(rows(&d, &phone(), story).len(), 2);
    // A peer can supply missing helper provenance on a later save.
    let t = d.board.ticket_mut(story).unwrap();
    t.notes.iter_mut().find(|n| n.id == note).unwrap().helper = Some("Review".into());
    d.subtasks.saved(t, note, body);
    let response = d.duplicate_ticket(&Principal::Local, story);
    let Response::Created { id } = response else { panic!("{response:?}") };
    d.settle_subtasks(&rx);
    for parent in [story, id] {
        assert_eq!(d.open_boxes(parent), 1);
        let answers = rows(&d, &phone(), parent);
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].key, "T-2");
    }
    let before = [story, id].map(|p| stamp(&d, &phone(), p));
    d.board.ticket_mut(other).unwrap().title = "Helper only".into();
    assert_eq!([story, id].map(|p| stamp(&d, &phone(), p)), before);
}

#[test]
fn hidden_and_missing_have_identical_answers_and_stamps_even_after_an_owner_read() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, _, rx) = daemon(dir.path());
    let story = add(&mut d, "T-1");
    save(&mut d, story, None, "## Summary\n- [x] T-2");
    d.settle_subtasks(&rx);
    let member = Principal::Remote { member: "Dana".into() };
    let read =
        |d: &Daemon| serde_json::to_value(d.control_notes(&member, &story.to_string())).unwrap();
    let missing = read(&d);
    let absent = stamp(&d, &member, story);
    let child = add(&mut d, "T-2");
    d.board.ticket_mut(child).unwrap().title = "hidden title".into();
    let private = save(&mut d, child, None, "private child note");
    assert_eq!(rows(&d, &member, story)[0].title.as_deref(), Some("hidden title"));
    assert!(matches!(d.archive_ticket(child, &Principal::Local), Response::Ok));
    let owner = rows(&d, &phone(), story);
    assert_eq!(owner[0].title.as_deref(), Some("hidden title"));
    assert_eq!(owner[0].done, Some(true));
    assert!(owner[0].archived);
    assert!(matches!(
        d.control_note(&phone(), &child.to_string(), &private.to_string()),
        Reply::Rejected { .. }
    ));
    assert_ne!(stamp(&d, &phone(), story), absent);
    assert_eq!(read(&d), missing);
    assert_eq!(stamp(&d, &member, story), absent);
    assert_eq!(missing["subtasks"][0]["state"], "unavailable");
    for field in ["title", "done", "archived", "total"] {
        assert!(missing["subtasks"][0].get(field).is_none());
    }
    assert!(!serde_json::to_string(d.board.ticket(story).unwrap())
        .unwrap()
        .contains("hidden title"));
}

#[test]
fn both_stories_refresh_live_and_on_the_shelf_without_a_note_edit() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, _, rx) = daemon(dir.path());
    let stories = [add(&mut d, "T-1"), add(&mut d, "T-2")];
    let child = add(&mut d, "T-3");
    let manual = add(&mut d, "T-4");
    save(&mut d, manual, None, "# Summary\n- [ ] Approve T-3");
    for story in stories {
        save(&mut d, story, None, "# Summary\n- [ ] T-3");
    }
    let grant = BoardId::random();
    let board = BoardId::random();
    let host = DeviceKeys::generate();
    let public = host.public();
    let browser = DeviceKeys::generate();
    d.control.stored = Some(
        serde_json::from_value(serde_json::json!({
            "schema":1, "board":board, "host":host.id(), "grants":[
                {"id":grant,"device":browser.id(),"public":browser.public(),"name":"phone"}
            ]
        }))
        .unwrap(),
    );
    d.control.keys = Some(host);
    let observe = |d: &mut Daemon| {
        let (build, _) = d.shelf_plan().unwrap();
        let (Reply::Board { tickets, .. }, _) = d.shelf_board_snapshot() else { panic!() };
        [stories[0], stories[1], manual].map(|id| {
            let live = stamp(d, &phone(), id);
            assert_eq!(tickets.iter().find(|t| t.id == id.to_string()).unwrap().noted, live);
            let key = build.items.iter().find(|i| i.name == format!("notes:{id}")).unwrap().key;
            (live, key)
        })
    };
    let mut previous = observe(&mut d);
    let mut check = |d: &mut Daemon, done: Option<bool>, archived: bool| {
        let current = observe(d);
        assert_eq!(current[2], previous[2], "plain mention");
        for (i, story) in stories.into_iter().enumerate() {
            assert_ne!(current[i].0, previous[i].0, "live {story}");
            assert_ne!(current[i].1, previous[i].1, "shelf {story}");
            let result = &rows(d, &phone(), story)[0];
            assert_eq!((result.done, result.archived, result.rev), (done, archived, 1));
        }
        previous = current;
    };
    d.control.shelf.dirty = false;
    d.settle_subtasks(&rx);
    assert!(d.control.shelf.dirty);
    check(&mut d, Some(false), false);
    d.board.ticket_mut(child).unwrap().column = "REVIEW".into();
    check(&mut d, Some(false), false);
    d.board.column_mut("REVIEW").unwrap().settings.requires_merge = true;
    check(&mut d, Some(true), false);
    for c in &mut d.board.columns {
        c.settings.requires_merge = false;
    }
    check(&mut d, Some(false), false);
    d.board.column_mut("REVIEW").unwrap().order = "z9".into();
    check(&mut d, Some(true), false);
    d.board.column_mut("DONE").unwrap().settings.requires_merge = true;
    check(&mut d, Some(false), false);
    let (stale, _) = d.shelf_plan().unwrap();
    d.board.ticket_mut(child).unwrap().title = "archived-canary".into();
    check(&mut d, Some(false), false);
    d.shelf_finish(stale, vec![]);
    assert!(d.control.shelf.outbox.is_empty());
    assert!(matches!(d.archive_ticket(child, &Principal::Local), Response::Ok));
    check(&mut d, Some(true), true);
    let (build, _) = d.shelf_plan().unwrap();
    for item in &build.items {
        assert!(!serde_json::to_string(&item.body).unwrap().contains("archived-canary"));
    }
    d.shelf_finish(build, vec![]);
    let mut seen = HashSet::new();
    for frame in d.control.shelf.outbox.drain(..) {
        let wire = serde_json::to_string(&frame).unwrap();
        assert!(wire.len() < control::MAX_BYTES && !wire.contains("archived-canary"));
        let Wire::Shelve { item: Some(envelope), .. } = serde_json::from_str(&wire).unwrap() else {
            panic!()
        };
        let value = control::open_shelf(board, grant, &envelope, &browser, &public).unwrap();
        if let Shelved::Notes { ticket, notes: Reply::Notes { subtasks, .. }, .. } =
            serde_json::from_value::<ShelfItem>(value).unwrap().held
        {
            if !subtasks.is_empty() {
                assert_eq!(subtasks[0].title.as_deref(), Some("archived-canary"));
                assert!(subtasks[0].archived && subtasks[0].done == Some(true));
                seen.insert(ticket);
            }
        }
    }
    assert_eq!(seen, stories.map(|id| id.to_string()).into());
    assert!(matches!(d.unarchive_ticket(child), Response::Ok));
    check(&mut d, Some(false), false);
    assert!(matches!(d.snooze_ticket(child, now_secs() + 3600, false), Response::Ok));
    check(&mut d, Some(false), false);
    assert!(matches!(d.unarchive_ticket(child), Response::Ok));
    check(&mut d, Some(false), false);
    assert!(matches!(d.delete_ticket(child, false), Response::Ok));
    check(&mut d, None, false);
    assert!(matches!(d.restore_ticket(child), Response::Ok));
    check(&mut d, Some(false), false);
}

#[test]
fn escaped_titles_fit_the_remaining_reply_budget_without_displacing_the_description() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, _, rx) = daemon(dir.path());
    let story = add(&mut d, "T-1");
    let child = add(&mut d, "T-2");
    d.board.ticket_mut(child).unwrap().title = format!("\u{202e}{}", "\"".repeat(2045));
    let text = format!("# Summary\n{}{}", "- [ ] T-2\n".repeat(10), "\\".repeat(19_800));
    save(&mut d, story, None, &text);
    d.settle_subtasks(&rx);
    let reply = d.control_notes(&phone(), &story.to_string());
    assert!(serde_json::to_vec(&reply).unwrap().len() <= 48 * 1024);
    let Reply::Notes { subtasks, description, .. } = reply else { panic!() };
    assert_eq!(description, Some(text));
    assert_eq!(subtasks.len(), 2);
    assert_eq!(subtasks[1].title, Some("\"".repeat(2045)));
}
