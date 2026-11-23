use super::*;
use mesimon_core::notify::{Differ, Hush};

#[test]
fn refused_asker_writes_preserve_the_file_memory_notifications_and_feed() {
    with_hand(|d, t, s| {
        // Observe the running agent before measuring effects of the rejected edit.
        d.handle_agent(s, Command::AgentGetTicket { full: false });
        // Seed the persisted form before breaking its next atomic replacement.
        let ticket = d.board.ticket(t).unwrap();
        store::save_ticket(&d.paths, ticket).unwrap();
        let path = store::ticket_path(&d.paths, "T-1");
        let bytes = std::fs::read(&path).unwrap();
        let original = ticket.person_hands();
        let seen = d.seen_token(t);
        let version = d.board_version;
        let count = d.board.needs_you_count(now_ms());
        let mut alerts = Differ::default();
        alerts.scan(&d.board, true, Hush::default());
        d.feed.flush().unwrap();
        let feed = std::fs::read(d.paths.activity_log()).unwrap();
        std::fs::create_dir(path.with_extension("tmp")).unwrap();
        for command in [
            Command::AgentHand { reason: "New?".into(), id: None },
            Command::AgentHand { reason: "Changed?".into(), id: Some("legacy".into()) },
            Command::AgentLowerHand { id: "legacy".into() },
        ] {
            let reply = d.handle_agent(s, command);
            assert!(
                matches!(reply, Response::Err { message } if message.contains("could not be saved"))
            );
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            assert_eq!(d.board.ticket(t).unwrap().person_hands(), original);
            assert_eq!(d.board_version, version);
            assert_eq!(d.seen_token(t), seen);
            assert_eq!(d.board.needs_you_count(now_ms()), count);
            assert!(alerts.scan(&d.board, true, Hush::default()).is_empty());
            assert!(d.crown_wakes.is_empty());
            d.feed.flush().unwrap();
            assert_eq!(std::fs::read(d.paths.activity_log()).unwrap(), feed);
        }
    });
}

#[test]
fn refusing_archive_undo_preserves_the_archive_and_the_offered_retry() {
    with_hand(|d, t, _| {
        d.board.sessions.clear();
        let hands = d.board.ticket(t).unwrap().person_hands();
        assert!(matches!(d.archive_ticket(t, &Principal::Local), Response::Ok));
        let path = store::ticket_path(&d.paths, "T-1");
        let archived = std::fs::read(&path).unwrap();
        std::fs::create_dir(path.with_extension("tmp")).unwrap();
        assert!(matches!(d.unarchive_ticket(t), Response::Err { .. }));
        let after =
            (d.board.ticket(t).unwrap().is_archived(), d.archive_undo.as_ref().map(|u| u.0));
        assert_eq!(after, (true, Some(t)));
        assert_eq!(std::fs::read(&path).unwrap(), archived);
        std::fs::remove_dir(path.with_extension("tmp")).unwrap();
        assert!(matches!(d.unarchive_ticket(t), Response::Ok));
        assert_eq!(store::load(&d.paths).unwrap().board.ticket(t).unwrap().person_hands(), hands);
    });
}

#[test]
fn a_snooze_that_cannot_be_saved_keeps_the_offered_archive_undo() {
    with_hand(|d, t, _| {
        d.board.sessions.clear();
        let other = ulid::Ulid(2);
        let mut second = worker_ticket(other, "TODO", "b");
        second.short_key = "T-2".into();
        store::save_ticket(&d.paths, &second).unwrap();
        d.board.tickets.push(second);
        assert!(matches!(d.archive_ticket(t, &Principal::Local), Response::Ok));
        let path = store::ticket_path(&d.paths, "T-2");
        std::fs::create_dir(path.with_extension("tmp")).unwrap();
        let reply = d.snooze_ticket(other, now_secs() + 3600, false);
        let saved = store::load(&d.paths).unwrap();
        assert!(!saved.board.ticket(other).unwrap().is_archived());
        assert_eq!(
            (
                matches!(reply, Response::Err { .. }),
                d.board.ticket(other).unwrap().is_archived(),
                d.archive_undo.as_ref().map(|u| u.0)
            ),
            (true, false, Some(t)),
            "{reply:?}"
        );
    });
}

#[test]
fn the_compatible_plain_raise_replays_person_words_after_a_watch() {
    with_hand(|d, t, s| {
        watched(d, t);
        d.handle_agent(s, Command::AgentGetTicket { full: false });
        let v = d.board_version;
        let reply = d.handle_agent(s, Command::AgentRaiseHand { reason: "Pick a date".into() });
        assert!(matches!(reply, Response::AgentRaised { .. }));
        let ticket = d.board.ticket(t).unwrap();
        assert_eq!(ticket.open_hands[0].id, "legacy");
        assert_eq!((ticket.raised.is_some(), d.crown_wakes.len(), d.board_version), (false, 0, v));
    });
}

/// The crown's ruling on the second read: a crown's mark whose crown no
/// longer stands over the worker is the person's hand from that moment,
/// saved with a new id; leaving the page lowers nothing.
fn the_mark_became_a_person_hand(d: &Daemon, t: ulid::Ulid, s: uuid::Uuid) {
    let asker = format!("agent:{s}");
    for board in [&d.board, &store::load(&d.paths).unwrap().board] {
        let ticket = board.ticket(t).unwrap();
        let open: Vec<_> =
            ticket.open_hands.iter().map(|h| (h.reason.as_str(), h.by.as_str())).collect();
        assert_eq!(open, [("Pick a date", asker.as_str()), ("Review?", asker.as_str())]);
        assert_eq!(ticket.open_hands[0].id, "legacy");
        assert!(!["", "legacy"].contains(&ticket.open_hands[1].id.as_str()));
        assert!(ticket.raised.is_none());
    }
}

#[test]
fn ending_the_watch_makes_the_workers_mark_a_person_hand() {
    with_hand(|d, t, s| {
        watched(d, t);
        d.board.crown_watches = true;
        let by = Principal::Agent { session: s };
        assert!(matches!(d.agent_raise_hand(&by, t, "Review?"), Response::AgentRaised { .. }));
        assert!(matches!(d.set_crown_watches(false), Response::Ok));
        assert!(matches!(d.lower_hand(t), Response::Ok));
        the_mark_became_a_person_hand(d, t, s);
    });
}

#[test]
fn a_second_crown_and_page_departure_leave_the_promoted_mark_open_as_a_person_hand() {
    with_hand(|d, t, s| {
        watched(d, t);
        let by = Principal::Agent { session: s };
        assert!(matches!(d.agent_raise_hand(&by, t, "Review?"), Response::AgentRaised { .. }));
        assert!(matches!(d.uncrown(), Response::Ok));
        // The mark is the person's hand now: lowering `legacy` leaves it lit.
        assert!(matches!(
            d.edit_person_hand(&Principal::Local, t, Edit::Lower { id: "legacy" }),
            Response::Ok
        ));
        assert_eq!(d.board.ticket(t).unwrap().hand_reason(), Some("Review?"));
        assert_eq!(d.board.needs_you_count(now_ms()), 1);
        let second = ulid::Ulid(3);
        d.board.tickets.push(worker_ticket(second, "TODO", "c"));
        assert!(matches!(d.crown_ticket(second), Response::Ok));
        assert!(matches!(d.lower_hand(t), Response::Ok));
        let saved = store::load(&d.paths).unwrap();
        for board in [&d.board, &saved.board] {
            let ticket = board.ticket(t).unwrap();
            let open: Vec<_> =
                ticket.open_hands.iter().map(|h| (h.reason.as_str(), h.by.as_str())).collect();
            assert_eq!(open, [("Review?", format!("agent:{s}").as_str())]);
            assert!(!["", "legacy"].contains(&ticket.open_hands[0].id.as_str()));
            assert!(ticket.raised.is_none(), "no mark: the hand stays until someone closes it");
            assert_eq!(ticket.closed_hands[0].hand.id, "legacy");
        }
    });
}

#[test]
fn restart_never_assigns_an_orphan_the_id_of_a_retained_closure() {
    with_hand(|d, t, s| {
        assert!(matches!(
            d.edit_person_hand(&Principal::Local, t, Edit::Lower { id: "legacy" }),
            Response::Ok
        ));
        watched(d, t);
        assert!(matches!(
            d.agent_raise_hand(&Principal::Agent { session: s }, t, "Review?"),
            Response::AgentRaised { .. }
        ));
        assert!(matches!(d.uncrown(), Response::Ok));
        let loaded = store::load(&d.paths).unwrap();
        let ticket = loaded.board.ticket(t).unwrap();
        let closed = &ticket.closed_hands[0].hand.id;
        assert_eq!(closed, "legacy");
        assert!(ticket.open_hands.iter().all(|h| h.id != *closed), "retained id reused: {closed}");
    });
}

#[test]
fn a_restart_keeps_the_promoted_mark_as_the_persons_hand() {
    with_hand(|d, t, s| {
        watched(d, t);
        assert!(matches!(
            d.agent_raise_hand(&Principal::Agent { session: s }, t, "Review?"),
            Response::AgentRaised { .. }
        ));
        assert!(matches!(d.uncrown(), Response::Ok));
        let before = d.board.ticket(t).unwrap().open_hands.clone();
        let loaded = store::load(&d.paths).unwrap();
        let ticket = loaded.board.ticket(t).unwrap();
        let personal: Vec<_> = ticket.open_hands.iter().map(|h| h.reason.as_str()).collect();
        assert_eq!(personal, ["Pick a date", "Review?"]);
        assert_eq!(ticket.open_hands, before, "the same ids, askers and clocks after the restart");
        assert!(ticket.raised.is_none());
    });
}

#[test]
fn a_raise_receipt_uses_the_daemons_monotonic_id_sequence() {
    with_hand(|d, t, s| {
        let by = Principal::Agent { session: s };
        for _ in 0..48 {
            // Mint immediately before the real raise, without a ticket save between
            // the two allocations. Closing releases the slot for the next sample.
            let previous = super::super::super::fresh_id();
            let reply = d.raise_person_hand(&by, s, t, "Next?", 1000);
            let Response::AgentHandReceipt { id, .. } = reply else { panic!("{reply:?}") };
            assert!(id > previous, "{id} follows {previous}");
            assert!(matches!(
                d.edit_person_hand(&by, t, Edit::Withdraw { id: &id }),
                Response::AgentHandWithdrawn { .. }
            ));
        }
    });
}

fn worker_after_crown_removal(remove: impl FnOnce(&mut Daemon, ulid::Ulid) -> Response) {
    with_hand(|d, t, s| {
        watched(d, t);
        let crown = d.board.crown.unwrap();
        assert!(matches!(
            d.agent_raise_hand(&Principal::Agent { session: s }, t, "Review?"),
            Response::AgentRaised { .. }
        ));
        assert!(matches!(remove(d, crown), Response::Ok));
        assert_eq!(d.board.crown, None);
        assert!(matches!(d.lower_hand(t), Response::Ok));
        the_mark_became_a_person_hand(d, t, s);
    });
}

#[test]
fn archiving_the_crowned_ticket_makes_the_workers_mark_a_person_hand() {
    worker_after_crown_removal(|d, crown| d.archive_ticket(crown, &Principal::Local));
}

#[test]
fn deleting_the_crowned_ticket_makes_the_workers_mark_a_person_hand() {
    worker_after_crown_removal(|d, crown| d.delete_ticket(crown, false));
}

#[test]
fn a_refused_first_raise_never_lights_the_card() {
    with_hand(|d, t, s| {
        let by = Principal::Agent { session: s };
        assert!(matches!(
            d.edit_person_hand(&by, t, Edit::Withdraw { id: "legacy" }),
            Response::AgentHandWithdrawn { .. }
        ));
        d.handle_agent(s, Command::AgentGetTicket { full: false });
        let path = store::ticket_path(&d.paths, "T-1");
        let bytes = std::fs::read(&path).unwrap();
        std::fs::create_dir(path.with_extension("tmp")).unwrap();
        let version = d.board_version;
        let mut differ = Differ::default();
        differ.scan(&d.board, true, Hush::default());
        assert_eq!(d.board.needs_you_count(now_ms()), 0);
        let response = d.handle_agent(s, Command::AgentHand { reason: "First?".into(), id: None });
        assert!(matches!(response, Response::Err { .. }));
        assert_eq!(d.board.needs_you_count(now_ms()), 0);
        assert!(differ.scan(&d.board, true, Hush::default()).is_empty());
        assert_eq!(d.board_version, version);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    });
}
