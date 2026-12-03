//! An agent's `move_ticket` into the column its ticket is already in
//! (T-1433): no `before` lands it at the top, as the tool says, and a
//! `before` naming itself or a neighbour keeps the order it names. The bed's
//! seat works T-2, in a TODO of T-1, T-2, T-3 (and T-4 where a test adds it).

use mesimon_core::command::{Command, Response};

use crate::movegate::Position;
use crate::server::crownask::ledger_tests::{bed, Bed};

/// The bed with TODO ordered as `keys` says, top first.
fn todo(name: &str, keys: &[&str]) -> Bed {
    let mut b = bed(name);
    for (i, key) in keys.iter().enumerate() {
        let id = b.d.board.ticket_by_key(key).map(|t| t.id).unwrap_or_else(|| {
            let mut t = b.d.board.ticket(b.worker).unwrap().clone();
            t.id = ulid::Ulid(100 + i as u128);
            t.short_key = key.to_string();
            b.d.board.tickets.push(t);
            ulid::Ulid(100 + i as u128)
        });
        b.d.board.ticket_mut(id).unwrap().order = format!("a{i}");
    }
    b
}

fn order(b: &Bed) -> Vec<String> {
    b.d.board.column_tickets("TODO").iter().map(|t| t.short_key.clone()).collect()
}

fn mv(b: &mut Bed, column: &str, before: Option<&str>) -> Response {
    b.d.handle_agent(
        b.seat,
        Command::AgentMoveTicket {
            to_column: column.into(),
            idempotency_key: None,
            key: None,
            before: before.map(str::to_string),
            seen: None,
        },
    )
}

fn moved(r: Response) {
    match r {
        Response::AgentMoved { column, replayed, .. } => {
            assert_eq!(column, "TODO");
            assert!(!replayed);
        }
        other => panic!("the move: {other:?}"),
    }
}

#[test]
fn no_before_lifts_the_middle_ticket_to_the_top() {
    let mut b = todo("mid", &["T-1", "T-2", "T-3"]);
    moved(mv(&mut b, "TODO", None));
    assert_eq!(order(&b), ["T-2", "T-1", "T-3"]);
}

#[test]
fn no_before_lifts_the_last_ticket_to_the_top() {
    let mut b = todo("last", &["T-1", "T-3", "T-4", "T-2"]);
    moved(mv(&mut b, "TODO", None));
    assert_eq!(order(&b), ["T-2", "T-1", "T-3", "T-4"]);
}

#[test]
fn a_ticket_already_on_top_keeps_its_order() {
    let mut b = todo("top", &["T-2", "T-1", "T-3"]);
    let before = b.d.board.ticket(b.worker).unwrap().order.clone();
    moved(mv(&mut b, "TODO", None));
    assert_eq!(order(&b), ["T-2", "T-1", "T-3"]);
    assert_eq!(b.d.board.ticket(b.worker).unwrap().order, before, "no fresh index for no change");
}

#[test]
fn before_naming_itself_keeps_it_where_it_is() {
    for keys in [["T-1", "T-2", "T-3"], ["T-1", "T-3", "T-2"], ["T-2", "T-1", "T-3"]] {
        let mut b = todo("itself", &keys);
        moved(mv(&mut b, "TODO", Some("T-2")));
        assert_eq!(order(&b), keys, "it was dropped from {keys:?}");
    }
}

#[test]
fn before_a_neighbour_lands_above_it() {
    // Above the ticket right below it: already there.
    let mut b = todo("below", &["T-1", "T-2", "T-3"]);
    let before = b.d.board.ticket(b.worker).unwrap().order.clone();
    moved(mv(&mut b, "TODO", Some("T-3")));
    assert_eq!(order(&b), ["T-1", "T-2", "T-3"]);
    assert_eq!(b.d.board.ticket(b.worker).unwrap().order, before);
    // Above the ticket right above it: one up.
    let mut b = todo("above", &["T-1", "T-3", "T-2"]);
    moved(mv(&mut b, "TODO", Some("T-3")));
    assert_eq!(order(&b), ["T-1", "T-2", "T-3"]);
    // Above the first, from the foot.
    let mut b = todo("first", &["T-1", "T-3", "T-2"]);
    moved(mv(&mut b, "TODO", Some("T-1")));
    assert_eq!(order(&b), ["T-2", "T-1", "T-3"]);
}

#[test]
fn before_a_ticket_outside_the_destination_is_refused() {
    let mut b = todo("outside", &["T-1", "T-2", "T-3"]);
    b.d.board.ticket_mut(ulid::Ulid(3)).unwrap().column = "REVIEW".into();
    match mv(&mut b, "TODO", Some("T-3")) {
        Response::Err { message } => {
            assert!(message.contains("T-3 is not in TODO"), "{message}")
        }
        other => panic!("a before outside the column: {other:?}"),
    }
    assert_eq!(order(&b), ["T-1", "T-2"], "nothing moved");
    // Into another column, naming itself is not a ticket there either.
    match mv(&mut b, "REVIEW", Some("T-2")) {
        Response::Err { message } => assert!(message.contains("T-2 is not in REVIEW"), "{message}"),
        other => panic!("before itself across columns: {other:?}"),
    }
    assert_eq!(b.d.board.ticket(b.worker).unwrap().column, "TODO");
}

#[test]
fn across_columns_no_before_still_lands_at_the_top() {
    let mut b = todo("across", &["T-1", "T-2", "T-3"]);
    b.d.board.ticket_mut(ulid::Ulid(1)).unwrap().column = "REVIEW".into();
    b.d.board.ticket_mut(ulid::Ulid(3)).unwrap().column = "REVIEW".into();
    match mv(&mut b, "REVIEW", None) {
        Response::AgentMoved { column, .. } => assert_eq!(column, "REVIEW"),
        other => panic!("the move: {other:?}"),
    }
    let keys: Vec<_> =
        b.d.board.column_tickets("REVIEW").iter().map(|t| t.short_key.clone()).collect();
    assert_eq!(keys, ["T-2", "T-1", "T-3"]);
}

/// The person's and the automatic movers' roads are not this fault: an
/// automatic `Top` into its own column is no event and no reorder, and a
/// person's same-column move with no `before` is the drop at the foot.
#[test]
fn the_other_movers_keep_what_they_did() {
    let mut b = todo("others", &["T-1", "T-2", "T-3"]);
    let by = mesimon_core::Principal::Local;
    b.d.place_ticket(b.worker, "TODO", Position::Top, &by, None, "automove").unwrap();
    assert_eq!(order(&b), ["T-1", "T-2", "T-3"], "an automatic top in place moves nothing");
    b.d.place_ticket(b.worker, "TODO", Position::Before(None), &by, None, "move_ticket").unwrap();
    assert_eq!(order(&b), ["T-1", "T-3", "T-2"], "a person's drop at the foot");
}

#[test]
fn destination_tag_refuses_a_manual_move_until_cleared_or_replaced() {
    use mesimon_core::board::TagRef;
    for replacement in [None, Some("Verified")] {
        let mut b = todo("tag-gate", &["T-1", "T-2", "T-3"]);
        let blocking = TagRef { group: 1, name: "Manual verification".into() };
        b.d.board.register_tag(1, &blocking.name).unwrap();
        b.d.board.register_tag(1, "Verified").unwrap();
        let mut settings = b.d.board.column("REVIEW").unwrap().settings.clone();
        settings.blocked_tags.push(blocking.clone());
        assert!(matches!(b.d.set_column_settings("REVIEW", settings), Response::Ok));
        assert!(matches!(b.d.set_tag(b.worker, 1, Some(blocking.name.clone())), Response::Ok));
        assert!(!b.d.agent_candidate_columns(b.worker).iter().any(|c| c == "REVIEW"));
        let refused = b.d.move_ticket(b.worker, "REVIEW".into(), None);
        assert!(
            matches!(refused, Response::Err { message } if message.contains("REVIEW") && message.contains(&blocking.name))
        );
        assert_eq!(order(&b), ["T-1", "T-2", "T-3"]);
        assert!(matches!(mv(&mut b, "REVIEW", None), Response::Err { .. }));
        assert!(matches!(b.d.set_tag(b.worker, 1, replacement.map(str::to_owned)), Response::Ok));
        // A second matching group independently holds the move.
        let other = TagRef { group: 2, name: "Blocked".into() };
        assert!(matches!(
            b.d.set_tag(b.worker, other.group, Some(other.name.clone())),
            Response::Ok
        ));
        b.d.board.column_mut("REVIEW").unwrap().settings.blocked_tags.push(other.clone());
        assert!(
            matches!(b.d.move_ticket(b.worker, "REVIEW".into(), None), Response::Err { message } if message.contains(&other.name))
        );
        assert!(matches!(b.d.set_tag(b.worker, other.group, None), Response::Ok));
        assert_eq!(order(&b), ["T-1", "T-2", "T-3"]);
        assert!(b.d.agent_candidate_columns(b.worker).iter().any(|c| c == "REVIEW"));
        assert!(matches!(b.d.move_ticket(b.worker, "REVIEW".into(), None), Response::Ok));
        assert_eq!(b.d.board.ticket(b.worker).unwrap().column, "REVIEW");
    }
}
