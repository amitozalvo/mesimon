//! Paired Remote Control setup proposal decisions, diff paging, Undo and
//! terminal-outcome dismissal on the holding writer (T-1755).
use super::decisions::{refused, HandAuthority};
use super::*;
use crate::server::proposals::{ELSEWHERE, UNDO_ELSEWHERE};
use mesimon_core::person_hand::{is_change, OpenHand, PairedHandOrigin};
use ulid::Ulid;
use uuid::Uuid;

impl Daemon {
    pub(in crate::server) fn paired_proposal_authority(
        &self,
        ticket: Ulid,
        origin: &PairedHandOrigin,
    ) -> HandAuthority {
        use HandAuthority::*;
        if self.control.stored.is_none()
            && DeviceId::parse(&origin.host).is_some_and(|host| {
                self.control.retired.is_some_and(|r| r.host == host) || self.seat_me() == Some(host)
            })
        {
            return Revoked;
        }
        if !self.control_is_this_host(&origin.host) {
            return Elsewhere;
        }
        let (Some(grant), Some(device)) =
            (BoardId::parse(&origin.grant), DeviceId::parse(&origin.device))
        else {
            return Revoked;
        };
        let by = Principal::Paired { device: origin.device.clone(), grant: origin.grant.clone() };
        if self.control.identity.is_none()
            && self
                .control
                .stored
                .as_ref()
                .is_some_and(|s| s.grants.iter().any(|g| g.id == grant && g.device == device))
            && !self.control.withheld.contains(&device)
        {
            return Held;
        }
        if !self.control_delivery_grant(grant, device)
            || self.control_gate(&by, &ticket.to_string(), &Action::ApplySetup).is_err()
            || !self.holds_hand_ticket(ticket)
        {
            return Revoked;
        }
        if self.control_live() && self.control_admits(grant, device) {
            Allowed
        } else {
            Held
        }
    }

    pub(super) fn paired_proposal_flags(&self, ticket: Ulid, h: &OpenHand) -> (bool, bool, bool) {
        if !is_change(h) || self.team_viewer_refusal().is_some() || !self.holds_hand_ticket(ticket)
        {
            return (false, false, false);
        }
        let Ok(file) = crate::store::proposals::read(&self.paths, &h.id) else {
            return (false, false, false);
        };
        if file.ticket.is_some_and(|t| t != ticket) {
            return (false, false, false);
        }
        let applied_last = h.responses.last().is_some_and(|r| r.kind == "applied");
        let file_applied = file.outcome.as_ref().is_some_and(|o| o.kind == "applied")
            && file.undone.is_none();
        let undo_busy = applied_last && file_applied && h.status == "sending";
        let can_undo = applied_last && file_applied && h.status != "sending";
        let can_dismiss = h.dismissible_proposal();
        (can_undo, undo_busy, can_dismiss)
    }

    fn check_paired_proposal_gate(
        &self,
        by: &Principal,
        ticket: &str,
        elsewhere_msg: &str,
    ) -> Result<(Ulid, PairedHandOrigin), Reply> {
        let id = self.control_gate(by, ticket, &Action::ApplySetup).map_err(refused)?;
        let (Principal::Paired { device, grant }, Some(host)) =
            (by, self.control.stored.as_ref().map(|s| s.host.to_hex()))
        else {
            return Err(Reply::Revoked);
        };
        if !self.holds_hand_ticket(id) {
            return Err(refused(elsewhere_msg));
        }
        let origin = PairedHandOrigin { host, device: device.clone(), grant: grant.clone() };
        if self.paired_proposal_authority(id, &origin) != HandAuthority::Allowed {
            return Err(refused("Apply or reject it on the board"));
        }
        Ok((id, origin))
    }

    fn proposal_decision_reply(
        &self,
        ticket: Ulid,
        hand: &str,
        operation: Uuid,
        resp: Response,
    ) -> Reply {
        match resp {
            Response::HandReceipt { receipt } => {
                let summary = self.board.ticket(ticket).and_then(|t| {
                    self.control_hand_summaries_with(t, true, true)
                        .into_iter()
                        .find(|s| s.row.id == hand)
                });
                match summary {
                    Some(summary) => Reply::HandDecision {
                        hand: hand.to_string(),
                        operation,
                        receipt,
                        summary: Box::new(summary),
                    },
                    None => refused("Hand unavailable"),
                }
            }
            Response::Err { message } => refused(message),
            _ => refused("Could not save the proposal decision"),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn control_proposal_diff(
        &mut self,
        by: &Principal,
        ticket: &str,
        hand: &str,
        revision: u64,
        digest: &str,
        doc_rev: &str,
        key: &str,
        offset: usize,
    ) -> (Reply, Option<usize>) {
        let rejected = |message: &str| (Reply::Rejected { message: message.into() }, None);
        let Some(id) = self.control_ticket(ticket).filter(|id| self.board.ticket(*id).is_some())
        else {
            return rejected("ticket unavailable");
        };
        if authorize(by, &Action::Read, &Resource::Ticket { id }).denied() {
            return (Reply::Revoked, None);
        }
        match self.proposal_diff_page(id, hand, revision, digest, doc_rev, key, offset) {
            Ok(reply) => {
                let bytes = measure(&reply);
                (reply, bytes)
            }
            Err(message) => rejected(&message),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn control_proposal_skips(
        &mut self,
        by: &Principal,
        ticket: &str,
        hand: &str,
        revision: u64,
        digest: &str,
        expected_skipped: &[String],
        target: &api::ProposalSkipTarget,
        skip: bool,
    ) -> (Reply, Option<usize>) {
        let (id, _) = match self.check_paired_proposal_gate(by, ticket, ELSEWHERE) {
            Ok(ok) => ok,
            Err(reply) => return (reply, None),
        };
        match self.toggle_proposal_skip_as(
            by,
            id,
            hand,
            revision,
            digest,
            expected_skipped,
            target,
            skip,
        ) {
            Response::Ok => self.control_proposal(by, &id.to_string(), hand),
            Response::Err { message } => (refused(message), None),
            _ => (refused("Could not save skips"), None),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn control_apply_proposal(
        &mut self,
        by: &Principal,
        ticket: &str,
        hand: &str,
        revision: u64,
        digest: &str,
        review_stamp: &str,
        keep: Vec<String>,
        note: Option<String>,
        operation: Uuid,
    ) -> Reply {
        let (id, origin) = match self.check_paired_proposal_gate(by, ticket, ELSEWHERE) {
            Ok(ok) => ok,
            Err(reply) => return reply,
        };
        let resp = self.apply_proposal_as(
            by,
            Some(origin),
            id,
            hand,
            revision,
            digest,
            Some(review_stamp),
            keep,
            note,
            operation,
        );
        self.proposal_decision_reply(id, hand, operation, resp)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn control_reject_proposal(
        &mut self,
        by: &Principal,
        ticket: &str,
        hand: &str,
        revision: u64,
        digest: &str,
        note: Option<String>,
        operation: Uuid,
    ) -> Reply {
        let (id, origin) = match self.check_paired_proposal_gate(by, ticket, ELSEWHERE) {
            Ok(ok) => ok,
            Err(reply) => return reply,
        };
        let resp = self.reject_proposal_as(
            by,
            Some(origin),
            id,
            hand,
            revision,
            Some(digest),
            note,
            operation,
        );
        self.proposal_decision_reply(id, hand, operation, resp)
    }

    pub(super) fn control_undo_proposal(
        &mut self,
        by: &Principal,
        ticket: &str,
        hand: &str,
        operation: Uuid,
    ) -> Reply {
        let (id, origin) = match self.check_paired_proposal_gate(by, ticket, UNDO_ELSEWHERE) {
            Ok(ok) => ok,
            Err(reply) => return reply,
        };
        let resp = self.undo_proposal_as(by, Some(origin), id, hand, operation);
        self.proposal_decision_reply(id, hand, operation, resp)
    }

    pub(super) fn control_dismiss_proposal(
        &mut self,
        by: &Principal,
        ticket: &str,
        hand: &str,
        revision: u64,
    ) -> Reply {
        let (id, _) = match self.check_paired_proposal_gate(by, ticket, ELSEWHERE) {
            Ok(ok) => ok,
            Err(reply) => return reply,
        };
        match self.dismiss_proposal_as(by, id, hand, revision) {
            Response::Ok => {
                let summary = self.board.ticket(id).and_then(|t| {
                    self.control_hand_summaries_with(t, true, true)
                        .into_iter()
                        .find(|s| s.row.id == hand)
                });
                match summary {
                    Some(summary) => Reply::HandState { summary: Box::new(summary) },
                    None => refused("Hand unavailable"),
                }
            }
            Response::Err { message } => refused(message),
            _ => refused("Could not dismiss proposal"),
        }
    }
}
