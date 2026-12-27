//! The home folder guard's screen (T-2134, `crate::home`), drawn before
//! there is a board or an `App`: Setup's own frame and rows, in the theme's
//! greys. It waits on nobody's agent, so the needs-you colour stays off it.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use crate::home::Warning;
use crate::text::truncate;
use crate::theme::Theme;

use super::dialog;

const ROWS: [(&str, &str); 2] =
    [("Quit", "make nothing here"), ("Make a board of my home folder", "agents work in all of it")];

pub(crate) fn draw(f: &mut Frame, theme: &Theme, warning: &Warning) {
    let ink = &theme.rest;
    let key = Style::default().fg(ink.base).add_modifier(Modifier::BOLD);
    let word = Style::default().fg(ink.dim2);
    let mut keys: Vec<Span<'static>> = Vec::new();
    for (i, (k, says)) in [("jk", "choose"), ("enter", "done"), ("q", "quit")].iter().enumerate() {
        if i > 0 {
            keys.push(Span::styled(" ∙ ", Style::default().fg(ink.dim3)));
        }
        keys.push(Span::styled(*k, key));
        keys.push(Span::styled(format!(" {says}"), word));
    }
    let edges = dialog::Edges { title: dialog::title(ink, "mesimon › home folder"), tail: keys };
    let inner = dialog::bare_frame(f, theme, f.area(), None, ink, edges);
    if inner.width < 20 || inner.height < 8 {
        return;
    }
    let page = Rect { x: inner.x + 2, width: inner.width.saturating_sub(4), ..inner };
    let w = usize::from(page.width);
    let say = |s: &str, style: Style| Line::from(Span::styled(truncate(s, w), style));
    let mut lines = vec![
        Line::default(),
        say("This is your home folder", theme.base().add_modifier(Modifier::BOLD)),
        Line::default(),
        say("A board belongs to one project. Made here, it takes in your whole home", theme.dim1()),
        say("folder, and an agent you start works in all of it.", theme.dim1()),
        Line::default(),
        say("Nothing has been made yet. To open a project instead, quit and run:", theme.dim1()),
        Line::default(),
        say("  cd your-project", theme.base()),
        say("  mesimon", theme.base()),
        Line::default(),
    ];
    for (i, (label, detail)) in ROWS.iter().enumerate() {
        let on = (i == 1) == warning.make;
        let ramp = if on { &theme.sel } else { &theme.rest };
        let label_style = if on {
            Style::default().fg(ramp.base).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(ramp.dim1)
        };
        let mut spans = vec![
            Span::styled(if on { "› " } else { "  " }, Style::default().fg(ramp.dim2)),
            Span::styled(truncate(label, w.saturating_sub(4)), label_style),
            Span::raw("  "),
        ];
        let used: usize = spans.iter().map(|s| s.content.width()).sum();
        let detail = truncate(detail, w.saturating_sub(used));
        let pad = w.saturating_sub(used + detail.width());
        spans.push(Span::styled(detail, Style::default().fg(ramp.dim2)));
        spans.push(Span::raw(" ".repeat(pad)));
        let ground = if on { theme.selected_row() } else { Style::default() };
        lines.push(Line::from(spans).style(ground));
    }
    f.render_widget(Paragraph::new(lines), page);
}
