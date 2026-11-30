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
        let id = self.next;
        self.next += 1;
        let packet =
            json!({"id":id,"incarnation":d.control.incarnation.to_hex(),"request":request});
        let record = self.client.seal(&self.keys, packet).unwrap();
        d.on_control(
            d.control.generation,
            NetEvent::Frame(Wire::Packet { peer: "p".into(), record }),
        );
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
