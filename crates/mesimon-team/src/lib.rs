//! Board sharing (T-215, v1 plan of 2026-09-12).
//!
//! The Apache half of Teams. The daemon is the Teams client: it holds the
//! device keys and every board key, seals records before they leave the
//! machine and opens the ones that arrive. The relay (a separate repository)
//! stores ciphertext and membership and never sees plaintext.
//!
//! - [`crypto`]: device keys, board keys, key wrapping and record sealing.
//! - [`invite`]: the one-time invite code a person types to join a board.
//! - [`link`]: the `LINK-` code a person types to add another of their own
//!   computers to a board's seat (T-1612).
//! - [`wire`]: the relay protocol, one newline-delimited JSON frame per
//!   request, plus the single framer both ends use.
//! - [`relay`]: the TLS client for that protocol.
pub mod crypto;
pub mod hex;
pub mod invite;
pub mod link;
#[cfg(feature = "native")]
pub mod relay;
pub mod wire;

pub mod control;
