//! Web Push is independent of open browser connections. The writer commits
//! intent before handing a sealed record to the existing control worker.
mod seal;
use super::*;
use mesimon_core::{
    notify::push::{Grace, Item, Levels, Tracker},
    text::scrub_text,
};
use std::collections::BTreeSet;
use uuid::Uuid;

const MAX_FLIGHTS: usize = 3;
const TIMEOUT_MS: u64 = 45_000;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Keys {
    p256dh: String,
    auth: String,
    topic_key: [u8; 32],
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Phone {
    revision: u64,
    subscription_id: Option<ObjectId>,
    keys: Option<Keys>,
    hide_details: bool,
    finished_turns: bool,
    status: String,
    last_test: Option<api::PushTestResult>,
    tracker: Tracker,
    batch: Option<Batch>,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Batch {
    id: Uuid,
    test: Option<Uuid>,
    serials: BTreeSet<u64>,
    finished: bool,
    generic: bool,
    attempts: u8,
    unknowns: u8,
    denied: bool,
    retry_at: u64,
}

impl Batch {
    /// Urgency and how long the push service keeps it. A test goes exactly as
    /// a raised hand does, or it proves nothing about one (T-2117). A finished
    /// turn may wait for a sleeping phone to wake, so it never spends a
    /// wake-up, but it is kept as long: late is fine, lost is not.
    fn delivery(&self) -> (&'static str, u32) {
        let urgency = if self.finished && self.test.is_none() { "normal" } else { "high" };
        (urgency, 86400)
    }
}

pub(super) fn validate(stored: &mut Stored) {
    for phone in stored.grants.iter_mut().filter_map(|g| g.push.as_mut()) {
        if phone.keys.as_ref().is_some_and(|k| {
            phone.subscription_id.is_none()
                || k.topic_key == [0; 32]
                || !seal::valid(&k.p256dh, &k.auth)
        }) {
            phone.gone();
        }
    }
}

impl Phone {
    fn gone(&mut self) {
        self.keys = None;
        self.batch = None;
        self.status = "gone".into();
    }
    fn ready(&self) -> bool {
        self.keys.is_some() && self.status != "needs_resubscribe"
    }
    fn reply(&self, available: bool) -> Reply {
        Reply::PushStatus {
            revision: self.revision,
            subscription_id: self.subscription_id.map(|s| s.to_hex()),
            hide_details: self.hide_details,
            finished_turns: self.finished_turns,
            available,
            status: if self.status.is_empty() { "off".into() } else { self.status.clone() },
            last_test: self.last_test.clone(),
        }
    }
}

struct Flight {
    id: ObjectId,
    device: DeviceId,
    grant: BoardId,
    revision: u64,
    subscription: ObjectId,
    batch: Uuid,
    sent: u64,
}

#[derive(Default)]
pub(super) struct SenderState {
    pub(super) enabled: bool,
    served: HashSet<(DeviceId, BoardId)>,
    flights: Vec<Flight>,
    grace: HashMap<BoardId, Grace>,
    wait_publish: HashMap<BoardId, u64>,
    pub(super) publish_number: u64,
    pause_until: u64,
}

impl SenderState {
    pub(super) fn connect(&mut self, enabled: bool) {
        *self = Self { enabled, ..Default::default() };
    }
    pub(super) fn invalidate(&mut self) {
        self.served.clear();
        self.flights.clear();
    }
    pub(super) fn published(
        &mut self,
        devices: &[DeviceId],
        grants: &[BoardId],
        served: &[DeviceId],
    ) {
        if !self.enabled {
            return;
        }
        self.served = devices
            .iter()
            .copied()
            .zip(grants.iter().copied())
            .filter(|(d, _)| served.contains(d))
            .collect();
        self.wait_publish.retain(|_, n| *n > self.publish_number);
    }
    pub(super) fn forget(&mut self, grant: BoardId) {
        self.served.retain(|(_, g)| *g != grant);
        self.flights.retain(|f| f.grant != grant);
        self.wait_publish.remove(&grant);
        self.grace.remove(&grant);
    }
}

fn reject(message: &str) -> Reply {
    Reply::Rejected { message: message.into() }
}

impl Daemon {
    fn push_available(&self, device: DeviceId, grant: BoardId) -> bool {
        self.control.online
            && self.control.push.enabled
            && self.control.push.served.contains(&(device, grant))
    }

    pub(super) fn phone_push(
        &mut self,
        by: &Principal,
        device: DeviceId,
        grant: BoardId,
        request: api::Request,
        operation: Option<Uuid>,
    ) -> Reply {
        if authorize(
            by,
            &Action::ManagePhonePush,
            &Resource::PhoneGrant { device: device.to_hex(), grant: grant.to_hex() },
        )
        .denied()
            || !self.control_live()
            || !self.control_admits(grant, device)
        {
            return Reply::Revoked;
        }
        let available = self.push_available(device, grant);
        let Some(mut stored) = self.control.stored.clone() else { return Reply::Revoked };
        let Some(g) = stored.grants.iter_mut().find(|g| g.id == grant && g.device == device) else {
            return Reply::Revoked;
        };
        let p = g.push.get_or_insert_with(Phone::default);
        use api::Request::{PushConfigure, PushDisable, PushStatus, PushTest};
        let expected = match &request {
            PushStatus => return p.reply(available),
            PushDisable { expected_revision }
            | PushConfigure { expected_revision, .. }
            | PushTest { expected_revision } => *expected_revision,
            _ => return Reply::Revoked,
        };
        if !available && !matches!(request, PushDisable { .. }) {
            return reject("push unavailable");
        }
        let next = p.revision.saturating_add(1);
        let mut reset = false;
        let reply = match request {
            PushConfigure {
                subscription_id, p256dh, auth, hide_details, finished_turns, ..
            } => {
                let Some(id) =
                    ObjectId::parse(&subscription_id).filter(|id| id.to_hex() == subscription_id)
                else {
                    return reject("invalid subscription");
                };
                let same = p.subscription_id == Some(id) && p.keys.is_some();
                if same && p.keys.as_ref().is_some_and(|k| k.auth != auth.0 || k.p256dh != p256dh.0)
                {
                    return reject("replacement requires a new subscription id");
                }
                if same && p.status == "needs_resubscribe" {
                    return p.reply(available);
                }
                let unchanged =
                    same && p.hide_details == hide_details && p.finished_turns == finished_turns;
                if !unchanged && expected != p.revision {
                    return reject("stale");
                }
                if !same {
                    if !seal::valid(&p256dh.0, &auth.0) {
                        return reject("invalid subscription keys");
                    }
                    let Some(topic_key) = seal::random() else { return reject("push unavailable") };
                    p.keys = Some(Keys { p256dh: p256dh.0, auth: auth.0, topic_key });
                    p.subscription_id = Some(id);
                }
                if !unchanged {
                    p.revision = next;
                    p.hide_details = hide_details;
                    p.finished_turns = finished_turns;
                    p.last_test = None;
                    p.batch = None;
                    reset = true;
                }
                if !unchanged || p.status == "denied" {
                    p.status = "on".into()
                }
                p.reply(available)
            }
            _ if expected != p.revision => return reject("stale"),
            PushDisable { .. } => {
                *p = Phone { revision: next, ..Default::default() };
                reset = true;
                p.reply(available)
            }
            PushTest { .. } => {
                let Some(operation) = operation else { return reject("operation required") };
                if !p.ready() {
                    return reject("phone notifications are off");
                }
                if p.last_test.as_ref().is_some_and(|t| t.operation == operation) {
                    return Reply::delivery("queued");
                }
                if p.last_test.as_ref().is_some_and(|t| t.outcome == "queued")
                    || p.batch.as_ref().is_some_and(|b| b.test.is_some())
                {
                    return reject("test already queued");
                }
                p.last_test = Some(api::PushTestResult { operation, outcome: "queued".into() });
                Reply::delivery("queued")
            }
            _ => return Reply::Revoked,
        };
        if self
            .control
            .stored
            .as_ref()
            .and_then(|s| s.grants.iter().find(|g| g.id == grant))
            .and_then(|g| g.push.as_ref())
            != Some(p)
        {
            if self.control_save(&stored).is_err() {
                return reject("could not save notification settings");
            }
            self.control.stored = Some(stored);
        }
        if reset {
            self.control.push.grace.remove(&grant);
        }
        if !matches!(reply, Reply::Delivery { .. }) {
            self.control.push.wait_publish.remove(&grant);
        }
        reply
    }

    pub(super) fn push_tick(&mut self, now: u64) {
        if self.control.barred
            || !self
                .control
                .stored
                .as_ref()
                .is_some_and(|s| s.grants.iter().any(|g| g.push.as_ref().is_some_and(Phone::ready)))
        {
            return;
        }
        let expired: Vec<_> = self
            .control
            .push
            .flights
            .iter()
            .filter(|f| now.saturating_sub(f.sent) >= TIMEOUT_MS)
            .map(|f| f.id)
            .collect();
        for id in expired {
            self.push_result(id, "unavailable", None, now)
        }
        let quiet = self.board_present(now);
        let levels =
            Levels::read_with_book(&self.board, Some(&self.tier_book()), &self.train_holding());
        let solo = self.seat_siblings().is_empty();
        let me = self.control_device_hex();
        let Some(stored) = self.control.stored.as_ref() else { return };
        let board = stored.board;
        let phones: Vec<_> = stored
            .grants
            .iter()
            .enumerate()
            .filter_map(|(i, g)| {
                Some((i, g.device, g.id, g.push.as_ref().filter(|p| p.ready())?.clone()))
            })
            .collect();
        let mut changed = false;
        let mut jobs = Vec::new();
        for (index, device, grant, mut phone) in phones {
            let visible = self
                .control
                .peers
                .values()
                .filter(|p| p.grant == grant && p.device == device && p.push_visible)
                .filter_map(|p| p.foreground.as_ref())
                .filter(|(_, at)| at.elapsed() < Duration::from_secs(15))
                .map(|(v, _)| *v)
                .collect();
            phone.tracker.observe(&levels, phone.finished_turns, quiet, &visible);
            let mut pending = phone.tracker.pending(&levels);
            if !solo {
                pending.retain(|_, item| {
                    self.seat_holder(item.ticket)
                        .is_some_and(|(owner, _)| Some(&owner) == me.as_ref())
                });
            }
            let due = self.control.push.grace.entry(grant).or_default().due(
                now,
                !pending.is_empty(),
                quiet,
            );
            let busy = self.control.push.flights.iter().any(|f| f.device == device);
            if !busy
                && phone.batch.as_ref().is_some_and(|b| {
                    b.test.is_none()
                        && (!phone.tracker.outstanding(&b.serials)
                            || ((!pending.is_empty()
                                || phone
                                    .last_test
                                    .as_ref()
                                    .is_some_and(|t| t.outcome == "queued"))
                                && !b.serials.iter().any(|id| pending.contains_key(id))))
                })
            {
                phone.batch = None;
            }
            let allowed = !busy
                && self.control.push.flights.len() + jobs.len() < MAX_FLIGHTS
                && self.push_available(device, grant)
                && self.control_live()
                && self.control_admits(grant, device)
                && !self.control.grants_unsaved
                && !self.control.push.wait_publish.contains_key(&grant)
                && now >= self.control.push.pause_until;
            if allowed {
                if phone.batch.is_none() {
                    let test = phone
                        .last_test
                        .as_ref()
                        .filter(|t| t.outcome == "queued")
                        .map(|t| t.operation);
                    if test.is_some() || due {
                        let finished = test.is_none() && pending.values().all(|item| item.finished);
                        let serials = pending
                            .iter()
                            .filter(|(_, item)| test.is_none() && item.finished == finished)
                            .map(|(s, _)| *s)
                            .collect();
                        phone.batch = Some(Batch {
                            id: Uuid::new_v4(),
                            test,
                            serials,
                            finished,
                            ..Default::default()
                        });
                    }
                }
                // A retry must cover only what can still be sent. An
                // uncertain stop remains open even when another item from
                // its digest is ready to be sent again.
                if let Some(batch) = phone.batch.as_mut() {
                    if batch.serials.iter().any(|s| pending.contains_key(s)) {
                        batch.serials.retain(|s| pending.contains_key(s));
                    }
                }
                if let Some(batch) =
                    phone.batch.as_ref().filter(|b| now >= b.retry_at && (b.test.is_some() || due))
                {
                    let items: Vec<_> =
                        batch.serials.iter().filter_map(|s| pending.get(s).copied()).collect();
                    if !items.is_empty() || batch.test.is_some() {
                        if let Some(job) = self.push_job(&phone, board, device, grant, &items, now)
                        {
                            jobs.push(job);
                        }
                    }
                }
            }
            let Some(old) = self.control.stored.as_mut().map(|s| &mut s.grants[index].push) else {
                return;
            };
            if old.as_ref() != Some(&phone) {
                *old = Some(phone);
                changed = true
            }
        }
        if changed {
            self.control_save_live()
        }
        if self.control.grants_unsaved {
            return;
        }
        for (flight, wire) in jobs {
            if self.control.jobs.as_ref().is_some_and(|tx| tx.try_send(wire).is_ok()) {
                self.control.push.flights.push(flight);
            }
        }
    }

    fn push_job(
        &self,
        p: &Phone,
        board: BoardId,
        device: DeviceId,
        grant: BoardId,
        items: &[&Item],
        now: u64,
    ) -> Option<(Flight, Wire)> {
        let batch = p.batch.as_ref()?;
        let keys = p.keys.as_ref()?;
        let subscription = p.subscription_id?;
        let plain = payload(
            &self.control.origin,
            board,
            &self.control_board_title(),
            &self.board,
            items,
            p.hide_details || batch.generic,
            batch.test,
        )?;
        let body = seal::encrypt(&keys.p256dh, &keys.auth, &plain)?;
        let topic = seal::topic(&keys.topic_key, batch.id.as_bytes());
        let (urgency, ttl) = batch.delivery();
        let id = ObjectId::random();
        Some((
            Flight {
                id,
                device,
                grant,
                subscription,
                revision: p.revision,
                batch: batch.id,
                sent: now,
            },
            Wire::PushSend {
                id,
                device,
                grant,
                subscription_id: subscription,
                body,
                topic,
                urgency: urgency.into(),
                ttl,
            },
        ))
    }

    pub(super) fn push_result(
        &mut self,
        id: ObjectId,
        word: &str,
        retry_after: Option<u32>,
        now: u64,
    ) {
        let state = &mut self.control.push;
        let Some(i) = state.flights.iter().position(|f| f.id == id) else { return };
        let f = state.flights.swap_remove(i);
        let Some(p) = self
            .control
            .stored
            .as_mut()
            .and_then(|s| s.grants.iter_mut().find(|g| g.device == f.device && g.id == f.grant))
            .and_then(|g| g.push.as_mut())
            .filter(|p| p.revision == f.revision && p.subscription_id == Some(f.subscription))
        else {
            return;
        };
        let Some(b) = p.batch.as_mut().filter(|b| b.id == f.batch) else { return };
        let mut publish = false;
        let mut retire = false;
        let mut pause = false;
        let word = match word {
            "accepted" | "busy" | "unavailable" | "rate_limited" | "denied" | "gone"
            | "needs_resubscribe" | "signing_error" | "lapsed" | "rejected" | "invalid" => word,
            _ => "unknown",
        };
        if let Some(test) = p.last_test.as_mut().filter(|t| Some(t.operation) == b.test) {
            test.outcome = word.into();
        }
        match word {
            "accepted" => {
                retire = true;
                p.status = "on".into()
            }
            "denied" => {
                p.status = word.into();
                publish = !b.denied;
                b.denied = true;
                // If another publish is outstanding, the repair must wait for
                // the one we queue behind it.
                state.wait_publish.insert(f.grant, state.publish_number + 1);
            }
            "gone" => p.gone(),
            "needs_resubscribe" => {
                p.status = word.into();
                p.batch = None;
            }
            "rejected" | "invalid" => {
                if b.generic {
                    self.feed.board("web_push", word, None);
                    retire = true;
                } else {
                    b.generic = true
                }
            }
            other => {
                b.attempts = b.attempts.saturating_add(1);
                let jitter = u64::from(id.0[0]) * 4;
                let delay = (1u64 << b.attempts.min(8)).max(u64::from(retry_after.unwrap_or(0)));
                b.retry_at = now.saturating_add(delay * 1000 + jitter);
                if matches!(other, "signing_error" | "lapsed") {
                    state.pause_until = b.retry_at.max(now.saturating_add(300_000));
                    pause = other == "lapsed";
                }
                if other == "unknown" {
                    b.unknowns = b.unknowns.saturating_add(1)
                }
                if b.unknowns >= 5 {
                    p.status = "unavailable".into();
                    retire = true;
                }
            }
        }
        if retire {
            if let Some(batch) = p.batch.take() {
                p.tracker.cover(&batch.serials);
                if batch.test.is_none() {
                    state.grace.remove(&f.grant);
                }
            }
        }
        self.control_save_live();
        if publish {
            self.control_publish()
        }
        if pause {
            self.team_on_lapse()
        }
    }
}

fn clipped(raw: &str, limit: usize) -> String {
    let mut text = scrub_text(raw);
    if text.len() > limit {
        let mut at = limit - 3;
        while !text.is_char_boundary(at) {
            at -= 1
        }
        text.truncate(at);
        text.push('…');
    }
    text
}

fn payload(
    origin: &str,
    board: BoardId,
    name: &str,
    data: &mesimon_core::board::Board,
    items: &[&Item],
    hidden: bool,
    test: Option<Uuid>,
) -> Option<Vec<u8>> {
    let uri = origin.parse::<http::Uri>().ok()?;
    let authority = uri.authority()?.as_str();
    if uri.scheme_str() != Some("https")
        || uri.host()?.is_empty()
        || authority.contains(['@', '\\', '%'])
        || ![format!("https://{authority}"), format!("https://{authority}/")]
            .iter()
            .any(|s| s == origin)
    {
        return None;
    }
    let mut navigate = format!("https://{authority}/#board={board}");
    // The board starts the text, not the title: a folded notification cuts the
    // title to a word or two, and the ticket's own are worth more there. A hidden notification does not name it.
    let name = scrub_text(name);
    let name = match name.trim() {
        n if n.is_empty() || hidden => "Mesimon",
        n => n,
    };
    let (title, body) = if let Some(operation) = test {
        // Which test this is, so the page can tell its own notification from
        // a real one and say when this phone showed it.
        navigate.push_str(&format!("&test={operation}"));
        (name.to_string(), "Phone notifications are on".to_string())
    } else {
        let first = *items.first()?;
        let ticket_count = items.iter().map(|i| i.ticket).collect::<BTreeSet<_>>().len();
        let agent_sessions: BTreeSet<Uuid> = items.iter().filter_map(|i| i.session).collect();
        let multi_agent = ticket_count == 1 && agent_sessions.len() > 1;
        let item = if multi_agent {
            items.iter().copied().find(|i| i.session.is_some()).unwrap_or(first)
        } else {
            items
                .iter()
                .copied()
                .find(|i| i.reason.starts_with("Hand raised: "))
                .or_else(|| items.iter().copied().find(|i| i.session.is_some()))
                .unwrap_or(first)
        };
        let t = data.ticket(item.ticket)?;
        navigate.push_str(&format!("&ticket={}", item.ticket));
        if let Some(session) = item.session {
            navigate.push_str(&format!("&session={session}"));
        }
        if hidden {
            (
                name.into(),
                if item.finished { "A turn finished" } else { "Your board needs you" }.into(),
            )
        } else if ticket_count > 1 {
            (
                name.into(),
                if item.finished {
                    format!("{ticket_count} tickets finished a turn")
                } else {
                    format!("{ticket_count} tickets need you")
                },
            )
        } else if multi_agent {
            let who = item
                .helper
                .as_deref()
                .or_else(|| item.session.and_then(|id| data.session(id)).map(|s| s.kind.word()))
                .unwrap_or("agent");
            let more = agent_sessions.len() - 1;
            let body = if item.finished {
                format!("{name} · {who} and {more} more finished a turn")
            } else {
                format!("{name} · {who} and {more} more need you")
            };
            (t.title.clone(), body)
        } else {
            (t.title.clone(), format!("{name} · {}", item.reason))
        }
    };
    let plain = serde_json::to_vec(&serde_json::json!({"web_push":8030,"notification":{
        "title":clipped(&title,240),"body":clipped(&body,480),"navigate":scrub_text(&navigate)
    }}))
    .ok()?;
    (plain.len() <= seal::LIMIT).then_some(plain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesimon_core::person_hand::OpenHand;

    #[test]
    fn a_crown_helpers_person_hand_names_the_helper_only_with_details() {
        let mut data = mesimon_core::board::Board::default();
        let ticket = ulid::Ulid(1);
        let id = Uuid::from_u128(2);
        let mut t = bare_ticket(ticket, "T-1", "Title");
        t.open_hands.push(OpenHand {
            id: "h".into(),
            by: mesimon_core::person_hand::author(id),
            reason: "Which rows?".into(),
            ..Default::default()
        });
        data.tickets.push(t);
        data.crown = Some(ticket);
        let mut helper = SessionRecord::new(
            id,
            SessionKind::Claude,
            ticket,
            vec![],
            "/".into(),
            SessionState::Sleeping,
        );
        helper.role = Some("Review".into());
        helper.started_by = data.crown;
        data.sessions.push(helper);
        let levels = Levels::read(&data, &[]);
        let mut tracker = Tracker::default();
        tracker.observe(&levels, false, false, &Default::default());
        let items = tracker.pending(&levels).into_values().collect::<Vec<_>>();
        assert_eq!(items.len(), 1);
        let body = |hidden| {
            let bytes = payload(
                "https://remote.example",
                BoardId::random(),
                "Simbly",
                &data,
                &items,
                hidden,
                None,
            )
            .unwrap();
            let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            value["notification"]["body"].clone()
        };
        assert_eq!(body(false), "Simbly · Hand raised: Review · Which rows?");
        assert_eq!(body(true), "Your board needs you");
    }

    #[test]
    fn only_scrubbed_title_and_reason_reach_the_declarative_notification() {
        let board = BoardId::random();
        let mut data = mesimon_core::board::Board::default();
        let ticket = ulid::Ulid(1);
        let mut t = bare_ticket(ticket, "T-1", "Title\u{202e}\n");
        t.open_hands.push(OpenHand {
            id: "h".into(),
            reason: format!("Which\u{202e} rows?\n{}", "😀".repeat(400)),
            ..Default::default()
        });
        data.tickets.push(t);
        let levels = Levels::read(&data, &[]);
        let mut tracker = Tracker::default();
        tracker.observe(&levels, false, false, &Default::default());
        let items = tracker.pending(&levels).into_values().collect::<Vec<_>>();
        let make = |origin, hidden| {
            payload(origin, board, "Sim\u{202e}bly\n", &data, &items, hidden, None)
        };
        let page = "https://remote.example";
        let read = |hidden| {
            serde_json::from_slice::<serde_json::Value>(&make(page, hidden).unwrap()).unwrap()
        };
        let detail = read(false);
        let n = &detail["notification"];
        assert_eq!(detail["web_push"], 8030);
        assert_eq!(detail.as_object().unwrap().len(), 2);
        assert_eq!(n.as_object().unwrap().len(), 3);
        assert_eq!(n["title"], "Title");
        let body = n["body"].as_str().unwrap();
        assert!(body.starts_with("Simbly · Hand raised: Which rows?😀") && body.len() <= 480);
        assert_eq!(n["navigate"], format!("{page}/#board={board}&ticket={ticket}"));
        let hidden = read(true).to_string();
        for canary in ["Title", "Which", "T-1", "Simbly"] {
            assert!(!hidden.contains(canary))
        }
        for bad in [
            "http://evil",
            "https://evil#x",
            "https://example.com/@foo",
            "https://user@other",
            "//example.com",
            "",
        ] {
            assert!(make(bad, false).is_none(), "{bad}");
        }
        let first =
            Item { ticket, session: None, helper: None, reason: "One".into(), finished: false };
        let other = Item {
            ticket: ulid::Ulid(2),
            session: None,
            helper: None,
            reason: "Two".into(),
            finished: false,
        };
        let done = Item { finished: true, ..first.clone() };
        let later = Item { finished: true, ..other.clone() };
        let words = |name, items: &[&Item], hidden, test| {
            let bytes = payload(page, board, name, &data, items, hidden, test).unwrap();
            let n = serde_json::from_slice::<serde_json::Value>(&bytes).unwrap();
            let word = |k: &str| n["notification"][k].as_str().unwrap().to_owned();
            (word("title"), word("body"))
        };
        let test = Some(Uuid::from_u128(7));
        // Every kind names the board first, and none does with details hidden.
        for (items, test, title, body, hidden_body) in [
            (&[&first][..], None, "Title", "Simbly · One", "Your board needs you"),
            (&[&done], None, "Title", "Simbly · One", "A turn finished"),
            (
                &[&first, &first, &other],
                None,
                "Simbly",
                "2 tickets need you",
                "Your board needs you",
            ),
            (&[&done, &later], None, "Simbly", "2 tickets finished a turn", "A turn finished"),
            (&[], test, "Simbly", "Phone notifications are on", "Phone notifications are on"),
        ] {
            assert_eq!(words("Simbly", items, false, test), (title.into(), body.into()));
            assert_eq!(words("Simbly", items, true, test), ("Mesimon".into(), hidden_body.into()));
        }
        assert_eq!(words(" \n", &[&first, &other], false, None).0, "Mesimon");
    }
    #[test]
    fn a_test_travels_as_a_raised_hand_does_and_names_itself() {
        let hand = Batch::default();
        let test = Batch { test: Some(Uuid::from_u128(7)), ..Default::default() };
        let finished = Batch { finished: true, ..Default::default() };
        assert_eq!(hand.delivery(), ("high", 86400));
        assert_eq!(test.delivery(), hand.delivery());
        assert_eq!(finished.delivery(), ("normal", 86400));

        let board = BoardId::random();
        let data = mesimon_core::board::Board::default();
        let bytes =
            payload("https://remote.example", board, "", &data, &[], false, test.test).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let n = &value["notification"];
        assert_eq!(n.as_object().unwrap().len(), 3);
        assert_eq!(n["body"], "Phone notifications are on");
        assert_eq!(
            n["navigate"],
            format!("https://remote.example/#board={board}&test={}", Uuid::from_u128(7))
        );
    }

    #[test]
    fn multi_agent_digest_picks_one_item_for_name_reason_and_link_and_respects_hide_details_and_session_foreground(
    ) {
        use mesimon_core::notify::push::Visible;
        use mesimon_core::tier::ActiveTier;

        let board = BoardId::random();
        let page = "https://remote.example";
        let mut data = mesimon_core::board::Board::default();
        let ticket = ulid::Ulid(42);
        let main_id = Uuid::from_u128(10);
        let h_astra_id = Uuid::from_u128(11);
        let h_fable_id = Uuid::from_u128(12);

        let mut t = bare_ticket(ticket, "T-42", "Export CSV");
        data.tickets.push(t.clone());

        let mut main_rec = SessionRecord::new(
            main_id,
            SessionKind::Claude,
            ticket,
            vec![],
            "/".into(),
            SessionState::Running,
        );
        main_rec.confidence = mesimon_core::board::Confidence::High;

        let mut h_astra = SessionRecord::new(
            h_astra_id,
            SessionKind::Claude,
            ticket,
            vec![],
            "/".into(),
            SessionState::RequiresAction { reason: mesimon_core::board::Reason::Permission },
        );
        h_astra.confidence = mesimon_core::board::Confidence::High;
        h_astra.role = Some("reviewer".into());
        h_astra.tier = "01ASTRA".into();
        h_astra.active_tier = Some(ActiveTier {
            name: "Astra".into(),
            model: Some("astra".into()),
            effort: mesimon_core::tier::Effort::High,
        });

        let mut h_fable = SessionRecord::new(
            h_fable_id,
            SessionKind::Codex,
            ticket,
            vec![],
            "/".into(),
            SessionState::RequiresAction { reason: mesimon_core::board::Reason::Plan },
        );
        h_fable.confidence = mesimon_core::board::Confidence::High;
        h_fable.role = Some("reviewer".into());
        h_fable.tier = "01FABLE".into();
        h_fable.active_tier = Some(ActiveTier {
            name: "Fable".into(),
            model: Some("fable".into()),
            effort: mesimon_core::tier::Effort::High,
        });

        data.sessions = vec![main_rec, h_astra, h_fable].into();

        // 1. Watching helper A (Astra) covers Astra ONLY and never suppresses helper B (Fable).
        let levels = Levels::read(&data, &[]);
        let mut tracker = Tracker::default();
        let vis_astra = BTreeSet::from([Visible::Helper(ticket, h_astra_id)]);
        tracker.observe(&levels, false, false, &vis_astra);
        let pending: Vec<_> = tracker.pending(&levels).into_values().collect();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].session, Some(h_fable_id));
        assert_eq!(pending[0].helper.as_deref(), Some("reviewer · Fable"));

        let single_json: serde_json::Value = serde_json::from_slice(
            &payload(page, board, "Simbly", &data, &pending, false, None).unwrap(),
        )
        .unwrap();
        assert_eq!(single_json["notification"]["title"], "Export CSV");
        assert_eq!(single_json["notification"]["body"], "Simbly · reviewer · Fable · PLAN");
        assert_eq!(
            single_json["notification"]["navigate"],
            format!("{page}/#board={board}&ticket={ticket}&session={h_fable_id}")
        );

        // 2. Legacy page with no session (`Visible::Ticket`) covers main + ticket items, NEVER helpers!
        let mut legacy_tracker = Tracker::default();
        data.tickets[0].woke_at = Some("@99".into());
        data.sessions[0].state =
            SessionState::RequiresAction { reason: mesimon_core::board::Reason::Question };
        let levels_all = Levels::read(&data, &[]);
        legacy_tracker.observe(
            &levels_all,
            false,
            false,
            &BTreeSet::from([Visible::Ticket(ticket)]),
        );
        let legacy_pending: Vec<_> = legacy_tracker.pending(&levels_all).into_values().collect();
        assert_eq!(
            legacy_pending.iter().map(|i| i.session).collect::<Vec<_>>(),
            vec![Some(h_astra_id), Some(h_fable_id)],
            "legacy Foreground without session covers main + snooze but leaves both helpers pending"
        );

        // 3. Multi-agent digest on one ticket: "Simbly · reviewer · Astra and 1 more need you",
        // and when Fable also has an open hand, ONE item (Fable's hand) is picked for name AND link!
        let digest_json: serde_json::Value = serde_json::from_slice(
            &payload(page, board, "Simbly", &data, &legacy_pending, false, None).unwrap(),
        )
        .unwrap();
        assert_eq!(digest_json["notification"]["title"], "Export CSV");
        assert_eq!(
            digest_json["notification"]["body"],
            "Simbly · reviewer · Astra and 1 more need you"
        );
        assert_eq!(
            digest_json["notification"]["navigate"],
            format!("{page}/#board={board}&ticket={ticket}&session={h_astra_id}")
        );

        // Hide details hides board name, ticket title/key, helper name, and reason.
        let hidden_str = String::from_utf8(
            payload(page, board, "Simbly", &data, &legacy_pending, true, None).unwrap(),
        )
        .unwrap();
        for secret in
            ["Simbly", "Export CSV", "T-42", "reviewer", "Astra", "Fable", "PLAN", "PERMISSION"]
        {
            assert!(!hidden_str.contains(secret), "leaked {secret} in {hidden_str}");
        }
        let hidden_json: serde_json::Value = serde_json::from_str(&hidden_str).unwrap();
        assert_eq!(hidden_json["notification"]["title"], "Mesimon");
        assert_eq!(hidden_json["notification"]["body"], "Your board needs you");
        assert_eq!(
            hidden_json["notification"]["navigate"],
            format!("{page}/#board={board}&ticket={ticket}&session={h_astra_id}")
        );

        // 4. Ticket-level items (hands, snooze, crown) are grouped by ticket (`session: None`)
        // and covered when watching ANY session of that ticket (including a helper!).
        t.woke_at = Some("@99".into());
        t.open_hands.push(OpenHand {
            id: "h-fable".into(),
            by: mesimon_core::person_hand::author(h_fable_id),
            reason: "Approve schema?".into(),
            ..Default::default()
        });
        data.tickets[0] = t;
        data.crown = Some(ticket);
        data.crown_wake_notice = Some(mesimon_core::board::CrownWakeNotice::Draft);
        let levels_grouped = Levels::read(&data, &[]);
        let mut all_tracker = Tracker::default();
        all_tracker.observe(&levels_grouped, false, false, &BTreeSet::new());
        let all_items: Vec<_> = all_tracker.pending(&levels_grouped).into_values().collect();
        for expected_prefix in ["Hand raised: ", "Snooze ended", "Your crown needs you"] {
            assert!(
                all_items.iter().any(|i| {
                    i.ticket == ticket
                        && i.session.is_none()
                        && i.reason.starts_with(expected_prefix)
                }),
                "expected ticket-level item (session: None) starting with {expected_prefix:?}"
            );
        }
        let mut helper_view_tracker = Tracker::default();
        helper_view_tracker.observe(
            &levels_grouped,
            false,
            false,
            &BTreeSet::from([Visible::Helper(ticket, h_astra_id)]),
        );
        let helper_view_pending: Vec<_> =
            helper_view_tracker.pending(&levels_grouped).into_values().collect();
        assert_eq!(
            helper_view_pending.iter().map(|i| i.session).collect::<BTreeSet<_>>(),
            BTreeSet::from([Some(main_id), Some(h_fable_id)]),
            "watching helper Astra covers Astra + ticket hands/snooze/crown, leaving only main and Fable"
        );
        assert_eq!(helper_view_pending.len(), 2);

        // When Fable stopped before Astra in arrival order, multi-agent digest picks Fable for BOTH name and link.
        let mut fable_first_tracker = Tracker::default();
        data.sessions[1].state = SessionState::Running; // Astra still running first
        let levels_fable_first = Levels::read(&data, &[]);
        fable_first_tracker.observe(
            &levels_fable_first,
            false,
            false,
            &BTreeSet::from([Visible::Ticket(ticket)]),
        );
        data.sessions[1].state =
            SessionState::RequiresAction { reason: mesimon_core::board::Reason::Permission };
        let levels_both = Levels::read(&data, &[]);
        fable_first_tracker.observe(
            &levels_both,
            false,
            false,
            &BTreeSet::from([Visible::Ticket(ticket)]),
        );
        let fable_first_pending: Vec<_> =
            fable_first_tracker.pending(&levels_both).into_values().collect();
        let fable_digest: serde_json::Value = serde_json::from_slice(
            &payload(page, board, "Simbly", &data, &fable_first_pending, false, None).unwrap(),
        )
        .unwrap();
        assert_eq!(
            fable_digest["notification"]["body"],
            "Simbly · reviewer · Fable and 1 more need you"
        );
        assert_eq!(
            fable_digest["notification"]["navigate"],
            format!("{page}/#board={board}&ticket={ticket}&session={h_fable_id}"),
            "name and deep-link must come from the exact same picked item"
        );
    }
}
