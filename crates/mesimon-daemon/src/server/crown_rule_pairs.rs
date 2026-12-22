//! Adjacent boundaries can arrive before the first lead has a name or a receipt.
use super::*;
use serde_json::{json, Value};
use uuid::Uuid;

struct Seat {
    d: Daemon,
    id: Uuid,
    road: Road,
    _dir: tempfile::TempDir,
    clock: u64,
}

impl Seat {
    fn new(kind: SessionKind, road: Road) -> Self {
        // Nothing here is about a write reaching the disk.
        store::UNSYNCED.with(|u| u.set(true));
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = queued_person_push_tests::daemon(dir.path());
        let s = &mut d.board.sessions[0];
        s.kind = kind;
        s.road = road;
        let id = s.id;
        let ticket = s.ticket;
        if kind == SessionKind::Agy {
            s.agy_conversation_id = Some(id.to_string());
        }
        d.board.crown = Some(ticket);
        d.board.tickets.push(queued_person_push_tests::worker_ticket(ticket, "IN PROGRESS", "a"));
        let mut seat = Self { d, id, road, _dir: dir, clock: 1000 };
        seat.check(true, "initial");
        seat
    }

    fn hook(&mut self, event: &str, payload: Value) {
        self.d.on_hook(HookFrame {
            session: self.id.to_string(),
            event: event.into(),
            road: self.road,
            reason: None,
            pane: None,
            payload,
        });
    }

    fn claude(&mut self, source: Option<&str>, key: Option<Uuid>) {
        let mut payload = match (self.road, key) {
            (Road::Hooks, Some(id)) => {
                json!({"transcript_path": self.d.paths.repo_root.join(format!("{id}.jsonl"))})
            }
            (Road::Mod, Some(id)) => json!({"session_id":id}),
            (_, None) => json!({}),
        };
        if let Some(source) = source {
            payload["source"] = json!(source);
            self.hook("SessionStart", payload);
        } else {
            self.hook("UserPromptSubmit", payload);
        }
    }

    fn check(&mut self, due: bool, case: &str) {
        for expected in [due, false] {
            let (reply, delivery) =
                self.d.with_crown_rules(self.id, Response::NoteWritten { note: None }, None);
            let Response::CrownRules { rules, .. } = reply else { panic!("{case}") };
            assert_eq!(delivery.is_some(), expected, "{case}");
            if let Some(delivery) = delivery {
                assert_eq!(rules, self.d.crown_docs.crown_view(), "{case}");
                // The offline boundary in the first transition is at 2 s.
                self.d.crown_rules.acked(delivery, self.clock);
                self.clock += 2000;
            } else {
                assert_eq!(rules, mcp::CROWN_RULES_AT, "{case}");
            }
        }
    }
}

#[test]
fn named_clear_cannot_inherit_an_unnamed_clears_written_receipt() {
    for road in [Road::Mod, Road::Hooks] {
        let mut seat = Seat::new(SessionKind::Claude, road);
        seat.claude(Some("clear"), None);
        seat.check(true, "unnamed C2");
        seat.claude(Some("clear"), Some(Uuid::new_v4()));
        seat.check(true, "named C3");
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edge {
    Clear,
    Fork,
    ResumeSwitch,
    ResumeBack,
    Compact,
    Wake,
    Restart,
}
use Edge::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Name {
    Named,
    Unnamed,
    Missed,
}
use Name::*;

impl Seat {
    fn restart(&mut self) {
        let ledger = self.d.ledger();
        self.d.crown_rules = Default::default();
        self.d.restore_crown(ledger);
    }

    fn title(&mut self, key: Uuid) {
        self.hook(
            crate::agents::agy::TITLE,
            json!({"conversation_id":key,"agent_state":"working"}),
        );
    }

    fn transition(&mut self, edge: Edge, name: Name, target: Uuid) {
        let agy = self.d.board.sessions[0].kind == SessionKind::Agy;
        if edge == Restart {
            self.restart();
            if name != Missed {
                if agy {
                    self.title(target);
                } else {
                    self.claude(None, (name == Named).then_some(target));
                }
            }
            return;
        }
        if edge == Wake {
            // WakeSession already selected a fresh lead before Startup.
            let s = &mut self.d.board.sessions[0];
            s.agy_conversation_id = None;
            s.claude_session_id = (!agy).then_some(target);
            s.transcript_path = None;
            self.d.crown_rules.fresh(self.id);
        }
        if agy {
            // agy exposes one switch event for all lead changes. A blank
            // title cannot switch a known lead. A fresh wake can be told
            // before the title arrives, so leave it unnamed until the call.
            match name {
                Missed => {
                    self.d.board.sessions[0].agy_conversation_id = Some(target.to_string());
                    self.restart();
                }
                Unnamed => {
                    self.hook(crate::agents::agy::TITLE, json!({"conversation_id":""}));
                    if edge != Wake {
                        self.title(target);
                    }
                }
                Named => self.title(target),
            }
            return;
        }
        let source = match edge {
            Clear => "clear",
            Fork => "fork",
            ResumeSwitch | ResumeBack => "resume",
            Wake => "startup",
            Compact => "compact",
            Restart => unreachable!(),
        };
        if name == Missed {
            if edge == Compact {
                let path = self.d.paths.repo_root.join(format!("{target}.jsonl"));
                self.d.board.sessions[0].transcript_path = Some(path.display().to_string());
                let row = json!({"type":"system","subtype":"compact_boundary",
                    "timestamp":"1970-01-01T00:00:02.000Z"});
                std::fs::write(path, format!("{row}\n")).unwrap();
            }
            self.restart();
            self.claude(None, Some(target));
        } else {
            if edge == Compact {
                self.hook("PreCompact", json!({"trigger":"manual"}));
            }
            self.claude(Some(source), (name == Named).then_some(target));
        }
    }
}

fn pairs(kind: SessionKind, road: Road, edges: &[Edge], first: Edge) {
    for &second in edges {
        for name in [Named, Unnamed, Missed] {
            for between in [false, true] {
                let case =
                    format!("{kind:?} {road:?} {first:?} {name:?} -> {second:?}, call={between}");
                let mut seat = Seat::new(kind, road);
                let original = seat.id;
                let other = Uuid::new_v4();
                if first == ResumeBack {
                    // D24 still names the original seat when the lead
                    // was only observed by a prompt after a missed start.
                    if kind == SessionKind::Claude {
                        seat.claude(None, Some(other));
                    } else {
                        seat.title(other);
                    }
                    seat.check(true, &case);
                }
                let lead = match first {
                    ResumeBack | Compact | Restart => original,
                    _ => other,
                };
                seat.transition(first, name, lead);
                let due = first != Restart;
                // Inspect the obligation without reserving or writing a
                // reply when the next transition beats the first call.
                assert_eq!(seat.d.crown_rules.kept("test").contains_key(&original), !due, "{case}");
                if between {
                    seat.check(due, &case);
                }
                if kind == SessionKind::Agy && first == Wake && name == Unnamed {
                    seat.title(lead);
                    assert_eq!(
                        seat.d.crown_rules.kept("test").contains_key(&original),
                        between,
                        "{case}"
                    );
                }
                let target = match second {
                    ResumeBack if lead != original => original,
                    ResumeBack => other,
                    Compact | Restart => lead,
                    _ => Uuid::new_v4(),
                };
                if second == Restart {
                    // No new hook between the restart and the call.
                    seat.restart();
                } else {
                    seat.transition(second, Named, target);
                }
                seat.check(second != Restart || (!between && due), &case);
            }
        }
    }
}

/// One test for each first transition, over every second one. The match has no
/// wildcard: a new `Edge` joins the list here or the ones its harness lacks.
macro_rules! pairs_of {
    ($all:ident: $kind:ident $road:ident [$($test:ident => $edge:ident),+] lacks [$($none:ident),*]) => {
        mod $all {
            use super::*;

            const EDGES: &[Edge] = &[$(Edge::$edge),+];
            const _: fn(Edge) = |edge| match edge {
                $(Edge::$edge => (),)+
                $(Edge::$none => (),)*
            };

            $(#[test]
            fn $test() {
                pairs(SessionKind::$kind, Road::$road, EDGES, Edge::$edge);
            })+
        }
    };
}

pairs_of!(claude_hook_pairs: Claude Hooks [
    clear => Clear, fork => Fork, resume_switch => ResumeSwitch, resume_back => ResumeBack,
    compact => Compact, wake => Wake, restart => Restart
] lacks []);

pairs_of!(claude_mod_pairs: Claude Mod [
    clear => Clear, fork => Fork, resume_switch => ResumeSwitch, resume_back => ResumeBack,
    compact => Compact, wake => Wake, restart => Restart
] lacks []);

// AgyTitle identifies the lead, with no distinct clear/fork or compaction signal.
pairs_of!(agy_lead_pairs: Agy Hooks [
    resume_switch => ResumeSwitch, resume_back => ResumeBack, wake => Wake, restart => Restart
] lacks [Clear, Fork, Compact]);

#[test]
fn an_unnamed_receipt_cannot_follow_a_changed_seat_checkpoint() {
    for road in [Road::Hooks, Road::Mod] {
        let mut seat = Seat::new(SessionKind::Claude, road);
        seat.claude(Some("fork"), None);
        seat.check(true, "unnamed fork");
        seat.restart();
        seat.check(false, "same seat");
        seat.d.board.sessions[0].claude_session_id = Some(Uuid::new_v4());
        seat.restart();
        seat.check(true, "advanced seat, no matching observed UUID");
    }
}

#[test]
fn a_missed_resume_back_cannot_name_an_unnamed_fork() {
    for road in [Road::Hooks, Road::Mod] {
        let mut seat = Seat::new(SessionKind::Claude, road);
        seat.claude(Some("fork"), None);
        seat.check(true, "unnamed fork");
        seat.restart();
        seat.claude(None, Some(seat.id));
        seat.check(true, "back to the seat's UUID");
    }
}

#[test]
fn a_first_name_after_downtime_cannot_prove_an_unnamed_receipt() {
    for (kind, road) in [
        (SessionKind::Claude, Road::Mod),
        (SessionKind::Claude, Road::Hooks),
        (SessionKind::Agy, Road::Hooks),
        (SessionKind::Codex, Road::Hooks),
    ] {
        let mut seat = Seat::new(kind, road);
        if kind == SessionKind::Claude {
            seat.claude(Some("clear"), None);
            seat.check(true, "unnamed clear");
        } else if kind == SessionKind::Agy {
            seat.transition(Wake, Unnamed, Uuid::new_v4());
            seat.check(true, "unnamed wake");
        }
        seat.restart();
        seat.check(false, "no evidence of a change yet");
        let next = Uuid::new_v4();
        match kind {
            SessionKind::Claude => seat.claude(None, Some(next)),
            SessionKind::Agy => seat.title(next),
            SessionKind::Codex => {
                seat.d.crown_rules.codex_context(seat.id, Some(next.to_string()), 0, None, false)
            }
            SessionKind::Bash => unreachable!(),
        }
        seat.check(true, "a switch while down could have been missed");
        seat.restart();
        seat.check(false, "the named receipt survives");
    }
}

#[test]
fn late_wake_startup_keeps_its_receipt_but_a_new_start_retires_a_pending_copy() {
    for road in [Road::Hooks, Road::Mod] {
        let mut seat = Seat::new(SessionKind::Claude, road);
        let wake = Uuid::new_v4();
        seat.transition(Wake, Unnamed, wake);
        seat.check(true, "fresh wake");
        seat.claude(Some("startup"), Some(wake));
        seat.check(false, "late Startup confirms the wake");
        seat.claude(Some("clear"), None);
        let (_, pending) =
            seat.d.with_crown_rules(seat.id, Response::NoteWritten { note: None }, None);
        seat.claude(Some("fork"), Some(Uuid::new_v4()));
        seat.d.crown_rules.acked(pending.unwrap(), now_ms());
        seat.check(true, "the preceding clear's write landed late");
    }
}
