//! The tickets this client collected with `C` (T-1579): an ordered set, in
//! press order, and the text its last copy handed the clipboard.
//!
//! The marks mean "collected here", nothing more: mesimon cannot read what
//! the clipboard holds now (another app, a refused OSC 52), so the list and
//! `offered` are kept apart. `offered` is only ever mesimon's own text —
//! never anything read back — and it is how a paste into one of mesimon's
//! own fields is recognised as this list (`matches_paste`). Client state:
//! never persisted, never on the wire, gone with the board it was made on.

use ulid::Ulid;

#[derive(Debug, Default)]
pub(crate) struct Collect {
    ids: Vec<Ulid>,
    offered: Option<String>,
}

/// The clipboard's words for a list of keys: `T-1, T-3`.
pub(crate) fn join(keys: &[&str]) -> String {
    keys.join(", ")
}

impl Collect {
    pub(crate) fn len(&self) -> usize {
        self.ids.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub(crate) fn contains(&self, id: Ulid) -> bool {
        self.ids.contains(&id)
    }

    pub(crate) fn ids(&self) -> &[Ulid] {
        &self.ids
    }

    /// Adds `id` at the end, or takes it off where it already is. `true`
    /// when it was added.
    pub(crate) fn toggle(&mut self, id: Ulid) -> bool {
        if let Some(at) = self.ids.iter().position(|i| *i == id) {
            self.ids.remove(at);
            false
        } else {
            self.ids.push(id);
            true
        }
    }

    pub(crate) fn clear(&mut self) {
        self.ids.clear();
        self.offered = None;
    }

    /// Keeps the ids `keep` accepts, in order; the ones it refused, back.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(Ulid) -> bool) -> Vec<Ulid> {
        let mut gone = Vec::new();
        self.ids.retain(|id| {
            let k = keep(*id);
            if !k {
                gone.push(*id);
            }
            k
        });
        if self.ids.is_empty() {
            self.offered = None;
        }
        gone
    }

    /// The text the last `C` handed the clipboard; `None` once anything
    /// else was copied.
    pub(crate) fn offer(&mut self, text: Option<String>) {
        self.offered = text;
    }

    /// Is `pasted` exactly the list's last copy? Surrounding whitespace and
    /// line endings are trimmed for the comparison only, so `T-1` never
    /// matches inside `T-10`.
    pub(crate) fn matches_paste(&self, pasted: &str) -> bool {
        !self.ids.is_empty() && self.offered.as_deref().is_some_and(|o| o.trim() == pasted.trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_press_takes_it_off_and_the_rest_keep_their_order() {
        let (a, b, c) = (Ulid::from(1u128), Ulid::from(2u128), Ulid::from(3u128));
        let mut l = Collect::default();
        assert!(l.toggle(a));
        assert!(l.toggle(b));
        assert!(l.toggle(c));
        assert!(!l.toggle(a), "a key is never listed twice");
        assert_eq!(l.ids(), &[b, c]);
        assert!(l.toggle(a));
        assert_eq!(l.ids(), &[b, c, a], "press order, not board order");
    }

    #[test]
    fn only_the_exact_list_is_a_paste_of_it() {
        let mut l = Collect::default();
        l.toggle(Ulid::from(1u128));
        l.offer(Some(join(&["T-1"])));
        assert!(l.matches_paste("T-1"));
        assert!(l.matches_paste("  T-1\r\n"));
        assert!(!l.matches_paste("T-10"));
        assert!(!l.matches_paste("see T-1"));
        l.offer(None);
        assert!(!l.matches_paste("T-1"), "something else was copied since");
    }

    #[test]
    fn emptied_by_retain_forgets_the_offer() {
        let a = Ulid::from(1u128);
        let mut l = Collect::default();
        l.toggle(a);
        l.offer(Some("T-1".into()));
        assert_eq!(l.retain(|_| false), vec![a]);
        assert!(l.is_empty());
        assert!(!l.matches_paste("T-1"));
    }
}
