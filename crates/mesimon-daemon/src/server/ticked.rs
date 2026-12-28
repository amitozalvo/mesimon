//! A column's `on_ticked` (T-2065): the ticket moves on at the moment its
//! last `Summary` box becomes ticked while it sits there.
//!
//! An edge, as its three siblings are. Two things make one: a note write
//! that leaves the ticket complete where it was not (`ticked_noted`), and a
//! sub-task ticket becoming done, placed in a done column or archived
//! (`ticked_child`). Arriving in the column already complete is no
//! edge, nor is a turn's end, a daemon start or the setting switched on: an
//! agent that ticks its own boxes in its turn has made a claim, and its
//! card still waits where a person reviews it.
//!
//! The rule's own guard reads memory alone (`ticked_unmerged`): a ticket
//! with something to merge does not move and is not held, its merge moves
//! it. Agents and hands hold an edge (`ticked_held`), judged once at the
//! ticket's first quiet moment, where it then sits.
//!
//! No site moves a story itself. Each queues, and `drain_ticked` runs from
//! the writer's loop after the turn that queued: outside any move, outside
//! a merge's landing, one pass at a time. A story placed in a done column
//! queues the stories that name it into the same pass, and a ticket moves
//! at most once in it.

use super::*;
use std::collections::HashSet;
use ulid::Ulid;

/// What waits for `drain_ticked`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ticked {
    /// A sub-task became done: the stories that name it are judged.
    ChildDone(Ulid),
    /// The ticket itself is judged: its note made it complete, or its hold
    /// ended.
    Judge(Ulid),
}

impl Daemon {
    /// Whether `id` counts as done to a story that names it, as
    /// `Subtask::resolve` reads it: archived for good, or in a done column.
    pub(super) fn ticked_done(&self, id: Ulid) -> bool {
        self.board.ticket(id).is_some_and(|t| {
            t.archived.as_ref().is_some_and(|a| a.until.is_none())
                || mesimon_core::summary::done_column(&self.board, &t.column)
        })
    }

    /// A ticket the rule can move: on the board, not the crown, in a column
    /// that has the rule. The column and where it sends.
    fn ticked_rule(&self, id: Ulid) -> Option<(String, String)> {
        let t = self.board.ticket(id).filter(|t| !t.is_archived())?;
        let dest = self.board.column(&t.column)?.settings.on_ticked.clone()?;
        Some((t.column.clone(), dest))
    }

    /// Every box ticked, of at least one, read from disk as the gates read.
    fn ticked_complete(&self, id: Ulid) -> bool {
        self.board.ticket(id).is_some_and(|t| self.read_boxes(t).complete(&self.board, id))
    }

    /// Before a note's bytes change: whether the ticket is complete now.
    /// `None` where no rule could act on it, and then no note is read.
    pub(super) fn ticked_before(&self, id: Ulid) -> Option<bool> {
        self.ticked_rule(id)?;
        Some(self.ticked_complete(id))
    }

    /// After the write: the last box ticked is the edge, and a box opened
    /// ends a hold.
    pub(super) fn ticked_noted(&mut self, id: Ulid, before: Option<bool>) {
        let Some(was) = before else { return };
        let now = self.ticked_complete(id);
        if !was && now {
            self.ticked_queue.push_back(Ticked::Judge(id));
        } else if was && !now {
            self.ticked_held.remove(&id);
        }
    }

    /// A ticket's done word changed, by a move, an archive or a return
    /// from one: done is the edge for the stories that name it, and no
    /// longer done ends their holds.
    pub(super) fn ticked_child(&mut self, id: Ulid, was_done: bool) {
        let done = self.ticked_done(id);
        if !was_done && done {
            self.ticked_queue.push_back(Ticked::ChildDone(id));
        } else if was_done && !done {
            self.ticked_reopened(id);
        }
    }

    /// A ticket placed in another column: a move no rule made ends its own
    /// hold, a hand placement being never overridden, and its done word may
    /// have changed for the stories that name it.
    pub(super) fn ticked_placed(&mut self, id: Ulid, from: &str, by: &Principal) {
        if !matches!(by, Principal::Automation { .. }) {
            self.ticked_held.remove(&id);
        }
        let was_done = mesimon_core::summary::done_column(&self.board, from);
        self.ticked_child(id, was_done);
    }

    /// The holds of the stories that name `child`, dropped: one of their
    /// boxes is open again.
    pub(super) fn ticked_reopened(&mut self, child: Ulid) {
        let held: Vec<Ulid> = self.ticked_held.keys().copied().collect();
        for story in held {
            if self.ticked_names(story, child) {
                self.ticked_held.remove(&story);
            }
        }
    }

    /// Whether `story`'s notes on disk hold a key row that is `child`.
    fn ticked_names(&self, story: Ulid, child: Ulid) -> bool {
        self.board
            .ticket(story)
            .is_some_and(|t| self.read_boxes(t).names(&self.board, story, child))
    }

    /// The stories a done `child` is an edge for: those in a column with
    /// the rule whose notes name it. The reverse index finds them, and a
    /// note whose index read is still out (written a moment ago on this
    /// writer, its sub-task landing on the next message) is found on disk.
    /// Disk decides for both: a row only the index holds is none.
    fn ticked_stories(&self, child: Ulid) -> Vec<Ulid> {
        let mut stories = self.subtasks.stories_naming(&self.board, child);
        stories.extend(self.subtasks.unread());
        stories.remove(&child);
        stories
            .into_iter()
            .filter(|story| self.ticked_rule(*story).is_some())
            .filter(|story| self.ticked_names(*story, child))
            .collect()
    }

    /// Why the rule leaves a ticket to its merge, off memory alone: an open
    /// pull request, a branch past its cut that does not read merged, or a
    /// merge state not read yet. No branch, and a branch still at its cut,
    /// have nothing to merge.
    fn ticked_unmerged(&self, id: Ulid) -> Option<&'static str> {
        if self.open_pr(id).is_some() {
            return Some("an open pull request");
        }
        if !self.worktrees.get(&id).is_some_and(|b| !b.branch.is_empty()) {
            return None;
        }
        let Some(legs) = self.wt_repos.get(&id).filter(|legs| !legs.is_empty()) else {
            return Some("merge state not read yet");
        };
        if legs.iter().any(|l| l.unchecked || l.trouble.is_some()) {
            return Some("merge state not read yet");
        }
        let untouched = legs.iter().all(|l| !l.touched());
        (!untouched && !worktree::aggregate(legs).merged).then_some("something to merge")
    }

    /// Why a ticket is not quiet: an agent of it working, a helper too, or
    /// a hand up or its answer on the way.
    fn ticked_busy(&self, id: Ulid) -> Option<&'static str> {
        if self.board.sessions.iter().any(|s| s.ticket == id && mesimon_core::quiet::is_working(s))
        {
            return Some("agent working");
        }
        let t = self.board.ticket(id)?;
        (t.has_open_hand() || t.answer_pending()).then_some("hand open")
    }

    /// One ticket, judged: moved, held, or left with why in the feed.
    fn judge_ticked(&mut self, id: Ulid, moved: &mut HashSet<Ulid>) {
        if moved.contains(&id) {
            return;
        }
        let Some((from, dest)) = self.ticked_rule(id) else { return };
        if !self.ticked_complete(id) {
            return;
        }
        if self.board.is_crowned(id) {
            self.feed.movement_decision(id, &from, None, "crowned");
            return;
        }
        if let Some(why) = self.ticked_unmerged(id) {
            self.feed.movement_decision(id, &from, Some(&dest), &format!("no move: {why}"));
            return;
        }
        if let Some(why) = self.ticked_busy(id) {
            self.ticked_held.insert(id, from.clone());
            self.feed.movement_decision(id, &from, Some(&dest), &format!("held: {why}"));
            return;
        }
        let by = Principal::Automation { rule: "on_ticked".into() };
        let outcome = match self.try_place(id, &dest, Position::Top, &by, None, "on_ticked") {
            Ok(_) => {
                moved.insert(id);
                "moved".to_string()
            }
            Err(Unplaced::Refused(why) | Unplaced::Unsaved(why)) => format!("refused: {why}"),
        };
        self.feed.movement_decision(id, &from, Some(&dest), &outcome);
    }

    /// The held tickets that are quiet now, each judged once where it sits:
    /// back in the column its edge happened in, it is queued; anywhere
    /// else, or gone, the hold only ends. Read off memory, after every
    /// message but the tick: every road an agent goes quiet by, and every
    /// way a hand closes, is seen with no hook at each.
    fn release_ticked(&mut self) {
        if self.ticked_held.is_empty() {
            return;
        }
        let quiet: Vec<(Ulid, String)> = self
            .ticked_held
            .iter()
            .filter(|(id, _)| self.ticked_busy(**id).is_none())
            .map(|(id, column)| (*id, column.clone()))
            .collect();
        for (id, column) in quiet {
            self.ticked_held.remove(&id);
            if self.board.ticket(id).is_some_and(|t| !t.is_archived() && t.column == column) {
                self.ticked_queue.push_back(Ticked::Judge(id));
            }
        }
    }

    /// The writer's turn for the rule, after each message it handled: the
    /// holds that ended, then the queue. A tick releases no hold: a release
    /// may make a move a column's door reads git for, and the tick forks
    /// nothing on the writer (T-857). What a tick's own move queued is
    /// judged in its turn, as that move's door was.
    pub(super) fn ticked_turn(&mut self, after_tick: bool) {
        if !after_tick {
            self.release_ticked();
        }
        self.drain_ticked();
    }

    /// Everything queued, and what its moves queue, in one pass.
    fn drain_ticked(&mut self) {
        if self.ticked_draining || self.ticked_queue.is_empty() {
            return;
        }
        debug_assert!(self.moves.idle(), "a drain runs outside every move");
        self.ticked_draining = true;
        let mut moved = HashSet::new();
        while let Some(next) = self.ticked_queue.pop_front() {
            match next {
                Ticked::Judge(id) => self.judge_ticked(id, &mut moved),
                Ticked::ChildDone(child) => {
                    for story in self.ticked_stories(child) {
                        self.judge_ticked(story, &mut moved);
                    }
                }
            }
        }
        self.ticked_draining = false;
    }
}

#[cfg(test)]
mod tests;
