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

/// A helper's transcript counts to the ticket's cost and binds no pull
/// request to it: not from the pass, the unread tail or the backfill, and
/// not once its record is gone.
#[test]
fn a_helpers_transcript_binds_no_pull_request() {
    let mut b = helped("cost");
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
