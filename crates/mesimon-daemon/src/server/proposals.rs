//! A crown's proposed setup change (T-1573, slice S2): the daemon's half.
//!
//! The crown's `propose_change` opens a hand of kind `change` on its own
//! ticket and writes the proposal's body to `.mesimon/board/proposals/<hand
//! id>.json` (`store::proposals`); nothing of the board moves. The person
//! approves or rejects it whole at this machine (`Action::ApplySetup`,
//! T-1836): an Approve reads every target afresh, lays every change on a
//! clone with `proposal::plan` (the functions a person's own edits call)
//! and writes it only if all of it stands, each write checked, before the
//! crown is told through the hand's ordinary answer road.

use super::person_hands::answers::{error, note_line, revise};
use super::*;
use crate::store::proposals::{self as files, Outcome, PreImage, ProposalFile};
use mesimon_core::command::{AgentCrownDocView, CrownScope};
use mesimon_core::person_hand::rule;
use mesimon_core::person_hand::{
    self as person_hand, is_change, AskSpec, AskState, HandOperation, HandReceipt, HandResponse,
    HandStatus, OpenHand, PairedHandOrigin, PersonHands,
};
use mesimon_core::proposal::{self, ColRef, Doc, Input, Op, Plan, Proposal, Verdict, World};
use mesimon_core::structure::Parts;
use mesimon_core::tier::{MachineTiers, TierScope};
use serde_json::{json, Map, Value};
use ulid::Ulid;
use uuid::Uuid;

/// The most proposals one crown holds open at once (the proposal's "no
/// nagging"): a third is refused until one is answered or renewed.
pub(super) const MAX_OPEN_PROPOSALS: usize = 2;

/// The refusal while the person turned *Proposes setup* off (E2).
pub(super) const PROPOSES_OFF: &str =
    "Settings → Crown → Proposes setup is off; a person turns it on, or makes the change";

/// Where the body is on another of the person's computers (E34).
pub(super) const ELSEWHERE: &str = "this proposal is on another computer: answer it there";

/// Where the body of an applied proposal is on another computer (D14).
pub(super) const UNDO_ELSEWHERE: &str = "this proposal is on another computer: undo it there";

/// Which of the person's presses a plan's writes belong to.
#[derive(Clone, Copy)]
enum Road {
    Apply,
    Undo,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProposalAccess {
    Review,
    Read,
    Dismiss,
}

/// A proposal is decided whole (T-1836): skips and partial decisions stay refused.
pub(super) const WHOLE: &str = "a proposal is approved or rejected whole, with an optional note";

/// A proposal that moved between the screen's draw and the press (E23).
pub(super) const CHANGED: &str = "this proposal changed since it was shown ∙ look again";
/// An Approve that names no screen: a client from before T-1836.
pub(super) const REOPEN: &str =
    "this board was updated since the proposal opened ∙ close it and open it again to approve";

/// Whether `h` is a proposal still waiting on the person or the crown: not
/// yet applied, rejected or withdrawn.
pub(in crate::server) fn live(h: &OpenHand) -> bool {
    is_change(h)
        && !h
            .responses
            .last()
            .is_some_and(|r| matches!(r.kind.as_str(), "applied" | "rejected" | "undone"))
}

const PARTIAL: &str = "Part of a setup proposal already applied. While it remains open, the board \
    refuses changes to it, withdrawal with lower_hand, and new setup proposals. The person's Reject \
    puts back what applied. Approve finishes what is left.";
const UNCROWNED_PARTIAL: &str =
    "This ticket no longer wears the crown. Reject puts back what already applied.";

impl Daemon {
    /// A live hand owns the writes recorded in its body. A missing body can
    /// be on another computer. Other read failures cannot establish that it
    /// is safe to discard the hand or take a new proposal against this setup.
    pub(in crate::server) fn check_proposal_release(
        &self,
        h: &OpenHand,
    ) -> Result<(), &'static str> {
        if live(h) {
            match files::read(&self.paths, &h.id) {
                Ok(f) if !f.proposal.landed.is_empty() => return Err(PARTIAL),
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err("An open setup proposal could not be read.")
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Older writers allowed a question after a partial Approve. Return it
    /// to review before dispatch recovery. The saved questions and revision
    /// still have to match the body's revision in open_proposal.
    pub(in crate::server) fn recover_partial_questions(&mut self) {
        let mut recovered = Vec::new();
        for t in self.board.tickets.iter().filter(|t| !t.is_archived()) {
            let mut hands = None;
            for (i, h) in t.open_hands.iter().enumerate() {
                if live(h)
                    && h.status != HandStatus::Open
                    && h.responses.last().is_some_and(|r| r.kind == "clarify")
                    && files::read(&self.paths, &h.id).is_ok_and(|f| {
                        f.outcome.is_none()
                            && !f.proposal.landed.is_empty()
                            && f.ticket.is_none_or(|id| id == t.id)
                    })
                {
                    let copy = hands.get_or_insert_with(|| t.person_hands());
                    copy.open_hands[i].details.status = HandStatus::Open;
                }
            }
            if let Some(hands) = hands {
                recovered.push((t.id, hands));
            }
        }
        for (ticket, hands) in recovered {
            if let Err(e) = self.save_person_hands(ticket, hands) {
                self.journal.line(&format!("partial proposal not reopened: {e}"));
            }
        }
    }
}

/// Whether two proposals say the same thing (E31): the same reason and why,
/// and the same changes, each with its base and its why. The ids a proposal
/// mints for its new tiers are left out (`Proposal::key`), so the same tier
/// proposed twice is one proposal. `Proposal::digest` stays the screen's
/// check, ids and all, since it names the body the person saw.
fn same_proposal(a: &Proposal, b: &Proposal) -> bool {
    a.reason == b.reason
        && a.why == b.why
        && a.keys() == b.keys()
        && a.changes
            .iter()
            .map(|c| (&c.base, &c.why))
            .eq(b.changes.iter().map(|c| (&c.base, &c.why)))
}

/// Setup vocabulary shared from the board owner's computer.
fn shared_vocabulary(op: &Op) -> Option<&'static str> {
    match op {
        Op::NewTag { .. } | Op::UndoTag { .. } => Some("tags"),
        Op::NewColumn { .. }
        | Op::RenameColumn { .. }
        | Op::PlaceColumn { .. }
        | Op::Setting { .. }
        | Op::Target { .. }
        | Op::RemoveColumn { .. } => Some("columns"),
        _ => None,
    }
}

impl Daemon {
    /// What this computer holds of `h`'s body, read against the hand as the
    /// hand rule names it (T-1952), and the body itself where it reads.
    pub(in crate::server) fn proposal_body(
        &self,
        ticket: Ulid,
        h: &OpenHand,
    ) -> (rule::Body, std::io::Result<ProposalFile>) {
        use rule::Body;
        let file = match files::read(&self.paths, &h.id) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Body::Missing, Err(e)),
            Err(e) => return (Body::Unreadable, Err(e)),
        };
        // What an Approve wrote matters while the proposal is still open.
        let partial = live(h) && !file.proposal.landed.is_empty();
        let body = if file.ticket.is_some_and(|t| t != ticket) {
            if partial {
                Body::ForeignPartial
            } else {
                Body::Foreign
            }
        } else if live(h) {
            // The person's question back moves the hand's revision and not
            // the body's: one per question asked since the body was written,
            // plus one for any revoked paired question (`not_sent`) since
            // then. A resent question (`ResendHandAnswers`) is a second
            // response at the same revision, so questions are counted by
            // revision.
            let clarifies = h
                .responses
                .iter()
                .filter(|r| r.kind == "clarify" && r.revision >= file.revision)
                .map(|r| r.revision)
                .collect::<std::collections::HashSet<_>>()
                .len() as u64;
            let reopened = h
                .operations
                .iter()
                .filter(|o| {
                    matches!(o.receipt.status.as_str(), "not_sent" | "cancelled")
                        && o.receipt.revision >= file.revision
                })
                .count() as u64;
            let fresh = file.revision.checked_add(clarifies).and_then(|r| r.checked_add(reopened))
                == Some(h.revision);
            match (fresh, partial) {
                (true, false) => Body::Clean,
                (true, true) => Body::Partial,
                (false, false) => Body::Stale,
                (false, true) => Body::StalePartial,
            }
        } else {
            let end = file.undone.as_ref().or(file.outcome.as_ref());
            let said = h.responses.last();
            let applied =
                file.undone.is_none() && file.outcome.as_ref().is_some_and(|o| o.kind == "applied");
            if end.zip(said).is_some_and(|(o, r)| o.kind == r.kind && o.revision == r.revision) {
                Body::Decided
            } else if applied {
                Body::Applied
            } else {
                Body::Stale
            }
        };
        (body, Ok(file))
    }
}

/// The proposal's body, or `elsewhere` where this computer holds none: the
/// hand came from another of the person's computers.
fn read_body(paths: &Paths, hand: &str, elsewhere: &str) -> Result<ProposalFile, String> {
    files::read(paths, hand).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => elsewhere.to_string(),
        _ => format!("the proposal could not be read: {e}"),
    })
}

/// Cancel only this attempt. The first undelivered question returns to
/// review, a retry returns to its unknown delivery, and an undelivered
/// follow-up leaves the earlier question with the crown.
pub(in crate::server) fn cancel_question(h: &mut OpenHand) {
    if matches!(h.responses.as_slice(), [.., prev, last] if prev.revision == last.revision) {
        // Only a resend shares a revision. Restore its original operation
        // for another explicit resend and keep the cancellation receipt.
        h.details.responses.pop();
        h.details.status = HandStatus::DeliveryUnknown;
        return;
    }
    // Keep every question for open_proposal's revision check. A refusal
    // before dispatch may come after the send timestamp was reserved.
    if let Some(r) = h.details.responses.last_mut() {
        r.sent_ms = None;
    }
    h.details.status =
        if h.dispatched_question().is_some() { HandStatus::Waiting } else { HandStatus::Open };
}

/// A question gives the proposal back to the crown until renewal or withdrawal.
fn decision_blocked(h: &OpenHand) -> Result<(), &'static str> {
    match h.status {
        HandStatus::Queued | HandStatus::Sending => {
            Err("a question about this proposal is on its way to the crown")
        }
        _ if h.status != HandStatus::Open
            && h.responses.last().is_some_and(|r| r.kind == "clarify") =>
        {
            Err("Still waiting for the crown to renew or withdraw the proposal.")
        }
        _ => Ok(()),
    }
}

fn stamp_of(rev: Option<u64>) -> String {
    rev.map_or_else(|| "absent".into(), proposal::rev_stamp)
}

#[cfg(test)]
pub(in crate::server) fn stamp_for_test(bytes: &[u8]) -> String {
    proposal::rev_stamp(mesimon_core::crowndoc::disk_rev(bytes, bytes.len() as u64))
}

/// The proposal's own words for a plan that cannot stand: each held or
/// refused change by its number, the board's sentence after it.
fn held_words(p: &Proposal, plan: &Plan) -> String {
    let rows: Vec<String> = plan
        .verdicts
        .iter()
        .enumerate()
        .filter_map(|(i, v)| match v {
            Verdict::Held(why) | Verdict::Refused(why) => {
                Some(format!("change {}: {} ({why})", i + 1, proposal::line(p, i)))
            }
            _ => None,
        })
        .collect();
    format!("nothing applied ∙ {}", rows.join("; "))
}

impl Daemon {
    /// `list_board`'s `setup` for the crown (T-1573): the board's columns,
    /// its settings and tiers, and the machine's tiers. A `propose_change`
    /// names it, and one read before any of them moved is refused (E3).
    pub(super) fn setup_stamp(&self) -> String {
        let parts = Parts::default();
        let board = mesimon_core::structure::digest(&self.board, parts);
        let machine = serde_json::to_string(&self.machine_tiers.value).unwrap_or_default();
        let bytes = board.bytes().chain([0u8]).chain(machine.bytes());
        format!("{:016x}", mesimon_core::text::fnv1a(bytes))
    }

    /// Each column's settings that differ from a new column's, in the keys
    /// the column file spells (T-1573): what a proposal reads first.
    pub(super) fn column_setting_views(
        &self,
    ) -> std::collections::BTreeMap<String, Map<String, Value>> {
        let fresh = mesimon_core::board::ColumnSettings::default();
        self.board
            .sorted_columns()
            .into_iter()
            .filter_map(|c| {
                let set: Map<String, Value> = proposal::SETTINGS
                    .iter()
                    .filter_map(|s| {
                        let v = proposal::setting(&c.settings, s.key);
                        (v != proposal::setting(&fresh, s.key)).then(|| (s.key.to_string(), v))
                    })
                    .collect();
                (!set.is_empty()).then(|| (c.name.clone(), set))
            })
            .collect()
    }

    /// Each `CROWN.md` as a proposal names it (T-1573): read off the
    /// unfiltered slot, so a blank file has a rev to replace.
    pub(super) fn proposal_doc_views(&self) -> Vec<AgentCrownDocView> {
        [CrownScope::Global, CrownScope::Board]
            .into_iter()
            .map(|scope| {
                let raw = self.crown_docs.raw(scope);
                AgentCrownDocView {
                    scope,
                    rev: stamp_of(raw.map(|r| r.0)),
                    bytes: raw.map_or(0, |r| r.1),
                }
            })
            .collect()
    }

    fn proposal_doc(&self, scope: CrownScope) -> Doc<'_> {
        match self.crown_docs.raw(scope) {
            Some((rev, bytes, text)) => Doc { rev: Some(rev), bytes, text },
            None => Doc::default(),
        }
    }

    /// What a proposal is read against, as it stands now.
    fn proposal_world(&self) -> World<'_> {
        World {
            board: &self.board,
            machine: &self.machine_tiers.value,
            global: self.proposal_doc(CrownScope::Global),
            doc: self.proposal_doc(CrownScope::Board),
        }
    }

    /// Both `CROWN.md` files and `tiers.toml` read afresh, whatever their
    /// stamps say: a proposal and an Apply check against disk now. Never reads
    /// or adopts `columns.toml` — column drift is detected and refused in
    /// `preflight` before any column write (T-1755).
    fn refresh_setup(&mut self) {
        let docs = self.crown_docs.refresh_all(&self.paths);
        if docs.rules_changed {
            self.crown_rules.forget(None);
        }
        let tiers = self.machine_tiers.reload_now();
        if docs.snapshot_changed || tiers {
            self.broadcast();
        }
    }

    /// `propose_change` (T-1573): the crown's proposal, read and checked
    /// against the board as it is, its body written, then its hand opened.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn agent_propose_change(
        &mut self,
        ticket: Ulid,
        session: Uuid,
        reason: &str,
        why: &str,
        changes: &[Value],
        seen: Option<String>,
        id: Option<String>,
    ) -> Response {
        let by = Principal::Agent { session };
        let crown = self.board.is_crowned(ticket);
        if !crown {
            return error(self.crown_refusal(ticket, "the board's setup"));
        }
        if !self.board.crown_proposes {
            return error(PROPOSES_OFF);
        }
        if let Decision::Deny { reason } =
            authorize(&by, &Action::ProposeSetup { crown }, &Resource::Board)
        {
            return error(format!("denied: {reason}"));
        }
        if let Some(message) = self.team_viewer_refusal() {
            return error(message);
        }
        let Some(recipient) = self.hand_recipient(session) else {
            return error("original conversation unavailable");
        };
        let Some(t) = self.board.ticket(ticket).filter(|t| !t.is_archived()) else {
            return error("ticket is unavailable");
        };
        let mut hands = t.person_hands();
        self.refresh_setup();
        match seen {
            None => return error("seen is required: list_board's setup"),
            Some(s) if s != self.setup_stamp() => {
                return error(
                    "the board's setup changed since it was read; read list_board again for setup",
                )
            }
            Some(_) => {}
        }
        let by_name = by.note_author();
        let now = now_ms();
        let mine =
            |h: &OpenHand| live(h) && h.by == by_name && h.conversation == recipient.conversation;
        let target = if let Some(id) = id {
            let Some(idx) = hands.open_hands.iter().position(|h| h.id == id) else {
                return error("no open proposal has that id");
            };
            let h = &mut hands.open_hands[idx];
            self.recognize_proposal_reply(ticket, h, &recipient);
            if !mine(h)
                && !(live(h) && h.waiting() && self.received_crown_reply(ticket, h, &recipient))
            {
                return error("that hand is not this session's open proposal");
            }
            // A question back on its way, or an answer, is not overwritten.
            if !matches!(
                hands.open_hands[idx].status,
                HandStatus::Open
                    | HandStatus::Waiting
                    | HandStatus::Stale
                    | HandStatus::UnsafeInput
            ) {
                return error("this revision already has a response");
            }
            let old = match read_body(&self.paths, &id, ELSEWHERE) {
                Ok(f) => f,
                Err(message) => return error(message),
            };
            Some((idx, old))
        } else {
            None
        };
        let world = self.proposal_world();
        let built = proposal::build(Input { reason, why, changes }, &world, &mut || {
            Ulid::new().to_string()
        });
        // An id-less repeat can also return a waiting proposal to the person.
        // Only a matching body reuses its existing bases and pre-images.
        let existing = target.or_else(|| {
            let body = &built.as_ref().ok()?.proposal;
            hands.open_hands.iter().enumerate().filter(|(_, h)| mine(h)).find_map(|(i, h)| {
                files::read(&self.paths, &h.id)
                    .ok()
                    .filter(|f| same_proposal(&f.proposal, body))
                    .map(|f| (i, f))
            })
        });
        let same = existing.as_ref().is_some_and(|(_, old)| {
            built.as_ref().is_ok_and(|b| same_proposal(&old.proposal, &b.proposal))
        });
        if !same {
            // A partial write can invalidate its own base. Check it first,
            // then any sibling or former crown, before reporting build errors.
            if existing.as_ref().is_some_and(|(_, old)| !old.proposal.landed.is_empty()) {
                return error(PARTIAL);
            }
            for ticket in self.board.tickets.iter().filter(|t| !t.is_archived()) {
                for hand in &ticket.open_hands {
                    if let Err(reason) = self.check_proposal_release(hand) {
                        return error(reason);
                    }
                }
            }
        }
        let built = match built {
            Ok(b) => b,
            Err(message) => return error(message),
        };
        let mut body = built.proposal;
        for change in &body.changes {
            if let Op::CrownDoc { scope, .. } = change.op {
                if let Err(message) = self.crown_docs.check_pre_image(scope) {
                    return error(message);
                }
            }
        }
        if let Some(noun) = body.changes.iter().find_map(|c| shared_vocabulary(&c.op)) {
            if let Err(message) = self.team_setup_proposal(noun) {
                return error(message);
            }
        }
        let mut previous = None;
        let mut pre = Vec::new();
        let (idx, status, new) = if let Some((idx, old)) = existing {
            let waiting = hands.open_hands[idx].waiting();
            if same && !waiting {
                body = old.proposal;
                (idx, "already_open", Vec::new())
            } else {
                if waiting && hands.full() {
                    return error("nine hands are open");
                }
                let new = if same {
                    body = old.proposal.clone();
                    pre = old.pre.clone();
                    Vec::new()
                } else {
                    proposal::renew(&old.proposal, &body)
                };
                let idx = revise(&mut hands, idx, now);
                previous = Some(old);
                (idx, "renewed", new)
            }
        } else {
            if hands.open_hands.iter().filter(|h| mine(h)).count() >= MAX_OPEN_PROPOSALS {
                return error(format!(
                    "{MAX_OPEN_PROPOSALS} proposals are open: renew one by its id, or \
                     wait for the person's answer"
                ));
            }
            if hands.full() {
                return error("nine hands are open");
            }
            hands.open_hands.push(OpenHand {
                id: person_hands::fresh_id(),
                reason: String::new(),
                by: by_name.clone(),
                at_ms: now,
                details: AskState {
                    revision: 1,
                    conversation: recipient.conversation.clone(),
                    ..Default::default()
                },
            });
            (hands.open_hands.len() - 1, "opened", Vec::new())
        };
        if status != "already_open" && self.ticket_stranded(ticket) {
            return error(crate::server::teamglue::STRANDED);
        }
        let hand = &mut hands.open_hands[idx];
        if status != "already_open" {
            // renew() has kept the earlier conversation on the old occurrence.
            hand.details.conversation = recipient.conversation.clone();
            hand.reason = body.reason.clone();
            hand.details.ask = Some(AskSpec {
                kind: proposal::KIND.into(),
                why: body.why.clone(),
                options: Vec::new(),
                url: None,
                context_url: None,
                recommend: None,
                forge_target: None,
            });
            hand.details.status = HandStatus::Open;
            let file = ProposalFile {
                ticket: Some(ticket),
                hand: hand.id.clone(),
                revision: hand.revision,
                proposal: body.clone(),
                pre,
                new,
                ..Default::default()
            };
            if let Err(e) = files::write(&self.paths, &file) {
                return error(format!("the proposal could not be saved: {e:#}"));
            }
        }
        let (hand_id, revision) = (hand.id.clone(), hand.revision);
        let lines = (0..body.changes.len()).map(|i| proposal::line(&body, i)).collect();
        if status != "already_open" {
            if let Err(e) = self.save_person_hands(ticket, hands) {
                // No hand names the body just written: put back the one the
                // hand still names, or take away the one no hand names.
                match previous {
                    Some(old) => {
                        let _ = files::write(&self.paths, &old);
                    }
                    None => {
                        if let Ok(path) = files::path(&self.paths, &hand_id) {
                            let _ = std::fs::remove_file(path);
                        }
                    }
                }
                return error(e);
            }
            self.feed.board(by.actor(), "propose_change", Some(ticket));
            let detail = format!("{} ∙ {} changes", body.reason, body.changes.len());
            self.record_crown_act(
                ticket,
                ticket,
                "proposed setup",
                now,
                ActExtra { detail, ..Default::default() },
            );
        }
        Response::AgentProposed {
            id: hand_id,
            revision,
            status: status.into(),
            changes: lines,
            already: built.already,
            board_version: self.board_version,
        }
    }

    /// A reply by ID can be the first evidence of a lost delivery receipt.
    /// Only normalize the private copy, for the exact dispatched recipient.
    pub(in crate::server) fn recognize_proposal_reply(
        &self,
        ticket: Ulid,
        h: &mut OpenHand,
        me: &person_hand::Recipient,
    ) {
        if live(h)
            && h.status == HandStatus::DeliveryUnknown
            && h.responses.last().is_some_and(|r| {
                r.kind == "clarify" && r.sent_ms.is_some() && r.recipient.as_ref() == Some(me)
            })
            && person_hand::crown_recipient(&self.board, ticket, h).as_ref() == Some(me)
            && self.question_body(ticket, h).is_ok()
        {
            h.details.status = HandStatus::Waiting;
        }
    }

    pub(in crate::server) fn question_body(
        &self,
        ticket: Ulid,
        h: &OpenHand,
    ) -> Result<Proposal, String> {
        self.open_proposal(ticket, &h.id, Some(h.revision), ProposalAccess::Review)
            .map(|(_, _, file)| file.proposal)
    }

    /// AnswerHand, independent of whether this person may write setup.
    pub(in crate::server) fn check_proposal_question(
        &self,
        ticket: Ulid,
        h: &OpenHand,
    ) -> Result<(), String> {
        if !self.holds_hand_ticket(ticket) {
            return Err(ELSEWHERE.into());
        }
        if let Some(reason) = self.team_viewer_refusal() {
            return Err(reason);
        }
        if !self.board.is_crowned(ticket) || self.paired_hand_asker(ticket, h).is_none() {
            return Err("asker unavailable".into());
        }
        if !matches!(h.status, HandStatus::Open | HandStatus::UnsafeInput)
            && !h.can_ask_again(&self.board, ticket)
        {
            return Err(CHANGED.into());
        }
        if !self.question_body(ticket, h)?.landed.is_empty() {
            return Err("Part of this proposal already applied. Reject puts it back or Approve finishes what is left.".into());
        }
        Ok(())
    }

    /// One open proposal at `revision`, with its hands and its body: the
    /// check every person command makes first.
    fn open_proposal(
        &self,
        ticket: Ulid,
        hand: &str,
        revision: Option<u64>,
        access: ProposalAccess,
    ) -> Result<(PersonHands, usize, ProposalFile), String> {
        let Some(t) = self.board.ticket(ticket).filter(|t| !t.is_archived()) else {
            return Err("ticket unavailable".into());
        };
        let hands = t.person_hands();
        let Some(idx) = hands.open_hands.iter().position(|h| h.id == hand && is_change(h)) else {
            return Err("no open proposal has that id".into());
        };
        let h = &hands.open_hands[idx];
        let completed = h.dismissible_proposal() && access != ProposalAccess::Review;
        if access == ProposalAccess::Dismiss && !completed {
            return Err(
                "this proposal cannot be dismissed while it is awaiting review or delivery".into(),
            );
        }
        if !live(h) && !completed {
            return Err("this proposal was already answered".into());
        }
        if revision.is_some_and(|r| r != h.revision) {
            return Err(CHANGED.into());
        }
        let file = read_body(&self.paths, hand, ELSEWHERE)?;
        if completed {
            let outcome = file.undone.as_ref().or(file.outcome.as_ref());
            let response = h.responses.last().expect("completed proposal has a response");
            if file.ticket.is_some_and(|t| t != ticket)
                || !outcome
                    .is_some_and(|o| o.kind == response.kind && o.revision == response.revision)
            {
                return Err(CHANGED.into());
            }
            return Ok((hands, idx, file));
        }
        // The person's question back moves the hand's revision and not the
        // body's: one per question asked since the body was written, plus one
        // for any revoked paired question (`not_sent`) since then. A resent
        // question (`ResendHandAnswers`) is a second response at the same
        // revision, so questions are counted by revision.
        let clarifies = h
            .responses
            .iter()
            .filter(|r| r.kind == "clarify" && r.revision >= file.revision)
            .map(|r| r.revision)
            .collect::<std::collections::HashSet<_>>()
            .len() as u64;
        let reopened = h
            .operations
            .iter()
            .filter(|o| {
                matches!(o.receipt.status.as_str(), "not_sent" | "cancelled")
                    && o.receipt.revision >= file.revision
            })
            .count() as u64;
        if file.revision.checked_add(clarifies).and_then(|r| r.checked_add(reopened))
            != Some(h.revision)
            || file.ticket.is_some_and(|t| t != ticket)
        {
            return Err(CHANGED.into());
        }
        Ok((hands, idx, file))
    }

    /// `ReadProposal`: the body for the person's screen.
    pub(super) fn read_proposal(&self, ticket: Ulid, hand: &str) -> Response {
        match self.open_proposal(ticket, hand, None, ProposalAccess::Read) {
            Ok((hands, idx, file)) => Response::Proposal {
                ticket,
                hand: hand.to_string(),
                revision: hands.open_hands[idx].revision,
                proposal: file.proposal,
                new: file.new,
            },
            Err(message) => error(message),
        }
    }

    pub(super) fn dismiss_proposal(&mut self, ticket: Ulid, hand: &str, revision: u64) -> Response {
        self.dismiss_proposal_as(&Principal::Local, ticket, hand, revision)
    }

    pub(super) fn dismiss_proposal_as(
        &mut self,
        by: &Principal,
        ticket: Ulid,
        hand: &str,
        revision: u64,
    ) -> Response {
        let (mut hands, idx, _) =
            match self.open_proposal(ticket, hand, Some(revision), ProposalAccess::Dismiss) {
                Ok(record) => record,
                Err(message) => return error(message),
            };
        hands.close(idx, person_hand::DISMISSED.into(), now_ms());
        match self.save_person_hands(ticket, hands) {
            Ok(()) => {
                self.feed.board(by.actor(), "dismiss_proposal", Some(ticket));
                Response::Ok
            }
            Err(e) => error(e.to_string()),
        }
    }

    /// `SetProposalSkips` and the page's skip toggle: refused since T-1836,
    /// a proposal is approved or rejected whole.
    pub(super) fn set_proposal_skips(&mut self) -> Response {
        error(WHOLE)
    }

    /// Where the crown that proposed hears the answer: its conversation,
    /// here or (for a local decision only) on another of the person's computers.
    fn proposal_recipient(
        &self,
        ticket: Ulid,
        h: &OpenHand,
        paired: bool,
    ) -> Option<person_hand::Recipient> {
        let sid: Uuid = h.by.strip_prefix("agent:")?.parse().ok()?;
        self.hand_recipient(sid)
            .or_else(|| {
                (!paired)
                    .then(|| self.seat_remote_recipient(ticket, sid, &h.conversation))
                    .flatten()
            })
            .filter(|d| d.conversation == h.conversation)
    }

    /// The answer queued on the hand: its words the outcome, the person's
    /// note after them, delivered as any answer is.
    #[allow(clippy::too_many_arguments)]
    fn answer_proposal(
        &mut self,
        ticket: Ulid,
        mut hands: PersonHands,
        idx: usize,
        paired: Option<PairedHandOrigin>,
        kind: &str,
        text: String,
        note: Option<String>,
        operation: Uuid,
        request: String,
    ) -> Response {
        let dest = self.proposal_recipient(ticket, &hands.open_hands[idx], paired.is_some());
        let now = now_ms();
        let h = &mut hands.open_hands[idx];
        let status = if dest.is_some() { HandStatus::Queued } else { HandStatus::AskerUnavailable };
        h.details.responses.push(HandResponse {
            paired,
            kind: kind.into(),
            text,
            operation,
            revision: h.revision,
            recipient: dest,
            position: 0,
            queued_ms: now,
            frame: None,
            pane: None,
            note,
            wire_key: None,
            sent_ms: None,
        });
        h.details.revision += 1;
        h.details.status = status.clone();
        let receipt = HandReceipt {
            id: h.id.clone(),
            revision: h.revision,
            status: status.as_str().into(),
            route: "person".into(),
        };
        h.details.operations.push(HandOperation { operation, request, receipt: receipt.clone() });
        match self.save_person_hands(ticket, hands) {
            Ok(()) => Response::HandReceipt { receipt },
            Err(e) => error(e),
        }
    }

    fn note_ok(note: &Option<String>) -> Result<Option<String>, String> {
        match note.as_deref().map(str::trim) {
            None | Some("") => Ok(None),
            Some(n) if note_line(n) => Ok(Some(n.to_string())),
            Some(_) => Err("a note is one readable line".into()),
        }
    }

    /// `RejectProposal`: nothing written; the crown is told.
    pub(super) fn reject_proposal(
        &mut self,
        ticket: Ulid,
        hand: &str,
        revision: u64,
        note: Option<String>,
        operation: Uuid,
    ) -> Response {
        self.reject_proposal_as(
            &Principal::Local,
            None,
            ticket,
            hand,
            revision,
            None,
            note,
            operation,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn reject_proposal_as(
        &mut self,
        by: &Principal,
        paired: Option<PairedHandOrigin>,
        ticket: Ulid,
        hand: &str,
        revision: u64,
        expected_digest: Option<&str>,
        note: Option<String>,
        operation: Uuid,
    ) -> Response {
        let note = match Self::note_ok(&note) {
            Ok(n) => n,
            Err(m) => return error(m),
        };
        let request = match &paired {
            Some(origin) => {
                json!(["reject", origin, hand, revision, expected_digest, note]).to_string()
            }
            None => json!(["reject", hand, revision, note]).to_string(),
        };
        if let Some(t) = self.board.ticket(ticket) {
            if let Some(r) = person_hands::answers::replay(&t.person_hands(), operation, &request) {
                return r;
            }
        }
        let (hands, idx, mut file) =
            match self.open_proposal(ticket, hand, Some(revision), ProposalAccess::Review) {
                Ok(x) => x,
                Err(message) => return error(message),
            };
        if let Err(message) = decision_blocked(&hands.open_hands[idx]) {
            return error(message);
        }
        if expected_digest.is_some_and(|d| file.proposal.digest() != d) {
            return error(CHANGED);
        }
        // An Approve that stopped partway wrote some of it (T-1836): Reject
        // puts that back, and the crown hears what is on disk either way.
        let text = match self.put_back_landed(by, hand, &mut file) {
            Ok(text) => text,
            Err(message) => return error(message),
        };
        file.outcome = Some(Outcome {
            kind: "rejected".into(),
            at_ms: now_ms(),
            revision,
            applied: Vec::new(),
            written: None,
            text: text.clone(),
        });
        if let Err(e) = files::write(&self.paths, &file) {
            return error(format!("the proposal could not be saved: {e:#}"));
        }
        let resp = self.answer_proposal(
            ticket, hands, idx, paired, "rejected", text, note, operation, request,
        );
        if matches!(resp, Response::HandReceipt { .. }) {
            self.feed.board_outcome(by.actor(), "reject_proposal", Some(ticket), "rejected");
        }
        resp
    }

    /// Reject's words, once what an Approve that stopped partway wrote is
    /// put back (T-1836). Nothing landed: "Nothing changed." What cannot be
    /// put back (edited since, or the write fails) stays, and is named.
    fn put_back_landed(
        &mut self,
        by: &Principal,
        hand: &str,
        file: &mut ProposalFile,
    ) -> Result<String, String> {
        let p = file.proposal.clone();
        if p.landed.is_empty() {
            return Ok(proposal::rejected(&p));
        }
        let Ok(hand_id) = hand.parse() else { return Err("not a proposal id".into()) };
        self.refresh_setup();
        let world = self.proposal_world();
        let pre: Vec<(usize, Value)> =
            file.pre.iter().map(|x| (x.change, x.before.clone())).collect();
        let undo = proposal::undo(hand_id, &p, &p.landed, &pre, &world);
        let plan = proposal::plan_undo(&undo, &world);
        let what: Vec<String> =
            (0..undo.proposal.changes.len()).map(|i| proposal::line(&undo.proposal, i)).collect();
        let stays = |why: &str| {
            proposal::rejected_after_partial(
                &p,
                &format!(
                    "An earlier Approve stopped partway, and what it wrote stays: {} ({why}).",
                    what.join("; ")
                ),
            )
        };
        if !plan.stands() {
            let why = held_words(&undo.proposal, &plan).replace("nothing applied", "left as it is");
            return Ok(stays(&why));
        }
        let words = proposal::undone_words(&undo, &plan, &world);
        self.write_plan(by, &undo.proposal, plan, Road::Undo, &mut Vec::new())?;
        file.proposal.landed.clear();
        Ok(proposal::rejected_after_partial(
            &p,
            &format!("An earlier Approve stopped partway; what it wrote is put back.\n{words}"),
        ))
    }

    /// `ApplyProposal`: the person's Apply, on the writer in one message.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_proposal(
        &mut self,
        ticket: Ulid,
        hand: &str,
        revision: u64,
        digest: &str,
        review_stamp: Option<&str>,
        keep: Vec<String>,
        note: Option<String>,
        operation: Uuid,
    ) -> Response {
        self.apply_proposal_as(
            &Principal::Local,
            None,
            ticket,
            hand,
            revision,
            digest,
            review_stamp,
            keep,
            note,
            operation,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_proposal_as(
        &mut self,
        by: &Principal,
        paired: Option<PairedHandOrigin>,
        ticket: Ulid,
        hand: &str,
        revision: u64,
        digest: &str,
        expected_review_stamp: Option<&str>,
        keep: Vec<String>,
        note: Option<String>,
        operation: Uuid,
    ) -> Response {
        let note = match Self::note_ok(&note) {
            Ok(n) => n,
            Err(m) => return error(m),
        };
        let request = match &paired {
            Some(origin) => {
                json!(["apply", origin, hand, revision, digest, expected_review_stamp, keep, note])
                    .to_string()
            }
            // The stamp checks what was shown and writes nothing, so a local
            // operation's input is as before T-1836: its retry, one saved by
            // an earlier build included, replays its receipt (T-1836 review).
            None => json!(["apply", hand, revision, digest, keep, note]).to_string(),
        };
        if let Some(t) = self.board.ticket(ticket) {
            if let Some(r) = person_hands::answers::replay(&t.person_hands(), operation, &request) {
                return r;
            }
        }
        let (hands, idx, mut file) =
            match self.open_proposal(ticket, hand, Some(revision), ProposalAccess::Review) {
                Ok(x) => x,
                Err(message) => return error(message),
            };
        if let Err(message) = decision_blocked(&hands.open_hands[idx]) {
            return error(message);
        }
        if !self.board.is_crowned(ticket) {
            return error(if file.proposal.landed.is_empty() {
                "this ticket no longer wears the crown: nothing applied"
            } else {
                UNCROWNED_PARTIAL
            });
        }
        let p = file.proposal.clone();
        if p.digest() != digest {
            return error(CHANGED);
        }
        let keys = p.keys();
        if let Some(k) = keep.iter().find(|k| !keys.contains(k)) {
            return error(format!("no change {k} in this proposal"));
        }
        // Approved whole (T-1836): every change, as the screen listed them.
        if keys.iter().any(|k| !keep.contains(k)) {
            return error(WHOLE);
        }
        let kept = proposal::kept(&p);
        self.refresh_setup();
        let world = self.proposal_world();
        let mut plan = proposal::plan(&p, &kept, &world);
        // Approve writes only what its screen showed (T-1836): a client
        // that names no screen is from before, and reads it again first.
        let Some(want_stamp) = expected_review_stamp else { return error(REOPEN) };
        let shared = self.team_setup_proposal("columns").unwrap_or(false);
        if proposal::shown_stamp(revision, &p, &plan, &world, shared) != want_stamp {
            return error(CHANGED);
        }
        if !plan.stands() {
            return error(held_words(&p, &plan));
        }
        let Ok(hand_id) = hand.parse() else { return error("not a proposal id") };
        plan.mark_new_tags(&p, hand_id);
        let applying =
            |i: usize| matches!(plan.verdicts.get(i), Some(Verdict::Apply | Verdict::AlreadySo));
        // A change an earlier press already wrote keeps the pre-image read
        // before that press; a column made keeps its settings as made, so
        // Undo leaves it once the person edits it (T-1836).
        let pre: Vec<PreImage> = (0..p.changes.len())
            .filter(|&i| applying(i))
            .map(|i| {
                let kept = p.landed.contains(&i).then(|| file.pre.iter().find(|x| x.change == i));
                match kept.flatten() {
                    Some(old) => old.clone(),
                    None => {
                        let made = proposal::made_image(&p, i, &plan.board);
                        let before =
                            if made.is_null() { proposal::pre_image(&p, i, &world) } else { made };
                        PreImage { change: i, before }
                    }
                }
            })
            .collect();
        let text = proposal::outcome(&p, &plan);
        let only = |want: fn(&Verdict) -> bool| -> Vec<usize> {
            (0..p.changes.len()).filter(|&i| plan.verdicts.get(i).is_some_and(want)).collect()
        };
        // A prior Apply may have committed the registry before a later write failed.
        // Its retry still owns that addition, while a person's identical tag stays theirs.
        let mut written = only(|v| matches!(v, Verdict::Apply));
        for i in only(|v| matches!(v, Verdict::AlreadySo)) {
            let ours = match &p.changes[i].op {
                Op::NewTag { group, name } => {
                    self.board.tag_def(*group, name).and_then(|t| t.proposal) == Some(hand_id)
                }
                _ => p.landed.contains(&i),
            };
            if ours {
                written.push(i);
            }
        }
        written.sort_unstable();
        let earlier = p.landed.clone();
        file.pre = pre;
        file.outcome = Some(Outcome {
            kind: "applied".into(),
            at_ms: now_ms(),
            revision,
            applied: only(|v| matches!(v, Verdict::Apply | Verdict::AlreadySo)),
            written: Some(written),
            text: text.clone(),
        });
        let encoded = match files::encode(&file) {
            Ok(encoded) => encoded,
            Err(e) => return error(e.to_string()),
        };
        let applied = plan.applied();
        // Saved before anything is written (T-1836): the pre-images, and
        // what this press is about to write counted as the proposal's, so a
        // write that lands and an outcome that cannot then be saved still
        // leave a retry and a Reject that know it. Where it cannot be saved,
        // nothing is written.
        let mut ahead = file.clone();
        ahead.outcome = None;
        let mut claimed = earlier.clone();
        claimed.extend(only(|v| matches!(v, Verdict::Apply)));
        claimed.sort_unstable();
        claimed.dedup();
        ahead.proposal.landed = claimed;
        if let Err(e) = files::write(&self.paths, &ahead) {
            return error(format!(
                "the proposal could not be saved, so nothing was written: {e:#}"
            ));
        }
        let mut landed = Vec::new();
        if let Err(message) = self.write_plan(by, &p, plan, Road::Apply, &mut landed) {
            // What landed is the proposal's from now on (T-1836): the next
            // press finds it already so, Undo and Reject put it back. The
            // save ahead claimed the whole press; this narrows it.
            let mut all = earlier;
            all.extend(landed);
            all.sort_unstable();
            all.dedup();
            file.outcome = None;
            file.pre.retain(|x| all.contains(&x.change));
            file.proposal.landed = all;
            if let Err(e) = files::write(&self.paths, &file) {
                self.journal.line(&format!("proposal's partial write not recorded: {e:#}"));
            }
            return error(message);
        }
        if let Err(e) = files::write_encoded(&self.paths, &file.hand, &encoded) {
            return error(format!("proposal outcome could not be saved: {e:#}"));
        }
        let resp = self
            .answer_proposal(ticket, hands, idx, paired, "applied", text, note, operation, request);
        if matches!(resp, Response::HandReceipt { .. }) {
            let outcome = format!("applied {applied} of {}", p.changes.len());
            self.feed.board_outcome(by.actor(), "apply_proposal", Some(ticket), &outcome);
        }
        resp
    }

    /// `UndoProposal` (D9): the person's undo of an Apply, once, while its
    /// hand is open. The inverse is planned as a proposal is, every change
    /// kept but those whose target moved since, which are left and named.
    pub(super) fn undo_proposal(&mut self, ticket: Ulid, hand: &str, operation: Uuid) -> Response {
        self.undo_proposal_as(&Principal::Local, None, ticket, hand, operation)
    }

    pub(super) fn undo_proposal_as(
        &mut self,
        by: &Principal,
        paired: Option<PairedHandOrigin>,
        ticket: Ulid,
        hand: &str,
        operation: Uuid,
    ) -> Response {
        let request = match &paired {
            Some(origin) => json!(["undo", origin, hand]).to_string(),
            None => json!(["undo", hand]).to_string(),
        };
        let Some(t) = self.board.ticket(ticket).filter(|t| !t.is_archived()) else {
            return error("ticket unavailable");
        };
        let hands = t.person_hands();
        if let Some(r) = person_hands::answers::replay(&hands, operation, &request) {
            return r;
        }
        let Some(idx) = hands.open_hands.iter().position(|h| h.id == hand && is_change(h)) else {
            return error("no open proposal has that id");
        };
        let h = &hands.open_hands[idx];
        match h.responses.last().map(|r| r.kind.as_str()) {
            Some("applied") => {}
            Some("undone") => return error("this proposal was already undone"),
            _ => return error("this proposal was not applied"),
        }
        // The Apply's answer is being handed to the crown right now: a
        // second response would cut into that dispatch.
        if h.status == HandStatus::Sending {
            return error("the answer is on its way to the crown ∙ undo in a moment");
        }
        // Delivery sends a hand's last response alone: an Apply's answer the
        // crown has not had yet goes with the undo's, so it hears both.
        let unheard = (h.status != HandStatus::Delivered)
            .then(|| h.responses.last().cloned())
            .flatten()
            .filter(|r| r.kind == "applied");
        let mut file = match read_body(&self.paths, hand, UNDO_ELSEWHERE) {
            Ok(f) => f,
            Err(message) => return error(message),
        };
        if file.ticket.is_some_and(|t| t != ticket) {
            return error("the proposal names another ticket");
        }
        if file.undone.is_some() {
            return error("this proposal was already undone");
        }
        let Some(applied) = file.outcome.clone().filter(|o| o.kind == "applied") else {
            return error("this proposal was not applied");
        };
        let written = applied.written.clone().unwrap_or(applied.applied.clone());
        let pre: Vec<(usize, Value)> =
            file.pre.iter().map(|p| (p.change, p.before.clone())).collect();
        self.refresh_setup();
        let world = self.proposal_world();
        let Ok(hand_id) = hand.parse() else { return error("not a proposal id") };
        let undo = proposal::undo(hand_id, &file.proposal, &written, &pre, &world);
        let plan = proposal::plan_undo(&undo, &world);
        if !plan.stands() {
            return error(
                held_words(&undo.proposal, &plan).replace("nothing applied", "nothing undone"),
            );
        }
        if undo.proposal.changes.is_empty() && !undo.lost.is_empty() {
            return error(format!("nothing to undo ∙ {}", undo.lost.join("; ")));
        }
        if !plan.verdicts.iter().any(|v| matches!(v, Verdict::Apply)) {
            return error("nothing to undo ∙ every change was edited since or is already back");
        }
        let words = proposal::undone_words(&undo, &plan, &world);
        let (text, note) = match &unheard {
            Some(r) => (format!("{}\n{words}", r.text), r.note.clone()),
            None => (words, None),
        };
        let put_back: Vec<usize> = (0..plan.verdicts.len())
            .filter(|&i| matches!(plan.verdicts[i], Verdict::Apply | Verdict::AlreadySo))
            .collect();
        let (count, total) = (put_back.len(), undo.proposal.changes.len());
        file.undone = Some(Outcome {
            kind: "undone".into(),
            at_ms: now_ms(),
            revision: hands.open_hands[idx].revision,
            applied: put_back,
            written: None,
            text: text.clone(),
        });
        let encoded = match files::encode(&file) {
            Ok(encoded) => encoded,
            Err(e) => return error(e.to_string()),
        };
        if let Err(message) = self.write_plan(by, &undo.proposal, plan, Road::Undo, &mut Vec::new())
        {
            return error(message);
        }
        if let Err(e) = files::write_encoded(&self.paths, &file.hand, &encoded) {
            return error(format!("proposal outcome could not be saved: {e:#}"));
        }
        let resp = self
            .answer_proposal(ticket, hands, idx, paired, "undone", text, note, operation, request);
        if matches!(resp, Response::HandReceipt { .. }) {
            let outcome = format!("undone {count} of {total}");
            self.feed.board_outcome(by.actor(), "undo_proposal", Some(ticket), &outcome);
        }
        resp
    }

    /// Everything that could refuse a plan's writes, asked before the first
    /// write, so a refusal writes nothing at all (S2's review fix 4).
    fn preflight(&self, p: &Proposal, plan: &Plan) -> Result<(bool, bool), String> {
        let parts = Parts::default();
        let board_moves = mesimon_core::structure::digest(&plan.board, parts)
            != mesimon_core::structure::digest(&self.board, parts);
        let machine_moves = plan.machine != self.machine_tiers.value;
        if board_moves || !plan.tickets.is_empty() {
            if self.columns_barred {
                return Err(self.barred_message("columns"));
            }
            store::check_columns_on_disk(&self.paths, &self.board, &self.columns_written)?;
        }
        if machine_moves && self.machine_tiers.barred {
            return Err(format!(
                "{} could not be read and is being preserved — nothing was changed",
                <MachineTiers as store::MachineFile>::FILE
            ));
        }
        for (i, c) in p.changes.iter().enumerate() {
            if !matches!(plan.verdicts.get(i), Some(Verdict::Apply)) {
                continue;
            }
            // Pending proposals may have been saved by an older daemon.
            if let Op::CrownDoc { scope, .. } = c.op {
                self.crown_docs.check_pre_image(scope)?;
            }
            if let Op::RemoveColumn { col: ColRef::Name(name) } = &c.op {
                if self.grace.values().any(|g| g.ticket.column == *name) {
                    return Err(format!(
                        "change {}: a ticket just deleted from {name} can still come back — \
                         wait for the undo band",
                        i + 1
                    ));
                }
            }
            if let Op::UndoTag { name, group, .. } = &c.op {
                if self.grace.values().any(|g| g.ticket.wears(*group, name)) {
                    return Err(format!(
                        "a ticket wearing {name} can still come back ∙ wait for the undo band"
                    ));
                }
            }
            if let Some(noun) = shared_vocabulary(&c.op) {
                self.team_setup_proposal(noun).map_err(|m| format!("change {}: {m}", i + 1))?;
            }
        }
        Ok((board_moves, machine_moves))
    }

    /// Write what a plan holds, each write checked: `CROWN.md` by its rev
    /// through `DocDir`, `tiers.toml`, `columns.toml` by `commit_structure`,
    /// then every ticket a rename carries or a removed tier sends back to
    /// the default (E11, E41). One `setup_change` feed line per change. The
    /// verdicts are fixed before writing, so the caller can size the complete outcome.
    fn write_plan(
        &mut self,
        by: &Principal,
        p: &Proposal,
        plan: Plan,
        road: Road,
        landed_changes: &mut Vec<usize>,
    ) -> Result<(), String> {
        let (board_moves, machine_moves) = self.preflight(p, &plan)?;
        // Which of `p`'s changes each step writes, so a stop partway names
        // the changes that landed (T-1836).
        let applying: Vec<usize> = (0..p.changes.len())
            .filter(|&i| matches!(plan.verdicts.get(i), Some(Verdict::Apply)))
            .collect();
        let doc_of = |i: usize| match p.changes[i].op {
            Op::CrownDoc { scope, .. } => Some(scope),
            _ => None,
        };
        let on_machine = |i: usize| {
            matches!(
                &p.changes[i].op,
                Op::NewTier { scope: TierScope::Machine, .. }
                    | Op::TierField { scope: TierScope::Machine, .. }
                    | Op::RemoveTier { scope: TierScope::Machine, .. }
                    | Op::DefaultTier { scope: TierScope::Machine, .. }
            )
        };
        let world = self.proposal_world();
        let renames: Vec<(String, String)> = p
            .changes
            .iter()
            .enumerate()
            .filter(|(i, _)| matches!(plan.verdicts.get(*i), Some(Verdict::Apply)))
            .filter_map(|(_, c)| match &c.op {
                Op::RenameColumn { col: ColRef::Name(from), to } => {
                    Some((from.clone(), to.clone()))
                }
                _ => None,
            })
            .collect();
        let rows: Vec<String> = (0..p.changes.len())
            .filter(|&i| matches!(plan.verdicts.get(i), Some(Verdict::Apply)))
            .filter(|&i| !matches!(p.changes[i].op, Op::CrownDoc { .. }))
            .map(|i| {
                let r = proposal::row(p, i, &world);
                format!("change {}: {} › {}: {} → {}", i + 1, r.section, r.label, r.before, r.after)
            })
            .collect();
        let docs_before: Vec<(CrownScope, String, u64)> = plan
            .docs
            .iter()
            .map(|d| {
                let raw = self.crown_docs.raw(d.scope);
                (d.scope, stamp_of(raw.map(|r| r.0)), raw.map_or(0, |r| r.1))
            })
            .collect();
        let Plan { board: next, machine, docs, tickets, .. } = plan;

        // 1. `CROWN.md`, each by its rev, through `DocDir`.
        let mut landed: Vec<&str> = Vec::new();
        for (d, (scope, before, bytes)) in docs.into_iter().zip(docs_before) {
            let (resp, r) = match d.expected {
                expected if d.verbatim => {
                    self.crown_docs.restore(&self.paths, d.scope, d.text, expected)
                }
                Some(rev) => self.crown_docs.write(&self.paths, d.scope, d.text, Some(rev)),
                None => self.crown_docs.create(&self.paths, d.scope, d.text),
            };
            if r.rules_changed {
                self.crown_rules.forget(None);
            }
            if r.snapshot_changed || matches!(resp, Response::CrownDocWritten { .. }) {
                self.broadcast();
            }
            match resp {
                Response::Err { message } => return Err(self.stopped(by, road, &landed, &message)),
                _ => {
                    let raw = self.crown_docs.raw(scope);
                    let (after, size) = (stamp_of(raw.map(|r| r.0)), raw.map_or(0, |r| r.1));
                    self.feed.board_detail(
                        by.actor(),
                        "setup_change",
                        "ok",
                        &format!(
                            "{} crown instructions: rev {before} ({bytes} bytes) → rev {after} \
                             ({size} bytes)",
                            scope.word()
                        ),
                    );
                    landed.push(match scope {
                        CrownScope::Global => "global CROWN.md",
                        CrownScope::Board => "board CROWN.md",
                    });
                    landed_changes.extend(applying.iter().filter(|&&i| doc_of(i) == Some(scope)));
                }
            }
        }
        // 2. The machine's tiers.
        if machine_moves {
            if let Err(message) = self.machine_tiers.save(machine) {
                return Err(self.stopped(by, road, &landed, &message));
            }
            self.broadcast();
            landed.push("tiers.toml");
            landed_changes.extend(applying.iter().filter(|&&i| on_machine(i)));
        }
        // 3. The board's columns, its tiers and its settings, by the checked
        // road a laid structure takes.
        let moved: Vec<(Ulid, String, Option<String>)> = tickets
            .iter()
            .filter_map(|id| next.ticket(*id).map(|t| (*id, t.column.clone(), t.tier.clone())))
            .collect();
        if board_moves {
            if let Response::Err { message } = self.commit_structure(next) {
                return Err(self.stopped(by, road, &landed, &message));
            }
            landed.push("columns.toml");
            landed_changes
                .extend(applying.iter().filter(|&&i| doc_of(i).is_none() && !on_machine(i)));
            for (from, to) in &renames {
                self.moves.rename_column(from, to);
                for g in self.grace.values_mut() {
                    if g.ticket.column == *from {
                        g.ticket.column = to.clone();
                    }
                }
            }
        }
        // 4. Every ticket a rename carries and a removed tier sends back to
        // the default, each save read (E11, E41).
        let mut cleared = false;
        for (id, column, tier) in moved {
            let column_moved = self.board.ticket(id).is_some_and(|t| t.column != column);
            let tier_cleared =
                tier.is_none() && self.board.ticket(id).is_some_and(|t| t.tier.is_some());
            if let Err(message) = self.save_ticket_change(id, |t| {
                t.column = column;
                t.tier = tier;
            }) {
                return Err(self.stopped(by, road, &landed, &message));
            }
            if column_moved {
                self.hand_moved(id, "a proposal's column rename");
            }
            if tier_cleared {
                for s in self.board.sessions.iter_mut().filter(|s| s.ticket == id) {
                    s.tier_owed = false;
                }
                cleared = true;
            }
        }
        if cleared {
            self.persist_sessions();
        }
        for row in &rows {
            self.feed.board_detail(by.actor(), "setup_change", "ok", row);
        }
        Ok(())
    }

    /// A write that failed partway (E20): what landed is said, the hand
    /// stays open, and the same press again finds the landed changes
    /// already so.
    fn stopped(&mut self, by: &Principal, road: Road, landed: &[&str], message: &str) -> String {
        let (verb, again) = match road {
            Road::Apply => ("apply_proposal", "Approve again"),
            Road::Undo => ("undo_proposal", "u again"),
        };
        self.feed.board_outcome(by.actor(), verb, None, "stopped");
        let done = if landed.is_empty() {
            "nothing was written".to_string()
        } else {
            format!("{} written", landed.join(", "))
        };
        format!("{message} ∙ {done}; {again} finishes what is left")
    }

    /// The crown came off its ticket (D10, E24): only untouched proposals
    /// are withdrawn. The person can still Reject a partial write.
    /// Runs while `board.crown` still names the ticket leaving.
    pub(super) fn withdraw_crown_proposals(&mut self) {
        let Some(crown) = self.board.crown else { return };
        let Some(t) = self.board.ticket(crown) else { return };
        let mut hands = t.person_hands();
        let now = now_ms();
        let mut withdrawn = Vec::new();
        while let Some(idx) =
            hands.open_hands.iter().position(|h| live(h) && self.check_proposal_release(h).is_ok())
        {
            let h = &mut hands.open_hands[idx];
            h.details.withdrawal_reason = "crown taken off".into();
            h.details.status = HandStatus::Withdrawn;
            h.details.revision += 1;
            withdrawn.push((h.id.clone(), h.revision));
            hands.close(idx, "automation".into(), now);
        }
        if withdrawn.is_empty() {
            return;
        }
        if let Err(e) = self.save_person_hands(crown, hands) {
            self.journal.line(&format!("proposals not withdrawn: {e}"));
            return;
        }
        for (id, revision) in withdrawn {
            if let Ok(mut f) = files::read(&self.paths, &id) {
                f.outcome = Some(Outcome {
                    kind: "withdrawn".into(),
                    at_ms: now,
                    revision,
                    applied: Vec::new(),
                    written: None,
                    text: "crown taken off".into(),
                });
                let _ = files::write(&self.paths, &f);
            }
            self.feed.board_outcome(
                "automation",
                "withdraw_proposal",
                Some(crown),
                "crown taken off",
            );
        }
    }

    /// The crown's provider word, as the sheet names it ("claude's rules").
    pub(super) fn proposer_word(&self, h: &OpenHand) -> &'static str {
        match self.board.sessions.iter().find(|s| person_hand::is_author(&h.by, s.id)) {
            Some(s) => match s.kind {
                SessionKind::Codex => "codex",
                SessionKind::Agy => "agy",
                SessionKind::Claude | SessionKind::Bash => "claude",
            },
            None => "the crown",
        }
    }
}

/// A `CROWN.md` change's diff as the sheet's line carries it and the diff
/// pages read it (T-1836): one line of context, no hunk heads, no line
/// numbers, every text scrubbed.
fn line_diff(p: &Proposal, i: usize, w: &World<'_>) -> Vec<mesimon_core::mesophon::SheetDiffRow> {
    proposal::doc_diff(p, i, w, 4096, 1)
        .into_iter()
        .filter(|r| r.mark != proposal::Mark::Hunk)
        .map(|r| mesimon_core::mesophon::SheetDiffRow {
            mark: r.mark.glyph().to_string(),
            line: None,
            text: mesimon_core::text::scrub_text(&r.text),
        })
        .collect()
}

impl Daemon {
    /// Whether any live local proposal on `ticket` has a not-already-so
    /// change targeting `scope`'s `CROWN.md` (T-1573 S5, T-1755).
    pub(super) fn crown_doc_proposed(&self, ticket: Ulid, scope: CrownScope) -> bool {
        if !self.board.is_crowned(ticket) || !self.holds_hand_ticket(ticket) {
            return false;
        }
        let Some(t) = self.board.ticket(ticket).filter(|t| !t.is_archived()) else {
            return false;
        };
        let w = self.proposal_world();
        for h in t.open_hands.iter().filter(|h| live(h)) {
            let Ok((_, _, file)) = self.open_proposal(ticket, &h.id, None, ProposalAccess::Review)
            else {
                continue;
            };
            let p = &file.proposal;
            for i in 0..p.changes.len() {
                if matches!(proposal::status(p, i, &w), proposal::Status::AlreadySo) {
                    continue;
                }
                if matches!(p.changes[i].op, Op::CrownDoc { scope: s, .. } if s == scope) {
                    return true;
                }
            }
        }
        false
    }

    /// Read one 48 KiB-bounded page of a `CROWN.md` diff on an open setup
    /// proposal, bound to `(revision, digest, doc_rev)` (T-1755).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn proposal_diff_page(
        &mut self,
        ticket: Ulid,
        hand: &str,
        revision: u64,
        digest: &str,
        doc_rev: &str,
        key: &str,
        offset: usize,
    ) -> Result<mesimon_core::mesophon::Reply, String> {
        use mesimon_core::mesophon::Reply;
        self.refresh_setup();
        let (_, _, file) =
            self.open_proposal(ticket, hand, Some(revision), ProposalAccess::Review)?;
        let p = &file.proposal;
        if p.digest() != digest {
            return Err(CHANGED.into());
        }
        let keys = p.keys();
        let Some(i) = keys.iter().position(|k| k == key) else {
            return Err(format!("no change {key} in this proposal"));
        };
        let Op::CrownDoc { scope, .. } = p.changes[i].op else {
            return Err("that change is not a CROWN.md diff".into());
        };
        let w = self.proposal_world();
        if stamp_of(w.doc(scope).rev) != doc_rev {
            return Err(CHANGED.into());
        }
        let all = line_diff(p, i, &w);
        let total = all.len();
        if offset > total || (offset == total && total > 0) {
            return Err("invalid diff page offset".into());
        }
        let mut rows = Vec::new();
        let mut used = 256usize;
        for row in all.into_iter().skip(offset) {
            let size = serde_json::to_string(&row).map_or(usize::MAX, |s| s.len() + 1);
            if !rows.is_empty() && used.saturating_add(size) > 40 * 1024 {
                break;
            }
            used = used.saturating_add(size);
            rows.push(row);
        }
        Ok(Reply::ProposalDiff {
            ticket: ticket.to_string(),
            hand: hand.to_string(),
            revision,
            digest: digest.to_string(),
            doc_rev: doc_rev.to_string(),
            key: key.to_string(),
            offset,
            total,
            rows,
        })
    }

    /// A proposal as the owner's phone reads it (T-1573 S4, T-1755, T-1836):
    /// its lines in the Settings dialog's words, the grey sentences, why
    /// Approve is off if it is, and the review stamp, read against the board
    /// and documents now. `groups` repeats the lines for a page from before
    /// T-1836, with nothing in them to skip, read or confirm.
    pub(super) fn proposal_sheet_for(
        &mut self,
        by: &Principal,
        ticket: Ulid,
        hand: &str,
    ) -> Result<(u64, mesimon_core::mesophon::ProposalSheet), String> {
        use mesimon_core::mesophon::{
            ProposalCounts, ProposalSheet, SheetGroup, SheetLine, SheetRow,
        };
        use mesimon_core::text::scrub_text;
        self.refresh_setup();
        let (hands, idx, file) = self.open_proposal(ticket, hand, None, ProposalAccess::Review)?;
        let h = &hands.open_hands[idx];
        let revision = h.revision;
        let who = self.proposer_word(h);
        let shared = self.team_setup_proposal("columns").unwrap_or(false);
        let p = &file.proposal;
        let digest = p.digest();
        let w = self.proposal_world();
        let keep = proposal::kept(p);
        let plan = proposal::plan(p, &keep, &w);
        let notes = proposal::notes(p, &w, shared);
        let mut blocked = proposal::blocked(p, &plan, &w, who);
        let review_stamp = proposal::shown_stamp(revision, p, &plan, &w, shared);
        let mut counts = ProposalCounts::default();
        for v in &plan.verdicts {
            match v {
                Verdict::Apply | Verdict::AlreadySo => counts.applied += 1,
                Verdict::Refused(_) => counts.refused += 1,
                _ => counts.held += 1,
            }
        }

        let mut proposed_docs: Vec<String> = Vec::new();
        for i in 0..p.changes.len() {
            if matches!(proposal::status(p, i, &w), proposal::Status::AlreadySo) {
                continue;
            }
            if let Op::CrownDoc { scope, .. } = p.changes[i].op {
                let id = scope.control_id().to_string();
                if !proposed_docs.contains(&id) {
                    proposed_docs.push(id);
                }
            }
        }

        let mut lines: Vec<SheetLine> = Vec::new();
        let mut groups: Vec<SheetGroup> = Vec::new();
        for l in proposal::lines(p, &w, &plan.board, who, shared) {
            let (state, changed) = match &l.state {
                proposal::LineState::Open => (String::new(), false),
                proposal::LineState::AlreadySo => ("already so".to_string(), false),
                proposal::LineState::Changed(now) => {
                    (format!("changed since {who} asked: {now}"), true)
                }
            };
            let diff = match l.doc {
                Some(_) => line_diff(p, l.change, &w),
                None => Vec::new(),
            };
            let line = SheetLine {
                what: scrub_text(&l.what),
                before: scrub_text(&l.before),
                after: scrub_text(&l.after),
                head: l.head,
                indent: l.indent,
                state: scrub_text(&state),
                changed,
                key: if l.doc.is_some() { p.key(l.change) } else { String::new() },
                doc_rev: l.doc.map(|scope| stamp_of(w.doc(scope).rev)),
                diff_total: diff.len(),
                diff,
            };
            // The page before T-1836: a group per line that stands alone,
            // the indented lines its rows.
            let row = SheetRow {
                key: p.key(l.change),
                label: line.what.clone(),
                before: line.before.clone(),
                after: line.after.clone(),
                status: line.state.clone(),
                tick: "kept".into(),
                ..SheetRow::default()
            };
            if l.indent && !groups.is_empty() {
                groups.last_mut().expect("a group").rows.push(row);
            } else {
                let head = match (line.before.is_empty(), line.after.is_empty()) {
                    (_, true) => line.what.clone(),
                    (true, false) => format!("{}  {}", line.what, line.after),
                    (false, false) => format!("{}  {} → {}", line.what, line.before, line.after),
                };
                // A `CROWN.md` line's diff and what pages it, so an older
                // page shows what Approve writes too.
                groups.push(SheetGroup {
                    index: groups.len(),
                    head,
                    rows: if l.head && line.after.is_empty() { Vec::new() } else { vec![row] },
                    diff: line.diff.clone(),
                    doc: l.doc.map(|scope| scope.control_id().to_string()),
                    doc_rev: line.doc_rev.clone(),
                    diff_total: line.diff_total,
                    tick: "kept".into(),
                    ..SheetGroup::default()
                });
            }
            lines.push(line);
        }

        let mut read_only_reason: Option<String> = None;
        if let Some(reason) = self.team_viewer_refusal() {
            read_only_reason = Some(reason);
        } else if matches!(by, Principal::Paired { .. }) && !self.holds_hand_ticket(ticket) {
            read_only_reason = Some(ELSEWHERE.into());
        } else if let Err(message) = decision_blocked(h) {
            read_only_reason = Some(message.into());
        } else if !self.board.is_crowned(ticket) {
            if p.landed.is_empty() {
                read_only_reason =
                    Some("this ticket no longer wears the crown: nothing applied".into());
            } else {
                blocked = Some(UNCROWNED_PARTIAL.into());
            }
        } else if let Some(noun) = p.changes.iter().find_map(|c| shared_vocabulary(&c.op)) {
            if let Err(reason) = self.team_setup_proposal(noun) {
                read_only_reason = Some(reason);
            }
        }
        let can_decide = read_only_reason.is_none();

        Ok((
            revision,
            ProposalSheet {
                reason: scrub_text(&p.reason),
                why: scrub_text(&p.why),
                count: p.changes.len(),
                groups,
                diff_truncated: false,
                digest,
                skipped: Vec::new(),
                keep: p.keys(),
                review_stamp,
                can_decide,
                can_clarify: self.paired_hand_actions(ticket, h).contains(&"clarify"),
                read_only_reason: read_only_reason.map(|r| scrub_text(&r)),
                counts: Some(counts),
                arms: false,
                impacts: Vec::new(),
                proposed_docs,
                lines,
                notes: notes.iter().map(|n| scrub_text(n)).collect(),
                blocked: blocked.map(|b| scrub_text(&b)),
            },
        ))
    }
}

#[cfg(test)]
#[path = "proposals_tests.rs"]
mod tests;
