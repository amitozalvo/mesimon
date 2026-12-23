//! What a helper may do through the board's tools, whose notes are whose, and
//! which readers leave a helper's notes and pull requests out (T-2033).

use super::*;

/// The bed's primary agent.
const SEAT: uuid::Uuid = uuid::Uuid::from_u128(974);

fn ok(answer: Response) -> Response {
    assert!(!matches!(answer, Response::Err { .. }), "{answer:?}");
    answer
}

fn write(b: &mut Bed, by: uuid::Uuid, note: Option<ulid::Ulid>, text: &str) -> Response {
    b.d.handle_agent(by, Command::AgentWriteNote { note, text: text.into(), key: None })
}

fn written(answer: Response) -> ulid::Ulid {
    match answer {
        Response::NoteWritten { note: Some(id) } => id,
        other => panic!("{other:?}"),
    }
}

/// The person's description, the primary's note and Review's, in that order.
fn notes(b: &mut Bed) -> [ulid::Ulid; 3] {
    let brief =
        written(b.d.write_note(b.worker, None, "The brief".into(), None, &Principal::Local));
    let mine = written(write(b, SEAT, None, "# Plan\nprimary's"));
    let theirs = written(write(b, REVIEW, None, "# Review\nhelper's"));
    [brief, mine, theirs]
}

fn helped(name: &str) -> Bed {
    let mut b = helper_bed(name);
    seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    seat_helper(&mut b, AUDIT, "Audit", SessionState::Running);
    b
}

fn view(b: &mut Bed, id: uuid::Uuid) -> serde_json::Value {
    let answer = ok(b.d.handle_agent(id, Command::AgentGetTicket { full: true }));
    serde_json::to_value(answer).unwrap()
}

fn raise(b: &mut Bed, id: uuid::Uuid) -> Response {
    b.d.handle_agent(id, Command::AgentRaiseHand { reason: "which key?".into() })
}

/// The allowlist is the daemon's: every other tool is refused by name on a
/// full column, and on the crown's own ticket a helper wears no crown.
#[test]
fn a_helper_is_served_its_own_tools_alone() {
    for on_crown in [false, true] {
        let mut b = helped(if on_crown { "allow-crown" } else { "allow" });
        if on_crown {
            b.d.board.crown = Some(b.worker);
        }
        for refused in [
            Command::AgentMoveTicket {
                to_column: "DONE".into(),
                idempotency_key: None,
                before: None,
                seen: None,
                key: None,
            },
            Command::AgentRenameTicket { key: "T-2".into(), title: "New".into(), seen: None },
            Command::AgentSampleTicket { key: "T-3".into() },
        ] {
            let words = message(b.d.handle_agent(REVIEW, refused));
            assert!(words.starts_with("not available to a helper: its tools are "), "{words}");
            assert!(words.contains("get_ticket") && words.contains("raise_hand"), "{words}");
        }
        assert_eq!(b.d.board.ticket(b.worker).unwrap().column, "TODO");
        assert!(!b.d.session_is_crown(REVIEW));
        assert_eq!(b.d.session_is_crown(SEAT), on_crown);

        ok(b.d.handle_agent(REVIEW, Command::AgentListBoard));
        ok(view_of(&mut b));
        let note = written(write(&mut b, REVIEW, None, "found one"));
        ok(b.d.handle_agent(REVIEW, Command::AgentReadNote { note, key: None }));
        ok(raise(&mut b, REVIEW));
        // Another ticket's notes are the crown's to write, and no helper's.
        let other =
            Command::AgentWriteNote { note: None, text: "x".into(), key: Some("T-3".into()) };
        assert!(message(b.d.handle_agent(REVIEW, other)).contains("its own ticket alone"));
    }
}

fn view_of(b: &mut Bed) -> Response {
    b.d.handle_agent(REVIEW, Command::AgentGetTicket { full: false })
}

/// A `read` column keeps a helper's notes and hands; `off` takes everything.
#[test]
fn a_read_column_keeps_a_helpers_tools_and_off_takes_them() {
    let mut b = helped("tiers");
    let tools = |b: &mut Bed, tools| {
        b.d.board.column_mut("TODO").unwrap().settings.agent_tools = tools;
    };
    tools(&mut b, AgentTools::Read);
    assert!(message(write(&mut b, SEAT, None, "mine")).contains("`read`"));
    let note = written(write(&mut b, REVIEW, None, "found one"));
    ok(write(&mut b, REVIEW, Some(note), "found two"));
    ok(raise(&mut b, REVIEW));

    tools(&mut b, AgentTools::Off);
    assert!(message(write(&mut b, REVIEW, None, "more")).contains("`off`"));
    assert!(message(raise(&mut b, REVIEW)).contains("`off`"));
}

/// `under_crown` is read off the caller's own starter, whoever started the
/// primary, and with no primary at all.
#[test]
fn under_crown_is_the_helpers_own() {
    let mut b = helped("under");
    let under = |b: &mut Bed, id| !view(b, id)["ticket"]["under_crown"].is_null();
    let started = |b: &mut Bed, id, by| {
        b.d.board.sessions.iter_mut().find(|s| s.id == id).unwrap().started_by = by;
    };
    let crown = Some(b.crown);
    // The person's primary, the crown's helper Review, the person's Audit.
    started(&mut b, SEAT, None);
    started(&mut b, AUDIT, None);
    started(&mut b, REVIEW, crown);
    assert!(under(&mut b, REVIEW));
    assert!(!under(&mut b, AUDIT) && !under(&mut b, SEAT));
    let words = view(&mut b, REVIEW)["ticket"]["under_crown"].to_string();
    assert!(words.contains("started this helper") && !words.contains("rebase"), "{words}");
    // The crown's primary leaves the person's helper the person's.
    started(&mut b, SEAT, crown);
    assert!(under(&mut b, SEAT) && !under(&mut b, AUDIT));
    // No primary.
    let seat = SEAT;
    b.d.board.sessions.retain(|s| s.id != seat);
    assert!(under(&mut b, REVIEW) && !under(&mut b, AUDIT));
}

/// Who may change which note: a helper its own, a primary every one but a
/// helper's, the person and the crown all of them, with the creator kept.
#[test]
fn a_note_is_its_creators_and_the_board_remembers_who() {
    let mut b = helped("notes");
    let [brief, mine, theirs] = notes(&mut b);
    let audits = written(write(&mut b, AUDIT, None, "# Audit"));
    let body = |b: &Bed, id| store::read_note(&b.d.paths, "T-2", id).unwrap();

    for id in [brief, mine, audits] {
        for text in ["taken", ""] {
            let words = message(write(&mut b, REVIEW, Some(id), text));
            assert!(words.contains("not this helper's"), "{words}");
        }
    }
    let rev = mesimon_core::board::note_revision(
        b.d.board.ticket(b.worker).unwrap().note(theirs).unwrap().rev,
        &body(&b, theirs),
    );
    let edit = |rev: &str| Command::AgentEditNote {
        note: theirs,
        rev: rev.into(),
        old_text: "helper's".into(),
        new_text: "edited".into(),
        key: None,
    };
    for by in [SEAT, AUDIT] {
        message(b.d.handle_agent(by, edit(&rev)));
        for text in ["taken", ""] {
            message(write(&mut b, by, Some(theirs), text));
        }
    }
    let words = message(write(&mut b, SEAT, Some(theirs), "taken"));
    assert!(words.contains("the helper Review's"), "{words}");
    assert_eq!(body(&b, theirs).trim(), "# Review\nhelper's");
    ok(b.d.handle_agent(REVIEW, edit(&rev)));
    assert_eq!(body(&b, theirs).trim(), "# Review\nedited");

    let stamp = |b: &Bed| {
        let meta = b.d.board.ticket(b.worker).unwrap().note(theirs).unwrap().clone();
        (meta.helper, meta.created_by, meta.edited_by)
    };
    let creator = format!("agent:{REVIEW}");
    assert_eq!(stamp(&b).0.as_deref(), Some("Review"));
    ok(b.d.write_note(b.worker, Some(theirs), "# Review\nperson".into(), None, &Principal::Local));
    assert_eq!((stamp(&b).0.as_deref(), stamp(&b).1), (Some("Review"), creator.clone()));
    assert_ne!(stamp(&b).2, creator);
    // The crown changes it too, from its own ticket or this one's seat.
    b.d.board.crown = Some(b.worker);
    ok(write(&mut b, SEAT, Some(theirs), "# Review\ncrown"));
    b.d.board.crown = Some(b.crown);
    assert_eq!((stamp(&b).0.as_deref(), stamp(&b).1), (Some("Review"), creator));

    // After a restart the ownership is the file's.
    b.d.board.tickets = store::load(&b.d.paths).unwrap().board.tickets;
    assert_eq!(stamp(&b).0.as_deref(), Some("Review"));
    message(write(&mut b, SEAT, Some(theirs), "taken"));
    ok(write(&mut b, REVIEW, Some(theirs), "mine still"));
    ok(write(&mut b, REVIEW, Some(theirs), ""));
    assert!(b.d.board.ticket(b.worker).unwrap().note(theirs).is_none(), "it deletes its own");
}

/// A delete the ticket's file does not take is an error to whoever asked, and
/// the note stays whole; the next one lands.
#[test]
fn a_delete_that_is_not_saved_deletes_nothing() {
    let mut b = helped("undeleted");
    let [brief, mine, theirs] = notes(&mut b);
    let before = b.d.board.ticket(b.worker).unwrap().notes.clone();
    let blocked = store::ticket_path(&b.d.paths, "T-2").with_extension("tmp");
    let delete = |b: &mut Bed, id| match id {
        id if id == theirs => write(b, REVIEW, Some(id), ""),
        id if id == mine => write(b, SEAT, Some(id), ""),
        id => b.d.write_note(b.worker, Some(id), String::new(), None, &Principal::Local),
    };
    std::fs::create_dir(&blocked).unwrap();
    for id in [theirs, mine, brief] {
        let version = b.d.board_version;
        let words = message(delete(&mut b, id));
        assert!(words.starts_with("could not delete the note"), "{words}");
        assert_eq!(b.d.board_version, version, "nothing was broadcast");
        assert_eq!(b.d.board.ticket(b.worker).unwrap().notes, before);
        assert!(store::read_note(&b.d.paths, "T-2", id).is_ok());
    }
    std::fs::remove_dir(&blocked).unwrap();
    for id in [theirs, mine, brief] {
        assert!(matches!(delete(&mut b, id), Response::NoteWritten { note: None }));
        assert!(b.d.board.ticket(b.worker).unwrap().note(id).is_none());
        assert!(!store::note_path(&b.d.paths, "T-2", id).exists());
    }
}

/// The first note is the ticket's description, never a helper's: one written
/// on an empty ticket steps behind the person's, and no helper changes it.
#[test]
fn a_helpers_note_is_never_the_description() {
    let mut b = helped("description");
    let theirs = written(write(&mut b, REVIEW, None, "early"));
    assert!(b.d.board.ticket(b.worker).unwrap().description().is_none());
    let brief = written(b.d.write_note(b.worker, None, "Brief".into(), None, &Principal::Local));
    let ids: Vec<_> = b.d.board.ticket(b.worker).unwrap().notes.iter().map(|n| n.id).collect();
    assert_eq!(ids, [brief, theirs]);
    message(write(&mut b, REVIEW, Some(brief), "taken over"));
}

/// The ticket's boxes and pull requests are its own notes': a helper's
/// Summary heading counts in no reader of them.
#[test]
fn a_helpers_summary_is_not_the_tickets() {
    let mut b = helped("summary");
    let sum = |n: u32| format!("## Summary\n- [ ] box {n}\nhttps://github.com/o/r/pull/{n}\n");
    written(write(&mut b, SEAT, None, &sum(1)));
    written(write(&mut b, REVIEW, None, &sum(2)));
    assert_eq!(*b.d.summary_prs_of(b.worker), ["https://github.com/o/r/pull/1".to_string()]);
    assert_eq!(b.d.open_boxes(b.worker), 1);
    let view = view(&mut b, SEAT)["ticket"].clone();
    assert!(view["summary"].to_string().contains("box 1"), "{view}");
    assert!(!view["summary"].to_string().contains("box 2"), "{view}");
}

/// The primary's transcript and Review's, on their records, each with a
/// `gh pr create` that opened pull request 1 or 2.
fn transcripts(b: &mut Bed) -> (tempfile::TempDir, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let mut paths = Vec::new();
    for (id, n) in [(SEAT, 1), (REVIEW, 2)] {
        let path = dir.path().join(format!("{n}.jsonl"));
        let use_ = serde_json::json!({"type":"assistant","requestId":"r",
            "timestamp":"2026-10-01T16:04:00.000Z",
            "message":{"id":format!("m{n}"),"model":"claude-opus-5-5",
                "usage":{"input_tokens":100,"output_tokens":5},
                "content":[{"type":"tool_use","id":format!("c{n}"),"name":"Bash",
                    "input":{"command":"gh pr create --fill"}}]}});
        let result = serde_json::json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":format!("c{n}"),
             "content":format!("https://github.com/o/r/pull/{n}")}]}});
        std::fs::write(&path, format!("{use_}\n{result}\n")).unwrap();
        let path = path.display().to_string();
        b.d.board.sessions.iter_mut().find(|s| s.id == id).unwrap().transcript_path =
            Some(path.clone());
        paths.push(path);
    }
    (dir, paths)
}

/// A helper's transcript counts to the ticket's cost and binds no pull
/// request to it: not from the pass, the unread tail or the backfill, and
/// not once its record is gone.
#[test]
fn a_helpers_transcript_binds_no_pull_request() {
    let mut b = helped("cost");
    let (_dir, paths) = transcripts(&mut b);
    let owned = ["https://github.com/o/r/pull/1".to_string()];
    assert_eq!(b.d.live_transcripts(b.worker), paths[..1]);
    for path in &paths {
        b.d.costs.learn(b.worker, path, crate::cost::Reader::Claude, false);
    }
    assert!(b.d.costs.mark_helper(b.worker, &paths[1]));
    assert!(!b.d.costs.mark_helper(b.worker, &paths[1]), "once");
    let live = b.d.live_transcripts(b.worker);
    let tails: Vec<_> = b.d.costs.tails(b.worker, &live).into_iter().map(|(p, _)| p).collect();
    assert_eq!(tails, paths[..1]);
    // As an older build left them, never searched for a `pr create`.
    let ledger = Arc::make_mut(b.d.costs.tickets.get_mut(&b.worker).unwrap());
    for cursor in ledger.conversations.values_mut() {
        Arc::make_mut(cursor).backfilled = false;
    }
    let whole = std::collections::HashSet::from([b.worker]);
    assert_eq!(b.d.costs.backfill_jobs(&whole), [(b.worker, paths[0].clone())]);

    let done = crate::cost::scan(b.d.costs.jobs(), now_ms());
    b.d.costs.apply(done);
    assert_eq!(b.d.costs.opened_urls(b.worker), owned);
    let ledger = &b.d.costs.tickets[&b.worker];
    let input: u64 = ledger.hours.values().flat_map(|h| h.values()).map(|t| t.input).sum();
    assert_eq!(input, 200, "both agents' tokens are the ticket's");

    // The mark is the file's, so it outlives the record and a restart.
    let saved = serde_json::to_string(&b.d.costs).unwrap();
    let ledger: crate::cost::Ledger = serde_json::from_str(&saved).unwrap();
    let tails: Vec<_> = ledger.tails(b.worker, &[]).into_iter().map(|(p, _)| p).collect();
    assert_eq!(tails, paths[..1]);
}

/// A mod's report of a turn can be the first the ledger hears of a transcript:
/// the helper's is a helper's at once, so the backfill beside it reads the
/// primary's alone and binds nothing of the helper's.
#[test]
fn a_helpers_first_turn_report_binds_no_pull_request() {
    let mut b = helped("early");
    let (_dir, paths) = transcripts(&mut b);
    for id in [SEAT, REVIEW] {
        let rec = b.d.board.sessions.iter_mut().find(|s| s.id == id).unwrap();
        rec.road = Road::Mod;
        assert!(rec.frames_by_mod());
        b.d.on_mod_hook(HookFrame {
            session: id.to_string(),
            event: mesimon_core::road::MOD_USAGE.into(),
            reason: None,
            pane: None,
            road: Road::Mod,
            payload: serde_json::json!({"usage":
                {"model":"claude-opus-5-5","input_tokens":1,"output_tokens":5}}),
        });
    }
    let whole = std::collections::HashSet::from([b.worker]);
    let tails: Vec<_> = b.d.costs.tails(b.worker, &[]).into_iter().map(|(p, _)| p).collect();
    assert_eq!(tails, paths[..1], "known at the report itself");
    assert_eq!(b.d.costs.backfill_jobs(&whole), [(b.worker, paths[0].clone())]);
    let read = crate::cost::backfill(paths.iter().map(|p| (b.worker, p.clone())).collect());
    assert_eq!(read.iter().map(|r| r.urls.len()).collect::<Vec<_>>(), [1, 1]);
    b.d.on_backfilled(read);
    assert_eq!(b.d.costs.opened_urls(b.worker), ["https://github.com/o/r/pull/1".to_string()]);
}

/// A pass or a backfill that read a helper's transcript before the ledger knew
/// whose it was still binds nothing once it lands.
#[test]
fn a_read_that_began_before_the_helper_was_known_binds_nothing() {
    for backfill in [false, true] {
        let mut b = helped("late");
        let (_dir, paths) = transcripts(&mut b);
        for path in &paths {
            b.d.costs.learn(b.worker, path, crate::cost::Reader::Claude, false);
        }
        assert_eq!(b.d.costs.tails(b.worker, &[]).len(), 2, "nobody's yet");
        if backfill {
            let jobs = paths.iter().map(|p| (b.worker, p.clone())).collect();
            b.d.on_backfilled(crate::cost::backfill(jobs));
        } else {
            let read = crate::cost::scan(b.d.costs.jobs(), now_ms());
            assert!(read.iter().all(|d| d.pr_urls.len() == 1), "read while it was anyone's");
            b.d.on_cost_scanned(read);
        }
        let owned = ["https://github.com/o/r/pull/1".to_string()];
        assert_eq!(b.d.costs.opened_urls(b.worker), owned, "backfill {backfill}");
    }
}

/// Who a helper answers to is its own starter on the crown's ticket too: what
/// `get_ticket` promises it, where it is told its ask goes and where the ask
/// does go are one answer, whoever started the primary there.
#[test]
fn a_helper_beside_the_crown_answers_to_its_own_starter() {
    for primary_by_crown in [false, true] {
        let mut b = helped("beside");
        b.d.board.crown = Some(b.worker);
        for (id, by) in
            [(SEAT, primary_by_crown.then_some(b.crown)), (REVIEW, Some(b.worker)), (AUDIT, None)]
        {
            b.d.board.sessions.iter_mut().find(|s| s.id == id).unwrap().started_by = by;
        }
        for (id, crowns) in [(REVIEW, true), (AUDIT, false)] {
            let seat = SeatKey::helper(b.worker, id);
            let seen = view(&mut b, id)["ticket"].clone();
            assert_eq!(!seen["under_crown"].is_null(), crowns, "{seen}");
            let route = seen["ask_route"].to_string();
            assert_eq!(route.contains("wakes the crown"), crowns, "{route}");
            assert_eq!(b.d.hand_is_the_crowns(seat), crowns);
            ok(raise(&mut b, id));
            assert_eq!(causes(&b, seat).contains(&WakeCause::Raised), crowns);
            let persons = b.d.board.ticket(b.worker).unwrap().open_hands.len();
            assert_eq!(persons, usize::from(!crowns), "the person's hand is Audit's alone");
        }
        // Its death is the crown's news by the same rule; the crown is not
        // its own worker, whoever started it.
        assert!(!b.d.hand_is_the_crowns(SeatKey::primary(b.worker)));
        for id in [REVIEW, AUDIT, SEAT] {
            set_state(&mut b, id, SessionState::Exited { reason: ExitReason::Crashed });
            b.d.hear_turn_exit(id, false);
        }
        let died: Vec<_> =
            b.d.crown_wakes
                .iter()
                .filter(|w| w.cause == WakeCause::Exited)
                .map(|w| w.worker)
                .collect();
        assert_eq!(died, [SeatKey::helper(b.worker, REVIEW)]);
    }
}

fn set_state(b: &mut Bed, id: uuid::Uuid, state: SessionState) {
    b.d.board.sessions.iter_mut().find(|s| s.id == id).unwrap().set_state(state);
}
