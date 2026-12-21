//! A hand's detail and a step's command as this computer reads them
//! (T-1884). The hand rides the board with the size of its detail alone
//! (`detail_bytes`); its words are read once per hand revision with
//! `ReadHandText`, in the background, for every open hand on the board that
//! has one, so the hand opens with its detail in the first frame.
use super::*;
use mesimon_core::person_hand::OpenHand;
use ulid::Ulid;

/// What one `ReadHandText` gave.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Text {
    /// On the wire.
    Reading,
    /// The words; `kept` false where this computer holds no body for a hand
    /// that had one (another computer's hand, or one past what is kept).
    Ready {
        detail: String,
        command: String,
        kept: bool,
    },
    Failed(String),
}

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub ticket: Ulid,
    pub hand: String,
    pub revision: u64,
    pub text: Text,
    tried: Instant,
}

impl Entry {
    fn fresh(&self, revision: u64) -> bool {
        self.revision == revision
            && match self.text {
                Text::Reading => false,
                Text::Failed(_) => self.tried.elapsed() < NOTE_RETRY,
                Text::Ready { .. } => true,
            }
    }
}

#[derive(Default)]
pub(crate) struct Texts {
    pub entries: Vec<Entry>,
}

/// How the row begins that says a hand's detail cannot be shown here, and
/// promises no key (T-1884).
pub(crate) const GONE_PREFIX: &str = "+ the detail ";

/// Whether hand `h` has words to read: a detail or a command.
pub(crate) fn has_detail(h: &OpenHand) -> bool {
    h.detail_bytes > 0
}

impl App {
    /// The open hands with a detail, by ticket, hand and revision, and the
    /// answered ones on the page's ticket, which open to read (T-1884).
    fn wanted_texts(&self) -> Vec<(Ulid, String, u64)> {
        let page = self.ticket_page();
        self.board
            .tickets
            .iter()
            .filter(|t| !t.is_archived())
            .flat_map(|t| {
                let closed =
                    t.closed_hands.iter().map(|c| &c.hand).filter(move |_| page == Some(t.id));
                t.open_hands
                    .iter()
                    .chain(closed)
                    .filter(|h| has_detail(h))
                    .map(|h| (t.id, h.id.clone(), h.revision))
            })
            .collect()
    }

    /// The row a hand shows for a detail this computer cannot show (T-1884),
    /// once it has been read: in place of `+ detail ∙ enter more`.
    pub(crate) fn detail_gone(&self, ticket: Ulid, hand: &str) -> Option<String> {
        let e =
            self.hand_texts.entries.iter().rev().find(|e| e.ticket == ticket && e.hand == hand)?;
        if !matches!(e.text, Text::Ready { kept: false, .. }) {
            return None;
        }
        let prefix = GONE_PREFIX;
        Some(match self.detail_host(ticket) {
            Some(host) => format!("{prefix}is on {host}"),
            None => format!("{prefix}is no longer on this computer"),
        })
    }

    /// Keeps every open hand's detail read, one read at a time in the
    /// background. Edge-triggered: the steady state sends nothing.
    pub(crate) fn poll_hand_texts(&mut self) -> bool {
        let wanted = self.wanted_texts();
        let before = self.hand_texts.entries.len();
        self.hand_texts
            .entries
            .retain(|e| wanted.iter().any(|(t, h, _)| *t == e.ticket && *h == e.hand));
        let mut changed = before != self.hand_texts.entries.len();
        for _ in 0..wanted.len() {
            let next = wanted.iter().find(|(t, h, rev)| {
                !self
                    .hand_texts
                    .entries
                    .iter()
                    .any(|e| e.ticket == *t && e.hand == *h && e.fresh(*rev))
            });
            let Some((ticket, hand, revision)) = next.cloned() else { break };
            let key = background::ReadKey::HandText(ticket, hand.clone(), revision);
            let read = Command::ReadHandText { ticket, hand: hand.clone(), revision };
            match self.background_read(key, read) {
                Some(response) => {
                    self.remember_hand_text(ticket, &hand, revision, response);
                    changed = true;
                }
                None => {
                    if !self.hand_texts.entries.iter().any(|e| e.ticket == ticket && e.hand == hand)
                    {
                        self.hand_texts.entries.push(Entry {
                            ticket,
                            hand,
                            revision,
                            text: Text::Reading,
                            tried: Instant::now(),
                        });
                        changed = true;
                    }
                    break;
                }
            }
        }
        changed
    }

    /// One `ReadHandText`'s answer, kept for its hand.
    pub(super) fn remember_hand_text(
        &mut self,
        ticket: Ulid,
        hand: &str,
        revision: u64,
        response: Response,
    ) {
        let text = match response {
            // Words read for another revision are not this one's.
            Response::HandText { revision: r, .. } if r != revision => return,
            Response::HandText { detail, command, kept, .. } => {
                Text::Ready { detail, command, kept }
            }
            Response::Err { message } => Text::Failed(message),
            other => Text::Failed(format!("unexpected answer: {other:?}")),
        };
        self.hand_texts.entries.retain(|e| !(e.ticket == ticket && e.hand == hand));
        self.hand_texts.entries.push(Entry {
            ticket,
            hand: hand.to_string(),
            revision,
            text,
            tried: Instant::now(),
        });
    }

    /// Hand `h`'s words on the page's ticket, as read for its revision.
    pub(crate) fn hand_text(&self, h: &OpenHand) -> Option<&Text> {
        let ticket = self.ticket_page()?;
        self.hand_texts
            .entries
            .iter()
            .find(|e| e.ticket == ticket && e.hand == h.id && e.revision == h.revision)
            .map(|e| &e.text)
    }

    /// The command of hand `h`, a step's, as read: what `c` copies whole.
    pub(crate) fn hand_command(&self, h: &OpenHand) -> Option<String> {
        match self.hand_text(h)? {
            Text::Ready { command, kept: true, .. } if !command.is_empty() => {
                Some(mesimon_core::text::scrub_cells(command, false))
            }
            _ => None,
        }
    }
}
