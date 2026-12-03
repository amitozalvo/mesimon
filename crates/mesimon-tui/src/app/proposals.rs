//! A crown's setup proposals as this computer reads them (T-1573 S3). The
//! hand rides the board; its body does not (S2): it is read once per hand
//! revision with `ReadProposal`, in the background, for every live proposal
//! on the board. A proposal whose body is on another of the person's
//! computers is drawn faded and counts in no needs-you here (D14).
//!
//! The planner runs here as it does in the daemon (`proposal::plan`), on
//! the board as this client last saw it, the machine's tiers and both
//! `CROWN.md` files read raw (`ReadCrownDoc`), so a change's status, impact
//! and diff are the ones Apply will meet. The daemon's run is the one that
//! counts.
use super::*;
use mesimon_core::command::CrownScope;
use mesimon_core::person_hand::OpenHand;
use mesimon_core::proposal::{self, Doc, Proposal, World};
use ulid::Ulid;

/// The daemon's refusal where the body is not on this computer (S2's
/// `ELSEWHERE`), by its start.
pub(crate) const ELSEWHERE: &str = "this proposal is on another computer";

/// The global `CROWN.md` as a person finds it.
pub(crate) const GLOBAL_PATH: &str = "~/.local/state/mesimon/CROWN.md";

/// Where an editor opened by `e` on a proposed `CROWN.md` came from
/// (T-1573 S5, D12): the hand, the revision it was opened at and the
/// change's key.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ProposalEdit {
    pub ticket: Ulid,
    pub hand: String,
    pub revision: u64,
    pub key: String,
}

/// What the live proposals held here would change (T-1573 S5): what the
/// rail's `CROWN.md` rows, the TIERS list and the COLUMN dialog mark
/// "change proposed". A skipped change, and one already so, mark nothing.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Targets {
    pub docs: Vec<CrownScope>,
    /// Tier ids, whatever their scope.
    pub tiers: Vec<String>,
    pub defaults: Vec<mesimon_core::tier::TierScope>,
    /// A column by its name now, and the keys proposed on it: its settings'
    /// file keys, `name` for a rename, `place`, `remove`.
    pub columns: std::collections::BTreeMap<String, Vec<String>>,
}

/// The column dialog's rows and the setting keys each one shows.
pub(crate) fn verb_keys(verb: mesimon_core::keymap::Verb) -> &'static [&'static str] {
    use mesimon_core::keymap::Verb as V;
    match verb {
        V::ColumnName => &["name"],
        V::ColumnDescription => &["description"],
        V::ColumnCollapse => &["collapsed", "collapsed_when_empty"],
        V::ColumnWidth => &["width"],
        V::ColumnStack => &["stacked"],
        V::ColumnRefusesNew => &["refuses_new"],
        V::ColumnWorkspace => &["workspace"],
        V::ColumnArrives => &["arrives_on", "arrives_env"],
        V::ColumnRequiresMerge => &["requires_merge"],
        V::ColumnRequiresPipeline => &["requires_pipeline"],
        V::ColumnBlockedTags => &["blocked_tags"],
        V::ColumnRequiresTicked => &["requires_ticked"],
        V::ColumnOnWorking => &["on_working"],
        V::ColumnOnDone => &["on_done"],
        V::ColumnOnMerged => &["on_merged"],
        V::ColumnFreeWorktree => &["free_worktree"],
        V::ColumnReclaim => &["reclaim", "offers"],
        V::ColumnTrain => &["train"],
        V::ColumnAgentBehaviour => AGENT_KEYS,
        V::ColumnClaudeMode => &["claude_mode"],
        V::ColumnCodexSandbox => &["codex_sandbox"],
        V::ColumnCodexApproval => &["codex_approval"],
        V::ColumnAgyMode => &["agy_mode"],
        V::ColumnTools => &["agent_tools"],
        V::ColumnSleepAfter => &["sleep_after_minutes"],
        _ => &[],
    }
}

/// The AGENT BEHAVIOUR page's settings.
pub(crate) const AGENT_KEYS: &[&str] = &[
    "claude_mode",
    "codex_sandbox",
    "codex_approval",
    "agy_mode",
    "agent_tools",
    "sleep_after_minutes",
];

/// The mark's words where they fit, else the short one.
pub(crate) fn proposed_word(room: usize) -> &'static str {
    if room >= "change proposed".len() {
        "change proposed"
    } else {
        "proposed"
    }
}

/// What this computer holds of one proposal's body.
#[derive(Clone, Debug)]
pub(crate) enum Body {
    Reading,
    Ready {
        proposal: Proposal,
        /// The changes the crown's renewal added (0-based).
        new: Vec<usize>,
    },
    /// The body is on another computer: the hand is drawn faded and
    /// opens nothing here.
    Elsewhere,
    /// The read failed; tried again after `NOTE_RETRY`.
    Failed(String),
}

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub ticket: Ulid,
    pub hand: String,
    pub revision: u64,
    pub body: Body,
    tried: Instant,
}

impl Entry {
    fn fresh(&self, revision: u64) -> bool {
        self.revision == revision
            && match self.body {
                // A read on the wire is asked again until it lands: the
                // slot holds it, and the same key only polls it.
                Body::Reading => false,
                Body::Failed(_) => self.tried.elapsed() < NOTE_RETRY,
                _ => true,
            }
    }
}

/// One `CROWN.md` as `ReadCrownDoc` answered it, raw: the text the daemon
/// diffs against, with its rev (`None` where the file is absent). `under`
/// is the snapshot's rev it was read under: a move there reads it again.
#[derive(Clone, Debug, Default)]
pub(crate) struct DocRead {
    pub rev: Option<u64>,
    pub text: String,
    pub error: Option<String>,
    under: Option<Option<u64>>,
}

#[derive(Default)]
pub(crate) struct Proposals {
    pub entries: Vec<Entry>,
    /// Global, then the board's.
    pub docs: [Option<DocRead>; 2],
    /// The hands whose body is another computer's.
    pub elsewhere: std::collections::HashSet<String>,
    /// The board the open sheet's plan last ran on.
    planned_on: usize,
}

fn slot(scope: CrownScope) -> usize {
    match scope {
        CrownScope::Global => 0,
        CrownScope::Board => 1,
    }
}

/// Whether `h` is a proposal the person can still apply or reject: a
/// change hand whose last response is not the person's Apply or Reject
/// (the daemon's `live`).
pub(crate) fn live(h: &OpenHand) -> bool {
    mesimon_core::person_hand::is_change(h) && answered(h).is_none()
}

/// The person's Apply or Reject on a change hand, if its last response is
/// one: `applied 6 of 7` or `rejected`.
pub(crate) fn answered(h: &OpenHand) -> Option<String> {
    let last = h.responses.last()?;
    match last.kind.as_str() {
        "applied" => {
            // "Applied 6 of 7." is the outcome's first line (`proposal::outcome`).
            let first = last.text.lines().next().unwrap_or("").trim_end_matches('.');
            let words = first.strip_prefix("Applied ").unwrap_or(first);
            Some(format!("applied {words}"))
        }
        "rejected" => Some("rejected".into()),
        // "Undone 3 of 4." is the undo's first line (`proposal::undone_words`).
        // An Apply's answer the crown had not had yet goes first in the
        // same text, so the undo's line is looked for, not assumed first.
        "undone" => {
            let words = last
                .text
                .lines()
                .find_map(|l| l.strip_prefix("Undone "))
                .or_else(|| last.text.lines().next())
                .unwrap_or("")
                .trim_end_matches('.');
            Some(format!("undone {words}"))
        }
        _ => None,
    }
}

/// `n changes`, `1 change`.
pub(crate) fn changes_word(n: usize) -> String {
    if n == 1 {
        "1 change".into()
    } else {
        format!("{n} changes")
    }
}

impl App {
    /// The body this computer holds for hand `id` on `ticket`.
    pub(crate) fn proposal_entry(&self, ticket: Ulid, id: &str) -> Option<&Entry> {
        self.proposals.entries.iter().find(|e| e.ticket == ticket && e.hand == id)
    }

    /// The proposal behind hand `id`, read at the hand's revision.
    pub(crate) fn proposal_body(&self, ticket: Ulid, id: &str) -> Option<(&Proposal, &[usize])> {
        let e = self.proposal_entry(ticket, id)?;
        // Never an earlier revision's body under the hand as it is now.
        let now = self.board.ticket(ticket)?.open_hands.iter().find(|h| h.id == id)?.revision;
        if e.revision != now {
            return None;
        }
        match &e.body {
            Body::Ready { proposal, new } => Some((proposal, new.as_slice())),
            _ => None,
        }
    }

    /// Whether hand `h` waits on the person on this computer (T-1573 S3):
    /// a proposal whose body is another computer's does not.
    pub(crate) fn hand_needs_you(&self, h: &OpenHand) -> bool {
        h.needs_person() && !self.proposals.elsewhere.contains(&h.id)
    }

    /// `hand_needs_you` as the board's counts take it.
    pub(crate) fn needs_here(&self) -> impl Fn(&OpenHand) -> bool + '_ {
        move |h| self.hand_needs_you(h)
    }

    /// Whether hand `id`'s proposal is another computer's.
    pub(crate) fn proposal_elsewhere(&self, id: &str) -> bool {
        self.proposals.elsewhere.contains(id)
    }

    /// A `CROWN.md` the person saved from `e` on a proposed one (D12): the
    /// files read again; where the file now holds the crown's text the
    /// change reads already so, and where it holds anything else the
    /// change is skipped, so the rest can still be applied and the crown
    /// hears it was. A proposal that moved meanwhile is left as it is; the
    /// save stands either way.
    pub(crate) fn proposal_edit_saved(&mut self, ed: &Editor) {
        let Some(pe) = ed.from_proposal.clone() else { return };
        self.poll_proposal_docs(true);
        let Some(h) = self
            .board
            .ticket(pe.ticket)
            .and_then(|t| t.open_hands.iter().find(|h| h.id == pe.hand))
            .cloned()
        else {
            return;
        };
        if !live(&h) || h.revision != pe.revision {
            return;
        }
        let Some(mut p) = self.proposal_body(pe.ticket, &pe.hand).map(|(p, _)| p.clone()) else {
            return;
        };
        let Some(i) = (0..p.changes.len()).find(|&i| p.key(i) == pe.key) else { return };
        if p.is_skipped(i)
            || proposal::status(&p, i, &self.proposal_world()) == proposal::Status::AlreadySo
        {
            if let Some(Body::Ready { .. }) =
                self.proposal_entry(pe.ticket, &pe.hand).map(|e| &e.body)
            {
                self.sync_change_sheet();
                self.change_replan();
            }
            return;
        }
        p.set_skipped(i, true);
        let command = Command::SetProposalSkips {
            ticket: pe.ticket,
            hand: pe.hand.clone(),
            revision: h.revision,
            skipped: p.skipped.clone(),
        };
        match self.req(command) {
            Response::Err { message } => {
                self.status = format!("saved ∙ the crown's change was not skipped: {message}");
            }
            _ => {
                self.remember_skips(pe.ticket, &pe.hand, &p.skipped);
                if let Some(c) = self
                    .answers
                    .sheet
                    .as_mut()
                    .filter(|s| s.id == pe.hand)
                    .and_then(|s| s.change.as_mut())
                {
                    c.proposal.skipped = p.skipped.clone();
                }
                self.change_replan();
                self.status = "saved ∙ your own text; the crown's change is skipped".into();
            }
        }
    }

    /// What every live proposal held here would change (T-1573 S5). At
    /// most two proposals of twelve changes each are open per crown, so
    /// this is worked out where it is drawn.
    pub(crate) fn proposed_targets(&self) -> Targets {
        use proposal::{ColRef, Op, Status, Target};
        let w = self.proposal_world();
        let mut out = Targets::default();
        for e in &self.proposals.entries {
            let Body::Ready { proposal: p, .. } = &e.body else { continue };
            let Some(h) = self.board.ticket(e.ticket).and_then(|t| {
                t.open_hands.iter().find(|h| h.id == e.hand && h.revision == e.revision)
            }) else {
                continue;
            };
            if !live(h) {
                continue;
            }
            for i in 0..p.changes.len() {
                if p.is_skipped(i) || proposal::status(p, i, &w) == Status::AlreadySo {
                    continue;
                }
                match proposal::target(p, i) {
                    Some(Target::Doc(scope)) if !out.docs.contains(&scope) => out.docs.push(scope),
                    Some(Target::Tier(_, id)) if !out.tiers.contains(&id) => out.tiers.push(id),
                    Some(Target::DefaultTier(scope)) if !out.defaults.contains(&scope) => {
                        out.defaults.push(scope)
                    }
                    Some(Target::Column(ColRef::Name(name))) => {
                        let key = match &p.changes[i].op {
                            Op::Setting { key, .. } | Op::Target { key, .. } => key.clone(),
                            Op::RenameColumn { .. } => "name".into(),
                            Op::PlaceColumn { .. } => "place".into(),
                            _ => "remove".into(),
                        };
                        let keys = out.columns.entry(name).or_default();
                        if !keys.contains(&key) {
                            keys.push(key);
                        }
                    }
                    _ => {}
                }
            }
        }
        out
    }

    /// The applied proposal `u` undoes (T-1573 S5, D9): the ticket page's
    /// selected hand, a change hand whose last response is the person's
    /// Apply, its answer not mid-dispatch, its body on this computer.
    pub(crate) fn proposal_undo(&self) -> Option<(Ulid, String)> {
        let ticket = self.ticket_page()?;
        let h = self.lit_ask()?;
        let applied = h.responses.last().is_some_and(|r| r.kind == "applied");
        (mesimon_core::person_hand::is_change(h)
            && applied
            && !self.proposal_elsewhere(&h.id)
            && h.status != "sending")
            .then(|| (ticket, h.id.clone()))
    }

    pub(crate) fn can_dismiss_proposal(&self, ticket: Ulid, h: &OpenHand) -> bool {
        h.dismissible_proposal()
            && self.hand_visible(ticket)
            && self.proposal_body(ticket, &h.id).is_some()
    }

    pub(crate) fn dismiss_proposal(&mut self, ticket: Ulid, h: &OpenHand) -> Result<()> {
        self.status = match self.req(Command::DismissProposal {
            ticket,
            hand: h.id.clone(),
            revision: h.revision,
        }) {
            Response::Ok => "proposal dismissed".into(),
            Response::Err { message } => message,
            _ => "dismissal was not confirmed".into(),
        };
        self.refresh()
    }

    /// `u` on an applied proposal: the first press arms, the second sends
    /// `UndoProposal`. What the daemon says lands on the status line, since
    /// an applied hand opens no sheet to show it on.
    pub(crate) fn undo_proposal(&mut self, ticket: Ulid, hand: String) -> Result<()> {
        let target = (ticket, hand);
        if self.undo_armed.as_ref() != Some(&target) {
            self.undo_armed = Some(target);
            self.status = "u again undoes what you applied ∙ any other key keeps it".into();
            return Ok(());
        }
        self.undo_armed = None;
        let (ticket, hand) = target;
        let command =
            Command::UndoProposal { ticket, hand: hand.clone(), operation: uuid::Uuid::new_v4() };
        match self.req(command) {
            Response::Err { message } => {
                if message.starts_with(ELSEWHERE) {
                    self.proposals.elsewhere.insert(hand);
                }
                self.status = message;
            }
            _ => self.status = "undone ∙ the crown is told".into(),
        }
        self.refresh()
    }

    /// The `CROWN.md` of `scope` as read for the proposals, when loaded.
    /// Why `scope`'s `CROWN.md` could not be read, if it could not.
    pub(crate) fn proposal_doc_error(&self, scope: CrownScope) -> Option<&str> {
        self.proposals.docs[slot(scope)].as_ref().and_then(|d| d.error.as_deref())
    }

    pub(crate) fn proposal_doc(&self, scope: CrownScope) -> Option<&DocRead> {
        self.proposals.docs[slot(scope)].as_ref().filter(|d| d.error.is_none())
    }

    /// Whether every `CROWN.md` change of `p` has its file loaded: until
    /// then its diff is never drawn and never read (a diff against nothing
    /// is all additions).
    pub(crate) fn proposal_docs_loaded(&self, p: &Proposal, i: usize) -> bool {
        match p.changes.get(i).map(|c| &c.op) {
            Some(proposal::Op::CrownDoc { scope, .. }) => self.proposal_doc(*scope).is_some(),
            _ => true,
        }
    }

    /// What every proposal is read against on this computer.
    pub(crate) fn proposal_world(&self) -> World<'_> {
        let doc = |scope: CrownScope| match self.proposal_doc(scope) {
            Some(d) => Doc {
                rev: d.rev,
                bytes: mesimon_core::crowndoc::with_final_newline(&d.text).len() as u64,
                text: d.text.as_str(),
            },
            None => Doc::default(),
        };
        World {
            board: &self.board,
            machine: &self.machine_tiers,
            global: doc(CrownScope::Global),
            doc: doc(CrownScope::Board),
        }
    }

    /// Whether proposed changes to the owner's columns or tags can reach other people.
    pub(crate) fn proposal_shared(&self) -> bool {
        self.teams && self.team.board.as_ref().is_some_and(|b| b.role == "owner")
    }

    /// The words at a proposal's NEEDS YOU row's right (T-1573 S3, N1, N8,
    /// N9): how many changes it holds, what the person did with it, or that
    /// it is another computer's. Its hand open or closed this visit.
    pub(crate) fn change_tail(&self, ticket: Ulid, id: &str) -> Option<String> {
        let t = self.board.ticket(ticket)?;
        let h =
            t.open_hands.iter().find(|h| h.id == id).or_else(|| {
                t.closed_hands.iter().rev().find(|c| c.hand.id == id).map(|c| &c.hand)
            })?;
        if !mesimon_core::person_hand::is_change(h) {
            return None;
        }
        if let Some(done) = answered(h) {
            return Some(done);
        }
        if self.proposal_elsewhere(id) {
            return Some("elsewhere".into());
        }
        self.proposal_body(ticket, id).map(|(p, _)| changes_word(p.changes.len()))
    }

    /// The live proposals on the board, by ticket, hand and revision.
    fn wanted_proposals(&self) -> Vec<(Ulid, String, u64)> {
        self.board
            .tickets
            .iter()
            .filter(|t| !t.is_archived())
            .flat_map(|t| {
                t.open_hands
                    .iter()
                    .filter(|h| live(h) || h.dismissible_proposal())
                    .map(|h| (t.id, h.id.clone(), h.revision))
            })
            .collect()
    }

    /// Keeps every live proposal's body read (T-1573 S3), one read at a
    /// time in the background, and the `CROWN.md` files their changes
    /// diff against. Edge-triggered: the steady state sends nothing.
    pub(crate) fn poll_proposals(&mut self) -> bool {
        let wanted = self.wanted_proposals();
        let before = self.proposals.entries.len();
        self.proposals
            .entries
            .retain(|e| wanted.iter().any(|(t, h, _)| *t == e.ticket && *h == e.hand));
        let mut changed = before != self.proposals.entries.len();
        // One read on the wire at a time; answers already in hand (a
        // fake's, a fast daemon's) let the next go out at once.
        for _ in 0..wanted.len() {
            let next = wanted.iter().find(|(t, h, rev)| {
                !self
                    .proposals
                    .entries
                    .iter()
                    .any(|e| e.ticket == *t && e.hand == *h && e.fresh(*rev))
            });
            let Some((ticket, hand, revision)) = next.cloned() else { break };
            let key = background::ReadKey::Proposal(ticket, hand.clone(), revision);
            let read = Command::ReadProposal { ticket, hand: hand.clone() };
            match self.background_read(key, read) {
                Some(response) => {
                    self.remember_proposal(ticket, &hand, revision, response);
                    changed = true;
                }
                None => {
                    if !self.proposals.entries.iter().any(|e| e.ticket == ticket && e.hand == hand)
                    {
                        self.proposals.entries.push(Entry {
                            ticket,
                            hand,
                            revision,
                            body: Body::Reading,
                            tried: Instant::now(),
                        });
                    }
                    break;
                }
            }
        }
        changed |= self.poll_proposal_docs(false);
        let elsewhere: std::collections::HashSet<String> = self
            .proposals
            .entries
            .iter()
            .filter(|e| matches!(e.body, Body::Elsewhere))
            .map(|e| e.hand.clone())
            .collect();
        if elsewhere != self.proposals.elsewhere {
            self.proposals.elsewhere = elsewhere;
            changed = true;
        }
        // The open sheet's plan runs again on a new board or a new read.
        let board = std::sync::Arc::as_ptr(&self.board) as usize;
        if changed || board != self.proposals.planned_on {
            self.proposals.planned_on = board;
            if self.answers.sheet.is_some() {
                self.sync_change_sheet();
                changed = true;
            }
        }
        changed
    }

    /// One `ReadProposal`'s answer, kept for its hand.
    pub(super) fn remember_proposal(
        &mut self,
        ticket: Ulid,
        hand: &str,
        revision: u64,
        response: Response,
    ) {
        let body = match response {
            // A body read for another revision is not this one's.
            Response::Proposal { revision: r, .. } if r != revision => return,
            Response::Proposal { proposal, new, .. } => Body::Ready { proposal, new },
            Response::Err { message } if message.starts_with(ELSEWHERE) => Body::Elsewhere,
            Response::Err { message } => Body::Failed(message),
            other => Body::Failed(format!("unexpected answer: {other:?}")),
        };
        self.proposals.entries.retain(|e| !(e.ticket == ticket && e.hand == hand));
        self.proposals.entries.push(Entry {
            ticket,
            hand: hand.to_string(),
            revision,
            body,
            tried: Instant::now(),
        });
    }

    /// The person's skips, written to the daemon, kept on the body held
    /// here too (so a reopen at the same revision has them).
    pub(crate) fn remember_skips(&mut self, ticket: Ulid, id: &str, skipped: &[String]) {
        if let Some(Body::Ready { proposal, .. }) = self
            .proposals
            .entries
            .iter_mut()
            .find(|e| e.ticket == ticket && e.hand == id)
            .map(|e| &mut e.body)
        {
            proposal.skipped = skipped.to_vec();
        }
    }

    /// Reads the `CROWN.md` files a live proposal changes: again when the
    /// snapshot's rev for the file moves, or on `force` (a proposal opened,
    /// so a blank file the snapshot does not list is probed afresh).
    pub(crate) fn poll_proposal_docs(&mut self, force: bool) -> bool {
        let mut scopes: Vec<CrownScope> = Vec::new();
        for e in &self.proposals.entries {
            if let Body::Ready { proposal, .. } = &e.body {
                for c in &proposal.changes {
                    if let proposal::Op::CrownDoc { scope, .. } = &c.op {
                        if !scopes.contains(scope) {
                            scopes.push(*scope);
                        }
                    }
                }
            }
        }
        let mut changed = false;
        for scope in scopes {
            let under = self.crown_docs.iter().find(|m| m.scope == scope).map(|m| m.rev);
            let held = &self.proposals.docs[slot(scope)];
            if !force && held.as_ref().is_some_and(|d| d.under == Some(under)) {
                continue;
            }
            let read = match self.client.request(Command::ReadCrownDoc { scope }) {
                Ok(Response::CrownDoc { meta, .. }) if meta.read_clipped => DocRead {
                    error: Some(format!(
                        "{} exceeds 32 KiB ∙ edit it directly on disk",
                        scope.rail_label()
                    )),
                    under: Some(under),
                    ..Default::default()
                },
                Ok(Response::CrownDoc { meta, text }) => {
                    DocRead { rev: Some(meta.rev), text, error: None, under: Some(under) }
                }
                // The one answer that means the file is not there (T-1557).
                Ok(Response::Err { message }) if message.ends_with("is absent") => {
                    DocRead { rev: None, text: String::new(), error: None, under: Some(under) }
                }
                Ok(Response::Err { message }) => {
                    DocRead { error: Some(message), under: Some(under), ..Default::default() }
                }
                Ok(other) => DocRead {
                    error: Some(format!("unexpected answer: {other:?}")),
                    under: Some(under),
                    ..Default::default()
                },
                Err(e) => DocRead {
                    error: Some(format!("could not read it: {e}")),
                    under: Some(under),
                    ..Default::default()
                },
            };
            let same = held
                .as_ref()
                .is_some_and(|d| d.rev == read.rev && d.text == read.text && d.error == read.error);
            self.proposals.docs[slot(scope)] = Some(read);
            changed |= !same;
        }
        changed
    }
}
