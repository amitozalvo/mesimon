//! Person-hand control through the actual authenticated phone channel.
use super::*;
use mesimon_team::crypto::DeviceKeys;
use serde_json::{json, Value};

struct Phone {
    client: Channel,
    keys: DeviceKeys,
    replies: std::sync::mpsc::Receiver<Wire>,
    next: u64,
    features: Value,
}

impl Phone {
    fn connect(d: &mut Daemon) -> Self {
        let (tx, replies) = std::sync::mpsc::sync_channel(32);
        d.control.jobs = Some(tx);
        let (_, keys) = pair_phone_keys(d);
        let Wire::Welcome { welcome, .. } = replies.try_recv().expect("pairing welcome") else {
            panic!("expected the owner's welcome")
        };
        let (client, ready) = Channel::client(&welcome, &keys).unwrap();
        Self {
            client,
            keys,
            replies,
            next: ready["reply"]["next"].as_u64().unwrap(),
            features: ready["reply"]["features"].clone(),
        }
    }

    fn send(&mut self, d: &mut Daemon, request: Value) -> Value {
        let id = self.submit(d, request.clone());
        self.receive(id, &request)
    }
    fn submit(&mut self, d: &mut Daemon, request: Value) -> u64 {
        let id = self.next;
        self.next += 1;
        let packet =
            json!({"id":id,"incarnation":d.control.incarnation.to_hex(),"request":request});
        let record = self.client.seal(&self.keys, packet).unwrap();
        d.on_control(
            d.control.generation,
            NetEvent::Frame(Wire::Packet { peer: "p".into(), record }),
        );
        id
    }
    fn receive(&mut self, id: u64, request: &Value) -> Value {
        for frame in self.replies.try_iter() {
            match frame {
                Wire::Packet { record, .. } => {
                    let answer = self.client.open(&record).unwrap();
                    if answer["id"] == id {
                        return answer["reply"].clone();
                    }
                }
                Wire::Close { .. } => {
                    panic!("the host closed the channel instead of answering {request}")
                }
                _ => {}
            }
        }
        panic!("no answer to command {id}: {request}")
    }
}

fn seed(d: &mut Daemon, t: ulid::Ulid, hands: Value) {
    let ticket = d.board.ticket_mut(t).unwrap();
    let mut v = serde_json::to_value(&*ticket).unwrap();
    v["open_hands"] = hands;
    *ticket = serde_json::from_value(v).unwrap();
    store::save_ticket(&d.paths, ticket).unwrap();
}

fn select(t: ulid::Ulid, hand: &str) -> Value {
    json!({"op":"lower_hand_by_id","ticket":t,"hand":hand})
}

#[test]
#[ignore = "phase 1 contract"]
fn owner_taps_one_hand_and_the_saved_row_names_the_person_and_close_time() {
    let (_dir, mut d, _rx, t, s) = bed(true);
    let author = format!("agent:{s}");
    let first = json!({"id":"h1","by":author,"at_ms":1000,"reason":"Name?"});
    let second = json!({"id":"h2","by":author,"at_ms":2000,"reason":"Date?"});
    seed(&mut d, t, json!([first, second]));
    let mut phone = Phone::connect(&mut d);
    assert!(phone.features.as_array().unwrap().contains(&json!("lower_hand_by_id")));
    let earliest = now_ms();
    assert_eq!(phone.send(&mut d, select(t, "h2")), json!({"result":"edited","ticket":t}));
    let latest = now_ms();
    let saved = store::load(&d.paths).unwrap();
    let view = serde_json::to_value(saved.board.ticket(t).unwrap()).unwrap();
    assert_eq!(view["open_hands"], json!([first]));
    let closed = view["closed_hands"].as_array().unwrap();
    assert_eq!(closed.len(), 1);
    let at = closed[0]["closed_ms"].as_u64().unwrap();
    assert!((earliest..=latest).contains(&at));
    assert_eq!(
        closed[0],
        json!({"id":"h2","by":author,"at_ms":2000,"reason":"Date?",
        "closed_by":format!("device:{}",phone.keys.id().to_hex()),"closed_ms":at})
    );
    let snapshot = phone.send(&mut d, json!({"op":"snapshot"}));
    let row = &snapshot["tickets"][0];
    assert_eq!(row["hand"], json!({"reason":"Name?","more":0}));
    assert_eq!(
        row["agent"]["hands"],
        json!([
            {"id":"h1","ms":1000,"reason":"Name?"},
            {"id":"h2","ms":2000,"reason":"Date?","closed_by":"person","closed_ms":at}
        ])
    );
}

#[test]
#[ignore = "phase 1 contract"]
fn missing_stale_closed_foreign_and_unavailable_targets_are_refused_without_a_write() {
    let (_dir, mut d, _rx, t, s) = bed(true);
    let other = ulid::Ulid::from(2u128);
    let mut ticket = crate::server::queued_person_push_tests::worker_ticket(other, "TODO", "b");
    ticket.short_key = "T-2".into();
    d.board.tickets.push(ticket);
    let hidden = ulid::Ulid::from(3u128);
    let mut sleeping = crate::server::queued_person_push_tests::worker_ticket(hidden, "TODO", "c");
    sleeping.short_key = "T-3".into();
    d.board.tickets.push(sleeping);
    let row = |id: &str| json!({"id":id,"by":format!("agent:{s}"),"at_ms":1000,"reason":"Name?"});
    seed(&mut d, t, json!([row("mine"), row("close")]));
    seed(&mut d, other, json!([row("foreign")]));
    seed(&mut d, hidden, json!([row("hidden")]));
    assert!(matches!(d.snooze_ticket(hidden, now_secs() + 60, false), Response::Ok));
    let mut phone = Phone::connect(&mut d);
    let snapshot = phone.send(&mut d, json!({"op":"snapshot"}));
    let tickets = snapshot["tickets"].as_array().unwrap();
    assert!(tickets.iter().any(|card| card["id"] == json!(t)));
    assert!(!tickets.iter().any(|card| card["id"] == json!(hidden)));
    assert_eq!(phone.send(&mut d, select(t, "close")), json!({"result":"edited","ticket":t}));
    let paths = ["T-1", "T-2", "T-3"].map(|k| store::ticket_path(&d.paths, k));
    let contents = || paths.each_ref().map(|p| std::fs::read(p).unwrap());
    let before = contents();
    let board_before = serde_json::to_value(&d.board.tickets).unwrap();
    for (request, why) in [
        (json!({"op":"lower_hand_by_id","ticket":t}), "hand id is required"),
        (select(t, ""), "hand id is required"),
        (select(t, "stale"), "hand is not open on this ticket"),
        (select(t, "close"), "hand is not open on this ticket"),
        (select(t, "foreign"), "hand is not open on this ticket"),
        (select(hidden, "hidden"), "ticket unavailable"),
        (select(ulid::Ulid::from(4u128), "mine"), "ticket unavailable"),
    ] {
        assert_eq!(phone.send(&mut d, request), json!({"result":"rejected","message":why}));
        assert_eq!(contents(), before);
        assert_eq!(serde_json::to_value(&d.board.tickets).unwrap(), board_before);
    }
}

#[test]
#[ignore = "phase 1 contract"]
fn an_unpaired_device_and_a_revoked_owner_channel_cannot_lower_a_hand() {
    let (_dir, mut d, _rx, t, s) = bed(true);
    seed(&mut d, t, json!([{"id":"h1","at_ms":1000,"by":format!("agent:{s}"),"reason":"Name?"}]));
    let before = std::fs::read(store::ticket_path(&d.paths, "T-1")).unwrap();
    let mut phone = Phone::connect(&mut d);
    let other = DeviceKeys::generate();
    d.control_peer(
        "stranger".into(),
        other.id(),
        "phone".into(),
        other.public(),
        None,
        ObjectId::random(),
    );
    assert!(matches!(phone.replies.try_recv(),Ok(Wire::Close{peer}) if peer=="stranger"));
    assert!(!d.control.peers.contains_key("stranger"));
    d.control.stored.as_mut().unwrap().grants.clear();
    assert_eq!(phone.send(&mut d, select(t, "h1")), json!({"result":"revoked"}));
    assert_eq!(std::fs::read(store::ticket_path(&d.paths, "T-1")).unwrap(), before);
}

#[path = "cold_read.rs"]
mod cold_read;

#[test]
fn phase2_old_paired_owner_may_lower_only_the_ordinary_hand() {
    let (_dir, mut d, _rx, t, s) = bed(true);
    let legacy = json!({"id":"legacy","by":format!("agent:{s}"),"at_ms":1000,"reason":"Print?"});
    let typed = json!({"id":"typed","by":format!("agent:{s}"),"at_ms":2000,"reason":"Which paper?",
        "revision":1,"conversation":s,"status":"open","ask":{"kind":"question","why":"The printer is waiting."}});
    seed(&mut d, t, json!([legacy, typed]));
    let mut phone = Phone::connect(&mut d);
    assert_eq!(phone.send(&mut d, select(t, "legacy")), json!({"result":"edited","ticket":t}));
    let path = store::ticket_path(&d.paths, "T-1");
    let before = std::fs::read(&path).unwrap();
    let rejected = phone.send(&mut d, select(t, "typed"));
    assert_eq!(rejected["result"], "rejected", "{rejected}");
    assert_eq!(std::fs::read(path).unwrap(), before);
    assert_eq!(d.board.ticket(t).unwrap().open_hands[0].id, "typed");
}

#[test]
fn paired_decision_reads_exact_options_replays_one_write_and_revocation_restores_the_question() {
    let (_dir, mut d, _rx, t, sid) = bed(true);
    let conversation = d.hand_recipient(sid).unwrap().conversation;
    let make = |id: &str, kind: &str| {
        json!({"id":id,"by":format!("agent:{sid}"),"at_ms":now_ms(),
        "reason":"Which lane?","revision":1,"conversation":conversation,"status":"open",
        "ask":{"kind":kind,"why":"QA adds a second reader.","options":["QA","Review"],"recommend":"QA"}})
    };
    let mut forge = make("forge", "decision");
    forge["ask"]["url"] = json!("https://github.com/org/project/pull/4");
    seed(&mut d, t, json!([make("pick", "decision"), forge, make("question", "question")]));
    let mut phone = Phone::connect(&mut d);
    assert!(phone.features.as_array().unwrap().contains(&json!("hand_decision_v1")));
    let read = |hand: &str| json!({"op":"hand_detail","ticket":t,"hand":hand});
    let req = json!({"op":"answer_decision","ticket":t,"hand":"pick","revision":1,
        "operation":uuid::Uuid::new_v4(),"option":"QA","note":"Smoke test first."});
    assert_eq!(phone.send(&mut d, read("pick"))["options"], json!(["QA", "Review"]));
    let forge = phone.send(&mut d, read("forge"));
    assert_eq!(forge["result"], "hand_state");
    assert!(forge["options"].is_null() && forge["summary"]["action"].is_null());
    let awake = d.board.sessions[0].state.clone();
    d.board.sessions[0].state = SessionState::Sleeping;
    assert_eq!(phone.send(&mut d, read("pick"))["result"], "hand_state");
    assert_eq!(phone.send(&mut d, req.clone())["result"], "rejected");
    d.board.sessions[0].state = awake;
    let snapshot = phone.send(&mut d, json!({"op":"snapshot","hand_decision_v1":true}));
    let row = &snapshot["tickets"][0];
    assert!(row["agent"]["hands"].is_null() && row["agent"]["hand"].is_null());
    assert_eq!(row["person_hands"].as_array().unwrap().len(), 3);
    for (key, value) in [
        ("hand", json!("forge")),
        ("hand", json!("question")),
        ("option", json!("qa")),
        ("revision", json!(0)),
        ("note", json!("a\nb")),
        ("note", json!("ö".repeat(257))),
    ] {
        let mut bad = req.clone();
        bad[key] = value;
        assert_eq!(phone.send(&mut d, bad)["result"], "rejected");
    }
    let queued = phone.send(&mut d, req.clone());
    assert_eq!(queued["summary"]["status"], "queued", "{queued}");
    assert_eq!(queued["operation"], req["operation"]);
    assert_eq!(queued["receipt"]["status"], "queued");
    assert_eq!(queued["summary"]["waits"], false);
    assert_eq!(queued["summary"]["note"], "Smoke test first.");
    assert_eq!(phone.send(&mut d, req.clone()), queued);
    let alias = json!({"op":"answer_hand","ticket":t,"operation":req["operation"],
        "input":{"id":"pick","revision":1,"kind":"answer","text":"QA","note":"Smoke test first."}});
    assert_eq!(phone.send(&mut d, alias)["receipt"], queued["receipt"]);
    let mut changed = req.clone();
    changed["option"] = json!("Review");
    assert_eq!(phone.send(&mut d, changed)["result"], "rejected");
    let saved = store::load(&d.paths).unwrap().board.ticket(t).unwrap().open_hands[0].clone();
    assert_eq!(saved.responses.len(), 1);
    let origin = saved.responses[0].paired.as_ref().unwrap();
    assert_eq!(origin.device, phone.keys.id().to_hex());
    assert_eq!(phone.send(&mut d, read("pick"))["summary"]["option"], "QA");
    d.control.stored.as_mut().unwrap().grants.clear();
    d.drain_hand_answers();
    let restored = &d.board.ticket(t).unwrap().open_hands[0];
    assert_eq!(restored.status, "open");
    assert!(restored.revision > saved.revision);
    assert_eq!(restored.operations.last().unwrap().receipt.status, "not_sent");
    assert!(d.hand_workers.is_empty());
    let again = store::load(&d.paths).unwrap().board.ticket(t).unwrap().open_hands[0].clone();
    assert_eq!(*restored, again);
}

#[test]
fn paired_crowded_ticket_preserves_waiting_ids_and_fetches_exact_answer_words_by_id() {
    use mesimon_core::person_hand::ClosedHand;
    let (_dir, mut d, _rx, t, sid) = bed(true);
    let conversation = d.hand_recipient(sid).unwrap().conversation;
    let question = |name: &str| {
        json!({
            "id":name,"by":format!("agent:{sid}"),"at_ms":1,"revision":1,
            "status":"open","reason":"Which lane?","conversation":conversation,
            "ask":{"kind":"decision","why":"Choose.","options":["QA","Review"]}
        })
    };
    let mut hands = vec![question("queued"), question("blank")];
    hands.extend((0..7).map(|n| question(&format!("open-{n}"))));
    seed(&mut d, t, json!(hands));
    let mut phone = Phone::connect(&mut d);
    let send = |id, note: &str| {
        json!({"op":"answer_decision","ticket":t,"hand":id,"revision":1,
        "operation":uuid::Uuid::new_v4(),"option":"Review","note":note})
    };
    let words = "ö".repeat(256);
    assert_eq!(phone.send(&mut d, send("queued", &words))["summary"]["note"], words);
    assert!(phone.send(&mut d, send("blank", "  "))["summary"]["note"].is_null());
    let ticket = d.board.ticket_mut(t).unwrap();
    let mut answered = ticket.open_hands[0].clone();
    answered.details.status = "delivered".into();
    for i in 0..120 {
        answered.id = format!("closed-{i}");
        ticket.closed_hands.push(ClosedHand {
            hand: answered.clone(),
            closed_by: "answered".into(),
            closed_ms: 2,
        });
    }
    let result = phone.send(&mut d, json!({"op":"ticket_detail","ticket":t}));
    let rows = result["ticket"]["person_hands"].as_array().unwrap();
    assert_eq!(rows.iter().filter(|r| r["waits"] == true).count(), 7);
    let queued = rows.iter().find(|r| r["id"] == "queued").unwrap();
    assert_eq!(queued["status"], "queued");
    assert_eq!(queued["receipt_omitted"], true);
    assert!(queued["note"].is_null());
    let read = |name| json!({"op":"hand_detail","ticket":t,"hand":name});
    for (id, status) in [("queued", "queued"), ("closed-119", "delivered")] {
        let r = phone.send(&mut d, read(id));
        assert_eq!(r["summary"]["id"], id);
        assert_eq!(r["summary"]["status"], status);
        assert_eq!(r["summary"]["note"], words);
        assert_eq!(r["summary"]["option"], "Review");
    }
}

#[test]
fn legacy_handover_marks_the_hand_and_a_cold_pair_receives_the_board_only_card() {
    let (_dir, mut d, _rx, t, sid) = bed(true);
    let mut phone = Phone::connect(&mut d);
    seed(
        &mut d,
        t,
        json!([{"id":"pick","by":format!("agent:{sid}"),"at_ms":1,"reason":"Which lane?",
        "revision":1,"status":"open","ask":{"kind":"decision","why":"Review","options":["A","B"]}}]),
    );
    let snapshot = phone.send(&mut d, json!({"op":"snapshot"}));
    assert_eq!(snapshot["result"], "board", "{snapshot}");
    let stop = &snapshot["tickets"][0]["agent"]["hands"][0];
    assert_eq!(stop["id"], "pick");
    assert!(stop["reason"].as_str().unwrap().contains("Check this hand on your terminal"));
    let mut phone = Phone::connect(&mut d);
    d.control.stored.as_mut().unwrap().grants[0].paired_ms = d.control.hand_boot_ms + 1;
    let board = phone.send(&mut d, json!({"op":"snapshot"}));
    let card = &board["tickets"][0];
    assert!(card["hand"]["reason"].as_str().unwrap().contains("Answer on the board"));
    assert!(card["agent"]["hands"].is_null() && card["agent"]["hand"].is_null());
}

#[test]
fn legacy_visit_keeps_a_delivery_unknown_step_by_id_in_snapshot_and_detail() {
    let (_dir, mut d, _rx, t, sid) = bed(true);
    let mut phone = Phone::connect(&mut d);
    let plain = json!({"id":"step","by":format!("agent:{sid}"),"at_ms":1,"reason":"Check it"});
    seed(&mut d, t, json!([plain]));
    let first = phone.send(&mut d, json!({"op":"snapshot"}));
    assert_eq!(first["tickets"][0]["agent"]["hands"][0]["id"], "step");
    let mut step = plain;
    step["ask"] = json!({"kind":"step","why":"Check it"});
    step["status"] = json!("delivery_unknown");
    let notice = ordinary_hand(&d, sid, "unread", "notice");
    seed(&mut d, t, json!([step, notice]));
    // A crowded conversation forces the board and its expanded detail to compact.
    let ticket = d.board.ticket_mut(t).unwrap();
    let mut old = ticket.open_hands[0].clone();
    old.details = Default::default();
    old.reason = "older plain hand ".repeat(30);
    for n in 0..180 {
        old.id = format!("closed-{n}");
        ticket.closed_hands.push(mesimon_core::person_hand::ClosedHand {
            hand: old.clone(),
            closed_by: "person".into(),
            closed_ms: 2,
        });
    }
    // A tap sent against the previous projection can arrive before the next poll.
    assert_eq!(phone.send(&mut d, select(t, "step"))["result"], "rejected");
    let board = phone.send(&mut d, json!({"op":"snapshot"}));
    assert_eq!(board["result"], "board", "{board}");
    assert_eq!(board["tickets"][0]["detail_omitted"], true);
    let detail = phone.send(&mut d, json!({"op":"ticket_detail","ticket":t}));
    assert_eq!(board["tickets"][0]["detail_stamp"], detail["ticket"]["detail_stamp"]);
    for row in [&board["tickets"][0], &detail["ticket"]] {
        let stop = &row["agent"]["hands"][0];
        assert_eq!(stop["id"], "step");
        assert!(stop["closed_by"].is_null());
        let reason = stop["reason"].as_str().unwrap();
        assert!(reason.contains(
            "Check this hand on your terminal; update Remote Control for its current state."
        ));
        assert!(reason.contains("delivery_unknown"));
    }
    let current_detail =
        phone.send(&mut d, json!({"op":"ticket_detail","ticket":t,"hand_answers_v2":true}));
    let current_hands = current_detail["ticket"]["person_hands"].as_array().unwrap();
    let notice = current_hands.iter().find(|h| h["id"] == "unread").unwrap();
    assert_eq!(notice["actions"], json!(["acknowledge", "clarify"]));
    let current = phone.send(&mut d, json!({"op":"snapshot","hand_decision_v1":true}));
    let row = &current["tickets"][0];
    assert!(!row["agent"]["hands"].as_array().into_iter().flatten().any(|h| h["id"] == "step"));
    assert_eq!(row["person_hands"][0]["status"], "delivery_unknown");
    assert_eq!(row["person_hands"][0]["reason"], "Check it");
}

#[test]
fn legacy_lower_rechecks_a_plain_hand_that_changed_since_the_last_snapshot() {
    let (_dir, mut d, _rx, t, sid) = bed(true);
    let plain = |id| json!({"id":id,"by":format!("agent:{sid}"),"reason":"Check it","at_ms":1});
    seed(&mut d, t, json!([plain("waiting"), plain("other")]));
    let mut phone = Phone::connect(&mut d);
    assert_eq!(phone.send(&mut d, json!({"op":"snapshot"}))["result"], "board");
    let mut waiting = plain("waiting");
    waiting["status"] = json!("waiting");
    waiting["responses"] = json!([{"queued_ms":2}]);
    seed(&mut d, t, json!([waiting, plain("other")]));
    // The released page's Lower is already on the wire before it polls.
    assert_eq!(phone.send(&mut d, select(t, "waiting"))["message"], decisions::LEGACY_HAND_NOTICE);
    assert_eq!(phone.send(&mut d, select(t, "other"))["result"], "edited");
    let board = phone.send(&mut d, json!({"op":"snapshot"}));
    let hands = board["tickets"][0]["agent"]["hands"].as_array().unwrap();
    let waiting = hands.iter().find(|h| h["id"] == "waiting").unwrap();
    assert!(waiting["reason"].as_str().unwrap().ends_with("(waiting)"));
    assert!(waiting["closed_by"].is_null());
    // A current page can still lower the ordinary waiting hand.
    phone.send(&mut d, json!({"op":"snapshot","hand_decision_v1":true}));
    assert_eq!(phone.send(&mut d, select(t, "waiting"))["result"], "edited");
}

#[test]
fn legacy_card_names_a_marked_hand_after_its_asking_session_has_gone() {
    let (_dir, mut d, _rx, t, _) = bed(true);
    seed(
        &mut d,
        t,
        json!([{"id":"step","by":format!("agent:{}", uuid::Uuid::new_v4()),
        "at_ms":1,"reason":"Check it","status":"delivery_unknown","ask":{"kind":"step"}}]),
    );
    let mut phone = Phone::connect(&mut d);
    let board = phone.send(&mut d, json!({"op":"snapshot"}));
    let row = &board["tickets"][0];
    assert_eq!(row["person_hands"][0]["id"], "step");
    assert!(row["hand"]["reason"].as_str().unwrap().contains("delivery_unknown"));
    assert!(row["agent"]["hands"].is_null());
}

#[test]
fn a_refused_snapshot_logs_its_message_once_and_only_for_the_board() {
    let (_dir, mut d, _rx, t, _) = bed(true);
    let mut phone = Phone::connect(&mut d);
    phone.next = 0;
    assert_eq!(phone.send(&mut d, json!({"op":"snapshot"}))["message"], "stale or invalid command");
    phone.next = 0;
    assert_eq!(phone.send(&mut d, select(t, "hand"))["message"], "stale or invalid command");
    assert_eq!(phone.send(&mut d, json!({"op":"snapshot"}))["result"], "board");
    let log = std::fs::read_to_string(d.paths.daemon_log()).unwrap();
    assert_eq!(
        log.matches("Remote Control board request refused: stale or invalid command").count(),
        1
    );
}

#[test]
fn paired_hand_dispatch_rechecks_the_original_grant_at_each_input_edge() {
    use crate::server::person_hands::delivery::Probe;
    for edge in [
        "probe",
        "mod waiting",
        "mod handed",
        "codex parked",
        "runtime mailbox",
        "runtime allowed",
        "after paste",
    ] {
        let (_dir, mut d, _rx, ticket, sid) = bed(true);
        let codex =
            matches!(edge, "codex parked" | "runtime mailbox" | "runtime allowed" | "after paste");
        let s = &mut d.board.sessions[0];
        if !codex {
            s.road = Road::Mod;
        }
        if codex {
            s.kind = SessionKind::Codex;
            s.codex_thread_id = Some("original".into());
        }
        s.confidence = mesimon_core::board::Confidence::High;
        s.pane_key = Some("%1".into());
        if !codex {
            d.mod_next(sid, None, Some("%1".into()), vec!["submit".into()]);
        }
        let conversation = d.hand_recipient(sid).unwrap().conversation;
        seed(
            &mut d,
            ticket,
            json!([{"id":"lane","by":format!("agent:{sid}"),"at_ms":now_ms(),
            "reason":"Which lane?","revision":1,"conversation":conversation,"status":"open",
            "ask":{"kind":"decision","why":"Review.","options":["QA","Review"]}}]),
        );
        let mut phone = Phone::connect(&mut d);
        let op = uuid::Uuid::new_v4();
        assert_eq!(
            phone.send(
                &mut d,
                json!({"op":"answer_decision","ticket":ticket,"hand":"lane",
            "revision":1,"operation":op,"option":"QA"})
            )["summary"]["status"],
            "queued"
        );
        let batch = d.batch(ticket, op).unwrap();
        let pane = Some("%1".into());
        if edge == "probe" {
            d.control.stored.as_mut().unwrap().grants.clear();
            d.answer_probed(batch, pane, Probe::Native);
        } else {
            // Returning a probe to a temporarily unserved host cannot dispatch or cancel it.
            let identity = d.control.identity.take();
            d.answer_probed(batch.clone(), pane.clone(), Probe::Native);
            assert_eq!(d.board.ticket(ticket).unwrap().open_hands[0].status, "queued");
            d.control.identity = identity;
            d.answer_probed(
                batch,
                pane.clone(),
                if codex { Probe::Pane("%1".into()) } else { Probe::Native },
            );
            assert_eq!(d.board.ticket(ticket).unwrap().open_hands[0].status, "sending", "{edge}");
            if edge == "mod handed" {
                assert!(matches!(d.mod_next(sid,None,pane.clone(),vec!["submit".into()]),
                    Response::ModFrames { frames } if !frames.is_empty()));
            }
            if edge == "after paste" {
                assert!(d.permit_hand_input(ticket, op));
            }
            let delivery = uuid::Uuid::new_v4();
            if matches!(edge, "runtime mailbox" | "runtime allowed") {
                let rec = &mut d.board.sessions[0];
                rec.codex_generation = Some(1);
                rec.codex_dispatch = Some(delivery);
                let owed = d.owed.get_mut(&sid).unwrap();
                owed.sent.clone_from(&owed.parked);
            }
            if edge == "runtime allowed" {
                let permit = |generation| LocalAction::HandInputPermit {
                    session: sid,
                    generation,
                    dispatch: delivery,
                };
                assert!(!matches!(d.control_local(permit(0)), Response::Ok));
                assert!(matches!(d.control_local(permit(1)), Response::Ok));
            }
            d.control.stored.as_mut().unwrap().grants.clear();
            assert!(!d.hand_input_allowed(ticket, op));
            if edge == "runtime mailbox" {
                assert!(!matches!(
                    d.control_local(LocalAction::HandInputPermit {
                        session: sid,
                        generation: 1,
                        dispatch: delivery
                    }),
                    Response::Ok
                ));
            }
            if !codex {
                assert!(!matches!(d.mod_next(sid,None,pane,vec!["submit".into()]),
                    Response::ModFrames { frames } if !frames.is_empty()));
            }
            if codex {
                assert!(!d.codex_answer_dispatch_allowed(sid));
            }
            d.drain_hand_answers();
        }
        let h = &d.board.ticket(ticket).unwrap().open_hands[0];
        if matches!(edge, "mod handed" | "runtime allowed" | "after paste") {
            assert_eq!(h.status, "delivery_unknown", "{edge}");
        } else {
            assert_eq!(h.status, "open", "{edge}");
            assert_eq!(h.operations.last().unwrap().receipt.status, "not_sent", "{edge}");
        }
    }
}

fn ordinary_hand(d: &Daemon, sid: uuid::Uuid, id: &str, kind: &str) -> Value {
    json!({"id":id,"by":format!("agent:{sid}"),"at_ms":1,"reason":"Ready?","revision":1,
        "conversation":d.hand_recipient(sid).unwrap().conversation,"status":"open",
        "ask":{"kind":kind,"why":"The next pass depends on it."}})
}
fn answer_hand(ticket: ulid::Ulid, id: &str, kind: &str, text: &str) -> Value {
    json!({"op":"answer_hand","ticket":ticket,"operation":uuid::Uuid::new_v4(),
        "input":{"id":id,"revision":1,"kind":kind,"text":text}})
}
#[test]
fn hand_v2_parked_original_can_hold_words_but_a_replacement_never_takes_them() {
    let (_dir, mut d, _rx, t, sid) = bed(true);
    let hand = ordinary_hand(&d, sid, "q", "question");
    seed(&mut d, t, json!([hand]));
    let mut phone = Phone::connect(&mut d);
    d.board.sessions[0].state = SessionState::Sleeping;
    d.board.sessions[0].pane_key = None;
    let req = answer_hand(t, "q", "answer", "Check the keyboard.");
    let op = serde_json::from_value(req["operation"].clone()).unwrap();
    assert_eq!(phone.send(&mut d, req)["summary"]["status"], "queued");
    d.drain_hand_answers();
    assert!(d.hand_workers.is_empty());
    assert!(!d.hand_input_allowed(t, op));
    d.answer_probed(
        d.batch(t, op).unwrap(),
        None,
        crate::server::person_hands::delivery::Probe::Native,
    );
    assert_eq!(d.board.ticket(t).unwrap().open_hands[0].status, "queued");
    d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
    d.drain_hand_answers();
    assert_eq!(d.board.ticket(t).unwrap().open_hands[0].status, "asker_unavailable");
    assert!(d.mod_unhanded(sid).is_empty());
}
#[test]
fn hand_v2_forge_steps_and_setup_clarifications_are_board_only() {
    let (_dir, mut d, _rx, t, sid) = bed(true);
    let mut step = ordinary_hand(&d, sid, "forge", "step");
    step["ask"]["url"] = json!("https://github.com/org/project/pull/4");
    let change = ordinary_hand(&d, sid, "setup", mesimon_core::proposal::KIND);
    seed(&mut d, t, json!([step, change]));
    let mut phone = Phone::connect(&mut d);
    for (id, kind, words) in [
        ("forge", "done", "I’ve done it"),
        ("forge", "clarify", "Which one?"),
        ("setup", "clarify", "Which one?"),
    ] {
        assert_eq!(phone.send(&mut d, answer_hand(t, id, kind, words))["result"], "rejected");
    }
    assert!(d.board.ticket(t).unwrap().open_hands.iter().all(|h| h.responses.is_empty()));
}
#[test]
fn hand_v2_advertised_only_new_reads_offer_the_new_actions() {
    let (_dir, mut d, _rx, t, sid) = bed(true);
    let h = ordinary_hand(&d, sid, "n", "notice");
    let mut plain = h.clone();
    plain.as_object_mut().unwrap().remove("ask");
    seed(&mut d, t, json!([plain]));
    let mut phone = Phone::connect(&mut d);
    let first = phone.send(&mut d, json!({"op":"snapshot"}));
    assert_eq!(first["tickets"][0]["agent"]["hands"][0]["id"], "n");
    seed(&mut d, t, json!([h]));
    assert!(phone.features.as_array().unwrap().contains(&json!("hand_answers_v2")));
    let v1 = json!({"op":"snapshot","hand_decision_v1":true});
    assert!(phone.send(&mut d, v1.clone())["tickets"][0]["person_hands"][0]["actions"].is_null());
    let mut v2 = v1;
    v2["hand_answers_v2"] = json!(true);
    assert_eq!(
        phone.send(&mut d, v2)["tickets"][0]["person_hands"][0]["actions"],
        json!(["acknowledge", "clarify"])
    );
    let req = answer_hand(t, "n", "acknowledge", "Acknowledge");
    let ack = phone.send(&mut d, req.clone());
    assert_eq!(ack["summary"]["status"], "acknowledged");
    assert_eq!(phone.send(&mut d, req), ack);
    assert_eq!(
        phone.send(&mut d, json!({"op":"hand_detail","ticket":t,"hand":"n"}))["result"],
        "hand_state"
    );
    assert!(d.mod_unhanded(sid).is_empty());
    assert_eq!(
        d.board.ticket(t).unwrap().closed_hands[0].closed_by,
        format!("device:{}", phone.keys.id().to_hex())
    );
    let legacy = phone.send(&mut d, json!({"op":"snapshot"}));
    assert_eq!(legacy["result"], "board");
    let closed = &legacy["tickets"][0]["agent"]["hands"][0];
    assert_eq!(closed["id"], "n");
    assert_eq!(closed["closed_by"], "person");
    assert_eq!(phone.send(&mut d, select(t, "n"))["result"], "rejected");
}

#[test]
fn legacy_page_keeps_a_clarified_plain_hand_marked_and_refuses_lower() {
    let (_dir, mut d, _rx, t, sid) = bed(true);
    let mut phone = Phone::connect(&mut d);
    let mut plain = ordinary_hand(&d, sid, "q", "plain");
    plain.as_object_mut().unwrap().remove("ask");
    seed(&mut d, t, json!([plain]));
    let queued = phone.send(&mut d, answer_hand(t, "q", "clarify", "Which phone?"));
    assert_eq!(queued["summary"]["status"], "queued");
    // Even a released page paired after the clarification cannot lower it.
    d.control.stored.as_mut().unwrap().grants[0].paired_ms = now_ms() + 1;
    for state in ["queued", "sending", "waiting", "delivery_unknown", "asker_unavailable"] {
        d.board.ticket_mut(t).unwrap().open_hands[0].details.status = state.into();
        let board = phone.send(&mut d, json!({"op":"snapshot"}));
        let detail = phone.send(&mut d, json!({"op":"ticket_detail","ticket":t}));
        for ticket in [&board["tickets"][0], &detail["ticket"]] {
            let stop = &ticket["agent"]["hands"][0];
            assert_eq!(stop["id"], "q");
            assert!(stop["closed_by"].is_null());
            assert_eq!(stop["reason"], format!("{} ({state})", decisions::LEGACY_HAND_NOTICE));
        }
        assert_eq!(phone.send(&mut d, select(t, "q"))["message"], decisions::LEGACY_HAND_NOTICE);
    }
}

#[test]
fn hand_v2_original_conversation_receives_each_reply_once() {
    use crate::server::person_hands::delivery::Probe;
    for (kind, mode, words, note) in [
        ("question", "answer", "Start with the phone.\nThen try desktop.", None),
        ("plain", "clarify", "Which phone?", None),
        ("step", "done", "I’ve done it", Some("Checked the phone.")),
    ] {
        let (_dir, mut d, _rx, t, sid) = bed(true);
        d.board.sessions[0].confidence = mesimon_core::board::Confidence::High;
        d.board.sessions[0].road = Road::Mod;
        d.mod_next(sid, None, None, vec!["submit".into()]);
        let mut h = ordinary_hand(&d, sid, "h", kind);
        if kind == "plain" {
            h.as_object_mut().unwrap().remove("ask");
        }
        seed(&mut d, t, json!([h]));
        let mut phone = Phone::connect(&mut d);
        let mut req = answer_hand(t, "h", mode, words);
        if let Some(note) = note {
            req["input"]["note"] = json!(note);
        }
        let mut bad = req.clone();
        bad["input"]["note"] = json!("two\nlines");
        assert_eq!(phone.send(&mut d, bad)["result"], "rejected");
        let queued = phone.send(&mut d, req.clone());
        assert_eq!(queued["summary"]["option"], words);
        assert_eq!(phone.send(&mut d, req.clone()), queued);
        let op = serde_json::from_value(req["operation"].clone()).unwrap();
        let batch = d.batch(t, op).unwrap();
        d.answer_probed(batch.clone(), None, Probe::Native);
        d.answer_probed(batch, None, Probe::Native);
        assert_eq!(d.mod_unhanded(sid).len(), 1);
        let Response::ModFrames { frames } = d.mod_next(sid, None, None, vec!["submit".into()])
        else {
            panic!("no hand delivery")
        };
        let text = frames[0]["text"].as_str().unwrap();
        if mode == "clarify" {
            assert!(text.starts_with("Which phone?\n> Ready?"));
        } else if note.is_some() {
            assert_eq!(text, "I’ve done it\nNote: Checked the phone.");
        } else {
            assert_eq!(text, words);
        }
        let frame = frames[0]["id"].as_str().unwrap();
        d.answer_evidence(uuid::Uuid::new_v4(), None, Some(frame), false);
        assert_eq!(d.board.ticket(t).unwrap().open_hands[0].status, "sending");
        d.answer_evidence(sid, None, Some(frame), false);
        let state = phone
            .send(&mut d, json!({"op":"hand_detail","ticket":t,"hand":"h","hand_answers_v2":true}));
        assert_eq!(
            state["summary"]["status"],
            if mode == "clarify" { "waiting" } else { "delivered" }
        );
        if mode == "clarify" {
            assert_eq!(state["summary"]["action"], "lower");
        }
        assert_eq!(state["summary"]["option"], words);
        assert_eq!(phone.send(&mut d, req)["summary"], state["summary"]);
        assert!(!matches!(
            d.mod_next(sid, Some(frame.into()), None, vec!["submit".into()]),
            Response::ModFrames { .. }
        ));
    }
}

#[test]
fn hand_v2_restart_uses_the_saved_outbox_and_current_grant() {
    use crate::server::person_hands::delivery::Probe;
    for outcome in ["deliver", "revoked", "sending"] {
        let (_dir, mut before, _rx, t, sid) = bed(true);
        before.board.sessions[0].confidence = mesimon_core::board::Confidence::High;
        before.board.sessions[0].road = Road::Mod;
        before.mod_next(sid, None, None, vec!["submit".into()]);
        let hand = ordinary_hand(&before, sid, "q", "question");
        seed(&mut before, t, json!([hand]));
        let mut phone = Phone::connect(&mut before);
        let req = answer_hand(t, "q", "answer", "Check the phone.");
        let op = serde_json::from_value(req["operation"].clone()).unwrap();
        assert_eq!(phone.send(&mut before, req)["receipt"]["status"], "queued");
        if outcome == "sending" {
            before.answer_probed(before.batch(t, op).unwrap(), None, Probe::Native);
            assert_eq!(before.mod_unhanded(sid).len(), 1);
        }
        let (_fresh, mut d, _rx, _, _) = bed(true);
        d.board.tickets = store::load(&before.paths).unwrap().board.tickets;
        d.board.sessions = before.board.sessions.clone();
        d.control.stored = before.control.stored.take();
        d.team.device = before.team.device.take();
        d.recover_answers();
        d.drain_hand_answers();
        assert!(d.mod_unhanded(sid).is_empty());
        if outcome == "revoked" {
            d.control.stored.as_mut().unwrap().grants.clear();
        }
        d.control.identity = before.control.identity.take();
        if outcome == "deliver" {
            d.mod_next(sid, None, None, vec!["submit".into()]);
            d.answer_probed(d.batch(t, op).unwrap(), None, Probe::Native);
            let Response::ModFrames { frames } = d.mod_next(sid, None, None, vec!["submit".into()])
            else {
                panic!("no delivery")
            };
            assert_eq!(frames.len(), 1);
            assert_eq!(frames[0]["text"], "Check the phone.");
            let frame = frames[0]["id"].as_str().unwrap();
            d.answer_evidence(sid, None, Some(frame), false);
            d.mod_next(sid, Some(frame.into()), None, vec!["submit".into()]);
            assert_eq!(d.board.ticket(t).unwrap().closed_hands[0].hand.status, "delivered");
        } else {
            d.drain_hand_answers();
            let h = &d.board.ticket(t).unwrap().open_hands[0];
            assert_eq!(h.status, if outcome == "sending" { "delivery_unknown" } else { "open" });
            if outcome == "revoked" {
                assert_eq!(h.operations[0].receipt.status, "not_sent");
            }
        }
        d.drain_hand_answers();
        assert!(d.hand_workers.is_empty());
        assert!(d.mod_unhanded(sid).is_empty());
    }
}

fn forge_hand(d: &Daemon, sid: uuid::Uuid, kind: &str) -> Value {
    let mut h = ordinary_hand(d, sid, "forge", kind);
    let head = "7812".repeat(10);
    let grant = format!("Merge PR #42 at {head}");
    h["ask"]["url"] = json!("https://github.com/shop/site/pull/42");
    h["ask"]["forge_target"] = json!({"forge":"github","project":"shop/site","number":42,
        "action":"merge","head_oid":head});
    if kind == "decision" {
        h["ask"]["options"] = json!([grant, "Do not merge"]);
        h["ask"]["forge_target"]["grant"] = json!(grant);
    }
    h
}

#[test]
fn paired_forge_rechecks_authority_and_the_exact_target_and_settles_each_retry() {
    for outcome in ["accept", "step", "target", "revision", "revoked", "unverified", "deny"] {
        let (_dir, mut d, _rx, t, sid) = bed(true);
        let step = outcome == "step";
        let h = forge_hand(&d, sid, if step { "step" } else { "decision" });
        seed(&mut d, t, json!([h]));
        let mut phone = Phone::connect(&mut d);
        let old = phone.send(
            &mut d,
            json!({"op":"hand_detail","ticket":t,"hand":"forge","hand_answers_v2":true}),
        );
        assert_eq!(old["result"], "hand_state");
        assert!(old["summary"]["actions"].is_null());
        let detail = phone.send(&mut d, json!({"op":"review_hand","ticket":t,"hand":"forge"}));
        assert_eq!(detail["target"]["head_oid"], h["ask"]["forge_target"]["head_oid"]);
        let words = if step {
            "I’ve done it"
        } else if outcome == "deny" {
            "Do not merge"
        } else {
            h["ask"]["options"][0].as_str().unwrap()
        };
        let mut req = answer_hand(t, "forge", if step { "done" } else { "answer" }, words);
        assert_eq!(phone.send(&mut d, req.clone())["result"], "rejected");
        req["op"] = json!("reply_hand");
        let op = serde_json::from_value(req["operation"].clone()).unwrap();
        if outcome == "deny" {
            assert_eq!(phone.send(&mut d, req)["summary"]["status"], "queued");
            assert!(d.control.forge_hand_reads.is_empty());
            continue;
        }
        let first = phone.submit(&mut d, req.clone());
        // A duplicate transport request and a reconnect-style retry with a fresh id
        // both wait for the original read.
        phone.next = first;
        assert_eq!(phone.submit(&mut d, req.clone()), first);
        let retry = phone.submit(&mut d, req.clone());
        let mut different = req.clone();
        different["input"]["note"] = json!("different request");
        assert_eq!(phone.send(&mut d, different.clone())["result"], "rejected");
        assert_eq!(d.control.forge_hand_reads.len(), 1);
        assert!(d.board.ticket(t).unwrap().open_hands[0].responses.is_empty());
        match outcome {
            "revoked" => d.control.stored.as_mut().unwrap().grants.clear(),
            "revision" => d.board.ticket_mut(t).unwrap().open_hands[0].details.revision += 1,
            "target" => {
                d.board.ticket_mut(t).unwrap().open_hands[0]
                    .details
                    .ask
                    .as_mut()
                    .unwrap()
                    .forge_target
                    .as_mut()
                    .unwrap()
                    .number += 1
            }
            _ => {}
        }
        d.finish_hand_reply(t, op, outcome != "unverified");
        let accepted = outcome == "accept" || step;
        assert_eq!(
            d.board.ticket(t).unwrap().open_hands[0].responses.len(),
            usize::from(accepted),
            "{outcome}"
        );
        if outcome != "revoked" {
            let result = phone.receive(first, &req);
            assert_eq!(result, phone.receive(retry, &req));
            assert_eq!(result["result"], if accepted { "hand_decision" } else { "rejected" });
            if accepted {
                assert_eq!(phone.send(&mut d, req.clone()), result);
                assert_eq!(phone.send(&mut d, different)["result"], "rejected");
                let batch = d.batch(t, op).unwrap();
                d.board.sessions[0].confidence = mesimon_core::board::Confidence::High;
                d.answer_targets_read(batch, false);
                assert_eq!(d.board.ticket(t).unwrap().open_hands[0].status, "stale");
                assert!(d.mod_unhanded(sid).is_empty());
            }
        }
    }
}

/// T-1775: a hand saved before the raise refusal, a forge list link in `url`
/// and no target. The phone offers it nothing and takes no write on it, as
/// before; the ticket page is where it is asked about.
#[test]
fn a_legacy_unbound_forge_hand_offers_the_phone_nothing() {
    let (_dir, mut d, _rx, t, sid) = bed(true);
    let mut h = ordinary_hand(&d, sid, "list", "decision");
    h["ask"]["url"] = json!("https://gitlab.com/shop/labels/-/merge_requests?state=opened");
    h["ask"]["options"] = json!(["Approved all four, merge them", "Not approving now"]);
    seed(&mut d, t, json!([h]));
    let ask = d.board.ticket(t).unwrap().open_hands[0].ask.clone().unwrap();
    assert!(ask.unbound_permission());
    let mut phone = Phone::connect(&mut d);
    let detail = phone
        .send(&mut d, json!({"op":"hand_detail","ticket":t,"hand":"list","hand_answers_v2":true}));
    assert!(detail["summary"]["actions"].as_array().is_none_or(Vec::is_empty), "{detail}");
    let mut req = answer_hand(t, "list", "answer", "Approved all four, merge them");
    assert_eq!(phone.send(&mut d, req.clone())["result"], "rejected");
    req["op"] = json!("reply_hand");
    assert_eq!(phone.send(&mut d, req)["result"], "rejected");
    assert!(d.control.forge_hand_reads.is_empty());
    assert!(d.board.ticket(t).unwrap().open_hands[0].responses.is_empty());
}

#[test]
fn paired_hand_recovery_binds_the_previous_operation_actor_and_original_conversation() {
    for mode in ["resend", "cancel", "edit", "batch", "replaced"] {
        let (_dir, mut d, _rx, t, sid) = bed(true);
        let mut phone = Phone::connect(&mut d);
        let h = ordinary_hand(&d, sid, "q", "question");
        let q = serde_json::from_value(answer_hand(t, "q", "answer", "Original")["input"].clone())
            .unwrap();
        let mut inputs = vec![q];
        if mode == "batch" {
            let mut second = h.clone();
            second["id"] = json!("other");
            seed(&mut d, t, json!([h, second]));
            inputs.push(
                serde_json::from_value(answer_hand(t, "other", "answer", "Next")["input"].clone())
                    .unwrap(),
            );
        } else {
            seed(&mut d, t, json!([h]));
        }
        let old = uuid::Uuid::new_v4();
        assert!(matches!(d.send_hand_answers(t, old, inputs), Response::HandReceipt { .. }));
        let hand = &mut d.board.ticket_mut(t).unwrap().open_hands[0];
        hand.details.status = match mode {
            "cancel" => "asker_unavailable",
            "edit" => "unsafe_input",
            _ => "delivery_unknown",
        }
        .into();
        if mode == "replaced" || mode == "cancel" {
            d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        }
        let detail = phone.send(&mut d, json!({"op":"review_hand","ticket":t,"hand":"q"}));
        let kind = match mode {
            "edit" => "answer",
            "cancel" => "cancel",
            _ => "resend",
        };
        let words = match mode {
            "edit" => "Edited answer",
            "cancel" => "Cancel",
            _ => "Send again",
        };
        let mut req = answer_hand(t, "q", kind, words);
        req["input"]["revision"] = json!(2);
        req["op"] = json!("reply_hand");
        req["previous"] = json!(uuid::Uuid::new_v4());
        assert_eq!(phone.send(&mut d, req.clone())["result"], "rejected");
        req["previous"] = json!(old);
        if mode == "batch" || mode == "replaced" {
            assert_eq!(detail["result"], "hand_state");
            assert_eq!(phone.send(&mut d, req)["result"], "rejected");
            continue;
        }
        assert_eq!(detail["review"]["previous"], json!(old));
        let mut bad = req.clone();
        bad["input"]["text"] = json!(if mode == "edit" { "/review" } else { "yes" });
        assert_eq!(phone.send(&mut d, bad)["result"], "rejected");
        let saved = phone.send(&mut d, req.clone());
        assert_eq!(
            saved["summary"]["status"],
            if mode == "cancel" { "cancelled" } else { "queued" }
        );
        assert_eq!(phone.send(&mut d, req.clone()), saved);
        req["previous"] = json!(uuid::Uuid::new_v4());
        assert_eq!(phone.send(&mut d, req)["result"], "rejected");
        let ticket = d.board.ticket(t).unwrap();
        if mode == "cancel" {
            assert_eq!(
                ticket.closed_hands[0].closed_by,
                format!("device:{}", phone.keys.id().to_hex())
            );
        } else {
            let r = ticket.open_hands[0].responses.last().unwrap();
            assert_eq!(r.paired.as_ref().unwrap().device, phone.keys.id().to_hex());
            assert_eq!(r.text, if mode == "resend" { "Original" } else { "Edited answer" });
        }
    }
}

#[test]
fn paired_revoked_resend_keeps_the_original_unknown_and_dispatches_nothing() {
    let (_dir, mut d, _rx, t, sid) = bed(true);
    let hand = ordinary_hand(&d, sid, "q", "question");
    seed(&mut d, t, json!([hand]));
    let mut phone = Phone::connect(&mut d);
    let first = answer_hand(t, "q", "answer", "First words");
    assert_eq!(phone.send(&mut d, first.clone())["summary"]["status"], "queued");
    d.board.ticket_mut(t).unwrap().open_hands[0].details.status = "sending".into();
    d.recover_answers();

    let mut again = answer_hand(t, "q", "resend", "Send again");
    again["op"] = json!("reply_hand");
    again["previous"] = first["operation"].clone();
    again["input"]["revision"] = json!(2);
    assert_eq!(phone.send(&mut d, again.clone())["summary"]["status"], "queued");
    let retry = serde_json::from_value(again["operation"].clone()).unwrap();
    let batch = d.batch(t, retry).unwrap();
    d.control.stored.as_mut().unwrap().grants.clear();
    d.drain_hand_answers();
    d.answer_probed(batch, None, crate::server::person_hands::delivery::Probe::Native);
    assert!(d.hand_workers.is_empty());
    assert!(d.mod_unhanded(sid).is_empty());
    assert!(!d.hand_input_allowed(t, retry));
    assert!(!d.owed.contains_key(&sid));
    let saved = store::load(&d.paths).unwrap();
    let h = &saved.board.ticket(t).unwrap().open_hands[0];
    let attempt = h.operations.last().unwrap();
    assert_eq!(attempt.operation, retry);
    assert!(matches!(crate::server::person_hands::answers::replay(
        &saved.board.ticket(t).unwrap().person_hands(), retry, &attempt.request
    ), Some(Response::HandReceipt { receipt }) if receipt.status == "not_sent"));

    let mut other = Phone::connect(&mut d);
    let row = other.send(&mut d, json!({"op":"snapshot","hand_answers_v2":true}));
    let row = &row["tickets"][0]["person_hands"][0];
    assert_eq!(row["status"], "delivery_unknown");
    assert_eq!(row["review"]["previous"], first["operation"]);
    let mut normal = answer_hand(t, "q", "answer", "First words");
    normal["input"]["revision"] = row["revision"].clone();
    assert_eq!(other.send(&mut d, normal)["result"], "rejected");
    again["operation"] = json!(uuid::Uuid::new_v4());
    again["input"]["revision"] = row["revision"].clone();
    again["input"]["text"] = json!("Resend");
    assert_eq!(other.send(&mut d, again.clone())["result"], "rejected");
    again["input"]["text"] = json!("Send again");
    assert_eq!(other.send(&mut d, again)["summary"]["status"], "queued");
}
