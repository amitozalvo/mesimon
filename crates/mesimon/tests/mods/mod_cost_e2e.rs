//! A ticket's cost and the machine's quota on both Claude roads (T-581).
//!
//! On the mod road the mod reports each turn's end as `ModUsage`: the
//! engine's own count of the turn, and the account's rate-limit windows. The
//! first main turn fences the conversation, and from then on the ticket is
//! counted from the reports while its transcript is read beside them as a
//! check. On the hook set's road no such frame is taken and the transcript
//! is the count, as ever. The two tests send the same frames and the same
//! transcript; only the road differs, and the turn the mod reports counts 300
//! output tokens where its transcript says 100, so the snapshot says which
//! source counted it.

// Integration-test crate: `allow-unwrap-in-tests` only reaches items marked
// #[test], not the helpers beside them, so the D26 exemption is stated here.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;
use common::*;

use std::path::Path;
use std::time::Duration;

use mesimon_core::board::SessionKind;
use mesimon_core::command::{Command, Response};
use mesimon_core::road::Road;
use mesimon_core::usage::{Usage, WindowKind};

const STUB: &str = "#!/bin/sh\nexec sleep 300\n";

/// One assistant message: `out` output tokens, stamped `at`.
fn line(id: &str, out: u64, at: &str) -> String {
    format!(
        r#"{{"type":"assistant","requestId":"r-{id}","timestamp":"{at}","message":{{"id":"{id}","model":"claude-opus-5-5","usage":{{"input_tokens":1,"output_tokens":{out}}}}}}}"#
    )
}

fn usage_frame(turn: &str, out: u64) -> String {
    serde_json::json!({
        "turnId": turn,
        "reason": "answer",
        "durationMs": 1200,
        "usage": {
            "input_tokens": 1, "output_tokens": out,
            "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0,
            "model": "claude-opus-5-5"
        },
        "rateLimits": [
            {"kind": "five_hour", "percentUsed": 9, "resetsAt": "2099-01-01T00:00:00Z"},
            {"kind": "seven_day", "percentUsed": 74, "resetsAt": "2099-01-03T00:00:00Z"}
        ]
    })
    .to_string()
}

fn snapshot(c: &mut TestClient) -> (u64, Usage) {
    match c.request(Command::Snapshot) {
        Response::Board { costs, usage, .. } => (costs.iter().map(|t| t.tokens).sum(), usage),
        other => panic!("not a board: {other:?}"),
    }
}

fn append(path: &Path, text: &str) {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
    writeln!(f, "{text}").unwrap();
}

/// The same turns on one road: what the ticket's tokens come to, and the
/// quota the snapshot carries.
fn two_turns(name: &str, road: &str) -> Option<(Harness, u64, Usage, Road)> {
    let h = Harness::boot_with_env(name, Some(STUB), &[("MESIMON_CLAUDE_ROAD", road)])?;
    let mut c = h.client(name);
    let ticket = match c.request(Command::CreateTicket {
        column: "TODO".into(),
        title: "cost".into(),
        workspace: None,
        tier: None,
    }) {
        Response::Created { id, .. } => id,
        other => panic!("create: {other:?}"),
    };
    let sid = match c.request(Command::SpawnSession {
        ticket,
        kind: SessionKind::Claude,
        submit_prompt: false,
        plan: false,
    }) {
        Response::Spawned { id, .. } => id,
        other => panic!("spawn: {other:?}"),
    };
    let sid_s = sid.to_string();
    let transcript = h.dir.join("transcript.jsonl");
    let hook = h.paths.hook_sock();
    hook_send_with(
        &hook,
        &sid_s,
        "SessionStart",
        Some("startup"),
        &serde_json::json!({
            "session_id": "c0ffee00-0000-0000-0000-000000000001",
            "transcript_path": transcript,
            "cwd": h.dir,
        })
        .to_string(),
    );
    let road_of = c.board().sessions.iter().find(|s| s.id == sid).unwrap().road;

    // Turn one, before any report: the transcript's, stamped this hour so
    // the board's period read (T-1894) counts it.
    let t = mesimon_core::usage::utc_of(mesimon_core::clock::now_ms() / 1000);
    let this_hour = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.000Z",
        t.year, t.mon, t.mday, t.hour, t.min, t.sec
    );
    append(&transcript, &line("m1", 100, &this_hour));
    hook_send(&hook, &sid_s, "Stop", r#"{"stop_hook_active":false}"#);
    wait_until(Duration::from_secs(10), "turn one counted", || snapshot(&mut c).0 == 101);
    // Its end as the mod reports it: on the mod road, the fence.
    hook_send_road(
        &hook,
        &sid_s,
        "ModUsage",
        Some("answer"),
        None,
        &usage_frame("t1", 100),
        Some("mod"),
    );

    // Turn two: the transcript says 100 output tokens, the mod 300.
    append(&transcript, &line("m2", 100, "2099-01-01T00:00:00.000Z"));
    hook_send_road(
        &hook,
        &sid_s,
        "ModUsage",
        Some("answer"),
        None,
        &usage_frame("t2", 300),
        Some("mod"),
    );
    hook_send(&hook, &sid_s, "Stop", r#"{"stop_hook_active":false}"#);
    // The pass that read turn two has landed when the ledger's cursor is
    // past it.
    let len = std::fs::metadata(&transcript).unwrap().len();
    let file = h.paths.costs_file();
    wait_until(Duration::from_secs(10), "turn two read", || {
        std::fs::read_to_string(&file).is_ok_and(|t| t.contains(&format!("\"offset\":{len}")))
    });
    let (tokens, usage) = snapshot(&mut c);
    let Response::CostHistory { ticket: id, total: Some(total), hours } =
        c.request(Command::TicketCostHistory { ticket })
    else {
        panic!("missing cost history")
    };
    assert_eq!(id, ticket);
    assert_eq!(total.tokens, tokens);
    assert_eq!(hours.iter().map(|h| h.tokens).sum::<u64>(), tokens);
    // The board's period read (T-1894): a span around this hour counts
    // turn one's hour and the same dollars the chart's hours do; turn two,
    // stamped in 2099 by its transcript where the transcript is the count
    // (the hook road; the mod's report is stamped when it lands), is the
    // later hour a clock set back must never count. One row, priced in full.
    let now_h = mesimon_core::clock::now_ms() / 3_600_000;
    let span = mesimon_core::cost::HourSpan { from: now_h - 2, to: now_h + 2 };
    let later = hours.iter().any(|h| h.hour > now_h + 24 * 365 * 50);
    assert_eq!(later, road_of == Road::Hooks, "a 2099 hour on the hook road only: {hours:?}");
    let inside: Vec<_> = hours.iter().filter(|h| span.contains(h.hour)).collect();
    assert!(!inside.is_empty(), "this hour's turn: {hours:?}");
    let r = c.request(Command::TicketCostWindows { spans: vec![span], tickets: vec![ticket] });
    let Response::CostWindows { spans, rows } = r else { panic!("missing cost windows: {r:?}") };
    assert_eq!(spans, vec![span]);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].ticket, ticket);
    let got = rows[0].windows[0];
    assert_eq!(got.tokens, inside.iter().map(|h| h.tokens).sum::<u64>(), "{rows:?} {hours:?}");
    if later {
        assert_eq!(got.tokens, 101, "the 2099 hour is outside: {got:?}");
    }
    let usd = inside.iter().fold(0.0, |sum, h| sum + h.usd);
    assert!(usd > 0.0);
    assert_eq!(got.usd.to_bits(), usd.to_bits(), "{got:?} against {usd}");
    assert_eq!(got.unpriced, 0, "{got:?}");
    // A 31-day month with a repeated hour fits, but a read beyond the
    // 32-day limit is still refused.
    let month = mesimon_core::cost::HourSpan { from: now_h - 24 * 31, to: now_h + 1 };
    let r = c.request(Command::TicketCostWindows { spans: vec![month], tickets: vec![ticket] });
    let Response::CostWindows { spans, rows } = r else { panic!("missing month: {r:?}") };
    assert_eq!(spans, [month]);
    assert_eq!(rows[0].windows, [got]);
    let old = mesimon_core::cost::HourSpan { from: now_h - 24 * 33, to: now_h };
    let r = c.request(Command::TicketCostWindows { spans: vec![old], tickets: vec![ticket] });
    assert!(matches!(&r, Response::Err { message } if message.contains("out of bounds")), "{r:?}");
    Some((h, tokens, usage, road_of))
}

#[test]
fn on_the_mod_road_a_ticket_is_counted_from_the_mods_reports_and_the_quota_line_fills() {
    let Some((h, tokens, usage, road)) = two_turns("modcost", "mod") else { return };
    assert_eq!(road, Road::Mod);
    assert_eq!(tokens, 101 + 301, "turn one the transcript's, turn two the mod's");
    // The transcript's count of turn two is kept beside it, as the check.
    let ledger = std::fs::read_to_string(h.paths.costs_file()).unwrap();
    assert!(ledger.contains(r#""check":{"mod":301,"tail":101}"#), "{ledger}");
    let reading = usage.claude.reading.expect("the mod's windows on the snapshot");
    let five = reading.windows.iter().find(|w| w.kind == WindowKind::Session).unwrap();
    assert_eq!((five.percent, five.label.as_str()), (9.0, "5h"));
    let week = reading.windows.iter().find(|w| w.kind == WindowKind::Weekly).unwrap();
    assert_eq!(week.percent, 74.0);
    // And the machine's shared file holds it for every other board.
    let shared = std::fs::read_to_string(h.dir.join("home/.local/state/mesimon/usage.json"))
        .expect("the shared quota file");
    assert!(shared.contains("\"percent\":74.0"), "{shared}");
}

#[test]
fn on_the_hook_sets_road_the_transcript_is_the_count_and_no_report_is_taken() {
    let Some((h, tokens, usage, road)) = two_turns("hookcost", "hooks") else { return };
    assert_eq!(road, Road::Hooks);
    assert_eq!(tokens, 101 + 101, "both turns the transcript's");
    assert!(usage.claude.reading.is_none(), "a report off the mod road is not taken");
    let ledger = std::fs::read_to_string(h.paths.costs_file()).unwrap();
    assert!(!ledger.contains("\"check\""), "{ledger}");
}
