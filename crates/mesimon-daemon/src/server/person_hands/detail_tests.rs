//! T-1884: a hand's detail and a step's command at the actual writer: kept
//! beside the ask, read back by the person alone, and absent everywhere a
//! model, a snapshot or another computer reads a hand.
use super::*;

const SECRET: &str = "EVIDENCE-7f3a: hooks 5,385 of 5,385";

fn hand_call(d: &mut Daemon, s: uuid::Uuid, op: uuid::Uuid, fields: Value) -> Value {
    let mut wire = json!({"cmd":"agent_hand_detail","operation":op});
    wire.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
    call(d, Principal::Agent { session: s }, wire)
}

fn raise(d: &mut Daemon, s: uuid::Uuid, reason: &str, ask: Value, extra: Value) -> Value {
    let mut fields = json!({"reason":reason,"ask":ask});
    fields.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    hand_call(d, s, uuid::Uuid::new_v4(), fields)
}

fn failed(actual: &Value, contains: &str) {
    assert_eq!(actual["resp"], "err", "{actual}");
    assert!(actual["message"].as_str().unwrap().contains(contains), "{actual}");
}

fn kept(d: &Daemon, t: ulid::Ulid, id: &Value) -> mesimon_core::person_hand::OpenHand {
    let hands = d.board.ticket(t).unwrap().person_hands();
    let id = id.as_str().unwrap();
    hands
        .open_hands
        .iter()
        .chain(hands.closed_hands.iter().map(|c| &c.hand))
        .find(|h| h.id == id)
        .cloned()
        .expect("the hand")
}

fn saved(d: &Daemon, t: ulid::Ulid) -> String {
    std::fs::read_to_string(store::ticket_path(&d.paths, "T-1")).unwrap()
        + &serde_json::to_string(store::load(&d.paths).unwrap().board.ticket(t).unwrap()).unwrap()
}

fn text(d: &mut Daemon, principal: Principal, t: ulid::Ulid, id: &Value, revision: u64) -> Value {
    call(d, principal, json!({"cmd":"read_hand_text","ticket":t,"hand":id,"revision":revision}))
}

fn kinds() -> [(&'static str, Value); 4] {
    [
        ("decision", json!({"kind":"decision","why":"Ship or fix.","options":["Ship","Fix"]})),
        ("notice", json!({"kind":"notice","why":"One test flaked."})),
        ("question", json!({"kind":"question","why":"Anything to change?"})),
        ("step", json!({"kind":"step","why":"Try the build."})),
    ]
}

#[test]
fn every_kind_keeps_its_detail_through_a_restart_and_only_a_step_takes_a_command() {
    with_hand(|d, t, s| {
        for (kind, ask) in kinds() {
            let detail = format!("{SECRET} for the {kind}");
            let r = raise(d, s, &format!("{kind}?"), ask.clone(), json!({"detail":detail}));
            assert_eq!(r["status"], "opened", "{kind}: {r}");
            let h = kept(d, t, &r["id"]);
            assert_eq!(h.detail, detail);
            assert_eq!(h.detail_bytes, detail.len() as u64);
            assert_eq!(h.ask.as_ref().unwrap().kind, kind);
            // Saved, and read back as a restart reads it.
            let reloaded = store::load(&d.paths).unwrap();
            let again = reloaded.board.ticket(t).unwrap().person_hands();
            assert_eq!(again.open(r["id"].as_str().unwrap()).unwrap().detail, detail, "{kind}");
            let command =
                raise(d, s, &format!("{kind} run?"), ask, json!({"command":"make trial"}));
            if kind == "step" {
                assert_eq!(command["status"], "opened", "{command}");
                assert_eq!(kept(d, t, &command["id"]).command, "make trial");
            } else {
                failed(&command, "command goes on a step hand only");
                failed(&command, &format!("This is a {kind} hand"));
            }
        }
        // A hand of words alone has no detail.
        let plain = hand_call(d, s, uuid::Uuid::new_v4(), json!({"reason":"Plain?","detail":"x"}));
        failed(&plain, "detail and command go with an ask");
    });
}

#[test]
fn detail_is_normalised_capped_and_refused_on_controls_and_a_command_is_one_line() {
    with_hand(|d, t, s| {
        let step = json!({"kind":"step","why":"Run it."});
        let r = raise(
            d,
            s,
            "Lines?",
            step.clone(),
            json!({"detail":"a\r\n\tb","command":"  make  \n"}),
        );
        assert_eq!(r["status"], "opened", "{r}");
        let h = kept(d, t, &r["id"]);
        assert_eq!((h.detail.as_str(), h.command.as_str()), ("a\n    b", "make"));
        // 4,096 bytes together are kept; one more is refused, with the count.
        let full = raise(
            d,
            s,
            "Full?",
            step.clone(),
            json!({"detail":"d".repeat(4000),"command":"c".repeat(96)}),
        );
        assert_eq!(full["status"], "opened", "{full}");
        let over = raise(
            d,
            s,
            "Over?",
            step.clone(),
            json!({"detail":"d".repeat(4001),"command":"c".repeat(96)}),
        );
        failed(&over, "4097 bytes; a hand keeps at most 4096");
        for bad in ["esc \u{1b}[31m", "bidi \u{202e}", "lone\rcr", "nul \u{0}"] {
            failed(
                &raise(d, s, "Bad?", step.clone(), json!({"detail":bad})),
                "line breaks, no other controls",
            );
        }
        failed(
            &raise(d, s, "Two?", step.clone(), json!({"command":"a\nb"})),
            "command is one line",
        );
        failed(&raise(d, s, "Esc?", step, json!({"command":"a \u{1b}b"})), "no control characters");
    });
}

#[test]
fn a_replay_matches_by_digest_and_the_operation_log_never_holds_the_body() {
    with_hand(|d, t, s| {
        let op = uuid::Uuid::new_v4();
        let fields = json!({"reason":"Ship?","ask":kinds()[0].1,"detail":SECRET});
        let first = hand_call(d, s, op, fields.clone());
        assert_eq!(first["status"], "opened", "{first}");
        // The same call, spelled as the board keeps it, is the same receipt.
        assert_eq!(hand_call(d, s, op, fields.clone()), first);
        let mut other = fields;
        other["detail"] = json!("another detail");
        failed(&hand_call(d, s, op, other), "operation id already used");
        let h = kept(d, t, &first["id"]);
        assert!(h.operations[0].request.contains("sha256:"), "{}", h.operations[0].request);
        assert!(!h.operations[0].request.contains(SECRET));
        assert_eq!(
            saved(d, t).matches(SECRET).count(),
            2,
            "the hand's own field, on disk and loaded"
        );
    });
}

#[test]
fn rewording_replaces_the_whole_ask_and_the_same_words_with_new_detail_are_a_new_hand() {
    with_hand(|d, t, s| {
        let ask = kinds()[1].1.clone();
        let r = raise(d, s, "Flake?", ask.clone(), json!({"detail":SECRET}));
        let id = r["id"].clone();
        let same = raise(d, s, "Flake?", ask.clone(), json!({"detail":SECRET}));
        assert_eq!(
            (same["status"].clone(), same["id"].clone()),
            (json!("already_open"), id.clone())
        );
        let other = raise(d, s, "Flake?", ask.clone(), json!({"detail":"other words"}));
        assert_eq!(other["status"], "opened", "{other}");
        assert_ne!(other["id"], id);
        // By id, with new detail: replaced. Then without: none left.
        let reworded =
            raise(d, s, "Flake?", ask.clone(), json!({"id":id,"revision":1,"detail":"new"}));
        assert_eq!(reworded["status"], "updated", "{reworded}");
        assert_eq!(kept(d, t, &id).detail, "new");
        let plain = call(
            d,
            Principal::Agent { session: s },
            json!({"cmd":"agent_hand","operation":uuid::Uuid::new_v4(),"reason":"Flake?",
                   "id":id,"revision":2,"ask":ask}),
        );
        assert_eq!(plain["status"], "updated", "{plain}");
        let h = kept(d, t, &id);
        assert!(!h.has_detail());
        assert_eq!(h.detail_bytes, 0);
    });
}

#[test]
fn a_withdrawn_hand_keeps_its_detail_and_the_person_alone_reads_it() {
    with_hand(|d, t, s| {
        let r =
            raise(d, s, "Run it?", kinds()[3].1.clone(), json!({"detail":SECRET,"command":"make"}));
        let id = r["id"].clone();
        let local = text(d, Principal::Local, t, &id, 1);
        assert_eq!(local["resp"], "hand_text", "{local}");
        assert_eq!(
            (local["detail"].clone(), local["command"].clone()),
            (json!(SECRET), json!("make"))
        );
        assert_eq!(local["kept"], true);
        failed(&text(d, Principal::Local, t, &id, 7), "hand changed");
        // No one but the person reads a detail back: the asking agent, a
        // rule, a teammate or a linked board. Each refusal beside the
        // person's read of the same hand, which still answers.
        let others = [
            Principal::Agent { session: s },
            Principal::Automation { rule: "r".into() },
            Principal::Remote { member: "m".into() },
            Principal::Peer { board: "b".into() },
        ];
        for other in others {
            let refused = text(d, other.clone(), t, &id, 1);
            assert_eq!(refused["resp"], "err", "{other:?}: {refused}");
            assert!(!refused.to_string().contains(SECRET), "{other:?}: {refused}");
            assert_eq!(text(d, Principal::Local, t, &id, 1)["detail"], SECRET, "{other:?}");
        }
        let paired = Principal::Paired { device: "d".into(), grant: "g".into() };
        assert_eq!(
            d.hand_text(&paired, t, id.as_str().unwrap(), 1).map(|t| t.detail),
            Ok(SECRET.into())
        );
        let withdrawn = hand_call(
            d,
            s,
            uuid::Uuid::new_v4(),
            json!({"reason":"Not needed","id":id,"revision":1}),
        );
        assert_eq!(withdrawn["status"], "withdrawn", "{withdrawn}");
        assert_eq!(kept(d, t, &id).detail, SECRET);
        assert_eq!(text(d, Principal::Local, t, &id, 2)["detail"], SECRET);
    });
}

#[test]
fn a_question_back_keeps_the_earlier_version_without_its_detail() {
    with_hand(|d, t, s| {
        let native = uuid::Uuid::new_v4();
        d.board.sessions[0].claude_session_id = Some(native);
        let r = raise(d, s, "Ship?", kinds()[0].1.clone(), json!({"detail":SECRET}));
        let id = r["id"].clone();
        let clarify = json!({"id":id,"revision":1,"kind":"clarify","text":"Which gate?"});
        let op = uuid::Uuid::new_v4();
        let sent = call(
            d,
            Principal::Local,
            json!({"cmd":"send_hand_answers","ticket":t,"operation":op,"answers":[clarify]}),
        );
        assert_eq!(sent["status"], "queued", "{sent}");
        // The question back quotes the ask, never its detail.
        let words = d.batch(t, op).expect("the question's batch").words;
        assert!(words.contains("Which gate?") && words.contains("Ship?"), "{words}");
        assert!(!words.contains(SECRET), "{words}");
        // The question has reached the agent.
        let mut hands = d.board.ticket(t).unwrap().person_hands();
        let open = hands.open_hands.iter_mut().find(|h| h.id == id.as_str().unwrap()).unwrap();
        open.details.status = "waiting".into();
        d.save_person_hands(t, hands).unwrap();
        let rev = kept(d, t, &id).revision;
        let renewed = raise(
            d,
            s,
            "Ship?",
            kinds()[0].1.clone(),
            json!({"id":id,"revision":rev,"detail":"newer"}),
        );
        assert_eq!(renewed["status"], "renewed", "{renewed}");
        let h = kept(d, t, &id);
        assert_eq!(h.detail, "newer");
        let old = &h.history[0];
        assert_eq!((old.detail.as_str(), old.detail_bytes), ("", SECRET.len() as u64));
        let earlier = text(d, Principal::Local, t, &id, old.revision);
        assert_eq!(
            (earlier["kept"].clone(), earlier["detail_bytes"].clone()),
            (json!(false), json!(SECRET.len()))
        );
        assert!(!saved(d, t).contains(SECRET), "an earlier version keeps no detail");
    });
}

#[test]
fn an_answer_and_every_reader_but_the_person_go_without_the_detail() {
    with_hand(|d, t, s| {
        d.board.sessions[0].claude_session_id = Some(uuid::Uuid::new_v4());
        let r = raise(d, s, "Ship?", kinds()[0].1.clone(), json!({"detail":SECRET}));
        let id = r["id"].clone();
        // The board's snapshot: the hand says it has detail, and holds none.
        let snap = serde_json::to_string(&d.snapshot()).unwrap();
        assert!(!snap.contains(SECRET), "snapshot");
        assert!(snap.contains(&format!("\"detail_bytes\":{}", SECRET.len())), "snapshot");
        // The agent's own read of its ticket.
        for full in [false, true] {
            let read = call(
                d,
                Principal::Agent { session: s },
                json!({"cmd":"agent_get_ticket","full":full}),
            );
            assert_ne!(read["resp"], "err", "get_ticket full={full}: {read}");
            assert!(read.to_string().contains("Ship?"), "the hand is read: {read}");
            assert!(!read.to_string().contains(SECRET), "get_ticket full={full}: {read}");
        }
        // The seat's synced copy.
        let hands = d.board.ticket(t).unwrap().person_hands().without_detail();
        assert!(!serde_json::to_string(&hands).unwrap().contains(SECRET));
        // The answer's words to the agent.
        let answer = json!({"id":id,"revision":1,"kind":"answer","text":"Ship"});
        let op = uuid::Uuid::new_v4();
        let sent = call(
            d,
            Principal::Local,
            json!({"cmd":"send_hand_answers","ticket":t,"operation":op,"answers":[answer]}),
        );
        assert_eq!(sent["status"], "queued", "{sent}");
        let b = d.batch(t, op).expect("the answer's batch");
        assert!(b.words.contains("The person chose:\nShip"), "{}", b.words);
        assert!(!b.words.contains(SECRET) && !b.words.contains("Detail:"), "{}", b.words);
    });
}

#[test]
fn a_crown_claimed_hand_drops_its_detail() {
    with_hand(|d, t, s| {
        let crown = ulid::Ulid(2);
        let mut ticket = worker_ticket(crown, "TODO", "b");
        ticket.short_key = "T-2".into();
        d.board.tickets.push(ticket);
        d.board.crown = Some(crown);
        d.crown_watched.insert(t);
        let r = raise(d, s, "Which?", kinds()[2].1.clone(), json!({"detail":SECRET}));
        assert_eq!(r["route"], "crown", "{r}");
        let raised = d.board.ticket(t).unwrap().raised.clone().expect("the crown's copy");
        assert!(!raised.reason.contains(SECRET), "{}", raised.reason);
        assert!(!saved(d, t).contains(SECRET));
    });
}

#[test]
fn closed_hands_keep_detail_only_among_the_sixteen_newest() {
    with_hand(|d, t, s| {
        let mut ids = Vec::new();
        for i in 0..18 {
            let r = raise(
                d,
                s,
                &format!("Notice {i}?"),
                kinds()[1].1.clone(),
                json!({"detail":format!("{SECRET} {i}")}),
            );
            let w = hand_call(
                d,
                s,
                uuid::Uuid::new_v4(),
                json!({"reason":"Done","id":r["id"],"revision":1}),
            );
            assert_eq!(w["status"], "withdrawn", "{w}");
            ids.push(r["id"].clone());
        }
        let hands = store::load(&d.paths).unwrap().board.ticket(t).unwrap().person_hands();
        let detail = |id: &Value| {
            let c = hands.closed_hands.iter().find(|c| c.hand.id == id.as_str().unwrap()).unwrap();
            (c.hand.has_detail(), c.hand.detail_bytes > 0)
        };
        assert_eq!(detail(&ids[0]), (false, true), "the oldest keeps its words, not its detail");
        assert_eq!(detail(&ids[1]), (false, true));
        assert_eq!(detail(&ids[2]), (true, true));
        assert_eq!(detail(&ids[17]), (true, true));
    });
}

/// The archive's list is sent as the snapshot is: an archived ticket's hand
/// says it has detail, and holds none (T-1884).
#[test]
fn the_archive_list_sends_no_detail() {
    with_hand(|d, t, s| {
        let r = raise(
            d,
            s,
            "Run it?",
            kinds()[3].1.clone(),
            // Words no id can hold: ULIDs are upper case, uuids and digests hex.
            json!({"detail":"zeta words","command":"make C7"}),
        );
        let w = hand_call(
            d,
            s,
            uuid::Uuid::new_v4(),
            json!({"reason":"Not needed","id":r["id"],"revision":1}),
        );
        assert_eq!(w["status"], "withdrawn", "{w}");
        d.board.sessions.clear();
        let archived = call(d, Principal::Local, json!({"cmd":"archive_ticket","id":t}));
        assert_eq!(archived["resp"], "ok", "{archived}");
        let list = call(d, Principal::Local, json!({"cmd":"archived_tickets"}));
        let hand = &list["tickets"][0]["closed_hands"][0];
        assert_eq!(
            (hand["reason"].clone(), hand["detail_bytes"].clone()),
            (json!("Run it?"), json!(17)),
            "{list}"
        );
        let words = list.to_string();
        assert!(!words.contains("zeta words") && !words.contains("make C7"), "{words}");
        // The person still reads it on the hand itself.
        assert_eq!(text(d, Principal::Local, t, &r["id"], 2)["command"], "make C7");
    });
}
