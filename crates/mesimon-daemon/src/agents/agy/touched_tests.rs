//! T-1410: the artifacts agy marks as meant for the person are owed notes at
//! a turn's edge, bound to the conversation they were written in, and read
//! from that conversation's folder without following a link.

use super::*;
use mesimon_core::board::{AgyTouched, SessionKind, NOTE_MAX_BYTES};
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

fn stop() -> HookFrame {
    frame(STOP, json!({ "conversationId": A, "terminationReason": "COMPLETED" }))
}

fn touched(lead: &str, name: &str) -> AgyTouched {
    AgyTouched { lead: lead.into(), name: name.into() }
}

/// A brain folder with `lead`'s conversation in it, canonical.
fn brain_with(root: &Path, lead: &str) -> PathBuf {
    let dir = root.join("brain").join(lead);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

#[test]
fn a_report_is_owed_at_the_stop_and_nothing_else_is() {
    let root = tempfile::tempdir().unwrap();
    with_test_home(root.path(), || {
        let dir = brain_with(root.path(), A);
        let mut rec = record();
        for (name, meta) in [
            ("walkthrough.md", meant(false)),
            ("walkthrough.md", meant(false)),
            ("task.md", Some(json!({ "UserFacing": false }))),
            ("scratch.md", None),
            ("notes.txt", meant(false)),
        ] {
            std::fs::write(dir.join(name), "# x").unwrap();
            Agy.parse_hook(&post(&dir, A, name, meta), &mut rec);
        }
        assert_eq!(rec.agy_touched, vec![touched(A, "walkthrough.md")], "once, user-facing only");
        let obs = Agy.parse_hook(&stop(), &mut rec);
        assert_eq!(obs.agy_artifacts, vec![touched(A, "walkthrough.md")]);
        assert!(obs.metadata_changed);
        assert!(rec.agy_touched.is_empty());
        let again = Agy.parse_hook(&stop(), &mut rec);
        assert!(again.agy_artifacts.is_empty(), "a repeated Stop owes nothing");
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
        assert_eq!(rec.agy_touched, vec![touched(A, "plan.md")]);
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
        assert_eq!(rec.agy_touched, vec![touched(A, "report.md")], "the plan is not owed a note");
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
        assert_eq!(obs.agy_artifacts, vec![touched(A, "report.md")]);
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
        assert_eq!(obs.agy_artifacts, vec![touched(A, "walkthrough.md")]);
        assert!(rec.agy_touched.is_empty());
        // B's write, seen from A's folder path, is no write of B's.
        Agy.parse_hook(&post(&dir, A, "walkthrough.md", meant(false)), &mut rec);
        assert!(rec.agy_touched.is_empty(), "an old conversation's frame owes nothing now");
        Agy.parse_hook(&post(&other, B, "walkthrough.md", meant(false)), &mut rec);
        assert_eq!(rec.agy_touched, vec![touched(B, "walkthrough.md")]);
        let brain = root.path().join("brain");
        let a = artifacts::touched_note(&brain, A, "walkthrough.md").unwrap();
        let b = artifacts::touched_note(&brain, B, "walkthrough.md").unwrap();
        assert!(a.starts_with("# A's") && b.starts_with("# B's"), "{a:?} {b:?}");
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
        let later = Agy.parse_hook(&call(3), &mut rec);
        assert!(later.agy_artifacts.is_empty());
        let first = Agy.parse_hook(&call(0), &mut rec);
        assert_eq!(first.agy_artifacts, vec![touched(A, "walkthrough.md")]);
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
            assert_eq!(obs.agy_artifacts, vec![touched(A, "walkthrough.md")], "{reason}");
        }
    });
}

/// What a restart finds is what was owed: the list is on the persisted
/// record, and a record from an older build has none.
#[test]
fn the_owed_list_survives_a_restart() {
    let mut rec = record();
    rec.agy_touched = vec![touched(A, "walkthrough.md")];
    let saved = serde_json::to_string(&rec).unwrap();
    let back: SessionRecord = serde_json::from_str(&saved).unwrap();
    assert_eq!(back.agy_touched, rec.agy_touched);
    let mut old = serde_json::to_value(&rec).unwrap();
    old.as_object_mut().unwrap().remove("agy_touched");
    let old: SessionRecord = serde_json::from_value(old).unwrap();
    assert!(old.agy_touched.is_empty());
}

#[test]
fn the_list_holds_at_most_sixteen() {
    let root = tempfile::tempdir().unwrap();
    with_test_home(root.path(), || {
        let dir = brain_with(root.path(), A);
        let mut rec = record();
        for n in 0..20 {
            let name = format!("a{n}.md");
            std::fs::write(dir.join(&name), "# x").unwrap();
            Agy.parse_hook(&post(&dir, A, &name, meant(false)), &mut rec);
        }
        assert_eq!(rec.agy_touched.len(), mesimon_core::board::AGY_TOUCHED_MAX);
    });
}

/// The note's body is the artifact and a footer naming its file, within the
/// note limit, and never the host's path.
#[test]
fn a_touched_note_is_the_artifact_and_its_basename() {
    let root = tempfile::tempdir().unwrap();
    let dir = brain_with(root.path(), A);
    let brain = root.path().join("brain");
    std::fs::write(dir.join("walkthrough.md"), "# Walkthrough\n\nColumns move.\n").unwrap();
    let body = artifacts::touched_note(&brain, A, "walkthrough.md").unwrap();
    assert_eq!(body, "# Walkthrough\n\nColumns move.\n\n---\n\nagy artifact: walkthrough.md\n");
    assert!(!body.contains(&root.path().display().to_string()));
    assert!(!body.contains("brain"));

    let big = format!("# Big\n\n{}", "word ".repeat(NOTE_MAX_BYTES));
    std::fs::write(dir.join("big.md"), &big).unwrap();
    let body = artifacts::touched_note(&brain, A, "big.md").unwrap();
    assert!(body.len() <= NOTE_MAX_BYTES, "{}", body.len());
    assert!(body.contains("[Preview truncated"), "the cut is said");
    assert!(body.ends_with("agy artifact: big.md\n"), "the footer survives the cut");
    assert!(mesimon_core::board::note_size_error(&body).is_none());
}

#[test]
fn a_touched_note_follows_no_link_and_rechecks_its_metadata() {
    let root = tempfile::tempdir().unwrap();
    let dir = brain_with(root.path(), A);
    let brain = root.path().join("brain");
    let outside = root.path().join("secret.md");
    std::fs::write(&outside, "# secret").unwrap();
    // A linked file.
    symlink(&outside, dir.join("linked.md")).unwrap();
    assert_eq!(artifacts::touched_note(&brain, A, "linked.md"), None);
    // A linked conversation folder: an ancestor replaced by a link.
    std::fs::write(dir.join("walkthrough.md"), "# w").unwrap();
    std::fs::rename(&dir, root.path().join("moved")).unwrap();
    symlink(root.path().join("moved"), &dir).unwrap();
    assert_eq!(artifacts::touched_note(&brain, A, "walkthrough.md"), None);
    std::fs::remove_file(&dir).unwrap();
    std::fs::rename(root.path().join("moved"), &dir).unwrap();
    assert!(artifacts::touched_note(&brain, A, "walkthrough.md").is_some());
    // A sidecar that now says the file is not for the person withdraws it.
    std::fs::write(dir.join("walkthrough.md.metadata.json"), r#"{"userFacing": false}"#).unwrap();
    assert_eq!(artifacts::touched_note(&brain, A, "walkthrough.md"), None);
    // Names and ids that are not one safe word read nothing.
    assert_eq!(artifacts::touched_note(&brain, A, "../secret.md"), None);
    assert_eq!(artifacts::touched_note(&brain, "..", "secret.md"), None);
    assert_eq!(artifacts::touched_note(&brain, A, "gone.md"), None);
}

/// The opener gets a private read-only copy made from the descriptor the
/// check opened: no link is followed to make it, and a file swapped in
/// after the copy never reaches the opener.
#[test]
fn a_private_copy_is_made_from_the_checked_file_alone() {
    let root = tempfile::tempdir().unwrap();
    let dir = brain_with(root.path(), A);
    let brain = root.path().join("brain");
    let dest = root.path().join("rt").join("open");
    std::fs::write(dir.join("walkthrough.md"), "# the checked file").unwrap();
    let copy = artifacts::private_copy(&brain, A, "walkthrough.md", &dest).unwrap();
    assert_eq!(copy, dest.join(A).join("walkthrough.md"));
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "# the checked file");
    let mode = std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o400);
    let folder = std::fs::metadata(dest.join(A)).unwrap().permissions().mode() & 0o777;
    assert_eq!(folder, 0o700);

    // Swapped after the copy: the copy the opener holds is unchanged.
    let outside = root.path().join("secret.md");
    std::fs::write(&outside, "# secret").unwrap();
    std::fs::remove_file(dir.join("walkthrough.md")).unwrap();
    symlink(&outside, dir.join("walkthrough.md")).unwrap();
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "# the checked file");
    // And a copy asked for now refuses the link.
    assert!(artifacts::private_copy(&brain, A, "walkthrough.md", &dest).is_err());
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "# the checked file");

    // An ancestor replaced by a link refuses too.
    std::fs::remove_file(dir.join("walkthrough.md")).unwrap();
    std::fs::write(dir.join("walkthrough.md"), "# again").unwrap();
    std::fs::rename(&dir, root.path().join("moved")).unwrap();
    symlink(root.path().join("moved"), &dir).unwrap();
    assert!(artifacts::private_copy(&brain, A, "walkthrough.md", &dest).is_err());

    // A second copy replaces the first whole.
    std::fs::remove_file(&dir).unwrap();
    std::fs::rename(root.path().join("moved"), &dir).unwrap();
    std::fs::write(dir.join("walkthrough.md"), "# revised").unwrap();
    let again = artifacts::private_copy(&brain, A, "walkthrough.md", &dest).unwrap();
    assert_eq!(std::fs::read_to_string(&again).unwrap(), "# revised");
    let left: Vec<_> = std::fs::read_dir(dest.join(A)).unwrap().flatten().collect();
    assert_eq!(left.len(), 1, "no temporary file left behind");

    for (lead, name) in [("..", "walkthrough.md"), (A, "../x.md"), (A, "a.txt")] {
        assert!(artifacts::private_copy(&brain, lead, name, &dest).is_err(), "{lead} {name}");
    }
}
