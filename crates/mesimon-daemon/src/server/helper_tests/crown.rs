//! The crown's tools on a helper (T-2036): which helper a call names, what it
//! refuses, whose dialog a handle is, and what the crown reads and is told.

use super::*;
use mesimon_core::command::{AgentTicketView, HelperAct, StartPrompt};
use mesimon_core::mesophon::{Dialog, DialogContent, Question};

struct Crowned {
    b: Bed,
    me: uuid::Uuid,
}

impl Crowned {
    fn new(name: &str) -> Self {
        let mut b = helper_bed(name);
        let me = seat_crown(&mut b, SessionKind::Claude);
        b.d.board.sessions.last_mut().unwrap().started_by = None;
        Self { b, me }
    }

    fn key(&self, ticket: ulid::Ulid) -> String {
        self.b.d.board.ticket(ticket).unwrap().short_key.clone()
    }

    fn call(&mut self, helper: &str, tier: Option<&str>, act: HelperAct) -> Response {
        let (ticket, seen) = (self.b.worker, self.seen());
        self.call_on(ticket, helper, tier, Some(seen), act)
    }

    fn call_on(
        &mut self,
        ticket: ulid::Ulid,
        helper: &str,
        tier: Option<&str>,
        seen: Option<String>,
        act: HelperAct,
    ) -> Response {
        let command = Command::AgentHelper {
            key: self.key(ticket),
            helper: helper.into(),
            tier: tier.map(Into::into),
            seen,
            act,
        };
        self.b.d.handle_agent(self.me, command)
    }

    fn start(&mut self, helper: &str, tier: Option<&str>, text: &str) -> Response {
        self.call(helper, tier, HelperAct::Start { text: text.into(), expect_secs: None })
    }

    fn read(&mut self, ticket: ulid::Ulid) -> AgentTicketView {
        let read = Command::AgentReadTicket { key: self.key(ticket), full: false, plan: false };
        match self.b.d.handle_agent(self.me, read) {
            Response::AgentTicket { ticket } => ticket,
            Response::CrownRules { inner, .. } => match *inner {
                Response::AgentTicket { ticket } => ticket,
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
    }

    /// The stamp the crown's read of the worker's ticket hands out.
    fn seen(&mut self) -> String {
        let ticket = self.b.worker;
        self.read(ticket).seen.unwrap()
    }

    fn by_person(&mut self, id: uuid::Uuid) {
        self.b.d.board.sessions.iter_mut().find(|s| s.id == id).unwrap().started_by = None;
    }
}

fn ask(text: &str) -> HelperAct {
    HelperAct::Ask { text: text.into(), plan: false, deliver: Deliver::Idle, expect_secs: None }
}

fn no_err(answer: Response) -> Response {
    assert!(!matches!(answer, Response::Err { .. }), "{answer:?}");
    answer
}

/// A start reserves the helper's own place on the ticket with its own prompt,
/// then the crown's words, and its receipt names the helper.
#[test]
fn the_crown_starts_a_helper_beside_the_primary() {
    let mut c = Crowned::new("crown-start");
    provisioning(&mut c.b);
    let answer = c.start("review", Some("fable"), "Only the parser.");
    let Response::AgentStarted { helper, tier, prompt, woken, session_started, seen, .. } = answer
    else {
        panic!("{answer:?}")
    };
    assert_eq!((helper.as_deref(), tier.as_str()), (Some("Review ∙ fable"), "fable"));
    assert_eq!((prompt, woken, session_started), (Some(StartPrompt::Brief), false, false));
    assert!(seen.is_some());
    let [waiting] = &c.b.d.pending_spawns[..] else { panic!("one start waits") };
    assert_eq!(waiting.prompt.as_deref(), Some("Look.\n\nOnly the parser."));
    assert!(matches!(waiting.source, SpawnSource::Crown(by) if by == c.b.crown));

    let again = message(c.start("Review", Some("fable"), "and the lexer"));
    assert!(again.contains("T-2's Review is still starting"), "{again}");
    let early = message(c.call("Review", None, ask("and the lexer")));
    assert!(early.contains("still starting"), "{early}");
    // The other tier is another helper of that name, on the board's default
    // where no tier is named.
    no_err(c.start("Review", None, ""));
    let default = c.b.d.tier_book().default_tier().id;
    let slot = c.b.d.pending_spawns[1].helper.clone().unwrap();
    assert_eq!((slot.tier, c.b.d.pending_spawns[1].prompt.as_deref()), (default, Some("Look.")));
}

#[test]
fn a_start_is_refused_in_words() {
    let mut c = Crowned::new("crown-refused");
    provisioning(&mut c.b);
    let unknown = message(c.start("Reviewer", None, ""));
    assert!(unknown.contains("no helper named Reviewer"), "{unknown}");
    assert!(unknown.contains("this board's helpers: Review and Audit"), "{unknown}");
    let tier = message(c.start("Review", Some("sonata"), ""));
    assert!(tier.contains("no tier sonata"), "{tier}");
    let ask = message(c.call("Audit", None, ask("look")));
    assert!(ask.contains("T-2 has no Audit on it; start_agent first"), "{ask}");

    let ticket = c.b.worker;
    let start = || HelperAct::Start { text: String::new(), expect_secs: None };
    let unread = message(c.call_on(ticket, "Review", None, None, start()));
    assert!(unread.contains("seen is required for T-2"), "{unread}");

    // The primary holds the one seat; each helper is a seat more.
    c.b.d.board.crown_budget = 1;
    let spent = message(c.start("Review", Some("fable"), ""));
    assert!(spent.contains("(T-2)"), "{spent}");
    c.b.d.board.crown_budget = 9;
    // The worker's column alone: the crown's own keeps its tools.
    c.b.d.board.ticket_mut(ticket).unwrap().column = "REVIEW".into();
    c.b.d.board.column_mut("REVIEW").unwrap().settings.agent_tools = AgentTools::Off;
    let off = message(c.start("Review", Some("fable"), ""));
    assert!(off.contains("off"), "{off}");
    assert!(c.b.d.pending_spawns.is_empty());

    // Only the crown's session has these tools.
    let command = Command::AgentHelper {
        key: "T-2".into(),
        helper: "Review".into(),
        tier: None,
        seen: None,
        act: start(),
    };
    let seat = c.b.seat;
    assert!(matches!(c.b.d.handle_agent(seat, command), Response::Err { .. }));
}

/// The crown's own ticket has helpers; its primary stays the crown itself.
#[test]
fn the_crowns_own_ticket_takes_a_helper() {
    let mut c = Crowned::new("crown-own");
    let own = c.b.crown;
    c.b.d.board.ticket_mut(own).unwrap().workspace = Some(WorkspaceStrategy::Worktree);
    let binding = {
        provisioning(&mut c.b);
        c.b.d.worktrees.get(&c.b.worker).unwrap().clone()
    };
    c.b.d.worktrees.insert(own, binding);
    let start = HelperAct::Start { text: "Look at my plan.".into(), expect_secs: None };
    no_err(c.call_on(own, "Review", Some("fable"), None, start));
    assert_eq!(c.b.d.pending_spawns[0].ticket, own);
    let itself = Command::AgentAskTicket {
        key: "T-1".into(),
        seen: None,
        text: "go on".into(),
        plan: false,
        deliver: Deliver::Idle,
        expect_secs: None,
    };
    assert!(message(c.b.d.handle_agent(c.me, itself)).contains("own ticket"));
}

/// Two helpers of one name are told apart by tier, by id or name, and a call
/// that does not say which is refused with the tiers there are.
#[test]
fn two_of_a_name_need_a_tier() {
    let mut c = Crowned::new("crown-two");
    let fable = seat_helper(&mut c.b, REVIEW, "Review", SessionState::Running);
    let opus = seat_helper(&mut c.b, AUDIT, "Review", SessionState::Running);
    c.b.d.board.sessions[0].tier = "opus".into();
    for rec in &mut c.b.d.board.sessions {
        rec.claude_has_prompted = true;
    }
    for act in [ask("look"), HelperAct::Sleep, HelperAct::Sample] {
        let which = message(c.call("Review", None, act));
        assert!(which.contains("(on fable and opus): tier says which"), "{which}");
    }
    no_err(c.call("review", Some("FABLE"), ask("the parser")));
    no_err(c.call("review", Some("opus"), ask("the lexer")));
    let words: Vec<_> = c.b.d.queued.iter().map(|q| (q.key(), q.text.as_str())).collect();
    assert_eq!(words, [(fable, "the parser"), (opus, "the lexer")]);
    let other = message(c.call("Review", Some("sonnet"), ask("look")));
    assert!(other.contains("is on opus and fable, not on sonnet"), "{other}");
    // One of the two exited: the one still seated is meant.
    c.b.d.board.sessions[0].set_state(SessionState::Exited { reason: ExitReason::Crashed });
    no_err(c.call("Review", None, ask("again")));
    let again = c.b.d.queued.iter().find(|q| q.text == "again").unwrap();
    assert_eq!(again.key(), fable);
}

/// An ask queues at the helper's seat and is the helper's in the ledger; the
/// primary's words and ledger are left alone.
#[test]
fn an_ask_is_the_helpers_alone() {
    let mut c = Crowned::new("crown-ask");
    let helper = seat_helper(&mut c.b, REVIEW, "Review", SessionState::Running);
    let answer = no_err(c.call("Review", None, ask("the parser")));
    let Response::AgentAsked { helper: named, held_for_person, .. } = answer else {
        panic!("{answer:?}")
    };
    assert_eq!((named.as_deref(), held_for_person), (Some("Review ∙ fable"), false));
    assert!(c.b.d.crown_asks.get(helper).is_some());
    assert!(c.b.d.crown_asks.get(c.b.worker).is_none());
    let view = c.read(c.b.worker);
    assert_eq!(view.queued, Some(0), "the ticket's counts are its primary's");
    assert_eq!(view.helpers[0].queued, Some(1));

    // A person's helper hears the crown only once its person sends the words,
    // on a watched ticket too.
    c.by_person(REVIEW);
    let held = no_err(c.call("Review", None, ask("the lexer")));
    assert!(matches!(held, Response::AgentAsked { held_for_person: true, .. }), "{held:?}");
    let parked = message(c.call("Review", None, HelperAct::Sleep));
    assert!(parked.contains("a person started T-2's Review ∙ fable"), "{parked}");
    let read = message(c.call("Review", None, HelperAct::Sample));
    assert!(read.contains("a person started T-2's Review ∙ fable"), "{read}");
}

/// A stamp guards each agent on its own: one's news leaves the other's part
/// good, and stales its own.
#[test]
fn a_helpers_news_stales_only_the_helpers_stamp() {
    let mut c = Crowned::new("crown-seen");
    let helper = seat_helper(&mut c.b, REVIEW, "Review", SessionState::Running);
    let seen = c.seen();
    c.b.d.board.sessions[0].set_state(end_turn());
    let worker = c.b.worker;
    assert_eq!(c.b.d.check_seen(worker, Some(&seen)), Ok(()), "the primary did not move");
    let stale = c.b.d.check_seen(helper, Some(&seen)).unwrap_err();
    assert!(stale.contains("T-2's Review ∙ fable changed since it was read"), "{stale}");

    let seen = c.seen();
    let id = c.b.seat;
    c.b.d.board.sessions.iter_mut().find(|s| s.id == id).unwrap().set_state(end_turn());
    assert!(c.b.d.check_seen(worker, Some(&seen)).is_err());
    assert_eq!(c.b.d.check_seen(helper, Some(&seen)), Ok(()));

    // A stamp from before the helper was there says nothing of it.
    let bare = c.b.d.seat_token(worker.into());
    let absent = c.b.d.check_seen(helper, Some(&bare)).unwrap_err();
    assert!(absent.contains("was read before T-2's Review ∙ fable was there"), "{absent}");
}

fn question() -> Dialog {
    let q = serde_json::json!({
        "question": "Which file?", "header": "File", "multiSelect": false,
        "options": [{ "label": "a", "description": "" }, { "label": "b", "description": "" }],
    });
    let questions = vec![serde_json::from_value::<Question>(q).unwrap()];
    Dialog { request: "9".into(), content: DialogContent::Questions { questions } }
}

/// Two agents of a ticket at one provider id and one question: each handle
/// names its own session, and the id itself names neither.
#[test]
fn a_dialog_handle_names_one_session() {
    let mut c = Crowned::new("crown-dialog");
    let asking = SessionState::RequiresAction { reason: Reason::Question };
    let helper = seat_helper(&mut c.b, REVIEW, "Review", asking.clone());
    let (primary, me, own, worker) = (c.b.seat, c.me, c.b.crown, c.b.worker);
    c.b.d.board.sessions.iter_mut().find(|s| s.id == primary).unwrap().set_state(asking);
    for id in [primary, REVIEW] {
        c.b.d.stand_dialog(id, question());
    }
    let view = c.read(worker);
    let mine = view.needs_you.unwrap().request.unwrap();
    let theirs = view.helpers[0].needs_you.as_ref().unwrap().request.clone().unwrap();
    assert_ne!(mine, theirs);
    let seen = view.seen.unwrap();
    let target = |d: &Daemon, handle: &str| {
        d.dialog_target(own, me, "T-2", Some(&seen), handle, "; no").map(|(t, _)| t)
    };
    let found = target(&c.b.d, &theirs).unwrap();
    assert_eq!((found.seat, found.request.as_deref()), (helper, Some("9")));
    assert_eq!(found.who, "T-2's Review ∙ fable");
    assert_eq!(target(&c.b.d, &mine).unwrap().seat, worker);
    assert_eq!(target(&c.b.d, "9").unwrap().request, None, "a provider's id is no handle");

    let answer = |c: &mut Crowned, request: &str| {
        let answer = Command::AgentAnswerTicket {
            key: "T-2".into(),
            seen: Some(seen.clone()),
            request: request.into(),
            index: Some(0),
            text: None,
            answers: None,
        };
        c.b.d.handle_agent(c.me, answer)
    };
    // The helper's own handle answers the helper, and nothing of the primary's.
    let taken = answer(&mut c, &theirs);
    assert!(!matches!(taken, Response::Err { .. }), "{taken:?}");
    assert!(c.b.d.dialog_delivery_pending(REVIEW));
    assert!(!c.b.d.dialog_delivery_pending(primary));
    // Whose dialog it is comes before who may answer it: the crown started
    // the primary, and the person the helper.
    c.by_person(REVIEW);
    let refused = message(answer(&mut c, &theirs));
    assert!(refused.contains("a person started T-2's Review ∙ fable"), "{refused}");
    assert!(matches!(answer(&mut c, "9"), Response::Err { .. }));
    // A dialog that shows other words is another one.
    let mut other = question();
    if let DialogContent::Questions { questions } = &mut other.content {
        questions[0].question = "Which line?".into();
    }
    c.b.d.stand_dialog(REVIEW, other);
    assert_eq!(c.b.d.dialog_of_handle(worker, &theirs), None);
}

/// The end of a helper's turn names the helper and the notes it wrote in it,
/// once.
#[test]
fn a_helpers_answer_names_its_notes() {
    let mut c = Crowned::new("crown-notes");
    let helper = seat_helper(&mut c.b, REVIEW, "Review", SessionState::Running);
    let write = |c: &mut Crowned, by, text: &str| {
        let write = Command::AgentWriteNote { note: None, text: text.into(), key: None };
        no_err(c.b.d.handle_agent(by, write));
    };
    let primary = c.b.seat;
    write(&mut c, primary, "# Plan\nthe primary's");
    write(&mut c, REVIEW, "# Two bugs\nin the parser");
    c.b.d.turn_asks.insert(helper, TurnAsk::Crown(c.b.crown));
    c.b.d.turns_open.insert(helper);
    c.b.d.apply_change(REVIEW, &edge(SessionState::Running, end_turn()), None, None);
    let news = c.b.d.crown_wake_news();
    assert!(news.contains("T-2 Review ∙ fable ended its turn after your ask went in"), "{news}");
    assert!(news.contains("note \"Two bugs\"") && !news.contains("Plan"), "{news}");
    assert!(!news.contains("delivered") && !news.contains("merged"), "{news}");
    assert!(c.b.d.turn_notes.get(helper).is_none(), "the next turn starts with none");
}

/// What each reader is shown: the crown the board's helpers and each one's
/// facts, the primary who else is there.
#[test]
fn readers_see_the_helpers_on_a_ticket() {
    let mut c = Crowned::new("crown-views");
    seat_helper(&mut c.b, REVIEW, "Review", SessionState::Running);
    let write = Command::AgentWriteNote { note: None, text: "# Found\none".into(), key: None };
    no_err(c.b.d.handle_agent(REVIEW, write));
    let read = |c: &mut Crowned, id, command| {
        let full = matches!(command, Command::AgentGetTicket { full: true });
        let answer = c.b.d.handle_agent(id, command);
        let (answer, _) = c.b.d.with_crown_rules(id, answer, full.then_some(true));
        let v = serde_json::to_value(answer).unwrap();
        if v["inner"].is_null() {
            v
        } else {
            v["inner"].clone()
        }
    };
    let me = c.me;
    let board = read(&mut c, me, Command::AgentListBoard);
    assert_eq!(board["board"]["helpers"], serde_json::json!(["Review", "Audit"]));
    let rows = board["board"]["tickets"].as_array().unwrap();
    let row = rows.iter().find(|r| r["key"] == "T-2").unwrap();
    let named = serde_json::json!([{ "name": "Review", "tier": "fable", "state": "working" }]);
    assert_eq!(row["helpers"], named);

    let ticket = c.read(c.b.worker);
    let [h] = &ticket.helpers[..] else { panic!("{:?}", ticket.helpers) };
    assert_eq!(h.started_by.as_deref(), Some("crown"));
    assert_eq!(h.notes.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["Found"]);

    let own = read(&mut c, me, Command::AgentGetTicket { full: true });
    let defs = &own["ticket"]["board_helpers"];
    assert_eq!(defs[0], serde_json::json!({ "name": "Review", "text": "Look." }));

    let primary = c.b.seat;
    let theirs = read(&mut c, primary, Command::AgentGetTicket { full: true });
    assert_eq!(theirs["ticket"]["helpers"], named, "names, tiers and states alone");
    assert!(theirs["ticket"]["board_helpers"].is_null());
    let list = read(&mut c, primary, Command::AgentListBoard);
    assert!(list["board"]["helpers"].is_null());
}

/// `setup` moves with the board's helpers, so a proposal read before one was
/// changed is stale.
#[test]
fn the_setup_stamp_covers_the_helpers() {
    let mut b = helper_bed("crown-setup");
    let before = b.d.setup_stamp();
    b.d.board.helpers[0].text = "Look twice.".into();
    let reworded = b.d.setup_stamp();
    b.d.board.helpers.pop();
    assert!(before != reworded && reworded != b.d.setup_stamp());
}
