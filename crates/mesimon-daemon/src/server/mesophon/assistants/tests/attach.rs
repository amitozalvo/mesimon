//! T-2072: an assistant connected on one board of a Mac, turned on for
//! another board of it with one press. Each board is a daemon of its own;
//! they share a state root and this Mac's one key, as on a real Mac, and
//! the relay's frames are fed by hand.
use super::super::attach::{
    own_uid, read_guarded, Guarded, ELSEWHERE, LOCK_LOOKS_IN_TEST, NO_ANSWER, READ_MAX,
};
use super::*;
use mesimon_team::control::{attach as word, open_attach};

/// One Mac: where its boards keep their state, and its one key.
struct Mac {
    root: tempfile::TempDir,
    host: DeviceKeys,
    boards: u8,
}

impl Mac {
    fn new() -> Self {
        Self { root: tempfile::tempdir().unwrap(), host: DeviceKeys::generate(), boards: 0 }
    }
    fn pointer(&self) -> std::path::PathBuf {
        self.root.path().join("team").join("assistants.json")
    }
    fn listed(&self) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(self.pointer()).expect("the pointer")).unwrap()
    }
    /// A board of this Mac named `name`: Remote Control on under the Mac's
    /// key, connected to a relay that takes a press.
    fn board(&mut self, name: &str) -> Bed {
        self.boards += 1;
        let mut b = bed();
        let proj16 = format!("{:016x}", u64::from(self.boards));
        let state = self.root.path().join(&proj16);
        std::fs::create_dir_all(&state).unwrap();
        b.d.paths.state_dir = state;
        b.d.paths.proj16 = proj16;
        b.d.paths.repo_root.set_file_name(name);
        under(&mut b, &self.host);
        b.d.control.attach_relay = true;
        b.d.control.assistants.attach.listed = true;
        b
    }
}

/// Put `b`'s Remote Control and this Mac's identity under `host`, on disk
/// as a board that enabled it holds them.
fn under(b: &mut Bed, host: &DeviceKeys) {
    let device = b.d.team.device().unwrap().clone();
    b.d.team.set_device(Some(crate::team::device::DeviceFile {
        seed: hex::encode(host.seed()),
        ..device
    }));
    b.d.control.stored.as_mut().unwrap().host = host.id();
    b.d.control.keys = Some(DeviceKeys::from_seed(*host.seed()));
    b.host = DeviceKeys::from_seed(*host.seed());
    let stored = b.d.control.stored.clone().unwrap();
    b.d.control_save(&stored).unwrap();
    b.d.assistants_bind();
}

fn notes_only() -> Switches {
    Switches { notes: true, ..Switches::default() }
}

/// Every `Attach` this board sent since it was last read.
fn pressed(
    b: &mut Bed,
) -> Vec<(BoardId, DeviceId, DevicePublic, serde_json::Value, control::Envelope)> {
    b.take(|w| match w {
        Wire::Attach { anchor_board, anchor_device, public, switches, envelope } => Some((
            *anchor_board,
            *anchor_device,
            *public,
            switches.clone(),
            envelope.as_ref().clone(),
        )),
        _ => None,
    })
}

fn forgets(b: &mut Bed) -> Vec<Vec<DeviceId>> {
    b.take(|w| match w {
        Wire::Forget { devices } => Some(devices.clone()),
        _ => None,
    })
}

fn press(b: &mut Bed, connection: &str, switches: Switches) -> Result<Info, String> {
    b.local(LocalAction::AssistantAttach { connection: connection.into(), switches })
}

/// Press the one offer `b` draws and have the relay take it: the device
/// the board made for itself.
fn turn_on(b: &mut Bed, switches: Switches) -> DeviceId {
    let offer = b.info().assistant_offers.pop().expect("an offer");
    press(b, &offer.connection, switches).unwrap();
    let (_, _, public, _, _) = pressed(b).pop().expect("a press sent");
    b.frame(Wire::Attached { device: public.id() });
    public.id()
}

fn shared(b: &mut Bed, on: bool) {
    *b.d.team_state_for_test() = on.then(|| {
        crate::team::state::TeamState::new(
            BoardId::random(),
            mesimon_team::wire::Role::Owner,
            false,
            "Owner".into(),
        )
    });
}

/// Every file under `dir`, read whole.
fn every_file(dir: &std::path::Path, out: &mut Vec<(std::path::PathBuf, Vec<u8>)>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            every_file(&path, out);
        } else if kind.is_file() {
            out.push((path.clone(), std::fs::read(&path).unwrap()));
        }
    }
}

/// The whole road: an assistant whose words were typed on one board is
/// offered on another board of the same Mac, and one press there, with the
/// switches on screen, turns it on once the relay took it. The new board
/// has a key, a grant and an assistant id of its own, sealed to the device
/// the assistant holds on the first board and to no other, and this Mac
/// keeps no secret half of it.
#[test]
fn one_press_turns_a_connected_assistant_on_for_another_board() {
    let mut mac = Mac::new();
    let mut a = mac.board("alpha");
    let mut b = mac.board("beta");
    b.ticket("Fix the parser", "");
    assert!(b.info().assistant_offers.is_empty(), "nothing connected on this Mac yet");
    let mut first = a.connect_assistant("Claude", all_on());
    a.ask(&mut first, wire::Request::Board {});
    a.d.assistants_tick();
    assert!(a.file()["grants"][0].get("connection").is_none(), "a code's grant names none");

    let info = b.info();
    assert_eq!(info.assistant_offers.len(), 1, "{info:?}");
    let offer = info.assistant_offers[0].clone();
    assert_eq!((offer.name.as_str(), offer.boards.clone()), ("Claude", vec!["alpha".to_string()]));
    assert_eq!(offer.connection, first.grant.to_hex(), "a code's grant is its own connection");
    assert!(info.assistants.is_empty() && info.assistant_attaching.is_none());

    // The press, twice: one try on the wire, and nothing saved before the
    // relay's answer.
    let info = press(&mut b, &offer.connection, notes_only()).unwrap();
    assert_eq!(info.assistant_attaching.as_deref(), Some(offer.connection.as_str()));
    assert!(info.assistants.is_empty(), "not on until the relay took it");
    press(&mut b, &offer.connection, notes_only()).unwrap();
    let mut sent = pressed(&mut b);
    assert_eq!(sent.len(), 1, "one press twice is one try");
    let (anchor_board, anchor_device, public, switches, envelope) = sent.pop().unwrap();
    assert!(!b.d.paths.state_dir.join(FILE).exists(), "nothing saved yet");
    assert_eq!(anchor_board, a.d.control.stored.as_ref().unwrap().board);
    assert_eq!(anchor_device, first.keys.id());
    assert_eq!(serde_json::from_value::<Switches>(switches).unwrap(), notes_only());
    assert!(serde_json::to_vec(&envelope).unwrap().len() <= control::ATTACH_BYTES);

    // Only the device the assistant holds on the first board opens it,
    // only as this Mac sealed it, and it is this board's key and grant.
    let key =
        open_attach(anchor_board, first.grant, &envelope, &first.keys, &mac.host.public()).unwrap();
    let stranger = DeviceKeys::generate();
    assert!(
        open_attach(anchor_board, first.grant, &envelope, &stranger, &mac.host.public()).is_err()
    );
    assert_eq!(key.board, b.d.control.stored.as_ref().unwrap().board);
    let new = DeviceKeys::from_seed(key.seed);
    assert_eq!(new.id(), public.id());
    assert_ne!(new.id(), first.keys.id(), "a key of its own");

    // The relay took it: on, with the switches sent, not asked yet.
    b.frame(Wire::Attached { device: public.id() });
    let info = b.info();
    assert!(info.assistant_attaching.is_none() && info.assistant_attach_refusal.is_none());
    assert_eq!(info.assistants.len(), 1);
    let row = &info.assistants[0];
    assert_eq!((row.stage, row.switches, row.last_asked_ms), (Stage::Active, notes_only(), None));
    assert_eq!(row.grant, key.grant.to_hex());
    assert_ne!(row.grant, first.grant.to_hex(), "a grant of its own");
    assert!(info.assistant_offers.is_empty(), "held here: offered no more");
    assert_eq!(row.also, Some(vec!["alpha".to_string()]), "Disconnect here says where it stays");
    assert_eq!((row.word_lens.len(), row.tries_left, row.until_ms), (0, None, None));
    let (file, first_file) = (b.file(), a.file());
    assert_eq!(file["grants"][0]["connection"], offer.connection, "it inherits the connection");
    assert_eq!(file["grants"][0]["stage"], "active");
    assert_ne!(file["grants"][0]["assistant"], first_file["grants"][0]["assistant"]);
    assert_eq!(file["board_name"], "beta");
    // The relay hears the list with the new device in it.
    let listed = b.take(|w| match w {
        Wire::Host { devices, .. } => Some(devices.clone()),
        _ => None,
    });
    assert!(listed.last().is_some_and(|d| d.contains(&public.id())), "{listed:?}");

    // This Mac kept the public half alone: no file of either board, nor
    // the pointer, holds the seed.
    let mut files = Vec::new();
    every_file(mac.root.path(), &mut files);
    every_file(b._dir.path(), &mut files);
    let spelled = hex::encode(&key.seed);
    for (path, bytes) in &files {
        assert!(
            !bytes.windows(32).any(|w| w == key.seed)
                && !String::from_utf8_lossy(bytes).contains(&spelled),
            "the seed is in {}",
            path.display()
        );
    }

    // The assistant's new key connects here as that grant and reads.
    b.published();
    let mut seat = b.join(new, "Claude", None).expect("welcomed on its new board");
    assert_eq!(seat.grant, key.grant);
    assert_eq!(seat.ready["reply"]["stage"], "active");
    assert_eq!(cards(&b.ask(&mut seat, wire::Request::Board {})).len(), 1);
    assert!(matches!(
        b.ask(&mut seat, wire::Request::Confirm {}),
        wire::Reply::Connected { switches, .. } if switches == notes_only()
    ));
    // Its first board's key is no key here.
    assert!(b.join(DeviceKeys::from_seed(*first.keys.seed()), "Claude", None).is_none());

    let again = press(&mut b, &offer.connection, notes_only());
    assert_eq!(again.unwrap_err(), "Claude is already on this board");
    assert!(pressed(&mut b).is_empty());
}

/// Each board's switches and Disconnect are its own: disconnecting either
/// board leaves the other as it was.
#[test]
fn disconnect_on_one_board_leaves_the_other() {
    let mut mac = Mac::new();
    let mut a = mac.board("alpha");
    let mut b = mac.board("beta");
    let first = a.connect_assistant("Claude", all_on());
    let device = turn_on(&mut b, notes_only());
    let grant = b.info().assistants[0].grant.clone();
    assert_eq!(mac.listed()["boards"].as_array().unwrap().len(), 2);

    b.local(LocalAction::AssistantSwitch {
        grant: grant.clone(),
        switch: Switch::Starts,
        on: true,
    })
    .unwrap();
    assert_eq!(a.info().assistants[0].switches, all_on(), "the first board's are its own");

    // The first board disconnects: the second still holds its grant.
    a.local(LocalAction::AssistantRevoke { grant: first.grant.to_hex() }).unwrap();
    assert!(a.info().assistants.is_empty());
    let info = b.info();
    assert_eq!(info.assistants.len(), 1);
    assert!(b.d.assistant_principal(BoardId::parse(&grant).unwrap(), device).is_some());
    assert_eq!(mac.listed()["boards"].as_array().unwrap().len(), 1, "the first left the list");
    // And the first is offered the assistant back, from the second.
    let back = a.info().assistant_offers;
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].boards, vec!["beta".to_string()]);
    assert_eq!(back[0].connection, first.grant.to_hex());

    b.local(LocalAction::AssistantRevoke { grant }).unwrap();
    assert!(b.info().assistants.is_empty());
    assert!(a.info().assistant_offers.is_empty(), "no board holds it now");
    assert!(mac.listed()["boards"].as_array().unwrap().is_empty());
}

/// An assistant is offered only once its words were typed, only under this
/// Mac's key as it is now, and only from the other board's own files: the
/// pointer is a pointer, and what it names outside this Mac's boards is
/// never read.
#[test]
fn a_waiting_assistant_another_key_or_a_forged_pointer_offers_nothing() {
    let mut mac = Mac::new();
    let mut a = mac.board("alpha");
    let mut b = mac.board("beta");
    // Waiting: paired with a code, its words not typed.
    let waiting = a.pair_assistant("Claude", all_on());
    assert!(!mac.pointer().exists(), "a waiting assistant lists no board");
    assert!(b.info().assistant_offers.is_empty());
    let guessed = press(&mut b, &waiting.grant.to_hex(), all_on());
    assert!(guessed.unwrap_err().contains("no longer live"), "a guessed id presses nothing");
    assert!(pressed(&mut b).is_empty());

    // Connected under another key: a board whose files name a host this
    // Mac is not.
    let other = DeviceKeys::generate();
    let mut c = mac.board("gamma");
    under(&mut c, &other);
    c.connect_assistant("Claude", all_on());
    assert_eq!(mac.listed()["boards"].as_array().unwrap().len(), 1);
    assert!(b.info().assistant_offers.is_empty(), "another key's grant is nobody's here");
    // And this Mac signed in again under another key reads none of its
    // old key's boards.
    let mut d = mac.board("delta");
    d.connect_assistant("Claude", all_on());
    assert_eq!(b.info().assistant_offers.len(), 1, "the control: delta's is offered");
    // Each of delta's two files must name this Mac's key, and the grants
    // the board Remote Control is on: one file forged is not enough.
    let tamper = |file: &str, key: &str, value: String| {
        let path = d.d.paths.state_dir.join(file);
        let kept = std::fs::read(&path).unwrap();
        let mut json: serde_json::Value = serde_json::from_slice(&kept).unwrap();
        json[key] = value.into();
        std::fs::write(&path, json.to_string()).unwrap();
        kept
    };
    for (file, key, value) in [
        ("mesophon.json", "host", other.id().to_hex()),
        (FILE, "host", other.id().to_hex()),
        (FILE, "board", BoardId::random().to_hex()),
        ("mesophon.json", "board", BoardId::random().to_hex()),
    ] {
        let kept = tamper(file, key, value);
        assert!(b.info().assistant_offers.is_empty(), "{file} with another {key}");
        std::fs::write(d.d.paths.state_dir.join(file), kept).unwrap();
        assert_eq!(b.info().assistant_offers.len(), 1, "{file} back");
    }
    // And this board's own two files: Remote Control or its assistants
    // under another key than this Mac's now are offered nothing.
    let mine = b.d.control.stored.as_ref().unwrap().host;
    b.d.control.stored.as_mut().unwrap().host = other.id();
    assert!(b.info().assistant_offers.is_empty(), "this board's Remote Control is another key's");
    b.d.control.stored.as_mut().unwrap().host = mine;
    assert_eq!(b.info().assistant_offers.len(), 1);
    let kept = b.d.control.assistants.stored.host.replace(other.id());
    assert_eq!(kept, Some(mine));
    b.d.assistant_anchors_refresh();
    assert!(b.d.assistant_offers().is_empty(), "this board's assistants are another key's");
    b.d.control.assistants.stored.host = kept;
    assert_eq!(b.info().assistant_offers.len(), 1);
    // A second assistant waiting on delta beside the connected one: the
    // connected one alone is offered.
    let unconfirmed = d.pair_assistant("Gemini", all_on());
    let offers = b.info().assistant_offers;
    assert_eq!(offers.iter().map(|o| o.name.as_str()).collect::<Vec<_>>(), ["Claude"]);
    d.local(LocalAction::AssistantRevoke { grant: unconfirmed.grant.to_hex() }).unwrap();
    let device = b.d.team.device().unwrap().clone();
    b.d.team.set_device(Some(crate::team::device::DeviceFile {
        seed: hex::encode(other.seed()),
        ..device
    }));
    assert!(b.info().assistant_offers.is_empty(), "the saved host is not this Mac now");
    let connection = d.info().assistants[0].grant.clone();
    assert!(press(&mut b, &connection, all_on()).is_err());
    assert!(pressed(&mut b).is_empty());
    under(&mut b, &mac.host);
    assert_eq!(b.info().assistant_offers.len(), 1);

    // A forged pointer: a folder outside this Mac's boards with files that
    // would read, a name that is no board's, and delta's own with a `..`.
    let outside = tempfile::tempdir().unwrap();
    let elsewhere = outside.path().join("00000000000000aa");
    std::fs::create_dir_all(&elsewhere).unwrap();
    for file in [FILE, "mesophon.json"] {
        std::fs::copy(d.d.paths.state_dir.join(file), elsewhere.join(file)).unwrap();
    }
    let odd = mac.root.path().join("not-a-board");
    std::fs::create_dir_all(&odd).unwrap();
    for file in [FILE, "mesophon.json"] {
        std::fs::copy(d.d.paths.state_dir.join(file), odd.join(file)).unwrap();
    }
    let dotted = mac.root.path().join("team").join("..").join(&d.d.paths.proj16);
    let forged = serde_json::json!({ "schema": 1, "boards": [
        { "state_dir": elsewhere, "board_name": "forged" },
        { "state_dir": odd, "board_name": "forged" },
        { "state_dir": dotted, "board_name": "forged" },
        { "state_dir": b.d.paths.state_dir, "board_name": "itself" },
        "not an entry",
    ]});
    std::fs::write(mac.pointer(), forged.to_string()).unwrap();
    assert!(b.info().assistant_offers.is_empty(), "nothing outside this Mac's boards is read");
    // A newer build's pointer is neither read nor written over.
    let newer = serde_json::json!({ "schema": 2, "boards": [
        { "state_dir": d.d.paths.state_dir, "board_name": "delta" },
    ]});
    std::fs::write(mac.pointer(), newer.to_string()).unwrap();
    assert!(b.info().assistant_offers.is_empty());
    b.connect_assistant("Other", all_on());
    assert_eq!(mac.listed(), newer, "left as it was");
}

/// A grant from before this ticket is its own connection. The board that
/// takes it inherits that connection and stops offering it, and a third
/// board draws one row for it, naming both boards, oldest first. A board
/// the relay no longer serves it on is passed over for the next; with none
/// left, the relay's last word is what the person reads.
#[test]
fn a_connection_is_one_row_and_gone_on_the_first_board_tries_the_next() {
    let mut mac = Mac::new();
    let mut a = mac.board("alpha");
    let mut c = mac.board("gamma");
    let mut b = mac.board("beta");
    let first = a.connect_assistant("Claude", all_on());
    // A second assistant, another sign-in: a row of its own.
    std::thread::sleep(Duration::from_millis(3));
    let second = a.connect_assistant("Gemini", notes_only());
    std::thread::sleep(Duration::from_millis(3));
    let offers = c.info().assistant_offers;
    assert_eq!(offers.len(), 2);
    assert_eq!(
        offers.iter().map(|o| o.name.as_str()).collect::<Vec<_>>(),
        ["Claude", "Gemini"],
        "one row a connection, oldest first"
    );
    press(&mut c, &offers[0].connection, all_on()).unwrap();
    let (_, _, public, _, _) = pressed(&mut c).pop().unwrap();
    c.frame(Wire::Attached { device: public.id() });
    let on_gamma = c.info().assistants[0].grant.clone();
    assert_eq!(c.info().assistant_offers.len(), 1, "gamma still offers the one it lacks");

    let offers = b.info().assistant_offers;
    assert_eq!(offers.len(), 2, "{offers:?}");
    let claude = offers.iter().find(|o| o.name == "Claude").unwrap().clone();
    assert_eq!(claude.connection, first.grant.to_hex());
    assert_eq!(claude.boards, vec!["alpha".to_string(), "gamma".to_string()]);
    assert_eq!(offers.iter().find(|o| o.name == "Gemini").unwrap().boards, ["alpha"]);
    let _ = second;

    // The relay no longer holds alpha's: gamma's is tried, with a key of
    // its own.
    press(&mut b, &claude.connection, notes_only()).unwrap();
    let (board_1, device_1, public_1, _, _) = pressed(&mut b).pop().unwrap();
    assert_eq!(board_1, a.d.control.stored.as_ref().unwrap().board);
    assert_eq!(device_1, first.keys.id());
    b.frame(Wire::AttachRefused { device: public_1.id(), code: word::GONE.into() });
    let (board_2, _, public_2, _, envelope) = pressed(&mut b).pop().expect("the next board");
    assert_eq!(board_2, c.d.control.stored.as_ref().unwrap().board);
    assert_ne!(public_2.id(), public_1.id(), "each try is a key of its own");
    assert!(b.info().assistant_attach_refusal.is_none(), "still trying");
    // Sealed to gamma's device, under gamma's grant.
    let _ = (envelope, on_gamma);
    // An answer for the first try now is nobody's.
    b.frame(Wire::AttachRefused { device: public_1.id(), code: word::FULL.into() });
    assert!(b.info().assistant_attaching.is_some());
    // gamma's was attached since the sign-in last renewed: out of boards.
    b.frame(Wire::AttachRefused { device: public_2.id(), code: word::UNSETTLED.into() });
    let info = b.info();
    assert!(info.assistant_attaching.is_none() && info.assistants.is_empty());
    let said = info.assistant_attach_refusal.expect("the last word");
    assert!(said.contains("only just turned on"), "{said}");
    assert!(!b.d.paths.state_dir.join(FILE).exists(), "a refusal saves nothing");

    // Each ending word, in the person's words.
    for (code, part) in [
        (word::FULL, "Claude's connection holds 8 boards, the most one can. Disconnect it from a board first."),
        (word::BUSY, "too many tries in a minute"),
        (word::INVALID, "the relay did not take it"),
        (word::UNAVAILABLE, "the relay did not take it"),
    ] {
        press(&mut b, &claude.connection, notes_only()).unwrap();
        assert!(b.info().assistant_attach_refusal.is_none(), "a press clears the last word");
        let (_, _, public, _, _) = pressed(&mut b).pop().unwrap();
        b.frame(Wire::AttachRefused { device: public.id(), code: code.into() });
        assert!(pressed(&mut b).is_empty(), "{code} ends the press");
        let said = b.info().assistant_attach_refusal.unwrap();
        assert!(said.contains(part), "{code}: {said}");
    }
    press(&mut b, &claude.connection, notes_only()).unwrap();
    for _ in 0..2 {
        let (_, _, public, _, _) = pressed(&mut b).pop().unwrap();
        b.frame(Wire::AttachRefused { device: public.id(), code: word::GONE.into() });
    }
    assert_eq!(
        b.info().assistant_attach_refusal.as_deref(),
        Some("Claude's connection is no longer live. Connect it again with a code.")
    );
    assert!(b.d.control.assistants.stored.owed.is_empty(), "a refused try owes the relay nothing");
}

/// Nothing is a grant until the relay took it and the file holds it. A
/// press nobody answers, a connection that drops, Remote Control turned
/// off and a late answer for a try already given up all leave no grant,
/// and the relay is told to forget what it may have kept.
#[test]
fn silence_a_dropped_connection_and_a_late_answer_save_nothing() {
    let mut mac = Mac::new();
    let mut a = mac.board("alpha");
    let mut b = mac.board("beta");
    a.connect_assistant("Claude", all_on());
    let connection = b.info().assistant_offers[0].connection.clone();

    // Silence: fifteen seconds, then the person reads why.
    press(&mut b, &connection, all_on()).unwrap();
    let (_, _, late, _, _) = pressed(&mut b).pop().unwrap();
    b.d.assistants_tick();
    assert!(b.info().assistant_attaching.is_some(), "still inside its wait");
    b.d.control.assistants.attach.hurry();
    b.d.assistants_tick();
    b.pump();
    let info = b.info();
    assert!(info.assistant_attaching.is_none() && info.assistants.is_empty());
    assert_eq!(info.assistant_attach_refusal.as_deref(), Some(NO_ANSWER));
    assert_eq!(b.file()["owed"][0], late.id().to_hex(), "the relay may hold it");
    assert_eq!(forgets(&mut b), vec![vec![late.id()]]);

    // A second press, and the first one's answer arrives late: it saves
    // nothing, and the try in flight is untouched.
    press(&mut b, &connection, all_on()).unwrap();
    let (_, _, second, _, _) = pressed(&mut b).pop().unwrap();
    b.frame(Wire::Attached { device: late.id() });
    let info = b.info();
    assert!(info.assistants.is_empty(), "the late answer is nobody's");
    assert_eq!(info.assistant_attaching.as_deref(), Some(connection.as_str()));
    b.frame(Wire::Forgotten { devices: vec![late.id()] });
    assert!(b.file()["owed"].as_array().unwrap().is_empty());
    // An answer naming a device this board never made is forgotten too.
    let stray = DeviceKeys::generate().id();
    forgets(&mut b);
    b.frame(Wire::Attached { device: stray });
    assert!(b.info().assistants.is_empty());
    assert_eq!(forgets(&mut b), vec![vec![stray]]);
    b.frame(Wire::Forgotten { devices: vec![stray] });

    // The connection drops under the second press.
    let generation = b.d.control.generation;
    b.d.on_control(generation, NetEvent::Offline);
    let info = b.info();
    assert!(info.assistant_attaching.is_none() && info.assistants.is_empty());
    assert!(b.d.control.assistants.stored.owed.contains(&second.id()));
    b.d.assistants_tick();
    assert_eq!(b.file()["owed"][0], second.id().to_hex(), "kept for the connection back");
    assert!(press(&mut b, &connection, all_on()).is_err(), "no press while away");

    // Back: the relay takes the list, is told what to forget, and says so.
    let (tx, wires) = std::sync::mpsc::sync_channel(4096);
    b.d.control.jobs = Some(tx);
    b.wires = wires;
    b.log.clear();
    b.d.on_control(generation, NetEvent::Online("relay.example".into(), true, true, true, false));
    b.published();
    assert_eq!(forgets(&mut b), vec![vec![second.id()]]);
    assert_eq!(b.file()["owed"].as_array().unwrap().len(), 1, "owed until the relay says so");
    b.frame(Wire::Forgotten { devices: vec![second.id()] });
    assert!(b.file()["owed"].as_array().unwrap().is_empty());

    // The answer to a try that was saved is never forgotten for coming
    // twice.
    let device = turn_on(&mut b, all_on());
    b.frame(Wire::Attached { device });
    assert_eq!(b.info().assistants.len(), 1);
    assert!(b.d.control.assistants.stored.owed.is_empty());
    assert!(forgets(&mut b).is_empty());
}

/// A board that stopped being one Mac's before the relay's answer saves no
/// grant, and neither does one whose Remote Control was turned off or put
/// under another board meanwhile.
#[test]
fn a_board_that_changed_before_the_answer_saves_nothing() {
    let mut mac = Mac::new();
    let mut a = mac.board("alpha");
    let mut b = mac.board("beta");
    a.connect_assistant("Claude", all_on());
    let connection = b.info().assistant_offers[0].connection.clone();

    press(&mut b, &connection, all_on()).unwrap();
    let (_, _, public, _, _) = pressed(&mut b).pop().unwrap();
    shared(&mut b, true);
    b.frame(Wire::Attached { device: public.id() });
    let info = b.info();
    assert!(info.assistants.is_empty(), "a shared board holds no new assistant");
    assert_eq!(info.assistant_attach_refusal.as_deref(), Some(NOT_SOLO));
    assert!(info.assistant_offers.is_empty(), "and offers none");
    assert!(b.d.control.assistants.stored.owed.contains(&public.id()));
    // Shared, it presses nothing at all.
    assert_eq!(press(&mut b, &connection, all_on()).unwrap_err(), NOT_SOLO);
    assert!(pressed(&mut b).is_empty());
    shared(&mut b, false);
    b.frame(Wire::Forgotten { devices: vec![public.id()] });

    // Remote Control put under another board while the press waits.
    press(&mut b, &connection, all_on()).unwrap();
    let (_, _, public, _, _) = pressed(&mut b).pop().unwrap();
    b.d.control.stored.as_mut().unwrap().board = BoardId::random();
    b.d.assistants_tick();
    assert!(b.info().assistant_attaching.is_none(), "the try was the old board's");
    b.frame(Wire::Attached { device: public.id() });
    assert!(b.info().assistants.is_empty());

    // Remote Control turned off while a press waits, with a grant held:
    // the relay is told to forget the grant's device.
    let stored = b.d.control.stored.clone().unwrap();
    b.d.control_save(&stored).unwrap();
    b.frame(Wire::Forgotten { devices: b.d.control.assistants.stored.owed.clone() });
    let held = turn_on(&mut b, all_on());
    let mut c = mac.board("gamma");
    let other = c.info().assistant_offers[0].connection.clone();
    press(&mut c, &other, all_on()).unwrap();
    assert!(c.info().assistant_attaching.is_some());
    c.d.assistants_disabled();
    assert!(c.info().assistant_attaching.is_none());
    forgets(&mut b);
    b.d.assistants_disabled();
    b.pump();
    assert_eq!(forgets(&mut b), vec![vec![held]], "every grant's device, before the board goes");
    assert!(b.file()["grants"].as_array().unwrap().is_empty());
}

/// The offer names the other board, by that board's own file, then by the
/// pointer, then as "another board". What a board is offered is read when
/// the dialog opens, when the pointer changes and at a press: a broadcast
/// opens no other board's file.
#[test]
fn an_offer_names_its_board_and_a_broadcast_reads_no_other_boards_file() {
    let mut mac = Mac::new();
    let mut a = mac.board("alpha");
    let mut b = mac.board("beta");
    a.d.paths.repo_root.set_file_name("Stu\ndio\u{202e}");
    assert!(b.info().assistant_offers.is_empty());
    a.connect_assistant("Claude", all_on());
    // No dialog was opened: the pointer's change is seen on the tick.
    assert!(b.d.control_info().assistant_offers.is_empty(), "not read by a broadcast");
    b.d.assistants_tick();
    let offers = b.d.control_info().assistant_offers;
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].boards, vec!["Studio".to_string()], "scrubbed as any name is");
    // It asked for its words there: the offer says when.
    let asked = offers[0].last_asked_ms.expect("asked on its first board");
    assert!(asked <= mesimon_core::clock::now_ms());

    // The other board's file changes; a broadcast still serves memory.
    let file = a.d.paths.state_dir.join(FILE);
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    saved.as_object_mut().unwrap().remove("board_name");
    saved["grants"][0]["last_asked_ms"] = 1_700_000_000_000u64.into();
    std::fs::write(&file, saved.to_string()).unwrap();
    assert_eq!(b.d.control_info().assistant_offers, offers, "from memory");
    b.d.assistants_tick();
    assert_eq!(b.d.control_info().assistant_offers, offers, "the pointer did not move");
    // Opening the dialog reads again: the pointer's copy of the name.
    let offers = b.info().assistant_offers;
    assert_eq!(offers[0].boards, vec!["Studio".to_string()]);
    assert_eq!(offers[0].last_asked_ms, Some(1_700_000_000_000));
    // Neither file names it.
    let mut listed = mac.listed();
    listed["boards"][0].as_object_mut().unwrap().remove("board_name");
    std::fs::write(mac.pointer(), listed.to_string()).unwrap();
    assert_eq!(b.info().assistant_offers[0].boards, vec![ELSEWHERE.to_string()]);

    // The other board's file is gone: still offered from memory, and the
    // press reads again and finds nothing.
    std::fs::remove_file(&file).unwrap();
    let stale = b.d.control_info().assistant_offers;
    assert_eq!(stale.len(), 1);
    let pressed_stale = press(&mut b, &stale[0].connection, all_on());
    assert_eq!(
        pressed_stale.unwrap_err(),
        "Claude's connection is no longer live. Connect it again with a code."
    );
    assert!(pressed(&mut b).is_empty());
    assert!(b.d.control_info().assistant_offers.is_empty());

    // No offer where the relay takes no press, or while away from it.
    std::fs::write(&file, saved.to_string()).unwrap();
    assert_eq!(b.info().assistant_offers.len(), 1);
    b.d.control.attach_relay = false;
    assert!(b.info().assistant_offers.is_empty(), "an older relay: the code flow alone");
    let refused = press(&mut b, &stale[0].connection, all_on());
    assert!(refused.unwrap_err().contains("with a code only"));
    b.d.control.attach_relay = true;
    b.d.control.online = false;
    assert!(b.info().assistant_offers.is_empty());
    assert_eq!(
        press(&mut b, &stale[0].connection, all_on()).unwrap_err(),
        "connect Remote Control to its relay first"
    );
    assert!(pressed(&mut b).is_empty());
}

/// A file that is a link, a pipe, another user's or too long is not read,
/// and none of them holds the daemon: the read never waits on a writer.
#[test]
fn a_link_a_pipe_a_strangers_or_an_oversized_file_is_skipped_without_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let uid = own_uid();
    let plain = dir.path().join("plain");
    std::fs::write(&plain, b"{}").unwrap();
    assert_eq!(read_guarded(&plain, uid), Guarded::Bytes(b"{}".to_vec()));
    assert_eq!(read_guarded(&dir.path().join("absent"), uid), Guarded::Absent);
    assert_eq!(read_guarded(&plain, uid + 1), Guarded::Refused, "another user's file");
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&plain, &link).unwrap();
    assert_eq!(read_guarded(&link, uid), Guarded::Refused);
    let pipe = dir.path().join("pipe");
    let spelled = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
    // SAFETY: a NUL-terminated path this test owns.
    assert_eq!(unsafe { libc::mkfifo(spelled.as_ptr(), 0o600) }, 0);
    let began = Instant::now();
    assert_eq!(read_guarded(&pipe, uid), Guarded::Refused);
    assert!(began.elapsed() < Duration::from_secs(2), "a pipe with no writer is not waited on");
    assert_eq!(read_guarded(dir.path(), uid), Guarded::Refused, "a directory");
    let long = dir.path().join("long");
    std::fs::write(&long, vec![b' '; READ_MAX as usize + 1]).unwrap();
    assert_eq!(read_guarded(&long, uid), Guarded::Refused);
    std::fs::write(&long, vec![b' '; READ_MAX as usize]).unwrap();
    assert!(matches!(read_guarded(&long, uid), Guarded::Bytes(_)));

    // On a Mac: each of the other board's two files, and the pointer.
    let mut mac = Mac::new();
    let mut a = mac.board("alpha");
    let mut b = mac.board("beta");
    a.connect_assistant("Claude", all_on());
    assert_eq!(b.info().assistant_offers.len(), 1);
    let fifo = |path: &std::path::Path| {
        let spelled = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        // SAFETY: a NUL-terminated path this test owns.
        assert_eq!(unsafe { libc::mkfifo(spelled.as_ptr(), 0o600) }, 0);
    };
    for name in [FILE, "mesophon.json"] {
        let path = a.d.paths.state_dir.join(name);
        let kept = dir.path().join(format!("kept-{name}"));
        std::fs::rename(&path, &kept).unwrap();
        std::os::unix::fs::symlink(&kept, &path).unwrap();
        assert!(b.info().assistant_offers.is_empty(), "{name} as a link");
        std::fs::remove_file(&path).unwrap();
        fifo(&path);
        let began = Instant::now();
        assert!(b.info().assistant_offers.is_empty(), "{name} as a pipe");
        assert!(began.elapsed() < Duration::from_secs(2));
        std::fs::remove_file(&path).unwrap();
        std::fs::rename(&kept, &path).unwrap();
        assert_eq!(b.info().assistant_offers.len(), 1, "{name} back");
    }
    // The other board's folder as a link to a folder that would read.
    let real = a.d.paths.state_dir.clone();
    let moved = dir.path().join("moved");
    std::fs::rename(&real, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &real).unwrap();
    assert!(b.info().assistant_offers.is_empty(), "a linked folder is no board's");
    std::fs::remove_file(&real).unwrap();
    std::fs::rename(&moved, &real).unwrap();
    assert_eq!(b.info().assistant_offers.len(), 1);
    // The pointer as a pipe: nothing read, nothing waited on, and this
    // board's own write leaves it alone.
    let kept = dir.path().join("kept-pointer");
    std::fs::rename(mac.pointer(), &kept).unwrap();
    fifo(&mac.pointer());
    let began = Instant::now();
    assert!(b.info().assistant_offers.is_empty());
    b.connect_assistant("Other", all_on());
    assert!(began.elapsed() < Duration::from_secs(5));
    assert!(!std::fs::symlink_metadata(mac.pointer()).unwrap().is_file(), "never written through");
}

/// A board shared with a team or linked to another computer anchors
/// nothing: its folder is skipped whatever its assistants file says.
#[test]
fn a_shared_boards_folder_is_skipped() {
    let mut mac = Mac::new();
    let mut a = mac.board("alpha");
    let mut b = mac.board("beta");
    a.connect_assistant("Claude", all_on());
    assert_eq!(b.info().assistant_offers.len(), 1);
    let team = a.d.paths.state_dir.join("team.json");
    std::fs::write(&team, "{}").unwrap();
    assert!(b.info().assistant_offers.is_empty(), "a sharing state that does not even read");
    std::fs::remove_file(&team).unwrap();
    assert_eq!(b.info().assistant_offers.len(), 1);
    // And the other way: the pressing board's own hold.
    shared(&mut b, true);
    assert!(b.info().assistant_offers.is_empty());
}

/// A board that holds no connected assistant writes nothing outside its
/// own state: no folder, no list, no lock. The list appears with the first
/// connected assistant, holds no key, and lives where the board's paths
/// say, never under `$HOME` in a test.
#[test]
fn the_list_is_made_by_the_first_connected_assistant_and_holds_no_key() {
    let mut mac = Mac::new();
    let mut a = mac.board("alpha");
    let team = mac.root.path().join("team");
    a.d.assistants_start();
    a.info();
    a.d.assistants_tick();
    assert!(!team.exists(), "nothing made by a board with no assistant");
    let waiting = a.pair_assistant("Claude", all_on());
    a.d.assistants_tick();
    assert!(!team.exists(), "nor by a waiting one");
    a.local(LocalAction::AssistantRevoke { grant: waiting.grant.to_hex() }).unwrap();
    assert!(!team.exists(), "nor by its disconnect");
    assert!(!a.d.control.assistants.attach.owes_a_write(), "and nothing is owed");

    let seat = a.connect_assistant("Claude", all_on());
    assert_eq!(a.d.paths.assistants_pointer(), mac.pointer());
    let listed = mac.listed();
    assert_eq!(listed["schema"], 1);
    let entry = &listed["boards"][0];
    assert_eq!(entry["state_dir"], a.d.paths.state_dir.to_string_lossy().as_ref());
    assert_eq!(entry["board_name"], "alpha");
    assert_eq!(entry["board"], a.d.control.stored.as_ref().unwrap().board.to_hex());
    assert_eq!(entry.as_object().unwrap().len(), 3, "a pointer: no key, no grant, no name");
    let text = std::fs::read_to_string(mac.pointer()).unwrap();
    assert!(!text.contains(&seat.keys.id().to_hex()) && !text.contains(&seat.grant.to_hex()));
    use std::os::unix::fs::PermissionsExt;
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&mac.pointer()), mode(&team)), (0o600, 0o700));

    // A second board's entry sits beside it; a board whose state is gone
    // leaves the list with the next write; the first leaves at Disconnect.
    let mut b = mac.board("beta");
    turn_on(&mut b, all_on());
    assert_eq!(mac.listed()["boards"].as_array().unwrap().len(), 2);
    let mut listed = mac.listed();
    let gone = mac.root.path().join("00000000000000ff");
    listed["boards"].as_array_mut().unwrap().insert(0, serde_json::json!({ "state_dir": gone }));
    std::fs::write(mac.pointer(), listed.to_string()).unwrap();
    a.local(LocalAction::AssistantRevoke { grant: seat.grant.to_hex() }).unwrap();
    let listed = mac.listed();
    let boards = listed["boards"].as_array().unwrap();
    assert_eq!(boards.len(), 1);
    assert_eq!(boards[0]["board_name"], "beta");

    // Any other layout, and a state dir under `$HOME`: the list stays
    // inside the board's own state, and no other board is looked for.
    let mut odd = bed();
    assert_eq!(odd.d.paths.boards_root(), None);
    assert!(odd.d.paths.assistants_pointer().starts_with(&odd.d.paths.state_dir));
    odd.d.control.attach_relay = true;
    odd.connect_assistant("Claude", all_on());
    assert!(odd.d.paths.assistants_pointer().is_file());
    assert!(odd.info().assistant_offers.is_empty());
    let home = std::path::PathBuf::from(std::env::var_os("HOME").expect("HOME"));
    let mut live = odd.d.paths.clone();
    live.state_dir = home.join(".local/state/mesimon").join(&live.proj16);
    assert_eq!(live.boards_root(), None, "a test never reads the developer's own boards");
    assert!(live.assistants_pointer().starts_with(&live.state_dir));
}

/// Two daemons write the list; neither waits for the other. A write that
/// found the lock held is owed, and made on a later tick.
#[test]
fn a_busy_lock_is_retried_on_the_tick() {
    let mut mac = Mac::new();
    let mut a = mac.board("alpha");
    let team = mac.root.path().join("team");
    std::fs::create_dir_all(&team).unwrap();
    let held = std::fs::File::create(team.join("assistants.lock")).unwrap();
    rustix::fs::flock(&held, rustix::fs::FlockOperation::LockExclusive).unwrap();
    // As a daemon looks: a few times, a millisecond apart.
    LOCK_LOOKS_IN_TEST.with(|l| l.set(0));

    let began = Instant::now();
    a.connect_assistant("Claude", all_on());
    assert!(began.elapsed() < Duration::from_secs(5), "the writer did not wait for the lock");
    assert!(!mac.pointer().exists(), "not written under another daemon's lock");
    assert!(a.d.control.assistants.attach.owes_a_write());
    a.d.assistants_tick();
    assert!(!mac.pointer().exists(), "not before its pause is over");
    a.d.control.assistants.attach.hurry();
    a.d.assistants_tick();
    assert!(!mac.pointer().exists(), "still held");
    assert!(a.d.control.assistants.attach.owes_a_write());

    drop(held);
    LOCK_LOOKS_IN_TEST.with(|l| l.set(2000));
    a.d.control.assistants.attach.hurry();
    a.d.assistants_tick();
    assert_eq!(mac.listed()["boards"][0]["board_name"], "alpha");
    assert!(!a.d.control.assistants.attach.owes_a_write());
}

/// Disconnect reaches a relay that forgets a board: the device stays owed
/// past the list the relay takes, until the relay names it forgotten. An
/// older relay is told nothing new, and its taking the list settles it.
#[test]
fn owed_waits_for_forgotten_on_a_relay_that_forgets_and_for_published_on_an_older_one() {
    let mut mac = Mac::new();
    let mut a = mac.board("alpha");
    let seat = a.connect_assistant("Claude", all_on());
    let device = seat.keys.id();
    a.published();
    forgets(&mut a);
    a.local(LocalAction::AssistantRevoke { grant: seat.grant.to_hex() }).unwrap();
    assert_eq!(a.file()["owed"][0], device.to_hex());
    assert!(forgets(&mut a).is_empty(), "after the list, not before it");
    a.published();
    assert_eq!(forgets(&mut a), vec![vec![device]]);
    assert_eq!(a.file()["owed"][0], device.to_hex(), "the list alone settles nothing");
    // Asked again with every list, until answered.
    a.d.control_publish();
    a.published();
    assert_eq!(forgets(&mut a), vec![vec![device]]);
    a.frame(Wire::Forgotten { devices: vec![DeviceKeys::generate().id()] });
    assert_eq!(a.file()["owed"].as_array().unwrap().len(), 1, "another device's answer");
    a.frame(Wire::Forgotten { devices: vec![device] });
    assert!(a.file()["owed"].as_array().unwrap().is_empty());
    a.d.control_publish();
    a.published();
    assert!(forgets(&mut a).is_empty(), "nothing owed, nothing sent");

    // An older relay: no frame it cannot read, and the list settles it.
    let seat = a.connect_assistant("Claude", all_on());
    a.published();
    a.d.control.attach_relay = false;
    a.local(LocalAction::AssistantRevoke { grant: seat.grant.to_hex() }).unwrap();
    a.published();
    assert!(forgets(&mut a).is_empty());
    assert!(a.file()["owed"].as_array().unwrap().is_empty());
}

/// A new connection is this board's at the relay only once the relay
/// answered its list: until then nothing is offered, a press is refused in
/// words and sends nothing, and nothing owed is said. The answer opens all
/// three.
#[test]
fn nothing_is_sent_before_the_relay_took_this_boards_list() {
    let mut mac = Mac::new();
    let mut a = mac.board("alpha");
    a.connect_assistant("Claude", all_on());
    let mut b = mac.board("beta");
    let offer = b.info().assistant_offers.pop().expect("offered");
    let mut c = mac.board("gamma");
    let gone = turn_on(&mut c, notes_only());
    let grant = c.d.control.assistants.stored.grants[0].id.to_hex();
    c.local(LocalAction::AssistantRevoke { grant }).unwrap();
    // Owed from the disconnect, and no `Forgotten` ever answers here.
    assert_eq!(c.d.control.assistants.stored.owed, vec![gone]);

    for bed in [&mut b, &mut c] {
        let generation = bed.d.control.generation;
        bed.d.on_control(generation, NetEvent::Online(String::new(), false, false, true, false));
        let _ = bed.wires.try_iter().count();
    }
    assert!(b.info().assistant_offers.is_empty(), "not this board's connection yet");
    let refused = press(&mut b, &offer.connection, notes_only()).unwrap_err();
    assert_eq!(refused, "the relay has not taken this board yet; try again in a moment");
    assert!(pressed(&mut b).is_empty());
    c.d.assistants_forget_send();
    c.d.assistants_tick();
    assert!(forgets(&mut c).is_empty(), "nor a forget");
    assert_eq!(c.d.control.assistants.stored.owed, vec![gone], "still owed");

    for bed in [&mut b, &mut c] {
        bed.frame(Wire::Published { devices: None });
    }
    assert_eq!(forgets(&mut c), vec![vec![gone]], "said once the list is answered");
    assert_eq!(b.info().assistant_offers.len(), 1);
    press(&mut b, &offer.connection, notes_only()).unwrap();
    assert_eq!(pressed(&mut b).len(), 1);
}

/// A page makes no code until it knows there is nothing to turn on with one
/// press (T-2071): the offers are known once the relay answered this
/// board's list, or takes no press. Before Remote Control is on here, the
/// other boards' assistants are named and nothing of them is offered.
#[test]
fn offers_are_known_once_the_relay_answered_and_named_while_off() {
    let mut mac = Mac::new();
    let mut a = mac.board("alpha");
    let mut b = mac.board("beta");
    a.connect_assistant("Claude", all_on());
    b.d.control.assistants.attach.listed = false;
    let info = b.info();
    assert_eq!((info.assistant_offers_known, info.assistant_offers.len()), (Some(false), 0));
    b.d.control.assistants.attach.listed = true;
    let info = b.info();
    assert_eq!((info.assistant_offers_known, info.assistant_offers.len()), (Some(true), 1));
    assert!(info.assistants_nearby.is_empty(), "on here, the offer says it");
    b.d.control.attach_relay = false;
    b.d.control.assistants.attach.listed = false;
    assert_eq!(b.info().assistant_offers_known, Some(true), "a relay that takes no press");
    b.d.control.online = false;
    assert_eq!(b.info().assistant_offers_known, Some(false));

    b.local(LocalAction::Disable).unwrap();
    let info = b.info();
    assert!(!info.enabled && info.assistant_offers.is_empty(), "{info:?}");
    assert_eq!(info.assistants_nearby, ["Claude"]);
    assert_eq!(a.info().assistants_nearby, Vec::<String>::new(), "its own is no neighbour");
    shared(&mut b, true);
    assert!(b.info().assistants_nearby.is_empty(), "a shared board connects none");
}

/// Remote Control turned on for `b` from the page: opened while it is off
/// (which reads the other boards for their names), then on, then online with
/// the relay's answer to its first list. What a client is told from there on
/// is a broadcast's, so nothing here asks `Status` again.
fn turned_on_from_the_page(b: &mut Bed) {
    b.local(LocalAction::Disable).unwrap();
    let info = b.info();
    assert!(!info.enabled);
    assert_eq!(info.assistants_nearby, ["Claude"], "the page names it");
    // The connection is fed by hand.
    let (tx, wires) = std::sync::mpsc::sync_channel(4096);
    (b.d.control.jobs, b.wires) = (Some(tx), wires);
    b.local(LocalAction::Enable).unwrap();
    let generation = b.d.control.generation;
    let online = NetEvent::Online("https://relay.example".into(), true, true, true, false);
    b.d.on_control(generation, online);
    b.pump();
}

/// Opening the page on a second board reads the other boards while Remote
/// Control is off there, when none can be offered yet. That read is not the
/// one offers are made from once it is on (T-2071): the moment they are
/// said to be known, the assistant is among them, and every client is told.
#[test]
fn a_board_opened_while_off_offers_the_assistant_once_it_is_on() {
    let mut mac = Mac::new();
    let mut a = mac.board("alpha");
    let mut b = mac.board("beta");
    a.connect_assistant("Claude", all_on());
    turned_on_from_the_page(&mut b);
    assert_eq!(b.d.control_info().assistant_offers_known, Some(false), "not answered yet");
    let (tx, told) = std::sync::mpsc::sync_channel(1);
    b.d.subscribers.insert(7, tx);
    b.published();
    let info = b.d.control_info();
    assert_eq!(info.assistant_offers_known, Some(true));
    assert_eq!(info.assistant_offers.len(), 1, "known, and none offered: {info:?}");
    assert_eq!(info.assistant_offers[0].name, "Claude");
    assert!(told.try_recv().is_ok(), "a page that waits for this is told");
}

/// The same with a phone set up first: the page then goes from the phone to
/// the assistant with nothing asked in between, and the offer is there.
#[test]
fn a_phone_set_up_first_leaves_the_offer_standing() {
    let mut mac = Mac::new();
    let mut a = mac.board("alpha");
    let mut b = mac.board("beta");
    a.connect_assistant("Claude", all_on());
    turned_on_from_the_page(&mut b);
    b.published();
    b.pair_phone();
    b.published();
    let info = b.d.control_info();
    assert_eq!((info.devices.len(), info.assistant_offers_known), (1, Some(true)));
    assert_eq!(info.assistant_offers.len(), 1, "{info:?}");
    press(&mut b, &info.assistant_offers[0].connection, notes_only()).unwrap();
    assert_eq!(pressed(&mut b).len(), 1, "and one press is all it takes");
}

/// A refusal names the connection it was for, by each road one comes, and
/// an assistant connected again on its first board is another connection:
/// nothing said of the old one is said of it (T-2071).
#[test]
fn a_refusal_is_its_own_connections_alone() {
    let mut mac = Mac::new();
    let mut a = mac.board("alpha");
    let mut b = mac.board("beta");
    a.connect_assistant("Claude", all_on());
    a.connect_assistant("ChatGPT", all_on());
    let offers = b.info().assistant_offers;
    let of = |name: &str| offers.iter().find(|o| o.name == name).unwrap().connection.clone();
    let (claude, chatgpt) = (of("Claude"), of("ChatGPT"));
    let refuse = |b: &mut Bed, connection: &str| {
        press(b, connection, notes_only()).unwrap();
        assert_eq!(b.info().assistant_attach_refused, None, "a press clears the last word");
        let (_, _, public, _, _) = pressed(b).pop().unwrap();
        b.frame(Wire::AttachRefused { device: public.id(), code: word::GONE.into() });
    };
    refuse(&mut b, &claude);
    let info = b.info();
    assert!(info.assistant_attach_refusal.unwrap().contains("no longer live"));
    assert_eq!(info.assistant_attach_refused.as_deref(), Some(claude.as_str()));
    refuse(&mut b, &chatgpt);
    assert_eq!(b.info().assistant_attach_refused.as_deref(), Some(chatgpt.as_str()));
    // Silence is said of the press nobody answered.
    press(&mut b, &claude, notes_only()).unwrap();
    b.d.control.assistants.attach.hurry();
    b.d.assistants_tick();
    let info = b.info();
    assert_eq!(info.assistant_attach_refusal.as_deref(), Some(NO_ANSWER));
    assert_eq!(info.assistant_attach_refused.as_deref(), Some(claude.as_str()));

    refuse(&mut b, &claude);
    a.connect_assistant("Claude", all_on());
    let info = b.info();
    let again = info
        .assistant_offers
        .iter()
        .find(|o| o.name == "Claude" && o.connection != claude)
        .expect("the new connection is offered");
    assert_ne!(info.assistant_attach_refused.as_ref(), Some(&again.connection));
    press(&mut b, &again.connection, notes_only()).unwrap();
    let (_, _, public, _, _) = pressed(&mut b).pop().unwrap();
    b.frame(Wire::Attached { device: public.id() });
    let info = b.info();
    assert_eq!(info.assistants.len(), 1);
    assert_eq!((info.assistant_attach_refusal, info.assistant_attach_refused), (None, None));
}
