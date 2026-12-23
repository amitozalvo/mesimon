//! T-2050: what an assistant files and starts, each exactly once, and the
//! two holds its work leaves for the owner. On the bed `tests` builds; a
//! restart is the daemon's own start again over the files it left.
use super::*;
use crate::server::agy_startup::Publication;
use mesimon_core::assistant::{Asked, OpStatus, Operation};

const OPS: &str = "assistant-ops.json";

fn op(reply: wire::Reply) -> Operation {
    match reply {
        wire::Reply::Operation(op) => op,
        other => panic!("not an operation: {other:?}"),
    }
}

fn file_ask(operation: uuid::Uuid, title: &str, description: &str) -> wire::Request {
    wire::Request::File {
        operation,
        title: title.into(),
        description: description.into(),
        column: None,
        tags: Vec::new(),
    }
}

impl Bed {
    fn file_op(&mut self, seat: &mut Seat, id: uuid::Uuid, title: &str) -> Operation {
        op(self.ask(seat, file_ask(id, title, "the words")))
    }
    fn start_op(&mut self, seat: &mut Seat, id: uuid::Uuid, ticket: ulid::Ulid) -> Operation {
        let ticket = self.key(ticket);
        op(self.ask(seat, wire::Request::Start { operation: id, ticket }))
    }
    fn status(&mut self, seat: &mut Seat, id: uuid::Uuid) -> Operation {
        op(self.ask(seat, wire::Request::Status { operation: id }))
    }
    /// A ticket with its own worktree whose cut never ends, so a start on
    /// it is taken and waits: `queued`.
    fn worktree_ticket(&mut self, title: &str) -> ulid::Ulid {
        let id = self.ticket(title, "the words");
        self.d.board.ticket_mut(id).unwrap().workspace = Some(WorkspaceStrategy::Worktree);
        self.d.tearing_down.insert(id);
        id
    }
    fn mark(&self, id: ulid::Ulid) -> mesimon_core::board::AssistantMark {
        self.d.board.ticket(id).unwrap().assistant.clone()
    }
    fn ledger(&self) -> serde_json::Value {
        let path = self.d.paths.state_dir.join(OPS);
        serde_json::from_slice(&std::fs::read(path).expect(OPS)).unwrap()
    }
    fn write_ledger(&self, ledger: &serde_json::Value) {
        std::fs::write(self.d.paths.state_dir.join(OPS), ledger.to_string()).unwrap();
    }
    /// The daemon stops and starts: what it held in memory of operations
    /// and of starts not yet launched is gone, and the file is read again.
    fn restart(&mut self) {
        self.d.control.assistants.ops = Default::default();
        self.d.pending_spawns.clear();
        self.d.assistant_ops_start();
    }
    /// The start's worktree is ready and its agent launched, as the start
    /// road does it: the reservation says a pane is asked for, the session
    /// takes the id the reservation planned and carries the start's
    /// operation, and the ledger hears of it.
    fn launched(&mut self, ticket: ulid::Ulid, operation: uuid::Uuid) -> uuid::Uuid {
        let id = self.spawned(ticket, operation, SessionKind::Claude);
        self.d.assistant_slots_settle(false);
        id
    }
    /// The pane was asked for and the session record pushed; the ledger has
    /// not heard which session it was.
    fn spawned(
        &mut self,
        ticket: ulid::Ulid,
        operation: uuid::Uuid,
        kind: SessionKind,
    ) -> uuid::Uuid {
        let id = self.d.assistant_planned(ticket, operation).expect("the start holds a slot");
        assert!(self.d.assistant_launching(ticket, operation));
        let mut rec = self.d.board.sessions[0].clone();
        rec.id = id;
        rec.kind = kind;
        rec.ticket = ticket;
        rec.pane_key = (kind != SessionKind::Agy).then(|| "0:%9".into());
        rec.set_state(SessionState::Running);
        rec.assistant = self.d.assistant_start_mark(ticket, operation);
        self.d.board.sessions.push(rec);
        self.d.pending_spawns.retain(|s| s.ticket != ticket);
        id
    }
    /// A live pane under the name `session` launches as.
    fn pane_alive(&mut self, session: uuid::Uuid, alive: bool) {
        let name = session.simple().to_string()[..16].to_string();
        if alive {
            self.d.pane_pids.insert(name, 4242);
        } else {
            self.d.pane_pids.remove(&name);
        }
    }
    /// A pane sample answered: exactly these sessions' panes are alive.
    fn panes_sampled(&mut self, alive: &[uuid::Uuid]) {
        let facts: Vec<mesimon_backend_tmux::PaneFacts> = alive
            .iter()
            .map(|id| mesimon_backend_tmux::PaneFacts {
                session_name: id.simple().to_string()[..16].to_string(),
                pane_pid: 4242,
                pane_dead: false,
                reaped: false,
                server_pid: 1,
                pane_id: "%1".into(),
                current_command: "claude".into(),
                attached: false,
                activity: None,
                title: String::new(),
            })
            .collect();
        self.d.absorb_pane_pids(&facts);
    }
    fn hold_stands(&self, id: ulid::Ulid) -> bool {
        store::load_ticket_by_key(&self.d.paths, &self.key(id)).unwrap().assistant.start_hold
            && self.mark(id).start_hold
    }
    fn session_mut(&mut self, id: uuid::Uuid) -> &mut SessionRecord {
        self.d.board.sessions.iter_mut().find(|s| s.id == id).unwrap()
    }
    /// A crown on a ticket of its own, with a seat that asks as it.
    fn crown(&mut self) -> (ulid::Ulid, uuid::Uuid) {
        let crown = self.ticket("Coordinate", "");
        let sid = uuid::Uuid::new_v4();
        let mut rec = self.d.board.sessions[0].clone();
        rec.id = sid;
        rec.ticket = crown;
        self.d.board.sessions.push(rec);
        self.d.board.crown = Some(crown);
        (crown, sid)
    }
}

fn refused(op: &Operation, reason: Refusal) -> bool {
    op.status == OpStatus::Refused && op.reason == Some(reason)
}

/// A filing lands once, quietly, under the assistant's name and with the
/// start hold; the same id again is the same ticket; the same id with other
/// content is refused and changes nothing; `status` says where it stands.
#[test]
fn a_filing_lands_once_and_the_same_id_is_answered_from_the_first() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", Switches::default());
    let before = b.d.board.tickets.len();
    let id = uuid::Uuid::new_v4();
    let first = b.file_op(&mut seat, id, "Fix the parser");
    assert_eq!((first.status, first.asked), (OpStatus::Applied, Some(Asked::File)));
    assert!(!first.existing);
    assert_eq!(first.column.as_deref(), Some("TODO"));
    assert_eq!(b.d.board.tickets.len(), before + 1);
    let t = b.d.board.tickets.last().unwrap().clone();
    assert_eq!(first.ticket.as_deref(), Some(t.short_key.as_str()));
    assert_eq!(t.title, "Fix the parser");
    let g = b.d.control.assistants.stored.grants[0].clone();
    assert_eq!(t.created_by, format!("assistant:{}", g.assistant));
    assert_eq!(
        (t.assistant.filed_by.as_str(), t.assistant.filed_name.as_str()),
        (g.assistant.as_str(), "Claude")
    );
    assert_eq!(t.assistant.operation, Some(id));
    assert!(t.assistant.start_hold && !t.assistant.merge_hold);
    assert_eq!(t.start_held_by(), Some("Claude"));
    assert!(b.d.board.sessions.iter().all(|s| s.ticket != t.id), "a filing starts nothing");

    // The same id, the same content: the first answer, and no second ticket.
    assert_eq!(b.file_op(&mut seat, id, "Fix the parser"), first);
    assert_eq!(b.status(&mut seat, id), first);
    assert_eq!(b.d.board.tickets.len(), before + 1);

    // The same id, other content, or another request altogether: refused,
    // and the first stands as it was.
    let other = b.file_op(&mut seat, id, "Something else");
    assert!(refused(&other, Refusal::Conflict), "{other:?}");
    let start = b.start_op(&mut seat, id, t.id);
    assert!(refused(&start, Refusal::Conflict), "{start:?}");
    assert_eq!(b.status(&mut seat, id), first);
    assert_eq!(b.d.board.tickets.len(), before + 1);

    // An id this Mac never saw is unknown: check, never repeat.
    let unknown = b.status(&mut seat, uuid::Uuid::new_v4());
    assert_eq!((unknown.status, unknown.asked), (OpStatus::Unknown, None));
    assert!(unknown.message.contains("could do it twice"), "{unknown:?}");

    // The record is on disk before the answer, with the grant, the board
    // and the content's fingerprint.
    let ledger = b.ledger();
    let kept = &ledger["ops"][0];
    assert_eq!(kept["id"], serde_json::json!(id));
    assert_eq!(kept["grant"], serde_json::json!(seat.grant));
    assert_eq!(kept["board"], serde_json::json!(b.d.control.stored.as_ref().unwrap().board));
    assert_eq!(kept["print"].as_str().unwrap().len(), 64);
    assert_eq!(kept["stand"], "applied");
    assert!(!ledger.to_string().contains("Fix the parser"), "a fingerprint, never the words");
}

/// A new id with the same ticket within a day names the first and files
/// nothing; past the day, by another assistant, or once the first was
/// deleted, it is a new ticket.
#[test]
fn an_identical_ticket_within_a_day_names_the_first() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", Switches::default());
    let first = b.file_op(&mut seat, uuid::Uuid::new_v4(), "Fix the parser");
    let count = b.d.board.tickets.len();

    let again_id = uuid::Uuid::new_v4();
    let again = b.file_op(&mut seat, again_id, "  Fix the parser ");
    assert_eq!(again.status, OpStatus::Applied);
    assert!(again.existing, "{again:?}");
    assert_eq!(again.ticket, first.ticket);
    assert_eq!(b.d.board.tickets.len(), count, "nothing new was filed");
    assert_eq!(b.status(&mut seat, again_id), again, "and the new id answers for itself");
    // A different description is a different ticket.
    let other = op(b.ask(&mut seat, file_ask(uuid::Uuid::new_v4(), "Fix the parser", "others")));
    assert!(!other.existing && other.ticket != first.ticket);
    let count = b.d.board.tickets.len();

    // Another assistant's identical ticket is its own.
    let mut second = b.connect_assistant("ChatGPT", Switches::default());
    let theirs = b.file_op(&mut second, uuid::Uuid::new_v4(), "Fix the parser");
    assert!(!theirs.existing && theirs.ticket != first.ticket);
    assert_eq!(b.d.board.tickets.len(), count + 1);
    assert_eq!(b.d.board.tickets.last().unwrap().assistant.filed_name, "ChatGPT");

    // A day and a minute later, the same words are a new ticket.
    let mut ledger = b.ledger();
    for kept in ledger["ops"].as_array_mut().unwrap() {
        let at = kept["at_ms"].as_u64().unwrap();
        kept["at_ms"] = (at - wire::SAME_TICKET_MS - 60_000).into();
    }
    b.write_ledger(&ledger);
    b.restart();
    let later = b.file_op(&mut seat, uuid::Uuid::new_v4(), "Fix the parser");
    assert!(!later.existing && later.ticket != first.ticket, "{later:?}");

    // And a first ticket the person deleted names nothing.
    let gone = b.d.board.ticket_by_key(later.ticket.as_deref().unwrap()).unwrap().id;
    let deleted = b.d.delete_ticket(gone, true);
    assert!(!matches!(deleted, Response::Err { .. }), "{deleted:?}");
    assert!(b.d.board.ticket(gone).is_none());
    let anew = b.file_op(&mut seat, uuid::Uuid::new_v4(), "Fix the parser");
    assert!(!anew.existing, "{anew:?}");
    assert!(b.d.board.ticket_by_key(anew.ticket.as_deref().unwrap()).is_some());
}

/// The daemon stops at each step of a filing and starts again: recorded and
/// not yet filed, filed and not yet recorded so, and long after the ledger
/// forgot. The ticket is on the board once whichever it was.
#[test]
fn a_filing_survives_a_restart_at_every_step() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", Switches::default());
    let count = b.d.board.tickets.len();

    // Step 1: the operation was written and the Mac stopped before the
    // ticket. Nothing was filed; the same request files it, once.
    let id = uuid::Uuid::new_v4();
    let done = b.file_op(&mut seat, id, "Fix the parser");
    let filed = b.d.board.ticket_by_key(done.ticket.as_deref().unwrap()).unwrap().id;
    b.d.board.tickets.retain(|t| t.id != filed);
    let mut ledger = b.ledger();
    ledger["ops"][0]["stand"] = "pending".into();
    ledger["ops"][0]["ticket"] = serde_json::Value::Null;
    b.write_ledger(&ledger);
    b.restart();
    let cut = b.status(&mut seat, id);
    assert_eq!(cut.status, OpStatus::Expired, "{cut:?}");
    assert!(cut.message.contains("nothing was filed"), "{cut:?}");
    assert_eq!(b.d.board.tickets.len(), count);
    let other = b.file_op(&mut seat, id, "Another title");
    assert!(refused(&other, Refusal::Conflict), "the id still names its request: {other:?}");
    let landed = b.file_op(&mut seat, id, "Fix the parser");
    assert_eq!(landed.status, OpStatus::Applied);
    assert_eq!(b.d.board.tickets.len(), count + 1);
    assert_eq!(b.file_op(&mut seat, id, "Fix the parser"), landed);
    assert_eq!(b.d.board.tickets.len(), count + 1);

    // Step 2: the ticket was written and the Mac stopped before the ledger
    // said so. The ticket itself carries the operation and answers.
    let mut ledger = b.ledger();
    ledger["ops"][0]["stand"] = "pending".into();
    ledger["ops"][0]["ticket"] = serde_json::Value::Null;
    b.write_ledger(&ledger);
    b.restart();
    let said = b.status(&mut seat, id);
    assert_eq!((said.status, &said.ticket), (OpStatus::Applied, &landed.ticket), "{said:?}");
    assert_eq!(b.ledger()["ops"][0]["stand"], "applied", "and the ledger is put right");
    let mut ledger = b.ledger();
    ledger["ops"][0]["stand"] = "pending".into();
    b.write_ledger(&ledger);
    b.restart();
    let replay = b.file_op(&mut seat, id, "Fix the parser");
    assert_eq!((replay.status, &replay.ticket), (OpStatus::Applied, &landed.ticket));
    assert_eq!(b.d.board.tickets.len(), count + 1, "never a second ticket");

    // Step 3: the ledger is gone altogether. The ticket still answers for
    // its own filing, to `status` and to the same request sent again.
    std::fs::remove_file(b.d.paths.state_dir.join(OPS)).unwrap();
    b.restart();
    let said = b.status(&mut seat, id);
    assert_eq!((said.status, &said.ticket), (OpStatus::Applied, &landed.ticket), "{said:?}");
    let replay = b.file_op(&mut seat, id, "Fix the parser");
    assert_eq!((replay.status, &replay.ticket), (OpStatus::Applied, &landed.ticket));
    assert_eq!(b.d.board.tickets.len(), count + 1);
}

/// A ledger this build cannot read bars filing and starting, is left as it
/// is, and leaves reading alone.
#[test]
fn an_unreadable_ledger_bars_writes_and_is_never_written_over() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", all_on());
    let target = b.worktree_ticket("Start me");
    let count = b.d.board.tickets.len();
    for text in ["not json", r#"{"schema": 99, "ops": []}"#] {
        std::fs::write(b.d.paths.state_dir.join(OPS), text).unwrap();
        b.restart();
        let id = uuid::Uuid::new_v4();
        let key = b.key(target);
        for ask in [
            file_ask(id, "Fix the parser", ""),
            wire::Request::Start { operation: id, ticket: key },
            wire::Request::Status { operation: id },
        ] {
            let reply = b.ask(&mut seat, ask);
            assert!(matches!(reply, wire::Reply::Unavailable { .. }), "{reply:?}");
        }
        assert_eq!(b.d.board.tickets.len(), count);
        assert!(b.d.pending_spawns.is_empty());
        b.d.assistant_ops_tick();
        assert_eq!(std::fs::read_to_string(b.d.paths.state_dir.join(OPS)).unwrap(), text);
        assert!(matches!(b.ask(&mut seat, wire::Request::Board {}), wire::Reply::Board { .. }));
    }
}

/// A filing opens no upload and links no attachment, its own or another
/// ticket's; a column or tag the board lacks, an empty title and a title a
/// start would run as a shell line are refused, each recorded so.
#[test]
fn a_filing_links_no_attachment_and_is_refused_in_its_own_words() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", Switches::default());
    let upload = ulid::Ulid::new();
    let link = format!("[sales.csv](mesimon-attachment:{upload})");
    let id = uuid::Uuid::new_v4();
    let filed = op(b.ask(
        &mut seat,
        wire::Request::File {
            operation: id,
            title: format!("Read {link} first"),
            description: format!("See ![shot](mesimon-attachment:{upload}) and {link}."),
            column: Some("todo".into()),
            tags: Vec::new(),
        },
    ));
    assert_eq!(filed.status, OpStatus::Applied, "{filed:?}");
    let t = b.d.board.ticket_by_key(filed.ticket.as_deref().unwrap()).unwrap().clone();
    assert_eq!(t.column, "TODO", "a column is named in any case");
    let Response::Note { text, .. } = b.d.read_note(t.id, t.description().unwrap().id) else {
        panic!("a description")
    };
    for words in [&t.title, &text] {
        assert!(!words.contains("mesimon-attachment"), "{words}");
        assert!(!words.contains(&upload.to_string()), "{words}");
        assert!(!words.contains("sales.csv"), "{words}");
    }
    assert!(crate::attachments::collect(&b.d.paths, &t.short_key).unwrap().is_empty());

    // The wire names no upload, tier or workspace: such a request is no
    // assistant's request at all.
    let before = b.d.board.tickets.len();
    let id_seen = seat.next;
    seat.next += 1;
    let body = serde_json::json!({"incarnation": seat.incarnation, "id": id_seen, "ask": {
        "ask": "file", "operation": uuid::Uuid::new_v4(), "title": "x",
        "uploads": [upload.to_string()]}});
    let reply = b.send(&mut seat, id_seen, body).unwrap();
    assert_eq!((&reply["kind"], &reply["reason"]), (&"refused".into(), &"invalid".into()));

    let refusals: [(wire::Request, Refusal); 4] = [
        (
            wire::Request::File {
                operation: uuid::Uuid::new_v4(),
                title: "x".into(),
                description: String::new(),
                column: Some("NOWHERE".into()),
                tags: Vec::new(),
            },
            Refusal::NotFound,
        ),
        (
            wire::Request::File {
                operation: uuid::Uuid::new_v4(),
                title: "x".into(),
                description: String::new(),
                column: None,
                tags: vec!["NO-SUCH-TAG".into()],
            },
            Refusal::NotFound,
        ),
        (file_ask(uuid::Uuid::new_v4(), "   ", ""), Refusal::Invalid),
        (file_ask(uuid::Uuid::new_v4(), "!rm -rf ~", ""), Refusal::Invalid),
    ];
    for (ask, reason) in refusals {
        let wire::Request::File { operation, .. } = &ask else { unreachable!() };
        let operation = *operation;
        let answer = op(b.ask(&mut seat, ask.clone()));
        assert!(refused(&answer, reason), "{ask:?}: {answer:?}");
        // Recorded: the same request and `status` are answered the same.
        assert_eq!(op(b.ask(&mut seat, ask)), answer);
        assert_eq!(b.status(&mut seat, operation), answer);
    }
    assert_eq!(b.d.board.tickets.len(), before, "nothing refused was filed");
}

/// A ticket an assistant filed is started by neither the crown nor a rule of
/// the board, as a start, a wake or an ask's words, until the owner starts
/// it: at the Mac, or on their phone.
#[test]
fn a_filed_ticket_waits_for_its_owner_before_the_crown_or_a_rule_starts_it() {
    for owner_on_phone in [false, true] {
        let mut b = bed();
        let mut seat = b.connect_assistant("Claude", Switches::default());
        let filed = b.file_op(&mut seat, uuid::Uuid::new_v4(), "Fix the parser");
        let key = filed.ticket.clone().unwrap();
        let id = b.d.board.ticket_by_key(&key).unwrap().id;
        b.d.board.ticket_mut(id).unwrap().workspace = Some(WorkspaceStrategy::Worktree);
        b.d.tearing_down.insert(id);
        let (crown, crown_sid) = b.crown();
        let held = |r: &Response| {
            matches!(r, Response::Err { message }
                if message.contains("filed by Claude") && message.contains("waits for the person"))
        };

        // The crown's start_agent and ask_agent, as it would send them.
        let start = |b: &Bed| Command::AgentStartTicket {
            key: key.clone(),
            seen: Some(b.d.seen_token(id)),
            plan: false,
            tier: None,
            workspace: Some("worktree".into()),
            expect_secs: None,
        };
        let command = start(&b);
        let answer = b.d.handle_agent(crown_sid, command);
        assert!(held(&answer), "{answer:?}");
        let ask = Command::AgentAskTicket {
            key: key.clone(),
            text: "please begin".into(),
            seen: Some(b.d.seen_token(id)),
            plan: false,
            deliver: Default::default(),
            expect_secs: None,
        };
        let answer = b.d.handle_agent(crown_sid, ask);
        assert!(held(&answer), "{answer:?}");
        // And the road every start takes, by the crown or by a rule.
        for source in [SpawnSource::Crown(crown), SpawnSource::Ordinary] {
            let answer = b.d.spawn_session(id, SessionKind::Claude, true, None, source, false);
            assert!(held(&answer), "{source:?}: {answer:?}");
        }
        assert!(b.d.pending_spawns.is_empty() && b.d.queued.is_empty());
        assert!(b.mark(id).start_hold, "refusals lift nothing");

        // The owner's own start is their approval, and it stays given.
        if owner_on_phone {
            let mut phone = b.pair_phone();
            let asked = phone.next;
            let start = api::Request::Start {
                ticket: id.to_string(),
                prompt: None,
                tier: None,
                uploads: Vec::new(),
                host: None,
            };
            let _ = b.phone_ask(&mut phone, start);
            let receipt = b.d.control.receipts.get(&phone.grant).and_then(|r| r.get(&asked));
            assert!(!matches!(receipt, Some(Reply::Rejected { .. })), "{receipt:?}");
        } else {
            let stream = Arc::new(Mutex::new(UnixStream::pair().unwrap().0));
            let answer = b.d.handle(
                Envelope {
                    principal: Principal::Local,
                    command: Command::SpawnSession {
                        ticket: id,
                        kind: SessionKind::Claude,
                        submit_prompt: true,
                        plan: false,
                    },
                },
                &stream,
            );
            assert!(matches!(answer, Response::Provisioning), "{answer:?}");
        }
        assert!(!b.mark(id).start_hold, "the owner's start lifted the hold");
        assert_eq!(b.mark(id).filed_name, "Claude", "and it is still Claude's ticket");
        assert_eq!(b.d.pending_spawns.len(), 1);
        // From then the crown is refused nothing on the hold's account.
        b.d.pending_spawns.clear();
        b.d.control.starts.clear();
        let command = start(&b);
        let answer = b.d.handle_agent(crown_sid, command);
        assert!(!held(&answer), "{answer:?}");
    }
}

/// A copy of a ticket an assistant filed keeps the attribution and both
/// holds, and never the filing's operation.
#[test]
fn a_copy_keeps_the_holds_and_not_the_operation() {
    let mark = mesimon_core::board::AssistantMark {
        filed_by: "01A".into(),
        filed_name: "Claude".into(),
        operation: Some(uuid::Uuid::new_v4()),
        start_hold: true,
        started_by: "01A".into(),
        started_name: "Claude".into(),
        merge_hold: true,
    };
    let copy = mark.copied();
    assert_eq!(copy.operation, None);
    assert_eq!(copy, mesimon_core::board::AssistantMark { operation: None, ..mark });
}

/// An assistant starts a fresh seat alone, and only behind its switch: no
/// agent on the ticket in any state, no crown, the ticket's own worktree,
/// and never a ticket that waits for the keyboard. Each refusal is recorded
/// and starts nothing.
#[test]
fn an_assistant_starts_only_a_fresh_seat_in_its_own_worktree() {
    let mut b = bed();
    let mut off = b.connect_assistant("Quiet", Switches::default());
    let mut seat = b.connect_assistant("Claude", all_on());
    let fresh = b.worktree_ticket("Fresh");

    // The switch is off by default, and a start without it is refused.
    let answer = b.start_op(&mut off, uuid::Uuid::new_v4(), fresh);
    assert!(refused(&answer, Refusal::SwitchOff), "{answer:?}");

    // The shared checkout has no merge for the person to hold.
    let shared = b.ticket("Shared", "words");
    b.d.board.ticket_mut(shared).unwrap().workspace = Some(WorkspaceStrategy::SharedCheckout);
    let answer = b.start_op(&mut seat, uuid::Uuid::new_v4(), shared);
    assert!(refused(&answer, Refusal::Seat) && answer.message.contains("shared checkout"));

    // An agent on the ticket, working, asleep or exited, is no fresh seat.
    let seated = b.worktree_ticket("Seated");
    b.d.board.sessions[0].ticket = seated;
    for state in [
        SessionState::Running,
        SessionState::Sleeping,
        SessionState::Exited { reason: ExitReason::Crashed },
    ] {
        b.d.board.sessions[0].set_state(state.clone());
        let answer = b.start_op(&mut seat, uuid::Uuid::new_v4(), seated);
        assert!(
            refused(&answer, Refusal::Seat) && answer.message.contains("already has an agent"),
            "{state:?}: {answer:?}"
        );
    }

    // The crown's own ticket is the person's to start.
    let (crown, _) = b.crown();
    b.d.board.sessions.retain(|s| s.ticket != crown);
    b.d.board.ticket_mut(crown).unwrap().workspace = Some(WorkspaceStrategy::Worktree);
    let answer = b.start_op(&mut seat, uuid::Uuid::new_v4(), crown);
    assert!(refused(&answer, Refusal::Seat) && answer.message.contains("crown"), "{answer:?}");

    // A ticket whose words came from outside waits for the keyboard.
    let outside = b.worktree_ticket("Imported");
    b.d.board.ticket_mut(outside).unwrap().execution_policy =
        mesimon_core::board::ExecutionPolicy::OwnerOnly;
    let answer = b.start_op(&mut seat, uuid::Uuid::new_v4(), outside);
    assert!(refused(&answer, Refusal::Seat) && answer.message.contains("outside"), "{answer:?}");

    // No such ticket.
    let id = uuid::Uuid::new_v4();
    let answer =
        op(b.ask(&mut seat, wire::Request::Start { operation: id, ticket: "T-9999".into() }));
    assert!(refused(&answer, Refusal::NotFound), "{answer:?}");
    assert_eq!(b.status(&mut seat, id), answer, "a refusal is recorded and answered again");

    assert!(b.d.pending_spawns.is_empty(), "nothing refused was started");
    assert_eq!(b.d.assistant_slots_held(), 0);
    for t in [shared, seated, crown, outside] {
        assert!(!b.mark(t).merge_hold, "a refused start holds no merge");
    }

    // The fresh seat starts: the slot and the owner's merge hold are saved
    // before anything launches, on the ticket's own words and tier.
    let id = uuid::Uuid::new_v4();
    let started = b.start_op(&mut seat, id, fresh);
    assert_eq!((started.status, started.asked), (OpStatus::Queued, Some(Asked::Start)));
    assert_eq!(started.ticket.as_deref(), Some(b.key(fresh).as_str()));
    let parked = &b.d.pending_spawns[0];
    assert_eq!(parked.source, SpawnSource::Assistant(id));
    assert!(parked.prompt.is_none() && parked.submit_prompt && !parked.plan, "no free prompt");
    let mark = b.mark(fresh);
    assert!(mark.merge_hold && mark.started_name == "Claude");
    assert_eq!(b.ledger()["slots"][0]["op"], serde_json::json!(id));
    let saved = store::load_ticket_by_key(&b.d.paths, &b.key(fresh)).unwrap();
    assert!(saved.assistant.merge_hold, "the hold is in the file");
    // The same start again is that start; a second on the ticket is refused.
    assert_eq!(b.start_op(&mut seat, id, fresh), started);
    let second = b.start_op(&mut seat, uuid::Uuid::new_v4(), fresh);
    assert!(refused(&second, Refusal::Seat), "{second:?}");
    assert_eq!(b.d.pending_spawns.len(), 1);
    assert_eq!(b.d.assistant_slots_held(), 1);
    // And nobody else's start joins it under another name.
    let other =
        b.d.spawn_session(fresh, SessionKind::Claude, true, None, SpawnSource::Ordinary, false);
    assert!(matches!(&other, Response::Err { message } if message.contains("already under way")));

    // A start that waited at the relay is never made.
    let board = b.d.control.stored.as_ref().unwrap().board;
    let host = b.host.public();
    let another = b.worktree_ticket("Another");
    let letter = serde_json::json!({"letter": "assistant", "ask": {"ask": "start",
        "operation": uuid::Uuid::new_v4(), "ticket": b.key(another)}});
    let envelope = control::seal_mail(board, seat.grant, &seat.keys, &host, letter).unwrap();
    b.log.clear();
    b.frame(Wire::Mail { items: vec![control::MailItem { device: seat.keys.id(), envelope }] });
    let receipt = b
        .take(|w| match w {
            Wire::Collected { receipt, .. } => Some(receipt.clone()),
            _ => None,
        })
        .pop()
        .expect("a receipt");
    let body = control::open_receipt(board, seat.grant, &receipt, &seat.keys, &host).unwrap();
    assert_eq!(body["kind"], "unavailable", "{body}");
    assert_eq!(b.d.pending_spawns.len(), 1, "the letter started nothing");
}

/// Four starts at once on four tickets: three take the board's three seats
/// and the fourth is refused cleanly, whichever assistant asks. A seat
/// comes back when a start fails or its agent exits or sleeps.
#[test]
fn four_starts_at_once_meet_the_cap_of_three() {
    let mut b = bed();
    let mut claude = b.connect_assistant("Claude", all_on());
    let mut other = b.connect_assistant("ChatGPT", all_on());
    let tickets: Vec<ulid::Ulid> =
        (0..5).map(|n| b.worktree_ticket(&format!("Ticket {n}"))).collect();
    let ids: Vec<uuid::Uuid> = (0..4).map(|_| uuid::Uuid::new_v4()).collect();

    let mut answers = Vec::new();
    for n in 0..4 {
        // The cap is the board's, across assistants: they take turns.
        let seat = if n % 2 == 0 { &mut claude } else { &mut other };
        answers.push(b.start_op(seat, ids[n], tickets[n]));
    }
    for answer in &answers[..3] {
        assert_eq!(answer.status, OpStatus::Queued, "{answer:?}");
    }
    assert!(refused(&answers[3], Refusal::Limit), "{:?}", answers[3]);
    assert_eq!(b.d.assistant_slots_held(), wire::STARTS_MAX);
    assert_eq!(b.d.pending_spawns.len(), 3);
    assert_eq!(b.ledger()["slots"].as_array().unwrap().len(), 3, "reserved in the file");
    assert!(!b.mark(tickets[3]).merge_hold, "the refused start left nothing on its ticket");
    assert_eq!(b.status(&mut other, ids[3]), answers[3]);
    // The same four again change nothing: each is answered from its first.
    for n in 0..4 {
        let seat = if n % 2 == 0 { &mut claude } else { &mut other };
        assert_eq!(b.start_op(seat, ids[n], tickets[n]), answers[n]);
    }
    assert_eq!((b.d.assistant_slots_held(), b.d.pending_spawns.len()), (3, 3));

    // One launches and runs; one fails to launch; one launches and exits.
    let running = b.launched(tickets[0], ids[0]);
    assert_eq!(b.status(&mut claude, ids[0]).status, OpStatus::Applied);
    assert_eq!(b.session_mut(running).assistant.as_ref().unwrap().name, "Claude");
    b.d.pending_spawns.retain(|s| s.ticket != tickets[1]);
    b.d.assistant_ops_tick();
    let failed = b.status(&mut other, ids[1]);
    assert!(refused(&failed, Refusal::Failed), "{failed:?}");
    assert!(!b.mark(tickets[1]).merge_hold, "a start that never launched holds no merge");
    assert_eq!(b.d.assistant_slots_held(), 2);
    let exits = b.launched(tickets[2], ids[2]);
    assert_eq!(b.d.assistant_slots_held(), 2);
    b.session_mut(exits).set_state(SessionState::Exited { reason: ExitReason::Crashed });
    b.d.assistant_ops_tick();
    assert_eq!(b.d.assistant_slots_held(), 1, "an exit returns its seat");
    assert_eq!(b.status(&mut claude, ids[2]).status, OpStatus::Applied, "it did start");
    assert!(b.mark(tickets[2]).merge_hold, "and its work stays the person's to merge");

    // The freed seats are taken again, under new ids, up to three.
    let again = b.start_op(&mut other, uuid::Uuid::new_v4(), tickets[3]);
    assert_eq!(again.status, OpStatus::Queued, "{again:?}");
    let more = b.start_op(&mut claude, uuid::Uuid::new_v4(), tickets[4]);
    assert_eq!(more.status, OpStatus::Queued, "{more:?}");
    assert_eq!(b.d.assistant_slots_held(), 3);
    let full = b.start_op(&mut claude, uuid::Uuid::new_v4(), tickets[1]);
    assert!(refused(&full, Refusal::Limit), "{full:?}");
    // The refused fourth keeps its first answer under its first id.
    assert!(refused(&b.start_op(&mut other, ids[3], tickets[3]), Refusal::Limit));

    // A sleeping agent holds no seat either.
    b.session_mut(running).set_state(SessionState::Sleeping);
    b.d.assistant_ops_tick();
    assert_eq!(b.d.assistant_slots_held(), 2);
}

/// The launch reads everything again: a switch turned off, a crown put on
/// or the worktree taken away while the worktree was cut refuses the launch
/// and returns its seat.
#[test]
fn every_condition_is_read_again_as_the_launch_is_made() {
    type Change = fn(&mut Bed, ulid::Ulid, &Seat);
    let changes: [(&str, Change); 4] = [
        ("starts", |b, _, seat| {
            b.local(LocalAction::AssistantSwitch {
                grant: seat.grant.to_hex(),
                switch: Switch::Starts,
                on: false,
            })
            .unwrap();
        }),
        ("crown", |b, t, _| b.d.board.crown = Some(t)),
        ("worktree", |b, t, _| {
            b.d.board.ticket_mut(t).unwrap().workspace = Some(WorkspaceStrategy::SharedCheckout)
        }),
        ("agent", |b, t, _| {
            let mut rec = b.d.board.sessions[0].clone();
            rec.id = uuid::Uuid::new_v4();
            rec.ticket = t;
            b.d.board.sessions.push(rec);
        }),
    ];
    for (what, change) in changes {
        let mut b = bed();
        let mut seat = b.connect_assistant("Claude", all_on());
        let t = b.worktree_ticket("Start me");
        let id = uuid::Uuid::new_v4();
        assert_eq!(b.start_op(&mut seat, id, t).status, OpStatus::Queued);
        change(&mut b, t, &seat);
        // The worktree is ready: the parked start is replayed.
        b.d.replay_worktree_waiters(t);
        assert!(b.d.pending_spawns.is_empty(), "{what}");
        assert_eq!(b.d.assistant_slots_held(), 0, "{what}: the seat came back");
        assert!(b.d.board.sessions.iter().all(|s| s.assistant.is_none()), "{what}");
        let kept = &b.ledger()["ops"][0];
        assert_eq!((&kept["stand"], &kept["reason"]), (&"refused".into(), &"failed".into()));
        assert!(!b.mark(t).merge_hold, "{what}: nothing launched, so nothing is held");
    }
}

/// The daemon stops at each step of a start and starts again: reserved and
/// not launched, launched and not recorded so, and launched. A reservation
/// is matched to the session that carries its operation; a start that never
/// launched is not tried again.
#[test]
fn a_start_survives_a_restart_at_every_step() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", all_on());
    let (cut, raced, ran) =
        (b.worktree_ticket("Cut"), b.worktree_ticket("Raced"), b.worktree_ticket("Ran"));
    let ids: Vec<uuid::Uuid> = (0..3).map(|_| uuid::Uuid::new_v4()).collect();
    for (id, t) in ids.iter().zip([cut, raced, ran]) {
        assert_eq!(b.start_op(&mut seat, *id, t).status, OpStatus::Queued);
    }
    // `ran` launched and the ledger said so; `raced` launched and the Mac
    // stopped before the ledger said so; `cut` never launched.
    let ran_session = b.launched(ran, ids[2]);
    let before_launch = b.ledger();
    let raced_session = b.launched(raced, ids[1]);
    let mut ledger = b.ledger();
    ledger["slots"] = before_launch["slots"].clone();
    ledger["ops"] = before_launch["ops"].clone();
    b.write_ledger(&ledger);
    assert!(b.ledger()["slots"].as_array().unwrap().iter().any(|s| s["session"].is_null()));

    b.restart();
    assert_eq!(b.d.assistant_slots_held(), 2, "the two that launched keep their seats");
    let slots = b.ledger()["slots"].clone();
    let sessions: Vec<String> = slots
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["session"].as_str().unwrap().to_string())
        .collect();
    assert!(sessions.contains(&ran_session.to_string()));
    assert!(sessions.contains(&raced_session.to_string()), "matched by its operation");
    assert_eq!(b.status(&mut seat, ids[2]).status, OpStatus::Applied);
    assert_eq!(b.status(&mut seat, ids[1]).status, OpStatus::Applied);

    // The one that never launched: expired, its seat back, its hold off,
    // and the same request is answered so and starts nothing.
    let expired = b.status(&mut seat, ids[0]);
    assert_eq!(expired.status, OpStatus::Expired, "{expired:?}");
    assert!(expired.message.contains("not tried again"), "{expired:?}");
    assert!(!b.mark(cut).merge_hold);
    assert_eq!(b.start_op(&mut seat, ids[0], cut), expired);
    assert!(b.d.pending_spawns.is_empty(), "never retried by itself or by a replay");
    // A new id is a new start, into the seat that came back.
    let anew = b.start_op(&mut seat, uuid::Uuid::new_v4(), cut);
    assert_eq!(anew.status, OpStatus::Queued, "{anew:?}");
    assert_eq!(b.d.assistant_slots_held(), 3);

    // A restart with all three settled changes nothing, and one whose agent
    // exited while the daemon was down gives the seat back.
    b.d.pending_spawns.clear();
    b.session_mut(ran_session).set_state(SessionState::Exited { reason: ExitReason::Crashed });
    b.restart();
    assert_eq!(b.d.assistant_slots_held(), 1);
    assert_eq!(b.ledger()["slots"][0]["session"], raced_session.to_string());
    assert!(b.mark(ran).merge_hold && b.mark(raced).merge_hold, "launched work stays held");
}

/// Revoking in the middle of a start cancels what has not launched and
/// leaves a running agent going, in its seat, under the assistant's name.
#[test]
fn a_revoke_cancels_an_unlaunched_start_and_keeps_a_running_agents_seat() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", all_on());
    let mut other = b.connect_assistant("ChatGPT", all_on());
    let (running, waiting, theirs) =
        (b.worktree_ticket("Running"), b.worktree_ticket("Waiting"), b.worktree_ticket("Theirs"));
    let ids: Vec<uuid::Uuid> = (0..3).map(|_| uuid::Uuid::new_v4()).collect();
    assert_eq!(b.start_op(&mut seat, ids[0], running).status, OpStatus::Queued);
    assert_eq!(b.start_op(&mut seat, ids[1], waiting).status, OpStatus::Queued);
    assert_eq!(b.start_op(&mut other, ids[2], theirs).status, OpStatus::Queued);
    let session = b.launched(running, ids[0]);
    assert_eq!(b.d.assistant_slots_held(), 3);

    b.local(LocalAction::AssistantRevoke { grant: seat.grant.to_hex() }).unwrap();

    // The unlaunched start is gone: no parked spawn, no seat, no hold, and
    // its record says why.
    assert!(b.d.pending_spawns.iter().all(|s| s.ticket != waiting));
    assert!(!b.mark(waiting).merge_hold);
    let ledger = b.ledger();
    let kept =
        ledger["ops"].as_array().unwrap().iter().find(|o| o["id"] == serde_json::json!(ids[1]));
    let kept = kept.unwrap();
    assert_eq!((&kept["stand"], &kept["reason"]), (&"refused".into(), &"revoked".into()));
    // Replaying its worktree's readiness launches nothing.
    b.d.replay_worktree_waiters(waiting);
    assert!(b.d.board.sessions.iter().all(|s| s.ticket != waiting));

    // The running agent keeps going and keeps its seat and its name.
    let rec = b.d.board.session(session).unwrap();
    assert!(rec.holds_agent_seat());
    assert_eq!(rec.assistant.as_ref().unwrap().name, "Claude");
    assert!(b.mark(running).merge_hold, "and its work is still the person's to merge");
    b.d.assistant_ops_tick();
    assert_eq!(b.d.assistant_slots_held(), 2, "its seat, and the other assistant's start");
    assert!(b.d.pending_spawns.iter().any(|s| s.ticket == theirs), "another's start is untouched");
    assert_eq!(b.status(&mut other, ids[2]).status, OpStatus::Queued);
    // The board still counts the revoked assistant's agent against the cap.
    let extra = b.worktree_ticket("Extra");
    assert_eq!(b.start_op(&mut other, uuid::Uuid::new_v4(), extra).status, OpStatus::Queued);
    let over = b.worktree_ticket("Over");
    let full = b.start_op(&mut other, uuid::Uuid::new_v4(), over);
    assert!(refused(&full, Refusal::Limit), "{full:?}");

    // Unpaired and its name forgotten, the ticket and the session still say
    // who it was.
    b.d.control.assistants.stored.names.clear();
    assert_eq!(b.mark(running).started_name, "Claude");
    assert_eq!(b.d.board.ticket(running).unwrap().merge_held_by(), Some("Claude"));
    assert_eq!(b.d.board.session(session).unwrap().assistant.as_ref().unwrap().name, "Claude");
}

/// The owner's merge hold: the train and the crown's `merge_ticket` are
/// both refused at the one place every merge passes, while the person at
/// the Mac merges it, or returns it to them with `t`. The crown's own hold
/// tools do not lift it.
#[test]
fn the_train_and_the_crown_are_both_refused_a_held_merge() {
    for released_by_t in [false, true] {
        let mut b = bed();
        let mut seat = b.connect_assistant("Claude", all_on());
        let ticket = b.worktree_ticket("Held work");
        let id = uuid::Uuid::new_v4();
        assert_eq!(b.start_op(&mut seat, id, ticket).status, OpStatus::Queued);
        let session = b.launched(ticket, id);
        b.session_mut(session).set_state(SessionState::Idle { stop_reason: StopReason::EndTurn });
        assert!(b.mark(ticket).merge_hold);
        let key = b.key(ticket);

        // A branch one commit ahead of main, as a finished agent leaves it.
        let repo = b.d.paths.repo_root.clone();
        crate::testrepo::init(&repo, ".gitignore", ".mesimon/\n");
        let base = worktree::branch_tip(&repo, "main");
        crate::testrepo::run(&repo, &["checkout", "-qb", "topic"]);
        crate::testrepo::commit(&repo, "work.txt", "work", "work");
        let tip = worktree::branch_tip(&repo, "topic");
        crate::testrepo::run(&repo, &["checkout", "-q", "main"]);
        b.d.board.merge_into = MergeInto::Main;
        b.d.base_branch = Some("main".into());
        b.d.tearing_down.remove(&ticket);
        b.d.worktrees.insert(
            ticket,
            Binding::new(
                b._dir.path().join("topic"),
                "topic".into(),
                base.clone(),
                tip.clone(),
                BindingStatus::Attached,
            ),
        );
        b.d.wt_agg.insert(
            ticket,
            worktree::Aggregate {
                ahead: 1,
                tip: tip.clone(),
                base_tip: base.clone(),
                ..Default::default()
            },
        );
        let column = b.d.board.ticket(ticket).unwrap().column.clone();
        b.d.board.column_mut(&column).unwrap().settings.train =
            mesimon_core::board::TrainReach::Merge;
        let (_, crown_sid) = b.crown();
        let client = Arc::new(Mutex::new(UnixStream::pair().unwrap().0));
        b.d.train.arm(&client, true);
        let held = |r: &Response| {
            let words = format!("{r:?}");
            words.contains("only the person at the Mac merges") && words.contains("Claude")
        };
        let crown_merge = |b: &mut Bed| {
            let seen = Some(b.d.seen_token(ticket));
            let begun =
                b.d.handle_agent(crown_sid, Command::AgentMergeTicket { key: key.clone(), seen });
            b.d.merge_to_end(begun)
        };

        // The train neither plans it nor, asked directly, merges it.
        assert!(!b.d.train_plan().merge.contains(&ticket));
        assert!(!b.d.train_pass(), "the train acted on a held branch");
        let begun = b.d.begin_merge(ticket, merging::Origin::Train { tip: tip.clone() });
        let answer = b.d.merge_to_end(begun);
        assert!(held(&answer), "{answer:?}");
        // The crown's merge_ticket is refused in the same words.
        let answer = crown_merge(&mut b);
        assert!(matches!(answer, Response::Err { .. }) && held(&answer), "{answer:?}");
        // And `manual_merge` is another thing: off or on, by the crown's
        // hold or the person's, the owner's hold stands.
        b.d.board.ticket_mut(ticket).unwrap().manual_merge = true;
        assert!(held(&crown_merge(&mut b)));
        b.d.board.ticket_mut(ticket).unwrap().manual_merge = false;
        assert_eq!(worktree::branch_tip(&repo, "main"), base, "nothing moved");
        assert!(b.mark(ticket).merge_hold);
        let merge = b.d.merge_by(ticket);
        assert_eq!(merge.by, "person", "{}", merge.why);

        if released_by_t {
            // The person's `t` returns it to the train and the crown.
            assert!(matches!(b.d.set_manual_merge(ticket, false), Response::Ok));
            assert!(!b.mark(ticket).merge_hold);
            assert_eq!(b.mark(ticket).started_name, "Claude", "it is still Claude's start");
            assert!(b.d.train_plan().merge.contains(&ticket));
            let answer = crown_merge(&mut b);
            assert!(matches!(answer, Response::AgentMerged { .. }), "{answer:?}");
        } else {
            // The person's own merge at the Mac passes the hold.
            let begun = b.d.hand_merge(ticket);
            let answer = b.d.merge_to_end(begun);
            assert!(
                matches!(&answer, Response::Merge { outcome: MergeOutcome::Merged, .. }),
                "{answer:?}"
            );
        }
        assert_eq!(worktree::branch_tip(&repo, "main"), tip, "the branch landed");
    }
}

/// An operation id is one assistant's: two assistants that count from the
/// same number each get their own filing, their own start and their own
/// seat, and cancelling one's start leaves the other's.
#[test]
fn two_assistants_may_use_the_same_operation_id() {
    let mut b = bed();
    let mut claude = b.connect_assistant("Claude", all_on());
    let mut other = b.connect_assistant("ChatGPT", all_on());
    let id = uuid::Uuid::from_u128(1);
    let mine = b.file_op(&mut claude, id, "Fix the parser");
    let theirs = b.file_op(&mut other, id, "Fix the lexer");
    assert_eq!((mine.status, theirs.status), (OpStatus::Applied, OpStatus::Applied));
    assert_ne!(mine.ticket, theirs.ticket);
    assert_eq!(b.status(&mut claude, id), mine);
    assert_eq!(b.status(&mut other, id), theirs);

    let start = uuid::Uuid::from_u128(2);
    let (first, second) = (b.worktree_ticket("First"), b.worktree_ticket("Second"));
    assert_eq!(b.start_op(&mut claude, start, first).status, OpStatus::Queued);
    assert_eq!(b.start_op(&mut other, start, second).status, OpStatus::Queued);
    assert_eq!(b.d.assistant_slots_held(), 2);
    let session = b.launched(first, start);
    assert_eq!(b.d.board.session(session).unwrap().assistant.as_ref().unwrap().name, "Claude");
    assert_eq!(b.status(&mut claude, start).status, OpStatus::Applied);
    assert_eq!(b.status(&mut other, start).status, OpStatus::Queued, "its own start still waits");

    b.local(LocalAction::AssistantRevoke { grant: other.grant.to_hex() }).unwrap();
    assert_eq!(b.d.assistant_slots_held(), 1, "only the revoked assistant's start went");
    assert!(b.mark(first).merge_hold && !b.mark(second).merge_hold);
    assert_eq!(b.status(&mut claude, start).status, OpStatus::Applied);
    assert_eq!(b.d.board.session(session).unwrap().assistant.as_ref().unwrap().name, "Claude");
}

// ---- the cold audit on 98caa6f4 --------------------------------------------

/// A pane spawns before its session is saved. Three starts launched; the
/// daemon stops with two sessions on disk, and of the third only its pane.
/// The restart reads the panes before it gives anything back: all three
/// keep their seats, so no fourth launches, and the third ticket keeps the
/// owner's merge hold though the ledger never heard it launched.
#[test]
fn a_restart_reads_the_panes_before_it_frees_a_seat_or_a_merge_hold() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", all_on());
    let tickets: Vec<ulid::Ulid> = (0..4).map(|n| b.worktree_ticket(&format!("T{n}"))).collect();
    let ids: Vec<uuid::Uuid> = (0..3).map(|_| uuid::Uuid::new_v4()).collect();
    for n in 0..3 {
        assert_eq!(b.start_op(&mut seat, ids[n], tickets[n]).status, OpStatus::Queued);
    }
    // The first launched and the ledger says so. The second launched, its
    // session was saved, and the ledger never heard. The third launched and
    // neither its session nor the ledger's word reached the disk.
    b.launched(tickets[0], ids[0]);
    b.spawned(tickets[1], ids[1], SessionKind::Claude);
    let third = b.spawned(tickets[2], ids[2], SessionKind::Claude);
    b.d.board.sessions.retain(|s| s.id != third);
    let ledger = b.ledger();
    let slots = ledger["slots"].as_array().unwrap();
    assert_eq!(slots.iter().filter(|s| s["session"].is_null()).count(), 2, "{ledger}");
    assert!(slots.iter().all(|s| s["launching"] == true), "said before the pane: {ledger}");

    b.pane_alive(third, true);
    b.restart();
    assert_eq!(b.d.assistant_slots_held(), 3, "the pane with no session still holds its seat");
    for n in 0..3 {
        assert!(b.mark(tickets[n]).merge_hold, "ticket {n} keeps the owner's merge hold");
        assert_eq!(b.status(&mut seat, ids[n]).status, OpStatus::Applied, "start {n}");
    }
    let fourth = b.start_op(&mut seat, uuid::Uuid::new_v4(), tickets[3]);
    assert!(refused(&fourth, Refusal::Limit), "a fourth launched: {fourth:?}");
    assert!(b.d.pending_spawns.is_empty());

    // Its pane ends: the seat comes back, and what the agent did there is
    // still the person's to merge.
    b.pane_alive(third, false);
    b.d.assistant_ops_tick();
    assert_eq!(b.d.assistant_slots_held(), 2);
    assert!(b.mark(tickets[2]).merge_hold);
    assert_eq!(b.status(&mut seat, ids[2]).status, OpStatus::Applied);
    assert_eq!(b.d.board.ticket(tickets[2]).unwrap().merge_held_by(), Some("Claude"));
}

/// A pane was asked for, and after the restart there is neither a session
/// nor a pane: the seat comes back, the merge hold stays, and the start
/// reads `unknown`, never `expired` and never started again. A reservation
/// that never asked for a pane is the one that is cut and unheld.
#[test]
fn a_launch_nothing_remembers_keeps_its_merge_hold_and_reads_unknown() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", all_on());
    let (asked, never) = (b.worktree_ticket("Asked"), b.worktree_ticket("Never"));
    let ids = [uuid::Uuid::new_v4(), uuid::Uuid::new_v4()];
    assert_eq!(b.start_op(&mut seat, ids[0], asked).status, OpStatus::Queued);
    assert_eq!(b.start_op(&mut seat, ids[1], never).status, OpStatus::Queued);
    let gone = b.spawned(asked, ids[0], SessionKind::Claude);
    b.d.board.sessions.retain(|s| s.id != gone);

    b.restart();
    assert_eq!(b.d.assistant_slots_held(), 0);
    let unseen = b.status(&mut seat, ids[0]);
    assert_eq!(unseen.status, OpStatus::Unknown, "{unseen:?}");
    assert_eq!(unseen.asked, Some(Asked::Start));
    assert!(unseen.message.contains("not started again"), "{unseen:?}");
    assert!(b.mark(asked).merge_hold, "it may have run: the merge stays the person's");
    assert_eq!(b.start_op(&mut seat, ids[0], asked), unseen, "the same request starts nothing");
    assert!(b.d.pending_spawns.is_empty());

    let cut = b.status(&mut seat, ids[1]);
    assert_eq!(cut.status, OpStatus::Expired, "{cut:?}");
    assert!(!b.mark(never).merge_hold, "no pane was ever asked for");
}

/// A session matched after the restart that has already exited launched:
/// its start reads `applied`, never `expired`, the seat comes back, and its
/// work stays held.
#[test]
fn a_matched_session_that_already_exited_reads_applied() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", all_on());
    let t = b.worktree_ticket("Ran and ended");
    let id = uuid::Uuid::new_v4();
    assert_eq!(b.start_op(&mut seat, id, t).status, OpStatus::Queued);
    // Launched; the ledger never heard, and the agent ended while the Mac
    // was down.
    let session = b.spawned(t, id, SessionKind::Claude);
    assert!(b.ledger()["slots"][0]["session"].is_null());
    b.session_mut(session).set_state(SessionState::Exited { reason: ExitReason::Crashed });

    b.restart();
    let said = b.status(&mut seat, id);
    assert_eq!(said.status, OpStatus::Applied, "{said:?}");
    assert_eq!(b.d.assistant_slots_held(), 0, "an exited agent holds no seat");
    assert!(b.mark(t).merge_hold);
    assert_eq!(b.ledger()["ops"][0]["stand"], "applied");
}

/// A filing wrote its ticket and the Mac stopped before the ledger said so.
/// The same ticket under a new id names the first: no second ticket.
#[test]
fn an_identical_ticket_after_a_cut_off_filing_names_the_first() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", Switches::default());
    let first = b.file_op(&mut seat, uuid::Uuid::new_v4(), "Fix the parser");
    let count = b.d.board.tickets.len();
    let mut ledger = b.ledger();
    ledger["ops"][0]["stand"] = "pending".into();
    ledger["ops"][0]["ticket"] = serde_json::Value::Null;
    ledger["ops"][0]["key"] = "".into();
    b.write_ledger(&ledger);
    b.restart();

    let again = b.file_op(&mut seat, uuid::Uuid::new_v4(), "Fix the parser");
    assert_eq!(again.status, OpStatus::Applied);
    assert!(again.existing, "{again:?}");
    assert_eq!(again.ticket, first.ticket);
    assert_eq!(b.d.board.tickets.len(), count, "no duplicate was filed");
    let kept = b.ledger();
    assert_eq!(kept["ops"][0]["stand"], "applied", "the first record was completed: {kept}");
    assert!(!kept["ops"][0]["ticket"].is_null());
}

/// A record is kept for its ninety days whatever comes after it: the
/// 2,049th request does not push a fresh one out, it is the one turned
/// away. Records of a grant that is gone are the only ones that make room.
#[test]
fn a_full_ledger_turns_the_new_request_away_and_keeps_every_fresh_record() {
    const KEPT: usize = 2048;
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", Switches::default());
    let first = b.file_op(&mut seat, uuid::Uuid::new_v4(), "Fix the parser");
    let refused_id = uuid::Uuid::new_v4();
    let early = op(b.ask(&mut seat, file_ask(refused_id, "   ", "")));
    assert!(refused(&early, Refusal::Invalid));
    let fill = |b: &mut Bed, grant: serde_json::Value| {
        let mut ledger = b.ledger();
        let sample = ledger["ops"][1].clone();
        let ops = ledger["ops"].as_array_mut().unwrap();
        ops.truncate(2);
        while ops.len() < KEPT {
            let mut one = sample.clone();
            one["id"] = serde_json::json!(uuid::Uuid::new_v4());
            one["grant"] = grant.clone();
            ops.push(one);
        }
        b.write_ledger(&ledger);
        b.restart();
    };
    let mine = serde_json::json!(seat.grant);
    fill(&mut b, mine);
    let count = b.d.board.tickets.len();

    let turned = b.ask(&mut seat, file_ask(uuid::Uuid::new_v4(), "One too many", ""));
    assert!(matches!(&turned, wire::Reply::Refused { reason: Refusal::Limit, .. }), "{turned:?}");
    assert_eq!(b.d.board.tickets.len(), count, "nothing was filed for it");
    assert_eq!(b.ledger()["ops"].as_array().unwrap().len(), KEPT, "nothing was pushed out");
    // The records made minutes ago still answer as they did.
    assert_eq!(b.status(&mut seat, refused_id), early);
    assert_eq!(b.status(&mut seat, first.operation), first);
    let key = b.key(b.d.board.tickets[0].id);
    let start =
        b.ask(&mut seat, wire::Request::Start { operation: uuid::Uuid::new_v4(), ticket: key });
    assert!(matches!(&start, wire::Reply::Refused { reason: Refusal::Limit, .. }), "{start:?}");

    // Records under a grant that no longer exists answer to nobody: they
    // make room, and the two that are this assistant's stay.
    fill(&mut b, serde_json::json!(BoardId::random()));
    let lands = b.file_op(&mut seat, uuid::Uuid::new_v4(), "Room again");
    assert_eq!(lands.status, OpStatus::Applied, "{lands:?}");
    assert_eq!(b.ledger()["ops"].as_array().unwrap().len(), 3);
    assert_eq!(b.status(&mut seat, refused_id), early);
}

/// A start is fingerprinted as it was sent. One refused for a key no ticket
/// had is the same request after a ticket takes that key: `not_found` again,
/// never `conflict`, and nothing started.
#[test]
fn a_start_for_a_key_that_appears_later_is_still_the_request_it_was() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", all_on());
    let before = b.worktree_ticket("Before");
    let number: u64 = b.key(before).trim_start_matches("T-").parse().unwrap();
    let key = format!("T-{}", number + 1);
    let id = uuid::Uuid::new_v4();
    let ask = |b: &mut Bed, seat: &mut Seat, ticket: &str| {
        op(b.ask(seat, wire::Request::Start { operation: id, ticket: ticket.into() }))
    };
    let missing = ask(&mut b, &mut seat, &key);
    assert!(refused(&missing, Refusal::NotFound), "{missing:?}");

    let later = b.worktree_ticket("Later");
    assert_eq!(b.key(later), key, "the key now names a ticket");
    assert_eq!(ask(&mut b, &mut seat, &key), missing, "the same request, the same answer");
    assert_eq!(ask(&mut b, &mut seat, &key.to_lowercase()), missing, "in any case");
    assert_eq!(b.status(&mut seat, id), missing);
    assert!(b.d.pending_spawns.is_empty() && !b.mark(later).merge_hold);
    // Another ticket under the same id is another request.
    let first = b.key(before);
    let other = ask(&mut b, &mut seat, &first);
    assert!(refused(&other, Refusal::Conflict), "{other:?}");
}

/// A staged launch (agy) has a session and no pane until its pane is
/// published: `queued` until then, `applied` from then, and failed where
/// the publication failed, with nothing left held.
#[test]
fn a_staged_launch_is_applied_only_once_its_pane_is_published() {
    for publishes in [true, false] {
        let mut b = bed();
        let mut seat = b.connect_assistant("Claude", all_on());
        let t = b.worktree_ticket("On agy");
        let id = uuid::Uuid::new_v4();
        assert_eq!(b.start_op(&mut seat, id, t).status, OpStatus::Queued);
        // The staged start: its record is pushed and saved, its pane is not
        // asked for yet, and the start road answers `Spawned`.
        let session = b.spawned(t, id, SessionKind::Agy);
        let token = uuid::Uuid::new_v4();
        b.session_mut(session).agy_startup = Some(token);
        b.session_mut(session).set_state(SessionState::Spawning);
        b.d.assistant_spawned(t, id, &Response::Spawned { id: session, fresh: false });
        let staged = b.status(&mut seat, id);
        assert_eq!(staged.status, OpStatus::Queued, "{staged:?}");
        assert_eq!(staged.message, "the agent is launching");
        b.d.assistant_ops_tick();
        assert_eq!(b.status(&mut seat, id).status, OpStatus::Queued, "a tick commits nothing");
        assert_eq!(b.d.assistant_slots_held(), 1);

        if publishes {
            b.d.agy_published(session, token, Ok(("0:%7".into(), Publication::Unsent)));
            assert_eq!(b.status(&mut seat, id).status, OpStatus::Applied);
            assert_eq!(b.d.assistant_slots_held(), 1);
            assert!(b.mark(t).merge_hold);
        } else {
            b.d.agy_published(session, token, Err("agy did not start".into()));
            let failed = b.status(&mut seat, id);
            assert!(refused(&failed, Refusal::Failed), "{failed:?}");
            assert!(!failed.message.contains("agy did not start"), "the Mac's words stay here");
            assert_eq!(b.d.assistant_slots_held(), 0);
            assert!(!b.mark(t).merge_hold, "nothing launched, nothing held");
        }
    }
}

/// The grant is read again after the staged record's save, immediately
/// before the pane is asked for: revoked or switched off meanwhile, the
/// launch is cancelled, the seat and the merge hold come back, and no pane
/// is asked for.
#[test]
fn a_revoke_during_a_staged_launchs_save_cancels_it() {
    for revoke in [true, false] {
        let mut b = bed();
        let mut seat = b.connect_assistant("Claude", all_on());
        let t = b.worktree_ticket("On agy");
        let id = uuid::Uuid::new_v4();
        assert_eq!(b.start_op(&mut seat, id, t).status, OpStatus::Queued);
        let session = b.spawned(t, id, SessionKind::Agy);
        let token = uuid::Uuid::new_v4();
        b.session_mut(session).agy_startup = Some(token);
        b.session_mut(session).set_state(SessionState::Spawning);
        b.d.assistant_spawned(t, id, &Response::Spawned { id: session, fresh: false });
        assert!(b.d.assistant_staged_refusal(session).is_none(), "nothing changed yet");
        assert_eq!(b.d.assistant_slots_held(), 1);

        if revoke {
            // The revoke itself cancels the staged start and its record.
            b.local(LocalAction::AssistantRevoke { grant: seat.grant.to_hex() }).unwrap();
            assert!(
                !b.d.board
                    .session(session)
                    .is_some_and(|r| r.agy_startup == Some(token) && r.state.has_pane()),
                "the staged record would still ask for its pane"
            );
        } else {
            // The switch went off during the save: the read after it says so.
            b.local(LocalAction::AssistantSwitch {
                grant: seat.grant.to_hex(),
                switch: Switch::Starts,
                on: false,
            })
            .unwrap();
            let why = b.d.assistant_staged_refusal(session).expect("the launch is cancelled");
            assert!(why.contains("turned off"), "{why}");
        }
        assert_eq!(b.d.assistant_slots_held(), 0);
        assert!(!b.mark(t).merge_hold);
        let kept = b.ledger();
        assert_eq!(
            (&kept["ops"][0]["stand"], &kept["ops"][0]["reason"]),
            (&"refused".into(), &"revoked".into()),
            "{kept}"
        );
        // A late publication from the cancelled launch commits nothing.
        b.d.agy_published(session, token, Ok(("0:%7".into(), Publication::Unsent)));
        assert_eq!(b.ledger()["ops"][0]["stand"], "refused");
        assert_eq!(b.d.assistant_slots_held(), 0);
    }
}
/// The ticket's tier is read again as the launch is made: changed to
/// another provider while the worktree was cut, the launch is the ticket's
/// tier as it stands, not the one read when the start was asked.
#[test]
fn a_tier_changed_while_the_worktree_is_cut_is_the_tier_launched() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", all_on());
    let t = b.worktree_ticket("Retiered");
    let id = uuid::Uuid::new_v4();
    assert_eq!(b.start_op(&mut seat, id, t).status, OpStatus::Queued);
    assert_eq!(b.d.pending_spawns[0].kind, SessionKind::Claude);
    b.d.apply_ticket_tier(t, Some(mesimon_core::tier::CODEX.into())).unwrap();
    // The worktree's readiness is replayed while it is still being made, so
    // the launch parks again: with the kind it would launch.
    b.d.replay_worktree_waiters(t);
    assert_eq!(b.d.pending_spawns.len(), 1);
    assert_eq!(b.d.pending_spawns[0].kind, SessionKind::Codex, "the ticket's tier as it stands");
    assert_eq!(b.d.pending_spawns[0].source, SpawnSource::Assistant(id));
    assert_eq!(b.status(&mut seat, id).status, OpStatus::Queued);
}

/// The owner's start lifts the hold only when it was taken. A stale `^y`
/// with nothing queued, a start the board refused, and a phone's start on a
/// tier that does not exist all leave the hold standing, in the file too.
#[test]
fn a_start_that_was_not_taken_lifts_no_hold() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", Switches::default());
    let filed = b.file_op(&mut seat, uuid::Uuid::new_v4(), "Fix the parser");
    let id = b.d.board.ticket_by_key(filed.ticket.as_deref().unwrap()).unwrap().id;
    b.d.board.ticket_mut(id).unwrap().workspace = Some(WorkspaceStrategy::Worktree);
    b.d.tearing_down.insert(id);
    let stream = Arc::new(Mutex::new(UnixStream::pair().unwrap().0));
    let local = |b: &mut Bed, command: Command| {
        b.d.handle(Envelope { principal: Principal::Local, command }, &stream)
    };

    // `^y` on a ticket with nothing queued.
    let stale = local(&mut b, Command::SendQueuedAsk { ticket: id, entry: None });
    assert!(
        matches!(&stale, Response::Err { message } if message.contains("nothing queued")),
        "{stale:?}"
    );
    assert!(b.hold_stands(id), "a stale send lifted the hold");
    assert!(b.d.owner_starting.is_none());

    // A start the board refuses.
    b.d.worktrees_barred = true;
    let spawn = || Command::SpawnSession {
        ticket: id,
        kind: SessionKind::Claude,
        submit_prompt: true,
        plan: false,
    };
    let refused = local(&mut b, spawn());
    assert!(matches!(refused, Response::Err { .. }), "{refused:?}");
    assert!(b.hold_stands(id), "a refused start lifted the hold");
    b.d.worktrees_barred = false;

    // The phone's start on a tier that does not exist is refused before the
    // hold is touched.
    let mut phone = b.pair_phone();
    let asked = phone.next;
    let start = |tier: Option<&str>| api::Request::Start {
        ticket: id.to_string(),
        prompt: None,
        tier: tier.map(Into::into),
        uploads: Vec::new(),
        host: None,
    };
    let _ = b.phone_ask(&mut phone, start(Some("no-such-tier")));
    let receipt = b.d.control.receipts.get(&phone.grant).and_then(|r| r.get(&asked));
    assert!(matches!(receipt, Some(Reply::Rejected { .. })), "{receipt:?}");
    assert!(b.hold_stands(id), "a rejected phone start lifted the hold");
    assert!(b.d.pending_spawns.is_empty() && b.d.owner_starting.is_none());
    // And the crown is still refused all along.
    let crown = b.d.spawn_session(
        id,
        SessionKind::Claude,
        true,
        None,
        SpawnSource::Crown(ulid::Ulid::new()),
        false,
    );
    assert!(matches!(crown, Response::Err { .. }), "{crown:?}");

    // The start that is taken lifts it, once and for good.
    let taken = local(&mut b, spawn());
    assert!(matches!(taken, Response::Provisioning), "{taken:?}");
    assert!(!b.mark(id).start_hold);
    assert!(
        !store::load_ticket_by_key(&b.d.paths, &b.key(id)).unwrap().assistant.start_hold,
        "lifted in the file"
    );
    assert!(b.d.owner_starting.is_none());
}

/// `t` that could not be saved says so: the hold still stands, in memory
/// and in the file, and the person is not told it was released.
#[test]
fn a_merge_hold_release_that_cannot_be_saved_is_an_error() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", all_on());
    let t = b.worktree_ticket("Held work");
    let id = uuid::Uuid::new_v4();
    assert_eq!(b.start_op(&mut seat, id, t).status, OpStatus::Queued);
    b.launched(t, id);
    assert!(b.mark(t).merge_hold);
    // Deny this one atomic replacement of the ticket's file.
    let file = store::ticket_path(&b.d.paths, &b.key(t));
    std::fs::create_dir(file.with_extension("tmp")).unwrap();
    let answer = b.d.set_manual_merge(t, false);
    assert!(
        matches!(&answer, Response::Err { message } if message.contains("still held")),
        "{answer:?}"
    );
    assert!(b.mark(t).merge_hold, "the hold stands in memory");
    assert!(store::load_ticket_by_key(&b.d.paths, &b.key(t)).unwrap().assistant.merge_hold);
    // Saved again, it is released and says so.
    std::fs::remove_dir(file.with_extension("tmp")).unwrap();
    assert!(matches!(b.d.set_manual_merge(t, false), Response::Ok));
    assert!(!b.mark(t).merge_hold);
}

/// Every field of the ledger has a default: a record or a slot written by
/// an older or a cut-off writer reads, and bars nothing.
#[test]
fn a_ledger_with_fields_missing_reads_and_bars_nothing() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", all_on());
    b.write_ledger(&serde_json::json!({"ops": [{}], "slots": [{}]}));
    b.restart();
    let unknown = b.status(&mut seat, uuid::Uuid::new_v4());
    assert_eq!(unknown.status, OpStatus::Unknown, "the file read: {unknown:?}");
    assert_eq!(b.d.assistant_slots_held(), 0, "a slot that names nothing holds no seat");
    let filed = b.file_op(&mut seat, uuid::Uuid::new_v4(), "Fix the parser");
    assert_eq!(filed.status, OpStatus::Applied, "{filed:?}");
}

// ---- the second cold audit, on 0261d5f2 -----------------------------------

/// The restart's pane inspection failed: tmux is there and did not list its
/// panes, so the daemon starts with no pane read at all. Three starts had
/// launched: one session on disk that the failed inspection wrote off as
/// exited, and one of which only the pane exists. Nothing is given back on
/// a read that proved nothing, so no fourth launches; the first sample that
/// answers finds both panes alive and both keep their seats; a seat comes
/// back only once a sample that answered no longer lists its pane.
#[test]
fn a_failed_startup_listing_frees_no_seat_until_a_sample_proves_the_pane_gone() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", all_on());
    let tickets: Vec<ulid::Ulid> = (0..4).map(|n| b.worktree_ticket(&format!("T{n}"))).collect();
    let ids: Vec<uuid::Uuid> = (0..3).map(|_| uuid::Uuid::new_v4()).collect();
    for n in 0..3 {
        assert_eq!(b.start_op(&mut seat, ids[n], tickets[n]).status, OpStatus::Queued);
    }
    b.launched(tickets[0], ids[0]);
    let second = b.launched(tickets[1], ids[1]);
    let third = b.spawned(tickets[2], ids[2], SessionKind::Claude);
    b.d.board.sessions.retain(|s| s.id != third);

    // The startup as a failed listing leaves it: no pane known, every
    // record without one read as exited, and the read marked as no proof.
    b.d.pane_pids.clear();
    b.d.panes_unproven = true;
    b.session_mut(second).set_state(SessionState::Exited { reason: ExitReason::Crashed });
    b.restart();
    assert_eq!(b.d.assistant_slots_held(), 3, "a failed listing proves no pane gone");
    b.d.assistant_ops_tick();
    assert_eq!(b.d.assistant_slots_held(), 3, "nor does a tick before any sample");
    let fourth = b.start_op(&mut seat, uuid::Uuid::new_v4(), tickets[3]);
    assert!(refused(&fourth, Refusal::Limit), "a fourth launched: {fourth:?}");
    assert!(b.d.pending_spawns.is_empty());
    assert_eq!(b.status(&mut seat, ids[2]).status, OpStatus::Queued, "not yet known to run");

    // A sample answers, and both panes are in it.
    b.panes_sampled(&[second, third]);
    assert!(!b.d.panes_unproven);
    b.d.assistant_ops_tick();
    assert_eq!(b.d.assistant_slots_held(), 3, "live panes keep their seats");
    assert_eq!(b.status(&mut seat, ids[2]).status, OpStatus::Applied);
    let fourth = b.start_op(&mut seat, uuid::Uuid::new_v4(), tickets[3]);
    assert!(refused(&fourth, Refusal::Limit), "a fourth launched: {fourth:?}");

    // A sample that answered without them is the proof: both seats come
    // back, and the work stays the person's to merge.
    b.panes_sampled(&[]);
    b.d.assistant_ops_tick();
    assert_eq!(b.d.assistant_slots_held(), 1);
    for n in 0..3 {
        assert!(b.mark(tickets[n]).merge_hold, "ticket {n} keeps the owner's merge hold");
        assert_eq!(b.status(&mut seat, ids[n]).status, OpStatus::Applied, "start {n}");
    }
}

/// With the failed listing and no pane behind it: the seat still waits for
/// the first sample that answers, then comes back, the start reads
/// `unknown` and the merge hold stays.
#[test]
fn a_failed_startup_listing_gives_a_dead_launchs_seat_back_at_the_first_sample() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", all_on());
    let t = b.worktree_ticket("Asked");
    let id = uuid::Uuid::new_v4();
    assert_eq!(b.start_op(&mut seat, id, t).status, OpStatus::Queued);
    let gone = b.spawned(t, id, SessionKind::Claude);
    b.d.board.sessions.retain(|s| s.id != gone);

    b.d.panes_unproven = true;
    b.restart();
    assert_eq!(b.d.assistant_slots_held(), 1);
    b.panes_sampled(&[]);
    b.d.assistant_ops_tick();
    assert_eq!(b.d.assistant_slots_held(), 0);
    assert_eq!(b.status(&mut seat, id).status, OpStatus::Unknown);
    assert!(b.mark(t).merge_hold);
}

/// A staged launch (agy) published its pane and the ledger said `applied`;
/// the Mac stopped before the session was saved, and the pane is gone at
/// the restart, so the record on disk is the staged one and the restart
/// ends it without a pane. It launched: the seat comes back, and the
/// owner's merge hold and the starter's name stay, as `applied` says.
/// Where the ledger had not heard either, the launch may have run: the same
/// holds, and the start reads `unknown`, never "never launched". And the
/// same again where the restart's listing failed and the seat waited for a
/// sample: a later tick is no more this daemon's own sight of the launch.
#[test]
fn an_applied_staged_launch_keeps_its_merge_hold_through_a_stop_before_its_save() {
    for (heard, unread) in [(true, false), (false, false), (true, true), (false, true)] {
        let mut b = bed();
        let mut seat = b.connect_assistant("Claude", all_on());
        let t = b.worktree_ticket("On agy");
        let id = uuid::Uuid::new_v4();
        assert_eq!(b.start_op(&mut seat, id, t).status, OpStatus::Queued);
        let session = b.spawned(t, id, SessionKind::Agy);
        let token = uuid::Uuid::new_v4();
        b.session_mut(session).agy_startup = Some(token);
        b.session_mut(session).set_state(SessionState::Spawning);
        b.d.assistant_spawned(t, id, &Response::Spawned { id: session, fresh: false });
        let on_disk = b.d.board.session(session).unwrap().clone();
        if heard {
            b.d.agy_published(session, token, Ok(("0:%7".into(), Publication::Unsent)));
            assert_eq!(b.ledger()["ops"][0]["stand"], "applied");
        }

        // The stop: the session file still holds the staged record. The
        // restart finds no pane to publish and ends the record as
        // `agy_startup::recover` does.
        *b.session_mut(session) = on_disk;
        let rec = b.session_mut(session);
        rec.agy_startup = None;
        rec.pane_key = None;
        rec.set_state(SessionState::Exited { reason: ExitReason::Crashed });
        b.d.panes_unproven = unread;
        b.restart();
        if unread {
            assert_eq!(b.d.assistant_slots_held(), 1, "no listing, nothing given back");
            b.panes_sampled(&[]);
            b.d.assistant_ops_tick();
        }

        assert_eq!(b.d.assistant_slots_held(), 0, "no pane, no seat");
        let said = b.status(&mut seat, id);
        let stands = if heard { OpStatus::Applied } else { OpStatus::Unknown };
        assert_eq!(said.status, stands, "{said:?}");
        assert!(b.mark(t).merge_hold, "heard {heard}, unread {unread}: the merge is the person's");
        assert_eq!(b.d.board.ticket(t).unwrap().merge_held_by(), Some("Claude"));
        let kept = store::load_ticket_by_key(&b.d.paths, &b.key(t)).unwrap().assistant;
        assert!(kept.merge_hold && !kept.started_by.is_empty(), "on disk too: {kept:?}");
        assert_eq!(b.start_op(&mut seat, id, t), said, "the same request starts nothing");
        assert!(b.d.pending_spawns.is_empty());
    }
}

// ---- the third cold audit, on d2714604 ------------------------------------

/// A staged launch (agy) that may have run, its record on disk without a
/// pane and the restart's listing failed, so its seat waits for a sample.
/// The assistant is disconnected before one answers. A revoke cancels what
/// is known not to have launched, and this is not that: the seat, the
/// owner's merge hold and the starter's name stay, in memory and in the
/// ticket's file, and the first sample that answers gives the seat back and
/// leaves both. So for a launch the ledger called `applied`, and for one
/// only the last daemon saw.
#[test]
fn a_revoke_keeps_the_merge_hold_of_a_staged_start_that_may_have_run() {
    for heard in [true, false] {
        let mut b = bed();
        let mut seat = b.connect_assistant("Claude", all_on());
        let t = b.worktree_ticket("On agy");
        let id = uuid::Uuid::new_v4();
        assert_eq!(b.start_op(&mut seat, id, t).status, OpStatus::Queued);
        let session = b.spawned(t, id, SessionKind::Agy);
        let token = uuid::Uuid::new_v4();
        b.session_mut(session).agy_startup = Some(token);
        b.session_mut(session).set_state(SessionState::Spawning);
        b.d.assistant_spawned(t, id, &Response::Spawned { id: session, fresh: false });
        let on_disk = b.d.board.session(session).unwrap().clone();
        if heard {
            b.d.agy_published(session, token, Ok(("0:%7".into(), Publication::Unsent)));
        }
        *b.session_mut(session) = on_disk;
        let rec = b.session_mut(session);
        rec.agy_startup = None;
        rec.pane_key = None;
        rec.set_state(SessionState::Exited { reason: ExitReason::Crashed });
        b.d.pane_pids.clear();
        b.d.panes_unproven = true;
        b.restart();
        assert_eq!(b.d.assistant_slots_held(), 1, "no listing, nothing given back");

        b.local(LocalAction::AssistantRevoke { grant: seat.grant.to_hex() }).unwrap();
        let held = |b: &Bed, when: &str| {
            assert!(b.mark(t).merge_hold, "heard {heard}, {when}: the merge is the person's");
            assert_eq!(b.d.board.ticket(t).unwrap().merge_held_by(), Some("Claude"), "{when}");
            let kept = store::load_ticket_by_key(&b.d.paths, &b.key(t)).unwrap().assistant;
            assert!(kept.merge_hold && !kept.started_by.is_empty(), "{when}, on disk: {kept:?}");
        };
        held(&b, "revoked");
        assert_eq!(b.d.assistant_slots_held(), 1, "a seat no sample has proved empty");
        assert!(b.d.board.session(session).is_some(), "the record is not the revoke's to end");
        let stand = if heard { "applied" } else { "pending" };
        assert_eq!(b.ledger()["ops"][0]["stand"], stand, "the revoke refused a launch");

        b.panes_sampled(&[]);
        b.d.assistant_ops_tick();
        assert_eq!(b.d.assistant_slots_held(), 0, "no pane, no seat");
        held(&b, "sampled");
        let stand = if heard { "applied" } else { "unsure" };
        assert_eq!(b.ledger()["ops"][0]["stand"], stand);
    }
}

/// A board with nothing of its own to poll for (no session with a pane, no
/// terminal) still asks for the pane facts while an assistant's reserved
/// seat waits on them: after a startup listing that failed, and for a pane
/// that outlived its session record. Both polls ask. The seats come back as
/// the samples prove the panes gone, a start is taken again, and the quiet
/// board then asks for nothing.
#[test]
fn a_quiet_board_asks_for_pane_facts_while_a_reserved_seat_waits_on_them() {
    let mut b = bed();
    let mut seat = b.connect_assistant("Claude", all_on());
    let tickets: Vec<ulid::Ulid> = (0..4).map(|n| b.worktree_ticket(&format!("T{n}"))).collect();
    let ids: Vec<uuid::Uuid> = (0..3).map(|_| uuid::Uuid::new_v4()).collect();
    let mut panes = Vec::new();
    for n in 0..3 {
        assert_eq!(b.start_op(&mut seat, ids[n], tickets[n]).status, OpStatus::Queued);
        panes.push(b.spawned(tickets[n], ids[n], SessionKind::Claude));
    }
    // Three panes were asked for and no session was saved; the listing
    // failed, and the board holds no session and no terminal.
    b.d.board.sessions.clear();
    b.d.pane_pids.clear();
    b.d.panes_unproven = true;
    b.restart();
    assert_eq!(b.d.assistant_slots_held(), 3);
    assert!(b.d.terminals.is_empty());
    let asks = |b: &mut Bed| {
        b.d.pane_due = Default::default();
        b.d.want_panes();
        let panes = std::mem::take(&mut b.d.pane_due).facts;
        b.d.want_rss();
        (panes, std::mem::take(&mut b.d.pane_due).facts)
    };
    assert_eq!(asks(&mut b), (true, true), "no read is asked for, so none ever proves a pane gone");

    // The first sample that answers: one pane alive, of which no record
    // exists. Its seat is held by that read alone, and is asked about on.
    b.panes_sampled(&panes[2..]);
    b.d.assistant_ops_tick();
    assert_eq!(b.d.assistant_slots_held(), 1);
    assert_eq!(asks(&mut b), (true, true), "a pane with no record is never seen to die");
    let fourth = uuid::Uuid::new_v4();
    b.panes_sampled(&[]);
    b.d.assistant_ops_tick();
    assert_eq!(b.d.assistant_slots_held(), 0);
    assert_eq!(asks(&mut b), (false, false), "a quiet board forks nothing");
    assert_eq!(b.start_op(&mut seat, fourth, tickets[3]).status, OpStatus::Queued);
    assert_eq!(asks(&mut b), (false, false), "a seat that asked for no pane waits on no read");
}

/// An operation id is one grant's own. A slot the last daemon left is
/// `carried` under its grant and its id together, so another assistant's
/// start under the same id, on another ticket, is judged by what this
/// daemon saw of it: its staged launch failed in plain sight, launched
/// nothing, and leaves no merge hold and no `unknown`.
#[test]
fn a_carried_start_is_one_grants_and_not_anothers_under_the_same_operation_id() {
    let mut b = bed();
    let mut claude = b.connect_assistant("Claude", all_on());
    let mut other = b.connect_assistant("Other", all_on());
    let (first, second) = (b.worktree_ticket("First"), b.worktree_ticket("Second"));
    let id = uuid::Uuid::new_v4();
    assert_eq!(b.start_op(&mut claude, id, first).status, OpStatus::Queued);
    b.launched(first, id);
    b.restart();
    assert_eq!(b.d.assistant_slots_held(), 1, "the running agent keeps its seat");

    assert_eq!(b.start_op(&mut other, id, second).status, OpStatus::Queued);
    let session = b.spawned(second, id, SessionKind::Agy);
    let token = uuid::Uuid::new_v4();
    b.session_mut(session).agy_startup = Some(token);
    b.session_mut(session).set_state(SessionState::Spawning);
    b.d.assistant_spawned(second, id, &Response::Spawned { id: session, fresh: false });
    b.d.agy_published(session, token, Err("agy did not start".into()));

    let failed = b.status(&mut other, id);
    assert!(refused(&failed, Refusal::Failed), "this daemon saw it fail: {failed:?}");
    assert!(!b.mark(second).merge_hold, "nothing launched, nothing held");
    assert!(b.mark(second).started_by.is_empty());
    assert_eq!(b.d.assistant_slots_held(), 1);
    assert_eq!(b.status(&mut claude, id).status, OpStatus::Applied);
    assert!(b.mark(first).merge_hold);
}
