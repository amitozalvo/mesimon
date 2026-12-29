//! A fresh tools-enabled seat warms its own native registry before anyone
//! can attach. A plain start prefills its editable title while the pane is
//! private. Submitted prompts still belong to the writer after publication.
use super::*;
use crate::agents::claude::composer;
use mesimon_backend_tmux::agy_stage::{AgyStage, RegistryKey};
use std::path::PathBuf;
use uuid::Uuid;

pub(super) fn stage(id: Uuid, token: Uuid) -> AgyStage {
    AgyStage::new(&token.simple().to_string(), &id.simple().to_string()[..16])
}

#[derive(Debug, PartialEq)]
pub(super) enum Publication {
    Ready,
    Prefilled(String),
    Dialog,
    Unsent,
}

pub(super) struct LaunchOutcome {
    pub(super) sent: bool,
    pub(super) held: Option<HeldAt>,
    pub(super) after_paste: bool,
}

/// From `/mcp` typed to mesimon's tools listed. agy 1.6.4 took 0.3 to 1.5 s
/// on four launches at load 22 (T-2140), so the 2.5 s it had left no room; a server
/// that failed says `✗` and waits for none of it.
const REGISTRY_WAIT_MS: u64 = 15_000;
/// Cold `agy` startup runs `store.(*Manager).initAuth` (OAuth refresh and
/// Eligibility Check) and background self-update before painting its composer;
/// a single 30 s RPC retry inside `initAuth` outlasts the shared 30 s
/// `COMPOSER_WAIT_MS` (`T-1505`: 33.32 s on cold wake).
const BOOT_WAIT_MS: u64 = 90_000;

fn wait_ms(raw: Option<String>, default: u64) -> u64 {
    raw.and_then(|v| v.parse().ok()).filter(|&ms| ms > 0).unwrap_or(default)
}

fn boot_wait() -> Duration {
    Duration::from_millis(wait_ms(std::env::var("MESIMON_COMPOSER_WAIT_MS").ok(), BOOT_WAIT_MS))
}

/// The variable is a test seam: an e2e cannot wait out the real one. It
/// shortens the wait and never lengthens it.
fn registry_wait() -> Duration {
    registry_wait_of(std::env::var("MESIMON_REGISTRY_WAIT_MS").ok())
}

fn registry_wait_of(raw: Option<String>) -> Duration {
    Duration::from_millis(wait_ms(raw, REGISTRY_WAIT_MS).min(REGISTRY_WAIT_MS))
}

fn initialize(tm: &TmuxBackend, seat: &AgyStage, boot_wait: Duration) -> Result<Publication> {
    drive_initialize(
        boot_wait,
        registry_wait(),
        Instant::now,
        || seat.screen(tm),
        |k| seat.key(tm, k),
        || std::thread::sleep(Duration::from_millis(24)),
    )
}

fn drive_initialize(
    boot_wait: Duration,
    registry_wait: Duration,
    mut now: impl FnMut() -> Instant,
    mut read_screen: impl FnMut() -> Result<mesimon_backend_tmux::InputScreen>,
    mut send_key: impl FnMut(RegistryKey) -> Result<()>,
    mut pause: impl FnMut(),
) -> Result<Publication> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum View {
        Composer,
        Command,
        Registry,
        Closing { ready: bool },
    }
    let mut view = View::Composer;
    let mut restored = false;
    let mut deadline = now() + boot_wait;
    loop {
        let expired = now() >= deadline;
        // After Enter, take a final look so Escape only goes to our open panel.
        if expired && view != View::Registry {
            break;
        }
        let screen = read_screen()?;
        let lines = &screen.lines;
        let panel = lines.iter().any(|l| l.trim() == "MCP Servers");
        let footer = lines.iter().any(|l| l.contains("esc Exit"));
        if crate::trust_dialog::read(&screen).is_some()
            || crate::agents::agy::sign_in_screen(&screen)
        {
            return Ok(Publication::Dialog);
        }
        let empty = !panel && !footer && composer::empty_agy_input(&screen);
        match view {
            View::Composer if empty => {
                send_key(RegistryKey::List)?;
                deadline = now() + registry_wait;
                view = View::Command;
            }
            View::Command if !panel && submission::exact(SessionKind::Agy, &screen, "/mcp") => {
                send_key(RegistryKey::Enter)?;
                view = View::Registry;
            }
            View::Registry if expired && !panel => break,
            View::Registry if panel && (footer || expired) => {
                // agy 1.6 shows only the first five tools. get_ticket can be in "+N more".
                let ready = !expired
                    && lines.iter().any(|line| {
                        let mut words = line.trim_start_matches([' ', '>']).split_whitespace();
                        words.next() == Some("✓")
                            && words.next() == Some("mesimon")
                            && words.any(|word| word == "Tools:")
                    });
                if ready || expired || lines.iter().any(|line| line.contains("✗ mesimon")) {
                    send_key(RegistryKey::Close)?;
                    // Even a timeout needs time for agy to repaint the empty composer.
                    deadline = deadline.max(now() + Duration::from_millis(500));
                    view = View::Closing { ready };
                }
            }
            View::Closing { ready } if empty && restored => {
                return Ok(if ready { Publication::Ready } else { Publication::Unsent });
            }
            View::Closing { .. } => restored = empty,
            _ => {}
        }
        pause();
    }
    if view == View::Command {
        let _ = send_key(RegistryKey::Clear);
    }
    Ok(Publication::Unsent)
}

fn deliver_from_composer(
    tm: &TmuxBackend,
    seat: &AgyStage,
    log: (&Sender<Msg>, Uuid),
    words: &str,
    submit: bool,
    mut permit: impl FnMut(&mesimon_backend_tmux::InputScreen, Option<bool>) -> Result<()>,
) -> Result<()> {
    let kind = SessionKind::Agy;
    let mut proof = None;
    seat.paste_checked(tm, words, || {
        let screen = seat.public_screen(tm)?;
        anyhow::ensure!(
            person_hands::delivery::answer_box_empty(kind, &screen),
            "open the original empty composer, then send again"
        );
        permit(&screen, None)?;
        // Queue admission can wait for the idle footer and a checkpoint.
        let since = now_ms() / 1000;
        anyhow::ensure!(
            !tm.has_clients(&log.1.simple().to_string()[..16])?,
            "the original pane is attached"
        );
        proof = Some((
            since,
            submission::Proof::begin(
                kind,
                mesimon_backend_tmux::InputClients::DetachedSince(since),
                &seat.public_screen(tm)?,
                None,
            )?,
        ));
        Ok(since)
    })?;
    if submit {
        let (since, proof) = proof.context("no paste")?;
        proof.submit(
            kind,
            || seat.public_screen(tm),
            |screen, retry| permit(screen, Some(retry)),
            |retry| {
                let write = seat.enter(tm, since);
                submission::record_key(log.0, log.1, retry, write.is_ok());
                write
            },
            std::thread::sleep,
        )?;
    }
    Ok(())
}

/// Where a launch input's worker found the seat holding Remote Control
/// (T-1672, Astra round 7 H4): before its paste nothing went in; before its
/// Enter the words are in the box, unsent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HeldAt {
    BeforePaste,
    BeforeEnter,
}

const CHECK_DELIVERY: &str = "check delivery";
const RETRY_READY: &str = "ready to retry";

/// A recovered writer can already show idle while agy is painting the end
/// of its turn. Wait only on the worker and only while the box stays empty.
fn wait_for_idle_footer(
    tm: &TmuxBackend,
    seat: &AgyStage,
    first: &mesimon_backend_tmux::InputScreen,
) -> Result<()> {
    if composer::agy_idle_footer(first) {
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(24));
        let screen = seat.public_screen(tm)?;
        if !composer::empty_agy_input(&screen) {
            break;
        }
        if composer::agy_idle_footer(&screen) {
            return Ok(());
        }
    }
    anyhow::bail!("waiting for the original agent's idle composer ∙ the words stay queued")
}

impl crate::askqueue::Recipient {
    fn matches(&self, rec: &SessionRecord) -> bool {
        rec.pane_key.as_ref() == Some(&self.pane)
            && self
                .conversation
                .as_ref()
                .is_none_or(|c| rec.agy_conversation_id.as_ref() == Some(c))
    }
}

impl Daemon {
    pub(super) fn pending_staged_dispatch(&self, rec: &SessionRecord, stamp: u64) -> Option<usize> {
        self.queued.iter().position(|q| {
            q.ticket == rec.ticket
                && matches!(q.seat, QueuedSeat::Pane(id) if id == rec.id)
                && q.staged_at == rec.launched_at
                && q.queued_at == stamp
                && q.held == Some(CHECK_DELIVERY)
                && q.recipient.as_ref().is_some_and(|dest| dest.matches(rec))
        })
    }

    /// The acknowledged queue entry remains in queue.json until the original
    /// agent reports these words. After a handover it opens held for review.
    pub(super) fn dispatch_staged_queue(&mut self, i: usize, id: Uuid) -> Response {
        let q = &self.queued[i];
        let seat = q.key();
        let Some(rec) = self.pane_of_seat(seat).filter(|r| {
            r.id == id
                && r.kind == SessionKind::Agy
                && r.launched_at == q.staged_at
                && !r.agy_starting()
        }) else {
            return Response::Err {
                message: "original launch unavailable ∙ take the queued words back".into(),
            };
        };
        if self.owed.contains_key(&id)
            || !self.session_takes_words(id)
            || self.relaunches(id, q.plan)
            || rec.on_agy_sign_in()
            || rec.agy_review_count > 0
        {
            return Response::Err {
                message: "original agent is busy ∙ the words stay queued".into(),
            };
        }
        let Some(pane) = rec.pane_key.clone() else {
            return Response::Err {
                message: "original pane unavailable ∙ the words stay queued".into(),
            };
        };
        let target = submission::Target::new(rec);
        let text = q.text.clone();
        let sid = rec.sid16();
        let mut owed = Owed::pasted(seat, q.ack(Ack::QUEUED), now_ms());
        owed.staged_queue = Some(q.queued_at);
        let receipt = owed.receipt_id;
        if q.recipient.as_ref().is_some_and(|original| !original.matches(rec)) {
            return Response::Err {
                message: "original recipient changed ∙ take the queued words back".into(),
            };
        }
        let recipient = crate::askqueue::Recipient {
            pane: pane.clone(),
            conversation: rec.agy_conversation_id.clone(),
            dispatch: None,
        };
        if q.recipient.is_some() {
            self.read_staged_receipt(id);
            return Response::Err {
                message:
                    "delivery unconfirmed ∙ check the original conversation or take back the words"
                        .into(),
            };
        }
        let previous = q.clone();
        self.queued[i].held = Some(CHECK_DELIVERY);
        self.queued[i].recipient = Some(recipient);
        if let Err(error) = self.save_queue() {
            self.queued[i] = previous;
            return Response::Err {
                message: format!("could not checkpoint the queued words: {error}"),
            };
        }
        self.owed.insert(id, owed);
        // The staged words carry a phone's delivery queued with them
        // (T-1679, Carbon B1-R2a).
        self.control_bind_queued(id, receipt);
        let tm = self.backend.clone();
        let tx = self.tx.clone();
        let (result, wait) = channel();
        if let Some(calls) = &mut self.steer_calls {
            calls.push(wait);
        }
        std::thread::spawn(move || {
            let send = || -> Result<()> {
                let seat = AgyStage::from_public(&tm, &sid, &pane)?;
                deliver_from_composer(&tm, &seat, (&tx, id), &text, true, |screen, key| {
                    if let Some(retry) = key {
                        target.permit(&tx, receipt, retry)
                    } else {
                        wait_for_idle_footer(&tm, &seat, screen)?;
                        // Stop can identify an interrupted first turn while the
                        // worker waits for its idle footer. Read its history now.
                        let (reply, history) = channel();
                        tx.send(Msg::AgyQueueHistory(id, reply))
                            .map_err(|_| anyhow::anyhow!("daemon stopped"))?;
                        let transcript = history.recv()?.map_err(anyhow::Error::msg)?;
                        let boundary = transcript
                            .as_deref()
                            .map(|p| {
                                crate::askqueue::TranscriptBoundary::at_end(std::path::Path::new(p))
                            })
                            .transpose()?;
                        let (reply, permit) = channel();
                        tx.send(Msg::AgyQueuePrepared(id, receipt, transcript, boundary, reply))
                            .map_err(|_| anyhow::anyhow!("daemon stopped"))?;
                        // The checkpoint asked the seat (`steer_allowed`)
                        // before saving the dispatch: a hold there leaves the
                        // words queued to retry (T-1672, Carbon R4).
                        permit.recv()?.map_err(anyhow::Error::msg)
                    }
                })
            };
            let sent = send().map_err(|e| e.to_string());
            let _ = tx.send(Msg::AgyQueueSent(id, receipt, sent, result));
        });
        self.broadcast();
        Response::Ok
    }

    pub(super) fn staged_history(&self, id: Uuid) -> Result<Option<String>, String> {
        let rec = self.board.session(id).ok_or("original session unavailable")?;
        if rec.agy_conversation_id.is_some() && rec.transcript_path.is_none() {
            return Err("waiting for the original conversation history".into());
        }
        Ok(rec.transcript_path.clone())
    }

    pub(super) fn prepare_staged_queue(
        &mut self,
        id: Uuid,
        op: ulid::Ulid,
        path: Option<&str>,
        transcript: Option<crate::askqueue::TranscriptBoundary>,
    ) -> Result<(), String> {
        self.steer_allowed(id, op)?;
        if self.staged_history(id)?.as_deref() != path {
            return Err("the original conversation history changed before delivery".into());
        }
        let conversation = self.board.session(id).and_then(|r| r.agy_conversation_id.clone());
        let i = self
            .queued
            .iter()
            .position(|q| {
                matches!(q.seat, QueuedSeat::Pane(s) if s == id) && q.held == Some(CHECK_DELIVERY)
            })
            .ok_or("queued dispatch was withdrawn")?;
        let dest = self.queued[i].recipient.as_mut().ok_or("original recipient unavailable")?;
        dest.conversation = conversation;
        dest.dispatch =
            Some(crate::askqueue::Dispatch { id: op, from_idle: true, transcript, entered: false });
        if let Err(error) = self.save_queue() {
            if let Some(dest) = &mut self.queued[i].recipient {
                dest.dispatch = None;
            }
            return Err(error.to_string());
        }
        // The paste follows at once (T-1674, Astra round 8 H4a): from here a
        // phone's delivery ended reads `unknown`.
        if self.control_rides(id, op) {
            self.control_pasted(id);
        }
        Ok(())
    }

    pub(super) fn staged_queue_sent(
        &mut self,
        id: Uuid,
        op: ulid::Ulid,
        sent: Result<(), String>,
    ) -> Result<(), String> {
        let current = self.owed.get(&id).is_some_and(|o| o.receipt_id == op);
        let rides = self.control_rides(id, op);
        if sent.is_err() && current {
            self.drop_owed(id);
            // Back in the queue, the delivery waits there again (T-1679,
            // Carbon B1-R2a).
            self.control_unbind(id, op);
        }
        let held = sent.as_ref().is_err_and(|e| e == super::REMOTE_CONTROL_HELD);
        let (mut after_paste, mut refused) = (false, false);
        if let Some(q) =
            self.queued.iter_mut().find(|q| matches!(q.seat, QueuedSeat::Pane(s) if s == id))
        {
            if let Some(attempt) =
                q.recipient.as_mut().and_then(|r| r.dispatch.as_mut()).filter(|d| d.id == op)
            {
                if sent.is_ok() {
                    attempt.entered = true;
                    self.save_queue().map_err(|e| e.to_string())?;
                    self.read_staged_receipt(id);
                } else {
                    // The dispatch was written and its paste let go: the
                    // words may be in the box (T-1672, D4, Carbon B2).
                    after_paste = current;
                }
            } else if current && sent.is_err() {
                // The checkpoint worker refused before releasing a key.
                // On restart this is still an original, unattempted launch
                // ask. Held for the seat, it is the queue's to send again
                // once a phone's words may go in (T-1672, Carbon B2); else a
                // person's to retry.
                q.held = if held { None } else { Some(RETRY_READY) };
                q.recipient = None;
                refused = !held;
                self.save_queue().map_err(|e| e.to_string())?;
            }
        }
        if after_paste && rides {
            self.control_pasted(id);
            self.control_cancel(id);
        }
        if refused {
            self.control_send_now_refused(id);
        }
        self.broadcast();
        sent
    }

    /// A native receipt can outlive the transient paste window and the
    /// writer. Read only the original transcript, from this dispatch's own
    /// checkpoint, and revalidate the operation after the worker returns.
    fn staged_attempt(&self, id: Uuid) -> Option<(usize, &crate::askqueue::Dispatch)> {
        let rec = self.board.session(id).filter(|r| r.state.has_pane())?;
        let (i, q) = self.queued.iter().enumerate().find(|(_, q)| {
            matches!(q.seat, QueuedSeat::Pane(s) if s == id)
                && q.ticket == rec.ticket
                && q.staged_at == rec.launched_at
        })?;
        let dest = q.recipient.as_ref().filter(|r| r.matches(rec))?;
        Some((i, dest.dispatch.as_ref().filter(|d| d.from_idle && d.entered)?))
    }

    /// The first turn may establish the original process's conversation.
    /// Only its lead prompt hook, from that pane with those exact words,
    /// can fill a previously unknown recipient.
    pub(super) fn native_staged_receipt(&mut self, id: Uuid, words: &str) {
        let Some(rec) = self.board.session(id) else { return };
        let Some(lead) = rec.agy_conversation_id.clone() else { return };
        let Some(q) = self.queued.iter_mut().find(|q| {
            matches!(q.seat, QueuedSeat::Pane(s) if s == id)
                && q.staged_at == rec.launched_at
                && q.text == words
        }) else {
            return;
        };
        let Some(dest) = q.recipient.as_mut().filter(|r| r.matches(rec) && r.dispatch.is_some())
        else {
            return;
        };
        if dest.conversation.is_none() {
            dest.conversation = Some(lead);
            self.persist_queue();
        }
        self.read_staged_receipt(id);
    }

    pub(super) fn read_staged_receipt(&self, id: Uuid) {
        let Some((i, attempt)) = self.staged_attempt(id) else { return };
        if self.queued[i].recipient.as_ref().and_then(|r| r.conversation.as_ref()).is_none() {
            return;
        }
        let Some(path) = self.board.session(id).and_then(|r| r.transcript_path.clone()) else {
            return;
        };
        let (op, boundary) = (attempt.id, attempt.transcript.clone());
        let text = self.queued[i].text.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            if crate::agents::agy::confirms_dispatch(
                std::path::Path::new(&path),
                boundary.as_ref(),
                &text,
            ) {
                let _ = tx.send(Msg::AgyQueueConfirmed(id, op));
            }
        });
    }

    pub(super) fn confirm_staged_queue(&mut self, id: Uuid, op: ulid::Ulid) {
        if let Some((i, attempt)) = self.staged_attempt(id) {
            if attempt.id == op {
                self.queued.remove(i);
                self.persist_queue();
                // The transcript holds the words: a phone's delivery is
                // `submitted`, its owed entry gone or not (T-1672, Carbon B2).
                if self.control_rides(id, op) {
                    self.control_submitted(id);
                }
                self.broadcast();
            }
        }
    }

    pub(super) fn staged_queue_received(
        &mut self,
        id: Uuid,
        pane: Option<&str>,
        words: Option<&str>,
    ) -> bool {
        let Some(stamp) = self.owed.get(&id).and_then(|o| o.staged_queue) else { return false };
        let Some(rec) = self.board.session(id) else { return false };
        let Some(i) = self.pending_staged_dispatch(rec, stamp) else { return false };
        rec.pane_key.as_deref() == pane && Some(self.queued[i].text.as_str()) == words
    }

    pub(super) fn start_agy_staged(
        &mut self,
        mut rec: SessionRecord,
        cwd: PathBuf,
        launch: Vec<String>,
        submit: bool,
        prompt: Option<String>,
    ) -> Response {
        let id = rec.id;
        let ticket = rec.ticket;
        let token = Uuid::new_v4();
        let now = now_ms();
        rec.agy_startup = Some(token);
        rec.launched_at = Some(now);
        rec.unsent = Some(mesimon_core::board::Unsent {
            text: prompt.unwrap_or_default(),
            // A helper's prompt is its whole first turn (T-2033).
            brief: rec.role.is_none(),
            crown_launch: rec.started_by.is_some(),
            ..Default::default()
        });
        rec.pending_submit = submit;
        rec.detail = Some("agy is starting".into());
        self.machines.insert(id, Machine::new(rec.state.clone(), now));
        self.board.sessions.push(rec);
        self.stamp_tier(id);
        self.picked_by_agent(ticket);
        self.lock_worktree(ticket, id);
        self.persist_and_notify();
        let title = self
            .board
            .ticket(ticket)
            .filter(|_| !submit)
            .map(|t| t.title.trim().to_owned())
            .filter(|s| !s.is_empty());
        self.after_session_save(true, move |d, saved| {
            if d.board.session(id).and_then(|r| r.agy_startup) != Some(token) {
                return;
            }
            if let Err(error) = saved {
                d.agy_published(id, token, Err(error));
                return;
            }
            // An assistant's start (T-2050): its grant and switch are read
            // again here, after the save and before the pane is asked for,
            // so a revoke during the save launches nothing.
            if let Some(why) = d.assistant_staged_refusal(id) {
                d.agy_published(id, token, Err(why));
                return;
            }
            let tm = d.backend.clone();
            let tx = d.tx.clone();
            let boot_wait = boot_wait();
            std::thread::spawn(move || {
                let seat = stage(id, token);
                let launch = || -> Result<_> {
                    let pane = seat.spawn(&tm, &cwd, &launch)?;
                    let outcome = initialize(&tm, &seat, boot_wait)?;
                    let outcome = match (outcome, title) {
                        (Publication::Ready, Some(title)) => {
                            if seat.screen(&tm).is_ok_and(|s| composer::empty_agy_input(&s))
                                && seat.prefill(&tm, &title).is_ok()
                            {
                                // The provider's repaint, rather than a tmux paste receipt,
                                // is the frame the attaching client should first see.
                                let by = Instant::now() + Duration::from_millis(1500);
                                loop {
                                    if seat.screen(&tm).is_ok_and(|s| {
                                        composer::holds_only_as(composer::AGY, &s, &title)
                                    }) {
                                        break Publication::Prefilled(title);
                                    }
                                    if Instant::now() >= by {
                                        break Publication::Unsent;
                                    }
                                    std::thread::sleep(Duration::from_millis(24));
                                }
                            } else {
                                Publication::Unsent
                            }
                        }
                        (outcome, _) => outcome,
                    };
                    // tmux dates even a client ejected by the private
                    // stage's hook. Let that second end before publication
                    // so the fresh baseline cannot mistake it for a visit
                    // to the public pane. Never move t0 after the paste.
                    if outcome == Publication::Ready {
                        let now = now_ms();
                        if !seat.private_detached_since(&tm, now / 1000) {
                            std::thread::sleep(Duration::from_millis(1000 - now % 1000));
                        }
                    }
                    seat.publish(&tm)?;
                    Ok((pane, outcome))
                };
                let result = launch().map_err(|e| e.to_string());
                if result.is_err() {
                    seat.discard_private(&tm);
                }
                let _ = tx.send(Msg::AgyPublished(id, token, result));
            });
        });
        Response::Spawned { id, fresh: false }
    }

    /// The ordinary launch ledger releases the original title or prompt once.
    /// A fresh worker read closes the gap since the sampler saw the composer.
    pub(super) fn agy_launch_input(
        &mut self,
        id: Uuid,
        token: Uuid,
        words: String,
        title: Option<String>,
    ) {
        if title.is_none() {
            let pane = self.pane_of(id);
            if let Some(owed) = self.owed.get_mut(&id) {
                owed.track_agy_command(&words, pane);
                if matches!(owed.agy_command, Some(AgyCommand::Clear { .. })) {
                    // The title may arrive before the worker reports Enter.
                    owed.sent_at = None;
                }
            }
        }
        let tm = self.backend.clone();
        let tx = self.tx.clone();
        let receipt = self.owed.get(&id).map(|o| o.receipt_id);
        let target = self.board.session(id).map(submission::Target::new);
        let (result, wait) = channel();
        if let Some(calls) = &mut self.steer_calls {
            calls.push(wait);
        }
        std::thread::spawn(move || {
            let seat = stage(id, token);
            // `after_paste`: the first look let the paste go (T-1672, Carbon
            // B1), so whatever fails from here may have left words in the box.
            let (mut held, mut after_paste) = (None, false);
            let sent =
                deliver_from_composer(&tm, &seat, (&tx, id), &words, title.is_none(), |_, key| {
                    let check = match (receipt, key) {
                        (Some(op), Some(retry)) => target
                            .as_ref()
                            .context("original agent unavailable")?
                            .permit(&tx, op, retry),
                        (Some(op), None) => steer::check(&tx, id, op, steer::Look::Paste)
                            .map_err(anyhow::Error::msg),
                        (None, None) if title.is_some() => Ok(()),
                        _ => anyhow::bail!("the message is no longer pending"),
                    };
                    if let Err(e) = check {
                        if e.to_string() == super::REMOTE_CONTROL_HELD {
                            held = Some(if key.is_none() {
                                HeldAt::BeforePaste
                            } else {
                                HeldAt::BeforeEnter
                            });
                        }
                        return Err(e);
                    }
                    after_paste = true;
                    Ok(())
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(Msg::AgyLaunchInput(
                id,
                token,
                receipt,
                title,
                LaunchOutcome { sent: sent.is_ok(), held, after_paste },
            ));
            let _ = result.send(sent);
        });
    }

    pub(super) fn agy_launch_input_done(
        &mut self,
        id: Uuid,
        token: Uuid,
        receipt: Option<ulid::Ulid>,
        title: Option<String>,
        outcome: LaunchOutcome,
    ) {
        let effects = receipt.and_then(|op| self.steer_effects.remove(&op)).unwrap_or_default();
        if outcome.sent {
            for apply in effects {
                apply(self, true);
            }
            return self.settle_agy_launch_input(id, token, receipt, title, outcome);
        }
        // Not in: whether the words are parked to go again is settled first,
        // for the effects that ask (T-2145).
        self.settle_agy_launch_input(id, token, receipt, title, outcome);
        for apply in effects {
            apply(self, false);
        }
    }

    fn settle_agy_launch_input(
        &mut self,
        id: Uuid,
        token: Uuid,
        receipt: Option<ulid::Ulid>,
        title: Option<String>,
        outcome: LaunchOutcome,
    ) {
        let LaunchOutcome { sent, held, after_paste } = outcome;
        if receipt.is_some_and(|r| self.owed.get(&id).is_none_or(|o| o.receipt_id != r)) {
            return;
        }
        // Only the launch input carrying a phone's words settles them
        // (T-1679, Carbon B1-R2b).
        let phone = receipt.is_some_and(|r| self.control_rides(id, r));
        let Some(rec) =
            self.board.sessions.iter_mut().find(|r| r.id == id && r.agy_startup == Some(token))
        else {
            return;
        };
        if let Some(title) = title {
            if sent {
                rec.agy_startup = None;
                rec.unsent = None;
                self.title_typed(id, &title);
            }
        } else if sent {
            if let Some(owed) = self.owed.get_mut(&id) {
                owed.mark_sent(now_ms());
                if owed.sent.as_ref().is_some_and(|p| p.brief) {
                    rec.ticket_read = true;
                }
            }
            if let Some(receipt) = receipt {
                self.merges.notice_arrived(receipt);
            }
            // Pasted and entered: a phone's delivery is `submitted`, as on
            // the paste road (T-1672, Carbon N2), whenever agy's prompt hook
            // comes.
            if phone {
                self.control_submitted(id);
            }
        } else if held == Some(HeldAt::BeforePaste) {
            // Nothing went in (T-1672, Carbon R4): the words are parked
            // again, with their clocks, and the agy road sends them once the
            // seat serves; the phone's delivery is kept.
            rec.pending_submit = true;
            if let Some(owed) = self.owed.get_mut(&id) {
                // Parked words have no give-up clock (T-1674, Astra round 8
                // H4a), as a launch entry's: the paste's would drop them, and
                // the phone's delivery with them, while the seat still holds.
                owed.repark();
                let now = now_ms();
                owed.next_press = Some(now + SUBMIT_RETRY_MS);
                owed.ready_by = Some(now + composer_wait_ms());
            }
        } else {
            rec.detail =
                Some("launch interrupted ∙ check the original pane before resending".into());
            // Pasted and stopped before its Enter (T-1672, D4, Carbon B1): no
            // Enter goes, the words may be in the box, and the phone hears
            // `unknown`. Stopped before the paste, nothing went in: it hears
            // `rejected`, and its keys are free again.
            if phone && (after_paste || held == Some(HeldAt::BeforeEnter)) {
                self.control_pasted(id);
                self.control_cancel(id);
            } else if phone {
                self.control_unsent(id);
            }
            if self.drop_owed(id).is_some_and(|o| o.crown_launch) {
                if after_paste || held == Some(HeldAt::BeforeEnter) {
                    self.hear_launch_unconfirmed(id, "stopped part-way, and its box may hold it");
                } else {
                    self.hear_launch_unsent(id, "its composer changed before the words went in");
                }
            }
        }
        self.settle_agy_clear(id);
        self.persist_and_notify();
    }

    pub(super) fn agy_published(
        &mut self,
        id: Uuid,
        token: Uuid,
        result: Result<(String, Publication), String>,
    ) {
        // The worker can finish after cancellation. A repeated receipt for
        // the already-published pane owns neither another submit nor a reap.
        if self.board.session(id).is_some_and(|r| {
            r.state.has_pane()
                && result.as_ref().is_ok_and(|(pane, _)| r.pane_key.as_ref() == Some(pane))
        }) {
            return;
        }
        let Some(rec) =
            self.board.sessions.iter_mut().find(|r| r.id == id && r.agy_startup == Some(token))
        else {
            let tm = self.backend.clone();
            std::thread::spawn(move || stage(id, token).discard(&tm));
            return;
        };
        let submit = std::mem::take(&mut rec.pending_submit);
        let mut gave_up = false;
        // Up on the shared checkout for want of a worktree: said of the
        // ticket now, and never of one that did not come up (T-2134).
        let up = (result.is_ok() && rec.state.has_pane()).then_some(rec.ticket);
        match result {
            Ok((pane, outcome)) => {
                rec.pane_key = Some(pane);
                let crown_launch = rec.unsent.as_ref().is_some_and(|u| u.crown_launch);
                let (ticket, seat) = (rec.ticket, rec.seat_key());
                let brief = rec.role.is_none();
                if rec.detail.as_deref() == Some("agy is starting") {
                    rec.detail = None;
                }
                if let Publication::Prefilled(title) = outcome {
                    rec.agy_startup = None;
                    if rec.unsent.take().is_some() {
                        rec.typed_title = Some(title);
                    }
                } else if outcome != Publication::Unsent && rec.state.has_pane() {
                    match rec.unsent.as_ref() {
                        None => rec.agy_startup = None, // A native prompt already won the handoff.
                        Some(prompt) if submit && outcome == Publication::Ready => {
                            let text = prompt.text.clone();
                            rec.pending_submit = true;
                            let parked = Parked { text, brief, title: brief };
                            let words = self.launch_words(ticket, &parked);
                            let mut owed = Owed::pasted(seat, Ack::PROMPT, now_ms());
                            owed.crown_launch = crown_launch;
                            owed.resend_words = Some(words.clone());
                            owed.sent = Some(parked);
                            self.owed.insert(id, owed);
                            self.agy_launch_input(id, token, words, None);
                        }
                        Some(prompt) if submit => {
                            let parked = Parked { text: prompt.text.clone(), brief, title: brief };
                            let words = self.launch_words(ticket, &parked);
                            self.park(id, ticket, parked, Ack::PROMPT);
                            let owed = self.owed.get_mut(&id).expect("park recorded the prompt");
                            owed.crown_launch = crown_launch;
                            owed.resend_words = Some(words);
                        }
                        Some(_) => {
                            if let Some(t) = self.board.ticket(ticket) {
                                self.agy_prefills.insert(id, (t.title.trim().to_owned(), now_ms()));
                            }
                        }
                    }
                } else {
                    rec.detail = Some("agy tools unavailable ∙ launch unsent".into());
                    gave_up = submit;
                }
            }
            Err(error) => {
                rec.agy_startup = None;
                if rec.detail.as_deref() == Some("agy is starting") {
                    rec.detail = None;
                }
                if rec.state.has_pane() {
                    rec.detail = Some(format!("agy startup failed ∙ {error}"));
                    rec.set_state(SessionState::Exited { reason: ExitReason::Crashed });
                    self.machines.insert(id, Machine::new(rec.state.clone(), now_ms()));
                }
            }
        }
        if let Some(ticket) = up {
            self.stamp_fallback(ticket, id);
        }
        // An assistant's start (T-2050) is `applied` from here, where its
        // pane is published, and failed where it was not.
        self.assistant_staged_settled(id);
        if gave_up {
            self.hear_launch_unsent(id, "agy did not list mesimon's tools in time");
        }
        self.persist_and_notify();
    }
}

/// A restarted writer never replays registry or prompt keys. Publish the
/// marked physical pane before the ordinary sid16 reconciliation, retaining
/// the original launch words in the session's existing unsent field.
pub(super) fn recover(tm: &TmuxBackend, board: &mut Board) -> Vec<String> {
    let mut unowned = Vec::new();
    for rec in &mut board.sessions {
        let Some(token) = rec.agy_startup else { continue };
        let seat = stage(rec.id, token);
        if !rec.state.has_pane() {
            // Parked or ended since: how it ended stands (T-2086).
            seat.discard_private(tm);
            rec.agy_startup = None;
            continue;
        }
        if seat.publish(tm).is_ok() || seat.published(tm) {
            rec.pane_key = tm.pane_key(&rec.sid16()).ok();
        } else if rec.pane_key.is_some() && tm.pane_key(&rec.sid16()).ok() == rec.pane_key {
            // The very pane the record holds: a wake's plain one, saved with
            // the first launch's token by a daemon before T-2086.
            rec.agy_startup = None;
            continue;
        } else {
            rec.agy_startup = None;
            // Never claim a replacement merely because it has our public name.
            seat.discard_private(tm);
            unowned.push(rec.sid16());
            rec.set_state(SessionState::Exited { reason: ExitReason::Crashed });
            rec.pane_key = None;
        }
        // The last daemon told nobody of a launch still under way (T-2140).
        rec.unsent_handed_over = std::mem::take(&mut rec.pending_submit) && rec.unsent.is_some();
        rec.detail =
            Some("agy startup interrupted ∙ check the original pane before resending".into());
    }
    unowned
}

#[cfg(test)]
mod tests {
    use super::*;

    const REGISTRY_WAIT: Duration = Duration::from_millis(REGISTRY_WAIT_MS);

    #[test]
    fn staged_submission_of_a_long_agy_brief_loses_ownership_on_attachment() {
        use std::io::Write;
        use std::process::Stdio;
        let long = format!("{}\n{}", "a".repeat(1001), "b".repeat(498));
        let brief = format!("{}\n\n{}End", mesimon_core::brief::TEXT, "ticket line\n".repeat(11));
        for (words, attach) in [
            (&long, "never"),
            (&long, "between"),
            (&brief, "never"),
            (&brief, "between"),
            (&brief, "attached"),
        ] {
            let dir = tempfile::tempdir_in("/tmp").unwrap();
            let socket = dir.path().join("t.sock");
            let tm = TmuxBackend::new(socket.clone(), dir.path(), None).unwrap();
            let id = Uuid::new_v4();
            let seat = stage(id, Uuid::new_v4());
            let argv = [
                "/bin/sh".into(),
                "-c".into(),
                r#"exec python3 -u -c "$1" '>' --fold >received"#.into(),
                "sh".into(),
                include_str!("../../../mesimon/tests/common/editor.py").into(),
            ];
            seat.spawn(&tm, dir.path(), &argv).unwrap();
            seat.publish(&tm).unwrap();
            let until = Instant::now() + Duration::from_secs(5);
            while !composer::empty_agy_input(&seat.public_screen(&tm).unwrap()) {
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(20));
            }
            let (tx, _rx) = channel();
            let sid = &id.simple().to_string()[..16];
            let mut active = None;
            let result = deliver_from_composer(&tm, &seat, (&tx, id), words, true, |_, key| {
                if key.is_some() && attach != "never" {
                    let mut client = mesimon_backend_tmux::client_at(&socket)
                        .args(["-C", "attach-session", "-t", sid])
                        .stdin(Stdio::piped())
                        .stdout(Stdio::null())
                        .spawn()?;
                    if attach == "between" {
                        // Checking only current clients would submit these words.
                        client.stdin.take().unwrap().write_all(b"detach-client\n")?;
                        assert!(client.wait()?.success());
                    } else {
                        while !tm.has_clients(sid)? {
                            assert!(Instant::now() < until);
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        active = Some(client);
                    }
                }
                Ok(())
            });
            if let Some(mut client) = active {
                client.stdin.take().unwrap().write_all(b"detach-client\n").unwrap();
                assert!(client.wait().unwrap().success());
            }
            let received = std::fs::read_to_string(dir.path().join("received")).unwrap();
            tm.kill_server().unwrap();
            assert_eq!(result.is_ok(), attach == "never", "{result:?}");
            assert_eq!(
                received,
                if attach != "never" { String::new() } else { format!("{words}\n") }
            );
        }
    }

    #[test]
    fn late_receipt_checks_its_durable_dispatch_after_the_owed_window_or_restart() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let path = dir.path().join("transcript.jsonl");
        let rec = &mut d.board.sessions[0];
        let (id, ticket) = (rec.id, rec.ticket);
        rec.kind = SessionKind::Agy;
        rec.launched_at = Some(7);
        rec.pane_key = Some("123:%2".into());
        let q = &mut d.queued[0];
        q.staged_at = Some(7);
        q.held = Some(CHECK_DELIVERY);
        q.recipient = Some(crate::askqueue::Recipient {
            pane: "123:%2".into(),
            conversation: None,
            dispatch: None,
        });
        let mut owed = Owed::pasted(SeatKey::primary(ticket), Ack::QUEUED, now_ms());
        owed.staged_queue = Some(q.queued_at);
        let op = owed.receipt_id;
        d.owed.insert(id, owed);

        // The replacement writer learned the conversation from Stop while
        // the dispatch was waiting for the first turn's idle composer.
        let old = d.staged_history(id).unwrap();
        assert!(old.is_none());
        d.board.sessions[0].agy_conversation_id = Some("a111".into());
        d.board.sessions[0].transcript_path = Some(path.display().to_string());
        let step = |index, words: &str| {
            serde_json::json!({
                "step_index": index, "source": "USER_EXPLICIT", "type": "USER_INPUT", "content": words
            })
        };
        std::fs::write(&path, format!("{}\n", step(5, "first turn"))).unwrap();
        assert!(d.prepare_staged_queue(id, op, old.as_deref(), None).is_err());
        let boundary = crate::askqueue::TranscriptBoundary::at_end(&path).unwrap();
        d.prepare_staged_queue(id, op, path.to_str(), Some(boundary)).unwrap();
        let q = &mut d.queued[0];
        let recipient = q.recipient.as_mut().unwrap();
        assert_eq!(recipient.conversation.as_deref(), Some("a111"));
        recipient.dispatch.as_mut().unwrap().entered = true;
        q.held = Some("review delivery after restart");
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, "{}", step(7, &q.text)).unwrap();
        d.owed.remove(&id);
        d.save_queue().unwrap();
        assert!(d.owed.is_empty());
        d.read_staged_receipt(id);
        let Msg::AgyQueueConfirmed(_, proof) = rx.recv_timeout(Duration::from_secs(2)).unwrap()
        else {
            panic!("missing native proof")
        };
        assert_eq!(proof, op);
        d.confirm_staged_queue(id, ulid::Ulid::new());
        assert_eq!(d.queued.len(), 1);
        d.board.sessions[0].pane_key = Some("123:%3".into());
        d.confirm_staged_queue(id, proof);
        assert_eq!(d.queued.len(), 1);
        d.board.sessions[0].pane_key = Some("123:%2".into());
        let attempt = d.queued[0].recipient.as_mut().unwrap().dispatch.as_mut().unwrap();
        // A pending dispatch from a previous build could be behind native
        // pane input. Its entered flag alone never assigns it this occurrence.
        let mut legacy = serde_json::to_value(&*attempt).unwrap();
        legacy.as_object_mut().unwrap().remove("from_idle");
        *attempt = serde_json::from_value(legacy).unwrap();
        d.confirm_staged_queue(id, proof);
        assert_eq!(d.queued.len(), 1);
        let attempt = d.queued[0].recipient.as_mut().unwrap().dispatch.as_mut().unwrap();
        attempt.from_idle = true;
        attempt.entered = false;
        d.confirm_staged_queue(id, proof);
        assert_eq!(d.queued.len(), 1); // A pre-Enter crash is still uncertain.
        d.queued[0].recipient.as_mut().unwrap().dispatch.as_mut().unwrap().entered = true;
        d.confirm_staged_queue(id, proof);
        d.confirm_staged_queue(id, proof);
        assert!(d.queued.is_empty());
        assert!(crate::askqueue::load_or_recover(&d.paths).0.is_empty());
    }

    #[test]
    fn interrupted_queue_checks_the_recipient_and_retires_only_on_its_native_words() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let rec = &mut d.board.sessions[0];
        let (ticket, id) = (rec.ticket, rec.id);
        rec.kind = SessionKind::Agy;
        rec.launched_at = Some(7);
        rec.pane_key = Some("123:%2".into());
        rec.agy_conversation_id = Some("b222".into());
        let q = &mut d.queued[0];
        q.staged_at = Some(7);
        q.held = Some(CHECK_DELIVERY);
        q.recipient = Some(crate::askqueue::Recipient {
            pane: "123:%2".into(),
            conversation: Some("a111".into()),
            dispatch: None,
        });
        let words = q.text.clone();
        let stamp = q.queued_at;
        d.save_queue().unwrap();
        assert!(matches!(d.send_queued_ask(SeatKey::primary(ticket)), Response::Err { .. }));
        assert_eq!(d.queued[0].text, words);
        d.board.sessions[0].agy_conversation_id = Some("a111".into());
        let mut owed = Owed::pasted(SeatKey::primary(ticket), Ack::QUEUED, now_ms());
        owed.staged_queue = Some(stamp);
        d.owed.insert(id, owed);
        let mut frame =
            super::super::queued_person_push_tests::prompt_frame(id, Road::Hooks, &words);
        frame.event = crate::agents::agy::PRE_INVOCATION.into();
        frame.payload =
            serde_json::json!({"conversationId":"a111", "invocationNum":0, "lastUserInput":words});
        frame.pane = Some("123:%3".into());
        d.ack_prompt_hook(SeatKey::primary(ticket), id, &frame);
        assert_eq!(d.queued.len(), 1);
        frame.pane = Some("123:%2".into());
        frame.payload["conversationId"] = "b222".into();
        d.ack_prompt_hook(SeatKey::primary(ticket), id, &frame);
        assert_eq!(d.queued.len(), 1);
        frame.payload["conversationId"] = "a111".into();
        frame.payload["invocationNum"] = 1.into();
        d.ack_prompt_hook(SeatKey::primary(ticket), id, &frame);
        assert_eq!(d.queued.len(), 1);
        frame.payload["invocationNum"] = 0.into();
        frame.payload["lastUserInput"] = "other words".into();
        d.ack_prompt_hook(SeatKey::primary(ticket), id, &frame);
        assert!(!d.owed.contains_key(&id));
        let (entries, _, _) = crate::askqueue::load_or_recover(&d.paths);
        assert_eq!(entries[0].text, words);
        assert!(matches!(&entries[0].seat, crate::askqueue::PersistedSeat::Staged {
            recipient: Some(original), .. } if original.pane == "123:%2" && original.conversation.as_deref() == Some("a111")));
    }

    #[test]
    fn a_replacement_pane_ends_the_first_launch() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let rec = &mut d.board.sessions[0];
        let id = rec.id;
        rec.kind = SessionKind::Agy;
        rec.agy_startup = Some(Uuid::new_v4());
        rec.pane_key = Some("123:%1".into());
        d.reseat_pane(id, "123:%2".into());
        let rec = d.board.session(id).unwrap();
        assert_eq!((rec.pane_key.as_deref(), rec.agy_startup), (Some("123:%2"), None));
    }

    #[test]
    fn publication_is_idempotent_and_a_prompt_winning_the_handoff_is_never_replayed() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let rec = &mut d.board.sessions[0];
        let id = rec.id;
        let token = Uuid::new_v4();
        rec.kind = SessionKind::Agy;
        rec.agy_startup = Some(token);
        rec.pending_submit = true;
        rec.pane_key = None;
        rec.unsent = None; // A real UserPromptSubmit consumed the checkpoint before publication.
        let pane = "357:%2";
        d.agy_published(id, token, Ok((pane.into(), Publication::Ready)));
        assert!(!d.owed.contains_key(&id));
        assert!(d.board.session(id).unwrap().agy_startup.is_none());

        d.agy_published(id, token, Ok((pane.into(), Publication::Ready)));
        assert!(!d.owed.contains_key(&id));
        assert_eq!(d.board.session(id).unwrap().pane_key.as_deref(), Some(pane));
    }

    fn registry_run(rows: &[&str], expected: Publication) -> Duration {
        use mesimon_backend_tmux::InputScreen;
        use std::cell::Cell;

        let start = Instant::now();
        let clock = Cell::new(start);
        let last_key = Cell::new(None);
        let mut keys = Vec::new();
        let mut restored = 0;
        let rule = "─".repeat(80);
        let got = drive_initialize(
            Duration::from_secs(30),
            REGISTRY_WAIT,
            || clock.get(),
            || {
                let mut lines = vec![rule.clone(), "> ".into(), rule.clone()];
                let cursor = match last_key.get() {
                    None => (2, 1),
                    Some(RegistryKey::List) => {
                        lines[1] = "> /mcp".into();
                        (6, 1)
                    }
                    Some(RegistryKey::Enter) => {
                        lines.push("MCP Servers".into());
                        lines.push("Plugins (~/.gemini/config/plugins)".into());
                        lines.extend(rows.iter().map(|s| s.to_string()));
                        lines.push("Keyboard: ↑/↓ Navigate  enter Actions  esc Exit".into());
                        (0, 5)
                    }
                    Some(RegistryKey::Close) => {
                        restored += 1;
                        (2, 1)
                    }
                    Some(RegistryKey::Clear) => panic!("cleared an open registry"),
                };
                Ok(InputScreen { lines, cursor: Some(cursor) })
            },
            |key| {
                keys.push(key);
                last_key.set(Some(key));
                Ok(())
            },
            || clock.set(clock.get() + Duration::from_millis(50)),
        )
        .unwrap();
        assert_eq!(got, expected);
        assert_eq!(keys, [RegistryKey::List, RegistryKey::Enter, RegistryKey::Close]);
        assert_eq!(restored, 2, "publish only after two empty composer frames");
        clock.get() - start
    }

    const SENTRY: &str = "   ✓ sentry  [Authed]  Tools: add_issue_note, add_team_to_project, analyze_issue_with_seer, create_alert_rule, create_dashboard, +80 more";

    #[test]
    fn registry_accepts_agy_1_6_truncated_tools() {
        registry_run(
            &[">  ✓ mesimon  Tools: accept_plan, answer_agent, archive_ticket, ask_agent, ask_board, +23 more", SENTRY],
            Publication::Ready,
        );
    }

    #[test]
    fn the_registry_wait_s_override_only_shortens_it() {
        let ms = |raw: &str| registry_wait_of(Some(raw.into()));
        assert_eq!(ms("1500"), Duration::from_millis(1500));
        for raw in ["15001", "18446744073709551615", "0", "soon"] {
            assert_eq!(ms(raw), REGISTRY_WAIT, "{raw}");
        }
        assert_eq!(registry_wait_of(None), REGISTRY_WAIT);
    }

    /// The measured spread (T-2140): 0.3 to 1.5 s on an ordinary busy Mac, so
    /// a start several times slower is still a start.
    #[test]
    fn registry_waits_out_a_slow_shim_under_load() {
        use mesimon_backend_tmux::InputScreen;
        use std::cell::Cell;
        let base = Instant::now();
        let (clock, last) = (Cell::new(base), Cell::new(None));
        let rule = "─".repeat(80);
        let got = drive_initialize(
            Duration::from_secs(30),
            REGISTRY_WAIT,
            || clock.get(),
            || {
                let mut lines = vec![rule.clone(), "> ".into(), rule.clone()];
                let mut cursor = (2, 1);
                if last.get() == Some(RegistryKey::List) {
                    (lines[1], cursor) = ("> /mcp".into(), (6, 1));
                } else if last.get() == Some(RegistryKey::Enter) {
                    let row = if clock.get() - base < Duration::from_secs(8) {
                        ">  ⣷ mesimon  initializing..."
                    } else {
                        ">  ✓ mesimon  Tools: accept_plan, answer_agent, +26 more"
                    };
                    lines.extend(["MCP Servers", row, "Keyboard: esc Exit"].map(String::from));
                    cursor = (0, 4);
                }
                Ok(InputScreen { lines, cursor: Some(cursor) })
            },
            |key| {
                last.set(Some(key));
                Ok(())
            },
            || clock.set(clock.get() + Duration::from_millis(50)),
        );
        assert_eq!(got.unwrap(), Publication::Ready);
    }

    #[test]
    fn registry_closes_on_timeout() {
        let elapsed = registry_run(&[">  mesimon  Initializing…", SENTRY], Publication::Unsent);
        assert!(elapsed >= REGISTRY_WAIT);
    }

    #[test]
    fn registry_requires_tools_on_the_checked_mesimon_row() {
        registry_run(&[">  ✓ mesimon", SENTRY], Publication::Unsent);
    }

    #[test]
    fn registry_closes_on_connection_failure() {
        let elapsed =
            registry_run(&[">  ✗ mesimon  Connection closed", SENTRY], Publication::Unsent);
        assert!(elapsed < REGISTRY_WAIT);
    }

    #[test]
    fn registry_requires_mesimon_even_when_sentry_is_connected() {
        registry_run(&[SENTRY], Publication::Unsent);
    }

    #[test]
    fn registry_accepts_full_tools() {
        registry_run(&[">  ✓ mesimon  Tools: get_ticket, list_board"], Publication::Ready);
    }

    #[test]
    fn cold_boot_gets_composer_wait_before_registry_window_and_clears_stalled_command() {
        use mesimon_backend_tmux::InputScreen;
        let rule = "─".repeat(80);
        let screen = |lines: Vec<String>, cursor| InputScreen { lines, cursor };
        let blank = || screen(vec![String::new()], None);
        let empty_plan = || {
            screen(
                vec![
                    rule.clone(),
                    "> Plan mode: research & plan only (shift+tab to cycle)".into(),
                    rule.clone(),
                    "? for shortcuts   plan · Gemini 4 Carbon · high".into(),
                ],
                Some((2, 1)),
            )
        };
        let typed_mcp = || screen(vec![rule.clone(), "> /mcp".into(), rule.clone()], Some((6, 1)));
        let listed_panel = || {
            screen(
                vec![
                    rule.clone(),
                    "> Plan mode: research & plan only (shift+tab to cycle)".into(),
                    rule.clone(),
                    "MCP Servers".into(),
                    ">  ✓ mesimon  Tools: get_ticket, list_board".into(),
                    "Keyboard: ↑/↓ Navigate  enter Actions  esc Exit".into(),
                ],
                Some((0, 4)),
            )
        };

        // 34 s cold initAuth (> 30 s COMPOSER_WAIT_MS, T-1505), then 200 ms /mcp warmup in Plan mode.
        let base = Instant::now();
        let clock = std::cell::Cell::new(base);
        let mut keys = Vec::new();
        let mut phase = 0usize;
        let got = drive_initialize(
            Duration::from_millis(BOOT_WAIT_MS),
            REGISTRY_WAIT,
            || clock.get(),
            || {
                let s = match phase {
                    0 => {
                        clock.set(base + Duration::from_millis(34_000));
                        phase = 1;
                        blank()
                    }
                    1 => {
                        phase = 2;
                        empty_plan()
                    }
                    2 => {
                        clock.set(clock.get() + Duration::from_millis(50));
                        phase = 3;
                        typed_mcp()
                    }
                    3 => {
                        clock.set(clock.get() + Duration::from_millis(100));
                        phase = 4;
                        listed_panel()
                    }
                    4 => {
                        clock.set(clock.get() + Duration::from_millis(25));
                        phase = 5;
                        empty_plan()
                    }
                    _ => {
                        clock.set(clock.get() + Duration::from_millis(25));
                        empty_plan()
                    }
                };
                Ok(s)
            },
            |k| {
                keys.push(k);
                Ok(())
            },
            || {},
        )
        .unwrap();
        assert_eq!(got, Publication::Ready);
        assert_eq!(keys, vec![RegistryKey::List, RegistryKey::Enter, RegistryKey::Close]);

        // Stalling on `> /mcp` before the panel opens clears the command line with C-u.
        let clock = std::cell::Cell::new(base);
        let mut keys = Vec::new();
        let sent_list = std::cell::Cell::new(false);
        let got = drive_initialize(
            Duration::from_secs(30),
            REGISTRY_WAIT,
            || clock.get(),
            || {
                Ok(if !sent_list.get() {
                    clock.set(base + Duration::from_secs(3));
                    empty_plan()
                } else {
                    clock.set(clock.get() + Duration::from_millis(600));
                    screen(vec![rule.clone(), "> /mc".into(), rule.clone()], Some((5, 1)))
                })
            },
            |k| {
                if k == RegistryKey::List {
                    sent_list.set(true);
                }
                keys.push(k);
                Ok(())
            },
            || {},
        )
        .unwrap();
        assert_eq!(got, Publication::Unsent);
        assert_eq!(keys, vec![RegistryKey::List, RegistryKey::Clear]);

        // Cold boot past BOOT_WAIT_MS gives up with no keys sent.
        let clock = std::cell::Cell::new(base);
        let mut keys = Vec::new();
        let got = drive_initialize(
            Duration::from_millis(BOOT_WAIT_MS),
            REGISTRY_WAIT,
            || clock.get(),
            || {
                clock.set(clock.get() + Duration::from_secs(46));
                Ok(blank())
            },
            |k| {
                keys.push(k);
                Ok(())
            },
            || {},
        )
        .unwrap();
        assert_eq!(got, Publication::Unsent);
        assert!(keys.is_empty());
    }

    /// T-2134: a start on the shared checkout for want of a worktree is the
    /// ticket's setting only once its pane is up. One that failed leaves the
    /// ticket set to a worktree, for the start after the first commit.
    #[test]
    fn a_staged_start_makes_the_ticket_shared_only_once_it_is_up() {
        for up in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
            let (id, ticket) = (d.board.sessions[0].id, d.board.sessions[0].ticket);
            let mut t = super::super::queued_person_push_tests::worker_ticket(ticket, "TODO", "a");
            t.workspace = Some(WorkspaceStrategy::Worktree);
            d.board.tickets.push(t);
            let token = Uuid::new_v4();
            let rec = &mut d.board.sessions[0];
            (rec.kind, rec.agy_startup, rec.pane_key) = (SessionKind::Agy, Some(token), None);
            rec.set_state(SessionState::Spawning);
            // As `spawn_in_seat` does on the staged `Spawned`.
            d.stamp_fallback(ticket, id);
            let workspace = |d: &Daemon| d.board.ticket(ticket).unwrap().workspace;
            assert_eq!(workspace(&d), Some(WorkspaceStrategy::Worktree), "not up yet");
            let result = if up {
                Ok(("357:%2".into(), Publication::Prefilled("a".into())))
            } else {
                Err("no pane".into())
            };
            d.agy_published(id, token, result);
            let shared = workspace(&d) == Some(WorkspaceStrategy::SharedCheckout);
            assert_eq!(shared, up);
        }
    }

    #[test]
    fn ready_publication_sends_at_once_and_person_draft_after_dialog_clears_unsent() {
        use mesimon_backend_tmux::InputScreen;
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let ticket = d.board.sessions[0].ticket;
        d.board.tickets.push(super::super::queued_person_push_tests::worker_ticket(
            ticket,
            "TODO",
            "Ship staged launch",
        ));
        let id = d.board.sessions[0].id;
        let token = Uuid::new_v4();
        {
            let rec = &mut d.board.sessions[0];
            rec.kind = SessionKind::Agy;
            rec.agy_startup = Some(token);
            rec.pending_submit = true;
            rec.pane_key = None;
            rec.unsent = Some(mesimon_core::board::Unsent { brief: true, ..Default::default() });
        }
        let calls = d.steer_calls.insert(Vec::new());
        let _ = calls;
        d.agy_published(id, token, Ok(("357:%2".into(), Publication::Ready)));
        // Sent immediately rather than sitting parked behind SUBMIT_RETRY_MS.
        let owed = d.owed.get(&id).expect("owed in flight");
        assert!(owed.parked.is_none());
        assert!(owed.sent.as_ref().is_some_and(|p| p.brief && p.title));
        let mut decorated = d.board.session(id).unwrap().clone();
        assert!(decorated.pending_submit);
        d.decorate(&mut decorated);
        assert!(decorated.unsent.is_none(), "in-flight launch hides the disk checkpoint");
        for wait in d.steer_calls.take().unwrap_or_default() {
            let _ = wait.recv_timeout(Duration::from_secs(2));
        }

        // Plain start (`submit == false`) that hit a startup dialog: if the person
        // types a draft before prefill runs, dropping the prefill clears `unsent`.
        let token2 = Uuid::new_v4();
        {
            let rec = &mut d.board.sessions[0];
            rec.agy_startup = Some(token2);
            rec.pending_submit = false;
            rec.pane_key = None;
            rec.unsent = Some(mesimon_core::board::Unsent { brief: true, ..Default::default() });
        }
        d.owed.remove(&id);
        d.agy_published(id, token2, Ok(("357:%3".into(), Publication::Dialog)));
        assert!(d.agy_prefills.contains_key(&id));
        let sid16 = d.board.session(id).unwrap().sid16();
        let rule = "─".repeat(80);
        let now = now_ms() + 10;
        d.screens.insert(
            sid16,
            (
                now,
                InputScreen {
                    lines: vec![rule.clone(), "> my own words".into(), rule],
                    cursor: Some((14, 1)),
                },
            ),
        );
        assert!(d.prefill_agy_titles(now));
        let rec = d.board.session(id).unwrap();
        assert!(rec.unsent.is_none());
        assert!(rec.agy_startup.is_none());
    }
}
