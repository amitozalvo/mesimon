//! Is the pane showing a native trust dialog, and which row is
//! selected? (T-844.)
//!
//! Claude Code asks whether to trust a folder before it starts there, and
//! the question comes before any hook fires: `SessionStart` lands only once
//! the dialog is answered, so the screen is the one signal. Codex asks the
//! same question in its own words at the same moment (T-824). Either way
//! the card read SETUP or TRUST and only a person at the pane could go on;
//! a phone saw "needs attention" with nothing to tap.
//!
//! The board's accept is the dialog's own keys — an arrow until the Yes
//! row is selected, then Enter — pressed for a person who asked for it,
//! with the screen read before every key. This module is the whole of what
//! decides whether a key may go: the measured shape, both rows as whole
//! rows, exactly one of them selected. A screen it does not recognise is
//! `None`, and the dialog stays up for the person. It never writes
//! `~/.claude.json` or any trust setting: Claude Code keeps its own answer,
//! exactly as it does when the person presses the key themselves.
//!
//! Measured on Claude Code 2.1.302 (its binary spells the dialog: the
//! `Accessing workspace:` heading, the `Quick safety check` paragraph,
//! `cancelFirst`, `focus: "cancel"` and `hideIndexes`, so the cursor opens
//! on `No, exit` and the rows carry no numbers) and on the 2.1.28x shape
//! the lab drivers answered (`❯ 1. Yes, I trust this folder` first, numbered;
//! `ci/claude-state-e2e.py`). The cancel row reads `No, continue without
//! these permissions` where the folder pre-approves permissions. Codex's is
//! `Trust this folder?` with `› 1. Trust and continue` and `2. Quit`
//! (0.163, the fixtures in `agents::codex`); 0.166 offers `Back to Agent
//! Command Center` instead of `Quit` (T-1169, the live capture in `tui::live`).
//! agy's (1.5.9, T-1233) is `Do you trust the contents of this project?`
//! under `Accessing workspace:` and the folder, with `> Yes, I trust this
//! folder` and `No, exit`, unnumbered, the cursor `>` opening on Yes.
//! Claude Code 2.1.353 cut its dialog down (T-2085): `Trust this folder?` or
//! `Trust this repository?` with the path under it, one warning, the same two
//! rows. The heading is Codex's word for word; the option rows tell them apart.

use mesimon_backend_tmux::InputScreen;

/// Why the board's `w` may not go: the pane shows no dialog this module
/// recognises (the status line's words).
pub const NOT_RECOGNISED: &str = "trust dialog not recognised ∙ enter to attach";
/// A walk that sent no key, on the card (T-844).
pub const NOT_ACCEPTED: &str = "could not accept the trust dialog ∙ answer it in its pane";

/// Which row the dialog's cursor sits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selected {
    Yes,
    No,
    /// Neither row carries the marker. Codex's plan dialog has been seen
    /// without one; the trust dialog has not, so a key never goes blind.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Folder,
    Repository,
}

/// The dialog as the screen shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dialog {
    pub scope: Scope,
    pub selected: Selected,
    /// Whether the Yes row is drawn above the No row: which arrow reaches it.
    pub yes_first: bool,
    /// The path the answer covers, as the dialog spells it, when the screen
    /// says: the repository's where the dialog names one. Pane text.
    pub folder: Option<String>,
}

/// The one key toward the accept, from where the cursor is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Up,
    Down,
    Enter,
}

impl Dialog {
    /// The next key of an accept: Enter on the Yes row, the arrow toward it
    /// from the No row, nothing where the cursor is nowhere.
    pub fn toward_yes(&self) -> Option<Step> {
        match self.selected {
            Selected::Yes => Some(Step::Enter),
            Selected::No if self.yes_first => Some(Step::Up),
            Selected::No => Some(Step::Down),
            Selected::Unknown => None,
        }
    }
}

const CLAUDE_YES: &str = "Yes, I trust this folder";
/// 2.1.353's headings and the Yes row under each.
const CLAUDE_ASKS: &[(&str, &str, Scope)] = &[
    (" Trust this folder?", CLAUDE_YES, Scope::Folder),
    (" Trust this repository?", "Yes, I trust this repository", Scope::Repository),
];
const CLAUDE_WARNING: &str = "Files here can run code without asking.";
const REPOSITORY_YES: &str = "Yes, I trust this folder and its repository";
const CLAUDE_NO: &[&str] = &["No, exit", "No, continue without these permissions"];
const CLAUDE_HEADINGS: &[&str] =
    &["Quick safety check", "Do you trust the files in this folder", "Accessing workspace:"];
const AGY_HEADING: &str = "Do you trust the contents of this project?";
const AGY_YES: &str = "Yes, I trust this folder";
const AGY_NO: &[&str] = &["No, exit"];
const CODEX_HEADING: &str = "Trust this folder?";
const CODEX_YES: &str = "Trust and continue";
const CODEX_NO: &[&str] = &["Quit", "Back to Agent Command Center"];

/// A row of a native menu: whether the marker is on it, and its label with
/// the marker and any `N. ` number stripped.
fn row(line: &str) -> (bool, &str) {
    let (selected, _, label) = crate::plan_dialog::menu_row(line);
    (selected, label)
}

/// A row of agy's menu: its marker is `>`, and its rows carry no number.
fn agy_row(line: &str) -> (bool, &str) {
    let line = line.trim();
    match line.strip_prefix('>') {
        Some(rest) => (true, rest.trim()),
        None => (false, line),
    }
}

/// The two rows of a dialog, Yes and No, by their exact labels: their
/// order, and which one is selected. `None` unless both are on screen as
/// whole rows and at most one carries the marker.
fn rows(lines: &[&str], yes: &str, no: &[&str]) -> Option<(bool, Selected)> {
    rows_by(lines, yes, no, row)
}

fn rows_by(
    lines: &[&str],
    yes: &str,
    no: &[&str],
    row: fn(&str) -> (bool, &str),
) -> Option<(bool, Selected)> {
    let mut yes_at = None;
    let mut no_at = None;
    let mut selected = Selected::Unknown;
    let mut markers = 0;
    for (i, line) in lines.iter().enumerate() {
        let (marked, label) = row(line);
        let is_yes = label == yes;
        let is_no = no.contains(&label);
        if !is_yes && !is_no {
            continue;
        }
        if is_yes {
            yes_at = Some(i);
        } else {
            no_at = Some(i);
        }
        if marked {
            markers += 1;
            selected = if is_yes { Selected::Yes } else { Selected::No };
        }
    }
    if markers > 1 {
        return None;
    }
    Some((yes_at? < no_at?, selected))
}

/// The menu a dialog ends on: what stands over it, and its two rows. `None`
/// unless the confirm and cancel hints are the last words on the screen with
/// both rows right over them, and no other row is marked: a conversation that
/// quotes the dialog goes on under it, or holds a prompt of its own (T-2085).
fn active_menu<'a>(lines: &[&'a str]) -> Option<(Vec<&'a str>, [&'a str; 2])> {
    let visible: Vec<_> = lines.iter().copied().filter(|l| !l.trim().is_empty()).collect();
    let [over @ .., first, second, footer] = visible.as_slice() else { return None };
    // The hints' typography is not part of the question (2.1.341 lowercased
    // both keys, 2.1.28x said `exit`).
    let hints: Vec<_> = footer
        .split(|c: char| c.is_whitespace() || c == '·')
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    let hints: Vec<_> = hints.iter().map(String::as_str).collect();
    let ["enter", "to", "confirm", "esc", "to", "cancel" | "exit"] = hints.as_slice() else {
        return None;
    };
    (!over.iter().any(|line| row(line).0)).then(|| (over.to_vec(), [*first, *second]))
}

/// The path on `rows`, up to the first one `ends` names: wrapped rows are
/// joined, without the `│` Claude Code draws beside them.
fn path_on(rows: &[&str], ends: &[&str]) -> Option<String> {
    let path: String = rows
        .iter()
        .map(|l| l.trim())
        .map(|l| l.strip_prefix('│').map_or(l, str::trim))
        .take_while(|l| !ends.iter().any(|e| l.starts_with(e)))
        .collect();
    (!path.is_empty()).then_some(path)
}

/// Claude Code's folder trust dialog, the active menu at the foot of the
/// screen.
pub fn claude(lines: &[&str]) -> Option<Dialog> {
    let (over, menu) = active_menu(lines)?;
    // The heading stands one column in. A reply that quotes it is indented
    // further, and a prompt carries its mark.
    let asked = over.iter().enumerate().rev().find_map(|(at, line)| {
        let ask = CLAUDE_ASKS.iter().find(|(heading, ..)| line.trim_end() == *heading)?;
        Some((at, ask))
    });
    if let Some((at, (_, yes, scope))) = asked {
        let under = &over[at + 1..];
        if !under.last()?.trim().starts_with(CLAUDE_WARNING) {
            return None;
        }
        let (yes_first, selected) = rows(&menu, yes, CLAUDE_NO)?;
        if selected == Selected::Unknown {
            return None;
        }
        let folder = path_on(under, &["Opened from", CLAUDE_WARNING]);
        return Some(Dialog { scope: *scope, selected, yes_first, folder });
    }
    if !over.iter().any(|l| CLAUDE_HEADINGS.iter().any(|h| l.contains(h))) {
        return None;
    }
    // 2.1.340's worktree menu grants trust to the entire repository: its
    // warning is read before any folder-only row.
    if menu.iter().any(|line| row(line).1 == REPOSITORY_YES) {
        let (yes_first, selected) = rows(&menu, REPOSITORY_YES, &["No, exit"])?;
        if selected == Selected::Unknown {
            return None;
        }
        let warning = over.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
        const NAMES: [&str; 2] =
            ["This folder is part of the repository at:", "Trust the whole repository:"];
        if !NAMES.iter().any(|n| warning.contains(n)) {
            return None;
        }
        let folder = over
            .iter()
            .rposition(|l| NAMES.contains(&l.trim()))
            .and_then(|at| path_on(&over[at + 1..], &["Saying yes"]));
        return Some(Dialog { scope: Scope::Repository, selected, yes_first, folder });
    }
    let (yes_first, selected) = rows(&menu, CLAUDE_YES, CLAUDE_NO)?;
    // Beside the heading (2.1.302) or under it.
    let folder =
        over.iter().rposition(|l| l.trim().starts_with("Accessing workspace:")).and_then(|at| {
            let beside = over[at].trim().strip_prefix("Accessing workspace:")?.trim();
            if beside.is_empty() {
                path_on(&over[at + 1..], &["Quick safety check", "Do you trust"])
            } else {
                Some(beside.to_string())
            }
        });
    Some(Dialog { scope: Scope::Folder, selected, yes_first, folder })
}

/// Codex's folder trust dialog. Hook review requires a full input screen.
/// From a subdirectory or a worktree it names the repository root its answer
/// covers, under the folder it was opened in.
pub fn codex(lines: &[&str]) -> Option<Dialog> {
    let heading = lines.iter().position(|l| l.trim_start().starts_with(CODEX_HEADING))?;
    let (yes_first, selected) = rows(lines, CODEX_YES, CODEX_NO)?;
    let over = &lines[..heading];
    let root = over.iter().rposition(|l| codex_root_follows(l));
    let folder = root
        .or_else(|| over.iter().rposition(|l| l.trim() == "Folder access"))
        .and_then(|at| path_on(&over[at + 1..], &["Note:"]));
    Some(Dialog { scope: Scope::Folder, selected, yes_first, folder })
}

/// Whether Codex's dialog says its answer covers the whole repository.
pub fn codex_names_repository(lines: &[&str]) -> bool {
    lines.iter().any(|l| codex_root_follows(l))
}

/// The row over the repository root in Codex's dialog.
fn codex_root_follows(line: &str) -> bool {
    line.trim().ends_with("repository root:")
}

/// Only the local board can opt into the hook step. Keep it out of
/// read_text, which has neither a cursor nor proof of the active surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CodexMenu {
    Folder,
    Hooks,
}

pub(crate) fn codex_detail(menu: Option<CodexMenu>) -> &'static str {
    match menu {
        Some(CodexMenu::Folder) => "Codex asks to trust this folder",
        Some(CodexMenu::Hooks) => "Codex asks to review hooks",
        None => "Codex needs your trust decision ∙ open its pane",
    }
}

pub(crate) fn codex_menu(screen: &InputScreen) -> Option<(CodexMenu, Step)> {
    use crate::agents::codex::{input_ready, main_view};
    if screen.cursor.is_some() || input_ready(screen) {
        return None;
    }
    let view = main_view(screen)?;
    let lines: Vec<_> = view.lines.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
    if !lines.contains(&"Hooks need review") {
        return Some((CodexMenu::Folder, codex(&lines)?.toward_yes()?));
    }
    let ["Hooks need review", count, warning, first, second, third, footer] = lines.as_slice()
    else {
        return None;
    };
    if *warning != "Hooks can run outside the sandbox after you trust them."
        || !matches!(
            *footer,
            "enter confirm · esc skip" | "Press enter to confirm or esc to go back"
        )
    {
        return None;
    }
    if *count != "1 hook is new or changed."
        && !count
            .strip_suffix(" hooks are new or changed.")
            .and_then(|n| n.parse::<usize>().ok())
            .is_some_and(|n| n > 1)
    {
        return None;
    }
    let mut key = None;
    for (line, label, step) in [
        (first, "1. Review hooks", Step::Down),
        (second, "2. Trust all and continue", Step::Enter),
        (third, "3. Continue without trusting (hooks won't run)", Step::Up),
    ] {
        let selected = line.strip_prefix("› ");
        if selected.unwrap_or(line) != label {
            return None;
        }
        if selected.is_some() {
            if key.is_some() {
                return None;
            }
            key = Some(step);
        }
    }
    Some((CodexMenu::Hooks, key?))
}

/// One board press. A repaint can repeat a frame for several passes.
/// Only the target selection can follow an arrow, and only the hook
/// menu can follow a confirmed folder. Never retry Enter.
#[derive(Clone, Debug)]
pub(crate) struct CodexWalk {
    pub generation: Option<u64>,
    pub pane: Option<String>,
    menu: CodexMenu,
    pub hooks: bool,
    aimed: bool,
    pub entered: bool,
}

impl CodexWalk {
    pub fn new(
        generation: Option<u64>,
        pane: Option<String>,
        menu: CodexMenu,
        hooks: bool,
    ) -> Self {
        Self { generation, pane, menu, hooks, aimed: false, entered: false }
    }

    pub fn next_key(&mut self, screen: &InputScreen) -> Option<Step> {
        let (menu, step) = codex_menu(screen)?;
        if self.hooks && self.entered && self.menu == CodexMenu::Folder && menu == CodexMenu::Hooks
        {
            self.menu = menu;
            self.entered = false;
            self.aimed = false;
        }
        if menu != self.menu || self.entered || (self.aimed && step != Step::Enter) {
            return None;
        }
        self.aimed = true;
        self.entered = step == Step::Enter;
        Some(step)
    }
}

/// The board's own press on Claude Code's repository question (T-2085),
/// which no phone is offered: one arrow at most, then one Enter, each off a
/// screen that shows that question. A repaint repeats a frame for several
/// passes, so nothing is sent twice.
#[derive(Clone, Debug)]
pub(crate) struct RepositoryWalk {
    pub pane: Option<String>,
    aimed: bool,
    pub entered: bool,
}

impl RepositoryWalk {
    pub fn new(pane: Option<String>) -> Self {
        Self { pane, aimed: false, entered: false }
    }

    pub fn next_key(&mut self, dialog: &Dialog) -> Option<Step> {
        let step = dialog.toward_yes().filter(|_| dialog.scope == Scope::Repository)?;
        if self.entered || (self.aimed && step != Step::Enter) {
            return None;
        }
        self.aimed = true;
        self.entered = step == Step::Enter;
        Some(step)
    }
}

/// agy's folder trust dialog (1.5.9). The folder under `Accessing
/// workspace:` wraps at the pane's edge, so its rows are joined up to the
/// heading.
pub fn agy(lines: &[&str]) -> Option<Dialog> {
    let heading = lines.iter().position(|l| l.trim() == AGY_HEADING)?;
    let (yes_first, selected) = rows_by(&lines[heading..], AGY_YES, AGY_NO, agy_row)?;
    let folder = lines[..heading]
        .iter()
        .position(|l| l.trim() == "Accessing workspace:")
        .map(|at| lines[at + 1..heading].iter().map(|l| l.trim()).collect::<String>())
        .filter(|f| !f.is_empty());
    Some(Dialog { scope: Scope::Folder, selected, yes_first, folder })
}

/// Any harness's dialog, off a captured screen.
pub fn read(screen: &InputScreen) -> Option<Dialog> {
    let lines: Vec<&str> = screen.lines.iter().map(String::as_str).collect();
    // A live composer below a past dialog is the current input surface.
    agy(&lines)
        .or_else(|| {
            use crate::agents::claude::composer;
            (composer::read(screen) == composer::Composer::Absent).then(|| claude(&lines)).flatten()
        })
        .or_else(|| codex(&lines))
}

/// Either harness's dialog, off the pane's text.
pub fn read_text(screen: &str) -> Option<Dialog> {
    read(&InputScreen { lines: screen.lines().map(str::to_owned).collect(), cursor: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Claude Code 2.1.302's dialog as tmux captures it: the cursor opens
    /// on `No, exit`, rows unnumbered.
    const CLAUDE_302: &str = "\
 Accessing workspace: /Users/me/code/app

 Quick safety check: Is this a project you created or one you trust? (Like
 your own code, a well-known open source project, or work from your team).
 If not, take a moment to review what's in this folder first.

 Claude Code'll be able to read, edit, and execute files here.

 ❯ No, exit
   Yes, I trust this folder

 Enter to confirm · Esc to cancel
";

    /// The 2.1.28x shape the lab drivers answered: Yes first, numbered.
    const CLAUDE_28X: &str = "\
 Do you trust the files in this folder?

 ❯ 1. Yes, I trust this folder
   2. No, exit

 Enter to confirm · Esc to exit
";

    const CODEX: &str = "\
  Trust this folder? Codex can read, edit, and run files here, subject to
  your permission settings.
› 1. Trust and continue
  2. Quit
";

    fn lines(s: &str) -> Vec<&str> {
        s.lines().collect()
    }

    #[test]
    fn repository_scope_needs_the_warning_and_active_menu_without_a_composer() {
        let menu = include_str!("fixtures/trust-dialog-2.1.340/compact-80.txt");
        let full = include_str!("fixtures/trust-dialog-2.1.340/worktree-80.txt");
        let wrapped = full.replace("part of the repository", "part of the\n repository");
        for screen in [
            menu,
            full,
            &wrapped,
            include_str!("fixtures/trust-dialog-2.1.341/compact-80.txt"),
            include_str!("fixtures/trust-dialog-2.1.341/worktree-120.txt"),
        ] {
            let d = read_text(screen).unwrap();
            assert_eq!(d.scope, Scope::Repository);
            assert!(d.folder.as_deref().is_none_or(|f| f.ends_with("/fixture/checkout")), "{d:?}");
            let selected = screen.replace("❯ No", "  No").replace("   Yes", " ❯ Yes");
            assert_eq!(read_text(&selected).unwrap().selected, Selected::Yes);
        }
        for bad in [
            menu.replace("❯ No", "  No"),
            menu.replace("   Yes", " ❯ Yes"),
            menu.replace("Trust the whole repository:", "Security guide"),
            menu.replace("❯ No, exit", "❯ No, quit"),
            menu.replace("Enter to confirm · Esc to cancel", ""),
            menu.replace("Esc to cancel", "esc to"),
            menu.replace(
                "Enter to confirm · Esc to cancel",
                "enter to pick a theme · esc to cancel",
            ),
            format!("{menu}\n────────────\n❯ draft\n────────────"),
        ] {
            assert!(read_text(&bad).is_none(), "{bad}");
        }
    }

    const FOLDER_80: &str = include_str!("fixtures/trust-dialog-2.1.358/folder-80.txt");
    const FOLDER_120: &str = include_str!("fixtures/trust-dialog-2.1.358/folder-120.txt");
    const REPO_80: &str = include_str!("fixtures/trust-dialog-2.1.358/repository-80.txt");
    const REPO_120: &str = include_str!("fixtures/trust-dialog-2.1.358/repository-120.txt");

    /// The dialog since 2.1.353 (T-2085): both questions, at both widths, the
    /// wrapped path read whole and the worktree it was opened from left out.
    #[test]
    fn the_short_dialog_names_its_scope_and_its_path() {
        let checkout =
            "/private/var/folders/xx/000000000000000000000000000000/T/msmn-trust-fixture0/checkout";
        for (screen, scope) in [
            (FOLDER_80, Scope::Folder),
            (FOLDER_120, Scope::Folder),
            (REPO_80, Scope::Repository),
            (REPO_120, Scope::Repository),
        ] {
            let d = read_text(screen).expect(screen);
            assert_eq!((d.scope, d.selected, d.yes_first), (scope, Selected::No, false));
            assert_eq!(d.folder.as_deref(), Some(checkout), "{screen}");
            assert_eq!(d.toward_yes(), Some(Step::Down));
            let moved = screen.replace(" ❯ No", "   No").replace("   Yes", " ❯ Yes");
            assert_eq!(read_text(&moved).and_then(|d| d.toward_yes()), Some(Step::Enter));
            for bad in [
                screen.replace("❯ No", "  No"),
                screen.replace("   Yes", " ❯ Yes"),
                screen.replace("without asking", "when asked"),
                screen.replace("enter to confirm", "enter to pick"),
                screen.replace(" Trust this", " Trust that"),
                screen.replace("❯ No, exit", "❯ No, quit"),
                // Each heading goes with its own Yes.
                screen.replace("I trust this folder", "I trust this place"),
                screen.replace("I trust this repository", "I trust this folder"),
            ] {
                assert!(bad == screen || read_text(&bad).is_none(), "{bad}");
            }
        }
    }

    /// A resumed conversation that quotes the dialog repaints while its seat
    /// is still starting: none of it is the question, composer or not.
    #[test]
    fn a_resumed_transcript_that_quotes_the_dialog_is_not_it() {
        let quoted = include_str!("fixtures/trust-dialog-2.1.358/quoted-in-transcript.txt");
        let lines: Vec<&str> = quoted.lines().collect();
        assert!(lines.iter().any(|l| l.contains("Trust this folder?")));
        // As each frame of the repaint could leave it, cut at any row.
        for upto in 0..=lines.len() {
            assert_eq!(read_text(&lines[..upto].join("\n")), None, "cut at {upto}");
        }
        for (dialog, more) in [
            (FOLDER_80, "\n⏺ That is the dialog.\n"),
            (CLAUDE_302, "\n⏺ That is the dialog.\n"),
            (REPO_80, "\n❯ and then?\n"),
        ] {
            assert_eq!(read_text(&format!("{dialog}{more}")), None);
        }
    }

    /// `ci/pane-capture.py`'s captures of the installed Claude Code, when it
    /// names them (`release-watch.py --capture`): the wording moved three
    /// times in twenty releases, and each time the card fell back to SETUP.
    #[test]
    fn observed_trust_screens() {
        let Some(dir) = std::env::var_os("MESIMON_TRUST_CAPTURES") else { return };
        let dir = std::path::PathBuf::from(dir);
        for (name, scope) in [("folder", Scope::Folder), ("repository", Scope::Repository)] {
            for cols in [80, 120] {
                let path = dir.join(format!("{name}-{cols}.txt"));
                let screen = std::fs::read_to_string(&path).expect("a trust question captured");
                let d = read_text(&screen).unwrap_or_else(|| panic!("{name}-{cols}:\n{screen}"));
                assert_eq!(d.scope, scope, "{name}-{cols}");
                assert!(d.toward_yes().is_some(), "{name}-{cols}: no cursor read");
                assert!(d.folder.is_some_and(|f| f.ends_with("/checkout")), "{name}-{cols}: path");
            }
        }
    }

    #[test]
    fn claude_302_opens_on_no_and_takes_a_down_then_enter() {
        let d = claude(&lines(CLAUDE_302)).expect("the dialog");
        assert_eq!(d.selected, Selected::No);
        assert!(!d.yes_first);
        assert_eq!(d.folder.as_deref(), Some("/Users/me/code/app"));
        assert_eq!(d.toward_yes(), Some(Step::Down));
        let moved = CLAUDE_302.replace(" ❯ No, exit", "   No, exit").replace("   Yes,", " ❯ Yes,");
        let d = claude(&lines(&moved)).expect("the dialog, moved");
        assert_eq!(d.selected, Selected::Yes);
        assert_eq!(d.toward_yes(), Some(Step::Enter));
        // A folder that pre-approves permissions words its cancel row
        // differently; the accept row is the same.
        let perms = CLAUDE_302.replace("No, exit", "No, continue without these permissions");
        assert_eq!(claude(&lines(&perms)).map(|d| d.selected), Some(Selected::No));
    }

    #[test]
    fn claude_28x_opens_on_yes_and_an_up_reaches_it_from_no() {
        let d = claude(&lines(CLAUDE_28X)).expect("the dialog");
        assert_eq!(d.selected, Selected::Yes);
        assert!(d.yes_first);
        assert_eq!(d.folder, None);
        assert_eq!(d.toward_yes(), Some(Step::Enter));
        let moved = CLAUDE_28X.replace(" ❯ 1.", "   1.").replace("   2.", " ❯ 2.");
        assert_eq!(claude(&lines(&moved)).and_then(|d| d.toward_yes()), Some(Step::Up));
    }

    #[test]
    fn a_marker_nowhere_or_everywhere_sends_no_key() {
        let unmarked = CLAUDE_302.replace(" ❯ No, exit", "   No, exit");
        let d = claude(&lines(&unmarked)).expect("the shape still reads");
        assert_eq!(d.selected, Selected::Unknown);
        assert_eq!(d.toward_yes(), None);
        let two = CLAUDE_302.replace("   Yes,", " ❯ Yes,");
        assert_eq!(claude(&lines(&two)), None);
    }

    #[test]
    fn the_words_alone_are_not_the_dialog() {
        // A conversation that quotes the dialog, a heading with one row, a
        // row with other words on it, the composer, an empty pane.
        for not in [
            "⏺ The trust dialog says \"Yes, I trust this folder\" and \"No, exit\".\n────\n❯ \n────",
            "Quick safety check: is this a project you trust?\n ❯ Yes, I trust this folder\n",
            "Accessing workspace: /x\n ❯ Yes, I trust this folder now\n   No, exit\n",
            "────\n❯ \n────\n  ? for shortcuts",
            "",
        ] {
            assert_eq!(read_text(not), None, "{not}");
        }
        // Codex's hook review is another dialog, and the plan dialog another.
        assert_eq!(read_text("Hooks need review\n› 1. Trust these hooks\n  2. Skip"), None);
        assert_eq!(
            read_text("Implement this plan?\n› Yes, implement this plan\n  No, stay in Plan mode"),
            None
        );
    }

    const HOOKS: &str = include_str!("fixtures/codex-trust-0.177.3/hooks-80.txt");
    fn capture(s: &str) -> InputScreen {
        InputScreen { lines: s.lines().map(str::to_owned).collect(), cursor: None }
    }

    #[test]
    fn hook_review_requires_the_complete_active_menu() {
        for s in [
            HOOKS,
            include_str!("fixtures/codex-trust-0.177.3/hooks-120.txt"),
            include_str!("fixtures/codex-trust-0.153.4/hooks-80.txt"),
            include_str!("fixtures/codex-trust-0.153.4/hooks-120.txt"),
        ] {
            assert_eq!(codex_menu(&capture(s)), Some((CodexMenu::Hooks, Step::Down)));
            assert!(read_text(s).is_none());
        }
        let mut live = capture(HOOKS);
        live.cursor = Some((0, 0));
        assert_eq!(codex_menu(&live), None);
        for s in [
            HOOKS.replace("2 hooks are new or changed.", ""),
            HOOKS.replace("› ", ""),
            HOOKS.replace("  2.", "› 2."),
            HOOKS.replace("2. Trust", "4. Trust"),
            HOOKS.replace("enter confirm", "4. More\nenter confirm"),
            format!("{HOOKS}› Ask anything"),
            format!("{HOOKS}Trusting hooks..."),
            HOOKS.replace("3. Continue", "3. Maybe continue"),
            HOOKS.replace("esc skip", ""),
        ] {
            assert_eq!(codex_menu(&capture(&s)), None, "{s}");
        }
    }

    #[test]
    fn slow_repaint_and_trusting_hooks_never_repeat_a_key() {
        let two = HOOKS.replace("› 1.", "  1.").replace("  2.", "› 2.");
        let three = HOOKS
            .replace("› 1.", "  1.")
            .replace("  3.", "› 3.")
            .replace("2 hooks are", "1 hook is");
        let mut walk = CodexWalk::new(Some(1), None, CodexMenu::Folder, true);
        let folder = "Trust this folder?\n› 1. Trust and continue\n  2. Quit";
        let keys = [
            folder,
            folder,
            HOOKS,
            HOOKS,
            HOOKS,
            &two,
            &two,
            &format!("{two}Trusting hooks..."),
            &two,
        ]
        .into_iter()
        .filter_map(|s| walk.next_key(&capture(s)))
        .collect::<Vec<_>>();
        assert_eq!(keys, [Step::Enter, Step::Down, Step::Enter]);
        let mut walk = CodexWalk::new(Some(1), None, CodexMenu::Hooks, true);
        let keys = [&three, &three, &two, &two]
            .into_iter()
            .filter_map(|s| walk.next_key(&capture(s)))
            .collect::<Vec<_>>();
        assert_eq!(keys, [Step::Up, Step::Enter]);
    }

    #[test]
    fn a_repository_walk_sends_one_arrow_and_one_enter() {
        let read = |s: &str| read_text(s).unwrap();
        let yes = REPO_80.replace(" ❯ No", "   No").replace("   Yes", " ❯ Yes");
        let mut walk = RepositoryWalk::new(None);
        let keys: Vec<_> = [REPO_80, REPO_80, &yes, &yes, REPO_80]
            .into_iter()
            .filter_map(|s| walk.next_key(&read(s)))
            .collect();
        assert_eq!(keys, [Step::Down, Step::Enter]);
        // The folder's question is the other road's.
        assert_eq!(RepositoryWalk::new(None).next_key(&read(FOLDER_80)), None);
    }

    #[test]
    fn codex_opens_on_trust_and_continue() {
        let d = codex(&lines(CODEX)).expect("the dialog");
        assert_eq!(d.selected, Selected::Yes);
        assert!(d.yes_first);
        assert_eq!(d.toward_yes(), Some(Step::Enter));
        let quit = CODEX.replace("› 1.", "  1.").replace("  2. Quit", "› 2. Quit");
        assert_eq!(codex(&lines(&quit)).and_then(|d| d.toward_yes()), Some(Step::Up));
        let older = "/repo/worktree\n  Trust this folder?\n› 1. Trust and continue\n  2. Quit";
        assert_eq!(read_text(older).map(|d| d.selected), Some(Selected::Yes));
        // The screen capture carries the two rows joined by a CR in a
        // fixture; the real pane has them on their own lines.
        let unmarked = CODEX.replace("› 1.", "  1.");
        assert_eq!(codex(&lines(&unmarked)).and_then(|d| d.toward_yes()), None);
    }

    /// Codex 0.177.3 from a worktree: the answer goes to the repository root.
    #[test]
    fn codex_names_the_repository_its_answer_covers() {
        let folder = "  Folder access\n  /repo/of/mine\n\n  Trust this folder? Codex can read.\n› 1. Trust and continue\n  2. Quit";
        assert_eq!(read_text(folder).unwrap().folder.as_deref(), Some("/repo/of/mine"));
        assert!(!codex_names_repository(&lines(folder)));
        let tree = folder.replace(
            "\n\n  Trust",
            "\n\n  Note: You’re in a subdirectory of a Git project. Trusting will apply to the\n  repository root:\n  /repo/that/wraps\n  /here\n\n  Trust",
        );
        assert_eq!(read_text(&tree).unwrap().folder.as_deref(), Some("/repo/that/wraps/here"));
        assert!(codex_names_repository(&lines(&tree)));
    }

    #[test]
    fn codex_166_can_return_to_agent_command_center() {
        let screen = "  Folder access\n  /repo/worktree\n\n  Trust this folder? Codex can read, edit, and run files here.\n\n› 1. Trust and continue\n  2. Back to Agent Command Center\n\n  enter continue · esc back";
        assert_eq!(read_text(screen).and_then(|d| d.toward_yes()), Some(Step::Enter));
        let back = screen.replace("› 1.", "  1.").replace("  2.", "› 2.");
        assert_eq!(read_text(&back).and_then(|d| d.toward_yes()), Some(Step::Up));
        let unmarked = screen.replace("› 1.", "  1.");
        assert_eq!(read_text(&unmarked).and_then(|d| d.toward_yes()), None);
        for bad in [
            screen.replace("  2.", "› 2."),
            screen.replace("  2. Back to Agent Command Center", ""),
            screen.replace("Back to Agent Command Center", "Back to Agent Command Center later"),
            screen.replace("Trust this folder?", "Hooks need review"),
        ] {
            assert_eq!(read_text(&bad), None, "{bad}");
        }
    }

    /// agy 1.5.9's dialog as tmux captured it at 120 columns, the folder
    /// wrapped at the edge.
    const AGY: &str = "\
Accessing workspace:

/private/tmp/claude-501/-Users-me-worktrees-T-1233-agy-words-into-its-
pane-paste/scratchpad/untrusted

Do you trust the contents of this project?

Antigravity CLI requires permission to read, edit, and execute files here.

> Yes, I trust this folder
  No, exit

  ↑/↓ Navigate · enter Confirm
                                                    auto · Gemini 3.8 Flash · high
";

    #[test]
    fn an_older_claude_dialog_names_its_folder_beside_or_under_the_heading() {
        let named = |s: &str| read_text(s).unwrap().folder;
        assert_eq!(named(CLAUDE_302).as_deref(), Some("/Users/me/code/app"));
        let under = CLAUDE_302
            .replace("workspace: /Users/me/code/app", "workspace:\n\n /Users/me/\n code/app");
        assert_eq!(named(&under).as_deref(), Some("/Users/me/code/app"));
        assert_eq!(named(CLAUDE_28X), None);
    }

    #[test]
    fn agy_opens_on_yes_and_an_up_reaches_it_from_no() {
        let d = read_text(AGY).expect("the dialog");
        assert_eq!(d.selected, Selected::Yes);
        assert!(d.yes_first);
        assert_eq!(
            d.folder.as_deref(),
            Some("/private/tmp/claude-501/-Users-me-worktrees-T-1233-agy-words-into-its-pane-paste/scratchpad/untrusted")
        );
        assert_eq!(d.toward_yes(), Some(Step::Enter));
        let moved = AGY.replace("> Yes,", "  Yes,").replace("  No, exit", "> No, exit");
        assert_eq!(read_text(&moved).and_then(|d| d.toward_yes()), Some(Step::Up));
        for bad in [
            AGY.replace("> Yes,", "  Yes,"),
            AGY.replace("  No, exit", "> No, exit"),
            AGY.replace("  No, exit\n", ""),
            AGY.replace("Do you trust the contents of this project?", "Trust it?"),
        ] {
            assert_eq!(read_text(&bad).and_then(|d| d.toward_yes()), None, "{bad}");
        }
    }

    #[test]
    fn a_captured_screen_reads_the_same() {
        let screen =
            InputScreen { lines: CLAUDE_302.lines().map(str::to_string).collect(), cursor: None };
        assert_eq!(read(&screen).map(|d| d.selected), Some(Selected::No));
    }
}
