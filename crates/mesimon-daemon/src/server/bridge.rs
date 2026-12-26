//! The mod road in the daemon (T-574): which road a Claude launch takes, the
//! commands queued for each session's mod and the bridge that polls them,
//! and the mod's frames, which since T-577 are the session's only frames
//! (no hook set rides a mod launch; T-574's shadow ended with it).
//!
//! Delivery is a long poll on purpose. The writer thread writes nothing to a
//! bridge: a bridge whose mod stopped reading (Claude on Ctrl+Z) would block
//! a push, and with it every board. `ModNext` answers at once when frames
//! wait and otherwise parks its reply, the way `answer_agent` parks its own
//! (T-569); the connection's thread does the write. A frame stays queued
//! until the bridge's next poll acks it, so delivery is at least once and the
//! mod drops a repeat by id. The ledger is memory-only — a queued pane ask
//! is, on purpose, and a mod's `submit` is its twin — and a frame belongs to
//! the pane it was queued for: a wake drops what the old pane never took.
//!
//! The turn roads (T-575, T-576) ride it: a prompt for a session whose mod
//! speaks `submit` goes down as one (`Daemon::mod_submit`), never typed into
//! the pane, and a question's answer as an `answer`. Each poll says what the
//! session's mod speaks (`ModNext::speaks`), so a session still on an older
//! mod is never sent a kind it would drop, and the paste road stays its road.
//!
//! `auto` takes the mod only where the mod is proven to load (T-598): a
//! launch whose mod never reports is relaunched on the hook set
//! (`relaunch_silent_mods`), and the probe learns that this Claude Code has
//! mods off, so the launches after it take the hook set at once. A mod that
//! loads and is kept from the hook events (T-650, a Team or Enterprise
//! account) is relaunched NATIVE (T-658): a bridge that polled with no
//! `SessionStart` behind it is the sign, the verdict is `ClassicOff`, and
//! every launch after carries the mod with `MESIMON_MOD_NATIVE=1`, which
//! reports from Claude Code's own events, and a one-entry hook set beside
//! it for the permission dialog, the one moment those events do not give.

use super::*;
use crate::hook_settings::HookSet;
use crate::modroad::{self, Probe, RoadVerdict, Verdict};
use mesimon_core::road::{
    ModCommand, ModFrame, NativeCompaction, Road, RoadPref, MOD_ANSWER, MOD_FILL, MOD_LOAD_FAILED,
    MOD_PONG, MOD_SAID, MOD_SUBMIT, MOD_USAGE,
};
use std::collections::VecDeque;

/// How long a ping waits for its pong.
pub(super) const PING_TIMEOUT_MS: u64 = 5_000;
/// The most of a sentence the record keeps (T-1111): a card shows two rows
/// and the ticket page's preview a screen, and the transcript's own copy
/// takes over whole. 16 KiB holds any sentence and most whole answers.
const SAID_MAX_BYTES: usize = 16 * 1024;
/// The most frames one session's mod may have waiting; past it the oldest
/// go, with a journal line.
pub(super) const OUTBOX_CAP: usize = 256;

pub(super) struct Queued {
    frame: ModFrame,
    hand: Option<(ulid::Ulid, uuid::Uuid)>,
    /// The pane the frame was queued for (`SessionRecord::pane_key`).
    pane: Option<String>,
    /// Handed to a bridge at least once (T-1674, Carbon B4): the mod may
    /// hold it, acked or not.
    sent: bool,
}

/// A bridge's poll, parked until a frame is queued for its session.
struct Waiter {
    reply: Sender<ClientReply>,
}

struct Ping {
    reply: Sender<ClientReply>,
    at_ms: u64,
}

/// A session's bridge as its last poll described it: the pane it polls
/// from, the kinds its mod reads, and when its first poll from that pane
/// came (epoch ms). Kept while that pane is the record's.
struct Bridge {
    pane: Option<String>,
    speaks: Vec<String>,
    since: u64,
}

/// What a Claude launch got from `Daemon::launch_road`: its road, the folder
/// `--plugin-dir` names when that is the mod, and which hook file rides argv
/// (`--settings`) — the whole set on `hooks`, the permission entries alone
/// beside a native mod (T-658), none for a mod that hears.
pub(super) struct Pick {
    pub(super) road: Road,
    pub(super) folder: Option<std::path::PathBuf>,
    pub(super) hook_set: HookSet,
}

impl Pick {
    /// The mod reports from Claude Code's native events (T-658): the pane's
    /// `MESIMON_MOD_NATIVE=1`, and the record's `native`.
    pub(super) fn native(&self) -> bool {
        self.hook_set == HookSet::PermissionOnly
    }
}

/// What the request in hand asked the writer to park (`Daemon::mod_park`).
pub(super) enum Park {
    Next { session: uuid::Uuid },
    Ping { id: String },
}

#[derive(Default)]
pub(super) struct ModRoad {
    /// Why the mod could not be laid, when it could not.
    pub(super) lay_error: Option<String>,
    probe: Option<Probe>,
    probing: bool,
    /// The last verdict written for `doctor`, so it is rewritten on change.
    verdict: Option<RoadVerdict>,
    outbox: HashMap<uuid::Uuid, VecDeque<Queued>>,
    waiters: HashMap<uuid::Uuid, Waiter>,
    pings: HashMap<String, Ping>,
    bridges: HashMap<uuid::Uuid, Bridge>,
    /// The records relaunched this daemon life and why (T-598, T-650): each
    /// once, and each keeps what its silence taught — the hook set alone, or
    /// the native mod (T-658) — until the daemon restarts.
    relaunched: HashMap<uuid::Uuid, Silence>,
    /// A mods-off verdict this daemon read at start: asked again once, before
    /// its six hours are up (T-598).
    recheck: bool,
    /// When each pane launched this daemon life began to wait for its
    /// bridge (T-879): its spawn. A pane the daemon inherited waits from
    /// `born`, since a restart forgets every bridge until it polls again.
    awaited: HashMap<uuid::Uuid, u64>,
    /// This daemon's start, epoch ms.
    born: u64,
}

impl ModRoad {
    /// At startup: the probe cache. The mod itself is laid the first time a
    /// launch or a probe needs it, so a board on `hooks` writes nothing.
    pub(super) fn start(paths: &Paths) -> Self {
        let probe = modroad::load_probe(paths);
        let recheck = probe.as_ref().is_some_and(Probe::claude_off);
        ModRoad { probe, recheck, born: now_ms(), ..Default::default() }
    }

    /// A bridge that has polled for `session`, speaking `speaks`, as its
    /// first poll seats one: for a test that needs a mod up.
    #[cfg(test)]
    pub(super) fn seat_bridge(&mut self, session: uuid::Uuid, speaks: &[&str]) {
        let speaks = speaks.iter().map(|k| k.to_string()).collect();
        self.bridges.insert(session, Bridge { pane: None, speaks, since: now_ms() });
    }

    /// A new daemon's outbox holds nothing for `session`.
    #[cfg(test)]
    pub(super) fn outbox_cleared(&mut self, session: uuid::Uuid) {
        self.outbox.remove(&session);
    }

    /// The frames queued for `session` that no bridge was handed yet.
    #[cfg(test)]
    pub(super) fn unhanded(&self, session: uuid::Uuid) -> usize {
        self.outbox.get(&session).map_or(0, |q| q.iter().filter(|f| !f.sent).count())
    }
}

/// Why a mod launch is judged silent (`relaunch_silent_mods`): its mod never
/// came up (T-598), or it came up and heard no `SessionStart` (T-650). Each
/// is a reason for the journal and the feed, and a verdict for the probe.
#[derive(Debug, Clone, Copy)]
enum Silence {
    /// No bridge `age` ms after the launch, with the composer shown.
    Unloaded { age: u64 },
    /// The bridge polled `polled` ms ago and no `SessionStart` followed.
    Deaf { polled: u64 },
}

impl Silence {
    fn reason(self) -> String {
        match self {
            Silence::Unloaded { age } => format!(
                "no SessionStart and no bridge from its mod {} s after the launch",
                age.div_ceil(1000)
            ),
            Silence::Deaf { polled } => format!(
                "no SessionStart from its mod {} s after its bridge first polled: this Claude Code keeps the hook events from the mod",
                polled.div_ceil(1000)
            ),
        }
    }

    fn verdict(self, version: String, seen_at: u64) -> Verdict {
        match self {
            Silence::Unloaded { .. } => Verdict::ModsOff { version, seen_at },
            Silence::Deaf { .. } => {
                Verdict::ClassicOff { version, seen_at, found: modroad::FOUND_BY_LAUNCH.into() }
            }
        }
    }

    /// Where the relaunch goes, for the journal.
    fn road_words(self) -> &'static str {
        match self {
            Silence::Unloaded { .. } => "on the hook set",
            Silence::Deaf { .. } => "native, with one hook for permissions beside its mod",
        }
    }
}

fn reply_now(reply: Sender<ClientReply>, response: Response) {
    let _ = reply.send(ClientReply { response, delivered: None, told: None });
}

impl Daemon {
    /// The road this launch takes, the folder `--plugin-dir` names when it
    /// is the mod, and which hook file rides argv: the whole set on `hooks`,
    /// the permission entries alone beside a native mod (T-658), where the
    /// verdict is deaf, and none for a mod that hears. Decided once per
    /// launch and stamped on the record in the same block (`spawn_session`,
    /// `resume_session`). Claude only, and nothing is laid or probed for a
    /// launch the seam sends on `hooks`. A record relaunched this daemon
    /// life keeps what its silence taught (T-598, T-650), whatever a probe
    /// has said since.
    pub(super) fn launch_road(&mut self, kind: SessionKind, session: uuid::Uuid) -> Pick {
        if kind != SessionKind::Claude {
            return Pick { road: Road::Hooks, folder: None, hook_set: HookSet::Full };
        }
        let setting = modroad::read_setting();
        let (mut road, probe_line, mut native) = match setting.pref {
            RoadPref::Hooks => (Road::Hooks, None, false),
            RoadPref::Mod => (Road::Mod, None, false),
            RoadPref::Auto => self.auto_road(),
        };
        if road == Road::Mod && setting.pref == RoadPref::Auto {
            match self.modroad.relaunched.get(&session) {
                Some(Silence::Unloaded { .. }) => {
                    road = Road::Hooks;
                    self.journal.line(&format!(
                        "session {session} stays on the hook set: its mod never reported once this daemon life"
                    ));
                }
                Some(Silence::Deaf { .. }) if !native => {
                    native = true;
                    self.journal.line(&format!(
                        "session {session} stays native: its mod heard no SessionStart once this daemon life"
                    ));
                }
                _ => {}
            }
        }
        let mut folder = None;
        if road == Road::Mod {
            folder = self.lay_mod();
            if folder.is_none() {
                road = Road::Hooks;
            }
        }
        let hook_set = match road {
            Road::Hooks => HookSet::Full,
            Road::Mod if native => HookSet::PermissionOnly,
            Road::Mod => HookSet::None,
        };
        let native_compaction = (hook_set == HookSet::PermissionOnly)
            .then(|| {
                self.modroad
                    .probe
                    .as_ref()
                    .map_or(NativeCompaction::Unread, |p| p.verdict.native_compaction())
            })
            .filter(|c| *c != NativeCompaction::Heard);
        self.note_road(RoadVerdict {
            road,
            setting: setting.pref.word().into(),
            source: setting.source,
            probe: probe_line,
            lay_error: self.modroad.lay_error.clone(),
            fallback: false,
            mods_off: self.modroad.probe.as_ref().is_some_and(Probe::claude_off)
                && hook_set != HookSet::None
                && setting.pref == RoadPref::Auto,
            native_compaction,
        });
        Pick { road, folder, hook_set }
    }

    /// Lay the mod (only what is missing or differs, so a folder something
    /// rewrote is put back before a session loads it). `None`, journalled,
    /// when it cannot be: the launch takes `hooks`.
    fn lay_mod(&mut self) -> Option<std::path::PathBuf> {
        match modroad::lay(&self.paths) {
            Ok(folder) => {
                self.modroad.lay_error = None;
                Some(folder)
            }
            Err(e) => {
                let e = format!("{e:#}");
                if self.modroad.lay_error.as_deref() != Some(&e) {
                    self.journal.line(&format!("mod not laid, launching on hooks: {e}"));
                }
                self.modroad.lay_error = Some(e);
                None
            }
        }
    }

    /// `auto`: the mod once a probe of the Claude Code a launch would run
    /// passed for this binary and this mod, native where the verdict is
    /// deaf (T-650, T-658); `hooks` until then, and a probe
    /// is started. A binary that changed since (Claude Code updates itself)
    /// is probed again before it is trusted, and a mods-off or a classic-off
    /// verdict is asked again when it is due (T-598) while this launch takes
    /// what the verdict says.
    fn auto_road(&mut self) -> (Road, Option<String>, bool) {
        let bin = modroad::claude_binary(self.shell_env.path.as_deref());
        let key = bin.as_deref().and_then(modroad::probe_key);
        let cached = self.modroad.probe.as_ref().filter(|p| Some(&p.key) == key.as_ref());
        if let Some(p) = cached {
            let answer = (
                if p.verdict.loads() { Road::Mod } else { Road::Hooks },
                Some(p.verdict.line()),
                p.verdict.deaf(),
            );
            if self.mods_off_due(p) {
                if let (Some(bin), Some(key)) = (bin, key) {
                    self.start_road_probe(bin, key);
                }
            }
            return answer;
        }
        let line = match (bin, key) {
            (Some(bin), Some(key)) => {
                self.start_road_probe(bin, key);
                "probing the Claude Code on PATH".to_string()
            }
            // No capture yet and no last one to seed from (T-962).
            _ => match (&self.shell_env.path, &self.shell_env_error) {
                (None, Some(e)) => format!("the shell environment was not captured: {e}"),
                (None, None) => "no shell environment captured yet".to_string(),
                (Some(_), _) => "no claude on the captured PATH".to_string(),
            },
        };
        (Road::Hooks, Some(line), false)
    }

    /// Every Claude launch asks `auto` (T-588), so the probe is not left for
    /// the first launch to start, which would then take the hook set: once
    /// the shell environment is captured, the Claude Code on its `PATH` is
    /// probed unless this binary and this mod already were.
    pub(super) fn warm_road_probe(&mut self) {
        if modroad::read_setting().pref != RoadPref::Auto {
            return;
        }
        let bin = modroad::claude_binary(self.shell_env.path.as_deref());
        let key = bin.as_deref().and_then(modroad::probe_key);
        if let (Some(bin), Some(key)) = (bin, key) {
            if self.modroad.probe.as_ref().is_none_or(|p| p.key != key || self.mods_off_due(p)) {
                self.start_road_probe(bin, key);
            }
        }
    }

    /// A mods-off (T-598) or classic-off (T-650) verdict to ask again: one
    /// read at this daemon's start, or one older than `MODS_OFF_TTL_MS`.
    fn mods_off_due(&self, probe: &Probe) -> bool {
        probe.claude_off() && (self.modroad.recheck || probe.recheck_due(now_ms()))
    }

    fn start_road_probe(&mut self, bin: std::path::PathBuf, key: modroad::ProbeKey) {
        if self.modroad.probing {
            return;
        }
        // The launcher applies the captured environment; a first capture
        // still running would hand the probe the daemon's own.
        if self.shell_env_capturing && !self.paths.shell_env_file().exists() {
            return;
        }
        let Some(folder) = self.lay_mod() else { return };
        let load_probe = match modroad::lay_load_probe(&self.paths) {
            Ok(folder) => folder,
            Err(e) => {
                self.journal.line(&format!("the mod's load probe not laid: {e:#}"));
                return;
            }
        };
        let bin = bin.display().to_string();
        let version = self.launch(&[bin.clone(), "--version".into()], &[]);
        let validate = self.launch(
            &[bin.clone(), "plugin".into(), "validate".into(), folder.display().to_string()],
            &[],
        );
        let load = self.launch(
            &[bin.clone(), "plugin".into(), "test".into(), load_probe.display().to_string()],
            &[],
        );
        // The account that seats Claude Code's security default (T-650).
        let account = self.launch(&[bin, "auth".into(), "status".into(), "--json".into()], &[]);
        let managed = modroad::managed_settings_present();
        let cwd = self.paths.state_dir.clone();
        self.modroad.probing = true;
        self.modroad.recheck = false;
        self.off_writer(move || {
            let verdict =
                modroad::probe(&version, &validate, &load, &account, managed, &cwd, now_ms());
            Msg::RoadProbed(Probe { key, verdict })
        });
    }

    /// A probe came back.
    pub(super) fn on_road_probed(&mut self, probe: Probe) {
        self.modroad.probing = false;
        self.learn_road(probe);
    }

    /// A verdict, from a probe or a relaunch: cached, said in the feed when
    /// it changed what `auto` takes, and loudly when a Claude Code that
    /// passed before fails.
    fn learn_road(&mut self, probe: Probe) {
        let had_passed = self.modroad.probe.as_ref().is_some_and(|p| p.verdict.passed());
        let passes = probe.verdict.passed();
        let loads = probe.verdict.loads();
        modroad::save_probe(&self.paths, &probe);
        let line = probe.verdict.line();
        if had_passed && !passes {
            self.feed.board_outcome("automation", "claude_road_fallback", None, &line);
            self.journal.line(&format!(
                "claude road {}: {line}",
                if loads { "keeps the mod and adds the hook set" } else { "falls back to hooks" }
            ));
        } else if had_passed != passes || self.modroad.probe.is_none() {
            let word = if loads { "mod" } else { "hooks" };
            self.feed.board_outcome("automation", &format!("claude_road:{word}"), None, &line);
        }
        let setting = modroad::read_setting();
        let mods_off = probe.claude_off();
        let native_compaction = (loads && probe.verdict.deaf())
            .then(|| probe.verdict.native_compaction())
            .filter(|c| *c != NativeCompaction::Heard);
        self.modroad.probe = Some(probe);
        if setting.pref == RoadPref::Auto {
            self.note_road(RoadVerdict {
                road: if loads { Road::Mod } else { Road::Hooks },
                setting: setting.pref.word().into(),
                source: setting.source,
                probe: Some(line),
                lay_error: self.modroad.lay_error.clone(),
                fallback: had_passed && !passes,
                mods_off,
                native_compaction,
            });
        }
    }

    /// Mod launches that never reported (T-598), relaunched on the hook set.
    ///
    /// A launch on the mod alone carries no hook set, so a Claude Code that
    /// does not load the mod (2.1.288's remote flag turned mods off with
    /// `claude plugin validate` still passing) leaves a session that reports
    /// nothing: no attention, no automove, no cost. Under `auto` such a
    /// launch is judged silent while it is still `spawning` and its mod's
    /// bridge has not polled from its pane, once its pane shows Claude Code's
    /// composer a bridge wait or more after the launch: a mod that loads
    /// brings its bridge up at `session.start`, before the composer paints.
    /// Never without the composer: a pane held by a startup dialog (a folder
    /// to trust) has loaded nothing yet, and ending it would take the
    /// person's dialog and teach the probe a mods-off it never saw; such a
    /// launch is judged once the person answered. It is ended and relaunched through
    /// the wake road on the hook set (`--resume` where a conversation exists,
    /// a fresh start where none does), its launch words kept for the new
    /// pane's `SessionStart`, and the probe learns that this Claude Code has
    /// mods off. Once per record per daemon life.
    ///
    /// The second silence is a mod that loaded and hears nothing (T-650):
    /// its bridge polled from the pane, which takes the mod's `session.start`
    /// and its tools, and no `SessionStart` has come a bridge wait after that
    /// first poll. On a Team or Enterprise account Claude Code seats
    /// `cc-plugin-sec-default` outermost, whose `classic.*` hook hands every
    /// classic event past a person's plugins, so this is every launch there:
    /// the mod takes a `submit` and reports its turns' cost while the board
    /// reads `starting up` for the session's whole life. The author's board
    /// measures `SessionStart` 1–2 s after the spawn, before or beside the
    /// bridge's first poll, so a wait after that poll is a wide margin. The
    /// relaunch keeps the mod (its down roads and its tools work) and makes
    /// it native (T-658): `MESIMON_MOD_NATIVE=1` has it report from Claude
    /// Code's own events, and the permission hooks ride beside it; the
    /// verdict is `ClassicOff`, asked again as the mods-off one is. A native
    /// launch that hears nothing (a mod laid before the switch) is relaunched
    /// the same way, once, and the rescue nets its words after that.
    ///
    /// The order against `rescue_silent_mods` (T-577), which arms a silent
    /// mod launch's words for the paste road at twice the bridge wait: this
    /// is judged first in the tick, at the bridge wait, and a relaunched
    /// record is on the hook set, so the rescue never sees it. The rescue
    /// stays for the `mod` seam, for a pane a dialog held past it (its words
    /// then wait on the composer, and a relaunch that follows takes them
    /// back), and for a relaunch that failed.
    pub(super) fn relaunch_silent_mods(&mut self, now: u64) -> bool {
        if modroad::read_setting().pref != RoadPref::Auto {
            return false;
        }
        let wait = mod_bridge_wait_ms();
        let due: Vec<(uuid::Uuid, u64)> = self
            .board
            .sessions
            .iter()
            .filter(|r| {
                r.kind == SessionKind::Claude
                    && r.frames_by_mod()
                    && r.state == SessionState::Spawning
                    && !self.modroad.relaunched.contains_key(&r.id)
            })
            .map(|r| (r.id, now.saturating_sub(r.state_changed_at.unwrap_or(now))))
            .filter(|(_, age)| *age >= wait)
            .collect();
        let mut changed = false;
        for (id, age) in due {
            let silence = match self.mod_bridged_since(id) {
                // The mod loaded: it is heard from once its bridge has had a
                // wait of its own to be followed by the pane's `SessionStart`.
                Some(since) => {
                    let polled = now.saturating_sub(since);
                    if polled < wait {
                        continue;
                    }
                    Silence::Deaf { polled }
                }
                None => Silence::Unloaded { age },
            };
            if !self.composer_shown(id) {
                continue;
            }
            changed |= self.relaunch_on_hooks(id, silence, now);
        }
        changed
    }

    /// When the session's bridge first polled from the record's own pane
    /// (epoch ms), while it is up (`mod_bridged`).
    fn mod_bridged_since(&self, session: uuid::Uuid) -> Option<u64> {
        self.mod_bridged(session).then(|| self.modroad.bridges.get(&session).map(|b| b.since))?
    }

    /// Whether a Claude pane shows its composer (`composer::read`).
    fn composer_shown(&self, id: uuid::Uuid) -> bool {
        use crate::agents::claude::composer::{self, Composer};
        let Some(rec) = self.board.session(id) else { return false };
        self.backend
            .capture_input_screen(&rec.sid16())
            .is_ok_and(|screen| composer::read(&screen) != Composer::Absent)
    }

    /// End a silent mod launch and launch it again: on the hook set alone
    /// for a mod that never came up, native for one that is deaf (T-658).
    fn relaunch_on_hooks(&mut self, id: uuid::Uuid, silence: Silence, now: u64) -> bool {
        let Some(rec) = self.board.session(id) else { return false };
        let ticket = rec.ticket;
        let prior = rec.state.clone();
        let pending_submit = rec.pending_submit;
        let conversed = rec.transcript_path.is_some() || rec.claude_session_id.is_some();
        let plan = rec.launched_in_plan();
        let reason = silence.reason();
        self.modroad.relaunched.insert(id, silence);
        self.journal.line(&format!("session {id}: {reason}; relaunched {}", silence.road_words()));
        // This Claude Code does not load the mod, or keeps the hook events
        // from it: every later `auto` launch takes the hook set alone, or the
        // native mod, at once, until a probe says otherwise.
        if let Some(p) = self.modroad.probe.clone().filter(|p| p.verdict.passed()) {
            let version = p.verdict.version().unwrap_or_default().to_string();
            self.learn_road(Probe { key: p.key, verdict: silence.verdict(version, now) });
        }
        // The words are the new pane's (a wake drops what the old one owed),
        // and its own `SessionStart` arms them, on the paste road.
        let owed = self.owed.remove(&id);
        self.mod_forget(id);
        if let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == id) {
            rec.set_state(SessionState::Sleeping);
        }
        match self.resume_session_for(id, true, plan, super::ResumeCause::Relaunch) {
            Response::Spawned { fresh, .. } => {
                match owed {
                    Some(mut owed) => {
                        // Words the rescue pasted into the old pane are the
                        // new pane's to receive: by paste on the hook set
                        // alone, down the native mod's `submit` (its own
                        // `SessionStart` arms them).
                        if owed.parked.is_none() {
                            owed.parked = owed.sent.take();
                        }
                        owed.mod_road = matches!(silence, Silence::Deaf { .. });
                        owed.next_press = None;
                        owed.ready_by = None;
                        owed.bridge_by = None;
                        // Parked again, as a launch entry: no give-up clock
                        // (T-1674), the new pane's `SessionStart` arms them.
                        owed.expires = None;
                        owed.frame = None;
                        owed.taken = false;
                        owed.sent = None;
                        // The replacement pane's own prefill, never the old
                        // pane's (T-961): this branch types none.
                        owed.typed = self
                            .board
                            .sessions
                            .iter()
                            .find(|s| s.id == id)
                            .and_then(|s| s.typed_title.clone());
                        self.owed.insert(id, owed);
                        if let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == id) {
                            rec.pending_submit = pending_submit;
                        }
                    }
                    // A composed spawn types nothing; a plain one typed the
                    // title for the person to edit, and a fresh pane gets it
                    // again (typed, never submitted).
                    None if fresh && !conversed => self.type_title(id, ticket),
                    None => {}
                }
                self.feed.board_outcome(
                    "automation",
                    "claude_road_relaunch",
                    Some(ticket),
                    &reason,
                );
            }
            other => {
                // Nothing was relaunched: the launch stands as it was, and
                // the paste rescue still nets its words.
                let why = match other {
                    Response::Err { message } => message,
                    _ => "its directory is being provisioned".into(),
                };
                self.discard_resume(id);
                if let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == id) {
                    rec.set_state(prior);
                }
                if let Some(owed) = owed {
                    self.owed.insert(id, owed);
                }
                self.journal
                    .line(&format!("session {id}: the relaunch on the hook set failed: {why}"));
                self.feed.board_outcome(
                    "automation",
                    "claude_road_relaunch_failed",
                    Some(ticket),
                    &why,
                );
            }
        }
        true
    }

    /// Write `road.json` for `doctor` when what it would say changed; a
    /// fallback stays said until a probe passes again.
    fn note_road(&mut self, mut verdict: RoadVerdict) {
        // A board that never left `hooks` writes nothing for it.
        if verdict.setting == RoadPref::Hooks.word()
            && self.modroad.verdict.is_none()
            && modroad::read_verdict(&self.paths).is_none()
        {
            return;
        }
        if let Some(prev) = &self.modroad.verdict {
            if prev.fallback && verdict.road == Road::Hooks && verdict.setting == "auto" {
                verdict.fallback = true;
            }
            if *prev == verdict {
                return;
            }
        }
        modroad::write_verdict(&self.paths, &verdict);
        self.modroad.verdict = Some(verdict);
    }

    /// The mod variables a mod launch's pane carries, read by the mod with
    /// `$.env.get` (literal names, so they are fixed here and in
    /// `register.ts`).
    pub(super) fn mod_vars(&self, session: uuid::Uuid) -> Vec<(String, String)> {
        vec![
            ("CLAUDE_CODE_PLUGIN_DIR_WATCH".into(), "0".into()),
            ("MESIMON_MOD_BIN".into(), crate::hook_settings::mesimon_bin().display().to_string()),
            ("MESIMON_MOD_HOOK_SOCK".into(), self.paths.hook_sock().display().to_string()),
            ("MESIMON_MOD_ORCH_SOCK".into(), self.paths.orch_sock().display().to_string()),
            ("MESIMON_MOD_SESSION".into(), session.to_string()),
            // The gate's roots (T-577), as `mesimon gate` gets them in argv:
            // the decision is the mod's alone, so a dead daemon still denies.
            ("MESIMON_MOD_GATE_BOARD".into(), self.paths.board_dir.display().to_string()),
            ("MESIMON_MOD_GATE_STATE".into(), self.paths.state_dir.display().to_string()),
            ("MESIMON_MOD_GATE_ROOT".into(), self.paths.gate_root().display().to_string()),
            ("MESIMON_MOD_GATE_ALLOW".into(), self.paths.worktrees_root().display().to_string()),
        ]
    }

    // ---- Down: the daemon's commands to one session's mod.

    /// Queue a command for a session's mod, and hand it to a bridge that is
    /// waiting. Returns the frame's id.
    pub(super) fn mod_enqueue(&mut self, session: uuid::Uuid, command: ModCommand) -> String {
        self.mod_enqueue_guarded(session, command, None)
    }
    pub(super) fn mod_enqueue_guarded(
        &mut self,
        session: uuid::Uuid,
        command: ModCommand,
        hand: Option<(ulid::Ulid, uuid::Uuid)>,
    ) -> String {
        if matches!(command, ModCommand::Submit { .. } | ModCommand::Fill { .. }) {
            self.supersede_claude_command(session);
        }
        // An answer is judged against its delivery, which names this frame
        // only once it is queued (T-2106): its road hands it out.
        let answer = matches!(command, ModCommand::Answer { .. });
        let id = ulid::Ulid::new().to_string();
        let pane = self.board.session(session).and_then(|s| s.pane_key.clone());
        let frame = ModFrame { id: id.clone(), command };
        let queue = self.modroad.outbox.entry(session).or_default();
        queue.push_back(Queued { frame, pane, sent: false, hand });
        if queue.len() > OUTBOX_CAP {
            queue.pop_front();
            self.journal.line(&format!("mod outbox full for {session}: the oldest frame dropped"));
        }
        // Never while the seat holds a phone's delivery here (T-1674): the
        // frame's owed entry is not written yet, so `mod_frames` could not
        // tell the phone's from another's. The tick hands it out once served
        // (`mod_hand_withheld`).
        if hand.is_some() || answer || self.control_delivery_held(session) {
            return id;
        }
        if let Some(waiter) = self.modroad.waiters.remove(&session) {
            let frames = self.mod_frames(session);
            reply_now(waiter.reply, Response::ModFrames { frames });
        }
        id
    }

    /// The answers queued for `session`, each with whether a bridge was
    /// handed it.
    pub(super) fn mod_answers(&self, session: uuid::Uuid) -> Vec<(String, bool)> {
        let queue = self.modroad.outbox.get(&session).into_iter().flatten();
        queue
            .filter(|q| matches!(q.frame.command, ModCommand::Answer { .. }))
            .map(|q| (q.frame.id.clone(), q.sent))
            .collect()
    }

    /// Whether a frame queued for `session` now is handed out at once.
    pub(super) fn mod_waits(&self, session: uuid::Uuid) -> bool {
        self.modroad.waiters.contains_key(&session)
    }

    /// What waits for the session's bridge, each frame marked handed out.
    /// A phone's words wait while the seat holds Remote Control (T-1674,
    /// Carbon B4): their frame stays queued, unhanded. Handed out, the
    /// phone's delivery is pasted: the mod may fill or submit them.
    /// An assistant's words to the crown (T-2062) are judged here, where
    /// they leave the daemon: a frame whose ask ended, or whose grant,
    /// switch, crown or session changed since it was queued, is taken back
    /// and never handed out. An answer to a dialog is too (T-2106).
    fn mod_frames(&mut self, session: uuid::Uuid) -> Vec<serde_json::Value> {
        self.assistant_owed_allowed(session);
        let waits = self.judge_queued_answers(session);
        // Only the phone's own words' frame (T-1679, Carbon B1): a board
        // frame beside a phone's queued words is no delivery of the phone's.
        let phone = self
            .owed
            .get(&session)
            .filter(|o| !o.taken && self.control_owns(session))
            .and_then(|o| o.frame.clone());
        let held = phone.is_some() && self.control_delivery_held(session);
        // Each response has one receipt, the ID of its single frame. That
        // receipt still identifies the response after a hold or a reconnect.
        let at = self.modroad.outbox.get(&session).and_then(|q| {
            q.iter().position(|f| {
                !(held && phone.as_ref() == Some(&f.frame.id))
                    && !waits.contains(&f.frame.id)
                    && f.hand.is_none_or(|(ticket, op)| {
                        self.answers_by_submit(session) && self.hand_input_allowed(ticket, op)
                    })
            })
        });
        // A merged notice leaves only once its record says so (T-2045).
        let id = at.and_then(|i| Some(self.modroad.outbox.get(&session)?.get(i)?.frame.id.clone()));
        let owed = self.owed.get(&session).is_some_and(|o| o.frame.is_some() && o.frame == id);
        if owed && !self.owed_notice_leaves(session) {
            return Vec::new();
        }
        let Some(next) = at.and_then(|i| self.modroad.outbox.get_mut(&session)?.get_mut(i)) else {
            return Vec::new();
        };
        let Ok(frame) = serde_json::to_value(&next.frame) else { return Vec::new() };
        next.sent = true;
        let sent = next.frame.id.clone();
        if let Some((_, op)) = next.hand {
            self.awaiting_hand_input.remove(&op);
        }
        if phone.as_ref() == Some(&sent) {
            self.control_pasted(session);
        }
        vec![frame]
    }

    /// A bridge parked while a phone's frame was withheld (T-1674, Carbon
    /// B4) gets what waits once it may go: the seat serves again, the grant
    /// still standing.
    pub(super) fn mod_hand_withheld(&mut self) {
        let parked: Vec<uuid::Uuid> = self.modroad.waiters.keys().copied().collect();
        for session in parked {
            if self.modroad.outbox.get(&session).is_none_or(|q| q.is_empty()) {
                continue;
            }
            if self.control_delivery_principal(session).is_some() {
                self.control_delivery_allowed(session);
            }
            let frames = self.mod_frames(session);
            if frames.is_empty() {
                continue;
            }
            if let Some(waiter) = self.modroad.waiters.remove(&session) {
                reply_now(waiter.reply, Response::ModFrames { frames });
            }
        }
    }

    /// A phone's delivery whose words' mod frame a bridge already holds
    /// (handed as it was queued) is pasted (T-1674): taken back, it reads
    /// `unknown`.
    pub(super) fn control_mark_handed(&mut self, session: uuid::Uuid) {
        if !self.control_owns(session) {
            return;
        }
        let frame = self.owed.get(&session).and_then(|o| o.frame.clone());
        if frame.is_some_and(|f| self.mod_frame_handed(session, &f)) {
            self.control_pasted(session);
        }
    }

    /// Each poll hands one frame to the bridge. Its ack identifies that
    /// exact frame even if an earlier reply was lost during a disconnect.
    fn mod_ack(&mut self, session: uuid::Uuid, ack: &str) {
        let Some(queue) = self.modroad.outbox.get_mut(&session) else { return };
        if let Some(at) = queue.iter().position(|q| q.frame.id == ack && q.sent) {
            queue.remove(at);
            self.mod_taken(session, ack);
        }
    }

    /// The frames queued for `session` no bridge was handed yet.
    pub(super) fn mod_unhanded(&self, session: uuid::Uuid) -> Vec<String> {
        let queue = self.modroad.outbox.get(&session);
        queue.into_iter().flatten().filter(|f| !f.sent).map(|f| f.frame.id.clone()).collect()
    }

    /// Whether the frame `id` queued for `session` was handed to a bridge,
    /// or is gone from the queue because the bridge acked it.
    pub(super) fn mod_frame_handed(&self, session: uuid::Uuid, id: &str) -> bool {
        self.modroad
            .outbox
            .get(&session)
            .and_then(|q| q.iter().find(|f| f.frame.id == id))
            .is_none_or(|f| f.sent)
    }

    /// `ModNext` from a session's bridge: drop what it acked, answer with
    /// what waits, or park. A refusal is final for that bridge (it exits and
    /// the mod does not respawn it).
    pub(super) fn mod_next(
        &mut self,
        session: uuid::Uuid,
        ack: Option<String>,
        pane: Option<String>,
        speaks: Vec<String>,
    ) -> Response {
        let Some(rec) = self.board.session(session) else {
            return Response::Err { message: "unknown session".into() };
        };
        if !rec.state.has_pane() {
            return Response::Err { message: "session has no pane".into() };
        }
        if let (Some(theirs), Some(ours)) = (&pane, &rec.pane_key) {
            if theirs != ours {
                return Response::Err { message: "not this session's pane".into() };
            }
        }
        if let Some(ack) = ack {
            self.mod_ack(session, &ack);
        }
        // A newer poll takes the seat: the older one is told, and its bridge
        // (a straggler, or this bridge's own dead connection) goes.
        if let Some(old) = self.modroad.waiters.remove(&session) {
            reply_now(old.reply, Response::Err { message: "superseded".into() });
        }
        // The first poll from this pane is the mod come up: what a launch
        // parked for it goes down now (T-575).
        let first = self.modroad.bridges.get(&session).is_none_or(|b| b.pane != pane);
        let since = if first {
            now_ms()
        } else {
            self.modroad.bridges.get(&session).map_or_else(now_ms, |b| b.since)
        };
        self.modroad.bridges.insert(session, Bridge { pane, speaks, since });
        if first {
            self.mod_bridge_up(session);
        }
        // A phone's delivery whose grant went is taken back before its frame
        // could be handed out (T-1674, Carbon B4).
        if self.control_delivery_principal(session).is_some() {
            self.control_delivery_allowed(session);
        }
        let frames = self.mod_frames(session);
        if frames.is_empty() {
            self.mod_park = Some(Park::Next { session });
            // Unread: the writer parks the reply instead of sending this.
            Response::Ok
        } else {
            Response::ModFrames { frames }
        }
    }

    /// Whether the session's mod is up: its bridge has polled from the
    /// record's own pane (T-575), whatever it speaks.
    pub(super) fn mod_bridged(&self, session: uuid::Uuid) -> bool {
        let Some(rec) = self.board.session(session) else {
            return false;
        };
        rec.road == Road::Mod
            && rec.state.has_pane()
            && self.modroad.bridges.get(&session).is_some_and(|b| {
                b.pane.is_none() || rec.pane_key.is_none() || b.pane == rec.pane_key
            })
    }

    /// A pane was launched for `session` (T-879): a bridge from it is
    /// awaited from `now`, whichever road the launch took.
    pub(super) fn await_bridge(&mut self, session: uuid::Uuid, now: u64) {
        self.modroad.awaited.insert(session, now);
    }

    /// Whether words for a session on the mod road wait for its bridge
    /// (T-879): its mod has not polled from this pane yet, and a bridge wait
    /// has not passed since the pane's launch, or since this daemon started
    /// for a pane it inherited. The bridge polls moments after the pane's
    /// `SessionStart`, so a seat can read idle before it; a crown relaunched
    /// on a tier switch took the next crown wake by paste, into the composer
    /// the person may be typing in. Past the wait the mod is not coming, and
    /// the paste road is the road, as for launch words.
    pub(super) fn bridge_awaited(&self, session: uuid::Uuid, now: u64) -> bool {
        let Some(rec) = self.board.session(session) else {
            return false;
        };
        let from = self.modroad.awaited.get(&session).copied().unwrap_or(self.modroad.born);
        rec.kind == SessionKind::Claude
            && rec.road == Road::Mod
            && rec.state.has_pane()
            && !self.mod_bridged(session)
            && now < from.saturating_add(mod_bridge_wait_ms())
    }

    /// Whether the session's mod is up and reads `kind` (T-575): its bridge
    /// has polled from the record's own pane and its mod declared the kind.
    /// Every turn road asks this before it leaves the paste road and the
    /// screen: a mod that never came up, or an older one, keeps them.
    pub(super) fn mod_speaks(&self, session: uuid::Uuid, kind: &str) -> bool {
        let Some(rec) = self.board.session(session) else {
            return false;
        };
        rec.road == Road::Mod
            && rec.state.has_pane()
            && self.modroad.bridges.get(&session).is_some_and(|b| {
                (b.pane.is_none() || rec.pane_key.is_none() || b.pane == rec.pane_key)
                    && b.speaks.iter().any(|k| k == kind)
            })
    }

    /// Take a frame back before its bridge printed it: a road that gave up
    /// on the mod must not have it delivered late as well. `false` when it
    /// was already gone.
    pub(super) fn mod_unqueue(&mut self, session: uuid::Uuid, id: &str) -> bool {
        let Some(queue) = self.modroad.outbox.get_mut(&session) else { return false };
        let before = queue.len();
        queue.retain(|q| q.frame.id != id);
        before != queue.len()
    }

    /// `ModPing` from a person (or the harness): queue a ping and park the
    /// reply until the pong.
    pub(super) fn mod_ping(&mut self, session: uuid::Uuid) -> Response {
        let Some(rec) = self.board.session(session) else {
            return Response::Err { message: "unknown session".into() };
        };
        if rec.road != Road::Mod {
            return Response::Err {
                message: "that session was not launched on the mod road".into(),
            };
        }
        if !rec.state.has_pane() {
            return Response::Err { message: "that session has no pane".into() };
        }
        let id = self.mod_enqueue(session, ModCommand::Ping);
        self.mod_park = Some(Park::Ping { id });
        Response::Ok
    }

    /// The writer's half of a parked request: keep the reply, or hand it
    /// back to be sent now.
    pub(super) fn mod_park_reply(
        &mut self,
        park: Park,
        reply: Sender<ClientReply>,
    ) -> Option<Sender<ClientReply>> {
        match park {
            Park::Next { session } => {
                self.modroad.waiters.insert(session, Waiter { reply });
            }
            Park::Ping { id } => {
                self.modroad.pings.insert(id, Ping { reply, at_ms: now_ms() });
            }
        }
        None
    }

    // ---- Up: the mod's frames.

    /// A frame the mod relayed (`road: mod`). A pong answers its ping; the
    /// mod's own reports are read here; every other frame is the session's
    /// own report, ingested exactly as the hook set's was (T-577) when its
    /// pane reports through the mod alone, and dropped otherwise: a record
    /// an earlier build launched on the mod still carries its hook set, whose
    /// frames are the ones ingested until its next wake.
    pub(super) fn on_mod_hook(&mut self, frame: HookFrame) {
        if frame.event == MOD_PONG {
            if let Some(ping) = frame.reason.as_deref().and_then(|id| self.modroad.pings.remove(id))
            {
                let ms = now_ms().saturating_sub(ping.at_ms);
                reply_now(ping.reply, Response::ModPonged { ms });
            }
            return;
        }
        let Ok(session) = frame.session.parse::<uuid::Uuid>() else { return };
        let Some(rec) = self.board.session(session) else { return };
        let by_mod = rec.frames_by_mod();
        if rec.road != Road::Mod || self.stale_pane_hook(session, &frame) {
            return;
        }
        // The mod's own reports (T-575, T-576): the only source of what they
        // say, on every mod session.
        if frame.event == MOD_SUBMIT || frame.event == MOD_FILL || frame.event == MOD_ANSWER {
            self.feed.hook_event_by(
                &frame.session,
                &frame.event,
                frame.reason.as_deref(),
                Road::Mod,
            );
            if frame.event == MOD_SUBMIT {
                self.on_mod_submit(session, &frame);
            } else if frame.event == MOD_FILL {
                self.on_mod_fill(session, &frame);
            } else {
                if matches!(frame.reason.as_deref(), Some("answered" | "declined"))
                    && !crate::agents::claude::hooks::has_agent_id(&frame)
                {
                    self.hand_work(session);
                }
                self.on_mod_answer(session, frame);
            }
            return;
        }
        if frame.event == MOD_LOAD_FAILED {
            self.on_mod_load_failed(&frame);
            return;
        }
        if frame.event == MOD_USAGE {
            self.feed.hook_event_by(
                &frame.session,
                &frame.event,
                frame.reason.as_deref(),
                Road::Mod,
            );
            self.on_mod_usage(session, &frame);
            return;
        }
        if frame.event == MOD_SAID {
            self.on_mod_said(session, &frame);
            return;
        }
        if by_mod {
            self.on_hook(frame);
        }
    }

    /// A sentence the session's model wrote, as the mod heard Claude Code
    /// display it (T-1111): kept on the record for every preview reader to
    /// lay over the transcript's words until the file's copy is as new
    /// (`AgentPreview::with_said`). The text is the model's, so it is
    /// capped here and scrubbed where it is drawn; a subagent's message, or
    /// an empty one, is nothing said. The transport is untrusted: the mod
    /// skips a subagent's message too, and the daemon reads the field again.
    fn on_mod_said(&mut self, session: uuid::Uuid, frame: &HookFrame) {
        if frame.payload.get("agent_id").is_some_and(|a| a.is_string()) {
            return;
        }
        let Some(text) = frame.payload.get("text").and_then(serde_json::Value::as_str) else {
            return;
        };
        let text = mesimon_core::text::cap_bytes(text, SAID_MAX_BYTES).trim();
        if text.is_empty() {
            return;
        }
        let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == session) else { return };
        rec.said = Some(mesimon_core::board::Said { text: text.to_string(), at_ms: now_ms() });
        self.feed.hook_event_by(&frame.session, &frame.event, None, Road::Mod);
        self.broadcast();
    }

    /// A turn's end as the mod reports it (T-581): the account's windows go
    /// into the machine's quota reading, and the turn's count into its
    /// ticket's cost where the session reports through the mod alone (a
    /// record an earlier build launched keeps its hook set, and the tail
    /// counts it). A count with no transcript to fence is left to the tail.
    fn on_mod_usage(&mut self, session: uuid::Uuid, frame: &HookFrame) {
        let Some(rec) = self.board.session(session) else { return };
        let (ticket, by_mod, path) = (rec.ticket, rec.frames_by_mod(), rec.transcript_path.clone());
        let helper = rec.role.is_some();
        let now = now_ms();
        let quota = frame.payload.get("rateLimits").is_some_and(|l| self.usage.merge_mod(l, now));
        let counted = by_mod
            && match (path, frame.payload.get("usage").and_then(mesimon_core::cost::mod_turn)) {
                (Some(path), Some((model, tokens))) => {
                    let subagent = frame.payload.get("agentId").is_some_and(|a| a.is_string());
                    // The report can be the first word of the transcript: its
                    // cursor is a helper's from the start (T-2033).
                    let by = crate::cost::ModTurn { subagent, helper, at_ms: now };
                    self.costs.count_mod(ticket, &path, by, &model, tokens)
                }
                _ => false,
            };
        if counted {
            self.persist_costs();
        }
        if counted || quota {
            self.broadcast();
        }
    }

    /// The mod's report that reads of its pane variables failed before one
    /// succeeded (T-594): a feed line on the ticket and a journal line with
    /// the error, so a mod that was silent for a while says why.
    fn on_mod_load_failed(&mut self, frame: &HookFrame) {
        let Ok(session) = frame.session.parse::<uuid::Uuid>() else { return };
        let Some(ticket) = self
            .board
            .sessions
            .iter()
            .find(|s| s.id == session && s.road == Road::Mod)
            .map(|s| s.ticket)
        else {
            return;
        };
        let reads = frame.payload["reads"].as_u64().unwrap_or(0);
        let at = frame.payload["at"].as_str().unwrap_or("?");
        let error = frame.payload["error"].as_str().unwrap_or("no error given");
        let line = format!(
            "{reads} read(s) of the pane variables failed, the first at {}: {}",
            mesimon_core::text::cap_bytes(at, 40),
            mesimon_core::text::cap_bytes(error, 200)
        );
        self.journal.line(&format!("mod of session {session}: {line}"));
        self.feed.board_outcome("daemon", "mod_load_failed", Some(ticket), &line);
    }

    /// The tick's share: the pings that waited out their time, and the
    /// frames whose pane is gone.
    pub(super) fn tick_mod_road(&mut self) {
        let now = now_ms();
        let late: Vec<String> = self
            .modroad
            .pings
            .iter()
            .filter(|(_, p)| now.saturating_sub(p.at_ms) >= PING_TIMEOUT_MS)
            .map(|(id, _)| id.clone())
            .collect();
        for id in late {
            if let Some(p) = self.modroad.pings.remove(&id) {
                reply_now(
                    p.reply,
                    Response::Err {
                        message: format!(
                            "no pong in {} s: the session's bridge is not polling",
                            PING_TIMEOUT_MS / 1000
                        ),
                    },
                );
            }
        }
        // A frame belongs to the pane it was queued for; a parked poll and a
        // bridge to a session that still has one.
        let sessions: Vec<uuid::Uuid> = self
            .modroad
            .outbox
            .keys()
            .chain(self.modroad.waiters.keys())
            .chain(self.modroad.bridges.keys())
            .copied()
            .collect();
        for session in sessions {
            let rec = self.board.session(session);
            let pane = rec.filter(|r| r.state.has_pane()).map(|r| r.pane_key.clone());
            match pane {
                None => {
                    self.mod_forget(session);
                }
                Some(pane) => {
                    if self
                        .modroad
                        .bridges
                        .get(&session)
                        .is_some_and(|b| b.pane.is_some() && pane.is_some() && b.pane != pane)
                    {
                        self.modroad.bridges.remove(&session);
                    }
                    if let Some(queue) = self.modroad.outbox.get_mut(&session) {
                        let before = queue.len();
                        queue.retain(|q| q.pane.is_none() || pane.is_none() || q.pane == pane);
                        let dropped = before - queue.len();
                        if queue.is_empty() {
                            self.modroad.outbox.remove(&session);
                        }
                        if dropped > 0 {
                            self.journal.line(&format!(
                                "mod frames for {session}'s old pane dropped: {dropped}"
                            ));
                        }
                    }
                }
            }
        }
    }

    /// A session lost its pane or its record: its frames and its parked
    /// poll go.
    pub(super) fn mod_forget(&mut self, session: uuid::Uuid) {
        if let Some(q) = self.modroad.outbox.remove(&session) {
            if !q.is_empty() {
                self.journal
                    .line(&format!("mod frames for {session} dropped with its pane: {}", q.len()));
            }
        }
        if let Some(w) = self.modroad.waiters.remove(&session) {
            reply_now(w.reply, Response::Err { message: "session has no pane".into() });
        }
        self.modroad.bridges.remove(&session);
        self.modroad.awaited.remove(&session);
    }
}
