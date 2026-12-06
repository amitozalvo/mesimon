//! End-of-probe and native dispatch are different writer events.
use super::*;
use crate::server::queued_person_push_tests::{daemon, worker_ticket};
use mesimon_core::board::{MergeInto, TrainReach};
use mesimon_core::person_hand::HandEdit;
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
        assert!(!d.board.ticket(ticket).unwrap().hand_raised());
        assert!(d.pending_on(ticket, None).words);
        assert_eq!(lane(d.board.ticket(ticket).unwrap(), &reading), None);
        let batch = d.batch(ticket, op).unwrap();
        d.answer_probed(batch, Some("%1".into()), Probe::Pane("%1".into()));
        assert_eq!(
            d.owed[&sid].parked.as_ref().unwrap().text,
            "/tmp/export.csv\n> Which stock?\nUpdate this ask or withdraw it if resolved."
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
        assert!(d.answer_operations("queued").is_empty());
        assert!(d.answer_operations("sending").is_empty());
        assert_eq!(d.board.ticket(ticket).unwrap().open_hands[0].responses.len(), 1);
    }
}

#[test]
fn selected_forge_grant_needs_its_own_full_revision_but_a_hold_or_ordinary_link_does_not() {
    let head = "71bc".repeat(10);
    let grant = "You may merge MR !42 at 71bc.";
    let hold = "Hold MR !42.";
    let mut spec = json!({"kind":"decision","why":"CI passed.","url":"https://git.example/shop/-/merge_requests/42","options":[grant,hold]});
    let ask = |v: &serde_json::Value| serde_json::from_value::<AskSpec>(v.clone()).unwrap();
    let unbound = ask(&spec);
    let check = forge_check(&unbound, "answer", grant).unwrap();
    assert!(!check.bound());
    assert!(!permitted_choice(&unbound, grant));
    assert!(forge_check(&unbound, "answer", hold).is_none());
    assert!(forge_check(&unbound, "clarify", "What happened?").is_none());
    spec["forge_target"] =
        json!({"forge":"gitlab","project":"shop","number":42,"action":"merge","head_oid":head});
    spec["options"][1] = json!(format!("Grant at {head}."));
    let bound = ask(&spec);
    assert!(!forge_check(&bound, "answer", grant).unwrap().bound());
    assert!(permitted_choice(&bound, &bound.options[1]));
    assert!(!permitted_choice(&bound, &format!("{head}a")));
    spec["forge_target"] = serde_json::Value::Null;
    spec["url"] = json!("https://example.org/paper/catalogue");
    assert!(forge_check(&ask(&spec), "answer", grant).is_none());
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

/// T-1775: a forge link in `url` with no target is refused when raised, in
/// words naming both fields, and opens no hand; the same link as
/// `context_url` opens, and its grant goes with no forge read.
#[test]
fn a_forge_link_in_url_without_its_target_is_refused_at_raise_and_context_url_takes_it() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, t, sid, _rx) = asking_seat(dir.path());
    let list = "https://gitlab.com/shop/labels/-/merge_requests?state=opened";
    let options = ["Approved all four, merge them", "Not approving now"];
    for (kind, url) in [
        ("decision", list),
        ("decision", "https://git.example/shop/-/merge_requests/42"),
        ("step", list),
    ] {
        let mut ask = json!({"kind":kind,"why":"CI passed.","url":url});
        if kind == "decision" {
            ask["options"] = json!(options);
        }
        let edit = serde_json::from_value(json!({"operation":Uuid::new_v4(),"ask":ask})).unwrap();
        let Response::Err { message } =
            d.typed_hand(sid, t, None, "Merge the four MRs?".into(), edit)
        else {
            panic!("{kind} {url} raised")
        };
        assert!(message.contains("forge_target") && message.contains("context_url"), "{message}");
    }
    assert!(d.board.ticket(t).unwrap().open_hands.is_empty());
    let ask = json!({"kind":"decision","why":"CI passed.","context_url":list,"options":options});
    let hand = open_ask(&mut d, sid, t, "Merge the four MRs?", ask);
    let op = Uuid::new_v4();
    let grant = vec![pick(&hand, "answer", options[0])];
    assert!(d.answer_targets(t, op, &grant).is_empty());
    assert!(matches!(d.send_hand_answers(t, op, grant), Response::HandReceipt { .. }));
    assert_eq!(d.batch(t, op).unwrap().words, options[0]);
}

/// T-1775: a hand persisted before the raise refusal keeps its ask. Its grant
/// is still held, in words that say no target was named and name `Clarify…`;
/// its question back and its literal refusal still go.
#[test]
fn a_persisted_unbound_hand_holds_its_grant_in_its_own_words_and_sends_its_hold() {
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let (mut d, t, sid, _rx) = asking_seat(dir.path());
    let words = "You may merge MR !42 at 71bc.";
    let hold = "Hold MR !42.";
    let ask = json!({"kind":"decision","why":"CI passed.",
        "context_url":"https://git.example/shop/-/merge_requests/42","options":[words,hold]});
    let id = open_ask(&mut d, sid, t, "May I merge MR !42?", ask);
    // As an older build saved it: the link in `url`, no target.
    let mut hands = d.board.ticket(t).unwrap().person_hands();
    let a = hands.open_hands[0].details.ask.as_mut().unwrap();
    a.url = a.context_url.take();
    assert!(a.unbound_permission());
    d.save_person_hands(t, hands).unwrap();

    let op = Uuid::new_v4();
    let checks = d.answer_targets(t, op, &[pick(&id, "answer", words)]);
    assert_eq!(checks.len(), 1);
    assert!(checks[0].unbound());
    assert!(!check_targets(&d.paths.repo_root, None, &checks));
    assert_eq!(held_answer_words(&checks), UNBOUND_GRANT);
    assert!(UNBOUND_GRANT.contains("no forge target") && UNBOUND_GRANT.contains("Clarify…"));
    assert!(matches!(
        d.send_hand_answers(t, op, vec![pick(&id, "answer", words)]),
        Response::Err { .. }
    ));
    assert!(d.board.ticket(t).unwrap().open_hands[0].responses.is_empty());
    assert!(d.answer_targets(t, op, &[pick(&id, "clarify", "Which four?")]).is_empty());
    let decline = vec![pick(&id, "answer", hold)];
    assert!(d.answer_targets(t, op, &decline).is_empty());
    assert!(matches!(d.send_hand_answers(t, op, decline), Response::HandReceipt { .. }));
    assert_eq!(d.batch(t, op).unwrap().words, hold);

    // A target that was named and failed its read keeps the old words.
    let head = "da".repeat(20);
    let yes = format!("Merge at {head}");
    let bound: AskSpec = serde_json::from_value(json!({"kind":"decision","why":"CI passed.",
        "url":"https://github.com/org/shop/pull/42","options":[yes,"Do not merge"],
        "forge_target":{"project":"org/shop","number":42,"forge":"github","head_oid":head,
        "action":"merge","grant":yes}}))
    .unwrap();
    let check = forge_check(&bound, "answer", &yes).unwrap();
    assert!(!check.unbound());
    assert_eq!(
        held_answer_words(&[check]),
        "the named forge target changed or could not be verified"
    );
}

/// T-1775: raise and answer read `url` alike. On any ask the raise accepts,
/// no offered choice and no step report meets a grant check with no target
/// to verify; and every ask it refuses would have met one.
#[test]
fn an_ask_the_raise_accepts_never_holds_a_grant_for_want_of_a_target() {
    let urls = [
        None,
        Some("https://example.org/proofs/winter"),
        Some("https://github.com/org/shop/pulls"),
        Some("https://github.com/org/shop/pull/42"),
        Some("https://gitlab.com/shop/labels/-/merge_requests?state=opened"),
        Some("https://github.com/org/shop/pull/42/unknown"),
        Some("https://git.example/org/shop/-/jobs/73"),
    ];
    for kind in ["decision", "step", "notice", "question"] {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let (mut d, t, sid, _rx) = asking_seat(dir.path());
        for url in urls {
            let mut spec = json!({"kind":kind,"why":"CI passed."});
            if let Some(url) = url {
                spec["url"] = json!(url);
            }
            if kind == "decision" {
                spec["options"] = json!(["Grant", "Merge it"]);
            }
            let ask: AskSpec = serde_json::from_value(spec.clone()).unwrap();
            let replies: Vec<(&str, &str)> = match kind {
                "decision" => vec![("answer", "Grant"), ("answer", "Merge it")],
                "step" => vec![("done", "I’ve done it")],
                "notice" => vec![("acknowledge", "Acknowledge")],
                _ => vec![("answer", "Yes")],
            };
            let reason = format!("Ask {kind} {}", url.unwrap_or("bare"));
            let edit =
                serde_json::from_value(json!({"operation":Uuid::new_v4(),"ask":spec})).unwrap();
            match d.typed_hand(sid, t, None, reason, edit) {
                Response::HandReceipt { receipt } => {
                    assert!(!ask.unbound_permission(), "{kind} {url:?}");
                    for (k, text) in replies.into_iter().chain([("clarify", "Why?")]) {
                        let checks =
                            d.answer_targets(t, Uuid::new_v4(), &[pick(&receipt.id, k, text)]);
                        assert!(!checks.iter().any(ForgeCheck::unbound), "{kind} {url:?} {text}");
                    }
                }
                Response::Err { message } => {
                    assert!(ask.unbound_permission(), "{kind} {url:?}: {message}");
                    let (k, text) = replies[0];
                    assert!(
                        forge_check(&ask, k, text).is_some_and(|c| c.unbound()),
                        "{kind} {url:?} refused without cause"
                    );
                }
                other => panic!("{kind} {url:?}: {other:?}"),
            }
        }
    }
}

#[test]
fn paste_and_enter_use_the_probed_pane_even_if_another_pane_is_selected() {
    use std::process::Command as Process;
    if Process::new("tmux").arg("-V").output().is_err() {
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
    // The daemon fixture gives the backend this private socket.
    struct Server(std::path::PathBuf);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = Process::new("tmux").arg("-S").arg(&self.0).arg("kill-server").output();
        }
    }
    let server = Server(dir.path().join("tmux.sock"));
    let tm = |args: &[&str]| {
        let got = Process::new("tmux").arg("-S").arg(&server.0).args(args).output().unwrap();
        assert!(got.status.success(), "tmux {args:?}: {}", String::from_utf8_lossy(&got.stderr));
        String::from_utf8(got.stdout).unwrap().trim().to_owned()
    };
    let sink = "stty raw -echo && exec cat > \"$1\"";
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
                // An answer, not a clarify: its bytes are the words alone (T-1606).
                kind: "answer".into(),
                text: words.into()
            }]
        ),
        Response::HandReceipt { .. }
    ));
    let verified = steer::target(&d.backend, &name, Some(&key)).unwrap();
    d.answer_probed(d.batch(ticket, op).unwrap(), Some(key), Probe::Pane(verified));
    // Freeze a good sample and switch the physical pane in each window.
    let sample = |d: &mut Daemon, text: &str| {
        let at = now_ms();
        d.attached_at = at;
        d.screens.insert(
            pane.clone(),
            (
                at,
                mesimon_backend_tmux::InputScreen {
                    lines: vec![format!("› {text}")],
                    cursor: Some((if text == words { words.len() + 2 } else { 2 }, 0)),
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
    contents(words.as_bytes());
    tm(&["select-pane", "-t", &pane]);
    sample(&mut d, words);
    tm(&["select-pane", "-t", &other]);
    assert!(d.drive_codex_inputs(now_ms() + 1000));
    contents(format!("{words}\r").as_bytes());
}

#[test]
fn copied_forge_tabs_in_url_need_their_target_but_a_supporting_link_carries_no_permission() {
    for (url, canonical) in [
        ("https://github.com/org/shop/pull/42.diff", "https://github.com/org/shop/pull/42"),
        (
            "https://git.example/org/shop/merge_requests/42.patch",
            "https://git.example/org/shop/-/merge_requests/42",
        ),
        (
            "https://github.com/org/shop/pull/42/files?view=split#diff",
            "https://github.com/org/shop/pull/42",
        ),
        (
            "https://git.example/org/shop/-/merge_requests/42/diffs",
            "https://git.example/org/shop/-/merge_requests/42",
        ),
        (
            "https://github.com/org/shop/actions/runs/73/job/456",
            "https://github.com/org/shop/actions/runs/73",
        ),
        (
            "https://git.example/org/shop/-/jobs/73/artifacts/browse",
            "https://git.example/org/shop/-/jobs/73",
        ),
    ] {
        assert_eq!(mesimon_core::forge::ask_resource_url(url).unwrap().0, canonical);
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let (mut d, _, _rx) = daemon(dir.path());
        let s = &mut d.board.sessions[0];
        let (ticket, sid) = (s.ticket, s.id);
        s.claude_session_id = Some(Uuid::new_v4());
        d.board.tickets.push(worker_ticket(ticket, "REVIEW", "a"));
        let mut propose = |spec, reason: &str, choice: &str, in_url: bool| {
            let edit =
                serde_json::from_value(json!({"operation":Uuid::new_v4(),"ask":spec})).unwrap();
            let raised = d.typed_hand(sid, ticket, None, reason.into(), edit);
            if in_url {
                // T-1775: no target to verify, so no grant could ever go:
                // refused at raise, and no hand opens.
                let Response::Err { message } = raised else { panic!("raised {url}") };
                assert!(message.contains("forge_target"), "{url}: {message}");
                assert!(d.board.ticket(ticket).unwrap().open_hands.is_empty());
                return;
            }
            let Response::HandReceipt { receipt } = raised else { panic!("raise {url}") };
            let op = Uuid::new_v4();
            let answers = vec![pick(&receipt.id, "answer", choice)];
            assert!(d.answer_targets(ticket, op, &answers).is_empty());
            assert!(matches!(
                d.send_hand_answers(ticket, op, answers),
                Response::HandReceipt { .. }
            ));
            assert_eq!(d.batch(ticket, op).unwrap().words, choice);
            assert!(d.batch(ticket, op).unwrap().checks.is_empty());
        };
        propose(
            json!({"kind":"decision","why":"CI passed.","url":url,"options":["Grant","Hold"]}),
            "May I merge MR !42?",
            "Grant",
            true,
        );
        propose(
            json!({"kind":"decision","why":"The caption is printed.","context_url":url,"options":["Winter","Winter catalogue"]}),
            "Which wording belongs on the cover?",
            "Winter",
            false,
        );
    }
}

/// T-1776: the gate the TUI's answer, the pre-paste re-check and the phone's
/// reply share verifies a target in a workspace's nested repository from the
/// board root, and still holds one naming a repository the board lacks.
#[test]
fn check_targets_reads_a_workspace_repository_and_holds_one_outside_the_board() {
    use crate::forge::ask_repo::{review, Fixture};
    let head = "ab".repeat(20);
    let f = Fixture::new();
    f.repo("infra", "https://github.com/acme/infra.git");
    let checks = |project: &str| {
        let ask = review(project, &head);
        let words = ask.options[0].clone();
        vec![forge_check(&ask, "answer", &words).unwrap()]
    };
    f.serve("acme/infra", &head, "OPEN");
    assert!(check_targets(&f.root, Some(&f.path()), &checks("acme/infra")));
    f.serve("other/repo", &head, "OPEN");
    assert!(!check_targets(&f.root, Some(&f.path()), &checks("other/repo")));
}

#[test]
fn the_typed_grant_identifies_the_selection_independently_of_its_position() {
    let head = "da".repeat(20);
    let yes = format!("Use the reviewed revision {head}");
    let other = "Request another review";
    let spec: AskSpec = serde_json::from_value(json!({"kind":"decision","why":"CI passed.",
        "url":"https://github.com/org/shop/pull/42/files","options":[other,yes],
        "forge_target":{"project":"org/shop","number":42,"forge":"github","head_oid":head,"action":"merge","grant":yes}})).unwrap();
    assert!(forge_check(&spec, "answer", &yes).unwrap().bound());
    assert!(forge_check(&spec, "answer", other).is_none());
    assert!(forge_check(&spec, "clarify", &yes).is_none());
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
            Some((r.wire_key, r.sent_ms, h.status.clone()))
        })
        .collect()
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
    assert_eq!(batch.words, "Two\nMatte\nNote: The darker shade.");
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
            "note" => "Gloss\nNote: The heavier card.",
            "clarify" => {
                "Which printer?\n> Which stock?\nUpdate this ask or withdraw it if resolved."
            }
            _ => "Two\nMatte\nNote: Soft touch.",
        };
        assert_eq!(bound_start(&mut d, &rx, ticket, sid, op), expected, "{shape}");
        let key = mesimon_core::crownact::words_key(expected);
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
        assert_eq!(bound_start(&mut d, &rx, ticket, sid, op), "Hold staging");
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
            rec.agy_conversation_id = Some("original".into());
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
            batches.push(d.batch(ticket, op).unwrap());
        }
        let first = &batches[0];
        let second = &batches[1];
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
        assert!(matches!(d.send_queued_ask(ticket), Response::Err { .. }));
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
        d.answer_evidence(sid, Some(&first.words), None, false);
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
    assert!(d.set_batch(&b, "queued", "sending", None));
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
    d.owe_wake(crown, worker, WakeCause::Finished, None, None, Default::default());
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
        d.board.crown_mode = CrownMode::Autonomous;
        let mut s = d.board.sessions[0].clone();
        s.id = crown_sid;
        s.ticket = crown;
        d.board.sessions.push(s);
    }
    let crown_merge = |d: &mut Daemon| {
        d.handle_agent(
            crown_sid,
            Command::AgentMergeTicket { key: "T-1".into(), seen: Some(d.seen_token(ticket)) },
        )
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
