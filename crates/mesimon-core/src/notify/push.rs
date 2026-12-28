//! Phone notifications track outstanding work, including work already open
//! when a phone connects. Only identifiers and coverage survive a restart.
use crate::board::{Board, Confidence, SessionRecord, SessionState, StopReason};
use crate::tier::{self, Book, MachineTiers};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use ulid::Ulid;
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub ticket: Ulid,
    pub session: Option<Uuid>,
    pub helper: Option<String>,
    pub reason: String,
    pub finished: bool,
}

/// What a foregrounded Remote Control page currently covers (`helper_alerts_v1`, T-2111).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Visible {
    /// An older page with no `session` on `Foreground` (or an open ticket with no
    /// agent): covers the primary agent and ticket-level items, never helpers.
    Ticket(Ulid),
    /// A `helper_alerts_v1` page watching the primary agent: covers that primary
    /// session and ticket-level items, never helpers.
    Primary(Ulid, Uuid),
    /// A `helper_alerts_v1` page watching a specific helper: covers that helper
    /// session and ticket-level items, never the primary agent or other helpers.
    Helper(Ulid, Uuid),
}

impl Visible {
    pub fn ticket(&self) -> Ulid {
        match *self {
            Self::Ticket(t) | Self::Primary(t, _) | Self::Helper(t, _) => t,
        }
    }

    pub fn covers(&self, item: &Item) -> bool {
        if item.ticket != self.ticket() {
            return false;
        }
        match (*self, item.session) {
            (_, None) => true,
            (Self::Ticket(_), Some(_)) => item.helper.is_none(),
            (Self::Primary(_, s) | Self::Helper(_, s), Some(id)) => id == s,
        }
    }

    pub fn covers_session(&self, ticket: Ulid, session: Uuid, is_helper: bool) -> bool {
        match *self {
            Self::Ticket(t) => t == ticket && !is_helper,
            Self::Primary(t, s) | Self::Helper(t, s) => t == ticket && s == session,
        }
    }
}

/// Human-facing label for a helper session (`"reviewer · Astra"` when launched on
/// a custom tier or disambiguated among sibling helpers of the same role, else `"Review"`).
/// Returns `None` for primary agents (`s.role.is_none()`).
pub fn helper_label(board: &Board, book: Option<&Book<'_>>, s: &SessionRecord) -> Option<String> {
    let raw_role = s.role.as_deref()?;
    let role = crate::text::scrub_text(raw_role);
    let resolved = (!s.tier.is_empty())
        .then(|| {
            book.and_then(|b| b.get(&s.tier))
                .filter(|t| Some(t.provider) == s.kind.provider())
                .map(|t| t.name)
        })
        .flatten()
        .or_else(|| s.active_tier.as_ref().map(|a| a.name.clone()));
    let custom_tier = resolved.map(|n| crate::text::scrub_text(&n)).filter(|n| {
        !n.is_empty() && !tier::is_builtin_id(&s.tier) && !n.eq_ignore_ascii_case(s.kind.word())
    });
    if let Some(tier_name) = custom_tier {
        return Some(format!("{role} · {tier_name}"));
    }
    let duplicate_role = board.sessions.iter().any(|other| {
        other.id != s.id
            && other.ticket == s.ticket
            && other.kind.is_agent()
            && other.role.as_deref().is_some_and(|r| crate::helper::same_name(r, raw_role))
    });
    if duplicate_role {
        let fallback = book
            .and_then(|b| b.get(s.tier_id()))
            .map(|t| crate::text::scrub_text(&t.name))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| s.kind.word().to_string());
        return Some(format!("{role} · {fallback}"));
    }
    Some(role)
}

#[derive(Default)]
pub struct Levels {
    items: BTreeMap<String, Item>,
    uncertain: BTreeSet<Uuid>,
    // A draft can temporarily hide the notice for the same overdue wake.
    held_notices: BTreeSet<String>,
    running: BTreeSet<Uuid>,
}

fn named(helper: Option<&str>, reason: &str) -> String {
    match helper {
        Some(helper) => format!("{helper} · {reason}"),
        None => reason.into(),
    }
}

impl Levels {
    pub fn read(board: &Board, train: &[Ulid]) -> Self {
        Self::read_with_book(board, None, train)
    }

    pub fn read_with_book(board: &Board, book: Option<&Book<'_>>, train: &[Ulid]) -> Self {
        let empty_machine = MachineTiers::default();
        let fallback_book;
        let book = match book {
            Some(b) => b,
            None => {
                fallback_book = Book::new(&empty_machine, board);
                &fallback_book
            }
        };
        let mut levels = Self::default();
        if let Some(crown) = board.crown {
            for wait in board.crown_waits.hands.values().filter(|w| w.by_notice) {
                levels.held_notices.insert(format!("{crown}/crown/{}", wait.id));
            }
        }
        let mut tickets = BTreeSet::new();
        for t in board.tickets.iter().filter(|t| !t.is_archived()) {
            tickets.insert(t.id);
            let mut add = |key: String, reason: String| {
                levels.items.insert(
                    format!("{}/{key}", t.id),
                    Item { ticket: t.id, session: None, helper: None, reason, finished: false },
                );
            };
            for h in t.open_hands.iter().filter(|h| h.needs_person()) {
                let helper = super::hand_session(board, t.id, &h.by)
                    .and_then(|s| helper_label(board, Some(book), s));
                let reason = named(helper.as_deref(), &h.reason);
                add(format!("hand/{}", h.id), format!("Hand raised: {reason}"));
            }
            for r in t.marks() {
                let wait = board.crown_waits.get(t.id, r);
                if wait.is_some_and(|w| w.quiet || w.by_notice) {
                    continue;
                }
                let agent =
                    super::hand_session(board, t.id, &r.by).or_else(|| board.live_agent(t.id));
                if r.for_crown || !agent.is_some_and(|s| board.crown_owns_session(s)) {
                    let helper = agent.and_then(|s| helper_label(board, Some(book), s));
                    let reason = named(helper.as_deref(), &r.reason);
                    let key = wait.map_or_else(
                        || format!("raised/{}/{}", r.at, r.by),
                        |w| format!("raised/{}", w.id),
                    );
                    add(key, format!("Hand raised: {reason}"));
                }
            }
            if let Some(at) = &t.woke_at {
                add(format!("wake/{at}"), "Snooze ended".into());
            }
            if board.crown == Some(t.id)
                && board.crown_wake_notice.is_some()
                && board.crown_waits.announce_notice()
            {
                let key = board
                    .crown_waits
                    .notice
                    .map_or_else(|| "crown".into(), |id| format!("crown/{id}"));
                add(key, "Your crown needs you".into());
            }
        }
        for s in &board.sessions {
            if !s.kind.is_agent() || !tickets.contains(&s.ticket) {
                continue;
            }
            let crown = board.crown_owns_session(s);
            let helper = helper_label(board, Some(book), s);
            let mut add = |key: &str, reason: &str, finished| {
                levels.items.insert(
                    format!("{}/{key}/{}", s.ticket, s.id),
                    Item {
                        ticket: s.ticket,
                        session: Some(s.id),
                        helper: helper.clone(),
                        reason: named(helper.as_deref(), reason),
                        finished,
                    },
                );
            };
            if s.unsent_words().is_some() {
                add("unsent", "First prompt not sent", false)
            }
            if s.tasks_need_you && s.state.on_tasks() {
                add("tasks", "Background tasks need you", false)
            }
            if matches!(s.state, SessionState::Unknown { .. })
                || (!matches!(s.confidence, Confidence::High | Confidence::Medium)
                    && s.state.has_pane())
            {
                levels.uncertain.insert(s.id);
                continue;
            }
            match s.state {
                SessionState::RequiresAction { reason }
                    if !crown || !crate::board::crown_owns_stop(s.kind, &s.state) =>
                {
                    add(&format!("stop/{reason:?}"), crate::attention::reason_word(reason), false);
                }
                SessionState::Running if !crown => {
                    levels.running.insert(s.id);
                }
                SessionState::Idle { stop_reason: StopReason::EndTurn } if !crown => {
                    if train.contains(&s.ticket) {
                        levels.uncertain.insert(s.id);
                    } else {
                        add("done", "Turn finished", true);
                    }
                }
                _ => {}
            }
            if !crown && matches!(s.state, SessionState::RequiresAction { .. }) {
                levels.running.insert(s.id);
            }
        }
        levels
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Mark {
    serial: u64,
    covered: bool,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tracker {
    serial: u64,
    open: BTreeMap<String, Mark>,
    running: BTreeSet<Uuid>,
}

impl Tracker {
    /// A delayed receipt cannot cover work that closed and reopened on the
    /// same session. An uncertain stop is neither eligible nor answered.
    pub fn observe(
        &mut self,
        levels: &Levels,
        finished: bool,
        quiet: bool,
        visible: &BTreeSet<Visible>,
    ) {
        self.open.retain(|key, mark| {
            levels.items.contains_key(key)
                || (mark.covered && levels.held_notices.contains(key))
                || (key.contains("/stop/") || key.contains("/done/"))
                    && session(key).is_some_and(|s| levels.uncertain.contains(&s))
        });
        for (key, item) in &levels.items {
            let entry = self.open.entry(key.clone()).or_insert_with(|| {
                self.serial = self.serial.wrapping_add(1);
                Mark {
                    serial: self.serial,
                    covered: item.finished
                        && !session(key).is_some_and(|s| self.running.contains(&s)),
                }
            });
            if (item.finished && (!finished || quiet)) || visible.iter().any(|v| v.covers(item)) {
                entry.covered = true;
            }
        }
        self.running.retain(|id| levels.uncertain.contains(id));
        if finished {
            self.running.extend(&levels.running)
        } else {
            self.running.clear()
        }
    }

    pub fn pending<'a>(&self, levels: &'a Levels) -> BTreeMap<u64, &'a Item> {
        self.open
            .iter()
            .filter(|(_, m)| !m.covered)
            .filter_map(|(key, m)| Some((m.serial, levels.items.get(key)?)))
            .collect()
    }

    pub fn outstanding(&self, serials: &BTreeSet<u64>) -> bool {
        self.open.values().any(|m| !m.covered && serials.contains(&m.serial))
    }

    pub fn cover(&mut self, serials: &BTreeSet<u64>) {
        for m in self.open.values_mut() {
            if serials.contains(&m.serial) {
                m.covered = true
            }
        }
    }
}

fn session(key: &str) -> Option<Uuid> {
    key.rsplit_once('/')?.1.parse().ok()
}

#[derive(Default)]
pub struct Grace(Option<u64>);
impl Grace {
    pub fn due(&mut self, now: u64, waiting: bool, quiet: bool) -> bool {
        if quiet || !waiting {
            self.0 = None;
            return false;
        }
        let start = self.0.get_or_insert(now);
        if *start > now {
            *start = now
        }
        now - *start >= 20_000
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Reason, SessionKind, SessionRecord, Ticket};
    use crate::person_hand::OpenHand;

    fn board(kind: SessionKind) -> Board {
        let mut b = Board::default();
        for n in 1..=2 {
            let t: Ticket = serde_json::from_value(serde_json::json!({
                "id": Ulid(n), "short_key": format!("T-{n}"), "title": "test",
                "column": "TODO", "order": "a", "created_at": "@0"
            }))
            .unwrap();
            b.tickets.push(t);
        }
        let mut r = SessionRecord::new(
            Uuid::nil(),
            kind,
            Ulid(1),
            vec![],
            "/".into(),
            SessionState::Running,
        );
        r.confidence = Confidence::High;
        b.sessions.push(r);
        b
    }
    fn road(b: &mut Board, n: u8, on: bool) {
        let s = &mut b.sessions[0];
        let t = &mut b.tickets[0];
        match n {
            0 => {
                s.state = if on {
                    SessionState::RequiresAction { reason: Reason::Permission }
                } else {
                    SessionState::Running
                }
            }
            1 => {
                t.open_hands = if on {
                    vec![OpenHand {
                        id: "ask".into(),
                        reason: "question".into(),
                        ..Default::default()
                    }]
                } else {
                    vec![]
                }
            }
            2 => t.woke_at = on.then(|| "@12".into()),
            3 => s.unsent = on.then(|| serde_json::from_str("{}").unwrap()),
            4 => {
                t.raised = on.then(|| crate::board::Raised {
                    at: "@12".into(),
                    reason: "another question".into(),
                    by: String::new(),
                    for_crown: false,
                })
            }
            5 => b.sessions[1].tasks_need_you = on,
            6 => b.crown_wake_notice = on.then_some(crate::board::CrownWakeNotice::Draft),
            _ => unreachable!(),
        }
    }
    fn observe(tracker: &mut Tracker, b: &Board) -> BTreeSet<u64> {
        let levels = Levels::read(b, &[]);
        tracker.observe(&levels, false, false, &Default::default());
        tracker.pending(&levels).into_keys().collect()
    }
    #[test]
    fn all_four_roads_in_every_order_and_every_partial_close() {
        for kind in [SessionKind::Claude, SessionKind::Codex, SessionKind::Agy] {
            let mut count = 0;
            for code in 0..256 {
                let order: [u8; 4] = std::array::from_fn(|i| ((code >> (2 * i)) & 3) as u8);
                if order.into_iter().collect::<BTreeSet<_>>().len() != 4 {
                    continue;
                }
                for closed in 0..16u8 {
                    let mut b = board(kind);
                    let mut t = Tracker::default();
                    assert!(observe(&mut t, &b).is_empty());
                    for (i, n) in order.into_iter().enumerate() {
                        road(&mut b, n, true);
                        assert_eq!(observe(&mut t, &b).len(), i + 1);
                    }
                    let batch = observe(&mut t, &b);
                    for n in 0..4 {
                        if closed & (1 << n) != 0 {
                            road(&mut b, n, false)
                        }
                    }
                    assert_eq!(observe(&mut t, &b).len(), 4 - closed.count_ones() as usize);
                    for n in order {
                        road(&mut b, n, true)
                    }
                    t.cover(&batch);
                    assert_eq!(
                        observe(&mut t, &b).len(),
                        closed.count_ones() as usize,
                        "a late reply must not eat a reopened need"
                    );
                    count += 1;
                }
            }
            assert_eq!(count, 24 * 16);
        }
    }

    #[test]
    fn every_order_of_all_seven_sources_and_every_closure_subset() {
        fn visit(b: &mut Board, t: &mut Tracker, mask: u8) -> usize {
            let count = mask.count_ones() as usize;
            if count == 7 {
                return 1;
            }
            let mut paths = 0;
            for n in 0..7 {
                if mask & (1 << n) == 0 {
                    road(b, n, true);
                    assert_eq!(observe(t, b).len(), count + 1);
                    paths += visit(b, t, mask | (1 << n));
                    road(b, n, false);
                    assert_eq!(observe(t, b).len(), count);
                }
            }
            paths
        }
        for kind in [SessionKind::Claude, SessionKind::Codex, SessionKind::Agy] {
            let mut b = board(kind);
            b.crown = Some(Ulid(2));
            let mut task = b.sessions[0].clone();
            task.id = Uuid::from_u128(1);
            task.state = SessionState::Idle { stop_reason: StopReason::Background };
            b.sessions.push(task);
            assert_eq!(visit(&mut b, &mut Tracker::default(), 0), 5040);
            for closed in 0..128u8 {
                let mut t = Tracker::default();
                for n in 0..7 {
                    road(&mut b, n, true);
                }
                let batch = observe(&mut t, &b);
                for n in 0..7 {
                    road(&mut b, n, closed & (1 << n) == 0);
                }
                assert_eq!(observe(&mut t, &b).len(), 7 - closed.count_ones() as usize);
                for n in 0..7 {
                    road(&mut b, n, true);
                }
                t.cover(&batch);
                assert_eq!(observe(&mut t, &b).len(), closed.count_ones() as usize);
            }
        }
    }

    #[test]
    fn restart_uncertainty_is_not_an_answer_or_another_occurrence() {
        let mut b = board(SessionKind::Claude);
        road(&mut b, 0, true);
        for accepted in [true, false] {
            let mut t = Tracker::default();
            let batch = observe(&mut t, &b);
            if accepted {
                t.cover(&batch)
            }
            let mut t: Tracker = serde_json::from_slice(&serde_json::to_vec(&t).unwrap()).unwrap();
            b.sessions[0].state = SessionState::unknown();
            assert!(observe(&mut t, &b).is_empty());
            assert!(t.open.len() == 1);
            road(&mut b, 0, true);
            assert_eq!(observe(&mut t, &b).is_empty(), accepted);
            road(&mut b, 0, false);
            observe(&mut t, &b);
            road(&mut b, 0, true);
            assert_ne!(observe(&mut t, &b), batch);
        }
    }
    #[test]
    fn crown_permission_belongs_to_person_and_finished_is_a_real_unheld_transition() {
        let mut b = board(SessionKind::Claude);
        b.crown = Some(Ulid(2));
        b.sessions[0].started_by = b.crown;
        b.sessions[0].state = SessionState::RequiresAction { reason: Reason::Question };
        let mut t = Tracker::default();
        assert!(observe(&mut t, &b).is_empty());
        road(&mut b, 0, true);
        assert_eq!(observe(&mut t, &b).len(), 1);
        b.crown = None;
        let mut check = |s, enabled, held| {
            b.sessions[0].state = s;
            let levels = Levels::read(&b, if held { &[Ulid(1)] } else { &[] });
            t.observe(&levels, enabled, false, &Default::default());
            t.pending(&levels).len()
        };
        let done = SessionState::Idle { stop_reason: StopReason::EndTurn };
        assert_eq!(check(done.clone(), true, false), 0);
        assert_eq!(check(SessionState::Running, false, false), 0);
        assert_eq!(check(done.clone(), true, false), 0);
        assert_eq!(check(SessionState::Running, true, false), 0);
        assert_eq!(
            check(SessionState::Idle { stop_reason: StopReason::Background }, true, false),
            0
        );
        assert_eq!(check(SessionState::Running, true, false), 0);
        assert_eq!(check(done.clone(), true, true), 0);
        assert_eq!(check(done, true, false), 1);
    }

    #[test]
    fn return_or_resolution_cancels_grace_without_sliding_on_new_arrivals() {
        let mut g = Grace::default();
        for (now, waiting, quiet, expected) in [
            (0, true, true, false),
            (1, true, false, false),
            (19_001, true, true, false),
            (20_000, true, false, false),
            (39_999, true, false, false),
            (40_000, true, false, true),
            (40_001, false, false, false),
            (40_002, true, false, false),
        ] {
            assert_eq!(g.due(now, waiting, quiet), expected)
        }
    }
}
