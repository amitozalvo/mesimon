//! `costs.json` (T-327): the tokens each ticket's agents have spent, read off
//! their transcripts as they grow.
//!
//! A ticket's account outlives its sessions: a record forgets a conversation
//! at `/clear` and goes when the ticket's agent is replaced, so the ledger
//! keeps every transcript a ticket's sessions ever pointed at (`learn`), with
//! how far it has been read, and the tokens by hour and model. The hour is
//! what lets the Usage dialog say the last 24 hours, 7 days and 30 days
//! without a time zone. Claude's subagent transcripts
//! (`<session>/subagents/agent-*.jsonl`) are found beside the session's own
//! and counted to the same ticket. What a ticket held before this file
//! existed is counted from the transcripts its live records still name.
//! Codex rotations keep one cursor per file and carry the thread's running
//! totals and context reading across the boundary.
//!
//! A Claude session whose mod reports its turns (T-581) is counted from
//! those reports instead: the engine's own sum of each turn's requests,
//! `turn.complete`'s `usage`. Its conversation is fenced at the first main
//! turn the mod reports, and from that moment the transcript tail still reads
//! it, into the ticket's `check` and never its hours, so the two counts stand
//! side by side (`Ledger::disagreements`, doctor's `costs` line) and neither
//! is added twice. The tail stays the count for the hook set's sessions,
//! Codex, agy, and whatever a conversation held before its fence.
//!
//! An agy transcript (T-1237) is one line per step, and a model step
//! carries its own request's counts: each is counted once, by its place and
//! time. The brain's subagent records link to sibling conversations, whose
//! model steps add to the ticket's cost.
//!
//! The reading runs on a worker (`scan`): a transcript is megabytes, and the
//! writer only folds the counts back in. The file follows the other state
//! files' contract: its own `schema_version`, a newer build's bytes left
//! untouched with writes barred, an unparseable file quarantined.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, Read, Seek, SeekFrom};
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use mesimon_core::command::Notice;
use mesimon_core::context::Fill;
use mesimon_core::cost::{
    agy_step, claude_compacted, claude_turn, codex_line, delta, CodexLine, TicketCost, Tokens, FAST,
};
use rustix::fs::{open, openat, Dir, Mode, OFlags};
use serde::{Deserialize, Serialize};

use crate::paths::Paths;

pub const COSTS_SCHEMA: u32 = 1;

/// The most a pass reads of one transcript; the rest waits for the next.
const READ_CAP: u64 = 32 << 20;
/// Message ids remembered per conversation: a message's lines are adjacent.
const RECENT: usize = 64;

/// Whose turn a session's mod reports, and when (T-581).
#[derive(Debug, Clone, Copy)]
pub struct ModTurn {
    pub subagent: bool,
    /// The session is a helper's (T-2033).
    pub helper: bool,
    pub at_ms: u64,
}

/// How far one transcript has been read.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Cursor {
    /// A Codex rollout, rather than a Claude transcript.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub codex: bool,
    /// An agy transcript (T-1237). A build before it reads the file as
    /// Claude's and finds nothing in it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agy: bool,
    /// An agy sibling discovered through its parent's subagent metadata.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    agy_subagent: bool,
    /// A helper's conversation, or one of its subagents' (T-2033): its tokens
    /// are the ticket's, the pull requests it names are not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    helper: bool,
    #[serde(default)]
    pub offset: u64,
    /// The last Claude message ids counted, or agy steps.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent: Vec<String>,
    /// Codex: the running totals last read, and the model the turns run on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub totals: Option<Tokens>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The next verified file of the same Codex thread, after this cursor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    codex_next: Option<String>,
    /// The preceding file's totals have been accounted for at this boundary.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    codex_joined: bool,
    /// Unix ms from which the session's mod counts this conversation's turns
    /// (T-581): a transcript line stamped at or after it is the check's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_mod_since: Option<u64>,
    /// `pr create` tool calls whose result the pass has not reached yet
    /// (T-739): the `opened here` fact is read off the result, which is
    /// the next line or the next pass.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_create: Vec<String>,
    /// `gh pr` / `glab mr` acts whose result the pass has not reached yet
    /// (T-859), as `<id> <entry>`: the `acted on here` fact is read off the
    /// result, which says whether the act went through.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_act: Vec<String>,
    /// Every `pr create` the transcript holds is in its ticket's `pr_urls`
    /// (T-810): read from its start by a build that looks for them, by the
    /// pass that learned it or by the backfill. A transcript the cursor had
    /// passed before T-739 looked is not, and the switch to pull requests
    /// reads it once (`backfill`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub backfilled: bool,
    /// What the transcript last said about its conversation's size (T-969):
    /// the last main-chain request's input, or a compaction after it.
    /// Never on a subagent's transcript. A build before it drops it, and
    /// the next line read writes it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<Fill>,
    /// `fill` stands for every line before `offset` (T-969, round 1): the
    /// cursor read them all with this build, or the lines it had passed
    /// before were searched once for their last reading (`last_reading`).
    /// A cursor from before T-969 says false and is searched on its next
    /// pass, idle or not, with no count moved.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fill_seen: bool,
}

/// The two counts of a ticket's mod-reported turns (T-581), in tokens: the
/// mod's, which are the ticket's, and the transcript tail's of the same
/// conversations past their fence, which are only compared.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    #[serde(default, rename = "mod", skip_serializing_if = "is_zero")]
    pub by_mod: u64,
    #[serde(default, rename = "tail", skip_serializing_if = "is_zero")]
    pub by_tail: u64,
}

impl Check {
    fn is_empty(&self) -> bool {
        *self == Check::default()
    }
}

/// What the tail last read of a ticket's Claude cache writes and speed: the
/// mod's count says neither, and both are a session's settings, not a turn's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writes_1h: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fast: bool,
}

impl Hint {
    fn is_empty(&self) -> bool {
        *self == Hint::default()
    }
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TicketLedger {
    /// Every transcript the ticket's agents held, by path.
    #[serde(default)]
    pub conversations: BTreeMap<String, Arc<Cursor>>,
    /// Tokens by unix hour, then model key.
    #[serde(default)]
    pub hours: BTreeMap<u64, BTreeMap<String, Tokens>>,
    #[serde(default, skip_serializing_if = "Check::is_empty")]
    pub check: Check,
    #[serde(default, skip_serializing_if = "Hint::is_empty")]
    pub hint: Hint,
    /// The PR URLs a `pr create` run by one of the ticket's sessions
    /// printed (T-739): the `opened here` fact, kept here because the
    /// transcript is read once and the cursor never goes back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pr_urls: Vec<String>,
    /// The PRs a `gh pr` / `glab mr` act run by one of the ticket's
    /// sessions was about (T-859), as `forge::pr_act` spells them: a URL,
    /// or a number on the repository the command named or on the ticket's
    /// own (`#42`, `o/r!7`). The `acted on here` fact, kept as `pr_urls`
    /// is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pr_acted: Vec<String>,
}

/// How many opened URLs a ticket keeps: the newest. The acted entries
/// share the cap.
const PR_URLS_CAP: usize = 32;

/// `entry` joins `list` once, the oldest dropped past the cap: the fold of
/// both the opened URLs and the acted entries (T-859).
fn keep_named(list: &mut Vec<String>, entry: String) -> bool {
    if list.iter().any(|u| mesimon_core::forge::same_url(u, &entry)) {
        return false;
    }
    if list.len() >= PR_URLS_CAP {
        list.remove(0);
    }
    list.push(entry);
    true
}

impl TicketLedger {
    /// Where the mod's count of `path` starts, if it does: its own fence, or
    /// for a subagent's transcript its session's (`<s>/subagents/…` is
    /// `<s>.jsonl`'s).
    fn fence(&self, path: &str) -> Option<u64> {
        let own = self.conversations.get(path).and_then(|c| c.by_mod_since);
        own.or_else(|| {
            let (stem, _) = path.split_once("/subagents/")?;
            self.conversations.get(&format!("{stem}.jsonl"))?.by_mod_since
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Ledger {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub tickets: BTreeMap<ulid::Ulid, Arc<TicketLedger>>,
}

/// One transcript to read on the worker.
#[derive(Debug, Clone)]
pub struct Job {
    pub ticket: ulid::Ulid,
    pub path: String,
    pub cursor: Arc<Cursor>,
}

/// What a read found: the cursor after it and the tokens it added, each
/// with its unix ms and model key.
#[derive(Debug, Clone, PartialEq)]
pub struct Done {
    pub ticket: ulid::Ulid,
    pub path: String,
    pub cursor: Cursor,
    pub added: Vec<(u64, String, Tokens)>,
    /// A continuation an older build counted from zero. Remove the opening
    /// report's overlap from the hour and model where it was first booked.
    codex_overlap: Option<(u64, String, Tokens)>,
    /// PR URLs the pass found in a `pr create`'s result (T-739).
    pub pr_urls: Vec<String>,
    /// The PRs the pass found an act was about (T-859).
    pub pr_acted: Vec<String>,
}

impl Cursor {
    /// A subagent's transcript or a thread's next file, not read yet: the
    /// helper's its parent is.
    fn child(&self) -> Self {
        Cursor { helper: self.helper, ..Cursor::fresh(self.reader()) }
    }

    /// Whose format the transcript is in, from the two kept bools.
    pub fn reader(&self) -> Reader {
        match (self.codex, self.agy) {
            (true, _) => Reader::Codex,
            (false, true) => Reader::Agy,
            (false, false) => Reader::Claude,
        }
    }

    /// A cursor at a transcript's start, with nothing left to backfill.
    fn fresh(reader: Reader) -> Self {
        Cursor {
            codex: reader == Reader::Codex,
            agy: reader == Reader::Agy,
            backfilled: true,
            fill_seen: true,
            ..Cursor::default()
        }
    }

    /// Whether a Claude message or an agy step is counted now: once, by
    /// its id among the last `RECENT`.
    fn counts(&mut self, id: String) -> bool {
        if self.recent.contains(&id) {
            return false;
        }
        self.recent.push(id);
        if self.recent.len() > RECENT {
            self.recent.remove(0);
        }
        true
    }
}

impl Ledger {
    /// A transcript a ticket's session points at. True when the ledger changes. A
    /// session that no longer reports through a mod (`by_mod` false: a wake
    /// on an older Claude Code) hands its conversation back to the tail.
    pub fn learn(&mut self, ticket: ulid::Ulid, path: &str, reader: Reader, by_mod: bool) -> bool {
        let row = self.tickets.entry(ticket).or_default();
        if row.conversations.get(path).is_some_and(|c| by_mod || c.by_mod_since.is_none()) {
            return false;
        }
        let conversations = &mut Arc::make_mut(row).conversations;
        if let Some(c) = conversations.get_mut(path) {
            Arc::make_mut(c).by_mod_since = None;
        } else {
            conversations.insert(path.to_owned(), Arc::new(Cursor::fresh(reader)));
        }
        true
    }

    /// `path` is a helper's conversation (T-2033). True when that is news.
    pub fn mark_helper(&mut self, ticket: ulid::Ulid, path: &str) -> bool {
        let Some(t) = self.tickets.get_mut(&ticket) else { return false };
        if t.conversations.get(path).is_none_or(|c| c.helper) {
            return false;
        }
        if let Some(c) = Arc::make_mut(t).conversations.get_mut(path) {
            Arc::make_mut(c).helper = true;
        }
        true
    }

    /// One turn a session's mod counted (T-581), `path` its conversation and
    /// `subagent` whether a subagent's loop ran it. The first main turn
    /// fences the conversation and is not added: it ended before the fence,
    /// so its lines are the tail's; a subagent's turn before that is the
    /// tail's too. After it every turn is the ticket's, with the cache writes
    /// and the speed the tail last read. True when the ledger moved.
    pub fn count_mod(
        &mut self,
        ticket: ulid::Ulid,
        path: &str,
        by: ModTurn,
        model: &str,
        tokens: Tokens,
    ) -> bool {
        let ModTurn { subagent, helper, at_ms } = by;
        // The entry stays inserted on every path, as before; only a write
        // unshares the ledger from a save in flight.
        let entry = self.tickets.entry(ticket).or_default();
        if entry.fence(path).is_none() {
            if subagent {
                return false;
            }
            let c = Arc::make_mut(entry).conversations.entry(path.to_string()).or_default();
            let c = Arc::make_mut(c);
            c.by_mod_since = Some(at_ms);
            c.helper |= helper;
            return true;
        }
        if tokens.is_empty() {
            return false;
        }
        let t = Arc::make_mut(entry);
        let mut tokens = tokens;
        if t.hint.writes_1h == Some(true) {
            tokens.write_1h += std::mem::take(&mut tokens.write_5m);
        }
        let model = if t.hint.fast && !model.ends_with(FAST) {
            format!("{model}{FAST}")
        } else {
            model.to_string()
        };
        t.check.by_mod += tokens.total();
        t.hours.entry(at_ms / 3_600_000).or_default().entry(model).or_default().add(&tokens);
        true
    }

    /// The tickets whose two counts differ by more than 2% (and 1,000
    /// tokens): the ticket, the mod's count and the transcript's. A turn in
    /// flight reads ahead on the transcript until its end is reported.
    pub fn disagreements(&self) -> Vec<(ulid::Ulid, u64, u64)> {
        self.tickets
            .iter()
            .filter(|(_, t)| {
                let (a, b) = (t.check.by_mod, t.check.by_tail);
                a.abs_diff(b) > 1_000 && a.abs_diff(b) * 50 > a.max(b)
            })
            .map(|(id, t)| (*id, t.check.by_mod, t.check.by_tail))
            .collect()
    }

    /// How many tickets the mod has counted.
    pub fn by_mod(&self) -> usize {
        self.tickets.values().filter(|t| t.check.by_mod > 0).count()
    }

    /// The transcripts of `tickets` never read whole for `pr create` (T-810,
    /// `Cursor::backfilled`), for the backfill's worker.
    pub fn backfill_jobs(&self, tickets: &HashSet<ulid::Ulid>) -> Vec<(ulid::Ulid, String)> {
        self.tickets
            .iter()
            .filter(|(id, _)| tickets.contains(id))
            .flat_map(|(id, t)| {
                t.conversations
                    .iter()
                    .filter(|(_, c)| !c.backfilled && !c.helper)
                    .map(|(p, _)| (*id, p.clone()))
            })
            .collect()
    }

    /// The backfill's answers folded in (T-810): each transcript read is
    /// marked, and each URL its ticket lacked is kept as the oldest of its
    /// `pr_urls` while there is room under the cap, never pushing a newer one
    /// out. No cursor moves and no count changes. The URLs it added, per
    /// ticket.
    pub fn apply_backfill(&mut self, found: Vec<Backfilled>) -> Vec<(ulid::Ulid, String)> {
        let mut added = Vec::new();
        for b in found {
            let Some(t) = self.tickets.get_mut(&b.ticket) else { continue };
            let t = Arc::make_mut(t);
            if let Some(c) = t.conversations.get_mut(&b.path) {
                Arc::make_mut(c).backfilled = true;
                // Known for a helper's since the read went out (T-2033).
                if c.helper {
                    continue;
                }
            }
            for url in b.urls {
                if t.pr_urls.len() >= PR_URLS_CAP
                    || t.pr_urls.iter().any(|u| mesimon_core::forge::same_url(u, &url))
                {
                    continue;
                }
                t.pr_urls.insert(0, url.clone());
                added.push((b.ticket, url));
            }
        }
        added
    }

    /// Every known transcript, for the worker to read what grew.
    #[cfg(test)]
    pub fn jobs(&self) -> Vec<Job> {
        self.jobs_for(|_| true)
    }

    /// Only the selected tickets enter the filesystem pass. Each job shares
    /// its immutable cursor with the ledger until the worker finds growth.
    pub fn jobs_for(&self, include: impl Fn(&ulid::Ulid) -> bool) -> Vec<Job> {
        self.tickets
            .iter()
            .filter(|(ticket, _)| include(ticket))
            .flat_map(|(ticket, t)| {
                t.conversations.iter().map(|(path, cursor)| Job {
                    ticket: *ticket,
                    path: path.clone(),
                    cursor: cursor.clone(),
                })
            })
            .collect()
    }

    /// `apply_named`'s first half, for the tests.
    #[cfg(test)]
    pub fn apply(&mut self, done: Vec<Done>) -> bool {
        self.apply_named(done).0
    }

    /// Fold a pass back in. True when anything moved. A line past its
    /// conversation's fence goes to the check, never the hours; the fence is
    /// the ledger's, which a mod's report may have set while the pass ran.
    /// With it, the tickets whose named pull requests grew (T-895): a
    /// `pr create` result or an act the pass read, which the forge is asked
    /// about at once.
    pub fn apply_named(&mut self, done: Vec<Done>) -> (bool, Vec<ulid::Ulid>) {
        let mut moved = false;
        let mut named: Vec<ulid::Ulid> = Vec::new();
        for d in done {
            let t = Arc::make_mut(self.tickets.entry(d.ticket).or_default());
            let mut cursor = d.cursor;
            cursor.by_mod_since = t.conversations.get(&d.path).and_then(|c| c.by_mod_since);
            // A backfill that landed while this pass was out stands (T-810).
            cursor.backfilled |= t.conversations.get(&d.path).is_some_and(|c| c.backfilled);
            cursor.helper |= t.conversations.get(&d.path).is_some_and(|c| c.helper);
            // The pass may have read it before it was known for a helper's
            // (T-2033): what it names is still not the ticket's.
            let (pr_urls, pr_acted) =
                if cursor.helper { Default::default() } else { (d.pr_urls, d.pr_acted) };
            let fence = t.fence(&d.path);
            let reader = cursor.reader();
            if t.conversations.get(&d.path).map(Arc::as_ref) != Some(&cursor) {
                t.conversations.insert(d.path, Arc::new(cursor));
                moved = true;
            }
            // Every one kept, so `|` and never `||`.
            let grew = pr_urls.into_iter().fold(false, |g, u| keep_named(&mut t.pr_urls, u) | g)
                | pr_acted.into_iter().fold(false, |g, e| keep_named(&mut t.pr_acted, e) | g);
            if grew {
                moved = true;
                if !named.contains(&d.ticket) {
                    named.push(d.ticket);
                }
            }
            if let Some((at_ms, model, overlap)) = d.codex_overlap {
                if let Some(tokens) =
                    t.hours.get_mut(&(at_ms / 3_600_000)).and_then(|h| h.get_mut(&model))
                {
                    tokens.input = tokens.input.saturating_sub(overlap.input);
                    tokens.output = tokens.output.saturating_sub(overlap.output);
                    tokens.read = tokens.read.saturating_sub(overlap.read);
                    moved = true;
                }
            }
            for (at_ms, model, tokens) in d.added {
                if tokens.is_empty() {
                    continue;
                }
                if reader == Reader::Claude {
                    if tokens.write_1h > 0 {
                        t.hint.writes_1h = Some(true);
                    } else if tokens.write_5m > 0 {
                        t.hint.writes_1h = Some(false);
                    }
                    t.hint.fast = model.ends_with(FAST);
                }
                if fence.is_some_and(|since| at_ms >= since) {
                    t.check.by_tail += tokens.total();
                } else {
                    t.hours
                        .entry(at_ms / 3_600_000)
                        .or_default()
                        .entry(model)
                        .or_default()
                        .add(&tokens);
                }
                moved = true;
            }
        }
        (moved, named)
    }

    /// The PR URLs a ticket's sessions opened (T-739).
    pub fn opened_urls(&self, ticket: ulid::Ulid) -> Vec<String> {
        self.tickets.get(&ticket).map(|t| t.pr_urls.clone()).unwrap_or_default()
    }

    /// The PRs a ticket's sessions acted on (T-859), as `forge::pr_act`
    /// spells them; `forge::acted_url` makes each an address.
    pub fn acted_entries(&self, ticket: ulid::Ulid) -> Vec<String> {
        self.tickets.get(&ticket).map(|t| t.pr_acted.clone()).unwrap_or_default()
    }

    /// Whether a ticket's sessions opened or acted on a PR a forge read
    /// still owes (T-750, T-797, T-859): a URL or an acted entry the ledger
    /// keeps, or one in a transcript's tail the pass has not reached, that
    /// `owed` says no read has held yet, `live` naming the transcripts its
    /// sessions point at now (a new one the ledger has not learned is read
    /// whole). `None` when a tail could not be read: the gate reads that as
    /// unknown, never as none opened.
    pub fn opened_unread(
        &self,
        ticket: ulid::Ulid,
        live: &[String],
        owed: impl Fn(&str) -> bool,
        acted: bool,
    ) -> Option<bool> {
        if self.opened_owed(ticket, &owed, acted) {
            return Some(true);
        }
        urls_in_tails(&self.tails(ticket, live), acted).map(|urls| urls.iter().any(|u| owed(u)))
    }

    /// `opened_unread`'s ledger half alone (T-838): a URL the pass has
    /// kept that `owed` says no read has held yet, with no transcript read.
    /// The snapshot road's, where a tail its pass has not reached is a held
    /// line one pass late and not a file read per snapshot.
    ///
    /// `acted` says whether the ticket's acts on a PR count (T-1779): the
    /// crown's are on workers' PRs, so its `opened_unread` leaves them out.
    pub fn opened_owed(
        &self,
        ticket: ulid::Ulid,
        owed: impl Fn(&str) -> bool,
        acted: bool,
    ) -> bool {
        self.tickets.get(&ticket).is_some_and(|t| {
            let acts: &[String] = if acted { &t.pr_acted } else { &[] };
            t.pr_urls.iter().chain(acts).any(|u| owed(u))
        })
    }

    /// A ticket's transcripts with how far the pass read each, `live` as
    /// `opened_unread` takes it: what a worker looks past for a `pr create`
    /// the ledger has not reached yet (T-761).
    pub fn tails(&self, ticket: ulid::Ulid, live: &[String]) -> Vec<(String, Arc<Cursor>)> {
        let mut out: Vec<(String, Arc<Cursor>)> = self
            .tickets
            .get(&ticket)
            .map(|t| {
                t.conversations
                    .iter()
                    .filter(|(_, c)| !c.agy_subagent && !c.helper)
                    .map(|(p, c)| (p.clone(), c.clone()))
                    .collect()
            })
            .unwrap_or_default();
        for path in live {
            if !out.iter().any(|(p, _)| p == path) {
                out.push((path.clone(), Arc::default()));
            }
        }
        out
    }

    /// Drop the tickets the board no longer has. True when any went.
    pub fn keep(&mut self, live: &HashSet<ulid::Ulid>) -> bool {
        let before = self.tickets.len();
        self.tickets.retain(|id, _| live.contains(id));
        self.tickets.len() != before
    }

    /// What the transcript at `path` last said about its conversation's
    /// size (T-969), as the last pass read it.
    pub fn fill(&self, ticket: ulid::Ulid, path: &str) -> Option<&Fill> {
        self.rollout_tail(ticket, path)?.1.fill.as_ref()
    }

    /// The latest accounted segment, for native previews whose caches key on path.
    pub(crate) fn current_rollout<'a>(&'a self, ticket: ulid::Ulid, path: &'a str) -> &'a str {
        self.rollout_tail(ticket, path).map_or(path, |(tail, _)| tail)
    }

    fn rollout_tail(&self, ticket: ulid::Ulid, path: &str) -> Option<(&str, &Cursor)> {
        let conversations = &self.tickets.get(&ticket)?.conversations;
        let (mut path, mut cursor) = conversations.get_key_value(path)?;
        for _ in 1..conversations.len() {
            let Some(next) = cursor.codex_next.as_ref() else { break };
            let Some(found) = conversations.get(next) else { break };
            (path, cursor) = (next, found);
        }
        Some((path.as_str(), cursor))
    }

    /// One immutable read of the ticket, using the snapshot's rate cache keys.
    pub(crate) fn history(
        &self,
        ticket: ulid::Ulid,
        now_ms: u64,
    ) -> (Option<TicketCost>, Vec<mesimon_core::cost::CostHour>) {
        use mesimon_core::cost::CostHour;
        let Some(t) = self.tickets.get(&ticket) else { return (None, Vec::new()) };
        let mut prices = HashMap::new();
        let mut total = TicketCost { ticket, ..Default::default() };
        let mut hours = Vec::with_capacity(t.hours.len());
        for (&hour, models) in &t.hours {
            let bucket = hour_subtotal(&mut prices, hour, models, now_ms);
            add_hour(&mut total, &bucket);
            if bucket.tokens > 0 {
                hours.push(CostHour {
                    hour,
                    usd: bucket.usd,
                    tokens: bucket.tokens,
                    unpriced: bucket.unpriced,
                });
            }
        }
        (Some(total), hours)
    }

    /// What each of `tickets` cost in each of `spans` (T-1894): both ends
    /// bound the read, so an hour past a span's end (the clock set back
    /// over a later record) is never in it. Each span adds the hours' own
    /// subtotals in hour order, as the cost chart adds its buckets, so a
    /// day and that day's bar agree to the cent. A ticket the ledger does
    /// not know, or with nothing counted in any span, has no row.
    pub(crate) fn windows(
        &self,
        tickets: &[ulid::Ulid],
        spans: &[mesimon_core::cost::HourSpan],
        now_ms: u64,
    ) -> Vec<mesimon_core::cost::TicketWindows> {
        use mesimon_core::cost::{TicketWindows, WindowCost};
        let (Some(first), Some(end)) =
            (spans.iter().map(|s| s.from).min(), spans.iter().map(|s| s.to).max())
        else {
            return Vec::new();
        };
        if end <= first {
            return Vec::new();
        }
        let mut prices = HashMap::new();
        let mut seen = HashSet::new();
        let mut rows = Vec::new();
        for ticket in tickets {
            if !seen.insert(*ticket) {
                continue;
            }
            let Some(t) = self.tickets.get(ticket) else { continue };
            let mut sums = vec![WindowCost::default(); spans.len()];
            for (&hour, models) in t.hours.range(first..end) {
                let bucket = hour_subtotal(&mut prices, hour, models, now_ms);
                for (sum, span) in sums.iter_mut().zip(spans) {
                    if span.contains(hour) {
                        sum.usd += bucket.usd;
                        sum.tokens += bucket.tokens;
                        sum.unpriced += bucket.unpriced;
                    }
                }
            }
            if sums.iter().any(|c| c.tokens > 0) {
                rows.push(TicketWindows { ticket: *ticket, windows: sums });
            }
        }
        rows
    }

    /// One ticket's account as of `now_ms` (T-969): the snapshot's figure
    /// and its tokens by kind, or `None` with nothing counted.
    pub fn account(&self, ticket: ulid::Ulid, now_ms: u64) -> Option<(TicketCost, Tokens)> {
        let t = self.tickets.get(&ticket)?;
        let mut c = TicketCost { ticket, ..TicketCost::default() };
        let mut kinds = Tokens::default();
        let mut prices = HashMap::new();
        for (&hour, models) in &t.hours {
            add_hour(&mut c, &hour_subtotal(&mut prices, hour, models, now_ms));
            models.values().for_each(|tokens| kinds.add(tokens));
        }
        (c.tokens > 0).then_some((c, kinds))
    }

    /// Each ticket's account as of `now_ms`, for the snapshot. A model's
    /// price is looked up once per view (T-688): every snapshot folds every
    /// (ticket, hour, model) bucket, and the lookup is a scan. A Gemini
    /// model's rates moved on a date (T-1237), so the lookup is by the model
    /// and which side of that date the hour is.
    pub fn view(&self, now_ms: u64) -> impl Iterator<Item = TicketCost> + '_ {
        let mut prices: Prices = HashMap::new();
        self.tickets.iter().filter_map(move |(ticket, t)| {
            let mut c = TicketCost { ticket: *ticket, ..TicketCost::default() };
            for (&hour, models) in &t.hours {
                add_hour(&mut c, &hour_subtotal(&mut prices, hour, models, now_ms));
            }
            (c.tokens > 0).then_some(c)
        })
    }
}

/// Claude's subagent transcripts for a session transcript: `<session>.jsonl`
/// keeps them in `<session>/subagents/`.
fn subagents(path: &str) -> Vec<String> {
    if path.contains("/subagents/") {
        return Vec::new();
    }
    let Some(stem) = path.strip_suffix(".jsonl") else { return Vec::new() };
    let Ok(dir) = std::fs::read_dir(Path::new(stem).join("subagents")) else {
        return Vec::new();
    };
    let mut out: Vec<String> = dir
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .map(|p| p.display().to_string())
        .collect();
    out.sort();
    out
}

/// Read what grew in every transcript, and the subagent transcripts beside
/// them. Runs on a worker; `now_ms` dates a line that carries no stamp.
pub fn scan(jobs: Vec<Job>, now_ms: u64) -> Vec<Done> {
    let known: HashSet<String> = jobs.iter().map(|j| j.path.clone()).collect();
    let mut all = jobs;
    let found: Vec<Job> = all
        .iter()
        .filter(|j| j.cursor.reader() == Reader::Claude)
        .flat_map(|j| {
            subagents(&j.path).into_iter().map(|path| Job {
                ticket: j.ticket,
                path,
                cursor: Arc::new(j.cursor.child()),
            })
        })
        .filter(|j| !known.contains(&j.path))
        .collect();
    all.extend(found);
    let mut codex = BTreeMap::new();
    let mut agy = Vec::new();
    let mut done = Vec::new();
    for job in all {
        match job.cursor.reader() {
            Reader::Codex => {
                codex.insert((job.ticket, job.path), job.cursor);
            }
            Reader::Agy => agy.push(job),
            Reader::Claude => done.extend(read(job, now_ms)),
        }
    }
    scan_agy(agy, now_ms, &mut done);
    let mut scanned = HashMap::new();
    while let Some(((ticket, path), cursor)) = codex.pop_first() {
        let jobs = crate::agents::codex::discovery::rollout_chain(Path::new(&path))
            .into_iter()
            .map(|segment| {
                let segment = segment.to_string_lossy().into_owned();
                let cursor = if segment == path {
                    cursor.clone()
                } else {
                    codex
                        .remove(&(ticket, segment.clone()))
                        .unwrap_or_else(|| Arc::new(cursor.child()))
                };
                Job { ticket, path: segment, cursor }
            })
            .collect();
        scan_codex(jobs, now_ms, scanned.entry(ticket).or_default(), &mut done);
    }
    done
}

const AGY_GENERATED: &str = ".system_generated";
const AGY_TRANSCRIPT: &str = "transcript_full.jsonl";
const AGY_LOG: &str = ".system_generated/logs/transcript_full.jsonl";
const AGY_OPEN: OFlags =
    OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC).union(OFlags::NONBLOCK);

fn agy_id(name: &str) -> Option<uuid::Uuid> {
    // Use agy's canonical spelling so aliases cannot count twice on a
    // case-insensitive filesystem. The same check makes this a basename.
    let id = uuid::Uuid::parse_str(name).ok()?;
    (id.hyphenated().to_string() == name).then_some(id)
}

fn agy_owner(path: &Path, root: &Path, resolved: &Path) -> Option<uuid::Uuid> {
    let mut parts = path.strip_prefix(root).or_else(|_| path.strip_prefix(resolved)).ok()?.iter();
    let id = agy_id(parts.next()?.to_str()?)?;
    (parts.as_path() == Path::new(AGY_LOG)).then_some(id)
}

fn agy_dir(dir: impl AsFd, name: &str) -> Option<OwnedFd> {
    openat(dir, name, AGY_OPEN | OFlags::DIRECTORY, Mode::empty()).ok()
}

fn agy_file(dir: impl AsFd, name: &str) -> Option<(File, u64)> {
    let file = File::from(openat(dir, name, AGY_OPEN, Mode::empty()).ok()?);
    let meta = file.metadata().ok()?;
    meta.is_file().then_some((file, meta.len()))
}

#[derive(Deserialize)]
struct AgySubagent {
    #[serde(rename = "conversationId")]
    conversation_id: String,
}

fn agy_subagent_record(dir: &OwnedFd, name: &str, id: &str) -> Option<()> {
    let mut bytes = Vec::new();
    const CAP: u64 = 64 * 1024;
    let (file, _) = agy_file(dir, name)?;
    file.take(CAP + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > CAP {
        return None;
    }
    let record: AgySubagent = serde_json::from_slice(&bytes).ok()?;
    (record.conversation_id == id).then_some(())
}

/// agy records each spawn in the parent's `subagents/<uuid>.json`, including
/// when the cost cursor has already passed the tool result. List only those
/// directories, and give every discovered sibling its own transcript cursor.
fn scan_agy(mut jobs: Vec<Job>, now_ms: u64, done: &mut Vec<Done>) {
    if jobs.is_empty() {
        return;
    }
    let root = crate::agents::agy::home().join("brain");
    let brain = root.canonicalize().ok().and_then(|resolved| {
        let dir = open(&resolved, AGY_OPEN | OFlags::DIRECTORY, Mode::empty()).ok()?;
        Some((resolved, dir))
    });
    let owner = |job: &Job| {
        let (resolved, _) = brain.as_ref()?;
        agy_owner(Path::new(&job.path), &root, resolved)
    };
    let mut seen: HashSet<_> = jobs.iter().filter_map(|j| Some((j.ticket, owner(j)?))).collect();
    while let Some(job) = jobs.pop() {
        let generated = owner(&job).and_then(|id| {
            let (_, dir) = brain.as_ref()?;
            agy_dir(agy_dir(dir, &id.hyphenated().to_string())?, AGY_GENERATED)
        });
        let (ticket, helper) = (job.ticket, job.cursor.helper);
        if !job.cursor.agy_subagent {
            done.extend(read(job, now_ms));
        } else if let Some(dir) = &generated {
            done.extend(read_agy_subagent(&job, dir, now_ms));
        }
        let Some(roster) = generated.and_then(|dir| agy_dir(dir, "subagents")) else { continue };
        let Ok(entries) = Dir::read_from(&roster) else { continue };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().to_str() else { continue };
            let Some(id) = name.strip_suffix(".json") else { continue };
            let Some(uuid) = agy_id(id) else { continue };
            if seen.contains(&(ticket, uuid)) || agy_subagent_record(&roster, name, id).is_none() {
                continue;
            }
            seen.insert((ticket, uuid));
            let path = root.join(id).join(AGY_LOG);
            let cursor = Cursor { agy_subagent: true, helper, ..Cursor::fresh(Reader::Agy) };
            jobs.push(Job {
                ticket,
                path: path.to_string_lossy().into_owned(),
                cursor: Arc::new(cursor),
            });
        }
    }
}

fn read_agy_subagent(job: &Job, generated: &OwnedFd, now_ms: u64) -> Option<Done> {
    let (file, len) = agy_file(agy_dir(generated, "logs")?, AGY_TRANSCRIPT)?;
    read_at_with(job, now_ms, len, None, || Ok(file)).ok()?.0
}

fn scan_codex(
    jobs: Vec<Job>,
    now_ms: u64,
    scanned: &mut HashMap<String, (Arc<Cursor>, bool)>,
    done: &mut Vec<Done>,
) {
    let mut previous: Option<(Arc<Cursor>, Done, bool)> = None;
    for mut job in jobs {
        let prior = previous.as_ref().map(|(_, d, _)| &d.cursor);
        let (len, was_incomplete) = if let Some((cursor, reached_end)) = scanned.get(&job.path) {
            // Join a newly discovered boundary without reading any bytes twice.
            job.cursor = cursor.clone();
            (cursor.offset, !reached_end)
        } else {
            let Ok(meta) = std::fs::metadata(&job.path) else { break };
            (meta.len(), false)
        };
        let Ok((reading, reached_end)) = read_at(&job, now_ms, len, prior) else { break };
        let reached_end = reached_end && !was_incomplete;
        let mut result = reading.unwrap_or_else(|| job.done(Cursor::clone(&job.cursor)));

        if let Some((old, mut preceding, reached_end)) = previous.take() {
            if !job.cursor.codex_joined && job.cursor.totals.is_some() {
                result.codex_overlap = preceding
                    .cursor
                    .totals
                    .and_then(|totals| codex_overlap(&job.path, job.cursor.offset, &totals));
            }
            result.cursor.codex_joined = true;
            preceding.cursor.codex_next = Some(job.path);
            push_codex(done, scanned, old, preceding, reached_end);
        }

        // A trailing fragment leaves the cursor behind EOF. Once we have read
        // all the available bytes, it cannot hide another complete record.
        previous = Some((job.cursor, result, reached_end));
        if !reached_end {
            break;
        }
    }
    if let Some((old, result, reached_end)) = previous {
        push_codex(done, scanned, old, result, reached_end);
    }
}

fn push_codex(
    done: &mut Vec<Done>,
    scanned: &mut HashMap<String, (Arc<Cursor>, bool)>,
    old: Arc<Cursor>,
    result: Done,
    reached_end: bool,
) {
    let path = result.path.clone();
    let cursor = if result.cursor != *old || result.codex_overlap.is_some() {
        let cursor = Arc::new(result.cursor.clone());
        done.push(result);
        cursor
    } else {
        old
    };
    scanned.insert(path, (cursor, reached_end));
}

fn codex_overlap(path: &str, offset: u64, baseline: &Tokens) -> Option<(u64, String, Tokens)> {
    let file = std::fs::File::open(path).ok()?;
    let mut model = "codex".to_string();
    for line in std::io::BufReader::new(file.take(offset.min(READ_CAP))).lines() {
        match codex_line(&line.ok()?) {
            Some(CodexLine::Model(m)) => model = m,
            Some(CodexLine::Totals { at_ms, tokens, .. }) => {
                let overlap = delta(&delta(baseline, &tokens), &tokens);
                // An undated legacy report's original scan hour is unknown.
                return (at_ms != 0 && !overlap.is_empty()).then_some((at_ms, model, overlap));
            }
            _ => {}
        }
    }
    None
}

impl Job {
    fn done(&self, cursor: Cursor) -> Done {
        Done {
            ticket: self.ticket,
            path: self.path.clone(),
            cursor,
            added: Vec::new(),
            codex_overlap: None,
            pr_urls: Vec::new(),
            pr_acted: Vec::new(),
        }
    }
}

/// One transcript from its cursor to the last whole line, or `None` when it
/// has not grown. A file shorter than the cursor was rewritten: it is read
/// again from the start.
fn read(job: Job, now_ms: u64) -> Option<Done> {
    let len = std::fs::metadata(&job.path).ok()?.len();
    read_at(&job, now_ms, len, None).ok()?.0
}

fn read_at(
    job: &Job,
    now_ms: u64,
    len: u64,
    prior: Option<&Cursor>,
) -> std::io::Result<(Option<Done>, bool)> {
    read_at_with(job, now_ms, len, prior, || File::open(&job.path))
}

fn read_at_with(
    job: &Job,
    now_ms: u64,
    len: u64,
    prior: Option<&Cursor>,
    open_file: impl FnOnce() -> std::io::Result<File>,
) -> std::io::Result<(Option<Done>, bool)> {
    let cursor = &job.cursor;
    let new = cursor.offset == 0 && cursor.recent.is_empty() && cursor.totals.is_none();
    // A subagent's transcript is no reading of its session's context.
    let own = !cursor.agy_subagent && !job.path.contains("/subagents/");
    // A cursor that passed its lines before the reading was kept (T-969,
    // round 1) has them searched once, here, before what grew is read: an
    // idle session's transcript at its end gets its reading too.
    let searched = !cursor.fill_seen && len >= cursor.offset;
    let joining = prior.is_some() && !cursor.codex_joined;
    if len == cursor.offset && !new && !searched && !joining {
        return Ok((None, true));
    }
    let mut cursor = Cursor::clone(cursor);
    if searched {
        cursor.fill_seen = true;
        if own && cursor.offset > 0 {
            cursor.fill = last_reading(&job.path, cursor.offset, &cursor);
        }
    }
    if len < cursor.offset {
        cursor = Cursor {
            agy_subagent: cursor.agy_subagent,
            helper: cursor.helper,
            ..Cursor::fresh(cursor.reader())
        };
    }
    if let Some(prior) = prior.filter(|_| cursor.offset == 0) {
        cursor.totals = prior.totals;
        cursor.model.clone_from(&prior.model);
        cursor.fill.clone_from(&prior.fill);
        cursor.pending_create.clone_from(&prior.pending_create);
        cursor.pending_act.clone_from(&prior.pending_act);
    } else if let Some(prior) = prior.filter(|_| joining && cursor.totals.is_none()) {
        // An older daemon can have passed the header before the first usage report.
        cursor.totals = prior.totals;
        cursor.model = cursor.model.or_else(|| prior.model.clone());
        cursor.fill = cursor.fill.or_else(|| prior.fill.clone());
    }
    let mut file = open_file()?;
    file.seek(SeekFrom::Start(cursor.offset))?;
    let mut buf = Vec::new();
    let remaining = len - cursor.offset;
    file.take(READ_CAP.min(remaining)).read_to_end(&mut buf)?;
    let reached_end = buf.len() as u64 == remaining;
    let Some(end) = buf.iter().rposition(|b| *b == b'\n') else {
        // Nothing whole yet; a new transcript is still worth recording, and
        // so is a reading the search found.
        return Ok(((new || searched || joining).then(|| job.done(cursor)), reached_end));
    };
    let text = String::from_utf8_lossy(&buf[..end]);
    let mut added = Vec::new();
    let mut pr_urls = Vec::new();
    let mut pr_acted = Vec::new();
    for line in text.lines() {
        if !cursor.agy_subagent && !cursor.helper {
            let named = named_on(line, &mut cursor.pending_create, &mut cursor.pending_act);
            pr_urls.extend(named.opened);
            pr_acted.extend(named.acted);
        }
        match cursor.reader() {
            Reader::Codex => match codex_line(line) {
                Some(CodexLine::Model(m)) => cursor.model = Some(m),
                Some(CodexLine::Totals { at_ms, tokens, last_input, window }) => {
                    let grew = delta(&cursor.totals.unwrap_or_default(), &tokens);
                    cursor.totals = Some(tokens);
                    let model = cursor.model.clone().unwrap_or_else(|| "codex".into());
                    if let Some(f) = codex_reading(&model, last_input, window) {
                        cursor.fill = Some(f);
                    }
                    added.push((stamp(at_ms, now_ms), model, grew));
                }
                Some(CodexLine::Compacted) => compacted(&mut cursor.fill),
                None => {}
            },
            Reader::Agy => {
                let Some(step) = agy_step(line) else { continue };
                if let Some(f) = agy_reading(&step).filter(|_| own) {
                    cursor.fill = Some(f);
                }
                if cursor.counts(step.id) {
                    added.push((stamp(step.at_ms, now_ms), step.model, step.tokens));
                }
            }
            Reader::Claude if own && claude_compacted(line) => compacted(&mut cursor.fill),
            Reader::Claude => {
                let Some(turn) = claude_turn(line) else { continue };
                if let Some(f) = claude_reading(&turn).filter(|_| own) {
                    cursor.fill = Some(f);
                }
                if cursor.counts(turn.id) {
                    added.push((stamp(turn.at_ms, now_ms), turn.model, turn.tokens));
                }
            }
        }
    }
    cursor.offset += end as u64 + 1;
    Ok((Some(Done { added, pr_urls, pr_acted, ..job.done(cursor) }), reached_end))
}

/// How far back `last_reading` searches a transcript it had passed: the
/// last reply is near its end, and a reply further back than this many
/// bytes of tool output leaves the reading to the next one.
const FILL_TAIL: u64 = 8 << 20;

/// A Claude reply's reading (T-969): its input is the whole prompt the
/// model read. A subagent's message in the session's transcript is none,
/// and neither is an auto-compaction's own request, written with no usage.
fn claude_reading(turn: &mesimon_core::cost::Turn) -> Option<Fill> {
    let t = &turn.tokens;
    let input = t.input + t.read + t.write_5m + t.write_1h;
    (!turn.sidechain && input > 0).then(|| Fill {
        tokens: input,
        model: turn.model.clone(),
        window: None,
        compacted: false,
    })
}

/// A Codex request's reading (T-969), with the window its own line names
/// and no other (round 1): a model the thread moved to may name none, and
/// the last one's would be another model's. The `token_count` after a
/// compaction reads no input and is none.
fn codex_reading(model: &str, last_input: u64, window: Option<u64>) -> Option<Fill> {
    (last_input > 0).then(|| Fill {
        tokens: last_input,
        model: model.to_string(),
        window,
        compacted: false,
    })
}

/// An agy step's reading (T-1237): its uncached and cached input are the
/// prompt the model read. The window is the title feed's, never the file's.
fn agy_reading(step: &mesimon_core::cost::AgyStep) -> Option<Fill> {
    let input = step.tokens.input + step.tokens.read;
    (input > 0).then(|| Fill {
        tokens: input,
        model: step.model.clone(),
        window: None,
        compacted: false,
    })
}

/// A compaction came after the last reading (T-969).
fn compacted(fill: &mut Option<Fill>) {
    fill.get_or_insert_with(Fill::default).compacted = true;
}

/// The reading `path`'s lines before `end` leave (T-969, round 1), for a
/// cursor that passed them before readings were kept: the last
/// `FILL_TAIL` bytes, whole lines only, by the same rules as a pass, and
/// nothing counted. The cursor's model is the Codex model it last read,
/// which a `turn_context` in the searched lines replaces.
fn last_reading(path: &str, end: u64, cursor: &Cursor) -> Option<Fill> {
    let text = crate::tail::window_text(Path::new(path), end, FILL_TAIL)?;
    let mut model = cursor.model.clone().unwrap_or_else(|| "codex".into());
    let mut fill = None;
    let reader = cursor.reader();
    for line in text.lines() {
        match reader {
            Reader::Agy => {
                if let Some(f) = agy_step(line).as_ref().and_then(agy_reading) {
                    fill = Some(f);
                }
            }
            Reader::Codex => match codex_line(line) {
                Some(CodexLine::Model(m)) => model = m,
                Some(CodexLine::Totals { last_input, window, .. }) => {
                    if let Some(f) = codex_reading(&model, last_input, window) {
                        fill = Some(f);
                    }
                }
                Some(CodexLine::Compacted) => compacted(&mut fill),
                None => {}
            },
            Reader::Claude if claude_compacted(line) => compacted(&mut fill),
            Reader::Claude => {
                if let Some(f) = claude_turn(line).as_ref().and_then(claude_reading) {
                    fill = Some(f);
                }
            }
        }
    }
    fill
}

/// The `opened here` fact (T-739) and the `acted on here` fact (T-859) on
/// one line: a `pr create` the agent ran and the URL its result printed, or
/// a `gh pr` / `glab mr` act and the PR it was about. Parsed only where
/// one can be there, so a line costs one parse, not two.
fn named_on(
    line: &str,
    pending: &mut Vec<String>,
    pending_act: &mut Vec<String>,
) -> mesimon_core::forge::Named {
    if line.contains("gh pr")
        || line.contains("glab mr")
        || line.contains("pr create")
        || line.contains("mr create")
        || pending.iter().any(|id| line.contains(id.as_str()))
        || pending_act.iter().any(|p| line.contains(mesimon_core::forge::act_id(p)))
    {
        return mesimon_core::forge::pr_line(line, pending, pending_act);
    }
    mesimon_core::forge::Named::default()
}

/// `named_on`'s opened half alone, where only the `pr create` is looked for.
fn opened_on(line: &str, pending: &mut Vec<String>) -> Vec<String> {
    named_on(line, pending, &mut Vec::new()).opened
}

/// One transcript the backfill read (T-810): the PR URLs its `pr create`
/// results printed.
#[derive(Debug, Clone, PartialEq)]
pub struct Backfilled {
    pub ticket: ulid::Ulid,
    pub path: String,
    pub urls: Vec<String>,
}

/// The backfill (T-810), on a worker: each transcript from its start, line
/// by line and one at a time, for the `pr create` URLs a cursor that passed
/// it before T-739 never looked for. Nothing is held whole, so a transcript
/// of any size is only a longer read. One that cannot be opened has none
/// to give, and is marked read all the same.
pub fn backfill(jobs: Vec<(ulid::Ulid, String)>) -> Vec<Backfilled> {
    jobs.into_iter()
        .map(|(ticket, path)| {
            let mut urls = Vec::new();
            if let Ok(file) = std::fs::File::open(&path) {
                let mut reader = std::io::BufReader::new(file);
                let mut pending = Vec::new();
                let mut buf = Vec::new();
                loop {
                    buf.clear();
                    match reader.read_until(b'\n', &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let line = String::from_utf8_lossy(&buf);
                            urls.extend(opened_on(line.trim_end(), &mut pending));
                        }
                    }
                }
            }
            Backfilled { ticket, path, urls }
        })
        .collect()
}

/// Whether a tail past the ledger's cursor holds a `pr create`'s result,
/// its subagents' transcripts included (read whole where the ledger has
/// none). `None` when a tail could not be read: unknown, never none.
pub fn opened_in_tails(tails: &[(String, Arc<Cursor>)]) -> Option<bool> {
    urls_in_tails(tails, true).map(|urls| !urls.is_empty())
}

/// The PR URLs `pr create` results printed in the tails past the ledger's
/// cursors (`opened_in_tails`), every tail read. `None` when one could not
/// be read.
pub(crate) fn urls_in_tails(tails: &[(String, Arc<Cursor>)], acted: bool) -> Option<Vec<String>> {
    let mut all: Vec<(String, Arc<Cursor>)> = tails.to_vec();
    for (path, _) in tails {
        for sub in subagents(path) {
            if !all.iter().any(|(p, _)| *p == sub) {
                all.push((sub, Arc::default()));
            }
        }
    }
    let mut unread = false;
    let mut urls = Vec::new();
    for (path, cursor) in &all {
        match opened_in_tail(path, cursor, acted) {
            Ok(mut found) => urls.append(&mut found),
            Err(()) => unread = true,
        }
    }
    (!unread).then_some(urls)
}

/// The PR URLs one transcript's tail past `cursor` printed as its session
/// opened them (T-750, T-797), read on the caller's thread and moving no
/// cursor: the pass still folds the same lines in. `Err` when it cannot be
/// read, or grew past what one pass reads; a file that is gone has nothing
/// new.
fn opened_in_tail(
    path: &str,
    cursor: &Cursor,
    acted: bool,
) -> std::result::Result<Vec<String>, ()> {
    let len = match std::fs::metadata(path) {
        Ok(m) => m.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(()),
    };
    if len == 0 || len == cursor.offset {
        return Ok(Vec::new());
    }
    // Shorter than the cursor: rewritten, so read from the start.
    let (offset, mut pending, mut pending_act) = if len < cursor.offset {
        (0, Vec::new(), Vec::new())
    } else {
        (cursor.offset, cursor.pending_create.clone(), cursor.pending_act.clone())
    };
    if len - offset > READ_CAP {
        return Err(());
    }
    let mut file = std::fs::File::open(path).map_err(|_| ())?;
    file.seek(SeekFrom::Start(offset)).map_err(|_| ())?;
    let mut buf = Vec::new();
    file.take(len - offset).read_to_end(&mut buf).map_err(|_| ())?;
    let Some(end) = buf.iter().rposition(|b| *b == b'\n') else { return Ok(Vec::new()) };
    // The acted entries beside the opened URLs (T-859): a review in the
    // tail the pass has not reached is owed a read as a `pr create` is.
    Ok(String::from_utf8_lossy(&buf[..end])
        .lines()
        .flat_map(|line| {
            let named = named_on(line, &mut pending, &mut pending_act);
            named.opened.into_iter().chain(named.acted.into_iter().filter(|_| acted))
        })
        .collect())
}

/// A line's moment: its own stamp, or the pass's when it carries none.
fn stamp(at_ms: u64, now_ms: u64) -> u64 {
    if at_ms == 0 {
        now_ms
    } else {
        at_ms
    }
}

/// Startup loader: the ledger, any notices, and whether writes are barred.
pub fn load_or_recover(paths: &Paths) -> (Ledger, Vec<Notice>, bool) {
    let (ledger, notices, barred) = crate::store::load_versioned(
        &paths.costs_file(),
        COSTS_SCHEMA,
        "the tickets' costs",
        ", and counting starts again",
    );
    (ledger.unwrap_or_default(), notices, barred)
}

/// The ledger as it stands on disk, for a reader that writes nothing
/// (doctor): `None` when it is missing, unreadable or a newer build's.
pub fn read_only(paths: &Paths) -> Option<Ledger> {
    crate::store::parse_versioned(&std::fs::read_to_string(paths.costs_file()).ok()?, COSTS_SCHEMA)
        .ok()
}

/// One atomic cost write at a time. While disk is busy, the daemon's ledger
/// holds the latest state and a bit remembers that it needs another write.
/// A snapshot shares ticket rows and their cursors until they change.
#[derive(Default)]
pub(super) struct Saves {
    writing: Option<std::thread::JoinHandle<Result<()>>>,
    pending: bool,
}

impl Saves {
    pub fn request(&mut self, paths: &Paths, ledger: &Ledger) {
        self.pending = true;
        self.start(paths, ledger);
    }

    fn start(&mut self, paths: &Paths, ledger: &Ledger) {
        if self.writing.is_none() && self.pending {
            let paths = paths.clone();
            let ledger = ledger.clone();
            self.writing = Some(std::thread::spawn(move || save(&paths, &ledger)));
            self.pending = false;
        }
    }

    fn join(&mut self) -> Result<()> {
        if let Some(worker) = self.writing.take() {
            let result =
                worker.join().unwrap_or_else(|_| Err(anyhow::anyhow!("cost saver panicked")));
            self.pending |= result.is_err();
            result?;
        }
        Ok(())
    }

    /// Called on the wheel. A failed generation stays pending for retry.
    pub fn poll(&mut self, paths: &Paths, ledger: &Ledger, retry_due: bool) -> Result<()> {
        if self.writing.as_ref().is_some_and(|w| w.is_finished()) {
            self.join()?;
            self.start(paths, ledger);
        } else if retry_due {
            self.start(paths, ledger);
        }
        Ok(())
    }

    /// The request loop has stopped and still holds the daemon lock. Finish
    /// any older generation before writing the latest, including on handover.
    pub fn flush(&mut self, paths: &Paths, ledger: &Ledger) -> Result<()> {
        let result = self.join();
        if self.pending {
            save(paths, ledger)?;
            self.pending = false;
            return Ok(());
        }
        result
    }
}

/// `Ledger`'s shape with this build's schema, borrowed rather than cloned
/// (T-839): the ledger is megabytes and only its version changes.
pub fn save(paths: &Paths, ledger: &Ledger) -> Result<()> {
    #[derive(Serialize)]
    struct Borrowed<'a> {
        schema_version: u32,
        tickets: &'a BTreeMap<ulid::Ulid, Arc<TicketLedger>>,
    }
    let body = Borrowed { schema_version: COSTS_SCHEMA, tickets: &ledger.tickets };
    crate::store::write_atomic(
        &paths.costs_file(),
        &serde_json::to_string(&body)?,
        crate::store::PRIVATE,
    )
}

/// Whose format a transcript is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    Claude,
    Codex,
    Agy,
}

/// Where a session's transcript is, if it is one this ledger reads, and in
/// whose format.
pub fn transcript_of(record: &mesimon_core::board::SessionRecord) -> Option<(PathBuf, Reader)> {
    use mesimon_core::board::SessionKind;
    let path = PathBuf::from(record.transcript_path.as_ref()?);
    match record.kind {
        SessionKind::Claude => Some((path, Reader::Claude)),
        SessionKind::Codex => Some((path, Reader::Codex)),
        SessionKind::Agy => Some((path, Reader::Agy)),
        SessionKind::Bash => None,
    }
}

/// One hour's cost, every model at the hour's price (T-1894): the figure
/// the chart's bar and a period both add up, so they add the same floats.
type Prices<'a> = HashMap<(&'a str, bool), Option<mesimon_core::cost::Price>>;
fn hour_subtotal<'a>(
    prices: &mut Prices<'a>,
    hour: u64,
    models: &'a BTreeMap<String, Tokens>,
    now_ms: u64,
) -> TicketCost {
    use mesimon_core::cost::{price_at, rate_epoch};
    let at = hour.saturating_mul(3_600_000);
    let mut bucket = TicketCost::default();
    for (model, tokens) in models {
        let price = prices
            .entry((model.as_str(), rate_epoch(model, at)))
            .or_insert_with(|| price_at(model, at));
        bucket.fold_at(price.as_ref(), tokens, hour, now_ms);
    }
    bucket
}

/// Add one hour's subtotal to an account (T-1894): the lifetime figure, the
/// chart's bars and a period are all sums of the same hourly subtotals in
/// hour order, so the page never sets a period above its all time by the
/// order a float sum was taken in.
fn add_hour(total: &mut TicketCost, hour: &TicketCost) {
    total.usd += hour.usd;
    total.tokens += hour.tokens;
    total.unpriced += hour.unpriced;
    total.day += hour.day;
    total.week += hour.week;
    total.month += hour.month;
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_790_870_640_000;

    #[test]
    fn history_conserves_the_account_across_rates_and_sparse_hours() {
        let mut ledger = Ledger::default();
        let ticket = ulid::Ulid(1);
        let start = mesimon_core::cost::GEMINI_4_RISE_MS / 3_600_000 - 5000;
        let mut row = TicketLedger::default();
        for h in start..start + 10000 {
            for name in ["gemini-4-carbon-high", "claude-opus-5-5:fast", "gpt-6.2-luna"] {
                row.hours
                    .entry(h)
                    .or_default()
                    .insert(name.into(), Tokens { input: 10, write_1h: 5, ..Default::default() });
            }
        }
        row.hours.entry(1).or_default();
        ledger.tickets.insert(ticket, Arc::new(row));
        let (total, hours) = ledger.history(ticket, 0);
        assert_eq!(total, ledger.account(ticket, 0).map(|x| x.0));
        assert_eq!(hours.len(), 10000);
        assert!(hours[4999].usd < hours[5000].usd);
        assert_eq!(hours.iter().map(|h| h.unpriced).sum::<u64>(), 150000);
        assert!((hours.iter().map(|h| h.usd).sum::<f64>() - total.unwrap().usd).abs() < 1e-9);
    }

    /// A window is the account's hours from its bound on, priced the same
    /// way: each bound its own sum, unpriced tokens kept apart, a ticket
    /// with nothing in any window (or unknown) left out, a repeat once.
    #[test]
    fn windows_sum_the_hours_in_each_span() {
        use mesimon_core::cost::HourSpan;
        let mut ledger = Ledger::default();
        let (a, b, quiet) = (ulid::Ulid(1), ulid::Ulid(2), ulid::Ulid(3));
        let now_h = 500_000u64;
        let tokens = Tokens { input: 1_000_000, ..Default::default() };
        let mut row = TicketLedger::default();
        for h in [now_h - 200, now_h - 30, now_h - 5, now_h, now_h + 3] {
            row.hours.entry(h).or_default().insert("claude-opus-5-5".into(), tokens);
        }
        row.hours.entry(now_h - 5).or_default().insert("no-such-model".into(), tokens);
        ledger.tickets.insert(a, Arc::new(row));
        let mut old = TicketLedger::default();
        old.hours.entry(now_h - 100).or_default().insert("claude-opus-5-5".into(), tokens);
        ledger.tickets.insert(quiet, Arc::new(old));
        let now_ms = now_h * 3_600_000 + 60_000;
        let day = HourSpan { from: now_h - 24, to: now_h + 1 };
        let week = HourSpan { from: now_h - 168, to: now_h + 1 };
        let rows = ledger.windows(&[a, b, quiet, a], &[day, week], now_ms);
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0].ticket, a);
        let (d, w) = (rows[0].windows[0], rows[0].windows[1]);
        let per = mesimon_core::cost::price("claude-opus-5-5")
            .map(|p| mesimon_core::cost::usd_at(&p, &tokens))
            .unwrap();
        // The hour past the span's end (now + 3) is in neither.
        assert!((d.usd - 2.0 * per).abs() < 1e-9, "{d:?}");
        assert_eq!((d.tokens, d.unpriced), (3_000_000, 1_000_000));
        assert!((w.usd - 3.0 * per).abs() < 1e-9, "{w:?}");
        assert_eq!((w.tokens, w.unpriced), (4_000_000, 1_000_000));
        // Before the day, inside the week: the day is known empty.
        assert_eq!(rows[1].ticket, quiet);
        assert_eq!(rows[1].windows[0], mesimon_core::cost::WindowCost::default());
        assert_eq!(rows[1].windows[1].tokens, 1_000_000);
        assert!(ledger.windows(&[a], &[], now_ms).is_empty());
    }

    /// A clock set back (T-1894 review): $4 on Sunday 13 Dec at 23:00 UTC
    /// and $8 on Monday at 00:05, read from the transcript as any record
    /// is, then the clock corrected to Sunday 23:55. Today and this week
    /// (Monday first) are Sunday's and the week before's, as the chart has
    /// them: the Monday record is in neither.
    #[test]
    fn a_later_record_is_outside_the_period_after_the_clock_goes_back() {
        use mesimon_core::cost::HourSpan;
        let line = |id: &str, at: &str, input: u64| {
            format!(
                r#"{{"type":"assistant","requestId":"{id}","timestamp":"2026-12-{at}.000Z","message":{{"id":"{id}","model":"claude-opus-5-5","usage":{{"input_tokens":{input},"output_tokens":0}}}}}}"#
            )
        };
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("s.jsonl");
        let text = format!(
            "{}\n{}\n",
            line("sun", "13T23:00:00", 800_000),
            line("mon", "14T00:05:00", 1_600_000)
        );
        std::fs::write(&main, text).unwrap();
        let t = ulid::Ulid::new();
        let mut ledger = Ledger::default();
        ledger.learn(t, &main.display().to_string(), Reader::Claude, true);
        let now = mesimon_core::usage::rfc3339_ms("2026-12-13T23:55:00Z").unwrap();
        ledger.apply(scan(ledger.jobs(), now));
        let sunday = mesimon_core::usage::rfc3339_ms("2026-12-13T00:00:00Z").unwrap() / 3_600_000;
        let monday = sunday + 24;
        let today = HourSpan { from: sunday, to: monday };
        let week = HourSpan { from: monday - 7 * 24, to: monday };
        let rows = ledger.windows(&[t], &[today, week], now);
        assert_eq!(rows.len(), 1, "{rows:?}");
        let (_, hours) = ledger.history(t, now);
        let sunday_hour = hours.iter().find(|h| h.hour == monday - 1).expect("Sunday's record");
        assert_eq!(hours.len(), 2, "both records are in the ledger: {hours:?}");
        for w in &rows[0].windows {
            assert_eq!(w.tokens, 800_000, "{w:?}");
            assert_eq!(w.usd, sunday_hour.usd);
            assert!(w.usd > 0.0);
        }
    }

    /// The period adds the same floats the chart adds (T-1894 review): two
    /// hours today, the second with two models, and the day's chart bar
    /// (hour subtotals in hour order) and the period agree exactly, so
    /// they agree to the cent ($0.06, not $0.05 beside a $0.06 bar).
    #[test]
    fn a_period_adds_the_charts_hourly_subtotals() {
        use mesimon_core::cost::{usd_word, HourSpan};
        let now_h = 500_000u64;
        // Astra's input: the hourly sum reads $0.06 and one fold over
        // every model $0.05; its twin (1,000 / 1,250 / 5,750) lands the
        // other way round. Every figure the page sets side by side, the
        // period, the chart's bars and the lifetime account in all three of
        // its reads, is the same sum, bit for bit.
        for (a, b, c, word) in [(250, 2_500, 5_500, "$0.06"), (1_000, 1_250, 5_750, "$0.05")] {
            let mut row = TicketLedger::default();
            let input = |n| Tokens { input: n, ..Default::default() };
            row.hours.entry(now_h - 1).or_default().insert("claude-opus-5-5".into(), input(a));
            let two = row.hours.entry(now_h).or_default();
            two.insert("claude-opus-5-5".into(), input(b));
            two.insert("gpt-6.3-astra".into(), input(c));
            let t = ulid::Ulid(9);
            let mut ledger = Ledger::default();
            ledger.tickets.insert(t, Arc::new(row));
            let now = now_h * 3_600_000 + 60_000;
            let (total, hours) = ledger.history(t, now);
            let bar = hours.iter().fold(0.0, |sum, h| sum + h.usd);
            let span = HourSpan { from: now_h - 1, to: now_h + 1 };
            let period = ledger.windows(&[t], &[span], now)[0].windows[0].usd;
            let view = ledger.view(now).next().unwrap().usd;
            let account = ledger.account(t, now).unwrap().0.usd;
            for (name, x) in [("bar", bar), ("history", total.unwrap().usd), ("view", view)] {
                assert_eq!(period.to_bits(), x.to_bits(), "{a}: period {period} vs {name} {x}");
            }
            assert_eq!(period.to_bits(), account.to_bits(), "{a}: account {account}");
            assert_eq!(usd_word(period), word, "{a}: {period}");
            // Today, the second hour alone, never reads above all time.
            let today = HourSpan { from: now_h, to: now_h + 1 };
            let today = ledger.windows(&[t], &[today], now)[0].windows[0].usd;
            assert!(today <= view, "{a}: {today} over {view}");
        }
        // The fixture tells the sums apart: one fold over every model, as
        // the account was first added, falls a hair under and reads $0.05.
        let mut folded = TicketCost::default();
        let input = |n| Tokens { input: n, ..Default::default() };
        folded.fold("claude-opus-5-5", &input(250), now_h - 1, 0);
        folded.fold("claude-opus-5-5", &input(2_500), now_h, 0);
        folded.fold("gpt-6.3-astra", &input(5_500), now_h, 0);
        assert_eq!(usd_word(folded.usd), "$0.05", "{}", folded.usd);
    }

    fn line(id: &str, out: u64) -> String {
        format!(
            r#"{{"type":"assistant","requestId":"r","timestamp":"2026-10-01T16:04:00.000Z","message":{{"id":"{id}","model":"claude-opus-5-5","usage":{{"input_tokens":1,"output_tokens":{out}}}}}}}"#
        )
    }

    /// A message stamped `at` (`16:MM:SS`), with 1-hour cache writes.
    fn line_at(id: &str, out: u64, at: &str) -> String {
        format!(
            r#"{{"type":"assistant","requestId":"r","timestamp":"2026-10-01T{at}.000Z","message":{{"id":"{id}","model":"claude-opus-5-5","usage":{{"input_tokens":1,"output_tokens":{out},"cache_creation":{{"ephemeral_1h_input_tokens":10,"ephemeral_5m_input_tokens":0}}}}}}}}"#
        )
    }

    /// The mod's count (T-581) and the tail's stand side by side: the first
    /// main turn fences the conversation, the tail's lines past the fence go
    /// to the check, and every later reported turn is the ticket's.
    #[test]
    fn a_mods_turns_are_counted_once_and_the_tail_is_their_check() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("s.jsonl");
        let path = main.display().to_string();
        let ms = |hh_mm_ss: &str| {
            mesimon_core::usage::rfc3339_ms(&format!("2026-10-01T{hh_mm_ss}Z")).unwrap()
        };
        let by = |subagent: bool, at: &str| ModTurn { subagent, helper: false, at_ms: ms(at) };
        std::fs::write(&main, format!("{}\n", line_at("m1", 100, "16:00:00"))).unwrap();
        let t = ulid::Ulid::new();
        let mut ledger = Ledger::default();
        ledger.learn(t, &path, Reader::Claude, true);
        ledger.apply(scan(ledger.jobs(), NOW));
        assert_eq!(
            ledger.view(NOW).next().unwrap().tokens,
            111,
            "before any report the tail counts"
        );
        let turn = Tokens { input: 1, output: 100, write_5m: 10, ..Tokens::default() };
        // A subagent's turn before the fence is the tail's; the first main
        // turn sets the fence and adds nothing (its lines were read).
        assert!(!ledger.count_mod(t, &path, by(true, "16:00:01"), "claude-opus-5-5", turn));
        assert!(ledger.count_mod(t, &path, by(false, "16:00:02"), "claude-opus-5-5", turn));
        assert_eq!(ledger.view(NOW).next().unwrap().tokens, 111);
        // The next turn: the tail reads it into the check, the mod's report
        // into the hours, its writes at the hour the transcript showed.
        std::fs::create_dir_all(dir.path().join("s/subagents")).unwrap();
        std::fs::write(
            dir.path().join("s/subagents/agent-1.jsonl"),
            format!("{}\n", line_at("a1", 5, "16:00:03")),
        )
        .unwrap();
        let mut f = std::fs::OpenOptions::new().append(true).open(&main).unwrap();
        use std::io::Write;
        writeln!(f, "{}", line_at("m2", 100, "16:00:04")).unwrap();
        ledger.apply(scan(ledger.jobs(), NOW));
        assert!(ledger.count_mod(
            t,
            &path,
            by(true, "16:00:05"),
            "claude-opus-5-5",
            Tokens { input: 1, output: 5, write_5m: 10, ..Tokens::default() }
        ));
        assert!(ledger.count_mod(t, &path, by(false, "16:00:06"), "claude-opus-5-5", turn));
        let l = &ledger.tickets[&t];
        assert_eq!(l.check, Check { by_mod: 127, by_tail: 127 });
        assert_eq!(ledger.view(NOW).next().unwrap().tokens, 111 + 127, "each turn once");
        let writes: u64 = l.hours.values().flat_map(|m| m.values()).map(|t| t.write_5m).sum();
        assert_eq!(writes, 0, "the transcript said the writes live an hour");
        assert!(ledger.disagreements().is_empty());
        // A mod that went quiet leaves the two apart, and doctor says so.
        writeln!(f, "{}", line_at("m3", 5_000, "16:00:07")).unwrap();
        ledger.apply(scan(ledger.jobs(), NOW));
        assert_eq!(ledger.disagreements(), vec![(t, 127, 127 + 5_011)]);
        assert_eq!(ledger.by_mod(), 1);
        // A wake on an older Claude Code hands the conversation back.
        ledger.learn(t, &path, Reader::Claude, false);
        writeln!(f, "{}", line_at("m4", 100, "16:00:08")).unwrap();
        ledger.apply(scan(ledger.jobs(), NOW));
        assert_eq!(ledger.view(NOW).next().unwrap().tokens, 111 + 127 + 111);
        // The ledger round-trips with its check and its hint.
        let back: Ledger = serde_json::from_str(&serde_json::to_string(&ledger).unwrap()).unwrap();
        assert_eq!(back, ledger);
    }

    #[test]
    fn saves_coalesce_behind_a_blocked_write_and_retry_a_failure() {
        let dir = tempfile::tempdir().unwrap();
        let mut paths = Paths::for_repo(dir.path()).unwrap();
        paths.state_dir = dir.path().to_owned();
        let ticket = ulid::Ulid::new();
        let mut ledger = Ledger::default();
        let (release, blocked) = std::sync::mpsc::channel();
        let mut saves = Saves {
            writing: Some(std::thread::spawn(move || {
                blocked.recv_timeout(std::time::Duration::from_secs(5))?;
                anyhow::bail!("simulated disk failure")
            })),
            pending: false,
        };
        for path in ["first", "second"] {
            ledger.learn(ticket, path, Reader::Claude, false);
            saves.request(&paths, &ledger);
            saves.poll(&paths, &ledger, true).unwrap();
        }
        assert!(!paths.costs_file().exists());
        release.send(()).unwrap();
        while !saves.writing.as_ref().unwrap().is_finished() {
            std::thread::yield_now();
        }
        assert!(saves.poll(&paths, &ledger, false).is_err());
        saves.poll(&paths, &ledger, true).unwrap();
        saves.flush(&paths, &ledger).unwrap();
        assert_eq!(read_only(&paths).unwrap().tickets, ledger.tickets);
    }

    #[test]
    fn a_transcript_is_read_once_a_message_and_only_what_grew() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        let t = ulid::Ulid::new();
        // Two lines of one message (two content blocks), one user line, and a
        // half-written line the pass must leave for the next.
        let body = format!(
            "{}\n{}\n{{\"type\":\"user\"}}\n{}\n{{\"type\":\"assis",
            line("m1", 100),
            line("m1", 100),
            line("m2", 50)
        );
        std::fs::write(&path, &body).unwrap();
        let mut ledger = Ledger::default();
        assert!(ledger.learn(t, &path.display().to_string(), Reader::Claude, false));
        assert!(!ledger.learn(t, &path.display().to_string(), Reader::Claude, false));
        assert!(ledger.apply(scan(ledger.jobs(), NOW)));
        let c = &ledger.view(NOW).next().unwrap();
        assert_eq!(c.tokens, 152, "m1 once, m2 once");
        assert!((c.usd - (2.0 * 4.0 + 150.0 * 20.0) / 1e6).abs() < 1e-12);
        // Nothing grew: nothing read.
        let jobs = ledger.jobs();
        assert!(Arc::ptr_eq(&jobs[0].cursor, &ledger.tickets[&t].conversations[&jobs[0].path]));
        assert!(scan(jobs, NOW).is_empty());
        // The half line completes, and a third message lands.
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        use std::io::Write;
        writeln!(f, "tant\"}}").unwrap();
        writeln!(f, "{}", line("m3", 10)).unwrap();
        assert!(ledger.apply(scan(ledger.jobs(), NOW)));
        assert_eq!(ledger.view(NOW).next().unwrap().tokens, 163);
    }

    /// T-1237: an agy transcript, recorded on 1.5.9, is counted a model step
    /// at a time, a step written again is the same step, and its last step
    /// is the context reading.
    #[test]
    fn an_agy_transcript_is_counted_by_its_model_steps() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("transcript_full.jsonl");
        let shell = include_str!("agents/agy/fixtures/transcript-shell.jsonl");
        let last = shell.lines().last().unwrap();
        std::fs::write(&path, format!("{shell}{last}\n")).unwrap();
        let t = ulid::Ulid::new();
        let mut ledger = Ledger::default();
        let p = path.display().to_string();
        assert!(ledger.learn(t, &p, Reader::Agy, false));
        assert!(ledger.apply(scan(ledger.jobs(), NOW)));
        let (c, kinds) = ledger.account(t, NOW).unwrap();
        // Two model steps: 14164 in + 124 out, then 2260 in, 12115 cached, 34 out.
        assert_eq!(
            kinds,
            Tokens { input: 16_424, read: 12_115, output: 158, ..Tokens::default() },
            "the step written twice is counted once"
        );
        let usd = (16_424.0 * 0.75 + 12_115.0 * 0.075 + 158.0 * 3.75) / 1e6;
        assert!((c.usd - usd).abs() < 1e-12, "{} != {usd}", c.usd);
        assert_eq!(c.unpriced, 0);
        let fill = ledger.fill(t, &p).unwrap();
        assert_eq!((fill.tokens, fill.model.as_str()), (14_375, "gemini-3.8-flash-high"));
        assert_eq!(
            mesimon_core::context::agy_view(fill, Some(1_048_576)).unwrap().pct,
            Some(1),
            "the title feed's window"
        );
    }

    const AGY_LEAD: &str = "11111111-2222-4333-8444-555555555555";
    const AGY_CHILD: &str = "22222222-2222-4333-8444-555555555555";
    const AGY_GRANDCHILD: &str = "33333333-2222-4333-8444-555555555555";

    fn agy_model_step(index: u32, input: u64) -> String {
        serde_json::json!({
            "type": "PLANNER_RESPONSE",
            "model": "gemini-3.8-flash-high",
            "step_index": index,
            "created_at": "2026-10-01T16:04:00Z",
            "input_tokens": input,
            "cache_read_tokens": 10,
            "output_tokens": 1,
        })
        .to_string()
            + "\n"
    }

    fn agy_log(brain: &Path, id: &str, input: u64) -> PathBuf {
        let path = brain.join(id).join(AGY_LOG);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, agy_model_step(0, input)).unwrap();
        path
    }

    fn agy_link(brain: &Path, parent: &str, filename_id: &str, child: &str) {
        let dir = brain.join(parent).join(AGY_GENERATED).join("subagents");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{filename_id}.json")),
            serde_json::json!({"conversationId": child, "spawnStepIndex": 5}).to_string(),
        )
        .unwrap();
    }

    #[test]
    fn agy_subagents_add_to_cost_once_across_ticks_and_restart() {
        let home = tempfile::tempdir().unwrap();
        let brain = home.path().join("brain");
        let scan =
            |l: &Ledger| crate::agents::agy::with_test_home(home.path(), || scan(l.jobs(), NOW));
        let t = ulid::Ulid::new();
        let lead = agy_log(&brain, AGY_LEAD, 100);
        let child = agy_log(&brain, AGY_CHILD, 200);
        agy_log(&brain, AGY_GRANDCHILD, 300);
        let mut ledger = Ledger::default();
        ledger.learn(t, lead.to_str().unwrap(), Reader::Agy, false);
        ledger.apply(scan(&ledger));
        assert_eq!(ledger.account(t, NOW).unwrap().0.tokens, 111);

        // Discover children even when a prior build already read the lead.
        agy_link(&brain, AGY_LEAD, AGY_CHILD, AGY_CHILD);
        agy_link(&brain, AGY_CHILD, AGY_GRANDCHILD, AGY_GRANDCHILD);
        ledger.apply(scan(&ledger));
        assert_eq!(ledger.account(t, NOW).unwrap().0.tokens, 633);
        assert_eq!(ledger.tickets[&t].conversations.len(), 3);

        // A second reference to a known sibling never resets its cursor.
        agy_link(&brain, AGY_LEAD, AGY_GRANDCHILD, AGY_GRANDCHILD);
        assert!(scan(&ledger).is_empty());
        let mut ledger: Ledger =
            serde_json::from_str(&serde_json::to_string(&ledger).unwrap()).unwrap();
        assert!(scan(&ledger).is_empty());
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().append(true).open(child).unwrap();
        write!(file, "{}{}", agy_model_step(0, 200), agy_model_step(1, 250)).unwrap();
        ledger.apply(scan(&ledger));
        assert_eq!(ledger.account(t, NOW).unwrap().0.tokens, 894);
        assert!(scan(&ledger).is_empty());
    }

    #[test]
    fn only_the_agy_lead_transcript_records_context_fill() {
        let home = tempfile::tempdir().unwrap();
        let brain = home.path().join("brain");
        let scan =
            |l: &Ledger| crate::agents::agy::with_test_home(home.path(), || scan(l.jobs(), NOW));
        let t = ulid::Ulid::new();
        let lead = agy_log(&brain, AGY_LEAD, 100);
        let child = agy_log(&brain, AGY_CHILD, 900_000);
        agy_link(&brain, AGY_LEAD, AGY_CHILD, AGY_CHILD);
        let (lead, child) = (lead.to_str().unwrap(), child.to_str().unwrap());
        let mut ledger = Ledger::default();
        ledger.learn(t, lead, Reader::Agy, false);
        ledger.apply(scan(&ledger));
        assert_eq!(ledger.fill(t, lead).unwrap().tokens, 110);
        assert!(ledger.fill(t, child).is_none());
        assert_eq!(ledger.tails(t, &[]).len(), 1, "forge reads only the lead");

        // A reset after truncation still treats the cursor as a subagent.
        std::fs::write(child, agy_model_step(0, 200)).unwrap();
        ledger.apply(scan(&ledger));
        assert_eq!(ledger.fill(t, lead).unwrap().tokens, 110);
        assert!(ledger.fill(t, child).is_none());
        assert!(ledger.tickets[&t].conversations[child].agy_subagent);
    }

    #[test]
    fn agy_subagent_discovery_stays_in_the_brain_and_retries_missing_logs() {
        use std::os::unix::fs::symlink;
        let home = tempfile::tempdir().unwrap();
        let brain = home.path().join("brain");
        let outside = home.path().join("outside");
        let scan =
            |l: &Ledger| crate::agents::agy::with_test_home(home.path(), || scan(l.jobs(), NOW));
        let t = ulid::Ulid::new();
        let lead = agy_log(&brain, AGY_LEAD, 100);
        let external = agy_log(&outside, AGY_GRANDCHILD, 900_000);
        agy_link(&brain, AGY_LEAD, "malformed", AGY_GRANDCHILD);
        agy_link(&brain, AGY_LEAD, AGY_GRANDCHILD, "../outside");
        let mut ledger = Ledger::default();
        ledger.learn(t, lead.to_str().unwrap(), Reader::Agy, false);
        agy_link(&brain, AGY_LEAD, AGY_CHILD, AGY_CHILD);
        agy_link(&brain, AGY_CHILD, AGY_LEAD, AGY_LEAD);
        agy_link(&brain, AGY_CHILD, AGY_CHILD, AGY_CHILD);
        ledger.apply(scan(&ledger));
        assert_eq!(ledger.account(t, NOW).unwrap().0.tokens, 111);
        assert_eq!(ledger.tickets[&t].conversations.len(), 1);
        assert!(scan(&ledger).is_empty(), "the missing child keeps no empty cursor");

        // Even valid metadata cannot redirect the sibling or its log outside.
        agy_link(&brain, AGY_LEAD, AGY_GRANDCHILD, AGY_GRANDCHILD);
        let sibling = brain.join(AGY_GRANDCHILD);
        symlink(outside.join(AGY_GRANDCHILD), &sibling).unwrap();
        let child = agy_log(&brain, AGY_CHILD, 200);
        ledger.apply(scan(&ledger));
        assert_eq!(ledger.account(t, NOW).unwrap().0.tokens, 322);
        assert_eq!(ledger.tickets[&t].conversations.len(), 2);
        std::fs::remove_file(&sibling).unwrap();
        std::fs::create_dir_all(sibling.join(AGY_LOG).parent().unwrap()).unwrap();
        symlink(&external, sibling.join(AGY_LOG)).unwrap();
        assert!(scan(&ledger).is_empty());

        // The same checks hold for a previously counted child on later ticks.
        std::fs::remove_file(&child).unwrap();
        symlink(&external, &child).unwrap();
        assert!(scan(&ledger).is_empty());
    }

    /// The `opened here` fact (T-739): a `pr create` and its result, read
    /// across two passes, land on the ticket's ledger once.
    #[test]
    fn a_pr_create_in_the_transcript_binds_its_url_to_the_ticket() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        let t = ulid::Ulid::new();
        let call = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_9","name":"Bash","input":{"command":"gh pr create --fill"}}]}}"#;
        std::fs::write(
            &path,
            format!(
                "{call}
"
            ),
        )
        .unwrap();
        let mut ledger = Ledger::default();
        ledger.learn(t, &path.display().to_string(), Reader::Claude, false);
        ledger.apply(scan(ledger.jobs(), NOW));
        assert!(ledger.opened_urls(t).is_empty(), "the result has not come");
        assert_eq!(
            ledger.tickets[&t].conversations.values().next().unwrap().pending_create,
            ["toolu_9"]
        );
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        use std::io::Write;
        writeln!(f, r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"toolu_9","content":"https://github.com/o/r/pull/42\n"}}]}}}}"#).unwrap();
        assert!(ledger.apply(scan(ledger.jobs(), NOW)));
        assert_eq!(ledger.opened_urls(t), ["https://github.com/o/r/pull/42"]);
        assert!(ledger.tickets[&t]
            .conversations
            .values()
            .next()
            .unwrap()
            .pending_create
            .is_empty());
        // Said again, it is kept once.
        writeln!(f, "{call}").unwrap();
        writeln!(f, r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"toolu_9","content":"https://github.com/o/r/pull/42/"}}]}}}}"#).unwrap();
        ledger.apply(scan(ledger.jobs(), NOW));
        assert_eq!(ledger.opened_urls(t).len(), 1);
        let text = serde_json::to_string(&ledger).unwrap();
        assert!(text.contains("pr_urls"), "the fact survives a restart: {text}");
    }

    /// The `acted on here` fact (T-859): a `gh pr review` and its empty
    /// result land the number on the ticket's ledger, kept apart from the
    /// opened URLs and surviving a restart; a tail the pass has not reached
    /// shows it as owed.
    #[test]
    fn an_act_on_a_pr_in_the_transcript_names_it_on_the_ticket() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        let t = ulid::Ulid::new();
        let call = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_7","name":"Bash","input":{"command":"gh pr review 43 --approve"}}]}}"#;
        std::fs::write(&path, format!("{call}\n")).unwrap();
        let mut ledger = Ledger::default();
        ledger.learn(t, &path.display().to_string(), Reader::Claude, false);
        ledger.apply(scan(ledger.jobs(), NOW));
        assert!(ledger.acted_entries(t).is_empty(), "the result has not come");
        assert_eq!(
            ledger.tickets[&t].conversations.values().next().unwrap().pending_act,
            ["toolu_7 #43"]
        );
        // Unread tail: the act is owed as a `pr create` is.
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        use std::io::Write;
        writeln!(f, r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"toolu_7","content":""}}]}}}}"#).unwrap();
        assert_eq!(ledger.opened_unread(t, &[], |e| e == "#43", true), Some(true));
        assert!(ledger.apply(scan(ledger.jobs(), NOW)));
        assert_eq!(ledger.acted_entries(t), ["#43"]);
        assert!(ledger.opened_urls(t).is_empty(), "an act opened nothing");
        assert!(ledger.opened_owed(t, |e| e == "#43", true));
        let text = serde_json::to_string(&ledger).unwrap();
        assert!(text.contains("pr_acted"), "the fact survives a restart: {text}");
        let back: Ledger = serde_json::from_str(&text).unwrap();
        assert_eq!(back.acted_entries(t), ["#43"]);
    }

    /// T-810: the backfill reads a transcript the cursor passed before
    /// anything looked for `pr create`, from its start and line by line:
    /// Claude's result as a JSON-escaped string and as text blocks, and
    /// Codex's `function_call_output`. Its URLs join the ticket's as the
    /// oldest, no cursor moves, every transcript read is marked, and a
    /// transcript learned now is born read.
    #[test]
    fn the_backfill_finds_the_pr_creates_a_passed_cursor_never_read() {
        let dir = tempfile::tempdir().unwrap();
        let claude = dir.path().join("c.jsonl");
        let codex = dir.path().join("x.jsonl");
        let lines = [
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"gh pr create --fill --head fix/x"}}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"opening it"}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"Creating pull request for fix/x into main\n\nhttps://github.com/o/r/pull/7\n"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_2","name":"Bash","input":{"command":"gh pr create -t again"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_2","content":[{"type":"text","text":"https://github.com/o/r/pull/8\n"}]}]}}"#,
        ];
        std::fs::write(&claude, lines.join("\n") + "\n").unwrap();
        let fc = r#"{"type":"response_item","payload":{"type":"function_call","name":"shell","call_id":"c1","arguments":"{\"command\":[\"bash\",\"-lc\",\"glab mr create --fill --yes\"]}"}}"#;
        let fo = r#"{"type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"https://gitlab.example.com/g/p/-/merge_requests/9\n"}}"#;
        std::fs::write(&codex, format!("{fc}\n{fo}")).unwrap();
        let t = ulid::Ulid::new();
        let (c, x) = (claude.display().to_string(), codex.display().to_string());
        let mut ledger = Ledger::default();
        // Passed by a cursor from before T-739: at the end, never looked.
        let passed = |codex: bool| Cursor { codex, offset: 1 << 20, ..Cursor::default() };
        let mine = Arc::make_mut(ledger.tickets.entry(t).or_default());
        mine.conversations.insert(c.clone(), passed(false).into());
        mine.conversations.insert(x.clone(), passed(true).into());
        mine.pr_urls.push("https://github.com/o/r/pull/99".into());
        let other = ulid::Ulid::new();
        ledger.learn(
            other,
            &dir.path().join("new.jsonl").display().to_string(),
            Reader::Claude,
            false,
        );
        let jobs = ledger.backfill_jobs(&HashSet::from([t, other]));
        assert_eq!(jobs.len(), 2, "a transcript learned now is born read: {jobs:?}");
        let found = backfill(jobs);
        let urls: Vec<&str> =
            found.iter().flat_map(|b| b.urls.iter().map(String::as_str)).collect();
        assert_eq!(
            urls,
            [
                "https://github.com/o/r/pull/7",
                "https://github.com/o/r/pull/8",
                "https://gitlab.example.com/g/p/-/merge_requests/9"
            ]
        );
        let before = ledger.tickets[&t].conversations.clone();
        let added = ledger.apply_backfill(found);
        assert_eq!(added.len(), 3);
        assert_eq!(
            ledger.opened_urls(t).last().map(String::as_str),
            Some("https://github.com/o/r/pull/99"),
            "the newest stays newest"
        );
        assert_eq!(ledger.opened_urls(t).len(), 4);
        for (path, c) in &ledger.tickets[&t].conversations {
            assert!(c.backfilled, "{path} marked");
            assert_eq!(c.offset, before[path].offset, "no cursor moves");
        }
        assert!(ledger.backfill_jobs(&HashSet::from([t])).is_empty(), "once");
        assert!(ledger.apply_backfill(backfill(vec![(t, c.clone())])).is_empty(), "kept once");
        // A pass that ran beside it keeps the mark.
        let stale = Done {
            ticket: t,
            path: c.clone(),
            cursor: passed(false),
            added: Vec::new(),
            codex_overlap: None,
            pr_urls: Vec::new(),
            pr_acted: Vec::new(),
        };
        ledger.apply(vec![stale]);
        assert!(ledger.tickets[&t].conversations[&c].backfilled);
    }

    /// The gate's read (T-750): a `pr create` in the tail the pass has not
    /// reached is opened here, read now and moving no cursor; a transcript
    /// with none, or a ticket with no transcript, opened nothing.
    #[test]
    fn a_pr_opened_in_the_unread_tail_is_seen_before_the_pass() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.jsonl");
        let p = path.display().to_string();
        let t = ulid::Ulid::new();
        let mut ledger = Ledger::default();
        let owed = |_: &str| true;
        assert_eq!(
            ledger.opened_unread(t, &[], owed, true),
            Some(false),
            "no transcript, nothing opened"
        );
        std::fs::write(&path, format!("{}\n", line("m1", 10))).unwrap();
        assert_eq!(
            ledger.opened_unread(t, std::slice::from_ref(&p), owed, true),
            Some(false),
            "a live one read whole"
        );
        ledger.learn(t, &p, Reader::Claude, false);
        ledger.apply(scan(ledger.jobs(), NOW));
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        use std::io::Write;
        writeln!(f, r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"toolu_7","name":"Bash","input":{{"command":"glab mr create --fill"}}}}]}}}}"#).unwrap();
        assert_eq!(
            ledger.opened_unread(t, &[], owed, true),
            Some(false),
            "the result has not come"
        );
        writeln!(f, r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"toolu_7","content":"https://gitlab.com/g/p/-/merge_requests/3\n"}}]}}}}"#).unwrap();
        let before = ledger.clone();
        assert_eq!(ledger.opened_unread(t, &[], owed, true), Some(true));
        // A URL a read already holds is owed nothing (T-797), in the tail
        // and in the ledger alike.
        let read = |u: &str| !u.ends_with("merge_requests/3");
        assert_eq!(ledger.opened_unread(t, &[], read, true), Some(false));
        assert_eq!(ledger, before, "the gate's read moves no cursor");
        // The pass folds the same lines in; the ledger answers from then on.
        ledger.apply(scan(ledger.jobs(), NOW));
        assert_eq!(ledger.opened_urls(t).len(), 1);
        assert_eq!(ledger.opened_unread(t, &[], read, true), Some(false));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(ledger.opened_unread(t, &[], owed, true), Some(true));
        // A transcript that is gone has nothing new.
        let u = ulid::Ulid::new();
        ledger.learn(u, &p, Reader::Claude, false);
        assert_eq!(ledger.opened_unread(u, &[], owed, true), Some(false));
    }

    #[test]
    fn subagents_count_to_the_ticket_and_codex_counts_growth() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("abc.jsonl");
        std::fs::write(&main, format!("{}\n", line("m1", 10))).unwrap();
        std::fs::create_dir_all(dir.path().join("abc/subagents")).unwrap();
        std::fs::write(
            dir.path().join("abc/subagents/agent-1.jsonl"),
            format!("{}\n", line("s1", 20)),
        )
        .unwrap();
        let rollout = dir.path().join("rollout.jsonl");
        std::fs::write(
            &rollout,
            concat!(
                r#"{"timestamp":"2026-10-01T16:00:00Z","type":"turn_context","payload":{"model":"gpt-6-astra"}}"#,
                "\n",
                r#"{"timestamp":"2026-10-01T16:01:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100,"cached_input_tokens":60,"output_tokens":10}}}}"#,
                "\n",
                r#"{"timestamp":"2026-10-01T16:02:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":150,"cached_input_tokens":90,"output_tokens":20}}}}"#,
                "\n"
            ),
        )
        .unwrap();
        let (a, b) = (ulid::Ulid::new(), ulid::Ulid::new());
        let mut ledger = Ledger::default();
        ledger.learn(a, &main.display().to_string(), Reader::Claude, false);
        ledger.learn(b, &rollout.display().to_string(), Reader::Codex, false);
        ledger.apply(scan(ledger.jobs(), NOW));
        let view: Vec<_> = ledger.view(NOW).collect();
        let of = |t| view.iter().find(|c| c.ticket == t).unwrap();
        assert_eq!(of(a).tokens, 2 + 30, "the subagent's tokens are the ticket's");
        assert_eq!(ledger.tickets[&a].conversations.len(), 2, "and its transcript is learned");
        assert_eq!((of(b).tokens, of(b).unpriced), (170, 0));
        assert!((of(b).usd - 0.00169).abs() < 1e-12, "cached input is priced only once");
        // The ledger round-trips, and a board without the ticket drops it.
        let paths = {
            let repo = dir.path().join("repo");
            std::fs::create_dir_all(&repo).unwrap();
            let mut p = Paths::for_repo(&repo).unwrap();
            p.state_dir = dir.path().join("state");
            std::fs::create_dir_all(&p.state_dir).unwrap();
            p
        };
        save(&paths, &ledger).unwrap();
        // The borrowed body is the ledger's own shape (T-839): a field
        // added to `Ledger` and not to it fails here.
        let whole = Ledger { schema_version: COSTS_SCHEMA, ..ledger.clone() };
        assert_eq!(
            std::fs::read_to_string(paths.costs_file()).unwrap(),
            serde_json::to_string(&whole).unwrap()
        );
        let (back, notices, barred) = load_or_recover(&paths);
        assert!(notices.is_empty() && !barred);
        assert_eq!(back.tickets, ledger.tickets);
        let mut kept = back;
        assert!(kept.keep(&[a].into_iter().collect()));
        assert_eq!(kept.tickets.len(), 1);
        // A newer file is left alone and barred; a broken one is set aside.
        std::fs::write(paths.costs_file(), r#"{"schema_version":9}"#).unwrap();
        let (_, notices, barred) = load_or_recover(&paths);
        assert!(barred && notices[0].text.contains("newer mesimon"));
        std::fs::write(paths.costs_file(), "{not json").unwrap();
        let (fresh, notices, barred) = load_or_recover(&paths);
        assert!(!barred && fresh.tickets.is_empty() && notices[0].text.contains("set aside"));
    }

    #[test]
    fn codex_segments_book_the_same_hours_and_context_as_an_unsplit_rollout() {
        let dir = tempfile::tempdir().unwrap();
        let mut paths = Paths::for_repo(dir.path()).unwrap();
        paths.state_dir = dir.path().join("state");
        std::fs::create_dir(&paths.state_dir).unwrap();
        let base = dir.path().join("rollout-base-thread.jsonl");
        let second = dir.path().join("rollout-second-thread_z.jsonl");
        let third = dir.path().join("rollout-third-thread_a.jsonl");
        let whole = dir.path().join("unsplit.jsonl");
        let head = |hour| {
            serde_json::json!({"type":"session_meta", "timestamp":at(hour),
                "payload":{"id":"thread", "cwd":dir.path()}})
        };
        let model = serde_json::json!({"type":"turn_context", "payload":{"model":"gpt-6-astra"}});
        let count = |hour, input, cached, output, last| {
            serde_json::json!({"timestamp":at(hour), "type":"event_msg", "payload":{
                "type":"token_count", "info":{"model_context_window":1000,
                    "total_token_usage":{"input_tokens":input, "cached_input_tokens":cached, "output_tokens":output},
                    "last_token_usage":{"input_tokens":last}}}})
        };
        let a = count(10, 100, 20, 10, 100);
        let b = count(11, 400, 50, 25, 300);
        let c = count(12, 900, 130, 55, 500);
        std::fs::write(&base, format!("{}\n{model}\n{a}\n", head(10))).unwrap();
        let ticket = ulid::Ulid::new();
        let base_path = base.to_str().unwrap();
        let mut split = Ledger::default();
        split.learn(ticket, base_path, Reader::Codex, false);
        split.apply(scan(split.jobs(), NOW));
        save(&paths, &split).unwrap();

        // Rotation after the first checkpoint, with a repeated cumulative report
        // and no new turn_context to supply the model at either boundary.
        std::fs::write(&second, format!("{}\n{a}\n{b}\n", head(11))).unwrap();
        let mut split = load_or_recover(&paths).0;
        split.apply(scan(split.jobs(), NOW));
        let pct = |l: &Ledger| {
            mesimon_core::context::codex_view(l.fill(ticket, base_path).unwrap()).unwrap().pct
        };
        assert_eq!(pct(&split), Some(30));
        assert_eq!(split.current_rollout(ticket, base_path), second.to_str().unwrap());
        save(&paths, &split).unwrap();

        std::fs::write(&third, format!("{}\n{c}\n", head(12))).unwrap();
        // Touching an old file must not move the scan boundary behind the newer header.
        std::fs::File::options()
            .write(true)
            .open(&base)
            .unwrap()
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
            .unwrap();
        let mut split = load_or_recover(&paths).0;
        split.learn(ticket, third.to_str().unwrap(), Reader::Codex, false);
        split.apply(scan(split.jobs(), NOW));
        assert_eq!(pct(&split), Some(50));
        assert_eq!(split.current_rollout(ticket, base_path), third.to_str().unwrap());

        std::fs::write(&whole, format!("{model}\n{a}\n{a}\n{b}\n{c}\n")).unwrap();
        let mut unsplit = Ledger::default();
        unsplit.learn(ticket, whole.to_str().unwrap(), Reader::Codex, false);
        unsplit.apply(scan(unsplit.jobs(), NOW));
        assert_eq!(split.tickets[&ticket].hours, unsplit.tickets[&ticket].hours);
        assert_eq!(split.account(ticket, NOW), unsplit.account(ticket, NOW));
        assert_eq!(split.account(ticket, NOW).unwrap().0.tokens, 955);
        assert_eq!(split.tickets[&ticket].hours.len(), 3);
        assert_eq!(split.fill(ticket, base_path), unsplit.fill(ticket, whole.to_str().unwrap()));

        save(&paths, &split).unwrap();
        let mut reopened = load_or_recover(&paths).0;
        assert!(!reopened.apply(scan(reopened.jobs(), NOW)));
        assert_eq!(reopened.tickets, split.tickets);

        // A resume may initially name the newest file. A fresh ledger still
        // reads its predecessors first and books the same three hours.
        let mut resumed = Ledger::default();
        resumed.learn(ticket, third.to_str().unwrap(), Reader::Codex, false);
        resumed.apply(scan(resumed.jobs(), NOW));
        assert_eq!(resumed.tickets[&ticket].hours, split.tickets[&ticket].hours);
    }

    fn at(hour: u32) -> String {
        format!("2026-10-01T{hour:02}:00:00Z")
    }

    fn codex_cost_rollout(path: &Path, hour: u32, input: u64) {
        let head = serde_json::json!({"timestamp":at(hour), "type":"session_meta",
            "payload":{"id":"thread", "cwd":path.parent().unwrap()}});
        let count = serde_json::json!({"timestamp":at(hour), "type":"event_msg",
            "payload":{"type":"token_count", "info":{"total_token_usage":{"input_tokens":input}}}});
        std::fs::write(path, format!("{head}\n{count}\n")).unwrap();
    }

    #[test]
    fn codex_a_later_anchor_reuses_its_already_scanned_predecessor() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("rollout-base-thread.jsonl");
        // A directly learned path can discover the base without itself
        // matching the filename filter in the base's directory walk.
        let next = dir.path().join("selected-thread_segment.jsonl");
        codex_cost_rollout(&base, 10, 100);
        codex_cost_rollout(&next, 11, 200);
        let ticket = ulid::Ulid::new();
        let mut ledger = Ledger::default();
        ledger.learn(ticket, base.to_str().unwrap(), Reader::Codex, false);
        ledger.learn(ticket, next.to_str().unwrap(), Reader::Codex, false);
        ledger.apply(scan(ledger.jobs(), NOW));
        assert_eq!(ledger.account(ticket, NOW).unwrap().0.tokens, 200);
        assert!(!ledger.apply(scan(ledger.jobs(), NOW)));
    }

    #[test]
    fn codex_a_partial_predecessor_line_does_not_block_its_successor() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("rollout-base-thread.jsonl");
        let next = dir.path().join("rollout-next-thread_segment.jsonl");
        codex_cost_rollout(&base, 10, 100);
        let complete = base.metadata().unwrap().len();
        append(&base, r#"{"type":"event_msg","payload": {"#);
        codex_cost_rollout(&next, 11, 200);
        let ticket = ulid::Ulid::new();
        let mut ledger = Ledger::default();
        ledger.learn(ticket, base.to_str().unwrap(), Reader::Codex, false);
        ledger.apply(scan(ledger.jobs(), NOW));
        assert_eq!(ledger.account(ticket, NOW).unwrap().0.tokens, 200);
        assert_eq!(ledger.tickets[&ticket].conversations[base.to_str().unwrap()].offset, complete);
        assert_eq!(ledger.current_rollout(ticket, base.to_str().unwrap()), next.to_str().unwrap());
        assert!(!ledger.apply(scan(ledger.jobs(), NOW)));
    }

    #[test]
    fn codex_legacy_resume_cursor_moves_its_opening_overlap_back_to_the_base_hours() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("rollout-base-thread.jsonl");
        let next = dir.path().join("rollout-next-thread_segment.jsonl");
        let write = |path, hour, input, output| {
            std::fs::write(path, format!("{}\n{}\n{}\n",
                serde_json::json!({"timestamp":at(hour), "type":"session_meta",
                    "payload":{"id":"thread", "cwd":dir.path()}}),
                r#"{"type":"turn_context","payload":{"model":"gpt-6-astra"}}"#,
                serde_json::json!({"timestamp":at(hour), "type":"event_msg", "payload":{
                    "type":"token_count", "info":{"total_token_usage":{"input_tokens":input, "output_tokens":output}}}}),
            )).unwrap();
        };
        write(&next, 11, 200, 15);
        let ticket = ulid::Ulid::new();
        let mut ledger = Ledger::default();
        ledger.learn(ticket, next.to_str().unwrap(), Reader::Codex, false);
        // Same persisted cursor and hours as an older daemon that saw only a resume.
        ledger.apply(scan(ledger.jobs(), NOW));
        assert_eq!(ledger.account(ticket, NOW).unwrap().0.tokens, 215);
        write(&base, 10, 100, 10);
        ledger.apply(scan(ledger.jobs(), NOW));
        let hours = &ledger.tickets[&ticket].hours;
        let hour = |h| mesimon_core::usage::rfc3339_ms(&at(h)).unwrap() / 3_600_000;
        assert_eq!(hours[&hour(10)]["gpt-6-astra"].total(), 110);
        assert_eq!(hours[&hour(11)]["gpt-6-astra"].total(), 105);
        let bytes = serde_json::to_vec(&ledger).unwrap();
        let mut reopened: Ledger = serde_json::from_slice(&bytes).unwrap();
        assert!(!reopened.apply(scan(reopened.jobs(), NOW)));
        assert_eq!(reopened.tickets, ledger.tickets);
    }

    #[test]
    fn codex_legacy_cursor_past_the_header_inherits_totals_before_its_first_report() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("rollout-base-thread.jsonl");
        let next = dir.path().join("rollout-next-thread_segment.jsonl");
        let head = |hour| {
            serde_json::json!({"timestamp":at(hour), "type":"session_meta",
            "payload":{"id":"thread", "cwd":dir.path()}})
        };
        let count = |hour, input| {
            serde_json::json!({"timestamp":at(hour), "type":"event_msg",
            "payload":{"type":"token_count", "info":{"total_token_usage":{"input_tokens":input}}}})
        };
        std::fs::write(&next, format!("{}\n", head(11))).unwrap();
        let ticket = ulid::Ulid::new();
        let mut ledger = Ledger::default();
        ledger.learn(ticket, next.to_str().unwrap(), Reader::Codex, false);
        ledger.apply(scan(ledger.jobs(), NOW));
        assert!(ledger.account(ticket, NOW).is_none());

        std::fs::write(&base, format!("{}\n{}\n", head(10), count(10, 100))).unwrap();
        ledger.apply(scan(ledger.jobs(), NOW));
        append(&next, &format!("{}\n", count(11, 200)));
        ledger.apply(scan(ledger.jobs(), NOW));
        assert_eq!(ledger.account(ticket, NOW).unwrap().0.tokens, 200);
        let hours = &ledger.tickets[&ticket].hours;
        let hour = |h| mesimon_core::usage::rfc3339_ms(&at(h)).unwrap() / 3_600_000;
        assert_eq!(hours.len(), 2);
        assert_eq!(hours[&hour(10)]["codex"].input, 100);
        assert_eq!(hours[&hour(11)]["codex"].input, 100);
    }

    fn append(path: &Path, text: &str) {
        use std::io::Write as _;
        let mut f = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        f.write_all(text.as_bytes()).unwrap();
    }

    /// One Claude reply line whose input is `fill` tokens, split the way
    /// Claude Code writes it.
    fn fill_line(id: &str, fill: u64, sidechain: bool) -> String {
        format!(
            r#"{{"type":"assistant","isSidechain":{sidechain},"requestId":"r","timestamp":"2026-10-01T16:04:00.000Z","message":{{"id":"{id}","model":"claude-opus-5-5","usage":{{"input_tokens":2,"cache_read_input_tokens":{},"cache_creation_input_tokens":10,"cache_creation":{{"ephemeral_1h_input_tokens":10}},"output_tokens":5}}}}}}"#,
            fill - 12
        )
    }

    /// T-969: a pass keeps what each transcript last said about its
    /// conversation's size. The last main-chain reply's input is the
    /// reading; a subagent's message, in the session's transcript or in its
    /// own, is not; a compaction marks it until the next reply, and the
    /// auto-compaction's empty replies do not clear the mark. Codex's
    /// reading is its last request's input with the window it names, and
    /// its compaction marks it the same way.
    #[test]
    fn a_pass_keeps_the_last_reading_of_a_conversation_and_its_compactions() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("abc.jsonl");
        let compact = r#"{"isSidechain":false,"type":"system","subtype":"compact_boundary","compactMetadata":{"trigger":"auto","preTokens":966557,"postTokens":48532}}"#;
        let empty = r#"{"type":"assistant","isSidechain":false,"message":{"id":"z","model":"claude-opus-5-5","usage":{"input_tokens":0,"output_tokens":0}}}"#;
        std::fs::write(
            &main,
            format!("{}\n{}\n", fill_line("m1", 500_000, false), fill_line("s1", 9_000, true)),
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("abc/subagents")).unwrap();
        let sub = dir.path().join("abc/subagents/agent-1.jsonl");
        std::fs::write(&sub, format!("{}\n", fill_line("a1", 7_000, false))).unwrap();
        let t = ulid::Ulid::new();
        let path = main.display().to_string();
        let mut ledger = Ledger::default();
        ledger.learn(t, &path, Reader::Claude, false);
        assert!(ledger.fill(t, &path).is_none(), "nothing read yet");
        ledger.apply(scan(ledger.jobs(), NOW));
        let fill = ledger.fill(t, &path).unwrap();
        assert_eq!(
            (fill.tokens, fill.model.as_str(), fill.compacted),
            (500_000, "claude-opus-5-5", false)
        );
        assert!(ledger.fill(t, &sub.display().to_string()).is_none(), "a subagent's is no reading");
        append(&main, &format!("{compact}\n{empty}\n"));
        ledger.apply(scan(ledger.jobs(), NOW));
        let fill = ledger.fill(t, &path).unwrap();
        assert!(fill.compacted, "{fill:?}");
        assert_eq!(fill.tokens, 500_000, "the reading before it is kept, and not said");
        append(&main, &format!("{}\n", fill_line("m2", 90_000, false)));
        ledger.apply(scan(ledger.jobs(), NOW));
        let fill = ledger.fill(t, &path).unwrap();
        assert_eq!((fill.tokens, fill.compacted), (90_000, false));

        let rollout = dir.path().join("rollout.jsonl");
        let tc = |input: u64| {
            format!(
                r#"{{"timestamp":"2026-10-01T16:01:00Z","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{input},"cached_input_tokens":0,"output_tokens":10}},"last_token_usage":{{"input_tokens":{input},"output_tokens":10}},"model_context_window":258400}}}}}}"#
            )
        };
        std::fs::write(
            &rollout,
            format!(
                "{}\n{}\n",
                r#"{"timestamp":"2026-10-01T16:00:00Z","type":"turn_context","payload":{"model":"gpt-6-astra"}}"#,
                tc(244_733)
            ),
        )
        .unwrap();
        let x = ulid::Ulid::new();
        let rpath = rollout.display().to_string();
        ledger.learn(x, &rpath, Reader::Codex, false);
        ledger.apply(scan(ledger.jobs(), NOW));
        let fill = ledger.fill(x, &rpath).unwrap();
        assert_eq!(
            (fill.tokens, fill.window, fill.model.as_str()),
            (244_733, Some(258_400), "gpt-6-astra")
        );
        let compacted =
            r#"{"timestamp":"2026-10-01T16:02:00Z","type":"compacted","payload":{"message":""}}"#;
        append(&rollout, &format!("{compacted}\n{}\n", tc(0)));
        ledger.apply(scan(ledger.jobs(), NOW));
        let fill = ledger.fill(x, &rpath).unwrap();
        assert!(fill.compacted && fill.window == Some(258_400), "{fill:?}");
        append(&rollout, &format!("{}\n", tc(24_769)));
        ledger.apply(scan(ledger.jobs(), NOW));
        assert_eq!(ledger.fill(x, &rpath).unwrap().tokens, 24_769);
        assert!(!ledger.fill(x, &rpath).unwrap().compacted);
        // The thread moves to a model whose lines name no window: its
        // reading carries none, never the last model's (round 1), and so
        // gives no view; a line that names one again gives one.
        let bare = r#"{"timestamp":"2026-10-01T16:03:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":30000,"cached_input_tokens":0,"output_tokens":20},"last_token_usage":{"input_tokens":30000,"output_tokens":10}}}}"#;
        let custom = r#"{"timestamp":"2026-10-01T16:03:00Z","type":"turn_context","payload":{"model":"my-own-model"}}"#;
        append(&rollout, &format!("{custom}\n{bare}\n"));
        ledger.apply(scan(ledger.jobs(), NOW));
        let fill = ledger.fill(x, &rpath).unwrap();
        assert_eq!((fill.tokens, fill.window, fill.model.as_str()), (30_000, None, "my-own-model"));
        assert!(mesimon_core::context::codex_view(fill).is_none(), "no window, no reading");
        append(
            &rollout,
            &format!(
                "{}\n{}\n",
                r#"{"timestamp":"2026-10-01T16:04:00Z","type":"turn_context","payload":{"model":"gpt-6-astra"}}"#,
                tc(40_000)
            ),
        );
        ledger.apply(scan(ledger.jobs(), NOW));
        let fill = ledger.fill(x, &rpath).unwrap();
        assert_eq!((fill.tokens, fill.window), (40_000, Some(258_400)));
        assert_eq!(mesimon_core::context::codex_view(fill).unwrap().pct, Some(15));
        // The account by kind is the hours' sum, as the card's figure is.
        let (c, kinds) = ledger.account(t, NOW).unwrap();
        assert_eq!(c.tokens, kinds.total());
        assert_eq!((kinds.input, kinds.write_1h), (2 * 4, 10 * 4), "four replies counted");
        assert!(ledger.account(ulid::Ulid::new(), NOW).is_none());
    }

    /// T-969, round 1: a cursor from before readings were kept, sitting at
    /// its transcript's end, is searched once for the last reading its
    /// lines leave, a compaction after it included; nothing is counted
    /// again, and the next pass reads nothing.
    #[test]
    fn a_cursor_from_before_readings_gets_its_last_one_and_counts_nothing_again() {
        let dir = tempfile::tempdir().unwrap();
        let idle = dir.path().join("idle.jsonl");
        let compacted = dir.path().join("compacted.jsonl");
        std::fs::write(
            &idle,
            format!("{}\n{}\n", fill_line("m1", 300_000, false), fill_line("m2", 640_000, false)),
        )
        .unwrap();
        let boundary = r#"{"isSidechain":false,"type":"system","subtype":"compact_boundary","compactMetadata":{"trigger":"manual"}}"#;
        std::fs::write(&compacted, format!("{}\n{boundary}\n", fill_line("c1", 700_000, false)))
            .unwrap();
        let rollout = dir.path().join("rollout.jsonl");
        std::fs::write(
            &rollout,
            concat!(
                r#"{"timestamp":"2026-10-01T16:00:00Z","type":"turn_context","payload":{"model":"gpt-6-astra"}}"#,
                "\n",
                r#"{"timestamp":"2026-10-01T16:01:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":200000,"cached_input_tokens":0,"output_tokens":10},"last_token_usage":{"input_tokens":200000,"output_tokens":10},"model_context_window":258400}}}"#,
                "\n"
            ),
        )
        .unwrap();
        let t = ulid::Ulid::new();
        let mut ledger = Ledger::default();
        for p in [&idle, &compacted] {
            ledger.learn(t, &p.display().to_string(), Reader::Claude, false);
        }
        ledger.learn(t, &rollout.display().to_string(), Reader::Codex, false);
        ledger.apply(scan(ledger.jobs(), NOW));
        // As a build before T-969 left them: read to the end, no reading.
        for c in Arc::make_mut(ledger.tickets.get_mut(&t).unwrap()).conversations.values_mut() {
            let c = Arc::make_mut(c);
            c.fill = None;
            c.fill_seen = false;
        }
        let before = ledger.tickets[&t].hours.clone();
        let offsets: Vec<u64> =
            ledger.tickets[&t].conversations.values().map(|c| c.offset).collect();
        ledger.apply(scan(ledger.jobs(), NOW));
        let ip = idle.display().to_string();
        let cp = compacted.display().to_string();
        let fill = ledger.fill(t, &ip).unwrap();
        assert_eq!((fill.tokens, fill.compacted), (640_000, false));
        let fill = ledger.fill(t, &cp).unwrap();
        assert_eq!((fill.tokens, fill.compacted), (700_000, true));
        let fill = ledger.fill(t, &rollout.display().to_string()).unwrap();
        assert_eq!(
            (fill.tokens, fill.window, fill.model.as_str()),
            (200_000, Some(258_400), "gpt-6-astra")
        );
        assert_eq!(ledger.tickets[&t].hours, before, "no token counted twice");
        let after: Vec<u64> = ledger.tickets[&t].conversations.values().map(|c| c.offset).collect();
        assert_eq!(after, offsets, "the accounting cursor stays where it was");
        assert!(scan(ledger.jobs(), NOW).is_empty(), "searched once");
    }
}
