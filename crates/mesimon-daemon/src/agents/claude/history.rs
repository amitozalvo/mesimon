//! Read-only Claude transcript previews. The bounded reverse scan preserves
//! assistant identity, current-prompt fallback, and post-reply tool activity.
//! "What the agent said" is `adopt::assistant_text`'s word: a text block, or
//! the progress note a Claude 5 model writes before a tool call (T-604).

use crate::agents::transcript::{read_bytes, seal, settle, whole_lines_at, SEAL_BYTES};
use crate::agents::{AgentActivity, AgentPreview, PreviewRead};
use mesimon_core::adopt::{
    assistant_text, classify_tail_record, is_compact_summary, is_interrupt, narration, peer_said,
    record_ms, tool_activity, tool_label, tool_step, user_prompt, user_said, user_text, Said,
};
use mesimon_core::mesophon::{RowKind, TranscriptRow};
use mesimon_core::step::StepKind;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Exact existing Claude recovery rule: a learned path only vouches for the
/// requested conversation if its filename matches; otherwise check each
/// project directory because a conversation can have moved with its cwd.
pub(super) fn missing(record: &mesimon_core::board::SessionRecord, projects: &Path) -> bool {
    let identity = record.claude_session_id.unwrap_or(record.id);
    let name = format!("{identity}.jsonl");
    if let Some(path) = &record.transcript_path {
        let path = Path::new(path);
        if path.file_name().and_then(|f| f.to_str()) == Some(name.as_str()) && path.is_file() {
            return false;
        }
    }
    locate(identity, projects).is_none()
}

/// Where `<identity>.jsonl` sits under Claude's projects root: the one road
/// to the file for a launch whose frames name no path (the native road,
/// T-657; T-669's "it left no transcript"), and the walk a wake takes for a
/// conversation that moved with its cwd. Claude Code homes the file under a
/// directory named for the process cwd — a slug it hashes past 200
/// characters — so the directory is never derived, only walked. Where two
/// directories hold the id (a cross-directory resume), the freshest is the
/// conversation, as the census keeps it. `None` before the file is written,
/// which is before the first prompt.
pub(super) fn locate(identity: uuid::Uuid, projects: &Path) -> Option<PathBuf> {
    let name = format!("{identity}.jsonl");
    let dirs = std::fs::read_dir(projects).ok()?;
    let mut found: Option<(PathBuf, SystemTime)> = None;
    for directory in dirs.flatten() {
        let path = directory.path().join(&name);
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        if !meta.is_file() {
            continue;
        }
        let written = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if found.as_ref().is_none_or(|(_, newest)| written > *newest) {
            found = Some((path, written));
        }
    }
    found.map(|(path, _)| path)
}

/// The first window a peek reads. The agent's last words sit ~16 KiB back at
/// p50 — but one `Read` of a big file, or a grep with a wide net, buries them
/// under a few hundred KiB of tool records, and the peek then went blank with
/// the message it wanted still in the file (measured over 120 local
/// transcripts: blank at 22% of record boundaries, 11% of them purely because
/// the reply had scrolled out of this window).
const TAIL_BYTES: u64 = 64 * 1024;
/// Read only when the first window holds no reply — same escalation, same
/// size, and for the same measured reason as the census's drawer preview.
const TAIL_BYTES_MAX: u64 = 256 * 1024;
/// The last rung, for a first read only: a turn of private thinking and big
/// tool results put the agent's last words ~300 KiB back on T-754 within
/// eight minutes, and below that rung the peek read the `last-prompt` latch
/// — the turn's prompt — as what the agent was on (T-755). Every read after
/// the first scans only what was appended (`preview_after`), so this cost is
/// paid once per transcript, not once a second.
const TAIL_BYTES_DEEP: u64 = 4 * 1024 * 1024;

pub(super) fn latest_preview(path: &Path) -> Option<AgentPreview> {
    preview_after(path, None).map(|read| read.preview)
}

/// The preview of `path`, read from where `prior` stood: only the bytes
/// appended since, carrying `prior`'s words forward when those bytes hold
/// none. The words a walk stops at are the newest in the file, and nothing
/// between them and `prior`'s end said anything, so appended tool traffic
/// cannot push them out of reach the way a fixed window does (T-755). A file
/// that shrank, or a `prior` with no mark, is read from its end afresh.
pub(super) fn preview_after(path: &Path, prior: Option<&PreviewRead>) -> Option<PreviewRead> {
    let len = std::fs::metadata(path).ok()?.len();
    if let Some((prior, mark)) =
        prior.and_then(|p| Some((p, p.settled?))).filter(|(_, m)| m.at <= len)
    {
        let from = mark.at.saturating_sub(SEAL_BYTES);
        let buf = read_bytes(path, from, len)?;
        let (sealed, appended) = buf.split_at((mark.at - from) as usize);
        if seal(sealed) == mark.seal {
            let (text, whole, skipped) = whole_lines_at(appended, false);
            let tail = walk(&text, skipped.map(|s| mark.at + s));
            let preview = if tail.assistant.is_some() || tail.prompt.is_some() {
                tail.preview()
            } else {
                let ours = tail.activity.is_some();
                AgentPreview {
                    step: if ours { tail.step } else { prior.preview.step },
                    // The step carried from the last read keeps its row only
                    // while nothing appended says its call came back or the
                    // turn moved past it (T-1904).
                    activity_row: if ours {
                        tail.activity_row.clone()
                    } else {
                        prior.preview.activity_row.clone().filter(|r| !tail.returned(&r.call))
                    },
                    activity: tail.activity.or_else(|| prior.preview.activity.clone()),
                    ..prior.preview.clone()
                }
            };
            let at = mark.at + whole;
            return Some(PreviewRead { preview, settled: Some(settle(&buf, from, at)) });
        }
    }
    let mut read = None;
    for window in [TAIL_BYTES, TAIL_BYTES_MAX, TAIL_BYTES_DEEP] {
        let start = len.saturating_sub(window);
        let buf = read_bytes(path, start, len)?;
        let (text, whole, skipped) = whole_lines_at(&buf, start > 0);
        // The deep walk repeats the shallow one from EOF, so it re-finds the
        // same newest tool call and simply reaches further back.
        let tail = walk(&text, skipped.map(|s| start + s));
        // The deep read is for a walk that ran out of window, not for one that
        // stopped where it meant to: the tool call and the `last-prompt` latch
        // both ride near EOF by construction.
        let done = tail.assistant.is_some() || tail.prompt.is_some() || start == 0;
        let at = start + whole;
        read =
            Some(PreviewRead { preview: tail.preview(), settled: Some(settle(&buf, start, at)) });
        if done {
            break;
        }
    }
    read
}

#[derive(Default)]
struct Tail {
    assistant: Option<String>,
    /// The record `assistant` came from, hashed (see `AgentPreview::reply_key`).
    assistant_key: Option<u64>,
    /// The user's newest message, when it is newer than any reply.
    prompt: Option<String>,
    /// When the record `assistant` or `prompt` came from was written, by
    /// its own `timestamp` (T-1111): the date a sentence heard live is
    /// measured against. A latch has none.
    said_ms: Option<u64>,
    /// The `last-prompt` latch — a turn stale, so only ever a last resort.
    latch_prompt: Option<String>,
    activity: Option<AgentActivity>,
    /// The kind of `activity`'s call (T-1467).
    step: Option<StepKind>,
    /// The row `activity`'s call is (T-1904), while that call is in flight.
    activity_row: Option<crate::agents::RecordRow>,
    /// The calls whose results came after `activity`'s record (or after
    /// everything, where there is none), and whether a turn's end, an abort
    /// or a compaction did: past either, no call before them is known to run.
    answered: std::collections::HashSet<String>,
    settled: bool,
}

impl Tail {
    /// Whether `call` is not known to be in flight by what this walk read.
    fn returned(&self, call: &str) -> bool {
        self.settled || call.is_empty() || self.answered.contains(call)
    }

    fn preview(self) -> AgentPreview {
        let words = self.prompt.or(self.latch_prompt);
        AgentPreview {
            text: match self.assistant {
                Some(reply) => Some(reply),
                // The user's own words, marked as theirs (census parity).
                None => words.map(|p| format!("> {p}")),
            },
            activity: self.activity,
            reply_key: self.assistant_key,
            said_ms: self.said_ms,
            step: self.step,
            thought: false,
            activity_row: self.activity_row,
        }
    }
}

/// Reverse-walk `text`'s records; the first hit of each kind is the latest
/// write, so an assistant reply ends the walk immediately. `base` is the
/// file offset `text` begins at, where its bytes are the file's: the step's
/// record is then named by its row (T-1904).
fn walk(text: &str, base: Option<u64>) -> Tail {
    let mut tail = Tail::default();
    let mut lines = Vec::new();
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        lines.push((offset, line.trim_end_matches('\n').trim_end_matches('\r')));
        offset += line.len();
    }
    for (offset, line) in lines.into_iter().rev() {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        if v.get("uuid").is_none() {
            // Uuid-less records are latches (09 §4.2); `last-prompt` is the
            // only one a peek has any use for.
            if tail.latch_prompt.is_none()
                && v.get("type").and_then(serde_json::Value::as_str) == Some("last-prompt")
            {
                tail.latch_prompt =
                    v.get("lastPrompt").and_then(serde_json::Value::as_str).map(str::to_string);
            }
            continue;
        }
        // Order matters: one record can hold both the words and the call
        // that followed them ("now let me check X" + the tool_use), and the
        // call is the later of the two.
        if tail.activity.is_none() {
            // Newer than any call found yet: its results and its turn's end
            // (the in-flight rule `tail::sample` reads, T-1904).
            note_returns(&mut tail, &v);
            tail.activity = tool_activity(&v).map(AgentActivity::Tool);
            tail.step = tool_step(&v);
            tail.activity_row = base
                .and_then(|b| call_row(b + offset as u64, &v))
                .filter(|r| !tail.returned(&r.call));
        }
        // A message from the user ends the walk. Whatever the agent said
        // below it answers an older question — showing that reply next to a
        // live spinner is the lie this peek is trying not to tell — and the
        // prompt itself is what the agent is on. Nothing newer than the
        // message means nothing has happened yet: it is thinking.
        if let Some(p) = user_prompt(&v) {
            tail.prompt = Some(p);
            tail.said_ms = record_ms(&v);
            tail.activity.get_or_insert(AgentActivity::Thinking);
            return tail;
        }
        // `adopt::assistant_text`, never `classify_tail_record`: the classifier
        // answers what STATE a record puts the session in, and the record that
        // closes a turn — `stop_reason: end_turn`, which is exactly where the
        // agent's last words live — answers `TurnComplete` there. Reading the
        // words out of the classifier meant every idle session's peek walked
        // straight past the reply to the prompt above it and showed the user
        // their own words back (T-350). Mid-turn, the newest words are as
        // often a progress note as a text block (T-604): `assistant_text`
        // reads both, and the walk still stops at the first it meets.
        if let Some(text) = assistant_text(&v) {
            tail.assistant = Some(text.to_string());
            tail.assistant_key = v.get("uuid").and_then(serde_json::Value::as_str).map(record_key);
            tail.said_ms = record_ms(&v);
            return tail;
        }
    }
    tail
}

/// The row of the call `tool_activity` names in the record at `at` (T-1904):
/// the record's first call row, whose words are the step's, with the call's
/// id. `None` for a call with no row (a subagent's record, a label that says
/// nothing) or no id.
fn call_row(at: u64, v: &Value) -> Option<crate::agents::RecordRow> {
    let step = mesimon_core::mesophon::step_line(&tool_activity(v)?)?;
    let call = v
        .get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_array)?
        .iter()
        .find(|b| b.get("type").and_then(Value::as_str) == Some("tool_use"))?
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())?
        .to_string();
    let rows = rows(at, v);
    let n = rows.iter().position(|r| r.kind == RowKind::Tool)?;
    let n = u32::try_from(n).ok()?;
    (rows[n as usize].text == step).then_some(crate::agents::RecordRow { at, n, call })
}

/// A record newer than the step's call: the results it carries, and whether
/// it ends a turn, aborts one or compacts the conversation (T-1904), as
/// `tail::sample` reads a call in flight.
fn note_returns(tail: &mut Tail, v: &Value) {
    use mesimon_core::adopt::TailEvent;
    if v.get("subtype").and_then(Value::as_str) == Some("compact_boundary")
        || is_compact_summary(v)
        || matches!(classify_tail_record(v), TailEvent::TurnComplete | TailEvent::Aborted)
    {
        tail.settled = true;
    }
    if v.get("type").and_then(Value::as_str) != Some("user") {
        return;
    }
    let blocks = v.get("message").and_then(|m| m.get("content")).and_then(Value::as_array);
    for b in blocks.into_iter().flatten() {
        if b.get("type").and_then(Value::as_str) == Some("tool_result") {
            tail.answered.extend(b.get("tool_use_id").and_then(Value::as_str).map(str::to_string));
        }
    }
}

/// What one record shows on a phone's transcript (T-626): the person's
/// words, the agent's (a text block or a progress note, as the peek reads
/// them), one line per tool call, and what happened to the conversation.
/// Tool results, latches, attachments, injected context and a subagent's
/// records are not rows.
pub(in crate::agents) fn rows(at: u64, v: &Value) -> Vec<TranscriptRow> {
    let ms = record_ms(v);
    let row = |kind, text: &str| TranscriptRow::new(at, kind, text, ms);
    if v.get("uuid").is_none() || v.get("isSidechain").and_then(Value::as_bool) == Some(true) {
        return Vec::new();
    }
    match v.get("type").and_then(Value::as_str) {
        Some("user") if is_interrupt(v) => {
            row(RowKind::Notice, "interrupted").into_iter().collect()
        }
        // The summary a compaction opens the new context with is the
        // harness's words; the boundary record above it is the row.
        Some("user") if is_compact_summary(v) => Vec::new(),
        Some("user") => {
            // `user_prompt` reads a command as typed; the row's kind needs
            // to know a command from words, so this reads the record's text
            // the same way one step earlier. A command's output is no row.
            let Some(words) = user_text(v) else { return Vec::new() };
            match user_said(words) {
                Some(Said::Command(command)) => {
                    let said = if command == "/clear" { "conversation cleared" } else { &command };
                    row(RowKind::Notice, said).into_iter().collect()
                }
                Some(Said::Shell(shell)) => {
                    row(RowKind::Prompt, &format!("! {shell}")).into_iter().collect()
                }
                Some(Said::Words(words)) => row(RowKind::Prompt, &words).into_iter().collect(),
                // A teammate's message (T-1383): who sent it, not its words.
                Some(Said::Peer(said)) => row(RowKind::Notice, &said).into_iter().collect(),
                None => Vec::new(),
            }
        }
        Some("assistant") => {
            let Some(blocks) =
                v.get("message").and_then(|m| m.get("content")).and_then(Value::as_array)
            else {
                return Vec::new();
            };
            let mut out = Vec::new();
            for b in blocks {
                match b.get("type").and_then(Value::as_str) {
                    Some("text") => out.extend(
                        b.get("text").and_then(Value::as_str).and_then(|t| row(RowKind::Reply, t)),
                    ),
                    Some("thinking") => {
                        out.extend(narration(b).and_then(|t| row(RowKind::Reply, t)))
                    }
                    Some("tool_use") => {
                        let name = b.get("name").and_then(Value::as_str).unwrap_or_default();
                        let reason =
                            b.get("input").and_then(|i| i.get("reason")).and_then(Value::as_str);
                        match reason.filter(|_| mesimon_core::mesophon::is_raise_hand(name)) {
                            Some(reason) => {
                                out.extend(TranscriptRow::hand(at, &tool_label(b), reason, ms))
                            }
                            None => out.extend(TranscriptRow::tool(at, &tool_label(b), ms)),
                        }
                    }
                    _ => {}
                }
            }
            out
        }
        Some("system") if v.get("subtype").and_then(Value::as_str) == Some("compact_boundary") => {
            row(RowKind::Notice, "conversation compacted").into_iter().collect()
        }
        // A subagent's or teammate's message into the session (T-1383) is
        // queued the same way, its words the agent's to read: the row says
        // it came, as the crown's acts do, and not what it said.
        Some("attachment") if peer_message(v).is_some() => {
            peer_message(v).and_then(|said| row(RowKind::Notice, &said)).into_iter().collect()
        }
        // Words sent while the agent works (Claude Code 2.1.319, T-1156):
        // no `user` record, an `attachment` of the queued command, its
        // prompt the person's as typed.
        Some("attachment") => queued_prompt(v)
            .and_then(|words| match user_said(words) {
                Some(Said::Words(words)) => row(RowKind::Prompt, &words),
                Some(Said::Command(command)) => row(RowKind::Notice, &command),
                Some(Said::Shell(shell)) => row(RowKind::Prompt, &format!("! {shell}")),
                Some(Said::Peer(said)) => row(RowKind::Notice, &said),
                None => None,
            })
            .into_iter()
            .collect(),
        _ => Vec::new(),
    }
}

/// The prompt a mid-turn message was queued with: the attachment record
/// `{"type":"attachment","attachment":{"type":"queued_command","prompt":…}}`
/// is the only record of it (2.1.319; the API turn carries it inside a
/// tool result's message).
fn queued_prompt(v: &Value) -> Option<&str> {
    let a = v.get("attachment")?;
    (a.get("type").and_then(Value::as_str) == Some("queued_command"))
        .then(|| a.get("prompt").and_then(Value::as_str))
        .flatten()
        .filter(|p| !p.trim().is_empty())
}

/// The sentence for a subagent's message into this session (T-1383): a
/// hand-back or a `SendMessage`, which Claude Code queues as a command whose
/// `origin.kind` is `peer` and whose prompt is `<agent-message from="…">`
/// (66 of 66 in the local corpus, 2.1.295–2.1.329; the `user` copy beside
/// it is `isMeta`). The name is the queued command's, the frame's `from`
/// being an id. `None` for any other record.
fn peer_message(v: &Value) -> Option<String> {
    let a = v.get("attachment")?;
    if a.get("type").and_then(Value::as_str) != Some("queued_command") {
        return None;
    }
    let origin = a.get("origin");
    let peer = origin.and_then(|o| o.get("kind")).and_then(Value::as_str) == Some("peer");
    let name = origin.and_then(|o| o.get("name")).and_then(Value::as_str).filter(|_| peer);
    let prompt = a.get("prompt").and_then(Value::as_str).unwrap_or_default();
    // A peer's words in a frame not seen yet still name their sender.
    peer_said(prompt, name).or_else(|| peer.then(|| peer_said("<agent-message>", name)).flatten())
}

/// A record's identity as a number the board can compare and keep.
fn record_key(uuid: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    uuid.hash(&mut hash);
    hash.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;

    fn tmp(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("msmn-claude-preview-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("t.jsonl")
    }

    fn reply(uuid: &str, text: &str) -> String {
        format!(
            "{{\"uuid\":\"{uuid}\",\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"{text}\"}}]}}}}\n"
        )
    }

    /// Tool traffic as it really arrives: a call, then a result big enough to
    /// push what came before it out of a window.
    fn tool_noise(kb: usize) -> String {
        let mut s = String::new();
        s.push_str(
            "{\"uuid\":\"t0\",\"type\":\"assistant\",\"message\":{\"content\":[\
             {\"type\":\"tool_use\",\"name\":\"Bash\",\"input\":{\"command\":\"grep -r x\",\"description\":\"Count the lines\"}}]}}\n",
        );
        for i in 0..kb {
            s.push_str(&format!(
                "{{\"uuid\":\"r{i}\",\"type\":\"user\",\"message\":{{\"content\":[{{\"type\":\"tool_result\",\"content\":\"{}\"}}]}}}}\n",
                "x".repeat(1000)
            ));
        }
        s
    }

    #[test]
    fn finds_assistant_text_buried_under_latches() {
        let p = tmp("buried");
        std::fs::write(
            &p,
            format!(
                "{}{}{}{}",
                reply("u1", "old reply"),
                reply("u2", "latest reply"),
                "{\"uuid\":\"u3\",\"type\":\"system\",\"subtype\":\"turn_duration\"}\n",
                "{\"type\":\"latch\"}\nnot json\n"
            ),
        )
        .unwrap();
        let pk = latest_preview(&p).expect("peek");
        assert_eq!(pk.text.as_deref(), Some("latest reply"));
        assert_eq!(pk.activity, None, "the agent spoke last: no step to show");
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    /// The shape every finished turn ends in (Claude Code 2.1.26x): the closing
    /// assistant record carries `stop_reason: end_turn`, then the stop-hook
    /// summary, then the latches. T-350: `classify_tail_record` reads that
    /// record as `TurnComplete` — correct for the state machine, fatal here —
    /// so the peek walked past the reply and showed the user their own prompt.
    /// No fixture above carries a `stop_reason`, which is how it shipped.
    #[test]
    fn the_closing_reply_of_a_finished_turn_is_the_preview() {
        let p = tmp("endturn");
        std::fs::write(
            &p,
            format!(
                "{}{}{}{}",
                "{\"uuid\":\"p1\",\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"commit\"}}\n",
                "{\"uuid\":\"u1\",\"type\":\"assistant\",\"timestamp\":\"2026-09-11T11:39:00.203Z\",\"message\":{\"stop_reason\":\"end_turn\",\"content\":[{\"type\":\"text\",\"text\":\"Committed as d5d114e.\"}]}}\n",
                "{\"uuid\":\"u2\",\"type\":\"system\",\"subtype\":\"stop_hook_summary\",\"timestamp\":\"2026-09-11T11:39:00.500Z\"}\n",
                "{\"type\":\"last-prompt\",\"lastPrompt\":\"commit\"}\n{\"type\":\"mode\"}\n",
            ),
        )
        .unwrap();
        let pk = latest_preview(&p).expect("peek");
        assert_eq!(pk.text.as_deref(), Some("Committed as d5d114e."));
        assert!(pk.reply_key.is_some(), "a closing reply is a reply, and has a key");
        assert_eq!(pk.activity, None);
        // The reply's own date rides along (T-1111): what live words are dated against.
        assert_eq!(pk.said_ms, mesimon_core::adopt::iso_ms("2026-09-11T11:39:00.203Z"));
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    /// T-1103: a `!` command lands as `<bash-input>` and its output as
    /// `<bash-stdout>`, both `user` records with no flag. The card read
    /// `> <bash-input> sleep 30</bash-input>`; it reads `> ! sleep 30`, as the
    /// `last-prompt` latch spells it, and the output record is nobody's words.
    #[test]
    fn a_bash_command_previews_as_typed() {
        let p = tmp("bashinput");
        std::fs::write(
            &p,
            format!(
                "{}{}{}",
                "{\"uuid\":\"u1\",\"type\":\"assistant\",\"message\":{\"stop_reason\":\"end_turn\",\"content\":[{\"type\":\"text\",\"text\":\"Done.\"}]}}\n",
                "{\"uuid\":\"b1\",\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"<bash-input>sleep 30</bash-input>\"}}\n",
                "{\"uuid\":\"b2\",\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"<bash-stdout></bash-stdout><bash-stderr></bash-stderr>\"}}\n",
            ),
        )
        .unwrap();
        let pk = latest_preview(&p).expect("peek");
        assert_eq!(pk.text.as_deref(), Some("> ! sleep 30"));
        assert_eq!(pk.activity, Some(AgentActivity::Thinking));
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    /// T-728: Claude Code 2.1.296 compacts an idle session before its prompt
    /// cache expires and writes the boundary, the summary as a plain `user`
    /// record and a notice under the turn that had ended. The card read the
    /// summary as the person's prompt, with the agent thinking under it.
    #[test]
    fn a_compaction_while_idle_keeps_the_closing_reply() {
        let p = tmp("idlecompact");
        std::fs::write(
            &p,
            format!(
                "{}{}{}{}{}",
                "{\"uuid\":\"u1\",\"type\":\"assistant\",\"message\":{\"stop_reason\":\"end_turn\",\"content\":[{\"type\":\"text\",\"text\":\"The board will wake me.\"}]}}\n",
                "{\"uuid\":\"b1\",\"type\":\"system\",\"subtype\":\"compact_boundary\",\"content\":\"Conversation compacted\",\"compactMetadata\":{\"trigger\":\"auto\"}}\n",
                "{\"uuid\":\"k1\",\"type\":\"user\",\"isCompactSummary\":true,\"message\":{\"role\":\"user\",\"content\":\"This session is being continued from a previous conversation\"}}\n",
                "{\"uuid\":\"a1\",\"type\":\"attachment\",\"attachment\":{\"type\":\"environment\"}}\n",
                "{\"uuid\":\"n1\",\"type\":\"system\",\"subtype\":\"informational\",\"content\":\"Compacted while idle, before the prompt cache expired\"}\n",
            ),
        )
        .unwrap();
        let pk = latest_preview(&p).expect("peek");
        assert_eq!(pk.text.as_deref(), Some("The board will wake me."));
        assert_eq!(pk.activity, None, "nobody spoke after the reply: no step to show");
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    #[test]
    fn missing_or_textless_transcript_is_none() {
        assert!(latest_preview(Path::new("/nonexistent/x.jsonl")).is_none());
        let p = tmp("textless");
        std::fs::write(&p, "{\"type\":\"latch\"}\n").unwrap();
        assert_eq!(latest_preview(&p).expect("peek").text, None);
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    /// T-1904: the step's record is named by its file offset, its place
    /// among the record's rows and its call's id, through a read that starts
    /// mid-file and one that reads only what was appended, with words of
    /// several bytes a character before it; and it is the row the transcript
    /// page draws. A call whose result came, or one past a turn's end, is not
    /// named, on a fresh read or an appended one; nor one without an id.
    #[test]
    fn the_step_names_the_row_it_was_read_from_while_its_call_runs() {
        let p = tmp("named");
        let call = |uuid: &str, id: &str, blocks: &str| {
            format!(
            "{{\"uuid\":\"{uuid}\",\"type\":\"assistant\",\"message\":{{\"content\":[{blocks}\
             {{\"type\":\"tool_use\",\"id\":\"{id}\",\"name\":\"Read\",\"input\":{{\"file_path\":\"/repo/{id}/ü.rs\"}}}}]}}}}\n")
        };
        let result = |uuid: &str, id: &str| {
            format!(
            "{{\"uuid\":\"{uuid}\",\"type\":\"user\",\"message\":{{\"content\":[{{\"type\":\"tool_result\",\"tool_use_id\":\"{id}\",\"content\":\"ok\"}}]}}}}\n")
        };
        // Another call's results, enough to push the call past the first window.
        let noise: String = (0..90).map(|i| format!(
            "{{\"uuid\":\"r{i}\",\"type\":\"user\",\"message\":{{\"content\":[{{\"type\":\"tool_result\",\"tool_use_id\":\"other\",\"content\":\"{}\"}}]}}}}\n",
            "x".repeat(1000))).collect();
        let lead = reply("u1", "déjà vu — the reply");
        let head = format!("{lead}{}{noise}", call("c0", "A", ""));
        std::fs::write(&p, &head).unwrap();
        let first = lead.len() as u64;
        let a = crate::agents::RecordRow { at: first, n: 0, call: "A".into() };
        assert_eq!(
            latest_preview(&p).unwrap().activity_row,
            Some(a.clone()),
            "found past the first window"
        );
        // A call after words in its record, appended: read from the mark.
        let read = preview_after(&p, None).unwrap();
        let b = call("c1", "B", "{\"type\":\"text\",\"text\":\"Then the next.\"},");
        std::fs::write(&p, format!("{head}{b}")).unwrap();
        let next = preview_after(&p, Some(&read)).unwrap();
        assert_eq!(next.preview.activity, Some(AgentActivity::Tool("Read ü.rs".into())));
        let named = next.preview.activity_row.clone().expect("named");
        assert_eq!(
            named,
            crate::agents::RecordRow { at: head.len() as u64, n: 1, call: "B".into() }
        );
        assert_eq!(
            latest_preview(&p).unwrap().activity_row,
            Some(named.clone()),
            "read afresh, the same"
        );
        // The page's row at those parts is the step.
        let page = crate::agents::transcript::page(&p, Default::default(), rows).unwrap();
        let row = page.rows.iter().filter(|r| r.at == named.at).nth(named.n as usize).unwrap();
        assert_eq!((row.kind, row.text.as_str()), (RowKind::Tool, "Read ü.rs"));
        // B came back while the turn runs on: the step stays B's words, its
        // row is no longer named; appended after a cached read, and afresh.
        std::fs::write(&p, format!("{head}{b}{}", result("r-b", "B"))).unwrap();
        let back = preview_after(&p, Some(&next)).unwrap();
        assert_eq!(back.preview.activity, Some(AgentActivity::Tool("Read ü.rs".into())));
        assert_eq!(back.preview.activity_row, None, "appended result");
        assert_eq!(latest_preview(&p).unwrap().activity_row, None, "fresh read");
        // Another call's result leaves it named; a turn's end does not.
        std::fs::write(&p, format!("{head}{b}{}", result("r-x", "X"))).unwrap();
        assert_eq!(
            latest_preview(&p).unwrap().activity_row,
            Some(named.clone()),
            "another call's result"
        );
        let done = "{\"uuid\":\"d\",\"type\":\"system\",\"subtype\":\"turn_duration\"}\n";
        std::fs::write(&p, format!("{head}{b}{done}")).unwrap();
        assert_eq!(latest_preview(&p).unwrap().activity_row, None, "past a turn's end");
        // A call with no id cannot be told in flight: not named.
        let bare = "{\"uuid\":\"c2\",\"type\":\"assistant\",\"message\":{\"content\":[\
             {\"type\":\"tool_use\",\"name\":\"Read\",\"input\":{\"file_path\":\"/repo/n.rs\"}}]}}\n";
        std::fs::write(&p, format!("{head}{bare}")).unwrap();
        assert_eq!(latest_preview(&p).unwrap().activity_row, None, "no id");
        // A subagent's call has no row: not named.
        let side = "{\"uuid\":\"s1\",\"isSidechain\":true,\"type\":\"assistant\",\"message\":{\"content\":[\
             {\"type\":\"tool_use\",\"id\":\"S\",\"name\":\"Read\",\"input\":{\"file_path\":\"/repo/s.rs\"}}]}}\n";
        std::fs::write(&p, format!("{head}{b}{side}")).unwrap();
        assert_eq!(latest_preview(&p).unwrap().activity_row, None);
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    #[test]
    fn a_reply_buried_under_tool_traffic_still_shows() {
        // The dogfood report (2026-08-31): a live session's card peeked blank
        // while the reply it wanted sat 88 KiB back, behind a tool run.
        let p = tmp("deep");
        std::fs::write(&p, format!("{}{}", reply("u1", "the reply"), tool_noise(80))).unwrap();
        let len = std::fs::metadata(&p).unwrap().len();
        assert!(
            walk(&whole_lines_at(&read_bytes(&p, len - TAIL_BYTES, len).unwrap(), true).0, None)
                .assistant
                .is_none(),
            "fixture must actually bury the reply past the first window"
        );
        let pk = latest_preview(&p).expect("peek");
        assert_eq!(pk.text.as_deref(), Some("the reply"));
        assert_eq!(pk.activity, Some(AgentActivity::Tool("Count the lines".into())));
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    /// T-754's card (T-755): after a progress note, six minutes of private
    /// thinking and tool output put the note ~300 KiB back, past every
    /// window, and the card read the `last-prompt` latch — the turn's
    /// prompt — as the agent's newest words. A read resumed from the last
    /// one reads only what was appended, so the note stays on the card until
    /// newer words land; a half-written record is read whole next time.
    #[test]
    fn the_last_words_outlive_any_amount_of_tool_traffic() {
        let p = tmp("carry");
        let latch = "{\"type\":\"last-prompt\",\"lastPrompt\":\"the prompt\"}\n";
        let prompt =
            "{\"uuid\":\"p0\",\"type\":\"user\",\"message\":{\"content\":\"the prompt\"}}\n";
        std::fs::write(&p, format!("{prompt}{}{latch}", reply("u1", "the note"))).unwrap();
        let mut read = preview_after(&p, None).expect("peek");
        assert_eq!(read.preview.text.as_deref(), Some("the note"));
        let append = |bytes: &str| {
            let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
            f.write_all(bytes.as_bytes()).unwrap();
        };
        for _ in 0..6 {
            append(&format!("{}{latch}", tool_noise(100)));
            read = preview_after(&p, Some(&read)).expect("peek");
            assert_eq!(read.preview.text.as_deref(), Some("the note"), "carried, never the latch");
            assert_eq!(read.preview.activity, Some(AgentActivity::Tool("Count the lines".into())));
        }
        let note_key = read.preview.reply_key;
        // The next words, caught mid-write: nothing new until the line is whole.
        let next = reply("u2", "the next note");
        let (head, rest) = next.split_at(next.len() / 2);
        append(head);
        read = preview_after(&p, Some(&read)).expect("peek");
        assert_eq!(read.preview.text.as_deref(), Some("the note"));
        append(rest);
        read = preview_after(&p, Some(&read)).expect("peek");
        assert_eq!(read.preview.text.as_deref(), Some("the next note"));
        assert_eq!(read.preview.activity, None, "the agent spoke last");
        assert_ne!(read.preview.reply_key, note_key);
        // A file read afresh — a new reader, or one that shrank — finds the
        // note however far back it sits, up to the deep rung.
        append(&tool_noise(400));
        assert_eq!(latest_preview(&p).expect("peek").text.as_deref(), Some("the next note"));
        std::fs::write(&p, reply("u3", "rewritten")).unwrap();
        read = preview_after(&p, Some(&read)).expect("peek");
        assert_eq!(read.preview.text.as_deref(), Some("rewritten"));
        // Rewritten longer, the old offset lands mid-record: the seal says so.
        std::fs::write(&p, reply("u4", "rewritten again, and longer than before")).unwrap();
        read = preview_after(&p, Some(&read)).expect("peek");
        assert_eq!(read.preview.text.as_deref(), Some("rewritten again, and longer than before"));
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    #[test]
    fn falls_back_to_the_users_own_words() {
        // A session that has only ever run tools has no reply to show; the
        // prompt it is working on is the honest stand-in (census parity).
        let p = tmp("prompt");
        std::fs::write(
            &p,
            format!(
                "{}{}",
                "{\"type\":\"last-prompt\",\"lastPrompt\":\"fix the peek\"}\n",
                tool_noise(2)
            ),
        )
        .unwrap();
        let pk = latest_preview(&p).expect("peek");
        assert_eq!(pk.text.as_deref(), Some("> fix the peek"));
        assert_eq!(pk.activity, Some(AgentActivity::Tool("Count the lines".into())));
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    #[test]
    fn a_message_from_the_user_makes_the_last_reply_stale() {
        // The dogfood case (2026-08-31): the agent is Running, but everything
        // it has said answers the PREVIOUS question. The card must not put a
        // live spinner next to a stale reply.
        let p = tmp("stale");
        std::fs::write(
            &p,
            format!(
                "{}{}",
                reply("u1", "old answer"),
                "{\"uuid\":\"u2\",\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"now do the other thing\"}}\n"
            ),
        )
        .unwrap();
        let pk = latest_preview(&p).expect("peek");
        assert_eq!(pk.text.as_deref(), Some("> now do the other thing"));
        assert_eq!(pk.activity, Some(AgentActivity::Thinking));

        // Once it reaches for a tool, the step replaces `thinking` — the
        // words stay the user's, because it still has not answered.
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        f.write_all(
            "{\"uuid\":\"u3\",\"type\":\"assistant\",\"message\":{\"content\":[\
             {\"type\":\"tool_use\",\"name\":\"Read\",\"input\":{\"file_path\":\"/a/card.rs\"}}]}}\n"
                .as_bytes(),
        )
        .unwrap();
        let pk = latest_preview(&p).expect("peek");
        assert_eq!(pk.text.as_deref(), Some("> now do the other thing"));
        assert_eq!(pk.activity, Some(AgentActivity::Tool("Read card.rs".into())));
        assert_eq!(pk.step, Some(StepKind::Read), "the call's kind rides with it (T-1467)");

        // And once it answers, the reply is current again.
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        f.write_all(reply("u4", "new answer").as_bytes()).unwrap();
        let pk = latest_preview(&p).expect("peek");
        assert_eq!(pk.text.as_deref(), Some("new answer"));
        assert_eq!(pk.activity, None);
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    /// A message sent while the agent works is an `attachment` record of
    /// the queued command, no `user` record (2.1.319): it is the person's
    /// row all the same, and the agent's reply after it is theirs to read.
    #[test]
    fn a_message_sent_mid_turn_is_the_persons_row() {
        let queued = serde_json::json!({
            "type": "attachment",
            "uuid": "d7ff888a-c129-44b0-a9ab-9edd07807dbc",
            "isSidechain": false,
            "timestamp": "2026-11-07T16:28:55.572Z",
            "attachment": {
                "type": "queued_command",
                "prompt": "also, is there a way to prevent the jump?",
                "commandMode": "prompt",
                "origin": {"kind": "human"}
            },
            "rendered": [{"content": "<system-reminder>\nThe user sent a new message while you were working:\nalso, is there a way to prevent the jump?\n</system-reminder>"}],
            "renderedRole": "system"
        });
        let got = rows(7, &queued);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].kind, RowKind::Prompt);
        assert_eq!(got[0].text, "also, is there a way to prevent the jump?");
        // A background task's wake, queued mid-turn (T-1172: the page read
        // it as the person's, tags and all), is the harness's.
        let wake = serde_json::json!({
            "type": "attachment",
            "uuid": "5d7a067e-8bcb-4bed-855f-2da0e4f34d53",
            "isSidechain": false,
            "timestamp": "2026-11-07T17:52:24.414Z",
            "attachment": {
                "type": "queued_command",
                "prompt": "<task-notification>\n<task-id>bo47y1ii2</task-id>\n<status>completed</status>\n<summary>Background command \"gate\" completed (exit code 0)</summary>\n</task-notification>",
                "commandMode": "task-notification",
                "origin": {"kind": "task-notification", "producer": "session-task"}
            }
        });
        assert!(rows(9, &wake).is_empty());
        // Another attachment is nobody's row.
        let other = serde_json::json!({
            "type": "attachment", "uuid": "x", "isSidechain": false,
            "attachment": {"type": "edited_text_file", "filename": "a.rs"}
        });
        assert!(rows(8, &other).is_empty());
    }

    /// T-1383: a subagent's hand-back, queued into the session as a
    /// command from a `peer`, was drawn as the person's prompt, its whole
    /// frame and report in the bubble. It is a quiet line naming who spoke.
    #[test]
    fn a_subagents_message_is_a_notice_without_its_words() {
        let queued = |origin: serde_json::Value, prompt: &str| {
            serde_json::json!({
                "type": "attachment",
                "uuid": "354f9df9-381d-45f2-81d8-8688c48d3fcb",
                "isSidechain": false,
                "timestamp": "2026-11-14T14:32:32.834Z",
                "attachment": {
                    "type": "queued_command",
                    "prompt": prompt,
                    "commandMode": "prompt",
                    "isMeta": true,
                    "origin": origin
                }
            })
        };
        let hand_back = "<agent-message from=\"aba04ec1a5572a690\">\n[Subagent hand-back] The text below is the final report of a subagent this session delegated to. The report follows:\n  Summary: centra.co.il has a Samsung display unit.\n</agent-message>";
        let peer = |name: &str| {
            serde_json::json!({"kind": "peer", "from": "aba04ec1a5572a690",
                "senderTaskId": "aba04ec1a5572a690", "name": name})
        };
        let got = rows(7, &queued(peer("web-fetch"), hand_back));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].kind, RowKind::Notice);
        assert_eq!(got[0].text, "subagent web-fetch reported back");
        assert_eq!(got[0].ms, Some(1_794_666_752_834), "the row keeps its time");
        // A named agent's message mid-run is not a hand-back.
        let mid =
            "<agent-message from=\"rev-tests\">\ntests-ci report, findings 1-8\n</agent-message>";
        assert_eq!(
            rows(7, &queued(peer("rev-tests"), mid))[0].text,
            "subagent rev-tests sent a message"
        );
        // With no origin, the frame alone says whose it is.
        let bare = rows(7, &queued(serde_json::Value::Null, hand_back));
        assert_eq!(
            (bare[0].kind, bare[0].text.as_str()),
            (RowKind::Notice, "a subagent reported back")
        );
        // A teammate's message is a plain `user` record (screenshot on the
        // ticket, 2026-11-21): a quiet line too.
        let teammate = serde_json::json!({
            "uuid": "u9", "type": "user", "isSidechain": false,
            "timestamp": "2026-11-21T21:27:27.400Z",
            "message": {"role": "user", "content": "Another Claude session sent a message:\n<teammate-message teammate_id=\"verify-ops\" color=\"cyan\">\n{\"type\":\"idle_notification\",\"from\":\"verify-ops\",\"result\":\"TODO now matches your expected order\"}\n</teammate-message>\n\nThis came from another Claude session"}
        });
        let got = rows(9, &teammate);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(
            (got[0].kind, got[0].text.as_str()),
            (RowKind::Notice, "teammate verify-ops finished")
        );
        // The person's queued words are still theirs.
        let human = rows(7, &queued(serde_json::json!({"kind": "human"}), "and the tests?"));
        assert_eq!((human[0].kind, human[0].text.as_str()), (RowKind::Prompt, "and the tests?"));
        // Another attachment is nobody's row.
        let other = serde_json::json!({
            "type": "attachment", "uuid": "x", "isSidechain": false,
            "attachment": {"type": "edited_text_file", "filename": "a.rs"}
        });
        assert!(rows(8, &other).is_empty());
    }

    #[test]
    fn tool_results_are_not_messages_from_the_user() {
        // 862 of every 940 `user` records are tool results; mistaking one for
        // a prompt would call every tool run "thinking".
        let p = tmp("toolresult");
        std::fs::write(&p, format!("{}{}", reply("u1", "the reply"), tool_noise(1))).unwrap();
        let pk = latest_preview(&p).expect("peek");
        assert_eq!(pk.text.as_deref(), Some("the reply"));
        assert_eq!(pk.activity, Some(AgentActivity::Tool("Count the lines".into())));
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    #[test]
    fn activity_is_the_step_that_came_after_the_words() {
        let p = tmp("activity");
        std::fs::write(
            &p,
            format!(
                "{}{}{}",
                reply("u1", "now the counts"),
                "{\"uuid\":\"u2\",\"type\":\"assistant\",\"message\":{\"content\":[\
                 {\"type\":\"tool_use\",\"name\":\"Read\",\"input\":{\"file_path\":\"/a/b/peek.rs\"}}]}}\n",
                "{\"uuid\":\"u3\",\"type\":\"user\",\"message\":{\"content\":[{\"type\":\"tool_result\",\"content\":\"ok\"}]}}\n"
            ),
        )
        .unwrap();
        let pk = latest_preview(&p).expect("peek");
        assert_eq!(pk.text.as_deref(), Some("now the counts"));
        assert_eq!(pk.activity, Some(AgentActivity::Tool("Read peek.rs".into())));
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    /// The reply's identity is the RECORD, not its words: the same sentence
    /// after a second prompt is a second reply, and the user's own prompt is
    /// no reply at all.
    #[test]
    fn reply_key_names_the_record_and_never_the_prompt() {
        let p = tmp("key");
        std::fs::write(&p, reply("u1", "Done.")).unwrap();
        let first = latest_preview(&p).unwrap();
        assert_eq!(first.text.as_deref(), Some("Done."));
        let k1 = first.reply_key.expect("an assistant record has a key");
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        writeln!(
            f,
            "{{\"uuid\":\"p1\",\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"and now?\"}}}}"
        )
        .unwrap();
        f.flush().unwrap();
        let asked = latest_preview(&p).unwrap();
        assert_eq!(asked.text.as_deref(), Some("> and now?"));
        assert_eq!(asked.reply_key, None, "a prompt is the user's, not a reply");
        write!(f, "{}", reply("u2", "Done.")).unwrap();
        f.flush().unwrap();
        let second = latest_preview(&p).unwrap();
        assert_eq!(second.text.as_deref(), Some("Done."));
        assert_ne!(second.reply_key, Some(k1), "same words, second record, second key");
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }
    #[test]
    fn recovery_requires_the_exact_conversation_and_finds_relocated_history() {
        use mesimon_core::board::{SessionKind, SessionRecord, SessionState};
        let stale = tmp("recovery-exact");
        let directory = stale.parent().unwrap();
        let mut record = SessionRecord::new(
            uuid::Uuid::from_u128(101),
            SessionKind::Claude,
            ulid::Ulid(1),
            vec![],
            "/repo".into(),
            SessionState::Sleeping,
        );
        std::fs::write(&stale, "old history").unwrap();
        record.transcript_path = Some(stale.display().to_string());
        let projects = directory.join("projects");
        assert!(
            missing(&record, &projects),
            "an existing path with another filename proves nothing"
        );
        let relocated = projects.join("different-cwd");
        std::fs::create_dir_all(&relocated).unwrap();
        std::fs::write(relocated.join(format!("{}.jsonl", record.id)), "owned fixture").unwrap();
        assert!(!missing(&record, &projects));
        record.claude_session_id = Some(uuid::Uuid::from_u128(102));
        assert!(
            missing(&record, &projects),
            "in-app resume selects a different exact conversation"
        );
        let exact = directory.join(format!("{}.jsonl", record.claude_session_id.unwrap()));
        std::fs::write(&exact, "owned fixture").unwrap();
        record.transcript_path = Some(exact.display().to_string());
        assert!(!missing(&record, &projects));
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// T-669 (the author's work Mac, a Team account: "no transcript on peak
    /// or ticket page"): a native launch's frames name no path, so the
    /// daemon walks the projects root for the id. Nothing before the file
    /// is written; the freshest of two, as the census reads it.
    #[test]
    fn a_transcript_is_located_by_id_under_the_projects_root_freshest_first() {
        let probe = tmp("locate");
        let projects = probe.parent().unwrap().join("projects");
        let id = uuid::Uuid::from_u128(669);
        assert_eq!(locate(id, &projects), None, "no projects root yet");
        std::fs::create_dir_all(projects.join("-work-a")).unwrap();
        std::fs::create_dir_all(projects.join("-work-b")).unwrap();
        assert_eq!(locate(id, &projects), None, "not written before the first prompt");
        let older = projects.join("-work-a").join(format!("{id}.jsonl"));
        std::fs::write(&older, "first home").unwrap();
        assert_eq!(locate(id, &projects).as_deref(), Some(older.as_path()));
        let newer = projects.join("-work-b").join(format!("{id}.jsonl"));
        std::fs::write(&newer, "moved with its cwd").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::open(&newer).unwrap().set_modified(later).unwrap();
        assert_eq!(locate(id, &projects).as_deref(), Some(newer.as_path()), "the freshest");
        let other = uuid::Uuid::from_u128(670);
        assert_eq!(locate(other, &projects), None, "another id is another conversation");
        std::fs::remove_dir_all(probe.parent().unwrap()).ok();
    }

    /// T-604 (the author: "transcript not showing latest … showing 1 before"):
    /// the records of T-601's session between two replies, Claude Code
    /// 2.1.288 on the mod road, one block per record. The pane printed the
    /// progress note at `n2` as prose; the walk read `thinking` as private
    /// and showed the text block before the tool run — one reply behind. The
    /// note is a `thinking` block whose signature's block kind is `narration`
    /// (`adopt::narration`); the prefix here is T-601's own.
    #[test]
    fn a_progress_update_before_a_tool_call_is_the_newest_words() {
        const NARRATION: &str = "CAQSqAYKEQgSGAI4AUIJbmFycmF0aW9uEgz6RfzbZ3WGlSWDhZgaDMPYsCHMosTFaCYSbyIw5iwbGg2IIGHyFn57q3rfGqRCddO0A0KzShOu2yD3Wgv4piiOp8iViofNNe3nQo3IKsQFZ5FDP5BFYQVq";
        const THINKING: &str = "CAQS3wcKEAgSGAI4AUIIdGhpbmtpbmcSDB8YT6rdRh3KJTjRCBoM8rfhnSQrS4xo2VnjIjBsRWkpUTlTCt34Y5LTY3S6oISt0dQYaNqT0JhKtJG1HNG+jGilr6Y19GRv6PC8VN4q/AZSXXadvsdJSprS54NXkquSYR2XI52WtTvAlJ1zRdHRspR2B4";
        let thought = |uuid: &str, words: &str, sig: &str| {
            format!(
                "{{\"uuid\":\"{uuid}\",\"type\":\"assistant\",\"message\":{{\"stop_reason\":\"tool_use\",\"content\":[\
                 {{\"type\":\"thinking\",\"thinking\":\"{words}\",\"signature\":\"{sig}\"}}]}}}}\n"
            )
        };
        let call = |uuid: &str, what: &str| {
            format!(
                "{{\"uuid\":\"{uuid}\",\"type\":\"assistant\",\"message\":{{\"stop_reason\":\"tool_use\",\"content\":[\
                 {{\"type\":\"tool_use\",\"name\":\"Bash\",\"input\":{{\"command\":\"cargo test\",\"description\":\"{what}\"}}}}]}}}}\n"
            )
        };
        let result = |uuid: &str| {
            format!(
                "{{\"uuid\":\"{uuid}\",\"type\":\"user\",\"toolUseResult\":{{}},\"message\":{{\"content\":[{{\"type\":\"tool_result\",\"content\":\"ok\"}}]}}}}\n"
            )
        };
        let latches =
            "{\"type\":\"last-prompt\",\"lastPrompt\":\"the prompt\"}\n{\"type\":\"mode\"}\n";
        let p = tmp("narration");
        std::fs::write(
            &p,
            format!(
                "{}{}{}{}{}{}{}{}{}",
                reply("a1", "Alone it passes, so it was a flake. Re-running the suite."),
                call("a2", "Rerun the bounded full suite"),
                result("r1"),
                latches,
                thought("n1", "All passed, but one e2e failed on the second pass.  ", THINKING),
                thought(
                    "n2",
                    "The first pass finished clean, but the second stopped on one test; rerunning it alone.  ",
                    NARRATION
                ),
                call("a3", "Rerun the e2e three times"),
                result("r2"),
                call("a4", "Run the whole pass without fail-fast"),
            ),
        )
        .unwrap();
        let before = latest_preview(&p).expect("peek");
        assert_eq!(
            before.text.as_deref(),
            Some("The first pass finished clean, but the second stopped on one test; rerunning it alone."),
            "the note, not the text block before the tool run, and not the private thought"
        );
        assert_eq!(
            before.activity,
            Some(AgentActivity::Tool("Run the whole pass without fail-fast".into()))
        );
        let note_key = before.reply_key.expect("a note is the agent's words, and has a key");

        // The turn's closing reply is newer than every note, and its own record.
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        f.write_all(format!("{}{}", result("r3"), reply("a5", "Mod pass: all green.")).as_bytes())
            .unwrap();
        let after = latest_preview(&p).expect("peek");
        assert_eq!(after.text.as_deref(), Some("Mod pass: all green."));
        assert_eq!(after.activity, None);
        assert_ne!(after.reply_key, Some(note_key));
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    /// A `raise_hand` call (T-1155) is its step and then its reason whole,
    /// as the agent's words of the same record, so the ask outlives the hand.
    #[test]
    fn a_raised_hand_keeps_its_reason_in_the_conversation() {
        let reason = format!("{} Which one?", "word ".repeat(60));
        let call = serde_json::json!({ "uuid": "h1", "type": "assistant", "message": {
            "content": [
                { "type": "tool_use", "name": "mcp__mesimon__raise_hand", "input": { "reason": reason } },
                { "type": "tool_use", "name": "Read", "input": { "file_path": "/r/a.rs", "reason": "no hand" } },
            ] } });
        let rows = rows(7, &call);
        let got: Vec<(RowKind, &str)> = rows.iter().map(|r| (r.kind, r.text.as_str())).collect();
        assert_eq!(
            got,
            [
                (RowKind::Tool, "mcp__mesimon__raise_hand"),
                (RowKind::Reply, reason.trim()),
                (RowKind::Tool, "Read a.rs"),
            ],
            "the reason whole, past a step's {} bytes",
            mesimon_core::mesophon::LINE_MAX_BYTES
        );
        assert!(mesimon_core::mesophon::is_hand_reason(&rows, 1));
        assert!(!mesimon_core::mesophon::is_hand_reason(&rows, 2));
    }

    /// T-626: a phone's transcript reads a session as its conversation —
    /// the person's words, the agent's (a progress note among them, never a
    /// private thought), one line per tool call, and what happened to the
    /// conversation — and nothing of the harness's.
    #[test]
    fn a_transcript_page_is_the_conversation() {
        const NARRATION: &str = "CAQSqAYKEQgSGAI4AUIJbmFycmF0aW9uEgz6RfzbZ3WGlSWDhZgaDMPYsCHMosTFaCYSbyIw5iwbGg2IIGHyFn57q3rfGqRCddO0A0KzShOu2yD3Wgv4piiOp8iViofNNe3nQo3IKsQFZ5FDP5BFYQVq";
        const THINKING: &str = "CAQS3wcKEAgSGAI4AUIIdGhpbmtpbmcSDB8YT6rdRh3KJTjRCBoM8rfhnSQrS4xo2VnjIjBsRWkpUTlTCt34Y5LTY3S6oISt0dQYaNqT0JhKtJG1HNG+jGilr6Y19GRv6PC8VN4q/AZSXXadvsdJSprS54NXkquSYR2XI52WtTvAlJ1zRdHRspR2B4";
        let user = |uuid: &str, extra: &str, content: &str| {
            format!(
                "{{\"uuid\":\"{uuid}\",\"type\":\"user\",\"timestamp\":\"2026-10-03T10:00:00.000Z\"{extra},\"message\":{{\"role\":\"user\",\"content\":{content}}}}}\n"
            )
        };
        let said = |uuid: &str, blocks: &str| {
            format!(
                "{{\"uuid\":\"{uuid}\",\"type\":\"assistant\",\"message\":{{\"content\":[{blocks}]}}}}\n"
            )
        };
        let text = |t: &str| format!("{{\"type\":\"text\",\"text\":\"{t}\"}}");
        let thought = |t: &str, sig: &str| {
            format!("{{\"type\":\"thinking\",\"thinking\":\"{t}  \",\"signature\":\"{sig}\"}}")
        };
        let tool = "{\"type\":\"tool_use\",\"name\":\"Read\",\"input\":{\"file_path\":\"/r/src/main.rs\"}}";
        let body = [
            user("u1", "", "\"fix the bug\\nin main\""),
            said("a1", &format!("{},{}", thought("private reasoning", THINKING), text("Looking."))),
            said("a2", &format!("{},{tool}", thought("Reading main first.", NARRATION))),
            user("r1", ",\"toolUseResult\":{}", "[{\"type\":\"tool_result\",\"content\":\"fn main\"}]"),
            "{\"type\":\"last-prompt\",\"lastPrompt\":\"fix\"}\n".into(),
            user("i1", "", "[{\"type\":\"text\",\"text\":\"[Request interrupted by user for tool use]\"}]"),
            user("m1", ",\"isMeta\":true", "\"<local-command-caveat>x</local-command-caveat>\""),
            user("c1", "", "\"<command-name>/effort</command-name><command-args>xhigh</command-args>\""),
            user("o1", "", "\"<local-command-stdout>Set effort</local-command-stdout>\""),
            user("t1", "", "\"<task-notification><task-id>x</task-id></task-notification>\""),
            user("s1", ",\"isSidechain\":true", "\"a subagent's brief\""),
            "{\"uuid\":\"b1\",\"type\":\"system\",\"subtype\":\"compact_boundary\",\"content\":\"Conversation compacted\"}\n".into(),
            user("k1", ",\"isCompactSummary\":true", "\"This session is being continued\""),
            user("x1", "", "\"<bash-input>ls</bash-input>\""),
            said("a3", &text("Fixed in **main.rs**.")),
        ]
        .concat();
        let p = tmp("page");
        std::fs::write(&p, &body).unwrap();
        let page = crate::agents::read_transcript(
            mesimon_core::board::SessionKind::Claude,
            &p,
            crate::agents::transcript::Ask::default(),
        )
        .expect("page");
        let rows: Vec<(RowKind, &str)> =
            page.rows.iter().map(|r| (r.kind, r.text.as_str())).collect();
        assert_eq!(
            rows,
            [
                (RowKind::Prompt, "fix the bug\nin main"),
                (RowKind::Reply, "Looking."),
                (RowKind::Reply, "Reading main first."),
                (RowKind::Tool, "Read main.rs"),
                (RowKind::Notice, "interrupted"),
                (RowKind::Notice, "/effort xhigh"),
                (RowKind::Notice, "conversation compacted"),
                (RowKind::Prompt, "! ls"),
                (RowKind::Reply, "Fixed in **main.rs**."),
            ]
        );
        assert_eq!(page.rows[0].ms, Some(1_791_021_600_000), "the record's own time");
        assert_eq!(page.rows[0].at, 0);
        assert_eq!(page.rows[2].at, page.rows[3].at, "one record, two rows");
        assert_eq!((page.from, page.end, page.next_before), (0, body.len() as u64, None));
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }
}
