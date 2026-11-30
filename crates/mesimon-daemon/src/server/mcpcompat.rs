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
    if !mcp::agent_allows(command)
        || matches!(command, Command::ModNext { .. } | Command::ModPing { .. })
    {
        return Ok(());
    }
    // A mismatched reader must still be able to reach the person. Its
    // receipt has used the same shape since raise_hand was introduced.
    if matches!(command, Command::AgentRaiseHand { .. } | Command::AgentHand { id: None, .. }) {
        return Ok(());
    }
    match protocol {
        1 | MCP_PROTOCOL => Ok(()),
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
            | Command::AgentReadShell { .. }
            | Command::AgentRequestCloseShell { .. }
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
        if !matches!(env.principal, Principal::Agent { .. }) {
            return self.handle(env, stream);
        }
        if let Err(message) = prepare(protocol, &mut env.command) {
            return Response::Err { message: message.into() };
        }
        let response = self.handle(env, stream);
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
    told: Option<(uuid::Uuid, u64)>,
    protocol: u32,
) -> (Response, Option<(uuid::Uuid, u64)>) {
    if protocol == 0 {
        let (inner, told) = match response {
            Response::CrownRules { inner, .. } => (*inner, None),
            other => (other, told),
        };
        return (downgrade_ambiguous(inner), told);
    }
    if protocol < MCP_PROTOCOL {
        let response = match response {
            Response::CrownRules { rules, inner, .. }
                if matches!(*inner, Response::AgentBoardAskUnknown { .. }) =>
            {
                Response::CrownRules {
                    rules,
                    notes: Vec::new(),
                    inner: Box::new(downgrade_ambiguous(*inner)),
                }
            }
            other => downgrade_ambiguous(other),
        };
        return (response, told);
    }
    (response, told)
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
            assert!(prepare(protocol, &mut legacy).is_ok());
            assert!(prepare(protocol, &mut current).is_ok());
        }
    }

    #[test]
    fn stripping_rules_from_a_deferred_reply_never_counts_them_as_delivered() {
        let told = Some((uuid::Uuid::nil(), 3));
        let wrapped = || Response::CrownRules {
            rules: "rules".into(),
            notes: Vec::new(),
            inner: Box::new(Response::Err { message: "a refusal".into() }),
        };
        let (old, old_told) = wire_reply(wrapped(), told, 0);
        assert!(matches!(old, Response::Err { .. }));
        assert_eq!(old_told, None);
        let (p1, p1_told) = wire_reply(wrapped(), told, 1);
        assert!(matches!(p1, Response::CrownRules { .. }));
        assert_eq!(p1_told, told);
        let (new, new_told) = wire_reply(wrapped(), told, MCP_PROTOCOL);
        assert!(matches!(new, Response::CrownRules { .. }));
        assert_eq!(new_told, told);

        let ambiguous = || Response::AgentBoardAskUnknown {
            board: "relay".into(),
            reply: false,
            reason: "did not answer in time".into(),
            detail: "the ask was written before timeout; do not resend blindly".into(),
        };
        let (p0_amb, p0_told) = wire_reply(ambiguous(), told, 0);
        match p0_amb {
            Response::Err { message } => {
                assert!(message.contains("relay") && message.contains("do not resend blindly"));
            }
            other => panic!("expected protocol 0 Err fallback, got {other:?}"),
        }
        assert_eq!(p0_told, told);

        // Protocol 1 downgrades AgentBoardAskUnknown to Err while keeping CrownRules intact.
        let (p1_amb, p1_amb_told) = wire_reply(ambiguous(), told, 1);
        assert!(matches!(p1_amb, Response::Err { .. }));
        assert_eq!(p1_amb_told, told);

        let wrapped_amb = Response::CrownRules {
            rules: "rules".into(),
            notes: Vec::new(),
            inner: Box::new(ambiguous()),
        };
        let (p0_wrapped, p0_wrapped_told) = wire_reply(wrapped_amb.clone(), told, 0);
        assert!(matches!(p0_wrapped, Response::Err { .. }));
        assert_eq!(p0_wrapped_told, None);

        let (p1_wrapped, p1_wrapped_told) = wire_reply(wrapped_amb, told, 1);
        match p1_wrapped {
            Response::CrownRules { inner, .. } => assert!(matches!(*inner, Response::Err { .. })),
            other => panic!("expected protocol 1 CrownRules(Err), got {other:?}"),
        }
        assert_eq!(p1_wrapped_told, told);

        let (modern_amb, modern_told) = wire_reply(ambiguous(), told, MCP_PROTOCOL);
        assert!(matches!(modern_amb, Response::AgentBoardAskUnknown { .. }));
        assert_eq!(modern_told, told);
    }
}
