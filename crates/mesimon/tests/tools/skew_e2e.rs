//! The binary replaced under a running daemon (T-1889): the real shim, on
//! either road, against a real daemon of another age. One build cannot be two,
//! so a line proxy on a socket of its own stands between them and plays the
//! other's half: the next build's shim, or a daemon from beta.24 to beta.32.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::common;
use common::*;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use mesimon_core::command::{Command, Response, MCP_PROTOCOL};
use serde_json::{json, Value};

const STUB: &str = "#!/bin/sh\ncat >/dev/null\n";

/// What those daemons say, byte for byte.
const OLD_REFUSAL: &str = "The running Mesimon daemon is older than this session's Mesimon binary. \
    This request was not applied. Pressing U on the board hands over the daemon to the newer binary. \
    raise_hand remains available to tell the person that the daemon needs a handover.";

type Lines = Arc<Mutex<Vec<Value>>>;

/// A socket whose every request goes through `turn`: `Ok` on to the daemon at
/// `sock`, `Err` answered here. Returns what the shim sent, in order.
fn between(
    dir: &Path,
    sock: PathBuf,
    turn: impl Fn(Value) -> Result<Value, Value> + Send + 'static,
) -> (PathBuf, Lines) {
    let at = dir.join("between.sock");
    let _ = std::fs::remove_file(&at);
    let listener = UnixListener::bind(&at).unwrap();
    let sent = Lines::default();
    let seen = sent.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut line = String::new();
            if BufReader::new(&stream).read_line(&mut line).unwrap_or(0) == 0 {
                continue;
            }
            let request: Value = serde_json::from_str(&line).unwrap();
            seen.lock().unwrap().push(request.clone());
            let answer = match turn(request) {
                Err(answer) => format!("{answer}\n"),
                Ok(request) => {
                    let mut daemon = UnixStream::connect(&sock).unwrap();
                    writeln!(daemon, "{request}").unwrap();
                    let mut answer = String::new();
                    BufReader::new(daemon).read_line(&mut answer).unwrap();
                    answer
                }
            };
            let _ = stream.write_all(answer.as_bytes());
        }
    });
    (at, sent)
}

/// The incident, end to end: the file at the daemon's path is replaced, the
/// next build's shim serves the crown's calls, and the crown works on. What
/// that daemon lacks is refused in words that say who restarts it.
#[test]
fn a_crown_works_on_after_the_binary_is_replaced_under_its_daemon() {
    let mut exe = PathBuf::new();
    let Some(h) = Harness::boot_staged("skew-new", Some(&claude_stub(STUB)), &[], |f, _| {
        exe = f.dir.join("mesimon-standin");
        std::fs::write(&exe, "the daemon's binary").unwrap();
        f.set_env("MESIMON_DAEMON_EXE", &exe);
        f.set_env("MESIMON_FAKE_BUILD", "0.1.0-beta.30");
    }) else {
        return;
    };
    let mut c = h.client("skew-new");
    let own = c.create_ticket("coordinate");
    let other = c.create_ticket("the work");
    let key = c.key_of(other);
    let sid = c.spawn_claude(own);
    let _worker = c.spawn_claude(other);
    assert!(matches!(c.request(Command::CrownTicket { id: own }), Response::Ok));

    let fresh = h.dir.join("mesimon-next");
    std::fs::write(&fresh, "the binary an update left there").unwrap();
    std::fs::rename(&fresh, &exe).unwrap();

    // The next build: a number higher, a tool of its own (`list_board`'s
    // second reading stands for it) and an argument of its own.
    let future = Arc::new(Mutex::new(""));
    let next = future.clone();
    let (at, _) = between(&h.dir, h.paths.orch_sock(), move |mut request| {
        if request["mcp_protocol"] == json!(MCP_PROTOCOL) {
            request["mcp_protocol"] = json!(MCP_PROTOCOL + 1);
            match *next.lock().unwrap() {
                "tool" => request["command"]["cmd"] = json!("agent_from_the_next_build"),
                "argument" => request["command"]["only_if"] = json!("still open"),
                _ => {}
            }
        }
        Ok(request)
    });
    let mut crown = Shim::ready(&at, sid);

    let mine = crown.call_ok("get_ticket", json!({}));
    assert!(mine["crown"].is_string(), "the crown's rules came: {mine}");
    let board = crown.call_ok("list_board", json!({}));
    assert_eq!(board["daemon"]["binary"], "differs", "{}", board["daemon"]);
    let note = crown.call_ok("write_note", json!({"text": "The daemon waits for U."}));
    let edited = crown.call_ok(
        "edit_note",
        json!({"note": note["note"], "rev": note["rev"], "old_text": "waits", "new_text": "still waits"}),
    );
    assert_ne!(edited["rev"], note["rev"]);
    let view = crown.call_ok("get_ticket", json!({"key": key}));
    let ask = json!({"key": key, "seen": view["seen"], "text": "Go on."});
    let asked = crown.call_ok("ask_agent", ask.clone());
    assert!(asked["asked"].is_object(), "{asked}");

    *future.lock().unwrap() = "tool";
    let lacks = crown.call_err("sample_agent", json!({"key": key}));
    assert!(
        lacks.contains("does not know this request") && lacks.contains("not applied"),
        "{lacks}"
    );
    assert!(lacks.contains("U on the board, or Restart in Remote Control's Settings"), "{lacks}");
    assert!(!lacks.contains("bad envelope") && !lacks.contains("agent_from"), "{lacks}");

    *future.lock().unwrap() = "argument";
    let view = c.board().ticket(other).unwrap().title.clone();
    let refused =
        crown.call_err("rename_ticket", json!({"key": key, "title": "no", "seen": ask["seen"]}));
    assert!(refused.contains("`only_if`") && refused.contains("U on the board"), "{refused}");
    assert_eq!(c.board().ticket(other).unwrap().title, view, "nothing was applied");
    // The person is reached whatever the raise carries.
    crown.call_ok("raise_hand", json!({"reason": "The daemon is older than the binary: press U"}));

    *future.lock().unwrap() = "";
    crown.call_ok("get_ticket", json!({}));
}

/// This build's shim at a daemon already out there, which refuses a reader
/// newer than itself: every call comes through at the daemon's own number,
/// a write lands once, and a beta.24 crown keeps the rules its refusal ate.
#[test]
fn a_shim_newer_than_an_installed_daemon_steps_down_to_it() {
    const DAEMON: u32 = 4;
    let Some(h) = Harness::boot_with_env("skew-old", Some(STUB), &[]) else { return };
    let mut c = h.client("skew-old");
    let own = c.create_ticket("coordinate");
    let sid = c.spawn_claude(own);
    assert!(matches!(c.request(Command::CrownTicket { id: own }), Response::Ok));
    // The daemon counts the crown's rules told, as beta.24 does on refusing.
    Shim::ready(&h.paths.orch_sock(), sid).call_ok("get_ticket", json!({}));
    let wrap = Arc::new(Mutex::new(true));
    let first = wrap.clone();
    let (at, sent) = between(&h.dir, h.paths.orch_sock(), move |request| {
        if request["mcp_protocol"].as_u64() <= Some(DAEMON.into()) {
            return Ok(request);
        }
        let refusal = json!({"resp": "err", "message": OLD_REFUSAL});
        // Told with the first refusal, and never again.
        Err(if std::mem::take(&mut *first.lock().unwrap()) {
            json!({"resp": "crown_rules", "rules": "the rules, told once", "inner": refusal})
        } else {
            refusal
        })
    });
    let mut crown = Shim::ready(&at, sid);

    let note = crown.call_ok("write_note", json!({"text": "written once"}));
    assert_eq!(note["crown_rules"], "the rules, told once", "{note}");
    let numbers: Vec<_> =
        sent.lock().unwrap().iter().map(|r| r["mcp_protocol"].as_u64().unwrap()).collect();
    let expected: Vec<u64> = (DAEMON.into()..=MCP_PROTOCOL.into()).rev().collect();
    assert_eq!(numbers, expected, "down a number at a time, and no further");
    let sent: Vec<_> = sent.lock().unwrap().iter().map(|r| r["command"].clone()).collect();
    assert!(sent.windows(2).all(|w| w[0] == w[1]), "the same request: {sent:?}");
    assert_eq!(c.board().ticket(own).unwrap().notes.len(), 1, "and it ran once");

    let again = crown.call_ok("get_ticket", json!({}));
    assert_eq!(again["notes"].as_array().unwrap().len(), 1, "{again}");
    crown.call_ok("list_board", json!({}));
}
