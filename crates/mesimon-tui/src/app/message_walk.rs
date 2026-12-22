//! `h` and `l` on the full-screen conversation (T-2035): from one message
//! of the person's to the one before or after it, each at the window's top.
//! The rest of the conversation recedes for a moment at every step, so the
//! eye lands on the message even where the window had no room to move.
use super::*;

/// How long the rest takes to step back, when it starts to return, and how
/// long that takes.
const DOWN_MS: u64 = 90;
pub(crate) const HOLD_MS: u64 = 450;
const BACK_MS: u64 = 350;
pub(crate) const DIM_MS: u64 = HOLD_MS + BACK_MS;

/// The message last walked to: where the next press starts, until the
/// reader moves the window another way or the message leaves it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Walked {
    pub session: uuid::Uuid,
    /// `Transcript::generation`: another conversation under the session has
    /// other messages under the same keys.
    generation: u64,
    pub message: (u64, usize),
    at_ms: u64,
    /// How far the rest had stepped back when it began, 0 to 1: held keys
    /// keep it back rather than flash it.
    from: f32,
    /// `Pager::moves` as the walk left it.
    moves: u64,
}

impl App {
    /// The conversation on the page has a message of the person's.
    pub(crate) fn preview_has_prompts(&self) -> bool {
        self.preview_session()
            .and_then(|s| self.page_transcripts.get(&s.id))
            .is_some_and(|t| t.messages().iter().any(crate::transcript::Message::by_person))
    }

    /// The person's messages in `session`'s conversation, top to bottom, and
    /// the row each one's head is laid out on.
    fn prompt_rows(&self, session: uuid::Uuid) -> Vec<((u64, usize), usize)> {
        let composed = self.page_composed.borrow();
        let (Some(t), Some(c)) = (self.page_transcripts.get(&session), composed.get(&session))
        else {
            return Vec::new();
        };
        let mine: std::collections::HashSet<(u64, usize)> =
            t.messages().iter().filter(|m| m.by_person()).map(|m| m.key).collect();
        let rows = c.starts.iter().filter(|(key, _)| mine.contains(key));
        rows.map(|(key, row)| (*key, self.spliced_row(c.doc.key, *row))).collect()
    }

    /// The walk the page stands on: none once the reader scrolled, lit a
    /// hand, or went to another conversation.
    fn walked(&self) -> Option<Walked> {
        self.full_page.walked.get().filter(|w| {
            self.page_full()
                && w.moves == self.preview.moves.get()
                && self.preview_session().is_some_and(|s| s.id == w.session)
                && self.conversation_generation(w.session) == Some(w.generation)
        })
    }

    fn conversation_generation(&self, session: uuid::Uuid) -> Option<u64> {
        self.page_transcripts.get(&session).map(|t| t.generation())
    }

    /// The rows of the message walked to, in the document under pager `key`,
    /// whose window was just measured to draw `drawn`. Out of the rows that
    /// window rests on, as a reply that lands under a reader at the foot
    /// pushes it, the walk is over: the rest would step back for a message
    /// nobody sees.
    pub(crate) fn walk_in_window(
        &self,
        key: u64,
        drawn: std::ops::Range<usize>,
    ) -> Option<std::ops::Range<usize>> {
        let run = self.walked_rows(key)?;
        // Mid-glide the window is on its way there.
        let offset = self.preview.view.get().offset;
        let rests = drawn.start.min(offset)..offset + drawn.len();
        if run.start < rests.end && rests.start < run.end {
            return Some(run);
        }
        self.full_page.walked.set(None);
        None
    }

    /// The message's own rows: its head to its last words, not the blank row
    /// under them.
    fn walked_rows(&self, key: u64) -> Option<std::ops::Range<usize>> {
        let w = self.walked()?;
        let composed = self.page_composed.borrow();
        let c = composed.get(&w.session).filter(|c| c.doc.key == key)?;
        let i = c.starts.iter().position(|(m, _)| *m == w.message)?;
        let start = c.starts[i].1;
        let end = c.starts.get(i + 1).map_or(c.rows.len(), |(_, row)| *row);
        let blank =
            |row: &ratatui::text::Line| row.spans.iter().all(|s| s.content.trim().is_empty());
        let words =
            c.rows[start..end].iter().rposition(|row| !blank(row)).map_or(0, |last| last + 1);
        let from = self.spliced_row(key, start);
        Some(from..from + words)
    }

    /// How far the rest of the conversation has stepped back, 0 to 1;
    /// `None` when it stands. Where the page's words may not move it steps
    /// back and returns at once, with nothing between.
    pub(crate) fn walk_recess(&self) -> Option<f32> {
        let w = self.walked()?;
        let since = (self.now)().saturating_sub(w.at_ms);
        if !self.page_motion() {
            return (since < HOLD_MS).then_some(1.0);
        }
        let k = if since < DOWN_MS {
            w.from + (1.0 - w.from) * (since as f32 / DOWN_MS as f32)
        } else if since < HOLD_MS {
            1.0
        } else {
            1.0 - (since - HOLD_MS) as f32 / BACK_MS as f32
        };
        (since < DIM_MS).then_some(k)
    }

    /// Whether the walk wants fast frames, and else when it wants its last.
    pub(crate) fn walk_dimming(&self) -> bool {
        self.page_motion() && self.walk_recess().is_some()
    }

    pub(crate) fn walk_returns_in(&self) -> Option<u64> {
        let w = self.walked().filter(|_| !self.page_motion())?;
        (w.at_ms + HOLD_MS).checked_sub((self.now)()).filter(|ms| *ms > 0)
    }

    /// `h` (`up`) and `l`: from the message last walked to, else from what is
    /// on screen, the nearest up from the window's foot or down from its top,
    /// as `↑` `↓` find a hand. On the first one `h` shows it again; past the
    /// last one `l` is the conversation's foot.
    pub(crate) fn walk_prompts(&mut self, up: bool) {
        let Some(session) = self.preview_session().map(|s| s.id) else { return };
        let Some(generation) = self.conversation_generation(session) else { return };
        let prompts = self.prompt_rows(session);
        let seen = self.preview_rows_at_rest().unwrap_or(0..usize::MAX);
        let was = self.walked();
        let at = was.and_then(|w| prompts.iter().position(|(key, _)| *key == w.message));
        let to = match (at, up) {
            (Some(i), true) => Some(i.saturating_sub(1)),
            (Some(i), false) => Some(i + 1),
            (None, true) => prompts.iter().rposition(|(_, row)| *row < seen.end),
            (None, false) => {
                let v = self.preview.view.get();
                let next = prompts.iter().position(|(_, row)| *row >= seen.start);
                (v.offset < v.max).then_some(next.unwrap_or(prompts.len()))
            }
        };
        let Some(to) = to.filter(|_| !prompts.is_empty()) else { return };
        let from = self.walk_recess().unwrap_or(0.0);
        if self.page_link.borrow().is_some() {
            self.let_go_link();
        }
        self.glide_from_here();
        let glide = self.preview.glide.get();
        self.leave_ask_for_reading();
        // The blank row over the message is the window's first, which fades.
        let row = prompts.get(to).map_or(usize::MAX, |(_, row)| row.saturating_sub(1));
        self.preview.jump(row);
        self.preview.glide.set(glide);
        self.full_page.walked.set(prompts.get(to).map(|(message, _)| Walked {
            session,
            generation,
            message: *message,
            at_ms: (self.now)(),
            from,
            moves: self.preview.moves.get(),
        }));
    }
}
