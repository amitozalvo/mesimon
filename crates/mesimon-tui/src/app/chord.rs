//! A confirmation belongs to the target the first press named. Keyboard,
//! mouse, navigation and snapshot changes all retire the same pending act.

use super::*;
use crate::mouse::{Hit, Target};
use ulid::Ulid;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Chord {
    DeleteTicket(Ulid),
    DeleteColumn(String),
    DeleteNote {
        ticket: Ulid,
        id: Ulid,
        rev: u64,
        archived: bool,
        name: String,
    },
    Duplicate(Ulid),
    Archive(Ulid),
    Snooze(Ulid, Preset),
    /// `x` on an exited agent's rail row (T-2015): the session, on its
    /// ticket's page, as it was when the first `x` named it.
    Dismiss {
        ticket: Ulid,
        session: uuid::Uuid,
        since: Option<u64>,
    },
}

impl Chord {
    pub(super) fn scope(&self) -> Scope {
        match self {
            Self::DeleteTicket(_) | Self::DeleteColumn(_) | Self::DeleteNote { .. } => {
                Scope::DeleteChord
            }
            Self::Duplicate(_) => Scope::DuplicateChord,
            Self::Archive(_) => Scope::ArchiveChord,
            Self::Snooze(..) => Scope::SnoozeChord,
            Self::Dismiss { .. } => Scope::DismissChord,
        }
    }

    fn cancellation(&self) -> &'static str {
        match self {
            Self::DeleteNote { .. } => "",
            Self::DeleteTicket(_) | Self::DeleteColumn(_) => "delete cancelled",
            Self::Duplicate(_) => "duplicate cancelled",
            Self::Archive(_) => "archive cancelled",
            Self::Snooze(..) => "snooze cancelled",
            Self::Dismiss { .. } => "dismiss cancelled",
        }
    }

    fn present(&self, board: &Board) -> bool {
        match self {
            Self::DeleteNote { ticket, id, rev, archived, .. } => {
                board.ticket(*ticket).is_some_and(|t| {
                    t.is_archived() == *archived && t.note(*id).is_some_and(|n| n.rev == *rev)
                })
            }
            Self::DeleteColumn(name) => board.column(name).is_some(),
            // Gone, resumed, dismissed elsewhere or exited again since: not
            // the agent the first `x` named.
            Self::Dismiss { session, since, .. } => board.session(*session).is_some_and(|s| {
                matches!(s.state, SessionState::Exited { reason } if reason != mesimon_core::board::ExitReason::Dismissed)
                    && s.state_changed_at == *since
            }),
            Self::DeleteTicket(id)
            | Self::Duplicate(id)
            | Self::Archive(id)
            | Self::Snooze(id, _) => board.ticket(*id).is_some_and(|t| !t.is_archived()),
        }
    }

    pub(super) fn selected(&self, app: &App) -> bool {
        match self {
            Self::DeleteNote { ticket, id, .. } => {
                app.ticket_page() == Some(*ticket) && app.selected_note() == Some(*id)
            }
            Self::Dismiss { ticket, session, .. } => {
                app.ticket_page() == Some(*ticket) && app.selected_session() == Some(*session)
            }
            Self::DeleteColumn(name) => {
                app.screen == Screen::Board
                    && app.on_column_header()
                    && app.cursor_column().is_some_and(|c| c.name == *name)
            }
            Self::DeleteTicket(id)
            | Self::Duplicate(id)
            | Self::Archive(id)
            | Self::Snooze(id, _) => app.screen == Screen::Board && app.subject() == Some(*id),
        }
    }
}

impl App {
    // A key left on the previous frame (including the prefix itself)
    // cannot count as a click on the confirmation.
    pub(super) fn prepare_chord(&mut self) {
        self.hits.borrow_mut().clear(Default::default());
        self.press_at.set(None);
        self.chord_press = None;
    }

    pub(super) fn arm_chord(&mut self, chord: Chord) {
        self.prepare_chord();
        self.chord = Some(chord);
    }

    // Merge and tag retirement have a dialog of their own. Guard the
    // question, never a merge already sent or a tag name being edited.
    pub(super) fn pending_chord(&self) -> Option<Scope> {
        if self.merge_dialog.is_some() && !self.merge_in_flight() {
            Some(Scope::MergeChord)
        } else if self.tag_armed.as_ref().is_some_and(|a| a.forget_armed) {
            Some(Scope::TagChord)
        } else {
            self.chord.as_ref().map(Chord::scope)
        }
    }

    pub(super) fn retiring_tag(&self) -> Option<(u8, String, u8)> {
        self.tag_armed.as_ref().filter(|a| a.forget_armed)?;
        self.tag_cell()
    }

    pub(super) fn cancel_chord(&mut self) {
        if let Some(chord) = self.chord.take() {
            self.status = chord.cancellation().into();
        } else if self.pending_chord() == Some(Scope::MergeChord) {
            self.close_merge_dialog();
        } else if let Some(arm) = self.tag_armed.as_mut().filter(|a| a.forget_armed) {
            arm.forget_armed = false;
            self.status.clear();
        } else {
            return;
        }
        self.press_at.set(None);
        self.chord_press = None;
    }

    pub(super) fn check_chord_snapshot(&mut self, board: &Board) {
        if self.chord.as_ref().is_some_and(|c| !c.present(board))
            || self
                .merge_dialog
                .as_ref()
                .is_some_and(|d| board.ticket(d.ticket).is_none_or(|t| t.is_archived()))
            || self
                .tag_armed
                .as_ref()
                .filter(|a| a.forget_armed)
                .and_then(|a| a.ticket)
                .is_some_and(|id| board.ticket(id).is_none())
        {
            self.cancel_chord();
        }
    }

    pub(super) fn check_chord_target(&mut self) {
        if self.chord.as_ref().is_some_and(|c| !c.present(&self.board) || !c.selected(self))
            || self.merge_dialog.as_ref().is_some_and(|d| {
                self.subject() != Some(d.ticket)
                    || (d.stage != MergeStage::Notify
                        && self.wt_item(d.ticket).is_none_or(|w| {
                            w.branch != d.branch
                                || w.ahead != d.ahead
                                || Self::merge_stage(w) != Some(d.stage)
                        }))
            })
            || self
                .tag_armed
                .as_ref()
                .filter(|a| a.forget_armed)
                .and_then(|a| a.ticket)
                .is_some_and(|id| self.subject() != Some(id))
        {
            self.cancel_chord();
        }
    }

    pub(super) fn set_screen(&mut self, screen: Screen) {
        if self.screen != screen {
            self.cancel_chord();
            self.screen = screen;
        }
    }

    // A tail is a barrier even for keys with no keymap atom. In particular
    // Alt plus a letter can otherwise be translated as the bare letter.
    pub(super) fn chord_key(
        &mut self,
        scope: Scope,
        code: KeyCode,
        mods: KeyModifiers,
    ) -> Result<()> {
        let plain =
            mods.is_empty() || (mods == KeyModifiers::SHIFT && matches!(code, KeyCode::Char('D')));
        if let Some(key) = crate::keys::to_key(code, mods).filter(|_| plain) {
            let ctx = self.ctx();
            if let Some(verb) = keymap::resolve(scope, key, &ctx) {
                return self.dispatch(verb, key, scope, &ctx);
            }
        }
        self.cancel_chord();
        Ok(())
    }

    fn chord_hint(&self, scope: Scope, at: crate::mouse::At) -> Option<Key> {
        let Hit::Spot(spot) = self.hits.borrow().at(at.0, at.1) else { return None };
        let Target::Key(key) = spot.target else { return None };
        let verb = keymap::resolve(scope, key, &self.ctx())?;
        (scope != Scope::TagChord || verb == Verb::TagForget).then_some(key)
    }

    // Decide on the press, before pointed links, text selection and hit
    // testing on release can take different paths. Only a complete click
    // on one of this chord's own drawn keys can supply the next press.
    pub(super) fn chord_mouse(&mut self, ev: MouseEvent) -> Result<bool> {
        let Some(scope) = self.pending_chord() else { return Ok(false) };
        let at = (ev.column, ev.row);
        match ev.kind {
            MouseEventKind::Down(MouseButton::Left) if ev.modifiers.is_empty() => {
                if let Some(key) = self.chord_hint(scope, at) {
                    self.chord_press = Some((at, key));
                } else {
                    self.cancel_chord();
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if let Some((from, key)) = self.chord_press.take() {
                    if from == at
                        && ev.modifiers.is_empty()
                        && self.chord_hint(scope, at) == Some(key)
                    {
                        return self.press(&[key]);
                    }
                }
                self.cancel_chord();
            }
            MouseEventKind::Down(_)
            | MouseEventKind::Drag(_)
            | MouseEventKind::ScrollDown
            | MouseEventKind::ScrollUp => self.cancel_chord(),
            _ => return Ok(false),
        }
        Ok(true)
    }
}
