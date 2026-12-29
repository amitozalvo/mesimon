//! A crown's setup proposal unfolded on its hand (T-1573 S3, T-1836): one
//! line per change in the Settings dialog's words (`proposal::lines`), one
//! grey sentence for what the board will do without the person, then
//! Approve and Reject, either with an optional note of its own (T-1871).
//! A proposal is decided whole:
//! nothing is skipped, read through first or confirmed twice. A `CROWN.md`
//! diff of a few lines shows under its line; a longer one opens on Enter.
use super::hand_answers::Sheet;
use super::*;
use mesimon_core::person_hand::OpenHand;
use mesimon_core::proposal::{self, Line, Plan, Proposal};
use std::collections::BTreeSet;

/// The most diff rows a `CROWN.md` line shows before Enter opens it.
pub(crate) const SHORT_DIFF: usize = 8;

/// A row the cursor stops on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Item {
    /// A line of the proposal, by its index in `ChangeSheet::lines`; never
    /// an indented one.
    Line(usize),
    Apply,
    Reject,
    /// Lowers a proposal its crown left (T-1962): a row, never the `X`
    /// that is a decided proposal's alone.
    Lower,
}

#[derive(Clone, Debug)]
pub(crate) struct ChangeSheet {
    /// The body as read.
    pub proposal: Proposal,
    pub read_only: bool,
    /// The hand may be lowered from here (its crown is gone): the sheet
    /// ends on a Lower row (T-1962).
    pub lowers: bool,
    /// What the screen showed: Approve names it.
    pub digest: String,
    /// The changes the crown's renewal added.
    pub new: Vec<usize>,
    pub lines: Vec<Line>,
    /// The grey sentences under the lines.
    pub notes: Vec<String>,
    /// Why Approve is off, if it is.
    pub blocked: Option<String>,
    /// `CROWN.md` changes whose file is not read yet (or could not be).
    pub pending: Vec<bool>,
    pub plan: Plan,
    /// The hand's revision this sheet was read at.
    pub revision: u64,
    /// What the sheet last drew (`proposal::shown_stamp`): Approve names it,
    /// and the daemon writes only while it reads the same (T-1836).
    pub stamp: String,
    /// Long `CROWN.md` diffs the person opened, by line.
    pub shown: BTreeSet<usize>,
    /// How far the cursor's line is read down, in rows from its top.
    pub diff_scroll: usize,
}

impl ChangeSheet {
    /// The rows the cursor stops on: every line not under another (a new
    /// column's settings go with it), Approve and Reject.
    pub fn items(&self) -> Vec<Item> {
        let mut out: Vec<Item> =
            (0..self.lines.len()).filter(|k| !self.lines[*k].indent).map(Item::Line).collect();
        if !self.read_only {
            out.extend([Item::Apply, Item::Reject]);
        }
        if self.lowers {
            out.push(Item::Lower);
        }
        out
    }

    /// Whether change `i`'s file is not read yet.
    pub fn waits(&self, i: usize) -> bool {
        self.pending.get(i).copied().unwrap_or(false)
    }

    /// The diff rows of line `k`'s `CROWN.md` change, hunk heads left out.
    pub fn diff(&self, k: usize, w: &proposal::World<'_>, width: usize) -> Vec<proposal::DiffRow> {
        let Some(l) = self.lines.get(k).filter(|l| l.diffs()) else { return Vec::new() };
        if self.waits(l.change) {
            return Vec::new();
        }
        proposal::doc_diff(&self.proposal, l.change, w, width, 1)
            .into_iter()
            .filter(|r| r.mark != proposal::Mark::Hunk)
            .collect()
    }

    /// Whether line `k`'s diff is long enough to wait behind Enter, in rows
    /// `width` columns wide: one line of a prompt can be a screen of them.
    pub fn long_diff(&self, k: usize, w: &proposal::World<'_>, width: usize) -> bool {
        self.diff(k, w, width).len() > SHORT_DIFF
    }

    /// Whether line `k`'s diff is drawn: a short one always, a long one
    /// once opened.
    pub fn diff_open(&self, k: usize, w: &proposal::World<'_>, width: usize) -> bool {
        !self.long_diff(k, w, width) || self.shown.contains(&k)
    }
}

impl App {
    /// The open proposal sheet for `h`, when it is a live proposal shown on
    /// its rows: not closed, not changed since, not in recovery.
    pub(crate) fn change_live(s: &Sheet, h: &OpenHand) -> bool {
        s.change.is_some()
            && s.closed.is_none()
            && s.revision == h.revision
            && !Self::recovery(h)
            && (Self::answerable(h) || h.waiting())
            && s.step == super::hand_answers::Step::Choose
    }

    /// A sheet for `p` on this board, as `ticket`'s hand `h` asks it, the
    /// plan run.
    pub(crate) fn change_sheet(
        &self,
        p: &Proposal,
        new: &[usize],
        ticket: ulid::Ulid,
        h: &OpenHand,
    ) -> ChangeSheet {
        let mut c = ChangeSheet {
            proposal: p.clone(),
            read_only: h.waiting(),
            lowers: self.can_lower_hand(ticket, h),
            digest: p.digest(),
            new: new.to_vec(),
            lines: Vec::new(),
            notes: Vec::new(),
            blocked: None,
            pending: Vec::new(),
            plan: proposal::plan(p, &proposal::kept(p), &self.proposal_world()),
            revision: h.revision,
            stamp: String::new(),
            shown: BTreeSet::new(),
            diff_scroll: 0,
        };
        self.change_plan(&mut c, self.asker_word(h));
        c
    }

    /// The plan, the lines, the sentences and the block, on the board and
    /// the files as they are now. A `CROWN.md` not read yet is neither
    /// held nor already so: it reads as proposed until its file arrives.
    fn change_plan(&self, c: &mut ChangeSheet, who: &str) {
        let p = &c.proposal;
        let w = self.proposal_world();
        let shared = self.proposal_shared();
        c.pending = (0..p.changes.len()).map(|i| !self.proposal_docs_loaded(p, i)).collect();
        c.plan = proposal::plan(p, &proposal::kept(p), &w);
        c.lines = proposal::lines(p, &w, &c.plan.board, who, shared);
        for l in &mut c.lines {
            if c.pending.get(l.change).copied().unwrap_or(false) {
                l.state = proposal::LineState::Open;
            }
        }
        c.notes = proposal::notes(p, &w, shared);
        let waiting = c.pending.iter().any(|w| *w);
        c.blocked = if waiting { None } else { proposal::blocked(p, &c.plan, &w, who) };
        c.stamp = proposal::shown_stamp(c.revision, p, &c.plan, &w, shared);
    }

    /// The plan again, on the board as it is now.
    pub(crate) fn change_replan(&mut self) {
        let Some((ticket, id)) = self.answers.sheet.as_ref().map(|s| (s.ticket, s.id.clone()))
        else {
            return;
        };
        let who = self.ticket_hand(ticket, &id).map_or("the crown", |h| self.asker_word(h));
        let Some(mut c) = self.answers.sheet.as_ref().and_then(|s| s.change.clone()) else {
            return;
        };
        // A body read again (an Approve that stopped partway, T-1836) brings
        // what that press wrote.
        if let Some((p, _)) = self.proposal_body(ticket, &id) {
            if p.digest() == c.digest && p.landed != c.proposal.landed {
                c.proposal = p.clone();
            }
        }
        self.change_plan(&mut c, who);
        c.lowers = self.ticket_hand(ticket, &id).is_some_and(|h| self.can_lower_hand(ticket, h));
        if let Some(sh) = self.answers.sheet.as_mut() {
            let n = c.items().len().max(1);
            sh.cursor = sh.cursor.min(n - 1);
            sh.change = Some(c);
        }
    }

    /// The open sheet keeps up with its proposal (T-1573 S3): a body read
    /// after the hand opened fills it, a board or `CROWN.md` that moved runs
    /// the plan again.
    pub(crate) fn sync_change_sheet(&mut self) {
        let Some((ticket, id, revision, has)) = self
            .answers
            .sheet
            .as_ref()
            .map(|s| (s.ticket, s.id.clone(), s.revision, s.change.is_some()))
        else {
            return;
        };
        if has {
            self.change_replan();
            return;
        }
        let Some(h) = self.ticket_hand(ticket, &id) else { return };
        if !proposals::live(h) || h.revision != revision {
            return;
        }
        let Some((p, new)) = self.proposal_body(ticket, &id) else { return };
        let sheet = self.change_sheet(p, new, ticket, h);
        if let Some(s) = self.answers.sheet.as_mut() {
            s.change = Some(sheet);
            s.cursor = 0;
        }
    }

    /// An answer's words: what a note written beside it is bound to
    /// (`Sheet::note_on`), as an ordinary decision's option's are (T-1871).
    pub(crate) fn change_label(item: Item) -> Option<&'static str> {
        match item {
            Item::Apply => Some("Approve"),
            Item::Reject => Some("Reject"),
            Item::Lower | Item::Line(_) => None,
        }
    }

    /// The cursor's item on the open proposal.
    pub(crate) fn change_item(s: &Sheet) -> Option<Item> {
        let c = s.change.as_ref()?;
        let items = c.items();
        items.get(s.cursor.min(items.len().saturating_sub(1))).copied()
    }

    /// The width a diff was last drawn at; wide before any frame.
    fn diff_width(&self) -> usize {
        Some(self.answers.diff_width.get()).filter(|w| *w > 0).unwrap_or(4096)
    }

    /// What Enter on the cursor's row does, for the footer.
    pub(crate) fn change_enter_word(&self, s: &Sheet) -> &'static str {
        let Some(c) = s.change.as_ref() else { return "" };
        match Self::change_item(s) {
            Some(Item::Line(k)) => {
                let w = self.proposal_world();
                if !c.long_diff(k, &w, self.diff_width()) {
                    ""
                } else if c.shown.contains(&k) {
                    "hide"
                } else {
                    "show"
                }
            }
            Some(Item::Apply) if c.blocked.is_some() => "",
            Some(Item::Apply) => "approve",
            Some(Item::Reject) => "reject",
            Some(Item::Lower) => "lower",
            None => "",
        }
    }

    /// Enter on the open proposal's row.
    fn change_enter(&mut self, s: &Sheet, h: &OpenHand) -> Result<()> {
        let Some(c) = s.change.as_ref() else { return Ok(()) };
        match Self::change_item(s) {
            Some(Item::Line(k)) => {
                if c.long_diff(k, &self.proposal_world(), self.diff_width()) {
                    if let Some(c) = self.answers.sheet.as_mut().and_then(|s| s.change.as_mut()) {
                        if !c.shown.remove(&k) {
                            c.shown.insert(k);
                        }
                        c.diff_scroll = 0;
                    }
                }
            }
            Some(Item::Apply) => self.change_apply(s, h)?,
            Some(Item::Reject) => {
                if self.held_too_soon(s, KeyCode::Enter) {
                    return Ok(());
                }
                let sent = self.answer_write(Command::RejectProposal {
                    ticket: s.ticket,
                    hand: h.id.clone(),
                    revision: h.revision,
                    note: Self::change_note(s, Item::Reject),
                    operation: s.operation,
                });
                if sent {
                    self.after_send(s.ticket, &h.id);
                }
            }
            Some(Item::Lower) if self.can_lower_hand(s.ticket, h) => {
                self.act_row(super::hand_answers::Act::Lower, Some(KeyCode::Enter))?;
            }
            Some(Item::Lower) | None => {}
        }
        Ok(())
    }

    /// `n` on Approve or Reject: the note's field beside that answer, as on
    /// an ordinary decision's option (T-1633, T-1871). It opens on this
    /// answer's note, or on one neither answer holds; never on the other's.
    fn change_note_edit(&mut self) {
        let Some(sh) = self.answers.sheet.as_mut() else { return };
        let Some(here) = Self::change_item(sh).and_then(Self::change_label) else { return };
        let other = matches!(sh.note_on.as_deref(), Some(w @ ("Approve" | "Reject")) if w != here);
        let seed = if other { String::new() } else { sh.note.clone() };
        sh.note_edit =
            Some(crate::text::EditBuffer::from_text(seed, super::hand_answers::NOTE_MAX));
    }

    /// The person's note for `item`'s answer: only the one written beside
    /// it, so a note meant for Reject never rides an Approve (T-1871).
    fn change_note(s: &Sheet, item: Item) -> Option<String> {
        Some(s.note.trim().to_string())
            .filter(|n| !n.is_empty() && s.note_on.as_deref() == Self::change_label(item))
    }

    /// Whether `n` writes a note on the cursor's row: Approve or Reject.
    pub(crate) fn change_notes_here(s: &Sheet) -> bool {
        Self::change_item(s).and_then(Self::change_label).is_some()
    }

    /// Enter on Approve: the plan run again on the board as it is, then the
    /// whole proposal sent, unless something moved since the crown asked.
    fn change_apply(&mut self, s: &Sheet, h: &OpenHand) -> Result<()> {
        let drawn = s.change.as_ref().map(|c| c.stamp.clone()).unwrap_or_default();
        self.change_replan();
        let Some(c) = self.answers.sheet.as_ref().and_then(|s| s.change.clone()) else {
            return Ok(());
        };
        if c.blocked.is_some() {
            return Ok(());
        }
        // The board or a file moved under the press: the sheet now shows
        // it, and the person reads it before approving (T-1836).
        if c.stamp != drawn {
            self.answers.error = "it changed as you pressed ∙ read it again".into();
            return Ok(());
        }
        if let Some(i) = c.pending.iter().position(|w| *w) {
            // A file never read is never written over: its error, or a wait.
            let why = c
                .lines
                .iter()
                .find(|l| l.change == i)
                .and_then(|l| l.doc)
                .and_then(|scope| self.proposal_doc_error(scope).map(str::to_string));
            self.answers.error = why.unwrap_or_else(|| "CROWN.md is still being read".into());
            return Ok(());
        }
        if self.held_too_soon(s, KeyCode::Enter) {
            return Ok(());
        }
        let sent = self.answer_write(Command::ApplyProposal {
            ticket: s.ticket,
            hand: h.id.clone(),
            revision: h.revision,
            digest: c.digest.clone(),
            review_stamp: Some(drawn),
            keep: c.proposal.keys(),
            note: Self::change_note(s, Item::Apply),
            operation: s.operation,
        });
        if sent {
            self.after_send(s.ticket, &h.id);
        } else {
            // What a refused press wrote, if anything, is read again.
            self.forget_proposal_body(s.ticket, &h.id);
        }
        Ok(())
    }

    /// The open proposal's own keys, on its rows (not while a field types).
    pub(crate) fn change_key(&mut self, code: KeyCode, mods: KeyModifiers) -> Result<()> {
        let Some((s, h)) = self.sheet_hand().map(|(s, h)| (s.clone(), h.clone())) else {
            return Ok(());
        };
        let Some(c) = s.change.clone() else { return Ok(()) };
        let esc = matches!(code, KeyCode::Esc)
            || (mods == KeyModifiers::CONTROL && matches!(code, KeyCode::Char(']' | '5')));
        let plain = mods.is_empty() || mods == KeyModifiers::SHIFT;
        let n = c.items().len().max(1);
        // How far the cursor's line may still scroll, as the last frame
        // drew it.
        let more_down = self.answers.diff_more.get();
        let page = self.answers.diff_page.get().max(1);
        // A scroll asked past where the window could go is taken back to
        // where it went, so the next step up moves at once.
        let reached = self.answers.diff_at.get();
        // Any line taller than the window is read down before the cursor
        // leaves it: a diff, or a long value wrapped (T-1955).
        let on_line = matches!(Self::change_item(&s), Some(Item::Line(_)));
        // Over the first row, up reads the proposal's own words where they
        // run past the whole screen (T-2164); down comes back first.
        let lift = self.answers.lift.get();
        let moved = |app: &mut App, down: bool, step: usize| {
            if down && lift > 0 {
                app.answers.lift.set(lift.saturating_sub(step));
                return;
            }
            let Some(sh) = app.answers.sheet.as_mut() else { return };
            let Some(ch) = sh.change.as_mut() else { return };
            if on_line {
                ch.diff_scroll = ch.diff_scroll.min(reached);
            }
            if on_line && down && more_down {
                ch.diff_scroll += step;
                return;
            }
            if on_line && !down && ch.diff_scroll > 0 {
                ch.diff_scroll = ch.diff_scroll.saturating_sub(step);
                return;
            }
            ch.diff_scroll = 0;
            if !down && sh.cursor == 0 {
                if app.answers.lift_more.get() {
                    app.answers.lift.set(lift + step);
                }
                return;
            }
            sh.cursor = if down { (sh.cursor + 1).min(n - 1) } else { sh.cursor.saturating_sub(1) };
        };
        match code {
            _ if esc => self.sheet_back(),
            KeyCode::Down | KeyCode::Char('j') if plain => moved(self, true, 1),
            KeyCode::Up | KeyCode::Char('k') if plain => moved(self, false, 1),
            KeyCode::PageDown => moved(self, true, page),
            KeyCode::PageUp => moved(self, false, page),
            KeyCode::Char('d') if mods == KeyModifiers::CONTROL => moved(self, true, page),
            KeyCode::Char('u') if mods == KeyModifiers::CONTROL => moved(self, false, page),
            KeyCode::Enter if mods == KeyModifiers::SHIFT || mods == KeyModifiers::ALT => {
                self.open_clarify(&h, super::hand_answers::Back::Choose);
            }
            // The cursor's row may be scrolled off: it is shown before it acts.
            KeyCode::Enter if mods.is_empty() && lift > 0 => self.answers.lift.set(0),
            KeyCode::Enter if mods.is_empty() => self.change_enter(&s, &h)?,
            KeyCode::Char('n') if mods.is_empty() => self.change_note_edit(),
            _ => {}
        }
        self.ctx_dirty();
        Ok(())
    }

    /// A click on the open proposal's row `idx` (an item): the cursor goes
    /// there and it acts as Enter does.
    pub(crate) fn change_point(&mut self, idx: usize) -> Result<bool> {
        let Some(s) = self.answers.sheet.as_ref() else { return Ok(false) };
        let Some(c) = s.change.as_ref() else { return Ok(false) };
        if idx >= c.items().len() {
            return Ok(false);
        }
        self.person(|app| {
            if let Some(sh) = app.answers.sheet.as_mut() {
                if sh.cursor != idx {
                    if let Some(c) = sh.change.as_mut() {
                        c.diff_scroll = 0;
                    }
                }
                sh.cursor = idx;
            }
            let Some((s, h)) = app.sheet_hand().map(|(s, h)| (s.clone(), h.clone())) else {
                return Ok(());
            };
            app.change_enter(&s, &h)?;
            app.ctx_dirty();
            Ok(())
        })
    }

    /// The footer's keys for the open proposal.
    pub(crate) fn change_ctx(&self, s: &Sheet, h: &OpenHand, c: &mut Ctx) {
        c.change_enter = self.change_enter_word(s);
        c.answer_notes = s.note_edit.is_none() && Self::change_notes_here(s);
        c.answer_clarifiable = self.clarifiable(h);
        c.answer_choices = 0;
    }
}
