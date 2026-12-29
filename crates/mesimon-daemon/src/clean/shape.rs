//! What mesimon writes, by name and by kind. A clean removes a file only when
//! its name has the shape a writer of mesimon's gives it and it is the kind of
//! thing that writer makes, one file at a time, and a folder only once that
//! leaves it empty. Everything else is a person's, wherever it is: a draft
//! saved in `open/`, a folder called like a file that was moved aside.

use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rustix::fs::{open, openat, unlinkat, AtFlags, Mode, OFlags};
use rustix::io::Errno;

use Shape::*;

/// One thing a folder of mesimon's can hold. In a name, `{…}` stands for a
/// part that differs ([`is_part`]).
pub enum Shape {
    /// A regular file.
    File(&'static str),
    /// One written by `store::write_atomic`: the file, the one a save was cut
    /// off in, and the ones moved aside because they could not be read.
    Saved(&'static str),
    /// One written by `codex::write_json`, whose cut-off save has an id.
    Json(&'static str),
    /// A regular file nobody may write to.
    ReadOnly(&'static str),
    Socket(&'static str),
    /// A socket, or the link Codex puts in place of one.
    CodexSocket(&'static str),
    Folder(&'static str, &'static [Shape]),
    /// A folder that is a ticket, which its `ticket.toml` says.
    Ticket(&'static str),
}

pub const TICKET_FILE: &str = "ticket.toml";

const HOOKS: &[Shape] = &[
    File("{uuid}.json"),
    Json("{uuid}.preview.json"),
    Json("{uuid}.codex.json"),
    Json("{uuid}.cleanup-{hex16}-{hex32}.json"),
];

/// The mod as `modroad::lay` and `lay_load_probe` lay it, and what Claude Code
/// adds beside it.
const MOD: &[Shape] = &[
    Folder(".claude-plugin", &[Saved("plugin.json")]),
    Folder(
        "hooks",
        &[
            Saved("hooks.json"),
            Saved("register.ts"),
            Saved("register.test.ts"),
            Saved("load.ts"),
            Saved("load.test.ts"),
        ],
    ),
    Saved(".gitignore"),
    File("tsconfig.json"),
];

/// A board's state directory. `worktrees/` has rules of its own, and
/// `mod-log/` is a recording somebody asked for, which stays.
pub const STATE: &[Shape] = &[
    File("activity.jsonl"),
    File("activity.jsonl.1"),
    Folder(
        "agy",
        &[
            File("{uuid}.json"),
            Folder("{uuid}", &[Folder(".agents", &[File("hooks.json"), File("mcp_config.json")])]),
        ],
    ),
    Saved("assistant-ops.json"),
    Saved("assistants.json"),
    Saved("costs.json"),
    File("crown-acts.jsonl"),
    File("crown-acts.jsonl.1"),
    Saved("crown.json"),
    File("daemon.log"),
    File("daemon.log.1"),
    Saved("dialogs.json"),
    Saved("duplicate-pending.json"),
    // Named by `app::edit_file_name` and `hand_answers::hand_field_outside`.
    Folder(
        "edit",
        &[
            File("new-ticket.md"),
            File("helper-prompt.md"),
            File("hand.md"),
            File("ask-{key}.md"),
            File("ask-{slug}.md"),
            File("global-CROWN.md"),
            File("board-CROWN.md"),
            File("{key}.md"),
            File("{key}-{ulid}.md"),
            File("{key}-new.md"),
            File("{key}-note.md"),
            File("{key}-question.md"),
            File("{key}-answer.md"),
        ],
    ),
    Saved("forge.json"),
    File("gate-passed"),
    File("global-CROWN.md"),
    Folder("hooks", HOOKS),
    Saved("machine-assistants.json"),
    Folder("merges", &[Saved("{ulid}.json")]),
    Saved("mesophon-retired-unknown"),
    Saved("mesophon-retired.json"),
    Saved("mesophon.json"),
    Folder(
        "mod",
        &[
            Saved("probe.json"),
            Saved("road.json"),
            Folder("load-probe", MOD),
            Folder("{word}-{hex8}", MOD),
        ],
    ),
    // The copies `agy::private_copy` makes to open.
    Folder("open", &[Folder("{uuid}", &[ReadOnly("{any}.md"), File(".{hex32}.tmp")])]),
    Saved("prefs.json"),
    Saved("queue.json"),
    File("restarted-for-paired"),
    Saved("sessions.json"),
    Saved("started.json"),
    Folder("team-chunks", &[Saved("{hex64}")]),
    Saved("team.json"),
    File("tmux.conf"),
    Saved("train.json"),
    Saved("worktrees.json"),
    File(".worktrees.json.{ulid}.tmp"), // `Pin::replace`
];

/// A board's runtime directory.
pub const RUNTIME: &[Shape] = &[
    Json("cdx-{hex16}.json"),
    File("cdx-{hex16}.app-server.log"),
    Json("cdx-{hex16}.{hex}.input"),
    CodexSocket("cdx-{hex16}-{hex8}-ui.sock"),
    CodexSocket("cdx-{hex16}-{hex8}-up.sock"),
    File("daemon.lock"),
    Socket("hook.sock"),
    Socket("orch.sock"),
    File("shellenv.dump"),
    Saved("shellenv.env"),
    Socket("tmux.sock"),
    Socket("tmux-alt.sock"),
    // A release on its way in, as `ci/release.sh` packs one.
    Folder(
        "update",
        &[
            File("mesimon-{word}.tar.gz"),
            Folder(
                "mesimon-{word}",
                &[
                    File("mesimon"),
                    File("mesimon-tmux"),
                    File("README.md"),
                    File("LICENSE"),
                    File("NOTICE"),
                    File("TRADEMARK.md"),
                    Folder(
                        "licenses-bundled",
                        &[
                            File("tmux-COPYING"),
                            File("libevent-LICENSE"),
                            File("ncurses-COPYING"),
                            File("utf8proc-LICENSE"),
                        ],
                    ),
                ],
            ),
        ],
    ),
];

const TICKET: &[Shape] = &[
    Saved(TICKET_FILE),
    Folder("notes", &[Saved("{ulid}.md")]),
    Folder("attachments", &[Saved("{ulid}.json"), File("{ulid}.{ext}")]),
];

/// `board/tickets/`: a ticket by its key, or set aside while that changes.
pub const TICKETS: &[Shape] = &[Ticket("{key}"), Ticket(".rekey-{ulid}")];

/// `<project>/.mesimon`.
pub const MESIMON: &[Shape] = &[
    File("CROWN.md"),
    File(".CROWN.{n}.{ulid}.tmp"),
    Folder(
        "board",
        &[
            Saved("columns.toml"),
            Folder(
                "imports",
                &[
                    Folder("receipts", &[Saved("{hex64}.json")]),
                    Folder("staging", &[Folder("{hex64}", TICKET)]),
                ],
            ),
            Folder("proposals", &[Saved("{ulid}.json")]),
            Folder("tickets", TICKETS),
        ],
    ),
];

/// A notification helper of `notification_app`'s, by its two makers.
const HELPER: &[Shape] = &[
    File("ready"),
    File("notify.applescript"),
    Folder(
        "Mesimon.app",
        &[Folder(
            "Contents",
            &[
                File("Info.plist"),
                File("PkgInfo"),
                Folder("_CodeSignature", &[File("CodeResources")]),
                Folder("MacOS", &[File("terminal-notifier"), File("applet")]),
                Folder(
                    "Resources",
                    &[
                        File("Mesimon.icns"),
                        File("Terminal.icns"),
                        File("applet.rsrc"),
                        Folder("Scripts", &[File("main.scpt")]),
                        Folder(
                            "en.lproj",
                            &[File("Credits.rtf"), File("InfoPlist.strings"), File("MainMenu.nib")],
                        ),
                    ],
                ),
            ],
        )],
    ),
];

/// What mesimon keeps for the whole computer, beside the boards' own state
/// (`docs/PROMISES.md`, "What mesimon writes"). `CROWN.md` and `team/` have
/// rules of their own.
pub const MACHINE: &[Shape] = &[
    Saved("agy-models.tsv"),
    Saved("links.toml"),
    File(".links.toml.{ulid}.tmp"), // `Pin::replace`
    Folder(
        "notifications",
        &[
            File("shin-{hex64}.png"),
            File("{slug}-{hex64}.wav"),
            File(".{slug}-{uuid}.tmp"),
            Folder("app-{hex64}", HELPER),
            Folder("applet-{hex64}", HELPER),
            Folder(".app-{uuid}", HELPER),
        ],
    ),
    Saved("prefs.json"),
    Saved("tiers.toml"),
    File("update-check.json"),
    Saved("usage.json"),
    File("usage.lock"),
    File("welcomed"),
];

/// `team/`, beside `boards/`.
pub const TEAM: &[Shape] =
    &[Saved("assistants.json"), File("assistants.lock"), Saved("device.toml"), File("device.lock")];

/// A state directory no board ever ran in.
pub const SCRAP: &[Shape] = &[Folder("hooks", HOOKS)];

/// Whether `part` is what `{kind}` stands for.
fn is_part(kind: &str, part: &str) -> bool {
    let hex = || part.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
    match kind {
        "any" => true,
        "n" => part.bytes().all(|b| b.is_ascii_digit()),
        "hex" => part.len() <= 16 && hex(),
        "hex8" => part.len() == 8 && hex(),
        "hex16" => part.len() == 16 && hex(),
        "hex32" => part.len() == 32 && hex(),
        "hex64" => part.len() == 64 && hex(),
        "uuid" => part.parse::<uuid::Uuid>().is_ok_and(|id| id.to_string() == part),
        "ulid" => part.parse::<ulid::Ulid>().is_ok_and(|id| id.to_string() == part),
        "key" => mesimon_core::links::is_ticket_key(part),
        "ext" => {
            const EXTENSIONS: [&str; 11] =
                ["pdf", "png", "jpg", "gif", "webp", "zip", "docx", "xlsx", "gz", "txt", "bin"];
            EXTENSIONS.contains(&part)
        }
        "slug" => part.bytes().all(|b| word(b) && !b.is_ascii_uppercase()),
        "word" => part.bytes().all(|b| word(b) || matches!(b, b'.' | b'_')),
        _ => unreachable!("no part is called {kind}"),
    }
}

/// Whether `name` is `pattern`, each `{…}` in it at least one character.
fn fits(pattern: &str, name: &str) -> bool {
    let Some((lead, rest)) = pattern.split_once('{') else { return pattern == name };
    let Some(name) = name.strip_prefix(lead) else { return false };
    let (kind, rest) = rest.split_once('}').expect("a pattern closes its parts");
    let mut ends = (1..=name.len()).filter(|n| name.is_char_boundary(*n));
    ends.any(|n| is_part(kind, &name[..n]) && fits(rest, &name[n..]))
}

/// `pattern` with its extension replaced, as `Path::with_extension` does it.
fn with_extension(pattern: &str, extension: &str) -> String {
    let stem = pattern.rfind('.').filter(|at| *at > 0).map_or(pattern, |at| &pattern[..at]);
    format!("{stem}.{extension}")
}

impl Shape {
    fn is_name(&self, name: &str) -> bool {
        match self {
            File(p) | ReadOnly(p) | Socket(p) | CodexSocket(p) | Folder(p, _) | Ticket(p) => {
                fits(p, name)
            }
            Json(p) => fits(p, name) || fits(&with_extension(p, "{hex32}.tmp"), name),
            Saved(p) => {
                fits(p, name)
                    || fits(&with_extension(p, "tmp"), name)
                    || fits(&format!("{p}.quarantine-{{n}}"), name)
                    || fits(&format!("{p}.quarantine-{{n}}-{{n}}"), name)
            }
        }
    }

    fn is_kind(&self, path: &Path, meta: &std::fs::Metadata) -> bool {
        let kind = meta.file_type();
        match self {
            File(_) | Saved(_) | Json(_) => kind.is_file(),
            ReadOnly(_) => kind.is_file() && meta.mode() & 0o222 == 0,
            Socket(_) => kind.is_socket(),
            CodexSocket(_) => kind.is_socket() || kind.is_symlink(),
            Folder(..) => kind.is_dir(),
            Ticket(_) => {
                kind.is_dir()
                    && path.join(TICKET_FILE).symlink_metadata().is_ok_and(|m| m.is_file())
            }
        }
    }

    fn inside(&self) -> Option<&'static [Shape]> {
        match self {
            Folder(_, inside) => Some(inside),
            Ticket(_) => Some(TICKET),
            _ => None,
        }
    }
}

/// Whether a file or folder called `name` is one `shapes` knows.
#[cfg(test)]
pub fn knows(shapes: &[Shape], name: &str) -> bool {
    shapes.iter().any(|s| s.is_name(name))
}

/// What is in a folder of mesimon's, every folder in it read too.
#[derive(Debug, Default)]
pub struct Sorted {
    base: PathBuf,
    /// The files mesimon wrote.
    pub files: Vec<PathBuf>,
    /// The folders it made that hold nothing else, innermost first.
    pub folders: Vec<PathBuf>,
    /// Everything it did not make, each by its own path.
    pub others: Vec<PathBuf>,
}

/// Sort what is in `base`, which holds `shapes`.
pub fn sort(base: &Path, shapes: &[Shape]) -> Sorted {
    let mut out = Sorted { base: base.to_path_buf(), ..Sorted::default() };
    if base.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        out.read(base, shapes);
    }
    out
}

/// What is in the ticket at `path`; `None` where that is no ticket.
pub fn ticket(path: &Path) -> Option<Sorted> {
    let meta = path.symlink_metadata().ok()?;
    let name = path.file_name()?.to_str()?;
    let is = TICKETS.iter().any(|s| s.is_name(name) && s.is_kind(path, &meta));
    (is && !is_checkout(path)).then(|| sort(path, TICKET))
}

/// Whether `dir` is a git checkout or a project with a board: whatever is in
/// it is somebody's, by any name.
pub fn is_checkout(dir: &Path) -> bool {
    [".git", ".mesimon"].iter().any(|name| dir.join(name).symlink_metadata().is_ok())
}

impl Sorted {
    /// Sort `dir` into this. Whether nothing in it is somebody else's.
    fn read(&mut self, dir: &Path, shapes: &[Shape]) -> bool {
        let entries: std::io::Result<Vec<_>> = std::fs::read_dir(dir).and_then(Iterator::collect);
        let Some(mut entries) = entries.ok().filter(|_| !is_checkout(dir)) else {
            self.others.push(dir.to_path_buf());
            return false;
        };
        entries.sort_by_key(std::fs::DirEntry::file_name);
        let mut ours = true;
        for entry in entries {
            let (path, name) = (entry.path(), entry.file_name());
            let shape = path.symlink_metadata().ok().zip(name.to_str()).and_then(|(meta, name)| {
                // Finder's, in any folder it showed.
                const FINDERS: &Shape = &File(".DS_Store");
                let mut all = shapes.iter().chain([FINDERS]);
                all.find(|s| s.is_name(name) && s.is_kind(&path, &meta))
            });
            match shape.map(Shape::inside) {
                Some(None) => self.files.push(path),
                Some(Some(inside)) if self.read(&path, inside) => self.folders.push(path),
                Some(Some(_)) => ours = false,
                None => {
                    self.others.push(path);
                    ours = false;
                }
            }
        }
        ours
    }

    /// Whether mesimon made anything here.
    pub fn any(&self) -> bool {
        !self.files.is_empty() || !self.folders.is_empty()
    }

    /// Remove mesimon's files but for `stays` and what is in it, then each of
    /// its folders that is empty now. Something that came since is in none of
    /// the lists.
    pub fn remove(&self, stays: &[&Path]) -> Result<()> {
        // git names a checkout by its real path.
        let real = self.base.canonicalize().unwrap_or_else(|_| self.base.clone());
        let kept = |file: &Path| {
            let inside = file.strip_prefix(&self.base).unwrap_or(file);
            stays.iter().any(|s| file.starts_with(s) || real.join(inside).starts_with(s))
        };
        for file in self.files.iter().filter(|f| !kept(f)) {
            match unlink(&self.base, file, AtFlags::empty()) {
                Ok(()) | Err(Errno::NOENT) => {}
                Err(e) => return Err(e).with_context(|| format!("remove {}", file.display())),
            }
        }
        for folder in &self.folders {
            let _ = unlink(&self.base, folder, AtFlags::REMOVEDIR); // Only when empty.
        }
        Ok(())
    }
}

/// Remove `path`, reached from `base` through real folders only: one that
/// became a link meanwhile leads nowhere.
fn unlink(base: &Path, path: &Path, flags: AtFlags) -> rustix::io::Result<()> {
    let folder = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let inside = path.strip_prefix(base).map_err(|_| Errno::INVAL)?;
    let mut dir = open(base, folder, Mode::empty())?;
    for part in inside.parent().into_iter().flatten() {
        dir = openat(&dir, part, folder, Mode::empty())?;
    }
    unlinkat(&dir, inside.file_name().ok_or(Errno::INVAL)?, flags)
}
