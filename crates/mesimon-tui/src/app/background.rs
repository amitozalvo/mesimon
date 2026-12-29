//! Bounded background reads and connection-owned attachment preparation.
use super::*;

#[derive(Clone, PartialEq, Eq)]
pub(super) enum ReadKey {
    /// A note body the cards' summaries read (T-696).
    Note(ulid::Ulid, ulid::Ulid, u64),
    /// A note body the page shows (its description, the rail's note): a
    /// lane of its own, so a summary read on the wire never holds a step
    /// onto a note at `fetching` for a frame wait (T-1837).
    Shown(ulid::Ulid, ulid::Ulid, u64),
    Cost(ulid::Ulid, u64, u64),
    Archive(u64),
    Held(ulid::Ulid, u64),
    Tail(TailKey),
    /// A batch of ticket keys asked of `ResolveTicketKeys` (T-1584): the
    /// reconnect epoch and the batch's hash, never the snapshot's sequence,
    /// so a snapshot landing mid-read keeps its answer.
    Keys(u64, u64),
    PrPreview(u64, mesimon_core::forge::PrIdentity, bool),
    /// A crown's setup proposal's body (T-1573 S3): its ticket, its hand and
    /// the hand's revision.
    Proposal(ulid::Ulid, String, u64),
    /// A hand's detail and command (T-1884): its ticket, its hand and the
    /// hand's revision.
    HandText(ulid::Ulid, String, u64),
    /// The chosen cost period's read (T-1894): a hash of what it asked,
    /// so an answer for bounds since left behind is dropped.
    Windows(u64),
    /// Why the open page's ticket has not arrived (T-2053), as of a snapshot.
    Arrival(ulid::Ulid, u64),
}
impl ReadKey {
    fn slot(&self) -> usize {
        match self {
            Self::Note(..) => 0,
            Self::Archive(..) => 1,
            Self::Held(..) => 2,
            Self::Tail(..) => 3,
            Self::Keys(..) => 4,
            Self::PrPreview(..) => 5,
            Self::Proposal(..) => 6,
            Self::Shown(..) => 7,
            Self::Cost(..) => 8,
            Self::HandText(..) => 9,
            Self::Windows(..) => 10,
            Self::Arrival(..) => 11,
        }
    }
}

/// The status when `App::submission_pending` keeps a draft.
pub(super) const SUBMISSION_PENDING: &str = "previous submission is still pending ∙ draft kept";

#[derive(Default)]
pub(super) struct Reads(
    pub(super) [Option<(ReadKey, Receiver<Result<Response>>)>; 12],
    /// When the page's shown note was last asked (`ReadKey::Shown`).
    pub(super) Option<Instant>,
);

/// How long a step onto a note waits for its body before the frame: the
/// daemon answers a `ReadNote` in well under a millisecond (T-1837), so the
/// frame after the key reads the note, not `fetching`.
const SHOWN_WAIT: Duration = Duration::from_millis(4);

/// One worker, with duplicate acknowledgements coalesced until the board
/// reflects them. Navigation never waits for these incidental writes.
#[derive(Default)]
pub(super) struct Acknowledgements {
    queued: std::collections::VecDeque<Ack>,
    sent: std::collections::HashMap<Ack, String>,
    active: Option<PendingAcknowledgement>,
}

/// What an acknowledgement answers: a woke mark, or one selected hand for
/// the person by its id (phase 1), so a newer hand cannot retarget it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Ack {
    Woke(ulid::Ulid),
    Hand(ulid::Ulid, String, Option<u64>),
}

impl Ack {
    pub(super) fn lower(ticket: ulid::Ulid, h: &mesimon_core::person_hand::OpenHand) -> Self {
        Self::Hand(ticket, h.id.clone(), h.ask.as_ref().map(|_| h.revision))
    }

    fn ticket(&self) -> ulid::Ulid {
        match self {
            Ack::Woke(id) | Ack::Hand(id, ..) => *id,
        }
    }

    /// The mark's stamp on the board as it stands: gone once answered.
    fn stamp(&self, t: &mesimon_core::board::Ticket) -> Option<String> {
        match self {
            Ack::Woke(_) => t.woke_at.clone(),
            Ack::Hand(_, hand, revision) => t
                .open_hands
                .iter()
                .find(|h| h.id == *hand && h.ask.as_ref().map(|_| h.revision) == *revision)
                .map(|h| h.id.clone()),
        }
    }

    fn command(&self) -> Command {
        match self {
            Ack::Woke(id) => Command::SeenTicket { id: *id },
            Ack::Hand(ticket, hand, revision) => {
                Command::LowerHandById { ticket: *ticket, hand: hand.clone(), revision: *revision }
            }
        }
    }
}

struct PendingAcknowledgement {
    key: Ack,
    rx: Receiver<Result<Response>>,
}

type FinishSubmission = Box<dyn FnOnce(&mut App, Result<Response>) -> Result<()>>;

pub(super) struct Submission {
    rx: Receiver<Result<Response>>,
    finish: FinishSubmission,
}

/// The column tail holds this card from submission through the first
/// snapshot that can show the minted ticket.
pub(super) struct PendingCreate {
    pub column: String,
    pub title: String,
    pub tags: Vec<TagRef>,
    pub generation: u64,
    pub start: Option<bool>,
    pub follow: Option<CreatedFollow>,
    pub snapshot: Option<(u64, Box<Snapshot>)>,
}

pub(super) struct CreatedFollow {
    pub(super) id: ulid::Ulid,
    pub(super) after: u64,
}

pub(super) struct FocusAsk {
    pub(super) started: Instant,
    target: FocusTarget,
    screen: Screen,
    preview: Option<std::rc::Rc<crate::live::Shot>>,
    subject: Option<ulid::Ulid>,
    scope: Scope,
    phase: Phase,
    rx: Option<Receiver<Result<Response>>>,
}
enum Phase {
    Attach,
    Release { retry: bool },
}

impl FocusTarget {
    fn grant(self) -> Command {
        match self {
            Self::Session(session, _) => Command::FocusStart { session },
            Self::Terminal(ticket) => Command::OpenTerminal { ticket },
        }
    }

    fn release(self) -> Command {
        match self {
            Self::Session(session, _) => Command::FocusEnd { session },
            Self::Terminal(_) => Command::TerminalEnd,
        }
    }
}

impl FocusAsk {
    fn until(&self) -> Instant {
        self.started + crate::client::FOCUS_WAIT
    }

    fn current(&self, app: &App) -> bool {
        self.screen == app.screen
            && self.subject == app.subject()
            && self.scope == app.scope()
            && !app.quit
            && !app.pending_suspend
    }
}

impl App {
    /// Keep the picture that was on the page when Enter stopped its reader.
    /// A different rail row or ticket must never inherit that picture.
    pub(super) fn focus_preview(
        &self,
        session: uuid::Uuid,
    ) -> Option<std::rc::Rc<crate::live::Shot>> {
        let ask = self.focus_ask.as_ref()?;
        if ask.screen == self.screen
            && ask.target == FocusTarget::Session(session, FocusOrigin::Ticket)
        {
            ask.preview.clone()
        } else {
            None
        }
    }

    pub(super) fn submit(
        &mut self,
        command: Command,
        finish: impl FnOnce(&mut App, Response) -> Result<()> + 'static,
    ) -> Result<()> {
        debug_assert!(self.submission.is_none());
        if self.offer_setup(&command) {
            return Ok(());
        }
        let start = self.setup_start(&command);
        let rx = self.client.request_detached(command);
        self.submit_reply(rx, move |app, reply| {
            let reply = app.setup_receipt(start, reply);
            finish(app, reply)
        })
    }

    pub(super) fn submit_reply(
        &mut self,
        rx: Receiver<Result<Response>>,
        finish: impl FnOnce(&mut App, Response) -> Result<()> + 'static,
    ) -> Result<()> {
        self.submit_result(rx, move |app, result| {
            let response = app.answer(result);
            finish(app, response)
        })
    }

    /// A lost reply to a mint can mean the ticket was committed. Let the
    /// caller distinguish that from an explicit refusal before `answer`.
    pub(super) fn submit_result(
        &mut self,
        rx: Receiver<Result<Response>>,
        finish: impl FnOnce(&mut App, Result<Response>) -> Result<()> + 'static,
    ) -> Result<()> {
        debug_assert!(self.submission.is_none());
        self.submission = Some(Submission { rx, finish: Box::new(finish) });
        self.poll_submission()?;
        Ok(())
    }

    pub(super) fn poll_submission(&mut self) -> Result<bool> {
        let Some(submission) = self.submission.take() else { return Ok(false) };
        let result = match submission.rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => {
                self.submission = Some(submission);
                return Ok(false);
            }
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("submission reply lost")),
        };
        (submission.finish)(self, result)?;
        Ok(true)
    }

    /// A reply as the board reads it: a transport failure becomes an
    /// ordinary Err response carrying the outage status, and flags the
    /// reconnect cadence.
    pub(super) fn answer(&mut self, result: Result<Response>) -> Response {
        match result {
            Ok(response) => response,
            Err(e) => {
                self.note_daemon_down(crate::client::outage(&e));
                Response::Err { message: self.status.clone() }
            }
        }
    }

    /// A save, send or file that would race the one still on the wire, or
    /// the draft a reply is holding back, keeps its draft instead
    /// (`SUBMISSION_PENDING`).
    pub(super) fn submission_pending(&self) -> bool {
        self.submission.is_some()
            || self.pending_create.is_some()
            || self.composed_start.is_some()
            || self.write_recovery.is_some()
    }

    pub(super) fn recover_submission(&mut self, mode: Mode) {
        if matches!(self.mode, Mode::Normal) {
            self.mode = mode;
        } else {
            // A reply must never overwrite words typed after submission.
            self.write_recovery = Some(mode);
        }
    }

    pub(super) fn creation_awaits_id(&self) -> bool {
        self.pending_create.as_ref().is_some_and(|pending| pending.follow.is_none())
    }

    /// A synchronous read can finish before the write reply. Retain the
    /// newest such board until the reply identifies the card to replace.
    pub(super) fn defer_creation_snapshot(&mut self, seq: u64, snap: Snapshot) -> Option<Snapshot> {
        let Some(pending) = self.pending_create.as_mut().filter(|p| p.follow.is_none()) else {
            return Some(snap);
        };
        if pending.snapshot.as_ref().is_none_or(|(held, _)| *held <= seq) {
            pending.snapshot = Some((seq, Box::new(snap)));
        }
        None
    }

    pub(super) fn finish_creation(&mut self, response: Response, recovery: Mode) -> Result<()> {
        let Some(pending) = self.pending_create.as_mut() else { return Ok(()) };
        let snapshot = pending.snapshot.take();
        match response {
            Response::Created { id } => {
                pending.follow = Some(CreatedFollow { id, after: self.snapshot_sent + 1 });
            }
            response => {
                self.pending_create = None;
                self.status = match response {
                    Response::Err { message } => message,
                    _ => "ticket save was not acknowledged".into(),
                };
                self.recover_submission(recovery);
            }
        }
        if let Some((seq, snapshot)) = snapshot {
            self.land_snapshot(seq, Ok(*snapshot))?;
        }
        self.refresh_soon()?;
        self.poll_created();
        Ok(())
    }

    /// Keep the two steps separate for the painted status line. Only the
    /// first one is actionable until the person opens the ask field.
    pub(crate) fn saved_ticket_hint(ctx: &Ctx) -> Option<[&'static str; 5]> {
        let (key, "start + ask agent") = keymap::hint_for(Scope::Board, Verb::Prompt, ctx)? else {
            return None;
        };
        ctx.unstarted().then_some([
            "ticket saved ∙ ",
            key,
            ", then ",
            "enter",
            ": its agent starts on the title",
        ])
    }

    /// Swap the cards during absorption itself. A freshness barrier can
    /// land the board mid-key and leaves follow-up writes for the pump.
    pub(super) fn settle_created(&mut self) {
        let Some(pending) = self.pending_create.as_ref() else { return };
        let Some(follow) = pending.follow.as_ref() else { return };
        let id = follow.id;
        let start = pending.start;
        let landed = self.locate(id);
        if landed.is_none() && self.landing < follow.after {
            return;
        }
        let selected = self.pending_create_selected();
        self.pending_create = None;
        if let Some((col, row)) = landed {
            if selected {
                self.cursor_col = col;
                self.cursor_row = Some(row);
                if start.is_none() {
                    self.status = Self::saved_ticket_hint(&self.ctx())
                        .map(|parts| parts.concat())
                        .unwrap_or_else(|| "ticket saved".into());
                }
            }
            self.composed_start = start.map(|plan| (id, plan));
        } else {
            self.status = "saved ticket is no longer on the board".into();
        }
    }

    pub(super) fn poll_created(&mut self) -> bool {
        if self.submission.is_some() {
            return false;
        }
        let Some((id, plan)) = self.composed_start.take() else { return false };
        self.start_composed(id, plan);
        true
    }

    pub(super) fn acknowledge(&mut self, key: Ack) -> Result<()> {
        let stamp = self.board.ticket(key.ticket()).and_then(|t| key.stamp(t));
        let Some(stamp) = stamp else { return Ok(()) };
        if self.acknowledgements.sent.get(&key) != Some(&stamp) {
            self.acknowledgements.sent.insert(key.clone(), stamp);
            if !self.acknowledgements.queued.contains(&key) {
                self.acknowledgements.queued.push_back(key);
            }
        }
        self.poll_acknowledgements()?;
        Ok(())
    }

    pub(super) fn poll_acknowledgements(&mut self) -> Result<bool> {
        let mut dirty = false;
        loop {
            if self.acknowledgements.active.is_none() {
                let Some(key) = self.acknowledgements.queued.pop_front() else { break };
                let command = key.command();
                self.acknowledgements.active =
                    Some(PendingAcknowledgement { key, rx: self.client.request_detached(command) });
            }
            let PendingAcknowledgement { key, rx } =
                self.acknowledgements.active.as_ref().expect("an acknowledgement was started");
            let key = key.clone();
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("acknowledgement lost")),
            };
            self.acknowledgements.active = None;
            match result {
                Ok(Response::Err { message }) => {
                    self.acknowledgements.sent.remove(&key);
                    self.status = match key {
                        Ack::Hand(..) => format!("the hand was not lowered ∙ {message}"),
                        Ack::Woke(_) => message,
                    };
                }
                Err(e) => {
                    self.acknowledgements.sent.remove(&key);
                    self.note_daemon_down(crate::client::outage(&e));
                }
                _ => {}
            }
            // No automatic replay. A later key may acknowledge the mark again.
            self.refresh_soon()?;
            dirty = true;
        }
        self.acknowledgements.sent.retain(|key, stamp| {
            self.board.ticket(key.ticket()).is_some_and(|t| key.stamp(t).as_ref() == Some(stamp))
        });
        Ok(dirty)
    }

    /// One request per category, including obsolete requests still on the wire.
    /// A changed selection never creates an unbounded queue of worker threads.
    pub(super) fn background_read(&mut self, key: ReadKey, command: Command) -> Option<Response> {
        let slot = key.slot();
        if let Some((asked, rx)) = &self.background_reads.0[slot] {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("background read lost")),
            };
            let current = asked == &key;
            let prior = asked.clone();
            self.background_reads.0[slot] = None;
            if current {
                return Some(self.answer(result));
            }
            // A note for a previous selection still belongs in the cache if
            // its revision is current. Otherwise summaries and the visible
            // note could keep discarding each other's completed reads.
            // A proposal read for a hand still live is that hand's body
            // (T-1573 S3), whichever read is asked next.
            if let ReadKey::HandText(ticket, hand, rev) = &prior {
                let still = self.board.ticket(*ticket).is_some_and(|t| {
                    t.open_hands.iter().any(|h| h.id == *hand && h.revision == *rev)
                });
                if still {
                    let response = self.answer(result);
                    self.remember_hand_text(*ticket, hand, *rev, response);
                }
            } else if let ReadKey::Proposal(ticket, hand, rev) = &prior {
                let still = self.board.ticket(*ticket).is_some_and(|t| {
                    t.open_hands.iter().any(|h| h.id == *hand && h.revision == *rev)
                });
                if still {
                    let response = self.answer(result);
                    self.remember_proposal(*ticket, hand, *rev, response);
                }
            } else if let (
                ReadKey::Note(ticket, id, rev) | ReadKey::Shown(ticket, id, rev),
                Ok(Response::Note { text, meta }),
            ) = (prior, result)
            {
                if meta.id == id
                    && meta.rev == rev
                    && self
                        .board
                        .ticket(ticket)
                        .is_some_and(|t| t.notes.iter().any(|n| n.id == id && n.rev == rev))
                {
                    self.remember_note(id, rev, Some(crate::peek::sanitize(&text)));
                }
            }
        }
        let shown = matches!(key, ReadKey::Shown(..));
        self.background_reads.0[slot] = Some((key, self.client.read_detached(command)));
        // Fakes and already available answers preserve immediate cached frames.
        let (_, rx) = self.background_reads.0[slot].as_ref().expect("just asked");
        let answer = if shown {
            self.background_reads.1 = Some(Instant::now());
            rx.recv_timeout(SHOWN_WAIT).ok()
        } else {
            rx.try_recv().ok()
        };
        if let Some(result) = answer {
            self.background_reads.0[slot] = None;
            return Some(self.answer(result));
        }
        None
    }

    /// The page's shown note read on the wire, asked under a second ago:
    /// the frame wait is `SNAPSHOT_FRAME` until it lands (`frame_wait`).
    pub(super) fn shown_note_due(&self) -> bool {
        self.background_reads.0[7].is_some()
            && self.background_reads.1.is_some_and(|t| t.elapsed() < SNAPSHOT_SOON)
    }

    /// Note `id`'s body at `rev`, for the page (`shown`, its own lane) or
    /// for the cards' summaries.
    pub(super) fn poll_note(
        &mut self,
        ticket: ulid::Ulid,
        id: ulid::Ulid,
        rev: u64,
        shown: bool,
    ) -> bool {
        let key =
            if shown { ReadKey::Shown(ticket, id, rev) } else { ReadKey::Note(ticket, id, rev) };
        let Some(response) = self.background_read(key, Command::ReadNote { ticket, note: id })
        else {
            return false;
        };
        let text = match response {
            Response::Note { text, meta } if meta.id == id && meta.rev == rev => {
                Some(crate::peek::sanitize(&text))
            }
            // A newer revision will arrive on the snapshot; never stamp newer
            // text as the older version that was requested.
            Response::Note { .. } => return false,
            _ => None,
        };
        self.remember_note(id, rev, text);
        true
    }

    /// The focus road every attach takes: the command that grants the attach
    /// argv, parked for the main loop's handover with the target it
    /// holds the token on, so `after_handover` knows what to release.
    pub(super) fn begin_focus(&mut self, target: FocusTarget) {
        if self.focus_ask.is_some() {
            return;
        }
        self.focus_retried = false;
        self.focus_ask = Some(self.focus_request(target, Phase::Attach));
        self.poll_focus();
    }

    fn focus_request(&mut self, target: FocusTarget, phase: Phase) -> FocusAsk {
        let preview = match target {
            FocusTarget::Session(id, FocusOrigin::Ticket) => self.live_shot(id),
            _ => None,
        };
        self.park_live();
        FocusAsk {
            started: Instant::now(),
            target,
            screen: self.screen.clone(),
            preview,
            subject: self.subject(),
            scope: self.scope(),
            phase,
            rx: None,
        }
    }

    fn focus_failure(
        &mut self,
        target: FocusTarget,
        state: FailureState,
        reason: FocusUnavailableReason,
    ) {
        let mut actions: Vec<FailureAction> = Vec::new();
        if reason == FocusUnavailableReason::TryAgain {
            actions.push((
                "Try again",
                Box::new(move |app| {
                    app.begin_focus(target);
                    Ok(())
                }),
            ));
        }
        self.show_failure(state, reason.message(), vec![], actions);
    }

    fn fixing(&mut self, target: FocusTarget, until: Instant) {
        self.focus_failure(
            target,
            FailureState::Fixing { words: "Reconnecting to your session…", until },
            FocusUnavailableReason::TryAgain,
        );
    }

    // T-923: even an attach that never started owns a token. Release it
    // on the loan before asking for one fresh grant, never replay the argv.
    pub(crate) fn handover_failed(&mut self, fast: bool) {
        let Some(target) = self.focused_session_hint.take() else {
            self.status = "Couldn’t open the editor.".into();
            return;
        };
        let retry = fast && !self.focus_retried;
        self.release_focus(target, retry);
        if !retry {
            let words = if fast {
                "Couldn’t open this session."
            } else {
                "The session closed unexpectedly."
            };
            self.show_failure(FailureState::Failed, words, vec![], vec![]);
        }
        let _ = self.refresh_soon();
    }

    pub(super) fn release_focus(&mut self, target: FocusTarget, retry: bool) {
        let mut ask = self.focus_request(target, Phase::Release { retry });
        if retry {
            self.focus_retried = true;
            self.fixing(ask.target, ask.until());
        }
        ask.rx = Some(self.client.request_until(target.release(), ask.until()));
        self.focus_ask = Some(ask);
    }

    pub(super) fn poll_focus(&mut self) -> bool {
        use FocusUnavailableReason::TryAgain;
        let mut changed = false;
        // A release and a fresh grant can both finish in one tick.
        for _ in 0..2 {
            let Some(mut ask) = self.focus_ask.take() else { break };
            let current = ask.current(self);
            let cleanup = matches!(ask.phase, Phase::Release { retry: false });
            let until = ask.until();
            if !current && !cleanup && self.failure.take().is_some() {
                changed = true;
            }
            if Instant::now() >= until {
                if ask.rx.is_some() {
                    self.client.abandon_focus();
                }
                if !cleanup {
                    if current {
                        self.focus_failure(ask.target, FailureState::Failed, TryAgain);
                    } else if let Some(id) = ask.subject {
                        self.shake(id);
                    }
                }
                return true;
            }
            if ask.rx.is_none() {
                if !current {
                    return true;
                }
                if !self.live_stopped() || !matches!(self.client.redial(), Ok(true)) {
                    if self.failure.is_none() && self.daemon_down {
                        self.fixing(ask.target, until);
                        changed = true;
                    }
                    self.focus_ask = Some(ask);
                    break;
                }
                ask.rx = Some(self.client.request_until(ask.target.grant(), until));
            }
            let result = match ask.rx.as_ref().expect("started above").try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => {
                    self.focus_ask = Some(ask);
                    break;
                }
                Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("attachment request lost")),
            };
            changed = true;
            let response = match result {
                Ok(response) => response,
                Err(e) => {
                    self.note_daemon_down(crate::client::outage(&e));
                    Response::FocusUnavailable { reason: TryAgain }
                }
            };
            if cleanup {
                break;
            }
            if !matches!(response, Response::FocusRepairing) {
                self.failure = None;
            }
            match (ask.phase, response) {
                (phase, Response::FocusRepairing) => {
                    if current {
                        self.fixing(ask.target, until);
                    }
                    self.focus_ask = Some(FocusAsk { phase, ..ask });
                    break;
                }
                (Phase::Attach, Response::Attach { argv }) if current => {
                    self.pending_attach = Some(self.client_argv(argv));
                    self.focused_session_hint = Some(ask.target);
                }
                (Phase::Attach, Response::Attach { .. }) => {
                    self.release_focus(ask.target, false);
                }
                (Phase::Release { retry: true }, Response::Ok) if current => {
                    ask.phase = Phase::Attach;
                    ask.rx = Some(self.client.request_until(ask.target.grant(), until));
                    self.fixing(ask.target, until);
                    self.focus_ask = Some(ask);
                }
                (_, Response::FocusUnavailable { reason }) if current => {
                    self.focus_failure(ask.target, FailureState::Failed, reason);
                }
                (_, Response::Err { message }) if current => {
                    if let Some(id) = ask.subject {
                        self.shake(id);
                    }
                    self.status = message;
                    if let FocusTarget::Session(sid, FocusOrigin::Board) = ask.target {
                        if let Some(rec) = self.board.session(sid) {
                            let ticket = rec.ticket;
                            self.page_on_session(ticket, sid);
                        }
                    }
                }
                (_, Response::FocusUnavailable { .. } | Response::Err { .. }) => {
                    if let Some(id) = ask.subject {
                        self.shake(id);
                    }
                }
                _ => {}
            }
        }
        changed
    }
}
