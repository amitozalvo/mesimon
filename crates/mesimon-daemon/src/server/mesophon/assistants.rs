//! Connected assistants (T-2047): a model in someone else's cloud reading
//! this board through the relay, as its own kind of requester.
//!
//! Nothing here is a phone's. The grants live in `assistants.json`, never in
//! `mesophon.json` and never rebuilt from a seat's shared record; an
//! assistant's connections, its requests, its answers and its offline copy
//! each have their own type and their own state. Every request and every
//! letter is judged against the grant as the file holds it at that moment
//! (`assistant_principal`), so a switch turned off or a revoke applies to the
//! very next one.
//!
//! Connecting has two halves. A one-use code, ten minutes, pairs a device
//! key and leaves the grant `waiting`: it may ask for its three confirmation
//! words and nothing else. The words are typed at this Mac to turn it on; a
//! waiting grant nobody confirms is dropped after ten minutes.
//!
//! The first version serves one Mac: a board linked to another computer or
//! shared with a team connects no assistant and answers none it holds.
use super::*;
use mesimon_core::assistant::{
    self as wire, Card, Needs, NoteLine, Refusal, Row, Stage, State, Switch, Switches,
};

mod attach;
mod operations;

const FILE: &str = "assistants.json";
/// The one schema this build writes and reads.
const SCHEMA: u32 = 1;
/// Why a board that is not on one Mac alone connects no assistant.
pub(super) const NOT_SOLO: &str = "This board is linked to another computer or shared with a \
                                   team. An assistant connects only to a board on one Mac.";
const UNREADABLE: &str = "assistants.json is unreadable or newer than this build";
/// How many unpaired assistants' names are remembered for their notes.
const NAMES_KEPT: usize = 256;
/// The longest description or note an assistant is sent.
const WORDS_MAX_BYTES: usize = 32 * 1024;
/// How often an assistant's offline copy is written again unchanged: its
/// `at` is how old the copy reads.
const OFFLINE_REFRESH: Duration = Duration::from_secs(300);
/// How often a moving board's copy is written at most.
const OFFLINE_EVERY: Duration = Duration::from_secs(30);
/// How often `last asked` reaches the file while an assistant keeps asking.
const ASKED_SAVE_MS: u64 = 60_000;
/// The slot name of an assistant's offline board: never a phone's `board`.
pub(super) const OFFLINE_SLOT: &str = "assistant:board";
/// The most disconnected devices kept until the relay says it forgot them.
const OWED_KEPT: usize = 256;

/// One assistant on this board: its device key for this board, the id and
/// name it is known by, and what the person allowed it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in crate::server) struct AssistantGrant {
    pub(in crate::server) id: BoardId,
    pub(in crate::server) device: DeviceId,
    pub(in crate::server) public: DevicePublic,
    /// The id this Mac minted at pairing: what its notes and tickets name,
    /// and what `names` keeps after it is unpaired.
    #[serde(default)]
    pub(in crate::server) assistant: String,
    #[serde(default)]
    pub(in crate::server) name: String,
    #[serde(default)]
    pub(in crate::server) switches: Switches,
    /// Waiting from a build that did not say: the safe reading.
    #[serde(default)]
    pub(in crate::server) stage: Stage,
    /// The three words, while waiting.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    words: Vec<String>,
    #[serde(default)]
    paired_ms: u64,
    #[serde(default)]
    pub(in crate::server) last_asked_ms: u64,
    /// Wrong words typed at the Mac so far.
    #[serde(default)]
    tries: u8,
    /// The connection this grant was turned on under (T-2072), on a board
    /// that took it from another board of this Mac with one press. Empty on
    /// a grant paired with a code, which is its own (`effective_connection`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    connection: String,
}

/// The connection a grant belongs to (T-2072): the one it was turned on
/// under, and for a grant paired with a code, itself. Typing three words
/// mints nothing, so a grant from before reads the same.
fn effective_connection(g: &AssistantGrant) -> String {
    if g.connection.is_empty() {
        g.id.to_hex()
    } else {
        g.connection.clone()
    }
}

/// A connection id as this build writes one: a grant's hex id.
fn connection_reads(text: &str) -> bool {
    (1..=64).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// A grant as the file holds it: every field may be absent, so one entry
/// that lacks its key or its id is that entry's loss alone (`grant`).
#[derive(Default, Deserialize)]
struct Entry {
    #[serde(default)]
    id: Option<BoardId>,
    #[serde(default)]
    device: Option<DeviceId>,
    #[serde(default)]
    public: Option<DevicePublic>,
    #[serde(default)]
    assistant: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    switches: Switches,
    #[serde(default)]
    stage: Stage,
    #[serde(default)]
    words: Vec<String>,
    #[serde(default)]
    paired_ms: u64,
    #[serde(default)]
    last_asked_ms: u64,
    #[serde(default)]
    tries: u8,
    #[serde(default)]
    connection: String,
}

impl Entry {
    /// The grant, when the entry is whole: its id, and a key the device id
    /// is the id of. An entry with no assistant id gets one of its own, so
    /// nothing it writes is read as another's.
    fn grant(self) -> Option<AssistantGrant> {
        let (id, device, public) = (self.id?, self.device?, self.public?);
        if device != public.id() {
            return None;
        }
        Some(AssistantGrant {
            id,
            device,
            public,
            assistant: if self.assistant.trim().is_empty() {
                ulid::Ulid::new().to_string()
            } else {
                self.assistant
            },
            name: wire::display_name(&self.name),
            switches: self.switches,
            stage: self.stage,
            words: self.words,
            paired_ms: self.paired_ms,
            last_asked_ms: self.last_asked_ms,
            tries: self.tries,
            connection: if connection_reads(&self.connection) {
                self.connection
            } else {
                String::new()
            },
        })
    }
}

/// The file as read: each grant and each owed device on its own, so one
/// that does not read costs nothing else.
#[derive(Default, Deserialize)]
struct Read {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    board: Option<BoardId>,
    #[serde(default)]
    host: Option<DeviceId>,
    #[serde(default)]
    grants: Vec<serde_json::Value>,
    #[serde(default)]
    names: BTreeMap<String, String>,
    #[serde(default)]
    owed: Vec<serde_json::Value>,
    #[serde(default)]
    board_name: String,
}

impl Read {
    /// What this build serves of it. An entry that is incomplete, repeats
    /// another's grant or key, or is past what a board holds is left out,
    /// and is gone from the file at its next write.
    fn saved(self) -> Saved {
        let mut grants: Vec<AssistantGrant> = Vec::new();
        for value in self.grants {
            let Some(g) = serde_json::from_value::<Entry>(value).ok().and_then(Entry::grant) else {
                continue;
            };
            if grants.len() < wire::GRANTS_MAX
                && !grants.iter().any(|o| o.id == g.id || o.device == g.device)
            {
                grants.push(g);
            }
        }
        let mut names = self.names;
        for g in &grants {
            names.entry(g.assistant.clone()).or_insert_with(|| g.name.clone());
        }
        Saved {
            schema: self.schema,
            board: self.board,
            host: self.host,
            grants,
            names,
            owed: self.owed.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect(),
            board_name: self.board_name,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    schema: u32,
    /// The Remote Control board and host key the grants were made under:
    /// under any other they are nobody's.
    #[serde(default)]
    board: Option<BoardId>,
    #[serde(default)]
    host: Option<DeviceId>,
    #[serde(default)]
    grants: Vec<AssistantGrant>,
    /// Every assistant this board ever paired, id → name, so what one wrote
    /// keeps its name after it is unpaired.
    #[serde(default)]
    names: BTreeMap<String, String>,
    /// Devices revoked whose shorter list the relay has not taken yet; to
    /// a relay that forgets a disconnected board (T-2072), until it says it
    /// forgot them.
    #[serde(default)]
    owed: Vec<DeviceId>,
    /// This board's name as an assistant is told it, for the offer another
    /// board of this Mac draws (T-2072). Written at every save.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    board_name: String,
}

struct Connection {
    grant: BoardId,
    device: DeviceId,
    channel: Channel,
}

struct Waiting {
    peer: String,
    state: Connection,
    welcome: Wire,
}

struct Code {
    invite: Invite,
    switches: Switches,
}

#[derive(Clone, Copy)]
struct HeldCopy {
    key: u64,
    sent: Instant,
}

#[derive(Default)]
pub(in crate::server) struct Assistants {
    stored: Saved,
    /// The file did not read: nothing is served and nothing is written.
    barred: bool,
    /// The file is behind memory: saved again on the tick.
    unsaved: bool,
    /// `last asked` moved since the file was written.
    asked_dirty: bool,
    code: Option<Code>,
    peers: HashMap<String, Connection>,
    /// Assistants just paired, welcomed once the relay took a list with them.
    welcomes: Vec<Waiting>,
    /// The assistant devices the publish in flight listed.
    in_flight: Vec<DeviceId>,
    /// The revocations that publish left out.
    in_flight_owed: Vec<DeviceId>,
    /// Each grant's offline copy as the relay holds it.
    copies: HashMap<BoardId, HeldCopy>,
    copy_next: Option<Instant>,
    /// When `last asked` last reached the file.
    asked_saved: Option<Instant>,
    /// What assistants filed and started, and the seats their starts hold.
    ops: operations::Operations,
    /// An assistant on one more board of this Mac (T-2072).
    attach: attach::Attach,
}

impl Assistants {
    /// The connection is new or gone: nothing of an assistant's is on it,
    /// and what the relay holds of its offline copies is unknown again.
    pub(super) fn reconnected(&mut self) {
        self.peers.clear();
        self.welcomes.clear();
        self.in_flight.clear();
        self.in_flight_owed.clear();
        self.copies.clear();
        self.copy_next = None;
        // A press the relay may have taken with its answer lost (T-2072):
        // nothing is saved for it, and the relay is told to forget it.
        if let Some(device) = self.attach.dropped() {
            self.owe(device);
            self.unsaved = true;
        }
        self.attach.listed = false;
    }

    /// The relay is to forget `device` on this board.
    fn owe(&mut self, device: DeviceId) {
        let owed = &mut self.stored.owed;
        if !owed.contains(&device) {
            owed.push(device);
        }
        if owed.len() > OWED_KEPT {
            let over = owed.len() - OWED_KEPT;
            owed.drain(..over);
        }
    }

    /// Keep a new grant's name for what it writes, the oldest unpaired
    /// names making room.
    fn remember(&mut self, g: &AssistantGrant) {
        self.stored.names.insert(g.assistant.clone(), g.name.clone());
        while self.stored.names.len() > NAMES_KEPT {
            // Ids are ULIDs: the first is the oldest pairing. One still
            // connected keeps its name however old it is.
            let held = |id: &String| {
                *id == g.assistant || self.stored.grants.iter().any(|o| o.assistant == *id)
            };
            let Some(oldest) = self.stored.names.keys().find(|id| !held(id)).cloned() else {
                break;
            };
            self.stored.names.remove(&oldest);
        }
    }
}

fn key_of(value: &impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

/// Why an agent needs the person, in one of the four words. A reason with
/// no word of its own takes the nearer of them.
fn needs_word(reason: mesimon_core::board::Reason) -> Needs {
    use mesimon_core::board::Reason::*;
    match reason {
        Permission | Trust | Auth => Needs::Permission,
        Plan => Needs::Plan,
        Question | Secret | Elicitation | QuotaResume | StartupModal | ResumeDialog => {
            Needs::Question
        }
    }
}

fn state_word(s: &SessionRecord) -> State {
    match s.state {
        SessionState::Spawning => State::Starting,
        SessionState::Running => State::Working,
        SessionState::RequiresAction { .. } => State::NeedsYou,
        SessionState::Idle { .. } => State::Idle,
        SessionState::Sleeping => State::Asleep,
        SessionState::Exited { .. } => State::Exited,
        SessionState::Failed { .. } => State::Failed,
        SessionState::Throttled => State::RateLimited,
        SessionState::Unknown { .. } => State::Unknown,
    }
}

/// Free text on its way to an assistant: the same boundary as any text that
/// leaves the process, line breaks kept, and a bound on its length.
fn outbound(text: &str) -> String {
    let clean = mesimon_core::text::scrub_lines(&mesimon_core::attachment::strip(text));
    mesimon_core::text::cap_bytes(&clean, WORDS_MAX_BYTES).to_string()
}

/// One line on its way to an assistant: a title, a tag, a name, a latest
/// line. An assistant is sent no attachment and told of none, so a marker
/// in such a line goes before the line does.
fn outbound_line(text: &str) -> String {
    mesimon_core::text::scrub_text(&mesimon_core::attachment::strip(text)).trim().to_string()
}

impl Daemon {
    /// Read `assistants.json` at start. A file that does not read bars the
    /// feature and is left as it is.
    pub(super) fn assistants_start(&mut self) {
        let a = &mut self.control.assistants;
        match std::fs::read(self.paths.state_dir.join(FILE)) {
            // The file as a whole must read and be this build's; a grant in
            // it that does not is skipped alone.
            Ok(bytes) => match serde_json::from_slice::<Read>(&bytes) {
                Ok(read) if read.schema <= SCHEMA => a.stored = read.saved(),
                _ => a.barred = true,
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => a.barred = true,
        }
        self.assistants_bind();
        self.assistants_expire(mesimon_core::clock::now_ms());
        self.assistant_ops_start();
        self.assistants_pointer_sync();
    }

    /// Grants made under another Remote Control board or host key are
    /// nobody's: dropped, their names kept. Called wherever that board may
    /// have changed.
    pub(super) fn assistants_bind(&mut self) {
        // An unreadable `mesophon.json` says nothing of the board: nothing
        // is dropped on its word.
        if self.control.barred || self.control.assistants.barred {
            return;
        }
        let now = self.control.stored.as_ref().map(|s| (s.board, s.host));
        let a = &mut self.control.assistants;
        if now == a.stored.board.zip(a.stored.host) {
            return;
        }
        let had = !a.stored.grants.is_empty() || !a.stored.owed.is_empty();
        a.stored.grants.clear();
        a.stored.owed.clear();
        a.copies.clear();
        a.code = None;
        // A press in flight was for the board that is gone.
        a.attach.dropped();
        (a.stored.board, a.stored.host) = (now.map(|n| n.0), now.map(|n| n.1));
        self.assistants_drop_connections(None);
        self.assistant_cancel_starts(None);
        self.assistant_asks_close(None, false);
        self.assistant_hand_answers_close(None, false);
        if had {
            self.assistants_save();
        }
    }

    fn assistants_save(&mut self) {
        if self.control.assistants.barred {
            return;
        }
        let board_name = self.assistant_board_name();
        let a = &mut self.control.assistants;
        a.stored.schema = SCHEMA;
        a.stored.board_name = board_name;
        let saved = serde_json::to_string(&a.stored).ok().is_some_and(|text| {
            store::write_atomic(&self.paths.state_dir.join(FILE), &text, 0o600).is_ok()
        });
        a.unsaved = !saved;
        if saved {
            a.asked_dirty = false;
            a.asked_saved = Some(Instant::now());
            self.assistants_pointer_sync();
        }
    }

    /// Why this board connects and answers no assistant now, if anything.
    pub(super) fn assistants_hold(&self) -> Option<&'static str> {
        if self.control.assistants.barred {
            Some(UNREADABLE)
        } else if self.team_state().is_some() {
            Some(NOT_SOLO)
        } else {
            None
        }
    }

    /// Whether assistants are served at all right now: Remote Control on
    /// under the identity it was enabled with, this board on one Mac, and
    /// the grants this board's.
    ///
    /// The host the saved files name is this Mac's own device key, read
    /// here and not off the connection: signed in again under another key,
    /// this Mac has an identity and is not that host, the relay connection
    /// is never made (`control_tick`), and no grant of the old host's is
    /// honoured for anything, a Resend of its answers included.
    fn assistants_served(&self) -> bool {
        let a = &self.control.assistants;
        let bound = self.control.stored.as_ref().map(|s| (s.board, s.host));
        let here = self.team.device().and_then(|d| d.keys()).map(|k| k.id());
        self.assistants_hold().is_none()
            && bound.is_some()
            && a.stored.board.zip(a.stored.host) == bound
            && self.control.identity.is_some()
            && bound.map(|(_, host)| host) == here
            && !self.control.barred
            && self.control_serving()
    }

    /// The grant as the file holds it now, waiting or connected.
    fn assistant_grant(&self, grant: BoardId, device: DeviceId) -> Option<&AssistantGrant> {
        if !self.assistants_served() {
            return None;
        }
        self.control.assistants.stored.grants.iter().find(|g| g.id == grant && g.device == device)
    }

    /// The requester, minted afresh from the grant as it stands: only a
    /// grant the person turned on is one, with its switches of this moment.
    pub(in crate::server) fn assistant_principal(
        &self,
        grant: BoardId,
        device: DeviceId,
    ) -> Option<Principal> {
        let g = self.assistant_grant(grant, device).filter(|g| g.stage == Stage::Active)?;
        Some(Principal::Assistant {
            assistant: g.assistant.clone(),
            grant: g.id.to_hex(),
            name: g.name.clone(),
            notes: g.switches.notes,
            starts: g.switches.starts,
            crown: g.switches.crown,
            hands: g.switches.hands,
        })
    }

    /// Whether `device` holds an assistant's grant here: such a key never
    /// pairs or connects as a phone.
    pub(super) fn assistant_holds(&self, device: DeviceId) -> bool {
        self.control.assistants.stored.grants.iter().any(|g| g.device == device)
    }

    /// The name an assistant's notes and tickets are read under, connected
    /// or long unpaired.
    pub(super) fn assistant_name(&self, assistant: &str) -> Option<&str> {
        self.control.assistants.stored.names.get(assistant).map(String::as_str)
    }

    /// Every name kept, for the board's own note rows.
    pub(super) fn assistant_names(&self) -> BTreeMap<String, String> {
        self.control.assistants.stored.names.clone()
    }

    /// What the standing code's assistant would be allowed.
    pub(super) fn assistant_code_switches(&self) -> Switches {
        self.assistant_code()
            .and(self.control.assistants.code.as_ref())
            .map(|c| c.switches)
            .unwrap_or_default()
    }

    pub(super) fn assistant_rows(&self) -> Vec<Row> {
        let now = mesimon_core::clock::now_ms();
        let ttl = wire::PAIRING_SECS * 1000;
        self.control
            .assistants
            .stored
            .grants
            .iter()
            .map(|g| Row {
                grant: g.id.to_hex(),
                name: g.name.clone(),
                stage: g.stage,
                switches: g.switches,
                last_asked_ms: (g.last_asked_ms > 0 && g.stage == Stage::Active)
                    .then_some(g.last_asked_ms),
                waits_secs: (g.stage == Stage::Waiting)
                    .then(|| (g.paired_ms + ttl).saturating_sub(now) / 1000),
                until_ms: (g.stage == Stage::Waiting).then_some(g.paired_ms + ttl),
                // How long each word is, never what it is: the words are
                // read in the person's own chat and nowhere on this Mac.
                word_lens: g.words.iter().map(|w| w.len() as u8).collect(),
                tries_left: (g.stage == Stage::Waiting)
                    .then(|| wire::CONFIRM_TRIES.saturating_sub(g.tries)),
                also: (g.stage == Stage::Active).then(|| self.assistant_also(g)).flatten(),
            })
            .collect()
    }

    pub(super) fn assistant_code(&self) -> Option<String> {
        self.control
            .assistants
            .code
            .as_ref()
            .filter(|c| Instant::now() < c.invite.expires && self.assistants_hold().is_none())
            .map(|c| wire::spell_code(&c.invite.code.encode()))
    }

    pub(super) fn assistant_code_until_ms(&self) -> Option<u64> {
        self.assistant_code().and(self.control.assistants.code.as_ref()).map(|c| c.invite.until_ms)
    }

    /// What the relay is told beside the phones: the assistants' devices,
    /// and the hash of the code that stands. Nothing while not served.
    pub(super) fn assistants_listed(&mut self) -> (Vec<DeviceId>, Option<String>) {
        if !self.assistants_served() {
            self.control.assistants.in_flight.clear();
            return (Vec::new(), None);
        }
        let a = &mut self.control.assistants;
        let devices: Vec<DeviceId> = a.stored.grants.iter().map(|g| g.device).collect();
        a.in_flight.clone_from(&devices);
        a.in_flight_owed.clone_from(&a.stored.owed);
        let code = a
            .code
            .as_ref()
            .filter(|c| Instant::now() < c.invite.expires)
            .map(|c| hex::encode(&c.invite.code.secret_hash()));
        (devices, code)
    }

    /// The relay took the list in flight: an assistant it lists is welcomed,
    /// and a revocation it left out is cleared there.
    pub(super) fn assistants_published(&mut self, served: Option<&[DeviceId]>) {
        // A relay that forgets a disconnected board says so itself
        // (`Forgotten`, T-2072): its taking a shorter list clears nothing.
        let forgets = self.control.attach_relay;
        let a = &mut self.control.assistants;
        let first = !std::mem::replace(&mut a.attach.listed, true);
        let listed = std::mem::take(&mut a.in_flight);
        let cleared = std::mem::take(&mut a.in_flight_owed);
        let before = a.stored.owed.len();
        if !forgets {
            a.stored.owed.retain(|d| !cleared.contains(d));
        }
        let changed = a.stored.owed.len() != before;
        let waiting = std::mem::take(&mut a.welcomes);
        let (answered, waiting): (Vec<_>, Vec<_>) =
            waiting.into_iter().partition(|w| listed.contains(&w.state.device));
        a.welcomes = waiting;
        let mut refused = Vec::new();
        for w in answered {
            if served.is_none_or(|s| s.contains(&w.state.device)) {
                self.control.assistants.peers.insert(w.peer, w.state);
                self.control.send(w.welcome);
            } else {
                self.control.send(Wire::Close { peer: w.peer });
                refused.push(w.state.grant);
            }
        }
        for grant in &refused {
            self.assistant_drop(*grant);
        }
        if changed || !refused.is_empty() {
            self.assistants_save();
        }
        // The first answer on this connection is when the offers are known
        // (T-2071): what they are made from is read now, and a page that
        // waits for them is told.
        if first {
            self.assistant_anchors_refresh();
        }
        if first || changed || !refused.is_empty() {
            self.broadcast();
        }
        self.assistants_forget_send();
    }

    /// Tell a relay that forgets a disconnected board (T-2072) which
    /// devices this board dropped. Sent after each list it takes and at
    /// each drop, until it names them back.
    pub(super) fn assistants_forget_send(&mut self) {
        if !self.attach_live() {
            return;
        }
        let owed = &self.control.assistants.stored.owed;
        if owed.is_empty() {
            return;
        }
        let devices = owed.iter().take(control::FORGET_MAX).copied().collect();
        self.control.send(Wire::Forget { devices });
    }

    /// The relay forgot these devices on this board: nothing is owed it
    /// for them.
    pub(super) fn assistants_forgotten(&mut self, devices: &[DeviceId]) {
        let a = &mut self.control.assistants;
        let before = a.stored.owed.len();
        a.stored.owed.retain(|d| !devices.contains(d));
        if a.stored.owed.len() != before {
            self.assistants_save();
            // More than one frame's worth was owed.
            self.assistants_forget_send();
        }
    }

    /// Close an assistant's connections: one grant's, or with `None` all.
    fn assistants_drop_connections(&mut self, grant: Option<BoardId>) {
        let a = &mut self.control.assistants;
        let gone: Vec<String> = a
            .peers
            .iter()
            .filter(|(_, p)| grant.is_none_or(|g| p.grant == g))
            .map(|(peer, _)| peer.clone())
            .chain(
                a.welcomes
                    .iter()
                    .filter(|w| grant.is_none_or(|g| w.state.grant == g))
                    .map(|w| w.peer.clone()),
            )
            .collect();
        a.welcomes.retain(|w| grant.is_some_and(|g| w.state.grant != g));
        for peer in gone {
            if self.control.assistants.peers.contains_key(&peer) {
                self.assistant_answer(&peer, 0, wire::Reply::Revoked);
                self.control.assistants.peers.remove(&peer);
            }
            self.control.send(Wire::Close { peer });
        }
    }

    /// A new connection: a copy the person turned off while this Mac was
    /// away may still be at the relay, so every connection empties it.
    pub(super) fn assistants_online(&mut self) {
        if !self.control.shelf_relay || !self.assistants_served() {
            return;
        }
        let empty: Vec<DeviceId> = self
            .control
            .assistants
            .stored
            .grants
            .iter()
            .filter(|g| g.stage != Stage::Active || !g.switches.offline)
            .map(|g| g.device)
            .collect();
        for device in empty {
            self.control.send(Wire::Shelve { device, keep: Vec::new(), item: None });
        }
        // And a copy this Mac could not replace while it was away (notes
        // turned off offline) is replaced now, not on the next tick.
        self.assistants_copy_tick();
    }

    pub(super) fn assistant_gone(&mut self, peer: &str) {
        let a = &mut self.control.assistants;
        a.peers.remove(peer);
        a.welcomes.retain(|w| w.peer != peer);
    }

    /// Take a grant off this board, its connections with it. The relay's
    /// part is owed until it takes a list without the device.
    fn assistant_drop(&mut self, grant: BoardId) -> bool {
        self.assistants_drop_connections(Some(grant));
        let a = &mut self.control.assistants;
        let Some(at) = a.stored.grants.iter().position(|g| g.id == grant) else { return false };
        let g = a.stored.grants.remove(at);
        a.copies.remove(&grant);
        a.owe(g.device);
        // Its starts that have not launched go with it (T-2050); an agent
        // already running keeps going. Its words to the crown still unsent
        // go too, and every answer kept for it (T-2062).
        self.assistant_cancel_starts(Some(grant));
        self.assistant_asks_close(Some(grant), false);
        // And its answers to the crown's hands not yet handed over (T-2066).
        self.assistant_hand_answers_close(Some(grant), false);
        true
    }

    /// Waiting grants nobody confirmed in ten minutes are dropped, and a
    /// code past its ten minutes with them.
    pub(super) fn assistants_expire(&mut self, now_ms: u64) {
        let ttl = wire::PAIRING_SECS * 1000;
        let expired: Vec<BoardId> = self
            .control
            .assistants
            .stored
            .grants
            .iter()
            .filter(|g| g.stage == Stage::Waiting && now_ms.saturating_sub(g.paired_ms) >= ttl)
            .map(|g| g.id)
            .collect();
        let code_over = self
            .control
            .assistants
            .code
            .as_ref()
            .is_some_and(|c| Instant::now() >= c.invite.expires);
        if code_over {
            self.control.assistants.code = None;
        }
        for grant in &expired {
            self.assistant_drop(*grant);
        }
        if !expired.is_empty() {
            self.assistants_save();
        }
        if !expired.is_empty() || code_over {
            self.control_publish();
            self.broadcast();
        }
    }

    /// Every tick: expiry, a save that failed or is due, and offline copies.
    pub(super) fn assistants_tick(&mut self) {
        self.assistant_ops_tick();
        if self.control.assistants.barred {
            return;
        }
        self.assistants_bind();
        let now = mesimon_core::clock::now_ms();
        self.assistants_expire(now);
        // A board that stopped being one Mac's while assistants were on it:
        // their connections close at once, their grants stay for the day
        // it is one Mac's again.
        if !self.assistants_served() && !self.control.assistants.peers.is_empty() {
            self.assistants_drop_connections(None);
            self.control_publish();
        }
        let a = &self.control.assistants;
        let asked_due = a.asked_dirty
            && a.asked_saved.is_none_or(|at| at.elapsed() >= Duration::from_millis(ASKED_SAVE_MS));
        if a.unsaved || asked_due {
            self.assistants_save();
        }
        self.assistants_copy_tick();
        self.assistants_attach_tick();
    }

    /// Remote Control was turned off: its board is gone, and every grant
    /// made under it with it. The names stay.
    pub(super) fn assistants_disabled(&mut self) {
        self.assistants_drop_connections(None);
        if self.control.assistants.barred {
            return;
        }
        // The relay drops each of them from its sign-in now, where it does
        // (T-2072): after this the board and its list are gone.
        if self.attach_live() {
            let a = &self.control.assistants.stored;
            let devices: Vec<DeviceId> =
                a.grants.iter().map(|g| g.device).chain(a.owed.iter().copied()).collect();
            for devices in devices.chunks(control::FORGET_MAX) {
                self.control.send(Wire::Forget { devices: devices.to_vec() });
            }
        }
        let a = &mut self.control.assistants;
        a.attach.dropped();
        a.stored.grants.clear();
        a.stored.owed.clear();
        (a.stored.board, a.stored.host) = (None, None);
        a.code = None;
        a.copies.clear();
        self.assistant_cancel_starts(None);
        self.assistant_asks_close(None, false);
        self.assistant_hand_answers_close(None, false);
        self.assistants_save();
    }

    // ---- the Mac's dialog ------------------------------------------------

    pub(super) fn assistant_local(&mut self, action: LocalAction) -> Result<(), String> {
        let grant_of = |text: &str| BoardId::parse(text).ok_or_else(|| "invalid grant".to_string());
        match action {
            LocalAction::AssistantPair { switches } => {
                if let Some(reason) = self.assistants_hold() {
                    return Err(reason.into());
                }
                if self.control.stored.is_none() {
                    return Err("turn Remote Control on first".into());
                }
                if let Some(reason) = self.control_pairing_hold() {
                    return Err(reason.into());
                }
                if !self.control.online {
                    return Err("connect Remote Control to its relay first".into());
                }
                self.assistants_bind();
                if self.control.assistants.stored.grants.len() >= wire::GRANTS_MAX {
                    return Err("this board holds as many assistants as it can".into());
                }
                let Some(keys) = self.control.keys.as_ref() else {
                    return Err("identity unavailable".into());
                };
                self.control.assistants.code = Some(Code {
                    invite: Invite::new(
                        InviteCode::mint(&keys.public()),
                        Duration::from_secs(wire::PAIRING_SECS),
                    ),
                    switches,
                });
                self.control_publish();
            }
            LocalAction::AssistantAttach { connection, switches } => {
                self.assistant_attach(&connection, switches)?;
            }
            LocalAction::AssistantCancel => {
                if self.control.assistants.code.take().is_some() {
                    self.control_publish();
                }
            }
            LocalAction::AssistantConfirm { grant, words } => {
                let id = grant_of(&grant)?;
                if let Some(reason) = self.assistants_hold() {
                    return Err(reason.into());
                }
                self.assistants_expire(mesimon_core::clock::now_ms());
                let grants = &mut self.control.assistants.stored.grants;
                let Some(at) = grants.iter().position(|g| g.id == id) else {
                    return Err("that assistant is no longer waiting: connect it again".into());
                };
                if grants[at].stage == Stage::Active {
                    return Ok(());
                }
                if !wire::words_match(&words, &grants[at].words) {
                    grants[at].tries += 1;
                    let spent = grants[at].tries >= wire::CONFIRM_TRIES;
                    if spent {
                        self.assistant_drop(id);
                        self.control_publish();
                    }
                    self.assistants_save();
                    return Err(if spent {
                        "those are not its words; the assistant was disconnected, connect it again"
                    } else {
                        "those are not the words this assistant was given"
                    }
                    .into());
                }
                let before = grants[at].clone();
                grants[at].stage = Stage::Active;
                grants[at].words.clear();
                grants[at].tries = 0;
                self.assistants_save();
                if self.control.assistants.unsaved {
                    // Not on: a grant the file does not hold is not one.
                    if let Some(g) =
                        self.control.assistants.stored.grants.iter_mut().find(|g| g.id == id)
                    {
                        *g = before;
                    }
                    return Err("could not save the assistant".into());
                }
                self.assistant_tell_stage(id);
            }
            LocalAction::AssistantSwitch { grant, switch, on } => {
                let id = grant_of(&grant)?;
                let a = &mut self.control.assistants;
                let Some(g) = a.stored.grants.iter_mut().find(|g| g.id == id) else {
                    return Err("that assistant is no longer connected".into());
                };
                if g.switches.get(switch) == on {
                    return Ok(());
                }
                let before = g.switches;
                g.switches.set(switch, on);
                let device = g.device;
                self.assistants_save();
                if self.control.assistants.unsaved && on {
                    // Turning on must reach the file; turning off holds in
                    // memory at once and is saved again on the tick.
                    if let Some(g) =
                        self.control.assistants.stored.grants.iter_mut().find(|g| g.id == id)
                    {
                        g.switches = before;
                    }
                    return Err("could not save the switch".into());
                }
                if switch == Switch::Offline {
                    self.control.assistants.copies.remove(&id);
                    self.control.assistants.copy_next = None;
                    if !on && self.control.online && self.control.shelf_relay {
                        self.control.send(Wire::Shelve { device, keep: Vec::new(), item: None });
                    }
                }
                if switch == Switch::Notes {
                    self.assistant_recopy(id, device);
                }
                // Off from this moment (T-2062): its words still on the
                // crown's card come off, and no answer is kept for it.
                if switch == Switch::Crown && !on {
                    self.assistant_asks_close(Some(id), true);
                }
                // Off from this moment (T-2066): an answer that waits for
                // the crown's session is over, and one going in is taken
                // back as far as it still can be. Turning it on again
                // revives neither.
                if switch == Switch::Hands && !on {
                    self.assistant_hand_answers_close(Some(id), true);
                }
            }
            LocalAction::AssistantRevoke { grant } => {
                let id = grant_of(&grant)?;
                let device = self
                    .control
                    .assistants
                    .stored
                    .grants
                    .iter()
                    .find(|g| g.id == id)
                    .map(|g| g.device);
                // Refused from this moment, whatever the file or relay do.
                if self.assistant_drop(id) {
                    if let Some(device) = device.filter(|_| {
                        self.control.online && self.control.shelf_relay && self.assistants_served()
                    }) {
                        self.control.send(Wire::Shelve { device, keep: Vec::new(), item: None });
                    }
                    self.assistants_save();
                    self.control_publish();
                }
            }
            _ => return Err("not an assistant action".into()),
        }
        Ok(())
    }

    /// A connected waiting assistant hears it was turned on.
    fn assistant_tell_stage(&mut self, grant: BoardId) {
        let Some(switches) = self
            .control
            .assistants
            .stored
            .grants
            .iter()
            .find(|g| g.id == grant)
            .map(|g| g.switches)
        else {
            return;
        };
        let peers: Vec<String> = self
            .control
            .assistants
            .peers
            .iter()
            .filter(|(_, p)| p.grant == grant)
            .map(|(peer, _)| peer.clone())
            .collect();
        for peer in peers {
            let reply = self.assistant_connected(switches);
            self.assistant_answer(&peer, 0, reply);
        }
    }

    fn assistant_board_name(&self) -> String {
        mesimon_core::text::scrub_text(&mesimon_core::boardlink::board_name(
            &self.paths.repo_root.to_string_lossy(),
        ))
    }

    fn assistant_connected(&self, switches: Switches) -> wire::Reply {
        wire::Reply::Connected { switches, board_name: Some(self.assistant_board_name()) }
    }

    // ---- the relay's frames ----------------------------------------------

    /// A device connecting: `true` when it is an assistant's to answer, by
    /// its grant or by the assistant's code its proof was made with. A phone
    /// is never answered here, and an assistant never by the phone's road.
    pub(super) fn assistant_peer(
        &mut self,
        peer: &str,
        device: DeviceId,
        name: &str,
        public: DevicePublic,
        proof: Option<&str>,
        challenge: ObjectId,
    ) -> bool {
        let held = self.assistant_holds(device);
        let coded = proof.is_some_and(|proof| {
            self.control
                .assistants
                .code
                .as_ref()
                .is_some_and(|c| c.invite.accepts(&public, proof, Instant::now()))
        });
        if !held && !coded {
            return false;
        }
        let close = |d: &mut Self| d.control.send(Wire::Close { peer: peer.into() });
        let a = &self.control.assistants;
        if device != public.id()
            || !self.assistants_served()
            || a.peers.len() + a.welcomes.len() >= 32
        {
            close(self);
            return true;
        }
        let paired = coded;
        let grant = if coded {
            // A key a phone holds here never becomes an assistant's.
            let phone = self
                .control
                .stored
                .as_ref()
                .is_some_and(|s| s.grants.iter().any(|g| g.device == device));
            let Some(code) = self.control.assistants.code.take().filter(|_| !phone) else {
                close(self);
                return true;
            };
            let a = &mut self.control.assistants;
            a.stored.grants.retain(|g| g.device != device);
            if a.stored.grants.len() >= wire::GRANTS_MAX {
                close(self);
                return true;
            }
            let random = ObjectId::random().0;
            let bytes = [random[0], random[1], random[2]];
            let g = AssistantGrant {
                id: BoardId::random(),
                device,
                public,
                assistant: ulid::Ulid::new().to_string(),
                name: wire::display_name(name),
                switches: code.switches,
                stage: Stage::Waiting,
                words: wire::confirmation_words(bytes),
                paired_ms: mesimon_core::clock::now_ms(),
                last_asked_ms: 0,
                tries: 0,
                connection: String::new(),
            };
            a.remember(&g);
            a.stored.owed.retain(|d| *d != device);
            a.stored.grants.push(g.clone());
            self.assistants_save();
            if self.control.assistants.unsaved {
                self.control.assistants.stored.grants.retain(|o| o.id != g.id);
                close(self);
                return true;
            }
            // The code is spent, and the relay hears the new list.
            self.control_publish();
            self.broadcast();
            g
        } else {
            let known = self
                .control
                .assistants
                .stored
                .grants
                .iter()
                .find(|g| g.device == device && g.public == public)
                .cloned();
            let Some(g) = known.filter(|_| proof.is_none() && self.control_live()) else {
                close(self);
                return true;
            };
            g
        };
        if !self.control.online {
            return true;
        }
        let (Some(s), Some(keys)) = (&self.control.stored, &self.control.keys) else {
            return true;
        };
        let ready = serde_json::to_value(wire::Answer {
            id: 0,
            reply: wire::Reply::Ready {
                incarnation: self.control.incarnation.to_hex(),
                stage: grant.stage,
                switches: grant.switches,
                board_name: Some(self.assistant_board_name()),
                notices: true,
            },
        })
        .unwrap_or_default();
        let Ok((channel, welcome)) = Channel::host(
            s.board,
            grant.id,
            self.control.incarnation,
            grant.public,
            keys,
            ready,
            challenge,
        ) else {
            return true;
        };
        let state = Connection { grant: grant.id, device, channel };
        let welcome = Wire::Welcome { peer: peer.into(), welcome: Box::new(welcome) };
        if paired {
            self.control.assistants.welcomes.push(Waiting { peer: peer.into(), state, welcome });
        } else {
            self.control.assistants.peers.insert(peer.into(), state);
            self.control.send(welcome);
        }
        true
    }

    fn assistant_answer(&mut self, peer: &str, id: u64, reply: wire::Reply) {
        let reply = match measure(&reply) {
            Some(n) if n <= BOARD_MAX_BYTES => reply,
            _ => wire::Reply::Unavailable { message: "the answer is too long to send".into() },
        };
        let Ok(value) = serde_json::to_value(wire::Answer { id, reply }) else { return };
        let (Some(p), Some(keys)) =
            (self.control.assistants.peers.get_mut(peer), self.control.keys.as_ref())
        else {
            return;
        };
        if let Ok(record) = p.channel.seal(keys, value) {
            self.control.send(Wire::Packet { peer: peer.into(), record });
        }
    }

    /// A sealed packet on a connection: `true` when the connection is an
    /// assistant's. It is read as an assistant's command and nothing else:
    /// a phone's request does not read, and is refused.
    pub(super) fn assistant_packet(
        &mut self,
        peer: &str,
        record: &mesimon_team::crypto::SealedRecord,
    ) -> bool {
        let Some(p) = self.control.assistants.peers.get_mut(peer) else { return false };
        let (grant, device) = (p.grant, p.device);
        let Ok(value) = p.channel.open(record) else {
            self.control.assistants.peers.remove(peer);
            self.control.send(Wire::Close { peer: peer.into() });
            return true;
        };
        // The grant as the file holds it now, before a word is read.
        if self.assistant_grant(grant, device).is_none() {
            self.assistant_answer(peer, 0, wire::Reply::Revoked);
            self.control.assistants.peers.remove(peer);
            self.control.send(Wire::Close { peer: peer.into() });
            return true;
        }
        let id = value.get("id").and_then(serde_json::Value::as_u64).unwrap_or(0);
        let Ok(command) = serde_json::from_value::<wire::Command>(value) else {
            let reply =
                wire::Reply::refused(Refusal::Invalid, "that is not an assistant's request");
            self.assistant_answer(peer, id, reply);
            return true;
        };
        if command.incarnation != self.control.incarnation.to_hex() || command.id == 0 {
            let reply = wire::Reply::refused(Refusal::Invalid, "stale or invalid request");
            self.assistant_answer(peer, command.id, reply);
            return true;
        }
        let reply = self.assistant_ask(grant, device, &command.ask);
        self.assistant_answer(peer, command.id, reply);
        true
    }

    /// One request against the grant as it stands: what a live connection
    /// and a collected letter both go through.
    pub(in crate::server) fn assistant_ask(
        &mut self,
        grant: BoardId,
        device: DeviceId,
        ask: &wire::Request,
    ) -> wire::Reply {
        let now = mesimon_core::clock::now_ms();
        let Some(g) = self.assistant_grant(grant, device).cloned() else {
            return wire::Reply::Revoked;
        };
        if let Some(stored) =
            self.control.assistants.stored.grants.iter_mut().find(|o| o.id == grant)
        {
            let old = stored.last_asked_ms;
            stored.last_asked_ms = now;
            self.control.assistants.asked_dirty = true;
            // The dialog's `last asked` follows within a minute.
            if now.saturating_sub(old) >= ASKED_SAVE_MS {
                self.broadcast();
            }
        }
        if g.stage == Stage::Waiting {
            let left = (g.paired_ms + wire::PAIRING_SECS * 1000).saturating_sub(now) / 1000;
            return match ask {
                wire::Request::Confirm {} if left > 0 => wire::Reply::Confirm {
                    words: g.words.clone(),
                    expires_secs: left,
                    board_name: Some(self.assistant_board_name()),
                },
                wire::Request::Confirm {} => wire::Reply::Revoked,
                _ => wire::Reply::refused(
                    Refusal::Waiting,
                    "this assistant is not turned on yet: ask for its confirmation words, show \
                     them to the person, and they type them on the Mac",
                ),
            };
        }
        let Some(by) = self.assistant_principal(grant, device) else {
            return wire::Reply::Revoked;
        };
        // Its two writes and their status (T-2050), each under the
        // operation id it carries; everything else is a read.
        match ask {
            wire::Request::File { operation, title, description, column, tags } => self
                .assistant_file(&g, &by, *operation, (title, description), column.as_deref(), tags),
            wire::Request::Start { operation, ticket } => {
                self.assistant_start(&g, &by, *operation, ticket)
            }
            wire::Request::Status { operation } => self.assistant_status(&g, *operation),
            wire::Request::AskCrown { operation, text, kind } => {
                self.assistant_ask_crown(&g, &by, *operation, text, *kind)
            }
            // The crown's raised hands (T-2066): read and answered live.
            wire::Request::CrownHands {} => self.assistant_crown_hands(&by),
            wire::Request::CrownHand { hand, revision } => {
                self.assistant_crown_hand(&by, hand, *revision)
            }
            wire::Request::AnswerHand { operation, hand, revision, reply, text, note } => self
                .assistant_answer_hand(
                    &g,
                    &by,
                    *operation,
                    hand,
                    *revision,
                    *reply,
                    text,
                    note.as_deref(),
                ),
            _ => self.assistant_read(&by, g.switches, ask),
        }
    }

    /// What a connected assistant is answered to a read, each through
    /// `authorize` with the requester just minted; an answer is built here,
    /// field by field, from the board itself.
    pub(in crate::server) fn assistant_read(
        &self,
        by: &Principal,
        switches: Switches,
        ask: &wire::Request,
    ) -> wire::Reply {
        let not_found = || wire::Reply::refused(Refusal::NotFound, "no such ticket on the board");
        match ask {
            wire::Request::Confirm {} => self.assistant_connected(switches),
            wire::Request::Board {} => self.assistant_board(by),
            wire::Request::Ticket { ticket } => {
                let Some(t) = self.assistant_ticket_of(ticket) else { return not_found() };
                let resource = Resource::Ticket { id: t.id };
                if authorize(by, &Action::Read, &resource).denied() {
                    return wire::Reply::Revoked;
                }
                let words = !authorize(by, &Action::ReadWords, &resource).denied();
                let description = words
                    .then(|| t.description())
                    .flatten()
                    .and_then(|meta| self.assistant_note_text(t.id, meta.id));
                wire::Reply::Ticket {
                    at: mesimon_core::clock::now_ms(),
                    card: self.assistant_card(t, words),
                    description,
                    notes: words.then(|| {
                        t.notes.iter().map(|n| self.assistant_note_line(t.id, n)).collect()
                    }),
                }
            }
            wire::Request::Note { ticket, note } => {
                let Some(t) = self.assistant_ticket_of(ticket) else { return not_found() };
                if authorize(by, &Action::ReadWords, &Resource::Ticket { id: t.id }).denied() {
                    return wire::Reply::refused(
                        Refusal::SwitchOff,
                        "the person has not let this assistant read notes or descriptions",
                    );
                }
                let meta = ulid::Ulid::from_string(note).ok().and_then(|id| t.note(id));
                match meta.and_then(|m| Some((m, self.assistant_note_text(t.id, m.id)?))) {
                    Some((meta, text)) => wire::Reply::Note {
                        ticket: t.short_key.clone(),
                        note: self.assistant_note_line(t.id, meta),
                        text,
                    },
                    None => wire::Reply::refused(Refusal::NotFound, "no such note on that ticket"),
                }
            }
            // Answered by `assistant_ask`, which holds the grant.
            wire::Request::File { .. }
            | wire::Request::Start { .. }
            | wire::Request::AskCrown { .. }
            | wire::Request::CrownHands {}
            | wire::Request::CrownHand { .. }
            | wire::Request::AnswerHand { .. }
            | wire::Request::Status { .. } => {
                wire::Reply::refused(Refusal::Invalid, format!("{} is not a read", ask.word()))
            }
        }
    }

    /// A ticket by its key (`T-12`) or its id, on the board and not archived.
    fn assistant_ticket_of(&self, ticket: &str) -> Option<&Ticket> {
        let by_id = ulid::Ulid::from_string(ticket).ok();
        self.board
            .tickets
            .iter()
            .find(|t| Some(t.id) == by_id || t.short_key.eq_ignore_ascii_case(ticket))
            .filter(|t| !t.is_archived())
    }

    fn assistant_note_line(
        &self,
        ticket: ulid::Ulid,
        meta: &mesimon_core::board::NoteMeta,
    ) -> NoteLine {
        // A note's name is its first line, cut at a cap: one that opens on
        // an attachment may hold half a marker no reader could recognise.
        // Such a name is taken again from the note without its attachments.
        let name = if meta.name.contains('[') || meta.name.contains("mesimon-") {
            match self.read_note(ticket, meta.id) {
                Response::Note { text, .. } => {
                    mesimon_core::board::note_name(&mesimon_core::attachment::strip(&text))
                }
                _ => "(note)".into(),
            }
        } else {
            meta.name.clone()
        };
        NoteLine {
            id: meta.id.to_string(),
            name: outbound_line(&name),
            by: mesimon_core::text::scrub_text(&self.control_author(meta)),
            at: mesimon_core::board::stamp_secs(&meta.edited_at).unwrap_or(0) * 1000,
        }
    }

    fn assistant_note_text(&self, ticket: ulid::Ulid, note: ulid::Ulid) -> Option<String> {
        match self.read_note(ticket, note) {
            Response::Note { text, .. } => Some(outbound(&text)),
            _ => None,
        }
    }

    /// One card, every field of it written here. `words` is the notes
    /// switch: the agent's latest line rides only with it, and is the
    /// agent's own reply or absent, never the prompt it was given.
    fn assistant_card(&self, t: &Ticket, words: bool) -> Card {
        let agent = self.board.live_agent(t.id).filter(|s| s.kind.is_agent());
        let needs = match agent.map(|s| &s.state) {
            Some(SessionState::RequiresAction { reason }) => Some(needs_word(*reason)),
            _ => t.attention_reason(&self.board.crown_waits).map(|_| Needs::Hand),
        };
        let latest = agent
            .filter(|_| words)
            .and_then(|s| self.control_reply_line(s))
            .map(|line| outbound_line(&line))
            .and_then(|line| mesimon_core::text::nonblank(&line));
        Card {
            key: t.short_key.clone(),
            title: outbound_line(&t.title),
            column: outbound_line(&t.column),
            tags: t.tags.iter().map(|g| outbound_line(&g.name)).collect(),
            state: agent.map_or(State::None, state_word),
            since: agent.and_then(|s| s.state_changed_at),
            needs,
            latest,
        }
    }

    /// The board in its own order, inside one answer's size: a board too
    /// long to send loses its tail and says how many tickets that was.
    pub(in crate::server) fn assistant_board(&self, by: &Principal) -> wire::Reply {
        if authorize(by, &Action::Read, &Resource::Board).denied() {
            return wire::Reply::Revoked;
        }
        let mut columns = Vec::new();
        let mut tickets = Vec::new();
        let mut omitted = 0;
        let mut left = BOARD_WORDS_BUDGET;
        for c in self.board.sorted_columns() {
            columns.push(mesimon_core::text::scrub_text(&c.name));
            for t in self.board.column_tickets(&c.name) {
                let resource = Resource::Ticket { id: t.id };
                if authorize(by, &Action::Read, &resource).denied() {
                    continue;
                }
                let words = !authorize(by, &Action::ReadWords, &resource).denied();
                let card = self.assistant_card(t, words);
                match measure(&card).filter(|n| *n < left && omitted == 0) {
                    Some(n) => {
                        left -= n + 1;
                        tickets.push(card);
                    }
                    None => omitted += 1,
                }
            }
        }
        wire::Reply::Board {
            at: mesimon_core::clock::now_ms(),
            board_name: Some(self.assistant_board_name()),
            columns,
            tickets,
            omitted,
        }
    }

    // ---- letters: what an assistant left while this Mac was away ----------

    /// One envelope from a device that holds an assistant's grant: `None`
    /// when the device is no assistant's. Opened with that grant alone, read
    /// as an assistant's letter alone, and answered against the grant as it
    /// stands now. A phone's letter under an assistant's grant does not
    /// read, and is refused.
    pub(super) fn assistant_mail(
        &mut self,
        board: BoardId,
        item: &control::MailItem,
    ) -> Option<(Wire, bool)> {
        let device = item.device;
        if !self.assistant_holds(device) {
            return None;
        }
        let id = item.envelope.id;
        let discard = (Wire::Discard { device, id }, false);
        let Some(g) = self
            .control
            .assistants
            .stored
            .grants
            .iter()
            .find(|g| g.device == device)
            .filter(|g| self.assistant_grant(g.id, device).is_some())
            .cloned()
        else {
            return Some(discard);
        };
        let Some(body) =
            self.control.keys.as_ref().and_then(|keys| {
                control::open_mail(board, g.id, &item.envelope, keys, &g.public).ok()
            })
        else {
            return Some(discard);
        };
        // Only a ticket to file waits at the relay; a read or a start is
        // asked live or not at all. A start that waited is never made
        // (T-2050): the Mac was away, and it is answered so.
        let reply = match serde_json::from_value::<wire::Letter>(body) {
            Ok(wire::Letter { ask: ask @ wire::Request::File { .. }, .. }) => {
                self.assistant_ask(g.id, device, &ask)
            }
            Ok(wire::Letter { ask: wire::Request::Start { .. }, .. }) => {
                wire::Reply::Unavailable { message: operations::START_WAITED.into() }
            }
            // Words for the crown are sent while the Mac is connected and
            // never wait (T-2062): the crown they were meant for may be
            // another by the time a letter is read.
            Ok(wire::Letter { ask: wire::Request::AskCrown { .. }, .. }) => {
                wire::Reply::Unavailable { message: operations::CROWN_WAITED.into() }
            }
            // A hand is read and answered while the Mac is connected
            // (T-2066): no hand's text waits at the relay, and no answer.
            Ok(wire::Letter {
                ask:
                    wire::Request::CrownHands {}
                    | wire::Request::CrownHand { .. }
                    | wire::Request::AnswerHand { .. },
                ..
            }) => Self::assistant_hand_waited(),
            Ok(_) => wire::Reply::refused(Refusal::Invalid, "only a ticket to file waits here"),
            Err(_) => wire::Reply::refused(Refusal::Invalid, "that is not an assistant's letter"),
        };
        let receipt = serde_json::to_value(&reply).ok().and_then(|body| {
            let keys = self.control.keys.as_ref()?;
            control::seal_receipt(board, g.id, id, keys, &g.public, body).ok()
        });
        Some(match receipt {
            Some(receipt) => (Wire::Collected { device, receipt: Box::new(receipt) }, false),
            None => discard,
        })
    }

    // ---- the offline copy -------------------------------------------------

    /// Each connected assistant whose person turned the offline copy on is
    /// left its own board at the relay, built for that grant with its own
    /// switches, sealed to its own key, in its own slot. Nothing of a
    /// phone's shelf is read or shared.
    fn assistants_copy_tick(&mut self) {
        if !(self.control.online && self.control.shelf_relay && self.assistants_served()) {
            return;
        }
        let now = Instant::now();
        let a = &self.control.assistants;
        let wanting: Vec<AssistantGrant> = a
            .stored
            .grants
            .iter()
            .filter(|g| g.stage == Stage::Active && g.switches.offline)
            .cloned()
            .collect();
        if wanting.is_empty() {
            return;
        }
        let unshelved = wanting.iter().any(|g| !a.copies.contains_key(&g.id));
        if a.copy_next.is_some_and(|n| now < n) && !unshelved {
            return;
        }
        self.control.assistants.copy_next = Some(now + OFFLINE_EVERY);
        for g in wanting {
            let Some(wire) = self.assistant_copy(&g, now) else { continue };
            self.control.send(wire);
        }
    }

    /// The notes switch moved: the copy at the relay was built under the
    /// other setting, and one built with notes on holds what the person
    /// just took back. It is replaced in this same step, or emptied where
    /// no copy can be built; never left for the tick, which a Mac put to
    /// sleep right after would not reach for up to seven days.
    fn assistant_recopy(&mut self, id: BoardId, device: DeviceId) {
        let a = &mut self.control.assistants;
        a.copies.remove(&id);
        a.copy_next = None;
        let wants = a
            .stored
            .grants
            .iter()
            .find(|g| g.id == id)
            .filter(|g| g.stage == Stage::Active && g.switches.offline)
            .cloned();
        let Some(g) = wants else { return };
        if !(self.control.online && self.control.shelf_relay && self.assistants_served()) {
            // Not reachable: the first thing a new connection does.
            return;
        }
        let wire = self.assistant_copy(&g, Instant::now()).unwrap_or(Wire::Shelve {
            device,
            keep: Vec::new(),
            item: None,
        });
        self.control.send(wire);
    }

    /// One grant's offline copy as a frame, when it is due: the board
    /// changed for this grant, or the copy it holds is five minutes old.
    fn assistant_copy(&mut self, g: &AssistantGrant, now: Instant) -> Option<Wire> {
        let by = self.assistant_principal(g.id, g.device)?;
        let held = self.assistant_board(&by);
        let wire::Reply::Board { board_name, columns, tickets, omitted, .. } = &held else {
            return None;
        };
        let key = key_of(&serde_json::to_string(&(board_name, columns, tickets, omitted)).ok()?);
        let was = self.control.assistants.copies.get(&g.id);
        if was.is_some_and(|c| c.key == key && now.duration_since(c.sent) < OFFLINE_REFRESH) {
            return None;
        }
        let at = mesimon_core::clock::now_ms();
        let words = matches!(by, Principal::Assistant { notes: true, .. });
        let body = serde_json::to_value(wire::OfflineCopy { at, held, words: Some(words) }).ok()?;
        let board = self.control.stored.as_ref()?.board;
        let keys = self.control.keys.as_ref()?;
        let slot = control::shelf_slot(g.id, OFFLINE_SLOT);
        let item = control::seal_shelf(board, g.id, slot, keys, &g.public, body).ok()?;
        self.control.assistants.copies.insert(g.id, HeldCopy { key, sent: now });
        Some(Wire::Shelve { device: g.device, keep: vec![slot], item: Some(Box::new(item)) })
    }
}

#[cfg(test)]
mod tests;
