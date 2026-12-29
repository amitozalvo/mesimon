//! The merged notice typed into a pane, off the writer: a worker loads the
//! words, reads who is there and what the box holds, the writer judges that
//! reading by `paste_at`'s own rules, and the worker then types. A box not
//! drawn yet is read again until it is, or its wait is over. A Codex pane
//! with no bound sender has `drive_codex_inputs`' two steps, the paste and
//! then an Enter once the box shows the words, each on a reading of its own.
use super::*;

const READ_AGAIN: Duration = Duration::from_millis(500);

/// What `paste_at` reads of a pane before any key.
pub(in crate::server) struct PaneRead {
    pub(in crate::server) clients: PaneClients,
    pub(in crate::server) screen: Option<mesimon_backend_tmux::InputScreen>,
}

pub(in crate::server) struct NoticeJob {
    session: uuid::Uuid,
    receipt: ulid::Ulid,
    sid: String,
    key: Option<String>,
    text: String,
    /// What a Codex box is typed ahead of the paste, `!` for a shell line.
    codex: Option<&'static str>,
    backend: TmuxBackend,
}

/// What the writer says to a worker's reading of the pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::server) enum Permit {
    Type,
    /// The box is not drawn yet.
    ReadAgain,
    /// The writer has settled the words itself.
    Leave,
}

/// A notice a worker has: its ticket, since when, and who waits to hear.
pub(super) struct Typing {
    pub(super) ticket: ulid::Ulid,
    pub(super) since: u64,
    asker: Option<Sender<Result<(), String>>>,
}

/// The worker's end: `None` where the writer let no key go, and has settled
/// the words itself.
pub(in crate::server) type NoticeEnd = Option<Result<(), String>>;

impl NoticeJob {
    #[cfg(test)]
    pub(in crate::server) fn names(&self) -> (uuid::Uuid, ulid::Ulid) {
        (self.session, self.receipt)
    }

    pub(in crate::server) fn start(self, tx: Sender<Msg>) {
        std::thread::spawn(move || {
            let (session, receipt) = (self.session, self.receipt);
            // A worker that died without a word would hold its ticket for good.
            let end = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.run(|read| {
                    let (ask, permit) = channel();
                    match tx.send(Msg::NoticeSeen(session, receipt, Box::new(read), ask)) {
                        Ok(()) => permit.recv().unwrap_or(Permit::Leave),
                        Err(_) => Permit::Leave,
                    }
                })
            }))
            .unwrap_or_else(|_| Some(Err("the notice's worker stopped".into())));
            if let Some(result) = end {
                let _ = tx.send(Msg::NoticePasted(session, receipt, result));
            }
        });
    }

    pub(in crate::server) fn run(self, mut permit: impl FnMut(PaneRead) -> Permit) -> NoticeEnd {
        // The pane itself, not the session's name, which a wake reuses.
        let pane = match steer::target(&self.backend, &self.sid, self.key.as_deref()) {
            Ok(pane) => pane,
            Err(why) => return Some(Err(why)),
        };
        let undelivered = |e| format!("could not deliver: {e}");
        // Ahead of the reading, so the keys follow the writer's word at once
        // and a daemon killed in a slow load has typed nothing.
        let buffer = match self.backend.load_paste_buffer(&pane, &self.text) {
            Ok(buffer) => buffer,
            Err(e) => return Some(Err(undelivered(e))),
        };
        let look = || {
            let clients = match self.backend.client_activities(&format!("={}", self.sid)) {
                Ok(clients) => PaneClients::of(&clients, now_ms(), crownwake::person_idle_ms()),
                Err(_) => PaneClients::Here,
            };
            PaneRead { clients, screen: self.backend.capture_input_screen(&pane).ok() }
        };
        loop {
            match permit(look()) {
                Permit::Type => break,
                Permit::ReadAgain => std::thread::sleep(READ_AGAIN),
                Permit::Leave => {
                    self.backend.drop_paste_buffer(&buffer);
                    return None;
                }
            }
        }
        let Some(prefix) = self.codex else {
            return Some(self.backend.submit_loaded(&pane, &buffer).map_err(undelivered));
        };
        if let Err(e) = self.backend.paste_loaded(&pane, prefix, &buffer) {
            return Some(Err(undelivered(e)));
        }
        // Codex reads an Enter in the paste's burst as pasted text.
        loop {
            std::thread::sleep(READ_AGAIN);
            match permit(look()) {
                Permit::Type => return Some(self.backend.send_enter(&pane).map_err(undelivered)),
                Permit::ReadAgain => {}
                Permit::Leave => return None,
            }
        }
    }
}

impl Daemon {
    /// `paste_at`'s last step for the notice of a merge that landed: the
    /// words are owed from here, so nothing else goes in ahead of them.
    pub(in crate::server) fn notice_off_writer(
        &mut self,
        id: uuid::Uuid,
        key: SeatKey,
        text: &str,
        ack: Ack,
    ) -> Result<(), String> {
        let rec = self.board.session(id).ok_or("no live agent session on this ticket")?;
        let (sid, pane) = (rec.sid16(), rec.pane_key.clone());
        let owed = Owed {
            asked: Some(TurnAsk::Merge),
            notice: true,
            sent_at: None,
            sent: Some(Parked { text: text.to_owned(), brief: false, title: false }),
            // Its worker ends it, however slow its tmux is.
            expires: None,
            ..Owed::pasted(key, ack, now_ms())
        };
        let receipt = owed.receipt_id;
        self.owed.insert(id, owed);
        let asker = self.steer_calls.as_mut().map(|calls| {
            let (result, wait) = channel();
            calls.push(wait);
            result
        });
        let typing = Typing { ticket: key.ticket, since: now_ms(), asker };
        self.merges.typing.insert(receipt, typing);
        self.merges.notices.push(NoticeJob {
            session: id,
            receipt,
            sid,
            key: pane,
            text: text.to_owned(),
            codex: None,
            backend: self.backend.clone(),
        });
        Ok(())
    }

    /// A worker has the notice this session is owed.
    pub(in crate::server) fn notice_typing(&self, id: uuid::Uuid) -> bool {
        self.owed.get(&id).is_some_and(|o| self.merges.typing.contains_key(&o.receipt_id))
    }

    /// `drive_codex_inputs`' paste and Enter for the notice parked on a Codex
    /// pane that reads ready. The words stay parked until the paste goes.
    pub(in crate::server) fn codex_notice_off_writer(&mut self, id: uuid::Uuid, text: String) {
        let (Some(rec), Some(owed)) = (self.board.session(id), self.owed.get(&id)) else { return };
        let (ticket, receipt) = (owed.ticket, owed.receipt_id);
        let (prefix, text) = match text.strip_prefix('!').filter(|_| road::is_shell(&text)) {
            Some(line) => ("!", line.to_owned()),
            None => ("", text),
        };
        self.merges.notices.push(NoticeJob {
            session: id,
            receipt,
            sid: rec.sid16(),
            key: rec.pane_key.clone(),
            text,
            codex: Some(prefix),
            backend: self.backend.clone(),
        });
        self.merges.typing.insert(receipt, Typing { ticket, since: now_ms(), asker: None });
    }

    /// A worker's reading of a Codex pane, judged: for the paste while the
    /// words are parked, and for its Enter after.
    fn codex_notice_seen(&mut self, id: uuid::Uuid, receipt: ulid::Ulid, read: PaneRead) -> Permit {
        use crate::agents::codex::{composer_holds_text, input_ready};
        let allowed = self.steer_allowed(id, receipt).is_ok()
            && self.board.session(id).is_some_and(|rec| self.codex_input_waiting(rec));
        let screen = read.screen.filter(|s| {
            allowed
                && read.clients != PaneClients::Here
                && self.codex_local_with(id, || read.clients, s)
        });
        let view = screen.as_ref().and_then(|s| self.codex_view(id, s)).map(|v| v.into_owned());
        let owed = &self.owed[&id];
        let Some(words) = owed.parked.clone() else {
            let ours = owed.sent.as_ref().map(|p| p.text.clone()).unwrap_or_default();
            let Some(view) = view else { return Permit::ReadAgain };
            return match codex_box(&view, &ours) {
                Some(true) => {
                    self.codex_input_due.remove(&id);
                    self.codex_entered(id, now_ms());
                    self.persist_and_notify();
                    Permit::Type
                }
                // Nothing drawn yet, until the entry expires (`settle_owed`).
                None => Permit::ReadAgain,
                Some(false) => {
                    let ticket = owed.ticket;
                    self.codex_input_due.remove(&id);
                    self.drop_owed(id);
                    let why = Some(ticket);
                    self.feed.board_outcome("daemon", "prompt_not_sent", why, COMPOSER_NOT_OURS);
                    self.notice_told(receipt, false);
                    self.persist_and_notify();
                    Permit::Leave
                }
            };
        };
        if !view.is_some_and(|v| input_ready(&v) && !composer_holds_text(&v)) {
            // They stay parked for the next sample that reads ready.
            self.merges.typing.remove(&receipt);
            return Permit::Leave;
        }
        if !self.owed_notice_leaves(id) {
            self.broadcast();
            return Permit::Leave;
        }
        let owed = self.owed.get_mut(&id).expect("the notice is owed");
        owed.codex_dispatch = None;
        owed.mark_sent(now_ms());
        owed.screen_after = now_ms();
        owed.expires = Some(owed.screen_after + composer_wait_ms());
        owed.parked = None;
        owed.sent = Some(words);
        if let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == id) {
            rec.pending_prefill = false;
        }
        // Its Enter is owed, and the worker's to press.
        self.codex_input_due.insert(id, u64::MAX);
        self.persist_and_notify();
        Permit::Type
    }

    /// Whether the notice went in is known: whoever waits to hear is told,
    /// and the merge is no longer in hand.
    pub(in crate::server) fn notice_told(&mut self, receipt: ulid::Ulid, sent: bool) {
        self.merges.notice_arrived(receipt);
        let asker = self.merges.typing.remove(&receipt).and_then(|t| t.asker);
        if let Some(asker) = asker {
            let _ = asker.send(if sent { Ok(()) } else { Err("not delivered".into()) });
        }
        for apply in self.steer_effects.remove(&receipt).unwrap_or_default() {
            apply(self, sent);
        }
        self.forget_settled_notices();
    }

    /// The worker's reading, judged. `Type` lets its keys go, with the entry
    /// already as after a paste, since the agent's own receipt can come
    /// before the worker's word, and the record saying they may be in.
    pub(in crate::server) fn notice_seen(
        &mut self,
        id: uuid::Uuid,
        receipt: ulid::Ulid,
        read: PaneRead,
    ) -> Permit {
        let owes = self.owed.get(&id).is_some_and(|o| o.receipt_id == receipt);
        if owes && self.session_kind(id) == SessionKind::Codex {
            return self.codex_notice_seen(id, receipt, read);
        }
        let verdict = self.notice_verdict(id, receipt, read);
        let Some(owed) = self.owed.get(&id).filter(|o| o.receipt_id == receipt) else {
            self.notice_told(receipt, false);
            return Permit::Leave;
        };
        let (seat, ticket, ack) = (owed.seat, owed.ticket, owed.ack);
        let text = owed.sent.as_ref().map(|p| p.text.clone()).unwrap_or_default();
        match verdict {
            Ok(Permit::Type) if self.notice_leaves(ticket) => {
                self.supersede_claude_command(id);
                let owed = Owed {
                    receipt_id: receipt,
                    asked: Some(TurnAsk::Merge),
                    notice: true,
                    sent: Some(Parked { text: text.clone(), brief: false, title: false }),
                    ..Owed::pasted(seat, ack, now_ms())
                };
                let idle = self.box_idle(id);
                self.owe_entered(id, &text, owed, true);
                self.agy_entered(id, idle, road::is_command(&text), false);
                Permit::Type
            }
            Ok(Permit::ReadAgain) => {
                // The wait can outlast whoever asked for the merge: the words
                // are the board's to send from here, as any young pane's are.
                if let Some(t) = self.merges.typing.get_mut(&receipt) {
                    if let Some(asker) = t.asker.take() {
                        let _ = asker.send(Ok(()));
                        self.feed.board("daemon", "prompt_waits_for_composer", Some(ticket));
                    }
                }
                Permit::ReadAgain
            }
            _ => {
                self.drop_owed(id);
                self.notice_told(receipt, false);
                self.broadcast();
                Permit::Leave
            }
        }
    }

    fn notice_verdict(
        &mut self,
        id: uuid::Uuid,
        receipt: ulid::Ulid,
        read: PaneRead,
    ) -> Result<Permit, String> {
        use crate::agents::claude::composer::Composer;
        self.steer_allowed(id, receipt)?;
        let rec = self.board.session(id).ok_or("no live agent session on this ticket")?;
        let (kind, ticket) = (rec.kind, rec.ticket);
        // A person answers these in their own time.
        let asks = rec.on_trust_dialog() || rec.on_agy_sign_in();
        let types = matches!(
            rec.state,
            SessionState::Spawning | SessionState::Idle { .. } | SessionState::Running
        );
        let text = self.owed[&id].sent.as_ref().map(|p| p.text.clone()).unwrap_or_default();
        let command = road::is_command(&text);
        // Once a box was waited for, only a box read as one takes the words.
        if let Some(by) = self.owed[&id].ready_by {
            let drawn = read.screen.as_ref().is_some_and(|s| {
                matches!(crate::agents::read_box(kind, s), Composer::Empty | Composer::Holding)
            });
            if asks {
                self.wait_for_box(id);
                return Ok(Permit::ReadAgain);
            }
            if types && !drawn && now_ms() < by {
                return Ok(Permit::ReadAgain);
            }
            if !types || !drawn {
                let words = self.owed[&id].sent.clone();
                self.mark_unsent(id, UnsentSource::Other, words, "its box was not ready");
                let word =
                    if types { "prompt_submit_not_ready" } else { "prompt_submit_abandoned" };
                self.feed.board("daemon", word, Some(ticket));
                return Err(BOX_NOT_READY.into());
            }
        }
        if command {
            self.command_box(id, ticket, kind, &text, read.screen.as_ref())?;
        }
        if self.words_box(id, ticket, kind, command, read.clients, || read.screen)? {
            return Ok(Permit::Type);
        }
        self.wait_for_box(id);
        Ok(Permit::ReadAgain)
    }

    fn wait_for_box(&mut self, id: uuid::Uuid) {
        if let Some(o) = self.owed.get_mut(&id) {
            o.ready_by = Some(now_ms() + composer_wait_ms());
        }
    }

    pub(in crate::server) fn notice_pasted(
        &mut self,
        id: uuid::Uuid,
        receipt: ulid::Ulid,
        result: Result<(), String>,
    ) {
        if let Err(why) = &result {
            let ticket = self.owed.get(&id).filter(|o| o.receipt_id == receipt).map(|o| o.ticket);
            if let Some(ticket) = ticket {
                if self.session_kind(id) != SessionKind::Codex {
                    self.drop_owed(id);
                    self.feed.board_outcome("daemon", "prompt_not_sent", Some(ticket), why);
                } else if !self.parked(id) {
                    // Whatever of them stands in the box is the person's.
                    self.release_codex_paste(id, ticket);
                }
            }
        }
        self.notice_told(receipt, result.is_ok());
        self.broadcast();
    }
}

/// Whether a Codex box holds `ours`, as pasted: `None` while it is not drawn
/// or still empty, `false` where it holds other words.
fn codex_box(view: &mesimon_backend_tmux::InputScreen, ours: &str) -> Option<bool> {
    use crate::agents::codex::{composer_holds_text, composer_shows, shell_box_shows};
    if shell_box_shows(view, ours) || composer_shows(view, ours) {
        return Some(true);
    }
    composer_holds_text(view).then_some(false)
}
