//! The merged notice typed into a Claude or agy pane, off the writer: a
//! worker reads who is there and what the box holds, the writer judges that
//! reading by `paste_at`'s own rules, and the worker then types.
use super::*;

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
    backend: TmuxBackend,
}

/// The worker's end: `None` where the writer let no key go, and has settled
/// the words itself.
pub(in crate::server) type NoticeEnd = Option<Result<(), String>>;

impl NoticeJob {
    #[cfg(test)]
    pub(super) fn names(&self) -> (uuid::Uuid, ulid::Ulid) {
        (self.session, self.receipt)
    }

    pub(in crate::server) fn start(self, tx: Sender<Msg>) {
        std::thread::spawn(move || {
            let (session, receipt) = (self.session, self.receipt);
            let end = self.run(|read| {
                let (ask, permit) = channel();
                tx.send(Msg::NoticeSeen(session, receipt, Box::new(read), ask)).is_ok()
                    && permit.recv().unwrap_or(false)
            });
            if let Some(result) = end {
                let _ = tx.send(Msg::NoticePasted(session, receipt, result));
            }
        });
    }

    pub(super) fn run(self, permit: impl FnOnce(PaneRead) -> bool) -> NoticeEnd {
        // The pane itself, not the session's name, which a wake reuses.
        let pane = match steer::target(&self.backend, &self.sid, self.key.as_deref()) {
            Ok(pane) => pane,
            Err(why) => return Some(Err(why)),
        };
        let clients = match self.backend.client_activities(&format!("={}", self.sid)) {
            Ok(clients) => PaneClients::of(&clients, now_ms(), crownwake::person_idle_ms()),
            Err(_) => PaneClients::Here,
        };
        let screen = self.backend.capture_input_screen(&pane).ok();
        permit(PaneRead { clients, screen }).then(|| {
            self.backend
                .paste_text(&pane, &self.text)
                .map_err(|e| format!("could not deliver: {e}"))
        })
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
            ..Owed::pasted(key, ack, now_ms())
        };
        let receipt = owed.receipt_id;
        self.owed.insert(id, owed);
        self.merges.typing.insert(receipt, (key.ticket, now_ms()));
        if let Some(calls) = &mut self.steer_calls {
            let (result, wait) = channel();
            calls.push(wait);
            self.steer_effects.entry(receipt).or_default().push(Box::new(move |_, sent| {
                let _ = result.send(if sent { Ok(()) } else { Err("not delivered".into()) });
            }));
        }
        self.merges.notices.push(NoticeJob {
            session: id,
            receipt,
            sid,
            key: pane,
            text: text.to_owned(),
            backend: self.backend.clone(),
        });
        Ok(())
    }

    /// Whether the notice went in is known: whoever waits to hear is told,
    /// and the merge is no longer in hand.
    pub(in crate::server) fn notice_told(&mut self, receipt: ulid::Ulid, sent: bool) {
        self.merges.typing.remove(&receipt);
        for apply in self.steer_effects.remove(&receipt).unwrap_or_default() {
            apply(self, sent);
        }
    }

    /// The worker's reading, judged: `true` lets its keys go, with the entry
    /// already as after a paste, since the agent's own receipt can come
    /// before the worker's word.
    pub(in crate::server) fn notice_seen(
        &mut self,
        id: uuid::Uuid,
        receipt: ulid::Ulid,
        read: PaneRead,
    ) -> bool {
        let verdict = self.notice_verdict(id, receipt, read);
        let Some(owed) = self.owed.get(&id).filter(|o| o.receipt_id == receipt) else {
            self.notice_told(receipt, false);
            return false;
        };
        let (seat, ticket, ack) = (owed.seat, owed.ticket, owed.ack);
        let text = owed.sent.as_ref().map(|p| p.text.clone()).unwrap_or_default();
        match verdict {
            Ok(true) => {
                self.notice_leaves(ticket);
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
                true
            }
            // Its box is not drawn yet: parked, as any words to it are.
            Ok(false) => {
                self.owed.remove(&id);
                let parked = self.park_until_composer(id, ticket, &text, ack).is_ok();
                if let Some(o) = self.owed.get_mut(&id).filter(|_| parked) {
                    (o.receipt_id, o.asked, o.notice) = (receipt, Some(TurnAsk::Merge), true);
                }
                self.notice_told(receipt, parked);
                false
            }
            Err(_) => {
                self.drop_owed(id);
                self.notice_told(receipt, false);
                self.broadcast();
                false
            }
        }
    }

    /// `Ok(false)` parks the words for a box not drawn yet.
    fn notice_verdict(
        &mut self,
        id: uuid::Uuid,
        receipt: ulid::Ulid,
        read: PaneRead,
    ) -> Result<bool, String> {
        self.steer_allowed(id, receipt)?;
        let rec = self.board.session(id).ok_or("no live agent session on this ticket")?;
        let (kind, ticket) = (rec.kind, rec.ticket);
        let text = self.owed[&id].sent.as_ref().map(|p| p.text.clone()).unwrap_or_default();
        if road::is_command(&text) {
            self.command_box(id, ticket, kind, &text, read.screen.as_ref())?;
        }
        let command = road::is_command(&text);
        self.words_box(id, ticket, kind, command, read.clients, || read.screen)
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
                self.drop_owed(id);
                self.feed.board_outcome("daemon", "prompt_not_sent", Some(ticket), why);
            }
        }
        self.notice_told(receipt, result.is_ok());
        self.broadcast();
    }
}
