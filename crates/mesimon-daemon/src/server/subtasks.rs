//! Summary gates and the reverse note index (T-2017). The offer caches
//! source facts only. A gate always reads disk, even during index startup.

use super::*;
use mesimon_core::summary::{self, Subtask, Subtasks};
use ulid::Ulid;

#[derive(Default)]
pub(super) struct Boxes {
    manual_open: usize,
    keys: Vec<String>,
}

impl Boxes {
    fn add(&mut self, mode: Subtasks, body: &str) {
        for row in summary::extract(body) {
            if mode.key(&row).is_some() {
                self.keys.push(row.text);
            } else if !row.done {
                self.manual_open += 1;
            }
        }
    }

    pub(super) fn open(&self, board: &Board, story: Ulid) -> Open {
        let mut result = Open { count: self.manual_open, first: None };
        for key in &self.keys {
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

struct Read {
    source: Source,
    stamp: Stamp,
    key: String,
    body: Option<String>,
}

pub(super) struct Indexed {
    source: Source,
    stamp: Stamp,
    keys: Vec<String>,
}

/// Keep references by their written key even while a child is missing.
/// A note owns its edges, so removing one of two notes cannot unlink both.
pub(super) struct Index {
    mode: Subtasks,
    reads: Option<Sender<Read>>,
    serial: u64,
    pending: HashMap<Source, Stamp>,
    by_note: HashMap<Source, Vec<String>>,
    by_key: HashMap<String, HashSet<Source>>,
}

impl Index {
    pub(super) fn start(mode: Subtasks, paths: &Paths, board: &Board, tx: &Sender<Msg>) -> Self {
        let mut index = Self {
            mode,
            reads: None,
            serial: 0,
            pending: HashMap::new(),
            by_note: HashMap::new(),
            by_key: HashMap::new(),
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

    pub(super) fn queue(
        &mut self,
        ticket: &Ticket,
        n: &mesimon_core::board::NoteMeta,
        body: Option<&str>,
    ) {
        if n.helper.is_some() {
            self.remove((ticket.id, n.id));
            return;
        }
        let Some(reads) = &self.reads else { return };
        self.serial = self.serial.wrapping_add(1);
        let source = (ticket.id, n.id);
        let stamp = (n.rev, self.serial);
        self.pending.insert(source, stamp);
        let _ = reads.send(Read {
            source,
            stamp,
            key: ticket.short_key.clone(),
            body: body.map(str::to_owned),
        });
    }

    /// A provisional alias still names the child after promotion. Resolve
    /// only the aliases actually referenced, using the board's tie-break.
    #[cfg_attr(not(test), expect(dead_code, reason = "consumed by Remote Control in slice 5"))]
    pub(super) fn stories(&self, board: &Board, child: &Ticket) -> HashSet<Ulid> {
        let mut parents = HashSet::new();
        let mut add = |key: &str| {
            if let Some(sources) = self.by_key.get(key) {
                parents.extend(sources.iter().map(|(id, _)| *id));
            }
        };
        add(&child.short_key);
        // Bound the lookup by the possible alias lengths, independent of
        // how many different tickets the stories name.
        for width in mesimon_core::team::PROVISIONAL_TAIL..=26 {
            let key = mesimon_core::team::provisional_key_wide(child.id, width);
            if self.by_key.contains_key(&key)
                && board.ticket_by_key(&key).is_some_and(|t| t.id == child.id)
            {
                add(&key);
            }
        }
        parents
    }

    pub(super) fn remove(&mut self, source: Source) {
        self.pending.remove(&source);
        for key in self.by_note.remove(&source).into_iter().flatten() {
            if let Some(sources) = self.by_key.get_mut(&key) {
                sources.remove(&source);
                if sources.is_empty() {
                    self.by_key.remove(&key);
                }
            }
        }
    }

    pub(super) fn apply(&mut self, batch: Vec<Indexed>) {
        for Indexed { source, stamp, mut keys } in batch {
            if self.pending.get(&source) != Some(&stamp) {
                continue;
            }
            self.remove(source);
            if !keys.is_empty() {
                for key in &mut keys {
                    if let Some(tail) = mesimon_core::team::parse_provisional_key(key) {
                        *key = format!("P-{tail}");
                    }
                    self.by_key.entry(key.clone()).or_default().insert(source);
                }
                self.by_note.insert(source, keys);
            }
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
    fn gates_read_disk_before_index_ready_and_offer_resolves_the_child_again() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = daemon(dir.path());
        let story = add(&mut d, "T-1", "TODO");
        let child = add(&mut d, "T-2", "REVIEW");
        d.board.column_mut("TODO").unwrap().settings.requires_ticked = true;
        d.board.column_mut("IN PROGRESS").unwrap().settings.requires_ticked = true;
        let body = "## Summary\n- [x] T-2\n- [x] Approve T-2";
        let note = write(&mut d, story, None, body).unwrap();
        assert_eq!(d.open_boxes(story), 0, "production still follows the saved mark");
        d.subtasks = Index::start(Subtasks::On, &d.paths, &d.board, &d.tx);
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
        d.subtasks = Index::start(Subtasks::On, &d.paths, &d.board, &d.tx);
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
        let note = write(&mut d, a, None, &body).unwrap();
        let other = write(&mut d, a, None, &body).unwrap();
        d.subtasks = Index::start(Subtasks::On, &d.paths, &d.board, &d.tx);
        let settle = |d: &mut Daemon| {
            while !d.subtasks.pending.is_empty() {
                if let Msg::SubtasksIndexed(rows) = rx.recv_timeout(Duration::from_secs(3)).unwrap()
                {
                    d.subtasks.apply(rows);
                }
            }
            d.subtasks.stories(&d.board, d.board.ticket(child).unwrap())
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
            keys: vec!["T-99".into()],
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
