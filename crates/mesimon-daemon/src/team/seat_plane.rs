//! The seat plane's rules (T-1612 D2), with no I/O: what a sibling's
//! presence says about who holds a ticket, and how two computers' copies of
//! a ticket's hands become one.
//!
//! A computer holds a ticket while it has a session record or a worktree for
//! it ("owned"). A lid closed on it changes nothing: its last presence still
//! lists the ticket, only quiet, so it reads asleep, and the ticket stays its
//! own until a newer presence leaves the ticket out or the computer leaves
//! the seat.
use mesimon_core::person_hand::{HandStatus, OpenHand, PersonHands};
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

pub use mesimon_core::clock::now_ms;

/// The computer wrote its presence in the last 90 seconds. A clock ahead of
/// this one's reads awake, never as a presence from the future that would
/// hold a ticket forever: ownership never depends on being awake.
pub fn awake(p: &SharedSeatPresence, now: u64) -> bool {
    now.saturating_sub(p.at_ms) <= awake_ms()
}

/// [`HEARTBEAT_MS`], or a third of a shorter awake window: three beats
/// fit in it whatever it is.
pub fn heartbeat_ms() -> u64 {
    HEARTBEAT_MS.min(awake_ms() / 3).max(250)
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

/// A ticket's holder among `siblings`, by their latest presence: of every
/// one whose presence lists the ticket as owned, the latest to begin holding
/// it (`since_ms`, then the device id), unless `mine` (when this computer
/// began holding it, where it does) is later still. A quiet presence holds
/// as a fresh one does.
pub fn owner_of<'a>(
    presence: &'a BTreeMap<String, SharedSeatPresence>,
    siblings: impl Fn(&str) -> bool,
    ticket: ulid::Ulid,
    mine: Option<(u64, &str)>,
) -> Option<&'a SharedSeatPresence> {
    let (since, p) = presence
        .iter()
        .filter(|(id, _)| siblings(id))
        .filter_map(|(id, p)| {
            let r = p.tickets.iter().find(|r| r.ticket == ticket && r.owned())?;
            Some(((r.since_ms, id.as_str()), p))
        })
        .max_by(|a, b| a.0.cmp(&b.0))?;
    match mine {
        Some(m) if m >= since => None,
        _ => Some(p),
    }
}

/// Whether a computer holds more tickets than one presence lists
/// (T-1627): the presence then says `overflow`, and a sibling refuses every
/// start rather than miss a ticket the cap left out.
pub fn overflows(runs: &[SharedSeatRun]) -> bool {
    let tickets: std::collections::BTreeSet<ulid::Ulid> = runs.iter().map(|r| r.ticket).collect();
    tickets.len() > MAX_RUNS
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
fn status_rank(status: &HandStatus) -> u8 {
    match status {
        HandStatus::Unset | HandStatus::Open => 0,
        HandStatus::Queued => 1,
        HandStatus::Sending => 2,
        // A delivery judged at the asker's end: never put back to queued
        // by the answering computer's older copy.
        HandStatus::Stale
        | HandStatus::DeliveryUnknown
        | HandStatus::AskerUnavailable
        | HandStatus::UnsafeInput => 3,
        // A word a newer build wrote ranks with the settled ones, as any
        // word this function did not name always has.
        HandStatus::Waiting
        | HandStatus::Delivered
        | HandStatus::NotSent
        | HandStatus::Withdrawn
        | HandStatus::Cancelled
        | HandStatus::Acknowledged
        | HandStatus::Other(_) => 4,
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
            overflow: false,
            tickets: vec![SharedSeatRun {
                ticket,
                state: "asleep".into(),
                has_session: true,
                has_worktree: false,
                since_ms: 500,
            }],
        };
        let mut all = BTreeMap::new();
        all.insert("aa".to_string(), p);
        let owner = owner_of(&all, |_| true, ticket, None).unwrap();
        assert!(!awake(owner, 1_000 + AWAKE_MS + 1), "quiet past 90 s");
        assert!(awake(owner, 1_000 + AWAKE_MS));
        assert!(
            owner_of(&all, |id| id != "aa", ticket, None).is_none(),
            "a computer left the seat"
        );
        assert!(owner_of(&all, |_| true, ulid::Ulid::new(), None).is_none());
    }
}

#[cfg(test)]
mod review_tests {
    use super::*;
    use mesimon_core::person_hand::AskState;

    fn copy(status: &str) -> SharedSeatHands {
        SharedSeatHands {
            ticket: ulid::Ulid::nil(),
            hands: PersonHands {
                open_hands: vec![OpenHand {
                    id: "a".into(),
                    details: AskState { revision: 1, status: status.into(), ..Default::default() },
                    ..Default::default()
                }],
                closed_hands: vec![],
            },
            raised: None,
        }
    }

    /// A verdict the asker's computer reached (unavailable, unsafe words) is
    /// never put back to queued by the answering computer's copy.
    #[test]
    fn the_asker_s_verdict_outranks_a_queued_copy() {
        for verdict in ["asker_unavailable", "unsafe_input"] {
            let merged = merge_hands(&copy("queued"), &copy(verdict), true);
            assert_eq!(merged.hands.open_hands[0].status, verdict);
            let merged = merge_hands(&copy(verdict), &copy("queued"), false);
            assert_eq!(merged.hands.open_hands[0].status, verdict);
        }
    }

    /// Of two holders the later is the owner, this computer included.
    #[test]
    fn the_later_holder_owns_a_ticket_held_twice() {
        let t = ulid::Ulid::new();
        let run = |since_ms| SharedSeatRun {
            ticket: t,
            state: "asleep".into(),
            has_session: true,
            has_worktree: false,
            since_ms,
        };
        let mut all = BTreeMap::new();
        for (id, since) in [("aa", 100), ("bb", 200)] {
            all.insert(
                id.to_string(),
                SharedSeatPresence {
                    host: id.into(),
                    tickets: vec![run(since)],
                    ..Default::default()
                },
            );
        }
        assert_eq!(owner_of(&all, |_| true, t, None).unwrap().host, "bb");
        assert_eq!(owner_of(&all, |_| true, t, Some((150, "cc"))).unwrap().host, "bb");
        assert!(owner_of(&all, |_| true, t, Some((300, "cc"))).is_none(), "this one is later");
        assert!(heartbeat_ms() >= 250);
    }
}
