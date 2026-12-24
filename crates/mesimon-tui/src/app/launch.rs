//! The launch the ticket page watches (T-1156): from the press to the
//! agent's box, what the board is doing — the worktree being made, its init
//! script, the agent starting — with the seconds each took as this client
//! saw them. Draw-side memory, like the shin's clock: a client that opens
//! the page mid-launch lists only the steps it saw begin, and never guesses
//! a duration it did not watch.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::time::Instant;

use mesimon_core::board::{SessionKind, SessionRecord, SessionState, StopReason};
use mesimon_core::seat::SeatKey;

use super::App;

/// What this client has seen of each ticket's launch.
#[derive(Default)]
pub(crate) struct Launches {
    seen: RefCell<HashMap<ulid::Ulid, Seen>>,
    /// Tickets last drawn with no agent at all: a launch that begins from
    /// here hatches the rail's egg.
    seats: RefCell<HashSet<ulid::Ulid>>,
}

#[derive(Clone, Copy, Default)]
struct Seen {
    worktree: Option<(Instant, Option<Instant>)>,
    init: Option<(Instant, Option<Instant>)>,
    agent: Option<Instant>,
    fresh: bool,
    /// The launch is a wake of a conversation (T-1611): its record had a
    /// transcript when the list began.
    woke: bool,
    /// When the list gave way to the agent's box: the ready hop's clock.
    ended: Option<Instant>,
}

/// One row of the launch list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    /// Under way, for this many whole seconds.
    Doing(u64),
    /// Over, in this many.
    Done(u64),
    /// Over, and how it went wrong: the init script's own words
    /// (`InitRun::detail`), `init failed ∙ exit 2`.
    Failed(String),
    /// Not begun.
    Todo,
}

/// The launch list, as the page draws it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Launch {
    /// The worktree being made, and its branch: absent on a ticket that
    /// starts in the checkout, or one whose worktree this client did not
    /// see being made.
    pub worktree: Option<(Step, String)>,
    /// The init script: absent where none ran while this client watched.
    pub init: Option<Step>,
    pub agent: Step,
    /// What becomes of the words in the box: `true` when mesimon sends
    /// them once the agent is ready (a start with an ask, a brief), `false`
    /// when the title waits there for the person's Enter.
    pub sends: bool,
    /// The launch began on a ticket with no agent: the rail's egg hatches.
    pub fresh: bool,
}

fn secs(from: Instant, to: Instant) -> u64 {
    to.saturating_duration_since(from).as_secs()
}

/// An agent on its way to its box: the pane up and the hook not yet
/// heard, or heard with the words mesimon owes it still unsent.
pub(crate) fn booting(rec: &SessionRecord) -> bool {
    rec.kind.is_agent()
        && (rec.state == SessionState::Spawning
            || (rec.state == SessionState::Idle { stop_reason: StopReason::Unknown }
                && rec.pending_submit))
}

/// Where the person sends what waits in an agent's box (`unsent_start`).
pub(crate) const OPENS: &str = "enter opens the session";

impl App {
    /// A spawn parked behind its worktree (M4): the binding queued or being
    /// made, and no agent on the ticket yet. The seat's press is spent.
    pub(crate) fn launch_parked(&self, ticket: ulid::Ulid) -> bool {
        self.board.live_agent(ticket).is_none()
            && self.wt_item(ticket).is_some_and(mesimon_core::command::WorktreeItem::making)
    }

    /// The ticket's launch as the page draws it, `None` once the agent is
    /// at its box (or before anything was pressed). Called by the draw: it
    /// stamps each step's start and end as it first sees them.
    pub(crate) fn launch(&self, ticket: ulid::Ulid) -> Option<Launch> {
        let now = Instant::now();
        let rec = self.board.live_agent(ticket);
        let wt = self.wt_item(ticket);
        let making = wt.is_some_and(mesimon_core::command::WorktreeItem::making);
        // `launch_parked`, off the two reads above.
        let parked = rec.is_none() && making;
        let boot = rec.is_some_and(booting);
        let mut seen = self.launches.seen.borrow_mut();
        if !parked && !boot {
            if let Some(s) = seen.get_mut(&ticket) {
                s.ended.get_or_insert(now);
            }
            if rec.is_none() {
                seen.remove(&ticket);
                self.launches.seats.borrow_mut().insert(ticket);
            }
            return None;
        }
        let from_seat = self.launches.seats.borrow_mut().remove(&ticket);
        let fresh = from_seat
            || rec.is_none()
            || rec.is_some_and(|r| r.typed_title.is_some() && r.transcript_path.is_none());
        let woke = rec.is_some_and(|r| r.transcript_path.is_some());
        let s = seen.entry(ticket).or_insert(Seen { fresh, woke, ..Seen::default() });
        if s.ended.is_some() {
            *s = Seen { fresh, woke, ..Seen::default() };
        }
        let init_running = making && wt.and_then(|w| w.detail.as_deref()) == Some(INIT_RUNNING);
        if making {
            s.worktree.get_or_insert((now, None));
        }
        if init_running {
            s.init.get_or_insert((now, None));
        }
        // A step ends the first frame something after it is seen.
        if let Some((_, end @ None)) = &mut s.worktree {
            if init_running || !making {
                *end = Some(now);
            }
        }
        if let Some((_, end @ None)) = &mut s.init {
            if !init_running {
                *end = Some(now);
            }
        }
        if boot {
            s.agent.get_or_insert(now);
        }
        let worktree = s.worktree.map(|(a, e)| {
            let step = e.map_or(Step::Doing(secs(a, now)), |e| Step::Done(secs(a, e)));
            (step, wt.map(|w| w.branch.clone()).unwrap_or_default())
        });
        let failed = wt
            .filter(|w| w.status == "attached")
            .and_then(|w| w.detail.clone())
            .filter(|d| d.starts_with("init "));
        let init = s.init.map(|(a, e)| match (e, failed) {
            (None, _) => Step::Doing(secs(a, now)),
            (Some(_), Some(words)) => Step::Failed(words),
            (Some(e), None) => Step::Done(secs(a, e)),
        });
        let agent = s.agent.map_or(Step::Todo, |a| Step::Doing(secs(a, now)));
        // A parked start sends words unless it is the `enter` road, whose
        // press also asked for the pane (`pending_spawn_focus`).
        let sends = rec.map_or_else(
            || !self.pending_spawn_focus.as_ref().is_some_and(|focus| focus.ticket == ticket),
            |r| r.pending_submit,
        );
        Some(Launch { worktree, init, agent, sends, fresh: s.fresh })
    }

    /// Whether `ticket`'s agy pane is inside an inline panel (`/artifact`,
    /// `/mcp`, `/tasks`, `/agents`, `/config`, `/model`) or a full-screen
    /// viewer (`ArtifactDetailModel`, `TaskDetailModel`, `SubagentDetailModel`),
    /// where a pasted prompt would go to the menu instead of the composer.
    pub(crate) fn agy_menu_held(&self, key: impl Into<SeatKey>) -> bool {
        let Some(rec) = self.board.seat(key) else { return false };
        rec.kind == SessionKind::Agy
            && !booting(rec)
            && !rec.on_trust_dialog()
            && !rec.on_agy_sign_in()
            && self.live_shot(rec.id).is_some_and(|s| s.agy_menu_open())
    }

    /// The ticket's agent's box holds words mesimon did not type (T-1156),
    /// or its agy pane has an open menu covering input,
    /// as the page's live window last saw it: a person's draft, a shell
    /// line, a paste, or `/artifact`. The title a start typed (`typed_title`, or the part
    /// of it the box shows) is mesimon's, and so are a launch's undelivered
    /// words, which Shift+Enter sends again.
    pub(crate) fn box_held(&self, key: impl Into<SeatKey>) -> bool {
        let key = key.into();
        let Some(rec) = self.board.seat(key) else { return false };
        // A launch's own words, waiting on the Enter mesimon owes them.
        if booting(rec) {
            return false;
        }
        if self.agy_menu_held(key) {
            return true;
        }
        let Some(text) = self.live_shot(rec.id).and_then(|s| s.box_text()) else { return false };
        let norm = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
        // Codex's own title stays held: its asks are no paste after it.
        let typed = rec.kind != SessionKind::Codex
            && rec.typed_title.as_deref().is_some_and(|t| norm(t).starts_with(&norm(&text)));
        !typed && self.unsent_of(key).is_none()
    }

    /// An agent that is up with nothing sent to it yet, in the page's words
    /// (T-2079); `None` from its first prompt on. The title is named only
    /// while it is known to be in the box: the window shows it there, or no
    /// person has been in the pane since it was typed.
    pub(crate) fn unsent_start(&self, rec: &SessionRecord) -> Option<&'static str> {
        if !rec.awaits_first_prompt || !rec.state.has_pane() || booting(rec) {
            return None;
        }
        let norm = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
        let waits = rec.typed_title.as_deref().is_some_and(|title| {
            match self.live_shot(rec.id).filter(|s| s.has_box()) {
                Some(shot) => shot.box_text().is_some_and(|t| norm(title).starts_with(&norm(&t))),
                None => !rec.title_opened,
            }
        });
        Some(if waits { "title typed, unsent" } else { "nothing sent yet" })
    }

    /// A wake of `ticket`'s conversation gave way to its agent's box a
    /// moment ago (T-1611): the page keeps the conversation, muted, while
    /// the pane's first capture is on its way, rather than an empty zone.
    /// The window's own wait (`live::GRACE` from its start, which is the
    /// list's end) is what ends it; this bounds a stale memory.
    pub(crate) fn just_woke(&self, ticket: ulid::Ulid) -> bool {
        let seen = self.launches.seen.borrow();
        seen.get(&ticket)
            .filter(|s| s.woke)
            .and_then(|s| s.ended)
            .is_some_and(|ended| ended.elapsed() < crate::live::GRACE * 2)
    }

    /// The ms since `ticket`'s launch gave way to its agent's box, while the
    /// ready hop still plays; `None` after, or for a launch this client did
    /// not watch.
    pub(crate) fn launch_ready_ms(&self, ticket: ulid::Ulid) -> Option<u64> {
        let seen = self.launches.seen.borrow();
        let s = seen.get(&ticket).filter(|s| s.fresh)?;
        let ms = s.ended?.elapsed().as_millis() as u64;
        crate::frame_clock::before(ms, crate::creature::ready_ms()).then_some(ms)
    }
}

/// The binding's detail while its init script runs (`server.rs`'s
/// `on_provision_init`).
pub(crate) const INIT_RUNNING: &str = mesimon_core::command::WorktreeItem::INIT_RUNNING;
/// Why Shift+Enter is held while an agy menu or viewer owns the pane's keys.
pub(crate) const HELD_MENU: &str = "held ∙ menu open in its pane ∙ enter opens the pane";
