//! The seat plane's rules (T-1612 D2), with no I/O: what a sibling's
//! presence says about who holds a ticket, and how two computers' copies of
//! a ticket's hands become one.
//!
//! A computer holds a ticket while it has a session record or a worktree for
//! it ("owned"). A lid closed on it changes nothing: its last presence still
//! lists the ticket, only quiet, so it reads asleep, and the ticket stays its
//! own until a newer presence leaves the ticket out or the computer leaves
//! the seat.
use mesimon_core::person_hand::{OpenHand, PersonHands};
use mesimon_core::team::{SharedSeatHands, SharedSeatPresence, SharedSeatRun};
use std::collections::BTreeMap;

/// A presence older than this reads asleep.
pub const AWAKE_MS: u64 = 90_000;
/// While any of its sessions runs, a computer writes its presence this often.
pub const HEARTBEAT_MS: u64 = 30_000;
/// The most tickets one presence lists, and the most bytes a hands object
/// or the crown doc may take on the wire.
pub const MAX_RUNS: usize = 256;
pub const MAX_OBJECT_BYTES: usize = 32 * 1024;

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The computer wrote its presence in the last 90 seconds. A clock ahead of
/// this one's reads awake, never as a presence from the future that would
/// hold a ticket forever: ownership never depends on being awake.
pub fn awake(p: &SharedSeatPresence, now: u64) -> bool {
    now.saturating_sub(p.at_ms) <= awake_ms()
}

/// [`HEARTBEAT_MS`], or a third of a shorter awake window: three beats
/// fit in it whatever it is.
pub fn heartbeat_ms() -> u64 {
    HEARTBEAT_MS.min(awake_ms() / 3)
}

/// [`AWAKE_MS`], or `MESIMON_SEAT_AWAKE_MS` for an e2e that closes a lid
/// without waiting a minute and a half.
pub fn awake_ms() -> u64 {
    static MS: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *MS.get_or_init(|| {
        std::env::var("MESIMON_SEAT_AWAKE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(AWAKE_MS)
    })
}

/// What presence a sibling's ticket reads in: running or asleep.
pub fn state_word(awake: bool) -> &'static str {
    if awake {
        "running"
    } else {
        "asleep"
    }
}

/// A ticket's sibling owner, by its latest presence: the first, by device
/// id, of `siblings` whose presence lists the ticket as owned.
pub fn owner_of<'a>(
    presence: &'a BTreeMap<String, SharedSeatPresence>,
    siblings: impl Fn(&str) -> bool,
    ticket: ulid::Ulid,
) -> Option<&'a SharedSeatPresence> {
    presence
        .iter()
        .filter(|(id, _)| siblings(id))
        .map(|(_, p)| p)
        .find(|p| p.tickets.iter().any(|r| r.ticket == ticket && r.owned()))
}

/// A presence's runs in one order, capped, for a digest that moves only
/// when what the computer holds moves.
pub fn normalise_runs(mut runs: Vec<SharedSeatRun>) -> Vec<SharedSeatRun> {
    runs.sort_by_key(|r| r.ticket);
    runs.dedup_by_key(|r| r.ticket);
    runs.truncate(MAX_RUNS);
    runs
}

/// How far a hand's delivery got: a later step never goes back to an
/// earlier one when two computers' copies meet.
fn status_rank(status: &str) -> u8 {
    match status {
        "" | "open" | "unsafe_input" | "asker_unavailable" => 0,
        "queued" => 1,
        "sending" => 2,
        "stale" | "delivery_unknown" => 3,
        _ => 4,
    }
}

fn hand_order(h: &OpenHand) -> (u64, usize, u64, u8) {
    let last = h.responses.last().map_or(0, |r| r.queued_ms);
    (h.revision, h.responses.len(), last, status_rank(&h.status))
}

/// Two computers' copies of one ticket's hands, made one: every hand either
/// knows, closed where either closed it, and for a hand open on both the
/// copy that got further (its revision, its answers, its newest answer,
/// then its delivery); a tie keeps this computer's. The crown's raised hand
/// is the sibling's unless this computer changed its own since the last
/// sync (`local_changed`).
pub fn merge_hands(
    local: &SharedSeatHands,
    remote: &SharedSeatHands,
    local_changed: bool,
) -> SharedSeatHands {
    let mut closed = local.hands.closed_hands.clone();
    for c in &remote.hands.closed_hands {
        if !closed.iter().any(|o| o.hand.id == c.hand.id) {
            closed.push(c.clone());
        }
    }
    closed.sort_by_key(|c| (c.closed_ms, c.hand.id.clone()));
    let is_closed = |id: &str| closed.iter().any(|c| c.hand.id == id);
    let mut open: Vec<OpenHand> = Vec::new();
    for h in local.hands.open_hands.iter().chain(&remote.hands.open_hands) {
        if is_closed(&h.id) {
            continue;
        }
        match open.iter_mut().find(|o| o.id == h.id) {
            Some(o) if hand_order(h) > hand_order(o) => *o = h.clone(),
            Some(_) => {}
            None => open.push(h.clone()),
        }
    }
    // Raise order: by when, then by id (ids are minted in order).
    open.sort_by(|a, b| (a.at_ms, &a.id).cmp(&(b.at_ms, &b.id)));
    let raised = if local_changed { local.raised.clone() } else { remote.raised.clone() };
    SharedSeatHands {
        ticket: local.ticket,
        hands: PersonHands { open_hands: open, closed_hands: closed },
        raised,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesimon_core::person_hand::{AskState, ClosedHand};

    fn hand(id: &str, at_ms: u64, revision: u64, status: &str) -> OpenHand {
        OpenHand {
            id: id.into(),
            by: "agent:x".into(),
            at_ms,
            reason: "why".into(),
            details: AskState { revision, status: status.into(), ..Default::default() },
        }
    }

    fn hands(open: Vec<OpenHand>, closed: Vec<ClosedHand>) -> SharedSeatHands {
        SharedSeatHands {
            ticket: ulid::Ulid::nil(),
            hands: PersonHands { open_hands: open, closed_hands: closed },
            raised: None,
        }
    }

    #[test]
    fn a_hand_answered_on_a_sibling_wins_over_the_asker_s_open_copy() {
        let asker = hands(vec![hand("a", 1, 0, "open")], vec![]);
        let answered = hands(vec![hand("a", 1, 1, "queued")], vec![]);
        let merged = merge_hands(&asker, &answered, true);
        assert_eq!(merged.hands.open_hands[0].status, "queued");
        // And the asker's delivery, further along at the same revision,
        // is never put back to queued by the answering computer's copy.
        let sending = hands(vec![hand("a", 1, 1, "sending")], vec![]);
        let merged = merge_hands(&answered, &sending, true);
        assert_eq!(merged.hands.open_hands[0].status, "sending");
        let merged = merge_hands(&sending, &answered, false);
        assert_eq!(merged.hands.open_hands[0].status, "sending");
    }

    #[test]
    fn a_hand_closed_on_either_computer_stays_closed_and_new_ones_join() {
        let closed =
            ClosedHand { hand: hand("a", 1, 0, ""), closed_by: "local".into(), closed_ms: 5 };
        let here = hands(vec![hand("a", 1, 0, ""), hand("c", 3, 0, "")], vec![]);
        let there = hands(vec![hand("b", 2, 0, "")], vec![closed]);
        let merged = merge_hands(&here, &there, false);
        let ids: Vec<&str> = merged.hands.open_hands.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["b", "c"]);
        assert_eq!(merged.hands.closed_hands.len(), 1);
        assert_eq!(merge_hands(&there, &here, false).hands, merged.hands, "either way round");
    }

    #[test]
    fn a_lid_closed_on_the_owner_keeps_its_ticket_asleep() {
        let ticket = ulid::Ulid::new();
        let p = SharedSeatPresence {
            host: "aa".into(),
            display_name: "Studio".into(),
            at_ms: 1_000,
            tickets: vec![SharedSeatRun {
                ticket,
                state: "asleep".into(),
                has_session: true,
                has_worktree: false,
            }],
        };
        let mut all = BTreeMap::new();
        all.insert("aa".to_string(), p);
        let owner = owner_of(&all, |_| true, ticket).unwrap();
        assert!(!awake(owner, 1_000 + AWAKE_MS + 1), "quiet past 90 s");
        assert!(awake(owner, 1_000 + AWAKE_MS));
        assert!(owner_of(&all, |id| id != "aa", ticket).is_none(), "a computer left the seat");
        assert!(owner_of(&all, |_| true, ulid::Ulid::new()).is_none());
    }
}
