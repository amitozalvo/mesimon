//! Main's reader and writer of a ticket's hand, frozen at `2caadfb0`: what
//! an older build sees of a file this build saved, and what is left once it
//! has saved the ticket itself.
//!
//! A copy on purpose. `Raised` here is `board.rs`'s at that commit, field
//! for field; it is never updated to follow this build.

use serde::{Deserialize, Serialize};

/// `mesimon_core::board::Raised` at `2caadfb0`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MainRaised {
    pub at: String,
    #[serde(default)]
    pub by: String,
    pub reason: String,
}

/// The part of main's `Ticket` this feature touches. Main keeps no field it
/// does not know, so every other one is gone after its save.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct MainTicket {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    raised: Option<MainRaised>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MainFile {
    #[serde(default)]
    schema_version: u32,
    ticket: MainTicket,
}

/// Main's own schema: a file stamped higher is left untouched and its
/// ticket is off main's board.
pub const MAIN_TICKET_SCHEMA: u32 = 7;

/// Main reads the file and saves it again. Returns the words of the hand
/// main showed on that first read, and the file as main left it. `lowered`:
/// main lowered the hand by one of its own roads before saving.
pub fn through_main(text: &str, lowered: bool) -> Result<(Option<String>, String), String> {
    let mut file: MainFile = toml::from_str(text).map_err(|e| e.to_string())?;
    if file.schema_version > MAIN_TICKET_SCHEMA {
        return Err(format!("schema {} is newer than main reads", file.schema_version));
    }
    let first_read = file.ticket.raised.as_ref().map(|r| r.reason.clone());
    if lowered {
        file.ticket.raised = None;
    }
    file.schema_version = MAIN_TICKET_SCHEMA;
    toml::to_string_pretty(&file).map(|saved| (first_read, saved)).map_err(|e| e.to_string())
}
