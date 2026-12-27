//! A board laid like another (T-1532): Setup's "Like another board" and
//! Settings › Behaviour › Import, on the writer.
//!
//! The source is read before the writer sees the command: the connection
//! thread reads it (`store::read_source`, bounded and following no link)
//! and the command carries the result in a field no client can send. Here
//! the whole of what it would make is planned against the board as it
//! stands (`structure::plan`, every bound a person's own edit meets), the
//! file written, and only then is it adopted and the switches it turned
//! applied to what already stands (round 1, B2-B5).

use super::*;
use mesimon_core::structure::{self, Lay, Like, Parts, Source, SourceRead};

impl Daemon {
    /// `Command::ApplySetup` (T-816) and, with `like`,
    /// `Command::ApplySetupLike` (T-1532): Setup's answers in one turn. The
    /// template replaces the columns only while the board has no ticket (a
    /// phone may have filed one before the person reached Setup); the
    /// workspace is kept as asked or copied, a folder that can cut no
    /// worktree yet included, since a start there falls back by itself
    /// (`start_falls_back`, T-2134); pull requests need a repository with a
    /// commit, so an answer sent before Setup knew of none is on your own;
    /// the brief goes on, as Setup showed it. Like another board, its
    /// structure is laid for what its switches bring: its columns in place of the template's (with
    /// their own agent rules), its tags in place of the starters, and its
    /// settings in place of Setup's answers. With every switch off it is
    /// the plain Setup, and the source is not needed.
    pub(super) fn apply_setup(
        &mut self,
        template: mesimon_core::board::Template,
        noun: &str,
        merge_into: MergeInto,
        workspace: WorkspaceStrategy,
        agent_tools: mesimon_core::board::AgentTools,
        like: Option<(Like, Option<Box<SourceRead>>)>,
    ) -> Response {
        if self.columns_barred {
            return Response::Err { message: self.barred_message("columns") };
        }
        let src = match like.filter(|(l, _)| l.parts.any()) {
            Some((l, read)) => match source_read(read, &l.digest, l.parts) {
                Ok(src) => Some((l.parts, src)),
                Err(message) => return Response::Err { message },
            },
            None => None,
        };
        let empty = self.board.tickets.is_empty();
        let folder = worktree::folder(&self.paths.repo_root);
        let no_repo = folder == worktree::Folder::NoRepo;
        let (template, merge_into) = match folder {
            worktree::Folder::Worktrees => (template, merge_into),
            _ => (Default::default(), MergeInto::Main),
        };
        // Columns previewed onto an empty board cannot come as shown once
        // another client filed a ticket (round 2, B2): refused before any
        // rule changes, so the person chooses again, and no column is left
        // with Setup's tools in place of the ones previewed.
        if let Some((parts, src)) = &src {
            if parts.columns && !empty {
                return Response::Err {
                    message: format!(
                        "a ticket was filed here while Setup was open, so {}'s columns cannot \
                         come as shown ∙ choose again",
                        mesimon_core::text::scrub_cells(&src.name, false)
                    ),
                };
            }
        }
        let mut next = self.board.clone();
        let columns_come = empty && src.as_ref().is_some_and(|(p, _)| p.columns);
        let noun = if noun == "MR" { "MR" } else { "PR" };
        if empty && !columns_come {
            let _ = next.apply_template(template, noun);
        }
        if !columns_come {
            for c in &mut next.columns {
                c.settings.agent_tools = agent_tools;
            }
        }
        let (mut merge_into, mut workspace, mut brief) = (merge_into, Some(workspace), true);
        if let Some((parts, src)) = &src {
            let parts = Parts { columns: columns_come, ..*parts };
            let how = if empty { Lay::Fresh } else { Lay::Onto };
            let machine = &self.machine_tiers.value.tiers;
            next = match structure::plan(&next, &src.name, &src.board, parts, how, machine) {
                Ok((next, _)) => next,
                Err(message) => return Response::Err { message },
            };
            if parts.settings {
                if !no_repo {
                    merge_into = src.board.merge_into.clone();
                }
                workspace = src.board.workspace;
                brief = src.board.system_prompt;
            }
        }
        next.workspace = workspace;
        next.system_prompt = brief;
        next.setup_pending = false;
        next.merge_into = merge_into;
        self.commit_structure(next)
    }

    /// `Command::ImportBoard` (T-1532): Settings › Behaviour › Import. The
    /// tags this board lacks are added and its own keep their colours; the
    /// columns are replaced only while every ticket here keeps its column,
    /// and refused in words otherwise, with nothing changed.
    pub(super) fn import_board(
        &mut self,
        parts: Parts,
        digest: &str,
        read: Option<Box<SourceRead>>,
    ) -> Response {
        if self.columns_barred {
            return Response::Err { message: self.barred_message("columns") };
        }
        if !parts.any() {
            return Response::Err { message: "nothing to import".into() };
        }
        let src = match source_read(read, digest, parts) {
            Ok(src) => src,
            Err(message) => return Response::Err { message },
        };
        let machine = &self.machine_tiers.value.tiers;
        let mut next =
            match structure::plan(&self.board, &src.name, &src.board, parts, Lay::Onto, machine) {
                Ok((next, _)) => next,
                Err(message) => return Response::Err { message },
            };
        if parts.settings {
            next.workspace = src.board.workspace;
            next.merge_into = src.board.merge_into.clone();
        }
        self.commit_structure(next)
    }

    /// Setup's and an import's one way onto the board: where branches land
    /// checked, `next` written, and only then adopted, so a board whose file
    /// cannot be written refuses with nothing changed and nothing told
    /// (round 1, B5). What it turned off is then off for what already
    /// stands, as each row's own switch does it, and what it turned on
    /// reaches what stands too (B2): watches off ends every watch, a column that now frees
    /// trees queues those standing in it, and a new merge target reads the
    /// forge afresh.
    pub(super) fn commit_structure(&mut self, next: Board) -> Response {
        // Only a target this change chooses is its to judge (round 2, B5):
        // a board's own target, standing or gone, blocks no other import.
        if next.merge_into != self.board.merge_into {
            if let Err(message) = self.check_merge_into(&next.merge_into) {
                return Response::Err { message };
            }
        }
        if let Err(e) =
            store::save_columns_if_changed(&self.paths, &next, &mut self.columns_written)
        {
            return Response::Err { message: format!("the board could not be saved: {e}") };
        }
        let fx = structure::effects(&self.board, &next);
        let merge_moved = self.board.merge_into != next.merge_into;
        let proposes_changed = self.board.crown_proposes != next.crown_proposes;
        structure::adopt(&mut self.board, next);
        self.crown_docs.set_proposes(self.board.crown_proposes);
        if proposes_changed {
            self.crown_rules.forget(None);
        }
        if fx.watches_off && !(self.crown_watched.is_empty() && self.crown_followed.is_empty()) {
            self.crown_followed.clear();
            for id in std::mem::take(&mut self.crown_watched) {
                self.hold_unwatched_sends(id);
            }
            self.feed.board("automation", "crown_watch_dropped", self.board.crown);
            // On disk before the reply, not at the next tick (round 2, B3):
            // a crash in between must not bring the watches back.
            self.persist_crown();
        }
        if fx.starts_freeing {
            self.seed_column_evictions();
        }
        if fx.offers_changed {
            self.reclaim_cache = self.reclaim_figures();
        }
        if merge_moved {
            self.merge_into_moved();
        }
        self.persist_and_notify();
        Response::Ok
    }
}

/// The source the connection thread read, when it read one and it is what
/// was shown (round 1, B6): `digest` is the preview's of the parts switched
/// on (round 2), and an import that names none is refused, since it showed
/// nothing to agree to.
fn source_read(
    read: Option<Box<SourceRead>>,
    digest: &str,
    parts: Parts,
) -> Result<Source, String> {
    let src = (*read.ok_or_else(|| "the other board was not read".to_string())?)?;
    if digest.is_empty() || structure::digest(&src.board, parts) != digest {
        return Err(structure::changed(&src.name));
    }
    Ok(src)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn importing_proposal_settings_redelivers_the_matching_rules() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _, _rx) = super::super::queued_person_push_tests::daemon(dir.path());
        let session = uuid::Uuid::new_v4();
        let original = d.board.crown_proposes;
        for on in [!original, original] {
            let delivery = d.crown_rules.reserve(session, false).unwrap();
            d.crown_rules.acked(delivery, now_ms());
            let digest = d.crown_docs.view_digest().to_owned();
            let mut next = d.board.clone();
            next.crown_proposes = on;
            assert!(matches!(d.commit_structure(next), Response::Ok));
            assert_ne!(d.crown_docs.view_digest(), digest);
            assert_eq!(d.crown_docs.crown_view().contains(mcp::CHANGE_SHAPES), on);
            assert!(d.crown_rules.reserve(session, false).is_some());
        }
    }

    /// What the connection thread would attach for `src`, and the digest a
    /// preview of every part would have sent.
    fn read(d: &Daemon, src: &std::path::Path) -> (String, Option<Box<SourceRead>>) {
        read_parts(d, src, Parts::default())
    }

    fn read_parts(
        d: &Daemon,
        src: &std::path::Path,
        parts: Parts,
    ) -> (String, Option<Box<SourceRead>>) {
        let r = crate::store::read_source(&src.to_string_lossy(), &d.paths.repo_root);
        let digest = r.as_ref().map(|s| structure::digest(&s.board, parts)).unwrap_or_default();
        (digest, Some(Box::new(r)))
    }

    /// The other board's folder, its `columns.toml` written from `b`.
    fn source(dir: &std::path::Path, b: &Board) -> std::path::PathBuf {
        let repo = dir.join("source");
        let paths = Paths {
            repo_root: repo.clone(),
            proj16: "1532153215321532".into(),
            rt_dir: dir.join("src-rt"),
            state_dir: dir.join("src-state"),
            board_dir: repo.join(".mesimon"),
        };
        std::fs::create_dir_all(paths.board_dir.join("board")).unwrap();
        crate::store::save_columns(&paths, b).unwrap();
        repo
    }

    /// A daemon with one worktree ticket in DONE, its tree attached, DONE
    /// not freeing trees, a crown's ask sending and its ticket
    /// watched.
    fn bed(dir: &std::path::Path) -> (Daemon, ulid::Ulid, std::sync::mpsc::Receiver<Msg>) {
        let (mut d, _, rx) = super::super::queued_person_push_tests::daemon(dir);
        crate::testrepo::init(&d.paths.repo_root, "file", "base");
        let id = match d.create_ticket(
            &Principal::Local,
            "TODO".into(),
            "import".into(),
            Some(WorkspaceStrategy::Worktree),
            None,
        ) {
            Response::Created { id } => id,
            other => panic!("{other:?}"),
        };
        let b = worktree::provision(
            &d.paths.repo_root,
            &d.paths.worktrees_root(),
            id,
            "T-1",
            "import",
            false,
            None,
        )
        .unwrap();
        d.worktrees.insert(id, b);
        d.board.column_mut("DONE").unwrap().settings.free_worktree = false;
        d.place_ticket(id, "DONE", Position::Top, &Principal::Local, None, "test").unwrap();
        d.column_evictions.clear();
        d.board.crown_watches = true;
        // The fixture's original queue and seat have a synthetic ticket.
        // The watch must cover the very seat whose permission it grants.
        d.board.sessions[0].ticket = id;
        d.queued[0].ticket = id;
        d.queued[0].by = Some(ulid::Ulid::new());
        d.queued[0].sends = true;
        d.crown_watched.insert(id);
        (d, id, rx)
    }

    /// Setup's plain answers (Kanban, PR, main, worktrees, full tools), like
    /// another board.
    fn setup_like(d: &mut Daemon, like: Like, got: Option<Box<SourceRead>>) -> Response {
        d.apply_setup(
            mesimon_core::board::Template::Kanban,
            "PR",
            MergeInto::Main,
            WorkspaceStrategy::Worktree,
            mesimon_core::board::AgentTools::Full,
            Some((like, got)),
        )
    }

    /// Same four columns, DONE freeing trees, watches disabled.
    fn without_watches() -> Board {
        let mut b = Board::with_default_columns();
        b.column_mut("DONE").unwrap().settings.free_worktree = true;
        b.crown_watches = false;
        b
    }

    /// B2 (round 1): what an import turns off is off for what stands now,
    /// as each row's own switch does it, and what it turns on reaches the
    /// trees already standing.
    #[test]
    fn an_import_revokes_what_it_turns_off_and_frees_what_it_turns_on() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, id, _rx) = bed(dir.path());
        let src = source(dir.path(), &without_watches());
        let (digest, got) = read(&d, &src);
        let r = d.import_board(Parts::default(), &digest, got);
        assert!(matches!(r, Response::Ok), "{r:?}");
        assert!(d.queued[0].held_for_person(), "ending a watch holds a person's agent's asks");
        assert!(d.crown_watched.is_empty(), "watches off ends every watch");
        assert!(d.column_evictions.contains_key(&id), "DONE now frees the tree standing there");
    }

    /// B5 (round 1): a board whose file cannot be written refuses the import
    /// and keeps everything as it was, in memory and in what it sends.
    #[test]
    fn an_unwritable_board_refuses_and_changes_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _id, _rx) = bed(dir.path());
        let src = source(dir.path(), &without_watches());
        let board_dir = d.paths.board_dir.join("board");
        let before = d.board.columns.clone();
        std::fs::set_permissions(&board_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let (digest, got) = read(&d, &src);
        let r = d.import_board(Parts::default(), &digest, got);
        std::fs::set_permissions(&board_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(r, Response::Err { .. }), "{r:?}");
        assert_eq!(d.board.columns, before);
        assert!(d.queued[0].sends, "nothing revoked for a change that did not happen");
    }

    /// T-2134: the notice's answer is kept or refused. One the file cannot
    /// take changes nothing in memory, so the next ticket shows it again.
    #[test]
    fn an_answer_the_board_cannot_keep_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _id, _rx) = bed(dir.path());
        let board_dir = d.paths.board_dir.join("board");
        let file = |d: &Daemon| {
            std::fs::read_to_string(d.paths.board_dir.join("board/columns.toml"))
                .unwrap_or_default()
        };
        let mode = |m| std::fs::set_permissions(&board_dir, PermissionsExt::from_mode(m)).unwrap();
        mode(0o555);
        for _ in 0..2 {
            let r = d.ack_shared_folder();
            assert!(
                matches!(&r, Response::Err { message } if message.contains("could not be saved")),
                "{r:?}"
            );
            assert!(!d.board.shared_folder_seen);
        }
        mode(0o755);
        assert!(!file(&d).contains("shared_folder_seen"));
        assert!(matches!(d.ack_shared_folder(), Response::Ok));
        assert!(d.board.shared_folder_seen && file(&d).contains("shared_folder_seen = true"));
    }

    /// B6 (round 1): a source changed between the preview and the press is
    /// refused, and the board keeps what it had; one that only filed a
    /// ticket over there (its counter moved) is no change here.
    #[test]
    fn a_source_changed_since_it_was_shown_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _id, _rx) = bed(dir.path());
        let mut b = without_watches();
        let src = source(dir.path(), &b);
        let (shown, _) = read(&d, &src);
        b.next_key = 900;
        source(dir.path(), &b);
        let (now, _) = read(&d, &src);
        assert_eq!(shown, now, "a ticket filed over there changes nothing here");
        b.crown_cost = true;
        source(dir.path(), &b);
        let (_, got) = read(&d, &src);
        let r = d.import_board(Parts::default(), &shown, got);
        let Response::Err { message } = r else { panic!("{r:?}") };
        assert!(message.ends_with(mesimon_core::structure::LOOK_AGAIN), "{message}");
        assert!(!d.board.crown_cost, "nothing was taken");
        // And an import that names no preview is not one.
        let (_, got) = read(&d, &src);
        assert!(matches!(d.import_board(Parts::default(), "", got), Response::Err { .. }));
    }

    /// B7 (round 1) and B3: Setup like another board is its own command, so
    /// a daemon that lacks it refuses it whole; with every switch off it is
    /// the plain Setup and needs no source at all, gone or not.
    #[test]
    fn setup_with_every_switch_off_needs_no_source() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _id, _rx) = bed(dir.path());
        let off = Parts { columns: false, tags: false, settings: false };
        let like = Like { folder: "/gone".into(), parts: off, digest: String::new() };
        let r = setup_like(&mut d, like, None);
        assert!(matches!(r, Response::Ok), "{r:?}");
        assert!(!d.board.setup_pending);
    }

    /// Round 2, B2: Setup like another board previewed its columns; a
    /// ticket another client filed before Done means they cannot come as
    /// shown, so Setup is refused before any rule changes, and the person
    /// chooses again. No column takes Setup's tools in their place.
    #[test]
    fn a_ticket_filed_during_setup_refuses_the_columns_it_previewed() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _id, _rx) = bed(dir.path());
        d.board.column_mut("TODO").unwrap().settings.agent_tools =
            mesimon_core::board::AgentTools::Read;
        let before = d.board.columns.clone();
        let mut b = without_watches();
        b.column_mut("TODO").unwrap().settings.agent_tools = mesimon_core::board::AgentTools::Off;
        let src = source(dir.path(), &b);
        let (digest, got) = read(&d, &src);
        let like =
            Like { folder: src.to_string_lossy().into_owned(), parts: Parts::default(), digest };
        let r = setup_like(&mut d, like, got);
        assert!(matches!(r, Response::Err { .. }), "{r:?}");
        assert_eq!(d.board.columns, before, "no rule changed");
    }

    /// Round 2, B3: a watch the import ended stays ended across a restart:
    /// the ledger is on disk as the reply leaves, and a ledger from before
    /// it brings back no watch the board's switch now refuses.
    #[test]
    fn an_ended_watch_stays_ended_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, id, _rx) = bed(dir.path());
        let crown =
            match d.create_ticket(&Principal::Local, "TODO".into(), "crown".into(), None, None) {
                Response::Created { id } => id,
                other => panic!("{other:?}"),
            };
        d.board.crown = Some(crown);
        d.persist_crown();
        let before = std::fs::read_to_string(d.paths.crown_file()).unwrap();
        assert!(before.contains(&id.to_string()), "the watch is on file: {before}");
        let src = source(dir.path(), &without_watches());
        let (digest, got) = read(&d, &src);
        assert!(matches!(d.import_board(Parts::default(), &digest, got), Response::Ok));
        // The files as the reply left them.
        let (ledger, _, _) = super::super::crownledger::load_or_recover(&d.paths);
        d.crown_watched.insert(crown);
        d.crown_watched.clear();
        d.restore_crown(ledger);
        assert!(d.crown_watched.is_empty(), "restored from the files of the reply");
        // On disk as the reply left: no watch, before any restore.
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(d.paths.crown_file()).unwrap()).unwrap();
        let watched = file.get("watched").and_then(|w| w.as_array()).map_or(0, Vec::len);
        assert_eq!(watched, 0, "the ledger was written at the reply: {file}");
        // A ledger written before the import: the board's off wins.
        std::fs::write(d.paths.crown_file(), &before).unwrap();
        let (ledger, _, _) = super::super::crownledger::load_or_recover(&d.paths);
        d.restore_crown(ledger);
        assert!(d.crown_watched.is_empty(), "watches off on the board brings none back");
    }

    /// Round 2, B5: a merge target the import does not choose is not its
    /// to judge, so a tags-only import goes through on a board whose own
    /// integration branch is gone; one it does choose, and this repository
    /// lacks, is refused before anything is written or adopted.
    #[test]
    fn only_a_merge_target_the_import_chooses_is_judged() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _id, _rx) = bed(dir.path());
        d.board.merge_into = MergeInto::Branch("gone".into());
        let mut b = without_watches();
        b.tags.push(mesimon_core::board::Tag {
            name: "P1".into(),
            group: 2,
            color: None,
            proposal: None,
        });
        let src = source(dir.path(), &b);
        let tags = Parts { columns: false, tags: true, settings: false };
        let (digest, got) = read_parts(&d, &src, tags);
        let r = d.import_board(tags, &digest, got);
        assert!(matches!(r, Response::Ok), "{r:?}");
        assert!(d.board.tag_def(2, "P1").is_some());
        d.board.merge_into = MergeInto::Main;
        b.merge_into = MergeInto::Branch("missing".into());
        let src = source(dir.path(), &b);
        let file = std::fs::read_to_string(d.paths.board_dir.join("board/columns.toml")).unwrap();
        let (digest, got) = read(&d, &src);
        let r = d.import_board(Parts::default(), &digest, got);
        assert!(matches!(r, Response::Err { .. }), "{r:?}");
        assert_eq!(d.board.merge_into, MergeInto::Main);
        let after = std::fs::read_to_string(d.paths.board_dir.join("board/columns.toml")).unwrap();
        assert_eq!(after, file, "nothing written");
    }

    /// Round 2, B6: what was not switched on may change between the
    /// preview and the press; what was may not.
    #[test]
    fn only_the_parts_switched_on_must_match_the_preview() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _id, _rx) = bed(dir.path());
        let mut b = without_watches();
        let src = source(dir.path(), &b);
        let tags = Parts { columns: false, tags: true, settings: false };
        let (shown, _) = read_parts(&d, &src, tags);
        b.crown_cost = true;
        source(dir.path(), &b);
        let (_, got) = read(&d, &src);
        assert!(matches!(d.import_board(tags, &shown, got), Response::Ok), "settings unselected");
        let (shown, _) = read_parts(&d, &src, tags);
        b.tags.push(mesimon_core::board::Tag {
            name: "P9".into(),
            group: 2,
            color: None,
            proposal: None,
        });
        source(dir.path(), &b);
        let (_, got) = read(&d, &src);
        assert!(matches!(d.import_board(tags, &shown, got), Response::Err { .. }), "tags selected");
    }
}
