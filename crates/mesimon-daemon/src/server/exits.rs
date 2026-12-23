//! Why an agent's process ended (T-1975).
//!
//! A crash's edge writes `SessionRecord::exit`; the pane's death, in the
//! same frame or the next, fills it with what tmux still held of the pane:
//! the status or the signal, and its last rows. Claude Code often says the
//! crash first (`SessionEnd`) and its pane's death has the status, so the
//! record and the crown's owed wake are completed by whichever comes second.
//!
//! The rows may be the conversation's words. They stay on the record, for
//! the person's ticket page and for the crown under `sample_agent`'s rule
//! (`crownsample::exit_rows_for_crown`); `daemon.log` and the feed get the
//! words of `SessionRecord::exit_words` alone.

use super::*;
use mesimon_backend_tmux::DeadPane;
use mesimon_core::board::{exit_rows, signal_name, AgentEnd};

/// Rows asked of tmux: more than a record keeps, since blank ones go.
const HARVEST_ROWS: usize = 24;

const CRASHED: SessionState = SessionState::Exited { reason: ExitReason::Crashed };

impl Daemon {
    /// `id` just crashed: when, whether a turn was open, and which other
    /// agents went with it.
    pub(super) fn note_crash(&mut self, id: uuid::Uuid, mid_turn: bool) {
        let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == id) else { return };
        if !rec.kind.is_agent() || rec.state != CRASHED {
            return;
        }
        rec.exit = Some(AgentEnd {
            at: rec.state_changed_at.unwrap_or_else(now_ms),
            mid_turn,
            ..AgentEnd::default()
        });
        let together = self.board.count_exits(id);
        if together.is_empty() {
            return;
        }
        let names: Vec<String> = together.iter().filter_map(|id| self.exit_name(*id)).collect();
        self.journal.line(&format!("{} seats exited at once: {}", names.len(), names.join(", ")));
        for id in together {
            self.refresh_exit_wake(id);
        }
    }

    /// Remove the dead pane `remain-on-exit` held for `id`. A crashed
    /// agent's is read in the same tmux call (`TmuxBackend::harvest`), so
    /// the writer forks no more for it; `status` is the death frame's, for a
    /// pane tmux no longer answers for. Whether the record changed.
    pub(super) fn bury_pane(&mut self, id: uuid::Uuid, sid: &str, status: Option<i32>) -> bool {
        let crashed = self
            .board
            .session(id)
            .is_some_and(|s| s.kind.is_agent() && s.state == CRASHED && s.exit.is_some());
        if !crashed {
            let _ = self.backend.kill_session(sid);
            return false;
        }
        // Read already: a second death frame has no pane behind it.
        if self.board.session(id).and_then(|s| s.exit.as_ref()).is_some_and(|e| e.how().is_some()) {
            let _ = self.backend.kill_session(sid);
            return false;
        }
        let dead = self.backend.harvest(sid, HARVEST_ROWS).unwrap_or_else(|_| {
            let _ = self.backend.kill_session(sid);
            DeadPane::default()
        });
        self.exit_read(id, dead, status);
        true
    }

    fn exit_read(&mut self, id: uuid::Uuid, dead: DeadPane, status: Option<i32>) {
        let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == id) else { return };
        let Some(end) = rec.exit.as_mut() else { return };
        end.signal = dead.signal.as_deref().and_then(signal_name);
        end.status = dead.status.or(status).filter(|_| end.signal.is_none());
        end.rows = exit_rows(&dead.rows);
        let when = if end.mid_turn { "mid-turn" } else { "between turns" };
        self.journal_exit(id, when);
        self.refresh_exit_wake(id);
    }

    /// `T-9 claude exited between turns: crashed, signal SIGKILL`.
    pub(super) fn journal_exit(&mut self, id: uuid::Uuid, when: &str) {
        let Some(rec) = self.board.session(id) else { return };
        let (Some(name), Some(words)) = (self.exit_name(id), rec.exit_words()) else { return };
        let line = format!("{name} {} exited {when}: {words} (session {id})", rec.kind.word());
        self.journal.line(&line);
    }

    /// `T-9`, or `T-9 reviewer ∙ astra` for a helper.
    fn exit_name(&self, id: uuid::Uuid) -> Option<String> {
        let rec = self.board.session(id)?;
        let key = &self.board.ticket(rec.ticket)?.short_key;
        Some(format!("{key}{}", self.helper_words(rec.seat_key())))
    }
}
