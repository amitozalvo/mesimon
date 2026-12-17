//! A hand's detail and a step's command (T-1884): normalized and checked at
//! intake, kept on this computer beside the strict ask, and read back by the
//! person alone, at this terminal (`ReadHandText`) or on a paired phone
//! (`hand_text`). No agent, teammate or other computer reads a body.
use super::answers::{error, normal_why};
use super::{Daemon, Principal, Response};
use mesimon_core::person_hand::{AskSpec, HandEdit, OpenHand, DETAIL_MAX_BYTES};
use sha2::{Digest, Sha256};
use ulid::Ulid;

/// The detail as the board keeps it: a Windows line end is a line end and a
/// tab four spaces, as the why's (`normal_why`); a step's command loses the
/// blanks around it. Laid before the call is fingerprinted, so a retry with
/// the same bytes replays. An empty one is none.
pub(in crate::server) fn normalize(edit: &mut HandEdit) {
    edit.detail = edit.detail.take().map(|d| normal_why(&d)).filter(|d| !d.trim().is_empty());
    edit.command = edit.command.take().map(|c| c.trim().to_string()).filter(|c| !c.is_empty());
}

/// The edit as an operation's saved request holds it: the detail and the
/// command by digest, never their bodies (T-1884). A replay compares the
/// digests, and the ticket's operation log stays small.
pub(in crate::server) fn for_request(edit: &HandEdit) -> HandEdit {
    let digest = |words: &str| format!("sha256:{:x}", Sha256::digest(words.as_bytes()));
    HandEdit {
        detail: edit.detail.as_deref().map(digest),
        command: edit.command.as_deref().map(digest),
        ..edit.clone()
    }
}

/// What the board refuses in a detail or a command, in words the agent can
/// act on. `ask` is the ask they ride, `None` on a withdrawal.
pub(in crate::server) fn validate(edit: &HandEdit, ask: Option<&AskSpec>) -> Result<(), String> {
    let (detail, command) = (edit.detail.as_deref(), edit.command.as_deref());
    if detail.is_none() && command.is_none() {
        return Ok(());
    }
    let Some(ask) = ask else {
        return Err("detail and command go with an ask: a hand of words alone has neither".into());
    };
    if let Some(c) = command {
        if ask.kind != "step" {
            return Err(format!(
                "command goes on a step hand only: a line the person runs themselves before \
                 reporting the step done. This is a {} hand; anything else goes in detail",
                ask.kind
            ));
        }
        if c.contains(['\n', '\r']) {
            return Err("command is one line: the person copies and runs it whole".into());
        }
        if mesimon_core::text::scrub_text(c) != c {
            return Err("command needs readable text: no control characters".into());
        }
    }
    if let Some(d) = detail {
        if mesimon_core::text::scrub_lines(d) != d {
            return Err("detail needs readable text: line breaks, no other controls".into());
        }
    }
    let bytes = detail.map_or(0, str::len) + command.map_or(0, str::len);
    if bytes > DETAIL_MAX_BYTES {
        return Err(format!(
            "detail and command are {bytes} bytes; a hand keeps at most {DETAIL_MAX_BYTES}"
        ));
    }
    Ok(())
}

/// Lays an accepted edit's detail on the hand it raised or reworded: the
/// whole ask is replaced, so an edit without detail leaves none.
pub(in crate::server) fn lay(hand: &mut OpenHand, edit: &HandEdit) {
    let d = &mut hand.details;
    d.detail = edit.detail.clone().unwrap_or_default();
    d.command = edit.command.clone().unwrap_or_default();
    d.detail_bytes = (d.detail.len() + d.command.len()) as u64;
    hand.details.detail_id = identity(hand);
}

/// The ask a hand's bodies belong to (T-1884): its id, reason, ask, detail
/// and command, digested; none without a body. What a copy synced without
/// the bodies is matched by before this computer gives them back.
pub(in crate::server) fn identity(hand: &OpenHand) -> String {
    if !hand.has_detail() {
        return String::new();
    }
    let ask = serde_json::to_string(&hand.ask).unwrap_or_default();
    let whole = serde_json::json!([hand.id, hand.reason, ask, hand.detail, hand.command]);
    let digest = Sha256::digest(whole.to_string().as_bytes());
    digest.iter().take(12).map(|b| format!("{b:02x}")).collect()
}

/// Whether an open hand holds this edit's detail and command already.
pub(in crate::server) fn same(hand: &OpenHand, edit: &HandEdit) -> bool {
    hand.detail == edit.detail.as_deref().unwrap_or_default()
        && hand.command == edit.command.as_deref().unwrap_or_default()
}

/// One version of one hand as the person reads it.
pub(in crate::server) struct HandText {
    pub revision: u64,
    pub why: String,
    pub detail: String,
    pub command: String,
    pub detail_bytes: u64,
    pub kept: bool,
}

impl Daemon {
    /// The hand `hand` on `ticket` at `revision`, open or closed: the current
    /// version with its detail, or an earlier one, which keeps none. Only the
    /// person reads it: this terminal or a paired phone.
    pub(in crate::server) fn hand_text(
        &self,
        by: &Principal,
        ticket: Ulid,
        hand: &str,
        revision: u64,
    ) -> Result<HandText, &'static str> {
        if !matches!(by, Principal::Local | Principal::Paired { .. }) {
            return Err("a hand's detail is the person's to read");
        }
        let t = self.board.ticket(ticket).ok_or("ticket unavailable")?;
        let h = t
            .open_hands
            .iter()
            .chain(t.closed_hands.iter().map(|c| &c.hand))
            .find(|h| h.id == hand)
            .ok_or("hand unavailable")?;
        let version = if h.revision == revision {
            h
        } else {
            h.history.iter().rev().find(|old| old.revision == revision).ok_or("hand changed")?
        };
        Ok(HandText {
            revision,
            why: version.ask.as_ref().map(|a| a.why.clone()).unwrap_or_default(),
            detail: version.detail.clone(),
            command: version.command.clone(),
            detail_bytes: version.detail_bytes,
            kept: version.detail_bytes == 0 || version.has_detail(),
        })
    }

    /// `ReadHandText`: the open hand's words for this terminal. Scrubbed on
    /// the way out as every drawn word is; the board draws through
    /// `scrub_cells` besides.
    pub(in crate::server) fn read_hand_text(
        &self,
        by: &Principal,
        ticket: Ulid,
        hand: &str,
        revision: u64,
    ) -> Response {
        match self.hand_text(by, ticket, hand, revision) {
            Ok(t) => Response::HandText {
                ticket,
                hand: hand.to_string(),
                revision: t.revision,
                why: mesimon_core::text::scrub_lines(&t.why),
                detail: mesimon_core::text::scrub_lines(&t.detail),
                command: mesimon_core::text::scrub_text(&t.command),
                detail_bytes: t.detail_bytes,
                kept: t.kept,
            },
            Err(message) => error(message),
        }
    }
}
