//! The answer sheet (T-1607): a framed sheet hung from a typed ask on the
//! ticket page, over a receded page. Nothing unsent is ever drawn in the
//! conversation: the person's choice, note, question back or written answer
//! lives here until Send, and kept answers live on the client until the
//! person sends that conversation's batch. The daemon composes what the
//! agent receives (`person_hand::compose_answer`); this side sends the
//! person's own words alone.
use super::*;
use mesimon_core::person_hand::{AnswerInput, OpenHand};
use ulid::Ulid;

/// A note is one line of at most this many bytes, the daemon's cap.
pub(crate) const NOTE_MAX: usize = 512;
/// A written answer or a question back, the daemon's cap.
pub(crate) const ANSWER_MAX: usize = 8192;
/// What a step report says, the daemon's exact words.
pub(crate) const DONE_WORDS: &str = "I’ve done it";
/// What a notice's acknowledgement says, the daemon's exact words.
const ACK_WORDS: &str = "Acknowledge";

/// Where the sheet stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// The ask's rows: a decision's choices, a notice's `Got it`, a step's
    /// `I’ve done it`, a legacy hand's two rows, a recovery state's.
    Choose,
    /// A question's answer field (and a held answer's words to edit).
    Write,
    /// The person's question back; Esc returns to where it was opened.
    Clarify(Back),
    /// The answer, not sent yet, with its rows.
    Confirm,
}

/// Where Clarify's Esc returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Back {
    Page,
    Choose,
    Write,
}

/// What a sheet row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    Choose(usize),
    GotIt,
    Done,
    Clarify,
    Send,
    Note,
    Keep,
    Discard,
    Back,
    OpenAsker,
    Lower,
    Resend,
    CancelUndelivered,
    Review,
    Close,
}

/// One selectable row: its words, a quiet word after them (`recommended`,
/// `ask claude a question first`), and the key at its right edge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    pub label: String,
    pub detail: String,
    pub key: String,
    pub act: Act,
    /// A numbered choice: its digit leads it.
    pub digit: Option<usize>,
}

impl Row {
    fn new(label: impl Into<String>, act: Act) -> Self {
        Row { label: label.into(), detail: String::new(), key: String::new(), act, digit: None }
    }
    fn key(mut self, key: &str) -> Self {
        self.key = key.into();
        self
    }
    fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Sheet {
    pub ticket: Ulid,
    pub id: String,
    pub revision: u64,
    pub step: Step,
    pub cursor: usize,
    /// The choices' cursor, kept while the sheet is past them.
    pub choose_cursor: usize,
    pub choice: Option<usize>,
    pub field: EditBuffer,
    pub clarify: EditBuffer,
    pub note: String,
    pub note_edit: Option<EditBuffer>,
    /// Reopened from a kept answer.
    pub kept: bool,
    pub operation: uuid::Uuid,
    /// A resend's first Enter: the second sends.
    pub armed: bool,
    /// The sheet's picked link (`^n ^p`), an index into `sheet_links`.
    pub link: Option<usize>,
}

impl Sheet {
    fn new(ticket: Ulid, h: &OpenHand, step: Step) -> Self {
        Sheet {
            ticket,
            id: h.id.clone(),
            revision: h.revision,
            step,
            cursor: 0,
            choose_cursor: 0,
            choice: None,
            field: EditBuffer::new(ANSWER_MAX),
            clarify: EditBuffer::new(ANSWER_MAX),
            note: String::new(),
            note_edit: None,
            kept: false,
            operation: uuid::Uuid::new_v4(),
            armed: false,
            link: None,
        }
    }

    /// The field the keys type into, if any.
    pub(crate) fn typing(&mut self) -> Option<&mut EditBuffer> {
        if let Some(n) = self.note_edit.as_mut() {
            return Some(n);
        }
        match self.step {
            Step::Write => Some(&mut self.field),
            Step::Clarify(_) => Some(&mut self.clarify),
            _ => None,
        }
    }

    pub(crate) fn is_typing(&self) -> bool {
        self.note_edit.is_some() || matches!(self.step, Step::Write | Step::Clarify(_))
    }
}

/// An answer held on this page until its conversation's batch is sent.
#[derive(Clone, Debug)]
pub(crate) struct Kept {
    pub ticket: Ulid,
    pub by: String,
    pub conversation: String,
    pub answer: AnswerInput,
}

#[derive(Default)]
pub(crate) struct Answers {
    pub sheet: Option<Sheet>,
    pub kept: Vec<Kept>,
    /// The last refusal, said on the sheet (or the footer with none open).
    pub error: String,
    /// A batch whose write failed keeps its operation for the retry.
    pub batch_retry: Option<(Ulid, Vec<AnswerInput>, uuid::Uuid)>,
    /// A sheet closed with Esc: Enter on the same ask reopens it as it was,
    /// its cursor and its unsent words kept.
    pub parked: Option<Sheet>,
}

/// The kind a typed ask's answer goes under, and whether it takes a note.
fn answer_kind(spec_kind: &str) -> (&'static str, bool) {
    match spec_kind {
        "decision" => ("answer", true),
        "step" => ("done", true),
        "notice" => ("acknowledge", false),
        _ => ("answer", false),
    }
}

impl App {
    /// An open hand on the page, typed or not, by id.
    pub(crate) fn open_hand(&self, id: &str) -> Option<&OpenHand> {
        self.board.ticket(self.ticket_page()?)?.open_hands.iter().find(|h| h.id == id)
    }

    /// The word the sheet names an ask's agent by.
    pub(crate) fn asker_word(&self, h: &OpenHand) -> &'static str {
        crate::transcript::asker_of(&self.board, &h.by)
            .word("")
            .filter(|w| !w.is_empty())
            .unwrap_or("the agent")
    }

    /// The selected NEEDS YOU row's typed ask, open.
    pub(crate) fn lit_ask(&self) -> Option<&OpenHand> {
        let t = self.ticket_page()?;
        let id = self.selected_hand(t)?;
        self.open_hand(id).filter(|h| h.ask.is_some())
    }

    /// Whether an open typed ask takes an answer from the person now.
    pub(crate) fn answerable(h: &OpenHand) -> bool {
        h.ask.is_some() && matches!(h.status.as_str(), "open" | "unsafe_input")
    }

    /// The open asks of `h`'s conversation that take an answer, raise order.
    pub(crate) fn answer_group(&self, h: &OpenHand) -> Vec<&OpenHand> {
        let Some(t) = self.ticket_page().and_then(|t| self.board.ticket(t)) else {
            return Vec::new();
        };
        t.open_hands
            .iter()
            .filter(|o| o.by == h.by && o.conversation == h.conversation && Self::answerable(o))
            .collect()
    }

    /// The answer kept for `id`, on this page.
    pub(crate) fn kept_for(&self, id: &str) -> Option<&Kept> {
        let t = self.ticket_page()?;
        self.answers.kept.iter().find(|k| k.ticket == t && k.answer.id == id)
    }

    /// A kept answer whose ask moved on since: a new revision, or no longer
    /// waiting on the person.
    pub(crate) fn kept_changed(&self, k: &Kept) -> bool {
        self.open_hand(&k.answer.id)
            .is_none_or(|h| h.revision != k.answer.revision || !Self::answerable(h))
    }

    /// The kept answers of `h`'s conversation, raise order.
    fn kept_group(&self, h: &OpenHand) -> Vec<Kept> {
        let Some(ticket) = self.ticket_page() else { return Vec::new() };
        let order: Vec<String> = self
            .board
            .ticket(ticket)
            .map(|t| t.open_hands.iter().map(|o| o.id.clone()).collect())
            .unwrap_or_default();
        let mut kept: Vec<Kept> = self
            .answers
            .kept
            .iter()
            .filter(|k| k.ticket == ticket && k.by == h.by && k.conversation == h.conversation)
            .cloned()
            .collect();
        kept.sort_by_key(|k| order.iter().position(|id| *id == k.answer.id).unwrap_or(usize::MAX));
        kept
    }

    /// How many answers are kept on this page, for asks still open.
    pub(crate) fn kept_count(&self) -> usize {
        let Some(t) = self.ticket_page() else { return 0 };
        self.answers
            .kept
            .iter()
            .filter(|k| k.ticket == t && self.open_hand(&k.answer.id).is_some())
            .count()
    }

    /// Lets go of the kept answers whose ask `next` no longer holds open
    /// (withdrawn, lowered, the ticket gone), saying so: nothing kept
    /// stands for an ask that cannot take it.
    pub(crate) fn prune_kept(&mut self, next: &Board) {
        let before = self.answers.kept.len();
        self.answers.kept.retain(|k| {
            next.ticket(k.ticket).is_some_and(|t| t.open_hands.iter().any(|h| h.id == k.answer.id))
        });
        let dropped = before - self.answers.kept.len();
        if dropped > 0 {
            self.answers.batch_retry = None;
            self.status = if dropped == 1 {
                "a kept answer was dropped: its ask closed".into()
            } else {
                format!("{dropped} kept answers were dropped: their asks closed")
            };
        }
    }

    /// The asks of `h`'s conversation still unanswered besides `h`: neither
    /// kept nor `h` itself.
    fn others_left(&self, h: &OpenHand) -> Vec<&OpenHand> {
        self.answer_group(h)
            .into_iter()
            .filter(|o| o.id != h.id && self.kept_for(&o.id).is_none())
            .collect()
    }

    /// The ask the open sheet is about, at its current revision.
    pub(crate) fn sheet_hand(&self) -> Option<(&Sheet, &OpenHand)> {
        let s = self.answers.sheet.as_ref()?;
        if Some(s.ticket) != self.ticket_page() {
            return None;
        }
        Some((s, self.open_hand(&s.id)?))
    }

    /// The links the sheet shows: the ask's target and its supporting page.
    pub(crate) fn sheet_links(h: &OpenHand) -> Vec<String> {
        let Some(spec) = &h.ask else { return Vec::new() };
        spec.url.iter().chain(spec.context_url.iter()).cloned().collect()
    }

    /// The words of the answer the confirm step holds.
    pub(crate) fn sheet_answer_words(s: &Sheet, h: &OpenHand) -> String {
        let Some(spec) = &h.ask else { return String::new() };
        match spec.kind.as_str() {
            "decision" => s.choice.and_then(|i| spec.options.get(i)).cloned().unwrap_or_default(),
            "step" => DONE_WORDS.into(),
            "notice" => ACK_WORDS.into(),
            _ => s.field.as_str().to_string(),
        }
    }

    /// The sheet's selectable rows for its step.
    pub(crate) fn sheet_rows(&self, s: &Sheet, h: &OpenHand) -> Vec<Row> {
        let who = self.asker_word(h);
        let Some(spec) = &h.ask else {
            let mut rows = Vec::new();
            if self.ticket_page().and_then(|t| self.asking_session_row(t, h)).is_some() {
                rows.push(Row::new(format!("Open {who}’s session"), Act::OpenAsker).key("enter"));
            }
            rows.push(Row::new("Lower the hand", Act::Lower).key("X"));
            return rows;
        };
        if s.revision != h.revision {
            return vec![
                Row::new("See the new ask", Act::Review).key("enter"),
                Row::new("Close", Act::Close).key("esc"),
            ];
        }
        match h.status.as_str() {
            "delivery_unknown" => {
                let label = if s.armed { "Resend: enter again sends" } else { "Resend" };
                return vec![
                    Row::new(label, Act::Resend).detail(format!("it may reach {who} twice")),
                    Row::new("Close", Act::Close).key("esc"),
                ];
            }
            "asker_unavailable" => {
                return vec![
                    Row::new("Cancel the undelivered batch", Act::CancelUndelivered),
                    Row::new("Close", Act::Close).key("esc"),
                ]
            }
            "stale" => return vec![Row::new("Close", Act::Close).key("esc")],
            _ => {}
        }
        let clarify = || {
            Row::new("Clarify…", Act::Clarify)
                .detail(format!("ask {who} a question first"))
                .key("c")
        };
        match s.step {
            Step::Choose => {
                let mut rows: Vec<Row> = match spec.kind.as_str() {
                    "decision" => spec
                        .options
                        .iter()
                        .enumerate()
                        .map(|(i, o)| {
                            let mut r = Row::new(o.clone(), Act::Choose(i));
                            r.digit = Some(i + 1);
                            if spec.recommend.as_deref() == Some(o.as_str()) {
                                r.detail = "recommended".into();
                            }
                            r
                        })
                        .collect(),
                    "notice" => vec![Row::new("Got it", Act::GotIt).key("enter")],
                    "step" => vec![Row::new(DONE_WORDS, Act::Done).key("enter")],
                    _ => Vec::new(),
                };
                rows.push(clarify());
                rows
            }
            Step::Confirm => {
                let (_, notes) = answer_kind(&spec.kind);
                let kept = self.kept_group(h);
                let others = self.others_left(h).len();
                let last = !s.kept && others == 0 && kept.iter().any(|k| k.answer.id != h.id);
                let total = kept.iter().filter(|k| k.answer.id != h.id).count() + 1;
                let send = if last && total == 2 {
                    format!("Send both answers to {who}")
                } else if last {
                    format!("Send all {total} answers to {who}")
                } else {
                    format!("Send to {who} now")
                };
                let mut rows = vec![Row::new(send, Act::Send).key("enter")];
                if notes {
                    let label = if spec.kind == "step" {
                        "Add what happened (optional)…".to_string()
                    } else {
                        format!("Add a note for {who} (optional)…")
                    };
                    rows.push(if s.note.is_empty() {
                        Row::new(label, Act::Note).key("n")
                    } else {
                        Row::new(format!("Note: “{}”", s.note), Act::Note).key("n edit")
                    });
                }
                if s.kept {
                    rows.push(Row::new("Discard the kept answer", Act::Discard).key("d"));
                } else if others > 0 {
                    rows.push(Row::new(
                        format!("Keep it and answer {who}’s other ask first ({others} left)"),
                        Act::Keep,
                    ));
                }
                let back = match (s.kept, spec.kind.as_str()) {
                    (true, _) => "Change the choice",
                    (false, "decision") => "Back to the choices",
                    (false, "question") => "Back to your answer",
                    _ => "Back",
                };
                rows.push(Row::new(back, Act::Back).key("esc"));
                rows
            }
            Step::Write | Step::Clarify(_) => Vec::new(),
        }
    }

    /// The footer's `b` (State 1), and the rail's `kept` words.
    pub(crate) fn sheet_ctx(&self, c: &mut Ctx) {
        c.answers_kept = self.kept_count().min(9) as u8;
        let Some((s, h)) = self.sheet_hand() else { return };
        let Some(spec) = &h.ask else { return };
        let stale = s.revision != h.revision || !Self::answerable(h);
        c.answer_choices = if s.step == Step::Choose && spec.kind == "decision" && !stale {
            spec.options.len().min(9) as u8
        } else {
            0
        };
        c.answer_confirm = s.step == Step::Confirm && !stale;
        c.answer_notes = c.answer_confirm && matches!(spec.kind.as_str(), "decision" | "step");
        c.answer_kept = s.kept && c.answer_confirm;
        c.answer_clarifiable = Self::answerable(h) && !stale;
        c.answer_writing = s.step == Step::Write;
        // A link picked on the sheet holds the pick's keys (`Scope::Link`).
        if s.link.is_some() {
            c.link_picked = true;
        }
    }

    /// The sheet's scope while it is open on this page.
    pub(crate) fn sheet_scope(&self) -> Option<Scope> {
        let (s, _) = self.sheet_hand()?;
        Some(if s.note_edit.is_some() {
            Scope::AnswerNote
        } else if s.is_typing() {
            Scope::Clarify
        } else {
            Scope::Answer
        })
    }

    /// Opens the sheet on `h` at the step Enter finds.
    fn open_sheet(&mut self, h: &OpenHand) {
        let Some(ticket) = self.ticket_page() else { return };
        self.answers.error.clear();
        if self.page_link.borrow().is_some() {
            self.let_go_link();
        }
        let Some(spec) = &h.ask else {
            self.answers.sheet = Some(Sheet::new(ticket, h, Step::Choose));
            return;
        };
        // A kept answer reopens on its confirm step, as kept.
        if let Some(k) = self.kept_for(&h.id).cloned() {
            if !self.kept_changed(&k) {
                let mut s = Sheet::new(ticket, h, Step::Confirm);
                s.kept = true;
                s.choice = spec.options.iter().position(|o| *o == k.answer.text);
                s.choose_cursor = s.choice.unwrap_or(0);
                if spec.kind == "question" {
                    s.field = EditBuffer::from_text(k.answer.text.clone(), ANSWER_MAX);
                }
                s.note = k.answer.note.clone().unwrap_or_default();
                self.answers.sheet = Some(s);
                return;
            }
            self.answers.kept.retain(|o| !(o.ticket == ticket && o.answer.id == h.id));
        }
        let step = if matches!(h.status.as_str(), "unsafe_input")
            || (spec.kind == "question" && h.status == "open")
        {
            Step::Write
        } else {
            Step::Choose
        };
        let mut s = Sheet::new(ticket, h, step);
        if h.status == "unsafe_input" {
            if let Some(r) = h.responses.last() {
                s.field = EditBuffer::from_text(String::new(), ANSWER_MAX);
                s.field.paste_lines(&r.text);
            }
        }
        // The cursor starts on the first choice, whatever is recommended:
        // the recommendation is a word beside it, not a default.
        self.answers.sheet = Some(s);
    }

    /// The rail row of the session that raised `h`, if the rail holds it.
    pub(crate) fn asking_session_row(&self, ticket: Ulid, h: &OpenHand) -> Option<usize> {
        let sid = h.by.strip_prefix("agent:")?.parse::<uuid::Uuid>().ok()?;
        self.rail_rows(ticket)
            .iter()
            .position(|row| matches!(row, RailRow::Session(s) if s.id == sid))
    }

    /// Moves the rail's cursor to `id`'s NEEDS YOU row.
    pub(crate) fn focus_answer(&mut self, id: &str) {
        let Some(ticket) = self.ticket_page() else { return };
        let hands = self.visit_hands(ticket);
        if let Some(at) = self
            .rail_rows(ticket)
            .iter()
            .position(|r| matches!(r, RailRow::Hand(i) if hands[*i].id == id))
        {
            self.screen = Screen::Ticket { ticket, rail_idx: at };
            self.hand_left.borrow_mut().take();
            self.hand_reveal.set(true);
            self.hand_restore.set(None);
            self.ctx_dirty();
        }
    }

    /// The next open ask after `id` that waits on the person, raise order,
    /// wrapping; none when no other one waits.
    fn next_open_ask(&self, id: &str) -> Option<String> {
        let ticket = self.ticket_page()?;
        let hands = self.visit_hands(ticket);
        let at = hands.iter().position(|h| h.id == id).unwrap_or(0);
        (1..hands.len())
            .map(|k| &hands[(at + k) % hands.len()])
            .find(|v| self.open_hand(&v.id).is_some_and(|h| h.needs_person() && h.id != id))
            .map(|v| v.id.clone())
    }

    fn answer_write(&mut self, cmd: Command) -> bool {
        match self.req(cmd) {
            Response::Err { message } => {
                self.answers.error = message;
                false
            }
            _ => {
                self.answers.error.clear();
                true
            }
        }
    }

    /// The answer the confirm step would send, note included.
    fn confirm_answer(&self, s: &Sheet, h: &OpenHand) -> Option<AnswerInput> {
        let spec = h.ask.as_ref()?;
        let text = Self::sheet_answer_words(s, h);
        if text.trim().is_empty() {
            return None;
        }
        let (kind, notes) = answer_kind(&spec.kind);
        let note = Some(s.note.trim().to_string()).filter(|n| notes && !n.is_empty());
        Some(AnswerInput { id: h.id.clone(), revision: h.revision, kind: kind.into(), text, note })
    }

    /// Sends `answers` as one operation; on success the sheet closes, the
    /// kept answers among them go, and the cursor moves to the next ask.
    fn send_answers(&mut self, ticket: Ulid, operation: uuid::Uuid, answers: Vec<AnswerInput>) {
        let first = answers.first().map(|a| a.id.clone()).unwrap_or_default();
        let ids: Vec<String> = answers.iter().map(|a| a.id.clone()).collect();
        if self.answer_write(Command::SendHandAnswers { ticket, operation, answers }) {
            self.answers.batch_retry = None;
            self.answers.kept.retain(|k| !(k.ticket == ticket && ids.contains(&k.answer.id)));
            self.answers.sheet = None;
            if let Some(next) = self.next_open_ask(&first).filter(|n| !ids.contains(n)) {
                self.focus_answer(&next);
            }
        }
    }

    /// `b` on the page: the kept answers of the selected ask's conversation
    /// (or of the only conversation holding any), as one batch.
    fn send_kept(&mut self) {
        let Some(ticket) = self.ticket_page() else { return };
        let anchor = self
            .lit_ask()
            .filter(|h| {
                self.answers.kept.iter().any(|k| k.by == h.by && k.conversation == h.conversation)
            })
            .cloned()
            .or_else(|| {
                self.answers
                    .kept
                    .iter()
                    .filter(|k| k.ticket == ticket)
                    .find_map(|k| self.open_hand(&k.answer.id))
                    .cloned()
            });
        let Some(h) = anchor else { return };
        let group = self.kept_group(&h);
        if group.is_empty() {
            return;
        }
        if let Some(changed) = group.iter().find(|k| self.kept_changed(k)) {
            let words = self
                .open_hand(&changed.answer.id)
                .map_or(changed.answer.id.clone(), |h| h.reason.clone());
            self.answers.error = format!("“{words}” changed. Review the kept answer.");
            self.status = self.answers.error.clone();
            return;
        }
        let answers: Vec<AnswerInput> = group.into_iter().map(|k| k.answer).collect();
        let operation = self
            .answers
            .batch_retry
            .as_ref()
            .filter(|(t, held, _)| *t == ticket && *held == answers)
            .map_or_else(uuid::Uuid::new_v4, |(_, _, op)| *op);
        self.answers.batch_retry = Some((ticket, answers.clone(), operation));
        self.send_answers(ticket, operation, answers);
        if !self.answers.error.is_empty() {
            self.status = self.answers.error.clone();
        }
    }

    /// Acts on one sheet row.
    fn act_row(&mut self, act: Act) -> Result<()> {
        let Some((s, h)) = self.sheet_hand().map(|(s, h)| (s.clone(), h.clone())) else {
            self.answers.sheet = None;
            return Ok(());
        };
        let ticket = s.ticket;
        match act {
            Act::Choose(i) => {
                if let Some(sh) = self.answers.sheet.as_mut() {
                    sh.choice = Some(i);
                    sh.choose_cursor = i;
                    sh.step = Step::Confirm;
                    sh.cursor = 0;
                }
            }
            Act::Done => {
                if let Some(sh) = self.answers.sheet.as_mut() {
                    sh.choose_cursor = sh.cursor;
                    sh.step = Step::Confirm;
                    sh.cursor = 0;
                }
            }
            Act::GotIt => {
                let answer = AnswerInput {
                    id: h.id.clone(),
                    revision: h.revision,
                    kind: "acknowledge".into(),
                    text: ACK_WORDS.into(),
                    note: None,
                };
                self.send_answers(ticket, s.operation, vec![answer]);
            }
            Act::Clarify => self.open_clarify(match s.step {
                Step::Write => Back::Write,
                _ => Back::Choose,
            }),
            Act::Note => {
                if let Some(sh) = self.answers.sheet.as_mut() {
                    sh.note_edit = Some(EditBuffer::from_text(sh.note.clone(), NOTE_MAX));
                }
            }
            Act::Send => {
                let Some(mine) = self.confirm_answer(&s, &h) else { return Ok(()) };
                let mut answers: Vec<AnswerInput> = self
                    .kept_group(&h)
                    .into_iter()
                    .filter(|k| k.answer.id != h.id)
                    .map(|k| k.answer)
                    .collect();
                let last = !s.kept && self.others_left(&h).is_empty() && !answers.is_empty();
                if last {
                    if let Some(changed) = self
                        .kept_group(&h)
                        .iter()
                        .find(|k| k.answer.id != h.id && self.kept_changed(k))
                    {
                        let words = self
                            .open_hand(&changed.answer.id)
                            .map_or(changed.answer.id.clone(), |o| o.reason.clone());
                        self.answers.error = format!("“{words}” changed. Review the kept answer.");
                        return Ok(());
                    }
                    answers.push(mine);
                    let order: Vec<String> = self
                        .board
                        .ticket(ticket)
                        .map(|t| t.open_hands.iter().map(|o| o.id.clone()).collect())
                        .unwrap_or_default();
                    answers.sort_by_key(|a| order.iter().position(|id| *id == a.id));
                } else {
                    answers = vec![mine];
                }
                self.send_answers(ticket, s.operation, answers);
            }
            Act::Keep => {
                let Some(mine) = self.confirm_answer(&s, &h) else { return Ok(()) };
                self.answers.kept.retain(|k| !(k.ticket == ticket && k.answer.id == h.id));
                self.answers.kept.push(Kept {
                    ticket,
                    by: h.by.clone(),
                    conversation: h.conversation.clone(),
                    answer: mine,
                });
                self.answers.sheet = None;
                // On to the agent's next open ask, the sheet open on it.
                if let Some(next) = self.others_left(&h).first().map(|o| (*o).clone()) {
                    self.focus_answer(&next.id);
                    self.open_sheet(&next);
                }
            }
            Act::Discard => {
                self.answers.kept.retain(|k| !(k.ticket == ticket && k.answer.id == h.id));
                self.answers.batch_retry = None;
                self.answers.sheet = None;
            }
            Act::Back => self.sheet_back(),
            Act::Close => self.answers.sheet = None,
            Act::Review => {
                let kept_note = s.note.clone();
                let words = s.clarify.as_str().to_string();
                self.open_sheet(&h);
                if let Some(sh) = self.answers.sheet.as_mut() {
                    sh.note = kept_note;
                    if !words.is_empty() {
                        sh.clarify = EditBuffer::from_text(String::new(), ANSWER_MAX);
                        sh.clarify.paste_lines(&words);
                    }
                }
            }
            Act::OpenAsker => {
                if let Some(at) = self.asking_session_row(ticket, &h) {
                    self.answers.sheet = None;
                    self.screen = Screen::Ticket { ticket, rail_idx: at };
                    self.ctx_dirty();
                }
            }
            Act::Lower => {
                self.answers.sheet = None;
                self.acknowledge(background::Ack::Hand(ticket, h.id.clone()))?;
            }
            Act::Resend => {
                if !s.armed {
                    if let Some(sh) = self.answers.sheet.as_mut() {
                        sh.armed = true;
                    }
                    return Ok(());
                }
                let Some(r) = h.responses.last() else { return Ok(()) };
                if self.answer_write(Command::ResendHandAnswers {
                    ticket,
                    operation: s.operation,
                    previous_operation: r.operation,
                    accept_duplicate: true,
                }) {
                    self.answers.sheet = None;
                }
            }
            Act::CancelUndelivered => {
                let Some(r) = h.responses.last() else { return Ok(()) };
                if self.answer_write(Command::CancelUndeliveredHandAnswers {
                    ticket,
                    operation: r.operation,
                }) {
                    self.answers.sheet = None;
                }
            }
        }
        self.ctx_dirty();
        Ok(())
    }

    /// Opens Clarify over the sheet (or straight from the page), its words
    /// kept from an earlier visit.
    fn open_clarify(&mut self, back: Back) {
        if back == Back::Page {
            let Some(h) = self.lit_ask().cloned() else { return };
            if !Self::answerable(&h) {
                return;
            }
            let keep = self
                .answers
                .sheet
                .take()
                .filter(|s| s.id == h.id && s.revision == h.revision)
                .map(|s| s.clarify);
            self.open_sheet(&h);
            if let Some(sh) = self.answers.sheet.as_mut() {
                if let Some(words) = keep {
                    sh.clarify = words;
                }
                sh.step = Step::Clarify(Back::Page);
            }
            return;
        }
        if let Some(sh) = self.answers.sheet.as_mut() {
            if sh.step == Step::Choose {
                sh.choose_cursor = sh.cursor;
            }
            sh.step = Step::Clarify(back);
        }
    }

    /// Esc on the sheet: one step back, the cursor where it was.
    fn sheet_back(&mut self) {
        self.answers.error.clear();
        let question = self
            .answers
            .sheet
            .as_ref()
            .and_then(|sh| self.open_hand(&sh.id))
            .and_then(|h| h.ask.as_ref())
            .is_some_and(|a| a.kind == "question");
        let Some(sh) = self.answers.sheet.as_mut() else { return };
        if sh.note_edit.take().is_some() {
            return;
        }
        match sh.step {
            Step::Confirm if question => {
                sh.step = Step::Write;
                sh.kept = false;
            }
            Step::Confirm => {
                sh.step = Step::Choose;
                sh.cursor = sh.choose_cursor;
                sh.kept = false;
            }
            Step::Clarify(Back::Choose) => {
                sh.step = Step::Choose;
                sh.cursor = sh.choose_cursor;
            }
            Step::Clarify(Back::Write) => sh.step = Step::Write,
            // Back to the page: the sheet closes, its words kept for the
            // same ask's next Enter or `c`.
            Step::Clarify(Back::Page) | Step::Choose | Step::Write => {
                if matches!(sh.step, Step::Clarify(_)) {
                    sh.step = if question { Step::Write } else { Step::Choose };
                }
                let keep = sh.clone();
                self.answers.sheet = None;
                self.answers.parked = Some(keep);
            }
        }
    }

    /// Whether the keys go into one of the sheet's fields.
    pub(crate) fn sheet_typing(&self) -> bool {
        self.sheet_hand().is_some_and(|(s, _)| s.is_typing())
    }

    /// A paste into the sheet's field, if one is open: a note keeps one
    /// line, the others their lines.
    pub(crate) fn sheet_paste(&mut self, text: &str) -> bool {
        if !self.sheet_typing() {
            return false;
        }
        let Some(sh) = self.answers.sheet.as_mut() else { return false };
        let note = sh.note_edit.is_some();
        if let Some(buf) = sh.typing() {
            if note {
                buf.paste(text);
            } else {
                buf.paste_lines(text);
            }
        }
        true
    }

    /// The ticket page's answer keys, before the page's own: the sheet's
    /// while it is open, and Enter, `c` and `b` on a lit ask. `Ok(false)`
    /// lets the key through.
    pub(crate) fn answer_key(&mut self, code: KeyCode, mods: KeyModifiers) -> Result<bool> {
        if !matches!(self.mode, Mode::Normal) || self.help {
            return Ok(false);
        }
        let Some(ticket) = self.ticket_page() else {
            self.answers.sheet = None;
            return Ok(false);
        };
        if self.answers.sheet.as_ref().is_some_and(|s| s.ticket != ticket) {
            self.answers.sheet = None;
        }
        if self.answers.sheet.is_some() {
            if self.sheet_hand().is_none() {
                // The ask is gone (withdrawn, lowered): nothing to answer.
                self.answers.sheet = None;
                return Ok(true);
            }
            return self.sheet_key(code, mods).map(|()| true);
        }
        // `b` sends what was kept wherever the footer offers it: any row of
        // the page, the conversation scrolled or not.
        if code == KeyCode::Char('b')
            && mods.is_empty()
            && self.kept_count() > 0
            && self.scope() == Scope::Ticket
        {
            self.send_kept();
            self.ctx_dirty();
            return Ok(true);
        }
        let Some(id) = self.selected_hand(ticket).map(str::to_string) else { return Ok(false) };
        let Some(h) = self.open_hand(&id).cloned() else { return Ok(false) };
        let plain = mods.is_empty();
        match code {
            KeyCode::Enter if plain => {
                if h.ask.is_some() && !(Self::answerable(&h) || self.recovery(&h)) {
                    return Ok(true);
                }
                if h.ask.is_none() && !self.hand_visible(ticket) {
                    return Ok(false);
                }
                let parked = self.answers.parked.take().filter(|p| {
                    p.ticket == ticket
                        && p.id == h.id
                        && p.revision == h.revision
                        && h.ask.is_some()
                });
                match parked {
                    Some(p) if self.kept_for(&h.id).is_none() => {
                        self.answers.sheet = Some(p);
                    }
                    _ => self.open_sheet(&h),
                }
                self.ctx_dirty();
                Ok(true)
            }
            KeyCode::Char('c') if plain && h.ask.is_some() => {
                if Self::answerable(&h) {
                    let parked = self.answers.parked.take();
                    self.answers.sheet = parked
                        .filter(|p| p.ticket == ticket && p.id == h.id && p.revision == h.revision);
                    self.open_clarify(Back::Page);
                    self.ctx_dirty();
                }
                Ok(true)
            }
            // A typed ask is answered, never lowered from here.
            KeyCode::Char('X') if h.ask.is_some() => Ok(true),
            _ => Ok(false),
        }
    }

    /// An ask in a state the sheet recovers: delivery unknown, its asker
    /// gone, its target stale.
    fn recovery(&self, h: &OpenHand) -> bool {
        matches!(h.status.as_str(), "delivery_unknown" | "asker_unavailable" | "stale")
    }

    fn sheet_key(&mut self, code: KeyCode, mods: KeyModifiers) -> Result<()> {
        let Some((s, h)) = self.sheet_hand().map(|(s, h)| (s.clone(), h.clone())) else {
            return Ok(());
        };
        // The note field: one line.
        if s.note_edit.is_some() {
            let sh = self.answers.sheet.as_mut().unwrap();
            let buf = sh.note_edit.as_mut().unwrap();
            match (code, mods) {
                (KeyCode::Esc, _) | (KeyCode::Char(']' | '5'), KeyModifiers::CONTROL) => {
                    sh.note_edit = None
                }
                (KeyCode::Enter, _) => {
                    sh.note = crate::text::one_line(buf.as_str()).trim().to_string();
                    sh.note_edit = None;
                    sh.cursor = 0;
                    // A kept answer's note is the kept answer's: the batch
                    // sends what the sheet shows.
                    if sh.kept {
                        let (ticket, id) = (sh.ticket, sh.id.clone());
                        let note = Some(sh.note.clone()).filter(|n| !n.is_empty());
                        for k in &mut self.answers.kept {
                            if k.ticket == ticket && k.answer.id == id {
                                k.answer.note = note.clone();
                            }
                        }
                        self.answers.batch_retry = None;
                    }
                }
                (KeyCode::Char('u'), KeyModifiers::CONTROL) => buf.kill_to_start(),
                (KeyCode::Char('w'), KeyModifiers::CONTROL) => buf.delete_word_back(),
                (KeyCode::Char(c), m)
                    if !m.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    buf.insert(c)
                }
                (KeyCode::Backspace, _) => buf.backspace(),
                (KeyCode::Delete, _) => buf.delete(),
                (KeyCode::Left, _) => buf.left(),
                (KeyCode::Right, _) => buf.right(),
                (KeyCode::Home, _) => buf.home(),
                (KeyCode::End, _) => buf.end(),
                _ => {}
            }
            self.ctx_dirty();
            return Ok(());
        }
        // The text steps: the person's words alone.
        if s.is_typing() {
            let esc = matches!(code, KeyCode::Esc)
                || (mods == KeyModifiers::CONTROL && matches!(code, KeyCode::Char(']' | '5')));
            if esc {
                self.sheet_back();
                self.ctx_dirty();
                return Ok(());
            }
            let sh = self.answers.sheet.as_mut().unwrap();
            let buf = sh.typing().unwrap();
            match (code, mods) {
                (KeyCode::Enter, KeyModifiers::SHIFT) => buf.newline(),
                (KeyCode::Enter, m) if m.is_empty() => {
                    if buf.as_str().trim().is_empty() {
                        return Ok(());
                    }
                    match s.step {
                        Step::Write => {
                            sh.step = Step::Confirm;
                            sh.cursor = 0;
                        }
                        Step::Clarify(_) => {
                            let answer = AnswerInput {
                                id: h.id.clone(),
                                revision: h.revision,
                                kind: "clarify".into(),
                                text: buf.as_str().trim_end().to_string(),
                                note: None,
                            };
                            self.send_answers(s.ticket, s.operation, vec![answer]);
                            // A question back keeps the cursor on its ask.
                            self.focus_answer(&h.id);
                        }
                        _ => {}
                    }
                }
                (KeyCode::Char('u'), KeyModifiers::CONTROL) => buf.kill_to_start(),
                (KeyCode::Char('w'), KeyModifiers::CONTROL) => buf.delete_word_back(),
                (KeyCode::Char(c), m)
                    if !m.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    buf.insert(c)
                }
                (KeyCode::Backspace, _) => buf.backspace(),
                (KeyCode::Delete, _) => buf.delete(),
                (KeyCode::Left, _) => buf.left(),
                (KeyCode::Right, _) => buf.right(),
                (KeyCode::Up, _) => {
                    buf.up();
                }
                (KeyCode::Down, _) => {
                    buf.down();
                }
                (KeyCode::Home, _) => buf.home(),
                (KeyCode::End, _) => buf.end(),
                _ => {}
            }
            self.ctx_dirty();
            return Ok(());
        }
        // The list steps.
        let rows = self.sheet_rows(&s, &h);
        let n = rows.len().max(1);
        let links = Self::sheet_links(&h);
        let plain = mods.is_empty() || mods == KeyModifiers::SHIFT;
        match code {
            KeyCode::Char('n' | 'p') if mods == KeyModifiers::CONTROL && !links.is_empty() => {
                let sh = self.answers.sheet.as_mut().unwrap();
                let up = code == KeyCode::Char('p');
                sh.link = walk_stop(sh.link, links.len(), up);
            }
            // The picked link's `c` copies it, as a pick's does anywhere.
            KeyCode::Char('c') if mods.is_empty() && s.link.is_some() => {
                if let Some(url) = s.link.and_then(|i| links.get(i)) {
                    self.status = crate::clipboard::copy_status("link", url);
                }
            }
            KeyCode::Enter if s.link.is_some() && mods.is_empty() => {
                if let Some(url) = s.link.and_then(|i| links.get(i)) {
                    self.open_outside(url.clone());
                }
                if let Some(sh) = self.answers.sheet.as_mut() {
                    sh.link = None;
                }
            }
            KeyCode::Esc => {
                if s.link.is_some() {
                    self.answers.sheet.as_mut().unwrap().link = None;
                } else {
                    self.sheet_back();
                }
            }
            KeyCode::Char(']' | '5') if mods == KeyModifiers::CONTROL => self.sheet_back(),
            KeyCode::Down | KeyCode::Char('j') if plain => {
                let sh = self.answers.sheet.as_mut().unwrap();
                sh.cursor = (sh.cursor + 1).min(n - 1);
                sh.armed = false;
            }
            KeyCode::Up | KeyCode::Char('k') if plain => {
                let sh = self.answers.sheet.as_mut().unwrap();
                sh.cursor = sh.cursor.saturating_sub(1);
                sh.armed = false;
            }
            KeyCode::Enter if mods.is_empty() => {
                if let Some(row) = rows.get(s.cursor.min(n - 1)) {
                    self.act_row(row.act.clone())?;
                }
            }
            KeyCode::Char(d @ '1'..='9') if plain && s.step == Step::Choose => {
                let i = d as usize - '1' as usize;
                if let Some(row) = rows.iter().find(|r| r.digit == Some(i + 1)) {
                    self.act_row(row.act.clone())?;
                }
            }
            KeyCode::Char('c') if plain && s.step == Step::Choose => {
                if rows.iter().any(|r| r.act == Act::Clarify) {
                    self.act_row(Act::Clarify)?;
                }
            }
            KeyCode::Char('n') if plain && s.step == Step::Confirm => {
                if rows.iter().any(|r| r.act == Act::Note) {
                    if let Some(at) = rows.iter().position(|r| r.act == Act::Note) {
                        self.answers.sheet.as_mut().unwrap().cursor = at;
                    }
                    self.act_row(Act::Note)?;
                }
            }
            KeyCode::Char('d') if plain && s.kept && s.step == Step::Confirm => {
                self.act_row(Act::Discard)?;
            }
            KeyCode::Char('X') if h.ask.is_none() => self.act_row(Act::Lower)?,
            _ => {}
        }
        self.ctx_dirty();
        Ok(())
    }

    /// The asks the page's `→ latest ask` rows lead to, in the order the
    /// last frame showed them.
    pub(crate) fn visible_latest(&self) -> Vec<String> {
        self.page_visible(false, |on| {
            on.filter_map(|(_, l)| match &l.link.target {
                LinkTarget::Ask(id) => Some(id.clone()),
                _ => None,
            })
            .collect()
        })
        .unwrap_or_default()
    }

    /// A click on a `→ latest ask` row: the rail's cursor goes to that ask.
    pub(crate) fn point_latest(&mut self, i: usize) -> Result<bool> {
        let Some(id) = self.visible_latest().get(i).cloned() else { return Ok(false) };
        self.person(|app| {
            app.let_go_link();
            app.focus_answer(&id);
            Ok(())
        })
    }

    /// A click on a sheet row: the cursor goes there and the row acts.
    pub(crate) fn point_answer(&mut self, row: usize) -> Result<bool> {
        let Some((s, h)) = self.sheet_hand().map(|(s, h)| (s.clone(), h.clone())) else {
            return Ok(false);
        };
        let rows = self.sheet_rows(&s, &h);
        let Some(r) = rows.get(row).cloned() else { return Ok(false) };
        self.person(|app| {
            if let Some(sh) = app.answers.sheet.as_mut() {
                sh.cursor = row;
            }
            app.act_row(r.act)
        })
    }
}
