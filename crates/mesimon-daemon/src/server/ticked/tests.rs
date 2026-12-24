//! `on_ticked` on the daemon's own bed: the template board, whose REVIEW
//! sends to DONE, the one done column.

use super::super::queued_person_push_tests::{daemon, worker_ticket};
use super::*;
use mesimon_core::board::{SessionKind, SessionState, StopReason};

const AUTO: &str = "automove";

thread_local! {
    /// The bed's own channel: the index worker's answers arrive here.
    static RX: std::cell::RefCell<Option<std::sync::mpsc::Receiver<Msg>>> =
        const { std::cell::RefCell::new(None) };
}

fn bed(dir: &std::path::Path) -> Daemon {
    let (d, _, rx) = daemon(dir);
    RX.with(|slot| *slot.borrow_mut() = Some(rx));
    d
}

/// Every note written so far is in the reverse index.
fn settle(d: &mut Daemon) {
    RX.with(|slot| d.settle_subtasks(slot.borrow().as_ref().expect("a bed")));
}

fn add(d: &mut Daemon, key: &str, column: &str) -> Ulid {
    let id = Ulid::new();
    let mut t = worker_ticket(id, column, "a");
    t.short_key = key.into();
    d.board.tickets.push(t);
    id
}

fn write(d: &mut Daemon, story: Ulid, note: Option<Ulid>, text: &str) -> Ulid {
    match d.write_note(story, note, text.into(), None, &Principal::Local) {
        Response::NoteWritten { note: Some(note) } => note,
        other => panic!("{other:?}"),
    }
}

/// A story in REVIEW whose summary is `rows`, written before the rule could
/// see an edge in it: every test starts from a story that is not complete.
fn story(d: &mut Daemon, key: &str, rows: &str) -> Ulid {
    let id = add(d, key, "REVIEW");
    write(d, id, None, &format!("## Summary\n{rows}"));
    d.ticked_turn(false);
    settle(d);
    id
}

fn place(d: &mut Daemon, id: Ulid, column: &str) {
    d.place_ticket(id, column, Position::Top, &Principal::Local, None, "test").unwrap();
}

fn rule_place(d: &mut Daemon, id: Ulid, column: &str) {
    let by = Principal::Automation { rule: AUTO.into() };
    d.place_ticket(id, column, Position::Top, &by, None, AUTO).unwrap();
}

fn at(d: &Daemon, id: Ulid) -> &str {
    &d.board.ticket(id).unwrap().column
}

/// The feed's `on_ticked` decisions for `id`, in order.
fn decisions(d: &mut Daemon, id: Ulid) -> Vec<String> {
    d.feed.flush().unwrap();
    let feed = std::fs::read_to_string(d.paths.state_dir.join("activity.jsonl")).unwrap();
    feed.lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v["kind"] == "movement_decision" && v["ticket"] == id.to_string())
        .filter_map(|v| v["outcome"].as_str().map(str::to_string))
        .collect()
}

fn working(d: &mut Daemon, ticket: Ulid) {
    d.board.sessions[0].ticket = ticket;
    d.board.sessions[0].set_state(SessionState::Running);
}

fn rest(d: &mut Daemon, state: SessionState) {
    d.board.sessions[0].set_state(state);
}

fn raise(d: &mut Daemon, ticket: Ulid) {
    d.board.ticket_mut(ticket).unwrap().raised = Some(mesimon_core::board::Raised {
        at: "@1".into(),
        by: "agent:x".into(),
        reason: "look".into(),
        for_crown: false,
    });
}

#[test]
fn the_last_box_ticked_moves_a_quiet_ticket_and_no_boxes_never_do() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    let bare = add(&mut d, "T-1", "REVIEW");
    let note = write(&mut d, bare, None, "## Summary\nwords, and no box");
    d.ticked_turn(false);
    assert_eq!(at(&d, bare), "REVIEW", "no boxes is never complete");
    write(&mut d, bare, Some(note), "## Summary\n- [ ] a\n- [x] b");
    d.ticked_turn(false);
    assert_eq!(at(&d, bare), "REVIEW", "one box open");
    // The bytes on disk are the new ones by the time the index hears: the
    // edge is seen only because complete was read before the save.
    write(&mut d, bare, Some(note), "## Summary\n- [x] a\n- [x] b");
    assert_eq!(at(&d, bare), "REVIEW", "the write queues, the writer's loop moves");
    d.ticked_turn(false);
    assert_eq!(at(&d, bare), "DONE");
    assert_eq!(decisions(&mut d, bare), ["moved"]);
    // A box added whole and ticked is the same edge on a ticket with none.
    let fresh = add(&mut d, "T-2", "REVIEW");
    write(&mut d, fresh, None, "## Summary\n- [x] done at birth");
    d.ticked_turn(false);
    assert_eq!(at(&d, fresh), "DONE");
}

#[test]
fn a_ticket_that_arrives_complete_stays_and_so_does_one_put_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    // An agent ticks its own boxes in its turn, in IN PROGRESS, and the
    // turn's end brings the card to REVIEW: its claim waits for a person.
    let own = add(&mut d, "T-1", "IN PROGRESS");
    write(&mut d, own, None, "## Summary\n- [x] a");
    d.ticked_turn(false);
    rule_place(&mut d, own, "REVIEW");
    d.ticked_turn(false);
    d.ticked_turn(false);
    assert_eq!(at(&d, own), "REVIEW");
    // A note that changes no box is no edge either.
    write(&mut d, own, None, "a second note");
    d.ticked_turn(false);
    assert_eq!(at(&d, own), "REVIEW");
    // Moved by the rule, then put back by hand: it stays.
    let s = story(&mut d, "T-2", "- [ ] a");
    let note = d.board.ticket(s).unwrap().notes[0].id;
    write(&mut d, s, Some(note), "## Summary\n- [x] a");
    d.ticked_turn(false);
    assert_eq!(at(&d, s), "DONE");
    place(&mut d, s, "REVIEW");
    d.ticked_turn(false);
    assert_eq!(at(&d, s), "REVIEW");
    assert!(decisions(&mut d, own).is_empty(), "nothing was judged");
}

#[test]
fn a_sub_task_becoming_done_moves_the_story_that_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    let (a, b) = (add(&mut d, "T-2", "REVIEW"), add(&mut d, "T-3", "REVIEW"));
    let s = story(&mut d, "T-1", "- [ ] T-2\n- [x] T-3\n- [x] by hand");
    place(&mut d, a, "DONE");
    d.ticked_turn(false);
    assert_eq!(at(&d, s), "REVIEW", "T-3's mark is not its state: it is still open");
    // An archive from a column that is not done is done to the story.
    assert!(d.archive_one(b, now_iso(), "test".into()));
    assert_eq!(at(&d, s), "REVIEW", "the archive queues");
    d.ticked_turn(false);
    assert_eq!(at(&d, s), "DONE");
    assert_eq!(decisions(&mut d, s), ["moved"]);
}

/// The review's first false edge: a child already done says nothing new
/// when it is archived from its done column, or moved between two.
#[test]
fn a_child_done_before_is_no_edge_when_archived_or_moved_on() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    d.board.column_mut("TODO").unwrap().settings.requires_merge = true;
    let (a, b) = (add(&mut d, "T-2", "REVIEW"), add(&mut d, "T-3", "REVIEW"));
    let s = story(&mut d, "T-1", "- [ ] T-2\n- [ ] T-3");
    place(&mut d, a, "DONE");
    place(&mut d, b, "DONE");
    d.ticked_turn(false);
    assert_eq!(at(&d, s), "DONE");
    // The person drags the story back, then tidies the done column.
    place(&mut d, s, "REVIEW");
    d.ticked_turn(false);
    place(&mut d, a, "TODO");
    d.ticked_turn(false);
    assert_eq!(at(&d, s), "REVIEW", "done to done is no edge");
    assert!(d.archive_one(b, now_iso(), "test".into()));
    d.ticked_turn(false);
    assert_eq!(at(&d, s), "REVIEW", "X on a done column moves nothing");
    assert_eq!(decisions(&mut d, s), ["moved"], "judged once, at the real edge");
}

#[test]
fn an_archived_story_and_the_crown_are_never_moved() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    let (a, b) = (add(&mut d, "T-2", "REVIEW"), add(&mut d, "T-3", "REVIEW"));
    let gone = story(&mut d, "T-1", "- [ ] T-2");
    let crown = story(&mut d, "T-4", "- [ ] T-3");
    assert!(d.archive_one(gone, now_iso(), "test".into()));
    d.board.crown = Some(crown);
    place(&mut d, a, "DONE");
    place(&mut d, b, "DONE");
    d.ticked_turn(false);
    assert_eq!(at(&d, gone), "REVIEW");
    assert!(d.board.ticket(gone).unwrap().is_archived());
    assert!(decisions(&mut d, gone).is_empty(), "an archived story is skipped in silence");
    assert_eq!(at(&d, crown), "REVIEW");
    assert_eq!(decisions(&mut d, crown), ["crowned"]);
}

/// A sub-task that lands on the message after the story's note was written
/// finds it, with the index worker's answer still out; and a key the story
/// spells provisionally is found once indexed.
#[test]
fn a_story_written_a_moment_ago_and_a_promoted_key_are_found() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    let (a, b) = (add(&mut d, "T-2", "REVIEW"), add(&mut d, "T-3", "REVIEW"));
    let fresh = add(&mut d, "T-1", "REVIEW");
    write(&mut d, fresh, None, "## Summary\n- [ ] T-2");
    d.ticked_turn(false);
    assert!(d.subtasks.stories_naming(&d.board, a).is_empty(), "its read is still out");
    place(&mut d, a, "DONE");
    d.ticked_turn(false);
    assert_eq!(at(&d, fresh), "DONE");
    let alias = mesimon_core::team::provisional_key(b);
    let promoted = story(&mut d, "T-4", &format!("- [ ] {alias}"));
    assert_eq!(d.subtasks.stories_naming(&d.board, b), [promoted].into(), "by its old key");
    place(&mut d, b, "DONE");
    d.ticked_turn(false);
    assert_eq!(at(&d, promoted), "DONE");
}

/// A row the index still lists and the note no longer holds makes no edge:
/// the story was complete without it.
#[test]
fn a_row_gone_from_the_note_makes_no_edge() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    let a = add(&mut d, "T-2", "REVIEW");
    let s = story(&mut d, "T-1", "- [ ] T-2");
    let note = d.board.ticket(s).unwrap().notes[0].id;
    store::save_note(&d.paths, "T-1", note, "## Summary\n- [x] by hand").unwrap();
    assert_eq!(d.subtasks.stories_naming(&d.board, a), [s].into(), "the index is behind");
    place(&mut d, a, "DONE");
    d.ticked_turn(false);
    assert_eq!(at(&d, s), "REVIEW");
    assert!(decisions(&mut d, s).is_empty());
}

#[test]
fn something_to_merge_is_no_move_and_no_hold() {
    use crate::worktree::{Binding, BindingStatus, RepoFlags};
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    let a = add(&mut d, "T-2", "REVIEW");
    let s = story(&mut d, "T-1", "- [ ] T-2");
    let path = d.paths.worktrees_root().join("s");
    let binding =
        Binding::new(path, "msmn/s".into(), "b0".into(), "b0".into(), BindingStatus::Attached);
    d.worktrees.insert(s, binding);
    place(&mut d, a, "DONE");
    d.ticked_turn(false);
    assert_eq!(decisions(&mut d, s), ["no move: merge state not read yet"]);
    let leg = |tip: &str, merged: bool| RepoFlags {
        base_oid: "b0".into(),
        tip: tip.into(),
        merged,
        ..Default::default()
    };
    // Each state an edge can find the branch in: the edge is made again by
    // the child leaving done and coming back.
    let again = |d: &mut Daemon, legs: Vec<RepoFlags>| {
        d.wt_repos.insert(s, legs);
        place(d, a, "REVIEW");
        place(d, a, "DONE");
        d.ticked_turn(false);
        decisions(d, s).pop().unwrap()
    };
    assert_eq!(again(&mut d, vec![leg("t1", false)]), "no move: something to merge");
    let unchecked = RepoFlags { unchecked: true, ..leg("t1", false) };
    assert_eq!(again(&mut d, vec![unchecked]), "no move: merge state not read yet");
    d.forge.sets.insert(
        s,
        vec![crate::server::arrival_tests::pr(7, mesimon_core::forge::PrState::Open, "t1", &[])],
    );
    assert_eq!(again(&mut d, vec![leg("t1", true)]), "no move: an open pull request");
    assert_eq!(at(&d, s), "REVIEW");
    assert!(d.ticked_held.is_empty(), "its merge moves it: the rule keeps nothing");
    // And the merge itself is no edge for this rule.
    d.forge.sets.clear();
    d.wt_repos.insert(s, vec![leg("t1", true)]);
    d.ticked_turn(false);
    assert_eq!(at(&d, s), "REVIEW");
}

/// A real worktree whose branch never left its cut has nothing to merge:
/// the rule's guard and the DONE door both pass it.
#[test]
fn an_untouched_worktree_has_nothing_to_merge() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    crate::testrepo::init(&d.paths.repo_root, "file", "base");
    let s = match d.create_ticket(
        &Principal::Local,
        "TODO".into(),
        "umbrella".into(),
        Some(WorkspaceStrategy::Worktree),
        None,
    ) {
        Response::Created { id } => id,
        other => panic!("{other:?}"),
    };
    let key = d.board.ticket(s).unwrap().short_key.clone();
    let root = d.paths.worktrees_root();
    let b =
        worktree::provision(&d.paths.repo_root, &root, s, &key, "umbrella", false, None).unwrap();
    d.wt_repos.insert(
        s,
        vec![worktree::RepoFlags {
            base_oid: b.base_oid.clone(),
            tip: b.base_oid.clone(),
            ..Default::default()
        }],
    );
    d.worktrees.insert(s, b);
    place(&mut d, s, "REVIEW");
    let note = write(&mut d, s, None, "## Summary\n- [ ] a");
    d.ticked_turn(false);
    write(&mut d, s, Some(note), "## Summary\n- [x] a");
    d.ticked_turn(false);
    let said = decisions(&mut d, s);
    assert_eq!(at(&d, s), "DONE", "{said:?}");
}

#[test]
fn an_agent_working_holds_the_edge_until_any_road_to_quiet() {
    type GoQuiet = fn(&mut Daemon);
    let quiet: [(&str, GoQuiet); 6] = [
        ("limit stop", |d| rest(d, SessionState::Throttled)),
        ("turn end", |d| rest(d, SessionState::Idle { stop_reason: StopReason::EndTurn })),
        ("interrupt", |d| rest(d, SessionState::Idle { stop_reason: StopReason::Interrupted })),
        ("watching", |d| rest(d, SessionState::Idle { stop_reason: StopReason::Monitoring })),
        ("park", |d| rest(d, SessionState::Sleeping)),
        ("kill", |d| d.board.sessions.clear()),
    ];
    for (road, go_quiet) in quiet {
        let dir = tempfile::tempdir().unwrap();
        let mut d = bed(dir.path());
        let a = add(&mut d, "T-2", "REVIEW");
        let s = story(&mut d, "T-1", "- [ ] T-2");
        working(&mut d, s);
        place(&mut d, a, "DONE");
        d.ticked_turn(false);
        assert_eq!(at(&d, s), "REVIEW", "{road}");
        assert_eq!(d.ticked_held.get(&s).map(String::as_str), Some("REVIEW"), "{road}");
        d.ticked_turn(false);
        assert_eq!(decisions(&mut d, s), ["held: agent working"], "{road}: said once");
        go_quiet(&mut d);
        d.ticked_turn(true);
        assert_eq!(at(&d, s), "REVIEW", "{road}: the tick releases nothing");
        d.ticked_turn(false);
        assert_eq!(at(&d, s), "DONE", "{road}");
        assert!(d.ticked_held.is_empty(), "{road}");
    }
}

/// Codex's side work ends with no state edge: the hold reads the board's
/// one word for working, so it ends with it.
#[test]
fn codex_side_work_clearing_ends_a_hold() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    let a = add(&mut d, "T-2", "REVIEW");
    let s = story(&mut d, "T-1", "- [ ] T-2");
    d.board.sessions[0].ticket = s;
    d.board.sessions[0].kind = SessionKind::Codex;
    d.board.sessions[0].codex_side_work = true;
    place(&mut d, a, "DONE");
    d.ticked_turn(false);
    assert_eq!(at(&d, s), "REVIEW");
    d.board.sessions[0].codex_side_work = false;
    d.ticked_turn(false);
    assert_eq!(at(&d, s), "DONE");
}

#[test]
fn a_hand_holds_the_edge_and_its_close_moves_the_card() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    let a = add(&mut d, "T-2", "REVIEW");
    let s = story(&mut d, "T-1", "- [ ] T-2");
    raise(&mut d, s);
    place(&mut d, a, "DONE");
    d.ticked_turn(false);
    assert_eq!(decisions(&mut d, s), ["held: hand open"]);
    // A close that wakes nobody: the next turn of the writer reads quiet.
    d.board.ticket_mut(s).unwrap().raised = None;
    d.ticked_turn(false);
    assert_eq!(at(&d, s), "DONE");
}

/// An answer wakes the agent: its turn takes the card out by the column's
/// own rule and back, and the hold is judged at the turn's end, where the
/// card then sits.
#[test]
fn a_hold_rides_the_agents_own_turn_and_is_judged_where_the_card_settles() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    let (a, b) = (add(&mut d, "T-2", "REVIEW"), add(&mut d, "T-4", "REVIEW"));
    let back = story(&mut d, "T-1", "- [ ] T-2");
    let away = story(&mut d, "T-3", "- [ ] T-4");
    for (s, child) in [(back, a), (away, b)] {
        working(&mut d, s);
        place(&mut d, child, "DONE");
        d.ticked_turn(false);
        rule_place(&mut d, s, "IN PROGRESS");
        d.ticked_turn(false);
        assert!(d.ticked_held.contains_key(&s), "a rule's move keeps the hold");
        if s == back {
            rule_place(&mut d, s, "REVIEW");
        }
        rest(&mut d, SessionState::Idle { stop_reason: StopReason::EndTurn });
        d.ticked_turn(false);
        assert!(!d.ticked_held.contains_key(&s));
    }
    assert_eq!(at(&d, back), "DONE");
    assert_eq!(at(&d, away), "IN PROGRESS", "settled elsewhere: the hold only ends");
    rule_place(&mut d, away, "REVIEW");
    d.ticked_turn(false);
    assert_eq!(at(&d, away), "REVIEW", "and arriving complete is no edge");
}

#[test]
fn a_hand_move_a_reopened_child_and_an_opened_box_each_end_a_hold() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    let held = |d: &mut Daemon, key: &str, child_key: &str| {
        let child = add(d, child_key, "REVIEW");
        let s = story(d, key, &format!("- [ ] {child_key}\n- [x] by hand"));
        working(d, s);
        place(d, child, "DONE");
        d.ticked_turn(false);
        assert!(d.ticked_held.contains_key(&s));
        (s, child)
    };
    // A person's placement is never overridden, back in the column or not.
    let (s, _) = held(&mut d, "T-1", "T-2");
    place(&mut d, s, "TODO");
    assert!(!d.ticked_held.contains_key(&s));
    place(&mut d, s, "REVIEW");
    // The child leaves done, comes back from the archive, or is deleted.
    let (s2, child) = held(&mut d, "T-3", "T-4");
    place(&mut d, child, "REVIEW");
    assert!(!d.ticked_held.contains_key(&s2), "a child out of done");
    let (s3, child) = held(&mut d, "T-5", "T-6");
    place(&mut d, child, "REVIEW");
    place(&mut d, child, "DONE");
    d.ticked_turn(false);
    assert!(d.ticked_held.contains_key(&s3));
    assert!(matches!(d.delete_ticket(child, true), Response::Ok));
    assert!(!d.ticked_held.contains_key(&s3), "a deleted child");
    // A note write that opens a box.
    let (s4, _) = held(&mut d, "T-7", "T-8");
    let note = d.board.ticket(s4).unwrap().notes[0].id;
    write(&mut d, s4, Some(note), "## Summary\n- [x] T-8\n- [ ] one more");
    assert!(!d.ticked_held.contains_key(&s4), "an opened box");
    rest(&mut d, SessionState::Sleeping);
    d.ticked_turn(false);
    for s in [s, s2, s3, s4] {
        assert_eq!(at(&d, s), "REVIEW");
    }
}

/// An archived child that returns to a column that is not done is an open
/// box again, and the hold of the story that names it ends.
#[test]
fn a_child_back_from_the_archive_ends_a_hold() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    let child = add(&mut d, "T-2", "REVIEW");
    let s = story(&mut d, "T-1", "- [ ] T-2");
    working(&mut d, s);
    assert!(d.archive_one(child, now_iso(), "test".into()));
    d.ticked_turn(false);
    assert!(d.ticked_held.contains_key(&s));
    d.unarchive(child, None, false).unwrap();
    assert!(!d.ticked_held.contains_key(&s));
}

/// With `REVIEW.on_merged = TODO` and `TODO.on_ticked = DONE`, a held
/// ticket a merge then moves is moved once: the hold names REVIEW, and
/// arriving complete in TODO is no edge.
#[test]
fn a_hold_and_another_rule_never_move_a_ticket_twice() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    d.board.column_mut("TODO").unwrap().settings.on_ticked = Some("DONE".into());
    let a = add(&mut d, "T-2", "REVIEW");
    let s = story(&mut d, "T-1", "- [ ] T-2");
    working(&mut d, s);
    place(&mut d, a, "DONE");
    d.ticked_turn(false);
    let by = Principal::Automation { rule: "on_merged".into() };
    d.place_ticket(s, "TODO", Position::Top, &by, None, "on_merged").unwrap();
    rest(&mut d, SessionState::Sleeping);
    d.ticked_turn(false);
    assert_eq!(at(&d, s), "TODO");
    assert!(d.ticked_held.is_empty());
}

#[test]
fn a_story_placed_in_done_moves_the_story_above_it_in_the_same_pass() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    let x = add(&mut d, "T-9", "REVIEW");
    let p1 = story(&mut d, "T-2", "- [ ] T-9");
    let p2 = story(&mut d, "T-3", "- [ ] T-9\n- [x] by hand");
    // A diamond: both parents wait on one child, and the top on both.
    let top = story(&mut d, "T-1", "- [ ] T-2\n- [ ] T-3");
    // Two stories that name each other never start.
    let m1 = add(&mut d, "T-5", "REVIEW");
    let m2 = story(&mut d, "T-6", "- [ ] T-5");
    write(&mut d, m1, None, "## Summary\n- [ ] T-6");
    place(&mut d, x, "DONE");
    assert_eq!(at(&d, p1), "REVIEW", "nothing moves inside the child's own move");
    // A drain already under way starts no second one.
    d.ticked_draining = true;
    d.ticked_turn(false);
    assert_eq!((at(&d, p1), d.ticked_queue.len()), ("REVIEW", 1));
    d.ticked_draining = false;
    d.ticked_turn(false);
    for s in [p1, p2, top] {
        assert_eq!(at(&d, s), "DONE");
        assert_eq!(decisions(&mut d, s), ["moved"], "each once");
    }
    assert!(d.ticked_queue.is_empty() && !d.ticked_draining);
    assert_eq!((at(&d, m1), at(&d, m2)), ("REVIEW", "REVIEW"));
}

#[test]
fn a_target_that_is_not_a_done_column_stops_the_cascade() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    d.board.column_mut("REVIEW").unwrap().settings.on_ticked = Some("TODO".into());
    let x = add(&mut d, "T-9", "REVIEW");
    let parent = story(&mut d, "T-2", "- [ ] T-9");
    let top = story(&mut d, "T-1", "- [ ] T-2");
    place(&mut d, x, "DONE");
    d.ticked_turn(false);
    assert_eq!((at(&d, parent), at(&d, top)), ("TODO", "REVIEW"));
}

/// The destination's doors are a hand move's: the same refusal, in the
/// feed, and the card stays with no hold.
#[test]
fn the_destinations_door_refuses_the_rule_in_a_hands_words() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    let tag = mesimon_core::board::TagRef { group: 1, name: "Verify".into() };
    d.board.column_mut("DONE").unwrap().settings.blocked_tags.push(tag.clone());
    let a = add(&mut d, "T-2", "REVIEW");
    let s = story(&mut d, "T-1", "- [ ] T-2");
    d.board.ticket_mut(s).unwrap().tags.push(tag);
    let by_hand =
        d.place_ticket(s, "DONE", Position::Top, &Principal::Local, None, "test").unwrap_err();
    place(&mut d, a, "DONE");
    d.ticked_turn(false);
    assert_eq!(at(&d, s), "REVIEW");
    assert_eq!(decisions(&mut d, s), [format!("refused: {by_hand}")]);
    assert!(d.ticked_held.is_empty());
}

/// `TODO.on_ticked = REVIEW` and `REVIEW.on_ticked = DONE`: a story both of
/// whose sub-tasks land in one pass is judged at each, and moves once. It
/// arrives in REVIEW complete, which is no edge.
#[test]
fn a_ticket_moves_at_most_once_in_a_pass() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    d.board.column_mut("TODO").unwrap().settings.on_ticked = Some("REVIEW".into());
    let x = add(&mut d, "T-9", "REVIEW");
    let _p1 = story(&mut d, "T-2", "- [ ] T-9");
    let _p2 = story(&mut d, "T-3", "- [ ] T-9");
    let top = add(&mut d, "T-1", "TODO");
    write(&mut d, top, None, "## Summary\n- [ ] T-2\n- [ ] T-3");
    d.ticked_turn(false);
    place(&mut d, x, "DONE");
    d.ticked_turn(false);
    assert_eq!(at(&d, top), "REVIEW");
    assert_eq!(decisions(&mut d, top), ["moved"]);
}

/// A snooze is not done, and a ticket back from a delete's undo is no
/// edge: the story that names it sits complete, and stays.
#[test]
fn a_snoozed_sub_task_is_open_and_a_restored_one_is_no_edge() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    let (a, b) = (add(&mut d, "T-2", "REVIEW"), add(&mut d, "T-4", "REVIEW"));
    let snoozed = story(&mut d, "T-1", "- [ ] T-2");
    let restored = story(&mut d, "T-3", "- [ ] T-4");
    assert!(matches!(d.snooze_ticket(a, now_secs() + 3600, false), Response::Ok));
    // The second story is held when its sub-task lands, and the sub-task
    // is then deleted and brought back.
    raise(&mut d, restored);
    place(&mut d, b, "DONE");
    d.ticked_turn(false);
    assert!(d.ticked_held.contains_key(&restored));
    assert!(matches!(d.delete_ticket(b, true), Response::Ok));
    d.board.ticket_mut(restored).unwrap().raised = None;
    assert!(matches!(d.restore_ticket(b), Response::Ok), "the undo");
    d.ticked_turn(false);
    assert_eq!(at(&d, b), "DONE");
    assert_eq!((at(&d, snoozed), at(&d, restored)), ("REVIEW", "REVIEW"));
    assert!(decisions(&mut d, snoozed).is_empty());
    assert_eq!(decisions(&mut d, restored), ["held: hand open"]);
}

/// Setting the rule moves nothing that already sits complete.
#[test]
fn the_rule_is_not_retroactive() {
    let dir = tempfile::tempdir().unwrap();
    let mut d = bed(dir.path());
    d.board.column_mut("REVIEW").unwrap().settings.on_ticked = None;
    let s = add(&mut d, "T-1", "REVIEW");
    write(&mut d, s, None, "## Summary\n- [x] a");
    d.ticked_turn(false);
    let mut settings = d.board.column("REVIEW").unwrap().settings.clone();
    settings.on_ticked = Some("DONE".into());
    d.board.set_column_settings("REVIEW", settings).unwrap();
    d.ticked_turn(false);
    assert_eq!(at(&d, s), "REVIEW");
}
