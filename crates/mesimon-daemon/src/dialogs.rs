//! `dialogs.json` (T-1641): the plan or question dialog each Claude seat is
//! stopped on, as the hook stream projected it, kept through a restart and a
//! handover (`U`). Claude Code 2.1.333 writes no unanswered `ExitPlanMode`
//! call to the transcript (the message is listed in `data-flow-records`
//! with `no_message: true`), so the transcript rebuild (T-933) has nothing
//! to read, and the crown's `needs_you` lost its `request` and `plan`.
//!
//! The file is derived from the live projection and seeds one admission per
//! seat in the next daemon life, never more: the record must still be on
//! that dialog by its call and its print, and the transcript must not say
//! it ended. A separate file, not a `SessionRecord` field: a plan is tens of
//! KiB, and the record rides every board snapshot.

use std::collections::BTreeMap;

use mesimon_core::mesophon::DialogContent;
use serde::{Deserialize, Serialize};

use crate::paths::Paths;
use mesimon_core::command::Notice;

pub const DIALOGS_SCHEMA: u32 = 1;

/// One seat's dialog: the call it is held on (`SessionRecord::dialog_call`),
/// that call's print (`dialog_print`), and what the board drew for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedDialog {
    #[serde(default)]
    pub request: String,
    #[serde(default)]
    pub print: String,
    pub content: DialogContent,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct DialogsFile {
    #[serde(default)]
    schema_version: u32,
    #[serde(default)]
    dialogs: BTreeMap<uuid::Uuid, PersistedDialog>,
}

/// Startup loader on the state files' contract (`store::load_versioned`):
/// the dialogs, any notices, and whether writes are barred.
pub fn load_or_recover(
    paths: &Paths,
) -> (BTreeMap<uuid::Uuid, PersistedDialog>, Vec<Notice>, bool) {
    let (file, notices, barred) = crate::store::load_versioned::<DialogsFile>(
        &paths.dialogs_file(),
        DIALOGS_SCHEMA,
        "the dialogs agents are stopped on",
        "",
    );
    (file.map(|f| f.dialogs).unwrap_or_default(), notices, barred)
}

/// The file's text for `dialogs`, in a stable order.
pub fn text(dialogs: &BTreeMap<uuid::Uuid, PersistedDialog>) -> String {
    #[derive(Serialize)]
    struct Borrowed<'a> {
        schema_version: u32,
        dialogs: &'a BTreeMap<uuid::Uuid, PersistedDialog>,
    }
    serde_json::to_string(&Borrowed { schema_version: DIALOGS_SCHEMA, dialogs }).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A board's paths wholly inside `dir`, so nothing lands under the real
    /// state root and the directory's drop removes it all.
    fn paths(dir: &std::path::Path) -> Paths {
        let repo = dir.join("repo");
        let p = Paths {
            repo_root: repo.clone(),
            proj16: "1641164116411641".into(),
            rt_dir: dir.join("rt"),
            state_dir: dir.join("state"),
            board_dir: repo.join(".mesimon"),
        };
        std::fs::create_dir_all(&p.state_dir).unwrap();
        p
    }

    #[test]
    fn a_dialog_round_trips_and_a_newer_file_bars_writes() {
        let dir = tempfile::tempdir().unwrap();
        let p = paths(dir.path());
        let (none, notices, barred) = load_or_recover(&p);
        assert!(none.is_empty() && notices.is_empty() && !barred, "a missing file is empty");
        let mut dialogs = BTreeMap::new();
        dialogs.insert(
            uuid::Uuid::from_u128(7),
            PersistedDialog {
                request: "toolu_a".into(),
                print: "ExitPlanMode:00".into(),
                content: DialogContent::Plan { markdown: "1. Read\n2. Write".into() },
            },
        );
        let mut written = String::new();
        crate::store::write_if_changed(
            &p.dialogs_file(),
            text(&dialogs),
            crate::store::PRIVATE,
            &mut written,
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(p.dialogs_file()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "a plan is the person's words");
        }
        let (back, notices, barred) = load_or_recover(&p);
        assert_eq!((back, notices.is_empty(), barred), (dialogs, true, false));

        std::fs::write(p.dialogs_file(), r#"{"schema_version":9,"dialogs":{}}"#).unwrap();
        let (back, _, barred) = load_or_recover(&p);
        assert!(back.is_empty() && barred, "a newer build's file is left alone");
    }
}
