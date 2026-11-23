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
fn control_each_claim_end_promotes_once_across_restart_and_keeps_the_raise_stamp() {
    for road in ENDS {
        with_hand(|d, t, s| {
            prepare(d, t, s, road);
            let original = &d.board.ticket(t).unwrap().open_hands[0];
            let closed_id = original.id.clone();
            assert!(matches!(
                d.edit_person_hand(&Principal::Local, t, Edit::Lower { id: &closed_id }),
                Response::Ok
            ));
            let mut restored = restart(d);
            let d = &mut restored;
            let mark =
                d.board.ticket(t).unwrap().raised.clone().expect("still claimed after startup");
            let mut differ = Differ::default();
            differ.scan(&d.board, true, Hush::default());
            let reply = end_claim(d, t, road);
            assert!(!matches!(reply, Response::Err { .. }), "{road:?}: {reply:?}");
            let ticket = d.board.ticket(t).unwrap();
            assert!(ticket.raised.is_none(), "{road:?}");
            let h = ticket.open_hands.last().unwrap().clone();
            assert!(h.id.parse::<ulid::Ulid>().is_ok(), "{road:?}: {h:?}");
            assert_eq!(h.by, mark.by);
            assert_eq!(h.reason, mark.reason);
            assert_eq!(h.at_ms, mesimon_core::board::stamp_secs(&mark.at).unwrap() * 1000);
            assert_eq!(ticket.open_hands.len(), 1, "{road:?}");
            assert_ne!(h.id, closed_id);
            assert_eq!(ticket.closed_hands[0].hand.id, closed_id);
            let alerts: Vec<_> = differ
                .scan(&d.board, true, Hush::default())
                .into_iter()
                .filter(|e| !e.hand.is_empty())
                .collect();
            assert_eq!(alerts.len(), 1, "{road:?}");
            assert_eq!((&alerts[0].hand, &alerts[0].why), (&h.id, &h.reason));
            let expected = ticket.person_hands();
            let mut next = restart(d);
            assert_eq!(next.board.ticket(t).unwrap().person_hands(), expected, "{road:?}");
            end_claim(&mut next, t, road); // A repeated archive/delete/unwatch may refuse.
            assert_eq!(next.board.ticket(t).unwrap().person_hands(), expected, "{road:?}");
            assert!(differ
                .scan(&next.board, true, Hush::default())
                .iter()
                .all(|e| e.hand.is_empty()));
        });
    }
}

#[test]
fn control_only_the_same_askers_identical_words_coalesce() {
    for (road, same_asker) in
        ENDS.into_iter().flat_map(|road| [false, true].map(|same| (road, same)))
    {
        with_hand(|d, t, s| {
            prepare(d, t, s, road);
            // An existing person hand may be edited to the words of a pending mark.
            let ticket = d.board.ticket_mut(t).unwrap();
            let first = &mut ticket.open_hands[0];
            first.reason = "Review?".into();
            if !same_asker {
                first.by = format!("agent:{}", uuid::Uuid::from_u128(42));
            }
            let original = first.clone();
            let mut differ = Differ::default();
            differ.scan(&d.board, true, Hush::default());
            end_claim(d, t, road);
            let saved = store::load(&d.paths).unwrap().board;
            let ticket = saved.ticket(t).unwrap();
            assert_eq!(ticket.open_hands[0], original);
            assert!(ticket.raised.is_none());
            assert_eq!(ticket.open_hands.len(), if same_asker { 1 } else { 2 });
            assert_eq!(
                differ
                    .scan(&d.board, true, Hush::default())
                    .iter()
                    .filter(|e| !e.hand.is_empty())
                    .count(),
                usize::from(!same_asker)
            );
        });
    }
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
fn a_crown_move_delivers_the_old_seats_pending_ask_to_the_person() {
    with_hand(|d, t, s| {
        watched(d, t);
        d.crown_watched.remove(&t);
        d.board.sessions[0].started_by = d.board.crown;
        new_holder(d);
        raise_mark(d, t, s, "Review?");
        end_claim(d, t, End::Move);
        // Workers pass to the new seat for future news. The previous seat's queued wake is gone.
        assert!(d.crown_wakes.is_empty());
        assert_eq!(
            d.board.ticket(t).unwrap().open_hands.iter().filter(|h| h.reason == "Review?").count(),
            1
        );
    });
}

fn fill_nine(d: &mut Daemon, t: ulid::Ulid) {
    let ticket = d.board.ticket_mut(t).unwrap();
    let oldest = ticket.open_hands[0].clone();
    for i in 1..9u64 {
        let mut extra = oldest.clone();
        extra.id = ulid::Ulid(u128::from(i)).to_string();
        extra.at_ms += i;
        extra.reason = format!("Question {i}?");
        ticket.open_hands.push(extra);
    }
}

#[test]
fn ending_the_last_of_a_watch_and_hold_converts_even_at_nine() {
    with_hand(|d, t, s| {
        prepare(d, t, s, End::TouchHold);
        d.crown_watched.insert(t);
        fill_nine(d, t);
        end_claim(d, t, End::TouchHold);
        assert!(d.board.ticket(t).unwrap().raised.is_some());
        end_claim(d, t, End::WatchesOff);
        let rows = &d.board.ticket(t).unwrap().open_hands;
        assert_eq!(rows.len(), 10);
        assert_eq!(rows.last().unwrap().reason, "Review?");
        assert!(rows.windows(2).all(|w| w[0].at_ms <= w[1].at_ms));
        let next = new_holder(d);
        assert!(matches!(d.crown_ticket(next), Response::Ok));
        d.lower_hand(t);
        assert_eq!(restart(d).board.ticket(t).unwrap().open_hands.len(), 10);
    });
}

#[test]
fn a_mark_already_told_and_a_mark_the_crown_never_claimed_add_no_promotion() {
    with_hand(|d, t, s| {
        prepare(d, t, s, End::Uncrown);
        let telling = d.telling();
        let wakes = std::mem::take(&mut d.crown_wakes);
        d.told(d.board.crown.unwrap(), telling, &wakes);
        assert!(d.crown_hands.contains_key(&t));
        assert!(d.board.ticket(t).unwrap().raised.is_none());
        let other = new_holder(d);
        let mut unclaimed = d.board.ticket(other).unwrap().clone();
        unclaimed.raised = Some(mesimon_core::board::Raised {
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
fn a_refused_snooze_keeps_the_crowns_already_told_words() {
    with_hand(|d, t, s| {
        prepare(d, t, s, End::Uncrown);
        let crown = d.board.crown.unwrap();
        let telling = d.telling();
        let wakes = std::mem::take(&mut d.crown_wakes);
        d.told(crown, telling, &wakes);
        let before = d.crown_hands.get(&t).unwrap().clone();
        d.board.sessions.clear();
        block_save(d, "T-1");
        assert!(matches!(d.snooze_ticket(t, now_secs() + 3600, false), Response::Err { .. }));
        assert_eq!(d.crown_hands.get(&t), Some(&before));
    });
}

#[test]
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
fn each_claim_can_convert_at_nine_without_changing_the_other_ids() {
    for road in ENDS {
        with_hand(|d, t, s| {
            prepare(d, t, s, road);
            fill_nine(d, t);
            let original = d.board.ticket(t).unwrap().open_hands.clone();
            end_claim(d, t, road);
            let saved = store::load(&d.paths).unwrap().board;
            let rows = &saved.ticket(t).unwrap().open_hands;
            assert_eq!(rows.len(), 10, "{road:?}");
            assert_eq!(&rows[..9], &original);
            assert_eq!(rows[9].reason, "Review?");
        });
    }
}

#[test]
fn a_full_ticket_refusal_counts_the_promoted_tenth_hand() {
    with_hand(|d, t, s| {
        prepare(d, t, s, End::Uncrown);
        fill_nine(d, t);
        end_claim(d, t, End::Uncrown);
        assert_eq!(d.board.ticket(t).unwrap().open_hands.len(), 10);
        let reply = d.handle_agent(s, Command::AgentHand { id: None, reason: "Another?".into() });
        let Response::Err { message } = reply else { panic!("{reply:?}") };
        assert!(!message.to_lowercase().contains("nine hands are open"), "{message}");
    });
}

#[test]
fn an_ordinary_archive_restore_does_not_reopen_the_archived_workers_mark() {
    with_hand(|d, t, s| {
        prepare(d, t, s, End::Uncrown);
        d.board.sessions.clear(); // all seats gone; a watch still stands
        assert!(matches!(d.archive_ticket(t, &Principal::Local), Response::Ok));
        let other = new_holder(d);
        assert!(matches!(d.archive_ticket(other, &Principal::Local), Response::Ok));
        assert!(matches!(d.unarchive_ticket(t), Response::Ok));
        let ticket = d.board.ticket(t).unwrap();
        assert!(ticket.open_hands.is_empty() && ticket.raised.is_none(), "{:?}", ticket.open_hands);
    });
}

#[test]
fn permanently_removing_a_snoozed_crown_promotes_its_workers_mark() {
    with_hand(|d, t, s| {
        prepare(d, t, s, End::Uncrown);
        let crown = d.board.crown.unwrap();
        assert!(matches!(d.snooze_ticket(crown, now_secs() + 3600, false), Response::Ok));
        assert!(matches!(d.uncrown(), Response::Ok));
        let ticket = d.board.ticket(t).unwrap();
        assert!(ticket.raised.is_none());
        let h = ticket.open_hands.iter().find(|h| h.reason == "Review?").unwrap();
        assert!(h.id.parse::<ulid::Ulid>().is_ok());
    });
}

#[test]
#[ignore = "does a temporary snooze end the claim or only suspend it?"]
fn dispute_a_workers_mark_keeps_its_addressee_while_the_crowned_ticket_is_snoozed() {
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
fn watches_switched_off_stay_off_for_the_next_raise_after_restart() {
    with_hand(|d, t, s| {
        prepare(d, t, s, End::WatchesOff);
        end_claim(d, t, End::WatchesOff);
        // Start from the files the completed command left, before a maintenance tick.
        let mut next = restart(d);
        assert!(!next.board.crown_watches);
        let reply = next.handle_agent(s, Command::AgentHand { id: None, reason: "Next?".into() });
        assert!(matches!(reply, Response::AgentHandReceipt { .. }), "{reply:?}");
        assert!(next.board.ticket(t).unwrap().open_hands.iter().any(|h| h.reason == "Next?"));
    });
}

#[test]
#[ignore = "does the lowered wording describe only the crown mark, or the still-open ask?"]
fn dispute_an_undelivered_watch_wake_cannot_say_the_promoted_ask_was_lowered() {
    with_hand(|d, t, s| {
        prepare(d, t, s, End::Unwatch);
        assert!(d.crown_wake_text().contains("Review?"));
        end_claim(d, t, End::Unwatch);
        assert!(d.board.ticket(t).unwrap().open_hands.iter().any(|h| h.reason == "Review?"));
        let pending = d.crown_wake_text();
        assert!(!pending.contains("hand since lowered"), "{pending}");
    });
}

#[test]
fn a_late_telling_for_a_promoted_mark_cannot_consume_a_subsequent_mark() {
    with_hand(|d, t, s| {
        prepare(d, t, s, End::Unwatch);
        let crown = d.board.crown.unwrap();
        // The wake is waiting for Enter in the crown's box.
        let first = d.telling();
        let sent = std::mem::take(&mut d.crown_wakes);
        end_claim(d, t, End::Unwatch);
        let reply = d.handle_agent(
            uuid::Uuid::from_u128(99),
            Command::AgentWatchTicket {
                key: "T-1".into(),
                unwatch: false,
                seen: Some(d.seen_token(t)),
            },
        );
        assert!(matches!(reply, Response::AgentTicketUpdated { .. }), "{reply:?}");
        raise_mark(d, t, s, "Second review?");
        d.told(crown, first, &sent);
        let ticket = d.board.ticket(t).unwrap();
        assert!(ticket.open_hands.iter().any(|h| h.reason == "Review?"));
        assert_eq!(ticket.raised.as_ref().map(|r| r.reason.as_str()), Some("Second review?"));
        assert!(!d.crown_hands.get(&t).is_some_and(|h| h.reason == "Second review?"));
    });
}
