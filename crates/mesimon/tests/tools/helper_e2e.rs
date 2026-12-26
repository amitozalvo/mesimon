//! A helper started for real (T-2033): its first prompt, the tools its launch
//! lists and the daemon admits, a wake with new words, and the main checkout
//! it runs in once its ticket's worktree was freed.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use common::*;
use mesimon_core::board::{AgentProvider, SessionKind, SessionState, WorkspaceStrategy};
use mesimon_core::command::{Command, Response};
use mesimon_core::helper::HelperDef;
use serde_json::json;
use std::time::Duration;

const STUB: &str = "#!/bin/sh\ntrap 'exit 0' TERM\nstty -icanon 2>/dev/null\n\
                    cat | while IFS= read -r line; do \
                    printf '%s\\n' \"$line\" >> \"$(dirname \"$0\")/got.txt\"; done\n";

fn review() -> HelperDef {
    HelperDef { id: "01HELPER".into(), name: "Review".into(), text: "mesimon-look-1".into() }
}

/// The board's one helper, saved as Settings saves it (T-2039) and read back
/// by the daemon started after.
fn define_helper(h: &Harness) {
    let mut c = h.client("define");
    let save = Command::SaveHelper { was: None, helper: review() };
    assert!(matches!(c.request(save), Response::Ok));
    drop(c);
    h.restart_after(|| ());
    assert_eq!(h.client("defined").board().helpers, [review()]);
}

fn start_review(ticket: ulid::Ulid, text: &str) -> Command {
    Command::StartHelper { ticket, helper: "Review".into(), tier: None, text: text.into() }
}

fn start(c: &mut TestClient, ticket: ulid::Ulid, text: &str) -> uuid::Uuid {
    let answer = c.request(start_review(ticket, text));
    assert!(!matches!(answer, Response::Err { .. }), "{answer:?}");
    wait_until(Duration::from_secs(20), "the helper's pane", || {
        c.sessions_of(ticket).iter().any(|s| s.role.is_some() && s.state.has_pane())
    });
    let mut helpers = c.sessions_of(ticket);
    helpers.retain(|s| s.role.is_some());
    assert_eq!(helpers.len(), 1, "one Review on one tier");
    helpers[0].id
}

fn session_start(h: &Harness, helper: uuid::Uuid, source: &str) {
    let body = json!({ "source": source }).to_string();
    hook_send(&h.paths.hook_sock(), &helper.to_string(), "SessionStart", &body);
}

fn hears(h: &Harness, words: &str) {
    wait_until(Duration::from_secs(30), words, || h.got().contains(words));
}

/// The files the daemon set aside in the board's folder.
fn set_aside(h: &Harness) -> Vec<String> {
    let kept = std::fs::read_dir(h.paths.board_dir.join("board")).unwrap();
    let names = kept.map(|f| f.unwrap().file_name().into_string().unwrap());
    names.filter(|n| n.contains("quarantine")).collect()
}

/// A prompt may quote a merge (T-2039): the daemon started after reads the
/// file as the board it was, and the helper is told those exact lines.
#[test]
fn a_prompt_that_quotes_a_conflict_is_delivered_after_a_restart() {
    let Some(h) = Harness::boot("helper-conflict", Some(STUB)) else { return };
    let quoted = [
        "mesimon-look-1",
        "<<<<<<< HEAD",
        "=======",
        ">>>>>>> main",
        "<<<<<<<<< HEAD",
        ">>>>>>>>> main",
        "mesimon-end-1",
    ];
    let merger = HelperDef { text: quoted.join("\n"), ..review() };
    let mut c = h.client("define");
    let save = Command::SaveHelper { was: None, helper: merger.clone() };
    assert!(matches!(c.request(save), Response::Ok));
    drop(c);
    h.restart_after(|| ());
    let mut c = h.client("defined");
    assert_eq!(c.board().helpers, [merger]);
    assert_eq!(set_aside(&h), [""; 0]);
    let ticket = c.create_ticket("a merge to look at");
    let helper = start(&mut c, ticket, "mesimon-words-2");
    session_start(&h, helper, "startup");
    hears(&h, "mesimon-words-2");
    let got = h.got();
    let lines: Vec<_> = got.lines().map(str::trim).collect();
    let at = lines.iter().position(|l| l.ends_with(quoted[0])).unwrap();
    assert_eq!(lines[at + 1..at + quoted.len()], quoted[1..], "{got}");
}

/// A conflict git left inside that prompt is still TOML: the next daemon sets
/// the file aside, and no helper starts on both sides of it. Git writes wider
/// markers where `.gitattributes` asks (`conflict-marker-size`).
#[test]
fn a_conflict_left_inside_a_prompt_starts_nobody() {
    let Some(h) = Harness::boot("helper-unresolved", Some(STUB)) else { return };
    for (n, width) in [7, 9].into_iter().enumerate() {
        let mut c = h.client("define");
        let helper = HelperDef { text: "mesimon-look-1\nours\nlast".into(), ..review() };
        assert!(matches!(c.request(Command::SaveHelper { was: None, helper }), Response::Ok));
        drop(c);
        h.restart_after(|| {
            let file = h.paths.board_dir.join("board/columns.toml");
            let text = std::fs::read_to_string(&file).unwrap();
            let [open, mid, close] = ["<", "=", ">"].map(|sign| sign.repeat(width));
            let both = format!("\n{open} HEAD\nours\n{mid}\ntheirs\n{close} main\n");
            let bad = text.replacen("\nours\n", &both, 1);
            assert_ne!(bad, text);
            std::fs::write(&file, bad).unwrap();
        });
        let mut c = h.client("after");
        assert_eq!(set_aside(&h).len(), n + 1, "{width} signs");
        assert_eq!(c.board().helpers, []);
        let ticket = c.create_ticket("nobody to start");
        let answer = c.request(start_review(ticket, ""));
        let Response::Err { message } = answer else { panic!("it started") };
        assert_eq!(message, "no helper Review on this board");
    }
}

#[test]
fn a_helper_is_briefed_narrowed_and_woken_beside_its_primary() {
    let Some(h) = Harness::boot("helper", Some(STUB)) else { return };
    define_helper(&h);
    let mut c = h.client("helper");
    let ticket = c.create_ticket("two agents");
    let primary = c.spawn_claude(ticket);
    let helper = start(&mut c, ticket, "mesimon-words-2");
    session_start(&h, helper, "startup");
    hears(&h, "mesimon-look-1");
    hears(&h, "mesimon-words-2");
    let got = h.got();
    let lines: Vec<_> = got.lines().map(str::trim).collect();
    let at = lines.iter().position(|l| l.ends_with("mesimon-look-1")).unwrap();
    assert_eq!(lines[at + 1..=at + 2], ["", "mesimon-words-2"], "{got}");

    let rec = c.record(helper);
    assert_eq!((rec.kind, rec.role.as_deref()), (SessionKind::Claude, Some("Review")));
    assert_eq!(launch_tools(&h.paths.tmux_sock(), &rec).as_deref(), Some("helper"));
    let mut shim = Shim::ready_with(&h.paths.orch_sock(), helper, &["--tools", "helper"]);
    let listed = shim.rpc("tools/list", json!({}));
    assert_eq!(listed["result"]["tools"].as_array().unwrap().len(), 8, "{listed}");
    let note = shim.call_ok("write_note", json!({"text":"# Found\nmesimon-note-3"}));
    let refused = shim.call_err("move_ticket", json!({"to_column":"DONE"}));
    assert!(refused.contains("not available to a helper"), "{refused}");
    let mut own = Shim::ready(&h.paths.orch_sock(), primary);
    let theirs = json!({"note":note["note"],"text":"taken"});
    assert!(own.call_err("write_note", theirs).contains("the helper Review's"));

    // Parked, then told more: the same helper wakes with the words.
    h.prompt_turn(&mut c, helper);
    h.end_turn(&mut c, helper);
    assert!(matches!(c.request(Command::SleepSession { id: helper }), Response::Ok));
    c.await_state(helper, "sleeping", |s| *s == SessionState::Sleeping);
    // Its definition deleted (T-2039), it is still told; no ticket starts one.
    assert!(matches!(c.request(Command::DeleteHelper { helper: review() }), Response::Ok));
    let other = c.create_ticket("no helper here");
    let answer = c.request(start_review(other, ""));
    let Response::Err { message } = answer else { panic!("a deleted helper started") };
    assert_eq!(message, "no helper Review on this board");
    assert_eq!(start(&mut c, ticket, "mesimon-more-4"), helper);
    session_start(&h, helper, "resume");
    hears(&h, "mesimon-more-4");
    assert!(c.record(primary).state.has_pane(), "the primary was left as it was");

    // Words bound to it (T-2034) are typed into its pane, and into nobody's
    // once the session they name is not the ticket's.
    h.prompt_turn(&mut c, helper);
    h.end_turn(&mut c, helper);
    let ask = |session, text: &str| Command::PromptSessionBound {
        ticket,
        session,
        text: text.into(),
        queued: false,
        immediately: false,
        accept_plan: false,
        plan: false,
        tier: None,
        resume: false,
        resend: false,
        uploads: Vec::new(),
    };
    let sent = c.request(ask(helper, "mesimon-bound-5"));
    assert!(!matches!(sent, Response::Err { .. }), "{sent:?}");
    hears(&h, "mesimon-bound-5");

    // What goes with the words is the helper's to read.
    let Response::AttachmentUploaded { upload } = c.request(Command::UploadAttachment {
        file: Some(mesimon_core::attachment::FileUpload { ticket, name: "sums.txt".into() }),
        upload: None,
        offset: 0,
        data: "bWVzaW1vbi1maWxlLTc=".into(), // mesimon-file-7
        complete: true,
    }) else {
        panic!("not uploaded")
    };
    h.prompt_turn(&mut c, helper);
    h.end_turn(&mut c, helper);
    let mut with_file = ask(helper, &format!("see [sums.txt](mesimon-attachment:{upload})"));
    if let Command::PromptSessionBound { uploads, .. } = &mut with_file {
        uploads.push(upload);
    }
    let sent = c.request(with_file);
    assert!(!matches!(sent, Response::Err { .. }), "{sent:?}");
    let read =
        shim.call("read_attachment", json!({ "attachment": upload.to_string(), "offset": 0 }));
    assert!(read.to_string().contains("mesimon-file-7"), "{read}");
    match c.request(ask(uuid::Uuid::from_u128(9), "mesimon-lost-6")) {
        Response::Err { message } => {
            assert_eq!(message, mesimon_core::command::BOUND_SESSION_GONE)
        }
        other => panic!("{other:?}"),
    }
    assert!(!h.got().contains("mesimon-lost-6"));

    // Closed by another client under an open field: the words go to nobody,
    // and its conversation is not started again for them.
    assert!(matches!(c.request(Command::KillSession { id: helper }), Response::Ok));
    c.await_state(helper, "exited", |s| matches!(s, SessionState::Exited { .. }));
    match c.request(ask(helper, "mesimon-late-8")) {
        Response::Err { message } => {
            assert_eq!(message, mesimon_core::command::BOUND_SESSION_ENDED)
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(c.record(helper).state, SessionState::Exited { .. }));
    assert!(!h.got().contains("mesimon-late-8"));
}

#[test]
fn a_helper_reads_the_main_checkout_once_the_worktree_is_gone() {
    let Some(h) = Harness::boot("helper-root", Some(STUB)) else { return };
    init_repo(&h.repo, ".gitignore", "target/\n.mesimon/\n");
    define_helper(&h);
    let mut c = h.client("helper-root");
    let (ticket, sid, branch, path) = ready(&mut c, "landed");
    quiet(&mut c, ticket, sid);
    git(&h.repo, &["merge", "--ff-only", &branch]);
    let to_done = Command::MoveTicket { id: ticket, column: "DONE".into(), before: None };
    assert!(matches!(c.request(to_done), Response::Ok));
    wait_until(Duration::from_secs(30), "the worktree to be freed", || {
        wt_of(&mut c, ticket).is_some_and(|w| w.status == "evicted")
    });
    let helper = start(&mut c, ticket, "");
    let cwd = std::path::PathBuf::from(c.record(helper).cwd);
    assert_eq!(cwd.canonicalize().unwrap(), h.repo.canonicalize().unwrap());
    assert!(!path.exists(), "no tree was cut for it");
    assert_eq!(wt_of(&mut c, ticket).unwrap().status, "evicted");
}

/// A board whose agents run on `provider`'s stand-in, with the helper on it.
fn provider_bed(name: &str, provider: AgentProvider) -> Option<Harness> {
    let quiet = [("MESIMON_PANE_QUIET_MS", "600000")];
    let h = Harness::boot_staged(name, None, &quiet, |owner, repo| {
        init_repo(repo, "README.md", "helper fixture.\n");
        let agy = owner.dir.join("fake_agy.py");
        std::fs::write(&agy, include_str!("../common/fake_agy.py")).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o700);
        std::fs::set_permissions(&agy, mode).unwrap();
        let home = owner.dir.join("agy-home");
        std::fs::create_dir_all(&home).unwrap();
        let list = json!({ "trustedWorkspaces": [repo.display().to_string()] });
        std::fs::write(home.join("settings.json"), list.to_string()).unwrap();
        owner.set_env("MESIMON_AGY_BIN", agy);
        owner.set_env("MESIMON_AGY_HOME", home);
        owner.fake_codex();
    })?;
    define_helper(&h);
    let mut c = h.client("provider");
    assert!(matches!(c.request(Command::SetAgentProvider { provider }), Response::Ok));
    Some(h)
}

#[test]
fn an_agy_helper_takes_its_first_prompt_and_its_own_brief() {
    let Some(h) = provider_bed("helper-agy", AgentProvider::Agy) else { return };
    let mut c = h.client("helper-agy");
    let ticket = c.create_ticket("agy helper");
    let helper = start(&mut c, ticket, "mesimon-words-2");
    assert_eq!(c.record(helper).kind, SessionKind::Agy);
    let log = |name: &str| std::fs::read_to_string(h.dir.join(name)).unwrap_or_default();
    wait_until(Duration::from_secs(30), "agy's first prompt", || {
        !log("agy-prompts.jsonl").is_empty()
    });
    let first: serde_json::Value =
        serde_json::from_str(log("agy-prompts.jsonl").lines().next().unwrap()).unwrap();
    assert_eq!(first["text"], "mesimon-look-1\n\nmesimon-words-2");
    let answers: Vec<serde_json::Value> = log("agy-stdout.jsonl")
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .filter_map(|v: serde_json::Value| serde_json::from_str(v["stdout"].as_str()?).ok())
        .collect();
    let told = |v: &serde_json::Value| {
        v["injectSteps"][0]["systemMessage"]["systemMessage"] == mesimon_core::brief::FOR_HELPER
    };
    assert!(answers.iter().any(told), "{answers:?}");
}

#[test]
fn a_codex_helper_takes_its_first_prompt_and_its_own_tools() {
    let Some(h) = provider_bed("helper-codex", AgentProvider::Codex) else { return };
    let mut c = h.client("helper-codex");
    let ticket = c.create_ticket("codex helper");
    let helper = start(&mut c, ticket, "mesimon-words-2");
    let rec = c.record(helper);
    assert_eq!(rec.kind, SessionKind::Codex);
    let input = h.dir.join(format!("{helper}.input"));
    wait_until(Duration::from_secs(30), "Codex's first prompt", || {
        std::fs::read(&input).is_ok_and(|b| {
            let text = String::from_utf8_lossy(&b).replace('\r', "\n");
            text.contains("mesimon-look-1\n\nmesimon-words-2")
        })
    });
    let config = rec.argv.iter().position(|a| a == "--config").unwrap();
    let config = std::fs::read_to_string(&rec.argv[config + 1]).unwrap();
    let config: serde_json::Value = serde_json::from_str(&config).unwrap();
    assert!(config["env"].to_string().contains(r#"["MESIMON_AGENT_BRIEF","helper"]"#), "{config}");
}

/// The crown's tools on a helper, through its own shim (T-2036): started
/// beside a primary, told of at its turn's end with the note it wrote, asked,
/// read, parked and woken, with the primary left as it was.
#[test]
fn the_crown_runs_a_helper_beside_a_primary() {
    let Some(h) = Harness::boot("helper-crown", Some(STUB)) else { return };
    define_helper(&h);
    let mut c = h.client("helper-crown");
    let (crown, ticket) = (c.create_ticket("the crown"), c.create_ticket("two agents"));
    let (sa, primary) = (c.spawn_claude(crown), c.spawn_claude(ticket));
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    for id in [sa, primary] {
        h.prompt_turn(&mut c, id);
        h.end_turn(&mut c, id);
    }
    let key = c.board().ticket(ticket).unwrap().short_key.clone();
    let mut shim = Shim::ready(&h.paths.orch_sock(), sa);
    let seen = |shim: &mut Shim| {
        shim.call_ok("get_ticket", json!({ "key": key }))["seen"].as_str().unwrap().to_string()
    };
    let listed = shim.call_ok("list_board", json!({}));
    assert_eq!(listed["helpers"], json!(["Review"]), "{listed}");

    // A helper works in its ticket's folder: no workspace, no plan.
    let at = seen(&mut shim);
    let both = json!({ "key": key, "seen": at, "helper": "Review", "workspace": "worktree" });
    assert!(shim.call_err("start_agent", both).contains("without helper"));
    let started = shim.call_ok(
        "start_agent",
        json!({ "key": key, "seen": at, "helper": "review", "text": "mesimon-words-2" }),
    );
    let name = started["helper"].as_str().unwrap().to_string();
    assert!(name.starts_with("Review ∙ "), "{started}");
    let helper_of =
        |c: &mut TestClient| c.sessions_of(ticket).into_iter().find(|s| s.role.is_some());
    wait_until(Duration::from_secs(20), "the helper's pane", || {
        helper_of(&mut c).is_some_and(|s| s.state.has_pane())
    });
    let helper = helper_of(&mut c).unwrap().id;
    assert_eq!(c.record(helper).started_by, Some(crown));
    session_start(&h, helper, "startup");
    hears(&h, "mesimon-look-1");
    hears(&h, "mesimon-words-2");

    // Its answer is a note, and the wake names both.
    h.prompt_turn(&mut c, helper);
    let mut own = Shim::ready_with(&h.paths.orch_sock(), helper, &["--tools", "helper"]);
    own.call_ok("write_note", json!({ "text": "# Two bugs\nmesimon-note-3" }));
    h.end_turn(&mut c, helper);
    hears(&h, &format!("{name} finished its turn"));
    hears(&h, "note \"Two bugs\"");
    h.prompt_turn(&mut c, sa);
    let view = shim.call_ok("get_ticket", json!({ "key": key }));
    let row = &view["helpers"][0];
    assert_eq!((row["state"].as_str(), row["started_by"].as_str()), (Some("idle"), Some("crown")));
    let note = row["notes"][0]["id"].as_str().unwrap();
    let read = shim.call_ok_text("read_note", json!({ "key": key, "note": note }));
    assert!(read.contains("mesimon-note-3"), "{read}");

    // More words for it, then parked: it alone.
    let at = seen(&mut shim);
    let ask = json!({ "key": key, "seen": at, "helper": "Review", "text": "mesimon-more-4" });
    assert_eq!(shim.call_ok("ask_agent", ask)["helper"].as_str(), Some(name.as_str()));
    // They work in one folder, so the words go in once the crown rests.
    h.end_turn(&mut c, sa);
    hears(&h, "mesimon-more-4");
    h.prompt_turn_with(&mut c, helper, "mesimon-more-4");
    h.end_turn(&mut c, helper);
    hears(&h, &format!("{name} ended its turn after your ask went in"));
    h.prompt_turn(&mut c, sa);
    // Its own screen, not the primary's beside it.
    let sample = shim.call_ok("sample_agent", json!({ "key": key, "helper": "Review" }));
    assert_eq!(sample["helper"].as_str(), Some(name.as_str()), "{sample}");
    let at = seen(&mut shim);
    let slept = shim.call_ok("sleep_agent", json!({ "key": key, "seen": at, "helper": "Review" }));
    assert_eq!(slept["helper"].as_str(), Some(name.as_str()), "{slept}");
    c.await_state(helper, "sleeping", |s| *s == SessionState::Sleeping);
    assert!(c.record(primary).state.has_pane(), "the primary was left as it was");

    // A start with words wakes the same conversation, once its old pane has
    // stopped: until then it is refused in words, as a primary's is.
    let mut woken = json!(null);
    wait_until(Duration::from_secs(20), "the wake taken", || {
        let at = seen(&mut shim);
        let again =
            json!({ "key": key, "seen": at, "helper": "Review", "text": "mesimon-again-5" });
        let reply = shim.call("start_agent", again);
        let said = reply["content"][0]["text"].as_str().unwrap();
        if reply["isError"] == true {
            assert!(said.contains("still stopping"), "{said}");
            return false;
        }
        woken = serde_json::from_str(said).unwrap();
        true
    });
    assert_eq!(woken["helper"].as_str(), Some(name.as_str()), "{woken}");
    h.end_turn(&mut c, sa);
    wait_until(Duration::from_secs(20), "its pane again", || c.record(helper).state.has_pane());
    session_start(&h, helper, "resume");
    hears(&h, "mesimon-again-5");
    assert_eq!(c.sessions_of(ticket).iter().filter(|s| s.role.is_some()).count(), 1);
}

/// T-2114, as on T-2025: a message queued for a ticket's idle agent goes in
/// while its helper works in the same folder, on a crown's shared checkout and
/// on another ticket's worktree. A shell line waits for the helper, and
/// another ticket's agent in the folder holds the words.
#[test]
fn queued_words_reach_an_idle_agent_beside_its_working_helper() {
    let Some(h) = Harness::boot("helper-beside", Some(STUB)) else { return };
    define_helper(&h);
    init_repo(&h.repo, "seed", "seed\n");
    let mut c = h.client("helper-beside");
    let crown = c.create_ticket("the crown");
    let tree = c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: "in a worktree".into(),
        workspace: Some(WorkspaceStrategy::Worktree),
        tier: None,
    });
    let Response::Created { id: tree, .. } = tree else { panic!("{tree:?}") };
    let queue = |c: &mut TestClient, ticket, text: &str| {
        c.request(Command::PromptSession {
            ticket,
            text: text.into(),
            queued: true,
            immediately: false,
            accept_plan: false,
            plan: false,
            tier: None,
            recipient: None,
            resend: false,
            uploads: Vec::new(),
        })
    };
    for (ticket, crowned) in [(crown, true), (tree, false)] {
        let spawn = Command::SpawnSession {
            ticket,
            kind: SessionKind::Claude,
            submit_prompt: false,
            plan: false,
        };
        let answer = c.request(spawn);
        assert!(!matches!(answer, Response::Err { .. }), "{answer:?}");
        wait_until(Duration::from_secs(20), "the ticket's agent", || {
            c.board().live_agent(ticket).is_some()
        });
        let main = c.board().live_agent(ticket).unwrap().id;
        if crowned {
            assert!(matches!(c.request(Command::CrownTicket { id: ticket }), Response::Ok));
        }
        h.one_turn(&mut c, main);
        h.submit_stub_line(main);
        let helper = start(&mut c, ticket, "");
        session_start(&h, helper, "startup");
        h.prompt_turn(&mut c, helper);
        assert_eq!(c.record(main).cwd, c.record(helper).cwd, "one folder");

        let words = format!("mesimon-beside-{crowned}");
        let answer = queue(&mut c, ticket, &words);
        assert!(!matches!(answer, Response::Err { .. }), "{answer:?}");
        hears(&h, &words);
        assert_eq!(c.record(helper).state, SessionState::Running, "it works on");
        h.prompt_turn_with(&mut c, main, &words);
        h.end_turn(&mut c, main);

        // A shell line is not words: it goes once the helper rests.
        let shell = format!("!echo mesimon-shell-{crowned}");
        let answer = queue(&mut c, ticket, &shell);
        assert!(matches!(answer, Response::Queued { behind_helper: true, .. }), "{answer:?}");
        std::thread::sleep(Duration::from_millis(2500));
        assert!(!h.got().contains(&shell), "the helper holds it");
        let rows = pending_of(&mut c, Some(ticket));
        assert!(rows.iter().any(|p| p.behind_helper && !p.in_flight), "{rows:?}");
        h.end_turn(&mut c, helper);
        hears(&h, &shell);
        h.prompt_turn_with(&mut c, main, &shell);
        h.end_turn(&mut c, main);
    }

    // Another ticket's agent in the shared checkout is another writer.
    let other = c.create_ticket("beside the crown");
    let busy = c.spawn_claude(other);
    h.prompt_turn(&mut c, busy);
    let answer = queue(&mut c, crown, "mesimon-behind-another");
    let Response::Queued { behind, .. } = answer else { panic!("{answer:?}") };
    assert_eq!(behind, [c.key_of(other)]);
    std::thread::sleep(Duration::from_millis(2500));
    assert!(!h.got().contains("mesimon-behind-another"));
    h.end_turn(&mut c, busy);
    hears(&h, "mesimon-behind-another");
}
