//! A crown's proposed setup change (T-1573, slice S2): the daemon's half.
//!
//! The crown's `propose_change` opens a hand of kind `change` on its own
//! ticket and writes the proposal's body to `.mesimon/board/proposals/<hand
//! id>.json` (`store::proposals`); nothing of the board moves. The person
//! skips, applies or rejects it at this machine (`Action::ApplySetup`): an
//! Apply reads every target afresh, lays the kept changes on a clone with
//! `proposal::plan` (the functions a person's own edits call) and writes
//! what stands, each write checked, before the crown is told what was
//! applied, skipped and held through the hand's ordinary answer road.

use super::person_hands::answers::{error, revise};
use super::*;
use crate::store::proposals::{self as files, Outcome, PreImage, ProposalFile};
use mesimon_core::command::{AgentCrownDocView, CrownScope};
use mesimon_core::person_hand::{
    self as person_hand, is_change, AskSpec, AskState, HandOperation, HandReceipt, HandResponse,
    OpenHand, PairedHandOrigin, PersonHands,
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
pub(super) const ELSEWHERE: &str = "this proposal is on another computer: apply it there";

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

/// A proposal that moved between the screen's draw and the press (E23).
pub(super) const CHANGED: &str = "this proposal changed since it was shown ∙ look again";

/// Whether `h` is a proposal still waiting on the person or the crown: not
/// yet applied, rejected or withdrawn.
pub(in crate::server) fn live(h: &OpenHand) -> bool {
    is_change(h)
        && !h
            .responses
            .last()
            .is_some_and(|r| matches!(r.kind.as_str(), "applied" | "rejected" | "undone"))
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

/// The proposal's body, or `elsewhere` where this computer holds none: the
/// hand came from another of the person's computers.
fn read_body(paths: &Paths, hand: &str, elsewhere: &str) -> Result<ProposalFile, String> {
    files::read(paths, hand).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => elsewhere.to_string(),
        _ => format!("the proposal could not be read: {e}"),
    })
}

/// A question back on its way quotes the proposal, skips included, as it
/// stands: nothing of it moves until the crown has it.
fn question_on_its_way(h: &OpenHand) -> Result<(), &'static str> {
    match h.status.as_str() {
        "queued" | "sending" => Err("a question about this proposal is on its way to the crown"),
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

    /// Both `CROWN.md` files, `tiers.toml`, and `columns.toml` read afresh,
    /// whatever their stamps say: a proposal and an Apply check against disk now.
    fn refresh_setup(&mut self) -> std::result::Result<(), String> {
        let docs = self.crown_docs.refresh_all(&self.paths);
        if docs.rules_changed {
            self.crown_rules.forget(None);
        }
        let tiers = self.machine_tiers.reload_now();
        let mut cols_changed = false;
        let mut cols_err = None;
        if !self.columns_barred {
            match store::refresh_columns_from_disk(
                &self.paths,
                &mut self.board,
                &mut self.columns_written,
            ) {
                Ok(changed) => cols_changed = changed,
                Err(e) => cols_err = Some(e),
            }
        }
        if docs.snapshot_changed || tiers || cols_changed {
            self.broadcast();
        }
        match cols_err {
            Some(e) => Err(e),
            None => Ok(()),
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
        let _ = self.refresh_setup();
        match seen {
            None => return error("seen is required: list_board's setup"),
            Some(s) if s != self.setup_stamp() => {
                return error(
                    "the board's setup changed since it was read; read list_board again for setup",
                )
            }
            Some(_) => {}
        }
        let world = self.proposal_world();
        let built = match proposal::build(Input { reason, why, changes }, &world, &mut || {
            Ulid::new().to_string()
        }) {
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
        let by_name = by.note_author();
        let now = now_ms();
        let mine =
            |h: &OpenHand| live(h) && h.by == by_name && h.conversation == recipient.conversation;
        // A proposal waiting on the crown after the person's question back
        // goes back to the person when renewed: it counts as open again
        // (`PersonHands::full`).
        // The body the hand carries now, kept to restore if the hand's save
        // fails; `None` for a hand this call opens.
        let mut previous: Option<ProposalFile> = None;
        let (idx, status, new) = if let Some(id) = id {
            let Some(idx) = hands.open_hands.iter().position(|h| h.id == id) else {
                return error("no open proposal has that id");
            };
            if !mine(&hands.open_hands[idx]) {
                return error("that hand is not this session's open proposal");
            }
            // A question back on its way, or an answer, is not overwritten.
            if !matches!(
                hands.open_hands[idx].status.as_str(),
                "open" | "waiting" | "stale" | "unsafe_input"
            ) {
                return error("this revision already has a response");
            }
            let old = match read_body(&self.paths, &id, ELSEWHERE) {
                Ok(f) => f,
                Err(message) => return error(message),
            };
            let waiting = hands.open_hands[idx].waiting();
            if same_proposal(&old.proposal, &body) && !waiting {
                (idx, "already_open", old.new)
            } else {
                if waiting && hands.full() {
                    return error("nine hands are open");
                }
                let new = if same_proposal(&old.proposal, &body) {
                    // The same changes: the stored body stays, its minted
                    // tier ids and the person's skips with it.
                    body = old.proposal.clone();
                    Vec::new()
                } else {
                    proposal::renew(&old.proposal, &mut body)
                };
                let idx = revise(&mut hands, idx, now);
                previous = Some(old);
                (idx, "renewed", new)
            }
        } else {
            let open: Vec<usize> =
                (0..hands.open_hands.len()).filter(|&i| mine(&hands.open_hands[i])).collect();
            let same = open.iter().copied().find_map(|i| {
                files::read(&self.paths, &hands.open_hands[i].id)
                    .ok()
                    .filter(|f| same_proposal(&f.proposal, &body))
                    .map(|f| (i, f))
            });
            match same {
                // Waiting on the crown after a question back: the same
                // proposal again hands it back to the person (E31).
                Some((i, old)) if hands.open_hands[i].waiting() => {
                    if hands.full() {
                        return error("nine hands are open");
                    }
                    body = old.proposal.clone();
                    let i = hands.renew(i, now);
                    previous = Some(old);
                    (i, "renewed", Vec::new())
                }
                Some((i, old)) => {
                    body = old.proposal;
                    (i, "already_open", Vec::new())
                }
                None => {
                    if open.len() >= MAX_OPEN_PROPOSALS {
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
                }
            }
        };
        if status != "already_open" && self.ticket_stranded(ticket) {
            return error(crate::server::teamglue::STRANDED);
        }
        let hand = &mut hands.open_hands[idx];
        if status != "already_open" {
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
            hand.details.status = "open".into();
            let file = ProposalFile {
                ticket: Some(ticket),
                hand: hand.id.clone(),
                revision: hand.revision,
                proposal: body.clone(),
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
        let revoked = h
            .operations
            .iter()
            .filter(|o| o.receipt.status == "not_sent" && o.receipt.revision >= file.revision)
            .count() as u64;
        if file.revision.checked_add(clarifies).and_then(|r| r.checked_add(revoked))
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

    /// `SetProposalSkips`: the person's skips, kept with the proposal.
    pub(super) fn set_proposal_skips(
        &mut self,
        ticket: Ulid,
        hand: &str,
        revision: u64,
        skipped: Vec<String>,
    ) -> Response {
        self.set_proposal_skips_checked(&Principal::Local, ticket, hand, revision, None, None, skipped)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn set_proposal_skips_checked(
        &mut self,
        by: &Principal,
        ticket: Ulid,
        hand: &str,
        revision: u64,
        expected_digest: Option<&str>,
        expected_skipped: Option<&[String]>,
        skipped: Vec<String>,
    ) -> Response {
        let (hands, idx, mut file) =
            match self.open_proposal(ticket, hand, Some(revision), ProposalAccess::Review) {
                Ok(x) => x,
                Err(message) => return error(message),
            };
        if let Err(message) = question_on_its_way(&hands.open_hands[idx]) {
            return error(message);
        }
        if expected_digest.is_some_and(|d| file.proposal.digest() != d) {
            return error(CHANGED);
        }
        if expected_skipped.is_some_and(|s| file.proposal.skipped != s) {
            return error(CHANGED);
        }
        let keys = file.proposal.keys();
        if let Some(k) = skipped.iter().find(|k| !keys.contains(k)) {
            return error(format!("no change {k} in this proposal"));
        }
        let mut next: Vec<String> = Vec::new();
        for k in skipped {
            if !next.contains(&k) {
                next.push(k);
            }
        }
        if next == file.proposal.skipped {
            return Response::Ok;
        }
        file.proposal.skipped = next;
        if let Err(e) = files::write(&self.paths, &file) {
            return error(format!("the proposal could not be saved: {e:#}"));
        }
        if !matches!(by, Principal::Local) {
            self.feed.board(by.actor(), "set_proposal_skips", Some(ticket));
        }
        self.broadcast();
        Response::Ok
    }

    /// Toggle one group or row's skip state on the holder using the shared
    /// parent-aware toggle rule (T-1755).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn toggle_proposal_skip_as(
        &mut self,
        by: &Principal,
        ticket: Ulid,
        hand: &str,
        revision: u64,
        digest: &str,
        expected_skipped: &[String],
        target: &mesimon_core::mesophon::ProposalSkipTarget,
        skip: bool,
    ) -> Response {
        let _ = self.refresh_setup();
        let (hands, idx, file) =
            match self.open_proposal(ticket, hand, Some(revision), ProposalAccess::Review) {
                Ok(x) => x,
                Err(message) => return error(message),
            };
        if let Err(message) = question_on_its_way(&hands.open_hands[idx]) {
            return error(message);
        }
        let p = &file.proposal;
        if p.digest() != digest || p.skipped != expected_skipped {
            return error(CHANGED);
        }
        let groups = proposal::groups(p);
        let reach: Vec<usize> = match target {
            mesimon_core::mesophon::ProposalSkipTarget::Group { group } => {
                let Some(g) = groups.get(*group) else {
                    return error("no such group in this proposal");
                };
                g.changes.clone()
            }
            mesimon_core::mesophon::ProposalSkipTarget::Row { key } => {
                let keys = p.keys();
                let Some(i) = keys.iter().position(|k| k == key) else {
                    return error(format!("no change {key} in this proposal"));
                };
                vec![i]
            }
        };
        let w = self.proposal_world();
        let pending = vec![false; p.changes.len()];
        let keep = proposal::keep_flags(p, &w, &pending);
        let plan = proposal::plan(p, &keep, &w);
        let Some(next_skipped) =
            proposal::toggle_skips(p, &plan, &w, &pending, &reach, Some(skip))
        else {
            return error("that change cannot be toggled as it stands");
        };
        self.set_proposal_skips_checked(
            by,
            ticket,
            hand,
            revision,
            Some(digest),
            Some(expected_skipped),
            next_skipped,
        )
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
        let status = if dest.is_some() { "queued" } else { "asker_unavailable" };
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
        h.details.status = status.into();
        let receipt = HandReceipt {
            id: h.id.clone(),
            revision: h.revision,
            status: status.into(),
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
            Some(n)
                if n.len() <= 512
                    && !n.contains('\n')
                    && !n.chars().any(char::is_control)
                    && !n.contains(['\u{2028}', '\u{2029}'])
                    && mesimon_core::text::scrub_text(n) == n =>
            {
                Ok(Some(n.to_string()))
            }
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
        self.reject_proposal_as(&Principal::Local, None, ticket, hand, revision, None, note, operation)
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
            Some(origin) => json!(["reject", origin, hand, revision, expected_digest, note]).to_string(),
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
        if let Err(message) = question_on_its_way(&hands.open_hands[idx]) {
            return error(message);
        }
        if expected_digest.is_some_and(|d| file.proposal.digest() != d) {
            return error(CHANGED);
        }
        file.outcome = Some(Outcome {
            kind: "rejected".into(),
            at_ms: now_ms(),
            revision,
            applied: Vec::new(),
            written: None,
            text: proposal::REJECTED.into(),
        });
        if let Err(e) = files::write(&self.paths, &file) {
            return error(format!("the proposal could not be saved: {e:#}"));
        }
        let resp = self.answer_proposal(
            ticket,
            hands,
            idx,
            paired,
            "rejected",
            proposal::REJECTED.into(),
            note,
            operation,
            request,
        );
        if matches!(resp, Response::HandReceipt { .. }) {
            self.feed.board_outcome(by.actor(), "reject_proposal", Some(ticket), "rejected");
        }
        resp
    }

    /// `ApplyProposal`: the person's Apply, on the writer in one message.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn apply_proposal(
        &mut self,
        ticket: Ulid,
        hand: &str,
        revision: u64,
        digest: &str,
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
            None,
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
        if let Err(message) = question_on_its_way(&hands.open_hands[idx]) {
            return error(message);
        }
        if !self.board.is_crowned(ticket) {
            return error("this ticket no longer wears the crown: nothing applied");
        }
        let p = file.proposal.clone();
        if p.digest() != digest {
            return error(CHANGED);
        }
        let keys = p.keys();
        if let Some(k) = keep.iter().find(|k| !keys.contains(k)) {
            return error(format!("no change {k} in this proposal"));
        }
        if keep.iter().any(|k| p.skipped.contains(k)) {
            return error(CHANGED);
        }
        if keep.is_empty() {
            return error("no change is kept: reject the proposal instead");
        }
        let kept: Vec<bool> = keys.iter().map(|k| keep.contains(k)).collect();
        let cols_err = self.refresh_setup().err();
        let shared = self.team_setup_proposal("columns").unwrap_or(false);
        let world = self.proposal_world();
        if let Some(want_stamp) = expected_review_stamp {
            let pending = vec![false; p.changes.len()];
            let sheet_keep = proposal::keep_flags(&p, &world, &pending);
            let sheet_plan = proposal::plan(&p, &sheet_keep, &world);
            let lands: Vec<bool> =
                (0..p.changes.len()).map(|i| proposal::verdict_lands(&sheet_plan, i)).collect();
            let impacts: Vec<mesimon_core::mesophon::ProposalImpact> =
                proposal::plan_impacts(&p, &lands, &world, shared)
                    .into_iter()
                    .map(|(word, detail)| mesimon_core::mesophon::ProposalImpact {
                        word: word.to_string(),
                        detail: mesimon_core::text::scrub_text(&detail),
                    })
                    .collect();
            let actual_stamp =
                compute_review_stamp(revision, digest, &p, &sheet_plan, &world, &impacts);
            if actual_stamp != want_stamp || kept != sheet_keep {
                return error(CHANGED);
            }
        }
        let mut plan = proposal::plan(&p, &kept, &world);
        if !plan.stands() {
            return error(held_words(&p, &plan));
        }
        let Ok(hand_id) = hand.parse() else { return error("not a proposal id") };
        plan.mark_new_tags(&p, hand_id);
        let applying =
            |i: usize| matches!(plan.verdicts.get(i), Some(Verdict::Apply | Verdict::AlreadySo));
        let pre: Vec<PreImage> = (0..p.changes.len())
            .filter(|&i| applying(i))
            .map(|i| PreImage { change: i, before: proposal::pre_image(&p, i, &world) })
            .collect();
        let text = proposal::outcome(&p, &plan);
        let only = |want: fn(&Verdict) -> bool| -> Vec<usize> {
            (0..p.changes.len()).filter(|&i| plan.verdicts.get(i).is_some_and(want)).collect()
        };
        // A prior Apply may have committed the registry before a later write failed.
        // Its retry still owns that addition, while a person's identical tag stays theirs.
        let mut written = only(|v| matches!(v, Verdict::Apply));
        for i in only(|v| matches!(v, Verdict::AlreadySo)) {
            if let Op::NewTag { group, name } = &p.changes[i].op {
                if self.board.tag_def(*group, name).and_then(|t| t.proposal) == Some(hand_id) {
                    written.push(i);
                }
            }
        }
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
        if let Err(message) = self.write_plan(by, &p, plan, Road::Apply, cols_err.as_deref()) {
            return error(message);
        }
        if let Err(e) = files::write_encoded(&self.paths, &file.hand, &encoded) {
            return error(format!("proposal outcome could not be saved: {e:#}"));
        }
        let resp = self.answer_proposal(
            ticket,
            hands,
            idx,
            paired,
            "applied",
            text,
            note,
            operation,
            request,
        );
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
        if h.status == "sending" {
            return error("the answer is on its way to the crown ∙ undo in a moment");
        }
        // Delivery sends a hand's last response alone: an Apply's answer the
        // crown has not had yet goes with the undo's, so it hears both.
        let unheard = (h.status != "delivered")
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
        let cols_err = self.refresh_setup().err();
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
        if let Err(message) =
            self.write_plan(by, &undo.proposal, plan, Road::Undo, cols_err.as_deref())
        {
            return error(message);
        }
        if let Err(e) = files::write_encoded(&self.paths, &file.hand, &encoded) {
            return error(format!("proposal outcome could not be saved: {e:#}"));
        }
        let resp = self.answer_proposal(
            ticket,
            hands,
            idx,
            paired,
            "undone",
            text,
            note,
            operation,
            request,
        );
        if matches!(resp, Response::HandReceipt { .. }) {
            let outcome = format!("undone {count} of {total}");
            self.feed.board_outcome(by.actor(), "undo_proposal", Some(ticket), &outcome);
        }
        resp
    }

    /// Everything that could refuse a plan's writes, asked before the first
    /// write, so a refusal writes nothing at all (S2's review fix 4).
    fn preflight(
        &self,
        p: &Proposal,
        plan: &Plan,
        columns_err: Option<&str>,
    ) -> Result<(bool, bool), String> {
        let parts = Parts::default();
        let board_moves = mesimon_core::structure::digest(&plan.board, parts)
            != mesimon_core::structure::digest(&self.board, parts);
        let machine_moves = plan.machine != self.machine_tiers.value;
        if board_moves || !plan.tickets.is_empty() {
            if let Some(err) = columns_err {
                return Err(format!(
                    "columns.toml could not be read and is being preserved — {err}"
                ));
            }
            if self.columns_barred {
                return Err(self.barred_message("columns"));
            }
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
        columns_err: Option<&str>,
    ) -> Result<(), String> {
        let (board_moves, machine_moves) = self.preflight(p, &plan, columns_err)?;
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
            Road::Apply => ("apply_proposal", "Apply again"),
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

    /// The crown came off its ticket (D10, E24): every proposal it holds
    /// open is withdrawn, so none is applied for a crown no longer worn.
    /// Runs while `board.crown` still names the ticket leaving.
    pub(super) fn withdraw_crown_proposals(&mut self) {
        let Some(crown) = self.board.crown else { return };
        let Some(t) = self.board.ticket(crown) else { return };
        let mut hands = t.person_hands();
        let now = now_ms();
        let mut withdrawn = Vec::new();
        while let Some(idx) = hands.open_hands.iter().position(live) {
            let h = &mut hands.open_hands[idx];
            h.details.withdrawal_reason = "crown taken off".into();
            h.details.status = "withdrawn".into();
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

    /// The words a crown receives for one response on its hand: for a
    /// question back about a proposal, the proposal quoted from its file
    /// (`proposal::quote`), the person's skips included (E47).
    pub(super) fn hand_answer_words(&self, h: &OpenHand, r: &HandResponse) -> String {
        if is_change(h) && r.kind == "clarify" {
            if let Ok(f) = files::read(&self.paths, &h.id) {
                let quoted = proposal::quote(&f.proposal, &h.id, r.revision);
                return person_hand::compose_change(r, &quoted);
            }
        }
        person_hand::compose_answer(h, r)
    }
}

/// The words a phone draws for one change's standing (T-1573 S4).
fn status_word(s: proposal::Status) -> String {
    match s {
        proposal::Status::Open => String::new(),
        proposal::Status::AlreadySo => "already so".into(),
        proposal::Status::Held(why) => format!("held: {why}"),
        proposal::Status::Unfinished => "unfinished".into(),
    }
}

fn scope_word(scope: TierScope) -> &'static str {
    match scope {
        TierScope::Board => "this board",
        TierScope::Machine => "every board",
    }
}

fn words(impact: &[proposal::Impact]) -> Vec<String> {
    impact.iter().map(|i| i.word().to_string()).collect()
}

/// A group's head as the phone's sheet reads it (P2): what the group
/// changes, never the crown's words for it.
fn group_head(p: &Proposal, first: usize, w: &World<'_>) -> String {
    let Some(c) = p.changes.get(first) else { return String::new() };
    match &c.op {
        Op::CrownDoc { scope, text } => {
            let name = match scope {
                CrownScope::Board => "Board CROWN.md",
                CrownScope::Global => "Global CROWN.md",
            };
            let (added, gone) = proposal::diff_counts(w.doc(*scope).text, text);
            format!("{name} ∙ +{added} −{gone}")
        }
        Op::NewTier { scope, tier } => format!("New tier {} ∙ {}", tier.name, scope_word(*scope)),
        Op::TierField { scope, .. } | Op::RemoveTier { scope, .. } => {
            let name = proposal::row(p, first, w).label;
            let name = match &c.op {
                Op::TierField { name: was, .. } if !was.is_empty() => was.clone(),
                _ => name,
            };
            format!("Tier {name} ∙ {}", scope_word(*scope))
        }
        Op::DefaultTier { scope, .. } => format!("Default tier ∙ {}", scope_word(*scope)),
        Op::NewTag { name, group } => format!("New tag {name} ∙ group {group}"),
        Op::NewColumn { .. } => format!("New column {}", proposal::shown(p, &ColRef::Made(first))),
        _ => match proposal::target(p, first) {
            Some(proposal::Target::Column(r)) => proposal::shown(p, &r),
            _ => String::new(),
        },
    }
}

fn compute_review_stamp(
    revision: u64,
    digest: &str,
    p: &Proposal,
    plan: &Plan,
    w: &World<'_>,
    impacts: &[mesimon_core::mesophon::ProposalImpact],
) -> String {
    let mut buf = Vec::new();
    let push = |buf: &mut Vec<u8>, s: &str| {
        buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    };
    buf.extend_from_slice(&revision.to_le_bytes());
    push(&mut buf, digest);
    buf.extend_from_slice(&(p.skipped.len() as u64).to_le_bytes());
    for k in &p.skipped {
        push(&mut buf, k);
    }
    for i in 0..p.changes.len() {
        let st = status_word(proposal::status(p, i, w));
        push(&mut buf, &st);
        let verdict = match plan.verdicts.get(i) {
            Some(Verdict::Apply) => "apply".to_string(),
            Some(Verdict::AlreadySo) => "already_so".to_string(),
            Some(Verdict::Skipped) => "skipped".to_string(),
            Some(Verdict::Needs(k)) => format!("needs:{k}"),
            Some(Verdict::Held(why)) => format!("held:{why}"),
            Some(Verdict::Refused(why)) => format!("refused:{why}"),
            None => "none".to_string(),
        };
        push(&mut buf, &verdict);
        if let Op::CrownDoc { scope, .. } = p.changes[i].op {
            let doc = w.doc(scope);
            push(&mut buf, &stamp_of(doc.rev));
            buf.extend_from_slice(&doc.bytes.to_le_bytes());
        }
    }
    buf.extend_from_slice(&(impacts.len() as u64).to_le_bytes());
    for imp in impacts {
        push(&mut buf, &imp.word);
        push(&mut buf, &imp.detail);
    }
    format!("{:016x}", mesimon_core::text::fnv1a(buf))
}

impl Daemon {
    /// Whether any live local proposal on `ticket` has an unskipped,
    /// not-already-so change targeting `scope`'s `CROWN.md` (T-1573 S5, T-1755).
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
                if p.is_skipped(i)
                    || matches!(proposal::status(p, i, &w), proposal::Status::AlreadySo)
                {
                    continue;
                }
                if matches!(p.changes[i].op, Op::CrownDoc { scope: s, .. } if s == scope) {
                    return true;
                }
            }
        }
        false
    }

    pub(super) fn paired_proposal_clarifiable(&self, ticket: Ulid, h: &OpenHand) -> bool {
        live(h)
            && matches!(h.status.as_str(), "" | "open")
            && self.team_viewer_refusal().is_none()
            && self.holds_hand_ticket(ticket)
            && self.paired_hand_asker(ticket, h).is_some()
            && self.open_proposal(ticket, &h.id, None, ProposalAccess::Review).is_ok()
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
        use mesimon_core::mesophon::{Reply, SheetDiffRow};
        use mesimon_core::text::scrub_text;
        let _ = self.refresh_setup();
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
        let all: Vec<SheetDiffRow> = proposal::doc_diff(p, i, &w, 4096, 3)
            .into_iter()
            .map(|r| SheetDiffRow {
                mark: r.mark.glyph().to_string(),
                line: r.line,
                text: scrub_text(&r.text),
            })
            .collect();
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

    /// A proposal as the owner's phone reads it (T-1573 S4, T-1755): every
    /// change grouped by its target, with the impact words, status, stable row
    /// keys, toggles and review stamp read against the board and documents now.
    pub(super) fn proposal_sheet_for(
        &mut self,
        by: &Principal,
        ticket: Ulid,
        hand: &str,
    ) -> Result<(u64, mesimon_core::mesophon::ProposalSheet), String> {
        use mesimon_core::mesophon::{
            ProposalCounts, ProposalImpact, ProposalSheet, SheetDiffRow, SheetGroup, SheetRow,
        };
        use mesimon_core::text::scrub_text;
        let cols_err = self.refresh_setup().err();
        let (hands, idx, file) = self.open_proposal(ticket, hand, None, ProposalAccess::Review)?;
        let h = &hands.open_hands[idx];
        let revision = h.revision;
        let shared = self.team_setup_proposal("columns").unwrap_or(false);
        let p = &file.proposal;
        let digest = p.digest();
        let w = self.proposal_world();
        let pending = vec![false; p.changes.len()];
        let keep = proposal::keep_flags(p, &w, &pending);
        let plan = proposal::plan(p, &keep, &w);
        let (applied, skipped_n, held_n, refused_n) = proposal::counts(p, &plan, &pending);
        let lands: Vec<bool> =
            (0..p.changes.len()).map(|i| proposal::verdict_lands(&plan, i)).collect();
        let arms = proposal::arms(p, &lands, &w, shared);
        let impacts: Vec<ProposalImpact> = proposal::plan_impacts(p, &lands, &w, shared)
            .into_iter()
            .map(|(word, detail)| ProposalImpact {
                word: word.to_string(),
                detail: scrub_text(&detail),
            })
            .collect();
        let review_stamp = compute_review_stamp(revision, &digest, p, &plan, &w, &impacts);

        let mut proposed_docs: Vec<String> = Vec::new();
        for i in 0..p.changes.len() {
            if p.is_skipped(i) || matches!(proposal::status(p, i, &w), proposal::Status::AlreadySo) {
                continue;
            }
            if let Op::CrownDoc { scope, .. } = p.changes[i].op {
                let id = scope.control_id().to_string();
                if !proposed_docs.contains(&id) {
                    proposed_docs.push(id);
                }
            }
        }

        let base_ctx = mesimon_core::keymap::Ctx::default();
        let raw_groups = proposal::groups(p);
        let mut groups: Vec<SheetGroup> = Vec::with_capacity(raw_groups.len());
        for (g_idx, g) in raw_groups.iter().enumerate() {
            let first = g.changes[0];
            let mut sheet_group = SheetGroup {
                index: g_idx,
                head: scrub_text(&group_head(p, first, &w)),
                toggle: proposal::toggle_word(p, &plan, &w, &pending, &g.changes).to_string(),
                ..SheetGroup::default()
            };
            let mut ticks = Vec::with_capacity(g.changes.len());
            let all_skipped = g.changes.iter().all(|&i| p.is_skipped(i));
            let any_held = g
                .changes
                .iter()
                .any(|&i| matches!(proposal::status(p, i, &w), proposal::Status::Held(_)));
            if all_skipped {
                sheet_group.states.push("skipped".into());
            } else if any_held {
                sheet_group.states.push("changed since".into());
            }
            if g.changes.iter().any(|i| file.new.contains(i)) {
                sheet_group.states.push("new".into());
            }

            if let Some(Op::CrownDoc { scope, .. }) = p.changes.get(first).map(|c| &c.op) {
                let rows: Vec<SheetDiffRow> = proposal::doc_diff(p, first, &w, 4096, 3)
                    .into_iter()
                    .map(|r| SheetDiffRow {
                        mark: r.mark.glyph().to_string(),
                        line: r.line,
                        text: scrub_text(&r.text),
                    })
                    .collect();
                sheet_group.doc = Some(scope.control_id().to_string());
                sheet_group.doc_rev = Some(stamp_of(w.doc(*scope).rev));
                sheet_group.diff_total = rows.len();
                sheet_group.unread_diff = keep[first]
                    && !matches!(plan.verdicts.get(first), Some(Verdict::AlreadySo))
                    && !rows.is_empty();
                sheet_group.diff = rows;
            }

            for &i in &g.changes {
                let st = proposal::status(p, i, &w);
                let tick = proposal::change_tick(p, &plan, i, &st, false);
                ticks.push(tick);
                let row = proposal::row(p, i, &w);
                let impact = words(&proposal::impact(p, i, &w, shared));
                for word in &impact {
                    if !sheet_group.impact.contains(word) {
                        sheet_group.impact.push(word.clone());
                    }
                }
                let row_status = match (&st, plan.verdicts.get(i)) {
                    (proposal::Status::Held(why), _) | (_, Some(Verdict::Held(why))) => {
                        format!("held: {why}")
                    }
                    (_, Some(Verdict::Needs(k))) => {
                        let parent_group = raw_groups
                            .iter()
                            .position(|grp| grp.changes.contains(k))
                            .map_or(*k + 1, |idx| idx + 1);
                        format!("needs change {parent_group}")
                    }
                    (_, Some(Verdict::Refused(why))) => format!("refused: {why}"),
                    _ => status_word(st),
                };
                sheet_group.rows.push(SheetRow {
                    key: p.key(i),
                    section: row.section.to_string(),
                    label: scrub_text(&row.label),
                    before: scrub_text(&row.before),
                    after: scrub_text(&row.after),
                    impact,
                    why: scrub_text(&p.changes[i].why),
                    skipped: p.is_skipped(i),
                    status: scrub_text(&row_status),
                    tick: tick.as_str().to_string(),
                    toggle: proposal::toggle_word(p, &plan, &w, &pending, &[i]).to_string(),
                    does: scrub_text(&proposal::change_does(
                        p,
                        &plan,
                        i,
                        &self.board,
                        &base_ctx,
                    )),
                });
            }
            sheet_group.tick = proposal::group_tick(&ticks).as_str().to_string();
            groups.push(sheet_group);
        }

        let mut read_only_reason: Option<String> = None;
        if let Some(reason) = self.team_viewer_refusal() {
            read_only_reason = Some(reason);
        } else if matches!(by, Principal::Paired { .. }) && !self.holds_hand_ticket(ticket) {
            read_only_reason = Some(ELSEWHERE.into());
        } else if let Err(message) = question_on_its_way(h) {
            read_only_reason = Some(message.into());
        } else if !self.board.is_crowned(ticket) {
            read_only_reason = Some("this ticket no longer wears the crown: nothing applied".into());
        } else if let Some(err) = cols_err.filter(|_| {
            p.changes.iter().enumerate().any(|(i, c)| {
                keep[i] && shared_vocabulary(&c.op).is_some()
                    || keep[i] && matches!(c.op, Op::NewTier { scope: TierScope::Board, .. } | Op::TierField { scope: TierScope::Board, .. } | Op::RemoveTier { scope: TierScope::Board, .. } | Op::DefaultTier { scope: TierScope::Board, .. })
            })
        }) {
            read_only_reason = Some(format!(
                "columns.toml could not be read and is being preserved — {err}"
            ));
        } else if let Some(noun) = p
            .changes
            .iter()
            .enumerate()
            .filter(|(i, _)| keep[*i])
            .find_map(|(_, c)| shared_vocabulary(&c.op))
        {
            if let Err(reason) = self.team_setup_proposal(noun) {
                read_only_reason = Some(reason);
            }
        }
        let can_decide = read_only_reason.is_none();
        let can_clarify = self.team_viewer_refusal().is_none()
            && (!matches!(by, Principal::Paired { .. }) || self.holds_hand_ticket(ticket))
            && question_on_its_way(h).is_ok()
            && self.paired_hand_asker(ticket, h).is_some();

        Ok((
            revision,
            ProposalSheet {
                reason: scrub_text(&p.reason),
                why: scrub_text(&p.why),
                count: p.changes.len(),
                groups,
                diff_truncated: false,
                digest,
                skipped: p.skipped.clone(),
                review_stamp,
                can_decide,
                can_clarify,
                read_only_reason: read_only_reason.map(|r| scrub_text(&r)),
                counts: Some(ProposalCounts {
                    applied,
                    skipped: skipped_n,
                    held: held_n,
                    refused: refused_n,
                }),
                arms,
                impacts,
                proposed_docs,
            },
        ))
    }
}

#[cfg(test)]
#[path = "proposals_tests.rs"]
mod tests;
