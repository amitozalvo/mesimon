//! Attachment commands run on the board's single writer, after authorization.
use super::*;
use crate::attachments;

impl Daemon {
    /// One picture, whole. A failed read is told apart by the ticket's own
    /// notes and hand responses: an id one of them links is a picture whose bytes are
    /// on another machine (a team board joined without them), and any other
    /// id is simply not this ticket's.
    pub(super) fn read_attachment(
        &self,
        ticket: ulid::Ulid,
        attachment: ulid::Ulid,
        offset: Option<usize>,
        limit: Option<usize>,
    ) -> Response {
        let Some(t) = self.board.ticket(ticket) else { return no_such_ticket() };
        match attachments::read_for_agent(&self.paths, &t.short_key, attachment, offset, limit) {
            Ok(response) => response,
            Err(_)
                if !attachments::directory(&self.paths, &t.short_key)
                    .join(format!("{attachment}.json"))
                    .exists()
                    && !self.links_attachment(t, attachment) =>
            {
                Response::Err { message: "no picture with that id on this ticket".into() }
            }
            Err(e) => Response::Err { message: format!("could not read attachment: {e:#}") },
        }
    }

    /// A JPEG picture for a reader from before there were any (T-2145): it
    /// labels every picture `image/png`, which a model's API refuses for
    /// these bytes, but it reads a file's answer, whose path the agent opens.
    pub(super) fn jpeg_as_file(&self, ticket: ulid::Ulid, answer: Response) -> Response {
        match (answer, self.board.ticket(ticket)) {
            (Response::Attachment { meta, .. }, Some(t))
                if meta.kind == mesimon_core::attachment::Kind::Jpeg =>
            {
                let dir = attachments::directory(&self.paths, &t.short_key);
                Response::FileAttachment {
                    name: meta.file_name(),
                    mime_type: meta.kind.file_type(),
                    bytes: meta.bytes,
                    path: attachments::payload_path(&dir, &meta),
                    part: None,
                }
            }
            (answer, _) => answer,
        }
    }

    /// Whether a hand response or note on `t` links the picture `attachment`. A note file
    /// that cannot be read links nothing.
    fn links_attachment(&self, t: &Ticket, attachment: ulid::Ulid) -> bool {
        t.open_hands
            .iter()
            .chain(t.closed_hands.iter().map(|c| &c.hand))
            .flat_map(|h| &h.responses)
            .flat_map(|r| std::iter::once(r.text.as_str()).chain(r.note.as_deref()))
            .any(|text| mesimon_core::attachment::references(text).contains(&attachment))
            || t.notes.iter().any(|n| {
                crate::store::read_note(&self.paths, &t.short_key, n.id).is_ok_and(|text| {
                    mesimon_core::attachment::references(&text).contains(&attachment)
                })
            })
    }

    /// Pictures that ride a prompt (T-853): `owner`'s finished uploads,
    /// each named in `text`, are kept with the ticket BEFORE `send` puts
    /// the words in front of the agent, since the agent's `read_attachment`
    /// may follow at once; a send `refused` lets them go again, so a
    /// refused ask leaves no picture behind. With no uploads the words go
    /// as they are. `Err` is a picture that could not be kept, in the
    /// sender's words, and then nothing was sent. `seat` is the agent the
    /// words go to: a paste still under way there decides what is kept.
    pub(super) fn with_pictures<R>(
        &mut self,
        owner: &attachments::Owner,
        seat: impl Into<SeatKey>,
        text: String,
        uploads: &[ulid::Ulid],
        send: impl FnOnce(&mut Self, String) -> R,
        refused: impl Fn(&R) -> bool,
    ) -> Result<R, String> {
        if uploads.is_empty() {
            return Ok(send(self, text));
        }
        let seat = seat.into();
        let ticket = seat.ticket;
        // The words are matched as the agent will read them (scrubbed).
        // Words past the cap are refused for their length first (T-896):
        // read as no words, they would answer that the words name no
        // picture, which is not what is wrong with them.
        let clean = mesimon_core::command::sanitize_prompt(&text)?.unwrap_or_default();
        let (key, records) = self.keep_pictures(owner, ticket, Some(ticket), uploads, &clean)?;
        let before = self.checking_steer(seat);
        let response = send(self, text);
        if refused(&response) {
            let _ = attachments::discard_files(&self.paths, &key, &records);
        } else if let Some(receipt) = self.checking_steer(seat).filter(|r| Some(*r) != before) {
            self.uploads.hold(uploads);
            let uploads = uploads.to_vec();
            self.after_paste(seat, move |d, pasted| {
                // Stopped by a hold before the paste, the words are parked
                // and still go (T-1672): their pictures are kept as any
                // waiting words' are.
                let parked =
                    || d.owed.values().any(|o| o.receipt_id == receipt && o.parked.is_some());
                if pasted || parked() {
                    d.uploads.committed(&uploads);
                } else {
                    let _ = attachments::discard_files(&d.paths, &key, &records);
                    d.uploads.release(&uploads);
                }
            });
        } else {
            self.uploads.committed(uploads);
        }
        Ok(response)
    }

    /// Save a connection's named uploads before the write that makes their links visible.
    pub(super) fn keep_pictures(
        &self,
        owner: &attachments::Owner,
        ticket: ulid::Ulid,
        prompt_ticket: Option<ulid::Ulid>,
        uploads: &[ulid::Ulid],
        words: &str,
    ) -> Result<(String, Vec<mesimon_core::attachment::Attachment>), String> {
        if self.ticket_stranded(ticket) {
            return Err(super::teamglue::STRANDED.into());
        }
        let prepared = (|| -> Result<_> {
            let t = self.board.ticket(ticket).ok_or_else(|| anyhow::anyhow!("no such ticket"))?;
            Ok((t.short_key.clone(), self.uploads.prepare(owner, prompt_ticket, uploads, words)?))
        })();
        let (key, images) = match prepared {
            Ok(prepared) => prepared,
            Err(e) => return Err(format!("could not keep the pictures: {e:#}")),
        };
        let records = attachments::save_uploads(&self.paths, &key, images)
            .map_err(|e| format!("could not keep a picture: {e:#}"))?;
        Ok((key, records))
    }

    /// Commit `owner`'s finished uploads and then the note that links them:
    /// the desk's save, and a paired browser's (T-629) as `by`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn save_note_with_attachments(
        &mut self,
        owner: &attachments::Owner,
        ticket: ulid::Ulid,
        note: Option<ulid::Ulid>,
        text: String,
        uploads: Vec<ulid::Ulid>,
        rev: Option<u64>,
        by: &Principal,
    ) -> Response {
        if self.ticket_stranded(ticket) {
            return Response::Err { message: super::teamglue::STRANDED.into() };
        }
        let prepared = (|| -> Result<_> {
            let t = self.board.ticket(ticket).ok_or_else(|| anyhow::anyhow!("no such ticket"))?;
            anyhow::ensure!(note.is_none_or(|id| t.note(id).is_some()), "no such note");
            anyhow::ensure!(
                mesimon_core::board::sanitize_note(&text) == text,
                "note must fit within its text limit"
            );
            Ok((t.short_key.clone(), self.uploads.prepare(owner, None, &uploads, &text)?))
        })();
        let (key, images) = match prepared {
            Ok(prepared) => prepared,
            Err(e) => return Response::Err { message: format!("could not save pictures: {e:#}") },
        };
        let records = match attachments::save_uploads(&self.paths, &key, images) {
            Ok(records) => records,
            Err(e) => return Response::Err { message: format!("could not save picture: {e:#}") },
        };
        let mut response = self.write_note(ticket, note, text, rev, by);
        if matches!(response, Response::NoteWritten { .. }) {
            self.uploads.committed(&uploads);
        } else if let Err(cleanup) = attachments::discard_files(&self.paths, &key, &records) {
            if let Response::Err { message } = &mut response {
                message.push_str(&format!("; picture cleanup failed: {cleanup:#}"));
            }
        }
        response
    }
}
