//! Paired Remote Control setup proposal decisions, diff paging, Undo and
//! terminal-outcome dismissal on the holding writer (T-1755).
use super::decisions::{refused, HandAuthority};
use super::*;
use crate::server::proposals::{ELSEWHERE, UNDO_ELSEWHERE, WHOLE};
use mesimon_core::person_hand::PairedHandOrigin;
use ulid::Ulid;
use uuid::Uuid;

impl Daemon {
    fn check_paired_proposal_gate(
        &self,
        by: &Principal,
        ticket: &str,
        elsewhere_msg: &str,
    ) -> Result<(Ulid, PairedHandOrigin), Box<Reply>> {
        let id =
            self.control_gate(by, ticket, &Action::ApplySetup).map_err(|m| Box::new(refused(m)))?;
        let origin = self.paired_origin(by).ok_or_else(|| Box::new(Reply::Revoked))?;
        if !self.holds_hand_ticket(id) {
            return Err(Box::new(refused(elsewhere_msg)));
        }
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
        let failed = "Could not save the proposal decision";
        self.hand_decision_reply(ticket, hand, operation, resp, (true, true), failed)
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
        refused(WHOLE)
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
