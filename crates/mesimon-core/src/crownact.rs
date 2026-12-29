//! What the crown did, as a ticket's conversation says it (T-1162).
//!
//! Every crown touch (`crown_mark`: a move, an ask, a merge, a tag …) and
//! every word mesimon carried into the crown (a wake, another board's ask
//! or reply) is one `CrownAct`, which the daemon appends to the board's
//! `crown-acts.jsonl` and the ticket page reads beside the agent's own
//! transcript. A line holds board facts only, never a prompt's text: the
//! words an ask carried are already the receiving conversation's prompt,
//! and `words` is their key (`words_key`), so the page finds that prompt
//! and says whose it was instead of `you`.
//!
//! The sentences are a person's: what was done, to which ticket, and what
//! started the crown's turn (`Cause`), never a tool's name.

use serde::{Deserialize, Serialize};

/// One thing the crown did, or one road's words into it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrownAct {
    pub at_ms: u64,
    /// The crown's ticket.
    pub crown: ulid::Ulid,
    /// The ticket acted on; the crown's own for a road's words into it
    /// (`woke_crown`, `board_asked` …).
    pub ticket: ulid::Ulid,
    /// The touch's word (`moved`, `asked`, `merged` …) or a road's.
    pub act: String,
    /// The act's object, a board fact: the column, the new title, the tag,
    /// the other board's name, the wake's news.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// The title immediately before a recorded rename. Older acts hold only the new title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_title: Option<String>,
    /// The key of the words this act put in a conversation (`words_key`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<u64>,
    /// What started the crown's turn, where the board knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<Cause>,
    /// A connected assistant's message, by an id this Mac made for it
    /// (T-2172). Every act of one message's life carries the same one
    /// (handed over, received, answered, closed), so a page pairs an answer
    /// with the message it answered however two of them interleave.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msg: Option<String>,
    /// Why a message was refused or ended unanswered, in a few words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

/// What the crown's turn answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum Cause {
    /// A person's words, typed or sent.
    Person,
    /// The board's wake, and its news (`T-14 "…" delivered`).
    Wake { news: String },
    /// A linked board's crown, asking or replying.
    Board {
        board: String,
        #[serde(default)]
        reply: bool,
    },
    /// A connected assistant's ask (T-2062), by the name its dialog row
    /// wears. `hand` where the words were the person's answer to the
    /// crown's own raised hand, passed on by that assistant (T-2066).
    Assistant {
        assistant: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        hand: bool,
    },
}

/// The longest `detail` a line keeps.
pub const DETAIL_BYTES: usize = 240;

const BEFORE: &str = "Before  ";
const AFTER: &str = "After   ";
pub const RENAME_BODY_BYTES: usize = BEFORE.len() + DETAIL_BYTES + 1 + AFTER.len() + DETAIL_BYTES;

/// A journaled title marks a cut inside its own detail allowance.
pub fn title_detail(title: &str) -> String {
    let clean = crate::text::scrub_text(title);
    if clean.len() <= DETAIL_BYTES {
        return clean;
    }
    format!("{}…", crate::text::cap_bytes(&clean, DETAIL_BYTES - "…".len()))
}

/// The road words into the crown, and the crown's own words out to another
/// board: acts on the crown's own ticket.
pub const WOKE_CROWN: &str = "woke_crown";
pub const BOARD_ASKED: &str = "board_asked";
pub const BOARD_REPLIED: &str = "board_replied";
pub const ASKED_BOARD: &str = "asked_board";
pub const REPLIED_BOARD: &str = "replied_board";
/// A connected assistant's words into the crown, and the crown's answer
/// out to it (T-2062): `detail` is the assistant's name.
pub const ASSISTANT_ASKED: &str = "assistant_asked";
pub const ANSWERED_ASSISTANT: &str = "answered_assistant";
/// The rest of a message's life (T-2172), each on the crown's own ticket
/// with the assistant's name in `detail`. `assistant_asked` is a question
/// handed over and `assistant_told` a notice; `assistant_received` says the
/// crown's session confirmed the words; `assistant_closed` that it ended
/// with no answer, for `why`. The last two are no row of their own: a page
/// folds them into the message's line by `msg`. `assistant_refused` is a
/// message the board turned away before any words went, with `why`.
pub const ASSISTANT_TOLD: &str = "assistant_told";
pub const ASSISTANT_RECEIVED: &str = "assistant_received";
pub const ASSISTANT_CLOSED: &str = "assistant_closed";
pub const ASSISTANT_REFUSED: &str = "assistant_refused";
/// The crown's one reminder of an assistant's unanswered questions, as its
/// wake sentence spells it around the questions' own words: said by the
/// daemon and read back here for the crown's page.
pub const UNANSWERED_HEAD: &str = "has not answered ";
pub const UNANSWERED_TAIL: &str =
    "delivered is what its assistant reads until answer_assistant, said once";
/// `why` on the close of a question the crown had for a day.
pub const UNANSWERED_A_DAY: &str = "unanswered after a day";
/// The person's answer to the crown's own raised hand, passed on by a
/// connected assistant (T-2066): `detail` is the assistant's name.
pub const ASSISTANT_ANSWERED_HAND: &str = "assistant_answered_hand";

/// The words' key, as both ends see them: the text as sent, and the
/// transcript's row of it, compare whitespace-blind. FNV-1a, stable across
/// builds (a line outlives the binary that wrote it).
pub fn words_key(text: &str) -> u64 {
    crate::text::fnv1a(
        text.split_whitespace()
            .enumerate()
            .flat_map(|(i, word)| (i > 0).then_some(b' ').into_iter().chain(word.bytes())),
    )
}

/// Whose words a conversation's prompt was, when an act carried them: the
/// message's head.
pub fn words_head(act: &CrownAct) -> Option<String> {
    Some(match act.act.as_str() {
        "asked" | "sent" => "crown asked".into(),
        WOKE_CROWN => "the board woke the crown".into(),
        BOARD_ASKED => format!("the {} board's crown asked", act.detail),
        BOARD_REPLIED => format!("the {} board's crown replied", act.detail),
        ASSISTANT_ASKED => format!("{} asked the crown", act.detail),
        ASSISTANT_TOLD => format!("{} told the crown", act.detail),
        ASSISTANT_ANSWERED_HAND => {
            format!("the assistant {} passed on an answer to the crown's hand", act.detail)
        }
        _ => return None,
    })
}

/// A span as a message's line says it: `54 s`, `12 min`, `3 h`, `2 d`.
pub fn span(ms: u64) -> String {
    let secs = ms / 1000;
    match secs {
        0..=59 => format!("{secs} s"),
        60..=3599 => format!("{} min", secs / 60),
        3600..=86_399 => format!("{} h", secs / 3600),
        _ => format!("{} d", secs / 86_400),
    }
}

/// Where one assistant's message stands, folded from its acts.
#[derive(Clone, Copy, Debug, Default)]
struct Message<'a> {
    opened_ms: u64,
    received: bool,
    answered_ms: Option<u64>,
    closed: Option<&'a str>,
}

/// Every message the acts name, by its id. An act's own time is when that
/// step happened, so the order they are read in decides nothing.
fn messages(acts: &[CrownAct]) -> std::collections::HashMap<&str, Message<'_>> {
    let mut out = std::collections::HashMap::<&str, Message>::new();
    for a in acts {
        let Some(id) = a.msg.as_deref() else { continue };
        let m = out.entry(id).or_default();
        match a.act.as_str() {
            ASSISTANT_ASKED | ASSISTANT_TOLD => m.opened_ms = a.at_ms,
            ASSISTANT_RECEIVED => m.received = true,
            ANSWERED_ASSISTANT => m.answered_ms = Some(a.at_ms),
            ASSISTANT_CLOSED => m.closed = Some(a.why.as_str()),
            _ => {}
        }
    }
    out
}

/// What a message's line says after its sentence: how it ended, or how long
/// it has waited. Nothing for a notice the crown's session has, which is
/// finished, and nothing for a line from before messages had ids.
fn message_tail(
    act: &CrownAct,
    all: &std::collections::HashMap<&str, Message>,
    now_ms: u64,
) -> String {
    let notice = match act.act.as_str() {
        ASSISTANT_ASKED => false,
        ASSISTANT_TOLD => true,
        _ => return String::new(),
    };
    let Some(m) = act.msg.as_deref().and_then(|id| all.get(id)) else { return String::new() };
    if let Some(at) = m.answered_ms {
        return format!(" ∙ answered in {}", span(at.saturating_sub(m.opened_ms)));
    }
    match m.closed {
        Some(UNANSWERED_A_DAY) => " ∙ closed unanswered after a day".into(),
        Some("") => " ∙ ended".into(),
        Some(why) => format!(" ∙ ended: {why}"),
        None if !m.received => " ∙ not yet confirmed".into(),
        None if notice => String::new(),
        None => format!(" ∙ waiting {}", span(now_ms.saturating_sub(m.opened_ms))),
    }
}

/// How the ticket an act touched is named on the page reading it: `this
/// ticket` on its own page, its short key in the TUI (where keys carry
/// walkable/hoverable tips), or `T-14 “Title”` on Mesophon (and when a caller
/// opts into inline titles).
pub struct Subject<'a> {
    /// `this ticket`, `T-14`, or `T-14 “Title”`.
    pub name: &'a str,
    /// `this ticket's`, `T-14's`, or `T-14 “Title”'s`.
    pub own: &'a str,
}

/// Resolved identity of an acted-on ticket for [`lines_of_with`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedSubject {
    pub key: String,
    pub title: String,
    /// Whether `lines_of_with` spells `“title”` inline after `key`: `true` on
    /// Mesophon ([`lines_of`], where phone rows have no hover/walk tips) and
    /// any caller supplying an inline fallback title; `false` on TUI live and
    /// `key_cache`-resolved archived tickets.
    pub show_title: bool,
}

/// The act as its row says it, without its time or its mark (`♛`, or
/// `↯` for words across boards, `is_board_road`): `crown moved this
/// ticket to REVIEW`. `None` for a touch with nothing to say on a page
/// (the bolt's `woke`, which a `woke_crown` line says).
pub fn sentence(act: &CrownAct, s: &Subject) -> Option<String> {
    let d = act.detail.as_str();
    let (name, own) = (s.name, s.own);
    let said = match act.act.as_str() {
        "moved" if !d.is_empty() => format!("crown moved {name} to {d}"),
        "moved" => format!("crown moved {name}"),
        "renamed" if act.previous_title.is_some() => format!("crown renamed {name}"),
        "renamed" if !d.is_empty() => format!("crown renamed {name} “{d}”"),
        "renamed" => format!("crown renamed {name}"),
        "tagged" if !d.is_empty() => format!("crown tagged {name} {d}"),
        "tagged" => format!("crown tagged {name}"),
        "untagged" => format!("crown took {d} off {name}"),
        "note" => format!("crown wrote a note on {name}"),
        "workspace" if !d.is_empty() => format!("crown set {own} workspace to {d}"),
        "workspace" => format!("crown set {own} workspace"),
        "archived" => format!("crown archived {name}"),
        "restored" => format!("crown restored {name}"),
        "started" if !d.is_empty() => format!("crown started {own} agent on {d}"),
        "started" => format!("crown started {own} agent"),
        // With a detail it is a helper's (T-2036), `reviewer ∙ astra`.
        "started helper" => format!("crown started {own} {d}"),
        "woken" if !d.is_empty() => format!("crown woke {own} {d}"),
        "parked" if !d.is_empty() => format!("crown parked {own} {d}"),
        "asked" | "sent" if !d.is_empty() => format!("crown asked {own} {d}"),
        "woken" => format!("crown woke {own} agent"),
        "parked" => format!("crown parked {own} agent"),
        "watched" => format!("crown watches {name}"),
        "unwatched" => format!("crown stopped watching {name}"),
        "merged" if !d.is_empty() => format!("crown merged {own} branch into {d}"),
        "merged" => format!("crown merged {own} branch"),
        "asked" | "sent" => format!("crown asked {own} agent"),
        "created" => format!("crown filed {name}"),
        "held" => format!("crown held {name} out of the merge train"),
        "returned" => format!("crown gave {name} back to the merge train"),
        "close shell?" => format!("crown asked to close {own} shell"),
        "accepted plan" => format!("crown accepted {own} plan"),
        "answered" => format!("crown answered {own} question"),
        "sent plan back" => format!("crown sent {own} plan back"),
        "denied permission" => format!("crown denied {own} permission"),
        ASKED_BOARD => format!("crown asked the {d} board"),
        REPLIED_BOARD => format!("crown replied to the {d} board"),
        WOKE_CROWN => "the board woke the crown".into(),
        BOARD_ASKED => format!("the {d} board's crown asked"),
        BOARD_REPLIED => format!("the {d} board's crown replied"),
        ASSISTANT_ASKED => format!("{d} asked the crown"),
        ASSISTANT_TOLD => format!("{d} told the crown"),
        ASSISTANT_REFUSED if act.why.is_empty() => format!("{d}'s message was refused"),
        ASSISTANT_REFUSED => format!("{d}'s message was refused ∙ {}", act.why),
        ANSWERED_ASSISTANT => format!("crown answered the assistant {d}"),
        ASSISTANT_ANSWERED_HAND => {
            format!("the assistant {d} passed on an answer to the crown's hand")
        }
        _ => return None,
    };
    Some(said)
}

/// The words a row says under its sentence, where the act carries some a
/// person decided on: the crown's answer to a question.
pub fn body(act: &CrownAct) -> Option<&str> {
    matches!(act.act.as_str(), "answered" | "sent plan back" | "denied permission")
        .then_some(act.detail.as_str())
        .filter(|d| !d.is_empty())
}

/// The line under an act's row on a worker's page: what the crown was
/// answering when it did it.
pub fn cause_line(cause: &Cause) -> String {
    match cause {
        Cause::Person => "after you asked the crown".into(),
        Cause::Wake { news } if news.is_empty() => "after the board woke the crown".into(),
        Cause::Wake { news } => format!("after the board told the crown: {news}"),
        Cause::Board { board, reply: false } => format!("after the {board} board's crown asked"),
        Cause::Board { board, reply: true } => format!("after the {board} board's crown replied"),
        Cause::Assistant { assistant, hand: false } => {
            format!("after the assistant {assistant} asked")
        }
        Cause::Assistant { assistant, hand: true } => {
            format!("after the assistant {assistant} passed on an answer to the crown's hand")
        }
    }
}

/// Whether the act is words across boards, which wear `↯` and strike the
/// title bar's boards.
pub fn is_board_road(act: &CrownAct) -> bool {
    matches!(act.act.as_str(), ASKED_BOARD | REPLIED_BOARD | BOARD_ASKED | BOARD_REPLIED)
}

/// One crown act as a conversation places it (T-1162).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Line {
    pub ms: u64,
    pub head: String,
    /// The other ticket's title as `head` spells it, the part a narrow row
    /// shortens (T-1263); empty where the head names none.
    pub title: String,
    /// The act's sentence, which a row of its own says where no prompt
    /// held the words (T-1289): `crown asked this ticket's agent`; `head`
    /// where the act carried none.
    pub alone: String,
    /// The acted-on worker's short key (`T-840`) when `head` names another
    /// ticket on the crown's conversation, resolved from `CrownAct.ticket`.
    pub target_key: Option<String>,
    /// The crown ticket's short key (`T-1`) on the crown's own conversation.
    pub crown_key: Option<String>,
    /// Unlanded `WOKE_CROWN` news (`telling.news`, capped at `DETAIL_BYTES`),
    /// kept separate from `body` so Mesophon's `ActRow` wire payload is unchanged.
    pub wake_detail: Option<String>,
    pub road: bool,
    /// Words the act carries itself (the crown's answer), else empty.
    pub body: String,
    /// Two labeled, literal title lines in the body.
    pub rename: bool,
    pub cause: Option<String>,
    /// The key of the words it put in a conversation: that prompt is
    /// marked, and the act is no row of its own.
    pub words: Option<u64>,
}

/// One worker's (or board promotion's) structured event in a crown wake.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WakeEvent {
    /// Worker ticket short key (`Some("T-841")`), or `None` on a board-level
    /// `Promotion` whose worker key was the crown ticket's own.
    pub key: Option<String>,
    /// Worker title as sent in the wake sentence, rendered inline only when
    /// neither the live board nor the archive resolves `key`.
    pub title: Option<String>,
    /// Primary concise summary (`"delivered"`, `"raised its hand"`,
    /// `"pipeline passed !192 !62 !29"`, `"ran 10 min"`, `"answered your ask"`).
    pub summary: String,
    /// Supporting qualifiers joined after `summary` by ` ∙ `.
    pub qualifiers: Vec<String>,
    /// Unescaped hand-raise reason rendered under `summary` with `  › `.
    pub quote: Option<String>,
}

const WAKE_TRAILER_PREFIX: &str = " ∙ get_ticket key=";
const WAKE_TRAILER_SUFFIX: &str = " for state and notes";

/// Read a clause only immediately after one or more comma-separated keys.
/// A quoted title following a key belongs to the ordinary wake parser.
fn restart_clause<'a>(mut text: &'a str, clause: &str) -> Option<(Vec<&'a str>, &'a str)> {
    let mut keys = Vec::new();
    loop {
        let (word, tail) = text.split_once(' ')?;
        let key = word.strip_suffix(',').unwrap_or(word);
        if !crate::links::is_ticket_key(key) {
            return None;
        }
        if !word.ends_with(',') {
            let rest = tail.strip_prefix(clause)?;
            keys.push(key);
            return Some((keys, rest));
        }
        keys.push(key);
        text = tail;
    }
}

/// A reboot can take a whole board down. The restart prefix lists keys
/// without titles, with a second list for the subset that had tasks.
fn restart_prefix(mut text: &str) -> Option<(Vec<WakeEvent>, &str)> {
    let mut events = Vec::new();
    while let Some((keys, tail)) = restart_clause(text, "found exited at a restart (") {
        let end = closing_paren(tail)?;
        let changed = &tail[..end];
        if !matches!(changed.split(", ").next(), Some("crashed" | "quit")) {
            return None;
        }
        text = &tail[end + 1..];
        if !text.is_empty() {
            text = text.strip_prefix("; ")?;
        }
        let tasks =
            if let Some((list, after)) = restart_clause(text, "had background tasks running") {
                if !list.iter().all(|t| keys.contains(t)) {
                    return None;
                }
                text = if after.is_empty() { after } else { after.strip_prefix("; ")? };
                list
            } else {
                Vec::new()
            };
        for key in keys {
            let mut qualifiers = Vec::new();
            let mut summary = "found exited at a restart".to_string();
            apply_changed(ParsedCause::Exited, changed, &mut summary, &mut qualifiers)?;
            if tasks.contains(&key) {
                qualifiers.push("had background tasks running".into());
            }
            events.push(WakeEvent {
                key: Some(key.into()),
                title: None,
                summary,
                qualifiers,
                quote: None,
            });
        }
    }
    Some((events, text))
}

/// Parse a landed `AgentPrompt::CrownWake` prompt into concise per-worker
/// events. Strict all-or-nothing: requires the canonical `get_ticket` trailer
/// and a unique valid clause parse across every trailer key in order,
/// returning `None` (verbatim fallback) if any event fails to parse cleanly
/// or admits more than one valid reading.
pub fn parse_wake(raw: &str, crown_key: Option<&str>) -> Option<Vec<WakeEvent>> {
    let raw = raw.trim();
    let (events_str, tail) = raw.rsplit_once(WAKE_TRAILER_PREFIX)?;
    let keys_str = tail.strip_suffix(WAKE_TRAILER_SUFFIX)?;
    let keys: Vec<&str> = keys_str.split(", ").collect();
    if keys.is_empty() || !keys.iter().all(|k| crate::links::is_ticket_key(k)) {
        return None;
    }
    let (mut found, events_str) = restart_prefix(events_str)?;
    if found.iter().enumerate().any(|(i, e)| e.key.as_deref() != keys.get(i).copied()) {
        return None;
    }
    let keys = &keys[found.len()..];
    if events_str.is_empty() {
        return keys.is_empty().then_some(found);
    }
    let mut memo = std::collections::HashMap::new();
    match split_titled_events(events_str, keys, crown_key, &mut memo) {
        ParseCount::One(events) => {
            found.extend(events);
            Some(found)
        }
        ParseCount::Zero | ParseCount::Ambiguous => None,
    }
}

/// Parse an unlanded `WOKE_CROWN` `act.detail` (`telling.news`, untitled
/// `"<key> <clause>[ (<changed>)]"` joined by `"; "` and byte-capped at
/// `DETAIL_BYTES = 240`). If `cap_bytes` truncated the final segment near
/// `DETAIL_BYTES`, completed leading events render cleanly alongside the
/// truncated trailing segment ending in `…`.
pub fn parse_wake_detail(detail: &str, crown_key: Option<&str>) -> Option<Vec<WakeEvent>> {
    let detail = detail.trim();
    if detail.is_empty() {
        return None;
    }
    let likely_cut = detail.len() >= DETAIL_BYTES.saturating_sub(3);
    let (mut out, detail) = restart_prefix(detail)?;
    if detail.is_empty() {
        return Some(out);
    }
    let segments = split_untitled_segments(detail);
    if segments.is_empty() {
        return None;
    }
    for (idx, seg) in segments.iter().enumerate() {
        let is_last = idx + 1 == segments.len();
        if let Some(ev) = parse_untitled_segment(seg, crown_key) {
            out.push(ev);
            continue;
        }
        if is_last && likely_cut {
            if let Some(cut_ev) = parse_truncated_untitled(seg, crown_key) {
                out.push(cut_ev);
                return Some(out);
            }
            if let Some(prev) = out.last_mut() {
                // Cut mid-key right after `; ` (`; T-8` at byte 240).
                if let Some(q) = prev.qualifiers.last_mut() {
                    if !q.ends_with('…') {
                        q.push('…');
                    }
                } else if !prev.summary.ends_with('…') {
                    prev.summary.push('…');
                }
                return Some(out);
            }
        }
        return None;
    }
    (!out.is_empty()).then_some(out)
}

#[derive(Clone)]
enum ParseCount<T> {
    Zero,
    One(T),
    Ambiguous,
}

fn split_titled_events(
    events_str: &str,
    keys: &[&str],
    crown_key: Option<&str>,
    memo: &mut std::collections::HashMap<(usize, usize), ParseCount<Vec<WakeEvent>>>,
) -> ParseCount<Vec<WakeEvent>> {
    let memo_key = (events_str.len(), keys.len());
    if let Some(cached) = memo.get(&memo_key) {
        return cached.clone();
    }
    let Some((&last_key, earlier_keys)) = keys.split_last() else {
        return ParseCount::Zero;
    };
    let res = if earlier_keys.is_empty() {
        match parse_titled_segment(events_str, last_key, crown_key) {
            ParseCount::Zero => ParseCount::Zero,
            ParseCount::One(ev) => ParseCount::One(vec![ev]),
            ParseCount::Ambiguous => ParseCount::Ambiguous,
        }
    } else {
        let sep = format!("; {last_key} \"");
        let mut found: Option<Vec<WakeEvent>> = None;
        let mut ambig = false;
        for (pos, _) in events_str.rmatch_indices(&sep) {
            match parse_titled_segment(&events_str[pos + 2..], last_key, crown_key) {
                ParseCount::Zero => continue,
                ParseCount::Ambiguous => {
                    match split_titled_events(&events_str[..pos], earlier_keys, crown_key, memo) {
                        ParseCount::Zero => continue,
                        ParseCount::One(_) | ParseCount::Ambiguous => {
                            ambig = true;
                            break;
                        }
                    }
                }
                ParseCount::One(last) => {
                    match split_titled_events(&events_str[..pos], earlier_keys, crown_key, memo) {
                        ParseCount::Zero => continue,
                        ParseCount::Ambiguous => {
                            ambig = true;
                            break;
                        }
                        ParseCount::One(mut head) => {
                            head.push(last);
                            match &found {
                                None => found = Some(head),
                                Some(prev) if prev == &head => {}
                                Some(_) => {
                                    ambig = true;
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
        if ambig {
            ParseCount::Ambiguous
        } else {
            match found {
                Some(v) => ParseCount::One(v),
                None => ParseCount::Zero,
            }
        }
    };
    memo.insert(memo_key, res.clone());
    res
}

fn parse_titled_segment(seg: &str, key: &str, crown_key: Option<&str>) -> ParseCount<WakeEvent> {
    let prefix = format!("{key} \"");
    let Some(rest) = seg.strip_prefix(&prefix) else {
        return ParseCount::Zero;
    };
    // Titles are scrub_text-cleaned, not backslash-escaped; require a unique
    // `" ` position that opens a valid WakeCause clause consuming 100% of `rest`.
    let mut found: Option<WakeEvent> = None;
    for (q, _) in rest.rmatch_indices('"') {
        let Some(after_quote) = rest.get(q + 1..) else { continue };
        let Some(clause_and_tail) = after_quote.strip_prefix(' ') else { continue };
        if let Some(parsed) = parse_clause_and_tail(clause_and_tail, true) {
            let title = &rest[..q];
            if let Some(ev) = finish_wake_event(key, Some(title), crown_key, parsed) {
                match &found {
                    None => found = Some(ev),
                    Some(prev) if prev == &ev => {}
                    Some(_) => return ParseCount::Ambiguous,
                }
            }
        }
    }
    match found {
        Some(ev) => ParseCount::One(ev),
        None => ParseCount::Zero,
    }
}

fn split_untitled_segments(detail: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut search = 0;
    while let Some(rel) = detail[search..].find("; ") {
        let pos = search + rel;
        let after = &detail[pos + 2..];
        let next_word = after.split(' ').next().unwrap_or("");
        let looks_like_key_or_cut_key = crate::links::is_ticket_key(next_word)
            || (!after.contains(' ')
                && (after.starts_with(crate::board::KEY_PREFIX)
                    || crate::board::KEY_PREFIX.starts_with(after)));
        if looks_like_key_or_cut_key {
            out.push(&detail[start..pos]);
            start = pos + 2;
            search = start;
        } else {
            search = pos + 2;
        }
    }
    out.push(&detail[start..]);
    out
}

fn parse_untitled_segment(seg: &str, crown_key: Option<&str>) -> Option<WakeEvent> {
    let (key, clause_and_tail) = seg.split_once(' ')?;
    if !crate::links::is_ticket_key(key) {
        return None;
    }
    let parsed = parse_clause_and_tail(clause_and_tail, false)?;
    finish_wake_event(key, None, crown_key, parsed)
}

fn parse_truncated_untitled(seg: &str, crown_key: Option<&str>) -> Option<WakeEvent> {
    if crate::links::is_ticket_key(seg) {
        return Some(WakeEvent {
            key: Some(seg.to_string()),
            title: None,
            summary: "…".into(),
            qualifiers: Vec::new(),
            quote: None,
        });
    }
    let (key, rest) = seg.split_once(' ')?;
    if !crate::links::is_ticket_key(key) {
        return None;
    }
    let rest = rest.trim_end();
    if rest.is_empty() {
        return None;
    }
    // Only accept segment 0 as a truncated wake if `rest` starts like a real wake clause.
    if !starts_like_wake_clause(rest) {
        return None;
    }
    let is_promo = rest.starts_with("integration branch promoted to main")
        && crown_key.is_none_or(|ck| ck == key);
    let cleaned = rest.trim_end_matches([' ', ',', ';', '(']);
    Some(WakeEvent {
        key: (!is_promo).then(|| key.to_string()),
        title: None,
        summary: format!("{cleaned}…"),
        qualifiers: Vec::new(),
        quote: None,
    })
}

fn starts_like_wake_clause(s: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "delivered",
        "finished its turn",
        "ended its turn",
        "ended a turn after ask ",
        "raised its hand",
        "asks a question",
        "stops on a plan",
        "hit a usage limit",
        "has news from the forge",
        "has run its turn",
        "has been idle with",
        "exited mid-turn",
        "exited between turns",
        "could not start",
        "did not confirm your ask",
        "merged",
        "integration branch promoted to main",
        UNANSWERED_HEAD,
    ];
    PREFIXES.iter().any(|p| p.starts_with(s) || s.starts_with(p))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ParsedCause {
    Delivered { finished: bool },
    Merged { finished: bool },
    Finished,
    Answered,
    AnsweredUnconfirmed,
    Raised,
    Asked,
    Planned,
    Limited,
    Forge,
    Overrun,
    Lingering,
    Failed,
    Exited,
    Unstarted,
    Unconfirmed,
    Promotion,
    Unanswered,
}

struct ParsedWake {
    cause: ParsedCause,
    summary: String,
    pre_qualifiers: Vec<String>,
    post_qualifiers: Vec<String>,
    changed: Option<String>,
    quote: Option<String>,
}

impl ParsedWake {
    fn new(cause: ParsedCause, summary: impl Into<String>, changed: Option<String>) -> Self {
        Self {
            cause,
            summary: summary.into(),
            pre_qualifiers: Vec::new(),
            post_qualifiers: Vec::new(),
            changed,
            quote: None,
        }
    }
}

fn finish_wake_event(
    key: &str,
    title: Option<&str>,
    crown_key: Option<&str>,
    parsed: ParsedWake,
) -> Option<WakeEvent> {
    // News of the crown's own ticket names no other card.
    let is_self_promo = matches!(parsed.cause, ParsedCause::Promotion | ParsedCause::Unanswered)
        && crown_key.is_none_or(|ck| ck == key);
    let mut summary = parsed.summary;
    let mut qualifiers = parsed.pre_qualifiers;
    if let Some(changed) = parsed.changed.as_deref().filter(|c| !c.is_empty()) {
        match parsed.cause {
            ParsedCause::Unstarted | ParsedCause::Promotion | ParsedCause::Unanswered => {
                qualifiers.push(changed.to_string());
            }
            _ => apply_changed(parsed.cause, changed, &mut summary, &mut qualifiers)?,
        }
    }
    for pq in parsed.post_qualifiers {
        // Insert live task count before `after a restart` if present.
        if qualifiers.last().is_some_and(|l| l == "after a restart") {
            let at = qualifiers.len() - 1;
            qualifiers.insert(at, pq);
        } else {
            qualifiers.push(pq);
        }
    }
    Some(WakeEvent {
        key: (!is_self_promo).then(|| key.to_string()),
        title: (!is_self_promo).then(|| title.map(str::to_string)).flatten(),
        summary,
        qualifiers,
        quote: parsed.quote,
    })
}

fn parse_clause_and_tail(s: &str, titled: bool) -> Option<ParsedWake> {
    if let Some(rest) = s.strip_prefix("integration branch promoted to main") {
        let changed = parse_outer_parens(rest)?;
        return Some(ParsedWake::new(
            ParsedCause::Promotion,
            "integration branch promoted to main",
            changed,
        ));
    }
    if let Some(rest) = s.strip_prefix(UNANSWERED_HEAD) {
        let said = rest.strip_suffix(&format!(" ({UNANSWERED_TAIL})"))?;
        return Some(ParsedWake::new(
            ParsedCause::Unanswered,
            format!("reminded: no answer yet to {said}"),
            Some("said once".into()),
        ));
    }
    if let Some(rest) = s.strip_prefix("could not start") {
        let changed = parse_outer_parens(rest)?;
        return Some(ParsedWake::new(ParsedCause::Unstarted, "could not start", changed));
    }
    if let Some(rest) = s.strip_prefix("raised its hand") {
        let (quote, after_quote) = if titled && rest.starts_with(": \"") {
            let (unescaped, tail) = parse_escaped_quote(&rest[3..])?;
            (Some(unescaped), tail)
        } else {
            (None, rest)
        };
        let changed = parse_simple_parens(after_quote)?;
        return Some(ParsedWake {
            quote: quote.filter(|q| !q.trim().is_empty()),
            ..ParsedWake::new(ParsedCause::Raised, "raised its hand", changed)
        });
    }
    if let Some(rest) = s.strip_prefix("has run its turn past what it expected") {
        let changed = parse_simple_parens(rest)?;
        return Some(ParsedWake::new(ParsedCause::Overrun, "ran past expected time", changed));
    }
    if let Some(rest) = s.strip_prefix("has run its turn ") {
        let (run, after_run) = rest.split_once(", past the ")?;
        let (exp, tail) = after_run.split_once(" it expected")?;
        if is_duration_span(run) && is_duration_span(exp) {
            let changed = parse_simple_parens(tail)?;
            return Some(ParsedWake {
                pre_qualifiers: vec![format!("past {exp} expected")],
                ..ParsedWake::new(ParsedCause::Overrun, format!("ran {run}"), changed)
            });
        }
    }
    if let Some(rest) = s.strip_prefix("has been idle with ") {
        if let Some(tail) = rest.strip_prefix("background tasks") {
            if !tail.starts_with(" for ") {
                let changed = parse_simple_parens(tail)?;
                return Some(ParsedWake {
                    pre_qualifiers: vec!["background tasks".into()],
                    ..ParsedWake::new(ParsedCause::Lingering, "idle", changed)
                });
            }
        }
        if let Some((tasks, after_tasks)) = rest.split_once(" for ") {
            if is_tasks_words(tasks) {
                let split_at = after_tasks.find(" (").unwrap_or(after_tasks.len());
                let (time, tail) = after_tasks.split_at(split_at);
                if is_duration_span(time) {
                    let changed = parse_simple_parens(tail)?;
                    return Some(ParsedWake {
                        pre_qualifiers: vec![tasks.to_string()],
                        ..ParsedWake::new(ParsedCause::Lingering, format!("idle {time}"), changed)
                    });
                }
            }
        }
    }
    if let Some(rest) = s.strip_prefix("ended a turn after ask ") {
        let (ask_id, after_id) = rest.split_once(" was sent")?;
        if !ask_id.is_empty() && ask_id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            let (tasks_q, after_tasks) = parse_running_tasks(after_id)?;
            let tail = after_tasks.strip_prefix("; receipt unconfirmed")?;
            let changed = parse_simple_parens(tail)?;
            return Some(ParsedWake {
                pre_qualifiers: vec!["receipt unconfirmed".into()],
                post_qualifiers: tasks_q.into_iter().collect(),
                ..ParsedWake::new(ParsedCause::AnsweredUnconfirmed, "ended turn after ask", changed)
            });
        }
    }
    if let Some(rest) = s.strip_prefix("ended its turn after your ask went in") {
        let (tasks_q, tail) = parse_running_tasks(rest)?;
        let changed = parse_simple_parens(tail)?;
        return Some(ParsedWake {
            post_qualifiers: tasks_q.into_iter().collect(),
            ..ParsedWake::new(ParsedCause::Answered, "answered your ask", changed)
        });
    }
    const FIXED: &[(&str, ParsedCause, &str)] = &[
        ("delivered and finished its turn", ParsedCause::Delivered { finished: true }, "delivered"),
        ("delivered", ParsedCause::Delivered { finished: false }, "delivered"),
        ("merged and finished its turn", ParsedCause::Merged { finished: true }, "merged"),
        ("merged", ParsedCause::Merged { finished: false }, "merged"),
        ("finished its turn", ParsedCause::Finished, "finished its turn"),
        ("has news from the forge", ParsedCause::Forge, "forge news"),
        ("ended its turn on an error", ParsedCause::Failed, "turn failed"),
        ("exited mid-turn", ParsedCause::Exited, "exited mid-turn"),
        ("exited between turns", ParsedCause::Exited, "exited between turns"),
        ("hit a usage limit", ParsedCause::Limited, "hit a usage limit"),
        ("stops on a plan", ParsedCause::Planned, "stops on a plan"),
        ("asks a question", ParsedCause::Asked, "asks a question"),
        ("did not confirm your ask", ParsedCause::Unconfirmed, "did not confirm your ask"),
    ];
    for &(lit, cause, summary) in FIXED {
        if let Some(rest) = s.strip_prefix(lit) {
            let changed = parse_simple_parens(rest)?;
            let pre = match cause {
                ParsedCause::Delivered { finished: true }
                | ParsedCause::Merged { finished: true } => vec!["finished its turn".into()],
                _ => Vec::new(),
            };
            return Some(ParsedWake {
                pre_qualifiers: pre,
                ..ParsedWake::new(cause, summary, changed)
            });
        }
    }
    None
}

/// What a crash's line says beside `crashed` (T-1975, `AgentEnd::facts`).
fn is_crash_part(part: &str) -> bool {
    let word = |w: &str| !w.is_empty() && w.bytes().all(|b| b.is_ascii_alphanumeric());
    if let Some(status) = part.strip_prefix("status ") {
        let (code, name) = status.split_once(' ').unwrap_or((status, "none"));
        return code.parse::<i32>().is_ok() && word(name);
    }
    part.strip_prefix("signal ").is_some_and(word)
        || part.strip_suffix(" seats exited at once").is_some_and(|n| n.parse::<u32>().is_ok())
        || matches!(part, "had background tasks running" | "running again")
}

/// Match `""` or `" (<why>)"` up to the final byte, allowing nested or cut `(` inside `<why>`.
fn parse_outer_parens(rest: &str) -> Option<Option<String>> {
    if rest.is_empty() {
        return Some(None);
    }
    let inner = rest.strip_prefix(" (")?.strip_suffix(')')?;
    Some(Some(inner.to_string()))
}

/// Byte offset of the matching close, starting just after the opening '('.
fn closing_paren(inner: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (i, b) in inner.bytes().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' if depth == 0 => return Some(i),
            b')' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// Match `""` or `" (<changed>)"` up to the final byte, rejecting any early `)`
/// that would span across two separate parenthesized groups while allowing
/// a trailing unclosed `(` from `cap_bytes` truncation inside `job_word`.
fn parse_simple_parens(rest: &str) -> Option<Option<String>> {
    if rest.is_empty() {
        return Some(None);
    }
    let inner = rest.strip_prefix(" (")?.strip_suffix(')')?;
    if closing_paren(inner).is_some() {
        return None;
    }
    Some(Some(inner.to_string()))
}

fn parse_escaped_quote(s: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut chars = s.char_indices();
    while let Some((idx, ch)) = chars.next() {
        match ch {
            '\\' => {
                let (_, esc) = chars.next()?;
                out.push(esc);
            }
            '"' => return Some((out, &s[idx + 1..])),
            other => out.push(other),
        }
    }
    None
}

fn is_duration_span(s: &str) -> bool {
    let Some((num, unit)) = s.split_once(' ') else { return false };
    !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) && matches!(unit, "s" | "min" | "h")
}

fn is_tasks_words(s: &str) -> bool {
    if s == "background tasks" || s == "1 background task" {
        return true;
    }
    s.strip_suffix(" background tasks")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn parse_running_tasks(s: &str) -> Option<(Option<String>, &str)> {
    let Some(rest) = s.strip_prefix(", with ") else {
        return Some((None, s));
    };
    let (tasks, tail) = rest.split_once(" still running")?;
    if !is_tasks_words(tasks) {
        return None;
    }
    Some((Some(format!("{tasks} running")), tail))
}

fn is_leg_count(part: &str) -> bool {
    let Some((leg, count)) = part.rsplit_once(' ') else { return false };
    !leg.is_empty()
        && !leg.contains(' ')
        && !count.is_empty()
        && count.bytes().all(|b| b.is_ascii_digit())
}

fn is_forge_edge_part(part: &str) -> bool {
    if part == "merged since" {
        return false;
    }
    if part == "reviewed here" {
        return true;
    }
    const FORGE_PREFIXES: &[&str] = &[
        "opened ",
        "merged ",
        "pipeline ",
        "merged pipeline ",
        "deployed to ",
        "waiting on ",
        "conflict",
        "review ",
        "changes requested",
        "open ",
        "closed ",
        "draft ",
    ];
    FORGE_PREFIXES.iter().any(|p| part.starts_with(p))
}

/// Split `changed` on top-level `", "` (`depth == 0`), keeping commas inside
/// parenthesized matrix job names (`Test (ubuntu-latest, stable)`) intact. If
/// `forge::job_word` truncated a job name mid-parenthesis (`!rest.contains(')')`),
/// still split before a trailing known top-level delta token (`after a restart`,
/// `merged since`, `merge: …`, or another forge edge).
fn split_changed_parts(changed: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    let bytes = changed.as_bytes();
    let mut idx = 0;
    while idx < bytes.len() {
        match bytes[idx] {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b',' if bytes.get(idx + 1) == Some(&b' ') => {
                let after = &changed[idx + 2..];
                let unclosed_cut_boundary = depth > 0 && !after.contains(')') && {
                    let next = after.split(", ").next().unwrap_or(after);
                    next == "after a restart"
                        || next == "merged since"
                        || next.starts_with("merge: ")
                        || is_forge_edge_part(next)
                };
                if depth == 0 || unclosed_cut_boundary {
                    out.push(&changed[start..idx]);
                    start = idx + 2;
                    depth = 0;
                    idx += 2;
                    continue;
                }
            }
            _ => {}
        }
        idx += 1;
    }
    out.push(&changed[start..]);
    out
}

fn apply_changed(
    cause: ParsedCause,
    changed: &str,
    summary: &mut String,
    qualifiers: &mut Vec<String>,
) -> Option<()> {
    let parts = split_changed_parts(changed);
    let mut i = 0;
    let mut merged = false;
    let mut needs_rebase = false;
    let mut merge_owner: Option<String> = None;
    let mut commit_sha: Option<String> = None;
    let mut answered_delivered = false;
    let mut restart = false;
    let mut forge_edges: Vec<String> = Vec::new();
    let mut in_ahead_legs = false;

    while i < parts.len() {
        let part = parts[i];
        i += 1;
        if in_ahead_legs && is_leg_count(part) {
            continue;
        }
        in_ahead_legs = false;

        if part == "after a restart" {
            restart = true;
            continue;
        }
        if part == "hand since lowered" && cause == ParsedCause::Raised {
            qualifiers.push("lowered".into());
            continue;
        }
        if part == "nothing new to merge" {
            continue;
        }
        if part == "merged since" {
            merged = true;
            continue;
        }
        if is_forge_edge_part(part) {
            forge_edges.push(part.to_string());
            continue;
        }
        if let Some(rest) = part.strip_prefix("ask ") {
            if rest.split_once(": ").is_some_and(|(id, said)| {
                !id.is_empty()
                    && id.bytes().all(|b| b.is_ascii_alphanumeric())
                    && (matches!(said, "sent" | "handed" | "taken" | "unknown")
                        // A lost ask with why (T-1609), on any cause.
                        || said.split_once(" — ").is_some_and(|(status, why)| {
                            matches!(status, "unknown" | "dropped") && !why.is_empty()
                        }))
            }) {
                continue;
            }
        }
        if let Some(ms) = part.strip_prefix("merge_state ") {
            let target = ms.rsplit(" → ").next().unwrap_or(ms);
            if target == "needs_rebase" {
                needs_rebase = true;
                if !ms.contains(" → ") || ms.starts_with("clean → ") || ms.starts_with("merged → ")
                {
                    answered_delivered = true;
                }
            } else if target == "merged" {
                merged = true;
            } else if target == "clean" {
                // `worktree::merge_word`'s fourth state; no extra qualifier needed.
            } else if target == "ahead" || target.strip_prefix("ahead ").is_some_and(is_leg_count) {
                answered_delivered = true;
                if target.starts_with("ahead ") {
                    in_ahead_legs = true;
                }
            } else {
                return None;
            }
            continue;
        }
        if let Some(by) = part.strip_prefix("merge: ") {
            if by != "crown" && !by.is_empty() {
                merge_owner = Some(format!("merge: {by}"));
            }
            continue;
        }
        if part.starts_with("ahead ") && part.contains(" → ") {
            answered_delivered = true;
            continue;
        }
        if part.split(" · ").all(|item| {
            item.split_once(' ').is_some_and(|(n, unit)| {
                n.parse::<u32>().is_ok() && matches!(unit, "rounds" | "reopens")
            })
        }) {
            qualifiers.push(part.to_string());
            continue;
        }
        if part.starts_with("commit ") {
            commit_sha = Some(part.to_string());
            continue;
        }
        if part.starts_with("column ") {
            continue;
        }
        if i == 1
            && matches!(cause, ParsedCause::Failed | ParsedCause::Exited)
            && matches!(
                part,
                "server error"
                    | "invalid request"
                    | "model not found"
                    | "max output tokens"
                    | "unknown"
                    | "quit"
                    | "cleared"
                    | "resumed"
                    | "logged out"
                    | "crashed"
                    | "killed"
                    | "dismissed"
            )
        {
            qualifiers.push(part.to_string());
            continue;
        }
        if cause == ParsedCause::Exited && is_crash_part(part) {
            qualifiers.push(part.to_string());
            continue;
        }
        return None;
    }

    match cause {
        ParsedCause::Delivered { .. } if merged => {
            *summary = "delivered and merged".into();
        }
        ParsedCause::Merged { .. } => {}
        ParsedCause::Answered | ParsedCause::AnsweredUnconfirmed => {
            if merged {
                qualifiers.push("merged".into());
            } else if answered_delivered && commit_sha.is_none() {
                qualifiers.push("delivered".into());
            }
        }
        _ if merged => {
            qualifiers.push("merged".into());
        }
        _ => {}
    }

    if needs_rebase && !merged {
        qualifiers.push("needs rebase".into());
    }
    if let Some(owner) = merge_owner.filter(|_| !merged) {
        qualifiers.push(owner);
    }
    if let Some(sha) = commit_sha {
        qualifiers.push(sha);
    }
    if cause == ParsedCause::Forge {
        if !forge_edges.is_empty() {
            *summary = forge_edges.join(", ");
        }
    } else {
        qualifiers.extend(forge_edges);
    }
    if restart {
        qualifiers.push("after a restart".into());
    }
    Some(())
}

/// The acts `ticket`'s conversation says (T-1162), oldest first, keeping inline
/// worker titles on the crown's conversation (used by Mesophon's `ActRow`,
/// where the phone has no hover/walk tips).
pub fn lines_of(
    board: &crate::board::Board,
    tiers: &crate::tier::Book,
    acts: &[CrownAct],
    ticket: ulid::Ulid,
) -> Vec<Line> {
    lines_of_with(board, tiers, acts, ticket, |id| {
        board.ticket(id).map(|t| ResolvedSubject {
            key: t.short_key.clone(),
            title: t.title.clone(),
            show_title: true,
        })
    })
}

/// [`lines_of`] with an explicit subject lookup so the TUI can omit inline
/// titles on live and `key_cache`-resolved archived tickets (`show_title: false`)
/// while retaining `“title”` when `show_title` is `true` (and keeping the new
/// title inline on legacy `renamed` acts whose `detail` is the new title itself).
pub fn lines_of_with(
    board: &crate::board::Board,
    tiers: &crate::tier::Book,
    acts: &[CrownAct],
    ticket: ulid::Ulid,
    lookup: impl Fn(ulid::Ulid) -> Option<ResolvedSubject>,
) -> Vec<Line> {
    lines_of_at(board, tiers, acts, ticket, crate::clock::now_ms(), lookup)
}

/// [`lines_of_with`] at a given time: an assistant's question still waiting
/// says for how long (T-2172).
pub fn lines_of_at(
    board: &crate::board::Board,
    tiers: &crate::tier::Book,
    acts: &[CrownAct],
    ticket: ulid::Ulid,
    now_ms: u64,
    lookup: impl Fn(ulid::Ulid) -> Option<ResolvedSubject>,
) -> Vec<Line> {
    let messages = messages(acts);
    let crown_short = board.crown.and_then(|c| {
        board.ticket(c).map(|t| t.short_key.clone()).or_else(|| lookup(c).map(|s| s.key))
    });
    let mut out = Vec::new();
    for a in acts {
        let own = a.crown == ticket;
        if !own && a.ticket != ticket {
            continue;
        }
        // A start names its tier (T-1263): a line written before the
        // daemon wrote the name holds the tier's id, which is named here,
        // or left unsaid when this machine has no such tier.
        let named;
        let a = if a.act == "started" && a.detail.parse::<ulid::Ulid>().is_ok() {
            named = CrownAct {
                detail: tiers.get(&a.detail).map(|t| t.name).unwrap_or_default(),
                ..a.clone()
            };
            &named
        } else {
            a
        };
        let previous = a.previous_title.as_deref().filter(|_| a.act == "renamed");
        let (name, owns);
        let mut title = String::new();
        let mut target_key = None;
        let subject = if own && a.ticket != ticket {
            let Some(sub) = lookup(a.ticket) else { continue };
            target_key = Some(sub.key.clone());
            if sub.show_title && previous.is_none() && !sub.title.is_empty() {
                name = format!("{} “{}”", sub.key, sub.title);
                title = sub.title;
            } else {
                name = sub.key;
            }
            owns = format!("{name}'s");
            Subject { name: &name, own: &owns }
        } else {
            Subject { name: "this ticket", own: "this ticket's" }
        };
        if a.act == "renamed" && previous.is_none() && !a.detail.is_empty() && title.is_empty() {
            title = a.detail.clone();
        }
        // Words this conversation holds: an ask into this ticket's, a road's
        // into the crown's own. The crown's ask to another ticket went into
        // that one's conversation, not its own (T-1289).
        let words = a.words.filter(|_| a.ticket == ticket);
        let Some(mut said) = sentence(a, &subject) else { continue };
        // How an assistant's message ended, on its row and on the prompt
        // that held its words alike.
        let tail = message_tail(a, &messages, now_ms);
        said.push_str(&tail);
        let (head, title) = match words.and(words_head(a)) {
            Some(head) => (head + &tail, String::new()),
            None => (said.clone(), title),
        };
        let crown_key = own
            .then(|| {
                board
                    .ticket(a.crown)
                    .map(|t| t.short_key.clone())
                    .or_else(|| lookup(a.crown).map(|s| s.key))
                    .or_else(|| crown_short.clone())
            })
            .flatten();
        out.push(Line {
            ms: a.at_ms,
            head,
            title,
            alone: said,
            target_key,
            crown_key,
            wake_detail: (a.act == WOKE_CROWN).then(|| a.detail.clone()),
            road: is_board_road(a),
            body: match previous {
                Some(before) => format!("{BEFORE}{before}\n{AFTER}{}", a.detail),
                None => body(a).unwrap_or_default().to_string(),
            },
            rename: previous.is_some(),
            // The crown's own conversation says what started its turn.
            cause: a.cause.as_ref().filter(|_| !own).map(cause_line),
            words,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(word: &str, detail: &str) -> CrownAct {
        CrownAct {
            at_ms: 1,
            crown: ulid::Ulid(1),
            ticket: ulid::Ulid(2),
            act: word.into(),
            detail: detail.into(),
            previous_title: None,
            words: None,
            cause: None,
            msg: None,
            why: String::new(),
        }
    }

    const HERE: Subject = Subject { name: "this ticket", own: "this ticket's" };

    #[test]
    fn the_key_is_whitespace_blind_and_tells_words_apart() {
        assert_eq!(words_key("fix  the\nloop "), words_key("fix the loop"));
        assert_ne!(words_key("fix the loop"), words_key("fix the loops"));
        assert_ne!(words_key("ab c"), words_key("a bc"));
        // Stable across builds: a line outlives the binary that wrote it.
        assert_eq!(words_key(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(words_key(" fix\tthe  loop\n"), 0xd598_1c00_1e96_aff7);
        // UTF-8 bytes, an ideographic space between words: the phone's
        // `wordsKey` pins the same (T-1309).
        assert_eq!(words_key("שלום\u{3000} עולם"), 0xaeed_b9d4_d4e9_7474);
    }

    #[test]
    fn every_touch_word_reads_as_a_persons_sentence() {
        let there = Subject { name: "T-14", own: "T-14's" };
        let deleted = Subject { name: "T-999 “Fix login”", own: "T-999 “Fix login”'s" };
        let cases = [
            ("moved", "REVIEW", "crown moved this ticket to REVIEW"),
            ("renamed", "Fix login loop", "crown renamed this ticket “Fix login loop”"),
            ("tagged", "BUG", "crown tagged this ticket BUG"),
            ("untagged", "BUG", "crown took BUG off this ticket"),
            ("note", "", "crown wrote a note on this ticket"),
            ("workspace", "worktree", "crown set this ticket's workspace to worktree"),
            ("archived", "", "crown archived this ticket"),
            ("restored", "", "crown restored this ticket"),
            ("started", "Opus", "crown started this ticket's agent on Opus"),
            ("woken", "", "crown woke this ticket's agent"),
            ("parked", "", "crown parked this ticket's agent"),
            ("watched", "", "crown watches this ticket"),
            ("unwatched", "", "crown stopped watching this ticket"),
            ("merged", "main", "crown merged this ticket's branch into main"),
            ("created", "", "crown filed this ticket"),
            ("held", "", "crown held this ticket out of the merge train"),
            ("returned", "", "crown gave this ticket back to the merge train"),
            ("close shell?", "", "crown asked to close this ticket's shell"),
            ("accepted plan", "", "crown accepted this ticket's plan"),
            ("answered", "yes", "crown answered this ticket's question"),
            ("sent plan back", "revise", "crown sent this ticket's plan back"),
            ("denied permission", "use rg", "crown denied this ticket's permission"),
            ("asked", "", "crown asked this ticket's agent"),
        ];
        for (word, detail, want) in cases {
            assert_eq!(sentence(&act(word, detail), &HERE).as_deref(), Some(want), "{word}");
        }
        assert_eq!(
            sentence(&act("moved", "DONE"), &there).as_deref(),
            Some("crown moved T-14 to DONE")
        );
        assert_eq!(
            sentence(&act("asked", ""), &there).as_deref(),
            Some("crown asked T-14's agent")
        );
        assert_eq!(
            sentence(&act("moved", "DONE"), &deleted).as_deref(),
            Some("crown moved T-999 “Fix login” to DONE")
        );
        assert_eq!(
            sentence(&act(ASKED_BOARD, "relay"), &HERE).as_deref(),
            Some("crown asked the relay board")
        );
        // The bolt's own word says nothing on a page.
        assert_eq!(sentence(&act("woke", ""), &HERE), None);
        // No sentence names a tool.
        for word in ["moved", "asked", "merged", "held", "parked", "note", "watched"] {
            let s = sentence(&act(word, "x"), &HERE).unwrap();
            assert!(!s.contains('_'), "{s}");
        }

        // `lines_of` (Mesophon phone) retains inline worker titles since phone
        // rows have no hover/walk tips, whereas `lines_of_with(..., show_title: false)`
        // (TUI) omits inline titles on live/archived tickets, keeps the new title
        // on legacy `renamed` acts, omits it on modern `renamed` acts, and retains
        // `“Title”` when `show_title: true`.
        let mut board = crate::board::Board::default();
        let crown = ulid::Ulid(1);
        let worker = ulid::Ulid(2);
        let gone = ulid::Ulid(3);
        board.crown = Some(crown);
        let tc: crate::board::Ticket = serde_json::from_value(serde_json::json!({
            "id": crown, "short_key": "T-1", "title": "Crown", "column": "TODO",
            "order": "a", "created_at": "@1",
        }))
        .unwrap();
        let tw: crate::board::Ticket = serde_json::from_value(serde_json::json!({
            "id": worker, "short_key": "T-14", "title": "Fix login", "column": "IN PROGRESS",
            "order": "b", "created_at": "@1",
        }))
        .unwrap();
        board.tickets = vec![tc, tw];
        let tiers = crate::tier::MachineTiers::default();
        let book = crate::tier::Book::new(&tiers, &board);
        // `act` is crown `Ulid(1)` acting on worker `Ulid(2)`.
        let acts = vec![
            act("asked", ""),
            CrownAct { at_ms: 2, ..act("renamed", "New title") },
            CrownAct {
                at_ms: 3,
                previous_title: Some("New title".into()),
                ..act("renamed", "Newer")
            },
            CrownAct { at_ms: 4, ticket: gone, ..act("moved", "DONE") },
        ];
        let phone_lines = lines_of(&board, &book, &acts, crown);
        let phone_rows = crate::mesophon::ActRow::page(&phone_lines);
        assert_eq!(phone_rows.len(), 3);
        assert_eq!(phone_rows[0].text, "crown asked T-14 “Fix login”'s agent");
        assert_eq!(phone_rows[1].text, "crown renamed T-14 “Fix login” “New title”");
        assert_eq!(
            (phone_rows[2].text.as_str(), phone_rows[2].body.as_str()),
            ("crown renamed T-14", "Before  New title\nAfter   Newer")
        );

        let tui_lines = lines_of_with(&board, &book, &acts, crown, |id| {
            if id == gone {
                Some(ResolvedSubject {
                    key: "T-999".into(),
                    title: "Old title".into(),
                    show_title: true,
                })
            } else {
                board.ticket(id).map(|t| ResolvedSubject {
                    key: t.short_key.clone(),
                    title: t.title.clone(),
                    show_title: false,
                })
            }
        });
        assert_eq!(tui_lines.len(), 4);
        assert_eq!(
            (tui_lines[0].head.as_str(), tui_lines[0].title.as_str()),
            ("crown asked T-14's agent", "")
        );
        assert_eq!(
            (tui_lines[1].head.as_str(), tui_lines[1].title.as_str()),
            ("crown renamed T-14 “New title”", "New title")
        );
        assert_eq!(
            (tui_lines[2].head.as_str(), tui_lines[2].title.as_str(), tui_lines[2].rename),
            ("crown renamed T-14", "", true)
        );
        assert_eq!(
            (
                tui_lines[3].head.as_str(),
                tui_lines[3].title.as_str(),
                tui_lines[3].target_key.as_deref()
            ),
            ("crown moved T-999 “Old title” to DONE", "Old title", Some("T-999"))
        );
    }

    #[test]
    fn the_prompt_an_act_carried_says_whose_it_was() {
        assert_eq!(words_head(&act("asked", "")).as_deref(), Some("crown asked"));
        assert_eq!(
            words_head(&act(BOARD_REPLIED, "relay")).as_deref(),
            Some("the relay board's crown replied")
        );
        assert_eq!(words_head(&act("moved", "DONE")), None);
    }

    #[test]
    fn a_cause_names_who_started_the_crowns_turn() {
        assert_eq!(cause_line(&Cause::Person), "after you asked the crown");
        assert_eq!(
            cause_line(&Cause::Board { board: "relay".into(), reply: false }),
            "after the relay board's crown asked"
        );
        assert_eq!(
            cause_line(&Cause::Wake { news: "T-14 “Fix” delivered".into() }),
            "after the board told the crown: T-14 “Fix” delivered"
        );
    }

    #[test]
    fn a_rename_keeps_two_independently_bounded_titles_and_reads_older_acts() {
        let old = act("renamed", "New");
        let json = serde_json::to_value(&old).unwrap();
        assert!(json.get("previous_title").is_none());
        let legacy: CrownAct = serde_json::from_value(json).unwrap();
        assert_eq!(sentence(&legacy, &HERE).unwrap(), "crown renamed this ticket “New”");
        let long = format!("{}雪", "a".repeat(DETAIL_BYTES - 1));
        let before = title_detail(&long);
        assert_eq!(before, format!("{}…", "a".repeat(DETAIL_BYTES - "…".len())));
        let after = title_detail(&"ש".repeat(DETAIL_BYTES));
        assert!(after.ends_with('…') && after.len() <= DETAIL_BYTES);
        assert_eq!(title_detail("a\x07b"), "ab");
        assert_eq!(title_detail(&"a".repeat(DETAIL_BYTES)), "a".repeat(DETAIL_BYTES));
        let change = CrownAct { previous_title: Some(before), detail: after, ..old };
        assert_eq!(
            serde_json::from_value::<CrownAct>(serde_json::to_value(&change).unwrap()).unwrap(),
            change
        );
    }

    #[test]
    fn a_line_from_an_older_build_reads_with_what_it_held() {
        let line = r#"{"at_ms":5,"crown":"01ARZ3NDEKTSV4RRFFQ69G5FAV","ticket":"01ARZ3NDEKTSV4RRFFQ69G5FAV","act":"moved"}"#;
        let a: CrownAct = serde_json::from_str(line).unwrap();
        assert_eq!((a.detail.as_str(), a.words, a.cause), ("", None, None));
        let round = serde_json::to_string(&CrownAct {
            cause: Some(Cause::Board { board: "relay".into(), reply: true }),
            ..a
        })
        .unwrap();
        assert!(
            round.contains(r#""cause":{"by":"board","board":"relay","reply":true}"#),
            "{round}"
        );
    }

    #[test]
    fn count_qualifiers_survive_a_coalesced_wake() {
        let raw = r#"T-1 "a" delivered (3 rounds · 2 reopens); T-2 "b" merged (2 reopens) ∙ get_ticket key=T-1, T-2 for state and notes"#;
        let events = parse_wake(raw, None).unwrap();
        assert!(events[0].qualifiers.contains(&"3 rounds · 2 reopens".into()));
        assert!(events[1].qualifiers.contains(&"2 reopens".into()));
    }

    /// T-1975: how a crash went rides its brackets, and a line from before
    /// it did still reads.
    #[test]
    fn a_crash_says_how_it_went() {
        let line = "T-1 \"a\" exited between turns (crashed, signal SIGKILL, 3 seats exited at \
                    once, had background tasks running, merge_state ahead, running \
                    again); T-2 \"b\" exited mid-turn (crashed, status 143 SIGTERM) \
                    ∙ get_ticket key=T-1, T-2 for state and notes";
        let events = parse_wake(line, None).unwrap();
        assert_eq!(events[0].summary, "exited between turns");
        for said in ["crashed", "signal SIGKILL", "3 seats exited at once", "running again"] {
            assert!(events[0].qualifiers.iter().any(|q| q == said), "{said}: {:?}", events[0]);
        }
        assert_eq!(events[1].qualifiers, ["crashed", "status 143 SIGTERM"]);
        let odd = line.replace("signal SIGKILL", "signal of doom");
        assert!(parse_wake(&odd, None).is_none_or(|e| e[0].summary != "exited between turns"));
    }

    #[test]
    fn restart_prefix_stops_before_a_title_that_looks_like_a_task_note() {
        let line = concat!(
            "T-10 found exited at a restart (crashed); ",
            r#"T-20 "job had background tasks running; retry" exited mid-turn (crashed)"#,
            " ∙ get_ticket key=T-10, T-20 for state and notes",
        );
        let events = parse_wake(line, None).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].qualifiers, ["crashed"]);
        assert_eq!(events[1].title.as_deref(), Some("job had background tasks running; retry"));
        assert_eq!(events[1].summary, "exited mid-turn");
    }

    #[test]
    fn restart_prefix_keeps_the_separator_inside_a_lost_ask_reason() {
        let detail = concat!(
            "T-10 found exited at a restart (crashed, ask 01J00000000000000000000000: ",
            "dropped — refused (hook); retry); T-10 had background tasks running",
        );
        let line = format!("{detail} ∙ get_ticket key=T-10 for state and notes");
        let events = parse_wake(&line, None).unwrap();
        assert_eq!(events, parse_wake_detail(detail, None).unwrap());
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].qualifiers, ["crashed", "had background tasks running"]);
        assert!(parse_wake(&line.replace("retry)", "retry"), None).is_none());
    }

    #[test]
    fn restart_exits_match_the_trailer_and_only_qualify_the_workers_with_tasks() {
        let news = "T-354, T-351, T-260 found exited at a restart (crashed); T-260 had background tasks running";
        let detail = parse_wake_detail(news, None).unwrap();
        assert_eq!(detail.len(), 3);
        assert_eq!(detail[0].qualifiers, ["crashed"]);
        assert_eq!(detail[2].qualifiers, ["crashed", "had background tasks running"]);
        let line = format!("{news}; T-355 \"worker\" exited mid-turn (crashed, after a restart) ∙ get_ticket key=T-354, T-351, T-260, T-355 for state and notes");
        let events = parse_wake(&line, None).unwrap();
        assert_eq!(events[..3], detail);
        assert_eq!(events[3].summary, "exited mid-turn");
        assert!(parse_wake(&line.replace("key=T-354", "key=T-42"), None).is_none());
        assert!(parse_wake_detail(&news.replace("T-260 had", "T-42 had"), None).is_none());
    }

    #[test]
    fn parse_wake_structures_coalesced_events_hostile_titles_and_qualifiers() {
        let raw = concat!(
            r#"T-841 "Reuse archived items in new orders" raised its hand: "#,
            r#""Proposal \"v2\" \\ ready; check (4 decisions)" (hand since lowered, column IN PROGRESS); "#,
            r#"T-803 "Mark "x" delivered (fast); T-835 "fake" merged" has news from the forge (pipeline passed !192 !62 !29); "#,
            r#"T-835 "BUL: three Order/Delivery automations" has run its turn 10 min, past the 10 min it expected; "#,
            r#"T-798 "Webhook retry" delivered (merge_state ahead → needs_rebase, merge: train, ahead 1 → 2, column REVIEW, opened !194) "#,
            r#"∙ get_ticket key=T-841, T-803, T-835, T-798 for state and notes"#,
        );
        let events = parse_wake(raw, Some("T-1")).expect("parses coalesced wake");
        assert_eq!(events.len(), 4);
        assert_eq!(
            events[0],
            WakeEvent {
                key: Some("T-841".into()),
                title: Some("Reuse archived items in new orders".into()),
                summary: "raised its hand".into(),
                qualifiers: vec!["lowered".into()],
                quote: Some("Proposal \"v2\" \\ ready; check (4 decisions)".into()),
            }
        );
        assert_eq!(
            events[1],
            WakeEvent {
                key: Some("T-803".into()),
                title: Some("Mark \"x\" delivered (fast); T-835 \"fake\" merged".into()),
                summary: "pipeline passed !192 !62 !29".into(),
                qualifiers: Vec::new(),
                quote: None,
            }
        );
        assert_eq!(
            events[2],
            WakeEvent {
                key: Some("T-835".into()),
                title: Some("BUL: three Order/Delivery automations".into()),
                summary: "ran 10 min".into(),
                qualifiers: vec!["past 10 min expected".into()],
                quote: None,
            }
        );
        assert_eq!(
            events[3],
            WakeEvent {
                key: Some("T-798".into()),
                title: Some("Webhook retry".into()),
                summary: "delivered".into(),
                qualifiers: vec![
                    "needs rebase".into(),
                    "merge: train".into(),
                    "opened !194".into()
                ],
                quote: None,
            }
        );
    }

    #[test]
    fn parse_wake_covers_all_remaining_shapes_and_fails_closed_whole_wake() {
        let cases = [
            (
                r#"T-14 "Checkout" delivered (commit 1a2b3c4, column REVIEW) ∙ get_ticket key=T-14 for state and notes"#,
                WakeEvent {
                    key: Some("T-14".into()),
                    title: Some("Checkout".into()),
                    summary: "delivered".into(),
                    qualifiers: vec!["commit 1a2b3c4".into()],
                    quote: None,
                },
            ),
            (
                r#"T-14 "Train" delivered and finished its turn (merge_state merged, column DONE) ∙ get_ticket key=T-14 for state and notes"#,
                WakeEvent {
                    key: Some("T-14".into()),
                    title: Some("Train".into()),
                    summary: "delivered and merged".into(),
                    qualifiers: vec!["finished its turn".into()],
                    quote: None,
                },
            ),
            (
                r#"T-819 "PDF" ended its turn after your ask went in, with 2 background tasks still running (ask 01M8K9Q2V7R3T5N8P1J4W6X0YZ: taken, merge_state clean → ahead, merge: crown, ahead 0 → 1, column REVIEW, after a restart) ∙ get_ticket key=T-819 for state and notes"#,
                WakeEvent {
                    key: Some("T-819".into()),
                    title: Some("PDF".into()),
                    summary: "answered your ask".into(),
                    qualifiers: vec![
                        "delivered".into(),
                        "2 background tasks running".into(),
                        "after a restart".into(),
                    ],
                    quote: None,
                },
            ),
            (
                r#"T-1585 "PR tip" ended its turn after your ask went in (ask 01M8KADTMAPMHKGQCWF7PGY9H3: taken, merge: crown) ∙ get_ticket key=T-1585 for state and notes"#,
                WakeEvent {
                    key: Some("T-1585".into()),
                    title: Some("PR tip".into()),
                    summary: "answered your ask".into(),
                    qualifiers: Vec::new(),
                    quote: None,
                },
            ),
            (
                r#"T-14 "Unack" ended a turn after ask 01M8KADTMAPMHKGQCWF7PGY9H3 was sent, with 1 background task still running; receipt unconfirmed ∙ get_ticket key=T-14 for state and notes"#,
                WakeEvent {
                    key: Some("T-14".into()),
                    title: Some("Unack".into()),
                    summary: "ended turn after ask".into(),
                    qualifiers: vec![
                        "receipt unconfirmed".into(),
                        "1 background task running".into(),
                    ],
                    quote: None,
                },
            ),
            (
                r#"T-14 "Boot" could not start (its agent exited: crashed, status 1: open (os error 2) (cut) ∙ get_ticket key=T-14 for state and notes"#,
                WakeEvent {
                    key: Some("T-14".into()),
                    title: Some("Boot".into()),
                    summary: "could not start".into(),
                    qualifiers: vec![
                        "its agent exited: crashed, status 1: open (os error 2) (cut".into()
                    ],
                    quote: None,
                },
            ),
            (
                r#"T-1 "Crown" integration branch promoted to main (develop → main (api, web)) ∙ get_ticket key=T-1 for state and notes"#,
                WakeEvent {
                    key: None,
                    title: None,
                    summary: "integration branch promoted to main".into(),
                    qualifiers: vec!["develop → main (api, web)".into()],
                    quote: None,
                },
            ),
        ];
        for (raw, want) in cases {
            assert_eq!(parse_wake(raw, Some("T-1")), Some(vec![want]), "{raw}");
        }

        // Negative controls: custom template or any malformed event falls back whole-wake to None.
        assert_eq!(parse_wake("Custom wake: T-14 finished", Some("T-1")), None);
        assert_eq!(
            parse_wake(
                r#"T-14 "A" delivered; T-15 "B" unknown custom clause ∙ get_ticket key=T-14, T-15 for state and notes"#,
                Some("T-1")
            ),
            None
        );
        assert_eq!(
            parse_wake(
                r#"T-14 "A" delivered ∙ get_ticket key=T-14, T-15 for state and notes"#,
                Some("T-1")
            ),
            None
        );

        // Ambiguous hostile title on the trailing event (two distinct valid splits)
        // fails closed to `None` rather than misattributing `merged` to T-841.
        assert_eq!(
            parse_wake(
                r#"T-841 "x" delivered; T-803 "a" merged; T-803 "b" finished its turn ∙ get_ticket key=T-841, T-803 for state and notes"#,
                Some("T-1")
            ),
            None
        );
        // Intra-segment quote ambiguity also fails closed to `None`.
        assert_eq!(
            parse_wake(
                r#"T-14 "a" could not start (x " could not start (y)) ∙ get_ticket key=T-14 for state and notes"#,
                Some("T-1")
            ),
            None
        );
        // Reversed arrangement with hostile title on the earlier event has only one
        // `; T-803 "` anchor and parses unambiguously.
        assert_eq!(
            parse_wake(
                r#"T-841 "a" merged; T-841 "b" delivered; T-803 "x" finished its turn ∙ get_ticket key=T-841, T-803 for state and notes"#,
                Some("T-1")
            ),
            Some(vec![
                WakeEvent {
                    key: Some("T-841".into()),
                    title: Some(r#"a" merged; T-841 "b"#.into()),
                    summary: "delivered".into(),
                    qualifiers: Vec::new(),
                    quote: None,
                },
                WakeEvent {
                    key: Some("T-803".into()),
                    title: Some("x".into()),
                    summary: "finished its turn".into(),
                    qualifiers: Vec::new(),
                    quote: None,
                },
            ])
        );
    }

    #[test]
    fn parse_wake_detail_handles_untitled_news_and_240_byte_cap_cuts() {
        let full =
            "T-798 delivered (merge_state ahead → needs_rebase, merge: train, opened !194); \
                    T-803 has news from the forge (pipeline passed !192 !62 !29); \
                    T-835 has run its turn 10 min, past the 10 min it expected; \
                    T-840 finished its turn (nothing new to merge, column REVIEW)";
        let capped = crate::text::cap_bytes(full, DETAIL_BYTES);
        assert!(capped.len() <= DETAIL_BYTES && capped.len() >= DETAIL_BYTES - 3);
        let events = parse_wake_detail(capped, Some("T-1")).expect("parses capped detail");
        assert_eq!(events.len(), 4);
        assert_eq!(
            events[0].qualifiers,
            vec!["needs rebase".to_string(), "merge: train".to_string(), "opened !194".to_string()]
        );
        assert_eq!(events[1].summary, "pipeline passed !192 !62 !29");
        assert_eq!(events[2].summary, "ran 10 min");
        assert!(events[3].summary.ends_with('…'), "{:?}", events[3]);
        assert_eq!(parse_wake_detail("not a wake detail", Some("T-1")), None);
    }

    #[test]
    fn parse_wake_covers_restart_background_tasks_multi_leg_ahead_and_comma_forge_names() {
        let raw = concat!(
            r#"T-801 "Order sync" ended its turn after your ask went in, with 1 background task still running (ask 01M80000000000000000000000: taken, merge_state needs_rebase → ahead, ahead api 1 → 2, column REVIEW, after a restart, merge: crown); "#,
            r#"T-802 "Webhooks" delivered (merge_state clean → ahead, ahead 2 → 3 over 2 repos, column REVIEW, pipeline failed #42: Test (ubuntu-latest, stable), after a restart, merge: person); "#,
            r#"T-803 "CI matrix" has news from the forge (pipeline failed #42: Test (ubuntu-latest, stable), pipeline failed #43: CI (ubuntu-latest, after a restart); "#,
            r#"T-804 "Clean worker" finished its turn (nothing new to merge, column IN PROGRESS, after a restart); "#,
            r#"T-806 "Train merged" delivered (merge_state needs_rebase, merged since); "#,
            r#"T-807 "Ask merged" ended its turn after your ask went in (ask 01M80000000000000000000000: taken, merge_state ahead, merged since)"#,
            " ∙ get_ticket key=T-801, T-802, T-803, T-804, T-806, T-807 for state and notes"
        );
        let events = parse_wake(raw, Some("T-1")).expect("all live modifier shapes parse");
        assert_eq!(events.len(), 6);
        assert_eq!(events[0].summary, "answered your ask");
        assert_eq!(
            events[0].qualifiers,
            vec![
                "delivered".to_string(),
                "1 background task running".to_string(),
                "after a restart".to_string(),
            ]
        );
        assert_eq!(events[1].summary, "delivered");
        assert_eq!(
            events[1].qualifiers,
            vec![
                "merge: person".to_string(),
                "pipeline failed #42: Test (ubuntu-latest, stable)".to_string(),
                "after a restart".to_string(),
            ]
        );
        assert_eq!(
            events[2].summary,
            "pipeline failed #42: Test (ubuntu-latest, stable), pipeline failed #43: CI (ubuntu-latest"
        );
        assert_eq!(events[2].qualifiers, vec!["after a restart".to_string()]);
        assert_eq!(events[3].summary, "finished its turn");
        assert_eq!(events[3].qualifiers, vec!["after a restart".to_string()]);
        assert_eq!(events[4].summary, "delivered and merged");
        assert!(events[4].qualifiers.is_empty(), "{:?}", events[4]);
        assert_eq!(events[5].summary, "answered your ask");
        assert_eq!(events[5].qualifiers, vec!["merged".to_string()]);

        // Unconfirmed ask with `0 background tasks still running` and `after a restart`.
        let unconfirmed = concat!(
            r#"T-805 "Worker" ended a turn after ask 01M80000000000000000000000 was sent, with 0 background tasks still running; receipt unconfirmed (merge_state ahead api 1, web 1, after a restart)"#,
            " ∙ get_ticket key=T-805 for state and notes"
        );
        let unconf_ev = parse_wake(unconfirmed, Some("T-1")).expect("unconfirmed + 0 tasks parses");
        assert_eq!(unconf_ev[0].summary, "ended turn after ask");
        assert_eq!(
            unconf_ev[0].qualifiers,
            vec![
                "receipt unconfirmed".to_string(),
                "delivered".to_string(),
                "0 background tasks running".to_string(),
                "after a restart".to_string(),
            ]
        );

        // Fail-closed controls: unknown bracket parts after `column …`, after a
        // forge edge, or inside `merge_state …` return `None` (verbatim fallback).
        for bad in [
            r#"T-14 "A" has news from the forge (column REVIEW, approved !1) ∙ get_ticket key=T-14 for state and notes"#,
            r#"T-14 "A" has news from the forge (pipeline failed #42: lint, approved !1) ∙ get_ticket key=T-14 for state and notes"#,
            r#"T-14 "A" delivered (merge_state open PR #42) ∙ get_ticket key=T-14 for state and notes"#,
        ] {
            assert_eq!(parse_wake(bad, Some("T-1")), None, "must fail closed: {bad}");
        }

        // An unescaped quote + `)` inside a worker title cannot bridge across two
        // `(...)` groups via `parse_simple_parens` (`depth < 0` rejected).
        let hostile_paren = concat!(
            r#"T-14 "Fix "x" delivered (column A) bug" finished its turn (nothing new to merge)"#,
            " ∙ get_ticket key=T-14 for state and notes"
        );
        let parsed = parse_wake(hostile_paren, Some("T-1")).expect("unique valid outer quote");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].summary, "finished its turn");
        assert_eq!(parsed[0].title.as_deref(), Some(r#"Fix "x" delivered (column A) bug"#));
    }

    /// T-2172: an assistant's message is one line that says how it ended.
    /// Its acts are paired by the message's own id, so two questions whose
    /// answers came back the other way round each read their own.
    #[test]
    fn an_assistants_message_line_says_how_it_ended() {
        let crown = ulid::Ulid(1);
        let step = |at_ms: u64, word: &str, msg: &str, why: &str| CrownAct {
            at_ms,
            ticket: crown,
            msg: (!msg.is_empty()).then(|| msg.to_string()),
            why: why.into(),
            ..act(word, "Claude")
        };
        let acts = vec![
            step(1_000, ASSISTANT_TOLD, "n1", ""),
            step(1_100, ASSISTANT_RECEIVED, "n1", ""),
            step(2_000, ASSISTANT_ASKED, "q1", ""),
            step(2_100, ASSISTANT_RECEIVED, "q1", ""),
            step(3_000, ASSISTANT_ASKED, "q2", ""),
            step(3_100, ASSISTANT_RECEIVED, "q2", ""),
            // Answered out of order: the later question first.
            step(57_000, ANSWERED_ASSISTANT, "q2", ""),
            step(722_000, ANSWERED_ASSISTANT, "q1", ""),
            step(800_000, ASSISTANT_ASKED, "q3", ""),
            step(800_100, ASSISTANT_RECEIVED, "q3", ""),
            step(900_000, ASSISTANT_ASKED, "q4", ""),
            step(900_100, ASSISTANT_RECEIVED, "q4", ""),
            step(900_200, ASSISTANT_CLOSED, "q4", UNANSWERED_A_DAY),
            step(910_000, ASSISTANT_ASKED, "q5", ""),
            step(910_100, ASSISTANT_CLOSED, "q5", "you turned Words to the crown off"),
            step(920_000, ASSISTANT_ASKED, "q6", ""),
            step(930_000, ASSISTANT_REFUSED, "", "the crown waits on your answer"),
            // From before messages had ids: the line as it always was.
            step(940_000, ASSISTANT_ASKED, "", ""),
        ];
        let board = crate::board::Board { crown: Some(crown), ..Default::default() };
        let now = 800_000 + 12 * 60_000;
        let tiers = crate::tier::MachineTiers::default();
        let book = crate::tier::Book::new(&tiers, &board);
        let lines = lines_of_at(&board, &book, &acts, crown, now, |_| None);
        let said: Vec<&str> = lines.iter().map(|l| l.alone.as_str()).collect();
        assert_eq!(
            said,
            [
                "Claude told the crown",
                "Claude asked the crown ∙ answered in 12 min",
                "Claude asked the crown ∙ answered in 54 s",
                "crown answered the assistant Claude",
                "crown answered the assistant Claude",
                "Claude asked the crown ∙ waiting 12 min",
                "Claude asked the crown ∙ closed unanswered after a day",
                "Claude asked the crown ∙ ended: you turned Words to the crown off",
                "Claude asked the crown ∙ not yet confirmed",
                "Claude's message was refused ∙ the crown waits on your answer",
                "Claude asked the crown",
            ]
        );
        // The step acts are no rows of their own.
        assert_eq!(lines.len(), 11);
        assert_eq!(span(59_999), "59 s");
        assert_eq!(span(3 * 3_600_000 + 5), "3 h");
        assert_eq!(span(2 * 86_400_000), "2 d");
        // An act written before the fields reads, and one without them
        // writes neither.
        let old: CrownAct = serde_json::from_str(
            r#"{"at_ms":1,"crown":"00000000000000000000000001","ticket":"00000000000000000000000001","act":"assistant_asked","detail":"Claude"}"#,
        )
        .unwrap();
        assert!(old.msg.is_none() && old.why.is_empty());
        let bare = serde_json::to_string(&old).unwrap();
        assert!(!bare.contains("msg") && !bare.contains("why"), "{bare}");
    }
}
