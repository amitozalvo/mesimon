//! The board as shared objects, and the digests that say what changed.
//!
//! Pure: a `Board` in, a map of `ObjectId → RecordBody` out. Note bodies are
//! not here (they are files, read by the writer only when a note's `rev`
//! moved); everything else a member may see is. Sessions, worktrees,
//! execution policy and paths are absent by construction: there is no field
//! for them in `SharedObject`. A ticket's policy shows only as the one-way
//! `tainted` bit (T-1619); the owner's singletons carry the columns' shared
//! settings, the key counter and the tag vocabulary.
use mesimon_core::board::{Board, Column, NoteMeta, TagRef, Ticket};
use mesimon_core::helper::shared_helper_name;
use mesimon_core::team::{
    RecordBody, RepoFingerprint, SharedAttachmentManifest, SharedBoard, SharedColumn,
    SharedColumns, SharedNote, SharedObject, SharedTags, SharedTicket, BOARD_OBJECT,
    COLUMNS_OBJECT, TAGS_OBJECT,
};
use mesimon_core::text::scrub_text;
use mesimon_team::crypto::ObjectId;
use mesimon_team::hex;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// The most tags one ticket shares, and the most the vocabulary does.
pub const MAX_TICKET_TAGS: usize = 16;
pub use mesimon_core::team::MAX_BOARD_TAGS;

pub fn columns_id() -> ObjectId {
    ObjectId(COLUMNS_OBJECT)
}
pub fn board_id() -> ObjectId {
    ObjectId(BOARD_OBJECT)
}
pub fn tags_id() -> ObjectId {
    ObjectId(TAGS_OBJECT)
}

/// What a ticket's record says that only the seat decides: its canonical
/// number and whether anything from outside the seat ever touched it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Authority {
    pub canonical: Option<u64>,
    pub tainted: bool,
}

impl Authority {
    pub fn of(body: &RecordBody) -> Option<Self> {
        match &body.object {
            SharedObject::Ticket(t) => {
                Some(Self { canonical: t.canonical_key, tainted: t.tainted })
            }
            _ => None,
        }
    }
}

/// `body` with its authority fields replaced: what the record would be had
/// only those differed.
pub fn with_authority(body: &RecordBody, a: Authority) -> RecordBody {
    match &body.object {
        SharedObject::Ticket(t) => RecordBody {
            schema: body.schema,
            object: SharedObject::Ticket(SharedTicket {
                canonical_key: a.canonical,
                tainted: a.tainted,
                ..t.clone()
            }),
        },
        _ => body.clone(),
    }
}

/// Ticket fields that change together under the board's last-writer rule.
pub fn ticket_scalars(body: &RecordBody) -> Option<String> {
    let SharedObject::Ticket(SharedTicket {
        title,
        column,
        order,
        created_at,
        created_by,
        archived,
        deleted,
        tags,
        notes: _,
        canonical_key: _,
        tainted: _,
    }) = &body.object
    else {
        return None;
    };
    Some(digest(&(title, column, order, created_at, created_by, archived, deleted, tags)))
}

/// A ticket's tags as they cross: scrubbed, capped, never an empty name.
pub fn shared_tags(tags: &[TagRef]) -> Vec<TagRef> {
    // A tag's name as the board's own rule caps it (T-1627): one line,
    // scrubbed, `TAG_MAX_BYTES` at most.
    tags.iter()
        .filter_map(|t| {
            let name = mesimon_core::board::sanitize_tag(&scrub_text(&t.name))?;
            Some(TagRef { name, group: t.group })
        })
        .filter(|t| t.group <= mesimon_core::team::MAX_SHARED_TAG_GROUP)
        .take(MAX_TICKET_TAGS)
        .collect()
}

/// A record's `member:<name>` author word with its name scrubbed and capped
/// (T-1627); any other word as it is, its own `by` used in its place by the
/// caller.
pub fn member_word(word: &str) -> Option<String> {
    let name = word.strip_prefix("member:")?;
    let name = mesimon_core::text::scrub_cells(name, false);
    Some(format!("member:{}", mesimon_core::text::cap_bytes(&name, 64).trim()))
}

/// A record's `created_at` as this board stores one (T-1627): a short
/// stamp of digits and a timestamp's punctuation, else `None`.
pub fn valid_stamp(stamp: &str) -> bool {
    !stamp.is_empty()
        && stamp.len() <= 40
        && stamp.bytes().all(|b| b.is_ascii_alphanumeric() || b"@:+-._".contains(&b))
}

/// `notes` off is the owner's "titles only" share: the ticket goes out with
/// no note list, so a member's board never names a body it will not get.
///
/// `me` is this device's display name. The author word goes out as
/// `member:<name>` on every machine — a ticket this machine made (`local`,
/// or an agent's) as `member:<me>`, one that arrived from a teammate as the
/// word it arrived with — so two copies of one ticket project the same
/// bytes and neither echoes the other's edit back as a change of its own
/// (T-335: the echo was clearing the teammate's name off the card).
pub fn ticket_body(t: &Ticket, notes: bool, me: &str, authority: Authority) -> RecordBody {
    let created_by = if t.created_by.starts_with("member:") {
        t.created_by.clone()
    } else {
        format!("member:{me}")
    };
    RecordBody::new(SharedObject::Ticket(SharedTicket {
        title: t.title.clone(),
        column: t.column.clone(),
        order: t.order.clone(),
        created_at: t.created_at.clone(),
        created_by,
        archived: t.is_archived(),
        notes: if notes { t.notes.iter().map(|n| n.id).collect() } else { Vec::new() },
        deleted: false,
        canonical_key: authority.canonical,
        tags: shared_tags(&t.tags),
        tainted: authority.tainted,
    }))
}

pub fn ticket_tombstone(t: &SharedTicket) -> RecordBody {
    RecordBody::new(SharedObject::Ticket(SharedTicket { deleted: true, ..t.clone() }))
}

pub fn note_body(ticket: ulid::Ulid, body: String) -> RecordBody {
    note_body_with(ticket, body, Vec::new())
}

/// A note and the manifests of the attachments it names.
pub fn note_body_with(
    ticket: ulid::Ulid,
    body: String,
    attachments: Vec<SharedAttachmentManifest>,
) -> RecordBody {
    note_by(ticket, body, attachments, None)
}

fn note_by(
    ticket: ulid::Ulid,
    body: String,
    attachments: Vec<SharedAttachmentManifest>,
    helper: Option<String>,
) -> RecordBody {
    let note = SharedNote { ticket, body, deleted: false, attachments, helper };
    RecordBody::new(SharedObject::Note(note))
}

/// Note `meta` as it crosses: its body, the manifests, and the helper that
/// wrote it (T-2033).
pub fn note_record(
    ticket: ulid::Ulid,
    meta: &NoteMeta,
    body: String,
    attachments: Vec<SharedAttachmentManifest>,
) -> RecordBody {
    note_by(ticket, body, attachments, meta.helper.as_deref().map(shared_helper_name))
}

/// The helper a note is kept as written by once `shared` lands on `held`, this
/// board's copy (T-2033). A name once here stays: an edit from a build that
/// knows no helpers comes without one. A note written here is no helper's on
/// another computer's word.
pub fn note_helper(held: Option<&NoteMeta>, shared: &SharedNote) -> Option<String> {
    match held {
        Some(n) if n.helper.is_some() || !n.created_by.starts_with("member:") => n.helper.clone(),
        _ => shared.helper.as_deref().map(shared_helper_name),
    }
}

pub fn note_tombstone(ticket: ulid::Ulid) -> RecordBody {
    RecordBody::new(SharedObject::Note(SharedNote { ticket, deleted: true, ..Default::default() }))
}

/// The digest the writer compares to know whether an object changed: a
/// record body's, or a local snapshot's (text and note metadata).
pub fn digest(value: &impl serde::Serialize) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    hex::encode(&Sha256::digest(bytes))
}

/// Entry gates travel for the same groups as the tickets' tags.
pub fn shared_blocker_group(group: u8) -> bool {
    (1..=mesimon_core::team::MAX_SHARED_TAG_GROUP).contains(&group)
}

/// A column's settings as they cross; `None` when every one is the default.
fn shared_column(c: &Column, registry: &[mesimon_core::board::Tag]) -> Option<SharedColumn> {
    let s = &c.settings;
    let shared = SharedColumn {
        name: c.name.clone(),
        description: s
            .description
            .as_deref()
            .and_then(mesimon_core::board::sanitize_column_description),
        refuses_new: s.refuses_new,
        on_working: s.on_working.clone(),
        on_done: s.on_done.clone(),
        on_merged: s.on_merged.clone(),
        on_ticked: s.on_ticked.clone(),
        requires_merge: s.requires_merge,
        requires_pipeline: s.requires_pipeline,
        arrives_on: s.arrives_on,
        arrives_env: s.arrives_env.as_deref().and_then(mesimon_core::board::sanitize_environment),
        requires_ticked: s.requires_ticked,
        blocked_tags: s
            .blocked_tags
            .iter()
            .filter(|t| {
                shared_blocker_group(t.group)
                    && registry
                        .iter()
                        .take(MAX_BOARD_TAGS)
                        .any(|r| r.group == t.group && r.name == t.name)
            })
            .map(|t| TagRef { group: t.group, name: scrub_text(&t.name) })
            .collect(),
        reclaim: s.reclaim,
        offers: s.offers,
    };
    (shared != SharedColumn { name: c.name.clone(), ..Default::default() }).then_some(shared)
}

/// What the projection needs beyond the board.
pub struct View<'a> {
    /// This computer writes the board's singletons.
    pub owner: bool,
    pub title: &'a str,
    pub notes: bool,
    pub me: &'a str,
    pub fingerprint: Option<&'a RepoFingerprint>,
    /// The key counter the board record carries.
    pub next_key: u64,
    pub authority: &'a dyn Fn(&Ticket) -> Authority,
}

/// Every ticket on the board as a shared object, plus the column list, the
/// board's name and its tag vocabulary when this daemon owns the board. A
/// joined board never publishes the singletons: the owner's daemon is their
/// author. The board's record carries its repository's fingerprint once one
/// was taken (T-1612), which a linked computer checks before opening the
/// board, and the key counter (T-1619).
pub fn project(board: &Board, view: &View<'_>) -> BTreeMap<ObjectId, RecordBody> {
    let mut out = BTreeMap::new();
    for t in &board.tickets {
        out.insert(ObjectId::from(t.id), ticket_body(t, view.notes, view.me, (view.authority)(t)));
    }
    if view.owner {
        out.insert(
            columns_id(),
            RecordBody::new(SharedObject::Columns(SharedColumns {
                names: board.columns.iter().map(|c| c.name.clone()).collect(),
                columns: board
                    .columns
                    .iter()
                    .filter_map(|c| shared_column(c, &board.tags))
                    .collect(),
            })),
        );
        out.insert(
            board_id(),
            RecordBody::new(SharedObject::Board(SharedBoard {
                title: view.title.to_owned(),
                next_key: view.next_key,
                repo_fingerprint: view.fingerprint.cloned(),
                // Titles only, said on the board (T-1627): a linked owner
                // computer withholds note bodies as this one does.
                notes_withheld: Some(!view.notes),
            })),
        );
        out.insert(
            tags_id(),
            RecordBody::new(SharedObject::Tags(SharedTags {
                tags: board
                    .tags
                    .iter()
                    .map(|t| mesimon_core::board::Tag {
                        name: scrub_text(&t.name),
                        proposal: None,
                        ..t.clone()
                    })
                    .filter(|t| !t.name.trim().is_empty())
                    .take(MAX_BOARD_TAGS)
                    .collect(),
            })),
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesimon_core::board::{Archived, NoteMeta};

    fn ticket(title: &str) -> Ticket {
        Ticket {
            id: ulid::Ulid::new(),
            short_key: "T-1".into(),
            title: title.into(),
            column: "TODO".into(),
            order: "a0".into(),
            created_at: "@1".into(),
            created_by: "local".into(),
            created_from: None,
            entered_at: None,
            last_agent_wake_at: None,
            woke_at: None,
            manual_merge: true,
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
            previous_column: None,
            picked: None,
            workspace: Some(mesimon_core::board::WorkspaceStrategy::Worktree),
            tags: Vec::new(),
            notes: vec![NoteMeta {
                id: ulid::Ulid::new(),
                name: "desc".into(),
                rev: 1,
                created_at: "@1".into(),
                created_by: "local".into(),
                edited_at: "@1".into(),
                edited_by: "local".into(),
                helper: None,
                artifact: None,
            }],
            archived: None,
        }
    }

    fn view(owner: bool, notes: bool) -> View<'static> {
        View {
            owner,
            title: "mesimon",
            notes,
            me: "Amit",
            fingerprint: None,
            next_key: 0,
            authority: &|_| Authority::default(),
        }
    }

    #[test]
    fn a_projection_carries_scalars_and_nothing_local() {
        let mut board = Board::with_default_columns();
        let mut t = ticket("Share it");
        t.last_agent_wake_at = Some(12_345);
        t.archived =
            Some(Archived { at: "@2".into(), by: "local".into(), until: None, needs_you: false });
        let note = t.notes[0].id;
        let id = t.id;
        board.tickets.push(t);
        let objects = project(&board, &view(true, true));
        assert_eq!(objects.len(), 4);
        let text = serde_json::to_string(&objects[&ObjectId::from(id)]).unwrap();
        assert!(
            text.contains("Share it")
                && text.contains(&note.to_string())
                && text.contains("\"archived\":true")
        );
        assert!(!text.contains("last_agent_wake_at"));
        for local in ["worktree", "manual_merge", "execution", "session", "T-1", "tainted"] {
            assert!(!text.contains(local), "{local} leaked into the projection");
        }
        assert!(
            project(&board, &view(false, true)).len() == 1,
            "a joined board publishes no singletons"
        );
        let withheld = project(&board, &view(true, false));
        let text = serde_json::to_string(&withheld[&ObjectId::from(id)]).unwrap();
        assert!(text.contains("Share it") && !text.contains(&note.to_string()));
    }

    #[test]
    fn digests_move_with_content_and_tombstones_differ() {
        let t = ticket("One");
        let a = digest(&ticket_body(&t, true, "Amit", Authority::default()));
        let mut renamed = t.clone();
        renamed.title = "Two".into();
        assert_ne!(a, digest(&ticket_body(&renamed, true, "Amit", Authority::default())));
        assert_eq!(a, digest(&ticket_body(&t, true, "Amit", Authority::default())));
        // Two copies project the same bytes: the maker's `local` and the
        // teammate's `member:Amit` are one word on the wire.
        let mut theirs = t.clone();
        theirs.created_by = "member:Amit".into();
        assert_eq!(a, digest(&ticket_body(&theirs, true, "Dana", Authority::default())));
        if let SharedObject::Ticket(shared) =
            &ticket_body(&t, true, "Amit", Authority::default()).object
        {
            assert_ne!(a, digest(&ticket_tombstone(shared)));
        }
    }

    #[test]
    fn the_owner_shares_settings_tags_the_counter_and_each_tickets_authority() {
        let mut board = Board::with_default_columns();
        board.columns[0].settings.requires_ticked = true;
        board.columns[0].settings.workspace =
            Some(mesimon_core::board::WorkspaceStrategy::Worktree);
        board.tags.push(mesimon_core::board::Tag {
            name: "BUG".into(),
            group: 1,
            color: None,
            proposal: None,
        });
        let hold = TagRef { group: 9, name: "Hold".into() };
        let private = TagRef { group: 10, name: "Private".into() };
        for tag in [&hold, &private] {
            board.register_tag(tag.group, &tag.name).unwrap();
        }
        let mut t = ticket("Tagged");
        t.tags = vec![hold.clone(), private.clone()];
        board.columns[0].settings.blocked_tags = vec![hold.clone(), private];
        let id = t.id;
        board.tickets.push(t);
        let objects = project(
            &board,
            &View {
                next_key: 12,
                authority: &|_| Authority { canonical: Some(12), tainted: true },
                ..view(true, true)
            },
        );
        let SharedObject::Columns(c) = &objects[&columns_id()].object else { panic!() };
        let first = c.columns.iter().find(|x| x.name == board.columns[0].name).unwrap();
        assert!(first.requires_ticked);
        assert_eq!(first.blocked_tags, std::slice::from_ref(&hold));
        assert!(c.columns.len() <= board.columns.len());
        assert!(!serde_json::to_string(c).unwrap().contains("worktree"), "how agents run stays");
        assert!(matches!(&objects[&board_id()].object, SharedObject::Board(b) if b.next_key == 12));
        assert!(matches!(&objects[&tags_id()].object, SharedObject::Tags(t) if t.tags.len() == 3));
        let SharedObject::Ticket(shared) = &objects[&ObjectId::from(id)].object else { panic!() };
        assert_eq!((shared.canonical_key, shared.tainted), (Some(12), true));
        assert_eq!(shared.tags, [hold]);
        let plain = with_authority(&objects[&ObjectId::from(id)], Authority::default());
        assert_eq!(Authority::of(&plain), Some(Authority::default()));
    }
}
