//! Settings › Behaviour › Import (T-1532): another board's columns, tags or
//! settings laid on this one, from the boards open in mesimon right now.
//!
//! Two pages in one dialog: the open boards, each with what its file holds,
//! then for the one chosen three switches and the Import row. The columns
//! are offered only while every ticket here keeps its column, and say which
//! one would not otherwise. The walk and each board's file are read off the
//! draw thread (`boards::sources`); the daemon reads the file again when it
//! applies (`Command::ImportBoard`).

use super::*;
use crate::boards::Source;
use mesimon_core::structure::{self, Parts, Stranded};
use mesimon_core::text::scrub_cells;
use unicode_width::UnicodeWidthStr;

/// How old the open boards may be before the Behaviour page looks again.
const IMPORT_FRESH_MS: u64 = 5_000;

/// The switches page's rows: three switches, a gap, the Import row.
const SWITCHES: usize = 3;
const GAP: usize = 3;
const GO: usize = 4;

impl App {
    /// The board chosen on the list, once one is.
    fn import_source(&self) -> Option<&Source> {
        let Mode::Import { from: Some(at), .. } = &self.mode else { return None };
        self.import_sources.as_ref()?.get(*at)
    }

    /// The ticket that would lose its column, for the board chosen.
    fn import_stranded(&self) -> Option<Stranded> {
        structure::stranded(&self.board, &self.import_source()?.board)
    }

    /// What is sent: the switches, with the columns off while a ticket
    /// would lose its column.
    fn import_parts_sent(&self) -> Parts {
        let mut p = self.import_parts;
        if self.import_stranded().is_some() {
            p.columns = false;
        }
        p
    }

    /// The dialog's title, its rows (each a line of its own words), which
    /// rows are gaps, and the line under them.
    pub(crate) fn import_view(&self) -> (String, Vec<(String, String)>, Vec<bool>) {
        let Mode::Import { from, .. } = &self.mode else { return Default::default() };
        let Some(src) = from.and_then(|_| self.import_source()) else {
            let line = "boards open in mesimon right now".to_string();
            let rows: Vec<(String, String)> = match &self.import_sources {
                None => vec![("looking for open boards…".into(), line)],
                Some(list) if list.is_empty() => vec![(
                    "no other board is open".into(),
                    "open it in mesimon, then come back".into(),
                )],
                Some(list) => {
                    let names: Vec<String> =
                        list.iter().map(|b| scrub_cells(&b.name, false)).collect();
                    let w = names.iter().map(|n| n.width()).max().unwrap_or(0);
                    list.iter()
                        .zip(&names)
                        .map(|(b, name)| {
                            let label = format!(
                                "{name}{}  {} ∙ {}",
                                " ".repeat(w - name.width()),
                                structure::summary(&b.board),
                                super::tilde_home(&b.path)
                            );
                            (label, line.clone())
                        })
                        .collect()
                }
            };
            let gaps = vec![false; rows.len()];
            return ("IMPORT".into(), rows, gaps);
        };
        let name = scrub_cells(&src.name, false);
        let here = &self.board;
        let b = &src.board;
        let stranded = self.import_stranded();
        let p = self.import_parts;
        let dot = |on: bool| if on { "●" } else { "○" };
        let columns = match &stranded {
            Some(s) => format!("✕ Columns         {}", s.words(&name)),
            None => {
                let keys: Vec<&str> = here.tickets.iter().map(|t| t.short_key.as_str()).collect();
                let keep = match keys.as_slice() {
                    [] => String::new(),
                    [one] => format!(" ∙ {one} keeps its column"),
                    [a, b] => format!(" ∙ {a} and {b} keep theirs"),
                    many => format!(" ∙ all {} tickets keep theirs", many.len()),
                };
                format!(
                    "{} Columns         {} in place of these {}{keep}",
                    dot(p.columns),
                    b.columns.len(),
                    here.columns.len()
                )
            }
        };
        let added = structure::tags_added(here, b);
        let kept: Vec<String> = b
            .tags
            .iter()
            .filter(|t| here.tag_def(t.group, &t.name).is_some())
            .map(|t| scrub_cells(&t.name, false))
            .collect();
        let tags = match (added, kept.len()) {
            (0, _) => "nothing new".to_string(),
            (n, 0) => format!("adds {n}"),
            (n, 1) => format!("adds {n} ∙ {} keeps its colour", kept[0]),
            (n, _) => format!("adds {n} ∙ {} keep their colour", kept.join(", ")),
        };
        let rows = vec![
            (columns, String::new()),
            (format!("{} Tags            {tags}", dot(p.tags)), String::new()),
            (
                format!(
                    "{} Board settings  {}",
                    dot(p.settings),
                    crate::boards::settings_words(b, false)
                ),
                String::new(),
            ),
            (String::new(), String::new()),
            ("Import".into(), String::new()),
        ];
        let line = if stranded.is_some() && (p.tags || p.settings) {
            "imports tags and settings ∙ this board keeps its columns".to_string()
        } else if stranded.is_some() || !p.any() {
            "nothing is switched on".to_string()
        } else {
            "no ticket moves ∙ the crown and Remote Control stay as they are".to_string()
        };
        let rows = rows.into_iter().map(|(label, _)| (label, line.clone())).collect();
        let mut gaps = vec![false; GO + 1];
        gaps[GAP] = true;
        (format!("IMPORT FROM {}", name.to_uppercase()), rows, gaps)
    }

    /// The Import door's words on `Ctx`, and Enter's word in the list.
    pub(super) fn fill_import_ctx(&self, c: &mut Ctx) {
        c.import_word = match (&self.import_sources, self.board_scanner) {
            (Some(list), _) if !list.is_empty() => format!("{} open", list.len()),
            (Some(_), _) | (None, None) => "none open".into(),
            (None, Some(_)) => "looking…".into(),
        };
        let Mode::Import { idx, from } = &self.mode else { return };
        c.import_switches = from.is_some();
        c.import_enter_word = match from {
            None => match &self.import_sources {
                Some(list) if *idx < list.len() => "next",
                _ => "",
            },
            Some(_) if *idx < SWITCHES => "switch",
            Some(_) if *idx == GO && self.import_parts_sent().any() => "import",
            Some(_) => "",
        };
    }

    /// Look for the open boards again, off the draw thread, unless a look
    /// is already out. A test app has no walk and finds none.
    fn scan_import(&mut self) {
        if self.import_rx.is_some() {
            return;
        }
        match self.board_scanner {
            Some(walk) => {
                self.import_rx = Some(crate::boards::sources(walk, self.repo_root.clone()))
            }
            None => {
                self.import_sources.get_or_insert_with(Vec::new);
            }
        }
    }

    /// The walk's answer, when it comes; and on the Behaviour page, a look
    /// again once the last is stale, so the door's count is today's.
    pub(crate) fn poll_import(&mut self) -> bool {
        let mut dirty = false;
        if let Some(rx) = &self.import_rx {
            let found = match rx.try_recv() {
                Ok(found) => Some(found),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Vec::new()),
            };
            if let Some(found) = found {
                self.import_rx = None;
                self.import_scanned_at = Some((self.now)());
                // The list a person is choosing from holds still.
                if !matches!(self.mode, Mode::Import { from: Some(_), .. }) {
                    self.import_sources = Some(found);
                    dirty = true;
                }
            }
        }
        let behaviour = matches!(self.mode, Mode::Settings { .. })
            && self.settings_section == keymap::SettingsSection::Behaviour;
        let stale = self
            .import_scanned_at
            .is_none_or(|at| (self.now)().saturating_sub(at) >= IMPORT_FRESH_MS);
        if behaviour && stale && self.board_scanner.is_some() {
            self.scan_import();
        }
        dirty
    }

    /// The door: the list of open boards, looked for afresh.
    pub(super) fn open_import(&mut self) {
        self.mode = Mode::Import { idx: 0, from: None };
        self.import_parts = Parts::default();
        self.scan_import();
    }

    /// The row under the cursor moves, past the gap.
    pub(super) fn import_step(&mut self, down: bool) {
        let n = self.import_view().1.len();
        let Mode::Import { idx, from } = &mut self.mode else { return };
        let mut at = step(*idx, n, down);
        if from.is_some() && at == GAP {
            at = step(at, n, down);
        }
        *idx = at;
    }

    /// Space, or Enter on a switch: that switch. The columns of a board a
    /// ticket would lose its column to stay off, and the status says why.
    pub(super) fn import_switch(&mut self) {
        let Mode::Import { idx, from: Some(_) } = self.mode else { return };
        match idx {
            0 => {
                if let Some(s) = self.import_stranded() {
                    let name = self.import_source().map(|b| b.name.clone()).unwrap_or_default();
                    self.status = s.words(&scrub_cells(&name, false));
                    return;
                }
                self.import_parts.columns = !self.import_parts.columns;
            }
            1 => self.import_parts.tags = !self.import_parts.tags,
            2 => self.import_parts.settings = !self.import_parts.settings,
            _ => {}
        }
    }

    /// Enter: a board chosen, a switch switched, or the import sent.
    pub(super) fn import_act(&mut self) -> Result<()> {
        let Mode::Import { idx, from } = self.mode.clone() else { return Ok(()) };
        let Some(_) = from else {
            if self.import_sources.as_ref().is_some_and(|l| idx < l.len()) {
                self.import_parts = Parts::default();
                self.mode = Mode::Import { idx: GO, from: Some(idx) };
            }
            return Ok(());
        };
        if idx < SWITCHES {
            self.import_switch();
            return Ok(());
        }
        let parts = self.import_parts_sent();
        let Some(src) = self.import_source().cloned() else { return Ok(()) };
        if idx != GO || !parts.any() {
            return Ok(());
        }
        let name = scrub_cells(&src.name, false);
        // What was shown of the parts sent, and no more (round 2, B6).
        let digest = structure::digest(&src.board, parts);
        let sent = Command::ImportBoard { folder: src.path, parts, digest, read: None };
        match self.client.request(sent)? {
            Response::Err { message } => {
                // A source changed since it was shown (round 1, B6): back to
                // the list, looked for again, so what is chosen is today's.
                if message.ends_with(structure::LOOK_AGAIN) {
                    self.import_sources = None;
                    self.mode = Mode::Import { idx: 0, from: None };
                    self.scan_import();
                }
                self.status = message;
            }
            _ => {
                self.refresh_soon()?;
                let brought: Vec<&str> = [
                    (parts.columns, "columns"),
                    (parts.tags, "tags"),
                    (parts.settings, "settings"),
                ]
                .into_iter()
                .filter_map(|(on, w)| on.then_some(w))
                .collect();
                let what = match brought.as_slice() {
                    [one] => one.to_string(),
                    [a, b] => format!("{a} and {b}"),
                    _ => brought.join(", "),
                };
                self.status = format!("{what} imported from {name}");
                self.return_to_settings(Verb::Import);
            }
        }
        Ok(())
    }

    /// Esc: the switches back to the list, the list back to Settings.
    pub(super) fn import_back(&mut self) {
        match self.mode {
            Mode::Import { from: Some(at), .. } => {
                self.mode = Mode::Import { idx: at, from: None };
            }
            _ => self.return_to_settings(Verb::Import),
        }
    }
}
