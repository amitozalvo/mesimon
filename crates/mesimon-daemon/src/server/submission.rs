//! Submission of text already in a pane. A tmux write is not a receipt.
//! Only a worker waits for paint. The writer reauthorizes each individual key.
use super::*;
use crate::agents::{claude::composer, codex};
use mesimon_backend_tmux::{InputClients, InputScreen};
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use unicode_width::UnicodeWidthStr;
use uuid::Uuid;

const CHANGED: &str = "The message in the agent’s box could not be verified.";
const STILL: &str = "The message is still in the agent’s box.";

/// The caret alone cannot distinguish a suggestion from a draft after
/// Home. Only omit a faint hint at the insertion point. The editor and
/// its cursor remain byte-for-byte intact for every pasted snapshot.
pub(super) fn capture(tm: &TmuxBackend, pane: &str, kind: SessionKind) -> Result<InputScreen> {
    if !matches!(kind, SessionKind::Claude | SessionKind::Codex) {
        return tm.capture_editor(pane, false);
    }
    let (mut screen, styled) = tm.capture_prompt(pane, kind == SessionKind::Claude)?;
    omit_hint(kind, &mut screen, &styled);
    Ok(screen)
}

fn omit_hint(kind: SessionKind, screen: &mut InputScreen, styled: &str) {
    if let Some((2, y)) = screen.cursor {
        if !Editor::read(kind, screen).is_some_and(|e| e.cursor == (2, 0) && e.rows.len() == 1) {
            return;
        }
        let row = &mut screen.lines[y];
        let prompt = if kind == SessionKind::Claude { '❯' } else { '›' };
        if row.starts_with(prompt) && faint_hint(row, styled) {
            row.truncate(prompt.len_utf8());
        }
    }
}

/// tmux -e emits SGR. Colour components (notably 38;2;r;g;b) are
/// arguments, never attributes. Claude may invert the first hint cell.
fn faint_hint(plain: &str, mut styled: &str) -> bool {
    let (mut faint, mut inverse, mut seen) = (false, false, false);
    let mut chars = plain.chars().enumerate();
    while !styled.is_empty() {
        if let Some(rest) = styled.strip_prefix("\x1b[") {
            let Some((codes, tail)) = rest.split_once('m') else { return false };
            styled = tail;
            let mut args = codes.split(';');
            while let Some(code) = args.next() {
                match code {
                    "" | "0" => (faint, inverse) = (false, false),
                    "2" => faint = true,
                    "22" => faint = false,
                    "7" => inverse = true,
                    "27" => inverse = false,
                    "38" | "48" | "58" => match args.next() {
                        Some("2") => {
                            args.nth(2);
                        }
                        Some("5") => {
                            args.next();
                        }
                        _ => return false,
                    },
                    _ => {}
                }
            }
        } else {
            let Some((i, c)) = chars.next() else { return false };
            let Some(rest) = styled.strip_prefix(c) else { return false };
            styled = rest;
            if i >= 2 && !c.is_whitespace() {
                if faint {
                    seen = true;
                } else if !(i == 2 && inverse) {
                    return false;
                }
            }
        }
    }
    seen && chars.next().is_none()
}

/// Only editor cells and the caret relative to them. The whole box can
/// move while output scrolls or a footer appears. A scrolled editor can
/// lose the prompt glyph but still has both horizontal borders.
#[derive(Debug, PartialEq, Eq)]
struct Editor {
    rows: Vec<String>,
    cursor: (usize, usize),
}

impl Editor {
    fn read(kind: SessionKind, screen: &InputScreen) -> Option<Self> {
        let (x, y) = screen.cursor?;
        let lines = &screen.lines;
        let above = lines.get(..=y)?;
        let border = |row: &String| row.starts_with("───") && row.trim_end().ends_with("───");
        let (first, end) = if kind == SessionKind::Codex {
            let first = above.iter().rposition(|r| r.starts_with(['›', '!']))?;
            if !above[first].starts_with('!') && !codex::input_ready(screen) {
                return None;
            }
            // Borderless composers end at the first unindented footer.
            let end = lines[y + 1..].iter().position(|r| !r.starts_with("  "))?;
            (first, y + 1 + end)
        } else {
            if kind == SessionKind::Agy && !composer::agy_input_active(screen) {
                return None;
            }
            let first = above[..y].iter().rposition(border)? + 1;
            let end = y + 1 + lines[y + 1..].iter().position(border)?;
            (first, end)
        };
        Some(Self { rows: lines[first..end].to_vec(), cursor: (x, y - first) })
    }

    fn empty(&self, kind: SessionKind, screen: &InputScreen) -> bool {
        self.cursor == (2, 0)
            && self.rows.len() == 1
            && person_hands::delivery::answer_box_empty(kind, screen)
    }
}

/// Only for the literal, single-line prefill and private registry command.
/// A paste can never derive authority from its text.
pub(super) fn exact(kind: SessionKind, s: &InputScreen, words: &str) -> bool {
    let Some(editor) = Editor::read(kind, s) else { return false };
    let [row] = &editor.rows[..] else { return false };
    let Some(text) = row.strip_prefix(['❯', '>']).and_then(|r| r.strip_prefix([' ', '\u{a0}']))
    else {
        return false;
    };
    editor.cursor == (words.width() + 2, 0)
        && text.strip_prefix(words).is_some_and(|rest| rest.trim_matches(' ').is_empty())
}

/// Bound once, in memory, to the successful write. A manual retry uses
/// the same post-paste image, never a new baseline from a later screen.
pub(super) struct Proof {
    clients: InputClients,
    before: Editor,
    post: OnceLock<Editor>,
    // All target clones share the same two attempts. A changed box
    // forfeits the remaining attempt, even if its contents later revert.
    remaining: AtomicU8,
    // Only a bare Codex /new can advance into the worktree picker.
    new_worktree: bool,
}

impl Proof {
    pub(super) fn begin(
        kind: SessionKind,
        clients: InputClients,
        screen: &InputScreen,
        title: Option<&str>,
    ) -> Result<Self> {
        let before = Editor::read(kind, screen).context(CHANGED)?;
        anyhow::ensure!(
            before.empty(kind, screen)
                || (matches!(clients, InputClients::DetachedSince(_))
                    && title.is_some_and(|t| exact(kind, screen, t))),
            CHANGED
        );
        Ok(Self {
            clients,
            before,
            post: OnceLock::new(),
            remaining: AtomicU8::new(2),
            new_worktree: false,
        })
    }

    fn unchanged(&self, now: Option<&Editor>) -> bool {
        if now.is_some() && self.post.get() == now {
            return true;
        }
        self.remaining.store(0, Relaxed);
        false
    }

    pub(super) fn submit(
        &self,
        kind: SessionKind,
        mut read: impl FnMut() -> Result<InputScreen>,
        mut permit: impl FnMut(&InputScreen, bool) -> Result<()>,
        mut press: impl FnMut(bool) -> Result<()>,
        mut wait: impl FnMut(Duration),
    ) -> Result<()> {
        let mut screen = read()?;
        if self.post.get().is_none() {
            // A capture can precede the redraw. Require two consecutive
            // nonempty paints before asking the writer for the first key.
            for _ in 0..20 {
                let candidate = Editor::read(kind, &screen).filter(|e| {
                    e.rows != self.before.rows
                        && !e.empty(kind, &screen)
                        && (e.cursor != (2, 0) || e.rows.len() > 1)
                });
                wait(Duration::from_millis(40));
                screen = read()?;
                if let Some(post) = candidate {
                    if Editor::read(kind, &screen).as_ref() != Some(&post) {
                        continue;
                    }
                    self.post.set(post).map_err(|_| anyhow::anyhow!(CHANGED))?;
                    break;
                }
            }
        }
        for left in (1..=self.remaining.load(Relaxed)).rev() {
            anyhow::ensure!(
                self.remaining.compare_exchange(left, left - 1, Relaxed, Relaxed).is_ok(),
                CHANGED
            );
            let retry = left == 1;
            anyhow::ensure!(self.unchanged(Editor::read(kind, &screen).as_ref()), CHANGED);
            permit(&screen, retry)?;
            anyhow::ensure!(self.unchanged(Editor::read(kind, &read()?).as_ref()), CHANGED);
            press(retry)?;
            wait(Duration::from_millis(SUBMIT_RETRY_MS));
            screen = read()?;
            let now = Editor::read(kind, &screen);
            if !self.unchanged(now.as_ref()) {
                // The first Enter opened the picker. Its choice belongs
                // to drive_codex_new, with a fresh person and pane check.
                anyhow::ensure!(
                    now.as_ref().is_some_and(|e| e.empty(kind, &screen))
                        || (self.new_worktree && codex::new_worktree_choice(&screen)),
                    CHANGED
                );
                return Ok(());
            }
        }
        anyhow::bail!(STILL)
    }
}

/// The writer's permission, tmux accepting the key, and a provider receipt
/// are distinct events. Record the write even if the receipt wins the race.
pub(super) fn record_key(tx: &Sender<Msg>, id: Uuid, retry: bool, sent: bool) {
    let _ = tx.send(Msg::Submission(Box::new(move |d| {
        d.journal.line(&format!("submission session {id} retry={retry} tmux_key_sent={sent}"));
    })));
}

#[derive(Clone)]
pub(super) struct Target {
    id: Uuid,
    sid: String,
    pane: Option<String>,
    pub(super) kind: SessionKind,
    conversation: Option<String>,
    side: bool,
    idle: bool,
    // A Codex steer parks a clone before the paste worker starts.
    paste: Arc<OnceLock<(String, Proof)>>,
}

impl Target {
    pub(super) fn new(rec: &SessionRecord) -> Self {
        Self {
            id: rec.id,
            sid: rec.sid16(),
            pane: rec.pane_key.clone(),
            kind: rec.kind,
            conversation: rec.kind.conversation_key(rec),
            side: rec.codex_has_side_chats,
            idle: false,
            paste: Default::default(),
        }
    }

    pub(super) fn for_ack(mut self, ack: Ack) -> Self {
        self.idle = ack.is_crown_wake() || ack.word == Ack::QUEUED.word;
        self
    }

    fn clients(&self, tm: &TmuxBackend) -> Result<InputClients> {
        let now = now_ms();
        let since = now / 1000;
        let activity = tm.client_activities(&format!("={}", self.sid))?;
        match PaneClients::of(&activity, now, crownwake::person_idle_ms()) {
            PaneClients::Away => Ok(InputClients::DetachedSince(since)),
            PaneClients::Idle if self.idle => Ok(InputClients::IdleSince { since, activity }),
            _ => anyhow::bail!(CHANGED),
        }
    }

    fn read(&self, tm: &TmuxBackend, pane: &str) -> Result<InputScreen> {
        let screen = capture(tm, pane, self.kind)?;
        if self.kind == SessionKind::Codex {
            return codex::selected_view(&screen, self.side)
                .map(|s| s.into_owned())
                .context(CHANGED);
        }
        Ok(screen)
    }

    pub(super) fn submit(
        &self,
        tm: &TmuxBackend,
        words: &str,
        immediate: bool,
        mut report: impl FnMut(bool, bool),
        mut permit: impl FnMut(bool) -> Result<()>,
    ) -> Result<()> {
        let pane = self.pane.as_deref().context(CHANGED)?;
        let (expected, proof) = self.paste.get().context(CHANGED)?;
        anyhow::ensure!(expected == words, CHANGED);
        proof.submit(
            self.kind,
            || self.read(tm, pane),
            |_, retry| permit(retry),
            |retry| {
                let write = tm.submit_to_pane(
                    &self.sid,
                    pane,
                    &proof.clients,
                    (immediate && !retry).then_some(self.kind),
                );
                report(retry, write.is_ok());
                write
            },
            std::thread::sleep,
        )
    }

    pub(in crate::server) fn can_retry(&self) -> bool {
        self.paste.get().is_some_and(|(_, proof)| {
            proof.post.get().is_some() && proof.remaining.load(Relaxed) == 1
        })
    }

    pub(super) fn paste(
        &self,
        tm: &TmuxBackend,
        words: &str,
        permit: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        self.append(tm, words, None, permit).map(drop)
    }

    /// A fresh launch can already contain the board's literal title.
    /// Treat only that exact prefill as the prefix of the new prompt.
    pub(super) fn append(
        &self,
        tm: &TmuxBackend,
        words: &str,
        title: Option<&str>,
        permit: impl FnOnce() -> Result<()>,
    ) -> Result<String> {
        let pane = self.pane.as_deref().context(CHANGED)?;
        let mut expected = words.to_owned();
        let mut proof = None;
        let check = || {
            permit()?;
            let clients = self.clients(tm)?;
            let screen = self.read(tm, pane)?;
            let title = title.map(|t| format!("{t} "));
            let mut p = Proof::begin(self.kind, clients.clone(), &screen, title.as_deref())?;
            if !p.before.empty(self.kind, &screen) {
                expected.insert_str(0, title.as_deref().context(CHANGED)?);
                if words.is_empty() {
                    let _ = p.post.set(Editor::read(self.kind, &screen).context(CHANGED)?);
                }
            }
            p.new_worktree = self.kind == SessionKind::Codex && expected.trim() == "/new";
            proof = Some(p);
            Ok(clients)
        };
        if words.is_empty() {
            check()?;
            anyhow::ensure!(!expected.is_empty(), CHANGED);
        } else {
            let shell = self.kind == SessionKind::Codex && road::is_shell(words);
            tm.paste_to_pane(
                &self.sid,
                pane,
                if shell { &words[1..] } else { words },
                shell,
                check,
            )?;
        }
        self.paste
            .set((expected.clone(), proof.context(CHANGED)?))
            .map_err(|_| anyhow::anyhow!(CHANGED))?;
        Ok(expected)
    }

    pub(super) fn plan(&self, tm: &TmuxBackend) -> Result<()> {
        let pane = self.pane.as_deref().context(CHANGED)?;
        let proof = Proof::begin(self.kind, self.clients(tm)?, &self.read(tm, pane)?, None)?;
        tm.type_plan(&self.sid, pane, &proof.clients)?;
        self.paste.set(("/plan".into(), proof)).map_err(|_| anyhow::anyhow!(CHANGED))
    }

    /// The mod checks its native editor before filling it. Start watching
    /// clients before handing it the frame, never on its later report.
    pub(super) fn before_fill(&self, tm: &TmuxBackend, words: &str) -> Result<()> {
        let pane = self.pane.as_deref().context(CHANGED)?;
        let proof = Proof::begin(self.kind, self.clients(tm)?, &self.read(tm, pane)?, None)?;
        self.paste.set((words.into(), proof)).map_err(|_| anyhow::anyhow!(CHANGED))
    }

    pub(super) fn permit(&self, tx: &Sender<Msg>, receipt: ulid::Ulid, retry: bool) -> Result<()> {
        let (answer, wait) = channel();
        let target = self.clone();
        tx.send(Msg::Submission(Box::new(move |d| {
            let _ = answer.send(target.authorized(d, receipt, retry));
        })))
        .map_err(|_| anyhow::anyhow!(CHANGED))?;
        wait.recv_timeout(Duration::from_secs(2))?
    }

    fn authorized(&self, d: &mut Daemon, receipt: ulid::Ulid, retry: bool) -> Result<()> {
        let id = self.id;
        let same = d.board.session(id).is_some_and(|s| {
            s.kind == self.kind
                && s.pane_key == self.pane
                && s.kind.conversation_key(s) == self.conversation
                && !s.observe_only()
                && !s.on_trust_dialog()
                && !s.on_agy_sign_in()
        });
        let waiting = d.pane_waits_on_you(id);
        let dialog = d.control_dialog_request(id).is_some();
        // A pane-only review marker can outlive the closed tray until
        // Stop settles. A live tray fails the fresh editor check.
        let editable = d.board.session(id).is_some_and(|s| {
            s.on_plan_dialog() && (d.agy_reviewing(id) || (!dialog && s.agy_pane_review()))
        });
        let open = (!waiting && !dialog) || editable || (!dialog && d.redirecting_after_denial(id));
        let allowed = if same
            && open
            && d.owed
                .get(&id)
                .and_then(|o| o.hand_answer.as_ref().map(|(op, _)| (o.ticket, *op)))
                .is_none_or(|(t, op)| d.hand_input_allowed(t, op))
        {
            d.steer_check(id, receipt, steer::Look::After).map_err(anyhow::Error::msg)
        } else {
            Err(anyhow::anyhow!(CHANGED))
        };
        d.journal.line(&format!(
            "submission {receipt} session {id} retry={retry} allowed={} same={same} waiting={waiting} dialog={dialog}", allowed.is_ok()
        ));
        allowed
    }
}

pub(super) struct Recovery {
    target: Target,
    words: String,
    immediate: bool,
}

impl Daemon {
    pub(super) fn submit_box(
        &mut self,
        target: Target,
        words: String,
        immediate: bool,
    ) -> Result<()> {
        self.start_submission(Recovery { target, words, immediate }, false)
    }

    pub(super) fn submit_pending_box(&mut self, id: Uuid, immediate: bool) -> Result<()> {
        let (target, words) =
            self.owed.get_mut(&id).and_then(|o| o.input_target.take()).context(CHANGED)?;
        self.start_submission(Recovery { target, words, immediate }, false)
    }

    pub(super) fn retry_prompt_delivery(
        &mut self,
        ticket: ulid::Ulid,
        id: Uuid,
        text: String,
    ) -> Response {
        let pending = self
            .owed
            .get_mut(&id)
            .filter(|o| o.ticket == ticket && o.recovery.as_ref().is_some_and(|p| p.words == text))
            .and_then(|o| o.recovery.take());
        if pending.is_some_and(|p| self.start_submission(p, true).is_ok()) {
            Response::Ok
        } else {
            Response::Err {
                message: "Open the agent’s pane to check the message. No keys were sent.".into(),
            }
        }
    }

    fn start_submission(&mut self, job: Recovery, manual: bool) -> Result<()> {
        let Recovery { target, words, immediate } = job;
        let id = target.id;
        let receipt = self.owed.get(&id).context(CHANGED)?.receipt_id;
        anyhow::ensure!(self.submissions.insert(receipt), CHANGED);
        let tm = self.backend.clone();
        let tx = self.tx.clone();
        let (done, wait) = channel();
        let watched = self.steer_calls.is_some();
        if let Some(calls) = &mut self.steer_calls {
            calls.push(wait);
        }
        self.journal
            .line(&format!("submission {receipt} session {id} checking box manual={manual}"));
        let abandoned = Msg::Submission(Box::new(move |d| {
            d.submissions.remove(&receipt);
            d.journal.line(&format!("submission {receipt} session {id} worker stopped"));
            for apply in d.steer_effects.remove(&receipt).unwrap_or_default() {
                apply(d, false);
            }
        }));
        person_hands::delivery::answer_worker(tx.clone(), abandoned, move || {
            let report = |retry, sent| {
                record_key(&tx, id, retry, sent);
                if sent && !retry && target.kind == SessionKind::Codex {
                    let _ = tx.send(Msg::Submission(Box::new(move |d| {
                        if d.owed
                            .get(&id)
                            .is_some_and(|o| o.receipt_id == receipt && o.ack.is_crown_wake())
                        {
                            d.codex_entered(id, now_ms());
                            d.wake_entered(id);
                        }
                    })));
                }
            };
            let result = target.submit(&tm, &words, immediate && !manual, report, |retry| {
                target.permit(&tx, receipt, retry)
            });
            Msg::Submission(Box::new(move |d| {
                d.submissions.remove(&receipt);
                let pending = d.owed.get(&id).is_some_and(|o| o.receipt_id == receipt);
                let outcome = if !pending {
                    "retired"
                } else if result.is_err() {
                    "unconfirmed"
                } else {
                    "left box"
                };
                d.journal.line(&format!("submission {receipt} session {id} {outcome}"));
                let failed = pending && result.is_err();
                if failed {
                    let ticket = d.owed[&id].ticket;
                    if watched && target.can_retry() && !d.control_owns(id) {
                        if let Some(owed) = d.owed.get_mut(&id) {
                            owed.recovery = Some(Recovery { target, words, immediate });
                        }
                    }
                    d.feed.board_outcome("daemon", "prompt_not_sent", Some(ticket), CHANGED);
                    if d.control_owns(id) {
                        d.control_unconfirmed(id);
                    }
                    if d.session_kind(id) == SessionKind::Claude
                        && d.owed[&id].sent.is_some()
                        && d.owed[&id].presses == 0
                        && d.owed[&id].frame.is_none()
                    {
                        if let Some(o) = d.drop_owed(id) {
                            if let Some(ask) = o.ask {
                                d.crown_ask_lost(
                                    o.seat,
                                    Some(ask),
                                    "delivery failed part-way after the paste, before confirmation",
                                );
                            }
                            d.mark_unsent(id, o.unsent_source(), o.sent, CHANGED);
                        }
                    }
                    if d.session_kind(id) == SessionKind::Codex
                        && !d.codex_plan_typed.contains_key(&id)
                        && !d.fail_parked_answer(id)
                    {
                        d.release_codex_paste(id, ticket);
                    }
                    d.broadcast();
                } else if pending && d.control_owns(id) && !d.codex_plan_typed.contains_key(&id) {
                    d.control_submitted(id);
                }
                for apply in d.steer_effects.remove(&receipt).unwrap_or_default() {
                    apply(d, !failed);
                }
                let _ = done.send(if failed {
                    Err(mesimon_core::command::PROMPT_UNCONFIRMED.into())
                } else {
                    Ok(())
                });
            }))
        });
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    // Pipe-only test doubles have no editor. Give the real guard a repaint
    // before each Enter, and keep stdin receipts independent of the paint.
    pub(in crate::server) fn editor(d: &mut Daemon, dir: &std::path::Path, marker: &str) {
        let sid = d.board.sessions[0].sid16();
        let argv = [
            "/bin/sh".into(),
            "-c".into(),
            r#"exec python3 -u -c "$1" "$2" >received"#.into(),
            "sh".into(),
            include_str!("../../../mesimon/tests/common/editor.py").into(),
            marker.into(),
        ];
        let pane = d.backend.spawn(&sid, dir, &argv).unwrap();
        d.board.sessions[0].pane_key = Some(pane);
        let until = Instant::now() + Duration::from_secs(5);
        while !d
            .backend
            .capture_editor(&sid, marker == "❯")
            .is_ok_and(|s| s.lines.iter().any(|r| r.starts_with(marker)))
        {
            assert!(Instant::now() < until, "editor did not paint");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub(in crate::server) fn drain(
        d: &mut Daemon,
        rx: &std::sync::mpsc::Receiver<Msg>,
    ) -> Result<(), String> {
        let calls = d.steer_calls.take().unwrap();
        assert!(!calls.is_empty());
        for call in calls {
            let until = Instant::now() + Duration::from_secs(5);
            loop {
                if let Ok(outcome) = call.try_recv() {
                    outcome?;
                    break;
                }
                assert!(Instant::now() < until);
                if let Ok(Msg::Submission(step)) = rx.recv_timeout(Duration::from_millis(50)) {
                    step(d);
                }
            }
        }
        Ok(())
    }

    fn painted(kind: SessionKind, words: &str) -> InputScreen {
        let marker = match kind {
            SessionKind::Claude => '❯',
            SessionKind::Codex => '›',
            _ => '>',
        };
        let rule = "─".repeat(20);
        let mut lines = vec![rule.clone()];
        for (i, line) in words.split('\n').enumerate() {
            lines.push(format!("{} {line}", if i == 0 { marker } else { ' ' }));
        }
        let cursor = Some((lines.last().unwrap().width(), lines.len() - 1));
        lines.push(if kind == SessionKind::Codex { String::new() } else { rule });
        InputScreen { lines, cursor }
    }

    #[test]
    fn a_hidden_claude_caret_reaches_the_hand_probe_and_the_paste_guard() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let tm = TmuxBackend::new(dir.path().join("t.sock"), dir.path(), None).unwrap();
        let script = r#"printf '\033[?25l\033[H────────────────────\r\n❯ \033[2mTry "tests"\033[0m\r\n────────────────────\033[2;3H'; exec sleep 15"#;
        let pane =
            tm.spawn("hidden", dir.path(), &["sh".into(), "-c".into(), script.into()]).unwrap();
        let kind = SessionKind::Claude;
        let until = Instant::now() + Duration::from_secs(5);
        let screen = loop {
            let screen = capture(&tm, &pane, kind).unwrap();
            if screen.cursor == Some((2, 1)) {
                break screen;
            }
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(20));
        };
        let raw = tm.capture_input_screen(&pane).unwrap();
        let sampled = tm.capture_editor(&pane, true).unwrap();
        tm.kill_server().unwrap();
        assert!(raw.cursor.is_none());
        assert_eq!(composer::read(&sampled), composer::Composer::Empty);
        assert!(person_hands::delivery::answer_box_empty(kind, &screen));
        assert!(Proof::begin(kind, InputClients::DetachedSince(1), &screen, None).is_ok());
    }

    #[test]
    fn placeholders_before_paste_and_after_enter_are_empty_but_home_is_not() {
        use SessionKind::{Claude, Codex};
        for (kind, hint) in [
            (Claude, "Press up to edit queued messages"),
            (Claude, "Try \"write a test for…"),
            (Claude, "Now check the change"),
            (Codex, "Write tests for @filename"),
            (Codex, "Continue planning"),
            (Codex, "Ask Codex to do anything"),
        ] {
            let mut screen = painted(kind, hint);
            screen.cursor = Some((2, 1));
            let start =
                |s: &InputScreen| Proof::begin(kind, InputClients::DetachedSince(1), s, None);
            let row = &screen.lines[1];
            let marker = row.chars().next().unwrap();
            // Even the exact same words in the user's ink are a draft.
            assert!(start(&screen).is_err());
            assert!(!faint_hint(row, &format!("{marker} \x1b[38;2;2;2;2m{hint}")));
            assert!(!faint_hint(
                row,
                &format!("{marker} \x1b[2m{}\x1b[22m{}", &hint[..2], &hint[2..])
            ));
            let styled = format!("\x1b[1m{marker}\x1b[0m \x1b[2m{hint}\x1b[0m");
            omit_hint(kind, &mut screen, &styled);
            let proof = start(&screen).unwrap();
            let mut keys = vec![];
            let mut paints = ["partial", "folded", "folded", "folded"].into_iter();
            proof
                .submit(
                    kind,
                    || Ok(paints.next().map_or_else(|| screen.clone(), |s| painted(kind, s))),
                    |_, _| Ok(()),
                    |retry| {
                        keys.push(retry);
                        Ok(())
                    },
                    |_| {},
                )
                .unwrap();
            assert_eq!(keys, [false]);
            assert_eq!(proof.post.get().unwrap().rows, [format!("{marker} folded")]);
        }
    }

    #[test]
    fn an_old_prompt_cannot_authorize_an_empty_bash_box() {
        let kind = SessionKind::Claude;
        let mut s = painted(kind, "");
        s.lines[1] = "! ".into();
        s.lines.insert(0, "❯ ".into());
        s.cursor = Some((2, 2));
        assert_eq!(composer::read(&s), composer::Composer::Empty);
        assert!(!person_hands::delivery::answer_box_empty(kind, &s));
        assert!(Proof::begin(kind, InputClients::DetachedSince(1), &s, None).is_err());
    }

    #[test]
    fn editor_ignores_surroundings_but_keeps_every_cell_and_the_relative_cursor() {
        for kind in [SessionKind::Agy, SessionKind::Claude, SessionKind::Codex] {
            let mut screen = painted(kind, "one  two\nthree");
            let post = Editor::read(kind, &screen).unwrap();
            screen.lines.insert(0, "spinner 1s".into());
            screen.lines.push("status 2s".into());
            screen.cursor.as_mut().unwrap().1 += 1;
            assert_eq!(Editor::read(kind, &screen), Some(post));
            let original = Editor::read(kind, &screen).unwrap();
            for i in 2..=3 {
                let mut edit = screen.clone();
                edit.lines[i].push(' ');
                assert_ne!(Editor::read(kind, &edit).as_ref(), Some(&original));
            }
            screen.cursor.as_mut().unwrap().0 -= 1;
            assert_ne!(Editor::read(kind, &screen), Some(original));
        }
    }

    #[test]
    fn a_draft_missing_cursor_or_unchanged_empty_box_never_takes_a_key() {
        for kind in [SessionKind::Agy, SessionKind::Claude, SessionKind::Codex] {
            let begin =
                |s: &InputScreen| Proof::begin(kind, InputClients::DetachedSince(1), s, None);
            let mut draft = painted(kind, "draft");
            assert!(begin(&draft).is_err());
            draft.cursor = Some((2, 1));
            assert!(begin(&draft).is_err());
            let mut empty = painted(kind, "");
            for cursor in [2, 3] {
                let p = begin(&empty).unwrap();
                let mut redraw = empty.clone();
                redraw.cursor.as_mut().unwrap().0 = cursor;
                assert!(p
                    .submit(
                        kind,
                        || Ok(redraw.clone()),
                        |_, _| panic!("no permit"),
                        |_| panic!("no key"),
                        |_| {}
                    )
                    .is_err());
            }
            empty.cursor = None;
            assert!(begin(&empty).is_err());
        }
    }

    #[test]
    fn only_a_private_launch_can_complete_the_boards_own_prefill() {
        let kind = SessionKind::Claude;
        let title = painted(kind, "Title ");
        let idle = InputClients::IdleSince { since: 2, activity: vec![Some(1)] };
        assert!(Proof::begin(kind, idle, &title, Some("Title ")).is_err());
        let away = InputClients::DetachedSince(2);
        assert!(Proof::begin(kind, away.clone(), &title, Some("Title ")).is_ok());
        assert!(Proof::begin(kind, away, &title, Some("Other ")).is_err());
    }

    #[test]
    fn wait_for_redraw_then_recover_once_only_while_unchanged_and_still_owed() {
        let kind = SessionKind::Claude;
        for (after, heard, count, ok) in [
            ("", false, 1, true),
            ("same", false, 2, true),
            ("same", true, 1, false),
            ("sameX", false, 1, false),
            ("moved", false, 1, false),
            ("missing", false, 1, false),
            ("stuck", false, 2, false),
        ] {
            let p = Proof::begin(kind, InputClients::DetachedSince(1), &painted(kind, ""), None)
                .unwrap();
            let mut screens = [
                "",
                "",
                "same",
                "same",
                "same",
                after,
                "same",
                if after == "stuck" { "same" } else { "" },
            ]
            .into_iter();
            let mut keys = vec![];
            let result = p.submit(
                kind,
                || {
                    let text = screens.next().unwrap();
                    let mut s = painted(
                        kind,
                        if matches!(text, "moved" | "stuck" | "missing") { "same" } else { text },
                    );
                    if text == "moved" {
                        s.cursor.as_mut().unwrap().0 -= 1;
                    } else if text == "missing" {
                        s.cursor = None;
                    }
                    Ok(s)
                },
                |_, retry| {
                    anyhow::ensure!(!retry || !heard, "already received");
                    Ok(())
                },
                |retry| {
                    keys.push(retry);
                    Ok(())
                },
                |_| {},
            );
            assert_eq!(keys, &[false, true][..count], "{after}");
            assert_eq!(result.is_ok(), ok, "{after}");
            assert!(p
                .submit(
                    kind,
                    || Ok(painted(kind, "same")),
                    |_, _| panic!("spent or revoked"),
                    |_| panic!("third key"),
                    |_| {}
                )
                .is_err());
        }
    }

    #[test]
    fn permit_wait_and_manual_retry_cannot_replace_the_post_paste_snapshot() {
        let kind = SessionKind::Agy;
        for edit_during_permit in [true, false] {
            let proof =
                Proof::begin(kind, InputClients::DetachedSince(7), &painted(kind, ""), None)
                    .unwrap();
            let mut screens = ["ours", "ours", "ourX"].into_iter();
            assert!(proof
                .submit(
                    kind,
                    || Ok(painted(kind, screens.next().unwrap())),
                    |_, _| {
                        anyhow::ensure!(edit_during_permit, "permission withheld");
                        Ok(())
                    },
                    |_| panic!("first key"),
                    |_| {}
                )
                .is_err());
            assert!(proof
                .submit(
                    kind,
                    || Ok(painted(kind, if edit_during_permit { "ours" } else { "ourX" })),
                    |_, _| Ok(()),
                    |_| panic!("manual key"),
                    |_| {}
                )
                .is_err());
        }
    }

    #[test]
    fn handover_drains_both_input_owners_and_never_reconstructs_a_paste() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let id = d.board.sessions[0].id;
        let t = Target::new(&d.board.sessions[0]);
        assert!(!t.can_retry());
        assert!(t
            .submit(&d.backend, "ours", false, |_, _| panic!("no key"), |_| panic!("no permit"))
            .is_err());
        d.hand_workers.insert(id, person_hands::delivery::HandWorker::Paste(Uuid::new_v4()));
        assert!(!d.input_drained());
        d.submissions.insert(ulid::Ulid::new());
        d.hand_workers.clear();
        assert!(!d.input_drained());
        d.submissions.clear();
        assert!(d.input_drained());
    }
}
