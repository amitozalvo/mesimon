//! Where an open hand stands (T-1952): one name per stored word, so the
//! places that decide what may be done with a hand match on a variant and
//! never spell the word. The words on disk, in a snapshot, in seat sync and
//! on the phone are the ones they always were.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum HandStatus {
    /// No word: a hand of words alone the person has not asked about, and a
    /// hand saved before statuses were.
    #[default]
    Unset,
    Open,
    Queued,
    Sending,
    Waiting,
    Delivered,
    DeliveryUnknown,
    UnsafeInput,
    AskerUnavailable,
    /// Only read: the forge gate that set it went with T-1780.
    Stale,
    NotSent,
    Withdrawn,
    Cancelled,
    Acknowledged,
    /// A word this build does not know, kept byte for byte: a newer build on
    /// another of the person's computers wrote it. It matches no known
    /// status, so nothing is offered or admitted on it. Built only by
    /// `From<&str>` and `From<String>`, so it never holds a known word or
    /// the empty one: `as_str`, `is_empty` and `==` cannot disagree.
    Other(Unknown),
}

/// A status word this build does not know. Only this module makes one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Unknown(String);

impl HandStatus {
    /// The stored word. `Unset` is the empty string, which no file holds.
    pub fn as_str(&self) -> &str {
        match self {
            HandStatus::Unset => "",
            HandStatus::Open => "open",
            HandStatus::Queued => "queued",
            HandStatus::Sending => "sending",
            HandStatus::Waiting => "waiting",
            HandStatus::Delivered => "delivered",
            HandStatus::DeliveryUnknown => "delivery_unknown",
            HandStatus::UnsafeInput => "unsafe_input",
            HandStatus::AskerUnavailable => "asker_unavailable",
            HandStatus::Stale => "stale",
            HandStatus::NotSent => "not_sent",
            HandStatus::Withdrawn => "withdrawn",
            HandStatus::Cancelled => "cancelled",
            HandStatus::Acknowledged => "acknowledged",
            HandStatus::Other(word) => &word.0,
        }
    }

    /// Whether no word is stored: what a saved hand leaves out.
    pub fn is_empty(&self) -> bool {
        *self == HandStatus::Unset
    }
}

impl From<&str> for HandStatus {
    fn from(word: &str) -> Self {
        match word {
            "" => HandStatus::Unset,
            "open" => HandStatus::Open,
            "queued" => HandStatus::Queued,
            "sending" => HandStatus::Sending,
            "waiting" => HandStatus::Waiting,
            "delivered" => HandStatus::Delivered,
            "delivery_unknown" => HandStatus::DeliveryUnknown,
            "unsafe_input" => HandStatus::UnsafeInput,
            "asker_unavailable" => HandStatus::AskerUnavailable,
            "stale" => HandStatus::Stale,
            "not_sent" => HandStatus::NotSent,
            "withdrawn" => HandStatus::Withdrawn,
            "cancelled" => HandStatus::Cancelled,
            "acknowledged" => HandStatus::Acknowledged,
            other => HandStatus::Other(Unknown(other.to_owned())),
        }
    }
}

impl From<String> for HandStatus {
    fn from(word: String) -> Self {
        match HandStatus::from(word.as_str()) {
            // Keep the allocation an unknown word arrived in.
            HandStatus::Other(_) => HandStatus::Other(Unknown(word)),
            known => known,
        }
    }
}

impl From<HandStatus> for String {
    fn from(status: HandStatus) -> Self {
        match status {
            HandStatus::Other(word) => word.0,
            known => known.as_str().to_owned(),
        }
    }
}

/// A status against its stored word, for a test's `assert_eq!(h.status,
/// "queued")`. Product code matches on the variant.
impl PartialEq<&str> for HandStatus {
    fn eq(&self, word: &&str) -> bool {
        self.as_str() == *word
    }
}

impl PartialEq<str> for HandStatus {
    fn eq(&self, word: &str) -> bool {
        self.as_str() == word
    }
}

impl std::fmt::Display for HandStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::HandStatus;
    use crate::person_hand::OpenHand;

    /// Every variant but `Other`, so a variant added without its word fails
    /// here (`word_of` has no wildcard arm).
    const KNOWN: [HandStatus; 14] = [
        HandStatus::Unset,
        HandStatus::Open,
        HandStatus::Queued,
        HandStatus::Sending,
        HandStatus::Waiting,
        HandStatus::Delivered,
        HandStatus::DeliveryUnknown,
        HandStatus::UnsafeInput,
        HandStatus::AskerUnavailable,
        HandStatus::Stale,
        HandStatus::NotSent,
        HandStatus::Withdrawn,
        HandStatus::Cancelled,
        HandStatus::Acknowledged,
    ];

    /// The words as they were spelled before the enum, written out a second
    /// time on purpose: `as_str` and `From` are checked against this list,
    /// not against each other.
    fn word_of(status: &HandStatus) -> &'static str {
        match status {
            HandStatus::Unset => "",
            HandStatus::Open => "open",
            HandStatus::Queued => "queued",
            HandStatus::Sending => "sending",
            HandStatus::Waiting => "waiting",
            HandStatus::Delivered => "delivered",
            HandStatus::DeliveryUnknown => "delivery_unknown",
            HandStatus::UnsafeInput => "unsafe_input",
            HandStatus::AskerUnavailable => "asker_unavailable",
            HandStatus::Stale => "stale",
            HandStatus::NotSent => "not_sent",
            HandStatus::Withdrawn => "withdrawn",
            HandStatus::Cancelled => "cancelled",
            HandStatus::Acknowledged => "acknowledged",
            HandStatus::Other(_) => unreachable!("KNOWN holds no unknown word"),
        }
    }

    #[test]
    fn every_status_keeps_its_stored_word() {
        for status in &KNOWN {
            let word = word_of(status);
            assert_eq!(status.as_str(), word);
            assert!(*status == word && *status == *word, "{word:?}");
            assert_eq!(&HandStatus::from(word), status, "{word:?}");
            assert_eq!(&HandStatus::from(word.to_owned()), status, "{word:?}");
            assert_eq!(String::from(status.clone()), word);
            assert_eq!(status.to_string(), word);
            assert_eq!(status.is_empty(), word.is_empty());
        }
        let words: std::collections::BTreeSet<_> = KNOWN.iter().map(word_of).collect();
        assert_eq!(words.len(), KNOWN.len(), "two statuses share a word");
    }

    fn hand(status: &str) -> OpenHand {
        let mut h = OpenHand { id: "h1".into(), by: "agent:x".into(), ..Default::default() };
        h.details.status = status.into();
        h.details.revision = 3;
        h
    }

    /// The ticket file and the wire hold the word they always held, for
    /// every status: the hand's TOML and JSON are those of the same hand
    /// with a plain string in `status`'s place, and load back equal.
    #[test]
    fn a_hand_is_stored_and_sent_with_the_word_it_always_had() {
        for status in &KNOWN {
            let word = word_of(status);
            let h = hand(word);
            assert_eq!(&h.details.status, status);

            let json = serde_json::to_value(&h).unwrap();
            let toml = toml::to_string(&h).unwrap();
            if word.is_empty() {
                assert!(json.get("status").is_none(), "{json}");
                assert!(!toml.contains("status"), "{toml}");
            } else {
                assert_eq!(json["status"], word);
                assert!(toml.contains(&format!("status = \"{word}\"\n")), "{toml}");
            }
            assert_eq!(serde_json::from_value::<OpenHand>(json).unwrap(), h);
            assert_eq!(toml::from_str::<OpenHand>(&toml).unwrap(), h);
        }
    }

    /// A word a newer build wrote survives a load and a save byte for byte,
    /// in the ticket file and on the wire, and is no status this build knows.
    #[test]
    fn an_unknown_word_round_trips_byte_for_byte_and_is_no_known_status() {
        for word in ["held_for_review", "Open", "open ", " ", "délivré"] {
            let status = HandStatus::from(word);
            assert!(matches!(status, HandStatus::Other(_)), "{word:?}");
            assert_eq!(status.as_str(), word);
            assert!(!KNOWN.contains(&status));
            assert!(!status.is_empty());

            let toml = format!("id = \"h1\"\nstatus = {}\n", toml::Value::String(word.into()));
            let loaded: OpenHand = toml::from_str(&toml).unwrap();
            assert_eq!(loaded.details.status.as_str(), word);
            let saved = toml::to_string(&loaded).unwrap();
            assert_eq!(toml::from_str::<OpenHand>(&saved).unwrap(), loaded);
            assert!(saved.contains(&format!("status = {}", toml::Value::String(word.into()))));

            let json = serde_json::json!({ "id": "h1", "status": word });
            let loaded: OpenHand = serde_json::from_value(json).unwrap();
            assert_eq!(serde_json::to_value(&loaded).unwrap()["status"], word);
        }
    }

    /// A status that is not a string is refused, as it was when the field
    /// was a `String`.
    #[test]
    fn a_status_that_is_not_a_word_is_refused() {
        let json = serde_json::json!({ "id": "h1", "status": 7 });
        assert!(serde_json::from_value::<OpenHand>(json).is_err());
        assert!(toml::from_str::<OpenHand>("id = \"h1\"\nstatus = 7\n").is_err());
    }
}
