//! An agent's conversation as the ticket page reads it (T-1143; first the
//! board's transcript dialog's, T-921, gone in T-1777): read straight from
//! its transcript file the way the card's peek is (`peek.rs`), a page at a
//! time through the reader Remote Control pages with (T-626). No daemon
//! round-trip: the snapshot carries the path and the read is observe-tier.
//!
//! The newest page is read first, so the newest words show at once; the
//! pages before it are read on a thread of their own, back to the file's
//! start. While the conversation is held the UI thread only stats the
//! file, every `FRESH`; what was written since is read on another thread,
//! one read at a time, and lands in `pump`, as a snapshot does (T-812).
//! That read resolves the file again, so a `/clear`, a `/resume` or a
//! Codex continuation (T-840) is followed. The file is only appended to,
//! so a row's `at` is its place for good and a page joins where the held
//! part begins.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use mesimon_core::board::{SessionKind, SessionRecord};
use mesimon_core::mesophon::{Reply, RowKind, TranscriptRow};
use mesimon_daemon::agents::transcript::Ask;

/// How often a held conversation stats the file for what was written since.
const FRESH: Duration = Duration::from_millis(250);
/// How often a Codex conversation is looked for its continuation rollout
/// while the dialog is open: a walk of `~/.codex/sessions`, on the tail
/// read's thread.
const WALK: Duration = Duration::from_secs(5);
/// The longest message the dialog reads whole; a longer one is cut and
/// ends in `…` (a phone gets 8 KiB, T-626).
pub(crate) const ROW_MAX: usize = 256 * 1024;

/// One message: a prompt, a reply or a notice, with the tool calls that
/// followed it before the next one (the steps it led to; the newest
/// message's grow while the agent works).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Message {
    /// A one-based record offset and its place among that record's rows.
    /// Record zero is available for board history before the file's first byte.
    pub key: (u64, usize),
    pub kind: RowKind,
    /// Its row in the held rows, whose `text` it is (`Transcript::text`):
    /// a message is rebuilt with every page that lands, so it names its
    /// words rather than copying them.
    row: usize,
    /// Optional byte sub-range within `rows[row].text` when an `agy` turn
    /// coalesced a crown wake and a person's message into one `Prompt` row.
    slice: Option<std::ops::Range<usize>>,
    pub ms: Option<u64>,
    /// How many tool calls followed it, and their tools' names in order,
    /// once each.
    pub steps: usize,
    pub tools: Vec<String>,
    /// A raised hand's reason (T-1155), and whether the hand is up.
    pub hand: Option<Raise>,
    /// The board's hand for the person this row is (phase 1), by its index
    /// in `Transcript::person_hands`: its words, id and closure are there.
    pub person: Option<usize>,
    /// The crown's (T-1162): an act of its own, or a prompt whose words
    /// the board carried (the crown's ask, a wake, another board's).
    pub crown: Option<Crowned>,
}

impl Message {
    /// Whether these are the person's words: a prompt the board did not
    /// carry (T-1162).
    pub(crate) fn by_person(&self) -> bool {
        self.kind == RowKind::Prompt && self.crown.is_none()
    }
}

/// What a crown row says over its words (T-1162).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Crowned {
    /// The sentence the head says, without its mark or time.
    pub head: String,
    /// The other ticket's title as `head` spells it, the part a narrow
    /// row shortens (T-1263); empty where the head names none.
    pub title: String,
    /// The acted-on worker's short key (`T-840`) on the crown's page.
    pub target_key: Option<String>,
    /// Words across boards, which wear the bolt's mark instead.
    pub road: bool,
    /// An act's own row: its words are `ActLine::body`, by this index.
    pub act: Option<usize>,
    /// What started the crown's turn, said on a line under the words.
    pub cause: Option<String>,
    /// Structured per-worker events when this row is a `WOKE_CROWN` prompt or
    /// unlanded `WOKE_CROWN` act that parsed cleanly; `None` falls back to
    /// verbatim `text(m)`.
    pub wake: Option<Rc<Vec<mesimon_core::crownact::WakeEvent>>>,
}

// One crown act as a conversation places it (T-1162): core's `lines_of`
// keeps inline titles for the phone's conversation (T-1264), while the TUI
// omits inline titles via `lines_of_at(..., show_title: false)`, at the page's clock.
pub(crate) use mesimon_core::crownact::{
    lines_of_at as acts_of_at, Line as ActLine, ResolvedSubject,
};

#[cfg(test)]
pub(crate) fn acts_of(
    board: &mesimon_core::board::Board,
    tiers: &mesimon_core::tier::Book,
    acts: &[mesimon_core::crownact::CrownAct],
    ticket: ulid::Ulid,
) -> Vec<ActLine> {
    mesimon_core::crownact::lines_of_with(board, tiers, acts, ticket, |id| {
        board.ticket(id).map(|t| ResolvedSubject {
            key: t.short_key.clone(),
            title: t.title.clone(),
            show_title: false,
        })
    })
}

/// How long before an act a prompt it carried may be dated: the two
/// clocks are the daemon's and the transcript's (`agy` records `woke_crown`
/// on `PRE_INVOCATION`, which may trail `USER_INPUT` across compaction).
const ACT_SLACK_MS: u64 = 5_000;
const AGY_WAKE_SLACK_MS: u64 = 60_000;

/// A raised hand among the messages (T-1155).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Raise {
    /// The call in the file, its hand down since (or raised again later).
    Down,
    /// Still open for the crown, with no person action.
    Waiting,
    /// The call in the file, the board's hand up with its words.
    Up,
    /// The board's hand alone, its call not among the held rows (a Codex
    /// call made from a cell, an earlier page still landing): its words
    /// are `Transcript::hand`'s.
    Board,
}

impl Raise {
    pub(crate) fn up(self) -> bool {
        self != Raise::Down
    }
}

/// The ticket's raised hand as the board holds it (T-1155): what says
/// which of the conversation's hands is up, and the ask itself where the
/// file does not hold its call.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Hand {
    pub waiting: bool,
    /// When it went up, epoch ms: the board's stamp is whole seconds.
    pub ms: u64,
    pub reason: String,
}

/// `ticket`'s raised hand, for `session`'s conversation: none when another
/// agent raised it.
pub(crate) fn hand_of(
    board: &mesimon_core::board::Board,
    ticket: ulid::Ulid,
    session: uuid::Uuid,
) -> Option<Hand> {
    let t = board.ticket(ticket)?;
    let marks = t.raised.iter().filter(|r| r.ms_for(session).is_some());
    let raised = marks.chain(t.helper_hands.iter().filter(|r| r.is_by(session))).next()?;
    Some(Hand {
        waiting: board.crown_waits.quiet(ticket, raised),
        ms: raised.ms_for(session)?,
        reason: raised.reason.clone(),
    })
}

/// One of the ticket's hands for the person (phase 1), in its asker's
/// conversation: open, or closed with who closed it and when.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PersonHand {
    pub waiting: bool,
    pub id: String,
    /// When it went up, epoch ms.
    pub ms: u64,
    pub reason: String,
    /// Closed: the head's clause, `lowered by you 05:29`.
    pub closed: Option<String>,
    /// A typed ask (T-1607): `reason` is its question, its reason and its
    /// link, a line each.
    pub typed: bool,
    /// An earlier occurrence of a renewed ask (T-1607): the ask's id, which
    /// its `→ latest ask` row leads to. Its own `id` is `<id>@<ms>`, so it
    /// is never the selected hand.
    pub latest: Option<String>,
    /// A typed ask's words apart (T-1786): the page draws its reason in the
    /// needs-you ink and its `why` as Markdown in the body's, folded.
    pub parts: Option<AskParts>,
}

/// A typed ask's reason, `why` and link, as `ask_words` joins them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct AskParts {
    pub reason: String,
    pub why: String,
    pub url: Option<String>,
    /// The bytes of the hand's detail and command (T-1884): the closed hand
    /// says it has one, the open one draws it under a rule.
    pub detail: u64,
    /// The row saying the detail cannot be shown here, once read (T-1884):
    /// it takes the place of `+ detail ∙ enter more`.
    pub gone: Option<String>,
}

impl AskParts {
    pub(crate) fn of(h: &mesimon_core::person_hand::OpenHand) -> Option<Self> {
        let spec = h.ask.as_ref()?;
        Some(AskParts {
            reason: h.reason.clone(),
            why: spec.why.clone(),
            url: spec.url.clone().or_else(|| spec.context_url.clone()),
            detail: h.detail_bytes,
            gone: None,
        })
    }

    /// The whole ask as Markdown, for the reader (T-1786). A reason the
    /// renderer leaves no words of (`---`) goes in escaped, so the reader
    /// draws it as its text, as the page does.
    pub(crate) fn markdown(&self) -> String {
        let mut out = if crate::rich::plain(&self.reason).trim().is_empty() {
            self.reason
                .chars()
                .flat_map(|c| (c.is_ascii_punctuation().then_some('\\')).into_iter().chain([c]))
                .collect()
        } else {
            self.reason.clone()
        };
        for part in [Some(self.why.as_str()), self.url.as_deref()].into_iter().flatten() {
            if !part.trim().is_empty() {
                out.push_str("\n\n");
                out.push_str(part);
            }
        }
        out
    }
}

impl PersonHand {
    /// A board hand as its conversation shows it.
    pub(crate) fn of(h: &mesimon_core::person_hand::OpenHand, closed: Option<String>) -> Self {
        PersonHand {
            waiting: false,
            id: h.id.clone(),
            ms: h.at_ms,
            reason: ask_words(h),
            closed,
            typed: h.ask.is_some(),
            latest: None,
            parts: AskParts::of(h),
        }
    }

    /// `h` and its earlier occurrences (T-1607): each revision the asker
    /// renewed away from, at its own time, closed as renewed, so a
    /// conversation pairs each with its own call.
    pub(crate) fn occurrences(
        h: &mesimon_core::person_hand::OpenHand,
        closed: Option<String>,
    ) -> Vec<Self> {
        let mut out = vec![Self::of(h, closed)];
        let mut seen = vec![h.at_ms];
        let now = mesimon_core::clock::now_ms();
        for (i, old) in h.history.iter().enumerate() {
            if seen.contains(&old.at_ms) {
                continue;
            }
            seen.push(old.at_ms);
            let next = h.history.get(i + 1).map_or(h.at_ms, |n| n.at_ms);
            out.push(PersonHand {
                waiting: false,
                id: format!("{}@{}", h.id, old.at_ms),
                ms: old.at_ms,
                reason: ask_words(old),
                closed: Some(format!("renewed {}", crate::ui::transcript_when(Some(next), now))),
                typed: old.ask.is_some(),
                latest: Some(h.id.clone()),
                parts: AskParts::of(old),
            });
        }
        out
    }

    pub(crate) fn up(&self) -> bool {
        self.closed.is_none()
    }
}

/// Who closed a hand and when, as its head says it: the person, else the
/// agent that asked (`asker` is its kind's word). The time in the form the
/// row gives its raise time (`ui::transcript::when`: the local clock, or
/// an age once old), so one row never reads two clocks.
///
/// An answer a connected assistant passed on (T-2066) names it: the person
/// did not type it at the board, and the head is where they learn so.
pub(crate) fn closed_clause(c: &mesimon_core::person_hand::ClosedHand, asker: &str) -> String {
    let (by, closed_by) = (c.hand.by.as_str(), c.closed_by.as_str());
    let when = crate::ui::transcript_when(Some(c.closed_ms), mesimon_core::clock::now_ms());
    let assistant = c.hand.responses.last().and_then(|r| r.assistant.as_ref()).map(|a| {
        let name = mesimon_core::text::scrub_cells(&a.name, false);
        if name.trim().is_empty() {
            "an assistant".to_string()
        } else {
            name
        }
    });
    if let Some(name) = assistant {
        let what = if closed_by == mesimon_core::person_hand::ANSWERED {
            "answered"
        } else {
            "acknowledged"
        };
        format!("{what} through {name} {when}")
    } else if closed_by == "local" {
        format!("lowered by you {when}")
    } else if closed_by == mesimon_core::person_hand::DISMISSED {
        format!("dismissed by you {when}")
    } else if closed_by == mesimon_core::person_hand::ANSWERED {
        format!("answered {when}")
    } else if closed_by.starts_with("device:") {
        format!("lowered from your phone {when}")
    } else if closed_by == by {
        format!("withdrawn by {asker} {when}")
    } else {
        format!("lowered {when}")
    }
}

/// Who asked a hand a conversation shows (phase 1): the conversation's own
/// agent, another one off the rail (its kind's word), or nobody recorded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Asker {
    #[default]
    Own,
    Other(&'static str),
    Unknown,
}

impl Asker {
    /// The word a head names the asker by, `own` for the conversation's
    /// agent; `None` where no asker is recorded.
    pub(crate) fn word(self, own: &'static str) -> Option<&'static str> {
        match self {
            Asker::Own => Some(own),
            Asker::Other(word) => Some(word),
            Asker::Unknown => None,
        }
    }
}

/// A conversation's hands for the person and, beside each, who asked it.
/// From a plain list, every hand is the conversation's own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BoardHands {
    pub hands: Vec<PersonHand>,
    pub askers: Vec<Asker>,
    /// The person's answers this conversation was sent (T-1607).
    pub delivered: Vec<Delivered>,
}

pub(crate) use mesimon_core::person_hand::Delivered;
use mesimon_core::person_hand::{DELIVERED_AFTER_MS, DELIVERED_BEFORE_MS};

/// The answers `session` was sent on `ticket` (T-1607):
/// `person_hand::delivered_to`, which the phone reads too (T-1610).
pub(crate) fn delivered_to(
    board: &mesimon_core::board::Board,
    ticket: ulid::Ulid,
    session: uuid::Uuid,
) -> Vec<Delivered> {
    let Some(t) = board.ticket(ticket) else { return Vec::new() };
    mesimon_core::person_hand::delivered_to(&t.open_hands, &t.closed_hands, session)
}

impl From<Vec<PersonHand>> for BoardHands {
    fn from(hands: Vec<PersonHand>) -> Self {
        BoardHands { askers: vec![Asker::Own; hands.len()], hands, delivered: Vec::new() }
    }
}

/// The asker an author names on `board`: its session's kind, else nobody.
pub(crate) fn asker_of(board: &mesimon_core::board::Board, by: &str) -> Asker {
    match board.sessions.iter().find(|s| mesimon_core::person_hand::is_author(by, s.id)) {
        Some(s) => Asker::Other(session_word(s)),
        None => Asker::Unknown,
    }
}

/// `ticket`'s hands for the person that `session` raised, open and closed,
/// raise order (phase 1), with the hands whose asker is off the rail where
/// this is the conversation that holds them. `asker` is the session's
/// kind's word.
pub(crate) fn person_hands_of(
    board: &mesimon_core::board::Board,
    ticket: ulid::Ulid,
    session: uuid::Uuid,
    asker: &'static str,
) -> BoardHands {
    let Some(t) = board.ticket(ticket) else { return BoardHands::default() };
    let by = mesimon_core::person_hand::author(session);
    // A hand whose asker has no conversation on this ticket's rail (a
    // legacy hand with no author, a session gone or dismissed) is the
    // holder's to show, so the page still carries it, under its own asker.
    let newest = orphans_holder(board, ticket) == Some(session);
    let whose = |author: &str| {
        if author == by {
            Some(Asker::Own)
        } else if newest && !asker_on_rail(board, ticket, author) {
            Some(asker_of(board, author))
        } else {
            None
        }
    };
    let clause = |c: &mesimon_core::person_hand::ClosedHand, a: Asker| {
        let word = a.word(asker).unwrap_or("its agent");
        closed_clause(c, word)
    };
    let mut out: Vec<(PersonHand, Asker)> = t
        .open_hands
        .iter()
        .filter_map(|h| {
            let a = whose(&h.by)?;
            Some(PersonHand::occurrences(h, None).into_iter().map(move |o| (o, a)))
        })
        .flatten()
        .chain(
            t.closed_hands
                .iter()
                .filter_map(|c| {
                    let a = whose(&c.hand.by)?;
                    let all = PersonHand::occurrences(&c.hand, Some(clause(c, a)));
                    Some(all.into_iter().map(move |o| (o, a)))
                })
                .flatten(),
        )
        .collect();
    // Raise order (`person_hand::raise_order`), so a closed row keeps its
    // place.
    out.sort_by(|(a, _), (b, _)| raise_order(a).cmp(&raise_order(b)));
    let (hands, askers) = out.into_iter().unzip();
    BoardHands { hands, askers, delivered: delivered_to(board, ticket, session) }
}

/// A typed ask's words in its conversation (T-1607): the question, then
/// its reason and its link, a line each. A hand of words alone is its words.
pub(crate) fn ask_words(h: &mesimon_core::person_hand::OpenHand) -> String {
    let Some(spec) = &h.ask else { return h.reason.clone() };
    let mut out = h.reason.clone();
    if !spec.why.trim().is_empty() {
        out.push('\n');
        out.push_str(&spec.why);
    }
    if let Some(url) = spec.url.as_ref().or(spec.context_url.as_ref()) {
        out.push('\n');
        out.push_str(url);
    }
    out
}

pub(crate) fn raise_order(h: &PersonHand) -> (u64, bool, &str) {
    mesimon_core::person_hand::raise_order(h.ms, &h.id)
}

/// The agent's word for a session's kind, as a message head names it.
pub(crate) fn agent_word(kind: SessionKind) -> &'static str {
    match kind {
        SessionKind::Codex => "codex",
        SessionKind::Agy => "agy",
        SessionKind::Claude | SessionKind::Bash => "claude",
    }
}

/// Who `rec` is on a hand (T-2034): a helper by its name, the ticket's own
/// agent by its provider.
pub(crate) fn session_word(rec: &SessionRecord) -> &'static str {
    match rec.role.as_deref() {
        Some(role) => {
            let name = mesimon_core::text::scrub_cells(role, false);
            &mesimon_core::keymap::HelperWords::of(&name).name
        }
        None => agent_word(rec.kind),
    }
}

/// `person_hands_of` for a session record.
pub(crate) fn hands_for(board: &mesimon_core::board::Board, rec: &SessionRecord) -> BoardHands {
    person_hands_of(board, rec.ticket, rec.id, session_word(rec))
}

/// How far a board hand's clock may sit from its call's record and still
/// be that call: the record is dated when the call finished streaming,
/// the board's when the call ran.
const HAND_MATCH_BEFORE_MS: u64 = 5_000;
const HAND_MATCH_AFTER_MS: u64 = 120_000;

/// The board's hands for the person among `out` (phase 1): each a file's
/// `raise_hand` row where one was recorded at its time (the board's words
/// win: the reason can change while the row keeps its place), else a row
/// of its own at its raise time.
fn place_person_hands(
    out: &mut Vec<Message>,
    rows: &[TranscriptRow],
    hands: &[PersonHand],
    askers: &[Asker],
) {
    // The file's own calls, in file order, and the conversation's own hands,
    // in raise order (another asker's hand is never this file's call).
    let calls: Vec<usize> = (0..out.len())
        .filter(|&k| out[k].hand == Some(Raise::Down) && out[k].person.is_none())
        .collect();
    let own: Vec<usize> = (0..hands.len())
        .filter(|&j| askers.get(j).copied().unwrap_or_default() == Asker::Own)
        .collect();
    let near = |k: usize, j: usize| -> Option<u64> {
        let (m, h) = (&out[k], &hands[j]);
        match m.ms {
            Some(ms) => (h.ms + HAND_MATCH_BEFORE_MS >= ms && h.ms <= ms + HAND_MATCH_AFTER_MS)
                .then(|| h.ms.abs_diff(ms)),
            None => same_words(&rows[m.row].text, &h.reason).then_some(0),
        }
    };
    for (k, j) in pair_in_order(calls.len(), own.len(), |a, b| near(calls[a], own[b])) {
        let (k, j) = (calls[k], own[j]);
        out[k].person = Some(j);
        out[k].hand = Some(if hands[j].up() { Raise::Up } else { Raise::Down });
        // The board's raise time, not the recording's: the row is the hand.
        out[k].ms = Some(hands[j].ms);
    }
    let taken: std::collections::HashSet<usize> = out.iter().filter_map(|m| m.person).collect();
    // A closed hand raised before the first held message is an earlier
    // page's (it joins when that page lands) or an earlier conversation's
    // (a `/clear` keeps the session): before every message, a day's closed
    // hands would pile up as the page's head (T-1643). An open one stays,
    // so it can still be answered or lowered.
    let first_ms = out.iter().find_map(|m| m.ms);
    let unheld =
        |h: &PersonHand| !h.up() && first_ms.is_some_and(|f| h.ms + HAND_MATCH_BEFORE_MS < f);
    for (j, h) in hands.iter().enumerate() {
        if taken.contains(&j) || unheld(h) {
            continue;
        }
        let raise = if h.up() { Raise::Board } else { Raise::Down };
        insert_person_hand(out, h.ms, raise, j, usize::MAX - 1 - hands.len() + j);
    }
}

/// Calls `0..calls` (file order) paired with hands `0..hands` (raise order)
/// without crossing: a later call is a later hand's. The most pairs, then
/// the least total distance; on a tie the earlier hand keeps the call.
/// `near` is a pair's distance, `None` where they cannot be one.
pub(crate) fn pair_in_order(
    calls: usize,
    hands: usize,
    near: impl Fn(usize, usize) -> Option<u64>,
) -> Vec<(usize, usize)> {
    // best[i][j]: (pairs, -distance) over the first i calls and j hands.
    let mut best = vec![vec![(0usize, 0i64); hands + 1]; calls + 1];
    for i in 1..=calls {
        for j in 1..=hands {
            let mut b = best[i - 1][j].max(best[i][j - 1]);
            if let Some(d) = near(i - 1, j - 1) {
                let (n, c) = best[i - 1][j - 1];
                b = b.max((n + 1, c - d as i64));
            }
            best[i][j] = b;
        }
    }
    let (mut i, mut j, mut out) = (calls, hands, Vec::new());
    while i > 0 && j > 0 {
        if best[i][j] == best[i][j - 1] {
            j -= 1;
        } else if best[i][j] == best[i - 1][j] {
            i -= 1;
        } else {
            out.push((i - 1, j - 1));
            i -= 1;
            j -= 1;
        }
    }
    out.reverse();
    out
}

/// The hand among `out` by its time: after the last message written in or
/// before its second, and that message's record (a key stays in order). A
/// conversation with no clock has it last; one whose every message is
/// later never held the ask (an earlier page, another conversation).
fn place_hand(out: &mut Vec<Message>, hand: &Hand) {
    insert_hand(
        out,
        hand.ms,
        hand.ms + 999,
        if hand.waiting { Raise::Waiting } else { Raise::Board },
        None,
        usize::MAX,
    );
}

/// A board hand for the person at its own millisecond (phase 1): after the
/// last message written by then and that message's record, before the
/// first one when every message is later (an open hand only: a closed one
/// there is left out), last with no clock at all.
fn insert_person_hand(out: &mut Vec<Message>, ms: u64, raise: Raise, person: usize, nth: usize) {
    let after = out.iter().rposition(|m| m.ms.is_some_and(|at| at <= ms));
    if after.is_some() || out.iter().all(|m| m.ms.is_none()) {
        return insert_hand(out, ms, ms, raise, Some(person), nth);
    }
    let (key, row) = match out.first() {
        // Under the first message's record, which no other message's key
        // reaches: the keys stay in order.
        Some(first) => ((first.key.0.saturating_sub(1), nth), first.row),
        None => return,
    };
    out.insert(
        0,
        Message {
            key,
            kind: RowKind::Reply,
            row,
            slice: None,
            ms: Some(ms),
            steps: 0,
            tools: Vec::new(),
            hand: Some(raise),
            person: Some(person),
            crown: None,
        },
    );
}

/// A hand's own row at `ms`, after the messages written by `up_to`, keyed
/// `nth` under its record.
fn insert_hand(
    out: &mut Vec<Message>,
    ms: u64,
    up_to: u64,
    raise: Raise,
    person: Option<usize>,
    nth: usize,
) {
    let hand_ms = ms;
    let before = match out.iter().rposition(|m| m.ms.is_some_and(|ms| ms <= up_to)) {
        Some(i) => i,
        None if out.iter().all(|m| m.ms.is_none()) && !out.is_empty() => out.len() - 1,
        None => return,
    };
    let mut at = before;
    while out.get(at + 1).is_some_and(|m| {
        m.key.0 == out[before].key.0 && m.key.1 < nth && m.ms.is_none_or(|t| t <= up_to)
    }) {
        at += 1;
    }
    let key = (out[at].key.0, nth);
    let row = out[at].row;
    out.insert(
        at + 1,
        Message {
            key,
            kind: RowKind::Reply,
            row,
            slice: None,
            ms: Some(hand_ms),
            steps: 0,
            tools: Vec::new(),
            hand: Some(raise),
            person,
            crown: None,
        },
    );
}

/// Words compared as a card reads them: the board's reason is scrubbed to
/// one line, the file's row keeps its lines.
fn same_words(a: &str, b: &str) -> bool {
    a.split_whitespace().eq(b.split_whitespace())
}

use mesimon_core::mesophon::step_tool as tool_name;

/// The rows as messages, oldest first. Steps before the first message
/// (a page that begins mid-run) belong to a message not held, and are
/// dropped. An intermediate `Thought` (T-1536) is never a message (T-1601):
/// its steps count on the message before it, and the newest one of a turn
/// still running is the page's thinking block (`Transcript::thinking`), so
/// the conversation only ever grows.
pub(crate) fn messages(rows: &[TranscriptRow]) -> Vec<Message> {
    let mut out: Vec<Message> = Vec::new();
    let mut nth = 0;
    let mut last_at = None;
    for (i, row) in rows.iter().enumerate() {
        nth = if last_at == Some(row.at) { nth + 1 } else { 0 };
        last_at = Some(row.at);
        if row.kind == RowKind::Thought {
            continue;
        }
        if row.kind == RowKind::Tool {
            if let Some(m) = out.last_mut() {
                m.steps += 1;
                let name = tool_name(&row.text);
                if !name.is_empty() && !m.tools.iter().any(|t| t == name) {
                    m.tools.push(name.to_string());
                }
            }
            continue;
        }
        let hand = mesimon_core::mesophon::is_hand_reason(rows, i).then_some(Raise::Down);
        out.push(Message {
            key: (row.at + 1, nth),
            kind: row.kind,
            row: i,
            slice: None,
            ms: row.ms,
            steps: 0,
            tools: Vec::new(),
            hand,
            person: None,
            crown: None,
        });
    }
    out
}

/// The newest `Thought` after the last prompt or non-hand reply (T-1601).
pub(crate) fn trailing_thought(rows: &[TranscriptRow]) -> Option<&TranscriptRow> {
    for (i, row) in rows.iter().enumerate().rev() {
        match row.kind {
            RowKind::Thought => return Some(row),
            RowKind::Prompt => return None,
            RowKind::Reply if !mesimon_core::mesophon::is_hand_reason(rows, i) => return None,
            _ => {}
        }
    }
    None
}

/// The agent record whose conversation the dialog reads: the ticket's
/// seat holder, else its newest agent record, so a parked or finished
/// agent's conversation still opens — the file outlives the pane.
pub(crate) fn session_of(
    board: &mesimon_core::board::Board,
    ticket: ulid::Ulid,
) -> Option<&SessionRecord> {
    let readable = |s: &&SessionRecord| s.kind.is_agent() && s.transcript_path.is_some();
    board
        .live_agent(ticket)
        .filter(readable)
        .or_else(|| board.sessions.iter().rev().find(|s| s.ticket == ticket && readable(s)))
}

/// Whether `s` is a row on its ticket page's rail: live, or the rail's
/// one corpse (`App::rail_sessions`' rule).
fn on_rail(board: &mesimon_core::board::Board, s: &SessionRecord) -> bool {
    s.state.is_live()
        || board.rail_corpse(s.ticket).is_some_and(|c| c.id == s.id)
        || (s.role.is_some() && board.helper_corpses(s.ticket).any(|c| c.id == s.id))
}

/// Whether the hand author `asker` is a conversation on `ticket`'s rail.
pub(crate) fn asker_on_rail(
    board: &mesimon_core::board::Board,
    ticket: ulid::Ulid,
    asker: &str,
) -> bool {
    board.sessions.iter().any(|s| {
        s.ticket == ticket && mesimon_core::person_hand::is_author(asker, s.id) && on_rail(board, s)
    })
}

/// The conversation that shows a ticket's hands whose asker is not on its
/// rail (phase 1: a legacy hand with no author, a session gone or
/// dismissed): the seat holder, else the newest agent's on the rail.
pub(crate) fn orphans_holder(
    board: &mesimon_core::board::Board,
    ticket: ulid::Ulid,
) -> Option<uuid::Uuid> {
    board
        .live_agent(ticket)
        .or_else(|| {
            board
                .sessions
                .iter()
                .rev()
                .find(|s| s.ticket == ticket && s.kind.is_agent() && on_rail(board, s))
        })
        .map(|s| s.id)
}

/// A ticket's hands for the person when no conversation on its rail can
/// hold them (phase 1): every hand whose asker is off the rail, with who
/// asked it, raise order. Empty while a rail conversation holds them.
pub(crate) fn unheld_hands(board: &mesimon_core::board::Board, ticket: ulid::Ulid) -> BoardHands {
    let Some(t) = board.ticket(ticket) else { return BoardHands::default() };
    if orphans_holder(board, ticket).is_some() {
        return BoardHands::default();
    }
    let off = |asker: &str| !asker_on_rail(board, ticket, asker);
    let mut out: Vec<(PersonHand, Asker)> = t
        .open_hands
        .iter()
        .filter(|h| off(&h.by))
        .flat_map(|h| {
            let asker = asker_of(board, &h.by);
            PersonHand::occurrences(h, None).into_iter().map(move |o| (o, asker))
        })
        .chain(t.closed_hands.iter().filter(|c| off(&c.hand.by)).flat_map(|c| {
            let asker = asker_of(board, &c.hand.by);
            let word = asker.word("").filter(|w| !w.is_empty()).unwrap_or("its agent");
            let clause = closed_clause(c, word);
            PersonHand::occurrences(&c.hand, Some(clause)).into_iter().map(move |o| (o, asker))
        }))
        .collect();
    out.sort_by(|(a, _), (b, _)| raise_order(a).cmp(&raise_order(b)));
    let (hands, askers) = out.into_iter().unzip();
    BoardHands { hands, askers, delivered: Vec::new() }
}

/// A page as the reader answers it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Page {
    conversation: String,
    rows: Vec<TranscriptRow>,
    from: u64,
    end: u64,
    next_before: Option<u64>,
}

/// One page of the file at `path`, already resolved, its messages read
/// whole up to `ROW_MAX`.
fn read(kind: SessionKind, path: &Path, ask: Ask, conv: Option<&str>) -> Option<Page> {
    let ask = Ask { row_max: Some(ROW_MAX), ..ask };
    match mesimon_daemon::agents::read_transcript_reply_at(kind, path, ask, conv)? {
        Reply::Transcript { conversation, rows, from, end, next_before, .. } => {
            Some(Page { conversation, rows, from, end, next_before })
        }
        _ => None,
    }
}

/// What a tail read found, off the UI thread: the file it read (resolved
/// again), its stat taken before the read, and either what was written
/// since the held part (`over: false`) or that file's newest page (another
/// conversation, a file cut short, more than a page since).
struct Tail {
    path: PathBuf,
    stat: (u64, u64),
    page: Page,
    over: bool,
}

fn read_tail(kind: SessionKind, record: &Path, path: &Path, conv: &str, end: u64) -> Option<Tail> {
    let file = mesimon_daemon::agents::transcript_file(kind, record);
    let stat = stat_of(&file);
    if file == path {
        let ask = Ask { after: Some(end), ..Ask::default() };
        let page = read(kind, &file, ask, Some(conv))?;
        if page.conversation == conv && page.from <= end && page.end >= end {
            return Some(Tail { path: file, stat, page, over: false });
        }
    }
    let page = read(kind, &file, Ask::default(), None)?;
    Some(Tail { path: file, stat, page, over: true })
}

/// An agent's conversation as the ticket page reads it (T-1143): the
/// rows held, the messages composed from them, and the reads that keep
/// them current.
pub(crate) struct Transcript {
    pub kind: SessionKind,
    /// The record's transcript path, as the board last said it.
    record: PathBuf,
    /// The file read: the record's, or a Codex rollout's continuation.
    path: PathBuf,
    conversation: String,
    rows: Vec<TranscriptRow>,
    /// Where the held part ends, and where the page before it does (`None`
    /// once the file's start is held).
    end: u64,
    floor: Option<u64>,
    /// The ticket's raised hand, while it is up (T-1155).
    hand: Option<Hand>,
    /// The ticket's hands for the person this conversation raised (phase
    /// 1), open and closed, raise order.
    person_hands: Vec<PersonHand>,
    /// Who asked each of `person_hands`, in step with it.
    askers: Vec<Asker>,
    /// The person's answers this conversation was sent (T-1607), and the
    /// prompts that hold them, by message key, to what each shows.
    delivered: Vec<Delivered>,
    answered: HashMap<(u64, usize), usize>,
    /// The crown's acts this conversation says (T-1162), and whether it is
    /// the ticket's newest, which alone says the acts after its last words.
    acts: Vec<ActLine>,
    newest: bool,
    /// What the two above are (`acts_stamp`), hashed where they are set.
    acts_stamp: u64,
    /// The `crownacts::Acts::version` the acts were read from.
    pub acts_seen: Option<u64>,
    /// Which conversation `rows` are (T-1837): new for each first read and
    /// each start over on another conversation, another file or a file cut
    /// short, so nothing laid out from another one is reused. A start over
    /// on more than a page of the same one keeps it: its messages are the
    /// same bytes at the same places.
    generation: u64,
    messages: Vec<Message>,
    /// Moves each time `messages` are composed again: while it stands, a
    /// message is what it was (T-2092).
    revision: u64,
    /// The keys of each row's words (`prompt_keys`), in step with `rows`:
    /// a row never changes, and every rebuild asks each prompt's (T-2092).
    row_keys: RefCell<Vec<Option<Rc<PromptKeys>>>>,
    earlier: Option<Receiver<Page>>,
    /// The tail read in flight, one at a time; `again` when the file moved
    /// meanwhile, so another follows it.
    tail: Option<Receiver<Option<Tail>>>,
    again: bool,
    stat: (u64, u64),
    checked: Instant,
    /// When the file was last resolved (a Codex continuation is looked for
    /// every `WALK` even while the file read is still).
    walked: Instant,
}

/// A conversation's first read (`Transcript::first_read`): what the disk
/// gave, before anything on the board is laid over it.
pub(crate) struct FirstRead {
    kind: SessionKind,
    record: PathBuf,
    path: PathBuf,
    stat: (u64, u64),
    /// The file read (device, inode) before the read, where the platform
    /// says: a file replaced under the same name is another file.
    ident: Option<(u64, u64)>,
    page: Page,
}

impl FirstRead {
    /// The read is still `rec`'s conversation as the board has it now
    /// (T-1837): the record it was asked of is the session's record (a
    /// `/clear` or a wake names another, or none for a while), and the file
    /// read is still there, the same file, not shorter. A read that lands
    /// late is never another conversation put back on the page.
    pub(crate) fn still_current(&self, rec: &SessionRecord) -> bool {
        rec.kind == self.kind
            && rec.transcript_path.as_deref().map(Path::new) == Some(self.record.as_path())
            && std::fs::metadata(&self.path)
                .is_ok_and(|m| ident_of(&m) == self.ident && m.len() >= self.stat.0)
    }
}

#[cfg(unix)]
fn ident_of(m: &std::fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((m.dev(), m.ino()))
}

#[cfg(not(unix))]
fn ident_of(_: &std::fs::Metadata) -> Option<(u64, u64)> {
    None
}

/// The file's (len, mtime): what moves when anything is written.
fn stat_of(path: &Path) -> (u64, u64) {
    std::fs::metadata(path)
        .map(|m| {
            let mtime = m.modified().ok().and_then(mesimon_core::clock::epoch_ms).unwrap_or(0);
            (m.len(), mtime)
        })
        .unwrap_or_default()
}

/// A conversation's acts and whether it is the newest, as one number.
fn stamp_acts(acts: &[ActLine], newest: bool) -> u64 {
    crate::text::hash64((acts, newest))
}

impl Transcript {
    /// The newest page of `rec`'s conversation, on the newest message (a
    /// raised `hand`, when it is the newest). `None` when there is no file
    /// to read or nothing said in it.
    #[cfg(test)]
    pub(crate) fn open(rec: &SessionRecord, hand: Option<Hand>) -> Option<Self> {
        Self::open_with(rec, hand, BoardHands::default())
    }

    /// `open` with the board's hands for the person already among the
    /// messages (phase 1), so one that is the newest is the one on show.
    /// The page opens off the UI thread (`first_read`, `from_first`).
    #[cfg(test)]
    pub(crate) fn open_with(
        rec: &SessionRecord,
        hand: Option<Hand>,
        person_hands: impl Into<BoardHands>,
    ) -> Option<Self> {
        let first = Self::first_read(rec.kind, PathBuf::from(rec.transcript_path.as_ref()?))?;
        Some(Self::from_first(first, hand, person_hands))
    }

    /// `open_with`'s disk work, which may run off the UI thread (T-1837):
    /// the file resolved (a Codex rollout is looked for), stat'ed and its
    /// newest page read. `None` when there is nothing said in it.
    pub(crate) fn first_read(kind: SessionKind, record: PathBuf) -> Option<FirstRead> {
        let path = mesimon_daemon::agents::transcript_file(kind, &record);
        let stat = stat_of(&path);
        let ident = std::fs::metadata(&path).ok().and_then(|m| ident_of(&m));
        let page = read(kind, &path, Ask::default(), None)?;
        if page.rows.iter().all(|r| r.kind == RowKind::Tool) {
            return None;
        }
        Some(FirstRead { kind, record, path, stat, ident, page })
    }

    /// The conversation from its first read, on the UI thread.
    pub(crate) fn from_first(
        first: FirstRead,
        hand: Option<Hand>,
        person_hands: impl Into<BoardHands>,
    ) -> Self {
        let BoardHands { hands: person_hands, askers, delivered } = person_hands.into();
        let FirstRead { kind, record, path, stat, page, .. } = first;
        let mut t = Transcript {
            kind,
            record,
            path,
            conversation: String::new(),
            rows: Vec::new(),
            end: 0,
            floor: None,
            hand,
            person_hands,
            askers,
            delivered,
            answered: HashMap::new(),
            acts: Vec::new(),
            newest: true,
            acts_stamp: stamp_acts(&[], true),
            acts_seen: None,
            messages: Vec::new(),
            revision: 0,
            row_keys: RefCell::default(),
            earlier: None,
            tail: None,
            again: false,
            stat,
            checked: Instant::now(),
            walked: Instant::now(),
            generation: 0,
        };
        t.start_over(page, true);
        t
    }

    /// Which conversation the rows are: another after a start over.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Which composing of its messages these are.
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    /// The session's conversation as the board names it now is the one
    /// held (T-1837): its record, not another's or none.
    pub(crate) fn reads(&self, rec: &SessionRecord) -> bool {
        rec.kind == self.kind
            && rec.transcript_path.as_deref().map(Path::new) == Some(self.record.as_path())
    }

    /// A page as the whole of what is held: the first read, and a new
    /// conversation's.
    fn start_over(&mut self, page: Page, another: bool) {
        static GENERATIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        if another || page.conversation != self.conversation {
            self.generation = GENERATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        self.conversation = page.conversation;
        self.rows = page.rows;
        self.row_keys.borrow_mut().clear();
        self.end = page.end;
        self.floor = page.next_before;
        self.rebuild();
        self.read_earlier();
    }

    /// Every page before the held part, read off this thread back to the
    /// file's start. Dropping the conversation drops the receiver, and the
    /// reader stops at its next send.
    fn read_earlier(&mut self) {
        let Some(mut before) = self.floor else {
            self.earlier = None;
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let (kind, path, conv) = (self.kind, self.path.clone(), self.conversation.clone());
        std::thread::spawn(move || loop {
            let ask = Ask { before: Some(before), ..Ask::default() };
            let Some(page) = read(kind, &path, ask, Some(&conv)) else { return };
            let next = page.next_before;
            if page.end != before || tx.send(page).is_err() {
                return;
            }
            match next {
                Some(b) if b < before => before = b,
                _ => return,
            }
        });
        self.earlier = Some(rx);
    }

    /// What was written since, read on a thread of its own; the file is
    /// resolved again there.
    fn read_tail(&mut self) {
        let (tx, rx) = std::sync::mpsc::channel();
        let (kind, record, path) = (self.kind, self.record.clone(), self.path.clone());
        let (conv, end) = (self.conversation.clone(), self.end);
        std::thread::spawn(move || {
            let _ = tx.send(read_tail(kind, &record, &path, &conv, end));
        });
        self.tail = Some(rx);
        self.walked = Instant::now();
    }

    pub(crate) fn messages(&self) -> &[Message] {
        &self.messages
    }

    /// A message's words, whole up to `ROW_MAX`.
    pub(crate) fn is_rename(&self, m: &Message) -> bool {
        m.crown.as_ref().and_then(|c| c.act).is_some_and(|i| self.acts[i].rename)
    }

    fn row_slice(&self, m: &Message) -> &str {
        let full = &self.rows[m.row].text;
        match &m.slice {
            Some(range) => full.get(range.clone()).unwrap_or(full),
            None => full,
        }
    }

    pub(crate) fn text(&self, m: &Message) -> &str {
        if let Some(i) = m.crown.as_ref().and_then(|c| c.act) {
            return self.acts.get(i).map_or("", |a| {
                if !a.body.is_empty() {
                    a.body.as_str()
                } else {
                    a.wake_detail.as_deref().unwrap_or("")
                }
            });
        }
        if let Some(h) = m.person.and_then(|i| self.person_hands.get(i)) {
            return self.whole_words(&h.reason, m);
        }
        if let Some(d) = self.answered.get(&m.key).and_then(|i| self.delivered.get(*i)) {
            return &d.shown;
        }
        match (&self.hand, m.hand) {
            (Some(h), Some(Raise::Board | Raise::Waiting)) => self.whole_words(&h.reason, m),
            _ => self.row_slice(m),
        }
    }

    /// The board's words for a hand, or its own call's where the board keeps
    /// their beginning alone (`board::mark_reason`, T-2164).
    fn whole_words<'a>(&'a self, reason: &'a str, m: &Message) -> &'a str {
        let call = self.row_slice(m);
        match reason.ends_with('…') && mesimon_core::board::mark_is_of(reason, call) {
            true => call,
            false => reason,
        }
    }

    /// The rows' messages, the board's hand among them: up on the newest
    /// call that says its words, else placed by its time.
    fn with_hand(&self) -> Vec<Message> {
        let mut out = messages(&self.rows);
        place_person_hands(&mut out, &self.rows, &self.person_hands, &self.askers);
        let Some(h) = &self.hand else { return out };
        let newest = out.iter().rposition(|m| m.hand.is_some() && m.person.is_none());
        // A mark that says its words go on (`mark_reason`) is that call: the
        // page then draws the call's whole words (T-2164).
        let is_its =
            |i: &usize| mesimon_core::board::mark_is_of(&h.reason, &self.rows[out[*i].row].text);
        match newest.filter(is_its) {
            Some(i) => out[i].hand = Some(if h.waiting { Raise::Waiting } else { Raise::Up }),
            None => place_hand(&mut out, h),
        }
        out
    }

    /// The prompts that hold the person's delivered answers (T-1607): the
    /// first unclaimed prompt whose words are the dispatched words, dated
    /// near their dispatch. Each shows the person's words in their place.
    fn place_answers(&self) -> HashMap<(u64, usize), usize> {
        let mut out = HashMap::new();
        if self.delivered.is_empty() {
            return out;
        }
        let mut by_words: HashMap<u64, Vec<&Message>> = HashMap::new();
        for m in self.messages.iter().filter(|m| may_carry(m)) {
            by_words.entry(self.prompt_keys(m).whole).or_default().push(m);
        }
        for (i, d) in self.delivered.iter().enumerate() {
            let found = by_words.get(&d.key).into_iter().flatten().find(|m| {
                !out.contains_key(&m.key)
                    && m.ms.is_none_or(|ms| {
                        ms + DELIVERED_BEFORE_MS >= d.sent_ms
                            && ms <= d.sent_ms.saturating_add(DELIVERED_AFTER_MS)
                    })
            });
            if let Some(m) = found {
                out.insert(m.key, i);
            }
        }
        out
    }

    /// The keys of a prompt's words, kept with its row; a piece of a row is
    /// read as asked.
    fn prompt_keys(&self, m: &Message) -> Rc<PromptKeys> {
        let read = || Rc::new(PromptKeys::of(self.row_slice(m), self.kind == SessionKind::Agy));
        if m.slice.is_some() {
            return read();
        }
        let mut kept = self.row_keys.borrow_mut();
        if kept.len() < self.rows.len() {
            kept.resize(self.rows.len(), None);
        }
        Rc::clone(kept[m.row].get_or_insert_with(read))
    }

    /// The rows' messages with the board's hand and the crown's acts.
    fn composed(&self) -> Vec<Message> {
        let mut out = self.with_hand();
        self.place_acts(&mut out);
        out
    }

    /// The crown's acts among the messages (T-1162): an act that carried
    /// words marks the prompt that holds them, the first not yet marked
    /// dated no earlier than the act; any other is a row of its own, after
    /// the last message written by its time. An act before the first
    /// message is placed only once the file's start is held, and one after
    /// the last only in the ticket's newest conversation.
    ///
    /// A crown's thousands of acts are placed among as many messages each
    /// time either grows, on the UI thread (T-2092): an act finds its prompt
    /// by its words and its place by its time, and the rows are joined once.
    fn place_acts(&self, out: &mut Vec<Message>) {
        use mesimon_core::crownact::{parse_wake, parse_wake_detail};
        let Some(first) = out.first().map(|m| m.key) else { return };
        let Some(first_ms) = out.iter().find_map(|m| m.ms) else { return };
        let last_ms = out.iter().rev().find_map(|m| m.ms).unwrap_or(0);
        let mut among = Among::new(self, std::mem::take(out));
        for (i, a) in self.acts.iter().enumerate() {
            // Before what is held, while the earlier pages are still
            // landing: its prompt may be among them, and a later prompt of
            // the same words is another act's (T-1289: the same wake twice).
            let unheld = self.floor.is_some();
            if unheld && a.ms + ACT_SLACK_MS < first_ms {
                continue;
            }
            let crowned = |head: &String, act, wake| Crowned {
                head: head.clone(),
                title: a.title.clone(),
                target_key: a.target_key.clone(),
                road: a.road,
                act,
                cause: a.cause.clone(),
                wake,
            };
            if let Some(w) = a.words {
                // `agy` coalesces multiple `<USER_REQUEST>` blocks sent before a
                // turn starts into one `\n`-joined `Prompt`. Split out a line
                // only when a recorded `WOKE_CROWN` act proves its exact
                // `words_key`, outside fences and blockquotes.
                let agy_wake = self.kind == SessionKind::Agy && a.wake_detail.is_some();
                let slack = if agy_wake { AGY_WAKE_SLACK_MS } else { ACT_SLACK_MS };
                let since = a.ms.saturating_sub(slack);
                let mut carried = among.carrying(w, since);
                if carried.is_none() && agy_wake {
                    carried = among.split_out(w, since);
                }
                if let Some((at, n)) = carried {
                    let m = among.piece(at, n);
                    let wake = a.wake_detail.as_ref().and_then(|_| {
                        parse_wake(self.row_slice(m), a.crown_key.as_deref()).map(Rc::new)
                    });
                    m.crown = Some(crowned(&a.head, None, wake));
                    continue;
                }
            }
            if (a.ms < first_ms && unheld) || (a.ms > last_ms && !self.newest) {
                continue;
            }
            let wake = a
                .wake_detail
                .as_deref()
                .and_then(|d| parse_wake_detail(d, a.crown_key.as_deref()).map(Rc::new));
            // No prompt held its words: the act's sentence, not a head over
            // nothing (T-1289).
            among.add(first, i, a.ms, crowned(&a.alone, Some(i), wake));
        }
        *out = among.joined();
    }

    /// The crown's acts for this conversation, as each poll reads them:
    /// true when the messages moved.
    pub(crate) fn set_acts(&mut self, acts: Vec<ActLine>, newest: bool) -> bool {
        if self.acts == acts && self.newest == newest {
            return false;
        }
        self.acts_stamp = stamp_acts(&acts, newest);
        self.acts = acts;
        self.newest = newest;
        self.rebuild();
        true
    }

    /// What the acts are, for a draw cache's key.
    pub(crate) fn acts_stamp(&self) -> u64 {
        self.acts_stamp
    }

    pub(crate) fn hand(&self) -> Option<&Hand> {
        self.hand.as_ref()
    }

    /// The board's hands for the person in this conversation (phase 1).
    pub(crate) fn person_hands(&self) -> &[PersonHand] {
        &self.person_hands
    }

    /// Who asked the hand a message is (phase 1), where it is not this
    /// conversation's own agent.
    pub(crate) fn asker_of(&self, m: &Message) -> Asker {
        m.person.and_then(|i| self.askers.get(i).copied()).unwrap_or_default()
    }

    /// The hand a message is, by its index (phase 1).
    pub(crate) fn person_hand(&self, m: &Message) -> Option<&PersonHand> {
        m.person.and_then(|i| self.person_hands.get(i))
    }

    /// The board's hands for the person, as each snapshot says them: true
    /// when the messages moved.
    pub(crate) fn set_person_hands(&mut self, hands: impl Into<BoardHands>) -> bool {
        let BoardHands { hands, askers, delivered } = hands.into();
        if self.person_hands == hands && self.askers == askers && self.delivered == delivered {
            return false;
        }
        self.person_hands = hands;
        self.askers = askers;
        self.delivered = delivered;
        self.rebuild();
        true
    }

    /// The board's hand for this conversation, as each snapshot says it:
    /// raised, it is a message (new, after the one on show); lowered, it
    /// is gone. True when the messages moved.
    pub(crate) fn set_hand(&mut self, hand: Option<Hand>) -> bool {
        if self.hand == hand {
            return false;
        }
        self.hand = hand;
        self.rebuild();
        true
    }

    /// The thought the agent is on (T-1601): the newest `Thought` row after
    /// the last prompt or reply (a raised hand's reason is neither, so a
    /// turn that raised one is still the same turn), with its time. The
    /// ticket page draws it in one bounded block while the turn runs.
    pub(crate) fn thinking(&self) -> Option<(&str, Option<u64>)> {
        trailing_thought(&self.rows).map(|r| (r.text.as_str(), r.ms))
    }

    /// Whether the conversation holds no message: a page of thoughts and
    /// steps alone.
    pub(crate) fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    /// The messages again from the rows, once per poll however many pages
    /// landed.
    fn rebuild(&mut self) {
        self.revision += 1;
        self.messages = self.composed();
        self.answered = self.place_answers();
    }

    /// Land what the earlier pages' reader sent and what the tail read
    /// found, and stat the file for another. `record` is the conversation
    /// the board says the card's agent holds now. True when the dialog's
    /// words moved.
    pub(crate) fn poll(&mut self, record: Option<(SessionKind, &str)>) -> bool {
        let mut rows = false;
        while let Some(rx) = &self.earlier {
            match rx.try_recv() {
                Ok(page) => rows |= self.prepend(page),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => self.earlier = None,
            }
        }
        let mut over = false;
        if let Some(rx) = &self.tail {
            match rx.try_recv() {
                Ok(tail) => {
                    self.tail = None;
                    if let Some(Tail { path, stat, page, over: anew }) = tail {
                        let another = path != self.path || stat.0 < self.end;
                        (self.path, self.stat) = (path, stat);
                        if anew {
                            over = true;
                            self.start_over(page, another);
                        } else {
                            rows |= self.append(page);
                        }
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.tail = None,
            }
        }
        if rows && !over {
            self.rebuild();
        }
        if let Some((kind, path)) = record {
            if (kind, Path::new(path)) != (self.kind, self.record.as_path()) {
                (self.kind, self.record) = (kind, PathBuf::from(path));
                self.again = true;
            }
        }
        if self.checked.elapsed() >= FRESH {
            self.checked = Instant::now();
            let stat = stat_of(&self.path);
            if stat != self.stat {
                self.stat = stat;
                self.again = true;
            }
            self.again |= self.kind == SessionKind::Codex && self.walked.elapsed() >= WALK;
        }
        if self.again && self.tail.is_none() {
            self.again = false;
            self.read_tail();
        }
        rows || over
    }

    /// An earlier page joins only where the held part begins.
    fn prepend(&mut self, page: Page) -> bool {
        if page.conversation != self.conversation || Some(page.end) != self.floor {
            return false;
        }
        self.floor = page.next_before;
        let mut rows = page.rows;
        self.row_keys.borrow_mut().splice(0..0, std::iter::repeat_n(None, rows.len()));
        rows.append(&mut self.rows);
        self.rows = rows;
        true
    }

    /// For a test: the rows before message `m` let go, as if only the rest
    /// had been read so far; they come back through `land_earlier`.
    #[cfg(test)]
    pub(crate) fn hold_back(&mut self, m: usize) -> Vec<TranscriptRow> {
        let rest = self.rows.split_off(self.messages[m].row);
        let earlier = std::mem::replace(&mut self.rows, rest);
        self.floor = self.rows.first().map(|r| r.at);
        self.row_keys.borrow_mut().clear();
        self.rebuild();
        earlier
    }

    /// For a test: every page before the first read has landed.
    #[cfg(test)]
    pub(crate) fn all_held(&self) -> bool {
        self.floor.is_none()
    }

    /// For a test: what was written since is read and waits for the next
    /// `poll` to land it.
    #[cfg(test)]
    pub(crate) fn read_now(&mut self) {
        let tail = read_tail(self.kind, &self.record, &self.path, &self.conversation, self.end);
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = tx.send(tail);
        self.tail = Some(rx);
    }

    /// For a test: `rows` arrive as the earlier pages' reader sends a page,
    /// landed by the next `poll`.
    #[cfg(test)]
    pub(crate) fn land_earlier(&mut self, rows: Vec<TranscriptRow>) {
        let end = self.floor.expect("rows held back");
        let from = rows.first().map_or(end, |r| r.at);
        let (tx, rx) = std::sync::mpsc::channel();
        let conversation = self.conversation.clone();
        let _ = tx.send(Page { conversation, rows, from, end, next_before: None });
        self.earlier = Some(rx);
    }

    /// What was written since the held part ends, from where its page
    /// begins.
    fn append(&mut self, page: Page) -> bool {
        if page.conversation != self.conversation || page.end == self.end {
            return false;
        }
        self.rows.retain(|r| r.at < page.from);
        self.row_keys.borrow_mut().truncate(self.rows.len());
        self.rows.extend(page.rows);
        self.end = page.end;
        true
    }
}

/// A link candidate on a transcript message, paired with an optional worker
/// ticket key (`T-803`) scoping bare PR/MR refs (`!192`, `#42`) inside a
/// crown wake row to that worker's PRs rather than the crown's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ScopedLink {
    pub link: mesimon_core::links::Link,
    pub scope_key: Option<String>,
}

/// Extract every link across `m` (`CrownAct` target key in `head`, structured
/// wake events or markdown `body`, and `cause_row`) in visual reading order,
/// deduplicated by target while skipping literal `Before`/`After` rename bodies.
pub(crate) fn message_scoped_links(t: &Transcript, m: &Message) -> Vec<ScopedLink> {
    use mesimon_core::links::{extract, Found, Link};
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut push = |link: Link, scope_key: Option<String>| {
        if seen.insert(link.target.clone()) {
            out.push(ScopedLink { link, scope_key });
        }
    };

    if let Some(key) = m.crown.as_ref().and_then(|c| c.target_key.as_ref()) {
        push(Link { label: None, target: Found::Ticket(key.clone()) }, None);
    }

    if let Some(events) = m.crown.as_ref().and_then(|c| c.wake.as_deref()) {
        for ev in events {
            let scope = ev.key.clone();
            if let Some(k) = &ev.key {
                push(Link { label: None, target: Found::Ticket(k.clone()) }, scope.clone());
            }
            let words = std::iter::once(&ev.summary).chain(&ev.qualifiers).chain(&ev.quote);
            for link in words.flat_map(|w| extract(&crate::peek::sanitize(w))) {
                push(link, scope.clone());
            }
        }
    } else if !t.is_rename(m) {
        let body = t.text(m);
        if !body.is_empty() {
            for link in extract(&crate::peek::reply_source(body)) {
                push(link, None);
            }
        }
    }

    if let Some(cause) = m.crown.as_ref().and_then(|c| c.cause.as_deref()) {
        for link in extract(&crate::peek::sanitize(cause)) {
            push(link, None);
        }
    }

    out
}

/// A conversation's messages while the crown's acts find their places in
/// them (`Transcript::place_acts`): the messages stay where they are, and
/// what is split out of one or goes after one is kept beside it.
struct Among<'a> {
    t: &'a Transcript,
    messages: Vec<Message>,
    /// The earliest time from each message to the end: the last message
    /// written by a time is the last whose entry is no later.
    earliest: Vec<u64>,
    /// The prompts an act may have carried, by the key of their words, in
    /// order; and by the key of each line `split_out` may take. A prompt
    /// already marked stays listed and is passed over.
    words: HashMap<u64, Vec<usize>>,
    lines: Option<HashMap<u64, Vec<usize>>>,
    /// What a message was split into, in its place.
    pieces: HashMap<usize, Vec<Message>>,
    /// The acts' own rows: before every message, and each after a message.
    before: std::collections::VecDeque<Message>,
    after: Vec<(usize, Message)>,
}

/// A key's place past every row of a record: the acts' own rows and the
/// hands' are keyed from here.
const PAST_ROWS: usize = usize::MAX / 2;

fn may_carry(m: &Message) -> bool {
    m.kind == RowKind::Prompt && m.crown.is_none() && m.hand.is_none()
}

/// Lists `i` under `key`, in order, once.
fn list(index: &mut HashMap<u64, Vec<usize>>, key: u64, i: usize) {
    let at = index.entry(key).or_default();
    if let Err(place) = at.binary_search(&i) {
        at.insert(place, i);
    }
}

impl<'a> Among<'a> {
    fn new(t: &'a Transcript, messages: Vec<Message>) -> Self {
        let mut earliest = vec![u64::MAX; messages.len()];
        let mut least = u64::MAX;
        for (at, m) in earliest.iter_mut().zip(&messages).rev() {
            least = least.min(m.ms.unwrap_or(u64::MAX));
            *at = least;
        }
        let mut words = HashMap::new();
        if t.acts.iter().any(|a| a.words.is_some()) {
            for (i, m) in messages.iter().enumerate().filter(|(_, m)| may_carry(m)) {
                list(&mut words, t.prompt_keys(m).whole, i);
            }
        }
        let (pieces, before, after) = Default::default();
        Among { t, messages, earliest, words, lines: None, pieces, before, after }
    }

    /// The first prompt not yet marked, dated `since` or later, whose words
    /// have the key `w`: a message, and which of its pieces.
    fn carrying(&self, w: u64, since: u64) -> Option<(usize, usize)> {
        let fits = |m: &Message| may_carry(m) && m.ms.is_none_or(|ms| ms >= since);
        self.words.get(&w)?.iter().find_map(|&i| match self.pieces.get(&i) {
            None => fits(&self.messages[i]).then_some((i, 0)),
            Some(pieces) => {
                let holds = |m: &Message| fits(m) && self.t.prompt_keys(m).whole == w;
                Some((i, pieces.iter().position(holds)?))
            }
        })
    }

    fn piece(&mut self, i: usize, n: usize) -> &mut Message {
        match self.pieces.get_mut(&i) {
            Some(pieces) => &mut pieces[n],
            None => &mut self.messages[i],
        }
    }

    /// The line with the key `w` taken out of the first prompt that may
    /// carry it, dated `since` or later: the prompt becomes one per piece,
    /// and the line's is the answer.
    fn split_out(&mut self, w: u64, since: u64) -> Option<(usize, usize)> {
        let t = self.t;
        let messages = &self.messages;
        let lines = self.lines.get_or_insert_with(|| {
            let mut lines = HashMap::new();
            for (i, m) in messages.iter().enumerate().filter(|(_, m)| may_carry(m)) {
                t.prompt_keys(m).lines.iter().for_each(|key| list(&mut lines, *key, i));
            }
            lines
        });
        let (i, n, rel) = lines.get(&w)?.iter().find_map(|&i| {
            let one = std::slice::from_ref(&messages[i]);
            let pieces = self.pieces.get(&i).map_or(one, |p| &p[..]);
            pieces.iter().enumerate().find_map(|(n, m)| {
                if !may_carry(m) || m.ms.is_some_and(|ms| ms < since) {
                    return None;
                }
                let sub = t.row_slice(m);
                let rel = sub.contains('\n').then(|| find_coalesced_wake_line(sub, w))??;
                Some((i, n, rel))
            })
        })?;
        let orig = self.piece(i, n).clone();
        let base = orig.slice.clone().unwrap_or(0..t.rows[orig.row].text.len());
        let sub = &t.rows[orig.row].text[base.clone()];
        let before = sub[..rel.start].trim_end_matches(['\r', '\n']);
        let after = &sub[rel.end..];
        let lead = after.len() - after.trim_start_matches(['\r', '\n']).len();
        let blank = |r: &std::ops::Range<usize>| t.rows[orig.row].text[r.clone()].trim().is_empty();
        let line = base.start + rel.start..base.start + rel.end;
        let mut slices = vec![base.start..base.start + before.len(), line.clone()];
        slices.push(line.end + lead..base.end);
        slices.retain(|r| *r == line || !blank(r));
        // One prompt per piece, numbered on from the row's; its steps are
        // the last one's.
        let (rec, nth) = orig.key;
        let last = slices.len() - 1;
        let parts: Vec<Message> = slices
            .iter()
            .enumerate()
            .map(|(n, slice)| Message {
                key: (rec, nth + n),
                slice: Some(slice.clone()),
                steps: if n == last { orig.steps } else { 0 },
                tools: if n == last { orig.tools.clone() } else { Vec::new() },
                ..orig.clone()
            })
            .collect();
        for m in &parts {
            let keys = t.prompt_keys(m);
            list(&mut self.words, keys.whole, i);
            for key in &keys.lines {
                list(self.lines.get_or_insert_default(), *key, i);
            }
        }
        let taken = n + slices.iter().position(|r| *r == line)?;
        let one = &self.messages[i];
        let pieces = self.pieces.entry(i).or_insert_with(|| vec![one.clone()]);
        pieces.splice(n..=n, parts);
        // The record's later rows are numbered on from the pieces.
        let own = |m: &&mut Message| m.key.0 == rec && m.key.1 < PAST_ROWS;
        pieces[n + last + 1..].iter_mut().for_each(|m| m.key.1 += last);
        for (j, m) in self.messages.iter_mut().enumerate().skip(i + 1) {
            if !own(&m) {
                break;
            }
            m.key.1 += last;
            self.pieces.get_mut(&j).into_iter().flatten().for_each(|m| m.key.1 += last);
        }
        Some((i, taken))
    }

    /// Act `i`'s own row, dated `ms`: after the last message written by then
    /// and that message's record's own rows, before the record's hand, so
    /// the keys stay in order; or before every message, under the first
    /// one's record (`first`), which no other message's key reaches.
    fn add(&mut self, first: (u64, usize), i: usize, ms: u64, crown: Crowned) {
        let row = |key, row| Message {
            key,
            kind: RowKind::Reply,
            row,
            slice: None,
            ms: Some(ms),
            steps: 0,
            tools: Vec::new(),
            hand: None,
            person: None,
            crown: Some(crown),
        };
        let nth = PAST_ROWS + i;
        let Some(mut at) = self.earliest.partition_point(|least| *least <= ms).checked_sub(1)
        else {
            let rec = first.0.saturating_sub(1);
            let top = self.messages[0].row;
            if self.before.iter().any(|m| m.ms.is_some_and(|at| at <= ms)) {
                self.before.push_back(row((rec, nth), top));
            } else {
                self.before.push_front(row((rec, i), top));
            }
            return;
        };
        let rec = self.messages[at].key.0;
        while self.messages.get(at + 1).is_some_and(|m| m.key.0 == rec && m.key.1 < nth) {
            at += 1;
        }
        self.after.push((at, row((rec, nth), self.messages[at].row)));
    }

    /// The messages with the acts' rows in their places.
    fn joined(mut self) -> Vec<Message> {
        // By message, and in the acts' own order after one.
        self.after.sort_by_key(|(at, _)| *at);
        let mut out = Vec::with_capacity(self.messages.len() + self.after.len() + 8);
        out.extend(self.before);
        let mut after = self.after.into_iter().peekable();
        for (i, m) in self.messages.into_iter().enumerate() {
            match self.pieces.remove(&i) {
                Some(pieces) => out.extend(pieces),
                None => out.push(m),
            }
            while let Some((_, act)) = after.next_if(|(at, _)| *at == i) {
                out.push(act);
            }
        }
        out
    }
}

/// The keys of a prompt's words (`crownact::words_key`): of all of them,
/// and of each line an act may have carried where `agy` joined several
/// sends into the one prompt.
struct PromptKeys {
    whole: u64,
    lines: Vec<u64>,
}

impl PromptKeys {
    fn of(text: &str, joined: bool) -> Self {
        use mesimon_core::crownact::words_key;
        let lines = if joined && text.contains('\n') { wake_lines(text) } else { Vec::new() };
        let lines = lines.into_iter().map(|line| words_key(&text[line])).collect();
        PromptKeys { whole: words_key(text), lines }
    }
}

/// The lines of a prompt an act's words may be: outside fences and
/// blockquotes, not blank.
fn wake_lines(sub: &str) -> Vec<std::ops::Range<usize>> {
    use mesimon_core::links::{fence_closes, fence_open};
    let mut out = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    let mut pos = 0;
    for raw_line in sub.split('\n') {
        let start = pos;
        let end = start + raw_line.len();
        pos = (end + 1).min(sub.len());
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some((ch, len)) = fence {
            if fence_closes(line, ch, len) {
                fence = None;
            }
            continue;
        }
        if let Some((ch, len, _)) = fence_open(line) {
            fence = Some((ch, len));
            continue;
        }
        let trimmed = line.trim_start();
        if !trimmed.is_empty() && !trimmed.starts_with('>') {
            out.push(start..end);
        }
    }
    out
}

fn find_coalesced_wake_line(sub: &str, want_words: u64) -> Option<std::ops::Range<usize>> {
    use mesimon_core::crownact::words_key;
    wake_lines(sub).into_iter().find(|line| words_key(&sub[line.clone()]) == want_words)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    impl Transcript {
        /// `place_acts` as it was until T-2092: a scan of the messages for
        /// each act, and each row put in among them as it comes. What the
        /// quick way is checked against.
        fn place_acts_by_scan(&self, out: &mut Vec<Message>) {
            use mesimon_core::crownact::{parse_wake, parse_wake_detail, words_key};
            let Some(first) = out.first().map(|m| m.key) else { return };
            if out.iter().all(|m| m.ms.is_none()) {
                return;
            }
            let first_ms = out.iter().find_map(|m| m.ms).unwrap_or(0);
            let last_ms = out.iter().rev().find_map(|m| m.ms).unwrap_or(0);
            // A prompt's key by its row and slice, hashed the first time an act
            // asks: an act whose words no prompt holds asks every later one.
            let mut keys: HashMap<(usize, Option<std::ops::Range<usize>>), u64> = HashMap::new();
            for (i, a) in self.acts.iter().enumerate() {
                // Before what is held, while the earlier pages are still
                // landing: its prompt may be among them, and a later prompt of
                // the same words is another act's (T-1289: the same wake twice).
                let unheld = self.floor.is_some();
                if unheld && a.ms + ACT_SLACK_MS < first_ms {
                    continue;
                }
                let crowned = |head: &String, act, wake| Crowned {
                    head: head.clone(),
                    title: a.title.clone(),
                    target_key: a.target_key.clone(),
                    road: a.road,
                    act,
                    cause: a.cause.clone(),
                    wake,
                };
                if let Some(w) = a.words {
                    let slack = if self.kind == SessionKind::Agy && a.wake_detail.is_some() {
                        AGY_WAKE_SLACK_MS
                    } else {
                        ACT_SLACK_MS
                    };
                    let carried = out.iter().position(|m| {
                        m.kind == RowKind::Prompt
                            && m.crown.is_none()
                            && m.hand.is_none()
                            && m.ms.is_none_or(|ms| ms + slack >= a.ms)
                            && *keys
                                .entry((m.row, m.slice.clone()))
                                .or_insert_with(|| words_key(self.row_slice(m)))
                                == w
                    });
                    if let Some(j) = carried {
                        let wake = a.wake_detail.as_ref().and_then(|_| {
                            parse_wake(self.row_slice(&out[j]), a.crown_key.as_deref()).map(Rc::new)
                        });
                        out[j].crown = Some(crowned(&a.head, None, wake));
                        continue;
                    }
                    // `agy` coalesces multiple `<USER_REQUEST>` blocks sent before a
                    // turn starts into one `\n`-joined `Prompt`. Split out a line
                    // only when a recorded `WOKE_CROWN` act proves its exact
                    // `words_key`, outside fences and blockquotes.
                    if self.kind == SessionKind::Agy && a.wake_detail.is_some() {
                        let coalesced = out.iter().enumerate().find_map(|(j, m)| {
                            if m.kind != RowKind::Prompt
                                || m.crown.is_some()
                                || m.hand.is_some()
                                || !m.ms.is_none_or(|ms| ms + slack >= a.ms)
                            {
                                return None;
                            }
                            let sub = self.row_slice(m);
                            if !sub.contains('\n') {
                                return None;
                            }
                            find_coalesced_wake_line(sub, w).map(|rel| (j, rel))
                        });
                        if let Some((j, rel)) = coalesced {
                            let full_len = self.rows[out[j].row].text.len();
                            let base = out[j].slice.clone().unwrap_or(0..full_len);
                            let sub = &self.rows[out[j].row].text[base.clone()];
                            let before_trimmed = sub[..rel.start].trim_end_matches(['\r', '\n']);
                            let after_raw = &sub[rel.end..];
                            let after_lead =
                                after_raw.len() - after_raw.trim_start_matches(['\r', '\n']).len();
                            let after_trimmed = &after_raw[after_lead..];

                            let orig = out.remove(j);
                            let (rec, nth) = orig.key;
                            let wake_range = (base.start + rel.start)..(base.start + rel.end);
                            let wake_line = &self.rows[orig.row].text[wake_range.clone()];
                            let wake = parse_wake(wake_line, a.crown_key.as_deref()).map(Rc::new);

                            // One prompt per piece, numbered on from the row's.
                            let part = |n: usize, slice, crown| Message {
                                key: (rec, nth + n),
                                kind: RowKind::Prompt,
                                row: orig.row,
                                slice: Some(slice),
                                ms: orig.ms,
                                steps: 0,
                                tools: Vec::new(),
                                hand: None,
                                person: None,
                                crown,
                            };
                            let mut parts: Vec<Message> = Vec::with_capacity(3);
                            if !before_trimmed.trim().is_empty() {
                                let slice = base.start..(base.start + before_trimmed.len());
                                parts.push(part(0, slice, None));
                            }
                            let crown = Some(crowned(&a.head, None, wake));
                            parts.push(part(parts.len(), wake_range, crown));
                            if !after_trimmed.trim().is_empty() {
                                let slice = (base.start + rel.end + after_lead)..base.end;
                                parts.push(part(parts.len(), slice, None));
                            }
                            if let Some(last_part) = parts.last_mut() {
                                last_part.steps = orig.steps;
                                last_part.tools = orig.tools;
                            }
                            let shift = parts.len().saturating_sub(1);
                            if shift > 0 {
                                for later in &mut out[j..] {
                                    if later.key.0 != rec || later.key.1 >= usize::MAX / 2 {
                                        break;
                                    }
                                    later.key.1 += shift;
                                }
                            }
                            out.splice(j..j, parts);
                            continue;
                        }
                    }
                }
                if (a.ms < first_ms && unheld) || (a.ms > last_ms && !self.newest) {
                    continue;
                }
                let at = out.iter().rposition(|m| m.ms.is_some_and(|ms| ms <= a.ms));
                let (index, key, row) = match at {
                    Some(mut at) => {
                        // After the record's own rows, before its hand: the
                        // keys stay in order.
                        let (rec, nth) = (out[at].key.0, usize::MAX / 2 + i);
                        while out.get(at + 1).is_some_and(|m| m.key.0 == rec && m.key.1 < nth) {
                            at += 1;
                        }
                        (at + 1, (rec, nth), out[at].row)
                    }
                    // Before every message: under the first one's record,
                    // which no other message's key reaches.
                    None => (0, (first.0.saturating_sub(1), i), out[0].row),
                };
                let wake = a
                    .wake_detail
                    .as_deref()
                    .and_then(|d| parse_wake_detail(d, a.crown_key.as_deref()).map(Rc::new));
                out.insert(
                    index,
                    Message {
                        key,
                        kind: RowKind::Reply,
                        row,
                        slice: None,
                        ms: Some(a.ms),
                        steps: 0,
                        tools: Vec::new(),
                        hand: None,
                        person: None,
                        // No prompt held its words: the act's sentence, not
                        // a head over nothing (T-1289).
                        crown: Some(crowned(&a.alone, Some(i), wake)),
                    },
                );
            }
        }
    }

    /// A small deterministic generator: the cases are the same every run.
    struct Dice(u64);
    impl Dice {
        fn roll(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }
    }

    fn any_transcript(d: &mut Dice) -> Transcript {
        let words = ["wake one", "wake two", "wake three", "wake four", "fix it", "> wake one"];
        let said = |d: &mut Dice, n: u64| {
            let lines = (0..=d.roll(n)).map(|_| match d.roll(9) {
                0 => "```",
                1 => "",
                _ => words[d.roll(words.len() as u64) as usize],
            });
            lines.collect::<Vec<_>>().join(if d.roll(5) == 0 { "\r\n" } else { "\n" })
        };
        let n = 1 + d.roll(14);
        let mut rows = Vec::new();
        let (mut at, mut ms) = (d.roll(2) * 50, 100_000);
        for _ in 0..n {
            if d.roll(3) > 0 {
                at += 10;
            }
            ms = (ms + d.roll(9) * 1_000).saturating_sub(d.roll(6) * 800);
            let kind = [RowKind::Prompt, RowKind::Prompt, RowKind::Reply, RowKind::Tool];
            let kind = kind[d.roll(4) as usize];
            let ms = (d.roll(12) > 0).then_some(ms);
            rows.push(TranscriptRow { at, kind, text: said(d, 4), ms });
        }
        let hands: Vec<PersonHand> = (0..d.roll(4))
            .map(|i| PersonHand {
                waiting: false,
                id: format!("h{i}"),
                ms: 95_000 + d.roll(40) * 1_000,
                reason: "Which?".into(),
                closed: (d.roll(2) == 0).then(|| "answered".into()),
                typed: false,
                latest: None,
                parts: None,
            })
            .collect();
        let kind = [SessionKind::Agy, SessionKind::Claude][d.roll(3) as usize / 2];
        let page = Page { rows, next_before: (d.roll(4) == 0).then_some(1), ..Page::default() };
        let (record, path) = (PathBuf::new(), PathBuf::new());
        let first = FirstRead { kind, record, path, stat: (0, 0), ident: None, page };
        let hand = (d.roll(4) == 0).then(|| Hand {
            waiting: false,
            reason: "Look?".into(),
            ms: 95_000 + d.roll(40) * 1_000,
        });
        let mut t = Transcript::from_first(first, hand, hands);
        t.newest = d.roll(3) > 0;
        t.acts = (0..d.roll(24))
            .map(|i| {
                let mut act = ActLine {
                    ms: 88_000 + d.roll(60) * 1_000,
                    head: format!("act {i}"),
                    alone: format!("act {i} alone"),
                    title: String::new(),
                    target_key: None,
                    crown_key: None,
                    wake_detail: None,
                    road: false,
                    body: String::new(),
                    rename: false,
                    cause: None,
                    words: None,
                };
                if d.roll(3) > 0 {
                    act.words = Some(mesimon_core::crownact::words_key(&said(d, 1)));
                    act.wake_detail = (d.roll(4) > 0).then(|| "T-1 delivered".into());
                }
                act
            })
            .collect();
        t
    }

    /// Acts placed by their words and their time are where a scan of the
    /// whole conversation puts them (T-2092): the same rows, keys, pieces
    /// and marks, whatever order the acts and the messages are dated in.
    #[test]
    fn acts_are_placed_as_a_scan_of_every_message_places_them() {
        let mut d = Dice(0x2092);
        let (mut marked, mut split, mut alone, mut before) = (0, 0, 0, 0);
        for case in 0..20_000 {
            let t = any_transcript(&mut d);
            let (mut quick, mut scanned) = (t.with_hand(), t.with_hand());
            let base = quick.len();
            t.place_acts(&mut quick);
            t.place_acts_by_scan(&mut scanned);
            assert_eq!(quick, scanned, "case {case}: {:#?}\n{:#?}", t.rows, t.acts);
            let own = |m: &&Message| m.crown.as_ref().is_some_and(|c| c.act.is_some());
            let acts = quick.iter().filter(own).count();
            marked += quick.iter().filter(|m| m.crown.is_some()).count() - acts;
            alone += acts;
            split += usize::from(quick.len() - acts > base);
            before += usize::from(quick.first().as_ref().is_some_and(own));
        }
        // Every road was taken, many times.
        for (road, n) in
            [("marked", marked), ("split", split), ("alone", alone), ("before", before)]
        {
            assert!(n > 1_000, "{road}: {n}");
        }
    }

    fn row(at: u64, kind: RowKind, text: &str) -> TranscriptRow {
        TranscriptRow { at, kind, text: text.into(), ms: None }
    }

    /// T-2066: a hand an assistant answered or acknowledged says so on its
    /// closed head, by the name the answer kept; the person's own answer
    /// reads as before.
    #[test]
    fn a_closed_hand_names_the_assistant_that_passed_on_its_answer() {
        use mesimon_core::person_hand::{AssistantHandOrigin, ClosedHand, HandResponse, ANSWERED};
        let closed = |closed_by: &str, name: Option<&str>| {
            let mut c =
                ClosedHand { closed_by: closed_by.into(), closed_ms: 1, ..Default::default() };
            c.hand.by = "agent:a".into();
            let assistant =
                name.map(|n| AssistantHandOrigin { name: n.into(), ..Default::default() });
            let response: HandResponse = serde_json::from_value(serde_json::json!({
                "revision": 1, "kind": "answer", "text": "Ship",
            }))
            .expect("a response");
            c.hand.details.responses.push(HandResponse { assistant, ..response });
            c
        };
        let said = |c: &ClosedHand| closed_clause(c, "claude");
        assert!(said(&closed(ANSWERED, Some("Claude"))).starts_with("answered through Claude "));
        assert!(said(&closed("assistant:g", Some("Claude")))
            .starts_with("acknowledged through Claude "));
        assert!(said(&closed(ANSWERED, Some(""))).starts_with("answered through an assistant "));
        let own = said(&closed(ANSWERED, None));
        assert!(own.starts_with("answered ") && !own.contains("through"), "{own}");
    }

    /// The crown's own conversation names the ticket each act touched and
    /// says no cause (its own prompts above say it); a worker's says "this
    /// ticket" and why; the words the board carried head their prompt with
    /// whose they were, across boards with the bolt.
    #[test]
    fn the_crown_s_page_names_the_ticket_and_the_worker_s_says_why() {
        use mesimon_core::crownact::{words_key, Cause, CrownAct, BOARD_REPLIED};
        let mut board = mesimon_core::board::Board::default();
        let worker = ulid::Ulid(14);
        let t: mesimon_core::board::Ticket = serde_json::from_value(serde_json::json!({
            "id": worker, "short_key": "T-14", "title": "Fix login", "column": "TODO",
            "order": "a", "created_at": "@1",
        }))
        .expect("a ticket");
        board.tickets.push(t);
        use mesimon_core::board::AgentProvider;
        use mesimon_core::tier::{Book, MachineTiers, Tier};
        let opus = ulid::Ulid(77).to_string();
        let tiers = MachineTiers {
            default_tier: None,
            tiers: vec![Tier {
                id: opus.clone(),
                name: "Opus".into(),
                provider: AgentProvider::ClaudeCode,
                model: "opus".into(),
                effort: Default::default(),
                description: String::new(),
            }],
        };
        let crown = ulid::Ulid(1);
        let started = |at_ms, detail: &str| CrownAct {
            at_ms,
            crown,
            ticket: worker,
            act: "started".into(),
            detail: detail.into(),
            previous_title: None,
            words: None,
            cause: None,
            msg: None,
            why: String::new(),
        };
        let acts = [
            // An older line holds the tier's id: named, or left unsaid.
            started(3, &opus),
            started(4, &ulid::Ulid(78).to_string()),
            CrownAct {
                at_ms: 5,
                crown,
                ticket: worker,
                act: "merged".into(),
                detail: String::new(),
                previous_title: None,
                words: None,
                cause: Some(Cause::Person),
                msg: None,
                why: String::new(),
            },
            CrownAct {
                at_ms: 6,
                crown,
                ticket: crown,
                act: BOARD_REPLIED.into(),
                detail: "relay".into(),
                previous_title: None,
                words: Some(words_key("cookie path stays")),
                cause: None,
                msg: None,
                why: String::new(),
            },
            CrownAct {
                act: "renamed".into(),
                previous_title: Some("First title".into()),
                detail: "Second title".into(),
                cause: Some(Cause::Person),
                ..started(7, "")
            },
            // Another crown's act on another ticket: neither page's.
            CrownAct {
                at_ms: 7,
                crown: ulid::Ulid(9),
                ticket: ulid::Ulid(8),
                act: "moved".into(),
                detail: String::new(),
                previous_title: None,
                words: None,
                cause: None,
                msg: None,
                why: String::new(),
            },
        ];
        let own = acts_of(&board, &Book::new(&tiers, &board), &acts, crown);
        let heads: Vec<_> =
            own.iter().map(|a| (a.head.as_str(), a.road, a.cause.clone())).collect();
        assert_eq!(
            heads,
            vec![
                ("crown started T-14's agent on Opus", false, None),
                ("crown started T-14's agent", false, None),
                ("crown merged T-14's branch", false, None),
                ("the relay board's crown replied", true, None),
                ("crown renamed T-14", false, None),
            ]
        );
        assert_eq!(own[3].words, Some(words_key("cookie path stays")));
        let theirs = acts_of(&board, &Book::new(&tiers, &board), &acts, worker);
        assert_eq!(theirs.len(), 4);
        assert_eq!(theirs[3].head, "crown renamed this ticket");
        assert_eq!(theirs[3].body, "Before  First title\nAfter   Second title");
        assert_eq!(own[4].body, theirs[3].body);
        assert_eq!(theirs[3].cause.as_deref(), Some("after you asked the crown"));
        assert_eq!(theirs[0].head, "crown started this ticket's agent on Opus");
        assert_eq!(theirs[2].head, "crown merged this ticket's branch");
        assert_eq!(theirs[2].cause.as_deref(), Some("after you asked the crown"));
    }

    #[test]
    fn steps_belong_to_the_message_before_them() {
        let rows = [
            row(0, RowKind::Tool, "Read orphan.rs"),
            row(10, RowKind::Prompt, "fix it"),
            row(20, RowKind::Reply, "reading first"),
            row(20, RowKind::Tool, "Read src/main.rs"),
            row(30, RowKind::Tool, "Bash(cargo test)"),
            row(40, RowKind::Tool, "Read src/lib.rs"),
            row(50, RowKind::Reply, "done"),
        ];
        let m = messages(&rows);
        assert_eq!(m.len(), 3, "a step before every message is no message's");
        assert_eq!((m[0].steps, m[1].steps, m[2].steps), (0, 3, 0));
        assert_eq!(m[1].tools, ["Read", "Bash"], "each tool once, in order");
        assert_eq!(m[1].key, (21, 0));
        assert_eq!(m[2].key, (51, 0));
    }

    #[test]
    fn a_thought_is_never_a_message_and_the_newest_trailing_one_is_the_thinking() {
        let thinking = |rows: &[TranscriptRow]| trailing_thought(rows).map(|r| r.text.clone());
        let mut rows = vec![
            row(10, RowKind::Prompt, "fix it"),
            row(20, RowKind::Thought, "checking main first"),
            row(20, RowKind::Tool, "read_file main.rs"),
            row(30, RowKind::Thought, "running the unit suite"),
            row(30, RowKind::Tool, "run_command cargo test"),
            row(35, RowKind::Tool, "read_file live.rs"),
        ];
        let working = messages(&rows);
        assert_eq!(
            working.iter().map(|m| (m.kind, m.steps)).collect::<Vec<_>>(),
            [(RowKind::Prompt, 3)],
            "the steps count on the prompt from the first, as they will once the reply lands"
        );
        assert_eq!(working[0].tools, ["read_file", "run_command"]);
        assert_eq!(thinking(&rows).as_deref(), Some("running the unit suite"));

        // An interrupt notice is no turn of its own: the thought is still the
        // newest (the page shows it only while a turn runs, and only its own).
        rows.push(row(40, RowKind::Notice, "interrupted"));
        assert_eq!(
            messages(&rows).iter().map(|m| m.kind).collect::<Vec<_>>(),
            [RowKind::Prompt, RowKind::Notice]
        );
        assert_eq!(thinking(&rows).as_deref(), Some("running the unit suite"));

        // Raising a hand emits `(Tool, "raise_hand")` + `(Reply, reason)` on
        // an unfinished turn: the turn is still thinking under the hand.
        let mut handed = rows[..6].to_vec();
        handed.extend(TranscriptRow::hand(40, "raise_hand", "Which option?", None));
        assert_eq!(
            messages(&handed).iter().map(|m| (m.kind, m.hand, m.steps)).collect::<Vec<_>>(),
            [(RowKind::Prompt, None, 4), (RowKind::Reply, Some(Raise::Down), 0)],
        );
        assert_eq!(thinking(&handed).as_deref(), Some("running the unit suite"));
        handed.push(row(50, RowKind::Reply, "Going with option A."));
        assert_eq!(thinking(&handed), None, "a real reply ends the thinking");

        // A new prompt ends it too, and the earlier turn's steps stay put.
        let mut resumed = rows.clone();
        resumed.push(row(50, RowKind::Prompt, "try again"));
        assert_eq!(
            messages(&resumed).iter().map(|m| (m.kind, m.steps)).collect::<Vec<_>>(),
            [(RowKind::Prompt, 3), (RowKind::Notice, 0), (RowKind::Prompt, 0)]
        );
        assert_eq!(thinking(&resumed), None);

        // Thoughts arriving while the reader is on the prompt are not new
        // messages; the real reply is one.
        let dir = scratch("thought-unseen");
        let path = dir.join("t.jsonl");
        std::fs::write(&path, lines(&[("user", "fix it")])).unwrap();
        let mut t = Transcript::open(&rec(&path), None).expect("opened on prompt");
        t.rows = vec![
            row(10, RowKind::Prompt, "fix it"),
            row(20, RowKind::Thought, "first thought"),
            row(30, RowKind::Thought, "second thought"),
        ];
        t.rebuild();
        assert_eq!(texts(&t), ["fix it"], "thoughts are not messages");
        assert_eq!(t.thinking().map(|(text, _)| text), Some("second thought"));
        t.rows.push(row(40, RowKind::Reply, "Fixed."));
        t.rebuild();
        assert_eq!(texts(&t), ["fix it", "Fixed."], "the real reply is one");
        assert_eq!(t.thinking(), None);
        // A page of thoughts alone holds no message, while the page draws
        // its thinking block.
        t.rows =
            vec![row(60, RowKind::Thought, "only a thought"), row(60, RowKind::Tool, "Read a.rs")];
        t.rebuild();
        assert!(t.is_empty());
        assert_eq!(t.thinking().map(|(text, _)| text), Some("only a thought"));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn timed(at: u64, kind: RowKind, text: &str, ms: u64) -> TranscriptRow {
        TranscriptRow { at, kind, text: text.into(), ms: Some(ms) }
    }

    /// A raised hand (T-1155) is a message where it was raised: after the
    /// record written in or before its second, before what came later.
    #[test]
    fn a_hand_lands_among_the_messages_by_its_time() {
        let rows = [
            timed(10, RowKind::Prompt, "fix it", 1_000),
            timed(20, RowKind::Reply, "two ways; asking", 5_400),
            timed(20, RowKind::Reply, "and a second row", 5_400),
            timed(30, RowKind::Tool, "mcp__mesimon__raise_hand", 5_600),
            timed(40, RowKind::Reply, "waiting on the person", 9_000),
        ];
        let hand = Hand { waiting: false, ms: 5_000, reason: "Auth0 or cookie?".into() };
        let mut m = messages(&rows);
        place_hand(&mut m, &hand);
        let hands: Vec<usize> = (0..m.len()).filter(|&i| m[i].hand.is_some()).collect();
        assert_eq!(hands, [3], "after its second's record, before what came after: {m:?}");
        assert!(m.windows(2).all(|w| w[0].key < w[1].key), "keys stay in order: {m:?}");
        assert_eq!(m[3].ms, Some(5_000));
        // No clock in the file: the hand is the newest thing said.
        let bare = [row(10, RowKind::Prompt, "fix it"), row(20, RowKind::Reply, "asking")];
        let mut m = messages(&bare);
        place_hand(&mut m, &hand);
        assert!(m.last().is_some_and(|m| m.hand == Some(Raise::Board)), "{m:?}");
        // Every message held came later: the ask is not in what is held.
        let later = [timed(10, RowKind::Prompt, "after a /clear", 60_000)];
        let mut m = messages(&later);
        place_hand(&mut m, &hand);
        assert!(!m.iter().any(|m| m.hand.is_some()), "{m:?}");
    }

    /// A `raise_hand` call's reason row (T-1155) is a hand for good: down
    /// with no hand on the board, up while the board's hand says its words.
    #[test]
    fn the_files_hands_stay_and_the_newest_with_the_boards_words_is_up() {
        let rows = [
            timed(10, RowKind::Prompt, "fix it", 1_000),
            timed(20, RowKind::Tool, "mcp__mesimon__raise_hand", 2_000),
            timed(20, RowKind::Reply, "first ask", 2_000),
            timed(30, RowKind::Prompt, "answered", 3_000),
            timed(40, RowKind::Tool, "Read raise_hand.rs", 4_000),
            timed(40, RowKind::Reply, "a reply after a step, no hand", 4_000),
            timed(50, RowKind::Tool, "mcp__mesimon__raise_hand", 5_000),
            timed(50, RowKind::Reply, "second\nask", 5_000),
        ];
        let marks = |t: &[Message]| t.iter().map(|m| m.hand).collect::<Vec<_>>();
        let down = Some(Raise::Down);
        assert_eq!(marks(&messages(&rows)), [None, down, None, None, down]);
        let dir = scratch("file-hands");
        let path = dir.join("t.jsonl");
        std::fs::write(&path, lines(&[("user", "x")])).unwrap();
        let mut held = Transcript::open(&rec(&path), None).expect("a conversation");
        held.rows = rows.to_vec();
        held.rebuild();
        // The board's hand up with the newest call's words: that one is up.
        held.set_hand(Some(Hand { waiting: false, ms: 5_000, reason: "second ask".into() }));
        let up = Some(Raise::Up);
        assert_eq!(marks(held.messages()), [None, down, None, None, up]);
        // Up with words the file does not hold yet: the board's, placed.
        held.set_hand(Some(Hand { waiting: false, ms: 6_000, reason: "third ask".into() }));
        let board = Some(Raise::Board);
        assert_eq!(marks(held.messages()), [None, down, None, None, down, board]);
        assert_eq!(held.text(&held.messages()[5]), "third ask");
        // Down: every call stays, quiet.
        held.set_hand(None);
        assert_eq!(marks(held.messages()), [None, down, None, None, down]);
        // Native hands (phase 1): identity and original position govern the
        // match. The first call's hand was reworded; two hands went up in
        // the second call's second, one of them with no call held.
        let native = |id: &str, ms: u64, reason: &str| PersonHand {
            waiting: false,
            id: id.into(),
            ms,
            reason: reason.into(),
            closed: None,
            typed: false,
            latest: None,
            parts: None,
        };
        held.set_person_hands(vec![
            native("h1", 2_000, "first ask, reworded"),
            native("h2", 5_000, "second ask"),
            native("h3", 5_000, "a third ask"),
        ]);
        let board = Some(Raise::Board);
        assert_eq!(marks(held.messages()), [None, up, None, None, up, board]);
        let words: Vec<&str> = held.messages().iter().map(|m| held.text(m)).collect();
        assert_eq!(words[1], "first ask, reworded");
        assert_eq!(words[4], "second ask");
        assert_eq!(words[5], "a third ask");
        let ids: Vec<_> =
            held.messages().iter().filter_map(|m| held.person_hand(m)).map(|h| &h.id).collect();
        assert_eq!(ids, ["h1", "h2", "h3"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// T-1643: a long conversation opens on its tail page. The closed
    /// hands raised before it are not piled up as the page's head: each
    /// joins where it was raised once its page lands. An open hand older
    /// than the page still shows, so it can be answered or lowered.
    #[test]
    fn closed_hands_older_than_the_held_page_wait_for_their_page() {
        let dir = scratch("older-hands");
        let path = dir.join("t.jsonl");
        std::fs::write(&path, lines(&[("user", "x")])).unwrap();
        let mut t = Transcript::open(&rec(&path), None).expect("a conversation");
        t.rows = vec![
            timed(10, RowKind::Prompt, "day one", 1_000),
            timed(20, RowKind::Reply, "asked twice", 2_000),
            timed(30, RowKind::Prompt, "day two", 100_000),
            timed(40, RowKind::Reply, "working", 101_000),
        ];
        t.rebuild();
        let hand = |id: &str, ms: u64, closed: bool| PersonHand {
            waiting: false,
            id: id.into(),
            ms,
            reason: format!("ask {id}"),
            closed: closed.then(|| "lowered by you".into()),
            typed: false,
            latest: None,
            parts: None,
        };
        t.set_person_hands(vec![
            hand("c1", 2_100, true),
            hand("c2", 2_200, true),
            hand("open", 50_000, false),
            hand("c3", 102_000, true),
        ]);
        let whole = [
            "day one",
            "asked twice",
            "ask c1",
            "ask c2",
            "ask open",
            "day two",
            "working",
            "ask c3",
        ];
        assert_eq!(texts(&t), whole);
        let day_two = t.messages().iter().position(|m| t.text(m) == "day two").unwrap();
        let earlier = t.hold_back(day_two);
        assert_eq!(
            texts(&t),
            ["ask open", "day two", "working", "ask c3"],
            "the older closed hands wait for their page; the open one and a closed one in the \
             page stay"
        );
        assert_eq!(t.messages()[0].hand, Some(Raise::Board));
        assert!(t.messages().windows(2).all(|w| w[0].key < w[1].key), "{:?}", t.messages());
        t.land_earlier(earlier);
        assert!(t.poll(None), "the earlier page lands");
        assert_eq!(texts(&t), whole, "each closed hand joins where it was raised");
        assert!(t.messages().windows(2).all(|w| w[0].key < w[1].key), "{:?}", t.messages());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The conversation's hand follows the board's (phase 1): raised, a new
    /// message at its raise time, whose words are the reason; lowered, the
    /// same row for good, quiet, saying who closed it.
    #[test]
    fn a_raised_hand_is_new_and_a_lowered_one_is_gone() {
        let dir = scratch("raised");
        let path = dir.join("t.jsonl");
        std::fs::write(&path, lines(&[("user", "pick one"), ("a", "asking")])).unwrap();
        let mut t = Transcript::open(&rec(&path), None).expect("a conversation");
        let hand = PersonHand {
            waiting: false,
            id: "h1".into(),
            ms: 0,
            reason: "Auth0 or cookie?".into(),
            closed: None,
            typed: false,
            latest: None,
            parts: None,
        };
        assert!(t.set_person_hands(vec![hand.clone()]));
        assert!(!t.set_person_hands(vec![hand.clone()]), "the same hand moves nothing");
        assert_eq!(t.messages().len(), 3);
        let on = t.messages().last().map(|m| (m.hand, t.text(m)));
        assert_eq!(on, Some((Some(Raise::Board), "Auth0 or cookie?")));
        let closed =
            PersonHand { waiting: false, closed: Some("lowered by you".into()), ..hand.clone() };
        assert!(t.set_person_hands(vec![closed]));
        assert_eq!(texts(&t), ["pick one", "asking", "Auth0 or cookie?"]);
        let on =
            t.messages().last().map(|m| (m.hand, t.person_hand(m).and_then(|h| h.closed.clone())));
        assert_eq!(on, Some((Some(Raise::Down), Some("lowered by you".into()))));
        // Opened with the hand up, it is the newest message.
        let t = Transcript::open_with(&rec(&path), None, vec![hand]).expect("a conversation");
        assert!(t.messages().last().is_some_and(|m| m.hand.is_some()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// T-1289, from a board's files (words replaced, fields as written):
    /// the crown's ask to a worker, the worker's prompt of it on the mod's
    /// fill road, and a wake the board sent the crown twice in a day.
    const ASKED_AT: u64 = 1_794_848_150_974;
    const ASK: &str = "Crown — last retarget tonight: the owner approved two more.\n\n\
        1. Wait for the new build.\n2. Run the dialog checks again.\n\nReport as before.";
    const WAKE: &str = "T-472 \"Group by\" merged (merge_state ahead → merged) ∙ \
        get_ticket key=T-472 for state and notes";

    fn said_at(ts: &str, kind: &str, text: &str, extra: serde_json::Value) -> String {
        let mut v = match kind {
            "user" => serde_json::json!({
                "type": "user",
                "message": { "role": "user", "content": text },
            }),
            _ => serde_json::json!({
                "type": "assistant",
                "message": { "role": "assistant", "content": [{ "type": "text", "text": text }] },
            }),
        };
        v["uuid"] = format!("{kind}-{ts}").into();
        v["timestamp"] = ts.into();
        v["isSidechain"] = false.into();
        v["userType"] = "external".into();
        if let (Some(v), Some(extra)) = (v.as_object_mut(), extra.as_object()) {
            v.extend(extra.clone());
        }
        format!("{v}\n")
    }

    /// The crown's ask is the worker's prompt, headed as the crown's; where
    /// no prompt holds it (the crown's own page, which holds the call and
    /// not the words, or a worker's before the words land) the row says the
    /// act's sentence, never a bare head over nothing. A wake sent twice
    /// marks its own prompt, not the other's.
    #[test]
    fn a_crown_ask_no_prompt_holds_says_its_sentence() {
        use mesimon_core::crownact::{words_key, Cause, CrownAct, WOKE_CROWN};
        let crown = ulid::Ulid(1);
        let worker = ulid::Ulid(479);
        let mut board = mesimon_core::board::Board::default();
        for (id, key, title) in [(crown, "T-1", "Crown"), (worker, "T-479", "Staging tester")] {
            board.tickets.push(
                serde_json::from_value(serde_json::json!({
                    "id": id, "short_key": key, "title": title, "column": "TODO",
                    "order": "a", "created_at": "@1",
                }))
                .expect("a ticket"),
            );
        }
        let act = |at_ms, ticket, act: &str, detail: &str, words, cause| CrownAct {
            at_ms,
            crown,
            ticket,
            act: act.into(),
            detail: detail.into(),
            previous_title: None,
            words,
            cause,
            msg: None,
            why: String::new(),
        };
        let acts = [
            act(1_794_836_565_418, crown, WOKE_CROWN, "T-472 merged", Some(words_key(WAKE)), None),
            act(1_794_847_835_692, crown, WOKE_CROWN, "T-472 merged", Some(words_key(WAKE)), None),
            act(1_794_848_133_400, worker, "tagged", "MAINTENANCE", None, Some(Cause::Person)),
            act(ASKED_AT, worker, "asked", "", Some(words_key(ASK)), Some(Cause::Person)),
        ];
        let tiers = mesimon_core::tier::MachineTiers::default();
        let book = mesimon_core::tier::Book::new(&tiers, &board);
        let heads = |t: &Transcript| -> Vec<(String, String)> {
            let ms = t.messages().iter();
            ms.filter_map(|m| Some((m.crown.as_ref()?.head.clone(), t.text(m).to_string())))
                .collect()
        };
        let dir = scratch("crown-ask");

        // The worker's page, its prompt landed: the crown's, with its words.
        let prompt = serde_json::json!({
            "origin": { "kind": "human" }, "promptSource": "typed", "turnOrigin": "human",
            "turnPosition": { "promptIndex": 2, "turnIndex": 8 }, "entrypoint": "cli",
        });
        let before =
            said_at("2026-11-16T16:50:24.765Z", "a", "Selectors noted.", Default::default());
        let after =
            said_at("2026-11-16T16:56:02.286Z", "a", "Watching for the build.", Default::default());
        let path = dir.join("worker.jsonl");
        let whole = [
            before.clone(),
            said_at("2026-11-16T16:55:51.062Z", "user", ASK, prompt),
            after.clone(),
        ]
        .concat();
        std::fs::write(&path, whole).unwrap();
        let mut t = Transcript::open(&rec(&path), None).expect("a conversation");
        t.set_acts(acts_of(&board, &book, &acts, worker), true);
        let tagged = ("crown tagged this ticket MAINTENANCE".to_string(), String::new());
        assert_eq!(heads(&t), [tagged.clone(), ("crown asked".into(), ASK.into())]);

        // Before the words land: the act's sentence, its cause under it.
        std::fs::write(&path, [before, after].concat()).unwrap();
        let mut t = Transcript::open(&rec(&path), None).expect("a conversation");
        t.set_acts(acts_of(&board, &book, &acts, worker), true);
        assert_eq!(heads(&t), [tagged, ("crown asked this ticket's agent".into(), String::new())]);
        let row = t.messages().iter().find_map(|m| m.crown.as_ref().filter(|c| c.act.is_some()));
        assert_eq!(row.and_then(|c| c.cause.as_deref()), Some("after you asked the crown"));

        // The crown's page holds its call, not the words: the sentence,
        // naming the ticket. The day's first wake is in a page not yet
        // landed; the second marks its own prompt.
        let wake = serde_json::json!({
            "origin": { "kind": "plugin", "name": "mesimon", "asUser": true },
            "promptSource": "system", "turnOrigin": "system", "queuePriority": "later",
        });
        let path = dir.join("crown.jsonl");
        let crown_file = [
            said_at("2026-11-16T13:42:45.579Z", "user", WAKE, wake.clone()),
            said_at("2026-11-16T13:42:50.000Z", "a", "No action.", Default::default()),
            said_at("2026-11-16T16:50:35.704Z", "user", WAKE, wake),
            said_at("2026-11-16T16:55:34.984Z", "a", "Merged; retargeting.", Default::default()),
            said_at("2026-11-16T16:55:56.499Z", "a", "All three are merged.", Default::default()),
        ]
        .concat();
        std::fs::write(&path, crown_file).unwrap();
        let mut t = Transcript::open(&rec(&path), None).expect("a conversation");
        t.set_acts(acts_of(&board, &book, &acts, crown), true);
        let _earlier = t.hold_back(2);
        let woke = "the board woke the crown".to_string();
        let tagged = "crown tagged T-479 MAINTENANCE".to_string();
        let asked = "crown asked T-479's agent".to_string();
        assert_eq!(
            heads(&t),
            [(woke, WAKE.into()), (tagged, String::new()), (asked, String::new())],
            "{:?}",
            t.messages()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// T-1588: a wake an agy crown's person sent on with their own line is
    /// one prompt, theirs, and the board writes its act keyed to no words.
    /// Both rows together: the mixed prompt stays the person's, the wake is
    /// a row of its own, and the same sentence typed alone later is the
    /// person's too. An act keyed to the wake's words (what the board wrote
    /// before) heads that later prompt as the board's.
    #[test]
    fn a_wake_sent_with_a_persons_line_heads_no_later_prompt() {
        use mesimon_core::crownact::{words_key, CrownAct, WOKE_CROWN};
        let crown = ulid::Ulid(1);
        let mut board = mesimon_core::board::Board::default();
        board.tickets.push(
            serde_json::from_value(serde_json::json!({
                "id": crown, "short_key": "T-1", "title": "Crown", "column": "TODO",
                "order": "a", "created_at": "@1",
            }))
            .expect("a ticket"),
        );
        let tiers = mesimon_core::tier::MachineTiers::default();
        let book = mesimon_core::tier::Book::new(&tiers, &board);
        let mixed = format!("{WAKE}\ngo");
        let dir = scratch("wake-with-person");
        let path = dir.join("crown.jsonl");
        let file = [
            said_at("2026-11-16T13:42:45.579Z", "user", &mixed, Default::default()),
            said_at("2026-11-16T13:42:50.000Z", "a", "Going.", Default::default()),
            said_at("2026-11-16T16:50:35.704Z", "user", WAKE, Default::default()),
            said_at("2026-11-16T16:55:34.984Z", "a", "Read it.", Default::default()),
        ]
        .concat();
        std::fs::write(&path, file).unwrap();
        // At the invocation, a second or more after agy wrote the prompt.
        let act = |words| CrownAct {
            at_ms: 1_794_836_567_000,
            crown,
            ticket: crown,
            act: WOKE_CROWN.into(),
            detail: "T-472 merged".into(),
            previous_title: None,
            words,
            cause: None,
            msg: None,
            why: String::new(),
        };
        // (headed, standalone act, text) per message.
        let rows = |t: &Transcript| -> Vec<(bool, bool, String)> {
            t.messages()
                .iter()
                .map(|m| {
                    let c = m.crown.as_ref();
                    (c.is_some(), c.is_some_and(|c| c.act.is_some()), t.text(m).to_string())
                })
                .collect()
        };
        let mut t = Transcript::open(&rec(&path), None).expect("a conversation");
        t.set_acts(acts_of(&board, &book, &[act(None)], crown), true);
        let got = rows(&t);
        let prompts: Vec<_> = got.iter().filter(|r| r.2 == mixed || r.2 == WAKE).collect();
        assert_eq!(prompts, [&(false, false, mixed.clone()), &(false, false, WAKE.into())]);
        assert_eq!(got.iter().filter(|r| r.0).count(), 1, "{got:?}");
        let alone = got.iter().position(|r| r.1).expect("the wake's own row");
        assert!(alone > 0 && got[alone - 1].2 == mixed, "after the prompt it rode: {got:?}");

        let mut t = Transcript::open(&rec(&path), None).expect("a conversation");
        t.set_acts(acts_of(&board, &book, &[act(Some(words_key(WAKE)))], crown), true);
        let later = rows(&t).into_iter().find(|r| r.2 == WAKE);
        assert_eq!(later, Some((true, false, WAKE.into())), "the hazard the key made");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A conversation on disk, as Claude Code writes one.
    pub(crate) fn claude_line(kind: &str, text: &str) -> String {
        match kind {
            "user" => serde_json::json!({
                "uuid": format!("u{}", text.len()),
                "type": "user",
                "message": { "role": "user", "content": text },
            }),
            _ => serde_json::json!({
                "uuid": format!("a{}", text.len()),
                "type": "assistant",
                "message": { "role": "assistant", "content": [{ "type": "text", "text": text }] },
            }),
        }
        .to_string()
    }

    fn rec(path: &std::path::Path) -> SessionRecord {
        let mut r = SessionRecord::new(
            uuid::Uuid::new_v4(),
            SessionKind::Claude,
            ulid::Ulid::new(),
            vec![],
            String::new(),
            mesimon_core::board::SessionState::Running,
        );
        r.transcript_path = Some(path.to_string_lossy().into_owned());
        r
    }

    fn lines(lines: &[(&str, &str)]) -> String {
        lines.iter().map(|(k, t)| format!("{}\n", claude_line(k, t))).collect()
    }

    fn append(path: &std::path::Path, kind: &str, text: &str) {
        let mut f = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        std::io::Write::write_all(&mut f, format!("{}\n", claude_line(kind, text)).as_bytes())
            .unwrap();
    }

    /// Poll as `pump` does, the stat due every time, until `done`: the
    /// tail is read on a thread and lands on a later poll.
    fn settle(t: &mut Transcript, rec: &SessionRecord, done: impl Fn(&Transcript) -> bool) {
        for _ in 0..1000 {
            t.checked = Instant::now() - FRESH * 2;
            t.poll(Some((rec.kind, rec.transcript_path.as_deref().unwrap())));
            if done(t) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the dialog never caught up: {:?}", t.messages());
    }

    fn texts(t: &Transcript) -> Vec<&str> {
        t.messages().iter().map(|m| t.text(m)).collect()
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("msmn-transcript-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// What is written after the open lands as messages after the ones held.
    #[test]
    fn opens_on_the_file_and_follows_what_is_written_after() {
        let dir = scratch("newest");
        let path = dir.join("t.jsonl");
        std::fs::write(&path, lines(&[("user", "fix the race"), ("a", "found it")])).unwrap();
        let rec = rec(&path);
        let mut t = Transcript::open(&rec, None).expect("a conversation");
        assert_eq!(texts(&t), ["fix the race", "found it"]);
        append(&path, "a", "fixed");
        settle(&mut t, &rec, |t| t.messages().len() == 3);
        append(&path, "user", "ship it");
        settle(&mut t, &rec, |t| t.messages().len() == 4);
        assert_eq!(texts(&t), ["fix the race", "found it", "fixed", "ship it"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A long reply reads whole, past the 8 KiB a phone is sent.
    #[test]
    fn a_long_reply_is_held_whole() {
        let dir = scratch("long");
        let path = dir.join("t.jsonl");
        let long = "word ".repeat(4096);
        std::fs::write(&path, lines(&[("user", "plan it"), ("a", &long)])).unwrap();
        let t = Transcript::open(&rec(&path), None).expect("a conversation");
        assert_eq!(t.messages().last().map(|m| t.text(m).len()), Some(long.trim_end().len()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `/clear` (or `/resume`) moves the record to another file: the
    /// conversation follows it and starts over.
    #[test]
    fn a_new_conversation_is_followed() {
        let dir = scratch("moved");
        let (old, new) = (dir.join("a.jsonl"), dir.join("b.jsonl"));
        std::fs::write(&old, lines(&[("user", "first"), ("a", "first reply")])).unwrap();
        let mut rec = rec(&old);
        let mut t = Transcript::open(&rec, None).expect("a conversation");
        let first = t.generation();
        std::fs::write(&new, lines(&[("user", "second"), ("a", "on it"), ("a", "done")])).unwrap();
        rec.transcript_path = Some(new.to_string_lossy().into_owned());
        settle(&mut t, &rec, |t| t.messages().len() == 3);
        assert_eq!(texts(&t), ["second", "on it", "done"]);
        assert_ne!(t.generation(), first, "another conversation (T-1837)");
        // And its tail is read from there on.
        append(&new, "a", "merged");
        settle(&mut t, &rec, |t| t.messages().len() == 4);
        assert_eq!(texts(&t), ["second", "on it", "done", "merged"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file cut short leaves nothing said yet, and what is written next
    /// is read from its start.
    #[test]
    fn a_file_cut_short_starts_over() {
        let dir = scratch("cut");
        let path = dir.join("t.jsonl");
        std::fs::write(&path, lines(&[("user", "fix it"), ("a", "fixed")])).unwrap();
        let rec = rec(&path);
        let mut t = Transcript::open(&rec, None).expect("a conversation");
        let first = t.generation();
        std::fs::write(&path, "").unwrap();
        settle(&mut t, &rec, |t| t.messages().is_empty());
        assert_ne!(t.generation(), first, "a file cut short is another (T-1837)");
        std::fs::write(&path, lines(&[("user", "again")])).unwrap();
        settle(&mut t, &rec, |t| t.messages().len() == 1);
        assert_eq!(texts(&t), ["again"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// More than a page written since the held part starts over on the
    /// same conversation (T-1837): what was laid out from it stays good.
    #[test]
    fn more_than_a_page_since_is_the_same_conversation() {
        let dir = scratch("page-since");
        let path = dir.join("t.jsonl");
        std::fs::write(&path, lines(&[("user", "fix it"), ("a", "on it")])).unwrap();
        let rec = rec(&path);
        let mut t = Transcript::open(&rec, None).expect("a conversation");
        let first = t.generation();
        let long = "word ".repeat(2000);
        for _ in 0..12 {
            append(&path, "a", &long);
        }
        settle(&mut t, &rec, |t| t.messages().last().is_some_and(|m| t.text(m).len() > 9000));
        assert_eq!(t.generation(), first, "the same conversation");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unlanded_wake_renders_from_detail_and_switches_to_prompt_when_landed() {
        use mesimon_core::crownact::{words_key, CrownAct, WakeEvent, WOKE_CROWN};
        let crown = ulid::Ulid(1);
        let w1 = ulid::Ulid(841);
        let w2 = ulid::Ulid(803);
        let mut board = mesimon_core::board::Board::default();
        for (id, key, title) in [
            (crown, "T-1", "Crown"),
            (w1, "T-841", "Reuse archived items"),
            (w2, "T-803", "Disable deliveries"),
        ] {
            board.tickets.push(
                serde_json::from_value(serde_json::json!({
                    "id": id, "short_key": key, "title": title, "column": "TODO",
                    "order": "a", "created_at": "@1",
                }))
                .expect("ticket"),
            );
        }
        let raw_wake =
            "T-841 \"Reuse archived items\" raised its hand: \"Proposal ready for review\"; \
            T-803 \"Disable deliveries\" has news from the forge (pipeline passed !192) ∙ \
            get_ticket key=T-841, T-803 for state and notes";
        let detail = "T-841 raised its hand; \
            T-803 has news from the forge (pipeline passed !192)";
        let acts = [CrownAct {
            at_ms: 5_000,
            crown,
            ticket: crown,
            act: WOKE_CROWN.into(),
            detail: detail.into(),
            previous_title: None,
            words: Some(words_key(raw_wake)),
            cause: None,
            msg: None,
            why: String::new(),
        }];
        let tiers = mesimon_core::tier::MachineTiers::default();
        let book = mesimon_core::tier::Book::new(&tiers, &board);

        let dir = scratch("wake-landed");
        let path = dir.join("t.jsonl");
        std::fs::write(&path, lines(&[("user", "boot")])).unwrap();
        let mut t = Transcript::open(&rec(&path), None).expect("open");
        t.rows = vec![timed(10, RowKind::Prompt, "boot", 1_000)];
        t.set_acts(acts_of(&board, &book, &acts, crown), true);

        // Before the wake prompt lands in the transcript file: synthetic act row
        // parses `act.detail` into structured events.
        assert_eq!(t.messages().len(), 2);
        let unlanded = &t.messages()[1];
        assert!(unlanded.crown.as_ref().is_some_and(|c| c.act.is_some()));
        assert_eq!(t.text(unlanded), detail);
        assert_eq!(
            unlanded.crown.as_ref().and_then(|c| c.wake.as_deref()).map(Vec::as_slice),
            Some(
                &[
                    WakeEvent {
                        key: Some("T-841".into()),
                        title: None,
                        summary: "raised its hand".into(),
                        qualifiers: vec![],
                        quote: None,
                    },
                    WakeEvent {
                        key: Some("T-803".into()),
                        title: None,
                        summary: "pipeline passed !192".into(),
                        qualifiers: vec![],
                        quote: None,
                    },
                ][..]
            )
        );

        // Once the prompt row lands: upgrades in place to `act: None` with full
        // hand-raise quote parsed from raw prompt, while `text` preserves the
        // exact raw wake string.
        t.rows.push(timed(20, RowKind::Prompt, raw_wake, 5_010));
        t.rebuild();
        assert_eq!(t.messages().len(), 2);
        let landed = &t.messages()[1];
        assert!(landed.crown.as_ref().is_some_and(|c| c.act.is_none()));
        assert_eq!(t.text(landed), raw_wake);
        assert_eq!(
            landed
                .crown
                .as_ref()
                .and_then(|c| c.wake.as_deref())
                .and_then(|w| w[0].quote.as_deref()),
            Some("Proposal ready for review")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn coalesced_agy_wake_and_user_turn_splits_only_with_matching_woke_crown_act() {
        use mesimon_core::crownact::{words_key, CrownAct, WOKE_CROWN};
        let crown = ulid::Ulid(1);
        let worker = ulid::Ulid(1585);
        let mut board = mesimon_core::board::Board::default();
        for (id, key, title) in [(crown, "T-1", "Crown"), (worker, "T-1585", "MR hover previews")] {
            board.tickets.push(
                serde_json::from_value(serde_json::json!({
                    "id": id, "short_key": key, "title": title, "column": "TODO",
                    "order": "a", "created_at": "@1",
                }))
                .expect("ticket"),
            );
        }
        let wake_line = "T-1585 \"MR hover previews\" ended its turn after your ask went in \
            (ask 01M8KB31RE13Z0NVWYRT3XK7CC: taken) ∙ get_ticket key=T-1585 for state and notes";
        let user_line = "also walk and hover links should be working on crown wakes notices";
        let coalesced = format!("{wake_line}\n{user_line}");
        let acts = [CrownAct {
            at_ms: 2_000,
            crown,
            ticket: crown,
            act: WOKE_CROWN.into(),
            detail: "T-1585 “MR hover previews” ended its turn".into(),
            previous_title: None,
            words: Some(words_key(wake_line)),
            cause: None,
            msg: None,
            why: String::new(),
        }];
        let tiers = mesimon_core::tier::MachineTiers::default();
        let book = mesimon_core::tier::Book::new(&tiers, &board);

        let dir = scratch("agy-coalesced");
        let path = dir.join("t.jsonl");
        std::fs::write(&path, lines(&[("user", "boot")])).unwrap();
        let mut t = Transcript::open(&rec(&path), None).expect("open");
        t.kind = SessionKind::Agy;
        t.rows = vec![
            timed(10, RowKind::Prompt, "boot", 1_000),
            timed(11, RowKind::Reply, "ready", 1_500),
            timed(20, RowKind::Prompt, &coalesced, 2_050),
            timed(21, RowKind::Tool, "get_ticket key=T-1585", 2_100),
            timed(22, RowKind::Tool, "read_file src/lib.rs", 2_200),
            timed(23, RowKind::Reply, "On it.", 2_500),
        ];
        t.set_acts(acts_of(&board, &book, &acts, crown), true);

        // Coalesced turn splits into `[boot, ready, wake_notice, you, reply]` (+1 message),
        // rolling the turn's tool steps onto the trailing `you` sub-message.
        assert_eq!(t.messages().len(), 5);
        assert!(t.messages().windows(2).all(|w| w[0].key < w[1].key));
        let wake_msg = &t.messages()[2];
        let you_msg = &t.messages()[3];
        assert_eq!(
            wake_msg.crown.as_ref().map(|c| c.head.as_str()),
            Some("the board woke the crown")
        );
        assert!(wake_msg.crown.as_ref().and_then(|c| c.wake.as_ref()).is_some());
        assert_eq!(t.text(wake_msg), wake_line);
        assert_eq!(wake_msg.steps, 0);
        assert!(you_msg.crown.is_none());
        assert_eq!(t.text(you_msg), user_line);
        assert_eq!(you_msg.steps, 2);
        assert_eq!(you_msg.tools, ["get_ticket", "read_file"]);

        // Rebuilding after paging (`hold_back` + `land_earlier`) preserves keys and split.
        let earlier = t.hold_back(2);
        t.land_earlier(earlier);
        t.poll(None);
        assert_eq!(t.messages().len(), 5);
        assert!(t.messages().windows(2).all(|w| w[0].key < w[1].key));

        // Negative control 1: quoted or fenced wake paste never splits the `Prompt`
        // (even when an unconsumed `WOKE_CROWN` act with those words is in range).
        let quoted = format!("> {wake_line}\n{user_line}");
        let fenced = format!("```\n{wake_line}\n```\n{user_line}");
        for text in [&quoted, &fenced] {
            t.rows = vec![timed(20, RowKind::Prompt, text, 2_050)];
            t.set_acts(acts_of(&board, &book, &acts, crown), false);
            let prompts: Vec<_> =
                t.messages().iter().filter(|m| m.kind == RowKind::Prompt).collect();
            assert_eq!(prompts.len(), 1);
            assert!(prompts[0].crown.is_none());
            assert_eq!(t.text(prompts[0]), text.as_str());
        }

        // Negative control 2: user pasting wake text with no matching WOKE_CROWN act.
        t.rows = vec![timed(20, RowKind::Prompt, &coalesced, 2_050)];
        t.set_acts(Vec::new(), false);
        assert_eq!(t.messages().len(), 1);
        assert!(t.messages()[0].crown.is_none());

        // Negative control 3: non-Agy sessions never split multi-line prompts.
        t.kind = SessionKind::Claude;
        t.set_acts(acts_of(&board, &book, &acts, crown), false);
        let prompts: Vec<_> = t.messages().iter().filter(|m| m.kind == RowKind::Prompt).collect();
        assert_eq!(prompts.len(), 1);
        assert!(prompts[0].crown.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn message_scoped_links_extracts_synthetic_targets_and_worker_pr_scopes() {
        use mesimon_core::crownact::{words_key, Cause, CrownAct, WOKE_CROWN};
        use mesimon_core::links::Found;
        let crown = ulid::Ulid(1);
        let w1 = ulid::Ulid(841);
        let w2 = ulid::Ulid(803);
        let mut board = mesimon_core::board::Board::default();
        for (id, key, title) in
            [(crown, "T-1", "Crown"), (w1, "T-841", "Archived items"), (w2, "T-803", "Deliveries")]
        {
            board.tickets.push(
                serde_json::from_value(serde_json::json!({
                    "id": id, "short_key": key, "title": title, "column": "TODO",
                    "order": "a", "created_at": "@1",
                }))
                .expect("ticket"),
            );
        }
        let wake_raw = "T-841 \"Archived items\" raised its hand: \"See !55\"; \
            T-803 \"Deliveries\" has news from the forge (pipeline passed !192) ∙ \
            get_ticket key=T-841, T-803 for state and notes";
        let acts = [
            CrownAct {
                at_ms: 2_000,
                crown,
                ticket: w1,
                act: "renamed".into(),
                detail: "See T-803".into(),
                previous_title: Some("Old T-841".into()),
                words: None,
                cause: None,
                msg: None,
                why: String::new(),
            },
            CrownAct {
                at_ms: 3_000,
                crown,
                ticket: crown,
                act: WOKE_CROWN.into(),
                detail: "wake".into(),
                previous_title: None,
                words: Some(words_key(wake_raw)),
                cause: None,
                msg: None,
                why: String::new(),
            },
            CrownAct {
                at_ms: 4_000,
                crown,
                ticket: w2,
                act: "moved".into(),
                detail: "REVIEW".into(),
                previous_title: None,
                words: None,
                cause: Some(Cause::Wake { news: "T-841 delivered".into() }),
                msg: None,
                why: String::new(),
            },
        ];
        let tiers = mesimon_core::tier::MachineTiers::default();
        let book = mesimon_core::tier::Book::new(&tiers, &board);

        let dir = scratch("scoped-links");
        let path = dir.join("t.jsonl");
        std::fs::write(&path, lines(&[("user", "boot")])).unwrap();
        let mut t = Transcript::open(&rec(&path), None).expect("open");
        t.rows = vec![
            timed(10, RowKind::Prompt, "boot", 1_000),
            timed(20, RowKind::Prompt, wake_raw, 3_010),
        ];
        t.set_acts(acts_of(&board, &book, &acts, crown), true);

        // Rename act on crown's page: links `target_key` (`T-841`) in `head`,
        // skipping `T-803` inside the literal `Before`/`After` body.
        let rename_links = message_scoped_links(&t, &t.messages()[1]);
        assert_eq!(rename_links.len(), 1);
        assert_eq!(rename_links[0].link.target, Found::Ticket("T-841".into()));

        // Wake row: scopes `!55` to `T-841` and `!192` to `T-803`.
        let wake_links: Vec<_> = message_scoped_links(&t, &t.messages()[2])
            .into_iter()
            .map(|s| (s.link.target.spelling(), s.scope_key))
            .collect();
        assert_eq!(
            wake_links,
            vec![
                ("T-841".into(), Some("T-841".into())),
                ("!55".into(), Some("T-841".into())),
                ("T-803".into(), Some("T-803".into())),
                ("!192".into(), Some("T-803".into())),
            ]
        );

        // Worker's page: `cause_row` links `T-841` under `crown moved this ticket to REVIEW`.
        let mut wt = Transcript::open(&rec(&path), None).expect("open");
        wt.rows = vec![timed(10, RowKind::Prompt, "work", 1_000)];
        wt.set_acts(acts_of(&board, &book, &acts, w2), true);
        let cause_links = message_scoped_links(&wt, &wt.messages()[1]);
        assert_eq!(cause_links.len(), 1);
        assert_eq!(cause_links[0].link.target, Found::Ticket("T-841".into()));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
