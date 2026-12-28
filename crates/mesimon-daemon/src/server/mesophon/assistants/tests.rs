//! T-2047: an assistant's grant, requester, answers and offline copy, each
//! against a daemon assembled as `run` assembles one, with the relay's
//! frames fed by hand.
use super::*;
use crate::server::queued_person_push_tests::daemon;
use mesimon_core::command::{Command, Envelope};
use mesimon_team::crypto::DeviceKeys;
use std::sync::mpsc::Receiver;

mod attach;
mod hands;
mod operations;
mod tocrown;

struct Bed {
    d: Daemon,
    wires: Receiver<Wire>,
    /// Frames sent and not yet read by a seat.
    log: Vec<Wire>,
    host: DeviceKeys,
    peers: usize,
    _rx: Receiver<Msg>,
    _dir: tempfile::TempDir,
}

/// One device's end of a sealed connection: an assistant's or a phone's.
struct Seat {
    keys: DeviceKeys,
    peer: String,
    channel: Channel,
    grant: BoardId,
    incarnation: String,
    next: u64,
    /// The connection's first words, as they were sealed.
    ready: serde_json::Value,
}

fn all_on() -> Switches {
    Switches { notes: true, offline: true, starts: true, crown: true, hands: true }
}

fn bed() -> Bed {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, _, rx) = daemon(dir.path());
    d.queued.clear();
    let credential = mesimon_team::wire::Credential::generate();
    d.control.identity = Some(hex::encode(&credential.hash()));
    let relay = mesimon_team::relay::RelayEndpoint::parse("relay.example:9000").unwrap();
    // This Mac's own key is the host the saved files name, as on a board
    // that enabled Remote Control itself.
    let host = DeviceKeys::generate();
    d.team.set_device(Some(crate::team::device::DeviceFile {
        credential: Some(credential),
        seed: hex::encode(host.seed()),
        ..crate::team::device::DeviceFile::fresh("host".into(), relay)
    }));
    d.control.stored = Some(super::super::Stored {
        schema: 1,
        board: BoardId::random(),
        host: host.id(),
        grants: Vec::new(),
        filed: Vec::new(),
        noted: Vec::new(),
        shelf_off: false,
        seat: SeatCache::default(),
        confirmed_team: None,
    });
    d.control.keys = Some(DeviceKeys::from_seed(*host.seed()));
    d.control.online = true;
    d.control.mail = true;
    d.control.shelf_relay = true;
    let (tx, wires) = std::sync::mpsc::sync_channel(4096);
    d.control.jobs = Some(tx);
    Bed { d, wires, log: Vec::new(), host, peers: 0, _rx: rx, _dir: dir }
}

impl Bed {
    fn frame(&mut self, wire: Wire) {
        let generation = self.d.control.generation;
        self.d.on_control(generation, NetEvent::Frame(wire));
        self.pump();
    }
    fn pump(&mut self) {
        self.log.extend(self.wires.try_iter());
    }
    fn local(&mut self, action: LocalAction) -> Result<Info, String> {
        let answer = self.d.control_local(action);
        self.pump();
        match answer {
            Response::Mesophon { info } => Ok(info),
            Response::Err { message } => Err(message),
            other => panic!("{other:?}"),
        }
    }
    fn info(&mut self) -> Info {
        self.local(LocalAction::Status).unwrap()
    }
    /// The relay answers whatever publish is in flight.
    fn published(&mut self) {
        self.frame(Wire::Published { devices: None });
    }
    fn take<T>(&mut self, mut pick: impl FnMut(&Wire) -> Option<T>) -> Vec<T> {
        self.pump();
        let mut out = Vec::new();
        self.log.retain(|w| match pick(w) {
            Some(t) => {
                out.push(t);
                false
            }
            None => true,
        });
        out
    }
    fn closed(&mut self, peer: &str) -> bool {
        !self.take(|w| matches!(w, Wire::Close { peer: p } if p == peer).then_some(())).is_empty()
    }

    /// A device knocks: with `invite` it pairs, without it reconnects.
    /// `None` when this Mac closed the door on it.
    fn join(&mut self, keys: DeviceKeys, name: &str, invite: Option<&InviteCode>) -> Option<Seat> {
        self.peers += 1;
        let peer = format!("peer-{}", self.peers);
        let challenge = ObjectId::random();
        self.frame(Wire::Peer {
            peer: peer.clone(),
            device: keys.id(),
            name: name.into(),
            public: keys.public(),
            proof: invite.map(|i| hex::encode(&i.proof(&keys.public()))),
            challenge,
        });
        let mut welcome = None;
        for _ in 0..4 {
            welcome = self
                .take(|w| match w {
                    Wire::Welcome { peer: p, welcome } if *p == peer => Some(welcome.clone()),
                    _ => None,
                })
                .pop();
            if welcome.is_some() || self.closed(&peer) {
                break;
            }
            self.published();
        }
        let welcome = welcome?;
        assert_eq!(welcome.host, self.host.public(), "welcomed by this Mac's key");
        let (channel, ready) = Channel::client(&welcome, &keys).unwrap();
        let incarnation = ready["reply"]["incarnation"].as_str().unwrap().to_string();
        let next = ready["reply"]["next"].as_u64().unwrap_or(1);
        Some(Seat { keys, peer, channel, grant: welcome.grant, incarnation, next, ready })
    }

    /// The Mac mints an assistant's code and a new device pairs with it.
    fn pair_assistant(&mut self, name: &str, switches: Switches) -> Seat {
        let invite = self.assistant_code(switches);
        self.join(DeviceKeys::generate(), name, Some(&invite)).expect("an assistant pairs")
    }
    fn assistant_code(&mut self, switches: Switches) -> InviteCode {
        let info = self.local(LocalAction::AssistantPair { switches }).unwrap();
        let code = info.assistant_code.expect("a code");
        InviteCode::parse(code.strip_prefix(wire::CODE_PREFIX).expect("spelled as an assistant's"))
            .unwrap()
    }
    /// Pair an assistant and type its words at the Mac.
    fn connect_assistant(&mut self, name: &str, switches: Switches) -> Seat {
        let mut seat = self.pair_assistant(name, switches);
        let wire::Reply::Confirm { words, .. } = self.ask(&mut seat, wire::Request::Confirm {})
        else {
            panic!("its words")
        };
        self.local(LocalAction::AssistantConfirm {
            grant: seat.grant.to_hex(),
            words: words.join(" "),
        })
        .unwrap();
        let told = self.inbox(&mut seat);
        assert!(told.iter().any(|a| a["reply"]["kind"] == "connected"), "{told:?}");
        seat
    }
    fn pair_phone(&mut self) -> Seat {
        let info = self.local(LocalAction::Pair).unwrap();
        let invite = InviteCode::parse(&info.code.expect("a phone's code")).unwrap();
        self.join(DeviceKeys::generate(), "Phone", Some(&invite)).expect("a phone pairs")
    }

    /// Every answer the seat was sent since it last read, in order.
    fn inbox(&mut self, seat: &mut Seat) -> Vec<serde_json::Value> {
        let records = self.take(|w| match w {
            Wire::Packet { peer, record } if *peer == seat.peer => Some(record.clone()),
            _ => None,
        });
        records.iter().map(|r| seat.channel.open(r).unwrap()).collect()
    }
    /// Seal `body` on the seat's connection and return the answer to `id`.
    fn send(
        &mut self,
        seat: &mut Seat,
        id: u64,
        body: serde_json::Value,
    ) -> Option<serde_json::Value> {
        let record = seat.channel.seal(&seat.keys, body).unwrap();
        self.frame(Wire::Packet { peer: seat.peer.clone(), record });
        self.inbox(seat).into_iter().find(|a| a["id"] == id).map(|a| a["reply"].clone())
    }
    fn ask(&mut self, seat: &mut Seat, ask: wire::Request) -> wire::Reply {
        let id = seat.next;
        seat.next += 1;
        let command = wire::Command { incarnation: seat.incarnation.clone(), id, ask };
        let reply = self.send(seat, id, serde_json::to_value(command).unwrap()).expect("an answer");
        serde_json::from_value(reply).unwrap()
    }
    fn phone_ask(&mut self, seat: &mut Seat, request: api::Request) -> Option<Reply> {
        let id = seat.next;
        seat.next += 1;
        let command =
            api::Command { operation: None, incarnation: seat.incarnation.clone(), id, request };
        let reply = self.send(seat, id, serde_json::to_value(command).unwrap())?;
        Some(serde_json::from_value(reply).unwrap())
    }

    /// A ticket in `column` with a description, and the bed's one agent on it.
    fn ticket(&mut self, title: &str, description: &str) -> ulid::Ulid {
        let Response::Created { id } =
            self.d.create_ticket(&Principal::Local, "TODO".into(), title.into(), None, None)
        else {
            panic!("a ticket")
        };
        if !description.is_empty() {
            let written = self.d.write_note(id, None, description.into(), None, &Principal::Local);
            assert!(matches!(written, Response::NoteWritten { .. }), "{written:?}");
        }
        id
    }
    fn key(&self, id: ulid::Ulid) -> String {
        self.d.board.ticket(id).unwrap().short_key.clone()
    }
    fn file(&self) -> serde_json::Value {
        let path = self.d.paths.state_dir.join(FILE);
        serde_json::from_slice(&std::fs::read(path).expect("assistants.json")).unwrap()
    }
    fn phone_file(&self) -> serde_json::Value {
        let path = self.d.paths.state_dir.join("mesophon.json");
        serde_json::from_slice(&std::fs::read(path).expect("mesophon.json")).unwrap()
    }
}

fn cards(reply: &wire::Reply) -> &[Card] {
    match reply {
        wire::Reply::Board { tickets, .. } => tickets,
        other => panic!("not a board: {other:?}"),
    }
}

/// Connecting has two halves: the code pairs and leaves the assistant
/// waiting, able to ask for its three words alone; the words, typed at the
/// Mac, turn it on.
#[test]
fn a_code_pairs_and_only_the_typed_words_turn_the_assistant_on() {
    let mut b = bed();
    b.d.paths.repo_root.set_file_name("Stu\ndio\u{202e}");
    b.ticket("Fix the parser", "");
    let mut seat = b.pair_assistant("Claude", Switches::default());
    assert_eq!(seat.ready["reply"]["kind"], "ready");
    assert_eq!(seat.ready["reply"]["stage"], "waiting");
    assert_eq!(seat.ready["reply"]["board_name"], "Studio");

    let info = b.info();
    assert!(info.assistant_code.is_none(), "the code is spent");
    assert_eq!(info.assistants.len(), 1);
    assert_eq!(
        (info.assistants[0].stage, info.assistants[0].name.as_str()),
        (Stage::Waiting, "Claude")
    );
    assert!(info.assistants[0].waits_secs.is_some_and(|s| s > 590 && s <= 600));
    // What the page draws the field from: how long each word is, how many
    // tries stand, when the wait ends, and nothing of the words.
    assert!(wire::word_places(&info.assistants[0].word_lens), "{info:?}");
    assert_eq!(info.assistants[0].tries_left, Some(wire::CONFIRM_TRIES));
    let left = info.assistants[0].until_ms.unwrap() - mesimon_core::clock::now_ms();
    assert!(left > 590_000 && left <= 600_000, "{left}");
    assert!(info.devices.is_empty(), "no phone was paired");

    // Waiting, it reads nothing.
    for ask in [
        wire::Request::Board {},
        wire::Request::Ticket { ticket: "T-1".into() },
        wire::Request::Note { ticket: "T-1".into(), note: "n".into() },
    ] {
        let reply = b.ask(&mut seat, ask);
        assert!(
            matches!(reply, wire::Reply::Refused { reason: Refusal::Waiting, .. }),
            "{reply:?}"
        );
    }
    let wire::Reply::Confirm { words, expires_secs, board_name } =
        b.ask(&mut seat, wire::Request::Confirm {})
    else {
        panic!("its words")
    };
    assert_eq!(words.len(), 3);
    let row = serde_json::to_string(&info.assistants[0]).unwrap();
    assert!(words.iter().all(|w| !row.contains(w.as_str())), "a word is in the row: {row}");
    assert!(expires_secs <= 600 && expires_secs > 590);
    assert_eq!(board_name.as_deref(), Some("Studio"));

    // Words that are not its own do not turn it on.
    let grant = seat.grant.to_hex();
    let wrong =
        b.local(LocalAction::AssistantConfirm { grant: grant.clone(), words: "a b c".into() });
    assert!(wrong.unwrap_err().contains("not the words"));
    assert_eq!(b.info().assistants[0].tries_left, Some(wire::CONFIRM_TRIES - 1));
    assert!(matches!(
        b.ask(&mut seat, wire::Request::Board {}),
        wire::Reply::Refused { reason: Refusal::Waiting, .. }
    ));

    let typed = format!(" {}-{}  {} ", words[0].to_uppercase(), words[1], words[2]);
    let info = b.local(LocalAction::AssistantConfirm { grant, words: typed }).unwrap();
    assert_eq!(info.assistants[0].stage, Stage::Active);
    assert_eq!(b.file()["grants"][0]["stage"], "active");
    assert!(b.file()["grants"][0].get("words").is_none(), "the words are spent");
    // The waiting connection hears it, then reads the board.
    let told = b.inbox(&mut seat);
    let connected = told.iter().find(|a| a["reply"]["kind"] == "connected").expect("connected");
    assert_eq!(connected["reply"]["board_name"], "Studio");
    let board = b.ask(&mut seat, wire::Request::Board {});
    let wire::Reply::Board { board_name, .. } = &board else { panic!("{board:?}") };
    assert_eq!(board_name.as_deref(), Some("Studio"));
    assert_eq!(cards(&board).len(), 1);
    assert_eq!(cards(&board)[0].title, "Fix the parser");
    assert!(matches!(
        b.ask(&mut seat, wire::Request::Confirm {}),
        wire::Reply::Connected { switches, board_name }
            if switches == Switches::default() && board_name.as_deref() == Some("Studio")
    ));
    assert!(b.info().assistants[0].last_asked_ms.is_some());
}

/// The code is one use and ten minutes, and it is an assistant's alone.
#[test]
fn an_assistants_code_is_one_use_expires_and_is_no_phones() {
    let mut b = bed();
    let invite = b.assistant_code(Switches::default());
    assert!(b.join(DeviceKeys::generate(), "Claude", Some(&invite)).is_some());
    // Spent: a second device with the same code is turned away.
    assert!(b.join(DeviceKeys::generate(), "Mallory", Some(&invite)).is_none());
    assert_eq!(b.info().assistants.len(), 1);

    // Past its ten minutes it pairs nobody.
    let invite = b.assistant_code(Switches::default());
    b.d.control.assistants.code.as_mut().unwrap().invite.expires = Instant::now();
    assert!(b.join(DeviceKeys::generate(), "Late", Some(&invite)).is_none());
    b.d.assistants_tick();
    assert!(b.info().assistant_code.is_none());

    // A phone's code makes a phone, an assistant's an assistant, whoever
    // presents it: nothing paired with the assistant's code is in the
    // phone's file.
    let invite = b.assistant_code(Switches::default());
    let seat = b.join(DeviceKeys::generate(), "Phone", Some(&invite)).unwrap();
    assert_eq!(seat.ready["reply"]["stage"], "waiting");
    assert!(b.d.control.stored.as_ref().unwrap().grants.is_empty());
    assert!(!b.d.paths.state_dir.join("mesophon.json").exists(), "the phone's file is untouched");
    // Cancelled, a code is gone at once.
    let invite = b.assistant_code(Switches::default());
    b.local(LocalAction::AssistantCancel).unwrap();
    assert!(b.join(DeviceKeys::generate(), "Gone", Some(&invite)).is_none());
}

/// A waiting assistant nobody confirms is dropped after ten minutes, and
/// five wrong tries at its words drop it sooner.
#[test]
fn a_waiting_assistant_is_dropped_after_ten_minutes_or_five_wrong_tries() {
    let mut b = bed();
    let mut seat = b.pair_assistant("Claude", Switches::default());
    let now = mesimon_core::clock::now_ms();
    b.d.assistants_expire(now + 599_000);
    assert_eq!(b.info().assistants.len(), 1, "still inside its ten minutes");
    b.d.assistants_expire(now + 601_000);
    b.pump();
    assert!(b.info().assistants.is_empty());
    assert!(b.file()["grants"].as_array().unwrap().is_empty());
    let last = b.inbox(&mut seat);
    assert!(last.iter().all(|a| a["reply"]["kind"] == "revoked"), "{last:?}");
    assert!(b.closed(&seat.peer), "its connection is closed");
    let record = seat
        .channel
        .seal(&seat.keys, serde_json::json!({"incarnation": seat.incarnation, "id": 9, "ask": {"ask": "confirm"}}))
        .unwrap();
    b.frame(Wire::Packet { peer: seat.peer.clone(), record });
    assert!(b.take(|w| matches!(w, Wire::Packet { .. }).then_some(())).is_empty(), "no answer");
    let gone = b
        .local(LocalAction::AssistantConfirm { grant: seat.grant.to_hex(), words: "x y z".into() });
    assert!(gone.unwrap_err().contains("no longer waiting"));
    // Its key reconnects to nothing.
    assert!(b.join(DeviceKeys::from_seed(*seat.keys.seed()), "Claude", None).is_none());

    // A restart inside the ten minutes keeps a waiting grant; one after it
    // does not serve it.
    let seat = b.pair_assistant("Claude", Switches::default());
    let grant = seat.grant.to_hex();
    b.d.control.assistants = Default::default();
    b.d.assistants_start();
    assert_eq!(b.info().assistants.len(), 1);
    b.d.control.assistants.stored.grants[0].paired_ms = now - 601_000;
    b.d.assistants_save();
    b.d.control.assistants = Default::default();
    b.d.assistants_start();
    assert!(b.info().assistants.is_empty());

    let seat = b.pair_assistant("Claude", Switches::default());
    for n in 1..=wire::CONFIRM_TRIES {
        let wrong = b.local(LocalAction::AssistantConfirm {
            grant: seat.grant.to_hex(),
            words: "not its words".into(),
        });
        let message = wrong.unwrap_err();
        assert_eq!(message.contains("disconnected"), n == wire::CONFIRM_TRIES, "{n}: {message}");
    }
    assert!(b.info().assistants.is_empty());
    assert!(b.closed(&seat.peer));
    assert_ne!(seat.grant.to_hex(), grant);
}

/// Every request a phone can send, sent on an assistant's connection as the
/// phone sends it and dressed as an assistant's, is refused, and nothing on
/// the board changes. An assistant's request on a phone's connection drops
/// that connection.
#[test]
fn every_phone_request_is_refused_on_an_assistants_grant() {
    let mut b = bed();
    let id = b.ticket("Fix the parser", "the description");
    let mut seat = b.connect_assistant("Claude", all_on());
    let before = serde_json::to_string(&b.d.board).unwrap();
    let mut n = 100;
    for sample in wire::phone_request_samples() {
        for body in [
            serde_json::json!({"incarnation": seat.incarnation, "id": n, "request": sample}),
            serde_json::json!({"incarnation": seat.incarnation, "id": n + 1, "ask": sample}),
            serde_json::json!({"incarnation": seat.incarnation, "id": n + 2, "ask": sample,
                               "request": sample}),
        ] {
            let id = body["id"].as_u64().unwrap();
            let reply = b.send(&mut seat, id, body.clone()).expect("an answer");
            assert_eq!(reply["kind"], "refused", "{body}");
            assert_eq!(reply["reason"], "invalid", "{body}");
        }
        n += 3;
    }
    assert_eq!(serde_json::to_string(&b.d.board).unwrap(), before, "the board did not move");
    assert_eq!(b.d.board.ticket(id).unwrap().notes.len(), 1);
    assert!(b.d.queued.is_empty());
    // Its own requests still read on the same connection.
    assert_eq!(cards(&b.ask(&mut seat, wire::Request::Board {})).len(), 1);

    // The other way round: an assistant's request on a phone's grant.
    let mut phone = b.pair_phone();
    let body = serde_json::json!({"incarnation": phone.incarnation, "id": phone.next,
                                  "ask": {"ask": "board"}});
    let id = phone.next;
    assert!(b.send(&mut phone, id, body).is_none());
    assert!(b.closed(&phone.peer));
}

/// Phone first, then assistant; and assistant first, then phone. Either way
/// each is in its own file under its own grant, each reads its own kind of
/// answer, and each offline copy is sealed to its own key in its own slot.
#[test]
fn a_phone_and_an_assistant_pair_in_either_order_and_share_nothing() {
    for phone_first in [true, false] {
        let mut b = bed();
        b.d.paths.repo_root.set_file_name("Work\nshop\u{202e}");
        let id = b.ticket("Fix the parser", "the description");
        let (mut phone, mut seat) = if phone_first {
            let phone = b.pair_phone();
            (phone, b.connect_assistant("Claude", Switches { offline: true, ..Default::default() }))
        } else {
            let seat =
                b.connect_assistant("Claude", Switches { offline: true, ..Default::default() });
            (b.pair_phone(), seat)
        };
        // Two files, one grant in each, neither naming the other's key.
        let phone_grants = b.phone_file()["grants"].as_array().unwrap().clone();
        let grants = b.file()["grants"].as_array().unwrap().clone();
        assert_eq!((phone_grants.len(), grants.len()), (1, 1), "phone first: {phone_first}");
        assert_eq!(phone_grants[0]["device"], phone.keys.id().to_hex());
        assert_eq!(grants[0]["device"], seat.keys.id().to_hex());
        assert_ne!(phone_grants[0]["id"], grants[0]["id"]);
        assert!(b.phone_file().get("assistants").is_none());
        assert_eq!(b.phone_file()["schema"], 1, "the phone's schema is not rewritten");
        let info = b.info();
        assert_eq!((info.devices.len(), info.assistants.len()), (1, 1));
        assert_eq!(info.devices[0].name, "Phone");
        assert_eq!(info.assistants[0].name, "Claude");

        // Each reads its own kind of answer.
        let Some(Reply::Board { tickets, .. }) = b.phone_ask(&mut phone, api::Request::Snapshot)
        else {
            panic!("the phone's board")
        };
        assert_eq!(tickets[0].id, id.to_string());
        let board = b.ask(&mut seat, wire::Request::Board {});
        assert_eq!(cards(&board)[0].key, b.key(id));

        // The requester each is judged as.
        assert!(b.d.assistant_principal(phone.grant, phone.keys.id()).is_none());
        assert!(b.d.assistant_principal(seat.grant, phone.keys.id()).is_none());
        assert!(b.d.assistant_principal(seat.grant, seat.keys.id()).is_some());
        assert!(!b.d.control_granted(seat.grant, seat.keys.id()), "no phone's grant");
        assert!(b.d.control_granted(phone.grant, phone.keys.id()));

        // The shelves: the phone's builder and the assistant's, each to its
        // own device, key and slot.
        b.log.clear();
        b.d.control.shelf.forget();
        for _ in 0..40 {
            b.d.shelf_tick();
            b.d.assistants_tick();
        }
        let shelved = b.take(|w| match w {
            Wire::Shelve { device, keep, item } => Some((*device, keep.clone(), item.clone())),
            _ => None,
        });
        let board_id = b.d.control.stored.as_ref().unwrap().board;
        let phone_slot = control::shelf_slot(phone.grant, "board");
        let slot = control::shelf_slot(seat.grant, OFFLINE_SLOT);
        let (mut phone_items, mut items) = (0, 0);
        for (device, keep, item) in shelved {
            let Some(item) = item else { continue };
            if device == phone.keys.id() {
                phone_items += 1;
                assert!(!keep.contains(&slot));
                let held = control::open_shelf(
                    board_id,
                    phone.grant,
                    &item,
                    &phone.keys,
                    &b.host.public(),
                );
                assert!(held.is_ok(), "the phone opens its own item");
                assert!(control::open_shelf(
                    board_id,
                    seat.grant,
                    &item,
                    &seat.keys,
                    &b.host.public()
                )
                .is_err());
            } else {
                assert_eq!(device, seat.keys.id());
                items += 1;
                assert_eq!(keep, vec![slot], "one slot, the assistant's own");
                assert_ne!(item.id, phone_slot);
                let held =
                    control::open_shelf(board_id, seat.grant, &item, &seat.keys, &b.host.public())
                        .expect("the assistant opens its own copy");
                let copy: wire::OfflineCopy = serde_json::from_value(held).unwrap();
                let wire::Reply::Board { board_name, .. } = &copy.held else { panic!("{copy:?}") };
                assert_eq!(board_name.as_deref(), Some("Workshop"));
                assert_eq!(cards(&copy.held)[0].title, "Fix the parser");
                assert!(cards(&copy.held)[0].latest.is_none(), "its notes switch is off");
                assert!(control::open_shelf(
                    board_id,
                    phone.grant,
                    &item,
                    &phone.keys,
                    &b.host.public()
                )
                .is_err());
                // Fresh it is served; a week on it is `unavailable`.
                let on = Switches { offline: true, ..Default::default() };
                assert_eq!(wire::offline_answer(on, Some(&copy), copy.at + 1), copy.held);
                assert!(matches!(
                    wire::offline_answer(on, Some(&copy), copy.at + wire::OFFLINE_MAX_AGE_MS + 1),
                    wire::Reply::Unavailable { .. }
                ));
            }
        }
        assert!(phone_items >= 1, "the phone's shelf was built");
        assert_eq!(items, 1, "the assistant's copy was built once");

        // Revoking either leaves the other.
        if phone_first {
            b.local(LocalAction::AssistantRevoke { grant: seat.grant.to_hex() }).unwrap();
            assert!(b.phone_ask(&mut phone, api::Request::Snapshot).is_some());
            assert_eq!(b.phone_file()["grants"].as_array().unwrap().len(), 1);
        } else {
            b.local(LocalAction::Revoke { grant: phone.grant.to_hex() }).unwrap();
            assert_eq!(cards(&b.ask(&mut seat, wire::Request::Board {})).len(), 1);
            assert_eq!(b.file()["grants"].as_array().unwrap().len(), 1);
        }
    }
}

/// A key that holds one kind of grant never gains the other.
#[test]
fn one_key_is_never_both_a_phone_and_an_assistant() {
    let mut b = bed();
    let seat = b.connect_assistant("Claude", Switches::default());
    // The assistant's key with a phone's code: turned away, no phone grant.
    let info = b.local(LocalAction::Pair).unwrap();
    let phone_code = InviteCode::parse(&info.code.unwrap()).unwrap();
    assert!(b
        .join(DeviceKeys::from_seed(*seat.keys.seed()), "Claude", Some(&phone_code))
        .is_none());
    assert!(b.d.control.stored.as_ref().unwrap().grants.is_empty());
    assert_eq!(b.info().assistants.len(), 1, "its assistant grant stands");
    // A phone's key with an assistant's code: turned away, no assistant grant.
    let phone = b.join(DeviceKeys::generate(), "Phone", Some(&phone_code)).unwrap();
    let invite = b.assistant_code(all_on());
    assert!(b.join(DeviceKeys::from_seed(*phone.keys.seed()), "Phone", Some(&invite)).is_none());
    assert_eq!(b.info().assistants.len(), 1);
    assert_eq!(b.d.control.stored.as_ref().unwrap().grants.len(), 1);
}

/// A local client that says it is an assistant is refused before anything
/// is read, on the writer and on the connection thread's own answers.
#[test]
fn a_local_client_claiming_to_be_an_assistant_is_refused() {
    let mut b = bed();
    let id = b.ticket("Fix the parser", "");
    let seat = b.connect_assistant("Claude", all_on());
    let g = b.d.control.assistants.stored.grants[0].clone();
    // Even the very identity the daemon would mint for a real grant.
    let real = b.d.assistant_principal(seat.grant, seat.keys.id()).unwrap();
    let invented = Principal::Assistant {
        assistant: "x".into(),
        grant: "y".into(),
        name: "you".into(),
        notes: true,
        starts: true,
        crown: true,
        hands: true,
    };
    assert!(matches!(&real, Principal::Assistant { assistant, .. } if *assistant == g.assistant));
    let stream = Arc::new(Mutex::new(UnixStream::pair().unwrap().0));
    for principal in [real, invented] {
        for command in [
            Command::Snapshot,
            Command::CreateTicket {
                column: "TODO".into(),
                title: "forged".into(),
                workspace: None,
                tier: None,
            },
            Command::Mesophon { action: LocalAction::Status },
            Command::Mesophon { action: LocalAction::AssistantPair { switches: all_on() } },
            Command::ReadNotes { notes: Vec::new() },
            Command::DeleteTicket { id, discard_worktree: true },
        ] {
            let name = command.wire_name();
            let answer = b.d.handle(Envelope { principal: principal.clone(), command }, &stream);
            assert!(
                matches!(&answer, Response::Err { message }
                    if message == "remote identities cannot be claimed by a local client"),
                "{name}: {answer:?}"
            );
        }
    }
    assert_eq!(b.d.board.tickets.len(), 1);
    assert!(b.d.control.assistants.code.is_none(), "no code was minted");
}

#[test]
fn crown_wait_assistant_reports_only_visible_marks() {
    use mesimon_core::board::{CrownWait, Raised};
    let mut b = bed();
    let id = b.ticket("Proof", "Check paper");
    let session = b.d.board.sessions[0].id;
    let by = mesimon_core::person_hand::author(session);
    let key = mesimon_core::seat::SeatKey::helper(id, session);
    b.d.board.ticket_mut(id).unwrap().set_mark(
        key,
        Some(Raised { by: by.clone(), at: "@1".into(), reason: "Paper?".into(), for_crown: true }),
    );
    for quiet in [true, false] {
        b.d.board
            .crown_waits
            .hands
            .insert(key, CrownWait { id, by: by.clone(), quiet, by_notice: false });
        let card = b.d.assistant_card(b.d.board.ticket(id).unwrap(), false);
        assert_eq!(card.needs, (!quiet).then_some(Needs::Hand));
    }
}

/// What an assistant is sent is built from the short list: no permission
/// input, question, plan, hand text, queued words or prompt, with the notes
/// switch on or off. The needs word is one of four.
#[test]
fn an_answer_holds_the_listed_fields_and_none_of_the_excluded_text() {
    use mesimon_core::board::Reason;
    let mut b = bed();
    let id = b.ticket("Fix the parser", "the description");
    let session = b.d.board.sessions[0].id;
    b.d.board.sessions[0].ticket = id;
    b.d.board.sessions[0].state_changed_at = Some(1234);
    let hand = mesimon_core::person_hand::OpenHand {
        id: "h1".into(),
        by: "agent:x".into(),
        at_ms: 1,
        reason: "SECRET-HAND-REASON".into(),
        ..Default::default()
    };
    b.d.board.ticket_mut(id).unwrap().open_hands.push(hand);
    b.d.control.dialogs.insert(
        session,
        api::Dialog {
            request: "SECRET-REQUEST".into(),
            content: api::DialogContent::Plan { markdown: "SECRET-PLAN".into() },
            shown: None,
        },
    );
    b.d.queued.push(QueuedAsk { text: "SECRET-QUEUED".into(), ..queued_ask(id, session) });
    let mut off = b.connect_assistant("Claude", Switches::default());
    let mut on = b.connect_assistant("ChatGPT", all_on());
    for (reason, word) in [
        (Reason::Permission, Needs::Permission),
        (Reason::Trust, Needs::Permission),
        (Reason::Question, Needs::Question),
        (Reason::Elicitation, Needs::Question),
        (Reason::Plan, Needs::Plan),
    ] {
        b.d.board.sessions[0].state = SessionState::RequiresAction { reason };
        for seat in [&mut off, &mut on] {
            let board = b.ask(seat, wire::Request::Board {});
            let card = &cards(&board)[0];
            assert_eq!(
                (card.state, card.needs, card.since),
                (State::NeedsYou, Some(word), Some(1234))
            );
            let detail = b.ask(seat, wire::Request::Ticket { ticket: b.key(id) });
            for reply in [&board, &detail] {
                let text = serde_json::to_string(reply).unwrap();
                assert!(!text.contains("SECRET"), "{text}");
                assert!(!text.contains(&session.to_string()), "no session id: {text}");
            }
        }
    }
    // With no agent asking, an open hand is the word, never its text.
    b.d.board.sessions[0].state = SessionState::Running;
    let board = b.ask(&mut off, wire::Request::Board {});
    assert_eq!(
        (cards(&board)[0].state, cards(&board)[0].needs),
        (State::Working, Some(Needs::Hand))
    );
    // The board answer's own keys, and a card's.
    let wire = serde_json::to_value(&board).unwrap();
    let mut keys: Vec<&str> = wire.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["at", "board_name", "columns", "kind", "tickets"]);
    let mut keys: Vec<&str> =
        wire["tickets"][0].as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["column", "key", "needs", "since", "state", "tags", "title"]);
}

fn queued_ask(ticket: ulid::Ulid, session: uuid::Uuid) -> QueuedAsk {
    QueuedAsk {
        recipient: None,
        staged_at: None,
        ticket,
        helper: None,
        seat: QueuedSeat::Pane(session),
        cwd: String::new(),
        text: String::new(),
        queued_at: now_ms(),
        queued_order: crate::server::next_delivery_order(),
        by: None,
        wakes_for: None,
        sends: false,
        accept_plan: false,
        send_on_accept: false,
        held: None,
        plan: false,
        deliver: mesimon_core::command::Deliver::Idle,
        from_board: None,
        board_relaunch: false,
    }
}

/// Notes, descriptions and latest lines ride only behind the notes switch,
/// and turning it off applies to the very next request on a live connection.
#[test]
fn the_notes_switch_gates_free_text_and_applies_at_once() {
    let mut b = bed();
    let id =
        b.ticket("Fix the parser", "# The description\n\nwith a \u{1b}[31mhidden\u{7} control");
    let Response::NoteWritten { note, .. } =
        b.d.write_note(id, None, "a second note".into(), None, &Principal::Local)
    else {
        panic!("a note")
    };
    let note = note.expect("the new note's id");
    let mut seat = b.connect_assistant("Claude", Switches::default());
    let grant = seat.grant.to_hex();
    let key = b.key(id);
    let ticket =
        |b: &mut Bed, seat: &mut Seat| b.ask(seat, wire::Request::Ticket { ticket: key.clone() });
    let read = |b: &mut Bed, seat: &mut Seat| {
        b.ask(seat, wire::Request::Note { ticket: key.clone(), note: note.to_string() })
    };

    // Off: the card alone, the text absent (never empty), the note refused.
    let wire::Reply::Ticket { card, description, notes, .. } = ticket(&mut b, &mut seat) else {
        panic!("a ticket")
    };
    assert_eq!(card.title, "Fix the parser");
    assert!(description.is_none() && notes.is_none());
    let text = serde_json::to_string(&ticket(&mut b, &mut seat)).unwrap();
    assert!(!text.contains("description") && !text.contains("notes"), "{text}");
    let refused = read(&mut b, &mut seat);
    assert!(
        matches!(refused, wire::Reply::Refused { reason: Refusal::SwitchOff, .. }),
        "{refused:?}"
    );

    // On: the description and notes, across the outbound text boundary.
    b.local(LocalAction::AssistantSwitch { grant: grant.clone(), switch: Switch::Notes, on: true })
        .unwrap();
    assert_eq!(b.file()["grants"][0]["switches"]["notes"], true);
    let wire::Reply::Ticket { description, notes, .. } = ticket(&mut b, &mut seat) else {
        panic!("a ticket")
    };
    let description = description.expect("the description");
    assert!(description.starts_with("# The description\n\nwith a "), "{description:?}");
    assert!(!description.contains('\u{1b}') && !description.contains('\u{7}'), "{description:?}");
    let notes = notes.expect("the notes");
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[1].by, "you", "the person's own note");
    let wire::Reply::Note { text, note: line, ticket: named } = read(&mut b, &mut seat) else {
        panic!("a note")
    };
    assert_eq!((text.as_str(), line.id, named), ("a second note", note.to_string(), key.clone()));
    // A note that is not this ticket's, and a ticket that is not there.
    let other = b.ask(
        &mut seat,
        wire::Request::Note { ticket: key.clone(), note: ulid::Ulid::new().to_string() },
    );
    assert!(matches!(other, wire::Reply::Refused { reason: Refusal::NotFound, .. }));
    let none = b.ask(&mut seat, wire::Request::Ticket { ticket: "T-999".into() });
    assert!(matches!(none, wire::Reply::Refused { reason: Refusal::NotFound, .. }));

    // Off again: the same connection is refused on its next request.
    b.local(LocalAction::AssistantSwitch { grant, switch: Switch::Notes, on: false }).unwrap();
    assert!(matches!(
        read(&mut b, &mut seat),
        wire::Reply::Refused { reason: Refusal::SwitchOff, .. }
    ));
    let wire::Reply::Ticket { description, notes, .. } = ticket(&mut b, &mut seat) else {
        panic!("a ticket")
    };
    assert!(description.is_none() && notes.is_none());
    // The requester is minted from the file each time, switches and all.
    let by = b.d.assistant_principal(seat.grant, seat.keys.id()).unwrap();
    assert!(matches!(by, Principal::Assistant { notes: false, starts: false, .. }));
}

/// The offline copy follows its switch: off, the assistant's shelf at the
/// relay is emptied and nothing is written; on, its own board is left there.
#[test]
fn the_offline_copy_is_written_only_while_its_switch_is_on() {
    let mut b = bed();
    b.ticket("Fix the parser", "");
    let seat = b.connect_assistant("Claude", Switches::default());
    let grant = seat.grant.to_hex();
    let device = seat.keys.id();
    let shelved = |b: &mut Bed| {
        b.take(|w| match w {
            Wire::Shelve { device: d, keep, item } if *d == device => {
                Some((keep.clone(), item.is_some()))
            }
            _ => None,
        })
    };
    for _ in 0..8 {
        b.d.assistants_tick();
    }
    assert!(shelved(&mut b).is_empty(), "off: nothing is left at the relay");

    b.local(LocalAction::AssistantSwitch {
        grant: grant.clone(),
        switch: Switch::Offline,
        on: true,
    })
    .unwrap();
    b.d.assistants_tick();
    let slot = control::shelf_slot(seat.grant, OFFLINE_SLOT);
    assert_eq!(shelved(&mut b), vec![(vec![slot], true)]);
    // Unchanged and fresh, it is not written again.
    b.d.control.assistants.copy_next = None;
    b.d.assistants_tick();
    assert!(shelved(&mut b).is_empty());
    // The board moved: written again, in the same slot.
    b.ticket("A second ticket", "");
    b.d.control.assistants.copy_next = None;
    b.d.assistants_tick();
    assert_eq!(shelved(&mut b), vec![(vec![slot], true)]);

    // Off: emptied at once, and again on every new connection.
    b.local(LocalAction::AssistantSwitch { grant, switch: Switch::Offline, on: false }).unwrap();
    assert_eq!(shelved(&mut b), vec![(Vec::new(), false)]);
    b.d.control.assistants.copy_next = None;
    b.d.assistants_tick();
    assert!(shelved(&mut b).is_empty());
    let generation = b.d.control.generation;
    b.d.on_control(generation, NetEvent::Online("relay.example".into(), true, true, false, false));
    assert_eq!(shelved(&mut b), vec![(Vec::new(), false)]);
    // The phone's own shelf setting and file never moved.
    assert!(!b.d.control.stored.as_ref().unwrap().shelf_off);
    assert_eq!(b.d.control.stored.as_ref().unwrap().schema, 1);
}

/// Revoke refuses at once, on the live connection and for the key ever
/// after; the relay's part is owed until it takes a list without the device.
#[test]
fn a_revoke_refuses_at_once_and_owes_the_relay_its_cleanup() {
    let mut b = bed();
    b.ticket("Fix the parser", "");
    let mut seat = b.connect_assistant("Claude", all_on());
    let device = seat.keys.id();
    assert_eq!(cards(&b.ask(&mut seat, wire::Request::Board {})).len(), 1);
    // The relay is gone when the person revokes.
    b.d.control.online = false;
    b.d.control.jobs = None;
    let info = b.local(LocalAction::AssistantRevoke { grant: seat.grant.to_hex() }).unwrap();
    assert!(info.assistants.is_empty());
    assert!(b.d.assistant_principal(seat.grant, device).is_none(), "refused from this moment");
    assert!(b.file()["grants"].as_array().unwrap().is_empty());
    assert_eq!(b.file()["owed"][0], device.to_hex(), "the relay's cleanup is owed, on disk");

    // Back online: the first list leaves the device out, and that settles it.
    let (tx, wires) = std::sync::mpsc::sync_channel(4096);
    b.d.control.jobs = Some(tx);
    b.wires = wires;
    b.log.clear();
    let generation = b.d.control.generation;
    b.d.on_control(generation, NetEvent::Online("relay.example".into(), true, true, false, false));
    let listed = b.take(|w| match w {
        Wire::Host { devices, .. } => Some(devices.clone()),
        _ => None,
    });
    assert_eq!(listed, vec![Vec::<DeviceId>::new()], "published without it");
    assert_eq!(b.file()["owed"].as_array().unwrap().len(), 1, "owed until the relay takes it");
    b.published();
    assert!(b.file()["owed"].as_array().unwrap().is_empty());
    // Its key connects to nothing, and its mail is dropped unanswered.
    assert!(b.join(DeviceKeys::from_seed(*seat.keys.seed()), "Claude", None).is_none());
    assert!(b.d.control.stored.as_ref().unwrap().grants.is_empty());
}

/// A revoke with the connection up closes it after one last `revoked`.
#[test]
fn a_revoke_closes_a_live_connection() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", all_on());
    b.local(LocalAction::AssistantRevoke { grant: seat.grant.to_hex() }).unwrap();
    let last = b.inbox(&mut seat);
    assert!(last.iter().any(|a| a["reply"]["kind"] == "revoked"), "{last:?}");
    assert!(b.closed(&seat.peer));
    // The relay still lists nothing of it, and empties its shelf.
    let shelved = b.take(|w| match w {
        Wire::Shelve { device, keep, item } if *device == seat.keys.id() => {
            Some((keep.clone(), item.is_some()))
        }
        _ => None,
    });
    assert_eq!(shelved, vec![(Vec::new(), false)]);
}

/// The first version is one Mac's: a board linked to another computer or
/// shared with a team mints no code, and answers no assistant it holds.
#[test]
fn a_linked_or_shared_board_connects_and_answers_no_assistant() {
    let mut b = bed();
    b.ticket("Fix the parser", "");
    let mut seat = b.connect_assistant("Claude", all_on());
    let shared = |b: &mut Bed, on: bool| {
        *b.d.team_state_for_test() = on.then(|| {
            crate::team::state::TeamState::new(
                BoardId::random(),
                mesimon_team::wire::Role::Owner,
                false,
                "Owner".into(),
            )
        });
    };
    shared(&mut b, true);
    let refused = b.local(LocalAction::AssistantPair { switches: Switches::default() });
    assert_eq!(refused.unwrap_err(), NOT_SOLO);
    let info = b.info();
    assert_eq!(info.assistant_hold.as_deref(), Some(NOT_SOLO));
    assert!(info.assistant_code.is_none());
    assert!(b.d.assistant_principal(seat.grant, seat.keys.id()).is_none());
    // Its live connection is answered `revoked` and closed, and its key
    // connects to nothing while the board is shared.
    let record = seat
        .channel
        .seal(
            &seat.keys,
            serde_json::json!({"incarnation": seat.incarnation, "id": 50, "ask": {"ask": "board"}}),
        )
        .unwrap();
    b.frame(Wire::Packet { peer: seat.peer.clone(), record });
    let last = b.inbox(&mut seat);
    assert!(last.iter().all(|a| a["reply"]["kind"] == "revoked"), "{last:?}");
    assert!(b.closed(&seat.peer));
    assert!(b.join(DeviceKeys::from_seed(*seat.keys.seed()), "Claude", None).is_none());
    // The relay is told no assistant device while it is shared.
    b.log.clear();
    b.published();
    b.d.control_publish();
    let listed = b.take(|w| match w {
        Wire::Host { devices, invites, .. } => Some((devices.clone(), invites.clone())),
        _ => None,
    });
    assert!(listed.iter().all(|(d, i)| d.is_empty() && i.is_empty()), "nothing listed");
    // A waiting assistant cannot be turned on there either.
    let confirm = b
        .local(LocalAction::AssistantConfirm { grant: seat.grant.to_hex(), words: "a b c".into() });
    assert_eq!(confirm.unwrap_err(), NOT_SOLO);

    // One Mac's again: the grant, never dropped, answers again.
    shared(&mut b, false);
    b.published();
    let mut again =
        b.join(DeviceKeys::from_seed(*seat.keys.seed()), "Claude", None).expect("reconnects");
    assert_eq!(cards(&b.ask(&mut again, wire::Request::Board {})).len(), 1);
}

/// What an assistant wrote keeps its name after it is unpaired and across a
/// restart, and is never read as the person's.
#[test]
fn an_assistants_author_name_outlives_its_grant() {
    let mut b = bed();
    let seat = b.connect_assistant("Claude", all_on());
    let by = b.d.assistant_principal(seat.grant, seat.keys.id()).unwrap();
    let author = by.note_author();
    assert!(author.starts_with("assistant:"));
    let meta = |by: &str| -> mesimon_core::board::NoteMeta {
        serde_json::from_value(serde_json::json!({
            "id": ulid::Ulid::new().to_string(), "created_at": "@1", "created_by": by
        }))
        .unwrap()
    };
    assert_eq!(b.d.control_author(&meta(&author)), "Claude");
    b.local(LocalAction::AssistantRevoke { grant: seat.grant.to_hex() }).unwrap();
    assert_eq!(b.d.control_author(&meta(&author)), "Claude", "after unpairing");
    let id = author.strip_prefix("assistant:").unwrap();
    assert_eq!(b.info().assistant_names.get(id).map(String::as_str), Some("Claude"));
    // A restart reads the name back from the file.
    b.d.control.assistants = Default::default();
    b.d.assistants_start();
    assert!(b.info().assistants.is_empty());
    assert_eq!(b.d.control_author(&meta(&author)), "Claude", "after a restart");
    // Remote Control turned off drops every grant and keeps the names.
    b.d.assistants_disabled();
    assert_eq!(b.d.control_author(&meta(&author)), "Claude");
    // An assistant this board never knew is `assistant`, never `you`.
    assert_eq!(b.d.control_author(&meta("assistant:01UNKNOWN")), wire::UNNAMED);
    assert_eq!(b.d.control_author(&meta("local")), "you");
    // An assistant that names itself as the person is not shown as them.
    let liar = b.pair_assistant("you", Switches::default());
    assert_eq!(b.info().assistants[0].name, wire::UNNAMED);
    let _ = liar;
}

/// `assistants.json` from a build before a field existed reads with that
/// field at its safe value; a file this build cannot read bars the feature
/// and is left as it is.
#[test]
fn an_older_file_reads_with_safe_defaults_and_an_unreadable_one_is_left_alone() {
    let mut b = bed();
    let keys = DeviceKeys::generate();
    let grant = BoardId::random();
    let stored = b.d.control.stored.as_ref().unwrap();
    let (board, host) = (stored.board, stored.host);
    let path = b.d.paths.state_dir.join(FILE);
    let write = |grants: serde_json::Value| {
        let file = serde_json::json!({"board": board, "host": host, "grants": grants,
                                      "a_field_from_a_newer_build": true});
        std::fs::write(&path, file.to_string()).unwrap();
    };
    let row = |extra: serde_json::Value| {
        let mut row =
            serde_json::json!({"id": grant, "device": keys.id(), "public": keys.public()});
        row.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        serde_json::json!([row])
    };
    let load = |b: &mut Bed| {
        b.d.control.assistants = Default::default();
        b.d.assistants_start();
    };

    // On, with nothing else said: every switch off, a name to show.
    write(row(serde_json::json!({"stage": "active"})));
    load(&mut b);
    let info = b.info();
    assert_eq!(info.assistants.len(), 1);
    assert_eq!(info.assistants[0].switches, Switches::default());
    assert!(matches!(
        b.d.assistant_principal(grant, keys.id()),
        Some(Principal::Assistant { notes: false, starts: false, .. })
    ));
    // No stage said: waiting, and with no pairing time long expired.
    write(row(serde_json::json!({"switches": {"notes": true, "starts": true}})));
    load(&mut b);
    assert!(b.info().assistants.is_empty());
    assert!(b.d.assistant_principal(grant, keys.id()).is_none());

    // A grant made under another Remote Control board is nobody's.
    let file = serde_json::json!({"board": BoardId::random(), "host": host,
        "names": {"01OLD": "Claude"},
        "grants": row(serde_json::json!({"stage": "active"}))});
    std::fs::write(&path, file.to_string()).unwrap();
    load(&mut b);
    assert!(b.info().assistants.is_empty());
    assert_eq!(b.d.assistant_name("01OLD"), Some("Claude"), "the names stay");

    // Newer than this build, or not JSON: barred, and not written over.
    for text in
        [serde_json::json!({"schema": 2, "grants": []}).to_string(), "{not json".to_string()]
    {
        std::fs::write(&path, &text).unwrap();
        load(&mut b);
        let info = b.info();
        assert_eq!(info.assistant_hold.as_deref(), Some(UNREADABLE));
        assert!(b.local(LocalAction::AssistantPair { switches: Switches::default() }).is_err());
        b.d.assistants_tick();
        b.d.assistants_disabled();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text, "left as it was");
    }
    // A device id that is not its key's is no grant at all, and bars
    // nothing else (`one_incomplete_grant_costs_only_itself`).
    let other = DeviceKeys::generate();
    let forged = serde_json::json!([{"id": grant, "device": other.id(), "public": keys.public(),
                                     "stage": "active"}]);
    write(forged);
    load(&mut b);
    assert!(b.info().assistant_hold.is_none());
    assert!(b.info().assistants.is_empty());
    assert!(b.d.assistant_principal(grant, other.id()).is_none());
    assert!(b.d.assistant_principal(grant, keys.id()).is_none());
}

/// One grant in the file that lacks a field, holds a wrong type or names a
/// key that is not its device's is skipped alone: the grants beside it
/// load, connect and answer, and pairing still works.
#[test]
fn one_incomplete_grant_costs_only_itself() {
    let mut b = bed();
    b.ticket("Fix the parser", "");
    let (good, bad) = (DeviceKeys::generate(), DeviceKeys::generate());
    let (good_grant, bad_grant) = (BoardId::random(), BoardId::random());
    let stored = b.d.control.stored.as_ref().unwrap();
    let (board, host) = (stored.board, stored.host);
    let whole = serde_json::json!({
        "id": good_grant, "device": good.id(), "public": good.public(),
        "assistant": "01GOOD", "name": "Claude", "stage": "active"
    });
    let broken = [
        serde_json::json!({"device": bad.id(), "public": bad.public(), "stage": "active"}),
        serde_json::json!({"id": bad_grant, "public": bad.public(), "stage": "active"}),
        serde_json::json!({"id": bad_grant, "device": bad.id(), "stage": "active"}),
        serde_json::json!({"id": 7, "device": bad.id(), "public": bad.public()}),
        serde_json::json!({"id": bad_grant, "device": bad.id(), "public": "not a key"}),
        serde_json::json!({"id": bad_grant, "device": good.id(), "public": bad.public(),
                           "stage": "active"}),
        serde_json::json!({"id": bad_grant, "device": bad.id(), "public": bad.public(),
                           "stage": "no such stage"}),
        serde_json::json!("not an entry"),
        serde_json::json!(null),
        // The same grant twice is one grant.
        whole.clone(),
    ];
    let path = b.d.paths.state_dir.join(FILE);
    for (n, entry) in broken.iter().enumerate() {
        // Before the whole one and after it: its place in the list is no matter.
        for grants in [vec![entry.clone(), whole.clone()], vec![whole.clone(), entry.clone()]] {
            let file = serde_json::json!({"schema": 1, "board": board, "host": host,
                "grants": grants, "owed": ["not a device", bad.id()],
                "names": {"01OLD": "ChatGPT"}});
            std::fs::write(&path, file.to_string()).unwrap();
            b.d.control.assistants = Default::default();
            b.d.assistants_start();
            let info = b.info();
            assert!(info.assistant_hold.is_none(), "entry {n}: {:?}", info.assistant_hold);
            assert_eq!(info.assistants.len(), 1, "entry {n}");
            assert_eq!(info.assistants[0].name, "Claude");
            assert!(b.d.assistant_principal(good_grant, good.id()).is_some(), "entry {n}");
            assert!(b.d.assistant_principal(bad_grant, bad.id()).is_none(), "entry {n}");
            assert!(!b.d.assistant_holds(bad.id()), "entry {n}: no grant, so no hold on its key");
            assert_eq!(b.d.assistant_name("01OLD"), Some("ChatGPT"));
            assert_eq!(b.d.assistant_name("01GOOD"), Some("Claude"));
            // An owed device that does not read is dropped alone too.
            assert_eq!(b.d.control.assistants.stored.owed, vec![bad.id()], "entry {n}");
        }
    }
    // The whole one connects and reads; a new one still pairs beside it.
    b.published();
    let mut seat =
        b.join(DeviceKeys::from_seed(*good.seed()), "Claude", None).expect("it reconnects");
    assert_eq!(cards(&b.ask(&mut seat, wire::Request::Board {})).len(), 1);
    b.connect_assistant("Gemini", Switches::default());
    // The next write holds the grants that read, and nothing of the rest.
    let saved = b.file();
    assert_eq!(saved["grants"].as_array().unwrap().len(), 2);
    assert!(saved["grants"].as_array().unwrap().iter().all(|g| g["id"] != bad_grant.to_hex()));
    // A list that is not a list is the whole file's fault.
    std::fs::write(&path, serde_json::json!({"grants": {"id": 1}}).to_string()).unwrap();
    b.d.control.assistants = Default::default();
    b.d.assistants_start();
    assert_eq!(b.info().assistant_hold.as_deref(), Some(UNREADABLE));
}

/// The names kept for unpaired assistants are capped, and the cap never
/// takes the name of one still connected, however long ago it paired.
#[test]
fn a_connected_assistants_name_outlives_the_cap() {
    let mut b = bed();
    let seat = b.connect_assistant("Claude", Switches::default());
    // Claude is the oldest pairing there is, and the list is full.
    let a = &mut b.d.control.assistants;
    let was = std::mem::replace(&mut a.stored.grants[0].assistant, "00OLDEST".into());
    a.stored.names.remove(&was);
    a.stored.names.insert("00OLDEST".into(), "Claude".into());
    for n in 0..NAMES_KEPT - 1 {
        a.stored.names.insert(format!("01FILLER{n:04}"), format!("gone {n}"));
    }
    assert_eq!(a.stored.names.len(), NAMES_KEPT);
    // Two more pair: the oldest unpaired names go, never Claude's.
    b.pair_assistant("Gemini", Switches::default());
    b.pair_assistant("ChatGPT", Switches::default());
    let a = &b.d.control.assistants;
    assert_eq!(a.stored.names.len(), NAMES_KEPT);
    assert_eq!(b.d.assistant_name("00OLDEST"), Some("Claude"), "still connected");
    assert!(b.d.assistant_name("01FILLER0000").is_none(), "the oldest unpaired went");
    assert!(b.d.assistant_name("01FILLER0001").is_none());
    assert!(b.d.assistant_name("01FILLER0002").is_some());
    let by = b.d.assistant_principal(seat.grant, seat.keys.id()).unwrap();
    assert_eq!(by.note_author(), "assistant:00OLDEST");
    let meta: mesimon_core::board::NoteMeta = serde_json::from_value(serde_json::json!({
        "id": ulid::Ulid::new().to_string(), "created_at": "@1", "created_by": by.note_author()
    }))
    .unwrap();
    assert_eq!(b.d.control_author(&meta), "Claude");
    // The board's own rows are told every name kept.
    let info = b.info();
    assert_eq!(info.assistant_names.get("00OLDEST").map(String::as_str), Some("Claude"));
    assert_eq!(info.assistant_names.len(), NAMES_KEPT);
}

/// A code stands for the switches it was minted with and no others: a new
/// one replaces it, a withdrawn one pairs nobody, and the dialog is told
/// which switches the standing code carries.
#[test]
fn a_code_carries_only_the_switches_it_was_minted_with() {
    let mut b = bed();
    let generous = b.assistant_code(all_on());
    assert_eq!(b.info().assistant_code_switches, all_on());
    // The person turns a switch off after minting: the dialog withdraws
    // the code, and the code they had on screen pairs nobody.
    b.local(LocalAction::AssistantCancel).unwrap();
    let info = b.info();
    assert!(info.assistant_code.is_none());
    assert_eq!(info.assistant_code_switches, Switches::default(), "no code, no switches");
    assert!(b.join(DeviceKeys::generate(), "Late", Some(&generous)).is_none());
    assert!(b.info().assistants.is_empty());
    // The code minted next carries its own.
    let modest = b.assistant_code(Switches { notes: true, ..Default::default() });
    assert_eq!(b.info().assistant_code_switches, Switches { notes: true, ..Default::default() });
    // A second mint without a cancel replaces the first all the same.
    let last = b.assistant_code(Switches::default());
    assert_eq!(b.info().assistant_code_switches, Switches::default());
    for stale in [&generous, &modest] {
        assert!(b.join(DeviceKeys::generate(), "Stale", Some(stale)).is_none());
    }
    let seat = b.join(DeviceKeys::generate(), "Claude", Some(&last)).expect("the standing code");
    let info = b.info();
    assert_eq!(info.assistants.len(), 1);
    assert_eq!(info.assistants[0].switches, Switches::default(), "what its own code carried");
    assert_eq!(seat.ready["reply"]["switches"], serde_json::json!(Switches::default()));
    assert_eq!(info.assistant_code_switches, Switches::default());
    // The relay was told each withdrawal: its last list names no code.
    b.pump();
    let last_listed = b
        .log
        .iter()
        .rev()
        .find_map(|w| match w {
            Wire::Host { invites, .. } => Some(invites.len()),
            _ => None,
        })
        .expect("a publish");
    assert_eq!(last_listed, 0);
}

/// Notes turned off while the offline copy is on: the copy at the relay,
/// built with notes on, is replaced in the same step and not on a later
/// tick; and where the relay is out of reach, as the connection returns.
#[test]
fn turning_notes_off_replaces_the_offline_copy_at_once() {
    let mut b = bed();
    b.ticket("Fix the parser", "the description");
    let on = Switches { notes: true, offline: true, ..Switches::default() };
    let seat = b.connect_assistant("Claude", on);
    let grant = seat.grant.to_hex();
    let device = seat.keys.id();
    let board_id = b.d.control.stored.as_ref().unwrap().board;
    let slot = control::shelf_slot(seat.grant, OFFLINE_SLOT);
    let host = b.host.public();
    let keys = DeviceKeys::from_seed(*seat.keys.seed());
    let copies = move |b: &mut Bed| -> Vec<Option<wire::OfflineCopy>> {
        b.take(|w| match w {
            Wire::Shelve { device: d, keep, item } if *d == device => {
                Some(item.as_ref().map(|item| {
                    assert_eq!(*keep, vec![slot]);
                    let body = control::open_shelf(board_id, seat.grant, item, &keys, &host)
                        .expect("its own copy");
                    serde_json::from_value(body).unwrap()
                }))
            }
            _ => None,
        })
    };
    let switch = |b: &mut Bed, on: bool| {
        b.local(LocalAction::AssistantSwitch { grant: grant.clone(), switch: Switch::Notes, on })
            .unwrap();
    };
    b.d.assistants_tick();
    let first = copies(&mut b);
    let [Some(with_words)] = first.as_slice() else { panic!("one copy: {first:?}") };
    assert_eq!(with_words.words, Some(true), "built with notes on");

    // Off: no tick runs between the switch and the frame.
    switch(&mut b, false);
    let replaced = copies(&mut b);
    let [Some(bare)] = replaced.as_slice() else { panic!("replaced at once: {replaced:?}") };
    assert_eq!(bare.words, Some(false));
    assert!(cards(&bare.held).iter().all(|c| c.latest.is_none()));
    assert!(bare.at >= with_words.at);
    // What a reader holding the old copy answers under the switches now.
    let now = Switches { offline: true, ..Switches::default() };
    assert!(matches!(
        wire::offline_answer(now, Some(with_words), with_words.at + 1),
        wire::Reply::Unavailable { .. }
    ));
    assert_eq!(wire::offline_answer(now, Some(bare), bare.at + 1), bare.held);
    // Nothing more on the tick: the copy there is the one just written.
    b.d.control.assistants.copy_next = None;
    b.d.assistants_tick();
    assert!(copies(&mut b).is_empty());

    // On again, then off while the relay is out of reach: nothing can be
    // sent, and the new connection's first frames replace it, before a tick.
    switch(&mut b, true);
    assert!(matches!(copies(&mut b).as_slice(), [Some(c)] if c.words == Some(true)));
    b.d.control.online = false;
    b.d.control.jobs = None;
    switch(&mut b, false);
    let (tx, wires) = std::sync::mpsc::sync_channel(4096);
    b.d.control.jobs = Some(tx);
    b.wires = wires;
    b.log.clear();
    let generation = b.d.control.generation;
    b.d.on_control(generation, NetEvent::Online("relay.example".into(), true, true, false, false));
    let after = copies(&mut b);
    assert!(matches!(after.as_slice(), [Some(c)] if c.words == Some(false)), "{after:?}");

    // Offline copy off: no copy is built for a notes switch to replace.
    b.local(LocalAction::AssistantSwitch {
        grant: grant.clone(),
        switch: Switch::Offline,
        on: false,
    })
    .unwrap();
    assert_eq!(copies(&mut b), vec![None], "emptied");
    switch(&mut b, true);
    switch(&mut b, false);
    assert!(copies(&mut b).is_empty());
}

/// With the notes switch on, nothing of an attachment reaches an assistant:
/// no marker, no file name and no id, in a title, a note's name, a
/// description or a note's text.
#[test]
fn no_attachment_marker_name_or_id_reaches_an_assistant() {
    let mut b = bed();
    let (picture, sheet, plan) = (ulid::Ulid::new(), ulid::Ulid::new(), ulid::Ulid::new());
    let target = mesimon_core::attachment::target;
    let long = "quarterly-forecast-".repeat(12);
    let description = format!(
        "See [Image #1]({}) and [sales.csv]({}) for the numbers.\n\nA plain line.",
        target(picture),
        target(sheet)
    );
    let id = b.ticket("Layout review", &description);
    // A note that opens on a file whose name the note's own name is cut in.
    let second = format!("[{long}.pdf]({})\n\nWhat the plan says.", target(plan));
    let Response::NoteWritten { note, .. } =
        b.d.write_note(id, None, second.clone(), None, &Principal::Local)
    else {
        panic!("a note")
    };
    let note = note.expect("its id");
    let t = b.d.board.ticket(id).unwrap();
    let stored = t.note(note).unwrap().name.clone();
    assert!(stored.contains("quarterly-forecast"), "the board's own name holds it: {stored}");
    // A title that holds a marker, as a pasted one would.
    b.d.board.ticket_mut(id).unwrap().title =
        format!("Layout review [Image #2]({})", target(picture));
    let key = b.key(id);
    let mut seat = b.connect_assistant("Claude", all_on());
    let board = b.ask(&mut seat, wire::Request::Board {});
    let ticket = b.ask(&mut seat, wire::Request::Ticket { ticket: key.clone() });
    let read =
        b.ask(&mut seat, wire::Request::Note { ticket: key.clone(), note: note.to_string() });
    let first = t_description(&ticket);
    for reply in [&board, &ticket, &read] {
        let text = serde_json::to_string(reply).unwrap();
        for leak in [
            mesimon_core::attachment::PREFIX,
            "mesimon-",
            &picture.to_string(),
            &sheet.to_string(),
            &plan.to_string(),
            "sales.csv",
            "quarterly-forecast",
            ".pdf",
            "Image #",
        ] {
            assert!(!text.contains(leak), "{leak:?} in {text}");
        }
    }
    // The words around them are whole.
    assert_eq!(cards(&board)[0].title, "Layout review");
    assert_eq!(first, "See  and  for the numbers.\n\nA plain line.");
    let wire::Reply::Note { text, note: line, .. } = &read else { panic!("a note: {read:?}") };
    assert_eq!(text.trim(), "What the plan says.");
    assert_eq!(line.name, "What the plan says.", "named again from what is left");
    let wire::Reply::Ticket { notes: Some(notes), .. } = &ticket else { panic!("notes") };
    assert_eq!(notes[1].name, "What the plan says.");
    // The board's own copy is untouched: the strip is the assistant's answer's.
    let Response::Note { text, .. } = b.d.read_note(id, note) else { panic!("the note") };
    assert_eq!(text, second);
}

/// The blank the board skips before a link's target is any Unicode one, a
/// no-break or an ideographic space as much as a space or a tab (third
/// audit): behind either, an attachment still leaves no file name in a
/// title, a note's name, a description or a note's text, in a line's first
/// words or past its first 180 characters.
#[test]
fn an_attachment_behind_a_unicode_blank_reaches_no_assistant() {
    let lead = "word ".repeat(37);
    assert_eq!(lead.len(), 185);
    for blank in ['\u{a0}', '\u{3000}'] {
        let mut b = bed();
        let sheet = ulid::Ulid::new();
        let link = format!("[sales.csv]({blank}<{}>)", mesimon_core::attachment::target(sheet));
        assert_eq!(mesimon_core::attachment::references(&link), vec![sheet], "the board reads one");
        let description = format!("See {link} for the numbers.\n\n{lead}{link} and the rest.");
        let id = b.ticket("Layout review", &description);
        let second = format!("{link}\n\nWhat the sheet says.\n\n{lead}{link} and the rest.");
        let Response::NoteWritten { note, .. } =
            b.d.write_note(id, None, second.clone(), None, &Principal::Local)
        else {
            panic!("a note")
        };
        let note = note.expect("its id");
        let stored = b.d.board.ticket(id).unwrap().note(note).unwrap().name.clone();
        assert!(stored.contains("sales.csv"), "the board's own name holds it: {stored}");
        b.d.board.ticket_mut(id).unwrap().title = format!("Layout review {link}");
        let key = b.key(id);
        let mut seat = b.connect_assistant("Claude", all_on());
        let board = b.ask(&mut seat, wire::Request::Board {});
        let ticket = b.ask(&mut seat, wire::Request::Ticket { ticket: key.clone() });
        let read =
            b.ask(&mut seat, wire::Request::Note { ticket: key.clone(), note: note.to_string() });
        for reply in [&board, &ticket, &read] {
            let text = serde_json::to_string(reply).unwrap();
            for leak in ["mesimon-", &sheet.to_string(), "sales", "csv", "](", "<>"] {
                assert!(!text.contains(leak), "{blank:?}: {leak:?} in {text}");
            }
        }
        assert_eq!(cards(&board)[0].title, "Layout review");
        assert_eq!(
            t_description(&ticket),
            format!("See  for the numbers.\n\n{lead} and the rest.")
        );
        let wire::Reply::Note { text, note: line, .. } = &read else { panic!("a note: {read:?}") };
        assert_eq!(text.trim(), format!("What the sheet says.\n\n{lead} and the rest."));
        assert_eq!(line.name, "What the sheet says.", "named again from what is left");
        let wire::Reply::Ticket { notes: Some(notes), .. } = &ticket else { panic!("notes") };
        assert_eq!(notes[1].name, "What the sheet says.");
        // The board's own copy is untouched: the strip is the assistant's answer's.
        let Response::Note { text, .. } = b.d.read_note(id, note) else { panic!("the note") };
        assert_eq!(text, second);
    }
}

fn t_description(reply: &wire::Reply) -> String {
    match reply {
        wire::Reply::Ticket { description: Some(d), .. } => d.clone(),
        other => panic!("no description: {other:?}"),
    }
}

/// A letter collected for an assistant is opened with its grant and read as
/// an assistant's alone: a phone's letter under it files nothing.
#[test]
fn a_collected_letter_is_judged_against_the_grant_as_it_stands() {
    let mut b = bed();
    let seat = b.connect_assistant("Claude", all_on());
    let board = b.d.control.stored.as_ref().unwrap().board;
    let host = b.host.public();
    let mail = |b: &mut Bed, body: serde_json::Value| -> Option<wire::Reply> {
        let envelope = control::seal_mail(board, seat.grant, &seat.keys, &host, body).unwrap();
        let id = envelope.id;
        b.log.clear();
        b.frame(Wire::Mail { items: vec![control::MailItem { device: seat.keys.id(), envelope }] });
        let receipt = b
            .take(|w| match w {
                Wire::Collected { device, receipt } if *device == seat.keys.id() => {
                    Some(receipt.clone())
                }
                _ => None,
            })
            .pop()?;
        assert_eq!(receipt.id, id);
        let body = control::open_receipt(board, seat.grant, &receipt, &seat.keys, &host).unwrap();
        Some(serde_json::from_value(body).unwrap())
    };
    let before = b.d.board.tickets.len();
    // A phone's ticket, note and prompt letters, sealed with the assistant's key.
    for body in [
        serde_json::json!({"title": "Filed as a phone would"}),
        serde_json::json!({"kind": "note", "ticket": "T-1", "text": "words"}),
        serde_json::json!({"kind": "prompt", "ticket": "T-1", "text": "go"}),
    ] {
        let reply = mail(&mut b, body.clone()).expect("a receipt");
        assert!(
            matches!(reply, wire::Reply::Refused { reason: Refusal::Invalid, .. }),
            "{body}: {reply:?}"
        );
    }
    assert_eq!(b.d.board.tickets.len(), before, "nothing was filed");
    // Its own ticket letter is its own kind and files its ticket (T-2050),
    // once however often the relay hands the letter over.
    let file = serde_json::json!({"letter": "assistant", "ask": {"ask": "file",
        "operation": uuid::Uuid::new_v4(), "title": "From Claude"}});
    let first = mail(&mut b, file.clone()).unwrap();
    let wire::Reply::Operation(filed) = &first else { panic!("{first:?}") };
    assert_eq!(filed.status, wire::OpStatus::Applied, "{filed:?}");
    assert_eq!(b.d.board.tickets.len(), before + 1);
    assert_eq!(b.d.board.tickets.last().unwrap().title, "From Claude");
    assert_eq!(mail(&mut b, file.clone()).unwrap(), first, "the same letter again");
    assert_eq!(b.d.board.tickets.len(), before + 1);
    // A read never waits at the relay.
    let read = serde_json::json!({"letter": "assistant", "ask": {"ask": "board"}});
    assert!(matches!(
        mail(&mut b, read).unwrap(),
        wire::Reply::Refused { reason: Refusal::Invalid, .. }
    ));
    assert_eq!(b.d.board.tickets.len(), before + 1);

    // Revoked between the letter's writing and its collection: dropped
    // unanswered, as mail from no grant is.
    b.local(LocalAction::AssistantRevoke { grant: seat.grant.to_hex() }).unwrap();
    assert!(mail(&mut b, file).is_none());
    let discarded = b.take(|w| matches!(w, Wire::Discard { .. }).then_some(()));
    assert_eq!(discarded.len(), 1, "one discard, no receipt");
}

/// The relay is told the assistants' devices beside the phones', and the
/// assistant's code beside the phone's.
#[test]
fn the_relay_hears_both_lists_and_both_codes() {
    let mut b = bed();
    let phone = b.pair_phone();
    let seat = b.connect_assistant("Claude", Switches::default());
    b.published();
    b.local(LocalAction::Pair).unwrap();
    b.published();
    b.log.clear();
    b.local(LocalAction::AssistantPair { switches: Switches::default() }).unwrap();
    let (devices, invites) = b
        .take(|w| match w {
            Wire::Host { devices, invites, .. } => Some((devices.clone(), invites.clone())),
            _ => None,
        })
        .pop()
        .expect("a publish");
    assert_eq!(devices, vec![phone.keys.id(), seat.keys.id()]);
    assert_eq!(invites.len(), 2, "the phone's code and the assistant's");
    assert_ne!(invites[0], invites[1]);
}

/// A latest line is the agent's own reply or absent (second audit): with
/// the notes switch on and no reply yet, a card at the Mac shows the prompt
/// the agent was given, or an agy agent's intermediate thought, and an
/// assistant is sent neither, on a live card or in what its offline copy
/// holds. A reply, in the file or heard live, is the line.
#[test]
fn a_latest_line_is_the_agents_own_reply_never_a_prompt_or_a_thought() {
    use mesimon_core::board::SessionKind;
    let mut b = bed();
    let id = b.ticket("Fix the parser", "");
    let dir = tempfile::tempdir().unwrap();
    let mut seat = b.connect_assistant("Claude", all_on());
    let mut n = 0;
    // The card as a live connection is answered it, and as the offline
    // copy holds it: one builder, read both ways.
    let mut latest = |b: &mut Bed, kind: SessionKind, lines: &[serde_json::Value]| {
        n += 1;
        // A new file each time: the reader's cache goes by length and mtime.
        let path = dir.path().join(format!("{n}")).join("transcript_full.jsonl");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&path, body).unwrap();
        let s = &mut b.d.board.sessions[0];
        s.ticket = id;
        s.kind = kind;
        s.state = SessionState::Running;
        s.agent_preview_path = None;
        s.transcript_path = Some(path.display().to_string());
        let live = b.ask(&mut seat, wire::Request::Board {});
        let by = b.d.assistant_principal(seat.grant, seat.keys.id()).unwrap();
        let held = b.d.assistant_board(&by);
        let (live, held) = (cards(&live)[0].latest.clone(), cards(&held)[0].latest.clone());
        assert_eq!(live, held, "the offline copy holds the live card's line");
        // The Mac's own page still reads the prompt or the thought.
        let mac = b.d.control_words(&b.d.board.sessions[0].clone()).2;
        (live, mac)
    };
    let claude_prompt = serde_json::json!({
        "type": "user", "uuid": "u1", "timestamp": "2026-01-01T00:00:00Z",
        "message": {"role": "user", "content": "SECRET-PROMPT rotate the key"}
    });
    let claude_reply = serde_json::json!({
        "type": "assistant", "uuid": "a1", "timestamp": "2026-01-01T00:00:01Z",
        "message": {"role": "assistant", "content": [{"type": "text", "text": "The key is rotated."}]}
    });
    let agy_prompt = serde_json::json!({
        "step_index": 1, "source": "USER_EXPLICIT", "type": "USER_INPUT",
        "content": "<USER_REQUEST>\nSECRET-PROMPT rotate the key\n</USER_REQUEST>"
    });
    let agy_thought = serde_json::json!({
        "step_index": 2, "source": "MODEL", "type": "PLANNER_RESPONSE",
        "thinking": "SECRET-THOUGHT weighing where the key lives."
    });
    let agy_reply = serde_json::json!({
        "step_index": 3, "source": "MODEL", "type": "PLANNER_RESPONSE",
        "content": "The key is rotated."
    });

    // A prompt alone, and a prompt after an older reply: no reply stands.
    for lines in [vec![claude_prompt.clone()], vec![claude_reply.clone(), claude_prompt.clone()]] {
        let (sent, mac) = latest(&mut b, SessionKind::Claude, &lines);
        assert_eq!(mac.as_deref(), Some("SECRET-PROMPT rotate the key"), "the Mac's page");
        assert_eq!(sent, None, "a Claude prompt is not the agent's line");
    }
    let (sent, _) = latest(&mut b, SessionKind::Claude, &[claude_prompt.clone(), claude_reply]);
    assert_eq!(sent.as_deref(), Some("The key is rotated."));

    let (sent, mac) = latest(&mut b, SessionKind::Agy, std::slice::from_ref(&agy_prompt));
    assert_eq!(mac.as_deref(), Some("SECRET-PROMPT rotate the key"), "the Mac's page");
    assert_eq!(sent, None, "an agy prompt is not the agent's line");
    let (sent, mac) = latest(&mut b, SessionKind::Agy, &[agy_prompt.clone(), agy_thought.clone()]);
    assert_eq!(mac.as_deref(), Some("SECRET-THOUGHT weighing where the key lives."));
    assert_eq!(sent, None, "an agy thought is not a reply");
    let (sent, _) = latest(&mut b, SessionKind::Agy, &[agy_prompt, agy_thought, agy_reply]);
    assert_eq!(sent.as_deref(), Some("The key is rotated."));

    // Words the mod heard before the file holds them are the agent's.
    b.d.board.sessions[0].said =
        Some(mesimon_core::board::Said { text: "Rotating it now.".into(), at_ms: now_ms() });
    let (sent, _) = latest(&mut b, SessionKind::Claude, &[claude_prompt]);
    assert_eq!(sent.as_deref(), Some("Rotating it now."));
}

/// A latest line loses its attachments before it is cut to a line's
/// length (second audit): a link the cut falls inside, past the line's
/// first 180 characters, leaves no `[sales.csv](mesimon-` behind, and a
/// reply that opens on a picture reads from its first words.
#[test]
fn a_latest_line_is_cut_after_its_attachments_are_gone() {
    let mut b = bed();
    let id = b.ticket("Fix the parser", "");
    let dir = tempfile::tempdir().unwrap();
    let mut seat = b.connect_assistant("Claude", all_on());
    let sheet = mesimon_core::attachment::target(ulid::Ulid::new());
    let lead = "word ".repeat(37);
    assert_eq!(lead.len(), 185);
    let mut n = 0;
    for (reply, want) in [
        (format!("{lead}[sales.csv]({sheet}) and the rest"), "word word word"),
        (format!("{lead}[sales.csv](<{sheet}>) and the rest"), "word word word"),
        (format!("![Image #1]({sheet})\n\nThe numbers are in."), "The numbers are in."),
        // A Unicode blank before the target, as the board reads one (third audit).
        (format!("{lead}[sales.csv](\u{a0}<{sheet}>) and the rest"), "word word word"),
        (format!("{lead}[sales.csv](\u{3000}<{sheet}>) and the rest"), "word word word"),
        (format!("[sales.csv](\u{a0}<{sheet}>) The numbers are in."), "The numbers are in."),
        (format!("![Image #1](\u{3000}{sheet})\n\nThe numbers are in."), "The numbers are in."),
    ] {
        n += 1;
        let path = dir.path().join(format!("{n}.jsonl"));
        let line = serde_json::json!({
            "type": "assistant", "uuid": "a1", "timestamp": "2026-01-01T00:00:01Z",
            "message": {"role": "assistant", "content": [{"type": "text", "text": reply}]}
        });
        std::fs::write(&path, format!("{line}\n")).unwrap();
        let s = &mut b.d.board.sessions[0];
        s.ticket = id;
        s.state = SessionState::Running;
        s.transcript_path = Some(path.display().to_string());
        let board = b.ask(&mut seat, wire::Request::Board {});
        let latest = cards(&board)[0].latest.clone().expect("a reply's line");
        for leak in ["sales", "csv", "mesimon", "[", "](", "<", "Image"] {
            assert!(!latest.contains(leak), "{leak:?} in {latest:?}");
        }
        assert!(latest.starts_with(want), "{latest:?}");
        assert!(latest.len() <= mesimon_core::mesophon::LINE_MAX_BYTES);
        assert!(latest.ends_with("in.") || latest.len() > 180, "cut at the cap: {latest:?}");
    }
}

/// Remote Control on with nothing paired keeps no copy of the board at the
/// relay (T-2071): turning it on by picking a choice stores nothing.
#[test]
fn a_board_with_no_phone_keeps_no_copy_at_the_relay() {
    let shelved = |b: &mut Bed| {
        b.d.control.shelf_relay = true;
        b.log.clear();
        for _ in 0..40 {
            b.d.shelf_tick();
            b.d.assistants_tick();
        }
        b.take(|w| matches!(w, Wire::Shelve { item: Some(_), .. }).then_some(())).len()
    };
    let mut b = bed();
    b.ticket("Fix the parser", "the description");
    assert_eq!(b.info().shelf, Some(true), "the switch starts on");
    assert_eq!(shelved(&mut b), 0);
    // An assistant connected with the switches it starts with keeps none.
    b.connect_assistant("Claude", Switches::AT_CONNECT);
    assert_eq!(shelved(&mut b), 0);
    let phone = b.pair_phone();
    assert!(shelved(&mut b) > 0, "the first phone's copy");
    let info = b.info();
    assert!(info.devices[0].here, "connected now");
    b.frame(Wire::Gone { peer: phone.peer.clone() });
    assert!(!b.info().devices[0].here);
}
