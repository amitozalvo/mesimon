//! Setup (T-816): the first time a board opens, one question in a
//! person's words, how they work, with the practice board under it showing
//! what the answer does. Everything else takes its recommended setting
//! (T-1123): on your own you merge with `m` (auto merge starts off,
//! T-1126), an agent brings a behind pull request up to date, the pull
//! request board runs to merged, and every ticket gets its own worktree.
//!
//! The practice board is the tour's (`tour::toy`): the real board drawn on
//! a toy daemon that keeps its world in memory. Each page lays it out from
//! the answers already given and the one under the cursor, and holds still
//! (T-850): a card or two where the answer puts them, their agents at work
//! and saying what an agent would say there, and nothing moving, since a
//! person who has never seen mesimon cannot follow a board in motion.
//! Nothing on it leaves the toy; the answers reach the daemon once, as
//! `Command::ApplySetup`, when the last page is left.
//!
//! "Like another board" (T-1532) is the fourth answer: the boards open in
//! mesimon right now, found by the same walk as Settings › Crown › Reaches
//! boards and read off their own `columns.toml` on a thread, then three
//! switches for what comes along. The preview lays the chosen board's
//! columns and tags; the daemon reads the file again when it applies.
//!
//! A folder with no git repository, or one with no commit yet, can cut no
//! worktree (T-2134): there Setup answers the shared checkout, says so in
//! one line on every page (`Setup::notice`), and offers no pull requests
//! where there is no repository. It never runs `git init` and never commits.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::Result;
use mesimon_core::board::{
    Board, MergeInto, SessionKind, SessionRecord, SessionState, StopReason, Template,
    WorkspaceStrategy,
};
use mesimon_core::command::PrItem;
use mesimon_core::forge::Forge;
use mesimon_core::structure::{Like, Parts};
use mesimon_daemon::worktree::Folder;
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use unicode_width::UnicodeWidthStr;

use crate::app::App;
use crate::theme::Theme;
use crate::tour::toy::{Shared, Toy, World};

/// One page's question.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Ask {
    /// On your own, with pull requests, not sure (on your own), or like
    /// another board.
    Work,
    /// Which open board this one is like (T-1532).
    From,
    /// What comes from it: columns, tags, settings.
    Parts,
}

pub(crate) use crate::boards::Source;

/// The open boards as their lists show them: each name padded to the
/// longest, and what its file holds with where it is.
pub(crate) fn source_rows(list: &[Source]) -> Vec<(String, String)> {
    let names: Vec<String> =
        list.iter().map(|b| mesimon_core::text::scrub_cells(&b.name, false)).collect();
    let w = names.iter().map(|n| n.width()).max().unwrap_or(0);
    list.iter()
        .zip(names)
        .map(|(b, name)| {
            let pad = " ".repeat(w - name.width());
            let what = format!(
                "{} ∙ {}",
                mesimon_core::structure::summary(&b.board),
                crate::app::tilde_home(&b.path)
            );
            (format!("{name}{pad}"), what)
        })
        .collect()
}

/// The parts switched on, by name, in their order.
pub(crate) fn parts_on(p: Parts) -> Vec<&'static str> {
    [(p.columns, "columns"), (p.tags, "tags"), (p.settings, "settings")]
        .into_iter()
        .filter_map(|(on, word)| on.then_some(word))
        .collect()
}

/// Where "Like another board" sits on the first page.
const LIKE: usize = 3;

/// How often the first page looks again while no other board is open.
const RESCAN: Duration = Duration::from_secs(2);

/// One answer on a page: the word the code reads, and the words it shows.
pub(crate) struct Opt {
    pub key: &'static str,
    pub label: String,
    pub detail: String,
    /// Drawn quiet, and Enter on it stays on the page.
    pub off: bool,
}

/// What the folder is, learned as Setup opens.
#[derive(Debug, Clone, Default)]
pub(crate) struct Facts {
    /// The forge `origin` is on; `None` until the probe answers, or where
    /// there is no such remote.
    pub forge: Option<Forge>,
    /// Whether a worktree can be cut here (round 2, T-2134): `None` until
    /// the probe answers, or where Setup did not look (a test), read as yes.
    pub folder: Option<Folder>,
}

impl Facts {
    fn forge(&self) -> Forge {
        self.forge.unwrap_or(Forge::GitHub)
    }

    /// Agents work in the folder itself: no worktree can be cut from it.
    fn shared(&self) -> bool {
        matches!(self.folder, Some(Folder::NoRepo | Folder::NoCommits))
    }

    fn no_repo(&self) -> bool {
        self.folder == Some(Folder::NoRepo)
    }
}

/// One fact the probe's thread learned, sent as it is known: the folder's
/// is a few git reads, the forge's may wait on its CLI.
enum Learned {
    Folder(Folder),
    Forge(Option<Forge>),
}

/// What Setup asks the daemon for, and what the TUI does itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Outcome {
    pub template: Template,
    pub noun: &'static str,
    pub merge_into: MergeInto,
    /// Where a ticket works: a worktree of its own (T-1123), or the folder
    /// itself where none can be cut (T-2134).
    pub workspace: WorkspaceStrategy,
    /// Open the guided tour after.
    pub tour: bool,
    /// Like another board: its folder and what comes along.
    pub like: Option<Like>,
    /// The answer was like another board, whether or not its board is
    /// still there to be `like` (round 2, B1).
    pub liked: bool,
}

pub(crate) struct Setup {
    /// The page: an index into `asks()`, or its length for the last page.
    pub at: usize,
    /// The answer under the cursor on this page.
    pub cursor: usize,
    chosen: HashMap<Ask, &'static str>,
    skipped: HashSet<Ask>,
    pub facts: Facts,
    probe: Option<mpsc::Receiver<Learned>>,
    /// The open boards, once the walk answered; `None` while it looks.
    pub(crate) sources: Option<Vec<Source>>,
    sources_rx: Option<mpsc::Receiver<Vec<Source>>>,
    scanner: Option<crate::boards::Scanner>,
    repo: PathBuf,
    scanned: Option<Instant>,
    /// The board chosen on the second page, by its place in `sources`.
    from: usize,
    /// The board confirmed there, as it was shown (round 3, B1): what the
    /// pages after it and Done take, whatever a later look finds.
    confirmed: Option<Source>,
    pub(crate) parts: Parts,
    /// Why the daemon refused this Setup like another board, said on the
    /// board list Setup went back to, until the next answer.
    refusal: Option<String>,
    pub sandbox: Box<App>,
    world: Shared,
    theme: Theme,
    prefs: crate::prefs::Prefs,
    /// Where the practice board is drawn before it is laid on the page.
    pub(crate) canvas: RefCell<Option<Terminal<TestBackend>>>,
}

const LOGIN: &str = "Fix the login redirect";

impl Setup {
    /// Setup over the board at `repo`; `probe` asks the forge off this
    /// thread (false in tests, which never run a CLI).
    pub fn new(
        theme: &Theme,
        prefs: crate::prefs::Prefs,
        repo: PathBuf,
        probe: bool,
        scanner: Option<crate::boards::Scanner>,
    ) -> Result<Self> {
        let world = Rc::new(RefCell::new(World::new()));
        let sandbox = Box::new(App::practice(
            Box::new(Toy(world.clone())),
            theme.variant(theme.flavor),
            &prefs,
        )?);
        // What the folder is, then its forge, off this thread: the census
        // reads the folder (round 3, B3).
        let probe = probe.then(|| {
            let (tx, rx) = mpsc::channel();
            let repo = repo.clone();
            std::thread::spawn(move || {
                let _ = tx.send(Learned::Folder(mesimon_daemon::worktree::folder(&repo)));
                let _ = tx.send(Learned::Forge(mesimon_daemon::forge::setup_probe(&repo)));
            });
            rx
        });
        let mut s = Self {
            at: 0,
            cursor: 0,
            chosen: HashMap::new(),
            skipped: HashSet::new(),
            facts: Facts::default(),
            probe,
            sources: scanner.is_none().then(Vec::new),
            sources_rx: None,
            scanner,
            repo,
            scanned: None,
            from: 0,
            confirmed: None,
            parts: Parts::default(),
            refusal: None,
            sandbox,
            world,
            theme: theme.variant(theme.flavor),
            prefs,
            canvas: RefCell::new(None),
        };
        s.scan();
        s.stage()?;
        Ok(s)
    }

    /// Look for the open boards again, off this thread: the walk, then
    /// each board's own file. A board whose file this build cannot read is
    /// left out.
    fn scan(&mut self) {
        let Some(walk) = self.scanner else { return };
        if self.sources_rx.is_some() {
            return;
        }
        self.sources_rx = Some(crate::boards::sources(walk, self.repo.clone()));
    }

    /// The pages, in order: how you work, which board and what comes from
    /// it where the answer is another board's, then the last page.
    pub fn asks(&self) -> Vec<Ask> {
        if self.like() {
            vec![Ask::Work, Ask::From, Ask::Parts]
        } else {
            vec![Ask::Work]
        }
    }

    /// The first page's answer is another board: under the cursor while it
    /// is on screen, the one given after.
    fn like(&self) -> bool {
        // Read off the cursor and the answers, not `pick`: the pages depend
        // on this, and `pick` on the pages.
        if self.at == 0 {
            self.cursor == LIKE && self.sources.as_ref().is_some_and(|l| !l.is_empty())
        } else {
            self.chosen.get(&Ask::Work).copied() == Some("like")
        }
    }

    /// The board chosen, or under the cursor on its page.
    fn source(&self) -> Option<&Source> {
        match self.ask() {
            Some(Ask::From) => self.sources.as_ref()?.get(self.cursor),
            // The first page previews the first open board until one is
            // confirmed.
            Some(Ask::Work) => {
                self.confirmed.as_ref().or_else(|| self.sources.as_ref().and_then(|l| l.first()))
            }
            // The board confirmed, as shown, or none: never another in its
            // place (round 2 and 3, B1).
            _ => self.confirmed.as_ref(),
        }
    }

    /// Like another board with something switched on, and no board to take
    /// it from: Enter goes nowhere until one is chosen (round 2, B1).
    pub fn blocked(&self) -> bool {
        match self.ask() {
            Some(Ask::From | Ask::Parts) => self.source().is_none(),
            None => self.like() && self.parts.any() && self.source().is_none(),
            Some(Ask::Work) => false,
        }
    }

    /// The page's question, `None` on the last page.
    pub fn ask(&self) -> Option<Ask> {
        self.asks().get(self.at).copied()
    }

    pub fn ready(&self) -> bool {
        self.at >= self.asks().len()
    }

    /// The forge's own words for a pull request and its site.
    fn words(&self) -> (&'static str, &'static str, &'static str) {
        match self.facts.forge() {
            Forge::GitHub => ("pull request", "PR", "GitHub"),
            Forge::GitLab => ("merge request", "MR", "GitLab"),
        }
    }

    /// The step's name in the row of steps.
    pub fn rail(&self, ask: Ask) -> String {
        match ask {
            Ask::Work => "How you work".into(),
            Ask::From => "Which board".into(),
            Ask::Parts => "What comes along".into(),
        }
    }

    pub fn question(&self) -> String {
        match self.ask() {
            None => "Your board is ready".into(),
            Some(Ask::Work) => "How do you usually work?".into(),
            Some(Ask::From) => "Which board should this one be like?".into(),
            Some(Ask::Parts) => {
                let name = self
                    .source()
                    .map_or("it".into(), |b| mesimon_core::text::scrub_cells(&b.name, false));
                format!("What comes from {name}?")
            }
        }
    }

    /// The line under the last page's question: what the board does
    /// without being asked.
    pub fn status(&self) -> Option<String> {
        match self.ask() {
            Some(Ask::From) => {
                return Some(self.refusal.clone().unwrap_or_else(|| {
                    "boards open in mesimon right now ∙ their tickets stay where they are".into()
                }))
            }
            Some(Ask::Parts) => return Some("no tickets ∙ the first one here is T-1".into()),
            Some(Ask::Work) => return None,
            None => {}
        }
        if let Some(why) = &self.refusal {
            return Some(why.clone());
        }
        if self.blocked() {
            return Some("the board chosen is no longer open ∙ h goes back to choose again".into());
        }
        // A worktree needs a commit to cut it from (round 2 polish, T-2134).
        let copies = !self.facts.shared();
        if let Some(src) = self.like().then(|| self.source()).flatten() {
            let p = self.parts;
            let name = mesimon_core::text::scrub_cells(&src.name, false);
            let what = match parts_on(p).as_slice() {
                [] => return Some(format!("nothing from {name} ∙ a plain board")),
                [one] => one.to_string(),
                [a, b] => format!("{a} and {b}"),
                [a, b, c, ..] => format!("{a}, {b} and {c}"),
            };
            // Its settings say where a ticket works: a board that shares its
            // checkout gives no ticket a copy of its own (round 1).
            let own =
                copies && (!p.settings || src.board.workspace == Some(WorkspaceStrategy::Worktree));
            let works =
                if own { "each ticket in its own copy" } else { "tickets share the checkout" };
            return Some(format!("{what} from {name} ∙ {works}"));
        }
        if !copies {
            // No branch of its own to merge or bring up to date: `notice`
            // says where the work happens.
            return self
                .team()
                .then(|| format!("work goes to {} for review first", self.words().2));
        }
        let fix = if self.team() {
            format!("agents keep their {}s up to date", self.words().1)
        } else {
            "you merge finished work into main with m".to_string()
        };
        Some(format!("{fix} ∙ each ticket in its own copy"))
    }

    /// Why agents share this folder and what that leaves out (T-2134), on
    /// every page; nothing where a ticket gets a worktree of its own. Each
    /// row fits the narrowest page drawn at 80 columns.
    pub fn notice(&self) -> &'static [&'static str] {
        match self.facts.folder {
            Some(Folder::NoRepo) => {
                &["no git here ∙ agents share this folder: no worktrees, diffs or merging"]
            }
            Some(Folder::NoCommits) => &[
                "no commits yet ∙ agents share this folder: no worktrees, diffs or merging",
                "after a first commit, each column's Workspace setting turns worktrees on",
            ],
            Some(Folder::Worktrees) | None => &[],
        }
    }

    pub fn options(&self) -> Vec<Opt> {
        let (noun, _, site) = self.words();
        let o = |key, label: &str, detail: &str| Opt {
            key,
            label: label.to_string(),
            detail: detail.to_string(),
            off: false,
        };
        match self.ask() {
            None => {
                vec![o("board", "Open the board", ""), o("tour", "Take the guided tour first", "")]
            }
            Some(Ask::Work) => vec![
                match self.facts.shared() {
                    true => o("alone", "On my own", "agents work right in this folder"),
                    false => o("alone", "On my own", "you merge finished work into main with m"),
                },
                match self.facts.no_repo() {
                    // Nothing here to push for review (T-2134).
                    true => Opt {
                        off: true,
                        ..o("team", &format!("With {noun}s"), "needs a git repository")
                    },
                    false => o(
                        "team",
                        &format!("With {noun}s"),
                        &format!("work goes to {site} for review first"),
                    ),
                },
                match self.facts.shared() {
                    true => o("unsure", "I'm not sure", "start simple: the same as on my own"),
                    false => o(
                        "unsure",
                        "I'm not sure",
                        "start simple: into main with m, no pull requests",
                    ),
                },
                match &self.sources {
                    None => Opt {
                        off: true,
                        ..o("like", "Like another board", "looking for open boards…")
                    },
                    Some(list) if list.is_empty() => Opt {
                        off: true,
                        ..o(
                            "like",
                            "Like another board",
                            "no other board is open: open it in mesimon, then come back",
                        )
                    },
                    Some(_) => o(
                        "like",
                        "Like another board",
                        "copy an open board's columns, tags and settings",
                    ),
                },
            ],
            Some(Ask::From) => {
                let list = self.sources.as_deref().unwrap_or_default();
                source_rows(list).iter().map(|(name, what)| o("board", name, what)).collect()
            }
            Some(Ask::Parts) => {
                let Some(src) = self.source() else { return Vec::new() };
                let b = &src.board;
                let dot = |on: bool| if on { "●" } else { "○" };
                let groups = {
                    let mut g: Vec<u8> = b.tags.iter().map(|t| t.group).collect();
                    g.sort_unstable();
                    g.dedup();
                    g.len()
                };
                let in_groups = match groups {
                    0 | 1 => String::new(),
                    n => format!(", in {n} groups"),
                };
                vec![
                    o(
                        "columns",
                        &format!("{} Columns       ", dot(self.parts.columns)),
                        &format!("{}, and what each one does", b.columns.len()),
                    ),
                    o(
                        "tags",
                        &format!("{} Tags          ", dot(self.parts.tags)),
                        &format!("{}{in_groups}", b.tags.len()),
                    ),
                    o(
                        "settings",
                        &format!("{} Board settings", dot(self.parts.settings)),
                        &crate::boards::settings_words(b, true),
                    ),
                ]
            }
        }
    }

    /// The daemon refused this Setup like another board (round 1): back to
    /// the board list, saying why, with the open boards looked for again,
    /// since the one chosen may have changed or closed.
    pub fn refused(&mut self, message: String) {
        self.refusal = Some(message);
        // The list it was chosen from is stale: none is offered until the
        // next look answers, and then one must be chosen again (round 3).
        self.sources = None;
        self.confirmed = None;
        let _ = self.go(1);
        self.scanned = None;
        self.scan();
    }

    /// The daemon refused the plain Setup (round 2, B1): it stays on its
    /// last page, saying why, and nothing is applied.
    pub fn failed(&mut self, message: String) {
        self.refusal = Some(message);
    }

    /// Space on the switches page: the switch under the cursor.
    pub fn switch(&mut self) -> Result<()> {
        if self.ask() != Some(Ask::Parts) {
            return Ok(());
        }
        match self.cursor {
            0 => self.parts.columns = !self.parts.columns,
            1 => self.parts.tags = !self.parts.tags,
            _ => self.parts.settings = !self.parts.settings,
        }
        self.stage()
    }

    /// The switches page is on screen: Space has something to do.
    pub fn switching(&self) -> bool {
        self.ask() == Some(Ask::Parts)
    }

    /// Was this page left on its default?
    pub fn skipped(&self, ask: Ask) -> bool {
        self.skipped.contains(&ask)
    }

    /// Was this page answered, either way?
    pub fn answered(&self, ask: Ask) -> bool {
        self.chosen.contains_key(&ask) || self.skipped.contains(&ask)
    }

    /// The answer a page holds: the cursor's on this page, the chosen one
    /// on a page passed, the first (the default) on any other.
    fn pick(&self, ask: Ask) -> &'static str {
        if self.ask() == Some(ask) {
            if let Some(o) = self.options().get(self.cursor) {
                return o.key;
            }
        }
        if let Some(k) = self.chosen.get(&ask) {
            return k;
        }
        match ask {
            Ask::Work => "alone",
            Ask::From => "board",
            Ask::Parts => "columns",
        }
    }

    /// The answer to the first page is pull requests: under the cursor
    /// while it is on screen, the one given after. Not sure is on your own,
    /// and so is any answer where there is no repository, one given before
    /// the probe answered included.
    fn team(&self) -> bool {
        self.pick(Ask::Work) == "team" && !self.facts.no_repo()
    }

    /// The board's columns: a plain board on your own, the pull request
    /// board (to merged) otherwise.
    fn template(&self) -> Template {
        if self.team() {
            Template::PullRequests
        } else {
            Template::Kanban
        }
    }

    /// The answers, as the daemon and the TUI take them.
    pub fn outcome(&self) -> Outcome {
        let like = self.like().then(|| self.source()).flatten();
        let merge_into = match like {
            Some(src) if self.parts.settings && !self.facts.no_repo() => {
                src.board.merge_into.clone()
            }
            _ if self.team() => MergeInto::PullRequests,
            _ => MergeInto::Main,
        };
        Outcome {
            template: self.template(),
            noun: self.words().1,
            merge_into,
            workspace: if self.facts.shared() {
                WorkspaceStrategy::SharedCheckout
            } else {
                WorkspaceStrategy::Worktree
            },
            tour: self.ready() && self.cursor == 1,
            like: like.map(|src| Like {
                folder: src.path.clone(),
                parts: self.parts,
                digest: mesimon_core::structure::digest(&src.board, self.parts),
            }),
            liked: self.like(),
        }
    }

    // ---- the keys -----------------------------------------------------

    pub fn cursor_step(&mut self, down: bool) -> Result<()> {
        let n = self.options().len();
        if n < 2 {
            return Ok(());
        }
        self.cursor = if down { (self.cursor + 1) % n } else { (self.cursor + n - 1) % n };
        self.stage()
    }

    /// Enter: this page's answer, then the next page.
    pub fn next(&mut self) -> Result<()> {
        if let Some(ask) = self.ask() {
            if self.options().get(self.cursor).is_some_and(|o| o.off) {
                return Ok(());
            }
            // No board under the cursor, or none chosen: nowhere to go.
            if matches!(ask, Ask::From | Ask::Parts) && self.source().is_none() {
                return Ok(());
            }
            if ask == Ask::From {
                self.from = self.cursor;
                self.confirmed = self.source().cloned();
            }
            self.refusal = None;
            let key = self.pick(ask);
            self.chosen.insert(ask, key);
            self.skipped.remove(&ask);
            self.go(self.at + 1)?;
        }
        Ok(())
    }

    /// `s`: this page on its default, then the next page.
    pub fn skip(&mut self) -> Result<()> {
        if let Some(ask) = self.ask() {
            if ask == Ask::Work {
                // The default is on your own, whatever was under the cursor.
                self.cursor = 0;
            }
            self.chosen.remove(&ask);
            self.skipped.insert(ask);
            self.go(self.at + 1)?;
        }
        Ok(())
    }

    /// `h`: the page before, its answer under the cursor.
    pub fn back(&mut self) -> Result<()> {
        if self.at > 0 {
            self.go(self.at - 1)?;
        }
        Ok(())
    }

    /// A page by its place in the row of steps, its answer under the
    /// cursor.
    pub fn go(&mut self, at: usize) -> Result<()> {
        self.at = at.min(self.asks().len());
        self.cursor = 0;
        match self.ask() {
            Some(Ask::From) => self.cursor = self.from,
            Some(Ask::Parts) => {}
            Some(a) => {
                if let Some(k) = self.chosen.get(&a).copied() {
                    self.cursor = self.options().iter().position(|o| o.key == k).unwrap_or(0);
                }
            }
            None => {}
        }
        self.stage()
    }

    // ---- the clock ----------------------------------------------------

    /// The practice board's own clock, and the probe's answer when it
    /// lands.
    pub fn tick(&mut self) -> Result<bool> {
        let mut dirty = self.sandbox.pump()?;
        let learned: Vec<Learned> = self.probe.iter().flat_map(|rx| rx.try_iter()).collect();
        if !learned.is_empty() {
            for fact in learned {
                match fact {
                    Learned::Folder(folder) => self.facts.folder = Some(folder),
                    Learned::Forge(forge) => {
                        self.facts.forge = forge;
                        self.probe = None;
                    }
                }
            }
            self.stage()?;
            dirty = true;
        }
        if let Some(rx) = &self.sources_rx {
            let found = match rx.try_recv() {
                Ok(found) => Some(found),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(Vec::new()),
            };
            if let Some(found) = found {
                self.sources_rx = None;
                self.scanned = Some(Instant::now());
                // The list a person is choosing from holds still, unless the
                // daemon just refused it as it stood.
                if self.refusal.is_some() || !matches!(self.ask(), Some(Ask::From | Ask::Parts)) {
                    let n = found.len();
                    self.sources = Some(found);
                    self.from = self.from.min(n.saturating_sub(1));
                    if self.ask() == Some(Ask::From) {
                        self.cursor = self.from;
                    }
                    self.stage()?;
                    dirty = true;
                }
            }
        }
        // No other board open yet: look again while the first page waits,
        // so one opened meanwhile appears.
        let none = self.sources.as_ref().is_some_and(Vec::is_empty);
        if none && self.at == 0 && self.scanned.is_some_and(|t| t.elapsed() >= RESCAN) {
            self.scanned = None;
            self.scan();
        }
        Ok(dirty)
    }

    /// Something on the page wants frames sooner than the spinner's.
    pub fn animating(&self) -> bool {
        self.sandbox.animating()
    }

    /// The page's board: a fresh world laid out from the answers, a fresh
    /// board over it.
    fn stage(&mut self) -> Result<()> {
        let mut world = World::new();
        self.lay(&mut world);
        world.changed = false;
        *self.world.borrow_mut() = world;
        *self.sandbox = App::practice(
            Box::new(Toy(self.world.clone())),
            self.theme.variant(self.theme.flavor),
            &self.prefs,
        )?;
        self.sandbox.rich_keys = true;
        self.sandbox.peek_all = true;
        for (path, text) in &self.world.borrow().peeks {
            self.sandbox.peek_cache.stage(path, text);
        }
        Ok(())
    }

    // ---- the pages' boards --------------------------------------------

    /// What the page shows: the board its answers make, and on it the
    /// card or two the question is about, where the answer under the
    /// cursor puts them, their agents saying what they would say there.
    fn lay(&self, w: &mut World) {
        let (_, short, site) = self.words();
        let f = self.facts.forge();
        // Where no worktree can be cut the cards wear no branch (T-2134).
        let shared = self.facts.shared();
        let fixing = if shared {
            "Fixing it right here in the folder."
        } else {
            "Fixing it in my own copy of the code."
        };
        let _ = w.board.apply_template(self.template(), short);
        w.board.merge_into = if self.team() { MergeInto::PullRequests } else { MergeInto::Main };
        if let Some(src) = self.like().then(|| self.source()).flatten() {
            // Every page of this answer shows the board it would make: the
            // switches page only what is switched on.
            let all = Parts::default();
            let parts =
                if self.at == 0 || self.ask() == Some(Ask::From) { all } else { self.parts };
            let how = mesimon_core::structure::Lay::Fresh;
            let _ = mesimon_core::structure::lay(&mut w.board, &src.board, parts, how);
            if parts.settings && !self.facts.no_repo() {
                w.board.merge_into = src.board.merge_into.clone();
            }
            if self.ready() {
                // The board as it opens: no ticket yet.
                return;
            }
            let at = working_column(&w.board);
            let a = w.ticket(&at, LOGIN);
            if !shared {
                w.worktree(a, 1);
            }
            agent(w, a, SessionState::Running, fixing);
            return;
        }
        match self.ask() {
            Some(Ask::Work) if self.team() => {
                let a = w.ticket(&nth(w, 2), LOGIN);
                if !shared {
                    w.worktree(a, 2);
                }
                w.prs.push(pr_of(f, a, 412, "open", "running"));
                agent(w, a, idle(), &format!("Opened {short} #412 on {site} for review."));
            }
            Some(Ask::Work) => {
                let a = w.ticket(&nth(w, 1), LOGIN);
                if !shared {
                    w.worktree(a, 1);
                }
                agent(w, a, SessionState::Running, fixing);
            }
            Some(Ask::From | Ask::Parts) => {}
            None => {
                w.ticket(&nth(w, 0), LOGIN);
            }
        }
    }
}

/// Where a card goes when its agent starts: the column the first `on
/// working` rule names, else the second column, as the plain board's.
fn working_column(b: &Board) -> String {
    b.sorted_columns()
        .iter()
        .find_map(|c| c.settings.on_working.clone())
        .filter(|n| b.column(n).is_some())
        .unwrap_or_else(|| {
            let cols = b.sorted_columns();
            cols.get(1.min(cols.len().saturating_sub(1)))
                .map(|c| c.name.clone())
                .unwrap_or_default()
        })
}

/// An agent on `ticket` in `state`, saying `words`. Placed by hand: the
/// toy's `session` runs the column's automove, and a page's cards stay
/// where it laid them.
fn agent(w: &mut World, ticket: ulid::Ulid, state: SessionState, words: &str) {
    w.board.sessions.push(SessionRecord::new(
        uuid::Uuid::from_u128(ticket.0),
        SessionKind::Claude,
        ticket,
        vec!["claude".into()],
        "/practice".into(),
        state,
    ));
    w.says(ticket, words);
}

/// A PR on `forge`, numbered as the forge numbers it.
fn pr_of(forge: Forge, ticket: ulid::Ulid, number: u64, state: &str, pipeline: &str) -> PrItem {
    let (word, url) = match forge {
        Forge::GitHub => ("github", format!("https://github.com/acme/web/pull/{number}")),
        Forge::GitLab => {
            ("gitlab", format!("https://gitlab.com/acme/web/-/merge_requests/{number}"))
        }
    };
    PrItem {
        ticket,
        forge: word.into(),
        repo: "acme/web".into(),
        number,
        url,
        state: state.into(),
        pipeline: pipeline.into(),
        review: "approved".into(),
        ..Default::default()
    }
}

fn idle() -> SessionState {
    SessionState::Idle { stop_reason: StopReason::EndTurn }
}

/// The board's `i`-th column's name, clamped.
fn nth(w: &World, i: usize) -> String {
    let cols = w.board.sorted_columns();
    cols.get(i.min(cols.len().saturating_sub(1))).map(|c| c.name.clone()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Flavor, Profile};

    fn setup() -> Setup {
        Setup::new(
            &Theme::new(Flavor::Graphite, Profile::TrueColor)
                .with_underline_colors(true)
                .with_block_gaps(false),
            Default::default(),
            "/practice".into(),
            false,
            None,
        )
        .expect("setup")
    }

    /// Every page, every answer under the cursor, on any first answer and
    /// either forge: the board holds still, every agent on it says
    /// something, and nothing reaches past the practice board.
    #[test]
    fn every_page_holds_still_and_speaks() {
        for forge in [Forge::GitHub, Forge::GitLab] {
            for work in [0, 1, 2, LIKE] {
                let mut s = setup_with_boards();
                s.facts.forge = Some(forge);
                s.cursor = work;
                s.next().expect("next");
                for at in 0..=s.asks().len() {
                    s.go(at).expect("go");
                    for cursor in 0..s.options().len() {
                        s.cursor = cursor;
                        s.stage().expect("stage");
                        let w = s.world.borrow();
                        let here = format!("{:?} {cursor}", s.ask());
                        assert!(w.refused.is_empty(), "{here}: {:?}", w.refused);
                        assert!(
                            w.board.tickets.iter().all(|t| t.previous_column.is_none()),
                            "{here}: a card arrived from somewhere"
                        );
                        for r in &w.board.sessions {
                            let said = r.transcript_path.as_ref().and_then(|p| w.peeks.get(p));
                            assert!(said.is_some(), "{here}: an agent with nothing to say");
                        }
                    }
                }
            }
        }
    }

    /// Setup with two boards open on the machine (T-1532).
    fn setup_with_boards() -> Setup {
        let mut s = setup();
        s.sources = Some(crate::boards::sample_sources());
        s.stage().expect("stage");
        s
    }

    /// Like another board walks three pages: which board, what comes along,
    /// ready; the outcome names the board's folder and the switches, and its
    /// settings decide where branches land.
    #[test]
    fn like_another_board_becomes_the_outcome() {
        let mut s = setup_with_boards();
        s.cursor = LIKE;
        assert_eq!(s.asks(), [Ask::Work, Ask::From, Ask::Parts], "the rail grows under the cursor");
        s.next().expect("like");
        assert_eq!(s.ask(), Some(Ask::From));
        let rows: Vec<String> = s.options().iter().map(|o| o.label.clone()).collect();
        assert_eq!(rows, ["billing-api", "mesimon    "], "names padded to one column");
        assert!(s.options()[1].detail.starts_with("7 columns ∙ 12 tags ∙ /work/mesimon"));
        s.cursor_step(true).expect("mesimon");
        s.next().expect("from");
        assert_eq!(s.question(), "What comes from mesimon?");
        assert!(s.options()[1].label.starts_with('●'));
        s.cursor_step(true).expect("tags");
        s.switch().expect("tags off");
        assert!(s.options()[1].label.starts_with('○'));
        s.next().expect("parts");
        assert!(s.ready());
        assert_eq!(
            s.status().as_deref(),
            Some("columns and settings from mesimon ∙ each ticket in its own copy")
        );
        let o = s.outcome();
        assert_eq!(o.merge_into, MergeInto::Main);
        let shown = mesimon_core::structure::digest(
            &crate::boards::sample_sources()[1].board,
            Parts { columns: true, tags: false, settings: true },
        );
        assert_eq!(
            o.like,
            Some(Like {
                folder: "/work/mesimon".into(),
                parts: Parts { columns: true, tags: false, settings: true },
                digest: shown,
            })
        );
        // Back to the board list keeps the board chosen.
        s.back().expect("parts");
        s.back().expect("from");
        assert_eq!((s.ask(), s.cursor), (Some(Ask::From), 1));
        // A pull request board's settings land branches through PRs.
        s.cursor_step(false).expect("billing");
        s.next().expect("from");
        s.next().expect("parts");
        let o = s.outcome();
        assert_eq!(o.merge_into, MergeInto::PullRequests);
        assert_eq!(o.like.map(|l| l.folder), Some("/work/billing-api".into()));
    }

    /// The ready page says where a ticket works as the source's settings
    /// put it: a board that shares its checkout gives no ticket a copy of
    /// its own (round 1 polish); with its settings off, Setup's worktree.
    #[test]
    fn the_ready_page_says_where_a_ticket_works() {
        let mut s = setup_with_boards();
        if let Some(list) = s.sources.as_mut() {
            list[1].board.workspace = Some(mesimon_core::board::WorkspaceStrategy::SharedCheckout);
        }
        s.cursor = LIKE;
        s.next().expect("like");
        s.cursor = 1;
        s.next().expect("mesimon");
        s.next().expect("parts");
        assert!(
            s.status().is_some_and(|l| l.ends_with("tickets share the checkout")),
            "{:?}",
            s.status()
        );
        s.back().expect("parts");
        s.cursor = 2;
        s.switch().expect("settings off");
        s.next().expect("parts");
        assert!(
            s.status().is_some_and(|l| l.ends_with("each ticket in its own copy")),
            "{:?}",
            s.status()
        );
    }

    /// Where no worktree can be cut (round 2 polish, T-2134) Setup answers
    /// the shared checkout on either road, says why on every page in rows
    /// that fit 80 columns, and never says a branch is merged.
    #[test]
    fn a_folder_without_worktrees_shares_the_checkout_and_says_why() {
        for (folder, why) in
            [(Folder::NoRepo, "no git here"), (Folder::NoCommits, "no commits yet")]
        {
            let mut s = setup();
            s.facts.folder = Some(folder);
            for page in 0..2 {
                assert!(s.notice()[0].starts_with(why), "page {page}: {:?}", s.notice());
                assert!(s.notice().iter().all(|l| l.width() <= 74), "{:?}", s.notice());
                let said = s.options().iter().map(|o| o.detail.clone()).collect::<String>();
                assert!(!said.contains("into main"), "page {page}: {said}");
                assert_eq!(s.status(), None, "page {page}: the notice says it");
                assert_eq!(s.outcome().workspace, WorkspaceStrategy::SharedCheckout);
                s.next().expect("on my own");
            }
            let mut s = setup_with_boards();
            s.facts.folder = Some(folder);
            s.cursor = LIKE;
            s.next().expect("like");
            s.next().expect("billing");
            s.next().expect("parts");
            assert!(
                s.status().is_some_and(|l| l.ends_with("tickets share the checkout")),
                "{:?}",
                s.status()
            );
            assert!(s.notice()[0].starts_with(why), "and why, though billing has worktrees");
            assert_eq!(s.outcome().workspace, WorkspaceStrategy::SharedCheckout);
        }
        // A folder that holds repositories, or a repository with commits.
        let mut s = setup();
        s.facts.folder = Some(Folder::Worktrees);
        assert!(s.notice().is_empty());
        assert_eq!(s.outcome().workspace, WorkspaceStrategy::Worktree);
    }

    /// No repository, no pull requests (T-2134): the answer is quiet, one
    /// given before the probe answered counts as on your own, and a copied
    /// pull request board merges nowhere either. A repository with no
    /// commits keeps the answer: its forge may already be there.
    #[test]
    fn a_folder_with_no_repository_offers_no_pull_requests() {
        let mut s = setup();
        s.cursor = 1;
        s.next().expect("with pull requests, before the probe");
        assert_eq!(s.outcome().merge_into, MergeInto::PullRequests);
        let (tx, rx) = mpsc::channel();
        s.probe = Some(rx);
        tx.send(Learned::Folder(Folder::NoRepo)).unwrap();
        assert!(s.tick().expect("tick"), "the folder is told before the forge answers");
        let o = s.outcome();
        assert_eq!((o.template, o.merge_into), (Template::Kanban, MergeInto::Main));
        s.go(0).expect("back");
        s.cursor = 1;
        assert!(s.options()[1].off, "nothing to push for review");
        s.next().expect("enter");
        assert_eq!(s.at, 0, "Enter on a quiet answer stays");
        s.facts.folder = Some(Folder::NoCommits);
        assert!(!s.options()[1].off);
        assert_eq!(s.outcome().merge_into, MergeInto::PullRequests);

        let mut s = setup_with_boards();
        s.facts.folder = Some(Folder::NoRepo);
        s.cursor = LIKE;
        s.next().expect("like");
        s.next().expect("billing, a pull request board");
        s.next().expect("parts");
        assert_eq!(s.outcome().merge_into, MergeInto::Main);
    }

    /// The probe reads the folder it was given and makes nothing in it.
    #[test]
    fn the_probe_knows_a_fresh_folder() {
        let dir = std::env::temp_dir().join(format!("msmn-setup-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let mut s = Setup::new(&theme, Default::default(), dir.clone(), true, None).expect("setup");
        let deadline = Instant::now() + Duration::from_secs(20);
        while s.facts.folder.is_none() {
            assert!(Instant::now() < deadline, "the probe never answered");
            s.tick().expect("tick");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(s.facts.folder, Some(Folder::NoRepo));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "no git init, nothing written");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Round 3, B1: the board confirmed is the one Done takes, by path and
    /// as shown, whatever a late look lays in the list; after a refusal the
    /// stale list is gone and a board must be chosen again.
    #[test]
    fn a_late_look_never_swaps_the_board_confirmed() {
        let mut s = setup_with_boards();
        s.cursor = LIKE;
        s.next().expect("like");
        s.cursor = 1;
        s.next().expect("mesimon");
        s.next().expect("parts");
        let (tx, rx) = mpsc::channel();
        s.sources_rx = Some(rx);
        let mut late = crate::boards::sample_sources();
        late.remove(1);
        late[0].board.crown_budget += 1;
        tx.send(late.clone()).unwrap();
        s.tick().expect("tick");
        assert_eq!(s.sources.as_ref().map(Vec::len), Some(1), "the look landed");
        let like = s.outcome().like.expect("still like mesimon");
        assert_eq!(like.folder, "/work/mesimon");
        let shown = &crate::boards::sample_sources()[1].board;
        assert_eq!(like.digest, mesimon_core::structure::digest(shown, s.parts));
        // Refused: the stale list goes, and the next look offers boards
        // that must be chosen again before anything is sent.
        s.refused("mesimon changed since it was shown ∙ look again".into());
        assert!(s.sources.is_none() && s.blocked());
        let (tx, rx) = mpsc::channel();
        s.sources_rx = Some(rx);
        tx.send(late).unwrap();
        s.tick().expect("tick");
        assert_eq!(s.ask(), Some(Ask::From));
        assert!(s.confirmed.is_none(), "nothing confirmed yet");
        s.next().expect("billing-api, chosen");
        s.next().expect("parts");
        assert_eq!(s.outcome().like.map(|l| l.folder).as_deref(), Some("/work/billing-api"));
    }

    /// A refusal from the daemon puts Setup back on the board list, saying
    /// why, until the next answer.
    #[test]
    fn a_refused_setup_goes_back_to_the_board_list() {
        let mut s = setup_with_boards();
        s.cursor = LIKE;
        s.next().expect("like");
        s.next().expect("billing");
        s.next().expect("parts");
        assert!(s.ready());
        s.refused("billing-api changed since it was shown ∙ look again".into());
        assert_eq!(s.ask(), Some(Ask::From));
        assert_eq!(
            s.status().as_deref(),
            Some("billing-api changed since it was shown ∙ look again")
        );
        // The next look answers; a board is chosen again.
        s.sources = Some(crate::boards::sample_sources());
        s.next().expect("billing again");
        assert_ne!(
            s.status().as_deref().unwrap_or_default(),
            "billing-api changed since it was shown ∙ look again"
        );
    }

    /// With no other board open the answer is there, quiet, and Enter on
    /// it stays on the page; skipping is still on your own.
    #[test]
    fn like_another_board_waits_for_an_open_board() {
        let mut s = setup();
        assert_eq!(s.sources.as_ref().map(Vec::len), Some(0));
        s.cursor = LIKE;
        let o = &s.options()[LIKE];
        assert!(o.off, "nothing to copy");
        assert!(o.detail.contains("no other board is open"), "{}", o.detail);
        assert_eq!(s.asks(), [Ask::Work]);
        s.next().expect("enter");
        assert_eq!(s.at, 0, "Enter on a quiet answer stays");
        s.skip().expect("skip");
        assert_eq!(s.outcome().like, None);
        assert_eq!(s.outcome().merge_into, MergeInto::Main);
    }

    /// Every switch shows on the preview: columns off is the plain board,
    /// the board's own columns otherwise, and the ready page lays no card.
    #[test]
    fn the_preview_is_the_board_it_would_make() {
        let mut s = setup_with_boards();
        s.cursor = LIKE;
        s.next().expect("like");
        s.cursor = 1;
        s.stage().expect("stage");
        let names = |s: &Setup| -> Vec<String> {
            s.world.borrow().board.sorted_columns().iter().map(|c| c.name.clone()).collect()
        };
        assert_eq!(names(&s).len(), 7);
        let w = s.world.borrow();
        let card = w.board.tickets.first().map(|t| t.column.clone());
        assert_eq!(card.as_deref(), Some("IN PROGRESS"), "where TODO's agents go");
        drop(w);
        s.next().expect("from");
        s.switch().expect("columns off");
        assert_eq!(names(&s), ["TODO", "IN PROGRESS", "REVIEW", "DONE"]);
        s.next().expect("parts");
        assert!(s.world.borrow().board.tickets.is_empty(), "the board as it opens");
        assert_eq!(s.world.borrow().board.tags.len(), 12);
    }

    /// How you work is the only question (T-1123): whatever the answer,
    /// the next page is the last, and nothing on it is a question.
    #[test]
    fn how_you_work_is_the_only_question() {
        for work in [0, 1, 2] {
            let mut s = setup();
            s.cursor = work;
            assert_eq!(s.asks(), [Ask::Work]);
            s.next().expect("next");
            assert!(s.ready(), "answer {work}");
        }
        let mut s = setup();
        s.facts.forge = Some(Forge::GitLab);
        assert_eq!(s.options()[1].label, "With merge requests");
    }

    /// What `s` applies: a plain board into main, worktrees, and auto merge
    /// off (`finish_setup`, T-1126).
    #[test]
    fn skipping_is_the_defaults() {
        let mut s = setup();
        s.skip().expect("skip");
        assert!(s.ready());
        assert!(s.skipped(Ask::Work));
        assert_eq!(
            s.outcome(),
            Outcome {
                template: Template::Kanban,
                noun: "PR",
                merge_into: MergeInto::Main,
                workspace: WorkspaceStrategy::Worktree,
                tour: false,
                like: None,
                liked: false,
            }
        );
    }

    /// Not sure is on your own: straight into main, no pull requests.
    #[test]
    fn not_sure_goes_straight_into_main() {
        let mut s = setup();
        s.cursor = 2;
        s.next().expect("unsure");
        assert!(s.ready());
        let o = s.outcome();
        assert_eq!((o.template, o.merge_into), (Template::Kanban, MergeInto::Main));
    }

    /// Pull requests get the recommended pull request board, to merged,
    /// and the last page says what the board does without being asked.
    #[test]
    fn the_answers_become_the_outcome() {
        let mut s = setup();
        s.facts.forge = Some(Forge::GitLab);
        s.cursor_step(true).expect("team");
        s.next().expect("work");
        assert!(s.ready());
        assert!(s.status().is_some_and(|l| l.contains("MRs up to date")), "{:?}", s.status());
        s.cursor_step(true).expect("tour");
        let o = s.outcome();
        assert_eq!(o.template, Template::PullRequests);
        assert_eq!(o.noun, "MR");
        assert_eq!(o.merge_into, MergeInto::PullRequests);
        assert!(o.tour);
        // Back keeps the answer.
        s.back().expect("back");
        assert_eq!(s.options()[s.cursor].key, "team");
        assert!(s.status().is_none(), "only the last page states it");
    }

    /// `MESIMON_SETUP_DUMP=<page>[,<cursor>[,team]] cargo test -p mesimon-tui
    /// dump_a_page -- --nocapture` prints the page's practice board.
    #[test]
    fn dump_a_page() {
        let Ok(arg) = std::env::var("MESIMON_SETUP_DUMP") else { return };
        let parts: Vec<&str> = arg.split(',').collect();
        let at: usize = parts[0].parse().expect("a page number");
        let cursor: usize = parts.get(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        let team = parts.get(2) == Some(&"team");
        let mut s = setup();
        s.facts.forge = Some(Forge::GitHub);
        s.cursor = usize::from(team);
        s.next().expect("next");
        s.go(at).expect("go");
        s.cursor = cursor;
        s.stage().expect("stage");
        let mut term = Terminal::new(TestBackend::new(110, 16)).expect("canvas");
        term.draw(|g| crate::ui::draw(g, &s.sandbox)).expect("draw");
        let buf = term.backend().buffer();
        println!("---- {:?} {cursor}", s.ask());
        for y in 0..buf.area.height {
            let row: String =
                (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect();
            println!("{}", row.trim_end());
        }
    }
}
