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
    /// phone may have filed one before the person reached Setup); a
    /// worktree needs a repository to cut it from, so a folder with none
    /// gets the shared checkout whatever was asked; the brief goes on, as
    /// Setup showed it. Like another board, its structure is laid for what
    /// its switches bring: its columns in place of the template's (with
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
            Some((l, read)) => match source_read(read, &l.digest) {
                Ok(src) => Some((l.parts, src)),
                Err(message) => return Response::Err { message },
            },
            None => None,
        };
        let mut next = self.board.clone();
        let empty = next.tickets.is_empty();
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
                merge_into = src.board.merge_into.clone();
                workspace = src.board.workspace;
                brief = src.board.system_prompt;
            }
        }
        next.workspace = self.workspace_here(workspace);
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
        let src = match source_read(read, digest) {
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
            next.workspace = self.workspace_here(src.board.workspace);
            next.merge_into = src.board.merge_into.clone();
        }
        self.commit_structure(next)
    }

    /// Where a ticket works, as asked, where this folder can give it: a
    /// worktree needs a repository to cut it from.
    fn workspace_here(&self, asked: Option<WorkspaceStrategy>) -> Option<WorkspaceStrategy> {
        match asked {
            Some(WorkspaceStrategy::SharedCheckout) | None => asked,
            Some(_) if !self.has_repo() => Some(WorkspaceStrategy::SharedCheckout),
            Some(w) => Some(w),
        }
    }

    /// Setup's and an import's one way onto the board: where branches land
    /// checked, `next` written, and only then adopted, so a board whose file
    /// cannot be written refuses with nothing changed and nothing told
    /// (round 1, B5). What it turned off is then off for what already
    /// stands, as each row's own switch does it, and what it turned on
    /// reaches what stands too (B2): a crown no longer sending holds its
    /// waiting asks, watches off ends every watch, a column that now frees
    /// trees queues those standing in it, and a new merge target reads the
    /// forge afresh.
    fn commit_structure(&mut self, next: Board) -> Response {
        if let Err(message) = self.check_merge_into(&next.merge_into) {
            return Response::Err { message };
        }
        if let Err(e) =
            store::save_columns_if_changed(&self.paths, &next, &mut self.columns_written)
        {
            return Response::Err { message: format!("the board could not be saved: {e}") };
        }
        let fx = structure::effects(&self.board, &next);
        let merge_moved = self.board.merge_into != next.merge_into;
        structure::adopt(&mut self.board, next);
        if fx.sends_held {
            self.hold_crown_sends();
        }
        if fx.watches_off && !self.crown_watched.is_empty() {
            for id in std::mem::take(&mut self.crown_watched) {
                self.hold_unwatched_sends(id);
            }
            self.feed.board("automation", "crown_watch_dropped", self.board.crown);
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
/// was shown (round 1, B6): `digest` is the preview's, and an import that
/// names none is refused, since it showed nothing to agree to.
fn source_read(read: Option<Box<SourceRead>>, digest: &str) -> Result<Source, String> {
    let src = (*read.ok_or_else(|| "the other board was not read".to_string())?)?;
    if digest.is_empty() || src.digest != digest {
        return Err(structure::changed(&src.name));
    }
    Ok(src)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the connection thread would attach for `src`: its digest as the
    /// preview's, and the read.
    fn read(d: &Daemon, src: &std::path::Path) -> (String, Option<Box<SourceRead>>) {
        let r = crate::store::read_source(&src.to_string_lossy(), &d.paths.repo_root);
        let digest = r.as_ref().map(|s| s.digest.clone()).unwrap_or_default();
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
    /// not freeing trees, an autonomous crown's ask sending and its ticket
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
        d.board.crown_mode = CrownMode::Autonomous;
        d.board.crown_watches = true;
        d.queued[0].sends = true;
        d.crown_watched.insert(id);
        (d, id, rx)
    }

    /// The source: the same four columns, DONE freeing trees, a supervised
    /// crown that watches nothing.
    fn supervised() -> Board {
        let mut b = Board::with_default_columns();
        b.column_mut("DONE").unwrap().settings.free_worktree = true;
        b.crown_mode = CrownMode::Supervised;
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
        let src = source(dir.path(), &supervised());
        let (digest, got) = read(&d, &src);
        let r = d.import_board(Parts::default(), &digest, got);
        assert!(matches!(r, Response::Ok), "{r:?}");
        assert_eq!(d.board.crown_mode, CrownMode::Supervised);
        assert!(!d.queued[0].sends, "a supervised crown's asks wait for the person");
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
        let src = source(dir.path(), &supervised());
        let board_dir = d.paths.board_dir.join("board");
        let before = d.board.columns.clone();
        std::fs::set_permissions(&board_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let (digest, got) = read(&d, &src);
        let r = d.import_board(Parts::default(), &digest, got);
        std::fs::set_permissions(&board_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(r, Response::Err { .. }), "{r:?}");
        assert_eq!(d.board.columns, before);
        assert_eq!(d.board.crown_mode, CrownMode::Autonomous);
        assert!(d.queued[0].sends, "nothing revoked for a change that did not happen");
    }

    /// B6 (round 1): a source changed between the preview and the press is
    /// refused, and the board keeps what it had; one that only filed a
    /// ticket over there (its counter moved) is no change here.
    #[test]
    fn a_source_changed_since_it_was_shown_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (mut d, _id, _rx) = bed(dir.path());
        let mut b = supervised();
        let src = source(dir.path(), &b);
        let (shown, _) = read(&d, &src);
        b.next_key = 900;
        source(dir.path(), &b);
        let (now, _) = read(&d, &src);
        assert_eq!(shown, now, "a ticket filed over there changes nothing here");
        b.crown_mode = CrownMode::Autonomous;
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
        let r = d.apply_setup(
            mesimon_core::board::Template::Kanban,
            "PR",
            MergeInto::Main,
            WorkspaceStrategy::Worktree,
            mesimon_core::board::AgentTools::Full,
            Some((like, None)),
        );
        assert!(matches!(r, Response::Ok), "{r:?}");
        assert!(!d.board.setup_pending);
    }
}
