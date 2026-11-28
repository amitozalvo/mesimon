//! T-1410: a published artifact is a note on its ticket.
//!
//! A Claude seat's `Artifact` publish is read off the tool's own result on
//! `PostToolUse`, in [`Daemon::hook_frame`] after the frame passed the road,
//! pane, sleeping-seat and ingest checks. An agy seat's user-facing artifacts
//! are witnessed on its `PostToolUse` and owed at the turn's edge, read by a
//! worker (one per seat at a time) and written back here. Either way the note
//! is written under the seat's own principal through `authorize()`, and it is
//! the board's for that artifact only while it still holds the words the
//! board wrote: a person's edit or a deletion makes the next publish a new
//! note, and a replay of the same publish writes nothing.

use super::*;
use mesimon_core::board::{AgyTouched, NoteOpens};

/// The page a Claude `Artifact` publish reports in its result: its address
/// (exactly one [`mesimon_core::artifact::page_url`] accepts), its title and
/// its version. Only a publish: no other action, no asset upload, no result
/// without an address.
pub(super) fn published_page(payload: &serde_json::Value) -> Option<(String, String, Option<u64>)> {
    use serde_json::Value;
    if payload.get("tool_name").and_then(Value::as_str) != Some("Artifact") {
        return None;
    }
    let input = &payload["tool_input"];
    match input.get("action") {
        None | Some(Value::Null) => {}
        Some(action) if action.as_str() == Some("publish") => {}
        Some(_) => return None,
    }
    if input.get("asset").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let result = payload.get("tool_response")?.as_object()?;
    let url = mesimon_core::artifact::page_url(result.get("url")?.as_str()?)?;
    let title = result.get("title").and_then(Value::as_str).unwrap_or_default();
    let version = result.get("seq").and_then(Value::as_u64);
    Some((url.to_owned(), title.to_owned(), version))
}

impl Daemon {
    /// A `PostToolUse` from seat `id`: a page it published becomes, or
    /// revises, its note. A Claude seat's alone; a shell pane speaking the
    /// hook protocol, Codex and agy publish no pages.
    pub(super) fn hear_published_page(&mut self, id: uuid::Uuid, frame: &HookFrame) {
        if self.board.session(id).map(|s| s.kind) != Some(SessionKind::Claude) {
            return;
        }
        let Some((url, title, version)) = published_page(&frame.payload) else {
            let refused = frame.payload.get("tool_name").and_then(serde_json::Value::as_str)
                == Some("Artifact")
                && frame.payload["tool_response"]["url"].is_string();
            if refused {
                let ticket = self.board.session(id).map(|s| s.ticket);
                self.feed.board("hook", "artifact_url_refused", ticket);
            }
            return;
        };
        let body = mesimon_core::artifact::page_note(&title, &url, version);
        self.record_artifact(id, NoteOpens::Page { url }, body);
    }

    /// Write `body` as the note seat `session`'s ticket keeps for `opens`,
    /// under the seat's own principal. The note the board last wrote for
    /// that artifact, still holding those words, is revised; with none (a
    /// first publish, a deletion, a person's edit since) a new note is made.
    /// The same words again write nothing. True when a note was written.
    pub(super) fn record_artifact(
        &mut self,
        session: uuid::Uuid,
        opens: NoteOpens,
        body: String,
    ) -> bool {
        let Some(ticket) = self.board.session(session).map(|s| s.ticket) else {
            return false;
        };
        let by = Principal::Agent { session };
        if authorize(&by, &Action::Mutate, &Resource::Ticket { id: ticket }).denied() {
            return false;
        }
        let body = mesimon_core::board::sanitize_note(&body);
        if body.trim().is_empty() {
            return false;
        }
        let digest = mesimon_core::artifact::digest(&body);
        let key = opens.key();
        let Some(t) = self.board.ticket(ticket) else { return false };
        let own = t.notes.iter().find_map(|n| {
            let a = n.artifact.as_ref()?;
            (a.rev == n.rev && a.opens.key() == key).then(|| (n.id, n.rev, a.digest == digest))
        });
        let (note, rev) = match own {
            Some((_, _, true)) => return false,
            Some((id, rev, false)) => (Some(id), Some(rev)),
            None => (None, None),
        };
        match self.write_note_marked(ticket, note, body, rev, &by, Some(opens)) {
            Response::NoteWritten { note: Some(_) } => {
                self.feed.board(by.actor(), "artifact_note", Some(ticket));
                true
            }
            _ => {
                self.feed.board(by.actor(), "artifact_note_failed", Some(ticket));
                false
            }
        }
    }

    /// Read the agy artifacts seat `session` owes notes for, off the writer:
    /// one worker per seat, whatever comes due meanwhile queued behind it.
    pub(super) fn read_agy_artifacts(&mut self, session: uuid::Uuid, owed: Vec<AgyTouched>) {
        if owed.is_empty() || self.board.session(session).map(|s| s.kind) != Some(SessionKind::Agy)
        {
            return;
        }
        if let Some(queued) = self.agy_reads.get_mut(&session) {
            for entry in owed {
                if !queued.contains(&entry) {
                    queued.push(entry);
                }
            }
            return;
        }
        self.agy_reads.insert(session, Vec::new());
        // Resolved here, on the writer: the worker reads exactly this folder.
        let brain = crate::agents::agy::home().join("brain");
        self.off_writer(move || {
            let read = owed
                .into_iter()
                .map(|entry| {
                    let body = crate::agents::agy::artifacts::touched_note(
                        &brain,
                        &entry.lead,
                        &entry.name,
                    );
                    (entry, body)
                })
                .collect();
            Msg::AgyArtifactsRead(session, read)
        });
    }

    /// A worker's read came back: each artifact read whole is written as its
    /// note, if the seat is still an agy seat on the board. Then the queue
    /// behind it, if any, is read.
    pub(super) fn agy_artifacts_read(
        &mut self,
        session: uuid::Uuid,
        read: Vec<(AgyTouched, Option<String>)>,
    ) {
        let queued = self.agy_reads.remove(&session).unwrap_or_default();
        if self.board.session(session).map(|s| s.kind) == Some(SessionKind::Agy) {
            for (entry, body) in read {
                let opens = NoteOpens::AgyFile { lead: entry.lead, name: entry.name };
                match body {
                    Some(body) => {
                        self.record_artifact(session, opens, body);
                    }
                    None => {
                        let ticket = self.board.session(session).map(|s| s.ticket);
                        self.feed.board("hook", "agy_artifact_unread", ticket);
                    }
                }
            }
        }
        self.read_agy_artifacts(session, queued);
    }
}

#[cfg(test)]
mod tests;
