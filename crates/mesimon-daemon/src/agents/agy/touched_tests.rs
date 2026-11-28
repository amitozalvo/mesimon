//! T-1410: the artifacts agy marks as meant for the person are owed notes at
//! a turn's edge, bound to the conversation they were written in, held on
//! the seat's durable list until written, withdrawn by a later write that
//! says otherwise, and read from agy's home without following a link.

use super::*;
use artifacts::AgyRead;
use mesimon_core::board::{AgyTouched, SessionKind, AGY_PENDING_MAX, NOTE_MAX_BYTES};
use std::os::unix::fs::{symlink, PermissionsExt};

const A: &str = "e491708f-fd93-4aec-9a23-1ad87af7c910";
const B: &str = "0b5e6f1a-2c3d-4e5f-8a9b-0c1d2e3f4a5b";

fn frame(event: &str, payload: Value) -> HookFrame {
    let header = json!({"v": 1, "session": "s", "event": event});
    crate::ingest::parse_frame(format!("{header}\n{payload}").as_bytes()).unwrap()
}

fn record() -> SessionRecord {
    let mut rec = SessionRecord::new(
        uuid::Uuid::from_u128(7),
        SessionKind::Agy,
        ulid::Ulid(1),
        vec!["agy".into()],
        "/repo".into(),
        SessionState::Running,
    );
    rec.agy_conversation_id = Some(A.into());
    rec
}

/// A write of `name` in `lead`'s folder, its metadata inline (`Some`) or
/// left to the sidecar (`None`).
fn post(dir: &Path, lead: &str, name: &str, meta: Option<Value>) -> HookFrame {
    let mut args = json!({ "Path": dir.join(name) });
    if let Some(meta) = meta {
        args["ArtifactMetadata"] = meta;
    }
    frame(
        POST_TOOL_USE,
        json!({
            "conversationId": lead,
            "artifactDirectoryPath": dir,
            "toolCall": { "id": "w1", "name": "write_file", "args": args }
        }),
    )
}

fn meant(feedback: bool) -> Option<Value> {
    Some(json!({ "UserFacing": true, "RequestFeedback": feedback }))
}

fn private() -> Option<Value> {
    Some(json!({ "UserFacing": false }))
}

fn stop() -> HookFrame {
    frame(STOP, json!({ "conversationId": A, "terminationReason": "COMPLETED" }))
}

/// The files a list names, in order, witness numbers aside.
fn files(list: &[AgyTouched]) -> Vec<(String, String)> {
    list.iter().map(|t| (t.lead.clone(), t.name.clone())).collect()
}

fn file(lead: &str, name: &str) -> (String, String) {
    (lead.into(), name.into())
}

/// A brain folder with `lead`'s conversation in it, canonical.
fn brain_with(root: &Path, lead: &str) -> PathBuf {
    let dir = root.join("brain").join(lead);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// The file read as a witness bound to its revision now would read it.
fn read(brain: &Path, lead: &str, name: &str) -> AgyRead {
    let rev = artifacts::witnessed_revision(brain, lead, name);
    artifacts::touched_note(brain, lead, name, &rev, &[])
}

fn body(found: AgyRead) -> String {
    match found {
        AgyRead::Body(body) => body,
        other => panic!("no body: {other:?}"),
    }
}

#[test]
fn a_report_is_owed_at_the_stop_and_held_until_written() {
    let root = tempfile::tempdir().unwrap();
    with_test_home(root.path(), || {
        let dir = brain_with(root.path(), A);
        let mut rec = record();
        for (name, meta) in [
            ("walkthrough.md", meant(false)),
            ("walkthrough.md", meant(false)),
            ("task.md", private()),
            ("scratch.md", None),
            ("notes.txt", meant(false)),
        ] {
            std::fs::write(dir.join(name), "# x").unwrap();
            Agy.parse_hook(&post(&dir, A, name, meta), &mut rec);
        }
        assert_eq!(files(&rec.agy_touched), vec![file(A, "walkthrough.md")], "once, public only");
        let obs = Agy.parse_hook(&stop(), &mut rec);
        assert_eq!(files(&obs.agy_artifacts), vec![file(A, "walkthrough.md")]);
        assert!(obs.metadata_changed);
        assert!(rec.agy_touched.is_empty());
        assert_eq!(files(&rec.agy_pending), vec![file(A, "walkthrough.md")], "owed until written");
        let again = Agy.parse_hook(&stop(), &mut rec);
        assert!(again.agy_artifacts.is_empty(), "a repeated Stop owes nothing new");
        assert_eq!(rec.agy_pending.len(), 1);
    });
}

#[test]
fn a_sidecar_marks_a_file_meant_for_the_person() {
    let root = tempfile::tempdir().unwrap();
    with_test_home(root.path(), || {
        let dir = brain_with(root.path(), A);
        let mut rec = record();
        std::fs::write(dir.join("plan.md"), "# p").unwrap();
        std::fs::write(dir.join("plan.md.metadata.json"), r#"{"userFacing": true}"#).unwrap();
        Agy.parse_hook(&post(&dir, A, "plan.md", None), &mut rec);
        assert_eq!(files(&rec.agy_touched), vec![file(A, "plan.md")]);
    });
}

/// A later write of the same file that says it is not for the person, or
/// that makes it the plan for review, withdraws what an earlier one owed:
/// this turn's witness and, after the Stop, the owed entry.
#[test]
fn a_later_write_withdraws_what_an_earlier_one_owed() {
    let root = tempfile::tempdir().unwrap();
    with_test_home(root.path(), || {
        let dir = brain_with(root.path(), A);
        std::fs::write(dir.join("report.md"), "# r").unwrap();
        for withdraw in [private(), meant(true)] {
            // Before the Stop.
            let mut rec = record();
            Agy.parse_hook(&post(&dir, A, "report.md", meant(false)), &mut rec);
            Agy.parse_hook(&post(&dir, A, "report.md", withdraw.clone()), &mut rec);
            assert!(rec.agy_touched.is_empty(), "{withdraw:?}");
            assert!(Agy.parse_hook(&stop(), &mut rec).agy_artifacts.is_empty());
            assert!(rec.agy_pending.is_empty());
            // After the Stop, while its read may be out.
            let mut rec = record();
            Agy.parse_hook(&post(&dir, A, "report.md", meant(false)), &mut rec);
            Agy.parse_hook(&stop(), &mut rec);
            assert_eq!(rec.agy_pending.len(), 1);
            Agy.parse_hook(&post(&dir, A, "report.md", withdraw.clone()), &mut rec);
            assert!(rec.agy_pending.is_empty(), "{withdraw:?}");
        }
        // Promoted to the plan, it is the plan the board reviews.
        let mut rec = record();
        Agy.parse_hook(&post(&dir, A, "report.md", meant(false)), &mut rec);
        Agy.parse_hook(&post(&dir, A, "report.md", meant(true)), &mut rec);
        assert_eq!(rec.agy_artifact, AgyArtifact::Named("report.md".into()));
    });
}

/// A write with no metadata to read keeps the file's last classification:
/// a file last marked public is owed again for its new text, under a newer
/// witness number; any other is left alone.
#[test]
fn an_unmarked_write_keeps_the_files_last_classification() {
    let root = tempfile::tempdir().unwrap();
    with_test_home(root.path(), || {
        let dir = brain_with(root.path(), A);
        std::fs::write(dir.join("walkthrough.md"), "# w").unwrap();
        std::fs::write(dir.join("other.md"), "# o").unwrap();
        let mut rec = record();
        Agy.parse_hook(&post(&dir, A, "walkthrough.md", meant(false)), &mut rec);
        let first = rec.agy_touched[0].witness;
        Agy.parse_hook(&stop(), &mut rec);
        Agy.parse_hook(&post(&dir, A, "walkthrough.md", None), &mut rec);
        assert_eq!(files(&rec.agy_touched), vec![file(A, "walkthrough.md")]);
        assert!(rec.agy_touched[0].witness > first);
        Agy.parse_hook(&stop(), &mut rec);
        assert_eq!(rec.agy_pending.len(), 1, "the newer write replaces the older owed one");
        assert!(rec.agy_pending[0].witness > first);
        Agy.parse_hook(&post(&dir, A, "other.md", None), &mut rec);
        assert!(rec.agy_touched.is_empty(), "never public, never owed");
        // An unreadable sidecar is no classification either.
        std::fs::write(dir.join("other.md.metadata.json"), "{not json").unwrap();
        Agy.parse_hook(&post(&dir, A, "other.md", None), &mut rec);
        assert!(rec.agy_touched.is_empty());
    });
}

/// A turn that writes a report and a plan for review keeps the review as
/// it was, and its report is owed at the Stop the review holds.
#[test]
fn a_mixed_turn_keeps_its_review_and_owes_its_report() {
    let root = tempfile::tempdir().unwrap();
    with_test_home(root.path(), || {
        let dir = brain_with(root.path(), A);
        let mut rec = record();
        std::fs::write(dir.join("report.md"), "# r").unwrap();
        std::fs::write(dir.join("proposal.md"), "# p").unwrap();
        Agy.parse_hook(&post(&dir, A, "report.md", meant(false)), &mut rec);
        Agy.parse_hook(&post(&dir, A, "proposal.md", meant(true)), &mut rec);
        assert_eq!(rec.agy_artifact, AgyArtifact::Named("proposal.md".into()));
        assert_eq!(files(&rec.agy_touched), vec![file(A, "report.md")], "the plan is owed no note");
        let review = frame(
            TITLE,
            json!({ "conversation_id": A, "cycle_mode": "auto",
                    "agent_state": "reviewing", "artifact_count": 1 }),
        );
        let obs = Agy.parse_hook(&review, &mut rec);
        // The daemon binds the review from the candidate, as `hook_frame` does.
        let (request, _) = obs.agy_candidate.expect("the review is bound");
        rec.agy_plan_request = Some(request.clone());
        let obs = Agy.parse_hook(&stop(), &mut rec);
        assert_eq!(files(&obs.agy_artifacts), vec![file(A, "report.md")]);
        assert_eq!(rec.agy_plan_request.as_deref(), Some(request.as_str()), "review intact");
        assert_eq!(rec.agy_review_count, 1);
    });
}

/// A `/clear` onto another conversation owes the old one's artifacts under
/// the old one's id: the new conversation's file of the same name is never
/// the one read.
#[test]
fn a_switch_owes_the_old_conversations_artifacts_under_its_own_id() {
    let root = tempfile::tempdir().unwrap();
    with_test_home(root.path(), || {
        let dir = brain_with(root.path(), A);
        let other = brain_with(root.path(), B);
        let mut rec = record();
        std::fs::write(dir.join("walkthrough.md"), "# A's").unwrap();
        std::fs::write(other.join("walkthrough.md"), "# B's").unwrap();
        Agy.parse_hook(&post(&dir, A, "walkthrough.md", meant(false)), &mut rec);
        let switch = frame(TITLE, json!({ "conversation_id": B, "agent_state": "idle" }));
        let obs = Agy.parse_hook(&switch, &mut rec);
        assert_eq!(rec.agy_conversation_id.as_deref(), Some(B));
        assert_eq!(files(&obs.agy_artifacts), vec![file(A, "walkthrough.md")]);
        assert_eq!(files(&rec.agy_pending), vec![file(A, "walkthrough.md")]);
        // An old conversation's frame owes nothing now; B's own write is B's.
        Agy.parse_hook(&post(&dir, A, "walkthrough.md", meant(false)), &mut rec);
        assert!(rec.agy_touched.is_empty());
        Agy.parse_hook(&post(&other, B, "walkthrough.md", meant(false)), &mut rec);
        assert_eq!(files(&rec.agy_touched), vec![file(B, "walkthrough.md")]);
        Agy.parse_hook(&frame(STOP, json!({ "conversationId": B })), &mut rec);
        assert_eq!(
            files(&rec.agy_pending),
            vec![file(A, "walkthrough.md"), file(B, "walkthrough.md")],
            "each under its own lead"
        );
        let brain = root.path().join("brain");
        assert!(body(read(&brain, A, "walkthrough.md")).starts_with("# A's"));
        assert!(body(read(&brain, B, "walkthrough.md")).starts_with("# B's"));
    });
}

/// An Esc fires no Stop: the next turn's first call owes what the cut turn
/// wrote. A later call of the same turn owes nothing.
#[test]
fn a_turn_with_no_stop_is_owed_at_the_next_turns_first_call() {
    let root = tempfile::tempdir().unwrap();
    with_test_home(root.path(), || {
        let dir = brain_with(root.path(), A);
        let mut rec = record();
        std::fs::write(dir.join("walkthrough.md"), "# w").unwrap();
        Agy.parse_hook(&post(&dir, A, "walkthrough.md", meant(false)), &mut rec);
        let call =
            |n: u64| frame(PRE_INVOCATION, json!({ "conversationId": A, "invocationNum": n }));
        assert!(Agy.parse_hook(&call(3), &mut rec).agy_artifacts.is_empty());
        let first = Agy.parse_hook(&call(0), &mut rec);
        assert_eq!(files(&first.agy_artifacts), vec![file(A, "walkthrough.md")]);
    });
}

/// Interrupted and failed turns end on a Stop too, and owe the same.
#[test]
fn interrupted_and_failed_stops_owe_their_artifacts() {
    let root = tempfile::tempdir().unwrap();
    with_test_home(root.path(), || {
        let dir = brain_with(root.path(), A);
        std::fs::write(dir.join("walkthrough.md"), "# w").unwrap();
        for reason in ["USER_CANCELED", "ERROR", "MAX_INVOCATIONS"] {
            let mut rec = record();
            Agy.parse_hook(&post(&dir, A, "walkthrough.md", meant(false)), &mut rec);
            let end = frame(STOP, json!({ "conversationId": A, "terminationReason": reason }));
            let obs = Agy.parse_hook(&end, &mut rec);
            assert_eq!(files(&obs.agy_artifacts), vec![file(A, "walkthrough.md")], "{reason}");
        }
    });
}

/// What a restart finds is what was owed: both lists and the counter are on
/// the persisted record, and a record from an older build has none.
#[test]
fn the_owed_lists_survive_a_restart() {
    let mut rec = record();
    let entry = |name: &str, witness| AgyTouched {
        lead: A.into(),
        name: name.into(),
        witness,
        attempts: 0,
        rev: String::new(),
    };
    rec.agy_touched = vec![entry("a.md", 2)];
    rec.agy_pending = vec![entry("b.md", 1)];
    rec.agy_witness = 2;
    let saved = serde_json::to_string(&rec).unwrap();
    let back: SessionRecord = serde_json::from_str(&saved).unwrap();
    assert_eq!(back.agy_touched, rec.agy_touched);
    assert_eq!(back.agy_pending, rec.agy_pending);
    assert_eq!(back.agy_witness, 2);
    let mut old = serde_json::to_value(&rec).unwrap();
    for key in ["agy_touched", "agy_pending", "agy_witness", "agy_classified"] {
        old.as_object_mut().unwrap().remove(key);
    }
    let old: SessionRecord = serde_json::from_value(old).unwrap();
    assert!(old.agy_touched.is_empty() && old.agy_pending.is_empty() && old.agy_witness == 0);
}

#[test]
fn the_lists_are_bounded() {
    let root = tempfile::tempdir().unwrap();
    with_test_home(root.path(), || {
        let dir = brain_with(root.path(), A);
        let mut rec = record();
        for turn in 0..3 {
            for n in 0..20 {
                let name = format!("a{turn}-{n}.md");
                std::fs::write(dir.join(&name), "# x").unwrap();
                Agy.parse_hook(&post(&dir, A, &name, meant(false)), &mut rec);
            }
            assert_eq!(rec.agy_touched.len(), mesimon_core::board::AGY_TOUCHED_MAX);
            Agy.parse_hook(&stop(), &mut rec);
        }
        assert_eq!(rec.agy_pending.len(), AGY_PENDING_MAX, "the waiting list is bounded too");
        // Nothing owed was let go to make room: the first two turns' entries
        // are owed still, and the third's waits on `agy_touched`.
        assert!(rec
            .agy_pending
            .iter()
            .all(|p| p.name.starts_with("a0-") || p.name.starts_with("a1-")));
        assert_eq!(rec.agy_touched.len(), mesimon_core::board::AGY_TOUCHED_MAX);
        assert!(rec.agy_touched.iter().all(|p| p.name.starts_with("a2-")));
        assert!(rec.agy_classified.len() <= mesimon_core::board::AGY_CLASSIFIED_MAX);
    });
}

/// The note's body is the artifact and a footer naming its file, within the
/// note limit, and never the host's path: not agy's, and not one the
/// artifact's own text names.
#[test]
fn a_touched_note_is_the_artifact_and_its_basename() {
    let root = tempfile::tempdir().unwrap();
    let dir = brain_with(root.path(), A);
    let brain = root.path().join("brain");
    std::fs::write(dir.join("walkthrough.md"), "# Walkthrough\n\nColumns move.\n").unwrap();
    assert_eq!(
        body(read(&brain, A, "walkthrough.md")),
        "# Walkthrough\n\nColumns move.\n\n---\n\nagy artifact: walkthrough.md\n"
    );

    let host = "# Changes\n\nEdited [x.rs](file:///Users/a/code/mesimon/src/x.rs) and \
        /Users/a/.ssh/config, see `/private/tmp/agy/notes.md`.\n";
    std::fs::write(dir.join("changes.md"), host).unwrap();
    let roots = vec!["/Users/a/code/mesimon".to_string()];
    let rev = artifacts::witnessed_revision(&brain, A, "changes.md");
    let shared = body(artifacts::touched_note(&brain, A, "changes.md", &rev, &roots));
    assert_eq!(
        shared,
        "# Changes\n\nEdited [x.rs](src/x.rs) and config, see `notes.md`.\n\n---\n\nagy artifact: changes.md\n"
    );
    for leaked in ["/Users", "/private", "file://", &root.path().display().to_string()] {
        assert!(!shared.contains(leaked), "{leaked} in {shared}");
    }

    let big = format!("# Big\n\n{}", "word ".repeat(NOTE_MAX_BYTES));
    std::fs::write(dir.join("big.md"), &big).unwrap();
    let cut = body(read(&brain, A, "big.md"));
    assert!(cut.len() <= NOTE_MAX_BYTES, "{}", cut.len());
    assert!(cut.contains("[Preview truncated"), "the cut is said");
    assert!(cut.ends_with("agy artifact: big.md\n"), "the footer survives the cut");
    assert!(mesimon_core::board::note_size_error(&cut).is_none());
}

/// A missing sidecar is the witness's word; one that says otherwise now is
/// a withdrawal; one that cannot be read is a retry, never a guess.
#[test]
fn a_touched_note_tells_a_missing_sidecar_from_an_unreadable_one() {
    let root = tempfile::tempdir().unwrap();
    let dir = brain_with(root.path(), A);
    let brain = root.path().join("brain");
    std::fs::write(dir.join("w.md"), "# w").unwrap();
    let side = dir.join("w.md.metadata.json");
    assert!(matches!(read(&brain, A, "w.md"), AgyRead::Body(_)), "missing");
    std::fs::write(&side, r#"{"userFacing": true}"#).unwrap();
    assert!(matches!(read(&brain, A, "w.md"), AgyRead::Body(_)), "still public");
    std::fs::write(&side, r#"{"userFacing": false}"#).unwrap();
    assert_eq!(read(&brain, A, "w.md"), AgyRead::Gone, "withdrawn");
    std::fs::write(&side, r#"{"userFacing": true, "requestFeedback": true}"#).unwrap();
    assert_eq!(read(&brain, A, "w.md"), AgyRead::Gone, "now the plan");
    std::fs::write(&side, "{not json").unwrap();
    assert_eq!(read(&brain, A, "w.md"), AgyRead::Retry, "unreadable");
    std::fs::write(&side, format!("{{\"userFacing\": true, \"x\": \"{}\"}}", "y".repeat(70_000)))
        .unwrap();
    assert_eq!(read(&brain, A, "w.md"), AgyRead::Retry, "oversized");
    std::fs::remove_file(&side).unwrap();
    std::fs::create_dir(&side).unwrap();
    assert_eq!(read(&brain, A, "w.md"), AgyRead::Retry, "not a file");
}

#[test]
fn a_touched_note_follows_no_link() {
    let root = tempfile::tempdir().unwrap();
    let dir = brain_with(root.path(), A);
    let brain = root.path().join("brain");
    let outside = root.path().join("secret.md");
    std::fs::write(&outside, "# secret").unwrap();
    // A linked file.
    symlink(&outside, dir.join("linked.md")).unwrap();
    assert_eq!(read(&brain, A, "linked.md"), AgyRead::Gone);
    // A linked conversation folder.
    std::fs::write(dir.join("walkthrough.md"), "# w").unwrap();
    std::fs::rename(&dir, root.path().join("moved")).unwrap();
    symlink(root.path().join("moved"), &dir).unwrap();
    assert_eq!(read(&brain, A, "walkthrough.md"), AgyRead::Gone);
    std::fs::remove_file(&dir).unwrap();
    std::fs::rename(root.path().join("moved"), &dir).unwrap();
    assert!(matches!(read(&brain, A, "walkthrough.md"), AgyRead::Body(_)));
    // A linked `brain`: agy's home is trusted, nothing below it is.
    std::fs::rename(&brain, root.path().join("real-brain")).unwrap();
    symlink(root.path().join("real-brain"), &brain).unwrap();
    assert_eq!(read(&brain, A, "walkthrough.md"), AgyRead::Gone);
    std::fs::create_dir_all(root.path().join("state")).unwrap();
    let dest = root.path().join("state").join("open");
    assert!(artifacts::private_copy(&brain, A, "walkthrough.md", &dest).is_err());
    // Names and ids that are not one safe word read nothing.
    assert_eq!(read(&brain, A, "../secret.md"), AgyRead::Gone);
    assert_eq!(read(&brain, "..", "secret.md"), AgyRead::Gone);
}

/// The opener gets a private read-only copy made from the descriptor the
/// check opened: no link is followed to make it, and a file swapped in
/// after the copy never reaches the opener.
#[test]
fn a_private_copy_is_made_from_the_checked_file_alone() {
    let root = tempfile::tempdir().unwrap();
    let dir = brain_with(root.path(), A);
    let brain = root.path().join("brain");
    std::fs::create_dir_all(root.path().join("state")).unwrap();
    let state = root.path().join("state").canonicalize().unwrap();
    let dest = state.join("open");
    std::fs::write(dir.join("walkthrough.md"), "# the checked file").unwrap();
    let copy = artifacts::private_copy(&brain, A, "walkthrough.md", &dest).unwrap();
    assert_eq!(copy, dest.join(A).join("walkthrough.md"));
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "# the checked file");
    let mode = std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o400);
    for folder in [dest.clone(), dest.join(A)] {
        let mode = std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{}", folder.display());
    }

    // Swapped after the copy: the copy the opener holds is unchanged.
    let outside = root.path().join("secret.md");
    std::fs::write(&outside, "# secret").unwrap();
    std::fs::remove_file(dir.join("walkthrough.md")).unwrap();
    symlink(&outside, dir.join("walkthrough.md")).unwrap();
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "# the checked file");
    assert!(artifacts::private_copy(&brain, A, "walkthrough.md", &dest).is_err());
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "# the checked file");

    // A second copy replaces the first whole, and leaves no temporary file.
    std::fs::remove_file(dir.join("walkthrough.md")).unwrap();
    std::fs::write(dir.join("walkthrough.md"), "# revised").unwrap();
    let again = artifacts::private_copy(&brain, A, "walkthrough.md", &dest).unwrap();
    assert_eq!(std::fs::read_to_string(&again).unwrap(), "# revised");
    let left: Vec<_> = std::fs::read_dir(dest.join(A)).unwrap().flatten().collect();
    assert_eq!(left.len(), 1);

    for (lead, name) in [("..", "walkthrough.md"), (A, "../x.md"), (A, "a.txt")] {
        assert!(artifacts::private_copy(&brain, lead, name, &dest).is_err(), "{lead} {name}");
    }
}

/// A link planted where the copy's folders go is refused, never followed:
/// at `open/` itself and at `open/<lead>/`, so nothing is written outside
/// the state dir.
#[test]
fn a_private_copy_refuses_a_linked_folder() {
    let root = tempfile::tempdir().unwrap();
    let dir = brain_with(root.path(), A);
    let brain = root.path().join("brain");
    std::fs::write(dir.join("walkthrough.md"), "# w").unwrap();
    let state = root.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let outside = root.path().join("elsewhere");
    std::fs::create_dir_all(&outside).unwrap();

    symlink(&outside, state.join("open")).unwrap();
    assert!(artifacts::private_copy(&brain, A, "walkthrough.md", &state.join("open")).is_err());
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "nothing written through `open`");

    std::fs::remove_file(state.join("open")).unwrap();
    std::fs::create_dir(state.join("open")).unwrap();
    symlink(&outside, state.join("open").join(A)).unwrap();
    assert!(artifacts::private_copy(&brain, A, "walkthrough.md", &state.join("open")).is_err());
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "nothing written through the lead");
}

/// A witness binds the file's revision as its write left it: a read finding
/// other bytes there (a later write whose hook has not come) publishes
/// nothing under it; the same bytes read fine.
#[test]
fn a_witness_binds_the_files_revision() {
    let root = tempfile::tempdir().unwrap();
    with_test_home(root.path(), || {
        let dir = brain_with(root.path(), A);
        let brain = root.path().join("brain");
        let mut rec = record();
        std::fs::write(dir.join("w.md"), "# first").unwrap();
        Agy.parse_hook(&post(&dir, A, "w.md", meant(false)), &mut rec);
        let rev = rec.agy_touched[0].rev.clone();
        assert!(!rev.is_empty(), "the revision is sampled at the witness");
        assert!(matches!(artifacts::touched_note(&brain, A, "w.md", &rev, &[]), AgyRead::Body(_)));
        std::fs::write(dir.join("w.md"), "# a later, longer write").unwrap();
        assert_eq!(artifacts::touched_note(&brain, A, "w.md", &rev, &[]), AgyRead::Retry);
    });
}

/// The next witnessed write of a file supersedes an owed read of it at
/// once, before any Stop.
#[test]
fn a_next_write_supersedes_an_owed_read_at_once() {
    let root = tempfile::tempdir().unwrap();
    with_test_home(root.path(), || {
        let dir = brain_with(root.path(), A);
        let mut rec = record();
        std::fs::write(dir.join("w.md"), "# one").unwrap();
        Agy.parse_hook(&post(&dir, A, "w.md", meant(false)), &mut rec);
        Agy.parse_hook(&stop(), &mut rec);
        assert_eq!(rec.agy_pending.len(), 1);
        std::fs::write(dir.join("w.md"), "# two").unwrap();
        Agy.parse_hook(&post(&dir, A, "w.md", meant(false)), &mut rec);
        assert!(rec.agy_pending.is_empty(), "the older owed read is withdrawn now");
        assert_eq!(files(&rec.agy_touched), vec![file(A, "w.md")]);
    });
}

/// A file that cannot be opened for now (permissions, I/O) is a retry, not
/// gone; one that is not there, or is a link, is gone.
#[test]
fn a_file_the_filesystem_refuses_for_now_is_a_retry() {
    let root = tempfile::tempdir().unwrap();
    let dir = brain_with(root.path(), A);
    let brain = root.path().join("brain");
    std::fs::write(dir.join("w.md"), "# w").unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
    let locked = read(&brain, A, "w.md");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(locked, AgyRead::Retry);
    std::fs::set_permissions(dir.join("w.md"), std::fs::Permissions::from_mode(0o000)).unwrap();
    let unreadable = read(&brain, A, "w.md");
    std::fs::set_permissions(dir.join("w.md"), std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(unreadable, AgyRead::Retry);
    assert!(matches!(read(&brain, A, "w.md"), AgyRead::Body(_)));
    assert_eq!(read(&brain, A, "missing.md"), AgyRead::Gone);
}

/// An in-place edit after the first revision check and before the read is
/// not the witness's write: the read is held to the witness's own revision
/// after it too, never to a fresh sample.
#[test]
fn an_edit_between_the_checks_is_not_read_as_the_witnesses() {
    let root = tempfile::tempdir().unwrap();
    let dir = brain_with(root.path(), A);
    let brain = root.path().join("brain");
    std::fs::write(dir.join("w.md"), "# witnessed").unwrap();
    let rev = artifacts::witnessed_revision(&brain, A, "w.md");
    let path = dir.join("w.md");
    artifacts::BEFORE_READ.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
            f.write_all(b"# PRIVATE!").unwrap();
        }));
    });
    let found = artifacts::touched_note(&brain, A, "w.md", &rev, &[]);
    artifacts::BEFORE_READ.with(|hook| *hook.borrow_mut() = None);
    assert_eq!(found, AgyRead::Retry, "the edit is not the witness's");
}

/// A witness that bound no revision (its sample failed, an older build's
/// entry) publishes only on fresh evidence: a sidecar that says now the
/// file is meant for the person. With no sidecar, nothing is published.
#[test]
fn an_unbound_witness_publishes_only_on_a_fresh_sidecar() {
    let root = tempfile::tempdir().unwrap();
    let dir = brain_with(root.path(), A);
    let brain = root.path().join("brain");
    std::fs::write(dir.join("w.md"), "# w").unwrap();
    assert_eq!(artifacts::touched_note(&brain, A, "w.md", "", &[]), AgyRead::Gone);
    std::fs::write(dir.join("w.md.metadata.json"), r#"{"userFacing": true}"#).unwrap();
    assert!(matches!(artifacts::touched_note(&brain, A, "w.md", "", &[]), AgyRead::Body(_)));
    std::fs::write(dir.join("w.md.metadata.json"), r#"{"userFacing": false}"#).unwrap();
    assert_eq!(artifacts::touched_note(&brain, A, "w.md", "", &[]), AgyRead::Gone);
    // The sidecar vouches for the revision sampled before it was read: an
    // edit and a private flip after it are a retry, never private text.
    std::fs::write(dir.join("w.md.metadata.json"), r#"{"userFacing": true}"#).unwrap();
    let (file, side) = (dir.join("w.md"), dir.join("w.md.metadata.json"));
    artifacts::BEFORE_READ.with(|hook| {
        *hook.borrow_mut() = Some(Box::new(move || {
            std::fs::write(&file, "# PRIVATE, now").unwrap();
            std::fs::write(&side, r#"{"userFacing": false}"#).unwrap();
        }));
    });
    let found = artifacts::touched_note(&brain, A, "w.md", "", &[]);
    artifacts::BEFORE_READ.with(|hook| *hook.borrow_mut() = None);
    assert_eq!(found, AgyRead::Retry);
}
