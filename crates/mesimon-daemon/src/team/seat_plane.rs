//! The seat plane's rules (T-1612 D2), with no I/O: what a sibling's
//! presence says about who holds a ticket, and how two computers' copies of
//! a ticket's hands become one.
//!
//! A computer holds a ticket while it has a session record or a worktree for
//! it ("owned"). A lid closed on it changes nothing: its last presence still
//! lists the ticket, only quiet, so it reads asleep, and the ticket stays its
//! own until a newer presence leaves the ticket out or the computer leaves
//! the seat.
use mesimon_core::board::Raised;
use mesimon_core::person_hand::{HandStatus, OpenHand, PersonHands};
use mesimon_core::team::{HelperMarks, SharedSeatHands, SharedSeatPresence, SharedSeatRun};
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
/// sync (`local_changed`). The helpers' marks are [`merge_marks`]'s.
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
        helper_marks: local.helper_marks.clone(),
    }
}

/// Each computer's statement of its helpers' marks on one ticket, by device
/// id hex (T-2032). A session runs on one computer, which alone raises and
/// lowers its mark, so each entry has one author and the rest carry it.
pub type SeatMarks = BTreeMap<String, HelperMarks>;

/// Computer `me` states `mine`. Nothing changes, and nothing is counted, while
/// its last statement says the same; one that never had a mark states none.
pub fn state_marks(all: &mut SeatMarks, me: &str, mine: Vec<Raised>) {
    let last = all.get(me);
    if last.map_or(mine.is_empty(), |l| l.marks == mine) {
        return;
    }
    let n = last.map_or(0, |l| l.n).saturating_add(1);
    all.insert(me.to_owned(), HelperMarks { n, marks: mine });
}

/// Take from `theirs` every statement later than the one held. A computer it
/// leaves out keeps the one it has: the sibling had not heard it. Whatever
/// order copies meet in, every computer ends with the same.
pub fn merge_marks(all: &mut SeatMarks, theirs: &SeatMarks) {
    let order = |m: &HelperMarks| (m.n, serde_json::to_string(&m.marks).unwrap_or_default());
    for (host, t) in theirs {
        if all.get(host).is_none_or(|m| order(t) > order(m)) {
            all.insert(host.clone(), t.clone());
        }
    }
}

/// The marks a ticket shows: `mine`, what each of the seat's other computers
/// last stated of its own, and of the `unclaimed` those none of these has.
pub fn shown_marks(
    all: &SeatMarks,
    mine: Vec<Raised>,
    unclaimed: Vec<Raised>,
    sibling: impl Fn(&str) -> bool,
) -> Vec<Raised> {
    let mut out = mine;
    let theirs = all.iter().filter(|(host, _)| sibling(host)).flat_map(|(_, m)| &m.marks);
    for r in theirs.chain(&unclaimed) {
        if !out.iter().any(|o| o.by == r.by) {
            out.push(r.clone());
        }
    }
    Raised::sort(&mut out);
    out
}

/// How much a run says of its ticket: the most pressing of a ticket's
/// sessions is the one its presence shows (T-2032).
pub fn severity(state: &str) -> u8 {
    match state {
        "needs_you" => 4,
        "working" => 3,
        "idle" => 2,
        "asleep" => 1,
        _ => 0,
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
            helper_marks: BTreeMap::new(),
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
mod helper_tests {
    use super::*;

    fn mark(by: &str, reason: &str) -> Raised {
        Raised { at: "@1".into(), by: by.into(), reason: reason.into(), for_crown: true }
    }

    /// One computer of the seat: its own marks and what it holds of all.
    #[derive(Clone)]
    struct Host(&'static str, Vec<Raised>, SeatMarks);

    impl Host {
        fn set(&mut self, mine: &[Raised]) {
            self.1 = mine.to_vec();
            state_marks(&mut self.2, self.0, self.1.clone());
        }
        fn take(&mut self, theirs: &SeatMarks) {
            merge_marks(&mut self.2, theirs);
            state_marks(&mut self.2, self.0, self.1.clone());
        }
        fn shows(&self) -> Vec<String> {
            let shown = shown_marks(&self.2, self.1.clone(), Vec::new(), |h| h != self.0);
            shown.into_iter().map(|r| r.reason).collect()
        }
    }

    fn hosts() -> [Host; 3] {
        ["a", "b", "c"].map(|h| Host(h, Vec::new(), SeatMarks::new()))
    }

    #[test]
    fn a_third_computers_snapshot_neither_erases_nor_revives_a_mark() {
        let [mut a, mut b, mut c] = hosts();
        let (ask_a, ask_b) = (mark("agent:a", "a asks"), mark("agent:b", "b asks"));
        c.set(&[mark("agent:c", "c asks")]);
        let before = c.2.clone(); // C has heard of neither other.
        a.set(std::slice::from_ref(&ask_a));
        b.set(std::slice::from_ref(&ask_b));
        a.take(&b.2);
        a.take(&before);
        assert_eq!(a.shows(), ["a asks", "b asks", "c asks"], "left out is not taken down");

        // B lowers its own; C still carries the older copy of it.
        c.take(&a.2);
        b.take(&c.2);
        b.set(&[]);
        a.take(&b.2);
        assert_eq!(a.shows(), ["a asks", "c asks"]);
        a.take(&c.2);
        assert_eq!(a.shows(), ["a asks", "c asks"], "an older copy brings nothing back");
        // Raised again, reworded: the newest statement, whichever text sorts first.
        b.set(&[mark("agent:b", "a later word")]);
        c.take(&b.2);
        a.take(&c.2);
        assert_eq!(a.shows(), ["a asks", "a later word", "c asks"], "told through C");
    }

    #[test]
    fn copies_meet_in_any_order_and_end_the_same() {
        let [mut a, mut b, mut c] = hosts();
        a.set(&[mark("agent:a", "1")]);
        b.set(&[mark("agent:b", "2")]);
        b.set(&[]);
        c.set(&[mark("agent:c", "3")]);
        let copies = [a.2.clone(), b.2.clone(), c.2.clone()];
        let mut ends: Vec<SeatMarks> = Vec::new();
        for order in [[0, 1, 2], [2, 1, 0], [1, 2, 0]] {
            let mut all = SeatMarks::new();
            order.iter().for_each(|&i: &usize| merge_marks(&mut all, &copies[i]));
            ends.push(all);
        }
        assert!(ends.iter().all(|e| *e == ends[0]) && ends[0].len() == 3);
    }

    #[test]
    fn a_computer_that_lost_its_count_still_speaks_for_its_own() {
        let [mut a, mut b, _] = hosts();
        a.set(&[mark("agent:a", "one")]);
        a.set(&[mark("agent:a", "two")]);
        b.take(&a.2);
        a = Host("a", Vec::new(), SeatMarks::new()); // `team.json` was made anew.
        a.take(&b.2);
        assert!(a.shows().is_empty());
        b.take(&a.2);
        assert!(b.shows().is_empty(), "its lowering is later than what B held");
        // An unchanged statement is not a new one, and none up is not said unasked.
        let held = a.2.clone();
        a.set(&[]);
        assert_eq!(a.2, held);
        b.set(&[]);
        assert!(!b.2.contains_key("b"));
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
            helper_marks: BTreeMap::new(),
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
