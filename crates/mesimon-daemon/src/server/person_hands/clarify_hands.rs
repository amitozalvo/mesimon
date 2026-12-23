//! T-1633: the person's question back about a hand of words alone, at the
//! writer. It gives the hand to its agent (`waiting`, the card no longer
//! lit), and the agent's next raise in that conversation renews it under its id.
use super::*;

fn clarify(t: ulid::Ulid, id: &str, revision: u64, note: Option<&str>) -> Value {
    let mut a = json!({"id":id,"revision":revision,"kind":"clarify","text":"Which warehouse?"});
    if let Some(n) = note {
        a["note"] = json!(n);
    }
    json!({"cmd":"send_hand_answers","ticket":t,"operation":uuid::Uuid::new_v4(),"answers":[a]})
}

fn failed(actual: &Value, contains: &str) {
    assert_eq!(actual["resp"], "err", "{actual}");
    assert!(actual["message"].as_str().unwrap().to_lowercase().contains(contains), "{actual}");
}

/// A hand of words alone raised by `s`'s live conversation, its id.
fn plain(d: &mut Daemon, t: ulid::Ulid, s: uuid::Uuid, reason: &str) -> String {
    let r =
        d.edit_person_hand(&Principal::Agent { session: s }, t, Edit::Raise { reason, id: None });
    let Response::AgentHandReceipt { id, .. } = r else { panic!("{r:?}") };
    id
}

fn hand<'a>(d: &'a Daemon, t: ulid::Ulid, id: &str) -> &'a mesimon_core::person_hand::OpenHand {
    d.board.ticket(t).unwrap().open_hands.iter().find(|h| h.id == id).expect("open")
}

/// The question back arrived: the hand waits on its agent.
fn arrived(d: &mut Daemon, t: ulid::Ulid, id: &str) {
    let mut hands = d.board.ticket(t).unwrap().person_hands();
    hands.open_hands.iter_mut().find(|h| h.id == id).unwrap().details.status = "waiting".into();
    d.save_person_hands(t, hands).unwrap();
}

#[test]
fn a_question_back_gives_a_plain_hand_to_its_agent_and_its_raise_renews_it() {
    with_hand(|d, t, s| {
        d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        let id = plain(d, t, s, "Ship to the shop or the warehouse?");
        assert!(!hand(d, t, &id).conversation.is_empty(), "the raising conversation is kept");
        // A note goes with no question back; the question alone is taken.
        failed(&call(d, Principal::Local, clarify(t, &id, 0, Some("soon"))), "note");
        // Only a question back: a plain hand takes nothing else.
        let mut answer = clarify(t, &id, 0, None);
        answer["answers"][0]["kind"] = json!("answer");
        failed(&call(d, Principal::Local, answer), "lower");
        let sent = call(d, Principal::Local, clarify(t, &id, 0, None));
        assert_eq!(sent["status"], "queued", "{sent}");
        assert!(!hand(d, t, &id).needs_person(), "the card is no longer the person's");
        // Lowered once its words have arrived, never while on their way.
        let lower = json!({"cmd":"lower_hand_by_id","ticket":t,"hand":id});
        failed(&call(d, Principal::Local, lower), "on the way");
        // Arrived: the agent holds it; the same words raised again renew it.
        arrived(d, t, &id);
        let r = d.edit_person_hand(
            &Principal::Agent { session: s },
            t,
            Edit::Raise { reason: "Ship to the shop or the warehouse?", id: None },
        );
        let Response::AgentHandReceipt { id: again, status, .. } = r else { panic!("{r:?}") };
        assert_eq!((again.as_str(), status.as_str()), (id.as_str(), "renewed"));
        let h = hand(d, t, &id);
        assert!(h.needs_person() && h.history.len() == 1, "{h:?}");
        // The asker's own read says a waiting hand waits on it, and an open one does not.
        let read =
            mesimon_core::person_hand::for_asker(&d.board.ticket(t).unwrap().person_hands(), s, 0);
        assert!(read.iter().all(|h| h.get("status").is_none_or(|v| v != "waiting")), "{read:?}");
    });
}

#[test]
fn a_plain_hand_raised_before_its_conversation_was_kept_takes_no_question_back() {
    with_hand(|d, t, s| {
        d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        let id = plain(d, t, s, "Ship?");
        let mut hands = d.board.ticket(t).unwrap().person_hands();
        hands.open_hands.iter_mut().find(|h| h.id == id).unwrap().details.conversation.clear();
        d.save_person_hands(t, hands).unwrap();
        failed(&call(d, Principal::Local, clarify(t, &id, 0, None)), "conversation unknown");
        assert!(hand(d, t, &id).needs_person());
    });
}

#[test]
fn an_ask_renews_a_waiting_plain_hand_into_itself_and_new_words_renew_it_too() {
    with_hand(|d, t, s| {
        d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        for typed in [false, true] {
            let id = plain(d, t, s, &format!("Ship? {typed}"));
            assert_eq!(call(d, Principal::Local, clarify(t, &id, 0, None))["status"], "queued");
            arrived(d, t, &id);
            let renewed = if typed {
                call(
                    d,
                    Principal::Agent { session: s },
                    json!({"cmd":"agent_hand","operation":uuid::Uuid::new_v4(),
                        "reason":"Which warehouse?",
                        "ask":{"kind":"decision","why":"Both are open.","options":["North","South"]}}),
                )
            } else {
                let r = d.edit_person_hand(
                    &Principal::Agent { session: s },
                    t,
                    Edit::Raise { reason: "Ship to the north warehouse?", id: None },
                );
                let Response::AgentHandReceipt { id, status, .. } = r else { panic!("{r:?}") };
                json!({"id":id,"status":status})
            };
            assert_eq!(renewed["id"], json!(id), "{typed}: {renewed}");
            assert_eq!(renewed["status"], "renewed", "{typed}: {renewed}");
            let h = hand(d, t, &id);
            assert_eq!(h.ask.is_some(), typed);
            assert!(h.needs_person() && h.history.len() == 1, "{h:?}");
            // Lowered for the next round.
            if !typed {
                let lower = json!({"cmd":"agent_lower_hand","id":id});
                let done = call(d, Principal::Agent { session: s }, lower);
                assert_ne!(done["resp"], "err", "{done}");
            }
        }
    });
}

#[test]
fn a_crown_watching_since_the_raise_never_takes_its_renewal() {
    with_hand(|d, t, s| {
        d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        let id = plain(d, t, s, "Ship?");
        assert_eq!(call(d, Principal::Local, clarify(t, &id, 0, None))["status"], "queued");
        arrived(d, t, &id);
        // The crown watches the ticket now: a fresh raise would be its, but
        // the renewal of the person's hand stays the person's.
        let crown = ulid::Ulid::from(2u128);
        let mut holder = worker_ticket(crown, "TODO", "a");
        holder.short_key = "T-2".into();
        d.board.tickets.push(holder);
        d.board.crown = Some(crown);
        d.crown_watched.insert(t);
        let r = d.edit_person_hand(
            &Principal::Agent { session: s },
            t,
            Edit::Raise { reason: "Ship north?", id: None },
        );
        let Response::AgentHandReceipt { id: again, status, .. } = r else { panic!("{r:?}") };
        assert_eq!((again.as_str(), status.as_str()), (id.as_str(), "renewed"));
        assert!(hand(d, t, &id).needs_person());
        assert!(
            !d.crown_wakes.iter().any(|w| w.worker == SeatKey::primary(t)),
            "no crown wake for it"
        );
    });
}

#[test]
fn earlier_crown_plain_hand_renews_by_id_in_the_receiving_conversation() {
    with_hand(|d, t, s| {
        d.board.crown = Some(t);
        let id = plain(d, t, s, "Ship to the shop?");
        let count = d.board.ticket(t).unwrap().open_hands.len();
        let first = hand(d, t, &id).conversation.clone();
        d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        let now = d.hand_recipient(s).unwrap();
        assert_eq!(call(d, Principal::Local, clarify(t, &id, 0, None))["status"], "queued");
        let h = hand(d, t, &id);
        let words = mesimon_core::person_hand::compose_answer(h, &h.responses[0]);
        assert!(words.starts_with("From a previous conversation · plain hand"));
        assert!(words.contains("> Ship to the shop?\n\nThe person asks:\nWhich warehouse?"));
        arrived(d, t, &id);
        let r = d.edit_person_hand(
            &Principal::Agent { session: s },
            t,
            Edit::Raise { reason: "North warehouse.", id: Some(&id) },
        );
        assert!(
            matches!(&r, Response::AgentHandReceipt { id: renewed, status, .. }
            if status == "renewed" && renewed == &id),
            "{r:?}"
        );
        assert_eq!(d.board.ticket(t).unwrap().open_hands.len(), count);
        assert!(hand(d, t, &id).needs_person());
        assert_eq!(hand(d, t, &id).conversation, now.conversation);
        assert_eq!(hand(d, t, &id).history[0].conversation, first);
    });
}

#[test]
fn cleared_worker_raising_identical_plain_words_renews_its_waiting_hand() {
    with_hand(|d, t, s| {
        let reason = "Ship to the shop?";
        let id = plain(d, t, s, reason);
        assert_eq!(call(d, Principal::Local, clarify(t, &id, 0, None))["status"], "queued");
        arrived(d, t, &id);
        d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        assert_ne!(hand(d, t, &id).conversation, d.hand_recipient(s).unwrap().conversation);
        assert_eq!(plain(d, t, s, reason), id);
        assert!(hand(d, t, &id).needs_person());
    });
}

#[test]
fn no_id_raise_can_only_renew_an_earlier_crown_hand_with_identical_plain_words() {
    let decision = || {
        json!({"cmd":"agent_hand","operation":uuid::Uuid::new_v4(),
            "reason":"Rotate the relay key?",
            "ask":{"kind":"decision","why":"The key expires soon.","options":["Rotate","Wait"]}})
    };
    let plain = json!({"cmd":"agent_hand","reason":"Plain check: is the tap formula fine?"});
    for earlier in [vec![decision(), plain.clone()], vec![plain.clone()], vec![decision()]] {
        let mut typed_same_words = decision();
        typed_same_words["reason"] = plain["reason"].clone();
        for raise in [
            decision(),
            typed_same_words,
            plain.clone(),
            json!({"cmd":"agent_hand","reason":"New words"}),
        ] {
            with_hand(|d, t, s| {
                d.board.crown = Some(t);
                let mut ids = vec![];
                for request in &earlier {
                    let r = call(d, Principal::Agent { session: s }, request.clone());
                    assert_eq!(r["status"], "opened", "{r}");
                    ids.push(r["id"].as_str().unwrap().to_owned());
                }
                d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
                let now = d.hand_recipient(s).unwrap();
                for id in &ids {
                    let h = hand(d, t, id);
                    assert_ne!(h.conversation, now.conversation);
                    let question = clarify(t, id, h.revision, None);
                    let sent = call(d, Principal::Local, question);
                    assert_eq!(sent["status"], "queued", "{sent}");
                    arrived(d, t, id);
                    let h = hand(d, t, id);
                    assert_eq!(h.responses.last().unwrap().recipient.as_ref(), Some(&now));
                }

                let mut before = d.board.ticket(t).unwrap().person_hands();
                let r = call(d, Principal::Agent { session: s }, raise.clone());
                let mut after = d.board.ticket(t).unwrap().person_hands();
                let raised = after.open_hands.pop().unwrap();
                if raise == plain && earlier.contains(&plain) {
                    assert_eq!(r["status"], "renewed", "{r}");
                    let i =
                        before.open_hands.iter().position(|h| plain["reason"] == h.reason).unwrap();
                    assert_eq!(raised.id, before.open_hands.remove(i).id);
                } else {
                    assert_eq!(r["status"], "opened", "{earlier:?} then {raise}: {r}");
                    assert!(!ids.contains(&raised.id));
                }
                assert_eq!(after, before);
                assert_eq!(r["id"], raised.id);
                assert_eq!(raised.conversation, now.conversation);
                assert_eq!(raised.ask.is_some(), raise.get("ask").is_some());
                assert!(raised.needs_person());
            });
        }
    }
}
