//! Delivery of the composed rules to the active crown. Only a written reply
//! settles a delivery. Losing a reply anywhere on its way to the socket
//! releases its reservation for the next call.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Weak};

use serde::{Deserialize, Serialize};

#[derive(Default)]
pub(super) struct CrownRules {
    /// Each told session, with when its reply went (epoch ms), for the
    /// restart's look at its transcript.
    told: HashMap<uuid::Uuid, Receipt>,
    conversations: HashMap<uuid::Uuid, Conversation>,
    pending: HashMap<uuid::Uuid, Weak<()>>,
    codex: HashMap<uuid::Uuid, (Option<String>, u64)>,
    codex_item: HashMap<uuid::Uuid, String>,
    claude_edge: HashMap<uuid::Uuid, CompactEdge>,
    /// `told` moved since the ledger last wrote it.
    dirty: bool,
}

struct Receipt {
    told_ms: u64,
    // A switch could have gone unseen while down. A first name after
    // handover cannot confirm a delivery made before it had any name.
    restored_unnamed: bool,
}

/// The reply owns the reservation, including while the writer's acknowledgement
/// waits in the daemon queue. Dropping an unwritten reply releases it.
#[derive(Debug)]
pub(super) struct Delivery {
    session: uuid::Uuid,
    token: Arc<()>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum CompactEdge {
    SessionStart(u64),
    PostCompact(u64),
}

/// A lead hook can name a Claude conversation before SessionStart updates
/// the seat (D24). Only the rules ledger follows that observation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Conversation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// Seat identity when a different or still unnamed lead was observed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_seat: Option<uuid::Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_transcript: Option<String>,
}

/// A told session as `crown.json` keeps it (T-1279). Every field defaults:
/// a ledger without it reads as no session told, which is the old start.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Told {
    /// `digest(crown_view())` when the reply went.
    pub digest: String,
    pub told_ms: u64,
    /// Old receipts (with or without own_acked) count as one delivery.
    #[serde(default, flatten)]
    pub context: Conversation,
    /// A Codex seat's thread and compaction count as they stood.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codex: Option<(Option<String>, u64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codex_item: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_edge: Option<CompactEdge>,
}

/// A stable digest of the rules text (FNV-1a, 64 bits): the same bytes give
/// the same word in every build, so a rebuild that leaves the rules as they
/// were keeps the crowns told.
#[cfg(test)]
pub(super) fn digest(text: &str) -> String {
    format!("{:016x}", mesimon_core::text::fnv1a(text.bytes()))
}

impl CrownRules {
    /// A missed or unnamed start can leave the lead ahead of the seat.
    /// Resuming the seat's UUID then leaves that lead, even though the
    /// session record itself did not change.
    pub(super) fn claude_ahead_of_seat(&self, session: uuid::Uuid) -> bool {
        self.conversations.get(&session).is_some_and(|c| c.claude_seat.is_some())
    }

    /// The caller must process explicit boundaries first. Only a continuing
    /// lead can supply a late name for an already written or pending reply.
    pub(super) fn observe(&mut self, session: uuid::Uuid, key: String) {
        let current = self.conversations.get(&session).and_then(|c| c.conversation.as_ref());
        if current == Some(&key) {
            return;
        }
        if current.is_some() || self.told.get(&session).is_some_and(|r| r.restored_unnamed) {
            self.fresh(session);
        }
        self.dirty |= self.told.contains_key(&session);
        self.conversations.entry(session).or_default().conversation = Some(key);
    }

    pub(super) fn seed(&mut self, session: uuid::Uuid, key: String) {
        if !self.conversations.contains_key(&session) {
            self.observe(session, key);
        }
    }

    pub(super) fn observe_claude(
        &mut self,
        session: uuid::Uuid,
        seat: uuid::Uuid,
        identity: uuid::Uuid,
        path: Option<&str>,
    ) {
        self.observe(session, identity.to_string());
        let context = self.conversations.entry(session).or_default();
        let baseline = (identity != seat).then_some(seat);
        let transcript =
            if baseline.is_some() { path.or(context.observed_transcript.as_deref()) } else { None };
        if context.claude_seat != baseline || context.observed_transcript.as_deref() != transcript {
            self.dirty |= self.told.contains_key(&session);
            context.claude_seat = baseline;
            context.observed_transcript = transcript.map(str::to_owned);
        }
    }

    /// Unlike a digest change or compaction, this discards the previous
    /// identity too. A late provider hook names the already fresh context.
    pub(super) fn fresh(&mut self, session: uuid::Uuid) {
        self.forget(Some(session));
        self.conversations.remove(&session);
        self.clear_compact_edge(session);
        self.codex.remove(&session);
        self.codex_item.remove(&session);
    }

    pub(super) fn unnamed_claude(&mut self, session: uuid::Uuid, seat: uuid::Uuid) {
        self.fresh(session);
        // Do not let the seat's old UUID seed the next board call.
        self.conversations
            .insert(session, Conversation { claude_seat: Some(seat), ..Default::default() });
    }

    /// An explicit full read can still settle an outstanding automatic copy.
    pub(super) fn reserve(&mut self, session: uuid::Uuid, explicit: bool) -> Option<Delivery> {
        if self.told.contains_key(&session) {
            return None;
        }
        if let Some(token) = self.pending.get(&session).and_then(Weak::upgrade) {
            return explicit.then_some(Delivery { session, token });
        }
        let token = Arc::new(());
        self.pending.insert(session, Arc::downgrade(&token));
        Some(Delivery { session, token })
    }

    pub(super) fn acked(&mut self, delivery: Delivery, now_ms: u64) {
        let session = delivery.session;
        if self.pending.get(&session).is_some_and(|p| p.ptr_eq(&Arc::downgrade(&delivery.token))) {
            self.pending.remove(&session);
            self.told.insert(session, Receipt { told_ms: now_ms, restored_unnamed: false });
            self.dirty = true;
        }
    }

    pub(super) fn forget(&mut self, session: Option<uuid::Uuid>) {
        match session {
            Some(id) => {
                self.pending.remove(&id);
                self.dirty |= self.told.remove(&id).is_some();
            }
            None => {
                self.pending.clear();
                self.dirty |= !self.told.is_empty();
                self.told.clear();
            }
        }
    }

    pub(super) fn clear_compact_edge(&mut self, session: uuid::Uuid) {
        if self.claude_edge.remove(&session).is_some() {
            self.dirty |= self.told.contains_key(&session);
        }
    }

    /// Both frames identify a real boundary even when the other frame was
    /// lost. Pair them in either order. PreCompact begins a fresh pair but
    /// by itself proves no change of context (it can be vetoed).
    pub(super) fn claude_compacted(&mut self, session: uuid::Uuid, edge: CompactEdge) {
        use CompactEdge::*;
        let previous = self.claude_edge.remove(&session);
        let paired = match (previous, edge) {
            (Some(SessionStart(first)), PostCompact(next)) => {
                next.saturating_sub(first) < mesimon_core::attention::COMPACT_STALE_MS
            }
            (Some(PostCompact(first)), SessionStart(next)) => {
                next.saturating_sub(first) < mesimon_core::attention::COMPACT_LATE_MS
            }
            _ => false,
        };
        if paired {
            self.dirty |= self.told.contains_key(&session);
        } else {
            self.claude_edge.insert(session, edge);
            self.forget(Some(session));
        }
    }

    /// What `crown.json` keeps: each told session, under the rules' `digest`.
    pub(super) fn kept(&self, digest: &str) -> BTreeMap<uuid::Uuid, Told> {
        self.told
            .iter()
            .map(|(id, receipt)| {
                let told = Told {
                    digest: digest.to_owned(),
                    told_ms: receipt.told_ms,
                    context: self.conversations.get(id).cloned().unwrap_or_default(),
                    codex: self.codex.get(id).cloned(),
                    codex_item: self.codex_item.get(id).cloned(),
                    claude_edge: self.claude_edge.get(id).copied(),
                };
                (*id, told)
            })
            .collect()
    }

    /// A restart's start: each kept session whose digest is `digest` and
    /// that `still` finds in the context it was told in is told again
    /// without a word sent. A Codex seat's thread and count come back too,
    /// so its first snapshot is compared with them.
    pub(super) fn restore(
        &mut self,
        kept: BTreeMap<uuid::Uuid, Told>,
        digest: &str,
        still: impl Fn(&uuid::Uuid, &Told) -> bool,
    ) {
        for (id, told) in kept {
            // A compaction or rules edit invalidates delivery, but the
            // next receipt must still follow the same observed transcript.
            let delivered = told.digest == digest && still(&id, &told);
            let restored_unnamed = told.context.conversation.is_none()
                && told.codex.as_ref().and_then(|c| c.0.as_ref()).is_none();
            if told.context != Conversation::default() {
                self.conversations.insert(id, told.context);
            }
            if !delivered {
                continue;
            }
            if let Some(context) = told.codex.clone() {
                self.codex.insert(id, context);
            }
            if let Some(item) = told.codex_item {
                self.codex_item.insert(id, item);
            }
            if let Some(edge) = told.claude_edge {
                self.claude_edge.insert(id, edge);
            }
            self.told.insert(id, Receipt { told_ms: told.told_ms, restored_unnamed });
        }
    }

    pub(super) fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub(super) fn mark_clean(&mut self) {
        self.dirty = false;
    }

    /// A different foreground thread or a newly completed compaction item
    /// is a new context. A resumed runtime can restart its counters at zero.
    pub(super) fn codex_context(
        &mut self,
        session: uuid::Uuid,
        thread: Option<String>,
        count: u64,
        item: Option<&str>,
        completed: bool,
    ) {
        let Some(thread) = thread else { return };
        let previous = self.codex.get(&session);
        let switched = previous.and_then(|p| p.0.as_deref()).is_some_and(|old| old != thread);
        // Older runtimes publish the count at item/completed, possibly a
        // sample before the turn confirms completion. Keep the confirmed
        // count until then, or lower it when a resumed runtime starts over.
        let confirmed_count = if item.is_some() || completed || switched {
            count
        } else {
            previous.map_or(0, |p| p.1.min(count))
        };
        let next = (Some(thread), confirmed_count);
        if switched {
            self.codex_item.remove(&session);
        }
        // An older runtime has no item id. Its count alone also moves on
        // item/started, so require its positive completion evidence.
        let compacted = match item {
            Some(item) => self.codex_item.get(&session).map(String::as_str) != Some(item),
            None => completed && previous.is_some_and(|p| count > p.1),
        };
        if switched || compacted || self.told.get(&session).is_some_and(|r| r.restored_unnamed) {
            self.forget(Some(session));
        }
        if self.codex.get(&session) != Some(&next) {
            self.dirty |= self.told.contains_key(&session);
            self.codex.insert(session, next);
        }
        if let Some(item) = item.filter(|_| compacted) {
            self.codex_item.insert(session, item.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(r: &mut CrownRules, session: uuid::Uuid) {
        let delivery = r.reserve(session, false).expect("owed");
        r.acked(delivery, 1);
    }

    #[test]
    fn concurrent_replies_share_one_delivery_and_abandoned_writes_release_it() {
        let mut rules = CrownRules::default();
        let crown = uuid::Uuid::new_v4();
        let first = rules.reserve(crown, false).unwrap();
        assert!(rules.reserve(crown, false).is_none());
        drop(first);
        let retry = rules.reserve(crown, false).unwrap();
        let explicit = rules.reserve(crown, true).unwrap();
        drop(retry);
        assert!(rules.reserve(crown, false).is_none(), "the explicit full read still carries it");
        rules.forget(Some(uuid::Uuid::new_v4()));
        rules.acked(explicit, 1);
        assert!(rules.reserve(crown, false).is_none(), "another seat cannot void a delivery");

        rules.forget(Some(crown));
        let old = rules.reserve(crown, false).unwrap();
        let abandoned = rules.reserve(crown, true).unwrap();
        rules.forget(None); // Apply while the old delivery is in flight.
        let current = rules.reserve(crown, false).unwrap();
        drop(abandoned);
        rules.acked(old, 2);
        assert!(rules.kept("v2").is_empty());
        assert!(rules.reserve(crown, false).is_none(), "the new reservation still stands");
        rules.acked(current, 3);
        assert_eq!(rules.kept("v2")[&crown].told_ms, 3);
    }

    #[test]
    fn a_conversation_change_cancels_an_in_flight_delivery() {
        let session = uuid::Uuid::new_v4();
        let mut r = CrownRules::default();
        r.seed(session, "first".into());
        let old = r.reserve(session, false).unwrap();
        r.observe(session, "second".into());
        r.acked(old, 1);
        told(&mut r, session);
        r.observe(session, "second".into());
        assert!(r.reserve(session, false).is_none());
        assert_eq!(r.kept("rules")[&session].context.conversation.as_deref(), Some("second"));
    }

    #[test]
    fn context_changes_are_checkpointed_after_only_a_piggyback() {
        let session = uuid::Uuid::new_v4();
        let mut r = CrownRules::default();
        r.claude_compacted(session, CompactEdge::SessionStart(1));
        let piggy = r.reserve(session, false).unwrap();
        r.acked(piggy, 2);
        r.mark_clean();
        r.claude_compacted(session, CompactEdge::PostCompact(3));
        assert!(r.is_dirty() && r.reserve(session, false).is_none());
        r.mark_clean();
        r.codex_context(session, Some("thread".into()), 0, None, false);
        assert!(r.is_dirty() && r.reserve(session, false).is_none());
        assert_eq!(r.kept("rules")[&session].codex, Some((Some("thread".into()), 0)));
        r.claude_compacted(session, CompactEdge::SessionStart(4));
        let piggy = r.reserve(session, false).unwrap();
        r.acked(piggy, 5);
        r.mark_clean();
        r.clear_compact_edge(session);
        assert!(r.is_dirty() && r.reserve(session, false).is_none());
    }

    #[test]
    fn codex_rearms_on_a_new_thread_or_completed_item_only() {
        let mut r = CrownRules::default();
        let s = uuid::Uuid::new_v4();
        r.codex_context(s, Some("t1".into()), 0, None, false);
        told(&mut r, s);
        r.codex_context(s, Some("t1".into()), 1, None, false);
        assert!(r.reserve(s, false).is_none(), "start only");
        r.codex_context(s, Some("t1".into()), 2, Some("item"), false);
        told(&mut r, s);
        r.codex_context(s, Some("t1".into()), 3, Some("item"), true);
        assert!(r.reserve(s, false).is_none(), "same completion");
        r.codex_context(s, None, 0, None, false);
        r.codex_context(s, Some("t1".into()), 0, None, false);
        assert!(r.reserve(s, false).is_none(), "resume of the same thread");
        r.codex_context(s, Some("t2".into()), 0, None, false);
        told(&mut r, s);
        r.codex_context(s, Some("t2".into()), 2, None, false);
        assert!(r.reserve(s, false).is_none(), "legacy counter only");
        r.codex_context(s, Some("t2".into()), 2, None, true);
        told(&mut r, s); // Older runtime reporting a completed maintenance turn.
    }

    #[test]
    fn claude_completion_frames_in_either_order_tell_once_across_handover() {
        use CompactEdge::*;
        let s = uuid::Uuid::new_v4();
        for (first, second) in
            [(SessionStart(1), PostCompact(2)), (PostCompact(1), SessionStart(2))]
        {
            let mut r = CrownRules::default();
            told(&mut r, s);
            r.claude_compacted(s, first);
            told(&mut r, s);
            let mut next = CrownRules::default();
            next.restore(r.kept("v1"), "v1", |_, _| true);
            next.claude_compacted(s, second);
            assert!(next.reserve(s, false).is_none());
            next.clear_compact_edge(s);
            next.claude_compacted(s, first);
            told(&mut next, s);
        }
    }

    /// T-1279: a restart takes a told session back only under the same
    /// rules text and where the context check finds it unchanged; a Codex
    /// seat's kept thread and count are what its first snapshot meets.
    #[test]
    fn a_restart_keeps_told_only_under_the_same_rules_and_context() {
        let mut r = CrownRules::default();
        let (a, b, c) = (uuid::Uuid::new_v4(), uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        r.codex_context(c, Some("t1".into()), 2, Some("item1"), false);
        for s in [a, b, c] {
            let delivery = r.reserve(s, false).unwrap();
            r.acked(delivery, 500);
        }
        assert!(r.is_dirty());
        let kept = r.kept(&digest("rules v1"));
        assert_eq!(kept[&a].told_ms, 500);
        assert_eq!(kept[&c].codex, Some((Some("t1".into()), 2)));

        let mut same = CrownRules::default();
        same.restore(kept.clone(), &digest("rules v1"), |id, _| *id != b);
        assert!(same.reserve(a, false).is_none(), "unchanged rules and context: told");
        assert!(same.reserve(b, false).is_some(), "a context that moved is owed");
        assert!(same.reserve(c, false).is_none());
        same.codex_context(c, Some("t1".into()), 2, Some("item1"), false);
        assert!(same.reserve(c, false).is_none(), "the snapshot that matches keeps it");
        same.codex_context(c, Some("t1".into()), 3, Some("item2"), false);
        assert!(
            same.reserve(c, false).is_some(),
            "a compaction while no daemon listened forgets it"
        );

        let mut rebuilt = CrownRules::default();
        rebuilt.restore(kept, &digest("rules v2"), |_, _| true);
        assert!(rebuilt.reserve(a, false).is_some(), "new rules text tells every crown again");
    }

    #[test]
    fn a_standing_crown_gets_the_updated_contract_on_its_first_call() {
        let session = uuid::Uuid::new_v4();
        let mut old = CrownRules::default();
        told(&mut old, session);
        let mut next = CrownRules::default();
        next.restore(
            old.kept(&digest("prior crown rules")),
            &digest(&mesimon_core::mcp::crown_view()),
            |_, _| true,
        );
        let delivery = next.reserve(session, false).unwrap();
        next.acked(delivery, 1000);
        assert!(next.reserve(session, false).is_none());
    }

    #[test]
    fn the_digest_is_stable_and_tells_texts_apart() {
        assert_eq!(digest(""), "cbf29ce484222325");
        assert_eq!(digest("a"), "af63dc4c8601ec8c");
        assert_ne!(digest("rules"), digest("rules."));
    }
}
