//! The answer sheet on the ticket page (T-1607): keys, pointer hits and
//! frames through `App`, the writes it sends recorded at the transport.
use super::*;
use crate::client::Transport;
use mesimon_core::command::{Command, Response};
use serde_json::Value;
use std::{cell::RefCell, rc::Rc};

pub(super) const PAPER: &str = "Which paper for the winter catalogue?";
pub(super) const PAPER_WHY: &str = "Recycled matte is 42 cents a copy, silk 58; both include tax.";
pub(super) const MATTE: &str = "Recycled matte";
pub(super) const SILK: &str = "Silk";
pub(super) const RUN: &str = "How many copies should we print?";
pub(super) const FOUR: &str = "400 copies";
pub(super) const TWO: &str = "200 copies";
pub(super) const SIZES: [(u16, u16); 2] = [(80, 24), (120, 30)];

pub(super) fn hand(id: &str, reason: &str, ask: Value, at: u64) -> Value {
    json!({"id":id,"by":format!("agent:{}",uuid_n(51)),"at_ms":at,"reason":reason,
           "ask":ask,"revision":1,"conversation":"cat-51","status":"open"})
}

pub(super) fn paper() -> Value {
    hand(
        "paper",
        PAPER,
        json!({"kind":"decision","why":PAPER_WHY,"options":[MATTE,SILK],"recommend":MATTE}),
        1730973600000,
    )
}

pub(super) fn run() -> Value {
    hand(
        "run",
        RUN,
        json!({"kind":"decision","why":"A short run costs 5 cents more a copy.","options":[FOUR,TWO]}),
        1730973660000,
    )
}

pub(super) fn snapshot(hands: Vec<Value>) -> Board {
    let mut b = board(0, false);
    let t = b.ticket_mut(ulid_n(5)).unwrap();
    t.title = "Print the winter catalogue".into();
    t.open_hands = serde_json::from_value(json!(hands)).unwrap();
    let session = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    session.kind = SessionKind::Agy;
    session.agy_conversation_id = Some("cat-51".into());
    b
}

// The fake supplies ordinary reads; only the fixture's snapshots and the
// serialized writes cross this tap.
struct Tap {
    inner: Box<dyn Transport>,
    writes: Rc<RefCell<Vec<Value>>>,
    snapshot: Rc<RefCell<Board>>,
    refuse: Rc<RefCell<Option<String>>>,
}

impl Transport for Tap {
    fn poll_event(&mut self) -> bool {
        false
    }

    fn request(&mut self, command: Command) -> anyhow::Result<Response> {
        if command.meta().action != mesimon_core::authorize::Action::Read {
            self.writes.borrow_mut().push(serde_json::to_value(&command)?);
            if matches!(
                command,
                Command::SendHandAnswers { .. }
                    | Command::ResendHandAnswers { .. }
                    | Command::CancelUndeliveredHandAnswers { .. }
            ) {
                if let Some(message) = self.refuse.borrow().clone() {
                    return Ok(Response::Err { message });
                }
                return Ok(Response::Ok);
            }
        }
        let mut response = self.inner.request(command)?;
        if let Response::Board { board, .. } = &mut response {
            *board = self.snapshot.borrow().clone();
        }
        Ok(response)
    }
}

pub(super) struct Page {
    pub app: App,
    pub size: (u16, u16),
    writes: Rc<RefCell<Vec<Value>>>,
    snapshot: Rc<RefCell<Board>>,
    pub refuse: Rc<RefCell<Option<String>>>,
}

impl Page {
    pub fn new(b: Board, size: (u16, u16)) -> Self {
        Self::themed(b, size, Profile::TrueColor)
    }
    pub fn themed(b: Board, size: (u16, u16), profile: Profile) -> Self {
        let writes = Rc::default();
        let refuse = Rc::default();
        let snapshot = Rc::new(RefCell::new(b.clone()));
        let tap = Tap {
            inner: app_graphite(b).client,
            writes: Rc::clone(&writes),
            snapshot: snapshot.clone(),
            refuse: Rc::clone(&refuse),
        };
        let mut app = App::new(
            Box::new(tap),
            "/repo/kanban-tui".into(),
            Theme::new(Flavor::Graphite, profile),
        )
        .unwrap()
        .with_spin_held();
        app.now = || 1_800_000_000_000;
        app.opener = Some("open".into());
        app.reconcile_train();
        app.reconcile_worn_theme();
        let mut p = Self { app, size, writes, snapshot, refuse };
        hand_rail::open_ticket(&mut p.app);
        select_hand_from_top(&mut p.app, 0);
        p.frame();
        p.writes.borrow_mut().clear();
        p
    }
    pub fn frame(&self) -> ratatui::buffer::Buffer {
        cells(&self.app, self.size.0, self.size.1)
    }
    pub fn lines(&self) -> Vec<String> {
        lines_of(&self.frame())
    }
    pub fn text(&self) -> String {
        self.lines().join("\n")
    }
    pub fn key(&mut self, code: KeyCode, mods: KeyModifiers) {
        self.frame();
        self.app.handle_key(code, mods).unwrap();
        self.app.poll_page_transcript();
    }
    pub fn press(&mut self, code: KeyCode) {
        self.key(code, KeyModifiers::NONE);
    }
    pub fn enter(&mut self) {
        self.press(KeyCode::Enter);
    }
    pub fn typed(&mut self, words: &str) {
        for c in words.chars() {
            self.press(KeyCode::Char(c));
        }
    }
    pub fn refresh(&mut self, b: Board) {
        *self.snapshot.borrow_mut() = b;
        self.app.refresh().unwrap();
        self.app.poll_page_transcript();
    }
    pub fn untouched(&self) {
        assert_eq!(*self.writes.borrow(), Vec::<Value>::new(), "nothing sent");
    }
    pub fn writes(&self) -> Vec<Value> {
        self.writes.borrow().clone()
    }
    /// The one write sent, its operation checked and taken off.
    pub fn sent(&self, expected: Value) {
        let log = self.writes.borrow();
        assert_eq!(log.len(), 1, "one explicit submission: {log:?}");
        let mut cmd = log[0].clone();
        let op = cmd.as_object_mut().unwrap().remove("operation").expect("retry identity");
        assert!(op.as_str().is_some_and(|s| !s.trim().is_empty()));
        assert_eq!(cmd, json!({"cmd":"send_hand_answers","ticket":ulid_n(5),"answers":expected}));
    }
    pub fn clear(&self) {
        self.writes.borrow_mut().clear();
    }
}

pub(super) fn answer(id: &str, kind: &str, text: &str) -> Value {
    json!({"id":id,"revision":1,"kind":kind,"text":text})
}

pub(super) fn noted(id: &str, kind: &str, text: &str, note: &str) -> Value {
    json!({"id":id,"revision":1,"kind":kind,"text":text,"note":note})
}

pub(super) fn question() -> Value {
    hand(
        "back",
        "What should the back cover say?",
        json!({"kind":"question","why":"The printer needs it today."}),
        1730973720000,
    )
}

pub(super) fn step() -> Value {
    hand(
        "proof",
        "Approve the proof on the printer’s site",
        json!({"kind":"step","why":"They print once it is approved.",
               "url":"https://example.com/proofs/winter"}),
        1730973780000,
    )
}

pub(super) fn notice() -> Value {
    hand(
        "quote",
        "The quote holds until 15 December",
        json!({"kind":"notice","why":"After that the price may change."}),
        1730973840000,
    )
}

pub(super) fn legacy() -> Value {
    let mut h = paper();
    h.as_object_mut().unwrap().remove("ask");
    h
}

/// `paper` in a recovery state, its last answer recorded.
pub(super) fn recovering(status: &str) -> Value {
    let mut h = paper();
    h["status"] = json!(status);
    h["responses"] = json!([{"kind":"answer","text":SILK,"revision":1,"operation":uuid_n(9),
        "position":0,"queued_ms":1,"note":"Heavier stock please."}]);
    h
}

fn golden_of(name: &str, p: &Page) {
    golden(&format!("person_hands/{name}_{}x{}", p.size.0, p.size.1), &p.lines());
}

// ---- goldens ---------------------------------------------------------------

#[test]
fn answer_frames_at_both_sizes() {
    for size in SIZES {
        let mut p = Page::new(snapshot(vec![paper(), run()]), size);
        golden_of("answer_selected", &p);
        p.enter();
        golden_of("answer_choose", &p);
        p.press(KeyCode::Char('c'));
        p.typed("Is the silk heavier?");
        golden_of("answer_clarify", &p);
        p.press(KeyCode::Esc);
        p.enter();
        p.press(KeyCode::Char('n'));
        p.typed("The client wants it to feel premium.");
        p.enter();
        golden_of("answer_confirm", &p);
        p.untouched();
    }
}

#[test]
fn answer_frames_at_120() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.enter();
    golden_of("answer_confirm_arrive", &p);
    p.press(KeyCode::Char('n'));
    p.typed("Premium feel");
    golden_of("answer_confirm_note_edit", &p);
    p.enter();
    // Keep it: on to the run's choices, then its answer sends both.
    p.press(KeyCode::Down);
    p.press(KeyCode::Down);
    p.enter();
    p.press(KeyCode::Char('1'));
    golden_of("answer_confirm_last", &p);
    p.press(KeyCode::Esc);
    p.press(KeyCode::Esc);
    p.press(KeyCode::Up);
    p.enter();
    golden_of("answer_kept", &p);
    p.untouched();
    for (name, h) in
        [("answer_notice", notice()), ("answer_step", step()), ("answer_legacy", legacy())]
    {
        let mut p = Page::new(snapshot(vec![h]), (120, 30));
        p.enter();
        golden_of(name, &p);
    }
    let mut p = Page::new(snapshot(vec![question()]), (120, 30));
    p.enter();
    p.typed("The shop’s opening hours");
    golden_of("answer_write", &p);
    for status in ["delivery_unknown", "asker_unavailable", "stale", "unsafe_input"] {
        let mut p = Page::new(snapshot(vec![recovering(status)]), (120, 30));
        p.enter();
        golden_of(&format!("answer_{status}"), &p);
    }
    // Renewed while a draft was open: the sheet says the ask changed.
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.press(KeyCode::Char('2'));
    p.press(KeyCode::Char('n'));
    p.typed("Heavier stock please.");
    p.enter();
    let mut renewed = paper();
    renewed["revision"] = json!(2);
    renewed["reason"] = json!("Which paper, now that silk is on offer?");
    p.refresh(snapshot(vec![renewed, run()]));
    golden_of("answer_renewed", &p);
    p.untouched();
}

#[test]
fn answer_mono_frames() {
    let mut p = Page::themed(snapshot(vec![paper(), run()]), (120, 30), Profile::Mono);
    p.enter();
    golden_of("answer_mono_choose", &p);
    p.enter();
    golden_of("answer_mono_confirm", &p);
}

#[test]
fn a_forge_ask_wraps_its_head_and_its_options_whole() {
    let head = "71bc3a9e4f0d2c8b5a6e1f7d9c3b2a4e5f6d7c8b";
    let long = "Merge MR !42 at its current head once staging has finished deploying";
    let h = hand(
        "merge",
        "May I merge MR !42?",
        json!({"kind":"decision","why":"CI passed. Staging is pending.",
               "url":"https://git.example/shop/-/merge_requests/42",
               "options":[long,"Hold MR !42"],
               "forge_target":{"forge":"gitlab","project":"shop","number":42,
                               "head_oid":head,"action":"merge","grant":long}}),
        1730973600000,
    );
    let mut p = Page::new(snapshot(vec![h]), (80, 24));
    p.enter();
    let text = p.text();
    assert!(text.contains(head), "the whole head id: {text}");
    assert!(text.contains("finished deploying"), "the option wraps, never cut: {text}");
    golden_of("answer_forge_wrap", &p);
}

// ---- keys ------------------------------------------------------------------

#[test]
fn three_enters_send_the_first_choice_and_nothing_before() {
    for size in SIZES {
        let mut p = Page::new(snapshot(vec![paper(), run()]), size);
        p.enter();
        p.untouched();
        p.enter();
        p.untouched();
        assert!(p.text().contains("not sent yet"), "the confirm step says so");
        p.enter();
        p.sent(json!([answer("paper", "answer", MATTE)]));
        assert!(p.app.answers.sheet.is_none(), "the sheet closes");
        // The cursor moves on to the next open ask.
        assert_eq!(p.app.selected_hand(ulid_n(5)), Some("run"));
    }
}

#[test]
fn a_held_enter_sends_nothing_twice() {
    use ratatui::crossterm::event::{KeyEvent, KeyEventKind, KeyEventState};
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.enter();
    let repeat = KeyEvent {
        code: KeyCode::Enter,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Repeat,
        state: KeyEventState::NONE,
    };
    p.frame();
    p.app.on_terminal_key(repeat).unwrap();
    p.untouched();
    assert!(p.app.answers.sheet.is_some());
}

#[test]
fn a_digit_chooses_and_jk_move_without_sending() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.press(KeyCode::Char('2'));
    assert!(p.text().contains(&format!("▎ {SILK}")), "{}", p.text());
    for c in ['j', 'j', 'k', 'j', 'k', 'k'] {
        p.press(KeyCode::Char(c));
    }
    // Letters typed on the confirm step reach nobody.
    p.typed("yes please");
    p.untouched();
    p.press(KeyCode::Char('k'));
    p.enter();
    p.sent(json!([answer("paper", "answer", SILK)]));
}

#[test]
fn a_note_goes_in_its_own_field() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.enter();
    p.press(KeyCode::Char('n'));
    p.typed("The client wants it to feel premium.");
    p.enter();
    p.untouched();
    p.enter();
    p.sent(json!([noted("paper", "answer", MATTE, "The client wants it to feel premium.")]));
}

#[test]
fn esc_steps_back_one_and_keeps_what_was_chosen_and_written() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.press(KeyCode::Char('2'));
    p.press(KeyCode::Char('n'));
    p.typed("Heavier");
    p.enter();
    p.press(KeyCode::Esc);
    // Back on the choices, the cursor on the one chosen.
    let text = p.text();
    assert!(text.contains(&format!("❯ 2  {SILK}")), "{text}");
    p.press(KeyCode::Esc);
    assert!(p.app.answers.sheet.is_none(), "Esc closes the choices");
    p.enter();
    assert!(p.text().contains(&format!("❯ 2  {SILK}")), "reopened where it was");
    p.enter();
    assert!(p.text().contains("Note: “Heavier”"), "the note is kept");
    p.untouched();
}

#[test]
fn clarify_types_the_question_alone_and_sends_it_alone() {
    for from_page in [true, false] {
        let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
        if !from_page {
            p.enter();
        }
        p.press(KeyCode::Char('c'));
        p.typed("Is the silk heavier?");
        let text = p.text();
        assert!(!text.contains("withdraw it if resolved"), "no template: {text}");
        assert!(!text.contains("> Which paper"), "no quote: {text}");
        assert!(text.contains("❯ Is the silk heavier?"), "{text}");
        p.untouched();
        p.press(KeyCode::Esc);
        p.press(KeyCode::Char('c'));
        assert!(p.text().contains("❯ Is the silk heavier?"), "Esc keeps the words");
        p.enter();
        p.sent(json!([answer("paper", "clarify", "Is the silk heavier?")]));
        assert!(p.app.answers.sheet.is_none());
        assert_eq!(p.app.selected_hand(ulid_n(5)), Some("paper"));
    }
}

#[test]
fn an_empty_question_takes_no_enter() {
    let mut p = Page::new(snapshot(vec![paper()]), (120, 30));
    p.press(KeyCode::Char('c'));
    p.enter();
    p.typed("   ");
    p.enter();
    p.untouched();
    assert!(p.app.answers.sheet.is_some());
}

#[test]
fn the_scope_names_each_step() {
    use mesimon_core::keymap::Scope;
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    assert_eq!(p.app.scope(), Scope::Ticket);
    let footer = p.lines().last().unwrap().clone();
    assert!(footer.contains("enter answer ∙ c clarify"), "{footer}");
    assert!(!footer.contains("X lower"), "a typed ask is answered, not lowered: {footer}");
    p.enter();
    assert_eq!(p.app.scope(), Scope::Answer);
    assert!(p.lines().last().unwrap().starts_with(" ANSWER"));
    assert!(p.text().contains("↑↓ 1-2 choose ∙ enter next ∙ c clarify ∙ esc close"));
    p.press(KeyCode::Char('c'));
    assert_eq!(p.app.scope(), Scope::Clarify);
    assert!(p.lines().last().unwrap().starts_with(" CLARIFY"));
    p.press(KeyCode::Esc);
    p.enter();
    p.press(KeyCode::Char('n'));
    assert_eq!(p.app.scope(), Scope::AnswerNote);
    assert!(p.lines().last().unwrap().starts_with(" NOTE"));
}

// ---- pointer ---------------------------------------------------------------

#[test]
fn every_row_is_a_hit_and_a_click_outside_sends_nothing() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    let at = spot_of(&p.lines(), &format!("2  {SILK}"));
    click(&mut p.app, at);
    assert!(p.text().contains(&format!("▎ {SILK}")), "the click chose: {}", p.text());
    let lines = p.lines();
    let back = spot_of(&lines, "Back to the choices");
    click(&mut p.app, back);
    assert!(p.text().contains("Clarify…"), "back on the choices");
    // Outside the sheet: it closes, nothing sent.
    click(&mut p.app, (110, 28));
    assert!(p.app.answers.sheet.is_none());
    p.untouched();
    // Reopened as it was closed: the cursor on the choice made.
    p.enter();
    p.enter();
    let send = spot_of(&p.lines(), "Send to agy now");
    click(&mut p.app, send);
    p.sent(json!([answer("paper", "answer", SILK)]));
}

// ---- ink -------------------------------------------------------------------

fn recedes(p: &Page, x: u16, y: u16, unlit: &ratatui::buffer::Buffer) -> bool {
    let lit = p.frame();
    lit[(x, y)].fg != unlit[(x, y)].fg
}

#[test]
fn the_lit_ask_alone_keeps_its_ink_and_its_ground_is_the_pages() {
    let p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    let lit = p.frame();
    let lines = lines_of(&lit);
    let theme = &p.app.theme;
    let (bx, by) = spot_of(&lines, "▎ ! agy raised a hand");
    assert_eq!(lit[(bx, by)].fg, theme.attn, "the bar wears the needs-you colour");
    let (qx, qy) = spot_of(&lines, PAPER);
    assert_eq!(lit[(qx, qy)].bg, theme.bg.unwrap(), "the ask is on the page's ground");
    // The other ask recedes; the rail keeps its ink.
    let (ox, oy) = spot_of(&lines, RUN);
    assert_ne!(lit[(ox, oy)].fg, theme.attn, "the other ask recedes");
    let (rx, ry) = spot_of(&lines, "SESSIONS");
    assert_eq!(lit[(rx, ry)].fg, theme.rest.dim1, "the rail stays lit");
}

#[test]
fn under_the_sheet_only_the_asks_head_and_question_stay_lit() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    let before = p.frame();
    p.enter();
    let open = p.frame();
    let lines = lines_of(&open);
    let theme = &p.app.theme;
    let (hx, hy) = spot_of(&lines, "▎ ! agy raised a hand");
    assert_eq!(open[(hx, hy)].fg, theme.attn);
    let (qx, qy) = spot_of(&lines, PAPER);
    assert_eq!(open[(qx, qy)].fg, before[(qx, qy)].fg, "the question stays lit");
    for word in ["SESSIONS", "NEEDS YOU", "TICKET"] {
        let (x, y) = spot_of(&lines, word);
        assert_ne!(open[(x, y)].fg, before[(x, y)].fg, "{word} recedes");
    }
    let _ = recedes;
}

#[test]
fn one_saturated_colour_in_the_sheet_only_marks_and_bars() {
    for open in [1, 2] {
        let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
        for _ in 0..open {
            p.enter();
        }
        let buf = p.frame();
        let theme = &p.app.theme;
        let frame = *p.app.frames.borrow().last().expect("the sheet's frame");
        for y in frame.y..frame.bottom() {
            for x in frame.x..frame.right() {
                let c = &buf[(x, y)];
                if c.fg == theme.attn && c.symbol() != " " {
                    assert!(["!", "▎"].contains(&c.symbol()), "{:?} at {x},{y}", c.symbol());
                }
                assert_ne!(c.bg, theme.attn, "no needs-you ground");
            }
        }
    }
}

// ---- placement -------------------------------------------------------------

#[test]
fn the_sheet_hangs_inside_the_conversation_and_keeps_the_footer() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    let lines = p.lines();
    let frame = *p.app.frames.borrow().last().unwrap();
    let rail = rail_heading_x(&lines);
    assert!(frame.right() < rail, "the rail is not covered: {frame:?}");
    assert!(frame.bottom() <= 28, "the footer and the row above it stay: {frame:?}");
    let (_, head) = spot_of(&lines, "▎ ! agy raised a hand");
    assert_eq!(frame.y, head + 2, "hung under the head and the question");
    assert!(lines[frame.y as usize].contains('┴'), "a notch toward the ask");
    // The shin stands where it stood.
    assert!(lines.iter().any(|l| l.contains("████████████")));

    let mut p = Page::new(snapshot(vec![paper(), run()]), (80, 24));
    p.enter();
    let text = p.text();
    assert!(text.contains(&format!("! {PAPER}")) && text.contains(&format!("! {RUN}")), "{text}");
    let frame = *p.app.frames.borrow().last().unwrap();
    assert!(frame.bottom() <= 22, "{frame:?}");
}

// ---- links -----------------------------------------------------------------

#[test]
fn a_picked_link_owns_enter_in_the_sheet() {
    let mut p = Page::new(snapshot(vec![step()]), (120, 30));
    p.enter();
    p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
    p.enter();
    p.untouched();
    assert!(p.app.status.contains("opening https://example.com/proofs/winter"), "{}", p.app.status);
    assert!(p.app.answers.sheet.is_some(), "the sheet stays");
    p.enter();
    assert!(p.text().contains("not sent yet"), "Enter is the row's again");
}

// ---- batch -----------------------------------------------------------------

#[test]
fn keep_moves_on_and_one_batch_goes_in_ask_order() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.press(KeyCode::Char('2'));
    let keep = spot_of(&p.lines(), "Keep it and answer agy’s other ask first (1 left)");
    click(&mut p.app, keep);
    p.untouched();
    assert_eq!(p.app.selected_hand(ulid_n(5)), Some("run"));
    let text = p.text();
    assert!(text.contains("ANSWER agy ∙ decision ∙ 2 of 2"), "{text}");
    assert!(text.contains(" kept"), "the kept row says so: {text}");
    p.press(KeyCode::Char('1'));
    let text = p.text();
    assert!(text.contains("Send both answers to agy"), "{text}");
    assert!(text.contains(&format!("Kept for agy: {SILK}")), "{text}");
    p.enter();
    p.sent(json!([answer("paper", "answer", SILK), answer("run", "answer", FOUR)]));
    assert!(p.app.answers.kept.is_empty());
}

#[test]
fn b_sends_the_kept_answers_once_and_a_changed_one_holds_the_batch() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.press(KeyCode::Char('2'));
    p.press(KeyCode::Down);
    p.press(KeyCode::Down);
    p.enter();
    p.press(KeyCode::Esc);
    let footer = p.lines().last().unwrap().clone();
    assert!(footer.contains("1 kept (not sent) ∙ b send kept now"), "{footer}");
    // The asker renews the kept ask: the batch waits for a review.
    let mut renewed = paper();
    renewed["revision"] = json!(2);
    p.refresh(snapshot(vec![renewed, run()]));
    assert!(p.text().contains("changed"), "{}", p.text());
    p.press(KeyCode::Char('b'));
    p.untouched();
    // Back as it was: `b` sends it, once.
    p.refresh(snapshot(vec![paper(), run()]));
    p.press(KeyCode::Char('b'));
    p.sent(json!([answer("paper", "answer", SILK)]));
    p.press(KeyCode::Char('b'));
    assert_eq!(p.writes().len(), 1, "nothing kept to send twice");
}

#[test]
fn a_kept_answer_reopens_as_kept_and_discards() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.press(KeyCode::Char('2'));
    p.press(KeyCode::Down);
    p.press(KeyCode::Down);
    p.enter();
    p.press(KeyCode::Esc);
    p.press(KeyCode::Up);
    p.enter();
    let text = p.text();
    assert!(text.contains("kept, not sent") && text.contains("Discard the kept answer"), "{text}");
    assert!(text.contains("Change the choice"), "{text}");
    p.press(KeyCode::Char('d'));
    assert!(p.app.answers.kept.is_empty());
    assert!(!p.text().contains(" kept"), "{}", p.text());
    p.untouched();
}

// ---- kinds and recovery ----------------------------------------------------

#[test]
fn a_notice_is_got_and_sends_the_acknowledgement_alone() {
    let mut p = Page::new(snapshot(vec![notice()]), (120, 30));
    p.enter();
    p.enter();
    p.sent(json!([answer("quote", "acknowledge", "Acknowledge")]));
}

#[test]
fn a_question_is_written_reviewed_then_sent() {
    let mut p = Page::new(snapshot(vec![question()]), (120, 30));
    p.enter();
    p.typed("Opening hours");
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    p.typed("and the phone number");
    p.enter();
    let text = p.text();
    assert!(text.contains("not sent yet") && !text.contains("Add a note"), "{text}");
    p.untouched();
    p.enter();
    p.sent(json!([answer("back", "answer", "Opening hours\nand the phone number")]));
}

#[test]
fn a_step_is_reported_with_what_happened() {
    let mut p = Page::new(snapshot(vec![step()]), (120, 30));
    p.enter();
    p.enter();
    assert!(p.text().contains("Add what happened (optional)…"));
    p.press(KeyCode::Char('n'));
    p.typed("Approved at 10:40");
    p.enter();
    p.enter();
    p.sent(json!([noted("proof", "done", "I’ve done it", "Approved at 10:40")]));
}

#[test]
fn a_hand_of_words_alone_offers_its_session_and_x_on_the_page() {
    let mut p = Page::new(snapshot(vec![legacy()]), (120, 30));
    let footer = p.lines().last().unwrap().clone();
    assert!(footer.contains("X lower"), "{footer}");
    p.enter();
    let text = p.text();
    assert!(text.contains("agy gave no choices.") && text.contains("Lower the hand"), "{text}");
    p.enter();
    assert!(p.app.answers.sheet.is_none());
    assert!(matches!(p.app.rail_row(), Some(crate::app::RailRow::Session(_))), "on its session");
    p.untouched();
}

#[test]
fn recovery_states_offer_only_what_they_can() {
    let mut p = Page::new(snapshot(vec![recovering("delivery_unknown")]), (120, 30));
    p.enter();
    assert!(p.text().contains("it may reach agy twice"));
    p.enter();
    p.untouched();
    assert!(p.text().contains("enter again sends"));
    p.enter();
    let w = p.writes();
    assert_eq!(w.len(), 1);
    assert_eq!(w[0]["cmd"], "resend_hand_answers");
    assert_eq!(w[0]["previous_operation"], json!(uuid_n(9)));
    assert_eq!(w[0]["accept_duplicate"], json!(true));

    let mut p = Page::new(snapshot(vec![recovering("asker_unavailable")]), (120, 30));
    p.enter();
    p.enter();
    let w = p.writes();
    assert_eq!(w[0]["cmd"], "cancel_undelivered_hand_answers");
    assert_eq!(w[0]["operation"], json!(uuid_n(9)));

    let mut p = Page::new(snapshot(vec![recovering("stale")]), (120, 30));
    p.enter();
    let text = p.text();
    assert!(!text.contains("Send") && text.contains(SILK), "{text}");
    p.enter();
    p.untouched();

    let mut p = Page::new(snapshot(vec![recovering("unsafe_input")]), (120, 30));
    p.enter();
    assert!(p.text().contains(&format!("❯ {SILK}")), "the held words, to edit");
}

#[test]
fn a_refused_send_keeps_the_sheet_and_says_why() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    *p.refuse.borrow_mut() = Some("asker unavailable".into());
    p.enter();
    p.enter();
    p.enter();
    assert!(p.app.answers.sheet.is_some());
    assert!(p.text().contains("asker unavailable"), "{}", p.text());
}

#[test]
fn leaving_the_page_sends_nothing_and_keeps_what_was_kept() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.press(KeyCode::Char('2'));
    p.press(KeyCode::Down);
    p.press(KeyCode::Down);
    p.enter();
    p.press(KeyCode::Esc);
    p.press(KeyCode::Esc);
    assert!(matches!(p.app.screen, Screen::Board), "Esc reaches the board");
    p.untouched();
    hand_rail::open_ticket(&mut p.app);
    assert_eq!(p.app.kept_count(), 1);
    p.untouched();
}

// ---- clean rows ------------------------------------------------------------

/// A delivered answer's prompt, in each provider's own record, reads as
/// the person's words and note on the page and in the `{ }` dialog alike:
/// the bytes the daemon composed never show.
#[test]
fn a_delivered_answer_reads_as_the_persons_words() {
    use mesimon_core::crownact::words_key;
    let sent_ms = 1_800_000_000_000u64;
    let at = "2027-01-15T08:00:01Z";
    let composed = format!("{SILK}\nNote: Heavier stock please.");
    let clarify_composed =
        format!("Is the silk heavier?\n> {PAPER}\n{}", mesimon_core::person_hand::CLARIFY_TAIL);
    for kind in [SessionKind::Claude, SessionKind::Codex, SessionKind::Agy] {
        for (words, shown, response) in [
            (
                composed.clone(),
                format!("{SILK}\nNote: Heavier stock please."),
                json!({"kind":"answer","text":SILK,"note":"Heavier stock please."}),
            ),
            (
                clarify_composed.clone(),
                "Is the silk heavier?".to_string(),
                json!({"kind":"clarify","text":"Is the silk heavier?"}),
            ),
        ] {
            let line = match kind {
                SessionKind::Claude => json!({"uuid":"u1","type":"user","timestamp":at,
                    "message":{"role":"user","content":words}}),
                SessionKind::Codex => json!({"timestamp":at,"type":"response_item",
                    "payload":{"type":"message","role":"user",
                               "content":[{"type":"input_text","text":words}]}}),
                _ => json!({"step_index":0,"source":"USER_EXPLICIT","type":"USER_INPUT",
                    "status":"DONE","created_at":at,
                    "content":format!("<USER_REQUEST>\n{words}\n</USER_REQUEST>")}),
            };
            let reply = match kind {
                SessionKind::Claude => json!({"uuid":"u2","type":"assistant","timestamp":at,
                    "message":{"content":[{"type":"text","text":"Thanks."}]}}),
                SessionKind::Codex => json!({"timestamp":at,"type":"response_item",
                    "payload":{"type":"message","role":"assistant",
                               "content":[{"type":"output_text","text":"Thanks."}]}}),
                _ => json!({"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE",
                    "status":"DONE","created_at":at,"content":"Thanks."}),
            };
            let path = write_transcript(
                &format!("delivered-{kind:?}-{}", words.len()),
                &format!("{line}\n{reply}\n"),
            );
            let mut h = paper();
            h["status"] = json!("waiting");
            let mut r = response.clone();
            r["revision"] = json!(1);
            r["operation"] = json!(uuid_n(9));
            r["position"] = json!(0);
            r["queued_ms"] = json!(sent_ms - 10);
            r["recipient"] = json!({"session":uuid_n(51),"conversation":"cat-51"});
            r["wire_key"] = json!(words_key(&words).to_string());
            r["sent_ms"] = json!(sent_ms);
            h["responses"] = json!([r]);
            let mut b = snapshot(vec![h]);
            let rec = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
            rec.kind = kind;
            rec.transcript_path = Some(path.display().to_string());
            let rec = rec.clone();
            let hands = crate::transcript::hands_for(&b, &rec);
            let t = crate::transcript::Transcript::open_with(&rec, None, hands)
                .unwrap_or_else(|| panic!("{kind:?} transcript"));
            let prompt = t
                .messages()
                .iter()
                .find(|m| m.kind == mesimon_core::mesophon::RowKind::Prompt)
                .unwrap_or_else(|| panic!("{kind:?}: a prompt"));
            assert_eq!(
                t.text(prompt).trim(),
                shown,
                "{kind:?}: {:?} {} {}",
                t.messages().iter().map(|m| (m.kind, m.ms)).collect::<Vec<_>>(),
                words_key(t.text(prompt)),
                words_key(&words)
            );
            assert!(!t.text(prompt).contains(mesimon_core::person_hand::CLARIFY_TAIL));
        }
    }
}

// ---- review fixes (T-1543's cold read) -------------------------------------

const RENEWED: &str = "Which paper, now that the silk is 300 gsm?";
const ASKED: &str = "Is the silk heavier?";
/// The paper ask's first raise, the question back, the renewal.
const T1: u64 = 1730973600000;
const T_ASKED: u64 = 1730973660000;
const T2: u64 = 1730973720000;

fn iso(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil from days (Howard Hinnant's), for the fixture's ISO stamps.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn agy_call(step: usize, ms: u64, reason: &str) -> Value {
    json!({"step_index":step,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE",
        "created_at":iso(ms),"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"mesimon",
        "ToolName":"raise_hand","Arguments":{"reason":reason}}}]})
}

fn agy_prompt(step: usize, ms: u64, words: &str) -> Value {
    json!({"step_index":step,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE",
        "created_at":iso(ms),"content":format!("<USER_REQUEST>\n{words}\n</USER_REQUEST>")})
}

/// The paper ask renewed after the person's question back, with the agy
/// conversation as far as `flushed` says: the renewal's own call landed in
/// the file, or not yet.
fn renewed_board(flushed: bool) -> Board {
    use mesimon_core::crownact::words_key;
    let words = format!("{ASKED}\n> {PAPER}\n{}", mesimon_core::person_hand::CLARIFY_TAIL);
    let mut lines = vec![agy_call(0, T1, PAPER), agy_prompt(1, T_ASKED, &words)];
    if flushed {
        lines.push(agy_call(2, T2, RENEWED));
    }
    let jsonl: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let path = write_transcript(&format!("renewed-{flushed}"), &jsonl);
    let mut old = paper();
    old.as_object_mut().unwrap().remove("status");
    let mut h = paper();
    h["at_ms"] = json!(T2);
    h["reason"] = json!(RENEWED);
    h["revision"] = json!(3);
    h["history"] = json!([old]);
    h["responses"] = json!([{"kind":"clarify","text":ASKED,"revision":1,"operation":uuid_n(9),
        "position":0,"queued_ms":T_ASKED - 2000,"recipient":{"session":uuid_n(51),"conversation":"cat-51"},
        "wire_key":words_key(&words).to_string(),"sent_ms":T_ASKED - 1000}]);
    let mut b = snapshot(vec![h, run()]);
    let rec = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    rec.transcript_path = Some(path.display().to_string());
    b
}

/// The conversation zone's rows of the wide page, the rail cut off.
fn zone(p: &Page) -> Vec<String> {
    let lines = p.lines();
    let rail = rail_heading_x(&lines).saturating_sub(1) as usize;
    lines.iter().map(|l| l.chars().take(rail).collect::<String>().trim_end().to_string()).collect()
}

fn row_of(rows: &[String], needle: &str) -> usize {
    rows.iter().position(|r| r.contains(needle)).unwrap_or_else(|| panic!("{needle}: {rows:#?}"))
}

#[test]
fn a_renewed_ask_keeps_its_first_raise_above_the_question_back_and_leads_to_the_latest() {
    for flushed in [false, true] {
        let mut p = Page::new(renewed_board(flushed), (120, 30));
        select_first_session(&mut p.app);
        let rows = zone(&p);
        let (first, back, latest) =
            (row_of(&rows, PAPER), row_of(&rows, ASKED), row_of(&rows, RENEWED));
        assert!(first < back && back < latest, "flushed {flushed}: {rows:#?}");
        let link = row_of(&rows, "→ latest ask");
        assert!(first < link && link < back, "the first raise leads on: {rows:#?}");
        assert!(rows[first - 1].contains("renewed"), "its head says so: {rows:#?}");
        // The question back reads as the person asked it, never quoted.
        assert!(!rows.iter().any(|r| r.contains("withdraw it if resolved")), "{rows:#?}");
        // `^n` walks to it, Enter goes to the ask.
        p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
        p.enter();
        assert_eq!(p.app.selected_hand(ulid_n(5)), Some("paper"), "flushed {flushed}");
        p.untouched();
        // A click does too.
        select_first_session(&mut p.app);
        let at = spot_of(&p.lines(), "latest ask");
        click(&mut p.app, at);
        assert_eq!(p.app.selected_hand(ulid_n(5)), Some("paper"));
    }
}

#[test]
fn b_sends_what_was_kept_from_any_row_of_the_page() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.press(KeyCode::Char('2'));
    p.press(KeyCode::Down);
    p.press(KeyCode::Down);
    p.enter();
    p.press(KeyCode::Esc);
    select_first_session(&mut p.app);
    assert_eq!(p.app.selected_hand(ulid_n(5)), None);
    let footer = p.lines().last().unwrap().clone();
    assert!(footer.contains("b send kept now"), "{footer}");
    p.press(KeyCode::Char('b'));
    p.sent(json!([answer("paper", "answer", SILK)]));
}

#[test]
fn a_kept_answer_whose_ask_closed_is_dropped_and_said() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.press(KeyCode::Char('2'));
    p.press(KeyCode::Down);
    p.press(KeyCode::Down);
    p.enter();
    p.press(KeyCode::Esc);
    assert_eq!(p.app.kept_count(), 1);
    // The asker withdraws the paper ask.
    let mut b = snapshot(vec![run()]);
    let mut closed = paper();
    closed["closed_by"] = json!(format!("agent:{}", uuid_n(51)));
    closed["closed_ms"] = json!(1730973900000u64);
    b.ticket_mut(ulid_n(5)).unwrap().closed_hands =
        serde_json::from_value(json!([closed])).unwrap();
    p.refresh(b);
    assert!(p.app.answers.kept.is_empty(), "no phantom kept answer");
    assert!(p.app.status.contains("kept answer was dropped"), "{}", p.app.status);
    assert!(!p.lines().last().unwrap().contains("b send kept"));
    p.press(KeyCode::Char('b'));
    p.untouched();
}

#[test]
fn a_kept_answers_edited_note_is_the_one_sent() {
    for (edit, want) in [("Heavier stock", Some("Heavier stock")), ("", None)] {
        let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
        p.enter();
        p.press(KeyCode::Char('2'));
        p.press(KeyCode::Char('n'));
        p.typed("First thought");
        p.enter();
        p.press(KeyCode::Down);
        p.press(KeyCode::Down);
        p.enter();
        p.press(KeyCode::Esc);
        // Reopened as kept, the note rewritten, the sheet closed.
        p.press(KeyCode::Up);
        p.enter();
        p.press(KeyCode::Char('n'));
        p.key(KeyCode::Char('u'), KeyModifiers::CONTROL);
        p.typed(edit);
        p.enter();
        p.press(KeyCode::Esc);
        p.press(KeyCode::Esc);
        p.press(KeyCode::Char('b'));
        let a = match want {
            Some(n) => noted("paper", "answer", SILK, n),
            None => answer("paper", "answer", SILK),
        };
        p.sent(json!([a]));
    }
}

#[test]
fn two_operations_with_the_same_words_are_two_delivered_prompts() {
    use mesimon_core::crownact::words_key;
    let words = "I’ve done it";
    let at = |ms: u64| iso(ms);
    let lines = [
        json!({"uuid":"u1","type":"user","timestamp":at(T1 + 1000),
            "message":{"role":"user","content":words}}),
        json!({"uuid":"u2","type":"user","timestamp":at(T2 + 1000),
            "message":{"role":"user","content":words}}),
    ];
    let path =
        write_transcript("two-ops", &lines.iter().map(|l| format!("{l}\n")).collect::<String>());
    let mut h = step();
    h["status"] = json!("waiting");
    let response = |op: u128, ms: u64| {
        json!({"kind":"done","text":words,"revision":1,"operation":uuid_n(op),"position":0,
            "queued_ms":ms - 10,"recipient":{"session":uuid_n(51),"conversation":"cat-51"},
            "wire_key":words_key(words).to_string(),"sent_ms":ms})
    };
    h["responses"] = json!([response(9, T1), response(10, T2)]);
    let mut b = snapshot(vec![h]);
    let rec = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    rec.kind = SessionKind::Claude;
    rec.transcript_path = Some(path.display().to_string());
    let rec = rec.clone();
    let delivered = crate::transcript::delivered_to(&b, ulid_n(5), uuid_n(51));
    assert_eq!(delivered.len(), 2, "{delivered:?}");
    let t = crate::transcript::Transcript::open_with(
        &rec,
        None,
        crate::transcript::hands_for(&b, &rec),
    )
    .unwrap();
    let prompts: Vec<_> =
        t.messages().iter().filter(|m| m.kind == mesimon_core::mesophon::RowKind::Prompt).collect();
    assert_eq!(prompts.len(), 2);
}

#[test]
fn the_transcript_dialog_breaks_a_typed_asks_lines_as_the_page_does() {
    let mut p = Page::new(renewed_board(true), (120, 30));
    p.press(KeyCode::Esc);
    assert!(matches!(p.app.screen, Screen::Board));
    p.press(KeyCode::Char('{'));
    p.app.poll_page_transcript();
    let lines = p.lines();
    assert!(matches!(p.app.mode, Mode::Transcript { .. }), "{}", lines.join("\n"));
    // The why reads on a line of its own, after the question's.
    let why = lines.iter().find(|l| l.contains(PAPER_WHY.split(';').next().unwrap()));
    let why = why.unwrap_or_else(|| panic!("{}", lines.join("\n")));
    assert!(!why.contains(RENEWED) && !why.contains(PAPER), "{why}");
}

#[test]
fn a_picked_link_on_the_sheet_copies_lets_go_and_stays_in_view() {
    let options: Vec<String> = (1..=9).map(|n| format!("Stock number {n}")).collect();
    let h = hand(
        "stock",
        "Which stock for the cover?",
        json!({"kind":"decision","why":"The printer lists nine stocks for the cover.",
               "url":"https://example.com/stocks","options":options}),
        1730973600000,
    );
    let mut p = Page::new(snapshot(vec![h]), (80, 24));
    p.enter();
    // The cursor on the last choice: the sheet scrolls, the link out of view.
    for _ in 0..8 {
        p.press(KeyCode::Down);
    }
    assert!(p.text().contains("❯ 9  Stock number 9"), "{}", p.text());
    assert!(!p.text().contains("https://example.com/stocks"), "{}", p.text());
    p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
    let text = p.text();
    assert!(text.contains("https://example.com/stocks"), "the pick is in view: {text}");
    assert!(text.contains("esc let go") && text.contains("c copy"), "{text}");
    assert!(!text.contains("❯ 9"), "no row is the cursor's while a link is picked: {text}");
    crate::clipboard::COPIED.with(|c| c.borrow_mut().clear());
    p.press(KeyCode::Char('c'));
    let copied = crate::clipboard::COPIED.with(|c| c.borrow().clone());
    assert_eq!(copied, vec!["https://example.com/stocks".to_string()]);
    assert_eq!(p.app.answers.sheet.as_ref().unwrap().step, crate::app::hand_answers::Step::Choose);
    p.press(KeyCode::Esc);
    assert!(p.app.answers.sheet.as_ref().is_some_and(|s| s.link.is_none()), "Esc lets go");
    assert!(p.text().contains("❯ 9  Stock number 9"), "the cursor is back");
    p.untouched();
}
