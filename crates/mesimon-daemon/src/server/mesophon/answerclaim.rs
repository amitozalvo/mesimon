//! One answer at a time for the dialog a session stands at (T-2106): a
//! question, a plan or a permission has one claim, whoever answers it and by
//! whatever road (a phone, the board's keys, the crown's answer, accept,
//! change or denial). The claim is read off what is already on its way, so
//! nothing can leave one behind, and the writer thread takes them one by one.
//!
//! | Claim | A person answers | The crown answers |
//! |---|---|---|
//! | none | the person claims | the crown claims |
//! | the crown's, not started | the person takes it | refused |
//! | the crown's, started | refused | refused |
//! | a person's | refused | refused, its waiting accept ends |
//!
//! *Started* is the first thing the dialog keeps: words pasted, a tick, an
//! Enter, a refusal, a mod's `answer` frame, a Codex dispatch. It is marked
//! before the act: a paste counts before its Enter, or a person's answer let
//! in between would press Enter on the crown's words. A cursor that only
//! moved, or an agy review panel only opened, starts nothing.
//!
//! A walk that dies after its paste leaves words in the dialog's field. No
//! road answers that dialog then, until a screen read after the paste shows
//! the field empty or the dialog goes.

use super::*;
use sha2::{Digest, Sha256};

/// A person's answer against the crown's that has started.
pub(in crate::server) const CROWN_ANSWERING: &str = "the crown is answering this";
/// Against another answer of a person's.
const INPUT_PENDING: &str = "input is already pending";
/// Against words an earlier answer left in the dialog's field.
pub(in crate::server) const FINISH_THERE: &str = "Finish this one at your computer";
/// How long after a paste an empty field may be one not drawn yet.
const PASTE_DRAWN_MS: u64 = 1_500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::server) enum Side {
    Person,
    Crown,
}

/// Where a claim is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Road {
    /// An Enter on a plan, waiting for the agent to confirm it.
    PlanPressed,
    /// An answer walking the pane, or handed to the agent's own road.
    Walk,
    /// The crown's accept, waiting for its checkout or its screen.
    CrownAccept,
    CrownDenial,
    /// The board's own accept, waiting for its checkout.
    QueuedAccept,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Claim {
    road: Road,
    side: Side,
    started: bool,
}

/// Words a walk typed into a dialog's field and never sent.
pub(super) struct TextLeft {
    /// `Daemon::dialog_shown` of the dialog that holds them.
    shown: String,
    /// The questions whose fields hold them; a plan's one field is 0.
    fields: Vec<usize>,
    /// The crown's plan change, which the same change again may send
    /// (T-1432): it presses Enter on a field that reads these words whole.
    change: Option<String>,
    at: u64,
}

fn digest(parts: &impl serde::Serialize) -> String {
    let bytes = serde_json::to_vec(parts).unwrap_or_default();
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

impl Daemon {
    /// What names the dialog `id` stands at now (`api::Dialog::shown`). The
    /// pane is part of it: a provider's request counts from the start again
    /// in the pane a wake opens.
    pub(super) fn dialog_shown(&self, id: uuid::Uuid) -> Option<String> {
        let dialog = self.control.dialogs.get(&id)?;
        let pane = self.board.session(id)?.pane_key.as_deref();
        Some(digest(&("dialog", id, pane, &dialog.request, &dialog.content)))
    }

    /// `dialog_shown` for the permission `id` stands at. Its expiry is left
    /// out: a renewal moves it, and the call is the same.
    pub(super) fn permission_shown(&self, id: uuid::Uuid) -> Option<String> {
        let p = &self.control.permissions.get(&id)?.projection;
        let pane = self.board.session(id)?.pane_key.as_deref();
        Some(digest(&("permission", id, pane, &p.request, &p.tool, &p.input)))
    }

    /// A card's `shown`, for a page that reads it.
    pub(super) fn put_shown(&self, agent: &mut api::Agent) {
        let Ok(id) = uuid::Uuid::parse_str(&agent.session) else { return };
        if let Some(dialog) = &mut agent.dialog {
            dialog.shown = self.dialog_shown(id);
            agent.text_left = self.text_left(id).is_some();
        }
        if let Some(trust) = &mut agent.trust {
            trust.shown = self.dialog_shown(id);
        }
        if let Some(permission) = &mut agent.permission {
            permission.shown = self.permission_shown(id);
        }
    }

    /// Everything on its way to an answer for `id`'s dialog.
    fn answer_claims(&self, id: uuid::Uuid) -> impl Iterator<Item = Claim> {
        let accept = self.crown_plan_started(id);
        let pressed = self.plan_accept.contains_key(&id).then(|| Claim {
            road: Road::PlanPressed,
            side: if accept == Some(true) { Side::Crown } else { Side::Person },
            started: true,
        });
        let walk = self.control.dialog_deliveries.get(&id).map(|p| Claim {
            road: Road::Walk,
            side: match p.by {
                Deliverer::Crown { .. } => Side::Crown,
                Deliverer::Phone { .. } | Deliverer::Board | Deliverer::BoardReview { .. } => {
                    Side::Person
                }
            },
            started: p.started,
        });
        let accept =
            accept.map(|started| Claim { road: Road::CrownAccept, side: Side::Crown, started });
        let denial = self.crown_denial_decided(id).map(|started| Claim {
            road: Road::CrownDenial,
            side: Side::Crown,
            started,
        });
        let queued = self.queued.iter().any(|q| {
            q.accept_plan && q.held.is_none() && matches!(q.seat, QueuedSeat::Pane(s) if s == id)
        });
        let queued = (queued && self.session_at_plan(id)).then_some(Claim {
            road: Road::QueuedAccept,
            side: Side::Person,
            started: false,
        });
        [pressed, walk, accept, denial, queued].into_iter().flatten()
    }

    /// Whether anything is on its way to `id`'s dialog, so that the crown may
    /// not answer it.
    pub(in crate::server) fn answer_claimed(&self, id: uuid::Uuid) -> bool {
        self.answer_claims(id).next().is_some()
    }

    /// Whether a person's answer is on its way to `id`'s dialog, which ends
    /// an accept of the crown's that still waits.
    pub(in crate::server) fn person_claims(&self, id: uuid::Uuid) -> bool {
        self.answer_claims(id).any(|c| c.side == Side::Person)
    }

    /// The writer holds the phone walk, either in dialog_deliveries (Codex
    /// or a mod) or removed for its next key. No other claim may coexist.
    pub(super) fn phone_walk_owns_claim(&self, id: uuid::Uuid) -> bool {
        self.answer_claims(id).all(|c| c.road == Road::Walk && c.side == Side::Person)
    }

    /// Whether a person may answer `id`'s dialog now. It ends nothing: an
    /// answer refused afterwards must leave the crown's where it was
    /// (`person_takes_claim`).
    pub(in crate::server) fn person_may_claim(
        &self,
        id: uuid::Uuid,
    ) -> std::result::Result<(), &'static str> {
        self.may_claim(id, |_| true)
    }

    /// `person_may_claim` for the board's accept: words asked again replace
    /// the ones queued.
    pub(in crate::server) fn board_may_accept(
        &self,
        id: uuid::Uuid,
    ) -> std::result::Result<(), &'static str> {
        self.may_claim(id, |c| c.road != Road::QueuedAccept)
    }

    fn may_claim(
        &self,
        id: uuid::Uuid,
        counts: impl Fn(&Claim) -> bool,
    ) -> std::result::Result<(), &'static str> {
        for claim in self.answer_claims(id).filter(counts) {
            match claim.side {
                Side::Person => return Err(INPUT_PENDING),
                Side::Crown if claim.started => return Err(CROWN_ANSWERING),
                Side::Crown => {}
            }
        }
        Ok(())
    }

    /// Whether `side`'s own accept of `id`'s plan may press its Enter now:
    /// asked at the press, since what let it wait may be long past.
    pub(in crate::server) fn accept_may_press(
        &self,
        id: uuid::Uuid,
        side: Side,
    ) -> std::result::Result<(), &'static str> {
        if self.text_left(id).is_some() {
            return Err(FINISH_THERE);
        }
        match side {
            Side::Person => self.board_may_accept(id),
            Side::Crown => match self.answer_claims(id).find(|c| c.road != Road::CrownAccept) {
                Some(_) => Err(INPUT_PENDING),
                None => Ok(()),
            },
        }
    }

    /// A person's answer takes `id`'s dialog, past `person_may_claim`: what
    /// the crown had on its way and not started ends here, and says so.
    pub(in crate::server) fn person_takes_claim(&mut self, id: uuid::Uuid) {
        let crown = self
            .control
            .dialog_deliveries
            .get(&id)
            .is_some_and(|p| matches!(p.by, Deliverer::Crown { .. }) && !p.started);
        if let Some(walk) = crown.then(|| self.control.dialog_deliveries.remove(&id)).flatten() {
            let reason = match self.delivery_standing(id, &walk) {
                None => "state_changed",
                Some(_) if walk.steps > 0 => "a_person_answered; cursor moved",
                Some(_) => "a_person_answered",
            };
            // No screen is read: the dialog is about to be answered, and one
            // not recognised here would take its card down first.
            self.control_settle_seen(id, walk, "unknown", Some(reason.into()), None);
        }
        self.crown_plan_yields(id);
        self.crown_denial_yields(id);
    }

    /// Whether the answer `pending` queued for `id`'s mod may be handed out:
    /// `Ok(false)` while the seat holds Remote Control, as a walk waits, and
    /// `Err` once its card or its sender's authority is gone.
    pub(super) fn queued_answer_goes(
        &self,
        id: uuid::Uuid,
        pending: &DialogDelivery,
    ) -> std::result::Result<bool, &'static str> {
        if self.delivery_standing(id, pending).is_none() {
            return Err("state_changed");
        }
        if matches!(pending.by, Deliverer::Phone { .. }) && !self.control_live() {
            return Ok(false);
        }
        self.delivery_refused(id, pending).map_or(Ok(true), Err)
    }

    /// Judge the answers queued for `id`'s mod where they leave the daemon: a
    /// bridge may poll long after the answer was given, and the mod knows an
    /// answer by its call alone. One that may not go in is taken back, its
    /// receipt settled; the frames returned wait.
    pub(in crate::server) fn judge_queued_answers(&mut self, id: uuid::Uuid) -> Vec<String> {
        let mut waits = Vec::new();
        for (frame, handed) in self.mod_answers(id) {
            let owner = self.control.dialog_deliveries.get(&id);
            let Some(pending) = owner.filter(|p| p.by_mod.as_ref() == Some(&frame)) else {
                self.mod_unqueue(id, &frame);
                continue;
            };
            let until = pending.confirm.unwrap_or(pending.deadline);
            match self.queued_answer_goes(id, pending) {
                Ok(true) if Instant::now() < until => {}
                Ok(false) if Instant::now() < until => waits.push(frame),
                // A bridge that was handed it may have lost it: not again,
                // and the receipt waits for the mod's report as before.
                _ if handed => _ = self.mod_unqueue(id, &frame),
                _ => {
                    if let Some(pending) = self.control.dialog_deliveries.remove(&id) {
                        self.control_confirm_delivery(id, pending, until);
                    }
                }
            }
        }
        waits
    }

    /// The words an earlier answer left in the field of the dialog `id`
    /// stands at now.
    fn text_left(&self, id: uuid::Uuid) -> Option<&TextLeft> {
        let left = self.control.text_left.get(&id)?;
        (self.dialog_shown(id).as_ref() == Some(&left.shown)).then_some(left)
    }

    /// Why `id`'s dialog takes no answer: words are in its field. Read off
    /// the pane where the board thinks so, never on the tick.
    pub(in crate::server) fn answer_blocked(&mut self, id: uuid::Uuid) -> Option<&'static str> {
        self.text_left(id)?;
        if let Some(screen) = self.dialog_capture(id) {
            self.read_text_left(id, &screen, now_ms());
        }
        self.text_left(id).map(|_| FINISH_THERE)
    }

    /// `answer_blocked` without the read, for a view.
    pub(in crate::server) fn holds_text(&self, id: uuid::Uuid) -> bool {
        self.text_left(id).is_some()
    }

    /// `answer_blocked` for the crown's plan change: the words it typed
    /// itself are its own to send.
    pub(in crate::server) fn change_blocked(&mut self, id: uuid::Uuid, text: &str) -> bool {
        let own = self.text_left(id).is_some_and(|l| l.change.as_deref() == Some(text));
        !own && self.answer_blocked(id).is_some()
    }

    /// A walk that pasted ended with its dialog still standing. One that a new
    /// dialog replaced settles with the new one up, whose field it never saw.
    pub(super) fn note_text_left(&mut self, id: uuid::Uuid, pending: &DialogDelivery) {
        let fields = pending.walk.typed.clone();
        if fields.is_empty() {
            return;
        }
        let Some(shown) =
            pending.shown.clone().filter(|s| self.dialog_shown(id).as_ref() == Some(s))
        else {
            return;
        };
        let change = match &pending.answer {
            DeliveryAnswer::Revise { text, .. } => Some(text.clone()),
            _ => None,
        };
        self.control
            .text_left
            .insert(id, TextLeft { shown, fields, change, at: now_ms() + PASTE_DRAWN_MS });
    }

    /// Ask the sampler for the screens that may show a field empty again.
    pub(in crate::server) fn want_text_left(&mut self) {
        if self.control.text_left.is_empty() {
            return;
        }
        let gone: Vec<_> = self.control.text_left.keys().copied().collect();
        for id in gone {
            match self.board.session(id).filter(|r| r.state.has_pane()).map(|r| r.sid16()) {
                Some(sid) if self.text_left(id).is_some() => self.pane_due.screen(&sid),
                _ => _ = self.control.text_left.remove(&id),
            }
        }
    }

    /// The sampler's screens, `at` when they were asked for.
    pub(in crate::server) fn absorb_text_left(
        &mut self,
        screens: &HashMap<String, mesimon_backend_tmux::InputScreen>,
        at: u64,
    ) {
        let held: Vec<_> = self.control.text_left.keys().copied().collect();
        for id in held {
            let Some(sid) = self.board.session(id).map(|r| r.sid16()) else { continue };
            if let Some(screen) = screens.get(&sid) {
                self.read_text_left(id, &screen.lines.join("\n"), at);
            }
        }
    }

    fn read_text_left(&mut self, id: uuid::Uuid, screen: &str, at: u64) {
        let kind = self.session_kind(id);
        let stands = self.text_left(id).is_some_and(|left| at >= left.at);
        let Some(dialog) = self.control.dialogs.get(&id).filter(|_| stands) else { return };
        let Some(left) = self.control.text_left.get_mut(&id) else { return };
        left.fields.retain(|&question| !field_empty(kind, dialog, question, screen));
        if left.fields.is_empty() {
            self.control.text_left.remove(&id);
            self.control_changed();
        }
    }
}

/// Whether `screen` shows `dialog`'s own field with nothing in it. A screen
/// that does not show the field says nothing.
fn field_empty(kind: SessionKind, dialog: &api::Dialog, question: usize, screen: &str) -> bool {
    let questions = match &dialog.content {
        api::DialogContent::Plan { .. } => {
            return crate::plan_dialog::drawn(screen)
                && crate::plan_dialog::plan_menu(screen)
                    .and_then(|rows| rows.into_iter().last())
                    .is_some_and(|r| r.field == squeeze(crate::plan_dialog::FEEDBACK_ROW));
        }
        api::DialogContent::Questions { questions } => questions,
        api::DialogContent::Trust { .. } => return false,
    };
    let Some(asked) = questions.get(question) else { return false };
    if kind == SessionKind::Agy {
        return agy_question_view(questions, screen)
            .is_some_and(|v| v.index == question && v.write_in.as_deref() == Some(""));
    }
    let rows = if dialog_batched(questions) {
        match batch_view(questions, screen) {
            Some(View::Question { index, rows }) if index == question => rows,
            _ => return false,
        }
    } else if dialog_shape_for(kind, dialog, screen) {
        dialog_rows(screen).unwrap_or_default()
    } else {
        return false;
    };
    rows.iter()
        .find(|r| r.number == Some(asked.options.len() + 1))
        .is_some_and(|r| matches!(squeeze(&r.text).as_str(), "Typesomething." | "Typesomething"))
}

#[cfg(test)]
mod tests;
