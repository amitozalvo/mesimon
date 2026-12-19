//! Paired Remote Control setup proposal decisions, diff paging, Undo and
//! terminal-outcome dismissal on the holding writer (T-1755).
use super::decisions::{refused, HandAuthority};
use super::*;
use crate::server::proposals::{ELSEWHERE, UNDO_ELSEWHERE, WHOLE};
use mesimon_core::person_hand::{rule, OpenHand, PairedHandOrigin};
use ulid::Ulid;
use uuid::Uuid;

impl Daemon {
    pub(super) fn paired_proposal_flags(&self, ticket: Ulid, h: &OpenHand) -> (bool, bool, bool) {
        // Undo, Undo shown and off while the Apply's answer is on its way,
        // and Dismiss: the hand rule's to say.
        match self.hand_rule(ticket, h) {
            rule::Hand::Change(p) => (p.phone_undo(), p.undo_blocked(), p.phone_dismiss()),
            rule::Hand::Ask(_) => (false, false, false),
        }
    }

    fn check_paired_proposal_gate(
        &self,
        by: &Principal,
        ticket: &str,
        elsewhere_msg: &str,
    ) -> Result<(Ulid, PairedHandOrigin), Box<Reply>> {
        let id =
            self.control_gate(by, ticket, &Action::ApplySetup).map_err(|m| Box::new(refused(m)))?;
        let (Principal::Paired { device, grant }, Some(host)) =
            (by, self.control.stored.as_ref().map(|s| s.host.to_hex()))
        else {
            return Err(Box::new(Reply::Revoked));
        };
        if !self.holds_hand_ticket(id) {
            return Err(Box::new(refused(elsewhere_msg)));
        }
        let origin = PairedHandOrigin { host, device: device.clone(), grant: grant.clone() };
        if self.paired_authority(id, &origin, &Action::ApplySetup) != HandAuthority::Allowed {
            return Err(Box::new(refused("Apply or reject it on the board")));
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
                match self.control_hand_summary(ticket, hand, true, true) {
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

    /// A page's skip toggle (T-1755): refused since T-1836, after the
    /// same gate, so an older page hears why in words.
    pub(super) fn control_proposal_skips(&mut self, by: &Principal, ticket: &str) -> Reply {
        if let Err(reply) = self.check_paired_proposal_gate(by, ticket, ELSEWHERE) {
            return *reply;
        }
        match self.set_proposal_skips() {
            Response::Err { message } => refused(message),
            _ => refused(WHOLE),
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
            Err(reply) => return *reply,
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
            Err(reply) => return *reply,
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
            Err(reply) => return *reply,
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
            Err(reply) => return *reply,
        };
        match self.dismiss_proposal_as(by, id, hand, revision) {
            Response::Ok => match self.control_hand_summary(id, hand, true, true) {
                Some(summary) => Reply::HandState { summary: Box::new(summary) },
                None => refused("Hand unavailable"),
            },
            Response::Err { message } => refused(message),
            _ => refused("Could not dismiss proposal"),
        }
    }
}
