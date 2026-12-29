//! MCP reader compatibility, before dispatch and at the response boundary.
use super::*;

const REFRESH: &str = "this session's Mesimon tools need refreshing after an update; \
    this request was not applied. Sleeping and waking this agent from its card reloads \
    its tools. raise_hand remains available to tell the person that this session needs \
    sleep and wake";
/// What an agent reads of [`dropped`]: the key, and the person's two ways onto
/// the newer binary. This daemon's phone has Restart (T-1994).
fn dropped_words(key: &str) -> String {
    format!(
        "The running Mesimon daemon is older than this session's Mesimon binary and does not know \
         `{key}` in this request. This request was not applied. Restarting onto the newer binary is \
         the person's: U on the board, or Restart in Remote Control's Settings. The board does not \
         tell the person of this refusal; raise_hand remains available to tell them that the daemon \
         needs that restart."
    )
}

/// Not judged here: what is no board tool, and a raise, which must reach the
/// person from any reader. Its receipt has used the same shape since
/// raise_hand was introduced.
fn exempt(command: &Command) -> bool {
    !mcp::agent_allows(command)
        || matches!(
            command,
            Command::ModNext { .. }
                | Command::ModPing { .. }
                | Command::AgentRaiseHand { .. }
                | Command::AgentHand { id: None, .. }
                | Command::AgentHandDetail { id: None, .. }
        )
}

/// The refusal for an agent's request carrying a key this build dropped while
/// decoding it (T-1889). Readers newer than this daemon are admitted, and
/// serde ignores a field it does not know, so without this a newer tool's
/// argument would vanish and the rest would run. `deny_unknown_fields` cannot
/// say it: it does not go with the flattened `HandEdit` and envelope.
pub(super) fn dropped(line: &str, command: &Command) -> Option<Response> {
    if exempt(command) {
        return None;
    }
    let raw: serde_json::Value = serde_json::from_str(line).ok()?;
    let kept = serde_json::to_value(command).ok()?;
    let key = dropped_key(raw.get("command")?, &kept)?;
    Some(Response::Err { message: dropped_words(&key) })
}

/// The first key of `raw`, by its path, that `kept` lacks. A null says
/// nothing was given, and the fields a command leaves out at their default
/// are no loss at it.
fn dropped_key(raw: &serde_json::Value, kept: &serde_json::Value) -> Option<String> {
    use serde_json::Value;
    const LEFT_OUT_AT_DEFAULT: [&str; 3] = ["full", "plan", "options"];
    match (raw, kept) {
        (Value::Object(raw), Value::Object(kept)) => raw.iter().find_map(|(key, value)| {
            let Some(kept) = kept.get(key) else {
                let default = *value == Value::Bool(false) || *value == serde_json::json!([]);
                let nothing =
                    value.is_null() || (default && LEFT_OUT_AT_DEFAULT.contains(&key.as_str()));
                return (!nothing).then(|| key.chars().take(64).collect());
            };
            dropped_key(value, kept).map(|inner| format!("{key}.{inner}"))
        }),
        (Value::Array(raw), Value::Array(kept)) => {
            raw.iter().zip(kept).find_map(|(raw, kept)| dropped_key(raw, kept))
        }
        _ => None,
    }
}

/// A reader contract is not a permission: the ordinary agent allowlist,
/// session binding and authorization still judge every admitted command.
fn prepare(protocol: u32, command: &mut Command) -> Result<(), &'static str> {
    // Retired in T-2030; whatever the reader's age, its tools still list
    // them. One release, then the two commands go.
    if matches!(command, Command::AgentReadShell { .. } | Command::AgentRequestCloseShell { .. }) {
        return Err(mcp::SHELL_TOOLS_RETIRED);
    }
    if exempt(command) {
        return Ok(());
    }
    match protocol {
        // A reader newer than this daemon too (T-1889): it reads every answer
        // an older daemon gives (the rule on `MCP_PROTOCOL`), and is answered
        // in the newest shape this one knows.
        1.. => Ok(()),
        0 => match command {
            Command::AgentGetTicket { full } => {
                *full = true;
                Ok(())
            }
            Command::AgentReadTicket { full, plan, .. } => {
                *full = true;
                // The old tool has no `plan` argument with which to ask
                // for the remainder of a plan's new bounded head.
                *plan = true;
                Ok(())
            }
            // Frozen beta.13 command set. A new tool is refused by default
            // before it does anything, until its legacy receipt is reviewed.
            Command::AgentListBoard
            | Command::AgentMoveTicket { .. }
            | Command::AgentRenameTicket { .. }
            | Command::AgentSetWorkspace { .. }
            | Command::AgentArchiveTicket { .. }
            | Command::AgentStartTicket { .. }
            | Command::AgentSleepTicket { .. }
            | Command::AgentMergeTicket { .. }
            | Command::AgentWatchTicket { .. }
            | Command::AgentAskTicket { .. }
            | Command::AgentAskBoard { .. }
            | Command::AgentAnswerTicket { .. }
            | Command::AgentAcceptPlan { .. }
            | Command::AgentReadAttachment { .. }
            | Command::AgentReadNote { .. }
            | Command::AgentWriteNote { .. }
            | Command::AgentCreateTicket { .. }
            | Command::AgentTagTicket { .. } => Ok(()),
            _ => Err(REFRESH),
        },
    }
}

impl Daemon {
    pub(super) fn handle_compatible(
        &mut self,
        mut env: Envelope,
        protocol: u32,
        stream: &Arc<Mutex<UnixStream>>,
    ) -> Response {
        let Principal::Agent { session } = env.principal else {
            return self.handle(env, stream);
        };
        if let Err(message) = prepare(protocol, &mut env.command) {
            return Response::Err { message: message.into() };
        }
        let response = self.handle_agent_for_reader(session, env.command, protocol);
        if protocol >= 1 {
            return response;
        }
        match response {
            Response::AgentNoteWritten { note, .. } => Response::NoteWritten { note },
            Response::AgentTicketUpdated { key, .. } => self
                .board
                .ticket_by_key(&key)
                .and_then(|t| self.agent_ticket_view(t.id))
                .map_or_else(no_such_ticket, |ticket| Response::AgentTicket { ticket }),
            other => other,
        }
    }
}

fn downgrade_ambiguous(response: Response) -> Response {
    match response {
        Response::AgentBoardAskUnknown { board, reason, detail, .. } => {
            Response::Err { message: format!("{board} {reason} ∙ {detail}") }
        }
        other => other,
    }
}

pub(super) fn wire_reply(
    response: Response,
    told: Option<crownrules::Delivery>,
    protocol: u32,
) -> (Response, Option<crownrules::Delivery>) {
    // A deferred operation can turn into a refusal after its automatic
    // delivery was reserved. Downgrading can likewise turn a receipt into
    // an error. Release either reservation before writing the refusal.
    let downgrade = |inner| if protocol < 2 { downgrade_ambiguous(inner) } else { inner };
    match response {
        Response::CrownRules { rules, notes, inner } => {
            let inner = downgrade(*inner);
            if protocol == 0 || matches!(inner, Response::Err { .. }) {
                (inner, None)
            } else {
                (Response::CrownRules { rules, notes, inner: Box::new(inner) }, told)
            }
        }
        other => (downgrade(other), told.filter(|_| protocol != 0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesimon_core::command::MCP_PROTOCOL;

    #[test]
    fn a_legacy_reader_gets_full_reads_and_new_commands_stop_before_dispatch() {
        let mut read = Command::AgentReadTicket { key: "T-1".into(), full: false, plan: false };
        assert!(prepare(0, &mut read).is_ok());
        assert!(matches!(read, Command::AgentReadTicket { full: true, plan: true, .. }));
        let mut sample = Command::AgentSampleTicket { key: "T-1".into() };
        let refusal = prepare(0, &mut sample).unwrap_err();
        assert_eq!(refusal, REFRESH);
        assert!(refusal.contains("not applied"));
        assert!(refusal.contains("raise_hand"));
        assert!(refusal.contains("Sleeping and waking"));
        assert!(!refusal.contains("handover"));
        assert!(prepare(1, &mut sample).is_ok());
        assert!(prepare(MCP_PROTOCOL, &mut sample).is_ok());
    }

    /// T-2030: the shim of a session from before the shell tools went sends
    /// their commands still, and hears that they went at every protocol.
    #[test]
    fn the_retired_shell_commands_are_refused_in_words() {
        let shell = uuid::Uuid::nil();
        for wire in [
            serde_json::json!({ "cmd": "agent_read_shell", "shell": shell }),
            serde_json::json!({ "cmd": "agent_request_close_shell", "shell": shell, "key": "T-1" }),
        ] {
            for protocol in [0, 1, MCP_PROTOCOL, MCP_PROTOCOL + 1] {
                let mut command: Command = serde_json::from_value(wire.clone()).unwrap();
                assert_eq!(prepare(protocol, &mut command), Err(mcp::SHELL_TOOLS_RETIRED));
            }
        }
    }

    #[test]
    fn guarded_note_commands_cannot_decode_as_an_unconditional_write() {
        use mesimon_core::command::WireRequest;
        let note = ulid::Ulid::new();
        let rev = mesimon_core::board::note_revision(1, "x");
        for (mut command, tag) in [
            (
                Command::AgentEditNote {
                    note,
                    rev: rev.clone(),
                    old_text: "x".into(),
                    new_text: "y".into(),
                    key: None,
                },
                "agent_edit_note",
            ),
            (
                Command::AgentWriteNoteGuarded { note, rev, text: String::new(), key: None },
                "agent_write_note_guarded",
            ),
        ] {
            assert_eq!(prepare(0, &mut command), Err(REFRESH));
            let wire = WireRequest {
                setup_v1: false,
                focus_v1: false,
                envelope: Envelope {
                    principal: Principal::Agent { session: uuid::Uuid::nil() },
                    command,
                },
                mcp_protocol: MCP_PROTOCOL,
            };
            let value = serde_json::to_value(wire).unwrap();
            assert_eq!(value["command"]["cmd"], tag);
        }
    }

    #[test]
    fn a_newer_reader_is_admitted() {
        for protocol in [MCP_PROTOCOL + 1, u32::MAX] {
            let mut read = Command::AgentGetTicket { full: false };
            assert_eq!(prepare(protocol, &mut read), Ok(()));
            assert!(matches!(read, Command::AgentGetTicket { full: false }), "read as sent");
            let mut sample = Command::AgentSampleTicket { key: "T-1".into() };
            assert_eq!(prepare(protocol, &mut sample), Ok(()));
        }
    }

    /// One agent's line as a newer shim writes it, through the decode and
    /// the fence as `client_loop` runs them.
    fn fenced(command: serde_json::Value) -> Option<String> {
        let line = serde_json::json!({
            "principal": { "kind": "agent", "session": uuid::Uuid::nil() },
            "command": command,
            "mcp_protocol": MCP_PROTOCOL + 1,
        })
        .to_string();
        let request: mesimon_core::command::WireRequest = serde_json::from_str(&line).unwrap();
        match dropped(&line, &request.envelope.command)? {
            Response::Err { message } => Some(message),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_key_the_decode_drops_refuses_the_request_by_name() {
        use serde_json::json;
        let ask = |extra: serde_json::Value| {
            let mut c = json!({ "cmd": "agent_ask_ticket", "key": "T-1", "text": "x" });
            c.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            c
        };
        for value in
            [json!("x"), json!(true), json!(false), json!(0), json!(""), json!([]), json!({})]
        {
            let message = fenced(ask(json!({ "only_if": value }))).expect("refused");
            assert!(message.contains("`only_if`"), "{message}");
            assert!(message.contains("not applied") && message.contains("U on the board"));
            assert!(message.contains("raise_hand") && !message.to_lowercase().contains("sleep"));
            mesimon_core::mcp::lint_tool_text(&message).unwrap();
        }
        assert_eq!(fenced(ask(json!({ "only_if": null }))), None, "a null gives nothing");
        // Inside a nested request too, and in a reworded or withdrawn hand.
        let start = json!({ "start": { "text": "x", "only_if": true } });
        let helper = json!({ "cmd": "agent_helper", "key": "T-1", "helper": "r", "act": start });
        assert!(fenced(helper).unwrap().contains("`act.start.only_if`"));
        for hand in [
            json!({ "cmd": "agent_hand", "reason": "r", "id": "h", "revision": 1, "only_if": 1 }),
            json!({ "cmd": "agent_lower_hand", "id": "h", "only_if": 1 }),
        ] {
            assert!(fenced(hand).unwrap().contains("`only_if`"));
        }
    }

    #[test]
    fn what_today_s_and_older_shims_send_passes_the_fence() {
        use serde_json::json;
        for command in [
            json!({ "cmd": "agent_list_board" }),
            // An older shim writes the defaults out.
            json!({ "cmd": "agent_get_ticket", "full": false }),
            json!({ "cmd": "agent_read_ticket", "key": "T-1", "full": false, "plan": false }),
            json!({ "cmd": "agent_ask_ticket", "key": "T-1", "text": "x", "seen": null,
                "plan": false, "deliver": "immediately", "expect_secs": null }),
            // The flattened edit's keys are the command's own.
            json!({ "cmd": "agent_hand", "reason": "r", "id": "h", "revision": 1,
                "operation": uuid::Uuid::nil(),
                "ask": { "kind": "step", "why": "w", "options": [] } }),
            // A raise reaches the person whatever it carries.
            json!({ "cmd": "agent_hand", "reason": "r", "only_if": true }),
            json!({ "cmd": "agent_raise_hand", "reason": "r", "only_if": true }),
            // A proposal's changes are kept as sent, and judged as proposals.
            json!({ "cmd": "agent_propose_change", "reason": "r", "why": "",
                "changes": [{ "anything": { "at": "all" } }] }),
        ] {
            assert_eq!(fenced(command.clone()), None, "{command}");
        }
    }

    #[test]
    fn mismatched_readers_can_still_raise_a_hand() {
        for protocol in [0, MCP_PROTOCOL + 1] {
            let mut legacy = Command::AgentRaiseHand { reason: "protocol mismatch".into() };
            let mut current = Command::AgentHand {
                edit: Default::default(),
                id: None,
                reason: "protocol mismatch".into(),
            };
            // A hand with its detail (T-1884) is raised the same way.
            let mut detailed = Command::AgentHandDetail {
                edit: Default::default(),
                id: None,
                reason: "protocol mismatch".into(),
            };
            assert!(prepare(protocol, &mut legacy).is_ok());
            assert!(prepare(protocol, &mut current).is_ok());
            assert!(prepare(protocol, &mut detailed).is_ok());
        }
    }

    #[test]
    fn stripping_rules_from_a_deferred_reply_never_counts_them_as_delivered() {
        let mut rules = crownrules::CrownRules::default();
        let session = uuid::Uuid::nil();
        let mut wire = |inner, protocol| {
            let told = rules.reserve(session, false).unwrap();
            let wrapped = Response::CrownRules {
                rules: "rules".into(),
                notes: Vec::new(),
                inner: Box::new(inner),
            };
            let (response, told) = wire_reply(wrapped, Some(told), protocol);
            (response, told.is_some())
        };
        let (old, told) = wire(Response::Ok, 0);
        assert!(matches!(old, Response::Ok) && !told);
        for protocol in [1, MCP_PROTOCOL] {
            let (response, told) = wire(Response::Ok, protocol);
            assert!(matches!(response, Response::CrownRules { .. }) && told);
        }
        let ambiguous = || Response::AgentBoardAskUnknown {
            board: "relay".into(),
            reply: false,
            reason: "did not answer in time".into(),
            detail: "the ask was written before timeout; do not resend blindly".into(),
        };
        for protocol in [0, 1] {
            let (old, told) = wire(ambiguous(), protocol);
            assert!(
                matches!(old, Response::Err { message } if message.contains("relay") && message.contains("do not resend blindly"))
            );
            assert!(!told);
        }
        for protocol in [2, MCP_PROTOCOL] {
            let (modern, told) = wire(ambiguous(), protocol);
            assert!(
                matches!(modern, Response::CrownRules { inner, .. } if matches!(*inner, Response::AgentBoardAskUnknown {..}))
                    && told
            );
        }
        let (refused, told) = wire(Response::Err { message: "paste failed".into() }, MCP_PROTOCOL);
        assert!(matches!(refused, Response::Err { message } if message == "paste failed") && !told);
    }
}
