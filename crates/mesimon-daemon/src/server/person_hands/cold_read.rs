use super::*;

#[test]
fn snoozing_another_ticket_replaces_the_previous_archive_undo() {
    with_hand(|d, first, _| {
        d.board.sessions.clear();
        let second = ulid::Ulid(2);
        let mut other = worker_ticket(second, "TODO", "b");
        other.short_key = "T-2".into();
        d.board.tickets.push(other);
        assert!(matches!(d.archive_ticket(first, &Principal::Local), Response::Ok));
        // The terminal now offers "u" for the snooze. Restoring the first
        // ticket from the archive is an ordinary restore.
        assert!(matches!(d.snooze_ticket(second, now_secs() + 3600, false), Response::Ok));
        assert!(matches!(d.unarchive_ticket(first), Response::Ok));
        let saved = store::load(&d.paths).unwrap();
        assert!(saved.board.ticket(first).unwrap().open_hands.is_empty());
    });
}

#[test]
fn an_idle_asker_with_a_person_hand_is_ineligible_for_automatic_sleep() {
    with_hand(|d, t, sid| {
        let minute = inactivity_minute_ms();
        let column = d.board.ticket(t).unwrap().column.clone();
        d.board
            .columns
            .iter_mut()
            .find(|c| c.name == column)
            .unwrap()
            .settings
            .sleep_after_minutes = 1;
        let rec = &mut d.board.sessions[0];
        rec.state_changed_at = Some(1);
        rec.confidence = Confidence::High;
        d.machines.insert(sid, Machine::restore(idle(), Confidence::High, 1));
        let now = minute + 2;
        let hands = std::mem::take(&mut d.board.ticket_mut(t).unwrap().open_hands);
        assert_eq!(d.inactive_candidate(&d.board.sessions[0], now), Some(("autosleep", minute)));
        d.board.ticket_mut(t).unwrap().open_hands = hands;
        assert_eq!(d.inactive_candidate(&d.board.sessions[0], now), None);
    });
}

fn watched(d: &mut Daemon, t: ulid::Ulid) {
    let crown = ulid::Ulid(2);
    let mut holder = worker_ticket(crown, "TODO", "b");
    holder.short_key = "T-2".into();
    d.board.tickets.push(holder);
    d.board.crown = Some(crown);
    d.crown_watched.insert(t);
}

#[test]
fn current_raise_on_a_watched_ticket_wakes_the_crown() {
    with_hand(|d, ticket, session| {
        watched(d, ticket);
        let reply =
            d.handle_agent(session, Command::AgentHand { reason: "Review?".into(), id: None });
        assert!(matches!(reply, Response::AgentRaised { .. }), "{reply:?}");
        let t = d.board.ticket(ticket).unwrap();
        assert_eq!(t.open_hands.len(), 1);
        assert_eq!(t.open_hands[0].reason, "Pick a date");
        assert_eq!(t.raised.as_ref().unwrap().reason, "Review?");
        assert!(d
            .crown_wakes
            .iter()
            .any(|w| w.worker == ticket && serde_json::to_value(w).unwrap()["hand"] == "Review?"));
    });
}

#[test]
fn putting_the_crown_back_on_cannot_silence_an_already_addressed_person_hand() {
    use mesimon_core::notify::{Differ, Hush};
    with_hand(|d, ticket, session| {
        // A worker can outlive the crown that started its session.
        d.board.sessions[0].started_by = Some(ulid::Ulid(2));
        let mut notifier = Differ::default();
        notifier.scan(&d.board, false, Hush::default());
        let reply =
            d.handle_agent(session, Command::AgentHand { reason: "Ready?".into(), id: None });
        assert!(matches!(reply, Response::AgentHandReceipt { status, .. } if status == "opened"));
        watched(d, ticket);
        let words: Vec<_> = notifier
            .scan(&d.board, false, Hush::default())
            .into_iter()
            .filter(|e| e.quoted)
            .map(|e| e.why)
            .collect();
        assert_eq!(words, ["Ready?"]);
    });
}

#[test]
fn removing_the_crown_leaves_its_pending_mark_transient() {
    with_hand(|d, ticket, session| {
        watched(d, ticket);
        let by = Principal::Agent { session };
        assert!(matches!(d.agent_raise_hand(&by, ticket, "Review?"), Response::AgentRaised { .. }));
        assert!(matches!(d.uncrown(), Response::Ok));
        d.on_hook(prompt_frame(session, Road::Hooks, "Count the notes."));
        let t = d.board.ticket(ticket).unwrap();
        assert_eq!(t.open_hands.len(), 1);
        assert_eq!(t.open_hands[0].reason, "Pick a date");
        assert!(t.raised.is_none(), "the crown's mark stayed up with no id the person could lower");
    });
}

#[test]
fn a_raise_receipt_only_promises_a_hand_that_survives_restart() {
    with_hand(|d, ticket, session| {
        let file = store::ticket_path(&d.paths, "T-1");
        std::fs::create_dir(file.with_extension("tmp")).unwrap();
        let reply = d.edit_person_hand(
            &Principal::Agent { session },
            ticket,
            Edit::Raise { reason: "Second?", id: None },
        );
        let saved = store::load(&d.paths).unwrap();
        assert_eq!(saved.board.ticket(ticket).unwrap().open_hands.len(), 1);
        assert!(matches!(reply, Response::Err { .. }), "{reply:?}");
    });
}

#[test]
#[ignore = "Does replay of an existing person hand take precedence over a newly claimed ticket?"]
fn dispute_replaying_person_words_after_a_watch_returns_the_existing_person_id() {
    with_hand(|d, ticket, session| {
        watched(d, ticket);
        let reply = d.edit_person_hand(
            &Principal::Agent { session },
            ticket,
            Edit::Raise { reason: "Pick a date", id: None },
        );
        assert!(
            matches!(reply, Response::AgentHandReceipt { id, status, .. } if id == "legacy" && status == "already_open")
        );
    });
}

#[test]
fn receipt_counts_exclude_the_other_asker_on_the_same_ticket() {
    two_askers_after(|d, t, session| {
        let by = Principal::Agent { session };
        let add = d.edit_person_hand(&by, t, Edit::Raise { reason: "Where?", id: None });
        let Response::AgentHandReceipt { id, status, open_count, .. } = add else {
            panic!("{add:?}")
        };
        assert_eq!((status.as_str(), open_count), ("opened", 2));
        let edit = d.edit_person_hand(&by, t, Edit::Raise { reason: "Which city?", id: Some(&id) });
        assert!(matches!(edit, Response::AgentHandReceipt { open_count: 2, .. }), "{edit:?}");
        let close = d.edit_person_hand(&by, t, Edit::Withdraw { id: &id });
        assert!(matches!(close, Response::AgentHandWithdrawn { open_count: 1, .. }), "{close:?}");
    });
}

#[test]
#[ignore = "Must first load alone make an unclaimed legacy hand downgrade-safe, before the next ticket save?"]
fn dispute_first_load_protects_a_migrated_v7_hand_from_the_old_writer() {
    with_hand(|d, t, _| {
        d.adopt_unclaimed_hands();
        assert_eq!(d.board.ticket(t).unwrap().open_hands[0].id, "legacy");
        let header: toml::Value =
            toml::from_str(&std::fs::read_to_string(store::ticket_path(&d.paths, "T-1")).unwrap())
                .unwrap();
        assert_eq!(header["schema_version"].as_integer(), Some(8));
    });
}
