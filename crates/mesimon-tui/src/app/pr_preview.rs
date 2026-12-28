//! The local link resolver and the one preview demand made by the reader.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use mesimon_core::command::{Command, PrInventory, PrItem, PrPreview, PrRepository, Response};
use mesimon_core::forge::{Forge, PrIdentity};
use mesimon_core::links::ForgeRef;
use ratatui::layout::Rect;
use ulid::Ulid;

use super::{App, LinkAt, LinkTarget, Mode, ReadKey, TicketLink};

const HOVER_REST_MS: u64 = 250;
const POLL_MS: u64 = 250;
const BUSY_MS: u64 = 500;
const BUSY_LIMIT_MS: u64 = 3500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnresolvedPr {
    Unknown,
    Ambiguous,
}

impl UnresolvedPr {
    pub(crate) fn words(self) -> &'static str {
        match self {
            Self::Unknown => "repository unknown",
            Self::Ambiguous => "ambiguous repository",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Resolution {
    Resolved(PrIdentity),
    Unresolved(UnresolvedPr),
    Plain,
    Path,
}

impl Resolution {
    /// Where a resolved or unresolved reference leads; plain words and a
    /// path candidate lead nowhere here.
    pub(super) fn target(self, reference: &ForgeRef) -> Option<LinkTarget> {
        match self {
            Resolution::Resolved(id) => Some(LinkTarget::Url(id.url())),
            Resolution::Unresolved(reason) => {
                Some(LinkTarget::UnresolvedPr { spelling: reference.spelling.clone(), reason })
            }
            Resolution::Plain | Resolution::Path => None,
        }
    }
}

#[derive(Default)]
pub(super) struct PrLinks {
    inventory: PrInventory,
    projects: HashMap<(Forge, String), BTreeSet<PrRepository>>,
    own: HashMap<(Ulid, Forge, u64), BTreeSet<PrIdentity>>,
    details: HashMap<PrIdentity, PrItem>,
}

impl PrLinks {
    #[cfg(test)]
    pub(super) fn inventory_changed(&self, inventory: &PrInventory) -> bool {
        self.inventory != *inventory
    }

    fn of(inventory: PrInventory, items: impl Iterator<Item = PrItem>) -> Self {
        let mut own = HashMap::<_, BTreeSet<_>>::new();
        let mut details = HashMap::<_, PrItem>::new();
        let legacy_inventory = inventory.repositories.is_empty() && !inventory.complete;
        let mut legacy_repositories = BTreeSet::new();
        for pr in items {
            let Some(id) = PrIdentity::from_url(&pr.url) else { continue };
            if legacy_inventory && !pr.reviewed {
                legacy_repositories.insert(PrRepository {
                    host: id.host.clone(),
                    path: id.path.clone(),
                    forge: Some(id.forge),
                });
            }
            own.entry((pr.ticket, id.forge, id.number)).or_default().insert(id.clone());
            let value = details.entry(id).or_insert_with(|| pr.clone());
            if pr.updated_ms > value.updated_ms {
                *value = pr;
            }
        }
        let mut projects = HashMap::<_, BTreeSet<_>>::new();
        let repos = inventory
            .repositories
            .iter()
            .chain(inventory.tickets.values())
            .chain(&legacy_repositories);
        for repo in repos {
            let Some(forge) = repo.forge else { continue };
            let path = repo.path.to_ascii_lowercase();
            let leaf = path.rsplit('/').next().unwrap_or_default();
            projects.entry((forge, leaf.to_owned())).or_default().insert(repo.clone());
            projects.entry((forge, path)).or_default().insert(repo.clone());
        }
        Self { inventory, own, details, projects }
    }

    pub(super) fn resolve(&self, ticket: Option<Ulid>, reference: &ForgeRef) -> Resolution {
        let identify = |repo: &PrRepository| -> Option<PrIdentity> {
            if repo.forge != Some(reference.forge) {
                return None;
            }
            let id = PrIdentity {
                forge: reference.forge,
                host: repo.host.clone(),
                path: repo.path.clone(),
                number: reference.number,
            };
            id.valid().then_some(id)
        };
        let own = ticket.and_then(|id| self.own.get(&(id, reference.forge, reference.number)));
        let matches = |path: &str| {
            let name = if reference.project.contains('/') {
                path
            } else {
                path.rsplit('/').next().unwrap_or_default()
            };
            name.eq_ignore_ascii_case(&reference.project)
        };
        let mut owned = own
            .into_iter()
            .flatten()
            .filter(|id| reference.project.is_empty() || matches(&id.path));
        if let Some(id) = owned.next() {
            return if owned.next().is_some() {
                Resolution::Unresolved(UnresolvedPr::Ambiguous)
            } else {
                Resolution::Resolved(id.clone())
            };
        }
        if !reference.project.is_empty() {
            let found: BTreeSet<_> = self
                .projects
                .get(&(reference.forge, reference.project.to_ascii_lowercase()))
                .into_iter()
                .flatten()
                .filter_map(identify)
                .collect();
            return match found.len() {
                0 => Resolution::Path,
                1 => Resolution::Resolved(found.into_iter().next().expect("one identity")),
                _ => Resolution::Unresolved(UnresolvedPr::Ambiguous),
            };
        }
        if reference.guarded || (!reference.explicit && reference.forge == Forge::GitHub) {
            return Resolution::Plain;
        }
        if let Some(repo) = ticket.and_then(|t| self.inventory.tickets.get(&t)) {
            return identify(repo)
                .map_or(Resolution::Unresolved(UnresolvedPr::Unknown), Resolution::Resolved);
        }
        let repos = &self.inventory.repositories;
        let single = repos.first().filter(|first| {
            repos.iter().all(|repo| {
                repo.host == first.host
                    && repo.forge == first.forge
                    && repo.path.eq_ignore_ascii_case(&first.path)
            })
        });
        if self.inventory.complete {
            if let Some(repo) = single {
                return identify(repo)
                    .map_or(Resolution::Unresolved(UnresolvedPr::Unknown), Resolution::Resolved);
            }
        }
        if !repos.is_empty() && single.is_none() {
            Resolution::Unresolved(UnresolvedPr::Ambiguous)
        } else if reference.explicit {
            Resolution::Unresolved(UnresolvedPr::Unknown)
        } else {
            Resolution::Plain
        }
    }
}

/// Geometry distinguishes adjacent occurrences of the same URL. A new
/// frame of the same occurrence keeps its deadline.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PrAnchor {
    pub identity: PrIdentity,
    pub ticket: Option<Ulid>,
    pub window: Rect,
    pub row: u16,
    pub first: u16,
    pub last: u16,
    pub walked: bool,
}

struct Interest {
    anchor: PrAnchor,
    began: u64,
    next: u64,
    reply: Option<PrPreview>,
}

#[derive(Default)]
pub(super) struct PreviewInterest {
    current: RefCell<Option<Interest>>,
    epoch: u64,
}

pub(crate) enum PrTip<'a> {
    Details(&'a PrItem),
    Waiting,
    Status(&'static str),
}

impl App {
    pub(super) fn refresh_pr_links(&mut self) {
        let mut inventory = self.forge.pr_inventory.clone();
        if let Some(held) = &self.held {
            if let Some(repo) = &held.pr_repository {
                inventory.tickets.entry(held.ticket).or_insert_with(|| repo.clone());
            }
        }
        let items = self.all_prs().filter(|p| !p.reviewed || self.board.reviewed_prs).cloned();
        let links = PrLinks::of(inventory, items);
        let changed = self.pr_links.inventory != links.inventory
            || self.pr_links.projects != links.projects
            || self.pr_links.own != links.own;
        // Read the old selection before the affected caches are invalidated.
        let previous = changed.then(|| self.cursor_link()).flatten();
        self.pr_links = links;
        if !changed {
            return;
        }
        self.reset_pr_interest();
        self.links_dirty();
        self.keep_pr_link_focus(previous.as_ref());
        self.ctx_dirty();
    }

    fn keep_pr_link_focus(&mut self, previous: Option<&TicketLink>) {
        let index = |links: &super::TranscriptLinks| {
            let previous = previous?;
            links.iter().position(|(_, link)| link.matches_target(&previous.target))
        };
        match &self.mode {
            Mode::Editor(ed) if ed.reading => {
                let found = index(&self.reader_links(ed));
                if let Mode::Editor(ed) = &mut self.mode {
                    if let Some(reader) = &mut ed.reader {
                        reader.link = found;
                        reader.rows.borrow_mut().take();
                    }
                }
            }
            Mode::Links { ticket, .. } => {
                let ticket = *ticket;
                let links = self.ticket_links(ticket);
                if links.is_empty() {
                    self.mode = Mode::Normal;
                } else {
                    let idx = previous
                        .and_then(|prev| {
                            links.iter().position(|link| link.matches_target(&prev.target))
                        })
                        .unwrap_or(0);
                    self.mode = Mode::Links { ticket, links, idx };
                }
            }
            Mode::Normal => {
                let mut selected = self.page_link.borrow_mut();
                let was = selected.take();
                if let Some(((session, at), prev)) = was.zip(previous) {
                    self.page_link_restore.replace(Some((session, at, prev.target.clone())));
                }
            }
            _ => {}
        }
    }

    pub(crate) fn resolve_pr_ref(
        &self,
        ticket: Option<Ulid>,
        reference: &ForgeRef,
    ) -> Option<LinkTarget> {
        self.pr_links.resolve(ticket, reference).target(reference)
    }

    pub(crate) fn set_pr_anchor(&self, anchor: Option<PrAnchor>) {
        let mut interest = self.pr_interest.current.borrow_mut();
        if interest.as_ref().map(|i| &i.anchor) == anchor.as_ref() {
            return;
        }
        *interest = anchor.map(|anchor| {
            let now = (self.now)();
            let next = now + if anchor.walked { 0 } else { HOVER_REST_MS };
            Interest { anchor, began: next, next, reply: None }
        });
    }

    pub(super) fn reset_pr_interest(&mut self) {
        self.pr_interest.epoch = self.pr_interest.epoch.wrapping_add(1);
        self.set_pr_anchor(None);
    }

    fn can_preview(&self, id: &PrIdentity) -> bool {
        !self.daemon_down
            && self.forge.pr_preview
            && self
                .forge
                .pr_inventory
                .repositories
                .iter()
                .any(|r| r.host == id.host && r.forge == Some(id.forge))
    }

    pub(crate) fn pr_tip(&self, id: &PrIdentity, view: impl FnOnce(PrTip<'_>)) {
        if let Some(pr) = self.pr_links.details.get(id) {
            return view(PrTip::Details(pr));
        }
        if !self.can_preview(id) {
            return view(PrTip::Status("details unavailable"));
        }
        let interest = self.pr_interest.current.borrow();
        let tip = match interest
            .as_ref()
            .filter(|i| i.anchor.identity == *id)
            .and_then(|i| i.reply.as_ref())
        {
            Some(PrPreview::Hit { pr }) => PrTip::Details(pr),
            Some(PrPreview::Gone) => PrTip::Status("not found"),
            Some(PrPreview::Unavailable) => PrTip::Status("details unavailable"),
            _ => PrTip::Waiting,
        };
        view(tip)
    }

    pub(crate) fn pr_preview_wait(&self) -> Option<Duration> {
        let interest = self.pr_interest.current.borrow();
        let interest = interest.as_ref()?;
        self.preview_due(interest)
            .then(|| Duration::from_millis(interest.next.saturating_sub((self.now)())))
    }

    fn preview_due(&self, interest: &Interest) -> bool {
        self.tip_surface()
            && self.focused
            && !self.help
            && self.tag_armed.is_none()
            && self.merge_dialog.is_none()
            && self.selection.get().is_none()
            && !self.pr_links.details.contains_key(&interest.anchor.identity)
            && matches!(interest.reply, None | Some(PrPreview::Pending | PrPreview::Busy))
            && self.can_preview(&interest.anchor.identity)
    }

    pub(crate) fn poll_pr_preview(&mut self) -> bool {
        let now = (self.now)();
        let (id, start, due) = {
            let interest = self.pr_interest.current.borrow();
            let Some(interest) = interest.as_ref() else { return false };
            if !self.preview_due(interest) {
                return false;
            }
            (
                interest.anchor.identity.clone(),
                interest.reply != Some(PrPreview::Pending),
                interest.next,
            )
        };
        if now < due {
            return false;
        }
        // One detached IPC request per identity/epoch. A different focus
        // can claim the slot only after the obsolete request returns.
        let key = ReadKey::PrPreview(self.pr_interest.epoch, id.clone(), start);
        let result = self.background_read(key, Command::ReadPrPreview { identity: id, start });
        let mut current = self.pr_interest.current.borrow_mut();
        let Some(interest) = current.as_mut() else { return false };
        interest.next = now
            + match result {
                Some(Response::PrPreview { preview: PrPreview::Busy }) => BUSY_MS,
                Some(_) => POLL_MS,
                None => 25,
            };
        let Some(response) = result else { return false };
        let reply = match response {
            Response::PrPreview { preview: PrPreview::Busy }
                if now.saturating_sub(interest.began) >= BUSY_LIMIT_MS =>
            {
                PrPreview::Unavailable
            }
            Response::PrPreview { preview } => preview,
            _ => PrPreview::Unavailable,
        };
        let changed = interest.reply.as_ref() != Some(&reply);
        interest.reply = Some(reply);
        changed
    }

    /// The message of `session` whose link waits to be picked again.
    pub(crate) fn page_pr_pick_waits(&self, session: uuid::Uuid) -> Option<(u64, usize)> {
        let pending = self.page_link_restore.borrow();
        pending.as_ref().filter(|(id, ..)| *id == session).map(|(_, at, _)| at.0)
    }

    pub(crate) fn restore_page_pr_pick(
        &self,
        session: uuid::Uuid,
        message: (u64, usize),
        links: &super::TranscriptLinks,
    ) -> Option<LinkAt> {
        let pending = self.page_link_restore.borrow();
        let (id, at, target) = pending.as_ref()?;
        if *id != session || at.0 != message {
            return None;
        }
        let index = links.iter().position(|(_, link)| link.matches_target(target));
        drop(pending);
        self.page_link_restore.borrow_mut().take();
        let at = index.map(|index| (message, index));
        self.page_link.replace(at.map(|at| (session, at)));
        self.ctx_dirty();
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Screen;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use crate::theme::{Flavor, Profile, Theme};
    use mesimon_core::links::{self, Found};

    fn repo(forge: Forge, host: &str, path: &str) -> PrRepository {
        PrRepository { host: host.into(), path: path.into(), forge: Some(forge) }
    }

    fn pr(ticket: u128, url: &str, title: &str) -> PrItem {
        let id = PrIdentity::from_url(url).unwrap();
        PrItem {
            ticket: Ulid(ticket),
            forge: id.forge.word().into(),
            repo: id.path,
            number: id.number,
            title: title.into(),
            url: url.into(),
            ..Default::default()
        }
    }

    fn resolve(links: &PrLinks, ticket: u128, words: &str) -> Resolution {
        let Found::Forge(reference) = links::extract(words).pop().unwrap().target else {
            panic!("{words}");
        };
        links.resolve(Some(Ulid(ticket)), &reference)
    }

    #[test]
    fn bare_refs_use_only_ticket_context_and_own_prs_beat_guards() {
        let api = repo(Forge::GitLab, "gitlab.example", "my.group/api");
        let web = repo(Forge::GitLab, "gitlab.example", "my.group/web");
        let gh = repo(Forge::GitHub, "github.com", "org/mesimon");
        let inventory = PrInventory {
            complete: true,
            repositories: [api.clone(), web.clone(), gh.clone()].into(),
            tickets: [(Ulid(1), web), (Ulid(3), gh)].into(),
        };
        let api_pr = "https://gitlab.example/my.group/api/-/merge_requests/66";
        let p482 = "https://github.com/org/mesimon/pull/482";
        let p1 = "https://github.com/org/mesimon/pull/1";
        let row = [pr(2, api_pr, "API"), pr(3, p482, "ours"), pr(3, p1, "rank")];
        let links = PrLinks::of(inventory.clone(), row.into_iter());
        let found = |address: &str| Resolution::Resolved(PrIdentity::from_url(address).unwrap());
        assert_eq!(
            resolve(&links, 1, "see !66"),
            found("https://gitlab.example/my.group/web/-/merge_requests/66"),
        );
        assert_eq!(resolve(&links, 4, "see !66"), Resolution::Unresolved(UnresolvedPr::Ambiguous));
        assert_eq!(resolve(&links, 1, "see my.group/api!66"), found(api_pr));
        assert_eq!(resolve(&links, 1, "see api!66"), found(api_pr));
        assert_eq!(resolve(&links, 3, "opened #482"), found(p482));
        assert_eq!(resolve(&links, 3, "#1 first choice"), found(p1));
        assert_eq!(resolve(&links, 3, "tmux/tmux#1234"), Resolution::Path);

        let links = PrLinks::of(inventory, std::iter::empty());
        assert_eq!(resolve(&links, 3, "opened #482"), Resolution::Plain);
        assert_eq!(resolve(&links, 3, "#1 first choice"), Resolution::Plain);
        assert_eq!(resolve(&links, 3, "opened PR #482"), found(p482));
    }

    #[test]
    fn reviewed_external_projects_resolve_only_from_the_source_tickets_own_prs() {
        let repo = repo(Forge::GitHub, "github.com", "board/API");
        let inventory = PrInventory {
            complete: true,
            repositories: [repo.clone()].into(),
            tickets: [(Ulid(3), repo)].into(),
        };
        let external_tmux = "https://github.com/tmux/tmux/pull/99";
        let external_api = "https://github.com/other-org/api/pull/99";
        let reviewed = [external_tmux, external_api]
            .map(|url| PrItem { reviewed: true, ..pr(2, url, "External review") });
        let authored = pr(1, "https://github.com/legacy/tools/pull/4", "Authored");
        let links = PrLinks::of(inventory, reviewed.clone().into_iter().chain([authored.clone()]));
        let found = |url| Resolution::Resolved(PrIdentity::from_url(url).unwrap());

        assert_eq!(resolve(&links, 3, "tmux/tmux#99"), Resolution::Path);
        assert_eq!(resolve(&links, 3, "tmux/tmux#1234"), Resolution::Path);
        assert_eq!(resolve(&links, 3, "other-org/api#99"), Resolution::Path);
        assert_eq!(resolve(&links, 3, "legacy/tools#4"), Resolution::Path);
        assert_eq!(resolve(&links, 3, "api#99"), found("https://github.com/board/API/pull/99"));
        assert_eq!(resolve(&links, 2, "API#99"), found(external_api));
        assert_eq!(resolve(&links, 2, "TMUX/TMUX#99"), found(external_tmux));
        assert_eq!(resolve(&links, 2, "tmux/tmux#1234"), Resolution::Path);

        let legacy = PrLinks::of(PrInventory::default(), reviewed.into_iter().chain([authored]));
        assert_eq!(resolve(&legacy, 3, "tmux/tmux#99"), Resolution::Path);
        assert_eq!(resolve(&legacy, 3, "api#99"), Resolution::Path);
        assert_eq!(
            resolve(&legacy, 3, "legacy/tools#5"),
            found("https://github.com/legacy/tools/pull/5")
        );
    }

    #[test]
    fn project_casing_does_not_split_resolutions_details_or_browser_targets() {
        let lower = "https://github.com/owner/repo/pull/9";
        let upper = "https://github.com/Owner/Repo/pull/9";
        let inventory = PrInventory {
            complete: true,
            repositories: [
                repo(Forge::GitHub, "github.com", "Owner/Repo"),
                repo(Forge::GitHub, "github.com", "owner/repo"),
            ]
            .into(),
            ..Default::default()
        };
        let links = PrLinks::of(inventory, [pr(1, upper, "Mixed case")].into_iter());
        let id = PrIdentity::from_url(lower).unwrap();
        assert_eq!(links.details.get(&id).unwrap().url, upper);
        assert_eq!(PrIdentity::from_url(upper).unwrap().url(), upper);

        assert_eq!(resolve(&links, 2, "OWNER/REPO#9"), Resolution::Resolved(id.clone()));
        assert_eq!(resolve(&links, 2, "repo#9"), Resolution::Resolved(id.clone()));
        assert_eq!(resolve(&links, 2, "PR #9"), Resolution::Resolved(id));
        let link =
            TicketLink { label: None, text: upper.into(), target: LinkTarget::Url(upper.into()) };
        assert!(link.matches_target(&LinkTarget::Url(lower.into())));
        assert!(!link.matches_target(&LinkTarget::Url(format!("{lower}#comment"))));
    }

    struct Replies(Rc<RefCell<Vec<(u64, bool)>>>);
    impl crate::client::Transport for Replies {
        fn poll_event(&mut self) -> bool {
            false
        }

        fn request(&mut self, command: Command) -> anyhow::Result<Response> {
            let Command::ReadPrPreview { identity, start } = command else { panic!("{command:?}") };
            self.0.borrow_mut().push((identity.number, start));
            Ok(Response::PrPreview {
                preview: if start { PrPreview::Pending } else { PrPreview::Gone },
            })
        }
    }

    #[test]
    fn hover_waits_for_rest_and_polls_a_receipt_only_for_the_current_link() {
        static CLOCK: AtomicU64 = AtomicU64::new(0);
        let mut app =
            App::for_test(Default::default(), Theme::new(Flavor::Graphite, Profile::Mono));
        app.now = || CLOCK.load(Ordering::Relaxed);
        app.screen = Screen::Ticket { ticket: Ulid(1), rail_idx: 0 };
        app.forge.pr_preview = true;
        app.forge.pr_inventory.repositories.insert(repo(Forge::GitHub, "github.com", "org/repo"));
        let called = Rc::new(RefCell::new(Vec::new()));
        app.client = Box::new(Replies(Rc::clone(&called)));

        let address = |n| format!("https://github.com/org/repo/pull/{n}");
        let anchor = |n, walked| {
            Some(PrAnchor {
                identity: PrIdentity::from_url(&address(n)).unwrap(),
                ticket: None,
                window: Rect::new(0, 0, 60, 12),
                row: 3,
                first: 4,
                last: 7,
                walked,
            })
        };
        // Scanning 30 candidates and sweeping the pointer makes no start.
        for n in 1..=30 {
            assert_eq!(links::extract(&address(n)).len(), 1);
            app.set_pr_anchor(anchor(n, false));
            CLOCK.fetch_add(100, Ordering::Relaxed);
            assert!(!app.poll_pr_preview());
        }
        app.set_pr_anchor(anchor(42, false));
        CLOCK.fetch_add(249, Ordering::Relaxed);
        assert!(!app.poll_pr_preview());
        assert!(called.borrow().is_empty());
        CLOCK.fetch_add(1, Ordering::Relaxed);
        assert!(app.poll_pr_preview());
        assert_eq!(*called.borrow(), [(42, true)]);
        CLOCK.fetch_add(249, Ordering::Relaxed);
        assert!(!app.poll_pr_preview());
        CLOCK.fetch_add(1, Ordering::Relaxed);
        assert!(app.poll_pr_preview());
        assert_eq!(*called.borrow(), [(42, true), (42, false)]);

        app.take_prs(vec![pr(1, &address(43), "cached")]);
        app.set_pr_anchor(anchor(43, true));
        assert!(!app.poll_pr_preview());
        app.pr_tip(&PrIdentity::from_url(&address(43)).unwrap(), |tip| {
            assert!(matches!(tip, PrTip::Details(p) if p.title == "cached"));
        });
        app.set_pr_anchor(anchor(44, true));
        assert!(app.poll_pr_preview());
        app.set_pr_anchor(None);
        CLOCK.fetch_add(500, Ordering::Relaxed);
        assert!(!app.poll_pr_preview());
        assert_eq!(*called.borrow(), [(42, true), (42, false), (44, true)]);
    }

    #[test]
    fn metadata_and_reordering_keep_the_layout_but_resolver_inputs_invalidate_it() {
        let mut app =
            App::for_test(Default::default(), Theme::new(Flavor::Graphite, Profile::Mono));
        let p = pr(1, "https://github.com/org/repo/pull/482", "Before");
        let q = pr(2, "https://github.com/org/repo/pull/6", "Other");
        app.take_prs(vec![p.clone(), q.clone()]);
        let mut updated = p.clone();
        updated.title = "After".into();

        let session = uuid::Uuid::nil();
        let message = (1, 1);
        app.page_messages.borrow_mut().insert(
            (session, message),
            super::super::PageMessage {
                stamp: (1, Flavor::Graphite, 0),
                links: Rc::default(),
                link_scopes: Vec::new(),
                places: Vec::new(),
                laid: Vec::new(),
                names: Vec::new(),
            },
        );
        app.take_prs(vec![p.clone(), q.clone()]);
        app.take_prs(vec![q, updated.clone()]);
        assert!(app.page_messages.borrow().contains_key(&(session, message)));
        let id = PrIdentity::from_url(&p.url).unwrap();
        app.pr_tip(&id, |tip| assert!(matches!(tip, PrTip::Details(pr) if pr.title == "After")));

        app.forge.pr_inventory.complete = true;
        app.forge.pr_inventory.repositories.insert(repo(Forge::GitHub, "github.com", "org/repo"));
        app.take_prs(vec![updated]);
        assert!(app.page_messages.borrow().is_empty());
        let resolution = resolve(&app.pr_links, 1, "opened #482");
        assert_eq!(resolution, Resolution::Resolved(id));
        app.take_prs(Vec::new());
        assert_eq!(resolve(&app.pr_links, 1, "opened #482"), Resolution::Plain);
    }
}
