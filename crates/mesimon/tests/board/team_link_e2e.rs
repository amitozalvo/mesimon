//! "Link my computer" (T-1612) end to end: real daemons, each with its own
//! home and so its own device, over the fake relay's Teams wire.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::team_rig::git;
use super::team_rig::*;
use crate::common::*;
use mesimon_core::board::ExecutionPolicy;
use mesimon_core::command::{Command, Response};
use mesimon_core::team::{SharedMember, SharedMembers, SharedObject, MEMBERS_OBJECT};
use mesimon_daemon::team::device::DeviceFile;
use mesimon_team::crypto::{self, BoardKey, DeviceKeys, ObjectId, OperationId, RecordScope};
use mesimon_team::wire::{ErrorCode, Request};
use std::fs;
use std::time::Duration;

#[test]
fn link_ceremony_and_pending_standing_e2e() {
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("team-link");
    let origin = repository(&rig.dir().join("studio"), "root");
    let mut a = rig.mac("Studio", origin.clone());
    share(&mut a);
    let ticket = a.client.create_ticket("from the studio");
    settled(&mut a);
    let board =
        mesimon_team::crypto::BoardId::parse(&team(&mut a.client).board.unwrap().board).unwrap();

    // A ticket's worktree is refused before the relay hears of the claim.
    let laptop_repo = clone(&origin, &rig.dir().join("laptop"));
    let mut b = rig.mac("Laptop", laptop_repo.clone());
    let wt = rig.dir().join("laptop-wt");
    git(&laptop_repo, &["worktree", "add", "-q", "-b", "msmn/T-1", wt.to_str().unwrap()]);
    let mut worktree = rig.mac("Laptop", wt);
    let code = mint(&mut a);
    ok(worktree
        .client
        .request(Command::TeamClaimLink { code: code.clone(), allow_empty_repo: false }));
    wait_until(LONG, "the worktree refused", || {
        team(&mut worktree.client).error.is_some_and(|e| e.contains("worktree"))
    });
    assert!(team(&mut worktree.client).board.is_none());
    assert!(!rig.frames().contains("claim_link"), "refused before any claim");
    rig.stop(worktree);

    // Another repository: linked, then left before the board is written.
    let stranger = repository(&rig.dir().join("stranger"), "another history");
    let mut c = rig.mac("Stranger", stranger.clone());
    let c_id = claim(&mut a, &mut c, &code);
    ok(a.client.request(Command::TeamConfirmLink { device: c_id.clone() }));
    wait_until(LONG, "the stranger refuses the board", || {
        let t = team(&mut c.client);
        t.board.is_none() && t.error.is_some_and(|e| e.contains("not the board's repository"))
    });
    assert!(c.client.board().tickets.is_empty());
    assert!(fs::read_dir(stranger.join(".mesimon/board/tickets"))
        .map_or(true, |mut d| d.next().is_none()));

    // The laptop: a clone. While pending it reads and writes nothing.
    let code = mint(&mut a);
    let b_id = claim(&mut a, &mut b, &code);
    let (relay, credential) = relay_as(&rig, &b);
    let a_id = device_id(&mut a);
    let object = ObjectId::random();
    let record = crypto::SealedRecord {
        epoch: 0,
        author: mesimon_team::crypto::DeviceId::parse(&b_id).unwrap(),
        nonce: [0; 24],
        ciphertext: Vec::new(),
        signature: [0; 64],
    };
    for request in [
        Request::Put { board, operation: OperationId::random(), object, expected: None, record },
        Request::Unshare { board },
        Request::Revoke { board, device: mesimon_team::crypto::DeviceId::parse(&a_id).unwrap() },
    ] {
        let word = request.word();
        assert_eq!(relay.call(Some(&credential), request).err(), Some(ErrorCode::Denied), "{word}");
    }
    // A waiting claim keeps its header across a restart.
    let b = rig.stop(b);
    let mut b = rig.start(b.name, b.home.clone(), b.repo.clone());
    let Response::Board { notices, .. } = b.client.request(Command::Snapshot) else { panic!() };
    assert!(notices.iter().any(|n| n.kind == "team_link" && n.text.contains("waiting")));
    // A seat-plane object the relay withholds from a pending claimer, at a
    // sequence below the head: the laptop must still be served it once it
    // is an owner (it reads it as a record it cannot open).
    let (studio_relay, studio_credential) = relay_as(&rig, &a);
    let doc = ObjectId(mesimon_core::team::SEAT_CROWN_DOC_OBJECT);
    // At the epoch the studio holds now: it rotated when the stranger left.
    let mut placed = false;
    for _ in 0..40 {
        let epoch = rig.state(&a).current_epoch().unwrap();
        let withheld = crypto::SealedRecord {
            epoch,
            author: mesimon_team::crypto::DeviceId::parse(&a_id).unwrap(),
            nonce: [0; 24],
            ciphertext: vec![0; 16],
            signature: [0; 64],
        };
        let put = Request::Put {
            board,
            operation: OperationId::random(),
            object: doc,
            expected: None,
            record: withheld,
        };
        match studio_relay.call(Some(&studio_credential), put) {
            Ok(_) => {
                placed = true;
                break;
            }
            Err(ErrorCode::StaleEpoch | ErrorCode::RotationRequired) => {
                std::thread::sleep(Duration::from_millis(250))
            }
            Err(code) => panic!("put: {code:?}"),
        }
    }
    assert!(placed);
    a.client.create_ticket("after the seat-plane record");
    settled(&mut a);
    ok(a.client.request(Command::TeamConfirmLink { device: b_id.clone() }));
    wait_until(LONG, "the laptop is linked", || linked(&mut b));
    wait_until(LONG, "the laptop opens the board", || {
        titles(&mut b).contains(&"from the studio".to_string())
    });
    assert_ne!(a_id, b_id);
    wait_until(LONG, "the withheld seat-plane record reaches the laptop", || {
        rig.state(&b).rejected_heads.contains_key(&doc.to_hex())
    });
    let opened = b.client.board().tickets.into_iter().find(|t| t.id == ticket).unwrap();
    assert_eq!(opened.execution_policy, ExecutionPolicy::LocalAutomation, "the person's own seat");
    let seat = rig.state(&b);
    assert!(seat.is_attested_same_seat(&mesimon_team::crypto::DeviceId::parse(&a_id).unwrap()));
    assert!(!seat.content_only);
    // Not one character of either code crossed the wire.
    let frames = rig.frames();
    for code in [&code] {
        assert!(!frames.contains(code.as_str()));
        let letters: String = code["LINK-".len()..].chars().filter(|c| *c != '-').collect();
        assert!(!frames.contains(&letters));
        for group in code.split('-').skip(1).collect::<Vec<_>>().windows(2) {
            assert!(!frames.contains(&format!("{}-{}", group[0], group[1])));
        }
    }

    // The seat holds three: Studio, Stranger (still in the seat), Laptop.
    // A fourth is refused until one is released.
    let desk = clone(&origin, &rig.dir().join("desk"));
    let mut d = rig.mac("Desk", desk);
    let code = mint(&mut a);
    let d_id = claim(&mut a, &mut d, &code);
    ok(a.client.request(Command::TeamConfirmLink { device: d_id.clone() }));
    wait_until(LONG, "the fourth computer refused", || {
        team(&mut a.client).error.is_some_and(|e| e.contains("as many computers as it can"))
    });
    assert!(!linked(&mut d));
    wait_until(LONG, "the seat listed", || {
        team(&mut a.client).board.is_some_and(|b| b.seat_devices.len() == 3)
    });
    ok(a.client.request(Command::TeamReleaseSeatDevice { device: c_id.clone() }));
    wait_until(LONG, "a place freed", || {
        team(&mut a.client).board.is_some_and(|b| b.seat_devices.len() == 2)
    });
    wait_until(LONG, "the claim still shown", || {
        team(&mut a.client).board.is_some_and(|b| b.pending_links.iter().any(|p| p.device == d_id))
    });
    ok(a.client.request(Command::TeamConfirmLink { device: d_id }));
    wait_until(LONG, "the desk is linked", || linked(&mut d));
    wait_until(LONG, "the desk opens the board", || {
        titles(&mut d).contains(&"from the studio".to_string())
    });
    // An edit on the laptop reaches the studio: co-owners write.
    b.client.create_ticket("from the laptop");
    wait_until(LONG, "the studio has the laptop's ticket", || {
        titles(&mut a).contains(&"from the laptop".to_string())
    });
    // The stranger that left was revoked by the studio on its own: its
    // certificate no longer counts.
    let stranger_id = mesimon_team::crypto::DeviceId::parse(&c_id).unwrap();
    assert!(rig.state(&a).revoked_devices().contains(&stranger_id));
    // Signing out frees the computer's place in the seat.
    ok(d.client.request(Command::TeamSignOut));
    wait_until(LONG, "the desk's place freed", || {
        ok(a.client.request(Command::TeamRefresh));
        team(&mut a.client).board.is_some_and(|b| b.seat_devices.len() == 2)
    });
}

#[test]
fn cold_join_and_offline_contributor_tentative_catchup_e2e() {
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("team-cold-link");
    let origin = repository(&rig.dir().join("studio"), "root");
    let mut a = rig.mac("Studio", origin.clone());
    share(&mut a);
    a.client.create_ticket("before the loss");
    settled(&mut a);
    let board_hex = team(&mut a.client).board.unwrap().board;

    // Kai, a contributor, joins and reads the board, then goes away.
    ok(a.client.request(Command::MintInvite { role: "contributor".into() }));
    let mut invite = None;
    wait_until(LONG, "an invite", || {
        invite = team(&mut a.client).board.and_then(|b| b.invite);
        invite.is_some()
    });
    let kai_base = rig.dir().join("kai");
    fs::create_dir_all(&kai_base).unwrap();
    let mut kai = rig.mac("Kai", kai_base);
    // The joined board's root, registered with the fixture before the join
    // makes its state directory.
    let joined = kai.home.join(".local/state/mesimon/team/boards").join(&board_hex);
    fs::create_dir_all(&joined).unwrap();
    fs::set_permissions(&joined, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    rig.paths(&kai.home, &joined);
    ok(kai.client.request(Command::JoinBoard { code: invite.unwrap() }));
    let mut root = None;
    wait_until(LONG, "Kai joins", || {
        root = team(&mut kai.client).boards.into_iter().find_map(|b| b.root);
        root.is_some()
    });
    let kai_home = kai.home.clone();
    rig.stop(kai);
    let mut kai = rig.start("Kai", kai_home, root.unwrap());
    wait_until(LONG, "Kai reads the board", || {
        titles(&mut kai).contains(&"before the loss".to_string())
    });
    let kai = rig.stop(kai);

    // The laptop links while Kai is away; then the studio is lost.
    let mut b = rig.mac("Laptop", clone(&origin, &rig.dir().join("laptop")));
    let code = mint(&mut a);
    let b_id = claim(&mut a, &mut b, &code);
    ok(a.client.request(Command::TeamConfirmLink { device: b_id }));
    wait_until(LONG, "the laptop is linked", || linked(&mut b));
    wait_until(LONG, "the laptop opens the board", || {
        titles(&mut b).contains(&"before the loss".to_string())
    });
    settled(&mut a);
    let a_id = device_id(&mut a);
    let a = rig.stop(a);

    // The laptop revokes it. The rotation's board key lands; the vault
    // with the new seat key cannot, and the laptop stops mid-rotation.
    let gate = rig.dir().join("vault-unavailable");
    fs::write(&gate, "").unwrap();
    ok(b.client.request(Command::RevokeMember { device: a_id.clone() }));
    wait_until(LONG, "the board key rotated, the seat key staged", || {
        let s = rig.state(&b);
        s.key(1).is_some() && s.pending_seat_key.is_some() && s.seat_key(1).is_none()
    });
    let b = rig.stop(b);
    fs::remove_file(&gate).unwrap();
    let mut b = rig.start(b.name, b.home.clone(), b.repo.clone());
    wait_until(LONG, "the staged seat key is the epoch's after the restart", || {
        let s = rig.state(&b);
        s.seat_key(1).is_some() && s.pending_seat_key.is_none()
    });
    let revoked = mesimon_team::crypto::DeviceId::parse(&a_id).unwrap();
    assert!(rig.state(&b).revoked_devices().contains(&revoked));
    drop(a);

    // A third computer links from the laptop alone: anchored to it.
    let mut c = rig.mac("Desk", clone(&origin, &rig.dir().join("desk")));
    let code = mint(&mut b);
    let c_id = claim(&mut b, &mut c, &code);
    ok(b.client.request(Command::TeamConfirmLink { device: c_id.clone() }));
    wait_until(LONG, "the desk is linked", || linked(&mut c));
    wait_until(LONG, "the desk opens the board", || {
        titles(&mut c).contains(&"before the loss".to_string())
    });
    wait_until(LONG, "the desk holds the seat's keys", || {
        let (bs, cs) = (rig.state(&b), rig.state(&c));
        cs.seat_key(1).is_some()
            && cs.seat_key(1) == bs.seat_key(1)
            && cs.seat_key(0) == bs.seat_key(0)
    });
    let desk = rig.state(&c);
    let b_dev = mesimon_team::crypto::DeviceId::parse(&device_id(&mut b)).unwrap();
    assert!(desk.is_attested_same_seat(&b_dev));
    assert!(!desk.is_seat_owner(&revoked));
    b.client.create_ticket("after the loss");
    settled(&mut b);

    // Kai comes back: the next key is from a computer Kai never saw.
    let mut kai = rig.start("Kai", kai.home.clone(), kai.repo.clone());
    wait_until(LONG, "Kai catches up through the chain", || {
        titles(&mut kai).contains(&"after the loss".to_string())
    });
    let k = rig.state(&kai);
    assert!(k.key(1).is_some());
    let owners: Vec<String> = k.trust_anchors.keys().cloned().collect();
    let mut expected = vec![b_dev.to_hex(), c_id.clone()];
    expected.sort();
    assert_eq!(owners, expected, "the lost studio is no anchor of Kai's now");

    // A relay that lies: a stranger with a key for Kai and a directory that
    // names itself owner, chained to nothing Kai trusts. Nothing changes.
    let kai_keys = DeviceFile::load(&kai.home.join(".local/state/mesimon/team/device.toml"))
        .unwrap()
        .unwrap()
        .keys()
        .unwrap();
    let rogue = DeviceKeys::generate();
    let board = mesimon_team::crypto::BoardId::parse(&board_hex).unwrap();
    let key = BoardKey::generate();
    let revision = k.membership_revision + 1;
    let member = |keys: &DeviceKeys, role: &str| SharedMember {
        device: keys.id().to_hex(),
        sign: mesimon_team::hex::encode(&keys.public().sign),
        kex: mesimon_team::hex::encode(&keys.public().kex),
        display_name: "Rogue".into(),
        role: role.into(),
        active: true,
    };
    let body = mesimon_core::team::RecordBody::new(SharedObject::Members(SharedMembers {
        members: vec![member(&rogue, "owner"), member(&kai_keys, "contributor")],
        ..Default::default()
    }));
    let object = ObjectId(MEMBERS_OBJECT);
    let sealed = crypto::seal(
        &key,
        2,
        RecordScope { board, object, revision },
        &rogue,
        &serde_json::to_vec(&body).unwrap(),
    )
    .unwrap();
    let inject = serde_json::json!({
        "board": board_hex,
        "epoch": 2,
        "members": [{
            "device": rogue.id().to_hex(),
            "public": rogue.public(),
            "display_name": "Rogue",
            "role": "owner",
        }],
        "keys": [crypto::wrap(&key, 2, board, &rogue, &kai_keys.public())],
        "records": [{ "object": object.to_hex(), "revision": revision, "record": sealed }],
    });
    let before = rig.state(&kai);
    let log = rig.paths(&kai.home, &kai.repo).activity_log();
    fs::write(rig.dir().join("inject.json"), serde_json::to_vec(&inject).unwrap()).unwrap();
    wait_until(LONG, "Kai refuses the stranger's key", || {
        fs::read_to_string(&log).is_ok_and(|l| l.contains("team_seat_refused"))
    });
    let after = rig.state(&kai);
    assert!(after.key(2).is_none());
    assert_eq!(after.keys, before.keys);
    assert_eq!(after.trust_anchors, before.trust_anchors);
    assert_eq!(after.verified_owners, before.verified_owners);
    assert_eq!(after.verified_members, before.verified_members);
    assert_eq!(after.membership_revision, before.membership_revision);
    assert!(titles(&mut kai).contains(&"after the loss".to_string()));
}

#[test]
fn a_co_owner_links_and_invites_while_the_genesis_owner_stays_e2e() {
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("team-co-owner");
    let origin = repository(&rig.dir().join("studio"), "root");
    let mut a = rig.mac("Studio", origin.clone());
    share(&mut a);
    a.client.create_ticket("from the studio");
    settled(&mut a);
    let board_hex = team(&mut a.client).board.unwrap().board;
    let mut b = rig.mac("Laptop", clone(&origin, &rig.dir().join("laptop")));
    let code = mint(&mut a);
    let b_id = claim(&mut a, &mut b, &code);
    ok(a.client.request(Command::TeamConfirmLink { device: b_id.clone() }));
    wait_until(LONG, "the laptop is linked", || linked(&mut b));
    wait_until(LONG, "the laptop opens the board", || {
        titles(&mut b).contains(&"from the studio".to_string())
    });

    // The laptop links the desk; the studio stays active. The desk trusts
    // the laptop alone and verifies the studio through the chain.
    let mut c = rig.mac("Desk", clone(&origin, &rig.dir().join("desk")));
    let code = mint(&mut b);
    let c_id = claim(&mut b, &mut c, &code);
    ok(b.client.request(Command::TeamConfirmLink { device: c_id.clone() }));
    wait_until(LONG, "the desk is linked", || linked(&mut c));
    wait_until(LONG, "the desk opens the board", || {
        titles(&mut c).contains(&"from the studio".to_string())
    });
    let a_dev = mesimon_team::crypto::DeviceId::parse(&device_id(&mut a)).unwrap();
    let b_dev = mesimon_team::crypto::DeviceId::parse(&b_id).unwrap();
    let desk = rig.state(&c);
    assert!(desk.is_attested_same_seat(&a_dev) && desk.is_attested_same_seat(&b_dev));
    assert_eq!(desk.genesis_owner.as_deref(), Some(a_dev.to_hex().as_str()));

    // The laptop invites a teammate, who trusts the laptop and learns the
    // studio as the board's genesis owner from the directory.
    let mut m = join_from(&rig, &mut b, "Mira", &board_hex);
    wait_until(LONG, "Mira reads the board", || {
        titles(&mut m).contains(&"from the studio".to_string())
    });
    let mira = rig.state(&m);
    assert!(mira.is_seat_owner(&a_dev) && mira.is_seat_owner(&b_dev));
    assert_eq!(mira.genesis_owner.as_deref(), Some(a_dev.to_hex().as_str()), "not the inviter");

    // The studio's next edit reaches every one of them.
    a.client.create_ticket("after the links");
    for (who, mac) in [("desk", &mut c), ("Mira", &mut m), ("laptop", &mut b)] {
        wait_until(LONG, &format!("the {who} has the studio's edit"), || {
            titles(mac).contains(&"after the links".to_string())
        });
    }
}
