//! A paired phone's commands on a ticket whose merge is in hand (T-2045) wait
//! for it, as a client's do, and each is carried out once.
use super::super::merging::{tests::bed, Held};
use super::t1527_remote_awake_tests::{cmd, pair};
use super::*;

/// What the loop does with the held commands once the merge is over.
fn release(d: &mut Daemon) -> usize {
    let held = d.released_requests();
    let n = held.len();
    for h in held {
        let Held::Phone(peer, command) = h else { panic!("a client's") };
        d.phone_held(&peer, command);
    }
    n
}

fn words(name: &str, d: &Daemon, grant: &Grant, id: u64) -> Option<Reply> {
    let reply = d.control.receipts.get(&grant.id).and_then(|r| r.get(&id)).cloned();
    if let Some(Reply::Rejected { message }) = &reply {
        eprintln!("{name}: {message}");
    }
    reply
}

#[test]
fn a_phone_s_prompt_waits_for_the_merge_and_goes_once() {
    for pictured in [false, true] {
        let mut b = bed();
        let (_, grant, peer) = pair(&mut b.d);
        let (ticket, session) = (b.id.to_string(), b.worker.to_string());
        let (mut text, mut uploads) = ("from the phone".to_string(), vec![]);
        if pictured {
            let owner = crate::attachments::Owner::Grant(grant.id.to_hex());
            let file = mesimon_core::attachment::FileUpload { ticket: b.id, name: "a.txt".into() };
            let up = b.d.uploads.chunk(&owner, Some(file), None, 0, "aGVsbG8=", true).unwrap();
            text = format!("see ![a](mesimon-attachment:{up})");
            uploads.push(up.to_string());
        }
        let prompt = |queued| api::Request::Prompt {
            ticket: ticket.clone(),
            session: session.clone(),
            text: text.clone(),
            queued,
            tier: None,
            uploads: uploads.clone(),
        };
        let landed = b.landing();
        let command = cmd(&b.d, 1, prompt(true));
        b.d.control_command(&peer, command.clone());
        assert!(b.d.queued.is_empty() && b.d.owed.is_empty(), "nothing in the pane or behind it");
        assert!(words("held", &b.d, &grant, 1).is_none(), "and no answer yet");
        // A look at the ticket goes on, a second sending is the first, and a
        // question after it is not told it was never received.
        let detail = api::Request::Note { ticket: ticket.clone(), note: "01".into() };
        b.d.control_command(&peer, cmd(&b.d, 2, detail));
        assert!(words("read", &b.d, &grant, 2).is_some());
        b.d.control_command(&peer, command);
        b.d.control_command(
            &peer,
            cmd(&b.d, 3, api::Request::Status { command: Some(1), operation: None }),
        );
        assert!(words("status", &b.d, &grant, 3).is_none());

        b.hear_all(landed);
        assert_eq!(b.d.board.ticket(b.id).unwrap().column, "DONE");
        assert_eq!(release(&mut b.d), 2, "the prompt once, and the question");
        let said = words("sent", &b.d, &grant, 1);
        assert!(matches!(said, Some(Reply::Delivery { .. })), "{said:?}");
        let said = words("status", &b.d, &grant, 3);
        assert!(
            matches!(&said, Some(Reply::Delivery { status, .. }) if status != "unknown"),
            "{said:?}"
        );
        assert_eq!(b.d.queued.len() + b.d.owed.len(), 1);
    }
}

#[test]
fn a_phone_s_move_and_archive_wait_for_the_merge() {
    let mut b = bed();
    let (_, grant, peer) = pair(&mut b.d);
    let ticket = b.id.to_string();
    let other = b.d.board.crown.unwrap().to_string();
    let to = |ticket: &str| api::Request::Move {
        ticket: ticket.into(),
        column: "TODO".into(),
        before: None,
    };
    let landed = b.landing();
    b.d.control_command(&peer, cmd(&b.d, 1, to(&ticket)));
    let archive = api::Request::Archive { ticket: ticket.clone(), restore: false };
    b.d.control_command(&peer, cmd(&b.d, 2, archive));
    b.d.control_command(&peer, cmd(&b.d, 3, to(&other)));
    let card = b.d.board.ticket(b.id).unwrap();
    assert_eq!((card.column.as_str(), card.is_archived()), ("REVIEW", false));
    assert!(words("other", &b.d, &grant, 3).is_some(), "another ticket's goes on");
    b.hear_all(landed);
    assert_eq!(b.d.board.ticket(b.id).unwrap().column, "DONE", "the merge's own move first");
    assert_eq!(release(&mut b.d), 2);
    assert_eq!(b.d.board.ticket(b.id).unwrap().column, "TODO");
    assert!(
        words("move", &b.d, &grant, 1).is_some() && words("archive", &b.d, &grant, 2).is_some()
    );
}

/// The connection that sent it is gone: nobody is told, and nothing is done
/// for a phone that may have lost its grant.
#[test]
fn a_held_command_dies_with_its_connection() {
    let mut b = bed();
    let (_, _, peer) = pair(&mut b.d);
    let landed = b.landing();
    let to = api::Request::Move { ticket: b.id.to_string(), column: "TODO".into(), before: None };
    b.d.control_command(&peer, cmd(&b.d, 1, to));
    b.d.control.peers.clear();
    b.hear_all(landed);
    assert_eq!(release(&mut b.d), 1);
    assert_eq!(b.d.board.ticket(b.id).unwrap().column, "DONE");
}

/// A notice queued while a phone's words hold the seat back is with no
/// bridge, though one waits: its record does not say it left.
#[test]
fn a_notice_withheld_from_a_waiting_bridge_has_not_left() {
    let mut b = bed();
    let (_, grant, _) = pair(&mut b.d);
    b.notices();
    let landed = b.landing();
    let (tx, _rx) = std::sync::mpsc::channel();
    let _ = b.d.mod_park_reply(super::super::bridge::Park::Next { session: b.worker }, tx);
    let device = mesimon_team::crypto::DeviceKeys::generate().id();
    b.d.control.pending.insert(b.worker, Pending::new(grant.id, device, 7, b.id));
    b.d.control.retire_unknown = true;
    assert!(b.d.mod_waits(b.worker) && b.d.control_delivery_held(b.worker));
    b.hear(landed);
    assert!(b.d.owed[&b.worker].notice && !b.left());
    b.d.control.pending.clear();
    b.d.mod_hand_withheld();
    assert!(!b.d.mod_waits(b.worker) && b.left());
}
