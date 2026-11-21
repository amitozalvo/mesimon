//! The world a ticket's hands live in, for the explorer and the scripts: one
//! worker ticket, a crown and a spare, two of the person's screens, the
//! clock, the transport both ways and the disk, each moved by its own event.
//!
//! Every actor acts on what it last saw: a screen holds the token it drew, a
//! crown the token it last read, a timer the attempt it was armed for. Stale
//! acts are not invented; they happen when the record moves on underneath.

use super::super::*;
use super::laws::Kind;
use super::{frozen, table, Machine};

pub const START: u64 = 10_000_000_000;
const HOUR: u64 = 3_600_000;

pub fn crown_ticket(c: u8) -> Ulid {
    Ulid(c as u128 + 1)
}

pub fn crown_session(c: u8, generation: u8) -> Uuid {
    Uuid::from_u128(0xC000 + c as u128 * 16 + generation as u128)
}

pub fn worker_session(generation: u8) -> Uuid {
    Uuid::from_u128(0x5700 + generation as u128)
}

/// The words of a raise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Wd {
    A,
    B,
}

impl Wd {
    pub fn text(self) -> &'static str {
        match self {
            Wd::A => "a",
            Wd::B => "b",
        }
    }
}

/// The ask of a raise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ak {
    None,
    YesNo,
    Pick,
    Text,
    Tick,
}

pub fn ask(ak: Ak) -> Option<Ask> {
    let kind = match ak {
        Ak::None => return None,
        Ak::YesNo => AskKind::YesNo,
        Ak::Pick => AskKind::Pick,
        Ak::Text => AskKind::Text,
        Ak::Tick => AskKind::Tick,
    };
    Some(Ask {
        kind,
        options: if ak == Ak::Pick { vec!["one".into(), "two".into()] } else { Vec::new() },
        why: "why".into(),
        done_when: "done when".into(),
        links: vec!["mesimon.dev".into()],
    })
}

/// An answer that fits the hand as it stands.
fn fitting(h: Option<&Raised>) -> Answer {
    match h.and_then(|h| h.ask.as_ref()).map(|a| a.kind) {
        Some(AskKind::YesNo) => Answer::Yes,
        Some(AskKind::Pick) => Answer::Pick(0),
        Some(AskKind::Tick) => Answer::Done,
        Some(AskKind::Text) | None => Answer::Text("in words".into()),
    }
}

/// Everything that can happen in the world. A screen is 0 or 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum W {
    // The worker and its shim.
    Raise(Wd, Ak),
    /// The shim sends its last call again, same key.
    RetryRaise,
    /// The call before the last, again.
    RetryOlder,
    /// The first call this world saw, again.
    RetryFirst,
    /// A protocol-1 shim: no key.
    KeylessRaise(Wd),
    /// A call whose key is the empty string: read as no key.
    EmptyKeyRaise(Wd),
    // The crown, acting on the token it last read.
    CrownReads,
    Pass,
    Lower,
    CrownAnswer,
    /// An answer that does not fit the ask.
    CrownAnswerBad,
    CrownLine(Ak),
    RetryLine,
    /// The crown's conversation composes a line; it arrives later, still
    /// saying who composed it.
    QueueLine,
    QueuedLineArrives,
    // A screen of the person's, acting on what it last drew.
    Sees(u8),
    Answer(u8),
    AnswerBad(u8),
    AnswerNo(u8),
    PickSecond(u8),
    /// The screen's last answer command arrives a second time.
    ReplayAnswer(u8),
    Undo(u8),
    /// Page left.
    TakeUp(u8),
    PaneEntered(u8),
    PaneLeft(u8),
    /// Words sent to the agent through the board.
    SendWords(u8),
    Dismiss(u8),
    HandBack(u8),
    /// The person's archive: the first press is told what to confirm, the
    /// next names what that press was shown.
    Archive(u8),
    Resend(u8),
    Arrived(u8),
    Drop(u8),
    ScreenGone(u8),
    // The board's timer and both transports.
    /// The oldest armed undo timer fires.
    Commit,
    /// A sentence for the crown is composed from the ticket as it stands.
    Compose,
    /// The oldest composed sentence is received by its conversation.
    CrownReceipt,
    /// The composer included just one closed outcome, omitting any open hand.
    ComposeFirstOutcome,
    SentenceLost,
    /// A crown sentence about something else is received.
    OtherNews,
    /// The board saves "submitted" for the oldest due words. Sending them
    /// is `Enqueue`: a crash can fall between the two.
    Submit,
    /// The submitted words go on the road to the worker.
    Enqueue,
    /// A tick with nothing else in it: the board's own pass.
    Tick,
    /// The board tries to send words it already submitted (a start that
    /// finds them unreceipted).
    Resubmit,
    /// A dispatch selected on a previous tick, delivered after the worker or ticket moved.
    PrepareSubmit,
    SubmitPrepared,
    /// The words arrive and their receipt comes back.
    WorkerReceipt,
    /// The words never arrive.
    DeliveryLost,
    /// The words arrive; the receipt does not.
    ReceiptLost,
    /// A receipt from a conversation the words were not meant for.
    WrongReceipt,
    /// The board, the person and an agent each name something that is not
    /// there: a debt and an item nobody has.
    Ghost,
    /// The accepted Codex limit: a keystroke between the board's read-back
    /// and its Enter. The adapter sees what it sees when all went well.
    ComposerSwap,
    TurnEdge,
    Notice,
    Question,
    PaneWords,
    // The clock.
    /// To the next moment a rule turns on.
    ToBoundary,
    /// To one millisecond before it.
    BeforeBoundary,
    /// One millisecond past a moment the clock stands on.
    PastBoundary,
    ClockBack,
    /// Let 2.5 real seconds pass from the current wall time.
    ElapseUndoWindow,
    // The crown's facts.
    CrownParks,
    CrownWakes,
    CrownSupervised,
    CrownAutonomous,
    /// Neither started nor watched: a hold alone at most.
    CrownUnwatches,
    CrownWatches,
    CrownLosesTools,
    /// An adopted session mesimon did not spawn.
    CrownAdopted,
    /// Launched before this build's tool contract.
    CrownOldContract,
    Uncrown,
    /// The person crowns the other ticket (or one, if none is worn).
    CrownMoves,
    /// A new conversation on the same crown ticket.
    CrownSessionNew,
    /// The board has a worn crown and seat facts, but no address for its conversation.
    CrownSessionUnknown,
    // The worker's facts.
    WorkerParks,
    WorkerWakes,
    /// Another conversation takes the ticket.
    WorkerNew,
    WorkerGone,
    // The disk.
    /// The daemon dies and starts: volatile state is gone, the record is
    /// read back through the file's own format.
    Crash,
    /// The same, at the one upgrade: main's ledger holds a hand it lowered.
    CrashWithLedger,
    /// An older build reads and saves the ticket; this build returns.
    Downgrade,
    /// The same, and the older build lowered the hand by its own roads.
    DowngradeLowered,
    /// The next save fails.
    SaveFails,
    // Items and the other archives.
    ItemPerson,
    ItemAgent,
    /// An add that names an id the ticket already has.
    ItemAgain,
    AgentTicks,
    AgentRemoves,
    PersonTicks,
    AgentUnticks,
    PersonUnticks,
    BulkArchive,
    CrownArchive,
    Restore,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Screen {
    pub token: Option<Token>,
    /// The number its next answer names.
    pub attempt: u32,
    /// The pending attempt it started or saw.
    pub pending: Option<u32>,
    pub shown: Option<Shown>,
    /// The debt whose controls this screen drew: its id, revision and
    /// recipient then.
    pub debt: Option<DebtRef>,
    /// The recipient it showed for a resend: the ticket's worker then.
    pub debt_to: Option<Uuid>,
    pub last: Option<Event>,
}

/// A hand as one crown conversation read it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Held {
    pub by: Ulid,
    pub session: Uuid,
    pub token: Token,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Sentence {
    pub session: Uuid,
    pub hand: Option<Token>,
    pub done: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Delivery {
    pub done: String,
    pub session: Uuid,
    pub swapped: bool,
    pub words: String,
}

/// The board's undo timer for one attempt. `elapsed` is the daemon's own
/// running time since it accepted the answer; the wall clock does not move
/// it, and a restart keeps no timer.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Timer {
    pub token: Token,
    pub attempt: u32,
    pub elapsed: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RaiseCall {
    pub key: String,
    pub words: Wd,
    pub ask: Ak,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct World {
    /// The daemon's copy.
    pub hands: Hands,
    /// What the last successful save wrote.
    pub disk: Hands,
    pub archived: bool,
    pub now: u64,
    pub worker: Option<u8>,
    pub worker_generation: u8,
    pub worker_parked: bool,
    pub crown: Option<u8>,
    pub crown_generation: [u8; 2],
    pub crown_identified: bool,
    pub terms: CrownTerms,
    pub screens: [Screen; 2],
    /// What a crown conversation last read, and which one read it. A call
    /// made on it later still says who made it then.
    pub crown_holds: Option<Held>,
    /// A crown's line composed by one conversation and not yet arrived.
    pub queued_line: Option<Event>,
    pub timers: Vec<Timer>,
    pub sentences: Vec<Sentence>,
    /// Words on the road to a worker.
    pub deliveries: Vec<Delivery>,
    /// Saved as submitted, not yet put on the road: the adapter's two steps
    /// are two events, and a crash can fall between them.
    pub outbox: Vec<DebtRef>,
    /// The other order, which only a faulty adapter produces: on the road,
    /// "submitted" not yet saved.
    pub unsaved: Option<DebtRef>,
    /// Every time words went on the road: the answer, and whether the
    /// person had asked for it again. Invariant 16, seen from outside.
    pub sent: Vec<(String, bool)>,
    pub prepared_submit: Option<DebtRef>,
    /// The board's own pass failed to save, and no later tick has made it.
    pub settle_owed: bool,
    /// What crown conversations have read: invariant 3's evidence.
    pub named: Named,
    pub calls: [Option<RaiseCall>; 2],
    pub first_call: Option<RaiseCall>,
    pub line_key: Option<String>,
    /// A worker took words the board did not send (the accepted limit).
    pub wrong_words: bool,
    pub fail_save: bool,
    pub next: u32,
}

/// One call into the machine, for the judges and the replay.
#[derive(Debug, Clone)]
pub struct Call {
    pub event: Event,
    pub env: Env,
    pub before: Hands,
    pub result: Result<Applied, Refusal>,
    pub save_failed: bool,
}

pub struct Stepped {
    pub world: World,
    pub calls: Vec<Call>,
    /// What the world itself found wrong: a file that does not read back,
    /// words sent twice.
    pub problems: Vec<(Kind, String)>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct File {
    schema_version: u32,
    ticket: Hands,
}

pub fn to_file(h: &Hands) -> Result<String, String> {
    let file = File { schema_version: if needs_schema_8(h) { 8 } else { 7 }, ticket: h.clone() };
    toml::to_string_pretty(&file).map_err(|e| e.to_string())
}

pub fn from_file(text: &str) -> Result<Hands, String> {
    toml::from_str::<File>(text).map(|f| f.ticket).map_err(|e| e.to_string())
}

impl World {
    pub fn start() -> World {
        World {
            hands: Hands::default(),
            disk: Hands::default(),
            archived: false,
            now: START,
            worker: Some(0),
            worker_generation: 0,
            worker_parked: false,
            crown: Some(0),
            crown_generation: [0, 0],
            crown_identified: true,
            terms: CrownTerms {
                started: false,
                watches: true,
                autonomous: true,
                tools: true,
                spawned: true,
                contract: true,
                live: true,
            },
            screens: [Screen::default(), Screen::default()],
            crown_holds: None,
            queued_line: None,
            timers: Vec::new(),
            sentences: Vec::new(),
            deliveries: Vec::new(),
            outbox: Vec::new(),
            unsaved: None,
            sent: Vec::new(),
            prepared_submit: None,
            settle_owed: false,
            named: Named::new(),
            calls: [None, None],
            first_call: None,
            line_key: None,
            wrong_words: false,
            fail_save: false,
            next: 0,
        }
    }

    pub fn no_crown() -> World {
        World { crown: None, ..World::start() }
    }

    pub fn env(&self) -> Env {
        Env {
            now: self.now,
            on_board: !self.archived,
            worker: self.worker.map(worker_session),
            worker_parked: self.worker_parked,
            crown: self.crown.map(|c| Crown {
                ticket: crown_ticket(c),
                session: self
                    .crown_identified
                    .then(|| crown_session(c, self.crown_generation[c as usize])),
                terms: self.terms,
            }),
        }
    }

    pub fn hand(&self) -> Option<&Raised> {
        self.hands.raised.as_ref()
    }

    pub fn view(&self) -> View {
        table::view_of(&self.hands, &self.env())
    }

    pub fn with_crown(&self) -> bool {
        self.hand().is_some_and(|h| h.to == HandTo::Crown)
    }

    pub fn with_person(&self) -> bool {
        self.hand().is_some_and(|h| h.to == HandTo::Person)
    }

    #[allow(dead_code)]
    fn debt_id(&self) -> Option<String> {
        self.hands.hand_done.iter().find(|d| d.owe_worker.is_some()).map(|d| d.id.clone())
    }

    /// The moments ahead at which a rule turns on.
    fn boundaries(&self) -> Vec<u64> {
        let mut b = Vec::new();
        if let Some(h) = self.hand() {
            // The undo hold runs on its timer's own elapsed time.
            let timer = h.pending.as_ref().and_then(|p| {
                self.timers.iter().find(|t| t.token == h.token() && t.attempt == p.attempt)
            });
            if let Some(t) = timer.filter(|t| t.elapsed <= UNDO_MS) {
                b.push(self.now + UNDO_MS - t.elapsed);
            }
            if h.to == HandTo::Crown {
                b.push(h.since + CROWN_IDLE_MS);
                if let Some(t) = h.unable_since {
                    b.push(t + CROWN_UNABLE_MS);
                }
            }
        }
        for d in &self.hands.hand_done {
            if let Some(t) = d.owe_worker.as_ref().and_then(|w| w.submitted_at) {
                b.push(t + UNCONFIRMED_MS);
            }
        }
        b.sort_unstable();
        b.dedup();
        b
    }

    fn next_boundary(&self) -> Option<u64> {
        self.boundaries().into_iter().find(|t| *t > self.now)
    }

    /// Whether the event can happen here. An event that cannot is skipped by
    /// the explorer and is a broken script.
    pub fn enabled(&self, w: W) -> bool {
        let screen = |i: u8| &self.screens[i as usize];
        let crown = self.crown.is_some();
        match w {
            W::Raise(..) | W::KeylessRaise(_) | W::EmptyKeyRaise(_) => self.worker.is_some(),
            W::RetryRaise => self.worker.is_some() && self.calls[0].is_some(),
            W::RetryOlder => self.worker.is_some() && self.calls[1].is_some(),
            W::RetryFirst => self.worker.is_some() && self.first_call.is_some(),
            W::CrownLine(_) | W::OtherNews => crown,
            W::CrownReads | W::QueueLine => self.env().crown.is_some_and(|c| c.session.is_some()),
            W::QueuedLineArrives => self.queued_line.is_some(),
            W::Pass | W::Lower | W::CrownAnswer | W::CrownAnswerBad => self.crown_holds.is_some(),
            W::RetryLine => crown && self.line_key.is_some(),
            W::Sees(_) | W::ScreenGone(_) | W::Archive(_) => true,
            W::Answer(i)
            | W::PickSecond(i)
            | W::AnswerNo(i)
            | W::AnswerBad(i)
            | W::PaneEntered(i)
            | W::PaneLeft(i)
            | W::TakeUp(i)
            | W::SendWords(i)
            | W::Dismiss(i)
            | W::HandBack(i) => screen(i).token.is_some(),
            W::ReplayAnswer(i) => screen(i).last.is_some(),
            W::Undo(i) => screen(i).token.is_some() && screen(i).pending.is_some(),
            W::Resend(i) | W::Arrived(i) | W::Drop(i) => screen(i).debt.is_some(),
            W::Commit => !self.timers.is_empty(),
            W::ComposeFirstOutcome => !self.view().news.done.is_empty(),
            W::Compose => {
                let news = self.view().news;
                news.session.is_some() && (news.hand.is_some() || !news.done.is_empty())
            }
            W::CrownReceipt | W::SentenceLost => !self.sentences.is_empty(),
            W::PrepareSubmit => !self.view().due.is_empty(),
            W::SubmitPrepared => self.prepared_submit.is_some(),
            W::Submit => {
                self.unsaved.is_none()
                    && !self.worker_parked
                    && self.view().debts.iter().any(|d| d.state == DebtState::Saved)
            }
            W::Enqueue => !self.outbox.is_empty() || self.unsaved.is_some(),
            W::Tick => true,
            W::Ghost => true,
            W::Resubmit => self.view().debts.iter().any(|d| d.state != DebtState::Saved),
            W::WorkerReceipt
            | W::DeliveryLost
            | W::ReceiptLost
            | W::WrongReceipt
            | W::ComposerSwap => !self.deliveries.is_empty(),
            W::TurnEdge | W::Notice | W::Question | W::PaneWords => true,
            W::ToBoundary => self.next_boundary().is_some(),
            W::BeforeBoundary => self.next_boundary().is_some_and(|t| t - 1 > self.now),
            W::PastBoundary => self.boundaries().contains(&self.now),
            W::ElapseUndoWindow => self.hand().is_some_and(|h| h.pending.is_some()),
            W::ClockBack => self.now >= START && !self.boundaries().is_empty(),
            W::CrownParks => crown && self.terms.live,
            W::CrownWakes => crown && !self.terms.live,
            W::CrownSupervised => crown && self.terms.autonomous,
            W::CrownAutonomous => crown && !self.terms.autonomous,
            W::CrownUnwatches => crown && self.terms.watches,
            W::CrownWatches => crown && !self.terms.watches,
            W::CrownLosesTools => crown && self.terms.tools,
            W::CrownAdopted => crown && self.terms.spawned,
            W::CrownOldContract => crown && self.terms.contract,
            W::Uncrown => crown,
            W::CrownMoves => true,
            W::CrownSessionUnknown => crown && self.crown_identified,
            W::CrownSessionNew => self.crown.is_some_and(|c| self.crown_generation[c as usize] < 3),
            W::WorkerParks => self.worker.is_some() && !self.worker_parked,
            W::WorkerWakes => self.worker.is_some() && self.worker_parked,
            W::WorkerNew => self.worker_generation < 3,
            W::WorkerGone => self.worker.is_some(),
            W::Crash | W::CrashWithLedger => true,
            W::Downgrade | W::DowngradeLowered => !needs_schema_8(&self.disk),
            W::SaveFails => !self.fail_save,
            W::ItemPerson | W::ItemAgent => self.hands.items.len() < 2,
            W::ItemAgain => !self.hands.items.is_empty(),
            W::AgentTicks
            | W::AgentRemoves
            | W::PersonTicks
            | W::AgentUnticks
            | W::PersonUnticks => !self.hands.items.is_empty(),
            W::BulkArchive | W::CrownArchive => true,
            W::Restore => self.archived,
        }
    }

    pub fn step<M: Machine + ?Sized>(&self, m: &M, w: W) -> Stepped {
        let mut run = Run { m, w: self.clone(), calls: Vec::new(), problems: Vec::new() };
        run.go(w);
        // The board's own pass follows every event. One whose save failed is
        // owed: a later tick makes it, and whatever lands before that tick
        // lands on the record as it stands.
        let _ = run.send(Event::Settle);
        run.w.settle_owed = run.calls.last().is_some_and(|c| c.save_failed);
        Stepped { world: run.w, calls: run.calls, problems: run.problems }
    }
}

struct Run<'a, M: Machine + ?Sized> {
    m: &'a M,
    w: World,
    calls: Vec<Call>,
    problems: Vec<(Kind, String)>,
}

impl<M: Machine + ?Sized> Run<'_, M> {
    /// One event through the machine, saved and then committed.
    fn send(&mut self, event: Event) -> Result<Vec<Effect>, Refusal> {
        let env = self.w.env();
        let before = self.w.hands.clone();
        let result = self.m.apply(&before, &event, &env);
        self.calls.push(Call {
            event,
            env,
            before: before.clone(),
            result: result.clone(),
            save_failed: false,
        });
        let applied = result?;
        let archived = applied.effects.contains(&Effect::Archived);
        if applied.hands == before && !archived {
            return Ok(applied.effects);
        }
        if std::mem::take(&mut self.w.fail_save) {
            self.calls.last_mut().unwrap().save_failed = true;
            if self.m.commits_failed_save() {
                self.w.hands = applied.hands;
            }
            // The caller is told the save failed; nothing happened.
            return Err(Refusal::Unknown);
        }
        self.w.hands = applied.hands.clone();
        self.w.disk = applied.hands;
        self.w.archived |= archived;
        Ok(applied.effects)
    }

    fn trouble(&mut self, what: String) {
        self.problems.push((Kind::RoundTrip, what));
    }

    /// The clock moves forward: the wall, and every timer with it.
    fn pass(&mut self, ms: u64) {
        self.w.now += ms;
        for t in self.w.timers.iter_mut() {
            t.elapsed += ms;
        }
    }

    /// The words of one answer go on the road to its conversation.
    /// A dispatch goes on the road, to the conversation it names.
    fn put_on_road(&mut self, dispatch: DebtRef) {
        let DebtRef { done, to: session, .. } = dispatch;
        let entry = self.w.hands.hand_done.iter().find(|d| d.id == done);
        let saved_for_it = entry
            .and_then(|d| d.owe_worker.as_ref())
            .is_some_and(|w| w.session == session && w.submitted_at.is_some());
        // The law the dispatch check keeps: no words reach a recipient with
        // no saved submission for it.
        if !saved_for_it {
            let what =
                format!("the words of {done} went to {session} with no saved submission for it");
            self.problems.push((Kind::Law(16), what));
        }
        let words = entry.map(|d| d.words.clone()).unwrap_or_default();
        let repeat = entry.and_then(|d| d.owe_worker.as_ref()).is_some_and(|w| w.repeat);
        // Invariant 16, from outside: the board sends the same words a
        // second time only when the person asked for them again.
        if !repeat && self.w.sent.contains(&(done.clone(), false)) {
            let what = format!("the words of {done} went to the worker twice, unasked");
            self.problems.push((Kind::Law(16), what));
        }
        self.w.sent.push((done.clone(), repeat));
        self.w.deliveries.push(Delivery { done, session, words, swapped: false });
    }

    fn fresh(&mut self, prefix: char) -> String {
        self.w.next += 1;
        format!("{prefix}{}", self.w.next)
    }

    fn raise(&mut self, call: RaiseCall) {
        let Some(by) = self.w.worker.map(worker_session) else { return };
        let id = self.fresh('h');
        let _ = self.send(Event::Raise {
            id,
            key: Some(call.key),
            by,
            words: call.words.text().into(),
            ask: ask(call.ask),
        });
    }

    /// The daemon dies and starts. The record comes back through the file.
    fn reload(&mut self, from_main: Option<String>) {
        let ours = from_main.is_none();
        let text = match from_main.map(Ok).unwrap_or_else(|| to_file(&self.w.disk)) {
            Ok(text) => text,
            Err(e) => return self.trouble(format!("the record does not serialize: {e}")),
        };
        match from_file(&text) {
            Ok(read) => {
                // Invariant 10: this build's own file reads back equal.
                if ours && read != self.w.disk {
                    self.trouble(format!(
                        "the record read back differs from the one saved:\n{text}"
                    ));
                }
                self.w.hands = read.clone();
                self.w.disk = read;
            }
            Err(e) => return self.trouble(format!("the saved record does not read: {e}\n{text}")),
        }
        self.w.timers.clear();
        self.w.sentences.clear();
        self.w.deliveries.clear();
        self.w.outbox.clear();
        self.w.unsaved = None;
        self.w.prepared_submit = None;
        self.w.fail_save = false;
        let needs_id = self.w.hand().is_some_and(|h| h.id.is_empty());
        let mint = if needs_id { self.fresh('h') } else { String::new() };
        let _ = self.send(Event::Load { mint });
    }

    fn downgrade(&mut self, lowered: bool) {
        let ours = match to_file(&self.w.disk) {
            Ok(text) => text,
            Err(e) => return self.trouble(format!("the record does not serialize: {e}")),
        };
        match frozen::through_main(&ours, lowered) {
            Ok((first_read, saved)) => {
                // Invariant 10, at schema 7: on its first read main shows
                // every open hand, as the person's, with its words.
                let want = self.w.disk.raised.as_ref().map(|h| h.reason.clone());
                if first_read != want {
                    self.trouble(format!(
                        "main read {first_read:?} where this build saved {want:?}"
                    ));
                }
                self.reload(Some(saved));
            }
            Err(e) => self.trouble(format!("main cannot read the ticket: {e}\n{ours}")),
        }
    }

    fn go(&mut self, w: W) {
        let by = self.w.crown.map(crown_ticket).unwrap_or_default();
        let screen = |i: u8| i as usize;
        match w {
            W::Raise(words, ak) => {
                let call = RaiseCall { key: self.fresh('k'), words, ask: ak };
                self.w.calls[1] = self.w.calls[0].take();
                self.w.calls[0] = Some(call.clone());
                self.w.first_call.get_or_insert_with(|| call.clone());
                self.raise(call);
            }
            W::RetryRaise => {
                if let Some(call) = self.w.calls[0].clone() {
                    self.raise(call);
                }
            }
            W::RetryOlder => {
                if let Some(call) = self.w.calls[1].clone() {
                    self.raise(call);
                }
            }
            W::RetryFirst => {
                if let Some(call) = self.w.first_call.clone() {
                    self.raise(call);
                }
            }
            W::KeylessRaise(words) | W::EmptyKeyRaise(words) => {
                let Some(by) = self.w.worker.map(worker_session) else { return };
                let id = self.fresh('h');
                let _ = self.send(Event::Raise {
                    id,
                    key: (w == W::EmptyKeyRaise(words)).then(String::new),
                    by,
                    words: words.text().into(),
                    ask: None,
                });
            }
            W::CrownReads => {
                let reader = self.w.env().crown.and_then(|c| Some((c.ticket, c.session?)));
                self.w.crown_holds = self.w.hand().zip(reader).map(|(h, (by, session))| Held {
                    by,
                    session,
                    token: h.token(),
                });
            }
            W::Pass | W::Lower | W::CrownAnswer | W::CrownAnswerBad => {
                // The call says which crown and which conversation made it:
                // the one that read the hand, whoever wears the crown now.
                let Some(Held { by, session, token }) = self.w.crown_holds.clone() else { return };
                let _ = self.send(match w {
                    W::Pass => Event::Pass { by, session, token },
                    W::Lower => Event::CrownLower { by, session, token },
                    W::CrownAnswer => {
                        Event::CrownAnswer { by, session, token, answer: fitting(self.w.hand()) }
                    }
                    _ => Event::CrownAnswer { by, session, token, answer: Answer::Pick(99) },
                });
            }
            W::CrownLine(ak) => {
                let key = self.fresh('k');
                self.w.line_key = Some(key.clone());
                self.line(by, key, ak);
            }
            W::RetryLine => {
                if let Some(key) = self.w.line_key.clone() {
                    self.line(by, key, Ak::None);
                }
            }
            W::QueueLine => {
                let Some(session) = self.w.env().crown.and_then(|c| c.session) else { return };
                let (id, key) = (self.fresh('h'), self.fresh('k'));
                self.w.queued_line = Some(Event::CrownLine {
                    id,
                    key: Some(key),
                    by,
                    session,
                    words: "the crown's line".into(),
                    ask: ask(Ak::YesNo),
                });
            }
            W::QueuedLineArrives => {
                if let Some(line) = self.w.queued_line.take() {
                    let _ = self.send(line);
                }
            }
            W::Sees(i) => {
                let (token, attempt, pending) = match self.w.hand() {
                    Some(h) => (Some(h.token()), h.attempts, h.pending.as_ref().map(|p| p.attempt)),
                    None => (None, 0, None),
                };
                let debt = self.w.view().debts.first().map(|d| DebtRef {
                    done: d.done.clone(),
                    rev: d.rev,
                    to: d.to,
                });
                let debt_to = debt.as_ref().and(self.w.env().worker);
                let s = &mut self.w.screens[screen(i)];
                s.debt = debt;
                s.debt_to = debt_to;
                s.token = token;
                s.attempt = attempt;
                s.pending = pending;
            }
            W::Answer(i)
            | W::AnswerNo(i)
            | W::PickSecond(i)
            | W::AnswerBad(i)
            | W::ReplayAnswer(i) => {
                let s = self.w.screens[screen(i)].clone();
                let event = match w {
                    W::ReplayAnswer(_) => s.last.clone(),
                    _ => s.token.clone().map(|token| Event::Answer {
                        token,
                        attempt: s.attempt,
                        answer: match w {
                            W::AnswerNo(_) => Answer::No,
                            W::PickSecond(_) => Answer::Pick(1),
                            W::AnswerBad(_) => Answer::Pick(99),
                            _ => fitting(self.w.hand()),
                        },
                    }),
                };
                let Some(event) = event else { return };
                let Event::Answer { token, attempt, .. } = event.clone() else { return };
                self.w.screens[screen(i)].last = Some(event.clone());
                if self.send(event).is_ok() {
                    self.w.screens[screen(i)].pending = Some(attempt);
                    self.w.timers.push(Timer { token, attempt, elapsed: 0 });
                }
            }
            W::Undo(i) => {
                let s = &self.w.screens[screen(i)];
                if let (Some(token), Some(attempt)) = (s.token.clone(), s.pending) {
                    let _ = self.send(Event::Undo { token, attempt });
                }
            }
            W::Commit => {
                let Some(Timer { token, attempt, elapsed }) = self.w.timers.first().cloned() else {
                    return;
                };
                let _ =
                    self.send(Event::Commit { token: token.clone(), attempt, elapsed_ms: elapsed });
                // A failed save, just like an early timer, leaves the same
                // durable attempt pending. Only a retired attempt loses its timer.
                if !self.w.hand().is_some_and(|h| {
                    h.token() == token && h.pending.as_ref().is_some_and(|p| p.attempt == attempt)
                }) {
                    self.w.timers.remove(0);
                }
            }
            W::TakeUp(i)
            | W::PaneEntered(i)
            | W::PaneLeft(i)
            | W::SendWords(i)
            | W::Dismiss(i)
            | W::HandBack(i) => {
                let Some(token) = self.w.screens[screen(i)].token.clone() else { return };
                let _ = self.send(match w {
                    W::TakeUp(_) | W::PaneEntered(_) | W::PaneLeft(_) => Event::TakeUp {
                        token,
                        how: match w {
                            W::PaneEntered(_) => Taken::PaneEntered,
                            W::PaneLeft(_) => Taken::PaneLeft,
                            _ => Taken::PageLeft,
                        },
                    },
                    W::SendWords(_) => Event::TakeUp {
                        token,
                        how: Taken::BoardWords("typed through the board".into()),
                    },
                    W::Dismiss(_) => Event::Dismiss { token },
                    _ => Event::HandBack { token },
                });
            }
            W::Archive(i) => {
                let shown = self.w.screens[screen(i)].shown.take();
                if let Err(Refusal::Confirm(s)) =
                    self.send(Event::Archive { by: Archiver::Person, shown })
                {
                    self.w.screens[screen(i)].shown = Some(s);
                }
            }
            W::Resend(i) | W::Arrived(i) | W::Drop(i) => {
                // The debt as this screen drew it; and for a resend the
                // recipient it showed, none if it showed none.
                let Some(debt) = self.w.screens[screen(i)].debt.clone() else { return };
                let to = self.w.screens[screen(i)].debt_to;
                let _ = self.send(match w {
                    W::Resend(_) => Event::Resend { debt, to },
                    W::Arrived(_) => Event::Arrived { debt },
                    _ => Event::Drop { debt },
                });
            }
            W::ScreenGone(_) => {
                let _ = self.send(Event::Witnessed(Witness::ScreenGone));
            }
            W::Compose | W::ComposeFirstOutcome => {
                let mut news = self.w.view().news;
                if w == W::ComposeFirstOutcome {
                    news.hand = None;
                    news.done.truncate(1);
                }
                if let Some(session) = news.session {
                    self.w.sentences.push(Sentence { session, hand: news.hand, done: news.done });
                }
            }
            W::CrownReceipt => {
                if self.w.sentences.is_empty() {
                    return;
                }
                let s = self.w.sentences.remove(0);
                if let Some(t) = &s.hand {
                    self.w.named.insert((s.session, t.id.clone(), t.rev));
                    if let Some(c) = self.w.env().crown.filter(|c| c.session == Some(s.session)) {
                        self.w.crown_holds =
                            Some(Held { by: c.ticket, session: s.session, token: t.clone() });
                    }
                }
                let _ = self.send(Event::Told { session: s.session, hand: s.hand, done: s.done });
            }
            W::SentenceLost => {
                if !self.w.sentences.is_empty() {
                    self.w.sentences.remove(0);
                }
            }
            W::OtherNews => {
                if let Some(session) = self.w.env().crown.and_then(|c| c.session) {
                    let _ = self.send(Event::Told { session, hand: None, done: Vec::new() });
                }
            }
            W::PrepareSubmit => self.w.prepared_submit = self.w.view().due.into_iter().next(),
            W::Submit | W::SubmitPrepared => {
                let view = self.w.view();
                let debt = if w == W::SubmitPrepared {
                    self.w.prepared_submit.take()
                } else {
                    // Try a due answer first. Also exercise the reducer's refusal
                    // when the only remaining answer is for a departed worker.
                    view.due.into_iter().next().or_else(|| {
                        view.debts
                            .into_iter()
                            .find(|d| d.state == DebtState::Saved)
                            .map(|d| DebtRef { done: d.done, rev: d.rev, to: d.to })
                    })
                };
                let Some(debt) = debt else { return };
                if self.m.sends_before_saving() {
                    // The faulty order: on the road first, saved by the
                    // adapter's next step.
                    self.put_on_road(debt.clone());
                    self.w.unsaved = Some(debt);
                } else if self.send(Event::Submitted { debt: debt.clone() }).is_ok() {
                    // Saved. The dispatch keeps the debt as it was saved: its
                    // id, revision and recipient. Going on the road is the
                    // adapter's next step, its own event.
                    self.w.outbox.push(debt);
                }
            }
            W::Enqueue => {
                if let Some(debt) = self.w.unsaved.take() {
                    let _ = self.send(Event::Submitted { debt });
                } else if !self.w.outbox.is_empty() {
                    // Sent only if the record still says the same at this
                    // moment; otherwise the dispatch is discarded.
                    let dispatch = self.w.outbox.remove(0);
                    if self.m.sends_unchecked() || may_send(&self.w.hands, &dispatch) {
                        self.put_on_road(dispatch);
                    }
                }
            }
            W::Tick => {}
            W::Resubmit => {
                let sent = self.w.view().debts.into_iter().find(|d| d.state != DebtState::Saved);
                if let Some(d) = sent {
                    let debt = DebtRef { done: d.done, rev: d.rev, to: d.to };
                    let _ = self.send(Event::Submitted { debt });
                }
            }
            W::WorkerReceipt => {
                if self.w.deliveries.is_empty() {
                    return;
                }
                let d = self.w.deliveries.remove(0);
                self.w.wrong_words |= d.swapped;
                let _ = self.send(Event::Received { done: d.done, session: d.session });
            }
            W::DeliveryLost | W::ReceiptLost => {
                if !self.w.deliveries.is_empty() {
                    self.w.deliveries.remove(0);
                }
            }
            W::WrongReceipt => {
                let Some(done) = self.w.deliveries.first().map(|d| d.done.clone()) else { return };
                let _ = self.send(Event::Received { done, session: Uuid::from_u128(0xBAD) });
            }
            W::Ghost => {
                let ghost = || "ghost".to_string();
                let debt = || DebtRef { done: ghost(), rev: 0, to: worker_session(0) };
                for event in [
                    Event::Submitted { debt: debt() },
                    Event::Received { done: ghost(), session: worker_session(0) },
                    Event::Resend { debt: debt(), to: Some(worker_session(0)) },
                    Event::Arrived { debt: debt() },
                    Event::Drop { debt: debt() },
                    Event::ItemTick { id: ghost(), by: ItemBy::Person },
                    Event::ItemUntick { id: ghost(), by: ItemBy::Person },
                    Event::ItemRemove { id: ghost(), by: ItemBy::Agent },
                ] {
                    let _ = self.send(event);
                }
            }
            W::ComposerSwap => {
                if let Some(d) = self.w.deliveries.first_mut() {
                    d.swapped = true;
                }
            }
            W::TurnEdge | W::Notice | W::Question | W::PaneWords => {
                let _ = self.send(Event::Witnessed(match w {
                    W::TurnEdge => Witness::TurnBegan,
                    W::Notice => Witness::BoardNotice,
                    W::Question => Witness::QuestionOpened,
                    _ => Witness::PaneWords,
                }));
            }
            W::ToBoundary => {
                if let Some(t) = self.w.next_boundary() {
                    self.pass(t - self.w.now);
                }
            }
            W::BeforeBoundary => {
                if let Some(t) = self.w.next_boundary() {
                    self.pass(t - 1 - self.w.now);
                }
            }
            W::PastBoundary => self.pass(1),
            // The wall clock alone: no timer moves.
            W::ClockBack => self.w.now -= HOUR,
            W::ElapseUndoWindow => self.pass(UNDO_MS),
            W::CrownParks => self.w.terms.live = false,
            W::CrownWakes => self.w.terms.live = true,
            W::CrownSupervised => self.w.terms.autonomous = false,
            W::CrownAutonomous => self.w.terms.autonomous = true,
            W::CrownUnwatches => self.w.terms.watches = false,
            W::CrownWatches => self.w.terms.watches = true,
            W::CrownLosesTools => self.w.terms.tools = false,
            W::CrownAdopted => self.w.terms.spawned = false,
            W::CrownOldContract => self.w.terms.contract = false,
            W::Uncrown => self.w.crown = None,
            W::CrownMoves => {
                self.w.crown_identified = true;
                self.w.crown = Some(match self.w.crown {
                    Some(0) => 1,
                    _ => 0,
                });
            }
            W::CrownSessionUnknown => self.w.crown_identified = false,
            W::CrownSessionNew => {
                self.w.crown_identified = true;
                if let Some(c) = self.w.crown {
                    self.w.crown_generation[c as usize] += 1;
                }
            }
            W::WorkerParks => self.w.worker_parked = true,
            W::WorkerWakes => self.w.worker_parked = false,
            W::WorkerNew => {
                self.w.worker_generation += 1;
                self.w.worker = Some(self.w.worker_generation);
                self.w.worker_parked = false;
            }
            W::WorkerGone => self.w.worker = None,
            W::Crash => self.reload(None),
            W::CrashWithLedger => {
                self.reload(None);
                let id = self.fresh('h');
                let told_ms = self.w.now.saturating_sub(5_000);
                let _ = self.send(Event::Import { id, reason: "from main".into(), told_ms });
            }
            W::Downgrade => self.downgrade(false),
            W::DowngradeLowered => self.downgrade(true),
            W::SaveFails => self.w.fail_save = true,
            W::ItemAgain => {
                let Some(id) = self.w.hands.items.first().map(|i| i.id.clone()) else { return };
                let _ = self.send(Event::ItemAdd {
                    id,
                    text: "the same id again".into(),
                    by: ItemBy::Agent,
                });
            }
            W::ItemPerson | W::ItemAgent => {
                let id = self.fresh('i');
                let by = if w == W::ItemPerson { ItemBy::Person } else { ItemBy::Agent };
                let _ = self.send(Event::ItemAdd { id, text: "an item".into(), by });
            }
            W::AgentTicks
            | W::AgentRemoves
            | W::PersonTicks
            | W::AgentUnticks
            | W::PersonUnticks => {
                let Some(id) = self.w.hands.items.first().map(|i| i.id.clone()) else { return };
                let _ = self.send(match w {
                    W::AgentTicks => Event::ItemTick { id, by: ItemBy::Agent },
                    W::AgentRemoves => Event::ItemRemove { id, by: ItemBy::Agent },
                    W::AgentUnticks => Event::ItemUntick { id, by: ItemBy::Agent },
                    W::PersonUnticks => Event::ItemUntick { id, by: ItemBy::Person },
                    _ => Event::ItemTick { id, by: ItemBy::Person },
                });
            }
            W::BulkArchive | W::CrownArchive => {
                let by = if w == W::BulkArchive { Archiver::Bulk } else { Archiver::Crown };
                let _ = self.send(Event::Archive { by, shown: None });
            }
            W::Restore => self.w.archived = false,
        }
    }

    fn line(&mut self, by: Ulid, key: String, ak: Ak) {
        let Some(session) = self.w.env().crown.and_then(|c| c.session) else { return };
        let id = self.fresh('h');
        let _ = self.send(Event::CrownLine {
            id,
            key: Some(key),
            by,
            session,
            words: "the crown's line".into(),
            ask: ask(ak),
        });
    }
}
