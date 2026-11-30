//! A shared board's ticket keys (T-1619, B5 with A4): pure rules, no I/O.
//!
//! A ticket's canonical number, once known on a computer, never changes
//! there. One owner computer alone mints `T-<n>` past the board's counter
//! with no round trip; with two or more, a number is reserved on the board
//! record by compare-and-swap and published on the ticket, and the ticket is
//! renamed only when the relay accepts that record. Until then the ticket is
//! `P-<ulid8>`, a key every computer derives from its id, which keeps
//! resolving after the ticket is promoted.
use mesimon_core::board::KEY_PREFIX;
use std::collections::{BTreeMap, BTreeSet};

/// The most an owner's board record may move the key counter at once: a
/// larger jump is refused, and the seat's lowest owner republishes its own.
pub const MAX_KEY_BATCH: u64 = 64;

/// The highest ticket number a board takes (T-1627): a record naming one
/// past it is refused, and allocation ends there rather than wrap or spin.
pub const MAX_KEY_NUMBER: u64 = u32::MAX as u64;

/// The number a `T-<n>` key names, within the board's range (T-1627).
pub fn canonical_number(key: &str) -> Option<u64> {
    key.strip_prefix(KEY_PREFIX).and_then(|n| n.parse().ok()).filter(|n| accepts_canonical(*n))
}

pub fn canonical_key(n: u64) -> String {
    format!("{KEY_PREFIX}{n}")
}

/// Whether a board record moving the counter from `prev` to `next` is one
/// to accept: never backwards, at most [`MAX_KEY_BATCH`] at once, any first
/// value. A record with no counter (`0`, an older build's) moves nothing.
pub fn accepts_next_key(prev: u64, next: u64) -> bool {
    next == 0
        || (next <= MAX_KEY_NUMBER
            && (prev == 0 || (next >= prev && next - prev <= MAX_KEY_BATCH)))
}

/// Whether an owner's ticket record naming number `k` may be learned and
/// move the counter (T-1627): within the board's range, so no number an
/// owner names leaves the counter where allocation cannot go on.
pub fn accepts_canonical(k: u64) -> bool {
    k > 0 && k <= MAX_KEY_NUMBER
}

/// The first number past `after` that `taken` does not hold; `None` once
/// past [`MAX_KEY_NUMBER`] (T-1627): exhaustion is said, never a spin.
pub fn pick_number(after: u64, taken: impl Fn(u64) -> bool) -> Option<u64> {
    let mut n = after.checked_add(1)?;
    while n <= MAX_KEY_NUMBER {
        if !taken(n) {
            return Some(n);
        }
        n += 1;
    }
    None
}

/// The lowest of the seat's owner computers by device id: the one that
/// heals what an outsider wrote and promotes a teammate's tickets.
pub fn leader<'a>(owners: impl IntoIterator<Item = &'a String>) -> Option<&'a str> {
    owners.into_iter().map(String::as_str).min()
}

/// One ticket's key change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rekey {
    pub ticket: ulid::Ulid,
    pub from: String,
    pub to: String,
}

/// The renames that can run together: none lands on a key another ticket
/// keeps, and no two land on one key. A rename onto a key that another
/// rename in the set vacates is kept: the store moves every source aside
/// first (two phases), so `T-3 → T-7` and `T-7 → T-9` both run.
pub fn plan(mut moves: Vec<Rekey>, keys: &BTreeSet<String>) -> Vec<Rekey> {
    moves.retain(|m| m.from != m.to);
    moves.sort_by(|a, b| a.ticket.cmp(&b.ticket));
    let mut by_target: BTreeMap<String, usize> = BTreeMap::new();
    moves.retain(|m| {
        let n = by_target.entry(m.to.clone()).or_default();
        *n += 1;
        *n == 1
    });
    loop {
        let vacated: BTreeSet<&str> = moves.iter().map(|m| m.from.as_str()).collect();
        let before = moves.len();
        let kept: Vec<Rekey> = moves
            .iter()
            .filter(|m| !keys.contains(&m.to) || vacated.contains(m.to.as_str()))
            .cloned()
            .collect();
        moves = kept;
        if moves.len() == before {
            return moves;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rekey(n: u128, from: &str, to: &str) -> Rekey {
        Rekey { ticket: ulid::Ulid(n), from: from.into(), to: to.into() }
    }

    #[test]
    fn the_counter_moves_forward_in_bounded_steps() {
        assert!(accepts_next_key(0, 900), "a first counter is any number");
        assert!(accepts_next_key(10, 10) && accepts_next_key(10, 74));
        assert!(!accepts_next_key(10, 75), "past the batch");
        assert!(!accepts_next_key(10, 9), "never backwards");
        assert!(accepts_next_key(10, 0), "an older build's record moves nothing");
        assert_eq!(canonical_number("T-12"), Some(12));
        assert_eq!(canonical_number("T-0"), None);
        assert_eq!(canonical_number("P-3hvtrs8y"), None);
        assert_eq!(pick_number(4, |n| n == 5 || n == 6), Some(7));
        assert!(!accepts_next_key(0, u64::MAX), "past the board's range");
    }

    /// ASTRA (T-1627): an owner's number past the range or far past the
    /// counter is refused, and a counter at the end allocates nothing,
    /// never spins.
    #[test]
    fn allocation_is_checked_and_ends_at_the_range() {
        assert_eq!(pick_number(u64::MAX, |_| true), None);
        assert_eq!(pick_number(MAX_KEY_NUMBER, |_| false), None);
        assert_eq!(pick_number(MAX_KEY_NUMBER - 1, |n| n == MAX_KEY_NUMBER), None);
        assert!(accepts_canonical(900) && accepts_canonical(MAX_KEY_NUMBER));
        assert!(!accepts_canonical(MAX_KEY_NUMBER + 1) && !accepts_canonical(u64::MAX));
        assert!(!accepts_canonical(0));
        // A key past the range names no number (cold review of T-1627).
        assert_eq!(canonical_number(&format!("T-{MAX_KEY_NUMBER}")), Some(MAX_KEY_NUMBER));
        assert_eq!(canonical_number(&format!("T-{}", MAX_KEY_NUMBER + 1)), None);
        assert_eq!(canonical_number(&format!("T-{}", u64::MAX)), None);
    }

    #[test]
    fn a_rename_chain_runs_in_two_phases_and_a_kept_key_blocks_only_its_own() {
        let keys: BTreeSet<String> = ["T-3", "T-7", "T-8"].into_iter().map(String::from).collect();
        // T-3 → T-7 meets the local T-7, which itself moves to T-9.
        let chain = plan(vec![rekey(1, "T-3", "T-7"), rekey(2, "T-7", "T-9")], &keys);
        assert_eq!(chain.len(), 2);
        // T-8 stays (a session holds it): the rename onto it waits, and so
        // does the one onto the key that rename would have vacated.
        let blocked = plan(vec![rekey(1, "T-3", "T-8"), rekey(2, "P-abcdefgh", "T-3")], &keys);
        assert!(blocked.is_empty(), "{blocked:?}");
        // Two onto one: the first ticket's alone.
        let twice = plan(vec![rekey(2, "P-b", "T-20"), rekey(1, "P-a", "T-20")], &keys);
        assert_eq!(twice, vec![rekey(1, "P-a", "T-20")]);
    }

    #[test]
    fn the_leader_is_the_lowest_owner() {
        let owners = ["bb".to_string(), "aa".to_string(), "cc".to_string()];
        assert_eq!(leader(&owners), Some("aa"));
        assert_eq!(leader(&Vec::<String>::new()), None);
    }
}
