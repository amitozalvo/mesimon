//! Typed, generation-scoped input mailbox between the board writer and its
//! owned Codex relay. The daemon saves the receipt before publishing input.

use std::fs::OpenOptions;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub(super) const MAX_BYTES: u64 = 256 * 1024;

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Request {
    pub id: Uuid,
    pub session: Uuid,
    pub generation: u64,
    pub thread: String,
    pub expires: u64,
    #[serde(default)]
    pub dismissed_plan: Option<String>,
    pub action: Action,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Action {
    /// Older runtimes cannot parse this action. A runtime that can must ask the
    /// live writer at handoff, even if it read the mailbox before a revocation.
    PairedStart {
        text: String,
        plan: bool,
        expected_turn: Option<String>,
    },
    Start {
        text: String,
        #[serde(default)]
        plan: bool,
        #[serde(default)]
        expected_turn: Option<String>,
    },
    Steer {
        turn: String,
        text: String,
    },
    Shell {
        turn: Option<String>,
        command: String,
    },
    Plan,
    Answer {
        request: Uuid,
        answer: Answer,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Answer {
    Choice { label: String },
    AllowCommand,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub id: Uuid,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<RefusalCause>,
}

/// Only the relay's decision before returning an upstream frame sets this.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalCause {
    TurnEndedBeforeWrite,
    RejectedBeforeWrite,
    #[serde(other)]
    Unrecognized,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Pending,
    Deferred,
    Refused,
    Unsupported,
    Unknown,
    Started { turn: String, client_message: Uuid },
    Steered,
    ShellCompleted { item: String },
    Planning,
    Answered,
}

/// The relay refused before writing anything upstream: the words never crossed.
pub(crate) fn refused_before_write(outcome: &Outcome, cause: Option<RefusalCause>) -> bool {
    *outcome == Outcome::Refused
        && matches!(
            cause,
            Some(RefusalCause::TurnEndedBeforeWrite | RefusalCause::RejectedBeforeWrite)
        )
}

pub(crate) fn mailbox(snapshot: &Path, generation: u64) -> PathBuf {
    snapshot.with_extension(format!("{generation:x}.input"))
}

pub(super) fn read(path: &Path) -> io::Result<Option<Request>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid Codex input mailbox"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// JSON-RPC IDs share a connection, but 0 and "0" are distinct wire values.
pub(super) fn wire_id(value: &Value) -> Option<String> {
    (value.is_number() || value.is_string()).then(|| value.to_string())
}
