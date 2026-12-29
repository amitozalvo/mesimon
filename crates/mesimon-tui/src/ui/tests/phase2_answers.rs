//! Answering a hand in place on the ticket page (T-1607, T-1633): keys,
//! pointer hits and frames through `App`, the writes it sends recorded at
//! the transport.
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
    daemon: Daemon,
}

/// What the fake daemon answers for a crown's setup proposal (T-1573 S3):
/// its body (`ReadProposal`), the `CROWN.md` files on disk by scope (absent
/// when not listed), and a refusal for the person's proposal writes.
#[derive(Clone, Default)]
pub(super) struct Daemon {
    pub proposal: Rc<RefCell<Option<Response>>>,
    pub docs: Rc<RefCell<Vec<(mesimon_core::command::CrownScope, String)>>>,
    pub refuse_proposal: Rc<RefCell<Option<String>>>,
    /// The page to open, by column and its first ticket; T-5 in REVIEW
    /// when none.
    pub open: Option<(usize, ulid::Ulid)>,
    /// How many `ReadProposal`s were asked.
    pub reads: Rc<std::cell::Cell<usize>>,
    /// A refusal for every `ReadCrownDoc`: a file there but unreadable.
    pub doc_error: Rc<RefCell<Option<String>>>,
    /// The one file `doc_error` is about, where it is not both.
    pub doc_error_scope: Option<mesimon_core::command::CrownScope>,
    /// Each hand's detail and command as `ReadHandText` answers them
    /// (T-1884): hand, detail, command, whether this computer keeps them.
    pub texts: Rc<RefCell<Vec<HandText>>>,
}

/// A hand, its detail, its command, and whether this computer keeps them.
type HandText = (String, String, String, bool);

impl Daemon {
    fn answer(&self, command: &Command) -> Option<Response> {
        Some(match command {
            Command::ReadHandText { ticket, hand, revision } => {
                let texts = self.texts.borrow();
                let (_, detail, command, kept) = texts.iter().find(|(h, ..)| h == hand)?;
                Response::HandText {
                    ticket: *ticket,
                    hand: hand.clone(),
                    revision: *revision,
                    why: String::new(),
                    detail: if *kept { detail.clone() } else { String::new() },
                    command: if *kept { command.clone() } else { String::new() },
                    detail_bytes: (detail.len() + command.len()) as u64,
                    kept: *kept,
                }
            }
            Command::ReadProposal { .. } => {
                self.reads.set(self.reads.get() + 1);
                self.proposal.borrow().clone()?
            }
            Command::ReadCrownDoc { scope }
                if self.doc_error.borrow().is_some()
                    && self.doc_error_scope.is_none_or(|s| s == *scope) =>
            {
                Response::Err { message: self.doc_error.borrow().clone().unwrap_or_default() }
            }
            Command::ReadCrownDoc { scope } => {
                match self.docs.borrow().iter().find(|(s, _)| s == scope) {
                    Some((_, text)) => {
                        let disk = mesimon_core::crowndoc::with_final_newline(text);
                        let rev =
                            mesimon_core::crowndoc::disk_rev(disk.as_bytes(), disk.len() as u64);
                        Response::CrownDoc {
                            meta: mesimon_core::command::CrownDocMeta {
                                read_clipped: text.len() > mesimon_core::board::NOTE_MAX_BYTES,
                                inline_truncated: mesimon_core::mcp::crown_doc_truncated(text),
                                scope: *scope,
                                rev,
                                modified_ms: None,
                            },
                            text: mesimon_core::text::cap_bytes(
                                text,
                                mesimon_core::board::NOTE_MAX_BYTES,
                            )
                            .to_owned(),
                            disk: None,
                        }
                    }
                    None => Response::Err { message: format!("{} is absent", scope.rail_label()) },
                }
            }
            // A `CROWN.md` save (T-1573 S5's `e`): on the file's rev, as
            // the daemon checks it; the file is then what was written.
            Command::WriteCrownDoc { scope, text, expected_rev, .. } => {
                let mut docs = self.docs.borrow_mut();
                let now = docs.iter().find(|(s, _)| s == scope).map(|(_, t)| {
                    let disk = mesimon_core::crowndoc::with_final_newline(t);
                    mesimon_core::crowndoc::disk_rev(disk.as_bytes(), disk.len() as u64)
                });
                if now != *expected_rev {
                    return Some(Response::Err { message: "changed since it was read".into() });
                }
                docs.retain(|(s, _)| s != scope);
                if text.trim().is_empty() {
                    return Some(Response::CrownDocWritten {
                        scope: *scope,
                        deleted: true,
                        meta: None,
                    });
                }
                let clean = text.strip_suffix('\n').unwrap_or(text).to_string();
                let disk = mesimon_core::crowndoc::with_final_newline(&clean);
                let rev = mesimon_core::crowndoc::disk_rev(disk.as_bytes(), disk.len() as u64);
                docs.push((*scope, clean));
                Response::CrownDocWritten {
                    scope: *scope,
                    deleted: false,
                    meta: Some(mesimon_core::command::CrownDocMeta {
                        read_clipped: false,
                        inline_truncated: mesimon_core::mcp::crown_doc_truncated(text),
                        scope: *scope,
                        rev,
                        modified_ms: None,
                    }),
                }
            }
            Command::SetProposalSkips { .. }
            | Command::ApplyProposal { .. }
            | Command::RejectProposal { .. }
            | Command::DismissProposal { .. }
            | Command::UndoProposal { .. } => {
                if let Some(message) = self.refuse_proposal.borrow().clone() {
                    return Some(Response::Err { message });
                }
                match command {
                    Command::ApplyProposal { hand, revision, .. }
                    | Command::RejectProposal { hand, revision, .. } => Response::HandReceipt {
                        receipt: mesimon_core::person_hand::HandReceipt {
                            id: hand.clone(),
                            revision: revision + 1,
                            status: "queued".into(),
                            route: "person".into(),
                        },
                    },
                    Command::UndoProposal { hand, .. } => Response::HandReceipt {
                        receipt: mesimon_core::person_hand::HandReceipt {
                            id: hand.clone(),
                            revision: 3,
                            status: "queued".into(),
                            route: "person".into(),
                        },
                    },
                    _ => Response::Ok,
                }
            }
            _ => return None,
        })
    }
}

impl Transport for Tap {
    fn poll_event(&mut self) -> bool {
        false
    }

    fn request(&mut self, command: Command) -> anyhow::Result<Response> {
        if command.meta().action != mesimon_core::authorize::Action::Read {
            self.writes.borrow_mut().push(serde_json::to_value(&command)?);
            if let Some(r) = self.daemon.answer(&command) {
                return Ok(r);
            }
            if let Command::UploadAttachment { upload, .. } = &command {
                return Ok(Response::AttachmentUploaded {
                    upload: upload.unwrap_or_else(ulid::Ulid::new),
                });
            }
            if matches!(
                command,
                Command::SendHandAnswers { .. }
                    | Command::RetryHandDelivery { .. }
                    | Command::ResendHandAnswers { .. }
                    | Command::CancelUndeliveredHandAnswers { .. }
                    | Command::LowerHandById { .. }
            ) {
                if let Some(message) = self.refuse.borrow().clone() {
                    return Ok(Response::Err { message });
                }
                return Ok(Response::Ok);
            }
        }
        if let Some(r) = self.daemon.answer(&command) {
            return Ok(r);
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
    served: Daemon,
}

impl Page {
    pub fn new(b: Board, size: (u16, u16)) -> Self {
        Self::themed(b, size, Profile::TrueColor)
    }
    pub fn themed(b: Board, size: (u16, u16), profile: Profile) -> Self {
        Self::served(b, size, profile, Daemon::default())
    }
    /// A page whose fake daemon also serves `daemon`'s proposal and files.
    pub fn served(b: Board, size: (u16, u16), profile: Profile, daemon: Daemon) -> Self {
        let writes = Rc::default();
        let refuse = Rc::default();
        let snapshot = Rc::new(RefCell::new(b.clone()));
        let open = daemon.open;
        let served = daemon.clone();
        let tap = Tap {
            inner: app_graphite(b).client,
            writes: Rc::clone(&writes),
            snapshot: snapshot.clone(),
            refuse: Rc::clone(&refuse),
            daemon,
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
        // Terminal.app: Shift+Enter is spelled (Escape + Return), and keys
        // report no repeats; the held-key guard has its own test.
        app.apple_terminal = true;
        app.legacy_shift_enter = true;
        app.send_hold_ms = 0;
        app.reconcile_train();
        app.reconcile_worn_theme();
        let mut p = Self { app, size, writes, snapshot, refuse, served };
        match open {
            Some((col, id)) => {
                p.app.cursor_col = col;
                p.app.cursor_row = Some(0);
                p.app.handle_key(KeyCode::Char(' '), KeyModifiers::NONE).unwrap();
                p.app.poll_page_transcript();
                assert!(matches!(p.app.screen, Screen::Ticket { ticket, .. } if ticket == id));
            }
            None => hand_rail::open_ticket(&mut p.app),
        }
        select_hand_from_top(&mut p.app, 0);
        p.frame();
        p.writes.borrow_mut().clear();
        p
    }
    /// The fake daemon's proposal answers, to change between keys.
    pub fn daemon(&self) -> &Daemon {
        &self.served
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

/// A hand of words alone (`raise_hand` with no ask), raised by the
/// conversation the board knows.
pub(super) fn legacy() -> Value {
    let mut h = paper();
    let o = h.as_object_mut().unwrap();
    o.remove("ask");
    o.remove("status");
    o.insert("revision".into(), json!(0));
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
        let mut p = Page::new(snapshot(vec![paper(), run(), question()]), size);
        golden_of("answer_selected", &p);
        p.enter();
        golden_of("answer_choose", &p);
        p.press(KeyCode::Char('n'));
        p.typed("The client wants it to feel premium.");
        golden_of("answer_note_edit", &p);
        p.enter();
        golden_of("answer_note_attached", &p);
        p.key(KeyCode::Enter, KeyModifiers::SHIFT);
        p.typed("Is the silk heavier?");
        golden_of("answer_clarify", &p);
        p.untouched();
    }
}

#[test]
fn long_answer_note_wraps_and_keeps_the_caret_and_utf8_limit() {
    for size in [(80, 24), (120, 40)] {
        let mut p = Page::new(snapshot(vec![paper(), run(), question()]), size);
        p.enter();
        p.press(KeyCode::Char('n'));
        let proof = "Please check the final proof and confirm the date with the printer. Keep both copies on file for the team. ";
        let text = format!("{} Ready on Friday.", &proof.repeat(22)[..2031]);
        assert_eq!(text.len(), 2048);
        p.app.on_paste(&text).unwrap();
        assert!(p.app.status.is_empty());
        assert!(p.text().contains("Friday."), "{}", p.text());
        assert!(p.text().contains("Clarify…"), "{}", p.text());
        golden_of("answer_note_full", &p);
        p.key(KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert!(p.text().contains("Note ❯ Please check"), "{}", p.text());
        p.key(KeyCode::Char('e'), KeyModifiers::CONTROL);
        p.typed("y");
        assert_eq!(
            p.app.answers.sheet.as_ref().unwrap().note_edit.as_ref().unwrap().as_str(),
            text
        );
        p.key(KeyCode::Char('u'), KeyModifiers::CONTROL);
        let hebrew = "ש".repeat(1024);
        p.app.on_paste(&format!("{hebrew}x")).unwrap();
        assert!(p.text().contains("paste trimmed"), "{}", p.text());
        p.enter();
        assert_eq!(p.app.answers.sheet.as_ref().unwrap().note, hebrew);
        p.enter();
        assert_eq!(
            p.writes().iter().find(|w| w["cmd"] == "send_hand_answers").unwrap()["answers"][0]
                ["note"],
            hebrew
        );
    }
}

#[test]
fn long_answer_note_step_keeps_the_last_whole_letter_and_flattens_the_paste() {
    let mut p = Page::new(snapshot(vec![step()]), (80, 24));
    p.enter();
    p.press(KeyCode::Char('n'));
    let prefix = "a".repeat(2044);
    p.app.on_paste(&format!("{prefix}\r\nשש")).unwrap();
    assert!(p.text().contains("paste trimmed"), "{}", p.text());
    p.typed("!");
    p.enter();
    p.enter();
    p.sent(json!([noted("proof", "done", "I’ve done it", &format!("{prefix} ש!"))]));
}

#[test]
fn answer_frames_at_120() {
    for (name, h) in [("answer_notice", notice()), ("answer_step", step())] {
        let mut p = Page::new(snapshot(vec![h]), (120, 30));
        p.enter();
        golden_of(name, &p);
    }
    for size in SIZES {
        // A hand of words alone: focused, open, asked about.
        let mut p = Page::new(snapshot(vec![legacy()]), size);
        golden_of("answer_legacy_selected", &p);
        p.enter();
        golden_of("answer_legacy", &p);
        p.key(KeyCode::Enter, KeyModifiers::SHIFT);
        p.typed("Ship to the warehouse unless it is over 20 kg.");
        golden_of("answer_legacy_clarify", &p);
        p.untouched();
    }
    let mut p = Page::new(snapshot(vec![question()]), (120, 30));
    p.enter();
    golden_of("answer_write_empty", &p);
    p.typed("The shop’s opening hours");
    golden_of("answer_write", &p);
    for status in ["delivery_unknown", "asker_unavailable", "stale", "unsafe_input"] {
        let mut p = Page::new(snapshot(vec![recovering(status)]), (120, 30));
        p.enter();
        golden_of(&format!("answer_{status}"), &p);
    }
    // Renewed while words were in it: the open hand says the ask changed.
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.press(KeyCode::Char('n'));
    p.typed("Heavier stock please.");
    p.enter();
    let mut renewed = paper();
    renewed["revision"] = json!(2);
    renewed["reason"] = json!("Which paper, now that silk is on offer?");
    p.refresh(snapshot(vec![renewed, run()]));
    golden_of("answer_renewed", &p);
    // Withdrawn while words were in it: kept, to copy.
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.press(KeyCode::Char('n'));
    p.typed("Heavier stock please.");
    p.enter();
    let mut closed = paper();
    closed["closed_by"] = json!(format!("agent:{}", uuid_n(51)));
    closed["closed_ms"] = json!(1730973900000u64);
    closed["withdrawal_reason"] = json!("the client chose silk");
    let mut b = snapshot(vec![run()]);
    b.ticket_mut(ulid_n(5)).unwrap().closed_hands =
        serde_json::from_value(json!([closed])).unwrap();
    p.refresh(b);
    golden_of("answer_closed", &p);
    p.untouched();
}

#[test]
fn answer_frames_after_a_send() {
    for size in SIZES {
        let mut p = Page::new(snapshot(vec![paper(), run(), question()]), size);
        p.enter();
        p.enter();
        let mut sent = paper();
        sent["status"] = json!("queued");
        sent["revision"] = json!(2);
        sent["responses"] = json!([{"kind":"answer","text":MATTE,"note":"The client wants it premium.",
            "revision":1,"operation":uuid_n(9),"position":0,"queued_ms":1730973700000u64}]);
        p.refresh(snapshot(vec![sent, run(), question()]));
        golden_of("answer_sent", &p);
        // Asked about: the hand is its agent's, faded.
        let mut p = Page::new(snapshot(vec![paper(), run()]), size);
        let mut waiting = paper();
        waiting["status"] = json!("waiting");
        waiting["revision"] = json!(2);
        waiting["responses"] = json!([{"kind":"clarify","text":"Is the silk heavier?",
            "revision":1,"operation":uuid_n(9),"position":0,"queued_ms":1730973700000u64}]);
        p.refresh(snapshot(vec![waiting, run()]));
        golden_of("answer_waiting", &p);
    }
}

/// T-1661: once its agent has the answer, the daemon closes the ask, and
/// the page says it was answered, never `waiting for` its agent; one an
/// older build left open at `delivered` reads answered too.
#[test]
fn an_answered_ask_reads_answered_and_never_waits_on_its_agent() {
    let sent = |status: &str| {
        let mut h = paper();
        h["status"] = json!(status);
        h["revision"] = json!(2);
        h["responses"] = json!([{"kind":"answer","text":MATTE,"revision":1,
            "operation":uuid_n(9),"position":0,"queued_ms":1730973700000u64}]);
        h
    };
    for size in SIZES {
        let mut p = Page::new(snapshot(vec![paper(), run()]), size);
        p.enter();
        p.enter();
        p.refresh(snapshot(vec![sent("queued"), run()]));
        assert_eq!(p.app.selected_hand(ulid_n(5)), Some("paper"));
        assert!(p.text().contains("sending to agy"), "{}", p.text());
        p.refresh(snapshot(vec![sent("delivered"), run()]));
        let text = p.text();
        assert!(text.contains("answered") && !text.contains("waiting for"), "{text}");
        let mut closed = sent("delivered");
        closed["closed_by"] = json!(mesimon_core::person_hand::ANSWERED);
        closed["closed_ms"] = json!(1730973900000u64);
        let mut b = snapshot(vec![run()]);
        b.ticket_mut(ulid_n(5)).unwrap().closed_hands =
            serde_json::from_value(json!([closed])).unwrap();
        p.refresh(b);
        assert_eq!(p.app.reading_hand(ulid_n(5)).as_deref(), Some("paper"));
        assert_eq!(p.app.lit_hand().map(|h| h.id.as_str()), Some("paper"));
        let text = p.text();
        assert!(text.contains("answered") && !text.contains("waiting for"), "{text}");
        assert!(text.contains(MATTE), "the selected hand shows the answer: {text}");
        assert!(!text.contains("lowered"), "nobody lowered it: {text}");
        assert_eq!(p.app.board.ticket(ulid_n(5)).unwrap().open_hands.len(), 1, "run alone");
    }
}

#[test]
fn answer_mono_frames() {
    let mut p = Page::themed(snapshot(vec![paper(), run()]), (120, 30), Profile::Mono);
    p.enter();
    golden_of("answer_mono_choose", &p);
}

/// A hand saved with a forge target (T-1606) draws no target line: the
/// board no longer checks it (T-1780), so the page does not state it. Its
/// long option still wraps whole.
#[test]
fn a_saved_forge_target_draws_no_line_and_its_options_wrap_whole() {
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
    assert!(!text.contains(head) && !text.contains("merge ∙ shop"), "no target line: {text}");
    assert!(text.contains("https://git.example/shop/-/merge_requests/42"), "{text}");
    assert!(
        text.contains("finished") && text.contains("deploying"),
        "the option wraps, never cut: {text}"
    );
    golden_of("answer_forge_wrap", &p);
}

#[test]
fn nine_choices_keep_the_head_and_scroll_to_the_cursor() {
    let options: Vec<String> = (1..=9).map(|n| format!("Stock number {n}")).collect();
    let h = hand(
        "stock",
        "Which stock for the cover?",
        json!({"kind":"decision","why":"The printer lists nine stocks for the cover.","options":options}),
        1730973600000,
    );
    let mut p = Page::new(snapshot(vec![h, run()]), (80, 24));
    p.enter();
    for _ in 0..6 {
        p.press(KeyCode::Down);
    }
    let text = p.text();
    assert!(text.contains("❯ 7  Stock number 7"), "{text}");
    assert!(text.contains("▎ ! agy raised a hand"), "the head stays: {text}");
    assert!(text.contains("more rows"), "a cut edge says so: {text}");
    golden_of("answer_tall", &p);
}

// ---- keys ------------------------------------------------------------------

#[test]
fn enter_opens_and_enter_sends_the_choice_at_once() {
    for size in SIZES {
        for hands in [vec![paper()], vec![paper(), run(), question()]] {
            let mut p = Page::new(snapshot(hands), size);
            p.enter();
            p.untouched();
            assert!(!p.text().contains("not sent yet"), "no confirm step");
            p.enter();
            p.sent(json!([answer("paper", "answer", MATTE)]));
            assert!(p.app.answers.sheet.is_none(), "the hand folds");
            assert_eq!(p.app.reading_hand(ulid_n(5)).as_deref(), Some("paper"));
        }
    }
}

#[test]
fn a_held_enter_or_digit_repeats_nothing() {
    use ratatui::crossterm::event::{KeyEvent, KeyEventKind, KeyEventState};
    let repeat = |code| KeyEvent {
        code,
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Repeat,
        state: KeyEventState::NONE,
    };
    // Focused: a held Enter opens once and never goes on to send.
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    for code in [KeyCode::Enter, KeyCode::Char('1'), KeyCode::Char('2')] {
        p.frame();
        p.app.on_terminal_key(repeat(code)).unwrap();
    }
    p.untouched();
    assert!(p.app.answers.sheet.is_some());
}

static CLOCK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[test]
fn a_send_on_the_heels_of_the_open_is_a_held_key_where_no_repeats_are_reported() {
    use std::sync::atomic::Ordering;
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    CLOCK.store(1_800_000_000_000, Ordering::SeqCst);
    p.app.now = || CLOCK.load(Ordering::SeqCst);
    p.app.send_hold_ms = crate::app::hand_answers::SEND_HOLD_MS;
    p.app.rich_keys = false;
    p.enter();
    CLOCK.fetch_add(120, Ordering::SeqCst);
    p.enter();
    p.untouched();
    CLOCK.fetch_add(300, Ordering::SeqCst);
    p.enter();
    p.sent(json!([answer("paper", "answer", MATTE)]));
    // A digit is no held Enter's repeat: it answers at once (T-1884), on
    // the heels of the open as anywhere.
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.app.now = || CLOCK.load(Ordering::SeqCst);
    p.app.send_hold_ms = crate::app::hand_answers::SEND_HOLD_MS;
    p.app.rich_keys = false;
    p.enter();
    CLOCK.fetch_add(60, Ordering::SeqCst);
    p.press(KeyCode::Char('2'));
    p.sent(json!([answer("paper", "answer", SILK)]));
    // The kitty tier reports repeats itself: no clock there.
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.app.now = || CLOCK.load(Ordering::SeqCst);
    p.app.send_hold_ms = crate::app::hand_answers::SEND_HOLD_MS;
    p.app.rich_keys = true;
    p.enter();
    p.enter();
    p.sent(json!([answer("paper", "answer", MATTE)]));
}

#[test]
fn a_digit_sends_that_choice_and_jk_move_without_sending() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    for c in ['j', 'j', 'k', 'j', 'k', 'k'] {
        p.press(KeyCode::Char(c));
    }
    p.untouched();
    p.press(KeyCode::Char('2'));
    p.sent(json!([answer("paper", "answer", SILK)]));
}

#[test]
fn a_note_is_written_beside_its_option_and_goes_with_it_alone() {
    for size in SIZES {
        let mut p = Page::new(snapshot(vec![paper(), run()]), size);
        p.enter();
        p.press(KeyCode::Down);
        let (_, silk) = spot_of(&p.lines(), &format!("❯ 2  {SILK}"));
        assert!(p.lines()[silk as usize].contains("n note"), "{}", p.text());
        p.press(KeyCode::Char('n'));
        p.typed("Heavier stock please.");
        // The field is the option's: on its row, or attached right under it.
        let lines = p.lines();
        let (_, field) = spot_of(&lines, "Note ❯ Heavier stock please.");
        assert!(field == silk || field == silk + 1, "{size:?}: {}", p.text());
        p.enter();
        p.untouched();
        let (_, note) = spot_of(&p.lines(), "Note “Heavier stock please.”");
        assert!(note == silk || note == silk + 1, "{size:?}: {}", p.text());
        p.enter();
        p.sent(json!([noted("paper", "answer", SILK, "Heavier stock please.")]));
    }
    // Another option sends without the note written beside its neighbour.
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.press(KeyCode::Char('n'));
    p.typed("For the matte only.");
    p.enter();
    p.press(KeyCode::Char('2'));
    p.sent(json!([answer("paper", "answer", SILK)]));
}

#[test]
fn a_step_takes_a_written_reply_and_keeps_refused_words() {
    use crate::app::hand_answers::Step;
    for size in SIZES {
        let mut p = Page::new(snapshot(vec![step()]), size);
        p.enter();
        if size == (80, 24) {
            golden_of("answer_step", &p);
        }
        p.press(KeyCode::Down);
        assert!(p.text().contains("enter write reply"));
        if size == (80, 24) {
            let at = spot_of(&p.lines(), "write agy an answer");
            click(&mut p.app, at);
        } else {
            p.enter();
        }
        p.typed("Issuer 17");
        if size == (120, 30) {
            golden_of("answer_step_reply", &p);
        }
        p.press(KeyCode::Esc);
        assert_eq!(p.app.answers.sheet.as_ref().unwrap().step, Step::Choose);
        p.enter();
        p.untouched();
        *p.refuse.borrow_mut() = Some("response does not match the ask".into());
        p.enter();
        assert_eq!(p.app.answers.sheet.as_ref().unwrap().field.as_str(), "Issuer 17");
        *p.refuse.borrow_mut() = None;
        p.writes.borrow_mut().clear();
        p.enter();
        p.sent(json!([answer("proof", "answer", "Issuer 17")]));
    }
}

#[test]
fn a_step_reports_with_what_happened_and_a_notice_takes_no_note() {
    let mut p = Page::new(snapshot(vec![step()]), (120, 30));
    p.enter();
    assert!(p.text().contains("I’ve done it") && p.text().contains("n note"), "{}", p.text());
    p.press(KeyCode::Char('n'));
    p.typed("Approved at 10:40");
    p.enter();
    p.enter();
    p.sent(json!([noted("proof", "done", "I’ve done it", "Approved at 10:40")]));
    let mut p = Page::new(snapshot(vec![notice()]), (120, 30));
    p.enter();
    // `n` on a notice is the open hand's, and nothing: never the page's note.
    p.press(KeyCode::Char('n'));
    assert!(matches!(p.app.mode, Mode::Normal) && p.app.answers.sheet.is_some());
    assert!(p.app.answers.sheet.as_ref().unwrap().note_edit.is_none());
    p.enter();
    p.sent(json!([answer("quote", "acknowledge", "Acknowledge")]));
}

#[test]
fn cost_preserves_the_selected_hand_and_a_question_owns_the_dollar() {
    let mut p = Page::new(snapshot(vec![question()]), (120, 30));
    p.press(KeyCode::Char('$'));
    assert!(matches!(p.app.mode, Mode::Cost(_)));
    p.press(KeyCode::Esc);
    p.enter();
    p.typed("Quote $5");
    assert!(p.text().contains("Quote $5"));
    p.untouched();
}

#[test]
fn a_question_is_written_and_sent_at_once() {
    let mut p = Page::new(snapshot(vec![question()]), (120, 30));
    p.enter();
    p.typed("Opening hours");
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    p.typed("and the phone");
    p.key(KeyCode::Char('j'), KeyModifiers::CONTROL);
    p.typed("number");
    p.untouched();
    p.enter();
    p.sent(json!([answer("back", "answer", "Opening hours\nand the phone\nnumber")]));
}

fn reply_editors() -> [(&'static str, Page); 3] {
    use crate::app::hand_answers::{Back, Step};

    let mut clarify = Page::new(snapshot(vec![paper()]), (120, 30));
    clarify.key(KeyCode::Enter, KeyModifiers::SHIFT);
    assert_eq!(clarify.app.answers.sheet.as_ref().unwrap().step, Step::Clarify(Back::Page));

    let mut note = Page::new(snapshot(vec![paper()]), (120, 30));
    note.enter();
    note.press(KeyCode::Char('n'));
    assert!(note.app.answers.sheet.as_ref().unwrap().note_edit.is_some());

    let mut write = Page::new(snapshot(vec![question()]), (120, 30));
    write.enter();
    assert_eq!(write.app.answers.sheet.as_ref().unwrap().step, Step::Write);

    [("Clarify", clarify), ("Note", note), ("Write", write)]
}

#[test]
fn reply_inputs_jump_words_with_alt_or_control() {
    const WORDS: &str = "  cafe\u{301},  日-本! ";
    for (left, right, mods) in [
        (KeyCode::Left, KeyCode::Right, KeyModifiers::ALT),
        (KeyCode::Char('b'), KeyCode::Char('f'), KeyModifiers::ALT),
        (KeyCode::Left, KeyCode::Right, KeyModifiers::CONTROL),
    ] {
        for (field, mut p) in reply_editors() {
            p.typed(WORDS);
            for (key, prefix) in [
                (left, "  cafe\u{301},  "),
                (left, "  "),
                (left, ""),
                (left, ""),
                (right, "  cafe\u{301},"),
                (right, "  cafe\u{301},  日-本!"),
                (right, WORDS),
                (right, WORDS),
            ] {
                p.key(key, mods);
                let mut buf = p.app.answers.sheet.as_mut().unwrap().typing().unwrap().clone();
                buf.insert('|');
                assert_eq!(
                    buf.as_str(),
                    format!("{prefix}|{}", &WORDS[prefix.len()..]),
                    "{field}: {key:?} {mods:?}"
                );
            }
            p.untouched();
        }
    }
}

#[test]
fn reply_inputs_share_word_deletion_and_line_shortcuts() {
    for (delete, mods) in [
        (KeyCode::Backspace, KeyModifiers::ALT),
        (KeyCode::Backspace, KeyModifiers::CONTROL),
        (KeyCode::Char('h'), KeyModifiers::CONTROL),
        (KeyCode::Char('w'), KeyModifiers::CONTROL),
    ] {
        for (field, mut p) in reply_editors() {
            p.typed("café,  日-本!");
            p.key(KeyCode::Char('a'), KeyModifiers::CONTROL);
            p.press(KeyCode::Char('>'));
            p.key(KeyCode::Char('e'), KeyModifiers::CONTROL);
            p.key(delete, mods);
            let buf = p.app.answers.sheet.as_mut().unwrap().typing().unwrap();
            assert_eq!(buf.as_str(), ">café,  ", "{field}: {delete:?} {mods:?}");
            p.untouched();
        }
    }
}

#[test]
fn esc_returns_exactly_where_the_person_came_from() {
    use crate::app::hand_answers::{Back, Step};
    let step = |p: &Page| p.app.answers.sheet.as_ref().map(|s| s.step);
    // Focused → open → note → Esc: the choices, the note as it was.
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.press(KeyCode::Down);
    p.press(KeyCode::Char('n'));
    p.typed("Heavier");
    p.press(KeyCode::Esc);
    assert_eq!(step(&p), Some(Step::Choose));
    assert!(!p.text().contains("Note “"), "the typing was dropped: {}", p.text());
    p.press(KeyCode::Char('n'));
    p.typed("Heavier");
    p.enter();
    // Open → Esc: folded, the words kept; Enter reopens at the choices,
    // never at the note or a confirm step.
    p.press(KeyCode::Esc);
    assert!(p.app.answers.sheet.is_none());
    p.enter();
    assert_eq!(step(&p), Some(Step::Choose));
    let text = p.text();
    assert!(text.contains(&format!("❯ 2  {SILK}")) && text.contains("Note “Heavier”"), "{text}");
    // Clarify from the choices → Esc: the choices.
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    assert_eq!(step(&p), Some(Step::Clarify(Back::Choose)));
    p.press(KeyCode::Esc);
    assert_eq!(step(&p), Some(Step::Choose));
    // Clarify from the page → Esc: the page.
    p.press(KeyCode::Esc);
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    assert_eq!(step(&p), Some(Step::Clarify(Back::Page)));
    p.typed("Is it heavier?");
    p.press(KeyCode::Esc);
    assert!(p.app.answers.sheet.is_none(), "back on the page, folded");
    // The question back's words are kept for the next Shift+Enter.
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    assert!(p.text().contains("Ask agy ❯ Is it heavier?"), "{}", p.text());
    // An empty written answer's Shift+Enter → Esc: the field.
    let mut p = Page::new(snapshot(vec![question()]), (120, 30));
    p.enter();
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    assert_eq!(step(&p), Some(Step::Clarify(Back::Write)));
    p.press(KeyCode::Esc);
    assert_eq!(step(&p), Some(Step::Write));
    p.untouched();
}

#[test]
fn clarify_from_focus_or_while_answering_sends_the_question_alone() {
    for from_focus in [true, false] {
        let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
        if !from_focus {
            p.enter();
        }
        p.key(KeyCode::Enter, KeyModifiers::SHIFT);
        p.typed("Is the silk heavier?");
        let text = p.text();
        assert!(!text.contains("withdraw it if resolved"), "no template: {text}");
        assert!(text.contains("Ask agy ❯ Is the silk heavier?"), "{text}");
        p.untouched();
        p.enter();
        p.sent(json!([answer("paper", "clarify", "Is the silk heavier?")]));
        assert!(p.app.answers.sheet.is_none());
    }
    // `c` is the page's copy, never a question back.
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.press(KeyCode::Char('c'));
    assert!(p.app.answers.sheet.is_none());
    p.enter();
    p.press(KeyCode::Char('c'));
    assert_eq!(p.app.answers.sheet.as_ref().unwrap().step, crate::app::hand_answers::Step::Choose);
}

#[test]
fn an_empty_question_back_takes_no_enter() {
    let mut p = Page::new(snapshot(vec![paper()]), (120, 30));
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    p.typed("   ");
    p.enter();
    p.untouched();
    assert!(p.app.answers.sheet.is_some());
}

#[test]
fn the_footer_names_each_state_and_shift_enter_where_it_is_spelled() {
    use mesimon_core::keymap::Scope;
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    assert_eq!(p.app.scope(), Scope::Ticket);
    let footer = p.lines().last().unwrap().clone();
    assert!(footer.contains("enter answer ∙ shift+enter ask agent"), "{footer}");
    assert!(!offers_x(&footer), "an ask is answered, not lowered: {footer}");
    p.enter();
    assert_eq!(p.app.scope(), Scope::Answer);
    let footer = p.lines().last().unwrap().clone();
    assert!(footer.contains("1-9 send that"), "{footer}");
    assert!(footer.contains("shift+enter ask agent"), "{footer}");
    assert!(footer.contains("enter send") && footer.contains("n note"), "{footer}");
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    assert_eq!(p.app.scope(), Scope::Clarify);
    p.press(KeyCode::Esc);
    p.press(KeyCode::Char('n'));
    assert_eq!(p.app.scope(), Scope::AnswerNote);
    // Where the terminal sends a plain Enter for Shift+Enter, every hint
    // says Alt+Enter, and the field offers ^j.
    let mut p = Page::new(snapshot(vec![question()]), (120, 30));
    p.app.apple_terminal = false;
    p.app.legacy_shift_enter = false;
    p.app.rich_keys = false;
    let footer = p.lines().last().unwrap().clone();
    assert!(footer.contains("alt+enter ask agent") && !footer.contains("shift+enter"), "{footer}");
    p.enter();
    let text = p.text();
    assert!(text.contains("Clarify…") && text.contains("alt+enter"), "{text}");
    p.typed("Hours");
    let footer = p.lines().last().unwrap().clone();
    assert!(footer.contains("alt+enter newline") && footer.contains("^j newline"), "{footer}");
    // The same atom arrives for Alt+Enter: a newline here.
    p.key(KeyCode::Enter, KeyModifiers::ALT);
    p.typed("and phone");
    p.enter();
    p.sent(json!([answer("back", "answer", "Hours\nand phone")]));
}

// ---- hands of words alone ---------------------------------------------------

#[test]
fn a_hand_of_words_alone_is_lowered_or_asked_about_and_nothing_else() {
    let mut p = Page::new(snapshot(vec![legacy()]), (120, 30));
    let footer = p.lines().last().unwrap().clone();
    assert!(
        footer.contains("enter answer") && footer.contains("shift+enter ask agent"),
        "{footer}"
    );
    assert!(!offers_x(&footer), "{footer}");
    assert!(!p.text().contains("session"), "no session to open: {}", p.text());
    p.enter();
    let text = p.text();
    assert!(text.contains("❯ Lower the hand"), "{text}");
    assert!(!text.contains("Open") && !text.contains("gave no choices"), "{text}");
    // The question back is its own row, a gap above it (T-1633).
    let (_, lower) = spot_of(&p.lines(), "❯ Lower the hand");
    let (_, ask) = spot_of(&p.lines(), "Clarify…  ask agy a question first");
    assert_eq!(ask, lower + 2, "{text}");
    p.press(KeyCode::Down);
    p.enter();
    assert!(p.text().contains("Ask agy ❯"), "Enter on its row asks: {}", p.text());
    p.press(KeyCode::Esc);
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    p.typed("Which warehouse?");
    p.enter();
    p.sent(json!([{"id":"paper","revision":0,"kind":"clarify","text":"Which warehouse?"}]));
    // `X` in its sheet, and on the whole screen, lowers nothing (T-1962).
    let mut p = Page::new(snapshot(vec![legacy()]), (120, 30));
    p.enter();
    assert!(!p.text().contains("Lower the hand  X"), "{}", p.text());
    p.typed("X");
    p.untouched();
    p.press(KeyCode::Tab);
    assert!(p.app.answers.sheet.is_some(), "{}", p.text());
    p.typed("X");
    p.untouched();
    p.press(KeyCode::Tab);
    // Enter on its one row lowers it.
    let mut p = Page::new(snapshot(vec![legacy()]), (120, 30));
    p.enter();
    p.enter();
    assert!(p.app.answers.sheet.is_none());
    let w = p.writes();
    assert!(w.iter().any(|w| w["cmd"].as_str().is_some_and(|c| c.contains("lower"))), "{w:?}");
}

#[test]
fn a_hand_raised_before_its_conversation_was_kept_is_only_lowered() {
    let mut h = legacy();
    h.as_object_mut().unwrap().remove("conversation");
    let mut p = Page::new(snapshot(vec![h]), (120, 30));
    let footer = p.lines().last().unwrap().clone();
    assert!(!footer.contains("ask agent"), "{footer}");
    // Shift+Enter is the hand's and inert: never the agent's ask field.
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    assert!(p.app.answers.sheet.is_none() && matches!(p.app.mode, Mode::Normal));
    p.enter();
    assert!(!p.text().contains("ask agy"), "{}", p.text());
    p.untouched();
}

#[test]
fn a_hand_asked_about_is_its_agents_faded_and_holds_x_while_on_its_way() {
    for status in ["queued", "waiting"] {
        let mut h = legacy();
        h["status"] = json!(status);
        h["revision"] = json!(1);
        h["responses"] = json!([{"kind":"clarify","text":ASKED,"revision":0,
            "operation":uuid_n(9),"queued_ms":T_ASKED}]);
        let mut p = Page::new(snapshot(vec![h]), (120, 30));
        let buf = p.frame();
        let theme = &p.app.theme;
        let lines = lines_of(&buf);
        let (x, y) = spot_of(&lines, "! agy raised a hand");
        let head = usize::from(y);
        assert!(lines[head].contains("› ! agy raised a hand"), "{status}: {lines:#?}");
        assert!(lines[head + 1].contains(&format!("│ {PAPER}")), "{status}: {lines:#?}");
        assert!(lines[head + 2].contains("╰─▸ Your question for agy"), "{status}: {lines:#?}");
        assert_ne!(buf[(x, y)].fg, theme.attn, "{status}: the mark is faded");
        let (rx, ry) = spot_of(&lines, "! Which paper");
        assert_ne!(buf[(rx, ry)].fg, theme.attn, "{status}: the rail row is faded");
        assert!(!lines.last().unwrap().contains("enter answer"), "{status}");
        p.key(KeyCode::Enter, KeyModifiers::SHIFT);
        assert!(p.app.answers.sheet.is_none() && matches!(p.app.mode, Mode::Normal), "{status}");
        p.press(KeyCode::Char('X'));
        if status == "queued" {
            p.untouched();
        }
    }
}

// ---- recovery and stale words ----------------------------------------------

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
    assert!(p.text().contains("Cancel the undelivered answer"));
    p.enter();
    let w = p.writes();
    assert_eq!(w[0]["cmd"], "cancel_undelivered_hand_answers");
    assert_eq!(w[0]["operation"], json!(uuid_n(9)));

    let mut p = Page::new(snapshot(vec![recovering("stale")]), (120, 30));
    p.enter();
    let text = p.text();
    assert!(!text.contains("Send") && text.contains(SILK) && text.contains("c copy"), "{text}");
    p.enter();
    p.untouched();

    let mut p = Page::new(snapshot(vec![recovering("unsafe_input")]), (120, 30));
    p.enter();
    assert!(p.text().contains(&format!("Your answer ❯ {SILK}")), "the held words, to edit");
}

/// T-2074: a seated asker's hand, a crown's too, is lowered from its unknown
/// delivery without a resend; leaving it up is a row that says so, and a
/// refused lower says why.
#[test]
fn an_unknown_delivery_is_lowered_or_left_up_and_a_refusal_shows() {
    for crowned in [false, true] {
        let mut b = snapshot(vec![recovering("delivery_unknown")]);
        b.crown = crowned.then(|| ulid_n(5));
        let mut p = Page::new(b, (120, 30));
        p.enter();
        let text = p.text();
        assert!(text.contains("Lower the hand  nothing is sent again"), "{text}");
        assert!(text.contains("Leave it up") && !text.contains("  Close"), "{text}");
        super::to_lower_row(&mut p.app);
        p.press(KeyCode::Down);
        p.enter();
        p.untouched();
        assert!(p.app.answers.sheet.is_none() && p.app.lit_ask().is_some(), "left up");

        *p.refuse.borrow_mut() = Some("ask changed; current revision 3".into());
        super::lower_from_sheet(&mut p.app);
        let lower =
            json!({"cmd":"lower_hand_by_id","ticket":ulid_n(5),"hand":"paper","revision":1});
        assert_eq!(p.writes(), std::slice::from_ref(&lower));
        let text = p.text();
        assert!(
            text.contains("the hand was not lowered ∙ ask changed; current revision 3"),
            "{text}"
        );

        // A refused one can be tried again.
        *p.refuse.borrow_mut() = None;
        super::lower_from_sheet(&mut p.app);
        assert_eq!(p.writes(), [lower.clone(), lower]);
    }
}

/// A written answer and a question back wrap like the ask field (T-2020).
#[test]
fn a_long_written_answer_wraps() {
    let words = (1..=30).map(|n| format!("word{n:02}")).collect::<Vec<_>>().join(" ");
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    p.typed(&words);
    let text = p.text();
    assert!((1..=30).all(|n| text.contains(&format!("word{n:02}"))), "{text}");
    p.press(KeyCode::Up);
    p.typed("HERE");
    let text = p.text();
    assert!(text.contains("HERE") && !text.contains("word30HERE"), "a row up: {text}");
}

#[test]
fn words_outlive_a_changed_or_closed_ask_and_copy() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    p.typed("Is the silk heavier?");
    let mut renewed = paper();
    renewed["revision"] = json!(2);
    p.refresh(snapshot(vec![renewed.clone(), run()]));
    let text = p.text();
    assert!(text.contains("agy changed this ask since you opened it."), "{text}");
    assert!(text.contains("Ask agy: “Is the silk heavier?”"), "{text}");
    crate::clipboard::COPIED.with(|c| c.borrow_mut().clear());
    p.press(KeyCode::Char('c'));
    let copied = crate::clipboard::COPIED.with(|c| c.borrow().clone());
    assert_eq!(copied, vec!["Is the silk heavier?".to_string()]);
    // See the new ask: the words kept for it.
    p.enter();
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    assert!(p.text().contains("Ask agy ❯ Is the silk heavier?"), "{}", p.text());
    p.untouched();
    // Closed under the words: nothing sent, the words to copy, Esc lets go.
    let mut b = snapshot(vec![run()]);
    let mut closed = renewed;
    closed["closed_by"] = json!(format!("agent:{}", uuid_n(51)));
    closed["closed_ms"] = json!(1730973900000u64);
    b.ticket_mut(ulid_n(5)).unwrap().closed_hands =
        serde_json::from_value(json!([closed])).unwrap();
    p.refresh(b);
    let text = p.text();
    assert!(text.contains("closed this ask while you wrote. Nothing was sent."), "{text}");
    p.typed("more words");
    p.enter();
    p.untouched();
    assert!(p.app.answers.sheet.is_none(), "Close lets the words go");
}

/// A note still being written when its hand closes is kept to copy, as a
/// written answer is, whether typed or back from `^g` (T-2060): over an
/// attached note the newer words, and an emptied field never the loss of it.
#[test]
fn a_note_being_written_outlives_its_closed_ask() {
    use crate::external::{Editors, Outcome};
    for (attached, written, kept) in [
        (None, "Saved in nvim\n", "Saved in nvim"),
        (Some("The first note"), "The second note\n", "The second note"),
        (Some("The first note"), "", "The first note"),
    ] {
        for withdrawn in [false, true] {
            let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
            p.app.editors = Editors::of("nvim");
            p.enter();
            if let Some(words) = attached {
                p.press(KeyCode::Char('n'));
                p.typed(words);
                p.enter();
            }
            p.press(KeyCode::Char('n'));
            p.key(KeyCode::Char('g'), KeyModifiers::CONTROL);
            let out = p.app.pending_external_edit.take().unwrap();
            assert_eq!(out.text, attached.unwrap_or_default());
            p.app.external_edit_done(Ok(Outcome::Changed(written.into()))).unwrap();
            let mut b = snapshot(vec![run()]);
            let mut closed = paper();
            closed["closed_by"] =
                json!(if withdrawn { format!("agent:{}", uuid_n(51)) } else { "person".into() });
            closed["closed_ms"] = json!(1730973900000u64);
            b.ticket_mut(ulid_n(5)).unwrap().closed_hands =
                serde_json::from_value(json!([closed])).unwrap();
            p.refresh(b);
            let text = p.text();
            assert!(text.contains("Nothing was sent. Your words:"), "{text}");
            assert!(text.contains(&format!("Note: {kept}")), "{text}");
            crate::clipboard::COPIED.with(|c| c.borrow_mut().clear());
            p.press(KeyCode::Char('c'));
            let copied = crate::clipboard::COPIED.with(|c| c.borrow().clone());
            assert_eq!(copied, vec![kept.to_string()]);
            p.untouched();
            p.enter();
            p.untouched();
            assert!(p.app.answers.sheet.is_none(), "Close lets the words go");
        }
    }
}

#[test]
fn a_refused_send_keeps_the_hand_open_and_says_why() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    *p.refuse.borrow_mut() = Some("asker unavailable".into());
    p.enter();
    p.enter();
    assert!(p.app.answers.sheet.is_some());
    assert!(p.text().contains("asker unavailable"), "{}", p.text());
}

// ---- pointer ---------------------------------------------------------------

#[test]
fn a_click_on_a_choice_sends_it_and_one_on_ask_first_asks() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    let at = spot_of(&p.lines(), "ask agy a question first");
    click(&mut p.app, at);
    assert_eq!(
        p.app.answers.sheet.as_ref().map(|s| s.step),
        Some(crate::app::hand_answers::Step::Clarify(crate::app::hand_answers::Back::Choose))
    );
    p.press(KeyCode::Esc);
    let at = spot_of(&p.lines(), &format!("2  {SILK}"));
    click(&mut p.app, at);
    p.sent(json!([answer("paper", "answer", SILK)]));
}

// ---- ink and placement -----------------------------------------------------

#[test]
fn selected_hand_recedes_the_shoreline_margins_with_the_pane() {
    let mut p = Page::new(snapshot(vec![paper()]), (189, 60));
    p.app.theme = Theme::new(Flavor::Blue, Profile::TrueColor);
    p.app.seed_pref(|prefs| prefs.agent_screen = crate::prefs::AgentScreen::Shoreline);
    let mut shot = live_shot(false);
    shot.bg = Color::Rgb(39, 56, 73);
    p.app.live = Some(crate::live::Live::fixed(uuid_n(51), shot));
    select_first_session(&mut p.app);
    let rest = p.frame();
    select_hand_from_top(&mut p.app, 0);
    for editing in [false, true] {
        if editing {
            p.enter();
        }
        let frame = p.frame();
        assert!(lines_of(&frame).iter().any(|s| s.contains("▎ ! agy raised a hand")));
        let pane = p.app.live_rect.get().unwrap();
        let x = pane.right() - 1;
        for y in pane.y + 1..pane.bottom() {
            let fill = frame[(x - 1, y)].bg;
            assert_ne!(fill, rest[(x - 1, y)].bg);
            for margin in [pane.x, x] {
                assert_eq!(frame[(margin, y)].bg, fill, "x={margin} y={y} editing={editing}");
            }
            assert_eq!(frame[(x + 1, y)], rest[(x + 1, y)]);
        }
    }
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
    assert_eq!(lit[(qx, qy)].bg, theme.bg.unwrap(), "the ask is on the content ground");
    let (ox, oy) = spot_of(&lines, RUN);
    assert_ne!(lit[(ox, oy)].fg, theme.attn, "the other ask recedes");
    let (rx, ry) = spot_of(&lines, "SESSIONS");
    assert_eq!(lit[(rx, ry)].fg, theme.rest.dim1, "the rail stays lit");
}

#[test]
fn a_focused_hand_at_the_transcript_top_edge_keeps_its_ink() {
    let before = (1..=10).map(|n| format!("- Earlier row {n}.")).collect::<Vec<_>>();
    let after = (1..=25).map(|n| format!("- Later row {n}.")).collect::<Vec<_>>();
    let path = write_transcript(
        "focused-hand-at-transcript-edge",
        &format!(
            "{}\n{}\n{}\n",
            agy_reply(0, T1 - 2000, &before.join("\n")),
            agy_call(1, T1, PAPER),
            agy_reply(2, T1 + 2000, &after.join("\n"))
        ),
    );
    for size in [(120, 30), (80, 24)] {
        let p = Page::new(follow_board(vec![paper()], &path), size);
        p.frame();
        let (key, head) = {
            let layouts = p.app.page_composed.borrow();
            let conversation = &layouts[&uuid_n(51)];
            (conversation.doc.key, conversation.heads[0].1.start)
        };
        p.app.preview.jump(head);
        let frame = p.frame();
        let lines = lines_of(&frame);
        // Full screen (T-2180) the pills have the row under the heading.
        let small = size.0 == 80;
        let title = spot_of(&lines, if small { "✓ ᐱ agy" } else { "PREVIEW" }).1;
        let (x, y) = spot_of(&lines, "▎ ! agy raised a hand");
        assert_eq!(p.app.preview.drawn_rows(key).unwrap().start, head);
        assert_eq!(y, title + 1 + u16::from(small), "the hand starts under the heading");
        assert_eq!(frame[(x, y)].fg, p.app.theme.attn);
    }
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[test]
fn the_open_hand_is_one_structure_under_its_head_and_the_rail_stays() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    let before = p.frame();
    p.enter();
    let open = p.frame();
    let lines = lines_of(&open);
    let theme = &p.app.theme;
    // One head, no frame, no second title.
    assert_eq!(
        lines.iter().filter(|l| l.contains("▎ ! agy raised a hand")).count(),
        1,
        "{lines:#?}"
    );
    assert!(!lines.iter().any(|l| l.contains('╭') || l.contains("ANSWER agy")), "{lines:#?}");
    let (_, head) = spot_of(&lines, "▎ ! agy raised a hand");
    let (_, choice) = spot_of(&lines, &format!("1  {MATTE}"));
    let (_, foot) = spot_of(&lines, "Clarify…");
    // Every row wears the bar but the gap above the answer rows, blank
    // (the person's note, T-1931).
    let preview = rail_heading_x(&lines).saturating_sub(1) as usize;
    for y in head..=foot {
        let row: String = lines[y as usize].chars().take(preview).collect();
        let row = row.trim();
        let gap = y == choice - 1;
        assert!(if gap { row.is_empty() } else { row.starts_with('▎') }, "row {y}: {lines:#?}");
    }
    assert!(choice > head && foot > choice);
    let (qx, qy) = spot_of(&lines, PAPER);
    assert_eq!(open[(qx, qy)].fg, before[(qx, qy)].fg, "the question stays lit");
    let (rx, ry) = spot_of(&lines, "SESSIONS");
    assert_eq!(open[(rx, ry)].fg, before[(rx, ry)].fg, "the rail stays lit");
    assert!(lines.iter().any(|l| l.contains("████████████")), "the shin stays");
    // The one saturated colour marks only the bar in the rows the answer
    // adds (the head and a raised hand's words wear it by design, T-1607).
    let rail = rail_heading_x(&lines);
    for y in choice - 1..=foot {
        for x in 0..rail.saturating_sub(1) {
            let c = &open[(x, y)];
            if c.fg == theme.attn && c.symbol() != " " {
                assert!(["!", "▎"].contains(&c.symbol()), "{:?} at {x},{y}", c.symbol());
            }
            assert_ne!(c.bg, theme.attn, "no needs-you ground");
        }
    }
}

// ---- links -----------------------------------------------------------------

#[test]
fn a_picked_link_owns_enter_in_the_open_hand() {
    let mut p = Page::new(snapshot(vec![step()]), (120, 30));
    p.enter();
    p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
    p.enter();
    p.untouched();
    assert!(p.app.status.contains("opening https://example.com/proofs/winter"), "{}", p.app.status);
    assert!(p.app.answers.sheet.is_some(), "the hand stays open");
    p.enter();
    p.sent(json!([answer("proof", "done", "I’ve done it")]));
}

/// A copy from an open hand is a copy like any other (T-1770): the `C`
/// collection's offer is forgotten, so a later paste of the list's words
/// no longer reads as the list and clears nothing. Both of the hand's
/// copies: its picked link, and the words that outlived a changed ask.
#[test]
fn a_copy_in_an_open_hand_forgets_the_collections_offer() {
    let collect = |p: &mut Page| {
        p.press(KeyCode::Char('C'));
        assert_eq!(p.app.collected(), 1, "{}", p.app.status);
        crate::collect::join(&p.app.collected_keys().iter().map(String::as_str).collect::<Vec<_>>())
    };

    let mut p = Page::new(snapshot(vec![step()]), (120, 30));
    let list = collect(&mut p);
    p.enter();
    p.key(KeyCode::Char('n'), KeyModifiers::CONTROL);
    p.press(KeyCode::Char('c'));
    assert_eq!(p.app.status, "link copied");
    p.app.pasted_whole(&list);
    assert_eq!(p.app.collected(), 1, "the clipboard holds the link, not the list");

    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    let list = collect(&mut p);
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    p.typed("Is the silk heavier?");
    let mut renewed = paper();
    renewed["revision"] = json!(2);
    p.refresh(snapshot(vec![renewed, run()]));
    p.press(KeyCode::Char('c'));
    assert_eq!(p.app.status, "your words copied");
    p.app.pasted_whole(&list);
    assert_eq!(p.app.collected(), 1, "the clipboard holds the words, not the list");
}

// ---- the transcript the hands came from (T-1633) ---------------------------

fn agy_reply(index: u64, ms: u64, words: &str) -> Value {
    json!({"step_index":index,"source":"MODEL","type":"PLANNER_RESPONSE",
           "status":"DONE","created_at":iso(ms),"content":words})
}

pub(super) fn append_reply(p: &mut Page, path: &std::path::Path, index: u64, words: &str) {
    use std::io::Write;
    use std::time::{Duration, Instant};

    let reply = agy_reply(index, T1 + 1000 * index, words);
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    writeln!(file, "{reply}").unwrap();
    let until = Instant::now() + Duration::from_secs(4);
    loop {
        p.app.poll_page_transcript();
        let doc = &p.app.page_transcripts[&uuid_n(51)];
        if doc.messages().iter().any(|m| doc.text(m).contains(words)) {
            break;
        }
        assert!(Instant::now() < until, "native transcript did not deliver {words}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn follow_board(hands: Vec<Value>, path: &std::path::Path) -> Board {
    let mut board = snapshot(hands);
    let rec = board.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    rec.transcript_path = Some(path.display().to_string());
    board
}

fn heading_row(p: &Page) -> u16 {
    spot_of(&p.lines(), "agy raised a hand").1
}

#[test]
fn appended_output_keeps_a_focused_hand_and_its_draft_in_place() {
    let draft = "Give the shop hours";
    let path = write_transcript("focused-hand-growth", &format!("{}\n", agy_call(0, T1, PAPER)));
    let mut p = Page::new(follow_board(vec![paper()], &path), (120, 30));
    p.app.live = Some(crate::live::Live::fixed(uuid_n(51), live_shot(false)));
    let head = |p: &Page| spot_of(&p.lines(), "▎ ! agy raised a hand");

    let reading = head(&p);
    append_reply(&mut p, &path, 1, "Checking the printer's quote.");
    assert_eq!(head(&p), reading, "the folded hand stays where it was read");
    p.enter();
    p.press(KeyCode::Char('n'));
    p.typed(draft);
    let before = p.lines();
    let writing = spot_of(&before, draft);
    let proofs: Vec<_> = (2..=20).map(|i| format!("- Checked proof page {i}.")).collect();
    append_reply(&mut p, &path, 2, &proofs.join("\n"));
    let after = p.lines();
    assert_eq!(spot_of(&after, draft), writing, "the unsent draft stays in place");
    assert_eq!(spot_of(&after, "▎ ! agy raised a hand"), spot_of(&before, "▎ ! agy raised a hand"));
    p.press(KeyCode::Char('!'));
    assert!(p.text().contains("Give the shop hours!"));
    p.untouched();

    p.press(KeyCode::Esc);
    p.press(KeyCode::Esc);
    select_first_session(&mut p.app);
    assert!(p.text().contains("Checked proof page 20."));
    append_reply(&mut p, &path, 21, "Finished checking the proofs.");
    p.frame();
    p.app.land_arrivals();
    assert!(p.text().contains("Finished checking the proofs."));
    p.press(KeyCode::Char('{'));
    assert!(p.app.preview.view.get().offset < p.app.preview.view.get().max);
}

#[test]
fn streamed_output_keeps_the_hand_anchored_when_the_draft_changes_height() {
    let ask = "What should the back cover say?";
    let h = hand("back", ask, json!({"kind":"question","why":"The printer needs it today."}), T1);
    let path = write_transcript("hand-draft-height", &format!("{}\n", agy_call(0, T1, ask)));
    let mut p = Page::new(follow_board(vec![h], &path), (120, 30));
    p.app.live = Some(crate::live::Live::fixed(uuid_n(51), live_shot(false)));
    let folded = heading_row(&p);
    let lines: Vec<_> = (1..=24).map(|i| format!("- Rechecked plate {i}.")).collect();
    append_reply(&mut p, &path, 1, &lines.join("\n"));
    assert_eq!(heading_row(&p), folded);

    p.enter();
    p.typed("Include the shop hours.");
    let one_line = heading_row(&p);
    assert!(one_line <= folded && folded - one_line < 7, "opening only lifts to fit");
    p.key(KeyCode::Enter, KeyModifiers::SHIFT);
    p.typed("Or list the opening time.");
    let two_lines = heading_row(&p);
    assert!(two_lines <= one_line && one_line - two_lines <= 1, "one added draft row");
    assert_eq!(
        spot_of(&p.lines(), "Or list the opening time.").1,
        spot_of(&p.lines(), "Include the shop hours.").1 + 1
    );
    p.app.on_paste(" The print order includes a prepaid return envelope so readers can reply directly to the shop.").unwrap();
    let wrapped = heading_row(&p);
    assert!(wrapped <= two_lines && two_lines - wrapped <= 1, "one wrapped draft row");
    assert!(p.text().contains("reply directly to the shop."));
    p.press(KeyCode::Esc);
    assert_eq!(heading_row(&p), folded, "folding restores the reading position");
    p.enter();
    assert_eq!(heading_row(&p), wrapped, "reopening restores the wrapped draft");
    assert!(p.text().contains("reply directly to the shop."));
    p.untouched();
}

#[test]
fn streaming_and_delivery_keep_the_recent_hand_at_its_clamped_reading_row() {
    let earlier: Vec<_> = (1..=13).map(|i| format!("- Earlier proof page {i}.")).collect();
    let path = write_transcript(
        "hand-delivery-position",
        &format!("{}\n{}\n", agy_reply(0, T1 - 3000, &earlier.join("\n")), agy_call(1, T1, PAPER)),
    );
    let mut p = Page::new(follow_board(vec![paper(), run()], &path), (120, 34));
    let focused_row = heading_row(&p);
    let fresh: Vec<_> = (1..=25).map(|i| format!("- Checked catalogue sheet {i}.")).collect();
    append_reply(&mut p, &path, 2, &fresh.join("\n"));
    assert_eq!(heading_row(&p), focused_row);
    p.enter();
    assert_eq!(heading_row(&p), focused_row, "the sheet fits at the reading row");
    p.enter();
    p.sent(json!([answer("paper", "answer", MATTE)]));
    assert_eq!(heading_row(&p), focused_row, "send folds in place");

    let (sending, closed) = answered(paper(), json!({"kind":"answer","text":MATTE}));
    p.refresh(follow_board(vec![sending, run()], &path));
    assert_eq!(heading_row(&p), focused_row, "sending stays in place");
    let mut board = follow_board(vec![run()], &path);
    board.ticket_mut(ulid_n(5)).unwrap().closed_hands =
        serde_json::from_value(json!([closed])).unwrap();
    p.refresh(board);
    assert_eq!(p.app.reading_hand(ulid_n(5)).as_deref(), Some("paper"));
    assert_eq!(heading_row(&p), focused_row, "delivery keeps the selected hand in place");
    assert!(p.text().contains("▸ Your answer"));
    append_reply(&mut p, &path, 3, "The printer has the selected paper.");
    assert_eq!(heading_row(&p), focused_row, "follow-up output keeps the answered hand in place");
    p.press(KeyCode::Down);
    assert_eq!(p.app.reading_hand(ulid_n(5)).as_deref(), Some("run"));
    select_first_session(&mut p.app);
    assert!(p.text().contains("The printer has the selected paper."));
}

fn follow_pane(output: &str) -> crate::live::Shot {
    let rule = "─".repeat(78);
    let rows = crate::live::parse(&format!("{output}\n\n{rule}\n❯ \n{rule}"));
    let cursor = Some((2, (rows.len() - 2) as u16));
    crate::live::Shot { rows, cols: 80, cursor, ..Default::default() }
}

#[test]
fn a_live_hand_does_not_bounce_when_the_transcript_catches_up_with_the_pane() {
    let first = "The printer quoted for two paper weights.";
    let path = write_transcript(
        "hand-fade-position",
        &format!("{}\n{}\n", agy_call(0, T1, PAPER), agy_reply(1, T1 + 1000, first)),
    );
    let mut p = Page::new(follow_board(vec![paper()], &path), (120, 30));
    p.app.live = Some(crate::live::Live::fixed(uuid_n(51), follow_pane(first)));
    let folded = heading_row(&p);
    p.enter();
    p.press(KeyCode::Char('n'));
    p.typed("Use the thicker stock.");
    let editing = heading_row(&p);
    assert!(editing < folded, "the editor needs room near the seam");
    let streaming = "- The matte stock is in the warehouse.\n- The silk stock ships from the printer.\n- Both can arrive on Friday.\n- The proof is ready for pickup.";
    p.app.live.as_mut().unwrap().update_shot(follow_pane(streaming));
    let lifted = heading_row(&p);
    assert!(lifted < editing, "fresh pane rows take room from the draft");
    let draft_row = spot_of(&p.lines(), "Use the thicker stock.").1;
    append_reply(&mut p, &path, 2, streaming);
    assert_eq!(heading_row(&p), lifted, "flushing the pane's lines does not bounce the hand");
    assert_eq!(spot_of(&p.lines(), "Use the thicker stock.").1, draft_row);
    p.untouched();
}

#[test]
fn a_height_only_resize_reflows_a_short_hand_to_the_live_pane() {
    let path = write_transcript("hand-resize-height", &format!("{}\n", agy_call(0, T1, PAPER)));
    let mut p = Page::new(follow_board(vec![paper()], &path), (120, 24));
    p.app.live = Some(crate::live::Live::fixed(uuid_n(51), live_shot(false)));
    let short = heading_row(&p);
    p.size = (120, 36);
    assert!(p.app.on_event(ratatui::crossterm::event::Event::Resize(120, 36)).unwrap());
    assert_eq!(heading_row(&p), short + 12, "the short conversation still meets the pane");
    p.size = (120, 24);
    assert!(p.app.on_event(ratatui::crossterm::event::Event::Resize(120, 24)).unwrap());
    assert_eq!(heading_row(&p), short);
}

/// The paper ask's agent with a conversation long enough to scroll, its
/// raise early, `extra` more replies after it. `name` is the caller's own:
/// `write_transcript`'s directory is per process, and tests run in parallel.
pub(super) fn long_board(name: &str, extra: usize) -> Board {
    let mut lines = vec![agy_call(0, T1, PAPER)];
    for i in 0..30 + extra {
        lines.push(json!({"step_index":i + 1,"source":"MODEL","type":"PLANNER_RESPONSE",
            "status":"DONE","created_at":iso(T1 + 1000 * (i as u64 + 1)),
            "content":format!("Working through proof page {i}.")}));
    }
    let jsonl: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let path = write_transcript(&format!("long-{name}-{extra}"), &jsonl);
    let mut b = snapshot(vec![paper(), run()]);
    let rec = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    rec.transcript_path = Some(path.display().to_string());
    b
}

#[test]
fn leaving_the_hands_returns_to_the_bottom_grown_or_to_where_the_reader_was() {
    // Opened on a hand, the page returns to the conversation's bottom.
    let mut p = Page::new(long_board("leaving", 0), (120, 30));
    p.frame();
    assert!(p.app.preview.view.get().offset < p.app.preview.view.get().max, "the hand is up");
    select_first_session(&mut p.app);
    p.frame();
    let v = p.app.preview.view.get();
    assert_eq!(v.offset, v.max, "the bottom: {v:?}");
    // At the bottom, into a hand and back while the conversation grew.
    select_hand_from_top(&mut p.app, 0);
    p.frame();
    p.refresh(long_board("leaving", 12));
    p.frame();
    select_first_session(&mut p.app);
    p.frame();
    let v = p.app.preview.view.get();
    assert_eq!(v.offset, v.max, "the new bottom: {v:?}");
    // Mid-scroll: back to the same place.
    p.press(KeyCode::Char('{'));
    p.frame();
    let at = p.app.preview.view.get().offset;
    assert!(at < p.app.preview.view.get().max);
    select_hand_from_top(&mut p.app, 0);
    p.frame();
    select_first_session(&mut p.app);
    p.frame();
    assert_eq!(p.app.preview.view.get().offset, at, "where the reader was");
}

#[test]
fn closing_brace_leaves_a_focused_hand_at_the_bottom() {
    for earlier in [0, 30] {
        let mut jsonl = String::new();
        for i in 0..earlier {
            let reply =
                agy_reply(i as u64, T1 - 1000 + i as u64, &format!("Checked proof page {i}."));
            jsonl.push_str(&format!("{reply}\n"));
        }
        jsonl.push_str(&format!("{}\n", agy_call(earlier, T1, PAPER)));
        let path = write_transcript(&format!("hand-at-bottom-{earlier}"), &jsonl);
        // `]` leaves it too (T-1919, T-1963), the short reply's too.
        for leave in ['}', ']'] {
            let mut p = Page::new(follow_board(vec![paper()], &path), (120, 30));
            let v = p.app.preview.view.get();
            assert_eq!(v.offset, v.max, "the hand is at the bottom: {v:?}");
            assert_eq!(v.max > 0, earlier > 0, "the short transcript fits: {v:?}");
            assert_eq!(p.app.selected_hand(ulid_n(5)), Some("paper"));

            p.press(KeyCode::PageDown);
            assert_eq!(p.app.selected_hand(ulid_n(5)), Some("paper"), "{leave}");
            p.press(KeyCode::Char(leave));
            assert!(
                matches!(p.app.rail_row(), Some(crate::app::RailRow::Session(s)) if s.id == uuid_n(51)),
                "{leave} {earlier}"
            );
            p.frame();
            let v = p.app.preview.view.get();
            assert_eq!(v.offset, v.max, "the transcript stays at the bottom: {v:?}");
            p.untouched();
        }
    }
}

/// `]` on a hand leaves it and does what `]` does on the transcript with no
/// hand (T-1963; T-1919 made it `}`): the latest, with no glide, focus on
/// the asker, following the next reply. The same with the hand's choices
/// open, outside a field (round 1's blocker: the sheet swallowed it).
/// Neighbour: `}` on a hand keeps its quarter page with the glide, onto the
/// asker.
#[test]
fn right_bracket_on_a_hand_jumps_to_the_bottom_as_on_the_transcript() {
    #[derive(Clone, Copy, Debug)]
    enum From {
        Transcript,
        Hand,
        Choices,
    }
    // (at the foot, glides, on the asker, hand folded, follows the next reply)
    let land = |from: From| {
        let board = long_board(&format!("bracket-{from:?}"), 0);
        let rec = board.sessions.iter().find(|s| s.id == uuid_n(51)).unwrap();
        let path = std::path::PathBuf::from(rec.transcript_path.clone().unwrap());
        let mut p = Page::new(board, (120, 30));
        p.frame();
        match from {
            From::Transcript => {
                select_first_session(&mut p.app);
                p.frame();
                for _ in 0..4 {
                    p.press(KeyCode::Char('{'));
                    p.frame();
                }
            }
            From::Hand => assert_eq!(p.app.selected_hand(ulid_n(5)), Some("paper")),
            From::Choices => {
                assert_eq!(p.app.selected_hand(ulid_n(5)), Some("paper"));
                p.enter();
                assert!(p.app.answers.sheet.is_some(), "the choices are open");
                assert!(p.text().contains("Recycled matte"), "{}", p.text());
            }
        }
        let start = p.app.preview.view.get();
        assert!(start.max - start.offset > start.page / 4, "scrolled up: {start:?}");
        p.press(KeyCode::Char(']'));
        let glides = p.app.preview.glide.get().is_some();
        let on_asker = matches!(
            p.app.rail_row(),
            Some(crate::app::RailRow::Session(s)) if s.id == uuid_n(51)
        );
        let folded = p.app.answers.sheet.is_none();
        p.frame();
        let v = p.app.preview.view.get();
        let foot = v.offset == v.max;
        let rows: Vec<_> = (1..=12).map(|i| format!("- Checked proof page {i}.")).collect();
        append_reply(&mut p, &path, 31, &rows.join("\n"));
        p.frame();
        p.app.land_arrivals();
        p.frame();
        let grown = p.app.preview.view.get();
        assert!(grown.max > v.max, "the reply grew the conversation: {v:?} {grown:?}");
        p.untouched();
        (foot, glides, on_asker, folded, grown.offset == grown.max)
    };
    let transcript = land(From::Transcript);
    let want = "(foot, glides, on the asker, folded, follows)";
    assert_eq!(transcript, (true, false, true, true, true), "{want}");
    assert_eq!(land(From::Hand), transcript, "focused hand: {want}");
    assert_eq!(land(From::Choices), transcript, "open choices: {want}");

    let mut p = Page::new(long_board("brace-hand", 0), (120, 30));
    p.frame();
    let start = p.app.preview.view.get();
    assert_eq!(p.app.selected_hand(ulid_n(5)), Some("paper"));
    assert!(start.max - start.offset > start.page / 4, "a quarter page below: {start:?}");
    p.press(KeyCode::Char('}'));
    assert!(p.app.preview.glide.get().is_some(), "`}}` glides");
    let pressed = p.app.preview.view.get().offset;
    assert_eq!(pressed, start.offset + (start.page / 4).max(1), "a quarter page, not the foot");
    assert!(matches!(
        p.app.rail_row(),
        Some(crate::app::RailRow::Session(s)) if s.id == uuid_n(51)
    ));
    // Drawn, the glide lands on the quarter page and stays on the asker.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
    p.frame();
    while p.app.preview.animating() {
        assert!(std::time::Instant::now() < until, "the glide never landed");
        std::thread::sleep(std::time::Duration::from_millis(10));
        p.frame();
    }
    // Off the hand the page gains a row and keeps its reading edge.
    let drawn = p.app.preview.view.get();
    assert_eq!(drawn.offset + drawn.page, pressed + start.page, "`}}`'s place: {drawn:?}");
    assert!(drawn.offset < drawn.max, "not the foot: {drawn:?}");
    assert!(matches!(
        p.app.rail_row(),
        Some(crate::app::RailRow::Session(s)) if s.id == uuid_n(51)
    ));
    p.untouched();
}

/// End stays the foot's alone (T-1919): on a hand whose conversation fits
/// it is unbound, so replies arriving after it keep the hand in view.
/// Neighbour: on a long conversation End takes the foot and keeps the hand.
#[test]
fn end_on_a_fitting_hand_keeps_it_in_view_as_replies_arrive() {
    let path = write_transcript("end-fitting-hand", &format!("{}\n", agy_call(0, T1, PAPER)));
    let mut p = Page::new(follow_board(vec![paper()], &path), (120, 30));
    p.frame();
    assert_eq!(p.app.preview.view.get().max, 0, "the conversation fits");
    p.press(KeyCode::End);
    p.frame();
    let rows: Vec<_> = (1..=30).map(|i| format!("- Checked proof page {i}.")).collect();
    append_reply(&mut p, &path, 1, &rows.join("\n"));
    p.frame();
    p.app.land_arrivals();
    p.frame();
    assert_eq!(p.app.selected_hand(ulid_n(5)), Some("paper"));
    assert!(p.text().contains("▎ ! agy raised a hand"), "the hand scrolled away:\n{}", p.text());
    p.untouched();

    let mut p = Page::new(long_board("end-long", 0), (120, 30));
    p.frame();
    assert!(p.app.preview.view.get().offset < p.app.preview.view.get().max, "the hand is up");
    p.press(KeyCode::End);
    p.frame();
    let v = p.app.preview.view.get();
    assert_eq!(v.offset, v.max, "End lands at the foot: {v:?}");
    assert_eq!(p.app.selected_hand(ulid_n(5)), Some("paper"));
}

/// A bracket typed into a hand's field is a character, never the page's
/// key (T-1919).
#[test]
fn a_bracket_typed_into_an_answer_stays_a_character() {
    let mut p = Page::new(snapshot(vec![question()]), (120, 30));
    p.enter();
    p.typed("Back [cover] {spine}");
    assert_eq!(p.app.selected_hand(ulid_n(5)), Some("back"));
    p.untouched();
    p.enter();
    p.sent(json!([answer("back", "answer", "Back [cover] {spine}")]));

    // And into a choice's note (T-1963: `]` outside a field leaves the hand).
    let mut p = Page::new(snapshot(vec![paper()]), (120, 30));
    p.enter();
    p.press(KeyCode::Char('n'));
    p.typed("Matte [cover] {spine}");
    assert_eq!(p.app.selected_hand(ulid_n(5)), Some("paper"));
    p.enter();
    p.untouched();
    p.enter();
    p.sent(json!([noted("paper", "answer", MATTE, "Matte [cover] {spine}")]));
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
    let composed = format!(
        "decision hand paper\n> {PAPER}\n\nThe person chose:\n{SILK}\nNote: Heavier stock please."
    );
    let clarify_composed =
        format!("decision hand paper · revision 2\n> {PAPER}\n\nThe person asks:\nIs the silk heavier?\n\n{}", mesimon_core::person_hand::CLARIFY_TAIL);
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
pub(super) const T1: u64 = 1730973600000;
const T_ASKED: u64 = 1730973660000;
const T2: u64 = 1730973720000;

pub(super) fn iso(ms: u64) -> String {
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

pub(super) fn agy_call(step: usize, ms: u64, reason: &str) -> Value {
    json!({"step_index":step,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE",
        "created_at":iso(ms),"tool_calls":[{"name":"call_mcp_tool","args":{"ServerName":"mesimon",
        "ToolName":"raise_hand","Arguments":{"reason":reason}}}]})
}

pub(super) fn agy_prompt(step: usize, ms: u64, words: &str) -> Value {
    json!({"step_index":step,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE",
        "created_at":iso(ms),"content":format!("<USER_REQUEST>\n{words}\n</USER_REQUEST>")})
}

/// The paper ask renewed after the person's question back, with the agy
/// conversation as far as `flushed` says: the renewal's own call landed in
/// the file, or not yet.
pub(super) fn renewed_board(flushed: bool) -> Board {
    use mesimon_core::crownact::words_key;
    let words = format!(
        "decision hand paper · revision 2\n> {PAPER}\n\nThe person asks:\n{ASKED}\n\n{}",
        mesimon_core::person_hand::CLARIFY_TAIL
    );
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
        // The question back stands under the raise it asked about, as the
        // person's (T-1633), and again as the prompt the agent got.
        let asked = rows.iter().rposition(|r| r.contains(ASKED)).unwrap();
        let (first, back, latest) = (row_of(&rows, PAPER), asked, row_of(&rows, RENEWED));
        let mine = row_of(&rows, "▸ Your question for agy");
        assert!(first < mine && mine < back, "flushed {flushed}: {rows:#?}");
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
fn two_operations_with_the_same_words_are_two_delivered_prompts() {
    use mesimon_core::crownact::words_key;
    let words = "step hand proof\n> Approve the proof on the printer’s site\n\nThe person reports:\nI’ve done it";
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
        json!({"kind":"done","text":"I’ve done it","revision":1,"operation":uuid_n(op),"position":0,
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

// ---- cold read of the owner's round (T-1633) -------------------------------

#[test]
fn a_click_while_the_note_is_written_sends_nothing_and_keeps_the_words() {
    for size in SIZES {
        let mut p = Page::new(snapshot(vec![paper(), run()]), size);
        p.enter();
        p.press(KeyCode::Char('n'));
        p.typed("Heavier");
        for target in [format!("2  {SILK}"), "Note ❯ Heavier".to_string(), format!("1  {MATTE}")]
        {
            let at = spot_of(&p.lines(), &target);
            click(&mut p.app, at);
            p.untouched();
            let sh = p.app.answers.sheet.as_ref().expect("still open");
            assert_eq!(
                sh.note_edit.as_ref().map(|b| b.as_str().to_string()),
                Some("Heavier".into())
            );
        }
    }
}

#[test]
fn a_note_is_its_options_alone_and_follows_its_words_into_a_renewal() {
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.press(KeyCode::Char('n'));
    p.typed("For the matte");
    p.enter();
    // Another option's field opens empty, and emptied it erases nothing.
    p.press(KeyCode::Down);
    p.press(KeyCode::Char('n'));
    assert!(!p.text().contains("Note ❯ For the matte"), "{}", p.text());
    p.enter();
    assert!(p.text().contains("Note “For the matte”"), "{}", p.text());
    // Renewed with its choices reordered: the note stays with the matte.
    let mut renewed = paper();
    renewed["revision"] = json!(2);
    renewed["ask"]["options"] = json!([SILK, MATTE]);
    p.refresh(snapshot(vec![renewed.clone(), run()]));
    // Folded and opened again on the new revision: the words come along.
    p.press(KeyCode::Esc);
    p.enter();
    let (_, matte) = spot_of(&p.lines(), &format!("2  {MATTE}"));
    let (_, note) = spot_of(&p.lines(), "Note “For the matte”");
    assert!(note == matte || note == matte + 1, "{}", p.text());
    p.press(KeyCode::Char('1'));
    p.sent(json!([{"id":"paper","revision":2,"kind":"answer","text":SILK}]));
    // A renewal without the matte keeps the words for the next note.
    let mut p = Page::new(snapshot(vec![paper(), run()]), (120, 30));
    p.enter();
    p.press(KeyCode::Char('n'));
    p.typed("For the matte");
    p.enter();
    renewed["ask"]["options"] = json!([SILK, "Coated"]);
    p.refresh(snapshot(vec![renewed, run()]));
    // See the new ask: the words come along, beside no option.
    p.enter();
    assert!(p.text().contains("❯ 1  Silk"), "{}", p.text());
    assert!(!p.text().contains("Note “For the matte”"), "beside no option: {}", p.text());
    p.press(KeyCode::Char('n'));
    assert!(p.text().contains("Note ❯ For the matte"), "kept for the next note: {}", p.text());
}

#[test]
fn a_withdrawn_renewal_never_repeats_the_question_back_of_the_raise_before() {
    let mut b = renewed_board(true);
    let t = b.ticket_mut(ulid_n(5)).unwrap();
    let mut gone: Vec<Value> = serde_json::from_value(json!(t.open_hands.clone())).unwrap();
    let mut paper_hand = gone.remove(0);
    paper_hand["closed_by"] = json!(format!("agent:{}", uuid_n(51)));
    paper_hand["closed_ms"] = json!(T2 + 5000);
    t.open_hands = serde_json::from_value(json!(gone)).unwrap();
    t.closed_hands = serde_json::from_value(json!([paper_hand])).unwrap();
    let mut p = Page::new(b, (120, 30));
    select_first_session(&mut p.app);
    let rows = zone(&p);
    let mine: Vec<usize> =
        (0..rows.len()).filter(|&i| rows[i].contains("▸ Your question for agy")).collect();
    assert_eq!(mine.len(), 1, "once, under the raise it asked about: {rows:#?}");
    let first = row_of(&rows, PAPER);
    let renewed = row_of(&rows, RENEWED);
    assert!(first < mine[0] && mine[0] < renewed, "{rows:#?}");
}

/// The lit hand's own answer under it reads with the hand (T-1660): the
/// rest of the page recedes, the person's words and their label never; in
/// the hands' page and in the asker's conversation alike.
#[test]
fn the_lit_hands_own_answer_keeps_its_ink_while_the_page_recedes() {
    let mut waiting = paper();
    waiting["status"] = json!("waiting");
    waiting["revision"] = json!(2);
    waiting["responses"] = json!([{"kind":"clarify","text":ASKED,
        "revision":1,"operation":uuid_n(9),"position":0,"queued_ms":T_ASKED}]);
    let mut answered = paper();
    answered["status"] = json!("queued");
    answered["revision"] = json!(2);
    answered["responses"] = json!([{"kind":"answer","text":SILK,"note":"The client wants it premium.",
        "revision":1,"operation":uuid_n(9),"position":0,"queued_ms":T_ASKED}]);
    let jsonl = format!("{}\n", agy_call(0, T1, PAPER));
    let path = write_transcript("lit-answer", &jsonl);
    for (hand, label, words, ink) in [
        (waiting, "▸ Your question for agy", ASKED, "base"),
        (answered, "▸ Your answer", "Note: The client wants it premium.", "dim1"),
    ] {
        for conversation in [false, true] {
            let mut b = snapshot(vec![hand.clone(), run()]);
            if conversation {
                let rec = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
                rec.transcript_path = Some(path.display().to_string());
            }
            let p = Page::new(b, (120, 30));
            let place = format!("{label}, conversation {conversation}");
            assert_eq!(p.app.lit_hand().map(|h| h.id.as_str()), Some("paper"), "{place}");
            let composed = p.app.page_composed.borrow().contains_key(&uuid_n(51));
            assert_eq!(composed, conversation, "{place}: the builder that drew it");
            let theme = &p.app.theme;
            let f = p.frame();
            let lines = lines_of(&f);
            if conversation {
                assert!(lines.iter().any(|l| l.contains("PREVIEW")), "{lines:#?}");
            }
            let (lx, ly) = spot_of(&lines, label);
            let (wx, wy) = spot_of(&lines, words);
            let (ox, oy) = spot_of(&lines, RUN);
            // The elbow turns from the last ask row into the reply label.
            let bar = &f[(lx - 2, ly - 1)];
            assert_eq!(bar.symbol(), "▎", "{place}: {lines:#?}");
            assert_eq!(f[(lx - 2, ly)].symbol(), "╰");
            assert_eq!(f[(lx - 2, ly)].fg, bar.fg);
            assert_eq!(f[(lx - 1, ly)].symbol(), "─");
            assert_eq!(f[(lx - 1, ly)].fg, crate::theme::mix(bar.fg, theme.rest.base, 0.5));
            assert_eq!(f[(lx, ly)].fg, theme.rest.base);
            // The label past its arrow, and the person's own words.
            assert_eq!(f[(lx + 2, ly)].fg, theme.rest.dim1, "{place}: {lines:#?}");
            let ink = if ink == "base" { theme.rest.base } else { theme.rest.dim1 };
            assert_eq!(f[(wx, wy)].fg, ink, "{place}: {words} keeps its ink");
            // The other ask, unrelated to it, still recedes.
            assert_eq!(f[(ox, oy)].fg, theme.recede(theme.attn), "{place}: {lines:#?}");
        }
    }
}

#[test]
fn an_answered_stem_stays_quiet_when_the_next_hand_opens() {
    let (sent, _) = answered(paper(), json!({"kind":"answer","text":MATTE}));
    for profile in
        [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Ansi8, Profile::Mono]
    {
        let mut p = Page::themed(snapshot(vec![sent.clone(), run()]), (120, 30), profile);
        let ascii = profile == Profile::Mono;
        let elbow = if ascii { "+-> Your answer" } else { "╰─▸ Your answer" };
        let f = p.frame();
        let (x, y) = spot_of(&lines_of(&f), elbow);
        let theme = &p.app.theme;
        let bar = &f[(x, y - 1)];
        assert_eq!(f[(x, y)].fg, bar.fg);
        assert_eq!(f[(x + 1, y)].fg, crate::theme::mix(bar.fg, theme.rest.base, 0.5));
        assert_eq!(f[(x + 2, y)].fg, theme.rest.base);

        p.press(KeyCode::Char('j'));
        p.enter();
        let f = p.frame();
        let lines = lines_of(&f);
        let (x, y) = spot_of(&lines, elbow);
        assert_eq!(f[(x, y - 1)].symbol(), if ascii { "|" } else { "│" });
        let quiet = p.app.theme.recede(p.app.theme.rest.dim2);
        for dx in 0..3 {
            assert_eq!(f[(x + dx, y)].fg, quiet, "{profile:?}");
        }
        assert_eq!(f[(x, y - 1)].fg, quiet);
        // In mono both stems use a pipe. The choices still open under RUN.
        let ask = row_of(&lines, RUN);
        assert!(usize::from(y) < ask && ask < row_of(&lines, FOUR), "{profile:?}: {lines:#?}");
    }
}

/// A lit answer the conversation's window cuts (T-1660): what is drawn of it
/// keeps its ink, and what the zone draws under the window, the working
/// row, still recedes.
#[test]
fn a_lit_answer_cut_by_the_window_keeps_nothing_under_it() {
    let reasons: Vec<String> = (1..=30).map(|n| format!("Reason {n} for the silk.")).collect();
    let mut answered = paper();
    answered["status"] = json!("queued");
    answered["revision"] = json!(2);
    answered["responses"] = json!([{"kind":"answer","text":format!("{SILK}\n{}", reasons.join("\n")),
        "revision":1,"operation":uuid_n(9),"position":0,"queued_ms":T_ASKED}]);
    let path = write_transcript("lit-cut", &format!("{}\n", agy_call(0, T1, PAPER)));
    let mut b = snapshot(vec![answered, run()]);
    let rec = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
    rec.transcript_path = Some(path.display().to_string());
    rec.state = SessionState::Running;
    let p = Page::new(b, (120, 30));
    assert_eq!(p.app.lit_hand().map(|h| h.id.as_str()), Some("paper"));
    assert!(p.app.page_composed.borrow().contains_key(&uuid_n(51)), "the conversation drew it");
    let theme = &p.app.theme;
    let f = p.frame();
    let lines = lines_of(&f);
    let (lx, ly) = spot_of(&lines, "▸ Your answer");
    assert_eq!(f[(lx - 2, ly)].symbol(), "╰", "the connector starts at the gutter: {lines:#?}");
    assert_eq!(f[(lx + 2, ly)].fg, theme.rest.dim1, "{lines:#?}");
    let (rx, ry) = spot_of(&lines, "Reason 12 for the silk.");
    assert_eq!(f[(rx, ry)].fg, theme.rest.base, "drawn, it keeps its ink: {lines:#?}");
    let tip = p.app.tip_area.borrow();
    let bottom = tip.as_ref().unwrap().rect.bottom() - 1;
    assert!(lines[bottom as usize].contains("for the silk."));
    assert_eq!(f[(rx, bottom)].fg, theme.rest.base, "the answer keeps its ink at the cut");
    assert!(!lines.iter().any(|l| l.contains("Reason 30")), "the window cuts it: {lines:#?}");
    let (wx, wy) = spot_of(&lines, "working");
    assert_eq!(f[(wx, wy)].fg, theme.recede(theme.rest.dim2), "the working row recedes");
}

/// An ask answered and closed this visit (T-1661) is still lit under the
/// cursor, as it was while open: its head keeps `¡ … ∙ answered <when>`
/// in the bar, its answer keeps its ink, and the rest of the page recedes;
/// it takes no answer. In the hands' page and the asker's conversation.
#[test]
fn an_ask_answered_this_visit_is_lit_under_the_cursor() {
    let mut sending = paper();
    sending["status"] = json!("sending");
    sending["revision"] = json!(2);
    sending["responses"] = json!([{"kind":"answer","text":SILK,"note":"The client wants it premium.",
        "revision":1,"operation":uuid_n(9),"position":0,"queued_ms":T_ASKED}]);
    let mut closed = sending.clone();
    closed["status"] = json!("delivered");
    closed["closed_by"] = json!(mesimon_core::person_hand::ANSWERED);
    closed["closed_ms"] = json!(T_ASKED + 5000);
    let path = write_transcript("lit-answered", &format!("{}\n", agy_call(0, T1, PAPER)));
    for conversation in [false, true] {
        let board = |hands: Vec<Value>, closed: Option<&Value>| {
            let mut b = snapshot(hands);
            if let Some(c) = closed {
                b.ticket_mut(ulid_n(5)).unwrap().closed_hands =
                    serde_json::from_value(json!([c])).unwrap();
            }
            if conversation {
                let rec = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
                rec.transcript_path = Some(path.display().to_string());
            }
            b
        };
        let mut p = Page::new(board(vec![sending.clone(), run()], None), (120, 30));
        p.refresh(board(vec![run()], Some(&closed)));
        let place = format!("conversation {conversation}");
        // The cursor stays on it as it closes; off it and back again.
        assert_eq!(p.app.lit_hand().map(|h| h.id.as_str()), Some("paper"), "{place}");
        p.press(KeyCode::Char('j'));
        assert_eq!(p.app.lit_hand().map(|h| h.id.as_str()), Some("run"), "{place}");
        p.press(KeyCode::Char('k'));
        assert_eq!(p.app.lit_hand().map(|h| h.id.as_str()), Some("paper"), "{place}");
        assert_eq!(p.app.selected_hand(ulid_n(5)), None, "{place}: no X, no answer");
        let theme = &p.app.theme;
        let f = p.frame();
        let lines = lines_of(&f);
        let head = lines
            .iter()
            .find(|l| l.contains("agy raised a hand") && l.contains("answered"))
            .unwrap_or_else(|| panic!("{place}: {lines:#?}"));
        assert!(head.trim_start().starts_with("▎ ¡ agy raised a hand"), "{place}: {head}");
        assert!(!lines.iter().any(|l| l.contains("waiting for")), "{place}: {lines:#?}");
        let (px, py) = spot_of(&lines, PAPER);
        assert_eq!(f[(px - 2, py)].symbol(), "▎", "{place}: its words in the bar: {lines:#?}");
        let (lx, ly) = spot_of(&lines, "▸ Your answer");
        assert_eq!(f[(lx + 2, ly)].fg, theme.rest.dim1, "{place}: {lines:#?}");
        let (wx, wy) = spot_of(&lines, "Note: The client wants it premium.");
        assert_eq!(f[(wx, wy)].fg, theme.rest.dim1, "{place}: the answer keeps its ink");
        let (ox, oy) = spot_of(&lines, RUN);
        assert_eq!(f[(ox, oy)].fg, theme.recede(theme.attn), "{place}: {lines:#?}");
        // Answered, with no detail: Enter opens nothing (T-2131).
        p.enter();
        assert!(p.app.answers.sheet.is_none(), "{place}");
        assert!(matches!(p.app.mode, crate::app::Mode::Normal), "{place}");
        p.untouched();
    }
}

// ---- answered rows in view (T-1666) ----------------------------------------

/// `h` sent with `response` and then closed as answered at its receipt.
fn answered(mut h: Value, response: Value) -> (Value, Value) {
    let mut r = response;
    r["revision"] = json!(1);
    r["operation"] = json!(uuid_n(9));
    r["position"] = json!(0);
    r["queued_ms"] = json!(T_ASKED);
    h["status"] = json!("sending");
    h["revision"] = json!(2);
    h["responses"] = json!([r]);
    let mut closed = h.clone();
    closed["status"] = json!("delivered");
    closed["closed_by"] = json!(mesimon_core::person_hand::ANSWERED);
    closed["closed_ms"] = json!(T_ASKED + 5000);
    (h, closed)
}

/// The walk's row 3 at 80×24 (T-1666): a selected answered ask shows its
/// head, its question and the person's reply rows together, in its asker's
/// conversation and alone, whichever of the three kinds it is.
#[test]
fn a_selected_answered_ask_keeps_its_answer_in_view() {
    let path = write_transcript("answer-in-view", &format!("{}\n", agy_call(0, T1, PAPER)));
    let hands = [
        (
            question(),
            "▸ Your answer",
            vec!["Opening hours"],
            json!({"kind":"answer","text":"Opening hours"}),
        ),
        (
            paper(),
            "▸ Your answer",
            vec![MATTE, "Note: Cheaper."],
            json!({"kind":"answer","text":MATTE,"note":"Cheaper."}),
        ),
        (
            step(),
            "▸ Your report",
            vec!["I’ve done it", "Note: Approved at 10:40"],
            json!({"kind":"done","text":"I’ve done it","note":"Approved at 10:40"}),
        ),
    ];
    let pairs: Vec<_> = hands.iter().map(|(h, _, _, r)| answered(h.clone(), r.clone())).collect();
    for size in SIZES {
        for conversation in [false, true] {
            let board = |closed: bool| {
                let sent = pairs.iter().map(|(open, done)| if closed { done } else { open });
                let mut b = snapshot(if closed { vec![] } else { sent.clone().cloned().collect() });
                if closed {
                    b.ticket_mut(ulid_n(5)).unwrap().closed_hands =
                        serde_json::from_value(json!(sent.collect::<Vec<_>>())).unwrap();
                }
                if conversation {
                    let rec = b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap();
                    rec.transcript_path = Some(path.display().to_string());
                }
                b
            };
            let mut p = Page::new(board(false), size);
            p.refresh(board(true));
            for (i, (h, label, words, _)) in hands.iter().enumerate() {
                select_hand_from_top(&mut p.app, i);
                let place = format!("{size:?} conversation {conversation} {}", h["id"]);
                assert_eq!(p.app.lit_hand().map(|l| l.id.as_str()), h["id"].as_str(), "{place}");
                let lines = p.lines();
                let head = lines
                    .iter()
                    .position(|l| l.contains("▎ ¡ agy raised a hand"))
                    .unwrap_or_else(|| panic!("{place}: the head: {lines:#?}"));
                let reason = h["reason"].as_str().unwrap();
                assert!(lines[head + 1].contains(reason), "{place}: {lines:#?}");
                let mut at = head + 2 + row_of(&lines[head + 2..], label);
                for w in words {
                    at += 1;
                    assert!(lines[at].contains(w), "{place}: {w} under {label}: {lines:#?}");
                }
            }
        }
    }
}

#[test]
fn pictured_hand_fields_keep_their_drafts_and_send_only_the_selected_words() {
    use crate::image_paste::{Pasted, TEST_CLIPBOARD};
    for (field, modifier) in [
        ("answer", KeyModifiers::ALT),
        ("clarify", KeyModifiers::CONTROL),
        ("note", KeyModifiers::ALT),
    ] {
        let mut hand = if field == "answer" { question() } else { paper() };
        let mut p = Page::new(snapshot(vec![hand.clone()]), (80, 24));
        if field == "clarify" {
            p.key(KeyCode::Enter, KeyModifiers::SHIFT);
        } else {
            p.enter();
        }
        if field == "note" {
            p.press(KeyCode::Char('n'));
        }
        TEST_CLIPBOARD.set(Some(Pasted::Image(vec![1, 2, 3])));
        p.key(KeyCode::Char('v'), modifier);
        p.app.pump().unwrap();
        assert!(p.text().contains("[Image #1]"), "{}", p.text());
        if field == "note" {
            p.enter();
        }
        p.press(KeyCode::Esc);
        if field == "clarify" {
            p.key(KeyCode::Enter, KeyModifiers::SHIFT);
        } else {
            p.enter();
        }
        assert!(p.text().contains("[Image #1]"));
        if field == "note" {
            // Only the attached note belongs to the new ask, even with an edit in progress.
            p.press(KeyCode::Char('n'));
            TEST_CLIPBOARD.set(Some(Pasted::Image(vec![4, 5, 6])));
            p.key(KeyCode::Char('v'), modifier);
            p.app.pump().unwrap();
            assert!(p.text().contains("[Image #2]"));
        }
        hand["revision"] = json!(2);
        p.refresh(snapshot(vec![hand]));
        assert!(p.text().contains("See the new ask"));
        p.enter();
        assert!(p.app.answers.sheet.as_ref().unwrap().note_edit.is_none());
        if field == "clarify" {
            p.key(KeyCode::Enter, KeyModifiers::SHIFT);
        }
        *p.refuse.borrow_mut() = Some("retry".into());
        p.enter();
        assert!(p.text().contains("[Image #1]"));
        *p.refuse.borrow_mut() = None;
        p.enter();
        let writes = p.writes.borrow();
        let uploaded: Vec<_> = writes.iter().filter(|c| c["cmd"] == "upload_attachment").collect();
        assert_eq!(uploaded.len(), 2, "both attempts must upload the retained picture ({field})");
        assert!(uploaded.iter().all(|c| c["data"] == "AQID" && c["complete"] == true));
        let sends: Vec<_> = writes.iter().filter(|c| c["cmd"] == "send_hand_answers").collect();
        assert_eq!(sends.len(), 2);
        for send in sends {
            assert_eq!(send["answers"][0]["revision"], 2);
            assert_eq!(send["uploads"].as_array().unwrap().len(), 1);
            let upload = send["uploads"][0].as_str().unwrap();
            assert_eq!(
                send["answers"][0][if field == "note" { "note" } else { "text" }],
                format!("[Image #1](mesimon-attachment:{upload})")
            );
        }
    }
}

/// `^g` in each of a hand's fields (T-2060): the words go out to the person's
/// editor and come back into the same field, and only Enter sends them.
#[test]
fn ctrl_g_edits_a_hand_s_field_outside_and_sends_nothing() {
    use crate::external::{Editors, ExternalEdit, Outcome, Resolved};
    for field in ["answer", "question", "note"] {
        let hand = if field == "answer" { question() } else { paper() };
        let mut p = Page::new(snapshot(vec![hand]), (120, 30));
        if field == "question" {
            p.key(KeyCode::Enter, KeyModifiers::SHIFT);
        } else {
            p.enter();
        }
        if field == "note" {
            p.press(KeyCode::Char('n'));
        }
        p.typed("first words");
        let words =
            |p: &Page| p.app.answers.sheet.clone().unwrap().typing().unwrap().as_str().to_string();
        p.key(KeyCode::Char('g'), KeyModifiers::CONTROL);
        assert_eq!(p.app.pending_external_edit, None, "no editor found: inert");
        assert_eq!(words(&p), "first words");
        p.app.editors = Editors::of("nvim");
        assert!(p.text().contains("^g nvim"), "{field}: {}", p.text());
        for (outcome, status) in [
            (Ok(Outcome::Unchanged), "unchanged"),
            (Err(anyhow::anyhow!("exited with 1")), "nvim: exited with 1"),
        ] {
            p.key(KeyCode::Char('g'), KeyModifiers::CONTROL);
            assert_eq!(
                p.app.pending_external_edit.take(),
                Some(ExternalEdit {
                    text: "first words".into(),
                    file_name: format!("T-5-{field}.md"),
                    editor: Resolved::plain("nvim"),
                })
            );
            p.app.external_edit_done(outcome).unwrap();
            assert_eq!((words(&p).as_str(), p.app.status.as_str()), ("first words", status));
        }
        let limit = if field == "note" { 2048 } else { 8192 };
        p.app.external_edit_done(Ok(Outcome::Changed("a".repeat(limit + 1)))).unwrap();
        assert_eq!(words(&p).len(), limit + 1, "never cut");
        assert!(p.app.status.starts_with("too long"), "{}", p.app.status);
        p.app.external_edit_done(Ok(Outcome::Changed("one\n\ntwo\n".into()))).unwrap();
        let (kept, does) =
            if field == "note" { ("one two", "attaches") } else { ("one\n\ntwo", "sends") };
        assert_eq!(words(&p), kept);
        assert_eq!(p.app.status, format!("edited in nvim ∙ enter {does}"));
        p.untouched();
        p.enter();
        if field == "note" {
            p.enter();
        }
        let writes = p.writes();
        let send = writes.iter().find(|w| w["cmd"] == "send_hand_answers").unwrap();
        assert_eq!(send["answers"][0][if field == "note" { "note" } else { "text" }], kept);
    }
}

#[test]
fn note_attach_checks_the_packed_bytes_and_keeps_an_oversize_edit() {
    use crate::image_paste::{Pasted, TEST_CLIPBOARD};
    let mut p = Page::new(snapshot(vec![paper()]), (120, 30));
    p.enter();
    p.press(KeyCode::Char('n'));
    TEST_CLIPBOARD.set(Some(Pasted::Image(vec![1, 2, 3])));
    p.key(KeyCode::Char('v'), KeyModifiers::CONTROL);
    p.app.pump().unwrap();
    let link = format!("[Image #1](mesimon-attachment:{})", ulid_n(1));
    let padding = "a".repeat(2048 - link.len() - "é".len());
    p.app.on_paste(&format!("{padding}éx")).unwrap();
    p.enter();
    assert!(p.app.answers.error.contains("2048"));
    assert!(p.app.answers.sheet.as_ref().unwrap().note_edit.is_some());
    p.press(KeyCode::Backspace);
    p.enter();
    assert!(p.app.answers.sheet.as_ref().unwrap().note_edit.is_none());
    p.enter();
    let writes = p.writes();
    let send = writes.iter().find(|w| w["cmd"] == "send_hand_answers").unwrap();
    assert_eq!(send["answers"][0]["note"].as_str().unwrap().len(), 2048);
    assert_eq!(send["uploads"].as_array().unwrap().len(), 1);
}

#[test]
fn an_attached_hand_picture_fits_the_existing_wide_and_narrow_note_rows() {
    for size in SIZES {
        let mut p = Page::new(snapshot(vec![paper()]), size);
        p.enter();
        p.press(KeyCode::Char('n'));
        p.typed("Match the finish shown in ");
        crate::image_paste::TEST_CLIPBOARD.set(Some(crate::image_paste::Pasted::Image(vec![1])));
        p.key(KeyCode::Char('v'), KeyModifiers::CONTROL);
        p.app.pump().unwrap();
        p.typed(".");
        p.enter();
        let rows = p.lines();
        let choice = rows.iter().position(|row| row.contains("1  Recycled matte")).unwrap();
        let note = rows
            .iter()
            .position(|row| row.contains("Note “Match the finish shown in [Image #1].”"))
            .unwrap();
        assert_eq!(note, choice + usize::from(size.0 == 80));
    }
}

#[test]
fn earlier_crown_waiting_hand_takes_a_fresh_question_only_after_another_clear() {
    use crate::app::hand_answers::{Back, Step};
    let step = |p: &Page| p.app.answers.sheet.as_ref().map(|s| s.step);
    for (current, crowned) in [("B", true), ("C", false), ("C", true)] {
        let mut h = paper();
        h["status"] = json!("waiting");
        h["responses"] = json!([{"kind":"clarify","text":"Cost?", "recipient":{"session":uuid_n(51),"conversation":"B"}}]);
        let mut b = snapshot(vec![h]);
        b.crown = crowned.then(|| ulid_n(5));
        b.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().agy_conversation_id =
            Some(current.into());
        let mut p = Page::new(b, (80, 24));
        p.key(KeyCode::Enter, KeyModifiers::SHIFT);
        if crowned && current == "C" {
            assert_eq!(step(&p), Some(Step::Clarify(Back::Page)));
            p.typed("Cost now?");
            p.enter();
            p.sent(json!([answer("paper", "clarify", "Cost now?")]));
        } else {
            p.untouched();
            assert!(p.app.answers.sheet.is_none());
        }
    }
}

#[test]
fn unavailable_asker_lower_from_the_row_and_the_refused_sheet() {
    let expected = json!({"cmd":"lower_hand_by_id","ticket":ulid_n(5),"hand":"paper","revision":1});
    for kind in ["decision", "question", "step", "notice"] {
        let mut old = paper();
        old["ask"]["kind"] = json!(kind);
        old["by"] = json!(format!("agent:{}", uuid_n(999)));
        let mut p = Page::new(snapshot(vec![old.clone()]), (80, 24));
        // Lowered from its sheet (T-1962): the page's `X` lowers nothing.
        assert!(!offers_x(&p.text()), "{}", p.text());
        p.typed("X");
        p.untouched();
        p.enter();
        assert!(p.text().contains("Lower the hand"), "{kind}: {}", p.text());
        if kind == "question" {
            // Its field a row away, so the sheet opens on its rows.
            assert!(p.text().contains("Reply…"), "{}", p.text());
        }
        // No `X` on its rows or in its footer, and `X` writes nothing.
        for x in ["X dismiss", "X lower", "Lower the hand  X", "Lower the hand X"] {
            assert!(!p.text().contains(x), "{kind}: {x}: {}", p.text());
        }
        p.typed("X");
        p.untouched();
        super::to_lower_row(&mut p.app);
        p.enter();
        assert_eq!(p.writes(), std::slice::from_ref(&expected), "{kind}");
        if kind == "decision" {
            let mut p = Page::new(snapshot(vec![old]), (80, 24));
            *p.refuse.borrow_mut() = Some("asker unavailable".into());
            p.enter();
            p.enter();
            assert!(p.text().contains("asker unavailable"), "{}", p.text());
            assert!(p.text().contains("Lower the hand"), "{}", p.text());
            p.writes.borrow_mut().clear();
            p.typed("X");
            p.untouched();
            super::to_lower_row(&mut p.app);
            p.enter();
            assert_eq!(p.writes(), std::slice::from_ref(&expected));
        }
    }
}

/// The board's client offers Lower on an ask only where this computer
/// holds the ticket (T-1952): the same stranded ask keeps its sheet's Lower
/// on a shared board, and loses it once another of the person's computers
/// runs the ticket, where `X` then sends nothing.
#[test]
fn a_stranded_ask_on_another_computers_ticket_offers_no_lower() {
    let mut old = paper();
    old["by"] = json!(format!("agent:{}", uuid_n(999)));
    let mut p = Page::new(snapshot(vec![old]), (80, 24));
    p.app.team = crate::app::shared_team_fixture();
    p.enter();
    assert!(p.text().contains("Lower the hand"), "{}", p.text());
    p.press(KeyCode::Esc);
    p.app.team.board.as_mut().unwrap().remote_runs = vec![mesimon_core::team::TeamRemoteRun {
        ticket: ulid_n(5).to_string(),
        device: "5a".repeat(16),
        host: "Studio".into(),
        awake: true,
    }];
    p.enter();
    assert!(!p.text().contains("Lower the hand"), "{}", p.text());
    p.typed("X");
    p.untouched();
}

/// A sibling that lists more tickets than it names runs none this client
/// can see: its daemon says the hand's ticket is not this computer's, and
/// the page stops offering a Lower that daemon refuses (T-1952).
#[test]
fn a_stranded_ask_offers_no_lower_on_a_ticket_its_daemon_does_not_hold() {
    let mut old = paper();
    old["by"] = json!(format!("agent:{}", uuid_n(999)));
    let mut p = Page::new(snapshot(vec![old]), (80, 24));
    p.app.team = crate::app::shared_team_fixture();
    // Another ticket's hand held elsewhere says nothing of this one.
    p.app.team.board.as_mut().unwrap().hands_elsewhere = vec![ulid_n(6).to_string()];
    p.enter();
    assert!(p.text().contains("Lower the hand"), "{}", p.text());
    p.press(KeyCode::Esc);
    p.app.team.board.as_mut().unwrap().hands_elsewhere = vec![ulid_n(5).to_string()];
    p.enter();
    assert!(!p.text().contains("Lower the hand"), "{}", p.text());
    p.typed("X");
    p.untouched();
}

/// A hand renewed while its page is open (T-1992) is the latest raise: it
/// moves to the foot of NEEDS YOU, over the sessions, and to the bottom of
/// the transcript, below a hand raised after its first occurrence.
#[test]
fn a_hand_renewed_while_its_page_is_open_moves_to_the_foot_of_needs_you_and_the_transcript() {
    for flushed in [false, true] {
        let after = renewed_board(flushed);
        let mut before = snapshot(vec![paper(), run()]);
        let path =
            after.sessions.iter().find(|s| s.id == uuid_n(51)).unwrap().transcript_path.clone();
        before.sessions.iter_mut().find(|s| s.id == uuid_n(51)).unwrap().transcript_path = path;
        let mut p = Page::new(before, (120, 30));
        let ids = |p: &Page| -> Vec<String> {
            p.app.visit_hands(ulid_n(5)).into_iter().map(|h| h.id).collect()
        };
        assert_eq!(ids(&p), ["paper", "run"], "flushed {flushed}");
        p.refresh(after);
        assert_eq!(ids(&p), ["run", "paper"], "the renewal is the latest: flushed {flushed}");
        // The cursor that was on it goes with it.
        assert_eq!(p.app.selected_hand(ulid_n(5)), Some("paper"), "flushed {flushed}");
        select_first_session(&mut p.app);
        let rows = zone(&p);
        let (run_at, latest) = (row_of(&rows, RUN), row_of(&rows, RENEWED));
        assert!(run_at < latest, "flushed {flushed}: {rows:#?}");
    }
}

#[test]
fn only_the_sender_still_here_can_retry_an_unconfirmed_answer() {
    for size in SIZES {
        for away in [false, true] {
            let mut p = Page::new(snapshot(vec![paper()]), size);
            p.enter();
            p.enter();
            let op = p.writes()[0]["operation"].clone();
            let mut h = recovering("delivery_unknown");
            h["responses"][0] = json!({"operation":op,"text":MATTE,"kind":"answer","revision":1,
                "recipient":{"session":uuid_n(51),"conversation":"cat-51"}});
            let b = snapshot(vec![h]);
            let mut other = Page::new(b.clone(), size);
            other.refresh(b.clone());
            assert!(other.app.failure.is_none());
            if away {
                p.press(KeyCode::Esc);
            }
            p.refresh(b);
            if away {
                assert!(p.app.failure.is_none());
                continue;
            }
            let text = p.text();
            for word in ["Try again", "agy", MATTE, "couldn’t confirm"] {
                assert!(text.contains(word), "{text}");
            }
            p.enter();
            assert_eq!(
                p.writes()[1],
                json!({"cmd":"retry_hand_delivery","ticket":ulid_n(5),"operation":op})
            );
        }
    }
}
