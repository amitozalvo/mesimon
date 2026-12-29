//! End-of-probe and native dispatch are different writer events.
use super::*;
use crate::server::queued_person_push_tests::{daemon, worker_ticket};
use mesimon_core::board::{MergeInto, TrainReach};
use mesimon_core::person_hand::{AnswerInput, HandEdit};
use mesimon_core::train::{lane, Lane, Reading, Seat, WtFlags};
use serde_json::json;

#[test]
#[expect(clippy::unnecessary_get_then_check, reason = "keep the original regression assertion")]
fn parked_answer_is_invalidated_before_paste_or_enter_and_never_retried_on_expiry() {
    for change in ["thread", "pane", "deadline"] {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let (mut d, _, _rx) = daemon(dir.path());
        let s = &mut d.board.sessions[0];
        let (ticket, sid) = (s.ticket, s.id);
        s.kind = SessionKind::Codex;
        s.codex_thread_id = Some("original".into());
        s.pane_key = Some("%1".into());
        s.confidence = Confidence::High;
        d.board.tickets.push(worker_ticket(ticket, "REVIEW", "a"));
        d.queued.clear();
        let reading = Reading {
            merge_into: MergeInto::Main,
            reach: TrainReach::Merge,
            seat: Seat::Idle,
            flags: &WtFlags { attached: true, ahead: 1, ..Default::default() },
            base_tip: "main",
            asked: None,
            conflict_asked: false,
            fused: false,
        };
        assert_eq!(lane(d.board.ticket(ticket).unwrap(), &reading), Some(Lane::Merge));
        let edit: HandEdit = serde_json::from_value(json!({"operation":Uuid::new_v4(),"ask":{"kind":"question","why":"The total depends on it."}})).unwrap();
        let Response::HandReceipt { receipt } =
            d.typed_hand(sid, ticket, None, "Which stock?".into(), edit)
        else {
            panic!("ask")
        };
        let op = Uuid::new_v4();
        let answer = |words: &str| AnswerInput {
            note: None,
            id: receipt.id.clone(),
            revision: 1,
            kind: "clarify".into(),
            text: words.into(),
        };
        assert!(matches!(
            d.send_hand_answers(ticket, Uuid::new_v4(), vec![answer("/plan")]),
            Response::Err { .. }
        ));
        assert!(matches!(
            d.send_hand_answers(ticket, op, vec![answer("/tmp/export.csv")]),
            Response::HandReceipt { .. }
        ));
        assert!(!d.board.ticket(ticket).unwrap().has_open_hand());
        assert!(d.pending_on(SeatKey::primary(ticket), None).words);
        assert_eq!(lane(d.board.ticket(ticket).unwrap(), &reading), None);
        let batch = d.batch(ticket, op).unwrap();
        d.answer_probed(batch, Some("%1".into()), Probe::Pane("%1".into()));
        assert_eq!(
            d.owed[&sid].parked.as_ref().unwrap().text,
            format!("question hand {} · revision 2\n> Which stock?\n\nThe person asks:\n/tmp/export.csv\n\nUpdate this ask or withdraw it if resolved.",receipt.id)
        );
        assert!(d.codex_answer_dispatch_allowed(sid));
        assert!(
            !d.hand_over_owed(),
            "typed words must never escape through automatic restart resend"
        );
        assert!(d.board.sessions[0].unsent.is_none());
        match change {
            "thread" => d.board.sessions[0].codex_thread_id = Some("replacement".into()),
            "pane" => d.board.sessions[0].pane_key = Some("%2".into()),
            _ => {
                d.answer_attempts.insert(op, Instant::now() - Duration::from_secs(31));
            }
        }
        // An Enter timer left by a paste must be invalidated too.
        d.codex_input_due.insert(sid, 0);
        d.codex_ready.insert(sid);
        d.drive_codex_inputs(now_ms());
        d.drain_hand_answers();
        assert!(d.owed.get(&sid).is_none());
        assert!(d.codex_input_due.get(&sid).is_none());
        assert!(!d.board.sessions[0].pending_submit);
        assert_eq!(d.board.ticket(ticket).unwrap().open_hands[0].status, "delivery_unknown");
        d.drain_hand_answers();
        assert!(d.answer_operations(HandStatus::Queued).is_empty());
        assert!(d.answer_operations(HandStatus::Sending).is_empty());
        assert_eq!(d.board.ticket(ticket).unwrap().open_hands[0].responses.len(), 1);
    }
}

/// A worker's seat on a REVIEW ticket, its conversation known.
fn asking_seat(dir: &std::path::Path) -> (Daemon, Ulid, Uuid, std::sync::mpsc::Receiver<Msg>) {
    let (mut d, _, rx) = daemon(dir);
    let s = &mut d.board.sessions[0];
    let (t, sid) = (s.ticket, s.id);
    s.claude_session_id = Some(Uuid::new_v4());
    d.board.tickets.push(worker_ticket(t, "REVIEW", "a"));
    (d, t, sid, rx)
}

fn pick(id: &str, kind: &str, text: &str) -> AnswerInput {
    AnswerInput { note: None, id: id.into(), revision: 1, kind: kind.into(), text: text.into() }
}

#[test]
fn every_road_names_the_selected_hand_and_keeps_acknowledgement_local() {
    for road in ["hooks", "mod", "codex", "agy"] {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let (mut d, t, sid, _rx) = asking_seat(dir.path());
        let seat = &mut d.board.sessions[0];
        match road {
            "codex" => {
                seat.kind = SessionKind::Codex;
                seat.codex_thread_id = Some("original".into());
            }
            "agy" => {
                seat.kind = SessionKind::Agy;
                seat.agy_conversation_id = Some("original".into());
            }
            "mod" => seat.road = Road::Mod,
            _ => seat.road = Road::Hooks,
        }
        let option = "Send it as written";
        let ids = ["Nevo", "Elad", "Maya", "Yarden"].map(|name| {
            open_ask(
                &mut d,
                sid,
                t,
                &format!("Send to {name}?"),
                json!({"kind":"decision","why":"Ready.","options":[option,"Hold"]}),
            )
        });
        let question =
            open_ask(&mut d, sid, t, "Where?", json!({"kind":"question","why":"Address."}));
        let step = open_ask(&mut d, sid, t, "Sign?", json!({"kind":"step","why":"Proof."}));
        let notice = open_ask(&mut d, sid, t, "Signed.", json!({"kind":"notice","why":"Proof."}));
        for (input, expected) in [
            (pick(&ids[2], "answer", option), format!("decision hand {}\n> Send to Maya?\n\nThe person chose:\n{option}", ids[2])),
            (answer(&ids[1], "answer", option, Some("Today.")), format!("decision hand {}\n> Send to Elad?\n\nThe person chose:\n{option}\nNote: Today.", ids[1])),
            (pick(&question, "answer", "London"), format!("question hand {question}\n> Where?\n\nThe person answers:\nLondon")),
            (answer(&step, "done", "I’ve done it", Some("In blue.")), format!("step hand {step}\n> Sign?\n\nThe person reports:\nI’ve done it\nNote: In blue.")),
            (pick(&ids[0], "clarify", "Which draft?"), format!("decision hand {} · revision 2\n> Send to Nevo?\n\nThe person asks:\nWhich draft?\n\nUpdate this ask or withdraw it if resolved.", ids[0])),
        ] {
            let op = Uuid::new_v4();
            assert!(matches!(d.send_hand_answers(t, op, vec![input]), Response::HandReceipt { .. }));
            assert_eq!(d.batch(t, op).unwrap().words, expected, "{road}");
        }
        let op = Uuid::new_v4();
        let ack = pick(&notice, "acknowledge", "Acknowledge");
        assert!(
            matches!(d.send_hand_answers(t, op, vec![ack]), Response::HandReceipt { receipt } if receipt.status == "acknowledged")
        );
        assert!(d.batch(t, op).is_none(), "{road}");
    }
}

/// The links an agent may attach: forge reviews, lists, jobs, runs, copied
/// tabs and routes no forge serves, and plain pages. Each is only a link
/// (T-1780).
const LINKS: [&str; 9] = [
    "https://github.com/org/shop/pull/42",
    "https://git.example/shop/-/merge_requests/42",
    "https://gitlab.com/shop/labels/-/merge_requests?state=opened",
    "https://git.example/org/shop/-/jobs/73/artifacts/browse",
    "https://github.com/org/shop/actions/runs/73/job/456",
    "https://github.com/org/shop/pull/42/files?view=split#diff",
    "https://github.com/org/shop/pull/42/unknown",
    "https://example.org/proofs/winter",
    "http://printer.local/queue",
];

/// T-1780: a link never refuses a raise or holds a reply. Every kind raises
/// with any link in `url`, in an older agent's `context_url`, or in both, and
/// each reply the kind takes is accepted at once; only a link that is no
/// HTTP or HTTPS address is refused.
#[test]
fn any_link_raises_and_every_reply_sends() {
    store::UNSYNCED.with(|u| u.set(true));
    for (kind, replies) in [
        ("decision", &[("answer", "Merge both"), ("answer", "Not now"), ("clarify", "Which?")][..]),
        ("step", &[("done", "I’ve done it"), ("answer", "Issuer 17"), ("clarify", "Where?")][..]),
        ("question", &[("answer", "Two copies"), ("clarify", "For whom?")][..]),
        ("notice", &[("acknowledge", "Acknowledge"), ("clarify", "Since when?")][..]),
    ] {
        for place in ["url", "context_url", "both"] {
            for &(reply, text) in replies {
                let dir = tempfile::tempdir_in("/tmp").unwrap();
                let (mut d, t, sid, _rx) = asking_seat(dir.path());
                for (i, link) in LINKS.iter().enumerate() {
                    let mut ask = json!({"kind":kind,"why":"CI passed."});
                    match place {
                        "both" => {
                            ask["url"] = json!(link);
                            ask["context_url"] = json!("https://example.org/brief");
                        }
                        field => ask[field] = json!(link),
                    }
                    if kind == "decision" {
                        ask["options"] = json!(["Merge both", "Not now"]);
                    }
                    let id = open_ask(&mut d, sid, t, &format!("Ask {i} {kind} {place}?"), ask);
                    let op = Uuid::new_v4();
                    let sent = d.send_hand_answers(t, op, vec![pick(&id, reply, text)]);
                    let Response::HandReceipt { receipt } = sent else {
                        panic!("{kind} {place} {link} {reply}: {sent:?}")
                    };
                    let want = if reply == "acknowledge" { "acknowledged" } else { "queued" };
                    assert_eq!(receipt.status, want, "{kind} {place} {link} {reply}");
                    if reply != "acknowledge" {
                        assert!(d.batch(t, op).unwrap().words.lines().any(|line| line == text));
                    } else {
                        assert!(d.batch(t, op).is_none());
                    }
                }
            }
        }
    }
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, t, sid, _rx) = asking_seat(dir.path());
    for field in ["url", "context_url"] {
        for link in ["ftp://git.example/shop", "git.example/shop", "https://a b"] {
            let ask = json!({"kind":"question","why":"w", field: link});
            let edit = serde_json::from_value(json!({"operation":Uuid::new_v4(),"ask":ask}));
            let raised = d.typed_hand(sid, t, None, "Where?".into(), edit.unwrap());
            let Response::Err { message } = raised else { panic!("{field} {link} raised") };
            assert!(message.contains("HTTP or HTTPS"), "{message}");
        }
    }
    assert!(d.board.ticket(t).unwrap().open_hands.is_empty());
}

/// T-1780: an agent that read the schema before the change may still send a
/// `forge_target`, well formed or not. Its raise is taken, the target is not
/// kept, and the same call again returns that hand.
#[test]
fn an_older_agents_forge_target_is_read_and_not_kept() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, t, sid, _rx) = asking_seat(dir.path());
    let head = "ab".repeat(20);
    for (i, target) in [
        json!({"forge":"github","project":"org/shop","number":42,"head_oid":head,
               "action":"merge","grant":"Merge both"}),
        json!({"forge":"gitlab","project":"other","number":0,"head_oid":"short",
               "action":"deploy"}),
        json!({}),
    ]
    .into_iter()
    .enumerate()
    {
        let reason = format!("May I merge {i}?");
        let call = json!({"kind":"decision","why":"CI passed.","options":["Merge both","Not now"],
            "url":LINKS[i],"forge_target":target});
        let edit = || {
            serde_json::from_value::<HandEdit>(json!({"operation":Uuid::new_v4(),"ask":call}))
                .unwrap()
        };
        let Response::HandReceipt { receipt } = d.typed_hand(sid, t, None, reason.clone(), edit())
        else {
            panic!("target {i} refused")
        };
        let hands = d.board.ticket(t).unwrap().person_hands();
        let ask = hands.open(&receipt.id).unwrap().ask.as_ref().unwrap();
        assert_eq!((ask.forge_target.as_ref(), ask.url.as_deref()), (None, Some(LINKS[i])));
        let Response::HandReceipt { receipt: again } = d.typed_hand(sid, t, None, reason, edit())
        else {
            panic!("target {i} refused again")
        };
        assert_eq!((again.id, again.status.as_str()), (receipt.id, "already_open"));
    }
    // Nothing of a target reaches the disk either.
    let saved = store::load(&d.paths).unwrap().board;
    let hands = saved.ticket(t).unwrap().person_hands();
    assert!(hands.open_hands.iter().all(|h| h.ask.as_ref().unwrap().forge_target.is_none()));
}

/// T-1780: an older agent's target never reaches the ticket's file, neither
/// in the ask nor in the operation's saved request, on its first raise or on
/// a raise that finds the hand open. An operation saved before the change,
/// its target in the request, still replays to its receipt, from an older
/// shim or through the upgraded one, and an operation id reused for other
/// words is still refused.
#[test]
fn an_older_agents_target_is_never_written_and_its_operations_still_replay() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, t, sid, _rx) = asking_seat(dir.path());
    let sentinel = "sentinel-7c1f-not-stored";
    let call = |op: Uuid, reason: &str| {
        let edit: HandEdit = serde_json::from_value(json!({"operation":op,"ask":{
            "kind":"decision","why":"CI passed.","url":LINKS[0],"options":["Merge","Hold"],
            "forge_target":{"forge":"github","project":sentinel,"number":42,
                            "head_oid":"ab".repeat(20),"action":"merge","grant":"Merge"}}}))
        .unwrap();
        (edit, reason.to_owned())
    };
    let file = |d: &Daemon| {
        let key = d.board.ticket(t).unwrap().short_key.clone();
        std::fs::read_to_string(store::ticket_path(&d.paths, &key)).unwrap()
    };
    let raise = |d: &mut Daemon, (edit, reason): (HandEdit, String)| {
        let Response::HandReceipt { receipt } = d.typed_hand(sid, t, None, reason, edit) else {
            panic!("refused")
        };
        receipt
    };
    let first = Uuid::new_v4();
    let opened = raise(&mut d, call(first, "May I merge PR #42?"));
    assert_eq!(opened.status, "opened");
    let saved = file(&d);
    assert!(!saved.contains(sentinel) && saved.contains(&first.to_string()), "{saved}");
    let again = raise(&mut d, call(Uuid::new_v4(), "May I merge PR #42?"));
    assert_eq!((again.id.as_str(), again.status.as_str()), (opened.id.as_str(), "already_open"));
    assert!(!file(&d).contains(sentinel));
    // The same call retried replays its receipt; other words under its id do not.
    assert_eq!(raise(&mut d, call(first, "May I merge PR #42?")), opened);
    let (edit, _) = call(first, "");
    let reused = d.typed_hand(sid, t, None, "May I merge PR #43?".into(), edit);
    assert!(
        matches!(&reused, Response::Err { message } if message.contains("different input")),
        "{reused:?}"
    );

    // An operation saved before the change kept the target in its request.
    let before = Uuid::new_v4();
    let (edit, reason) = call(before, "May I merge PR #42?");
    let recipient = d.hand_recipient(sid).unwrap();
    let mut hands = d.board.ticket(t).unwrap().person_hands();
    hands.open_hands[0].details.operations.push(mesimon_core::person_hand::HandOperation {
        operation: before,
        request: json!(["ask", recipient, None::<String>, reason, edit]).to_string(),
        receipt: opened.clone(),
    });
    d.save_person_hands(t, hands).unwrap();
    assert_eq!(raise(&mut d, call(before, "May I merge PR #42?")), opened);
    // Its agent retries through the upgraded shim, which drops the target
    // (or no longer sends one): the same call, the same receipt. Changed
    // words, kind, why, options or link under that id are refused.
    let shim = |d: &mut Daemon, reason: &str, ask: serde_json::Value| {
        let args = json!({"reason": reason, "operation": before, "ask": ask});
        let Ok(mesimon_core::mcp::ToolCall::TypedHand { reason, id, edit }) =
            mesimon_core::mcp::parse_tool_call("raise_hand", &args)
        else {
            panic!("the shim refused {args}")
        };
        d.typed_hand(sid, t, id, reason, *edit)
    };
    let ask = |change: serde_json::Value| {
        let mut a = json!({"kind":"decision","why":"CI passed.","url":LINKS[0],
            "options":["Merge","Hold"],
            "forge_target":{"forge":"github","project":sentinel,"number":"42","extra":true}});
        for (k, v) in change.as_object().unwrap() {
            a[k] = v.clone();
        }
        a
    };
    let reason = "May I merge PR #42?";
    for same in [ask(json!({})), ask(json!({"forge_target": null}))] {
        let r = shim(&mut d, reason, same);
        assert!(matches!(&r, Response::HandReceipt { receipt } if *receipt == opened), "{r:?}");
    }
    let mut without = ask(json!({}));
    without.as_object_mut().unwrap().remove("forge_target");
    let r = shim(&mut d, reason, without);
    assert!(matches!(&r, Response::HandReceipt { receipt } if *receipt == opened), "{r:?}");
    for (reason, changed) in [
        ("May I merge PR #44?", ask(json!({}))),
        (reason, ask(json!({"options": ["Merge", "Wait"]}))),
        (reason, ask(json!({"why": "CI failed."}))),
        (reason, ask(json!({"kind": "step", "options": []}))),
        (reason, ask(json!({"url": LINKS[1]}))),
    ] {
        let r = shim(&mut d, reason, changed.clone());
        assert!(
            matches!(&r, Response::Err { message } if message.contains("different input")),
            "{changed}: {r:?}"
        );
    }
}

/// T-1780: a hand saved before the change keeps its target on disk, and its
/// grant goes like any choice: one bound to a head, and one T-1775 held
/// because its forge list named no target. Its agent's identical raise
/// still returns it.
#[test]
fn a_saved_hand_with_a_target_answers_like_any_other() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, t, sid, _rx) = asking_seat(dir.path());
    let head = "da".repeat(20);
    let grant = format!("Merge at {head}");
    let target: mesimon_core::person_hand::ForgeTarget = serde_json::from_value(json!({
        "forge":"github","project":"org/shop","number":42,"head_oid":head,"action":"merge",
        "grant":grant}))
    .unwrap();
    let bound_call = json!({"kind":"decision","why":"CI passed.","url":LINKS[0],
        "options":[grant,"Do not merge"]});
    let bound = open_ask(&mut d, sid, t, "May I merge PR #42?", bound_call.clone());
    let list = open_ask(
        &mut d,
        sid,
        t,
        "Merge the four MRs?",
        json!({"kind":"decision","why":"CI passed.","url":LINKS[2],
               "options":["Approved all four, merge them","Not approving now"]}),
    );
    // As T-1606 saved the first: its target beside its link.
    let mut hands = d.board.ticket(t).unwrap().person_hands();
    let i = hands.open_hands.iter().position(|h| h.id == bound).unwrap();
    hands.open_hands[i].details.ask.as_mut().unwrap().forge_target = Some(target.clone());
    d.save_person_hands(t, hands).unwrap();

    let mut call = bound_call;
    call["forge_target"] = serde_json::to_value(&target).unwrap();
    let edit = serde_json::from_value(json!({"operation":Uuid::new_v4(),"ask":call})).unwrap();
    let Response::HandReceipt { receipt } =
        d.typed_hand(sid, t, None, "May I merge PR #42?".into(), edit)
    else {
        panic!("the identical raise was refused")
    };
    assert_eq!((receipt.id.as_str(), receipt.status.as_str()), (bound.as_str(), "already_open"));

    for (id, words) in [(&bound, grant.as_str()), (&list, "Approved all four, merge them")] {
        let op = Uuid::new_v4();
        let sent = d.send_hand_answers(t, op, vec![pick(id, "answer", words)]);
        assert!(matches!(sent, Response::HandReceipt { .. }), "{words}: {sent:?}");
        let reason = if id == &bound { "May I merge PR #42?" } else { "Merge the four MRs?" };
        assert_eq!(
            d.batch(t, op).unwrap().words,
            format!("decision hand {id}\n> {reason}\n\nThe person chose:\n{words}")
        );
    }
    let saved = store::load(&d.paths).unwrap().board;
    let hands = saved.ticket(t).unwrap().person_hands();
    assert_eq!(hands.open(&bound).unwrap().ask.as_ref().unwrap().forge_target, Some(target));
}

/// T-1780: the answer to a forge-linked hand goes from the queue straight to
/// its pane probe; no forge CLI is run for it, even one on the shell's path.
#[test]
fn delivery_runs_no_forge_cli() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, _, _rx) = daemon(dir.path());
    let s = &mut d.board.sessions[0];
    let (ticket, sid) = (s.ticket, s.id);
    s.claude_session_id = Some(Uuid::new_v4());
    s.pane_key = Some("%1".into());
    s.confidence = Confidence::High;
    s.set_state(SessionState::Idle { stop_reason: StopReason::Background });
    d.board.tickets.push(worker_ticket(ticket, "REVIEW", "a"));
    d.queued.clear();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let log = dir.path().join("cli.log");
    for cli in ["gh", "glab"] {
        let path = bin.join(cli);
        std::fs::write(&path, format!("#!/bin/sh\necho \"$0 $*\" >> {}\n", log.display())).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    d.shell_env.path = Some(format!("{}:/usr/bin:/bin", bin.display()));
    let id = open_ask(
        &mut d,
        sid,
        ticket,
        "May I merge PR #42?",
        json!({"kind":"decision","why":"CI passed.","url":LINKS[0],"options":["Merge","Hold"]}),
    );
    let mut hands = d.board.ticket(ticket).unwrap().person_hands();
    hands.open_hands[0].details.ask.as_mut().unwrap().forge_target = Some(
        serde_json::from_value(json!({"forge":"github","project":"org/shop","number":42,
            "head_oid":"ab".repeat(20),"action":"merge","grant":"Merge"}))
        .unwrap(),
    );
    d.save_person_hands(ticket, hands).unwrap();
    let op = Uuid::new_v4();
    let sent = d.send_hand_answers(ticket, op, vec![answer(&id, "answer", "Merge", None)]);
    assert!(matches!(sent, Response::HandReceipt { .. }), "{sent:?}");
    d.drain_hand_answers();
    assert_eq!(d.hand_workers.get(&sid), Some(&HandWorker::Probe(op)));
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!log.exists(), "{}", std::fs::read_to_string(&log).unwrap_or_default());
}

#[test]
fn paste_uses_the_probed_pane_but_a_frozen_sample_cannot_authorize_enter() {
    use std::process::Command as Process;
    let tmux = mesimon_backend_tmux::tmux_bin();
    if Process::new(&tmux).arg("-V").output().is_err() {
        return;
    }
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, _, _rx) = daemon(dir.path());
    let s = &mut d.board.sessions[0];
    let (ticket, sid, name) = (s.ticket, s.id, s.sid16());
    s.kind = SessionKind::Codex;
    s.codex_thread_id = Some("original".into());
    s.confidence = Confidence::High;
    d.codex_ready.insert(sid);
    d.board.tickets.push(worker_ticket(ticket, "REVIEW", "a"));
    d.queued.clear();
    // The daemon fixture also tears down servers started directly on its socket.
    let sock = dir.path().join("tmux.sock");
    let tm = |args: &[&str]| {
        let got = Process::new(&tmux).arg("-S").arg(&sock).args(args).output().unwrap();
        assert!(got.status.success(), "tmux {args:?}: {}", String::from_utf8_lossy(&got.stderr));
        String::from_utf8(got.stdout).unwrap().trim().to_owned()
    };
    let sink = r#"stty raw -echo && printf '› ' && exec cat > "$1""#;
    let original_path = dir.path().join("original");
    let other_path = dir.path().join("other");
    let pane = tm(&[
        "-f",
        "/dev/null",
        "new-session",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-s",
        &name,
        "sh",
        "-c",
        sink,
        "sh",
        original_path.to_str().unwrap(),
    ]);
    let other = tm(&[
        "split-window",
        "-d",
        "-P",
        "-F",
        "#{pane_id}",
        "-t",
        &pane,
        "sh",
        "-c",
        sink,
        "sh",
        other_path.to_str().unwrap(),
    ]);
    let key = d.backend.pane_key(&name).unwrap();
    d.board.sessions[0].pane_key = Some(key.clone());
    let edit: HandEdit = serde_json::from_value(
        json!({"operation":Uuid::new_v4(),"ask":{"kind":"question","why":"Print order."}}),
    )
    .unwrap();
    let Response::HandReceipt { receipt } =
        d.typed_hand(sid, ticket, None, "Which stock?".into(), edit)
    else {
        panic!("open")
    };
    let op = Uuid::new_v4();
    let words = "Compare the paper prices";
    assert!(matches!(
        d.send_hand_answers(
            ticket,
            op,
            vec![AnswerInput {
                note: None,
                id: receipt.id,
                revision: 1,
                kind: "answer".into(),
                text: words.into()
            }]
        ),
        Response::HandReceipt { .. }
    ));
    let verified = steer::target(&d.backend, &name, Some(&key)).unwrap();
    d.answer_probed(d.batch(ticket, op).unwrap(), Some(key), Probe::Pane(verified.clone()));
    let words = d.owed[&sid].parked.as_ref().unwrap().text.clone();
    let words = words.as_str();
    // Freeze a good sample and switch the physical pane in each window.
    let sample = |d: &mut Daemon, text: &str| {
        let at = now_ms();
        d.attached_at = at;
        d.screens.insert(
            verified.clone(),
            (
                at,
                mesimon_backend_tmux::InputScreen {
                    lines: text
                        .lines()
                        .enumerate()
                        .map(
                            |(i, line)| {
                                if i == 0 {
                                    format!("› {line}")
                                } else {
                                    format!("  {line}")
                                }
                            },
                        )
                        .collect(),
                    cursor: Some(if text == words {
                        (text.lines().last().unwrap().len() + 2, text.lines().count() - 1)
                    } else {
                        (2, 0)
                    }),
                },
            ),
        );
    };
    let contents = |expected: &[u8]| {
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until
            && std::fs::read(&original_path).unwrap_or_default() != expected
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(std::fs::read(&original_path).unwrap(), expected);
        assert!(std::fs::read(&other_path).unwrap().is_empty());
    };
    sample(&mut d, "Ask Codex to do anything");
    tm(&["select-pane", "-t", &other]);
    assert!(d.drive_codex_inputs(now_ms()));
    // tmux paste-buffer translates each line feed to a carriage return.
    let pasted = words.replace('\n', "\r");
    contents(pasted.as_bytes());
    tm(&["select-pane", "-t", &pane]);
    sample(&mut d, words);
    tm(&["select-pane", "-t", &other]);
    assert!(d.drive_codex_inputs(now_ms() + 1000));
    // The real pane is a raw sink. The frozen matching sample above
    // cannot authorize an Enter, even into the correct physical pane.
    std::thread::sleep(Duration::from_millis(700));
    contents(pasted.as_bytes());
}

/// T-1606: a Codex seat on the original thread, idle on its pane.
fn codex_seat(dir: &std::path::Path) -> (Daemon, Ulid, Uuid, std::sync::mpsc::Receiver<Msg>) {
    let (mut d, _, rx) = daemon(dir);
    let s = &mut d.board.sessions[0];
    let (ticket, sid) = (s.ticket, s.id);
    s.kind = SessionKind::Codex;
    s.codex_thread_id = Some("original".into());
    s.pane_key = Some("%1".into());
    s.confidence = Confidence::High;
    d.board.tickets.push(worker_ticket(ticket, "REVIEW", "a"));
    d.queued.clear();
    (d, ticket, sid, rx)
}
fn open_ask(
    d: &mut Daemon,
    sid: Uuid,
    ticket: Ulid,
    reason: &str,
    spec: serde_json::Value,
) -> String {
    let edit: HandEdit =
        serde_json::from_value(json!({"operation":Uuid::new_v4(),"ask":spec})).unwrap();
    let Response::HandReceipt { receipt } = d.typed_hand(sid, ticket, None, reason.into(), edit)
    else {
        panic!("open {reason}")
    };
    receipt.id
}
fn member_stamps(d: &Daemon, ticket: Ulid, op: Uuid) -> Vec<(Option<u64>, Option<u64>, String)> {
    d.board
        .ticket(ticket)
        .unwrap()
        .open_hands
        .iter()
        .filter_map(|h| {
            let r = h.responses.last().filter(|r| r.operation == op)?;
            Some((r.wire_key, r.sent_ms, h.status.to_string()))
        })
        .collect()
}

#[test]
fn resend_after_lowering_the_first_answer_reaches_the_resumed_asker() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, ticket, sid, _rx) = codex_seat(dir.path());
    let seat = d.board.sessions[0].clone();
    let [first, second] = ["Which stock?", "How many copies?"].map(|reason| {
        open_ask(&mut d, sid, ticket, reason, json!({"kind":"question","why":"Quote."}))
    });
    let op = Uuid::new_v4();
    let input = vec![pick(&first, "answer", "Matte"), pick(&second, "answer", "Two")];
    assert!(matches!(d.send_hand_answers(ticket, op, input), Response::HandReceipt { .. }));
    d.answer_probed(d.batch(ticket, op).unwrap(), seat.pane_key.clone(), Probe::Pane("%1".into()));
    let stock = format!("question hand {first}\n> Which stock?\n\nThe person answers:\nMatte");
    let copies = format!("question hand {second}\n> How many copies?\n\nThe person answers:\nTwo");
    assert_eq!(d.owed[&sid].parked.as_ref().unwrap().text, format!("{stock}\n\n{copies}"));
    d.board.sessions[0].state = SessionState::Exited { reason: ExitReason::Killed };
    d.board.sessions[0].pane_key = None;
    d.drain_hand_answers();
    let hands = &d.board.ticket(ticket).unwrap().open_hands;
    assert!(hands.iter().all(|h| h.status == "delivery_unknown"));
    assert_eq!(hands[1].responses.last().unwrap().position, 1);
    let lower = crate::server::person_hands::Edit::Lower { id: &first, revision: Some(2) };
    assert!(matches!(d.edit_person_hand(&Principal::Local, ticket, lower), Response::Ok));

    d.board.sessions[0] = seat;
    d.board.sessions[0].pane_key = Some("%2".into());
    let again = Uuid::new_v4();
    assert!(matches!(d.resend_answers(ticket, op, again, true), Response::HandReceipt { .. }));
    assert_eq!(d.batch(ticket, again).unwrap().words, copies);
    d.drain_hand_answers();
    assert_eq!(
        d.hand_workers.get(&sid),
        Some(&HandWorker::Probe(again)),
        "queued survivor was skipped by the drain: {:?}",
        d.answer_operations(HandStatus::Queued)
    );
    d.finish_answer_probe(
        d.batch(ticket, again).unwrap(),
        Some("%2".into()),
        Probe::Pane("%2".into()),
    );
    assert_eq!(d.owed[&sid].parked.as_ref().unwrap().text, copies);
    d.answer_evidence(sid, Some(&copies), None, false);
    assert!(d.board.ticket(ticket).unwrap().open_hands.is_empty());
    assert!(matches!(d.resend_answers(ticket, op, again, true), Response::HandReceipt { .. }));
}

#[test]
fn every_member_carries_the_key_of_the_words_dispatched_and_a_resend_clears_then_restamps() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, ticket, sid, _rx) = codex_seat(dir.path());
    let stock = open_ask(
        &mut d,
        sid,
        ticket,
        "Which stock?",
        json!({"kind":"decision","why":"The proof prints Friday.","options":["Matte","Gloss"]}),
    );
    let copies = open_ask(
        &mut d,
        sid,
        ticket,
        "How many copies?",
        json!({"kind":"question","why":"Quote."}),
    );
    let op = Uuid::new_v4();
    let input = |id: &str, text: &str, note: Option<&str>| AnswerInput {
        id: id.into(),
        revision: 1,
        kind: "answer".into(),
        text: text.into(),
        note: note.map(Into::into),
    };
    assert!(matches!(
        d.send_hand_answers(
            ticket,
            op,
            vec![input(&copies, "Two", None), input(&stock, "Matte", Some("The darker shade."))]
        ),
        Response::HandReceipt { .. }
    ));
    assert!(member_stamps(&d, ticket, op).iter().all(|(k, at, _)| k.is_none() && at.is_none()));
    let batch = d.batch(ticket, op).unwrap();
    assert_eq!(batch.words, format!("question hand {copies}\n> How many copies?\n\nThe person answers:\nTwo\n\ndecision hand {stock}\n> Which stock?\n\nThe person chose:\nMatte\nNote: The darker shade."));
    let key = mesimon_core::crownact::words_key(&batch.words);
    d.answer_probed(batch.clone(), Some("%1".into()), Probe::Pane("%1".into()));
    assert_eq!(d.owed[&sid].parked.as_ref().unwrap().text, batch.words);
    let sent = member_stamps(&d, ticket, op);
    assert_eq!(sent.len(), 2);
    for (k, at, status) in &sent {
        assert_eq!((*k, status.as_str()), (Some(key), "sending"));
        assert!(at.is_some());
    }
    // The ticket file holds the stamps as written.
    let saved = store::load(&d.paths).unwrap().board;
    let on_disk: Vec<_> = saved
        .ticket(ticket)
        .unwrap()
        .open_hands
        .iter()
        .filter_map(|h| h.responses.last().filter(|r| r.operation == op).map(|r| r.wire_key))
        .collect();
    assert_eq!(on_disk, [Some(key), Some(key)]);
    // One member's own words are not the message: no receipt from them.
    d.answer_evidence(sid, Some("Two"), None, false);
    assert!(member_stamps(&d, ticket, op).iter().all(|(_, _, s)| s == "sending"));

    // The attempt window passed: the drain's own expiry road.
    d.cancel_codex_answer(&batch);
    d.answer_unknown(batch);
    let again = Uuid::new_v4();
    assert!(matches!(d.resend_answers(ticket, op, again, true), Response::HandReceipt { .. }));
    let queued = member_stamps(&d, ticket, again);
    assert_eq!(queued.len(), 2);
    assert!(queued.iter().all(|(k, at, s)| k.is_none() && at.is_none() && s == "queued"));
    let resent = d.batch(ticket, again).unwrap();
    d.answer_probed(resent.clone(), Some("%1".into()), Probe::Pane("%1".into()));
    let fresh = member_stamps(&d, ticket, again);
    assert!(
        fresh.iter().all(|(k, at, s)| *k == Some(key) && at.is_some() && s == "sending"),
        "{fresh:?}"
    );
    // The composed words are the receipt the wire and the evidence share.
    d.answer_evidence(sid, Some(&resent.words), None, false);
    // Received, both asks close with their stamps (T-1661).
    assert!(member_stamps(&d, ticket, again).is_empty());
    let closed: Vec<_> = d
        .board
        .ticket(ticket)
        .unwrap()
        .closed_hands
        .iter()
        .filter_map(|c| {
            let r = c.hand.responses.last().filter(|r| r.operation == again)?;
            Some((r.wire_key, c.hand.status.as_str(), c.closed_by.as_str()))
        })
        .collect();
    let answered = mesimon_core::person_hand::ANSWERED;
    assert_eq!(closed, [(Some(key), "delivered", answered), (Some(key), "delivered", answered)]);
}

/// T-1661: once its agent receives the answer, a decision, a question and a
/// step close out of the open hands, their answers kept; a question back
/// leaves its ask open, waiting on the agent; an ask an older build left
/// open at `delivered` closes when the daemon starts.
#[test]
fn a_received_answer_closes_its_ask_but_a_question_back_keeps_it_waiting() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, ticket, sid, _rx) = codex_seat(dir.path());
    let stock = open_ask(
        &mut d,
        sid,
        ticket,
        "Which stock?",
        json!({"kind":"decision","why":"The proof prints Friday.","options":["Matte","Gloss"]}),
    );
    let copies = open_ask(
        &mut d,
        sid,
        ticket,
        "How many copies?",
        json!({"kind":"question","why":"Quote."}),
    );
    let proof =
        open_ask(&mut d, sid, ticket, "Sign the proof?", json!({"kind":"step","why":"Press."}));
    let paper =
        open_ask(&mut d, sid, ticket, "Which paper?", json!({"kind":"question","why":"Cost."}));
    let deliver = |d: &mut Daemon, answers: Vec<AnswerInput>| {
        let op = Uuid::new_v4();
        assert!(matches!(d.send_hand_answers(ticket, op, answers), Response::HandReceipt { .. }));
        let batch = d.batch(ticket, op).unwrap();
        d.answer_probed(batch.clone(), Some("%1".into()), Probe::Pane("%1".into()));
        d.answer_evidence(sid, Some(&batch.words), None, false);
        // The parked words went in: the seat takes the next batch.
        d.cancel_codex_answer(&batch);
    };
    deliver(
        &mut d,
        vec![
            answer(&stock, "answer", "Matte", None),
            answer(&copies, "answer", "Two", None),
            answer(&proof, "done", "I’ve done it", Some("Signed in blue.")),
        ],
    );
    deliver(&mut d, vec![answer(&paper, "clarify", "What does each cost?", None)]);
    let t = d.board.ticket(ticket).unwrap();
    let open: Vec<_> = t.open_hands.iter().map(|h| (h.id.as_str(), h.status.as_str())).collect();
    assert_eq!(open, [(paper.as_str(), "waiting")]);
    let closed: Vec<_> = t
        .closed_hands
        .iter()
        .map(|c| {
            let r = c.hand.responses.last().unwrap();
            (c.hand.id.as_str(), c.closed_by.as_str(), r.text.as_str())
        })
        .collect();
    let answered = mesimon_core::person_hand::ANSWERED;
    assert_eq!(
        closed,
        [
            (stock.as_str(), answered, "Matte"),
            (copies.as_str(), answered, "Two"),
            (proof.as_str(), answered, "I’ve done it")
        ]
    );
    // The closures are on disk, not only in memory.
    let saved = store::load(&d.paths).unwrap().board;
    assert_eq!(saved.ticket(ticket).unwrap().closed_hands.len(), 3);

    // An older build's answered ask, left open at `delivered`.
    let mut hands = d.board.ticket(ticket).unwrap().person_hands();
    let mut stuck = hands.closed_hands.remove(0).hand;
    stuck.details.status = "delivered".into();
    hands.open_hands.push(stuck);
    d.save_person_hands(ticket, hands).unwrap();
    d.recover_answers();
    let t = d.board.ticket(ticket).unwrap();
    assert_eq!(t.open_hands.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(), [paper.as_str()]);
    assert!(t.closed_hands.last().is_some_and(|c| c.hand.id == stock && c.closed_by == answered));
}

#[test]
fn stored_words_that_would_run_a_command_are_held_as_unsafe_input_at_dispatch() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, ticket, sid, _rx) = codex_seat(dir.path());
    let id = open_ask(&mut d, sid, ticket, "Which stock?", json!({"kind":"question","why":"w"}));
    let clarify = |text: &str| AnswerInput {
        id: id.clone(),
        revision: 1,
        kind: "clarify".into(),
        text: text.into(),
        note: None,
    };
    assert!(matches!(
        d.send_hand_answers(ticket, Uuid::new_v4(), vec![clarify("/plan the reprint")]),
        Response::Err { .. }
    ));
    let op = Uuid::new_v4();
    assert!(matches!(
        d.send_hand_answers(ticket, op, vec![clarify("Which printer?")]),
        Response::HandReceipt { .. }
    ));
    // A file written by an older writer: the clarify's words begin a command.
    let t = d.board.tickets.iter_mut().find(|t| t.id == ticket).unwrap();
    t.open_hands[0].details.responses[0].text = "/plan the reprint".into();
    d.drain_hand_answers();
    assert_eq!(member_stamps(&d, ticket, op)[0].2, "unsafe_input");
    assert!(!d.owed.contains_key(&sid));
}

#[test]
fn a_command_in_a_later_member_holds_the_whole_batch() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, ticket, sid, _rx) = codex_seat(dir.path());
    let inputs = ["Stock?", "Ink?"].map(|reason| {
        let id = open_ask(&mut d, sid, ticket, reason, json!({"kind":"question","why":"w"}));
        answer(&id, "answer", "Any", None)
    });
    let op = Uuid::new_v4();
    assert!(matches!(d.send_hand_answers(ticket, op, inputs.into()), Response::HandReceipt { .. }));
    let t = d.board.tickets.iter_mut().find(|t| t.id == ticket).unwrap();
    t.open_hands[1].details.responses[0].text = "/plan".into();
    d.drain_hand_answers();
    let stamps = member_stamps(&d, ticket, op);
    assert_eq!(stamps.len(), 2);
    assert!(stamps.iter().all(|s| s.2 == "unsafe_input"));
    assert!(!d.owed.contains_key(&sid));
}

#[test]
fn written_step_answers_hold_unsafe_words_and_accept_the_edit() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, ticket, sid, _rx) = codex_seat(dir.path());
    let id = open_ask(
        &mut d,
        sid,
        ticket,
        "Find the issuer ID",
        json!({"kind":"step","why":"Account setup."}),
    );
    let mut reply = pick(&id, "answer", "Issuer 17");
    reply.note = Some("extra".into());
    assert!(
        matches!(d.send_hand_answers(ticket, Uuid::new_v4(), vec![reply]), Response::Err { message } if message.contains("note"))
    );
    assert!(
        matches!(d.send_hand_answers(ticket, Uuid::new_v4(), vec![pick(&id, "answer", "/plan")]), Response::Err { message } if message.contains("command"))
    );
    let op = Uuid::new_v4();
    assert!(matches!(
        d.send_hand_answers(ticket, op, vec![pick(&id, "answer", "Issuer 17")]),
        Response::HandReceipt { .. }
    ));
    // A queued reply synced from an older writer is checked again at dispatch.
    d.board.ticket_mut(ticket).unwrap().open_hands[0].details.responses[0].text = "/plan".into();
    d.drain_hand_answers();
    assert_eq!(member_stamps(&d, ticket, op)[0].2, "unsafe_input");
    let mut corrected = pick(&id, "answer", "Issuer 18");
    corrected.revision = d.board.ticket(ticket).unwrap().open_hands[0].revision;
    assert!(matches!(
        d.send_hand_answers(ticket, Uuid::new_v4(), vec![corrected]),
        Response::HandReceipt { .. }
    ));
}

/// T-1606 review: a stock Codex seat whose relay takes typed input
/// (`bound_input`), on its original thread, idle with an empty composer.
fn bound_codex_seat(dir: &std::path::Path) -> (Daemon, Ulid, Uuid, std::sync::mpsc::Receiver<Msg>) {
    let (mut d, ticket, sid, rx) = codex_seat(dir);
    let s = &mut d.board.sessions[0];
    s.codex_generation = Some(1);
    s.observation_hold = false;
    let idle = SessionState::Idle { stop_reason: StopReason::EndTurn };
    s.set_state(idle.clone());
    d.machines.insert(sid, Machine::new(idle, now_ms()));
    d.codex_ready.insert(sid);
    d.codex_bound.insert(
        sid,
        crate::server::codex_input::Seat {
            thread: "original".into(),
            generation: 1,
            ..Default::default()
        },
    );
    (d, ticket, sid, rx)
}
/// Probe, park and drive one batch to the bound relay; the start it wrote.
fn bound_start(
    d: &mut Daemon,
    rx: &std::sync::mpsc::Receiver<Msg>,
    ticket: Ulid,
    sid: Uuid,
    op: Uuid,
) -> String {
    let batch = d.batch(ticket, op).unwrap();
    d.answer_probed(batch, Some("%1".into()), Probe::Pane("%1".into()));
    let at = now_ms() + 1;
    d.attached_at = at;
    d.screens.insert(
        "%1".into(),
        (
            at,
            mesimon_backend_tmux::InputScreen {
                lines: vec!["› Ask Codex to do anything".into()],
                cursor: Some((2, 0)),
            },
        ),
    );
    d.drive_codex_inputs(at);
    let mailbox = crate::agents::codex::dispatch::mailbox(
        &crate::agents::codex::snapshot_path(&d.paths, sid),
        1,
    );
    // The start is published once its intent is saved.
    while !mailbox.exists() {
        if let Msg::SessionsSaved(saved) = rx.recv_timeout(Duration::from_secs(5)).unwrap() {
            d.sessions_saved(saved);
        }
    }
    let request: crate::agents::codex::dispatch::Request =
        serde_json::from_str(&std::fs::read_to_string(&mailbox).expect("a bound start")).unwrap();
    let crate::agents::codex::dispatch::Action::Start { text, .. } = request.action else {
        panic!("not a start: {:?}", request.action)
    };
    text
}
fn answer(id: &str, kind: &str, text: &str, note: Option<&str>) -> AnswerInput {
    AnswerInput {
        id: id.into(),
        revision: 1,
        kind: kind.into(),
        text: text.into(),
        note: note.map(Into::into),
    }
}

#[test]
fn a_bound_codex_start_keeps_every_line_of_a_note_a_quoted_ask_and_a_batch() {
    let decision = json!({"kind":"decision","why":"Proof Friday.","options":["Matte","Gloss"]});
    for shape in ["note", "clarify", "batch"] {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let (mut d, ticket, sid, rx) = bound_codex_seat(dir.path());
        let stock = open_ask(&mut d, sid, ticket, "Which stock?", decision.clone());
        let copies = open_ask(
            &mut d,
            sid,
            ticket,
            "How many copies?",
            json!({"kind":"question","why":"Quote."}),
        );
        let answers = match shape {
            "note" => vec![answer(&stock, "answer", "Gloss", Some("The heavier card."))],
            "clarify" => vec![answer(&stock, "clarify", "Which printer?", None)],
            _ => vec![
                answer(&copies, "answer", "Two", None),
                answer(&stock, "answer", "Matte", Some("Soft touch.")),
            ],
        };
        let op = Uuid::new_v4();
        assert!(matches!(d.send_hand_answers(ticket, op, answers), Response::HandReceipt { .. }));
        let expected = match shape {
            "note" => format!("decision hand {stock}\n> Which stock?\n\nThe person chose:\nGloss\nNote: The heavier card."),
            "clarify" => format!("decision hand {stock} · revision 2\n> Which stock?\n\nThe person asks:\nWhich printer?\n\nUpdate this ask or withdraw it if resolved."),
            _ => format!("question hand {copies}\n> How many copies?\n\nThe person answers:\nTwo\n\ndecision hand {stock}\n> Which stock?\n\nThe person chose:\nMatte\nNote: Soft touch."),
        };
        assert_eq!(bound_start(&mut d, &rx, ticket, sid, op), expected, "{shape}");
        let key = mesimon_core::crownact::words_key(&expected);
        assert!(member_stamps(&d, ticket, op).iter().all(|(k, _, _)| *k == Some(key)), "{shape}");
    }
}

#[test]
fn a_refused_or_abandoned_bound_answer_reads_unknown_and_never_becomes_unsent_words() {
    for end in ["refused", "abandoned"] {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let (mut d, ticket, sid, rx) = bound_codex_seat(dir.path());
        let head = "71bc".repeat(10);
        let grant = format!("Release {head} to staging in job 73.");
        let id = open_ask(
            &mut d,
            sid,
            ticket,
            "May I release to staging?",
            json!({"kind":"decision","why":"CI passed.","options":[grant,"Hold staging"]}),
        );
        let op = Uuid::new_v4();
        assert!(matches!(
            d.send_hand_answers(ticket, op, vec![answer(&id, "answer", "Hold staging", None)]),
            Response::HandReceipt { .. }
        ));
        assert_eq!(bound_start(&mut d, &rx, ticket, sid, op), format!("decision hand {id}\n> May I release to staging?\n\nThe person chose:\nHold staging"));
        let delivery = d.board.sessions[0].codex_dispatch.expect("a bound dispatch out");
        if end == "refused" {
            let snapshot: crate::agents::codex::Snapshot = serde_json::from_value(json!({
                "session": sid, "generation": 1, "sequence": 2, "heartbeat_ms": now_ms(),
                "state": {"state":"idle","stop_reason":"end_turn"}, "turn_id": "turn",
                "turn_number": 1, "observation_hold": false, "thread_id": "original",
                "bound_input": true, "receipt": {"id": delivery, "outcome": "Refused"}
            }))
            .unwrap();
            assert!(d.codex_receipt(sid, &snapshot));
        } else {
            // The relay moved to another thread: its dispatch is abandoned.
            assert!(d.abandon_codex_dispatch(0, sid, None));
        }
        let rec = &d.board.sessions[0];
        assert!(rec.unsent.is_none(), "{end}: typed words leaked as unsent: {:?}", rec.unsent);
        assert!(rec.codex_dispatch.is_none() && !rec.pending_submit, "{end}");
        assert!(!d.owed.contains_key(&sid), "{end}");
        let hand = &d.board.ticket(ticket).unwrap().open_hands[0];
        assert_eq!(hand.status, "delivery_unknown", "{end}");
    }
}

/// T-1659: a Claude asker idle at its composer while a background task runs
/// takes the person's answer, as it takes a queued ask (T-599); a stop on a
/// limit still holds it.
#[test]
fn an_answer_reaches_an_asker_idle_on_background_tasks_but_not_one_stopped_on_a_limit() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, _, _rx) = daemon(dir.path());
    let s = &mut d.board.sessions[0];
    let (ticket, sid) = (s.ticket, s.id);
    s.claude_session_id = Some(Uuid::new_v4());
    s.pane_key = Some("%1".into());
    s.confidence = Confidence::High;
    d.board.tickets.push(worker_ticket(ticket, "REVIEW", "a"));
    d.queued.clear();
    let id = open_ask(&mut d, sid, ticket, "Which stock?", json!({"kind":"question","why":"w"}));
    let op = Uuid::new_v4();
    assert!(matches!(
        d.send_hand_answers(ticket, op, vec![answer(&id, "clarify", "Which printer?", None)]),
        Response::HandReceipt { .. }
    ));
    let b = d.batch(ticket, op).unwrap();
    let background = SessionState::Idle { stop_reason: StopReason::Background };
    d.board.sessions[0].set_state(background);
    assert!(!d.session_idle(sid), "the strict idle refuses a background wait");
    assert!(d.ready_for_answer(&b));
    d.board.sessions[0].set_state(SessionState::Throttled);
    assert!(!d.ready_for_answer(&b), "a limit holds the words");
    d.drain_hand_answers();
    assert!(!d.hand_workers.contains_key(&sid));
    d.board.sessions[0].set_state(SessionState::Idle { stop_reason: StopReason::Background });
    d.drain_hand_answers();
    assert_eq!(d.hand_workers.get(&sid), Some(&HandWorker::Probe(op)));
    assert_eq!(member_stamps(&d, ticket, op)[0].2, "queued");
}

#[test]
fn hand_v2_expired_local_submit_leaves_only_the_confirmed_resend() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, ticket, sid, _rx) = codex_seat(dir.path());
    let id = open_ask(&mut d, sid, ticket, "How many?", json!({"kind":"question","why":"Quote."}));
    let op = Uuid::new_v4();
    let input =
        AnswerInput { id, revision: 1, kind: "answer".into(), text: "Two".into(), note: None };
    assert!(matches!(d.send_hand_answers(ticket, op, vec![input]), Response::HandReceipt { .. }));
    d.answer_probed(d.batch(ticket, op).unwrap(), Some("%1".into()), Probe::Native);
    assert_eq!(d.mod_unhanded(sid).len(), 1);
    d.answer_attempts.insert(op, Instant::now() - Duration::from_secs(31));
    d.drain_hand_answers();
    assert_eq!(d.board.ticket(ticket).unwrap().open_hands[0].status, "delivery_unknown");
    assert!(d.mod_unhanded(sid).is_empty(), "expired Submit is still waiting to be pulled");
    let again = Uuid::new_v4();
    assert!(matches!(d.resend_answers(ticket, op, again, true), Response::HandReceipt { .. }));
    d.answer_probed(d.batch(ticket, again).unwrap(), Some("%1".into()), Probe::Native);
    assert_eq!(d.mod_unhanded(sid).len(), 1);
}

#[test]
fn a_hand_reserves_its_seat_against_every_board_sender_from_probe_to_receipt() {
    for road in ["hooks", "mod", "interrupted mod", "refused mod", "codex", "agy"] {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let (mut d, _, rx) = daemon(dir.path());
        let queued = d.queued.pop().unwrap();
        let rec = &mut d.board.sessions[0];
        let (ticket, sid) = (rec.ticket, rec.id);
        let key = Some("100:%1".to_owned());
        rec.pane_key = key.clone();
        rec.confidence = Confidence::High;
        rec.claude_session_id = Some(Uuid::new_v4());
        if road == "codex" {
            rec.kind = SessionKind::Codex;
            rec.codex_thread_id = Some("original".into());
        } else if road == "agy" {
            rec.kind = SessionKind::Agy;
            rec.agy_conversation_id = Some("a111".into());
        } else if road.ends_with("mod") {
            rec.road = Road::Mod;
            if road == "interrupted mod" {
                rec.set_state(SessionState::Idle { stop_reason: StopReason::Interrupted });
            }
            d.mod_next(sid, None, key.clone(), vec!["submit".into()]);
            if road == "refused mod" {
                d.crown_submit_refused.insert(sid);
            }
        }
        d.board.tickets.push(worker_ticket(ticket, "REVIEW", "a"));
        d.board.crown = Some(ticket);
        let mut batches = Vec::new();
        for reason in ["Which stock?", "Which printer?"] {
            let id =
                open_ask(&mut d, sid, ticket, reason, json!({"kind":"question","why":"Quote."}));
            let op = Uuid::new_v4();
            d.send_hand_answers(
                ticket,
                op,
                vec![answer(&id, "clarify", "For the label run?", None)],
            );
            let batch = d.batch(ticket, op).unwrap();
            assert_eq!(batch.words, format!("question hand {id} · revision 2\n> {reason}\n\nThe person asks:\nFor the label run?\n\nUpdate this ask or withdraw it if resolved."), "{road}");
            batches.push(batch);
        }
        let first = &batches[0];
        let second = &batches[1];
        d.park_ask(
            SeatKey::primary(ticket),
            QueuedSeat::Pane(sid),
            "check the proof".into(),
            Asker::Agent(Ulid::new()),
            false,
            false,
        )
        .unwrap();
        d.drain_hand_answers();
        assert_eq!(d.hand_workers.get(&sid), Some(&HandWorker::Probe(first.operation)), "{road}");
        let Msg::AnswerProbed(batch, pane, probe) =
            rx.recv_timeout(Duration::from_secs(3)).unwrap()
        else {
            panic!("expected the probe for {road}");
        };
        assert_eq!(matches!(probe, Probe::Native), road == "mod", "{road}");
        assert_eq!(d.crown_wake_blocked(ticket), Some(crownwake::WakeHold::Ack));
        assert!(!d.ready_for_answer(second));
        assert!(d.paste_template(ticket, "merged", Ack::PROMPT).is_err());
        assert!(d.codex_park(sid, ticket, "prompt", Ack::PROMPT, false).is_err());
        assert!(matches!(
            d.prompt_asking_session(ticket, &first.dest, "reply"),
            Response::Err { .. }
        ));
        d.queued.push(queued.clone());
        assert!(!d.queued_target_ready(&queued));
        assert!(matches!(d.send_queued_ask(SeatKey::primary(ticket)), Response::Err { .. }));
        assert_eq!(d.queued.pop().unwrap().queued_order, queued.queued_order);
        // Complete the probe with a physical target without relying on a race
        // between two tmux clients. Its worker completion stays in the mailbox.
        let native = road == "mod";
        d.finish_answer_probe(batch, pane, if native { probe } else { Probe::Pane("%1".into()) });
        assert_eq!(member_stamps(&d, ticket, first.operation)[0].2, "sending", "{road}");
        assert!(d.hand_input_reserved(sid));
        d.answer_evidence(sid, Some("wakeFor the label run?"), None, false);
        assert!(d.hand_input_reserved(sid));
        let physical = !native && road != "codex";
        if road == "codex" {
            assert_eq!(d.owed[&sid].hand_answer.as_ref().unwrap().0, first.operation);
        }
        if native {
            d.crown_submit_refused.insert(sid);
            assert!(!matches!(d.mod_next(sid, None, key.clone(), vec!["submit".into()]),
                Response::ModFrames { frames } if !frames.is_empty()));
            d.crown_submit_refused.remove(&sid);
            assert!(matches!(d.mod_next(sid, None, key, vec!["submit".into()]),
                Response::ModFrames { frames } if frames.len() == 1));
        }
        if road == "agy" {
            let mut frame =
                crate::server::queued_person_push_tests::prompt_frame(sid, Road::Hooks, "");
            frame.event = crate::agents::agy::PRE_INVOCATION.into();
            frame.pane = d.pane_of(sid);
            frame.payload =
                json!({"conversationId":"a111", "invocationNum":1, "lastUserInput":first.words});
            assert!(!d.take_hand_prompt(sid, &frame));
            frame.payload["invocationNum"] = json!(0);
            d.on_hook(frame);
            assert_eq!(d.queued.len(), 1, "the original first invocation keeps the held ask");
        } else {
            d.answer_evidence(sid, Some(&first.words), None, false);
        }
        assert_eq!(member_stamps(&d, ticket, first.operation)[0].2, "waiting");
        if physical {
            assert!(d.hand_input_reserved(sid), "receipt before worker return on {road}");
            let Msg::AnswerPasted(b, sent) = rx.recv_timeout(Duration::from_secs(3)).unwrap()
            else {
                panic!("missing physical completion");
            };
            d.answer_pasted(b, sent);
        } else if road == "codex" {
            d.cancel_codex_answer(first);
        }
        assert!(!d.hand_input_reserved(sid), "{road}");
        if road == "agy" {
            // The first invocation above started a real turn. The second answer
            // becomes eligible when the worker finishes it.
            assert!(!d.ready_for_answer(second));
            d.board.sessions[0].set_state(SessionState::Idle { stop_reason: StopReason::EndTurn });
        }
        assert!(d.ready_for_answer(second), "{road}");
    }
}

#[test]
fn unwinding_input_jobs_release_the_seat_and_an_old_completion_cannot_release_its_successor() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, ticket, sid, rx) = codex_seat(dir.path());
    let id =
        open_ask(&mut d, sid, ticket, "Which stock?", json!({"kind":"question","why":"Quote."}));
    let op = Uuid::new_v4();
    d.send_hand_answers(ticket, op, vec![answer(&id, "clarify", "Which printer?", None)]);
    let b = d.batch(ticket, op).unwrap();
    d.hand_workers.insert(sid, HandWorker::Probe(op));
    answer_worker(d.tx.clone(), Msg::AnswerProbed(b.clone(), b.pane.clone(), Probe::Busy), || {
        panic!("failed probe")
    });
    let Msg::AnswerProbed(batch, key, probe) = rx.recv_timeout(Duration::from_secs(3)).unwrap()
    else {
        panic!("probe")
    };
    d.finish_answer_probe(batch, key, probe);
    assert!(d.ready_for_answer(&b));
    d.hand_workers.insert(sid, HandWorker::Paste(op));
    answer_worker(d.tx.clone(), Msg::AnswerPasted(b.clone(), false), || panic!("failed paste"));
    let Msg::AnswerPasted(batch, sent) = rx.recv_timeout(Duration::from_secs(3)).unwrap() else {
        panic!("paste")
    };
    assert!(!sent);
    assert!(d.set_batch(&b, HandStatus::Queued, HandStatus::Sending, None));
    d.answer_attempts.insert(op, Instant::now() - Duration::from_secs(31));
    d.drain_hand_answers();
    assert_eq!(member_stamps(&d, ticket, op)[0].2, "delivery_unknown");
    assert!(d.hand_input_reserved(sid), "timeout while the paste worker is still out");
    assert!(!d.hand_input_reserved(Uuid::new_v4()), "only the target seat is held");
    d.answer_pasted(batch, sent);
    assert!(d.ready_for_answer(&b));
    let next = Uuid::new_v4();
    d.hand_workers.insert(sid, HandWorker::Probe(next));
    d.answer_pasted(b.clone(), true);
    d.finish_answer_probe(b, None, Probe::Busy);
    assert_eq!(d.hand_workers[&sid], HandWorker::Probe(next));
}

#[test]
fn a_crown_wake_uses_the_landing_sample_and_excludes_the_hand_until_its_own_receipt() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, crown, sid, _rx) = codex_seat(dir.path());
    d.board.crown = Some(crown);
    let worker = Ulid::new();
    d.board.tickets.push(worker_ticket(worker, "REVIEW", "b"));
    let id =
        open_ask(&mut d, sid, crown, "Which stock?", json!({"kind":"question","why":"Quote."}));
    let op = Uuid::new_v4();
    d.send_hand_answers(crown, op, vec![answer(&id, "clarify", "Which printer?", None)]);
    d.owe_wake(
        crown,
        SeatKey::primary(worker),
        WakeCause::Finished,
        None,
        None,
        Default::default(),
    );
    assert_eq!(d.wake_sample, Some(sid));
    d.drain_hand_answers();
    assert!(d.hand_workers.is_empty());
    let at = now_ms();
    let name = d.board.session(sid).unwrap().sid16();
    d.attached_at = at;
    d.screens.insert(
        name,
        (
            at,
            mesimon_backend_tmux::InputScreen {
                lines: vec!["› Ask Codex to do anything".into()],
                cursor: Some((2, 0)),
            },
        ),
    );
    // A physical worker may finish before the sample that was already in flight.
    d.crown_hand_sample = Some((sid, d.pane_gen));
    assert!(!d.drain_crown_wakes(Some(at)));
    assert!(!d.crown_wake_owed(sid));
    d.pane_gen += 1;
    assert!(d.drain_crown_wakes(Some(at)));
    assert!(d.crown_wake_owed(sid), "the fresh sample dispatches the wake on this pass");
    d.drain_hand_answers();
    assert!(d.hand_workers.is_empty());
    assert_eq!(member_stamps(&d, crown, op)[0].2, "queued");
}

fn mod_clarify(
    dir: &std::path::Path,
    plain: bool,
) -> (Daemon, Batch, std::sync::mpsc::Receiver<Msg>) {
    let (mut d, _, rx) = daemon(dir);
    let rec = &mut d.board.sessions[0];
    let (ticket, sid) = (rec.ticket, rec.id);
    rec.road = Road::Mod;
    rec.claude_session_id = Some(Uuid::new_v4());
    rec.pane_key = Some("100:%1".into());
    rec.confidence = Confidence::High;
    d.board.tickets.push(worker_ticket(ticket, "REVIEW", "a"));
    d.queued.clear();
    d.mod_next(sid, None, Some("100:%1".into()), vec!["submit".into()]);
    let id = if plain {
        let Response::AgentHandReceipt { id, .. } = d.raise_person_hand(
            &Principal::Agent { session: sid },
            sid,
            ticket,
            "Which stock?",
            now_ms(),
        ) else {
            panic!("plain hand")
        };
        id
    } else {
        open_ask(&mut d, sid, ticket, "Which stock?", json!({"kind":"question","why":"Print."}))
    };
    let op = Uuid::new_v4();
    let mut input = answer(&id, "clarify", "Which printer?", None);
    input.revision = d.board.ticket(ticket).unwrap().open_hands[0].revision;
    let response = d.send_hand_answers(ticket, op, vec![input]);
    assert!(matches!(response, Response::HandReceipt { .. }), "{response:?}");
    let b = d.batch(ticket, op).unwrap();
    (d, b, rx)
}

fn hand_submit_report(d: &mut Daemon, sid: Uuid, fid: &str, outcome: &str) {
    d.on_mod_submit(
        sid,
        &HookFrame {
            session: sid.to_string(),
            event: "ModSubmit".into(),
            reason: Some(fid.into()),
            pane: Some("100:%1".into()),
            road: Road::Mod,
            payload: json!({"outcome":outcome}),
        },
    );
}

fn take_hand_submit(d: &mut Daemon, b: &Batch) -> String {
    let sid = b.dest.session;
    let pane = d.board.session(sid).unwrap().pane_key.clone();
    d.answer_probed(b.clone(), pane.clone(), Probe::Native);
    let frames = d.mod_unhanded(sid);
    assert_eq!(frames.len(), 1);
    assert!(matches!(d.mod_next(sid, None, pane, vec!["submit".into()]),
        Response::ModFrames { frames } if frames.len() == 1));
    frames[0].clone()
}

#[test]
fn refused_hand_submit_releases_the_seat_and_fences_the_guarded_paste_retry() {
    for outcome in ["rejected", "dropped"] {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, b, rx) = mod_clarify(dir.path(), false);
        let sid = b.dest.session;
        let frame = take_hand_submit(&mut d, &b);
        hand_submit_report(&mut d, sid, &frame, outcome);
        assert!(!d.hand_input_reserved(sid), "{outcome} still holds input");
        assert!(!d.answer_attempts.contains_key(&b.operation));
        assert_eq!(member_stamps(&d, b.ticket, b.operation)[0], (None, None, "queued".into()));
        assert!(!d.submits_here(sid));
        assert!(d.ready_for_answer(&b));
        d.drain_hand_answers();
        let Msg::AnswerProbed(retry, pane, probe) =
            rx.recv_timeout(Duration::from_secs(3)).unwrap()
        else {
            panic!("expected guarded composer probe after {outcome}")
        };
        assert_eq!(retry.operation, b.operation);
        assert!(!matches!(probe, Probe::Native));
        d.finish_answer_probe(retry, pane, Probe::Pane("%1".into()));
        // Same operation, now owned by the physical worker. Neither a duplicate
        // refusal nor a late entered report owns this attempt.
        for old in [outcome, "entered"] {
            hand_submit_report(&mut d, sid, &frame, old);
            assert_eq!(member_stamps(&d, b.ticket, b.operation)[0].2, "sending");
        }
        d.answer_evidence(sid, Some(&b.words), None, false);
        assert_eq!(member_stamps(&d, b.ticket, b.operation)[0].2, "waiting");
    }
}

#[test]
fn unread_hand_submit_requires_explicit_resend_and_old_frame_cannot_settle_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, b, _rx) = mod_clarify(dir.path(), false);
    let sid = b.dest.session;
    let old = take_hand_submit(&mut d, &b);
    hand_submit_report(&mut d, sid, &old, "unread");
    assert_eq!(member_stamps(&d, b.ticket, b.operation)[0].2, "delivery_unknown");
    assert!(!d.hand_input_reserved(sid));
    assert!(d.submits_here(sid));
    d.drain_hand_answers();
    assert!(d.hand_workers.is_empty() && d.mod_unhanded(sid).is_empty());
    let op = Uuid::new_v4();
    assert!(matches!(d.resend_answers(b.ticket, b.operation, op, false), Response::Err { .. }));
    assert!(matches!(
        d.resend_answers(b.ticket, b.operation, op, true),
        Response::HandReceipt { .. }
    ));
    let next = d.batch(b.ticket, op).unwrap();
    let new = take_hand_submit(&mut d, &next);
    for outcome in ["rejected", "entered", "dropped"] {
        hand_submit_report(&mut d, sid, &old, outcome);
        assert_eq!(member_stamps(&d, b.ticket, op)[0].2, "sending");
        assert!(d.hand_input_reserved(sid) && d.submits_here(sid));
    }
    hand_submit_report(&mut d, sid, &new, "entered");
    assert_eq!(member_stamps(&d, b.ticket, op)[0].2, "waiting");
}

#[test]
fn crown_merge_preserves_one_notice_across_a_hand_reservation() {
    merge_during_hand(false);
}

#[test]
fn train_merge_preserves_one_notice_across_a_plain_hand_reservation() {
    merge_during_hand(true);
}

fn merge_during_hand(train: bool) {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, b, rx) = mod_clarify(dir.path(), train);
    let (ticket, sid) = (b.ticket, b.dest.session);
    let repo = d.paths.repo_root.clone();
    crate::testrepo::init(&repo, ".gitignore", ".mesimon/\n");
    let base = worktree::branch_tip(&repo, "main");
    crate::testrepo::run(&repo, &["checkout", "-qb", "topic"]);
    crate::testrepo::commit(&repo, "work.txt", "work", "work");
    let tip = worktree::branch_tip(&repo, "topic");
    crate::testrepo::run(&repo, &["checkout", "-q", "main"]);
    d.board.merge_into = MergeInto::Main;
    d.base_branch = Some("main".into());
    d.worktrees.insert(
        ticket,
        Binding::new(
            dir.path().join("topic"),
            "topic".into(),
            base.clone(),
            tip.clone(),
            BindingStatus::Attached,
        ),
    );
    d.wt_agg.insert(
        ticket,
        worktree::Aggregate {
            ahead: 1,
            tip: tip.clone(),
            base_tip: base.clone(),
            ..Default::default()
        },
    );
    let (socket, _peer) = UnixStream::pair().unwrap();
    let client = Arc::new(Mutex::new(socket));
    let crown_sid = Uuid::new_v4();
    if train {
        d.train.arm(&client, true);
        assert!(d.train_plan().merge.contains(&ticket));
    } else {
        let crown = Ulid::new();
        let mut t = worker_ticket(crown, "IN PROGRESS", "b");
        t.short_key = "T-2".into();
        d.board.tickets.push(t);
        d.board.crown = Some(crown);
        let mut s = d.board.sessions[0].clone();
        s.id = crown_sid;
        s.ticket = crown;
        d.board.sessions.push(s);
    }
    let crown_merge = |d: &mut Daemon| {
        let begun = d.handle_agent(
            crown_sid,
            Command::AgentMergeTicket { key: "T-1".into(), seen: Some(d.seen_token(ticket)) },
        );
        d.merge_to_end(begun)
    };
    let assert_held = |d: &mut Daemon| {
        if train {
            assert!(!d.train_pass(), "train acted while the plain clarify owned the seat");
            assert_eq!(d.train_seat(ticket), Seat::Busy);
        } else {
            let r = crown_merge(d);
            assert!(matches!(&r, Response::Err { message } if message.contains("hand")), "{r:?}");
        }
        assert_eq!(worktree::branch_tip(&repo, "main"), base);
        assert!(d.mod_unhanded(sid).is_empty());
    };
    d.drain_hand_answers();
    assert_eq!(d.hand_workers[&sid], HandWorker::Probe(b.operation));
    assert_held(&mut d);
    let Msg::AnswerProbed(batch, pane, probe) = rx.recv_timeout(Duration::from_secs(3)).unwrap()
    else {
        panic!("expected hand probe")
    };
    d.finish_answer_probe(batch, pane.clone(), probe);
    let frame = d.mod_unhanded(sid)[0].clone();
    assert!(matches!(d.mod_next(sid, None, pane, vec!["submit".into()]),
        Response::ModFrames { frames } if frames.len() == 1));
    assert_held(&mut d);
    hand_submit_report(&mut d, sid, &frame, "entered");
    assert_eq!(member_stamps(&d, ticket, b.operation)[0].2, "waiting");
    if train {
        assert!(d.train_pass(), "a settled plain clarify lets the train merge");
        d.merge_to_end(Response::Ok);
        d.train_pass();
    } else {
        let r = crown_merge(&mut d);
        assert!(matches!(&r, Response::AgentMerged { notice, .. } if notice == "sent"), "{r:?}");
        assert!(matches!(crown_merge(&mut d), Response::Err { .. }));
    }
    assert_eq!(worktree::branch_tip(&repo, "main"), tip);
    let owed = &d.owed[&sid];
    assert!(owed.notice && owed.asked == Some(TurnAsk::Merge));
    let notice = owed.frame.clone().unwrap();
    assert_eq!(d.mod_unhanded(sid), vec![notice.clone()]);
    let pane = d.board.session(sid).unwrap().pane_key.clone();
    assert!(matches!(d.mod_next(sid, Some(frame), pane.clone(), vec!["submit".into()]),
        Response::ModFrames { frames } if frames.len() == 1 && frames[0]["id"] == notice));
    assert!(matches!(d.mod_next(sid, Some(notice), pane, vec!["submit".into()]), Response::Ok));
}

#[test]
fn held_crown_head_allows_a_hand_until_confirmed_for_idle() {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, b, _rx) = mod_clarify(dir.path(), false);
    let sid = b.dest.session;
    let crown = Ulid::new();
    d.park_ask(
        SeatKey::primary(b.ticket),
        QueuedSeat::Pane(sid),
        "/clear".into(),
        Asker::Agent(crown),
        false,
        false,
    )
    .unwrap();
    assert!(d.ready_for_answer(&b), "a held crown ask cannot reserve the composer");
    d.queued[0].sends = true;
    d.queued[0].held = Some("agent asked");
    assert!(d.ready_for_answer(&b), "the question holds even a sendable ask");
    d.hand_workers.insert(sid, HandWorker::Probe(b.operation));
    assert!(matches!(
        d.confirm_queued_ask(SeatKey::primary(b.ticket), "/clear", false, false, Deliver::Idle),
        Response::Queued { .. }
    ));
    d.finish_answer_probe(b.clone(), d.pane_of(sid), Probe::Native);
    assert_eq!(member_stamps(&d, b.ticket, b.operation)[0].2, "queued");
    assert!(!d.ready_for_answer(&b), "confirmed idle send has priority");
    let head = &mut d.queued[0];
    head.by = None;
    head.from_board = Some(peer::FromBoard {
        name: "peer".into(),
        path: "/peer".into(),
        words: "hello".into(),
        reply: false,
        assistant: None,
    });
    assert!(!d.ready_for_answer(&b), "deliverable peer head");
    let tail = d.queued[0].clone();
    d.queued[0].sends = false;
    d.queued.push(tail);
    assert!(d.ready_for_answer(&b), "the deliverable peer tail must wait for its head");
    d.queued[0].from_board = None;
    d.queued[0].held = Some("agent asked");
    assert!(!d.ready_for_answer(&b), "a person's held words keep priority");
}

#[test]
fn held_crown_words_survive_only_the_hand_answers_own_prompt() {
    for road in [
        "entered first",
        "prompt first",
        "native entered first",
        "native prompt first",
        "hooks paste",
        "hooks paste 2.1.346",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, b, _rx) = mod_clarify(dir.path(), false);
        let sid = b.dest.session;
        if road.starts_with("native") {
            d.board.sessions[0].native = true;
            d.board.sessions[0].argv.push("--settings".into());
        }
        let key = d.pane_of(sid);
        let mut prompt =
            crate::server::queued_person_push_tests::prompt_frame(sid, Road::Mod, &b.words);
        prompt.pane = key.clone();
        let frame = if road.starts_with("hooks paste") {
            d.board.sessions[0].road = Road::Hooks;
            prompt.road = Road::Hooks;
            prompt.payload["prompt"] = if road == "hooks paste 2.1.346" {
                json!(format!(
                    "\n\n<pasted_content id=\"19e3\">\n{}\n</pasted_content id=\"19e3\">\n",
                    b.words
                ))
            } else {
                json!(format!("<pasted_content id=x>\n{}\n</pasted_content>", b.words))
            };
            d.answer_probed(b.clone(), key, Probe::Pane("%1".into()));
            None
        } else {
            Some(take_hand_submit(&mut d, &b))
        };
        d.park_ask(
            SeatKey::primary(b.ticket),
            QueuedSeat::Pane(sid),
            "review the proof".into(),
            Asker::Agent(Ulid::new()),
            false,
            false,
        )
        .unwrap();
        if road.ends_with("entered first") {
            hand_submit_report(&mut d, sid, frame.as_ref().unwrap(), "entered");
        }
        let submit_prompt = |d: &mut Daemon| {
            if prompt.road == Road::Mod {
                d.on_mod_hook(prompt.clone());
            } else {
                d.on_hook(prompt.clone());
            }
        };
        submit_prompt(&mut d);
        if road.ends_with("prompt first") {
            hand_submit_report(&mut d, sid, frame.as_ref().unwrap(), "entered");
        }
        assert_eq!(member_stamps(&d, b.ticket, b.operation)[0].2, "waiting", "{road}");
        assert_eq!(d.queued.len(), 1, "{road}");
        submit_prompt(&mut d);
        assert!(d.queued.is_empty(), "identical personal prompt on {road}");
    }
}

#[test]
fn earlier_crown_hand_can_be_asked_again_after_a_second_clear() {
    for withdraw in [true, false] {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let (mut d, t, sid, _rx) = codex_seat(dir.path());
        d.board.crown = Some(t);
        let spec = json!({"kind":"decision","why":"First line\nSecond line","options":["Build","Skip"],"recommend":"Skip","url":"https://example.org/a","context_url":"https://example.org/b"});
        let id = open_ask(&mut d, sid, t, "Build?", spec.clone());
        d.board.ticket_mut(t).unwrap().open_hands[0].at_ms = 1000;
        let edit = |rev| {
            serde_json::from_value::<HandEdit>(json!({"operation":Uuid::new_v4(),"revision":rev,"ask": if withdraw {serde_json::Value::Null} else {spec.clone()}})).unwrap()
        };
        for (rev, thread) in [(1, "B"), (2, "C")] {
            d.board.sessions[0].codex_thread_id = Some(thread.into());
            let refused = d.typed_hand(sid, t, Some(id.clone()), "Shipped.".into(), edit(rev));
            assert!(
                matches!(refused,Response::Err{ref message} if message=="this conversation neither raised the ask nor received the person’s question on it"),
                "{refused:?}"
            );
            let op = Uuid::new_v4();
            let mut input = answer(&id, "clarify", "was it merged and shipped already?", None);
            input.revision = rev;
            assert!(matches!(
                d.send_hand_answers(t, op, vec![input.clone()]),
                Response::HandReceipt { .. }
            ));
            let b = d.batch(t, op).unwrap();
            assert_eq!(b.dest.conversation, thread);
            assert_eq!(b.words,format!("From a previous conversation · decision hand {id} · revision {}\nRaised 1970-01-01 00:00:01 UTC\n> Build?\n> Why: First line\n> Second line\n> 1. Build\n> 2. Skip\n> Recommended: Skip\n> Link: https://example.org/a\n> Context: https://example.org/b\n\nThe person asks:\nwas it merged and shipped already?\n\nUpdate this ask or withdraw it if resolved.",rev+1));
            d.answer_probed(b.clone(), Some("%1".into()), Probe::Pane("%1".into()));
            d.answer_evidence(sid, Some(&b.words), None, false);
            d.cancel_codex_answer(&b);
            let h = &d.board.ticket(t).unwrap().open_hands[0];
            assert!(h.waiting());
            assert!(!d.hand_rule(t, h).asks_again());
            input.revision += 1;
            assert!(matches!(
                d.send_hand_answers(t, Uuid::new_v4(), vec![input]),
                Response::Err { .. }
            ));
        }
        let Response::HandReceipt { receipt } =
            d.typed_hand(sid, t, Some(id.clone()), "Shipped.".into(), edit(3))
        else {
            panic!("edit")
        };
        assert_eq!(receipt.id, id);
        assert_eq!(receipt.status, if withdraw { "withdrawn" } else { "renewed" });
        if !withdraw {
            let h = &d.board.ticket(t).unwrap().open_hands[0];
            assert_eq!(h.conversation, "C");
            assert_eq!(h.history[0].conversation, "original");
        }
    }
}

#[test]
fn earlier_crown_batch_quotes_only_old_members_and_keeps_the_persons_order() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, t, sid, _rx) = codex_seat(dir.path());
    d.board.crown = Some(t);
    let stock = open_ask(
        &mut d,
        sid,
        t,
        "Stock?",
        json!({"kind":"decision","why":"Print.","options":["Gloss","Matte"]}),
    );
    let step = open_ask(&mut d, sid, t, "Sign?", json!({"kind":"step","why":"Press."}));
    let question = open_ask(&mut d, sid, t, "How many?", json!({"kind":"question","why":"Cost."}));
    d.board.sessions[0].codex_thread_id = Some("B".into());
    let current = open_ask(&mut d, sid, t, "Where?", json!({"kind":"question","why":"Delivery."}));
    let op = Uuid::new_v4();
    let inputs = vec![
        answer(&step, "done", "I’ve done it", Some("In blue.")),
        answer(&current, "answer", "London", None),
        answer(&stock, "answer", "Gloss", Some("White.")),
        answer(&question, "answer", "Two", None),
    ];
    assert!(matches!(d.send_hand_answers(t, op, inputs), Response::HandReceipt { .. }));
    let b = d.batch(t, op).unwrap();
    assert_eq!(b.words.matches("From a previous conversation").count(), 3);
    assert!(b.words.contains(&format!("The person reports:\nI’ve done it\nNote: In blue.\n\nquestion hand {current}\n> Where?\n\nThe person answers:\nLondon\n\nFrom a previous conversation · decision")));
    assert!(b.words.contains(
        "The person chose:\nGloss\nNote: White.\n\nFrom a previous conversation · question"
    ));
    assert!(b.words.ends_with("The person answers:\nTwo"));
    d.answer_probed(b.clone(), Some("%1".into()), Probe::Pane("%1".into()));
    let stamps = member_stamps(&d, t, op);
    assert_eq!(stamps.len(), 4);
    assert!(stamps.iter().all(|stamp| stamp.1.is_some() && stamp.1 == stamps[0].1));
    d.answer_evidence(sid, Some(&b.words), None, false);
    let ticket = d.board.ticket(t).unwrap();
    assert!(ticket.open_hands.is_empty());
    let sent = mesimon_core::person_hand::delivered_to(&[], &ticket.closed_hands, sid);
    assert_eq!(sent[0].shown, "I’ve done it\nNote: In blue.\nLondon\nGloss\nNote: White.\nTwo");
}

#[test]
fn earlier_crown_reply_stays_pinned_across_sleep_clear_and_uncrowning() {
    for change in ["clear", "uncrown", "wake"] {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let (mut d, t, sid, _rx) = codex_seat(dir.path());
        d.board.crown = Some(t);
        let id = open_ask(&mut d, sid, t, "Sign?", json!({"kind":"step","why":"Press."}));
        let awake = d.board.sessions[0].state.clone();
        d.board.sessions[0].codex_thread_id = Some("B".into());
        d.board.sessions[0].state = SessionState::Sleeping;
        let op = Uuid::new_v4();
        assert!(matches!(
            d.send_hand_answers(t, op, vec![answer(&id, "answer", "Signed", None)]),
            Response::HandReceipt { .. }
        ));
        d.drain_hand_answers();
        assert!(d.batch_at(t, op, HandStatus::Queued));
        let b = d.batch(t, op).unwrap();
        assert!(b.words.ends_with("The person reports:\nSigned"));
        d.board.sessions[0].state = awake;
        match change {
            "clear" => d.board.sessions[0].codex_thread_id = Some("C".into()),
            "uncrown" => d.board.crown = None,
            _ => {}
        }
        d.answer_probed(b, Some("%1".into()), Probe::Pane("%1".into()));
        if change == "wake" {
            assert!(d.batch_at(t, op, HandStatus::Sending));
        } else {
            d.drain_hand_answers();
            assert!(d.batch_at(t, op, HandStatus::AskerUnavailable));
            assert_eq!(d.batch(t, op).unwrap().dest.conversation, "B");
        }
    }
}

#[test]
fn earlier_crown_maximum_step_batch_fits_the_hook_frame_without_clipping() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, t, sid, _rx) = codex_seat(dir.path());
    d.board.crown = Some(t);
    let url = format!("https://{}", "x".repeat(2040));
    let text = "x".repeat(8192);
    let mut inputs = Vec::new();
    for i in 0..mesimon_core::person_hand::MAX_OPEN {
        let id = open_ask(
            &mut d,
            sid,
            t,
            &format!("{i}{}", "z".repeat(511)),
            json!({
                "kind":"step","why":format!("x{}","\n".repeat(1023)),"url":url,"context_url":url
            }),
        );
        inputs.push(answer(&id, "answer", &text, None));
    }
    d.board.sessions[0].codex_thread_id = Some("B".into());
    let mut over = inputs.clone();
    over[8].text.push('x');
    assert!(matches!(d.send_hand_answers(t, Uuid::new_v4(), over), Response::Err { .. }));
    let op = Uuid::new_v4();
    assert!(matches!(d.send_hand_answers(t, op, inputs), Response::HandReceipt { .. }));
    let b = d.batch(t, op).unwrap();
    assert_eq!(b.words.matches(&text).count(), 9);
    assert_eq!(b.words.matches(&url).count(), 18);
    assert!(b.words.len() < 9 * 20 * 1024);
    assert!(
        json!({"prompt":b.words}).to_string().len() < crate::ingest::HOOK_FRAME_MAX_BYTES as usize
    );
}

/// T-2032: each agent of a ticket is answered past the other's queued words,
/// and never past its own.
#[test]
fn an_answer_waits_only_for_words_queued_at_its_own_asker() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, _, _rx) = daemon(dir.path());
    let s = &mut d.board.sessions[0];
    let (ticket, primary, helper) = (s.ticket, s.id, Uuid::new_v4());
    s.claude_session_id = Some(primary);
    s.pane_key = Some("%1".into());
    s.confidence = Confidence::High;
    s.set_state(SessionState::Idle { stop_reason: StopReason::EndTurn });
    let mut second = s.clone();
    second.id = helper;
    second.role = Some("Review".into());
    second.claude_session_id = Some(helper);
    second.pane_key = Some("%2".into());
    d.board.sessions.push(second);
    d.board.tickets.push(worker_ticket(ticket, "REVIEW", "a"));
    let mut queued = d.queued.pop().unwrap();
    d.queued.clear();
    for (asker, other) in [(primary, helper), (helper, primary)] {
        let hand =
            open_ask(&mut d, asker, ticket, "Which stock?", json!({"kind":"question","why":"w"}));
        let op = Uuid::new_v4();
        let sent = d.send_hand_answers(ticket, op, vec![answer(&hand, "clarify", "Why?", None)]);
        assert!(matches!(sent, Response::HandReceipt { .. }), "{sent:?}");
        let b = d.batch(ticket, op).unwrap();
        assert_eq!(b.dest.session, asker);
        for (at, ready) in [(other, true), (asker, false)] {
            queued.seat = QueuedSeat::Pane(at);
            queued.helper = d.board.session(at).and_then(HelperSlot::of);
            d.queued = vec![queued.clone()];
            assert_eq!(d.ready_for_answer(&b), ready, "words at {at}, the answer for {asker}");
        }
        d.queued.clear();
    }
}

/// T-2076's seat: a Claude asker in a turn, on the hook set, under a mod,
/// under a mod beside a permission-only hook set (`native`), or under a mod
/// beside the whole hook set, whose frames the hook set still sends.
fn busy_seat(
    dir: &std::path::Path,
    road: &str,
) -> (Daemon, Ulid, Uuid, std::sync::mpsc::Receiver<Msg>) {
    let (mut d, _, rx) = daemon(dir);
    let rec = &mut d.board.sessions[0];
    let (ticket, sid) = (rec.ticket, rec.id);
    let key = Some("100:%1".to_owned());
    rec.pane_key = key.clone();
    rec.confidence = Confidence::High;
    rec.claude_session_id = Some(Uuid::new_v4());
    rec.set_state(SessionState::Running);
    if road != "hooks" {
        rec.road = Road::Mod;
        rec.native = road == "native";
        if road != "mod" {
            rec.argv.push("--settings".into());
        }
        d.mod_next(sid, None, key, vec!["submit".into(), "fill".into()]);
    }
    d.board.tickets.push(worker_ticket(ticket, "REVIEW", "a"));
    d.queued.clear();
    (d, ticket, sid, rx)
}

/// The asker's own report of a prompt, by the road its frames come on.
fn hear_prompt(d: &mut Daemon, sid: Uuid, words: &str) {
    let by_mod = d.board.session(sid).unwrap().frames_by_mod();
    let road = if by_mod { Road::Mod } else { Road::Hooks };
    let mut frame = crate::server::queued_person_push_tests::prompt_frame(sid, road, words);
    frame.pane = d.pane_of(sid);
    if by_mod {
        d.on_mod_hook(frame);
    } else {
        d.on_hook(frame);
    }
}

/// The next report of an answer's probe or paste. A prompt heard at an
/// idle seat starts readers of its own, whose reports are not this test's.
fn next_answer_job(rx: &std::sync::mpsc::Receiver<Msg>) -> Msg {
    loop {
        let msg = rx.recv_timeout(Duration::from_secs(3)).expect("an answer's worker reports");
        if matches!(msg, Msg::AnswerProbed(..) | Msg::AnswerPasted(..)) {
            return msg;
        }
    }
}

fn closed_status(d: &Daemon, ticket: Ulid, hand: &str) -> Option<String> {
    let t = d.board.ticket(ticket).unwrap();
    t.closed_hands.iter().find(|c| c.hand.id == hand).map(|c| c.hand.status.to_string())
}

/// T-2076: twelve answers sat `queued` for half an hour at a crown that
/// never idled: its Stop was held for async hooks, peer asks went into the
/// running turn, and Claude Code began the next turn from its own queue. An
/// answer now goes into the running turn by the pane, one after another in
/// the person's order, on every Claude road, and the seat's `queued` counts
/// them while they wait.
#[test]
fn every_queued_answer_reaches_an_asker_that_never_idles() {
    for road in ["hooks", "mod", "native", "mod beside the hook set"] {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let (mut d, ticket, sid, rx) = busy_seat(dir.path(), road);
        let key = SeatKey::primary(ticket);
        // The turn's Stop is held for async hooks: the board reads the turn
        // still running, with the agent at its composer.
        let stop = Signal::Stop {
            stop_hook_active: false,
            has_agent_id: false,
            blocking_tasks: false,
            monitoring_tasks: false,
            teammates: 0,
        };
        let frame = HookFrame {
            session: sid.to_string(),
            event: "Stop".into(),
            reason: None,
            pane: d.pane_of(sid),
            road: Road::Hooks,
            payload: json!({}),
        };
        d.hold_async_stop(sid, stop, &frame, None, now_ms());
        assert!(d.async_stop_pending(sid), "{road}");
        let mut sent = Vec::new();
        for (i, reason) in ["Which stock?", "Which printer?", "Which ink?"].into_iter().enumerate()
        {
            let hand =
                open_ask(&mut d, sid, ticket, reason, json!({"kind":"question","why":"Quote."}));
            let op = Uuid::new_v4();
            let reply = d.send_hand_answers(
                ticket,
                op,
                vec![answer(&hand, "answer", &format!("Answer {i}"), None)],
            );
            assert!(matches!(reply, Response::HandReceipt { .. }), "{road}: {reply:?}");
            sent.push((hand, op));
            // The drain reads `queued_ms`: the person's order is the clock's.
            std::thread::sleep(Duration::from_millis(2));
        }
        // A linked board's ask waits for this seat's idle beside them.
        d.park_ask(key, QueuedSeat::Pane(sid), "peer words".into(), Asker::Person, false, false)
            .unwrap();
        d.queued[0].from_board = Some(peer::FromBoard {
            name: "peer".into(),
            path: "/peer".into(),
            words: "peer words".into(),
            reply: false,
            assistant: None,
        });
        assert_eq!(d.seat_before(key).unwrap().queued, 4, "{road}: three answers and one ask");
        let mut delivered = Vec::new();
        for (n, (hand, op)) in sent.iter().enumerate() {
            let words = d.batch(ticket, *op).unwrap().words;
            // The second answer meets a brief idle another prompt takes.
            let idle_race = n == 1;
            if idle_race {
                d.board.sessions[0]
                    .set_state(SessionState::Idle { stop_reason: StopReason::EndTurn });
                // The peer's ask is the idle queue's, and this pass is the
                // answer's alone.
                d.queued[0].held = Some("agent asked");
            }
            d.drain_hand_answers();
            assert_eq!(
                d.hand_workers.get(&sid),
                Some(&HandWorker::Probe(*op)),
                "{road}: answer {n} is probed in the person's order"
            );
            let Msg::AnswerProbed(batch, pane, probe) = next_answer_job(&rx) else {
                panic!("{road}: expected the probe of answer {n}");
            };
            let submits = idle_race && road != "hooks";
            assert_eq!(matches!(probe, Probe::Native), submits, "{road}: answer {n}");
            if submits {
                // Its `submit` is queued, and a turn begins before the
                // bridge takes it: Claude Code's own queued prompt.
                d.finish_answer_probe(batch, pane.clone(), probe);
                assert_eq!(member_stamps(&d, ticket, *op)[0].2, "sending", "{road}");
                d.board.sessions[0].set_state(SessionState::Running);
                assert!(
                    !matches!(d.mod_next(sid, None, pane, vec!["submit".into(), "fill".into()]),
                        Response::ModFrames { frames } if !frames.is_empty()),
                    "{road}: a submit into a running turn is held to its end, so none is handed"
                );
                d.drain_hand_answers();
                assert_eq!(
                    member_stamps(&d, ticket, *op)[0],
                    (None, None, "queued".into()),
                    "{road}: taken back whole"
                );
                assert!(d.mod_unhanded(sid).is_empty(), "{road}: and its frame with it");
                let Msg::AnswerProbed(batch, pane, probe) = next_answer_job(&rx) else {
                    panic!("{road}: expected the pane probe of answer {n}");
                };
                assert!(!matches!(probe, Probe::Native), "{road}");
                d.finish_answer_probe(batch, pane, Probe::Pane("%1".into()));
            } else {
                d.board.sessions[0].set_state(SessionState::Running);
                d.finish_answer_probe(batch, pane, Probe::Pane("%1".into()));
            }
            assert_eq!(member_stamps(&d, ticket, *op)[0].2, "sending", "{road}: answer {n}");
            assert_eq!(d.seat_before(key).unwrap().queued, 4 - n, "{road}: answer {n} going in");
            // No later answer goes while this one is out.
            d.drain_hand_answers();
            assert_eq!(d.hand_workers.get(&sid), Some(&HandWorker::Paste(*op)), "{road}");
            if road == "native" {
                // That road sends no prompt frame into a running turn: the
                // transcript's queue is the receipt (T-2080).
                let b = d.batch(ticket, *op).unwrap();
                d.answer_enqueued(&b);
            } else {
                hear_prompt(&mut d, sid, &words);
            }
            assert_eq!(closed_status(&d, ticket, hand).as_deref(), Some("delivered"), "{road}");
            delivered.push(words);
            let Msg::AnswerPasted(b, pasted) = next_answer_job(&rx) else {
                panic!("{road}: missing the paste's completion of answer {n}");
            };
            d.answer_pasted(b, pasted);
            d.board.sessions[0].set_state(SessionState::Running);
            if idle_race {
                d.queued[0].held = None;
            }
        }
        assert_eq!(delivered.len(), 3, "{road}");
        for (i, words) in delivered.iter().enumerate() {
            assert!(words.ends_with(&format!("Answer {i}")), "{road}: {words}");
        }
        assert!(d.board.ticket(ticket).unwrap().open_hands.is_empty(), "{road}");
        assert_eq!(d.queued.len(), 1, "{road}: the peer's ask still waits for the idle");
        assert_eq!(d.seat_before(key).unwrap().queued, 1, "{road}");
    }
}

/// T-2080: the native road's receipt for an answer a running turn takes is
/// Claude Code's own queue, read off the transcript. It is this send's
/// alone, it ends the wait at once, and where the words go on to begin a
/// turn, that turn's prompt frame is no second prompt.
#[test]
fn a_native_answer_is_received_from_the_transcripts_queue() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, ticket, sid, rx) = busy_seat(dir.path(), "native");
    d.board.crown = Some(ticket);
    d.crown_cause = None;
    let log = dir.path().join("conversation.jsonl");
    std::fs::write(&log, "").unwrap();
    let hand = open_ask(&mut d, sid, ticket, "Which stock?", json!({"kind":"question","why":"w"}));
    let op = Uuid::new_v4();
    d.send_hand_answers(ticket, op, vec![answer(&hand, "answer", "Matte", None)]);
    d.drain_hand_answers();
    let Msg::AnswerProbed(batch, pane, _) = next_answer_job(&rx) else { panic!("the probe") };
    d.finish_answer_probe(batch, pane, Probe::Pane("%1".into()));
    let b = d.batch(ticket, op).unwrap();
    let receipt = Arc::downgrade(&d.hand_prompts[0].awaited);
    let queue = crate::agents::claude::tail::Enqueued::from_end(log.clone());
    follow_enqueue(queue, b.clone(), receipt.clone(), d.tx.clone());
    let content = format!("<pasted_content id=\"1\">\n{}\n</pasted_content id=\"1\">", b.words);
    let row = json!({"type":"queue-operation","operation":"enqueue","content":content});
    std::fs::write(&log, format!("{row}\n")).unwrap();
    let heard = loop {
        match rx.recv_timeout(Duration::from_secs(3)).expect("the queue is reported") {
            Msg::AnswerEnqueued(b) => break b,
            _ => continue,
        }
    };
    // From a pane the seat has left, it is no receipt.
    let mut stale = heard.clone();
    stale.pane = Some("100:%9".into());
    d.answer_enqueued(&stale);
    assert_eq!(closed_status(&d, ticket, &hand), None);

    d.answer_enqueued(&heard);
    assert_eq!(closed_status(&d, ticket, &hand).as_deref(), Some("delivered"));
    assert_eq!(receipt.strong_count(), 0, "and its reader ends");
    assert_eq!(d.crown_cause, Some(mesimon_core::crownact::Cause::Person));
    // No tool step was left: the words begin the next turn.
    let before = d.prompts_heard.get(&sid).copied();
    hear_prompt(&mut d, sid, &content);
    assert_eq!(d.prompts_heard.get(&sid).copied(), before, "the answer's own frame");
    hear_prompt(&mut d, sid, &content);
    assert_ne!(d.prompts_heard.get(&sid).copied(), before, "the same words typed are a prompt");
}

/// T-2076: what an answer into a running turn never does. A dialog or a
/// question takes the Enter as its answer, Codex and agy give such words no
/// receipt, and a limit holds them as it always did.
#[test]
fn an_answer_waits_where_a_running_turn_cannot_take_its_keys() {
    for case in ["dialog", "question", "codex", "agy", "limit", "running"] {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let (mut d, ticket, sid, _rx) = busy_seat(dir.path(), "hooks");
        let rec = &mut d.board.sessions[0];
        match case {
            "dialog" => {
                rec.set_state(SessionState::RequiresAction { reason: Reason::Permission });
            }
            "question" => rec.set_state(SessionState::RequiresAction { reason: Reason::Question }),
            "codex" => {
                rec.kind = SessionKind::Codex;
                rec.codex_thread_id = Some("original".into());
            }
            "agy" => {
                rec.kind = SessionKind::Agy;
                rec.agy_conversation_id = Some("a111".into());
            }
            "limit" => rec.set_state(SessionState::Throttled),
            _ => {}
        }
        let hand =
            open_ask(&mut d, sid, ticket, "Which stock?", json!({"kind":"question","why":"w"}));
        let op = Uuid::new_v4();
        let reply = d.send_hand_answers(ticket, op, vec![answer(&hand, "answer", "Matte", None)]);
        assert!(matches!(reply, Response::HandReceipt { .. }), "{case}: {reply:?}");
        let b = d.batch(ticket, op).unwrap();
        assert_eq!(d.ready_for_answer(&b), case == "running", "{case}");
        d.drain_hand_answers();
        assert_eq!(d.hand_workers.contains_key(&sid), case == "running", "{case}");
        assert_eq!(member_stamps(&d, ticket, op)[0].2, "queued", "{case}");
        assert_eq!(d.seat_before(SeatKey::primary(ticket)).unwrap().queued, 1, "{case}");
    }
}

/// T-2076: the crown's reads count an answer its seat has not got. The
/// board's row, the ticket's own read and a refusal's seat facts agree.
#[test]
fn the_crowns_reads_count_an_answer_still_waiting() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, ticket, sid, _rx) = busy_seat(dir.path(), "hooks");
    d.board.sessions[0].set_state(SessionState::RequiresAction { reason: Reason::Permission });
    let key = SeatKey::primary(ticket);
    let row = |d: &Daemon| {
        let board = d.agent_board_view(ticket, true);
        board
            .tickets
            .iter()
            .find(|t| t.key == d.board.ticket(ticket).unwrap().short_key)
            .unwrap()
            .queued
    };
    assert_eq!((row(&d), d.seat_before(key).unwrap().queued), (None, 0));
    let hand = open_ask(&mut d, sid, ticket, "Which stock?", json!({"kind":"question","why":"w"}));
    let op = Uuid::new_v4();
    d.send_hand_answers(ticket, op, vec![answer(&hand, "answer", "Matte", None)]);
    assert_eq!((row(&d), d.seat_before(key).unwrap().queued), (Some(1), 1));
    let mut view = d.agent_ticket_view(ticket).unwrap();
    d.crown_reads(&mut view, ticket, false);
    assert_eq!(view.queued, Some(1));
    // Lowered by the person, it waits no longer.
    let b = d.batch(ticket, op).unwrap();
    assert!(d.set_batch(&b, HandStatus::Queued, HandStatus::DeliveryUnknown, None));
    assert_eq!((row(&d), d.seat_before(key).unwrap().queued), (None, 0));
}

#[test]
fn a_late_exact_receipt_retires_the_original_paste_and_cancels_recovery() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, ticket, sid, _rx) = busy_seat(dir.path(), "hooks");
    let hand =
        open_ask(&mut d, sid, ticket, "Which stock?", json!({"kind":"question","why":"Quote."}));
    let op = Uuid::new_v4();
    d.send_hand_answers(ticket, op, vec![answer(&hand, "answer", "Matte", None)]);
    let batch = d.batch(ticket, op).unwrap();
    d.answer_probed(batch, d.pane_of(sid), Probe::Pane("%1".into()));
    let p = d.hand_prompts.iter_mut().find(|p| p.batch.operation == op).unwrap();
    p.pasted = Some(submission::Target::new(d.board.session(sid).unwrap()));
    p.sent = Instant::now() - ANSWER_WINDOW - Duration::from_millis(1);
    let b = p.batch.clone();
    d.answer_pasted(b.clone(), false);
    let mut frame =
        crate::server::queued_person_push_tests::prompt_frame(sid, Road::Hooks, &b.words);
    frame.pane = d.pane_of(sid);
    assert!(!d.hand_input_allowed(ticket, op));
    assert!(d.take_hand_prompt(sid, &frame));
    assert_eq!(closed_status(&d, ticket, &hand).as_deref(), Some("delivered"));
    assert!(!d.take_hand_prompt(sid, &frame));
    assert!(matches!(d.retry_hand_delivery(ticket, op), Response::Err { .. }));
}
