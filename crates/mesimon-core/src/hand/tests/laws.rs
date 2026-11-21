//! The judges. Two oracles look at every call into the machine:
//!
//! 1. **The laws**: the plan's invariants as predicates over one transition
//!    (what it was, the event, what it became). They know no row of the
//!    table; they would hold for any correct reducer.
//! 2. **The table**: the one expected outcome of that event in that state.
//!
//! And after every world event, on the settled record: `hand::check`, the
//! machine's `view` against the tester's, memory against disk, and the
//! "crown decides" offer against its acceptance.

use super::super::*;
use super::table;
use super::world::{Call, World, W};
use super::Machine;

/// What kind of failure, so a test can say which one it expects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// The outcome differs from the table's row.
    Row(&'static str),
    /// No row answers this event here.
    NoRow,
    /// A law over one transition; the number is the plan's invariant.
    Law(u8),
    /// `hand::check` on the settled record.
    Inv(u8),
    /// The machine's view differs from the tester's (invariant 11).
    View,
    /// The daemon's copy ran ahead of the disk (invariant 9).
    Save,
    /// The saved record does not read back (invariant 10).
    RoundTrip,
    /// A script's own expectation.
    See(&'static str),
    /// A script's step cannot happen where the script put it.
    Stuck,
}

#[derive(Debug, Clone)]
pub struct Failure {
    pub kind: Kind,
    pub detail: String,
    pub path: Vec<W>,
}

type Verdict = Result<(), (Kind, String)>;

fn law(n: u8, what: impl Into<String>) -> Verdict {
    Err((Kind::Law(n), what.into()))
}

fn token_of(ev: &Event) -> Option<&Token> {
    match ev {
        Event::Pass { token, .. }
        | Event::CrownLower { token, .. }
        | Event::CrownAnswer { token, .. }
        | Event::Answer { token, .. }
        | Event::Undo { token, .. }
        | Event::Commit { token, .. }
        | Event::TakeUp { token, .. }
        | Event::Dismiss { token }
        | Event::HandBack { token } => Some(token),
        _ => None,
    }
}

fn names_done(ev: &Event, id: &str) -> bool {
    match ev {
        Event::Received { done, .. } => done == id,
        Event::Arrived { debt } | Event::Drop { debt } => debt.done == id,
        _ => false,
    }
}

/// The laws over one transition.
pub fn laws(c: &Call) -> Verdict {
    let (before, ev, env) = (&c.before, &c.event, &c.env);
    let was = before.raised.as_ref();
    let after = match &c.result {
        Ok(applied) => &applied.hands,
        Err(refusal) => {
            if matches!(ev, Event::Raise { .. }) && env.on_board {
                return law(5, format!("a raise on a board ticket was refused: {refusal:?}"));
            }
            if matches!(
                ev,
                Event::Settle | Event::Load { .. } | Event::Witnessed(_) | Event::Told { .. }
            ) {
                return law(0, format!("the board's own pass was refused: {refusal:?}"));
            }
            return Ok(());
        }
    };
    let is = after.raised.as_ref();
    let changed = after != before;

    // 4, 5: an act changes only the record its token names, at its rev.
    if let Some(t) = token_of(ev) {
        if changed {
            match was {
                Some(h) if h.id == t.id && h.rev == t.rev => {}
                Some(h) if h.id == t.id => {
                    return law(
                        5,
                        format!("{t} is stale (the hand is at {}) and changed it", h.token()),
                    )
                }
                _ => return law(4, format!("{t} names no open hand and changed the record")),
            }
        }
    }
    // 4, 15: a raise is the same raise by its key, and by nothing else.
    if let Event::Raise { id, key, .. } | Event::CrownLine { id, key, .. } = ev {
        // A key that is the empty string is no key: such a call is always new.
        let known = key.as_ref().filter(|k| !k.is_empty()).is_some_and(|k| {
            was.is_some_and(|h| &h.key == k) || before.closed_keys.iter().any(|c| &c.key == k)
        });
        if known && changed {
            return law(15, "a raise with a kept key changed the record");
        }
        if !known && is.map(|h| &h.id) != Some(id) {
            return law(4, "a new call did not make a new hand");
        }
    }
    // 6: a hand ends only by a named end.
    if let Some(h) = was.filter(|h| !h.id.is_empty()) {
        if is.map(|n| &n.id) != Some(&h.id) {
            let named = matches!(
                ev,
                Event::Commit { .. }
                    | Event::TakeUp { .. }
                    | Event::Dismiss { .. }
                    | Event::CrownLower { .. }
                    | Event::CrownAnswer { .. }
                    | Event::Raise { .. }
                    | Event::CrownLine { .. }
                    | Event::Archive { by: Archiver::Person, .. }
            );
            if !named {
                return law(6, format!("the hand {} ended by {ev:?}", h.id));
            }
        }
    }
    if let (Some(h), Some(n)) = (was, is) {
        if h.id == n.id {
            // 5: an owner change is a new token.
            let moved = (h.to, h.crown) != (n.to, n.crown);
            if moved != (n.rev != h.rev) || n.rev < h.rev {
                return law(5, "the owner and the rev did not change together");
            }
            // 8: an ask is never lost or changed while its hand is up.
            if h.ask != n.ask || h.reason != n.reason || h.worker != n.worker {
                return law(4, "an open hand's words, ask or worker changed");
            }
            // 13: a load restarts neither clock.
            if matches!(ev, Event::Load { .. })
                && (h.since != n.since || h.unable_since != n.unable_since)
            {
                return law(13, "a load restarted a clock");
            }
        }
    }
    // 3: told is evidence of a sentence that named this hand at this rev.
    if let Some(n) = is {
        let fresh = n.told.is_some() && was.is_none_or(|h| h.id != n.id || h.told != n.told);
        if fresh {
            let ok = matches!(
                (ev, was),
                (Event::Told { session, hand: Some(t), .. }, Some(h))
                    if Some(*session) == n.told && *t == h.token()
            );
            if !ok {
                return law(3, format!("told became {:?} by {ev:?}", n.told));
            }
        }
    }
    // 7: what is owed leaves only by its own receipt or the person's key.
    for d in &before.hand_done {
        let now = after.hand_done.iter().find(|n| n.id == d.id);
        if let Some(debt) = &d.owe_worker {
            if now.and_then(|n| n.owe_worker.as_ref()).is_none() {
                let ok = match ev {
                    Event::Received { done, session } => done == &d.id && *session == debt.session,
                    Event::Archive { by: Archiver::Person, .. } => true,
                    _ => names_done(ev, &d.id),
                };
                if !ok {
                    return law(7, format!("the words owed for {} were cleared by {ev:?}", d.id));
                }
            }
        }
        if d.owe_crown && !now.is_some_and(|n| n.owe_crown) {
            let ok = match ev {
                // By a sentence its conversation received that named it,
                // and only for a crown that may be told: one with a claim on
                // the ticket, or the one whose own line this answers.
                Event::Told { session, done, .. } => {
                    done.contains(&d.id)
                        && env.crown.is_some_and(|c| {
                            c.session == Some(*session)
                                && (crown_claims(&c.terms) || d.line_of == Some(c.ticket))
                        })
                }
                Event::Settle => env.crown.is_none(),
                _ => false,
            };
            if !ok {
                return law(7, format!("the crown's news of {} was cleared by {ev:?}", d.id));
            }
        }
    }
    // 7: a new debt names the conversation the hand named.
    for n in &after.hand_done {
        if before.hand_done.iter().all(|d| d.id != n.id) {
            if let Some(debt) = &n.owe_worker {
                if was.and_then(|h| h.worker) != Some(debt.session) {
                    return law(7, "a debt names a conversation the hand did not");
                }
            }
        }
    }
    // 5: an act on a debt, and the save before a send, name the debt as it
    // was drawn or selected: its revision and its conversation.
    if let Event::Submitted { debt }
    | Event::Resend { debt, .. }
    | Event::Arrived { debt }
    | Event::Drop { debt } = ev
    {
        let held = before.hand_done.iter().find(|d| d.id == debt.done).and_then(Done::debt_ref);
        if changed && held.as_ref() != Some(debt) {
            return law(5, format!("{ev:?} names a debt the record holds otherwise: {held:?}"));
        }
    }
    // 8: crown decides is once per hand; and an ask leaves a crown by an
    // answer or a pass, never by its lower.
    if matches!(ev, Event::HandBack { .. }) && changed && was.is_some_and(|h| h.back_spent) {
        return law(8, "a hand the person already handed back was handed back again");
    }
    if matches!(ev, Event::CrownLower { .. }) && changed && was.is_some_and(|h| h.ask.is_some()) {
        return law(8, "a crown lowered an ask");
    }
    if let (Some(h), Some(n)) = (was, is) {
        // 13: the fifteen minutes run from when a hand first came to any
        // crown; a move from one crown to another does not restart them.
        let crown_to_crown =
            h.id == n.id && h.to == HandTo::Crown && n.to == HandTo::Crown && h.crown != n.crown;
        if crown_to_crown && h.since != n.since {
            return law(13, "a move from one crown to another restarted the fifteen minutes");
        }
    }
    if is.is_some_and(|h| h.since == 0) {
        return law(13, format!("{ev:?} left an open hand with no owner-since"));
    }
    match ev {
        // 14: the undo window.
        Event::Commit { attempt, elapsed_ms, .. } if changed => {
            let due = *elapsed_ms >= UNDO_MS
                && was.and_then(|h| h.pending.as_ref()).is_some_and(|p| p.attempt == *attempt);
            if !due {
                return law(14, "an answer was committed inside its undo window");
            }
        }
        // 7: a resend addresses the conversation the screen showed, and only
        // while it is the ticket's worker.
        Event::Resend { debt, to } => {
            let now = after.hand_done.iter().find(|d| d.id == debt.done).and_then(Done::debt_ref);
            if to.is_none() || env.worker != *to || now.as_ref().map(|r| r.to) != *to {
                return law(7, "a resend addressed a conversation the person was not shown");
            }
            // 5: sending again, or to another, is a new revision of the debt.
            if now.is_none_or(|r| r.rev <= debt.rev) {
                return law(5, "a resend left the debt at the revision the screens drew");
            }
        }
        Event::Undo { attempt, .. } if changed => {
            let mut restored = before.clone();
            let its = restored
                .raised
                .as_mut()
                .and_then(|h| h.pending.take())
                .is_some_and(|p| p.attempt == *attempt);
            if !its || &restored != after {
                return law(14, "an undo did more than clear the attempt it named");
            }
        }
        Event::Load { .. } if is.is_some_and(|h| h.pending.is_some()) => {
            return law(14, "a load left an answer pending");
        }
        // 16: the board sends once.
        Event::Submitted { debt } => {
            let sent = before
                .hand_done
                .iter()
                .find(|d| d.id == debt.done)
                .and_then(|d| d.owe_worker.as_ref())
                .is_some_and(|w| w.submitted_at.is_some());
            if sent {
                return law(16, "the board sent the same words again by itself");
            }
        }
        // 2, 8: the one predicate, and no crown on a tick.
        Event::Pass { by, session, .. }
        | Event::CrownLower { by, session, .. }
        | Event::CrownAnswer { by, session, .. }
        | Event::CrownLine { by, session, .. } => {
            let live = env.crown.filter(|c| c.ticket == *by && c.session == Some(*session));
            if !live.is_some_and(|c| crown_can_act(&c)) {
                return law(2, "a call was admitted from a crown that cannot act, or not from its live conversation");
            }
            if matches!(ev, Event::CrownAnswer { .. }) && was.is_some_and(Raised::is_tick) {
                return law(8, "a crown answered a tick");
            }
        }
        // 12: archive and items.
        Event::Archive { by: Archiver::Person, shown } => {
            if was.is_some_and(|h| h.pending.is_some()) {
                return law(12, "an archive went through over a pending answer");
            }
            let current = table::shown(before, env);
            let nothing = current.hand.is_none()
                && current.debts.is_empty()
                && current.kept.is_empty()
                && before.items.iter().all(|i| i.done_at.is_some());
            if !nothing && shown.as_ref() != Some(&current) {
                return law(12, "an archive covered more than the person was shown");
            }
        }
        Event::Archive { .. } => {
            if table::holds_archive(before, env) {
                return law(12, "a bulk or crown archive removed a ticket that holds one");
            }
        }
        Event::ItemAdd { id, .. } => {
            if before.items.iter().any(|i| &i.id == id) {
                return law(12, "an item was added under an id the ticket already has");
            }
            if after.items.iter().find(|i| &i.id == id).is_none_or(|i| i.done_at.is_some()) {
                return law(12, "an item was not created open");
            }
        }
        Event::ItemTick { id, by: ItemBy::Agent }
        | Event::ItemUntick { id, by: ItemBy::Agent }
        | Event::ItemRemove { id, by: ItemBy::Agent } => {
            let persons = before.items.iter().any(|i| &i.id == id && i.by == ItemBy::Person);
            if persons && changed {
                return law(12, "an agent changed the person's item");
            }
        }
        // 17: the import.
        Event::Import { .. } => {
            let landed = is.is_some_and(|h| h.to == HandTo::Person && !h.id.is_empty());
            if was.is_some() && changed {
                return law(17, "an import changed a ticket that already had a hand");
            }
            if was.is_none() && env.on_board && !landed {
                return law(17, "an imported hand is not on its ticket as the person's");
            }
        }
        // 6: what is seen and is not an event of a hand changes nothing.
        Event::Witnessed(_) if changed => {
            return law(6, format!("{ev:?} is not an event of a hand and changed the record"));
        }
        _ => {}
    }
    Ok(())
}

/// One call, both oracles: the laws, then the table's row.
pub fn judge_call(c: &Call) -> Verdict {
    laws(c)?;
    let verdict = match table::expected(&c.before, &c.event, &c.env) {
        Ok(v) => v,
        Err(group) => {
            return Err((Kind::NoRow, format!("no row of {group:?} answers {:?}", c.event)))
        }
    };
    if verdict.outcome != c.result {
        let row = verdict.rows.last().copied().unwrap_or("?");
        return Err((
            Kind::Row(row),
            format!(
                "{:?}\n  the table ({}) expects: {}\n  the machine did:       {}",
                c.event,
                verdict.rows.join(" + "),
                outcome(&verdict.outcome),
                outcome(&c.result)
            ),
        ));
    }
    Ok(())
}

/// The settled world: the record's invariants, the view, the disk.
pub fn judge_world<M: Machine + ?Sized>(m: &M, w: &World) -> Verdict {
    if w.hands != w.disk {
        return Err((Kind::Save, "the daemon's copy differs from the last save".into()));
    }
    let env = w.env();
    // While the board's own pass is owed (its save failed and no later tick
    // has made it), the record may be late by that pass and nothing else:
    // invariants 1 and 13 are the two that a settle keeps.
    let late = |inv: u8| w.settle_owed && matches!(inv, 1 | 13);
    if let Some(v) = check(&w.hands, &env, Some(&w.named)).into_iter().find(|v| !late(v.inv)) {
        return Err((Kind::Inv(v.inv), v.what));
    }
    let want = table::view_of(&w.hands, &env);
    let got = m.view(&w.hands, &env);
    if got != want {
        return Err((Kind::View, format!("the view is\n  {got:?}\nand must be\n  {want:?}")));
    }
    // 8: "crown decides" is offered exactly where it would be accepted.
    if let Some(h) = &want.hand {
        let accepted = m.apply(&w.hands, &Event::HandBack { token: h.token.clone() }, &env).is_ok();
        if accepted != h.back {
            return law(8, format!("crown decides is offered: {}, accepted: {accepted}", h.back));
        }
    }
    // 12: one predicate. The view says the ticket holds an archive exactly
    // when a bulk archive would be refused for it, open items included.
    if env.on_board {
        let refused = matches!(
            m.apply(&w.hands, &Event::Archive { by: Archiver::Bulk, shown: None }, &env),
            Err(Refusal::Unfinished | Refusal::OpenItems(_))
        );
        if refused != want.unfinished {
            return law(
                12,
                format!(
                    "the view holds an archive: {}, a bulk archive is refused: {refused}",
                    want.unfinished
                ),
            );
        }
    }
    Ok(())
}

/// One world event through the machine, judged. The world after it, or the
/// first thing wrong.
pub fn advance<M: Machine + ?Sized>(m: &M, w: &World, ev: W) -> Result<World, (Kind, String)> {
    let stepped = w.step(m, ev);
    if let Some(problem) = stepped.problems.into_iter().next() {
        return Err(problem);
    }
    for call in &stepped.calls {
        judge_call(call)?;
    }
    judge_world(m, &stepped.world)?;
    Ok(stepped.world)
}

pub fn outcome(r: &Result<Applied, Refusal>) -> String {
    match r {
        Err(refusal) => format!("refused: {refusal:?}"),
        Ok(a) => format!("{}  effects {:?}", record(&a.hands), a.effects),
    }
}

/// A record on one line, for a replay.
pub fn record(h: &Hands) -> String {
    let mut out = String::new();
    match &h.raised {
        None => out.push_str("no hand"),
        Some(r) => {
            out.push_str(&format!("hand {} {:?}", r.token(), r.reason));
            out.push_str(match r.to {
                HandTo::Person => " with the person",
                HandTo::Crown => " with crown",
            });
            if let Some(c) = r.crown {
                out.push_str(&format!(" {}", c.0));
            }
            if let Some(a) = &r.ask {
                out.push_str(&format!(", asks {:?}", a.kind));
            }
            if let Some(s) = r.told {
                out.push_str(&format!(", told {:x}", s.as_u128()));
            }
            if let Some(t) = r.unable_since {
                out.push_str(&format!(", unable since {t}"));
            }
            if let Some(c) = r.passed_by {
                out.push_str(&format!(", passed by {}", c.0));
            }
            if let Some(p) = &r.pending {
                out.push_str(&format!(", pending #{} {:?} at {}", p.attempt, p.words, p.at));
            }
            for (on, name) in
                [(r.returned, "returned"), (r.crown_line, "crown's line"), (r.legacy, "legacy")]
            {
                if on {
                    out.push_str(&format!(", {name}"));
                }
            }
            if let Some(old) = &r.replaced {
                out.push_str(&format!(", replaced {old:?}"));
            }
        }
    }
    for d in &h.hand_done {
        out.push_str(&format!("; done {} {:?} by {:?} {:?}", d.id, d.ended, d.by, d.words));
        if d.owe_crown {
            out.push_str(" owes-crown");
        }
        if let Some(w) = &d.owe_worker {
            out.push_str(&format!(" owes-worker {:x}", w.session.as_u128()));
            match w.submitted_at {
                Some(t) => out.push_str(&format!(" submitted {t}")),
                None => out.push_str(" unsent"),
            }
            if w.repeat {
                out.push_str(" repeat");
            }
        }
    }
    if !h.closed_keys.is_empty() {
        let keys: Vec<String> =
            h.closed_keys.iter().map(|k| format!("{}={:?}", k.key, k.ended)).collect();
        out.push_str(&format!("; keys {}", keys.join(" ")));
    }
    for i in &h.items {
        let state = if i.done_at.is_some() { "done" } else { "open" };
        out.push_str(&format!("; item {} {:?} {state}", i.id, i.by));
    }
    out
}
