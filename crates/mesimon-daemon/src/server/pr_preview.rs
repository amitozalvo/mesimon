//! Local PR link previews. These reads never feed the ticket's forge set.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use mesimon_core::command::{PrInventory, PrItem, PrPreview, PrRepository};
use mesimon_core::forge::{Forge, Pr, PrIdentity, Remote};

use super::{Daemon, Msg, Ticket};
use crate::forge::{self, PreviewRead, RepoQuery};

const CACHE_CAP: usize = 256;
const HIT_TTL: Duration = Duration::from_secs(300);
const ERROR_TTL: Duration = Duration::from_secs(30);

fn expiry(now: Instant, ttl: Duration) -> Instant {
    now.checked_add(ttl).unwrap_or_else(|| now + Duration::from_secs(365 * 24 * 60 * 60))
}

#[derive(Clone, PartialEq, Eq)]
struct Account {
    epoch: u64,
    cli: forge::Cli,
    viewer: Option<String>,
}

struct Entry {
    account: Account,
    until: Instant,
    preview: PrPreview,
}

#[derive(Default)]
pub(super) struct Previews {
    cached: HashMap<PrIdentity, Entry>,
    in_flight: Option<(PrIdentity, Account)>,
    backoff: HashMap<String, (Account, Instant)>,
}

impl Previews {
    fn cached(&self, id: &PrIdentity, account: &Account, now: Instant) -> Option<PrPreview> {
        let entry = self.cached.get(id)?;
        (entry.account == *account && entry.until > now).then(|| entry.preview.clone())
    }

    fn record(&mut self, identity: PrIdentity, account: Account, read: PreviewRead, now: Instant) {
        self.cached.retain(|_, entry| entry.until > now);
        self.backoff.retain(|_, (_, until)| *until > now);
        let (preview, ttl) = match read {
            PreviewRead::Found(pr) => {
                (PrPreview::Hit { pr: Box::new(item(ulid::Ulid(0), &pr)) }, HIT_TTL)
            }
            PreviewRead::Gone => (PrPreview::Gone, HIT_TTL),
            PreviewRead::Failed => (PrPreview::Unavailable, ERROR_TTL),
            PreviewRead::RateLimited(wait) => {
                self.backoff.insert(identity.host.clone(), (account.clone(), expiry(now, wait)));
                (PrPreview::Unavailable, ERROR_TTL.max(wait))
            }
        };
        if self.cached.len() >= CACHE_CAP {
            if let Some(oldest) =
                self.cached.iter().min_by_key(|(_, entry)| entry.until).map(|(id, _)| id.clone())
            {
                self.cached.remove(&oldest);
            }
        }
        self.cached.insert(identity, Entry { account, until: expiry(now, ttl), preview });
    }
}

pub(super) fn item(ticket: ulid::Ulid, pr: &Pr) -> PrItem {
    PrItem {
        ticket,
        forge: pr.forge.word().into(),
        repo: pr.repo.clone(),
        number: pr.number,
        title: pr.title.clone(),
        url: pr.url.clone(),
        state: pr.state.word().into(),
        pipeline: pr.pipeline.word().into(),
        job: pr.pipeline.job().map(mesimon_core::text::scrub_text),
        conflict: pr.conflict,
        review: pr.review.word().into(),
        merged_oid: pr.merge_oid.clone(),
        deployed: pr.deployed.clone(),
        lacks: pr.lacks.clone(),
        reviewed: pr.reviewed,
        set_aside: pr.aside,
        updated_ms: pr.updated_ms,
    }
}

impl Daemon {
    pub(super) fn pr_repository(&self, remote: &Remote) -> PrRepository {
        let forge = self
            .forge
            .probes
            .get(&remote.host)
            .and_then(|probe| probe.cli.as_ref().map(|cli| cli.forge))
            .or_else(|| remote.known_forge())
            .or_else(|| (remote.host == "gitlab.com").then_some(Forge::GitLab));
        PrRepository { host: remote.host.clone(), path: remote.path.clone(), forge }
    }

    pub(super) fn pr_inventory(&self, tickets: &[Ticket]) -> PrInventory {
        let (remotes, complete) = self.forge_board_remotes();
        PrInventory {
            complete,
            repositories: remotes.into_iter().map(|r| self.pr_repository(r)).collect(),
            tickets: tickets
                .iter()
                .filter_map(|t| self.ticket_repo(t.id).map(|r| (t.id, self.pr_repository(&r))))
                .collect(),
        }
    }

    /// Whether `id` may be previewed at all: a valid address on one of the
    /// board's forge hosts, while the board reads PRs.
    fn previewable(&self, id: &PrIdentity) -> bool {
        id.valid()
            && self.through_prs()
            && self.forge_board_remotes().0.iter().any(|r| r.host == id.host)
    }

    /// The account a `previewable` address is read with.
    fn preview_account(&self, id: &PrIdentity) -> Option<Account> {
        let probe = self.forge.probes.get(&id.host)?;
        let cli = probe.reader().filter(|cli| cli.forge == id.forge && !probe.stale())?;
        Some(Account { epoch: self.forge.epoch, cli: cli.clone(), viewer: probe.viewer.clone() })
    }

    // Called only by the local, authorized dispatch. Start and poll both
    // return inside this writer turn; a completion only updates this cache.
    pub(super) fn read_pr_preview(&mut self, id: PrIdentity, start: bool) -> PrPreview {
        if !self.previewable(&id) {
            return PrPreview::Unavailable;
        }
        if let Some((ticket, pr)) = self
            .forge
            .sets
            .iter()
            .flat_map(|(ticket, set)| set.iter().map(move |pr| (ticket, pr)))
            .filter(|(_, pr)| {
                pr.number == id.number
                    && pr.forge == id.forge
                    && (!pr.reviewed || self.board.reviewed_prs)
                    && PrIdentity::from_url(&pr.url).as_ref() == Some(&id)
            })
            .max_by_key(|(_, pr)| pr.updated_ms)
        {
            return PrPreview::Hit { pr: Box::new(item(*ticket, pr)) };
        }
        let Some(account) = self.preview_account(&id) else { return PrPreview::Unavailable };
        let now = Instant::now();
        if let Some(preview) = self.pr_previews.cached(&id, &account, now) {
            return preview;
        }
        if let Some((running, owner)) = &self.pr_previews.in_flight {
            if *running == id && *owner == account {
                return PrPreview::Pending;
            }
            return if start { PrPreview::Busy } else { PrPreview::Unavailable };
        }
        if !start {
            return PrPreview::Unavailable;
        }
        let remote = Remote { host: id.host.clone(), path: id.path.clone() };
        let sampler_limited = self.forge.errors.iter().any(|(repository, why)| {
            repository.split_once('/').is_some_and(|(host, _)| host == id.host)
                && forge::rate_limited(why)
                && self.forge.backing_off(repository)
        });
        if self.forge.backing_off(&remote.key())
            || sampler_limited
            || self
                .pr_previews
                .backoff
                .get(&id.host)
                .is_some_and(|(owner, until)| *owner == account && *until > now)
        {
            return PrPreview::Unavailable;
        }
        let query = RepoQuery {
            remote,
            cli: account.cli.clone(),
            viewer: account.viewer.clone(),
            dir: self.paths.repo_root.clone(),
        };
        self.pr_previews.in_flight = Some((id.clone(), account));
        self.off_writer(move || Msg::PrPreviewRead(forge::read_preview(&query, &id)));
        PrPreview::Pending
    }

    pub(super) fn pr_preview_read(&mut self, read: PreviewRead) {
        let Some((identity, account)) = self.pr_previews.in_flight.take() else { return };
        if !self.previewable(&identity)
            || self.preview_account(&identity).as_ref() != Some(&account)
        {
            return;
        }
        self.pr_previews.record(identity, account, read, Instant::now());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipts_expire_at_their_deadline_and_respect_forge_epoch() {
        let account = Account {
            epoch: 1,
            cli: forge::Cli { forge: Forge::GitHub, bin: "gh".into() },
            viewer: None,
        };
        let later = Account { epoch: 2, ..account.clone() };
        let gone = PrIdentity::from_url("https://github.com/o/r/pull/7").unwrap();
        let failed = PrIdentity { number: 8, ..gone.clone() };
        let limited = PrIdentity { number: 9, ..gone.clone() };
        let mut previews = Previews::default();
        let now = Instant::now();
        let backoff = Duration::from_secs(500);
        previews.record(gone.clone(), account.clone(), PreviewRead::Gone, now);
        previews.record(failed.clone(), account.clone(), PreviewRead::Failed, now);
        previews.record(limited.clone(), account.clone(), PreviewRead::RateLimited(backoff), now);
        assert_eq!(
            previews.cached(&gone, &account, now + HIT_TTL - Duration::from_millis(1)),
            Some(PrPreview::Gone)
        );
        assert_eq!(previews.cached(&gone, &account, now + HIT_TTL), None);
        assert_eq!(previews.cached(&gone, &later, now), None);
        assert_eq!(
            previews.cached(&failed, &account, now + ERROR_TTL - Duration::from_millis(1)),
            Some(PrPreview::Unavailable)
        );
        assert_eq!(previews.cached(&failed, &account, now + ERROR_TTL), None);
        assert_eq!(
            previews.cached(&limited, &account, now + ERROR_TTL),
            Some(PrPreview::Unavailable)
        );
        assert_eq!(previews.cached(&limited, &account, now + backoff), None);
        for number in 10..=300 {
            previews.record(
                PrIdentity { number, ..gone.clone() },
                account.clone(),
                PreviewRead::Gone,
                now,
            );
        }
        assert_eq!(previews.cached.len(), CACHE_CAP);
    }
}
