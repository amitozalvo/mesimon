//! Contract for open requests addressed to the person. The daemon supplies the
//! author, fresh id and clock after checking the session and ticket authority.
//! Ticket order is raise order, including when two calls have the same clock.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub mod rule;
mod status;
pub use status::HandStatus;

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
    /// Whether the hand waits on the person. A hand of words alone carries
    /// no status until the person asks its agent about it (T-1633): then it
    /// reads `queued`, `sending`, `waiting`, as an ask does, and is the
    /// agent's until it raises it again.
    pub fn needs_person(&self) -> bool {
        matches!(
            self.status,
            HandStatus::Unset
                | HandStatus::Open
                | HandStatus::UnsafeInput
                | HandStatus::AskerUnavailable
        )
    }

    /// The person answered and the answer is still on its way to an agent, or
    /// with it.
    pub fn answer_pending(&self) -> bool {
        self.ask.is_some()
            && matches!(
                self.status,
                HandStatus::Queued
                    | HandStatus::Sending
                    | HandStatus::Waiting
                    | HandStatus::DeliveryUnknown
                    | HandStatus::AskerUnavailable
                    | HandStatus::Stale
                    | HandStatus::UnsafeInput
            )
    }

    /// A completed setup receipt the person can retire without interrupting delivery.
    pub fn dismissible_proposal(&self) -> bool {
        is_change(self) && rule::dismissible(&self.status, rule::Said::of(self))
    }

    /// The saved destination pins the quote across restarts and further clears.
    pub fn redirected(&self, r: &HandResponse) -> bool {
        (!is_change(self) || r.kind == "clarify")
            && !self.conversation.is_empty()
            && r.recipient.as_ref().is_some_and(|to| to.conversation != self.conversation)
    }

    /// The last dispatch since this proposal was raised or renewed. An
    /// unsent follow-up still counts for revision checks, but its recipient
    /// never got the question and gains no right to answer it.
    pub fn dispatched_question(&self) -> Option<&HandResponse> {
        self.responses.iter().rev().find(|r| {
            r.kind == "clarify"
                && r.sent_ms.is_some()
                && self.history.last().is_none_or(|old| old.revision < r.revision)
        })
    }

    pub fn current_response(&self) -> Option<&HandResponse> {
        if is_change(self) && self.waiting() {
            return self.dispatched_question().or_else(|| self.responses.last());
        }
        self.responses.last()
    }

    pub fn waiting(&self) -> bool {
        self.status == HandStatus::Waiting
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
    #[serde(default, skip_serializing_if = "HandStatus::is_empty")]
    pub status: HandStatus,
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
    /// What the person can open under the hand (T-1884): Markdown, its line
    /// ends and tabs normalized at intake. Beside the strict `AskSpec`, so an
    /// older daemon reading this ticket ignores it and an older client's
    /// `AskSpec` never meets it. Kept only on this computer: the snapshot,
    /// the seat's synced copy, an earlier version and an old closed hand
    /// carry no body ([`PersonHands::without_detail`], [`PersonHands::close`]).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// On a step hand alone (T-1884): one line the person runs themselves
    /// before reporting the step done, shown and copied whole.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// The bytes `detail` and `command` held when raised: what a copy
    /// without the bodies knows of them, so it can say the hand has detail.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub detail_bytes: u64,
    /// Which ask the bodies belong to (T-1884): a digest of the hand's
    /// reason, ask, detail and command, set when they are laid. It travels
    /// where the bodies do not, and a body is given back only to a copy of
    /// the same hand with the same one, so a reply's revision keeps it and a
    /// reworded ask never wears another's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail_id: String,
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
    /// A second link, from an agent that read the schema before T-1780 left
    /// it one `url`: kept as sent and shown as a link, as `url` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommend: Option<String>,
    /// Read from an older agent's call and from a hand saved before T-1780,
    /// so neither is refused; nothing reads it. A link grants nothing: the
    /// daemon clears it from a new raise and never asks a forge about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forge_target: Option<ForgeTarget>,
}

/// The forge operation an ask named before T-1780 (`AskSpec::forge_target`):
/// still parsed, never checked.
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

/// One readable line attached to a choice, step report or proposal decision.
pub const ANSWER_NOTE_MAX_BYTES: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerInput {
    pub id: String,
    pub revision: u64,
    pub kind: String,
    /// The person's own words: the exact option, `I’ve done it`, the written
    /// answer, or a clarify's question alone.
    pub text: String,
    /// One line the person adds to a chosen option or a step report.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedHandOrigin {
    #[serde(default)]
    pub host: String,
    #[serde(default)]
    pub grant: String,
    #[serde(default)]
    pub device: String,
}

/// The connected assistant an answer came through (T-2066): the grant and
/// device it was taken under, the assistant's id and the name its dialog
/// row wore, and the operation the assistant minted. What the delivery
/// reads the answer's standing by at every stage, and what the crown is
/// told with the words.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssistantHandOrigin {
    #[serde(default)]
    pub grant: String,
    #[serde(default)]
    pub device: String,
    #[serde(default)]
    pub assistant: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub operation: Uuid,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired: Option<PairedHandOrigin>,
    /// The answer came through a connected assistant (T-2066). A ticket
    /// that holds one not yet delivered is saved past every build that does
    /// not know this field (`TICKET_SCHEMA_ASSISTANT`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant: Option<AssistantHandOrigin>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// `crownact::words_key` of the whole message this response went out in.
    /// Written as a decimal string: `ticket.toml` holds no integer past
    /// `i64::MAX`, and half of all keys are.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "key_text")]
    pub wire_key: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_ms: Option<u64>,
}

/// A full-width `u64` as text in a file format capped at `i64` (TOML), read
/// back from either a string or a number.
mod key_text {
    use serde::{de, Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(key: &Option<u64>, s: S) -> Result<S::Ok, S::Error> {
        match key {
            Some(k) => s.serialize_str(&k.to_string()),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Key {
            Text(String),
            Number(u64),
        }
        match Option::<Key>::deserialize(d)? {
            None => Ok(None),
            Some(Key::Number(n)) => Ok(Some(n)),
            Some(Key::Text(t)) => t.parse().map(Some).map_err(de::Error::custom),
        }
    }
}

/// A note that is empty or only whitespace is no note. Applied before an
/// operation's request is fingerprinted, so a replay compares like with like.
pub fn normalise_notes(answers: &mut [AnswerInput]) {
    for a in answers {
        if a.note.as_deref().is_some_and(|n| n.trim().is_empty()) {
            a.note = None;
        }
    }
}

/// The closing line of a person's question back about an ask.
pub const CLARIFY_TAIL: &str = "Update this ask or withdraw it if resolved.";
/// The closing line of a person's question back about a hand of words alone
/// (T-1633): the two moves its agent has.
pub const HAND_CLARIFY_TAIL: &str = "Raise the hand again to renew it, or lower it if resolved.";

/// The closing line of a question back about a proposed setup change.
pub const CHANGE_CLARIFY_TAIL: &str = "Update this proposal or withdraw it if resolved.";

/// Whether `hand` is a crown's proposed setup change (T-1573): a typed ask
/// of [`crate::proposal::KIND`] and nothing more. The proposal's body is a
/// file keyed by the hand's id, never a field here, since `AskSpec` refuses
/// unknown fields and syncs to the person's other computers.
pub fn is_change(hand: &OpenHand) -> bool {
    hand.ask.as_ref().is_some_and(|a| a.kind == crate::proposal::KIND)
}

/// The person's words, and their note on a line of its own.
fn with_note(r: &HandResponse) -> String {
    match &r.note {
        Some(note) => format!("{}\nNote: {note}", r.text),
        None => r.text.clone(),
    }
}

/// Only the same agent on the currently crowned ticket can take a reply
/// across conversations. The live seat includes a parked agent.
pub fn crown_recipient(
    board: &crate::board::Board,
    ticket: ulid::Ulid,
    h: &OpenHand,
) -> Option<Recipient> {
    if h.conversation.is_empty()
        || !board.is_crowned(ticket)
        || (is_change(h) && h.responses.last().is_some_and(|r| r.kind != "clarify"))
    {
        return None;
    }
    let s = board.live_agent(ticket)?;
    if !is_author(&h.by, s.id) || !s.state.is_live() || s.observe_only() {
        return None;
    }
    let conversation = s.kind.conversation_key(s).filter(|c| !c.is_empty())?;
    Some(Recipient { session: s.id, conversation })
}

/// Identify the answered occurrence even after renewal. Only a typed question
/// back needs the revision the asker can now edit.
pub fn compose_answer(hand: &OpenHand, r: &HandResponse) -> String {
    compose_with_proposal(hand, r, None)
}

/// Only the holding daemon has the file for a proposal clarification.
pub fn compose_with_proposal(
    hand: &OpenHand,
    r: &HandResponse,
    proposal: Option<&crate::proposal::Proposal>,
) -> String {
    use std::fmt::Write;
    // A `String` takes every write; only a `Display` that fails could refuse one.
    const TAKEN: &str = "a String takes every write";
    let h = hand.history.iter().rev().find(|old| old.revision == r.revision).unwrap_or(hand);
    let kind = h.ask.as_ref().map_or("plain", |a| a.kind.as_str());
    let previous = h.redirected(r);
    let mut out = String::new();
    if previous {
        out.push_str("From a previous conversation · ");
    }
    if is_change(h) {
        write!(out, "setup proposal {}", hand.id).expect(TAKEN);
        if r.kind != "clarify" {
            return format!("{out}\n{}", with_note(r));
        }
    } else {
        write!(out, "{kind} hand {}", hand.id).expect(TAKEN);
    }
    if r.kind == "clarify" && h.ask.is_some() {
        // Revoking a paired resend advances the hand but keeps the original response.
        write!(out, " · revision {}", h.revision).expect(TAKEN);
    }
    if previous {
        let at = crate::usage::utc_of(h.at_ms / 1000);
        write!(
            out,
            "\nRaised {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
            at.year + 1900,
            at.mon + 1,
            at.mday,
            at.hour,
            at.min,
            at.sec
        )
        .expect(TAKEN);
    }
    write!(out, "\n> {}", crate::text::scrub_lines(&h.reason).replace('\n', "\n> ")).expect(TAKEN);
    if let Some(a) = h.ask.as_ref().filter(|_| previous) {
        write!(out, "\n> Why: {}", crate::text::scrub_lines(&a.why).replace('\n', "\n> "))
            .expect(TAKEN);
        for (i, option) in a.options.iter().enumerate() {
            write!(out, "\n> {}. {}", i + 1, crate::text::scrub_text(option)).expect(TAKEN);
        }
        for (label, value) in
            [("Recommended", &a.recommend), ("Link", &a.url), ("Context", &a.context_url)]
        {
            if let Some(words) = value {
                write!(out, "\n> {label}: {}", crate::text::scrub_text(words)).expect(TAKEN);
            }
        }
        // The detail is the person's to read, never quoted to a model
        // (T-1884): the new conversation learns only that there was one.
        if h.detail_bytes > 0 {
            write!(out, "\n> Detail: {} bytes the person could open, not quoted", h.detail_bytes)
                .expect(TAKEN);
        }
    }
    if let Some(p) = proposal {
        for i in 0..p.changes.len() {
            let line = crate::text::scrub_text(&crate::proposal::line(p, i));
            write!(out, "\n> {}. {line}", i + 1).expect(TAKEN);
        }
    }
    let label = match (r.kind.as_str(), kind) {
        ("clarify", _) => "The person asks:",
        (_, "decision") => "The person chose:",
        (_, "step") => "The person reports:",
        _ => "The person answers:",
    };
    // An answer a connected assistant passed on says so, and which one
    // (T-2066): the board cannot know the person said it.
    let label = match &r.assistant {
        Some(by) => assistant_label(&by.name, kind),
        None => label.to_string(),
    };
    write!(out, "\n\n{label}\n{}", with_note(r)).expect(TAKEN);
    if r.kind == "clarify" {
        let tail = match kind {
            crate::proposal::KIND => CHANGE_CLARIFY_TAIL,
            "plain" => HAND_CLARIFY_TAIL,
            _ => CLARIFY_TAIL,
        };
        write!(out, "\n\n{tail}").expect(TAKEN);
    }
    out
}

/// The line over an answer a connected assistant passed on (T-2066): the
/// assistant by the name its dialog row wears, in the *Assistant ask*
/// sentence's words, and what of the person's it passes on.
pub fn assistant_label(name: &str, kind: &str) -> String {
    let what = match kind {
        "decision" => "choice",
        "step" => "report",
        _ => "answer",
    };
    let name = crate::text::scrub_text(name);
    match name.trim() {
        "" => format!("An assistant the person connected to this board passes on the person's {what}:"),
        name => format!(
            "{name}, an assistant the person connected to this board, passes on the person's {what}:"
        ),
    }
}

impl HandResponse {
    /// An assistant's answer the asker has (T-2066): sent, on a hand whose
    /// status says its agent took the words, or a notice acknowledged. Any
    /// other answer of an assistant's (going in, of unknown delivery) is
    /// shown to no agent.
    ///
    /// The hand's status speaks of its last response alone, so an earlier
    /// attempt (the same words before a Resend) is never confirmed by it.
    pub fn assistant_delivered(&self, hand: &OpenHand) -> bool {
        self.assistant.is_some()
            && hand.responses.last().is_some_and(|last| last.operation == self.operation)
            && match hand.status {
                HandStatus::Delivered | HandStatus::Waiting => self.sent_ms.is_some(),
                HandStatus::Acknowledged => self.kind == "acknowledge",
                _ => false,
            }
    }

    /// Whether an agent reading its own hand is shown this response: any
    /// but an assistant's that has not reached it.
    pub fn shown_to_asker(&self, hand: &OpenHand) -> bool {
        self.assistant.is_none() || self.assistant_delivered(hand)
    }
}

impl OpenHand {
    /// The hand holds an assistant's response whose words have not been
    /// confirmed with the asker (T-2066), at any place in its responses:
    /// what a ticket file holding it, open or closed, is saved past older
    /// builds for.
    pub fn assistant_unconfirmed(&self) -> bool {
        self.responses.iter().any(|r| r.assistant.is_some() && !r.assistant_delivered(self))
    }

    /// Every response of an assistant's that no one confirmed with the
    /// asker comes off the hand (T-2066): the person's own answer takes its
    /// place, or the hand is closed without it.
    pub fn drop_unconfirmed_assistant(&mut self) {
        let kept =
            self.responses.last().filter(|r| r.assistant_delivered(self)).map(|r| r.operation);
        self.details.responses.retain(|r| r.assistant.is_none() || Some(r.operation) == kept);
    }
}

/// One operation's members, in `position` order, separated by a blank line.
pub fn compose_batch<'a>(
    members: impl IntoIterator<Item = (&'a OpenHand, &'a HandResponse)>,
) -> String {
    let mut members: Vec<_> = members.into_iter().collect();
    members.sort_by_key(|(_, r)| r.position);
    members.iter().map(|(h, r)| compose_answer(h, r)).collect::<Vec<_>>().join("\n\n")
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
    /// `ask.detail` as the agent sent it (T-1884): only on
    /// `Command::AgentHandDetail`, which an older daemon refuses by name
    /// rather than ignore the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// `ask.command`, on a step hand alone (T-1884).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

/// The most bytes a hand's detail and command hold together (T-1884),
/// after line ends and tabs are normalized.
pub const DETAIL_MAX_BYTES: usize = 4096;

impl AskState {
    /// Whether this copy holds a detail or a command to show.
    pub fn has_detail(&self) -> bool {
        !self.detail.is_empty() || !self.command.is_empty()
    }

    /// This copy without the bodies; `detail_bytes` still says they were.
    pub fn drop_detail(&mut self) {
        self.detail.clear();
        self.command.clear();
        for old in &mut self.history {
            old.details.drop_detail();
        }
    }
}

/// The order closed hands are kept in: by when, then by id.
fn closed_order(c: &ClosedHand) -> (u64, &str) {
    (c.closed_ms, c.hand.id.as_str())
}

/// An operation's saved request without the digests of a detail and a
/// command (T-1884): `["ask", recipient, id, reason, edit]` with `edit`'s
/// `sha256:` values taken out. Any other request is as it was.
pub fn request_without_digests(request: &str) -> String {
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(request) else {
        return request.to_string();
    };
    let Some(edit) = v.get_mut(4).and_then(serde_json::Value::as_object_mut) else {
        return request.to_string();
    };
    let before = edit.len();
    edit.retain(|k, v| {
        !(matches!(k.as_str(), "detail" | "command")
            && v.as_str().is_some_and(|d| d.starts_with("sha256:")))
    });
    if edit.len() == before {
        return request.to_string();
    }
    v.to_string()
}

pub enum Change<'a> {
    /// `conversation` is the raising conversation, empty where unknown: a
    /// hand of its waiting on the person's question back is the one a new
    /// raise renews (T-1633).
    Raise {
        asker: Uuid,
        conversation: &'a str,
        fresh_id: &'a str,
        reason: &'a str,
    },
    Replace {
        asker: Uuid,
        id: &'a str,
        reason: &'a str,
    },
    Withdraw {
        asker: Uuid,
        id: &'a str,
    },
    Lower {
        id: &'a str,
        person: &'a str,
    },
    Archive {
        by: &'a str,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Added,
    AlreadyOpen {
        id: String,
        age_secs: u64,
    },
    /// A hand waiting on its agent after the person's question back, raised
    /// again: back to the person under its id, as the latest (T-1633).
    Renewed {
        id: String,
    },
    Replaced,
    Closed,
    Archived,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    EmptyReason,
    /// Longer than `board::RAISE_REASON_MAX_BYTES` (T-2164): cut, its end
    /// would be lost with nobody told.
    LongReason {
        bytes: usize,
    },
    UnknownHand,
    NotAsker,
    AlreadyHasWords {
        id: String,
    },
    Full {
        oldest: String,
    },
}

/// The most hands open for the person on one ticket, across every asker.
pub const MAX_OPEN: usize = 9;
/// The closures a ticket keeps, newest last, across every asker.
pub const MAX_CLOSED: usize = 16;
/// `ClosedHand::closed_by` of an ask its agent received the answer to
/// (T-1661): the person's answer closed it, on whichever computer.
pub const ANSWERED: &str = "answered";
/// A completed proposal explicitly retired by the person.
pub const DISMISSED: &str = "dismissed";

/// A hand's place in raise order where only its clock and id are known (a
/// closed row has left the open list): the clock, then a migrated v7 hand
/// (`legacy…`, which predates every native hand on its ticket), then the
/// id, which the daemon mints in order.
pub fn raise_order(at_ms: u64, id: &str) -> (u64, bool, &str) {
    (at_ms, !id.starts_with("legacy"), id)
}

/// One message of the person's answers as the asking conversation got it
/// (T-1607): the delivered words' key (`crownact::words_key`) and when they
/// went, and what a page shows in their place, the person's own words and
/// notes. The ticket page and the phone (T-1610) read it alike.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Delivered {
    pub key: u64,
    pub sent_ms: u64,
    pub shown: String,
}

/// How far a delivered answer's prompt may sit from its dispatch and still
/// be it: the record is dated when the agent took the words.
pub const DELIVERED_BEFORE_MS: u64 = 5_000;
pub const DELIVERED_AFTER_MS: u64 = 6 * 60 * 60 * 1000;

/// The answers `session` was sent from a ticket's hands, open and closed
/// (T-1607), one per message, each member's words and its note in position
/// order. A question back is its question alone: the quote the daemon added
/// is the agent's, not the person's.
pub fn delivered_to(open: &[OpenHand], closed: &[ClosedHand], session: Uuid) -> Vec<Delivered> {
    // One message per operation: two operations that sent the same words
    // (a resent question, two equal step reports) are two prompts.
    let mut sent: Vec<(u64, Uuid, u64, usize, String)> = Vec::new();
    let hands = open
        .iter()
        .chain(closed.iter().map(|c| &c.hand))
        .flat_map(|h| std::iter::once(h).chain(h.history.iter()));
    for h in hands {
        for r in &h.responses {
            let (Some(key), Some(ms)) = (r.wire_key, r.sent_ms) else { continue };
            if r.recipient.as_ref().is_none_or(|dest| dest.session != session) {
                continue;
            }
            if !sent.iter().any(|(_, op, _, p, _)| *op == r.operation && *p == r.position) {
                sent.push((ms, r.operation, key, r.position, with_note(r)));
            }
        }
    }
    sent.sort_by_key(|(ms, op, _, p, _)| (*ms, *op, *p));
    let mut out: Vec<(Uuid, Delivered)> = Vec::new();
    for (ms, op, key, _, words) in sent {
        match out.iter_mut().find(|(o, _)| *o == op) {
            Some((_, d)) => {
                d.shown.push('\n');
                d.shown.push_str(&words);
            }
            None => out.push((op, Delivered { key, sent_ms: ms, shown: words })),
        }
    }
    out.into_iter().map(|(_, d)| d).collect()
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
        let mut hand = self.open_hands.remove(index);
        // Closed history holds an assistant's words only where the asker
        // has them (T-2066): a hand lowered at an unknown delivery leaves
        // with its record and without the words.
        hand.drop_unconfirmed_assistant();
        self.closed_hands.push(ClosedHand { hand, closed_by, closed_ms: now_ms });
        if self.closed_hands.iter().filter(|h| h.hand.ask.is_none()).count() > MAX_CLOSED {
            // Which is oldest goes by when, then by id, as a merge of two
            // computers' copies orders them (T-1884), so both keep the same.
            let oldest_plain = self
                .closed_hands
                .iter()
                .enumerate()
                .filter(|(_, c)| c.hand.ask.is_none())
                .min_by_key(|&(_, c)| closed_order(c))
                .map(|(i, _)| i);
            if let Some(i) = oldest_plain {
                self.closed_hands.remove(i);
            }
        }
        // Detail is kept on the newest closed hands alone (T-1884): an older
        // one keeps its words, answers and receipts.
        let newest = self.newest_closed();
        for (i, old) in self.closed_hands.iter_mut().enumerate() {
            if !newest.contains(&i) {
                old.hand.details.drop_detail();
            }
        }
    }

    /// The places of the newest `MAX_CLOSED` closed hands, newest by
    /// `(closed_ms, id)`: the ones that keep their detail.
    fn newest_closed(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.closed_hands.len()).collect();
        order.sort_by(|&a, &b| {
            closed_order(&self.closed_hands[b]).cmp(&closed_order(&self.closed_hands[a]))
        });
        order.truncate(MAX_CLOSED);
        order
    }

    /// These hands without any detail or command body (T-1884): what leaves
    /// this computer, in a snapshot or the seat's synced copy.
    pub fn without_detail(&self) -> PersonHands {
        let mut out = self.clone();
        out.drop_detail();
        // The digests a request holds of a body are this computer's, for
        // its own replays: nothing a sibling compares (T-1884).
        for h in out.open_hands.iter_mut().chain(out.closed_hands.iter_mut().map(|c| &mut c.hand)) {
            for op in &mut h.details.operations {
                op.request = request_without_digests(&op.request);
            }
        }
        out
    }

    pub fn drop_detail(&mut self) {
        for h in self.open_hands.iter_mut().chain(self.closed_hands.iter_mut().map(|c| &mut c.hand))
        {
            h.details.drop_detail();
        }
    }

    /// A merged copy given back the bodies this computer holds (T-1884): to
    /// a hand of the same id whose copy came without them and names the
    /// same ask (`detail_id`), whatever its revision. A copy that cannot
    /// show it is the same ask gets none, and reads as detail this computer
    /// does not hold.
    pub fn restore_detail(&mut self, from: &PersonHands) {
        let mine: Vec<&OpenHand> = from
            .open_hands
            .iter()
            .chain(from.closed_hands.iter().map(|c| &c.hand))
            .flat_map(|h| std::iter::once(h).chain(h.history.iter()))
            .filter(|h| h.has_detail() && !h.detail_id.is_empty())
            .collect();
        let give = |h: &mut OpenHand| {
            if h.has_detail() || h.detail_id.is_empty() {
                return;
            }
            if let Some(m) = mine.iter().find(|m| m.id == h.id && m.detail_id == h.detail_id) {
                h.details.detail.clone_from(&m.detail);
                h.details.command.clone_from(&m.command);
            }
        };
        // This computer's requests, digests and all, by operation.
        let requests: std::collections::HashMap<Uuid, &str> = from
            .open_hands
            .iter()
            .chain(from.closed_hands.iter().map(|c| &c.hand))
            .flat_map(|h| h.operations.iter())
            .map(|op| (op.operation, op.request.as_str()))
            .collect();
        let restore = |h: &mut OpenHand| {
            give(h);
            for old in &mut h.details.history {
                give(old);
            }
            for op in &mut h.details.operations {
                if let Some(mine) = requests.get(&op.operation) {
                    if request_without_digests(mine) == op.request {
                        op.request = (*mine).to_string();
                    }
                }
            }
        };
        for h in &mut self.open_hands {
            restore(h);
        }
        for i in self.newest_closed() {
            restore(&mut self.closed_hands[i].hand);
        }
    }

    /// Closes every ask whose answer its agent has received (T-1661): a
    /// `delivered` decision, question or step leaves the open list, the
    /// answer kept on the closed hand, closed by [`ANSWERED`]. An applied
    /// proposal stays open (its Apply is undone from it), and a question
    /// back leaves its hand `waiting`, never `delivered`. Whether any closed.
    pub fn close_answered(&mut self, now_ms: u64) -> bool {
        let mut closed = false;
        while let Some(i) = self.open_hands.iter().position(|h| {
            h.status == HandStatus::Delivered
                && (!is_change(h)
                    || h.responses
                        .last()
                        .is_some_and(|r| matches!(r.kind.as_str(), "undone" | "rejected")))
        }) {
            self.close(i, ANSWERED.into(), now_ms);
            closed = true;
        }
        closed
    }

    /// The asker's hand of words alone waiting on it after the person's
    /// question back, in `conversation`: the one whose question was queued
    /// last, then the newest (T-1633).
    pub fn waiting_for(&self, asker: Uuid, conversation: &str) -> Option<usize> {
        let by = author(asker);
        (0..self.open_hands.len())
            .filter(|&i| {
                let h = &self.open_hands[i];
                h.ask.is_none()
                    && h.by == by
                    && h.waiting()
                    && !conversation.is_empty()
                    && h.conversation == conversation
            })
            .max_by_key(|&i| {
                let h = &self.open_hands[i];
                (h.responses.last().map_or(0, |r| r.queued_ms), h.at_ms, i)
            })
    }

    /// Renews the hand at `index` that waited on its agent (T-1633): what
    /// the person saw goes to its history as an earlier occurrence, and it
    /// becomes the latest raise, at the end of raise order, its next
    /// revision. Returns its new index. Its words, ask and status are the
    /// caller's to set.
    pub fn renew(&mut self, index: usize, now_ms: u64) -> usize {
        let mut h = self.open_hands.remove(index);
        let mut old = h.clone();
        // The occurrence is the revision the person saw before sending.
        if let Some(r) = old.responses.last() {
            old.details.revision = r.revision;
        }
        old.details.responses.clear();
        old.details.history.clear();
        old.details.operations.clear();
        // An earlier version keeps its question, why and choices (T-1884).
        old.details.drop_detail();
        h.details.history.push(old);
        h.at_ms = now_ms.max(h.at_ms.saturating_add(1));
        h.details.occurrence = None;
        h.details.revision += 1;
        self.open_hands.push(h);
        self.open_hands.len() - 1
    }

    /// As many hands wait on the person as one ticket holds.
    pub fn full(&self) -> bool {
        self.open_hands.iter().filter(|h| h.needs_person()).count() >= MAX_OPEN
    }

    /// Refused while as many hands wait on the person as one ticket holds.
    fn room(&self) -> Result<(), Refusal> {
        if self.full() {
            return Err(Refusal::Full { oldest: self.open_hands[0].id.clone() });
        }
        Ok(())
    }

    /// A hand waiting on its asker raised again: renewed with `reason`, back
    /// to the person (T-1633).
    fn renew_raised(
        &mut self,
        index: usize,
        reason: String,
        now_ms: u64,
    ) -> Result<Outcome, Refusal> {
        self.room()?;
        let at = self.renew(index, now_ms);
        let h = &mut self.open_hands[at];
        h.reason = reason;
        h.details.status = HandStatus::Unset;
        Ok(Outcome::Renewed { id: h.id.clone() })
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
    let words = |raw: &str| {
        let whole = crate::text::nonblank(&crate::text::scrub_cells(raw, false))
            .ok_or(Refusal::EmptyReason)?;
        match whole.len() {
            0..=crate::board::RAISE_REASON_MAX_BYTES => Ok(whole),
            bytes => Err(Refusal::LongReason { bytes }),
        }
    };
    match event {
        Change::Raise { asker, conversation, fresh_id, reason } => {
            let reason = words(reason)?;
            let by = author(asker);
            // The same words open, or a hand waiting on this asker after the
            // person's question back: that hand, renewed if it waited.
            let same = hands
                .open_hands
                .iter()
                .position(|h| h.ask.is_none() && h.by == by && h.reason == reason);
            let renew = match same {
                Some(i) if !hands.open_hands[i].waiting() => None,
                Some(i) => Some(i),
                None => hands.waiting_for(asker, conversation),
            };
            if let Some(i) = renew {
                return hands.renew_raised(i, reason, now_ms);
            }
            if let Some(h) = same.map(|i| &hands.open_hands[i]) {
                return Ok(Outcome::AlreadyOpen {
                    id: h.id.clone(),
                    age_secs: age_secs(h.at_ms, now_ms),
                });
            }
            hands.room()?;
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
            // A hand waiting on its asker comes back to the person, renewed
            // with its new words (T-1633).
            if hands.open_hands[index].waiting() {
                return hands.renew_raised(index, reason, now_ms);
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
            let mut v = serde_json::json!({"id": h.id, "reason": h.reason, "age_secs": age_secs(h.at_ms, now_ms)});
            // A hand the person asked about waits on its asker (T-1633).
            if !h.status.is_empty() {
                v["status"] = h.status.as_str().into();
            }
            v
        })
        .collect()
}

#[cfg(test)]
mod phase1_contract;

#[cfg(test)]
mod clarify_hands;

/// T-1780: a hand saved before the forge gate went, with both links, a
/// full target and the `stale` status only that gate set, still loads and
/// saves as it was.
#[cfg(test)]
mod legacy_forge_hands {
    use super::*;

    #[test]
    fn a_saved_hand_with_a_target_and_a_context_link_loads_and_saves_unchanged() {
        let text = r#"
[[open_hands]]
id = "h1"
by = "agent:00000000-0000-0000-0000-000000000001"
at_ms = 5
reason = "May I merge MR !42?"
revision = 2
status = "stale"

[open_hands.ask]
kind = "decision"
why = "CI passed."
options = ["Merge at abababababababababababababababababababab", "Hold"]
url = "https://git.example/shop/-/merge_requests/42"
context_url = "https://git.example/shop/-/pipelines/7"

[open_hands.ask.forge_target]
forge = "gitlab"
project = "shop"
number = 42
head_oid = "abababababababababababababababababababab"
action = "release"
grant = "Merge at abababababababababababababababababababab"
run = 7
environment = "staging"
"#;
        let hands: PersonHands = toml::from_str(text).unwrap();
        let h = &hands.open_hands[0];
        assert_eq!(h.status, "stale");
        let ask = h.ask.as_ref().unwrap();
        assert_eq!(ask.context_url.as_deref(), Some("https://git.example/shop/-/pipelines/7"));
        let f = ask.forge_target.as_ref().unwrap();
        assert_eq!(
            (f.forge.as_str(), f.project.as_str(), f.number, f.action.as_str()),
            ("gitlab", "shop", 42, "release")
        );
        assert_eq!((f.run, f.environment.as_deref()), (Some(7), Some("staging")));
        assert_eq!(f.grant.as_deref(), Some(ask.options[0].as_str()));
        let saved = toml::to_string(&hands).unwrap();
        assert_eq!(toml::from_str::<PersonHands>(&saved).unwrap(), hands, "{saved}");
        assert_eq!(
            toml::to_string(&toml::from_str::<PersonHands>(&saved).unwrap()).unwrap(),
            saved
        );
    }
}

/// T-1606: the bytes an asking agent receives, composed from the person's own
/// words alone, and older files without the new fields.
#[cfg(test)]
mod compose_tests {
    use super::*;

    fn hand(reason: &str, revision: u64) -> OpenHand {
        let ask = AskSpec {
            kind: "decision".into(),
            why: String::new(),
            options: vec!["Matte".into()],
            url: None,
            context_url: None,
            recommend: None,
            forge_target: None,
        };
        OpenHand {
            id: "h".into(),
            reason: reason.into(),
            details: AskState { revision, ask: Some(ask), ..Default::default() },
            ..Default::default()
        }
    }

    /// T-1633: a hand of words alone asked about tells its agent its two
    /// moves, raised again or lowered; an ask keeps its own tail.
    #[test]
    fn a_clarify_on_a_hand_of_words_alone_names_raising_it_again() {
        let mut plain = hand("Ship to the shop or the warehouse?", 0);
        plain.details.ask = None;
        assert_eq!(
            compose_answer(&plain, &response("clarify", "Over 20 kg?", None, 0, 0)),
            "plain hand h\n> Ship to the shop or the warehouse?\n\nThe person asks:\nOver 20 kg?\n\n\
             Raise the hand again to renew it, or lower it if resolved."
        );
    }
    fn response(
        kind: &str,
        text: &str,
        note: Option<&str>,
        revision: u64,
        position: usize,
    ) -> HandResponse {
        HandResponse {
            paired: None,
            assistant: None,
            kind: kind.into(),
            text: text.into(),
            revision,
            operation: Uuid::nil(),
            recipient: None,
            position,
            queued_ms: 0,
            frame: None,
            pane: None,
            note: note.map(Into::into),
            wire_key: None,
            sent_ms: None,
        }
    }

    /// T-2066: a hand's status confirms its last response alone. An
    /// assistant's earlier attempt is never shown to the asker, a hand that
    /// holds one is past older builds wherever it lies, and closing a hand
    /// leaves the unconfirmed words behind.
    #[test]
    fn an_assistants_words_are_confirmed_per_attempt_and_never_closed_unconfirmed() {
        let by =
            |op: u128| AssistantHandOrigin { operation: Uuid::from_u128(op), ..Default::default() };
        let attempt = |op: u128, assistant: bool| {
            let mut r = response("answer", "Matte", None, 1, 0);
            (r.operation, r.sent_ms) = (Uuid::from_u128(op), Some(7));
            r.assistant = assistant.then(|| by(op));
            r
        };
        // Two attempts of an assistant's, then the person's own, delivered.
        let mut h = hand("Which stock?", 2);
        h.details.responses = vec![attempt(1, true), attempt(2, true), attempt(3, false)];
        h.details.status = HandStatus::Delivered;
        assert!(!h.responses[0].shown_to_asker(&h) && !h.responses[1].shown_to_asker(&h));
        assert!(h.responses[2].shown_to_asker(&h));
        assert!(h.assistant_unconfirmed(), "an earlier attempt counts, under any status");
        // The last attempt delivered is the one confirmed.
        h.details.responses.pop();
        assert!(!h.responses[0].shown_to_asker(&h) && h.responses[1].shown_to_asker(&h));
        // Closed at an unknown delivery: the record goes, the words do not.
        let mut hands = PersonHands::default();
        h.details.status = HandStatus::DeliveryUnknown;
        hands.open_hands.push(h.clone());
        hands.close(0, "local".into(), 9);
        assert!(hands.closed_hands[0].hand.responses.is_empty());
        assert!(!hands.closed_hands[0].hand.assistant_unconfirmed());
        // Closed delivered: the confirmed attempt stays, the earlier one goes.
        h.details.status = HandStatus::Delivered;
        hands.open_hands.push(h);
        hands.close(0, ANSWERED.into(), 9);
        let kept = &hands.closed_hands[1].hand.responses;
        assert_eq!(kept.iter().map(|r| r.operation).collect::<Vec<_>>(), [Uuid::from_u128(2)]);
    }

    #[test]
    fn identical_options_name_the_hand_even_when_reasons_match() {
        for (id, reason) in [("a", "Send to Nevo?"), ("b", "Send to Maya?"), ("c", "Send to Maya?")]
        {
            let mut h = hand(reason, 2);
            h.id = id.into();
            h.details.ask.as_mut().unwrap().options =
                vec!["Send it as written".into(), "Hold".into()];
            assert_eq!(
                compose_answer(&h, &response("answer", "Send it as written", None, 1, 0)),
                format!("decision hand {id}\n> {reason}\n\nThe person chose:\nSend it as written")
            );
        }
    }

    #[test]
    fn a_clarify_quotes_every_line_of_the_answered_occurrence() {
        let mut renewed = hand("Which stock, matte or gloss?", 3);
        let mut old = hand("Which stock?\r\nThe proof is due \u{1b}Friday.", 1);
        old.at_ms = 1000;
        old.details.conversation = "old".into();
        old.details.ask.as_mut().unwrap().why = "Paper".into();
        renewed.details.ask.as_mut().unwrap().kind = "question".into();
        renewed.details.history.push(old);
        let mut r = response("clarify", "Why Friday?\nIs Monday late?", None, 1, 0);
        let head = "decision hand h · revision 1";
        let reason = "> Which stock?\n> The proof is due Friday.";
        let body = "The person asks:\nWhy Friday?\nIs Monday late?\n\nUpdate this ask or withdraw it if resolved.";
        assert_eq!(compose_answer(&renewed, &r), format!("{head}\n{reason}\n\n{body}"));
        r.recipient = Some(Recipient { session: Uuid::nil(), conversation: "new".into() });
        assert_eq!(compose_answer(&renewed, &r), format!("From a previous conversation · {head}\nRaised 1970-01-01 00:00:01 UTC\n{reason}\n> Why: Paper\n> 1. Matte\n\n{body}"));
        assert!(compose_answer(&renewed, &response("clarify", "And now?", None, 3, 0))
            .contains("> Which stock, matte or gloss?"));
    }

    #[test]
    fn a_batch_separates_multiline_answers_in_position_order() {
        let (a, mut b) = (hand("Stock?", 2), hand("Ink?", 2));
        b.id = "b".into();
        b.details.ask.as_mut().unwrap().kind = "question".into();
        let (ra, rb) = (
            response("answer", "Matte", Some("Soft touch."), 1, 1),
            response("answer", "Black\nand blue", None, 1, 0),
        );
        assert_eq!(compose_batch([(&a, &ra), (&b, &rb)]), "question hand b\n> Ink?\n\nThe person answers:\nBlack\nand blue\n\ndecision hand h\n> Stock?\n\nThe person chose:\nMatte\nNote: Soft touch.");
    }

    #[test]
    fn whitespace_notes_are_no_note() {
        let mut answers = vec![
            AnswerInput {
                id: "a".into(),
                revision: 1,
                kind: "answer".into(),
                text: "x".into(),
                note: Some(" \t ".into()),
            },
            AnswerInput {
                id: "b".into(),
                revision: 1,
                kind: "answer".into(),
                text: "y".into(),
                note: Some("".into()),
            },
            AnswerInput {
                id: "c".into(),
                revision: 1,
                kind: "answer".into(),
                text: "z".into(),
                note: Some(" kept ".into()),
            },
        ];
        normalise_notes(&mut answers);
        assert_eq!(answers[0].note, None);
        assert_eq!(answers[1].note, None);
        assert_eq!(answers[2].note.as_deref(), Some(" kept "));
        let wire = serde_json::to_value(&answers[0]).unwrap();
        assert!(wire.get("note").is_none(), "no note is omitted from the wire: {wire}");
    }

    #[test]
    fn a_full_width_wire_key_survives_the_ticket_file() {
        let mut r = response("answer", "Matte", None, 1, 0);
        r.wire_key = Some(u64::MAX - 7);
        r.sent_ms = Some(1_796_000_000_000);
        let text = toml::to_string(&r).unwrap();
        assert_eq!(toml::from_str::<HandResponse>(&text).unwrap(), r, "{text}");
        let json = serde_json::to_value(&r).unwrap();
        assert_eq!(serde_json::from_value::<HandResponse>(json).unwrap(), r);
        let number: HandResponse =
            serde_json::from_value(serde_json::json!({"wire_key": 42})).unwrap();
        assert_eq!(number.wire_key, Some(42));
    }

    #[test]
    fn older_files_without_note_or_dispatch_stamps_still_load() {
        let old: HandResponse = serde_json::from_value(serde_json::json!({
            "kind":"answer","text":"Matte","revision":1,
            "operation":"00000000-0000-0000-0000-000000000000","position":0,"queued_ms":5
        }))
        .unwrap();
        assert_eq!((old.note, old.wire_key, old.sent_ms), (None, None, None));
        let input: AnswerInput = serde_json::from_value(
            serde_json::json!({"id":"a","revision":1,"kind":"answer","text":"Matte"}),
        )
        .unwrap();
        assert_eq!(input.note, None);
        let hands: PersonHands = serde_json::from_value(serde_json::json!({
            "open_hands":[{"id":"a","by":"agent:x","at_ms":1,"reason":"Stock?",
                "ask":{"kind":"decision","why":"w","options":["Matte"]},"revision":2,
                "responses":[{"kind":"answer","text":"Matte","revision":1}]}]
        }))
        .unwrap();
        assert_eq!(hands.open_hands[0].responses[0].note, None);
    }

    #[test]
    fn dismissible_proposal_includes_not_sent_committed_outcomes() {
        let mut h = OpenHand {
            id: "01H".into(),
            by: "agent:x".into(),
            at_ms: 1,
            reason: "Set up QA".into(),
            details: AskState {
                ask: Some(AskSpec {
                    kind: crate::proposal::KIND.into(),
                    why: "w".into(),
                    options: vec![],
                    url: None,
                    context_url: None,
                    recommend: None,
                    forge_target: None,
                }),
                revision: 2,
                ..Default::default()
            },
        };
        for kind in ["applied", "rejected", "undone"] {
            h.details.responses = vec![response(kind, "done", None, 1, 0)];
            h.details.status = "not_sent".into();
            assert!(h.dismissible_proposal(), "{kind} at not_sent");
            h.details.status = "delivery_unknown".into();
            assert!(!h.dismissible_proposal(), "{kind} at delivery_unknown");
        }
        h.details.responses = vec![response("clarify", "why?", None, 1, 0)];
        h.details.status = "not_sent".into();
        assert!(!h.dismissible_proposal());
    }
}

#[cfg(test)]
mod detail_tests {
    //! T-1884: a hand's detail stays on this computer and out of every
    //! model's words; its size is said where the body is not.
    use super::*;

    const BODY: &str = "EVIDENCE-7f3a";

    fn detailed(id: &str, revision: u64) -> OpenHand {
        OpenHand {
            id: id.into(),
            reason: "Ship?".into(),
            details: AskState {
                revision,
                ask: Some(AskSpec {
                    kind: "step".into(),
                    why: "Run it.".into(),
                    options: vec![],
                    url: None,
                    context_url: None,
                    recommend: None,
                    forge_target: None,
                }),
                detail: BODY.into(),
                command: "make".into(),
                detail_bytes: (BODY.len() + 4) as u64,
                detail_id: format!("{id}-ask"),
                conversation: "old".into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn a_redirected_answer_says_there_was_detail_and_never_quotes_it() {
        let h = detailed("h", 1);
        let mut r = HandResponse {
            paired: None,
            assistant: None,
            kind: "clarify".into(),
            text: "Which gate?".into(),
            revision: 1,
            operation: Uuid::nil(),
            recipient: None,
            position: 0,
            queued_ms: 0,
            frame: None,
            pane: None,
            note: None,
            wire_key: None,
            sent_ms: None,
        };
        r.recipient = Some(Recipient { session: Uuid::nil(), conversation: "new".into() });
        let words = compose_answer(&h, &r);
        assert!(words.starts_with("From a previous conversation"), "{words}");
        assert!(
            words.contains("\n> Detail: 17 bytes the person could open, not quoted"),
            "{words}"
        );
        assert!(!words.contains(BODY) && !words.contains("make"), "{words}");
        // Same conversation: neither the detail nor the line.
        r.recipient = Some(Recipient { session: Uuid::nil(), conversation: "old".into() });
        let words = compose_answer(&h, &r);
        assert!(!words.contains("Detail") && !words.contains(BODY), "{words}");
    }

    #[test]
    fn a_copy_without_detail_keeps_the_size_and_gets_its_own_bodies_back_by_its_ask() {
        let mut hands = PersonHands {
            open_hands: vec![detailed("a", 1), detailed("b", 2)],
            closed_hands: vec![],
        };
        hands.open_hands[1].details.history.push(detailed("b", 1));
        let stripped = hands.without_detail();
        let json = serde_json::to_string(&stripped).unwrap();
        assert!(!json.contains(BODY) && !json.contains("\"make\""), "{json}");
        assert!(stripped.open_hands.iter().all(|h| h.detail_bytes == 17 && !h.has_detail()));
        assert!(stripped.open_hands.iter().all(|h| !h.detail_id.is_empty()), "which ask goes");
        // Merged from another computer: a answered there (revision 2, the
        // same ask); b reworded there (another ask); c from an older copy
        // that cannot say which ask it is.
        let mut merged = stripped;
        merged.open_hands[0].details.revision = 2;
        merged.open_hands[1].details.detail_id = "b-reworded".into();
        merged.open_hands[1].details.history[0].details.detail_id = "b-ask".into();
        let mut c = detailed("c", 1);
        c.details.drop_detail();
        c.details.detail_id.clear();
        merged.open_hands.push(c);
        let mut mine = hands.clone();
        mine.open_hands.push(detailed("c", 1));
        merged.restore_detail(&mine);
        assert_eq!(merged.open_hands[0].detail, BODY, "a reply's revision keeps it");
        assert!(!merged.open_hands[1].has_detail(), "never another ask's detail");
        assert_eq!(merged.open_hands[1].history[0].command, "make", "its earlier ask's, kept");
        assert!(!merged.open_hands[2].has_detail(), "none where the ask cannot be shown");
    }

    #[test]
    fn closing_past_sixteen_drops_the_oldest_closed_detail_and_a_renewal_its_history_s() {
        let mut hands = PersonHands::default();
        for i in 0..(MAX_CLOSED + 2) {
            hands.open_hands.push(detailed(&format!("h{i}"), 1));
            hands.close(0, "person".into(), i as u64);
        }
        let had: Vec<bool> = hands.closed_hands.iter().map(|c| c.hand.has_detail()).collect();
        assert_eq!(had.iter().filter(|k| !**k).count(), 2, "{had:?}");
        assert!(!had[0] && !had[1] && had[2..].iter().all(|k| *k), "{had:?}");
        assert!(hands.closed_hands.iter().all(|c| c.hand.detail_bytes == 17));
    }

    /// Closed hands keep their detail by the merge's order, `(closed_ms, id)`,
    /// not by arrival: two closed in one millisecond, `b` then `a`, and the
    /// one past sixteen is `a`'s on this computer as on a merged copy.
    #[test]
    fn closed_detail_is_kept_in_the_order_a_merge_keeps() {
        let mut hands = PersonHands::default();
        for (id, ms) in [("b", 1), ("a", 1)] {
            hands.open_hands.push(detailed(id, 1));
            hands.close(0, "person".into(), ms);
        }
        for i in 0..(MAX_CLOSED - 1) {
            hands.open_hands.push(detailed(&format!("h{i:02}"), 1));
            hands.close(0, "person".into(), 2 + i as u64);
        }
        let order: Vec<_> =
            hands.closed_hands.iter().map(|c| (c.closed_ms, c.hand.id.clone())).collect();
        assert_eq!(order[..2], [(1, "b".into()), (1, "a".into())], "listed as they closed");
        let has =
            |id: &str| hands.closed_hands.iter().any(|c| c.hand.id == id && c.hand.has_detail());
        assert!(!has("a") && has("b"), "{order:?}");
    }

    /// An older build reads a hand of this one: its fields are optional and
    /// none of the hand's types refuses one it does not know.
    #[test]
    fn a_hand_with_detail_reads_where_its_fields_are_unknown() {
        let mut v = serde_json::to_value(detailed("h", 1)).unwrap();
        v["a_later_field"] = serde_json::json!("x");
        let back: OpenHand = serde_json::from_value(v).unwrap();
        assert_eq!(back.detail, BODY);
        let old: OpenHand = serde_json::from_value(serde_json::json!({
            "id":"h","by":"agent:x","at_ms":1,"reason":"Ship?","revision":1,
            "ask":{"kind":"step","why":"Run it."}}))
        .unwrap();
        assert!(!old.has_detail() && old.detail_bytes == 0);
        let none = serde_json::to_value(&old).unwrap();
        for key in ["detail", "command", "detail_bytes"] {
            assert!(none.get(key).is_none(), "a hand without detail writes no {key}");
        }
    }
}
