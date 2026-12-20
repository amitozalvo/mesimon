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
    /// The folder the dialog names, when the screen says.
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

/// Claude Code's folder trust dialog.
pub fn claude(lines: &[&str]) -> Option<Dialog> {
    if !lines.iter().any(|l| CLAUDE_HEADINGS.iter().any(|h| l.contains(h))) {
        return None;
    }
    // 2.1.340's worktree menu grants trust to the entire repository. Match
    // the active menu at the foot of the screen, including its warning,
    // before considering any folder-only rows earlier in the pane.
    if lines.iter().any(|line| row(line).1 == REPOSITORY_YES) {
        let visible: Vec<_> =
            lines.iter().copied().map(str::trim).filter(|l| !l.is_empty()).collect();
        let [warning @ .., first, second, footer] = visible.as_slice() else {
            return None;
        };
        // The completed confirm/cancel hints end the active menu. Their
        // typography is not part of the grant (2.1.341 lowercased both keys).
        let hints = footer.split(|c: char| c.is_whitespace() || c == '·').filter(|w| !w.is_empty());
        if !hints.map(str::to_ascii_lowercase).eq(["enter", "to", "confirm", "esc", "to", "cancel"])
        {
            return None;
        }
        let (yes_first, selected) = rows(&[first, second], REPOSITORY_YES, &["No, exit"])?;
        if selected == Selected::Unknown || warning.iter().any(|line| row(line).0) {
            return None;
        }
        let warning = warning.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
        if !warning.contains("This folder is part of the repository at:")
            && !warning.contains("Trust the whole repository:")
        {
            return None;
        }
        return Some(Dialog { scope: Scope::Repository, selected, yes_first, folder: None });
    }
    let (yes_first, selected) = rows(lines, CLAUDE_YES, CLAUDE_NO)?;
    let folder = lines
        .iter()
        .find_map(|l| l.trim().strip_prefix("Accessing workspace:"))
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .map(str::to_string);
    Some(Dialog { scope: Scope::Folder, selected, yes_first, folder })
}

/// Codex's folder trust dialog. Hook review requires a full input screen.
pub fn codex(lines: &[&str]) -> Option<Dialog> {
    if !lines.iter().any(|l| l.trim_start().starts_with(CODEX_HEADING)) {
        return None;
    }
    let (yes_first, selected) = rows(lines, CODEX_YES, CODEX_NO)?;
    Some(Dialog { scope: Scope::Folder, selected, yes_first, folder: None })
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
            assert_eq!(read_text(screen).unwrap().scope, Scope::Repository);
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
