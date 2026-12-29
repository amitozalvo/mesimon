//! Boards that reach each other (T-733): two daemons on one machine, one
//! `links.toml` between them. A person links the boards from one side and
//! both list each other; the crown of one asks the crown of the other with
//! `ask_board`, the words land on that crown's card by the queue, wrapped in
//! the board's `Board ask` template, and go into its pane at its idle, or
//! into its running turn (T-1305). The reply takes the same route back. A board
//! without a crown or a running daemon refuses the ask. The feed omits the words.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use mesimon_core::command::{
    AskRoad, BoardTouch, Command, LinkView, PeerAnswer, Response, TouchAction,
};
use mesimon_core::Principal;

use crate::common;
use common::*;

const STUB: &str = "#!/bin/sh\nstty -icanon 2>/dev/null\ncat | while IFS= read -r line; do \
                    printf '%s\\n' \"$line\" >> \"$(dirname \"$0\")/got.txt\"; done\n";

fn links_of(c: &mut TestClient) -> Vec<LinkView> {
    match c.request(Command::Snapshot) {
        Response::Board { links, .. } => links,
        other => panic!("snapshot: {other:?}"),
    }
}

fn touches_of(c: &mut TestClient) -> Vec<BoardTouch> {
    match c.request(Command::Snapshot) {
        Response::Board { board_touches, .. } => board_touches,
        other => panic!("snapshot: {other:?}"),
    }
}

fn said_on(c: &mut TestClient, ticket: ulid::Ulid) -> Option<String> {
    match c.request(Command::Snapshot) {
        Response::Board { crown_said, .. } => {
            crown_said.into_iter().find(|s| s.ticket == ticket).map(|s| s.words)
        }
        other => panic!("snapshot: {other:?}"),
    }
}

fn ask_board(c: &mut TestClient, from: uuid::Uuid, board: &str, text: &str) -> Response {
    c.send(
        Principal::Agent { session: from },
        Command::AgentAskBoard { board: board.into(), text: text.into() },
    )
}

#[test]
fn a_waiting_peer_leaves_snapshots_and_incoming_crown_asks_responsive() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    let Some(a) = Harness::boot("peer-wait", Some(STUB)) else { return };
    let remote = TestFixture::new("held-peer");
    let repo = remote.dir.join("repo");
    init_repo(&repo, "README", "peer fixture");
    let paths = remote.paths(&repo);
    std::fs::create_dir_all(paths.orch_sock().parent().unwrap()).unwrap();
    let listener = UnixListener::bind(paths.orch_sock()).unwrap();
    listener.set_nonblocking(true).unwrap();
    let root = repo.canonicalize().unwrap().to_string_lossy().into_owned();
    let mut c = a.client("peer-observer");
    let ticket = c.create_ticket("crown stays reachable");
    let session = c.spawn_claude(ticket);
    assert!(matches!(c.request(Command::CrownTicket { id: ticket }), Response::Ok));
    assert!(matches!(c.request(Command::LinkBoard { path: root.clone() }), Response::Ok));
    let (ready, arrived) = channel();
    let (release, wait) = channel::<Response>();
    let peer = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                other => panic!("outgoing peer did not connect: {other:?}"),
            }
        };
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut line = String::new();
        BufReader::new(stream.try_clone().unwrap()).read_line(&mut line).unwrap();
        assert!(line.contains("peer_ask"));
        ready.send(()).unwrap();
        let response = wait.recv_timeout(Duration::from_secs(5)).unwrap();
        writeln!(stream, "{}", serde_json::to_string(&response).unwrap()).unwrap();
    });
    let mut asker = a.client("outgoing-crown");
    let destination = root.clone();
    let pending =
        std::thread::spawn(move || ask_board(&mut asker, session, &destination, "first ask"));
    arrived.recv_timeout(Duration::from_secs(5)).unwrap();
    let snapshot = c.try_send_within(Principal::Local, Command::Snapshot, Duration::from_secs(1));
    // Release even on failure, so the regression cannot strand its worker.
    if snapshot.is_none() {
        release.send(Response::Err { message: "test peer released".into() }).unwrap();
        peer.join().unwrap();
        let _ = pending.join();
        panic!("snapshot waited behind the outgoing peer");
    }
    assert!(matches!(snapshot, Some(Response::Board { .. })));
    let incoming = c.try_send_within(
        Principal::Peer { board: root },
        Command::PeerAsk {
            crown_key: "T-1".into(),
            crown_title: "other crown".into(),
            text: "crossing ask".into(),
            ask: None,
        },
        Duration::from_secs(1),
    );
    let response =
        incoming.clone().unwrap_or(Response::Err { message: "test peer released".into() });
    release.send(response).unwrap();
    peer.join().unwrap();
    let outbound = pending.join().unwrap();
    assert!(matches!(incoming, Some(Response::PeerAsked(_))), "incoming ask blocked: {incoming:?}");
    assert!(
        matches!(
            outbound,
            Response::AgentAskedBoard { asked: PeerAnswer { reply: false, .. }, .. }
        ),
        "the crossing ask is newer than the outgoing words: {outbound:?}"
    );
}

#[test]
fn two_crowns_reach_each_other_through_one_links_file() {
    let Some(a) = Harness::boot("linka", Some(STUB)) else { return };
    // The second daemon shares the first's HOME, so both read one state
    // root and one `links.toml`, as two boards on one machine do.
    let home = a.dir.join("home");
    let Some(b) = Harness::boot_with_env("linkb", Some(STUB), &[("HOME", home.to_str().unwrap())])
    else {
        return;
    };
    let mut ca = a.client("linka");
    let mut cb = b.client("linkb");
    let got_a = a.stub.as_ref().unwrap().with_file_name("got.txt");
    let got_b = b.stub.as_ref().unwrap().with_file_name("got.txt");
    let landed = |got: &std::path::Path, probe: &str| {
        std::fs::read_to_string(got).unwrap_or_default().contains(probe)
    };

    // Each board: a ticket whose agent wears the crown, idle.
    let ta = ca.create_ticket("Core release");
    let sa = ca.spawn_claude(ta);
    assert!(matches!(ca.request(Command::CrownTicket { id: ta }), Response::Ok));
    let tb = cb.create_ticket("Relay release");
    let sb = cb.spawn_claude(tb);
    assert!(matches!(cb.request(Command::CrownTicket { id: tb }), Response::Ok));
    let kb = cb.board().ticket(tb).unwrap().short_key.clone();
    a.one_turn(&mut ca, sa);
    b.one_turn(&mut cb, sb);
    let b_root = b.repo.canonicalize().unwrap().to_string_lossy().into_owned();
    let a_root = a.repo.canonicalize().unwrap().to_string_lossy().into_owned();
    // Both fixtures name their repository `repo`: the name is the
    // directory's, and the path settles two of one name.
    let name = mesimon_core::boardlink::board_name(&b_root);

    // Unlinked, the crown reaches no board, and is told how a person links one.
    match ask_board(&mut ca, sa, &name, "mesimon-probe-733 x") {
        Response::Err { message } => {
            assert!(message.contains("reaches no other board"), "{message}");
            assert!(message.contains("Reaches boards"), "{message}");
        }
        other => panic!("unlinked ask: {other:?}"),
    }
    assert!(links_of(&mut ca).is_empty() && links_of(&mut cb).is_empty());

    // A person links from A, by B's path as typed: both boards list each
    // other, and the crown's list_board carries it.
    assert!(matches!(
        ca.request(Command::LinkBoard { path: b.repo.to_string_lossy().into_owned() }),
        Response::Ok
    ));
    let la = links_of(&mut ca);
    assert_eq!(la.len(), 1, "{la:?}");
    assert_eq!(la[0].path, b_root);
    assert_eq!(la[0].name, name);
    let lb = links_of(&mut cb);
    assert_eq!(lb.len(), 1, "B reads the same file: {lb:?}");
    assert_eq!(lb[0].path, a_root);
    match ca.request(Command::LinkBoard { path: b.repo.to_string_lossy().into_owned() }) {
        Response::Err { message } => assert!(message.contains("linked already"), "{message}"),
        other => panic!("a second link: {other:?}"),
    }
    match ca.request(Command::LinkBoard { path: a.repo.to_string_lossy().into_owned() }) {
        Response::Err { message } => {
            assert!(message.contains("does not reach itself"), "{message}")
        }
        other => panic!("a self link: {other:?}"),
    }
    match ca.send(Principal::Agent { session: sa }, Command::AgentListBoard) {
        Response::AgentBoard { board } => {
            assert_eq!(board.linked_boards.len(), 1);
            assert_eq!(board.linked_boards[0].path, b_root);
        }
        other => panic!("list_board: {other:?}"),
    }

    // A peer is admitted for one command and nothing else.
    match ca.send(Principal::Peer { board: b_root.clone() }, Command::Snapshot) {
        Response::Err { message } => assert!(message.contains("only asks"), "{message}"),
        other => panic!("a peer's snapshot: {other:?}"),
    }
    // A board not linked with this one is refused by name.
    match ca.send(
        Principal::Peer { board: "/nowhere/else".into() },
        Command::PeerAsk {
            crown_key: "T-9".into(),
            crown_title: "x".into(),
            text: "x".into(),
            ask: None,
        },
    ) {
        Response::Err { message } => assert!(message.contains("does not reach else"), "{message}"),
        other => panic!("an unlinked peer: {other:?}"),
    }

    // The ask: A's crown to B's. B's crown is idle, so the
    // words go by the queue at once, through the Board ask template.
    let road = match ask_board(&mut ca, sa, &name, "mesimon-probe-733 cut the relay release") {
        Response::AgentAskedBoard { board, asked: PeerAnswer { road, crown, reply } } => {
            assert_eq!(board, name);
            assert_eq!(crown, kb);
            assert!(!reply);
            road
        }
        other => panic!("the ask: {other:?}"),
    };
    assert_eq!(road, AskRoad::Queued);
    wait_until(std::time::Duration::from_secs(10), "the ask to land in B's pane", || {
        landed(&got_b, "mesimon-probe-733 cut the relay release")
    });
    let text = std::fs::read_to_string(&got_b).unwrap();
    assert!(
        text.contains(&format!("The crown of the {name} board (T-1 \"Core release\") asks:")),
        "the template names the asking board and its crown: {text}"
    );
    assert!(text.contains(&format!("ask_board board={name} replies")), "{text}");
    // What each board shows: A's crown card says where the words went, B's
    // crown card says whose they were; the header's touches say which way.
    assert_eq!(
        said_on(&mut ca, ta).as_deref(),
        Some(format!("→ {name}: mesimon-probe-733 cut the relay release").as_str())
    );
    assert!(
        touches_of(&mut ca).iter().any(|t| t.action == TouchAction::Sent && t.path == b_root),
        "{:?}",
        touches_of(&mut ca)
    );
    assert!(
        touches_of(&mut cb).iter().any(|t| t.action == TouchAction::Received && t.path == a_root),
        "{:?}",
        touches_of(&mut cb)
    );
    wait_until(std::time::Duration::from_secs(5), "B's crown card to say whose words", || {
        said_on(&mut cb, tb).is_some_and(|w| w.starts_with(&format!("{name}: mesimon-probe-733")))
    });
    // The paste is acked like any other; the queue clears.
    hook_send(&b.paths.hook_sock(), &sb.to_string(), "UserPromptSubmit", "{}");
    wait_until(std::time::Duration::from_secs(5), "B's queue to clear", || {
        pending_of(&mut cb, Some(tb)).is_empty()
    });

    // The reply: B's crown asks A's back; both sides read it as the reply.
    match ask_board(&mut cb, sb, &name, "mesimon-probe-734 relay is live") {
        Response::AgentAskedBoard { asked: PeerAnswer { reply, road, .. }, .. } => {
            assert!(reply, "an open ask from A makes this a reply");
            assert_eq!(road, AskRoad::Queued);
        }
        other => panic!("the reply: {other:?}"),
    }
    wait_until(std::time::Duration::from_secs(10), "the reply to land in A's pane", || {
        landed(&got_a, "mesimon-probe-734 relay is live")
    });
    let text = std::fs::read_to_string(&got_a).unwrap();
    assert!(
        text.contains(&format!("The crown of the {name} board replied: mesimon-probe-734")),
        "{text}"
    );
    assert!(touches_of(&mut ca).iter().any(|t| t.action == TouchAction::GotReply));
    assert!(touches_of(&mut cb).iter().any(|t| t.action == TouchAction::Replied));
    hook_send(&a.paths.hook_sock(), &sa.to_string(), "UserPromptSubmit", "{}");
    wait_until(std::time::Duration::from_secs(5), "A's queue to clear", || {
        pending_of(&mut ca, Some(ta)).is_empty()
    });

    // A crown mid-turn (T-1305): A's turn on the reply is still running, and
    // B's next words go into it at once. Before, they sat on A's crown's card
    // as a queued ask until the turn ended.
    ca.await_state(sa, "running", |s| *s == mesimon_core::board::SessionState::Running);
    match ask_board(&mut cb, sb, &name, "mesimon-probe-737 one more thing") {
        Response::AgentAskedBoard { asked, .. } => assert_eq!(asked.road, AskRoad::SentNow),
        other => panic!("the ask into a running turn: {other:?}"),
    }
    assert!(
        pending_of(&mut ca, Some(ta)).iter().all(|p| p.in_flight),
        "nothing waits on A's card for its turn's end: {:?}",
        pending_of(&mut ca, Some(ta))
    );
    wait_until(std::time::Duration::from_secs(10), "the words to land in A's running turn", || {
        landed(&got_a, "mesimon-probe-737 one more thing")
    });
    hook_send(&a.paths.hook_sock(), &sa.to_string(), "UserPromptSubmit", "{}");
    wait_until(std::time::Duration::from_secs(5), "A's queue to clear again", || {
        pending_of(&mut ca, Some(ta)).is_empty()
    });

    // The feeds name the roads and never the words. The feed is flushed off
    // the hot path, so the lines are waited for.
    let feed_a = a.paths.state_dir.join("activity.jsonl");
    let has = |needle: &str| {
        std::fs::read_to_string(&feed_a).is_ok_and(|feed| feed.lines().any(|l| l.contains(needle)))
    };
    wait_until(std::time::Duration::from_secs(5), "A's feed lines for the roads", || {
        has("\"ask_board\"") && has("\"board_ask_received\"") && has("\"board_ask_sent\"")
    });
    assert!(
        std::fs::read_to_string(&feed_a)
            .unwrap()
            .lines()
            .any(|l| l.contains("\"ask_board\"") && l.contains("\"queued\"")),
        "the ask's line carries its road"
    );
    for h in [&a, &b] {
        let feed = std::fs::read_to_string(h.paths.state_dir.join("activity.jsonl")).unwrap();
        assert!(!feed.contains("mesimon-probe-73"), "the feed never carries the words");
    }

    // No crown there: refused, naming how a person crowns one.
    assert!(matches!(cb.request(Command::Uncrown), Response::Ok));
    match ask_board(&mut ca, sa, &name, "mesimon-probe-736 nobody") {
        Response::Err { message } => assert!(message.contains("has no crown"), "{message}"),
        other => panic!("no crown: {other:?}"),
    }
    assert!(touches_of(&mut ca).iter().any(|t| t.action == TouchAction::Refused));

    // Not open: B's daemon gone, the ask says so and nothing waits.
    let _ = cb.request(Command::Shutdown);
    wait_until(std::time::Duration::from_secs(10), "B's daemon to leave", || {
        !b.paths.orch_sock().exists()
    });
    match ask_board(&mut ca, sa, &name, "mesimon-probe-737 closed") {
        Response::Err { message } => assert!(message.contains("is not open"), "{message}"),
        other => panic!("closed board: {other:?}"),
    }

    // Unlinking from A takes the pair off for both.
    assert!(matches!(ca.request(Command::UnlinkBoard { path: b_root.clone() }), Response::Ok));
    assert!(links_of(&mut ca).is_empty());
    match ca.request(Command::UnlinkBoard { path: b_root }) {
        Response::Err { message } => assert!(message.contains("is not linked"), "{message}"),
        other => panic!("a second unlink: {other:?}"),
    }
}

#[test]
fn second_ask_board_queues_in_fifo_order_without_dropping_standing_ask() {
    let Some(a) = Harness::boot("fifoa", Some(STUB)) else { return };
    let home = a.dir.join("home");
    let Some(b) = Harness::boot_with_env("fifob", Some(STUB), &[("HOME", home.to_str().unwrap())])
    else {
        return;
    };
    let mut ca = a.client("fifoa");
    let mut cb = b.client("fifob");
    let got_b = b.stub.as_ref().unwrap().with_file_name("got.txt");
    let landed = |probe: &str| std::fs::read_to_string(&got_b).unwrap_or_default().contains(probe);

    let ta = ca.create_ticket("Fable hub");
    let sa = ca.spawn_claude(ta);
    assert!(matches!(ca.request(Command::CrownTicket { id: ta }), Response::Ok));
    let tb = cb.create_ticket("Spoke release");
    let sb = cb.spawn_claude(tb);
    assert!(matches!(cb.request(Command::CrownTicket { id: tb }), Response::Ok));
    a.one_turn(&mut ca, sa);
    b.one_turn(&mut cb, sb);

    let b_root = b.repo.canonicalize().unwrap().to_string_lossy().into_owned();
    let name = mesimon_core::boardlink::board_name(&b_root);
    assert!(matches!(ca.request(Command::LinkBoard { path: b_root.clone() }), Response::Ok));

    // A busy checkout parks both asks. Taking the crown off leaves both for ^y.
    let worker = cb.create_ticket("Busy shared worker");
    let sw = cb.spawn_claude(worker);
    b.prompt_turn(&mut cb, sw);
    match ask_board(&mut ca, sa, &name, "mesimon-fifo-1513-first") {
        Response::AgentAskedBoard { asked, .. } => assert_eq!(asked.road, AskRoad::Queued),
        other => panic!("first held ask: {other:?}"),
    }
    match ask_board(&mut ca, sa, &name, "mesimon-fifo-1513-second") {
        Response::AgentAskedBoard { asked, .. } => assert_eq!(asked.road, AskRoad::Queued),
        other => panic!("second held ask: {other:?}"),
    }
    let automatic = pending_of(&mut cb, Some(tb));
    assert_eq!(automatic.len(), 2);
    assert!(automatic.iter().all(|p| p.sends && !p.is_held()));
    let entry = Some(automatic[0].entry);
    for command in [
        Command::SendQueuedAsk { ticket: tb, entry },
        Command::DropQueuedAsk { ticket: tb, entry },
        Command::TakeQueuedAsk { ticket: tb },
    ] {
        common::err_containing(cb.request(command), "nothing of yours queued");
    }
    assert!(matches!(cb.request(Command::Uncrown), Response::Ok));
    b.end_turn(&mut cb, sw);
    let queued = pending_of(&mut cb, Some(tb));
    assert!(queued.iter().all(|p| p.is_held()));
    assert_eq!(queued.len(), 2, "both asks remain parked on B's crown: {queued:?}");
    assert!(queued[0].text.as_deref().unwrap_or_default().contains("mesimon-fifo-1513-first"));
    assert!(queued[1].text.as_deref().unwrap_or_default().contains("mesimon-fifo-1513-second"));
    // Words still to arrive (T-1486): each row names the asking board, and
    // B's header lights nothing until they go in.
    let a_name =
        mesimon_core::boardlink::board_name(&a.repo.canonicalize().unwrap().to_string_lossy());
    assert!(queued.iter().all(|p| p.from_board.as_deref() == Some(a_name.as_str())), "{queued:?}");
    assert!(
        !touches_of(&mut cb).iter().any(|t| t.action == TouchAction::Received),
        "{:?}",
        touches_of(&mut cb)
    );

    assert!(matches!(cb.request(Command::SendQueuedAsk { ticket: tb, entry }), Response::Ok));
    wait_until(std::time::Duration::from_secs(10), "first ask to land in B's pane", || {
        landed("mesimon-fifo-1513-first")
    });
    assert!(touches_of(&mut cb).iter().any(|t| t.action == TouchAction::Received), "lit as sent");
    assert!(!landed("mesimon-fifo-1513-second"), "second ask still held");
    hook_send(&b.paths.hook_sock(), &sb.to_string(), "UserPromptSubmit", "{}");
    b.end_turn(&mut cb, sb);
    let remaining = pending_of(&mut cb, Some(tb));
    assert_eq!(remaining.len(), 1, "ack of first ask did not drop second ask: {remaining:?}");
    assert!(remaining[0].text.as_deref().unwrap_or_default().contains("mesimon-fifo-1513-second"));

    assert!(matches!(
        cb.request(Command::SendQueuedAsk { ticket: tb, entry: Some(remaining[0].entry) }),
        Response::Ok
    ));
    wait_until(std::time::Duration::from_secs(10), "second ask to land in B's pane", || {
        landed("mesimon-fifo-1513-second")
    });
    hook_send(&b.paths.hook_sock(), &sb.to_string(), "UserPromptSubmit", "{}");
    b.end_turn(&mut cb, sb);
    let body = std::fs::read_to_string(&got_b).unwrap();
    assert!(
        body.find("mesimon-fifo-1513-first").unwrap()
            < body.find("mesimon-fifo-1513-second").unwrap(),
        "delivered in strict FIFO order: {body}"
    );

    // With a crown again and a busy checkout, three back-to-back asks
    // queue in FIFO order and drain one per turn.
    assert!(matches!(cb.request(Command::CrownTicket { id: tb }), Response::Ok));
    hook_send(&b.paths.hook_sock(), &sw.to_string(), "UserPromptSubmit", "{}");
    cb.await_state(sw, "worker running", |s| *s == mesimon_core::board::SessionState::Running);

    for probe in ["mesimon-auto-1513-one", "mesimon-auto-1513-two", "mesimon-auto-1513-three"] {
        match ask_board(&mut ca, sa, &name, probe) {
            Response::AgentAskedBoard { asked, .. } => assert_eq!(asked.road, AskRoad::Queued),
            other => panic!("queued ask {probe}: {other:?}"),
        }
    }
    // Queue a person's message alongside the three linked-board messages.
    // The next message sent directly launches the new tier. All four waiting
    // entries must survive both the park and the launch prompt's receipt.
    use mesimon_core::board::{AgentProvider, SessionState};
    use mesimon_core::tier::{Effort, Tier, TierScope};
    let prompt = |text: &str, queued, tier| Command::PromptSession {
        ticket: tb,
        text: text.into(),
        queued,
        immediately: false,
        accept_plan: false,
        plan: false,
        tier,
        recipient: None,
        resend: false,
        uploads: Vec::new(),
    };
    assert!(matches!(
        cb.request(prompt("mesimon-waiting-2175", true, None)),
        Response::Queued { .. }
    ));
    assert!(matches!(
        cb.request(Command::SaveTier {
            scope: TierScope::Board,
            tier: Tier {
                id: "01NEW".into(),
                name: "Reviewer".into(),
                provider: AgentProvider::ClaudeCode,
                model: "sonnet".into(),
                effort: Effort::High,
                description: String::new(),
            },
        }),
        Response::Ok
    ));
    let waiting: Vec<_> = pending_of(&mut cb, Some(tb)).iter().map(|p| p.entry).collect();
    assert_eq!(waiting.len(), 4);
    assert!(matches!(
        cb.request(Command::SleepSessionChecked { id: sb, discard: vec![] }),
        Response::NeedsConfirm { .. }
    ));
    let pane = cb.record(sb).pane_key;
    let reply = cb.request(prompt("mesimon-relaunch-2175", false, Some("01NEW".into())));
    assert!(matches!(reply, Response::Spawned { id, .. } if id == sb), "{reply:?}");
    let rec = cb.record(sb);
    assert_ne!(rec.pane_key, pane);
    assert_eq!(rec.tier, "01NEW");
    let standing = |c: &mut TestClient| {
        pending_of(c, Some(tb)).iter().filter(|p| !p.in_flight).map(|p| p.entry).collect::<Vec<_>>()
    };
    assert_eq!(standing(&mut cb), waiting);
    hook_send(&b.paths.hook_sock(), &sb.to_string(), "SessionStart", r#"{"source":"resume"}"#);
    wait_until(std::time::Duration::from_secs(10), "the launch prompt", || {
        landed("mesimon-relaunch-2175")
    });
    hook_send(&b.paths.hook_sock(), &sb.to_string(), "UserPromptSubmit", "{}");
    cb.await_state(sb, "launch prompt acknowledged", |s| *s == SessionState::Running);
    assert_eq!(standing(&mut cb), waiting, "launch acknowledgement left the queue intact");
    b.end_turn(&mut cb, sb);
    b.end_turn(&mut cb, sw);
    wait_until(std::time::Duration::from_secs(10), "the person's waiting message", || {
        landed("mesimon-waiting-2175")
    });
    hook_send(&b.paths.hook_sock(), &sb.to_string(), "UserPromptSubmit", "{}");
    b.end_turn(&mut cb, sb);
    wait_until(std::time::Duration::from_secs(10), "auto-one to drain", || {
        landed("mesimon-auto-1513-one")
    });
    hook_send(&b.paths.hook_sock(), &sb.to_string(), "UserPromptSubmit", "{}");
    b.end_turn(&mut cb, sb);

    wait_until(std::time::Duration::from_secs(10), "auto-two to drain", || {
        landed("mesimon-auto-1513-two")
    });
    hook_send(&b.paths.hook_sock(), &sb.to_string(), "UserPromptSubmit", "{}");
    b.end_turn(&mut cb, sb);

    wait_until(std::time::Duration::from_secs(10), "auto-three to drain", || {
        landed("mesimon-auto-1513-three")
    });
    hook_send(&b.paths.hook_sock(), &sb.to_string(), "UserPromptSubmit", "{}");
    b.end_turn(&mut cb, sb);

    let body = std::fs::read_to_string(&got_b).unwrap();
    let p1 = body.find("mesimon-auto-1513-one").unwrap();
    let p2 = body.find("mesimon-auto-1513-two").unwrap();
    let p3 = body.find("mesimon-auto-1513-three").unwrap();
    assert!(p1 < p2 && p2 < p3, "asks delivered in FIFO order: {body}");
}

#[test]
fn ambiguous_peer_send_after_request_write_is_explicit_and_settles_on_reply() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;
    use std::time::{Duration, Instant};

    let Some(a) = Harness::boot_with_env("amba", Some(STUB), &[("MESIMON_PEER_WAIT_MS", "200")])
    else {
        return;
    };
    let remote = TestFixture::new("amb-peer");
    let repo = remote.dir.join("repo");
    init_repo(&repo, "README", "peer fixture");
    let paths = remote.paths(&repo);
    std::fs::create_dir_all(paths.orch_sock().parent().unwrap()).unwrap();
    let listener = UnixListener::bind(paths.orch_sock()).unwrap();
    listener.set_nonblocking(true).unwrap();

    let root = repo.canonicalize().unwrap().to_string_lossy().into_owned();
    let name = mesimon_core::boardlink::board_name(&root);
    let mut ca = a.client("amb-client");
    let ta = ca.create_ticket("Fable crown");
    let sa = ca.spawn_claude(ta);
    assert!(matches!(ca.request(Command::CrownTicket { id: ta }), Response::Ok));
    a.one_turn(&mut ca, sa);
    assert!(matches!(ca.request(Command::LinkBoard { path: root.clone() }), Response::Ok));

    // Peer accepts the connection, reads the full PeerAsk JSON request, then drops
    // the stream without sending a Response line (simulating crash/handover after accept).
    let peer_drop = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                other => panic!("peer did not receive connection: {other:?}"),
            }
        };
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        assert!(line.contains("mesimon-amb-1513-deploy"), "peer read ask before drop: {line}");
        drop(stream);
        drop(listener);
    });

    match ask_board(&mut ca, sa, &name, "mesimon-amb-1513-deploy") {
        Response::AgentBoardAskUnknown { board, reply, reason, detail } => {
            assert_eq!(board, name);
            assert!(!reply);
            assert!(reason.contains("closed the connection"), "{reason}");
            assert!(detail.contains("may have queued or delivered"), "{detail}");
            assert!(detail.contains("resending blindly"), "{detail}");
        }
        other => panic!("expected explicit ambiguous receipt, got {other:?}"),
    }
    peer_drop.join().unwrap();

    let touches = touches_of(&mut ca);
    assert!(
        touches.iter().any(|t| t.action == TouchAction::Uncertain && t.path == root),
        "touch is Uncertain rather than Refused: {touches:?}"
    );
    assert!(
        !touches.iter().any(|t| t.action == TouchAction::Refused && t.path == root),
        "must not present ambiguous outcome as clean Refused: {touches:?}"
    );
    let feed_a = a.paths.state_dir.join("activity.jsonl");
    wait_until(Duration::from_secs(5), "unknown outcome in A's feed", || {
        std::fs::read_to_string(&feed_a).is_ok_and(|f| {
            f.lines().any(|l| l.contains("\"ask_board\"") && l.contains("\"unknown\""))
        })
    });

    // An incoming ask from that peer while our send was ambiguous is NOT falsely
    // stamped `reply: true` (the peer may have dropped our send and asked its own
    // question); a subsequent confirmed outbound ask settles the exchange cleanly.
    let got_a = a.stub.as_ref().unwrap().with_file_name("got.txt");
    match ca.send(
        Principal::Peer { board: root.clone() },
        Command::PeerAsk {
            crown_key: "T-7".into(),
            crown_title: "Peer crown".into(),
            text: "mesimon-amb-1513-question".into(),
            ask: None,
        },
    ) {
        Response::PeerAsked(PeerAnswer { reply, .. }) => {
            assert!(!reply, "unconfirmed outbound ask must not stamp incoming ask as reply");
        }
        other => panic!("peer ask to A: {other:?}"),
    }
    wait_until(Duration::from_secs(10), "peer question to land in A's pane", || {
        std::fs::read_to_string(&got_a).unwrap_or_default().contains("mesimon-amb-1513-question")
    });
    let text_a = std::fs::read_to_string(&got_a).unwrap();
    assert!(
        text_a.contains(&format!("The crown of the {name} board (T-7 \"Peer crown\") asks:")),
        "rendered with Board ask template rather than false reply: {text_a}"
    );
    assert!(touches_of(&mut ca).iter().any(|t| t.action == TouchAction::Received));
}

/// A receiving board whose tmux hangs (T-2078). Its writer pastes a mid-turn
/// ask before it answers, so the asking daemon's wait runs out on words that
/// were taken: the receipt still says where they are. An ask that board had
/// not come to yet is withdrawn, never left to land after a refusal.
#[test]
fn a_peer_with_a_slow_tmux_still_gives_each_ask_its_real_outcome() {
    use std::time::Duration;

    let Some(a) = Harness::boot_with_env("slowa", Some(STUB), &[("MESIMON_PEER_WAIT_MS", "300")])
    else {
        return;
    };
    let home = a.dir.join("home");
    let Some(b) = Harness::boot_staged(
        "slowb",
        Some(&claude_stub(STUB)),
        &[("HOME", home.to_str().unwrap())],
        |f, _| {
            // `list-clients` is the first thing either Claude road asks tmux
            // about a mid-turn send. The marker's end frees it.
            stage_tmux(
                f,
                &format!(
                    "#!/bin/sh\nfor arg do\nif [ \"$arg\" = list-clients ]; then\nn=0\n\
                     while [ -f '{hold}' ] && [ $n -lt 400 ]; do sleep 0.05; n=$((n+1)); done\n\
                     break\nfi\ndone\nexec '{tmux}' \"$@\"\n",
                    hold = f.dir.join("hold").display(),
                    tmux = mesimon_backend_tmux::tmux_bin().display()
                ),
            )
        },
    ) else {
        return;
    };
    let mut ca = a.client("slowa");
    let mut cb = b.client("slowb");
    let ta = ca.create_ticket("Asking crown");
    let sa = ca.spawn_claude(ta);
    let tb = cb.create_ticket("Slow crown");
    let sb = cb.spawn_claude(tb);
    assert!(matches!(ca.request(Command::CrownTicket { id: ta }), Response::Ok));
    assert!(matches!(cb.request(Command::CrownTicket { id: tb }), Response::Ok));
    a.one_turn(&mut ca, sa);
    b.prompt_turn(&mut cb, sb);
    let root = b.repo.canonicalize().unwrap().to_string_lossy().into_owned();
    let name = mesimon_core::boardlink::board_name(&root);
    assert!(matches!(ca.request(Command::LinkBoard { path: root }), Response::Ok));

    let hold = b.dir.join("hold");
    std::fs::write(&hold, "").unwrap();
    // Taken: on B's crown's card while B's writer waits on its tmux.
    match ask_board(&mut ca, sa, &name, "mesimon-slow-2078-taken") {
        Response::AgentAskedBoard { asked, .. } => {
            assert_eq!(asked.road, AskRoad::Queued, "on the card, not yet in the pane");
        }
        other => panic!("B took the words, so their outcome is known: {other:?}"),
    }
    // Not taken: still behind the first in B's writer.
    match ask_board(&mut ca, sa, &name, "mesimon-slow-2078-withdrawn") {
        Response::Err { message } => assert!(message.contains("can be made again"), "{message}"),
        other => panic!("B never came to these words: {other:?}"),
    }
    assert!(!a.feed().lines().any(|l| l.contains("\"ask_board\"") && l.contains("\"unknown\"")));
    std::fs::remove_file(&hold).unwrap();

    let got = || {
        std::fs::read_to_string(b.stub.as_ref().unwrap().with_file_name("got.txt"))
            .unwrap_or_default()
    };
    wait_until(Duration::from_secs(10), "the taken words to land in B's pane", || {
        got().contains("mesimon-slow-2078-taken")
    });
    hook_send(&b.paths.hook_sock(), &sb.to_string(), "UserPromptSubmit", "{}");
    wait_until(Duration::from_secs(5), "B's queue to clear", || {
        pending_of(&mut cb, Some(tb)).is_empty()
    });
    // Made again after the refusal, the same words land once.
    match ask_board(&mut ca, sa, &name, "mesimon-slow-2078-withdrawn") {
        Response::AgentAskedBoard { .. } => {}
        other => panic!("the ask made again: {other:?}"),
    }
    wait_until(Duration::from_secs(10), "the ask made again to land", || {
        got().contains("mesimon-slow-2078-withdrawn")
    });
    let got = got();
    for words in ["mesimon-slow-2078-taken", "mesimon-slow-2078-withdrawn"] {
        assert_eq!(got.matches(words).count(), 1, "{words} once: {got}");
    }
}

#[test]
fn upgrading_keeps_the_crown_but_never_replays_its_or_a_peers_words() {
    use mesimon_core::command::{Deliver, CROWN_UPGRADE, CROWN_UPGRADE_TEXT};
    let Some(h) = Harness::boot("upgrade-words", Some(STUB)) else { return };
    let remote = TestFixture::new("upgrade-peer");
    let repo = remote.dir.join("repo");
    init_repo(&repo, "README", "peer fixture");
    let root = repo.canonicalize().unwrap().to_string_lossy().into_owned();
    let mut c = h.client("upgrade");
    let crown = c.create_ticket("coordinate");
    let worker = c.create_ticket("personal worker");
    let key = c.key_of(worker);
    let sa = c.spawn_claude(crown);
    let sw = c.spawn_claude(worker);
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    assert!(matches!(c.request(Command::LinkBoard { path: root.clone() }), Response::Ok));
    h.one_turn(&mut c, sa);
    h.prompt_turn(&mut c, sw);
    assert!(matches!(
        c.crown_ask(sa, &key, "old-worker-words", Deliver::Idle, None),
        Response::AgentAsked { held_for_person: true, .. }
    ));
    assert!(matches!(
        c.send(
            Principal::Peer { board: root },
            Command::PeerAsk {
                crown_key: "T-9".into(),
                crown_title: "peer".into(),
                text: "old-peer-words".into(),
                ask: None,
            }
        ),
        Response::PeerAsked(PeerAnswer { road: AskRoad::Queued, .. })
    ));
    assert!(matches!(c.request(Command::Uncrown), Response::Ok));
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    for t in [crown, worker] {
        assert!(pending_of(&mut c, Some(t)).iter().any(|p| p.is_held()));
    }
    // Make the old writer save an actual queue while both held rows stand.
    // Only the person's start survives. The busy checkout keeps it parked.
    let start = c.create_ticket("personal start");
    assert!(matches!(
        c.request(Command::PromptSession {
            ticket: start,
            text: "personal-start".into(),
            queued: true,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
            recipient: None,
            resend: false,
            uploads: Vec::new(),
        }),
        Response::Queued { .. }
    ));
    h.restart_after(|| {
        let queue = std::fs::read_to_string(h.paths.queue_file()).unwrap();
        assert!(queue.contains("personal-start"));
        assert!(!queue.contains("old-peer-words") && !queue.contains("old-worker-words"));
        let path = h.paths.board_dir.join("board/columns.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(path, format!("crown_mode = \"supervised\"\ncrown_answers = false\n{text}"))
            .unwrap();
    });
    let mut c = h.client("upgraded");
    let Response::Board { notices, board, .. } = c.request(Command::Snapshot) else {
        panic!("snapshot")
    };
    assert_eq!(board.crown, Some(crown));
    assert!(notices.iter().any(|n| n.kind == CROWN_UPGRADE && n.text == CROWN_UPGRADE_TEXT));
    let saved = pending_of(&mut c, Some(start))
        .into_iter()
        .find(|p| p.text.as_deref() == Some("personal-start"))
        .expect("the person's start survived");
    assert!(matches!(
        c.request(Command::DropQueuedAsk { ticket: start, entry: Some(saved.entry) }),
        Response::Ok
    ));
    h.end_turn(&mut c, sw);
    for t in [crown, worker] {
        assert!(!pending_of(&mut c, Some(t)).iter().any(|p| p.is_queued_ask()));
    }
    let got = std::fs::read_to_string(h.stub.as_ref().unwrap().with_file_name("got.txt"))
        .unwrap_or_default();
    assert!(!got.contains("old-peer-words") && !got.contains("old-worker-words"));
    h.restart();
    let mut c = h.client("upgraded-again");
    let Response::Board { notices, .. } = c.request(Command::Snapshot) else { panic!("snapshot") };
    assert!(!notices.iter().any(|n| n.kind == CROWN_UPGRADE));
    let feed = std::fs::read_to_string(h.paths.state_dir.join("activity.jsonl")).unwrap();
    assert_eq!(feed.matches(CROWN_UPGRADE_TEXT).count(), 1);
}
