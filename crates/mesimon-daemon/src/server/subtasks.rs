//! Summary gates and the reverse note index (T-2017). The offer caches
//! source facts only. A gate always reads disk, even during index startup.

use super::*;
use mesimon_core::summary::{self, Subtask, Subtasks};
use std::collections::{BTreeMap, BTreeSet};
use ulid::Ulid;

#[derive(Default)]
pub(super) struct Boxes {
    manual_open: usize,
    /// The manual boxes that are ticked: with the open ones and the key
    /// rows, how many boxes the ticket has at all (T-2065).
    manual_done: usize,
    keys: Lines,
}

impl Boxes {
    fn add(&mut self, mode: Subtasks, body: &str) {
        for row in summary::extract(body) {
            if mode.key(&row).is_some() {
                self.keys.push((row.line, row.text));
            } else if row.done {
                self.manual_done += 1;
            } else {
                self.manual_open += 1;
            }
        }
    }

    /// At least one box, and none open (T-2065): what `on_ticked` waits
    /// for. A ticket with no boxes is never complete.
    pub(super) fn complete(&self, board: &Board, story: Ulid) -> bool {
        self.manual_open + self.manual_done + self.keys.len() > 0
            && self.open(board, story).count == 0
    }

    /// Whether a key row here resolves to `child`, under any spelling of
    /// its key.
    pub(super) fn names(&self, board: &Board, story: Ulid, child: Ulid) -> bool {
        self.keys.iter().any(|(_, key)| {
            matches!(Subtask::resolve(board, story, key),
                Subtask::Linked { ticket, .. } if ticket.id == child)
        })
    }

    pub(super) fn open(&self, board: &Board, story: Ulid) -> Open {
        let mut result = Open { count: self.manual_open, first: None };
        for (_, key) in &self.keys {
            let child = Subtask::resolve(board, story, key);
            if child.done() {
                continue;
            }
            result.count += 1;
            result.first.get_or_insert_with(|| {
                let state = match child {
                    Subtask::Missing => "unavailable",
                    Subtask::ThisTicket => "this ticket",
                    Subtask::Linked { ticket, .. } => &ticket.column,
                };
                mesimon_core::text::scrub_text(&format!("{key} ({state})"))
            });
        }
        result
    }
}

#[derive(Default)]
pub(super) struct Open {
    pub(super) count: usize,
    pub(super) first: Option<String>,
}

impl Daemon {
    pub(super) fn read_boxes(&self, ticket: &Ticket) -> Arc<Boxes> {
        let mut boxes = Boxes::default();
        for n in ticket.own_notes() {
            if let Ok(body) = store::read_note(&self.paths, &ticket.short_key, n.id) {
                boxes.add(self.subtasks.mode, &body);
            }
        }
        Arc::new(boxes)
    }
}

type Source = (Ulid, Ulid); // story, note
type Stamp = (u64, u64); // revision, request (also fences undo and rekey)
type Sources = BTreeSet<(Source, u64)>; // each note and its saved revision
type Lines = Vec<(usize, String)>; // zero-based line, exact spelling

struct Read {
    source: Source,
    stamp: Stamp,
    key: String,
    body: Option<String>,
}

pub(super) struct Indexed {
    source: Source,
    stamp: Stamp,
    keys: Lines,
}

/// Keep references by their written key even while a child is missing.
/// A note owns its edges, so removing one of two notes cannot unlink both.
pub(super) struct Index {
    pub(super) mode: Subtasks,
    reads: Option<Sender<Read>>,
    serial: u64,
    pending: HashMap<Source, Stamp>,
    by_note: HashMap<Source, (u64, Lines)>,
    by_key: BTreeMap<String, Sources>,
}

impl Index {
    pub(super) fn start(mode: Subtasks, paths: &Paths, board: &Board, tx: &Sender<Msg>) -> Self {
        let mut index = Self {
            mode,
            reads: None,
            serial: 0,
            pending: HashMap::new(),
            by_note: HashMap::new(),
            by_key: BTreeMap::new(),
        };
        if mode == Subtasks::Off {
            return index;
        }
        let (send, rx) = channel::<Read>();
        let (paths, tx) = (paths.clone(), tx.clone());
        std::thread::spawn(move || {
            while let Ok(first) = rx.recv() {
                let mut batch = Vec::new();
                for read in std::iter::once(first).chain(rx.try_iter().take(63)) {
                    let Read { source, stamp, key, body } = read;
                    let body = body.or_else(|| store::read_note(&paths, &key, source.1).ok());
                    let mut rows = Boxes::default();
                    if let Some(body) = body {
                        rows.add(mode, &body);
                    }
                    batch.push(Indexed { source, stamp, keys: rows.keys });
                }
                if tx.send(Msg::SubtasksIndexed(batch)).is_err() {
                    break;
                }
            }
        });
        index.reads = Some(send);
        for ticket in &board.tickets {
            index.load(ticket);
        }
        index
    }

    pub(super) fn load(&mut self, ticket: &Ticket) {
        for n in ticket.own_notes() {
            self.queue(ticket, n, None);
        }
    }

    pub(super) fn saved(&mut self, ticket: &Ticket, id: Ulid, text: &str) {
        if self.reads.is_some() {
            let n = ticket.note(id).expect("saved note in committed metadata");
            self.queue(ticket, n, Some(text));
        }
    }

    fn insert(&mut self, source: Source, rev: u64, keys: Lines) -> bool {
        if keys.is_empty() {
            return false;
        }
        for (_, key) in &keys {
            self.by_key.entry(Self::canonical(key)).or_default().insert((source, rev));
        }
        self.by_note.insert(source, (rev, keys));
        true
    }

    /// The tickets with a note whose rows are not indexed yet: written a
    /// moment ago, or read at a start still under way (T-2065).
    pub(super) fn unread(&self) -> impl Iterator<Item = Ulid> + '_ {
        self.pending.keys().map(|(story, _)| *story)
    }

    /// The stories whose notes name `child` in a key row, by the reverse
    /// index: under its board key or, once promoted, the provisional key
    /// the note still spells (T-2065).
    pub(super) fn stories_naming(&self, board: &Board, child: Ulid) -> BTreeSet<Ulid> {
        self.references(board)
            .filter(|(_, target, _)| target.is_some_and(|t| t.id == child))
            .flat_map(|(_, _, sources)| sources.iter().map(|((story, _), _)| *story))
            .filter(|story| *story != child)
            .collect()
    }

    pub(super) fn queue(
        &mut self,
        ticket: &Ticket,
        n: &mesimon_core::board::NoteMeta,
        body: Option<&str>,
    ) {
        let Some(reads) = self.reads.clone() else { return };
        let source = (ticket.id, n.id);
        // A saved edit must stop authorizing the old lines immediately,
        // even if a rekey or undo reused their revision.
        self.remove(source);
        if n.helper.is_some() {
            return;
        }
        self.serial = self.serial.wrapping_add(1);
        let stamp = (n.rev, self.serial);
        self.pending.insert(source, stamp);
        let _ = reads.send(Read {
            source,
            stamp,
            key: ticket.short_key.clone(),
            body: body.map(str::to_owned),
        });
    }

    pub(super) fn lines(
        &self,
        story: Ulid,
        note: &mesimon_core::board::NoteMeta,
    ) -> &[(usize, String)] {
        self.by_note
            .get(&(story, note.id))
            .filter(|(rev, _)| *rev == note.rev)
            .map_or(&[], |(_, rows)| rows.as_slice())
    }

    /// Stable order allows a single digest per story. Resolve each distinct
    /// key once, including misses, and fan it out to all referencing notes.
    pub(super) fn references<'a>(
        &'a self,
        board: &'a Board,
    ) -> impl Iterator<Item = (&'a str, Option<&'a Ticket>, &'a Sources)> {
        // Avoid a walk of the entire archive for each numeric key.
        let mut direct = HashMap::new();
        if !self.by_key.is_empty() {
            for t in &board.tickets {
                if self.by_key.contains_key(&t.short_key) {
                    direct.entry(t.short_key.as_str()).or_insert(t);
                }
            }
        }
        self.by_key.iter().map(move |(key, sources)| {
            let target = direct.get(key.as_str()).copied().or_else(|| {
                mesimon_core::team::parse_provisional_key(key)?;
                board.ticket_by_key(key)
            });
            (key.as_str(), target, sources)
        })
    }

    fn canonical(key: &str) -> String {
        mesimon_core::team::parse_provisional_key(key)
            .map_or_else(|| key.to_owned(), |tail| format!("P-{tail}"))
    }

    pub(super) fn remove(&mut self, source: Source) {
        self.pending.remove(&source);
        let Some((rev, rows)) = self.by_note.remove(&source) else { return };
        for (_, key) in rows {
            let key = Self::canonical(&key);
            if let Some(sources) = self.by_key.get_mut(&key) {
                sources.remove(&(source, rev));
                if sources.is_empty() {
                    self.by_key.remove(&key);
                }
            }
        }
    }

    fn apply(&mut self, batch: Vec<Indexed>) -> bool {
        let mut changed = false;
        for Indexed { source, stamp, keys } in batch {
            if self.pending.get(&source) != Some(&stamp) {
                continue;
            }
            self.remove(source);
            changed |= self.insert(source, stamp.0, keys);
        }
        changed
    }
}

impl Daemon {
    #[cfg(test)]
    pub(super) fn settle_subtasks(&mut self, rx: &std::sync::mpsc::Receiver<Msg>) {
        while !self.subtasks.pending.is_empty() {
            if let Msg::SubtasksIndexed(batch) = rx.recv_timeout(Duration::from_secs(3)).unwrap() {
                self.subtasks_indexed(batch);
            }
        }
    }

    pub(super) fn subtasks_indexed(&mut self, batch: Vec<Indexed>) {
        if self.subtasks.apply(batch) {
            // A phone may already have read this note before indexing.
            self.control_changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::queued_person_push_tests::{daemon, worker_ticket};
    use super::*;

    fn add(d: &mut Daemon, key: &str, column: &str) -> Ulid {
        let id = Ulid::new();
        let mut t = worker_ticket(id, column, "a");
        t.short_key = key.into();
        d.board.tickets.push(t);
        id
    }

    fn write(d: &mut Daemon, story: Ulid, note: Option<Ulid>, text: &str) -> Option<Ulid> {
        match d.write_note(story, note, text.into(), None, &Principal::Local) {
            Response::NoteWritten { note } => note,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn agent_reads_resolve_before_compacting_and_never_rewrite_the_description() {
        use serde_json::json;

        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = daemon(dir.path());
        let (session, crown) = (d.board.sessions[0].id, d.board.sessions[0].ticket);
        let mut seat = worker_ticket(crown, "IN PROGRESS", "a");
        seat.short_key = "T-900".into();
        d.board.tickets.push(seat);
        d.board.crown = Some(crown);
        let story = add(&mut d, "T-1", "TODO");
        let copy = add(&mut d, "T-12", "DONE");
        let doctor = add(&mut d, "T-13", "REVIEW");
        d.board.ticket_mut(copy).unwrap().title = "Launch copy".into();
        d.board.ticket_mut(doctor).unwrap().title = "Doc\x1b[31mtor\n\u{202e}".into();
        let body = "Launch\n\n## Summary\n- [ ] T-12\n- [x] T-13\n- [ ] Approve T-12";
        let note = write(&mut d, story, None, body).unwrap();
        let read = |d: &mut Daemon, full| {
            let cmd = Command::AgentReadTicket { key: "T-1".into(), plan: false, full };
            let response = d.handle_agent_for_reader(session, cmd, 6);
            let Response::AgentTicket { ticket } = response else { panic!("{response:?}") };
            serde_json::to_value(ticket).unwrap()
        };
        d.subtasks.mode = Subtasks::Off;
        let manual = json!({"note":note, "text":"Approve T-12", "done":false});
        assert_eq!(
            read(&mut d, true)["summary"],
            json!({
                "about":mcp::SUMMARY_ABOUT,
                "rows":[{"note":note, "text":"T-12", "done":false},
                        {"note":note, "text":"T-13", "done":true}, manual]
            })
        );

        // No index results yet. Both marks disagree with current progress.
        d.subtasks.mode = Subtasks::CURRENT;
        let full = read(&mut d, true);
        let done = json!({"note":note, "text":"T-12", "done":true, "child_key":"T-12",
                          "child_title":"Launch copy", "child_state":"live"});
        let open = json!({"note":note, "text":"T-13", "done":false, "child_key":"T-13",
                          "child_title":"Doc[31mtor", "child_state":"live"});
        assert_eq!(full["description"], body);
        assert_eq!(full["summary"]["rows"], json!([done, open, manual]));
        assert_eq!(read(&mut d, false)["summary"], json!({"ticked":1, "rows":[open, manual]}));

        let child = d.board.ticket_mut(copy).unwrap();
        child.column = "REVIEW".into();
        child.title = "New copy".into();
        assert_eq!(read(&mut d, false)["summary"]["rows"][0]["child_title"], "New copy");
        assert!(matches!(d.archive_ticket(copy, &Principal::Local), Response::Ok));
        let archived = read(&mut d, true);
        assert_eq!(archived["summary"]["rows"][0]["child_state"], "archived");
        assert_eq!(archived["summary"]["rows"][0]["done"], true);
        assert_eq!(archived["description"], body);
        assert_eq!(read(&mut d, false)["summary"], json!({"ticked":1, "rows":[open, manual]}));
        let cmd = Command::AgentReadNote { note, key: Some("T-1".into()) };
        let response = d.handle_agent(session, cmd);
        let Response::Note { text, meta } = response else { panic!("{response:?}") };
        assert_eq!(text, body);
        assert_eq!(meta.rev, 1);
    }

    #[test]
    fn agent_reads_keep_aliases_literal_and_count_each_row_once_across_notes() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = daemon(dir.path());
        let (session, story) = (d.board.sessions[0].id, d.board.sessions[0].ticket);
        d.board.tickets.push(worker_ticket(story, "IN PROGRESS", "a"));
        d.board.crown = Some(story);
        let child = add(&mut d, "T-2", "TODO");
        let alias = mesimon_core::team::provisional_key_wide(child, 12);
        let first = format!("## Summary\n- [x] T-1\n- [x] T-77\n- [x] {alias}");
        write(&mut d, story, None, &first);
        let second = write(&mut d, story, None, "## Summary\n- [ ] T-2").unwrap();
        d.board.ticket_mut(child).unwrap().archived = Some(mesimon_core::board::Archived {
            at: "@0".into(),
            until: Some("@4102444800".into()),
            by: "local".into(),
            needs_you: false,
        });
        let read = |d: &mut Daemon| {
            let response =
                d.handle_agent_for_reader(session, Command::AgentGetTicket { full: false }, 6);
            let Response::AgentTicket { ticket } = response else { panic!("{response:?}") };
            ticket.summary.unwrap()
        };
        let summary = read(&mut d);
        let rows = &summary.rows;
        assert_eq!(summary.ticked, 0);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].child_state.as_deref(), Some("this_ticket"));
        assert_eq!(rows[1].child_state.as_deref(), Some("missing"));
        assert_eq!(rows[1].child_key.as_deref(), Some("T-77"));
        assert!(rows[..2].iter().all(|r| r.child_title.is_none()));
        assert_eq!(rows[2].text, alias);
        assert_eq!(rows[2].child_title.as_deref(), Some("worker"));
        assert_eq!(rows[3].note, second);
        assert_eq!(rows[3].text, "T-2");
        assert!(rows[3].child_title.is_none());
        for row in &rows[2..] {
            assert_eq!(row.child_key.as_deref(), Some("T-2"));
            assert_eq!(row.child_state.as_deref(), Some("snoozed"));
        }
        d.board.ticket_mut(child).unwrap().column = "DONE".into();
        let moved = read(&mut d);
        assert_eq!(moved.ticked, 2);
        assert_eq!(moved.rows, rows[..2]);
    }

    #[test]
    fn gates_read_disk_before_index_ready_and_offer_resolves_the_child_again() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = daemon(dir.path());
        let story = add(&mut d, "T-1", "TODO");
        let child = add(&mut d, "T-2", "REVIEW");
        d.board.column_mut("TODO").unwrap().settings.requires_ticked = true;
        d.board.column_mut("IN PROGRESS").unwrap().settings.requires_ticked = true;
        let body = "## Summary\n- [x] T-2\n- [x] Approve T-2";
        let note = write(&mut d, story, None, body).unwrap();
        assert_eq!(d.open_boxes(story), 1, "the open child overrides the saved tick");
        assert_eq!(
            d.column_gate(story, "IN PROGRESS").unwrap(),
            "sub-task T-2 (REVIEW) is still open before IN PROGRESS"
        );
        assert!(matches!(d.archive_ticket(story, &Principal::Local),
            Response::Err { message } if message.contains("T-2 (REVIEW)")));
        assert!(d.archive_held(d.board.ticket(story).unwrap()));
        d.board.ticket_mut(child).unwrap().column = "DONE".into();
        assert!(!d.archive_held(d.board.ticket(story).unwrap()));
        assert!(d.column_gate(story, "IN PROGRESS").is_none());
        d.board.ticket_mut(child).unwrap().column = "TODO".into();
        assert!(d.archive_held(d.board.ticket(story).unwrap()));
        assert!(matches!(d.archive_ticket(child, &Principal::Local), Response::Ok));
        assert!(!d.archive_held(d.board.ticket(story).unwrap()));
        assert_eq!(store::read_note(&d.paths, "T-1", note).unwrap(), body);
        assert_eq!(d.board.ticket(story).unwrap().note(note).unwrap().rev, 1);
        // Same metadata, different bytes: only a fresh gate read sees this.
        store::save_note(&d.paths, "T-1", note, "## Summary\n- [ ] T-2: title").unwrap();
        assert_eq!(
            d.column_gate(story, "IN PROGRESS").unwrap(),
            "1 summary box is unticked — tick it or take it out before IN PROGRESS"
        );
        assert!(d.archive_held(d.board.ticket(story).unwrap()));
    }

    #[test]
    fn direct_rows_count_duplicates_and_never_recurse_through_cycles() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = daemon(dir.path());
        let a = add(&mut d, "T-1", "REVIEW");
        let b = add(&mut d, "T-2", "DONE");
        write(&mut d, a, None, "# Summary\n- [ ] T-2\n- [ ] T-2\n- [x] T-1\n- [x] T-99");
        write(&mut d, b, None, "# Summary\n- [ ] T-1");
        assert_eq!(d.open_boxes(a), 2);
        assert_eq!(d.summary_gate(a).first.as_deref(), Some("T-1 (this ticket)"));
        assert_eq!(d.open_boxes(b), 1);
        d.board.ticket_mut(b).unwrap().column = "REVIEW".into();
        assert_eq!(d.open_boxes(a), 4);
        assert!(matches!(d.delete_ticket(b, false), Response::Ok));
        assert_eq!(d.summary_gate(a).first.as_deref(), Some("T-2 (unavailable)"));
        assert!(matches!(d.restore_ticket(b), Response::Ok));
        assert_eq!(d.summary_gate(a).first.as_deref(), Some("T-2 (REVIEW)"));
    }

    #[test]
    fn startup_saved_edits_removal_undo_and_promotion_keep_every_parent() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, rx) = daemon(dir.path());
        let a = add(&mut d, "T-1", "TODO");
        let b = add(&mut d, "T-2", "TODO");
        let child = add(&mut d, "T-3", "REVIEW");
        let alias = mesimon_core::team::provisional_key_wide(child, 12);
        d.board.ticket_mut(child).unwrap().short_key = alias.clone();
        let body = format!("## Summary\n- [ ] {}", alias.to_ascii_uppercase());
        d.subtasks = Index::start(Subtasks::Off, &d.paths, &d.board, &d.tx);
        let note = write(&mut d, a, None, &body).unwrap();
        let other = write(&mut d, a, None, &body).unwrap();
        d.subtasks = Index::start(Subtasks::CURRENT, &d.paths, &d.board, &d.tx);
        let settle = |d: &mut Daemon| {
            d.settle_subtasks(&rx);
            d.subtasks
                .references(&d.board)
                .filter(|(_, t, _)| t.is_some_and(|t| t.id == child))
                .flat_map(|(_, _, sources)| sources.iter().map(|((story, _), _)| *story))
                .collect::<HashSet<_>>()
        };
        assert_eq!(settle(&mut d), HashSet::from([a]));
        d.board.ticket_mut(child).unwrap().short_key = "T-3".into();
        write(&mut d, b, None, "## Summary\n- [ ] T-3");
        write(&mut d, a, Some(other), "");
        assert_eq!(settle(&mut d), HashSet::from([a, b]));
        write(&mut d, a, Some(note), "## Summary\n- [ ] T-3");
        write(&mut d, a, Some(note), "## Summary\n- [ ] T-3: title");
        assert_eq!(settle(&mut d), HashSet::from([b]));
        write(&mut d, a, Some(note), &body);
        let stale = Indexed {
            source: (a, note),
            stamp: d.subtasks.pending[&(a, note)],
            keys: vec![(1, "T-99".into())],
        };
        assert!(matches!(d.delete_ticket(a, false), Response::Ok));
        assert_eq!(settle(&mut d), HashSet::from([b]));
        assert!(matches!(d.restore_ticket(a), Response::Ok));
        // Undo restored the same note and revision. The old read still lost.
        d.subtasks.apply(vec![stale]);
        assert!(!d.subtasks.by_key.contains_key("T-99"));
        assert_eq!(settle(&mut d), HashSet::from([a, b]));
        assert!(!d.subtasks.by_note.contains_key(&(a, other)));
    }
}
