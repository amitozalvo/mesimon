use super::*;
use crate::server::crownask::ledger_tests::{bed, Bed};
use serde_json::{json, Value};

fn worker(name: &str) -> Bed {
    let mut b = bed(name);
    b.d.board.sessions[0].started_by = Some(b.crown);
    b.d.board.sessions[0].claude_session_id = Some(b.seat);
    b
}

fn raise(b: &mut Bed, reason: &str) -> Response {
    b.d.agent_raise_hand(&Principal::Agent { session: b.seat }, b.worker, reason)
}

fn acknowledge(b: &mut Bed) {
    let telling = b.d.telling();
    let wakes = std::mem::take(&mut *b.d.crown_wakes);
    b.d.apply_telling(telling, &wakes);
}

fn told(b: &Bed) -> Option<String> {
    b.d.told_hand_view(b.crown, SeatKey::primary(b.worker)).map(|h| h.reason)
}

fn reload(b: &mut Bed) {
    let disk = store::load_ticket_by_key(&b.d.paths, "T-2").unwrap();
    *b.d.board.ticket_mut(b.worker).unwrap() = disk;
    let (ledger, notices, barred) = crownledger::load_or_recover(&b.d.paths);
    assert!(notices.is_empty() && !barred);
    b.d.restore_crown(ledger);
}

#[test]
fn plain_and_typed_crown_intake_enforce_scrubbed_byte_limits() {
    let mut b = worker("whole-bounds");
    let prefix = "a".repeat(399);
    let full = format!("{prefix}é{}", "b".repeat(3695));
    assert_eq!(full.len(), 4096);
    let raw = format!("\u{202e}{full}");
    let reply = b.d.handle_agent(
        b.seat,
        Command::AgentHand { reason: raw, id: None, edit: Default::default() },
    );
    assert!(matches!(reply, Response::AgentRaised { reason, .. } if reason == prefix));
    let seen = b.d.seen_token(b.worker);
    // The old preview was empty at the cut. Words beyond it cannot light a
    // previously blank card.
    assert!(matches!(raise(&mut b, &format!("{}tail", " ".repeat(400))), Response::Err { .. }));
    assert_eq!(b.d.seen_token(b.worker), seen);
    let options: Vec<_> = (0..9).map(|i| format!("{i}{}", "x".repeat(499))).collect();
    let typed = |options: Vec<String>| {
        serde_json::from_value(json!({
            "cmd":"agent_hand", "operation":uuid::Uuid::new_v4(), "reason":"Choose",
            "ask":{"kind":"decision","why":"For the release", "options":options}
        }))
        .unwrap()
    };
    for response in [raise(&mut b, &format!("{full}!")), b.d.handle_agent(b.seat, typed(options))] {
        assert!(matches!(response, Response::Err { message } if message.contains("4096")));
        assert_eq!(b.d.seen_token(b.worker), seen);
    }
    acknowledge(&mut b);
    assert_eq!(told(&b), Some(full));
    let choice = "x".repeat(500);
    let result = b.d.handle_agent(b.seat, typed(vec![choice.clone(), "later".into()]));
    assert!(matches!(result, Response::HandReceipt { .. }), "{result:?}");
    acknowledge(&mut b);
    assert_eq!(told(&b), Some(format!("Choose For the release · {choice} · later")));
}

#[test]
fn same_preview_late_ack_after_restart_cannot_lower_the_replacement() {
    let mut b = worker("whole-late");
    let prefix = "x".repeat(400);
    let a = format!("{prefix} first");
    let z = format!("{prefix} second");
    raise(&mut b, &a);
    let first = b.d.seen_token(b.worker);
    let delivery = serde_json::to_string(&(b.d.telling(), b.d.crown_wakes.to_vec())).unwrap();
    b.d.crown_wakes.clear();
    raise(&mut b, &z);
    assert_ne!(first, b.d.seen_token(b.worker));
    let second = b.d.seen_token(b.worker);
    raise(&mut b, &z);
    assert_eq!(second, b.d.seen_token(b.worker));
    b.d.persist_crown();
    reload(&mut b);
    let (telling, wakes): (Telling, Vec<CrownWake>) = serde_json::from_str(&delivery).unwrap();
    b.d.apply_telling(telling, &wakes);
    assert!(b.d.board.ticket(b.worker).unwrap().hand_raised());
    assert_eq!(told(&b), None);
    acknowledge(&mut b);
    assert_eq!(told(&b), Some(z));
}

#[test]
fn interrupted_telling_keeps_the_private_tail_before_and_after_ticket_clear() {
    let mut b = worker("whole-tell-crash");
    let reason = format!("{}Private recommendation", "x".repeat(400));
    raise(&mut b, &reason);
    let path = store::ticket_path(&b.d.paths, "T-2");
    let marked = std::fs::read(&path).unwrap();
    // Fail the preview clear after committing the private telling.
    let barrier = path.with_extension("tmp");
    std::fs::create_dir(&barrier).unwrap();
    acknowledge(&mut b);
    std::fs::remove_dir(&barrier).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), marked);
    reload(&mut b);
    assert_eq!(told(&b).as_deref(), Some(reason.as_str()));
    assert!(!b.d.board.ticket(b.worker).unwrap().hand_raised());
    reload(&mut b);
    assert_eq!(told(&b), Some(reason));
}

#[test]
fn refused_preview_save_retains_the_previous_occurrence_and_wake() {
    let mut b = worker("whole-raise-write");
    let a = "x".repeat(1000);
    raise(&mut b, &a);
    let first = b.d.seen_token(b.worker);
    let barrier = store::ticket_path(&b.d.paths, "T-2").with_extension("tmp");
    std::fs::create_dir(&barrier).unwrap();
    assert!(matches!(raise(&mut b, "replacement"), Response::Err { .. }));
    std::fs::remove_dir(barrier).unwrap();
    reload(&mut b);
    assert_eq!(b.d.seen_token(b.worker), first);
    acknowledge(&mut b);
    assert_eq!(told(&b), Some(a));
}

#[test]
fn legacy_preview_only_replays_exact_words_and_explicit_lower_discards_the_tail() {
    let mut b = worker("whole-legacy");
    let prefix = "a".repeat(400);
    let mut ticket = b.d.board.ticket(b.worker).unwrap().clone();
    ticket.raised = Some(mesimon_core::board::Raised {
        reason: prefix.clone(),
        for_crown: true,
        at: "@1".into(),
        by: format!("agent:{}", b.seat),
    });
    *b.d.board.ticket_mut(b.worker).unwrap() = ticket;
    let seen = b.d.seen_token(b.worker);
    raise(&mut b, &prefix);
    assert_eq!(seen, b.d.seen_token(b.worker));
    raise(&mut b, &format!("{prefix} tail"));
    assert_ne!(seen, b.d.seen_token(b.worker));
    b.d.lower_hand(b.worker);
    reload(&mut b);
    acknowledge(&mut b);
    assert_eq!(told(&b), None);
}

#[test]
fn interrupted_raise_intent_recovers_only_the_mark_saved_to_disk() {
    let mut b = worker("whole-intent");
    let prior = "prior".repeat(200);
    let next = "next".repeat(250);
    raise(&mut b, &prior);
    b.d.persist_crown();
    let path = b.d.paths.crown_file();
    let before: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let ticket = store::ticket_path(&b.d.paths, "T-2");
    let prior_mark = std::fs::read(&ticket).unwrap();
    raise(&mut b, &next);
    b.d.persist_crown();
    let after: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let worker = b.worker.to_string();
    assert!(after["open_hands"][&worker].is_object());
    let next_mark = std::fs::read(&ticket).unwrap();
    let mut staged = before;
    staged["preparing_hand"] = json!([b.worker, after["open_hands"][&worker]]);
    for (mark, expected) in [(&prior_mark, &prior), (&next_mark, &next)] {
        std::fs::write(&ticket, mark).unwrap();
        std::fs::write(&path, serde_json::to_vec(&staged).unwrap()).unwrap();
        reload(&mut b);
        acknowledge(&mut b);
        assert_eq!(told(&b).as_ref(), Some(expected));
    }
    // Same worker, second and first 400 bytes: the existing ticket already
    // satisfies the prepared projection. Its new private ID selects B.
    let replacement = format!("{}new tail", &prior[..400]);
    staged["preparing_hand"][1]["mark"] = staged["open_hands"][&worker]["mark"].clone();
    staged["preparing_hand"][1]["reason"] = json!(replacement);
    std::fs::write(&ticket, prior_mark).unwrap();
    std::fs::write(&path, serde_json::to_vec(&staged).unwrap()).unwrap();
    reload(&mut b);
    acknowledge(&mut b);
    assert_eq!(told(&b), Some(replacement));
}

#[test]
fn each_delayed_provider_receipt_restores_the_raise_it_delivered() {
    for road in ["mod", "codex", "agy", "returned"] {
        let mut b = worker(&format!("whole-road-{road}"));
        let prefix = "x".repeat(400);
        raise(&mut b, &format!("{prefix} first"));
        let telling = b.d.telling();
        let wakes = std::mem::take(&mut *b.d.crown_wakes);
        let text = "wake preview";
        let second = format!("{prefix} second");
        raise(&mut b, &second);

        let session = uuid::Uuid::from_u128(321);
        let pane = "100:%2";
        let mut seat = b.d.board.sessions[0].clone();
        seat.id = session;
        seat.ticket = b.crown;
        seat.kind = match road {
            "mod" => SessionKind::Claude,
            "agy" => SessionKind::Agy,
            _ => SessionKind::Codex,
        };
        seat.pane_key = Some(pane.into());
        b.d.board.sessions.push(seat);
        if road == "agy" {
            // Even the entire old-format comparison must match B: same session,
            // second, and preview. Only the private raise ID distinguishes it.
            let projection = b.d.board.ticket(b.worker).unwrap().raised.clone().unwrap();
            b.d.crown_agy_wakes.push(AgyWake {
                delivery: ulid::Ulid::new(),
                session,
                pane: pane.into(),
                text: text.into(),
                wakes,
                telling,
                hands: vec![(SeatKey::primary(b.worker), projection)],
                expires_ms: None,
                look: false,
                seen: AgyBox::Unread,
            });
        } else {
            *b.d.crown_wake_entering = Some(Entering {
                crown: b.crown,
                session,
                text: text.into(),
                wakes,
                telling,
                person_came: false,
                frame: (road == "mod").then(|| "submit".into()),
                pane: Some(pane.into()),
                expires_ms: None,
                parked: false,
            });
        }
        b.d.persist_crown();
        reload(&mut b);
        match road {
            "mod" => {
                b.d.take_crown_wake(session, "submit");
                assert_eq!(b.d.crown_wakes_taken.len(), 1);
            }
            "codex" => b.d.wake_entered(session),
            "agy" => {
                let frame = HookFrame {
                    session: session.to_string(),
                    pane: Some(pane.into()),
                    reason: None,
                    event: crate::agents::agy::PRE_INVOCATION.into(),
                    road: mesimon_core::road::Road::Hooks,
                    payload: json!({"invocationNum":0,"lastUserInput":text}),
                };
                assert!(b.d.ack_agy_crown_wake(session, &frame).is_some());
            }
            _ => assert!(b.d.wake_not_entered(session)),
        }
        assert!(b.d.board.ticket(b.worker).unwrap().hand_raised(), "{road}");
        assert_eq!(told(&b), None, "{road}");
        acknowledge(&mut b);
        assert_eq!(told(&b), Some(second), "{road}");
    }
}

#[test]
fn a_failed_private_write_neither_dispatches_a_raise_nor_clears_a_delivered_mark() {
    let mut b = worker("whole-private-write");
    let reason = "x".repeat(1000);
    raise(&mut b, &reason);
    let prior = b.d.seen_token(b.worker);
    let path = b.d.paths.crown_file();
    let barrier = path.with_extension("tmp");
    std::fs::create_dir(&barrier).unwrap();
    assert!(matches!(raise(&mut b, "replacement"), Response::Err { .. }));
    assert_eq!(b.d.seen_token(b.worker), prior);
    // A worker turn runs both operations even if the private clear fails.
    assert!(!b.d.lower_hand_on(SeatKey::primary(b.worker)));
    b.d.forget_told_hand(SeatKey::primary(b.worker));
    assert_eq!(b.d.seen_token(b.worker), prior);
    acknowledge(&mut b);
    assert!(b.d.board.ticket(b.worker).unwrap().hand_raised());
    assert!(matches!(b.d.lower_hand(b.worker), Response::Err { .. }));
    assert!(store::load_ticket_by_key(&b.d.paths, "T-2").unwrap().hand_raised());
    std::fs::remove_dir(barrier).unwrap();
    reload(&mut b);
    assert_eq!(told(&b), None);
    acknowledge(&mut b);
    assert_eq!(told(&b), Some(reason));
}

#[test]
fn an_explicit_lower_and_its_echoed_projection_never_publish_a_told_record() {
    let mut b = worker("whole-lower-echo");
    let reason = "private reason ".repeat(80);
    raise(&mut b, reason.trim());
    let ticket = store::ticket_path(&b.d.paths, "T-2");
    let preview = std::fs::read(&ticket).unwrap();
    assert!(matches!(b.d.lower_hand(b.worker), Response::Ok));
    // The sibling writes back the old public mark before the next ledger tick.
    std::fs::write(&ticket, preview).unwrap();
    reload(&mut b);
    assert!(!b.d.board.ticket(b.worker).unwrap().hand_raised());
    assert!(b.d.crown_wake_text().contains("hand since lowered"));
    acknowledge(&mut b);
    assert_eq!(told(&b), None);
}

#[test]
fn old_pending_and_told_ledgers_still_return_their_stored_preview() {
    let mut b = worker("whole-old-ledger");
    raise(&mut b, &"x".repeat(1000));
    let path = b.d.paths.crown_file();
    let mut legacy: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    legacy.as_object_mut().unwrap().remove("open_hands");
    legacy["wakes"][0].as_object_mut().unwrap().remove("hand_id");
    std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    reload(&mut b);
    let barrier = store::ticket_path(&b.d.paths, "T-2").with_extension("tmp");
    std::fs::create_dir(&barrier).unwrap();
    acknowledge(&mut b);
    std::fs::remove_dir(barrier).unwrap();
    reload(&mut b);
    let preview = "x".repeat(400);
    assert!(!b.d.board.ticket(b.worker).unwrap().hand_raised());
    assert_eq!(told(&b), Some(preview.clone()));

    // A told row written by the old daemon predates both ID and clear intent.
    let mut old_told = json!({"schema_version":2,"crown":b.crown,"hands":{}});
    old_told["hands"][b.worker.to_string()] = json!({"reason":preview,"told_ms":2});
    std::fs::write(&path, serde_json::to_vec(&old_told).unwrap()).unwrap();
    reload(&mut b);
    assert_eq!(told(&b), Some(preview));
}
