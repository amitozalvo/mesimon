use crate::Principal;

/// What is being attempted. Grows with the command set; every daemon mutation
/// path constructs one of these before acting (D32c invariant 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    ManagePhonePush,
    ReportPresence,
    Read,
    /// Read a bounded sample of one agent session (T-973): its turn's age,
    /// the tool in flight, its last tools and text, its pane's last rows.
    /// `crown` is the daemon's word that the asking agent wears the crown
    /// AND started that session (`Board::is_crowned`, `started_by`), behind
    /// the board's `crown_samples`. The one session read an agent is ever
    /// granted; nothing is written to the session.
    SampleAgent {
        crown: bool,
    },
    Mutate,
    /// Lower one open hand for the person by id (phase 1): the owner at the
    /// keyboard or the owner's paired device, on one ticket. Raises, edits
    /// and an asker's withdrawal are not this action.
    LowerHand,
    AnswerHand,
    /// Materialize external content as a fresh, inert local ticket. There is
    /// no wire command for this seam. Existing agents and daemon automation
    /// do not acquire import authority from ordinary content-write access.
    ImportContent,
    /// Lay another board's structure on this one (T-1532): Setup's "Like
    /// another board" and Settings' Import. Every board setting at once,
    /// read from another folder on this machine, so the person at this
    /// machine's keyboard alone: no agent, phone, teammate, peer or rule.
    LayStructure,
    /// The person's own computers on a shared board (T-1612): mint, claim
    /// and confirm a `LINK-` code, release a computer from the seat, and
    /// take a ticket's agent over from another of them. The person at this
    /// machine's keyboard alone: no agent, crown, phone, teammate, peer or
    /// rule, since each of those could add a computer to the seat or move
    /// an agent between machines.
    Seat,
    /// Accepting a folder whose setup failed is the local person's alone.
    ResolveSetup,
    /// Submit user input to an existing session; does not confer lifecycle authority.
    PromptExisting,
    /// Answer one pending native permission; no policy or lifecycle authority.
    ApproveExisting,
    /// Append one new ticket to a column: a title, a description and tags
    /// the board already has (T-497). Starts, moves and edits nothing, so
    /// the owner's paired phone may file a ticket without gaining `Mutate`
    /// on a column, which would also reach `PromptColumn`.
    FileTicket,
    /// Start an agent in one ticket's empty seat (T-498): the owner's paired
    /// phone gains the start without `Mutate` on the ticket, which would also
    /// move, rename and merge it. The crown's `start_agent` stays a `Mutate`.
    StartAgent,
    /// The three edits a card takes from the owner's paired phone (T-530):
    /// a move to a column (or a slot in one), a new title, and a tag from
    /// the board's vocabulary on or off. For every other principal each is
    /// the `Mutate` it always was, so `place_ticket` asks `MoveTicket` of
    /// every mover; the phone gains the three without `Mutate`, which would
    /// also reach `PromptColumn`, merges, workspaces and deletes.
    MoveTicket,
    RenameTicket,
    TagTicket,
    /// Choose where a ticket's next agent works, its own worktree or the
    /// shared checkout (T-642), while nothing has locked the choice: the
    /// fourth card edit, under the same rule as the three above.
    ChooseWorkspace,
    /// Take a ticket off the board into the archive, or bring it back
    /// (T-737): the fifth card edit, under the same rule. Only what the
    /// desk's `a a` would take: the daemon's own gates still apply.
    ArchiveTicket,
    /// Park one idle agent session (T-1090), the desk's `x` from the
    /// owner's paired phone: the conversation is kept and a start wakes it.
    /// Only what `SleepSession` would park: the daemon's sleep gate still
    /// refuses a working agent. For every other principal it is the `Mutate`
    /// on the session it always was, so no agent reaches a session by it.
    ParkAgent,
    /// Put the crown on one ticket or take it off (T-1182), the desk's
    /// `^o` from the owner's paired phone. Only the owner crowns, at the
    /// keyboard or on that phone: no agent, teammate or rule of the
    /// daemon's gains it from any grant, as an agent that could crown would
    /// be choosing its own tier. The keyboard's own `CrownTicket` command
    /// stays the `Mutate` it always was.
    CrownTicket,
    /// Press one key, or type one line, into one agent session's pane
    /// (T-1208): the owner's paired phone's key bar on the ticket page. The
    /// daemon targets only an agent session with a live pane, never a shell;
    /// for every other principal it is the `Mutate` on the session it always
    /// was, so no agent reaches a pane by it.
    PressKeys,
    /// Write, add or delete one note on one ticket (T-532): the owner's
    /// paired phone edits notes without `Mutate` on the ticket, which would
    /// also move, rename and merge it. An agent's `write_note` stays a
    /// `Mutate` on its own ticket.
    Annotate,
    /// Take one ticket off the merge train, or put it back (T-919): the
    /// `t` key's flag, `Ticket::manual_merge`. Whether a branch lands
    /// unattended is the owner's to decide at the keyboard, and the
    /// crown's on the owner's grant — `crown` is the daemon's word that the
    /// asking agent wears it (`Board::is_crowned`). Nobody else: a worker
    /// may not decide whether its own branch lands, and a paired phone, a
    /// teammate and the daemon's own rules gain it from no other grant, so
    /// none of them reaches it through `Mutate`.
    HoldFromTrain {
        crown: bool,
    },
    /// Propose changes to this board's setup (T-1573): `CROWN.md`, agent
    /// tiers, columns and their settings. Writes nothing but the proposal
    /// itself; `crown` is the daemon's word that the asking agent wears the
    /// crown (`Board::is_crowned`). The board's *Crown › Proposes setup*
    /// switch is the daemon's to check, as `crown_archives` is.
    ProposeSetup {
        crown: bool,
    },
    /// Skip, apply, reject or undo a crown's proposed setup change (T-1573,
    /// T-1755): the person at this machine's keyboard, or on their paired
    /// device against the ticket that holds the proposal. No agent (the crown
    /// is one), teammate, peer or rule of the daemon applies one, so a
    /// proposal never changes the board but by a person's own decision.
    ApplySetup,
    /// Restart mesimon on this computer, or install the release its board
    /// offers and restart onto it (T-1994): the board's `U` and its update
    /// offer, from the owner's paired device. The person's alone, at the
    /// keyboard or on that device: no agent (the crown is one), teammate,
    /// peer or rule of the daemon restarts the board or replaces its binary.
    RestartHost,
    /// Close a ticket's `!` terminal (T-2030): the person's own shell, so
    /// the person's alone, at the keyboard. No agent (the crown is one),
    /// phone, teammate, peer or rule of the daemon ends it.
    CloseTerminal,
    /// Set one of a ticket's pull requests aside, or take it back (T-2055):
    /// the gates and arrivals then stop waiting for its merge, so it is the
    /// person's, at the keyboard. No agent (the crown is one), phone,
    /// teammate, peer or rule of the daemon does it.
    SetPrAside,
    /// Ask the daemon to test one standing warning's condition now
    /// (T-2177): the read launches the person's own forge CLI under their
    /// sign-in, off its schedule and past its backoff. The person's alone,
    /// at the keyboard and on the board as a whole: no agent (the crown is
    /// one), phone, teammate, peer or rule of the daemon spends it, which
    /// `Read` would grant the first three and `Mutate` the last.
    RecheckWarning,
    /// Read a ticket's free text (T-2047): its description, its notes and
    /// its agent's latest line. For everyone who may `Read` the ticket this
    /// is that same read. A connected assistant is the one requester the
    /// two are told apart for: titles, columns, tags and states come with
    /// its grant, and the free text only behind the grant's notes switch.
    ReadWords,
    /// Put a connected assistant's words on the card of the ticket that
    /// wears the crown (T-2062), behind the grant's crown switch. The one
    /// agent an assistant ever addresses: the daemon picks the ticket, binds
    /// the words to that crown's own session, and asks this again as they
    /// are handed over. No other principal holds it.
    AskCrown,
    /// Read what the open hands the crown's own session raised ask
    /// (T-2066), behind the grant's hands switch. The daemon picks the
    /// ticket that wears the crown and the hands that session raised; no
    /// other hand is read. No other principal holds it.
    ReadCrownHand,
    /// Give one of those hands the person's answer (T-2066), behind the
    /// same switch: bound to the grant, the crown and its own session, and
    /// judged again where the words are handed over. A paired phone's
    /// `AnswerHand` is another action; no other principal holds this one.
    AnswerCrownHand,
}

/// What it is being attempted on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resource {
    PhoneGrant { device: String, grant: String },
    Board,
    Ticket { id: ulid::Ulid },
    Column { name: String },
    Session { id: uuid::Uuid },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny { reason: String },
}

impl Decision {
    pub fn denied(&self) -> bool {
        matches!(self, Decision::Deny { .. })
    }
}

/// The single authorization chokepoint (D32c invariant 2).
///
/// `Local` is the human at the keyboard and is allowed everything. `Automation`
/// is the daemon's own rules acting without anyone asking — allowed ordinary
/// reads and mutations, because what restrains an automation there is the
/// ping-pong guard, the flap fuse and the cascade depth limit in
/// `Daemon::place_ticket`. `Agent` is an agent session asking over MCP, and it
/// is the one principal this function actually restricts.
///
/// Two rules for `Agent`, and they are the permanent floor rather than a
/// default someone can widen in a config file:
///
/// * **No agent reads or changes a session, ever.** Not its own, not another's.
///   There is no `get_session`, no transcript, no scrollback, no cost — and
///   when a second principal exists (D32h), "teammates see tickets and
///   outcomes, never sessions" is already enforced here.
///   The crown's `SampleAgent` (T-973) is the one named exception: a bounded,
///   read-only sample of an agent the crown itself started, behind a board
///   switch a person turns off.
/// * **No agent mutates the board as a whole.** It may move its own ticket
///   between columns and append a new ticket to a column (`create_ticket`,
///   a `Mutate` on `Resource::Column`); it may not create, delete or reorder
///   columns, and there is no command that would let it try
///   (`mcp::agent_allows`).
///
/// Ticket ownership is enforced by construction, not here: no agent command
/// carries a ticket id, so the daemon can only ever pass the agent's own.
/// `ImportContent` is a separate local-owner-only action, scoped to a destination
/// column; ordinary write access does not grant authority to materialize imports.
/// `FileTicket` is the one board write a `Paired` phone makes: the owner at
/// the keyboard or on their paired device, into a column, and nothing else.
/// `StartAgent` is its one start, on a ticket; `authorize_execution` is the
/// floor under it. `MoveTicket`, `RenameTicket` and `TagTicket` are its card
/// edits, on the ticket (and a move's destination column), and
/// `ChooseWorkspace` the fourth (T-642), `ArchiveTicket` the fifth (T-737);
/// for everyone else they are `Mutate`. `Annotate` is its note edit, on a ticket (T-532).
/// `ParkAgent` is its one lifecycle write, on a session (T-1090), and
/// `PressKeys` its key bar into one agent session's pane (T-1208).
/// `CrownTicket` puts the crown on a ticket or takes it off (T-1182), the
/// owner's alone.
pub fn authorize(principal: &Principal, action: &Action, resource: &Resource) -> Decision {
    let deny = |reason: &str| Decision::Deny { reason: reason.to_string() };
    // A connected assistant (T-2047) is judged here and nowhere below, so no
    // branch written for a person, a phone or an agent can ever admit it:
    // the board's cards, and a ticket's free text behind its notes switch.
    // Its two writes (T-2050): one new ticket into a column, which every
    // connection has, and one agent started in a ticket's empty seat behind
    // its starts switch; the daemon's own gates stand under each.
    // Its one word to an agent (T-2062): behind its crown switch, words for
    // the ticket that wears the crown, which the daemon picks and binds; no
    // other ticket's agent is ever its to reach.
    // Its hands (T-2066): behind its hands switch, the open hands the
    // crown's own session raised, read and answered; which hands those are
    // is the daemon's to pick, on the ticket that wears the crown.
    // Everything else is refused whatever its switches say: no permission,
    // plan, any other agent's hand, setup proposal, prompt to any other
    // agent, key, crowning, merge, archive, setting, restart, upload or
    // conversation.
    if let Principal::Assistant { notes, starts, crown, hands, .. } = principal {
        return match (action, resource) {
            (_, Resource::Session { .. }) => deny("an assistant never reads or changes a session"),
            (Action::Read, Resource::Board | Resource::Ticket { .. } | Resource::Column { .. }) => {
                Decision::Allow
            }
            (Action::ReadWords, Resource::Ticket { .. }) if *notes => Decision::Allow,
            (Action::ReadWords, _) => {
                deny("this assistant may not read notes, descriptions or latest lines")
            }
            (Action::FileTicket, Resource::Column { .. }) => Decision::Allow,
            (Action::StartAgent, Resource::Ticket { .. }) if *starts => Decision::Allow,
            (Action::StartAgent, _) => deny("this assistant may not start agents"),
            (Action::AskCrown, Resource::Ticket { .. }) if *crown => Decision::Allow,
            (Action::AskCrown, _) => deny("this assistant may not send words to the crown"),
            (Action::ReadCrownHand | Action::AnswerCrownHand, Resource::Ticket { .. })
                if *hands =>
            {
                Decision::Allow
            }
            (Action::ReadCrownHand | Action::AnswerCrownHand, _) => {
                deny("this assistant may not read or answer the crown's raised hands")
            }
            _ => deny("an assistant reads the board, files tickets and nothing else"),
        };
    }
    if *action == Action::ManagePhonePush {
        return match (principal, resource) {
            (Principal::Paired { device, grant }, Resource::PhoneGrant { device: d, grant: g })
                if device == d && grant == g =>
            {
                Decision::Allow
            }
            _ => deny("only the paired phone can manage its own notifications"),
        };
    }
    if *action == Action::ReportPresence {
        return match (principal, resource) {
            (Principal::Local, Resource::Board) => Decision::Allow,
            _ => deny("only the local board reports presence"),
        };
    }
    // Nobody else's (T-2062): a person types to the crown, a linked board
    // asks it through its link, and an agent has `ask_agent`.
    if *action == Action::AskCrown {
        return deny("only a connected assistant's words go to the crown this way");
    }
    // Nobody else's either (T-2066): the person answers a hand at the
    // board, a paired phone through `AnswerHand`.
    if matches!(action, Action::ReadCrownHand | Action::AnswerCrownHand) {
        return deny("only a connected assistant reads and answers the crown's hands this way");
    }
    if *action == Action::ReadWords {
        return authorize(principal, &Action::Read, resource);
    }
    if *action == Action::LayStructure {
        return match principal {
            Principal::Local => Decision::Allow,
            _ => deny("laying another board's structure is the person's, at this machine"),
        };
    }
    if *action == Action::ApplySetup {
        return match (principal, resource) {
            (Principal::Local, _) | (Principal::Paired { .. }, Resource::Ticket { .. }) => {
                Decision::Allow
            }
            _ => deny(
                "applying a proposed setup change is the person's, at this machine or on their \
                 paired device",
            ),
        };
    }
    if *action == Action::RestartHost {
        return match (principal, resource) {
            (Principal::Local | Principal::Paired { .. }, Resource::Board) => Decision::Allow,
            _ => deny(
                "restarting or updating mesimon is the person's, at this machine or on their \
                 paired device",
            ),
        };
    }
    if let Action::ProposeSetup { crown } = action {
        return match (principal, resource) {
            (Principal::Agent { .. }, Resource::Board) if *crown => Decision::Allow,
            _ => deny("proposing a setup change is the crown's"),
        };
    }
    if *action == Action::ResolveSetup {
        return match (principal, resource) {
            (Principal::Local, Resource::Ticket { .. }) => Decision::Allow,
            _ => deny("only the person at this computer can accept a failed setup"),
        };
    }
    if *action == Action::Seat {
        return match principal {
            Principal::Local => Decision::Allow,
            _ => deny("linking and releasing this person's computers is theirs, at this machine"),
        };
    }
    if let Action::SampleAgent { crown } = action {
        return match (principal, resource) {
            (Principal::Agent { .. }, Resource::Session { .. }) if *crown => Decision::Allow,
            _ => deny("sampling a session is the crown's, for an agent it started"),
        };
    }
    if *action == Action::CloseTerminal {
        return match (principal, resource) {
            (Principal::Local, Resource::Ticket { .. }) => Decision::Allow,
            _ => deny("closing a ticket's terminal is the person's, at this machine"),
        };
    }
    if *action == Action::RecheckWarning {
        return match (principal, resource) {
            (Principal::Local, Resource::Board) => Decision::Allow,
            _ => deny("checking a warning again is the person's, at this machine"),
        };
    }
    if *action == Action::SetPrAside {
        return match (principal, resource) {
            (Principal::Local, Resource::Ticket { .. }) => Decision::Allow,
            _ => deny("setting a pull request aside is the person's, at this machine"),
        };
    }
    if matches!(
        action,
        Action::MoveTicket
            | Action::RenameTicket
            | Action::TagTicket
            | Action::ChooseWorkspace
            | Action::ArchiveTicket
    ) {
        let Principal::Paired { .. } = principal else {
            return authorize(principal, &Action::Mutate, resource);
        };
        return match (action, resource) {
            (_, Resource::Ticket { .. }) | (Action::MoveTicket, Resource::Column { .. }) => {
                Decision::Allow
            }
            _ => deny(
                "a paired device edits one ticket: its column, its title, its tags, its \
                 workspace and whether it is archived",
            ),
        };
    }
    if *action == Action::AnswerHand {
        return match (principal, resource) {
            (Principal::Paired { .. }, Resource::Ticket { .. }) => Decision::Allow,
            _ => deny("a paired device answers a raised hand on one ticket"),
        };
    }
    if *action == Action::LowerHand {
        return match (principal, resource) {
            (Principal::Local | Principal::Paired { .. }, Resource::Ticket { .. }) => {
                Decision::Allow
            }
            _ => deny("lowering a hand is the person's, on one ticket"),
        };
    }
    if *action == Action::ParkAgent {
        return match (principal, resource) {
            (Principal::Paired { .. }, Resource::Session { .. }) => Decision::Allow,
            (Principal::Paired { .. }, _) => deny("a paired device parks one agent session"),
            _ => authorize(principal, &Action::Mutate, resource),
        };
    }
    if *action == Action::PressKeys {
        return match (principal, resource) {
            (Principal::Paired { .. }, Resource::Session { .. }) => Decision::Allow,
            (Principal::Paired { .. }, _) => {
                deny("a paired device presses keys in one agent session")
            }
            _ => authorize(principal, &Action::Mutate, resource),
        };
    }
    if *action == Action::CrownTicket {
        return match (principal, resource) {
            (Principal::Local | Principal::Paired { .. }, Resource::Ticket { .. }) => {
                Decision::Allow
            }
            _ => deny("only the owner crowns a ticket, at the keyboard or on their paired device"),
        };
    }
    if matches!(action, Action::PromptExisting | Action::ApproveExisting) {
        return match (principal, resource) {
            (Principal::Local | Principal::Paired { .. }, Resource::Session { .. }) => {
                Decision::Allow
            }
            _ => deny("prompting requires an authenticated owner and an existing session"),
        };
    }
    if let Action::HoldFromTrain { crown } = action {
        return match (principal, resource) {
            (Principal::Local, Resource::Ticket { .. }) => Decision::Allow,
            (Principal::Agent { .. }, Resource::Ticket { .. }) if *crown => Decision::Allow,
            _ => deny(
                "holding a ticket out of the merge train, or returning it, is the owner's at \
                 the keyboard or the crown's",
            ),
        };
    }
    if *action == Action::ImportContent {
        return match (principal, resource) {
            (Principal::Local, Resource::Column { .. }) => Decision::Allow,
            _ => deny("content import requires a local owner and a destination column"),
        };
    }
    if *action == Action::FileTicket {
        return match (principal, resource) {
            (Principal::Local | Principal::Paired { .. }, Resource::Column { .. }) => {
                Decision::Allow
            }
            _ => deny("filing a ticket requires an authenticated owner and a destination column"),
        };
    }
    if *action == Action::StartAgent {
        return match (principal, resource) {
            (Principal::Local | Principal::Paired { .. }, Resource::Ticket { .. }) => {
                Decision::Allow
            }
            _ => deny("starting an agent requires an authenticated owner and a ticket"),
        };
    }
    if *action == Action::Annotate {
        return match (principal, resource) {
            (Principal::Local | Principal::Paired { .. }, Resource::Ticket { .. }) => {
                Decision::Allow
            }
            _ => deny("writing a note this way requires an authenticated owner and a ticket"),
        };
    }
    match principal {
        Principal::Local | Principal::Automation { .. } => Decision::Allow,
        Principal::Paired { .. } => match action {
            Action::Read => Decision::Allow,
            _ => deny(
                "paired devices only read, prompt, answer existing permissions, answer or lower \
                 hands and decide setup proposals on one ticket, file tickets, start, resume and \
                 park agents, press keys in an agent's pane, move, rename, tag, crown and archive \
                 tickets, choose their workspace and write notes",
            ),
        },
        Principal::Agent { .. } => match (action, resource) {
            (_, Resource::Session { .. }) => {
                deny("an agent cannot read or change a session, at any tier")
            }
            (Action::Mutate, Resource::Board) => {
                deny("an agent cannot change the board itself, only its own ticket's column")
            }
            (Action::Read, _) => Decision::Allow,
            (Action::Mutate, Resource::Ticket { .. } | Resource::Column { .. }) => Decision::Allow,
            _ => deny("this action is not available to an agent"),
        },
        // A teammate on a shared board (T-215): tickets and notes per the
        // role the relay enforced, never a session, never the board's own
        // shape. The role check happened before the record was accepted;
        // this is the floor under it.
        Principal::Remote { .. } => match (action, resource) {
            (_, Resource::Session { .. }) => deny("a teammate cannot read or change a session"),
            (Action::Mutate, Resource::Board) => {
                deny("a teammate cannot change the board itself, only its tickets")
            }
            (Action::Read, _) => Decision::Allow,
            (Action::Mutate, Resource::Ticket { .. } | Resource::Column { .. }) => Decision::Allow,
            _ => deny("this action is not available to a teammate"),
        },
        // Another board's daemon (T-733) holds no resource here at all: its
        // one command, words for this board's crown, is judged by the
        // daemon against the person's links and never through this table.
        Principal::Peer { .. } => {
            deny("a linked board's daemon only asks this board's crown, and reads nothing")
        }
        // Answered above, before any other rule.
        Principal::Assistant { .. } => deny("an assistant only reads the board"),
    }
}

/// Additional execution floor for a ticket with durable intake restrictions.
/// Ordinary resource authorization must also pass. Remote principals are never
/// converted to Local by an adapter; Local retains the existing same-UID boundary.
/// The owner's paired phone (T-498) passes where automation does: a ticket
/// whose words came from outside (an import, a teammate) waits for the
/// keyboard, whoever asks. So does an agent (T-613): the one execution an
/// agent reaches is the crown's `merge_ticket`, the merge train's own road
/// under a person's grant, and it is held to the train's floor — a ticket
/// that waits for the keyboard waits for it whoever asks. A teammate never
/// executes here.
pub fn authorize_execution(
    principal: &Principal,
    policy: crate::board::ExecutionPolicy,
) -> Decision {
    match principal {
        Principal::Local => Decision::Allow,
        Principal::Automation { .. } | Principal::Paired { .. } | Principal::Agent { .. }
            if policy.allows_automation() =>
        {
            Decision::Allow
        }
        // An assistant (T-2047) executes only behind its starts switch, and
        // then no further than automation: a ticket that waits for the
        // keyboard waits for it whatever the switch says.
        Principal::Assistant { starts: true, .. } if policy.allows_automation() => Decision::Allow,
        Principal::Automation { .. }
        | Principal::Agent { .. }
        | Principal::Remote { .. }
        | Principal::Paired { .. }
        | Principal::Peer { .. }
        | Principal::Assistant { .. } => {
            Decision::Deny { reason: "execution requires the owner at the keyboard".into() }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    macro_rules! setup_access {
        ($name:ident, $principal:expr, $denied:expr) => {
            #[test]
            fn $name() {
                let ticket = Resource::Ticket { id: ulid::Ulid::nil() };
                assert_eq!(
                    authorize(&$principal, &Action::ResolveSetup, &ticket).denied(),
                    $denied
                );
            }
        };
    }
    setup_access!(setup_local, Principal::Local, false);
    setup_access!(setup_agent, Principal::Agent { session: uuid::Uuid::nil() }, true);
    setup_access!(setup_remote, Principal::Remote { member: "m".into() }, true);
    setup_access!(setup_peer, Principal::Peer { board: "b".into() }, true);
    setup_access!(setup_rule, Principal::Automation { rule: "a".into() }, true);
    setup_access!(setup_assistant, assistant_of(true, true, true, true), true);
    setup_access!(setup_phone, Principal::Paired { device: "d".into(), grant: "g".into() }, true);

    /// T-1532: laying another board's structure is the local person's
    /// alone: no agent, paired phone, teammate, peer or rule of the daemon.
    #[test]
    fn laying_a_structure_is_the_local_persons_alone() {
        let action = Action::LayStructure;
        assert_eq!(authorize(&Principal::Local, &action, &Resource::Board), Decision::Allow);
        for p in [
            Principal::Agent { session: uuid::Uuid::nil() },
            Principal::Automation { rule: "x".into() },
            Principal::Peer { board: "b".into() },
            Principal::Remote { member: "m".into() },
            Principal::Paired { device: "device".into(), grant: "grant".into() },
        ] {
            assert!(authorize(&p, &action, &Resource::Board).denied(), "{p:?}");
        }
    }

    /// T-1994: restarting the board, or installing a release onto it, is
    /// the person's, at the keyboard or on their paired device, and on the
    /// board as a whole: no agent, rule, teammate or peer reaches it.
    #[test]
    fn restarting_mesimon_is_the_persons_alone() {
        let action = Action::RestartHost;
        let paired = Principal::Paired { device: "device".into(), grant: "grant".into() };
        for p in [&Principal::Local, &paired] {
            assert_eq!(authorize(p, &action, &Resource::Board), Decision::Allow, "{p:?}");
        }
        let ticket = Resource::Ticket { id: ulid::Ulid::nil() };
        assert!(authorize(&paired, &action, &ticket).denied(), "the board, never one ticket");
        for p in [
            Principal::Agent { session: uuid::Uuid::nil() },
            Principal::Automation { rule: "x".into() },
            Principal::Peer { board: "b".into() },
            Principal::Remote { member: "m".into() },
        ] {
            assert!(authorize(&p, &action, &Resource::Board).denied(), "{p:?}");
        }
    }

    /// T-1612: the seat's commands (link a computer, claim, confirm,
    /// release, take an agent over) are the local person's alone, on any
    /// resource: no agent (the crown is one), rule, paired phone, teammate
    /// or peer reaches them by any grant.
    #[test]
    fn the_seat_is_the_local_persons_alone() {
        use crate::command::Command;
        let t = ulid::Ulid::new();
        let commands = [
            Command::TeamMintLink,
            Command::TeamClaimLink { code: "LINK-x".into(), allow_empty_repo: true },
            Command::TeamConfirmLink { device: "00".repeat(16) },
            Command::TeamReleaseSeatDevice { device: "00".repeat(16) },
            Command::SpawnSessionTakeover {
                ticket: t,
                kind: crate::board::SessionKind::Claude,
                submit_prompt: false,
                plan: false,
            },
        ];
        for command in &commands {
            let meta = command.meta();
            assert_eq!(meta.action, Action::Seat, "{}", command.wire_name());
            assert!(meta.logged, "{}", command.wire_name());
            assert!(!crate::mcp::agent_allows(command), "{}", command.wire_name());
            for resource in [Resource::Board, Resource::Ticket { id: t }] {
                assert_eq!(authorize(&Principal::Local, &meta.action, &resource), Decision::Allow);
                for p in [
                    Principal::Agent { session: uuid::Uuid::nil() },
                    Principal::Automation { rule: "x".into() },
                    Principal::Paired { device: "device".into(), grant: "grant".into() },
                    Principal::Remote { member: "m".into() },
                    Principal::Peer { board: "b".into() },
                ] {
                    assert!(
                        authorize(&p, &meta.action, &resource).denied(),
                        "{} by {p:?}",
                        command.wire_name()
                    );
                }
            }
        }
    }

    /// T-1573 (R4, E1, E28) & T-1755: a proposal is the crown's alone, and
    /// deciding or undoing one is the person's — at the keyboard on any
    /// resource, or on a paired device scoped to one ticket — while no worker,
    /// crown, teammate, rule or peer reaches `ApplySetup`, and `Paired` gains
    /// neither `Resource::Board` nor `Mutate`/`LayStructure`/`Seat`.
    #[test]
    fn a_setup_proposal_is_the_crowns_and_its_apply_the_owners() {
        let paired = Principal::Paired { device: "device".into(), grant: "grant".into() };
        let non_owners = [
            Principal::Automation { rule: "x".into() },
            Principal::Remote { member: "m".into() },
            Principal::Peer { board: "b".into() },
        ];
        let crowned = Action::ProposeSetup { crown: true };
        assert_eq!(authorize(&agent(), &crowned, &Resource::Board), Decision::Allow);
        assert!(
            authorize(&agent(), &Action::ProposeSetup { crown: false }, &Resource::Board).denied()
        );
        let t = ulid::Ulid::new();
        let ticket = Resource::Ticket { id: t };
        assert!(authorize(&agent(), &crowned, &ticket).denied());
        for p in non_owners.iter().chain([&paired, &Principal::Local]) {
            assert!(authorize(p, &crowned, &Resource::Board).denied(), "{p:?}");
        }
        assert_eq!(authorize(&paired, &Action::ApplySetup, &ticket), Decision::Allow);
        for non_ticket in [
            Resource::Board,
            Resource::Column { name: "TODO".into() },
            Resource::Session { id: uuid::Uuid::nil() },
        ] {
            assert_eq!(
                authorize(&Principal::Local, &Action::ApplySetup, &non_ticket),
                Decision::Allow
            );
            assert!(
                authorize(&paired, &Action::ApplySetup, &non_ticket).denied(),
                "paired ApplySetup must stay ticket-scoped: {non_ticket:?}"
            );
        }
        assert_eq!(authorize(&Principal::Local, &Action::ApplySetup, &ticket), Decision::Allow);
        for action in [
            Action::Mutate,
            Action::LayStructure,
            Action::Seat,
            Action::ImportContent,
            Action::HoldFromTrain { crown: false },
            Action::HoldFromTrain { crown: true },
        ] {
            assert!(authorize(&paired, &action, &ticket).denied(), "{action:?}");
            assert!(authorize(&paired, &action, &Resource::Board).denied(), "{action:?}");
        }
        for resource in [
            Resource::Board,
            ticket,
            Resource::Column { name: "TODO".into() },
            Resource::Session { id: uuid::Uuid::nil() },
        ] {
            for p in non_owners.iter().chain([&agent()]) {
                assert!(
                    authorize(p, &Action::ApplySetup, &resource).denied(),
                    "{p:?} {resource:?}"
                );
            }
        }
    }

    fn agent() -> Principal {
        Principal::Agent { session: uuid::Uuid::nil() }
    }
    fn automation() -> Principal {
        Principal::Automation { rule: "automove".into() }
    }
    fn remote() -> Principal {
        Principal::Remote { member: "Dana".into() }
    }

    #[test]
    fn paired_authority_is_limited_to_reads_and_existing_prompts() {
        let paired = Principal::Paired { device: "device".into(), grant: "grant".into() };
        let session = Resource::Session { id: uuid::Uuid::nil() };
        let ticket = Resource::Ticket { id: ulid::Ulid::nil() };
        assert_eq!(authorize(&paired, &Action::AnswerHand, &ticket), Decision::Allow);
        for by in [Principal::Local, agent(), remote(), automation()] {
            assert!(authorize(&by, &Action::AnswerHand, &ticket).denied());
        }
        for elsewhere in [&session, &Resource::Board] {
            assert!(authorize(&paired, &Action::AnswerHand, elsewhere).denied());
        }
        assert_eq!(authorize(&paired, &Action::PromptExisting, &session), Decision::Allow);
        assert_eq!(authorize(&paired, &Action::ApproveExisting, &session), Decision::Allow);
        for by in [agent(), remote(), automation()] {
            assert!(authorize(&by, &Action::ApproveExisting, &session).denied());
        }
        assert!(authorize(&paired, &Action::ApproveExisting, &Resource::Board).denied());
        assert_eq!(authorize(&paired, &Action::Read, &session), Decision::Allow);
        for by in [agent(), remote(), automation()] {
            assert!(authorize(&by, &Action::PromptExisting, &session).denied());
        }
        for resource in [
            session,
            Resource::Board,
            Resource::Ticket { id: ulid::Ulid::nil() },
            Resource::Column { name: "TODO".into() },
        ] {
            assert!(authorize(&paired, &Action::Mutate, &resource).denied());
            assert!(authorize(&paired, &Action::ImportContent, &resource).denied());
        }
        assert!(authorize(&paired, &Action::PromptExisting, &Resource::Board).denied());
        assert!(authorize_execution(&paired, crate::board::ExecutionPolicy::OwnerOnly).denied());
    }

    /// The train hold (T-919) is the owner's and the crown's, on a ticket,
    /// and nobody else's: not a worker's (the same agent principal, uncrowned),
    /// not a paired phone's, a teammate's, a linked board's or the daemon's
    /// own rules', whatever `Mutate` they hold elsewhere.
    #[test]
    fn the_train_hold_is_the_owners_and_the_crowns_alone() {
        let ticket = Resource::Ticket { id: ulid::Ulid::nil() };
        let paired = Principal::Paired { device: "device".into(), grant: "grant".into() };
        let peer = Principal::Peer { board: "other".into() };
        for crown in [false, true] {
            let hold = Action::HoldFromTrain { crown };
            assert_eq!(authorize(&Principal::Local, &hold, &ticket), Decision::Allow);
            assert_eq!(authorize(&agent(), &hold, &ticket).denied(), !crown);
            for by in [&paired, &remote(), &automation(), &peer] {
                assert!(authorize(by, &hold, &ticket).denied(), "{by:?} held a ticket");
            }
            for elsewhere in [
                Resource::Board,
                Resource::Column { name: "TODO".into() },
                Resource::Session { id: uuid::Uuid::nil() },
            ] {
                assert!(authorize(&Principal::Local, &hold, &elsewhere).denied());
                assert!(authorize(&agent(), &hold, &elsewhere).denied());
            }
        }
        // The worker's generic `Mutate` on a ticket is not the hold.
        assert_eq!(authorize(&agent(), &Action::Mutate, &ticket), Decision::Allow);
        assert!(authorize(&agent(), &Action::HoldFromTrain { crown: false }, &ticket).denied());
    }

    /// The phone starts an agent on one ticket (T-498) and gains nothing a
    /// ticket `Mutate` would carry: no move, no rename, no merge. A ticket
    /// whose words came from outside still starts only at the keyboard.
    #[test]
    fn starting_an_agent_is_the_owners_and_only_on_a_ticket() {
        use crate::board::ExecutionPolicy::{LocalAutomation, OwnerOnly};
        let paired = Principal::Paired { device: "device".into(), grant: "grant".into() };
        let ticket = Resource::Ticket { id: ulid::Ulid::nil() };
        for owner in [&Principal::Local, &paired] {
            assert_eq!(authorize(owner, &Action::StartAgent, &ticket), Decision::Allow);
            for elsewhere in [
                Resource::Board,
                Resource::Column { name: "TODO".into() },
                Resource::Session { id: uuid::Uuid::nil() },
            ] {
                assert!(authorize(owner, &Action::StartAgent, &elsewhere).denied());
            }
        }
        for by in [agent(), remote(), automation()] {
            assert!(authorize(&by, &Action::StartAgent, &ticket).denied());
        }
        assert!(authorize(&paired, &Action::Mutate, &ticket).denied());
        assert_eq!(authorize_execution(&paired, LocalAutomation), Decision::Allow);
        assert!(authorize_execution(&paired, OwnerOnly).denied());
    }

    /// The phone writes a ticket's notes (T-532) and gains nothing a ticket
    /// `Mutate` would carry: no move, no rename, no merge.
    #[test]
    fn writing_a_note_is_the_owners_and_only_on_a_ticket() {
        let paired = Principal::Paired { device: "device".into(), grant: "grant".into() };
        let ticket = Resource::Ticket { id: ulid::Ulid::nil() };
        for owner in [&Principal::Local, &paired] {
            assert_eq!(authorize(owner, &Action::Annotate, &ticket), Decision::Allow);
            for elsewhere in [
                Resource::Board,
                Resource::Column { name: "TODO".into() },
                Resource::Session { id: uuid::Uuid::nil() },
            ] {
                assert!(authorize(owner, &Action::Annotate, &elsewhere).denied());
            }
        }
        for by in [agent(), remote(), automation()] {
            assert!(authorize(&by, &Action::Annotate, &ticket).denied());
        }
        assert!(authorize(&paired, &Action::Mutate, &ticket).denied());
    }

    /// The phone files a ticket into a column (T-497) and gains nothing a
    /// column `Mutate` would carry: no move, no column prompt, no edit.
    #[test]
    fn filing_a_ticket_is_the_owners_and_only_into_a_column() {
        let paired = Principal::Paired { device: "device".into(), grant: "grant".into() };
        let column = Resource::Column { name: "TODO".into() };
        for owner in [&Principal::Local, &paired] {
            assert_eq!(authorize(owner, &Action::FileTicket, &column), Decision::Allow);
            for elsewhere in [
                Resource::Board,
                Resource::Ticket { id: ulid::Ulid::nil() },
                Resource::Session { id: uuid::Uuid::nil() },
            ] {
                assert!(authorize(owner, &Action::FileTicket, &elsewhere).denied());
            }
        }
        for by in [agent(), remote(), automation()] {
            assert!(authorize(&by, &Action::FileTicket, &column).denied());
        }
        assert!(authorize(&paired, &Action::Mutate, &column).denied());
    }

    /// The phone's card edits (T-530): a move, a title and a tag on one
    /// ticket, a move into a column, and nothing a `Mutate` would add. For
    /// everyone else each edit is answered exactly as `Mutate` is, so the
    /// movers `place_ticket` serves keep the rules they had.
    #[test]
    fn a_phone_moves_renames_and_tags_one_ticket_and_others_keep_mutate() {
        let paired = Principal::Paired { device: "device".into(), grant: "grant".into() };
        let ticket = Resource::Ticket { id: ulid::Ulid::nil() };
        let column = Resource::Column { name: "DONE".into() };
        let session = Resource::Session { id: uuid::Uuid::nil() };
        let edits = [
            Action::MoveTicket,
            Action::RenameTicket,
            Action::TagTicket,
            Action::ChooseWorkspace,
            Action::ArchiveTicket,
        ];
        for edit in &edits {
            assert_eq!(authorize(&paired, edit, &ticket), Decision::Allow, "{edit:?}");
            for elsewhere in [Resource::Board, session.clone()] {
                assert!(authorize(&paired, edit, &elsewhere).denied(), "{edit:?}");
            }
        }
        assert_eq!(authorize(&paired, &Action::MoveTicket, &column), Decision::Allow);
        assert!(authorize(&paired, &Action::RenameTicket, &column).denied());
        assert!(authorize(&paired, &Action::TagTicket, &column).denied());
        assert!(authorize(&paired, &Action::ChooseWorkspace, &column).denied());
        assert!(authorize(&paired, &Action::ArchiveTicket, &column).denied());
        for resource in [&ticket, &column] {
            assert!(authorize(&paired, &Action::Mutate, resource).denied());
        }
        for by in [Principal::Local, agent(), remote(), automation()] {
            for edit in &edits {
                for resource in [&ticket, &column, &Resource::Board, &session] {
                    assert_eq!(
                        authorize(&by, edit, resource),
                        authorize(&by, &Action::Mutate, resource),
                        "{by:?} {edit:?} {resource:?}"
                    );
                }
            }
        }
    }

    /// The phone parks one agent session (T-1090) and gains nothing a
    /// session `Mutate` would add; for everyone else the park is answered
    /// exactly as `Mutate` is, so an agent still never reaches a session.
    #[test]
    fn a_phone_parks_one_session_and_others_keep_mutate() {
        let paired = Principal::Paired { device: "device".into(), grant: "grant".into() };
        let session = Resource::Session { id: uuid::Uuid::nil() };
        let elsewhere = [
            Resource::Board,
            Resource::Ticket { id: ulid::Ulid::nil() },
            Resource::Column { name: "TODO".into() },
        ];
        assert_eq!(authorize(&paired, &Action::ParkAgent, &session), Decision::Allow);
        for resource in &elsewhere {
            assert!(authorize(&paired, &Action::ParkAgent, resource).denied(), "{resource:?}");
        }
        assert!(authorize(&paired, &Action::Mutate, &session).denied());
        assert!(authorize(&agent(), &Action::ParkAgent, &session).denied());
        for by in [Principal::Local, agent(), remote(), automation()] {
            for resource in elsewhere.iter().chain([&session]) {
                assert_eq!(
                    authorize(&by, &Action::ParkAgent, resource),
                    authorize(&by, &Action::Mutate, resource),
                    "{by:?} {resource:?}"
                );
            }
        }
    }

    /// The phone's key bar (T-1208) reaches one session and nothing a
    /// session `Mutate` would add; for everyone else a key press is answered
    /// exactly as `Mutate` is, so an agent never presses keys in a pane.
    #[test]
    fn a_phone_presses_keys_in_one_session_and_others_keep_mutate() {
        let paired = Principal::Paired { device: "device".into(), grant: "grant".into() };
        let session = Resource::Session { id: uuid::Uuid::nil() };
        let elsewhere = [
            Resource::Board,
            Resource::Ticket { id: ulid::Ulid::nil() },
            Resource::Column { name: "TODO".into() },
        ];
        assert_eq!(authorize(&paired, &Action::PressKeys, &session), Decision::Allow);
        for resource in &elsewhere {
            assert!(authorize(&paired, &Action::PressKeys, resource).denied(), "{resource:?}");
        }
        assert!(authorize(&agent(), &Action::PressKeys, &session).denied());
        for by in [Principal::Local, agent(), remote(), automation()] {
            for resource in elsewhere.iter().chain([&session]) {
                assert_eq!(
                    authorize(&by, &Action::PressKeys, resource),
                    authorize(&by, &Action::Mutate, resource),
                    "{by:?} {resource:?}"
                );
            }
        }
    }

    /// The crown is the owner's to give (T-1182): the keyboard and the
    /// paired phone, on a ticket, and nobody else on anything, though an
    /// agent's and a teammate's `Mutate` on a ticket is allowed.
    #[test]
    fn only_the_owner_crowns_a_ticket() {
        let paired = Principal::Paired { device: "device".into(), grant: "grant".into() };
        let ticket = Resource::Ticket { id: ulid::Ulid::nil() };
        let elsewhere = [
            Resource::Board,
            Resource::Column { name: "TODO".into() },
            Resource::Session { id: uuid::Uuid::nil() },
        ];
        for by in [Principal::Local, paired.clone()] {
            assert_eq!(authorize(&by, &Action::CrownTicket, &ticket), Decision::Allow);
            for resource in &elsewhere {
                assert!(authorize(&by, &Action::CrownTicket, resource).denied(), "{resource:?}");
            }
        }
        assert!(authorize(&paired, &Action::Mutate, &ticket).denied());
        for by in [agent(), remote(), automation()] {
            assert_eq!(authorize(&by, &Action::Mutate, &ticket), Decision::Allow, "{by:?}");
            assert!(authorize(&by, &Action::CrownTicket, &ticket).denied(), "{by:?}");
        }
    }

    fn assistant(notes: bool, starts: bool) -> Principal {
        assistant_with(notes, starts, false)
    }

    fn assistant_with(notes: bool, starts: bool, crown: bool) -> Principal {
        assistant_of(notes, starts, crown, false)
    }

    fn assistant_of(notes: bool, starts: bool, crown: bool, hands: bool) -> Principal {
        Principal::Assistant {
            assistant: "01A".into(),
            grant: "grant".into(),
            name: "Claude".into(),
            notes,
            starts,
            crown,
            hands,
        }
    }

    #[test]
    fn only_the_exact_phone_manages_push() {
        let own = Resource::PhoneGrant { device: "a".into(), grant: "one".into() };
        let phone = |d: &str, g: &str| Principal::Paired { device: d.into(), grant: g.into() };
        assert_eq!(authorize(&phone("a", "one"), &Action::ManagePhonePush, &own), Decision::Allow);
        for p in [
            phone("b", "one"),
            phone("a", "two"),
            Principal::Local,
            assistant_of(true, true, true, true),
            agent(),
            automation(),
            remote(),
            Principal::Peer { board: "p".into() },
        ] {
            assert!(authorize(&p, &Action::ManagePhonePush, &own).denied());
        }
        assert!(authorize(&phone("a", "one"), &Action::ManagePhonePush, &Resource::Board).denied());
        assert!(authorize(&phone("a", "one"), &Action::Mutate, &own).denied());
    }

    /// Every action there is. The match is exhaustive, so a new action does
    /// not compile until it is listed here and so judged for an assistant.
    fn every_action() -> Vec<Action> {
        use Action::*;
        let all = vec![
            ManagePhonePush,
            ReportPresence,
            Read,
            ReadWords,
            SampleAgent { crown: true },
            SampleAgent { crown: false },
            Mutate,
            LowerHand,
            AnswerHand,
            ImportContent,
            LayStructure,
            Seat,
            ResolveSetup,
            PromptExisting,
            ApproveExisting,
            FileTicket,
            StartAgent,
            MoveTicket,
            RenameTicket,
            TagTicket,
            ChooseWorkspace,
            ArchiveTicket,
            ParkAgent,
            CrownTicket,
            PressKeys,
            Annotate,
            HoldFromTrain { crown: true },
            HoldFromTrain { crown: false },
            ProposeSetup { crown: true },
            ProposeSetup { crown: false },
            ApplySetup,
            RestartHost,
            CloseTerminal,
            SetPrAside,
            RecheckWarning,
            AskCrown,
            ReadCrownHand,
            AnswerCrownHand,
        ];
        for a in &all {
            match a {
                Read
                | ReadWords
                | SampleAgent { .. }
                | Mutate
                | LowerHand
                | AnswerHand
                | ManagePhonePush
                | ReportPresence
                | ImportContent
                | LayStructure
                | Seat
                | ResolveSetup
                | PromptExisting
                | ApproveExisting
                | FileTicket
                | StartAgent
                | MoveTicket
                | RenameTicket
                | TagTicket
                | ChooseWorkspace
                | ArchiveTicket
                | ParkAgent
                | CrownTicket
                | PressKeys
                | Annotate
                | HoldFromTrain { .. }
                | ProposeSetup { .. }
                | ApplySetup
                | RestartHost
                | CloseTerminal
                | SetPrAside
                | RecheckWarning
                | AskCrown
                | ReadCrownHand
                | AnswerCrownHand => {}
            }
        }
        all
    }

    /// The assistant floor (T-2047, T-2050, T-2062, T-2066): with every
    /// switch on it reads the board and a ticket's words, files a ticket
    /// into a column, starts an agent on a ticket, sends words for the
    /// crown's ticket and reads and answers the crown's hands there, and
    /// does nothing else, on any resource. Filing comes with the
    /// connection; a start, the crown's words and its hands only behind
    /// their own switches, none of which gives another's.
    #[test]
    fn an_assistant_reads_files_starts_and_asks_the_crown_and_nothing_else() {
        let resources = [
            Resource::Board,
            Resource::Ticket { id: ulid::Ulid::nil() },
            Resource::Column { name: "TODO".into() },
            Resource::Session { id: uuid::Uuid::nil() },
        ];
        for bits in 0..16u8 {
            let (notes, starts, crown) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
            let hands = bits & 8 != 0;
            let by = assistant_of(notes, starts, crown, hands);
            for action in every_action() {
                for resource in &resources {
                    let allowed = match (&action, resource) {
                        (Action::Read, Resource::Session { .. }) => false,
                        (Action::Read, _) => true,
                        (Action::ReadWords, Resource::Ticket { .. }) => notes,
                        (Action::FileTicket, Resource::Column { .. }) => true,
                        (Action::StartAgent, Resource::Ticket { .. }) => starts,
                        (Action::AskCrown, Resource::Ticket { .. }) => crown,
                        (
                            Action::ReadCrownHand | Action::AnswerCrownHand,
                            Resource::Ticket { .. },
                        ) => hands,
                        _ => false,
                    };
                    assert_eq!(
                        !authorize(&by, &action, resource).denied(),
                        allowed,
                        "{action:?} on {resource:?} with notes {notes}, starts {starts}, crown \
                         {crown}, hands {hands}"
                    );
                }
            }
        }
    }

    /// Words for the crown this way are a connected assistant's alone
    /// (T-2062): every other requester has its own road, and none gains
    /// this one from any grant.
    #[test]
    fn asking_the_crown_is_an_assistants_alone() {
        let ticket = Resource::Ticket { id: ulid::Ulid::nil() };
        let paired = Principal::Paired { device: "device".into(), grant: "grant".into() };
        let peer = Principal::Peer { board: "b".into() };
        for by in [Principal::Local, paired, agent(), remote(), automation(), peer] {
            assert!(authorize(&by, &Action::AskCrown, &ticket).denied(), "{by:?}");
        }
        // And the crown switch gives a start nothing: waking a sleeping
        // crown is the starts switch's, on the execution floor.
        use crate::board::ExecutionPolicy::LocalAutomation;
        assert!(authorize_execution(&assistant_with(true, false, true), LocalAutomation).denied());
    }

    /// The crown's hands this way are a connected assistant's alone
    /// (T-2066), behind their own switch: no other requester reads or
    /// answers them through it, the phone's `AnswerHand` is not an
    /// assistant's, and the switch wakes no sleeping crown by itself.
    #[test]
    fn the_crowns_hands_are_an_assistants_alone_behind_their_own_switch() {
        let ticket = Resource::Ticket { id: ulid::Ulid::nil() };
        let paired = Principal::Paired { device: "device".into(), grant: "grant".into() };
        let peer = Principal::Peer { board: "b".into() };
        for by in [Principal::Local, paired, agent(), remote(), automation(), peer] {
            for action in [Action::ReadCrownHand, Action::AnswerCrownHand] {
                assert!(authorize(&by, &action, &ticket).denied(), "{by:?} {action:?}");
            }
        }
        let hands = assistant_of(false, false, false, true);
        assert_eq!(authorize(&hands, &Action::ReadCrownHand, &ticket), Decision::Allow);
        assert_eq!(authorize(&hands, &Action::AnswerCrownHand, &ticket), Decision::Allow);
        for action in [Action::AnswerHand, Action::LowerHand, Action::AskCrown, Action::ApplySetup]
        {
            assert!(authorize(&hands, &action, &ticket).denied(), "{action:?}");
        }
        // Every other switch on gives neither.
        let rest = assistant_of(true, true, true, false);
        assert!(authorize(&rest, &Action::ReadCrownHand, &ticket).denied());
        assert!(authorize(&rest, &Action::AnswerCrownHand, &ticket).denied());
        use crate::board::ExecutionPolicy::LocalAutomation;
        assert!(authorize_execution(&hands, LocalAutomation).denied());
    }

    /// A ticket's words are the same read as the ticket for everyone else.
    #[test]
    fn reading_words_is_reading_for_every_other_principal() {
        let ticket = Resource::Ticket { id: ulid::Ulid::nil() };
        let paired = Principal::Paired { device: "device".into(), grant: "grant".into() };
        for by in [Principal::Local, paired, agent(), remote(), automation()] {
            assert_eq!(
                authorize(&by, &Action::ReadWords, &ticket),
                authorize(&by, &Action::Read, &ticket),
                "{by:?}"
            );
        }
        assert!(
            authorize(&Principal::Peer { board: "b".into() }, &Action::ReadWords, &ticket).denied()
        );
    }

    /// The execution floor holds for an assistant: never without its starts
    /// switch, and never on a ticket that waits for the keyboard.
    #[test]
    fn an_assistant_never_executes_a_ticket_that_waits_for_the_owner() {
        use crate::board::ExecutionPolicy::{LocalAutomation, OwnerOnly};
        for (notes, starts) in [(false, false), (true, false), (false, true), (true, true)] {
            let by = assistant(notes, starts);
            assert!(authorize_execution(&by, OwnerOnly).denied());
            assert_eq!(!authorize_execution(&by, LocalAutomation).denied(), starts);
        }
    }

    /// The teammate floor (T-215): like an agent on sessions and the board's
    /// shape, like a person on tickets. Never an importer, never a starter.
    #[test]
    fn a_teammate_edits_tickets_and_nothing_else() {
        let session = Resource::Session { id: uuid::Uuid::nil() };
        assert!(authorize(&remote(), &Action::Read, &session).denied());
        assert!(authorize(&remote(), &Action::Mutate, &session).denied());
        assert!(authorize(&remote(), &Action::Mutate, &Resource::Board).denied());
        assert_eq!(authorize(&remote(), &Action::Read, &Resource::Board), Decision::Allow);
        assert_eq!(
            authorize(&remote(), &Action::Mutate, &Resource::Ticket { id: ulid::Ulid::nil() }),
            Decision::Allow
        );
        assert_eq!(
            authorize(&remote(), &Action::Mutate, &Resource::Column { name: "TODO".into() }),
            Decision::Allow
        );
        assert!(authorize(
            &remote(),
            &Action::ImportContent,
            &Resource::Column { name: "TODO".into() }
        )
        .denied());
        use crate::board::ExecutionPolicy::{LocalAutomation, OwnerOnly};
        assert!(authorize_execution(&remote(), OwnerOnly).denied());
        assert!(authorize_execution(&remote(), LocalAutomation).denied());
    }

    #[test]
    fn owner_only_execution_never_inherits_automation_authority() {
        use crate::board::ExecutionPolicy::{LocalAutomation, OwnerOnly};
        assert_eq!(authorize_execution(&Principal::Local, OwnerOnly), Decision::Allow);
        assert_eq!(authorize_execution(&automation(), LocalAutomation), Decision::Allow);
        assert!(authorize_execution(&automation(), OwnerOnly).denied());
        assert!(authorize_execution(&agent(), OwnerOnly).denied());
        // T-613: the crown's merge takes the train's road and its floor.
        assert_eq!(authorize_execution(&agent(), LocalAutomation), Decision::Allow);
    }

    #[test]
    fn import_requires_local_owner_and_destination_column() {
        let destination = Resource::Column { name: "TODO".into() };
        assert_eq!(
            authorize(&Principal::Local, &Action::ImportContent, &destination),
            Decision::Allow
        );
        for by in [agent(), automation()] {
            assert!(authorize(&by, &Action::ImportContent, &destination).denied());
        }
        for resource in [
            Resource::Board,
            Resource::Ticket { id: ulid::Ulid::nil() },
            Resource::Session { id: uuid::Uuid::nil() },
        ] {
            assert!(authorize(&Principal::Local, &Action::ImportContent, &resource).denied());
        }
    }

    #[test]
    fn v01_allows_local() {
        assert_eq!(
            authorize(&Principal::Local, &Action::Mutate, &Resource::Board),
            Decision::Allow
        );
        assert_eq!(
            authorize(
                &Principal::Local,
                &Action::Mutate,
                &Resource::Session { id: uuid::Uuid::nil() }
            ),
            Decision::Allow
        );
    }

    /// Automation is what `automove` and hook ingestion run as. Restricting it
    /// here would break the board moving itself, which is a feature; what keeps
    /// it honest is the guard set in `place_ticket`, not this function.
    #[test]
    fn automation_is_allowed_and_restrained_elsewhere() {
        assert_eq!(authorize(&automation(), &Action::Mutate, &Resource::Board), Decision::Allow);
        assert_eq!(
            authorize(&automation(), &Action::Mutate, &Resource::Session { id: uuid::Uuid::nil() }),
            Decision::Allow
        );
    }

    /// The permanent floor. If this test is ever edited to pass, the change is
    /// to the product's security posture.
    #[test]
    fn an_agent_never_touches_a_session() {
        let s = Resource::Session { id: uuid::Uuid::nil() };
        assert!(authorize(&agent(), &Action::Read, &s).denied());
        assert!(authorize(&agent(), &Action::Mutate, &s).denied());
    }

    /// T-973: the crown's sample is the one session read, and only on the
    /// daemon's word that the crown started that agent.
    #[test]
    fn only_the_crown_samples_an_agent_it_started() {
        let s = Resource::Session { id: uuid::Uuid::nil() };
        let t = Resource::Ticket { id: ulid::Ulid::nil() };
        let yes = Action::SampleAgent { crown: true };
        let no = Action::SampleAgent { crown: false };
        assert_eq!(authorize(&agent(), &yes, &s), Decision::Allow);
        assert!(authorize(&agent(), &no, &s).denied());
        assert!(authorize(&agent(), &yes, &t).denied(), "a session, nothing else");
        for p in [Principal::Local, Principal::Automation { rule: "x".into() }] {
            assert!(authorize(&p, &yes, &s).denied(), "{p:?}");
        }
        // The floor is unchanged for every other action.
        assert!(authorize(&agent(), &Action::Read, &s).denied());
    }

    #[test]
    fn an_agent_cannot_mutate_the_board_itself() {
        assert!(authorize(&agent(), &Action::Mutate, &Resource::Board).denied());
        assert_eq!(authorize(&agent(), &Action::Read, &Resource::Board), Decision::Allow);
    }

    #[test]
    fn an_agent_may_move_a_ticket_between_columns() {
        let t = Resource::Ticket { id: ulid::Ulid::nil() };
        let c = Resource::Column { name: "REVIEW".into() };
        assert_eq!(authorize(&agent(), &Action::Mutate, &t), Decision::Allow);
        assert_eq!(authorize(&agent(), &Action::Mutate, &c), Decision::Allow);
    }

    #[test]
    fn denials_say_why() {
        let Decision::Deny { reason } =
            authorize(&agent(), &Action::Read, &Resource::Session { id: uuid::Uuid::nil() })
        else {
            panic!("expected a denial");
        };
        assert!(reason.contains("session"), "the reason is rendered to the agent: {reason}");
    }

    /// T-2030: the `!` terminal is the person's own shell, and only they, at
    /// this machine, end it: a ticket `Mutate` an agent or a teammate has
    /// does not reach it.
    #[test]
    fn only_the_person_at_the_machine_closes_a_terminal() {
        let ticket = Resource::Ticket { id: ulid::Ulid::nil() };
        let close = Action::CloseTerminal;
        assert_eq!(authorize(&Principal::Local, &close, &ticket), Decision::Allow);
        assert!(authorize(&Principal::Local, &close, &Resource::Board).denied());
        assert_eq!(authorize(&agent(), &Action::Mutate, &ticket), Decision::Allow);
        for principal in [
            agent(),
            automation(),
            remote(),
            Principal::Paired { device: "d".into(), grant: "g".into() },
            Principal::Peer { board: "b".into() },
        ] {
            assert!(authorize(&principal, &close, &ticket).denied(), "{principal:?}");
        }
    }

    /// T-2177: a warning's re-check launches the person's own CLI, so it
    /// is theirs at this machine and on the board alone. Neither `Read`
    /// (a phone, an agent, a teammate) nor `Mutate` (a rule) reaches it.
    #[test]
    fn only_the_person_at_the_machine_rechecks_a_warning() {
        use crate::command::Command;
        let command = Command::RecheckWarning { id: "forge:host:h".into(), attempt: 1 };
        let meta = command.meta();
        assert_eq!(
            (&meta.action, meta.logged, meta.subject),
            (&Action::RecheckWarning, false, None)
        );
        assert!(!crate::mcp::agent_allows(&command));
        assert_eq!(authorize(&Principal::Local, &meta.action, &Resource::Board), Decision::Allow);
        let ticket = Resource::Ticket { id: ulid::Ulid::nil() };
        assert!(authorize(&Principal::Local, &meta.action, &ticket).denied());
        for principal in [
            agent(),
            automation(),
            remote(),
            Principal::Paired { device: "d".into(), grant: "g".into() },
            Principal::Peer { board: "b".into() },
        ] {
            for resource in [Resource::Board, ticket.clone()] {
                assert!(authorize(&principal, &meta.action, &resource).denied(), "{principal:?}");
            }
        }
    }

    /// T-2055: setting a PR aside lifts a merge gate, so a ticket `Mutate` an
    /// agent, a teammate or a rule has does not reach it, nor does a crown.
    #[test]
    fn only_the_person_at_the_machine_sets_a_pr_aside() {
        use crate::command::Command;
        let id = ulid::Ulid::nil();
        let command = Command::SetPrAside { ticket: id, url: "u".into(), aside: true };
        let meta = command.meta();
        assert_eq!(
            (&meta.action, meta.logged, meta.subject),
            (&Action::SetPrAside, true, Some(id))
        );
        assert!(!crate::mcp::agent_allows(&command));
        let ticket = Resource::Ticket { id };
        assert_eq!(authorize(&Principal::Local, &meta.action, &ticket), Decision::Allow);
        assert!(authorize(&Principal::Local, &meta.action, &Resource::Board).denied());
        for principal in [
            agent(),
            automation(),
            remote(),
            Principal::Paired { device: "d".into(), grant: "g".into() },
            Principal::Peer { board: "b".into() },
        ] {
            assert!(authorize(&principal, &meta.action, &ticket).denied(), "{principal:?}");
        }
    }

    /// T-1952: the four queue commands (take, confirm, send and drop a
    /// queued ask) are authorized against the ticket they act on. Under
    /// `Mutate` that is neutral for the person at this machine, a rule, a
    /// linked board and a paired device, and it turns a refusal into an
    /// allowance for an agent and for a teammate. So naming the ticket is
    /// safe only while neither reaches the local chokepoint with these
    /// commands: the daemon's `handle` answers both before it (its own
    /// test), and the agent tier refuses all four here.
    #[test]
    fn a_queue_command_on_its_ticket_widens_only_for_principals_that_never_reach_it() {
        use crate::command::{Command, Deliver};
        let t = ulid::Ulid::new();
        let (board, ticket) = (Resource::Board, Resource::Ticket { id: t });
        let allowed = |p: &Principal, r: &Resource| !authorize(p, &Action::Mutate, r).denied();
        let paired = Principal::Paired { device: "device".into(), grant: "grant".into() };
        let peer = Principal::Peer { board: "b".into() };
        let remote = Principal::Remote { member: "m".into() };
        // (principal, on the board, on the ticket)
        for (p, on_board, on_ticket) in [
            (Principal::Local, true, true),
            (automation(), true, true),
            (peer, false, false),
            (paired, false, false),
            (agent(), false, true),
            (remote, false, true),
        ] {
            assert_eq!(allowed(&p, &board), on_board, "{p:?} on the board");
            assert_eq!(allowed(&p, &ticket), on_ticket, "{p:?} on the ticket");
        }
        for command in [
            Command::TakeQueuedAsk { ticket: t },
            Command::ConfirmQueuedAsk {
                ticket: t,
                text: "ask".into(),
                accept_plan: false,
                plan: false,
                deliver: Deliver::Idle,
            },
            Command::SendQueuedAsk { ticket: t, entry: None },
            Command::DropQueuedAsk { ticket: t, entry: None },
        ] {
            let meta = command.meta();
            assert_eq!(meta.action, Action::Mutate, "{}", command.wire_name());
            assert_eq!(meta.subject, Some(t), "{}", command.wire_name());
            assert!(!crate::mcp::agent_allows(&command), "{}", command.wire_name());
        }
    }
}
