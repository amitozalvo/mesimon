//! Observe-tier transcript tailing (09 §4.3) — the cursor algorithm, exactly:
//! never seek backwards; keep the trailing fragment; a parse error skips one
//! record and continues (never resync); shrink (`len < offset`) means rotation
//! → reset to 0. State derived here is Tier-0: the caller applies it at
//! `Confidence::Low` only.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use mesimon_core::adopt::{
    classify_tail_record, pasted_content, record_ms, turn_edge, TailEvent, TailTool, ToolLedger,
    TurnEdge,
};

use crate::agents::transcript::{read_bytes, whole_lines};

/// Read a fork once per poll, preserving tool_use order within each message
/// and across records. The attention machine owns the matching requests.
pub fn child_transcript(
    lead: &Path,
    agent: &str,
) -> Option<mesimon_core::attention::ChildTranscript> {
    if !agent.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
        return None;
    }
    let path = lead.with_extension("").join("subagents").join(format!("agent-{agent}.jsonl"));
    let mut evidence = mesimon_core::attention::ChildTranscript::default();
    let rows: Vec<_> = tail_records(&path)?.collect();
    for row in rows.iter().rev() {
        let blocks = row["message"]["content"].as_array().into_iter().flatten();
        match row["type"].as_str() {
            Some("user") => {
                for block in blocks.filter(|b| b["type"] == "tool_result") {
                    if let Some(id) = block["tool_use_id"].as_str() {
                        evidence.results.insert(id.into(), record_ms(row));
                    }
                }
            }
            Some("assistant") => {
                for block in blocks.filter(|b| b["type"] == "tool_use") {
                    if let (Some(tool), Some(id)) = (block["name"].as_str(), block["id"].as_str()) {
                        if !id.is_empty() && id.len() <= 256 && tool.len() <= 256 {
                            evidence.calls.push((
                                id.into(),
                                super::hooks::interaction_print(tool, &block["input"]),
                            ));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    (!evidence.calls.is_empty() || !evidence.results.is_empty()).then_some(evidence)
}

/// The last uuid-bearing record's classification — how a transcript nobody
/// is streaming RESTED (daemon-restart recovery). Reads at most the final
/// 64 KiB. Trailing uuid-less latch records are skipped, but the walk STOPS
/// at the first uuid record whatever it classifies as — digging past a
/// trailing user/attachment record to an older `turn_duration` would call a
/// freshly-started turn "done".
pub fn last_event(path: &Path) -> Option<TailEvent> {
    for v in tail_records(path)? {
        match classify_tail_record(&v) {
            TailEvent::Latch => continue,
            TailEvent::Other
                if v.get("type").and_then(serde_json::Value::as_str) == Some("attachment") =>
            {
                continue
            }
            ev => return Some(ev),
        }
    }
    None
}

/// Is a turn IN FLIGHT on this transcript as of `now` — a tool running, or a
/// reply under way? The pane probe asks this before it calls a silent pane an
/// interrupt (T-439, 2026-09-23): a live Claude Code pane wrote no byte
/// through a 63 s test suite, so it read as an Esc and the card wore
/// "interrupted" until the tool's `PostToolUse` put it back. The last uuid
/// record decides, trailing latches and attachments skipped. A trailing tool
/// call with no result is a tool in flight for as long as it runs — the
/// transcript is still throughout (T-265), so no clock bounds it. Any other
/// trailing assistant record, or a tool's result the model has yet to answer,
/// is a reply under way while its stamp is inside `quiet_ms`; past that the
/// fallback is the fallback again. The recordless Esc leaves the user's
/// prompt as the last word, a mid-turn Esc lands an abort record, a finished
/// turn its close: none of those reads as in flight.
pub fn turn_in_flight(path: &Path, now: u64, quiet_ms: u64) -> bool {
    let Some(records) = tail_records(path) else { return false };
    for v in records {
        let kind = v.get("type").and_then(serde_json::Value::as_str);
        let fresh = || record_ms(&v).is_some_and(|at| now.saturating_sub(at) < quiet_ms);
        match classify_tail_record(&v) {
            TailEvent::Latch => continue,
            TailEvent::Other if kind == Some("attachment") => continue,
            TailEvent::ToolInFlight => return true,
            TailEvent::AssistantText { .. } => return fresh(),
            TailEvent::Other if kind == Some("assistant") => return fresh(),
            TailEvent::Other if kind == Some("user") && carries_tool_result(&v) => return fresh(),
            _ => return false,
        }
    }
    false
}

/// A `user` record whose content holds a `tool_result` block: a tool came
/// back and the model owes the next word.
fn carries_tool_result(v: &serde_json::Value) -> bool {
    v.get("message")
        .and_then(|m| m.get("content"))
        .and_then(serde_json::Value::as_array)
        .is_some_and(|blocks| {
            blocks
                .iter()
                .any(|b| b.get("type").and_then(serde_json::Value::as_str) == Some("tool_result"))
        })
}

/// Does the transcript say the turn that began at `since` (epoch ms) has
/// FINISHED? The status-file probe asks this before it calls a `status: idle`
/// an interrupt: Claude Code stamps `idle` at the end of every turn,
/// milliseconds before its Stop hook fires, so a late or lost Stop otherwise
/// reads as an Esc (simbly T-11, 2026-09-05: a relinked hook binary stalled
/// 41 s in exec and a finished turn wore "interrupted"). Walks back from the
/// end through `adopt::turn_edge`: the first record that speaks decides — a
/// finished turn is `Done` at a stamp not older than the spell (the recordless
/// Esc leaves the PREVIOUS turn's close as the last word, and that stamp is
/// older), an open turn or a missing transcript is `false`.
pub fn turn_done_since(path: &Path, since: u64) -> bool {
    let Some(records) = tail_records(path) else { return false };
    for v in records {
        match turn_edge(&v) {
            TurnEdge::Unsaid => continue,
            TurnEdge::Open => return false,
            TurnEdge::Done(at) => return at >= since,
        }
    }
    false
}

/// How far back `prompt_still_open` reads: a long turn's tool output runs
/// past the 64 KiB the other readers take.
const TURN_WINDOW: u64 = 4 * 1024 * 1024;

/// Is the turn that runs under `prompt_id` still open in the transcript
/// (T-983)? Found by identity, never by a stamp: every `user` record of a
/// turn carries its prompt's `promptId` (a mid-turn word rides the running
/// turn's, a mid-turn compaction's summary too). `Some(true)` where a
/// record of it is in the last 4 MiB and nothing from the first on says
/// the turn is over: no close (`turn_edge`'s `Done`), no abort, and no `user`
/// record under another prompt (a turn cut off by the next one, a killed
/// process's next prompt, writes no close: 159 of 7,380 prompt changes on
/// this machine). `None` where none is in the window: its record not yet
/// written (it lands 80-180 ms after the `UserPromptSubmit`), or long gone.
pub fn prompt_still_open(path: &Path, prompt_id: &str) -> Option<bool> {
    let len = std::fs::metadata(path).ok()?.len();
    let text = window_text(path, len, TURN_WINDOW)?;
    let mut records =
        text.lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok());
    let pid = |v: &serde_json::Value| {
        (v.get("type").and_then(serde_json::Value::as_str) == Some("user"))
            .then(|| v.get("promptId").and_then(serde_json::Value::as_str))
            .flatten()
            .map(str::to_owned)
    };
    let first = records.find(|v| pid(v).as_deref() == Some(prompt_id))?;
    // The first one found is read as the rest are (round 1): with its
    // opening prompt past the window, it may be the Esc that ended it.
    Some(std::iter::once(first).chain(records).all(|v| {
        !matches!(turn_edge(&v), TurnEdge::Done(_))
            && classify_tail_record(&v) != TailEvent::Aborted
            && pid(&v).is_none_or(|p| p == prompt_id)
    }))
}

/// Recover only a recent explicit cancellation when a cursor is first minted.
/// A newer user/assistant turn record stops the search; old aborts cannot cancel
/// a new turn just because they remain in the bounded history window. The
/// abort's record `uuid`, so a look back can tell whether it is the one a
/// dialog's result was followed by (T-957 round 6).
pub fn aborted_since(path: &Path, since: u64) -> Option<String> {
    for record in tail_records(path)? {
        if classify_tail_record(&record) == TailEvent::Aborted {
            return mesimon_core::adopt::record_ms(&record)
                .filter(|at| *at >= since)
                .and_then(|_| record.get("uuid")?.as_str().map(String::from));
        }
        if !matches!(turn_edge(&record), TurnEdge::Unsaid) {
            return None;
        }
    }
    None
}

/// Did a person's prompt (`adopt::user_prompt`: a typed or pasted prompt, a
/// `!` command's input, never a tool result, an interrupt or the harness's
/// own words) reach this transcript at or after `since` (epoch ms)? A
/// restart asks it of a told hand (T-922): the prompt that answered it may
/// have come while no daemon listened, and its `UserPromptSubmit` is lost,
/// never queued. Reads the last `PROMPT_WINDOW` bytes, newest first, and
/// stops at the first dated record older than `since`; a prompt further
/// back than the window is not seen, and the hand is kept.
pub fn prompted_since(path: &Path, since: u64) -> bool {
    let Some(records) = tail_records_in(path, PROMPT_WINDOW) else { return false };
    for v in records {
        let Some(at) = record_ms(&v) else { continue };
        if at < since {
            return false;
        }
        if mesimon_core::adopt::user_prompt(&v).is_some() {
            return true;
        }
    }
    false
}

/// Has the conversation been compacted at or after `since` (epoch ms)? A
/// restart asks it of a crown told its rules (T-1279): a compaction while
/// no daemon listened left them out of its context. Reads the last
/// `PROMPT_WINDOW` bytes, newest first: `Some(true)` at a main-chain
/// `compact_boundary` dated at or after `since` (or undated), met before
/// any dated record older than it,
/// `Some(false)` at that older record, and `None` where the window ends
/// first or there is no file.
pub fn compacted_since(path: &Path, since: u64) -> Option<bool> {
    use serde_json::Value;
    for v in tail_records_in(path, PROMPT_WINDOW)? {
        if record_ms(&v).is_some_and(|at| at < since) {
            return Some(false);
        }
        if v.get("type").and_then(Value::as_str) == Some("system")
            && v.get("subtype").and_then(Value::as_str) == Some("compact_boundary")
            && !v.get("isSidechain").and_then(Value::as_bool).unwrap_or(false)
        {
            return Some(true);
        }
    }
    None
}

/// A plan or question dialog the transcript says is still open: the
/// interaction tool's call, its `tool_use` id (the hook frames'
/// `tool_use_id`) and its input.
pub struct OpenDialog {
    pub tool: TailTool,
    pub id: String,
    pub input: serde_json::Value,
}

/// The plan or question dialog the transcript leaves open, if any (T-933):
/// a restart empties the dialogs the hook stream filled, and this is what
/// rebuilds one. Walks back from the end over latches, attachments, the
/// sibling calls of a parallel batch and their results; the dialog's call
/// with no `tool_result` of its id after it is open. Anything else that
/// speaks first (a prompt, an interrupt, text, the turn's close, its own
/// result) means the dialog is gone.
pub fn open_dialog(path: &Path) -> Option<OpenDialog> {
    use serde_json::Value;
    let mut answered = Vec::new();
    // Once per spell, so as far back as `prompted_since`: a long plan's call
    // is one record past the per-second readers' 64 KiB (T-936).
    for v in tail_records_in(path, PROMPT_WINDOW)? {
        let event = classify_tail_record(&v);
        match event {
            TailEvent::Latch | TailEvent::ToolInFlight => continue,
            TailEvent::NeedsHuman { .. } => {
                let (tool, call) = dialog_block(&v, &event)?;
                let id = call["id"].as_str()?;
                if answered.iter().any(|a| a == id) {
                    return None;
                }
                return Some(OpenDialog { tool, id: id.into(), input: call["input"].clone() });
            }
            TailEvent::Other => match v.get("type").and_then(Value::as_str) {
                Some("attachment") => continue,
                Some("system") if !matches!(turn_edge(&v), TurnEdge::Done(_)) => continue,
                Some("user") if carries_tool_result(&v) => {
                    answered.extend(result_ids(&v).map(String::from));
                }
                _ => return None,
            },
            _ => return None,
        }
    }
    None
}

/// Whether the conversation went on past the dialog held on `call` since
/// `since` (epoch ms, the held spell's start), so a dialog the transcript
/// never showed (T-1641: Claude Code 2.1.333 writes no unanswered
/// `ExitPlanMode` call) is no longer open: the call's own result at any
/// date, or a main-chain prompt, reply, call, abort or turn end dated at or
/// after `since`. Latches, attachments, a `system` row inside a turn, a
/// side chain and another call's result say nothing. Reads newest first and
/// stops at the first conversation record older than `since`; no file says
/// nothing either.
pub fn dialog_superseded(path: &Path, call: &str, since: u64) -> bool {
    use serde_json::Value;
    let Some(records) = tail_records_in(path, PROMPT_WINDOW) else { return false };
    for v in records {
        let event = classify_tail_record(&v);
        if event == TailEvent::Latch
            || v.get("isSidechain").and_then(Value::as_bool) == Some(true)
            || v.get("type").and_then(Value::as_str) == Some("attachment")
        {
            continue;
        }
        if carries_result_of(&v, call) {
            return true;
        }
        if v.get("type").and_then(Value::as_str) == Some("system")
            && !matches!(turn_edge(&v), TurnEdge::Done(_))
        {
            continue;
        }
        match record_ms(&v) {
            Some(at) if at < since => return false,
            _ => {}
        }
        if carries_tool_result(&v) && mesimon_core::adopt::user_prompt(&v).is_none() {
            continue;
        }
        return true;
    }
    false
}

/// The plan or question call `v` makes, if it makes one: the tool and the
/// call's `tool_use` id, the hook frames' `tool_use_id` (T-957).
pub fn dialog_call(v: &serde_json::Value) -> Option<(TailTool, &str)> {
    dialog_call_as(v, &classify_tail_record(v))
}

/// `dialog_call` for a record already classified as `event`.
pub fn dialog_call_as<'v>(
    v: &'v serde_json::Value,
    event: &TailEvent,
) -> Option<(TailTool, &'v str)> {
    let (tool, call) = dialog_block(v, event)?;
    Some((tool, call["id"].as_str()?))
}

/// The plan and question calls `calls` read against `answered`'s message on
/// the tail (T-988). The engine writes each block of a message on a line of
/// its own under the message's `id`, and the lines can reach the file after
/// the blocks' hooks. A call is open beside `answered` when its line is under
/// the same id and no `tool_result` for it is on the tail; it is closed when
/// its line is under another id, or its result is there. A call the tail does
/// not show is neither. `None` when `answered`'s own line is not read.
pub fn siblings(path: &Path, answered: &str, calls: &[&str]) -> Option<Siblings> {
    let mut messages: Vec<(String, String)> = Vec::new();
    let mut results: Vec<String> = Vec::new();
    for v in tail_records_in(path, PROMPT_WINDOW)? {
        if let Some(call) = call_message(&v) {
            messages.push(call);
        } else if carries_tool_result(&v) {
            results.extend(result_ids(&v).map(String::from));
        }
    }
    let message_of = |call: &str| messages.iter().find(|(c, _)| c == call).map(|(_, m)| m);
    let own = message_of(answered)?;
    let mut siblings = Siblings::default();
    for call in calls {
        let answered = results.iter().any(|r| r == call);
        match message_of(call) {
            Some(m) if m == own && !answered => siblings.open.push(call.to_string()),
            Some(_) => siblings.closed.push(call.to_string()),
            None if answered => siblings.closed.push(call.to_string()),
            None => {}
        }
    }
    Some(siblings)
}

/// The plan and question calls written under `call`'s message id, `call`
/// included, in file order, each with that id (T-988 round 2): what a cursor
/// minted after the calls' lines seeds its siblings from. Empty when
/// `call`'s line, or its id, is not on the tail.
pub fn message_calls(path: &Path, call: &str) -> Vec<(String, Option<String>)> {
    let Some(records) = tail_records_in(path, PROMPT_WINDOW) else { return Vec::new() };
    let calls: Vec<(String, String)> = records.filter_map(|v| call_message(&v)).collect();
    let Some(own) = calls.iter().find(|(c, _)| c == call).map(|(_, m)| m.clone()) else {
        return Vec::new();
    };
    calls.into_iter().rev().filter(|(_, m)| *m == own).map(|(c, m)| (c, Some(m))).collect()
}

/// The plan or question call `v` makes and the message id it is written
/// under (T-988), when it carries both.
fn call_message(v: &serde_json::Value) -> Option<(String, String)> {
    let (_, id) = dialog_call(v)?;
    Some((id.to_string(), v["message"]["id"].as_str()?.to_string()))
}

/// The `tool_use_id` of every block of `v`'s message: the calls a
/// `tool_result` record answers.
fn result_ids(v: &serde_json::Value) -> impl Iterator<Item = &str> {
    v["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| b["tool_use_id"].as_str())
}

/// `siblings`' answer.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Siblings {
    /// Calls of the answered call's message with no result on the tail.
    pub open: Vec<String>,
    /// Calls of another message, or answered on the tail.
    pub closed: Vec<String>,
}

/// Whether `v` carries the result of the tool call `id`: the dialog's own
/// end, whatever closed it (T-957). Claude Code writes it at the keypress,
/// on 2.1.310 as on 2.1.287: `is_error` with "the user said: …" for a plan
/// sent back with words, `is_error` with "STOP what you are doing" and an
/// interrupt record after it for an Esc, the approval or the answers for an
/// accept. A sibling's result is another id and is not it (T-595).
pub fn carries_result_of(v: &serde_json::Value, id: &str) -> bool {
    v.get("type").and_then(serde_json::Value::as_str) == Some("user")
        && v["message"]["content"].as_array().is_some_and(|blocks| {
            blocks.iter().any(|b| {
                b["type"].as_str() == Some("tool_result") && b["tool_use_id"].as_str() == Some(id)
            })
        })
}

/// Whether `v` is a word in the conversation: not a latch, an attachment
/// or a `system` row inside a turn (a retry's, a hook's). What lies between
/// a dialog's result and the record after it (T-957).
pub fn speaks(v: &serde_json::Value) -> bool {
    speaks_as(v, &classify_tail_record(v))
}

/// `speaks` for a record already classified as `event`.
pub fn speaks_as(v: &serde_json::Value, event: &TailEvent) -> bool {
    match v.get("type").and_then(serde_json::Value::as_str) {
        _ if *event == TailEvent::Latch => false,
        Some("attachment") => false,
        Some("system") => matches!(turn_edge(v), TurnEdge::Done(_)),
        _ => true,
    }
}

/// A held dialog's call that already ended on the tail, read where a cursor
/// starts after its result (T-957 round 1: a refusal in a restart's window,
/// or before the first read of a spell).
pub struct ClosedDialog {
    pub id: String,
    /// The interrupt record that came right after the result, by its
    /// `uuid`: an Esc, the turn stopped.
    pub interrupt: Option<String>,
    /// The result is the last word on the tail.
    pub last: bool,
}

/// The last plan or question call on the tail, when it is `tool`'s and its
/// own result is there: the dialog the record holds, ended. With the held
/// call known (`call`, the record's `dialog_call`, T-957 round 9) the last
/// dialog call must be that one, and its result is read by that identity
/// whatever its stamp: a busy writer's hook comes after the engine wrote
/// the call and the refusal. Unknown, the result must be stamped at or
/// after `since` (the held spell's start), since the tail holds every
/// earlier dialog of the same kind too. Walks back from the end as
/// far as `prompted_since` does. Any other answer is `None`: a newer call
/// of the other tool, the call still open, an undated or older result
/// (history of an earlier dialog of the same kind), or a person's prompt
/// after it, a turn the hook stream says.
pub fn closed_dialog(
    path: &Path,
    tool: TailTool,
    since: u64,
    call: Option<&str>,
) -> Option<ClosedDialog> {
    // Each result read so far: its call, its stamp, and what came right
    // after it (`None`: nothing, it is the last word; else the interrupt's
    // `uuid` when it was one).
    let mut results: Vec<(String, Option<u64>, Option<Option<String>>)> = Vec::new();
    let mut newer: Option<Option<String>> = None;
    for v in tail_records_in(path, PROMPT_WINDOW)? {
        let event = classify_tail_record(&v);
        if !speaks_as(&v, &event) {
            continue;
        }
        if let Some((called, id)) = dialog_call_as(&v, &event) {
            if called != tool || call.is_some_and(|held| held != id) {
                return None;
            }
            let (_, at, after) = results.into_iter().find(|(r, _, _)| r == id)?;
            let dated = call.is_some() || at.is_some_and(|at| at >= since);
            return dated.then(|| ClosedDialog {
                id: id.to_string(),
                last: after.is_none(),
                interrupt: after.flatten(),
            });
        }
        if mesimon_core::adopt::user_prompt(&v).is_some() {
            return None;
        }
        if carries_tool_result(&v) {
            // The held call's own result, read by its identity: its call's
            // line may lie past the window (round 10).
            if let Some(held) = call.filter(|held| carries_result_of(&v, held)) {
                return Some(ClosedDialog {
                    id: held.to_string(),
                    last: newer.is_none(),
                    interrupt: newer.flatten(),
                });
            }
            for id in result_ids(&v) {
                results.push((id.to_string(), record_ms(&v), newer.clone()));
            }
        }
        newer = Some(
            (event == TailEvent::Aborted)
                .then(|| v["uuid"].as_str().unwrap_or_default().to_string()),
        );
    }
    None
}

/// The interaction tool's `tool_use` block of an assistant record that
/// calls one (`classify_tail_record`'s `NeedsHuman`).
fn dialog_block<'v>(
    v: &'v serde_json::Value,
    event: &TailEvent,
) -> Option<(TailTool, &'v serde_json::Value)> {
    let TailEvent::NeedsHuman { tool } = *event else { return None };
    let name = tool.name();
    let call = v["message"]["content"]
        .as_array()?
        .iter()
        .find(|b| b["type"].as_str() == Some("tool_use") && b["name"].as_str() == Some(name))?;
    Some((tool, call))
}

/// How far back `prompted_since` reads: once per told hand at a start, so
/// wider than the per-second readers' 64 KiB, which one turn's tool output
/// fills.
const PROMPT_WINDOW: u64 = 1024 * 1024;

/// The API error a failed turn ends on, as the transcript renders it.
pub struct ApiError {
    /// The hook set's class word (`rate_limit`, `model_not_found`, …).
    pub class: String,
    /// The rendered text, the hook set's `last_assistant_message`.
    pub text: Option<String>,
}

/// The error the LAST turn failed on, if the transcript says it yet (T-659).
/// Claude Code closes a failed turn with one `assistant` record of model
/// `<synthetic>` carrying `isApiErrorMessage: true`, the class in `error` in
/// the hook set's own words, and the rendered message as its one text block
/// (2.1.289, measured for `model_not_found`, `authentication_failed` and
/// `max_output_tokens`). The walk skips latches, attachments and `system`
/// rows — a retry's `api_error` row is one, written mid-turn and not the
/// class — and stops at the first other `user` or `assistant` record: an
/// error row behind a newer prompt or reply belongs to an older turn, and a
/// turn whose error is not flushed yet has its prompt or its last reply as
/// the last word.
pub fn api_error(path: &Path) -> Option<ApiError> {
    use serde_json::Value;
    for v in tail_records(path)? {
        if v.get("uuid").is_none() {
            continue;
        }
        match v.get("type").and_then(Value::as_str) {
            Some("assistant") => {
                if v.get("isApiErrorMessage").and_then(Value::as_bool) != Some(true) {
                    return None;
                }
                let class = v
                    .get("error")
                    .or_else(|| v.get("apiError"))
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_string();
                let text = mesimon_core::adopt::assistant_text(&v).map(str::to_string);
                return Some(ApiError { class, text });
            }
            Some("user") => return None,
            _ => continue,
        }
    }
    None
}

/// What `sample_agent` reads off a transcript's tail (T-973), unbounded and
/// unscrubbed: the caller bounds and scrubs. `current_tool` is the newest
/// tool call with no result yet (its name, and when its record was written),
/// none where the newest call came back or a turn's end or an abort is newer
/// than it; `recent_tools` the names of the last five calls, newest first;
/// `last_text` the last text the agent wrote (`adopt::assistant_text`). All
/// inside the last 64 KiB, so a long tool result may leave fewer, and a call
/// whose start lies further back, or behind a compaction, is not seen in
/// flight.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TailSample {
    pub current_tool: Option<(String, Option<u64>)>,
    pub recent_tools: Vec<String>,
    pub last_text: Option<String>,
}

/// How many tool names a sample carries (T-973).
pub const SAMPLE_TOOLS: usize = 5;

/// `TailSample` of the transcript at `path`; `None` where it cannot be read.
pub fn sample(path: &Path) -> Option<TailSample> {
    let mut out = TailSample::default();
    let mut answered = std::collections::HashSet::new();
    let mut current_settled = false;
    for v in tail_records(path)? {
        // A turn's end, an abort, or a compaction (its boundary or the
        // summary under it, round 2): no call older than it is in flight as
        // far as this transcript knows. A compaction ends no turn and moves
        // no clock; it only bounds what the tail can say of a call.
        let compaction = v.get("subtype").and_then(serde_json::Value::as_str)
            == Some("compact_boundary")
            || mesimon_core::adopt::is_compact_summary(&v);
        if compaction
            || matches!(classify_tail_record(&v), TailEvent::TurnComplete | TailEvent::Aborted)
        {
            current_settled = true;
        }
        let blocks = v
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(serde_json::Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let field = |b: &serde_json::Value, k: &str| {
            b.get(k).and_then(serde_json::Value::as_str).map(str::to_string)
        };
        match v.get("type").and_then(serde_json::Value::as_str) {
            Some("user") => {
                for b in
                    blocks.iter().filter(|b| field(b, "type").as_deref() == Some("tool_result"))
                {
                    answered.extend(field(b, "tool_use_id"));
                }
            }
            Some("assistant") => {
                // A record's blocks run oldest first.
                for b in
                    blocks.iter().rev().filter(|b| field(b, "type").as_deref() == Some("tool_use"))
                {
                    let name = field(b, "name").unwrap_or_else(|| "tool".into());
                    // The newest call with no result is in flight; a newer
                    // one that came back (a parallel sibling) does not end
                    // the search, a turn's end or an abort does (round 1).
                    let came_back = field(b, "id").is_some_and(|id| answered.contains(&id));
                    if !current_settled && !came_back {
                        current_settled = true;
                        out.current_tool = Some((name.clone(), record_ms(&v)));
                    }
                    if out.recent_tools.len() < SAMPLE_TOOLS {
                        out.recent_tools.push(name);
                    }
                }
            }
            _ => {}
        }
        if out.last_text.is_none() {
            out.last_text = mesimon_core::adopt::assistant_text(&v).map(str::to_string);
        }
        if current_settled && out.last_text.is_some() && out.recent_tools.len() == SAMPLE_TOOLS {
            break;
        }
    }
    Some(out)
}

/// The records of the last 64 KiB, NEWEST first, each parsed as it is
/// asked for (T-688): every reader above walks back from the end and stops
/// at the first record that decides, and this runs once a second per
/// Running pane past the quiet threshold, on the writer thread. The window
/// may open mid-record, so the first line of a truncated read is dropped; a
/// line that is not JSON is skipped (09 §4.3: never resync).
fn tail_records(path: &Path) -> Option<TailRecords> {
    tail_records_in(path, 64 * 1024)
}

/// `tail_records` over the last `window` bytes, for the readers that look
/// further back than a second's.
fn tail_records_in(path: &Path, window: u64) -> Option<TailRecords> {
    let len = std::fs::metadata(path).ok()?.len();
    let text = window_text(path, len, window)?;
    let end = text.len();
    Some(TailRecords { text, end })
}

/// `tail_records`' walk: `end` is where the next line to try ends.
struct TailRecords {
    text: String,
    end: usize,
}

impl Iterator for TailRecords {
    type Item = serde_json::Value;
    fn next(&mut self) -> Option<Self::Item> {
        while self.end > 0 {
            let head = &self.text[..self.end];
            let start = head.rfind('\n').map_or(0, |i| i + 1);
            let line = &head[start..];
            self.end = start.saturating_sub(1);
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(v) = serde_json::from_str(line) {
                return Some(v);
            }
        }
        None
    }
}

/// The whole lines in the final `window` bytes of a `len`-byte JSONL file:
/// the read can open mid-record and mid-UTF-8, so it is lossy and its first
/// line is dropped when it did not start at the top. `None` only when the
/// file cannot be read.
pub(crate) fn window_text(path: &Path, len: u64, window: u64) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let start = len.saturating_sub(window);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    // Up to `len` and no further (T-973, round 1): bytes appended since the
    // stat do not stretch the window.
    f.take(len.saturating_sub(start)).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf).into_owned();
    if start == 0 {
        return Some(text);
    }
    Some(text.split_once('\n').map(|(_, rest)| rest.to_string()).unwrap_or_default())
}

/// Per-session cursor, daemon-held, never persisted.
#[derive(Debug)]
pub struct TailCursor {
    pub path: PathBuf,
    pub byte_offset: u64,
    pub partial: Vec<u8>,
    /// Last time the file grew (epoch ms) — feeds the quiet detector.
    pub grew_at: u64,
    pub tools: ToolLedger,
}

impl TailCursor {
    /// Start at EOF: attaching a session must not replay months of history
    /// as fresh activity. Preview comes from the census, not the cursor.
    pub fn at_end(path: PathBuf, now: u64) -> Self {
        let byte_offset = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let mut tools = ToolLedger::default();
        if let Some(records) = tail_records(&path) {
            let records: Vec<_> = records.collect();
            for record in records.iter().rev() {
                tools.observe(record);
            }
        }
        Self { path, byte_offset, partial: Vec::new(), grew_at: now, tools }
    }

    /// Read whatever appeared since the last poll and return the complete
    /// records. Best-effort: any I/O failure yields no lines and no cursor
    /// movement (the next poll retries).
    pub fn poll(&mut self, now: u64) -> Vec<String> {
        let Ok(meta) = std::fs::metadata(&self.path) else { return Vec::new() };
        let len = meta.len();
        if len < self.byte_offset {
            // Rotation/truncation guard (09 §4.3).
            self.byte_offset = 0;
            self.partial.clear();
            self.tools = ToolLedger::default();
        }
        if len == self.byte_offset {
            return Vec::new();
        }
        let Ok(mut f) = std::fs::File::open(&self.path) else { return Vec::new() };
        if f.seek(SeekFrom::Start(self.byte_offset)).is_err() {
            return Vec::new();
        }
        let mut new = Vec::new();
        if f.take(len - self.byte_offset).read_to_end(&mut new).is_err() {
            return Vec::new();
        }
        self.byte_offset += new.len() as u64;
        self.grew_at = now;

        let mut buf = std::mem::take(&mut self.partial);
        buf.extend_from_slice(&new);
        let (complete, rest) = match buf.iter().rposition(|b| *b == b'\n') {
            Some(i) => (&buf[..=i], &buf[i + 1..]),
            None => (&buf[..0], &buf[..]),
        };
        let lines: Vec<String> = String::from_utf8_lossy(complete)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect();
        self.partial = rest.to_vec();
        for line in &lines {
            if let Ok(record) = serde_json::from_str(line) {
                self.tools.observe(&record);
            }
        }
        lines
    }
}

/// The prompts Claude Code queues from here on (T-2080). Words entered over
/// a running turn are appended at the Enter as a `queue-operation` whose
/// `operation` is `enqueue` and whose `content` is the prompt a
/// `UserPromptSubmit` would carry, `<pasted_content>` lines included
/// (2.1.358). Opened before the words go in, so an older queueing of the
/// same words is never read as theirs.
pub struct Enqueued {
    path: PathBuf,
    at: u64,
}

impl Enqueued {
    pub fn from_end(path: PathBuf) -> Self {
        let at = std::fs::metadata(&path).map_or(0, |m| m.len());
        Self { path, at }
    }

    /// Were exactly `words` queued since the last look?
    pub fn took(&mut self, words: &str) -> bool {
        let Ok(meta) = std::fs::metadata(&self.path) else { return false };
        // A file cut short is read on from its new end.
        self.at = self.at.min(meta.len());
        if self.at == meta.len() {
            return false;
        }
        let Some(buf) = read_bytes(&self.path, self.at, meta.len()) else { return false };
        // A record half written now is read whole at the next look.
        let (text, whole) = whole_lines(&buf, false);
        self.at += whole;
        text.lines().any(|line| {
            line.contains("\"queue-operation\"")
                && serde_json::from_str::<serde_json::Value>(line).is_ok_and(|v| {
                    v["type"] == "queue-operation"
                        && v["operation"] == "enqueue"
                        && v["content"]
                            .as_str()
                            .is_some_and(|c| c == words || pasted_content(c) == Some(words))
                })
        })
    }
}

/// A failed turn's closing record as Claude Code 2.1.289 writes it (T-659,
/// measured: `--model claude-no-such-model-0`, an invalid
/// `ANTHROPIC_API_KEY`, `CLAUDE_CODE_MAX_OUTPUT_TOKENS=1`), trimmed of the
/// envelope fields nothing here reads.
#[cfg(test)]
pub(crate) fn error_row(class: &str, text: &str) -> serde_json::Value {
    serde_json::json!({"uuid": format!("err-{class}"), "type": "assistant",
        "timestamp": "2026-10-05T11:35:48.686Z",
        "message": {"model": "<synthetic>", "role": "assistant", "stop_reason": "stop_sequence",
            "stop_sequence": "", "type": "message", "usage": {"input_tokens": 0, "output_tokens": 0},
            "content": [{"type": "text", "text": text}]},
        "error": class, "isApiErrorMessage": true, "apiErrorStatus": 404})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("msmn-tail-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("t.jsonl")
    }

    /// T-983: a turn is found again by its prompt's id alone, on the shapes
    /// measured on 2.1.310 and in the machine's corpus. No stamp is read:
    /// every record here has the same one.
    #[test]
    fn a_turn_is_found_by_its_prompt_id_and_ends_at_a_close_or_another_prompt() {
        let path = tmp("prompt-open");
        let ts = "2026-10-25T08:00:00.000Z";
        let prompt = |pid: &str, n: u32| {
            serde_json::json!({"uuid": format!("u-{pid}-{n}"), "type": "user", "timestamp": ts,
                "promptId": pid, "message": {"content": "Reply OK and nothing else."}})
        };
        let call = |n: u32| {
            serde_json::json!({"uuid": format!("a-{n}"), "type": "assistant", "timestamp": ts,
                "message": {"content": [{"type": "tool_use", "id": format!("t{n}"), "name": "Bash", "input": {}}]}})
        };
        let result = |pid: &str, n: u32| {
            serde_json::json!({"uuid": format!("r-{n}"), "type": "user", "timestamp": ts, "promptId": pid,
                "message": {"content": [{"type": "tool_result", "tool_use_id": format!("t{n}"), "content": "ok"}]}})
        };
        let end = |n: u32| {
            serde_json::json!({"uuid": format!("e-{n}"), "type": "assistant", "timestamp": ts,
                "message": {"stop_reason": "end_turn", "content": [{"type": "text", "text": "OK"}]}})
        };
        let boundary = serde_json::json!({"uuid": "cb", "type": "system", "subtype": "compact_boundary", "timestamp": ts});
        let summary = |pid: &str| {
            serde_json::json!({"uuid": format!("s-{pid}"), "type": "user", "timestamp": ts, "promptId": pid,
                "isCompactSummary": true, "message": {"content": "This session is being continued"}})
        };
        let queued = serde_json::json!({"type": "attachment", "uuid": "q", "timestamp": ts,
            "attachment": {"type": "queued_command", "prompt": "Also say STEERED."}});
        let interrupt = |pid: &str| {
            serde_json::json!({"uuid": "i", "type": "user", "timestamp": ts, "promptId": pid,
                "message": {"content": [{"type": "text", "text": "[Request interrupted by user]"}]}})
        };
        let open = |lines: &[serde_json::Value], pid: &str| {
            let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
            std::fs::write(&path, body).unwrap();
            prompt_still_open(&path, pid)
        };
        // Repeated words: the same text twice, two ids; the second runs on.
        let repeated = [prompt("P1", 1), end(1), prompt("P2", 2), call(2), result("P2", 2)];
        assert_eq!(open(&repeated, "P2"), Some(true));
        assert_eq!(open(&repeated, "P1"), Some(false), "P1 closed before P2");
        // T-973 round 3's counterexample: A, A's close, B's prompt and tool.
        let a_close_b = [prompt("A", 1), end(1), prompt("B", 2), call(2)];
        assert_eq!(open(&a_close_b, "A"), Some(false));
        // A turn cut off with no close (a killed process, back-to-back
        // prompts), and one cut off by the next prompt, whose last result
        // the engine writes under the new id.
        assert_eq!(
            open(&[prompt("A", 1), call(1), result("A", 1), prompt("B", 2)], "A"),
            Some(false)
        );
        assert_eq!(
            open(&[prompt("A", 1), call(1), result("B", 1), prompt("B", 2)], "A"),
            Some(false)
        );
        // The delayed writer: the prompt's record not on disk yet.
        assert_eq!(open(&[prompt("A", 1), end(1)], "B"), None);
        // A mid-turn compaction's summary carries the running prompt's id.
        let compacted =
            [prompt("A", 1), call(1), result("A", 1), boundary.clone(), summary("A"), call(2)];
        assert_eq!(open(&compacted, "A"), Some(true));
        // One at the next prompt's submit carries the new prompt's.
        let at_submit = [prompt("A", 1), end(1), boundary, summary("B"), prompt("B", 2)];
        assert_eq!(open(&at_submit, "A"), Some(false));
        // Words typed into the running turn ride its id, as an attachment.
        let steered = [prompt("A", 1), call(1), queued, result("A", 1), call(2)];
        assert_eq!(open(&steered, "A"), Some(true));
        // An Esc ends it, and so does one that is the first record of the
        // turn the window holds (its opening prompt read past, round 1).
        assert_eq!(open(&[prompt("A", 1), call(1), interrupt("A")], "A"), Some(false));
        assert_eq!(open(&[end(0), interrupt("A")], "A"), Some(false));
        assert_eq!(prompt_still_open(&path.with_file_name("none.jsonl"), "A"), None);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// T-973: the sample's facts off a transcript: the call with no result
    /// is in flight, timed from its record; the last five names, newest
    /// first, parallel calls included; the last text; and a call that came
    /// back, or a turn that ended after it, is in flight no more.
    #[test]
    fn a_sample_reads_the_tool_in_flight_the_last_tools_and_the_last_text() {
        let path = tmp("sample");
        let call = |id: &str, name: &str, ts: &str| {
            serde_json::json!({"uuid": format!("a-{id}"), "type": "assistant", "timestamp": ts,
                "message": {"content": [{"type": "tool_use", "id": id, "name": name, "input": {}}]}})
        };
        let result = |id: &str| {
            serde_json::json!({"uuid": format!("r-{id}"), "type": "user",
                "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": "ok"}]}})
        };
        let text = serde_json::json!({"uuid": "t", "type": "assistant",
            "message": {"content": [{"type": "text", "text": "Running the suite again."}]}});
        let parallel = serde_json::json!({"uuid": "p", "type": "assistant",
            "message": {"content": [
                {"type": "tool_use", "id": "g1", "name": "Grep", "input": {}},
                {"type": "tool_use", "id": "g2", "name": "Glob", "input": {}}]}});
        let lines = [
            call("e1", "Edit", "2026-10-25T01:00:00Z"),
            result("e1"),
            parallel.clone(),
            result("g1"),
            result("g2"),
            call("r1", "Read", "2026-10-25T01:00:01Z"),
            result("r1"),
            text,
            call("b1", "Bash", "2026-10-25T01:00:02Z"),
        ];
        let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
        std::fs::write(&path, &body).unwrap();
        let s = sample(&path).unwrap();
        let at = mesimon_core::adopt::iso_ms("2026-10-25T01:00:02Z");
        assert_eq!(s.current_tool, Some(("Bash".to_string(), at)));
        assert_eq!(s.recent_tools, ["Bash", "Read", "Glob", "Grep", "Edit"]);
        assert_eq!(s.last_text.as_deref(), Some("Running the suite again."));
        // Its result lands: nothing in flight, the names unchanged.
        std::fs::write(&path, format!("{body}{}\n", result("b1"))).unwrap();
        let s = sample(&path).unwrap();
        assert_eq!(s.current_tool, None);
        assert_eq!(s.recent_tools[0], "Bash");
        // A turn's end after an unanswered call: not in flight either.
        let done = serde_json::json!({"uuid": "d", "type": "system", "subtype": "turn_duration"});
        std::fs::write(&path, format!("{body}{done}\n")).unwrap();
        assert_eq!(sample(&path).unwrap().current_tool, None);
        assert_eq!(sample(&path.with_file_name("absent.jsonl")), None);
        std::fs::write(&path, "").unwrap();
        assert_eq!(sample(&path), Some(TailSample::default()));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// Round 1: a parallel batch whose newer call came back leaves the
    /// older one in flight; either answered leaves the other; both answered
    /// leave none; a turn's end or an abort after them settles it.
    #[test]
    fn a_sample_finds_the_call_still_running_in_a_parallel_batch() {
        let path = tmp("sample-parallel");
        let batch = serde_json::json!({"uuid": "p", "type": "assistant",
            "timestamp": "2026-10-25T02:00:00Z",
            "message": {"content": [
                {"type": "tool_use", "id": "a", "name": "Bash", "input": {}},
                {"type": "tool_use", "id": "b", "name": "Grep", "input": {}}]}});
        let result = |id: &str| {
            serde_json::json!({"uuid": format!("r-{id}"), "type": "user",
                "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": "ok"}]}})
        };
        let current = |lines: &[serde_json::Value]| {
            let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
            std::fs::write(&path, body).unwrap();
            sample(&path).unwrap().current_tool.map(|(name, _)| name)
        };
        assert_eq!(current(&[batch.clone(), result("b")]).as_deref(), Some("Bash"), "only B back");
        assert_eq!(current(&[batch.clone(), result("a")]).as_deref(), Some("Grep"), "only A back");
        assert_eq!(
            current(std::slice::from_ref(&batch)).as_deref(),
            Some("Grep"),
            "neither: the newest"
        );
        assert_eq!(current(&[batch.clone(), result("a"), result("b")]), None, "both back");
        let done = serde_json::json!({"uuid": "d", "type": "system", "subtype": "turn_duration"});
        assert_eq!(current(&[batch.clone(), result("b"), done]), None, "a turn's end after them");
        let abort = serde_json::json!({"uuid": "x", "type": "user",
            "message": {"content": "[Request interrupted by user]"}});
        assert_eq!(current(&[batch.clone(), result("b"), abort]), None, "an abort after them");
        // The names stay the last five, whatever the search found.
        let s = sample(&path).unwrap();
        assert_eq!(s.recent_tools, ["Grep", "Bash"]);
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// Round 2: a compaction bounds what the tail knows of a call: an
    /// unanswered call before it is not in flight after it, and a call made
    /// after it is.
    #[test]
    fn a_compaction_bounds_the_call_in_flight() {
        let path = tmp("sample-compact");
        let call = |id: &str| {
            serde_json::json!({"uuid": format!("a-{id}"), "type": "assistant",
                "message": {"content": [{"type": "tool_use", "id": id, "name": "Bash", "input": {}}]}})
        };
        let boundary =
            serde_json::json!({"uuid": "c", "type": "system", "subtype": "compact_boundary"});
        let summary = serde_json::json!({"uuid": "s", "type": "user", "isCompactSummary": true,
            "message": {"content": "This session is being continued"}});
        let write = |lines: &[serde_json::Value]| {
            let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
            std::fs::write(&path, body).unwrap();
        };
        write(&[call("old"), boundary.clone(), summary.clone()]);
        let s = sample(&path).unwrap();
        assert_eq!(s.current_tool, None, "nothing after the boundary");
        assert_eq!(s.recent_tools, ["Bash"], "the names still reach back");
        write(&[call("old"), boundary, summary, call("new")]);
        assert!(sample(&path).unwrap().current_tool.is_some(), "a call made after it");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// Round 1: the window ends at the length it was asked for, so bytes
    /// appended after the stat do not stretch it.
    #[test]
    fn a_window_reads_no_further_than_its_length() {
        let path = tmp("window-len");
        std::fs::write(&path, "one\ntwo\nthree\n").unwrap();
        assert_eq!(window_text(&path, 8, 1024).as_deref(), Some("one\ntwo\n"));
        assert_eq!(window_text(&path, 8, 5).as_deref(), Some("two\n"), "its first line cut");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn abort_backfill_requires_current_timestamp_and_no_newer_turn() {
        let path = tmp("abort-backfill");
        let record = serde_json::json!({"uuid":"abort", "type":"user",
            "timestamp":"2026-09-05T16:56:32.998Z",
            "message":{"content":"[Request interrupted by user]"}});
        let stamp = mesimon_core::adopt::record_ms(&record).unwrap();
        std::fs::write(&path, format!("{record}\n")).unwrap();
        assert_eq!(aborted_since(&path, stamp - 1).as_deref(), Some("abort"));
        assert_eq!(aborted_since(&path, stamp + 1), None);
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(
            file,
            "{{\"uuid\":\"new\",\"type\":\"user\",\"message\":{{\"content\":\"next prompt\"}}}}"
        )
        .unwrap();
        assert_eq!(aborted_since(&path, stamp - 1), None);
        std::fs::write(&path, "{\"uuid\":\"abort\",\"type\":\"user\",\"message\":{\"content\":\"[Request interrupted by user]\"}}\n").unwrap();
        assert_eq!(aborted_since(&path, 0), None, "undated history is not fresh evidence");
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// T-933: the dialog a restart rebuilds is the interaction tool's call
    /// with no result of its id after it; its sibling calls in a batch and
    /// their results do not close it, its own result or a later word does.
    #[test]
    fn an_open_dialog_is_a_call_with_no_result_after_it() {
        let path = tmp("open-dialog");
        let call = |uuid: &str, id: &str, name: &str, input: serde_json::Value| {
            serde_json::json!({"uuid": uuid, "type": "assistant", "message": {"content": [
                {"type": "tool_use", "id": id, "name": name, "input": input}]}})
        };
        let result = |uuid: &str, id: &str| {
            serde_json::json!({"uuid": uuid, "type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": id, "content": "ok"}]}})
        };
        let write = |records: &[serde_json::Value]| {
            let body: String = records.iter().map(|r| format!("{r}\n")).collect();
            std::fs::write(&path, body).unwrap();
        };
        let prompt = serde_json::json!({"uuid": "p", "type": "user", "message": {"content": "go"}});
        let plan = call("c", "toolu_plan", "ExitPlanMode", serde_json::json!({"plan": "1. a"}));
        let latch = serde_json::json!({"type": "last-prompt"});

        write(&[prompt.clone(), plan.clone(), latch.clone()]);
        let open = open_dialog(&path).expect("the plan is open");
        assert_eq!((open.tool, open.id.as_str()), (TailTool::ExitPlanMode, "toolu_plan"));
        assert_eq!(open.input["plan"], "1. a");

        // A batch: a sibling call and its result after the question.
        let ask = call("q", "toolu_q", "AskUserQuestion", serde_json::json!({"questions": []}));
        let bash = call("b", "toolu_b", "Bash", serde_json::json!({}));
        write(&[prompt.clone(), ask.clone(), bash.clone(), result("rb", "toolu_b")]);
        let open = open_dialog(&path).expect("the question stands beside its batch");
        assert_eq!((open.tool, open.id.as_str()), (TailTool::AskUserQuestion, "toolu_q"));

        // Answered in the restart's window: its own result, then the turn on.
        write(&[prompt.clone(), plan.clone(), result("rp", "toolu_plan")]);
        assert!(open_dialog(&path).is_none(), "its own result closes it");
        write(&[prompt.clone(), plan.clone(), result("rp", "toolu_plan"), bash.clone()]);
        assert!(open_dialog(&path).is_none(), "a call after its result");
        let esc = serde_json::json!({"uuid": "x", "type": "user",
            "message": {"content": "[Request interrupted by user]"}});
        write(&[prompt.clone(), plan.clone(), esc]);
        assert!(open_dialog(&path).is_none(), "an Esc out of it");
        write(&[plan, prompt]);
        assert!(open_dialog(&path).is_none(), "a newer prompt");
        write(&[serde_json::json!({"uuid": "t", "type": "assistant",
            "message": {"content": [{"type": "text", "text": "done"}]}})]);
        assert!(open_dialog(&path).is_none(), "no dialog at all");
        assert!(open_dialog(std::path::Path::new("/nonexistent/x.jsonl")).is_none());
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    /// T-1641: a dialog Claude Code 2.1.333 never wrote (its call has no
    /// line while unanswered) is still open across latches, attachments, a
    /// side chain and older history; its own result, a newer prompt, reply
    /// or interrupt ends it.
    #[test]
    fn a_dialog_with_no_line_is_superseded_only_by_the_conversation_going_on() {
        let path = tmp("superseded");
        let at = |s: u32| format!("2026-12-01T17:33:{s:02}.000Z");
        let since = mesimon_core::adopt::record_ms(&serde_json::json!({"timestamp": at(30)}))
            .expect("a stamp");
        let write = |records: &[serde_json::Value]| {
            let body: String = records.iter().map(|r| format!("{r}\n")).collect();
            std::fs::write(&path, body).unwrap();
        };
        let older = serde_json::json!({"uuid": "o", "type": "assistant", "timestamp": at(20),
            "message": {"content": [{"type": "tool_use", "id": "toolu_w", "name": "Write", "input": {}}]}});
        let other = serde_json::json!({"uuid": "r", "type": "user", "timestamp": at(31),
            "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_w", "content": "ok"}]}});
        let flow = serde_json::json!({"type": "data-flow-records", "records": [
            {"tool_name": "ExitPlanMode", "tool_use_id": "toolu_plan", "no_message": true}]});
        let attachment =
            serde_json::json!({"uuid": "a", "type": "attachment", "timestamp": at(31)});
        let side = serde_json::json!({"uuid": "s", "type": "assistant", "isSidechain": true,
            "timestamp": at(40), "message": {"content": [{"type": "text", "text": "sub"}]}});
        let quiet = [older.clone(), other, flow.clone(), attachment, side];
        write(&quiet);
        assert!(!dialog_superseded(&path, "toolu_plan", since), "the 2.1.333 shape: still open");
        assert!(!dialog_superseded(
            std::path::Path::new("/nonexistent/x.jsonl"),
            "toolu_plan",
            since
        ));

        let result = serde_json::json!({"uuid": "rp", "type": "user", "timestamp": at(10),
            "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_plan",
            "is_error": true, "content": "keep planning"}]}});
        let prompt = serde_json::json!({"uuid": "p", "type": "user", "timestamp": at(50),
            "message": {"content": "go on"}});
        let reply = serde_json::json!({"uuid": "y", "type": "assistant", "timestamp": at(50),
            "message": {"content": [{"type": "text", "text": "No response requested."}]}});
        let esc = serde_json::json!({"uuid": "x", "type": "user", "timestamp": at(50),
            "message": {"content": "[Request interrupted by user]"}});
        for (last, why) in [
            (result, "its own result, at any date"),
            (prompt.clone(), "a prompt"),
            (reply, "a reply"),
            (esc, "an Esc"),
        ] {
            let mut records = quiet.to_vec();
            records.push(last);
            records.push(flow.clone());
            write(&records);
            assert!(dialog_superseded(&path, "toolu_plan", since), "{why}");
        }
        // A prompt older than the spell is history, not an end.
        let mut stale = prompt;
        stale["timestamp"] = serde_json::json!(at(5));
        write(&[stale, older]);
        assert!(!dialog_superseded(&path, "toolu_plan", since), "history before the spell");
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    /// The records as Claude Code 2.1.358 wrote them for an answer typed
    /// over a running turn (rig `PH14`, T-2076).
    #[test]
    fn a_queued_prompt_is_read_by_its_own_words_and_only_once_queued() {
        let path = tmp("enqueued");
        let row = |op: &str, content: &str| {
            let v = serde_json::json!({"type": "queue-operation", "operation": op,
                "timestamp": "2026-12-24T12:30:43.358Z", "sessionId": "s", "content": content});
            format!("{v}\n")
        };
        let add = |text: &str| {
            let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            std::io::Write::write_all(&mut f, text.as_bytes()).unwrap();
        };
        let words = "decision hand 01M\n> Choose the \"stock\"\n\nThe person chose:\nGloss é";
        let wrapped =
            format!("<pasted_content id=\"b33a\">\n{words}\n</pasted_content id=\"b33a\">");
        // The same words queued before the send are not this send's.
        std::fs::write(&path, row("enqueue", &wrapped)).unwrap();
        let mut queue = Enqueued::from_end(path.clone());
        assert!(!queue.took(words));
        for other in [
            row("enqueue", "Something else"),
            row("enqueue", &format!("{words} and more")),
            row("remove", &wrapped),
            serde_json::json!({"type": "user", "message": {"content": row("enqueue", words)}})
                .to_string()
                + "\n",
            "\"queue-operation\" torn\n".into(),
        ] {
            add(&other);
            assert!(!queue.took(words), "{other}");
        }
        // Read once its line is whole.
        let line = row("enqueue", &wrapped);
        let (head, tail) = line.split_at(line.len() - 9);
        add(head);
        assert!(!queue.took(words));
        add(tail);
        assert!(queue.took(words));
        assert!(!queue.took(words), "each is read once");
        add(&row("enqueue", words));
        assert!(queue.took(words), "and a one-line paste is unwrapped");
        std::fs::write(&path, "").unwrap();
        assert!(!queue.took(words));
        add(&row("enqueue", words));
        assert!(queue.took(words), "a file cut short is read on");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn starts_at_end_and_keeps_fragments() {
        let p = tmp("frag");
        std::fs::write(&p, "{\"old\":1}\n").unwrap();
        let mut c = TailCursor::at_end(p.clone(), 0);
        assert!(c.poll(1).is_empty(), "history is not activity");

        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        write!(f, "{{\"a\":1}}\n{{\"b\":").unwrap();
        f.flush().unwrap();
        assert_eq!(c.poll(2), vec!["{\"a\":1}".to_string()]);

        writeln!(f, "2}}").unwrap();
        f.flush().unwrap();
        assert_eq!(c.poll(3), vec!["{\"b\":2}".to_string()]);
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    #[test]
    fn shrink_resets_to_zero() {
        let p = tmp("rot");
        std::fs::write(&p, "{\"a\":1}\n{\"b\":2}\n").unwrap();
        let mut c = TailCursor::at_end(p.clone(), 0);
        std::fs::write(&p, "{\"c\":3}\n").unwrap();
        assert_eq!(c.poll(1), vec!["{\"c\":3}".to_string()]);
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    #[test]
    fn missing_file_is_quietly_nothing() {
        let mut c = TailCursor::at_end(PathBuf::from("/nonexistent/x.jsonl"), 0);
        assert!(c.poll(1).is_empty());
    }

    /// T-688: the walk is newest first, skips blank and non-JSON lines, and
    /// drops the torn first line of a window that opened mid-record.
    #[test]
    fn tail_records_walk_newest_first_and_drop_the_torn_head() {
        let p = tmp("walk");
        std::fs::write(&p, "{\"n\":1}\n\n{\"n\":2}\r\nnot json\n{\"n\":3}\n").unwrap();
        let seen: Vec<u64> = tail_records(&p).unwrap().map(|v| v["n"].as_u64().unwrap()).collect();
        assert_eq!(seen, vec![3, 2, 1]);
        // A window shorter than the file opens mid-record: that line goes.
        let text = window_text(&p, std::fs::metadata(&p).unwrap().len(), 14).unwrap();
        assert_eq!(text, "{\"n\":3}\n", "the torn `not json` head is gone");
        let mut torn = TailRecords { end: text.len(), text };
        assert_eq!(torn.next().unwrap()["n"], 3);
        assert!(torn.next().is_none());
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    #[test]
    fn last_event_reads_through_trailing_latches() {
        let p = tmp("rest");
        std::fs::write(
            &p,
            "{\"uuid\":\"u1\",\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"done work\"}]}}\n\
             {\"uuid\":\"u2\",\"type\":\"system\",\"subtype\":\"turn_duration\"}\n\
             {\"type\":\"last-prompt\"}\n{\"type\":\"mode\"}\nnot json at all\n",
        )
        .unwrap();
        assert_eq!(last_event(&p), Some(TailEvent::TurnComplete));
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    #[test]
    fn turn_done_since_reads_a_finished_turn_and_refuses_an_older_one() {
        let p = tmp("turndone");
        // The shape current Claude Code writes: the closing assistant record,
        // the stop-hook summary, then the uuid-less latches.
        std::fs::write(
            &p,
            "{\"uuid\":\"u0\",\"type\":\"user\",\"timestamp\":\"2026-09-05T16:50:00.000Z\",\"message\":{\"content\":\"go\"}}\n\
             {\"uuid\":\"u1\",\"type\":\"assistant\",\"timestamp\":\"2026-09-05T16:56:32.998Z\",\"message\":{\"stop_reason\":\"end_turn\",\"content\":[{\"type\":\"text\",\"text\":\"done\"}]}}\n\
             {\"uuid\":\"u2\",\"type\":\"system\",\"subtype\":\"stop_hook_summary\",\"timestamp\":\"2026-09-05T16:56:33.447Z\"}\n\
             {\"type\":\"agent-name\"}\n{\"type\":\"mode\"}\n",
        )
        .unwrap();
        let close = 1_788_627_393_447;
        assert!(turn_done_since(&p, close - 60_000), "a turn that began before the close is done");
        assert!(turn_done_since(&p, close), "at the stamp itself");
        assert!(
            !turn_done_since(&p, close + 1),
            "a turn begun after the close: the recordless Esc"
        );
        // A tool result after the close: the next turn is open.
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        writeln!(f, "{{\"uuid\":\"u3\",\"type\":\"user\",\"message\":{{\"content\":[{{\"type\":\"tool_result\"}}]}}}}").unwrap();
        writeln!(f, "{{\"uuid\":\"u4\",\"type\":\"attachment\"}}").unwrap();
        assert!(!turn_done_since(&p, close - 60_000));
        assert!(!turn_done_since(Path::new("/nonexistent/x.jsonl"), 0));
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    #[test]
    fn prompted_since_reads_a_persons_prompt_and_nothing_else() {
        let p = tmp("prompted");
        // The hand's turn: a prompt, a tool's result, the close.
        std::fs::write(
            &p,
            "{\"uuid\":\"u0\",\"type\":\"user\",\"timestamp\":\"2026-09-05T16:50:00.000Z\",\"message\":{\"content\":\"go\"}}\n\
             {\"uuid\":\"u1\",\"type\":\"user\",\"timestamp\":\"2026-09-05T16:51:00.000Z\",\"message\":{\"content\":[{\"type\":\"tool_result\"}]}}\n\
             {\"uuid\":\"u2\",\"type\":\"assistant\",\"timestamp\":\"2026-09-05T16:52:00.000Z\",\"message\":{\"stop_reason\":\"end_turn\",\"content\":[{\"type\":\"text\",\"text\":\"done\"}]}}\n\
             {\"type\":\"mode\"}\n",
        )
        .unwrap();
        let go = 1_788_627_000_000;
        assert!(prompted_since(&p, go), "the prompt at the stamp itself");
        assert!(!prompted_since(&p, go + 1), "a tool's result and a close are no prompt");
        // An interrupt and the harness's wake-up are no person's words either.
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        writeln!(f, "{{\"uuid\":\"u3\",\"type\":\"user\",\"timestamp\":\"2026-09-05T16:53:00.000Z\",\"message\":{{\"content\":\"[Request interrupted by user]\"}}}}").unwrap();
        writeln!(f, "{{\"uuid\":\"u4\",\"type\":\"user\",\"timestamp\":\"2026-09-05T16:54:00.000Z\",\"message\":{{\"content\":\"<task-notification><task-id>x</task-id>\"}}}}").unwrap();
        assert!(!prompted_since(&p, go + 1));
        // The next turn's prompt.
        writeln!(f, "{{\"uuid\":\"u5\",\"type\":\"user\",\"timestamp\":\"2026-09-05T16:55:00.000Z\",\"message\":{{\"content\":\"staging\"}}}}").unwrap();
        assert!(prompted_since(&p, go + 1));
        assert!(!prompted_since(&p, go + 300_001), "a prompt older than the stamp");
        assert!(!prompted_since(Path::new("/nonexistent/x.jsonl"), 0));
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    /// T-1279: a restart keeps a crown told its rules only where the
    /// transcript shows no compaction since the telling and reaches back
    /// to it; a side chain's boundary is not the conversation's.
    #[test]
    fn compacted_since_reads_a_main_chain_boundary_after_the_stamp() {
        let p = tmp("compacted");
        std::fs::write(
            &p,
            "{\"uuid\":\"u0\",\"type\":\"user\",\"timestamp\":\"2026-09-05T16:50:00.000Z\",\"message\":{\"content\":\"go\"}}\n\
             {\"uuid\":\"u1\",\"type\":\"assistant\",\"timestamp\":\"2026-09-05T16:52:00.000Z\",\"message\":{\"stop_reason\":\"end_turn\",\"content\":[{\"type\":\"text\",\"text\":\"done\"}]}}\n",
        )
        .unwrap();
        let told = 1_788_627_060_000; // 16:51
        assert_eq!(compacted_since(&p, told), Some(false), "nothing since but a reply");
        assert_eq!(
            compacted_since(&p, 1_788_626_000_000),
            None,
            "the window starts after the stamp"
        );
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        writeln!(f, "{{\"uuid\":\"s1\",\"type\":\"system\",\"subtype\":\"compact_boundary\",\"isSidechain\":true,\"timestamp\":\"2026-09-05T16:53:00.000Z\"}}").unwrap();
        assert_eq!(compacted_since(&p, told), Some(false), "a side chain's compaction");
        writeln!(f, "{{\"uuid\":\"s2\",\"type\":\"system\",\"subtype\":\"compact_boundary\",\"isSidechain\":false,\"timestamp\":\"2026-09-05T16:54:00.000Z\",\"compactMetadata\":{{\"trigger\":\"manual\"}}}}").unwrap();
        assert_eq!(compacted_since(&p, told), Some(true));
        assert_eq!(
            compacted_since(&p, 1_788_627_300_000),
            Some(false),
            "a compaction before the telling"
        );
        assert_eq!(compacted_since(Path::new("/nonexistent/x.jsonl"), 0), None);
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    #[test]
    fn last_event_stops_at_a_trailing_user_record() {
        // A user prompt after the previous turn's close: the turn is (maybe)
        // in flight — the older turn_duration must NOT win.
        let p = tmp("userlast");
        std::fs::write(
            &p,
            "{\"uuid\":\"u1\",\"type\":\"system\",\"subtype\":\"turn_duration\"}\n\
             {\"uuid\":\"u2\",\"type\":\"user\",\"message\":{\"content\":\"go again\"}}\n\
             {\"type\":\"atis-latch\"}\n",
        )
        .unwrap();
        assert_eq!(last_event(&p), Some(TailEvent::Other));
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    #[test]
    fn last_event_reads_a_trailing_tool_call_as_in_flight() {
        // The reload shape (T-265): the last record is the call, its result
        // is minutes away, and the latches after it say nothing.
        let p = tmp("toolcall");
        std::fs::write(
            &p,
            "{\"uuid\":\"u1\",\"type\":\"user\",\"message\":{\"content\":[{\"type\":\"tool_result\"}]}}\n\
             {\"uuid\":\"u2\",\"type\":\"assistant\",\"message\":{\"stop_reason\":\"tool_use\",\"content\":[{\"type\":\"tool_use\",\"name\":\"Bash\",\"input\":{\"command\":\"cargo ut\"}}]}}\n\
             {\"type\":\"mode\"}\n",
        )
        .unwrap();
        assert_eq!(last_event(&p), Some(TailEvent::ToolInFlight));
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    #[test]
    fn last_event_empty_or_missing_is_none() {
        assert_eq!(last_event(Path::new("/nonexistent/x.jsonl")), None);
        let p = tmp("empty");
        std::fs::write(&p, "").unwrap();
        assert_eq!(last_event(&p), None);
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    /// T-439: the pane probe's question. A tool with no result is in flight
    /// however long it runs; a reply or a returned tool is in flight while
    /// fresh; a prompt, a close and an abort never are.
    #[test]
    fn turn_in_flight_reads_the_tail() {
        let path = tmp("inflight");
        let quiet = 60_000;
        let at = |s: &str| mesimon_core::adopt::iso_ms(s).unwrap();
        let t0 = "2026-09-23T08:33:11.000Z";
        let write = |lines: &[serde_json::Value]| {
            let text: Vec<String> = lines.iter().map(|v| v.to_string()).collect();
            std::fs::write(&path, text.join("\n") + "\n").unwrap();
        };
        let prompt = serde_json::json!({"uuid":"p","type":"user","timestamp":t0,
            "message":{"role":"user","content":"do the thing"}});
        let call = serde_json::json!({"uuid":"c","type":"assistant","timestamp":t0,
            "message":{"stop_reason":"tool_use","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"cargo test"}}]}});
        let result = serde_json::json!({"uuid":"r","type":"user","timestamp":t0,
            "message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"ok"}]}});
        let attachment =
            serde_json::json!({"uuid":"a","type":"attachment","timestamp":t0,"attachment":{}});
        let text = serde_json::json!({"uuid":"x","type":"assistant","timestamp":t0,
            "message":{"stop_reason":null,"content":[{"type":"text","text":"Build is clean."}]}});
        let thinking = serde_json::json!({"uuid":"k","type":"assistant","timestamp":t0,
            "message":{"stop_reason":"tool_use","content":[{"type":"thinking","thinking":"hm"}]}});
        let close = serde_json::json!({"uuid":"d","type":"system","subtype":"turn_duration","timestamp":t0,"durationMs":5});
        let abort = serde_json::json!({"uuid":"e","type":"user","timestamp":t0,
            "message":{"role":"user","content":"[Request interrupted by user for tool use]"}});
        let latch = serde_json::json!({"type":"cost-state","timestamp":t0});

        // The recordless Esc: the prompt is the last word, however fresh.
        write(std::slice::from_ref(&prompt));
        assert!(!turn_in_flight(&path, at(t0) + 1_000, quiet));
        // A tool in flight, for as long as it runs — a trailing latch or
        // attachment does not hide it.
        write(&[prompt.clone(), call.clone()]);
        assert!(turn_in_flight(&path, at(t0) + 10 * 60_000, quiet));
        write(&[prompt.clone(), call.clone(), latch.clone(), attachment.clone()]);
        assert!(turn_in_flight(&path, at(t0) + 10 * 60_000, quiet));
        // The tool came back: the model owes a word, while that is fresh.
        write(&[prompt.clone(), call.clone(), result.clone(), attachment.clone()]);
        assert!(turn_in_flight(&path, at(t0) + quiet - 1, quiet));
        assert!(!turn_in_flight(&path, at(t0) + quiet, quiet));
        // A reply under way — text or a thinking block — same window.
        for reply in [text.clone(), thinking.clone()] {
            write(&[prompt.clone(), call.clone(), result.clone(), reply]);
            assert!(turn_in_flight(&path, at(t0) + quiet - 1, quiet));
            assert!(!turn_in_flight(&path, at(t0) + quiet, quiet));
        }
        // A finished turn and an Esc are not in flight, however fresh.
        write(&[prompt.clone(), call.clone(), result.clone(), text.clone(), close]);
        assert!(!turn_in_flight(&path, at(t0), quiet));
        write(&[prompt, call, abort]);
        assert!(!turn_in_flight(&path, at(t0), quiet));
        let _ = std::fs::remove_file(&path);
    }

    /// T-659: the error row the failed turn closed on, in the hook set's
    /// words; a retry's `system` row is skipped, and an error behind a newer
    /// prompt, or a turn whose error is not written yet, says nothing.
    #[test]
    fn a_failed_turns_error_row_is_its_class_and_message() {
        let path = tmp("api-error");
        let line = |v: serde_json::Value| format!("{v}\n");
        let prompt = serde_json::json!({"uuid":"p", "type":"user", "message":{"content":"say hi"}});
        let retry = serde_json::json!({"uuid":"r", "type":"system", "subtype":"api_error",
            "level":"error", "error":{"status":401, "formatted":"401 API key is invalid."},
            "retryAttempt":1, "maxRetries":10});
        std::fs::write(&path, line(prompt.clone()) + &line(retry.clone())).unwrap();
        assert!(api_error(&path).is_none(), "not flushed: the prompt is the last word");
        let failed = error_row(
            "authentication_failed",
            "Failed to authenticate. API Error: 401 API key is invalid.",
        );
        let latch = serde_json::json!({"type":"last-prompt", "lastPrompt":"say hi"});
        std::fs::write(&path, line(prompt.clone()) + &line(retry) + &line(failed) + &line(latch))
            .unwrap();
        let error = api_error(&path).unwrap();
        assert_eq!(error.class, "authentication_failed");
        assert_eq!(
            error.text.as_deref(),
            Some("Failed to authenticate. API Error: 401 API key is invalid.")
        );
        // The next prompt opens a turn the old error does not speak for.
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        write!(file, "{}", line(prompt)).unwrap();
        assert!(api_error(&path).is_none());
        // A reply that is not an error is the turn's last word.
        std::fs::write(
            &path,
            line(serde_json::json!({"uuid":"a", "type":"assistant",
            "message":{"stop_reason":"end_turn", "content":[{"type":"text","text":"hi"}]}})),
        )
        .unwrap();
        assert!(api_error(&path).is_none());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// T-957: the plan's own result, as Claude Code 2.1.310 wrote it when a
    /// plan was sent back with words (the board's transcript, 19:10:31,
    /// trimmed), is that call's end and no other's; the call's record names
    /// its tool and id, and a record calling only an ordinary tool is none.
    #[test]
    fn a_dialog_s_call_and_its_own_result_are_read_by_id() {
        let rejected = serde_json::json!({"parentUuid":"e313", "isSidechain":false,
            "type":"user", "message":{"role":"user", "content":[{"type":"tool_result",
                "content":"The user doesn't want to proceed with this tool use. The tool use was \
                    rejected (eg. if it was a file edit, the new_string was NOT written to the \
                    file). To tell you how to proceed, the user said: Name the file b.txt.",
                "is_error":true, "tool_use_id":"toolu_01R3iFiXyHgSp58LBwYrzMwP"}]},
            "uuid":"7196", "timestamp":"2026-10-24T16:10:31.528Z",
            "toolDenialKind":"user-rejected", "userFeedback":"Name the file b.txt.",
            "permissionDecision":{"decision":"reject", "source":"user_reject"}});
        assert!(carries_result_of(&rejected, "toolu_01R3iFiXyHgSp58LBwYrzMwP"));
        assert!(!carries_result_of(&rejected, "toolu_sibling"));
        let call = |name: &str| {
            serde_json::json!({"uuid":"c", "type":"assistant", "message":{"content":[
                {"type":"tool_use","id":"toolu_1","name":name,"input":{"plan":"# Plan"}}]}})
        };
        assert!(matches!(
            dialog_call(&call("ExitPlanMode")),
            Some((TailTool::ExitPlanMode, "toolu_1"))
        ));
        assert!(matches!(
            dialog_call(&call("AskUserQuestion")),
            Some((TailTool::AskUserQuestion, "toolu_1"))
        ));
        assert!(dialog_call(&call("Write")).is_none());
        // A tool's call is not its result.
        assert!(!carries_result_of(&call("ExitPlanMode"), "toolu_1"));
    }

    /// T-988: two questions in one message are two lines under one message
    /// id (2.1.310); a plan sent back and planned again is two messages; a
    /// call whose result is on the tail is closed.
    #[test]
    fn siblings_read_the_answered_call_s_message_and_the_results() {
        let path = tmp("siblings");
        let call = |message: &str, id: &str| {
            serde_json::json!({"uuid": id, "type": "assistant", "message": {"id": message,
                "content": [{"type": "tool_use", "id": id, "name": "AskUserQuestion",
                    "input": {"questions": []}}]}})
        };
        let result = |id: &str| {
            serde_json::json!({"uuid": format!("r-{id}"), "type": "user", "message": {"content":
                [{"type": "tool_result", "tool_use_id": id, "content": "x"}]}})
        };
        let mut f = std::fs::File::create(&path).unwrap();
        for v in [call("msg_1", "a"), call("msg_1", "b"), call("msg_1", "c"), result("a")] {
            writeln!(f, "{v}").unwrap();
        }
        for v in [call("msg_2", "d"), result("d"), call("msg_3", "e")] {
            writeln!(f, "{v}").unwrap();
        }
        let s = |open: &[&str], closed: &[&str]| Siblings {
            open: open.iter().map(|c| c.to_string()).collect(),
            closed: closed.iter().map(|c| c.to_string()).collect(),
        };
        assert_eq!(siblings(&path, "a", &["b", "c"]), Some(s(&["b", "c"], &[])));
        assert_eq!(siblings(&path, "b", &["a", "c"]), Some(s(&["c"], &["a"])), "a answered");
        assert_eq!(siblings(&path, "e", &["d"]), Some(s(&[], &["d"])), "an earlier message");
        assert_eq!(siblings(&path, "a", &["e"]), Some(s(&[], &["e"])), "a later message");
        assert_eq!(siblings(&path, "a", &["z"]), Some(s(&[], &[])), "not on the tail");
        assert_eq!(siblings(&path, "z", &["a"]), None, "the answered call not read");
        assert_eq!(siblings(&path.with_file_name("none.jsonl"), "a", &["b"]), None);
        let m1 = Some("msg_1".to_string());
        let seeded = |c: &str| (c.to_string(), m1.clone());
        assert_eq!(message_calls(&path, "b"), vec![seeded("a"), seeded("b"), seeded("c")]);
        assert_eq!(message_calls(&path, "e"), vec![("e".to_string(), Some("msg_3".into()))]);
        assert!(message_calls(&path, "z").is_empty(), "not on the tail");
    }
}
