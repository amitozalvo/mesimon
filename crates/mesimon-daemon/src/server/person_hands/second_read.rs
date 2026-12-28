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
        let count = d.board.needs_you_count();
        let mut alerts = Differ::default();
        alerts.scan(&d.board, true, Hush::default());
        d.feed.flush().unwrap();
        let feed = std::fs::read(d.paths.activity_log()).unwrap();
        std::fs::create_dir(path.with_extension("tmp")).unwrap();
        for command in [
            Command::AgentHand { reason: "New?".into(), id: None, edit: Default::default() },
            Command::AgentHand {
                reason: "Changed?".into(),
                id: Some("legacy".into()),
                edit: Default::default(),
            },
            Command::AgentLowerHand {
                id: "legacy".into(),
                revision: None,
                operation: None,
                reason: None,
            },
        ] {
            let reply = d.handle_agent(s, command);
            assert!(
                matches!(reply, Response::Err { message } if message.contains("could not be saved"))
            );
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            assert_eq!(d.board.ticket(t).unwrap().person_hands(), original);
            assert_eq!(d.board_version, version);
            assert_eq!(d.seen_token(t), seen);
            assert_eq!(d.board.needs_you_count(), count);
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

/// The crown's ruling on the third read: a mark for the crown stays the
/// crown's from raise to end. Its crown gone, it is still a mark with its
/// words; leaving the page takes it down as on main; the person's own hand
/// on that ticket is untouched, in memory and on disk.
fn the_mark_stays_the_crowns_until_main_takes_it_down(d: &mut Daemon, t: ulid::Ulid) {
    let mark = d.board.ticket(t).unwrap().raised.clone().expect("still a mark");
    assert_eq!((mark.reason.as_str(), mark.for_crown), ("Review?", true));
    assert!(matches!(d.lower_hand(t), Response::Ok));
    for board in [&d.board, &store::load(&d.paths).unwrap().board] {
        let ticket = board.ticket(t).unwrap();
        assert!(ticket.raised.is_none(), "leaving the page takes the mark down");
        let open: Vec<_> =
            ticket.open_hands.iter().map(|h| (h.id.as_str(), h.reason.as_str())).collect();
        assert_eq!(open, [("legacy", "Pick a date")]);
    }
}

#[test]
fn ending_the_watch_leaves_the_workers_mark_for_main_to_take_down() {
    with_hand(|d, t, s| {
        watched(d, t);
        d.board.crown_watches = true;
        let by = Principal::Agent { session: s };
        assert!(matches!(d.agent_raise_hand(&by, t, "Review?"), Response::AgentRaised { .. }));
        assert!(matches!(d.set_crown_watches(false), Response::Ok));
        the_mark_stays_the_crowns_until_main_takes_it_down(d, t);
    });
}

#[test]
fn a_second_crown_and_page_departure_take_the_mark_down_and_leave_the_persons_closure() {
    with_hand(|d, t, s| {
        watched(d, t);
        let by = Principal::Agent { session: s };
        assert!(matches!(d.agent_raise_hand(&by, t, "Review?"), Response::AgentRaised { .. }));
        assert!(matches!(d.uncrown(), Response::Ok));
        // The person lowers their own hand; the crown's mark still lights the card.
        assert!(matches!(
            d.edit_person_hand(&Principal::Local, t, Edit::Lower { id: "legacy", revision: None }),
            Response::Ok
        ));
        assert_eq!(d.board.ticket(t).unwrap().hand_reason(), Some("Review?"));
        assert_eq!(d.board.needs_you_count(), 1);
        let second = ulid::Ulid(3);
        d.board.tickets.push(worker_ticket(second, "TODO", "c"));
        assert!(matches!(d.crown_ticket(second), Response::Ok));
        assert!(matches!(d.lower_hand(t), Response::Ok));
        let saved = store::load(&d.paths).unwrap();
        for board in [&d.board, &saved.board] {
            let ticket = board.ticket(t).unwrap();
            assert!(!ticket.has_open_hand(), "leaving the page took the crown's mark down");
            assert!(ticket.raised.is_none() && ticket.open_hands.is_empty());
            assert_eq!(ticket.closed_hands[0].hand.id, "legacy");
        }
    });
}

#[test]
fn restart_never_assigns_an_orphan_the_id_of_a_retained_closure() {
    with_hand(|d, t, s| {
        assert!(matches!(
            d.edit_person_hand(&Principal::Local, t, Edit::Lower { id: "legacy", revision: None }),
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
fn a_restart_keeps_the_mark_a_mark_for_the_crown() {
    with_hand(|d, t, s| {
        watched(d, t);
        assert!(matches!(
            d.agent_raise_hand(&Principal::Agent { session: s }, t, "Review?"),
            Response::AgentRaised { .. }
        ));
        assert!(matches!(d.uncrown(), Response::Ok));
        let loaded = store::load(&d.paths).unwrap();
        let ticket = loaded.board.ticket(t).unwrap();
        let personal: Vec<_> = ticket.open_hands.iter().map(|h| h.reason.as_str()).collect();
        assert_eq!(personal, ["Pick a date"], "the person's own hand, untouched");
        let mark = ticket.raised.as_ref().expect("still a mark after the restart");
        assert_eq!((mark.reason.as_str(), mark.for_crown), ("Review?", true));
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
        the_mark_stays_the_crowns_until_main_takes_it_down(d, t);
    });
}

#[test]
fn archiving_the_crowned_ticket_leaves_the_workers_mark_for_main_to_take_down() {
    worker_after_crown_removal(|d, crown| d.archive_ticket(crown, &Principal::Local));
}

#[test]
fn deleting_the_crowned_ticket_leaves_the_workers_mark_for_main_to_take_down() {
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
        assert_eq!(d.board.needs_you_count(), 0);
        let response = d.handle_agent(
            s,
            Command::AgentHand { reason: "First?".into(), id: None, edit: Default::default() },
        );
        assert!(matches!(response, Response::Err { .. }));
        assert_eq!(d.board.needs_you_count(), 0);
        assert!(differ.scan(&d.board, true, Hush::default()).is_empty());
        assert_eq!(d.board_version, version);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    });
}

#[test]
fn own_ask_route_follows_the_live_claim_and_write_tier() {
    with_hand(|d, worker, sid| {
        let crown = ulid::Ulid(2);
        let mut holder = worker_ticket(crown, "TODO", "b");
        holder.short_key = "T-2".into();
        d.board.tickets.push(holder);
        d.board.crown = Some(crown);
        for tier in [AgentTools::Annotate, AgentTools::Full, AgentTools::Read] {
            d.board.column_mut("IN PROGRESS").unwrap().settings.agent_tools = tier;
            for claimed in [true, false] {
                if claimed {
                    d.crown_watched.insert(worker);
                } else {
                    d.crown_watched.remove(&worker);
                }
                let Response::AgentTicket { ticket } =
                    d.handle_agent(sid, Command::AgentGetTicket { full: false })
                else {
                    panic!("own read refused")
                };
                if tier == AgentTools::Read {
                    assert!(ticket.ask_route.is_none());
                } else {
                    let route = ticket.ask_route.unwrap();
                    let recipient = if claimed { "the crown" } else { "the person" };
                    assert!(route.contains(&format!("still needs {recipient}")), "{route}");
                    assert!(route.contains("ordinary finished turn already reads as done"));
                    assert!(mesimon_core::mcp::lint_tool_text(&route).is_ok());
                }
            }
        }
        d.board.crown = Some(worker);
        d.board.column_mut("IN PROGRESS").unwrap().settings.agent_tools = AgentTools::Full;
        let Response::AgentTicket { ticket } = d.handle_agent(
            sid,
            Command::AgentReadTicket { key: "T-2".into(), full: true, plan: false },
        ) else {
            panic!("crown read refused")
        };
        assert!(ticket.ask_route.is_none());
    });
}

#[test]
#[expect(clippy::unnecessary_get_then_check, reason = "keep the original regression assertion")]
fn cancelling_the_unattempted_batch_keeps_its_destination_and_releases_the_ticket() {
    use mesimon_core::board::{MergeInto, TrainReach};
    use mesimon_core::person_hand::AnswerInput;
    use mesimon_core::train::{lane, Lane, Reading, Seat, WtFlags};
    with_hand(|d, ticket, sid| {
        // This fixture imports a legacy open hand. Only the typed batch
        // should count when checking completion.
        let t = d.board.ticket_mut(ticket).unwrap();
        t.open_hands.clear();
        t.column = "REVIEW".into();
        let reading = Reading {
            merge_into: MergeInto::Main,
            reach: TrainReach::Merge,
            seat: Seat::Idle,
            flags: &WtFlags { attached: true, ahead: 1, ..Default::default() },
            base_tip: "main",
            asked: None,
            conflict_asked: false,
            fused: false,
        };
        assert_eq!(lane(t, &reading), Some(Lane::Merge));
        let original = uuid::Uuid::new_v4();
        d.board.sessions[0].claude_session_id = Some(original);
        let op = uuid::Uuid::new_v4();
        let mut answers = Vec::new();
        for words in ["First choice?", "Second choice?"] {
            let edit = serde_json::from_value(json!({"operation":uuid::Uuid::new_v4(),"ask":{"kind":"question","why":"The person chooses."}})).unwrap();
            let Response::HandReceipt { receipt } =
                d.typed_hand(sid, ticket, None, words.into(), edit)
            else {
                panic!("raise")
            };
            answers.push(AnswerInput {
                note: None,
                id: receipt.id,
                revision: 1,
                kind: "answer".into(),
                text: words.into(),
            });
        }
        assert!(matches!(d.send_hand_answers(ticket, op, answers), Response::HandReceipt { .. }));
        let cmd = Command::CancelUndeliveredHandAnswers { ticket, operation: op };
        let local = |d: &mut Daemon, cmd: Command| {
            let (stream, _peer) = UnixStream::pair().unwrap();
            d.handle(
                Envelope { principal: Principal::Local, command: cmd },
                &Arc::new(Mutex::new(stream)),
            )
        };
        assert!(
            matches!(local(d, cmd.clone()), Response::Err { .. }),
            "a live queued batch cannot be cancelled this way"
        );
        d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        d.drain_hand_answers();
        assert!(d.board.ticket(ticket).unwrap().has_open_hand());
        assert!(d.pending_on(SeatKey::primary(ticket), None).words);
        assert_eq!(lane(d.board.ticket(ticket).unwrap(), &reading), None);
        d.board.sessions[0].claude_session_id = Some(original);
        assert!(matches!(d.handle_agent(sid, cmd.clone()), Response::Err { .. }));
        assert!(matches!(local(d, cmd.clone()), Response::Ok));
        assert!(matches!(local(d, cmd), Response::Ok));
        d.drain_hand_answers();
        let t = d.board.ticket(ticket).unwrap();
        assert!(!t.answer_pending() && !t.has_open_hand());
        assert!(!d.pending_on(SeatKey::primary(ticket), None).words);
        assert!(d.owed.get(&sid).is_none());
        assert_eq!(lane(t, &reading), Some(Lane::Merge));
        let saved = store::load(&d.paths).unwrap();
        let t = saved.board.ticket(ticket).unwrap();
        assert_eq!(t.closed_hands.len(), 2);
        for (closed, words) in t.closed_hands.iter().rev().zip(["First choice?", "Second choice?"])
        {
            assert_eq!(closed.hand.status, "cancelled");
            let r = closed.hand.responses.last().unwrap();
            assert_eq!(r.text, words);
            let dest = r.recipient.as_ref().unwrap();
            assert_eq!(
                (dest.session, dest.conversation.as_str()),
                (sid, original.to_string().as_str())
            );
        }
    });
}
