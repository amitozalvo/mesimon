//! A crown's setup proposal unfolded on its hand (T-1573 S3, frames N1–N9
//! and W0–W6 of T-1573's Revision 2). Its changes come in groups, one per
//! target (a column, a tier, a default, a `CROWN.md`); the person keeps or
//! skips each change (`space`, D6), and the pure planner runs on every
//! toggle (`proposal::plan`, E43), so what leans on a skipped change and
//! what the board would refuse show before the walk to Apply.
//!
//! Apply never acts on a first Enter it should not: a kept `CROWN.md`
//! change whose diff has not been on screen to its last row is opened
//! first, and any kept change that carries an impact word arms Apply, so a
//! second Enter applies (D5). Skips are written as they are made
//! (`SetProposalSkips`), so they outlive the sheet, a question back, the
//! crown's renewal and a restart.
use super::hand_answers::Sheet;
use super::*;
use mesimon_core::person_hand::OpenHand;
use mesimon_core::proposal::{self, Op, Plan, Proposal, Status, Target, Verdict};
use std::collections::BTreeSet;

/// One group: consecutive changes on one target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Group {
    pub changes: Vec<usize>,
    pub target: Option<Target>,
}

impl Group {
    /// A `CROWN.md` group: its one change is a diff to be read.
    pub fn doc(&self) -> bool {
        matches!(self.target, Some(Target::Doc(_)))
    }
}

/// The groups of `p`, in its order.
pub(crate) fn groups(p: &Proposal) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    for i in 0..p.changes.len() {
        let t = proposal::target(p, i);
        match out.last_mut() {
            Some(g) if g.target == t && t.is_some() => g.changes.push(i),
            _ => out.push(Group { changes: vec![i], target: t }),
        }
    }
    out
}

/// A row the cursor stops on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Item {
    Group(usize),
    /// A change inside an open group of more than one.
    Change(usize),
    Apply,
    Reject,
    Clarify,
}

/// What a change's tick says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tick {
    Kept,
    Skipped,
    /// Some of the group kept.
    Partly,
    /// Its target moved since: never applied.
    Held,
    /// It leans on a change that is not applied.
    Needs,
}

impl Tick {
    pub fn mark(self) -> &'static str {
        match self {
            Tick::Kept => "[x]",
            Tick::Skipped => "[ ]",
            Tick::Partly => "[~]",
            Tick::Held => "[–]",
            Tick::Needs => "[·]",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ChangeSheet {
    /// The body as read, the person's skips on it.
    pub proposal: Proposal,
    /// What the screen showed: Apply names it.
    pub digest: String,
    /// The changes the crown's renewal added.
    pub new: Vec<usize>,
    pub groups: Vec<Group>,
    /// Groups the person opened or closed: a `CROWN.md` group the first
    /// draw unfolded reads open until toggled (`unfold`).
    pub toggled: BTreeSet<usize>,
    /// Whether the first draw had room to unfold the `CROWN.md` diffs
    /// (W0), decided once, on that draw.
    pub unfold: std::cell::Cell<Option<bool>>,
    /// Which changes Apply would keep: not skipped, not held.
    pub keep: Vec<bool>,
    /// `CROWN.md` changes whose file is not read yet (or could not be):
    /// neither held nor read, and Apply opens them first.
    pub pending: Vec<bool>,
    pub plan: Plan,
    /// How far the cursor's diff is read down, in rows from its top.
    pub diff_scroll: usize,
}

impl ChangeSheet {
    pub fn is_open(&self, g: usize) -> bool {
        let first = self.groups.get(g).is_some_and(Group::doc) && self.unfold.get() == Some(true);
        first ^ self.toggled.contains(&g)
    }

    /// The rows the cursor stops on.
    pub fn items(&self) -> Vec<Item> {
        let mut out = Vec::new();
        for (g, group) in self.groups.iter().enumerate() {
            out.push(Item::Group(g));
            if self.is_open(g) && group.changes.len() > 1 {
                out.extend(group.changes.iter().map(|i| Item::Change(*i)));
            }
        }
        out.extend([Item::Apply, Item::Reject, Item::Clarify]);
        out
    }

    /// Change `i`'s status, `Open` while its file is not read: a file
    /// never read has not changed since.
    pub fn status(&self, i: usize, w: &proposal::World<'_>) -> Status {
        if self.pending.get(i).copied().unwrap_or(false) {
            Status::Open
        } else {
            proposal::status(&self.proposal, i, w)
        }
    }

    pub fn verdict(&self, i: usize) -> Option<&Verdict> {
        self.plan.verdicts.get(i)
    }

    /// Whether `i` stands in the plan.
    pub fn lands(&self, i: usize) -> bool {
        matches!(self.verdict(i), Some(Verdict::Apply | Verdict::AlreadySo))
    }

    pub fn tick(&self, i: usize, status: &Status) -> Tick {
        if matches!(status, Status::Held(_)) {
            return Tick::Held;
        }
        if self.pending.get(i).copied().unwrap_or(false) {
            return if self.proposal.is_skipped(i) { Tick::Skipped } else { Tick::Kept };
        }
        match self.verdict(i) {
            Some(Verdict::Needs(_)) => Tick::Needs,
            Some(Verdict::Held(_)) => Tick::Held,
            _ if self.proposal.is_skipped(i) => Tick::Skipped,
            _ => Tick::Kept,
        }
    }

    /// Whether Space reaches change `i`: never one the board holds, nor
    /// one leaning on a change that is not applied (W6).
    pub fn tickable(&self, i: usize, status: &Status) -> bool {
        if self.pending.get(i).copied().unwrap_or(false) {
            return true;
        }
        !matches!(status, Status::Held(_))
            && !matches!(self.verdict(i), Some(Verdict::Needs(_) | Verdict::Held(_)))
            && proposal::parents(&self.proposal, i).iter().all(|k| self.lands(*k))
    }

    /// The keys Apply sends: every change kept, those that lean on a
    /// skipped one included, so the crown hears them as skipped.
    pub fn keep_keys(&self) -> Vec<String> {
        (0..self.proposal.changes.len())
            .filter(|i| self.keep.get(*i).copied().unwrap_or(false))
            .map(|i| self.proposal.key(i))
            .collect()
    }

    /// Counts for the Apply row: applied, skipped (by the person or with
    /// what they lean on), held, and refused.
    pub fn counts(&self) -> (usize, usize, usize, usize) {
        let mut c = (0, 0, 0, 0);
        for (i, v) in self.plan.verdicts.iter().enumerate() {
            match v {
                // A file not read yet holds nothing: it is checked once read.
                Verdict::Held(_) if self.pending.get(i).copied().unwrap_or(false) => c.0 += 1,
                Verdict::Apply | Verdict::AlreadySo => c.0 += 1,
                // Left out by the board, not the person: held.
                Verdict::Skipped if !self.proposal.is_skipped(i) => c.2 += 1,
                Verdict::Skipped | Verdict::Needs(_) => c.1 += 1,
                Verdict::Held(_) => c.2 += 1,
                Verdict::Refused(_) => c.3 += 1,
            }
        }
        c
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
            && Self::answerable(h)
            && s.step == super::hand_answers::Step::Choose
    }

    /// A sheet for `p` on this board: every skip as stored, the plan run.
    pub(crate) fn change_sheet(&self, p: &Proposal, new: &[usize]) -> ChangeSheet {
        let (keep, pending, plan) = self.change_plan(p);
        ChangeSheet {
            proposal: p.clone(),
            digest: p.digest(),
            new: new.to_vec(),
            groups: groups(p),
            toggled: BTreeSet::new(),
            unfold: std::cell::Cell::new(None),
            keep,
            pending,
            plan,
            diff_scroll: 0,
        }
    }

    /// What Apply would keep (not skipped, not held, a file not yet read
    /// kept), which changes wait on their file, and the plan of the kept.
    fn change_plan(&self, p: &Proposal) -> (Vec<bool>, Vec<bool>, Plan) {
        let w = self.proposal_world();
        let pending: Vec<bool> =
            (0..p.changes.len()).map(|i| !self.proposal_docs_loaded(p, i)).collect();
        let keep: Vec<bool> = (0..p.changes.len())
            .map(|i| {
                !p.is_skipped(i)
                    && (pending[i] || !matches!(proposal::status(p, i, &w), Status::Held(_)))
            })
            .collect();
        let plan = proposal::plan(p, &keep, &w);
        (keep, pending, plan)
    }

    /// The plan again, on the board as it is now.
    pub(crate) fn change_replan(&mut self) {
        let Some(c) = self.answers.sheet.as_ref().and_then(|s| s.change.as_ref()) else { return };
        let (keep, pending, plan) = self.change_plan(&c.proposal);
        if let Some(c) = self.answers.sheet.as_mut().and_then(|s| s.change.as_mut()) {
            c.keep = keep;
            c.pending = pending;
            c.plan = plan;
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
        let Some(h) =
            self.board.ticket(ticket).and_then(|t| t.open_hands.iter().find(|h| h.id == id))
        else {
            return;
        };
        if !proposals::live(h) || h.revision != revision {
            return;
        }
        let Some((p, new)) = self.proposal_body(ticket, &id).map(|(p, n)| (p.clone(), n.to_vec()))
        else {
            return;
        };
        let sheet = self.change_sheet(&p, &new);
        if let Some(s) = self.answers.sheet.as_mut() {
            s.change = Some(sheet);
            s.cursor = 0;
        }
    }

    /// The cursor's item on the open proposal.
    pub(crate) fn change_item(s: &Sheet) -> Option<Item> {
        let c = s.change.as_ref()?;
        let items = c.items();
        items.get(s.cursor.min(items.len().saturating_sub(1))).copied()
    }

    /// The first kept `CROWN.md` change the person has not read to its
    /// last row, by group.
    pub(crate) fn change_unread(&self, s: &Sheet) -> Option<usize> {
        let c = s.change.as_ref()?;
        c.groups.iter().position(|g| {
            g.doc()
                && g.changes.iter().any(|i| {
                    let pending = c.pending.get(*i).copied().unwrap_or(false);
                    // A file already as proposed has nothing to read.
                    c.keep.get(*i).copied().unwrap_or(false)
                        && (pending
                            || (!matches!(c.verdict(*i), Some(Verdict::AlreadySo))
                                && !self.change_read(s, *i)))
                })
        })
    }

    /// Whether change `i`'s diff has been on screen to its last row.
    pub(crate) fn change_read(&self, s: &Sheet, i: usize) -> bool {
        self.answers.read.borrow().contains(&(s.id.clone(), s.revision, i))
    }

    /// What Enter on the cursor's row does, for the footer.
    pub(crate) fn change_enter_word(&self, s: &Sheet) -> &'static str {
        let Some(c) = s.change.as_ref() else { return "" };
        match Self::change_item(s) {
            Some(Item::Group(g)) => {
                if c.is_open(g) {
                    "close"
                } else {
                    "open"
                }
            }
            Some(Item::Change(_)) => "close",
            Some(Item::Apply) => {
                if self.change_unread(s).is_some() {
                    "read CROWN.md"
                } else if s.armed || !self.change_arms(s) {
                    "apply"
                } else {
                    "review"
                }
            }
            Some(Item::Reject) => "reject",
            Some(Item::Clarify) => "ask agent",
            None => "",
        }
    }

    /// Whether Apply asks twice: a kept change carries an impact word (D5).
    pub(crate) fn change_arms(&self, s: &Sheet) -> bool {
        let Some(c) = s.change.as_ref() else { return false };
        // Only what lands arms it: the rows under an armed Apply name the
        // same changes (`change_impacts`).
        let lands: Vec<bool> = (0..c.proposal.changes.len()).map(|i| c.lands(i)).collect();
        proposal::arms(&c.proposal, &lands, &self.proposal_world(), self.proposal_shared())
    }

    /// What Space does on the cursor's row: `skip`, `keep`, or nothing.
    pub(crate) fn change_space_word(&self, s: &Sheet) -> &'static str {
        let Some(c) = s.change.as_ref() else { return "" };
        let w = self.proposal_world();
        let reach: Vec<usize> = match Self::change_item(s) {
            Some(Item::Group(g)) => c.groups[g].changes.clone(),
            Some(Item::Change(i)) => vec![i],
            _ => return "",
        };
        let tickable: Vec<usize> =
            reach.into_iter().filter(|i| c.tickable(*i, &c.status(*i, &w))).collect();
        if tickable.is_empty() {
            ""
        } else if tickable.iter().any(|i| !c.proposal.is_skipped(*i)) {
            "skip"
        } else {
            "keep"
        }
    }

    /// Space: the cursor's change, or its whole group, kept or skipped,
    /// written at once; a refusal puts it back.
    fn change_toggle(&mut self, ticket: ulid::Ulid, h: &OpenHand) {
        let Some(s) = self.answers.sheet.as_ref() else { return };
        let word = self.change_space_word(s);
        if word.is_empty() {
            return;
        }
        let Some(c) = s.change.as_ref() else { return };
        let w = self.proposal_world();
        let reach: Vec<usize> = match Self::change_item(s) {
            Some(Item::Group(g)) => c.groups[g].changes.clone(),
            Some(Item::Change(i)) => vec![i],
            _ => return,
        };
        let mut next = c.proposal.clone();
        if word == "skip" {
            for i in reach {
                if c.tickable(i, &c.status(i, &w)) {
                    next.set_skipped(i, true);
                }
            }
        } else {
            // Kept back in order: a change whose parent this same press keeps
            // comes back with it (a new column and its settings).
            let mut kept_now = std::collections::BTreeSet::new();
            for i in reach {
                let pending = c.pending.get(i).copied().unwrap_or(false);
                let free = pending || !matches!(c.status(i, &w), Status::Held(_));
                let parents = proposal::parents(&c.proposal, i)
                    .into_iter()
                    .all(|k| c.lands(k) || kept_now.contains(&k));
                if free && parents {
                    next.set_skipped(i, false);
                    kept_now.insert(i);
                }
            }
        }
        let skipped = next.skipped.clone();
        let written = self.answer_write(Command::SetProposalSkips {
            ticket,
            hand: h.id.clone(),
            revision: h.revision,
            skipped,
        });
        if !written {
            return;
        }
        // The body this computer holds keeps them too: a fold and a
        // reopen at the same revision read it again.
        self.remember_skips(ticket, &h.id, &next.skipped);
        if let Some(c) = self.answers.sheet.as_mut().and_then(|s| s.change.as_mut()) {
            c.proposal = next;
        }
        self.change_replan();
    }

    /// Enter on the open proposal's row.
    fn change_enter(&mut self, s: &Sheet, h: &OpenHand) -> Result<()> {
        let Some(c) = s.change.as_ref() else { return Ok(()) };
        match Self::change_item(s) {
            Some(Item::Group(g)) => self.change_fold(g, None),
            Some(Item::Change(i)) => {
                let g = c.groups.iter().position(|g| g.changes.contains(&i)).unwrap_or(0);
                self.change_fold(g, Some(false));
            }
            Some(Item::Apply) => self.change_apply(s, h)?,
            Some(Item::Reject) => {
                if self.held_too_soon(s) {
                    return Ok(());
                }
                let note = Self::change_note(s, "reject");
                let sent = self.answer_write(Command::RejectProposal {
                    ticket: s.ticket,
                    hand: h.id.clone(),
                    revision: h.revision,
                    note,
                    operation: s.operation,
                });
                if sent {
                    self.after_send(s.ticket, &h.id);
                }
            }
            Some(Item::Clarify) => self.open_clarify(h, super::hand_answers::Back::Choose),
            None => {}
        }
        Ok(())
    }

    /// Opens or closes group `g` (`want` forces it), the cursor on its head.
    fn change_fold(&mut self, g: usize, want: Option<bool>) {
        let Some(s) = self.answers.sheet.as_mut() else { return };
        let Some(c) = s.change.as_mut() else { return };
        if want.is_none_or(|w| w != c.is_open(g)) && !c.toggled.remove(&g) {
            c.toggled.insert(g);
        }
        c.diff_scroll = 0;
        if let Some(at) = c.items().iter().position(|it| *it == Item::Group(g)) {
            s.cursor = at;
        }
    }

    /// The `CROWN.md` change under the cursor that `e` opens (D12): a
    /// document group, not armed, its file read and readable.
    pub(crate) fn change_editable(
        &self,
        s: &Sheet,
    ) -> Option<(usize, mesimon_core::command::CrownScope)> {
        if s.armed {
            return None;
        }
        let c = s.change.as_ref()?;
        let Some(Item::Group(g)) = Self::change_item(s) else { return None };
        let i = *c.groups.get(g)?.changes.first()?;
        let proposal::Op::CrownDoc { scope, .. } = &c.proposal.changes.get(i)?.op else {
            return None;
        };
        let readable =
            !c.pending.get(i).copied().unwrap_or(true) && self.proposal_doc_error(*scope).is_none();
        readable.then_some((i, *scope))
    }

    /// `e`: the `CROWN.md` editor, holding the crown's proposed text over
    /// the file's own rev, so the save is the person's and is refused
    /// where the file moved since it was read here.
    fn change_edit_yourself(&mut self, s: &Sheet, h: &OpenHand) -> Result<()> {
        let Some((i, scope)) = self.change_editable(s) else { return Ok(()) };
        let Some(c) = s.change.as_ref() else { return Ok(()) };
        let proposal::Op::CrownDoc { text, .. } = &c.proposal.changes[i].op else {
            return Ok(());
        };
        if !self.board.is_crowned(s.ticket) {
            self.status = "ticket is not crowned".into();
            return Ok(());
        }
        let (opened_rev, current) = match self.req(Command::ReadCrownDoc { scope }) {
            Response::CrownDoc { meta, text } => {
                if meta.read_clipped || text.len() > mesimon_core::board::NOTE_MAX_BYTES {
                    self.status =
                        format!("{} exceeds 32 KiB ∙ edit it directly on disk", scope.rail_label());
                    return Ok(());
                }
                (Some(meta.rev), meta.inline_truncated.then_some(text))
            }
            Response::Err { message } if message.ends_with("is absent") => (None, None),
            Response::Err { message } => {
                self.status = message;
                return Ok(());
            }
            _ => return Ok(()),
        };
        let Some(title) = self.board.ticket(s.ticket).map(|t| t.title.clone()) else {
            return Ok(());
        };
        let mut ed = Editor::new(
            EditorPurpose::CrownDoc { ticket: Some(s.ticket), scope, from_playbook: None },
            EditBuffer::from_text(title, mesimon_core::board::TITLE_MAX_BYTES),
            TextArea::from_text(
                current.as_ref().unwrap_or(text),
                mesimon_core::board::NOTE_MAX_BYTES,
            ),
            Field::Body,
        );
        ed.opened_rev = opened_rev;
        ed.seeded = true;
        ed.grow = self.card_grow();
        ed.from_proposal = Some(super::proposals::ProposalEdit {
            ticket: s.ticket,
            hand: h.id.clone(),
            revision: h.revision,
            key: c.proposal.key(i),
        });
        self.mode = Mode::Editor(ed);
        self.status = if current.is_some() {
            format!("current {} ∙ ^s saves your edits", scope.rail_label())
        } else {
            format!("the crown's {} ∙ ^s saves it as yours", scope.rail_label())
        };
        Ok(())
    }

    /// The note written beside Apply or Reject, for that one.
    fn change_note(s: &Sheet, on: &str) -> Option<String> {
        Some(s.note.trim().to_string())
            .filter(|n| !n.is_empty() && s.note_on.as_deref() == Some(on))
    }

    /// Enter on Apply: an unread `CROWN.md` first (E36), then the arm where
    /// a kept change carries a word (D5, E38), then the apply.
    fn change_apply(&mut self, s: &Sheet, h: &OpenHand) -> Result<()> {
        let Some(c) = s.change.as_ref() else { return Ok(()) };
        if let Some(g) = self.change_unread(s) {
            self.change_fold(g, Some(true));
            return Ok(());
        }
        let (applied, _, _, refused) = c.counts();
        if refused > 0 || !c.plan.stands() {
            self.answers.error = "nothing applied ∙ a kept change cannot stand".into();
            return Ok(());
        }
        if applied == 0 {
            self.answers.error = "no change is kept: reject the proposal instead".into();
            return Ok(());
        }
        if !s.armed && self.change_arms(s) {
            if let Some(sh) = self.answers.sheet.as_mut() {
                sh.armed = true;
            }
            return Ok(());
        }
        if self.held_too_soon(s) {
            return Ok(());
        }
        let sent = self.answer_write(Command::ApplyProposal {
            ticket: s.ticket,
            hand: h.id.clone(),
            revision: h.revision,
            digest: c.digest.clone(),
            keep: c.keep_keys(),
            note: Self::change_note(s, "apply"),
            operation: s.operation,
        });
        if sent {
            self.after_send(s.ticket, &h.id);
        } else if let Some(sh) = self.answers.sheet.as_mut() {
            sh.armed = false;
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
        let items = c.items();
        let n = items.len().max(1);
        // How far the cursor's diff may still scroll, as the last frame
        // drew it.
        let more_down = self.answers.diff_more.get();
        let page = self.answers.diff_page.get().max(1);
        // A scroll asked past where the window could go is taken back to
        // where it went, so the next step up moves at once.
        let reached = self.answers.diff_at.get();
        let on_doc = matches!(Self::change_item(&s), Some(Item::Group(g)) if c.groups[g].doc() && c.is_open(g));
        let moved = |app: &mut App, down: bool, step: usize| {
            let Some(sh) = app.answers.sheet.as_mut() else { return };
            let Some(ch) = sh.change.as_mut() else { return };
            if on_doc {
                ch.diff_scroll = ch.diff_scroll.min(reached);
            }
            if on_doc && down && more_down {
                ch.diff_scroll += step;
                return;
            }
            if on_doc && !down && ch.diff_scroll > 0 {
                ch.diff_scroll = ch.diff_scroll.saturating_sub(step);
                return;
            }
            ch.diff_scroll = 0;
            sh.cursor = if down { (sh.cursor + 1).min(n - 1) } else { sh.cursor.saturating_sub(1) };
            sh.armed = false;
        };
        match code {
            _ if esc => {
                if s.armed {
                    if let Some(sh) = self.answers.sheet.as_mut() {
                        sh.armed = false;
                    }
                } else {
                    self.sheet_back();
                }
            }
            KeyCode::Enter if mods == KeyModifiers::SHIFT => {
                if !s.armed {
                    self.open_clarify(&h, super::hand_answers::Back::Choose);
                }
            }
            KeyCode::Down | KeyCode::Char('j') if plain && !s.armed => moved(self, true, 1),
            KeyCode::Up | KeyCode::Char('k') if plain && !s.armed => moved(self, false, 1),
            KeyCode::PageDown if !s.armed => moved(self, true, page),
            KeyCode::PageUp if !s.armed => moved(self, false, page),
            KeyCode::Char('d') if mods == KeyModifiers::CONTROL && !s.armed => {
                moved(self, true, page)
            }
            KeyCode::Char('u') if mods == KeyModifiers::CONTROL && !s.armed => {
                moved(self, false, page)
            }
            KeyCode::Enter if mods.is_empty() => self.change_enter(&s, &h)?,
            KeyCode::Char(' ') if mods.is_empty() && !s.armed => self.change_toggle(s.ticket, &h),
            KeyCode::Char('e') if mods.is_empty() && self.change_editable(&s).is_some() => {
                self.change_edit_yourself(&s, &h)?;
            }
            KeyCode::Char('n') if mods.is_empty() && !s.armed => {
                let on = match Self::change_item(&s) {
                    Some(Item::Apply) => "apply",
                    Some(Item::Reject) => "reject",
                    _ => return Ok(()),
                };
                if let Some(sh) = self.answers.sheet.as_mut() {
                    let seed = if sh.note_on.as_deref() == Some(on) || sh.note_on.is_none() {
                        sh.note.clone()
                    } else {
                        String::new()
                    };
                    sh.note_edit = Some(crate::text::EditBuffer::from_text(
                        seed,
                        super::hand_answers::NOTE_MAX,
                    ));
                }
            }
            _ => {}
        }
        self.ctx_dirty();
        Ok(())
    }

    /// A click on the open proposal's row `idx` (an item): the cursor goes
    /// there and it acts as Enter does, Apply's read and arm included.
    pub(crate) fn change_point(&mut self, idx: usize) -> Result<bool> {
        let Some(s) = self.answers.sheet.as_ref() else { return Ok(false) };
        let Some(c) = s.change.as_ref() else { return Ok(false) };
        if idx >= c.items().len() {
            return Ok(false);
        }
        self.person(|app| {
            if let Some(sh) = app.answers.sheet.as_mut() {
                if sh.cursor != idx {
                    sh.armed = false;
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
        c.change_space = self.change_space_word(s);
        c.change_armed = s.armed;
        let doc = self.change_editable(s);
        c.change_editable = doc.is_some();
        c.change_edit_current = doc
            .and_then(|(_, scope)| self.proposal_doc(scope))
            .is_some_and(|doc| mesimon_core::mcp::crown_doc_truncated(&doc.text));
        c.answer_notes = matches!(Self::change_item(s), Some(Item::Apply | Item::Reject))
            && s.note_edit.is_none();
        c.answer_clarifiable = Self::clarifiable(h);
        c.answer_choices = 0;
    }

    /// The impact rows under an armed Apply (N6): each word among the kept
    /// changes, with what it means here.
    pub(crate) fn change_impacts(&self, s: &Sheet) -> Vec<(&'static str, String)> {
        let Some(c) = s.change.as_ref() else { return Vec::new() };
        let w = self.proposal_world();
        let shared = self.proposal_shared();
        let p = &c.proposal;
        let mut out: Vec<(&'static str, String)> = Vec::new();
        for i in 0..p.changes.len() {
            if !c.lands(i) {
                continue;
            }
            for word in proposal::impact(p, i, &w, shared) {
                // The global file's `every board` is said by `crown rules`.
                if word == proposal::Impact::EveryBoard
                    && matches!(p.changes[i].op, Op::CrownDoc { .. })
                {
                    continue;
                }
                let words = mesimon_core::text::scrub_cells(&impact_words(p, i, word, &w), false);
                let line = (word.word(), words);
                if !out.contains(&line) {
                    out.push(line);
                }
            }
        }
        out
    }
}

/// What an impact word means for change `i`, one line.
pub(crate) fn impact_words(
    p: &Proposal,
    i: usize,
    word: proposal::Impact,
    w: &proposal::World<'_>,
) -> String {
    use proposal::Impact;
    let Some(c) = p.changes.get(i) else { return String::new() };
    let row = proposal::row(p, i, w);
    let col = |r: &proposal::ColRef| proposal::shown(p, r);
    match (&c.op, word) {
        (Op::CrownDoc { scope, .. }, Impact::CrownRules) => match scope {
            mesimon_core::command::CrownScope::Board => {
                "this board's crown reads the new CROWN.md next turn".into()
            }
            mesimon_core::command::CrownScope::Global => {
                "every crown on this machine reads it from its next turn".into()
            }
        },
        (Op::CrownDoc { scope, text }, Impact::Removes) => {
            let file = match scope {
                mesimon_core::command::CrownScope::Board => "this board's CROWN.md",
                mesimon_core::command::CrownScope::Global => "the global CROWN.md",
            };
            if text.trim().is_empty() {
                format!("{file} is removed")
            } else {
                format!("{file} loses most of its lines")
            }
        }
        (Op::Target { col: c, key, to }, Impact::ActsByItself) => {
            let when = match key.as_str() {
                "on_working" => "its agent starts working",
                "on_done" => "a turn ends or a plan opens",
                _ => "its branch merges",
            };
            let to = to.as_ref().map_or("stays".to_string(), col);
            format!("{} moves a ticket to {to} when {when}", col(c))
        }
        (Op::Setting { col: c, .. }, Impact::GateOff) => {
            format!("{} {} turns off", col(c), row.label)
        }
        (Op::Setting { col: c, .. }, _) => {
            format!("{} {} {} → {}", col(c), row.label, row.before, row.after)
        }
        (Op::RemoveColumn { col: c }, _) => format!("column {} is removed", col(c)),
        (Op::RemoveTier { name, .. }, Impact::Removes) => format!("tier {name} is removed"),
        (Op::DefaultTier { .. }, Impact::NewDefault) => {
            format!("new tickets start on {}", row.after)
        }
        (Op::NewTier { tier, .. }, Impact::EveryBoard) => {
            format!("tier {} is offered on every board", tier.name)
        }
        (Op::TierField { name, .. }, Impact::EveryBoard)
        | (Op::RemoveTier { name, .. }, Impact::EveryBoard) => {
            format!("tier {name} is this machine's, on every board")
        }
        (_, Impact::EveryBoard) => "the machine's default, on every board".into(),
        (_, Impact::Shared) => "the people this board is shared with see it".into(),
        _ => format!("{} {} → {}", row.label, row.before, row.after),
    }
}
