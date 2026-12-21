//! MCP reader compatibility, before dispatch and at the response boundary.
use super::*;
use mesimon_core::command::MCP_PROTOCOL;

const REFRESH: &str = "this session's Mesimon tools need refreshing after an update; \
    this request was not applied. Sleeping and waking this agent from its card reloads \
    its tools. raise_hand remains available to tell the person that this session needs \
    sleep and wake";
const HANDOVER: &str = "The running Mesimon daemon is older than this session's Mesimon binary. \
    This request was not applied. Pressing U on the board hands over the daemon to the newer binary. \
    raise_hand remains available to tell the person that the daemon needs a handover.";

/// A reader contract is not a permission: the ordinary agent allowlist,
/// session binding and authorization still judge every admitted command.
fn prepare(protocol: u32, command: &mut Command) -> Result<(), &'static str> {
    // Retired in T-2030; whatever the reader's age, its tools still list
    // them. One release, then the two commands go.
    if matches!(command, Command::AgentReadShell { .. } | Command::AgentRequestCloseShell { .. }) {
        return Err(mcp::SHELL_TOOLS_RETIRED);
    }
    if !mcp::agent_allows(command)
        || matches!(command, Command::ModNext { .. } | Command::ModPing { .. })
    {
        return Ok(());
    }
    // A mismatched reader must still be able to reach the person. Its
    // receipt has used the same shape since raise_hand was introduced.
    if matches!(
        command,
        Command::AgentRaiseHand { .. }
            | Command::AgentHand { id: None, .. }
            | Command::AgentHandDetail { id: None, .. }
    ) {
        return Ok(());
    }
    match protocol {
        1..=MCP_PROTOCOL => Ok(()),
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
        newer if newer > MCP_PROTOCOL => Err(HANDOVER),
        _ => Err(REFRESH),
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
    fn a_newer_reader_is_told_the_daemon_needs_a_handover() {
        let mut read = Command::AgentGetTicket { full: false };
        let refusal = prepare(MCP_PROTOCOL + 1, &mut read).unwrap_err();
        assert_eq!(refusal, HANDOVER);
        assert!(refusal.contains("daemon is older than this session's Mesimon binary"));
        assert!(refusal.contains("not applied"));
        assert!(refusal.contains("Pressing U on the board hands over the daemon"));
        assert!(refusal.contains("raise_hand"));
        assert!(!refusal.to_lowercase().contains("sleep"));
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
