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
    #[serde(flatten, default)]
    pub details: AskState,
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

impl std::ops::Deref for OpenHand {
    type Target = AskState;
    fn deref(&self) -> &Self::Target {
        &self.details
    }
}

impl OpenHand {
    pub fn needs_person(&self) -> bool {
        self.ask.is_none()
            || matches!(self.status.as_str(), "open" | "unsafe_input" | "asker_unavailable")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AskState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<AskSpec>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub revision: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub conversation: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub responses: Vec<HandResponse>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<OpenHand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurrence: Option<Occurrence>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operations: Vec<HandOperation>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub withdrawal_reason: String,
}
fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Occurrence {
    #[serde(default)]
    pub conversation: String,
    #[serde(default)]
    pub step_index: usize,
    #[serde(default)]
    pub reply_step_index: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskSpec {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub why: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Supporting material only. A link here does not identify a forge operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forge_target: Option<ForgeTarget>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForgeTarget {
    #[serde(default)]
    pub forge: String,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub number: u64,
    #[serde(default)]
    pub head_oid: String,
    #[serde(default)]
    pub action: String,
    /// The exact offered choice that grants this operation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recipient {
    #[serde(default)]
    pub session: Uuid,
    #[serde(default)]
    pub conversation: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerInput {
    pub id: String,
    pub revision: u64,
    pub kind: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandResponse {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub operation: Uuid,
    #[serde(default)]
    pub recipient: Option<Recipient>,
    #[serde(default)]
    pub position: usize,
    #[serde(default)]
    pub queued_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct HandReceipt {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub revision: u64,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub route: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandOperation {
    #[serde(default)]
    pub operation: Uuid,
    #[serde(default)]
    pub request: String,
    #[serde(default)]
    pub receipt: HandReceipt,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandEdit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<AskSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<Uuid>,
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

/// The most hands open for the person on one ticket, across every asker.
pub const MAX_OPEN: usize = 9;
/// The closures a ticket keeps, newest last, across every asker.
pub const MAX_CLOSED: usize = 16;

/// A hand's place in raise order where only its clock and id are known (a
/// closed row has left the open list): the clock, then a migrated v7 hand
/// (`legacy…`, which predates every native hand on its ticket), then the
/// id, which the daemon mints in order.
pub fn raise_order(at_ms: u64, id: &str) -> (u64, bool, &str) {
    (at_ms, !id.starts_with("legacy"), id)
}

/// Whole seconds from `at_ms` to `now_ms`, zero when the clock went back.
pub fn age_secs(at_ms: u64, now_ms: u64) -> u64 {
    now_ms.saturating_sub(at_ms) / 1000
}

/// The author an asker's hands carry, as `Principal::note_author` spells it.
pub fn author(asker: Uuid) -> String {
    format!("agent:{asker}")
}

/// Whether `by` is `author(asker)`, compared without building it.
pub fn is_author(by: &str, asker: Uuid) -> bool {
    by.strip_prefix("agent:")
        .is_some_and(|id| id == asker.hyphenated().encode_lower(&mut Uuid::encode_buffer()))
}

impl PersonHands {
    /// The open hand with this id.
    pub fn open(&self, id: &str) -> Option<&OpenHand> {
        self.open_hands.iter().find(|h| h.id == id)
    }

    /// How many open hands this asker has.
    pub fn count_for(&self, asker: Uuid) -> usize {
        let by = author(asker);
        self.open_hands.iter().filter(|h| h.by == by).count()
    }

    pub fn close(&mut self, index: usize, closed_by: String, now_ms: u64) {
        let hand = self.open_hands.remove(index);
        self.closed_hands.push(ClosedHand { hand, closed_by, closed_ms: now_ms });
        if self.closed_hands.iter().filter(|h| h.hand.ask.is_none()).count() > MAX_CLOSED {
            if let Some(i) = self.closed_hands.iter().position(|h| h.hand.ask.is_none()) {
                self.closed_hands.remove(i);
            }
        }
    }

    fn own(&self, asker: Uuid, id: &str) -> Result<usize, Refusal> {
        let index = self.open_hands.iter().position(|h| h.id == id).ok_or(Refusal::UnknownHand)?;
        if self.open_hands[index].by != author(asker) {
            return Err(Refusal::NotAsker);
        }
        Ok(index)
    }
}

/// A refusal and an AlreadyOpen receipt leave the entire record untouched.
pub fn change(hands: &mut PersonHands, event: Change<'_>, now_ms: u64) -> Result<Outcome, Refusal> {
    let words = |raw: &str| crate::board::sanitize_reason(raw).ok_or(Refusal::EmptyReason);
    match event {
        Change::Raise { asker, fresh_id, reason } => {
            let reason = words(reason)?;
            let by = author(asker);
            if let Some(h) = hands
                .open_hands
                .iter()
                .find(|h| h.ask.is_none() && h.by == by && h.reason == reason)
            {
                return Ok(Outcome::AlreadyOpen {
                    id: h.id.clone(),
                    age_secs: age_secs(h.at_ms, now_ms),
                });
            }
            if hands.open_hands.iter().filter(|h| h.needs_person()).count() >= MAX_OPEN {
                return Err(Refusal::Full { oldest: hands.open_hands[0].id.clone() });
            }
            hands.open_hands.push(OpenHand {
                id: fresh_id.into(),
                by,
                at_ms: now_ms,
                reason,
                ..Default::default()
            });
            Ok(Outcome::Added)
        }
        Change::Replace { asker, id, reason } => {
            let index = hands.own(asker, id)?;
            let reason = words(reason)?;
            let by = author(asker);
            if let Some(other) =
                hands.open_hands.iter().find(|h| h.id != id && h.by == by && h.reason == reason)
            {
                return Err(Refusal::AlreadyHasWords { id: other.id.clone() });
            }
            hands.open_hands[index].reason = reason;
            Ok(Outcome::Replaced)
        }
        Change::Withdraw { asker, id } => {
            let index = hands.own(asker, id)?;
            hands.close(index, author(asker), now_ms);
            Ok(Outcome::Closed)
        }
        Change::Lower { id, person } => {
            let index =
                hands.open_hands.iter().position(|h| h.id == id).ok_or(Refusal::UnknownHand)?;
            hands.close(index, person.into(), now_ms);
            Ok(Outcome::Closed)
        }
        Change::Archive { by } => {
            while !hands.open_hands.is_empty() {
                hands.close(0, by.into(), now_ms);
            }
            Ok(Outcome::Archived)
        }
    }
}

/// Exactly the caller's portion of its own get_ticket, oldest first.
/// The MCP read and raise receipts use whole elapsed seconds.
pub fn for_asker(hands: &PersonHands, asker: Uuid, now_ms: u64) -> Vec<serde_json::Value> {
    let by = author(asker);
    hands
        .open_hands
        .iter()
        .filter(|h| h.by == by)
        .map(|h| {
            serde_json::json!({"id": h.id, "reason": h.reason, "age_secs": age_secs(h.at_ms, now_ms)})
        })
        .collect()
}

#[cfg(test)]
mod phase1_contract;
