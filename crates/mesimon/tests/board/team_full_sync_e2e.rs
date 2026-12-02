//! The shared plane (T-1619) end to end: canonical keys, the taint ratchet,
//! a singleton healed and an attachment synced, between real daemons, each
//! with its own home and device, over the fake relay's Teams wire.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::*;
use mesimon_core::attachment::{Attachment, FileType, Kind};
use mesimon_core::board::{ExecutionPolicy, SessionKind};
use mesimon_core::command::{Command, Response};
use mesimon_core::team::{
    provisional_key, RecordBody, SharedAttachmentChunk, SharedBoard, SharedObject, SharedTicket,
    TeamInfo, ATTACHMENT_CHUNK_BYTES, BOARD_OBJECT,
};
use mesimon_daemon::team::attachment_sync;
use mesimon_daemon::team::device::DeviceFile;
use mesimon_daemon::team::state::TeamState;
use mesimon_team::crypto::{self, BoardId, DeviceKeys, ObjectId, OperationId, RecordScope};
use mesimon_team::relay::{RelayClient, RelayEndpoint};
use mesimon_team::wire::Request;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const LONG: Duration = Duration::from_secs(30);

struct Mac {
    name: &'static str,
    home: PathBuf,
    repo: PathBuf,
    sock: PathBuf,
    client: TestClient,
    _daemon: support::TestProcess,
}

struct Rig {
    fixture: TestFixture,
    endpoint: String,
    paths: std::cell::RefCell<std::collections::HashMap<PathBuf, mesimon_daemon::Paths>>,
    _relay: support::TestProcess,
}

impl Rig {
    fn new(name: &str) -> Self {
        let fixture = TestFixture::new(name);
        fixture.set_env("MESIMON_NOTIFY", "off");
        fixture.set_env("MESIMON_SOUND", "off");
        fixture.set_env("MESIMON_TEAMS", "1");
        fixture.set_env("MESIMON_TEAM_SYNC_MS", "250");
        let root = fixture.dir.clone();
        let relay_py = root.join("fake_relay.py");
        fs::write(&relay_py, include_str!("../common/fake_relay.py")).unwrap();
        let relay = fixture.spawn(vec![
            "python3".into(),
            "-B".into(),
            relay_py.to_str().unwrap().into(),
            root.to_str().unwrap().into(),
        ]);
        let info_path = root.join("relay-info.json");
        wait_until(Duration::from_secs(10), "fake relay listening", || info_path.exists());
        let info: serde_json::Value =
            serde_json::from_slice(&fs::read(info_path).unwrap()).unwrap();
        let endpoint = format!(
            "127.0.0.1:{} {}",
            info["tls_port"].as_u64().unwrap(),
            info["pin"].as_str().unwrap()
        );
        Self { fixture, endpoint, paths: Default::default(), _relay: relay }
    }

    fn dir(&self) -> &Path {
        &self.fixture.dir
    }

    fn mac(&self, name: &'static str, repo: PathBuf) -> Mac {
        let home = self.dir().join(format!("home-{name}"));
        fs::create_dir_all(&home).unwrap();
        let mut mac = self.start(name, home, repo);
        if !team(&mut mac.client).device.is_some_and(|d| d.registered) {
            ok(mac.client.request(Command::TeamSignIn {
                relay: self.endpoint.clone(),
                display_name: name.into(),
                code: Some("MSMN-TEST-MANY".into()),
            }));
        }
        wait_until(LONG, &format!("{name} signs in"), || {
            team(&mut mac.client).device.is_some_and(|d| d.registered)
        });
        mac
    }

    fn paths(&self, home: &Path, repo: &Path) -> mesimon_daemon::Paths {
        self.fixture.set_env("HOME", home);
        self.paths
            .borrow_mut()
            .entry(repo.to_path_buf())
            .or_insert_with(|| self.fixture.paths(repo))
            .clone()
    }

    fn start(&self, name: &'static str, home: PathBuf, repo: PathBuf) -> Mac {
        let sock = self.paths(&home, &repo).orch_sock();
        let daemon = self.fixture.daemon(&repo);
        let client = TestClient::connect(&sock);
        Mac { name, home, repo, sock, client, _daemon: daemon }
    }

    fn stop(&self, mut mac: Mac) -> Mac {
        assert!(matches!(mac.client.request(Command::Shutdown), Response::Ok));
        wait_until(LONG, &format!("{} stops", mac.name), || !mac.sock.exists());
        mac
    }

    fn state(&self, mac: &Mac) -> TeamState {
        TeamState::load(&self.paths(&mac.home, &mac.repo).team_file()).unwrap().unwrap()
    }

    fn frames(&self) -> String {
        fs::read_to_string(self.dir().join("relay-frames.log")).unwrap_or_default()
    }

    /// Records the relay serves as if `by` had put them: a relay that lies,
    /// or a teammate's computer writing what its daemon never would.
    fn inject(&self, board: BoardId, records: Vec<(ObjectId, u64, crypto::SealedRecord)>) {
        let records: Vec<serde_json::Value> = records
            .into_iter()
            .map(|(object, revision, record)| {
                serde_json::json!({ "object": object.to_hex(), "revision": revision, "record": record })
            })
            .collect();
        let inject = serde_json::json!({ "board": board.to_hex(), "records": records });
        let done = self.dir().join("inject.done");
        let _ = fs::remove_file(&done);
        fs::write(self.dir().join("inject.json"), serde_json::to_vec(&inject).unwrap()).unwrap();
        wait_until(LONG, "the relay serves the injected records", || done.exists());
    }
}

fn git(dir: &Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {args:?} in {}", dir.display());
}

fn repository(at: &Path) -> PathBuf {
    fs::create_dir_all(at).unwrap();
    git(at, &["init", "-q", "-b", "main"]);
    git(at, &["commit", "-q", "--allow-empty", "-m", "root"]);
    at.to_path_buf()
}

fn clone(from: &Path, to: &Path) -> PathBuf {
    git(from.parent().unwrap(), &["clone", "-q", from.to_str().unwrap(), to.to_str().unwrap()]);
    to.to_path_buf()
}

fn team(client: &mut TestClient) -> TeamInfo {
    let Response::Board { team, .. } = client.request(Command::Snapshot) else {
        panic!("expected a board snapshot");
    };
    team
}

fn ok(resp: Response) {
    assert!(matches!(resp, Response::Ok), "{resp:?}");
}

fn device_id(mac: &mut Mac) -> String {
    team(&mut mac.client).device.unwrap().device
}

fn board_of(mac: &mut Mac) -> BoardId {
    BoardId::parse(&team(&mut mac.client).board.unwrap().board).unwrap()
}

fn share(mac: &mut Mac) {
    ok(mac.client.request(Command::ShareBoard { notes: true }));
    wait_until(LONG, "the board shared", || {
        team(&mut mac.client)
            .board
            .is_some_and(|b| b.role == "owner" && b.sync.state == "synced" && b.sync.drafts == 0)
    });
}

fn settled(mac: &mut Mac) {
    wait_until(LONG, &format!("{}'s edits land", mac.name), || {
        team(&mut mac.client).board.is_some_and(|b| b.sync.drafts == 0)
    });
}

/// The laptop links to the studio's board and opens it.
fn link(a: &mut Mac, b: &mut Mac) {
    ok(a.client.request(Command::TeamMintLink));
    let mut code = None;
    wait_until(LONG, "a link code", || {
        code = team(&mut a.client).board.and_then(|b| b.link_code);
        code.is_some()
    });
    ok(b.client.request(Command::TeamClaimLink { code: code.unwrap(), allow_empty_repo: false }));
    let me = device_id(b);
    wait_until(LONG, "the claim shown", || {
        team(&mut a.client).board.is_some_and(|x| x.pending_links.iter().any(|p| p.device == me))
    });
    ok(a.client.request(Command::TeamConfirmLink { device: me }));
    wait_until(LONG, &format!("{} is linked", b.name), || {
        team(&mut b.client)
            .board
            .is_some_and(|x| x.role == "owner" && x.link_sas.is_none() && x.repository)
    });
}

/// A teammate joins from `inviter`'s invite, its joined board's daemon
/// running at the board's root.
fn join_from(rig: &Rig, inviter: &mut Mac, name: &'static str) -> Mac {
    let board_hex = team(&mut inviter.client).board.unwrap().board;
    ok(inviter.client.request(Command::MintInvite { role: "contributor".into() }));
    let mut invite = None;
    wait_until(LONG, "an invite", || {
        invite = team(&mut inviter.client).board.and_then(|b| b.invite);
        invite.is_some()
    });
    let base = rig.dir().join(name.to_lowercase());
    fs::create_dir_all(&base).unwrap();
    let mut joiner = rig.mac(name, base);
    let joined = joiner.home.join(".local/state/mesimon/team/boards").join(&board_hex);
    fs::create_dir_all(&joined).unwrap();
    fs::set_permissions(&joined, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    rig.paths(&joiner.home, &joined);
    ok(joiner.client.request(Command::JoinBoard { code: invite.unwrap() }));
    let mut root = None;
    wait_until(LONG, &format!("{name} joins"), || {
        root = team(&mut joiner.client).boards.into_iter().find_map(|b| b.root);
        root.is_some()
    });
    let home = joiner.home.clone();
    rig.stop(joiner);
    rig.start(name, home, root.unwrap())
}

fn key_of(mac: &mut Mac, id: ulid::Ulid) -> Option<String> {
    mac.client.board().tickets.into_iter().find(|t| t.id == id).map(|t| t.short_key)
}

fn policy_of(mac: &mut Mac, id: ulid::Ulid) -> Option<ExecutionPolicy> {
    mac.client.board().tickets.into_iter().find(|t| t.id == id).map(|t| t.execution_policy)
}

fn numbered(key: &Option<String>) -> bool {
    key.as_deref().is_some_and(|k| k.starts_with("T-"))
}

/// A computer's device keys, read off its home.
fn keys_of(mac: &Mac) -> DeviceKeys {
    DeviceFile::load(&mac.home.join(".local/state/mesimon/team/device.toml"))
        .unwrap()
        .unwrap()
        .keys()
        .unwrap()
}

/// A record `mac`'s device signs, under the board key it holds now.
fn sealed_by(
    rig: &Rig,
    mac: &Mac,
    board: BoardId,
    object: ObjectId,
    revision: u64,
    body: &RecordBody,
) -> crypto::SealedRecord {
    let state = rig.state(mac);
    let epoch = state.current_epoch().unwrap();
    crypto::seal(
        &state.key(epoch).unwrap(),
        epoch,
        RecordScope { board, object, revision },
        &keys_of(mac),
        &serde_json::to_vec(body).unwrap(),
    )
    .unwrap()
}

/// Put lines in the relay's log since `from` bytes that name `object`.
fn puts_of(rig: &Rig, from: usize, object: ObjectId) -> usize {
    let hex = format!("\"object\":\"{}\"", object.to_hex());
    rig.frames()[from..]
        .lines()
        .filter(|l| l.contains("\"kind\":\"put\"") && l.contains(&hex))
        .count()
}

#[test]
fn a_cross_computer_move_survives_concurrent_promotion_and_contributor_move() {
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("team-move");
    let origin = repository(&rig.dir().join("a"));
    let mut owners = [
        rig.mac("A", origin.clone()),
        rig.mac("B", clone(&origin, &rig.dir().join("b"))),
        rig.mac("C", clone(&origin, &rig.dir().join("c"))),
    ];
    // The creator is also the seat's lowest owner, so only it numbers its ticket.
    owners.sort_by_key(|mac| keys_of(mac).id().to_hex());
    let [mut a, mut b, mut c] = owners;
    share(&mut a);
    link(&mut a, &mut b);
    link(&mut a, &mut c);
    let mut t = join_from(&rig, &mut a, "Teammate");
    ok(a.client.request(Command::AddColumn { name: "Walkthrough".into(), after: None }));
    wait_until(LONG, "all computers have the manual column", || {
        [&mut b, &mut c, &mut t]
            .iter_mut()
            .all(|mac| mac.client.board().column("Walkthrough").is_some())
    });
    let hold = rig.dir().join(format!("hold-updates-{}", device_id(&mut a)));
    fs::write(&hold, []).unwrap();
    let create =
        |mac: &mut Mac, title: &str| match mac.client.request(Command::CreateTicketWithNote {
            title: title.into(),
            text: format!("Note for {title}"),
            column: "TODO".into(),
            workspace: None,
            tier: None,
            tags: vec![],
            uploads: vec![],
        }) {
            Response::Created { id, .. } => id,
            response => panic!("create ticket: {response:?}"),
        };
    let ticket = create(&mut a, "A's ticket");
    let object = ObjectId::from(ticket).to_hex();
    wait_until(LONG, "A has queued its number and B has the provisional ticket", || {
        rig.state(&a).outbox.iter().any(|o| {
            o.object == object
                && matches!(&o.body.object, SharedObject::Ticket(s) if s.canonical_key.is_some())
        }) && key_of(&mut b, ticket) == Some(provisional_key(ticket))
    });
    create(&mut b, "B's ticket");
    wait_until(LONG, "B has the note on A's ticket", || {
        b.client.board().ticket(ticket).is_some_and(|s| !s.notes.is_empty())
    });
    let note = b.client.board().ticket(ticket).unwrap().notes[0].clone();
    let theirs = create(&mut t, "T's ticket");
    for (mac, id) in [(&mut b, ticket), (&mut t, theirs)] {
        ok(mac.client.request(Command::MoveTicket {
            id,
            column: "Walkthrough".into(),
            before: None,
        }));
    }
    assert!(matches!(
        b.client.request(Command::WriteNote {
            ticket,
            note: Some(note.id),
            text: "Edited on B".into(),
            rev: Some(note.rev)
        }),
        Response::NoteWritten { .. }
    ));
    wait_until(LONG, "A pulls B's move while its own number is queued", || {
        let seen = rig.state(&c).revision(&object);
        c.client.board().ticket(ticket).is_some_and(|s| s.column == "Walkthrough")
            && seen.is_some_and(|r| r >= 2 && Some(r) == rig.state(&a).revision(&object))
    });
    fs::remove_file(hold).unwrap();
    let converged = |mac: &mut Mac| {
        let board = mac.client.board();
        board.ticket(ticket).is_some_and(|s| {
            s.column == "Walkthrough"
                && s.short_key.starts_with("T-")
                && s.notes.iter().any(|n| n.id == note.id && n.name == "Edited on B")
        }) && board.ticket(theirs).is_some_and(|s| s.column == "Walkthrough")
    };
    let objects = [ticket, theirs, note.id].map(|id| ObjectId::from(id).to_hex());
    wait_until(LONG, "both moves and the note edit settled on every computer", || {
        let head = rig.state(&a);
        [&mut a, &mut b, &mut c, &mut t].into_iter().all(|mac| {
            let state = rig.state(mac);
            converged(mac)
                && state.outbox.iter().all(|o| !objects.contains(&o.object))
                && objects.iter().all(|id| {
                    head.revision(id).is_some() && state.revision(id) == head.revision(id)
                })
        })
    });
    let b = rig.stop(b);
    let mut b = rig.start(b.name, b.home.clone(), b.repo.clone());
    assert!(converged(&mut b), "B reopened the moved tickets");
}

#[test]
fn zero_rekey_canonical_keys_e2e() {
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("team-keys");
    let origin = repository(&rig.dir().join("studio"));
    let mut a = rig.mac("Studio", origin.clone());
    share(&mut a);
    // Alone in the seat: a canonical key at once, no round trip.
    let first = a.client.create_ticket("first");
    assert_eq!(key_of(&mut a, first).as_deref(), Some("T-1"));
    settled(&mut a);

    // The laptop links: it reads the studio's number, never one of its own.
    let mut b = rig.mac("Laptop", clone(&origin, &rig.dir().join("laptop")));
    link(&mut a, &mut b);
    wait_until(LONG, "the laptop opens the board under its keys", || {
        key_of(&mut b, first).as_deref() == Some("T-1")
    });

    // Two owner computers create at once: each ticket is provisional, then
    // each gets its own number, the same on both computers.
    let on_a = a.client.create_ticket("from the studio");
    let on_b = b.client.create_ticket("from the laptop");
    assert_eq!(key_of(&mut a, on_a), Some(provisional_key(on_a)));
    assert_eq!(key_of(&mut b, on_b), Some(provisional_key(on_b)));
    let mut keys = Vec::new();
    wait_until(LONG, "both tickets numbered alike on both computers", || {
        keys = [on_a, on_b]
            .into_iter()
            .map(|id| (key_of(&mut a, id), key_of(&mut b, id)))
            .collect::<Vec<_>>();
        keys.iter().all(|(x, y)| numbered(x) && x == y)
    });
    assert_ne!(keys[0].0, keys[1].0, "distinct numbers");
    assert!(keys.iter().all(|(k, _)| k.as_deref() != Some("T-1")));

    // A start on a provisional key waits for its number and runs under it.
    let started = b.client.create_ticket("started at once");
    let provisional = provisional_key(started);
    assert_eq!(key_of(&mut b, started).as_deref(), Some(provisional.as_str()));
    let resp = b.client.request(Command::SpawnSession {
        ticket: started,
        kind: SessionKind::Bash,
        submit_prompt: false,
        plan: false,
    });
    assert!(matches!(resp, Response::Provisioning), "{resp:?}");
    let mut key = None;
    wait_until(LONG, "the start runs once the ticket is numbered", || {
        let board = b.client.board();
        key = board.tickets.iter().find(|t| t.id == started).map(|t| t.short_key.clone());
        numbered(&key) && board.sessions.iter().any(|s| s.ticket == started)
    });
    wait_until(LONG, "the studio has the same number", || key_of(&mut a, started) == key);

    // A teammate's ticket is provisional on their computer; the seat's
    // lowest owner numbers it, and every copy is renamed to that number.
    let mut kai = join_from(&rig, &mut a, "Kai");
    wait_until(LONG, "Kai reads the board under the seat's keys", || {
        key_of(&mut kai, first).as_deref() == Some("T-1")
    });
    let theirs = kai.client.create_ticket("from Kai");
    assert_eq!(key_of(&mut kai, theirs), Some(provisional_key(theirs)));
    let mut number = None;
    wait_until(LONG, "Kai's ticket numbered everywhere", || {
        number = key_of(&mut a, theirs);
        numbered(&number) && key_of(&mut b, theirs) == number && key_of(&mut kai, theirs) == number
    });

    // The started ticket's number never moves, across a restart too.
    let b = rig.stop(b);
    let mut b = rig.start(b.name, b.home.clone(), b.repo.clone());
    assert_eq!(key_of(&mut b, started), key);
    let all: Vec<String> = a.client.board().tickets.into_iter().map(|t| t.short_key).collect();
    let unique: std::collections::BTreeSet<&String> = all.iter().collect();
    assert_eq!(unique.len(), all.len(), "no number twice: {all:?}");
}

#[test]
fn taint_ratchet_complete_e2e() {
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("team-taint");
    let origin = repository(&rig.dir().join("studio"));
    let mut a = rig.mac("Studio", origin);
    share(&mut a);
    let renamed = a.client.create_ticket("renamed by Kai");
    let moved = a.client.create_ticket("moved by Kai");
    let noted = a.client.create_ticket("noted by Kai");
    let spoofed = a.client.create_ticket("spoofed by Kai");
    let kept = a.client.create_ticket("left alone");
    settled(&mut a);
    let board = board_of(&mut a);
    for id in [renamed, moved, noted, spoofed, kept] {
        assert_eq!(policy_of(&mut a, id), Some(ExecutionPolicy::LocalAutomation));
    }

    let mut kai = join_from(&rig, &mut a, "Kai");
    wait_until(LONG, "Kai reads the board", || key_of(&mut kai, kept).is_some());
    let start = rig.frames().len();
    // A teammate's edits, each of a different kind.
    ok(kai.client.request(Command::RenameTicket { id: renamed, title: "Kai's title".into() }));
    let column = kai.client.board().columns[1].name.clone();
    ok(kai.client.request(Command::MoveTicket { id: moved, column, before: None }));
    let note = kai.client.request(Command::WriteNote {
        ticket: noted,
        note: None,
        text: "a word from Kai".into(),
        rev: None,
    });
    assert!(!matches!(note, Response::Err { .. }), "{note:?}");
    let created = kai.client.create_ticket("Kai's own");
    settled(&mut kai);

    // A spoof no daemon writes: a teammate's ticket record that says it is
    // clean, put straight at the relay.
    let object = ObjectId::from(spoofed);
    let revision = rig.state(&a).cas_revision(&object.to_hex()).unwrap();
    let SharedObject::Ticket(clean) = serde_json::from_value::<SharedObject>(serde_json::json!({
        "kind": "ticket", "title": "clean, honest", "column": "TODO", "order": "a0",
        "created_at": "@1", "created_by": "member:Kai", "canonical_key": 4,
    }))
    .unwrap() else {
        panic!()
    };
    let body = RecordBody::new(SharedObject::Ticket(SharedTicket { tainted: false, ..clean }));
    let record = sealed_by(&rig, &kai, board, object, revision + 1, &body);
    let device =
        DeviceFile::load(&kai.home.join(".local/state/mesimon/team/device.toml")).unwrap().unwrap();
    let relay = RelayClient::new(RelayEndpoint::parse(&rig.endpoint).unwrap()).unwrap();
    relay
        .call(
            device.credential.as_ref(),
            Request::Put {
                board,
                operation: OperationId::random(),
                object,
                expected: Some(revision),
                record,
            },
        )
        .unwrap();

    for (what, id) in [
        ("renamed", renamed),
        ("moved", moved),
        ("noted", noted),
        ("spoofed", spoofed),
        ("created", created),
    ] {
        wait_until(LONG, &format!("the studio keeps the {what} ticket owner-only"), || {
            policy_of(&mut a, id) == Some(ExecutionPolicy::OwnerOnly)
        });
    }
    assert_eq!(policy_of(&mut a, kept), Some(ExecutionPolicy::LocalAutomation), "untouched");
    // The spoof is healed by the studio, once: the relay's record says
    // tainted again, and no one echoes it after.
    wait_until(LONG, "the studio puts the taint back", || {
        rig.state(&a).published_authority.get(&object.to_hex()).is_some_and(|(_, tainted)| *tainted)
            && rig.state(&a).published.get(&object.to_hex()).is_some_and(|p| p.by.is_none())
    });
    settled(&mut a);
    settled(&mut kai);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(puts_of(&rig, start, object), 2, "the spoof and one heal");
    // Kai's honest edit said tainted itself: one put, none from the studio.
    assert_eq!(puts_of(&rig, start, ObjectId::from(renamed)), 1);
    // For good: a restart keeps every one owner-only.
    let a = rig.stop(a);
    let mut a = rig.start(a.name, a.home.clone(), a.repo.clone());
    let state = rig.state(&a);
    for id in [renamed, moved, noted, spoofed, created] {
        assert!(state.tainted_tickets.contains(&id));
        assert_eq!(policy_of(&mut a, id), Some(ExecutionPolicy::OwnerOnly));
    }
}

#[test]
fn singleton_heal_and_attachment_frame_cap_e2e() {
    if !require_tmux() {
        return;
    }
    let rig = Rig::new("team-heal");
    let origin = repository(&rig.dir().join("studio"));
    let mut a = rig.mac("Studio", origin);
    share(&mut a);
    let ticket = a.client.create_ticket("with a big file");
    settled(&mut a);
    let board = board_of(&mut a);
    let mut kai = join_from(&rig, &mut a, "Kai");
    wait_until(LONG, "Kai reads the board", || key_of(&mut kai, ticket).is_some());

    // A teammate's head on the board record (an evil relay let it by): the
    // studio refuses it and puts its own over it.
    let object = ObjectId(BOARD_OBJECT);
    let hex = object.to_hex();
    let head = rig.state(&a).cas_revision(&hex).unwrap() + 1;
    let hijack = RecordBody::new(SharedObject::Board(SharedBoard {
        title: "hijacked".into(),
        next_key: 5_000,
        ..Default::default()
    }));
    let record = sealed_by(&rig, &kai, board, object, head, &hijack);
    rig.inject(board, vec![(object, head, record)]);
    wait_until(LONG, "the studio heals the board record", || {
        let s = rig.state(&a);
        s.revision(&hex).is_some_and(|r| r > head) && !s.rejected_heads.contains_key(&hex)
    });
    wait_until(LONG, "Kai reads the studio's record, not the hijack", || {
        rig.state(&kai).revision(&hex).is_some_and(|r| r > head)
    });
    assert_ne!(rig.state(&kai).title.as_deref(), Some("hijacked"));
    let next = a.client.create_ticket("after the hijack");
    assert_eq!(key_of(&mut a, next).as_deref(), Some("T-2"), "the counter never jumped");

    // A 10 MiB attachment: kept with the studio's ticket, named by a note.
    let key = key_of(&mut a, ticket).unwrap();
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let bytes: Vec<u8> = (0..mesimon_core::attachment::MAX_BYTES)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect();
    let meta = Attachment {
        id: ulid::Ulid::new(),
        kind: Kind::File { name: "dump.bin".into(), mime_type: FileType::Unknown },
        bytes: bytes.len(),
        width: 0,
        height: 0,
    };
    let dir = a.repo.join(format!(".mesimon/board/tickets/{key}/attachments"));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{}.bin", meta.id)), &bytes).unwrap();
    fs::write(dir.join(format!("{}.json", meta.id)), serde_json::to_vec(&meta).unwrap()).unwrap();
    // A chunk id the studio will use, squatted first by the teammate.
    let manifest = attachment_sync::manifest(&meta, &bytes);
    let sha = attachment_sync::read_manifest(&manifest).unwrap().sha256;
    let studio = keys_of(&a).id();
    let squat = attachment_sync::chunk_object(studio, &sha, 0);
    let junk = RecordBody::new(SharedObject::AttachmentChunk(SharedAttachmentChunk {
        manifest: manifest.sha256.clone(),
        index: 0,
        data: "00".repeat(ATTACHMENT_CHUNK_BYTES),
    }));
    let record = sealed_by(&rig, &kai, board, squat, 1, &junk);
    rig.inject(board, vec![(squat, 1, record)]);
    let text = format!("the dump: [dump.bin](mesimon-attachment:{})", meta.id);
    let wrote = a.client.request(Command::WriteNote { ticket, note: None, text, rev: None });
    assert!(!matches!(wrote, Response::Err { .. }), "{wrote:?}");

    let kai_key = key_of(&mut kai, ticket).unwrap();
    let kept = kai.repo.join(format!(".mesimon/board/tickets/{kai_key}/attachments"));
    wait_until(Duration::from_secs(180), "Kai has the whole file", || {
        kept.join(format!("{}.json", meta.id)).exists()
    });
    assert_eq!(fs::read(kept.join(format!("{}.bin", meta.id))).unwrap(), bytes);
    // Every chunk went before the note that names them, and no frame the
    // relay was sent came near the page budget.
    let note = a.client.board().tickets.into_iter().find(|t| t.id == ticket).unwrap().notes;
    let note = ObjectId::from(note.last().unwrap().id).to_hex();
    let frames = rig.frames();
    let puts: Vec<&str> = frames.lines().filter(|l| l.contains("\"kind\":\"put\"")).collect();
    let is_chunk = |l: &str| l.contains("\"object\":\"00000000000001");
    let last_chunk = puts.iter().rposition(|l| is_chunk(l)).unwrap();
    let first_note =
        puts.iter().position(|l| l.contains(&format!("\"object\":\"{note}\""))).unwrap();
    assert!(first_note > last_chunk, "the note went after every chunk");
    let chunks = mesimon_core::attachment::MAX_BYTES.div_ceil(ATTACHMENT_CHUNK_BYTES);
    let chunk_puts = puts.iter().filter(|l| is_chunk(l)).count();
    assert!(chunk_puts >= chunks, "{chunk_puts} chunk puts for {chunks} chunks");
    assert!(frames.lines().all(|l| l.len() < 3_670_016), "a frame past the page budget");

    // A teammate's own attachment: its chunks are creates the relay takes
    // from a contributor, and the studio keeps the file whole.
    let small: Vec<u8> = bytes[..3 * ATTACHMENT_CHUNK_BYTES + 11].to_vec();
    let theirs = Attachment { id: ulid::Ulid::new(), bytes: small.len(), ..meta.clone() };
    fs::write(kept.join(format!("{}.bin", theirs.id)), &small).unwrap();
    fs::write(kept.join(format!("{}.json", theirs.id)), serde_json::to_vec(&theirs).unwrap())
        .unwrap();
    let text = format!("from Kai: [dump.bin](mesimon-attachment:{})", theirs.id);
    let wrote = kai.client.request(Command::WriteNote { ticket, note: None, text, rev: None });
    assert!(!matches!(wrote, Response::Err { .. }), "{wrote:?}");
    wait_until(LONG, "the studio has Kai's file", || {
        dir.join(format!("{}.json", theirs.id)).exists()
    });
    assert_eq!(fs::read(dir.join(format!("{}.bin", theirs.id))).unwrap(), small);
    assert!(team(&mut kai.client).error.is_none());
}
