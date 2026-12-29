//! Boards that reach each other on one machine (T-733): the machine's
//! `links.toml`, the call to another board's daemon, and the two roads words
//! take between two crowns.
//!
//! The author ran several boards at once and carried asks from one crown to
//! the other by hand. Now a person links two boards (Settings → Crown →
//! Reaches boards), and the crown of either calls `ask_board` naming the
//! other. This daemon connects to that board's `orch.sock` — the same socket
//! its own TUI speaks to, keyed by the repository's canonical path
//! (`Paths::for_repo`) — and sends `PeerAsk` as `Principal::Peer { board }`.
//! The receiving daemon admits that one command, from a board the file pairs
//! with its own, and parks the words on its crown's card as the crown's own
//! asks are parked for a worker (`park_ask`): the queue sends them at the
//! crown's idle or into its running turn (T-1305, `crown_mid_turn`).
//! They go in through the board's `Board ask` template, which names the
//! asking board and its crown's ticket. The reply is the same tool back: a
//! board that holds an open ask from the other reads the next words it sends
//! there as the answer (`asks_in`/`asks_out`), and the receiving side reads
//! them as `got_reply` and renders the `Board reply` template.
//!
//! The writer authorizes the ask and keeps its reply; the socket wait runs
//! on a worker. A busy peer must not block this board, and two crowns asking
//! each other at once must remain able to receive each other's requests.
//!
//! The receiving writer answers only after it has sent the words on, which on
//! a loaded machine is several tmux forks of seconds each, or after whatever
//! it was doing first (T-2078). So each ask has an id, the receiving daemon
//! keeps what became of it (`Receipts`), and an asking daemon whose wait ran
//! out asks for that before it says the outcome is unknown.
//!
//! What the board shows rides the snapshot: `links` (the partners, by name
//! and path) and `board_touches` (what went where in the last ten seconds),
//! for the header's bolt and its lit word. The feed is the record.

use std::path::{Path, PathBuf};

use mesimon_core::boardlink::{self, Links};
use mesimon_core::command::{BoardTouch, LinkView, PeerAnswer, TouchAction};
use mesimon_core::prompts::AgentPrompt;

use super::*;

/// How long a board touch rides the snapshot: the header's lit word lasts
/// a few seconds, and a board opened after that reads nothing of it.
pub(super) const BOARD_TOUCH_MS: u64 = 10_000;

/// A unix connect to a local daemon: at once, or not at all.
const PEER_CONNECT_MS: u64 = 1_000;
/// How long the other daemon may take to answer one ask. With the settle
/// after it, inside the 20 s a `mesimon mcp` from before T-2078 waits.
const PEER_WAIT_MS: u64 = 15_000;
/// How long it may take to say what became of an ask it did not answer: a
/// read off its writer, so only a machine out of breath is slow at it.
const PEER_SETTLE_MS: u64 = 3_000;
/// Maximum concurrent asks queued to a single linked board (1 in-flight + 2
/// waiting), keeping total socket wait safely under the MCP read timeout
/// (`ANSWER_WAIT_SECS` in the `mesimon` crate's `mcp.rs`).
const MAX_PEER_CALLS_PER_BOARD: usize = 3;
/// How many settled asks `Receipts` keeps: the daemon that sent one asks
/// about it within seconds or never.
const SETTLED_KEPT: usize = 64;

/// A peer's command from anyone else.
pub(super) const PEERS_ALONE: &str = "a peer ask is another board's daemon's to send";
/// What an ask withdrawn by its own daemon is told, after the board's name.
const WITHDRAWN: &str = "was too busy to take the ask in time; the words went nowhere, and the \
                         ask can be made again";

pub(super) type MachineLinksCache = super::tiers::MachineFileCache<Links>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PeerFault {
    /// Clean non-delivery: zero bytes were written to the peer's socket.
    Refused(String),
    /// Bytes were written to the peer's socket before transport failed:
    /// the peer may have accepted the ask already.
    Ambiguous(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AmbiguousSend {
    pub(super) reason: String,
    pub(super) reply: bool,
    pub(super) words: u64,
    pub(super) at_ms: u64,
}

pub(super) struct Outgoing {
    seq: u64,
    in_flight: bool,
    session: uuid::Uuid,
    ticket: ulid::Ulid,
    other: String,
    name: String,
    crown_key: String,
    crown_title: String,
    text: String,
    sock: PathBuf,
    incoming: Option<u64>,
    pub reply: Option<Sender<ClientReply>>,
}

/// The words a peer ask carries, kept on the queue entry it became: the
/// asking board's name, and the crown's words before the template wrapped
/// them — what the card's line says.
#[derive(Debug, Clone)]
pub(super) struct FromBoard {
    pub(super) name: String,
    /// The asking board's root, which the header's touch names as the
    /// words go in (T-1486).
    pub(super) path: String,
    pub(super) words: String,
    /// The words answer an ask this board's crown made there (T-1162).
    pub(super) reply: bool,
    /// `Some` where the words are a connected assistant's and no board's
    /// (T-2062): `name` is the assistant's, `path` is empty, and this is
    /// what the words are bound to from the card to the crown's box.
    pub(super) assistant: Option<AssistantBind>,
}

/// What a connected assistant's words to the crown are bound to (T-2062),
/// read again as they are handed over: the grant they came under, the
/// operation, the crown's own session as it stood when they were taken,
/// and the handle the crown answers by. Words whose binding no longer
/// holds go nowhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct AssistantBind {
    pub(super) grant: mesimon_team::crypto::BoardId,
    pub(super) device: mesimon_team::crypto::DeviceId,
    pub(super) op: uuid::Uuid,
    pub(super) session: uuid::Uuid,
    pub(super) handle: String,
}

/// An assistant's words riding a wake that waits for its worktree (T-2062):
/// whose they are and what they were taken under, kept so the replay reads
/// all of it again and a wake queued once more is still the assistant's.
#[derive(Debug, Clone)]
pub(super) struct AssistantRide {
    pub(super) from: FromBoard,
    /// The wake is this ask's own. `false` once a person asked for the same
    /// wake: theirs goes on whatever becomes of the words.
    pub(super) own_wake: bool,
}

impl AssistantRide {
    /// The grant and operation of the ask these words are.
    pub(super) fn key(&self) -> Option<(mesimon_team::crypto::BoardId, uuid::Uuid)> {
        self.from.assistant.as_ref().map(|b| (b.grant, b.op))
    }
}

/// What became of the asks linked boards sent here (T-2078), by the asking
/// board and its id for the ask. Shared by the connections and the writer:
/// a settle is answered while the writer is busy with the very ask it is
/// about. This daemon life's alone: an ask it never read, one a daemon
/// before it may have delivered, has no entry and reads unknown.
#[derive(Default)]
pub(super) struct Receipts(std::sync::Mutex<Vec<(String, ulid::Ulid, Receipt)>>);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Receipt {
    /// Read off the socket; the writer has not come to it.
    Waiting,
    /// Its daemon stopped waiting before the writer came to it.
    Withdrawn,
    Settled(std::result::Result<PeerAnswer, String>),
}

impl Receipts {
    /// `f` on the ask's entry, under the one lock every step is taken in.
    fn with<T>(
        &self,
        board: &str,
        ask: ulid::Ulid,
        f: impl FnOnce(Option<&mut Receipt>) -> T,
    ) -> T {
        let mut all = self.0.lock().unwrap_or_else(|p| p.into_inner());
        f(all.iter_mut().find(|(b, a, _)| *a == ask && b == board).map(|(_, _, r)| r))
    }

    /// A connection read the ask, and hands it to the writer next. The
    /// oldest settled entries leave; one the writer still owes never does.
    pub(super) fn arrived(&self, board: &str, ask: ulid::Ulid) {
        let mut all = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let settled = |r: &Receipt| matches!(r, Receipt::Settled(_));
        if all.iter().filter(|(_, _, r)| settled(r)).count() >= SETTLED_KEPT {
            if let Some(i) = all.iter().position(|(_, _, r)| settled(r)) {
                all.remove(i);
            }
        }
        all.push((board.to_string(), ask, Receipt::Waiting));
    }

    /// The writer puts the words on the crown's card now: from here a settle
    /// reads `answer`. False where the ask was withdrawn, and then the words
    /// go nowhere.
    fn take(&self, board: &str, ask: ulid::Ulid, answer: PeerAnswer) -> bool {
        self.with(board, ask, |r| match r {
            Some(Receipt::Withdrawn) => false,
            Some(r) => {
                *r = Receipt::Settled(Ok(answer));
                true
            }
            None => true,
        })
    }

    /// The writer is done with the ask, and this is its answer.
    fn answered(&self, board: &str, ask: ulid::Ulid, response: &Response) {
        let outcome = match response {
            Response::PeerAsked(asked) => Ok(asked.clone()),
            Response::Err { message } => Err(message.clone()),
            _ => return,
        };
        self.with(board, ask, |r| {
            if let Some(r) = r {
                *r = Receipt::Settled(outcome);
            }
        });
    }

    /// `Command::SettlePeerAsk`: what became of it, withdrawing it where the
    /// writer has not come to it.
    pub(super) fn settle(&self, board: &str, ask: ulid::Ulid) -> Response {
        let (asked, refused) = self.with(board, ask, |r| match r {
            None => (None, None),
            Some(Receipt::Settled(Ok(asked))) => (Some(asked.clone()), None),
            Some(Receipt::Settled(Err(message))) => (None, Some(message.clone())),
            Some(r) => {
                *r = Receipt::Withdrawn;
                (None, Some(WITHDRAWN.to_string()))
            }
        });
        Response::PeerAskSettled { asked, refused }
    }
}

fn peer_wait_ms() -> u64 {
    std::env::var("MESIMON_PEER_WAIT_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&ms| ms > 0)
        .unwrap_or(PEER_WAIT_MS)
}

/// `call_peer_with`, and where the words went out with no answer back, what
/// that daemon says became of them (T-2078). `PeerFault::Ambiguous` is left
/// for a daemon that is gone, is another life of itself, or predates the
/// settle.
pub(super) fn call_peer(sock: &Path, env: &Envelope) -> std::result::Result<Response, PeerFault> {
    call_peer_within(sock, env, Duration::from_millis(peer_wait_ms()))
}

fn call_peer_within(
    sock: &Path,
    env: &Envelope,
    wait: Duration,
) -> std::result::Result<Response, PeerFault> {
    let connect = Some(Duration::from_millis(PEER_CONNECT_MS));
    let answer = call_peer_with(sock, env, connect, Some(wait));
    match (&answer, &env.command) {
        (Err(PeerFault::Ambiguous(_)), &Command::PeerAsk { ask: Some(ask), .. }) => {
            let settle = Envelope {
                principal: env.principal.clone(),
                command: Command::SettlePeerAsk { ask },
            };
            let wait = Some(Duration::from_millis(PEER_SETTLE_MS));
            match crate::oneshot::one_shot(sock, &settle, connect, wait) {
                Ok(Response::PeerAskSettled { asked: Some(asked), .. }) => {
                    Ok(Response::PeerAsked(asked))
                }
                Ok(Response::PeerAskSettled { refused: Some(message), .. }) => {
                    Ok(Response::Err { message })
                }
                _ => answer,
            }
        }
        _ => answer,
    }
}

/// One request to another board's daemon over its `orch.sock`: connect,
/// one line out, one line back. Pre-write failures return `PeerFault::Refused`;
/// failures after writing request bytes return `PeerFault::Ambiguous`.
pub(super) fn call_peer_with(
    sock: &Path,
    env: &Envelope,
    write: Option<Duration>,
    read: Option<Duration>,
) -> std::result::Result<Response, PeerFault> {
    use crate::oneshot::{one_shot, Fault};
    one_shot(sock, env, write, read).map_err(|fault| match fault {
        Fault::Connect(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            PeerFault::Refused(
                "is not open; a board opens when mesimon runs in its folder, and the ask can be \
                 made again then"
                    .to_string(),
            )
        }
        Fault::Connect(e) => PeerFault::Refused(format!("could not be reached: {e}")),
        Fault::Send(e) => PeerFault::Refused(format!("did not take the ask: {e}")),
        Fault::PartialSend(e) => {
            PeerFault::Ambiguous(format!("lost the connection while sending the ask: {e}"))
        }
        // The socket's own words for a read that ran out are an errno.
        Fault::Receive(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            PeerFault::Ambiguous("did not answer in time".into())
        }
        Fault::Receive(e) => {
            PeerFault::Ambiguous(format!("lost the connection before answering: {e}"))
        }
        Fault::Closed => PeerFault::Ambiguous("closed the connection without answering".into()),
        Fault::Unreadable(e) => {
            PeerFault::Ambiguous(format!("answered in words this build cannot read: {e}"))
        }
    })
}

impl Daemon {
    /// This repository's root as `links.toml` spells it: `Paths::for_repo`
    /// canonicalized it, so two boards agree on each other's name.
    pub(super) fn my_root(&self) -> String {
        self.paths.repo_root.to_string_lossy().into_owned()
    }

    /// Another board may have linked or unlinked this one (T-733): one
    /// `stat`, so what this command reads is current.
    pub(super) fn refresh_links(&mut self) {
        if self.links.refresh() {
            self.broadcast();
        }
    }

    /// The boards this one reaches, for the snapshot, `list_board` and the
    /// header: by name and path, in the file's order.
    pub(super) fn links_view(&self) -> Vec<LinkView> {
        let me = self.my_root();
        self.links
            .value
            .partners(&me)
            .into_iter()
            .map(|path| LinkView { name: boardlink::board_name(&path), path })
            .collect()
    }

    /// `Command::LinkBoard` (T-733): a person links this board with the one
    /// at `path`, for both. The path is taken as typed or picked and
    /// canonicalized here, so the pair is spelled as both daemons spell
    /// their roots.
    pub(super) fn link_board(&mut self, path: String) -> Response {
        let other = match std::fs::canonicalize(path.trim()) {
            Ok(p) => p.to_string_lossy().into_owned(),
            Err(e) => return Response::Err { message: format!("{}: {e}", path.trim()) },
        };
        let me = self.my_root();
        if other == me {
            return Response::Err { message: "a board does not reach itself".into() };
        }
        let mut links = self.links.value.clone();
        if !links.link(&me, &other) {
            return Response::Err {
                message: format!("{} is linked already", boardlink::board_name(&other)),
            };
        }
        if let Err(message) = self.links.save(links) {
            return Response::Err { message };
        }
        self.broadcast();
        Response::Ok
    }

    /// `Command::UnlinkBoard` (T-733): the pair comes off the file, for both
    /// boards. Words already on a crown's card stay where they are.
    pub(super) fn unlink_board(&mut self, path: String) -> Response {
        let other = std::fs::canonicalize(path.trim())
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| path.trim().to_string());
        let me = self.my_root();
        let mut links = self.links.value.clone();
        if !links.unlink(&me, &other) {
            return Response::Err {
                message: format!("{} is not linked", boardlink::board_name(&other)),
            };
        }
        if let Err(message) = self.links.save(links) {
            return Response::Err { message };
        }
        self.asks_in.remove(&other);
        self.asks_out.remove(&other);
        self.peer_ambiguous.remove(&other);
        self.broadcast();
        Response::Ok
    }

    /// `ask_board` (T-733), from the crown on `ticket`: find the board,
    /// carry the words to its daemon, and record what happened for the card,
    /// the header and the feed. Every refusal is in words the crown relays,
    /// and names the fix a person makes. Concurrent asks to the same linked
    /// board serialize in FIFO order so socket races cannot reorder them.
    pub(super) fn agent_ask_board(
        &mut self,
        session: uuid::Uuid,
        ticket: ulid::Ulid,
        board: String,
        text: String,
    ) -> Response {
        if !self.board.is_crowned(ticket) {
            return Response::Err { message: self.crown_refusal(ticket, "a linked board") };
        }
        let me = self.my_root();
        self.links.refresh();
        let other = match self.links.value.find(&me, &board) {
            Ok(p) => p,
            Err(message) => return Response::Err { message },
        };
        let name = boardlink::board_name(&other);
        // Sanitized by subtraction alone, as the person's own words are;
        // past the cap, refused with the count (T-896), never cut.
        let text = match mesimon_core::command::sanitize_prompt(&text) {
            Ok(Some(text)) => text,
            Ok(None) => return Response::Err { message: "nothing to send".into() },
            Err(why) => {
                return Response::Err {
                    message: format!(
                        "{why} ∙ words past it are a note on this board, and a shorter ask says so"
                    ),
                }
            }
        };
        // A shell line is a person's alone (T-876), on either board.
        if mesimon_core::road::is_shell(&text) {
            return Response::Err { message: mesimon_core::road::SHELL_LINE_REFUSED.into() };
        }
        let (crown_key, crown_title) = match self.board.ticket(ticket) {
            Some(t) => (t.short_key.clone(), t.title.clone()),
            None => return Response::Err { message: "no such ticket".into() },
        };
        let sock = match Paths::for_repo(Path::new(&other)) {
            Ok(p) => p.orch_sock(),
            Err(e) => return Response::Err { message: format!("{name}: {e}") },
        };
        let pending_to_other = self.peer_calls.values().filter(|c| c.other == other).count();
        if pending_to_other >= MAX_PEER_CALLS_PER_BOARD {
            return Response::Err {
                message: format!(
                    "{name} already has {pending_to_other} asks in flight; wait for one to finish \
                     before sending another"
                ),
            };
        }
        let id = ulid::Ulid::new();
        let seq = self.peer_seq;
        self.peer_seq = self.peer_seq.wrapping_add(1);
        let busy = self.peer_calls.values().any(|c| c.other == other && c.in_flight);
        let incoming = (!busy).then(|| self.asks_in.get(&other).copied()).flatten();
        self.peer_calls.insert(
            id,
            Outgoing {
                seq,
                in_flight: !busy,
                session,
                ticket,
                other,
                name,
                crown_key: crown_key.clone(),
                crown_title: crown_title.clone(),
                text: text.clone(),
                sock: sock.clone(),
                incoming,
                reply: None,
            },
        );
        self.peer_wait = Some(id);
        if !busy {
            let env = Envelope {
                principal: Principal::Peer { board: me },
                command: Command::PeerAsk { crown_key, crown_title, text, ask: Some(id) },
            };
            self.off_writer(move || Msg::PeerAnswered(id, Box::new(call_peer(&sock, &env))));
        }
        Response::Ok // the writer parks the actual reply
    }

    fn dispatch_next_peer_call(&mut self, other: &str) {
        loop {
            if self.peer_calls.values().any(|c| c.other == other && c.in_flight) {
                return;
            }
            let next_id = self
                .peer_calls
                .iter()
                .filter(|(_, c)| c.other == other && !c.in_flight)
                .min_by_key(|(_, c)| c.seq)
                .map(|(id, _)| *id);
            let Some(id) = next_id else { return };
            let me = self.my_root();
            self.links.refresh();
            let (session, ticket, name) = {
                let Some(call) = self.peer_calls.get(&id) else { return };
                (call.session, call.ticket, call.name.clone())
            };
            let invalid = if !self.board.is_crowned(ticket) {
                Some(self.crown_refusal(ticket, "a linked board"))
            } else if self.board.session(session).is_none() {
                Some("session is no longer active".to_string())
            } else if !self.links.value.linked(&me, other) {
                Some(format!("{name} is not linked"))
            } else {
                None
            };
            if let Some(message) = invalid {
                let Some(call) = self.peer_calls.remove(&id) else { continue };
                self.feed.board_outcome("agent", "ask_board", Some(call.ticket), "refused");
                if let Some(channel) = call.reply {
                    self.send_parked(channel, call.session, Response::Err { message });
                }
                continue;
            }
            let incoming = self.asks_in.get(other).copied();
            let current_ticket =
                self.board.ticket(ticket).map(|t| (t.short_key.clone(), t.title.clone()));
            let Some(call) = self.peer_calls.get_mut(&id) else { return };
            call.in_flight = true;
            call.incoming = incoming;
            if let Some((k, t)) = current_ticket {
                call.crown_key = k;
                call.crown_title = t;
            }
            let sock = call.sock.clone();
            let env = Envelope {
                principal: Principal::Peer { board: me },
                command: Command::PeerAsk {
                    crown_key: call.crown_key.clone(),
                    crown_title: call.crown_title.clone(),
                    text: call.text.clone(),
                    ask: Some(id),
                },
            };
            self.off_writer(move || Msg::PeerAnswered(id, Box::new(call_peer(&sock, &env))));
            return;
        }
    }

    pub(super) fn peer_answered(
        &mut self,
        id: ulid::Ulid,
        answer: std::result::Result<Response, PeerFault>,
    ) {
        let Some(call) = self.peer_calls.remove(&id) else { return };
        let Outgoing { session, ticket, other, name, text, incoming, reply: channel, .. } = call;
        enum Outcome {
            Confirmed(PeerAnswer),
            Refused(String),
            Ambiguous(String),
        }
        let outcome = match answer {
            Ok(Response::PeerAsked(asked)) => Outcome::Confirmed(asked),
            Ok(Response::Err { message }) => Outcome::Refused(message),
            Ok(_) => Outcome::Ambiguous("answered in words this build cannot read".to_string()),
            Err(PeerFault::Refused(why)) => Outcome::Refused(why),
            Err(PeerFault::Ambiguous(why)) => Outcome::Ambiguous(why),
        };
        let response = match outcome {
            Outcome::Refused(why) => {
                self.board_touched(&other, TouchAction::Refused, Some(why.clone()));
                self.feed.board_outcome("agent", "ask_board", Some(ticket), "refused");
                self.broadcast();
                Response::Err { message: format!("{name} {why}") }
            }
            Outcome::Ambiguous(why) => {
                let reply = incoming.is_some();
                self.peer_ambiguous.insert(
                    other.clone(),
                    AmbiguousSend {
                        reason: why.clone(),
                        reply,
                        words: mesimon_core::crownact::words_key(&text),
                        at_ms: now_ms(),
                    },
                );
                self.board_touched(&other, TouchAction::Uncertain, Some(why.clone()));
                self.feed.board_outcome("agent", "ask_board", Some(ticket), "unknown");
                self.broadcast();
                let detail = format!(
                    "the ask was written to {name} before the connection failed ({why}), so \
                     {name} may have queued or delivered it already; delivery is unknown, and \
                     resending blindly can duplicate work"
                );
                Response::AgentBoardAskUnknown { board: name, reply, reason: why, detail }
            }
            Outcome::Confirmed(asked) => {
                // Answering an ask that board made here is a reply; the
                // next words from there answer this one.
                // Whether these words answered an earlier ask was decided
                // when sent. An ask arriving during the socket wait is newer.
                let reply = incoming.is_some();
                self.peer_ambiguous.remove(&other);
                if incoming.is_some() && self.asks_in.get(&other).copied() == incoming {
                    self.asks_in.remove(&other);
                }
                if !reply {
                    self.asks_out.insert(other.clone(), now_ms());
                }
                self.board_touched(
                    &other,
                    if reply { TouchAction::Replied } else { TouchAction::Sent },
                    None,
                );
                self.crown_said(ticket, &format!("→ {name}: {text}"));
                let word = if reply {
                    mesimon_core::crownact::REPLIED_BOARD
                } else {
                    mesimon_core::crownact::ASKED_BOARD
                };
                let extra = super::ActExtra { detail: name.clone(), ..Default::default() };
                self.record_crown_act(ticket, ticket, word, now_ms(), extra);
                self.feed.board_outcome("agent", "ask_board", Some(ticket), asked.road.word());
                self.broadcast();
                Response::AgentAskedBoard { board: name, asked: PeerAnswer { reply, ..asked } }
            }
        };
        if let Some(channel) = channel {
            self.send_parked(channel, session, response);
        }
        self.dispatch_next_peer_call(&other);
    }

    /// `Command::PeerAsk` (T-733), from the daemon of `from`: the other
    /// crown's words, parked on this board's crown's card. Refused, in words
    /// the asking crown relays, where the two are not linked, this board has
    /// no crown or its crown no agent, its crown stands at a dialog, or a
    /// person's words are queued for it already. `ask` is that daemon's id
    /// for the words, under which it may ask again what became of them
    /// (T-2078).
    pub(super) fn peer_ask(
        &mut self,
        from: String,
        crown_key: String,
        crown_title: String,
        text: String,
        ask: Option<ulid::Ulid>,
    ) -> Response {
        let board = from.clone();
        let response = self.judge_peer_ask(from, crown_key, crown_title, text, ask);
        if let Some(ask) = ask {
            self.peer_receipts.answered(&board, ask, &response);
        }
        response
    }

    fn judge_peer_ask(
        &mut self,
        from: String,
        crown_key: String,
        crown_title: String,
        text: String,
        ask: Option<ulid::Ulid>,
    ) -> Response {
        let me = self.my_root();
        let my_name = boardlink::board_name(&me);
        // The board's name is a folder's: it reaches the crown's words,
        // the phone's rows and the TUI's only scrubbed (T-1872, Carbon B2).
        let from_name = mesimon_core::text::scrub_text(&boardlink::board_name(&from));
        self.links.refresh();
        if !self.links.value.linked(&me, &from) {
            return Response::Err {
                message: format!(
                    "{my_name} does not reach {from_name}; Settings → Crown → Reaches boards on \
                     either board links the two"
                ),
            };
        }
        let Some(crown) = self.board.crown_holder().map(|t| t.id) else {
            return Response::Err {
                message: format!("{my_name} has no crown; ^o on a ticket there crowns it"),
            };
        };
        let key = self.board.ticket(crown).map(|t| t.short_key.clone()).unwrap_or_default();
        let seat = self.seat_of(crown);
        if matches!(seat, QueuedSeat::Start(..)) {
            return Response::Err {
                message: format!(
                    "{my_name}'s crown {key} has no agent to read the words; a person starts one"
                ),
            };
        }
        if self.board.live_agent(crown).is_some_and(|rec| rec.observe_only()) {
            return Response::Err {
                message: format!("{my_name}'s crown's session is external; a person resumes it"),
            };
        }
        if self.board.live_agent(crown).is_some_and(|rec| {
            rec.state.question_stop()
                || rec.state == SessionState::RequiresAction { reason: Reason::Plan }
        }) {
            return Response::Err {
                message: format!(
                    "{my_name}'s crown {key} is waiting on its person at a question or a plan; \
                     the ask can be made again once it is answered"
                ),
            };
        }
        let text = match mesimon_core::command::sanitize_prompt(&text) {
            Ok(Some(text)) => text,
            Ok(None) => return Response::Err { message: "nothing to send".into() },
            Err(message) => return Response::Err { message },
        };
        // A shell line is a person's alone (T-876): refused here whatever
        // the asking daemon's build let through.
        if mesimon_core::road::is_shell(&text) {
            return Response::Err { message: mesimon_core::road::SHELL_LINE_REFUSED.into() };
        }
        if self
            .queued
            .iter()
            .any(|q| q.key() == SeatKey::primary(crown) && q.by.is_none() && q.from_board.is_none())
        {
            return Response::Err {
                message: format!(
                    "a person's words are queued for {my_name}'s crown {key} and go first; the \
                     ask can be made again once they have gone"
                ),
            };
        }
        // Answering an ask this board made there is a reply, said as one.
        // Only a confirmed outbound ask sets `asks_out`; an ambiguous send
        // does not guess whether an incoming message is a reply or a fresh ask.
        let reply = self.asks_out.contains_key(&from);
        let title = mesimon_core::text::scrub_text(&crown_title);
        let words = if reply {
            self.board
                .prompts
                .render(AgentPrompt::BoardReply, &[("board", &from_name), ("text", &text)])
        } else {
            self.board.prompts.render(
                AgentPrompt::BoardAsk,
                &[("board", &from_name), ("key", &crown_key), ("title", &title), ("text", &text)],
            )
        };
        let from_board = FromBoard {
            name: from_name.clone(),
            path: from.clone(),
            words: text.clone(),
            reply,
            assistant: None,
        };
        // On the card from here, whatever the send below takes: `queued` is
        // what a settle reads until the road is known. An ask its own daemon
        // stopped waiting for goes no further.
        let taken = PeerAnswer { road: AskRoad::Queued, crown: key.clone(), reply };
        if ask.is_some_and(|ask| !self.peer_receipts.take(&from, ask, taken)) {
            self.feed.board_outcome("peer", "board_ask_received", Some(crown), "withdrawn");
            return Response::Err { message: WITHDRAWN.into() };
        }
        if let Err(message) = self.park_peer_ask(crown, seat, words, from_board) {
            return Response::Err { message };
        }
        // Peer asks append, even behind a held head on this ticket.
        let held = self.queued.last().is_none_or(|q| q.held_for_person());
        let mut road = if held { AskRoad::HeldForPerson } else { AskRoad::Queued };
        if !held {
            self.drain_queue();
            // A crown mid-turn (T-1305): the queue would keep the words on
            // its card to the turn's end, where a person read them as theirs
            // to send. The board sends them into the running turn instead,
            // as `^y` there would, when no earlier peer ask or unacked paste
            // stands ahead of them.
            if self.crown_mid_turn(crown) {
                match self.send_queued_ask(SeatKey::primary(crown)) {
                    // No key went in (a person at the pane, a dialog, words
                    // of the board's still going in): the entry stands, and
                    // the queue sends it when that clears.
                    Response::Err { .. }
                        if self.queued.iter().any(|q| q.key() == SeatKey::primary(crown)) => {}
                    // The send took the entry and the words went nowhere:
                    // the asking crown is told, and nothing reads as taken.
                    Response::Err { message } => {
                        self.feed.board_outcome(
                            "peer",
                            "board_ask_received",
                            Some(crown),
                            "failed",
                        );
                        self.broadcast();
                        return Response::Err {
                            message: format!(
                                "{my_name}'s crown {key} did not take the words ({message}); the \
                                 ask can be made again"
                            ),
                        };
                    }
                    _ => road = AskRoad::SentNow,
                }
            }
        }
        // The road the words took, known once they went or stayed.
        // The header lights when the words go in (`board_ask_sent`), not
        // here: words still queued are counted on the crown's page (T-1486).
        self.feed.board_outcome("peer", "board_ask_received", Some(crown), road.word());
        if reply {
            self.asks_out.remove(&from);
        } else {
            self.asks_in.insert(from, now_ms());
        }
        self.broadcast();
        Response::PeerAsked(PeerAnswer { road, crown: key, reply })
    }

    /// `park_ask` for a peer's words: the entry carries where they came
    /// from, and queues in FIFO order behind any peer ask already standing
    /// on the crown (T-1513), never replacing or dropping earlier words.
    fn park_peer_ask(
        &mut self,
        crown: ulid::Ulid,
        seat: QueuedSeat,
        words: String,
        from: FromBoard,
    ) -> std::result::Result<(), String> {
        self.park_ask(SeatKey::primary(crown), seat, words, super::Asker::Board(from), false, false)
    }

    /// A linked board's words still queued for a crown whose pane is in a
    /// turn (T-1305): the one wait the board ends by sending them itself,
    /// provided no unacked delivery is already in flight and no earlier
    /// ask stands ahead in the queue. A parked crown, an idle one behind a
    /// busy checkout and a state the board has not resolved keep the queue's
    /// own gates.
    pub(super) fn crown_mid_turn(&self, crown: ulid::Ulid) -> bool {
        !self.owed_on(SeatKey::primary(crown))
            && self.queued.iter().filter(|q| q.key() == SeatKey::primary(crown)).count() == 1
            && self.queued.iter().any(|q| {
                q.key() == SeatKey::primary(crown)
                    && q.from_board.is_some()
                    && !q.held_for_person()
                    && matches!(q.seat, QueuedSeat::Pane(id)
                        if self.board.session(id).is_some_and(|s| s.state == SessionState::Running))
            })
    }

    /// Record that words went to or came from a linked board (T-733), so
    /// the header lights its name and the bolt knows which card.
    pub(super) fn board_touched(&mut self, path: &str, action: TouchAction, words: Option<String>) {
        let now = now_ms();
        self.board_touches.retain(|t| fresh(t, now));
        self.board_touches.push(BoardTouch {
            board: boardlink::board_name(path),
            path: path.to_string(),
            action,
            words,
            crown: self.board.crown,
            at_ms: now,
        });
    }

    /// The touches still worth drawing, for the snapshot.
    pub(super) fn recent_board_touches(&self) -> Vec<BoardTouch> {
        let now = now_ms();
        self.board_touches.iter().filter(|t| fresh(t, now)).cloned().collect()
    }
}

/// Whether a touch is still worth drawing.
fn fresh(t: &BoardTouch, now: u64) -> bool {
    now.saturating_sub(t.at_ms) < BOARD_TOUCH_MS
}

#[cfg(test)]
mod tests {
    use std::io::{self, Read, Write};
    use std::os::unix::net::UnixListener;

    use mesimon_core::board::StopReason;

    use super::*;
    use crate::server::queued_person_push_tests::{daemon, prompt_frame, worker_ticket};

    fn setup_crowned_daemon(tag: &str) -> (tempfile::TempDir, Daemon, ulid::Ulid, uuid::Uuid) {
        let dir = tempfile::Builder::new().prefix(&format!("msmn-t1513-{tag}-")).tempdir().unwrap();
        let (mut d, _, _rx) = daemon(dir.path());
        d.queued.clear();
        d.links = MachineLinksCache::new(Some(dir.path().join("links.toml")));
        let sid = d.board.sessions[0].id;
        let crown = d.board.sessions[0].ticket;
        d.board.tickets.push(worker_ticket(crown, "IN PROGRESS", "crown"));
        d.board.crown = Some(crown);
        let state = SessionState::Idle { stop_reason: StopReason::EndTurn };
        d.board.sessions[0].state = state.clone();
        d.board.sessions[0].pane_key = Some("1:%0".into());
        d.board.sessions[0].road = Road::Mod;
        d.modroad.seat_bridge(sid, &["submit"]);
        d.machines.insert(sid, Machine::new(state, 1_000));
        (dir, d, crown, sid)
    }

    /// The crown's bridge polls and is handed what waits: only words it
    /// had can be the prompt that follows (T-1679).
    fn bridge_polls(d: &mut Daemon, sid: uuid::Uuid) {
        let _ = d.mod_next(sid, None, None, vec!["submit".into()]);
    }

    fn link_with(d: &mut Daemon, peer_repo: &Path) -> String {
        std::fs::create_dir_all(peer_repo).unwrap();
        let other = std::fs::canonicalize(peer_repo).unwrap().to_string_lossy().into_owned();
        let me = d.my_root();
        let mut links = d.links.value.clone();
        links.link(&me, &other);
        d.links.save(links).unwrap();
        other
    }

    #[test]
    fn parked_peer_asks_queue_in_fifo_order_and_survive_earlier_ack() {
        let (dir, mut d, crown, sid) = setup_crowned_daemon("fifo");
        let peer_a = link_with(&mut d, &dir.path().join("spoke-a"));
        let peer_b = link_with(&mut d, &dir.path().join("spoke-b"));

        d.owed.insert(
            sid,
            super::super::Owed::pasted(
                SeatKey::primary(d.board.crown.unwrap()),
                super::super::Ack::CROWN_WAKE,
                1,
            ),
        );
        let Response::PeerAsked(r1) =
            d.peer_ask(peer_a.clone(), "T-1".into(), "Spoke A".into(), "first ask".into(), None)
        else {
            panic!("expected PeerAsked for r1");
        };
        assert_eq!(r1, PeerAnswer { road: AskRoad::Queued, crown: "T-1".into(), reply: false });
        let Response::PeerAsked(r2) =
            d.peer_ask(peer_b.clone(), "T-2".into(), "Spoke B".into(), "second ask".into(), None)
        else {
            panic!("expected PeerAsked for r2");
        };
        assert_eq!(r2, PeerAnswer { road: AskRoad::Queued, crown: "T-1".into(), reply: false });
        assert_eq!(d.queued.len(), 2, "both peer asks remain queued");
        assert_eq!(d.queued[0].from_board.as_ref().unwrap().words, "first ask");
        assert_eq!(d.queued[1].from_board.as_ref().unwrap().words, "second ask");
        d.owed.clear();
        d.hold_crown_sends();
        assert!(d.queued.iter().all(|q| q.held_for_person()));

        // Sending the head delivers "first ask"; "second ask" stays queued even
        // after the first prompt's UserPromptSubmit hook acks it.
        assert!(matches!(d.send_queued_ask(SeatKey::primary(crown)), Response::Ok));
        assert_eq!(d.queued.len(), 1, "head left queue, second remains");
        assert_eq!(d.queued[0].from_board.as_ref().unwrap().words, "second ask");
        assert_eq!(
            d.owed[&sid].sent.as_ref().map(|p| p.text.contains("first ask")),
            Some(true),
            "first ask was delivered first"
        );
        let road = d.board.session(sid).unwrap().road;
        bridge_polls(&mut d, sid);
        d.on_hook(prompt_frame(sid, road, "first ask"));
        assert_eq!(d.queued.len(), 1, "ack of first ask must not drop queued second ask");
        assert_eq!(d.queued[0].from_board.as_ref().unwrap().words, "second ask");

        // Second send delivers "second ask".
        assert!(matches!(d.send_queued_ask(SeatKey::primary(crown)), Response::Ok));
        assert!(d.queued.is_empty());
        assert_eq!(
            d.owed[&sid].sent.as_ref().map(|p| p.text.contains("second ask")),
            Some(true),
            "second ask delivered in FIFO order"
        );
    }

    #[test]
    fn back_to_back_peer_asks_queue_behind_in_flight_delivery() {
        let (dir, mut d, crown, sid) = setup_crowned_daemon("auto-fifo");
        let peer_a = link_with(&mut d, &dir.path().join("spoke-a"));

        // First ask drains immediately into `owed` (crown still Idle before hook).
        let r1 = d.peer_ask(peer_a.clone(), "T-1".into(), "Spoke A".into(), "alpha".into(), None);
        assert!(matches!(r1, Response::PeerAsked(PeerAnswer { road: AskRoad::Queued, .. })));
        assert!(d.queued.is_empty());
        assert!(d.owed_on(SeatKey::primary(crown)), "alpha is in flight");

        // Second and third asks arrive before UserPromptSubmit: both queue in FIFO order.
        let r2 = d.peer_ask(peer_a.clone(), "T-1".into(), "Spoke A".into(), "beta".into(), None);
        let r3 = d.peer_ask(peer_a.clone(), "T-1".into(), "Spoke A".into(), "gamma".into(), None);
        assert!(matches!(r2, Response::PeerAsked(PeerAnswer { road: AskRoad::Queued, .. })));
        assert!(matches!(r3, Response::PeerAsked(PeerAnswer { road: AskRoad::Queued, .. })));
        assert_eq!(d.queued.len(), 2, "gamma queued behind beta instead of replacing it");
        assert_eq!(d.queued[0].from_board.as_ref().unwrap().words, "beta");
        assert_eq!(d.queued[1].from_board.as_ref().unwrap().words, "gamma");
        assert!(!d.queued[0].held_for_person() && !d.queued[1].held_for_person());

        // Acking alpha and returning to Idle drains beta next, keeping gamma behind it.
        let road = d.board.session(sid).unwrap().road;
        bridge_polls(&mut d, sid);
        d.on_hook(prompt_frame(sid, road, "alpha"));
        assert_eq!(d.queued.len(), 2, "both beta and gamma survive alpha's ack");
        d.board.sessions[0].state = SessionState::Idle { stop_reason: StopReason::EndTurn };
        assert!(d.drain_queue());
        assert_eq!(d.queued.len(), 1);
        assert_eq!(d.queued[0].from_board.as_ref().unwrap().words, "gamma");
        assert_eq!(d.owed[&sid].sent.as_ref().map(|p| p.text.contains("beta")), Some(true));
    }

    #[test]
    fn concurrent_outbound_asks_to_same_peer_serialize_and_preserve_reply_state() {
        let (dir, mut d, crown, sid) = setup_crowned_daemon("outbound-fifo");
        let peer_a = link_with(&mut d, &dir.path().join("spoke-a"));
        d.asks_in.insert(peer_a.clone(), 500);

        assert!(matches!(
            d.agent_ask_board(sid, crown, "spoke-a".into(), "reply one".into()),
            Response::Ok
        ));
        let first_id = d.peer_wait.take().unwrap();
        assert!(matches!(
            d.agent_ask_board(sid, crown, "spoke-a".into(), "follow-up two".into()),
            Response::Ok
        ));
        let second_id = d.peer_wait.take().unwrap();

        assert!(d.peer_calls[&first_id].in_flight);
        assert_eq!(d.peer_calls[&first_id].incoming, Some(500));
        assert!(
            !d.peer_calls[&second_id].in_flight,
            "second ask waits behind in-flight ask to same peer"
        );

        let (tx1, rx1) = std::sync::mpsc::channel();
        d.peer_calls.get_mut(&first_id).unwrap().reply = Some(tx1);
        let (tx2, rx2) = std::sync::mpsc::channel();
        d.peer_calls.get_mut(&second_id).unwrap().reply = Some(tx2);

        d.peer_answered(
            first_id,
            Ok(Response::PeerAsked(PeerAnswer {
                road: AskRoad::Queued,
                crown: "T-9".into(),
                reply: true,
            })),
        );
        let reply1 = match rx1.try_recv().unwrap().response {
            Response::CrownRules { inner, .. } => *inner,
            other => other,
        };
        let Response::AgentAskedBoard { board: b1, asked: a1 } = reply1 else {
            panic!("unexpected first reply: {reply1:?}");
        };
        assert_eq!(b1, "spoke-a");
        assert_eq!(a1, PeerAnswer { road: AskRoad::Queued, crown: "T-9".into(), reply: true });
        assert!(!d.asks_in.contains_key(&peer_a), "first outbound consumed asks_in");
        assert!(d.peer_calls[&second_id].in_flight, "second ask dispatched once first settled");
        assert_eq!(
            d.peer_calls[&second_id].incoming, None,
            "second ask sees settled asks_in and goes as a fresh ask"
        );

        d.peer_answered(
            second_id,
            Ok(Response::PeerAsked(PeerAnswer {
                road: AskRoad::Queued,
                crown: "T-9".into(),
                reply: false,
            })),
        );
        let reply2 = match rx2.try_recv().unwrap().response {
            Response::CrownRules { inner, .. } => *inner,
            other => other,
        };
        let Response::AgentAskedBoard { board: b2, asked: a2 } = reply2 else {
            panic!("unexpected second reply: {reply2:?}");
        };
        assert_eq!(b2, "spoke-a");
        assert_eq!(a2, PeerAnswer { road: AskRoad::Queued, crown: "T-9".into(), reply: false });
    }

    #[test]
    fn post_write_transport_faults_surface_ambiguous_receipt_and_state() {
        // 0-byte write failure stays a clean Refused fault; >0-byte failure is Ambiguous.
        struct FailAfter(usize);
        impl Write for FailAfter {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                if self.0 == 0 {
                    return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe closed"));
                }
                let n = self.0.min(buf.len());
                self.0 -= n;
                Ok(n)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        assert!(matches!(
            crate::oneshot::write_request(&mut FailAfter(0), b"{\"a\":1}\n"),
            Err(crate::oneshot::Fault::Send(_))
        ));
        assert!(matches!(
            crate::oneshot::write_request(&mut FailAfter(3), b"{\"a\":1}\n"),
            Err(crate::oneshot::Fault::PartialSend(_))
        ));

        let (dir, mut d, crown, sid) = setup_crowned_daemon("ambiguous");
        let peer_repo = dir.path().join("spoke-amb");
        let other = link_with(&mut d, &peer_repo);
        let env = Envelope {
            principal: Principal::Peer { board: d.my_root() },
            command: Command::PeerAsk {
                crown_key: "T-1".into(),
                crown_title: "Crown".into(),
                text: "deploy v1".into(),
                ask: None,
            },
        };

        // Missing socket: clean non-delivery (Refused).
        let missing_sock = dir.path().join("missing.sock");
        assert!(matches!(call_peer(&missing_sock, &env), Err(PeerFault::Refused(_))));

        // Socket reads the request line and closes without answering: Ambiguous.
        let closed_sock = dir.path().join("closed.sock");
        let listener = UnixListener::bind(&closed_sock).unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 512];
            let n = s.read(&mut buf).unwrap();
            assert!(n > 0);
            drop(s);
        });
        let fault = call_peer_with(
            &closed_sock,
            &env,
            Some(Duration::from_millis(200)),
            Some(Duration::from_millis(200)),
        )
        .unwrap_err();
        server.join().unwrap();
        assert!(matches!(fault, PeerFault::Ambiguous(_)), "{fault:?}");

        // Socket reads the request line and stalls past read timeout: Ambiguous.
        let slow_sock = dir.path().join("slow.sock");
        let listener = UnixListener::bind(&slow_sock).unwrap();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 512];
            let _ = s.read(&mut buf).unwrap();
            let _ = release_rx.recv_timeout(Duration::from_secs(2));
        });
        let timeout_fault = call_peer_with(
            &slow_sock,
            &env,
            Some(Duration::from_millis(200)),
            Some(Duration::from_millis(40)),
        )
        .unwrap_err();
        let _ = release_tx.send(());
        server.join().unwrap();
        assert!(matches!(timeout_fault, PeerFault::Ambiguous(_)), "{timeout_fault:?}");

        // Daemon state + receipt when `peer_answered` receives an ambiguous fault:
        let id = ulid::Ulid::new();
        let (tx, rx) = std::sync::mpsc::channel();
        d.peer_calls.insert(
            id,
            Outgoing {
                seq: 0,
                in_flight: true,
                session: sid,
                ticket: crown,
                other: other.clone(),
                name: "spoke-amb".into(),
                crown_key: "T-1".into(),
                crown_title: "Crown".into(),
                text: "deploy v1".into(),
                sock: closed_sock,
                incoming: None,
                reply: Some(tx),
            },
        );
        d.peer_answered(id, Err(fault));
        let received = match rx.try_recv().unwrap().response {
            Response::CrownRules { inner, .. } => *inner,
            other_resp => other_resp,
        };
        match received {
            Response::AgentBoardAskUnknown { board, reply, reason, detail } => {
                assert_eq!(board, "spoke-amb");
                assert!(!reply);
                assert!(reason.contains("closed the connection"), "{reason}");
                assert!(detail.contains("may have queued or delivered"), "{detail}");
                assert!(detail.contains("resending blindly"), "{detail}");
            }
            other_resp => panic!("expected AgentBoardAskUnknown, got {other_resp:?}"),
        }
        assert!(
            d.peer_ambiguous.contains_key(&other),
            "daemon records ambiguous outbound state for peer"
        );
        assert!(
            d.recent_board_touches().iter().any(|t| t.action == TouchAction::Uncertain),
            "board touch is Uncertain, not Refused"
        );
        d.feed.flush().unwrap();
        let feed = std::fs::read_to_string(d.paths.activity_log()).unwrap_or_default();
        assert!(
            feed.lines().any(|l| l.contains("\"ask_board\"") && l.contains("\"unknown\"")),
            "feed records unknown outcome rather than refused: {feed}"
        );

        // An incoming ask from that peer while our send was unconfirmed is NOT
        // falsely stamped `reply: true` (the peer may have dropped our send and
        // asked an unrelated question). `peer_ambiguous` clears on the next
        // confirmed outbound send or `unlink_board`.
        let Response::PeerAsked(back) = d.peer_ask(
            other.clone(),
            "T-4".into(),
            "Spoke".into(),
            "unrelated question".into(),
            None,
        ) else {
            panic!("expected PeerAsked on incoming ask");
        };
        assert_eq!(back, PeerAnswer { road: AskRoad::Queued, crown: "T-1".into(), reply: false });
        assert!(
            d.peer_ambiguous.contains_key(&other),
            "incoming ask alone does not clear ambiguous outbound state"
        );

        let confirmed_id = ulid::Ulid::new();
        d.peer_calls.insert(
            confirmed_id,
            Outgoing {
                seq: 1,
                in_flight: true,
                session: sid,
                ticket: crown,
                other: other.clone(),
                name: "spoke-amb".into(),
                crown_key: "T-1".into(),
                crown_title: "Crown".into(),
                text: "confirmed follow-up".into(),
                sock: dir.path().join("unused.sock"),
                incoming: d.asks_in.get(&other).copied(),
                reply: None,
            },
        );
        d.peer_answered(
            confirmed_id,
            Ok(Response::PeerAsked(PeerAnswer {
                road: AskRoad::Queued,
                crown: "T-4".into(),
                reply: true,
            })),
        );
        assert!(
            !d.peer_ambiguous.contains_key(&other),
            "confirmed outbound send clears ambiguous state"
        );
    }

    /// T-2078: this daemon behind its real connection loop, its writer (this
    /// thread) not taking the ask before the asking daemon stops waiting.
    #[test]
    fn an_ask_the_writer_answers_late_is_settled_by_what_became_of_it() {
        let (dir, mut d, _, _) = setup_crowned_daemon("settle");
        let peer = link_with(&mut d, &dir.path().join("spoke-a"));
        let sock = dir.path().join("late.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let ctx = std::sync::Arc::new(super::super::DiffCtx {
            paths: d.paths.clone(),
            peer_receipts: d.peer_receipts.clone(),
            permits: Default::default(),
            worktrees_barred: Default::default(),
        });
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (tx, ctx) = (tx.clone(), ctx.clone());
                std::thread::spawn(move || super::super::client_loop(stream, tx, ctx));
            }
        });
        let ask = |board: &str, text: &str| Envelope {
            principal: Principal::Peer { board: board.into() },
            command: Command::PeerAsk {
                crown_key: "T-1".into(),
                crown_title: "Spoke A".into(),
                text: text.into(),
                ask: Some(ulid::Ulid::new()),
            },
        };
        let send = |env: &Envelope, wait: u64| {
            let (sock, env) = (sock.clone(), env.clone());
            std::thread::spawn(move || call_peer_within(&sock, &env, Duration::from_millis(wait)))
        };
        // The ask as the writer receives it, whatever else the loop posts.
        let arrives = || loop {
            let msg = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            if let Msg::Request(env, _, reply, _, _) = msg {
                let Command::PeerAsk { crown_key, crown_title, text, ask } = env.command else {
                    panic!("a settle never reaches the writer")
                };
                return (crown_key, crown_title, text, ask, reply);
            }
        };

        // Taken, its reply late: the road it took, once.
        let taken = ask(&peer, "taken late");
        let waiting = send(&taken, 1_000);
        let (key, title, text, id, _unsent) = arrives();
        assert!(matches!(d.peer_ask(peer.clone(), key, title, text, id), Response::PeerAsked(_)));
        let Ok(Response::PeerAsked(asked)) = waiting.join().unwrap() else {
            panic!("a taken ask has an outcome")
        };
        assert_eq!(asked, PeerAnswer { road: AskRoad::Queued, crown: "T-1".into(), reply: false });

        // Not come to: withdrawn, and the writer then puts it nowhere.
        let before = (d.queued.len(), d.asks_in.clone());
        let late = ask(&peer, "never taken");
        let answer = send(&late, 50).join().unwrap();
        assert!(
            matches!(&answer, Ok(Response::Err { message }) if message == WITHDRAWN),
            "{answer:?}"
        );
        let (key, title, text, id, _unsent) = arrives();
        assert!(matches!(d.peer_ask(peer.clone(), key, title, text, id), Response::Err { .. }));
        assert_eq!((d.queued.len(), d.asks_in.clone()), before, "the words went nowhere");

        // A refusal that came late is that refusal.
        let refused = ask("/nowhere/else", "unlinked");
        let waiting = send(&refused, 1_000);
        let (key, title, text, id, _unsent) = arrives();
        d.peer_ask("/nowhere/else".into(), key, title, text, id);
        let Ok(Response::Err { message }) = waiting.join().unwrap() else {
            panic!("a refused ask has an outcome")
        };
        assert!(message.contains("does not reach else"), "{message}");

        // Another board reads nothing of it, nor does this one of an ask
        // this daemon life never saw.
        let Command::PeerAsk { ask: Some(id), .. } = taken.command else { unreachable!() };
        for (board, id) in [("/nowhere/else", id), (peer.as_str(), ulid::Ulid::new())] {
            let said = d.peer_receipts.settle(board, id);
            assert!(
                matches!(said, Response::PeerAskSettled { asked: None, refused: None }),
                "{said:?}"
            );
        }
    }

    /// T-2078: a peer that is gone, came back as another life of itself, or
    /// predates the settle leaves the outcome unknown, and the words are
    /// written to it once.
    #[test]
    fn a_peer_that_cannot_say_leaves_the_ask_unknown_and_is_sent_it_once() {
        let dir = tempfile::tempdir().unwrap();
        let env = Envelope {
            principal: Principal::Peer { board: "/a".into() },
            command: Command::PeerAsk {
                crown_key: "T-1".into(),
                crown_title: "Crown".into(),
                text: "words sent once".into(),
                ask: Some(ulid::Ulid::new()),
            },
        };
        let unsaid = |r: Response| Some(serde_json::to_string(&r).unwrap());
        for (n, settle) in [
            None,
            unsaid(Response::PeerAskSettled { asked: None, refused: None }),
            unsaid(Response::Err { message: "bad envelope: unknown variant".into() }),
        ]
        .into_iter()
        .enumerate()
        {
            let sock = dir.path().join(format!("{n}.sock"));
            let listener = UnixListener::bind(&sock).unwrap();
            let server = std::thread::spawn(move || {
                use std::io::BufRead;
                let mut lines = Vec::new();
                for answer in [None, settle] {
                    let (mut s, _) = listener.accept().unwrap();
                    let mut line = String::new();
                    io::BufReader::new(s.try_clone().unwrap()).read_line(&mut line).unwrap();
                    lines.push(line);
                    if let Some(answer) = answer {
                        writeln!(s, "{answer}").unwrap();
                    }
                }
                lines
            });
            let fault = call_peer_within(&sock, &env, Duration::from_secs(5)).unwrap_err();
            assert!(matches!(fault, PeerFault::Ambiguous(_)), "{fault:?}");
            let lines = server.join().unwrap();
            assert!(lines[1].contains("settle_peer_ask"), "{lines:?}");
            assert_eq!(lines.iter().filter(|l| l.contains("words sent once")).count(), 1);
        }
    }

    #[test]
    fn receipts_keep_what_the_writer_still_owes_and_bound_the_rest() {
        let receipts = Receipts::default();
        let owed = ulid::Ulid::new();
        receipts.arrived("/a", owed);
        for _ in 0..3 * SETTLED_KEPT {
            let ask = ulid::Ulid::new();
            receipts.arrived("/a", ask);
            receipts.answered("/a", ask, &Response::Err { message: "no".into() });
        }
        assert!(receipts.0.lock().unwrap().len() <= SETTLED_KEPT + 1);
        let said = receipts.settle("/a", owed);
        assert!(
            matches!(&said, Response::PeerAskSettled { refused: Some(why), .. } if why == WITHDRAWN),
            "{said:?}"
        );
    }

    #[test]
    fn crown_transfer_cannot_overwrite_standing_peer_asks_with_ask_agent() {
        let (dir, mut d, old_crown, sid) = setup_crowned_daemon("crown-transfer");
        let peer_a = link_with(&mut d, &dir.path().join("spoke-a"));
        d.owed.insert(
            sid,
            super::super::Owed::pasted(
                SeatKey::primary(d.board.crown.unwrap()),
                super::super::Ack::CROWN_WAKE,
                1,
            ),
        );
        assert!(matches!(
            d.peer_ask(peer_a.clone(), "T-1".into(), "Spoke A".into(), "peer one".into(), None),
            Response::PeerAsked(_)
        ));
        assert!(matches!(
            d.peer_ask(peer_a, "T-1".into(), "Spoke A".into(), "peer two".into(), None),
            Response::PeerAsked(_)
        ));
        d.owed.clear();
        assert_eq!(d.queued.len(), 2);

        let Response::AgentTicket { ticket } =
            d.handle_agent(sid, Command::AgentGetTicket { full: false })
        else {
            panic!("own crown read")
        };
        assert_eq!((ticket.queued, ticket.in_flight), (Some(2), Some(0)));
        // Move the crown to a new ticket; its `ask_agent` to `old_crown` must refuse
        // rather than overwriting the queued peer asks on `old_crown`.
        let new_crown = ulid::Ulid::new();
        d.board.tickets.push(worker_ticket(new_crown, "IN PROGRESS", "b"));
        d.crown_leaves();
        d.board.crown = Some(new_crown);
        assert!(d.queued.iter().all(|q| q.held_for_person()));
        let err = d
            .park_ask(
                SeatKey::primary(old_crown),
                QueuedSeat::Pane(sid),
                "overwrite attempt".into(),
                super::super::Asker::Agent(new_crown),
                false,
                false,
            )
            .unwrap_err();
        assert!(err.contains("already has a linked board's ask queued"), "{err}");
        assert_eq!(d.queued.len(), 2, "both peer asks preserved");
        assert_eq!(d.queued[0].from_board.as_ref().unwrap().words, "peer one");
        assert_eq!(d.queued[1].from_board.as_ref().unwrap().words, "peer two");
    }

    #[test]
    fn outbound_peer_queue_caps_at_three_and_rechecks_authority_and_link_on_dispatch() {
        let (dir, mut d, crown, sid) = setup_crowned_daemon("outbound-cap");
        let peer_a = link_with(&mut d, &dir.path().join("spoke-a"));

        let mut ids = Vec::new();
        let mut rxs = Vec::new();
        for text in ["ask 1", "ask 2", "ask 3"] {
            assert!(matches!(
                d.agent_ask_board(sid, crown, "spoke-a".into(), text.into()),
                Response::Ok
            ));
            let id = d.peer_wait.take().unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            d.peer_calls.get_mut(&id).unwrap().reply = Some(tx);
            ids.push(id);
            rxs.push(rx);
        }
        // Fourth concurrent ask to the same peer is refused cleanly at the cap.
        match d.agent_ask_board(sid, crown, "spoke-a".into(), "ask 4".into()) {
            Response::Err { message } => {
                assert!(message.contains("already has 3 asks in flight"), "{message}");
            }
            other => panic!("expected cap refusal, got {other:?}"),
        }

        // Uncrown before ask 1 finishes: ask 2 and ask 3 must be refused on
        // dispatch without ever flipping `in_flight` or touching the peer socket.
        d.board.crown = None;
        d.peer_answered(
            ids[0],
            Ok(Response::PeerAsked(PeerAnswer {
                road: AskRoad::Queued,
                crown: "T-9".into(),
                reply: false,
            })),
        );
        assert!(d.peer_calls.is_empty(), "unauthorized queued calls drained and refused");
        for rx in &rxs[1..] {
            let resp = match rx.try_recv().unwrap().response {
                Response::CrownRules { inner, .. } => *inner,
                other => other,
            };
            assert!(matches!(resp, Response::Err { .. }), "expected Err, got {resp:?}");
        }

        // Re-crown and verify unlinking while queued also refuses without socket I/O.
        d.board.crown = Some(crown);
        assert!(matches!(
            d.agent_ask_board(sid, crown, "spoke-a".into(), "before unlink 1".into()),
            Response::Ok
        ));
        let u1 = d.peer_wait.take().unwrap();
        assert!(matches!(
            d.agent_ask_board(sid, crown, "spoke-a".into(), "before unlink 2".into()),
            Response::Ok
        ));
        let u2 = d.peer_wait.take().unwrap();
        let (tx_u2, rx_u2) = std::sync::mpsc::channel();
        d.peer_calls.get_mut(&u2).unwrap().reply = Some(tx_u2);
        assert!(matches!(d.unlink_board(peer_a), Response::Ok));
        d.peer_answered(
            u1,
            Ok(Response::PeerAsked(PeerAnswer {
                road: AskRoad::Queued,
                crown: "T-9".into(),
                reply: false,
            })),
        );
        assert!(d.peer_calls.is_empty());
        let unlinked_resp = match rx_u2.try_recv().unwrap().response {
            Response::CrownRules { inner, .. } => *inner,
            other => other,
        };
        match unlinked_resp {
            Response::Err { message } => assert!(message.contains("not linked"), "{message}"),
            other => panic!("expected unlinked Err, got {other:?}"),
        }

        // Re-link and verify session disappearing while queued also refuses cleanly.
        let peer_a = link_with(&mut d, &dir.path().join("spoke-a"));
        let _ = peer_a;
        assert!(matches!(
            d.agent_ask_board(sid, crown, "spoke-a".into(), "before drop 1".into()),
            Response::Ok
        ));
        let s1 = d.peer_wait.take().unwrap();
        assert!(matches!(
            d.agent_ask_board(sid, crown, "spoke-a".into(), "before drop 2".into()),
            Response::Ok
        ));
        let s2 = d.peer_wait.take().unwrap();
        let (tx_s2, rx_s2) = std::sync::mpsc::channel();
        d.peer_calls.get_mut(&s2).unwrap().reply = Some(tx_s2);
        let saved_sessions = d.board.sessions.clone();
        d.board.sessions.clear();
        d.peer_answered(
            s1,
            Ok(Response::PeerAsked(PeerAnswer {
                road: AskRoad::Queued,
                crown: "T-9".into(),
                reply: false,
            })),
        );
        d.board.sessions = saved_sessions;
        assert!(d.peer_calls.is_empty());
        assert!(matches!(rx_s2.try_recv().unwrap().response, Response::Err { .. }));
    }

    #[test]
    fn drain_never_skips_past_held_head_and_send_queued_ask_restores_busy_codex_refusal() {
        let (dir, mut d, crown, _sid) = setup_crowned_daemon("fifo-head-codex");
        let peer_a = link_with(&mut d, &dir.path().join("spoke-a"));

        // Stand a held head beside an automatic entry to exercise the drain directly.
        d.owed.insert(
            _sid,
            super::super::Owed::pasted(SeatKey::primary(crown), super::super::Ack::CROWN_WAKE, 1),
        );
        assert!(matches!(
            d.peer_ask(peer_a.clone(), "T-1".into(), "Spoke A".into(), "held first".into(), None),
            Response::PeerAsked(PeerAnswer { road: AskRoad::Queued, .. })
        ));
        d.owed.clear();
        d.hold_crown_sends();
        assert!(matches!(
            d.peer_ask(peer_a.clone(), "T-1".into(), "Spoke A".into(), "auto second".into(), None),
            Response::PeerAsked(PeerAnswer { road: AskRoad::Queued, .. })
        ));
        assert_eq!(d.queued.len(), 2, "auto second must not overtake held first during drain");
        assert_eq!(d.queued[0].from_board.as_ref().unwrap().words, "held first");
        assert_eq!(d.queued[1].from_board.as_ref().unwrap().words, "auto second");
        assert!(!d.drain_queue(), "held head keeps later entry on the same ticket waiting");
        assert_eq!(d.queued.len(), 2);

        // 2. Switch crown seat to a busy Codex session (`pending_submit = true`):
        //    `send_queued_ask` refuses before keys and restores `held first` at index 0.
        d.board.sessions[0].kind = SessionKind::Codex;
        d.board.sessions[0].pending_submit = true;
        match d.send_queued_ask(SeatKey::primary(crown)) {
            Response::Err { message } => {
                assert!(message.contains("the words stay queued"), "{message}");
            }
            other => panic!("expected busy Codex refusal, got {other:?}"),
        }
        assert_eq!(d.queued.len(), 2, "refused Codex send restored entry at head");
        assert_eq!(d.queued[0].from_board.as_ref().unwrap().words, "held first");
        assert_eq!(d.queued[1].from_board.as_ref().unwrap().words, "auto second");
    }

    // ---- T-1872: the person's words beside a linked board's ----------

    /// Alpha in flight, beta and gamma queued behind it: the
    /// trace's start, an earlier owed send and two board entries.
    fn two_boards_behind_a_send(tag: &str) -> (tempfile::TempDir, Daemon, ulid::Ulid, uuid::Uuid) {
        let (dir, mut d, crown, sid) = setup_crowned_daemon(tag);
        let peer = link_with(&mut d, &dir.path().join("spoke-a"));
        for w in ["alpha", "beta", "gamma"] {
            let r = d.peer_ask(peer.clone(), "T-1".into(), "Spoke A".into(), w.into(), None);
            assert!(matches!(r, Response::PeerAsked(_)), "{r:?}");
        }
        assert!(d.owed_on(SeatKey::primary(crown)), "alpha is in flight");
        (dir, d, crown, sid)
    }

    /// The ticket's queue, in order, by author: `board:` a linked board's
    /// words, `you:` the person's, `crown:` the crown's.
    fn survivors(d: &Daemon, t: ulid::Ulid) -> Vec<String> {
        d.queued
            .iter()
            .filter(|q| q.ticket == t)
            .map(|q| match (&q.from_board, q.by) {
                (Some(fb), _) => format!("board:{}", fb.words),
                (None, Some(_)) => format!("crown:{}", q.text),
                (None, None) => format!("you:{}", q.text),
            })
            .collect()
    }

    fn person_queues(d: &mut Daemon, t: ulid::Ulid, sid: uuid::Uuid, words: &str) -> u64 {
        d.park_ask(
            SeatKey::primary(t),
            QueuedSeat::Pane(sid),
            words.into(),
            Asker::Person,
            false,
            false,
        )
        .unwrap();
        d.queued.iter().find(|q| q.ticket == t && q.persons()).unwrap().queued_order
    }

    fn ack(d: &mut Daemon, sid: uuid::Uuid, words: &str) {
        let road = d.board.session(sid).unwrap().road;
        bridge_polls(d, sid);
        d.on_hook(prompt_frame(sid, road, words));
    }

    fn sent_words(d: &Daemon, sid: uuid::Uuid) -> String {
        d.owed.get(&sid).and_then(|o| o.sent.as_ref()).map(|p| p.text.clone()).unwrap_or_default()
    }

    #[test]
    fn the_person_s_words_go_first_and_survive_an_ack_and_a_refused_send() {
        let (_dir, mut d, crown, sid) = two_boards_behind_a_send("t1872-trace");
        assert_eq!(survivors(&d, crown), ["board:beta", "board:gamma"]);
        // Queued: ahead of the boards', whose order is untouched.
        let first = person_queues(&mut d, crown, sid, "mine");
        assert_eq!(survivors(&d, crown), ["you:mine", "board:beta", "board:gamma"]);
        // Edited: the same place, a new entry.
        let edited = person_queues(&mut d, crown, sid, "mine, edited");
        assert_ne!(first, edited, "an edit is a new entry");
        assert_eq!(survivors(&d, crown), ["you:mine, edited", "board:beta", "board:gamma"]);
        // The earlier send acknowledged: queued after it, all three stand.
        ack(&mut d, sid, "alpha");
        assert_eq!(survivors(&d, crown), ["you:mine, edited", "board:beta", "board:gamma"]);
        // A direct send refused before any key: the person's words come
        // back where they stood, ahead of the boards'.
        let refused =
            d.ahead_of_queue(SeatKey::primary(crown), "queued_ask_dropped", "local", |d| {
                d.refused_for_person = Some(sid);
                Response::Err { message: "a person has its pane open".into() }
            });
        assert!(matches!(refused, Response::Err { .. }));
        assert_eq!(survivors(&d, crown), ["you:mine, edited", "board:beta", "board:gamma"]);
        // A direct send that went: the person's words retire, the boards'
        // stay in order.
        let went = d.ahead_of_queue(SeatKey::primary(crown), "queued_ask_dropped", "local", |_| {
            Response::Ok
        });
        assert!(matches!(went, Response::Ok));
        assert_eq!(survivors(&d, crown), ["board:beta", "board:gamma"]);
    }

    #[test]
    fn y_sends_the_entry_the_person_saw_and_a_stale_y_sends_nothing() {
        let (_dir, mut d, crown, sid) = two_boards_behind_a_send("t1872-send");
        ack(&mut d, sid, "alpha");
        let mine = person_queues(&mut d, crown, sid, "mine");
        assert_eq!(survivors(&d, crown), ["you:mine", "board:beta", "board:gamma"]);
        assert!(matches!(d.person_send_queued(crown, Some(mine)), Response::Ok));
        assert_eq!(sent_words(&d, sid), "mine", "the person's words were typed");
        assert_eq!(survivors(&d, crown), ["board:beta", "board:gamma"]);
        // The same key again, from a client that has not caught up, and an
        // older client's ticket-only one: beta goes by itself, no key's.
        for entry in [Some(mine), None] {
            let r = d.person_send_queued(crown, entry);
            assert!(
                matches!(&r, Response::Err { message } if message == NOTHING_OF_YOURS_QUEUED),
                "{r:?}"
            );
        }
        assert_eq!(sent_words(&d, sid), "mine", "nothing else was typed");
        assert_eq!(survivors(&d, crown), ["board:beta", "board:gamma"]);
    }

    #[test]
    fn u_drops_exactly_the_entry_seen_and_never_a_board_s() {
        let (_dir, mut d, crown, sid) = two_boards_behind_a_send("t1872-drop");
        let first = person_queues(&mut d, crown, sid, "mine");
        let edited = person_queues(&mut d, crown, sid, "mine, edited");
        // A `^u` drawn before the edit: those words are gone, so nothing.
        let r = d.drop_queued_ask(crown, Some(first));
        assert!(
            matches!(&r, Response::Err { message } if message == QUEUED_WORDS_CHANGED),
            "{r:?}"
        );
        assert_eq!(survivors(&d, crown), ["you:mine, edited", "board:beta", "board:gamma"]);
        assert!(matches!(d.drop_queued_ask(crown, Some(edited)), Response::Ok));
        assert_eq!(survivors(&d, crown), ["board:beta", "board:gamma"]);
        // A second client's `^u` on the words already gone, and an older
        // client's: the boards' stay, in order.
        for entry in [Some(edited), None] {
            assert!(matches!(d.drop_queued_ask(crown, entry), Response::Err { .. }));
        }
        assert_eq!(survivors(&d, crown), ["board:beta", "board:gamma"]);
        // Take-back never hands another author's words to the person.
        assert!(matches!(d.take_queued_ask(crown), Response::Err { .. }));
        assert_eq!(survivors(&d, crown), ["board:beta", "board:gamma"]);
    }

    /// A wake keeps the peer's words queued until a crown change holds them.
    fn hold_peer_words(d: &mut Daemon, peer: String, words: &[&str]) {
        let crown = d.board.crown.unwrap();
        let sid = d.board.live_agent(crown).unwrap().id;
        d.owed.insert(
            sid,
            super::super::Owed::pasted(SeatKey::primary(crown), super::super::Ack::CROWN_WAKE, 1),
        );
        for word in words {
            let r = d.peer_ask(peer.clone(), "T-1".into(), "Spoke A".into(), (*word).into(), None);
            assert!(
                matches!(r, Response::PeerAsked(PeerAnswer { road: AskRoad::Queued, .. })),
                "{r:?}"
            );
        }
        d.owed.remove(&sid);
        d.hold_crown_sends();
        assert_eq!(d.queued.len(), words.len());
        assert!(d.queued.iter().all(|q| q.held_for_person()));
    }

    /// Held for the person's send, two asks with the same board and the
    /// same words: `^y` sends the one the person saw, and the same key
    /// pressed again does not send the next (T-1872).
    #[test]
    fn a_repeated_y_never_sends_the_next_entry_with_the_same_words() {
        let (dir, mut d, crown, sid) = setup_crowned_daemon("t1872-twin");
        let peer = link_with(&mut d, &dir.path().join("spoke-a"));
        hold_peer_words(&mut d, peer, &["same", "same"]);
        let seen = d.queued[0].queued_order;
        assert!(matches!(d.person_send_queued(crown, Some(seen)), Response::Ok));
        assert_eq!(survivors(&d, crown), ["board:same"]);
        let r = d.person_send_queued(crown, Some(seen));
        assert!(
            matches!(&r, Response::Err { message } if message == QUEUED_WORDS_CHANGED),
            "{r:?}"
        );
        assert_eq!(survivors(&d, crown), ["board:same"], "the twin still waits");
        assert!(sent_words(&d, sid).contains("same"));
        // Take-back of a board's held words returns none of them.
        assert!(matches!(d.take_queued_ask(crown), Response::Err { .. }));
    }

    /// A blank accept of the plan ahead of a board's words takes only
    /// itself off the queue, pressed or given up (T-1872).
    #[test]
    fn a_blank_plan_accept_leaves_a_board_s_words_behind_it() {
        let (dir, mut d, crown, sid) = setup_crowned_daemon("t1872-accept");
        let peer = link_with(&mut d, &dir.path().join("spoke-a"));
        // Held, so the board's words stand while the crown comes to its plan.
        hold_peer_words(&mut d, peer, &["beta"]);
        assert_eq!(survivors(&d, crown), ["board:beta"]);
        let plan = SessionState::RequiresAction { reason: mesimon_core::board::Reason::Plan };
        d.board.sessions[0].state = plan.clone();
        d.machines.insert(sid, Machine::new(plan, 1_000));
        d.park_ask(
            SeatKey::primary(crown),
            QueuedSeat::Pane(sid),
            String::new(),
            Asker::Person,
            true,
            false,
        )
        .unwrap();
        assert_eq!(survivors(&d, crown), ["you:", "board:beta"]);
        for _ in 0..=PLAN_ACCEPT_TRIES {
            d.service_plan_accepts(0);
        }
        assert_eq!(survivors(&d, crown), ["board:beta"]);
    }

    /// Across a daemon restart (out of this ticket's scope, T-1872): the
    /// queue file keeps neither a board's nor the crown's words, nor an
    /// ordinary pane ask, exactly as before; the person's wake words stay.
    /// A client reconnecting to a running daemon reads the person's row,
    /// by its entry, and the board's beside it.
    #[test]
    fn a_restart_keeps_what_it_kept_and_a_reconnect_reads_both_authors() {
        let (_dir, mut d, crown, sid) = two_boards_behind_a_send("t1872-restart");
        let mine = person_queues(&mut d, crown, sid, "mine");
        let pending: Vec<_> = d.pending_items().into_iter().filter(|p| p.ticket == crown).collect();
        let rows: Vec<_> = pending.iter().filter(|p| p.is_queued_ask() && !p.in_flight).collect();
        assert_eq!(rows.len(), 3, "{pending:?}");
        assert!(rows[0].is_persons() && rows[0].entry == mine, "{:?}", rows[0]);
        assert!(rows[1..].iter().all(|p| p.from_board.is_some()));
        assert!(rows[1..].iter().all(|p| !p.is_persons() && !p.is_held()));
        // The person's words at a parked seat are the file's; the rest not.
        let mut wake = d.queued[0].clone();
        wake.seat = QueuedSeat::Wake(sid);
        wake.text = "mine at wake".into();
        d.queued.insert(0, wake);
        d.save_queue().unwrap();
        let (on_disk, _, _) = crate::askqueue::load_or_recover(&d.paths);
        let words: Vec<_> = on_disk.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(words, ["mine at wake"]);
    }

    /// A linked board's name is its folder's, and a folder may be named
    /// with a bidi override or an ESC (T-1872, Carbon B2): the name leaves
    /// the daemon scrubbed, on the queue entry and every row made from it.
    #[test]
    fn a_linked_board_s_name_leaves_scrubbed() {
        let (dir, mut d, crown, _sid) = setup_crowned_daemon("t1872-scrub");
        let peer = link_with(&mut d, &dir.path().join("simbly\u{202e}kcap\x1b[31m"));
        hold_peer_words(&mut d, peer, &["words"]);
        let name = &d.queued[0].from_board.as_ref().unwrap().name;
        assert_eq!(name, "simblykcap[31m", "{name:?}");
        let row = d.pending_items().into_iter().find(|p| p.ticket == crown).unwrap();
        let wire = serde_json::to_string(&row).unwrap();
        assert!(!wire.contains('\u{202e}') && !wire.contains("\\u001b"), "{wire}");
        assert!(row.text.as_deref().is_some_and(|t| t.contains("simblykcap[31m")), "{wire}");
        assert_eq!(row.from_board.as_deref(), Some("simblykcap[31m"));
    }
}
