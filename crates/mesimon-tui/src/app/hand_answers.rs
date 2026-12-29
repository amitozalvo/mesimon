//! Answering a hand in place (T-1607, T-1633). Enter unfolds the selected
//! hand under its own bar on the ticket page: an ask's choices or its
//! field, then a foot row holding the note and the question back. Every
//! answer sends at once. Nothing unsent is drawn as a message: the person's
//! words live in the open hand's fields until they are sent, and the daemon
//! composes what the agent receives (`person_hand::compose_answer`).
use super::hand_texts::has_detail;
use super::*;
use crate::image_paste::{self, DraftImage, Landing};
use mesimon_core::person_hand::{rule, AnswerInput, HandStatus, OpenHand};
use ulid::Ulid;

/// A note is one line of at most this many bytes, the daemon's cap.
pub(crate) const NOTE_MAX: usize = mesimon_core::person_hand::ANSWER_NOTE_MAX_BYTES;
/// A written answer or a question back, the daemon's cap.
pub(crate) const ANSWER_MAX: usize = 8192;
/// What a step report says, the daemon's exact words.
pub(crate) const DONE_WORDS: &str = "I’ve done it";
/// What a notice's acknowledgement says, the daemon's exact words.
const ACK_WORDS: &str = "Acknowledge";
/// A send that follows the open within this long on a terminal that
/// reports no key repeats is a held key's, and is dropped (T-1633).
pub(crate) const SEND_HOLD_MS: u64 = 300;

/// What the footer says when an open hand that was not on screen folds
/// under a key or a paste (T-1884).
pub(crate) const UNDRAWN_FOLDED: &str = "the hand closed and kept its draft";

/// Where the open hand stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// The hand's rows: a decision's choices, a notice's `Got it`, a step's
    /// `I’ve done it`, a hand of words alone's `Lower the hand`, a recovery
    /// state's.
    Choose,
    /// A question's answer field (and a held answer's words to edit).
    Write,
    /// The person's question back; Esc returns to where it was opened.
    Clarify(Back),
}

/// Where Clarify's Esc returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Back {
    /// The page: the hand folds.
    Page,
    Choose,
    Write,
}

/// What a row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    Choose(usize),
    GotIt,
    Reply,
    Done,
    Lower,
    Resend,
    CancelUndelivered,
    Review,
    Close,
    /// The question back (T-1633): its own row, a gap above it.
    Clarify,
}

/// One selectable row: its words, a quiet word after them (`recommended`),
/// and the key at its right edge.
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

#[derive(Clone, Debug, Default)]
struct HandPictures {
    field: Vec<DraftImage>,
    clarify: Vec<DraftImage>,
    note: Vec<DraftImage>,
    editing: Vec<DraftImage>,
}

#[derive(Clone, Debug)]
pub(crate) struct Sheet {
    pub ticket: Ulid,
    pub id: String,
    pub revision: u64,
    pub step: Step,
    pub cursor: usize,
    pub field: EditBuffer,
    pub clarify: EditBuffer,
    pub note: String,
    /// The option the note belongs to, by its words (T-1633): it is drawn
    /// beside that option and goes with it alone, and stays with the same
    /// words across a revision that reorders them. Words no option of the
    /// current revision has leave the note with none, for the next `n`.
    pub note_on: Option<String>,
    pub note_edit: Option<EditBuffer>,
    pictures: HandPictures,
    pub operation: uuid::Uuid,
    /// A resend's first Enter: the second sends.
    pub armed: bool,
    /// The picked link (`^n ^p`), an index into `sheet_links`.
    pub link: Option<usize>,
    /// The hand as last seen open: what a hand closed under the person's
    /// words is drawn from.
    pub seen: OpenHand,
    /// The hand closed while the person had words in it (T-1633): the words
    /// stay, to copy, and nothing can be sent.
    pub closed: Option<String>,
    /// When the hand unfolded, on the app's clock: the held-key guard.
    pub opened_ms: u64,
    /// The key that opened it (None for a click): only its repeat is held
    /// (T-1884, T-1862).
    pub opened_by: Option<KeyCode>,
    /// An answered hand opened to read its detail (T-1884): `closed` too,
    /// so nothing in it sends, and it draws no answer rows.
    pub read: bool,
    /// A crown's setup proposal, once its body is read (T-1573 S3): its
    /// groups, skips and plan. The cursor walks its items.
    pub change: Option<super::change_sheet::ChangeSheet>,
    /// Alone on the whole screen (T-1931, `tab`): the hand open in place,
    /// which `tab` or `esc` returns to.
    pub full: bool,
}

impl Sheet {
    fn new(ticket: Ulid, h: &OpenHand, step: Step, now: u64) -> Self {
        Sheet {
            ticket,
            id: h.id.clone(),
            revision: h.revision,
            step,
            cursor: 0,
            field: EditBuffer::new(ANSWER_MAX),
            clarify: EditBuffer::new(ANSWER_MAX),
            note: String::new(),
            note_on: None,
            note_edit: None,
            pictures: HandPictures::default(),
            operation: uuid::Uuid::new_v4(),
            armed: false,
            link: None,
            seen: h.clone(),
            closed: None,
            opened_ms: now,
            opened_by: None,
            read: false,
            change: None,
            full: false,
        }
    }

    /// The field the keys type into, if any.
    pub(crate) fn typing(&mut self) -> Option<&mut EditBuffer> {
        self.picture_field().map(|(field, _)| field)
    }

    pub(super) fn picture_field(&mut self) -> Option<(&mut EditBuffer, &mut Vec<DraftImage>)> {
        if let Some(n) = &mut self.note_edit {
            return Some((n, &mut self.pictures.editing));
        }
        match self.step {
            Step::Write => Some((&mut self.field, &mut self.pictures.field)),
            Step::Clarify(_) => Some((&mut self.clarify, &mut self.pictures.clarify)),
            Step::Choose => None,
        }
    }

    /// The row under the cursor, the last one past the end.
    pub(crate) fn cursor_row<'a>(&self, rows: &'a [Row]) -> Option<&'a Row> {
        rows.get(self.cursor.min(rows.len().saturating_sub(1)))
    }

    pub(crate) fn is_typing(&self) -> bool {
        self.closed.is_none()
            && (self.note_edit.is_some() || matches!(self.step, Step::Write | Step::Clarify(_)))
    }

    /// The person's words in it: the note, the written answer, the question
    /// back.
    pub(crate) fn words(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.field.as_str().trim().is_empty() {
            out.push(self.field.as_str().trim_end().to_string());
        }
        if !self.clarify.as_str().trim().is_empty() {
            out.push(self.clarify.as_str().trim_end().to_string());
        }
        if !self.note.trim().is_empty() {
            out.push(self.note.trim().to_string());
        }
        out
    }
}

/// One drawn line of the open hand's rows: its row (for the pointer) and,
/// on the foot row, where its `ask … first` stands (cells from the bar).
#[derive(Clone, Debug, Default)]
pub(crate) struct DrawnLine {
    pub row: Option<usize>,
    pub clarify: Option<(u16, u16)>,
    /// A detail row (T-1884): drawn with no bar, and what a drag copies.
    pub bare: bool,
    pub copy: Option<super::hand_open::CopyRow>,
}

/// The open hand's rows as the frame's splice laid them (T-1633).
#[derive(Clone, Debug, Default)]
pub(crate) struct Drawn {
    pub lines: Vec<DrawnLine>,
    /// The field's caret: its line among `lines`, and its cell from the bar.
    pub caret: Option<(usize, u16)>,
}

/// Where the frame's splice put the open hand's rows in the document drawn
/// under pager `key`: the head's row, the lit run's length from it, the
/// row the inserted lines start at, and how many it removed and inserted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Spliced {
    pub key: u64,
    pub head: usize,
    pub run: usize,
    pub at: usize,
    pub removed: usize,
    pub inserted: usize,
}

impl Spliced {
    /// The rows of the document laid out that the open hand's run stands
    /// in the place of, its head included.
    pub(crate) fn cut(&self) -> std::ops::Range<usize> {
        self.head..self.at + self.removed
    }
}

#[derive(Default)]
pub(crate) struct Answers {
    // A snapshot is shared by every client. Only the sender owns a dialog.
    deliveries: Vec<(Ulid, uuid::Uuid, Screen, u64)>,
    /// The hand open on the page.
    pub sheet: Option<Sheet>,
    /// Hands folded with Esc, one per hand: Enter on the same hand opens it
    /// again at its first step, its unsent words kept (T-1633).
    pub drafts: Vec<Sheet>,
    /// The last refusal, said in the open hand (or the footer with none).
    pub error: String,
    /// The rows the page last gave the open hand's document: a lit run
    /// taller than it keeps its head and windows the rest (T-1633).
    pub room: std::cell::Cell<usize>,
    /// How the last frame wrapped the written answer, for `↑` and `↓`.
    pub wrap: std::cell::Cell<crate::text::Wrap>,
    /// This frame's splice of the open hand into its document.
    pub spliced: std::cell::Cell<Option<Spliced>>,
    /// The hand whose sheet this frame's splice drew (T-1884).
    pub spliced_id: std::cell::RefCell<Option<String>>,
    /// The sheet open when the last frame was drawn, by id and opening, and
    /// whether that frame put its rows on screen: a sheet not drawn takes no
    /// key (T-1884).
    pub framed: std::cell::RefCell<Option<(String, u64)>>,
    pub shown: std::cell::Cell<bool>,
    /// Each document the open hand was spliced into, by its key, for tests
    /// to read whole, past the window.
    #[cfg(test)]
    pub spliced_doc: std::cell::RefCell<std::collections::HashMap<u64, crate::doc_rows::Rows>>,
    /// The words of each row of the person's own answer under the lit
    /// hand's bar this frame (T-1660): the page's recede keeps the rows the
    /// page drew of them with the hand.
    pub tail: std::cell::RefCell<std::rc::Rc<Vec<String>>>,
    pub drawn: std::cell::RefCell<Option<Drawn>>,
    /// The cursor's diff runs on below the window the last frame drew.
    pub diff_more: std::cell::Cell<bool>,
    /// Rows the whole screen's proposal is read upwards from its first row
    /// (T-2164), and whether the last frame had more over them.
    pub lift: std::cell::Cell<usize>,
    pub lift_more: std::cell::Cell<bool>,
    /// The open hand's detail: its motion, scroll and drawn rows (T-1884).
    pub open: super::hand_open::Open,
    /// The columns a diff row's words had in the last frame, 0 before one:
    /// how many rows a diff takes is counted at it.
    pub diff_width: std::cell::Cell<usize>,
    /// Rows a page of the cursor's diff moves.
    pub diff_page: std::cell::Cell<usize>,
    /// The cursor's group head among the proposal's lines (the block's).
    pub diff_head: std::cell::Cell<Option<usize>>,
    /// How far into the cursor's group the last window really started: a
    /// scroll asked past it moved nothing, and is taken back to it.
    pub diff_at: std::cell::Cell<usize>,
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

/// Use the dialog field's editing keys and the composer's Ctrl shortcuts.
fn reply_edit_key(buf: &mut EditBuffer, code: KeyCode, mods: KeyModifiers) {
    match crate::keys::to_key_text(code, mods) {
        Some(Key::Ctrl('a')) => buf.home(),
        Some(Key::Ctrl('e')) => buf.end(),
        Some(Key::Ctrl('h' | 'w')) => buf.delete_word_back(),
        Some(Key::Ctrl('u')) => buf.kill_to_start(),
        Some(Key::Ctrl(_)) => {}
        _ => edit_buffer_key(buf, code, mods),
    }
}

impl App {
    /// An open hand on the page, typed or not, by id.
    pub(crate) fn open_hand(&self, id: &str) -> Option<&OpenHand> {
        self.ticket_hand(self.ticket_page()?, id)
    }

    /// The reader on hand `id`'s whole words (T-1786), over the page: its
    /// reason, its `why` as Markdown and its link; a lowered row the board
    /// keeps no record of any more (its closures are capped) reads the words
    /// the row holds. The open sheet, its step and draft stay as they are
    /// underneath; every pick is let go, the page's and the sheet's, as it
    /// is again on the way back. `false` where there is nothing to read.
    pub(crate) fn open_hand_reader(&mut self, ticket: Ulid, id: String) -> bool {
        let words = match self.any_hand(ticket, &id) {
            Some(h) => crate::transcript::AskParts::of(h)
                .map_or_else(|| h.reason.clone(), |p| p.markdown()),
            None => match self.rail_hand().filter(|(row, _)| row.id == id) {
                Some((row, _)) => row.reason,
                None => return false,
            },
        };
        let title = self.board.ticket(ticket).map(|t| t.title.clone()).unwrap_or_default();
        self.let_go_hand_picks();
        let mut ed = Editor::new(
            EditorPurpose::Hand { ticket, id },
            crate::text::EditBuffer::from_text(title, mesimon_core::board::TITLE_MAX_BYTES),
            crate::text::TextArea::from_text(&words, mesimon_core::board::NOTE_MAX_BYTES),
            Field::Body,
        );
        ed.reader = Some(crate::app::Reader::default());
        ed.reading = true;
        self.mode = Mode::Editor(ed);
        self.ctx_dirty();
        true
    }

    /// The hand's reader closed (T-1786): the page, its sheet and draft as
    /// they were, with no pick held on either side.
    pub(crate) fn close_hand_reader(&mut self) {
        if matches!(&self.mode, Mode::Editor(Editor { purpose: EditorPurpose::Hand { .. }, .. })) {
            self.let_go_hand_picks();
            self.mode = Mode::Normal;
            self.ctx_dirty();
        }
    }

    /// Every pick the reader's trip crosses: the page's, the reader's own
    /// and the open sheet's (T-1786). A link picked on one side is never what
    /// Enter opens on the other.
    fn let_go_hand_picks(&mut self) {
        self.let_go_link();
        if let Some(s) = self.answers.sheet.as_mut() {
            s.link = None;
        }
    }

    /// `ticket`'s hand `id`, open or closed (T-1786): the reader's words.
    pub(crate) fn any_hand(&self, ticket: Ulid, id: &str) -> Option<&OpenHand> {
        let t = self.board.ticket(ticket)?;
        t.open_hands
            .iter()
            .find(|h| h.id == id)
            .or_else(|| t.closed_hands.iter().rev().find(|c| c.hand.id == id).map(|c| &c.hand))
            .or_else(|| self.answers.sheet.as_ref().filter(|s| s.id == id).map(|s| &s.seen))
    }

    /// `ticket`'s open hand `id`.
    pub(crate) fn ticket_hand(&self, ticket: Ulid, id: &str) -> Option<&OpenHand> {
        self.board.ticket(ticket)?.open_hands.iter().find(|h| h.id == id)
    }

    /// The word the page names a hand's agent by.
    pub(crate) fn asker_word(&self, h: &OpenHand) -> &'static str {
        crate::transcript::asker_of(&self.board, &h.by)
            .word("")
            .filter(|w| !w.is_empty())
            .unwrap_or("the agent")
    }

    /// The selected NEEDS YOU row's hand, open: lit on the page, whatever
    /// its shape (T-1633).
    pub(crate) fn lit_ask(&self) -> Option<&OpenHand> {
        let t = self.ticket_page()?;
        let id = self.selected_hand(t)?;
        self.open_hand(id)
    }

    /// What the hand rule reads of `h` (T-1952): core's gatherer over the
    /// board this client was sent, with what a client knows of its own
    /// computer. It holds no proposal's body: the daemon's sheet says what
    /// may be done with one.
    pub(crate) fn hand_rule(&self, ticket: Ulid, h: &OpenHand) -> rule::Hand {
        // Whether this computer holds the ticket is its daemon's to say:
        // a sibling may run it, or list more tickets than it names.
        let id = ticket.to_string();
        let elsewhere = self.team.board.as_ref().is_some_and(|b| b.hands_elsewhere.contains(&id));
        let sibling = self.remote_run(ticket).is_some();
        let desk = rule::Desk {
            viewer: self.team_viewer(),
            held: !(elsewhere || sibling),
            sibling,
            body: None,
        };
        rule::read(&self.board, ticket, h, &desk)
    }

    /// `X` lowers a hand of words alone unless its question is on its way,
    /// and an ask or a proposal's question only where no asker here can
    /// take an answer: the hand rule's to say.
    pub(super) fn can_lower_hand(&self, ticket: Ulid, h: &OpenHand) -> bool {
        self.hand_rule(ticket, h).lower_refusal(rule::Caller::Board).is_none()
    }

    /// Whether `X` dismisses the page's selected hand `h` (T-1962): only a
    /// decided proposal, as the footer's `hand_hints` offers it, before the
    /// frame shows it, so the hand's own head can say so.
    pub(crate) fn x_dismisses(&self, ticket: Ulid, h: &OpenHand) -> bool {
        self.selected_hand(ticket) == Some(h.id.as_str())
            && h.dismissible_proposal()
            && !self.proposal_elsewhere(&h.id)
            && self.proposal_body(ticket, &h.id).is_some()
    }

    /// The person's question back went to a conversation the crown has
    /// since left, so only a new question restarts the exchange.
    fn asks_again(&self, h: &OpenHand) -> bool {
        self.ticket_page().is_some_and(|t| self.hand_rule(t, h).asks_again())
    }

    /// Whether an open hand takes an answer from the person now: an ask
    /// open or held, or a hand of words alone not yet asked about.
    pub(crate) fn answerable(h: &OpenHand) -> bool {
        match rule::Kind::of(h) {
            Some(kind) => rule::answerable(kind, &h.status),
            // A proposal the person already applied or rejected waits on
            // its delivery alone (T-1573 S3).
            None => {
                super::proposals::live(h)
                    && matches!(h.status, HandStatus::Open | HandStatus::UnsafeInput)
            }
        }
    }

    /// Whether the person can ask the hand's agent about it (T-1633): an
    /// ask that takes an answer, or a hand of words alone whose raising
    /// conversation the board knows.
    /// Only an unfolded, current proposal takes the question gesture.
    pub(crate) fn clarifiable(&self, h: &OpenHand) -> bool {
        if mesimon_core::person_hand::is_change(h) {
            return (h.status == HandStatus::Open || self.asks_again(h))
                && self.answers.sheet.as_ref().is_some_and(|s| {
                    s.id == h.id && s.note_edit.is_none() && Self::change_live(s, h)
                });
        }
        match self.ticket_page().map(|t| self.hand_rule(t, h)) {
            Some(rule::Hand::Ask(f)) => f.board_clarifies(),
            _ => false,
        }
    }

    /// A hand in a state the open hand recovers: delivery unknown, its
    /// asker gone, its target stale.
    pub(crate) fn recovery(h: &OpenHand) -> bool {
        !h.dismissible_proposal() && rule::recovers(&h.status)
    }

    /// The open hand and the hand it is about: open, or as last seen where
    /// it closed under the person's words.
    pub(crate) fn sheet_hand(&self) -> Option<(&Sheet, &OpenHand)> {
        let s = self.answers.sheet.as_ref()?;
        if Some(s.ticket) != self.ticket_page() {
            return None;
        }
        match self.open_hand(&s.id) {
            Some(h) if s.closed.is_none() => Some((s, h)),
            _ if s.closed.is_some() => Some((s, &s.seen)),
            _ => None,
        }
    }

    /// The hand whose rows the page draws lit: an ask under the cursor, a
    /// hand of words alone once it is open (folded, it keeps phase 1's `›`
    /// head), or the one closed under the person's words (T-1633).
    pub(crate) fn lit_hand(&self) -> Option<&OpenHand> {
        if let Some((s, h)) = self.sheet_hand().filter(|(s, _)| s.closed.is_some()) {
            let row = self.rail_hand().map(|(r, _)| r.id);
            return (row.as_deref() == Some(s.id.as_str())).then_some(h);
        }
        let open = self.sheet_hand().map(|(s, _)| s.id.clone());
        if open.is_none() {
            if let Some(c) = self.lit_answered() {
                return Some(&c.hand);
            }
        }
        self.lit_ask().filter(|h| h.ask.is_some() || open.as_deref() == Some(h.id.as_str()))
    }

    /// The answered ask whose NEEDS YOU row the cursor is on this visit
    /// (T-1661): closed once its agent had the answer, it is lit as it was
    /// while open, and takes no answer and no `X` (`selected_hand` is the
    /// open hands').
    pub(crate) fn lit_answered(&self) -> Option<&mesimon_core::person_hand::ClosedHand> {
        let (row, false) = self.rail_hand()? else { return None };
        if self.hand_left.borrow().as_deref() == Some(row.id.as_str()) {
            return None;
        }
        let t = self.board.ticket(self.ticket_page()?)?;
        t.closed_hands.iter().rev().find(|c| {
            c.hand.id == row.id
                && matches!(
                    c.closed_by.as_str(),
                    mesimon_core::person_hand::ANSWERED | mesimon_core::person_hand::DISMISSED
                )
        })
    }

    /// The links the open hand shows: the ask's target and its page.
    pub(crate) fn sheet_links(h: &OpenHand) -> Vec<String> {
        let Some(spec) = &h.ask else { return Vec::new() };
        spec.url.iter().chain(spec.context_url.iter()).cloned().collect()
    }

    /// Where `i of N` places a hand on its page: among the hands that wait
    /// on the person, `None` while it is the only one or waits on no one.
    pub(crate) fn hand_place(&self, h: &OpenHand) -> Option<(usize, usize)> {
        let t = self.board.ticket(self.ticket_page()?)?;
        let waiting: Vec<&OpenHand> =
            t.open_hands.iter().filter(|o| self.hand_needs_you(o)).collect();
        let at = waiting.iter().position(|o| o.id == h.id)?;
        (waiting.len() > 1).then_some((at + 1, waiting.len()))
    }

    /// The open hand's selectable rows for its step.
    pub(crate) fn sheet_rows(&self, s: &Sheet, h: &OpenHand) -> Vec<Row> {
        let who = self.asker_word(h);
        // An answered hand opened to read has nothing to choose (T-1884).
        if s.read {
            return Vec::new();
        }
        let close = Row::new("Close", Act::Close).key("esc");
        if s.closed.is_some() || h.dismissible_proposal() {
            return vec![close];
        }
        if s.revision != h.revision {
            return vec![Row::new("See the new ask", Act::Review).key("enter"), close];
        }
        // A stranded hand is lowered from its sheet's row; `X` is a decided
        // proposal's alone, here as on the page (T-1962).
        let lower = self.can_lower_hand(s.ticket, h).then(|| {
            let row = Row::new("Lower the hand", Act::Lower);
            match h.status {
                HandStatus::DeliveryUnknown => row.detail("nothing is sent again"),
                _ => row,
            }
        });
        let recover = rule::recovery_row(&h.status).map(|act| match act {
            rule::Act::Resend => {
                let label = if s.armed { "Resend: enter again sends" } else { "Resend" };
                Row::new(label, Act::Resend).detail(format!("it may reach {who} twice"))
            }
            _ => Row::new("Cancel the undelivered answer", Act::CancelUndelivered),
        });
        if recover.is_some() || h.status == HandStatus::Stale {
            // The hand stays: "Close" read as closing it (T-2074).
            let leave = Row::new("Leave it up", Act::Close).key("esc");
            return recover.into_iter().chain(lower).chain([leave]).collect();
        }
        let Some(spec) = &h.ask else {
            // A hand of words alone (T-1633): lowered, or asked about.
            if !Self::answerable(h) {
                return lower.into_iter().collect();
            }
            let mut rows = vec![Row::new("Lower the hand", Act::Lower)];
            rows.extend(self.clarify_row(h));
            return rows;
        };
        match s.step {
            Step::Choose => {
                // An ask no one here can take an answer to only lowers; one
                // answered in its field, the field a row away (T-1962).
                let mut rows = Vec::new();
                if Self::answerable(h) {
                    rows = if Self::field_first(h) {
                        vec![self.reply_row(who)]
                    } else {
                        self.choice_rows(spec, who)
                    };
                    rows.extend(self.clarify_row(h));
                }
                rows.extend(lower);
                rows
            }
            Step::Write | Step::Clarify(_) => Vec::new(),
        }
    }

    /// The question back as a row of its own (T-1633): under the hand's
    /// choices, a gap between, its key at its right.
    fn clarify_row(&self, h: &OpenHand) -> Option<Row> {
        self.clarifiable(h).then(|| {
            let who = self.asker_word(h);
            // sheet_ctx builds these rows while constructing the full context.
            // Use just the terminal flag here to avoid re-entering it.
            let ctx = Ctx { shift_enter_native: self.shift_enter_native(), ..Default::default() };
            let key = ctx.spell("shift+enter");
            Row::new("Clarify…", Act::Clarify)
                .detail(format!("ask {who} a question first"))
                .key(key)
        })
    }

    /// The row that opens the answer's field.
    fn reply_row(&self, who: &str) -> Row {
        Row::new("Reply…", Act::Reply).detail(format!("write {who} an answer"))
    }

    /// Whether an ask is answered in its field from its first step: a
    /// question, or words held as unsafe. A stranded one opens on its rows
    /// instead, where it is lowered (T-1962).
    fn field_first(h: &OpenHand) -> bool {
        h.ask.as_ref().is_some_and(|spec| {
            h.status == HandStatus::UnsafeInput
                || (spec.kind == "question" && h.status == HandStatus::Open)
        })
    }

    /// An ask's own rows on its first step: a decision's choices, a
    /// notice's `Got it`, a step's `I’ve done it`.
    fn choice_rows(&self, spec: &mesimon_core::person_hand::AskSpec, who: &str) -> Vec<Row> {
        match spec.kind.as_str() {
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
            "notice" => vec![Row::new("Got it", Act::GotIt)],
            "step" => vec![Row::new(DONE_WORDS, Act::Done), self.reply_row(who)],
            _ => Vec::new(),
        }
    }

    /// Whether the open hand's answer takes a note (`n`): a decision's or a
    /// step's, on its choices.
    pub(crate) fn sheet_notes(s: &Sheet, h: &OpenHand) -> bool {
        s.closed.is_none()
            && s.revision == h.revision
            && s.step == Step::Choose
            && Self::answerable(h)
            && h.ask.as_ref().is_some_and(|a| answer_kind(&a.kind).1)
    }

    /// Whether `n` writes a note on the cursor's row (T-1633): an option of
    /// an ask that takes one, never the question back or a hand of words
    /// alone.
    pub(crate) fn note_row(s: &Sheet, h: &OpenHand, rows: &[Row]) -> bool {
        Self::sheet_notes(s, h)
            && s.cursor_row(rows).is_some_and(|r| matches!(r.act, Act::Choose(_) | Act::Done))
    }

    /// A hand opened to read: the person's answer as its rows say it, each
    /// response's words and note (T-1931, Plan frame d).
    fn read_answer(s: &Sheet, h: &OpenHand) -> Option<String> {
        if !s.read {
            return None;
        }
        let unpack = |t: &str| crate::image_paste::unpack(t).0.to_string();
        let words: Vec<String> = crate::ui::latest_answer(h, None)
            .into_iter()
            .flat_map(|r| {
                let note = r.note.as_deref().map(|n| format!("Note: {}", unpack(n)));
                std::iter::once(unpack(&r.text)).chain(note)
            })
            .filter(|w| !w.trim().is_empty())
            .collect();
        (!words.is_empty()).then(|| words.join("\n"))
    }

    /// The open hand's words outlived it: its revision changed, it closed,
    /// or it holds them unsent in a recovery state.
    pub(crate) fn sheet_stale(s: &Sheet, h: &OpenHand) -> bool {
        !s.read
            && (s.closed.is_some() || s.revision != h.revision || Self::recovery(h))
            && (!s.words().is_empty() || !h.responses.is_empty())
    }

    /// The footer's keys for the open hand.
    pub(crate) fn sheet_ctx(&self, c: &mut Ctx) {
        c.shift_enter_native = self.shift_enter_native();
        if let Some(h) = self.lit_ask() {
            c.hand_focused = true;
            c.answer_clarifiable = self.clarifiable(h);
        } else if self.rail_hand().is_some() {
            c.hand_focused = true;
        }
        c.hand_detail = self.ticket_page().zip(self.rail_hand()).is_some_and(|(t, (row, _))| {
            self.lit_hand().is_some_and(|h| h.id == row.id && has_detail(h))
                && self.detail_gone(t, &row.id).is_none()
        });
        let Some((s, h)) = self.sheet_hand() else { return };
        c.answer_pictures = Self::sheet_typing_live(s, h)
            && (s.note_edit.is_none() || !mesimon_core::person_hand::is_change(h));
        if Self::change_live(s, h) {
            self.change_ctx(s, h, c);
            if s.note_edit.is_some() || !Self::sheet_typing_live(s, h) {
                return;
            }
        }
        let live = s.closed.is_none() && s.revision == h.revision;
        let decision = h.ask.as_ref().filter(|a| a.kind == "decision");
        c.answer_choices = match decision {
            Some(spec) if s.step == Step::Choose && live && Self::answerable(h) => {
                spec.options.len().min(9) as u8
            }
            _ => 0,
        };
        let rows = self.sheet_rows(s, h);
        c.answer_notes = Self::note_row(s, h, &rows);
        c.answer_on_reply = self.writing_step_reply(s, h)
            || s.cursor_row(&rows).is_some_and(|r| r.act == Act::Reply);
        c.answer_on_clarify = s.cursor_row(&rows).is_some_and(|r| r.act == Act::Clarify);
        c.answer_clarifiable = live && self.clarifiable(h);
        c.answer_writing = s.step == Step::Write;
        c.answer_field_empty = s.field.as_str().trim().is_empty();
        c.answer_typing = Self::sheet_typing_live(s, h);
        c.answer_lowers = live && h.ask.is_none() && Self::answerable(h);
        c.answer_stale = Self::sheet_stale(s, h);
        c.answer_scrolls = self.answers.open.windowed.get() && !c.answer_typing;
        c.answer_pages = self.answers.open.windowed.get() && c.answer_typing;
        c.answer_full = s.full;
        c.answer_reading = s.read;
        c.answer_said = Self::read_answer(s, h).is_some();
        c.answer_links = !self.sheet_stops(h).is_empty();
        // A link picked in the open hand holds the pick's keys; a command
        // is the person's to run, so Enter is not offered (T-1884).
        if s.link.is_some() {
            c.link_picked = true;
            c.link_command = matches!(
                s.link.and_then(|i| self.sheet_stops(h).get(i).cloned()),
                Some(super::hand_open::Stop::Command(_))
            );
            c.link_askable = false;
            c.link_unresolved = false;
        }
    }

    /// Whether the terminal spells Shift+Enter itself, so the hints may
    /// name it: the kitty tier, or Terminal.app (T-1633).
    pub(crate) fn shift_enter_native(&self) -> bool {
        self.rich_keys || self.apple_terminal
    }

    /// Whether the open hand's field takes keys: one of its fields is open
    /// and its ask is still the revision the words were typed for.
    pub(crate) fn sheet_typing_live(s: &Sheet, h: &OpenHand) -> bool {
        s.is_typing() && s.revision == h.revision
    }

    /// The open hand's scope.
    pub(crate) fn sheet_scope(&self) -> Option<Scope> {
        let (s, h) = self.sheet_hand()?;
        let live = Self::sheet_typing_live(s, h);
        Some(if s.note_edit.is_some() && live {
            Scope::AnswerNote
        } else if live {
            Scope::Clarify
        } else if Self::change_live(s, h) {
            Scope::Change
        } else {
            Scope::Answer
        })
    }

    /// The hand's draft, taken: its words as they were folded.
    fn take_draft(&mut self, ticket: Ulid, id: &str) -> Option<Sheet> {
        let at = self.answers.drafts.iter().position(|d| d.ticket == ticket && d.id == id)?;
        Some(self.answers.drafts.remove(at))
    }

    /// The open hand folded at once where the cursor is no longer on it
    /// (T-1884): its rows draw only under its own head, and no key reaches
    /// it from another's.
    pub(crate) fn fold_off_cursor(&mut self) {
        let Some(s) = self.answers.sheet.as_ref() else { return };
        if Some(s.ticket) != self.ticket_page() || self.on_cursor(&s.id) {
            return;
        }
        if self.answers.open.motion.as_ref().is_some_and(|m| m.id == s.id) {
            self.answers.open.motion = None;
        }
        self.fold_sheet();
        self.ctx_dirty();
    }

    /// Folds the open hand, its unsent words kept for its next opening; one
    /// closed under them is dropped.
    fn fold_sheet(&mut self) {
        let Some(mut s) = self.answers.sheet.take() else { return };
        if s.closed.is_some() {
            return;
        }
        s.note_edit = None;
        s.pictures.editing.clear();
        s.link = None;
        s.armed = false;
        s.full = false;
        self.answers.drafts.retain(|d| !(d.ticket == s.ticket && d.id == s.id));
        self.answers.drafts.push(s);
    }

    /// Opens `h` at its first step (T-1633): an ask's choices or its field,
    /// never its note or its question back, the words of an earlier opening
    /// kept.
    fn open_sheet(&mut self, h: &OpenHand) {
        let Some(ticket) = self.ticket_page() else { return };
        self.answers.error.clear();
        if self.page_link.borrow().is_some() {
            self.let_go_link();
        }
        let now = (self.now)();
        // A stranded one opens on its rows, where it is lowered (T-1962).
        let first = if Self::field_first(h) && !self.can_lower_hand(ticket, h) {
            Step::Write
        } else {
            Step::Choose
        };
        let mut s = Sheet::new(ticket, h, first, now);
        if let Some(d) = self.take_draft(ticket, &h.id) {
            s.pictures = d.pictures;
            s.field = d.field;
            s.clarify = d.clarify;
            if d.revision == h.revision || !mesimon_core::person_hand::is_change(h) {
                s.note = d.note;
                s.note_on = d.note_on;
            } else {
                s.pictures.note.clear();
            }
            if d.revision == h.revision {
                s.cursor = d.cursor;
                s.change = d.change;
            }
        }
        if h.status == HandStatus::UnsafeInput && s.field.as_str().is_empty() {
            if let Some(r) = h.responses.last() {
                s.field = EditBuffer::from_text(String::new(), ANSWER_MAX);
                let (words, images) = image_paste::unpack(&r.text);
                s.field.paste_lines(&words);
                s.pictures.field = images;
            }
        }
        // A setup proposal (T-1573 S3): its body as read, the long diffs the
        // person opened on an earlier opening of the same revision. Every
        // opening starts on the first change, never on an answer (T-1836).
        // The `CROWN.md` files are read afresh, a blank one included.
        if super::proposals::live(h) {
            let kept = s.change.take();
            s.cursor = 0;
            self.poll_proposal_docs(true);
            if let Some((p, new)) =
                self.proposal_body(ticket, &h.id).map(|(p, n)| (p.clone(), n.to_vec()))
            {
                let mut sheet = self.change_sheet(&p, &new, ticket, h);
                if let Some(k) = kept {
                    sheet.shown = k.shown;
                }
                s.change = Some(sheet);
            }
        }
        self.install_sheet(s);
    }

    /// The one road a sheet opens by (T-1884): its hand becomes the lit,
    /// selected hand (the cursor on its row, not left), brought into view,
    /// any other open sheet folded first, its words kept.
    pub(super) fn install_sheet(&mut self, s: Sheet) {
        if !self.on_cursor(&s.id) {
            self.focus_answer(&s.id);
        } else if !self.hand_pin.borrow().as_ref().is_some_and(|p| p.id == s.id) {
            // The cursor on it, but the page let go of it (End, the
            // reader's own paging): the person who opens a hand sees it.
            self.reveal_hand();
        }
        if self.hand_left.borrow().as_deref() == Some(s.id.as_str()) {
            self.hand_left.borrow_mut().take();
        }
        if self.answers.sheet.as_ref().is_some_and(|o| o.id != s.id) {
            self.fold_sheet();
        }
        self.answers.sheet = Some(s);
        self.ctx_dirty();
    }

    /// A sheet the frame just drawn did not put on screen takes no key
    /// (T-1884): it folds, its words kept as a draft, and the key means what
    /// the page says. A sheet opened since that frame has not been drawn yet.
    ///
    /// Fail safe: the key or paste that finds it so is consumed here, never
    /// passed to another scope, and nothing is sent; at worst a key is
    /// ignored. True when it folded one.
    pub(super) fn fold_undrawn_sheet(&mut self) -> bool {
        if !self.sheet_undrawn() {
            return false;
        }
        let id = self.answers.sheet.as_ref().map(|s| s.id.clone());
        if self.answers.open.motion.as_ref().is_some_and(|m| Some(&m.id) == id.as_ref()) {
            self.answers.open.motion = None;
        }
        self.fold_sheet();
        self.status = UNDRAWN_FOLDED.into();
        self.ctx_dirty();
        true
    }

    /// Whether the open sheet is one the frame just drawn showed nothing of.
    fn sheet_undrawn(&self) -> bool {
        let Some(s) = self.answers.sheet.as_ref() else { return false };
        let framed = self.answers.framed.borrow().clone();
        framed == Some((s.id.clone(), s.opened_ms)) && !self.answers.shown.get()
    }

    /// Opens the question back on `h` (T-1633), from `back`: the page (the
    /// hand folded), its choices or its written answer.
    pub(super) fn open_clarify(&mut self, h: &OpenHand, back: Back) {
        if !self.clarifiable(h) {
            return;
        }
        if back == Back::Page {
            self.open_sheet(h);
            if let Some(ticket) = self.ticket_page() {
                self.move_hand(ticket, h, true);
            }
        }
        if let Some(sh) = self.answers.sheet.as_mut() {
            sh.note_edit = None;
            sh.link = None;
            sh.step = Step::Clarify(back);
        }
    }

    /// Moves the rail's cursor to `id`'s NEEDS YOU row.
    pub(crate) fn focus_answer(&mut self, id: &str) {
        let Some(ticket) = self.ticket_page() else { return };
        // Another hand's open sheet folds first, at once (T-1884).
        if self.answers.sheet.as_ref().is_some_and(|s| s.id != id) {
            self.answers.open.motion = None;
            self.fold_sheet();
        }
        let hands = self.visit_hands(ticket);
        if let Some(at) = self
            .rail_rows(ticket)
            .iter()
            .position(|r| matches!(r, RailRow::Hand(i) if hands[*i].id == id))
        {
            self.set_screen(Screen::Ticket { ticket, rail_idx: at });
            self.hand_left.borrow_mut().take();
            self.reveal_hand();
            self.ctx_dirty();
        }
    }

    /// The next frame brings the lit hand into view, wherever the page was.
    pub(super) fn reveal_hand(&self) {
        self.hand_reveal.set(true);
        self.hand_restore.set(None);
    }

    pub(super) fn leave_deliveries(&mut self) {
        let subject = self.subject();
        self.answers
            .deliveries
            .retain(|(ticket, _, view, _)| subject == Some(*ticket) && view == &self.screen);
    }

    pub(super) fn settle_deliveries(&mut self) {
        self.leave_deliveries();
        let mut show = None;
        let free = matches!(self.mode, Mode::Normal)
            && !self.help
            && self.failure.is_none()
            && self.focus_ask.is_none()
            && self.pending_attach.is_none()
            && !self.copying();
        self.answers.deliveries.retain(|&(ticket, operation, _, since)| {
            if self.landing <= since {
                return true;
            }
            let Some(t) = self.board.ticket(ticket) else { return false };
            let Some((h, r)) = t.open_hands.iter().find_map(|h| {
                h.responses.last().filter(|r| r.operation == operation).map(|r| (h, r))
            }) else {
                return false;
            };
            if h.status != HandStatus::DeliveryUnknown {
                return matches!(h.status, HandStatus::Queued | HandStatus::Sending);
            }
            if !free || show.is_some() {
                return true;
            }
            let agent = r
                .recipient
                .as_ref()
                .and_then(|dest| self.board.session(dest.session))
                .map_or("the agent", |s| s.kind.word());
            let answer = mesimon_core::text::scrub_cells(&r.text, false);
            show = Some((
                ticket,
                operation,
                vec![
                    format!("To {agent} on {}", t.short_key),
                    format!("“{}”", crate::text::one_line(&answer)),
                ],
            ));
            false
        });
        if let Some((ticket, operation, details)) = show {
            self.show_failure(
                FailureState::Failed,
                "We couldn’t confirm your answer was sent.",
                details,
                vec![(
                    "Try again",
                    Box::new(move |app| {
                        if !app.answer_write(Command::RetryHandDelivery { ticket, operation }) {
                            let message = std::mem::take(&mut app.answers.error);
                            app.show_failure(
                                FailureState::Failed,
                                "We couldn’t safely send your answer.",
                                vec![message],
                                vec![],
                            );
                        }
                        Ok(())
                    }),
                )],
            );
        }
    }

    pub(super) fn answer_write(&mut self, cmd: Command) -> bool {
        let watch = match &cmd {
            Command::SendHandAnswers { ticket, operation, .. }
            | Command::ResendHandAnswers { ticket, operation, .. }
            | Command::RetryHandDelivery { ticket, operation } => {
                Some((*ticket, *operation, self.screen.clone(), self.snapshot_sent))
            }
            _ => None,
        };
        match self.req(cmd) {
            Response::Err { message } => {
                self.answers.error = message;
                false
            }
            _ => {
                if let Some(watch) = watch {
                    self.answers.deliveries.push(watch);
                }
                self.answers.error.clear();
                true
            }
        }
    }

    /// Sends one answer at once (T-1633).
    fn send_answer(&mut self, mut answer: AnswerInput) {
        let Some((s, _)) = self.sheet_hand() else { return };
        let (ticket, operation) = (s.ticket, s.operation);
        let id = answer.id.clone();
        let target = if let Some(note) = answer.note.as_mut() {
            Some((note, &s.pictures.note, NOTE_MAX))
        } else {
            match s.step {
                Step::Write => Some((&mut answer.text, &s.pictures.field, ANSWER_MAX)),
                Step::Clarify(_) => Some((&mut answer.text, &s.pictures.clarify, ANSWER_MAX)),
                Step::Choose => None,
            }
        };
        let mut uploads = Vec::new();
        if let Some((text, images, limit)) = target.filter(|(_, images, _)| !images.is_empty()) {
            let held = images.clone();
            match self.upload_draft(text, &held, limit) {
                Ok((linked, _, ids)) => {
                    *text = linked;
                    uploads = ids;
                }
                Err(e) => {
                    self.answers.error = e.to_string();
                    return;
                }
            }
        }
        let sent = self.answer_write(Command::SendHandAnswers {
            ticket,
            operation,
            answers: vec![answer],
            uploads: uploads.clone(),
        });
        if !uploads.is_empty() {
            self.req(Command::DiscardAttachmentUploads { uploads });
        }
        if sent {
            self.after_send(ticket, &id);
        }
    }

    /// Fold the editor and keep the cursor on the hand. Its rail row stays
    /// for this visit, including after delivery closes the hand.
    pub(super) fn after_send(&mut self, ticket: Ulid, id: &str) {
        if self.answers.sheet.as_ref().is_some_and(|s| s.ticket == ticket && s.id == id) {
            self.fold_in_place(true);
        }
        // The ask reads as sent from this frame, whichever way it was
        // answered, until the board shows it (T-1884).
        let revision = self.answers.sheet.as_ref().filter(|s| s.id == id).map(|s| s.revision);
        if let Some(revision) = revision {
            self.lay(crate::app::Edit::HandSent { ticket, id: id.to_string(), revision });
        }
        self.answers.sheet = None;
        self.answers.drafts.retain(|d| !(d.ticket == ticket && d.id == id));
        self.ctx_dirty();
    }

    /// The answer a row's choice sends, the note with it where one goes.
    fn row_answer(s: &Sheet, h: &OpenHand, kind: &str, text: String) -> AnswerInput {
        let notes = h.ask.as_ref().is_some_and(|a| answer_kind(&a.kind).1);
        // The note goes with the option it was written beside (T-1633).
        let note = Some(s.note.trim().to_string())
            .filter(|n| notes && !n.is_empty() && s.note_on.as_deref() == Some(text.as_str()));
        AnswerInput { id: h.id.clone(), revision: h.revision, kind: kind.into(), text, note }
    }

    /// Whether `key` sends too soon after the open, on a terminal that
    /// reports no key repeats: only a repeat of the key that opened the hand,
    /// a held Enter's (T-1633). Any other key (a digit) answers at once,
    /// during the unfold too (T-1884, T-1862).
    pub(super) fn held_too_soon(&self, s: &Sheet, key: KeyCode) -> bool {
        !self.rich_keys
            && s.opened_by == Some(key)
            && (self.now)().saturating_sub(s.opened_ms) < self.send_hold_ms
    }

    /// Acts on one row, unless `key` (None for a click) is a repeat of the
    /// key that opened the hand, come on its heels (T-1633).
    pub(super) fn act_row(&mut self, act: Act, key: Option<KeyCode>) -> Result<()> {
        let sends = matches!(act, Act::Choose(_) | Act::GotIt | Act::Done | Act::Lower);
        let held =
            key.is_some_and(|k| self.sheet_hand().is_some_and(|(s, _)| self.held_too_soon(s, k)));
        if sends && held {
            return Ok(());
        }
        self.act_row_now(act)
    }

    fn act_row_now(&mut self, act: Act) -> Result<()> {
        let Some((s, h)) = self.sheet_hand().map(|(s, h)| (s.clone(), h.clone())) else {
            self.answers.sheet = None;
            return Ok(());
        };
        let ticket = s.ticket;
        match act {
            Act::Choose(i) => {
                let Some(text) = h.ask.as_ref().and_then(|a| a.options.get(i)).cloned() else {
                    return Ok(());
                };
                self.send_answer(Self::row_answer(&s, &h, "answer", text));
            }
            Act::Reply => {
                if let Some(sheet) = self.answers.sheet.as_mut() {
                    sheet.step = Step::Write;
                }
            }
            Act::Done => self.send_answer(Self::row_answer(&s, &h, "done", DONE_WORDS.into())),
            Act::GotIt => {
                let mut a = Self::row_answer(&s, &h, "acknowledge", ACK_WORDS.into());
                a.note = None;
                self.send_answer(a);
            }
            Act::Clarify => self.open_clarify(&h, Back::Choose),
            // A hand closed under the person's words folds away whole.
            // The next opening starts from the first row, not from this one.
            Act::Close => {
                if let Some(sh) = self.answers.sheet.as_mut() {
                    sh.cursor = 0;
                }
                self.fold_in_place(false);
                self.fold_sheet();
            }
            Act::Review => {
                self.fold_sheet();
                self.open_sheet(&h);
            }
            Act::Lower => {
                if s.closed.is_some()
                    || s.revision != h.revision
                    || !self.can_lower_hand(ticket, &h)
                {
                    return Ok(());
                }
                self.answers.sheet = None;
                self.answers.drafts.retain(|d| !(d.ticket == ticket && d.id == h.id));
                self.acknowledge(background::Ack::lower(ticket, &h))?;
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

    /// Whether the field was opened from the hand's rows, so Esc goes back
    /// to them: a step's reply, or a stranded ask's (T-1962).
    fn writing_step_reply(&self, s: &Sheet, h: &OpenHand) -> bool {
        s.step == Step::Write
            && s.closed.is_none()
            && s.revision == h.revision
            && ((h.status == HandStatus::Open && h.ask.as_ref().is_some_and(|a| a.kind == "step"))
                || (Self::field_first(h) && self.can_lower_hand(s.ticket, h)))
    }

    /// Esc in the open hand: back to exactly where the person came from
    /// (T-1633). The note's field to the choices, the question back to
    /// where it was opened, the choices or the field to the page.
    pub(super) fn sheet_back(&mut self) {
        let step_reply = self.sheet_hand().is_some_and(|(s, h)| self.writing_step_reply(s, h));
        self.answers.error.clear();
        let Some(sh) = self.answers.sheet.as_mut() else { return };
        if sh.note_edit.take().is_some() {
            return;
        }
        let folds = matches!(sh.step, Step::Clarify(Back::Page) | Step::Choose)
            || (matches!(sh.step, Step::Write) && !step_reply);
        // Whole-screen from the hand open in place (T-1931): back to it.
        if folds && sh.full {
            sh.full = false;
            self.answers.lift.set(0);
            return;
        }
        match sh.step {
            Step::Write if step_reply => sh.step = Step::Choose,
            Step::Clarify(Back::Choose) => sh.step = Step::Choose,
            Step::Clarify(Back::Write) => sh.step = Step::Write,
            Step::Clarify(Back::Page) => {
                // Folded: the next Enter opens it at its first step anyway.
                self.fold_in_place(false);
                self.fold_sheet();
            }
            // A hand closed under the person's words folds away whole.
            Step::Choose | Step::Write => {
                self.fold_in_place(false);
                self.fold_sheet();
            }
        }
    }

    /// The whole-screen hand opened from the page closed (T-1931), as `esc`
    /// folds it from its first step: its words kept as a draft.
    fn sheet_back_to_page(&mut self) {
        self.answers.error.clear();
        self.fold_in_place(false);
        self.fold_sheet();
    }

    /// Whether the open hand is on the whole screen (T-1931).
    /// Not while the page is drawn under its motion in.
    pub(crate) fn hand_full(&self) -> bool {
        self.sheet_hand().is_some_and(|(s, _)| s.full) && !self.answers.open.underlay.get()
    }

    /// Whether the keys go into one of the open hand's fields.
    pub(crate) fn sheet_typing(&self) -> bool {
        self.sheet_hand().is_some_and(|(s, h)| Self::sheet_typing_live(s, h))
    }

    /// A paste into the open hand's field, if one is open: a note keeps one
    /// line, the others their lines.
    pub(crate) fn sheet_paste(&mut self, text: &str) -> bool {
        // An undrawn sheet's paste is never dropped nor passed on: a line or
        // two goes into its draft, then it folds (T-1884).
        if self.sheet_undrawn() {
            if text.lines().count() <= 2 && self.sheet_typing() {
                self.paste_into_sheet(text);
            }
            self.fold_undrawn_sheet();
            return true;
        }
        if !self.sheet_typing() {
            return false;
        }
        self.paste_into_sheet(text);
        true
    }

    fn paste_into_sheet(&mut self, text: &str) {
        let Some(sh) = self.answers.sheet.as_mut() else { return };
        let note = sh.note_edit.is_some();
        if let Some(buf) = sh.typing() {
            if note {
                if buf.paste(text).trimmed {
                    self.status = format!(
                        "paste trimmed ∙ a note holds at most {}",
                        super::limit_words(NOTE_MAX)
                    );
                }
            } else {
                buf.paste_lines(text);
            }
        }
    }

    /// `^g` in one of the open hand's fields (T-2060): its words parked for
    /// the main loop, as the note editor's body is. The field stays open
    /// underneath and `sheet_edit_done` takes them back.
    fn hand_field_outside(&mut self, mut s: Sheet) {
        let Some(editor) = self.editor() else { return };
        let word = match s.step {
            _ if s.note_edit.is_some() => "note",
            Step::Clarify(_) => "question",
            _ => "answer",
        };
        let Some(field) = s.typing() else { return };
        let text = field.as_str().to_string();
        let key = self.board.ticket(s.ticket).map_or("ticket", |t| t.short_key.as_str());
        self.pending_external_edit = Some(crate::external::ExternalEdit {
            text,
            file_name: format!("{key}-{word}.md"),
            editor,
        });
    }

    /// Back from the person's editor to the hand's field (T-2060). What it
    /// wrote is the field's words, sent by Enter as ever: an answer goes to
    /// an agent at once and is never taken back, so leaving an editor does
    /// not send one.
    pub(super) fn sheet_edit_done(&mut self, outcome: Result<crate::external::Outcome>) {
        use crate::external::Outcome;
        if !self.sheet_typing() {
            return;
        }
        let editor = self.editor().map_or("the editor", |e| e.word);
        let Some(sh) = self.answers.sheet.as_mut() else { return };
        let note = sh.note_edit.is_some();
        let Some((field, images)) = sh.picture_field() else { return };
        self.status = match outcome {
            Err(e) => format!("{editor}: {e}"),
            Ok(Outcome::Unchanged) => "unchanged".into(),
            Ok(Outcome::Changed(text)) => {
                let over = field.rewrite(&text, note);
                images.retain(|i| field.as_str().contains(&image_paste::marker(i)));
                let does = if note { "attaches" } else { "sends" };
                if over {
                    format!("too long ∙ the limit is {}", super::limit_words(field.limit()))
                } else {
                    format!("edited in {editor} ∙ enter {does}")
                }
            }
        };
        self.answers.error.clear();
        self.ctx_dirty();
    }

    /// A new board (T-1633): the open hand keeps up with its hand. One that
    /// closed under the person's words keeps them, to copy; one that closed
    /// with none folds away, and so do the drafts of hands gone.
    pub(crate) fn follow_hands(&mut self, next: &Board) {
        let find = |ticket: Ulid, id: &str| {
            next.ticket(ticket).and_then(|t| t.open_hands.iter().find(|h| h.id == id))
        };
        self.answers.drafts.retain(|d| find(d.ticket, &d.id).is_some());
        let Some(s) = self.answers.sheet.as_mut() else { return };
        if s.closed.is_some() {
            return;
        }
        let open = find(s.ticket, &s.id);
        // A note still in its field goes with the hand's other words, to copy
        // (T-2060): nothing sends from a closed hand. Emptied, it takes
        // nothing: the attached note stays.
        if open.is_none() {
            if let Some(field) = s.note_edit.take() {
                let words = crate::text::one_line(field.as_str());
                if !words.is_empty() {
                    s.note = words;
                    s.note_on = None;
                }
            }
        }
        match open {
            Some(h) => s.seen = h.clone(),
            None if s.words().is_empty() => self.answers.sheet = None,
            None => {
                let gone = next
                    .ticket(s.ticket)
                    .and_then(|t| t.closed_hands.iter().rev().find(|c| c.hand.id == s.id));
                let why = gone.map_or(String::new(), |c| c.hand.withdrawal_reason.clone());
                let by_asker = gone.is_some_and(|c| c.closed_by == s.seen.by);
                let answered =
                    gone.is_some_and(|c| c.closed_by == mesimon_core::person_hand::ANSWERED);
                s.pictures = HandPictures::default();
                s.closed = Some(match (by_asker, why.trim().is_empty()) {
                    (true, false) => format!("withdrawn: {}", why.trim()),
                    (true, true) => "withdrawn".into(),
                    _ if answered => "answered".into(),
                    _ => "lowered".into(),
                });
                s.step = Step::Choose;
                s.cursor = 0;
                s.change = None;
            }
        }
    }

    /// The ticket page's hand keys, before the page's own: the open hand's
    /// while it is open, and Enter, Shift+Enter and `X` on a NEEDS YOU row.
    /// `Ok(false)` lets the key through.
    pub(crate) fn answer_key(&mut self, code: KeyCode, mods: KeyModifiers) -> Result<bool> {
        // The keys card over an open hand: any key closes it and is spent
        // there, so nothing reaches the hand, the page or Global (T-1931).
        if self.help && matches!(self.mode, Mode::Normal) && self.sheet_hand().is_some() {
            self.help = false;
            return Ok(true);
        }
        // A key that finds the open sheet undrawn is consumed here: the
        // sheet folds, its words kept, and the key reaches nothing else.
        if matches!(self.mode, Mode::Normal) && !self.help && self.fold_undrawn_sheet() {
            return Ok(true);
        }
        let before = self.answers.sheet.as_ref().map(|s| (s.id.clone(), s.opened_ms));
        let out = self.answer_key_inner(code, mods);
        // A sheet this key opened remembers it: a repeat of it, alone, is
        // held (T-1884).
        if let Some(s) = self.answers.sheet.as_mut() {
            if before.as_ref() != Some(&(s.id.clone(), s.opened_ms)) {
                s.opened_by = Some(code);
            }
        }
        out
    }

    fn answer_key_inner(&mut self, code: KeyCode, mods: KeyModifiers) -> Result<bool> {
        if !matches!(self.mode, Mode::Normal) || self.help {
            return Ok(false);
        }
        let Some(ticket) = self.ticket_page() else {
            self.answers.sheet = None;
            return Ok(false);
        };
        if self.answers.sheet.as_ref().is_some_and(|s| s.ticket != ticket) {
            self.fold_sheet();
        }
        // No key reaches a hand whose question is not the cursor's (T-1884).
        self.fold_off_cursor();
        // `tab` takes the hand open in place to the whole screen as it
        // stands, its draft and step kept, and comes back on `tab` or `esc`
        // (T-1931). With none open the key is the page's own (T-2029).
        if code == KeyCode::Tab && mods.is_empty() {
            if let Some(full) = self.sheet_hand().map(|(s, _)| s.full) {
                // No pick crosses the trip, either way (T-1786).
                self.let_go_hand_picks();
                if let Some(s) = self.answers.sheet.as_mut() {
                    s.full = !full;
                }
                self.answers.lift.set(0);
                self.ctx_dirty();
                return Ok(true);
            }
        }
        if self.answers.sheet.is_some() {
            if self.sheet_hand().is_none() {
                // The hand is gone, with nothing of the person's in it.
                self.answers.sheet = None;
                return Ok(true);
            }
            // `?` shows the keys, as the footer offers, but where it is typed.
            let typing = self.sheet_hand().is_some_and(|(s, h)| Self::sheet_typing_live(s, h));
            if code == KeyCode::Char('?') && mods.is_empty() && !typing {
                self.help = true;
                return Ok(true);
            }
            // `]` outside a field folds the hand, its words kept, and goes
            // on to the page's `]`: the latest, leaving the hand (T-1963).
            if code == KeyCode::Char(']') && mods.is_empty() && !typing {
                self.sheet_back_to_page();
                self.ctx_dirty();
                return Ok(false);
            }
            // Every other key is the open hand's: nothing reaches the page.
            self.sheet_key(code, mods)?;
            if let Some((buffer, images)) =
                self.answers.sheet.as_mut().and_then(Sheet::picture_field)
            {
                images.retain(|i| buffer.as_str().contains(&image_paste::marker(i)));
            }
            return Ok(true);
        }
        let shift_enter = code == KeyCode::Enter && mods == KeyModifiers::SHIFT;
        // Enter on a hand with nothing left to answer opens it to read
        // (T-1884) only where it holds a detail (T-2131).
        if code == KeyCode::Enter && mods.is_empty() && self.selected_hand(ticket).is_none() {
            if let Some(id) = self.reading_hand(ticket) {
                return Ok(self.open_whole(ticket, &id) || self.open_hand_reader(ticket, id));
            }
        }
        let Some(id) = self.selected_hand(ticket).map(str::to_string) else {
            // A NEEDS YOU row whose hand waits on no one: Shift+Enter there
            // is the hand's, and inert, never the agent's ask field.
            return Ok(shift_enter && self.rail_hand().is_some());
        };
        let Some(h) = self.open_hand(&id).cloned() else { return Ok(false) };
        match code {
            KeyCode::Enter if mods.is_empty() => {
                // A plain hand the page does not show lets Enter through.
                if Self::opens(&h)
                    && !self.proposal_elsewhere(&h.id)
                    && h.ask.is_none()
                    && !self.hand_shows(ticket)
                {
                    return Ok(false);
                }
                if !self.open_whole(ticket, &id) {
                    self.open_hand_reader(ticket, id);
                }
                Ok(true)
            }
            KeyCode::Enter if shift_enter => {
                if !self.proposal_elsewhere(&h.id) {
                    self.open_clarify(&h, Back::Page);
                }
                self.ctx_dirty();
                Ok(true)
            }
            KeyCode::Char('X') if self.can_dismiss_proposal(ticket, &h) => {
                self.dismiss_proposal(ticket, &h)?;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Whether hand `h` has anything to open for: an answer to take, a
    /// recovery, or a live proposal waiting on its delivery.
    fn opens(h: &OpenHand) -> bool {
        Self::answerable(h) || Self::recovery(h) || (h.waiting() && super::proposals::live(h))
    }

    /// Whether Enter on hand `h` opens it where it is: a hand waiting on
    /// the person or holding their words, never another computer's
    /// proposal (N9), nor a plain hand the page does not show.
    fn opens_in_place(&self, ticket: Ulid, h: &OpenHand) -> bool {
        // A stranded hand opens to be lowered there (T-1962).
        (Self::opens(h) || self.can_lower_hand(ticket, h))
            && !self.proposal_elsewhere(&h.id)
            && !(h.ask.is_none() && !self.hand_shows(ticket))
    }

    /// Whether Enter may open the selected hand: it is on screen, or the
    /// full-screen page (T-2029) is about to bring it there.
    fn hand_shows(&self, ticket: Ulid) -> bool {
        self.page_full() || self.hand_visible(ticket)
    }

    /// Hand `id` opened where it is: one that takes an answer to answer,
    /// any other to read where it has a detail. True with nothing opened
    /// where there is nothing inside (T-2131) and for another computer's
    /// proposal (T-1573 N9); false where its record or detail is gone, whose
    /// words are the reader's.
    fn open_whole(&mut self, ticket: Ulid, id: &str) -> bool {
        if self.proposal_elsewhere(id) {
            return true;
        }
        if let Some(h) = self.open_hand(id).cloned() {
            if self.opens_in_place(ticket, &h) {
                self.open_in_place(&h);
                return true;
            }
            // Answered or lowered, and on its way to its agent.
            if !Self::answerable(&h) && !Self::recovery(&h) {
                // Without a detail the page already draws all of it.
                if has_detail(&h) {
                    self.open_to_read(ticket, &h);
                }
                return true;
            }
        }
        let closed = self.board.ticket(ticket).and_then(|t| {
            t.closed_hands.iter().rev().find(|c| c.hand.id == id).map(|c| c.hand.clone())
        });
        let Some(h) = closed else { return false };
        if !has_detail(&h) {
            return true;
        }
        if self.detail_gone(ticket, id).is_some() {
            return false;
        }
        self.open_to_read(ticket, &h);
        true
    }

    /// Hand `h` opened with nothing in it to send: answered, to read.
    fn open_to_read(&mut self, ticket: Ulid, h: &OpenHand) {
        self.answers.error.clear();
        if self.page_link.borrow().is_some() {
            self.let_go_link();
        }
        let mut s = Sheet::new(ticket, h, Step::Choose, (self.now)());
        s.closed = Some(String::new());
        s.read = true;
        self.install_sheet(s);
        self.move_hand(ticket, h, true);
        self.ctx_dirty();
    }

    /// Hand `h` opened where it is, its detail unfolding (T-1884).
    fn open_in_place(&mut self, h: &OpenHand) {
        self.open_sheet(h);
        if let Some(ticket) = self.ticket_page() {
            self.move_hand(ticket, h, true);
        }
        self.ctx_dirty();
    }

    fn sheet_key(&mut self, code: KeyCode, mods: KeyModifiers) -> Result<()> {
        let Some((s, h)) = self.sheet_hand().map(|(s, h)| (s.clone(), h.clone())) else {
            return Ok(());
        };
        let esc = matches!(code, KeyCode::Esc)
            || (mods == KeyModifiers::CONTROL && matches!(code, KeyCode::Char(']' | '5')));
        let shift_enter = code == KeyCode::Enter && mods == KeyModifiers::SHIFT;
        let newline = shift_enter || (code == KeyCode::Char('j') && mods == KeyModifiers::CONTROL);
        let typing = Self::sheet_typing_live(&s, &h);
        if typing && crate::keys::to_key_text(code, mods) == Some(Key::Ctrl('v')) {
            if self.ctx().answer_pictures {
                let mut sheet = s;
                let buffer = sheet.typing().expect("live typing sheet has an active field").clone();
                self.start_field_paste(Landing::Hand {
                    operation: sheet.operation,
                    scope: self.sheet_scope().expect("sheet_hand found the active sheet"),
                    step: sheet.step,
                    buffer,
                });
            }
            return Ok(());
        }
        if typing && crate::keys::to_key_text(code, mods) == Some(Key::Ctrl('g')) {
            self.hand_field_outside(s);
            return Ok(());
        }
        if self.pending_paste.as_ref().is_some_and(|p| {
            !p.timed_out
                && matches!(p.landing, Landing::Hand { operation, .. } if operation == s.operation)
        }) {
            if esc {
                self.pending_paste = None;
            } else if code == KeyCode::Enter {
                self.status = "clipboard read pending".into();
                return Ok(());
            }
        }
        // The option under the cursor, by its words: the note's owner.
        let cursor_words = match Self::change_item(&s) {
            // A proposal's note is its answer's, Approve's or Reject's (T-1871).
            Some(it) => Self::change_label(it).map(str::to_string),
            None => s.cursor_row(&self.sheet_rows(&s, &h)).map(|r| r.label.clone()),
        };
        // A detail longer than the room pages under the hand's head, the
        // field's keys too (T-1884), as the reader's do.
        if matches!(code, KeyCode::PageDown | KeyCode::PageUp)
            && s.note_edit.is_none()
            && self.page_detail(code == KeyCode::PageDown)
        {
            self.ctx_dirty();
            return Ok(());
        }
        let sh = self.answers.sheet.as_mut().expect("sheet_hand found the active sheet");
        // The note's field: one line.
        if s.note_edit.is_some() && typing {
            let buf = sh.note_edit.as_mut().expect("note editor is active");
            match (code, mods) {
                _ if esc => {
                    sh.note_edit = None;
                    sh.pictures.editing.clear();
                }
                (KeyCode::Enter, m) if m.is_empty() => {
                    let words = crate::text::one_line(buf.as_str()).trim().to_string();
                    if image_paste::pack(&words, &sh.pictures.editing).len() > NOTE_MAX {
                        self.answers.error =
                            format!("note including image references exceeds {NOTE_MAX} bytes");
                        return Ok(());
                    }
                    let mine = sh.note_on.is_none() || sh.note_on == cursor_words;
                    if !words.is_empty() {
                        // One note goes with one answer: written here, it is
                        // this option's.
                        sh.pictures.note = std::mem::take(&mut sh.pictures.editing);
                        sh.note = words;
                        sh.note_on = cursor_words.clone();
                    } else if mine {
                        // Emptied on its own option, it goes; another
                        // option's note is never erased from here.
                        sh.pictures.note.clear();
                        sh.note.clear();
                        sh.note_on = None;
                    }
                    sh.pictures.editing.clear();
                    sh.note_edit = None;
                    self.answers.error.clear();
                }
                _ => reply_edit_key(buf, code, mods),
            }
            self.ctx_dirty();
            return Ok(());
        }
        // The text fields: the person's words alone.
        if typing {
            if esc {
                self.sheet_back();
                self.ctx_dirty();
                return Ok(());
            }
            // An empty written answer's Shift+Enter asks the agent first.
            if shift_enter && s.step == Step::Write && s.field.as_str().trim().is_empty() {
                self.open_clarify(&h, Back::Write);
                self.ctx_dirty();
                return Ok(());
            }
            let wrap = self.answers.wrap.get();
            let buf = sh.typing().expect("live sheet has a text field");
            match (code, mods) {
                _ if newline => buf.newline(),
                (KeyCode::Enter, m) if m.is_empty() => {
                    let words = buf.as_str().trim_end().to_string();
                    if words.trim().is_empty() {
                        return Ok(());
                    }
                    let kind = match s.step {
                        Step::Clarify(_) => "clarify",
                        _ => "answer",
                    };
                    self.send_answer(AnswerInput {
                        id: h.id.clone(),
                        revision: h.revision,
                        kind: kind.into(),
                        text: words,
                        note: None,
                    });
                }
                (KeyCode::Up, _) => {
                    buf.up(wrap);
                }
                (KeyCode::Down, _) => {
                    buf.down(wrap);
                }
                _ => reply_edit_key(buf, code, mods),
            }
            self.ctx_dirty();
            return Ok(());
        }
        // A proposal's rows are its own (T-1573 S3).
        if Self::change_live(&s, &h) {
            return self.change_key(code, mods);
        }
        // The rows.
        let rows = self.sheet_rows(&s, &h);
        let n = rows.len().max(1);
        // Its stops: the links, then a step's command (T-1884).
        let stops = self.sheet_stops(&h);
        let links: Vec<String> = stops
            .iter()
            .map(|s| match s {
                super::hand_open::Stop::Link(url) => url.clone(),
                super::hand_open::Stop::Command(_) => String::new(),
            })
            .collect();
        let picked = s.link.and_then(|i| stops.get(i)).cloned();
        let plain = mods.is_empty() || mods == KeyModifiers::SHIFT;
        let live = s.closed.is_none() && s.revision == h.revision;
        // `j`/`k` scroll a detail longer than the room; the arrows choose.
        if mods.is_empty()
            && matches!(code, KeyCode::Char('j' | 'k'))
            && self.scroll_detail(code == KeyCode::Char('j'))
        {
            self.ctx_dirty();
            return Ok(());
        }
        let sh = self.answers.sheet.as_mut().expect("sheet_hand found the active sheet");
        match code {
            KeyCode::Char('n' | 'p') if mods == KeyModifiers::CONTROL && !stops.is_empty() => {
                let up = code == KeyCode::Char('p');
                sh.link = walk_stop(sh.link, stops.len(), up);
            }
            // The picked link's `c` copies it, as a pick's does anywhere, and
            // a picked command comes whole, drawn cut or not: its row flashes
            // and the pick lets go, so Enter answers the step again, as the
            // approved motion has it (T-1884). With none picked, the
            // person's words that outlived the hand.
            KeyCode::Char('c') if mods.is_empty() => {
                if let Some(super::hand_open::Stop::Command(command)) = &picked {
                    sh.link = None;
                    self.status = self.copy("command", command);
                    self.answers.open.copied = Some((self.now)());
                    self.ctx_dirty();
                } else if let Some(super::hand_open::Stop::Link(url)) = &picked {
                    self.status = self.copy("link", url);
                } else if let Some(words) = Self::read_answer(&s, &h) {
                    self.status = self.copy("your answer", &words);
                } else if Self::sheet_stale(&s, &h) {
                    let mut words = s.words();
                    if words.is_empty() {
                        words =
                            h.responses.last().map(|r| vec![r.text.clone()]).unwrap_or_default();
                    }
                    self.status = self.copy("your words", &words.join("\n"));
                }
            }
            // A picked command is the person's to run: Enter does nothing.
            KeyCode::Enter
                if mods.is_empty()
                    && matches!(picked, Some(super::hand_open::Stop::Command(_))) => {}
            KeyCode::Enter if s.link.is_some() && mods.is_empty() => {
                if let Some(url) = s.link.and_then(|i| links.get(i)) {
                    self.open_outside(url.clone());
                }
                if let Some(sh) = self.answers.sheet.as_mut() {
                    sh.link = None;
                }
            }
            _ if esc => {
                if s.link.is_some() {
                    sh.link = None;
                } else {
                    self.sheet_back();
                }
            }
            KeyCode::Enter if shift_enter => {
                if live {
                    self.open_clarify(&h, Back::Choose);
                }
            }
            KeyCode::Down | KeyCode::Char('j') if plain => {
                sh.cursor = (sh.cursor + 1).min(n - 1);
                sh.armed = false;
            }
            KeyCode::Up | KeyCode::Char('k') if plain => {
                sh.cursor = sh.cursor.saturating_sub(1);
                sh.armed = false;
            }
            KeyCode::Enter if mods.is_empty() => {
                if let Some(row) = s.cursor_row(&rows) {
                    self.act_row(row.act.clone(), Some(code))?;
                }
            }
            KeyCode::Char(d @ '1'..='9') if plain && s.step == Step::Choose => {
                let i = d as usize - '1' as usize;
                if let Some(row) = rows.iter().find(|r| r.digit == Some(i + 1)) {
                    if let Some(sh) = self.answers.sheet.as_mut() {
                        sh.cursor = i;
                    }
                    self.act_row(row.act.clone(), Some(code))?;
                }
            }
            KeyCode::Char('n') if mods.is_empty() && Self::note_row(&s, &h, &rows) => {
                // The field opens on this option's note, or on a note no
                // option of this revision holds; never on another option's.
                let held = s.note_on.as_ref().is_some_and(|w| rows.iter().any(|r| &r.label == w));
                if let Some(sh) = self.answers.sheet.as_mut() {
                    let seed = if !held || sh.note_on == cursor_words {
                        sh.note.clone()
                    } else {
                        String::new()
                    };
                    sh.pictures.editing =
                        if seed.is_empty() { Vec::new() } else { sh.pictures.note.clone() };
                    sh.note_edit = Some(EditBuffer::from_text(seed, NOTE_MAX));
                    // A key the pick does not take is the hand's, as the
                    // page's LINK scope passes one to its surface; the note
                    // field is drawn on its row, so the pick lets go (T-1884).
                    sh.link = None;
                }
            }
            _ => {}
        }
        self.ctx_dirty();
        Ok(())
    }

    /// The hands the page's `→ latest ask` rows lead to, in the order the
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

    /// A click on an open hand's row: the cursor goes there and the row
    /// acts.
    pub(crate) fn point_answer(&mut self, row: usize) -> Result<bool> {
        let Some((s, h)) = self.sheet_hand().map(|(s, h)| (s.clone(), h.clone())) else {
            return Ok(false);
        };
        // A field takes the keys: a click on a row neither sends nor drops
        // the words being written (T-1633).
        if Self::sheet_typing_live(&s, &h) {
            return Ok(false);
        }
        if Self::change_live(&s, &h) {
            return self.change_point(row);
        }
        let rows = self.sheet_rows(&s, &h);
        let Some(r) = rows.get(row).cloned() else { return Ok(false) };
        self.person(|app| {
            if let Some(sh) = app.answers.sheet.as_mut() {
                sh.cursor = row;
            }
            app.act_row(r.act, None)
        })
    }

    /// A click on the foot row's `ask … first` (T-1633): the question back,
    /// on every terminal.
    pub(crate) fn point_clarify(&mut self) -> Result<bool> {
        let open = self.sheet_hand().map(|(s, h)| (s.step, s.closed.is_some(), h.clone()));
        let lit = self.lit_ask().cloned();
        self.person(|app| {
            match (open, lit) {
                (Some((step, false, h)), _) => {
                    let back = match step {
                        Step::Write => Back::Write,
                        Step::Clarify(b) => b,
                        Step::Choose => Back::Choose,
                    };
                    app.open_clarify(&h, back);
                }
                (None, Some(h)) => app.open_clarify(&h, Back::Page),
                _ => {}
            }
            app.ctx_dirty();
            Ok(())
        })
    }
}
