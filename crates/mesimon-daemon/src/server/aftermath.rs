//! What becomes of words once their owed entry is over (T-2077).
//!
//! An owed entry lives to its ack or its ten seconds, and the mod's report on
//! a `submit` can come after either: 10 to 15 ms after the prompt hook that
//! acked it, on every healthy submit, or an hour later, when the running turn
//! Claude Code held the words behind has ended. Such a report found no entry
//! and read as no one's, so a late refusal lost the words without a word on
//! the card, and a resend that went in late left its card on `prompt not
//! sent`. The record kept here is that report's owner, and the snapshot's
//! word for the two states that are neither delivered nor refused.

use super::*;

/// Records kept per seat: reports still out, oldest dropped first.
const KEPT: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum After {
    /// A prompt hook acked them; the mod's own report is still out.
    Acked,
    /// The mod took them and Claude Code holds them behind the running turn.
    InTurn,
    /// Sent, with nothing to say whether Claude Code took them.
    Unconfirmed,
}

impl After {
    /// `Pending::delivery`'s word; an acked delivery owes no row.
    fn row(self) -> Option<&'static str> {
        match self {
            After::Acked => None,
            After::InTurn => Some(mesimon_core::command::DELIVERY_IN_TURN),
            After::Unconfirmed => Some(mesimon_core::command::DELIVERY_UNCONFIRMED),
        }
    }
}

pub(super) struct Aftermath {
    owed: Owed,
    pane: String,
    pub(super) after: After,
    /// The card's `prompt not sent` these words were the resend of: it comes
    /// off while Claude Code holds them, and goes back if they are refused.
    offer: Option<mesimon_core::board::Unsent>,
}

impl Daemon {
    /// `owed` left the ledger and its outcome may still be told. The crown's
    /// wake keeps a record of its own (`crownwake`).
    pub(super) fn outlive(&mut self, id: uuid::Uuid, owed: Owed, after: After) {
        if owed.ack.is_crown_wake() {
            return;
        }
        let Some(pane) = self.pane_of(id) else { return };
        let offer = (after == After::InTurn)
            .then(|| self.board.sessions.iter_mut().find(|s| s.id == id))
            .flatten()
            .and_then(|rec| rec.unsent.take_if(|u| owed.resends(u)));
        let kept = self.aftermath.entry(id).or_default();
        if kept.len() == KEPT {
            kept.remove(0);
        }
        kept.push(Aftermath { owed, pane, after, offer });
    }

    /// The record the mod's report on `frame` is for, taken: by seat, frame
    /// and the pane the words went to, live now.
    pub(super) fn take_aftermath(&mut self, id: uuid::Uuid, frame: &str) -> Option<Aftermath> {
        let pane = self.pane_of(id)?;
        let kept = self.aftermath.get_mut(&id)?;
        let i =
            kept.iter().position(|a| a.owed.frame.as_deref() == Some(frame) && a.pane == pane)?;
        Some(kept.remove(i))
    }

    /// The mod's `entered` for a delivery past its entry.
    pub(super) fn aftermath_entered(&mut self, a: Aftermath) {
        if a.after != After::Acked {
            self.feed.board(a.owed.ack.by, a.owed.ack.word, Some(a.owed.ticket));
            self.persist_and_notify();
        }
    }

    /// The mod's refusal of a delivery past its entry: Claude Code never ran
    /// the words, so they go where an in-time refusal puts them. A crown
    /// ask's are its own record's (`crownask`).
    pub(super) fn aftermath_refused(&mut self, id: uuid::Uuid, a: Aftermath, outcome: &str) {
        let Aftermath { owed, offer, .. } = a;
        if owed.ask.is_some() {
            return;
        }
        self.feed.board_outcome("daemon", "prompt_submit_refused", Some(owed.ticket), outcome);
        if !owed.phone_grants.is_empty()
            && !self.control_phone_words_stand(id, &owed.phone_grants, false)
        {
            return;
        }
        let kept = self.mark_unsent(id, owed.unsent_source(), owed.sent, "refused late");
        if let (Some(rec), Some(offer)) = (kept, offer) {
            rec.unsent = Some(offer);
        }
        if owed.notice {
            self.notice_told(owed.receipt_id, false);
        }
    }

    /// A prompt reached this seat's agent: whatever stood unconfirmed in its
    /// box went with it, and words the hook names are told delivered.
    pub(super) fn aftermath_prompted(&mut self, id: uuid::Uuid, words: Option<&str>) -> bool {
        let Some(kept) = self.aftermath.get_mut(&id) else { return false };
        let gone: Vec<Aftermath> = kept.extract_if(.., |a| a.after == After::Unconfirmed).collect();
        for a in &gone {
            let sent = a.owed.sent.as_ref().map(|p| p.text.as_str());
            if sent.is_some_and(|t| words == Some(t) || words.and_then(pasted_content) == Some(t)) {
                self.feed.board(a.owed.ack.by, a.owed.ack.word, Some(a.owed.ticket));
            }
        }
        !gone.is_empty()
    }

    /// Records whose pane is gone say nothing more.
    pub(super) fn sweep_aftermath(&mut self) -> bool {
        let board = &self.board;
        let mut changed = false;
        self.aftermath.retain(|id, kept| {
            let pane = board
                .session(*id)
                .filter(|s| s.state.has_pane())
                .and_then(|s| s.pane_key.as_deref());
            kept.retain(|a| {
                let stays = pane == Some(a.pane.as_str());
                changed |= !stays && a.after.row().is_some();
                stays
            });
            !kept.is_empty()
        });
        changed
    }

    /// The rows the card and the ticket page say of them.
    pub(super) fn aftermath_rows(&self) -> impl Iterator<Item = Pending> + '_ {
        self.aftermath.values().flatten().filter_map(|a| {
            Some(Pending {
                in_flight: true,
                helper: a.owed.seat.helper,
                delivery: Some(a.after.row()?.into()),
                ..pending_row(a.owed.ticket, PendingAction::Ask)
            })
        })
    }

    /// A fill whose key went in and whose prompt hook never came: a box read
    /// empty after the key is Claude Code's take of the words the mod put
    /// there. The native road (T-657) builds its prompt frame from
    /// `turn.start`, and words read inside a running turn start none; the
    /// event that would say so, `prompt.submit`, is on the mod's never-list.
    /// There the box is read as soon as it has drawn again: the turn the
    /// words joined can end in two seconds, and an ack after its end leaves
    /// a crown's ask riding no turn, its crown never woken. On the other
    /// roads it is read at the window's end alone, never ahead of a hook
    /// that is only slow.
    pub(super) fn fill_left_box(&mut self, id: uuid::Uuid) -> bool {
        use crate::agents::claude::composer::Composer;
        let Some(o) = self.owed.get(&id) else { return false };
        let (Some(at), Some(text)) = (o.keyed_at, o.sent.as_ref().map(|p| p.text.clone())) else {
            return false;
        };
        let (seat, person, delivery) = (o.seat, !o.ack.board_authored, o.receipt_id);
        let Some(rec) = self.board.session(id) else { return false };
        let (kind, sid16) = (rec.kind, rec.sid16());
        let empty = self
            .screen_since(&sid16, at + SHELL_RENDER_MS)
            .is_some_and(|screen| crate::agents::read_box(kind, screen) == Composer::Empty);
        if !empty {
            return false;
        }
        self.settle_prompt(id, Some(&text), !person);
        if self.owed.contains_key(&id) {
            return false;
        }
        if person {
            self.person_prompted(seat);
            // Too late for a tool step, they begin the next turn, whose
            // frame is no second prompt. The board's own left a receipt at
            // the key.
            self.remember_board_prompt(
                id,
                delivery,
                Some(mesimon_core::text::fnv1a(text.bytes())),
                None,
            );
        }
        self.journal.line(&format!("session {id}: no prompt hook; its box took the words"));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::queued_person_push_tests::{daemon, prompt_frame, worker_ticket};
    use super::*;

    const PANE: &str = "123:%1";
    const WORDS: &str = "mesimon-probe-2077 also say mango";

    /// A worker on the mod's native road, mid-turn, with nothing queued.
    fn working(dir: &std::path::Path) -> (Daemon, uuid::Uuid) {
        let (mut d, _, _rx) = daemon(dir);
        d.queued.clear();
        let seat = &mut d.board.sessions[0];
        let (id, ticket) = (seat.id, seat.ticket);
        seat.road = Road::Mod;
        seat.native = true;
        seat.pane_key = Some(PANE.into());
        seat.set_state(SessionState::Running);
        d.machines.insert(id, Machine::new(SessionState::Running, now_ms()));
        d.board.tickets.push(worker_ticket(ticket, "IN PROGRESS", "a"));
        (d, id)
    }

    fn words() -> Parked {
        Parked { text: WORDS.into(), brief: false, title: false }
    }

    fn read(d: &Daemon, file: &str) -> String {
        std::fs::read_to_string(d.paths.state_dir.join(file)).unwrap_or_default()
    }

    fn fed(d: &mut Daemon, word: &str) -> usize {
        d.feed.flush().unwrap();
        read(d, "activity.jsonl").matches(&format!("\"cmd\":\"{word}\"")).count()
    }

    fn rows(d: &Daemon) -> Vec<String> {
        d.pending_items().into_iter().filter_map(|p| p.delivery).collect()
    }

    fn report(d: &mut Daemon, id: uuid::Uuid, frame: &str, payload: serde_json::Value) {
        d.on_mod_hook(HookFrame {
            session: id.to_string(),
            event: mesimon_core::road::MOD_SUBMIT.into(),
            reason: Some(frame.into()),
            pane: Some(PANE.into()),
            road: Road::Mod,
            payload,
        });
    }

    /// A fill the mod reported and the board pressed Enter over.
    fn filled(d: &mut Daemon, id: uuid::Uuid) {
        let ticket = d.board.sessions[0].ticket;
        assert!(d.mod_fill(id, ticket, words(), Ack::PROMPT, FillKey::Enter));
        let frame = d.owed[&id].frame.clone().unwrap();
        d.mod_unqueue(id, &frame);
        let o = d.owed.get_mut(&id).unwrap();
        (o.taken, o.filled, o.keyed_at) = (true, true, Some(now_ms()));
    }

    /// The mod has the `submit`; its report is still out.
    fn submitted(d: &mut Daemon, id: uuid::Uuid) -> String {
        let ticket = d.board.sessions[0].ticket;
        assert!(d.mod_submit(id, ticket, words(), Ack::PROMPT));
        let frame = d.owed[&id].frame.clone().unwrap();
        d.mod_unqueue(id, &frame);
        d.mod_taken(id, &frame);
        frame
    }

    /// The box as Claude Code 2.1.358 draws it, sampled after the key.
    fn draws(d: &mut Daemon, row: &str, cursor: usize) {
        let rule = "─".repeat(60);
        let screen = mesimon_backend_tmux::InputScreen {
            lines: vec![rule.clone(), row.into(), rule, "  esc to interrupt".into()],
            cursor: Some((cursor as _, 1)),
        };
        d.screens.insert(d.board.sessions[0].sid16(), (now_ms() + 5_000, screen));
    }

    fn window_ends(d: &mut Daemon) {
        d.settle_owed(now_ms() + INFLIGHT_MS + 1);
    }

    #[test]
    fn words_typed_over_a_turn_are_acked_by_their_own_enter() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, id) = working(dir.path());
        filled(&mut d, id);
        d.on_mod_hook(prompt_frame(id, Road::Mod, WORDS));
        window_ends(&mut d);
        assert_eq!((fed(&mut d, "prompt_submitted"), fed(&mut d, "submit_unacked")), (1, 0));
        assert!(rows(&d).is_empty());
    }

    /// The hooks road, and a mod beside the whole hook set (T-650), where the
    /// words go by the mod's fill and the hook set says the prompt: its hook
    /// is the ack there as well, and a late one still clears the row.
    #[test]
    fn the_hook_set_s_prompt_acks_a_paste_and_a_fill_beside_it() {
        for mixed in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, id) = working(dir.path());
            let seat = &mut d.board.sessions[0];
            seat.native = false;
            seat.road = if mixed { Road::Mod } else { Road::Hooks };
            seat.argv = vec!["claude".into(), "--settings".into(), "hooks.json".into()];
            assert!(!seat.frames_by_mod());
            let ticket = seat.ticket;
            let send = |d: &mut Daemon| {
                if mixed {
                    filled(d, id);
                } else {
                    d.paste_entered(id, ticket, WORDS, Ack::PROMPT, None, true);
                }
            };
            send(&mut d);
            d.on_hook(prompt_frame(id, Road::Hooks, WORDS));
            assert_eq!(fed(&mut d, "prompt_submitted"), 1, "mixed: {mixed}");
            window_ends(&mut d);
            assert!(rows(&d).is_empty(), "mixed: {mixed}");

            send(&mut d);
            window_ends(&mut d);
            assert_eq!(rows(&d), ["unconfirmed"], "mixed: {mixed}");
            let word = if mixed { "submit_unacked" } else { "paste_unacked" };
            assert_eq!(fed(&mut d, word), 1);
            d.on_hook(prompt_frame(id, Road::Hooks, WORDS));
            assert!(rows(&d).is_empty(), "mixed: {mixed}");
            // A paste's entry keeps no words to know them again by.
            assert_eq!(fed(&mut d, "prompt_submitted"), 1 + usize::from(mixed));
        }
    }

    #[test]
    fn a_box_the_words_left_is_their_receipt_and_one_that_holds_them_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, id) = working(dir.path());
        filled(&mut d, id);
        draws(&mut d, "❯ Press up to edit queued messages", 2);
        window_ends(&mut d);
        assert_eq!((fed(&mut d, "prompt_submitted"), fed(&mut d, "submit_unacked")), (1, 0));
        assert!(rows(&d).is_empty());

        let dir = tempfile::tempdir().unwrap();
        let (mut d, id) = working(dir.path());
        filled(&mut d, id);
        draws(&mut d, &format!("❯ {WORDS}"), 2 + WORDS.len());
        window_ends(&mut d);
        assert_eq!((fed(&mut d, "prompt_submitted"), fed(&mut d, "submit_unacked")), (0, 1));
        assert_eq!(rows(&d), ["unconfirmed"]);
        // Its hook at last: the row goes, the delivery is told.
        d.on_mod_hook(prompt_frame(id, Road::Mod, WORDS));
        assert_eq!(fed(&mut d, "prompt_submitted"), 1);
        assert!(rows(&d).is_empty());
    }

    /// The native road says nothing of words a running turn read, and that
    /// turn can end before the window does: the box is their ack at once. On
    /// the classic road a hook is due, and the box waits for it.
    #[test]
    fn a_native_seat_s_box_is_read_before_the_turn_can_end() {
        for native in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, id) = working(dir.path());
            d.board.sessions[0].native = native;
            filled(&mut d, id);
            d.settle_owed(now_ms());
            assert_eq!(fed(&mut d, "prompt_submitted"), 0, "no screen since the key");
            draws(&mut d, "❯ Press up to edit queued messages", 2);
            d.settle_owed(now_ms());
            assert_eq!(fed(&mut d, "prompt_submitted"), usize::from(native));
            // The words' own turn, where no step was left to read them.
            d.on_mod_hook(prompt_frame(id, Road::Mod, WORDS));
            assert_eq!(fed(&mut d, "prompt_submitted"), 1, "told once");
            assert_eq!(d.prompts_heard.contains_key(&id), !native, "and heard once");
        }
    }

    #[test]
    fn a_submit_s_report_after_its_prompt_hook_has_its_owner() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, id) = working(dir.path());
        let frame = submitted(&mut d, id);
        d.on_mod_hook(prompt_frame(id, Road::Mod, WORDS));
        let entered = serde_json::json!({ "outcome": "entered" });
        report(&mut d, id, &frame, entered.clone());
        assert!(!read(&d, "daemon.log").contains("no owner"));
        assert_eq!(fed(&mut d, "prompt_submitted"), 1, "told once");
        // A second report of the same frame is no one's still.
        report(&mut d, id, &frame, entered);
        assert_eq!(read(&d, "daemon.log").matches("entered, no owner").count(), 1);
    }

    #[test]
    fn a_submit_held_behind_a_turn_is_queued_until_the_mod_says_what_became_of_it() {
        for outcome in ["entered", "dropped"] {
            let dir = tempfile::tempdir().unwrap();
            let (mut d, id) = working(dir.path());
            // The resend of words the card calls unsent.
            d.board.sessions[0].unsent =
                Some(mesimon_core::board::Unsent { text: WORDS.into(), ..Default::default() });
            let frame = submitted(&mut d, id);
            d.owed.get_mut(&id).unwrap().resend_words = Some(WORDS.into());
            window_ends(&mut d);
            assert_eq!((fed(&mut d, "submit_queued"), fed(&mut d, "submit_unacked")), (1, 0));
            assert_eq!(rows(&d), ["in_turn"]);
            assert!(d.board.sessions[0].unsent.is_none(), "Claude Code has them");
            report(
                &mut d,
                id,
                &frame,
                serde_json::json!({ "outcome": outcome, "reason": "a hook blocked it" }),
            );
            assert!(rows(&d).is_empty(), "{outcome}");
            assert!(!read(&d, "daemon.log").contains("no owner"));
            let unsent = d.board.sessions[0].unsent.as_ref().map(|u| u.text.clone());
            if outcome == "entered" {
                assert_eq!((unsent.as_deref(), fed(&mut d, "prompt_submitted")), (None, 1));
            } else {
                assert_eq!((unsent.as_deref(), fed(&mut d, "prompt_submitted")), (Some(WORDS), 0));
                assert_eq!(
                    (fed(&mut d, "prompt_submit_refused"), fed(&mut d, "prompt_unsent")),
                    (1, 1)
                );
            }
        }
    }

    /// Taken by the mod of an agent at rest, a submit has no turn to wait
    /// behind: ten seconds without a prompt is no receipt.
    #[test]
    fn a_submit_an_idle_agent_never_ran_is_unconfirmed() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, id) = working(dir.path());
        let idle = SessionState::Idle { stop_reason: StopReason::EndTurn };
        d.board.sessions[0].set_state(idle.clone());
        d.machines.insert(id, Machine::new(idle, now_ms()));
        submitted(&mut d, id);
        window_ends(&mut d);
        assert_eq!((fed(&mut d, "submit_queued"), fed(&mut d, "submit_unacked")), (0, 1));
        assert_eq!(rows(&d), ["unconfirmed"]);
        // Its pane replaced, there is nothing left to confirm.
        d.board.sessions[0].pane_key = Some("123:%2".into());
        d.settle_owed(now_ms());
        assert!(rows(&d).is_empty());
    }

    #[test]
    fn every_card_that_says_not_sent_has_its_lines() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, id) = working(dir.path());
        let ticket = d.board.sessions[0].ticket;
        assert!(d.mod_submit(id, ticket, words(), Ack::PROMPT));
        assert!(d.hand_over_owed(), "the daemon stops before the mod's take");
        assert!(d.board.sessions[0].unsent.is_some());
        assert_eq!(fed(&mut d, "prompt_unsent"), 1);
        assert!(read(&d, "daemon.log")
            .contains(&format!("session {id}: prompt not sent, kept on its card")));
    }
}
