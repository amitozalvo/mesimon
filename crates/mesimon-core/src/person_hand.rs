//! Contract for open requests addressed to the person. The daemon supplies the
//! author, fresh id and clock after checking the session and ticket authority.
//! Ticket order is raise order, including when two calls have the same clock.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenHand {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub at_ms: u64,
    #[serde(default)]
    pub reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosedHand {
    #[serde(flatten, default)]
    pub hand: OpenHand,
    #[serde(default)]
    pub closed_by: String,
    #[serde(default)]
    pub closed_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonHands {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_hands: Vec<OpenHand>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closed_hands: Vec<ClosedHand>,
}

pub enum Change<'a> {
    Raise { asker: Uuid, fresh_id: &'a str, reason: &'a str },
    Replace { asker: Uuid, id: &'a str, reason: &'a str },
    Withdraw { asker: Uuid, id: &'a str },
    Lower { id: &'a str, person: &'a str },
    Archive { by: &'a str },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Added,
    AlreadyOpen { id: String, age_secs: u64 },
    Replaced,
    Closed,
    Archived,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    EmptyReason,
    UnknownHand,
    NotAsker,
    AlreadyHasWords { id: String },
    Full { oldest: String },
}

/// A refusal and an AlreadyOpen receipt leave the entire record untouched.
pub fn change(
    _hands: &mut PersonHands,
    _event: Change<'_>,
    _now_ms: u64,
) -> Result<Outcome, Refusal> {
    todo!("phase 1 person-hand transition")
}

/// Exactly the caller's portion of its own get_ticket, oldest first.
/// The MCP read and raise receipts use whole elapsed seconds.
pub fn for_asker(_hands: &PersonHands, _asker: Uuid, _now_ms: u64) -> Vec<serde_json::Value> {
    todo!("phase 1 own open hands")
}

#[cfg(test)]
mod phase1_contract;
