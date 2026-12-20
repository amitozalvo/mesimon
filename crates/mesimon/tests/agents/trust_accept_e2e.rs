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
//! The older folder test pins hooks. The 2.1.340 repository tests use the
//! selected road and record mod submissions separately from composer input.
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

/// Claude Code 2.1.302's folder trust dialog, as a pane shows it, then the
/// keys it takes: Down and Up move the cursor between the two rows and
/// repaint; Enter on `Yes, I trust this folder` clears the screen, asks for
/// bracketed paste and paints the composer, as Claude Code does once it
/// starts; from there every byte read is kept in `got.bin`. Every key read
/// before that is appended to `keys.txt`, and `trusted` marks the accept.
const STUB: &str = r##"#!/usr/bin/env python3
import os, sys, tty
d = os.path.dirname(os.path.abspath(sys.argv[0]))
fd = sys.stdin.fileno()
tty.setcbreak(fd)
sel = "no"
repository = os.path.isfile(os.path.join(d, "repository-trust"))
def paint():
    if repository:
        with open(os.path.join(d, "repository-trust")) as fixture:
            screen = fixture.read()
        if sel == "yes":
            screen = screen.replace(" ❯ No, exit", "   No, exit").replace("   Yes,", " ❯ Yes,")
        rows = screen.splitlines()
    else:
        rows = [
            " Accessing workspace: " + os.getcwd(), "",
            " Quick safety check: Is this a project you created or one you trust? (Like",
            " your own code, a well-known open source project, or work from your team).",
            " If not, take a moment to review what's in this folder first.", "",
            " Claude Code'll be able to read, edit, and execute files here.", "",
        ]
        rows += [" ❯ No, exit", "   Yes, I trust this folder"] if sel == "no" else ["   No, exit", " ❯ Yes, I trust this folder"]
        rows += ["", " Enter to confirm · Esc to cancel"]
    sys.stdout.write("\x1b[2J\x1b[H" + "\r\n".join(rows))
    sys.stdout.flush()
paint()
open(os.path.join(d, "painted"), "w").close()
log = open(os.path.join(d, "keys.txt"), "a")
buf = b""
while True:
    b = os.read(fd, 1)
    if not b:
        sys.exit(0)
    buf += b
    if repository and buf == b"q":
        sys.exit(0)
    if buf in (b"\x1b", b"\x1b["):
        continue
    key = {b"\x1b[B": "Down", b"\x1b[A": "Up", b"\r": "Enter", b"\n": "Enter"}.get(buf, repr(buf))
    buf = b""
    log.write(key + "\n")
    log.flush()
    if key == "Down":
        sel = "yes"
        paint()
    elif key == "Up":
        sel = "no"
        paint()
    elif key == "Enter":
        if sel == "yes":
            break
        sys.exit(0)
sys.stdout.write("\x1b[?2004h\x1b[2J\x1b[H\x1b[999;1H\x1b[3A────────────────────\r\n❯ \r\n────────────────────\r\n  ? for shortcuts\x1b[H")
sys.stdout.flush()
open(os.path.join(d, "trusted"), "w").close()
got = open(os.path.join(d, "got.bin"), "ab")
while True:
    b = os.read(fd, 4096)
    if not b:
        break
    got.write(b)
    got.flush()
"##;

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
        std::fs::write(owner.dir.join("repository-trust"), frame).unwrap();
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
        // T-1986 reverses T-570. Hooks now types the lead after trust
        // and before the separate brief. A silent mod pastes both together.
        let expected = if test_road() == "mod" {
            format!("\x1b[200~{full}\x1b[201~\n")
        } else {
            format!("{REPO_TITLE} \x1b[200~\n\n{REPO_BRIEF}\x1b[201~\n")
        };
        assert_eq!(input, expected);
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
    const FAKE_RUNTIME: &str = include_str!("../common/fake_codex_runtime.py");
    let Some(h) = Harness::boot_bare("trustcodex", None, &[]) else { return };
    init_repo(&h.repo, "a.txt", "hello\n");
    // The runtime lives beside the board, named to the daemon on a restart
    // (its env is read at spawn), and opens on the trust dialog.
    let runtime = h.dir.join("fake-codex-runtime.py");
    std::fs::write(&runtime, FAKE_RUNTIME).unwrap();
    std::fs::set_permissions(&runtime, std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .unwrap();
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
    h.set_env("MESIMON_CODEX_RUNTIME_BIN", &runtime);
    h.set_env("MESIMON_CODEX_BIN", h.dir.join("must-not-launch-real-codex"));
    h.set_env("MESIMON_CODEX_HOME", h.dir.join("synthetic-codex-home"));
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
