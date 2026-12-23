use serde::{Deserialize, Serialize};

/// Who is asking. D32c invariant 1: every mutation carries a principal.
/// The enum stays open for v0.2 (`member:<id>`, `guest`).
///
/// The three inhabitants are three *different* answers to "why did the board
/// change", and keeping them apart is load-bearing (T-84). Before MCP,
/// `automove` borrowed `Agent`, which was the only principal that could stand
/// for "not the human". Once an agent can ask for a move itself, the two must
/// be told apart — otherwise `authorize()` cannot restrict one without
/// breaking the other, the activity feed cannot say who moved a card, and the
/// ping-pong guard has nothing to compare.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Principal {
    /// The local user, on the machine the daemon runs on.
    Local,
    /// Authenticated owner device; only minted by Mesophon on the writer.
    Paired { device: String, grant: String },
    /// An agent session asking over MCP, identified by the mesimon-minted
    /// session UUID. Never used for work the daemon does on a session's
    /// behalf — that is `Automation`.
    Agent { session: uuid::Uuid },
    /// The daemon's own rules acting without anyone asking: `automove` today,
    /// column on-enter actions in M5. `rule` names the rule for the feed.
    Automation { rule: String },
    /// A person on another machine, editing a shared board (T-215). Minted
    /// only by the daemon's own sync when it applies a record the relay
    /// delivered and the record's signature verified against the member
    /// list; a client that sends it over the wire is refused. `member` is
    /// the display name the relay holds for the signing device.
    Remote { member: String },
    /// Another board's daemon on this machine (T-733), asking this board's
    /// crown on its own crown's behalf. `board` is that repository's
    /// canonical path, the file `links.toml` spells; the receiving daemon
    /// admits it only while a person has linked the two boards, and only
    /// for the one command that puts words on its crown's card. A same-uid
    /// client could dress up as one, which is the boundary every socket
    /// client already stands at.
    Peer { board: String },
    /// A connected assistant (T-2047): a model in someone else's cloud
    /// reading this board through the relay. Never a person. Minted only by
    /// the daemon, afresh from the grant `assistants.json` holds at that
    /// moment, for every live request and every collected letter, so a
    /// switch turned off or a revoke applies to the very next one; a client
    /// that sends it over the socket is refused. `assistant` is the id the
    /// Mac minted at pairing, which a saved author keeps after unpairing;
    /// `notes` and `starts` are the grant's switches as they stood then.
    Assistant {
        assistant: String,
        grant: String,
        name: String,
        /// May read descriptions, notes and agents' latest lines.
        notes: bool,
        /// May start agents: a ticket's empty seat, in its own worktree.
        starts: bool,
        /// May send words to the board's crown and read its answers
        /// (T-2062).
        #[serde(default)]
        crown: bool,
        /// May read the open hands the crown's own session raised and give
        /// one the person's answer (T-2066).
        #[serde(default)]
        hands: bool,
    },
}

impl Principal {
    /// Did a human ask for this? `Local` is a person pressing a key here and
    /// `Remote` is a person pressing one elsewhere. The ping-pong guard and
    /// the flap fuse restrain everything else.
    pub fn is_human(&self) -> bool {
        matches!(self, Principal::Local | Principal::Remote { .. } | Principal::Paired { .. })
    }

    /// The feed's actor word. Stable strings — the activity log is read by
    /// eye and grepped in tests.
    pub fn actor(&self) -> &str {
        match self {
            Principal::Local => "local",
            Principal::Paired { .. } => "paired",
            Principal::Agent { .. } => "agent",
            Principal::Automation { .. } => "automation",
            Principal::Remote { .. } => "remote",
            Principal::Peer { .. } => "peer",
            Principal::Assistant { .. } => "assistant",
        }
    }

    /// Who wrote a note (`NoteMeta::created_by` / `edited_by`): docs/13's
    /// `origin` vocabulary — `local` for a person, `agent:<session-uuid>` for
    /// an agent. The session id travels INSIDE the word so the file outlives
    /// the session record it names, and a reader that only wants "a person
    /// or an agent" still gets it from the prefix.
    pub fn note_author(&self) -> String {
        match self {
            Principal::Local => "local".into(),
            Principal::Paired { device, .. } => format!("device:{device}"),
            Principal::Agent { session } => format!("agent:{session}"),
            Principal::Automation { rule } => format!("automation:{rule}"),
            Principal::Remote { member } => format!("member:{member}"),
            Principal::Peer { board } => format!("peer:{board}"),
            Principal::Assistant { assistant, .. } => format!("assistant:{assistant}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_is_human() {
        assert!(Principal::Local.is_human());
        assert!(Principal::Remote { member: "Dana".into() }.is_human());
        assert!(!Principal::Agent { session: uuid::Uuid::nil() }.is_human());
        assert!(!Principal::Automation { rule: "automove".into() }.is_human());
    }

    #[test]
    fn an_assistant_is_never_a_person() {
        let a = Principal::Assistant {
            assistant: "01A".into(),
            grant: "g".into(),
            name: "Claude".into(),
            notes: true,
            starts: true,
            crown: true,
            hands: true,
        };
        assert!(!a.is_human());
        assert_eq!(a.actor(), "assistant");
        // The author word carries the id, never the display name: the name
        // is looked up, so a renamed or unpaired assistant cannot forge one.
        assert_eq!(a.note_author(), "assistant:01A");
    }

    #[test]
    fn actors_are_stable_words() {
        assert_eq!(Principal::Local.actor(), "local");
        assert_eq!(Principal::Agent { session: uuid::Uuid::nil() }.actor(), "agent");
        assert_eq!(Principal::Automation { rule: "automove".into() }.actor(), "automation");
        assert_eq!(Principal::Remote { member: "Dana".into() }.actor(), "remote");
        assert_eq!(Principal::Remote { member: "Dana".into() }.note_author(), "member:Dana");
    }

    #[test]
    fn note_authors_carry_the_session() {
        assert_eq!(Principal::Local.note_author(), "local");
        assert_eq!(
            Principal::Agent { session: uuid::Uuid::nil() }.note_author(),
            "agent:00000000-0000-0000-0000-000000000000"
        );
    }

    #[test]
    fn round_trips_on_the_wire() {
        for p in [
            Principal::Local,
            Principal::Agent { session: uuid::Uuid::nil() },
            Principal::Automation { rule: "automove".into() },
            Principal::Remote { member: "Dana".into() },
        ] {
            let s = serde_json::to_string(&p).unwrap();
            assert_eq!(serde_json::from_str::<Principal>(&s).unwrap(), p);
        }
    }
}
