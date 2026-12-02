//! Fractional indexing (LexoRank-style) over base-62 strings (D30).
//! Keys sort lexicographically; `between(a, b)` returns a key strictly between
//! `a` and `b`. Empty string means "no bound" on either side.

const DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

fn idx(c: u8) -> usize {
    // A byte off the alphabet reads as the lowest digit (T-838): an `order`
    // comes off disk unchecked, and a hand-edited `ticket.toml` or another
    // tool's key must not take the daemon's writer thread down on the next
    // filing beside it. The key minted is still a valid one; it may only
    // sort beside the foreign key rather than strictly between.
    DIGITS.iter().position(|&d| d == c).unwrap_or(0)
}

fn mid(a: usize, b: usize) -> Option<usize> {
    if b > a + 1 {
        Some((a + b) / 2)
    } else {
        None
    }
}

/// The longest order key a teammate's record may carry (T-1631, A-M7). The
/// generator's ends step by one digit, so a board reaches it only after tens
/// of thousands of filings at one end of a column; a pinned test files well
/// past what any board holds and stays under it.
pub const MAX_LEN: usize = 512;

/// Whether `key` is an order key this board could have made (T-1627): its
/// digits only, never empty, at most [`MAX_LEN`] bytes. What a teammate's
/// record says of an order is taken only when it is one.
pub fn is_valid(key: &str) -> bool {
    !key.is_empty() && key.len() <= MAX_LEN && key.bytes().all(|b| DIGITS.contains(&b))
}

/// A key strictly between `a` and `b` (lexicographically). `""` = unbounded.
/// Precondition: `a < b` when both are non-empty.
///
/// At an open end (filing at the bottom, `b == ""`, or at the top, `a ==
/// ""`) the key steps one digit past its neighbour rather than halving the
/// gap (T-1631): halving spends a digit position every five filings, so a
/// column filed at its top grew a byte per handful of tickets and passed
/// what another computer accepts.
pub fn between(a: &str, b: &str) -> String {
    let open_top = a.is_empty() && !b.is_empty();
    let open_bottom = b.is_empty() && !a.is_empty();
    let a = a.as_bytes();
    let b = b.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    // Once a copied digit is below b's, the key is below b whatever follows:
    // b bounds nothing past it (T-1631), so a key under `"1".repeat(512)`
    // stops at its first free digit rather than copying b to its end.
    let mut bounded_b = !b.is_empty();
    loop {
        // Digit of a at i, or virtual minimum (one below '0').
        let da = if i < a.len() { idx(a[i]) } else { 0 };
        // Digit of b at i, or virtual maximum (one past 'z').
        let db = if bounded_b && i < b.len() { idx(b[i]) } else { DIGITS.len() };
        let step = if open_bottom && da + 1 < db {
            Some(da + 1)
        } else if open_top && db > 1 && db - 1 > da {
            Some(db - 1)
        } else {
            None
        };
        if let Some(m) = step.or_else(|| mid(da, db)) {
            out.push(DIGITS[m]);
            return String::from_utf8(out).expect("ascii");
        }
        // No room at this position: copy the lower digit and continue. Generated
        // keys never end in digit 0 (mid() >= 1), so the trailing-'0' dead zone
        // of naive base-N midpointing is unreachable for keys we produced.
        out.push(DIGITS[da]);
        if da < db {
            bounded_b = false;
        }
        i += 1;
        // Safety valve: if a is a prefix of the output and both exhausted,
        // append the midpoint of the full range.
        if i > a.len().max(b.len()) + 32 {
            out.push(DIGITS[DIGITS.len() / 2]);
            return String::from_utf8(out).expect("ascii");
        }
    }
}

/// `n` keys for a column given fresh ranks (T-1653, A-M3): strictly
/// increasing, all one width, evenly spaced over that width's range. The
/// width is the smallest that leaves at least one digit's room (62 keys)
/// between neighbours, so a column of 33,000 takes 4 bytes, and `between`
/// files beside any of them for a long while before a key grows. No key
/// ends in digit `0` (its gap allows the step past it), as `between`'s keys
/// never do.
pub fn spread(n: usize) -> Vec<String> {
    let base = DIGITS.len() as u128;
    let count = n as u128 + 1;
    let mut width = 1u32;
    while base.pow(width) < base * count {
        width += 1;
    }
    let span = base.pow(width);
    (1..=n as u128)
        .map(|i| {
            let mut v = i * span / count;
            if v.is_multiple_of(base) {
                v += 1;
            }
            let mut out = vec![DIGITS[0]; width as usize];
            for slot in out.iter_mut().rev() {
                *slot = DIGITS[(v % base) as usize];
                v /= base;
            }
            String::from_utf8(out).expect("ascii")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn between_unbounded() {
        let k = between("", "");
        assert!(!k.is_empty());
    }

    #[test]
    fn a_key_off_the_alphabet_mints_a_valid_key_and_never_panics() {
        // A hand-edited `order` (T-838): the daemon's writer thread files
        // beside it rather than dying on it.
        for foreign in ["a.0", "-", "é", " "] {
            for k in [between(foreign, ""), between("", foreign), between(foreign, "z")] {
                assert!(!k.is_empty());
                assert!(k.bytes().all(|b| DIGITS.contains(&b)), "{k:?}");
            }
        }
    }

    #[test]
    fn ordering_holds() {
        let a = between("", "");
        let b = between(&a, "");
        let c = between(&a, &b);
        assert!(a < c && c < b, "{a} < {c} < {b}");
    }

    #[test]
    fn append_many_after() {
        let mut prev = String::new();
        let mut keys = Vec::new();
        for _ in 0..200 {
            let k = between(&prev, "");
            assert!(k > prev, "{k} > {prev}");
            keys.push(k.clone());
            prev = k;
        }
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(keys, sorted);
    }

    #[test]
    fn insert_many_between() {
        let a = between("", "");
        let b = between(&a, "");
        let mut lo = a.clone();
        let hi = b.clone();
        for _ in 0..100 {
            let m = between(&lo, &hi);
            assert!(m > lo && m < hi, "{lo} < {m} < {hi}");
            lo = m;
        }
    }

    /// A-M7 (T-1631): a column filed at its top or its bottom thousands of
    /// times keeps every key one another computer takes, in order.
    #[test]
    fn repeated_filing_at_either_end_stays_valid() {
        let mut top = between("", "");
        let mut bottom = top.clone();
        for _ in 0..5000 {
            let t = between("", &top);
            assert!(t < top && is_valid(&t), "{t:?} before {top:?}");
            top = t;
            let b = between(&bottom, "");
            assert!(b > bottom && is_valid(&b), "{b:?} after {bottom:?}");
            bottom = b;
        }
        assert!(
            top.len() < MAX_LEN / 4 && bottom.len() < MAX_LEN / 4,
            "{}/{}",
            top.len(),
            bottom.len()
        );
        assert!(is_valid(&"z".repeat(MAX_LEN)) && !is_valid(&"z".repeat(MAX_LEN + 1)));
    }

    /// Review of T-1631: a key below a longest-allowed neighbour stays
    /// within [`MAX_LEN`], and one whose copied digit fell below `b` is not
    /// bounded by `b`'s later digits.
    #[test]
    fn a_key_below_a_long_neighbour_stays_valid() {
        let long = "1".repeat(MAX_LEN);
        let k = between("", &long);
        assert!(is_valid(&k) && k < long, "{} bytes", k.len());
        let k = between("0z", "10");
        assert!("0z" < k.as_str() && k.as_str() < "10" && is_valid(&k), "{k}");
        let k = between("0", "1".repeat(MAX_LEN).as_str());
        assert!("0" < k.as_str() && k < long && is_valid(&k), "{k}");
    }

    #[test]
    fn insert_before_first() {
        let a = between("", "");
        let z = between("", &a);
        assert!(z < a);
        let y = between("", &z);
        assert!(y < z);
    }
    #[test]
    fn spread_keys_are_short_ordered_and_leave_room() {
        for n in [0, 1, 2, 61, 62, 3_843, 33_000, 250_000] {
            let keys = spread(n);
            assert_eq!(keys.len(), n);
            assert!(keys.windows(2).all(|w| w[0] < w[1]), "{n}: strictly increasing");
            assert!(keys.iter().all(|k| is_valid(k) && !k.ends_with('0')), "{n}");
            if let Some(longest) = keys.iter().map(String::len).max() {
                assert!(longest <= if n <= 33_000 { 4 } else { 5 }, "{n}: {longest} bytes");
            }
            // Room between neighbours: a key filed there stays short.
            for w in keys.windows(2).take(200) {
                let k = between(&w[0], &w[1]);
                assert!(w[0] < k && k < w[1] && k.len() <= w[0].len() + 1, "{n}: {k}");
            }
        }
    }
}
