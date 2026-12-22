//! The person's shells: the `!` terminals (T-2030), and the shell sessions
//! saved before them, their frozen captures and their close.
use super::*;
use mesimon_core::board::foreground_of;
use mesimon_core::command::{ShellOutput, TerminalItem};
use mesimon_core::reconcile::PaneSnapshot;
use std::collections::BTreeMap;

/// The `!` terminals alive on the private server, by directory (`None` the
/// checkout's). Seeded from the startup snapshot, kept by the pane poll, and
/// entered as one opens, so its row is on the rail the moment the user is
/// back. In memory only: the panes are the record.
#[derive(Default)]
pub(super) struct Terminals {
    map: BTreeMap<Option<ulid::Ulid>, Terminal>,
    /// When the board itself last opened or closed one. A pane sample begun
    /// before it says nothing about the terminals.
    touched_at: u64,
    /// The startup's inspection failed: which are open is not known yet.
    unread: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Terminal {
    /// The command it is running, `None` at a prompt.
    foreground: Option<String>,
    /// Which pane it is; `None` until a sample or its opening read it.
    pane_key: Option<String>,
}

impl Terminals {
    /// Nothing has read a command or a key yet. `inspected`: `snap` is
    /// proof, not the empty answer of a failed inspection.
    pub fn seeded(snap: &[PaneSnapshot], inspected: bool) -> Self {
        let map = snap
            .iter()
            .filter(|p| !p.pane_dead)
            .filter_map(|p| terminal_ticket_of(&p.session_name))
            .map(|t| (t, Terminal::default()))
            .collect();
        Self { map, touched_at: 0, unread: !inspected }
    }

    /// None is open, nor may be.
    pub fn is_empty(&self) -> bool {
        self.map.is_empty() && !self.unread
    }

    /// Whether `ticket` has one, or may: an unread server clears nobody.
    pub fn may_hold(&self, ticket: ulid::Ulid) -> bool {
        self.unread || self.is_open(Some(ticket))
    }

    pub fn is_open(&self, ticket: Option<ulid::Ulid>) -> bool {
        self.map.contains_key(&ticket)
    }

    /// `Some(busy)` for an open one.
    pub fn busy(&self, ticket: ulid::Ulid) -> Option<bool> {
        self.map.get(&Some(ticket)).map(|t| t.foreground.is_some())
    }

    pub fn items(&self) -> Vec<TerminalItem> {
        self.map
            .iter()
            .map(|(ticket, t)| TerminalItem {
                ticket: *ticket,
                foreground: t.foreground.clone(),
                pane_key: t.pane_key.clone(),
            })
            .collect()
    }

    pub fn opened(&mut self, ticket: Option<ulid::Ulid>, pane_key: Option<String>, now: u64) {
        self.touched_at = now;
        let entry = self.map.entry(ticket).or_default();
        if entry.pane_key != pane_key {
            *entry = Terminal { foreground: None, pane_key };
        }
    }

    pub fn closed(&mut self, ticket: ulid::Ulid, now: u64) {
        self.touched_at = now;
        self.map.remove(&Some(ticket));
    }

    /// The pane poll's reading, begun at `at`. True when it changed anything.
    pub fn sampled(
        &mut self,
        facts: &[mesimon_backend_tmux::PaneFacts],
        shell: &str,
        at: u64,
    ) -> bool {
        if at <= self.touched_at {
            return false;
        }
        let map = facts
            .iter()
            .filter(|f| !f.pane_dead)
            .filter_map(|f| {
                let ticket = terminal_ticket_of(&f.session_name)?;
                let foreground = foreground_of(&f.current_command, shell);
                Some((ticket, Terminal { foreground, pane_key: Some(f.pane_key()) }))
            })
            .collect();
        let first = std::mem::take(&mut self.unread);
        std::mem::replace(&mut self.map, map) != self.map || first
    }
}

const OUTPUT_BYTES: usize = 16 * 1024;

impl Daemon {
    /// How many shells the ticket has open, its `!` terminal included.
    pub(super) fn agent_shell_count(&self, ticket: ulid::Ulid) -> usize {
        let sessions = self
            .board
            .sessions
            .iter()
            .filter(|r| r.ticket == ticket && r.kind == SessionKind::Bash && r.state.has_pane())
            .count();
        sessions + usize::from(self.terminals.is_open(Some(ticket)))
    }

    /// Whether the ticket's `!` terminal keeps it on the board (T-2030): off
    /// it nothing would list the shell, and on a shared checkout no teardown
    /// ever ends it. One still opening or closing counts. Asked by the
    /// archive, the snooze, the delete, the archive offer, a teammate's
    /// archive and the reclaim of an archived worktree.
    pub(super) fn terminal_holds(&self, ticket: ulid::Ulid) -> bool {
        self.terminals.may_hold(ticket)
            || self.terminal_opening(ticket)
            || self.responsive.closing.contains_key(&ticket)
    }

    /// Validate kind, ownership and the pane generation before any capture or close.
    fn shell_pane(&self, ticket: ulid::Ulid, id: uuid::Uuid) -> Result<(String, String), String> {
        let rec = self
            .board
            .sessions
            .iter()
            .find(|r| {
                r.id == id
                    && r.ticket == ticket
                    && r.kind == SessionKind::Bash
                    && r.state.has_pane()
            })
            .ok_or("no live shell on this ticket")?;
        let name = format!("={}:0.0", rec.sid16());
        let key = self.backend.pane_key(&name).map_err(|_| "shell is unavailable")?;
        if !shell_key_matches(rec.pane_key.as_deref(), &key) {
            return Err("shell changed; read the ticket again".into());
        }
        let pane = pane_of_key(&key).ok_or("shell identity is unavailable")?.to_owned();
        Ok((key, pane))
    }

    fn capture_shell_output(
        &self,
        ticket: ulid::Ulid,
        id: uuid::Uuid,
    ) -> Result<ShellOutput, String> {
        let (key, pane) = self.shell_pane(ticket, id)?;
        let (raw, alternate, history_omitted) =
            self.backend.capture_shell(&pane).map_err(|e| e.to_string())?;
        if self.shell_pane(ticket, id)?.0 != key {
            return Err("shell changed during capture; try again".into());
        }
        let (text, truncated) = bounded_output(&raw);
        Ok(ShellOutput {
            shell: id,
            captured_at_ms: now_ms(),
            source: if alternate { "terminal_screen" } else { "terminal_scrollback" }.into(),
            truncated: truncated || history_omitted,
            text,
        })
    }

    pub(super) fn local_shell_capture(&self, id: uuid::Uuid) -> Response {
        let Some(ticket) = self.board.session(id).map(|r| r.ticket) else {
            return Response::Err { message: "no live shell".into() };
        };
        self.capture_shell_output(ticket, id).map_or_else(
            |message| Response::Err { message },
            |output| Response::ShellOutput { output },
        )
    }

    /// The `!` terminal's frozen preview: words, and nothing about the
    /// terminal changes.
    pub(super) fn local_terminal_capture(&self, ticket: ulid::Ulid) -> Response {
        let capture = || -> Result<Response, String> {
            if !self.terminals.is_open(Some(ticket)) {
                return Err("no terminal".into());
            }
            let name = format!("={}:0.0", terminal_name(Some(ticket)));
            let key = self.backend.pane_key(&name).map_err(|_| "terminal is unavailable")?;
            let pane = pane_of_key(&key).ok_or("terminal identity is unavailable")?;
            let (raw, _, omitted) = self.backend.capture_shell(pane).map_err(|e| e.to_string())?;
            if self.backend.pane_key(&name).ok().as_ref() != Some(&key) {
                return Err("terminal changed during capture; try again".into());
            }
            let (text, truncated) = bounded_output(&raw);
            Ok(Response::TerminalOutput { text, truncated: truncated || omitted })
        };
        capture().unwrap_or_else(|message| Response::Err { message })
    }
}

/// A close's reads and its kill, on the worker (`begin_terminal_close`).
/// Nothing closes where another shell has taken the drawn one's place,
/// someone is attached, a job runs in it, or tmux could not be read. One
/// that already went is closed.
pub(super) fn end_terminal(
    backend: &TmuxBackend,
    shell: &str,
    ticket: ulid::Ulid,
    seen: &str,
) -> Result<(), String> {
    let name = terminal_name(Some(ticket));
    let facts = backend.pane_facts().map_err(|_| JOBS_UNKNOWN)?;
    let panes: Vec<_> = facts.iter().filter(|f| f.session_name == name).collect();
    if panes.iter().all(|f| f.pane_dead) {
        return Ok(());
    }
    // Split from inside: the board drew one pane, the kill would take all.
    let [fact] = panes[..] else {
        return Err("terminal is split into several panes ∙ open it and close them there".into());
    };
    if fact.pane_key() != seen {
        return Err(CHANGED.into());
    }
    if fact.attached {
        return Err(ATTACHED.into());
    }
    terminal_idle(live_children(fact.pane_pid)?, foreground_of(&fact.current_command, shell))?;
    match backend.kill_session_if(&name, seen) {
        Ok(true) => Ok(()),
        Ok(false) => Err(CHANGED.into()),
        Err(e) => Err(format!("terminal close failed: {e}")),
    }
}

const CHANGED: &str = "the terminal changed ∙ look again";
pub(super) const ATTACHED: &str = "terminal is attached — return to the board first";

/// Older records have no pane generation; a recorded generation must still match.
fn shell_key_matches(recorded: Option<&str>, observed: &str) -> bool {
    recorded.is_none_or(|key| key == observed)
}

/// A terminal closes only at its prompt. Its children cover a stopped or
/// background job, the foreground a program that replaced the shell.
fn terminal_idle(children: Vec<String>, foreground: Option<String>) -> Result<(), String> {
    let running = if children.is_empty() { Vec::from_iter(foreground) } else { children };
    if running.is_empty() {
        return Ok(());
    }
    Err(format!("terminal is still running a job ({}) — end it first", running.join(", ")))
}

fn bounded_output(raw: &str) -> (String, bool) {
    let clean = mesimon_core::text::scrub_lines(raw);
    let mut rows: Vec<_> = clean.lines().collect();
    // tmux includes the unused screen rows. They are padding, not lost output.
    while rows.last().is_some_and(|row| row.trim().is_empty()) {
        rows.pop();
    }
    let omitted_rows = rows.len() > 200;
    let tail = rows[rows.len().saturating_sub(200)..].join("\n");
    let truncated = omitted_rows || tail.len() > OUTPUT_BYTES;
    let mut from = tail.len().saturating_sub(OUTPUT_BYTES);
    while !tail.is_char_boundary(from) {
        from += 1;
    }
    (tail[from..].to_owned(), truncated)
}

/// A shell's jobs could not be read, so its close is the person's.
pub(super) const JOBS_UNKNOWN: &str =
    "could not inspect shell jobs; open the shell and exit it yourself";

/// The `%pane` of a `pane_key` (`<server pid>:%<n>`).
fn pane_of_key(key: &str) -> Option<&str> {
    key.split_once(':').map(|(_, pane)| pane).filter(|pane| pane.starts_with('%'))
}

/// Only pgrep's explicit no-match result proves an empty child list.
pub(super) fn parse_children(status: Option<i32>, bytes: &[u8]) -> Result<Vec<String>, String> {
    let unknown = || JOBS_UNKNOWN.to_string();
    let text = std::str::from_utf8(bytes).map_err(|_| unknown())?;
    if status == Some(1) && text.trim().is_empty() {
        return Ok(Vec::new());
    }
    if status != Some(0) || text.trim().is_empty() {
        return Err(unknown());
    }
    text.lines()
        .map(|line| {
            let mut words = line.split_whitespace();
            if !words.next().and_then(|p| p.parse::<u32>().ok()).is_some_and(|pid| pid > 0) {
                return Err(unknown());
            }
            words
                .next()
                .map(mesimon_core::text::scrub_text)
                .filter(|name| !name.is_empty())
                .ok_or_else(unknown)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_legacy_shell_key_is_trusted_but_a_recorded_key_must_match() {
        assert!(shell_key_matches(None, "10:%2"));
        assert!(shell_key_matches(Some("10:%2"), "10:%2"));
        assert!(!shell_key_matches(Some("9:%2"), "10:%2"));
        assert!(!shell_key_matches(Some("10:%1"), "10:%2"));
    }

    #[test]
    fn a_terminal_closes_only_at_its_prompt() {
        assert_eq!(terminal_idle(vec![], None), Ok(()));
        for (children, foreground, named) in [
            (vec!["vim".into(), "sleep".into()], Some("vim".into()), "(vim, sleep)"),
            (vec!["sleep".into()], None, "(sleep)"),
            (vec![], Some("htop".into()), "(htop)"),
        ] {
            let why = terminal_idle(children, foreground).unwrap_err();
            assert!(why.contains("still running a job") && why.contains(named), "{why}");
        }
    }

    /// A sample begun before the board opened or closed a terminal would put
    /// the old answer back: a closed one on the rail, or an opened one off
    /// it, where the archive gate would not see it.
    #[test]
    fn a_sample_older_than_an_open_or_a_close_leaves_the_terminals() {
        let ticket = ulid::Ulid(1);
        let fact = |id: &str| mesimon_backend_tmux::PaneFacts {
            session_name: terminal_name(Some(ticket)),
            pane_pid: 10,
            pane_dead: false,
            reaped: false,
            server_pid: 9,
            pane_id: id.into(),
            current_command: "cargo".into(),
            attached: false,
            activity: None,
            title: String::new(),
        };
        let mut t = Terminals::default();
        t.opened(Some(ticket), Some("9:%4".into()), 100);
        assert!(!t.sampled(&[], "/bin/zsh", 100));
        assert_eq!(t.busy(ticket), Some(false));
        assert!(t.sampled(&[fact("%4")], "/bin/zsh", 101));
        assert_eq!(t.busy(ticket), Some(true));
        assert_eq!(t.items()[0].pane_key.as_deref(), Some("9:%4"));
        t.opened(Some(ticket), Some("9:%4".into()), 110);
        assert_eq!(t.busy(ticket), Some(true), "the same pane keeps what was read of it");
        t.closed(ticket, 120);
        assert!(!t.sampled(&[fact("%4")], "/bin/zsh", 115));
        assert!(!t.is_open(Some(ticket)));
        assert!(t.sampled(&[fact("%5")], "/bin/zsh", 121), "another opened since");
        assert!(t.is_open(Some(ticket)));
    }

    /// A startup that could not read tmux clears no ticket of a terminal;
    /// the first listing that lands does.
    #[test]
    fn an_unread_server_holds_every_ticket_until_a_listing() {
        let ticket = ulid::Ulid(1);
        assert!(!Terminals::seeded(&[], true).may_hold(ticket));
        let mut t = Terminals::seeded(&[], false);
        assert!(t.may_hold(ticket) && !t.is_empty() && t.items().is_empty());
        assert!(t.sampled(&[], "/bin/zsh", 1), "the archive offer is priced again");
        assert!(!t.may_hold(ticket) && t.is_empty());
    }

    #[test]
    fn capture_limits_report_only_output_actually_omitted() {
        let rows = (0..200).map(|i| format!("row {i}")).collect::<Vec<_>>().join("\n");
        assert_eq!(bounded_output(&format!("{rows}\n\n   \n")), (rows.clone(), false));
        assert_eq!(bounded_output(&format!("older\n{rows}\n")), (rows, true));
        assert_eq!(bounded_output("first\n\nlast\n\n"), ("first\n\nlast".into(), false));
        assert!(!bounded_output(&"x".repeat(OUTPUT_BYTES)).1);
        let (tail, truncated) = bounded_output(&"א".repeat(OUTPUT_BYTES));
        assert!(truncated);
        assert!(tail.len() <= OUTPUT_BYTES);
        assert!(tail.chars().all(|c| c == 'א'));
    }

    #[test]
    fn missing_or_malformed_process_evidence_is_not_an_idle_shell() {
        assert_eq!(parse_children(Some(1), b"").unwrap(), Vec::<String>::new());
        assert_eq!(parse_children(Some(0), b"42 vim\n43 sleep\n").unwrap(), ["vim", "sleep"]);
        for (status, text) in [
            (Some(2), &b""[..]),
            (None, &b""[..]),
            (Some(0), &b""[..]),
            (Some(0), &b"42"[..]),
            (Some(0), &b"not-a-pid vim"[..]),
            (Some(1), &b"42 vim"[..]),
        ] {
            assert!(parse_children(status, text).is_err());
        }
    }
}
