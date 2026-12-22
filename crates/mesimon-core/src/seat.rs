//! Which agent of a ticket a piece of per-agent state belongs to (T-2032).
//!
//! A ticket holds one primary agent and any number of named helpers
//! (`SessionRecord::role`). What the board keeps per agent (the asks queued
//! for it, the turn it has open, what the crown was told of it) is keyed by
//! a [`SeatKey`]. The primary's seat is the ticket's: there is one, and what
//! is known of it outlives the conversation in it. A helper's seat is its
//! session's, which is minted with its reservation and kept through every
//! wake.
//!
//! On disk a primary's key is the ticket's ULID, byte for byte what a file
//! from before helpers holds, and a helper's is `ULID/uuid`.

use std::collections::{btree_map, btree_set, BTreeMap, BTreeSet};

use serde::{de::Error as _, Deserialize, Deserializer, Serialize, Serializer};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SeatKey {
    pub ticket: ulid::Ulid,
    /// The helper's session; `None` for the ticket's primary agent.
    pub helper: Option<uuid::Uuid>,
}

impl SeatKey {
    pub fn primary(ticket: ulid::Ulid) -> Self {
        Self { ticket, helper: None }
    }

    pub fn helper(ticket: ulid::Ulid, session: uuid::Uuid) -> Self {
        Self { ticket, helper: Some(session) }
    }

    pub fn is_primary(&self) -> bool {
        self.helper.is_none()
    }
}

impl From<ulid::Ulid> for SeatKey {
    fn from(ticket: ulid::Ulid) -> Self {
        Self::primary(ticket)
    }
}

impl From<&ulid::Ulid> for SeatKey {
    fn from(ticket: &ulid::Ulid) -> Self {
        Self::primary(*ticket)
    }
}

impl From<&SeatKey> for SeatKey {
    fn from(key: &SeatKey) -> Self {
        *key
    }
}

/// A ticket is its primary's seat, and no helper's.
impl PartialEq<ulid::Ulid> for SeatKey {
    fn eq(&self, ticket: &ulid::Ulid) -> bool {
        *self == SeatKey::primary(*ticket)
    }
}

impl std::fmt::Display for SeatKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.helper {
            None => write!(f, "{}", self.ticket),
            Some(session) => write!(f, "{}/{session}", self.ticket),
        }
    }
}

impl std::str::FromStr for SeatKey {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        let (ticket, helper) = match s.split_once('/') {
            Some((ticket, session)) => (ticket, Some(session)),
            None => (s, None),
        };
        Ok(Self {
            ticket: ticket.parse().map_err(|e| format!("seat {s}: {e}"))?,
            helper: helper.map(|h| h.parse().map_err(|e| format!("seat {s}: {e}"))).transpose()?,
        })
    }
}

impl Serialize for SeatKey {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for SeatKey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?.parse().map_err(D::Error::custom)
    }
}

/// State kept per seat. A bare ticket names its primary, so a caller that
/// knows only the ticket never reaches a helper's entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent, bound(deserialize = "T: Deserialize<'de>"))]
pub struct SeatMap<T>(BTreeMap<SeatKey, T>);

impl<T> SeatMap<T> {
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }
    pub fn get(&self, seat: impl Into<SeatKey>) -> Option<&T> {
        self.0.get(&seat.into())
    }
    pub fn get_mut(&mut self, seat: impl Into<SeatKey>) -> Option<&mut T> {
        self.0.get_mut(&seat.into())
    }
    pub fn contains_key(&self, seat: impl Into<SeatKey>) -> bool {
        self.0.contains_key(&seat.into())
    }
    pub fn insert(&mut self, seat: impl Into<SeatKey>, value: T) -> Option<T> {
        self.0.insert(seat.into(), value)
    }
    pub fn remove(&mut self, seat: impl Into<SeatKey>) -> Option<T> {
        self.0.remove(&seat.into())
    }
    pub fn entry(&mut self, seat: impl Into<SeatKey>) -> btree_map::Entry<'_, SeatKey, T> {
        self.0.entry(seat.into())
    }
    pub fn iter(&self) -> btree_map::Iter<'_, SeatKey, T> {
        self.0.iter()
    }
    pub fn iter_mut(&mut self) -> btree_map::IterMut<'_, SeatKey, T> {
        self.0.iter_mut()
    }
    pub fn keys(&self) -> btree_map::Keys<'_, SeatKey, T> {
        self.0.keys()
    }
    pub fn values(&self) -> btree_map::Values<'_, SeatKey, T> {
        self.0.values()
    }
    pub fn values_mut(&mut self) -> btree_map::ValuesMut<'_, SeatKey, T> {
        self.0.values_mut()
    }
    pub fn retain(&mut self, keep: impl FnMut(&SeatKey, &mut T) -> bool) {
        self.0.retain(keep);
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

impl<T> Default for SeatMap<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, K: Into<SeatKey>> std::ops::Index<K> for SeatMap<T> {
    type Output = T;
    fn index(&self, seat: K) -> &T {
        &self.0[&seat.into()]
    }
}

impl<K: Into<SeatKey>, T> FromIterator<(K, T)> for SeatMap<T> {
    fn from_iter<I: IntoIterator<Item = (K, T)>>(iter: I) -> Self {
        Self(iter.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }
}

impl<T> IntoIterator for SeatMap<T> {
    type Item = (SeatKey, T);
    type IntoIter = btree_map::IntoIter<SeatKey, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a, T> IntoIterator for &'a SeatMap<T> {
    type Item = (&'a SeatKey, &'a T);
    type IntoIter = btree_map::Iter<'a, SeatKey, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

/// [`SeatMap`]'s rule for a set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SeatSet(BTreeSet<SeatKey>);

impl SeatSet {
    pub fn contains(&self, seat: impl Into<SeatKey>) -> bool {
        self.0.contains(&seat.into())
    }
    pub fn insert(&mut self, seat: impl Into<SeatKey>) -> bool {
        self.0.insert(seat.into())
    }
    pub fn remove(&mut self, seat: impl Into<SeatKey>) -> bool {
        self.0.remove(&seat.into())
    }
    pub fn iter(&self) -> btree_set::Iter<'_, SeatKey> {
        self.0.iter()
    }
    pub fn retain(&mut self, keep: impl FnMut(&SeatKey) -> bool) {
        self.0.retain(keep);
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

impl<K: Into<SeatKey>> FromIterator<K> for SeatSet {
    fn from_iter<I: IntoIterator<Item = K>>(iter: I) -> Self {
        Self(iter.into_iter().map(Into::into).collect())
    }
}

impl IntoIterator for SeatSet {
    type Item = SeatKey;
    type IntoIter = btree_set::IntoIter<SeatKey>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl<'a> IntoIterator for &'a SeatSet {
    type Item = &'a SeatKey;
    type IntoIter = btree_set::Iter<'a, SeatKey>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_primary_is_keyed_as_a_file_from_before_helpers_keyed_its_ticket() {
        let ticket = ulid::Ulid::new();
        let session = uuid::Uuid::new_v4();
        let legacy = std::collections::BTreeMap::from([(ticket, 7)]);
        let text = serde_json::to_string(&legacy).unwrap();
        let mut map: SeatMap<i32> = serde_json::from_str(&text).unwrap();
        assert_eq!(map.get(ticket), Some(&7));
        assert_eq!(serde_json::to_string(&map).unwrap(), text, "byte for byte");

        map.insert(SeatKey::helper(ticket, session), 9);
        assert_eq!(map.get(ticket), Some(&7), "the helper's entry is its own");
        let back: SeatMap<i32> =
            serde_json::from_str(&serde_json::to_string(&map).unwrap()).unwrap();
        assert_eq!(back, map);
        assert_eq!(map.remove(ticket), Some(7));
        assert_eq!(map.get(SeatKey::helper(ticket, session)), Some(&9), "nor taken with it");
        assert!(format!("{ticket}/not-a-session").parse::<SeatKey>().is_err());
    }
}
