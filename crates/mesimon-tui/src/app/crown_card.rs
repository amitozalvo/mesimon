//! The board's *Add a crown* card (T-2079): the one card that is no ticket.
//! It stands where a crown made here would go (`Board::crown_spot`) until
//! the board has worn a crown or a person deletes it, and Enter on it makes
//! the crown at once. A new crown's page follows, and what it shows before
//! the crown's first words is `START HERE`.

use super::*;

/// How long the card says goodbye, and how long it then takes to go.
pub(crate) const BYE_MS: u64 = 2_500;
pub(crate) const BYE_FADE_MS: u64 = 400;

#[derive(Default)]
pub(crate) struct CrownCard {
    /// The person walked or clicked onto it since this board opened: the
    /// shimmer that called them over is done. A board that opened with the
    /// cursor on it has not been walked to.
    pub(crate) met: bool,
    /// When it was deleted, while it says goodbye.
    pub(crate) bye: Option<u64>,
    /// The last frame had no room for it.
    pub(crate) cramped: std::cell::Cell<bool>,
    /// The last frame's width, which says how a new crown's page opens;
    /// zero before the first.
    pub(crate) width: std::cell::Cell<u16>,
    /// A crown just made whose page opens once the starter offer closes.
    page: Option<ulid::Ulid>,
}

impl App {
    /// This board has no crown and could be given one from here.
    fn could_crown(&self) -> bool {
        self.board.crown.is_none()
            && self.board.mcp_tools
            && !self.practice
            && !self.content_only()
            && !self.team_viewer()
            && !self.board.columns.is_empty()
    }

    /// The column the card stands in or under, and whether a crown made here
    /// brings a column of its own. `None` where the card is not shown: the
    /// table (T-1240) has no place for one.
    pub(crate) fn crown_card(&self) -> Option<(usize, bool)> {
        use mesimon_core::board::CrownSpot;
        let kept = self.prefs.crown_card && !self.board.had_crown;
        if !(kept || self.crown_card.bye.is_some()) || !self.could_crown() || self.table_view() {
            return None;
        }
        let (name, own) = match self.board.crown_spot()? {
            CrownSpot::Under(name) => (name, true),
            CrownSpot::In(name) => (name, false),
        };
        Some((self.columns().iter().position(|c| *c == name)?, own))
    }

    /// The cursor's row on the card: one past the column's last ticket, so
    /// every other place the cursor is put is off it.
    pub(super) fn crown_card_row(&self) -> Option<(usize, usize)> {
        let (ci, _) = self.crown_card().filter(|_| !self.crown_card.cramped.get())?;
        Some((ci, self.board.column_tickets(&self.columns()[ci]).len()))
    }

    /// The board cursor stands on the card, its goodbye included.
    pub(crate) fn at_crown_card(&self) -> bool {
        matches!(self.screen, Screen::Board)
            && !self.header_focus
            && !self.pending_create_selected()
            && self
                .crown_card_row()
                .is_some_and(|(ci, row)| self.cursor_col == ci && self.cursor_row == Some(row))
    }

    /// The cursor is on the card and the card can be acted on.
    pub(crate) fn on_crown_card(&self) -> bool {
        self.crown_card.bye.is_none() && self.at_crown_card()
    }

    /// `^o` makes a crown here: no ticket is under the cursor to give it to.
    pub(crate) fn can_new_crown(&self) -> bool {
        matches!(self.screen, Screen::Board)
            && !self.header_focus
            && !self.pending_create_selected()
            && self.selected_ticket().is_none()
            && self.could_crown()
    }

    /// Put the cursor on the card, where there is one.
    pub(super) fn enter_crown_card(&mut self) -> bool {
        let Some((ci, row)) = self.crown_card_row() else { return false };
        (self.cursor_col, self.cursor_row) = (ci, Some(row));
        true
    }

    /// `j` off the last ticket over the card, or off the empty column's
    /// header, onto it.
    pub(super) fn down_to_crown_card(&mut self) -> bool {
        let Some((ci, row)) = self.crown_card_row() else { return false };
        let last = self.cursor_row.map_or(0, |r| r + 1) == row;
        ci == self.cursor_col && last && self.enter_crown_card()
    }

    /// After a key or a click: did it bring the cursor here?
    pub(super) fn met_crown_card(&mut self, was_on: bool) {
        self.crown_card.met |= !was_on && self.on_crown_card();
    }

    /// Off the card with the cursor where a deleted ticket's would be.
    fn leave_crown_card(&mut self) {
        let n =
            self.columns().get(self.cursor_col).map_or(0, |c| self.board.column_tickets(c).len());
        self.cursor_row = n.checked_sub(1);
    }

    /// The `d` armed on the card: it flashes as a doomed ticket does.
    pub(crate) fn crown_card_doomed(&self) -> bool {
        self.chord == Some(chord::Chord::DeleteCrownCard)
    }

    /// The second `d`: gone from every board on this machine, saved before
    /// it says so.
    pub(super) fn delete_crown_card(&mut self) {
        self.set_pref("crown card off", |p| p.crown_card = false);
        // The card says the rest itself; a save that failed is the status's.
        if self.status.ends_with("∙ saved") {
            self.status.clear();
        }
        self.crown_card.bye = Some((self.now)());
    }

    /// Ms into the card's goodbye.
    pub(crate) fn crown_card_bye_ms(&self) -> Option<u64> {
        self.crown_card.bye.map(|at| (self.now)().saturating_sub(at))
    }

    /// How long the goodbye stands: the fade is motion, and goes with it.
    pub(crate) fn crown_card_bye_len(&self) -> u64 {
        BYE_MS + if self.motion() { BYE_FADE_MS } else { 0 }
    }

    /// The goodbye is over, by the clock or by any key or click.
    pub(super) fn end_crown_card_bye(&mut self) -> bool {
        if self.crown_card.bye.is_none() {
            return false;
        }
        let here = self.at_crown_card();
        self.crown_card.bye = None;
        if here {
            self.leave_crown_card();
        }
        true
    }

    pub(super) fn tick_crown_card(&mut self) -> bool {
        // A frame with no room for the card took it from under the cursor.
        let row = self.cursor_row;
        if self.crown_card.cramped.get() {
            self.clamp_cursor();
        }
        let ended = self.crown_card_bye_ms().is_some_and(|ms| ms >= self.crown_card_bye_len())
            && self.end_crown_card_bye();
        ended || self.cursor_row != row
    }

    /// The shimmer runs on the card at rest on the board, until the person
    /// has walked onto it.
    pub(crate) fn crown_card_shimmers(&self) -> bool {
        self.motion()
            && !self.crown_card.met
            && self.crown_card.bye.is_none()
            && !self.crown_card_doomed()
            && matches!(self.screen, Screen::Board)
            && matches!(self.mode, Mode::Normal)
    }

    /// Make the crown (`Command::NewCrown`) and go to its page, by way of
    /// the starter offer where there is one to make.
    pub(super) fn new_crown(&mut self) -> Result<()> {
        if !self.catch_up()? {
            return Ok(());
        }
        match self.client.request(Command::NewCrown)? {
            Response::Created { id } => {
                self.refresh()?;
                self.select_ticket(id);
                let key = self.crowned_key();
                self.status = format!("{key} wears the crown ∙ its agent may edit every ticket");
                self.crown_card.page = Some(id);
                self.offer_crown_playbook();
                self.open_new_crown_page();
            }
            Response::Err { message } => {
                self.status = message;
                self.refresh_soon()?;
            }
            _ => self.refresh_soon()?,
        }
        Ok(())
    }

    /// The first-crown dialog (T-1554), where no `CROWN.md` exists yet.
    pub(super) fn offer_crown_playbook(&mut self) {
        if !self.is_practice()
            && self.crown_docs.is_empty()
            && self.prefs.crown_offer
            && !self.crown_offer_skipped_session
        {
            self.mode =
                Mode::CrownOffer { idx: 0, scope: mesimon_core::command::CrownScope::Global };
        }
    }

    /// The new crown's page, once nothing stands over the board. Its prompt
    /// is not opened: `START HERE` is read first.
    pub(super) fn open_new_crown_page(&mut self) -> bool {
        if !matches!(self.mode, Mode::Normal) {
            return false;
        }
        let Some(id) = self.crown_card.page.take() else { return false };
        if !self.board.is_crowned(id) || !matches!(self.screen, Screen::Board) {
            return false;
        }
        self.open_page(id);
        true
    }

    /// `ticket` is a crown no agent has run yet: its page says what a crown
    /// is for and what to write to it, until the first start.
    pub(crate) fn start_here(&self, ticket: ulid::Ulid) -> bool {
        self.board.is_crowned(ticket)
            && self.empty_seat(ticket)
            && self.remote_host(ticket).is_none()
            && self.launch(ticket).is_none()
            && !self.content_only()
    }

    /// The examples over a new crown's box, each as it lands in it. A board
    /// with work on it is asked about that work, by the name of the column
    /// new tickets go to.
    pub(crate) fn crown_examples(&self, ticket: ulid::Ulid) -> Vec<String> {
        if !self.start_here(ticket) {
            return Vec::new();
        }
        let mut out = if self.board.tickets.iter().any(|t| t.id != ticket && !t.is_archived()) {
            let column = self.board.landing_column().unwrap_or_default();
            // As the board's heading spells it.
            let column = mesimon_core::text::scrub_cells(&column, false).to_uppercase();
            vec![
                format!("Look through {column} and tell me what to start first."),
                format!("Work through {column}. Ask me only when you need a decision."),
            ]
        } else {
            vec![
                GOAL.to_string(),
                "Look at this project and propose the first five tickets.".to_string(),
            ]
        };
        if self.board.crown_proposes {
            out.push("Suggest columns, merge rules and helpers for this project.".to_string());
        }
        out
    }

    /// The examples over the field that is open, where it stands under any.
    pub(crate) fn open_examples(&self) -> Vec<String> {
        match &self.mode {
            Mode::Input { purpose: InputPurpose::Prompt { target, .. }, .. } => {
                self.examples_over(target)
            }
            _ => Vec::new(),
        }
    }

    /// Enter in the box under the examples with nothing in it (T-2079). The
    /// box asks what the crown should do, so it waits for an answer; a tier
    /// picked in it is still set.
    pub(super) fn asks_first(&self, purpose: &InputPurpose, buffer: &EditBuffer) -> bool {
        matches!(purpose, InputPurpose::Prompt { target, tier: None, images, .. }
            if images.is_empty()
                && buffer.as_str().trim().is_empty()
                && !self.examples_over(target).is_empty())
    }

    fn examples_over(&self, target: &AskTarget) -> Vec<String> {
        match (target, self.ticket_page()) {
            (AskTarget::Ticket(t), Some(page)) if *t == page => self.crown_examples(page),
            _ => Vec::new(),
        }
    }

    /// `↑` `↓` in the box under the examples. The box is under the list, so
    /// `↑` from the person's own words is the nearest one, the last, and a
    /// step off either end is their words again. Words changed since they
    /// were picked are the person's own from then on.
    pub(super) fn walk_examples(
        &self,
        purpose: &mut InputPurpose,
        buffer: &mut EditBuffer,
        up: bool,
    ) -> bool {
        let InputPurpose::Prompt { target, walk, .. } = purpose else { return false };
        let list = self.examples_over(target);
        if list.is_empty() {
            return false;
        }
        let at = walk.take().filter(|w| list.get(w.idx).is_some_and(|e| e == buffer.as_str()));
        let (to, draft) = match at {
            Some(w) if up => (w.idx.checked_sub(1), w.draft),
            Some(w) => (Some(w.idx + 1), w.draft),
            None => (Some(if up { list.len() - 1 } else { 0 }), buffer.as_str().to_string()),
        };
        let picked = to.and_then(|i| list.get(i).map(|e| (i, e.clone())));
        let text = picked.as_ref().map_or_else(|| draft.clone(), |(_, e)| e.clone());
        *buffer = EditBuffer::from_text(text, mesimon_core::command::PROMPT_MAX_BYTES);
        *walk = picked.map(|(idx, _)| HistoryWalk { idx, draft });
        true
    }

    /// A click on an example: the box opens on it, as `⇧↩` and the arrows
    /// would leave it. Nothing is sent.
    pub(super) fn point_example(&mut self, i: usize) -> Result<bool> {
        self.person(|app| {
            let Some(ticket) = app.ticket_page() else { return Ok(()) };
            let Some(words) = app.crown_examples(ticket).get(i).cloned() else { return Ok(()) };
            if matches!(app.mode, Mode::Normal) {
                let ctx = app.ctx();
                app.dispatch(Verb::Prompt, Key::ShiftEnter, Scope::Ticket, &ctx)?;
            }
            let list = app.open_examples();
            let Mode::Input { purpose: InputPurpose::Prompt { walk, .. }, buffer } = &mut app.mode
            else {
                return Ok(());
            };
            let draft = match walk.take() {
                Some(w) if list.get(w.idx).is_some_and(|e| e == buffer.as_str()) => w.draft,
                _ => buffer.as_str().to_string(),
            };
            *buffer = EditBuffer::from_text(words, mesimon_core::command::PROMPT_MAX_BYTES);
            *walk = Some(HistoryWalk { idx: i, draft });
            Ok(())
        })
    }

    /// A crown made from the board and given no words: its title is the
    /// board's, so starting it sends that word, and it answers with what it
    /// can do (`mcp::CROWN_TITLE_ALONE`).
    pub(crate) fn greets_on_start(&self, ticket: ulid::Ulid) -> bool {
        self.board.is_crowned(ticket)
            && self.board.ticket(ticket).is_some_and(|t| t.wants_greeting())
    }

    /// Enter on the page's `+ agent session` (T-2079): the agent starts and
    /// the page stays, its launch and then its conversation in place of the
    /// invitation. The next Enter, on the session's own row, goes to it.
    pub(super) fn spawn_on_page(&mut self, ticket: ulid::Ulid) -> Result<()> {
        if self.greets_on_start(ticket) {
            self.start_composed(ticket, false);
            return Ok(());
        }
        let kind = self.agent_kind_for(ticket);
        match self.req(Command::SpawnSession { ticket, kind, submit_prompt: false, plan: false }) {
            Response::Spawned { id, .. } => {
                self.refresh()?;
                let row = self
                    .rail_rows(ticket)
                    .iter()
                    .position(|r| matches!(r, RailRow::Session(s) if s.id == id));
                if let (Some(rail_idx), true) = (row, self.ticket_page() == Some(ticket)) {
                    self.set_screen(Screen::Ticket { ticket, rail_idx });
                }
            }
            Response::Provisioning => {
                self.status = "provisioning worktree ∙ session starts when ready".into();
                self.refresh_provisioning(ticket)?;
            }
            Response::Err { message } => {
                self.start_refused(ticket, message, move |app| app.spawn_on_page(ticket))?
            }
            _ => self.refresh_soon()?,
        }
        Ok(())
    }
}

/// The empty board's first example ends where the person's own words go.
pub(crate) const GOAL: &str = "Break this goal into tickets: ";
