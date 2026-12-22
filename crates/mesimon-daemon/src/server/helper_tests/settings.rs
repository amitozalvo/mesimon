//! Settings' edits of the board's helpers (T-2039), over the wire's own road
//! and onto `columns.toml`.

use super::starts::start_as;
use super::*;

fn def(id: &str, name: &str, text: &str) -> HelperDef {
    HelperDef { id: id.into(), name: name.into(), text: text.into() }
}

fn send(b: &mut Bed, principal: Principal, command: Command) -> Response {
    let stream = Arc::new(Mutex::new(UnixStream::pair().unwrap().0));
    b.d.handle(Envelope { principal, command }, &stream)
}

fn save(b: &mut Bed, was: Option<HelperDef>, helper: HelperDef) -> Response {
    send(b, Principal::Local, Command::SaveHelper { was, helper })
}

fn delete(b: &mut Bed, helper: HelperDef) -> Response {
    send(b, Principal::Local, Command::DeleteHelper { helper })
}

/// The helpers a daemon started now would read.
fn on_disk(b: &Bed) -> Vec<HelperDef> {
    crate::store::load(&b.d.paths).unwrap().board.helpers
}

/// Each edit is on disk when it is answered, scrubbed, and moves the stamp a
/// crown's proposal is held to; a rename keeps the id.
#[test]
fn settings_edits_reach_the_file_and_the_setup_stamp() {
    let mut b = helper_bed("settings-crud");
    let mut stamps = vec![b.d.setup_stamp()];
    let new = def("01NEW", "Te\u{1b}sts", "Run them.\r\nName\u{7} each red one.\n");
    let answers = [
        save(&mut b, None, new),
        {
            stamps.push(b.d.setup_stamp());
            save(&mut b, Some(def("Review", "Review", "Look.")), def("Review", "Checker", "Look."))
        },
        {
            stamps.push(b.d.setup_stamp());
            let was = def("Review", "Checker", "Look.");
            save(&mut b, Some(was), def("Review", "Checker", "Look\n\ntwice."))
        },
        {
            stamps.push(b.d.setup_stamp());
            delete(&mut b, def("Audit", "Audit", "Look."))
        },
    ];
    stamps.push(b.d.setup_stamp());
    assert!(answers.iter().all(|a| matches!(a, Response::Ok)), "{answers:?}");
    let want = [
        def("Review", "Checker", "Look\n\ntwice."),
        def("01NEW", "Tests", "Run them.\nName each red one."),
    ];
    assert_eq!(b.d.board.helpers, want);
    assert_eq!(on_disk(&b), want);
    let distinct: std::collections::HashSet<_> = stamps.iter().collect();
    assert_eq!(distinct.len(), stamps.len(), "{stamps:?}");
}

#[test]
fn a_refused_edit_says_why_and_changes_nothing() {
    let mut b = helper_bed("settings-refused");
    let (review, audit) = (b.d.board.helpers[0].clone(), b.d.board.helpers[1].clone());
    let stamp = b.d.setup_stamp();
    let long = "n".repeat(17);
    let cases = [
        (None, def("x", " ", "Look."), "needs a name"),
        (None, def("x", &long, "Look."), "at most 16 characters"),
        (None, def("x", "review", "Look."), "already a helper called review"),
        (None, def("x", "Docs", " \n\t"), "needs a prompt"),
        (Some(&audit), def("Audit", "REVIEW", "Look."), "already a helper called REVIEW"),
        (Some(&audit), def("Audit", "Audit", ""), "needs a prompt"),
        (Some(&audit), def("other", "Audit", "Look."), "keeps its id"),
    ];
    for (was, next, words) in cases {
        let why = message(save(&mut b, was.cloned(), next));
        assert!(why.contains(words), "{words}: {why}");
    }
    // The entry moved on since the client read it.
    let stale = def("Audit", "Audit", "Look before.");
    let why = message(save(&mut b, Some(stale.clone()), def("Audit", "Audit", "Mine.")));
    assert!(why.contains("changed meanwhile"), "{why}");
    assert!(message(delete(&mut b, stale)).contains("changed meanwhile"));
    // An agent has neither command, crowned or not.
    let agent = Principal::Agent { session: b.d.board.sessions[0].id };
    for command in [
        Command::SaveHelper { was: None, helper: def("x", "Docs", "Look.") },
        Command::DeleteHelper { helper: review.clone() },
    ] {
        message(send(&mut b, agent.clone(), command));
    }
    b.d.columns_barred = true;
    message(save(&mut b, None, def("x", "Docs", "Look.")));
    assert_eq!(b.d.board.helpers, [review, audit]);
    assert_eq!(b.d.setup_stamp(), stamp);
}

/// An edit the disk refuses is taken back, so no start uses what a restart
/// would not know.
#[test]
fn an_edit_that_cannot_be_written_is_taken_back() {
    let mut b = helper_bed("settings-disk");
    let before = b.d.board.helpers.clone();
    let file = b.d.paths.board_dir.join("board/columns.toml");
    let _ = std::fs::remove_file(&file);
    std::fs::create_dir_all(&file).unwrap();
    let why = message(save(&mut b, None, def("x", "Docs", "Look.")));
    assert!(why.contains("could not save the helpers"), "{why}");
    assert_eq!(b.d.board.helpers, before);
}

/// A prompt that quotes a merge is the person's words, on the first save and
/// after a restart; the import and the proposals' preflight read it too.
#[test]
fn a_prompt_that_quotes_a_conflict_outlives_a_restart() {
    let mut b = helper_bed("settings-conflict");
    // A load writes the first tags into a file that never had them.
    b.d.board.tags_seeded = true;
    for (n, text) in [
        "Check for lines like\n<<<<<<< HEAD\nin the diff.",
        "<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> main",
        "Quotes too: \"\"\" and ''' \\\n>>>>>>> main\n\"\"\"",
    ]
    .into_iter()
    .enumerate()
    {
        let new = def(&format!("0{n}"), &format!("merge {n}"), text);
        assert!(matches!(save(&mut b, None, new.clone()), Response::Ok));
        let loaded = crate::store::load(&b.d.paths).unwrap();
        assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
        assert_eq!(loaded.board.helpers, b.d.board.helpers);
        assert_eq!(loaded.board.helpers.last(), Some(&new));
    }
    let written = std::fs::read_to_string(b.d.paths.board_dir.join("board/columns.toml")).unwrap();
    assert!(!written.lines().any(|l| l.starts_with("<<<<<<< ")), "{written}");
    assert!(!written.lines().any(|l| l.starts_with(">>>>>>> ")), "{written}");
    crate::store::check_columns_on_disk(&b.d.paths, &b.d.board, &written).unwrap();
}

/// D1: a deleted definition starts nobody new; the helper that is on the
/// ticket keeps its name, its session and its words.
#[test]
fn a_deleted_or_renamed_helper_is_still_told() {
    let mut b = helper_bed("settings-live");
    provisioning(&mut b);
    seat_helper(&mut b, REVIEW, "Review", SessionState::Running);
    b.d.board.sessions[0].claude_has_prompted = true;
    let review = b.d.board.helpers[0].clone();
    assert!(matches!(delete(&mut b, review), Response::Ok));
    assert_eq!(
        message(start_as(&mut b, "Review", Some("opus"), "look")),
        "no helper Review on this board"
    );
    let live = b.d.board.sessions.iter().find(|s| s.id == REVIEW).unwrap();
    assert_eq!((live.role.as_deref(), &live.state), (Some("Review"), &SessionState::Running));
    let there = start_as(&mut b, "Review", None, "");
    assert!(matches!(there, Response::Spawned { id: REVIEW, fresh: false }), "{there:?}");

    let audit = b.d.board.helpers[0].clone();
    let renamed = HelperDef { name: "Checker".into(), ..audit.clone() };
    seat_helper(&mut b, AUDIT, "Audit", SessionState::Running);
    assert!(matches!(save(&mut b, Some(audit), renamed), Response::Ok));
    let live = b.d.board.sessions.iter().find(|s| s.id == AUDIT).unwrap();
    assert_eq!(live.role.as_deref(), Some("Audit"), "the name it started with");
    let new = start_as(&mut b, "Checker", Some("opus"), "");
    assert!(matches!(new, Response::Provisioning), "{new:?}");
}
