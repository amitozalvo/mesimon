//! The explorer: every order of the alphabet's events to a depth, each
//! distinct world once, every call judged; and long fixed-seed walks.
//!
//! Breadth first, so the first failure found is a shortest one, and
//! [`replay`] prints it: each event, what was asked of the machine, what it
//! answered, and the record after.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::time::Instant;

use super::super::*;
use super::laws::{advance, outcome, record, Failure, Kind};
use super::world::{Ak, Wd, World, START, W};
use super::Machine;

/// The events the fast run explores exhaustively: one screen, one crown,
/// the moves of step 1 and step 2, both transports, a crash.
pub fn core() -> Vec<W> {
    vec![
        W::Raise(Wd::A, Ak::None),
        W::Raise(Wd::A, Ak::YesNo),
        W::Raise(Wd::B, Ak::None),
        W::RetryRaise,
        W::CrownReads,
        W::Pass,
        W::Lower,
        W::CrownAnswer,
        W::CrownLine(Ak::YesNo),
        W::Sees(0),
        W::Answer(0),
        W::Undo(0),
        W::TakeUp(0),
        W::Dismiss(0),
        W::HandBack(0),
        W::Commit,
        W::Compose,
        W::CrownReceipt,
        W::Submit,
        W::Enqueue,
        W::WorkerReceipt,
        W::DeliveryLost,
        W::ToBoundary,
        W::BeforeBoundary,
        W::CrownParks,
        W::CrownWakes,
        W::Crash,
    ]
}

/// Everything.
pub fn full() -> Vec<W> {
    let mut all = core();
    all.extend([
        W::Raise(Wd::A, Ak::Tick),
        W::Raise(Wd::B, Ak::YesNo),
        W::Raise(Wd::A, Ak::Pick),
        W::Raise(Wd::A, Ak::Text),
        W::RetryOlder,
        W::RetryFirst,
        W::KeylessRaise(Wd::A),
        W::EmptyKeyRaise(Wd::A),
        W::CrownLine(Ak::None),
        W::RetryLine,
        W::QueueLine,
        W::QueuedLineArrives,
        W::CrownAnswerBad,
        W::Sees(1),
        W::Answer(1),
        W::AnswerBad(0),
        W::AnswerNo(0),
        W::PickSecond(0),
        W::ReplayAnswer(0),
        W::Undo(1),
        W::SendWords(0),
        W::PaneEntered(0),
        W::PaneLeft(0),
        W::Dismiss(1),
        W::HandBack(1),
        W::Archive(0),
        W::Resend(0),
        W::Arrived(0),
        W::Drop(0),
        W::ScreenGone(0),
        W::SentenceLost,
        W::ComposeFirstOutcome,
        W::OtherNews,
        W::ReceiptLost,
        W::WrongReceipt,
        W::Resubmit,
        W::PrepareSubmit,
        W::SubmitPrepared,
        W::Ghost,
        W::TurnEdge,
        W::Notice,
        W::Question,
        W::PaneWords,
        W::PastBoundary,
        W::ClockBack,
        W::ElapseUndoWindow,
        W::CrownSupervised,
        W::CrownAutonomous,
        W::CrownUnwatches,
        W::CrownWatches,
        W::CrownLosesTools,
        W::CrownAdopted,
        W::CrownOldContract,
        W::Uncrown,
        W::CrownMoves,
        W::CrownSessionNew,
        W::CrownSessionUnknown,
        W::WorkerParks,
        W::WorkerWakes,
        W::WorkerNew,
        W::WorkerGone,
        W::CrashWithLedger,
        W::Downgrade,
        W::DowngradeLowered,
        W::SaveFails,
        W::Tick,
        W::ItemPerson,
        W::ItemAgent,
        W::ItemAgain,
        W::AgentTicks,
        W::AgentRemoves,
        W::PersonTicks,
        W::AgentUnticks,
        W::PersonUnticks,
        W::BulkArchive,
        W::CrownArchive,
        W::Restore,
    ]);
    all
}

/// Two worlds with the same key behave the same from here on: times are
/// kept as ages, ids and keys are renamed in order of appearance, and what
/// can no longer be referred to is dropped.
pub fn key(w: &World) -> u128 {
    let mut c = w.clone();
    let now = c.now;
    let age = |t: &mut u64| *t = now.wrapping_sub(*t);
    let live = c.hand().map(|h| (h.id.clone(), h.rev));
    if let Some(h) = c.hands.raised.as_mut() {
        h.at.clear();
        if h.to == HandTo::Crown {
            age(&mut h.since);
        } else {
            h.since = 0;
        }
        if let Some(t) = h.unable_since.as_mut() {
            age(t);
        }
        if let Some(p) = h.pending.as_mut() {
            age(&mut p.at);
        }
    }
    for d in c.hands.hand_done.iter_mut() {
        if let Some(t) = d.owe_worker.as_mut().and_then(|w| w.submitted_at.as_mut()) {
            age(t);
        }
    }
    for i in c.hands.items.iter_mut() {
        i.done_at = i.done_at.map(|_| 0);
    }
    // A key nobody can send again, and evidence about a hand or a rev that
    // is gone, change nothing ahead.
    let retryable: Vec<String> = c
        .calls
        .iter()
        .flatten()
        .chain(c.first_call.iter())
        .map(|call| call.key.clone())
        .chain(c.line_key.clone())
        .collect();
    for k in &mut c.hands.closed_keys {
        if !retryable.contains(&k.key) {
            // Its position still determines when an older, retryable key is
            // evicted. Only its identity and receipt are unobservable.
            k.key.clear();
            k.id.clear();
            k.ended = Ended::Replaced;
        }
    }
    c.named.retain(|(_, id, rev)| live.as_ref().is_some_and(|(i, r)| i == id && r == rev));
    // Words that can no longer be owed can no longer be sent twice.
    let owed: Vec<String> =
        c.hands.hand_done.iter().filter(|d| d.owe_worker.is_some()).map(|d| d.id.clone()).collect();
    c.sent.retain(|(id, _)| owed.contains(id));
    c.disk = Hands::default();
    c.now = (now < START) as u64;
    c.next = 0;
    let text = rename(&format!("{c:?}"));
    let hash = |salt: u8| {
        let mut h = DefaultHasher::new();
        salt.hash(&mut h);
        text.hash(&mut h);
        h.finish() as u128
    };
    hash(1) << 64 | hash(2)
}

/// `"h12"`, `"k3"`, `"i7"` become `"h0"`, `"k1"`, … in order of appearance.
fn rename(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut seen: Vec<&str> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'"' && i + 2 < b.len() && matches!(b[i + 1], b'h' | b'k' | b'i') {
            let mut j = i + 2;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 2 && j < b.len() && b[j] == b'"' {
                let id = &s[i + 1..j];
                let n = seen.iter().position(|x| *x == id).unwrap_or_else(|| {
                    seen.push(id);
                    seen.len() - 1
                });
                let _ = write!(out, "\"{}{n}\"", b[i + 1] as char);
                i = j + 1;
                continue;
            }
        }
        let ch = s[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// What one depth of the search cost.
#[derive(Debug, Clone, Copy)]
pub struct Level {
    pub depth: usize,
    /// Distinct worlds first reached at this depth.
    pub states: usize,
    /// Events tried from the depth before.
    pub transitions: usize,
    pub ms: u128,
    /// The budget ran out inside this depth: its counts are a lower bound.
    pub cut: bool,
}

/// Every order of `alphabet` from `start` to `depth`, each distinct world
/// once. The first failure is a shortest one. The search stops, inside a
/// depth if need be, once `budget_ms` is spent.
pub fn search<M: Machine + ?Sized>(
    m: &M,
    start: &World,
    alphabet: &[W],
    depth: usize,
    budget_ms: u128,
) -> (Vec<Level>, Option<Failure>) {
    let began_all = Instant::now();
    // A node is its parent and the event that reached it; only the frontier
    // keeps whole worlds.
    let mut nodes: Vec<(u32, W)> = vec![(0, W::Crash)];
    let mut seen: HashSet<u128> = HashSet::from([key(start)]);
    let mut frontier: Vec<(u32, World)> = vec![(0, start.clone())];
    let mut levels = Vec::new();
    let path = |nodes: &[(u32, W)], mut at: u32, last: W| {
        let mut p = vec![last];
        while at != 0 {
            p.push(nodes[at as usize].1);
            at = nodes[at as usize].0;
        }
        p.reverse();
        p
    };
    for d in 1..=depth {
        let began = Instant::now();
        let mut next = Vec::new();
        let mut transitions = 0;
        let mut cut = false;
        for (at, world) in &frontier {
            if began_all.elapsed().as_millis() > budget_ms {
                cut = true;
                break;
            }
            for ev in alphabet.iter().copied().filter(|ev| world.enabled(*ev)) {
                transitions += 1;
                match advance(m, world, ev) {
                    Ok(after) => {
                        if seen.insert(key(&after)) {
                            nodes.push((*at, ev));
                            next.push((nodes.len() as u32 - 1, after));
                        }
                    }
                    Err((kind, detail)) => {
                        let failure = Failure { kind, detail, path: path(&nodes, *at, ev) };
                        return (levels, Some(failure));
                    }
                }
            }
        }
        let ms = began.elapsed().as_millis();
        levels.push(Level { depth: d, states: next.len(), transitions, ms, cut });
        frontier = next;
        if frontier.is_empty() || cut {
            break;
        }
    }
    (levels, None)
}

/// `walks` random walks of `steps` events each, the same every run.
pub fn walk<M: Machine + ?Sized>(
    m: &M,
    start: &World,
    alphabet: &[W],
    walks: usize,
    steps: usize,
    seed: u64,
) -> Option<Failure> {
    let mut x = seed | 1;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for _ in 0..walks {
        let mut world = start.clone();
        let mut path = Vec::new();
        for _ in 0..steps {
            let able: Vec<W> = alphabet.iter().copied().filter(|ev| world.enabled(*ev)).collect();
            let ev = able[next() as usize % able.len()];
            path.push(ev);
            match advance(m, &world, ev) {
                Ok(after) => world = after,
                Err((kind, detail)) => return Some(Failure { kind, detail, path }),
            }
        }
    }
    None
}

/// The replay of a path: each event, each call into the machine with what
/// it answered, and the record after.
pub fn replay<M: Machine + ?Sized>(m: &M, start: &World, path: &[W]) -> String {
    let mut out = String::new();
    let mut world = start.clone();
    let _ = writeln!(out, "  start: {}", facts(&world));
    for (n, ev) in path.iter().enumerate() {
        let stepped = world.step(m, *ev);
        let _ = writeln!(out, "{:>3}. {ev:?}", n + 1);
        for call in &stepped.calls {
            let quiet = call.event == Event::Settle
                && call
                    .result
                    .as_ref()
                    .is_ok_and(|a| a.hands == call.before && a.effects.is_empty());
            if !quiet {
                let _ = writeln!(out, "       {:?}", call.event);
                let _ = writeln!(out, "         -> {}", outcome(&call.result));
                if call.save_failed {
                    let _ = writeln!(out, "         save failed; caller refused");
                }
            }
        }
        for (_, problem) in &stepped.problems {
            let _ = writeln!(out, "       !! {problem}");
        }
        world = stepped.world;
        let _ = writeln!(out, "       record: {}", record(&world.hands));
        let _ = writeln!(out, "       facts:  {}", facts(&world));
        if !world.sentences.is_empty() || !world.deliveries.is_empty() || !world.outbox.is_empty() {
            let _ = writeln!(
                out,
                "       transport: crown {:?}; worker {:?}; saved, not yet sent {:?}",
                world.sentences, world.deliveries, world.outbox
            );
        }
        if world.settle_owed {
            let _ = writeln!(out, "       the board's own pass is owed: its save failed");
        }
    }
    out
}

fn facts(w: &World) -> String {
    let crown = match w.crown {
        None => "no crown".to_string(),
        Some(c) => {
            let t = w.terms;
            let mut s = format!("crown {} conversation {}", c + 1, w.crown_generation[c as usize]);
            for (off, name) in [
                (!w.crown_identified, "no conversation address"),
                (!t.live, "parked"),
                (!t.autonomous, "supervised"),
                (!t.watches && !t.started, "not watching"),
                (!t.tools, "no tools"),
                (!t.spawned, "adopted"),
                (!t.contract, "old contract"),
            ] {
                if off {
                    let _ = write!(s, ", {name}");
                }
            }
            s
        }
    };
    let worker = match w.worker {
        None => "no worker".to_string(),
        Some(g) => format!("worker {g}{}", if w.worker_parked { " parked" } else { "" }),
    };
    format!(
        "now {:+} ms, {crown}, {worker}{}",
        w.now as i64 - START as i64,
        if w.archived { ", archived" } else { "" }
    )
}

impl Failure {
    /// The whole report: what broke, and the shortest way there.
    pub fn report<M: Machine + ?Sized>(&self, m: &M, start: &World) -> String {
        let what = match &self.kind {
            Kind::Row(row) => format!("table row `{row}`"),
            Kind::NoRow => "no table row".into(),
            Kind::Law(n) => format!("law of invariant {n}"),
            Kind::Inv(n) => format!("invariant {n}"),
            Kind::View => "the view (invariant 11)".into(),
            Kind::Save => "save, then commit (invariant 9)".into(),
            Kind::RoundTrip => "round trip (invariant 10)".into(),
            Kind::See(what) => format!("script expectation: {what}"),
            Kind::Stuck => "a script step that cannot happen here".into(),
        };
        format!(
            "{} failed: {what}\n{}\nreplay ({} events):\n{}",
            m.name(),
            self.detail,
            self.path.len(),
            replay(m, start, &self.path)
        )
    }
}
