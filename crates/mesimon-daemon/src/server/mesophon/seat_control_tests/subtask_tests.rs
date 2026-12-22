use super::*;
use crate::server::queued_person_push_tests::worker_ticket;
use mesimon_core::summary::Subtasks;
use ulid::Ulid;

fn connect(b: &mut Bed, enabled: bool) -> Channel {
    b.d.control_peer(
        b.peer.clone(),
        b.phone.id(),
        "Phone".into(),
        b.phone.public(),
        None,
        ObjectId::random(),
    );
    let welcome = b
        .wires
        .try_iter()
        .find_map(|w| match w {
            Wire::Welcome { welcome, .. } => Some(welcome),
            _ => None,
        })
        .expect("paired browser welcomed");
    let (channel, hello) = Channel::client(&welcome, &b.phone).unwrap();
    let Answer { reply: Reply::Ready { features, .. }, .. } =
        serde_json::from_value(hello).unwrap()
    else {
        panic!()
    };
    assert_eq!(features.iter().any(|f| f == "summary_subtasks"), enabled);
    channel
}

#[test]
fn disabled_subtasks_are_absent_from_the_phone_handshake() {
    let mut b = bed(&[]);
    b.d.subtasks.mode = Subtasks::Off;
    let _ = connect(&mut b, false);
}

#[test]
fn paired_notes_fit_the_existing_channel_and_joined_boards_keep_archive_privacy() {
    let mut b = bed(&[]);
    let mut remote = connect(&mut b, true);
    let story = Ulid::new();
    let child = Ulid::new();
    let state = b.d.team_state_for_test().take();
    b.d.board.tickets.push(worker_ticket(story, "TODO", "a0"));
    let mut t = worker_ticket(child, "REVIEW", "a1");
    t.short_key = "T-2".into();
    t.title = "private-title".into();
    b.d.board.tickets.push(t);
    let text = format!("# Summary\n{}", "- [ ] T-2\n".repeat(300));
    assert!(matches!(
        b.d.write_note(story, None, text, None, &Principal::Local),
        Response::NoteWritten { .. }
    ));
    assert!(matches!(b.d.archive_ticket(child, &Principal::Local), Response::Ok));
    *b.d.team_state_for_test() = state;
    b.d.control.dirty = false;
    b.d.settle_subtasks(&b.rx);
    assert!(b.d.control.dirty, "an early live Notes read gets refreshed");
    let by = Principal::Paired { grant: b.grant.to_hex(), device: b.phone.id().to_hex() };
    let reply = b.d.control_notes(&by, &story.to_string());
    let Reply::Notes { subtasks, .. } = &reply else { panic!() };
    assert!(!subtasks.is_empty() && subtasks.len() < 128);
    assert!(subtasks.iter().all(|row| row.archived && row.done == Some(true)));
    let id = b.d.control.peers[&b.peer].floor;
    b.d.control_command(
        &b.peer,
        api::Command {
            id,
            operation: None,
            incarnation: b.d.control.incarnation.to_hex(),
            request: api::Request::Notes { ticket: story.to_string() },
        },
    );
    assert!(!b.d.control.receipts.get(&b.grant).is_some_and(|held| held.contains_key(&id)));
    let wire = serde_json::to_vec(&b.wires.try_recv().unwrap()).unwrap();
    assert!(wire.len() < control::MAX_BYTES);
    assert!(!String::from_utf8_lossy(&wire).contains("private-title"));
    let Wire::Packet { record, .. } = serde_json::from_slice(&wire).unwrap() else { panic!() };
    let opened = remote.open(&record).unwrap();
    assert_eq!(opened["reply"]["subtasks"][0]["title"], "private-title");
    assert!(measure(&opened["reply"]).unwrap() <= ANSWER_MAX_BYTES);

    for role in [Role::Contributor, Role::Viewer] {
        b.d.team_state_for_test().as_mut().unwrap().role = role.word().into();
        let restricted = b.d.control_notes(&by, &story.to_string());
        assert!(!serde_json::to_string(&restricted).unwrap().contains("private-title"));
        let Reply::Notes { subtasks, .. } = restricted else { panic!() };
        assert_eq!(subtasks.len(), 128);
        assert!(subtasks
            .iter()
            .all(|s| s.state == api::SubtaskState::Unavailable && s.done.is_none()));
    }
}
