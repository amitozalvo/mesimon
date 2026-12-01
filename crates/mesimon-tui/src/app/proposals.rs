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

    /// Whether this board's columns reach other people: the daemon's
    /// `team_column_proposal` for the owner, the one computer that may
    /// propose a column change on a shared board.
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
                t.open_hands.iter().filter(|h| live(h)).map(|h| (t.id, h.id.clone(), h.revision))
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
