//! The ticket's `!` terminal (T-366, T-2030), end to end: `!` on a ticket
//! page opens THAT ticket's terminal, the board lists it with the command it
//! runs, Enter on its row steps into the same pane, its capture sends words
//! and nothing more, and `CloseTerminal` ends the pane the board drew, only
//! at its prompt. Open, it keeps its ticket on the board. It is never a
//! session; the `Bash` records saved before T-2030 are, until closed.

// Integration-test crate: `allow-unwrap-in-tests` only reaches items marked
// #[test], not the helpers beside them, so the D26 exemption is stated here.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use common::*;

use std::path::Path;
use std::time::Duration;

use mesimon_core::board::SessionKind;
use mesimon_core::command::{Command, Response, TerminalItem};
use mesimon_core::quiet::TERMINAL_OPEN;
use mesimon_core::Principal;

struct BoardTransport(TestClient);
impl mesimon_tui::client::Transport for BoardTransport {
    fn request(&mut self, command: Command) -> anyhow::Result<Response> {
        Ok(self.0.request(command))
    }
    fn poll_event(&mut self) -> bool {
        false
    }
}

/// The names of the live panes on the private server.
fn live(sock: &Path) -> Vec<String> {
    let out = tmux(sock)
        .args(["list-panes", "-a", "-F", "#{session_name}|#{pane_dead}"])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.strip_suffix("|0").map(str::to_owned))
        .collect()
}

fn terminals(c: &mut TestClient) -> Vec<TerminalItem> {
    match c.request(Command::Snapshot) {
        Response::Board { terminals, .. } => terminals,
        other => panic!("expected a board, got {other:?}"),
    }
}

fn terminal(c: &mut TestClient, ticket: ulid::Ulid) -> Option<TerminalItem> {
    terminals(c).into_iter().find(|t| t.ticket == Some(ticket))
}

fn send_keys(sock: &Path, target: &str, keys: &[&str]) {
    wait_until(Duration::from_secs(10), "the pane to take keys", || {
        tmux(sock)
            .args(["send-keys", "-t", target])
            .args(keys)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    });
}

/// `!` and straight back out.
fn open(c: &mut TestClient, ticket: Option<ulid::Ulid>) {
    let r = c.request(Command::OpenTerminal { ticket });
    assert!(matches!(r, Response::Attach { .. }), "{r:?}");
    assert!(matches!(c.request(Command::TerminalEnd), Response::Ok));
}

/// `x` on the row the board drew, once the shell is through its startup.
fn close(c: &mut TestClient, ticket: ulid::Ulid) {
    let key = terminal(c, ticket).unwrap().pane_key.unwrap();
    wait_until_says(
        Duration::from_secs(10),
        "the terminal to close",
        || c.request(Command::CloseTerminal { ticket, pane_key: key.clone() }),
        |r| matches!(r, Response::Ok),
    );
}

fn snooze(id: ulid::Ulid) -> Command {
    Command::SnoozeTicket { id, until: mesimon_core::clock::now_secs() + 600, needs_you: false }
}

fn refused(r: Response, message: &str) {
    assert!(matches!(&r, Response::Err { message: m } if m == message), "{message}: {r:?}");
}

#[test]
fn the_tickets_terminal_is_listed_previewed_entered_and_closed() {
    // `/bin/sh` on every machine: the pane runs `$SHELL`, and the daemon
    // tells a command from the shell by that name.
    let Some(h) = Harness::boot_with_env("term-close", None, &[("SHELL", "/bin/sh")]) else {
        return;
    };
    let mut c = h.client("term-close");
    let sock = h.paths.tmux_sock();
    let t = c.create_ticket("a ticket");
    let worker = c.spawn_claude(t);
    let term = format!("msmn-term-{t}");
    let close_cmd = |key: &str| Command::CloseTerminal { ticket: t, pane_key: key.into() };

    err_containing(c.request(Command::TerminalTail { ticket: Some(t), lines: 20 }), "no terminal");
    match c.request(Command::OpenTerminal { ticket: Some(t) }) {
        Response::Attach { argv } => assert_eq!(argv.last(), Some(&term)),
        other => panic!("expected the terminal's attach argv, got {other:?}"),
    }
    // Listed the moment it opens, by the pane it is; no record.
    let item = terminal(&mut c, t).expect("listed");
    let key = item.pane_key.clone().expect("its opening read the pane");
    let exact = tmux(&sock)
        .args(["display-message", "-p", "-t", &format!("={term}:0.0"), "#{pid}:#{pane_id}"])
        .output()
        .unwrap();
    assert_eq!(key, String::from_utf8_lossy(&exact.stdout).trim());
    // Nobody closes it under the person's feet.
    err_containing(c.request(close_cmd(&key)), "attached");
    assert!(matches!(c.request(Command::TerminalEnd), Response::Ok));
    for command in [close_cmd(&key), Command::TerminalCapture { ticket: t }] {
        let r = c.send(Principal::Agent { session: worker }, command);
        assert!(matches!(r, Response::Err { .. }), "an agent: {r:?}");
    }

    send_keys(&sock, &term, &["echo probe-$((3+4)); sleep 30", "Enter"]);
    wait_until(Duration::from_secs(10), "the foreground to be read", || {
        terminal(&mut c, t).is_some_and(|i| i.foreground.as_deref() == Some("sleep"))
    });
    let lines = match c.request(Command::TerminalTail { ticket: Some(t), lines: 20 }) {
        Response::PaneTail { lines, .. } => lines,
        other => panic!("terminal tail: {other:?}"),
    };
    assert!(lines.iter().any(|l| l.trim() == "probe-7"), "{lines:?}");

    // A job in it, in front or stopped behind the prompt, keeps it open.
    err_containing(c.request(close_cmd(&key)), "still running a job (sleep)");
    send_keys(&sock, &term, &["C-z"]);
    wait_until(Duration::from_secs(10), "the job to stop", || {
        terminal(&mut c, t).is_some_and(|i| i.foreground.is_none())
    });
    err_containing(c.request(close_cmd(&key)), "still running a job");
    assert!(live(&sock).contains(&term));

    // Shift+Enter freezes its output: Esc drops it, a send delivers it, and
    // the terminal is the same pane after both, no session of the ticket.
    for send in [false, true] {
        let transport = Box::new(BoardTransport(h.client("term-capture")));
        let drive = if send {
            mesimon_tui::test_support::capture_then_send
        } else {
            mesimon_tui::test_support::capture_then_cancel
        };
        let text = drive(transport, h.repo.clone(), t, None).unwrap();
        assert!(text.contains("probe-7"), "{text}");
        assert_eq!(terminal(&mut c, t).unwrap().pane_key.as_deref(), Some(&*key));
        assert!(!c.board().sessions.iter().any(|s| s.kind == SessionKind::Bash));
    }

    // Enter on its row attaches the same pane.
    assert!(matches!(c.request(Command::GatePassed), Response::Ok));
    let argv = mesimon_tui::test_support::enter_terminal(
        Box::new(BoardTransport(h.client("term-enter"))),
        h.repo.clone(),
        t,
    )
    .unwrap();
    assert_eq!(argv.last(), Some(&term));
    assert!(matches!(c.request(Command::TerminalEnd), Response::Ok));
    assert_eq!(terminal(&mut c, t).unwrap().pane_key.as_deref(), Some(&*key));

    // The job ended, `x` closes it: off the rail with the answer, and the
    // polls that follow never bring it back.
    send_keys(&sock, &term, &["kill %1; fg", "Enter"]);
    err_containing(c.request(close_cmd("1:%999")), "changed");
    close(&mut c, t);
    assert!(terminal(&mut c, t).is_none());
    assert!(!live(&sock).contains(&term));
    std::thread::sleep(Duration::from_secs(3));
    assert!(terminal(&mut c, t).is_none());

    // The next `!` is another shell, and a row drawn before it cannot end it.
    open(&mut c, Some(t));
    err_containing(c.request(close_cmd(&key)), "changed");
    // One the person left with `exit` is closed already.
    send_keys(&sock, &term, &["exit", "Enter"]);
    wait_until(Duration::from_secs(10), "the exited shell to leave the rail", || {
        terminal(&mut c, t).is_none()
    });
    assert!(matches!(c.request(close_cmd(&key)), Response::Ok));
    assert_eq!(c.board().sessions.len(), 1, "the agent's alone");
}

/// Off the board nothing lists a ticket's terminal, and on a shared checkout
/// no teardown ends it: every road there is refused while one is open.
#[test]
fn an_open_terminal_keeps_a_shared_checkout_ticket_on_the_board() {
    let env = [("SHELL", "/bin/sh"), ("MESIMON_ARCHIVE_SUGGEST_MS", "1")];
    let Some(h) = Harness::boot_with_env("term-gate", None, &env) else {
        return;
    };
    let mut c = h.client("term-gate");
    let sock = h.paths.tmux_sock();
    let crown = c.create_ticket("crown");
    let coordinator = c.spawn_claude(crown);
    assert!(matches!(c.request(Command::CrownTicket { id: crown }), Response::Ok));
    assert!(matches!(c.request(Command::SetCrownArchives { on: true }), Response::Ok));
    let mut settings = c.board().column("TODO").unwrap().settings.clone();
    settings.offers = Some(mesimon_core::board::ColumnOffers::Archive);
    assert!(matches!(
        c.request(Command::SetColumnSettings { name: "TODO".into(), settings }),
        Response::Ok
    ));
    let held = c.create_ticket("held by its terminal");
    let worker = c.spawn_claude(held);
    let key = c.key_of(held);
    open(&mut c, Some(held));
    // The checkout's own terminal holds no ticket, and opening it ends none:
    // `msmn-term` is a prefix of every ticket's terminal.
    open(&mut c, None);
    assert!(live(&sock).contains(&format!("msmn-term-{held}")));
    let free = c.create_ticket("archive candidate");

    // The snooze sleeps idle sessions on its way: a refused one touched none.
    refused(c.request(snooze(held)), TERMINAL_OPEN);
    assert!(c.record(worker).state.has_pane());
    quiet(&mut c, held, worker);

    wait_until(Duration::from_secs(10), "the free ticket alone on the archive offer", || {
        match c.request(Command::Snapshot) {
            Response::Board { resources, .. } => resources.archive_tickets == 1,
            other => panic!("{other:?}"),
        }
    });
    refused(c.request(Command::ArchiveTicket { id: held }), TERMINAL_OPEN);
    refused(c.request(snooze(held)), TERMINAL_OPEN);
    for discard_worktree in [false, true] {
        refused(c.request(Command::DeleteTicket { id: held, discard_worktree }), TERMINAL_OPEN);
    }
    let seen = c.agent_read(coordinator, &key).unwrap().seen;
    // The crown hears whose it is: it has no road to a terminal.
    err_containing(
        c.send(
            Principal::Agent { session: coordinator },
            Command::AgentArchiveTicket { key: key.clone(), restore: false, seen },
        ),
        "terminal is open; the person closes it",
    );
    let r = c.request(Command::ArchiveAll);
    assert!(matches!(r, Response::Archived { archived: 1, .. }), "{r:?}");
    assert!(c.is_archived(free));
    assert!(!c.board().ticket(held).unwrap().is_archived());
    assert!(live(&sock).contains(&format!("msmn-term-{held}")));

    // Closed, each road takes it, and leaves no shell behind.
    close(&mut c, held);
    assert!(matches!(c.request(snooze(held)), Response::Ok));
    assert!(matches!(c.request(Command::UnarchiveTicket { id: held }), Response::Ok));
    assert!(matches!(c.request(Command::ArchiveTicket { id: held }), Response::Ok));
    assert!(matches!(c.request(Command::UnarchiveTicket { id: held }), Response::Ok));
    assert!(matches!(
        c.request(Command::DeleteTicket { id: held, discard_worktree: false }),
        Response::Ok
    ));
    // An `!` pressed before its page left is refused: nothing would list it.
    err_containing(c.request(Command::OpenTerminal { ticket: Some(held) }), "no such ticket");
    err_containing(c.request(Command::OpenTerminal { ticket: Some(free) }), "archived");
    let left: Vec<String> =
        live(&sock).into_iter().filter(|name| name.starts_with("msmn-term")).collect();
    assert_eq!(left, ["msmn-term"], "the checkout's own stays");
}

/// tmux failing under the daemon says nothing about a shell that is alive
/// (T-2030): `x` reports it, the samples keep the row, and the ticket stays.
#[test]
fn a_failing_tmux_neither_closes_nor_forgets_the_terminal() {
    let Some(h) = Harness::boot_staged("term-blind", None, &[("SHELL", "/bin/sh")], |f, _| {
        let script = format!(
                "#!/bin/sh\nif [ -e '{0}' ]; then echo \"$*\" >> '{0}'; exit 1; fi\nexec '{1}' \"$@\"\n",
                f.dir.join("blind").display(),
                mesimon_backend_tmux::tmux_bin().display()
            );
        stage_tmux(f, &script);
    }) else {
        return;
    };
    let blind = h.dir.join("blind");
    let sock = h.paths.tmux_sock();
    let mut c = h.client("term-blind");
    let ticket = c.create_ticket("held");
    open(&mut c, Some(ticket));
    let key = terminal(&mut c, ticket).unwrap().pane_key.unwrap();
    std::fs::write(&blind, "").unwrap();
    err_containing(
        c.request(Command::CloseTerminal { ticket, pane_key: key.clone() }),
        "could not inspect",
    );
    // Two samples past the close's own, each a listing that failed.
    let listings = || {
        let log = std::fs::read_to_string(&blind).unwrap();
        log.lines().filter(|l| l.contains("list-panes")).count()
    };
    let before = listings();
    wait_until(Duration::from_secs(15), "the sampler to fail twice", || listings() >= before + 2);
    assert_eq!(terminal(&mut c, ticket).unwrap().pane_key.as_deref(), Some(&*key));
    refused(c.request(Command::ArchiveTicket { id: ticket }), TERMINAL_OPEN);
    refused(c.request(snooze(ticket)), TERMINAL_OPEN);
    refused(
        c.request(Command::DeleteTicket { id: ticket, discard_worktree: false }),
        TERMINAL_OPEN,
    );
    std::fs::remove_file(&blind).unwrap();
    assert_eq!(live(&sock), [format!("msmn-term-{ticket}")]);
    close(&mut c, ticket);
    assert!(live(&sock).is_empty());
}

#[test]
fn an_open_terminal_keeps_a_worktree_ticket_on_the_board() {
    let Some(h) = Harness::boot_with_env("term-gate-wt", None, &[("SHELL", "/bin/sh")]) else {
        return;
    };
    init_repo(&h.repo, "a.txt", "hello\n");
    let mut c = h.client("term-gate-wt");
    let (id, sid, branch, path) = cut(&mut c, "held");
    quiet(&mut c, id, sid);
    open(&mut c, Some(id));
    for command in [
        Command::ArchiveTicket { id },
        snooze(id),
        Command::DeleteTicket { id, discard_worktree: false },
        Command::DeleteTicket { id, discard_worktree: true },
    ] {
        refused(c.request(command), TERMINAL_OPEN);
    }
    assert!(path.exists() && branch_exists(&h.repo, &branch));
    close(&mut c, id);
    assert!(matches!(
        c.request(Command::DeleteTicket { id, discard_worktree: true }),
        Response::Ok
    ));
    wait_until(Duration::from_secs(25), "the worktree to go", || !path.exists());
}

/// A shell session in `sessions.json` from before T-2030, the retired
/// sharing fields on it, is focused and closed as it was.
#[test]
fn a_saved_shell_session_is_focused_and_closed() {
    let Some(h) = Harness::boot_with_env("term-saved", None, &[("SHELL", "/bin/sh")]) else {
        return;
    };
    let mut c = h.client("term-saved");
    let sock = h.paths.tmux_sock();
    let ticket = c.create_ticket("an old shell");
    let r = c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Bash,
        submit_prompt: false,
        plan: false,
    });
    let Response::Spawned { id, .. } = r else { panic!("{r:?}") };
    let sid16 = c.record(id).sid16();
    drop(c);
    let file = h.paths.sessions_file();
    h.restart_after(|| {
        let mut saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let rec = find_record(&mut saved, &id.to_string()).expect("the saved record");
        rec.insert("shell_shared".into(), true.into());
        rec.insert(
            "shell_close_request".into(),
            serde_json::json!({ "id": uuid::Uuid::nil(), "crown": ticket, "pane": "%1", "expires_ms": 1 }),
        );
        std::fs::write(&file, serde_json::to_string(&saved).unwrap()).unwrap();
    });
    let mut c = h.client("term-saved-2");
    assert!(c.record(id).state.has_pane());
    assert!(matches!(c.request(Command::FocusStart { session: id }), Response::Attach { .. }));
    assert!(matches!(c.request(Command::FocusEnd { session: id }), Response::Ok));
    send_keys(&sock, &sid16, &["sleep 30", "Enter"]);
    wait_until(Duration::from_secs(10), "the shell to be busy", || {
        c.record(id).foreground.is_some()
    });
    err_containing(c.request(Command::SleepSession { id }), "live children");
    send_keys(&sock, &sid16, &["C-c"]);
    wait_until_says(
        Duration::from_secs(10),
        "the shell to close",
        || c.request(Command::SleepSession { id }),
        |r| matches!(r, Response::Ok),
    );
    assert!(c.board().sessions.is_empty());
    wait_until(Duration::from_secs(10), "the closed pane to go", || !live(&sock).contains(&sid16));
}

/// The session's object in the file, whatever wraps the list.
fn find_record<'a>(
    v: &'a mut serde_json::Value,
    id: &str,
) -> Option<&'a mut serde_json::Map<String, serde_json::Value>> {
    if v.get("id").and_then(|i| i.as_str()) == Some(id) {
        return v.as_object_mut();
    }
    match v {
        serde_json::Value::Object(o) => o.values_mut().find_map(|v| find_record(v, id)),
        serde_json::Value::Array(a) => a.iter_mut().find_map(|v| find_record(v, id)),
        _ => None,
    }
}
