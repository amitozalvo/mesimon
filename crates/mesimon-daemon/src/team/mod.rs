//! Board sharing, the daemon's half (T-215 v1): the daemon is the Teams
//! client. It holds the device keys and the board keys, seals what leaves
//! and opens what arrives, and applies every remote change through the same
//! single writer everything else goes through.
//!
//! - [`device`]: the per-user identity file.
//! - [`state`]: the per-board sharing state file.
//! - [`project`]: the board as shared objects, and the digests that say
//!   which of them changed.
//! - [`sync`]: the one thread that talks to the relay. It decides nothing.
//! - [`verify`]: the seat's certificate chain (T-1612): who owns a board.
//! - [`repo_id`]: which repository a board belongs to, off the writer.
//! - [`keys`]: canonical `T-<n>` keys and the provisional `P-` key (T-1619).
//! - [`attachment_sync`]: a note's attachments as content-addressed chunks.
//!
//! The decisions live in `server/teamglue.rs`, on the writer.
pub mod attachment_sync;
pub mod device;
pub mod keys;
pub mod project;
pub mod repo_id;
pub mod seat_plane;
pub mod state;
pub mod sync;
pub mod verify;

pub mod control_io;
