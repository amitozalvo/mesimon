//! The board's duplicate draft belongs to the original ticket across refreshes.
use super::*;
use ulid::Ulid;

pub(super) const UNKNOWN: &str = "copy unconfirmed ∙ check the board before retrying";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Name,
    Notes,
    Worktree,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Dialog {
    pub(crate) ticket: Ulid,
    pub(crate) title: EditBuffer,
    pub(crate) notes: bool,
    pub(crate) worktree: bool,
    pub(crate) focus: Row,
    pub(crate) unavailable: Option<String>,
    pub(crate) error: Option<String>,
    pub(crate) copying: bool,
}

impl Dialog {
    pub(super) fn naming(&self) -> bool {
        self.focus == Row::Name && !self.copying
    }

    pub(super) fn focus_name(&mut self) -> &mut EditBuffer {
        self.focus = Row::Name;
        &mut self.title
    }

    // A checked branch can disappear. Keep the choice visible and let
    // the person clear it, never silently submit a different copy.
    fn can_toggle(&self) -> bool {
        self.worktree || self.unavailable.is_none()
    }

    fn step(&mut self, back: bool) {
        use Row::*;
        self.focus = match (self.focus, back) {
            (Name, false) | (Worktree, true) => Notes,
            (Notes, true) | (Worktree, false) => Name,
            _ if self.can_toggle() => Worktree,
            (Name, true) => Notes,
            (Notes, false) => Name,
        };
    }

    pub(super) fn click(&mut self, row: usize) {
        match row {
            0 => self.focus = Row::Name,
            1 => {
                self.focus = Row::Notes;
                self.notes = !self.notes;
            }
            2 if self.can_toggle() => {
                self.worktree = !self.worktree;
                self.focus = if self.can_toggle() { Row::Worktree } else { Row::Notes };
            }
            _ => return,
        }
        self.error = None;
    }
}

impl App {
    // The board binding and renderer land together in the next slice.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn open_duplicate(&mut self) {
        let Some(source) = self.selected_ticket().filter(|t| !t.is_archived()) else { return };
        self.mode = Mode::Duplicate(Dialog {
            ticket: source.id,
            title: EditBuffer::from_text(
                source.title.clone(),
                mesimon_core::board::TITLE_MAX_BYTES,
            ),
            focus: Row::Name,
            notes: true,
            worktree: false,
            unavailable: self.duplicate_unavailable(source).map(str::to_owned),
            error: None,
            copying: false,
        });
    }

    fn duplicate_unavailable(&self, source: &Ticket) -> Option<&str> {
        let Some(w) = self.wt_item(source.id) else { return Some("no managed branch") };
        if let Some(reason) = w.duplicate_unavailable.as_deref() {
            return Some(reason);
        }
        if source.workspace_strategy() != WorkspaceStrategy::Worktree
            || !w.branch.starts_with("msmn/")
        {
            return Some("no managed branch");
        }
        if !matches!(w.status.as_str(), "attached" | "evicted") {
            return Some("worktree is busy or unavailable");
        }
        (w.conflict || w.repos.iter().any(|leg| leg.conflict)).then_some("branch in conflict")
    }

    pub(crate) fn copying(&self) -> bool {
        matches!(&self.mode, Mode::Duplicate(d) if d.copying)
    }

    pub(super) fn check_duplicate_source(&mut self) {
        let Mode::Duplicate(d) = &self.mode else { return };
        if d.copying {
            return;
        }
        let Some(source) = self.board.ticket(d.ticket).filter(|t| !t.is_archived()) else {
            self.mode = Mode::Normal;
            self.status = "source ticket gone or archived ∙ copy cancelled".into();
            return;
        };
        let unavailable = self.duplicate_unavailable(source).map(str::to_owned);
        if let Mode::Duplicate(d) = &mut self.mode {
            d.unavailable = unavailable;
            if d.focus == Row::Worktree && !d.can_toggle() {
                d.focus = Row::Notes;
            }
        }
    }

    pub(super) fn duplicate_key(&mut self, code: KeyCode, mods: KeyModifiers) -> Result<()> {
        let Mode::Duplicate(d) = &mut self.mode else { return Ok(()) };
        if d.copying {
            return Ok(());
        }
        match code {
            KeyCode::Esc => self.mode = Mode::Normal,
            KeyCode::BackTab | KeyCode::Up => d.step(true),
            KeyCode::Tab => d.step(mods.contains(KeyModifiers::SHIFT)),
            KeyCode::Down => d.step(false),
            KeyCode::Enter => return self.submit_duplicate(),
            KeyCode::Char(' ') if !d.naming() => d.click(d.focus as usize),
            _ if d.naming() => {
                edit_buffer_key(&mut d.title, code, mods);
                d.error = None;
            }
            _ => {}
        }
        Ok(())
    }

    fn submit_duplicate(&mut self) -> Result<()> {
        self.check_duplicate_source();
        let pending = self.submission_pending();
        let Mode::Duplicate(d) = &mut self.mode else { return Ok(()) };
        let id = d.ticket;
        let title = d.title.as_str();
        d.error = if mesimon_core::board::sanitize_title(title).trim().is_empty() {
            d.focus = Row::Name;
            Some("a ticket needs a title".into())
        } else if pending {
            Some(background::SUBMISSION_PENDING.into())
        } else if d.worktree {
            d.unavailable.clone()
        } else {
            None
        };
        if d.error.is_some() {
            return Ok(());
        }
        let command =
            if d.notes && !d.worktree && self.board.ticket(id).is_some_and(|t| t.title == title) {
                Command::DuplicateTicket { id }
            } else {
                Command::DuplicateTicketWithOptions {
                    id,
                    title: title.into(),
                    notes: d.notes,
                    worktree: d.worktree,
                }
            };
        d.copying = true;
        let generation = self.input_generation;
        let rx = self.client.request_detached(command);
        self.submit_result(rx, move |app, result| app.finish_duplicate(id, generation, result))
    }

    fn finish_duplicate(
        &mut self,
        source: Ulid,
        generation: u64,
        result: Result<Response>,
    ) -> Result<()> {
        let Mode::Duplicate(d) = &mut self.mode else { return self.refresh_soon() };
        if d.ticket != source || !d.copying {
            return self.refresh_soon();
        }
        match result {
            Ok(Response::Created { id }) => {
                self.mode = Mode::Normal;
                let follow = background::CreatedFollow { id, after: self.snapshot_sent + 1 };
                self.duplicate_follow = Some((follow, generation));
            }
            Ok(Response::Err { message }) => {
                if matches!(
                    message.as_str(),
                    "no such ticket" | "cannot duplicate an archived ticket"
                ) {
                    self.mode = Mode::Normal;
                    self.status = message;
                } else {
                    d.copying = false;
                    d.error = Some(message);
                    self.check_duplicate_source();
                }
                return Ok(());
            }
            lost => {
                self.mode = Mode::Normal;
                if let Err(e) = lost {
                    self.note_daemon_down(crate::client::outage(&e));
                }
                self.status = UNKNOWN.into();
            }
        }
        self.refresh_soon()
    }

    pub(super) fn settle_duplicate(&mut self) {
        let Some((follow, generation)) = &self.duplicate_follow else { return };
        if self.landing < follow.after {
            return;
        }
        let id = follow.id;
        let current = *generation == self.input_generation && self.board_at_rest();
        self.duplicate_follow = None;
        if current {
            if self.locate(id).is_some() {
                self.select_ticket(id);
                self.status = "ticket duplicated".into();
            } else {
                self.status = "duplicated ticket is no longer on the board".into();
            }
        }
    }
}
