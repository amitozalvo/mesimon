use super::*;
use mesimon_core::notify::{Differ, Hush};

fn raise_mark(d: &mut Daemon, ticket: ulid::Ulid, session: uuid::Uuid, reason: &str) {
    let by = Principal::Agent { session };
    assert!(matches!(d.agent_raise_hand(&by, ticket, reason), Response::AgentRaised { .. }));
    assert_eq!(d.board.ticket(ticket).unwrap().raised.as_ref().unwrap().reason, reason);
}

fn block_save(d: &Daemon, key: &str) -> std::path::PathBuf {
    let temp = store::ticket_path(&d.paths, key).with_extension("tmp");
    std::fs::create_dir_all(&temp).unwrap();
    temp
}

#[derive(Clone, Copy, Debug)]
enum End {
    Uncrown,
    Move,
    Archive,
    Delete,
    WatchesOff,
    Unwatch,
    Merge,
    ReturnHold,
    TouchHold,
}

const ENDS: [End; 9] = [
    End::Uncrown,
    End::Move,
    End::Archive,
    End::Delete,
    End::WatchesOff,
    End::Unwatch,
    End::Merge,
    End::ReturnHold,
    End::TouchHold,
];

fn new_holder(d: &mut Daemon) -> ulid::Ulid {
    let id = ulid::Ulid(3);
    let mut t = worker_ticket(id, "TODO", "c");
    t.short_key = "T-3".into();
    d.board.tickets.push(t);
    id
}

fn prepare(d: &mut Daemon, t: ulid::Ulid, s: uuid::Uuid, road: End) {
    watched(d, t);
    let crown = d.board.crown.unwrap();
    d.board.crown_watches = true;
    if matches!(road, End::ReturnHold | End::TouchHold) {
        d.crown_watched.remove(&t);
        d.crown_held.insert(t);
        let ticket = d.board.ticket_mut(t).unwrap();
        ticket.manual_merge = true;
        ticket.workspace = Some(WorkspaceStrategy::Worktree);
    }
    if matches!(road, End::Unwatch | End::ReturnHold) {
        let mut holder = d.board.sessions[0].clone();
        holder.id = uuid::Uuid::from_u128(99);
        holder.ticket = crown;
        d.board.sessions.push(holder);
    }
    if matches!(road, End::Move) {
        new_holder(d);
    }
    raise_mark(d, t, s, "Review?");
    for ticket in &d.board.tickets {
        store::save_ticket(&d.paths, ticket).unwrap();
    }
    d.persist_columns();
    d.persist_sessions();
    d.persist_crown();
}

fn end_claim(d: &mut Daemon, worker: ulid::Ulid, road: End) -> Response {
    let crown = ulid::Ulid(2);
    let sid = uuid::Uuid::from_u128(99);
    match road {
        End::Uncrown => d.uncrown(),
        End::Move => d.crown_ticket(ulid::Ulid(3)),
        End::Archive => d.archive_ticket(crown, &Principal::Local),
        End::Delete => d.delete_ticket(crown, false),
        End::WatchesOff => d.set_crown_watches(false),
        End::Unwatch => d.handle_agent(
            sid,
            Command::AgentWatchTicket {
                key: "T-1".into(),
                unwatch: true,
                seen: Some(d.seen_token(worker)),
            },
        ),
        End::Merge => {
            d.worktrees.insert(
                worker,
                crate::worktree::Binding::new(
                    d.paths.repo_root.clone(),
                    "worker".into(),
                    "base".into(),
                    "tip".into(),
                    crate::worktree::BindingStatus::Attached,
                ),
            );
            d.wt_agg.insert(
                worker,
                crate::worktree::Aggregate {
                    merged: true,
                    tip: "tip".into(),
                    ..Default::default()
                },
            );
            d.crown_observed_merge(worker);
            Response::Ok
        }
        End::ReturnHold => {
            d.agent_hold_ticket(crown, sid, "T-1".into(), false, Some(d.seen_token(worker)))
        }
        End::TouchHold => d.set_manual_merge(worker, true),
    }
}

// Rebuild the writer, including the startup ordering between the board, ledger and migration.
fn restart(d: &Daemon) -> Daemon {
    let (mut next, _, _) = daemon(d.paths.state_dir.parent().unwrap());
    next.board = store::load(&d.paths).unwrap().board;
    next.restore_crown(crate::server::crownledger::load_or_recover(&d.paths).0);
    next.adopt_unclaimed_hands();
    next
}

#[test]
fn promotion_refused_by_the_store_keeps_the_mark_on_each_claim_end() {
    // Run every road even on a red build so the report identifies the full affected set.
    let mut lost = Vec::new();
    for road in ENDS {
        with_hand(|d, t, s| {
            prepare(d, t, s, road);
            let ticket = d.board.ticket(t).unwrap();
            let before = (ticket.raised.clone(), ticket.person_hands());
            let path = store::ticket_path(&d.paths, "T-1");
            let bytes = std::fs::read(&path).unwrap();
            block_save(d, "T-1");
            let mut differ = Differ::default();
            differ.scan(&d.board, true, Hush::default());
            end_claim(d, t, road);
            assert_eq!(std::fs::read(path).unwrap(), bytes);
            let after = d.board.ticket(t).unwrap();
            let announced = differ
                .scan(&d.board, true, Hush::default())
                .into_iter()
                .any(|e| !e.hand.is_empty());
            if (after.raised.clone(), after.person_hands()) != before || announced {
                lost.push((road, announced));
            }
        });
    }
    assert!(lost.is_empty(), "changed in memory (and whether newly announced): {lost:?}");
}

#[test]
fn a_crown_move_leaves_the_old_seats_mark_for_main_to_take_down() {
    with_hand(|d, t, s| {
        watched(d, t);
        d.crown_watched.remove(&t);
        d.board.sessions[0].started_by = d.board.crown;
        new_holder(d);
        raise_mark(d, t, s, "Review?");
        end_claim(d, t, End::Move);
        let ticket = d.board.ticket(t).unwrap();
        assert_eq!(
            ticket.raised.as_ref().map(|m| (m.reason.as_str(), m.for_crown)),
            Some(("Review?", true))
        );
        assert!(ticket.open_hands.iter().all(|h| h.reason != "Review?"), "no person row");
        assert!(matches!(d.lower_hand(t), Response::Ok));
        assert!(d.board.ticket(t).unwrap().raised.is_none(), "leaving the page takes it down");
    });
}

#[test]
fn a_mark_already_told_and_a_mark_the_crown_never_claimed_add_no_promotion() {
    with_hand(|d, t, s| {
        prepare(d, t, s, End::Uncrown);
        let telling = d.telling();
        let wakes = std::mem::take(&mut d.crown_wakes);
        d.told(d.board.crown.unwrap(), telling, &wakes);
        assert!(d.crown_hands.contains_key(SeatKey::primary(t)));
        assert!(d.board.ticket(t).unwrap().raised.is_none());
        let other = new_holder(d);
        let mut unclaimed = d.board.ticket(other).unwrap().clone();
        unclaimed.raised = Some(mesimon_core::board::Raised {
            for_crown: false,
            at: "@40".into(),
            reason: "Separate?".into(),
            by: String::new(),
        });
        *d.board.ticket_mut(other).unwrap() = unclaimed.clone();
        d.uncrown();
        assert_eq!(d.board.ticket(t).unwrap().open_hands.len(), 1);
        assert_eq!(d.board.ticket(other).unwrap().raised, unclaimed.raised);
        assert!(d.board.ticket(other).unwrap().open_hands.is_empty());
    });
}

#[test]
// main's behaviour under a failed save; not phase 1's.
#[ignore = "main's behaviour under a failed save (T-1473)"]
fn a_refused_snooze_leaves_the_awake_seat_in_its_pane() {
    with_hand(|d, t, s| {
        let previous = d.board.session(s).unwrap().state.clone();
        block_save(d, "T-1");
        let result = d.snooze_ticket(t, now_secs() + 3600, false);
        assert!(
            matches!(result, Response::Err { message } if message.contains("could not be saved"))
        );
        assert_eq!(d.board.session(s).unwrap().state, previous);
    });
}

#[test]
// main's behaviour under a failed save; not phase 1's.
#[ignore = "main's behaviour under a failed save (T-1473)"]
fn a_refused_snooze_keeps_the_crowns_already_told_words() {
    with_hand(|d, t, s| {
        prepare(d, t, s, End::Uncrown);
        let crown = d.board.crown.unwrap();
        let telling = d.telling();
        let wakes = std::mem::take(&mut d.crown_wakes);
        d.told(crown, telling, &wakes);
        let before = d.crown_hands.get(SeatKey::primary(t)).unwrap().clone();
        d.board.sessions.clear();
        block_save(d, "T-1");
        assert!(matches!(d.snooze_ticket(t, now_secs() + 3600, false), Response::Err { .. }));
        assert_eq!(d.crown_hands.get(SeatKey::primary(t)), Some(&before));
    });
}

#[test]
// main's behaviour under a failed save; not phase 1's.
#[ignore = "main's behaviour under a failed save (T-1473)"]
fn a_refused_delete_undo_keeps_the_grace_offer_and_its_hands_for_retry() {
    with_hand(|d, t, _| {
        let hands = d.board.ticket(t).unwrap().person_hands();
        assert!(matches!(d.delete_ticket(t, false), Response::Ok));
        let blocked = block_save(d, "T-1");
        let reply = d.restore_ticket(t);
        assert!(
            matches!(reply, Response::Err { .. })
                && d.grace.contains_key(&t)
                && d.board.ticket(t).is_none(),
            "{reply:?}, offered: {}",
            d.grace.contains_key(&t)
        );
        std::fs::remove_dir(blocked).unwrap();
        assert!(matches!(d.restore_ticket(t), Response::Ok));
        assert_eq!(restart(d).board.ticket(t).unwrap().person_hands(), hands);
    });
}

#[test]
// main's behaviour under a failed save; not phase 1's.
#[ignore = "main's behaviour under a failed save (T-1473)"]
fn a_refused_archive_undo_keeps_the_trains_rebase_memory() {
    with_hand(|d, t, _| {
        // Archiving preserves the train's last ask until a successful restore.
        d.train.record_ask(t, "base".into(), false, 12, false, Instant::now());
        d.persist_train();
        d.board.sessions.clear();
        assert!(matches!(d.archive_ticket(t, &Principal::Local), Response::Ok));
        assert!(d.train.asked().contains_key(&t));
        let bytes = std::fs::read(d.paths.train_file()).unwrap();
        block_save(d, "T-1");
        assert!(matches!(d.unarchive_ticket(t), Response::Err { .. }));
        assert!(d.train.asked().contains_key(&t));
        assert_eq!(std::fs::read(d.paths.train_file()).unwrap(), bytes);
    });
}

#[test]
fn an_ordinary_archive_restore_brings_back_the_crowns_mark_for_main_to_take_down() {
    with_hand(|d, t, s| {
        prepare(d, t, s, End::Uncrown);
        d.board.sessions.clear(); // all seats gone; a watch still stands
        assert!(matches!(d.archive_ticket(t, &Principal::Local), Response::Ok));
        let other = new_holder(d);
        assert!(matches!(d.archive_ticket(other, &Principal::Local), Response::Ok));
        assert!(matches!(d.unarchive_ticket(t), Response::Ok));
        let ticket = d.board.ticket(t).unwrap();
        assert!(ticket.open_hands.is_empty(), "{:?}", ticket.open_hands);
        assert_eq!(
            ticket.raised.as_ref().map(|m| (m.reason.as_str(), m.for_crown)),
            Some(("Review?", true))
        );
        assert!(matches!(d.lower_hand(t), Response::Ok));
        assert!(d.board.ticket(t).unwrap().raised.is_none());
    });
}

#[test]
fn removing_a_snoozed_crown_leaves_its_workers_mark_for_main_to_take_down() {
    with_hand(|d, t, s| {
        prepare(d, t, s, End::Uncrown);
        let crown = d.board.crown.unwrap();
        assert!(matches!(d.snooze_ticket(crown, now_secs() + 3600, false), Response::Ok));
        assert!(matches!(d.uncrown(), Response::Ok));
        let ticket = d.board.ticket(t).unwrap();
        assert_eq!(
            ticket.raised.as_ref().map(|m| (m.reason.as_str(), m.for_crown)),
            Some(("Review?", true))
        );
        assert!(ticket.open_hands.iter().all(|h| h.reason != "Review?"));
        assert!(matches!(d.lower_hand(t), Response::Ok));
        assert!(d.board.ticket(t).unwrap().raised.is_none());
    });
}

#[test]
fn a_workers_mark_keeps_its_addressee_while_the_crowned_ticket_is_snoozed() {
    with_hand(|d, t, s| {
        prepare(d, t, s, End::Uncrown);
        let crown = d.board.crown.unwrap();
        assert!(matches!(d.snooze_ticket(crown, now_secs() + 3600, false), Response::Ok));
        let before = d.board.ticket(t).unwrap().raised.clone();
        assert!(before.is_some());
        let restarted = restart(d);
        assert_eq!(restarted.board.ticket(t).unwrap().raised, before);
    });
}

#[test]
// main's behaviour under the watch ledger; not phase 1's.
#[ignore = "main's watch ledger persistence (T-1473)"]
fn watches_switched_off_stay_off_for_the_next_raise_after_restart() {
    with_hand(|d, t, s| {
        prepare(d, t, s, End::WatchesOff);
        end_claim(d, t, End::WatchesOff);
        // Start from the files the completed command left, before a maintenance tick.
        let mut next = restart(d);
        assert!(!next.board.crown_watches);
        let reply = next.handle_agent(
            s,
            Command::AgentHand { id: None, reason: "Next?".into(), edit: Default::default() },
        );
        assert!(matches!(reply, Response::AgentHandReceipt { .. }), "{reply:?}");
        assert!(next.board.ticket(t).unwrap().open_hands.iter().any(|h| h.reason == "Next?"));
    });
}
