//! The crown's ask to another ticket's agent, as one record (T-938).
//!
//! T-930's worker was sent `ask_agent` with `deliver: now` on the mod road.
//! Claude Code holds a plugin's `submit` until the running turn ends, which
//! was an hour away; the receipt said `sent_now`, `get_ticket` said nothing,
//! and the crown's resend with `immediately` put a second copy in. The
//! receipt named the road the handler chose, not what the agent had.
//!
//! So each ticket keeps the crown's last ask as one record, which the
//! receipt and `get_ticket`'s `asked` both read, in one word:
//!
//! - **queued** — on the board's queue; a new ask replaces it;
//! - **sent** — the dispatch went through (the paste into the pane, the
//!   frame into the mod's outbox), and no edge of the agent's has named
//!   these words yet;
//! - **handed** — a receipt of the agent's that names these words: the
//!   mod's `entered` for their frame, from the seat and live pane it went
//!   to, a counted Codex steer or launch, or a prompt hook with the ask's
//!   words, including a Claude paste;
//! - **taken** — the turn these words started, or were handed into, has
//!   ended (T-1281: a steer handed into a running turn read `handed` for
//!   good). The wake at that end keeps the turn's own word, `handed` for
//!   words that did not start it, and an end, normal or not, says nothing
//!   of whether the work succeeded;
//! - **dropped** — a refusal or a cancellation confirmed before the agent
//!   had them, and by whom: a person's take-back or replacement, the
//!   board's seat gone, or the mod's own `refused`, `dropped` or `rejected`;
//! - **unknown** — an effect the board cannot read: keys that failed after
//!   the words were in the box (a paste whose Enter failed included), a mod
//!   frame never acknowledged or reported in a word the board does not
//!   read, a pane replaced or gone under the words, a restart. Never
//!   resent.
//!
//! A second ask with `deliver: idle` is refused while the first reads
//! `sent` or `handed` (`blocks`), so a resend never puts in a second copy
//! behind the board's back. It lifts only at an edge the board saw:
//! `taken`, `dropped`, `unknown`, or the end of the turn the words went
//! into, for words that did not start a turn of their own; a mod `submit`
//! always starts its own. Without a request key a lost receipt, or a retry
//! after a restart, can still run twice: the rule refuses a second ask while
//! the first is out, and claims no more.
//!
//! **A steer goes beside it (T-974).** `now` or `immediately` to a working
//! agent the crown may send to is a person's send-now made on the crown's
//! say-so, and a person's is not refused for words still out: it is
//! admitted, a record of its own beside the one still out, and replaces
//! nothing. So a ticket holds a list, oldest first: the latest is what
//! `asked` reads, the others ride it as `earlier`, each with its own word,
//! and every receipt finds its record by id. The turn running keeps the ask
//! that rode it (`keeps_turn`): a steer's mark never takes the turn from
//! the ask still out on it, so that turn's end speaks of the first.
//!
//! `crown.json` keeps the asks still out (`KeptAsk`, T-974): a restart
//! brings each back at its own word, fenced by the seat, pane and frame it
//! went to, and the restart's look owns its next end. An ask a turn rode
//! but no kept record names (a ledger an older build wrote) comes back
//! `unknown`, as before. A queued identity survives without its words:
//! the first restart drops it and owes the sending crown one wake.
//!
//! **A person's Esc does not drop the words (T-1025).** Claude Code holds a
//! mod's `submit` behind the running turn, and the person's interrupt
//! clears that queue: the mod reports the frame `dropped`, "the prompt was
//! removed from the queue before it ran" (2.1.310), before the agent had
//! the words. The record keeps the words (`text`) for exactly that: the
//! ask goes back to `queued`, once (`again`), on the board's own queue, and
//! the agent's idle sends it as a new ask is sent, by the queue's every
//! guard (a person at the pane, a draft in the box, a question up). A
//! second removal, a refusal in any other words, or a person's prompt ahead
//! of the queued words drops it as before. The person's interrupt is also
//! the end of the turn the ask rode, whatever confidence the board read it
//! at (`crownwake::turn_ended`): a `handed` ask that blocked the crown's
//! next ask until a later end read `taken` at the Esc.
//!
//! **A prompt hook that carries the words hands them (T-1025).** Claude
//! Code's `UserPromptSubmit` and agy's first `PreInvocation` name the
//! prompt's text. A match with the crown's words is the agent's receipt
//! of the ask (`ack_edge`): the ask reads `handed`, and its turn's end `taken`.
//! Other words in the hook (a person's own prompt) still mark the turn and
//! hand nothing, as T-938 had it.

use super::*;
use crownwake::Said;
use serde::{Deserialize, Serialize};

/// A delivered Claude command can outlive the empty-composer receipt.
pub(super) struct ClaudeCommand {
    seat: SeatKey,
    ask: ulid::Ulid,
    pane: String,
    words: String,
    until: u64,
    manual_compaction: bool,
}

fn claude_maintenance_command(words: &str) -> bool {
    words.trim() == "/clear" || words.split_whitespace().next() == Some("/compact")
}

const CLAUDE_COMMAND_UNCONFIRMED: &str = "Claude did not confirm the command in its pane";

impl Daemon {
    /// Once another input goes to the composer, its command hooks cannot identify the old paste.
    pub(super) fn supersede_claude_command(&mut self, id: uuid::Uuid) {
        if let Some(wait) = self.claude_commands.get_mut(&id) {
            wait.until = 0;
        }
    }

    pub(super) fn track_claude_command(&mut self, session: uuid::Uuid) {
        if self.session_kind(session) != SessionKind::Claude {
            return;
        }
        let Some(o) = self.owed.get(&session).filter(|o| o.screen_acked) else { return };
        let (Some(ask), Some(at)) = (o.ask, o.sent_at) else { return };
        let Some(words) = self
            .crown_ask(o.seat, ask)
            .filter(|a| a.stage == Stage::Sent)
            .and_then(|a| a.text.as_deref())
            .map(str::trim)
        else {
            return;
        };
        if !claude_maintenance_command(words) {
            return;
        }
        let Some(pane) = self.pane_of(session) else { return };
        self.claude_commands.insert(
            session,
            ClaudeCommand {
                seat: o.seat,
                ask,
                pane,
                words: words.into(),
                until: at + INFLIGHT_MS,
                manual_compaction: false,
            },
        );
    }

    pub(super) fn claude_command_hook(
        &mut self,
        id: uuid::Uuid,
        pane: Option<&str>,
        sig: &Signal,
        now: u64,
    ) -> bool {
        let Some(wait) = self.claude_commands.get_mut(&id) else { return false };
        if now >= wait.until {
            return false;
        }
        if matches!(sig, Signal::UserPromptSubmit) && pane.is_none_or(|p| p == wait.pane) {
            wait.until = 0;
            return false;
        }
        if pane != Some(&wait.pane)
            || self.board.session(id).and_then(|r| r.pane_key.as_deref()) != pane
        {
            return false;
        }
        match sig {
            Signal::SessionEnd { kind: EndKind::Clear }
            | Signal::SessionStart { source: attention::StartSource::Clear }
                if wait.words == "/clear" => {}
            Signal::PreCompact { manual: true } if wait.words != "/clear" => {
                if !wait.manual_compaction {
                    wait.manual_compaction = true;
                    wait.until = now + attention::COMPACT_STALE_MS;
                }
                return false;
            }
            Signal::PostCompact { manual: true } if wait.manual_compaction => {}
            Signal::SessionEnd { .. } => return self.interrupt_claude_compaction(id),
            Signal::SessionStart { source } if *source != attention::StartSource::Compact => {
                return self.interrupt_claude_compaction(id);
            }
            _ => return false,
        }
        let Some(wait) = self.claude_commands.remove(&id) else { return false };
        self.take_screen_command(wait.seat, id, wait.ask, &wait.pane, &wait.words)
    }

    pub(super) fn settle_claude_compaction_edge(
        &mut self,
        id: uuid::Uuid,
        decision: &attention::Decision,
    ) -> bool {
        decision.before.compacting
            && !decision.after.compacting
            && self.interrupt_claude_compaction(id)
    }

    pub(super) fn interrupt_claude_compaction(&mut self, id: uuid::Uuid) -> bool {
        if !self.claude_commands.get(&id).is_some_and(|w| w.words != "/clear") {
            return false;
        }
        let Some(wait) = self.claude_commands.remove(&id) else { return false };
        self.crown_ask_lost(wait.seat, Some(wait.ask), CLAUDE_COMMAND_UNCONFIRMED)
    }
}

/// What a second ask is while the first is out (`Daemon::steer`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Steer {
    /// A steer: it passes the ask still out.
    Admits,
    /// A steer but for a turn the board has not seen since its restart.
    Unseen,
    No,
}

/// Where the crown's last ask to a ticket stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    Queued,
    Sent,
    Handed,
    Taken,
    Dropped { by: &'static str, why: String },
    Unknown { why: String },
}

impl Stage {
    pub(super) fn word(&self) -> &'static str {
        match self {
            Stage::Queued => "queued",
            Stage::Sent => "sent",
            Stage::Handed => "handed",
            Stage::Taken => "taken",
            Stage::Dropped { .. } => "dropped",
            Stage::Unknown { .. } => "unknown",
        }
    }
}

/// A bound Codex send-now ask. Only a correlated, pre-write refusal of
/// its steer can move this record to the idle queue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum CodexDelivery {
    Armed,
    Steering(uuid::Uuid),
    Waiting,
    Starting(uuid::Uuid),
    UnconfirmedAfterRestart,
}

#[derive(Clone, Debug)]
pub(super) struct CodexTarget {
    pub generation: u64,
    pub thread: String,
    pub turn: String,
    /// This writer is still waiting for its save callback. Never inferred on restore.
    pub unpublished: Option<uuid::Uuid>,
}

/// One of the crown's asks to a ticket's agent.
#[derive(Clone, Debug)]
pub(super) struct CrownAsk {
    pub(super) id: ulid::Ulid,
    /// The asking ticket.
    pub(super) crown: ulid::Ulid,
    /// The seat the words went to, and its pane then: every callback is
    /// fenced by them.
    pub(super) session: Option<uuid::Uuid>,
    pub(super) pane: Option<String>,
    /// The mod frame the words went down in, when they did.
    pub(super) frame: Option<String>,
    /// That frame is a `submit`: Claude Code holds it to the running turn's
    /// end and runs it as a turn of its own (the T-930 road).
    pub(super) submit: bool,
    /// The words start a turn of their own: sent to an idle or parked
    /// agent, or down the mod as a `submit`.
    pub(super) own_turn: bool,
    /// Enter queued these words inside a running agy seat for a later turn.
    pub(super) agy_queued: bool,
    /// The turn the words went into has ended: no longer a block.
    pub(super) released: bool,
    /// The words, as the crown gave them, kept for the one re-send after
    /// the engine removed them at a person's interrupt (T-1025), and for
    /// the prompt hook that names them. Never fed, never shown.
    pub(super) text: Option<String>,
    /// The Codex turn that started on the board's Enter for `/compact`.
    compact_turn: Option<String>,
    /// Already put back on the queue once after such a removal: a second
    /// removal drops it.
    pub(super) again: bool,
    pub(super) codex: Option<CodexDelivery>,
    pub(super) target: Option<CodexTarget>,
    pub(super) stage: Stage,
    pub(super) since_ms: u64,
}

impl CrownAsk {
    pub(super) fn queued(crown: ulid::Ulid, now: u64) -> Self {
        CrownAsk {
            id: ulid::Ulid::new(),
            crown,
            session: None,
            pane: None,
            frame: None,
            submit: false,
            own_turn: false,
            agy_queued: false,
            released: false,
            text: None,
            compact_turn: None,
            again: false,
            codex: None,
            target: None,
            stage: Stage::Queued,
            since_ms: now,
        }
    }

    fn set(&mut self, stage: Stage, now: u64) {
        if !matches!(stage, Stage::Sent | Stage::Queued) {
            self.codex = None;
            self.target = None;
        }
        self.stage = stage;
        self.since_ms = now;
    }

    /// Out with the agent and not yet settled: a second ask would be a
    /// second copy.
    pub(super) fn blocks(&self) -> bool {
        matches!(self.stage, Stage::Sent | Stage::Handed) && !self.released
    }

    fn agy_queued_command(&self) -> bool {
        self.agy_queued
            && matches!(self.text.as_deref().map(str::trim), Some("/clear" | "/compact"))
    }

    pub(super) fn view(&self, now: u64) -> mesimon_core::command::AgentAskedView {
        let (by, why) = match &self.stage {
            Stage::Dropped { by, why } => ((*by).to_string(), why.clone()),
            Stage::Unknown { why } => (String::new(), why.clone()),
            Stage::Queued if self.codex == Some(CodexDelivery::Waiting) => {
                (String::new(), super::codex_retry::TURN_MISSED.into())
            }
            Stage::Queued if self.again => (String::new(), REQUEUED_WHY.to_string()),
            _ => (String::new(), String::new()),
        };
        mesimon_core::command::AgentAskedView {
            released: self.released && self.stage == Stage::Sent,
            status: self.stage.word().into(),
            by,
            since_secs: Some(now.saturating_sub(self.since_ms) / 1000),
            ask: self.id.to_string(),
            why,
            earlier: Vec::new(),
        }
    }

    /// The refusal a second ask meets while this one is out.
    pub(super) fn refusal(&self, who: &str, now: u64) -> String {
        let secs = now.saturating_sub(self.since_ms) / 1000;
        let (wait, lifts) = if self.submit {
            (
                "Claude Code runs a plugin's prompt when the running turn ends",
                "the turn it starts ends",
            )
        } else {
            ("the turn it went into has not ended", "that turn ends")
        };
        format!(
            "{who} has ask {} ({}, {secs}s): {wait}. A second ask is refused while the \
             first is out, until {lifts} or get_ticket's asked reads taken, dropped or unknown.",
            self.id,
            self.stage.word(),
        )
    }

    /// A steer's refusal at a turn the board has not seen running since
    /// it restarted (T-1282). The first ask's own wait is not the reason:
    /// before the restart the same steer went in beside it.
    pub(super) fn unseen_refusal(&self, who: &str, now: u64) -> String {
        let secs = now.saturating_sub(self.since_ms) / 1000;
        format!(
            "{who} has ask {} ({}, {secs}s) out, and the board has not seen its turn \
             running since the board restarted: deliver now or immediately passes an ask still \
             out only into a turn the board has seen running. The agent's next tool step shows \
             it.",
            self.id,
            self.stage.word(),
        )
    }
}

/// What a restored ledger's ask comes back as (T-938): its turn was kept,
/// what became of it was not.
pub(super) const RESTORED_WHY: &str =
    "an earlier crown ask is recorded; its outcome was not retained";

/// Why an ask reads `queued` a second time (T-1025): Claude Code removed
/// the held prompt from its queue at a person's interrupt, before the agent
/// had it, and the board's queue sends it again at the agent's idle.
pub(super) const REQUEUED_WHY: &str = "Claude Code removed the prompt from its queue at a \
                                      person's interrupt, before the agent had it; the words \
                                      wait on the board's queue and go again at the agent's idle";

/// Claude Code's own words for a held prompt its queue lost (2.1.310,
/// T-1025): "the prompt was removed from the queue before it ran". A
/// person's Esc clears the queue; so does a `/clear` or an exit, which the
/// seat's own edges say.
pub(super) fn removed_from_queue(reason: &str) -> bool {
    let r = reason.to_ascii_lowercase();
    r.contains("removed") && r.contains("queue")
}

const RESTART_DROP: &str = "the board restarted before sending the words";

/// An outstanding ask or the receipt of an unsent ask lost at restart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct KeptAsk {
    /// T-2004: true while queued, false once the restart reported the drop.
    /// Absent for dispatched asks and old ledgers. An older reader treats
    /// an ordinary queued identity as sent, then settles it unknown and wakes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) queued: Option<bool>,
    pub(super) id: ulid::Ulid,
    pub(super) crown: ulid::Ulid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) session: Option<uuid::Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) pane: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) frame: Option<String>,
    #[serde(default)]
    pub(super) submit: bool,
    #[serde(default)]
    pub(super) own_turn: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) agy_queued: bool,
    #[serde(default)]
    pub(super) released: bool,
    #[serde(default)]
    pub(super) handed: bool,
    #[serde(default)]
    pub(super) since_ms: u64,
    /// The words (T-1025), so a removal after a restart still re-sends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) compact_turn: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) again: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) codex: Option<CodexDelivery>,
}

impl KeptAsk {
    /// The record as the ledger keeps it, if it is out.
    pub(super) fn of(a: &CrownAsk) -> Option<KeptAsk> {
        let queued = match &a.stage {
            Stage::Queued => Some(true),
            Stage::Sent if a.codex == Some(CodexDelivery::Armed) => Some(true),
            Stage::Dropped { by: "board", why } if why == RESTART_DROP => Some(false),
            Stage::Unknown { .. } if a.codex == Some(CodexDelivery::UnconfirmedAfterRestart) => {
                None
            }
            Stage::Sent | Stage::Handed => None,
            _ => return None,
        };
        Some(KeptAsk {
            queued,
            id: a.id,
            crown: a.crown,
            session: a.session,
            pane: a.pane.clone(),
            frame: a.frame.clone(),
            submit: a.submit,
            own_turn: a.own_turn,
            agy_queued: a.agy_queued,
            released: a.released,
            handed: a.stage == Stage::Handed,
            since_ms: a.since_ms,
            // Even a requeued Claude submit or Codex retry is memory-only.
            text: if queued.is_some() { None } else { a.text.clone() },
            compact_turn: a.compact_turn.clone(),
            again: a.again,
            codex: a.codex.clone(),
        })
    }

    /// Old ledgers identified unsent Codex retries only by their phase.
    pub(super) fn unsent(&self) -> Option<bool> {
        self.queued.or_else(|| {
            matches!(self.codex, Some(CodexDelivery::Waiting | CodexDelivery::Armed))
                .then_some(true)
        })
    }

    /// The record back, at the word it was kept at.
    pub(super) fn record(self) -> CrownAsk {
        let unsent = self.unsent().is_some();
        CrownAsk {
            id: self.id,
            crown: self.crown,
            session: self.session,
            pane: self.pane,
            frame: self.frame,
            submit: self.submit,
            own_turn: self.own_turn,
            agy_queued: self.agy_queued,
            released: self.released,
            text: if unsent { None } else { self.text },
            compact_turn: self.compact_turn,
            again: self.again,
            stage: if unsent {
                Stage::Dropped { by: "board", why: RESTART_DROP.into() }
            } else if self.codex == Some(CodexDelivery::UnconfirmedAfterRestart) {
                Stage::Unknown { why: super::codex_retry::HANDOVER_UNKNOWN.into() }
            } else if self.handed {
                Stage::Handed
            } else {
                Stage::Sent
            },
            target: None,
            codex: self.codex,
            since_ms: self.since_ms,
        }
    }
}

impl Daemon {
    /// The crown's ask `ask` on `target`, while the board holds it.
    pub(super) fn crown_ask(&self, target: SeatKey, ask: ulid::Ulid) -> Option<&CrownAsk> {
        self.crown_asks.get(target)?.iter().find(|a| a.id == ask)
    }

    /// The crown's ask `ask` on `target`, while the board holds it.
    pub(super) fn crown_ask_mut(
        &mut self,
        target: SeatKey,
        ask: ulid::Ulid,
    ) -> Option<&mut CrownAsk> {
        self.crown_asks.get_mut(target)?.iter_mut().find(|a| a.id == ask)
    }

    /// The ticket's latest ask.
    fn crown_ask_latest(&mut self, target: SeatKey) -> Option<&mut CrownAsk> {
        self.crown_asks.get_mut(target)?.last_mut()
    }

    /// The one ask `keep` picks, with its ticket: read first, so a miss
    /// leaves the ledger unmarked.
    fn crown_ask_find_mut(
        &mut self,
        keep: impl Fn(&CrownAsk) -> bool,
    ) -> Option<(SeatKey, &mut CrownAsk)> {
        let target = self.all_crown_asks().find(|(_, a)| keep(a)).map(|(t, _)| t)?;
        let a = self.crown_asks.get_mut(target)?.iter_mut().find(|a| keep(a))?;
        Some((target, a))
    }

    /// The record `ask` fences, or with `None` the ticket's latest.
    fn crown_ask_pick(
        &mut self,
        target: SeatKey,
        ask: Option<ulid::Ulid>,
    ) -> Option<&mut CrownAsk> {
        match ask {
            Some(id) => self.crown_ask_mut(target, id),
            None => self.crown_ask_latest(target),
        }
    }

    /// Every ask the board holds, with its ticket.
    fn all_crown_asks(&self) -> impl Iterator<Item = (SeatKey, &CrownAsk)> {
        self.crown_asks.iter().flat_map(|(t, list)| list.iter().map(move |a| (*t, a)))
    }

    /// A new ask parked on the board: the latest from here. One still out
    /// stays beside it (a steer's, T-974); one settled or replaced on the
    /// queue goes.
    pub(super) fn crown_ask_queued(&mut self, target: SeatKey, crown: ulid::Ulid) {
        let board = &self.board;
        self.crown_asks.retain(|t, _| board.ticket(t.ticket).is_some());
        let list = self.crown_asks.entry(target).or_default();
        list.retain(|a| a.blocks() || (a.stage == Stage::Sent && a.codex.is_some()));
        list.push(CrownAsk::queued(crown, now_ms()));
    }

    /// A record `take_queued` took, put back as it was (T-958).
    pub(super) fn crown_ask_restore(&mut self, target: SeatKey, ask: CrownAsk) {
        let list = self.crown_asks.entry(target).or_default();
        match list.iter_mut().find(|a| a.id == ask.id) {
            Some(a) => *a = ask,
            None => list.push(ask),
        }
    }

    /// The ticket's latest ask, as `take_queued` keeps it to put back.
    pub(super) fn crown_ask_latest_clone(&self, target: SeatKey) -> Option<CrownAsk> {
        self.crown_asks.get(target).and_then(|l| l.last()).cloned()
    }

    /// The queued words were dispatched: into `session`'s pane, down its
    /// mod, or parked on its wake. `working` is whether its agent was in a
    /// turn just before; `text` the words as the crown gave them (T-1025),
    /// kept on the record for the one re-send after a removal and for the
    /// prompt hook that names them. The owed entry the dispatch made
    /// carries the ask from here, so only its own ack hands it.
    pub(super) fn crown_ask_sent(
        &mut self,
        target: SeatKey,
        session: uuid::Uuid,
        working: bool,
        text: Option<String>,
    ) {
        let owed = self.owed.get(&session).filter(|o| o.ticket == target.ticket);
        let agy_queued = owed.is_some_and(|o| o.agy_queued);
        let frame = owed.and_then(|o| o.frame.clone());
        let submit = owed.is_some_and(|o| o.frame.is_some() && o.fill.is_none());
        // A parked seat's pane is the one its wake makes: bound when its
        // frame is dispatched there (`crown_ask_framed`), or for a paste at
        // the first edge of its own that names it (`bind_pane`), never the
        // pane it slept in.
        let pane = self.pane_of(session);
        let Some(ask) = self.crown_ask_latest(target).filter(|a| a.stage == Stage::Queued) else {
            return;
        };
        let counted = ask.codex == Some(CodexDelivery::Waiting);
        if counted {
            // A manual send consumes the queue entry by the ordinary road.
            // The automatic drain binds its new Start id at dispatch.
            ask.codex = None;
        }
        ask.session = Some(session);
        ask.pane = pane;
        ask.frame = frame.clone();
        ask.submit = submit;
        ask.own_turn = submit || !working;
        ask.agy_queued = agy_queued;
        if text.is_some() {
            ask.text = text;
        }
        ask.set(Stage::Sent, now_ms());
        let id = ask.id;
        let again = ask.again;
        if let Some(o) = self.owed.get_mut(&session).filter(|o| o.ticket == target.ticket) {
            o.ask = Some(id);
        }
        self.track_claude_command(session);
        // Words parked on a wake behind a rebuild (T-278) are this ask's
        // (T-973, round 3): the replay tags it by this id alone.
        if let Some(r) = self
            .pending_resumes
            .iter_mut()
            .find(|r| r.session == session && r.ticket == target.ticket && r.prompt.is_some())
        {
            r.ask = Some(id);
        }
        // Its expectation keeps the receipt that begins its turn (T-973).
        self.expect_dispatched(target, id, session, frame.filter(|_| submit));
        if counted {
            return;
        }
        if let Some(ticket) = self.board.ticket_mut(target.ticket) {
            if again {
                ticket.record_crown_redispatch();
            } else {
                ticket.record_crown_dispatch(now_ms());
            }
            if let Err(e) = store::save_ticket(&self.paths, ticket) {
                self.journal.line(&format!("saving crown ask count: {e:#}"));
            }
        }
        // A wake behind a worktree rebuild parks its words on the resume
        // (T-278), and they are owed when it replays (`crown_ask_retag`).
    }

    /// The session a queued ask's seat sends to, and whether its agent is
    /// in a turn just before the send: words into a running turn do not
    /// start one of their own.
    pub(super) fn ask_seat(&self, seat: &QueuedSeat) -> (Option<uuid::Uuid>, bool) {
        match seat {
            QueuedSeat::Pane(id) => (Some(*id), !self.session_idle(*id)),
            QueuedSeat::Wake(id) => (Some(*id), false),
            QueuedSeat::Start(..) => (None, false),
        }
    }

    /// The crown's queued ask failed at its dispatch: what reached the pane
    /// before the error cannot be read, so it is unknown, never resent.
    pub(super) fn crown_ask_failed(
        &mut self,
        target: SeatKey,
        by: Option<ulid::Ulid>,
        resp: &Response,
    ) {
        if by.is_none() {
            return;
        }
        let why = match resp {
            Response::Err { message } => {
                format!("the dispatch failed: {}", mesimon_core::text::cap_bytes(message, 160))
            }
            _ => "the dispatch failed".to_string(),
        };
        self.crown_ask_lost(target, None, &why);
    }

    /// A wake's words parked again after a rebuild: the owed entry the
    /// replay made is the ask's whose words those are (`ask`, carried on the
    /// resume, T-973 round 3), if its record still waits on that seat; none
    /// chosen by the seat alone, since a person's words may have replaced
    /// the crown's on the resume. `park` made the entry before its paste.
    pub(super) fn crown_ask_retag(
        &mut self,
        target: SeatKey,
        session: uuid::Uuid,
        ask: Option<ulid::Ulid>,
    ) {
        let Some(id) = ask.filter(|id| {
            self.crown_asks.get(target).is_some_and(|l| {
                l.iter()
                    .any(|a| a.id == *id && a.stage == Stage::Sent && a.session == Some(session))
            })
        }) else {
            return;
        };
        if let Some(o) = self.owed.get_mut(&session).filter(|o| o.ask.is_none()) {
            o.ask = Some(id);
        }
        // Its words are parked on the woken pane now: its expectation waits
        // there.
        self.expect_bound(target, id);
    }

    /// A refused `submit` whose words went in by the paste road after a
    /// stop (T-894's road): the ask is on that road now, no frame of the
    /// mod's to wait on, into a stopped agent's box as a turn of its own.
    /// Its release and settle rules are the paste's from here.
    pub(super) fn crown_ask_repasted(&mut self, session: uuid::Uuid, ask: ulid::Ulid) {
        let Some((target, a)) = self.crown_ask_find_mut(|a| {
            a.id == ask && a.stage == Stage::Sent && a.session == Some(session)
        }) else {
            return;
        };
        a.frame = None;
        a.submit = false;
        a.own_turn = true;
        self.expect_dispatched(target, ask, session, None);
    }

    /// The mod reports `frame` removed from Claude Code's queue before it
    /// ran (T-1025, a person's interrupt): the ask it was, found by seat,
    /// frame and live pane, goes back to `queued`, once, and the record
    /// becomes the ticket's latest, for the queue's send to find. The words
    /// come back with the target and the ask's id; `None` for a frame that
    /// is no ask's, an ask already put back once, one whose words were not
    /// kept (a ledger an older build wrote), or one a newer ask of the
    /// crown's has replaced on the queue (the latest reads `queued`): those
    /// drop as before, and the newer ask stays the ticket's latest.
    pub(super) fn crown_ask_removed(
        &mut self,
        session: uuid::Uuid,
        frame: &str,
    ) -> Option<(SeatKey, ulid::Ulid, String)> {
        let (target, id) = self.crown_ask_by_frame(session, frame)?;
        let list = self.crown_asks.get_mut(target)?;
        if list.last().is_some_and(|a| a.stage == Stage::Queued) {
            return None;
        }
        let at = list.iter().position(|a| a.id == id)?;
        let a = &list[at];
        if a.stage != Stage::Sent || a.again {
            return None;
        }
        let text = a.text.clone()?;
        let mut a = list.remove(at);
        a.session = None;
        a.pane = None;
        a.frame = None;
        a.submit = false;
        a.own_turn = false;
        a.released = false;
        a.again = true;
        a.set(Stage::Queued, now_ms());
        list.push(a);
        Some((target, id, text))
    }

    /// The agent's own edge for the words: its turn now carries the ask,
    /// unless another ask still out rides it (`keeps_turn`).
    pub(super) fn crown_ask_handed(&mut self, target: SeatKey, ask: ulid::Ulid) -> bool {
        let Some(a) = self.crown_ask_mut(target, ask).filter(|a| a.stage == Stage::Sent) else {
            return false;
        };
        a.set(Stage::Handed, now_ms());
        let crown = a.crown;
        self.mark_ask_turn(target, TurnAsk::Asked { crown, ask, said: Said::Handed });
        true
    }

    pub(super) fn crown_ask_bind_compact_turn(
        &mut self,
        target: SeatKey,
        ask: ulid::Ulid,
        turn: &str,
    ) {
        if let Some(a) = self.crown_ask_mut(target, ask).filter(|a| {
            a.stage == Stage::Handed
                && a.own_turn
                && a.text.as_deref().map(str::trim) == Some("/compact")
        }) {
            a.compact_turn = Some(turn.into());
        }
    }

    /// Maintenance can answer its own ask without finishing the ticket's work.
    pub(super) fn crown_ask_codex_compacted(
        &mut self,
        target: SeatKey,
        session: uuid::Uuid,
        turn: &str,
    ) -> bool {
        let Some(TurnAsk::Asked { crown, ask, .. }) = self.turn_asks.get(target).copied() else {
            return false;
        };
        let pane = self.pane_of(session);
        let Some(matching) = self.crown_ask_mut(target, ask).filter(|a| {
            a.stage == Stage::Handed
                && a.session == Some(session)
                && a.pane == pane
                && a.compact_turn.as_deref() == Some(turn)
        }) else {
            return false;
        };
        matching.set(Stage::Taken, now_ms());
        self.turn_asks.remove(target);
        self.turns_open.remove(target);
        let answered = TurnAsk::Asked { crown, ask, said: Said::Taken };
        self.probe_turn(
            target,
            super::crownwake::ProbeWhy::Turn { asked: Some(answered), fresh: false, tasks: None },
        );
        true
    }

    /// A new idle conversation from the pane that took /clear. A command
    /// queued inside agy can report after its paste entry expired.
    pub(super) fn observe_agy_clear(&mut self, session: uuid::Uuid, pane: &str) -> bool {
        let Some(seat) = self
            .board
            .session(session)
            .filter(|s| s.kind == SessionKind::Agy && s.pane_key.as_deref() == Some(pane))
        else {
            return false;
        };
        let target = seat.seat_key();
        if let Some(ask) = self.agy_queued_ask(target, session, pane, "/clear") {
            return self.take_screen_command(target, session, ask, pane, "/clear");
        }
        let Some(owed) = self.owed.get_mut(&session).filter(|o| !o.agy_queued) else {
            return false;
        };
        let Some(AgyCommand::Clear { pane: sent_to, switched }) = &mut owed.agy_command else {
            return false;
        };
        if sent_to != pane {
            return false;
        }
        *switched = true;
        self.settle_agy_clear(session)
    }

    /// A staged Enter and the title report can arrive in either order.
    pub(super) fn settle_agy_clear(&mut self, session: uuid::Uuid) -> bool {
        let Some(owed) = self.owed.get(&session).filter(|o| o.sent_at.is_some()) else {
            return false;
        };
        let (Some(ask), Some(AgyCommand::Clear { pane: sent_to, switched: true })) =
            (owed.ask, owed.agy_command.as_ref())
        else {
            return false;
        };
        let Some(pane) = self.pane_of(session).filter(|p| p == sent_to) else {
            return false;
        };
        self.take_screen_command(owed.seat, session, ask, &pane, "/clear")
    }

    /// A crown's `command` the pane ran with no turn of its own (agy's
    /// `/clear`, Codex's `/new`, T-1623): taken, its words settled as the
    /// box's own, and the crown's expectation of a turn answered now.
    pub(super) fn take_screen_command(
        &mut self,
        target: SeatKey,
        session: uuid::Uuid,
        ask: ulid::Ulid,
        pane: &str,
        command: &str,
    ) -> bool {
        let Some(a) = self.crown_ask_mut(target, ask) else {
            return false;
        };
        if a.stage != Stage::Sent
            || a.session != Some(session)
            || a.text.as_deref().map(str::trim) != Some(command)
            || !bind_pane(a, Some(pane))
        {
            return false;
        }
        a.set(Stage::Taken, now_ms());
        let answered = TurnAsk::Asked { crown: a.crown, ask, said: Said::Taken };
        if let Some(owed) = self.owed.get_mut(&session).filter(|o| o.ask == Some(ask)) {
            owed.screen_acked = true;
            let board_prompt = owed.ack.board_authored;
            self.settle_prompt(session, None, board_prompt);
        }
        if self.crown_expects.get(target).is_some_and(|e| e.ask == Some(ask)) {
            self.retire_expect(target);
        }
        self.probe_turn(
            target,
            super::crownwake::ProbeWhy::Turn { asked: Some(answered), fresh: false, tasks: None },
        );
        true
    }

    /// Mark the running turn with a crown ask, unless it already carries
    /// another of this ticket's asks still out (T-974): a steer went into
    /// the turn that ask rode, and that turn's end is the first's.
    fn mark_ask_turn(&mut self, target: SeatKey, mark: TurnAsk) {
        // The words' own receipt begins their expectation (T-973), whichever
        // ask the running turn stays marked with: a steer's is timed from
        // the moment it went in.
        if let TurnAsk::Asked { ask, .. } = mark {
            self.expect_began(target, Some(ask), None, now_ms());
        }
        let list = self.crown_asks.get(target).map(Vec::as_slice).unwrap_or_default();
        if keeps_turn(self.turn_asks.get(target), &mark, list) {
            self.hand_new_ask(target, mark);
        } else {
            self.mark_turn(target, mark);
        }
    }

    /// The owed entry tagged with `ask` was acked: `session`'s prompt hook,
    /// with the prompt's text where the hook carries it (`words`, T-1025),
    /// or a Codex steer counted or turn begun (`ack_edge` decides what it
    /// proves).
    pub(super) fn crown_ask_acked(
        &mut self,
        target: SeatKey,
        session: uuid::Uuid,
        ask: ulid::Ulid,
        words: Option<&str>,
    ) {
        let kind = self.session_kind(session);
        let pane = self.pane_of(session);
        let Some(a) = self.crown_ask_mut(target, ask) else { return };
        if !bind_pane(a, pane.as_deref()) {
            return;
        }
        let crown = a.crown;
        match ack_edge(a, kind, words) {
            AckEdge::Hand => {
                if kind == SessionKind::Agy {
                    // A matching first invocation starts these words' own turn,
                    // even when Enter queued them behind the preceding turn.
                    a.own_turn = true;
                }
                self.crown_ask_handed(target, ask);
            }
            // The empty box does not mark the preceding turn with words
            // waiting inside agy for a turn of their own.
            AckEdge::Mark if a.agy_queued => {}
            AckEdge::Mark => {
                self.mark_ask_turn(target, TurnAsk::Asked { crown, ask, said: Said::Sent });
            }
            AckEdge::Nothing => {}
        }
    }

    /// Only the adapter's accepted lead prompt reaches here. A screen
    /// receipt, a child hook and a later model invocation carry no proof.
    pub(super) fn ack_prompt_hook(
        &mut self,
        ticket: SeatKey,
        session: uuid::Uuid,
        frame: &HookFrame,
    ) -> bool {
        let original = frame.pane.is_some()
            && crate::agents::agy::frame_conversation(frame).is_some_and(|c| {
                self.board.session(session).and_then(|r| r.agy_conversation_id.as_deref())
                    == Some(c)
            });
        let staged = self.owed.get(&session).is_some_and(|o| o.staged_queue.is_some());
        if frame.event != crate::agents::agy::PRE_INVOCATION {
            return !staged && self.ack_owed(session, frame.payload["prompt"].as_str());
        }
        if let (Some(from), Some(current)) = (frame.pane.as_deref(), self.pane_of(session)) {
            if from != current {
                return false;
            }
        }
        let words = (frame.payload["invocationNum"].as_u64() == Some(0))
            .then(|| frame.payload["lastUserInput"].as_str())
            .flatten();
        // A preceding turn may have outlived the paste entry. A later
        // delivery can already own that entry when the queued command runs.
        if let Some(ask) = words
            .filter(|w| original && w.trim() == "/compact")
            .and_then(|w| self.agy_queued_ask(ticket, session, frame.pane.as_deref()?, w))
        {
            self.crown_ask_acked(ticket, session, ask, words);
            if self.owed.get(&session).is_some_and(|o| o.ask == Some(ask)) {
                self.ack_owed(session, words);
            }
            return true;
        }
        if let Some(o) = self.owed.get(&session).filter(|o| o.awaits_agy_command()) {
            // The clear's title is its receipt. The compact's can only
            // be the first native invocation that names the command.
            if !matches!(o.agy_command, Some(AgyCommand::Compact))
                || o.agy_queued
                || !original
                || words.map(str::trim) != Some("/compact")
            {
                return false;
            }
        }
        if let Some(words) = words.filter(|_| original) {
            self.native_staged_receipt(session, words);
        }
        // The agy crown's own receipt is checked before this generic prompt
        // path. A different invocation cannot settle its paste.
        if self.crown_wake_owed(session)
            && self.owed.get(&session).is_some_and(|o| o.parked.is_none())
        {
            return false;
        }
        if staged {
            if !original || words.is_none() {
                return false;
            }
            if !self.staged_queue_received(session, frame.pane.as_deref(), words) {
                self.drop_owed(session);
                return true;
            }
        }
        if self.owed.get(&session).is_some_and(|o| !o.agy_queued || o.notice) {
            return self.ack_owed(session, words);
        }
        let ask =
            words.and_then(|w| self.agy_queued_ask(ticket, session, frame.pane.as_deref()?, w));
        if let Some(ask) = ask {
            self.crown_ask_acked(ticket, session, ask, words);
        }
        self.ack_owed(session, None) || ask.is_some()
    }

    /// An Enter into a working agy box queues a prompt. A screen sample can
    /// have already cleared its owed entry when the next invocation names
    /// the words. Credit only a unique outstanding send to that very pane.
    fn agy_queued_ask(
        &self,
        ticket: SeatKey,
        session: uuid::Uuid,
        pane: &str,
        words: &str,
    ) -> Option<ulid::Ulid> {
        let list = self.crown_asks.get(ticket)?;
        let mut matching = list.iter().filter(|a| {
            a.agy_queued
                && !a.released
                && a.session == Some(session)
                && a.pane.as_deref() == Some(pane)
                && ack_edge(a, SessionKind::Agy, Some(words)) == AckEdge::Hand
        });
        let ask = matching.next()?.id;
        matching.next().is_none().then_some(ask)
    }

    /// The mod's `entered` for `frame` from `session`: found by its frame,
    /// so a report after the owed entry's window still lands.
    pub(super) fn crown_ask_entered(&mut self, session: uuid::Uuid, frame: &str) -> bool {
        let Some((target, ask)) = self.crown_ask_by_frame(session, frame) else { return false };
        self.crown_ask_handed(target, ask)
    }

    /// The ask a mod report from `session` about `frame` is for: the one
    /// whose seat, frame and pane it names, that pane live now. A report
    /// delayed from a pane since replaced or gone is no one's, and a report
    /// binds nothing: the pane is the frame's, bound at its dispatch.
    fn crown_ask_by_frame(
        &self,
        session: uuid::Uuid,
        frame: &str,
    ) -> Option<(SeatKey, ulid::Ulid)> {
        let pane = self.pane_of(session);
        self.all_crown_asks()
            .find(|(_, a)| reports_to(a, session, frame, pane.as_deref()))
            .map(|(target, a)| (target, a.id))
    }

    /// A parked seat's words went down its mod as `frame`, in the pane its
    /// wake made: the ask is that frame's and that pane's from here, a turn
    /// of its own (round 3: bound at dispatch, never by a later report).
    pub(super) fn crown_ask_framed(&mut self, session: uuid::Uuid, ask: ulid::Ulid, frame: String) {
        let pane = self.pane_of(session);
        let Some((target, a)) = self.crown_ask_find_mut(|a| a.id == ask) else { return };
        a.frame = Some(frame.clone());
        a.submit = true;
        a.own_turn = true;
        a.pane = pane;
        self.expect_dispatched(target, ask, session, Some(frame));
    }

    /// Whether a mod report from `session` about `frame` is a crown ask's,
    /// by the same fence `crown_ask_by_frame` keeps, binding nothing.
    pub(super) fn crown_ask_owns(&self, session: uuid::Uuid, frame: &str) -> bool {
        let pane = self.pane_of(session);
        self.all_crown_asks().any(|(_, a)| reports_to(a, session, frame, pane.as_deref()))
    }

    /// The pane `session` lives in now, if it has one.
    pub(super) fn pane_of(&self, session: uuid::Uuid) -> Option<String> {
        self.board
            .sessions
            .iter()
            .find(|s| s.id == session && s.state.has_pane())
            .and_then(|s| s.pane_key.clone())
    }

    /// The mod's refusal of the frame (a confirmed one): dropped by the
    /// agent's side, with its reason.
    pub(super) fn crown_ask_refused(
        &mut self,
        session: uuid::Uuid,
        frame: &str,
        why: &str,
    ) -> bool {
        let Some((target, ask)) = self.crown_ask_by_frame(session, frame) else { return false };
        self.crown_ask_dropped(target, Some(ask), "agent", why)
    }

    /// The frame's effect cannot be read: unknown, never resent.
    pub(super) fn crown_ask_unread(&mut self, session: uuid::Uuid, frame: &str, why: &str) -> bool {
        let Some((target, ask)) = self.crown_ask_by_frame(session, frame) else { return false };
        self.crown_ask_lost(target, Some(ask), why)
    }

    /// Dropped, confirmed before the agent had the words. `ask` fences it
    /// to one record; `None` is the ticket's latest, still queued or sent.
    pub(super) fn crown_ask_dropped(
        &mut self,
        target: SeatKey,
        ask: Option<ulid::Ulid>,
        by: &'static str,
        why: &str,
    ) -> bool {
        let Some(a) = self.crown_ask_pick(target, ask) else { return false };
        if !matches!(a.stage, Stage::Queued | Stage::Sent) {
            return false;
        }
        a.set(Stage::Dropped { by, why: why.to_string() }, now_ms());
        true
    }

    /// Unknown: an effect the board cannot read, from a dispatch that
    /// errored part-way (still `queued` then) or words already out.
    pub(super) fn crown_ask_unknown(
        &mut self,
        target: SeatKey,
        ask: Option<ulid::Ulid>,
        why: &str,
    ) -> bool {
        let Some(a) = self.crown_ask_pick(target, ask) else { return false };
        if !matches!(a.stage, Stage::Queued | Stage::Sent | Stage::Handed) {
            return false;
        }
        a.set(Stage::Unknown { why: why.to_string() }, now_ms());
        true
    }

    /// `crown_ask_unknown` where the crown's call has returned and no
    /// turn's end will speak for the ask (T-1609): the crown that sent it
    /// is woken with it, naming the ask and why.
    pub(super) fn crown_ask_lost(
        &mut self,
        target: SeatKey,
        ask: Option<ulid::Ulid>,
        why: &str,
    ) -> bool {
        let (changed, woke) = self.mark_ask_lost(target, ask, why);
        if woke {
            self.drain_crown_wakes(None);
            self.broadcast();
        }
        changed
    }

    /// `crown_ask_lost` without the delivery: (the ask moved, a wake was
    /// entered), and the caller drains.
    fn mark_ask_lost(
        &mut self,
        target: SeatKey,
        ask: Option<ulid::Ulid>,
        why: &str,
    ) -> (bool, bool) {
        let sent = self.crown_ask_pick(target, ask).map(|a| (a.crown, a.id));
        if !self.crown_ask_unknown(target, ask, why) {
            return (false, false);
        }
        let woke = sent.is_some_and(|(crown, id)| self.enter_unconfirmed(crown, target, id, why));
        (true, woke)
    }

    /// A turn of `worker`'s agent ended, proven (`turn_ended`), carrying
    /// `asked`. For the ask whose id it carries, the word at this end is the
    /// record's own (`end_said`): `taken` only where real evidence handed
    /// words that started this turn, nothing at all for one dropped. Any
    /// other ask out on the ticket (a steer beside it, T-974) went into the
    /// turn that just ended and no longer blocks; a mod `submit` waits for
    /// its own turn. The end of a turn in a pane an ask did not go to is not
    /// its: that ask is unknown from here, and the replacement's turn
    /// carries none of it.
    pub(super) fn crown_ask_turn_ended(
        &mut self,
        worker: SeatKey,
        asked: Option<TurnAsk>,
    ) -> Option<TurnAsk> {
        // Read first: a ticket the crown never asked leaves the ledger unmarked.
        if !self.crown_asks.contains_key(worker) {
            return asked;
        }
        let now = now_ms();
        let seat = self.board.seat(worker);
        let Some(list) = self.crown_asks.get_mut(worker) else { return asked };
        let mut said = asked;
        for a in list.iter_mut() {
            let mine = matches!(asked, Some(TurnAsk::Asked { ask, .. }) if ask == a.id);
            // Back on the queue (T-1025): in no turn, bound to no pane, and
            // an end says nothing of it.
            if a.stage == Stage::Queued {
                if mine {
                    said = None;
                }
                continue;
            }
            let same_seat = seat.is_some_and(|s| {
                a.session.is_none_or(|id| id == s.id) && bind_pane(a, s.pane_key.as_deref())
            });
            if a.stage == Stage::Sent && a.codex.is_some() {
                if !a.own_turn {
                    a.released = true;
                }
                continue;
            }
            if a.session.is_some() && !same_seat {
                if matches!(a.stage, Stage::Sent | Stage::Handed) {
                    a.set(
                        Stage::Unknown {
                            why: "the pane it went to was replaced before the turn it went into \
                                  ended"
                                .into(),
                        },
                        now,
                    );
                }
                if mine {
                    said = None;
                }
                continue;
            }
            // A queued native command gets its own receipt after this turn.
            if a.stage == Stage::Sent && a.agy_queued_command() {
                continue;
            }
            let parked_for_launch = seat.is_some_and(|s| {
                Some(s.id) == a.session
                    && (self
                        .owed
                        .get(&s.id)
                        .is_some_and(|o| o.ask == Some(a.id) && o.parked.is_some())
                        || self.pending_resumes.iter().any(|r| r.ask == Some(a.id)))
            });
            if a.stage == Stage::Sent && parked_for_launch {
                continue;
            }
            // An agy send into a running turn can be acked by the empty
            // composer alone. Its turn ending cannot confirm the words.
            if a.stage == Stage::Sent
                && seat.is_some_and(|s| {
                    s.kind == SessionKind::Agy
                        && Some(s.id) == a.session
                        && !self
                            .owed
                            .get(&s.id)
                            .is_some_and(|o| o.ask == Some(a.id) && o.parked.is_some())
                        && !self.pending_resumes.iter().any(|r| r.ask == Some(a.id))
                })
            {
                a.set(
                    Stage::Unknown {
                        why: "the turn ended without agy confirming the words".into(),
                    },
                    now,
                );
            }
            if let (true, Some(TurnAsk::Asked { crown, ask, .. })) = (mine, asked) {
                said =
                    end_said(&a.stage, a.own_turn).map(|said| TurnAsk::Asked { crown, ask, said });
            }
            // Handed words have ended with this proven end (T-1281): words
            // that started a turn of their own, under this mark or another's
            // (round 1), or words handed into the turn already running, a
            // steer, whose wake keeps the turn's own word, `handed`. Left
            // `handed`, a steer read so for good and rode `crown.json`.
            if a.stage == Stage::Handed {
                a.set(Stage::Taken, now);
            }
            if a.blocks() && !a.submit {
                a.released = true;
            }
        }
        said
    }

    /// The tick's look at what the board already holds (no fork, no file,
    /// no clock of its own), for an ask still `sent`:
    ///
    /// - a mod `submit` whose seat is no longer the ticket's pane, or whose
    ///   pane was replaced, will never be entered by the mod it went to;
    /// - any other ask whose owed entry ended without its ack (the presses
    ///   ran out, the composer never came, the paste's window closed, the
    ///   pane went) while its agent is not in a turn: no turn end is coming
    ///   to settle it, and the words may stand in the box. A turn still
    ///   running settles it at its end (`crown_ask_turn_ended`).
    ///
    /// Neither says whether the agent read the words first: `unknown`, and
    /// the crown that sent it is woken with it (T-1609), since no turn's
    /// end will tell it.
    pub(super) fn settle_crown_asks(&mut self) -> bool {
        // A worker the restart has yet to look at (T-602) is left to that
        // look: its kept ask's owed entry was memory, and the turn's end
        // that settles it is the look's (T-974).
        self.settle_crown_asks_at(now_ms())
    }

    pub(super) fn settle_crown_asks_at(&mut self, now: u64) -> bool {
        let gone: Vec<(SeatKey, ulid::Ulid, &'static str)> = self
            .all_crown_asks()
            .filter(|(t, a)| {
                (a.blocks() || (a.stage == Stage::Sent && a.codex.is_some()))
                    && !self.crown_recheck.contains_key(t)
            })
            .filter_map(|(t, a)| {
                let live = self.board.seat(t).filter(|s| s.state.has_pane());
                let owed =
                    a.session.and_then(|s| self.owed.get(&s)).is_some_and(|o| o.ask == Some(a.id));
                let parked = self.pending_resumes.iter().any(|r| Some(r.session) == a.session);
                if a.stage == Stage::Sent && a.codex.is_some() {
                    let correlated = live.is_some_and(|s| {
                        Some(s.id) == a.session
                            && match a.codex {
                                Some(CodexDelivery::Steering(d) | CodexDelivery::Starting(d)) => {
                                    s.codex_dispatch == Some(d)
                                }
                                _ => false,
                            }
                    });
                    return (!owed && !correlated).then_some((
                        t,
                        a.id,
                        "the Codex delivery no longer has a matching receipt",
                    ));
                }
                let command =
                    a.session.and_then(|s| self.claude_commands.get(&s)).filter(|w| w.ask == a.id);
                settle_why(a, live, owed, parked, command, now).map(|why| (t, a.id, why))
            })
            .collect();
        // Every wake is entered before one drain (T-1609 review): asks lost
        // on one tick reach the crown together, never one alone and the
        // rest held behind its delivery.
        let (mut changed, mut woke) = (false, false);
        for (target, ask, why) in gone {
            let (moved, entered) = self.mark_ask_lost(target, Some(ask), why);
            changed |= moved;
            woke |= entered;
        }
        self.claude_commands.retain(|_, w| {
            self.crown_asks
                .get(w.seat)
                .is_some_and(|asks| asks.iter().any(|a| a.id == w.ask && a.stage == Stage::Sent))
        });
        if woke {
            self.drain_crown_wakes(None);
            self.broadcast();
        }
        changed
    }

    /// A restored ledger's crown asks: each kept one at its own word
    /// (T-974); an ask a turn rode that no kept record names, from a ledger
    /// an older build wrote, comes back `unknown` (T-938). Kept for the crown
    /// worn now and tickets on the board alone (`restore_crown` filtered
    /// them).
    pub(super) fn restore_crown_asks(&mut self, kept: SeatMap<Vec<KeptAsk>>) {
        let now = now_ms();
        let worn = self.board.crown;
        let mut dropped = Vec::new();
        for (worker, records) in kept {
            let mut list = Vec::new();
            for kept in records.into_iter().filter(|k| Some(k.crown) == worn) {
                if kept.unsent() == Some(true) {
                    dropped.push((kept.crown, worker, kept.id));
                }
                list.push(kept.record());
            }
            // Older sessions.json files lacked the slash-Enter mark. Only a
            // single outstanding own-turn command in its original pane can
            // identify the orphaned paste. The next snapshot owns readiness.
            if let [ask] = list.as_slice() {
                if ask.stage == Stage::Sent
                    && ask.own_turn
                    && !ask.released
                    && ask.codex.is_none()
                    && ask.compact_turn.is_none()
                    && ask.text.as_deref().is_some_and(|s| s.trim_start().starts_with('/'))
                {
                    if let Some(r) = self.board.sessions.iter_mut().find(|r| {
                        Some(r.id) == ask.session
                            && r.ticket == worker.ticket
                            && r.kind == SessionKind::Codex
                            && r.pane_key.is_some()
                            && r.pane_key == ask.pane
                            && r.pending_submit
                            && r.codex_submit_sent
                            && !super::codex_input::has_dispatch(r)
                    }) {
                        r.pending_submit = false;
                        r.pending_prefill = false;
                        r.codex_submit_sent = false;
                        r.codex_board_submit = false;
                    }
                }
            }
            if !list.is_empty() {
                self.crown_asks.insert(worker, list);
            }
        }
        for (crown, worker, id) in dropped {
            self.enter_unconfirmed(crown, worker, id, RESTART_DROP);
        }
        self.reconcile_codex_asks_after_restart();
        let asks: Vec<(SeatKey, ulid::Ulid, ulid::Ulid)> = self
            .turn_asks
            .iter()
            .filter_map(|(w, a)| match a {
                TurnAsk::Asked { crown, ask, .. } if Some(*crown) == worn => {
                    Some((*w, *crown, *ask))
                }
                _ => None,
            })
            .collect();
        for (worker, crown, ask) in asks {
            if self.all_crown_asks().any(|(_, a)| a.id == ask) {
                continue;
            }
            let mut a = CrownAsk::queued(crown, now);
            a.id = ask;
            a.set(Stage::Unknown { why: RESTORED_WHY.into() }, now);
            self.crown_asks.entry(worker).or_default().push(a);
        }
    }

    /// The asks still out, as `crown.json` keeps them (T-974).
    pub(super) fn kept_crown_asks(&self) -> SeatMap<Vec<KeptAsk>> {
        self.crown_asks
            .iter()
            .map(|(t, list)| (*t, list.iter().filter_map(KeptAsk::of).collect::<Vec<_>>()))
            .filter(|(_, list)| !list.is_empty())
            .collect()
    }

    /// `get_ticket`'s `asked` for `target`: the latest record, and the
    /// others the board holds as `earlier` (T-974), whichever crown wears
    /// the crown now.
    pub(super) fn crown_asked_view(
        &self,
        target: SeatKey,
    ) -> Option<mesimon_core::command::AgentAskedView> {
        let now = now_ms();
        let (latest, earlier) = self.crown_asks.get(target)?.split_last()?;
        let mut view = latest.view(now);
        if latest.codex == Some(CodexDelivery::Waiting) && latest.stage == Stage::Queued {
            if let Some(why) = self.codex_retry_hold(target, latest) {
                view.why = format!("{} {why}", super::codex_retry::TURN_MISSED);
            }
        }
        // A watch can end after the receipt. Reading a new watch must
        // never turn the old queue entry into a promise of delivery.
        if latest.stage == Stage::Queued {
            if let Some(q) = self
                .queued
                .iter()
                .find(|q| q.key() == target && q.by == Some(latest.crown) && q.held_for_person())
            {
                view.why = if q.held.is_some() {
                    QUESTION_HOLD.into()
                } else {
                    self.crown_ask_hold(latest.crown, target, &q.seat).unwrap_or_else(||
                        "these words still wait for a person's send (^y on its card) or the crown's replacement ask".into())
                };
            }
        }
        view.earlier = earlier.iter().map(|a| a.view(now)).collect();
        Some(view)
    }

    /// The ticket's other asks still out, beside its latest, as a feed line
    /// names them (`<id> <word>`, T-974).
    pub(super) fn crown_asks_beside(&self, target: SeatKey) -> Vec<String> {
        let Some((_, earlier)) = self.crown_asks.get(target).and_then(|l| l.split_last()) else {
            return Vec::new();
        };
        earlier
            .iter()
            .filter(|a| a.blocks())
            .map(|a| format!("{} {}", a.id, a.stage.word()))
            .collect()
    }

    /// The ticket's latest ask's id, once it is sent (the feed's `ask`).
    pub(super) fn crown_ask_sent_id(&self, target: SeatKey) -> Option<ulid::Ulid> {
        self.crown_asks
            .get(target)
            .and_then(|l| l.last())
            .filter(|a| !matches!(a.stage, Stage::Queued))
            .map(|a| a.id)
    }

    /// Whether an ask is a steer (T-974): `now` or `immediately`, on a road
    /// the crown sends (`sends`), at a pane whose agent is in a turn the
    /// board observed running: `Running`, proven (no guess off the tail).
    /// Not `Failed`, `Unknown` (a restart's agent before a hook speaks), a
    /// dialog, a start, an idle with background tasks (words there start a
    /// turn, they steer none) or a parked seat (round 1). Only a steer
    /// passes an ask still out; every other ask keeps the one-ask rule.
    ///
    /// `Unseen`: it would be a steer but for the turn it goes into
    /// (T-1282): the board has not heard the agent's own hooks in it since
    /// it restarted, its `Running` the tail's guess or still `Unknown`.
    /// The refusal then names that, and the agent's next tool step, which
    /// re-asserts the turn, as what lifts it.
    pub(super) fn steer(&self, seat: &QueuedSeat, deliver: Deliver, sends: bool) -> Steer {
        let QueuedSeat::Pane(id) = seat else { return Steer::No };
        if !(sends && deliver.at_once()) {
            return Steer::No;
        }
        let Some(s) = self.board.session(*id) else { return Steer::No };
        match s.state {
            SessionState::Running if !crownwake::guessed(s) => Steer::Admits,
            SessionState::Running
            | SessionState::Unknown { reason: UnknownReason::DaemonRestarted } => Steer::Unseen,
            _ => Steer::No,
        }
    }

    /// The second ask's refusal, while the first is out: the oldest ask
    /// that still blocks is the one it names. `unseen`: a steer refused
    /// for a turn the board has not seen since its restart
    /// (`Steer::Unseen`), which the refusal says in place of the first
    /// ask's wait.
    pub(super) fn crown_ask_blocks(
        &self,
        target: SeatKey,
        who: &str,
        unseen: bool,
    ) -> Option<String> {
        let list = self.crown_asks.get(target)?;
        let a = list.iter().find(|a| a.blocks())?;
        Some(if unseen { a.unseen_refusal(who, now_ms()) } else { a.refusal(who, now_ms()) })
    }
}

/// Whether the running turn's mark `current` stays over `mark` (T-974): it
/// names another of the ticket's asks still out (`list`), whose turn this
/// is; a steer that went into it does not take it over. An ask that starts
/// a turn of its own (a held `submit` entered, words to an idle agent)
/// always takes the mark (round 1): the turn running from here is its, even
/// where the board saw no end between it and the steer's (the engine's
/// `Stop` and the held submit's prompt 0.3 s apart, inside the settle). Any
/// other mark gives way, as `mark_turn` decides.
pub(super) fn keeps_turn(current: Option<&TurnAsk>, mark: &TurnAsk, list: &[CrownAsk]) -> bool {
    let (Some(TurnAsk::Asked { ask: rode, .. }), TurnAsk::Asked { ask, .. }) = (current, mark)
    else {
        return false;
    };
    let own_turn = list.iter().any(|a| a.id == *ask && a.own_turn);
    !own_turn && rode != ask && list.iter().any(|a| a.id == *rode && a.blocks())
}

/// What an owed entry's ack proves for the crown's ask it carries.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum AckEdge {
    /// A receipt that names these words: a Codex steer or turn counted by
    /// its tag, or a prompt hook whose text is the ask's words
    /// (T-1025).
    Hand,
    /// A prompt hook with other words, or none (a person's prompt fires one
    /// too): the turn now running ran after the ask went in, and the ask
    /// stays `sent`.
    Mark,
    /// A mod `submit`, held to the running turn's end: only its own
    /// `entered` speaks for it.
    Nothing,
}

pub(super) fn ack_edge(a: &CrownAsk, kind: SessionKind, words: Option<&str>) -> AckEdge {
    if a.stage != Stage::Sent || a.submit {
        return AckEdge::Nothing;
    }
    let named = match (words, &a.text) {
        (Some(heard), Some(mine)) => {
            heard.trim() == mine.trim()
                || (kind == SessionKind::Claude && pasted_content(heard) == Some(mine.as_str()))
        }
        _ => false,
    };
    if kind == SessionKind::Codex || named {
        AckEdge::Hand
    } else {
        AckEdge::Mark
    }
}

/// Whether a mod report from `session`, about `frame`, with the session's
/// pane now `pane`, is `a`'s. An ask whose pane is not bound yet (sent to a
/// parked seat) takes the pane its wake made.
pub(super) fn reports_to(
    a: &CrownAsk,
    session: uuid::Uuid,
    frame: &str,
    pane: Option<&str>,
) -> bool {
    a.session == Some(session)
        && a.frame.as_deref() == Some(frame)
        && pane.is_some()
        && a.pane.as_deref() == pane
}

/// Whether `pane` is the one `a` went to, binding it where a paste was sent
/// to a parked seat and this is the first edge of the seat's own (its ack,
/// its turn's end) that names its pane. A frame's pane is bound at its
/// dispatch (`crown_ask_framed`), never here.
pub(super) fn bind_pane(a: &mut CrownAsk, pane: Option<&str>) -> bool {
    match (&a.pane, pane) {
        (None, Some(p)) => {
            a.pane = Some(p.to_string());
            true
        }
        (mine, now) => mine.as_deref() == now,
    }
}

/// The ask's word at the end of the turn that carried it, by its stage
/// alone: `taken` only for words real evidence handed and that started
/// this turn, `handed` for words handed into a turn already running,
/// `sent` for words no receipt named (the prompt hook's mark is an order,
/// not a match), `unknown` as it was; a dropped, queued or already taken
/// ask gives the turn nothing to say of it.
pub(super) fn end_said(stage: &Stage, own_turn: bool) -> Option<Said> {
    match stage {
        Stage::Handed if own_turn => Some(Said::Taken),
        Stage::Handed => Some(Said::Handed),
        Stage::Sent => Some(Said::Sent),
        Stage::Unknown { .. } => Some(Said::Unknown),
        Stage::Queued | Stage::Taken | Stage::Dropped { .. } => None,
    }
}

/// Why the tick moves an ask still out to `unknown`, from what the board
/// holds: `live` the ticket's agent with a pane, `owed` whether its owed
/// entry still carries this ask, `parked` whether its wake waits on a
/// worktree.
pub(super) fn settle_why(
    a: &CrownAsk,
    live: Option<&SessionRecord>,
    owed: bool,
    parked: bool,
    command: Option<&ClaudeCommand>,
    now: u64,
) -> Option<&'static str> {
    if !a.blocks() {
        return None;
    }
    let moved =
        live.is_none_or(|s| Some(s.id) != a.session || a.pane.is_some() && s.pane_key != a.pane);
    // Handed into a pane since replaced: no end in the pane it went to is
    // coming.
    if a.stage == Stage::Handed {
        return moved
            .then_some("the pane it went to was replaced before the turn it went into ended");
    }
    if a.stage != Stage::Sent {
        return None;
    }
    if a.submit {
        return moved
            .then_some("its session or pane changed before the mod reported the words entered");
    }
    if let Some(wait) = command {
        return (moved
            || now >= wait.until
            || live.and_then(|s| s.pane_key.as_ref()) != Some(&wait.pane))
        .then_some(CLAUDE_COMMAND_UNCONFIRMED);
    }
    if !owed
        && !parked
        && live.is_some_and(|s| s.kind == SessionKind::Claude)
        && a.text.as_deref().is_some_and(claude_maintenance_command)
    {
        return Some("the Claude command no longer has a matching delivery");
    }
    if a.agy_queued_command() {
        if moved {
            return Some("the pane it went to was replaced before agy confirmed the command");
        }
        // The native queue can wait for the whole foreground turn. Give
        // agy its paste window from the idle edge to report the next input.
        if live.is_some_and(|s| {
            crownexpect::turn_open(&s.state)
                || now.saturating_sub(s.state_changed_at.unwrap_or(0).max(a.since_ms)) < INFLIGHT_MS
        }) {
            return None;
        }
    }
    let working = live.is_some_and(mesimon_core::quiet::is_working);
    (!owed && !parked && !working)
        .then_some("delivery is no longer tracked; the agent's receipt was not confirmed")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(stage: Stage) -> CrownAsk {
        let mut a = CrownAsk::queued(ulid::Ulid::new(), 1_000);
        a.stage = stage;
        a
    }

    fn seat(state: SessionState) -> SessionRecord {
        let mut rec = SessionRecord::new(
            uuid::Uuid::from_u128(7),
            SessionKind::Claude,
            ulid::Ulid::from_parts(1, 7),
            vec!["claude".into()],
            "/tmp".into(),
            state,
        );
        rec.pane_key = Some("100:%1".into());
        rec
    }

    fn out(submit: bool) -> CrownAsk {
        let mut a = ask(Stage::Sent);
        a.session = Some(uuid::Uuid::from_u128(7));
        a.pane = Some("100:%1".into());
        a.frame = submit.then(|| "F1".into());
        a.submit = submit;
        a
    }

    /// T-938, correction 1: a paste-road ask whose owed entry ended
    /// unacked, at an agent in no turn and no parked wake, is no longer
    /// tracked; a working agent or a parked resume leaves it alone.
    #[test]
    fn the_tick_settles_an_untracked_delivery_and_nothing_still_in_flight() {
        let idle = seat(SessionState::Idle { stop_reason: StopReason::EndTurn });
        let why = settle_why(&out(false), Some(&idle), false, false, None, 2_000);
        assert_eq!(
            why,
            Some("delivery is no longer tracked; the agent's receipt was not confirmed")
        );
        assert_eq!(
            settle_why(&out(false), Some(&idle), true, false, None, 2_000),
            None,
            "still owed"
        );
        assert_eq!(
            settle_why(&out(false), Some(&idle), false, true, None, 2_000),
            None,
            "a parked resume"
        );
        let working = seat(SessionState::Running);
        assert_eq!(
            settle_why(&out(false), Some(&working), false, false, None, 2_000),
            None,
            "a turn runs"
        );
        // A submit is the mod's: only its seat or pane changing settles it.
        assert_eq!(settle_why(&out(true), Some(&idle), false, false, None, 2_000), None);
        let mut moved = idle.clone();
        moved.pane_key = Some("100:%2".into());
        assert!(settle_why(&out(true), Some(&moved), false, false, None, 2_000).is_some());
        let mut released = out(false);
        released.released = true;
        assert_eq!(
            settle_why(&released, Some(&idle), false, false, None, 2_000),
            None,
            "no longer a block"
        );
    }

    /// T-938, corrections 2 and 3: a prompt hook names no words, so it hands
    /// no paste-road ask (it marks the turn after it); a held `submit` is
    /// spoken for by its own `entered` alone; a Codex steer's tag hands.
    #[test]
    fn only_a_receipt_that_names_the_words_hands_the_ask() {
        assert_eq!(ack_edge(&out(false), SessionKind::Claude, None), AckEdge::Mark);
        assert_eq!(ack_edge(&out(true), SessionKind::Claude, None), AckEdge::Nothing);
        assert_eq!(ack_edge(&out(false), SessionKind::Codex, None), AckEdge::Hand);
        assert_eq!(
            ack_edge(&ask(Stage::Handed), SessionKind::Codex, None),
            AckEdge::Nothing,
            "already handed"
        );
    }

    /// T-1025: a prompt hook that carries the ask's own words is the
    /// agent's receipt of them; other words, or a record that kept none,
    /// still only mark the turn; a held submit waits for its `entered`
    /// whatever the hook says.
    #[test]
    fn a_prompt_hook_carrying_the_words_hands_a_paste_or_a_fill() {
        let mut a = out(false);
        a.text = Some("reply with mango".into());
        assert_eq!(ack_edge(&a, SessionKind::Claude, Some("reply with mango\n")), AckEdge::Hand);
        assert_eq!(ack_edge(&a, SessionKind::Claude, Some("the person's own")), AckEdge::Mark);
        let paste = Some("<pasted_content id=x>\nreply with mango\n</pasted_content>");
        assert_eq!(ack_edge(&a, SessionKind::Claude, paste), AckEdge::Hand);
        assert_eq!(ack_edge(&a, SessionKind::Agy, paste), AckEdge::Mark);
        assert_eq!(ack_edge(&a, SessionKind::Claude, None), AckEdge::Mark, "a hook with no text");
        let mut kept_none = out(false);
        kept_none.text = None;
        assert_eq!(
            ack_edge(&kept_none, SessionKind::Claude, Some("reply with mango")),
            AckEdge::Mark
        );
        let mut held = out(true);
        held.text = Some("reply with mango".into());
        assert_eq!(ack_edge(&held, SessionKind::Claude, paste), AckEdge::Nothing);
        assert_eq!(
            ack_edge(&held, SessionKind::Claude, Some("reply with mango")),
            AckEdge::Nothing
        );
    }

    /// T-1025: Claude Code's words for a held prompt its queue lost, and
    /// nothing else the mod reports.
    #[test]
    fn the_engine_s_removal_is_read_by_its_words() {
        assert!(removed_from_queue("the prompt was removed from the queue before it ran"));
        assert!(!removed_from_queue("the session was stopped and nobody has sent input since"));
        assert!(!removed_from_queue("a hook blocked it"));
        assert!(!removed_from_queue(""));
    }

    /// T-1025: a record put back on the queue says why while it waits, and
    /// a kept ask carries its words and its once across a restart.
    #[test]
    fn a_requeued_ask_says_why_and_its_words_ride_the_ledger() {
        let mut a = ask(Stage::Queued);
        assert!(a.view(1_000).why.is_empty());
        a.again = true;
        let v = a.view(1_000);
        assert_eq!((v.status.as_str(), v.why.as_str()), ("queued", REQUEUED_WHY));
        let mut kept = out(true);
        kept.text = Some("words".into());
        kept.again = true;
        let k = KeptAsk::of(&kept).unwrap();
        let text = serde_json::to_string(&k).unwrap();
        let back: KeptAsk = serde_json::from_str(&text).unwrap();
        let back = back.record();
        assert_eq!((back.text.as_deref(), back.again), (Some("words"), true));
        // A ledger from before T-1025 carries neither: no words, not again.
        let mut plain = out(true);
        plain.text = None;
        let text = serde_json::to_string(&KeptAsk::of(&plain).unwrap()).unwrap();
        assert!(!text.contains("\"text\"") && !text.contains("\"again\""), "{text}");
        let back: KeptAsk = serde_json::from_str(&text).unwrap();
        assert_eq!((back.text, back.again), (None, false));
    }

    /// T-938, correction 6: a mod report is the ask's only from its seat,
    /// about its frame, while the seat's pane is the one it went to; a
    /// delayed frame from a replaced pane marks nobody.
    #[test]
    fn a_delayed_report_from_a_replaced_pane_is_no_ones() {
        let a = out(true);
        let s = uuid::Uuid::from_u128(7);
        assert!(reports_to(&a, s, "F1", Some("100:%1")));
        assert!(!reports_to(&a, s, "F1", Some("100:%2")), "the pane was replaced");
        assert!(!reports_to(&a, s, "F0", Some("100:%1")), "another frame");
        assert!(!reports_to(&a, uuid::Uuid::from_u128(8), "F1", Some("100:%1")), "another seat");
    }

    /// T-938, round 2 B: the word a turn's end gives an ask is its stage's
    /// alone, matched case by case: `handed` only from real evidence, and a
    /// dropped ask gives the turn nothing to say of it.
    #[test]
    fn a_turn_end_says_only_what_the_ask_s_own_stage_proves() {
        assert_eq!(end_said(&Stage::Handed, true), Some(Said::Taken));
        assert_eq!(end_said(&Stage::Handed, false), Some(Said::Handed));
        assert_eq!(
            end_said(&Stage::Sent, true),
            Some(Said::Sent),
            "a mark is an order, not a match"
        );
        assert_eq!(end_said(&Stage::Unknown { why: "x".into() }, true), Some(Said::Unknown));
        let dropped = Stage::Dropped { by: "agent", why: "late".into() };
        assert_eq!(end_said(&dropped, false), None, "no attribution for a dropped ask");
        assert_eq!(end_said(&Stage::Queued, true), None);
        assert_eq!(end_said(&Stage::Taken, true), None, "taken once");
    }

    /// Round 3: a frame report needs a live pane, the one the frame was
    /// dispatched to. An unbound ask is no report's (its pane is bound at
    /// the dispatch, never chosen by a report), a seat with no pane reports
    /// nothing, and a paste's own edge binds the pane its wake made.
    #[test]
    fn a_frame_report_needs_the_live_pane_its_frame_went_to() {
        let mut a = out(true);
        let s = uuid::Uuid::from_u128(7);
        assert!(!reports_to(&a, s, "F1", None), "no live pane: no one's");
        a.pane = None;
        assert!(!reports_to(&a, s, "F1", Some("200:%4")), "unbound: no wildcard");
        assert!(!reports_to(&a, s, "F1", None));
        assert!(bind_pane(&mut a, Some("200:%4")));
        assert_eq!(a.pane.as_deref(), Some("200:%4"));
        assert!(reports_to(&a, s, "F1", Some("200:%4")));
        assert!(!bind_pane(&mut a, Some("200:%5")), "bound: another pane is not it");
        assert!(!reports_to(&a, s, "F1", Some("200:%5")));
    }

    /// Handed into a pane since replaced: the tick resolves it unknown, so
    /// it never blocks for good; handed in its own pane, it waits.
    #[test]
    fn a_handed_ask_whose_pane_was_replaced_does_not_block_for_good() {
        let mut a = out(true);
        a.stage = Stage::Handed;
        let idle = seat(SessionState::Idle { stop_reason: StopReason::EndTurn });
        assert_eq!(settle_why(&a, Some(&idle), false, false, None, 2_000), None, "its own pane");
        let mut moved = idle.clone();
        moved.pane_key = Some("100:%2".into());
        assert!(settle_why(&a, Some(&moved), false, false, None, 2_000)
            .is_some_and(|w| w.contains("replaced")));
        // Round 3: an unbound handed ask whose seat is gone resolves too.
        a.pane = None;
        assert!(
            settle_why(&a, None, false, false, None, 2_000).is_some_and(|w| w.contains("replaced"))
        );
    }

    #[test]
    fn each_stage_has_one_word_and_only_the_out_ones_block() {
        let words: Vec<_> = [
            Stage::Queued,
            Stage::Sent,
            Stage::Handed,
            Stage::Taken,
            Stage::Dropped { by: "agent", why: "draft".into() },
            Stage::Unknown { why: "x".into() },
        ]
        .into_iter()
        .map(|s| (s.word(), ask(s).blocks()))
        .collect();
        assert_eq!(
            words,
            [
                ("queued", false),
                ("sent", true),
                ("handed", true),
                ("taken", false),
                ("dropped", false),
                ("unknown", false)
            ]
        );
        let mut released = ask(Stage::Handed);
        released.released = true;
        assert!(!released.blocks(), "the turn it went into ended");
    }

    #[test]
    fn the_view_says_who_and_why_only_where_it_has_them() {
        let a = ask(Stage::Dropped { by: "agent", why: "draft".into() });
        let v = a.view(5_000);
        assert_eq!(
            (v.status.as_str(), v.by.as_str(), v.why.as_str()),
            ("dropped", "agent", "draft")
        );
        assert_eq!(v.since_secs, Some(4));
        assert_eq!(v.ask, a.id.to_string());
        let v = ask(Stage::Sent).view(1_000);
        assert!(v.by.is_empty() && v.why.is_empty());
        let json = serde_json::to_value(&v).unwrap();
        // `by` is always written, for a reader from before T-938; `why` only
        // where there is one.
        assert!(json["by"] == "" && json.get("why").is_none(), "{json}");
    }

    #[test]
    fn the_refusal_names_the_first_ask_its_word_and_why_it_waits() {
        let mut a = ask(Stage::Sent);
        a.submit = true;
        let r = a.refusal("T-9", 31_000);
        assert!(r.contains(&a.id.to_string()) && r.contains("(sent, 30s)"), "{r}");
        assert!(r.contains("when the running turn ends"), "{r}");
        assert!(!r.contains("never"), "no promise the rule cannot keep: {r}");
        assert!(!r.to_lowercase().contains("you"), "words about the board, not to its reader: {r}");
    }
}

/// T-974: the ledger as the daemon holds it, on a daemon assembled as `run`
/// assembles one (a temporary state dir, a tmux socket nothing listens on)
/// with one working Claude seat on the worker's ticket.
#[cfg(test)]
pub(in crate::server) mod ledger_tests {
    use super::*;

    fn ticket(n: u128, key: &str) -> Ticket {
        Ticket {
            id: ulid::Ulid(n),
            short_key: key.into(),
            title: key.into(),
            column: "TODO".into(),
            order: "a0".into(),
            created_at: "@0".into(),
            created_by: String::new(),
            created_from: None,
            entered_at: None,
            last_agent_wake_at: None,
            woke_at: None,
            manual_merge: false,
            execution_policy: Default::default(),
            workspace_defaulted: false,
            asks_sent: 0,
            ask_baseline: 0,
            first_ask_ms: None,
            ask_landing_id: Some(String::new()),
            prs_aside: Vec::new(),
            work_counts: Default::default(),
            tier: None,
            envelope: None,
            workspace: None,
            import_origin: None,
            assistant: Default::default(),
            raised: None,
            helper_hands: Vec::new(),
            open_hands: Vec::new(),
            closed_hands: Vec::new(),
            previous_column: None,
            picked: None,
            tags: Vec::new(),
            notes: Vec::new(),
            archived: None,
        }
    }

    /// A daemon with a crown on T-1 and a running agent on T-2: the bed
    /// `crownwake`'s tests drive a watch through too (T-1071).
    pub(in crate::server) struct Bed {
        pub(in crate::server) d: Daemon,
        pub(in crate::server) crown: ulid::Ulid,
        pub(in crate::server) worker: ulid::Ulid,
        pub(in crate::server) seat: uuid::Uuid,
        _dir: tempfile::TempDir,
    }

    pub(in crate::server) fn bed(name: &str) -> Bed {
        // No test on this bed is about a write reaching the disk.
        store::UNSYNCED.with(|u| u.set(true));
        let temp = tempfile::Builder::new()
            .prefix(&format!("msmn-crownask-{name}-"))
            .tempdir_in("/tmp")
            .unwrap();
        let dir = temp.path();
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let paths = Paths {
            repo_root: repo.clone(),
            proj16: "0974097409740974".into(),
            rt_dir: dir.join("rt"),
            state_dir: dir.join("state"),
            board_dir: repo.join(".mesimon"),
        };
        paths.ensure_dirs().unwrap();
        let (tx, _rx) = channel();
        let sock = dir.join("tmux.sock");
        let backend = TmuxBackend::new(sock.clone(), &paths.state_dir, None).unwrap();
        let mut board = Board::with_default_columns();
        let (crown, worker) = (ulid::Ulid(1), ulid::Ulid(2));
        board.tickets.push(ticket(1, "T-1"));
        board.tickets.push(ticket(2, "T-2"));
        board.tickets.push(ticket(3, "T-3"));
        board.crown = Some(crown);
        let seat = uuid::Uuid::from_u128(974);
        let mut rec = SessionRecord::new(
            seat,
            SessionKind::Claude,
            worker,
            vec!["claude".into()],
            repo.display().to_string(),
            SessionState::Running,
        );
        rec.pane_key = Some("100:%1".into());
        board.sessions.push(rec);
        let feed = FeedWriter::open(&paths.activity_log()).unwrap();
        let journal = crate::journal::Journal::open(&paths.daemon_log());
        let seed = Seed {
            board,
            backend,
            journal,
            notices: Vec::new(),
            exe_stamp: None,
            own_exe: None,
            started_at: String::new(),
            worktrees_barred: false,
            queue_barred: false,
            started_barred: false,
            costs_barred: false,
            machines: HashMap::new(),
            queued: Vec::new(),
            train_barred: false,
            forge_barred: false,
            feed,
            started: Default::default(),
            costs: Default::default(),
            worktrees: Default::default(),
            crown_barred: false,
            modroad: bridge::ModRoad::start(&paths),
            git_fetch_every: Duration::from_secs(60),
            columns_barred: false,
            sessions_barred: false,
            sessions_unread: false,
            sessions_written: String::new(),
            terminals: Default::default(),
            tx,
            self_exe: dir.join("mesimon"),
            paths,
        };
        let d = Daemon::assemble_for_test(seed, sock);
        Bed { d, crown, worker, seat, _dir: temp }
    }

    impl Bed {
        /// A new ask, sent into the seat as `stage`, starting a turn of its
        /// own or not: its id.
        fn ask(&mut self, stage: Stage, own_turn: bool) -> ulid::Ulid {
            self.d.crown_ask_queued(SeatKey::primary(self.worker), self.crown);
            let a = self.d.crown_ask_latest(SeatKey::primary(self.worker)).unwrap();
            a.session = Some(self.seat);
            a.pane = Some("100:%1".into());
            a.own_turn = own_turn;
            a.stage = stage;
            a.id
        }

        fn word_of(&self, ask: ulid::Ulid) -> &'static str {
            let list = &self.d.crown_asks[SeatKey::primary(self.worker)];
            list.iter().find(|a| a.id == ask).unwrap().stage.word()
        }
    }

    #[test]
    fn long_paste_hands_only_the_exact_crown_ask() {
        let mut b = bed("paste");
        let ask = b.ask(Stage::Sent, true);
        let words = "  Check the release log.\n".repeat(100);
        b.d.crown_ask_latest(SeatKey::primary(b.worker)).unwrap().text = Some(words.clone());
        let wrap = |body: &str| {
            format!("\n\n<pasted_content id=\"19e3\">\n{body}\n</pasted_content id=\"19e3\">\n")
        };
        b.d.crown_ask_acked(SeatKey::primary(b.worker), b.seat, ask, Some(&wrap(words.trim())));
        assert_eq!(b.word_of(ask), "sent");
        b.d.crown_ask_acked(SeatKey::primary(b.worker), b.seat, ask, Some(&wrap(&words)));
        assert_eq!(b.word_of(ask), "handed");
    }

    /// T-1609: the tick settling an untracked delivery `unknown` wakes the
    /// crown that sent it, once, naming the ask and why; an ask a crown no
    /// longer worn sent wakes nobody; and a queued dispatch that failed
    /// after the crown's call returned wakes it too.
    #[test]
    fn an_ask_settled_unknown_wakes_its_crown_once() {
        let mut b = bed("settle-wakes");
        let idle = SessionState::Idle { stop_reason: StopReason::EndTurn };
        b.d.board.sessions[0].state = idle;
        let ask = b.ask(Stage::Sent, true);
        assert!(b.d.settle_crown_asks());
        assert_eq!(b.word_of(ask), "unknown");
        let owed = |b: &Bed| {
            b.d.crown_wakes
                .iter()
                .filter(|w| w.worker == SeatKey::primary(b.worker))
                .cloned()
                .collect::<Vec<_>>()
        };
        let wakes = owed(&b);
        assert_eq!(wakes.len(), 1);
        assert_eq!(wakes[0].cause, crate::server::crownwake::WakeCause::Unconfirmed);
        let lost = wakes[0].unconfirmed.clone().unwrap();
        assert_eq!(lost.ask, ask);
        assert_eq!(
            lost.why,
            "delivery is no longer tracked; the agent's receipt was not confirmed"
        );
        assert!(!b.d.settle_crown_asks(), "settled once");
        assert_eq!(owed(&b).len(), 1);

        b.d.crown_wakes.clear();
        let other = b.ask(Stage::Sent, true);
        b.d.crown_asks
            .get_mut(SeatKey::primary(b.worker))
            .unwrap()
            .iter_mut()
            .find(|a| a.id == other)
            .unwrap()
            .crown = ulid::Ulid(3);
        assert!(b.d.settle_crown_asks());
        assert_eq!(b.word_of(other), "unknown");
        assert!(owed(&b).is_empty(), "another crown's ask");

        let queued = b.ask(Stage::Queued, true);
        let resp = Response::Err { message: "no pane, (gone)".into() };
        b.d.crown_ask_failed(SeatKey::primary(b.worker), Some(b.crown), &resp);
        assert_eq!(b.word_of(queued), "unknown");
        let lost = owed(&b)[0].unconfirmed.clone().unwrap();
        assert_eq!((lost.ask, lost.why.as_str()), (queued, "the dispatch failed: no pane; gone"));
    }

    /// T-1609 cold review: two asks lost on one tick reach the crown in one
    /// delivery. Drained per ask, the first went alone down the crown's mod
    /// and the second waited behind its frame.
    #[test]
    fn asks_lost_on_one_tick_wake_the_crown_together() {
        let mut b = bed("settle-batch");
        b.d.board.sessions[0].state = SessionState::Idle { stop_reason: StopReason::EndTurn };
        let first = b.ask(Stage::Sent, true);
        let (other, other_seat) = (ulid::Ulid(3), uuid::Uuid::from_u128(975));
        let mut rec = b.d.board.sessions[0].clone();
        rec.id = other_seat;
        rec.ticket = other;
        rec.pane_key = Some("100:%3".into());
        b.d.board.sessions.push(rec);
        b.d.crown_ask_queued(SeatKey::primary(other), b.crown);
        let a = b.d.crown_ask_latest(SeatKey::primary(other)).unwrap();
        a.session = Some(other_seat);
        a.pane = Some("100:%3".into());
        a.own_turn = true;
        a.stage = Stage::Sent;
        let second = a.id;
        // The crown's seat takes its wake by its mod's `submit`: no tmux.
        let crown_seat = uuid::Uuid::from_u128(976);
        let mut crown = b.d.board.sessions[0].clone();
        crown.id = crown_seat;
        crown.ticket = b.crown;
        crown.road = Road::Mod;
        crown.pane_key = Some("100:%2".into());
        b.d.board.sessions.push(crown);
        b.d.modroad.seat_bridge(crown_seat, &["submit"]);

        assert!(b.d.settle_crown_asks());
        let entering = b.d.crown_wake_entering.as_ref().expect("the wake went");
        let mut asks: Vec<_> =
            entering.wakes.iter().filter_map(|w| w.unconfirmed.as_ref().map(|l| l.ask)).collect();
        let mut both = [first, second];
        asks.sort();
        both.sort();
        assert_eq!(asks, both);
        assert!(b.d.crown_wakes.is_empty(), "none held behind the first");
    }

    #[test]
    fn seat_counts_ignore_unrelated_deliveries_and_report_a_previous_crowns_slot() {
        let mut b = bed("seat-before");
        let brief = Parked { text: "brief".into(), brief: true, title: true };
        let mut merged = Owed::pasted(SeatKey::primary(b.worker), Ack::PROMPT, 1);
        merged.notice = true;
        for owed in [
            Owed::launch(SeatKey::primary(b.worker), brief, Ack::PROMPT),
            merged,
            Owed::pasted(SeatKey::primary(b.worker), Ack::CROWN_WAKE, 1),
        ] {
            b.d.owed.insert(b.seat, owed);
            let before = b.d.seat_before(SeatKey::primary(b.worker)).unwrap();
            assert_eq!((before.queued, before.in_flight), (0, 0));
        }
        b.d.owed.clear();
        // The person started the unwatched worker, so the replacement stays held.
        b.d.board.sessions[0].started_by = None;
        let mut crown = b.d.board.sessions[0].clone();
        crown.ticket = b.crown;
        crown.id = uuid::Uuid::new_v4();
        let sid = crown.id;
        b.d.board.sessions.push(crown);
        b.d.park_ask(
            SeatKey::primary(b.worker),
            QueuedSeat::Pane(b.seat),
            "old diff".into(),
            Asker::Agent(ulid::Ulid(3)),
            false,
            false,
        )
        .unwrap();
        let ask = Command::AgentAskTicket {
            key: "T-2".into(),
            text: "new diff".into(),
            seen: Some(b.d.seen_token(b.worker)),
            plan: false,
            deliver: Deliver::Idle,
            expect_secs: None,
        };
        let receipt = b.d.handle_agent(sid, ask);
        let Response::AgentAsked {
            seat_before: Some(before), replaced, held_for_person: true, ..
        } = receipt
        else {
            panic!("{receipt:?}")
        };
        assert!(replaced);
        assert_eq!((before.state.as_str(), before.queued, before.in_flight), ("working", 1, 0));
        assert_eq!(b.d.queued.len(), 1);
        assert_eq!(b.d.queued[0].text, "new diff");
    }

    fn personal_worker() -> (Bed, uuid::Uuid) {
        let mut b = bed("held");
        let mut crown = b.d.board.sessions[0].clone();
        crown.ticket = b.crown;
        crown.id = uuid::Uuid::new_v4();
        let sid = crown.id;
        b.d.board.sessions.push(crown);
        (b, sid)
    }

    impl Bed {
        fn watch(&mut self, sid: uuid::Uuid) {
            let cmd = Command::AgentWatchTicket {
                key: "T-2".into(),
                unwatch: false,
                seen: Some(self.d.seen_token(self.worker)),
            };
            let reply = self.d.handle_agent(sid, cmd);
            assert!(matches!(reply, Response::AgentTicketUpdated { .. }), "{reply:?}");
        }

        fn merge(&mut self) {
            self.d.worktrees.insert(
                self.worker,
                Binding::new(
                    self.d.paths.repo_root.join("wt"),
                    "msmn/worker".into(),
                    "base".into(),
                    "a".into(),
                    BindingStatus::Attached,
                ),
            );
            self.d.wt_agg.insert(
                self.worker,
                crate::worktree::Aggregate { merged: true, tip: "a".into(), ..Default::default() },
            );
            self.d.crown_observed_merge(self.worker);
            assert!(!self.d.crown_watched.contains(&self.worker));
        }

        fn queue(&mut self, sid: uuid::Uuid, held: bool) -> mesimon_core::command::AgentAskedView {
            let cmd = Command::AgentAskTicket {
                key: "T-2".into(),
                text: "private unsent words".into(),
                seen: Some(self.d.seen_token(self.worker)),
                plan: false,
                deliver: Deliver::Idle,
                expect_secs: None,
            };
            let reply = self.d.handle_agent(sid, cmd);
            let Response::AgentAsked { held_for_person, asked: Some(ask), .. } = reply else {
                panic!("{reply:?}")
            };
            assert_eq!(held_for_person, held);
            assert_eq!(ask.status, "queued");
            ask
        }

        fn read_ask(&mut self, sid: uuid::Uuid) -> mesimon_core::command::AgentAskedView {
            let reply = self.d.handle_agent(
                sid,
                Command::AgentReadTicket { key: "T-2".into(), plan: false, full: false },
            );
            let Response::AgentTicket { ticket } = reply else { panic!("{reply:?}") };
            ticket.asked.expect("the crown must still see its ask")
        }

        fn restart(&self) -> Bed {
            let saved = serde_json::to_string(&self.d.ledger()).unwrap();
            assert!(!saved.contains("private unsent words"));
            let mut next = bed("restored");
            next.d.board.sessions = self.d.board.sessions.clone();
            next.d.restore_crown(serde_json::from_str(&saved).unwrap());
            next
        }

        fn check_restart(&self, sid: uuid::Uuid, id: &str) {
            let mut next = self.restart();
            let dropped = next.read_ask(sid);
            assert_eq!(dropped.ask, id);
            assert_eq!((dropped.status.as_str(), dropped.by.as_str()), ("dropped", "board"));
            assert_eq!(dropped.why, "the board restarted before sending the words");
            assert!(next.d.queued.is_empty());
            let text = next.d.crown_wake_text();
            assert!(text.contains(&format!("ask {id}: dropped — {}", dropped.why)), "{text}");
            assert!(mesimon_core::crownact::parse_wake(&text, Some("T-1")).is_some());
            next.d.crown_wakes.clear();
            let mut again = next.restart();
            assert!(again.d.crown_wakes.is_empty());
            assert_eq!(again.read_ask(sid).ask, id);
        }
    }

    #[test]
    fn restart_after_merge_ask_and_rewatch() {
        let (mut b, sid) = personal_worker();
        b.watch(sid);
        b.merge();
        b.d.await_notice_turn(b.worker);
        let receipt = b.queue(sid, true);
        b.watch(sid);
        b.d.board.sessions[0].state = SessionState::Idle { stop_reason: StopReason::EndTurn };
        assert!(b.d.hear_stepped());
        b.d.drain_queue();
        let held = b.read_ask(sid);
        assert_eq!(held.ask, receipt.ask);
        assert_eq!(held.status, "queued");
        assert!(receipt.why.contains("watch_ticket"), "{receipt:?}");
        assert!(held.why.contains("^y"), "{held:?}");
        b.check_restart(sid, &receipt.ask);
    }

    #[test]
    fn watched_first_ask_can_be_dispatched_and_taken_once() {
        let (mut b, sid) = personal_worker();
        b.watch(sid);
        let ask = b.queue(sid, false);
        let entry = b.d.queued.remove(0);
        assert!(entry.sends && !entry.held_for_person());
        b.d.crown_ask_sent(SeatKey::primary(b.worker), b.seat, false, Some(entry.text));
        let id = b.d.crown_ask_sent_id(SeatKey::primary(b.worker)).unwrap();
        assert_eq!(id.to_string(), ask.ask);
        assert!(b.d.crown_ask_handed(SeatKey::primary(b.worker), id));
        let turn = b.d.turn_asks.remove(SeatKey::primary(b.worker));
        b.d.crown_ask_turn_ended(SeatKey::primary(b.worker), turn);
        assert_eq!(b.read_ask(sid).status, "taken");
        assert_eq!(b.d.board.ticket(b.worker).unwrap().asks_sent, 1);
        assert!(b.restart().d.crown_wakes.is_empty());
    }

    #[test]
    fn restart_while_watched_ask_waits_for_idle() {
        let (mut b, sid) = personal_worker();
        b.watch(sid);
        let ask = b.queue(sid, false);
        assert!(ask.why.is_empty());
        b.check_restart(sid, &ask.ask);
    }

    #[test]
    fn live_hold_reason_follows_merge_or_question() {
        for question in [false, true] {
            let (mut b, sid) = personal_worker();
            b.watch(sid);
            let ask = b.queue(sid, false);
            if question {
                b.d.hold_queued_on_question(b.seat);
            } else {
                b.merge();
            }
            let held = b.read_ask(sid);
            assert_eq!(held.ask, ask.ask);
            assert!(
                held.why.contains(if question { "question" } else { "watch_ticket" }),
                "{held:?}"
            );
        }
    }

    #[test]
    fn held_pane_ask_is_dropped_when_the_worker_parks_or_exits() {
        for state in [SessionState::Sleeping, SessionState::Exited { reason: ExitReason::Crashed }]
        {
            let (mut b, sid) = personal_worker();
            let ask = b.queue(sid, true);
            b.d.board.sessions[0].state = state;
            assert!(b.d.sweep_queue());
            let dropped = b.read_ask(sid);
            assert_eq!(dropped.ask, ask.ask);
            assert_eq!(dropped.status, "dropped");
            assert!(!dropped.why.is_empty());
            assert!(b.restart().d.crown_wakes.is_empty());
        }
    }

    #[test]
    fn crown_board_seat_facts_on_120_tickets() {
        let mut b = bed("board-bytes");
        for n in 4..=120 {
            b.d.board.tickets.push(ticket(n, &format!("T-{n}")));
        }
        // Sixteen occupied seats in a board of 120, including sleeping and exited.
        for n in 4..=18 {
            let mut seat = b.d.board.sessions[0].clone();
            seat.ticket = ulid::Ulid(n);
            seat.id = uuid::Uuid::from_u128(n);
            seat.kind = SessionKind::Codex;
            seat.state = if n % 2 == 0 {
                SessionState::Sleeping
            } else {
                SessionState::Exited { reason: ExitReason::Crashed }
            };
            seat.tier = "custom".into();
            seat.active_tier = Some(mesimon_core::tier::ActiveTier {
                name: "Carbon".into(),
                model: None,
                effort: Default::default(),
            });
            b.d.board.sessions.push(seat);
        }
        b.ask(Stage::Handed, true);
        let board = serde_json::to_value(b.d.agent_board_view(b.crown, true)).unwrap();
        let bytes = serde_json::to_vec(&board).unwrap().len();
        let mut base = board.clone();
        assert!(base.as_object_mut().unwrap().remove("seats_about").unwrap().is_string());
        let rows = base["tickets"].as_array_mut().unwrap();
        assert_eq!(rows.len(), 120);
        assert_eq!(rows.iter().filter(|r| r["provider"].is_string()).count(), 16);
        for row in rows {
            let object = row.as_object_mut().unwrap();
            for name in ["provider", "tier", "queued", "in_flight"] {
                object.remove(name);
            }
        }
        let old = serde_json::to_vec(&base).unwrap().len();
        println!("120-ticket list_board: {old} -> {bytes} bytes (+{})", bytes - old);
        assert!(bytes > old && bytes - old < 900);
        let row = |board: &serde_json::Value, key: &str| {
            board["tickets"].as_array().unwrap().iter().find(|r| r["key"] == key).unwrap().clone()
        };
        assert_eq!(row(&board, "T-2")["in_flight"], 1);
        assert_eq!(row(&board, "T-5")["tier"], "Carbon");
        assert_eq!(row(&board, "T-5")["provider"], "codex");
        // A single turn can settle many steers. Their IDs and history never grow a row.
        let ledger = b.d.crown_asks.get_mut(SeatKey::primary(b.worker)).unwrap();
        for _ in 0..100 {
            let mut settled = CrownAsk::queued(b.crown, 0);
            settled.set(Stage::Taken, 1);
            ledger.push(settled);
        }
        assert_eq!(
            serde_json::to_value(b.d.agent_board_view(b.crown, true)).unwrap()["tickets"],
            board["tickets"]
        );
        let worker = serde_json::to_value(b.d.agent_board_view(b.worker, false)).unwrap();
        assert_eq!(worker["tickets"], base["tickets"]);
        assert!(worker.get("seats_about").is_none());
        b.d.board.sessions[0].state = SessionState::Exited { reason: ExitReason::Crashed };
        b.d.board.sessions[0].tier.clear();
        let mut exited = b.d.agent_ticket_view(b.worker).unwrap();
        b.d.crown_reads(&mut exited, b.worker, false);
        assert_eq!(exited.provider.as_deref(), Some("claude"));
        assert_eq!(exited.tier.unwrap().name, "claude");
        b.d.board.sessions[0].tier = "old custom".into();
        assert_eq!(b.d.seat_before(SeatKey::primary(b.worker)).unwrap().tier, None);
        b.d.board.sessions[0].state = SessionState::Exited { reason: ExitReason::Dismissed };
        assert_eq!(b.d.seat_before(SeatKey::primary(b.worker)), None);
    }

    #[test]
    fn a_short_note_index_keeps_the_working_state_outstanding_ask_and_told_hand() {
        let mut b = bed("short-note-index");
        let mut crown = b.d.board.session(b.seat).unwrap().clone();
        crown.id = uuid::Uuid::new_v4();
        crown.ticket = b.crown;
        let sid = crown.id;
        b.d.board.sessions.push(crown);
        for n in 1..=6 {
            assert!(matches!(
                b.d.write_note(b.worker, None, format!("Review {n}"), None, &Principal::Local),
                Response::NoteWritten { .. }
            ));
        }
        let ask = b.ask(Stage::Sent, true);
        b.d.crown_hands.insert(
            SeatKey::primary(b.worker),
            crownwake::ToldHand {
                id: None,
                reason: "Publish the review?".into(),
                told_ms: now_ms(),
            },
        );
        for full in [false, true] {
            let read = Command::AgentReadTicket { key: "T-2".into(), plan: false, full };
            let Response::AgentTicket { ticket } =
                b.d.handle_agent_for_reader(sid, read, mesimon_core::command::MCP_PROTOCOL)
            else {
                panic!("crown keyed read")
            };
            assert_eq!(ticket.notes_omitted, (!full).then_some(1));
            assert_eq!(ticket.state.unwrap().state, "working");
            let asked = ticket.asked.unwrap();
            assert_eq!(asked.status, "sent");
            assert_eq!(asked.ask, ask.to_string());
            assert_eq!(ticket.told_hand.unwrap().reason, "Publish the review?");
        }
    }

    #[test]
    fn a_workers_own_tag_stays_out_of_the_next_crown_move() {
        let mut b = bed("own-tag");
        b.d.board.register_tag(2, "READY").unwrap();
        let crown_seat = uuid::Uuid::from_u128(1256);
        let mut crown = b.d.board.session(b.seat).unwrap().clone();
        crown.id = crown_seat;
        crown.ticket = b.crown;
        b.d.board.sessions.push(crown);

        for (remove, column) in [(false, "REVIEW"), (true, "IN PROGRESS")] {
            let tag =
                Command::AgentTagTicket { name: "READY".into(), group: None, remove, key: None };
            let tagged = b.d.handle_agent(b.seat, tag);
            assert!(matches!(tagged, Response::AgentTagged { seen: None, .. }), "{tagged:?}");
            let mov = Command::AgentMoveTicket {
                key: Some("T-2".into()),
                seen: Some(b.d.seen_token(b.worker)),
                to_column: column.into(),
                before: None,
                idempotency_key: None,
            };
            let moved = b.d.handle_agent(crown_seat, mov);
            assert!(matches!(moved, Response::AgentMoved { .. }), "{moved:?}");
        }

        let acts = crate::crownacts::read(&b.d.paths.crown_acts_file());
        let moves: Vec<_> = acts.iter().map(|a| (a.act.as_str(), a.detail.as_str())).collect();
        assert_eq!(moves, [("moved", "REVIEW"), ("moved", "IN PROGRESS")]);
    }

    /// The crown's acts land in `crown-acts.jsonl` (T-1162) with what the
    /// page says of them: the column a move put the ticket in, the words'
    /// key an ask carried, and what started the crown's turn — the board's
    /// wake when the crown's prompt is its words, a person otherwise.
    #[test]
    fn the_crown_s_acts_are_kept_with_their_object_and_their_cause() {
        use mesimon_core::crownact::{words_key, Cause, WOKE_CROWN};
        let mut b = bed("acts");
        let (crown, worker) = (b.crown, b.worker);
        b.d.board.crown = Some(crown);
        // The board's wake went in, and the crown's prompt is its words.
        b.d.crown_heard_road(
            crown,
            WOKE_CROWN,
            "T-2 \"x\" delivered",
            words_key("wake words here"),
        );
        b.d.frame_words = Some("wake  words\nhere".into());
        b.d.crown_prompted(crown);
        b.d.board.ticket_mut(worker).unwrap().column = "REVIEW".into();
        b.d.crown_mark(crown, worker, "moved");
        // A person's words next: the turn is theirs.
        b.d.frame_words = Some("move it back".into());
        b.d.crown_prompted(crown);
        let extra = super::ActExtra { words: Some(words_key("fix it")), ..Default::default() };
        b.d.crown_mark_with(crown, worker, "asked", extra);
        // The ask going out is the same act, and the bolt's `woke` none.
        b.d.crown_mark(crown, worker, "sent");
        b.d.crown_mark(worker, crown, "woke");
        let acts = crate::crownacts::read(&b.d.paths.crown_acts_file());
        let said: Vec<_> =
            acts.iter().map(|a| (a.act.as_str(), a.ticket, a.cause.clone())).collect();
        let wake = Cause::Wake { news: "T-2 \"x\" delivered".into() };
        assert_eq!(
            said,
            vec![
                (WOKE_CROWN, crown, None),
                ("moved", worker, Some(wake)),
                ("asked", worker, Some(Cause::Person)),
            ]
        );
        assert_eq!(acts[0].words, Some(words_key("wake words here")));
        assert_eq!(acts[1].detail, "REVIEW");
        assert_eq!(acts[2].words, Some(words_key("fix it")));
        assert!(acts.iter().all(|a| a.crown == crown));
    }

    /// A steer beside the ask out: both records held, the idle rule still
    /// refuses naming the first, the steer's ack leaves the turn the
    /// first's, and that turn's end takes the first and releases the steer.
    #[test]
    fn a_steer_rides_beside_the_ask_out_and_the_turn_s_end_is_the_first_s() {
        let mut b = bed("steer");
        let first = b.ask(Stage::Handed, true);
        let crown = b.crown;
        b.d.mark_turn(
            SeatKey::primary(b.worker),
            TurnAsk::Asked { crown, ask: first, said: Said::Handed },
        );
        let steer = b.ask(Stage::Sent, false);
        assert_eq!(
            b.d.crown_asks[SeatKey::primary(b.worker)].len(),
            2,
            "the first stays beside the steer"
        );
        assert_eq!(b.d.seat_before(SeatKey::primary(b.worker)).unwrap().in_flight, 2);
        let refusal = b.d.crown_ask_blocks(SeatKey::primary(b.worker), "T-2", false).unwrap();
        assert!(refusal.contains(&first.to_string()), "the oldest out is named: {refusal}");
        // The steer's prompt hook: a mark, which leaves the turn the first's.
        b.d.crown_ask_acked(SeatKey::primary(b.worker), b.seat, steer, None);
        assert_eq!(
            b.d.turn_asks.get(SeatKey::primary(b.worker)),
            Some(&TurnAsk::Asked { crown, ask: first, said: Said::Handed })
        );
        let v = b.d.crown_asked_view(SeatKey::primary(b.worker)).unwrap();
        assert_eq!((v.ask.as_str(), v.status.as_str()), (steer.to_string().as_str(), "sent"));
        let earlier: Vec<_> = v.earlier.iter().map(|e| (e.ask.clone(), e.status.clone())).collect();
        assert_eq!(earlier, [(first.to_string(), "handed".to_string())]);
        assert_eq!(b.d.crown_asks_beside(SeatKey::primary(b.worker)), [format!("{first} handed")]);
        // The turn's end: the first's word is `taken`, and nothing blocks.
        let asked = b.d.turn_asks.remove(SeatKey::primary(b.worker));
        let said = b.d.crown_ask_turn_ended(SeatKey::primary(b.worker), asked);
        assert_eq!(said, Some(TurnAsk::Asked { crown, ask: first, said: Said::Taken }));
        assert_eq!((b.word_of(first), b.word_of(steer)), ("taken", "sent"));
        assert_eq!(
            b.d.crown_ask_blocks(SeatKey::primary(b.worker), "T-2", false),
            None,
            "the steer went into that turn"
        );
        assert!(b.d.crown_asked_view(SeatKey::primary(b.worker)).unwrap().released);
        assert_eq!(b.d.seat_before(SeatKey::primary(b.worker)).unwrap().in_flight, 0);
        // The next ask drops what no longer blocks.
        let next = b.ask(Stage::Queued, false);
        let ids: Vec<_> = b.d.crown_asks[SeatKey::primary(b.worker)].iter().map(|a| a.id).collect();
        assert_eq!(ids, [next]);
    }

    /// T-1281, T-1274's and T-1282's asks on 2026-11-16: words handed into a
    /// turn already running read `taken` once that turn ends, whether the
    /// turn carries them (the one ask out) or another ask beside them. The
    /// wake keeps the turn's own word, `handed`: the words did not start
    /// it. Before, the record was released and read `handed` for good, and
    /// `crown.json` kept it.
    #[test]
    fn a_steer_handed_into_a_running_turn_is_taken_at_that_turn_s_end() {
        let mut b = bed("steer-taken");
        let crown = b.crown;
        // The one ask out, steered into the running turn and handed there.
        let steer = b.ask(Stage::Sent, false);
        assert!(b.d.crown_ask_handed(SeatKey::primary(b.worker), steer));
        assert_eq!(
            b.d.turn_asks.get(SeatKey::primary(b.worker)),
            Some(&TurnAsk::Asked { crown, ask: steer, said: Said::Handed })
        );
        let asked = b.d.turn_asks.remove(SeatKey::primary(b.worker));
        let said = b.d.crown_ask_turn_ended(SeatKey::primary(b.worker), asked);
        assert_eq!(said, Some(TurnAsk::Asked { crown, ask: steer, said: Said::Handed }));
        assert_eq!(b.word_of(steer), "taken", "the turn it went into ended");
        assert_eq!(b.d.crown_ask_blocks(SeatKey::primary(b.worker), "T-2", false), None);
        assert!(b.d.kept_crown_asks().is_empty(), "nothing out is kept");
        // A steer handed beside the ask the turn carries is taken with it.
        let first = b.ask(Stage::Handed, true);
        b.d.mark_turn(
            SeatKey::primary(b.worker),
            TurnAsk::Asked { crown, ask: first, said: Said::Handed },
        );
        let beside = b.ask(Stage::Sent, false);
        assert!(b.d.crown_ask_handed(SeatKey::primary(b.worker), beside));
        let asked = b.d.turn_asks.remove(SeatKey::primary(b.worker));
        let said = b.d.crown_ask_turn_ended(SeatKey::primary(b.worker), asked);
        assert_eq!(said, Some(TurnAsk::Asked { crown, ask: first, said: Said::Taken }));
        assert_eq!((b.word_of(first), b.word_of(beside)), ("taken", "taken"));
        assert!(b.d.kept_crown_asks().is_empty());
    }

    /// Round 1, ST2's sequence on the real mod: a held submit out, a steer
    /// (a fill) into the running turn and its prompt hook, then the submit's
    /// `entered` before the board saw that turn end (the engine's Stop and
    /// the held prompt 0.3 s apart, inside the settle). The submit takes the
    /// turn's mark, the one end the board sees takes it and names it, the
    /// steer is released, and nothing blocks after.
    #[test]
    fn a_held_submit_entered_after_a_steer_takes_the_turn_it_starts() {
        let mut b = bed("held");
        let crown = b.crown;
        let held = b.ask(Stage::Sent, true);
        b.d.crown_asks.get_mut(SeatKey::primary(b.worker)).unwrap()[0].submit = true;
        let steer = b.ask(Stage::Sent, false);
        b.d.crown_ask_acked(SeatKey::primary(b.worker), b.seat, steer, None);
        assert_eq!(
            b.d.turn_asks.get(SeatKey::primary(b.worker)),
            Some(&TurnAsk::Asked { crown, ask: steer, said: Said::Sent })
        );
        assert!(b.d.crown_ask_handed(SeatKey::primary(b.worker), held));
        assert_eq!(
            b.d.turn_asks.get(SeatKey::primary(b.worker)),
            Some(&TurnAsk::Asked { crown, ask: held, said: Said::Handed }),
            "the submit's own turn takes the mark"
        );
        let asked = b.d.turn_asks.remove(SeatKey::primary(b.worker));
        let said = b.d.crown_ask_turn_ended(SeatKey::primary(b.worker), asked);
        assert_eq!(said, Some(TurnAsk::Asked { crown, ask: held, said: Said::Taken }));
        assert_eq!((b.word_of(held), b.word_of(steer)), ("taken", "sent"));
        assert_eq!(b.d.crown_ask_blocks(SeatKey::primary(b.worker), "T-2", false), None);
        // A handed submit under another own-turn ask's mark is taken at
        // the end too, never left blocking.
        let a1 = b.ask(Stage::Handed, true);
        b.d.crown_asks.get_mut(SeatKey::primary(b.worker)).unwrap().last_mut().unwrap().submit =
            true;
        let a2 = b.ask(Stage::Handed, true);
        let mark = Some(TurnAsk::Asked { crown, ask: a2, said: Said::Handed });
        b.d.crown_ask_turn_ended(SeatKey::primary(b.worker), mark);
        assert_eq!((b.word_of(a1), b.word_of(a2)), ("taken", "taken"));
        assert_eq!(b.d.crown_ask_blocks(SeatKey::primary(b.worker), "T-2", false), None);
    }

    #[test]
    fn restoring_a_legacy_slash_enter_releases_only_the_matching_pane() {
        for (words, pane, clear) in [
            ("/clear", "100:%1", true),
            ("/clear", "100:%2", false),
            ("ordinary prompt", "100:%1", false),
        ] {
            let mut b = bed("legacy-slash");
            let ask = b.ask(Stage::Sent, true);
            b.d.crown_ask_mut(SeatKey::primary(b.worker), ask).unwrap().text = Some(words.into());
            let kept = b.d.kept_crown_asks();
            let rec = b.d.board.sessions.iter_mut().find(|r| r.id == b.seat).unwrap();
            rec.kind = SessionKind::Codex;
            rec.pane_key = Some(pane.into());
            rec.pending_submit = true;
            rec.codex_submit_sent = true;
            b.d.restore_crown_asks(kept);
            let rec = b.d.board.session(b.seat).unwrap();
            assert_eq!(rec.pending_submit, !clear);
            assert_eq!(rec.codex_submit_sent, !clear);
        }
    }

    /// The asks still out ride `crown.json` at their word and come back so
    /// after a restart; one a turn rode that no kept record names is
    /// `unknown`, as from a ledger an older build wrote.
    #[test]
    fn a_kept_ask_comes_back_at_its_word_and_an_unkept_one_unknown() {
        let mut b = bed("kept");
        let first = b.ask(Stage::Handed, true);
        let steer = b.ask(Stage::Sent, false);
        let kept = b.d.kept_crown_asks();
        assert_eq!(kept[SeatKey::primary(b.worker)].len(), 2);
        let text = serde_json::to_string(&kept).unwrap();
        let kept: SeatMap<Vec<KeptAsk>> = serde_json::from_str(&text).unwrap();
        // A second daemon on the same board, seat and pane: the restart.
        let mut again = bed("kept-again");
        let (w, c) = (again.worker, again.crown);
        let lost = ulid::Ulid::new();
        let other = ulid::Ulid(3);
        again.d.turn_asks.insert(
            SeatKey::primary(w),
            TurnAsk::Asked { crown: c, ask: first, said: Said::Handed },
        );
        again.d.turn_asks.insert(
            SeatKey::primary(other),
            TurnAsk::Asked { crown: c, ask: lost, said: Said::Sent },
        );
        again.d.restore_crown_asks(kept);
        assert_eq!((again.word_of(first), again.word_of(steer)), ("handed", "sent"));
        let v = again.d.crown_asked_view(SeatKey::primary(other)).unwrap();
        assert_eq!((v.ask.as_str(), v.status.as_str()), (lost.to_string().as_str(), "unknown"));
        assert_eq!(v.why, RESTORED_WHY);
        // The restart's look owns a kept ask's end: the tick settles nothing
        // for a worker it has yet to look at.
        again.d.board.sessions[0].state = SessionState::Idle { stop_reason: StopReason::EndTurn };
        again.d.crown_recheck.insert(SeatKey::primary(w), Default::default());
        assert!(!again.d.settle_crown_asks());
        assert_eq!(again.word_of(steer), "sent");
        again.d.crown_recheck.remove(SeatKey::primary(w));
        assert!(again.d.settle_crown_asks(), "an untracked paste at an idle agent settles");
        assert_eq!(again.word_of(steer), "unknown");
        assert_eq!(again.word_of(first), "handed", "handed in its own pane waits for its end");
    }

    /// Round 1: the steer's exception asks for a turn the board observed
    /// running. With a submit still out, `now` and `immediately` pass it at
    /// a proven `Running` agent the crown sends to (one it started, or a
    /// person's whose ticket it watches, T-734), and nowhere else: not a
    /// guessed run, `Failed`, `Unknown`, `Spawning`, an idle (background
    /// tasks or not), a dialog, a parked seat, an unwatched person's agent,
    /// or `idle`.
    #[test]
    fn a_steer_needs_a_turn_observed_running() {
        let mut b = bed("admits");
        b.d.board.sessions[0].started_by = Some(b.crown);
        let mut a = CrownAsk::queued(b.crown, 1);
        a.stage = Stage::Sent;
        a.submit = true;
        a.session = Some(b.seat);
        b.d.crown_asks.insert(SeatKey::primary(b.worker), vec![a]);
        let admits = |b: &Bed, deliver: Deliver| {
            let seat = b.d.seat_of(b.worker);
            let sends = b.d.crown_ask_hold(b.crown, SeatKey::primary(b.worker), &seat).is_none();
            b.d.steer(&seat, deliver, sends) == Steer::Admits
        };
        let set = |b: &mut Bed, state: SessionState, confidence: Confidence| {
            b.d.board.sessions[0].state = state;
            b.d.board.sessions[0].confidence = confidence;
        };
        set(&mut b, SessionState::Running, Confidence::High);
        assert!(admits(&b, Deliver::Now) && admits(&b, Deliver::Immediately));
        assert!(!admits(&b, Deliver::Idle), "idle keeps the rule");
        assert!(
            b.d.crown_ask_blocks(SeatKey::primary(b.worker), "T-2", false).is_some(),
            "the submit is out"
        );
        set(&mut b, SessionState::Running, Confidence::Low);
        assert!(!admits(&b, Deliver::Now), "a run guessed off the tail");
        for state in [
            SessionState::Failed { reason: mesimon_core::board::FailReason::Server },
            SessionState::Unknown { reason: UnknownReason::DaemonRestarted },
            SessionState::Spawning,
            SessionState::Idle { stop_reason: StopReason::EndTurn },
            SessionState::Idle { stop_reason: StopReason::Background },
            SessionState::RequiresAction { reason: Reason::Permission },
            SessionState::Sleeping,
        ] {
            set(&mut b, state.clone(), Confidence::High);
            assert!(!admits(&b, Deliver::Now), "{state:?}");
            assert!(!admits(&b, Deliver::Immediately), "{state:?}");
        }
        // A person's agent: held for a person unless the crown watches its
        // ticket, which sends to it as to one it started (T-734, round 2).
        set(&mut b, SessionState::Running, Confidence::High);
        b.d.board.sessions[0].started_by = None;
        assert!(!admits(&b, Deliver::Now), "an unwatched person's agent");
        b.d.crown_watched.insert(b.worker);
        assert!(admits(&b, Deliver::Now), "a watched person's agent");
        assert!(admits(&b, Deliver::Immediately), "a watched person's agent");
    }

    /// T-1282, simbly 2026-11-16: a watcher's one long turn ran across a
    /// restart on the mod road. The tail brought it back `Running` at Low,
    /// no `UserPromptSubmit` comes inside a turn, and the agent's own
    /// `PostToolUse` frames moved nothing, so every steer was refused for
    /// 40 minutes in the first ask's words ("a plugin's prompt when the
    /// running turn ends"), which were not the reason. Unproven, the steer
    /// is refused naming the restart and the step that lifts it; the
    /// agent's own next tool step (here relayed by its mod) proves the turn
    /// and admits it; a subagent's does not.
    #[test]
    fn a_steer_into_a_restored_turn_waits_for_the_agent_s_own_step() {
        let mut b = bed("restored-turn");
        let seat = b.seat;
        let rec = &mut b.d.board.sessions[0];
        rec.started_by = Some(b.crown);
        rec.road = Road::Mod;
        rec.state = SessionState::Running;
        rec.confidence = Confidence::Low;
        b.d.machines.insert(seat, Machine::restore(SessionState::Running, Confidence::Low, 1_000));
        let mut a = CrownAsk::queued(b.crown, 1);
        a.stage = Stage::Handed;
        a.submit = true;
        a.session = Some(b.seat);
        b.d.crown_asks.insert(SeatKey::primary(b.worker), vec![a]);
        let verdict = |b: &Bed, deliver: Deliver| {
            let seat = b.d.seat_of(b.worker);
            let sends = b.d.crown_ask_hold(b.crown, SeatKey::primary(b.worker), &seat).is_none();
            b.d.steer(&seat, deliver, sends)
        };
        assert_eq!(verdict(&b, Deliver::Now), Steer::Unseen);
        assert_eq!(verdict(&b, Deliver::Immediately), Steer::Unseen);
        assert_eq!(verdict(&b, Deliver::Idle), Steer::No, "idle is a resend");
        let refusal = b.d.crown_ask_blocks(SeatKey::primary(b.worker), "T-2", true).unwrap();
        assert!(refusal.contains("has not seen its turn running since the board restarted"));
        assert!(refusal.contains("next tool step"), "{refusal}");
        assert!(!refusal.contains("plugin's prompt"), "{refusal}");
        // `Unknown` after a restart reads the same; a stale demotion's does not.
        b.d.board.sessions[0].state =
            SessionState::Unknown { reason: UnknownReason::DaemonRestarted };
        assert_eq!(verdict(&b, Deliver::Now), Steer::Unseen);
        b.d.board.sessions[0].state = SessionState::Unknown { reason: UnknownReason::NoSignal };
        assert_eq!(verdict(&b, Deliver::Now), Steer::No);
        b.d.board.sessions[0].state = SessionState::Running;
        let step = |b: &mut Bed, payload: serde_json::Value| {
            b.d.on_mod_hook(HookFrame {
                session: seat.to_string(),
                event: "PostToolUse".into(),
                reason: None,
                pane: None,
                road: Road::Mod,
                payload,
            });
        };
        step(&mut b, serde_json::json!({ "tool_name": "Bash", "agent_id": "sub-1" }));
        assert_eq!(b.d.board.sessions[0].confidence, Confidence::Low, "a subagent's step");
        assert_eq!(verdict(&b, Deliver::Now), Steer::Unseen);
        step(&mut b, serde_json::json!({ "tool_name": "Bash" }));
        let rec = &b.d.board.sessions[0];
        assert_eq!((&rec.state, rec.confidence), (&SessionState::Running, Confidence::High));
        assert_eq!(verdict(&b, Deliver::Now), Steer::Admits, "the agent's own step proves it");
        assert_eq!(verdict(&b, Deliver::Immediately), Steer::Admits);
    }

    /// A watch ends at the merge (T-712), and a branch an earlier PR merged
    /// is not one (T-1071): a later PR's news on it — its binding, its
    /// pipeline, an answer — kept the branch `merged` and ended the watch
    /// before that PR's own merge, which then woke nobody.
    #[test]
    fn a_watch_outlives_news_on_a_branch_already_merged() {
        use super::super::crownwake::{ForgeNews, WakeCause};
        let mut b = bed("watch-merged");
        b.d.board.sessions[0].started_by = None;
        b.d.crown_watched.insert(b.worker);
        b.d.wt_agg.insert(
            b.worker,
            crate::worktree::Aggregate { merged: true, tip: "a".into(), ..Default::default() },
        );
        let news = |w: &Bed, words: &str, merged: bool| ForgeNews {
            worker: w.worker,
            words: words.into(),
            late: false,
            merged,
            followed: false,
        };
        // Watched afresh: nothing heard of the worker yet, its branch merged.
        let first = news(&b, "pipeline passed !2", false);
        b.d.hear_forge(vec![first]);
        assert!(b.d.crown_watched.contains(&b.worker), "the first line, no merge in it");
        // Heard at that tip since: an answer and more news keep the watch.
        b.d.note_crown_wake(SeatKey::primary(b.worker), WakeCause::Answered, None, None);
        let again = news(&b, "review approved !2", false);
        b.d.hear_forge(vec![again]);
        assert!(b.d.crown_watched.contains(&b.worker), "news on a merged branch");
        // The PR's merge is the line that ends it.
        let merged = news(&b, "merged !2", true);
        b.d.hear_forge(vec![merged]);
        assert!(!b.d.crown_watched.contains(&b.worker), "the merge ends the watch");
    }

    /// Every road that says a merge still ends a watch (T-712, T-1071):
    /// the flags' landing with nothing heard before, a turn's line whose
    /// branch turned merged, and a merge at a new tip on a branch merged
    /// before.
    #[test]
    fn a_watch_ends_on_each_road_that_says_a_merge() {
        use super::super::crownwake::{tests::branch, WakeCause};
        let told = |tip: &str, merge: &'static str| branch(tip, merge, 1, "REVIEW");
        let watched = |name: &str| {
            let mut b = bed(name);
            b.d.board.sessions[0].started_by = None;
            b.d.crown_watched.insert(b.worker);
            b
        };
        // The flags flip a branch the crown never heard of: `hear_merges`.
        let mut b = watched("watch-flags");
        b.d.wt_agg.insert(
            b.worker,
            crate::worktree::Aggregate { merged: true, tip: "a".into(), ..Default::default() },
        );
        b.d.crown_landed.push(b.worker);
        b.d.hear_merges();
        assert!(!b.d.crown_watched.contains(&b.worker), "the flags' landing");
        // A turn's line from `ahead` to `merged`.
        let mut b = watched("watch-turn");
        let (from, to) = (told("a", "ahead"), told("a", "merged"));
        b.d.note_crown_wake(SeatKey::primary(b.worker), WakeCause::Delivered, Some(from), Some(to));
        assert!(!b.d.crown_watched.contains(&b.worker), "the branch turned merged");
        // Merged before at `a`, merged again at `b`.
        let mut b = watched("watch-tip");
        let (from, to) = (told("a", "merged"), told("b", "merged"));
        b.d.note_crown_wake(SeatKey::primary(b.worker), WakeCause::Delivered, Some(from), Some(to));
        assert!(!b.d.crown_watched.contains(&b.worker), "merged at a new tip");
        // Merged at the same tip as last heard: a finished turn is no merge.
        let mut b = watched("watch-same");
        let (from, to) = (told("a", "merged"), told("a", "merged"));
        b.d.note_crown_wake(SeatKey::primary(b.worker), WakeCause::Finished, Some(from), Some(to));
        assert!(b.d.crown_watched.contains(&b.worker), "nothing merged since");
    }

    #[test]
    fn queued_identity_and_dispatched_receipts_survive_but_taken_and_unknown_expire() {
        let mut a = CrownAsk::queued(ulid::Ulid::new(), 7);
        let queued = KeptAsk::of(&a).unwrap();
        assert_eq!(queued.queued, Some(true));
        assert!(matches!(queued.record().stage, Stage::Dropped { by: "board", .. }));
        a.stage = Stage::Handed;
        a.frame = Some("F1".into());
        a.submit = true;
        let k = KeptAsk::of(&a).unwrap();
        let back = k.record();
        assert_eq!(
            (back.id, back.stage, back.frame, back.submit),
            (a.id, Stage::Handed, a.frame.clone(), true)
        );
        for stage in [Stage::Taken, Stage::Unknown { why: "x".into() }] {
            a.stage = stage;
            assert_eq!(KeptAsk::of(&a), None);
        }
    }

    /// The turn keeps the ask that rode it while that one is out; any other
    /// mark gives way as before.
    #[test]
    fn the_turn_keeps_the_ask_that_rode_it_only_while_it_is_out() {
        let c = ulid::Ulid::new();
        let mut first = CrownAsk::queued(c, 1);
        first.stage = Stage::Handed;
        let rode = TurnAsk::Asked { crown: c, ask: first.id, said: Said::Handed };
        let steer = TurnAsk::Asked { crown: c, ask: ulid::Ulid::new(), said: Said::Sent };
        let list = [first.clone()];
        assert!(keeps_turn(Some(&rode), &steer, &list));
        assert!(!keeps_turn(Some(&rode), &rode, &list), "its own mark");
        assert!(!keeps_turn(Some(&TurnAsk::Merge), &steer, &list));
        assert!(!keeps_turn(None, &steer, &list));
        assert!(!keeps_turn(Some(&rode), &steer, &[]), "the board no longer holds it");
        // A held submit entered after the steer: its own turn takes the
        // mark from the steer that rode the turn before (round 1, ST2).
        let mut held = CrownAsk::queued(c, 2);
        held.stage = Stage::Handed;
        held.submit = true;
        held.own_turn = true;
        let entered = TurnAsk::Asked { crown: c, ask: held.id, said: Said::Handed };
        assert!(!keeps_turn(Some(&rode), &entered, &[first.clone(), held]), "its own turn");
        first.released = true;
        assert!(!keeps_turn(Some(&rode), &steer, &[first]), "no longer out");
    }

    #[test]
    fn the_card_counts_a_requeued_claude_ask_once() {
        let mut b = bed("requeued-card-count");
        b.d.board.ticket_mut(b.worker).unwrap().column = "IN PROGRESS".into();
        b.d.crown_ask_queued(SeatKey::primary(b.worker), b.crown);
        b.d.crown_ask_sent(SeatKey::primary(b.worker), b.seat, false, Some("first".into()));
        let start = b.d.board.ticket(b.worker).unwrap().first_ask_ms.expect("first send");

        b.d.crown_ask_queued(SeatKey::primary(b.worker), b.crown);
        b.d.crown_ask_sent(SeatKey::primary(b.worker), b.seat, true, Some("second".into()));
        let id = b.d.crown_ask_sent_id(SeatKey::primary(b.worker)).unwrap();
        b.d.crown_ask_framed(b.seat, id, "F2".into());
        let (_, removed, words) = b.d.crown_ask_removed(b.seat, "F2").unwrap();
        assert_eq!(removed, id);
        b.d.crown_ask_sent(SeatKey::primary(b.worker), b.seat, false, Some(words));
        let t = b.d.board.ticket(b.worker).unwrap();
        assert_eq!(t.asks_sent, 3, "three dispatches");
        assert_eq!(b.d.board.card_ask_interval(t), None, "only two distinct asks");

        b.d.crown_ask_queued(SeatKey::primary(b.worker), b.crown);
        b.d.crown_ask_sent(SeatKey::primary(b.worker), b.seat, true, Some("third".into()));
        let t = b.d.board.ticket(b.worker).unwrap();
        assert_eq!(b.d.board.card_ask_interval(t), Some((3, start)));

        // If the work lands while the ask is back on the queue, its retry
        // belongs to the closed interval.
        let id = b.d.crown_ask_sent_id(SeatKey::primary(b.worker)).unwrap();
        b.d.crown_ask_framed(b.seat, id, "F3".into());
        let (_, _, words) = b.d.crown_ask_removed(b.seat, "F3").unwrap();
        b.d.board.ticket_mut(b.worker).unwrap().observe_ask_landing(Some("tip".into()));
        b.d.crown_ask_sent(SeatKey::primary(b.worker), b.seat, false, Some(words));
        let t = b.d.board.ticket(b.worker).unwrap();
        assert_eq!((t.ask_baseline, t.first_ask_ms), (t.asks_sent, None));
    }

    /// T-1025: the engine's removal of a held submit puts its ask back on
    /// the queue once, as the ticket's latest, words kept; by its frame and
    /// live pane alone; and a second removal, a record already put back, a
    /// handed one, or one that kept no words is nobody's to re-send.
    #[test]
    fn a_removed_submit_goes_back_to_queued_once_and_keeps_its_words() {
        let mut b = bed("removed");
        let first = b.ask(Stage::Handed, true);
        let held = b.ask(Stage::Sent, true);
        {
            let a = b.d.crown_asks.get_mut(SeatKey::primary(b.worker)).unwrap().last_mut().unwrap();
            a.submit = true;
            a.frame = Some("F7".into());
            a.text = Some("reply with mango".into());
        }
        // A steer beside it: the held one is no longer the latest.
        let steer = b.ask(Stage::Sent, false);
        assert_eq!(b.d.crown_ask_removed(b.seat, "F8"), None, "another frame");
        assert_eq!(b.d.crown_ask_removed(uuid::Uuid::from_u128(9), "F7"), None, "another seat");
        let got = b.d.crown_ask_removed(b.seat, "F7");
        assert_eq!(got, Some((SeatKey::primary(b.worker), held, "reply with mango".to_string())));
        let list = &b.d.crown_asks[SeatKey::primary(b.worker)];
        let ids: Vec<_> = list.iter().map(|a| a.id).collect();
        assert_eq!(ids, [first, steer, held], "the latest, for the queue's send to find");
        let a = list.last().unwrap();
        assert!(a.stage == Stage::Queued && a.again && !a.submit && a.frame.is_none());
        assert!(a.session.is_none() && a.pane.is_none() && !a.blocks());
        let v = b.d.crown_asked_view(SeatKey::primary(b.worker)).unwrap();
        assert_eq!(
            (v.ask.as_str(), v.status.as_str(), v.why.as_str()),
            (held.to_string().as_str(), "queued", REQUEUED_WHY)
        );
        let kept = KeptAsk::of(a).unwrap();
        assert_eq!(kept.id, held);
        assert_eq!(kept.text, None, "the requeued words stay off disk");
        // Sent again by the queue, into the seat, then removed a second time.
        {
            let a = b.d.crown_asks.get_mut(SeatKey::primary(b.worker)).unwrap().last_mut().unwrap();
            a.stage = Stage::Sent;
            a.session = Some(b.seat);
            a.pane = Some("100:%1".into());
            a.frame = Some("F9".into());
            a.submit = true;
        }
        assert_eq!(b.d.crown_ask_removed(b.seat, "F9"), None, "once");
        assert_eq!(b.word_of(held), "sent", "left for the refusal road to drop");
        // A handed one, or one with no words kept, is not re-sent either.
        {
            let list = b.d.crown_asks.get_mut(SeatKey::primary(b.worker)).unwrap();
            let a = list.iter_mut().find(|a| a.id == first).unwrap();
            a.frame = Some("F1".into());
            a.submit = true;
            a.text = Some("first".into());
            let s = list.iter_mut().find(|a| a.id == steer).unwrap();
            s.frame = Some("F2".into());
            s.submit = true;
        }
        assert_eq!(b.d.crown_ask_removed(b.seat, "F1"), None, "handed: the agent has them");
        assert_eq!(b.d.crown_ask_removed(b.seat, "F2"), None, "no words kept");
        // The end of a turn says nothing of a record back on the queue.
        {
            let a = b.d.crown_asks.get_mut(SeatKey::primary(b.worker)).unwrap().last_mut().unwrap();
            a.stage = Stage::Queued;
            a.session = None;
            a.pane = None;
            a.frame = None;
            a.submit = false;
        }
        let crown = b.crown;
        let said = b.d.crown_ask_turn_ended(
            SeatKey::primary(b.worker),
            Some(TurnAsk::Asked { crown, ask: held, said: Said::Sent }),
        );
        assert_eq!(said, None);
        assert_eq!(b.word_of(held), "queued");
        assert!(
            b.d.crown_asks[SeatKey::primary(b.worker)].last().unwrap().pane.is_none(),
            "bound to no pane"
        );
        // A newer ask of the crown's queued on the ticket: the removed one
        // drops as before, and the newer stays the latest.
        {
            let a = b.d.crown_asks.get_mut(SeatKey::primary(b.worker)).unwrap().last_mut().unwrap();
            a.stage = Stage::Sent;
            a.again = false;
            a.session = Some(b.seat);
            a.pane = Some("100:%1".into());
            a.frame = Some("F9".into());
            a.submit = true;
        }
        let newer = b.ask(Stage::Queued, false);
        assert_eq!(b.d.crown_ask_removed(b.seat, "F9"), None, "a newer ask waits");
        assert_eq!(b.d.crown_asks[SeatKey::primary(b.worker)].last().unwrap().id, newer);
    }
}
