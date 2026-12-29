//! Exercise the existing writer roads. A legacy single raised hand is valid
//! input on these roads, including before the first save after an upgrade.
use super::super::*;
use super::Edit;
use crate::server::queued_person_push_tests::{daemon, prompt_frame, worker_ticket};
use serde_json::{json, Value};

/// One wire command through the writer's `handle`, its answer as JSON.
fn call(d: &mut Daemon, principal: Principal, wire: Value) -> Value {
    let (stream, _peer) = UnixStream::pair().unwrap();
    let command = serde_json::from_value(wire.clone()).unwrap_or_else(|e| panic!("{wire}: {e}"));
    serde_json::to_value(d.handle(Envelope { principal, command }, &Arc::new(Mutex::new(stream))))
        .unwrap()
}

fn with_hand(f: impl FnOnce(&mut Daemon, ulid::Ulid, uuid::Uuid)) {
    let dir = tempfile::Builder::new().prefix("ph").tempdir_in("/tmp").unwrap();
    let (mut d, _, _rx) = daemon(dir.path());
    let sid = d.board.sessions[0].id;
    let ticket = d.board.sessions[0].ticket;
    let path = store::ticket_path(&d.paths, "T-1");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        format!(
            r#"schema_version = 7
id = "{ticket}"
short_key = "T-1"
title = "worker"
column = "IN PROGRESS"
order = "a"
created_at = "@1"

[raised]
at = "@100"
by = "agent:{sid}"
reason = "Pick a date"
"#
        ),
    )
    .unwrap();
    // Same import and defaults as a board restart.
    d.board.tickets = store::load(&d.paths).unwrap().board.tickets;
    d.queued.clear();
    assert!(d.board.ticket(ticket).unwrap().has_open_hand());
    f(&mut d, ticket, sid);
}

fn stayed(d: &Daemon, t: ulid::Ulid) {
    assert!(d.board.ticket(t).unwrap().has_open_hand(), "the event closed the hand in memory");
    assert!(
        store::load(&d.paths).unwrap().board.ticket(t).unwrap().has_open_hand(),
        "the event closed the saved hand"
    );
}

fn idle() -> SessionState {
    SessionState::Idle { stop_reason: StopReason::EndTurn }
}

fn edge(d: &mut Daemon, sid: uuid::Uuid, from: SessionState, to: SessionState) {
    d.apply_change(
        sid,
        &Change {
            from,
            to,
            automatic_prompt: false,
            attention_added: false,
            confidence: Confidence::High,
        },
        None,
        None,
    );
}

// Run the same real event on two native records. A nonempty ticket alone
// cannot tell us whether the second asker lost its hand.
fn two_askers_after(event: impl FnOnce(&mut Daemon, ulid::Ulid, uuid::Uuid)) {
    with_hand(|d, t, s| {
        let expected = json!([
            {"id":"h1","by":format!("agent:{s}"),"at_ms":1000,"reason":"Name?"},
            {"id":"h2","by":"agent:00000000-0000-0000-0000-000000000042","at_ms":2000,"reason":"Date?"}
        ]);
        let mut wire = serde_json::to_value(d.board.ticket(t).unwrap()).unwrap();
        wire["raised"] = Value::Null;
        wire["open_hands"] = expected.clone();
        let seeded: Ticket = serde_json::from_value(wire).unwrap();
        store::save_ticket(&d.paths, &seeded).unwrap();
        *d.board.ticket_mut(t).unwrap() = seeded;
        event(d, t, s);
        let disk = store::load(&d.paths).unwrap();
        for ticket in [d.board.ticket(t).unwrap(), disk.board.ticket(t).unwrap()] {
            assert_eq!(serde_json::to_value(ticket).unwrap()["open_hands"], expected);
        }
    });
}

macro_rules! retains {
    ($name:ident, |$d:ident,$t:ident,$s:ident| $event:block) => {
        mod $name {
            use super::*;

            #[allow(unused_variables)] // Some events name the ticket, others only the seat.
            fn apply($d: &mut Daemon, $t: ulid::Ulid, $s: uuid::Uuid) {
                $event
            }

            #[test]
            #[ignore = "phase 1 contract"]
            fn legacy_single() {
                with_hand(|d, t, s| {
                    apply(d, t, s);
                    stayed(d, t);
                });
            }

            #[test]
            #[ignore = "phase 1 contract"]
            fn native_two_askers() {
                two_askers_after(apply);
            }
        }
    };
}
retains!(unrelated_person_prompt, |d, t, s| {
    d.on_hook(prompt_frame(s, Road::Hooks, "Count the notes"));
});
retains!(turn_starts_without_a_prompt, |d, t, s| {
    edge(d, s, idle(), SessionState::Running);
});
retains!(turn_ends_and_automove_still_runs, |d, t, s| {
    edge(d, s, SessionState::Running, idle());
    assert_eq!(d.board.ticket(t).unwrap().column, "REVIEW");
});
retains!(dialog_answer_is_not_an_explicit_lower, |d, t, s| {
    edge(d, s, SessionState::RequiresAction { reason: Reason::Question }, SessionState::Running);
});
retains!(person_parks_the_seat, |d, t, s| {
    d.park_record(s, 3000, Park::Deliberate);
});
retains!(crown_parks_the_seat, |d, t, s| {
    d.park_record(s, 3000, Park::Crown);
});
retains!(automatic_park, |d, t, s| {
    d.park_record(s, 3000, Park::Automatic);
});
retains!(inactivity_park, |d, t, s| {
    d.park_record(s, 3000, Park::Inactivity);
});
retains!(harness_notice, |d, t, s| {
    d.on_hook(prompt_frame(
        s,
        Road::Hooks,
        "<task-notification><task-id>test</task-id></task-notification>",
    ));
});
retains!(focus_ends, |d, t, s| {
    let (stream, _peer) = UnixStream::pair().unwrap();
    let response = d.handle(
        Envelope { principal: Principal::Local, command: Command::FocusEnd { session: s } },
        &Arc::new(Mutex::new(stream)),
    );
    assert!(matches!(response, Response::Ok));
});

#[test]
#[ignore = "phase 1 contract"]
fn undoing_the_offered_archive_restores_both_askers_exactly() {
    two_askers_after(|d, t, _| {
        d.board.sessions.clear(); // The person's archive requires sleeping seats.
        assert!(matches!(d.archive_ticket(t, &Principal::Local), Response::Ok));
        assert!(d.board.ticket(t).unwrap().is_archived());
        assert!(!d.board.ticket(t).unwrap().has_open_hand());
        assert!(d.board.raised_tickets().is_empty());
        // This is the ticket that the terminal's archive undo still offers.
        assert!(matches!(d.unarchive_ticket(t), Response::Ok));
        assert!(!d.board.ticket(t).unwrap().is_archived());
    });
}

#[test]
#[ignore = "phase 1 contract"]
fn restoring_from_the_archive_after_undo_moves_on_has_no_open_hand() {
    with_hand(|d, t, _| {
        d.board.sessions.clear();
        let newer = ulid::Ulid::from(2u128);
        let mut ticket = worker_ticket(newer, "TODO", "b");
        ticket.short_key = "T-2".into();
        d.board.tickets.push(ticket);
        assert!(matches!(d.archive_ticket(t, &Principal::Local), Response::Ok));
        // Archiving another ticket replaces the terminal's LastUndo::Archive.
        // Restoring T-1 now is a visit to the archive, independent of elapsed time.
        assert!(matches!(d.archive_ticket(newer, &Principal::Local), Response::Ok));
        assert!(matches!(d.unarchive_ticket(t), Response::Ok));
        let disk = store::load(&d.paths).unwrap();
        for board in [&d.board, &disk.board] {
            let restored = board.ticket(t).unwrap();
            assert!(!restored.is_archived() && !restored.has_open_hand());
            assert!(board.ticket(newer).unwrap().is_archived());
        }
    });
}

#[test]
#[ignore = "phase 1 contract"]
fn writer_binds_withdrawal_to_the_session_and_target_ticket() {
    with_hand(|d, t, sid| {
        let stranger = Principal::Agent { session: uuid::Uuid::from_u128(42) };
        assert!(matches!(
            d.edit_person_hand(&stranger, t, Edit::Withdraw { id: "legacy" }),
            Response::Err { .. }
        ));
        let other = ulid::Ulid::from(2u128);
        let mut other_ticket = worker_ticket(other, "TODO", "b");
        other_ticket.short_key = "T-2".into();
        d.board.tickets.push(other_ticket);
        assert!(matches!(
            d.edit_person_hand(
                &Principal::Agent { session: sid },
                other,
                Edit::Raise { reason: "Stop", id: None }
            ),
            Response::Err { .. }
        ));
        assert!(!d.board.ticket(other).unwrap().has_open_hand());
        stayed(d, t);
    });
}

#[test]
#[ignore = "phase 1 contract"]
fn old_file_migrates_once_and_the_new_writer_protects_three_hands_on_downgrade() {
    with_hand(|d, t, sid| {
        let path = store::ticket_path(&d.paths, "T-1");
        let old = std::fs::read_to_string(&path).unwrap();
        assert!(old.contains("[raised]"));
        let row = |id: &str, reason: &str, at: u64| {
            json!({"id":id,"reason":reason,
            "by":format!("agent:{sid}"),"at_ms":at})
        };
        let mut wire = serde_json::to_value(d.board.ticket(t).unwrap()).unwrap();
        assert_eq!(wire["open_hands"], json!([row("legacy", "Pick a date", 100000)]));
        let three = json!([
            row("legacy", "Pick a date", 100000),
            row("h2", "Name?", 110000),
            row("h3", "Ship?", 120000)
        ]);
        wire["open_hands"] = three.clone();
        let ticket: Ticket = serde_json::from_value(wire).unwrap();
        store::save_ticket(&d.paths, &ticket).unwrap();
        let protected = std::fs::read_to_string(&path).unwrap();
        let header: toml::Value = toml::from_str(&protected).unwrap();
        assert_eq!(header["schema_version"].as_integer(), Some(8));
        // Frozen 2574fe91 store::load_ticket reads the header first. The
        // future_version arm returns before decoding or rewriting the file.
        assert_eq!(v7_ticket(&protected), None);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), protected);
        let again = store::load(&d.paths).unwrap();
        let back = serde_json::to_value(again.board.ticket(t).unwrap()).unwrap();
        assert_eq!(back["open_hands"], three);
    });
}

fn v7_ticket(text: &str) -> Option<toml::Value> {
    let fields: toml::Value = toml::from_str(text).unwrap();
    (fields.get("schema_version").and_then(|v| v.as_integer()).unwrap_or(1) <= 7).then_some(fields)
}

#[test]
#[ignore = "phase 1 contract"]
fn old_empty_ticket_stays_readable_by_both_versions() {
    with_hand(|d, t, _| {
        let path = store::ticket_path(&d.paths, "T-1");
        let old = std::fs::read_to_string(&path).unwrap();
        let plain = old.split_once("[raised]").unwrap().0;
        std::fs::write(&path, plain).unwrap();
        let loaded = store::load(&d.paths).unwrap();
        let t = loaded.board.ticket(t).unwrap();
        store::save_ticket(&d.paths, t).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(v7_ticket(&text).unwrap().get("raised").is_none());
        assert!(!t.has_open_hand());
        let wire = serde_json::to_value(t).unwrap();
        assert_eq!(wire.get("open_hands"), None);
        assert_eq!(wire.get("closed_hands"), None);
    });
}

#[test]
#[ignore = "phase 1 contract"]
fn own_read_includes_only_this_sessions_open_hands() {
    with_hand(|d, t, sid| {
        let mut snapshot = serde_json::to_value(d.board.ticket(t).unwrap()).unwrap();
        let now = now_ms() + 60_000; // A clock behind the recorded raise reads zero elapsed seconds.
        snapshot["raised"] = Value::Null;
        snapshot["open_hands"] = json!([
            {"id":"mine","by":format!("agent:{sid}"),"at_ms":now,"reason":"Name?"},
            {"id":"theirs","by":"agent:00000000-0000-0000-0000-000000000042","at_ms":now,"reason":"Date?"}
        ]);
        *d.board.ticket_mut(t).unwrap() = serde_json::from_value(snapshot).unwrap();
        let resp = d.handle_agent(sid, Command::AgentGetTicket { full: false });
        let Response::AgentTicket { ticket } = resp else { panic!("get_ticket: {resp:?}") };
        let view = serde_json::to_value(ticket).unwrap();
        assert_eq!(view["open_hands"], json!([{"id":"mine","reason":"Name?","age_secs":0}]));
    });
}

retains!(opening_the_ticket, |d, t, _s| {
    let (stream, _peer) = UnixStream::pair().unwrap();
    let response = d.handle(
        Envelope { principal: Principal::Local, command: Command::OpenedTicket { id: t } },
        &Arc::new(Mutex::new(stream)),
    );
    assert!(matches!(response, Response::Ok));
});
retains!(focus_starts, |d, t, s| {
    let (stream, _peer) = UnixStream::pair().unwrap();
    assert!(matches!(
        d.grant_focus(s, Arc::downgrade(&Arc::new(Mutex::new(stream))), vec![], String::new()),
        Response::Attach { .. }
    ));
});
retains!(codex_reports_a_new_person_turn, |d, t, s| {
    let rec = &mut d.board.sessions[0];
    rec.kind = SessionKind::Codex;
    rec.codex_generation = Some(1);
    rec.codex_turn_id = Some("before".into());
    let snapshot = serde_json::from_value(json!({"session":s,"generation":1,"sequence":2,
        "heartbeat_ms":now_ms(),"thread_id":"thread","turn_id":"after","turn_number":2,
        "state":{"state":"running"},"observation_hold":false}))
    .unwrap();
    d.on_codex_snapshots(vec![(s, Some(snapshot))]);
    assert_eq!(d.board.session(s).unwrap().codex_turn_id.as_deref(), Some("after"));
});
retains!(a_persons_shell_line_was_delivered, |d, t, s| {
    let now = now_ms();
    let mut owed = Owed::pasted(SeatKey::primary(t), Ack::PROMPT, now);
    owed.screen_acked = true;
    d.owed.insert(s, owed);
    let empty = mesimon_backend_tmux::InputScreen {
        lines: vec!["─".repeat(20), "❯ ".into(), "─".repeat(20)],
        cursor: None,
    };
    d.screens.insert(d.board.sessions[0].sid16(), (now + SHELL_RENDER_MS + 1, empty));
    d.settle_owed(now + SHELL_RENDER_MS + 2);
    assert!(!d.owed.contains_key(&s));
});

#[test]
#[ignore = "phase 1 contract"]
fn undoing_the_offered_delete_restores_both_askers_exactly() {
    two_askers_after(|d, t, _| {
        assert!(matches!(d.delete_ticket(t, false), Response::Ok));
        assert!(d.board.ticket(t).is_none());
        assert!(d.grace.contains_key(&t), "the delete undo is offered");
        assert!(matches!(d.restore_ticket(t), Response::Ok));
        assert!(!d.grace.contains_key(&t));
        assert!(!d.board.ticket(t).unwrap().is_archived());
    });
}

#[test]
#[ignore = "phase 1 contract"]
fn acknowledging_a_watched_worker_leaves_its_earlier_person_hand_open() {
    with_hand(|d, t, sid| {
        let crown = ulid::Ulid::from(2u128);
        let mut holder = worker_ticket(crown, "TODO", "a");
        holder.short_key = "T-2".into();
        d.board.tickets.push(holder);
        d.board.crown = Some(crown);
        d.crown_watched.insert(t);
        let by = Principal::Agent { session: sid };
        let result = d.agent_raise_hand(&by, t, "Something for the crown");
        assert!(!matches!(result, Response::Err { .. }), "{result:?}");
        assert!(d.crown_wakes.iter().any(|w| w.worker == SeatKey::primary(t)
            && serde_json::to_value(w).unwrap()["hand"] == "Something for the crown"));
        let telling = d.telling();
        let wakes = std::mem::take(&mut *d.crown_wakes);
        d.told(crown, telling, &wakes);
        assert_eq!(
            d.crown_hands.get(SeatKey::primary(t)).unwrap().reason,
            "Something for the crown"
        );
        stayed(d, t);
        assert_eq!(d.agent_state_view(t).unwrap().raised.as_deref(), Some("Pick a date"));
    });
}

#[test]
#[ignore = "phase 1 contract"]
fn phone_card_counts_the_ticket_while_its_conversation_lists_only_its_asker() {
    with_hand(|d, t, sid| {
        let mut wire = serde_json::to_value(d.board.ticket(t).unwrap()).unwrap();
        wire["raised"] = Value::Null;
        wire["open_hands"] = json!([
            {"id":"h1","by":format!("agent:{sid}"),"at_ms":1000,"reason":"Name?"},
            {"id":"h2","by":"agent:00000000-0000-0000-0000-000000000042","at_ms":2000,"reason":"Date?"},
            {"id":"h3","by":format!("agent:{sid}"),"at_ms":3000,"reason":"Ship?"}
        ]);
        *d.board.ticket_mut(t).unwrap() = serde_json::from_value(wire).unwrap();
        let phone = serde_json::to_value(d.control_board().0).unwrap();
        let ticket = &phone["tickets"][0];
        assert_eq!(ticket["hand"], json!({"reason":"Name?","more":2}));
        assert_eq!(
            ticket["agent"]["hands"],
            json!([
            {"id":"h1","ms":1000,"reason":"Name?"},{"id":"h3","ms":3000,"reason":"Ship?"}])
        );
    });
}

#[test]
#[ignore = "phase 1 contract"]
fn a_keyed_receipt_sees_an_edit_even_when_the_cards_reason_is_the_same() {
    with_hand(|d, t, sid| {
        let mut wire = serde_json::to_value(d.board.ticket(t).unwrap()).unwrap();
        wire["raised"] = Value::Null;
        wire["open_hands"] = json!([
            {"id":"h1","by":format!("agent:{sid}"),"at_ms":1000,"reason":"Name?"},
            {"id":"h2","by":format!("agent:{sid}"),"at_ms":2000,"reason":"Date?"}
        ]);
        *d.board.ticket_mut(t).unwrap() = serde_json::from_value(wire.clone()).unwrap();
        let before = d.word_parts(SeatKey::primary(t));
        wire["open_hands"][1]["reason"] = json!("Monday?");
        *d.board.ticket_mut(t).unwrap() = serde_json::from_value(wire).unwrap();
        let after = d.word_parts(SeatKey::primary(t));
        let changed: Vec<_> =
            before.iter().zip(after).filter(|(a, b)| **a != *b).map(|(a, _)| a.0).collect();
        assert_eq!(changed, ["its raised hand"]);
    });
}

#[test]
#[ignore = "phase 1 contract"]
fn snooze_hides_the_ticket_until_its_return_and_preserves_the_ask() {
    with_hand(|d, t, _| {
        d.board.sessions.clear();
        assert!(matches!(d.snooze_ticket(t, now_secs() + 60, false), Response::Ok));
        assert!(d.board.ticket(t).unwrap().is_archived());
        assert!(d.board.raised_tickets().is_empty());
        assert!(matches!(d.unarchive_ticket(t), Response::Ok));
        stayed(d, t);
    });
}

#[test]
#[ignore = "phase 1 contract"]
fn own_edit_tools_refuse_a_previous_askers_id_even_on_this_ticket() {
    with_hand(|d, t, sid| {
        let mut wire = serde_json::to_value(d.board.ticket(t).unwrap()).unwrap();
        wire["raised"] = Value::Null;
        wire["open_hands"] = json!([{"id":"older","at_ms":1000,
            "by":"agent:00000000-0000-0000-0000-000000000042","reason":"Date?"}]);
        *d.board.ticket_mut(t).unwrap() = serde_json::from_value(wire).unwrap();
        for edit in
            [Edit::Withdraw { id: "older" }, Edit::Raise { id: Some("older"), reason: "Changed?" }]
        {
            assert!(matches!(
                d.edit_person_hand(&Principal::Agent { session: sid }, t, edit),
                Response::Err { .. }
            ));
            assert_eq!(d.agent_state_view(t).unwrap().raised.as_deref(), Some("Date?"));
        }
    });
}

#[test]
#[ignore = "phase 1 contract"]
fn paired_lower_authority_grants_no_raise_replacement_or_asker_withdrawal() {
    with_hand(|d, t, _| {
        let by = Principal::Paired { device: "phone".into(), grant: "owner".into() };
        let path = store::ticket_path(&d.paths, "T-1");
        let file = std::fs::read(&path).unwrap();
        let ticket = serde_json::to_value(d.board.ticket(t).unwrap()).unwrap();
        for edit in [
            Edit::Raise { reason: "New?", id: None },
            Edit::Raise { reason: "Changed?", id: Some("legacy") },
            Edit::Withdraw { id: "legacy" },
        ] {
            assert!(matches!(d.edit_person_hand(&by, t, edit), Response::Err { .. }));
            assert_eq!(std::fs::read(&path).unwrap(), file);
            assert_eq!(serde_json::to_value(d.board.ticket(t).unwrap()).unwrap(), ticket);
        }
    });
}

#[test]
#[ignore = "phase 1 contract"]
fn an_old_clients_idless_page_departure_cannot_lower_a_person_hand() {
    with_hand(|d, t, _| {
        let (stream, _peer) = UnixStream::pair().unwrap();
        let _ = d.handle(
            Envelope { principal: Principal::Local, command: Command::LowerHand { id: t } },
            &Arc::new(Mutex::new(stream)),
        );
        stayed(d, t);
    });
}

retains!(codex_accepts_a_persons_midturn_steer, |d, t, s| {
    let now = now_ms();
    let rec = &mut d.board.sessions[0];
    rec.kind = SessionKind::Codex;
    rec.state = SessionState::Running;
    rec.codex_generation = Some(1);
    rec.codex_turn_id = Some("continuous".into());
    let mut owed = Owed::pasted(SeatKey::primary(t), Ack::PROMPT, now);
    owed.steer = Some(0);
    owed.mark_sent(now);
    d.owed.insert(s, owed);
    let frame = serde_json::from_value(json!({"session":s,"generation":1,"sequence":2,
        "heartbeat_ms":now,"thread_id":"thread","turn_id":"continuous","turn_number":1,"steers":1,
        "state":{"state":"running"},"observation_hold":false}))
    .unwrap();
    d.on_codex_snapshots(vec![(s, Some(frame))]);
    assert!(!d.owed.contains_key(&s), "the running turn took the steer");
});

#[test]
#[ignore = "phase 1 contract"]
fn a_legacy_hand_without_an_author_is_still_the_persons_to_lower() {
    with_hand(|d, t, sid| {
        let path = store::ticket_path(&d.paths, "T-1");
        let text = std::fs::read_to_string(&path).unwrap();
        let anonymous =
            text.lines().filter(|l| !l.starts_with("by =")).collect::<Vec<_>>().join("\n");
        std::fs::write(&path, anonymous).unwrap();
        d.board.tickets = store::load(&d.paths).unwrap().board.tickets;
        let wire = serde_json::to_value(d.board.ticket(t).unwrap()).unwrap();
        assert_eq!(
            wire["open_hands"],
            json!([{"id":"legacy","by":"","reason":"Pick a date","at_ms":100000}])
        );
        assert!(matches!(
            d.edit_person_hand(
                &Principal::Agent { session: sid },
                t,
                Edit::Withdraw { id: "legacy" }
            ),
            Response::Err { .. }
        ));
        assert!(matches!(
            d.edit_person_hand(&Principal::Local, t, Edit::Lower { id: "legacy", revision: None }),
            Response::Ok
        ));
        assert!(!d.board.ticket(t).unwrap().has_open_hand());
    });
}

#[test]
#[ignore = "phase 1 contract"]
fn a_closed_only_ticket_preserves_who_and_when_through_a_restart_and_downgrade() {
    with_hand(|d, t, sid| {
        let mut wire = serde_json::to_value(d.board.ticket(t).unwrap()).unwrap();
        wire["raised"] = Value::Null;
        wire["open_hands"] = json!([]);
        let closed = json!([{"id":"h1","by":format!("agent:{sid}"),"at_ms":1000,
            "reason":"Name?","closed_by":"local","closed_ms":9000}]);
        wire["closed_hands"] = closed.clone();
        store::save_ticket(&d.paths, &serde_json::from_value(wire).unwrap()).unwrap();
        let text = std::fs::read_to_string(store::ticket_path(&d.paths, "T-1")).unwrap();
        assert_eq!(v7_ticket(&text), None);
        let reload = store::load(&d.paths).unwrap();
        let ticket = reload.board.ticket(t).unwrap();
        assert!(!ticket.has_open_hand());
        assert_eq!(serde_json::to_value(ticket).unwrap()["closed_hands"], closed);
    });
}

#[test]
#[ignore = "phase 1 contract"]
fn the_crowns_own_and_an_unclaimed_workers_asks_stay_with_the_person() {
    for own in [true, false] {
        with_hand(|d, ticket, session| {
            let holder = if own {
                ticket
            } else {
                let other = ulid::Ulid::from(2u128);
                let mut crown = worker_ticket(other, "TODO", "b");
                crown.short_key = "T-2".into();
                d.board.tickets.push(crown);
                other
            };
            d.board.crown = Some(holder);
            let result =
                d.agent_raise_hand(&Principal::Agent { session }, ticket, "Second request");
            assert!(!matches!(result, Response::Err { .. }), "{result:?}");
            d.on_hook(prompt_frame(session, Road::Hooks, "Count the labels"));
            assert!(d.crown_wakes.iter().all(|w| w.cause != crownwake::WakeCause::Raised));
            let saved = store::load(&d.paths).unwrap();
            let row = serde_json::to_value(saved.board.ticket(ticket).unwrap()).unwrap();
            let reasons: Vec<_> = row["open_hands"]
                .as_array()
                .expect("both asks stay open")
                .iter()
                .map(|h| h["reason"].as_str().unwrap())
                .collect();
            assert_eq!(reasons, ["Pick a date", "Second request"]);
        });
    }
}

#[path = "cold_read.rs"]
mod cold_read;

#[path = "phase2_answers.rs"]
mod phase2_answers;

#[path = "clarify_hands.rs"]
mod clarify_hands;

#[path = "detail_tests.rs"]
mod detail_tests;
