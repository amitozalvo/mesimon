//! Helper reads and answers, and the operations that remain primary-only.

use super::*;

const HELPER: uuid::Uuid = uuid::Uuid::from_u128(0x2033);

/// `paired_daemon` with the helper Review beside the primary, listed first
/// and at a more urgent state.
fn helped(dir: &std::path::Path) -> (Daemon, String, ulid::Ulid) {
    let (mut d, _, _, peer) = paired_daemon(dir);
    let ticket = d.board.sessions[0].ticket;
    if d.board.ticket(ticket).is_none() {
        let t = super::super::super::queued_person_push_tests::worker_ticket(ticket, "TODO", "a");
        d.board.tickets.push(t);
    }
    let mut rec = d.board.sessions[0].clone();
    (rec.id, rec.role) = (HELPER, Some("Review".into()));
    rec.claude_session_id = Some(HELPER);
    rec.set_state(SessionState::RequiresAction { reason: Reason::Plan });
    d.board.sessions.insert(0, rec);
    (d, peer, ticket)
}

fn receipt(d: &Daemon, id: u64) -> &Reply {
    let grant = d.control.stored.as_ref().unwrap().grants[0].id;
    d.control.receipts[&grant].get(&id).unwrap_or_else(|| panic!("no answer to {id}"))
}

/// What stays closed on a helper's session is refused with its name, and
/// nothing reaches the helper or the primary in its place. Its words and its
/// wake are `helper_writes`' (T-2109), its answers `helper_answers`' (T-2110).
#[test]
fn terminal_only_requests_are_refused_by_helper_name() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, peer, ticket) = helped(dir.path());
    let (ticket, session) = (ticket.to_string(), HELPER.to_string());
    let ask = |mut v: serde_json::Value| -> api::Request {
        (v["ticket"], v["session"]) = (ticket.clone().into(), session.clone().into());
        serde_json::from_value(v).unwrap()
    };
    let queued = d.queued.len();
    let requests = [
        serde_json::json!({"op":"prompt","text":"hello","queued":true,"tier":"astra"}),
        serde_json::json!({"op":"send_now"}),
        serde_json::json!({"op":"take_back"}),
        serde_json::json!({"op":"park"}),
        serde_json::json!({"op":"keys","text":"y"}),
        serde_json::json!({"op":"resume","tier":"astra"}),
    ];
    for (i, request) in requests.into_iter().enumerate() {
        let id = i as u64 + 1;
        let command = cmd(&d, id, ask(request.clone()));
        d.control_command(&peer, command);
        let Reply::Rejected { message } = receipt(&d, id) else {
            panic!("{request}: {:?}", receipt(&d, id))
        };
        assert!(message.starts_with("Review is a helper on this ticket"), "{message}");
    }
    assert_eq!(d.queued.len(), queued);
    assert!(d.owed.is_empty() && d.pending_resumes.is_empty());
    // Preview and permanent terminal-only operations stay refused by name,
    // while read-only Transcript and scoped TicketDetail open in Slice 4.
    let preview_req = ask(serde_json::json!({"op":"preview"}));
    let (_, _, preview_op) = request_helper_op(&preview_req, &d.board).unwrap();
    let refused = d.helper_target(&Principal::Local, &ticket, &session, preview_op);
    assert!(matches!(refused, Err(Reply::Rejected { .. })), "{refused:?}");

    let transcript_req = ask(serde_json::json!({"op":"transcript"}));
    let (_, _, transcript_op) = request_helper_op(&transcript_req, &d.board).unwrap();
    assert_eq!(
        d.helper_target(&Principal::Local, &ticket, &session, transcript_op).unwrap(),
        Some(HELPER)
    );

    let primary = d.board.sessions[1].id.to_string();
    assert_eq!(
        d.helper_target(&Principal::Local, &ticket, &primary, HelperOp::Preview).unwrap(),
        None
    );
}

/// A mailed prompt goes to the seat it names, the helper's or the primary's,
/// and one never takes the other's place.
#[test]
fn a_mailed_prompt_goes_to_the_agent_it_names() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, _, ticket) = helped(dir.path());
    d.queued.clear();
    let grant = d.control.stored.as_ref().unwrap().grants[0].clone();
    let (ticket, helper) = (ticket.to_string(), HELPER.to_string());
    let primary = d.board.sessions[1].id.to_string();
    let mut mail = |session: Option<&str>| {
        let from = (grant.id, grant.device, 9);
        d.control_mail_prompt(&Principal::Local, from, (&ticket, session), "look".into())
    };
    for session in [&helper, &primary] {
        let taken = mail(Some(session));
        assert!(
            matches!(&taken, Reply::Delivery { status, .. } if status == "queued"),
            "{taken:?}"
        );
    }
    let seats: Vec<_> = d.queued.iter().map(|q| q.key()).collect();
    let id = ulid::Ulid::from_string(&ticket).unwrap();
    assert_eq!(seats, [SeatKey::helper(id, HELPER), SeatKey::primary(id)]);
}

#[test]
fn alerts_follow_session_ownership_and_helper_awareness_requires_helper_alerts_v1() {
    use mesimon_core::board::{Confidence, StopReason};
    use mesimon_core::notify::{
        push::{Levels, Tracker},
        Differ, Hush,
    };

    let dir = tempfile::tempdir().unwrap();
    let (mut d, _, ticket) = helped(dir.path());
    let crown = ulid::Ulid(2105);
    d.board
        .tickets
        .push(super::super::super::queued_person_push_tests::worker_ticket(crown, "TODO", "b"));
    d.board.crown = Some(crown);
    for primary in [false, true] {
        for helper in [false, true] {
            d.board.sessions[0].started_by = helper.then_some(crown);
            d.board.sessions[1].started_by = primary.then_some(crown);
            for (index, owned) in [helper, primary].into_iter().enumerate() {
                for state in [
                    SessionState::RequiresAction { reason: Reason::Question },
                    SessionState::RequiresAction { reason: Reason::Plan },
                    SessionState::RequiresAction { reason: Reason::Permission },
                    SessionState::Idle { stop_reason: StopReason::EndTurn },
                ] {
                    for s in &mut d.board.sessions {
                        s.set_state(SessionState::Running);
                        s.confidence = Confidence::High;
                    }
                    let mut desktop = Differ::default();
                    desktop.scan(&d.board, true, Hush::default());
                    let mut phone = Tracker::default();
                    phone.observe(&Levels::read(&d.board, &[]), true, false, &Default::default());
                    d.control.phases.clear();
                    assert!(d.awareness_changes().is_empty());

                    let expected = !owned
                        || matches!(
                            state,
                            SessionState::RequiresAction { reason: Reason::Permission }
                        );
                    let case = format!("primary={primary} helper={helper} index={index} {state:?}");
                    let id = d.board.sessions[index].id;
                    d.board.sessions[index].set_state(state.clone());
                    let events = desktop.scan(&d.board, true, Hush::default());
                    assert_eq!(events.len(), usize::from(expected), "desktop {case}");
                    if let Some(e) = events.first() {
                        assert_eq!(e.session, Some(id));
                        assert_eq!(e.key.contains("Review"), id == HELPER);
                    }
                    let levels = Levels::read(&d.board, &[]);
                    phone.observe(&levels, true, false, &Default::default());
                    let pending = phone.pending(&levels);
                    assert_eq!(pending.len(), usize::from(expected), "push {case}");
                    if let Some(item) = pending.values().next() {
                        assert_eq!(item.session, Some(id));
                        assert_eq!(item.helper.as_deref() == Some("Review"), id == HELPER);
                        assert_eq!(item.reason.contains("Review"), id == HELPER);
                    }
                    let changes = d.awareness_changes();
                    let [change] = &changes[..] else {
                        panic!("{case}: {changes:?}")
                    };
                    assert_eq!(change.ticket, ticket);
                    assert_eq!(change.session, id);
                    assert_eq!(change.phase, api::Phase::of(&state));
                    assert_eq!(change.helper.as_deref() == Some("Review"), id == HELPER);
                    assert_eq!(change.headline.contains("Review"), id == HELPER);
                    assert_eq!(change.alert, expected, "in-page {case}");
                    assert!(d.awareness_changes().is_empty());
                }
            }
        }
    }
}

#[test]
fn helper_awareness_is_gated_by_helper_alerts_v1_and_foreground_suppresses_per_session() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, legacy_peer, ticket) = helped(dir.path());
    let primary_id = d.board.sessions[1].id;
    let helper_b = uuid::Uuid::from_u128(0x2034);
    let mut rec_b = d.board.sessions[0].clone();
    rec_b.id = helper_b;
    rec_b.role = Some("Audit".into());
    d.board.sessions.push(rec_b);

    // Add a second peer that opts into helper_alerts_v1 via BoardSnapshot.
    let modern_peer = "peer-modern".to_string();
    let (ch2, _) = Channel::host(
        d.control.stored.as_ref().unwrap().board,
        d.control.stored.as_ref().unwrap().grants[0].id,
        d.control.incarnation,
        d.control.stored.as_ref().unwrap().grants[0].public,
        d.control.keys.as_ref().unwrap(),
        serde_json::json!({}),
        ObjectId::random(),
    )
    .unwrap();
    d.control.peers.insert(
        modern_peer.clone(),
        Peer {
            grant: d.control.stored.as_ref().unwrap().grants[0].id,
            device: d.control.stored.as_ref().unwrap().grants[0].device,
            channel: ch2,
            hand_decision_v1: Some(true),
            answer_shown_v1: false,
            helpers: HelperView::Hidden,
            helper_alerts_v1: false,
            push_visible: false,
            foreground: None,
            foreground_seen: None,
            floor: 1,
            ceiling: 1_000_000,
            high: 0,
        },
    );
    let (tx, rx) = std::sync::mpsc::sync_channel(64);
    d.control.jobs = Some(tx);
    d.control_command(
        &modern_peer,
        cmd(
            &d,
            1,
            api::Request::BoardSnapshot {
                hand_decision_v1: true,
                hand_answers_v2: true,
                proposal_decisions_v1: true,
                answer_shown_v1: true,
                helper_agents_v1: true,
                helper_answers_v1: true,
                helper_alerts_v1: true,
            },
        ),
    );
    assert!(d.control.peers[&modern_peer].helper_alerts_v1);
    assert!(!d.control.peers[&legacy_peer].helper_alerts_v1);

    // Modern peer watches Helper A (HELPER). Legacy peer watches the ticket without `session`.
    d.control_command(
        &modern_peer,
        cmd(
            &d,
            2,
            api::Request::Foreground {
                ticket: Some(ticket.to_string()),
                visible: Some(true),
                session: Some(HELPER.to_string()),
            },
        ),
    );
    assert!(
        matches!(receipt(&d, 2), Reply::Delivery { status, .. } if status == "observed"),
        "{:?}",
        receipt(&d, 2)
    );
    d.control_command(
        &legacy_peer,
        cmd(
            &d,
            1,
            api::Request::Foreground {
                ticket: Some(ticket.to_string()),
                visible: Some(true),
                session: None,
            },
        ),
    );
    while rx.try_recv().is_ok() {}

    // Seed baseline with all 3 running.
    for s in &mut d.board.sessions {
        s.set_state(SessionState::Running);
    }
    d.control.phases.clear();
    d.control_awareness();
    while rx.try_recv().is_ok() {}

    // Helper A asks for permission (muted because modern_peer watches HELPER),
    // Helper B asks for permission (UNMUTED — watching A never suppresses B, and legacy_peer without session never suppresses helpers!),
    // Primary finishes a turn (muted because legacy_peer watches ticket without session).
    d.board.sessions[0].set_state(SessionState::RequiresAction { reason: Reason::Permission });
    d.board.sessions[1].set_state(SessionState::Idle {
        stop_reason: mesimon_core::board::StopReason::EndTurn,
    });
    d.board.sessions[2].set_state(SessionState::RequiresAction { reason: Reason::Permission });
    d.control_awareness();

    let mut legacy_frames = 0usize;
    let mut modern_frames = 0usize;
    while let Ok(wire) = rx.try_recv() {
        if let Wire::Packet { peer, .. } = wire {
            if peer == legacy_peer {
                legacy_frames += 1;
            } else if peer == modern_peer {
                modern_frames += 1;
            }
        }
    }
    assert_eq!(legacy_frames, 1, "legacy peer without helper_alerts_v1 receives ONLY primary awareness");
    assert_eq!(modern_frames, 3, "opted-in peer receives primary and both helper awareness frames");

    // Verify alert flags directly via AwarenessChange + Visible::covers_session.
    for s in &mut d.board.sessions {
        s.set_state(SessionState::Running);
    }
    d.control.phases.clear();
    assert!(d.awareness_changes().is_empty());
    d.board.sessions[0].set_state(SessionState::RequiresAction { reason: Reason::Permission });
    d.board.sessions[1].set_state(SessionState::RequiresAction { reason: Reason::Question });
    d.board.sessions[2].set_state(SessionState::RequiresAction { reason: Reason::Permission });
    let changes = d.awareness_changes();
    assert_eq!(changes.len(), 3);
    let vis_modern = d.control.peers[&modern_peer].foreground.unwrap().0;
    let vis_legacy = d.control.peers[&legacy_peer].foreground.unwrap().0;
    // Watching Helper A covers Helper A only, NOT Helper B and NOT Primary.
    assert!(vis_modern.covers_session(ticket, HELPER, true));
    assert!(!vis_modern.covers_session(ticket, helper_b, true));
    assert!(!vis_modern.covers_session(ticket, primary_id, false));
    // Legacy page without session covers Primary only, NOT Helper A or Helper B.
    assert!(vis_legacy.covers_session(ticket, primary_id, false));
    assert!(!vis_legacy.covers_session(ticket, HELPER, true));
    assert!(!vis_legacy.covers_session(ticket, helper_b, true));
}

#[test]
fn a_crown_started_primarys_permission_after_a_silent_plan_is_news() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, _, _) = helped(dir.path());
    let crown = ulid::Ulid(2105);
    d.board
        .tickets
        .push(super::super::super::queued_person_push_tests::worker_ticket(crown, "TODO", "b"));
    d.board.crown = Some(crown);
    d.board.sessions[1].started_by = Some(crown);
    d.board.sessions[1].set_state(SessionState::RequiresAction { reason: Reason::Plan });
    assert!(d.awareness_changes().is_empty());
    d.board.sessions[1].set_state(SessionState::RequiresAction { reason: Reason::Permission });
    let changes = d.awareness_changes();
    let [notice] = &changes[..] else { panic!("{changes:?}") };
    assert!(notice.alert);
    assert_eq!(notice.phase, api::Phase::WaitingForApproval);
}

/// A helper's hand is in the Inbox and answered from the phone, with no
/// primary agent on the ticket.
#[test]
fn a_lone_helpers_hand_is_answered_from_the_inbox() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, peer, ticket) = helped(dir.path());
    d.board.sessions.truncate(1);
    d.board.sessions[0].set_state(SessionState::Running);
    d.queued.clear();
    let raise: Command = serde_json::from_value(serde_json::json!({"cmd":"agent_hand",
        "operation":uuid::Uuid::new_v4(),"reason":"Which key?",
        "ask":{"kind":"question","why":"Two are listed."}}))
    .unwrap();
    let raised = serde_json::to_value(d.handle_agent(HELPER, raise)).unwrap();
    let hand = raised["id"].as_str().unwrap_or_else(|| panic!("{raised}")).to_string();
    let t = d.board.ticket(ticket).unwrap();
    let rows = d.control_hand_summaries_with(t, true, true);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].row.id, hand);

    let answer = serde_json::from_value(serde_json::json!({"op":"answer_hand",
        "ticket":ticket.to_string(),"operation":uuid::Uuid::new_v4(),
        "input":{"id":hand,"revision":1,"kind":"answer","text":"The first."}}))
    .unwrap();
    let command = cmd(&d, 1, answer);
    d.control_command(&peer, command);
    let open = &d.board.ticket(ticket).unwrap().open_hands[0];
    let response = open.responses.first().unwrap_or_else(|| panic!("{:?}", receipt(&d, 1)));
    assert_eq!(response.text, "The first.");
    assert_eq!(response.recipient.as_ref().unwrap().session, HELPER);
}

/// A helper's note is listed under its name and marked as no description.
#[test]
fn a_helpers_note_row_says_whose_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, _, ticket) = helped(dir.path());
    let by = Principal::Agent { session: HELPER };
    let wrote = d.write_note(ticket, None, "# Found\none".into(), None, &by);
    assert!(matches!(wrote, Response::NoteWritten { .. }), "{wrote:?}");
    let reply = serde_json::to_value(d.control_notes(&Principal::Local, &ticket.to_string()));
    let row = reply.unwrap()["notes"][0].clone();
    assert_eq!(
        (row["helper"].as_bool(), row["by"].as_str()),
        (Some(true), Some("Review")),
        "{row}"
    );
}

#[test]
fn helper_agents_v1_negotiation_keeps_single_agent_bytes_and_gates_helper_projection() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, _peer, ticket) = helped(dir.path());
    let by = Principal::Local;

    // 1. Multi-agent ticket: without opt-in, helpers and helpers_omitted are absent.
    let (without, _) = d.control_browser_board(&by, true, false, false, false, HelperView::Hidden);
    let without_json = serde_json::to_value(&without).unwrap();
    assert!(without_json["tickets"][0].get("helpers").is_none());
    assert!(without_json["tickets"][0].get("helpers_omitted").is_none());

    // With opt-in, a standing helper is projected with its name and tier, and takes words.
    let (with_opt, _) = d.control_browser_board(&by, true, false, false, false, HelperView::Read);
    let with_json = serde_json::to_value(&with_opt).unwrap();
    let helpers = with_json["tickets"][0]["helpers"].as_array().expect("helpers array");
    assert_eq!(helpers.len(), 1);
    assert_eq!(helpers[0]["name"], "Review");
    assert_eq!(helpers[0]["session"], HELPER.to_string());
    assert_eq!(helpers[0]["promptable"], true);
    assert!(helpers[0]["tier"].as_str().is_some_and(|t| !t.is_empty()));

    // 2. Single-agent ticket (no helpers): opt-in vs no opt-in produces identical JSON bytes!
    d.board.sessions.retain(|s| s.id != HELPER);
    let (one_plain, _) =
        d.control_browser_board(&by, true, false, false, false, HelperView::Hidden);
    let (one_opted, _) = d.control_browser_board(&by, true, false, false, false, HelperView::Read);
    assert_eq!(
        serde_json::to_vec(&one_plain).unwrap(),
        serde_json::to_vec(&one_opted).unwrap(),
        "single-agent ticket bytes must be identical with or without helper_agents_v1"
    );
    let (detail_plain, _) = d.control_ticket_detail(
        &by,
        &ticket.to_string(),
        None,
        false,
        false,
        None,
        false,
        HelperView::Hidden,
    );
    let (detail_opted, _) = d.control_ticket_detail(
        &by,
        &ticket.to_string(),
        None,
        false,
        false,
        None,
        false,
        HelperView::Read,
    );
    assert_eq!(
        serde_json::to_vec(&detail_plain).unwrap(),
        serde_json::to_vec(&detail_opted).unwrap()
    );
}

#[test]
fn helper_target_matrix_across_states_and_other_ticket_never_touches_primary() {
    use mesimon_core::board::{ExitReason, StopReason};

    let dir = tempfile::tempdir().unwrap();
    let (mut d, peer, ticket) = helped(dir.path());
    let other_ticket = ulid::Ulid(9999);
    d.board.tickets.push(super::super::super::queued_person_push_tests::worker_ticket(
        other_ticket,
        "TODO",
        "z",
    ));

    // Seed primary queued words to prove no helper request ever mutates primary state.
    d.queued.clear();
    let primary_seat = SeatKey::primary(ticket);
    let primary_id = d.board.sessions[1].id;
    d.park_ask(
        primary_seat,
        QueuedSeat::Pane(primary_id),
        "keep primary words".into(),
        super::super::super::Asker::Person,
        false,
        false,
    )
    .unwrap();

    let states = [
        ("awake", SessionState::Idle { stop_reason: StopReason::EndTurn }, ticket, false),
        ("asleep", SessionState::Sleeping, ticket, false),
        ("ended", SessionState::Exited { reason: ExitReason::Crashed }, ticket, false),
        ("replaced", SessionState::Exited { reason: ExitReason::Crashed }, ticket, true),
        ("other_ticket", SessionState::Running, ticket, false),
    ];

    let mut cmd_id = 1u64;
    for (label, st, target_ticket, replaced) in states {
        // Remove any prior replacement helper.
        d.board.sessions.retain(|s| s.id == HELPER || s.role.is_none());
        let h = d.board.sessions.iter_mut().find(|s| s.id == HELPER).unwrap();
        h.ticket = if label == "other_ticket" { other_ticket } else { ticket };
        h.set_state(st);
        if replaced {
            let mut newer = d.board.sessions[0].clone();
            newer.id = uuid::Uuid::from_u128(0x2034);
            newer.set_state(SessionState::Running);
            d.board.sessions.push(newer);
        }

        let t_str = target_ticket.to_string();
        let h_str = HELPER.to_string();

        // Foreground naming a helper is admitted on its own ticket under helper_alerts_v1 and refused on another ticket.
        let fg = d.helper_target(&Principal::Local, &t_str, &h_str, HelperOp::Foreground);
        if label == "other_ticket" {
            assert!(matches!(fg, Err(Reply::Rejected { .. })), "{label} foreground: {fg:?}");
        } else {
            assert_eq!(fg.unwrap(), Some(HELPER), "{label} foreground");
        }
        let tr = d.helper_target(&Principal::Local, &t_str, &h_str, HelperOp::Transcript);
        if label == "other_ticket" {
            assert!(matches!(tr, Err(Reply::Rejected { .. })), "{label} transcript: {tr:?}");
        } else {
            assert_eq!(tr.unwrap(), Some(HELPER), "{label} transcript");
        }

        // Scoped TicketDetail is allowed while standing on own ticket, refused when replaced or on wrong ticket.
        let td = d.helper_target(&Principal::Local, &t_str, &h_str, HelperOp::TicketDetail);
        if label == "other_ticket" || replaced {
            assert!(matches!(td, Err(Reply::Rejected { .. })), "{label} detail: {td:?}");
        } else {
            assert_eq!(td.unwrap(), Some(HELPER), "{label} detail");
        }

        // No snapshot has opted into answers. Terminal-only operations stay closed.
        for op in [
            HelperOp::Trust,
            HelperOp::SignIn,
            HelperOp::Keys,
            HelperOp::Park,
            HelperOp::Preview,
            HelperOp::Prompt { has_tier: true },
        ] {
            assert!(matches!(
                d.helper_target(&Principal::Local, &t_str, &h_str, op),
                Err(Reply::Rejected { .. })
            ));
        }
        let refused_requests = [
            serde_json::json!({"op":"preview","ticket":t_str,"session":h_str}),
            serde_json::json!({"op":"keys","ticket":t_str,"session":h_str,"text":"x"}),
            serde_json::json!({"op":"park","ticket":t_str,"session":h_str}),
            serde_json::json!({"op":"prompt","ticket":t_str,"session":h_str,"text":"hi","queued":true,"tier":"astra"}),
            serde_json::json!({"op":"send_now","ticket":t_str,"session":h_str}),
            serde_json::json!({"op":"take_back","ticket":t_str,"session":h_str}),
            serde_json::json!({"op":"dialog","ticket":t_str,"session":h_str,"request":"r1","response":{"answer":"accept"}}),
            serde_json::json!({"op":"permission","ticket":t_str,"session":h_str,"request":"p1","decision":"allow"}),
        ];
        for raw in refused_requests {
            let req: api::Request = serde_json::from_value(raw.clone()).unwrap();
            d.control_command(&peer, cmd(&d, cmd_id, req));
            let Reply::Rejected { message } = receipt(&d, cmd_id) else {
                panic!("{label} {raw}: {:?}", receipt(&d, cmd_id));
            };
            if label == "awake" && matches!(raw["op"].as_str(), Some("dialog" | "permission")) {
                assert!(message.contains("supports helper answers"));
            } else if label == "other_ticket" {
                assert_eq!(message, "session is no longer available");
            } else {
                assert!(
                    message.starts_with("Review is a helper on this ticket:"),
                    "{label}: {message}"
                );
                assert!(!message.contains("Mac"), "never hard-code Mac: {message}");
            }
            cmd_id += 1;
        }

        // Primary queue & state untouched.
        assert_eq!(d.queued.len(), 1);
        assert_eq!(d.queued[0].text, "keep primary words");
        assert_eq!(d.board.live_agent(ticket).unwrap().id, primary_id);
    }
}

#[test]
fn five_16kib_plans_fit_board_and_five_scoped_ticket_details_each_succeed_under_68kib() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, _peer, ticket) = helped(dir.path());
    d.board.sessions.retain(|s| s.role.is_none());
    let primary_id = d.board.sessions[0].id;
    d.board.sessions[0].set_state(SessionState::RequiresAction { reason: Reason::Plan });

    let make_plan = |tag: usize| api::Dialog {
        request: format!("plan-{tag}"),
        content: api::DialogContent::Plan {
            markdown: format!("# Plan {tag}\n\n{}", "step detail line for review\n".repeat(600)),
        },
        shown: None,
    };
    d.control.dialogs.insert(primary_id, make_plan(0));

    let mut helper_ids = Vec::new();
    for i in 1..=4 {
        let mut h = d.board.sessions[0].clone();
        h.id = uuid::Uuid::from_u128(0x3000 + i as u128);
        h.claude_session_id = Some(h.id);
        h.role = Some(format!("reviewer-{i}"));
        h.tier = format!("tier-{i}");
        h.set_state(SessionState::RequiresAction { reason: Reason::Plan });
        d.control.dialogs.insert(h.id, make_plan(i));
        helper_ids.push(h.id);
        d.board.sessions.push(h);
    }

    // Board fits under 68 KiB while keeping every seated helper's name, tier and state!
    let by = Principal::Local;
    let (board, bytes) =
        d.control_browser_board(&by, true, false, false, true, HelperView::Answers);
    assert!(bytes.unwrap() <= BOARD_MAX_BYTES);
    let Reply::Board { tickets, omitted, .. } = &board else { panic!("board") };
    assert_eq!(*omitted, 0);
    let card = &tickets[0];
    assert_eq!(card.helpers.len(), 4);
    assert_eq!(card.helpers_omitted, 0);

    // Five scoped TicketDetail { session } calls: each returns that one agent's full 16 KiB plan under 68 KiB!
    let t_str = ticket.to_string();
    let (Reply::TicketDetail { ticket: main_detail }, main_bytes) = d.control_ticket_detail(
        &by,
        &t_str,
        Some(&primary_id.to_string()),
        false,
        false,
        None,
        true,
        HelperView::Answers,
    ) else {
        panic!("main scoped detail");
    };
    assert!(main_bytes.unwrap() <= BOARD_MAX_BYTES);
    assert_eq!(main_detail.detail_stamp, card.detail_stamp);
    assert!(main_detail.helpers.is_empty(), "scoped primary detail omits helper payloads");
    let Some(api::DialogContent::Plan { markdown }) =
        main_detail.agent.as_ref().and_then(|a| a.dialog.as_ref()).map(|d| &d.content)
    else {
        panic!("main plan");
    };
    assert!(markdown.len() > 15_000);

    for (idx, hid) in helper_ids.iter().enumerate() {
        let h_str = hid.to_string();
        let (Reply::TicketDetail { ticket: h_detail }, h_bytes) = d.control_ticket_detail(
            &by,
            &t_str,
            Some(&h_str),
            false,
            false,
            None,
            true,
            HelperView::Answers,
        ) else {
            panic!("helper {idx} scoped detail");
        };
        assert!(h_bytes.unwrap() <= BOARD_MAX_BYTES);
        assert_eq!(h_detail.detail_stamp, card.detail_stamp);
        assert_eq!(h_detail.helpers.len(), 1);
        assert_eq!(h_detail.helpers[0].agent.session, h_str);
        assert_eq!(h_detail.helpers[0].detail_stamp, card.helpers[idx].detail_stamp);
        let Some(api::DialogContent::Plan { markdown }) =
            h_detail.helpers[0].agent.dialog.as_ref().map(|d| &d.content)
        else {
            panic!("helper {idx} plan");
        };
        assert!(markdown.len() > 15_000);
    }
}

#[test]
fn cut_order_drops_ended_helpers_before_seated_helpers_and_holder_stripping_clears_helpers() {
    use mesimon_core::board::ExitReason;

    let dir = tempfile::tempdir().unwrap();
    let (mut d, _peer, ticket) = helped(dir.path());
    // Add an ended helper and verify crowded board drops ended helper first into helpers_omitted.
    let mut ended = d.board.sessions[0].clone();
    ended.id = uuid::Uuid::from_u128(0x4040);
    ended.role = Some("verifier".into());
    ended.tier = "opus".into();
    ended.set_state(SessionState::Exited { reason: ExitReason::Crashed });
    d.board.sessions.push(ended);

    let by = Principal::Local;
    let (mut reply, _) = d.control_browser_board(&by, true, false, false, false, HelperView::Read);
    if let Reply::Board { tickets, .. } = &mut reply {
        assert_eq!(tickets[0].helpers.len(), 2);
        let mut filler = tickets[0].clone();
        filler.id = ulid::Ulid(777).to_string();
        filler.key = "T-777".into();
        filler.agent = None;
        filler.stopped = None;
        filler.helpers.clear();
        filler.title.clear();
        tickets.insert(0, filler);
    }
    let bare = measure(&reply).unwrap();
    if let Reply::Board { tickets, .. } = &mut reply {
        // Push the reply 40 bytes past BOARD_MAX_BYTES so dropping the ended
        // helper (~180 bytes) fits the board while keeping the seated helper.
        tickets[0].title = "x".repeat(BOARD_MAX_BYTES - bare + 40);
    }
    assert!(measure(&reply).unwrap() > BOARD_MAX_BYTES);
    let bytes = d.fit_board(&mut reply, &HashSet::new()).unwrap();
    assert!(bytes <= BOARD_MAX_BYTES);
    if let Reply::Board { tickets, omitted, .. } = &reply {
        assert_eq!(*omitted, 0);
        let card = tickets.iter().find(|t| t.id == ticket.to_string()).unwrap();
        assert_eq!(card.helpers.len(), 1, "seated helper stays while ended helper goes");
        assert_eq!(card.helpers[0].name, "Review");
        assert_eq!(card.helpers_omitted, 1);
    }

    // Push past BOARD_MAX_BYTES again with no dialogs/permissions left: seated
    // helper row goes into helpers_omitted before dropping whole ticket cards.
    if let Reply::Board { tickets, .. } = &mut reply {
        let now_bytes = serde_json::to_vec(&tickets).unwrap().len();
        let grow = BOARD_MAX_BYTES.saturating_sub(bytes) + 60;
        let _ = now_bytes;
        tickets[0].title.push_str(&"y".repeat(grow));
    }
    let bytes2 = d.fit_board(&mut reply, &HashSet::new()).unwrap();
    assert!(bytes2 <= BOARD_MAX_BYTES);
    if let Reply::Board { tickets, omitted, .. } = &reply {
        assert_eq!(*omitted, 0, "seated helper row goes before whole cards");
        let card = tickets.iter().find(|t| t.id == ticket.to_string()).unwrap();
        assert!(card.helpers.is_empty());
        assert_eq!(card.helpers_omitted, 2);
    }

    // Daemon holder stripping: when another computer projects a ticket held by
    // this device, non-holder fields including `helpers` and `helpers_omitted`
    // are cleared so stale helper rows never leak onto another host's card.
    let me_hex = d.seat_me().unwrap().to_hex();
    let (Reply::Board { mut tickets, .. }, _) =
        d.control_browser_board(&by, true, false, false, false, HelperView::Read)
    else {
        panic!("board");
    };
    let mut held = tickets.remove(0);
    held.helpers_omitted = 1;
    assert!(!held.helpers.is_empty());
    d.project_holder(&mut held, Some("ffffffffffffffffffffffffffffffff"));
    assert_eq!(held.holder_device.as_deref(), Some(me_hex.as_str()));
    assert!(held.agent.is_none());
    assert!(held.stopped.is_none());
    assert!(held.helpers.is_empty());
    assert_eq!(held.helpers_omitted, 0);
}

fn negotiate(d: &mut Daemon, peer: &str, id: u64, answers: bool) {
    let snapshot = serde_json::from_value(serde_json::json!({
        "op":"snapshot", "answer_shown_v1":true, "helper_agents_v1":true,
        "helper_answers_v1":answers
    }))
    .unwrap();
    d.control_command(peer, cmd(d, id, snapshot));
    assert!(
        d.control.peers[peer].helpers
            == if answers { HelperView::Answers } else { HelperView::Read }
    );
}

fn approve(d: &mut Daemon, peer: &str, id: u64, shown: Option<String>) {
    let request = api::Request::Permission {
        ticket: d.board.session(HELPER).unwrap().ticket.to_string(),
        session: HELPER.to_string(),
        request: d.control.permissions[&HELPER].projection.request.clone(),
        decision: api::PermissionDecision::Allow,
        shown,
    };
    d.control_command(peer, cmd(d, id, request));
}

#[test]
fn a_pending_helper_delivery_follows_only_its_own_seat_and_policy() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, peer, ticket) = helped(dir.path());
    let phone = &d.control.peers[&peer];
    d.control.pending.insert(HELPER, Pending::new(phone.grant, phone.device, 1, ticket));
    assert!(d.control_delivery_stands(HELPER));
    d.board.ticket_mut(ticket).unwrap().execution_policy =
        mesimon_core::board::ExecutionPolicy::OwnerOnly;
    assert_eq!(d.delivery_block(HELPER), Some("board policy changed"));
    d.board.ticket_mut(ticket).unwrap().execution_policy = Default::default();
    d.board.sessions[0].id = uuid::Uuid::new_v4();
    assert!(!d.control_delivery_stands(HELPER), "another helper and the main agent remain");
}

#[test]
fn a_closed_phone_reopens_on_a_renewed_helper_permission_and_approves_once() {
    use crate::server::queued_person_push_tests::prompt_frame;
    use mesimon_core::road::Road;
    let dir = tempfile::tempdir().unwrap();
    let (mut d, peer, ticket) = helped(dir.path());
    d.control.online = true;
    d.board.sessions[0].set_state(SessionState::RequiresAction { reason: Reason::Permission });
    assert!(d.board.crown_holder().is_none());
    let connection = d.control.peers.remove(&peer).unwrap();
    let by =
        Principal::Paired { device: connection.device.to_hex(), grant: connection.grant.to_hex() };
    let frame = HookFrame {
        event: "PermissionRequest".into(),
        reason: Some("renew".into()),
        payload: serde_json::json!({"hook_event_name":"PermissionRequest","session_id":HELPER,
            "tool_name":"Bash","tool_input":{"command":"ls"}}),
        ..prompt_frame(HELPER, Road::Mod, "")
    };
    let (host, old) = UnixStream::pair().unwrap();
    d.control_permission_wait(frame.clone(), host);
    let shown = d.permission_shown(HELPER).unwrap();
    drop(old);
    d.control_expire_permissions();
    let (host, mut hook) = UnixStream::pair().unwrap();
    d.control_permission_wait(frame, host);
    d.control_expire_permissions();
    assert_eq!(d.permission_shown(HELPER).as_ref(), Some(&shown));
    assert!(d.control.peers.is_empty());
    d.control.peers.insert(peer.clone(), connection);
    negotiate(&mut d, &peer, 1, false);
    let card = |d: &Daemon| {
        let (Reply::TicketDetail { ticket }, _) = d.control_ticket_detail(
            &by,
            &ticket.to_string(),
            Some(&HELPER.to_string()),
            false,
            false,
            None,
            true,
            d.control.peers[&peer].helpers,
        ) else {
            panic!()
        };
        ticket.helpers[0].agent.permission.clone()
    };
    assert!(card(&d).is_none());
    approve(&mut d, &peer, 2, Some(shown.clone()));
    assert!(matches!(receipt(&d, 2), Reply::Rejected { .. }));
    negotiate(&mut d, &peer, 3, true);
    assert_eq!(card(&d).unwrap().shown.as_ref(), Some(&shown));
    approve(&mut d, &peer, 4, None);
    approve(&mut d, &peer, 5, Some("stale".into()));
    for id in [4, 5] {
        assert!(matches!(receipt(&d, id), Reply::Rejected { .. }));
    }
    d.board.ticket_mut(ticket).unwrap().execution_policy =
        mesimon_core::board::ExecutionPolicy::OwnerOnly;
    approve(&mut d, &peer, 6, Some(shown.clone()));
    assert!(matches!(receipt(&d, 6), Reply::Rejected { .. }));
    d.board.ticket_mut(ticket).unwrap().execution_policy = Default::default();
    approve(&mut d, &peer, 7, Some(shown));
    assert!(
        matches!(receipt(&d,7),Reply::Delivery {status,..} if status=="decision_sent"),
        "{:?}",
        receipt(&d, 7)
    );
    assert!(card(&d).is_none());
    assert_eq!(
        serde_json::from_reader::<_, api::PermissionDecision>(&mut hook).unwrap(),
        api::PermissionDecision::Allow
    );
}

#[test]
fn helper_approvals_recheck_the_seat_card_and_authority_at_delivery() {
    use crate::agents::codex::{Ask, AskKind};
    for kind in [SessionKind::Codex, SessionKind::Agy] {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, peer, ticket) = helped(dir.path());
        d.control.online = true;
        let connection = d.control.peers.remove(&peer).unwrap();
        d.board.sessions[0].kind = kind;
        d.board.sessions[0].set_state(SessionState::RequiresAction { reason: Reason::Permission });
        if kind == SessionKind::Codex {
            let ask = Ask {
                id: "9".into(),
                kind: AskKind::Approval {
                    what: "command".into(),
                    command: Some("/bin/zsh -lc ls".into()),
                    cwd: Some("/w".into()),
                    reason: None,
                    decisions: Vec::new(),
                },
            };
            d.control_codex_ask(HELPER, Some(&ask), None);
        } else {
            d.control.agy_calls.insert(
                HELPER,
                AgyCall {
                    id: "9".into(),
                    tool: "run_command".into(),
                    input: serde_json::json!({"CommandLine":"ls"}),
                    pending: true,
                    offered: false,
                },
            );
            d.control_offer_agy_permission(HELPER);
        }
        d.control_expire_permissions();
        let shown = d.permission_shown(HELPER).unwrap();
        d.control.peers.insert(peer.clone(), connection);
        negotiate(&mut d, &peer, 1, true);
        approve(&mut d, &peer, 2, Some(shown.clone()));
        approve(&mut d, &peer, 3, Some(shown));
        assert!(matches!(receipt(&d,3), Reply::Rejected {message} if message.contains("pending")));
        let walk = &d.control.dialog_deliveries[&HELPER];
        assert!(d.delivery_standing(HELPER, walk).is_some());
        assert_eq!(d.delivery_refused(HELPER, walk), None);
        d.board.sessions[0].pane_key = Some("new pane".into());
        assert!(d.delivery_standing(HELPER, walk).is_none());
        d.board.ticket_mut(ticket).unwrap().execution_policy =
            mesimon_core::board::ExecutionPolicy::OwnerOnly;
        assert!(d.delivery_refused(HELPER, walk).is_some());
        d.control_deliver_dialogs();
        assert!(
            matches!(receipt(&d,2),Reply::Delivery {status,..} if status=="rejected"),
            "{:?}",
            receipt(&d, 2)
        );
        assert!(d.control.dialog_deliveries.is_empty());
    }
}

#[test]
fn two_codex_seats_at_nine_require_the_right_pane_and_a_live_claim() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, peer, ticket) = helped(dir.path());
    let main = d.board.sessions[1].id;
    let offer = uuid::Uuid::new_v4();
    for s in &mut d.board.sessions {
        s.kind = SessionKind::Codex;
        s.codex_generation = Some(1);
        s.set_state(SessionState::RequiresAction { reason: Reason::Question });
        d.control.dialogs.insert(
            s.id,
            api::Dialog {
                request: "9".into(),
                shown: None,
                content: api::DialogContent::Questions {
                    questions: vec![api::Question {
                        question: "Include headers?".into(),
                        header: "CSV".into(),
                        multi_select: false,
                        options: ["Yes", "No"]
                            .map(|label| api::QuestionOption {
                                label: label.into(),
                                description: String::new(),
                            })
                            .to_vec(),
                    }],
                },
            },
        );
    }
    d.codex_bound.insert(
        HELPER,
        crate::server::codex_input::Seat {
            generation: 1,
            answer: Some(("9".into(), offer)),
            ..Default::default()
        },
    );
    let answer = |d: &mut Daemon, n, shown| {
        let req = api::Request::Dialog {
            ticket: ticket.to_string(),
            session: HELPER.to_string(),
            request: "9".into(),
            response: api::DialogAnswer::Choice { index: 0 },
            shown,
        };
        d.control_command(&peer, cmd(d, n, req));
    };
    let original = d.dialog_shown(HELPER);
    answer(&mut d, 1, original.clone());
    negotiate(&mut d, &peer, 2, true);
    let main_shown = d.dialog_shown(main);
    answer(&mut d, 3, main_shown.clone());
    answer(&mut d, 4, None);
    d.board.sessions[0].pane_key = Some("after wake".into());
    answer(&mut d, 5, original);
    let shown = d.dialog_shown(HELPER);
    *d.team_state_for_test() = Some(crate::team::state::TeamState::new(
        BoardId::random(),
        mesimon_team::wire::Role::Viewer,
        true,
        "owner".into(),
    ));
    answer(&mut d, 6, shown.clone());
    *d.team_state_for_test() = None;
    for n in [1, 3, 4, 5, 6] {
        assert!(matches!(receipt(&d, n), Reply::Rejected { .. }), "{n}: {:?}", receipt(&d, n));
    }
    assert!(d.control.dialog_deliveries.is_empty());
    answer(&mut d, 7, shown.clone());
    let pending = d.control.dialog_deliveries.get_mut(&HELPER).unwrap();
    pending.by_codex = Some(offer);
    pending.started = true;
    assert!(d.control_codex_answer_allowed(HELPER, offer));
    answer(&mut d, 8, shown);
    assert!(
        matches!(receipt(&d,8),Reply::Rejected {message} if message=="input is already pending")
    );
    assert!(!d.control_codex_answer_allowed(main, offer));
    assert_eq!(main_shown, d.dialog_shown(main));
    assert!(!d.control.dialog_deliveries.contains_key(&main));
    d.board.ticket_mut(ticket).unwrap().execution_policy =
        mesimon_core::board::ExecutionPolicy::OwnerOnly;
    assert!(!d.control_codex_answer_allowed(HELPER, offer));
    d.board.ticket_mut(ticket).unwrap().execution_policy = Default::default();
    d.board.sessions[0].pane_key = Some("another pane".into());
    assert!(!d.control_codex_answer_allowed(HELPER, offer));
    d.control_codex_answer_result(HELPER, crate::agents::codex::dispatch::Outcome::Refused);
    assert!(matches!(receipt(&d,7), Reply::Delivery {status,..} if status=="rejected"));
}
