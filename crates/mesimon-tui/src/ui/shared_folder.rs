//! The notice before the first ticket in a folder no worktree can be cut
//! from (T-2134): what tickets run on, and what gives agents worktrees.
//! Shown once per board, on `o` and before any typing, and never on a
//! checkout shared by choice (`App::open_ticket`). Nobody's agent waits on
//! it, so the needs-you colour stays off it.

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use mesimon_core::keymap::Scope;
use mesimon_daemon::worktree::Folder;

use crate::app::App;

use super::dialog::{self, Edges};

const SAYS: &str = "Tickets here run on the shared checkout.";

/// What is missing, then the column's row, since a board made here keeps
/// the shared checkout until a person changes it.
fn how(folder: Folder) -> &'static str {
    match folder {
        Folder::NoCommits => {
            "To run multiple agents in worktrees, commit at least once. Then turn worktrees on \
             in a column's Workspace setting."
        }
        Folder::NoRepo | Folder::Worktrees => {
            "To run multiple agents in worktrees, initialize a git repository and commit at \
             least once. Then turn worktrees on in a column's Workspace setting."
        }
    }
}

pub(super) fn draw(f: &mut Frame, app: &App, folder: Folder) {
    let theme = &app.theme;
    let w = usize::from(dialog::centred(f.area(), 1, dialog::MAX_W).width).saturating_sub(6);
    let how = crate::peek::wrap(how(folder), w, 6);
    let area = dialog::centred(f.area(), how.len() as u16 + 4, dialog::MAX_W);
    let tail = dialog::keys(
        app,
        Scope::SharedFolder,
        &theme.rest,
        usize::from(area.width).saturating_sub(6),
    );
    let title = dialog::title(&theme.rest, Scope::SharedFolder.word());
    let inner = dialog::frame(f, app, area, None, &theme.rest, Edges { title, tail });
    let page = Rect { x: inner.x + 2, width: inner.width.saturating_sub(4), ..inner };
    let mut lines = vec![
        Line::default(),
        Line::from(Span::styled(SAYS, theme.base().add_modifier(Modifier::BOLD))),
        Line::default(),
    ];
    lines.extend(how.into_iter().map(|row| Line::from(Span::styled(row, theme.dim1()))));
    f.render_widget(Paragraph::new(lines), page);
}
