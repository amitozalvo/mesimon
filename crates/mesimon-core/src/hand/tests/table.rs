//! The expected-outcome table: for each event and state class, what must
//! happen. Data, read top to bottom; the first row whose conditions all hold
//! is the answer, and an event no row answers is a failure.
//!
//! **This file is the tester's.** The model that writes the reducer does not
//! edit it; a rule it needs changed is raised. A reviewer's finding arrives
//! as a row here or as a script in `scripts.rs`.
//!
//! The three defaults the person was asked about each live in one place:
//! - how long a crown keeps a hand: `CROWN_IDLE_MS` and `CROWN_UNABLE_MS` in
//!   `hand.rs`, read by the rows `settle.idle_crown_loses_it` and
//!   `settle.unable_crown_loses_it`;
//! - an ask stays lit until answered or dismissed, a plain hand goes out by
//!   main's roads: the rows `take_up.ask_stays_lit` and
//!   `take_up.plain_hand_goes_out`;
//! - old Summary boxes hold nothing: no row here reads a note. An item
//!   exists only by `item.added`, which takes a text and whose it is, all a
//!   later import of boxes would supply.

use super::super::*;

/// The event kinds rows are grouped by. `Settle` and `Told` are each two
/// independent groups, applied one after the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum On {
    Raise,
    CrownLine,
    Pass,
    CrownLower,
    CrownAnswer,
    Answer,
    Undo,
    Commit,
    TakeUp,
    Dismiss,
    HandBack,
    SettleHand,
    SettleNews,
    SettleDebts,
    ToldHand,
    ToldDone,
    Submitted,
    Received,
    Resend,
    Arrived,
    Drop,
    ArchivePerson,
    ArchiveOther,
    ItemAdd,
    ItemTick,
    ItemUntick,
    ItemRemove,
    Import,
    Load,
    Witnessed,
}

/// A state class: one fact about the record, the event and the facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum C {
    Always,
    Not(&'static C),
    OffBoard,
    NoHand,
    /// The event names a token, and it is not the open hand's id and rev.
    TokenStale,
    WithCrown,
    /// The crown acting is not the one the hand is with.
    NotThisCrown,
    /// The crown acting is not the worn crown, or `crown_can_act` is false.
    ByCannotAct,
    /// The raise's key is the open hand's.
    KeyOpen,
    /// The raise's key is among the closed hands' kept keys.
    KeyClosed,
    /// `route()` of the raise's ask names a crown.
    RouteCrown,
    HasPending,
    /// Answer: the attempt is not the hand's next. Undo and Commit: it is
    /// not the pending one.
    AttemptStale,
    /// The timer fired with less than `UNDO_MS` of the daemon's own elapsed
    /// time. The wall clock is not read.
    Early,
    /// The hand carries no ask.
    Plain,
    /// The answer does not fit the hand's ask (for a plain hand: is not
    /// words).
    BadValue,
    /// "Crown decides" would not be offered (the pending answer aside).
    NotOffered,
    ClockBeforeSince,
    /// The crown has had it `CROWN_IDLE_MS`.
    Idle,
    /// `route()` still names the crown it is with.
    Able,
    UnableUnmarked,
    PassClaimLost,
    WorkerParked,
    CrownClaims,
    /// Unable for under `CROWN_UNABLE_MS`.
    UnableUnderMinute,
    CrownWorn,
    /// A sentence that names no hand.
    NamesNoHand,
    /// The session is not, now, the conversation of the crown it is with.
    NotHoldersSession,
    DoneUnknown,
    DebtSubmitted,
    /// The receipt's session is not the one the debt names.
    ReceiptFromOther,
    /// The ticket's worker now is not the one the debt names.
    Gone,
    /// The debt is neither unconfirmed nor meant for a conversation that is
    /// gone.
    NeedsNoKey,
    NoWorker,
    /// The resend names a recipient that is not the ticket's worker now,
    /// none included on either side.
    RecipientNotShown,
    /// The act names a debt the record holds under another revision or for
    /// another conversation.
    DebtStale,
    /// A submission is stamped later than now: the clock was set back.
    SubmissionAhead,
    /// An open hand, or a debt that was submitted or has lost its
    /// conversation.
    Unfinished,
    OpenItems,
    /// No hand, no open item, no submitted debt: nothing to name.
    NothingToConfirm,
    /// The archive names exactly what would be shown now.
    ShownCurrent,
    /// First press, as opposed to confirming an earlier refusal.
    NoConfirmation,
    ItemUnknown,
    /// The add names an id an item on the ticket already has.
    ItemIdKnown,
    /// An agent acting on the person's item.
    ItemNotYours,
    ItemDone,
}

/// The refusals a row can expect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum R {
    OffBoard,
    Stale,
    NotYours,
    CrownCannotAct,
    Pending,
    NothingPending,
    TooEarly,
    NoAsk,
    HasAsk,
    BadValue,
    NotOffered,
    Unknown,
    Duplicate,
    AlreadySubmitted,
    NotSubmitted,
    WrongSession,
    WorkerParked,
    NotUnconfirmed,
    NoWorker,
    Unfinished,
    OpenItems,
    /// `Refusal::Confirm` carrying what would be shown now.
    Confirm,
}

/// Where an owed outcome's words come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Words {
    None,
    /// The event's answer, rendered against the ask, or its words.
    Event,
    Pending,
}

/// One expected change. Each reads the record as it was before the event
/// and writes the expected record; a list is applied in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum D {
    /// A worker's new hand, routed now. Any open hand is replaced: its key
    /// is kept and its words become `replaced`.
    NewHand,
    /// The crown's own line: the person's, the ticket's worker named now.
    NewLine,
    /// To the person, the pass remembered.
    Passed,
    /// To the person, every crown mark cleared.
    ToPerson,
    /// Back to the crown that passed it, untold, marked returned.
    HandedBack,
    ForgetPass,
    /// To whoever `route()` names now.
    ToRoute,
    /// The hand ends; its key is kept. Nothing when there is no hand.
    End(Ended),
    /// A closed-hand entry, kept only if it owes something. `worker`: the
    /// answer is owed to the hand's named conversation, if it has one.
    /// `crown`: owed to the worn crown if it claims the ticket, or if the
    /// hand was that crown's own line. Nothing when there is no hand.
    Owe {
        ended: Ended,
        by: Closer,
        words: Words,
        worker: bool,
        crown: bool,
    },
    SetPending,
    ClearPending,
    MarkUnable,
    ClearUnable,
    /// `told` becomes the session.
    Tell,
    /// The named closed hands are no longer owed to the crown, if the
    /// session is the worn crown's conversation now.
    AckDone,
    /// The same, for a crown with no claim on the ticket: only the answers
    /// to its own lines, among those named.
    AckOwnLine,
    /// No crown is worn: nothing is owed to one.
    DropCrownNews,
    DebtSubmit,
    DebtClear,
    /// Unsent again and marked a repeat if it had been sent; addressed to
    /// the recipient the resend names, which the row above has checked is
    /// the ticket's worker now.
    DebtAgain,
    /// Every submitted, unresolved debt is dropped.
    DropSubmittedDebts,
    /// A submission stamped later than now is stamped now: its 30 seconds
    /// run from here.
    RestampAhead,
    ItemPush,
    ItemSet(bool),
    ItemDrop,
    /// A hand from main's ledger: the person's, lit, `legacy`.
    ImportHand,
    /// A load: nothing stays pending; a hand read without an id gets one
    /// and is `legacy`.
    LoadFix,
    ReceiptFresh,
    ReceiptSame,
    ReceiptEnded,
    Archived,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    Refuse(R),
    /// Accepted; these changes, in order. Empty: nothing changes.
    Do(&'static [D]),
}

pub struct Row {
    pub name: &'static str,
    pub on: On,
    pub when: &'static [C],
    pub then: Then,
}

const SAME: Then = Then::Do(&[]);

const fn row(name: &'static str, on: On, when: &'static [C], then: Then) -> Row {
    Row { name, on, when, then }
}

use Then::{Do, Refuse};

pub static ROWS: &[Row] = &[
    // ---- a worker raises ----
    row("raise.off_board", On::Raise, &[C::OffBoard], Refuse(R::OffBoard)),
    row("raise.retry_of_open_hand", On::Raise, &[C::KeyOpen], Do(&[D::ReceiptSame])),
    row("raise.retry_of_closed_hand", On::Raise, &[C::KeyClosed], Do(&[D::ReceiptEnded])),
    row("raise.new_hand_to_crown", On::Raise, &[C::RouteCrown], Do(&[D::NewHand, D::ReceiptFresh])),
    row("raise.new_hand_to_person", On::Raise, &[C::Always], Do(&[D::NewHand, D::ReceiptFresh])),
    // ---- the crown's own line ----
    row("line.off_board", On::CrownLine, &[C::OffBoard], Refuse(R::OffBoard)),
    row("line.crown_cannot_act", On::CrownLine, &[C::ByCannotAct], Refuse(R::CrownCannotAct)),
    row("line.retry_of_open_hand", On::CrownLine, &[C::KeyOpen], Do(&[D::ReceiptSame])),
    row("line.retry_of_closed_hand", On::CrownLine, &[C::KeyClosed], Do(&[D::ReceiptEnded])),
    row("line.new", On::CrownLine, &[C::Always], Do(&[D::NewLine, D::ReceiptFresh])),
    // ---- the crown passes ----
    row("pass.stale", On::Pass, &[C::TokenStale], Refuse(R::Stale)),
    row("pass.persons_hand", On::Pass, &[C::Not(&C::WithCrown)], Refuse(R::NotYours)),
    row("pass.another_crowns", On::Pass, &[C::NotThisCrown], Refuse(R::NotYours)),
    row("pass.crown_cannot_act", On::Pass, &[C::ByCannotAct], Refuse(R::CrownCannotAct)),
    row("pass.to_person", On::Pass, &[C::Always], Do(&[D::Passed])),
    // ---- the crown lowers ----
    row("lower.stale", On::CrownLower, &[C::TokenStale], Refuse(R::Stale)),
    row("lower.persons_hand", On::CrownLower, &[C::Not(&C::WithCrown)], Refuse(R::NotYours)),
    row("lower.another_crowns", On::CrownLower, &[C::NotThisCrown], Refuse(R::NotYours)),
    row("lower.crown_cannot_act", On::CrownLower, &[C::ByCannotAct], Refuse(R::CrownCannotAct)),
    row(
        "lower.an_ask_is_answered_or_passed",
        On::CrownLower,
        &[C::Not(&C::Plain)],
        Refuse(R::HasAsk),
    ),
    row("lower.ends", On::CrownLower, &[C::Always], Do(&[D::End(Ended::Lowered)])),
    // ---- the crown answers ----
    row("crown_answer.stale", On::CrownAnswer, &[C::TokenStale], Refuse(R::Stale)),
    row(
        "crown_answer.persons_hand",
        On::CrownAnswer,
        &[C::Not(&C::WithCrown)],
        Refuse(R::NotYours),
    ),
    row("crown_answer.another_crowns", On::CrownAnswer, &[C::NotThisCrown], Refuse(R::NotYours)),
    row(
        "crown_answer.crown_cannot_act",
        On::CrownAnswer,
        &[C::ByCannotAct],
        Refuse(R::CrownCannotAct),
    ),
    row("crown_answer.bad_value", On::CrownAnswer, &[C::BadValue], Refuse(R::BadValue)),
    row(
        "crown_answer.ends_and_owes_worker",
        On::CrownAnswer,
        &[C::Always],
        Do(&[
            D::Owe {
                ended: Ended::Answered,
                by: Closer::Crown,
                words: Words::Event,
                worker: true,
                crown: false,
            },
            D::End(Ended::Answered),
        ]),
    ),
    // ---- the person answers: pending first, committed by the board ----
    row("answer.stale", On::Answer, &[C::TokenStale], Refuse(R::Stale)),
    row("answer.crowns_hand", On::Answer, &[C::WithCrown], Refuse(R::NotYours)),
    row("answer.replayed_attempt", On::Answer, &[C::AttemptStale], Refuse(R::Stale)),
    row("answer.one_pending_at_a_time", On::Answer, &[C::HasPending], Refuse(R::Pending)),
    row("answer.plain_hand_has_no_ask", On::Answer, &[C::Plain], Refuse(R::NoAsk)),
    row("answer.bad_value", On::Answer, &[C::BadValue], Refuse(R::BadValue)),
    row("answer.pending", On::Answer, &[C::Always], Do(&[D::SetPending])),
    row("undo.stale", On::Undo, &[C::TokenStale], Refuse(R::Stale)),
    row("undo.nothing_pending", On::Undo, &[C::Not(&C::HasPending)], Refuse(R::NothingPending)),
    row("undo.another_attempt", On::Undo, &[C::AttemptStale], Refuse(R::Stale)),
    row("undo.clears", On::Undo, &[C::Always], Do(&[D::ClearPending])),
    row("commit.stale", On::Commit, &[C::TokenStale], Refuse(R::Stale)),
    row("commit.nothing_pending", On::Commit, &[C::Not(&C::HasPending)], Refuse(R::NothingPending)),
    row("commit.another_attempt", On::Commit, &[C::AttemptStale], Refuse(R::Stale)),
    row("commit.inside_the_undo_window", On::Commit, &[C::Early], Refuse(R::TooEarly)),
    row(
        "commit.ends_and_owes",
        On::Commit,
        &[C::Always],
        Do(&[
            D::Owe {
                ended: Ended::Answered,
                by: Closer::Person,
                words: Words::Pending,
                worker: true,
                crown: true,
            },
            D::End(Ended::Answered),
        ]),
    ),
    // ---- the person takes a plain hand up, by a road that is a command ----
    row("take_up.stale", On::TakeUp, &[C::TokenStale], Refuse(R::Stale)),
    row("take_up.crowns_hand", On::TakeUp, &[C::WithCrown], Refuse(R::NotYours)),
    row("take_up.answer_pending", On::TakeUp, &[C::HasPending], Refuse(R::Pending)),
    row("take_up.ask_stays_lit", On::TakeUp, &[C::Not(&C::Plain)], Refuse(R::HasAsk)),
    row(
        "take_up.plain_hand_goes_out",
        On::TakeUp,
        &[C::Always],
        Do(&[
            D::Owe {
                ended: Ended::TakenUp,
                by: Closer::Person,
                words: Words::Event,
                worker: false,
                crown: true,
            },
            D::End(Ended::TakenUp),
        ]),
    ),
    row("dismiss.stale", On::Dismiss, &[C::TokenStale], Refuse(R::Stale)),
    row("dismiss.crowns_hand", On::Dismiss, &[C::WithCrown], Refuse(R::NotYours)),
    row("dismiss.answer_pending", On::Dismiss, &[C::HasPending], Refuse(R::Pending)),
    row(
        "dismiss.ends",
        On::Dismiss,
        &[C::Always],
        Do(&[
            D::Owe {
                ended: Ended::Dismissed,
                by: Closer::Person,
                words: Words::None,
                worker: false,
                crown: true,
            },
            D::End(Ended::Dismissed),
        ]),
    ),
    // ---- crown decides: a pending answer wins until it is undone ----
    row("hand_back.stale", On::HandBack, &[C::TokenStale], Refuse(R::Stale)),
    row("hand_back.crowns_hand", On::HandBack, &[C::WithCrown], Refuse(R::NotYours)),
    row("hand_back.answer_pending_wins", On::HandBack, &[C::HasPending], Refuse(R::Pending)),
    row("hand_back.not_offered", On::HandBack, &[C::NotOffered], Refuse(R::NotOffered)),
    row("hand_back.to_crown", On::HandBack, &[C::Always], Do(&[D::HandedBack])),
    // ---- the board settles a hand that is with a crown ----
    row("settle.no_hand", On::SettleHand, &[C::NoHand], SAME),
    row("settle.pass_claim_lost", On::SettleHand, &[C::PassClaimLost], Do(&[D::ForgetPass])),
    row("settle.persons_hand_stays", On::SettleHand, &[C::Not(&C::WithCrown)], SAME),
    row(
        "settle.clock_before_it_was_given",
        On::SettleHand,
        &[C::ClockBeforeSince],
        Do(&[D::ToPerson]),
    ),
    row("settle.idle_crown_loses_it", On::SettleHand, &[C::Idle], Do(&[D::ToPerson])),
    row("settle.able", On::SettleHand, &[C::Able, C::UnableUnmarked], SAME),
    row("settle.able_again", On::SettleHand, &[C::Able], Do(&[D::ClearUnable])),
    row("settle.unable_first_seen", On::SettleHand, &[C::UnableUnmarked], Do(&[D::MarkUnable])),
    row("settle.unable_inside_its_minute", On::SettleHand, &[C::UnableUnderMinute], SAME),
    row("settle.unable_crown_loses_it", On::SettleHand, &[C::Always], Do(&[D::ToRoute])),
    row("settle.news_waits_for_the_crown", On::SettleNews, &[C::CrownWorn], SAME),
    row("settle.no_crown_no_news", On::SettleNews, &[C::Always], Do(&[D::DropCrownNews])),
    row(
        "settle.submissions_are_not_ahead_of_the_clock",
        On::SettleDebts,
        &[C::Not(&C::SubmissionAhead)],
        SAME,
    ),
    row(
        "settle.restamps_a_submission_the_clock_fell_behind",
        On::SettleDebts,
        &[C::Always],
        Do(&[D::RestampAhead]),
    ),
    // ---- a crown sentence was received ----
    row("told.names_no_hand", On::ToldHand, &[C::NamesNoHand], SAME),
    row("told.stale_token_marks_nothing", On::ToldHand, &[C::TokenStale], SAME),
    row("told.not_the_holders_conversation", On::ToldHand, &[C::NotHoldersSession], SAME),
    row("told.marks_the_named_hand", On::ToldHand, &[C::Always], Do(&[D::Tell])),
    row(
        "told.no_claim_acks_only_its_own_line",
        On::ToldDone,
        &[C::Not(&C::CrownClaims)],
        Do(&[D::AckOwnLine]),
    ),
    row("told.acknowledges_named_news", On::ToldDone, &[C::Always], Do(&[D::AckDone])),
    // ---- what is owed to a worker ----
    row("submitted.unknown", On::Submitted, &[C::DoneUnknown], Refuse(R::Unknown)),
    row("submitted.not_the_debt_as_selected", On::Submitted, &[C::DebtStale], Refuse(R::Stale)),
    row("submitted.archived_waits_for_restore", On::Submitted, &[C::OffBoard], Refuse(R::OffBoard)),
    row(
        "submitted.parked_waits_for_wake",
        On::Submitted,
        &[C::WorkerParked],
        Refuse(R::WorkerParked),
    ),
    row("submitted.once", On::Submitted, &[C::DebtSubmitted], Refuse(R::AlreadySubmitted)),
    row(
        "submitted.not_to_another_conversation",
        On::Submitted,
        &[C::Gone],
        Refuse(R::WrongSession),
    ),
    row("submitted.saved_before_sending", On::Submitted, &[C::Always], Do(&[D::DebtSubmit])),
    row("received.unknown", On::Received, &[C::DoneUnknown], Refuse(R::Unknown)),
    row("received.never_sent", On::Received, &[C::Not(&C::DebtSubmitted)], Refuse(R::NotSubmitted)),
    row(
        "received.from_another_conversation",
        On::Received,
        &[C::ReceiptFromOther],
        Refuse(R::WrongSession),
    ),
    row("received.clears", On::Received, &[C::Always], Do(&[D::DebtClear])),
    row("resend.unknown", On::Resend, &[C::DoneUnknown], Refuse(R::Unknown)),
    row("resend.not_the_debt_as_drawn", On::Resend, &[C::DebtStale], Refuse(R::Stale)),
    row("resend.needs_no_key", On::Resend, &[C::NeedsNoKey], Refuse(R::NotUnconfirmed)),
    row(
        "resend.recipient_is_not_the_one_shown",
        On::Resend,
        &[C::RecipientNotShown],
        Refuse(R::Stale),
    ),
    row("resend.nobody_to_send_to", On::Resend, &[C::NoWorker], Refuse(R::NoWorker)),
    row("resend.unsent_again", On::Resend, &[C::Always], Do(&[D::DebtAgain])),
    row("arrived.unknown", On::Arrived, &[C::DoneUnknown], Refuse(R::Unknown)),
    row("arrived.not_the_debt_as_drawn", On::Arrived, &[C::DebtStale], Refuse(R::Stale)),
    row("arrived.never_sent", On::Arrived, &[C::Not(&C::DebtSubmitted)], Refuse(R::NotSubmitted)),
    row("arrived.needs_no_key", On::Arrived, &[C::NeedsNoKey], Refuse(R::NotUnconfirmed)),
    row("arrived.clears", On::Arrived, &[C::Always], Do(&[D::DebtClear])),
    row("drop.unknown", On::Drop, &[C::DoneUnknown], Refuse(R::Unknown)),
    row("drop.not_the_debt_as_drawn", On::Drop, &[C::DebtStale], Refuse(R::Stale)),
    row("drop.needs_no_key", On::Drop, &[C::NeedsNoKey], Refuse(R::NotUnconfirmed)),
    row("drop.clears", On::Drop, &[C::Always], Do(&[D::DebtClear])),
    // ---- archive ----
    row("archive.off_board", On::ArchivePerson, &[C::OffBoard], Refuse(R::OffBoard)),
    row("archive.wait_or_undo", On::ArchivePerson, &[C::HasPending], Refuse(R::Pending)),
    row(
        "archive.nothing_to_name",
        On::ArchivePerson,
        &[C::NothingToConfirm, C::NoConfirmation],
        Do(&[D::Archived]),
    ),
    row(
        "archive.names_what_is_dropped",
        On::ArchivePerson,
        &[C::Not(&C::ShownCurrent)],
        Refuse(R::Confirm),
    ),
    row(
        "archive.persons_confirmed",
        On::ArchivePerson,
        &[C::Always],
        Do(&[
            D::Owe {
                ended: Ended::Archived,
                by: Closer::Person,
                words: Words::None,
                worker: false,
                crown: true,
            },
            D::End(Ended::Archived),
            D::DropSubmittedDebts,
            D::Archived,
        ]),
    ),
    row("archive.others_off_board", On::ArchiveOther, &[C::OffBoard], Refuse(R::OffBoard)),
    row(
        "archive.others_skip_unfinished",
        On::ArchiveOther,
        &[C::Unfinished],
        Refuse(R::Unfinished),
    ),
    row("archive.others_held_by_items", On::ArchiveOther, &[C::OpenItems], Refuse(R::OpenItems)),
    row("archive.others", On::ArchiveOther, &[C::Always], Do(&[D::Archived])),
    // ---- items ----
    // Items on a ticket that is off the board: PROVISIONAL until slice 6, and
    // decided in this one place. An add is refused, as a raise is. A tick, an
    // untick and a remove are accepted as on the board (no row below reads
    // `OffBoard`), and light nothing: no item is ever a reason in the view.
    row("item.add_off_board", On::ItemAdd, &[C::OffBoard], Refuse(R::OffBoard)),
    row("item.add_known_id", On::ItemAdd, &[C::ItemIdKnown], Refuse(R::Duplicate)),
    row("item.added", On::ItemAdd, &[C::Always], Do(&[D::ItemPush])),
    row("item.tick_unknown", On::ItemTick, &[C::ItemUnknown], Refuse(R::Unknown)),
    row("item.tick_persons_by_agent", On::ItemTick, &[C::ItemNotYours], Refuse(R::NotYours)),
    row("item.tick_already", On::ItemTick, &[C::ItemDone], SAME),
    row("item.ticked", On::ItemTick, &[C::Always], Do(&[D::ItemSet(true)])),
    row("item.untick_unknown", On::ItemUntick, &[C::ItemUnknown], Refuse(R::Unknown)),
    row("item.untick_persons_by_agent", On::ItemUntick, &[C::ItemNotYours], Refuse(R::NotYours)),
    row("item.untick_already", On::ItemUntick, &[C::Not(&C::ItemDone)], SAME),
    row("item.unticked", On::ItemUntick, &[C::Always], Do(&[D::ItemSet(false)])),
    row("item.remove_unknown", On::ItemRemove, &[C::ItemUnknown], Refuse(R::Unknown)),
    row("item.remove_persons_by_agent", On::ItemRemove, &[C::ItemNotYours], Refuse(R::NotYours)),
    row("item.removed", On::ItemRemove, &[C::Always], Do(&[D::ItemDrop])),
    // ---- the upgrade's import, a load, and what is not an event ----
    row("import.off_board", On::Import, &[C::OffBoard], SAME),
    row("import.ticket_already_has_a_hand", On::Import, &[C::Not(&C::NoHand)], SAME),
    row("import.as_the_persons", On::Import, &[C::Always], Do(&[D::ImportHand])),
    row("load.clears_pending_and_names_old_hands", On::Load, &[C::Always], Do(&[D::LoadFix])),
    row("witnessed.changes_nothing", On::Witnessed, &[C::Always], SAME),
];

// ---------------------------------------------------------------------------
// The reading of the table. Mechanical: conditions are single facts, changes
// are single writes. No rule lives below that a row does not name.
// ---------------------------------------------------------------------------

struct Ctx<'a> {
    h: &'a Hands,
    ev: &'a Event,
    env: &'a Env,
}

fn groups(ev: &Event) -> &'static [On] {
    match ev {
        Event::Raise { .. } => &[On::Raise],
        Event::CrownLine { .. } => &[On::CrownLine],
        Event::Pass { .. } => &[On::Pass],
        Event::CrownLower { .. } => &[On::CrownLower],
        Event::CrownAnswer { .. } => &[On::CrownAnswer],
        Event::Answer { .. } => &[On::Answer],
        Event::Undo { .. } => &[On::Undo],
        Event::Commit { .. } => &[On::Commit],
        Event::TakeUp { .. } => &[On::TakeUp],
        Event::Dismiss { .. } => &[On::Dismiss],
        Event::HandBack { .. } => &[On::HandBack],
        Event::Settle => &[On::SettleHand, On::SettleNews, On::SettleDebts],
        Event::Told { .. } => &[On::ToldHand, On::ToldDone],
        Event::Submitted { .. } => &[On::Submitted],
        Event::Received { .. } => &[On::Received],
        Event::Resend { .. } => &[On::Resend],
        Event::Arrived { .. } => &[On::Arrived],
        Event::Drop { .. } => &[On::Drop],
        Event::Archive { by: Archiver::Person, .. } => &[On::ArchivePerson],
        Event::Archive { .. } => &[On::ArchiveOther],
        Event::ItemAdd { .. } => &[On::ItemAdd],
        Event::ItemTick { .. } => &[On::ItemTick],
        Event::ItemUntick { .. } => &[On::ItemUntick],
        Event::ItemRemove { .. } => &[On::ItemRemove],
        Event::Import { .. } => &[On::Import],
        Event::Load { .. } => &[On::Load],
        Event::Witnessed(_) => &[On::Witnessed],
    }
}

/// The words an answer becomes against an ask, or none if it does not fit.
/// A plain hand takes words only.
pub fn fits(ask: Option<&Ask>, answer: &Answer) -> Option<String> {
    let text = |s: &String| (!s.trim().is_empty()).then(|| s.clone());
    match (ask.map(|a| a.kind), answer) {
        (None, Answer::Text(s)) => text(s),
        (Some(AskKind::YesNo), Answer::Yes) => Some("yes".into()),
        (Some(AskKind::YesNo), Answer::No) => Some("no".into()),
        (Some(AskKind::Pick), Answer::Pick(i)) => {
            ask.and_then(|a| a.options.get(*i as usize)).cloned()
        }
        (Some(AskKind::Text), Answer::Text(s)) => text(s),
        (Some(AskKind::Tick), Answer::Done) => Some("done".into()),
        _ => None,
    }
}

/// "Crown decides" is offered: a worker's hand the crown passed, to the
/// person, nothing pending, and the crown that passed it still the one
/// `route()` names.
pub fn offered(h: &Raised, env: &Env) -> bool {
    h.to == HandTo::Person && !h.crown_line && h.pending.is_none() && back_target(h, env)
}

/// Once per hand: a hand the person already handed back offers no second.
fn back_target(h: &Raised, env: &Env) -> bool {
    !h.back_spent
        && h.passed_by.is_some()
        && route(h.ask.as_ref(), env) == (HandTo::Crown, h.passed_by)
}

/// Submitted `UNCONFIRMED_MS` ago or more, by a clock that has not been set
/// back behind the submission. One stamped later than now is not
/// unconfirmed; the settle that sees it re-stamps it.
fn unconfirmed(d: &Debt, env: &Env) -> bool {
    d.submitted_at.is_some_and(|t| env.now >= t && env.now - t >= UNCONFIRMED_MS)
}

fn gone(d: &Debt, env: &Env) -> bool {
    env.worker != Some(d.session)
}

/// Unfinished business: an open hand, or a debt that was submitted or has
/// lost its conversation. The first thing a bulk or crown archive is
/// refused for.
pub fn unfinished(h: &Hands, env: &Env) -> bool {
    h.raised.is_some()
        || h.hand_done
            .iter()
            .filter_map(|d| d.owe_worker.as_ref())
            .any(|w| w.submitted_at.is_some() || gone(w, env))
}

pub fn open_items(h: &Hands) -> Vec<String> {
    h.items.iter().filter(|i| i.done_at.is_none()).map(|i| i.id.clone()).collect()
}

/// The ticket holds an archive: exactly when a bulk or crown archive is
/// refused. The one predicate the view shows.
pub fn holds_archive(h: &Hands, env: &Env) -> bool {
    unfinished(h, env) || !open_items(h).is_empty()
}

/// What the person's archive names, and so what its confirmation covers:
/// the hand, the items' revision, each debt it would drop and each unsent
/// answer it would keep for a conversation that is gone.
pub fn shown(h: &Hands, env: &Env) -> Shown {
    let debts = |pick: fn(&Debt, &Env) -> bool| -> Vec<DebtRef> {
        h.hand_done
            .iter()
            .filter(|d| d.owe_worker.as_ref().is_some_and(|w| pick(w, env)))
            .filter_map(Done::debt_ref)
            .collect()
    };
    Shown {
        hand: h.raised.as_ref().map(Raised::token),
        items_rev: h.items_rev,
        debts: debts(|w, _| w.submitted_at.is_some()),
        kept: debts(|w, env| w.submitted_at.is_none() && gone(w, env)),
    }
}

/// Main's stamp, `@<unix secs>`, in milliseconds; none if it does not parse
/// or is zero.
fn main_stamp_ms(at: &str) -> Option<u64> {
    at.strip_prefix('@')?.parse::<u64>().ok().filter(|s| *s > 0).map(|s| s * 1000)
}

impl Ctx<'_> {
    fn hand(&self) -> Option<&Raised> {
        self.h.raised.as_ref()
    }

    fn token(&self) -> Option<&Token> {
        match self.ev {
            Event::Pass { token, .. }
            | Event::CrownLower { token, .. }
            | Event::CrownAnswer { token, .. }
            | Event::Answer { token, .. }
            | Event::Undo { token, .. }
            | Event::Commit { token, .. }
            | Event::TakeUp { token, .. }
            | Event::Dismiss { token }
            | Event::HandBack { token } => Some(token),
            Event::Told { hand, .. } => hand.as_ref(),
            _ => None,
        }
    }

    fn by(&self) -> Option<Ulid> {
        match self.ev {
            Event::CrownLine { by, .. }
            | Event::Pass { by, .. }
            | Event::CrownLower { by, .. }
            | Event::CrownAnswer { by, .. } => Some(*by),
            _ => None,
        }
    }

    fn key(&self) -> Option<&String> {
        match self.ev {
            Event::Raise { key, .. } | Event::CrownLine { key, .. } => key.as_ref(),
            _ => None,
        }
    }

    /// The debt an act names as it was drawn or selected.
    fn debt_ref(&self) -> Option<&DebtRef> {
        match self.ev {
            Event::Submitted { debt }
            | Event::Resend { debt, .. }
            | Event::Arrived { debt }
            | Event::Drop { debt } => Some(debt),
            _ => None,
        }
    }

    fn done_id(&self) -> Option<&String> {
        match self.ev {
            Event::Received { done, .. } => Some(done),
            _ => self.debt_ref().map(|r| &r.done),
        }
    }

    /// The conversation a crown event says sent it.
    fn sender(&self) -> Option<Uuid> {
        match self.ev {
            Event::CrownLine { session, .. }
            | Event::Pass { session, .. }
            | Event::CrownLower { session, .. }
            | Event::CrownAnswer { session, .. } => Some(*session),
            _ => None,
        }
    }

    fn debt(&self) -> Option<&Debt> {
        let id = self.done_id()?;
        self.h.hand_done.iter().find(|d| &d.id == id)?.owe_worker.as_ref()
    }

    fn item(&self) -> Option<(&Item, ItemBy)> {
        let (id, by) = match self.ev {
            Event::ItemTick { id, by }
            | Event::ItemUntick { id, by }
            | Event::ItemRemove { id, by } => (id, *by),
            _ => return None,
        };
        self.h.items.iter().find(|i| &i.id == id).map(|i| (i, by))
    }

    fn answer_words(&self) -> Option<String> {
        match self.ev {
            Event::CrownAnswer { answer, .. } | Event::Answer { answer, .. } => {
                fits(self.hand().and_then(|h| h.ask.as_ref()), answer)
            }
            _ => None,
        }
    }

    fn holds(&self, c: &C) -> bool {
        let (h, env) = (self.hand(), self.env);
        match c {
            C::Always => true,
            C::Not(inner) => !self.holds(inner),
            C::OffBoard => !env.on_board,
            C::NoHand => h.is_none(),
            C::TokenStale => match (self.token(), h) {
                (Some(t), Some(h)) => t.id != h.id || t.rev != h.rev,
                (Some(_), None) => true,
                (None, _) => false,
            },
            C::WithCrown => h.is_some_and(|h| h.to == HandTo::Crown),
            C::NotThisCrown => h.is_some_and(|h| h.crown != self.by()),
            // The worn crown, its live conversation, and the one predicate.
            C::ByCannotAct => !env.crown.is_some_and(|c| {
                Some(c.ticket) == self.by() && c.session == self.sender() && crown_can_act(&c)
            }),
            C::KeyOpen => {
                self.key().is_some_and(|k| h.is_some_and(|h| !h.key.is_empty() && &h.key == k))
            }
            C::KeyClosed => {
                self.key().is_some_and(|k| self.h.closed_keys.iter().any(|c| &c.key == k))
            }
            C::RouteCrown => match self.ev {
                Event::Raise { ask, .. } => route(ask.as_ref(), env).0 == HandTo::Crown,
                _ => false,
            },
            C::HasPending => h.is_some_and(|h| h.pending.is_some()),
            C::AttemptStale => match (self.ev, h) {
                (Event::Answer { attempt, .. }, Some(h)) => *attempt != h.attempts,
                (Event::Undo { attempt, .. } | Event::Commit { attempt, .. }, Some(h)) => {
                    h.pending.as_ref().is_some_and(|p| p.attempt != *attempt)
                }
                _ => false,
            },
            C::Early => {
                matches!(self.ev, Event::Commit { elapsed_ms, .. } if *elapsed_ms < UNDO_MS)
            }
            C::Plain => h.is_some_and(|h| h.ask.is_none()),
            C::BadValue => self.answer_words().is_none(),
            C::NotOffered => {
                !h.is_some_and(|h| h.to == HandTo::Person && !h.crown_line && back_target(h, env))
            }
            C::ClockBeforeSince => h.is_some_and(|h| env.now < h.since),
            C::Idle => h.is_some_and(|h| env.now >= h.since && env.now - h.since >= CROWN_IDLE_MS),
            C::Able => h.is_some_and(|h| {
                h.to == HandTo::Crown && route(h.ask.as_ref(), env) == (HandTo::Crown, h.crown)
            }),
            C::PassClaimLost => h.and_then(|h| h.passed_by).is_some_and(|by| {
                !env.crown.is_some_and(|c| c.ticket == by && crown_claims(&c.terms))
            }),
            C::WorkerParked => env.worker_parked,
            C::CrownClaims => env.crown.is_some_and(|c| crown_claims(&c.terms)),
            C::UnableUnmarked => h.is_some_and(|h| h.unable_since.is_none()),
            C::UnableUnderMinute => h
                .and_then(|h| h.unable_since)
                .is_some_and(|t| env.now >= t && env.now - t < CROWN_UNABLE_MS),
            C::CrownWorn => env.crown.is_some(),
            C::NamesNoHand => matches!(self.ev, Event::Told { hand: None, .. }),
            C::NotHoldersSession => match (self.ev, h, &env.crown) {
                (Event::Told { session, .. }, Some(h), Some(c)) => {
                    h.crown != Some(c.ticket) || c.session != Some(*session)
                }
                _ => true,
            },
            C::DoneUnknown => self.debt().is_none(),
            C::DebtSubmitted => self.debt().is_some_and(|d| d.submitted_at.is_some()),
            C::ReceiptFromOther => match (self.ev, self.debt()) {
                (Event::Received { session, .. }, Some(d)) => d.session != *session,
                _ => false,
            },
            C::Gone => self.debt().is_some_and(|d| gone(d, env)),
            C::NeedsNoKey => self.debt().is_some_and(|d| !unconfirmed(d, env) && !gone(d, env)),
            C::NoWorker => env.worker.is_none(),
            C::RecipientNotShown => {
                matches!(self.ev, Event::Resend { to, .. } if env.worker != *to)
            }
            C::DebtStale => match (self.debt_ref(), self.debt()) {
                (Some(named), Some(d)) => named.rev != d.rev || named.to != d.session,
                _ => false,
            },
            C::SubmissionAhead => self
                .h
                .hand_done
                .iter()
                .filter_map(|d| d.owe_worker.as_ref()?.submitted_at)
                .any(|t| t > env.now),
            C::Unfinished => unfinished(self.h, env),
            C::OpenItems => !open_items(self.h).is_empty(),
            C::NothingToConfirm => {
                let s = shown(self.h, env);
                s.hand.is_none()
                    && s.debts.is_empty()
                    && s.kept.is_empty()
                    && open_items(self.h).is_empty()
            }
            C::NoConfirmation => matches!(self.ev, Event::Archive { shown: None, .. }),
            C::ShownCurrent => match self.ev {
                Event::Archive { shown: Some(s), .. } => *s == shown(self.h, env),
                _ => false,
            },
            C::ItemUnknown => self.item().is_none(),
            C::ItemIdKnown => match self.ev {
                Event::ItemAdd { id, .. } => self.h.items.iter().any(|i| &i.id == id),
                _ => false,
            },
            C::ItemNotYours => {
                self.item().is_some_and(|(i, by)| by == ItemBy::Agent && i.by == ItemBy::Person)
            }
            C::ItemDone => self.item().is_some_and(|(i, _)| i.done_at.is_some()),
        }
    }

    fn refusal(&self, r: R) -> Refusal {
        match r {
            R::OffBoard => Refusal::OffBoard,
            R::Stale => Refusal::Stale,
            R::NotYours => Refusal::NotYours,
            R::CrownCannotAct => Refusal::CrownCannotAct,
            R::Pending => Refusal::Pending,
            R::NothingPending => Refusal::NothingPending,
            R::TooEarly => Refusal::TooEarly,
            R::NoAsk => Refusal::NoAsk,
            R::HasAsk => Refusal::HasAsk,
            R::BadValue => Refusal::BadValue,
            R::NotOffered => Refusal::NotOffered,
            R::Unknown => Refusal::Unknown,
            R::Duplicate => Refusal::Duplicate,
            R::AlreadySubmitted => Refusal::AlreadySubmitted,
            R::NotSubmitted => Refusal::NotSubmitted,
            R::WorkerParked => Refusal::WorkerParked,
            R::WrongSession => Refusal::WrongSession,
            R::NotUnconfirmed => Refusal::NotUnconfirmed,
            R::NoWorker => Refusal::NoWorker,
            R::Unfinished => Refusal::Unfinished,
            R::OpenItems => Refusal::OpenItems(open_items(self.h)),
            R::Confirm => Refusal::Confirm(shown(self.h, self.env)),
        }
    }

    fn keep_key(&self, out: &mut Hands, ended: Ended) {
        let Some(h) = self.hand() else { return };
        if h.key.is_empty() {
            return;
        }
        out.closed_keys.push(ClosedKey { key: h.key.clone(), id: h.id.clone(), ended });
        while out.closed_keys.len() > CLOSED_KEYS {
            out.closed_keys.remove(0);
        }
    }

    fn to_person(&self, out: &mut Hands, passed_by: Option<Ulid>) {
        if let Some(h) = out.raised.as_mut() {
            h.to = HandTo::Person;
            h.crown = None;
            h.rev += 1;
            h.since = self.env.now;
            h.told = None;
            h.unable_since = None;
            h.passed_by = passed_by;
            h.returned = false;
        }
    }

    /// `returned`: the person handed it back, which spends the one
    /// hand-back and starts the fifteen minutes again. Otherwise it came
    /// from another crown, and the fifteen minutes run on from when it first
    /// came to a crown.
    fn to_crown(&self, out: &mut Hands, crown: Option<Ulid>, returned: bool) {
        if let Some(h) = out.raised.as_mut() {
            h.to = HandTo::Crown;
            h.crown = crown;
            h.rev += 1;
            if returned {
                h.since = self.env.now;
                h.back_spent = true;
            }
            h.told = None;
            h.unable_since = None;
            h.passed_by = None;
            h.returned = returned;
        }
    }

    fn change(&self, d: &D, out: &mut Hands, fx: &mut Vec<Effect>) {
        let (before, env) = (self.hand(), self.env);
        match d {
            D::NewHand => {
                let Event::Raise { id, key, by, words, ask } = self.ev else { return };
                self.keep_key(out, Ended::Replaced);
                let (to, crown) = route(ask.as_ref(), env);
                out.raised = Some(Raised {
                    at: format!("@{}", env.now / 1000),
                    by: format!("agent:{by}"),
                    reason: words.clone(),
                    id: id.clone(),
                    key: key.clone().unwrap_or_default(),
                    worker: Some(*by),
                    to,
                    crown,
                    since: env.now,
                    replaced: before.map(|h| h.reason.clone()),
                    ask: ask.clone(),
                    ..Raised::default()
                });
            }
            D::NewLine => {
                let Event::CrownLine { id, key, session, words, ask, .. } = self.ev else {
                    return;
                };
                self.keep_key(out, Ended::Replaced);
                out.raised = Some(Raised {
                    at: format!("@{}", env.now / 1000),
                    by: format!("agent:{session}"),
                    reason: words.clone(),
                    id: id.clone(),
                    key: key.clone().unwrap_or_default(),
                    worker: env.worker,
                    since: env.now,
                    crown_line: true,
                    line_of: self.by(),
                    replaced: before.map(|h| h.reason.clone()),
                    ask: ask.clone(),
                    ..Raised::default()
                });
            }
            D::Passed => self.to_person(out, self.by()),
            D::ToPerson => self.to_person(out, None),
            D::ForgetPass => {
                if let Some(h) = out.raised.as_mut() {
                    h.passed_by = None;
                }
            }
            D::HandedBack => self.to_crown(out, before.and_then(|h| h.passed_by), true),
            D::ToRoute => match route(before.and_then(|h| h.ask.as_ref()), env) {
                (HandTo::Crown, crown) => self.to_crown(out, crown, false),
                (HandTo::Person, _) => self.to_person(out, None),
            },
            D::End(ended) => {
                if before.is_some() {
                    self.keep_key(out, *ended);
                    out.raised = None;
                }
            }
            D::Owe { ended, by, words, worker, crown } => {
                let Some(h) = before else { return };
                let words = match words {
                    Words::None => String::new(),
                    Words::Pending => {
                        h.pending.as_ref().map(|p| p.words.clone()).unwrap_or_default()
                    }
                    Words::Event => match self.ev {
                        Event::TakeUp { how, .. } => how.words().unwrap_or_default().to_owned(),
                        _ => self.answer_words().unwrap_or_default(),
                    },
                };
                let owe_worker = worker
                    .then_some(h.worker)
                    .flatten()
                    .map(|session| Debt { session, ..Debt::default() });
                let owe_crown = *crown
                    && env
                        .crown
                        .is_some_and(|c| crown_claims(&c.terms) || h.line_of == Some(c.ticket));
                if owe_worker.is_some() || owe_crown {
                    out.hand_done.push(Done {
                        id: h.id.clone(),
                        reason: h.reason.clone(),
                        ended: *ended,
                        by: *by,
                        road: match self.ev {
                            Event::TakeUp { how, .. } => Some(how.road()),
                            _ => None,
                        },
                        line_of: h.line_of,
                        words,
                        owe_crown,
                        owe_worker,
                    });
                }
            }
            D::SetPending => {
                let Event::Answer { attempt, .. } = self.ev else { return };
                if let (Some(h), Some(words)) = (out.raised.as_mut(), self.answer_words()) {
                    h.pending = Some(Pending { attempt: *attempt, words, at: env.now });
                    h.attempts += 1;
                }
            }
            D::ClearPending => {
                if let Some(h) = out.raised.as_mut() {
                    h.pending = None;
                }
            }
            D::MarkUnable => {
                if let Some(h) = out.raised.as_mut() {
                    h.unable_since = Some(env.now);
                }
            }
            D::ClearUnable => {
                if let Some(h) = out.raised.as_mut() {
                    h.unable_since = None;
                }
            }
            D::Tell => {
                let Event::Told { session, .. } = self.ev else { return };
                if let Some(h) = out.raised.as_mut() {
                    h.told = Some(*session);
                }
            }
            D::AckDone | D::AckOwnLine => {
                let Event::Told { session, done, .. } = self.ev else { return };
                if let Some(c) = env.crown.filter(|c| c.session == Some(*session)) {
                    let own_only = *d == D::AckOwnLine;
                    for e in out.hand_done.iter_mut().filter(|e| done.contains(&e.id)) {
                        if !own_only || e.line_of == Some(c.ticket) {
                            e.owe_crown = false;
                        }
                    }
                }
                out.hand_done.retain(|d| d.owe_crown || d.owe_worker.is_some());
            }
            D::DropCrownNews => {
                for d in out.hand_done.iter_mut() {
                    d.owe_crown = false;
                }
                out.hand_done.retain(|d| d.owe_worker.is_some());
            }
            D::DebtSubmit | D::DebtClear | D::DebtAgain => {
                let Some(id) = self.done_id() else { return };
                let Some(e) = out.hand_done.iter_mut().find(|d| &d.id == id) else { return };
                match d {
                    D::DebtSubmit => {
                        if let Some(w) = e.owe_worker.as_mut() {
                            w.submitted_at = Some(env.now);
                        }
                    }
                    D::DebtClear => e.owe_worker = None,
                    _ => {
                        if let Some(w) = e.owe_worker.as_mut() {
                            w.repeat = w.repeat || w.submitted_at.is_some();
                            w.submitted_at = None;
                            w.rev += 1;
                            if let Event::Resend { to: Some(to), .. } = self.ev {
                                w.session = *to;
                            }
                        }
                    }
                }
                out.hand_done.retain(|d| d.owe_crown || d.owe_worker.is_some());
            }
            D::RestampAhead => {
                for w in out.hand_done.iter_mut().filter_map(|e| e.owe_worker.as_mut()) {
                    if w.submitted_at.is_some_and(|t| t > env.now) {
                        w.submitted_at = Some(env.now);
                    }
                }
            }
            D::DropSubmittedDebts => {
                for e in out.hand_done.iter_mut() {
                    if e.owe_worker.as_ref().is_some_and(|w| w.submitted_at.is_some()) {
                        e.owe_worker = None;
                    }
                }
                out.hand_done.retain(|d| d.owe_crown || d.owe_worker.is_some());
            }
            D::ItemPush => {
                let Event::ItemAdd { id, text, by } = self.ev else { return };
                out.items.push(Item { id: id.clone(), text: text.clone(), by: *by, done_at: None });
                out.items_rev += 1;
            }
            D::ItemSet(done) => {
                let Some(id) = self.item().map(|(i, _)| i.id.clone()) else { return };
                if let Some(i) = out.items.iter_mut().find(|i| i.id == id) {
                    i.done_at = done.then_some(env.now);
                }
                out.items_rev += 1;
            }
            D::ItemDrop => {
                let Some(id) = self.item().map(|(i, _)| i.id.clone()) else { return };
                out.items.retain(|i| i.id != id);
                out.items_rev += 1;
            }
            D::ImportHand => {
                let Event::Import { id, reason, told_ms } = self.ev else { return };
                out.raised = Some(Raised {
                    at: format!("@{}", told_ms / 1000),
                    reason: reason.clone(),
                    id: id.clone(),
                    worker: env.worker,
                    since: env.now,
                    legacy: true,
                    ..Raised::default()
                });
            }
            D::LoadFix => {
                let Event::Load { mint } = self.ev else { return };
                if let Some(h) = out.raised.as_mut() {
                    h.pending = None;
                    if h.id.is_empty() {
                        h.id = mint.clone();
                        h.legacy = true;
                        // Main keeps no owner-since: its own stamp is when
                        // the hand went up; the load's time if that does not
                        // read. Never zero.
                        h.since = main_stamp_ms(&h.at).unwrap_or(env.now);
                    }
                }
            }
            D::ReceiptFresh => {
                if let Some(h) = &out.raised {
                    fx.push(Effect::Receipt(Receipt {
                        id: h.id.clone(),
                        token: Some(h.token()),
                        with: h.to,
                        fresh: true,
                        ended: None,
                    }));
                }
            }
            D::ReceiptSame => {
                if let Some(h) = before {
                    // The same hand, read as it stands now.
                    fx.push(Effect::Receipt(Receipt {
                        id: h.id.clone(),
                        token: Some(h.token()),
                        with: h.to,
                        fresh: false,
                        ended: None,
                    }));
                }
            }
            D::ReceiptEnded => {
                // Which closed hand, and how it ended.
                let closed =
                    self.key().and_then(|k| self.h.closed_keys.iter().find(|c| &c.key == k));
                fx.push(Effect::Receipt(Receipt {
                    id: closed.map(|c| c.id.clone()).unwrap_or_default(),
                    token: None,
                    with: HandTo::Person,
                    fresh: false,
                    ended: closed.map(|c| c.ended),
                }));
            }
            D::Archived => fx.push(Effect::Archived),
        }
    }
}

/// What the table says of one event: the rows that answered, and the
/// outcome. `Err` names the group no row answered.
pub struct Verdict {
    pub rows: Vec<&'static str>,
    pub outcome: Result<Applied, Refusal>,
}

pub fn expected(hands: &Hands, event: &Event, env: &Env) -> Result<Verdict, On> {
    let mut rows = Vec::new();
    let mut out = hands.clone();
    let mut fx = Vec::new();
    for group in groups(event) {
        // Each group reads the record as the group before left it.
        let stage = out.clone();
        let ctx = Ctx { h: &stage, ev: event, env };
        let Some(row) = ROWS.iter().find(|r| r.on == *group && r.when.iter().all(|c| ctx.holds(c)))
        else {
            return Err(*group);
        };
        rows.push(row.name);
        match row.then {
            Then::Refuse(r) => return Ok(Verdict { rows, outcome: Err(ctx.refusal(r)) }),
            Then::Do(changes) => {
                for d in changes {
                    ctx.change(d, &mut out, &mut fx);
                }
            }
        }
    }
    Ok(Verdict { rows, outcome: Ok(Applied { hands: out, effects: fx }) })
}

/// What every surface must read: the tester's reading of the projection.
pub fn view_of(hands: &Hands, env: &Env) -> View {
    let hand = hands.raised.as_ref().map(|h| HandView {
        token: h.token(),
        words: h.reason.clone(),
        from_crown: h.crown_line,
        with: h.to,
        since: h.since,
        ask: h.ask.clone(),
        pending: h.pending.clone(),
        attempt: h.attempts,
        back: offered(h, env),
        legacy: h.legacy,
        replaced: h.replaced.clone(),
    });
    let debts: Vec<DebtView> = hands
        .hand_done
        .iter()
        .filter_map(|d| d.owe_worker.as_ref().map(|w| (d, w)))
        .map(|(d, w)| DebtView {
            done: d.id.clone(),
            words: d.words.clone(),
            state: match w.submitted_at {
                None => DebtState::Saved,
                Some(_) if unconfirmed(w, env) => DebtState::Unconfirmed,
                Some(_) => DebtState::Sent,
            },
            gone: gone(w, env),
            repeat: w.repeat,
            rev: w.rev,
            to: w.session,
            resend_to: env.worker,
        })
        .collect();
    let needs_person = env.on_board
        && (hand.as_ref().is_some_and(|h| h.with == HandTo::Person)
            || debts.iter().any(|d| d.state == DebtState::Unconfirmed || d.gone));
    let mut news = CrownNews::default();
    if let Some(c) = &env.crown {
        news.session = c.session;
        // A crown with a claim is told of the hand it holds and of every
        // outcome owed to a crown. One without a claim is told of no hand
        // and of one kind of outcome only: the answer to its own line.
        let claims = crown_claims(&c.terms);
        if c.session.is_some() && claims {
            if let Some(h) = hands.raised.as_ref().filter(|h| {
                h.to == HandTo::Crown && h.crown == Some(c.ticket) && h.told != c.session
            }) {
                news.hand = Some(h.token());
                news.returned = h.returned;
            }
        }
        if c.session.is_some() {
            news.done = hands
                .hand_done
                .iter()
                .filter(|d| d.owe_crown && (claims || d.line_of == Some(c.ticket)))
                .map(|d| d.id.clone())
                .collect();
        }
    }
    let due = hands
        .hand_done
        .iter()
        .filter(|d| {
            d.owe_worker.as_ref().is_some_and(|w| {
                env.on_board
                    && !env.worker_parked
                    && w.submitted_at.is_none()
                    && env.worker == Some(w.session)
            })
        })
        .filter_map(Done::debt_ref)
        .collect();
    View {
        hand,
        debts,
        needs_person,
        unfinished: holds_archive(hands, env),
        news,
        due,
        shown: shown(hands, env),
    }
}
