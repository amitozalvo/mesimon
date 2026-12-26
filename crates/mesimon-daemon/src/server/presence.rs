//! Per-connection leases. No board, focus bit or motion timestamp is shared
//! with another daemon. The UI may lend its terminal to an agent's tmux client.
use super::*;
use crate::panes::{PresenceSample, PresenceTarget};
use uuid::Uuid;

const AFK: u64 = 120_000;
const LEASE: u64 = 15_000;

#[derive(Default)]
pub(super) struct Clients {
    tokens: HashMap<usize, Uuid>,
    reports: HashMap<usize, Report>,
}
struct Report {
    observer: usize,
    at: u64,
    focused: bool,
    input: Option<u64>,
    attached: Option<u32>,
    pane: Pane,
}
#[derive(Default)]
struct Pane {
    last: Option<(bool, u64)>,
    sampled: u64,
    asked: u64,
    input: Option<u64>,
}
fn fresh(now: u64, at: u64, limit: u64) -> bool {
    now.checked_sub(at).is_some_and(|age| age < limit)
}

impl Clients {
    pub(super) fn hello(&mut self, owner: usize) -> Uuid {
        let token = Uuid::new_v4();
        self.tokens.insert(owner, token);
        self.reports.remove(&owner);
        token
    }
    pub(super) fn gone(&mut self, id: usize) {
        self.tokens.remove(&id);
        self.reports.retain(|owner, r| *owner != id && r.observer != id);
    }
    pub(super) fn absorb(&mut self, sample: &PresenceSample, at: u64) {
        for (owner, r) in &mut self.reports {
            if self.tokens.get(owner) != Some(&sample.target.token)
                || r.attached != Some(sample.target.pid)
            {
                continue;
            }
            r.pane.observe(sample.activity, at);
        }
    }
}

impl Pane {
    fn observe(&mut self, reading: Option<(bool, u64)>, at: u64) {
        // tmux 3.6a also stamps attach and focus in/out. Require movement
        // beyond the stamp at the last focus transition.
        if let (Some((true, old)), Some((true, new))) = (self.last, reading) {
            if new > old && new <= at / 1000 {
                self.input = Some(new * 1000)
            }
        }
        self.last = reading;
        self.sampled = at;
    }
    fn active(&self, now: u64) -> bool {
        matches!(self.last, Some((true, _)))
            && fresh(now, self.sampled, 5000)
            && self.input.is_some_and(|at| fresh(now, at, AFK))
    }
}
impl Report {
    fn active(&self, now: u64) -> bool {
        self.focused
            && self.input.is_some_and(|at| fresh(now, at, AFK))
            && fresh(now, self.at, LEASE)
    }
}

impl Daemon {
    pub(super) fn report_presence(
        &mut self,
        observer: usize,
        token: Uuid,
        focused: bool,
        age: Option<u64>,
        attached: Option<u32>,
    ) -> Response {
        let Some(owner) = self
            .presence
            .tokens
            .iter()
            .find_map(|(k, v)| (*v == token && self.subscribers.contains_key(k)).then_some(*k))
        else {
            return Response::Err { message: "board connection closed".into() };
        };
        let at = now_ms();
        let old = self.presence.reports.remove(&owner);
        let mut pane = old
            .filter(|r| r.attached == attached && r.observer == observer && fresh(at, r.at, LEASE))
            .map(|r| r.pane)
            .unwrap_or_default();
        if attached.is_some() {
            pane.input = pane.input.max(age.and_then(|a| at.checked_sub(a)));
        }
        self.presence.reports.insert(
            owner,
            Report {
                observer,
                at,
                focused,
                input: age.and_then(|a| at.checked_sub(a)),
                attached,
                pane,
            },
        );
        Response::Ok
    }

    pub(super) fn board_present(&mut self, now: u64) -> bool {
        let holder =
            self.focus.as_ref().and_then(|h| h.by.upgrade().map(|s| (conn_key(&s), h.what)));
        for (key, r) in &mut self.presence.reports {
            if !fresh(now, r.at, LEASE) || !self.subscribers.contains_key(key) {
                continue;
            }
            let Some(pid) = r.attached else {
                if r.active(now) {
                    return true;
                }
                continue;
            };
            let Some((owner, Focus::Session(id))) = holder else { continue };
            if owner != *key {
                continue;
            }
            let Some(s) =
                self.board.session(id).filter(|s| s.kind.is_agent() && s.state.has_pane())
            else {
                continue;
            };
            if !fresh(now, r.pane.asked, 1000) {
                self.pane_due.presence =
                    Some(PresenceTarget { token: self.presence.tokens[key], pid, sid: s.sid16() });
                r.pane.asked = now;
            }
            if r.pane.active(now) {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn focus_less_terminal_still_requires_actual_input_and_a_live_client() {
        let mut r = Report {
            observer: 2,
            at: 120_000,
            focused: true,
            input: None,
            attached: None,
            pane: Pane::default(),
        };
        assert!(!r.active(120_000));
        r.input = Some(1000);
        assert!(r.active(120_999));
        assert!(!r.active(121_000));
        r.input = Some(120_000);
        assert!(!r.active(135_000));
        r.focused = false;
        assert!(!r.active(120_001));
        let mut clients = Clients::default();
        clients.hello(1);
        clients.reports.insert(1, r);
        clients.gone(2);
        assert!(clients.reports.is_empty());
    }
    #[test]
    fn attach_blur_and_refocus_are_not_keys() {
        let mut pane = Pane::default();
        for (focused, at) in [(true, 10), (false, 11), (true, 12), (true, 12)] {
            pane.observe(Some((focused, at)), at * 1000);
            assert!(!pane.active(at * 1000));
        }
        pane.observe(Some((true, 13)), 13_000);
        assert!(pane.active(13_000));
        assert!(!pane.active(18_000));
        pane.observe(Some((false, 14)), 14_000);
        assert!(!pane.active(14_000));
        pane.observe(Some((true, 15)), 15_000);
        pane.observe(Some((true, 15)), 133_000);
        assert!(!pane.active(133_000));
    }
}
