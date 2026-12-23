//! A phone reads and prompts a ticket's primary agent alone; a helper reaches
//! it through its raised hands (T-2033).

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

/// Every request naming a helper's session is refused with its name, and
/// nothing reaches the helper or the primary in its place.
#[test]
fn a_phone_request_naming_a_helper_is_refused_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, peer, ticket) = helped(dir.path());
    let (ticket, session) = (ticket.to_string(), HELPER.to_string());
    let ask = |mut v: serde_json::Value| -> api::Request {
        (v["ticket"], v["session"]) = (ticket.clone().into(), session.clone().into());
        serde_json::from_value(v).unwrap()
    };
    let queued = d.queued.len();
    let requests = [
        serde_json::json!({"op":"prompt","text":"hello","queued":true}),
        serde_json::json!({"op":"prompt","text":"hello","queued":false}),
        serde_json::json!({"op":"send_now"}),
        serde_json::json!({"op":"take_back"}),
        serde_json::json!({"op":"park"}),
        serde_json::json!({"op":"keys","text":"y"}),
        serde_json::json!({"op":"resume"}),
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
    // The reads answer the same words, never the primary's screen.
    for request in [serde_json::json!({"op":"preview"}), serde_json::json!({"op":"transcript"})] {
        let named = request_session(&ask(request)).unwrap().to_string();
        let refused = d.control_helper_refusal(&Principal::Local, &named);
        assert!(matches!(refused, Some(Reply::Rejected { .. })), "{refused:?}");
    }
    let primary = d.board.sessions[1].id.to_string();
    assert!(d.control_helper_refusal(&Principal::Local, &primary).is_none());
}

/// A mailed prompt that names a helper is refused and never queued at the
/// primary; one that names the primary goes to it.
#[test]
fn a_mailed_prompt_never_reaches_a_helper() {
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
    let Reply::Rejected { message } = mail(Some(&helper)) else { panic!("it was taken") };
    assert!(message.starts_with("Review is a helper"), "{message}");
    let taken = mail(Some(&primary));
    assert!(!matches!(taken, Reply::Rejected { .. }), "{taken:?}");
    let seats: Vec<_> = d.queued.iter().map(|q| q.key()).collect();
    assert_eq!(seats, [SeatKey::primary(ulid::Ulid::from_string(&ticket).unwrap())]);
}

/// A phone's alert is about the primary's state, and a ticket with only a
/// helper has none.
#[test]
fn a_helpers_state_pushes_no_alert() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, _, ticket) = helped(dir.path());
    d.control_awareness();
    let primary = api::Phase::of(&d.board.sessions[1].state);
    assert_eq!(d.control.phases.get(&ticket), Some(&primary));
    d.board.sessions.truncate(1);
    d.control.phases.clear();
    d.control_awareness();
    assert!(!d.control.phases.contains_key(&ticket));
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
