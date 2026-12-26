//! A transport command belongs to one connection. A write may come back
//! over another connection, or (for a prompt) in a sealed letter.
use super::*;
use indexmap::IndexMap;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use uuid::Uuid;

type DigestBytes = [u8; 32];

fn fingerprint(value: &impl Serialize) -> DigestBytes {
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, value).expect("typed Mesophon request");
    hash.finalize().into()
}

pub(super) fn conflict() -> Reply {
    Reply::Rejected { message: "operation does not match the request".into() }
}

pub(super) struct Write {
    pub id: Uuid,
    body: DigestBytes,
    // Mail can carry only the destination and words. Two *live* commands
    // must still agree on everything, including queue mode and tier.
    letter: Option<DigestBytes>,
}

impl Write {
    pub fn live(command: &api::Command) -> Result<Option<Self>, ()> {
        let Some(id) = command.operation else { return Ok(None) };
        if !command.request.is_write() || command.request.inner_operation().is_some_and(|x| x != id)
        {
            return Err(());
        }
        let letter = match &command.request {
            api::Request::Prompt { ticket, session, text, uploads, .. } if uploads.is_empty() => {
                Some(fingerprint(&(ticket, session, text)))
            }
            _ => None,
        };
        Ok(Some(Self { id, body: fingerprint(&command.request), letter }))
    }

    pub fn mail(prompt: &api::MailPrompt) -> Option<Self> {
        let id = prompt.operation?;
        let letter = Some(fingerprint(&(&prompt.ticket, &prompt.session, &prompt.text)));
        // A withdrawn letter rerouted over the live channel is a Queue.
        let body = fingerprint(&api::Request::Prompt {
            ticket: prompt.ticket.clone(),
            session: prompt.session.clone().unwrap_or_default(),
            text: prompt.text.clone(),
            queued: true,
            tier: None,
            uploads: vec![],
        });
        Some(Self { id, body, letter })
    }
}

pub(super) struct Entry {
    write: Write,
    pub command: u64,
    pub saving: bool,
    pending: bool,
    // Only the new outcome read carries the explanation. Command receipts
    // and the sealed answer to a replayed letter keep their old shape.
    pub drop_reason: Option<&'static str>,
    aliases: VecDeque<u64>,
}

impl Entry {
    pub fn new(write: Write, command: u64, saving: bool) -> Self {
        Self {
            write,
            command,
            saving,
            pending: saving,
            drop_reason: None,
            aliases: VecDeque::new(),
        }
    }

    pub fn matches(&self, write: &Write) -> bool {
        self.write.body == write.body
    }

    pub fn owns(&self, command: u64) -> bool {
        self.command == command || self.aliases.contains(&command)
    }

    pub fn alias(&mut self, alias: u64) {
        if self.aliases.len() == RECEIPTS_KEPT {
            self.aliases.pop_front();
        }
        self.aliases.push_back(alias);
    }

    /// A letter never learns its command number. Acknowledge accepted words in the
    /// mailbox vocabulary, and let the page restore refused words.
    pub fn mailed(&self, write: &Write, control: &Control, grant: &Grant) -> Reply {
        if self.write.letter != write.letter {
            return conflict();
        }
        match control.receipt(grant.id, grant.device, self.command) {
            Reply::Delivery { status, replaced, .. }
                if matches!(status.as_str(), "queued" | "awaiting_delivery" | "submitted") =>
            {
                Reply::Delivery { status: "queued".into(), reason: None, replaced }
            }
            Reply::Delivery { status, reason, .. } if status == "rejected" => Reply::Rejected {
                message: reason.unwrap_or_else(|| "prompt was not delivered".into()),
            },
            other => other,
        }
    }
}

pub(super) type Ledger = IndexMap<Uuid, Entry>;

/// Who a write came from: another device or grant may use the same ID.
pub(super) type Origin = (DeviceId, BoardId);

impl Control {
    pub(super) fn operation(&self, from: Origin, id: &Uuid) -> Option<&Entry> {
        self.operations.get(&from)?.get(id)
    }

    pub(super) fn operation_mut(&mut self, from: Origin, id: &Uuid) -> Option<&mut Entry> {
        self.operations.get_mut(&from)?.get_mut(id)
    }

    /// `write` was made by `command`, whose receipt answers its replays.
    pub(super) fn keep_operation(
        &mut self,
        from: Origin,
        write: Write,
        command: u64,
        saving: bool,
    ) {
        let entries = self.operations.entry(from).or_default();
        entries.insert(write.id, Entry::new(write, command, saving));
    }

    /// The durable envelope answer is only admission. Read the mutable
    /// receipt instead, restricted to delivery results for this pairing.
    pub(super) fn delivery_outcome(&self, from: Origin, id: Uuid) -> Reply {
        let Some(entry) = self.operation(from, &id) else { return Reply::delivery("unknown") };
        match self.receipt(from.1, from.0, entry.command) {
            Reply::Delivery { status, reason, replaced } if status == "rejected" => {
                Reply::Delivery {
                    status,
                    reason: reason.or_else(|| {
                        Some(entry.drop_reason.unwrap_or("the agent refused the message").into())
                    }),
                    replaced,
                }
            }
            Reply::Delivery { status, reason, replaced }
                if matches!(
                    status.as_str(),
                    "queued"
                        | "awaiting_delivery"
                        | "starting"
                        | "started"
                        | "submitted"
                        | "unknown"
                ) =>
            {
                Reply::Delivery { status, reason, replaced }
            }
            Reply::Rejected { message } => {
                Reply::Delivery { status: "rejected".into(), reason: Some(message), replaced: None }
            }
            _ => Reply::delivery("unknown"),
        }
    }

    /// Replays and status polls share the original command's current receipt.
    pub(super) fn receipt(&self, grant: BoardId, device: DeviceId, command: u64) -> Reply {
        let original = self
            .operations
            .get(&(device, grant))
            .and_then(|entries| entries.values().find(|e| e.aliases.contains(&command)))
            .map_or(command, |e| e.command);
        self.receipts
            .get(&grant)
            .and_then(|r| r.get(&original))
            .cloned()
            .unwrap_or_else(|| Reply::delivery("unknown"))
    }

    /// Keep canonical receipts in the same map used by delayed completions
    /// and cancellation rollback. Reads and alias commands cost no writes.
    pub(super) fn retain_operations(&mut self, grant: BoardId, held: &mut HashSet<u64>) {
        for ((_, g), entries) in &mut self.operations {
            if *g != grant {
                continue;
            }
            // Settlement starts a full window, even after a very long wait.
            let mut finished = Vec::new();
            for (id, entry) in entries.iter_mut() {
                let pending = entry.saving || held.contains(&entry.command);
                if entry.pending && !pending {
                    finished.push(*id);
                }
                entry.pending = pending;
            }
            for id in finished {
                let index = entries.get_index_of(&id).expect("just visited");
                entries.move_index(index, entries.len() - 1);
            }
            let mut excess =
                entries.values().filter(|e| !e.pending).count().saturating_sub(RECEIPTS_KEPT);
            entries.retain(|_, e| {
                if excess > 0 && !e.pending {
                    excess -= 1;
                    return false;
                }
                true
            });
            held.extend(entries.values().map(|e| e.command));
        }
    }
}
