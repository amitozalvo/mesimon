//! The page while an agent waits for a folder to be trusted (T-2085): what
//! it asks and of which path, off the pane's own screen, and the two ways to
//! answer. In the place of the dialog, whose pointer and keys are not the
//! page's. A screen the daemon's reader does not know is drawn as it is.
use super::*;
use crate::live::Shot;
use mesimon_core::board::{SessionRecord, CLAUDE_REPOSITORY_NOT_ACCEPTED};
use mesimon_daemon::trust_dialog::{self, Dialog, Selected};

/// The page's words under a heading stand three columns in.
const LEAD: &str = "   ";

/// A trust question as the live screen has it, kept until another capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrustAsk {
    pub dialog: Dialog,
    /// The answer covers a whole repository.
    pub repository: bool,
    /// The path asked about is the board's checkout.
    pub checkout: bool,
}

impl TrustAsk {
    pub(crate) fn read(shot: &Shot, checkout: &std::path::Path) -> Option<Self> {
        let screen = shot.rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>();
        let dialog = trust_dialog::read_text(&screen.join("\n"))?;
        let repository = dialog.scope == trust_dialog::Scope::Repository
            || trust_dialog::codex_names_repository(&screen);
        let real = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.into());
        let checkout = dialog.folder.as_deref().is_some_and(|f| real(f.as_ref()) == real(checkout));
        Some(Self { dialog, repository, checkout })
    }
}

/// Whether the board's press on this dialog did not take.
fn missed(rec: &SessionRecord) -> bool {
    rec.detail
        .as_deref()
        .is_some_and(|d| d == trust_dialog::NOT_ACCEPTED || d == CLAUDE_REPOSITORY_NOT_ACCEPTED)
}

/// The rail's words under a session on its trust question: the question in
/// two words where the page has the rest, else what the board recorded.
pub(super) fn rail_label(app: &App, rec: &SessionRecord) -> Option<&'static str> {
    if !rec.on_trust_dialog() || missed(rec) {
        return None;
    }
    let ask = app.trust_ask(rec);
    if ask.is_none() && rec.kind == SessionKind::Codex {
        return None;
    }
    let repository = rec.on_repository_trust() || ask.is_some_and(|a| a.repository);
    Some(if repository { "trust repository?" } else { crate::app::TRUST_ROW })
}

/// The question, and each way to answer it, `width` columns wide.
pub(super) fn rows(
    app: &App,
    rec: &SessionRecord,
    ask: &TrustAsk,
    width: usize,
) -> Vec<Line<'static>> {
    let theme = &app.theme;
    let room = width.saturating_sub(LEAD.len() + 1);
    let row = |words: &str, ink: Style| {
        Line::from(vec![Span::raw(LEAD), Span::styled(truncate(words, room), ink)])
    };
    let agy = rec.kind == SessionKind::Agy;
    let who = match rec.kind {
        SessionKind::Codex => "Codex",
        SessionKind::Agy => "agy",
        _ => "Claude",
    };
    let what = match (ask.repository, agy && !ask.checkout) {
        (true, _) => "this repository",
        (_, true) => "this ticket's folder",
        _ => "this folder",
    };
    let mut lines = vec![
        Line::default(),
        row(&format!("{who} is waiting: do you trust {what}?"), theme.base()),
    ];
    if let Some(path) = &ask.dialog.folder {
        lines.push(row(&short_path(&crate::app::tilde_home(path), room), theme.dim1()));
    }
    lines.push(Line::default());
    lines.push(row(
        match rec.kind {
            SessionKind::Codex => {
                "Folder settings can run code automatically, even without a request."
            }
            SessionKind::Agy => "agy will read, edit and run files here.",
            _ => "Files here can run code without asking.",
        },
        theme.dim2(),
    ));
    // The daemon says so where it is true (`agents::agy::trust_detail`).
    if agy && rec.detail.as_deref().is_some_and(|d| d.contains("once in agy covers")) {
        let checkout = crate::app::tilde_home(&app.repo_root.to_string_lossy());
        lines.push(row(
            &format!("Trust {checkout} once in agy and later tickets do not ask."),
            theme.dim2(),
        ));
    }
    lines.push(Line::default());
    lines.extend(answers(app, rec, ask, width));
    lines.push(Line::default());
    let greets = app.board.is_crowned(rec.ticket)
        && rec.role.is_none()
        && rec.completion_seq == 0
        && app.board.ticket(rec.ticket).is_some_and(|t| t.wants_greeting());
    let last = match (missed(rec), greets) {
        (true, _) => "The last press did not take. Nothing is trusted yet.",
        (_, true) => "Nothing is trusted until you choose. The crown says hello once it starts.",
        _ => "Nothing is trusted until you choose.",
    };
    lines.push(row(last, if missed(rec) { theme.base() } else { theme.dim2() }));
    lines
}

/// The two answers, their keys the page's own. `w` only where the board can
/// press it for this session: never a helper's, nor an unread Codex screen.
fn answers(app: &App, rec: &SessionRecord, ask: &TrustAsk, width: usize) -> Vec<Line<'static>> {
    let ctx = app.frame_ctx();
    let codex = rec.kind == SessionKind::Codex;
    let ours = app.board.pane_target(rec.ticket).is_some_and(|s| s.id == rec.id);
    let mut presses = Vec::new();
    if ours && app.ticket_trust_ready(rec.ticket) {
        let covers = match (codex, ask.checkout, rec.kind == SessionKind::Agy) {
            (true, ..) => " ∙ mesimon's own hooks too",
            (_, true, _) => " ∙ covers every ticket on this board",
            (_, _, true) if ask.dialog.folder.is_some() => " ∙ this ticket only",
            _ => "",
        };
        presses.push((
            keymap::binding_for(keymap::Scope::Ticket, keymap::Verb::AcceptTrust, &ctx),
            if codex { "trust it and the hooks" } else { "trust it here" },
            format!("answers Yes{covers}"),
        ));
    }
    let cursor = match ask.dialog.selected {
        Selected::Yes => " ∙ the cursor starts on Yes",
        Selected::No => " ∙ the cursor starts on No",
        Selected::Unknown => "",
    };
    presses.push((
        keymap::binding_for(keymap::Scope::Ticket, keymap::Verb::Act, &ctx)
            .filter(|b| (b.hint)(&ctx) == "focus"),
        "answer it yourself",
        format!("opens the session{cursor}"),
    ));
    let room = width.saturating_sub(LEAD.len());
    let presses = presses.into_iter().filter_map(|(b, does, what)| {
        Some((chrome::worded_hint(b?, &ctx, &app.theme.rest, does, room), what))
    });
    // To the zone's edge: at 80 columns the longest clause ends on it.
    aligned_presses(app, width + 1, presses.collect())
}

/// `path` in `room` cells: its head and its last part, `…` between them.
fn short_path(path: &str, room: usize) -> String {
    let Some((head, last)) = path.rsplit_once('/').filter(|_| path.width() > room) else {
        return path.to_string();
    };
    let tail = format!("/…/{last}");
    let mut kept = head;
    while kept.width() + tail.width() > room {
        let Some((shorter, _)) = kept.rsplit_once('/').filter(|(h, _)| !h.is_empty()) else {
            return truncate(path, room);
        };
        kept = shorter;
    }
    format!("{kept}{tail}")
}

#[cfg(test)]
mod tests {
    use super::short_path;

    #[test]
    fn a_long_path_keeps_its_head_and_its_folder() {
        let path = "~/.local/state/mesimon/ac41/worktrees/T-1-fix-the-typo";
        assert_eq!(short_path(path, 80), path);
        assert_eq!(short_path(path, 46), "~/.local/state/mesimon/ac41/…/T-1-fix-the-typo");
        assert_eq!(short_path(path, 30), "~/.local/…/T-1-fix-the-typo");
        assert_eq!(short_path("/averyveryverylongname", 10), "/averyver~");
    }
}
