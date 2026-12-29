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

/// A crashed worker's last rows (T-1975) are the crown's to read under
/// `sample_agent`'s rule alone; how it ended is every reader's.
#[test]
fn a_crashed_agents_rows_reach_only_the_crown_that_may_sample_it() {
    let mut c = Crowned::new("exit-rows");
    let ticket = c.b.worker;
    let at = c.b.d.board.sessions.iter().position(|s| s.ticket == ticket).unwrap();
    let rec = &mut c.b.d.board.sessions[at];
    rec.started_by = Some(c.b.crown);
    rec.set_state(SessionState::Exited { reason: ExitReason::Crashed });
    rec.exit = Some(mesimon_core::board::AgentEnd {
        signal: Some("SIGKILL".into()),
        rows: vec!["last words".into()],
        ..Default::default()
    });
    let read = |c: &mut Crowned| {
        let state = c.read(ticket).state.unwrap();
        assert_eq!(state.exited.as_deref(), Some("crashed, signal SIGKILL"));
        state.exit_rows
    };
    c.b.d.board.crown_samples = true;
    assert_eq!(read(&mut c), ["last words"]);
    c.b.d.board.crown_samples = false;
    assert!(read(&mut c).is_empty(), "the board's switch");
    c.b.d.board.crown_samples = true;
    c.b.d.board.sessions[at].started_by = None;
    assert!(read(&mut c).is_empty(), "a person's agent");
    let plain = c.b.d.agent_ticket_view(ticket).unwrap().state.unwrap();
    assert!(plain.exit_rows.is_empty(), "a worker's read");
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
    assert!(c.b.d.crown_asks.get(SeatKey::primary(c.b.worker)).is_none());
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
    assert_eq!(
        c.b.d.check_seen(SeatKey::primary(worker), Some(&seen)),
        Ok(()),
        "the primary did not move"
    );
    let stale = c.b.d.check_seen(helper, Some(&seen)).unwrap_err();
    assert!(stale.contains("T-2's Review ∙ fable changed since it was read"), "{stale}");

    let seen = c.seen();
    let id = c.b.seat;
    c.b.d.board.sessions.iter_mut().find(|s| s.id == id).unwrap().set_state(end_turn());
    assert!(c.b.d.check_seen(SeatKey::primary(worker), Some(&seen)).is_err());
    assert_eq!(c.b.d.check_seen(helper, Some(&seen)), Ok(()));

    // A stamp from before the helper was there says nothing of it.
    let bare = c.b.d.seat_token(SeatKey::primary(worker));
    let absent = c.b.d.check_seen(helper, Some(&bare)).unwrap_err();
    assert!(absent.contains("was read before T-2's Review ∙ fable was there"), "{absent}");
}

fn question() -> Dialog {
    let q = serde_json::json!({
        "question": "Which file?", "header": "File", "multiSelect": false,
        "options": [{ "label": "a", "description": "" }, { "label": "b", "description": "" }],
    });
    let questions = vec![serde_json::from_value::<Question>(q).unwrap()];
    Dialog { request: "9".into(), content: DialogContent::Questions { questions }, shown: None }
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
    assert_eq!(target(&c.b.d, &mine).unwrap().seat, SeatKey::primary(worker));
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

fn plan_of(request: &str, markdown: &str) -> Dialog {
    Dialog {
        request: request.into(),
        content: DialogContent::Plan { markdown: markdown.into() },
        shown: None,
    }
}

/// A helper on the worker's ticket, stopped at a plan of `markdown`.
fn at_plan(c: &mut Crowned, markdown: &str) -> SeatKey {
    let plan = SessionState::RequiresAction { reason: Reason::Plan };
    let helper = seat_helper(&mut c.b, REVIEW, "Review", plan);
    c.b.d.stand_dialog(REVIEW, plan_of("9", markdown));
    helper
}

/// The handle a read of the ticket gives for the helper's dialog.
fn shown_to_crown(c: &mut Crowned) -> (String, String) {
    let view = c.read(c.b.worker);
    let handle = view.helpers[0].needs_you.as_ref().unwrap().request.clone().unwrap();
    (handle, view.seen.unwrap())
}

/// An accept that waits for the checkout is for the plan the crown read. A
/// second plan under the same provider id ends it, and is not accepted.
#[test]
fn a_waiting_accept_ends_when_another_plan_takes_its_id() {
    for same in [true, false] {
        let mut c = Crowned::new("crown-accept");
        at_plan(&mut c, "# One\nadd the parser");
        let (request, seen) = shown_to_crown(&mut c);
        let accept = Command::AgentAcceptPlan { key: "T-2".into(), seen: Some(seen), request };
        // The primary is mid-turn in the one checkout, so the press waits.
        let taken = c.b.d.handle_agent(c.me, accept);
        assert!(!matches!(taken, Response::Err { .. }), "{taken:?}");
        assert!(c.b.d.crown_plans.contains_key(&REVIEW));

        let next = if same { "# One\nadd the parser" } else { "# Two\ndelete the parser" };
        c.b.d.stand_dialog(REVIEW, plan_of("9", next));
        // Before anything is settled the press itself passes the new plan by.
        let primary = c.b.seat;
        let rec = c.b.d.board.sessions.iter_mut().find(|s| s.id == primary).unwrap();
        rec.set_state(end_turn());
        c.b.d.service_crown_plans();
        assert_eq!(c.b.d.crown_plans[&REVIEW].tries, u8::from(same), "{next}");
        c.b.d.settle_crown_plans();
        assert_eq!(c.b.d.crown_plans.contains_key(&REVIEW), same, "{next}");
        if !same {
            c.b.d.feed.flush().unwrap();
            let feed = std::fs::read_to_string(c.b.d.paths.activity_log()).unwrap();
            let line = feed.lines().find(|l| l.contains("accept_plan")).unwrap();
            assert!(line.contains("unknown"), "{line}");
            assert!(c.b.d.dialog_handle(REVIEW).is_some(), "the new plan still stands");
        }
    }
}

/// The crown's answer to a question, and its words for a plan, on their way
/// to the pane when another dialog takes the same provider id: no key goes
/// in, and the new dialog still stands.
#[test]
fn a_walking_answer_ends_when_another_dialog_takes_its_id() {
    for plan in [true, false] {
        let mut c = Crowned::new("crown-walk");
        let answer = if plan {
            at_plan(&mut c, "# One\nadd the parser");
            let (request, seen) = shown_to_crown(&mut c);
            Command::AgentRevisePlan {
                key: "T-2".into(),
                seen: Some(seen),
                request,
                text: "Split it".into(),
            }
        } else {
            let asking = SessionState::RequiresAction { reason: Reason::Question };
            seat_helper(&mut c.b, REVIEW, "Review", asking);
            c.b.d.stand_dialog(REVIEW, question());
            let (request, seen) = shown_to_crown(&mut c);
            Command::AgentAnswerTicket {
                key: "T-2".into(),
                seen: Some(seen),
                request,
                index: Some(0),
                text: None,
                answers: None,
            }
        };
        no_err(c.b.d.handle_agent(c.me, answer));
        assert!(c.b.d.dialog_delivery_stands(REVIEW));
        let mut other = question();
        if plan {
            other = plan_of("9", "# Two\ndelete the parser");
        } else if let DialogContent::Questions { questions } = &mut other.content {
            questions[0].question = "Which file is deleted?".into();
        }
        c.b.d.stand_dialog(REVIEW, other);
        let handle = c.b.d.dialog_handle(REVIEW);
        assert!(!c.b.d.dialog_delivery_stands(REVIEW));
        c.b.d.control_tick_dialogs();
        assert!(!c.b.d.dialog_delivery_pending(REVIEW), "plan {plan}");
        assert_eq!(c.b.d.dialog_handle(REVIEW), handle, "the new dialog is not taken down");
    }
}

/// The hook a Claude helper's plan comes by, under the one id `9`.
fn plan_hook(c: &mut Crowned, input: serde_json::Value) {
    c.b.d.on_hook(HookFrame {
        session: REVIEW.to_string(),
        event: "PreToolUse".into(),
        reason: None,
        pane: None,
        road: mesimon_core::road::Road::Hooks,
        payload: serde_json::json!({
            "tool_name": "ExitPlanMode", "tool_use_id": "9", "tool_input": input,
        }),
    });
}

/// A plan the board cannot draw takes the id of the one it drew: the old
/// card and handle go with the hook, and so does the crown's accept or its
/// words on their way, before any key. The next plan of that id is its own.
#[test]
fn a_plan_with_nothing_to_draw_retires_the_one_before_it() {
    for accept in [true, false] {
        let mut c = Crowned::new("crown-undrawn");
        let plan = SessionState::RequiresAction { reason: Reason::Plan };
        seat_helper(&mut c.b, REVIEW, "Review", plan);
        let tests = serde_json::json!({ "plan": "add tests" });
        plan_hook(&mut c, tests.clone());
        let (request, seen) = shown_to_crown(&mut c);
        let (key, seen) = ("T-2".to_string(), Some(seen));
        // The primary is mid-turn in the one checkout, so an accept waits.
        let answer = if accept {
            Command::AgentAcceptPlan { key, seen, request: request.clone() }
        } else {
            let text = "Split it".into();
            Command::AgentRevisePlan { key, seen, request: request.clone(), text }
        };
        no_err(c.b.d.handle_agent(c.me, answer));
        assert_eq!(c.b.d.crown_plans.contains_key(&REVIEW), accept);
        assert_eq!(c.b.d.dialog_delivery_pending(REVIEW), !accept);

        plan_hook(&mut c, serde_json::json!({}));
        let worker = c.b.worker;
        assert_eq!(c.b.d.dialog_handle(REVIEW), None);
        assert_eq!(c.b.d.dialog_of_handle(worker, &request), None);
        assert!(!c.b.d.crown_plans.contains_key(&REVIEW), "the accept ends unpressed");
        assert!(!c.b.d.dialog_delivery_pending(REVIEW), "the words end untyped");
        let needs = c.read(worker).helpers[0].needs_you.clone();
        assert!(needs.is_none_or(|n| n.request.is_none()), "nothing to answer is shown");
        if accept {
            c.b.d.feed.flush().unwrap();
            let feed = std::fs::read_to_string(c.b.d.paths.activity_log()).unwrap();
            let line = feed.lines().find(|l| l.contains("accept_plan")).unwrap();
            assert!(line.contains("unknown"), "{line}");
        }

        // The checkout goes quiet: nothing is left to press, and the first
        // plan drawn again is a new stop, not the end of the old one.
        let primary = c.b.seat;
        c.b.d.board.sessions.iter_mut().find(|s| s.id == primary).unwrap().set_state(end_turn());
        assert!(!c.b.d.service_crown_plans());
        plan_hook(&mut c, tests);
        assert!(c.b.d.dialog_handle(REVIEW).is_some());
        assert!(!c.b.d.crown_plans.contains_key(&REVIEW), "no accept comes back");
        let (request, seen) = shown_to_crown(&mut c);
        let again = Command::AgentAcceptPlan { key: "T-2".into(), seen: Some(seen), request };
        no_err(c.b.d.handle_agent(c.me, again));
        c.b.d.settle_crown_plans();
        assert!(c.b.d.crown_plans.contains_key(&REVIEW), "its own accept is not ended");
    }
}

/// A question hook of the helper's for `call`; `asks` empty is an input the
/// board cannot draw.
fn question_hook(c: &mut Crowned, event: &str, call: &str, asks: &str) {
    let input = if asks.is_empty() {
        serde_json::json!({})
    } else {
        serde_json::json!({ "questions": [{
            "question": asks, "header": "File", "multiSelect": false,
            "options": [{ "label": "a", "description": "" }, { "label": "b", "description": "" }],
        }] })
    };
    c.b.d.on_hook(HookFrame {
        session: REVIEW.to_string(),
        event: event.into(),
        reason: None,
        pane: None,
        road: mesimon_core::road::Road::Hooks,
        payload: serde_json::json!({
            "tool_name": "AskUserQuestion", "tool_use_id": call, "tool_input": input,
        }),
    });
}

/// The helper stopped on questions, with `calls` in one message of its
/// transcript.
fn at_questions(c: &mut Crowned, calls: &[&str]) -> tempfile::TempDir {
    let asking = SessionState::RequiresAction { reason: Reason::Question };
    seat_helper(&mut c.b, REVIEW, "Review", asking);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.jsonl");
    let lines: Vec<String> = calls
        .iter()
        .map(|call| {
            let block = serde_json::json!({
                "type": "tool_use", "id": call, "name": "AskUserQuestion", "input": {},
            });
            let message =
                serde_json::json!({ "id": "m1", "role": "assistant", "content": [block] });
            let line = serde_json::json!({ "uuid": call, "type": "assistant", "message": message });
            format!("{line}\n")
        })
        .collect();
    std::fs::write(&path, lines.concat()).unwrap();
    let rec = c.b.d.board.sessions.iter_mut().find(|s| s.id == REVIEW).unwrap();
    rec.transcript_path = Some(path.to_string_lossy().into_owned());
    dir
}

/// Three questions in one message, and the second's id comes again with
/// nothing to draw: its handle and the reply on its way go, the first one's
/// answer does not bring them back, and the third is still drawn in its turn.
#[test]
fn a_siblings_answer_does_not_bring_a_retired_question_back() {
    let mut c = Crowned::new("crown-sibling");
    let _dir = at_questions(&mut c, &["8", "10", "9"]);
    for (call, asks) in [("8", "Which file?"), ("10", "Which test?"), ("9", "Which line?")] {
        question_hook(&mut c, "PreToolUse", call, asks);
    }
    assert_eq!(c.b.d.control_dialog_request(REVIEW), Some("9"));
    let (request, seen) = shown_to_crown(&mut c);
    let answer = Command::AgentAnswerTicket {
        key: "T-2".into(),
        seen: Some(seen),
        request: request.clone(),
        index: Some(0),
        text: None,
        answers: None,
    };
    no_err(c.b.d.handle_agent(c.me, answer.clone()));
    assert!(c.b.d.dialog_delivery_pending(REVIEW));

    question_hook(&mut c, "PreToolUse", "9", "");
    assert_eq!(c.b.d.dialog_handle(REVIEW), None);
    assert!(!c.b.d.dialog_delivery_pending(REVIEW), "the reply ends untyped");

    question_hook(&mut c, "PostToolUse", "8", "Which file?");
    let worker = c.b.worker;
    assert_eq!(c.b.d.dialog_handle(REVIEW), None, "the retired question is not drawn again");
    assert_eq!(c.b.d.dialog_of_handle(worker, &request), None);
    assert!(matches!(c.b.d.handle_agent(c.me, answer), Response::Err { .. }));
    assert!(!c.b.d.dialog_delivery_pending(REVIEW), "no fresh reply goes to it");

    question_hook(&mut c, "PostToolUseFailure", "9", "");
    assert_eq!(c.b.d.control_dialog_request(REVIEW), Some("10"), "the third question stands");
    assert!(c.b.d.dialog_handle(REVIEW).is_some());
}

/// An id that comes again with another question is drawn with that one when
/// a sibling's answer brings it up.
#[test]
fn a_siblings_answer_draws_the_question_its_id_asks_now() {
    let mut c = Crowned::new("crown-sibling-new");
    let _dir = at_questions(&mut c, &["9", "8"]);
    for (call, asks) in [("9", "Which line?"), ("9", "Which test?"), ("8", "Which file?")] {
        question_hook(&mut c, "PreToolUse", call, asks);
    }
    question_hook(&mut c, "PostToolUse", "8", "Which file?");
    let (request, questions) = c.b.d.control_questions(REVIEW).unwrap();
    assert_eq!((request, questions[0].question.as_str()), ("9", "Which test?"));
}

/// `plan: true` gives a helper's plan whole, as it gives the primary's.
#[test]
fn a_read_with_plan_has_the_helpers_whole_plan() {
    let mut c = Crowned::new("crown-plan");
    let long = format!("# Plan\n{}the end", "one more step\n".repeat(2_000));
    at_plan(&mut c, &long);
    let read = |c: &mut Crowned, full, plan| {
        let read = Command::AgentReadTicket { key: "T-2".into(), full, plan };
        let answer = serde_json::to_value(c.b.d.handle_agent(c.me, read)).unwrap();
        let v = if answer["inner"].is_null() { answer } else { answer["inner"].clone() };
        v["ticket"]["helpers"][0]["needs_you"].clone()
    };
    let head = read(&mut c, false, false);
    assert!(!head.to_string().contains("the end"), "a plain read has its head");
    for full in [false, true] {
        assert_eq!(read(&mut c, full, true)["plan"], long, "full {full}");
    }
}

/// A note is part of its writer's stamp: the primary's is good after a
/// helper's note, and the other helper's too.
#[test]
fn a_helpers_note_stales_only_that_helpers_stamp() {
    let mut c = Crowned::new("crown-note-seen");
    let review = seat_helper(&mut c.b, REVIEW, "Review", SessionState::Running);
    let audit = seat_helper(&mut c.b, AUDIT, "Audit", SessionState::Running);
    let worker = SeatKey::primary(c.b.worker);
    let good = |c: &Crowned, seen: &str| {
        [worker, review, audit].map(|seat| c.b.d.check_seen(seat, Some(seen)).is_ok())
    };
    let write = |c: &mut Crowned, by, text: &str| {
        let write = Command::AgentWriteNote { note: None, text: text.into(), key: None };
        no_err(c.b.d.handle_agent(by, write));
    };
    let seen = c.seen();
    assert_eq!(good(&c, &seen), [true; 3]);
    write(&mut c, REVIEW, "# Found\none");
    assert_eq!(good(&c, &seen), [true, false, true], "written");

    let seen = c.seen();
    let t = c.b.d.board.ticket_mut(c.b.worker).unwrap();
    t.notes.iter_mut().find(|n| n.helper.is_some()).unwrap().rev += 1;
    assert_eq!(good(&c, &seen), [true, false, true], "edited");

    let seen = c.seen();
    let primary = c.b.seat;
    write(&mut c, primary, "# Mine\ntwo");
    assert_eq!(good(&c, &seen), [false, true, true], "the primary's");
}

/// A worktree that could not be made is told of each agent that was to start
/// in it by its own name, now and from the ledger of a daemon started again.
#[test]
fn a_failed_worktree_names_the_helper_that_could_not_start() {
    let mut c = Crowned::new("crown-unstarted");
    provisioning(&mut c.b);
    no_err(c.start("Review", Some("fable"), "Only the parser."));
    let failed = Err(("add".to_string(), "no space left".to_string()));
    c.b.d.on_provisioned(c.b.worker, failed, Duration::ZERO, Vec::new());
    assert!(c.b.d.pending_spawns.is_empty());
    let told = |b: &Bed| {
        let news = b.d.crown_wake_news();
        assert!(news.contains("T-2 Review ∙ fable could not start"), "{news}");
        assert!(news.contains("no space left"), "{news}");
    };
    told(&c.b);
    c.b.d.persist_crown();
    restart_ledger(&mut c.b);
    told(&c.b);
}

/// agy's helper sends its plan back: the words go to the helper's pane, once
/// agy has taken the rejection, and the primary's hears nothing.
#[test]
fn an_agy_helpers_plan_feedback_reaches_the_helper() {
    let mut c = Crowned::new("crown-agy");
    // A pane is named by the start of its session's id.
    let review = uuid::Uuid::new_v4();
    let helper = seat_helper(&mut c.b, review, "Review", end_turn());
    let dir = c.b.d.paths.state_dir.clone();
    let rule = "─".repeat(40);
    // agy's empty box, the cursor in it.
    let paint = format!(
        "printf '{rule}\\r\\n> \\r\\n{rule}\\r\\n? for shortcuts\\033[2;3H'; exec sleep 30"
    );
    let argv = ["/bin/sh".to_string(), "-c".into(), paint];
    let mut panes = Vec::new();
    for id in [review, c.b.seat] {
        let sid = c.b.d.board.session(id).unwrap().sid16();
        let pane = c.b.d.backend.spawn(&sid, &dir, &argv).unwrap();
        let rec = c.b.d.board.sessions.iter_mut().find(|s| s.id == id).unwrap();
        rec.kind = SessionKind::Agy;
        rec.agy_conversation_id = Some(id.to_string());
        rec.pane_key = Some(pane);
        rec.confidence = Confidence::High;
        rec.set_state(end_turn());
        panes.push(sid);
    }
    let screen = |c: &Crowned, i: usize| {
        let read = c.b.d.backend.capture_input_screen(&panes[i]);
        read.map(|s| s.lines.join("\n")).unwrap_or_default()
    };
    let wait = |c: &Crowned, i: usize, words: &str| {
        let until = Instant::now() + Duration::from_secs(5);
        while !screen(c, i).contains(words) {
            assert!(Instant::now() < until, "no {words:?} on\n{}", screen(c, i));
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait(&c, 0, ">");
    wait(&c, 1, ">");
    let settled = c.b.d.send_agy_revision(review, c.b.worker, (c.b.crown, c.me), "Split it");
    assert_eq!(settled, Ok(()), "{}", screen(&c, 0));
    assert_eq!(c.b.d.owed.get(&review).map(|o| o.seat), Some(helper));
    assert!(!c.b.d.owed.contains_key(&c.b.seat));
    assert_eq!(c.b.d.turn_asks.get(helper), Some(&TurnAsk::Crown(c.b.crown)));
    assert!(c.b.d.turn_asks.get(SeatKey::primary(c.b.worker)).is_none());
    wait(&c, 0, "Split it");
    assert!(!screen(&c, 1).contains("Split it"));
}

/// A live pane under the worker's session name that nobody watches: with no
/// tmux to ask, a person is taken to be there.
fn seat_pane(c: &mut Crowned, id: uuid::Uuid) {
    let sid = c.b.d.board.session(id).unwrap().sid16();
    let dir = c.b.d.paths.state_dir.clone();
    let pane = c.b.d.backend.spawn(&sid, &dir, &["sleep".into(), "30".into()]).unwrap();
    c.b.d.board.sessions.iter_mut().find(|s| s.id == id).unwrap().pane_key = Some(pane);
}

/// A Claude worker of the crown's stopped on a permission, its hook held
/// open: the end `mesimon approve` reads.
fn permission_hook(c: &mut Crowned, id: uuid::Uuid, command: &str) -> UnixStream {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let conversation = c.b.d.board.session(id).unwrap().claude_session_id.unwrap_or(id);
    let stopped = SessionState::RequiresAction { reason: Reason::Permission };
    let rec = c.b.d.board.sessions.iter_mut().find(|s| s.id == id).unwrap();
    rec.set_state(stopped);
    c.b.d.control_permission_wait(
        HookFrame {
            session: id.to_string(),
            event: "RemotePermission".into(),
            reason: None,
            pane: None,
            road: mesimon_core::road::Road::Hooks,
            payload: serde_json::json!({
                "hook_event_name": "PermissionRequest", "session_id": conversation.to_string(),
                "tool_name": "Bash", "tool_input": { "command": command, "description": "Push it" },
            }),
        },
        theirs,
    );
    ours.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
    ours
}

fn read_all(mut stream: UnixStream) -> String {
    let mut said = String::new();
    let _ = std::io::Read::read_to_string(&mut stream, &mut said);
    said
}

fn deny(c: &mut Crowned, request: &str, text: &str) -> Response {
    let seen = c.seen();
    c.b.d.handle_agent(
        c.me,
        Command::AgentDenyPermission {
            key: "T-2".into(),
            seen: Some(seen),
            request: request.into(),
            text: text.into(),
        },
    )
}

/// T-2083: the crown reads what its worker's permission asks and refuses it
/// with words, with no phone paired. The hook is told a deny and nothing
/// else, once, and the prompt answers to no second call.
#[test]
fn the_crown_refuses_its_worker_s_permission_with_words() {
    let mut c = Crowned::new("crown-deny");
    let worker = c.b.seat;
    let hook = permission_hook(&mut c, worker, "git push --force");
    let unseen = c.read(c.b.worker).needs_you.unwrap().request.unwrap();
    let watched = message(deny(&mut c, &unseen, "Open a PR."));
    assert!(watched.contains("a person has T-2's agent's pane open"), "{watched}");
    seat_pane(&mut c, worker);
    assert!(!c.b.d.control_draws_permission(worker), "no phone is shown the crown's wait");
    let ticket = c.b.worker;
    let needs = c.read(ticket).needs_you.unwrap();
    assert_eq!(needs.reason, "permission");
    let asks = needs.permission.unwrap();
    assert_eq!(asks.tool.as_deref(), Some("Bash"));
    assert_eq!(asks.command.as_deref(), Some("git push --force"));
    assert_eq!(asks.summary.as_deref(), Some("Push it"));
    let request = needs.request.unwrap();

    for (text, why) in [
        ("  \n ", "needs text"),
        ("/clear", "a leading / or !"),
        ("!rm x", "a leading / or !"),
        (&"x".repeat(5000), "at most"),
    ] {
        let refused = message(deny(&mut c, &request, text));
        assert!(refused.contains(why), "{refused}");
    }
    let stale = message(deny(&mut c, "permission:0-0", "Open a PR."));
    assert!(stale.contains("read get_ticket again"), "{stale}");
    assert!(c.b.d.crown_denials.is_empty(), "nothing went out");

    let answer = no_err(deny(&mut c, &request, "Do not push.\u{1b} Commit, then stop."));
    let Response::AgentPermissionDenied { outcome, .. } = answer else { panic!("{answer:?}") };
    assert_eq!(outcome, "awaiting_delivery");
    let said: serde_json::Value = serde_json::from_str(&read_all(hook)).unwrap();
    assert_eq!(said, serde_json::json!({ "deny_with": "Do not push. Commit, then stop." }));
    let twice = message(deny(&mut c, &request, "Again."));
    assert!(twice.contains("already on its way"), "{twice}");

    // The turn that reads it is the crown's, and the receipt settles when
    // the prompt leaves.
    let seat = SeatKey::primary(ticket);
    assert_eq!(c.b.d.turn_asks.get(seat), Some(&TurnAsk::Crown(c.b.crown)));
    let (tx, rx) = channel();
    assert!(c.b.d.crown_denial_park_reply(worker, tx).is_none());
    assert!(!c.b.d.drive_crown_denials(), "the prompt still stands");
    let rec = c.b.d.board.sessions.iter_mut().find(|s| s.id == worker).unwrap();
    rec.set_state(SessionState::Running);
    assert!(c.b.d.drive_crown_denials());
    assert!(rx.try_recv().is_ok(), "the call is answered");
    let detail = c.b.d.board.session(worker).unwrap().detail.clone().unwrap();
    assert_eq!(detail, "permission denied by T-1: Do not push. Commit, then stop.");
    c.b.d.feed.flush().unwrap();
    let feed = std::fs::read_to_string(c.b.d.paths.activity_log()).unwrap();
    let line = feed.lines().find(|l| l.contains(r#""cmd":"deny_permission""#)).unwrap();
    assert!(line.contains(r#""outcome":"redirected""#), "{line}");
}

/// Whose permission it is: a person's agent's, the crown's own, any other
/// stop and any other session's call are refused, and the hook hears nothing.
#[test]
fn a_permission_that_is_not_the_crown_s_is_refused_and_nothing_is_said() {
    let mut c = Crowned::new("crown-deny-whose");
    let (worker, ticket) = (c.b.seat, c.b.worker);
    seat_pane(&mut c, worker);
    let hook = permission_hook(&mut c, worker, "touch x");
    let request = c.read(ticket).needs_you.unwrap().request.unwrap();

    // Another ticket's agent, not crowned.
    let seen = c.seen();
    let call = |key: &str, seen: Option<String>| Command::AgentDenyPermission {
        key: key.into(),
        seen,
        request: request.clone(),
        text: "Stop.".into(),
    };
    let other = message(c.b.d.handle_agent(worker, call("T-1", Some(seen.clone()))));
    assert!(other.contains("crown"), "{other}");
    let own = message(c.b.d.handle_agent(c.me, call("T-1", Some(seen))));
    assert!(own.contains("T-1"), "{own}");
    let unread = message(c.b.d.handle_agent(c.me, call("T-2", None)));
    assert!(unread.contains("seen is required"), "{unread}");

    for state in [
        SessionState::RequiresAction { reason: Reason::Secret },
        SessionState::RequiresAction { reason: Reason::Elicitation },
        SessionState::RequiresAction { reason: Reason::Auth },
        SessionState::RequiresAction { reason: Reason::Question },
        SessionState::Running,
    ] {
        let rec = c.b.d.board.sessions.iter_mut().find(|s| s.id == worker).unwrap();
        rec.set_state(state.clone());
        let refused = message(deny(&mut c, &request, "Stop."));
        assert!(refused.contains("not"), "{state:?}: {refused}");
        assert!(c.read(ticket).needs_you.is_none_or(|n| n.permission.is_none()), "{state:?}");
    }
    let rec = c.b.d.board.sessions.iter_mut().find(|s| s.id == worker).unwrap();
    rec.set_state(SessionState::RequiresAction { reason: Reason::Permission });
    c.by_person(worker);
    let theirs = message(deny(&mut c, &request, "Stop."));
    assert!(theirs.contains("a person started T-2"), "{theirs}");
    assert_eq!(c.read(ticket).needs_you.unwrap().request, None, "nor is it shown one");
    assert!(c.b.d.crown_denials.is_empty());
    drop(c);
    assert_eq!(read_all(hook), "", "no decision: the prompt stays the person's");
}

/// The person's answer wins: the prompt they answered, and the one that
/// replaced it, answer to no handle the crown read before.
#[test]
fn a_person_s_answer_beats_the_crown_s_denial() {
    let mut c = Crowned::new("crown-deny-race");
    let (worker, ticket) = (c.b.seat, c.b.worker);
    seat_pane(&mut c, worker);
    let first = permission_hook(&mut c, worker, "touch x");
    let request = c.read(ticket).needs_you.unwrap().request.unwrap();
    let again = c.read(ticket).needs_you.unwrap().request.unwrap();
    assert_eq!(request, again, "one prompt, one handle");
    // Answered in the pane, and the next call asks the same thing.
    let second = permission_hook(&mut c, worker, "touch x");
    assert_eq!(read_all(first), "", "the wait it replaced says nothing");
    let refused = message(deny(&mut c, &request, "Stop."));
    assert!(refused.contains("permission changed"), "{refused}");
    // Its process gone, the prompt is the pane's alone.
    let request = c.read(ticket).needs_you.unwrap().request.unwrap();
    drop(second);
    let gone = message(deny(&mut c, &request, "Stop."));
    assert!(gone.contains("no longer waiting"), "{gone}");
    assert!(c.b.d.crown_denials.is_empty());
}

/// The crown is woken for its worker's permission and for the one that
/// replaces it with no state edge between them, and never told of one the
/// person answered before the sentence went.
#[test]
fn a_permission_wakes_the_crown_and_one_already_answered_does_not() {
    let mut c = Crowned::new("crown-deny-wake");
    let (worker, ticket) = (c.b.seat, c.b.worker);
    let busy = |c: &mut Crowned, state| {
        let me = c.me;
        c.b.d.board.sessions.iter_mut().find(|s| s.id == me).unwrap().set_state(state);
    };
    busy(&mut c, SessionState::Running);
    let _first = permission_hook(&mut c, worker, "touch x");
    let seat = SeatKey::primary(ticket);
    c.b.d.hear_permissions();
    assert!(c.b.d.crown_wakes.is_empty(), "the edge wakes for the first");
    assert!(!c.b.d.hear_permissions(), "and a second look is no news");
    let _second = permission_hook(&mut c, worker, "touch y");
    assert!(c.b.d.hear_permissions());
    let news = c.b.d.crown_wake_news();
    assert!(news.contains("T-2 stops on a permission prompt"), "{news}");
    assert!(!news.contains("touch"), "never the command: {news}");

    // The ledger carries it past a build that cannot read it.
    c.b.d.persist_crown();
    let text = std::fs::read_to_string(c.b.d.paths.crown_file()).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["schema_version"], crownledger::PERMISSION_SCHEMA);

    let rec = c.b.d.board.sessions.iter_mut().find(|s| s.id == worker).unwrap();
    rec.set_state(SessionState::Running);
    c.b.d.drain_crown_wakes(None);
    assert!(c.b.d.crown_wakes.is_empty(), "answered: nothing left to say");

    // A person's agent is the person's news.
    c.by_person(worker);
    c.b.d.note_crown_wake(seat, crownwake::WakeCause::Permission, None, None);
    assert!(c.b.d.crown_wakes.is_empty());
}

/// A ticket on the shared checkout, by its setting, stamped or for want of a
/// worktree, puts no helper beside another ticket's agent there: not a new
/// one and not a parked one woken. Its own agents never stand in the way.
#[test]
fn a_helper_joins_no_other_agent_on_the_shared_checkout() {
    for stamped in [true, false] {
        let mut c = Crowned::new("crown-shared");
        let root = c.b.d.paths.repo_root.display().to_string();
        let worker = c.b.worker;
        c.b.d.git_cache.no_worktree = true;
        c.b.d.board.ticket_mut(worker).unwrap().workspace = Some(if stamped {
            WorkspaceStrategy::SharedCheckout
        } else {
            WorkspaceStrategy::Worktree
        });
        // The crown's own agent works elsewhere, the primary is parked.
        let seat = c.b.seat;
        for rec in &mut c.b.d.board.sessions {
            if rec.id == seat {
                rec.set_state(SessionState::Sleeping);
            } else {
                rec.cwd = "/crown".into();
            }
        }
        let (crown, free) = (c.b.crown, |c: &Crowned| {
            (
                c.b.d.crown_helper_start_refusal(c.b.crown, c.b.worker),
                c.b.d.crown_helper_wake_refusal(c.b.crown, REVIEW),
            )
        });
        assert_eq!(free(&c), (None, None));

        // Another ticket's agent takes the checkout.
        let mut other = c.b.d.board.session(seat).unwrap().clone();
        (other.id, other.ticket) = (uuid::Uuid::from_u128(3), ulid::Ulid(3));
        other.set_state(SessionState::Running);
        c.b.d.board.sessions.push(other);
        let fresh = message(c.start("Audit", Some("fable"), "look"));
        assert!(fresh.contains("T-3"), "{fresh}");
        assert_eq!(fresh.contains("no worktree can be cut"), !stamped, "{fresh}");

        seat_helper(&mut c.b, REVIEW, "Review", SessionState::Sleeping);
        let rec = c.b.d.board.sessions.iter_mut().find(|s| s.id == REVIEW).unwrap();
        (rec.cwd, rec.started_by, rec.claude_has_prompted) = (root, Some(crown), true);
        let woken = message(c.start("Review", Some("fable"), ""));
        assert!(woken.contains("T-3"), "{woken}");
        assert_eq!(c.b.d.board.session(REVIEW).unwrap().state, SessionState::Sleeping);
        assert!(c.b.d.pending_spawns.is_empty() && c.b.d.pending_resumes.is_empty());

        c.b.d.board.sessions.retain(|s| s.ticket != ulid::Ulid(3));
        assert_eq!(free(&c), (None, None), "and it may once that agent is gone");
    }
}
