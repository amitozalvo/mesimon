//! `mesimon mcp` — the stdio MCP server a mesimon-spawned Claude session talks
//! to (T-84).
//!
//! **This process is untrusted and holds no policy.** Claude spawns it, so it
//! runs inside the agent's own process tree; anything it decided could be
//! decided differently by an agent that simply ran the binary itself. Every
//! check — the command allowlist, the session binding, the tier, the move
//! guards — lives in the daemon, on the far side of `orch.sock`. What lives
//! here is translation: MCP in, one `Envelope` out, one `Response` back.
//!
//! Identity is the session uuid in argv, and there is no token. That is not an
//! oversight: `orch.sock` already accepts `Principal::Local` with the full
//! command set from any process running as this user, and a secret placed in
//! the tmux session environment is readable from every other pane on the
//! private server. The boundary mesimon actually has — and the one the hook
//! socket already committed to — is the 0700 runtime directory. What the
//! injected config *does* guarantee is the thing that was asked for: a session
//! mesimon did not spawn never receives these tools, because the config is
//! passed on argv and installed nowhere.
//!
//! On the mod road (T-577) no MCP server runs: the mod registers the same
//! tools with `$.tool.register` and serves each call from a `tool.call` hook
//! by running this binary once per call, `mesimon mcp --call <tool>` with the
//! arguments on stdin and the result on stdout, and lists them at the
//! session's start with `mesimon mcp --list`. The same translation, the same
//! daemon checks; only the transport is a process instead of a stdio server.
//!
//! One connection per call, deliberately. Tool calls happen at human scale, and
//! a fresh connect removes every stale-socket path on a daemon that gets
//! restarted many times a day during its own development.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;

use mesimon_core::board::AgentTools;
use mesimon_core::command::{
    AskRoad, AskWake, Command, Envelope, PeerAnswer, Response, StartPrompt,
};
use mesimon_core::mcp::{self, ToolCall, ToolSet};
use mesimon_core::Principal;
use serde_json::{json, Value};

/// Long enough that a writer thread busy with a provisioning burst still
/// answers, short enough that a wedged daemon does not hold the agent's turn.
const READ_TIMEOUT_SECS: u64 = 20;
const READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(READ_TIMEOUT_SECS);

/// How long `answer_agent`'s receipt is waited for (T-569, T-571): it comes
/// once the delivery settles, after the key walk (8 s for one question, up
/// to the daemon's 60 s `DIALOG_WALK_MAX` for a batch) and the 5 s hook
/// window, so this is that and a margin. `accept_plan`'s (T-582) waits
/// as long: at most the daemon's 30 s for a busy checkout and its 8 s for
/// the hook edge; a plan sent back (T-943), its walk's 8 s and the 30 s it
/// waits for the dialog to leave; a denial (T-2083), at most a second of
/// keys, the 8 s for the prompt to leave and the 25 s for the words.
const ANSWER_WAIT_SECS: u64 = 75;

pub fn run(args: &[String]) -> ! {
    // The column's tier at spawn (T-117): what this process LISTS. Absent —
    // an argv persisted before the flag existed — lists everything; the
    // daemon decides at every call, so listing more never grants more.
    let tools =
        val(args, "--tools").and_then(ToolSet::parse).unwrap_or(ToolSet::Tier(AgentTools::Full));
    // The mod's registration (T-577): what `$.tool.register` takes, no
    // daemon asked.
    if args.iter().any(|a| a == "--list") {
        let list = serde_json::to_string(&mcp::registered_for(tools)).unwrap_or_default();
        println!("{list}");
        std::process::exit(0);
    }
    let Some(sock) = val(args, "--sock").map(PathBuf::from) else {
        eprintln!("mesimon mcp: --sock is required");
        std::process::exit(2);
    };
    let Some(session) = val(args, "--session").and_then(|s| s.parse::<uuid::Uuid>().ok()) else {
        eprintln!("mesimon mcp: --session must be a uuid");
        std::process::exit(2);
    };
    // One call for the mod (T-577): the model's arguments on stdin, the
    // result as `tools/call` answers it on stdout.
    if let Some(name) = val(args, "--call") {
        let mut body = String::new();
        let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut body);
        let arguments: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        let mut params = json!({ "name": name, "arguments": arguments });
        if let Some(id) = val(args, "--tool-use-id") {
            params["_meta"] = json!({ "claudecode/toolUseId": id });
        }
        let result = tool_result(&params, &sock, session);
        let _ = writeln!(std::io::stdout(), "{result}");
        std::process::exit(0);
    }

    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in BufReader::new(stdin.lock()).lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Some(reply) = handle_line(&line, &sock, session, tools) else { continue };
        let Ok(s) = serde_json::to_string(&reply) else { continue };
        // stdout is the protocol. Nothing else may ever be written here —
        // diagnostics go to stderr, which Claude Code logs.
        if writeln!(out, "{s}").is_err() || out.flush().is_err() {
            break;
        }
    }
    std::process::exit(0)
}

/// One JSON-RPC message in, at most one out. `None` = a notification, which
/// takes no reply (answering one is a protocol error, not a courtesy).
fn handle_line(
    line: &str,
    sock: &std::path::Path,
    session: uuid::Uuid,
    tools: ToolSet,
) -> Option<Value> {
    let msg: Value = serde_json::from_str(line).ok()?;
    let method = msg.get("method").and_then(Value::as_str).unwrap_or_default();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    // No id means a notification — `notifications/initialized` arrives on
    // every startup, and answering one is a protocol error, not a courtesy.
    let id = msg.get("id").cloned()?;

    match method {
        "initialize" => {
            let client_protocol = params.get("protocolVersion").and_then(Value::as_str);
            Some(ok(id, mcp::initialize_result(client_protocol)))
        }
        "ping" => Some(ok(id, json!({}))),
        "tools/list" => Some(ok(id, json!({ "tools": mcp::tools_for(tools) }))),
        "tools/call" => Some(call_tool(id, &params, sock, session)),
        // Everything else, including the three that would otherwise become
        // injection surfaces: `skills/list` (registers SKILL.md bodies into
        // the system prompt and is invisible in tools/list), `server/discover`
        // (a 2026-07-28 probe mesimon does not implement, so refusing is
        // conformant; agy 1.5.9 sends it before `initialize` and takes this
        // error as its cue for the 2025-11-25 handshake, T-1232), and `resources/list` + `prompts/list`, which mesimon
        // declares no capability for.
        _ => Some(err(id, mcp::METHOD_NOT_FOUND, &format!("method not found: {method}"))),
    }
}

fn call_tool(id: Value, params: &Value, sock: &std::path::Path, session: uuid::Uuid) -> Value {
    ok(id, tool_result(params, sock, session))
}

/// One `tools/call`'s `result`: the shim's and the mod's (T-577) alike.
fn tool_result(params: &Value, sock: &std::path::Path, session: uuid::Uuid) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
    let args = params.get("arguments").cloned().unwrap_or(Value::Null);
    let call = match mcp::parse_tool_call(name, &args) {
        Ok(c) => c,
        Err(message) => return tool_error(&message),
    };
    // The client's own tool-use id, when the agent supplied no key of its own.
    // It is already on the wire in `_meta`, and it is stable across the retry
    // path that matters: a dropped connection after the move was persisted.
    let tool_use_id = params
        .get("_meta")
        .and_then(|m| m.get("claudecode/toolUseId"))
        .and_then(Value::as_str)
        .map(str::to_string);

    let with_rev = matches!(call, ToolCall::ReadNote { with_rev: true, .. });
    let command = match call {
        // T-1105: public text compiled into this binary, no board state, so
        // there is nothing for the daemon to decide and nothing to send it.
        ToolCall::Help { query } => return text(&mesimon_core::help::answer(&query)),
        // `get_ticket` with a key is its own command on the wire (T-411), so
        // a shim from before the crown still parses at the daemon.
        ToolCall::GetTicket { key: None, full, .. } => Command::AgentGetTicket { full },
        ToolCall::GetTicket { key: Some(key), plan, full } => {
            Command::AgentReadTicket { key, plan, full }
        }
        ToolCall::ListBoard => Command::AgentListBoard,
        ToolCall::MoveTicket { to_column, idempotency_key, key, before, seen } => {
            Command::AgentMoveTicket {
                to_column,
                idempotency_key: idempotency_key.or(tool_use_id),
                key,
                before,
                seen,
            }
        }
        ToolCall::ReadAttachment { attachment, key, offset, limit } => {
            Command::AgentReadAttachment { attachment, key, offset, limit }
        }
        ToolCall::ReadNote { note, key, .. } => Command::AgentReadNote { note, key },
        ToolCall::EditNote { note, rev, old_text, new_text, key } => {
            Command::AgentEditNote { note, rev, old_text, new_text, key }
        }
        ToolCall::WriteNoteGuarded { note, rev, text, key } => {
            Command::AgentWriteNoteGuarded { note, rev, text, key }
        }
        ToolCall::WriteNote { note, text, key } => Command::AgentWriteNote { note, text, key },
        ToolCall::RenameTicket { key, title, seen } => {
            Command::AgentRenameTicket { key, title, seen: Some(seen) }
        }
        ToolCall::SetWorkspace { key, workspace, seen } => {
            Command::AgentSetWorkspace { key, workspace, seen: Some(seen) }
        }
        ToolCall::ArchiveTicket { key, restore, seen } => {
            Command::AgentArchiveTicket { key, restore, seen: Some(seen) }
        }
        ToolCall::StartAgent { key, seen, plan, tier, workspace, expect_secs } => {
            Command::AgentStartTicket {
                key,
                seen: Some(seen),
                plan,
                tier,
                workspace: Some(workspace),
                expect_secs,
            }
        }
        ToolCall::SleepAgent { key, seen } => Command::AgentSleepTicket { key, seen: Some(seen) },
        ToolCall::Helper { key, helper, tier, seen, act } => {
            Command::AgentHelper { key, helper, tier, seen, act }
        }
        ToolCall::MergeTicket { key, seen } => Command::AgentMergeTicket { key, seen: Some(seen) },
        ToolCall::WatchTicket { key, unwatch, seen } => {
            Command::AgentWatchTicket { key, unwatch, seen: Some(seen) }
        }
        ToolCall::HoldTicket { key, hold, seen } => {
            Command::AgentHoldTicket { key, hold, seen: Some(seen) }
        }
        ToolCall::ProposeChange { reason, why, changes, seen, id } => {
            Command::AgentProposeChange { reason, why, changes, seen: Some(seen), id }
        }
        ToolCall::AskAgent { key, text, seen, plan, deliver, expect_secs } => {
            Command::AgentAskTicket { key, text, seen: Some(seen), plan, deliver, expect_secs }
        }
        ToolCall::SampleAgent { key } => Command::AgentSampleTicket { key },
        ToolCall::AskBoard { board, text } => Command::AgentAskBoard { board, text },
        ToolCall::AnswerAssistant { reply, text } => Command::AgentAnswerAssistant { reply, text },
        ToolCall::AnswerAgent { key, seen, request, index, text, answers } => {
            Command::AgentAnswerTicket { key, seen: Some(seen), request, index, text, answers }
        }
        // A change is a command of its own (T-943), so a daemon from before
        // it refuses the call rather than accept the plan.
        ToolCall::AcceptPlan { key, seen, request, change: None } => {
            Command::AgentAcceptPlan { key, seen: Some(seen), request }
        }
        ToolCall::AcceptPlan { key, seen, request, change: Some(text) } => {
            Command::AgentRevisePlan { key, seen: Some(seen), request, text }
        }
        ToolCall::DenyPermission { key, seen, request, text } => {
            Command::AgentDenyPermission { key, seen: Some(seen), request, text }
        }
        ToolCall::CreateTicket {
            title,
            column,
            description,
            tags,
            idempotency_key,
            tier,
            workspace,
        } => Command::AgentCreateTicket {
            title,
            column,
            description,
            tags,
            idempotency_key: idempotency_key.or(tool_use_id),
            tier,
            workspace,
        },
        ToolCall::TagTicket { name, group, remove, key } => {
            Command::AgentTagTicket { name, group, remove, key }
        }
        ToolCall::TypedHand { id, reason, mut edit } => {
            edit.operation.get_or_insert_with(uuid::Uuid::new_v4);
            if edit.detail.is_some() || edit.command.is_some() {
                Command::AgentHandDetail { id, reason, edit }
            } else {
                Command::AgentHand { id, reason, edit }
            }
        }
        ToolCall::WithdrawAsk { id, reason, revision, operation } => Command::AgentLowerHand {
            id,
            reason: Some(reason),
            revision: Some(revision),
            operation: Some(operation.unwrap_or_else(uuid::Uuid::new_v4)),
        },
        ToolCall::RaiseHand { reason } => {
            Command::AgentHand { reason, id: None, edit: Default::default() }
        }
        ToolCall::ReplaceHand { id, reason } => {
            Command::AgentHand { reason, id: Some(id), edit: Default::default() }
        }
        ToolCall::LowerHand { id } => {
            Command::AgentLowerHand { id, revision: None, reason: None, operation: None }
        }
    };
    let detailed = matches!(command, Command::AgentHandDetail { .. });
    let env = Envelope { principal: Principal::Agent { session }, command };
    match ask(sock, &env) {
        // A daemon from before T-1884 has no command for a hand with detail:
        // its envelope refuses the name, and nothing was raised.
        Ok(Response::Err { message })
            if detailed
                && message.starts_with("bad envelope")
                && message.contains("agent_hand_detail") =>
        {
            tool_error(OLDER_DAEMON_DETAIL)
        }
        // The line did not decode there, so nothing ran: a command, a value
        // or a field from after that daemon (T-1889).
        Ok(Response::Err { message }) if message.starts_with("bad envelope:") => {
            let build = mesimon_daemon::oneshot::daemon_build(sock, env.principal, READ_TIMEOUT);
            tool_error(&older_daemon(build.as_deref()))
        }
        Ok(Response::Note { text: body, meta }) if with_rev => {
            let rev = mesimon_core::board::note_revision(meta.rev, &body);
            text(&json!({ "text": body, "rev": rev }))
        }
        Ok(resp) => render(resp),
        Err(message) => tool_error(&message),
    }
}

/// What a start receipt's `prompt` means for the agent's next turn (T-920):
/// transient result data, so it may say what the crown does with it.
fn start_prompt_about(who: &str, helper: bool, prompt: StartPrompt, running: bool) -> String {
    let up = if running { "" } else { ", once its worktree is cut" };
    match prompt {
        StartPrompt::Brief if helper => format!(
            "{who} takes its own prompt, then this start's text, as its first prompt{up}; the \
             board wakes this session when that turn ends"
        ),
        StartPrompt::Sent => format!(
            "this start's text went to {who}: the turn that takes it wakes this session at its end"
        ),
        StartPrompt::Brief => format!(
            "{who} takes its ticket's title and description as its first prompt{up}; \
             the board wakes this session when that turn ends"
        ),
        StartPrompt::None => format!(
            "nothing was sent: {who}'s session is open again at its prompt box{up}, \
             and it stays idle, with no turn and no wake for this session, until words reach \
             it. For it to carry on, ask_agent sends them once (deliver idle waits for it to be \
             up), and the turn they start wakes this session at its end; start_agent again is \
             not needed"
        ),
        StartPrompt::Queued => format!(
            "an ask's words already wait for {who} and go once it is idle{up}: that turn \
             is its next, and the board wakes this session when it ends. No second ask or \
             start_agent is needed for it to go on"
        ),
        StartPrompt::HeldForPerson => format!(
            "an ask's words wait for {who} on its ticket's card for a person's send (^y): until a person sends \
             them, its agent stays idle at its prompt box and no turn starts. Work that waits on \
             that send is the person's step, raised with raise_hand on this session's ticket"
        ),
    }
}

/// `T-5's agent`, or the helper of it a receipt names (T-2036).
fn agent_named(key: &str, helper: Option<&str>) -> String {
    format!("{key}'s {}", helper.unwrap_or("agent"))
}

/// A daemon `Response` as the model sees it.
///
/// A refusal is a tool *result* with `isError`, never a JSON-RPC error: the
/// model is meant to read "that column does not exist" or "this would undo a
/// move you just made" and act on it, and a transport-level error would be
/// rendered as a malfunction instead of an answer.
/// What a raised ask's receipt says comes back (T-1606): the person's
/// question back arrives with the ask quoted, and is settled on the ask.
const HAND_FOLLOW_UP: &str = "A question back from the person arrives here with the ask quoted, \
and is settled by updating the ask (raise_hand with this id and the current revision) or \
withdrawing it (lower_hand).";

fn render(resp: Response) -> Value {
    match resp {
        Response::AgentSample { sample } => text(&sample),
        Response::AgentTicket { ticket } => text(&ticket),
        Response::AgentBoard { board } => text(&board),
        Response::AgentMoved { column, board_version, replayed, seen } => {
            let mut body =
                json!({ "column": column, "board_version": board_version, "replayed": replayed });
            // A keyed move (T-411) hands back the target's fresh stamp so the
            // next edit needs no second read; an own-ticket move carries none.
            put(&mut body, "seen", seen);
            text(&body)
        }
        // The workspace the ticket was filed with (T-583), so a crown that
        // will start it reads its own choice back, and its stamp (T-1072),
        // so the start needs no read; a worker's filing carries none.
        Response::AgentCreated { key, column, board_version, replayed, workspace, seen } => {
            let mut body = json!({
                "key": key, "column": column, "board_version": board_version, "replayed": replayed
            });
            if !workspace.is_empty() {
                body["workspace"] = json!(workspace);
            }
            put(&mut body, "seen", seen);
            text(&body)
        }
        Response::AgentTagged { tags, replaced, board_version, seen } => {
            let mut body =
                json!({ "tags": tags, "replaced": replaced, "board_version": board_version });
            put(&mut body, "seen", seen);
            text(&body)
        }
        // The words as the board KEPT them: scrubbed and capped, so a line
        // that came back short says so where the model can see it.
        Response::AgentRaised { reason, board_version } => {
            text(&json!({ "reason": reason, "board_version": board_version }))
        }
        // A hand for the person (phase 1): its id, the words as kept, what
        // happened, its age, this session's open count and how long it stays.
        Response::HandReceipt { receipt } => {
            let mut answer = json!(receipt);
            if receipt.route == "person"
                && matches!(
                    receipt.status.as_str(),
                    "opened" | "renewed" | "updated" | "already_open"
                )
            {
                answer["follow_up"] = json!(HAND_FOLLOW_UP);
            }
            text(&answer)
        }
        Response::AgentHandReceipt {
            id,
            reason,
            status,
            age_secs,
            open_count,
            stays,
            board_version,
        } => text(&json!({
            "id": id,
            "reason": reason,
            "status": status,
            "age_secs": age_secs,
            "open_count": open_count,
            "stays": stays,
            "board_version": board_version,
        })),
        Response::AgentHandWithdrawn { id, status, open_count } => {
            text(&json!({ "id": id, "status": status, "open_count": open_count }))
        }
        // The crown's start (T-412): which ticket, whether its pane runs now
        // or the start waits on the worktree cut, and the seats left. A word,
        // not a bool (T-466): every refusal is `isError`, so a `false` here
        // read as "no" when it meant "not yet".
        // `wakes` (T-537) says the board will tell the crown what became of
        // the start, so it arms no monitor of its own — which would hold the
        // wake — and how it picks a tier (T-584). `tier` names the one the
        // agent launched on; a daemon from before it sends none. `woken`
        // (T-583) is the crown's own parked agent back in its conversation,
        // and `workspace` where it runs. `prompt` (T-920) is the daemon's
        // word for what reaches the agent, and `prompt_about` says what it
        // means for the next turn: a crown read `woken` as the work going
        // on and ended its turn on a worker idle at its prompt box, where
        // nothing would start a turn or wake the crown.
        // `helper` (T-2036) is the ticket's helper the start is about: woken,
        // started, or `awake` where it was up and took the start's words.
        Response::AgentStarted {
            key,
            helper,
            session_started,
            budget_left,
            budget_about,
            tier,
            woken,
            workspace,
            prompt,
            seen,
        } => {
            let who = agent_named(&key, helper.as_deref());
            let is_helper = helper.is_some();
            let mut body = json!({
                "key": key,
                "status": match (session_started, woken) {
                    _ if helper.is_some() && prompt != Some(StartPrompt::Brief) && !woken => "awake",
                    (false, true) if helper.is_some() => "waking",
                    (false, _) => "waiting_for_worktree",
                    (true, true) => "woken",
                    (true, false) => "started",
                },
                "budget_left": budget_left,
                "wakes": mcp::CROWN_RULES_AT
            });
            put(&mut body, "helper", helper);
            put(&mut body, "budget_about", budget_about);
            if !tier.is_empty() {
                body["tier"] = json!(tier);
            }
            if !workspace.is_empty() {
                body["workspace"] = json!(workspace);
            }
            if let Some(prompt) = prompt {
                body["prompt"] = json!(prompt);
                body["prompt_about"] =
                    json!(start_prompt_about(&who, is_helper, prompt, session_started));
            }
            put(&mut body, "seen", seen);
            text(&body)
        }
        // The crown's merge (T-613): the branch landed, in the merge's own
        // words, and what became of the merged notice to the worker — a
        // word, never a bool (T-466). Every refusal is `Err`.
        Response::AgentMerged { key, detail, notice, seen } => {
            let mut body =
                json!({ "key": key, "outcome": "merged", "detail": detail, "notice": notice });
            put(&mut body, "seen", seen);
            text(&body)
        }
        // The crown's train hold (T-919): the state the ticket is in now, in
        // the words `get_ticket` reads — `held` and whose — whether this call
        // changed it, who merges the branch from here, and what the hold
        // does and does not do. Every refusal is `Err`.
        Response::AgentHeld { key, held, by, changed, merge, detail, seen } => {
            let mut body = json!({
                "key": key,
                "outcome": match (held, changed) {
                    (true, true) => "held",
                    (true, false) => "already_held",
                    (false, true) => "returned",
                    (false, false) => "not_held",
                },
                "changed": changed,
                "detail": detail,
            });
            if held {
                body["held"] = json!(by);
            }
            put(&mut body, "merge", merge);
            put(&mut body, "seen", seen);
            text(&body)
        }
        // The crown's proposed setup change (T-1573): the hand it rides on,
        // each change in the crown's own terms, and those already so. The
        // answer arrives on that hand; nothing is written before it.
        Response::AgentProposed { id, revision, status, changes, already, .. } => {
            let mut body = json!({
                "id": id,
                "revision": revision,
                "status": status,
                "changes": changes,
                "detail": "A hand on this ticket. Nothing is written unless the person approves; \
                           approved or rejected arrives as its answer.",
            });
            if !already.is_empty() {
                body["already"] = json!(already);
            }
            text(&body)
        }
        // The crown's ask (T-413): held on the card until a person sends it,
        // queued to go once
        // the agent is idle, or sent at once with `deliver` now (T-600) or
        // immediately (T-601). `road` names which; `held_because` says why a
        // send was held.
        // The crown's ask to another board (T-733): where the words went,
        // how they wait there, who reads them, and where the answer lands.
        Response::AgentAskedBoard { board, asked: PeerAnswer { road, crown, reply } } => {
            text(&json!({
                "board": board,
                "road": road.word(),
                "crown": crown,
                "reply": reply,
                "answer": format!(
                    "{board}'s crown answers with ask_board; its words arrive as this session's \
                     next prompt, in a running turn too, beginning with the board's name"
                ),
            }))
        }
        // The crown's answer to a connected assistant (T-2062): whose ask
        // it answered and how long the board keeps it for that assistant.
        Response::AgentAnsweredAssistant { assistant, kept_secs } => text(&json!({
            "assistant": assistant,
            "answered": true,
            "kept_secs": kept_secs,
            "answer": format!(
                "kept on this computer for {assistant} to read, and dropped after that time or \
                 when the person turns the switch off"
            ),
        })),
        Response::AgentBoardAskUnknown { board, reply, reason, detail } => text(&json!({
            "board": board,
            "outcome": "unknown",
            "reply": reply,
            "reason": reason,
            "detail": detail,
        })),
        // `wake` (T-880): words to a parked agent are its wake, said
        // outright, because a crown that read `queued` there took the agent
        // for still asleep and called start_agent after it.
        // `asked` (T-938): the ask's record as it stands after the send,
        // the same one get_ticket's `asked` reads, in place of the road the
        // daemon chose; a daemon from before it sends none, and the road
        // stands in.
        Response::AgentAsked {
            key,
            helper,
            replaced,
            seen,
            held_for_person,
            held_because,
            road,
            wake,
            asked,
            seat_before,
        } => {
            let mut body = json!({
                "key": key,
                "replaced": replaced,
                "held_for_person": held_for_person,
                "wakes": mcp::CROWN_RULES_AT
            });
            let who = agent_named(&key, helper.as_deref());
            put(&mut body, "helper", helper);
            put(&mut body, "seat_before", seat_before);
            match asked {
                Some(asked) => body["asked"] = json!(asked),
                None => body["road"] = json!(AskRoad::of(road, held_for_person).word()),
            }
            put(&mut body, "seen", seen);
            put(&mut body, "held_because", held_because);
            if let Some(wake) = wake {
                body["wake"] = json!(wake);
                body["wake_about"] = json!(match wake {
                    AskWake::Woken => format!(
                        "{who} was asleep, and these words woke it in its conversation: \
                         it is awake now, start_agent is not needed, and the turn that takes \
                         them wakes this session at its end"
                    ),
                    AskWake::WhenSent => format!(
                        "{who} is asleep, and these words wake it in its conversation \
                         when they are sent: start_agent is not needed for it"
                    ),
                });
            }
            text(&body)
        }
        // The crown's answer (T-569), once its delivery settled: `answered`
        // only on the dialog's own hook edge, `input_sent` for keys that went
        // in unconfirmed, `unknown` with its reason when none could. The
        // receipt repeats which questions stay a person's.
        Response::AgentAnswered { key, outcome, reason, answer, seen } => {
            let mut body = json!({
                "key": key,
                "outcome": outcome,
                "answer": answer,
                "persons_questions": mcp::PERSONS_QUESTIONS,
            });
            put(&mut body, "reason", reason);
            put(&mut body, "seen", seen);
            text(&body)
        }
        // The crown's plan accept (T-582), once its press settled:
        // `accepted` only on the plan's own hook edge, `input_sent` for an
        // Enter unconfirmed, `queued` while a busy checkout holds the press,
        // `unknown` with its reason when no Enter went. A plan sent back
        // (T-943) answers here too: `input_sent` once its Enter went and the
        // dialog left, `unknown` otherwise. The receipt repeats which plans
        // stay a person's.
        Response::AgentPlanAccepted { key, outcome, reason, seen } => {
            let mut body = json!({
                "key": key,
                "outcome": outcome,
                "persons_plans": mcp::PERSONS_PLANS,
            });
            put(&mut body, "reason", reason);
            put(&mut body, "seen", seen);
            text(&body)
        }

        // The crown's refusal of a permission (T-2083), once it settled. The
        // receipt repeats whose it is to allow one.
        Response::AgentPermissionDenied { key, outcome, reason, seen } => {
            let mut body = json!({
                "key": key,
                "outcome": outcome,
                "persons_permissions": mcp::PERSONS_PERMISSIONS,
            });
            put(&mut body, "reason", reason);
            put(&mut body, "seen", seen);
            text(&body)
        }

        // The body as the text block itself: markdown inside a JSON string is
        // a worse read, and the metadata already travels in `get_ticket`.
        Response::Note { text: body, .. } => {
            json!({ "content": [{ "type": "text", "text": body }], "isError": false })
        }
        Response::FileAttachment { name, mime_type, bytes, path, part } => text(
            &json!({ "name": name, "mime_type": mime_type, "bytes": bytes, "path": path, "part": part }),
        ),
        Response::Attachment { meta, data } => json!({
            "content": [{ "type": "image", "mimeType": meta.kind.file_type(), "data": data }],
            "isError": false
        }),
        Response::AgentTicketUpdated { key, seen, change } => {
            let mut body = json!(change);
            if let Some(fields) = body.as_object_mut() {
                fields.remove("kind");
            }
            body["key"] = json!(key);
            body["seen"] = json!(seen);
            text(&body)
        }
        Response::AgentNoteWritten { note, seen, rev } => {
            let mut body = json!({ "note": note, "deleted": note.is_none() });
            put(&mut body, "seen", seen);
            put(&mut body, "rev", rev);
            text(&body)
        }
        Response::NoteWritten { note } => {
            text(&json!({ "note": note.map(|n| n.to_string()), "deleted": note.is_none() }))
        }
        Response::Err { message } => tool_error(&message),
        // The crown's rules and its own ticket's note index inside the call's
        // `content[0]` JSON (T-930, T-1511): Codex code-mode `exec` wrappers
        // parse `content[0]` and drop `content[1]`, which lost post-compaction
        // refreshes once the daemon marked the reply written. `read_attachment`
        // and `read_note` defer delivery at the daemon. An older daemon
        // may wrap a refusal, which renders as the original error alone.
        Response::CrownRules { rules, notes, inner } => {
            // Reuse the existing wire wrapper so an older reader still sees
            // the pointer. Only a structured object gains the optional field.
            let pointer = rules == mcp::CROWN_RULES_AT;
            let is_note = matches!(&*inner, Response::Note { .. });
            let mut result = render(*inner);
            if result["isError"] == true {
                return result;
            }
            if !is_note {
                if let Some(body) = result["content"][0]["text"].as_str() {
                    if let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(body) {
                        let field = if pointer { "crown_rules_at" } else { "crown_rules" };
                        map.insert(field.into(), json!(rules));
                        if !notes.is_empty() {
                            map.insert("crown_notes".into(), json!(notes));
                        }
                        if let Ok(merged) = serde_json::to_string(&Value::Object(map)) {
                            result["content"][0]["text"] = Value::String(merged);
                            return result;
                        }
                    }
                }
            }
            if pointer {
                return result;
            }
            let extra_val = if notes.is_empty() {
                json!({ "crown_rules": rules })
            } else {
                json!({ "crown_rules": rules, "crown_notes": notes })
            };
            let extra = serde_json::to_string(&extra_val).unwrap_or_default();
            if let Some(existing) = result["content"][0]["text"].as_str().map(str::to_owned) {
                result["content"][0]["text"] =
                    Value::String(format!("{existing}\n\n{}\n{extra}", mcp::CROWN_RULES_HEAD));
            } else if let Some(blocks) = result["content"].as_array_mut() {
                blocks.push(json!({ "type": "text", "text": extra }));
            }
            result
        }
        other => tool_error(&format!(
            "unexpected daemon response: {}",
            serde_json::to_string(&other).unwrap_or_else(|_| "?".into())
        )),
    }
}

/// One request, one connection, one line each way.
fn ask(sock: &std::path::Path, env: &Envelope) -> Result<Response, String> {
    use mesimon_daemon::oneshot::{one_shot_mcp, Fault};
    let wait = match env.command {
        Command::AgentAnswerTicket { .. }
        | Command::AgentAcceptPlan { .. }
        | Command::AgentRevisePlan { .. }
        | Command::AgentDenyPermission { .. }
        // The other board's own wait, and up to two asks ahead of it
        // (`server/peer.rs`, T-2078).
        | Command::AgentAskBoard { .. } => ANSWER_WAIT_SECS,
        _ => READ_TIMEOUT_SECS,
    };
    let read = Some(std::time::Duration::from_secs(wait));
    one_shot_mcp(sock, env, read).map_err(|fault| match fault {
        Fault::Connect(e) => {
            format!("mesimon daemon is not reachable ({e}); the board may be closed")
        }
        Fault::Send(e) | Fault::PartialSend(e) | Fault::Receive(e) => e.to_string(),
        Fault::Closed => "mesimon daemon closed the connection without answering".into(),
        Fault::Unreadable(e) => format!("unreadable daemon response: {e}"),
    })
}

/// `body[key]` set when `v` is present, left out when not.
fn put<T: serde::Serialize>(body: &mut Value, key: &str, v: Option<T>) {
    if let Some(v) = v {
        body[key] = json!(v);
    }
}

/// A result's JSON as one line (T-1279): the reader is a model, which reads
/// no indentation, and on a crown's keyed `get_ticket` the pretty form's
/// whitespace was a quarter of the bytes (simbly, 244 reads, 15 Nov 2026).
fn text<T: serde::Serialize>(v: &T) -> Value {
    let body = serde_json::to_string(v).unwrap_or_else(|_| "{}".into());
    json!({ "content": [{ "type": "text", "text": body }], "isError": false })
}

/// `raise_hand` with a detail or a command, refused by a daemon older than
/// this binary (T-1884).
const OLDER_DAEMON_DETAIL: &str = "The running Mesimon daemon is older than this session's \
    Mesimon binary and keeps no hand detail or command; no hand was raised. Pressing U on the \
    board hands over the daemon to the newer binary. raise_hand without detail and command \
    remains available.";

/// What a request the daemon could not decode reads as. The phone's Restart
/// is named only to a daemon whose build is known to have it.
fn older_daemon(build: Option<&str>) -> String {
    let phone = if build.is_some_and(phone_restarts) {
        ", or Restart in Remote Control's Settings"
    } else {
        ""
    };
    format!(
        "The running Mesimon daemon is older than this session's Mesimon binary and does not know \
         this request, or a part of it. It was not applied; other tools still work. Restarting onto \
         the newer binary is the person's: U on the board{phone}. The board does not tell the \
         person of this refusal; raise_hand with a reason alone remains available to tell them \
         that the daemon needs that restart."
    )
}

/// Whether `build` ("0.1.0-beta.32 (62d04005, 2026-12-24)") restarts from the
/// phone (T-1994): from 0.1.0-beta.30 on.
fn phone_restarts(build: &str) -> bool {
    let version = build.split([' ', '+']).next().unwrap_or_default();
    match version.strip_prefix("0.1.0-beta.") {
        Some(beta) => {
            beta.split('.').next().and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| n >= 30)
        }
        None => version.split('.').count() == 3 && !version.contains('-'),
    }
}

fn tool_error(message: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": message }], "isError": true })
}

fn ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn err(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn val<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.iter().position(|a| a == key).and_then(|i| args.get(i + 1)).map(String::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// T-1606: a raised ask's receipt says a question back arrives with the ask
    /// quoted and is settled on the ask; it reads as a fact, never a method.
    #[test]
    fn a_raised_asks_receipt_says_how_a_question_back_arrives() {
        let receipt = mesimon_core::person_hand::HandReceipt {
            id: "h".into(),
            revision: 1,
            status: "opened".into(),
            route: "person".into(),
        };
        let answer = render(Response::HandReceipt { receipt });
        let text = answer["content"][0]["text"].as_str().unwrap();
        let value: Value = serde_json::from_str(text).unwrap();
        assert_eq!(value["follow_up"], HAND_FOLLOW_UP, "{value}");
        assert!(HAND_FOLLOW_UP.contains("with the ask quoted"));
        mesimon_core::mcp::lint_tool_text(HAND_FOLLOW_UP).unwrap();
    }

    fn line(v: Value) -> Option<Value> {
        handle_line(
            &v.to_string(),
            &PathBuf::from("/nonexistent.sock"),
            uuid::Uuid::nil(),
            ToolSet::Tier(AgentTools::Full),
        )
    }

    #[test]
    fn initialize_answers_and_carries_no_instructions() {
        let r = line(json!({"jsonrpc":"2.0","id":1,"method":"initialize",
                            "params":{"protocolVersion":"2025-11-25"}}))
        .unwrap();
        assert_eq!(r["result"]["protocolVersion"], "2025-11-25");
        assert!(r["result"].get("instructions").is_none());
        assert_eq!(r["result"]["serverInfo"]["name"], "mesimon");
    }

    #[test]
    fn tools_list_returns_the_whole_tier() {
        let r = line(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).unwrap();
        assert_eq!(
            r["result"]["tools"].as_array().unwrap().len(),
            mesimon_core::mcp::tools().len()
        );
    }

    /// `--tools helper` lists a helper's own set (T-2033).
    #[test]
    fn tools_list_for_a_helper_is_its_allowlist() {
        let ask = json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}).to_string();
        let set = ToolSet::parse("helper").unwrap();
        let r = handle_line(&ask, &PathBuf::from("/x"), uuid::Uuid::nil(), set).unwrap();
        let mut listed: Vec<_> = r["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        let mut want = mcp::HELPER_TOOLS.to_vec();
        want.sort_unstable();
        listed.sort_unstable();
        assert_eq!(listed, want);
    }

    /// T-1105: `help` is answered from text compiled in, with no daemon to
    /// ask (the socket here does not exist), on both roads' one path.
    #[test]
    fn help_answers_without_a_daemon() {
        let r = line(json!({"jsonrpc":"2.0","id":3,"method":"tools/call",
                            "params":{"name":"help","arguments":{"query":"settings key"}}}))
        .unwrap();
        assert_eq!(r["result"]["isError"], false, "{r}");
        let body: Value =
            serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["matched"], true, "{body}");
        let r = line(json!({"jsonrpc":"2.0","id":4,"method":"tools/call",
                            "params":{"name":"help","arguments":{"query":7}}}))
        .unwrap();
        assert_eq!(r["result"]["isError"], true, "{r}");
    }

    /// The receipt is what the ticket wears now, so the model sees the
    /// groupmate its call displaced without a second round-trip.
    #[test]
    fn a_tag_result_names_what_is_worn_and_what_came_off() {
        let v = render(Response::AgentTagged {
            tags: vec![mesimon_core::command::AgentTagView { name: "feature".into(), group: 1 }],
            replaced: Some("bug".into()),
            board_version: 4,
            seen: None,
        });
        assert_eq!(v["isError"], false);
        let body: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["tags"][0]["name"], "feature");
        assert_eq!(body["tags"][0]["group"], 1);
        assert_eq!(body["replaced"], "bug");
    }

    #[test]
    fn a_create_result_names_the_new_key() {
        let v = render(Response::AgentCreated {
            key: "T-9".into(),
            column: "TODO".into(),
            board_version: 3,
            replayed: false,
            workspace: "worktree".into(),
            seen: None,
        });
        assert_eq!(v["isError"], false);
        let body: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["key"], "T-9");
        assert_eq!(body["column"], "TODO");
        assert_eq!(body["replayed"], false);
        // T-583: the receipt echoes the workspace it was filed with.
        assert_eq!(body["workspace"], "worktree");
        // T-1072: a worker's filing has no stamp to carry, and none is spelled.
        assert!(body.get("seen").is_none(), "{body}");
        let v = render(Response::AgentCreated {
            key: "T-9".into(),
            column: "TODO".into(),
            board_version: 3,
            replayed: true,
            workspace: "worktree".into(),
            seen: Some("receipt:01J".into()),
        });
        let body: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["seen"], "receipt:01J", "the crown's filing forwards its stamp");
    }

    /// A note body is the text block itself, not JSON with a string in it.
    #[test]
    fn a_note_renders_as_its_own_text() {
        let meta = mesimon_core::board::NoteMeta {
            id: ulid::Ulid::nil(),
            name: "Why".into(),
            rev: 1,
            created_at: "@1".into(),
            created_by: "local".into(),
            edited_at: "@1".into(),
            edited_by: "local".into(),
            helper: None,
            artifact: None,
        };
        let r = render(Response::Note { text: "# Why\n\nbecause".into(), meta });
        assert_eq!(r["content"][0]["text"], "# Why\n\nbecause");
        assert_eq!(r["isError"], false);
        let r = render(Response::NoteWritten { note: None });
        assert!(r["content"][0]["text"].as_str().unwrap().contains("\"deleted\":true"));
    }

    /// Answering a notification is a protocol error. `notifications/initialized`
    /// arrives on every startup, so getting this wrong breaks every session.
    #[test]
    fn a_notification_gets_no_reply() {
        assert!(line(json!({"jsonrpc":"2.0","method":"notifications/initialized"})).is_none());
        assert!(line(json!({"jsonrpc":"2.0","method":"notifications/cancelled"})).is_none());
    }

    /// The three methods that are injection surfaces if answered, plus the
    /// two capabilities mesimon does not declare.
    #[test]
    fn the_dangerous_methods_are_refused() {
        for m in [
            "skills/list",
            "server/discover",
            "resources/list",
            "prompts/list",
            "sampling/createMessage",
            "resources/templates/list",
        ] {
            let r = line(json!({"jsonrpc":"2.0","id":9,"method":m})).unwrap();
            assert_eq!(r["error"]["code"], mcp::METHOD_NOT_FOUND, "{m} must be refused");
        }
    }

    #[test]
    fn ping_is_answered() {
        let r = line(json!({"jsonrpc":"2.0","id":3,"method":"ping"})).unwrap();
        assert_eq!(r["result"], json!({}));
    }

    /// An unknown tool is a tool result, not a transport error: the model
    /// sometimes holds a `tool_reference` for a tool that no longer exists,
    /// and "no such tool" is an answer it can act on.
    #[test]
    fn an_unknown_tool_is_a_tool_error() {
        let r = line(json!({"jsonrpc":"2.0","id":4,"method":"tools/call",
                            "params":{"name":"get_session","arguments":{}}}))
        .unwrap();
        assert!(r.get("error").is_none());
        assert_eq!(r["result"]["isError"], true);
        assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("unknown tool"));
    }

    /// A dead daemon must read as "the board is closed", not as a crash.
    #[test]
    fn an_unreachable_daemon_is_a_legible_tool_error() {
        let r = line(json!({"jsonrpc":"2.0","id":5,"method":"tools/call",
                            "params":{"name":"get_ticket","arguments":{}}}))
        .unwrap();
        assert_eq!(r["result"]["isError"], true);
        assert!(r["result"]["content"][0]["text"].as_str().unwrap().contains("not reachable"));
    }

    #[test]
    fn a_daemon_refusal_reaches_the_model_as_a_readable_result() {
        let v = render(Response::Err { message: "no such column: NOPE".into() });
        assert_eq!(v["isError"], true);
        assert_eq!(v["content"][0]["text"], "no such column: NOPE");
    }

    #[test]
    fn a_move_result_names_where_it_landed() {
        let v = render(Response::AgentMoved {
            column: "REVIEW".into(),
            board_version: 7,
            replayed: true,
            seen: None,
        });
        assert_eq!(v["isError"], false);
        let body: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["column"], "REVIEW");
        assert_eq!(body["replayed"], true);
        assert!(body.get("seen").is_none(), "an own-ticket move carries no stamp");
        // A keyed move (T-411) hands the fresh stamp back.
        let v = render(Response::AgentMoved {
            column: "TODO".into(),
            board_version: 8,
            replayed: false,
            seen: Some("ab12".into()),
        });
        let body: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["seen"], "ab12");
    }

    /// A start parked behind a worktree cut is accepted, and its receipt
    /// must not read as a refusal (T-466): the crown told a person to press
    /// T-600: the ask's receipt names the road the words took, and reads
    /// it from the flag when an older daemon sent none.
    #[test]
    fn an_ask_receipt_names_its_road() {
        let body = |held_for_person, road| {
            let v = render(Response::AgentAsked {
                helper: None,
                seat_before: None,
                key: "T-7".into(),
                replaced: false,
                seen: None,
                held_for_person,
                held_because: None,
                road,
                wake: None,
                asked: None,
            });
            assert_eq!(v["isError"], false);
            serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        assert_eq!(body(false, Some(AskRoad::SentNow))["road"], "sent_now");
        assert_eq!(body(false, Some(AskRoad::SentImmediately))["road"], "sent_immediately");
        assert_eq!(body(false, Some(AskRoad::Queued))["road"], "queued");
        assert_eq!(body(true, Some(AskRoad::HeldForPerson))["road"], "held_for_person");
        assert_eq!(body(true, None)["road"], "held_for_person");
        assert_eq!(body(false, None)["road"], "queued");
        assert_eq!(body(false, None)["wakes"], mcp::CROWN_RULES_AT);
        assert!(body(false, None).get("wake").is_none(), "a pane's ask wakes nothing");
    }

    /// T-938: a daemon that sends the ask's record has it printed in place
    /// of the road, which named the road chosen and not what the agent has.
    #[test]
    fn an_ask_receipt_prints_the_record_in_place_of_the_road() {
        let v = render(Response::AgentAsked {
            helper: None,
            seat_before: None,
            key: "T-7".into(),
            replaced: false,
            seen: None,
            held_for_person: false,
            held_because: None,
            road: Some(AskRoad::SentNow),
            wake: None,
            asked: Some(mesimon_core::command::AgentAskedView {
                released: false,
                status: "sent".into(),
                by: String::new(),
                since_secs: Some(0),
                ask: "01JASK".into(),
                why: String::new(),
                earlier: Vec::new(),
            }),
        });
        let body: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["asked"]["status"], "sent");
        assert_eq!(body["asked"]["ask"], "01JASK");
        assert!(body.get("road").is_none(), "{body}");
    }

    /// T-880: words to a parked agent say they are its wake, so the crown
    /// does not call start_agent after them.
    #[test]
    fn an_ask_receipt_says_the_words_woke_a_parked_agent() {
        let body = |wake| {
            let v = render(Response::AgentAsked {
                helper: None,
                seat_before: None,
                key: "T-7".into(),
                replaced: false,
                seen: None,
                held_for_person: false,
                held_because: None,
                road: Some(AskRoad::Queued),
                wake: Some(wake),
                asked: None,
            });
            serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        let woken = body(AskWake::Woken);
        assert_eq!(woken["wake"], "woken");
        let about = woken["wake_about"].as_str().unwrap();
        assert!(
            about.contains("woke it") && about.contains("start_agent is not needed"),
            "{about}"
        );
        let later = body(AskWake::WhenSent);
        assert_eq!(later["wake"], "when_sent");
        let about = later["wake_about"].as_str().unwrap();
        assert!(about.contains("when they are sent") && about.contains("start_agent"), "{about}");
    }

    /// T-930, T-1511: the crown's rules and its own note index ride inside
    /// `content[0]` JSON (never a `content[1]` block that code-mode wrappers
    /// drop), omitting `crown_notes` when empty or on `Response::Err`.
    #[test]
    fn the_crown_s_rules_ride_beside_the_call_s_own_answer() {
        let rules = mcp::crown_view();
        let note_id = ulid::Ulid::from_parts(1, 7);
        let notes = vec![mesimon_core::command::CrownNoteView {
            id: note_id,
            name: "Standing ledger".into(),
        }];
        let ok = render(Response::CrownRules {
            rules: rules.clone(),
            notes: notes.clone(),
            inner: Box::new(Response::AgentRaised { reason: "r".into(), board_version: 1 }),
        });
        assert_eq!(ok["isError"], false);
        assert_eq!(ok["content"].as_array().unwrap().len(), 1, "no content[1] to drop: {ok}");
        let body: Value = serde_json::from_str(ok["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["reason"], "r");
        assert_eq!(body["board_version"], 1);
        assert_eq!(body["crown_rules"], rules);
        assert_eq!(body["crown_notes"], json!([{ "id": note_id, "name": "Standing ledger" }]));

        let empty_notes = render(Response::CrownRules {
            rules: rules.clone(),
            notes: Vec::new(),
            inner: Box::new(Response::AgentRaised { reason: "r".into(), board_version: 1 }),
        });
        let empty_body: Value =
            serde_json::from_str(empty_notes["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(empty_body["crown_rules"], rules);
        assert!(empty_body.get("crown_notes").is_none(), "{empty_body}");

        let refused = render(Response::CrownRules {
            rules: rules.clone(),
            notes,
            inner: Box::new(Response::Err { message: "no such column: NOPE".into() }),
        });
        assert_eq!(refused["isError"], true);
        assert_eq!(refused["content"].as_array().unwrap().len(), 1);
        let err_text = refused["content"][0]["text"].as_str().unwrap();
        assert_eq!(err_text, "no such column: NOPE");
    }

    #[test]
    fn a_start_receipt_says_started_or_waiting_never_false() {
        let body = |session_started, woken: bool| {
            let v = render(Response::AgentStarted {
                key: "T-7".into(),
                helper: None,
                session_started,
                budget_left: 0,
                budget_about: (!woken).then(|| "the daemon's budget explanation".into()),
                tier: "deep".into(),
                woken,
                workspace: "worktree".into(),
                prompt: None,
                seen: (!woken).then(|| "0123abcd".to_string()),
            });
            assert_eq!(v["isError"], false);
            serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        let now = body(true, false);
        assert_eq!(now["status"], "started");
        assert_eq!(now["key"], "T-7");
        assert_eq!(now["budget_left"], 0);
        assert_eq!(now["budget_about"], "the daemon's budget explanation");
        assert!(body(true, true).get("budget_about").is_none());
        // T-584: the receipt names the tier the agent launched on.
        assert_eq!(now["tier"], "deep");
        // T-537, T-930: the receipt names where the rules are read (that the
        // board wakes the crown, so it polls nothing), not the rules again.
        assert_eq!(now["wakes"], mcp::CROWN_RULES_AT);
        assert!(mcp::CROWN_WAKES.contains("The board reads the forge on its own"));
        let parked = body(false, false);
        assert_eq!(parked["status"], "waiting_for_worktree");
        assert!(parked.get("session_started").is_none(), "no bool to read as a refusal");
        // T-583: the crown's parked agent woken, and where every start runs.
        assert_eq!(body(true, true)["status"], "woken");
        assert_eq!(body(false, true)["status"], "waiting_for_worktree", "a rebuild first");
        assert_eq!(now["workspace"], "worktree");
        assert!(now.get("prompt").is_none(), "a daemon from before T-920 says nothing of it");
        // T-936: the start's fresh stamp rides the receipt, as an accepted
        // plan's does; a daemon from before it sends none.
        assert_eq!(now["seen"], "0123abcd");
        assert!(body(true, true).get("seen").is_none());
    }

    /// T-920: a wake is not the work going on. The receipt says, in the
    /// daemon's word, what reaches the agent, and the words beside it say
    /// that a wake with nothing sent stays idle until ask_agent's words
    /// start a turn — once, with no second start_agent — while a start's
    /// brief, an ask already waiting and one held for a person each say
    /// what starts the next turn, so no advice doubles a prompt.
    #[test]
    fn a_start_receipt_says_what_reaches_the_agent_and_what_a_wake_did_not_send() {
        let body = |session_started, woken, prompt| {
            let v = render(Response::AgentStarted {
                key: "T-7".into(),
                helper: None,
                session_started,
                budget_left: 0,
                budget_about: None,
                tier: "coder".into(),
                woken,
                workspace: "worktree".into(),
                prompt: Some(prompt),
                seen: None,
            });
            serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        let about = |v: &Value| v["prompt_about"].as_str().unwrap().to_string();

        let woke = body(true, true, StartPrompt::None);
        assert_eq!(
            (woke["status"].as_str(), woke["prompt"].as_str()),
            (Some("woken"), Some("none"))
        );
        let words = about(&woke);
        for said in [
            "nothing was sent",
            "stays idle",
            "no turn and no wake for this session",
            "ask_agent sends them once",
            "start_agent again is not needed",
        ] {
            assert!(words.contains(said), "{said:?} in {words}");
        }
        assert!(!words.contains("worktree"), "{words}");
        // The wake may have started a new conversation (history missing,
        // `FreshWhenHistoryMissing`), which the receipt does not carry: the
        // words claim no conversation either way.
        assert!(!words.contains("conversation"), "{words}");
        let rebuilt = about(&body(false, true, StartPrompt::None));
        assert!(rebuilt.contains("once its worktree is cut"), "{rebuilt}");

        let fresh = body(true, false, StartPrompt::Brief);
        assert_eq!(fresh["prompt"], "brief");
        assert!(about(&fresh).contains("title and description as its first prompt"));
        let parked = about(&body(false, false, StartPrompt::Brief));
        assert!(parked.contains("once its worktree is cut"), "{parked}");

        let queued = body(true, true, StartPrompt::Queued);
        assert_eq!(queued["prompt"], "queued");
        let words = about(&queued);
        assert!(words.contains("already wait") && words.contains("No second ask"), "{words}");

        let held = body(true, true, StartPrompt::HeldForPerson);
        assert_eq!(held["prompt"], "held_for_person");
        let words = about(&held);
        assert!(words.contains("person's send") && words.contains("no turn starts"), "{words}");
    }

    /// The crown's answer (T-569): the outcome the hooks saw, the answer as
    /// delivered, the reason only when there is one, and the one clause
    /// naming which questions stay a person's.
    #[test]
    fn an_answer_receipt_says_what_the_hooks_saw_and_whose_questions_are_whose() {
        let body = |outcome: &str, reason: Option<&str>| {
            let v = render(Response::AgentAnswered {
                key: "T-5".into(),
                outcome: outcome.into(),
                reason: reason.map(str::to_string),
                answer: "Okta".into(),
                seen: Some("ab12".into()),
            });
            assert_eq!(v["isError"], false);
            serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        let answered = body("answered", None);
        assert_eq!(answered["outcome"], "answered");
        assert_eq!(answered["answer"], "Okta");
        assert_eq!(answered["seen"], "ab12");
        assert!(answered.get("reason").is_none());
        assert_eq!(answered["persons_questions"], mcp::PERSONS_QUESTIONS);
        let unknown = body("unknown", Some("label_not_found"));
        assert_eq!(unknown["reason"], "label_not_found");
    }

    /// The crown's plan accept (T-582): the outcome the hooks saw, the
    /// reason only when there is one, and the clause naming which plans
    /// stay a person's.
    #[test]
    fn a_plan_receipt_says_what_the_hooks_saw_and_whose_plans_are_whose() {
        let body = |outcome: &str, reason: Option<&str>| {
            let v = render(Response::AgentPlanAccepted {
                key: "T-5".into(),
                outcome: outcome.into(),
                reason: reason.map(str::to_string),
                seen: Some("ab12".into()),
            });
            assert_eq!(v["isError"], false);
            serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        let accepted = body("accepted", None);
        assert_eq!(
            (accepted["key"].as_str(), accepted["outcome"].as_str()),
            (Some("T-5"), Some("accepted"))
        );
        assert_eq!(accepted["seen"], "ab12");
        assert!(accepted.get("reason").is_none());
        assert_eq!(accepted["persons_plans"], mcp::PERSONS_PLANS);
        let unknown = body("unknown", Some("a_person_answered"));
        assert_eq!(unknown["reason"], "a_person_answered");
    }

    /// The crown's refusal (T-2083): what settled, why when it did not, and
    /// whose it is to allow one.
    #[test]
    fn a_denial_receipt_says_what_settled_and_who_allows() {
        let v = render(Response::AgentPermissionDenied {
            key: "T-5".into(),
            outcome: "denied".into(),
            reason: Some("a_person_attached".into()),
            seen: Some("ab12".into()),
        });
        assert_eq!(v["isError"], false);
        let body: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!((body["key"].as_str(), body["seen"].as_str()), (Some("T-5"), Some("ab12")));
        assert_eq!(body["outcome"], "denied");
        assert_eq!(body["reason"], "a_person_attached");
        assert_eq!(body["persons_permissions"], mcp::PERSONS_PERMISSIONS);
    }

    #[test]
    fn an_ambiguous_ask_board_receipt_reports_unknown_outcome_and_warns_against_resending() {
        let rendered = render(Response::AgentBoardAskUnknown {
            board: "relay".into(),
            reply: false,
            reason: "closed the connection without answering".into(),
            detail:
                "the ask was written to relay before the connection failed; do not resend blindly"
                    .into(),
        });
        assert_eq!(rendered["isError"], false);
        let body: Value =
            serde_json::from_str(rendered["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(body["board"], "relay");
        assert_eq!(body["outcome"], "unknown");
        assert_eq!(body["reply"], false);
        assert_eq!(body["reason"], "closed the connection without answering");
        assert!(body["detail"].as_str().unwrap().contains("do not resend blindly"));
    }

    #[test]
    fn garbage_on_stdin_does_not_produce_a_reply() {
        let full = ToolSet::Tier(AgentTools::Full);
        assert!(handle_line("not json", &PathBuf::from("/x"), uuid::Uuid::nil(), full).is_none());
    }
}

#[cfg(test)]
mod hand_detail_wire {
    //! T-1884: `raise_hand` with a detail or a command goes down as its own
    //! command, and a daemon from before it refuses the name, loudly.
    use super::*;
    use serde::Deserialize;
    use std::io::{BufRead, BufReader, Write};

    /// What a daemon from before T-1884 knows: `Envelope` and `WireRequest`
    /// as they are, with no `agent_hand_detail` among the commands.
    #[derive(Deserialize)]
    #[serde(tag = "cmd", rename_all = "snake_case")]
    #[allow(dead_code)]
    enum OlderCommand {
        AgentHand {},
    }
    #[derive(Deserialize)]
    #[allow(dead_code)]
    struct OlderEnvelope {
        principal: Value,
        command: OlderCommand,
    }

    /// One call through the shim to a daemon that reads it as `older` does.
    fn through(arguments: Value, older: bool) -> (Value, Value) {
        let sock =
            std::path::PathBuf::from(format!("/tmp/hd-{}.sock", uuid::Uuid::new_v4().simple()));
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let daemon = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let answer = if older {
                let e = serde_json::from_str::<mesimon_core::command::WireRequest<OlderEnvelope>>(
                    &line,
                )
                .err()
                .expect("an older daemon refuses the call");
                Response::Err { message: format!("bad envelope: {e}") }
            } else {
                Response::Err { message: "stop here".into() }
            };
            let mut out = serde_json::to_string(&answer).unwrap();
            out.push('\n');
            (&stream).write_all(out.as_bytes()).unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        });
        let params = json!({"name": "raise_hand", "arguments": arguments});
        let answer = call_tool(json!(1), &params, &sock, uuid::Uuid::nil());
        std::fs::remove_file(&sock).ok();
        (daemon.join().unwrap(), answer)
    }

    #[test]
    fn a_detailed_raise_is_its_own_command_and_a_plain_one_is_unchanged() {
        let ask =
            json!({"kind": "step", "why": "Run it.", "detail": "evidence", "command": "make"});
        let (sent, _) = through(json!({"reason": "Run?", "ask": ask}), false);
        assert_eq!(sent["command"]["cmd"], "agent_hand_detail", "{sent}");
        assert_eq!(sent["command"]["detail"], "evidence");
        assert_eq!(sent["command"]["command"], "make");
        assert!(sent["command"]["ask"].get("detail").is_none(), "{sent}");
        let (sent, _) =
            through(json!({"reason": "Run?", "ask": {"kind": "step", "why": "w"}}), false);
        assert_eq!(sent["command"]["cmd"], "agent_hand", "{sent}");
    }

    /// One call to a daemon of `build` that cannot decode it, then the build
    /// asked for as the agent's own board read.
    fn undecoded(build: Option<&str>, error: &str) -> String {
        let sock =
            std::path::PathBuf::from(format!("/tmp/hd-{}.sock", uuid::Uuid::new_v4().simple()));
        let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let answers = [
            json!({"resp": "err", "message": format!("bad envelope: {error}")}),
            match build {
                Some(build) => json!({"resp": "agent_board", "board": {
                    "board_version": 1, "columns": [], "tickets": [], "daemon": {
                        "build": build, "started_at": "@1", "binary": "differs", "about": "",
                    },
                }}),
                None => json!({"resp": "err", "message": "denied: not this session's"}),
            },
        ];
        let daemon = std::thread::spawn(move || {
            answers.map(|answer| {
                let (stream, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                (&stream).write_all(format!("{answer}\n").as_bytes()).unwrap();
                serde_json::from_str::<Value>(&line).unwrap()
            })
        });
        let params = json!({"name": "sample_agent", "arguments": {"key": "T-1"}});
        let answer = tool_result(&params, &sock, uuid::Uuid::nil());
        std::fs::remove_file(&sock).ok();
        let [_, read] = daemon.join().unwrap();
        assert_eq!(read["command"], json!({"cmd": "agent_list_board"}));
        assert_eq!(read["mcp_protocol"], 0, "a crown's rules stay untold");
        assert_eq!(answer["isError"], true);
        answer["content"][0]["text"].as_str().unwrap().into()
    }

    #[test]
    fn a_request_the_daemon_cannot_decode_says_who_restarts_it_and_where() {
        let phone = "U on the board, or Restart in Remote Control's Settings.";
        for error in [
            "unknown variant `agent_sample_ticket`, expected one of `hello`",
            "unknown variant `immediately`, expected `idle` or `now`",
            "unknown field `detail`, expected `kind`",
            "missing field `key` at line 1 column 9",
        ] {
            let said = undecoded(Some("0.1.0-beta.32 (62d04005, 2026-12-24)"), error);
            assert!(said.contains("not applied") && said.contains(phone), "{said}");
            assert!(!said.contains("bad envelope") && !said.contains("expected"), "{said}");
            mesimon_core::mcp::lint_tool_text(&said).unwrap();
        }
        for build in [Some("0.1.0-beta.24 (6626289c, 2026-11-28)"), None] {
            let said = undecoded(build, "unknown variant `x`");
            assert!(said.contains("the person's: U on the board. "), "{build:?}: {said}");
        }
    }

    #[test]
    fn the_phone_restarts_a_daemon_from_beta_30_on() {
        for (build, has) in [
            ("0.1.0-beta.24.unstable.2", false),
            ("0.1.0-beta.29", false),
            ("0.1.0-beta.30.unstable.1", true),
            ("0.1.0-beta.100 (x)", true),
            ("0.1.0", true),
            ("0.0.1-fake", false),
            ("", false),
        ] {
            assert_eq!(phone_restarts(build), has, "{build}");
        }
    }

    /// Answers real daemons gave, kept per protocol (`MCP_PROTOCOL`'s rule):
    /// this build reads every one, whatever it has changed since. 1 and 2 are
    /// beta.24's, 3 to 6 beta.32's to a reader of that number, long words cut.
    /// 7 is 6's, with a JPEG picture's (T-2145).
    #[test]
    fn answers_of_every_protocol_still_decode() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/mcp_replies");
        for protocol in 1..=mesimon_core::command::MCP_PROTOCOL {
            let file = dir.join(format!("{protocol}.jsonl"));
            let lines = std::fs::read_to_string(&file)
                .unwrap_or_else(|e| panic!("protocol {protocol} has no sample answers: {e}"));
            assert!(lines.lines().count() >= 5, "{}", file.display());
            for line in lines.lines() {
                let answer: Response = serde_json::from_str(line)
                    .unwrap_or_else(|e| panic!("protocol {protocol}: {e}: {line}"));
                let shown = render(answer);
                assert_eq!(shown["isError"], false, "protocol {protocol}: {shown}");
            }
        }
    }

    #[test]
    fn an_older_daemon_s_refusal_reads_as_what_happened_and_what_still_works() {
        let ask = json!({"kind": "decision", "why": "w", "options": ["A", "B"], "detail": "x"});
        let (_, answer) = through(json!({"reason": "Which?", "ask": ask}), true);
        assert_eq!(answer["result"]["isError"], true, "{answer}");
        let text = answer["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(text, OLDER_DAEMON_DETAIL);
        mesimon_core::mcp::lint_tool_text(OLDER_DAEMON_DETAIL).unwrap();
    }
}
