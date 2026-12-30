//! The board accepts Claude Code's folder trust dialog (T-844), end to end.
//!
//! The dialog comes before `SessionStart`, so no hook can say it is there:
//! a stub paints it as Claude Code 2.1.302 does (the cursor on `No, exit`,
//! `Yes, I trust this folder` under it), the daemon reads it off the pane
//! and the card reads TRUST with the dialog's words. The launch's brief
//! waits on it instead of going unsent. The board's `w`
//! (`Command::AcceptTrust`, the walk a phone's trust card asks for) presses
//! the dialog's own keys, Down and then Enter, the screen read before each;
//! the stub then paints its composer and the brief goes in by itself.
//!
//! The older folder test pins hooks. The rest use the selected road and record
//! mod submissions separately from composer input.
//!
//! A Codex seat's dialog takes the same `w` (T-871): the synthetic runtime
//! (`fake_codex_runtime.py`) paints Codex 0.163's `Trust this folder?`, the
//! cursor on `1. Trust and continue`, and Enter on it paints the composer.

// Integration-test crate: `allow-unwrap-in-tests` only reaches items marked
// #[test], not the helpers beside them, so the D26 exemption is stated here.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use common::*;

use std::time::{Duration, SystemTime};

use mesimon_core::board::{AgentProvider, Reason, SessionKind, SessionState};
use mesimon_core::command::{Command, Response};

const HOOKS: (&str, &str) = ("MESIMON_CLAUDE_ROAD", "hooks");

const BRIEF: &str = "## Brief\n\nmesimon-trust-11 the description waits for the dialog\n";

const STUB: &str =
    concat!(include_str!("../common/fake_claude_trust.py"), include_str!("../common/editor.py"));

fn keys(h: &Harness) -> String {
    std::fs::read_to_string(h.dir.join("keys.txt")).unwrap_or_default()
}

fn got(h: &Harness) -> String {
    String::from_utf8_lossy(&std::fs::read(h.dir.join("got.bin")).unwrap_or_default()).into_owned()
}

#[test]
fn the_board_trusts_the_workspace_with_the_dialog_s_own_keys_and_the_brief_follows() {
    // The composer wait is cut to 3 s: without the hold, the brief would be
    // unsent (`prompt_submit_not_ready`) well inside the wait below.
    let Some(h) = Harness::boot_bare(
        "trustok",
        Some(STUB),
        &[
            HOOKS,
            ("MESIMON_COMPOSER_WAIT_MS", "3000"),
            ("MESIMON_PANE_QUIET_MS", "600000"),
            ("MESIMON_SLEEP_MIN_AGE_MS", "0"),
        ],
    ) else {
        return;
    };
    let hooks = h.paths.hook_sock();
    let feed_path = h.paths.state_dir.join("activity.jsonl");
    let feed = || std::fs::read_to_string(&feed_path).unwrap_or_default();
    let mut c = h.client("trustok");
    let ticket = c.create_ticket("trust me");
    assert!(matches!(
        c.request(Command::WriteNote { ticket, note: None, text: BRIEF.into(), rev: None }),
        Response::NoteWritten { .. }
    ));
    // Nothing to accept yet, in words.
    err_containing(c.request(Command::AcceptTrust { ticket, hooks: false }), "no live agent");
    let sid = match c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Claude,
        submit_prompt: true,
        plan: false,
    }) {
        Response::Spawned { id, .. } => id,
        other => panic!("spawn failed: {other:?}"),
    };
    let session = sid.to_string();

    // (1) The dialog reads TRUST off the screen, with its words, before any
    // hook has fired.
    c.await_state(sid, "the trust dialog", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Trust }
    });
    assert_eq!(c.record(sid).detail.as_deref(), Some("Claude Code asks to trust this folder"));

    // (2) The brief waits on the dialog: past the composer wait, nothing
    // went unsent, nothing was abandoned, and no key went by itself.
    std::thread::sleep(Duration::from_secs(5));
    let rec = c.record(sid);
    assert_eq!(rec.state, SessionState::RequiresAction { reason: Reason::Trust });
    assert!(rec.unsent.is_none(), "the brief went unsent: {:?}", rec.unsent);
    assert!(rec.pending_submit, "the launch's words are still owed");
    let abandoned = ["prompt_submit_abandoned", "prompt_submit_not_ready"];
    assert!(!abandoned.iter().any(|w| feed().contains(w)), "{}", feed());
    assert_eq!(keys(&h), "", "a key went into the dialog with nobody asking");
    assert_eq!(got(&h), "", "words went in past the dialog");

    // (3) The board's `w`: the dialog's own keys, Down to the Yes row and
    // Enter on it, the screen read before each; a second press while the
    // first walks is refused.
    assert!(matches!(c.request(Command::AcceptTrust { ticket, hooks: false }), Response::Ok));
    err_containing(c.request(Command::AcceptTrust { ticket, hooks: false }), "already trusting");
    wait_until(Duration::from_secs(10), "the dialog's Yes", || h.dir.join("trusted").exists());
    assert_eq!(keys(&h), "Down\nEnter\n");

    // (4) Claude Code starts: the composer paints, `SessionStart` fires, the
    // brief goes in as any launch's does, and the feed says the accept took.
    hook_send(&hooks, &session, "SessionStart", r#"{"source":"startup"}"#);
    c.await_state(sid, "the agent started", |s| {
        matches!(s, SessionState::Idle { .. } | SessionState::Running)
    });
    wait_until(Duration::from_secs(15), "the brief pasted", || {
        got(&h).contains("mesimon-trust-11")
    });
    wait_until(Duration::from_secs(10), "the accept's feed line", || {
        feed().contains(r#""cmd":"trust_accept""#) && feed().contains(r#""outcome":"answered""#)
    });
    let rec = c.record(sid);
    assert!(rec.unsent.is_none(), "{:?}", rec.unsent);
    assert_eq!(keys(&h), "Down\nEnter\n", "no key went after the accept");
    // And nothing to accept any more.
    err_containing(c.request(Command::AcceptTrust { ticket, hooks: false }), "no trust dialog");
}

const REPO_TITLE: &str = "Repository trust fixture";
const REPO_BRIEF: &str = "First line of the brief.\n\nA second paragraph.";

// One measured frame per release on each road, covering both terminal layouts.
fn repository_frames() -> [&'static str; 2] {
    if test_road() == "mod" {
        [
            include_str!(
                "../../../mesimon-daemon/src/fixtures/trust-dialog-2.1.340/compact-80.txt"
            ),
            include_str!(
                "../../../mesimon-daemon/src/fixtures/trust-dialog-2.1.341/worktree-120.txt"
            ),
        ]
    } else {
        [
            include_str!(
                "../../../mesimon-daemon/src/fixtures/trust-dialog-2.1.340/worktree-80.txt"
            ),
            include_str!(
                "../../../mesimon-daemon/src/fixtures/trust-dialog-2.1.341/compact-80.txt"
            ),
        ]
    }
}

fn repository_start(
    frame: &str,
    bridge: &str,
    submit: bool,
) -> Option<(Harness, TestClient, uuid::Uuid)> {
    let env = [("MESIMON_MOD_BRIDGE_WAIT_MS", "5000")];
    let h = Harness::boot_staged("repotrust", Some(STUB), &env, |owner, repo| {
        init_repo(repo, "file", "fixture");
        std::fs::write(owner.dir.join("startup-screen"), frame).unwrap();
        std::fs::write(owner.dir.join("mod-submit-aside"), "").unwrap();
        if !bridge.is_empty() {
            std::fs::write(owner.dir.join(bridge), "").unwrap();
        }
    })?;
    let mut c = h.client("repotrust");
    let id = c.create_ticket(REPO_TITLE);
    assert!(matches!(
        c.request(Command::WriteNote {
            ticket: id,
            note: None,
            text: REPO_BRIEF.into(),
            rev: None
        }),
        Response::NoteWritten { .. }
    ));
    assert!(matches!(
        c.request(Command::SetWorkspace {
            id,
            workspace: Some(mesimon_core::board::WorkspaceStrategy::Worktree)
        }),
        Response::Ok
    ));
    assert!(matches!(
        c.request(Command::SpawnSession {
            ticket: id,
            kind: SessionKind::Claude,
            submit_prompt: submit,
            plan: false
        }),
        Response::Provisioning
    ));
    wait_until(Duration::from_secs(15), "the worktree dialog painted", || {
        h.dir.join("painted").exists()
    });
    let rec = c.board().sessions.into_iter().find(|s| s.ticket == id).unwrap();
    assert_eq!(rec.road == mesimon_core::road::Road::Mod, test_road() == "mod");
    Some((h, c, rec.id))
}

fn person_keys(h: &Harness, c: &mut TestClient, id: uuid::Uuid, keys: &[&str]) {
    assert!(tmux(&h.paths.tmux_sock())
        .args(["send-keys", "-t", &c.record(id).sid16()])
        .args(keys)
        .status()
        .unwrap()
        .success());
}

fn aside(h: &Harness) -> String {
    std::fs::read_to_string(h.dir.join("submitted.txt")).unwrap_or_default()
}

#[test]
fn repository_trust_is_named_within_two_seconds_of_paint() {
    for frame in repository_frames() {
        let Some((h, mut c, id)) = repository_start(frame, "", true) else { return };
        let painted = std::fs::metadata(h.dir.join("painted")).unwrap().modified().unwrap();
        loop {
            let rec = c.record(id);
            assert!(
                SystemTime::now().duration_since(painted).unwrap() < Duration::from_secs(2),
                "late trust: {:?}",
                rec.state
            );
            if rec.on_trust_dialog() {
                assert_eq!(
                    rec.detail.as_deref(),
                    Some("Claude Code asks to trust this repository")
                );
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

fn repository_delivery(frame: &str, bridge: &str) {
    let Some((h, mut c, id)) = repository_start(frame, bridge, true) else { return };
    // Wait until the old ten-second generic probe would have fired. This
    // delivery assertion can fail independently of the recognition deadline.
    std::thread::sleep(Duration::from_secs(12));
    assert!(
        keys(&h).is_empty() && got(&h).is_empty() && aside(&h).is_empty(),
        "input before the person's answer"
    );
    person_keys(&h, &mut c, id, &["Down", "Enter"]);
    wait_until(Duration::from_secs(3), "person answered in pane", || {
        h.dir.join("trusted").exists()
    });
    let session = id.to_string();
    hook_send(&h.paths.hook_sock(), &session, "SessionStart", r#"{"source":"startup"}"#);
    if bridge == "mod-hold-bridge" {
        // The guarded retry (500 ms) must precede the bridge's first poll.
        std::thread::sleep(Duration::from_millis(1250));
        std::fs::remove_file(h.dir.join(bridge)).unwrap();
    }
    let by_mod = test_road() == "mod" && bridge != "mod-silent";
    wait_until(Duration::from_secs(12), "one submitted brief", || {
        if by_mod {
            !aside(&h).is_empty()
        } else {
            got(&h).split_once("\x1b[201~").is_some_and(|(_, after)| after.contains(['\r', '\n']))
        }
    });
    hook_send(&h.paths.hook_sock(), &session, "UserPromptSubmit", "{}");
    wait_until(Duration::from_secs(4), "receipt", || !c.record(id).pending_submit);
    let input = got(&h).replace('\r', "\n");
    let full = format!("{REPO_TITLE}\n\n{REPO_BRIEF}");
    if by_mod {
        assert_eq!(aside(&h), format!("{full}\n"));
        assert!(input.is_empty(), "mod also pasted: {input:?}");
    } else {
        let expected = if test_road() == "mod" { full } else { format!("\n\n{REPO_BRIEF}") };
        assert_eq!(input, format!("\x1b[200~{expected}\x1b[201~\n"));
        assert!(aside(&h).is_empty());
    }
    assert_eq!(keys(&h), "Down\nEnter\n");
    assert!(!h.feed().contains("prompt_submit_abandoned"));
}

#[test]
fn the_brief_survives_repository_trust_and_a_late_bridge() {
    for frame in repository_frames() {
        repository_delivery(frame, "mod-hold-bridge");
    }
}

#[test]
fn repository_trust_with_an_early_bridge_sends_once() {
    if test_road() == "mod" {
        repository_delivery(repository_frames()[1], "");
    }
}

#[test]
fn repository_trust_with_no_bridge_sends_once_by_paste() {
    if test_road() == "mod" {
        repository_delivery(repository_frames()[1], "mod-silent");
    }
}

#[test]
fn repository_trust_decline_quit_and_plain_start_submit_nothing() {
    for (submit, keys) in
        [(true, &["Enter"][..]), (true, &["q"][..]), (false, &["Down", "Enter"][..])]
    {
        let Some((h, mut c, id)) = repository_start(repository_frames()[1], "", submit) else {
            return;
        };
        c.await_state(id, "trust", |s| {
            *s == (SessionState::RequiresAction { reason: Reason::Trust })
        });
        person_keys(&h, &mut c, id, keys);
        if submit {
            c.await_state(id, "pane exit", |s| !s.has_pane());
        } else {
            wait_until(Duration::from_secs(3), "person answered in pane", || {
                h.dir.join("trusted").exists()
            });
            hook_send(
                &h.paths.hook_sock(),
                &id.to_string(),
                "SessionStart",
                r#"{"source":"startup"}"#,
            );
            c.await_state(id, "plain start ready", |s| matches!(s, SessionState::Idle { .. }));
        }
        assert!(aside(&h).is_empty() && got(&h).is_empty());
        assert!(!c.record(id).pending_submit);
    }
}

const FOLDER_358: &str =
    include_str!("../../../mesimon-daemon/src/fixtures/trust-dialog-2.1.358/folder-80.txt");
const REPOSITORY_358: &str =
    include_str!("../../../mesimon-daemon/src/fixtures/trust-dialog-2.1.358/repository-80.txt");

/// The brief is in, whole and once: down the mod, or by paste. A mod seat
/// whose `SessionStart` is over ten seconds out takes the paste road too.
fn await_brief(h: &Harness, c: &mut TestClient, id: uuid::Uuid) {
    wait_until(Duration::from_secs(20), "one submitted brief", || {
        !aside(h).is_empty()
            || got(h).split_once("\x1b[201~").is_some_and(|(_, after)| after.contains(['\r', '\n']))
    });
    hook_send(&h.paths.hook_sock(), &id.to_string(), "UserPromptSubmit", "{}");
    wait_until(Duration::from_secs(4), "receipt", || !c.record(id).pending_submit);
    let words = aside(h) + &got(h);
    assert_eq!(words.matches("A second paragraph.").count(), 1, "{words:?}");
    assert!(!h.feed().contains("prompt_submit_abandoned"), "{}", h.feed());
}

/// Claude Code 2.1.358's two questions, reworded (T-2085): the board names
/// each, and one `w` answers it with its own keys, the repository's included.
#[test]
fn one_board_press_trusts_the_reworded_folder_and_repository() {
    for (screen, detail) in [
        (FOLDER_358, "Claude Code asks to trust this folder"),
        (REPOSITORY_358, mesimon_core::board::CLAUDE_REPOSITORY_TRUST),
    ] {
        let Some((h, mut c, id)) = repository_start(screen, "", true) else { return };
        c.await_state(id, "trust", |s| {
            *s == (SessionState::RequiresAction { reason: Reason::Trust })
        });
        let rec = c.record(id);
        assert_eq!(rec.detail.as_deref(), Some(detail));
        assert_eq!(keys(&h), "", "a key went in with nobody asking");
        let accept = Command::AcceptTrust { ticket: rec.ticket, hooks: false };
        assert!(matches!(c.request(accept.clone()), Response::Ok));
        err_containing(c.request(accept), "already trusting");
        wait_until(Duration::from_secs(10), "the dialog's Yes", || h.dir.join("trusted").exists());
        let hooks = h.paths.hook_sock();
        hook_send(&hooks, &id.to_string(), "SessionStart", r#"{"source":"startup"}"#);
        await_brief(&h, &mut c, id);
        assert_eq!(keys(&h), "Down\nEnter\n", "one arrow, one Enter");
        wait_until(Duration::from_secs(10), "the accept's feed line", || {
            h.feed().contains(r#""outcome":"answered""#)
        });
    }
}

/// A startup screen the board cannot name (T-2085) reads SETUP once the
/// ten-second probe has looked, and the words wait behind it as behind trust.
/// The composer ends the wait, a `SessionStart` or not.
#[test]
fn the_brief_waits_behind_a_startup_screen_nothing_reads() {
    for heard in [true, false] {
        let odd = FOLDER_358.replace("Trust this folder?", "A question of a later release");
        let Some((h, mut c, id)) = repository_start(&odd, "", true) else { return };
        let setup = SessionState::RequiresAction { reason: Reason::StartupModal };
        wait_until(Duration::from_secs(20), "SETUP", || c.record(id).state == setup);
        std::thread::sleep(Duration::from_secs(3));
        let rec = c.record(id);
        assert!(rec.pending_submit && rec.unsent.is_none(), "still owed: {:?}", rec.unsent);
        assert!(keys(&h).is_empty() && got(&h).is_empty() && aside(&h).is_empty());
        // The board has no answer for a screen it cannot read.
        err_containing(
            c.request(Command::AcceptTrust { ticket: rec.ticket, hooks: false }),
            "no trust dialog",
        );
        person_keys(&h, &mut c, id, &["Down", "Enter"]);
        wait_until(Duration::from_secs(3), "answered in its pane", || {
            h.dir.join("trusted").exists()
        });
        if heard {
            let hooks = h.paths.hook_sock();
            hook_send(&hooks, &id.to_string(), "SessionStart", r#"{"source":"startup"}"#);
        }
        await_brief(&h, &mut c, id);
        assert_eq!(keys(&h), "Down\nEnter\n");
    }
}

/// A pane that ends on that screen ends the wait too: nothing is held.
#[test]
fn a_startup_screen_that_dies_holds_nothing() {
    let odd = FOLDER_358.replace("Trust this folder?", "A question of a later release");
    let Some((h, mut c, id)) = repository_start(&odd, "", true) else { return };
    let setup = SessionState::RequiresAction { reason: Reason::StartupModal };
    wait_until(Duration::from_secs(20), "SETUP", || c.record(id).state == setup);
    person_keys(&h, &mut c, id, &["Enter"]);
    c.await_state(id, "pane exit", |s| !s.has_pane());
    wait_until(Duration::from_secs(5), "nothing owed", || !c.record(id).pending_submit);
    assert!(got(&h).is_empty() && aside(&h).is_empty());
}

/// A new crown whose person says No to the folder still says hello once it is
/// started again and trusted (T-2085).
#[test]
fn a_crown_declined_once_still_says_hello() {
    let env = [("MESIMON_MOD_BRIDGE_WAIT_MS", "5000")];
    let Some(h) = Harness::boot_staged("trusthello", Some(STUB), &env, |owner, _| {
        std::fs::write(owner.dir.join("startup-screen"), FOLDER_358).unwrap();
        std::fs::write(owner.dir.join("mod-submit-aside"), "").unwrap();
    }) else {
        return;
    };
    let mut c = h.client("trusthello");
    let ticket = c.create_ticket(mesimon_core::board::CROWN_TITLE);
    assert!(matches!(c.request(Command::CrownTicket { id: ticket }), Response::Ok));
    let trust = SessionState::RequiresAction { reason: Reason::Trust };
    let id = match c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Claude,
        submit_prompt: true,
        plan: false,
    }) {
        Response::Spawned { id, .. } => id,
        other => panic!("spawn failed: {other:?}"),
    };
    c.await_state(id, "trust", |s| *s == trust);
    person_keys(&h, &mut c, id, &["Enter"]);
    c.await_state(id, "pane exit", |s| !s.has_pane());
    assert!(got(&h).is_empty() && aside(&h).is_empty());

    let back = c.request(Command::ResumeSession { id, confirm: true });
    assert!(!matches!(back, Response::Err { .. }), "{back:?}");
    let mut again = None;
    wait_until(Duration::from_secs(15), "the question again", || {
        again = c.board().sessions.into_iter().find(|s| s.ticket == ticket && s.state == trust);
        again.is_some()
    });
    let id = again.unwrap().id;
    assert!(matches!(c.request(Command::AcceptTrust { ticket, hooks: false }), Response::Ok));
    wait_until(Duration::from_secs(10), "the dialog's Yes", || h.dir.join("trusted").exists());
    let hooks = h.paths.hook_sock();
    hook_send(&hooks, &id.to_string(), "SessionStart", r#"{"source":"startup"}"#);
    let title = mesimon_core::board::CROWN_TITLE;
    wait_until(Duration::from_secs(20), "its hello sent", || {
        if test_road() == "mod" {
            aside(&h).contains(title)
        } else {
            let got = got(&h);
            got.contains(title) && got.ends_with(['\r', '\n'])
        }
    });
}

#[test]
fn the_board_trusts_a_codex_seat_s_folder_and_the_prompt_follows() {
    codex_trust(Some("Quit"), false);
}

#[test]
fn the_board_trusts_codex_166_and_the_prompt_follows() {
    codex_trust(Some("Back to Agent Command Center"), false);
}

#[test]
fn one_board_press_trusts_hooks_directly_or_after_the_folder() {
    codex_trust(None, true);
    codex_trust(Some("Quit"), true);
}

fn codex_trust(back: Option<&str>, hooks: bool) {
    let Some(h) = Harness::boot_bare("trustcodex", None, &[]) else { return };
    init_repo(&h.repo, "a.txt", "hello\n");
    // The runtime lives beside the board, named to the daemon on a restart
    // (its env is read at spawn), and opens on the trust dialog.
    h.fake_codex();
    let review = hooks.then(|| {
        include_str!("../../../mesimon-daemon/src/fixtures/codex-trust-0.177.3/hooks-80.txt")
            .replace('\n', "\r\n")
    });
    let screen = match back {
        Some(back) => format!("  Folder access\r\n  {}\r\n\r\n  Trust this folder? Codex can read, edit, and run files here, subject to\r\n  \
                       your permission settings.\r\n› 1. Trust and continue\r\n  2. {back}\r\n\r\n  enter continue · esc back", h.repo.display()),
        None => review.clone().unwrap(),
    };
    std::fs::write(
        h.dir.join("initial-screen.json"),
        serde_json::json!({"screen": screen, "cursor": null, "hook_review": review}).to_string(),
    )
    .unwrap();
    h.set_env("MESIMON_PANE_QUIET_MS", "600000");
    h.set_env("MESIMON_SLEEP_MIN_AGE_MS", "0");
    h.restart();
    let feed_path = h.paths.state_dir.join("activity.jsonl");
    let feed = || std::fs::read_to_string(&feed_path).unwrap_or_default();
    let mut c = h.client("trustcodex");
    assert!(matches!(
        c.request(Command::SetAgentProvider { provider: AgentProvider::Codex }),
        Response::Ok
    ));
    let ticket = c.create_ticket("mesimon-trust-871 start after the folder");
    let sid = match c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Codex,
        submit_prompt: true,
        plan: false,
    }) {
        Response::Spawned { id, .. } => id,
        other => panic!("spawn failed: {other:?}"),
    };
    let input = h.dir.join(format!("{sid}.input"));
    let typed = || String::from_utf8_lossy(&std::fs::read(&input).unwrap_or_default()).into_owned();

    // (1) The dialog reads TRUST off the screen, the prompt held behind it.
    c.await_state(sid, "the trust dialog", |s| {
        *s == SessionState::RequiresAction { reason: Reason::Trust }
    });
    let rec = c.record(sid);
    let detail = if back.is_some() {
        "Codex asks to trust this folder"
    } else {
        "Codex asks to review hooks"
    };
    assert_eq!(rec.detail.as_deref(), Some(detail));
    assert!(rec.pending_submit, "the launch's words are still owed");
    assert_eq!(typed(), "", "a key went into the dialog with nobody asking");

    // (2) One board press walks every menu it was shown to cover.
    assert!(matches!(c.request(Command::AcceptTrust { ticket, hooks }), Response::Ok));
    wait_until(Duration::from_secs(10), "the dialog's Yes", || {
        h.dir.join(format!("{sid}.trusted")).exists()
    });

    // (3) Codex starts at its composer: the projection settles on the accept
    // and the prompt goes in once, as any launch's does.
    c.await_state(sid, "the prompt after the trust", |s| *s == SessionState::Running);
    wait_until(Duration::from_secs(10), "the accept's feed line", || {
        feed().contains(r#""cmd":"trust_accept""#) && feed().contains(r#""outcome":"answered""#)
    });
    let rec = c.record(sid);
    assert!(rec.unsent.is_none() && !rec.pending_submit, "{:?}", rec.unsent);
    assert_ne!(rec.detail.as_deref(), Some(mesimon_daemon::trust_dialog::NOT_ACCEPTED));
    let typed = typed();
    let before = typed.split("\u{1b}[200~").next().unwrap_or_default();
    let folder_keys = if back.is_some() { "\n" } else { "" };
    let hook_keys = if hooks { "\u{1b}[B\n" } else { "" };
    assert_eq!(before.replace('\r', "\n"), format!("{folder_keys}{hook_keys}"), "{typed:?}");
    assert_eq!(typed.matches("mesimon-trust-871").count(), 1, "{typed:?}");
    assert_eq!(std::fs::read_to_string(h.dir.join(format!("{sid}.submits"))).unwrap(), "1");
    err_containing(c.request(Command::AcceptTrust { ticket, hooks: false }), "no trust dialog");
}
