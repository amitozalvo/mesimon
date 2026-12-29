//! Exercise admission and dispatch on the writer, and read the sealed
//! response on the other end. No wall clock or network needed.
use super::*;
use serde_json::{json, Value};
use uuid::Uuid;

fn connect(b: &mut Bed) -> Channel {
    let (host, welcome) = Channel::host(
        b.d.control.stored.as_ref().unwrap().board,
        b.grant,
        b.d.control.incarnation,
        b.phone.public(),
        &b.host,
        json!({}),
        ObjectId::random(),
    )
    .unwrap();
    let peer = b.d.control.peers.get_mut(&b.peer).unwrap();
    peer.channel = host;
    peer.floor = peer.high + 1;
    Channel::client(&welcome, &b.phone).unwrap().0
}

fn send(b: &mut Bed, phone: &mut Channel, id: u64, operation: Option<Uuid>, request: Value) {
    let mut body =
        json!({"id":id, "incarnation":b.d.control.incarnation.to_hex(), "request":request});
    if let Some(op) = operation {
        body["operation"] = json!(op);
    }
    let record = phone.seal(&b.phone, body).unwrap();
    b.d.on_control(
        b.d.control.generation,
        NetEvent::Frame(Wire::Packet { peer: b.peer.clone(), record }),
    );
}

fn receive(b: &mut Bed, phone: &mut Channel, id: u64) -> Value {
    while !b.d.session_saves.idle() {
        b.d.sessions_saved(Ok(()));
    }
    while let Ok(wire) = b.wires.try_recv() {
        if let Wire::Packet { record, .. } = wire {
            let answer = phone.open(&record).unwrap();
            // Draining an idle queue can broadcast before the command reply.
            if answer["id"] == 0 && answer["reply"]["result"] == "awareness" {
                continue;
            }
            assert_eq!(answer["id"], id);
            return answer["reply"].clone();
        }
    }
    panic!(
        "no reply for {id}, receipts {:?}, peer present {}",
        b.d.control.receipts,
        b.d.control.peers.contains_key(&b.peer)
    )
}

fn create() -> Value {
    json!({"op":"create", "title":"One ticket"})
}

#[test]
fn each_write_dispatches_once_and_a_fresh_operation_reaches_its_handler() {
    let op = Uuid::new_v4();
    let input = json!({"id":"h","revision":1,"kind":"answer","text":"yes"});
    // These include refusals. Even a handler that cannot act on this board
    // must record its own command on a new ID, and no second slot on replay.
    let cases = [
        create(),
        json!({"op":"write_note","ticket":"t","text":"note"}),
        json!({"op":"tell_agent","ticket":"t","note":"n"}),
        json!({"op":"upload","offset":0,"data":"YQ=="}),
        json!({"op":"rename","ticket":"t","title":"Name"}),
        json!({"op":"move","ticket":"t","column":"TODO"}),
        json!({"op":"tag","ticket":"t","group":1}),
        json!({"op":"workspace","ticket":"t","worktree":true}),
        json!({"op":"archive","ticket":"t"}),
        json!({"op":"crown","ticket":"t","on":true}),
        json!({"op":"park","ticket":"t","session":"s"}),
        json!({"op":"start","ticket":"t"}),
        json!({"op":"resume","ticket":"t","session":"s"}),
        json!({"op":"prompt","ticket":"t","session":"s","text":"run"}),
        json!({"op":"send_now","ticket":"t","session":"s","entry":1}),
        json!({"op":"take_back","ticket":"t","session":"s","entry":1}),
        json!({"op":"keys","ticket":"t","session":"s","key":"escape"}),
        json!({"op":"permission","ticket":"t","session":"s","request":"r","decision":"deny"}),
        json!({"op":"dialog","ticket":"t","session":"s","request":"r","response":{"answer":"accept"}}),
        json!({"op":"lower_hand_by_id","ticket":"t","hand":"h"}),
        json!({"op":"answer_decision","ticket":"t","hand":"h","revision":1,"operation":op,"option":"yes"}),
        json!({"op":"answer_hand","ticket":"t","input":input,"operation":op}),
        json!({"op":"reply_hand","ticket":"t","input":input,"operation":op}),
        json!({"op":"proposal_skips","ticket":"t","hand":"h","revision":1,"digest":"d","target":{"kind":"group","group":0},"skip":true}),
        json!({"op":"apply_proposal","ticket":"t","hand":"h","revision":1,"digest":"d","review_stamp":"s","keep":[],"operation":op}),
        json!({"op":"reject_proposal","ticket":"t","hand":"h","revision":1,"digest":"d","operation":op}),
        json!({"op":"undo_proposal","ticket":"t","hand":"h","operation":op}),
        json!({"op":"dismiss_proposal","ticket":"t","hand":"h","revision":1}),
    ];
    assert_eq!(cases.len(), 28);
    for mut body in cases {
        let mut b = bed(&[]);
        let mut phone = connect(&mut b);
        send(&mut b, &mut phone, 1, Some(op), body.clone());
        let first = receive(&mut b, &mut phone, 1);
        send(&mut b, &mut phone, 2, Some(op), body.clone());
        assert_eq!(receive(&mut b, &mut phone, 2), first, "{body}");
        let fresh = Uuid::new_v4();
        if body.get("operation").is_some() {
            body["operation"] = json!(fresh);
        }
        send(&mut b, &mut phone, 3, Some(fresh), body.clone());
        let next = receive(&mut b, &mut phone, 3);
        let receipts = &b.d.control.receipts[&b.grant];
        assert!(
            receipts.contains_key(&1) && !receipts.contains_key(&2) && receipts.contains_key(&3),
            "{body}"
        );
        let ledger = &b.d.control.operations[&(b.phone.id(), b.grant)];
        assert_eq!((ledger[&op].command, ledger[&fresh].command), (1, 3), "{body}");
        if body["op"] == "create" {
            assert_eq!(first["result"], "created", "{first}");
            assert_ne!(first["ticket"], next["ticket"]);
        }
    }
}

#[test]
fn reconnect_preserves_the_first_receipt_but_not_across_grants() {
    let mut b = bed(&[]);
    let mut phone = connect(&mut b);
    let op = Uuid::new_v4();
    let count = b.d.board.tickets.len();
    send(&mut b, &mut phone, 1, Some(op), create());
    let first = receive(&mut b, &mut phone, 1);
    let mut phone = connect(&mut b);
    send(&mut b, &mut phone, 10, Some(op), create());
    assert_eq!(receive(&mut b, &mut phone, 10), first);
    send(&mut b, &mut phone, 11, Some(op), json!({"op":"create","title":"changed"}));
    assert_eq!(receive(&mut b, &mut phone, 11)["result"], "rejected");
    send(
        &mut b,
        &mut phone,
        12,
        Some(op),
        json!({"op":"undo_proposal","ticket":"t","hand":"h","operation":Uuid::new_v4()}),
    );
    assert_eq!(receive(&mut b, &mut phone, 12)["message"], "operation does not match the request");
    b.d.control.withheld.insert(b.phone.id());
    send(&mut b, &mut phone, 13, Some(op), create());
    assert_eq!(receive(&mut b, &mut phone, 13)["result"], "revoked");
    assert_eq!(b.d.board.tickets.len(), count + 1);
    b.d.control.withheld.clear();
    // No envelope ID on a legacy phone, even with the very same body.
    send(&mut b, &mut phone, 14, None, create());
    assert_ne!(receive(&mut b, &mut phone, 14)["ticket"], first["ticket"]);
    assert_eq!(b.d.board.tickets.len(), count + 2);
    b.d.control_revoke(b.grant);
    assert!(b.d.control.operations.is_empty());
}

#[test]
fn live_and_mailed_prompts_share_one_delivery_and_status_follows_the_original() {
    let mut b = bed(&[]);
    let (session, ticket) = mailed_words(&mut b);
    let grant = b.d.control.stored.as_ref().unwrap().grants[0].clone();
    let mut phone = connect(&mut b);
    let op = Uuid::new_v4();
    let body = json!({"op":"prompt","ticket":ticket,"session":session,"text":"continue"});
    send(&mut b, &mut phone, 1, Some(op), body.clone());
    let first = receive(&mut b, &mut phone, 1);
    assert_eq!(first["status"], "queued", "{first}");
    assert_eq!(first["replaced"]["by"], "you");
    let prompt = api::MailPrompt {
        operation: Some(op),
        ticket: ticket.to_string(),
        session: Some(session.to_string()),
        text: "continue".into(),
        written_at: 0,
    };
    let envelope = ObjectId::random();
    let (reply, applied) = b.d.control_filed_prompt(&grant, envelope, prompt.clone());
    assert!(!applied);
    assert_eq!(serde_json::to_value(reply).unwrap(), first);
    assert_eq!(b.d.control.pending[&session].command, 1);
    let cancel = b.d.control_cancel_kept(session, false).unwrap();
    assert!(
        matches!(b.d.control.receipt(b.grant,b.phone.id(),1), Reply::Delivery {status,..} if status=="rejected")
    );
    b.d.control_restore(cancel);
    assert_eq!(serde_json::to_value(b.d.control.receipt(b.grant, b.phone.id(), 1)).unwrap(), first);
    b.d.control_submitted(session);
    send(&mut b, &mut phone, 2, Some(op), body);
    let replay = receive(&mut b, &mut phone, 2);
    assert_eq!(replay["status"], "submitted");
    assert_eq!(replay["replaced"], first["replaced"]);
    for id in [1, 2] {
        send(&mut b, &mut phone, id + 2, None, json!({"op":"status","command":id}));
        let current = receive(&mut b, &mut phone, id + 2);
        assert_eq!(current["status"], "submitted");
        assert_eq!(current["replaced"], first["replaced"]);
    }
    let changed = api::MailPrompt { text: "different".into(), ..prompt.clone() };
    let (reply, applied) = b.d.control_filed_prompt(&grant, ObjectId::random(), changed);
    assert!(!applied && matches!(reply, Reply::Rejected { .. }));
    let fresh = api::MailPrompt { operation: Some(Uuid::new_v4()), ..prompt };
    assert!(b.d.control_filed_prompt(&grant, ObjectId::random(), fresh.clone()).1);
    assert!(!b.d.control_filed_prompt(&grant, ObjectId::random(), fresh).1);
}

fn slot(b: &mut Bed, command: u64, status: &str) -> Uuid {
    live_slot(b, command, status, create())
}

fn live_slot(b: &mut Bed, command: u64, status: &str, body: Value) -> Uuid {
    let op = Uuid::new_v4();
    let cmd = api::Command {
        id: command,
        incarnation: b.d.control.incarnation.to_hex(),
        operation: Some(op),
        request: serde_json::from_value(body).unwrap(),
    };
    let write = operations::Write::live(&cmd).unwrap().unwrap();
    let reply = Reply::delivery(status);
    let mut entry = operations::Entry::new(write, command, false);
    entry.alias(command + 10000);
    b.d.control.operations.entry((b.phone.id(), b.grant)).or_default().insert(op, entry);
    b.d.control.remember(b.grant, command, reply);
    op
}

fn pressure(b: &mut Bed) -> Uuid {
    let oldest = slot(b, 100, "submitted");
    for i in 101..=228 {
        slot(b, i, "submitted");
    }
    oldest
}

fn status(b: &Bed, command: u64) -> Value {
    serde_json::to_value(b.d.control.receipt(b.grant, b.phone.id(), command)).unwrap()
}

#[test]
fn save_barrier_holds_replays_and_failure_replaces_provisional_receipts() {
    let mut b = bed(&[]);
    let mut phone = connect(&mut b);
    let op = Uuid::new_v4();
    // Dirty the session tracked by persist_sessions. Deliver its result
    // explicitly, after the duplicate has also reached the writer.
    b.d.board.sessions[0].pending_submit = true;
    send(&mut b, &mut phone, 1, Some(op), create());
    send(&mut b, &mut phone, 2, Some(op), create());
    assert!(!b.d.session_saves.idle());
    assert!(!b.wires.try_iter().any(|w| matches!(w, Wire::Packet { .. })));
    pressure(&mut b);
    assert!(b.d.control.operations[&(b.phone.id(), b.grant)][&op].saving);
    b.d.sessions_saved(Err("save failed".into()));
    let failed = receive(&mut b, &mut phone, 1);
    assert_eq!(failed["message"], "save failed");
    assert_eq!(receive(&mut b, &mut phone, 2), failed);
    assert_eq!(status(&b, 2), failed);
    send(&mut b, &mut phone, 3, Some(op), create());
    assert_eq!(receive(&mut b, &mut phone, 3), failed);
    assert_eq!(status(&b, 3), failed);
}

#[test]
fn only_settled_writes_age_out_and_the_last_bridge_report_reaches_aliases() {
    let desk = DeviceKeys::generate();
    let (mut b, desk_board, id, frame) = phone_submit(&desk);
    assert!(take(&mut b.d, &current(&desk, desk_board)));
    answer_until_live(&mut b);
    let device = b.phone.id();
    let grant = b.grant;
    let ticket = b.d.board.sessions[0].ticket;
    let bridge = slot(&mut b, 11, "awaiting_delivery");
    assert_eq!(polled(&mut b, id), vec![frame.clone()]);
    polled_after(&mut b, id, Some(&frame));
    assert_eq!(status(&b, 10011)["status"], "submitted");
    b.d.control.starts.insert(ticket, StartWait { device, grant, command: 12, session: Some(id) });
    let start = slot(&mut b, 12, "starting");
    b.d.control.dialog_deliveries.insert(
        id,
        DialogDelivery::new(
            Deliverer::Phone { device, grant, command: 13 },
            ticket,
            "ask".into(),
            DeliveryAnswer::Dialog(api::DialogAnswer::Accept),
            ONE_WALK,
        ),
    );
    let dialog = slot(&mut b, 13, "awaiting_delivery");
    b.d.control.pending.insert(id, Pending::new(grant, device, 14, ticket));
    let prompt = slot(&mut b, 14, "queued");
    let expired = pressure(&mut b);
    let ledger = &b.d.control.operations[&(device, grant)];
    assert_eq!(ledger.len(), 128 + 4);
    assert!(!ledger.contains_key(&expired));
    for op in [bridge, start, dialog, prompt] {
        assert!(ledger.contains_key(&op));
    }
    let pending = b.d.control.dialog_deliveries.remove(&id).unwrap();
    b.d.control_settle_dialog(id, pending, "answered", None, "");
    b.d.board.sessions[0].state = SessionState::Running;
    b.d.board.sessions[0].pending_submit = false;
    b.d.control_follow_starts();
    b.d.control_submitted(id);
    submit_report(&mut b, id, &frame, "dropped", "blocked by a hook");
    for command in 400..800 {
        b.d.control.remember(grant, command, Reply::Changed);
    }
    for (id, expected) in [(11, "rejected"), (12, "started"), (13, "answered"), (14, "submitted")] {
        assert_eq!(status(&b, id)["status"], expected);
        assert_eq!(status(&b, id + 10000)["status"], expected);
    }
    assert_eq!(b.d.control.operations[&(device, grant)].len(), 128);
    assert!(matches!(b.d.control.receipts[&grant].get(&799), Some(Reply::Changed)));
}

#[test]
fn envelope_is_optional_and_read_requests_never_allocate_operations() {
    for request in [
        create(),
        json!({"op":"status","command":1}),
        json!({"op":"foreground","ticket":null}),
        json!({"op":"snapshot"}),
    ] {
        let legacy = json!({"incarnation":"a","id":1,"request":request});
        let mut command: api::Command = serde_json::from_value(legacy).unwrap();
        assert!(command.operation.is_none());
        assert!(serde_json::to_value(&command).unwrap().get("operation").is_none());
        command.operation = Some(Uuid::new_v4());
        assert_eq!(operations::Write::live(&command).is_ok(), request["op"] == "create");
    }
    let letter: api::MailPrompt = serde_json::from_value(json!({"ticket":"a","text":"b"})).unwrap();
    assert!(serde_json::to_value(letter).unwrap().get("operation").is_none());
}

#[test]
fn another_pair_can_use_the_same_operation_and_disable_clears_both() {
    let mut b = bed(&[]);
    let mut phone = connect(&mut b);
    let op = Uuid::new_v4();
    send(&mut b, &mut phone, 1, Some(op), create());
    let first = receive(&mut b, &mut phone, 1);
    let old_grant = b.grant;
    b.phone = DeviceKeys::generate();
    b.grant = BoardId::random();
    let stored = b.d.control.stored.as_mut().unwrap();
    stored.grants.push(Grant {
        push: Default::default(),
        id: b.grant,
        device: b.phone.id(),
        public: b.phone.public(),
        ..stored.grants[0].clone()
    });
    b.d.control.effective.as_mut().unwrap().insert(b.phone.id());
    let peer = b.d.control.peers.get_mut(&b.peer).unwrap();
    peer.grant = b.grant;
    peer.device = b.phone.id();
    peer.high = 0;
    let mut phone = connect(&mut b);
    send(&mut b, &mut phone, 1, Some(op), create());
    let second = receive(&mut b, &mut phone, 1);
    assert_eq!(second["result"], "created");
    assert_ne!(first["ticket"], second["ticket"]);
    assert_eq!(b.d.control.operations.len(), 2);
    b.d.control_revoke(old_grant);
    send(&mut b, &mut phone, 2, Some(op), create());
    assert_eq!(receive(&mut b, &mut phone, 2), second);
    assert!(matches!(b.d.control_local(LocalAction::Disable), Response::Mesophon { .. }));
    assert!(b.d.control.operations.is_empty());
}

#[test]
fn start_replay_reports_the_failed_worktree_cut() {
    let mut b = bed(&[]);
    // Start has returned Provisioning. No child process is needed to fail the cut.
    let ticket = ulid::Ulid::new();
    let body = json!({"op":"start","ticket":ticket,"prompt":"Fix login"});
    b.d.control.starts.insert(
        ticket,
        StartWait { device: b.phone.id(), grant: b.grant, command: 1, session: None },
    );
    let op = live_slot(&mut b, 1, "provisioning", body.clone());
    let mut phone = connect(&mut b);
    send(&mut b, &mut phone, 2, Some(op), body.clone());
    assert_eq!(receive(&mut b, &mut phone, 2)["status"], "provisioning");
    b.d.worktrees.insert(
        ticket,
        crate::worktree::Binding::new(
            Default::default(),
            "branch".into(),
            String::new(),
            String::new(),
            BindingStatus::Error { stage: "checkout".into(), message: "disk full".into() },
        ),
    );
    b.d.control_follow_starts();
    let mut phone = connect(&mut b);
    send(&mut b, &mut phone, 3, Some(op), body);
    let replay = receive(&mut b, &mut phone, 3);
    assert_eq!(replay["result"], "rejected");
    assert_eq!(replay["message"], "the worktree could not be made: disk full");
    assert_eq!(status(&b, 2), replay);
    assert_eq!(status(&b, 3), replay);
}

#[test]
fn a_dialog_retry_reports_unknown_with_the_settlement_reason() {
    let mut b = bed(&[]);
    let (session, ticket) = mailed_words(&mut b);
    b.d.control_cancel(session);
    b.d.control.dialogs.insert(
        session,
        serde_json::from_value(json!({
            "request":"question","kind":"questions","questions":[{
                "question":"Choose","header":"Color","options":[
                    {"label":"Blue","description":"Ocean"},{"label":"Red","description":"Fire"}]}]
        }))
        .unwrap(),
    );
    let body = json!({"op":"dialog","session":session,"ticket":ticket,"request":"question","response":{"answer":"choice","index":0}});
    let mut phone = connect(&mut b);
    let op = Uuid::new_v4();
    send(&mut b, &mut phone, 1, Some(op), body.clone());
    let pending = receive(&mut b, &mut phone, 1);
    assert_eq!(pending["status"], "awaiting_delivery", "{pending}");
    let delivery = b.d.control.dialog_deliveries.remove(&session).unwrap();
    b.d.control_settle_dialog(session, delivery, "unknown", Some("label_wrapped".into()), "");
    let mut phone = connect(&mut b);
    send(&mut b, &mut phone, 2, Some(op), body.clone());
    let replay = receive(&mut b, &mut phone, 2);
    assert_eq!(replay["status"], "unknown");
    assert_eq!(replay["reason"], "label_wrapped");
    assert_eq!(status(&b, 2), replay);
    send(&mut b, &mut phone, 3, Some(Uuid::new_v4()), body);
    assert_eq!(receive(&mut b, &mut phone, 3), pending);
}

fn prompt_retry(b: &mut Bed, idle: bool) -> (api::MailPrompt, Value) {
    let (session, ticket) = mailed_words(b);
    if idle {
        let agent = &mut b.d.board.sessions[0];
        agent.state = SessionState::Idle { stop_reason: StopReason::EndTurn };
        agent.kind = SessionKind::Claude;
        agent.road = mesimon_core::road::Road::Mod;
        agent.pending_submit = false;
        b.d.modroad.seat_bridge(session, &["submit", "fill"]);
    }
    let mut phone = connect(b);
    let op = Uuid::new_v4();
    send(
        b,
        &mut phone,
        1,
        Some(op),
        json!({"op":"prompt","ticket":ticket,"session":session,"text":"continue"}),
    );
    let first = receive(b, &mut phone, 1);
    let prompt = api::MailPrompt {
        operation: Some(op),
        ticket: ticket.to_string(),
        session: Some(session.to_string()),
        text: "continue".into(),
        written_at: 0,
    };
    (prompt, first)
}

fn retry_by_mail(b: &mut Bed, prompt: &api::MailPrompt) -> Value {
    let grant = b.d.control.stored.as_ref().unwrap().grants[0].clone();
    let envelope = ObjectId::random();
    let (reply, applied) = b.d.control_filed_prompt(&grant, envelope, prompt.clone());
    assert!(!applied);
    let answer = serde_json::to_value(reply).unwrap();
    assert_eq!(serde_json::to_value(b.d.control_answered(envelope).unwrap()).unwrap(), answer);
    answer
}

#[test]
fn an_idle_prompt_is_acknowledged_as_queued_by_mail_before_and_after_submission() {
    let mut b = bed(&[]);
    let (prompt, first) = prompt_retry(&mut b, true);
    assert_eq!(first["status"], "awaiting_delivery", "{first}");
    let session = b.d.board.sessions[0].id;
    let waiting = retry_by_mail(&mut b, &prompt);
    b.d.control_submitted(session);
    let submitted = retry_by_mail(&mut b, &prompt);
    assert_eq!(submitted["status"], "queued");
    assert_eq!(submitted["replaced"], first["replaced"]);
    assert_eq!(waiting, submitted);
    assert_eq!(status(&b, 1)["status"], "submitted");
    assert!(b.d.queued.is_empty());
}

#[test]
fn a_cancelled_prompt_is_refused_by_mail_instead_of_losing_the_words() {
    let mut b = bed(&[]);
    let (prompt, first) = prompt_retry(&mut b, false);
    assert_eq!(first["status"], "queued");
    let session = b.d.board.sessions[0].id;
    b.d.control_cancel(session);
    assert_eq!(status(&b, 1)["status"], "rejected");
    let refused = retry_by_mail(&mut b, &prompt);
    assert_eq!(refused["result"], "rejected");
    assert_eq!(refused["message"], "prompt was not delivered");
    assert!(b.d.queued.is_empty());
    let grant = b.d.control.stored.as_ref().unwrap().grants[0].clone();
    let fresh = api::MailPrompt { operation: Some(Uuid::new_v4()), ..prompt };
    assert!(b.d.control_filed_prompt(&grant, ObjectId::random(), fresh).1);
}

#[test]
fn mail_preserves_uncertainty_and_refusals_without_claiming_a_queue() {
    let mut b = bed(&[]);
    let (prompt, _) = prompt_retry(&mut b, false);
    let session = b.d.board.sessions[0].id;
    b.d.control_unconfirmed(session);
    assert_eq!(retry_by_mail(&mut b, &prompt), status(&b, 1));
    for reply in [Reply::Rejected { message: "disk full".into() }, Reply::Revoked] {
        b.d.control.remember(b.grant, 1, reply);
        assert_eq!(retry_by_mail(&mut b, &prompt), status(&b, 1));
    }
    b.d.control.remember(
        b.grant,
        1,
        Reply::Delivery {
            status: "rejected".into(),
            reason: Some("not pasted".into()),
            replaced: None,
        },
    );
    assert_eq!(retry_by_mail(&mut b, &prompt), json!({"result":"rejected","message":"not pasted"}));
}

#[cfg(test)]
mod web_push {
    use super::*;
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
    use mesimon_core::person_hand::OpenHand;
    const AUTH: &str = "BTBZMqHH6r4Tts7J_aSIgg";
    const POINT: &str =
        "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";

    fn configure(sub: ObjectId, revision: u64) -> Value {
        json!({
            "op": "push_configure", "subscription_id": sub.to_hex(),
            "p256dh": POINT, "auth": AUTH, "expected_revision": revision
        })
    }
    fn publish(b: &mut Bed) {
        b.d.on_control(
            b.d.control.generation,
            NetEvent::Frame(Wire::Published { devices: Some(vec![b.phone.id()]) }),
        );
    }
    fn setup() -> (Bed, Channel, ObjectId) {
        let mut b = bed(&[]);
        b.d.board.sessions.clear();
        b.d.board.tickets = vec![bare_ticket(ulid::Ulid(1), "T-1", "First")];
        b.d.control.origin = "https://remote.example".into();
        b.d.control.push.connect(true);
        b.d.control_publish();
        let Wire::PushHost { grants, devices, .. } = b.wires.try_recv().unwrap() else { panic!() };
        assert_eq!(devices, [b.phone.id()]);
        assert_eq!(grants.len(), 1);
        assert_eq!(grants[0].grant, b.grant);
        publish(&mut b);
        let mut phone = connect(&mut b);
        let sub = ObjectId::random();
        send(&mut b, &mut phone, 1, Some(Uuid::new_v4()), configure(sub, 0));
        let r = receive(&mut b, &mut phone, 1);
        assert_eq!(r["revision"], 1, "{r}");
        assert_eq!(r["hide_details"], false);
        assert_eq!(r["finished_turns"], false);
        (b, phone, sub)
    }
    fn tick(b: &mut Bed, now: u64) -> Option<(ObjectId, String, String)> {
        b.d.push_tick(now);
        let mut sent = None;
        for wire in b.wires.try_iter() {
            if let Wire::PushSend { id, device, grant, topic, body, ttl, urgency, .. } = wire {
                assert!(sent.is_none());
                assert_eq!(device, b.phone.id());
                assert_eq!(grant, b.grant);
                assert_eq!(topic.len(), 22);
                assert_eq!(B64.decode(&topic).unwrap().len(), 16);
                assert_eq!(B64.decode(body).unwrap().len(), 2048);
                assert_eq!(ttl, 86400);
                sent = Some((id, topic, urgency));
            }
        }
        sent
    }

    #[test]
    fn sealed_only_validated_and_never_shared() {
        let (mut b, mut phone, sub) = setup();
        let mut req = configure(sub, 0);
        assert!(api::read_letter(req.clone()).is_none());
        req["title"] = json!("not a ticket");
        assert!(api::read_letter(req).is_none());
        let debug =
            format!("{:?}", serde_json::from_value::<api::Request>(configure(sub, 0)).unwrap());
        let seat = serde_json::to_string(&b.d.control_seat_snapshot()).unwrap();
        for secret in [AUTH, POINT] {
            assert!(!debug.contains(secret) && !seat.contains(secret))
        }
        for (i, (field, bad)) in [
            ("p256dh", B64.encode([4; 65])),
            ("p256dh", String::new()),
            ("auth", B64.encode([7; 17])),
            ("auth", "a".repeat(4096)),
            ("subscription_id", "1".into()),
        ]
        .into_iter()
        .enumerate()
        {
            let mut req = configure(ObjectId::random(), 1);
            req[field] = json!(bad);
            let id = i as u64 + 2;
            send(&mut b, &mut phone, id, None, req);
            assert_eq!(receive(&mut b, &mut phone, id)["result"], "rejected");
        }
        send(&mut b, &mut phone, 10, None, configure(ObjectId::random(), 0));
        assert_eq!(receive(&mut b, &mut phone, 10)["message"], "stale");
        let old = b.d.paths.state_dir.clone();
        b.d.paths.state_dir = old.join("mesophon.json");
        send(&mut b, &mut phone, 11, None, configure(ObjectId::random(), 1));
        assert_eq!(receive(&mut b, &mut phone, 11)["result"], "rejected");
        b.d.paths.state_dir = old;
        send(&mut b, &mut phone, 12, None, json!({"op":"push_status"}));
        assert_eq!(receive(&mut b, &mut phone, 12)["subscription_id"], sub.to_hex());
    }

    #[test]
    fn parked_hand_at_ten_seconds_and_snooze_fold_at_twenty_even_without_a_peer() {
        let (mut b, _, _) = setup();
        b.d.control.peers.clear();
        let t = &mut b.d.board.tickets[0];
        t.open_hands.push(OpenHand {
            id: "h".into(),
            reason: "Keep rows?".into(),
            ..Default::default()
        });
        let id = t.id;
        b.d.board.sessions.push(SessionRecord::new(
            Uuid::new_v4(),
            SessionKind::Claude,
            id,
            vec![],
            "/".into(),
            SessionState::Running,
        ));
        assert!(tick(&mut b, 0).is_none());
        b.d.board.sessions[0].state = SessionState::Sleeping;
        assert!(tick(&mut b, 10_000).is_none());
        let mut t = bare_ticket(ulid::Ulid(2), "T-2", "No agent");
        t.woke_at = Some("@1".into());
        b.d.board.tickets.push(t);
        assert!(tick(&mut b, 19_999).is_none());
        let (id, _, urgency) = tick(&mut b, 20_000).unwrap();
        assert_eq!(urgency, "high");
        assert!(tick(&mut b, 21_000).is_none());
        b.d.push_result(id, "accepted", None, 21_000);
        assert!(tick(&mut b, 22_000).is_none());
        assert!(tick(&mut b, 50_000).is_none());
        b.d.board.tickets[0].open_hands.push(OpenHand { id: "new".into(), ..Default::default() });
        tick(&mut b, 51_000);
        assert!(tick(&mut b, 71_000).is_some());
    }

    #[test]
    fn only_the_current_holder_sends_even_when_the_local_agent_is_parked() {
        use mesimon_core::team::{SharedSeatPresence, SharedSeatRun};
        let (mut b, _, _) = setup();
        let desk = DeviceKeys::generate();
        let sibling = desk.id().to_hex();
        let ticket = b.d.board.tickets[0].id;
        b.d.board.tickets[0]
            .open_hands
            .push(OpenHand { id: "parked".into(), ..Default::default() });
        b.d.board.sessions.push(SessionRecord::new(
            Uuid::new_v4(),
            SessionKind::Claude,
            ticket,
            vec![],
            "/".into(),
            SessionState::Sleeping,
        ));
        let state = b.d.team_state_for_test().as_mut().unwrap();
        state.verified_owners.insert(sibling.clone(), desk.public());
        state.seat_presence.insert(
            sibling.clone(),
            SharedSeatPresence {
                host: sibling.clone(),
                tickets: vec![SharedSeatRun {
                    ticket,
                    since_ms: 5,
                    has_session: true,
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        assert!(!b.d.control_live(), "an unknown reader holds service");
        b.d.control.seat.hosts.push(host_entry(&desk, BoardId::random(), &[]));
        assert!(b.d.control_live());
        assert_eq!(b.d.seat_holder(ticket), Some((sibling.clone(), 5)));
        assert_eq!(b.d.seat_siblings(), [sibling]);
        assert!(tick(&mut b, 0).is_none());
        assert!(tick(&mut b, 20_000).is_none());
        b.d.team_state_for_test().as_mut().unwrap().seat_held_since.insert(ticket, 6);
        assert_eq!(b.d.seat_holder(ticket), Some((b.host.id().to_hex(), 6)));
        assert!(tick(&mut b, 21_000).is_none());
        assert!(tick(&mut b, 41_000).is_some());
    }

    #[test]
    fn focus_and_recent_activity_must_be_on_the_same_client_of_this_board() {
        let (mut b, _, _) = setup();
        let (mut other, _, _) = setup();
        for board in [&mut b, &mut other] {
            board.d.board.tickets[0].woke_at = Some("@1".into());
        }
        for client in [1, 2] {
            b.d.subscribers.insert(client, std::sync::mpsc::sync_channel(1).0);
        }
        let active = b.d.presence.hello(1);
        let idle = b.d.presence.hello(2);
        let pulse = |b: &mut Bed, focused| {
            assert!(matches!(
                b.d.report_presence(3, active, focused, Some(100), None),
                Response::Ok
            ));
            assert!(matches!(
                b.d.report_presence(4, idle, true, Some(120_000), None),
                Response::Ok
            ));
        };
        let now = now_ms();
        assert!(tick(&mut b, now - 20_000).is_none());
        assert!(tick(&mut other, now - 20_000).is_none());
        pulse(&mut b, true);
        assert!(tick(&mut b, now_ms()).is_none());
        assert!(tick(&mut other, now).is_some());
        pulse(&mut b, false);
        let away = now_ms();
        assert!(tick(&mut b, away).is_none());
        assert!(tick(&mut b, away + 19_999).is_none());
        assert!(tick(&mut b, away + 20_000).is_some());
    }

    #[test]
    fn finished_turn_retries_the_persisted_topic_after_reconnect_only_once_republished() {
        use mesimon_core::board::{Confidence, StopReason};
        let (mut b, mut phone, sub) = setup();
        let mut req = configure(sub, 1);
        req["finished_turns"] = json!(true);
        send(&mut b, &mut phone, 2, Some(Uuid::new_v4()), req);
        assert_eq!(receive(&mut b, &mut phone, 2)["revision"], 2);
        let mut s = SessionRecord::new(
            Uuid::new_v4(),
            SessionKind::Claude,
            ulid::Ulid(1),
            vec![],
            "/".into(),
            SessionState::Running,
        );
        s.confidence = Confidence::High;
        b.d.board.sessions.push(s);
        assert!(tick(&mut b, 0).is_none());
        b.d.board.sessions[0].state = SessionState::Idle { stop_reason: StopReason::EndTurn };
        assert!(tick(&mut b, 1).is_none());
        let (old, topic, urgency) = tick(&mut b, 20_001).unwrap();
        assert_eq!(urgency, "normal");
        let path = b.d.paths.state_dir.join("mesophon.json");
        b.d.control.stored = Some(serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap());
        b.d.control.push.connect(true);
        b.d.control_publish();
        b.d.on_control(
            b.d.control.generation,
            NetEvent::Frame(Wire::PushState {
                id: old,
                revision: 5,
                status: "future".into(),
                subscription_id: Some(sub),
                group: None,
            }),
        );
        b.d.push_result(old, "accepted", None, 21_000);
        assert!(tick(&mut b, 21_000).is_none());
        assert!(tick(&mut b, 41_000).is_none());
        publish(&mut b);
        let (id, retried, urgency) = tick(&mut b, 41_001).unwrap();
        assert_ne!(old, id);
        assert_eq!((retried, urgency), (topic, "normal".into()));
        b.d.push_result(id, "accepted", None, 41_002);
        b.d.control.stored = Some(serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap());
        assert!(tick(&mut b, 42_000).is_none());
        assert!(tick(&mut b, 62_000).is_none());
    }

    #[test]
    fn lost_result_retry_floor_same_topic_and_new_subscription_fence() {
        let (mut b, mut phone, sub) = setup();
        b.d.board.tickets[0].woke_at = Some("@1".into());
        tick(&mut b, 0);
        let (id, topic, _) = tick(&mut b, 20_000).unwrap();
        send(&mut b, &mut phone, 2, None, configure(sub, 1));
        assert_eq!(receive(&mut b, &mut phone, 2)["revision"], 1);
        assert!(tick(&mut b, 65_000).is_none());
        assert!(b.d.control.online && b.d.control.peers.contains_key(&b.peer));
        b.d.push_result(id, "gone", None, 66_000);
        let mut now = 70_000;
        for word in ["busy", "rate_limited", "unavailable", "future"] {
            let (id, next, _) = tick(&mut b, now).unwrap();
            assert_eq!(next, topic);
            b.d.push_result(id, word, Some(40), now);
            assert!(tick(&mut b, now + 39_999).is_none());
            now += 50_000;
        }
        let (old, _, _) = tick(&mut b, now).unwrap();
        let next = ObjectId::random();
        send(&mut b, &mut phone, 3, None, configure(next, 1));
        assert_eq!(receive(&mut b, &mut phone, 3)["revision"], 2);
        b.d.push_result(old, "gone", None, now + 1);
        tick(&mut b, now + 2);
        assert_ne!(tick(&mut b, now + 20_002).unwrap().1, topic);
    }

    #[test]
    fn denied_waits_for_own_publish_then_for_phone_refresh() {
        let (mut b, mut phone, sub) = setup();
        b.d.board.tickets[0].woke_at = Some("@1".into());
        tick(&mut b, 0);
        let (id, topic, _) = tick(&mut b, 20_000).unwrap();
        b.d.control_publish();
        b.d.push_result(id, "denied", None, 20_000);
        publish(&mut b);
        assert!(tick(&mut b, 21_000).is_none(), "an older publish is not the repair");
        publish(&mut b);
        let (id, next, _) = tick(&mut b, 22_000).unwrap();
        assert_eq!(topic, next);
        b.d.push_result(id, "denied", None, 22_000);
        assert!(tick(&mut b, 90_000).is_none());
        send(&mut b, &mut phone, 2, None, json!({"op":"push_status"}));
        assert_eq!(receive(&mut b, &mut phone, 2)["status"], "denied");
        send(&mut b, &mut phone, 3, None, configure(sub, 1));
        assert_eq!(receive(&mut b, &mut phone, 3)["revision"], 1);
        assert_eq!(tick(&mut b, 91_000).unwrap().1, topic);
    }

    #[test]
    fn queued_test_and_loss_outcomes_are_reported_only_to_that_phone() {
        for word in [
            "accepted",
            "gone",
            "needs_resubscribe",
            "signing_error",
            "lapsed",
            "invalid",
            "rejected",
        ] {
            let (mut b, mut phone, _) = setup();
            let op = Uuid::new_v4();
            send(&mut b, &mut phone, 2, Some(op), json!({"op":"push_test","expected_revision":1}));
            assert_eq!(receive(&mut b, &mut phone, 2)["status"], "queued");
            let (id, _, urgency) = tick(&mut b, 0).unwrap();
            assert_eq!(urgency, "high", "a test goes as a raised hand does");
            b.d.push_result(id, word, None, 1);
            if matches!(word, "invalid" | "rejected") {
                let (id, _, _) = tick(&mut b, 2).unwrap();
                b.d.push_result(id, word, None, 2);
            }
            assert!(tick(&mut b, 80_000).is_none());
            send(&mut b, &mut phone, 3, None, json!({"op":"push_status"}));
            let r = receive(&mut b, &mut phone, 3);
            assert_eq!(r["last_test"], json!({"operation":op,"outcome":word}));
            let disk = std::fs::read_to_string(b.d.paths.state_dir.join("mesophon.json")).unwrap();
            assert_eq!(disk.contains(AUTH), word != "gone");
        }
    }

    #[test]
    fn two_phones_do_not_share_visibility_or_inflight_slots() {
        let (mut b, mut phone, _) = setup();
        let second = DeviceKeys::generate();
        let grant = BoardId::random();
        let stored = b.d.control.stored.as_mut().unwrap();
        stored.grants.push(Grant {
            id: grant,
            device: second.id(),
            public: second.public(),
            push: None,
            ..stored.grants[0].clone()
        });
        b.d.control_publish();
        b.d.on_control(
            b.d.control.generation,
            NetEvent::Frame(Wire::Published { devices: Some(vec![b.phone.id(), second.id()]) }),
        );
        let by = Principal::Paired { device: second.id().to_hex(), grant: grant.to_hex() };
        let reply = b.d.phone_push(
            &by,
            second.id(),
            grant,
            serde_json::from_value(configure(ObjectId::random(), 0)).unwrap(),
            None,
        );
        assert!(matches!(reply, Reply::PushStatus { available: true, .. }), "{reply:?}");
        b.d.board.tickets[0].woke_at = Some("@1".into());
        let req =
            json!({"op":"foreground","ticket":b.d.board.tickets[0].id.to_string(),"visible":true});
        send(&mut b, &mut phone, 2, None, req);
        receive(&mut b, &mut phone, 2);
        b.d.push_tick(0);
        b.d.push_tick(20_000);
        let sent: Vec<_> = b
            .wires
            .try_iter()
            .filter_map(|w| match w {
                Wire::PushSend { device, .. } => Some(device),
                _ => None,
            })
            .collect();
        assert_eq!(sent, [second.id()]);
        b.d.control.peers.clear();
        b.d.board.tickets[0].woke_at = Some("@2".into());
        tick(&mut b, 21_000);
        assert!(tick(&mut b, 41_000).is_some(), "the second phone is still waiting");
    }

    #[test]
    fn visible_covers_only_this_phone_and_old_foreground_does_not() {
        for visible in [Some(true), Some(false), None] {
            let (mut b, mut phone, _) = setup();
            b.d.board.tickets[0].woke_at = Some("@1".into());
            let mut req = json!({"op":"foreground","ticket":b.d.board.tickets[0].id.to_string()});
            if let Some(v) = visible {
                req["visible"] = json!(v)
            }
            send(&mut b, &mut phone, 2, None, req);
            receive(&mut b, &mut phone, 2);
            tick(&mut b, 0);
            b.d.control.peers.clear();
            assert_eq!(tick(&mut b, 20_000).is_some(), visible != Some(true));
        }
    }
}

#[test]
fn web_push_publishes_exactly_one_pair_per_listed_phone_and_plain_retirement() {
    let mut b = bed(&[]);
    b.d.control.push.connect(true);
    let g = the_grant(&mut b.d).clone();
    b.d.control.stored.as_mut().unwrap().grants.push(Grant { id: BoardId::random(), ..g.clone() });
    b.d.control_publish();
    let Wire::PushHost { devices, grants, .. } = b.wires.try_recv().unwrap() else { panic!() };
    assert_eq!(devices, [g.device]);
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].grant, g.id);
    assert_eq!(grants[0].device, g.device);
    answer_taken(&mut b);
    b.d.control.clearing_withheld.insert(g.device);
    b.d.control_publish();
    assert!(b.wires.try_iter().any(
        |w| matches!(w, Wire::PushHost { devices, grants, .. } if devices.is_empty() && grants.is_empty())
    ));
    b.d.control_send_retirement(BoardId::random(), None);
    assert!(matches!(b.wires.try_recv(), Ok(Wire::Host { devices, .. }) if devices.is_empty()));
    let desk = DeviceKeys::generate();
    let mut b = bed(&[&desk]);
    b.d.control.push.connect(true);
    let _ = take(&mut b.d, &older(&desk, BoardId::random()));
    assert!(b.wires.try_iter().any(|w| matches!(
        w, Wire::PushHost { hold: true, devices, grants, .. }
            if devices.is_empty() && grants.is_empty()
    )));
}

#[test]
fn a_letter_tracks_its_own_delivery_after_reconnect_until_settled() {
    for end in ["ended", "policy", "replaced", "access", "submitted", "restart"] {
        let mut b = bed(&[]);
        let (session, ticket) = mailed_words(&mut b);
        let grant = b.d.control.stored.as_ref().unwrap().grants[0].clone();
        let op = Uuid::new_v4();
        let prompt = api::MailPrompt {
            operation: Some(op),
            ticket: ticket.to_string(),
            session: Some(session.to_string()),
            text: "my words".into(),
            written_at: 0,
        };
        let envelope = ObjectId::random();
        assert!(b.d.control_filed_prompt(&grant, envelope, prompt.clone()).1);
        let query = json!({"op":"status","operation":op});
        let mut phone = connect(&mut b);
        send(&mut b, &mut phone, 1, None, query.clone());
        assert_eq!(receive(&mut b, &mut phone, 1)["status"], "queued");
        let origin = (b.phone.id(), b.grant);
        assert!(matches!(b.d.control.delivery_outcome((b.host.id(), b.grant), op),
            Reply::Delivery {status,..} if status == "unknown"));
        pressure(&mut b);
        match end {
            "ended" => {
                b.d.board.sessions[0].state =
                    SessionState::Exited { reason: mesimon_core::board::ExitReason::UserQuit }
            }
            "policy" => {
                b.d.board.ticket_mut(ticket).unwrap().execution_policy =
                    mesimon_core::board::ExecutionPolicy::OwnerOnly
            }
            "access" => {
                b.d.control.withheld.insert(b.phone.id());
            }
            "replaced" => {
                let next = api::MailPrompt { operation: Some(Uuid::new_v4()), ..prompt.clone() };
                assert!(b.d.control_filed_prompt(&grant, ObjectId::random(), next).1);
            }
            "submitted" => b.d.control_submitted(session),
            _ => b.d.control.operations.clear(),
        }
        if matches!(end, "policy" | "ended" | "access") {
            assert!(
                b.d.authorize_queued_delivery(session, b.d.control_owns_queued(session)).is_err(),
                "{end}"
            );
            assert!(b.d.queued.is_empty());
            b.d.control.withheld.clear();
        }
        let mut phone = connect(&mut b);
        send(&mut b, &mut phone, 2, None, query);
        let answer = receive(&mut b, &mut phone, 2);
        match end {
            "restart" => assert_eq!(answer["status"], "unknown"),
            "submitted" => {
                assert_eq!(answer["status"], "submitted");
                for i in 300..428 {
                    slot(&mut b, i, "submitted");
                }
                assert!(b.d.control.operation(origin, &op).is_none());
            }
            _ => {
                assert_eq!(answer["status"], "rejected", "{end}: {answer}");
                assert!(answer["reason"].as_str().unwrap().contains(end), "{end}: {answer}");
            }
        }
        let (first, applied) = b.d.control_filed_prompt(&grant, envelope, prompt);
        assert!(!applied && matches!(first, Reply::Delivery {status,..} if status == "queued"));
    }
}
