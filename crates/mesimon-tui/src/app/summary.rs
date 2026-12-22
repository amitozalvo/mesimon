//! A ticket's summary in the TUI (T-696): the rows its notes put under a
//! `Summary` heading, read off the note bodies and kept per `(note, rev)`,
//! the card's progress underline and open-card rows, and the `^j` dialog
//! that ticks a box, opens a row's line in its note or asks the agent
//! about it.
//!
//! Derived here and never on the snapshot, the links road (T-256) scaled to
//! every card: `poll_summaries` reads the bodies the cache lacks through
//! `Command::ReadNote`, a few per tick, and keeps only the parsed rows. A
//! tick rewrites the body it just fetched and sends it back with the
//! revision it read, so the daemon refuses the write when the ticket's
//! agent rewrote the note in between.

use super::*;
use mesimon_core::summary::{self, Count, Row};

/// How many missing note bodies one tick considers. The shared note read
/// allows one request in flight; an immediately available answer can let
/// this tick consume more. A cached revision sends nothing.
const SUMMARY_READS_PER_TICK: usize = 8;

/// One note's summary rows as last parsed, keyed on the note's `rev` like
/// `NoteText`. `rows: None` is a read that failed, retried after
/// `NOTE_RETRY`.
pub struct NoteSummary {
    pub rev: u64,
    pub rows: Option<Vec<Row>>,
    /// What in the body can be followed (T-1132), from the same read: the
    /// card's `↗` and the footer's `^k`. A path is kept only when it was a
    /// file at the read; a ticket key is resolved when asked, against the
    /// board then.
    pub links: Vec<mesimon_core::links::Found>,
    tried: Instant,
}

/// A change to a ticket's boxes, playing on its card (T-696): when it was
/// seen and the count before it — `None` when there was no underline
/// before, the board's first read of the summary, which the wave reveals
/// from bare (author: "when first rendering it when loading board, can
/// you do an animation of fade from left to right?"). The count after is
/// the ticket's now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SummaryPulse {
    pub at_ms: u64,
    pub from: Option<Count>,
}

/// One box of a ticket's summary: which note it is in, and the box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SummaryRow {
    pub note: ulid::Ulid,
    pub line: usize,
    pub text: String,
    pub done: bool,
}

/// Every summary row of a ticket, description first then note order, and
/// the boxes counted. A helper's note has none of the ticket's
/// (`Ticket::own_notes`, T-2033).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TicketSummary {
    pub rows: Vec<SummaryRow>,
    pub count: Count,
}

impl TicketSummary {
    /// The boxes the open card shows in `n` rows (T-696, T-829): every box
    /// when they fit, else `n - 1` of them — the open ones first, in their
    /// order, and ticked ones after when fewer are open — and the fold row:
    /// how many are left behind it, with their aggregate state.
    pub fn card_rows(&self, n: usize) -> (Vec<&SummaryRow>, Option<(usize, Option<bool>)>) {
        let take = if self.rows.len() <= n { n } else { n.saturating_sub(1) };
        let open = self.rows.iter().filter(|r| !r.done);
        let ticked = self.rows.iter().filter(|r| r.done);
        let shown: Vec<&SummaryRow> = open.chain(ticked).take(take).collect();
        let hidden = Count::of_marks(
            self.rows
                .iter()
                .filter(|r| !shown.iter().any(|b| std::ptr::eq(*b, *r)))
                .map(|r| r.done),
        );
        let fold = (hidden.total > 0).then(|| (hidden.total, hidden.state()));
        (shown, fold)
    }
}

impl App {
    /// Parse one body's summary into the cache, beside the body itself
    /// (`remember_note` calls this on every fetch and every save).
    pub(crate) fn remember_summary(&mut self, id: ulid::Ulid, rev: u64, text: Option<&str>) {
        let rows = text.map(summary::extract);
        // What plays on the card: the underline's arrival, revealed from
        // bare, when the ticket had no boxes known before; a change, from
        // the count before, when it had. A read that leaves the count as
        // it was plays nothing.
        let owner =
            self.board.tickets.iter().find(|t| t.notes.iter().any(|n| n.id == id)).map(|t| t.id);
        let links = self.followable(owner, text);
        let before = owner.map(|t| self.cached_count(t)).filter(|c| c.total > 0);
        self.summaries.insert(id, NoteSummary { rev, rows, links, tried: Instant::now() });
        if let Some(ticket) = owner {
            let after = self.cached_count(ticket);
            if after.total > 0 && before != Some(after) {
                let at_ms = (self.now)();
                self.summary_pulses.insert(ticket, SummaryPulse { at_ms, from: before });
            }
        }
    }

    /// The links in one body that can lead somewhere, the `^k` dialog's
    /// rule (`App::resolve_link`) minus the board: a ticket key waits for
    /// the ask, and a path is checked on the disk now, once per revision —
    /// but only one that stays inside the ticket's checkout. This runs for
    /// every card's notes with no key pressed, and words an agent wrote
    /// must not make the board stat `/net/…`, `~/…` or a mount on the draw
    /// thread; such a path is `^k`'s to look up when the person asks.
    /// A shell command (T-1141) leads nowhere: `^k` lists it to copy, and
    /// the card's `↗` does not count it.
    fn followable(
        &self,
        owner: Option<ulid::Ulid>,
        text: Option<&str>,
    ) -> Vec<mesimon_core::links::Found> {
        use mesimon_core::links::Found;
        let (Some(owner), Some(text)) = (owner, text) else { return Vec::new() };
        let dir = self.link_dir(owner);
        mesimon_core::links::extract(text)
            .into_iter()
            .map(|l| l.target)
            .filter(|f| match f {
                Found::Path { path, .. } => {
                    let inside = !path.starts_with('~') && !Path::new(path).is_absolute();
                    let full = resolve_link_path(&dir, path);
                    inside && full.starts_with(&dir) && full.is_file()
                }
                Found::Forge(reference) => {
                    self.resolve_pr_ref(Some(owner), reference).is_some()
                        || reference.path_candidate().is_some_and(|path| {
                            let Found::Path { path, .. } = path else { return false };
                            let full = resolve_link_path(&dir, &path);
                            full.starts_with(&dir) && full.is_file()
                        })
                }
                Found::Command(_) => false,
                _ => true,
            })
            .collect()
    }

    /// `Ctx::ticket_note_links`: does a note of this ticket hold a link that
    /// leads somewhere (T-1132)? Reads the cache whatever revision each
    /// entry is at, as `cached_count` does, so the mark holds still while a
    /// changed note is read again. Never the disk — asked once a frame.
    pub(crate) fn ticket_note_links(&self, ticket: ulid::Ulid) -> bool {
        use mesimon_core::links::Found;
        let Some(t) = self.board.ticket(ticket) else { return false };
        t.notes.iter().filter_map(|n| self.summaries.get(&n.id)).flat_map(|s| &s.links).any(|f| {
            match f {
                Found::Ticket(key) => {
                    self.board.ticket_by_key(key).is_some_and(|other| other.id != ticket)
                }
                Found::Forge(reference) => {
                    self.resolve_pr_ref(Some(ticket), reference).is_some()
                        || reference.path_candidate().is_some()
                }
                _ => true,
            }
        })
    }

    /// The ticket's boxes as the cache holds them, whatever revision each
    /// note's entry is at: the snapshot names the new revision before the
    /// body is read, so a count keyed on the match would read the old
    /// entry as nothing and every change as from zero.
    fn cached_count(&self, ticket: ulid::Ulid) -> Count {
        let Some(t) = self.board.ticket(ticket) else {
            return Count::default();
        };
        Count::of_marks(
            t.own_notes()
                .filter_map(|n| self.summaries.get(&n.id))
                .filter_map(|s| s.rows.as_ref())
                .flat_map(|rows| rows.iter().map(|r| r.done)),
        )
    }

    /// The change playing on this card, if one is: how long ago it landed
    /// and the count before it. `None` once the pulse has run its length.
    pub(crate) fn summary_pulse(&self, ticket: ulid::Ulid) -> Option<(u64, Option<Count>)> {
        let p = self.summary_pulses.get(&ticket)?;
        let after = self.ticket_summary(ticket).map(|s| s.count).unwrap_or_default();
        let elapsed = (self.now)().saturating_sub(p.at_ms);
        (elapsed < Theme::summary_pulse_ms(p.from, after)).then_some((elapsed, p.from))
    }

    /// Is a change playing on some card? What keeps the frames coming.
    pub(crate) fn summary_pulsing(&self) -> bool {
        matches!(self.screen, Screen::Board)
            && self.summary_pulses.keys().any(|t| self.summary_pulse(*t).is_some())
    }

    /// The ticket's summary as the cache holds it: `None` while no note of
    /// it has a section with a row. Reads the board and the cache, never
    /// the disk — asked once a keypress and once a frame.
    pub fn ticket_summary(&self, ticket: ulid::Ulid) -> Option<TicketSummary> {
        let t = self.board.ticket(ticket)?;
        let mut rows: Vec<SummaryRow> = Vec::new();
        for meta in t.own_notes() {
            let Some(s) = self.summaries.get(&meta.id).filter(|s| s.rev == meta.rev) else {
                continue;
            };
            let Some(parsed) = &s.rows else { continue };
            rows.extend(parsed.iter().map(|r| SummaryRow {
                note: meta.id,
                line: r.line,
                text: r.text.clone(),
                done: r.done,
            }));
        }
        if rows.is_empty() {
            return None;
        }
        let count = Count::of_marks(rows.iter().map(|r| r.done));
        Some(TicketSummary { rows, count })
    }

    /// `Ctx::ticket_summarised`: is there a dialog to open?
    pub(crate) fn ticket_summarised(&self, ticket: ulid::Ulid) -> bool {
        self.ticket_summary(ticket).is_some()
    }

    /// Is the cache current for this note? A failed read is current until
    /// `NOTE_RETRY` has passed.
    fn summary_fresh(&self, id: ulid::Ulid, rev: u64) -> bool {
        self.summaries
            .get(&id)
            .is_some_and(|s| s.rev == rev && (s.rows.is_some() || s.tried.elapsed() < NOTE_RETRY))
    }

    /// Fetch one note's body for its summary, through `remember_note` so the
    /// body cache and the links see it too.
    fn fetch_summary_note(&mut self, ticket: ulid::Ulid, id: ulid::Ulid, rev: u64) {
        let text = match self.req(Command::ReadNote { ticket, note: id }) {
            Response::Note { text, .. } => Some(crate::peek::sanitize(&text)),
            _ => None,
        };
        self.remember_note(id, rev, text);
    }

    /// The tick's road: the bodies the board's cards still need, a few per
    /// tick, the cursor column's tickets first. True when something was
    /// read, so the frame redraws.
    pub(crate) fn poll_summaries(&mut self) -> bool {
        let mut wanted: Vec<(ulid::Ulid, ulid::Ulid, u64)> = Vec::new();
        let cursor_col = self.cursor_column().map(|c| c.name.clone());
        let mut tickets: Vec<&Ticket> =
            self.board.tickets.iter().filter(|t| !t.is_archived()).collect();
        tickets.sort_by_key(|t| cursor_col.as_deref() != Some(t.column.as_str()));
        for t in tickets {
            for n in &t.notes {
                if !self.summary_fresh(n.id, n.rev) {
                    wanted.push((t.id, n.id, n.rev));
                }
            }
        }
        let mut read = false;
        for (ticket, id, rev) in wanted.into_iter().take(SUMMARY_READS_PER_TICK) {
            read |= self.poll_note(ticket, id, rev, false);
        }
        // Pulses that have played out are dropped here, once a tick.
        let done: Vec<ulid::Ulid> = self
            .summary_pulses
            .keys()
            .filter(|t| self.summary_pulse(**t).is_none())
            .copied()
            .collect();
        for t in done {
            self.summary_pulses.remove(&t);
        }
        read
    }

    /// The keypress road: every note of this ticket the cache lacks, now.
    fn fetch_summary(&mut self, ticket: ulid::Ulid) -> Option<TicketSummary> {
        let metas: Vec<(ulid::Ulid, u64)> = self
            .board
            .ticket(ticket)
            .map(|t| t.notes.iter().map(|n| (n.id, n.rev)).collect())
            .unwrap_or_default();
        for (id, rev) in metas {
            if !self.summary_fresh(id, rev) {
                self.fetch_summary_note(ticket, id, rev);
            }
        }
        self.ticket_summary(ticket)
    }

    /// `^j`: the SUMMARY dialog over the subject ticket. Nothing to list is
    /// a status line, never an empty dialog (the links dialog's rule).
    pub(crate) fn open_summary(&mut self) {
        let Some(ticket) = self.subject() else {
            return;
        };
        if self.fetch_summary(ticket).is_none() {
            let key =
                self.board.ticket(ticket).map(|t| t.short_key.as_str()).unwrap_or("the ticket");
            self.status = format!("no summary in {key}");
            return;
        }
        self.mode = Mode::Summary { ticket, idx: 0 };
    }

    /// The dialog's cursor row, clamped to the list as it stands now.
    pub(crate) fn summary_cursor(&self) -> Option<(ulid::Ulid, SummaryRow)> {
        let Mode::Summary { ticket, idx } = &self.mode else {
            return None;
        };
        let s = self.ticket_summary(*ticket)?;
        let row = s.rows.get((*idx).min(s.rows.len().saturating_sub(1)))?.clone();
        Some((*ticket, row))
    }

    /// Space in the dialog: flip the row's box in the note and write it
    /// back with the revision we read, so an agent's rewrite in between is
    /// refused rather than overwritten. The body is read again now — the
    /// cache is a parse, not the text — and a line that no longer holds a
    /// box means the note moved on since the dialog was drawn.
    pub(crate) fn summary_tick(&mut self) -> Result<()> {
        // The row and its note's revision are read off the board (T-812
        // re-review): a second tick before the first's board lands would
        // send the old revision and be refused.
        if !self.catch_up()? {
            return Ok(());
        }
        // The cache up to the board just landed (T-812 re-review): a body a
        // pump read back under the old revision is stale now, and a note
        // left out of the list would shift every row after it — the cursor
        // would land on the next note's box.
        if let Mode::Summary { ticket, .. } = self.mode {
            self.fetch_summary(ticket);
        }
        let Some((ticket, row)) = self.summary_cursor() else {
            return Ok(());
        };
        let rev = self.board.ticket(ticket).and_then(|t| t.note(row.note)).map(|n| n.rev);
        let body = match self.req(Command::ReadNote { ticket, note: row.note }) {
            Response::Note { text, .. } => text,
            Response::Err { message } => {
                self.status = message;
                return Ok(());
            }
            _ => return Ok(()),
        };
        let Some(text) = summary::toggle(&body, row.line) else {
            self.status = "the note changed ∙ reopen".into();
            self.remember_note(row.note, rev.unwrap_or(0), Some(crate::peek::sanitize(&body)));
            return Ok(());
        };
        match self.req(Command::WriteNote { ticket, note: Some(row.note), text: text.clone(), rev })
        {
            Response::NoteWritten { .. } => {
                // The daemon bumped the revision by one; seed the cache from
                // our own text so the dialog ticks on this frame, and the
                // snapshot that follows agrees.
                self.remember_note(
                    row.note,
                    rev.unwrap_or(0) + 1,
                    Some(crate::peek::sanitize(&text)),
                );
                self.status = if row.done { "unticked" } else { "ticked" }.into();
                self.refresh_soon()
            }
            Response::Err { message } => {
                self.status = message;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// The link a row would open (author: "enter should open a link if one
    /// exists in the line, prioritise URL"): the row's words through the
    /// links recogniser and the same resolution the links dialog does — a
    /// URL first, else the first other target that leads somewhere.
    pub(crate) fn summary_link(&self, ticket: ulid::Ulid, text: &str) -> Option<TicketLink> {
        let dir = self.link_dir(ticket);
        let mut found = Vec::new();
        self.push_links(ticket, &dir, text, &mut found);
        let url = found.iter().position(|l| matches!(l.target, LinkTarget::Url(_)));
        let at = url.or_else(|| (!found.is_empty()).then_some(0))?;
        Some(found.swap_remove(at))
    }

    /// Enter in the dialog: a link in the row opens as the links dialog
    /// would open it; otherwise the ticket page, on the row's note, scrolled
    /// so the row's line heads the zone (`ui::ticket` resolves the line to
    /// a rendered row once it knows the zone's width).
    pub(crate) fn summary_open_line(&mut self) {
        let Some((ticket, row)) = self.summary_cursor() else {
            return;
        };
        self.mode = Mode::Normal;
        if let Some(link) = self.summary_link(ticket, &row.text) {
            self.open_link(link);
            return;
        }
        let rail_idx = self
            .rail_rows(ticket)
            .iter()
            .position(|r| matches!(r, RailRow::Note(n) if n.id == row.note))
            .unwrap_or(0);
        self.set_screen(Screen::Ticket { ticket, rail_idx });
        self.summary_jump.set(Some((row.note, row.line)));
    }

    /// `a` / Shift+Enter in the dialog: close it and open the ticket's
    /// prompt field — the board's own Shift+Enter road, every rule of it —
    /// with the row's words quoted for the person to finish. Only an empty
    /// field takes the quote: a held ask reopening on its own words keeps
    /// them.
    pub(crate) fn summary_ask(&mut self, key: Key, ctx: &Ctx) -> Result<()> {
        let Some((_, row)) = self.summary_cursor() else {
            return Ok(());
        };
        self.mode = Mode::Normal;
        let scope = self.scope();
        self.dispatch(Verb::Prompt, key, scope, ctx)?;
        if let Mode::Input { purpose: InputPurpose::Prompt { .. }, buffer } = &mut self.mode {
            if buffer.as_str().is_empty() {
                let words = mesimon_core::text::scrub_text(&row.text);
                *buffer = EditBuffer::from_text(
                    format!("about \"{words}\": "),
                    mesimon_core::command::PROMPT_MAX_BYTES,
                );
            }
        }
        Ok(())
    }
}
