use super::*;
use crate::server::crownplan::CrownDialog;
use crate::server::queued_person_push_tests as push;
use mesimon_core::board::SessionKind::{Agy, Claude, Codex};

struct Bed {
    _dir: tempfile::TempDir,
    d: Daemon,
    rx: std::sync::mpsc::Receiver<Msg>,
    ticket: ulid::Ulid,
    id: uuid::Uuid,
    crown: ulid::Ulid,
}

fn questions(words: &str) -> api::DialogContent {
    let option = |label: &str| api::QuestionOption { label: label.into(), description: "".into() };
    api::DialogContent::Questions {
        questions: vec![api::Question {
            question: words.into(),
            header: "Color".into(),
            multi_select: false,
            options: vec![option("Blue"), option("Green")],
        }],
    }
}

fn plan(words: &str) -> api::DialogContent {
    api::DialogContent::Plan { markdown: words.into() }
}

/// A `kind` seat the crown started, in a pane, standing at `content` under
/// the request a Codex server gives its tenth call.
fn bed(kind: SessionKind, content: api::DialogContent) -> Bed {
    let dir = tempfile::tempdir().unwrap();
    let (mut d, _, rx) = push::daemon(dir.path());
    d.queued.clear();
    let (ticket, id, crown) =
        (d.board.sessions[0].ticket, d.board.sessions[0].id, ulid::Ulid::new());
    d.board.tickets =
        vec![push::worker_ticket(ticket, "TODO", "a"), push::worker_ticket(crown, "TODO", "b")];
    d.board.crown = Some(crown);
    let rec = &mut d.board.sessions[0];
    rec.kind = kind;
    rec.started_by = Some(crown);
    rec.pane_key = Some("1:%1".into());
    let mut b = Bed { _dir: dir, d, rx, ticket, id, crown };
    b.stand(content);
    b
}

impl Bed {
    fn stand(&mut self, content: api::DialogContent) {
        let reason = match content {
            api::DialogContent::Plan { .. } => Reason::Plan,
            _ => Reason::Question,
        };
        self.d.board.sessions[0].set_state(SessionState::RequiresAction { reason });
        self.d.stand_dialog(self.id, api::Dialog { request: "9".into(), content, shown: None });
    }

    fn named(&self) -> CrownDialog {
        CrownDialog {
            seat: self.d.seat_key_of(self.id, self.ticket),
            key: "T-1".into(),
            who: "T-1's agent".into(),
            request: Some("9".into()),
            handle: self.d.dialog_handle(self.id).unwrap(),
        }
    }

    /// The crown's answer to what stands, as its own tool sends it, with
    /// where its receipt lands.
    fn crown(&mut self) -> std::result::Result<std::sync::mpsc::Receiver<ClientReply>, String> {
        let (named, session) = (self.named(), uuid::Uuid::new_v4());
        let (tx, rx) = channel();
        if self.d.session_at_plan(self.id) {
            self.d.crown_accept_plan(self.crown, session, &named)?;
            assert!(self.d.crown_plan_park_reply(self.id, tx).is_none());
        } else {
            self.d.crown_dialog_answer(self.crown, session, &named, CrownAnswer::Index(1))?;
            assert!(self.d.control_park_reply(self.id, tx).is_none());
        }
        Ok(rx)
    }

    /// How the crown's call ended, once the save its receipt waits for held.
    fn outcome(
        &mut self,
        call: &std::sync::mpsc::Receiver<ClientReply>,
    ) -> (String, Option<String>) {
        while !self.d.session_saves.idle() {
            match self.rx.recv_timeout(Duration::from_secs(5)).expect("the save ends") {
                Msg::SessionsSaved(saved) => self.d.sessions_saved(saved),
                _ => continue,
            }
        }
        match call.try_recv().expect("the crown's call ends").response {
            Response::AgentAnswered { outcome, reason, .. }
            | Response::AgentPlanAccepted { outcome, reason, .. } => (outcome, reason),
            other => panic!("{other:?}"),
        }
    }

    fn start_crown(&mut self) {
        match self.d.control.dialog_deliveries.get_mut(&self.id) {
            Some(walk) => walk.started = true,
            None => self.d.crown_plan_start(self.id, true),
        }
    }

    fn phone_with(&mut self, answer: api::DialogAnswer, shown: Option<&str>) -> Reply {
        let grant = BoardId::random();
        let device = mesimon_team::crypto::DeviceKeys::generate().id();
        let (ticket, session) = (self.ticket.to_string(), self.id.to_string());
        self.d.control_dialog_answer(
            &Principal::Local,
            grant,
            device,
            1,
            &ticket,
            &session,
            "9",
            answer,
            shown,
        )
    }

    /// A phone's answer in what every kind takes, and what refused it.
    fn phone(&mut self) -> std::result::Result<(), String> {
        let answer = match self.d.session_at_plan(self.id) {
            true => api::DialogAnswer::Accept,
            false => api::DialogAnswer::Choice { index: 0 },
        };
        let shown =
            self.d.board.sessions[0].role.as_ref().and_then(|_| self.d.dialog_shown(self.id));
        refused(self.phone_with(answer, shown.as_deref()))
    }

    fn walks(&self) -> bool {
        self.d.control.dialog_deliveries.contains_key(&self.id)
    }

    fn crown_waits(&self) -> bool {
        self.d.crown_plan_started(self.id).is_some()
            || (self.d.control.dialog_deliveries.get(&self.id))
                .is_some_and(|p| matches!(p.by, Deliverer::Crown { .. }))
    }

    /// Words typed in the field and never sent: a walk that pasted, then died.
    fn leave_text(&mut self, answer: DeliveryAnswer) {
        let mut walk =
            DialogDelivery::new(Deliverer::Board, self.ticket, "9".into(), answer, ONE_WALK);
        walk.shown = self.d.dialog_shown(self.id);
        walk.started = true;
        walk.walk.typed = vec![0];
        self.d.control_settle_seen(self.id, walk, "unknown", Some("pane_unreachable".into()), None);
    }

    fn sample(&mut self, screen: &str, at: u64) {
        let lines = screen.lines().map(str::to_string).collect();
        let screen = mesimon_backend_tmux::InputScreen { lines, cursor: None };
        let sid = self.d.board.sessions[0].sid16();
        self.d.absorb_text_left(&HashMap::from([(sid, screen)]), at);
    }
}

fn refused(reply: Reply) -> std::result::Result<(), String> {
    match reply {
        Reply::Delivery { status, .. } if status == "awaiting_delivery" => Ok(()),
        Reply::Rejected { message } => Err(message),
        other => panic!("{other:?}"),
    }
}

/// Every stop the crown can answer, on every provider. An agy plan's phone
/// answer reads agy's own files, so its row asks the claim alone.
fn stops() -> [(SessionKind, api::DialogContent); 6] {
    [Claude, Codex, Agy]
        .map(|kind| [(kind, questions("Which color?")), (kind, plan("add the parser"))])
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .try_into()
        .unwrap()
}

#[test]
fn the_claim_table() {
    for (kind, content, helper) in
        stops().into_iter().flat_map(|(k, c)| [(k, c.clone(), false), (k, c, true)])
    {
        let what = format!("{kind:?} {content:?} helper={helper}");
        let bed = |kind, content| {
            let mut b = bed(kind, content);
            b.d.board.sessions[0].role = helper.then(|| "Review".into());
            b
        };
        let agy_plan = kind == Agy && matches!(content, api::DialogContent::Plan { .. });
        let person = |b: &mut Bed| match agy_plan {
            false => b.phone(),
            true => {
                b.d.person_may_claim(b.id)?;
                b.d.person_takes_claim(b.id);
                b.leave_walk();
                Ok(())
            }
        };

        // None: a person claims, and nobody answers over them.
        let mut b = bed(kind, content.clone());
        person(&mut b).expect(&what);
        assert!(b.crown().unwrap_err().contains("already on its way"), "{what}");
        assert_eq!(person(&mut b).unwrap_err(), "input is already pending", "{what}");

        // The crown's, not started: a second of the crown's is refused, a
        // person takes it, and the crown's call says so.
        let mut b = bed(kind, content.clone());
        let receipt = b.crown().expect(&what);
        assert!(b.crown().unwrap_err().contains("already on its way"), "{what}");
        person(&mut b).expect(&what);
        assert!(!b.crown_waits() && b.walks(), "{what}");
        assert_eq!(b.outcome(&receipt), ("unknown".into(), Some("a_person_answered".into())));

        // The crown's, started: everyone is refused, and it goes on.
        let mut b = bed(kind, content);
        let receipt = b.crown().expect(&what);
        let projected_claim = |b: &Bed| {
            let (Reply::Board { tickets, .. }, _) = b.d.control_browser_board(
                &Principal::Local,
                true,
                false,
                false,
                true,
                HelperView::Answers,
            ) else {
                panic!("the board");
            };
            let row = &tickets.iter().find(|t| t.id == b.ticket.to_string()).unwrap().helpers[0];
            assert!(row.crown_started);
            assert_eq!(row.agent.dialog.as_ref().unwrap().shown, b.d.dialog_shown(b.id));
            row.answer_blocked.clone()
        };
        if helper {
            assert_eq!(projected_claim(&b), None, "{what}");
        }
        b.start_crown();
        if helper {
            assert_eq!(projected_claim(&b).as_deref(), Some(CROWN_ANSWERING), "{what}");
        }
        assert_eq!(person(&mut b).unwrap_err(), "the crown is answering this", "{what}");
        assert!(b.crown().unwrap_err().contains("already on its way"), "{what}");
        assert!(b.crown_waits() && receipt.try_recv().is_err(), "{what}");
    }
}

impl Bed {
    /// A person's walk, where the phone's own checks need a real agy.
    fn leave_walk(&mut self) {
        let walk = DialogDelivery::new(
            Deliverer::BoardReview { reply: None },
            self.ticket,
            "9".into(),
            DeliveryAnswer::Dialog(api::DialogAnswer::Accept),
            ONE_WALK,
        );
        self.d.queue_dialog_answer(self.id, walk);
    }
}

/// What the dialog keeps, and what it does not: a cursor that moved leaves a
/// person free to answer, and a paste counts before its Enter.
#[test]
fn an_answer_starts_at_its_paste_and_not_at_a_moved_cursor() {
    use DialogStep::*;
    let paste = Paste { question: 0, text: "Violet".into() };
    let accept = ReviewArtifact { accept: true };
    for step in [paste, Toggle { question: 0, row: 1 }, Next, Submit, EscapeNext, Reject, accept] {
        assert!(step.starts(), "{step:?}");
    }
    for step in [Up, Down, Wait, OpenArtifacts, SkipSurvey] {
        assert!(!step.starts(), "{step:?}");
    }
    let mut b = bed(Claude, questions("Which color?"));
    let receipt = b.crown().unwrap();
    b.d.control.dialog_deliveries.get_mut(&b.id).unwrap().steps = 2;
    b.phone().unwrap();
    assert_eq!(b.outcome(&receipt).1.as_deref(), Some("a_person_answered; cursor moved"));
}

/// An answer refused for what it is ends nothing of the crown's.
#[test]
fn a_refused_answer_leaves_the_crowns_where_it_was() {
    let mut b = bed(Claude, questions("Which color?"));
    let receipt = b.crown().unwrap();
    let bad = api::DialogAnswer::Choice { index: 9 };
    assert!(refused(b.phone_with(bad, None)).is_err());
    let good = api::DialogAnswer::Choice { index: 0 };
    assert!(refused(b.phone_with(good, Some("another card"))).is_err());
    assert!(b.crown_waits() && receipt.try_recv().is_err());
}

/// The board's own accept is a person's answer: it ends the crown's waiting
/// one, and one the crown has started refuses it.
#[test]
fn the_boards_accept_takes_the_claim_too() {
    for kind in [Claude, Codex] {
        for started in [false, true] {
            let mut b = bed(kind, plan("add the parser"));
            let receipt = b.crown().unwrap();
            if started {
                b.start_crown();
            }
            let parked = b.d.park_ask(
                SeatKey::primary(b.ticket),
                QueuedSeat::Pane(b.id),
                String::new(),
                Asker::Person,
                true,
                false,
            );
            if started {
                assert_eq!(parked.unwrap_err(), "the crown is answering this");
                assert!(b.d.queued.is_empty() && b.crown_waits());
                assert_eq!(b.d.accept_plan(b.id, "local"), Err("the crown is answering this"));
            } else {
                parked.unwrap();
                assert_eq!(b.outcome(&receipt).1.as_deref(), Some("a_person_answered"));
                assert!(b.crown().unwrap_err().contains("already on its way"));
                assert_eq!(b.phone().unwrap_err(), "input is already pending");
            }
        }
    }
}

/// Both accepts ask again at the press, on every provider: an answer that
/// came while they waited holds the plan, and the crown's ends unpressed.
#[test]
fn an_accept_asks_again_at_the_press() {
    for kind in [Claude, Codex, Agy] {
        let mut b = bed(kind, plan("add the parser"));
        let receipt = b.crown().unwrap();
        for side in [Side::Person, Side::Crown] {
            assert_eq!(b.d.accept_may_press(b.id, side), Ok(()), "{kind:?}");
        }
        b.leave_walk();
        for side in [Side::Person, Side::Crown] {
            let request = Some("9");
            assert_eq!(b.d.accept_may_press(b.id, side), Err("input is already pending"));
            assert!(b.d.press_plan_with(b.id, side, request, None).is_err(), "{kind:?}");
        }
        b.d.settle_crown_plans();
        assert_eq!(b.outcome(&receipt).1.as_deref(), Some("a_person_answered"), "{kind:?}");
        assert!(b.walks(), "the person's goes on");
    }
}

/// A Codex server counts its requests from the start: two seats stand at one
/// `9`, and one seat at the same `9` in the pane a wake opened.
#[test]
fn shown_tells_two_dialogs_of_one_request_apart() {
    let mut b = bed(Codex, questions("Which color?"));
    let other = uuid::Uuid::new_v4();
    let mut seat = b.d.board.sessions[0].clone();
    seat.id = other;
    b.d.board.sessions.push(seat);
    b.d.stand_dialog(other, b.d.control.dialogs[&b.id].clone());
    let first = b.d.dialog_shown(b.id).unwrap();
    assert_eq!(first.len(), 64);
    assert_ne!(Some(&first), b.d.dialog_shown(other).as_ref());

    b.d.board.sessions[0].pane_key = Some("1:%2".into());
    let woken = b.d.dialog_shown(b.id).unwrap();
    assert_ne!(first, woken);
    let answer = || api::DialogAnswer::Choice { index: 0 };
    assert!(refused(b.phone_with(answer(), Some(&first))).unwrap_err().contains("changed"));
    refused(b.phone_with(answer(), Some(&woken))).unwrap();

    // The same words under the same request in another pane, the answer
    // already on its way: no key of it goes in.
    assert!(b.d.dialog_delivery_stands(b.id));
    b.d.board.sessions[0].pane_key = Some("1:%3".into());
    assert!(!b.d.dialog_delivery_stands(b.id));
    b.d.control_tick_dialogs();
    assert!(!b.walks());
    b.stand(questions("Which file?"));
    assert_ne!(b.d.dialog_shown(b.id).unwrap(), woken);
}

fn permission(b: &mut Bed, command: &str, expires_at: u64) {
    let now = Instant::now();
    b.d.board.sessions[0].set_state(SessionState::RequiresAction { reason: Reason::Permission });
    b.d.control.permissions.insert(
        b.id,
        PermissionWait {
            crown: false,
            projection: api::Permission {
                request: "9".into(),
                tool: "command".into(),
                input: serde_json::json!({ "command": command }),
                expires_at,
                shown: None,
            },
            road: PermissionRoad::Codex,
            offered: now,
            deadline: now + Duration::from_secs(60),
            grants: Vec::new(),
        },
    );
}

#[test]
fn a_permissions_shown_is_its_call_and_not_its_expiry() {
    let mut b = bed(Codex, plan("x"));
    permission(&mut b, "ls", 1);
    let shown = b.d.permission_shown(b.id).unwrap();
    permission(&mut b, "ls", 2);
    assert_eq!(b.d.permission_shown(b.id).unwrap(), shown, "a renewal");

    let answer = DeliveryAnswer::Approval { allow: true };
    let mut walk = DialogDelivery::new(Deliverer::Board, b.ticket, "9".into(), answer, ONE_WALK);
    walk.shown = Some(shown.clone());
    assert!(b.d.delivery_standing(b.id, &walk).is_some());
    permission(&mut b, "rm -rf x", 2);
    assert_ne!(b.d.permission_shown(b.id).unwrap(), shown);
    assert!(b.d.delivery_standing(b.id, &walk).is_none(), "another command takes no key");
}

const EMPTY: &str = "\
 ☐ Color

Which color?

❯ 1. Blue
  2. Green
  3. Type something.
────────────────────
  4. Chat about this

Enter to select · ↑/↓ to navigate · Esc to cancel";

/// Words left in the field: no road answers until a screen read after the
/// paste shows it empty, and the card says where it is finished.
#[test]
fn words_left_in_the_field_hold_every_road() {
    let mut b = bed(Claude, questions("Which color?"));
    let text = api::DialogAnswer::Text { text: "Violet".into() };
    b.leave_text(DeliveryAnswer::Dialog(text));
    assert_eq!(b.phone().unwrap_err(), FINISH_THERE);
    assert!(b.crown().unwrap_err().contains("still typed"));
    let agent = |b: &Bed, shown| {
        let by = Principal::Local;
        let (Reply::Board { tickets, .. }, _) =
            b.d.control_browser_board(&by, true, false, false, shown, HelperView::Hidden)
        else {
            panic!("the board");
        };
        tickets[0].agent.clone().unwrap()
    };
    assert_eq!((agent(&b, true).text_left, agent(&b, true).card_answers), (true, Some(false)));
    assert_eq!((agent(&b, false).text_left, agent(&b, false).card_answers), (false, Some(false)));

    let late = now_ms() + 60_000;
    b.sample(EMPTY, now_ms().saturating_sub(5_000));
    assert!(b.d.holds_text(b.id), "a screen from before the paste says nothing");
    b.sample(&EMPTY.replace("Type something.", "Violet"), late);
    b.sample("❯ \n", late);
    assert!(b.d.holds_text(b.id), "the words, then a screen with no dialog");
    b.sample(EMPTY, late);
    assert!(!b.d.holds_text(b.id));
    b.phone().unwrap();
}

/// The dialog that holds the words is that one alone.
#[test]
fn words_left_go_with_their_dialog() {
    let mut b = bed(Claude, questions("Which color?"));
    b.leave_text(DeliveryAnswer::Dialog(api::DialogAnswer::Text { text: "Violet".into() }));
    b.stand(questions("Which file?"));
    assert!(!b.d.holds_text(b.id));
    b.d.want_text_left();
    assert!(b.d.control.text_left.is_empty());
    b.phone().unwrap();

    // Replaced while the walk still had words in the old one's field.
    let mut b = bed(Claude, plan("add the parser"));
    let revise =
        b.d.crown_plan_revise(b.crown, uuid::Uuid::new_v4(), &b.named(), "Split it".into());
    revise.unwrap();
    let walk = b.d.control.dialog_deliveries.get_mut(&b.id).unwrap();
    walk.started = true;
    walk.walk.typed = vec![0];
    b.stand(plan("split the parser"));
    b.d.control_tick_dialogs();
    assert!(!b.walks() && !b.d.holds_text(b.id));
    b.crown().unwrap();
}

/// The crown's plan change typed and not sent is its own to send (T-1432),
/// and nobody else's, nor may the crown accept the plan over it.
#[test]
fn a_typed_change_waits_for_the_same_change() {
    let mut b = bed(Claude, plan("add the parser"));
    b.leave_text(DeliveryAnswer::Revise { text: "Split it".into(), pane: None });
    assert_eq!(b.phone().unwrap_err(), FINISH_THERE);
    assert_eq!(b.d.accept_may_press(b.id, Side::Person), Err(FINISH_THERE));
    assert!(b.crown().unwrap_err().contains("still typed"));
    let (seat, pane) = (SeatKey::primary(b.ticket), QueuedSeat::Pane(b.id));
    let parked = b.d.park_ask(seat, pane, String::new(), Asker::Person, true, false);
    assert!(parked.unwrap_err().contains("still typed"));
    let (named, session) = (b.named(), uuid::Uuid::new_v4());
    let change = |b: &mut Bed, text: &str| {
        b.d.crown_plan_revise(b.crown, session, &named, text.to_string()).map(|_| ())
    };
    assert!(change(&mut b, "Drop it").unwrap_err().contains("still typed"));
    change(&mut b, "Split it").unwrap();
}

/// A page that never asked reads the bytes it always has. One that did reads
/// `shown` on the waiting card, and nothing else that was not there.
#[test]
fn only_a_page_that_asked_reads_shown() {
    let mut b = bed(Claude, questions("Which color?"));
    let read = |b: &Bed, shown: bool| {
        let by = Principal::Local;
        let board = b.d.control_browser_board(&by, true, false, false, shown, HelperView::Hidden).0;
        let ticket = b.ticket.to_string();
        let detail =
            b.d.control_ticket_detail(
                &by,
                &ticket,
                None,
                false,
                false,
                None,
                shown,
                HelperView::Hidden,
            )
            .0;
        [board, detail].map(|reply| serde_json::to_value(reply).unwrap())
    };
    let plain = read(&b, false);
    for reply in &plain {
        let bytes = reply.to_string();
        assert!(!bytes.contains("shown") && !bytes.contains("text_left"), "{bytes}");
    }
    let mut asked = read(&b, true);
    let [board, detail] = &mut asked;
    for (card, was) in [
        (&mut board["tickets"][0], &plain[0]["tickets"][0]),
        (&mut detail["ticket"], &plain[1]["ticket"]),
    ] {
        let shown = card["agent"]["dialog"].as_object_mut().unwrap().remove("shown");
        assert_eq!(shown.unwrap(), b.d.dialog_shown(b.id).unwrap().as_str());
        // The stamp of a card's details covers the dialog, `shown` with it.
        if let Some(stamp) = was.get("detail_stamp") {
            card["detail_stamp"] = stamp.clone();
        }
    }
    assert_eq!(asked, plain);

    b.d.control.dialogs.clear();
    b.d.board.sessions[0].set_state(SessionState::Running);
    assert_eq!(read(&b, true), read(&b, false), "no card waits");
}

#[test]
fn an_empty_field_is_read_on_every_shape_a_paste_goes_into() {
    let at = |content| api::Dialog { request: "9".into(), content, shown: None };
    let ask = at(questions("Which color?"));
    assert!(field_empty(Claude, &ask, 0, EMPTY));
    assert!(!field_empty(Claude, &ask, 0, &EMPTY.replace("Type something.", "Violet")));

    let plan = at(plan("add the parser"));
    let screen =
        " Would you like to proceed?\n\n ❯ 1. Yes, auto-accept edits\n   2. Yes, manually \
                  approve edits\n   3. Tell Claude what to change\n";
    assert!(field_empty(Claude, &plan, 0, screen));
    let typed = screen.replace("Tell Claude what to change", "Split it");
    assert!(!field_empty(Claude, &plan, 0, &typed));

    let agy = "Question\n────────────────────\n\nQuestion 1/1: Which color?\n\n  1. Blue\n  2. \
               Green\n> 3. Write-in...\n\n  Your answer:\n\n\n  enter Submit · esc Back";
    assert!(field_empty(Agy, &ask, 0, agy));
    assert!(!field_empty(Agy, &ask, 0, &agy.replace("answer:\n", "answer:\n  Violet\n")));

    let api::DialogContent::Questions { questions: one } = ask.content.clone() else { panic!() };
    let mut several = one[0].clone();
    several.multi_select = true;
    let batch = at(api::DialogContent::Questions { questions: vec![one[0].clone(), several] });
    let tab = "←  ☐ Color  ✔ Submit  →\n\nWhich color?\n\n❯ 1. Blue\n  2. Green\n  3. Type \
               something.\n\nEnter to select · Esc to cancel";
    assert!(!field_empty(Claude, &batch, 0, tab), "two questions that read alike are neither's");
    let mut batch = batch;
    if let api::DialogContent::Questions { questions } = &mut batch.content {
        questions[1].question = "Which sizes?".into();
    }
    assert!(field_empty(Claude, &batch, 0, tab));
    assert!(!field_empty(Claude, &batch, 1, tab), "another question's tab");
}

/// `bed` at a question with the mod up, and a paired phone. No bridge polls
/// until the test does.
fn mod_bed() -> (Bed, BoardId, DeviceId) {
    let mut b = bed(Claude, questions("Which color?"));
    let (grant, device) = keys_resume_tests::pair_phone(&mut b.d);
    b.d.board.sessions[0].road = mesimon_core::road::Road::Mod;
    b.d.modroad.seat_bridge(b.id, &["answer"]);
    (b, grant, device)
}

impl Bed {
    /// The paired phone picks `index`, and the answer goes to the mod's queue.
    fn phone_picks(&mut self, (grant, device): (BoardId, DeviceId), command: u64, index: usize) {
        let (ticket, session) = (self.ticket.to_string(), self.id.to_string());
        let answer = api::DialogAnswer::Choice { index };
        let shown = self.d.dialog_shown(self.id);
        refused(self.d.control_dialog_answer(
            &Principal::Local,
            grant,
            device,
            command,
            &ticket,
            &session,
            "9",
            answer,
            shown.as_deref(),
        ))
        .unwrap();
        self.d.control_tick_dialogs();
    }

    /// The labels the session's bridge is handed at a poll.
    fn poll(&mut self) -> Vec<String> {
        match self.d.mod_next(self.id, None, None, vec!["answer".into()]) {
            Response::ModFrames { frames } => labels(&frames),
            _ => Vec::new(),
        }
    }

    /// The answer's confirmation window is over.
    fn run_out(&mut self) {
        let now = Instant::now();
        let walk = self.d.control.dialog_deliveries.get_mut(&self.id).unwrap();
        (walk.confirm, walk.next) = (Some(now), now);
    }

    fn receipt(&self, grant: BoardId, command: u64) -> (&str, Option<&str>) {
        match &self.d.control.receipts[&grant][&command] {
            Reply::Delivery { status, reason, .. } => (status, reason.as_deref()),
            other => panic!("{other:?}"),
        }
    }
}

fn labels(frames: &[serde_json::Value]) -> Vec<String> {
    let answers = frames.iter().filter_map(|f| f["answers"].as_object());
    answers.flat_map(|a| a.values()).map(|v| v.as_str().unwrap().to_string()).collect()
}

/// Nobody polled while the crown's answer waited out its window: it went
/// nowhere and says so, and the bridge that comes back carries the person's
/// alone. The poll may come before the tick that settles, or after it.
#[test]
fn an_answer_no_bridge_took_in_time_is_never_handed_out() {
    for polled_first in [false, true] {
        let (mut b, grant, device) = mod_bed();
        let receipt = b.crown().unwrap();
        b.d.control_tick_dialogs();
        assert_eq!(b.phone().unwrap_err(), CROWN_ANSWERING, "the frame is queued");
        b.run_out();
        if polled_first {
            assert_eq!(b.poll(), [""; 0]);
        } else {
            b.d.control_tick_dialogs();
        }
        assert!(b.d.mod_answers(b.id).is_empty() && !b.walks());
        assert_eq!(b.outcome(&receipt), ("unknown".into(), Some("pane_unreachable".into())));
        b.phone_picks((grant, device), 1, 0);
        assert_eq!(b.poll(), ["Blue"]);
    }
}

/// A frame handed out whose ack never came is handed out again, and goes with
/// its receipt too: the next answer's claim stands alone.
#[test]
fn a_handed_answer_is_repeated_only_while_its_claim_stands() {
    let (mut b, grant, device) = mod_bed();
    let receipt = b.crown().unwrap();
    b.d.control_tick_dialogs();
    assert_eq!(b.poll(), ["Green"]);
    assert_eq!(b.poll(), ["Green"], "the first reply was lost");
    b.run_out();
    b.d.control_tick_dialogs();
    assert_eq!(b.outcome(&receipt), ("input_sent".into(), None));
    b.phone_picks((grant, device), 1, 0);
    assert_eq!(b.poll(), ["Blue"]);
}

/// The card, the grant and the crown are read again where the frame leaves.
#[test]
fn an_answer_is_judged_again_at_the_bridge() {
    type Change = fn(&mut Bed, BoardId, DeviceId);
    let changes: [(&str, Change); 5] = [
        ("another question, one request", |b, _, _| b.stand(questions("Which file?"))),
        ("the pane a wake opened", |b, _, _| b.d.board.sessions[0].pane_key = Some("1:%2".into())),
        ("the dialog gone", |b, _, _| b.d.board.sessions[0].set_state(SessionState::Running)),
        ("the grant revoked", |b, grant, _| {
            b.d.control.stored.as_mut().unwrap().grants.retain(|g| g.id != grant);
        }),
        ("the phone withheld", |b, _, device| _ = b.d.control.withheld.insert(device)),
    ];
    for (what, change) in changes {
        for handed in [false, true] {
            let (mut b, grant, device) = mod_bed();
            b.phone_picks((grant, device), 1, 0);
            if handed {
                assert_eq!(b.poll(), ["Blue"], "{what}");
            }
            change(&mut b, grant, device);
            assert_eq!(b.poll(), [""; 0], "{what}, handed {handed}");
            assert!(b.d.mod_answers(b.id).is_empty(), "{what}");
            if !handed {
                assert!(!b.walks(), "{what}");
                assert_eq!(b.receipt(grant, 1), ("unknown", Some("state_changed")), "{what}");
            }
        }
    }

    let (mut b, ..) = mod_bed();
    let receipt = b.crown().unwrap();
    b.d.control_tick_dialogs();
    b.d.board.crown = None;
    assert_eq!(b.poll(), [""; 0], "the crown taken off");
    assert_eq!(b.outcome(&receipt), ("unknown".into(), Some("state_changed".into())));
}

/// A bridge already waiting gets the answer in the pass that queues it.
#[test]
fn a_parked_bridge_is_handed_the_answer_at_once() {
    let (mut b, grant, device) = mod_bed();
    assert_eq!(b.poll(), [""; 0]);
    let park = b.d.mod_park.take().expect("the poll parks");
    let (tx, rx) = channel();
    assert!(b.d.mod_park_reply(park, tx).is_none());
    b.phone_picks((grant, device), 1, 0);
    let Response::ModFrames { frames } = rx.try_recv().unwrap().response else { panic!("frames") };
    assert_eq!(labels(&frames), ["Blue"]);
}

/// Codex goes from one approval to the next while the first one's receipt
/// waits: settling the first leaves the second's card, and its answer goes.
#[test]
fn an_approvals_receipt_leaves_the_next_approval() {
    use crate::agents::codex::{Ask, AskKind};
    let ask = |id: &str, command: &str| Ask {
        id: id.into(),
        kind: AskKind::Approval {
            what: "command".into(),
            command: Some(command.into()),
            cwd: Some("/w".into()),
            reason: None,
            decisions: Vec::new(),
        },
    };
    // The next approval's id, and whether the pane is another one: a wake
    // starts the count again.
    for (next, woken) in [("10", false), ("9", true)] {
        let mut b = bed(Codex, plan("x"));
        let (grant, _) = keys_resume_tests::pair_phone(&mut b.d);
        let reason = Reason::Permission;
        b.d.board.sessions[0].set_state(SessionState::RequiresAction { reason });
        b.d.control_codex_ask(b.id, Some(&ask("9", "/bin/zsh -lc ls")), None);
        let approve = |b: &mut Bed, command: u64, request: &str| {
            let (ticket, session) = (b.ticket.to_string(), b.id.to_string());
            let shown = b.d.permission_shown(b.id);
            let allow = api::PermissionDecision::Allow;
            let by = Principal::Local;
            let shown = shown.as_deref();
            b.d.control_permission_answer(
                &by, "p", command, &ticket, &session, request, allow, shown,
            )
        };
        refused(approve(&mut b, 1, "9")).unwrap();
        // Its key went in, and the receipt waits.
        let walk = b.d.control.dialog_deliveries.get_mut(&b.id).unwrap();
        walk.confirm = Some(Instant::now() + DIALOG_CONFIRM);
        if woken {
            b.d.board.sessions[0].pane_key = Some("1:%2".into());
            b.d.control_codex_ask(b.id, None, None);
        }
        let second = ask(next, "/bin/zsh -lc pwd");
        b.d.control_codex_ask(b.id, Some(&second), None);
        b.d.control_tick_dialogs();
        assert_eq!(b.receipt(grant, 1), ("answered", None), "{next}");
        b.d.control_codex_ask(b.id, Some(&second), None);
        let card = b.d.control.permissions.get(&b.id).expect("the next approval's card");
        assert_eq!(card.projection.input["command"], "/bin/zsh -lc pwd");
        refused(approve(&mut b, 2, next)).unwrap();
    }
}
