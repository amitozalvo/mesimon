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

/// What one artifact write came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    /// The note was written: made, or revised.
    Written,
    /// Nothing to write: the same words again, or an older publish.
    Unchanged,
    /// Refused or failed: the seat may not write, the ticket is gone, or
    /// the note could not be saved. The next publish or read tries again.
    Failed,
}

impl Daemon {
    /// The checkout and the seat's own folder: what a host path in a note's
    /// text is written relative to.
    fn path_roots(&self, session: uuid::Uuid) -> Vec<String> {
        let mut roots = vec![self.paths.repo_root.display().to_string()];
        if let Some(rec) = self.board.session(session) {
            roots.push(rec.cwd.clone());
        }
        roots
    }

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
        let roots = self.path_roots(id);
        let roots: Vec<&str> = roots.iter().map(String::as_str).collect();
        let title = mesimon_core::artifact::redact_host_paths(&title, &roots);
        let body = mesimon_core::artifact::page_note(&title, &url, version);
        self.record_artifact(id, NoteOpens::Page { url }, body, version);
    }

    /// Write `body` as the note seat `session`'s ticket keeps for `opens`,
    /// under the seat's own principal, after an explicit `authorize()`.
    ///
    /// - A publish older than the newest one any note for this artifact
    ///   holds (`seq`) is a replay: nothing is written.
    /// - The note the board last wrote for the artifact (its mark's `rev` is
    ///   the note's) is revised only while its stored body is still the
    ///   board's: the words the mark's digest names, or these very words (a
    ///   write of ours a crash cut before its metadata landed). Its body
    ///   changed any other way, it is left as it stands and a new note is
    ///   made; the same words under the same mark write nothing.
    /// - With no such note (a first publish, a deletion, a person's edit
    ///   since) a new note is made.
    pub(super) fn record_artifact(
        &mut self,
        session: uuid::Uuid,
        opens: NoteOpens,
        body: String,
        seq: Option<u64>,
    ) -> Outcome {
        let Some((ticket, helper)) =
            self.board.session(session).map(|s| (s.ticket, s.role.is_some()))
        else {
            return Outcome::Failed;
        };
        let by = Principal::Agent { session };
        let author = by.note_author();
        if authorize(&by, &Action::Mutate, &Resource::Ticket { id: ticket }).denied() {
            return Outcome::Failed;
        }
        let body = mesimon_core::board::sanitize_note(&body);
        if body.trim().is_empty() {
            return Outcome::Failed;
        }
        let digest = mesimon_core::artifact::digest(&body);
        let key = opens.key();
        let Some(t) = self.board.ticket(ticket) else { return Outcome::Failed };
        let marks = || {
            // A helper's notes are its own and the ticket's are not a
            // helper's (T-2033): neither revises the other's.
            let theirs = |n: &&mesimon_core::board::NoteMeta| match helper {
                true => n.helper.is_some() && n.created_by == author,
                false => n.helper.is_none(),
            };
            t.notes.iter().filter(theirs).filter_map(|n| {
                n.artifact.as_ref().filter(|a| a.opens.key() == key).map(|a| (n, a))
            })
        };
        let newest = marks().filter_map(|(_, a)| a.seq).max();
        if let (Some(seq), Some(newest)) = (seq, newest) {
            if seq < newest {
                self.feed.board(by.actor(), "artifact_replay_refused", Some(ticket));
                return Outcome::Unchanged;
            }
        }
        // The highest sequence known stays the mark's, through a publish
        // that carries none, so a later late frame is still refused.
        let keep = seq.max(newest);
        // Every note still holding the board's mark (its `rev` the note's)
        // is a candidate; the board's own is the one whose stored body is
        // the board's words: the mark's digest, an unfinished revision's
        // intent, or these very words. A candidate whose body changed any
        // other way is passed over, and so never answers a later publish.
        let candidates: Vec<(ulid::Ulid, u64, String, Option<String>)> = marks()
            .filter(|(n, a)| a.rev == n.rev)
            .map(|(n, a)| (n.id, n.rev, a.digest.clone(), a.intent.clone()))
            .collect();
        let short_key = t.short_key.clone();
        let mut own = None;
        for (id, rev, written, intent) in candidates {
            // A body that is not there is no one's; one that cannot be read
            // might be the board's, so nothing is decided on it: no second
            // note is made beside it.
            let now = match crate::store::read_note(&self.paths, &short_key, id) {
                Ok(text) => mesimon_core::artifact::digest(&text),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    self.feed.board(by.actor(), "artifact_note_unreadable", Some(ticket));
                    return Outcome::Failed;
                }
            };
            if now == digest && written == digest {
                return Outcome::Unchanged;
            }
            if own.is_none() && (now == written || now == digest || intent.as_ref() == Some(&now)) {
                own = Some((id, rev));
            }
        }
        let (note, rev) = own.map_or((None, None), |(id, rev)| (Some(id), Some(rev)));
        match self.write_note_marked(ticket, note, body, rev, &by, Some((opens, keep))) {
            Response::NoteWritten { note: Some(_) } => {
                self.feed.board(by.actor(), "artifact_note", Some(ticket));
                Outcome::Written
            }
            _ => {
                self.feed.board(by.actor(), "artifact_note_failed", Some(ticket));
                Outcome::Failed
            }
        }
    }

    /// Read the agy artifacts seat `session` owes notes for (its durable
    /// `agy_pending`), off the writer: one worker per seat at a time. A read
    /// is not owed less for being out; only its answer, once written,
    /// acknowledges it.
    ///
    /// `retry` (a lead conversation's `Stop`, the daemon's start) reads the
    /// entries an earlier read could not finish too; otherwise only fresh
    /// ones are read, so new work spends no older entry's attempts.
    pub(super) fn read_agy_artifacts(&mut self, session: uuid::Uuid, retry: bool) {
        let Some(rec) = self.board.session(session) else { return };
        if rec.kind != SessionKind::Agy || self.agy_reads.contains(&session) {
            return;
        }
        let owed: Vec<AgyTouched> =
            rec.agy_pending.iter().filter(|p| retry || p.attempts == 0).cloned().collect();
        if owed.is_empty() {
            return;
        }
        let roots = self.path_roots(session);
        self.agy_reads.insert(session);
        // Resolved here, on the writer: the worker reads exactly this folder.
        let brain = crate::agents::agy::home().join("brain");
        self.off_writer(move || {
            let read = owed
                .into_iter()
                .map(|entry| {
                    let found = crate::agents::agy::artifacts::touched_note(
                        &brain,
                        &entry.lead,
                        &entry.name,
                        &entry.rev,
                        &roots,
                    );
                    (entry, found)
                })
                .collect();
            Msg::AgyArtifactsRead(session, read)
        });
    }

    /// Every agy seat's owed notes, read again at the daemon's start: a
    /// handover or a crash with a read out loses none. A seat's witnesses
    /// still on `agy_touched` are owed first: the last daemon may have
    /// stopped after a turn's `Stop` and before that edge's session save
    /// landed, and a seat left idle has no later edge to take them at.
    pub(super) fn resume_agy_artifact_reads(&mut self) {
        let mut owed = Vec::new();
        for rec in &mut self.board.sessions {
            if rec.kind != SessionKind::Agy {
                continue;
            }
            // A seat mid-turn (a handover while it works) keeps its witnesses
            // for that turn's own Stop, where a later write can still
            // withdraw them; only a seat at rest is owed them now.
            let moved = if rec.observed_in_turn() {
                Vec::new()
            } else {
                crate::agents::agy::artifacts::owe_touched(rec)
            };
            if !rec.agy_pending.is_empty() {
                owed.push((rec.id, !moved.is_empty()));
            }
        }
        if owed.iter().any(|(_, moved)| *moved) {
            self.persist_sessions();
        }
        for (id, _) in owed {
            self.read_agy_artifacts(id, true);
        }
    }

    /// A worker's read came back. Each entry is written only while the seat
    /// still owes that very write of the file (its witness number): one a
    /// later write superseded or withdrew writes nothing. A note written,
    /// or a file found gone, acknowledges the entry; a read that could not
    /// finish, or a note that could not be saved, stays owed for the next
    /// edge, up to [`mesimon_core::board::AGY_READ_ATTEMPTS`]. What came due
    /// while it was out is read next.
    pub(super) fn agy_artifacts_read(
        &mut self,
        session: uuid::Uuid,
        read: Vec<(AgyTouched, crate::agents::agy::AgyRead)>,
    ) {
        use crate::agents::agy::AgyRead;
        self.agy_reads.remove(&session);
        if self.board.session(session).map(|s| s.kind) != Some(SessionKind::Agy) {
            return;
        }
        let asked: Vec<(String, String, u64)> =
            read.iter().map(|(e, _)| (e.lead.clone(), e.name.clone(), e.witness)).collect();
        for (entry, found) in read {
            let owed = |d: &Daemon| {
                d.board.session(session).is_some_and(|s| {
                    s.agy_pending.iter().any(|p| p.same_file(&entry) && p.witness == entry.witness)
                })
            };
            if !owed(self) {
                continue;
            }
            let done = match found {
                AgyRead::Body(body) => {
                    let opens =
                        NoteOpens::AgyFile { lead: entry.lead.clone(), name: entry.name.clone() };
                    self.record_artifact(session, opens, body, None) != Outcome::Failed
                }
                AgyRead::Gone => true,
                AgyRead::Retry => false,
            };
            let Some(rec) = self.board.sessions.iter_mut().find(|s| s.id == session) else {
                return;
            };
            let at = rec
                .agy_pending
                .iter()
                .position(|p| p.same_file(&entry) && p.witness == entry.witness);
            if let Some(at) = at {
                rec.agy_pending[at].attempts += 1;
                if done || rec.agy_pending[at].attempts >= mesimon_core::board::AGY_READ_ATTEMPTS {
                    rec.agy_pending.remove(at);
                }
            }
            if !done {
                let ticket = rec.ticket;
                self.feed.board("hook", "agy_artifact_unread", Some(ticket));
            }
        }
        self.persist_sessions();
        let fresh = self.board.session(session).is_some_and(|s| {
            s.agy_pending.iter().any(|p| {
                p.attempts == 0
                    && !asked
                        .iter()
                        .any(|(l, n, w)| *l == p.lead && *n == p.name && *w == p.witness)
            })
        });
        if fresh {
            self.read_agy_artifacts(session, false);
        }
    }
}

#[cfg(test)]
mod tests;
