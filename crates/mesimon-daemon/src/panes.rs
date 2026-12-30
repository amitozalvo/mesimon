//! The pane sampler (T-857): every `tmux` and `ps` read the tick makes, on
//! a worker thread, one in flight at most.
//!
//! T-856 found the author's work machine stalling the writer thread for
//! seconds at a time: every tick forked `tmux` (`pane_facts`, the startup and
//! activity probes, the composer captures) and `ps` (the RSS figure, the
//! bash-mode foreground) synchronously on the single writer, and under a
//! Zoom call's load a fork that takes 50 ms idle took seconds, with every
//! hook frame and client request waiting behind it. The git sample, the
//! worktree flags and the forge already ran on workers; this is the same
//! shape for the panes.
//!
//! The writer builds a [`Query`] from its state over the ticks (`want_*` in
//! `server.rs`), hands it to one worker when none is out, and the worker
//! sends back a [`Sample`] as `Msg::PaneSampled`. The sample carries the
//! time its reads began, and the attention machine is fed THAT time, never
//! the clock at absorb: `core::attention` is time-injected on purpose, and a
//! silence measured at the read is a silence as of the read. Only the writer
//! mutates state (D22); this module computes and sends.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use mesimon_backend_tmux::{Access, InputScreen, PaneFacts, TmuxBackend};
use mesimon_core::board::{ProcRow, SessionKind, SessionRecord, SessionState};

pub struct HookProcess {
    pub pid: i32,
    pub ppid: i32,
    pub pgid: i32,
    pub born_ms: u64,
    pub argv: String,
}

/// Identifies the working spell the sample was requested for. A stop or
/// replacement pane may have arrived by the time the worker answers.
#[derive(Clone)]
pub struct AgyPaneTarget {
    pub id: uuid::Uuid,
    record: Box<SessionRecord>,
    sid: String,
    pub(crate) sampled_tray_only: Option<bool>,
}

impl AgyPaneTarget {
    pub fn for_record(r: &SessionRecord) -> Option<Self> {
        (r.kind == SessionKind::Agy
            && matches!(
                r.state,
                SessionState::Running
                    | SessionState::Unknown { .. }
                    | SessionState::RequiresAction {
                        reason: mesimon_core::board::Reason::QuotaResume
                    }
            ))
        .then(|| Self {
            id: r.id,
            record: Box::new(r.clone()),
            sid: r.sid16(),
            sampled_tray_only: None,
        })
    }

    pub fn matches(&self, r: &SessionRecord) -> bool {
        r.kind == SessionKind::Agy
            && r.state == self.record.state
            && r.pane_key == self.record.pane_key
            && r.state_changed_at == self.record.state_changed_at
            && r.agy_conversation_id == self.record.agy_conversation_id
    }

    /// Whether every artifact/tray field consulted by `artifacts::tray_only`
    /// still matches the snapshot evaluated off the writer.
    pub fn tray_matches(&self, r: &SessionRecord) -> bool {
        self.matches(r)
            && r.agy_artifact == self.record.agy_artifact
            && r.agy_review_count == self.record.agy_review_count
            && r.agy_plan_request == self.record.agy_plan_request
            && r.agy_parked_review == self.record.agy_parked_review
            && r.agy_tray == self.record.agy_tray
            && r.agy_tray_since == self.record.agy_tray_since
    }

    /// Off-writer evaluation of `artifacts::tray_only` when a review banner
    /// stands on screen (`T-1640`, `T-2070`).
    pub(crate) fn populate_tray_only(&mut self, screen: &InputScreen) {
        self.sampled_tray_only = crate::agents::agy::artifacts::review_banner_on_screen(screen)
            .then(|| {
                crate::agents::agy::artifacts::tray_only(
                    &self.record,
                    &crate::agents::agy::home().join("brain"),
                )
            });
    }
}

/// Only Claude's hidden terminal cursor tracks its insertion point.
/// Preserve the ordinary screen capture for other agents.
pub(crate) fn composer_screen(
    backend: &TmuxBackend,
    pane: &str,
    claude: bool,
) -> anyhow::Result<InputScreen> {
    if claude {
        backend.capture_editor(pane, true)
    } else {
        backend.capture_input_screen(pane)
    }
}

/// What the tick wants read, gathered until a worker is free to take it. A
/// bucket that comes round while a sample is still out adds to the query
/// rather than skipping: the read is late, never lost.
#[derive(Default)]
pub struct Query {
    pub presence: Option<PresenceTarget>,
    /// `pane_facts`: titles, foregrounds and the `!` terminals
    /// (`refresh_panes`), and the pane pids the RSS figure measures.
    pub facts: bool,
    /// `activity`: the activity probe has a `Running` candidate.
    pub activity: bool,
    /// The startup probe's candidates (`needs_poll` said so, which advances
    /// the adapter's stage, so each is asked exactly once): the record and
    /// its pane's name, for one `capture_tail` and one `pane_title` each.
    pub startup: Vec<(uuid::Uuid, String)>,
    /// Panes whose input screen is wanted: the Claude and Codex startup
    /// probes' candidates and the panes with launch words parked.
    pub screens: Vec<String>,
    /// Only Claude positions a hidden insertion cursor.
    pub claude: HashSet<String>,
    /// Running and unknown agy panes to inspect for a native file-access dialog.
    pub agy_panes: Vec<AgyPaneTarget>,
    /// The RSS figure is due: `ps` over the pane process groups of these
    /// session names (ours), read off the facts.
    pub rss: Option<HashSet<String>>,
    /// `ps axo` for the bash-mode foreground (T-707): an idle Claude pane
    /// exists.
    pub rows: bool,
    /// Full argv for a Claude turn waiting on unaccounted child processes.
    pub hook_rows: bool,
    /// `server_alive`, for the wholesale-death guard.
    pub alive: bool,
    /// `folder_access`, while the cut-off notice stands (T-690).
    pub access: bool,
    /// `live_directories`, with the facts: a column arrival wants its
    /// worktree freed (`absorb_evictions`), and must see no pane in it.
    pub directories: bool,
}

impl Query {
    pub fn is_empty(&self) -> bool {
        self.presence.is_none()
            && !self.facts
            && !self.activity
            && self.startup.is_empty()
            && self.screens.is_empty()
            && self.agy_panes.is_empty()
            && self.rss.is_none()
            && !self.rows
            && !self.hook_rows
            && !self.alive
            && !self.access
            && !self.directories
    }

    /// Ask for a pane's screen, once.
    pub fn screen(&mut self, sid16: &str) {
        if !self.screens.iter().any(|s| s == sid16) {
            self.screens.push(sid16.to_string());
        }
    }

    /// Ask the startup probe of a record, keeping one ask per record.
    pub fn startup(&mut self, id: uuid::Uuid, sid16: String) {
        self.startup.retain(|(other, _)| *other != id);
        self.startup.push((id, sid16));
    }

    /// How many forks the worker will make: the journal's word for a slow
    /// sample.
    pub fn forks(&self) -> usize {
        usize::from(self.presence.is_some())
            + usize::from(self.facts || self.rss.is_some())
            + usize::from(self.activity)
            + self.startup.len() * 2
            + self.screens.len()
            + self.agy_panes.iter().filter(|t| !self.screens.contains(&t.sid)).count()
            + usize::from(self.rss.is_some())
            + usize::from(self.rows)
            + usize::from(self.hook_rows)
            + usize::from(self.alive)
            + usize::from(self.access)
            + usize::from(self.directories)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresenceTarget {
    pub token: uuid::Uuid,
    pub sid: String,
    pub pid: u32,
}
pub struct PresenceSample {
    pub target: PresenceTarget,
    pub activity: Option<(bool, u64)>,
}

/// What the worker read. `None` where the query did not ask or tmux did not
/// answer: the writer's absorb of each part runs only on `Some`.
pub struct Sample {
    pub presence: Option<PresenceSample>,
    pub gen: u64,
    /// Epoch ms when the reads began: the time every observation is dated.
    pub at: u64,
    pub facts: Option<Vec<PaneFacts>>,
    pub activity: Option<Vec<(String, u64)>>,
    /// Per startup candidate: whether the pane has printed anything, and its
    /// title.
    pub startup: Vec<(uuid::Uuid, bool, Option<String>)>,
    pub screens: HashMap<String, InputScreen>,
    pub agy_sampled: Vec<AgyPaneTarget>,
    pub agy_permissions: Vec<AgyPaneTarget>,
    pub agy_quotas: Vec<AgyPaneTarget>,
    pub agy_idles: Vec<(AgyPaneTarget, InputScreen)>,
    pub agy_thoughts: Vec<(AgyPaneTarget, Option<String>)>,
    /// RSS by pane process group, over the query's names.
    pub rss: Option<HashMap<i32, u64>>,
    pub rows: Option<Vec<ProcRow>>,
    /// None means not requested; Err means the requested process read failed.
    pub hook_rows: Option<Result<Vec<HookProcess>, ()>>,
    pub alive: Option<bool>,
    pub access: Option<Access>,
    /// Every live pane's directory; `Err` is a server that did not answer,
    /// which proves no directory free.
    pub directories: Option<Result<Vec<std::path::PathBuf>, ()>>,
    /// How long the reads took, for the journal.
    pub took: Duration,
    pub forks: usize,
}

/// The worker's whole job: every read the query asks, in one pass.
pub fn take(backend: &TmuxBackend, repo: &Path, q: Query, gen: u64, at: u64) -> Sample {
    let started = Instant::now();
    let forks = q.forks();
    let alive = q.alive.then(|| backend.guard_alive()).flatten();
    let facts =
        (q.facts || q.rss.is_some() || q.directories).then(|| backend.pane_facts().ok()).flatten();
    let directories = q.directories.then(|| backend.live_directories().map_err(|_| ()));
    let rows = q.rows.then(process_rows);
    let hook_rows = q.hook_rows.then(|| facts.as_deref().and_then(hook_process_rows).ok_or(()));
    let rss = match (&q.rss, &facts) {
        (Some(ours), Some(facts)) => {
            let pgids: HashSet<i32> = facts
                .iter()
                .filter(|p| !p.pane_dead && ours.contains(&p.session_name))
                .map(|p| p.pane_pid)
                .collect();
            Some(crate::resources::measure_rss_by(&pgids))
        }
        _ => None,
    };
    let activity = q.activity.then(|| backend.activity().ok()).flatten();
    let startup = q
        .startup
        .iter()
        .map(|(id, sid)| {
            let has_output =
                backend.capture_tail(sid, 3).map(|lines| !lines.is_empty()).unwrap_or(false);
            (*id, has_output, backend.pane_title(sid).ok())
        })
        .collect();
    let screens: HashMap<_, _> = q
        .screens
        .iter()
        .filter_map(|sid| {
            let screen = composer_screen(backend, sid, q.claude.contains(sid));
            screen.ok().map(|s| (sid.clone(), s))
        })
        .collect();
    let mut agy_sampled = Vec::new();
    let mut agy_thoughts = Vec::new();
    let mut agy_permissions = Vec::new();
    let mut agy_quotas = Vec::new();
    let mut agy_idles = Vec::new();
    for mut target in q.agy_panes {
        let captured;
        let screen = if q.screens.contains(&target.sid) {
            screens.get(&target.sid)
        } else {
            captured = backend.capture_input_screen(&target.sid).ok();
            captured.as_ref()
        };
        let Some(screen) = screen else { continue };
        agy_sampled.push(target.clone());
        if crate::agents::agy::file_access(&screen.lines) {
            agy_permissions.push(target);
        } else if matches!(
            target.record.state,
            SessionState::Unknown { .. }
                | SessionState::RequiresAction {
                    reason: mesimon_core::board::Reason::QuotaResume
                }
        ) && crate::agents::agy::quota_modal(screen)
        {
            agy_quotas.push(target);
        } else if target.record.state == SessionState::Running {
            agy_thoughts.push((target, crate::agents::agy::spinner::thought(screen)));
        } else if crate::agents::agy::idle_composer_screen(screen) {
            target.populate_tray_only(screen);
            agy_idles.push((target, screen.clone()));
        }
    }

    let access = q.access.then(|| backend.folder_access(repo));
    let presence = q.presence.map(|target| PresenceSample {
        activity: backend.client_presence(&target.sid, target.pid),
        target,
    });
    Sample {
        presence,
        gen,
        at,
        facts,
        activity,
        startup,
        screens,
        agy_sampled,
        agy_thoughts,
        agy_permissions,
        agy_quotas,
        agy_idles,
        rss,
        rows,
        hook_rows,
        alive,
        access,
        directories,
        took: started.elapsed(),
        forks,
    }
}

/// The process table for Claude bash-mode candidates (T-707): whole
/// command lines, since a `!` shell's carries the person's words (T-1106).
/// Like the hook rows' argv, they stay in memory and never reach the feed.
pub fn process_rows() -> Vec<ProcRow> {
    let Ok(out) =
        std::process::Command::new("ps").args(["axww", "-o", "pid=,ppid=,etime=,args="]).output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    mesimon_core::board::parse_ps_rows(&String::from_utf8_lossy(&out.stdout))
}

/// A failed read is not an empty tree. Full argv stays in memory and is
/// never put in the feed (it can contain the person's prompt).
fn hook_process_rows(facts: &[PaneFacts]) -> Option<Vec<HookProcess>> {
    let out = std::process::Command::new("ps")
        .args(["axww", "-o", "pid=,ppid=,etime=,args="])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let roots: HashSet<_> = facts.iter().filter(|f| !f.pane_dead).map(|f| f.pane_pid).collect();
    let birth = birth_reader();
    let mut rows = Vec::new();
    for row in mesimon_core::board::parse_ps_rows(&String::from_utf8_lossy(&out.stdout)) {
        if !roots.contains(&row.pid) && !roots.contains(&row.ppid) {
            continue;
        }
        // Whole-second etime cannot distinguish infrastructure born just
        // before a prompt from a hook born during the turn. An unreadable
        // birth leaves this sample unknown, never an empty tree.
        let (born_ms, pgid) = match birth(row.pid) {
            Ok(b) => b,
            // Exiting between ps and the birth read, or exited and not yet
            // reaped, is positive absence, not a broken reader: it must
            // retain the rewake grace (T-1075).
            Err(Unread::Gone) => continue,
            Err(Unread::Failed) => return None,
        };
        rows.push(HookProcess { pid: row.pid, ppid: row.ppid, pgid, born_ms, argv: row.args });
    }
    Some(rows)
}

/// Why a birth read has no answer.
#[derive(Debug, PartialEq)]
enum Unread {
    /// No live process: reaped, or exited and not yet reaped.
    Gone,
    /// The process may be alive and was not read.
    Failed,
}

/// A process's birth (epoch ms) and process group, by pid.
#[cfg(target_os = "macos")]
fn birth_reader() -> impl Fn(i32) -> Result<(u64, i32), Unread> {
    process_birth_ms
}

/// A process's birth (epoch ms) and process group, by pid: the boot clock
/// read once a sample, not once a process.
#[cfg(target_os = "linux")]
fn birth_reader() -> impl Fn(i32) -> Result<(u64, i32), Unread> {
    let clock = boot_clock();
    move |pid| process_birth_ms(pid, clock.as_ref().ok_or(Unread::Failed)?)
}

#[cfg(target_os = "macos")]
fn process_birth_ms(pid: i32) -> Result<(u64, i32), Unread> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_bsdinfo>();
    // SAFETY: proc_pidinfo receives a correctly sized writable buffer; it
    // is read only after the kernel reports that it filled the whole one.
    let read = unsafe {
        libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size as i32)
    };
    if read != size as i32 {
        // ESRCH for a zombie too, which `kill(pid, 0)` still finds; another
        // user's process is EPERM (measured, macOS 27).
        let errno = std::io::Error::last_os_error().raw_os_error();
        return Err(if read <= 0 && errno == Some(libc::ESRCH) {
            Unread::Gone
        } else {
            Unread::Failed
        });
    }
    // SAFETY: the successful read above initialized every byte.
    let info = unsafe { info.assume_init() };
    Ok((
        info.pbi_start_tvsec.saturating_mul(1000) + info.pbi_start_tvusec / 1000,
        info.pbi_pgid as i32,
    ))
}

/// When the machine booted (epoch ms) and its clock ticks a second: what
/// `/proc/<pid>/stat`'s start time is counted from and in.
#[cfg(target_os = "linux")]
struct BootClock {
    boot_ms: u64,
    hz: u64,
}

#[cfg(target_os = "linux")]
fn boot_clock() -> Option<BootClock> {
    let uptime = std::fs::read_to_string("/proc/uptime").ok()?;
    let uptime = uptime.split_whitespace().next()?.parse::<f64>().ok()?;
    // SAFETY: sysconf reads a constant system clock rate and takes no pointers.
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if hz <= 0 {
        return None;
    }
    let now = mesimon_core::clock::now_ms();
    Some(BootClock { boot_ms: now.saturating_sub((uptime * 1000.0) as u64), hz: hz as u64 })
}

#[cfg(target_os = "linux")]
fn process_birth_ms(pid: i32, clock: &BootClock) -> Result<(u64, i32), Unread> {
    // A zombie's stat still reads; only a reaped process is missing.
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).map_err(|e| {
        match (e.kind(), e.raw_os_error()) {
            (std::io::ErrorKind::NotFound, _) | (_, Some(libc::ESRCH)) => Unread::Gone,
            _ => Unread::Failed,
        }
    })?;
    let parse = || {
        let (_, fields) = stat.rsplit_once(')')?;
        let pgid = fields.split_whitespace().nth(2)?.parse::<i32>().ok()?;
        let ticks = fields.split_whitespace().nth(19)?.parse::<u64>().ok()?;
        Some((clock.boot_ms + ticks * 1000 / clock.hz, pgid))
    };
    parse().ok_or(Unread::Failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_counts_its_forks_and_asks_each_pane_once() {
        let mut q = Query::default();
        assert!(q.is_empty());
        q.screen("a");
        q.screen("a");
        q.screen("b");
        let id = uuid::Uuid::new_v4();
        q.startup(id, "a".into());
        q.startup(id, "a".into());
        q.facts = true;
        q.rss = Some(HashSet::new());
        q.rows = true;
        assert!(!q.is_empty());
        assert_eq!(q.screens, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(q.startup.len(), 1);
        // facts once for the facts and the rss, two per startup, one per
        // screen, the rss's ps, the rows' ps.
        assert_eq!(q.forks(), 1 + 2 + 2 + 1 + 1);
    }

    fn zombie(pid: u32) -> bool {
        let out = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim_start().starts_with('Z')
    }

    /// T-1075: a review hook that exited before its parent reaped it failed
    /// the whole sample, so the held Stop skipped its rewake grace.
    #[test]
    fn an_exited_unreaped_child_is_absence_not_a_failed_read() {
        let mut live = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let mut done = std::process::Command::new("true").spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !zombie(done.id()) {
            assert!(Instant::now() < deadline, "child never became a zombie");
            std::thread::sleep(Duration::from_millis(10));
        }
        let pane = PaneFacts {
            session_name: String::new(),
            pane_pid: std::process::id() as i32,
            pane_dead: false,
            reaped: false,
            server_pid: 1,
            pane_id: "%1".into(),
            current_command: String::new(),
            attached: false,
            activity: None,
            title: String::new(),
        };
        let rows = hook_process_rows(&[pane]);
        let zombie_left = zombie(done.id());
        live.kill().unwrap();
        live.wait().unwrap();
        done.wait().unwrap();
        assert!(zombie_left, "the zombie was reaped before the read");
        let rows = rows.expect("an unreaped exit failed the process read");
        let row = rows.iter().find(|r| r.pid == live.id() as i32).expect("live child missing");
        // SAFETY: getpgrp takes no arguments and cannot fail.
        assert_eq!(row.pgid, unsafe { libc::getpgrp() });
        assert!(row.born_ms.abs_diff(mesimon_core::clock::now_ms()) < 60_000);
        // A zombie row, where the platform still lists one, reads as exited.
        assert!(rows
            .iter()
            .filter(|r| r.pid == done.id() as i32)
            .all(|r| r.argv.contains("<defunct>") || r.argv.starts_with('(')));
        assert_eq!(birth_reader()(done.id() as i32), Err(Unread::Gone), "reaped");
    }

    #[test]
    fn a_process_that_exists_is_never_read_as_gone() {
        let birth = birth_reader();
        // Our own process reads; pid 1 exists and may be unreadable to us.
        assert!(birth(std::process::id() as i32).is_ok());
        assert_ne!(birth(1), Err(Unread::Gone));
    }
}
