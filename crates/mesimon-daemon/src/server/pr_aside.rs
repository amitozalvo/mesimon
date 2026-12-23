//! A pull request a person set aside (T-2055): `x x` in `^h`, kept on the
//! ticket by its address (`Ticket::prs_aside`). It stops holding what the
//! ticket waits for and stays a fact wherever its merge is one. The person's
//! alone (`Action::SetPrAside`): no agent lifts a merge gate.

use super::*;

/// What brought a forge arrival, and so how it is taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ArrivalBy {
    /// A read of the forge found the edge.
    Read,
    /// The person set aside the PR it waited for: the merge or deployment is
    /// from before the press, and the ticket's own work holds it as any.
    SetAside,
    /// A held arrival whose stay ended: it was judged when it came.
    Released,
}

impl ArrivalBy {
    /// Whether the ticket's own work holds it (`Daemon::arrival_stay`).
    pub(super) fn holds(self) -> bool {
        self != Self::Released
    }

    /// Whether it only ever takes the card right. The card may have gone on
    /// since the merge, by hand or by a later edge, and an old merge is no
    /// reason to take it back.
    pub(super) fn right_only(self) -> bool {
        self != Self::Read
    }
}

impl Daemon {
    /// `Command::SetPrAside`. Setting one aside judges the set without the
    /// mark and with it, and what became true arrives at once. Taking one
    /// back judges nothing: the reads from here on wait for it again.
    pub(super) fn set_pr_aside(&mut self, t: ulid::Ulid, url: &str, aside: bool) -> Response {
        let refuse = |message: &str| Response::Err { message: message.into() };
        let Some(ticket) = self.board.ticket(t) else { return no_such_ticket() };
        let archived = ticket.is_archived();
        let same = |u: &str| mesimon_core::forge::same_address(u, url);
        let held = ticket.prs_aside.iter().any(|u| same(u));
        let pr = self
            .forge
            .sets
            .get(&t)
            .and_then(|set| set.iter().find(|p| !p.url.is_empty() && same(&p.url)))
            .map(|p| (p.url.clone(), p.label()));
        if held == aside {
            return Response::Ok;
        }
        if aside && pr.is_none() {
            return refuse("that pull request is no longer on this ticket");
        }
        let kept = pr.as_ref().map(|(url, _)| url.clone());
        if let Err(message) = self.save_ticket_change(t, |ticket| {
            ticket.prs_aside.retain(|u| !same(u));
            ticket.prs_aside.extend(kept.filter(|_| aside));
        }) {
            return Response::Err { message };
        }
        if let Some((_, label)) = &pr {
            let line = format!("{label} {}", if aside { "set aside" } else { "taken back" });
            self.feed.board_outcome("local", "pr", Some(t), &line);
        }
        let marks = self.board.ticket(t).map(|x| x.prs_aside.clone()).unwrap_or_default();
        let Some(set) = self.forge.sets.get_mut(&t) else { return Response::Ok };
        let before = set.clone();
        // A proof that rested on this PR's merge goes with it, in
        // `forge.json` too: no arrival, held or to come, stands on it.
        let held = self.forge.deferred.get(&t);
        let unproven = crate::forge::remark(set, &marks, &before, held);
        if !aside {
            if unproven {
                self.persist_forge();
            }
            return Response::Ok;
        }
        let edge = crate::forge::freed(&before, set);
        let arrives = edge.any() && !archived;
        if arrives {
            self.forge_arrival(t, &edge, ArrivalBy::SetAside);
        }
        if arrives || unproven {
            // A held one is kept in `forge.json`, as a read's is.
            self.persist_forge();
        }
        // What waited for this PR alone: a crown's watch, an archive's tree.
        if self.end_settled_watches() {
            self.persist_crown();
        }
        self.reclaim_archived();
        Response::Ok
    }
}

#[cfg(test)]
#[path = "pr_aside_tests.rs"]
mod tests;
