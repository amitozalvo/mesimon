//! The hand rule's facts, read off a board (T-1952): the one gatherer, for
//! the daemon and for the board's client alike, so the two cannot read a
//! hand's asker differently.

use super::{Body, Facts, Hand, Kind, Last, Proposal, Said, Seat, Sent};
use crate::board::{Board, Ticket};
use crate::person_hand::{crown_recipient, HandResponse, HandStatus, OpenHand, Recipient};
use ulid::Ulid;
use uuid::Uuid;

/// What a process knows of a hand that no board holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Desk {
    /// This computer only views the shared board.
    pub viewer: bool,
    /// This computer holds the ticket.
    pub held: bool,
    /// Another of the person's computers runs the ticket.
    pub sibling: bool,
    /// A proposal's body as this process read it. `None` where it reads
    /// none (an ask; the board's client, which asks the daemon for the
    /// sheet): the rule takes that as missing.
    pub body: Option<Body>,
}

/// What the rule reads of `h` on `ticket`: an ask's facts, or a proposal's.
pub fn read(board: &Board, ticket: Ulid, h: &OpenHand, desk: &Desk) -> Hand {
    let kind = Kind::of(h);
    let author: Option<Uuid> = h.by.strip_prefix("agent:").and_then(|id| id.parse().ok());
    let rec = author.and_then(|id| board.session(id));
    let here = rec
        .and_then(|s| Some(Recipient { session: s.id, conversation: s.kind.conversation_key(s)? }));
    // The asker itself, a helper as well as the primary (T-2032).
    let seated = rec.filter(|s| {
        s.ticket == ticket && s.holds_agent_seat() && s.state.is_live() && !s.observe_only()
    });
    let seat = match (&here, seated) {
        (None, _) => {
            let unknown = author.is_some() && rec.is_none();
            if unknown && !h.conversation.is_empty() && desk.sibling {
                Seat::Sibling
            } else {
                Seat::Away
            }
        }
        (Some(_), None) => Seat::Idle,
        (Some(_), Some(s)) if s.state.has_pane() => Seat::Pane,
        (Some(_), Some(_)) => Seat::Parked,
    };
    let sent = |r: Option<&HandResponse>| match (r.and_then(|r| r.recipient.as_ref()), &here) {
        (None, _) => Sent::Nowhere,
        (Some(to), Some(now)) if to == now => Sent::Current,
        (Some(to), Some(now)) if to.session == now.session => Sent::Moved,
        (Some(_), _) => Sent::Other,
    };
    let undelivered = matches!(
        h.status,
        HandStatus::UnsafeInput | HandStatus::DeliveryUnknown | HandStatus::AskerUnavailable
    );
    // Whether an undelivered reply covers this hand alone; true with none.
    let alone = |r: Option<&HandResponse>| {
        r.filter(|_| undelivered).is_none_or(|r| {
            board.ticket(ticket).is_some_and(|t| sole_open_answer(t, h, r.operation))
        })
    };
    let last = h.responses.last();
    let phoned = |r: Option<&HandResponse>| r.is_some_and(|r| undelivered && r.paired.is_some());
    let conversation = !h.conversation.is_empty();
    let same = here.as_ref().is_some_and(|now| now.conversation == h.conversation);
    let Some(kind) = kind else {
        let said = Said::of(h);
        // A question's address is the one the crown has while the hand
        // waits, else the last; an outcome's is its own.
        let asked = if said == Said::Clarify { h.current_response() } else { last };
        return Hand::Change(Proposal {
            status: h.status.clone(),
            said,
            sent: sent(asked),
            body: desk.body.unwrap_or(Body::Missing),
            conversation,
            alone: alone(last.filter(|_| said == Said::Clarify)),
            viewer: desk.viewer,
            held: desk.held,
            crowned: board.is_crowned(ticket),
            seat,
            agent: seated.is_some(),
            same,
            phoned: phoned(last),
        });
    };
    let not_sent = |r: &HandResponse| {
        h.revision == r.revision.saturating_add(2)
            && h.operations
                .iter()
                .any(|o| o.operation == r.operation && o.receipt.status == "not_sent")
    };
    Hand::Ask(Facts {
        kind,
        status: h.status.clone(),
        last: Last::of(h),
        sent: sent(last),
        conversation,
        declined: h.status == HandStatus::Open && last.is_some_and(not_sent),
        alone: alone(last),
        viewer: desk.viewer,
        held: desk.held,
        seat,
        same,
        crown: crown_recipient(board, ticket, h).is_some(),
        phoned: phoned(last),
    })
}

/// The first word of the record an assistant's answer leaves on its hand
/// (T-2066): `[word, grant, operation, {"id": hand}]`.
pub const ASSISTANT_HAND: &str = "assistant_hand";

/// A phone button addresses one hand. Require proof that every other
/// answer was lowered. Missing history alone cannot make a batch safe.
pub fn sole_open_answer(t: &Ticket, h: &OpenHand, mut op: Uuid) -> bool {
    if t.open_hands
        .iter()
        .any(|other| other.id != h.id && other.responses.iter().any(|r| r.operation == op))
    {
        return false;
    }
    // Each attempt has one record on its first hand, now possibly closed.
    for _ in 0..h.responses.len() {
        let lowered = || {
            t.closed_hands.iter().filter(|c| {
                (c.closed_by == "local" || c.closed_by.starts_with("device:"))
                    && matches!(
                        c.hand.status,
                        HandStatus::DeliveryUnknown | HandStatus::AskerUnavailable
                    )
                    && c.hand.responses.iter().any(|r| r.operation == op)
            })
        };
        let Some(record) = h
            .operations
            .iter()
            .chain(lowered().flat_map(|c| &c.hand.operations))
            .find(|r| r.operation == op)
        else {
            return false;
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&record.request) else {
            return false;
        };
        match v[0].as_str() {
            Some("send" | "answer_decision") => {
                return v.as_array().and_then(|a| a.last()).and_then(|a| a.as_array()).is_some_and(
                    |a| {
                        a.iter().any(|input| input["id"] == h.id)
                            && a.iter().all(|input| {
                                input["id"] == h.id || lowered().any(|c| input["id"] == c.hand.id)
                            })
                    },
                )
            }
            Some("reply_hand") => return v[4]["id"] == h.id,
            // An assistant answers one hand a call (T-2066).
            Some(ASSISTANT_HAND) => return v[3]["id"] == h.id,
            Some("resend") => match v[1].as_str().and_then(|id| id.parse().ok()) {
                Some(prior) => op = prior,
                None => return false,
            },
            _ => return false,
        }
    }
    false
}
