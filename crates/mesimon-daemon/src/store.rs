//! Board persistence. Repo side (D12 layout, uncommitted per D34.9):
//!   .mesimon/board/columns.toml
//!   .mesimon/board/tickets/<SHORT-KEY>/ticket.toml   (ULID never in a path — D24)
//! Runtime side (D33b): sessions.json in the state dir.
//!
//! Files mesimon authors are rewritten atomically (temp + rename). mesimon never
//! round-trip-rewrites a user's file (D26) — spec.md etc. are opaque blobs.

use std::ops::Range;
use std::path::Path;

use anyhow::Result;
use mesimon_core::board::{
    AgentProvider, Board, Column, MergeInto, SessionKind, SessionRecord, Ticket, KEY_PREFIX,
};
use mesimon_core::command::Notice;
use mesimon_core::prompts::PromptSet;
use mesimon_core::tier::MachineTiers;
use serde::{Deserialize, Serialize};

use crate::paths::Paths;

pub(crate) mod imports;
pub(crate) mod proposals;

/// On-disk schema stamps (16 §6.2). Four state files, four independent
/// counters — a ticket change must not force a sessions migration. Absent is
/// read as 1; newer than ours refuses THAT file and bars writes to it.
/// v2 added the tag registry. Bumped rather than defaulted on purpose: at v1
/// an older build would read the file, ignore `tags`, and DROP the whole
/// registry on its next write. The stamp makes it refuse the file and bar its
/// writes instead — 16 §6.2's rule that a newer file is left untouched rather
/// than silently downgraded.
/// v3 (T-217) added `mcp_tools`. Bumped for the same reason once more, and
/// the reason is sharper here than it was for `tags_seeded`, which rode a
/// serde default with no bump at all: a build that drops `tags_seeded` only
/// re-offers three tags, but a build that drops `mcp_tools = false` hands
/// every agent on the board its tools back after the user took them away.
/// A consent flag may not be lost by a downgrade. `claude_md_ignored` rides
/// the same bump.
/// v4 (T-117) put the automations on the columns: every `[[columns]]` table
/// may carry `on_working`, `on_done`, `train`, `requires_merge`, `reclaim`,
/// `claude_mode`, `agent_tools`, `auto_run`, `workspace`, `collapsed`. A
/// bump for the `mcp_tools` reason: a v3 build reading the file would drop
/// `agent_tools = "read"` and `claude_mode = "plan"` on its next write and
/// every claude spawned there would get the full tier and the user's own
/// mode back — a widening. Loading a v3 file seeds the four template columns
/// with what they DID (`Board::seed_template_settings`) and stamps 4; a v4
/// file is never re-seeded, so a rule removed by hand stays removed.
/// v5 adds the project provider. Older builds must not silently drop Codex
/// selection and start a different provider on the next request.
/// v6 (T-443) adds the board's agent tiers (`[[tiers]]`) and its default
/// tier — the tags reason once more: a v5 build would read the file, ignore
/// the registry and drop it on its next write, and a board whose default
/// was a Codex tier would start Claude.
/// T-499 removed v4's `auto_run` with no bump: a file that still carries it
/// loads, the key is ignored and gone on the next write, and forgetting it
/// only narrows what a spawn gets — the reverse of the reason to bump.
/// T-543 added a column's `sleep_after_minutes` with no bump for the same
/// reason: a build that drops it only stops parking idle agents there.
/// v7 (T-735) adds a column's `requires_ticked`: a v6 build would drop it on
/// its next write, and an agent or an automove would then enter a column a
/// person closed to a ticket with an unticked summary box — a widening.
/// v8 (T-739) adds a column's `requires_pipeline`, the same widening if
/// dropped; `arrives_on` and `arrives_env` ride the same bump, though a
/// build that drops them only moves nothing.
/// v9 (T-969, round 1) adds the board's `crown_context`, on unless a person
/// turned it off: a v8 build would drop `crown_context = false` on its next
/// write, and this build back would read the crown's context read on again
/// — the `mcp_tools` reason, a person's off lost. `crown_cost` rides the
/// same bump, though dropping it only loses an opt-in. `crown_samples`
/// (T-973), on unless a person turned it off, rides v9 for `crown_context`'s
/// reason: no released build carried v9 without it.
pub const COLUMNS_SCHEMA: u32 = 9;
/// v2 added `[[notes]]`, on the columns file's reasoning: at v1 an older
/// build would read the ticket, ignore the array, and on its next
/// `save_ticket` drop every note's metadata while the files stayed behind
/// as orphans. v3 (T-74) added the snooze — `archived.until`/`needs_you`
/// and `woke_at` — for the same reason: a v2 build would drop the deadline
/// on its next save and the ticket would sleep forever. The cost is the
/// same trade: a v3 file is NOT loaded by a v2 build (a notice, and the
/// ticket is absent there until the newer build is back). v4 (T-227) added
/// `manual_merge`, the ticket's opt-out from the merge train — the
/// `mcp_tools` argument: a v3 build would drop it on its next save and the
/// train, re-armed, would merge a branch the user had taken off it.
/// v5 adds the non-toggleable execution policy. Older readers must refuse
/// the file instead of dropping the restriction and putting it on the train.
/// v6 adds import provenance, which also imposes an execution floor. A v5
/// reader must not discard its correlation or weaken a partially imported ticket.
/// v7 (T-443) adds the ticket's agent tier — the v5-provider reason: a v6
/// build would drop a Codex tier pick and start Claude on the ticket.
/// T-497 added `envelope` with no bump: a build that drops it on its next
/// save loses only the memory that files a mailed envelope once, and the
/// relay delivers again only an envelope it never saw answered. No content,
/// no restriction: the reverse of the reason to bump. Its phase 4 added
/// `[picked]` on the same reasoning: dropped, a phone's ticket is picked up
/// again the next time its page opens, a later time on the phone's ticks.
pub const TICKET_SCHEMA: u32 = 7;
/// v8 (phase 1) carries hands for the person: `[[open_hands]]` and
/// `[[closed_hands]]`. Written only while either is nonempty, so a v7 build
/// skips that ticket with its future-version notice and leaves the file
/// alone rather than dropping the asks; any other ticket stays v7.
pub const TICKET_SCHEMA_HANDS: u32 = 8;
pub const TICKET_SCHEMA_ANSWERS: u32 = 9;
/// v10 carries the helpers' marks for the crown, `[[helper_hands]]` (T-2032),
/// whatever else the ticket holds. A v9 build would drop them at its next save,
/// and with them the crown's word of the hand and the merge it holds. Written
/// only while one is up.
pub const TICKET_SCHEMA_HELPERS: u32 = 10;
/// v11 carries a hand's response that came through a connected assistant and
/// has not been confirmed with its asker (T-2066): `assistant` on the
/// response. A v10 build would drop that field at its next save and deliver
/// the words as the person's own, past a switch turned off or an assistant
/// disconnected since. Written only while such a response stands, so that
/// build skips the ticket with its future-version notice and leaves the file
/// alone. The newest this build reads.
pub const TICKET_SCHEMA_ASSISTANT: u32 = 11;
/// `tiers.toml`, the machine's agent tiers (T-443) — one file under the
/// state root that every board's daemon reads and writes. Its own counter,
/// on the same doctrine: newer than ours is left untouched and not written.
pub const MACHINE_TIERS_SCHEMA: u32 = 1;
/// v2 adds Codex session kinds, exact thread identity and observation holds.
/// Older readers must refuse before decoding an unfamiliar session kind,
/// rather than quarantine the file and forget ownership of its live panes.
pub const SESSIONS_SCHEMA: u32 = 2;

/// The stamp of a file that names agy (T-1225), and the newest this build
/// reads; a file that does not name it keeps the counter above. `agy` is a
/// provider word and a session kind no earlier build decodes, and a file a
/// build cannot decode it sets aside: on 2026-11-14 a daemon one build old
/// quarantined the machine's `tiers.toml` over one agy tier, and every board
/// read no tiers. A file stamped past an older build's counter is refused
/// there and left where it is, and a board that never names agy costs an
/// older build nothing. A counter's next bump goes past its number here and
/// retires it.
pub const COLUMNS_SCHEMA_AGY: u32 = 10;
/// An older writer would drop the person's off switch and re-enable the
/// prompt on upgrade. Only boards that turned it off need the newer stamp.
pub const COLUMNS_SCHEMA_TASK_NOTICE_OFF: u32 = 11;
/// Older writers would discard a configured tag gate.
pub const COLUMNS_SCHEMA_BLOCKED_TAGS: u32 = 12;
/// Older writers would discard the person's helper prompts (T-2032).
pub const COLUMNS_SCHEMA_HELPERS: u32 = 13;
/// [`COLUMNS_SCHEMA_AGY`], for `tiers.toml`.
pub const MACHINE_TIERS_SCHEMA_AGY: u32 = 2;
/// [`COLUMNS_SCHEMA_AGY`], for `sessions.json`.
pub const SESSIONS_SCHEMA_AGY: u32 = 3;
/// A writer unaware of the private pane would abandon its launch on restart.
const SESSIONS_SCHEMA_AGY_STARTUP: u32 = 4;
/// A build that drops a session's `role` reads a helper as the ticket's own
/// agent (T-2032). Only a file that holds a helper needs the newer stamp.
pub const SESSIONS_SCHEMA_HELPERS: u32 = 5;

/// Whether an earlier build decodes this provider's word. Exhaustive: a
/// provider added later is answered here before it compiles.
pub(crate) fn provider_is_agy(provider: AgentProvider) -> bool {
    match provider {
        AgentProvider::ClaudeCode | AgentProvider::Codex => false,
        AgentProvider::Agy => true,
    }
}

/// [`provider_is_agy`], for a session's kind.
fn kind_is_agy(kind: SessionKind) -> bool {
    match kind {
        SessionKind::Claude | SessionKind::Codex | SessionKind::Bash => false,
        SessionKind::Agy => true,
    }
}

fn tiers_name_agy(tiers: &[mesimon_core::tier::Tier]) -> bool {
    tiers.iter().any(|t| provider_is_agy(t.provider))
}

fn schema_v1() -> u32 {
    1
}

/// `ColumnsFile::mcp_tools` defaults ON — see the field.
fn default_crown_budget() -> u8 {
    mesimon_core::board::DEFAULT_CROWN_BUDGET
}

fn steers(mode: &mesimon_core::board::FollowUpMode) -> bool {
    *mode == mesimon_core::board::FollowUpMode::Steer
}

fn yes() -> bool {
    true
}

#[derive(Serialize, Deserialize, Default)]
struct ColumnsFile {
    /// MUST be first: it is a scalar and `columns` serializes as `[[columns]]`,
    /// an array of tables. Any scalar after a table is a TOML serialize error.
    #[serde(default = "schema_v1")]
    schema_version: u32,
    next_key: u64,
    #[serde(default)]
    agent_provider: AgentProvider,
    /// The crown's spawn budget (`Board::crown_budget`, T-412). A scalar,
    /// so it sits here; absent — every file before the field — means the
    /// default of three, and no bump: a build that drops it falls back to
    /// that same number, and the count it caps is in `sessions.json`.
    #[serde(default = "default_crown_budget")]
    crown_budget: u8,
    // Read only to retire the old key. Its absence gives an older writer
    // the same default authority, without changing the schema.
    #[serde(default, rename = "crown_mode", skip_serializing)]
    legacy_crown: Option<String>,
    /// Where the board's worktree branches land (`Board::merge_into`,
    /// T-810). Absent means main, every file before the field; written
    /// either way. No bump: a build before it reads every board's forge,
    /// which widens nothing an agent or a spawn gets.
    #[serde(default)]
    merge_into: MergeInto,
    /// The crown archives and restores tickets (`Board::crown_archives`,
    /// T-590). Absent means OFF — every file before the field, and every
    /// board whose person never turned it on. Written either way, so an on
    /// survives. No bump, argued against the `mcp_tools` doctrine above: an
    /// older build that drops it does not misread this file into a widening
    /// — its crown archives unconditionally because that build has no
    /// switch, whatever the file says, and refusing the file there would
    /// change nothing about its crown. Back on this build, the dropped key
    /// reads off, which only takes authority away.
    #[serde(default)]
    crown_archives: bool,
    /// The crown watches tickets it did not start (`Board::crown_watches`,
    /// T-712). Absent means ON since T-732 — a new board, and every file
    /// before the field — and it is written either way, so an off survives;
    /// a beta.4 file's written `false` stays off. No bump: a build before
    /// T-712 has no watch to hand its crown, and T-712's own build reads the
    /// written value, never the default.
    #[serde(default = "yes")]
    crown_watches: bool,
    /// The crown reads a session's context fill (`Board::crown_context`,
    /// T-969). Absent means ON, written either way, so an off survives a
    /// save here; v9 bars a v8 build's write, which would drop an off and
    /// read on again once this build is back (round 1).
    #[serde(default = "yes")]
    crown_context: bool,
    /// The crown reads a ticket's cost (`Board::crown_cost`, T-969). Absent
    /// means OFF, written either way, so an on survives; it rides v9.
    #[serde(default)]
    crown_cost: bool,
    /// The crown samples an agent it started (`Board::crown_samples`,
    /// T-973). Absent means ON, written either way, so an off survives; it
    /// rides v9, as `crown_context` does.
    #[serde(default = "yes")]
    crown_samples: bool,
    /// The crown proposes setup changes (`Board::crown_proposes`, T-1573).
    /// Absent means ON, written either way, so an off survives. No bump: a
    /// build before it has no `propose_change`, so dropping an off there
    /// widens nothing it can reach.
    #[serde(default = "yes")]
    crown_proposes: bool,
    /// Reviewed pull requests are a ticket's (`Board::reviewed_prs`,
    /// T-859). Absent means ON, written either way, so an off survives. No
    /// bump: a build before it reads every bound PR as the ticket's own,
    /// which holds a merge this build would not and widens nothing.
    #[serde(default = "yes")]
    reviewed_prs: bool,
    /// Whether the starter tags were offered (`Board::tags_seeded`). A scalar,
    /// so it sits here, before the tables. Absent on every file written
    /// before 2026-09-04, which is what makes an existing board's first load
    /// on this build the offer.
    #[serde(default)]
    tags_seeded: bool,
    /// Whether this board hands its sessions the MCP tool surface
    /// (`Board::mcp_tools`, T-217). Another scalar, so it sits up here with
    /// the others. Its default is TRUE, which is why it names a function
    /// rather than riding `bool`'s own default: a file written before this
    /// field existed means "on", not "the user turned the tools off".
    #[serde(default = "yes")]
    mcp_tools: bool,
    /// The agent-brief offer was answered "never" (`Board::claude_md_ignored`;
    /// the key keeps T-217's name so nobody is re-asked).
    #[serde(default)]
    claude_md_ignored: bool,
    /// The agent brief is on (`Board::system_prompt`, T-224). Written either
    /// way, so it cannot tell "turned off" from "never asked": since T-816
    /// the brief is on by default, and an off reads as on unless
    /// `claude_md_ignored` says a person answered (`brief_on`). No bump: an
    /// older build reads the written value.
    #[serde(default = "yes")]
    system_prompt: bool,
    /// Where an agent's `create_ticket` lands with no column named
    /// (`Board::default_column`, T-279). A scalar, so it sits here before
    /// the tables; absent — every file written before it — means the first
    /// column, the old behaviour, and a plain default with no bump: a build
    /// that drops it narrows nothing an agent gets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_column: Option<String>,
    /// The board was made by this daemon and has not been through Setup
    /// (`Board::setup_pending`, T-816). Absent means set up: every board
    /// before the field. No bump: a build that drops it opens no Setup.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    setup_pending: bool,
    /// The notice before the first ticket in a folder no worktree can be
    /// cut from was confirmed (`Board::shared_folder_seen`, T-2134). Absent
    /// means not yet. No bump: a build that drops it asks once more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    shared_folder_seen: bool,
    /// Where a ticket works when nothing else chose (`Board::workspace`,
    /// T-816). Absent means the shared checkout, every board before Setup.
    /// No bump: a build that drops it mints into the shared checkout, as
    /// it always did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workspace: Option<mesimon_core::board::WorkspaceStrategy>,
    /// The follow-up composer's default timing (`Board::follow_up_mode`).
    /// Written only when a board chose Queue, so the file holds a choice and
    /// never a default. The key was `follow_up_mode` until T-1185, always
    /// written, so its `"queue"` was the old default on every board and is
    /// not read: Steer became the default. No bump: an older build reads the
    /// key absent and opens at Queue, as it always did.
    #[serde(default, rename = "follow_ups", skip_serializing_if = "steers")]
    follow_up_mode: mesimon_core::board::FollowUpMode,
    /// The three agent-prompt templates (`Board::prompts`, T-353), one
    /// scalar each rather than one `[prompts]` table: a table here could be
    /// followed by no scalar, and `columns` and `tags` already own that
    /// ground. Absent — every file before the field, and every board that
    /// never edited one — means mesimon's own words, which are in the binary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt_rebase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt_merged: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt_background_task_notice: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    background_task_notice_off: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt_note_updated: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt_crown_wake: Option<String>,
    /// The two sentences between boards (T-733), the same way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt_board_ask: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt_board_reply: Option<String>,
    /// A connected assistant's ask as the crown reads it (T-2062).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt_assistant_ask: Option<String>,
    /// The crowned ticket (`Board::crown`, T-411), a ULID. A scalar, so it
    /// sits here before the tables; absent — every file before the field —
    /// means no crown, and a plain default with no bump: a build that drops
    /// it takes authority away from an agent, never hands any out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    crown: Option<ulid::Ulid>,
    /// A ticket here has worn the crown (`Board::had_crown`, T-2079). A
    /// scalar, before the tables. No bump: a build that drops it shows the
    /// board's *Add a crown* card once more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    had_crown: bool,
    /// The board's default agent tier (`Board::default_tier`, v6), a tier
    /// id. A scalar, so it sits here before the tables.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_tier: Option<String>,
    columns: Vec<Column>,
    /// The tag registry (v2). Another array of tables, so it may follow
    /// `columns` but must stay after every scalar.
    #[serde(default)]
    tags: Vec<mesimon_core::board::Tag>,
    /// The board's agent tiers (v6): its own and its overrides of the
    /// machine's. An array of tables, after the others.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tiers: Vec<mesimon_core::tier::Tier>,
    /// The board's helpers (`Board::helpers`, v13), an array of tables.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    helpers: Vec<mesimon_core::helper::HelperDef>,
}

/// A machine file with its stamp, the `TicketFile` shape: `tiers.toml`
/// (`MachineTiers`), `links.toml` (`Links`).
#[derive(Serialize, Deserialize)]
struct Stamped<T> {
    /// First, a scalar, for the `[[tiers]]` / `[[pairs]]` reason.
    #[serde(default = "schema_v1")]
    schema_version: u32,
    #[serde(flatten)]
    body: T,
}

/// `ticket.toml` with its schema stamp. The stamp lives here rather than on
/// `Ticket` so it stays a disk concern: off the wire, out of `mesimon-core`,
/// and out of every `Ticket { .. }` literal and rendering fixture.
#[derive(Serialize, Deserialize)]
struct TicketFile {
    /// MUST be first, and a scalar: `[archived]` is a TOML table and any
    /// scalar serialized after a table errors (`archived_table_roundtrips`).
    #[serde(default = "schema_v1")]
    schema_version: u32,
    #[serde(flatten)]
    ticket: Ticket,
}

/// `sessions.json`. The legacy shape is a bare array, which is why `load`
/// sniffs for `[` rather than reaching for `#[serde(untagged)]`.
#[derive(Serialize, Deserialize)]
struct SessionsFile {
    schema_version: u32,
    sessions: Vec<SessionRecord>,
}

/// State-dir files: argv (with `--resume <id>`), socket and transcript paths.
pub(crate) const PRIVATE: u32 = 0o600;
/// Board files inside the repo: the user's data, at the umask like any file.
pub(crate) const SHARED: u32 = 0o644;

/// `pub` for one outside caller: the TUI's per-machine `prefs.json`
/// (`mesimon-tui/src/prefs.rs`), which wants the same crash-safety and no
/// second copy of it.
pub fn write_atomic(path: &Path, content: &str, mode: u32) -> Result<()> {
    write_atomic_bytes(path, content.as_bytes(), mode)
}

pub fn write_atomic_bytes(path: &Path, content: &[u8], mode: u32) -> Result<()> {
    atomic_replace(path, content, mode, false)
}

#[cfg(test)]
thread_local! {
    /// A test that saves many thousands of times on its own thread (the
    /// hand rule's probe) skips the disk barrier, which is most of its time.
    pub(crate) static UNSYNCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn atomic_replace(path: &Path, content: &[u8], mode: u32, require_dir_sync: bool) -> Result<()> {
    #[cfg(test)]
    let barrier = !UNSYNCED.with(std::cell::Cell::get);
    #[cfg(not(test))]
    let barrier = true;
    // 13 §13.9.1: temp + fsync + rename + directory fsync. Without the fsync
    // a crash between write and rename leaves a truncated file — precisely
    // the malformed input `load` now has to quarantine, so this is the
    // cheapest way to stop manufacturing them.
    //
    // Doc 13 measured ~170 µs and said "NOT F_FULLFSYNC" — but Rust's
    // `sync_all` IS `fcntl(F_FULLFSYNC)` on macOS, and that is what this
    // costs here: ~3 ms per call against ~0.1 ms for a bare `fsync(2)`,
    // ~8 ms for the whole shape (measured 2026-09-05, T-216). A price paid
    // on every changed ticket or session file. It was not
    // the hang T-216 was (that was 53 git forks), and left as it is —
    // the barrier is what makes the rename mean something on a power loss.
    //
    // `with_extension` REPLACES the extension, so the temp is `sessions.tmp`,
    // not `sessions.json.tmp` — deliberate: `load` reads exact names and the
    // flock singleton means there is never a second writer, and it keeps the
    // temp out of any `*.json`/`*.toml` glob.
    let tmp = path.with_extension("tmp");
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        // A link of either kind at that name leads to somebody else's file:
        // the name goes, and nothing is written through it (T-2133).
        let links = |m: std::fs::Metadata| m.is_symlink() || (m.is_file() && m.nlink() > 1);
        if tmp.symlink_metadata().is_ok_and(links) {
            std::fs::remove_file(&tmp)?;
        }
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .custom_flags(libc::O_NOFOLLOW)
            .mode(mode)
            .open(&tmp)?;
        // `mode` only applies at creation; a leftover temp keeps its old bits.
        f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))?;
        std::io::Write::write_all(&mut f, content)?;
        if barrier {
            f.sync_all()?;
        }
    }
    std::fs::rename(&tmp, path)?;
    if let Some(dir) = path.parent().filter(|_| barrier) {
        // Session receipts require the rename to be durable. Other files
        // retain best-effort directory sync on filesystems that refuse it.
        let synced = std::fs::File::open(dir).and_then(|d| d.sync_all());
        if require_dir_sync {
            synced?;
        }
    }
    Ok(())
}

/// What `load` found, beyond the board itself.
pub struct Loaded {
    pub board: Board,
    /// Standing advisories: a file quarantined, a file newer than this build.
    pub notices: Vec<Notice>,
    /// Writing `columns.toml` would destroy bytes we could not read — a newer
    /// file, or a quarantine rename that failed. Nothing may persist it.
    pub columns_write_barred: bool,
    pub sessions_write_barred: bool,
    /// `sessions.json` was there and could not be read, moved aside or not:
    /// a session missing from the board is not one that is gone (T-2032).
    pub sessions_unread: bool,
}

/// A versioned state file's text read as `T`. `Err((Some(v), _))` is a file
/// from a NEWER mesimon: valid bytes this build must refuse rather than
/// guess at. `Err((None, why))` is genuinely unparseable.
pub fn parse_versioned<T: serde::de::DeserializeOwned>(
    text: &str,
    schema: u32,
) -> std::result::Result<T, (Option<u32>, String)> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| (None, e.to_string()))?;
    let found = v.get("schema_version").and_then(|s| s.as_u64()).unwrap_or(1) as u32;
    if found > schema {
        return Err((Some(found), format!("schema {found}")));
    }
    serde_json::from_value::<T>(v).map_err(|e| (None, e.to_string()))
}

/// The startup contract every versioned state file in the state dir keeps:
/// the file (`None` when missing or refused), any notices, and whether
/// writes are barred. A newer build's bytes are left untouched with writes
/// barred; an unparseable file is quarantined rather than clobbered, and
/// barred only when it could not be moved. `what` names the contents in the
/// notices (`queued asks`); `set_aside_tail` follows the quarantine's
/// sentence.
pub fn load_versioned<T: serde::de::DeserializeOwned>(
    f: &Path,
    schema: u32,
    what: &str,
    set_aside_tail: &str,
) -> (Option<T>, Vec<Notice>, bool) {
    let mut notices = Vec::new();
    if !f.is_file() {
        return (None, notices, false);
    }
    let text = match std::fs::read_to_string(f) {
        Ok(t) => t,
        Err(e) => {
            notices.push(
                Notice::new("quarantined", format!("{what} could not be opened — not written to"))
                    .with_reason(mesimon_core::warning::WRITE_BARRED)
                    .with_path(f.display())
                    .with_detail(e.to_string()),
            );
            return (None, notices, true);
        }
    };
    let name =
        |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let detail = match parse_versioned(&text, schema) {
        Ok(file) => return (Some(file), notices, false),
        Err((Some(found), _)) => {
            notices.push(
                Notice::new(
                    "future_version",
                    format!(
                        "{} was written by a newer mesimon (schema {found}, this build reads \
                         {schema}) — left untouched and not written to",
                        name(f)
                    ),
                )
                .with_path(f.display()),
            );
            return (None, notices, true);
        }
        Err((None, detail)) => detail,
    };
    let moved = quarantine(f);
    notices.push(
        Notice::new(
            "quarantined",
            match &moved {
                Some(dest) => format!(
                    "{what} could not be read — the file was set aside as {}{set_aside_tail}",
                    name(dest)
                ),
                None => format!("{what} could not be read — not written to"),
            },
        )
        .with_reason(aside_reason(moved.is_some()))
        .with_path(f.display())
        .with_detail(detail),
    );
    (None, notices, moved.is_none())
}

/// Move a file mesimon cannot read out of the way, preserving every byte.
///
/// Rename, not copy: a copy leaves the bad bytes at the canonical path, so the
/// next start quarantines them again, and the first save overwrites the
/// original anyway — the silent loss this exists to prevent. Same directory,
/// so the rename is intra-filesystem and can never fail EXDEV (`.mesimon/` may
/// live on a different device from `~/.local/state`). Epoch-millis suffix:
/// repeated failures never collide and the listing sorts by when it happened.
/// The version is deliberately NOT in the name — the version is often exactly
/// what could not be read.
pub fn quarantine(path: &Path) -> Option<std::path::PathBuf> {
    let ms = mesimon_core::clock::now_ms();
    let stem = path.file_name()?.to_string_lossy().into_owned();
    // Millisecond resolution is not enough on its own: two files quarantined
    // in the same millisecond would land on one name and the second rename
    // would DESTROY the first's bytes — the exact loss this function exists
    // to prevent. Probe for a free name (the flock singleton means there is
    // never a second writer racing us).
    let mut dest = path.with_file_name(format!("{stem}.quarantine-{ms}"));
    for n in 1..1000 {
        if !dest.exists() {
            break;
        }
        dest = path.with_file_name(format!("{stem}.quarantine-{ms}-{n}"));
    }
    if dest.exists() {
        return None; // pathological; the caller bars writes rather than clobber
    }
    std::fs::rename(path, &dest).ok().map(|_| dest)
}

/// 16 §6.2's `KT-C002`: `<<<<<<< ` at column 0 is an unresolved merge conflict
/// and says so — never a TOML syntax error pointing at line 43. `.mesimon/` is
/// git-excluded, but a board can still arrive through a copied checkout. Seven
/// signs or more, then a space or the line's end: `conflict-marker-size` in
/// `.gitattributes` widens them.
fn conflict_marker_line(text: &str) -> Option<usize> {
    let marks = |line: &str| {
        ['<', '>'].into_iter().any(|sign| {
            let rest = line.trim_start_matches(sign);
            line.len() - rest.len() >= 7 && (rest.is_empty() || rest.starts_with(' '))
        })
    };
    text.lines().position(marks).map(|i| i + 1)
}

/// v3 → v4 (T-117) on a board read at stamp `found`: the template columns
/// get the rules they had as literals, and no column a destructive opt-in
/// it never had. Whether the template rules changed the board.
fn migrate_pre_v4(b: &mut Board, found: u32) -> bool {
    if found >= 4 {
        return false;
    }
    let seeded = b.seed_template_settings();
    // Migration restores historical rules, never a new destructive opt-in.
    for column in &mut b.columns {
        column.settings.free_worktree = false;
    }
    seeded
}

/// How `columns.toml` is read past the daemon's own load: an import's
/// source and the proposal preflight.
const COLUMNS_READ: Bounded = Bounded {
    max: STRUCTURE_READ_MAX_BYTES,
    not_regular: "columns.toml is not a regular file",
    too_big: "columns.toml is past its size limit",
};

/// What to do with a file whose stamp we managed to read.
enum Verdict {
    /// Version equals ours, or is absent (16 §6.2: "absent -> treat as 1").
    Load,
    /// Newer than this build. 16 §6.2: refuse THAT file, do not guess. The
    /// bytes are valid — leave them alone and bar writes, or the next save
    /// silently downgrades a file written by a newer mesimon.
    Newer(u32),
}

fn verdict(found: u32, ours: u32) -> Verdict {
    // Older loads: every field defaults, and the one migration that has to
    // DO something — columns v3 → v4 — is `load_columns`'s, keyed on the
    // stamp it found (16 §6.2).
    if found > ours {
        Verdict::Newer(found)
    } else {
        Verdict::Load
    }
}

fn future_notice(path: &Path, found: u32, ours: u32) -> Notice {
    Notice::new(
        "future_version",
        format!(
            "{} was written by a newer mesimon (schema {found}, this build reads {ours}) — \
             left untouched and not written to",
            short_name(path)
        ),
    )
    .with_path(path.display())
}

fn quarantine_notice(path: &Path, moved: Option<&Path>, detail: String) -> Notice {
    let text = match moved {
        Some(m) => format!(
            "{} could not be read — kept as {} and started from a default",
            short_name(path),
            short_name(m)
        ),
        None => format!(
            "{} could not be read, and could not be moved aside — not written to",
            short_name(path)
        ),
    };
    Notice::new("quarantined", text)
        .with_reason(aside_reason(moved.is_some()))
        .with_path(path.display())
        .with_detail(detail)
}

/// The warnings table's reason for a file that could not be read (T-2177):
/// one set aside and replaced is done with; one left where it is bars its
/// writes, and says so until it opens.
fn aside_reason(moved: bool) -> &'static str {
    if moved {
        ""
    } else {
        mesimon_core::warning::WRITE_BARRED
    }
}

/// The last two path components — enough to identify the file in one line of
/// board chrome without spilling the user's home directory into it.
fn short_name(p: &Path) -> String {
    let mut it = p.components().rev().take(2).collect::<Vec<_>>();
    it.reverse();
    it.iter().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

/// After a lost `columns.toml`, `next_key` is gone — and `mint_ticket` derives
/// `short_key` from it while `save_ticket` does `create_dir_all` over the
/// result. Starting from 0 means the next ticket mints `T-1` and overwrites an
/// existing `T-1/ticket.toml`. Recover a floor from what is on disk, counting
/// directories whose `ticket.toml` we could NOT parse: those keys are taken
/// too, and reusing one is exactly the data loss being prevented.
fn recover_next_key(tickets_dir: &Path, parsed: &[Ticket]) -> u64 {
    let from_dirs = std::fs::read_dir(tickets_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            e.file_name().to_string_lossy().strip_prefix(KEY_PREFIX)?.parse::<u64>().ok()
        })
        .max()
        .unwrap_or(0);
    let from_parsed = parsed
        .iter()
        .filter_map(|t| t.short_key.strip_prefix(KEY_PREFIX)?.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    from_dirs.max(from_parsed)
}

/// A ticket whose column vanished with `columns.toml` would be invisible:
/// `column_tickets` matches by name, and v0.1 has no `Unfiled` (13:427). Put
/// the column back so the work stays on the board.
fn readd_missing_columns(board: &mut Board) {
    let missing: Vec<String> = {
        let mut seen: Vec<String> = board.columns.iter().map(|c| c.name.clone()).collect();
        let mut out = Vec::new();
        for t in &board.tickets {
            if !seen.iter().any(|n| n == &t.column) {
                seen.push(t.column.clone());
                out.push(t.column.clone());
            }
        }
        out
    };
    let mut prev = board.sorted_columns().last().map(|c| c.order.clone()).unwrap_or_default();
    for name in missing {
        let order = mesimon_core::fracindex::between(&prev, "");
        board.columns.push(Column::new(name, order.clone()));
        prev = order;
    }
}

enum ColumnsMigration {
    SeedTemplate,
    RetireCrownSetting { notify: bool },
}

/// Why `columns.toml` is not a board this build reads.
enum ColumnsFault {
    Conflict(usize),
    Newer(u32),
    Toml(toml::de::Error),
}

/// `columns.toml` and the stamp it was found at. Every reader comes through
/// here: the markers are looked for before the parse, since a conflict git
/// leaves wholly inside a multi-line prompt is still TOML (T-2039).
fn parse_columns(text: &str) -> Result<(ColumnsFile, u32), ColumnsFault> {
    if let Some(line) = conflict_marker_line(text) {
        return Err(ColumnsFault::Conflict(line));
    }
    // Pass 1 keeps the parser's span for the common case (a truncated
    // write, a hand-edit typo); pass 2 keeps the field path for a shape
    // error. One from_str into an untagged enum would erase both.
    let v = toml::from_str::<toml::Value>(text).map_err(ColumnsFault::Toml)?;
    let found = v.get("schema_version").and_then(|s| s.as_integer()).unwrap_or(1) as u32;
    if let Verdict::Newer(n) = verdict(found, COLUMNS_SCHEMA_HELPERS) {
        return Err(ColumnsFault::Newer(n));
    }
    Ok((v.try_into().map_err(ColumnsFault::Toml)?, found))
}

/// Load `columns.toml`. Returns the board skeleton, whether writes to that
/// file are barred, whether the on-disk state was lost (so `next_key` must
/// be recovered from the ticket directories), and which migration, if any,
/// needs a write on this load.
fn load_columns(
    cols_path: &Path,
    notices: &mut Vec<Notice>,
) -> (Board, bool, bool, Option<ColumnsMigration>) {
    let defaults = || Board::with_default_columns();
    if !cols_path.is_file() {
        // A fresh repo; the caller writes it out. Its person meets Setup
        // first (T-816); a quarantined board below does not.
        let fresh = Board { setup_pending: true, ..defaults() };
        return (fresh, false, false, None);
    }
    let text = match std::fs::read_to_string(cols_path) {
        Ok(t) => t,
        Err(e) => {
            // Unreadable is not unparseable: leave it and bar writes.
            notices.push(
                Notice::new(
                    "quarantined",
                    format!("{} could not be opened", short_name(cols_path)),
                )
                .with_reason(mesimon_core::warning::WRITE_BARRED)
                .with_path(cols_path.display())
                .with_detail(e.to_string()),
            );
            return (defaults(), true, true, None);
        }
    };

    let detail = match parse_columns(&text) {
        Ok((cf, found)) => {
            let legacy = cf.legacy_crown.as_deref().map(|value| {
                ColumnsMigration::RetireCrownSetting { notify: value == "supervised" }
            });
            let mut b = board_of(cf);
            let migration = migrate_pre_v4(&mut b, found).then_some(ColumnsMigration::SeedTemplate);
            return (b, false, false, legacy.or(migration));
        }
        Err(ColumnsFault::Newer(n)) => {
            notices.push(future_notice(cols_path, n, COLUMNS_SCHEMA_HELPERS));
            return (defaults(), true, true, None);
        }
        Err(ColumnsFault::Conflict(line)) => format!("unresolved merge conflict at line {line}"),
        Err(ColumnsFault::Toml(e)) => e.to_string(),
    };

    let moved = quarantine(cols_path);
    let barred = moved.is_none(); // could not move it: never write over it
    notices.push(quarantine_notice(cols_path, moved.as_deref(), detail));
    (defaults(), barred, true, None)
}

/// Load one `ticket.toml`. `None` excludes just that ticket from the board
/// (13 §13.10.3) — the others are untouched. A ticket absent from
/// `board.tickets` is never passed to `save_ticket`, so it is self-barring.
fn load_ticket(tp: &Path, notices: &mut Vec<Notice>) -> Option<Ticket> {
    let text = std::fs::read_to_string(tp).ok()?;
    // The file is parsed before it is scanned (T-1884): a hand's words may
    // quote a merge, written inside a multi-line string at column zero, and
    // a conflict git left in the file never parses.
    let fault = {
        match toml::from_str::<toml::Value>(&text) {
            Err(e) => match conflict_marker_line(&text) {
                Some(line) => format!("unresolved merge conflict at line {line}"),
                None => e.to_string(),
            },
            Ok(v) => {
                let found = v.get("schema_version").and_then(|s| s.as_integer()).unwrap_or(1);
                match verdict(found as u32, TICKET_SCHEMA_ASSISTANT) {
                    Verdict::Newer(n) => {
                        notices.push(future_notice(tp, n, TICKET_SCHEMA_ASSISTANT));
                        return None;
                    }
                    Verdict::Load => match v.try_into::<TicketFile>() {
                        Ok(tf) => return Some(tf.ticket),
                        Err(e) => e.to_string(),
                    },
                }
            }
        }
    };
    let moved = quarantine(tp);
    notices.push(quarantine_notice(tp, moved.as_deref(), fault));
    None
}

/// Load `sessions.json`. Returns the records, whether writes are barred, and
/// whether a file was there that could not be read.
fn load_sessions(sf: &Path, notices: &mut Vec<Notice>) -> (Vec<SessionRecord>, bool, bool) {
    if !sf.is_file() {
        return (Vec::new(), false, sf.exists());
    }
    let text = match std::fs::read_to_string(sf) {
        Ok(t) => t,
        Err(e) => {
            notices.push(
                Notice::new("quarantined", format!("{} could not be opened", short_name(sf)))
                    .with_reason(mesimon_core::warning::WRITE_BARRED)
                    .with_path(sf.display())
                    .with_detail(e.to_string()),
            );
            return (Vec::new(), true, true);
        }
    };

    let fault = match serde_json::from_str::<serde_json::Value>(&text) {
        // Pass 1: a syntax error here carries "line N column M".
        Err(e) => e.to_string(),
        Ok(v) => {
            // Shape sniff, not `#[serde(untagged)]`: untagged collapses every
            // failure into "did not match any variant", losing the line and
            // column 13 §13.10.3 requires. A legacy file is a bare array.
            if v.is_array() {
                match serde_json::from_value::<Vec<SessionRecord>>(v) {
                    Ok(recs) => return (recs, false, false),
                    Err(e) => e.to_string(),
                }
            } else {
                let found = v.get("schema_version").and_then(|s| s.as_u64()).unwrap_or(1) as u32;
                match verdict(found, SESSIONS_SCHEMA_HELPERS) {
                    Verdict::Newer(n) => {
                        notices.push(future_notice(sf, n, SESSIONS_SCHEMA_HELPERS));
                        return (Vec::new(), true, true);
                    }
                    Verdict::Load => match serde_json::from_value::<SessionsFile>(v) {
                        Ok(f) => return (f.sessions, false, false),
                        Err(e) => e.to_string(),
                    },
                }
            }
        }
    };

    let moved = quarantine(sf);
    let barred = moved.is_none();
    // Sessions are re-derivable: the panes are still on the tmux server.
    notices.push(
        quarantine_notice(sf, moved.as_deref(), fault)
            .with_detail("live panes survive on the tmux server; mesimon re-adopts what it can"),
    );
    (Vec::new(), barred, true)
}

/// Whether a board with no tags is given the starters at load.
/// `MESIMON_NO_TAG_SEED=1` is a test seam: the e2es that build a vocabulary
/// from nothing set it, so their registry starts empty.
fn seed_tags_wanted() -> bool {
    std::env::var_os("MESIMON_NO_TAG_SEED").is_none()
}

/// Load the board. A parse failure is a NOTICE, never an error: the daemon
/// must come up. `Err` is reserved for genuine environment faults.
pub fn load(paths: &Paths) -> Result<Loaded> {
    load_with(paths, seed_tags_wanted())
}

/// `load`, with the starter-tag offer decided by the caller (the tests, so
/// none of them has to touch the process environment).
pub fn load_with(paths: &Paths, seed_tags: bool) -> Result<Loaded> {
    let mut notices = Vec::new();
    let cols_path = paths.board_dir.join("board/columns.toml");
    let fresh = !cols_path.is_file();
    let (mut board, mut columns_write_barred, columns_lost, migration) =
        load_columns(&cols_path, &mut notices);

    let tickets_dir = tickets_dir(paths);
    if tickets_dir.is_dir() {
        for entry in std::fs::read_dir(&tickets_dir)? {
            let entry = entry?;
            let mut dir = entry.path();
            if entry.file_name().to_string_lossy().starts_with(REKEY_PREFIX) {
                match finish_rekey(&dir, &tickets_dir, &mut notices) {
                    Some(landed) => dir = landed,
                    None => continue,
                }
            }
            let tp = dir.join("ticket.toml");
            if tp.is_file() {
                if let Some(t) = load_ticket(&tp, &mut notices) {
                    board.tickets.push(t);
                }
            }
        }
    }

    // A v7 `[raised]` is a hand for the person (phase 1). With a crown on
    // the board the daemon decides after its ledger is back, since a worker
    // the crown claims keeps main's single mark.
    if board.crown_holder().is_none() {
        for t in &mut board.tickets {
            t.adopt_legacy_hand();
        }
    }

    if columns_lost {
        board.next_key = recover_next_key(&tickets_dir, &board.tickets);
        readd_missing_columns(&mut board);
    }
    // The starter offer: a board that never had a tag gets `STARTER_TAGS`
    // once, and a board with a vocabulary of its own is stamped as needing
    // none. Never onto a barred file — the stamp would be lost with the
    // write, and a quarantined board is not the moment to add to it.
    let seeded = seed_tags && !columns_write_barred && board.seed_starter_tags();
    // On a change in authority the old key is our retry marker. Even a
    // starter-tag write must wait for open_activity to record the notice.
    if let Some(ColumnsMigration::RetireCrownSetting { notify }) = migration {
        if notify {
            let text = if board.crown_holder().is_some() {
                mesimon_core::command::CROWN_UPGRADE_TEXT
            } else {
                mesimon_core::command::CROWN_UPGRADE_UNCROWNED
            };
            notices.push(Notice::new(mesimon_core::command::CROWN_UPGRADE, text));
        } else {
            columns_write_barred = save_upgrade(paths, &board, &mut notices).is_err();
        }
    } else if (fresh || columns_lost || seeded || migration.is_some()) && !columns_write_barred {
        save_columns(paths, &board)?;
    }

    let (mut sessions, sessions_write_barred, sessions_unread) =
        load_sessions(&paths.sessions_file(), &mut notices);
    for seat in &mut sessions {
        use mesimon_core::board::{Confidence, SessionState};
        if seat.plan_routed.is_none() {
            // Before this bit, a qualified plan had already consumed its edge.
            seat.plan_routed = Some(
                (seat.on_plan_dialog()
                    && matches!(seat.confidence, Confidence::High | Confidence::Medium))
                    || seat.agy_parked_review.is_some()
                    || (seat.kind == SessionKind::Agy
                        && seat.agy_review_count > 0
                        && matches!(seat.state, SessionState::Unknown { .. })),
            );
        }
    }
    for seat in sessions.iter_mut().filter(|s| s.kind == SessionKind::Agy) {
        // A parked review waits for its own wake alone (T-1593).
        use mesimon_core::board::SessionState;
        if !matches!(seat.state, SessionState::Sleeping | SessionState::Spawning) {
            seat.agy_parked_review = None;
        }
        // A seat that died with the last daemon holds no tray; a live or
        // parked one keeps its conversation's (T-1640).
        if !seat.state.has_pane() && seat.state != SessionState::Sleeping {
            seat.agy_tray.clear();
            seat.agy_tray_since = 0;
        }
        if seat.on_plan_dialog() && seat.agy_review_count == 0 {
            seat.agy_plan_request = None;
            seat.agy_review_count = 1;
        } else if !seat.on_plan_dialog() || seat.agy_review_count != 1 {
            seat.agy_plan_request = None;
        }
        crate::agents::agy::repair_saved_transcript(seat);
    }
    board.sessions = sessions.into();

    Ok(Loaded { board, notices, columns_write_barred, sessions_write_barred, sessions_unread })
}

/// Open the daemon's log after the fallible startup work. board_detail
/// buffers its line, so flush it before retiring the only retry marker.
pub(crate) fn open_activity(
    paths: &Paths,
    board: &Board,
    notices: &mut Vec<Notice>,
    columns_write_barred: &mut bool,
) -> Result<crate::feed::FeedWriter> {
    let mut feed = crate::feed::FeedWriter::open(&paths.activity_log())?;
    if let Some(n) = notices.iter().find(|n| n.kind == mesimon_core::command::CROWN_UPGRADE) {
        feed.board_detail("daemon", &n.kind, "notice", &n.text);
        feed.flush()?;
        if !*columns_write_barred {
            *columns_write_barred = save_upgrade(paths, board, notices).is_err();
        }
    }
    Ok(feed)
}

/// Leave the old file intact on failure. The board remains usable, but
/// further column writes must wait for the next startup to retry.
fn save_upgrade(paths: &Paths, board: &Board, notices: &mut Vec<Notice>) -> Result<()> {
    save_columns(paths, board).inspect_err(|error| {
        notices.push(
            Notice::new("columns_barred", "Could not save the board upgrade. Restart to retry.")
                .with_path(columns_file(paths).display())
                .with_detail(error.to_string()),
        );
    })
}

/// Everything `doctor` reads off `columns.toml`, from ONE parse (T-247): the
/// board's switches, the agent prompts, the default column and the columns
/// themselves. An unreadable file answers the shipped defaults, each in its
/// safe direction — the tools ON (doctor reporting "off" for a repo that
/// never said so would be worse than saying nothing), the brief OFF
/// (reporting a system-prompt line on for a repo that never asked for one
/// would be the worse mistake), mesimon's own prompt words, no default
/// column, and no columns at all: doctor never creates a board.
///
/// `load` is not an option for this: it seeds the starter tags and writes
/// `columns.toml` out for a repo that has none, and `mesimon doctor` runs
/// against arbitrary directories and may not create a board to answer a
/// question about one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnsScalars {
    pub agent_provider: AgentProvider,
    /// `Board::default_tier` and `Board::tiers` (T-443): the board's layer.
    pub default_tier: Option<String>,
    pub tiers: Vec<mesimon_core::tier::Tier>,
    /// `Board::crown_budget` (T-412).
    pub crown_budget: u8,
    pub legacy_crown_setting: bool,
    /// `Board::merge_into` (T-810).
    pub merge_into: MergeInto,
    /// `Board::crown_archives` (T-590).
    pub crown_archives: bool,
    /// `Board::crown_watches` (T-712).
    pub crown_watches: bool,
    /// `Board::crown_context` and `Board::crown_cost` (T-969).
    pub crown_context: bool,
    pub crown_cost: bool,
    /// `Board::crown_samples` (T-973).
    pub crown_samples: bool,
    /// `Board::crown_proposes` (T-1573).
    pub crown_proposes: bool,
    /// `Board::reviewed_prs` (T-859).
    pub reviewed_prs: bool,
    /// `Board::mcp_tools` (T-217).
    pub mcp_tools: bool,
    /// `Board::system_prompt` (T-224).
    pub system_prompt: bool,
    /// `Board::default_column` (T-279): the chosen name while the file still
    /// lists that column, else `None`, which doctor reads as the first
    /// column — the daemon's own `landing_column` answer, so the two agree.
    pub default_column: Option<String>,
    /// `Board::prompts` (T-353).
    pub prompts: PromptSet,
    /// The columns in board order (T-117), `None` where there is no board to
    /// speak of. A v3 file answers with the template rules the daemon would
    /// seed, so doctor and the board agree.
    pub columns: Option<Vec<Column>>,
}

impl Default for ColumnsScalars {
    fn default() -> Self {
        Self {
            agent_provider: AgentProvider::default(),
            default_tier: None,
            tiers: Vec::new(),
            crown_budget: mesimon_core::board::DEFAULT_CROWN_BUDGET,
            legacy_crown_setting: false,
            merge_into: MergeInto::default(),
            crown_archives: false,
            crown_watches: true,
            crown_context: true,
            crown_cost: false,
            crown_samples: true,
            crown_proposes: true,
            reviewed_prs: true,
            mcp_tools: true,
            system_prompt: true,
            default_column: None,
            prompts: PromptSet::default(),
            columns: None,
        }
    }
}

/// The brief is on unless a person turned it off or put the offer away
/// (T-816): both stamp `claude_md_ignored`, and an off without it is a board
/// from before the brief was on by default.
fn brief_on(cf: &ColumnsFile) -> bool {
    cf.system_prompt || !cf.claude_md_ignored
}

/// The board `columns.toml` describes: every field it holds, and nothing
/// of the tickets or sessions beside it.
fn board_of(cf: ColumnsFile) -> Board {
    let brief = brief_on(&cf);
    Board {
        columns: cf.columns,
        next_key: cf.next_key,
        agent_provider: cf.agent_provider,
        crown_budget: cf.crown_budget,
        merge_into: cf.merge_into,
        crown_archives: cf.crown_archives,
        crown_watches: cf.crown_watches,
        crown_context: cf.crown_context,
        crown_cost: cf.crown_cost,
        crown_samples: cf.crown_samples,
        crown_proposes: cf.crown_proposes,
        reviewed_prs: cf.reviewed_prs,
        tags: cf.tags,
        tags_seeded: cf.tags_seeded,
        mcp_tools: cf.mcp_tools,
        claude_md_ignored: cf.claude_md_ignored,
        system_prompt: brief,
        default_column: cf.default_column,
        setup_pending: cf.setup_pending,
        shared_folder_seen: cf.shared_folder_seen,
        workspace: cf.workspace,
        follow_up_mode: cf.follow_up_mode,
        prompts: PromptSet {
            rebase: cf.prompt_rebase,
            merged: cf.prompt_merged,
            background_task_notice: cf.prompt_background_task_notice,
            background_task_notice_off: cf.background_task_notice_off,
            note_updated: cf.prompt_note_updated,
            crown_wake: cf.prompt_crown_wake,
            board_ask: cf.prompt_board_ask,
            board_reply: cf.prompt_board_reply,
            assistant_ask: cf.prompt_assistant_ask,
        },
        crown: cf.crown,
        had_crown: cf.had_crown || cf.crown.is_some(),
        tiers: cf.tiers,
        default_tier: cf.default_tier,
        helpers: cf.helpers,
        ..Default::default()
    }
}

/// The most of another board's `columns.toml` an import reads (T-1532):
/// a board's file is a few KiB, and this is headroom, not a format.
pub const STRUCTURE_READ_MAX_BYTES: u64 = 1 << 20;

/// Another board's structure (T-1532), read from its repository's folder
/// for an import: its `columns.toml` alone, through the loader's own
/// checks, with a file from before v4 given its template rules as a load
/// would. The folder is the one the person chose; under it each step is
/// opened without following a link, the file must be a regular one, it is
/// opened without waiting on a pipe, and at most
/// [`STRUCTURE_READ_MAX_BYTES`] are read (round 1, B3). Read only: a file
/// this build cannot read is refused in words and left exactly as it is,
/// never quarantined, and nothing of the source is ever written. No ticket
/// file is opened.
pub fn read_structure(folder: &Path) -> Result<Board, String> {
    let name = mesimon_core::boardlink::board_name(&folder.to_string_lossy());
    let text = read_structure_text(folder).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("{name} has no board yet"),
        _ => format!("{name}'s board could not be read: {e}"),
    })?;
    let (cf, found) = parse_columns(&text).map_err(|fault| match fault {
        ColumnsFault::Conflict(line) => {
            format!("{name}'s board has an unresolved merge conflict at line {line}")
        }
        ColumnsFault::Newer(_) => format!("{name}'s board was written by a newer mesimon"),
        ColumnsFault::Toml(e) => format!("{name}'s board could not be read: {}", e.message()),
    })?;
    let mut b = board_of(cf);
    migrate_pre_v4(&mut b, found);
    Ok(b)
}

/// `<folder>/.mesimon/board/columns.toml`'s text, read as `read_structure`
/// says.
fn read_structure_text(folder: &Path) -> std::io::Result<String> {
    let bytes = COLUMNS_READ.read(folder, &[".mesimon", "board"], "columns.toml")?;
    String::from_utf8(bytes).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// A file read under a directory without following a link anywhere on the
/// way, opened without waiting on a pipe, refused unless regular, and at
/// most `max` bytes, each refusal in its own words.
pub(crate) struct Bounded {
    pub max: u64,
    pub not_regular: &'static str,
    pub too_big: &'static str,
}

impl Bounded {
    /// `root/<segments…>/name`'s bytes.
    pub(crate) fn read(
        &self,
        root: &Path,
        segments: &[&str],
        name: &str,
    ) -> std::io::Result<Vec<u8>> {
        use rustix::fs::{open, openat, Mode, OFlags};
        use std::io::{Error, ErrorKind, Read};
        let flags =
            OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC).union(OFlags::NONBLOCK);
        let dir_flags = flags | OFlags::DIRECTORY;
        let mut dir = open(root, dir_flags, Mode::empty()).map_err(Error::from)?;
        for segment in segments {
            dir = openat(&dir, *segment, dir_flags, Mode::empty()).map_err(Error::from)?;
        }
        let file =
            std::fs::File::from(openat(&dir, name, flags, Mode::empty()).map_err(Error::from)?);
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(Error::new(ErrorKind::InvalidInput, self.not_regular));
        }
        if meta.len() > self.max {
            return Err(Error::new(ErrorKind::InvalidData, self.too_big));
        }
        let mut bytes = Vec::new();
        file.take(self.max + 1).read_to_end(&mut bytes)?;
        // The file may have grown between the stat and the read.
        if bytes.len() as u64 > self.max {
            return Err(Error::new(ErrorKind::InvalidData, self.too_big));
        }
        Ok(bytes)
    }
}

/// The source of an import, by the folder a client named (T-1532): the
/// folder canonicalised (the person's choice, links in it resolved), never
/// this board's own (`me`), named by its directory, read by
/// `read_structure`.
pub fn read_source(folder: &str, me: &Path) -> mesimon_core::structure::SourceRead {
    let path = std::fs::canonicalize(folder).map_err(|_| {
        format!("{} is not a folder on this machine", mesimon_core::text::scrub_text(folder))
    })?;
    if path == me {
        return Err("that is this board".into());
    }
    let name = mesimon_core::boardlink::board_name(&path.to_string_lossy());
    let board = read_structure(&path)?;
    Ok(mesimon_core::structure::Source { name, board })
}

pub fn read_columns_scalars(paths: &Paths) -> ColumnsScalars {
    let Some(cf) = read_columns_file(paths) else {
        return ColumnsScalars::default();
    };
    let brief = brief_on(&cf);
    let default_column =
        cf.default_column.filter(|name| cf.columns.iter().any(|c| &c.name == name));
    let prompts = PromptSet {
        rebase: cf.prompt_rebase,
        merged: cf.prompt_merged,
        background_task_notice: cf.prompt_background_task_notice,
        background_task_notice_off: cf.background_task_notice_off,
        note_updated: cf.prompt_note_updated,
        crown_wake: cf.prompt_crown_wake,
        board_ask: cf.prompt_board_ask,
        board_reply: cf.prompt_board_reply,
        assistant_ask: cf.prompt_assistant_ask,
    };
    let mut b = Board { columns: cf.columns, ..Default::default() };
    if cf.schema_version < 4 {
        b.seed_template_settings();
    }
    ColumnsScalars {
        agent_provider: cf.agent_provider,
        default_tier: cf.default_tier,
        tiers: cf.tiers,
        crown_budget: cf.crown_budget,
        legacy_crown_setting: cf.legacy_crown.is_some(),
        merge_into: cf.merge_into,
        crown_archives: cf.crown_archives,
        crown_watches: cf.crown_watches,
        crown_context: cf.crown_context,
        crown_cost: cf.crown_cost,
        crown_samples: cf.crown_samples,
        crown_proposes: cf.crown_proposes,
        reviewed_prs: cf.reviewed_prs,
        mcp_tools: cf.mcp_tools,
        system_prompt: brief,
        default_column,
        prompts,
        columns: Some(b.sorted_columns().into_iter().cloned().collect()),
    }
}

/// `columns.toml` parsed, or `None` where it is missing or unreadable —
/// `read_columns_scalars` decides what that answers.
fn read_columns_file(paths: &Paths) -> Option<ColumnsFile> {
    let text = std::fs::read_to_string(paths.board_dir.join("board/columns.toml")).ok()?;
    toml::from_str::<ColumnsFile>(&text).ok()
}

pub fn save_columns(paths: &Paths, board: &Board) -> Result<()> {
    write_atomic(&columns_file(paths), &columns_text(board)?, SHARED)
}

/// `columns.toml` written only when its text differs from `written`, the
/// text this daemon last wrote there.
pub fn save_columns_if_changed(paths: &Paths, board: &Board, written: &mut String) -> Result<()> {
    write_if_changed(&columns_file(paths), columns_text(board)?, SHARED, written)
}

/// Check `<board_dir>/board/columns.toml` via bounded `NOFOLLOW` before a
/// proposal Apply or Undo writes column/structure state (T-1755). Never adopts
/// disk edits into `board`: if `columns.toml` is unreadable, malformed, from a
/// newer schema, or drifted from what this daemon loaded (when `written` is
/// empty) or last wrote (`written`), returns plain refusal words so `preflight`
/// preserves the on-disk file until a restart.
pub(crate) fn check_columns_on_disk(
    paths: &Paths,
    board: &Board,
    written: &str,
) -> std::result::Result<(), String> {
    let drift_msg =
        "columns.toml changed on disk since this daemon started — restart mesimon before applying column changes";
    let bytes = match COLUMNS_READ.read(&paths.board_dir, &["board"], "columns.toml") {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if !written.is_empty() {
                return Err(drift_msg.into());
            }
            return Ok(());
        }
        Err(e) => {
            return Err(format!("columns.toml could not be read and is being preserved — {e}"));
        }
    };
    let disk_text = String::from_utf8(bytes).map_err(|_| {
        "columns.toml could not be read and is being preserved — columns.toml is not valid UTF-8"
            .to_string()
    })?;
    let (cf, found) = parse_columns(&disk_text).map_err(|fault| {
        let why = match fault {
            ColumnsFault::Conflict(line) => format!("unresolved merge conflict at line {line}"),
            ColumnsFault::Newer(_) => "columns.toml was written by a newer mesimon".into(),
            ColumnsFault::Toml(e) => e.message().to_owned(),
        };
        format!("columns.toml could not be read and is being preserved — {why}")
    })?;
    let in_memory = columns_text(board).ok();
    let matches_baseline = if !written.is_empty() && in_memory.as_deref() == Some(written) {
        disk_text == written
    } else {
        let mut disk_board = board_of(cf);
        migrate_pre_v4(&mut disk_board, found);
        in_memory.is_some() && columns_text(&disk_board).ok() == in_memory
    };
    if !matches_baseline {
        return Err(drift_msg.into());
    }
    Ok(())
}

/// `columns.toml` as `save_columns` would write it.
fn columns_text(board: &Board) -> Result<String> {
    // A column's agy mode counts (T-1234): a build that drops it would start
    // agy in the person's own mode where the column said plan.
    let names_agy = provider_is_agy(board.agent_provider)
        || tiers_name_agy(&board.tiers)
        || board.columns.iter().any(|c| !c.settings.agy_mode.is_inherit());
    let cf = ColumnsFile {
        schema_version: if !board.helpers.is_empty() {
            COLUMNS_SCHEMA_HELPERS
        } else if board.columns.iter().any(|c| !c.settings.blocked_tags.is_empty()) {
            COLUMNS_SCHEMA_BLOCKED_TAGS
        } else if board.prompts.background_task_notice_off {
            COLUMNS_SCHEMA_TASK_NOTICE_OFF
        } else if names_agy {
            COLUMNS_SCHEMA_AGY
        } else {
            COLUMNS_SCHEMA
        },
        next_key: board.next_key,
        agent_provider: board.agent_provider,
        crown_budget: board.crown_budget,
        legacy_crown: None,
        merge_into: board.merge_into.clone(),
        crown_archives: board.crown_archives,
        crown_watches: board.crown_watches,
        crown_context: board.crown_context,
        crown_cost: board.crown_cost,
        crown_samples: board.crown_samples,
        crown_proposes: board.crown_proposes,
        reviewed_prs: board.reviewed_prs,
        tags_seeded: board.tags_seeded,
        mcp_tools: board.mcp_tools,
        claude_md_ignored: board.claude_md_ignored,
        system_prompt: board.system_prompt,
        default_column: board.default_column.clone(),
        setup_pending: board.setup_pending,
        shared_folder_seen: board.shared_folder_seen,
        workspace: board.workspace,
        follow_up_mode: board.follow_up_mode,
        prompt_rebase: board.prompts.rebase.clone(),
        prompt_merged: board.prompts.merged.clone(),
        prompt_background_task_notice: board.prompts.background_task_notice.clone(),
        background_task_notice_off: board.prompts.background_task_notice_off,
        prompt_note_updated: board.prompts.note_updated.clone(),
        prompt_crown_wake: board.prompts.crown_wake.clone(),
        prompt_board_ask: board.prompts.board_ask.clone(),
        prompt_board_reply: board.prompts.board_reply.clone(),
        prompt_assistant_ask: board.prompts.assistant_ask.clone(),
        crown: board.crown,
        // As `board_of` reads it, so a board that wears one is never drift.
        had_crown: board.had_crown || board.crown.is_some(),
        default_tier: board.default_tier.clone(),
        columns: board.columns.clone(),
        tags: board.tags.clone(),
        tiers: board.tiers.clone(),
        helpers: board.helpers.clone(),
    };
    without_markers(toml::to_string_pretty(&cf)?)
}

/// `text`, a file mesimon is about to write, with no conflict marker at
/// column zero (T-2039). The readers scan `columns.toml` before they parse it,
/// since a conflict git leaves wholly inside a multi-line prompt is still
/// TOML; so a prompt that quotes a marker is written on one line, escaped.
/// Every other string stays as it was, and each reads back as the same words.
fn without_markers(mut text: String) -> Result<String> {
    use toml::de::{DeTable, DeValue};
    fn quoting(text: &str, v: &toml::Spanned<DeValue>, out: &mut Vec<(Range<usize>, String)>) {
        match v.get_ref() {
            DeValue::String(s) if conflict_marker_line(&text[v.span()]).is_some() => {
                // A JSON string is a TOML basic string, but for a raw DEL.
                let line = serde_json::Value::from(&**s).to_string();
                out.push((v.span(), line.replace('\u{7f}', "\\u007F")));
            }
            DeValue::Array(a) => a.iter().for_each(|v| quoting(text, v, out)),
            DeValue::Table(t) => t.values().for_each(|v| quoting(text, v, out)),
            _ => {}
        }
    }
    if conflict_marker_line(&text).is_none() {
        return Ok(text);
    }
    let mut lines = Vec::new();
    let parsed = DeTable::parse(&text)?;
    parsed.get_ref().values().for_each(|v| quoting(&text, v, &mut lines));
    drop(parsed);
    // From the end, so each span still names its own string.
    lines.sort_by_key(|(at, _)| std::cmp::Reverse(at.start));
    for (at, line) in lines {
        text.replace_range(at, &line);
    }
    Ok(text)
}

fn columns_file(paths: &Paths) -> std::path::PathBuf {
    paths.board_dir.join("board/columns.toml")
}

/// `links.toml`'s stamp (T-733): v1 is a `[[pairs]]` list of two paths.
pub const LINKS_SCHEMA: u32 = 1;

/// One file under the state root that every board's daemon shares —
/// `tiers.toml` (T-443), `links.toml` (T-733) — under `load_columns`'s
/// doctrine: its own schema counter, a file from a newer build left
/// untouched with writes barred, one that does not parse moved aside with
/// every byte kept.
pub trait MachineFile:
    Serialize + serde::de::DeserializeOwned + Default + Clone + PartialEq
{
    /// The file's stamp.
    const SCHEMA: u32;
    /// The newest stamp this build reads.
    const NEWEST: u32 = Self::SCHEMA;
    /// The stamp this content is written with.
    fn stamp(&self) -> u32 {
        Self::SCHEMA
    }
    /// The file's name, for a refusal.
    const FILE: &'static str;
    /// What the file holds, for the refusal when there is no state root.
    const WHAT: &'static str;
}

impl MachineFile for MachineTiers {
    const SCHEMA: u32 = MACHINE_TIERS_SCHEMA;
    const NEWEST: u32 = MACHINE_TIERS_SCHEMA_AGY;
    fn stamp(&self) -> u32 {
        if tiers_name_agy(&self.tiers) {
            MACHINE_TIERS_SCHEMA_AGY
        } else {
            MACHINE_TIERS_SCHEMA
        }
    }
    const FILE: &'static str = "tiers.toml";
    const WHAT: &'static str = "the machine's tiers";
}

impl MachineFile for mesimon_core::boardlink::Links {
    const SCHEMA: u32 = LINKS_SCHEMA;
    const FILE: &'static str = "links.toml";
    const WHAT: &'static str = "the machine's board links";
}

/// What reading a machine file found.
#[derive(Debug, Default)]
pub struct MachineLoad<T> {
    pub body: T,
    /// A quarantine or a newer file, for the advisory row.
    pub notice: Option<Notice>,
    /// Writing would destroy bytes we could not read.
    pub barred: bool,
}

/// Read a machine file. Missing is empty, not an error. A file that does
/// not parse is moved aside (every byte kept) and reads as empty; one from
/// a newer build is left alone and bars writes.
pub fn load_machine_file<T: MachineFile>(path: &Path) -> MachineLoad<T> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return MachineLoad::default(),
        Err(e) => {
            let notice =
                Notice::new("quarantined", format!("{} could not be opened", short_name(path)))
                    .with_reason(mesimon_core::warning::WRITE_BARRED)
                    .with_path(path.display())
                    .with_detail(e.to_string());
            return MachineLoad { notice: Some(notice), barred: true, ..Default::default() };
        }
    };
    let fault = match toml::from_str::<toml::Value>(&text) {
        Err(e) => e.to_string(),
        Ok(v) => {
            let found = v.get("schema_version").and_then(|s| s.as_integer()).unwrap_or(1);
            match verdict(found as u32, T::NEWEST) {
                Verdict::Newer(n) => {
                    return MachineLoad {
                        notice: Some(future_notice(path, n, T::NEWEST)),
                        barred: true,
                        ..Default::default()
                    };
                }
                Verdict::Load => match v.try_into::<Stamped<T>>() {
                    Ok(f) => return MachineLoad { body: f.body, ..Default::default() },
                    Err(e) => e.to_string(),
                },
            }
        }
    };
    let moved = quarantine(path);
    MachineLoad {
        barred: moved.is_none(),
        notice: Some(quarantine_notice(path, moved.as_deref(), fault)),
        ..Default::default()
    }
}

/// The machine's tiers for a READER that may change nothing — `doctor`:
/// no quarantine, no bar; a file that does not parse reads as `None`.
pub fn read_machine_tiers(path: &Path) -> Option<MachineTiers> {
    let text = std::fs::read_to_string(path).ok()?;
    toml::from_str::<Stamped<MachineTiers>>(&text).ok().map(|f| f.body)
}

/// Write a machine file whole, private to the user like the rest of the
/// state root.
pub fn save_machine_file<T: MachineFile>(path: &Path, body: &T) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    write_atomic(path, &machine_file_text(body)?, PRIVATE)
}

/// What [`save_machine_file`] writes.
pub(crate) fn machine_file_text<T: MachineFile>(body: &T) -> Result<String> {
    let f = Stamped { schema_version: body.stamp(), body: body.clone() };
    Ok(toml::to_string_pretty(&f)?)
}

/// What a ticket key's directory on disk holds (T-1631).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyDir {
    /// No directory: the key is free on disk.
    Free,
    /// A directory whose `ticket.toml` names this ticket.
    Holds(ulid::Ulid),
    /// A directory with no readable ticket in it: never written over.
    Unreadable,
}

/// Who `short_key`'s directory holds, read without loading the ticket.
pub fn key_dir(paths: &Paths, short_key: &str) -> KeyDir {
    let file = ticket_path(paths, short_key);
    let Some(dir) = file.parent() else { return KeyDir::Unreadable };
    match std::fs::symlink_metadata(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return KeyDir::Free,
        Err(_) => return KeyDir::Unreadable,
        Ok(md) if !md.is_dir() => return KeyDir::Unreadable,
        Ok(_) => {}
    }
    std::fs::read_to_string(&file)
        .ok()
        .and_then(|text| toml::from_str::<toml::Value>(&text).ok())
        .and_then(|v| v.get("id")?.as_str()?.parse::<ulid::Ulid>().ok())
        .map_or(KeyDir::Unreadable, KeyDir::Holds)
}

/// Where every ticket's directory lives: `board/tickets`.
fn tickets_dir(paths: &Paths) -> std::path::PathBuf {
    paths.board_dir.join("board/tickets")
}

/// Where a ticket's own file lives: `board/tickets/<key>/ticket.toml`.
pub(crate) fn ticket_path(paths: &Paths, short_key: &str) -> std::path::PathBuf {
    tickets_dir(paths).join(short_key).join("ticket.toml")
}

pub fn save_ticket(paths: &Paths, t: &Ticket) -> Result<()> {
    // A ticket whose directory a rename left aside is written only once it
    // lands (T-1631, A-M4): a write by its key would make it a second one.
    anyhow::ensure!(
        !aside_dir(paths, t.id).exists(),
        "{} is being renamed; its directory is not back yet",
        t.short_key
    );
    save_ticket_at(&ticket_path(paths, &t.short_key), t)
}

fn aside_dir(paths: &Paths, id: ulid::Ulid) -> std::path::PathBuf {
    aside_in(&tickets_dir(paths), id)
}

/// A ticket's directory in `base` while its key changes (`REKEY_PREFIX`).
fn aside_in(base: &Path, id: ulid::Ulid) -> std::path::PathBuf {
    base.join(format!("{REKEY_PREFIX}{id}"))
}

/// Where a ticket a rename left aside stands (T-1631).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Aside {
    /// Not aside: its directory is wherever its key says.
    Gone,
    /// Landed now at this key, which its file names.
    Landed(String),
    /// Still aside: the key its file names is taken.
    Stuck,
}

/// The ids of the tickets a rename left aside, by their directories'
/// names (T-1631): what a load could not land.
pub fn asides(paths: &Paths) -> Vec<ulid::Ulid> {
    let Ok(entries) = std::fs::read_dir(tickets_dir(paths)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_prefix(REKEY_PREFIX)?.parse().ok())
        .collect()
}

/// Whether the ticket `id` has a directory a load may yet read, though the
/// board does not hold it: a rename left it aside, or its file is a newer
/// build's.
pub fn ticket_on_disk(paths: &Paths, id: ulid::Ulid) -> bool {
    let names = |dir: std::fs::DirEntry| {
        let text = std::fs::read_to_string(dir.path().join("ticket.toml")).ok()?;
        let file: toml::Value = toml::from_str(&text).ok()?;
        file.get("id")?.as_str()?.parse::<ulid::Ulid>().ok()
    };
    aside_dir(paths, id).exists()
        || std::fs::read_dir(tickets_dir(paths))
            .is_ok_and(|dirs| dirs.flatten().any(|dir| names(dir) == Some(id)))
}

/// The ticket at `short_key`, read as a load reads it.
pub fn load_ticket_by_key(paths: &Paths, short_key: &str) -> Option<Ticket> {
    load_ticket(&ticket_path(paths, short_key), &mut Vec::new())
}

/// Land the ticket `id` if a rename left it aside (T-1631, A-M4).
pub fn land_aside(paths: &Paths, id: ulid::Ulid) -> Aside {
    let dir = aside_dir(paths, id);
    if !dir.exists() {
        return Aside::Gone;
    }
    match finish_rekey(&dir, &tickets_dir(paths), &mut Vec::new()) {
        Some(landed) => landed
            .file_name()
            .map(|n| Aside::Landed(n.to_string_lossy().into_owned()))
            .unwrap_or(Aside::Stuck),
        None => Aside::Stuck,
    }
}

/// A ticket's directory while its key changes: named by its id, which no
/// key ever is.
const REKEY_PREFIX: &str = ".rekey-";

/// Give tickets new keys (T-1619): each `(from, ticket)` moves the ticket's
/// directory, notes and attachments with it, from `from` to the key the
/// ticket now names. Two phases, so a chain (`T-3 → T-7` while `T-7 →
/// T-9`) never meets a directory still in place: every source is first
/// moved aside under its id with its file already naming the new key, then
/// each lands. Nothing moves unless every source is there and every target
/// is free or vacated by the set. A first phase that fails puts every
/// source back under its old key; a second that fails lands what it can
/// and puts back what it cannot land. On failure: the indices of the
/// tickets now at their new key, and the error. A crash between the phases
/// is finished by the next `load`.
/// The tickets still aside after a failure are named too (T-1631): their
/// writes wait until [`land_aside`] lands them.
pub fn rekey_tickets(
    paths: &Paths,
    moves: &[(String, Ticket)],
) -> std::result::Result<(), RekeyFailure> {
    let base = tickets_dir(paths);
    let aside = |t: &Ticket| aside_in(&base, t.id);
    let vacated: std::collections::HashSet<&str> = moves.iter().map(|(f, _)| f.as_str()).collect();
    let mut targets = std::collections::HashSet::new();
    for (from, t) in moves {
        let mut check = || -> Result<()> {
            anyhow::ensure!(
                mesimon_core::attachment::valid_basename(from)
                    && mesimon_core::attachment::valid_basename(&t.short_key)
                    && !from.starts_with(REKEY_PREFIX)
                    && !t.short_key.starts_with(REKEY_PREFIX),
                "invalid ticket key"
            );
            anyhow::ensure!(base.join(from).is_dir(), "{from} is not on disk");
            anyhow::ensure!(
                targets.insert(t.short_key.as_str())
                    && (vacated.contains(t.short_key.as_str())
                        || !base.join(&t.short_key).exists()),
                "{} is taken",
                t.short_key
            );
            anyhow::ensure!(!aside(t).exists(), "a rename of {from} is already under way");
            Ok(())
        };
        check().map_err(|e| (Vec::new(), Vec::new(), e))?;
    }
    // Back under its old key: the file names it again, the directory
    // returns to where the first phase found it.
    let restore = |from: &str, t: &Ticket| -> Result<()> {
        let old = Ticket { short_key: from.to_owned(), ..t.clone() };
        save_ticket_at(&aside(t).join("ticket.toml"), &old)?;
        std::fs::rename(aside(t), base.join(from))?;
        Ok(())
    };
    for (i, (from, t)) in moves.iter().enumerate() {
        let step = std::fs::rename(base.join(from), aside(t))
            .map_err(anyhow::Error::from)
            .and_then(|()| save_ticket_at(&aside(t).join("ticket.toml"), t));
        if let Err(e) = step {
            // Its own file was not rewritten: it still names the old key.
            if aside(t).exists() {
                let _ = std::fs::rename(aside(t), base.join(from));
            }
            for (from, t) in moves.iter().take(i) {
                let _ = restore(from, t);
            }
            // Where each ticket really is now, a rollback that failed
            // included (T-1627): never reported as unmoved when it moved.
            return Err(settle_rekeys(&base, moves, e));
        }
    }
    let mut landed = Vec::new();
    let mut failure = None;
    for (i, (_, t)) in moves.iter().enumerate() {
        match std::fs::rename(aside(t), base.join(&t.short_key)) {
            Ok(()) => landed.push(i),
            Err(e) => {
                failure.get_or_insert(anyhow::Error::from(e));
            }
        }
    }
    let Some(e) = failure else { return Ok(()) };
    // One that can go back does; the rest are settled where they stand.
    for (i, (from, t)) in moves.iter().enumerate() {
        if !landed.contains(&i) && !base.join(from).exists() {
            let _ = restore(from, t);
        }
    }
    Err(settle_rekeys(&base, moves, e))
}

/// What a rename that failed left: the indices of the tickets at their new
/// key, the ids still aside, and the error.
pub type RekeyFailure = (Vec<usize>, Vec<ulid::Ulid>, anyhow::Error);

/// Where a failed rename left each ticket (T-1627): a directory still aside
/// is landed at the key its file names now, before any other write can make
/// a second directory for it; the indices at their new key are returned,
/// and one that stays aside is named in the error and returned by id
/// (T-1631).
fn settle_rekeys(base: &Path, moves: &[(String, Ticket)], e: anyhow::Error) -> RekeyFailure {
    let holds = |key: &str, id: ulid::Ulid| {
        std::fs::read_to_string(base.join(key).join("ticket.toml"))
            .ok()
            .and_then(|text| toml::from_str::<TicketFile>(&text).ok())
            .is_some_and(|f| f.ticket.id == id)
    };
    let mut renamed = Vec::new();
    let mut stranded = Vec::new();
    let mut ids = Vec::new();
    for (i, (from, t)) in moves.iter().enumerate() {
        let aside = aside_in(base, t.id);
        if aside.exists() {
            let _ = finish_rekey(&aside, base, &mut Vec::new());
        }
        if holds(&t.short_key, t.id) {
            renamed.push(i);
        } else if !holds(from, t.id) {
            stranded.push(format!("{from} → {}", t.short_key));
            if aside.exists() {
                ids.push(t.id);
            }
        }
    }
    if stranded.is_empty() {
        return (renamed, ids, e);
    }
    let e = e.context(format!(
        "a rename could not be undone and was left aside ({}); its writes wait until it lands",
        stranded.join(", ")
    ));
    (renamed, ids, e)
}

/// A ticket directory left aside by a rename that did not finish: landed
/// at the key its file names when that key is free.
fn finish_rekey(dir: &Path, base: &Path, notices: &mut Vec<Notice>) -> Option<std::path::PathBuf> {
    let text = std::fs::read_to_string(dir.join("ticket.toml")).ok()?;
    let key = toml::from_str::<TicketFile>(&text).ok()?.ticket.short_key;
    let target = base.join(&key);
    if !mesimon_core::attachment::valid_basename(&key) || target.exists() {
        notices.push(Notice::new(
            "ticket_rekey",
            format!("a ticket being renamed to {key} was left aside; its key is taken"),
        ));
        return None;
    }
    std::fs::rename(dir, &target).ok()?;
    Some(target)
}

fn save_ticket_at(path: &Path, t: &Ticket) -> Result<()> {
    std::fs::create_dir_all(path.parent().expect("a ticket file has a directory"))?;
    let schema_version = if t
        .open_hands
        .iter()
        .chain(t.closed_hands.iter().map(|c| &c.hand))
        .any(|h| h.assistant_unconfirmed())
    {
        TICKET_SCHEMA_ASSISTANT
    } else if t.names_helpers() {
        TICKET_SCHEMA_HELPERS
    } else if t
        .open_hands
        .iter()
        .chain(t.closed_hands.iter().map(|c| &c.hand))
        .any(|h| h.ask.is_some())
    {
        TICKET_SCHEMA_ANSWERS
    } else if t.open_hands.is_empty() && t.closed_hands.is_empty() {
        TICKET_SCHEMA
    } else {
        TICKET_SCHEMA_HANDS
    };
    let tf = TicketFile { schema_version, ticket: t.clone() };
    write_atomic(path, &toml::to_string_pretty(&tf)?, SHARED)
}

/// Where a ticket's note bodies live: `notes/<ULID>.md` beside `ticket.toml`.
/// The id is minted by the daemon, so the path is never built from a name
/// anybody chose (docs/15 §4.7).
pub(crate) fn note_path(paths: &Paths, short_key: &str, id: ulid::Ulid) -> std::path::PathBuf {
    tickets_dir(paths).join(short_key).join("notes").join(format!("{id}.md"))
}

/// Write one note body, whole. Not bar-gated, like `save_ticket`: a ticket
/// that could not be read is absent from the board and so self-bars.
pub fn save_note(paths: &Paths, short_key: &str, id: ulid::Ulid, text: &str) -> Result<()> {
    let path = note_path(paths, short_key, id);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    write_atomic(&path, text, SHARED)
}

pub fn read_note(paths: &Paths, short_key: &str, id: ulid::Ulid) -> std::io::Result<String> {
    use std::io::{Error, ErrorKind};
    if !mesimon_core::attachment::valid_basename(short_key) {
        return Err(Error::new(ErrorKind::InvalidInput, "invalid ticket key"));
    }
    let bounded = Bounded {
        max: crate::ingest::HOOK_FRAME_MAX_BYTES,
        not_regular: "note is not a regular file",
        too_big: "note exceeds size limit",
    };
    let root = paths.board_dir.canonicalize()?;
    let segments = ["board", "tickets", short_key, "notes"];
    let bytes = bounded.read(&root, &segments, &format!("{id}.md"))?;
    String::from_utf8(bytes).map_err(|e| Error::new(ErrorKind::InvalidData, e))
}

/// The tickets archived on disk, snoozes left out (a snooze is a return),
/// read with no side effect: `doctor` counts their worktrees (T-481), and
/// `load` would quarantine a file it cannot parse. Such a file is simply
/// not counted here.
pub fn read_archived(paths: &Paths) -> std::collections::HashSet<ulid::Ulid> {
    let Ok(rd) = std::fs::read_dir(tickets_dir(paths)) else {
        return Default::default();
    };
    rd.flatten()
        .filter_map(|e| std::fs::read_to_string(e.path().join("ticket.toml")).ok())
        .filter_map(|text| toml::from_str::<TicketFile>(&text).ok())
        .filter(|f| f.ticket.archived.as_ref().is_some_and(|a| a.until.is_none()))
        .map(|f| f.ticket.id)
        .collect()
}

pub fn delete_note(paths: &Paths, short_key: &str, id: ulid::Ulid) -> Result<()> {
    match std::fs::remove_file(note_path(paths, short_key, id)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

pub fn delete_ticket_dir(paths: &Paths, short_key: &str) -> Result<()> {
    let dir = tickets_dir(paths).join(short_key);
    if dir.is_dir() {
        std::fs::remove_dir_all(dir)?;
    }
    Ok(())
}

#[cfg(test)]
pub fn save_sessions(paths: &Paths, board: &Board) -> Result<()> {
    save_sessions_if_changed(paths, board, &mut String::new())
}

/// `save_columns_if_changed`'s rule for `sessions.json`.
pub fn save_sessions_if_changed(paths: &Paths, board: &Board, written: &mut String) -> Result<()> {
    write_sessions_if_changed(&paths.sessions_file(), sessions_text(&board.sessions)?, written)
}

pub(crate) fn write_sessions_if_changed(
    path: &Path,
    text: String,
    written: &mut String,
) -> Result<()> {
    if text != *written {
        // A directory sync can fail after the rename. Invalidate the old cache
        // even on failure, since either generation could now be on disk.
        written.clear();
        atomic_replace(path, text.as_bytes(), PRIVATE, true)?;
        *written = text;
    }
    Ok(())
}

/// `text` written atomically unless it is `written`, which then becomes it:
/// a state file whose bytes did not change costs no write and no fsync.
pub fn write_if_changed(path: &Path, text: String, mode: u32, written: &mut String) -> Result<()> {
    if text != *written {
        write_atomic(path, &text, mode)?;
        *written = text;
    }
    Ok(())
}

/// `sessions.json` as `save_sessions` would write it: `SessionsFile`'s
/// shape, borrowed rather than cloned.
pub(crate) fn sessions_text(sessions: &[SessionRecord]) -> Result<String> {
    #[derive(Serialize)]
    struct Borrowed<'a> {
        schema_version: u32,
        sessions: &'a [SessionRecord],
    }
    let names_agy = sessions.iter().any(|s| kind_is_agy(s.kind));
    let schema_version = if sessions.iter().any(|s| s.role.is_some()) {
        SESSIONS_SCHEMA_HELPERS
    } else if sessions.iter().any(|s| s.agy_startup.is_some()) {
        SESSIONS_SCHEMA_AGY_STARTUP
    } else if names_agy {
        SESSIONS_SCHEMA_AGY
    } else {
        SESSIONS_SCHEMA
    };
    let sf = Borrowed { schema_version, sessions };
    Ok(serde_json::to_string_pretty(&sf)?)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A scratch repo + its Paths. `for_repo` keys the state dir off the
    /// canonical path, so each test gets its own sessions.json.
    fn scratch(name: &str) -> (std::path::PathBuf, Paths) {
        let dir = std::env::temp_dir().join(format!("msmn-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".mesimon/board/tickets")).unwrap();
        let paths = Paths::for_repo(&dir).unwrap();
        std::fs::create_dir_all(&paths.state_dir).unwrap();
        let _ = std::fs::remove_file(paths.sessions_file());
        (dir, paths)
    }

    fn cleanup(dir: &Path, paths: &Paths) {
        let _ = std::fs::remove_dir_all(dir);
        let _ = std::fs::remove_dir_all(&paths.state_dir);
    }

    fn write(p: &Path, body: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    /// T-1532: another board's structure is read off its `columns.toml`
    /// alone, every field the board's own load reads, and the file is left
    /// byte for byte as it was, whatever this build thinks of it.
    /// A name that leads elsewhere, at the temp's: the save goes on and what
    /// is behind it is not written (T-2133).
    #[test]
    fn an_atomic_write_never_goes_through_a_link_at_its_temps_name() {
        let (dir, _) = scratch("atomic-links");
        let (file, tmp, theirs) = (dir.join("a.json"), dir.join("a.tmp"), dir.join("theirs"));
        std::fs::write(&theirs, "words").unwrap();
        for hard in [false, true] {
            match hard {
                true => std::fs::hard_link(&theirs, &tmp).unwrap(),
                false => std::os::unix::fs::symlink(&theirs, &tmp).unwrap(),
            }
            write_atomic(&file, "saved", PRIVATE).unwrap();
            assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "words");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "saved");
            assert!(file.symlink_metadata().unwrap().is_file() && !tmp.exists());
        }
    }

    #[test]
    fn another_boards_structure_is_read_and_never_written() {
        let (dir, paths) = scratch("structure");
        let cols = dir.join(".mesimon/board/columns.toml");
        let mut b = Board::with_default_columns();
        b.tags.push(mesimon_core::board::Tag {
            name: "BUG".into(),
            group: 1,
            color: Some(3),
            proposal: None,
        });
        b.next_key = 41;
        save_columns(&paths, &b).unwrap();
        let read = read_structure(&dir).expect("a board");
        assert_eq!(read.columns, b.columns);
        assert_eq!(read.tags, b.tags);
        assert!(read.tickets.is_empty(), "no ticket file is opened");

        let name = mesimon_core::boardlink::board_name(&dir.to_string_lossy());
        for (body, says) in [
            ("schema_version = 999\nnext_key = 1\n", "was written by a newer mesimon"),
            ("next_key = \n", "could not be read"),
            ("<<<<<<< HEAD\nnext_key = 1\n=======\n>>>>>>> x\n", "unresolved merge conflict"),
        ] {
            write(&cols, body);
            let err = read_structure(&dir).unwrap_err();
            assert!(err.starts_with(&name) && err.contains(says), "{body:?}: {err}");
            assert_eq!(std::fs::read_to_string(&cols).unwrap(), body, "left as it was");
            assert!(quarantined(&dir.join(".mesimon/board"), "columns.toml").is_empty());
        }
        std::fs::remove_file(&cols).unwrap();
        assert!(read_structure(&dir).unwrap_err().ends_with("has no board yet"));
        // A v3 file's template columns come with the rules they had then.
        write(
            &cols,
            "schema_version = 3\nnext_key = 1\n\n[[columns]]\nname = \"TODO\"\norder = \"a\"\n\n\
             [[columns]]\nname = \"IN PROGRESS\"\norder = \"b\"\n",
        );
        let old = read_structure(&dir).unwrap();
        assert_eq!(old.columns[0].settings.on_working.as_deref(), Some("IN PROGRESS"));
        cleanup(&dir, &paths);
    }

    /// B3 (round 1): under the folder chosen, nothing is followed: a linked
    /// file, a linked `.mesimon` or `board`, a pipe (opened without waiting
    /// for a writer) and a file past its bound are each refused, in words.
    #[test]
    fn another_boards_file_is_read_bounded_and_never_through_a_link() {
        let (dir, paths) = scratch("structure-links");
        let elsewhere = dir.join("elsewhere");
        let mut b = Board::with_default_columns();
        b.next_key = 3;
        std::fs::create_dir_all(elsewhere.join(".mesimon/board")).unwrap();
        let real = Paths { board_dir: elsewhere.join(".mesimon"), ..paths.clone() };
        save_columns(&real, &b).unwrap();
        assert!(read_structure(&elsewhere).is_ok(), "the real one reads");
        let board = dir.join(".mesimon/board");
        let cols = board.join("columns.toml");
        let refused = |why: &str| {
            let err = read_structure(&dir).unwrap_err();
            assert!(
                err.contains("could not be read") || err.contains("has no board"),
                "{why}: {err}"
            );
        };
        let _ = std::fs::remove_file(&cols);
        std::os::unix::fs::symlink(elsewhere.join(".mesimon/board/columns.toml"), &cols).unwrap();
        refused("a linked file");
        std::fs::remove_file(&cols).unwrap();
        std::fs::remove_dir_all(dir.join(".mesimon")).unwrap();
        std::os::unix::fs::symlink(elsewhere.join(".mesimon"), dir.join(".mesimon")).unwrap();
        refused("a linked .mesimon");
        std::fs::remove_file(dir.join(".mesimon")).unwrap();
        std::fs::create_dir_all(&board).unwrap();
        let made = std::process::Command::new("mkfifo").arg(&cols).status().unwrap();
        assert!(made.success(), "mkfifo");
        refused("a pipe");
        std::fs::remove_file(&cols).unwrap();
        let big = format!("next_key = 1\n#{}\n", "x".repeat(STRUCTURE_READ_MAX_BYTES as usize));
        write(&cols, &big);
        let err = read_structure(&dir).unwrap_err();
        assert!(err.contains("size limit"), "{err}");
        cleanup(&dir, &paths);
        let _ = std::fs::remove_dir_all(&elsewhere);
    }

    fn ticket_body(key: &str, column: &str) -> String {
        format!(
            "id = \"01J8ZQ7VJ0000000000000000{}\"\nshort_key = \"{key}\"\n\
             title = \"t\"\ncolumn = \"{column}\"\norder = \"a0\"\n\
             created_at = \"@1788046350\"\n",
            &key[2..3]
        )
    }

    /// A mailed ticket's envelope (T-497) is a scalar among the scalars: it
    /// writes, reads back, and a file without it reads as none.
    #[test]
    fn a_mailed_tickets_envelope_roundtrips_and_is_optional() {
        let envelope = "0123456789abcdef0123456789abcdef";
        let body = format!(
            "schema_version = 7\n{}envelope = \"{envelope}\"\n",
            ticket_body("T-1", "TODO")
        );
        let parsed: TicketFile = toml::from_str(&body).unwrap();
        assert_eq!(parsed.ticket.envelope.as_deref(), Some(envelope));
        let mut tagged = parsed;
        tagged.ticket.tags.push(mesimon_core::board::TagRef { name: "BUG".into(), group: 1 });
        let encoded = toml::to_string_pretty(&tagged).unwrap();
        let back: TicketFile = toml::from_str(&encoded).unwrap();
        assert_eq!(back.ticket.envelope.as_deref(), Some(envelope));
        let old: TicketFile = toml::from_str(&ticket_body("T-1", "TODO")).unwrap();
        assert!(old.ticket.envelope.is_none());
        assert!(!toml::to_string_pretty(&old).unwrap().contains("envelope"));
    }

    #[test]
    fn execution_policy_roundtrips_and_old_readers_refuse_its_schema() {
        use mesimon_core::board::ExecutionPolicy;
        let body = format!(
            "schema_version = 5\n{}execution_policy = \"owner_only\"\n",
            ticket_body("T-1", "TODO")
        );
        let parsed: TicketFile = toml::from_str(&body).unwrap();
        assert_eq!(parsed.ticket.execution_policy, ExecutionPolicy::OwnerOnly);
        assert!(!parsed.ticket.manual_merge);
        let encoded = toml::to_string_pretty(&parsed).unwrap();
        let back: TicketFile = toml::from_str(&encoded).unwrap();
        assert_eq!(back.ticket.execution_policy, ExecutionPolicy::OwnerOnly);
        assert!(matches!(verdict(parsed.schema_version, 4), Verdict::Newer(5)));
        let old: TicketFile = toml::from_str(&ticket_body("T-1", "TODO")).unwrap();
        assert_eq!(old.ticket.execution_policy, ExecutionPolicy::LocalAutomation);
        let unknown = body.replace("owner_only", "future_policy");
        assert!(toml::from_str::<TicketFile>(&unknown).is_err());
    }

    #[test]
    fn import_provenance_roundtrips_and_imposes_a_durable_floor() {
        use mesimon_core::board::ExecutionPolicy;
        use mesimon_core::content::{ImportOrigin, ImportPlacement, PreparedImport, TicketContent};
        let origin = ImportOrigin { source: ulid::Ulid::from(10), item: ulid::Ulid::from(11) };
        let prepared = PreparedImport::prepare(
            &mesimon_core::Principal::Local,
            TicketContent { title: "Incoming".into(), notes: vec!["Approved context".into()] },
            origin.clone(),
            ImportPlacement {
                id: ulid::Ulid::from(1),
                short_key: "T-1".into(),
                column: "TODO".into(),
                order: "a0".into(),
                created_at: "@0".into(),
            },
            || ulid::Ulid::from(2),
        )
        .unwrap();
        let file = TicketFile { schema_version: TICKET_SCHEMA, ticket: prepared.ticket };
        let text = toml::to_string_pretty(&file).unwrap();
        let back: TicketFile = toml::from_str(&text).unwrap();
        assert_eq!(back.ticket.import_origin, Some(origin.clone()));
        assert_eq!(back.ticket.notes.len(), 1);
        assert_eq!(back.ticket.effective_execution_policy(), ExecutionPolicy::OwnerOnly);
        assert!(matches!(verdict(back.schema_version, 5), Verdict::Newer(TICKET_SCHEMA)));
        // An incomplete local import must not turn into an automatic execution
        // merely because execution_policy was missing from its serialized form.
        let missing_policy = text.replace("execution_policy = \"owner_only\"\n", "");
        let partial: TicketFile = toml::from_str(&missing_policy).unwrap();
        assert!(partial.ticket.execution_policy.allows_automation());
        assert_eq!(partial.ticket.effective_execution_policy(), ExecutionPolicy::OwnerOnly);
        assert_eq!(partial.ticket.import_origin, Some(origin));
    }

    fn quarantined(dir: &Path, stem: &str) -> Vec<std::path::PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                let n = p.file_name().unwrap().to_string_lossy().into_owned();
                n.starts_with(stem) && n.contains(".quarantine-")
            })
            .collect()
    }

    /// Today's columns.toml carries no stamp and must keep loading untouched
    /// (16 §6.2: "absent -> treat as 1"). This is the regression that matters
    /// most — every existing user has one of these.
    #[test]
    fn legacy_columns_without_schema_version_loads() {
        let (dir, paths) = scratch("legacycols");
        write(
            &dir.join(".mesimon/board/columns.toml"),
            "next_key = 4\n\n[[columns]]\nname = \"TODO\"\norder = \"a0\"\n",
        );
        let l = load(&paths).unwrap();
        assert!(l.notices.is_empty(), "{:?}", l.notices);
        assert_eq!(l.board.next_key, 4);
        assert_eq!(l.board.columns.len(), 1);
        assert!(!l.columns_write_barred);
        // Its lone TODO is seeded on the way to v4, and the rule pointing at
        // an IN PROGRESS this board does not have is pruned rather than
        // left to hit `no such column` on every edge.
        assert_eq!(l.board.columns[0].settings.on_working, None);
        assert!(std::fs::read_to_string(dir.join(".mesimon/board/columns.toml"))
            .unwrap()
            .contains(&format!("schema_version = {COLUMNS_SCHEMA}")));
        cleanup(&dir, &paths);
    }

    fn start_with_activity(paths: &Paths) -> Result<Loaded> {
        let mut loaded = load_with(paths, true)?;
        open_activity(paths, &loaded.board, &mut loaded.notices, &mut loaded.columns_write_barred)?;
        Ok(loaded)
    }

    #[test]
    fn an_unopenable_activity_log_preserves_the_upgrade_notice() {
        use mesimon_core::command::{CROWN_UPGRADE, CROWN_UPGRADE_UNCROWNED};
        let (dir, paths) = scratch("legacy-feed");
        let cols = columns_file(&paths);
        let input = r#"next_key = 1
crown_mode = "supervised"
crown_answers = false
[[columns]]
name = "TODO"
order = "a0"
"#;
        write(&cols, input);
        let log = paths.activity_log();
        std::fs::create_dir(&log).unwrap();
        assert!(start_with_activity(&paths).is_err());
        assert_eq!(std::fs::read_to_string(&cols).unwrap(), input);
        std::fs::remove_dir(&log).unwrap();

        let first = start_with_activity(&paths).unwrap();
        assert_eq!(first.notices, [Notice::new(CROWN_UPGRADE, CROWN_UPGRADE_UNCROWNED)]);
        assert!(!std::fs::read_to_string(&cols).unwrap().contains("crown_mode"));
        assert!(start_with_activity(&paths).unwrap().notices.is_empty());
        let feed = std::fs::read_to_string(log).unwrap();
        assert_eq!(feed.matches(CROWN_UPGRADE_UNCROWNED).count(), 1);
        cleanup(&dir, &paths);
    }

    #[test]
    fn retiring_a_legacy_setting_keeps_the_crown_and_warns_once() {
        let (dir, paths) = scratch("legacy-crown");
        let cols = columns_file(&paths);
        for (old, warn) in [("supervised", true), ("autonomous", false)] {
            let crown = ulid::Ulid(7);
            let input = format!("schema_version = {COLUMNS_SCHEMA}\nnext_key = 2\ncrown = \"{crown}\"\ncrown_mode = \"{old}\"\ncrown_answers = false\ncrown_budget = 5\n[[columns]]\nname = \"TODO\"\norder = \"a0\"\n");
            write(&cols, &input);
            assert!(read_columns_scalars(&paths).legacy_crown_setting);
            assert_eq!(std::fs::read_to_string(&cols).unwrap(), input, "doctor is read-only");
            let first = start_with_activity(&paths).unwrap();
            assert_eq!(first.board.crown, Some(crown));
            assert_eq!(first.board.crown_budget, 5);
            assert_eq!(
                first
                    .notices
                    .iter()
                    .filter(|n| n.kind == mesimon_core::command::CROWN_UPGRADE)
                    .count(),
                usize::from(warn)
            );
            let text = std::fs::read_to_string(&cols).unwrap();
            assert!(!text.contains("crown_mode") && !text.contains("crown_answers"));
            assert!(text.contains(&format!("schema_version = {COLUMNS_SCHEMA}")));
            let second = start_with_activity(&paths).unwrap();
            assert!(second.notices.is_empty());
            assert_eq!(second.board.crown, Some(crown));
            assert_eq!(std::fs::read_to_string(&cols).unwrap(), text);
        }
        cleanup(&dir, &paths);
    }

    #[test]
    fn an_unwritable_upgrade_warns_again_after_restart() {
        let (dir, paths) = scratch("legacy-retry");
        let cols = columns_file(&paths);
        let input = "next_key = 2\ncrown_mode = \"supervised\"\n[[columns]]\nname = \"TODO\"\norder = \"a0\"\n";
        write(&cols, input);
        // Occupy the atomic writer's temporary path even under a privileged test runner.
        let tmp = cols.with_extension("tmp");
        std::fs::create_dir(&tmp).unwrap();
        let first = start_with_activity(&paths).unwrap();
        std::fs::remove_dir(tmp).unwrap();
        assert!(first.columns_write_barred);
        assert_eq!(std::fs::read_to_string(&cols).unwrap(), input);
        for loaded in [first, start_with_activity(&paths).unwrap()] {
            assert!(loaded.notices.iter().any(|n| n.kind == mesimon_core::command::CROWN_UPGRADE));
        }
        assert!(start_with_activity(&paths).unwrap().notices.is_empty());
        cleanup(&dir, &paths);
    }

    /// T-810: a `columns.toml` that never carried `merge_into` merges into
    /// main, in the daemon and in doctor alike, and pull requests survive a
    /// save.
    #[test]
    fn merge_into_is_main_unless_the_file_says_pull_requests() {
        let (dir, paths) = scratch("mergeinto");
        let cols = dir.join(".mesimon/board/columns.toml");
        write(
            &cols,
            &format!(
                "schema_version = {COLUMNS_SCHEMA}\nnext_key = 2\n\n\
                 [[columns]]\nname = \"TODO\"\norder = \"a0\"\n"
            ),
        );
        assert_eq!(read_columns_scalars(&paths).merge_into, MergeInto::Main, "doctor");
        let mut b = load(&paths).unwrap().board;
        assert_eq!(b.merge_into, MergeInto::Main);
        b.merge_into = MergeInto::PullRequests;
        save_columns(&paths, &b).unwrap();
        let text = std::fs::read_to_string(&cols).unwrap();
        assert!(text.contains("merge_into = \"pull_requests\""), "{text}");
        assert_eq!(load(&paths).unwrap().board.merge_into, MergeInto::PullRequests, "kept");
        assert_eq!(read_columns_scalars(&paths).merge_into, MergeInto::PullRequests);
        cleanup(&dir, &paths);
    }

    /// T-590: a `columns.toml` that never carried `crown_archives` leaves
    /// archiving to a person, in the daemon and in doctor alike; one that
    /// says `true` keeps it on through a save, because the scalar is written
    /// either way.
    #[test]
    fn crown_archives_is_off_unless_the_file_says_on() {
        let (dir, paths) = scratch("crownarchives");
        let cols = dir.join(".mesimon/board/columns.toml");
        write(
            &cols,
            &format!(
                "schema_version = {COLUMNS_SCHEMA}\nnext_key = 2\ncrown_budget = 5\n\n\
                 [[columns]]\nname = \"TODO\"\norder = \"a0\"\n"
            ),
        );
        assert!(!read_columns_scalars(&paths).crown_archives, "doctor reads it off");
        let l = load(&paths).unwrap();
        assert!(!l.board.crown_archives, "an older file leaves archiving to a person");
        assert_eq!(l.board.crown_budget, 5);
        let mut on = l.board;
        on.crown_archives = true;
        save_columns(&paths, &on).unwrap();
        let text = std::fs::read_to_string(&cols).unwrap();
        assert!(text.contains("crown_archives = true"), "{text}");
        assert!(load(&paths).unwrap().board.crown_archives, "an on is kept");
        assert!(read_columns_scalars(&paths).crown_archives);
        on.crown_archives = false;
        save_columns(&paths, &on).unwrap();
        let text = std::fs::read_to_string(&cols).unwrap();
        assert!(text.contains("crown_archives = false"), "written either way: {text}");
        cleanup(&dir, &paths);
    }

    /// T-969: the crown's two reads — absent, context reads on and cost
    /// off, in the daemon and in doctor; a change either way survives a save.
    #[test]
    fn crown_context_is_on_and_crown_cost_off_unless_the_file_says_otherwise() {
        let (dir, paths) = scratch("crownreads");
        let cols = dir.join(".mesimon/board/columns.toml");
        write(
            &cols,
            &format!(
                "schema_version = {COLUMNS_SCHEMA}\nnext_key = 2\n\n\
                 [[columns]]\nname = \"TODO\"\norder = \"a0\"\n"
            ),
        );
        let scalars = read_columns_scalars(&paths);
        assert!(scalars.crown_context && !scalars.crown_cost, "doctor reads the defaults");
        let mut b = load(&paths).unwrap().board;
        assert!(b.crown_context && !b.crown_cost, "an older file reads the defaults");
        b.crown_context = false;
        b.crown_cost = true;
        save_columns(&paths, &b).unwrap();
        let text = std::fs::read_to_string(&cols).unwrap();
        assert!(text.contains("crown_context = false"), "{text}");
        assert!(text.contains("crown_cost = true"), "{text}");
        let back = load(&paths).unwrap().board;
        assert!(!back.crown_context && back.crown_cost, "a change is kept");
        let scalars = read_columns_scalars(&paths);
        assert!(!scalars.crown_context && scalars.crown_cost);
        b.crown_context = true;
        b.crown_cost = false;
        save_columns(&paths, &b).unwrap();
        let text = std::fs::read_to_string(&cols).unwrap();
        assert!(text.contains("crown_context = true"), "written either way: {text}");
        assert!(text.contains("crown_cost = false"), "written either way: {text}");
        cleanup(&dir, &paths);
    }

    /// T-973: the crown's sample switch — absent, it reads on, in the daemon
    /// and in doctor; an off survives a save, and an on is written too.
    #[test]
    fn crown_samples_is_on_unless_the_file_says_off() {
        let (dir, paths) = scratch("crownsamples");
        let cols = dir.join(".mesimon/board/columns.toml");
        write(
            &cols,
            &format!(
                "schema_version = {COLUMNS_SCHEMA}\nnext_key = 2\n\n\
                 [[columns]]\nname = \"TODO\"\norder = \"a0\"\n"
            ),
        );
        assert!(read_columns_scalars(&paths).crown_samples, "doctor reads the default");
        let mut b = load(&paths).unwrap().board;
        assert!(b.crown_samples, "an older file reads the default");
        b.crown_samples = false;
        save_columns(&paths, &b).unwrap();
        let text = std::fs::read_to_string(&cols).unwrap();
        assert!(text.contains("crown_samples = false"), "{text}");
        assert!(!load(&paths).unwrap().board.crown_samples, "an off is kept");
        assert!(!read_columns_scalars(&paths).crown_samples);
        b.crown_samples = true;
        save_columns(&paths, &b).unwrap();
        let text = std::fs::read_to_string(&cols).unwrap();
        assert!(text.contains("crown_samples = true"), "written either way: {text}");
        cleanup(&dir, &paths);
    }

    /// T-1573 (D3): the crown's proposal switch — absent, it reads on, in the daemon
    /// and in doctor; an off survives a save, and an on is written too.
    #[test]
    fn crown_proposes_is_on_unless_the_file_says_off() {
        let (dir, paths) = scratch("crownproposes");
        let cols = dir.join(".mesimon/board/columns.toml");
        write(
            &cols,
            &format!(
                "schema_version = {COLUMNS_SCHEMA}\nnext_key = 2\n\n\
                 [[columns]]\nname = \"TODO\"\norder = \"a0\"\n"
            ),
        );
        assert!(read_columns_scalars(&paths).crown_proposes, "doctor reads the default");
        let mut b = load(&paths).unwrap().board;
        assert!(b.crown_proposes, "an older file reads the default");
        b.crown_proposes = false;
        save_columns(&paths, &b).unwrap();
        let text = std::fs::read_to_string(&cols).unwrap();
        assert!(text.contains("crown_proposes = false"), "{text}");
        assert!(!load(&paths).unwrap().board.crown_proposes, "an off is kept");
        assert!(!read_columns_scalars(&paths).crown_proposes);
        b.crown_proposes = true;
        save_columns(&paths, &b).unwrap();
        let text = std::fs::read_to_string(&cols).unwrap();
        assert!(text.contains("crown_proposes = true"), "written either way: {text}");
        cleanup(&dir, &paths);
    }

    /// T-969, round 1: a person's `crown_context = false` is written at v9,
    /// which a v8 build refuses and bars, so its next write cannot drop the
    /// off for this build to read on again; a v8 file loads here, reads the
    /// defaults, and is written back at v9.
    #[test]
    fn a_v8_build_is_barred_from_a_file_holding_a_crown_context_off() {
        let (dir, paths) = scratch("crownbump");
        let cols = dir.join(".mesimon/board/columns.toml");
        write(
            &cols,
            "schema_version = 8\nnext_key = 2\n\n[[columns]]\nname = \"TODO\"\norder = \"a0\"\n",
        );
        let mut b = load(&paths).unwrap().board;
        assert!(b.crown_context, "a v8 file reads the default");
        b.crown_context = false;
        save_columns(&paths, &b).unwrap();
        let text = std::fs::read_to_string(&cols).unwrap();
        assert!(text.contains("schema_version = 9"), "{text}");
        assert!(text.contains("crown_context = false"), "{text}");
        // What the v8 reader decides of this file: newer, so refused and
        // its writes barred, the off left on disk.
        let found = toml::from_str::<toml::Value>(&text).unwrap()["schema_version"]
            .as_integer()
            .unwrap() as u32;
        assert!(matches!(verdict(found, 8), Verdict::Newer(9)));
        assert!(!load(&paths).unwrap().board.crown_context, "the off is this build's still");
        cleanup(&dir, &paths);
    }

    /// T-732: the crown's watch switch — absent reads on in the daemon and
    /// in doctor, an off survives a save, an on is written.
    #[test]
    fn crown_watches_is_on_unless_the_file_says_off() {
        let (dir, paths) = scratch("crownwatches");
        let cols = dir.join(".mesimon/board/columns.toml");
        write(
            &cols,
            &format!(
                "schema_version = {COLUMNS_SCHEMA}\nnext_key = 2\ncrown_archives = true\n\n\
                 [[columns]]\nname = \"TODO\"\norder = \"a0\"\n"
            ),
        );
        assert!(read_columns_scalars(&paths).crown_watches, "doctor reads it on");
        let l = load(&paths).unwrap();
        assert!(l.board.crown_watches, "an older file lets the crown watch");
        assert!(l.board.crown_archives, "the scalar beside it survives");
        let mut b = l.board;
        b.crown_watches = false;
        save_columns(&paths, &b).unwrap();
        let text = std::fs::read_to_string(&cols).unwrap();
        assert!(text.contains("crown_watches = false"), "{text}");
        assert!(!load(&paths).unwrap().board.crown_watches, "an off is kept");
        assert!(!read_columns_scalars(&paths).crown_watches);
        b.crown_watches = true;
        save_columns(&paths, &b).unwrap();
        let text = std::fs::read_to_string(&cols).unwrap();
        assert!(text.contains("crown_watches = true"), "written either way: {text}");
        cleanup(&dir, &paths);
    }

    /// The v3 → v4 migration (T-117): the four template columns get the
    /// rules they carried as literals, a fifth gets nothing, the file is
    /// restamped with the rules INSIDE each `[[columns]]` table, and a second
    /// load changes nothing.
    #[test]
    fn v3_columns_file_migrates_to_v4_with_the_template_settings() {
        use mesimon_core::board::TrainReach;
        let (dir, paths) = scratch("migratecols");
        let cols = dir.join(".mesimon/board/columns.toml");
        write(
            &cols,
            "schema_version = 3\nnext_key = 7\nmcp_tools = false\n\n\
             [[columns]]\nname = \"TODO\"\norder = \"a\"\n\n\
             [[columns]]\nname = \"IN PROGRESS\"\norder = \"b\"\n\n\
             [[columns]]\nname = \"REVIEW\"\norder = \"c\"\n\n\
             [[columns]]\nname = \"DONE\"\norder = \"d\"\n\n\
             [[columns]]\nname = \"BACKLOG\"\norder = \"e\"\n",
        );
        let l = load(&paths).unwrap();
        assert!(l.notices.is_empty(), "{:?}", l.notices);
        let col = |n: &str| l.board.column(n).unwrap().settings.clone();
        assert_eq!(col("TODO").on_working.as_deref(), Some("IN PROGRESS"));
        assert_eq!(col("IN PROGRESS").on_done.as_deref(), Some("REVIEW"));
        assert_eq!(col("IN PROGRESS").train, TrainReach::Rebase);
        assert_eq!(col("REVIEW").on_working.as_deref(), Some("IN PROGRESS"));
        assert_eq!(col("REVIEW").train, TrainReach::Merge);
        assert!(col("DONE").requires_merge && col("DONE").reclaim);
        assert!(!col("DONE").free_worktree, "migration never opts an existing board in");
        assert_eq!(col("BACKLOG"), Default::default());
        assert!(!l.board.mcp_tools, "the other scalars survive the migration");
        let text = std::fs::read_to_string(&cols).unwrap();
        assert!(text.contains(&format!("schema_version = {COLUMNS_SCHEMA}")), "{text}");
        let todo = text.find("name = \"TODO\"").unwrap();
        let next = text.find("name = \"IN PROGRESS\"").unwrap();
        let rule = text.find("on_working = \"IN PROGRESS\"").unwrap();
        assert!(todo < rule && rule < next, "the rule sits inside TODO's table:\n{text}");
        assert!(!text.contains("collapsed"), "a default is not written:\n{text}");
        // Idempotent: the stamp is what keeps a rule removed by hand removed.
        let again = load(&paths).unwrap();
        assert_eq!(again.board.columns, l.board.columns);
        let stripped = text.replace("on_working = \"IN PROGRESS\"\n", "");
        write(&cols, &stripped);
        let third = load(&paths).unwrap();
        assert_eq!(third.board.column("TODO").unwrap().settings.on_working, None);
        assert_eq!(third.board.column("REVIEW").unwrap().settings.on_working, None);
        cleanup(&dir, &paths);
    }

    /// A legacy sessions.json is a bare JSON array. The shape sniff must take
    /// it without a notice — reusing the M1 fixture shape verbatim.
    #[test]
    fn legacy_sessions_bare_array_loads() {
        let (dir, paths) = scratch("legacysess");
        write(
            &paths.sessions_file(),
            r#"[{"id":"3f2b8c1e-9a4d-4e6f-8b1a-2c3d4e5f6a7b","kind":"claude",
                "ticket":"01J8ZQ7VJ00000000000000000","argv":["claude"],"cwd":"/tmp",
                "state":{"state":"unknown"}}]"#,
        );
        let l = load(&paths).unwrap();
        assert!(l.notices.is_empty(), "{:?}", l.notices);
        assert_eq!(l.board.sessions.len(), 1);
        assert!(!l.sessions_write_barred);
        cleanup(&dir, &paths);
    }

    /// Save then load, for every file this module owns.
    #[test]
    fn versioned_roundtrip_reloads() {
        let (dir, paths) = scratch("roundtrip");
        let mut b = Board::with_default_columns();
        b.next_key = 9;
        save_columns(&paths, &b).unwrap();
        save_sessions(&paths, &b).unwrap();
        let l = load(&paths).unwrap();
        assert!(l.notices.is_empty(), "{:?}", l.notices);
        assert_eq!(l.board.next_key, 9);
        assert_eq!(l.board.columns.len(), b.columns.len());
        cleanup(&dir, &paths);
    }

    /// T-1619 review: nothing moves onto a key another ticket keeps, and a
    /// first phase that fails partway puts every source back as it was.
    #[test]
    fn a_rekey_that_cannot_finish_its_first_phase_puts_every_ticket_back() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, paths) = scratch("rekey-back");
        write(
            &dir.join(".mesimon/board/columns.toml"),
            "next_key = 9\n[[columns]]\nname = \"TODO\"\norder = \"a0\"\n",
        );
        for key in ["T-3", "T-7", "T-8"] {
            write(
                &dir.join(format!(".mesimon/board/tickets/{key}/ticket.toml")),
                &ticket_body(key, "TODO"),
            );
        }
        let board = load(&paths).unwrap().board;
        let [three, seven] = ["T-3", "T-7"].map(|k| board.ticket_by_key(k).unwrap().clone());
        let base = dir.join(".mesimon/board/tickets");
        // Onto T-8, which no move vacates: refused before anything moves.
        let taken = [("T-3".to_string(), Ticket { short_key: "T-8".into(), ..three.clone() })];
        assert!(rekey_tickets(&paths, &taken).is_err());
        assert!(base.join("T-3/ticket.toml").exists());
        // A chain whose second source cannot take its new file: both back.
        std::fs::set_permissions(base.join("T-7"), std::fs::Permissions::from_mode(0o555)).unwrap();
        let chain = [
            ("T-3".to_string(), Ticket { short_key: "T-7".into(), ..three.clone() }),
            ("T-7".to_string(), Ticket { short_key: "T-9".into(), ..seven.clone() }),
        ];
        let Err((renamed, _, _)) = rekey_tickets(&paths, &chain) else {
            panic!("it cannot finish")
        };
        std::fs::set_permissions(base.join("T-7"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(renamed.is_empty());
        let names: Vec<String> = std::fs::read_dir(&base)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.starts_with(REKEY_PREFIX)), "{names:?}");
        let l = load(&paths).unwrap();
        assert_eq!(l.board.ticket(three.id).unwrap().short_key, "T-3");
        assert_eq!(l.board.ticket(seven.id).unwrap().short_key, "T-7");
        cleanup(&dir, &paths);
    }

    /// ASTRA (T-1627): a rename whose rollback failed is settled at once:
    /// a directory left aside lands at the key its file names and is reported
    /// as renamed, and one that cannot land is named in the error, never
    /// reported as still at its old key.
    #[test]
    fn a_failed_rekey_rollback_is_settled_and_named() {
        let (dir, paths) = scratch("rekey-settle");
        write(
            &dir.join(".mesimon/board/columns.toml"),
            "next_key = 9\n[[columns]]\nname = \"TODO\"\norder = \"a0\"\n",
        );
        for key in ["T-3", "T-4"] {
            write(
                &dir.join(format!(".mesimon/board/tickets/{key}/ticket.toml")),
                &ticket_body(key, "TODO"),
            );
        }
        let board = load(&paths).unwrap().board;
        let [three, four] = ["T-3", "T-4"].map(|k| board.ticket_by_key(k).unwrap().clone());
        let base = dir.join(".mesimon/board/tickets");
        // T-3 left aside naming T-5, its rollback failed: it lands.
        let moved = Ticket { short_key: "T-5".into(), ..three.clone() };
        let aside = base.join(format!("{REKEY_PREFIX}{}", three.id));
        std::fs::rename(base.join("T-3"), &aside).unwrap();
        save_ticket_at(&aside.join("ticket.toml"), &moved).unwrap();
        let (renamed, landed_aside, _) =
            settle_rekeys(&base, &[("T-3".into(), moved)], anyhow::anyhow!("phase two failed"));
        assert_eq!(renamed, vec![0]);
        assert!(base.join("T-5/ticket.toml").exists() && !aside.exists());
        // T-4 left aside naming T-5, which is taken now: named in the error.
        let blocked = Ticket { short_key: "T-5".into(), ..four.clone() };
        let aside = base.join(format!("{REKEY_PREFIX}{}", four.id));
        std::fs::rename(base.join("T-4"), &aside).unwrap();
        save_ticket_at(&aside.join("ticket.toml"), &blocked).unwrap();
        let (renamed, stranded, e) = settle_rekeys(
            &base,
            &[("T-4".into(), blocked.clone())],
            anyhow::anyhow!("phase two failed"),
        );
        assert!(renamed.is_empty());
        assert!(format!("{e:#}").contains("left aside (T-4 → T-5)"), "{e:#}");
        // A-M4 (T-1631): the one still aside is named by id, and its
        // writes wait until it lands.
        assert!(landed_aside.is_empty());
        assert_eq!(stranded, vec![four.id]);
        let at_old = Ticket { short_key: "T-4".into(), ..four.clone() };
        assert!(save_ticket(&paths, &at_old).is_err(), "no second directory for it");
        assert!(!base.join("T-4").exists());
        assert_eq!(land_aside(&paths, four.id), Aside::Stuck);
        std::fs::rename(base.join("T-5"), base.join("T-6")).unwrap();
        assert_eq!(land_aside(&paths, four.id), Aside::Landed("T-5".into()));
        assert_eq!(land_aside(&paths, four.id), Aside::Gone);
        save_ticket(&paths, &blocked).unwrap();
        cleanup(&dir, &paths);
    }

    /// T-1619: a chain of renames runs in two phases, notes travelling with
    /// each ticket, and a rename a crash interrupted lands on the next load.
    #[test]
    fn a_rekey_chain_moves_every_ticket_with_its_notes_and_a_crash_lands_on_load() {
        let (dir, paths) = scratch("rekey");
        write(
            &dir.join(".mesimon/board/columns.toml"),
            "next_key = 9\n[[columns]]\nname = \"TODO\"\norder = \"a0\"\n",
        );
        for key in ["T-3", "T-7"] {
            write(
                &dir.join(format!(".mesimon/board/tickets/{key}/ticket.toml")),
                &ticket_body(key, "TODO"),
            );
        }
        let mut board = load(&paths).unwrap().board;
        let three = board.ticket_by_key("T-3").unwrap().clone();
        let seven = board.ticket_by_key("T-7").unwrap().clone();
        let note = ulid::Ulid::new();
        save_note(&paths, "T-3", note, "travels").unwrap();
        let moves = [
            ("T-3".to_string(), Ticket { short_key: "T-7".into(), ..three.clone() }),
            ("T-7".to_string(), Ticket { short_key: "T-9".into(), ..seven.clone() }),
        ];
        rekey_tickets(&paths, &moves).map_err(|(_, _, e)| e).unwrap();
        board = load(&paths).unwrap().board;
        assert_eq!(board.ticket(three.id).unwrap().short_key, "T-7");
        assert_eq!(board.ticket(seven.id).unwrap().short_key, "T-9");
        assert_eq!(read_note(&paths, "T-7", note).unwrap(), "travels");
        assert!(!dir.join(".mesimon/board/tickets/T-3").exists());

        // A crash between the phases: the directory aside already names its
        // new key, and the next load lands it there.
        let base = dir.join(".mesimon/board/tickets");
        let aside = base.join(format!(".rekey-{}", seven.id));
        std::fs::rename(base.join("T-9"), &aside).unwrap();
        save_ticket_at(
            &aside.join("ticket.toml"),
            &Ticket { short_key: "T-12".into(), ..seven.clone() },
        )
        .unwrap();
        let l = load(&paths).unwrap();
        assert_eq!(l.board.ticket(seven.id).unwrap().short_key, "T-12");
        assert!(base.join("T-12/ticket.toml").exists() && !aside.exists());
        // One whose key was taken meanwhile stays aside and is said.
        let aside = base.join(format!(".rekey-{}", three.id));
        std::fs::rename(base.join("T-7"), &aside).unwrap();
        save_ticket_at(
            &aside.join("ticket.toml"),
            &Ticket { short_key: "T-12".into(), ..three.clone() },
        )
        .unwrap();
        let l = load(&paths).unwrap();
        assert!(l.board.ticket(three.id).is_none() && aside.exists());
        assert!(l.notices.iter().any(|n| n.kind == "ticket_rekey"), "{:?}", l.notices);
        cleanup(&dir, &paths);
    }

    /// A truncated columns.toml must not stop the daemon: quarantine it, keep
    /// the bytes, come up on defaults, and say so with the parser's own span.
    #[test]
    fn columns_truncated_is_quarantined_not_fatal() {
        let (dir, paths) = scratch("truncated");
        let cols = dir.join(".mesimon/board/columns.toml");
        write(&cols, "next_key = 3\n[[columns]\nname = ");
        let l = load(&paths).unwrap();
        assert_eq!(l.notices.len(), 1, "{:?}", l.notices);
        assert_eq!(l.notices[0].kind, "quarantined");
        assert!(l.notices[0].detail.is_some(), "the parser's span must survive");
        assert!(!l.board.columns.is_empty(), "came up on defaults");
        assert_eq!(quarantined(&dir.join(".mesimon/board"), "columns.toml").len(), 1);
        cleanup(&dir, &paths);
    }

    /// A conflict marker is reported as a conflict, not as a syntax error
    /// pointing at whatever line the parser happened to choke on (16 §6.2).
    #[test]
    fn columns_conflict_markers_say_conflict() {
        let (dir, paths) = scratch("conflict");
        write(
            &dir.join(".mesimon/board/columns.toml"),
            "next_key = 3\n<<<<<<< HEAD\n[[columns]]\nname = \"A\"\norder = \"a0\"\n",
        );
        let l = load(&paths).unwrap();
        assert_eq!(l.notices.len(), 1);
        let d = l.notices[0].detail.clone().unwrap();
        assert!(d.contains("merge conflict"), "{d}");
        cleanup(&dir, &paths);
    }

    /// The two prompts a conflict or a quotation can sit in, each on a board
    /// of its own: a helper's, and the merged notice's template.
    fn prompt_boards(text: &str) -> [Board; 2] {
        let mut helper = Board::with_default_columns();
        helper.tags_seeded = true;
        let mut merged = helper.clone();
        helper.helpers = vec![mesimon_core::helper::HelperDef {
            id: "h".into(),
            name: "merger".into(),
            text: text.into(),
        }];
        merged.prompts.merged = Some(text.into());
        [helper, merged]
    }

    /// T-2039: a marker a person quotes is written escaped, so no line of the
    /// file starts with one, and every road that reads it has the exact words.
    #[test]
    fn a_quoted_conflict_marker_is_never_written_at_column_zero() {
        let (dir, paths) = scratch("quoted-conflict");
        for text in [
            "Look for\n<<<<<<< HEAD\n=======\n>>>>>>> main\nin the diff.",
            "<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> main\n",
            "<<<<<<<<< HEAD\nours\n=========\ntheirs\n>>>>>>>>> main",
            "Bare ones:\n<<<<<<<\n>>>>>>>>>\nend",
            "C:\\new \\u003C \"\"\" and '''\n>>>>>>> main\n\ttab \u{7f}\u{1} \u{5e9} \\",
        ] {
            for mut b in prompt_boards(text) {
                // A neighbour with lines of its own stays as it is written now.
                b.prompts.rebase = Some("one\ntwo".into());
                save_columns(&paths, &b).unwrap();
                let file = std::fs::read_to_string(columns_file(&paths)).unwrap();
                assert_eq!(conflict_marker_line(&file), None, "{file}");
                assert!(file.contains("one\ntwo"), "{file}");
                check_columns_on_disk(&paths, &b, &file).unwrap();
                check_columns_on_disk(&paths, &b, "").unwrap();
                let l = load(&paths).unwrap();
                assert!(l.notices.is_empty(), "{:?}", l.notices);
                for read in [read_structure(&dir).unwrap(), l.board] {
                    assert_eq!(read.helpers, b.helpers);
                    assert_eq!(read.prompts, b.prompts);
                }
            }
        }
        cleanup(&dir, &paths);
    }

    /// Git's own marker at any width from seven, and nothing that only looks
    /// like one.
    #[test]
    fn a_conflict_marker_is_seven_signs_or_more_then_a_space_or_the_end() {
        for line in ["<<<<<<< HEAD", ">>>>>>> main", "<<<<<<<<< HEAD", ">>>>>>>>> main", "<<<<<<<"]
        {
            assert_eq!(conflict_marker_line(&format!("a\n{line}\nb")), Some(2), "{line}");
            assert_eq!(conflict_marker_line(&format!("a\r\n{line}\r\nb")), Some(2), "{line}");
        }
        for line in ["<<<<<< HEAD", "<<<<<<<HEAD", " <<<<<<< HEAD", "<<<<>>>> x", "=======", ""] {
            assert_eq!(conflict_marker_line(line), None, "{line}");
        }
    }

    /// T-1948's refutation, held: git merges two edits of one line inside a
    /// multi-line prompt into a file that is still TOML. Every reader finds
    /// the conflict before it parses, and neither side reaches the board.
    #[test]
    fn a_conflict_git_leaves_inside_a_prompt_is_never_loaded() {
        let (dir, paths) = scratch("git-conflict");
        let sides = ["first\nbase\nlast", "first\nours\nlast", "first\ntheirs\nlast"];
        let cases =
            [(0, "helper", 7), (1, "prompt_merged", 7), (0, "helper", 9), (1, "prompt_merged", 9)];
        for (n, prompt, width) in cases {
            for (side, text) in ["base", "ours", "theirs"].into_iter().zip(sides) {
                let b = &prompt_boards(text)[n];
                write(&dir.join(side), &columns_text(b).unwrap());
            }
            let out = crate::git::git(&dir)
                .args(["merge-file", "-p", &format!("--marker-size={width}")])
                .args(["-L", "HEAD", "-L", "base", "-L", "main"])
                .args(["ours", "base", "theirs"])
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(1), "{prompt}: one conflict");
            let bad = String::from_utf8(out.stdout).unwrap();
            let [open, mid, close] = ["<", "=", ">"].map(|sign| sign.repeat(width));
            let both = format!("\n{open} HEAD\nours\n{mid}\ntheirs\n{close} main\n");
            assert!(bad.contains(&both), "{bad}");
            toml::from_str::<ColumnsFile>(&bad).expect("still TOML, so only the scan finds it");

            let cols = columns_file(&paths);
            write(&cols, &bad);
            let says = "unresolved merge conflict at line";
            let ours = &prompt_boards(sides[1])[n];
            for written in ["", &bad] {
                let refused = check_columns_on_disk(&paths, ours, written).unwrap_err();
                assert!(refused.contains(says), "{prompt}: {refused}");
            }
            assert!(read_structure(&dir).unwrap_err().contains(says), "{prompt}");
            assert_eq!(std::fs::read_to_string(&cols).unwrap(), bad, "a read leaves it");
            let l = load(&paths).unwrap();
            assert!(l.notices[0].detail.as_ref().unwrap().contains(says), "{:?}", l.notices);
            assert!(l.board.helpers.is_empty());
            assert_eq!(l.board.prompts, Default::default());
            let aside = quarantined(&dir.join(".mesimon/board"), "columns.toml");
            assert_eq!(aside.len(), 1, "{prompt}");
            assert_eq!(std::fs::read_to_string(&aside[0]).unwrap(), bad, "kept whole");
            std::fs::remove_file(&aside[0]).unwrap();
        }
        cleanup(&dir, &paths);
    }

    /// THE data-loss regression: losing columns.toml loses next_key, and
    /// mint_ticket derives short_key from it — without recovery the next
    /// ticket mints T-1 and save_ticket overwrites the existing T-7.
    #[test]
    fn columns_quarantine_recovers_next_key() {
        let (dir, paths) = scratch("nextkey");
        write(&dir.join(".mesimon/board/columns.toml"), "not = [valid");
        write(&dir.join(".mesimon/board/tickets/T-7/ticket.toml"), &ticket_body("T-7", "TODO"));
        // A directory we cannot parse still owns its key.
        write(&dir.join(".mesimon/board/tickets/T-12/ticket.toml"), "broken = [");
        let l = load(&paths).unwrap();
        assert_eq!(l.board.next_key, 12, "must clear every key on disk");
        cleanup(&dir, &paths);
    }

    /// A ticket in a column that only the lost file knew about must stay
    /// visible — v0.1 has no Unfiled column to park it in.
    #[test]
    fn columns_quarantine_keeps_referenced_columns() {
        let (dir, paths) = scratch("readd");
        write(&dir.join(".mesimon/board/columns.toml"), "not = [valid");
        write(&dir.join(".mesimon/board/tickets/T-2/ticket.toml"), &ticket_body("T-2", "SHIPPED"));
        let l = load(&paths).unwrap();
        assert!(
            l.board.columns.iter().any(|c| c.name == "SHIPPED"),
            "columns: {:?}",
            l.board.columns.iter().map(|c| &c.name).collect::<Vec<_>>()
        );
        assert_eq!(l.board.tickets.len(), 1);
        cleanup(&dir, &paths);
    }

    /// One bad ticket excludes exactly itself (13 §13.10.3) — the others load
    /// and are never touched.
    #[test]
    fn one_bad_ticket_excludes_only_itself() {
        let (dir, paths) = scratch("oneticket");
        let base = dir.join(".mesimon/board/tickets");
        write(&base.join("T-1/ticket.toml"), &ticket_body("T-1", "TODO"));
        write(&base.join("T-2/ticket.toml"), "id = [broken");
        write(&base.join("T-3/ticket.toml"), &ticket_body("T-3", "TODO"));
        let l = load(&paths).unwrap();
        assert_eq!(l.board.tickets.len(), 2);
        assert_eq!(l.notices.iter().filter(|n| n.kind == "quarantined").count(), 1);
        assert!(base.join("T-1/ticket.toml").is_file());
        assert!(base.join("T-3/ticket.toml").is_file());
        assert_eq!(quarantined(&base.join("T-2"), "ticket.toml").len(), 1);
        cleanup(&dir, &paths);
    }

    /// A malformed sessions.json costs the session records, not the daemon.
    #[test]
    fn sessions_truncated_is_quarantined() {
        let (dir, paths) = scratch("sesstrunc");
        write(&paths.sessions_file(), r#"[{"id":"3f2b8c1e-9a4d-4e"#);
        let l = load(&paths).unwrap();
        assert!(l.board.sessions.is_empty());
        assert_eq!(l.notices.len(), 1);
        assert_eq!(l.notices[0].kind, "quarantined");
        assert!(!l.sessions_write_barred, "the path is free again");
        assert!(l.sessions_unread, "the records are not known to be gone");
        assert_eq!(quarantined(&paths.state_dir, "sessions.json").len(), 1);
        cleanup(&dir, &paths);
    }

    /// A file a NEWER mesimon wrote is valid — refuse it, do not move it, and
    /// bar writes so this build cannot silently downgrade it (16 §6.2).
    #[test]
    fn future_version_is_refused_not_quarantined() {
        let (dir, paths) = scratch("future");
        let cols = dir.join(".mesimon/board/columns.toml");
        write(&cols, "schema_version = 99\nnext_key = 4\n");
        write(&paths.sessions_file(), r#"{"schema_version":99,"sessions":[]}"#);
        let l = load(&paths).unwrap();
        assert!(cols.is_file(), "the bytes must stay where they are");
        assert!(paths.sessions_file().is_file());
        assert!(quarantined(&dir.join(".mesimon/board"), "columns.toml").is_empty());
        assert!(l.columns_write_barred);
        assert!(l.sessions_write_barred && l.sessions_unread);
        assert_eq!(l.notices.iter().filter(|n| n.kind == "future_version").count(), 2);
        assert!(l.notices[0].text.contains("99"), "{}", l.notices[0].text);
        cleanup(&dir, &paths);
    }

    #[test]
    fn older_session_records_seed_only_an_already_qualified_plan() {
        use mesimon_core::board::{Confidence, Reason, SessionState};
        let (dir, paths) = scratch("plan-routing-upgrade");
        let mut records = Vec::new();
        for (confidence, routed) in
            [(Confidence::High, None), (Confidence::Low, None), (Confidence::High, Some(false))]
        {
            let mut seat = SessionRecord::new(
                uuid::Uuid::new_v4(),
                SessionKind::Claude,
                ulid::Ulid::new(),
                vec![],
                dir.display().to_string(),
                SessionState::RequiresAction { reason: Reason::Plan },
            );
            seat.confidence = confidence;
            let mut record = serde_json::to_value(seat).unwrap();
            if let Some(routed) = routed {
                record["plan_routed"] = routed.into();
            } else {
                record.as_object_mut().unwrap().remove("plan_routed");
            }
            records.push(record);
        }
        write(&paths.sessions_file(), &serde_json::to_string(&records).unwrap());
        let loaded = load_with(&paths, false).unwrap();
        assert_eq!(
            loaded.board.sessions.iter().map(|s| s.plan_routed).collect::<Vec<_>>(),
            [Some(true), Some(false), Some(false)]
        );
        cleanup(&dir, &paths);
    }

    /// T-1593: a parked agy review is kept at load only on a seat that
    /// still waits for its wake.
    #[test]
    fn load_keeps_a_parked_agy_review_only_for_its_wake() {
        use mesimon_core::board::{SessionKind, SessionState};
        let (dir, paths) = scratch("parked-review");
        let mut board = load_with(&paths, false).unwrap().board;
        for state in [
            SessionState::Sleeping,
            SessionState::Spawning,
            SessionState::Exited { reason: mesimon_core::board::ExitReason::Killed },
        ] {
            let mut seat = SessionRecord::new(
                uuid::Uuid::new_v4(),
                SessionKind::Agy,
                ulid::Ulid::new(),
                vec!["agy".into()],
                dir.display().to_string(),
                state,
            );
            seat.agy_parked_review = Some("agy-plan/a/n:s/p.md".into());
            seat.agy_tray = vec![mesimon_core::board::AgyTray {
                lead: "a".into(),
                name: "summary.md".into(),
                feedback: false,
            }];
            board.sessions.push(seat);
        }
        save_sessions(&paths, &board).unwrap();
        let kept: Vec<_> = load(&paths)
            .unwrap()
            .board
            .sessions
            .iter()
            .map(|s| (s.state.clone(), s.agy_parked_review.is_some()))
            .collect();
        assert_eq!(kept.iter().filter(|(_, k)| *k).count(), 2, "{kept:?}");
        assert!(kept
            .iter()
            .all(|(s, k)| *k == matches!(s, SessionState::Sleeping | SessionState::Spawning)));
        // A dead seat's tray goes with it; a parked or waking one keeps
        // its conversation's (T-1640).
        let trays: Vec<_> = load(&paths)
            .unwrap()
            .board
            .sessions
            .iter()
            .map(|s| (s.state.clone(), s.agy_tray.len()))
            .collect();
        assert!(
            trays.iter().all(|(s, n)| (*n == 1) == (s.has_pane() || *s == SessionState::Sleeping)),
            "{trays:?}"
        );
        assert_eq!(trays.iter().filter(|(_, n)| *n == 1).count(), 2, "{trays:?}");
        cleanup(&dir, &paths);
    }

    #[test]
    fn provider_switch_roundtrips_without_changing_existing_session_providers() {
        use mesimon_core::board::{SessionKind, SessionState};
        let (dir, paths) = scratch("providers");
        let mut board = load_with(&paths, false).unwrap().board;
        let mut claude = SessionRecord::new(
            uuid::Uuid::new_v4(),
            SessionKind::Claude,
            ulid::Ulid::new(),
            vec!["claude".into()],
            dir.display().to_string(),
            SessionState::Sleeping,
        );
        claude.claude_session_id = Some(uuid::Uuid::new_v4());
        board.sessions.push(claude);
        board.agent_provider = AgentProvider::Codex;
        let mut codex = SessionRecord::new(
            uuid::Uuid::new_v4(),
            SessionKind::Codex,
            ulid::Ulid::new(),
            vec!["codex".into()],
            dir.display().to_string(),
            SessionState::Sleeping,
        );
        codex.codex_thread_id = Some("opaque-thread:exact-resume".into());
        codex.codex_turn_id = Some("opaque-turn:already-observed".into());
        codex.codex_generation = Some(17);
        codex.codex_observed_seq = 23;
        codex.agent_preview_path = Some("/owned/agent-preview.json".into());
        codex.observation_hold = false;
        board.sessions.push(codex);
        for provider in [AgentProvider::Codex, AgentProvider::ClaudeCode] {
            board.agent_provider = provider;
            save_columns(&paths, &board).unwrap();
            save_sessions(&paths, &board).unwrap();
            let loaded = load_with(&paths, false).unwrap();
            assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
            assert_eq!(loaded.board.agent_provider, provider);
            assert_eq!(loaded.board.sessions[0].kind, SessionKind::Claude);
            assert_eq!(loaded.board.sessions[1].kind, SessionKind::Codex);
            assert_eq!(
                loaded.board.sessions[0].claude_session_id,
                board.sessions[0].claude_session_id
            );
            assert_eq!(
                loaded.board.sessions[1].codex_thread_id.as_deref(),
                Some("opaque-thread:exact-resume")
            );
            assert!(!loaded.board.sessions[1].observation_hold);
            assert_eq!(loaded.board.sessions[1].codex_generation, Some(17));
            assert_eq!(loaded.board.sessions[1].codex_observed_seq, 23);
            assert_eq!(
                loaded.board.sessions[1].codex_turn_id.as_deref(),
                Some("opaque-turn:already-observed")
            );
            assert_eq!(
                loaded.board.sessions[1].agent_preview_path.as_deref(),
                Some("/owned/agent-preview.json")
            );
            assert!(loaded.board.sessions.iter().all(|s| s.state == SessionState::Sleeping));
        }
        // These stamps must trigger the refusal path in the preceding build,
        // before it attempts to decode the new session kind or loses selection.
        let columns: toml::Value = toml::from_str(
            &std::fs::read_to_string(paths.board_dir.join("board/columns.toml")).unwrap(),
        )
        .unwrap();
        assert!(matches!(
            verdict(columns["schema_version"].as_integer().unwrap() as u32, 4),
            Verdict::Newer(COLUMNS_SCHEMA)
        ));
        let sessions: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(paths.sessions_file()).unwrap()).unwrap();
        assert!(matches!(
            verdict(sessions["schema_version"].as_u64().unwrap() as u32, 1),
            Verdict::Newer(2)
        ));
        cleanup(&dir, &paths);
    }

    #[test]
    fn legacy_provider_files_keep_claude_and_gain_stamps_only_when_saved() {
        use mesimon_core::board::{SessionKind, SessionState};
        let (dir, paths) = scratch("legacyprovider");
        let columns = paths.board_dir.join("board/columns.toml");
        let old_columns = "schema_version = 4\nnext_key = 1\ncolumns = []\n";
        write(&columns, old_columns);
        let rec = SessionRecord::new(
            uuid::Uuid::new_v4(),
            SessionKind::Claude,
            ulid::Ulid::new(),
            Vec::new(),
            dir.display().to_string(),
            SessionState::Sleeping,
        );
        let mut old_record = serde_json::to_value(rec).unwrap();
        let object = old_record.as_object_mut().unwrap();
        object.remove("codex_thread_id");
        object.remove("observation_hold");
        object.remove("codex_generation");
        object.remove("codex_observed_seq");
        object.remove("codex_turn_id");
        object.remove("agent_preview_path");
        object.remove("pending_prefill");
        object.remove("codex_submit_sent");
        for old_sessions in [
            serde_json::json!([old_record.clone()]),
            serde_json::json!({"schema_version": 1, "sessions": [old_record]}),
        ] {
            let old_text = old_sessions.to_string();
            write(&paths.sessions_file(), &old_text);
            let loaded = load_with(&paths, false).unwrap();
            assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
            assert_eq!(loaded.board.agent_provider, AgentProvider::ClaudeCode);
            assert_eq!(loaded.board.sessions[0].kind.provider(), Some(AgentProvider::ClaudeCode));
            assert_eq!(std::fs::read_to_string(&columns).unwrap(), old_columns);
            assert_eq!(std::fs::read_to_string(paths.sessions_file()).unwrap(), old_text);
        }
        cleanup(&dir, &paths);
    }

    fn stamp_toml(path: &Path) -> u32 {
        let v: toml::Value = toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        v["schema_version"].as_integer().unwrap() as u32
    }

    /// T-1225: a file that names agy is stamped past the build before agy,
    /// which then refuses it and leaves it where it is. That build set the
    /// machine's `tiers.toml` aside over one agy tier (2026-11-14). A file
    /// that names no agy keeps the stamp that build reads.
    #[test]
    fn a_file_that_names_agy_is_stamped_past_the_build_before_it() {
        use mesimon_core::board::SessionState;
        use mesimon_core::tier::{MachineTiers, Tier};
        let (dir, paths) = scratch("agystamp");
        let refused_before =
            |found: u32, then: u32| matches!(verdict(found, then), Verdict::Newer(_));

        let tiers_path = dir.join("tiers.toml");
        let mut tiers = MachineTiers {
            default_tier: None,
            tiers: vec![Tier::builtin(AgentProvider::ClaudeCode)],
        };
        tiers.tiers[0].id = "01A".into();
        save_machine_file(&tiers_path, &tiers).unwrap();
        assert_eq!(stamp_toml(&tiers_path), MACHINE_TIERS_SCHEMA);
        let mut agy = Tier::builtin(AgentProvider::Agy);
        agy.id = "01B".into();
        tiers.tiers.push(agy.clone());
        save_machine_file(&tiers_path, &tiers).unwrap();
        assert!(refused_before(stamp_toml(&tiers_path), MACHINE_TIERS_SCHEMA));
        let back = load_machine_file::<MachineTiers>(&tiers_path);
        assert_eq!(back.body, tiers);
        assert!(back.notice.is_none() && !back.barred);

        let columns = paths.board_dir.join("board/columns.toml");
        let mut board = load_with(&paths, false).unwrap().board;
        save_columns(&paths, &board).unwrap();
        save_sessions(&paths, &board).unwrap();
        assert_eq!(stamp_toml(&columns), COLUMNS_SCHEMA);
        let sessions_stamp = || {
            let v: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(paths.sessions_file()).unwrap())
                    .unwrap();
            v["schema_version"].as_u64().unwrap() as u32
        };
        assert_eq!(sessions_stamp(), SESSIONS_SCHEMA);

        board.tiers.push(agy);
        save_columns(&paths, &board).unwrap();
        assert!(refused_before(stamp_toml(&columns), COLUMNS_SCHEMA), "a board's agy tier");
        board.tiers.clear();
        // T-1234: a column's agy mode, on a board that names agy nowhere else.
        board.columns[0].settings.agy_mode = mesimon_core::board::AgyMode::Plan;
        save_columns(&paths, &board).unwrap();
        assert!(refused_before(stamp_toml(&columns), COLUMNS_SCHEMA), "a column's agy mode");
        board.columns[0].settings.agy_mode = mesimon_core::board::AgyMode::Inherit;
        save_columns(&paths, &board).unwrap();
        assert_eq!(stamp_toml(&columns), COLUMNS_SCHEMA);
        board.agent_provider = AgentProvider::Agy;
        save_columns(&paths, &board).unwrap();
        assert!(refused_before(stamp_toml(&columns), COLUMNS_SCHEMA), "a board on agy");
        board.sessions.push(SessionRecord::new(
            uuid::Uuid::new_v4(),
            SessionKind::Agy,
            ulid::Ulid::new(),
            vec!["agy".into()],
            dir.display().to_string(),
            SessionState::Sleeping,
        ));
        save_sessions(&paths, &board).unwrap();
        assert!(refused_before(sessions_stamp(), SESSIONS_SCHEMA));

        let loaded = load_with(&paths, false).unwrap();
        assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
        assert_eq!(loaded.board.agent_provider, AgentProvider::Agy);
        assert_eq!(loaded.board.sessions[0].kind, SessionKind::Agy);
        cleanup(&dir, &paths);
    }

    #[test]
    fn column_tag_gate_tracks_registry_edits_across_reload() {
        use mesimon_core::board::TagRef;
        let (dir, paths) = scratch("tag-gate");
        let mut board = load_with(&paths, false).unwrap().board;
        let file = columns_file(&paths);
        let tag = |group, name: &str| TagRef { group, name: name.into() };
        board.register_tag(1, "Verify").unwrap();
        board.register_tag(2, "Verify").unwrap();
        board.columns[0].settings.blocked_tags = vec![tag(1, "Verify"), tag(2, "Verify")];
        board.rename_tag(1, "Verify", "Review").unwrap();
        board.move_tag(1, "Review", 3, 0).unwrap();
        board.forget_tag(2, "Verify");
        save_columns(&paths, &board).unwrap();
        assert_eq!(stamp_toml(&file), COLUMNS_SCHEMA_BLOCKED_TAGS);
        let mut board = load_with(&paths, false).unwrap().board;
        assert_eq!(board.columns[0].settings.blocked_tags, [tag(3, "Review")]);
        board.forget_tag(3, "Review");
        save_columns(&paths, &board).unwrap();
        assert_eq!(stamp_toml(&file), COLUMNS_SCHEMA);
        assert!(load_with(&paths, false).unwrap().board.columns[0]
            .settings
            .blocked_tags
            .is_empty());
        cleanup(&dir, &paths);
    }

    /// T-2032: the stamp follows the helpers, so a board without one still
    /// opens on an older build, and one with one is refused there.
    #[test]
    fn only_a_file_that_holds_a_helper_is_stamped_past_an_older_build() {
        use mesimon_core::board::SessionState;
        use mesimon_core::helper::HelperDef;
        let (dir, paths) = scratch("helpers");
        let mut board = load_with(&paths, false).unwrap().board;
        let session = |role: Option<&str>| {
            let mut rec = SessionRecord::new(
                uuid::Uuid::new_v4(),
                SessionKind::Agy,
                ulid::Ulid::new(),
                vec!["agy".into()],
                dir.display().to_string(),
                SessionState::Sleeping,
            );
            rec.role = role.map(str::to_owned);
            rec.tier = "fable".into();
            rec
        };
        let stamp = |text: &str| {
            serde_json::from_str::<serde_json::Value>(text).unwrap()["schema_version"].clone()
        };
        board.sessions.push(session(None));
        board.sessions[0].agy_startup = Some(uuid::Uuid::new_v4());
        let before = sessions_text(&board.sessions).unwrap();
        assert_eq!(stamp(&before), 4, "no helper, no bump");
        assert!(!before.contains("\"role\""));
        write(&paths.sessions_file(), &before);
        save_columns(&paths, &board).unwrap();
        let columns = columns_file(&paths);
        assert!(stamp_toml(&columns) < COLUMNS_SCHEMA_HELPERS);
        assert!(!std::fs::read_to_string(&columns).unwrap().contains("helpers"));
        let mut board = load_with(&paths, false).unwrap().board;
        assert_eq!(board.sessions.len(), 1, "a v4 file loads whole");

        board.sessions.push(session(Some("Review")));
        assert_eq!(stamp(&sessions_text(&board.sessions).unwrap()), 5);
        let def = HelperDef { id: "01A".into(), name: "Review".into(), text: "Read\nit".into() };
        board.helpers.push(def.clone());
        save_sessions(&paths, &board).unwrap();
        save_columns(&paths, &board).unwrap();
        assert_eq!(stamp_toml(&columns), COLUMNS_SCHEMA_HELPERS);
        let loaded = load_with(&paths, false).unwrap();
        assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
        assert_eq!(loaded.board.helpers, [def]);
        let back = &loaded.board.sessions[1];
        assert_eq!((back.role.as_deref(), back.tier.as_str()), (Some("Review"), "fable"));

        board.sessions.retain(|s| s.role.is_none());
        assert_eq!(stamp(&sessions_text(&board.sessions).unwrap()), 4, "and back");
        cleanup(&dir, &paths);
    }

    #[test]
    fn future_provider_files_preserve_bytes_and_bar_writes() {
        let (dir, paths) = scratch("futureprovider");
        let columns = paths.board_dir.join("board/columns.toml");
        let column_text = format!(
            "schema_version = {}\nnext_key = 1\nagent_provider = \"future_agent\"\ncolumns = []\n",
            COLUMNS_SCHEMA_HELPERS + 1
        );
        let session_text = format!(
            "{{\"schema_version\":{},\"sessions\":[{{\"kind\":\"future_agent\"}}]}}",
            SESSIONS_SCHEMA_HELPERS + 1
        );
        write(&columns, &column_text);
        write(&paths.sessions_file(), &session_text);
        let loaded = load_with(&paths, false).unwrap();
        assert!(loaded.columns_write_barred && loaded.sessions_write_barred);
        assert_eq!(loaded.notices.iter().filter(|n| n.kind == "future_version").count(), 2);
        assert_eq!(std::fs::read_to_string(&columns).unwrap(), column_text);
        assert_eq!(std::fs::read_to_string(paths.sessions_file()).unwrap(), session_text);
        assert!(quarantined(&paths.state_dir, "sessions.json").is_empty());
        cleanup(&dir, &paths);
    }

    /// A hand's words that quote a merge (T-1884): a detail holding a git
    /// conflict excerpt at column zero is written as a multi-line string, and
    /// the ticket, its hand and the answer queued on it all load back.
    #[test]
    fn a_hand_quoting_a_merge_conflict_loads_back() {
        use mesimon_core::person_hand::{AskSpec, AskState, HandResponse, OpenHand};
        let (dir, paths) = scratch("conflict-words");
        let excerpt = "Diff\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> topic";
        let mut t: Ticket = toml::from_str(
            "id = \"01J8ZQ7VJ00000000000000000\"\nshort_key = \"T-1\"\ntitle = \"t\"\n\
             column = \"TODO\"\norder = \"a0\"\ncreated_at = \"@1788046350\"\n",
        )
        .unwrap();
        t.open_hands = vec![OpenHand {
            id: "h1".into(),
            by: "agent:00000000-0000-0000-0000-000000000000".into(),
            at_ms: 1_788_046_500_000,
            reason: "Resolve conflict?".into(),
            details: AskState {
                ask: Some(AskSpec {
                    kind: "question".into(),
                    why: excerpt.into(),
                    options: Vec::new(),
                    url: None,
                    context_url: None,
                    recommend: None,
                    forge_target: None,
                }),
                revision: 1,
                status: "queued".into(),
                responses: vec![HandResponse {
                    kind: "answer".into(),
                    text: "<<<<<<< keep ours\n>>>>>>> then theirs".into(),
                    revision: 1,
                    queued_ms: 1_788_046_600_000,
                    ..serde_json::from_str("{}").unwrap()
                }],
                detail: excerpt.into(),
                detail_bytes: excerpt.len() as u64,
                ..Default::default()
            },
        }];
        save_ticket(&paths, &t).unwrap();
        let loaded = load(&paths).unwrap();
        assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
        let back = loaded.board.tickets.iter().find(|b| b.id == t.id).expect("the ticket loads");
        assert_eq!(back.open_hands, t.open_hands, "its hand, detail and queued answer");
        assert!(std::fs::read_to_string(ticket_path(&paths, "T-1"))
            .unwrap()
            .contains("\n<<<<<<< HEAD"));
        // A conflict git left in the file is still named one.
        let tp = ticket_path(&paths, "T-1");
        let text = std::fs::read_to_string(&tp).unwrap();
        write(&tp, &format!("<<<<<<< HEAD\n{text}=======\n{text}>>>>>>> topic\n"));
        let again = load(&paths).unwrap();
        assert!(again.board.tickets.is_empty());
        let said = again.notices.iter().filter_map(|n| n.detail.clone()).collect::<String>();
        assert!(said.contains("unresolved merge conflict at line 1"), "{said}");
        cleanup(&dir, &paths);
    }

    /// T-2032: a ticket with a helper's mark up is stamped past the build that
    /// would drop it, whichever person's hands it holds beside it, and takes
    /// its earlier stamp back once the last mark is down.
    #[test]
    fn only_a_ticket_with_a_helpers_mark_is_stamped_past_an_older_build() {
        use mesimon_core::board::Raised;
        use mesimon_core::person_hand::{AskSpec, OpenHand};
        let (dir, paths) = scratch("helper-hands");
        let hand = |ask: bool| {
            let mut hand = OpenHand { id: "h1".into(), ..Default::default() };
            hand.details.ask = ask.then(|| AskSpec {
                kind: "question".into(),
                why: "it decides the key".into(),
                options: Vec::new(),
                url: None,
                context_url: None,
                recommend: None,
                forge_target: None,
            });
            hand
        };
        let mark = |n: u128| Raised {
            at: "@1788046350".into(),
            by: format!("agent:{}", uuid::Uuid::from_u128(n)),
            reason: "which key?".into(),
            for_crown: true,
        };
        let tp = ticket_path(&paths, "T-1");
        for (open_hands, plain) in [
            (vec![], TICKET_SCHEMA),
            (vec![hand(false)], TICKET_SCHEMA_HANDS),
            (vec![hand(true)], TICKET_SCHEMA_ANSWERS),
        ] {
            let body = ticket_body("T-1", "TODO");
            let mut t = toml::from_str::<TicketFile>(&body).unwrap().ticket;
            t.open_hands = open_hands;
            save_ticket(&paths, &t).unwrap();
            assert_eq!(stamp_toml(&tp), plain, "no helper's mark, no bump");

            t.helper_hands = vec![mark(1), mark(2)];
            save_ticket(&paths, &t).unwrap();
            assert_eq!(stamp_toml(&tp), TICKET_SCHEMA_HELPERS, "over {plain}");
            // The build before this one read up to 9: it skips the ticket.
            assert!(matches!(verdict(stamp_toml(&tp), 9), Verdict::Newer(10)));
            let loaded = load(&paths).unwrap();
            assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
            assert_eq!(loaded.board.tickets[0].helper_hands, t.helper_hands);
            assert_eq!(loaded.board.tickets[0].open_hands, t.open_hands);

            t.helper_hands.pop();
            save_ticket(&paths, &t).unwrap();
            assert_eq!(stamp_toml(&tp), TICKET_SCHEMA_HELPERS, "one is still up");
            t.helper_hands.clear();
            save_ticket(&paths, &t).unwrap();
            assert_eq!(stamp_toml(&tp), plain, "and back");

            // A helper's note alone (T-2033): its mark is lost on an older
            // build too, and any other note asks for nothing.
            let note = |helper: Option<&str>| {
                toml::from_str::<mesimon_core::board::NoteMeta>(&format!(
                    "id = \"{}\"\ncreated_at = \"@1\"\n{}",
                    ulid::Ulid::new(),
                    helper.map(|h| format!("helper = \"{h}\"")).unwrap_or_default()
                ))
                .unwrap()
            };
            t.notes = vec![note(None)];
            save_ticket(&paths, &t).unwrap();
            assert_eq!(stamp_toml(&tp), plain, "the ticket's own note");
            t.notes.push(note(Some("Review")));
            save_ticket(&paths, &t).unwrap();
            assert_eq!(stamp_toml(&tp), TICKET_SCHEMA_HELPERS, "a helper's note over {plain}");
            assert_eq!(load(&paths).unwrap().board.tickets[0].notes, t.notes);
            t.notes.pop();
            save_ticket(&paths, &t).unwrap();
            assert_eq!(stamp_toml(&tp), plain, "gone with the note");
        }

        // A build that skips a ticket leaves its file as it was.
        let body = ticket_body("T-1", "TODO");
        let newer = format!("schema_version = {}\n{body}", TICKET_SCHEMA_ASSISTANT + 1);
        write(&tp, &newer);
        let loaded = load(&paths).unwrap();
        assert!(loaded.board.tickets.is_empty());
        assert_eq!(loaded.notices[0].kind, "future_version");
        assert_eq!(std::fs::read_to_string(&tp).unwrap(), newer);
        cleanup(&dir, &paths);
    }

    /// T-2066: a ticket whose hand holds an assistant's answer not yet
    /// confirmed with its asker is stamped past every build that would drop
    /// whose answer it is, and takes its earlier stamp back once the answer
    /// is delivered or off the hand.
    #[test]
    fn only_a_ticket_with_an_assistants_undelivered_answer_is_stamped_past_an_older_build() {
        use mesimon_core::person_hand::{
            AskSpec, AssistantHandOrigin, HandResponse, HandStatus, OpenHand,
        };
        let (dir, paths) = scratch("assistant-hands");
        let tp = ticket_path(&paths, "T-1");
        let response = |assistant: bool| HandResponse {
            paired: None,
            assistant: assistant.then(|| AssistantHandOrigin {
                grant: "aa".into(),
                device: "bb".into(),
                assistant: "01A".into(),
                name: "Claude".into(),
                operation: uuid::Uuid::from_u128(7),
            }),
            kind: "answer".into(),
            text: "Ship it".into(),
            operation: uuid::Uuid::from_u128(8),
            revision: 1,
            recipient: None,
            position: 0,
            queued_ms: 5,
            frame: None,
            pane: None,
            note: None,
            wire_key: None,
            sent_ms: Some(6),
        };
        let hand = |assistant: bool, status: HandStatus| {
            let mut hand = OpenHand { id: "h1".into(), ..Default::default() };
            hand.details.ask = Some(AskSpec {
                kind: "question".into(),
                why: "it decides the key".into(),
                options: Vec::new(),
                url: None,
                context_url: None,
                recommend: None,
                forge_target: None,
            });
            hand.details.revision = 2;
            hand.details.status = status;
            hand.details.responses = vec![response(assistant)];
            hand
        };
        let body = ticket_body("T-1", "TODO");
        let mut t = toml::from_str::<TicketFile>(&body).unwrap().ticket;
        for status in [HandStatus::Sending, HandStatus::DeliveryUnknown, HandStatus::Queued] {
            t.open_hands = vec![hand(true, status.clone())];
            save_ticket(&paths, &t).unwrap();
            assert_eq!(stamp_toml(&tp), TICKET_SCHEMA_ASSISTANT, "{status:?}");
            // The build before this one read up to 10: it skips the ticket
            // and leaves the file as it is.
            assert!(matches!(verdict(stamp_toml(&tp), TICKET_SCHEMA_HELPERS), Verdict::Newer(11)));
            let loaded = load(&paths).unwrap();
            assert!(loaded.notices.is_empty(), "{:?}", loaded.notices);
            assert_eq!(loaded.board.tickets[0].open_hands, t.open_hands, "the origin round-trips");
            // The person's own answer at the same stage asks for nothing.
            t.open_hands = vec![hand(false, status)];
            save_ticket(&paths, &t).unwrap();
            assert_eq!(stamp_toml(&tp), TICKET_SCHEMA_ANSWERS);
        }
        // Delivered, or open again with the answer off the hand: back.
        t.open_hands = vec![hand(true, HandStatus::Delivered)];
        save_ticket(&paths, &t).unwrap();
        assert_eq!(stamp_toml(&tp), TICKET_SCHEMA_ANSWERS);
        let mut open = hand(false, HandStatus::Open);
        open.details.responses.clear();
        t.open_hands = vec![open];
        save_ticket(&paths, &t).unwrap();
        assert_eq!(stamp_toml(&tp), TICKET_SCHEMA_ANSWERS);
        cleanup(&dir, &paths);
    }

    /// Loading twice must not quarantine twice or re-notice: the bad file is
    /// gone after the first pass, and nothing reads a quarantined name.
    #[test]
    fn quarantined_files_are_not_reloaded() {
        let (dir, paths) = scratch("twice");
        write(&dir.join(".mesimon/board/columns.toml"), "not = [valid");
        let first = load(&paths).unwrap();
        assert_eq!(first.notices.len(), 1);
        let second = load(&paths).unwrap();
        assert!(second.notices.is_empty(), "{:?}", second.notices);
        assert_eq!(quarantined(&dir.join(".mesimon/board"), "columns.toml").len(), 1);
        cleanup(&dir, &paths);
    }

    /// Repeated failures must never collide on one name.
    #[test]
    fn quarantine_names_do_not_collide() {
        let (dir, paths) = scratch("collide");
        let f = dir.join(".mesimon/board/columns.toml");
        write(&f, "a");
        let one = quarantine(&f).unwrap();
        write(&f, "b");
        let two = quarantine(&f).unwrap();
        assert_ne!(one, two, "same-millisecond quarantines must not share a name");
        assert_eq!(std::fs::read_to_string(&one).unwrap(), "a", "first file's bytes survive");
        assert_eq!(std::fs::read_to_string(&two).unwrap(), "b");
        cleanup(&dir, &paths);
    }

    /// A pre-M4 ticket.toml (the 6 original keys, no `workspace`) must keep
    /// parsing — load() hard-fails on parse errors, so defaults ARE the migration.
    #[test]
    fn m3_ticket_toml_parses() {
        let m3 = r#"
id = "01J8ZQ7VJ00000000000000000"
short_key = "T-3"
title = "old ticket"
column = "TODO"
order = "a0"
created_at = "@1788046350"
"#;
        let t: Ticket = toml::from_str(m3).unwrap();
        assert!(t.workspace.is_none());
        assert!(t.archived.is_none());
        assert!(!t.workspace_defaulted);
        assert_eq!(t.asks_sent, 0);
        assert_eq!(t.workspace_strategy(), mesimon_core::board::WorkspaceStrategy::SharedCheckout);
    }

    /// A pre-tags `ticket.toml` still parses: the `#[serde(default)]` IS the
    /// migration. The stakes are no longer a dead daemon — a missing default
    /// now quarantines the user's file — which is why this fixture exists for
    /// every field added to `Ticket`.
    #[test]
    fn pre_tags_ticket_toml_parses() {
        let m4 = r#"
id = "01J8ZQ7VJ00000000000000000"
short_key = "T-4"
title = "untagged"
column = "TODO"
order = "a0"
created_at = "@1788046350"
workspace = "worktree"
"#;
        let t: Ticket = toml::from_str(m4).unwrap();
        assert!(t.tags.is_empty());
        assert!(t.archived.is_none());
        assert!(t.notes.is_empty());
    }

    /// A pre-notes ticket (v1 with tags) still parses, and a note's own
    /// optional fields default: `name`/`rev`/`*_by` were all born together,
    /// but the fixture is cheap and the failure mode is a quarantined file.
    #[test]
    fn pre_notes_ticket_toml_parses() {
        let alpha8 = r#"
schema_version = 1
id = "01J8ZQ7VJ00000000000000000"
short_key = "T-4"
title = "tagged"
column = "TODO"
order = "a0"
created_at = "@1788046350"

[[tags]]
name = "BUG"
group = 1
"#;
        let f: TicketFile = toml::from_str(alpha8).unwrap();
        assert_eq!(f.ticket.tags.len(), 1);
        assert!(f.ticket.notes.is_empty());
        let sparse = r#"
id = "01J8ZQ7VJ00000000000000000"
short_key = "T-4"
title = "t"
column = "TODO"
order = "a0"
created_at = "@1"

[[notes]]
id = "01J8ZQ7VJ00000000000000001"
created_at = "@2"
"#;
        let t: Ticket = toml::from_str(sparse).unwrap();
        assert_eq!(t.previous_column, None, "old files have no remembered stay");
        assert_eq!(t.notes.len(), 1);
        assert_eq!(t.notes[0].rev, 0);
        assert_eq!(t.notes[0].name, "");
    }

    /// A v2 ticket — a plain `[archived]` with no deadline — still parses,
    /// and the snooze fields default to "not a snooze, not woke". The other
    /// direction: a snoozed ticket round-trips through the stamped wrapper
    /// with `woke_at` among the scalars and the deadline inside the table.
    #[test]
    fn pre_snooze_ticket_toml_parses() {
        let alpha12 = r#"
schema_version = 2
id = "01J8ZQ7VJ00000000000000000"
short_key = "T-4"
title = "parked"
column = "TODO"
order = "a0"
created_at = "@1788046350"
entered_at = "@1788046360"

[[tags]]
name = "BUG"
group = 1

[archived]
at = "@1788046400"
by = "local"
"#;
        let f: TicketFile = toml::from_str(alpha12).unwrap();
        assert_eq!(f.schema_version, 2);
        let a = f.ticket.archived.as_ref().expect("archived");
        assert_eq!((a.until.as_deref(), a.needs_you), (None, false));
        assert!(!f.ticket.is_woke());
        assert_eq!(f.ticket.snooze_until_secs(), None);

        let mut t = f.ticket.clone();
        t.woke_at = Some("@1788046500".into());
        t.archived = Some(mesimon_core::board::Archived {
            at: "@1788046400".into(),
            by: "local".into(),
            until: Some("@1788050000".into()),
            needs_you: true,
        });
        let f = TicketFile { schema_version: TICKET_SCHEMA, ticket: t.clone() };
        let s = toml::to_string_pretty(&f).unwrap();
        assert!(s.find("woke_at").unwrap() < s.find("[[tags]]").unwrap(), "{s}");
        assert!(s.find("[archived]").unwrap() < s.find("until").unwrap(), "{s}");
        let back: TicketFile = toml::from_str(&s).unwrap();
        assert_eq!(back.ticket.archived, t.archived);
        assert_eq!(back.ticket.snooze_until_secs(), Some(1788050000));
        assert!(back.ticket.is_woke());
        // Not a snooze: neither key is written, so the file reads as it did.
        let plain = TicketFile { schema_version: TICKET_SCHEMA, ticket: f.ticket.clone() };
        let mut plain = plain;
        plain.ticket.woke_at = None;
        plain.ticket.archived = Some(mesimon_core::board::Archived {
            at: "@1".into(),
            by: "local".into(),
            until: None,
            needs_you: false,
        });
        let s = toml::to_string_pretty(&plain).unwrap();
        assert!(!s.contains("until") && !s.contains("needs_you") && !s.contains("woke_at"), "{s}");
    }

    /// `[raised]` is a TABLE (T-107), so it belongs with the tables: after
    /// every scalar and before `[[tags]]`. A scalar serialized after a table
    /// errors outright, which is what makes the serializer the judge here.
    #[test]
    fn a_raised_hand_serializes_with_the_tables() {
        let t = Ticket {
            id: ulid::Ulid(11),
            short_key: "T-11".into(),
            title: "asked".into(),
            column: "REVIEW".into(),
            order: "a0".into(),
            created_at: "@0".into(),
            created_by: String::new(),
            created_from: None,
            entered_at: None,
            previous_column: Some(mesimon_core::board::ColumnStay {
                column: "IN PROGRESS".into(),
                seconds: 3661,
            }),
            last_agent_wake_at: None,
            woke_at: None,
            manual_merge: false,
            execution_policy: Default::default(),
            workspace_defaulted: false,
            asks_sent: 0,
            ask_baseline: 0,
            first_ask_ms: None,
            ask_landing_id: Some(String::new()),
            prs_aside: Vec::new(),
            work_counts: Default::default(),
            tier: None,
            import_origin: None,
            assistant: Default::default(),
            envelope: None,
            raised: Some(mesimon_core::board::Raised {
                for_crown: false,
                at: "@1788046500".into(),
                by: "agent:00000000-0000-0000-0000-000000000000".into(),
                reason: "which auth provider?".into(),
            }),
            helper_hands: Vec::new(),
            open_hands: Vec::new(),
            closed_hands: Vec::new(),
            // A phone's ticket, picked up at the desk (T-497): another table.
            picked: Some(mesimon_core::board::PickedUp {
                at: "@1788046600".into(),
                by: mesimon_core::board::PICKED_AT_DESK.into(),
            }),
            // A worktree strategy is a scalar and sits before it; a tag is a
            // table and sits after. Both present, so the order is real.
            workspace: Some(mesimon_core::board::WorkspaceStrategy::SharedCheckout),
            tags: vec![mesimon_core::board::TagRef { name: "BUG".into(), group: 1 }],
            notes: Vec::new(),
            archived: None,
        };
        let f = TicketFile { schema_version: TICKET_SCHEMA, ticket: t.clone() };
        let s = toml::to_string_pretty(&f).expect("a scalar after a table would error here");
        assert!(s.find("[raised]").unwrap() < s.find("[[tags]]").unwrap(), "{s}");
        assert!(s.find("[picked]").unwrap() < s.find("[[tags]]").unwrap(), "{s}");
        let back: TicketFile = toml::from_str(&s).unwrap();
        assert_eq!(back.ticket.previous_column, t.previous_column);
        assert_eq!(back.ticket.raised, t.raised);
        assert_eq!(back.ticket.picked, t.picked);
        assert!(back.ticket.has_open_hand());
        // No hand, no key — an older build's file and this one agree.
        let mut plain = f;
        plain.ticket.raised = None;
        plain.ticket.picked = None;
        let s = toml::to_string_pretty(&plain).unwrap();
        assert!(!s.contains("raised") && !s.contains("picked"), "{s}");
        // Phase 1: a native write with an open or a retained closed hand is
        // the v8 shape, its arrays of tables after every scalar.
        let (dir, paths) = scratch("v8-hands");
        let mut native = plain.ticket.clone();
        native.open_hands = vec![mesimon_core::person_hand::OpenHand {
            id: "h1".into(),
            by: "agent:00000000-0000-0000-0000-000000000000".into(),
            at_ms: 1_788_046_500_000,
            reason: "which auth provider?".into(),
            ..Default::default()
        }];
        save_ticket(&paths, &native).unwrap();
        let s = std::fs::read_to_string(ticket_path(&paths, &native.short_key)).unwrap();
        assert!(s.starts_with("schema_version = 8"), "{s}");
        assert!(s.find("[[open_hands]]").unwrap() < s.find("[[tags]]").unwrap(), "{s}");
        let back: TicketFile = toml::from_str(&s).unwrap();
        assert_eq!(back.ticket.open_hands, native.open_hands);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `[[notes]]` is another array of tables: after `[[tags]]`, before
    /// `[archived]`. The serializer that writes the file is the judge.
    #[test]
    fn notes_serialize_after_tags_and_before_archived() {
        let mut t = Ticket {
            id: ulid::Ulid(9),
            short_key: "T-9".into(),
            title: "noted".into(),
            column: "DONE".into(),
            order: "a0".into(),
            created_at: "@0".into(),
            created_by: String::new(),
            created_from: None,
            entered_at: None,
            previous_column: None,
            picked: None,
            last_agent_wake_at: None,
            woke_at: None,
            manual_merge: false,
            execution_policy: Default::default(),
            workspace_defaulted: false,
            asks_sent: 0,
            ask_baseline: 0,
            first_ask_ms: None,
            ask_landing_id: Some(String::new()),
            prs_aside: Vec::new(),
            work_counts: Default::default(),
            tier: None,
            import_origin: None,
            assistant: Default::default(),
            envelope: None,
            raised: None,
            helper_hands: Vec::new(),
            open_hands: Vec::new(),
            closed_hands: Vec::new(),
            workspace: None,
            tags: Vec::new(),
            notes: vec![mesimon_core::board::NoteMeta {
                id: ulid::Ulid(10),
                name: "Why".into(),
                rev: 3,
                created_at: "@1".into(),
                created_by: "local".into(),
                edited_at: "@2".into(),
                edited_by: "agent:00000000-0000-0000-0000-000000000000".into(),
                helper: None,
                artifact: None,
            }],
            archived: Some(mesimon_core::board::Archived {
                at: "@3".into(),
                by: "local".into(),
                until: None,
                needs_you: false,
            }),
        };
        t.set_tag(1, Some("BUG".into()));
        let f = TicketFile { schema_version: TICKET_SCHEMA, ticket: t.clone() };
        let s = toml::to_string_pretty(&f).unwrap();
        let back: TicketFile = toml::from_str(&s).unwrap();
        assert_eq!(back.ticket.notes, t.notes);
        assert_eq!(back.ticket.tags, t.tags);
        assert_eq!(back.ticket.archived, t.archived);
        assert!(s.find("[[tags]]").unwrap() < s.find("[[notes]]").unwrap());
        assert!(s.find("[[notes]]").unwrap() < s.find("[archived]").unwrap());
    }

    /// Tags AND archived together, round-tripped through the serializer that
    /// actually writes the file. `[[tags]]` is an array of tables and
    /// `[archived]` is a table: tables may follow tables, but a scalar after
    /// either errors — so this is the test that catches `tags` being declared
    /// in the wrong place in the struct.
    #[test]
    fn tags_serialize_before_the_archived_table() {
        let mut t = Ticket {
            id: ulid::Ulid(9),
            short_key: "T-9".into(),
            title: "tagged".into(),
            column: "DONE".into(),
            order: "a0".into(),
            created_at: "@0".into(),
            created_by: String::new(),
            created_from: None,
            entered_at: None,
            previous_column: None,
            picked: None,
            last_agent_wake_at: None,
            woke_at: None,
            manual_merge: false,
            execution_policy: Default::default(),
            workspace_defaulted: false,
            asks_sent: 0,
            ask_baseline: 0,
            first_ask_ms: None,
            ask_landing_id: Some(String::new()),
            prs_aside: Vec::new(),
            work_counts: Default::default(),
            tier: None,
            import_origin: None,
            assistant: Default::default(),
            envelope: None,
            raised: None,
            helper_hands: Vec::new(),
            open_hands: Vec::new(),
            closed_hands: Vec::new(),
            workspace: Some(mesimon_core::board::WorkspaceStrategy::Worktree),
            tags: Vec::new(),
            notes: Vec::new(),
            archived: Some(mesimon_core::board::Archived {
                at: "@1788046350".into(),
                by: "local".into(),
                until: None,
                needs_you: false,
            }),
        };
        t.set_tag(1, Some("BUG".into()));
        t.set_tag(2, Some("STAGING".into()));

        let s = toml::to_string_pretty(&t).unwrap();
        let back: Ticket = toml::from_str(&s).unwrap();
        assert_eq!(back.tags, t.tags);
        assert_eq!(back.archived, t.archived);
        // And the stamped wrapper the daemon actually writes.
        let f = TicketFile { schema_version: TICKET_SCHEMA, ticket: t.clone() };
        let s = toml::to_string_pretty(&f).unwrap();
        let back: TicketFile = toml::from_str(&s).unwrap();
        assert_eq!(back.ticket.tags, t.tags);
        assert_eq!(back.ticket.archived, t.archived);
    }

    /// A ticket with BOTH optional fields round-trips — `[archived]` is a
    /// table, so it must serialize last or to_string_pretty errors. This is
    /// the test that catches wrong struct field order.
    #[test]
    fn archived_table_roundtrips() {
        let t = Ticket {
            id: ulid::Ulid(8),
            short_key: "T-8".into(),
            title: "arch".into(),
            column: "DONE".into(),
            order: "a0".into(),
            created_at: "@0".into(),
            created_by: String::new(),
            created_from: None,
            entered_at: None,
            previous_column: None,
            picked: None,
            last_agent_wake_at: None,
            woke_at: None,
            manual_merge: false,
            execution_policy: Default::default(),
            workspace_defaulted: false,
            asks_sent: 0,
            ask_baseline: 0,
            first_ask_ms: None,
            ask_landing_id: Some(String::new()),
            prs_aside: Vec::new(),
            work_counts: Default::default(),
            tier: None,
            import_origin: None,
            assistant: Default::default(),
            envelope: None,
            raised: None,
            helper_hands: Vec::new(),
            open_hands: Vec::new(),
            closed_hands: Vec::new(),
            workspace: Some(mesimon_core::board::WorkspaceStrategy::Worktree),
            tags: Vec::new(),
            notes: Vec::new(),
            archived: Some(mesimon_core::board::Archived {
                at: "@1788046350".into(),
                by: "local".into(),
                until: None,
                needs_you: false,
            }),
        };
        let s = toml::to_string_pretty(&t).unwrap();
        let back: Ticket = toml::from_str(&s).unwrap();
        assert_eq!(back.archived, t.archived);
        assert_eq!(back.column, "DONE");
    }

    /// `doctor`'s count (T-481): an archive counts, a snooze and a board
    /// ticket do not, and a file that does not parse is skipped, not moved.
    #[test]
    fn read_archived_counts_archives_only_and_touches_nothing() {
        let (dir, paths) = scratch("read-archived");
        let tickets = paths.board_dir.join("board/tickets");
        let archived = "[archived]\nat = \"@1\"\nby = \"local\"\n";
        write(
            &tickets.join("T-1/ticket.toml"),
            &format!("{}{archived}", ticket_body("T-1", "DONE")),
        );
        write(
            &tickets.join("T-2/ticket.toml"),
            &format!("{}{archived}until = \"@9999999999\"\n", ticket_body("T-2", "DONE")),
        );
        write(&tickets.join("T-3/ticket.toml"), &ticket_body("T-3", "TODO"));
        write(&tickets.join("T-4/ticket.toml"), "not = [toml");
        let got = read_archived(&paths);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got.contains(&"01J8ZQ7VJ00000000000000001".parse().unwrap()));
        assert!(tickets.join("T-4/ticket.toml").is_file(), "no quarantine from a read");
        cleanup(&dir, &paths);
    }

    /// A hand-written ticket.toml with the trailing `[archived]` table parses.
    #[test]
    fn archived_toml_parses() {
        let m5 = r#"
id = "01J8ZQ7VJ00000000000000000"
short_key = "T-9"
title = "archived ticket"
column = "REVIEW"
order = "a0"
created_at = "@1788046350"

[archived]
at = "@1788050000"
by = "local"
"#;
        let t: Ticket = toml::from_str(m5).unwrap();
        assert!(t.is_archived());
        assert_eq!(t.column, "REVIEW");
    }

    /// THE GATE on the `TicketFile { schema_version, #[serde(flatten)] ticket }`
    /// shape: `#[serde(flatten)]` serializes through a map, and toml errors on
    /// any scalar emitted after a table. If this fails, the stamp has to move
    /// onto `Ticket` itself as its first field.
    #[test]
    fn ticket_file_schema_precedes_archived_table() {
        let tf = TicketFile {
            schema_version: TICKET_SCHEMA,
            ticket: Ticket {
                id: ulid::Ulid(11),
                short_key: "T-11".into(),
                title: "stamped".into(),
                column: "DONE".into(),
                order: "a0".into(),
                created_at: "@0".into(),
                created_by: String::new(),
                created_from: None,
                entered_at: None,
                previous_column: None,
                picked: None,
                last_agent_wake_at: None,
                woke_at: None,
                manual_merge: false,
                execution_policy: Default::default(),
                workspace_defaulted: false,
                asks_sent: 0,
                ask_baseline: 0,
                first_ask_ms: None,
                ask_landing_id: Some(String::new()),
                prs_aside: Vec::new(),
                work_counts: Default::default(),
                tier: None,
                import_origin: None,
                assistant: Default::default(),
                envelope: None,
                raised: None,
                helper_hands: Vec::new(),
                open_hands: Vec::new(),
                closed_hands: Vec::new(),
                workspace: Some(mesimon_core::board::WorkspaceStrategy::Worktree),
                tags: Vec::new(),
                notes: Vec::new(),
                archived: Some(mesimon_core::board::Archived {
                    at: "@1788050000".into(),
                    by: "local".into(),
                    until: None,
                    needs_you: false,
                }),
            },
        };
        let s = toml::to_string_pretty(&tf).unwrap();
        assert!(
            s.find("schema_version").unwrap() < s.find("[archived]").unwrap(),
            "stamp must precede the table:\n{s}"
        );
        let back: TicketFile = toml::from_str(&s).unwrap();
        assert_eq!(back.schema_version, TICKET_SCHEMA);
        assert_eq!(back.ticket.archived, tf.ticket.archived);
        assert_eq!(back.ticket.short_key, "T-11");
    }

    /// A v1 columns.toml (no registry) still loads, and the tag list defaults
    /// to empty at the file level — the starter offer is `load`'s, and it is
    /// what `tags_seeded` absent means: the offer is still owed.
    #[test]
    fn v1_columns_file_loads_without_a_registry() {
        let v1 = r#"
schema_version = 1
next_key = 7

[[columns]]
name = "TODO"
order = "a0"
"#;
        let cf: ColumnsFile = toml::from_str(v1).unwrap();
        assert_eq!(cf.schema_version, 1);
        assert_eq!(cf.next_key, 7);
        assert!(cf.tags.is_empty());
        assert!(!cf.tags_seeded);
    }

    fn starter_names(b: &Board) -> Vec<&str> {
        b.group_tags(mesimon_core::board::STARTER_GROUP)
    }

    /// A fresh board opens with the three starters on group 1, each with its
    /// hand-picked colour, and the file says the offer was made.
    #[test]
    fn a_fresh_board_gets_the_starter_tags_once() {
        let (dir, paths) = scratch("seedfresh");
        let l = load(&paths).unwrap();
        assert!(l.notices.is_empty(), "{:?}", l.notices);
        assert_eq!(starter_names(&l.board), vec!["BUG", "FEATURE", "CHANGE"]);
        for (name, color) in mesimon_core::board::STARTER_TAGS {
            let def = l.board.tag_def(mesimon_core::board::STARTER_GROUP, name).unwrap();
            assert_eq!(def.color, Some(color), "{name} carries a chosen colour, not a hash");
        }
        assert!(l.board.tags_seeded);
        let text = std::fs::read_to_string(dir.join(".mesimon/board/columns.toml")).unwrap();
        assert!(text.contains("tags_seeded = true"), "{text}");
        assert_eq!(text.matches("[[tags]]").count(), 3);

        // Forgetting all three is respected: the next load seeds nothing.
        let mut b = l.board.clone();
        b.tags.clear();
        save_columns(&paths, &b).unwrap();
        let again = load(&paths).unwrap();
        assert!(again.board.tags.is_empty(), "the starters must not come back");
        assert!(again.board.tags_seeded);
        cleanup(&dir, &paths);
    }

    /// A board written before the stamp existed: with a vocabulary of its own
    /// it is left alone (only stamped); with none it gets the offer.
    #[test]
    fn an_existing_board_is_offered_the_starters_only_when_it_has_no_tags() {
        let (dir, paths) = scratch("seedexisting");
        let cols = dir.join(".mesimon/board/columns.toml");
        write(
            &cols,
            r#"schema_version = 2
next_key = 4

[[columns]]
name = "TODO"
order = "a0"

[[tags]]
name = "OWN"
group = 1
"#,
        );
        let l = load(&paths).unwrap();
        assert_eq!(starter_names(&l.board), vec!["OWN"], "a vocabulary is never added to");
        assert!(l.board.tags_seeded);
        assert!(std::fs::read_to_string(&cols).unwrap().contains("tags_seeded = true"));

        write(
            &cols,
            r#"schema_version = 2
next_key = 4

[[columns]]
name = "TODO"
order = "a0"
"#,
        );
        let l = load(&paths).unwrap();
        assert_eq!(starter_names(&l.board), vec!["BUG", "FEATURE", "CHANGE"]);
        assert_eq!(l.board.next_key, 4, "the rest of the file is untouched");
        cleanup(&dir, &paths);
    }

    /// A file written before T-217 has neither switch. The agent tools must
    /// read as ON — the shipped behaviour — and the CLAUDE.md offer as
    /// unanswered. This is the whole reason `mcp_tools` names a serde default
    /// instead of riding `bool`'s.
    #[test]
    fn a_file_without_the_switches_reads_as_tools_on_and_never_ignored() {
        let (dir, paths) = scratch("t217compat");
        let cols = dir.join(".mesimon/board/columns.toml");
        write(
            &cols,
            r#"schema_version = 2
next_key = 4
tags_seeded = true

[[columns]]
name = "TODO"
order = "a0"
"#,
        );
        let l = load(&paths).unwrap();
        assert!(l.board.mcp_tools, "an absent switch is not a switch turned off");
        assert!(!l.board.claude_md_ignored);
        assert!(l.board.system_prompt, "and an absent brief is on (T-816)");
        assert!(!l.columns_write_barred, "a v2 file is still ours to write");
        cleanup(&dir, &paths);
    }

    /// And an unreadable file falls back to defaults, which must ALSO read as
    /// tools on: `Board`'s hand-written `Default` is what carries that, and a
    /// derived one would have made a corrupt file look like a user's choice.
    #[test]
    fn the_default_board_has_the_tools_on() {
        assert!(Board::default().mcp_tools);
        assert!(Board::with_default_columns().mcp_tools);
        assert!(!Board::default().claude_md_ignored);
        assert!(Board::default().system_prompt, "the brief is on by default (T-816)");
    }

    /// An off written by a build that wrote the switch either way reads as on
    /// unless a person answered (T-816): turning it off and putting the offer
    /// away both stamp `claude_md_ignored`.
    #[test]
    fn an_unanswered_off_reads_as_on_and_an_answered_one_stays() {
        let (dir, paths) = scratch("t816brief");
        let cols = dir.join(".mesimon/board/columns.toml");
        for (ignored, want) in [(false, true), (true, false)] {
            write(
                &cols,
                &format!(
                    "schema_version = {COLUMNS_SCHEMA}\nnext_key = 4\ntags_seeded = true\n\
                     system_prompt = false\nclaude_md_ignored = {ignored}\n\n\
                     [[columns]]\nname = \"TODO\"\norder = \"a0\"\n"
                ),
            );
            assert_eq!(load(&paths).unwrap().board.system_prompt, want, "ignored {ignored}");
            assert_eq!(read_columns_scalars(&paths).system_prompt, want, "doctor agrees");
        }
        cleanup(&dir, &paths);
    }

    /// The stamp survives the round trip, so "never ask again" is never asked
    /// again after a restart.
    #[test]
    fn the_switches_round_trip_through_the_file() {
        let (dir, paths) = scratch("t217trip");
        let mut l = load(&paths).unwrap();
        l.board.mcp_tools = false;
        l.board.claude_md_ignored = true;
        l.board.system_prompt = true;
        save_columns(&paths, &l.board).unwrap();
        let back = load(&paths).unwrap();
        assert!(!back.board.mcp_tools);
        assert!(back.board.claude_md_ignored);
        assert!(back.board.system_prompt, "the brief's consent survives a restart");
        cleanup(&dir, &paths);
    }

    /// The default column (T-279) rides the same file: absent until chosen,
    /// round-tripped once it is, and doctor's reader agrees with the board's
    /// `landing_column` — a name the file's columns no longer list is nobody's
    /// default.
    #[test]
    fn the_default_column_round_trips_and_is_absent_until_chosen() {
        let (dir, paths) = scratch("t279trip");
        let mut l = load(&paths).unwrap();
        save_columns(&paths, &l.board).unwrap();
        let text = std::fs::read_to_string(paths.board_dir.join("board/columns.toml")).unwrap();
        assert!(!text.contains("default_column"), "unchosen is unwritten:\n{text}");
        assert_eq!(read_columns_scalars(&paths).default_column, None);
        l.board.set_default_column(Some("DONE")).unwrap();
        save_columns(&paths, &l.board).unwrap();
        let back = load(&paths).unwrap();
        assert_eq!(back.board.default_column.as_deref(), Some("DONE"));
        assert_eq!(back.board.landing_column().as_deref(), Some("DONE"));
        assert_eq!(read_columns_scalars(&paths).default_column.as_deref(), Some("DONE"));
        // Written by hand to a column the board lacks: the board lands on the
        // first column and doctor says the same.
        let text = std::fs::read_to_string(paths.board_dir.join("board/columns.toml")).unwrap();
        std::fs::write(
            paths.board_dir.join("board/columns.toml"),
            text.replace("default_column = \"DONE\"", "default_column = \"GONE\""),
        )
        .unwrap();
        let back = load(&paths).unwrap();
        assert_eq!(back.board.landing_column().as_deref(), Some("TODO"));
        assert_eq!(read_columns_scalars(&paths).default_column, None);
        cleanup(&dir, &paths);
    }

    /// The seam the vocabulary e2es use: no offer, no stamp, no write.
    #[test]
    fn the_seed_can_be_declined_for_a_test() {
        let (dir, paths) = scratch("seedoff");
        let l = load_with(&paths, false).unwrap();
        assert!(l.board.tags.is_empty());
        assert!(!l.board.tags_seeded);
        cleanup(&dir, &paths);
    }

    /// T-610: the board's `park_after_minutes` is gone; a file that still
    /// carries it loads, and the key is dropped on the next write.
    #[test]
    fn a_boards_old_idle_timer_loads_and_is_dropped() {
        let (dir, paths) = scratch("inactivity");
        let board = load_with(&paths, false).unwrap().board;
        save_columns(&paths, &board).unwrap();
        let path = paths.board_dir.join("board/columns.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replacen("next_key", "park_after_minutes = 30\nnext_key", 1))
            .unwrap();
        let back = load_with(&paths, false).unwrap().board;
        assert_eq!(back.columns, board.columns);
        save_columns(&paths, &back).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("park_after_minutes"), "{text}");
        cleanup(&dir, &paths);
    }

    /// The registry round-trips through the serializer that writes the file.
    /// `[[columns]]` and `[[tags]]` are both arrays of tables, so they may
    /// follow each other — but a scalar after either is a TOML error, which
    /// is why `schema_version` and `next_key` are declared first.
    #[test]
    fn registry_roundtrips_after_the_columns_table() {
        let cf = ColumnsFile {
            schema_version: COLUMNS_SCHEMA,
            next_key: 3,
            agent_provider: AgentProvider::Codex,
            crown_budget: 5,
            legacy_crown: None,
            merge_into: MergeInto::PullRequests,
            crown_archives: true,
            crown_watches: true,
            crown_context: false,
            crown_cost: true,
            crown_samples: false,
            crown_proposes: true,
            reviewed_prs: true,
            tags_seeded: true,
            mcp_tools: false,
            claude_md_ignored: true,
            system_prompt: true,
            default_column: Some("TODO".into()),
            setup_pending: true,
            shared_folder_seen: true,
            workspace: Some(mesimon_core::board::WorkspaceStrategy::Worktree),
            follow_up_mode: mesimon_core::board::FollowUpMode::Queue,
            prompt_rebase: Some("catch {branch} up to {base}".into()),
            prompt_merged: None,
            prompt_background_task_notice: None,
            background_task_notice_off: false,
            prompt_note_updated: None,
            prompt_crown_wake: None,
            prompt_board_ask: None,
            prompt_board_reply: None,
            prompt_assistant_ask: None,
            crown: Some(ulid::Ulid(7)),
            had_crown: true,
            default_tier: Some("01TIER".into()),
            columns: vec![Column {
                name: "TODO".into(),
                order: "a0".into(),
                settings: mesimon_core::board::ColumnSettings {
                    description: Some("planned for this version".into()),
                    collapsed: true,
                    collapsed_when_empty: false,
                    width: mesimon_core::board::ColumnWidth::Xl,
                    stacked: true,
                    workspace: Some(mesimon_core::board::WorkspaceStrategy::Worktree),
                    refuses_new: true,
                    claude_mode: mesimon_core::board::ClaudeMode::Plan,
                    codex_sandbox: mesimon_core::board::CodexSandbox::Inherit,
                    codex_approval: mesimon_core::board::CodexApproval::Inherit,
                    agy_mode: mesimon_core::board::AgyMode::Inherit,
                    agent_tools: mesimon_core::board::AgentTools::Read,
                    on_working: Some("QA".into()),
                    on_done: None,
                    on_merged: None,
                    on_ticked: None,
                    requires_merge: true,
                    requires_ticked: true,
                    blocked_tags: vec![],
                    requires_pipeline: false,
                    arrives_on: mesimon_core::board::Arrival::Nothing,
                    arrives_env: None,
                    reclaim: true,
                    free_worktree: true,
                    offers: Some(mesimon_core::board::ColumnOffers::Sleep),
                    train: mesimon_core::board::TrainReach::Merge,
                    sleep_after_minutes: 5,
                },
            }],
            tags: vec![
                mesimon_core::board::Tag {
                    name: "BUG".into(),
                    group: 1,
                    color: None,
                    proposal: None,
                },
                mesimon_core::board::Tag {
                    name: "STAGING".into(),
                    group: 2,
                    color: Some(4),
                    proposal: None,
                },
            ],
            tiers: vec![mesimon_core::tier::Tier {
                id: "01TIER".into(),
                name: "coder".into(),
                provider: AgentProvider::ClaudeCode,
                model: "opus".into(),
                effort: mesimon_core::tier::Effort::Xhigh,
                description: "cross-crate refactors".into(),
            }],
            helpers: Vec::new(),
        };
        let text = toml::to_string_pretty(&cf).unwrap();
        let back: ColumnsFile = toml::from_str(&text).unwrap();
        // T-117: the flattened settings round-trip inside the column's own
        // table, and a default (`on_done`) is not written.
        assert_eq!(back.columns, cf.columns);
        assert!(text.contains("claude_mode = \"plan\""), "{text}");
        assert!(text.contains("agent_tools = \"read\""), "{text}");
        assert!(text.contains("description = \"planned for this version\""), "{text}");
        assert!(text.contains("sleep_after_minutes = 5"), "{text}");
        assert!(text.contains("refuses_new = true"), "{text}");
        assert!(text.contains("width = \"xl\""), "{text}");
        assert!(!text.contains("on_done"), "{text}");
        assert_eq!(back.tags.len(), 2);
        assert_eq!(back.tags[0].name, "BUG");
        // An unchosen colour stays absent on disk and falls back to the
        // name's hash; a chosen one round-trips.
        assert_eq!(back.tags[0].color, None);
        assert!(!text.contains("color") || text.matches("color").count() == 1, "{text}");
        assert_eq!(back.tags[1].color, Some(4));
        assert_eq!(back.next_key, 3);
        // T-217's two scalars ride the same rule: declared before the tables,
        // and round-tripped rather than dropped.
        assert!(!back.mcp_tools);
        assert!(back.claude_md_ignored);
        assert!(back.system_prompt);
        assert_eq!(back.default_column.as_deref(), Some("TODO"));
        // T-1185: a chosen Queue is written under its own key, before the
        // tables.
        assert_eq!(back.follow_up_mode, mesimon_core::board::FollowUpMode::Queue);
        assert!(text.find("follow_ups = \"queue\"").unwrap() < text.find("[[columns]]").unwrap());
        assert_eq!(back.agent_provider, AgentProvider::Codex);
        // T-443: the default tier is a scalar before the tables, and the
        // tiers an array of tables after them — a scalar after `[[tiers]]`
        // would be a serialize error.
        assert_eq!(back.default_tier.as_deref(), Some("01TIER"));
        assert_eq!(back.tiers, cf.tiers);
        assert!(text.find("default_tier").unwrap() < text.find("[[columns]]").unwrap());
        assert!(text.contains("[[tiers]]") && text.contains("effort = \"xhigh\""), "{text}");
        assert_eq!(back.crown_budget, 5);
        // T-590: and so is the crown's archive switch.
        assert!(back.crown_archives, "{text}");
        assert!(text.find("crown_archives").unwrap() < text.find("[[columns]]").unwrap());
        // T-712: and the crown's watch switch.
        assert!(back.crown_watches, "{text}");
        assert!(text.find("crown_watches").unwrap() < text.find("[[columns]]").unwrap());
        assert!(!back.crown_context && back.crown_cost, "{text}");
        assert!(text.find("crown_cost").unwrap() < text.find("[[columns]]").unwrap());
        // T-973: and the crown's sample switch.
        assert!(!back.crown_samples, "{text}");
        assert!(text.find("crown_samples").unwrap() < text.find("[[columns]]").unwrap());
        assert!(text.find("agent_provider").unwrap() < text.find("[[columns]]").unwrap());

        let scalars = text.find("mcp_tools").expect("mcp_tools on disk");
        assert!(
            text.find("system_prompt").expect("system_prompt on disk")
                < text.find("[[columns]]").unwrap()
        );
        assert!(
            text.find("default_column").expect("default_column on disk")
                < text.find("[[columns]]").unwrap()
        );
        // T-353's three ride the same rule, and an unwritten one stays
        // unwritten: absent means mesimon's own words, which are in the
        // binary and never on disk.
        assert_eq!(back.prompt_rebase.as_deref(), Some("catch {branch} up to {base}"));
        assert!(back.prompt_merged.is_none());
        assert!(!text.contains("prompt_merged"), "an unset template is unwritten:\n{text}");
        assert!(
            text.find("prompt_rebase").expect("prompt_rebase on disk")
                < text.find("[[columns]]").unwrap()
        );
        let table = text.find("[[columns]]").expect("the columns table");
        assert!(scalars < table, "a scalar after a table is a TOML error:\n{text}");
        // The stamp is what stops an older build silently dropping the
        // registry on its next write: at v1 it would parse, ignore `tags`,
        // and overwrite the file without them.
        assert_eq!(COLUMNS_SCHEMA, 9);
        assert!(matches!(verdict(1, COLUMNS_SCHEMA), Verdict::Load));
        assert!(matches!(verdict(3, COLUMNS_SCHEMA), Verdict::Load));
        assert!(matches!(verdict(COLUMNS_SCHEMA, 3), Verdict::Newer(9)));
    }

    /// T-499 removed the column's `auto_run`. A file that still says it
    /// loads — the flattened settings deny no unknown key — keeps the
    /// column's other settings, and the next write drops it.
    #[test]
    fn a_removed_auto_run_key_loads_and_is_dropped_on_write() {
        let legacy = r#"
schema_version = 6
next_key = 4

[[columns]]
name = "TODO"
order = "a0"
auto_run = true
on_done = "DONE"
"#;
        let cf: ColumnsFile = toml::from_str(legacy).unwrap();
        assert_eq!(cf.columns[0].settings.on_done.as_deref(), Some("DONE"));
        let text = toml::to_string_pretty(&cf).unwrap();
        assert!(!text.contains("auto_run"), "{text}");
        assert!(text.contains("on_done = \"DONE\""), "{text}");
    }

    /// T-1185: every board before it wrote `follow_up_mode = "queue"`, the
    /// old default, with no row to choose it since T-717. That key is not
    /// read, so such a board opens its follow-ups at `now`, and the next
    /// write drops it; the default itself is never written.
    #[test]
    fn the_old_queue_default_reads_as_now_and_now_is_not_written() {
        let legacy = r#"
schema_version = 9
next_key = 4
follow_up_mode = "queue"

[[columns]]
name = "TODO"
order = "a0"
"#;
        let cf: ColumnsFile = toml::from_str(legacy).unwrap();
        assert_eq!(cf.follow_up_mode, mesimon_core::board::FollowUpMode::Steer);
        let text = toml::to_string_pretty(&cf).unwrap();
        assert!(!text.contains("follow_up"), "{text}");
    }

    /// Today's ticket.toml carries no stamp; it must read as schema 1 (16 §6.2
    /// "absent -> treat as 1"), through the wrapper that now does the reading.
    #[test]
    fn unstamped_ticket_file_reads_as_v1() {
        let legacy = r#"
id = "01J8ZQ7VJ00000000000000000"
short_key = "T-3"
title = "old ticket"
column = "TODO"
order = "a0"
created_at = "@1788046350"

[archived]
at = "@1788050000"
by = "local"
"#;
        let tf: TicketFile = toml::from_str(legacy).unwrap();
        assert_eq!(tf.schema_version, 1);
        assert_eq!(tf.ticket.short_key, "T-3");
        assert!(tf.ticket.is_archived());
    }

    /// A ticket WITH a workspace field round-trips through the TOML writer
    /// (Option field must serialize after the scalars or to_string_pretty errors).
    #[test]
    fn workspace_field_roundtrips() {
        let t = Ticket {
            id: ulid::Ulid(7),
            short_key: "T-7".into(),
            title: "wt".into(),
            column: "TODO".into(),
            order: "a0".into(),
            created_at: "@0".into(),
            created_by: String::new(),
            created_from: None,
            entered_at: None,
            previous_column: None,
            picked: None,
            last_agent_wake_at: None,
            woke_at: None,
            manual_merge: false,
            execution_policy: Default::default(),
            workspace_defaulted: false,
            asks_sent: 0,
            ask_baseline: 0,
            first_ask_ms: None,
            ask_landing_id: Some(String::new()),
            prs_aside: Vec::new(),
            work_counts: Default::default(),
            tier: None,
            import_origin: None,
            assistant: Default::default(),
            envelope: None,
            raised: None,
            helper_hands: Vec::new(),
            open_hands: Vec::new(),
            closed_hands: Vec::new(),
            workspace: Some(mesimon_core::board::WorkspaceStrategy::Worktree),
            tags: Vec::new(),
            notes: Vec::new(),
            archived: None,
        };
        let s = toml::to_string_pretty(&t).unwrap();
        let back: Ticket = toml::from_str(&s).unwrap();
        assert_eq!(back.workspace, Some(mesimon_core::board::WorkspaceStrategy::Worktree));
    }

    /// `created_by` (T-253) rides the file as a scalar, is omitted while
    /// empty, and a file from before it reads back as unknown — not as a
    /// person, which is what the ticket page's silence on a human ticket
    /// would otherwise claim of every old one.
    #[test]
    fn created_by_roundtrips_and_an_old_file_reads_unknown() {
        let mut t = Ticket {
            id: ulid::Ulid(8),
            short_key: "T-8".into(),
            title: "filed".into(),
            column: "TODO".into(),
            order: "a0".into(),
            created_at: "@0".into(),
            created_by: String::new(),
            created_from: None,
            entered_at: None,
            previous_column: None,
            picked: None,
            last_agent_wake_at: None,
            woke_at: None,
            manual_merge: false,
            execution_policy: Default::default(),
            workspace_defaulted: false,
            asks_sent: 0,
            ask_baseline: 0,
            first_ask_ms: None,
            ask_landing_id: Some(String::new()),
            prs_aside: Vec::new(),
            work_counts: Default::default(),
            tier: None,
            import_origin: None,
            assistant: Default::default(),
            envelope: None,
            raised: None,
            helper_hands: Vec::new(),
            open_hands: Vec::new(),
            closed_hands: Vec::new(),
            workspace: None,
            tags: Vec::new(),
            notes: Vec::new(),
            archived: None,
        };
        let old = toml::to_string_pretty(&t).unwrap();
        assert!(!old.contains("created_by"), "empty is omitted:\n{old}");
        let back: Ticket = toml::from_str(&old).unwrap();
        assert!(back.created_by.is_empty());
        assert!(!back.agent_created());

        assert!(!old.contains("created_from"), "absent is omitted:\n{old}");
        assert_eq!(back.created_from, None);

        t.created_by = "agent:00000000-0000-0000-0000-000000000000".into();
        t.created_from = Some(ulid::Ulid(241));
        let s = toml::to_string_pretty(&t).unwrap();
        let back: Ticket = toml::from_str(&s).unwrap();
        assert!(back.agent_created());
        assert_eq!(back.created_by, t.created_by);
        assert_eq!(back.created_from, Some(ulid::Ulid(241)));
    }

    /// T-443: the machine's tiers round-trip, a file that does not parse is
    /// moved aside with every byte kept, and one from a newer build is left
    /// alone and bars writes.
    #[test]
    fn machine_tiers_roundtrip_quarantine_and_bar() {
        use mesimon_core::tier::{Effort, Tier};
        let dir = std::env::temp_dir().join(format!("msmn-store-tiers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("tiers.toml");
        let empty = load_machine_file::<MachineTiers>(&path);
        assert!(empty.body.tiers.is_empty() && empty.notice.is_none() && !empty.barred);

        let tiers = MachineTiers {
            default_tier: Some("01A".into()),
            tiers: vec![Tier {
                id: "01A".into(),
                name: "quick".into(),
                provider: AgentProvider::ClaudeCode,
                model: "sonnet".into(),
                effort: Effort::High,
                description: "docs, renames, one-file fixes".into(),
            }],
        };
        save_machine_file(&path, &tiers).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("schema_version = 1\n"), "{text}");
        // T-584: the person's words ride the file, and no schema moves.
        assert!(text.contains("description = \"docs, renames, one-file fixes\""), "{text}");
        let back = load_machine_file::<MachineTiers>(&path);
        assert_eq!(back.body, tiers);
        assert!(back.notice.is_none() && !back.barred);

        std::fs::write(&path, "schema_version = 1\n[[tiers]\n").unwrap();
        let bad = load_machine_file::<MachineTiers>(&path);
        assert!(bad.body.tiers.is_empty() && !bad.barred);
        assert_eq!(bad.notice.as_ref().map(|n| n.kind.as_str()), Some("quarantined"));
        assert!(!path.exists(), "moved aside");
        let kept = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().starts_with("tiers.toml.quarantine-"));
        assert!(kept, "the bytes are kept");

        std::fs::write(&path, "schema_version = 99\n").unwrap();
        let newer = load_machine_file::<MachineTiers>(&path);
        assert!(newer.barred);
        assert_eq!(newer.notice.as_ref().map(|n| n.kind.as_str()), Some("future_version"));
        assert!(path.exists(), "a newer file is left untouched");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// T-443: a ticket's tier pick round-trips as a scalar, and a board's
    /// tiers and default tier survive a save and a load.
    #[test]
    fn a_tier_pick_and_the_board_tiers_survive_a_load() {
        let (dir, paths) = scratch("tier-pick");
        let body = format!("schema_version = 7\n{}tier = \"01A\"\n", ticket_body("T-1", "TODO"));
        write(&paths.board_dir.join("board/tickets/T-1/ticket.toml"), &body);
        let mut loaded = load_with(&paths, false).unwrap();
        assert_eq!(loaded.board.tickets[0].tier.as_deref(), Some("01A"));
        loaded.board.default_tier = Some("01A".into());
        loaded.board.tiers.push(mesimon_core::tier::Tier {
            id: "01A".into(),
            name: "quick".into(),
            provider: AgentProvider::Codex,
            model: String::new(),
            effort: mesimon_core::tier::Effort::Default,
            description: "reviews: this board's words".into(),
        });
        save_columns(&paths, &loaded.board).unwrap();
        save_ticket(&paths, &loaded.board.tickets[0]).unwrap();
        let again = load_with(&paths, false).unwrap();
        assert_eq!(again.board.default_tier.as_deref(), Some("01A"));
        assert_eq!(again.board.tiers, loaded.board.tiers);
        assert_eq!(again.board.tickets[0].tier.as_deref(), Some("01A"));
        cleanup(&dir, &paths);
    }

    /// A board the size of the author's (T-839: 655 records, `sessions.json`
    /// 1.28 MB), for the timing below.
    pub(crate) fn big_board(board: &mut Board, dir: &Path) {
        use mesimon_core::board::{SessionKind, SessionState};
        for n in 0..655u32 {
            let id = uuid::Uuid::from_u128(u128::from(n) + 1);
            let mut argv: Vec<String> = ["claude", "--session-id"].map(String::from).into();
            argv.push(id.to_string());
            argv.push("--settings".into());
            argv.push(format!("{}/hooks/{id}.json", dir.display()));
            argv.push("--mcp-config".into());
            argv.push(format!("{{\"mcpServers\":{{\"mesimon\":{{\"command\":\"{}/target/debug/mesimon\",\"args\":[\"mcp\",\"--session\",\"{id}\"]}}}}}}", dir.display()));
            argv.push("--allowedTools".into());
            argv.push("mcp__mesimon__get_ticket,mcp__mesimon__list_board,mcp__mesimon__read_note,mcp__mesimon__write_note,mcp__mesimon__move_ticket,mcp__mesimon__create_ticket,mcp__mesimon__tag_ticket,mcp__mesimon__raise_hand".into());
            let mut r = SessionRecord::new(
                id,
                SessionKind::Claude,
                ulid::Ulid::from_parts(1, u128::from(n)),
                argv,
                format!("{}/worktrees/T-{n}-a-ticket-title-slug", dir.display()),
                SessionState::Sleeping,
            );
            r.claude_session_id = Some(id);
            r.transcript_path =
                Some(format!("/Users/someone/.claude/projects/-a-project-dir/{id}.jsonl"));
            r.title = Some("Fix the auth redirect loop on the settings page".into());
            r.state_changed_at = Some(1_790_870_640_000);
            board.sessions.push(r);
        }
    }

    /// Not an assertion about wall clock (see `search.rs`): the numbers in
    /// STALE-MAP's T-839 block, printed so someone can check them.
    #[test]
    #[ignore = "prints a timing; run with --ignored"]
    fn how_long_a_big_sessions_save_takes() {
        let (dir, paths) = scratch("timing");
        let mut board = load_with(&paths, false).unwrap().board;
        big_board(&mut board, &dir);
        let mut written = String::new();
        let t0 = std::time::Instant::now();
        save_sessions_if_changed(&paths, &board, &mut written).unwrap();
        println!(
            "first write   {:>8.2} ms, {} bytes",
            t0.elapsed().as_secs_f64() * 1e3,
            written.len()
        );
        let t0 = std::time::Instant::now();
        for _ in 0..20 {
            save_sessions_if_changed(&paths, &board, &mut written).unwrap();
        }
        println!(
            "unchanged     {:>8.2} ms, text compared",
            t0.elapsed().as_secs_f64() * 1e3 / 20.0
        );
        // `persist_sessions` since T-839: an unmarked board is not serialised.
        board.sessions.mark_clean();
        let t0 = std::time::Instant::now();
        for _ in 0..20 {
            if board.sessions.is_dirty() {
                save_sessions_if_changed(&paths, &board, &mut written).unwrap();
            }
        }
        println!("unchanged     {:>8.5} ms, unmarked", t0.elapsed().as_secs_f64() * 1e3 / 20.0);
        let t0 = std::time::Instant::now();
        for n in 0..20 {
            board.sessions[0].title = Some(format!("t{n}"));
            save_sessions_if_changed(&paths, &board, &mut written).unwrap();
        }
        println!("one changed   {:>8.2} ms", t0.elapsed().as_secs_f64() * 1e3 / 20.0);
        cleanup(&dir, &paths);
    }

    #[test]
    fn read_note_refuses_fifo_and_symlinks_without_blocking() {
        let (dir, paths) = scratch("read-note-fifo");
        let note_id = ulid::Ulid::new();
        save_note(&paths, "T-1", note_id, "Regular note body").unwrap();
        assert_eq!(read_note(&paths, "T-1", note_id).unwrap(), "Regular note body");

        let path = note_path(&paths, "T-1", note_id);
        let outside = dir.join("outside.md");
        std::fs::write(&outside, "Outside").unwrap();
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&outside, &path).unwrap();
        assert!(read_note(&paths, "T-1", note_id).is_err(), "symlink note must be refused");

        std::fs::remove_file(&path).unwrap();
        let c_fifo = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
        assert!(read_note(&paths, "T-1", note_id).is_err(), "FIFO note must fail without blocking");

        let notes_dir = path.parent().unwrap().to_path_buf();
        std::fs::remove_dir_all(&notes_dir).unwrap();
        let fake_notes = dir.join("fake-notes");
        std::fs::create_dir_all(&fake_notes).unwrap();
        std::fs::write(fake_notes.join(format!("{note_id}.md")), "Via symlinked dir").unwrap();
        std::os::unix::fs::symlink(&fake_notes, &notes_dir).unwrap();
        assert!(read_note(&paths, "T-1", note_id).is_err(), "symlinked notes dir must be refused");

        cleanup(&dir, &paths);
    }
}
