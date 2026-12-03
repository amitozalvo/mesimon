//! The transcript dialog (T-921): one message of the cursor card's agent
//! conversation, hung under the card over a receded board. The title wears
//! the session's mark, the one its card row shows, and says where in the
//! conversation the reader is, `✻ TRANSCRIPT ∙ i of n`, and what came since
//! (T-1152: the note reader hangs in the same place, and the mark is how
//! the two tell apart); the message's first row says who wrote it, when,
//! and the steps that followed it; the rest is the message as the ticket
//! page draws it — a reply as its preview renders one, a person's words on
//! the raised ground behind the prompt mark — scrolled by `jk`.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use mesimon_core::keymap::Scope;
use mesimon_core::mesophon::RowKind;

use super::dialog::{self, Edges};
use crate::app::App;
use crate::rich::Newline;

/// The dialog's inner rows and width, terminal permitting: a medium
/// window, the reply's reading measure.
/// The note reader (T-1139) hangs at the same measure.
pub(super) const ROWS: u16 = 14;
pub(super) const WIDTH: u16 = 68;
/// The two cells between the frame and the words, where a person's
/// message wears its prompt mark: the ticket page's gutter.
const PAD: &str = super::ticket::GUTTER;

/// When a message was written: the clock today, how long ago before that.
pub(crate) fn when(ms: Option<u64>, now_ms: u64) -> String {
    match ms {
        Some(ms) if crate::frame_clock::before(now_ms, ms.saturating_add(20 * 3_600_000)) => {
            crate::localtime::clock_word(ms / 1000).unwrap_or_default()
        }
        Some(ms) => crate::text::age_slot(now_ms, ms, false),
        None => String::new(),
    }
}

/// `9 steps ∙ Read, Edit, Bash`: what followed the message.
pub(super) fn steps_word(steps: usize, tools: &[String]) -> String {
    match steps {
        0 => String::new(),
        1 => format!("1 step ∙ {}", tools.join(", ")),
        n => format!("{n} steps ∙ {}", tools.join(", ")),
    }
}

pub(super) fn draw(f: &mut Frame, app: &App) {
    let Some(t) = app.open_transcript_view() else { return };
    let theme = &app.theme;
    let screen = f.area();
    let mut area = dialog::placed(app, screen, ROWS, WIDTH);
    // The row above the footer stays the screen's, as a list's does.
    let whole_y = screen.bottom().saturating_sub(2);
    area.height = area.height.min(whole_y.saturating_sub(area.y)).max(3);
    // Inside the frame, and two cells in from its edge: the title's column.
    let inner = Rect {
        x: area.x + 1,
        y: area.y + 1,
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(2),
    };
    let body = Rect { x: inner.x + 2, width: inner.width.saturating_sub(4), ..inner };
    let fits = body.width >= 8 && body.height >= 3;

    // The words are measured before the edge is drawn, so the edge's `jk`
    // offers a scroll on the very frame that has one.
    let scrolled = t.pager.view.get().max > 0;
    let words = t.message().filter(|_| fits).map(|m| words(app, t, m, body));
    if scrolled != (t.pager.view.get().max > 0) {
        crate::frame_clock::after_ms(0); // settle the footer underneath the dialog
    }
    app.ctx_dirty();

    let mark = crate::glyphs::kind_mark(t.kind, theme.glyph_tier());
    let mut title = dialog::title(&theme.rest, format!("{mark} TRANSCRIPT"));
    if !t.messages().is_empty() {
        title.push(Span::styled(
            format!(" ∙ {} of {}", t.idx + 1, t.messages().len()),
            theme.dim2(),
        ));
    }
    let fresh = t.unseen();
    if fresh > 0 {
        title.push(Span::styled(" ∙ ", theme.dim2()));
        title.push(Span::styled(
            format!("{fresh} new"),
            Style::default().fg(theme.rest.base).add_modifier(Modifier::BOLD),
        ));
    }
    // The keys that read go in the edge; Esc is the footer's.
    let tail = dialog::reading_keys(
        app,
        Scope::Transcript,
        &theme.rest,
        inner.width.saturating_sub(4).into(),
    );
    dialog::frame(f, app, area, None, &theme.rest, Edges { title, tail });
    dialog::notch(f, app, area);
    if !fits {
        return;
    }
    let Some((head, shown, keys)) = words else {
        // A conversation cut short, or started over with nothing said yet.
        let quiet = Line::from(Span::styled("nothing said yet", theme.dim2()));
        f.render_widget(Paragraph::new(quiet), Rect { height: 1, ..body });
        return;
    };
    f.render_widget(Paragraph::new(head), Rect { height: 1, ..body });
    // The words are drawn from the frame's inner edge: a person's carry
    // their mark in the two-cell pad and the raised ground across the
    // whole inside, as the ticket page's do.
    let words = Rect { y: body.y + 2, height: body.height - 2, ..inner };
    f.render_widget(Paragraph::new(shown), words);
    // A ticket key's tip hangs inside the frame (T-1576), covering both the
    // header row and the words below it.
    let tip_rect = Rect { y: body.y, height: body.height, ..inner };
    app.tip_area.replace(Some(crate::ui::TipArea::of(tip_rect, Some(t.ticket), keys)));
}

/// The message's first row (who, when, the steps that followed it) and its
/// words in the window `jk` scrolls, measured into the dialog's `Pager`.
fn words(
    app: &App,
    t: &crate::transcript::Transcript,
    m: &crate::transcript::Message,
    body: Rect,
) -> (Line<'static>, Vec<Line<'static>>, std::rc::Rc<Vec<crate::rich::MarkedLink>>) {
    let theme = &app.theme;
    let width = body.width as usize;
    let selected = app.transcript_cursor_source();

    // Who, when, and the steps that followed, at the right: the ticket
    // page's head at the dialog's width.
    let closed = t.person_hand(m).and_then(|h| h.closed.as_deref());
    let (mut head, head_keys) = crate::rich::with_marking(|| {
        super::ticket::message_head(
            theme,
            t.kind,
            m,
            width,
            mesimon_core::clock::now_ms(),
            closed,
            t.asker_of(m),
            selected.as_ref(),
        )
    });

    // The words: a person's read as they typed them, on the raised ground
    // behind the prompt mark (the ticket page's look, T-1152); the agent's
    // as the ticket page reads a reply; a notice in the quiet ink; a raised
    // hand's in the needs-you colour (T-1155).
    let prompt = super::ticket::persons(m);
    // A typed ask's question, reason and link are a line each (T-1607).
    let typed = t.person_hand(m).is_some_and(|h| h.typed);
    let newline = if m.kind == RowKind::Prompt || typed { Newline::Break } else { Newline::Space };
    let key = crate::transcript::doc_key(m);
    let (rows, body_keys) = if t.is_rename(m) {
        (
            std::rc::Rc::new(super::ticket::rename_rows(&crate::peek::sanitize(t.text(m)), width)),
            std::rc::Rc::default(),
        )
    } else if let Some(events) = m.crown.as_ref().and_then(|c| c.wake.as_deref()) {
        let rows = super::ticket::rendered_custom(app, key, width, selected.clone(), |sel| {
            crate::rich::render_wake(events, width, theme, sel, |k| {
                app.want_key(k);
                app.key_ticket(k).is_none()
            })
        });
        (rows, super::ticket::rendered_keys(app))
    } else {
        let rows = super::ticket::rendered_with_link(
            app,
            key,
            width,
            || mesimon_core::text::scrub_message_cells(t.text(m)),
            newline,
            selected.clone(),
        );
        (rows, super::ticket::rendered_keys(app))
    };
    // What started the crown's turn, under its words (T-1162).
    let (cause, cause_keys) =
        crate::rich::with_marking(|| super::ticket::cause_row(theme, m, width, selected.as_ref()));
    let total = rows.len() + usize::from(cause.is_some());
    let budget = usize::from(body.height.saturating_sub(2));
    let mut at = t.pager.window(Some(key), total, budget, false);
    if t.reveal_link.replace(false) {
        if let Some(row) = rows
            .iter()
            .chain(cause.iter())
            .position(|line| line.spans.iter().any(|s| crate::rich::is_picked(s.style)))
        {
            // Leave room for the cut marker: a newly selected link is visible
            // on this frame, even when it was below the old reading window.
            if row < at || row >= at + budget.saturating_sub(1).max(1) {
                t.pager.jump(row);
                at = t.pager.window(Some(key), total, budget, false);
            }
        }
    }
    let body_in_window = rows.len().saturating_sub(at).min(budget);
    let mut shown: Vec<Line<'static>> =
        rows.iter().chain(cause.iter()).skip(at).take(budget).cloned().collect();
    let mut gathered = crate::rich::Gathered::default();
    gathered.remap(&mut head, 0, &head_keys);
    for (idx, line) in shown.iter_mut().enumerate() {
        if idx < body_in_window {
            gathered.remap(line, 1, &body_keys);
        } else {
            gathered.remap(line, 2, &cause_keys);
        }
    }
    if at + shown.len() < total {
        crate::rich::mark_cut(&mut shown, width, theme);
    }
    for (r, line) in shown.iter_mut().enumerate() {
        super::ticket::ink_message(theme, m, line);
        if !prompt {
            line.spans.insert(0, Span::raw(PAD));
            continue;
        }
        // The mark on the message's first row only, not a scrolled
        // window's; the ground runs to the frame on both sides.
        *line = super::ticket::persons_row(
            theme,
            std::mem::take(line),
            at + r == 0,
            width + 2 * PAD.len(),
        );
    }
    (head, shown, std::rc::Rc::new(gathered.keys))
}
