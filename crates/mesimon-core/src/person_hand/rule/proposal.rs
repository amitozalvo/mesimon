//! The rule for a crown's proposed setup change (T-1952): the same question
//! as an ask's, over the proposal's own facts. Its hand carries the person's
//! question back as an ask's does; its body, on this computer or not, is
//! what Approve, Reject, Undo and Dismiss act on.
//!
//! `testdata/hand_rule_proposals.tsv` pins every cell, probed from the
//! writers and the phone's reads before any of them read this. What a
//! proposal's own changes say against the board now (a change that no longer
//! stands, a digest, the screen's stamp) stays with the writers.

use super::{Act, Acts, Caller, Road, Seat, Sent, Why};
use crate::person_hand::{HandStatus, OpenHand};

words! {
    /// The last word on a proposal: the person's question back, or how it ended.
    Said {
        None = "none",
        Clarify = "clarify",
        Applied = "applied",
        Rejected = "rejected",
        Undone = "undone",
        Other = "other",
    }
}

impl Said {
    pub fn of(h: &OpenHand) -> Said {
        match h.responses.last().map(|r| r.kind.as_str()) {
            None => Said::None,
            Some("clarify") => Said::Clarify,
            Some("applied") => Said::Applied,
            Some("rejected") => Said::Rejected,
            Some("undone") => Said::Undone,
            Some(_) => Said::Other,
        }
    }

    /// Not yet applied, rejected or undone: still the person's or the crown's.
    pub fn live(self) -> bool {
        !matches!(self, Said::Applied | Said::Rejected | Said::Undone)
    }
}

words! {
    /// What this computer holds of the proposal's body, read against its hand.
    Body {
        /// None: the hand came from another of the person's computers.
        Missing = "missing",
        Unreadable = "unreadable",
        /// A body that names another ticket.
        Foreign = "foreign",
        /// The same, of a live proposal, with changes an Approve wrote.
        ForeignPartial = "foreign-partial",
        /// A body the hand has moved on from: another revision, or another end.
        Stale = "stale",
        StalePartial = "stale-partial",
        /// The body the hand awaits an answer on, nothing of it written.
        Clean = "clean",
        /// The same, an Approve having stopped partway.
        Partial = "partial",
        /// Ended as the hand's last word says, at its revision.
        Decided = "decided",
        /// Applied and not undone, though not as the hand's last word says.
        Applied = "applied",
    }
}

/// A completed proposal's receipt the person can retire without cutting into
/// its delivery.
pub fn dismissible(status: &HandStatus, said: Said) -> bool {
    match status {
        HandStatus::Delivered => said == Said::Applied,
        HandStatus::AskerUnavailable | HandStatus::Stale | HandStatus::NotSent => {
            matches!(said, Said::Applied | Said::Undone | Said::Rejected)
        }
        HandStatus::Unset
        | HandStatus::Open
        | HandStatus::Queued
        | HandStatus::Sending
        | HandStatus::Waiting
        | HandStatus::DeliveryUnknown
        | HandStatus::UnsafeInput
        | HandStatus::Withdrawn
        | HandStatus::Cancelled
        | HandStatus::Acknowledged
        | HandStatus::Other(_) => false,
    }
}

/// Why Approve and Reject wait: the person's question gave the proposal back
/// to the crown until it renews or withdraws.
pub fn held_back(status: &HandStatus, said: Said) -> Option<Why> {
    match status {
        HandStatus::Queued | HandStatus::Sending => Some(Why::OnTheWay),
        HandStatus::Open => None,
        _ if said == Said::Clarify => Some(Why::WithCrown),
        _ => None,
    }
}

/// Everything the rule reads of a proposal's hand. The daemon gathers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    pub status: HandStatus,
    pub said: Said,
    /// Where the last word was addressed. Of the person's question, the
    /// one the crown has while the hand waits on it, else the last; of an
    /// outcome, the address its answer to the crown was saved with.
    pub sent: Sent,
    pub body: Body,
    pub conversation: bool,
    /// The undelivered question covers this hand alone. True where there is none.
    pub alone: bool,
    pub viewer: bool,
    pub held: bool,
    /// The ticket wears the crown.
    pub crowned: bool,
    /// The proposing session, as an ask's. On a `Sibling` nothing is
    /// typed here but a question sent again for that computer.
    pub seat: Seat,
    /// The ticket's agent proposed it, its conversation known here or not.
    pub agent: bool,
    pub same: bool,
    /// The undelivered last word came from a paired phone. False where
    /// none is undelivered.
    pub phoned: bool,
}

impl Proposal {
    fn seated(&self) -> bool {
        matches!(self.seat, Seat::Parked | Seat::Pane)
    }

    /// The body is the one the hand awaits the person's answer on.
    fn awaited(&self) -> bool {
        self.said.live() && matches!(self.body, Body::Clean | Body::Partial)
    }

    /// The crown takes the person's question across its conversations.
    fn crown(&self) -> bool {
        self.conversation
            && self.crowned
            && matches!(self.said, Said::None | Said::Clarify)
            && self.seated()
    }

    pub(super) fn asks_again(&self) -> bool {
        self.status == HandStatus::Waiting
            && self.said == Said::Clarify
            && matches!(self.sent, Sent::Moved | Sent::Other)
            && self.crown()
    }

    /// A question has somewhere to go: the conversation that proposed, or
    /// the crown's now for a body this computer can quote.
    fn routed(&self) -> bool {
        self.seat != Seat::Away && (self.same || self.awaited() && self.crown())
    }

    /// No crown here can answer the person's question, so they may retire it.
    fn stranded(&self) -> bool {
        matches!(
            self.status,
            HandStatus::Waiting | HandStatus::DeliveryUnknown | HandStatus::UnsafeInput
        ) && self.said == Said::Clarify
            && !(self.crowned && self.agent)
    }

    /// A live proposal owns what its body wrote: neither a partial one nor
    /// one that cannot be read is let go.
    fn released(&self) -> bool {
        !self.said.live()
            || !matches!(
                self.body,
                Body::Unreadable | Body::ForeignPartial | Body::StalePartial | Body::Partial
            )
    }

    pub fn dismissible(&self) -> bool {
        dismissible(&self.status, self.said)
    }

    fn held_back(&self) -> Option<Why> {
        held_back(&self.status, self.said)
    }

    /// Why the desk's own Cancel or Resend of an undelivered question is
    /// refused, in the batch writers' order; `None` admits it.
    pub fn desk_refusal(&self, act: Act) -> Option<Why> {
        if act == Act::Cancel {
            if self.status != HandStatus::AskerUnavailable {
                return Some(Why::Changed);
            }
            return self.dismissible().then_some(Why::Decided);
        }
        // A question alone is sent again with its body quoted. An outcome
        // goes again as it was saved: its words, to its address.
        let question = self.said == Said::Clarify;
        if self.sent == Sent::Nowhere || question && self.alone && !self.awaited() {
            return Some(Why::Unsent);
        }
        // The desk's own words for a crown another of the person's
        // computers runs wait in the hands for that computer.
        let remote = self.seat == Seat::Sibling && !self.phoned;
        if !remote {
            if self.sent == Sent::Moved && !self.crown() {
                return Some(Why::Moved);
            }
            // A question that left the proposing conversation goes only to a crown.
            let astray = question && self.conversation && !self.same && !self.crowned;
            if self.seat != Seat::Pane || self.sent == Sent::Other || astray {
                return Some(Why::NoAsker);
            }
        }
        (self.status != HandStatus::DeliveryUnknown).then_some(Why::Changed)
    }

    /// Why a question back is refused, whoever asks; `None` admits it.
    pub fn question_refusal(&self) -> Option<Why> {
        if !self.held {
            return Some(Why::Elsewhere);
        }
        if self.viewer {
            return Some(Why::Viewer);
        }
        if !(self.crowned && self.seated() && self.routed()) {
            return Some(Why::NoAsker);
        }
        if !(matches!(self.status, HandStatus::Open | HandStatus::UnsafeInput) || self.asks_again())
        {
            return Some(Why::Changed);
        }
        if !self.awaited() {
            return Some(Why::Body);
        }
        (self.body == Body::Partial).then_some(Why::Partial)
    }

    /// The replies the phone's page lists, which is also its write allowlist.
    pub fn phone_replies(&self) -> Acts {
        if self.status != HandStatus::UnsafeInput && self.question_refusal().is_none() {
            Acts::of(&[Act::Clarify])
        } else {
            Acts::NONE
        }
    }

    /// What the phone may do about a question that did not arrive: what its
    /// page offers, and all of it the writers take but Inspect, a read.
    pub fn recovery(&self) -> Option<Act> {
        let readable = !matches!(self.body, Body::Missing | Body::Unreadable);
        if self.viewer || !self.held || self.said != Said::Clarify || !readable {
            return None;
        }
        let eligible =
            self.seated() && self.routed() && (self.sent == Sent::Current || self.crown());
        // The batch writer quotes the body, and finds the question by the
        // session it went to.
        let resends = self.awaited() && matches!(self.sent, Sent::Current | Sent::Moved);
        match self.status {
            HandStatus::Stale => Some(Act::Inspect),
            HandStatus::UnsafeInput
            | HandStatus::DeliveryUnknown
            | HandStatus::AskerUnavailable
                if !self.alone =>
            {
                None
            }
            HandStatus::AskerUnavailable => Some(Act::Cancel),
            HandStatus::DeliveryUnknown if eligible && self.seat == Seat::Pane && resends => {
                Some(Act::Resend)
            }
            HandStatus::UnsafeInput if eligible && self.asks(Road::PhoneReply) => Some(Act::Edit),
            _ => None,
        }
    }

    /// A question back by `road` is one the writers take.
    fn asks(&self, road: Road) -> bool {
        self.reply_refusal(road, Some(Act::Clarify)).is_none() && self.question_refusal().is_none()
    }

    /// Why the writer refuses reply `act` by `road`, before it asks
    /// [`Self::question_refusal`]; `None` goes on to that.
    pub fn reply_refusal(&self, road: Road, act: Option<Act>) -> Option<Why> {
        let offered = match road {
            Road::PhoneAnswer => act.is_some_and(|a| self.phone_replies().has(a)),
            // A setup proposal is the person's to decide: never an
            // assistant's (T-2066).
            Road::PhoneDecision | Road::Assistant => false,
            Road::Board | Road::PhoneReply => true,
        };
        if !offered {
            return Some(Why::NotOffered);
        }
        let asks = act == Some(Act::Clarify);
        if !(matches!(self.status, HandStatus::Open | HandStatus::UnsafeInput)
            || asks && self.asks_again())
        {
            return Some(Why::Changed);
        }
        if !self.routed() {
            return Some(Why::NoAsker);
        }
        (!asks).then_some(Why::Mismatch)
    }

    /// Why the writer refuses Lower, once the body lets the hand go. Only
    /// the computer that holds the ticket has the body to ask.
    pub fn lower_refusal(&self, caller: Caller) -> Option<Why> {
        let lowers = self.stranded() || super::lets_go(&self.status, caller);
        (!(self.held && lowers)).then_some(Why::NeedsTyped)
    }

    /// Whether the phone's page shows Lower. `decides` is the page that
    /// shows a question's recovery.
    pub fn phone_lower(&self, typed: bool, decides: bool) -> bool {
        typed
            && !self.viewer
            && self.held
            && self.stranded()
            && self.released()
            && !(decides && self.recovery().is_some())
    }

    /// The applied body this computer holds, for the phone's Undo.
    fn undoable(&self) -> bool {
        !self.viewer
            && self.held
            && self.said == Said::Applied
            && matches!(self.body, Body::Decided | Body::Applied)
    }

    /// Undo while the Apply's answer is being handed to the crown: shown, off.
    pub fn undo_blocked(&self) -> bool {
        self.undoable() && self.status == HandStatus::Sending
    }

    pub fn phone_undo(&self) -> bool {
        self.undoable() && self.status != HandStatus::Sending
    }

    /// The body's record is the hand's last answer, as the writer asks.
    pub fn phone_dismiss(&self) -> bool {
        !self.viewer && self.held && self.body == Body::Decided && self.dismissible()
    }

    /// Why the sheet cannot decide, in the sheet's order; `None` shows
    /// Reject, and Approve unless only Reject is left ([`Self::reject_only`]).
    pub fn sheet_refusal(&self, phone: bool) -> Option<Why> {
        if self.viewer {
            return Some(Why::Viewer);
        }
        if phone && !self.held {
            return Some(Why::Elsewhere);
        }
        self.held_back()
    }

    /// The crown is gone: Reject clears the proposal, and puts back what
    /// part of it was written ([`Self::partly_written`]).
    pub fn reject_only(&self) -> bool {
        !self.crowned
    }

    pub fn partly_written(&self) -> bool {
        self.body == Body::Partial
    }

    /// What the writers admit from `caller`.
    pub fn allowed(&self, caller: Caller) -> Acts {
        let phone = caller != Caller::Board;
        if self.viewer {
            return Acts::NONE;
        }
        let mut acts = Acts::NONE;
        if self.released() && self.lower_refusal(caller).is_none() {
            acts = acts.with(Act::Lower);
        }
        // The older page's one road takes no proposal.
        if caller == Caller::PhoneV1 || phone && !self.held {
            return acts;
        }
        if self.asks(if phone { Road::PhoneAnswer } else { Road::Board }) {
            acts = acts.with(Act::Clarify);
        }
        if self.awaited() && self.held_back().is_none() {
            acts = acts.with(Act::Reject);
            if self.crowned {
                acts = acts.with(Act::Approve);
            }
        }
        if self.said == Said::Applied
            && self.status != HandStatus::Sending
            && matches!(self.body, Body::Decided | Body::Applied)
        {
            acts = acts.with(Act::Undo);
        }
        if self.dismissible() && self.body == Body::Decided {
            acts = acts.with(Act::Dismiss);
        }
        if phone {
            acts =
                self.recovery().filter(|a| *a != Act::Inspect).into_iter().fold(acts, Acts::with);
        } else if self.said != Said::None {
            let own = [Act::Cancel, Act::Resend];
            acts =
                own.into_iter().filter(|&a| self.desk_refusal(a).is_none()).fold(acts, Acts::with);
        }
        acts
    }

    /// What a paired phone's page is offered. `typed` is the typed-answer
    /// page; `decides` the one that also decides proposals.
    pub fn shown_on_phone(&self, typed: bool, decides: bool) -> Acts {
        let mut acts = Acts::NONE;
        if typed {
            acts = self.phone_replies();
        }
        if self.phone_lower(typed, decides) {
            acts = acts.with(Act::Lower);
        }
        if !decides {
            return acts;
        }
        acts = self.recovery().into_iter().fold(acts, Acts::with);
        if self.phone_undo() {
            acts = acts.with(Act::Undo);
        }
        if self.phone_dismiss() {
            acts = acts.with(Act::Dismiss);
        }
        if self.awaited() && self.sheet_refusal(true).is_none() {
            acts = acts.with(Act::Reject);
            if !self.reject_only() {
                acts = acts.with(Act::Approve);
            }
        }
        acts
    }
}
