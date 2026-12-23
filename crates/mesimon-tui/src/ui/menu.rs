//! The Esc menu — everything that acts on the board as a whole, plus the two
//! lists that are not the board — and the lists one level under Settings
//! (the agent prompts, the tiers), which share its row drawing. The
//! Settings dialog itself is `settings`.
//!
//! These actions deliberately have no key of their own: they are rare, they
//! are not about the selection, and a menu row has room to say what it will do
//! in full words before you commit to it. Rows come from `keymap::menu_items`,
//! filtered to what applies right now, so the menu is never a list of things
//! that would do nothing. Framed (`dialog`): its name in the top edge, its
//! keys in the bottom one.

use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use mesimon_core::keymap::{self, MenuItem, Scope};

use crate::app::{App, ColumnSubject, Mode, SharingRow, TierField, TierRow};
use crate::qr::Qr;
use crate::text::truncate;

use super::dialog::{self, ListRow};

pub(super) fn draw(f: &mut Frame, app: &App, idx: usize) {
    let items = keymap::menu_items(&app.frame_ctx());
    draw_list(f, app, idx, "MENU", Scope::Menu, &items);
}

pub(super) fn draw_file_path(f: &mut Frame, app: &App, buffer: &crate::text::EditBuffer) {
    draw_rows(
        f,
        app,
        0,
        "ATTACH FILE",
        &[("File path".into(), "Up to 10 MiB".into())],
        &[],
        Some(("Path: ", buffer)),
    );
}

pub(super) fn draw_merge_branch(f: &mut Frame, app: &App, buffer: &crate::text::EditBuffer) {
    draw_rows(
        f,
        app,
        0,
        "INTEGRATION BRANCH",
        &[("Branch".into(), "Existing local branch in every repository".into())],
        &[],
        Some(("Branch: ", buffer)),
    );
}

/// The dialog's name with the scope after it when it is this board's
/// (T-361): the title and the `b` hint are the two places that say which
/// scope is live, so a stale scope is never silent.
fn scoped(app: &App, name: &str) -> String {
    if app.settings_board_scope {
        format!("{name} ∙ THIS BOARD")
    } else {
        name.to_string()
    }
}

/// The column settings dialog (T-117), drawn as a Settings page since
/// T-806: `draw_table`. A new column and a rename stand on the Name row
/// alone, a text field edited in place with the hardware cursor, which is
/// `draw_dense`'s shape.
pub(super) fn draw_column(f: &mut Frame, app: &App) {
    let Mode::ColumnSettings { subject, idx, naming, describing, env_naming, .. } = &app.mode
    else {
        return;
    };
    let ctx = app.frame_ctx();
    let items = keymap::column_items(&ctx);
    let title = match subject {
        ColumnSubject::Existing(name) if app.column_agents => {
            format!("AGENT BEHAVIOUR ∙ {}", name.to_uppercase())
        }
        ColumnSubject::Existing(name) => format!("COLUMN ∙ {}", name.to_uppercase()),
        ColumnSubject::New { .. } => "NEW COLUMN".to_string(),
    };
    // A live proposal on this column says so (T-1573 S5): on the title,
    // and on each row whose setting it would change.
    let proposed: Vec<String> = match subject {
        ColumnSubject::Existing(name) => {
            app.proposed_targets().columns.remove(name).unwrap_or_default()
        }
        ColumnSubject::New { .. } => Vec::new(),
    };
    // The AGENT BEHAVIOUR page's own keys there; every other one here.
    let on_page =
        |k: &String| crate::app::proposals::AGENT_KEYS.contains(&k.as_str()) == app.column_agents;
    let title =
        if proposed.iter().any(on_page) { format!("{title} ∙ change proposed") } else { title };
    let marked: Vec<bool> = items
        .iter()
        .map(|m| {
            crate::app::proposals::verb_keys(m.verb).iter().any(|k| proposed.iter().any(|p| p == k))
        })
        .collect();
    if ctx.col_new || naming.is_some() {
        draw_dense(f, app, &ctx, *idx, &title, &items, naming.as_ref().map(|b| ("Name: ", b)));
        return;
    }
    // A field takes the value's place, so the name column already says
    // which; the environment's lead is the half of the value it completes.
    let field = describing
        .as_ref()
        .map(|b| ("", b))
        .or_else(|| env_naming.as_ref().map(|b| ("deployed to ", b)));
    draw_table(f, app, *idx, &title, &items, field, &marked);
}

/// The column dialog's width: its widest row, the Offer choice, whole.
const TABLE_W: u16 = 82;

/// A line of the column dialog: a gap, a section's heading, or a row.
enum Slot {
    Gap,
    Heading(&'static str),
    Row(usize),
}

/// The column dialog as a Settings page draws one (T-806): a name column,
/// every value lined up beside it (`settings::row_line`), the rows under
/// their sections' headings (`keymap::column_group`), the selected row's
/// detail on the last inner line, and a window over the rows that keeps
/// the cursor's in view where the screen is short. A row that is a text
/// field right now takes it in its value's place.
fn draw_table(
    f: &mut Frame,
    app: &App,
    idx: usize,
    name: &str,
    items: &[&'static MenuItem],
    field: Option<(&str, &crate::text::EditBuffer)>,
    marked: &[bool],
) {
    let ctx = &*app.frame_ctx();
    let theme = &app.theme;
    if items.is_empty() {
        return;
    }
    let idx = idx.min(items.len() - 1);
    let mut slots: Vec<Slot> = Vec::new();
    let mut group: Option<&'static str> = None;
    for (i, item) in items.iter().enumerate() {
        let g = keymap::column_group(item.verb);
        if i > 0 && g != group {
            slots.push(Slot::Gap);
        }
        if g != group {
            if let Some(h) = g.filter(|h| !h.is_empty()) {
                slots.push(Slot::Heading(h));
            }
        }
        group = g;
        slots.push(Slot::Row(i));
    }
    // The rows, a gap, the detail: the gap is the first thing a short
    // screen gives up.
    let area = dialog::centred(f.area(), slots.len() as u16 + 2, TABLE_W);
    let frame_w = area.width.saturating_sub(2) as usize;
    let inner = dialog::frame(
        f,
        app,
        area,
        None,
        &theme.rest,
        dialog::Edges {
            title: dialog::title(&theme.rest, name),
            tail: dialog::keys(app, app.scope(), &theme.rest, frame_w.saturating_sub(4)),
        },
    );
    // One cell in from the frame: the headings sit there, the rows a cell
    // further, as the Settings page reads.
    let body = Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner };
    let width = usize::from(body.width);
    let room = usize::from(body.height.saturating_sub(1));
    if room == 0 {
        return;
    }
    let at = slots.iter().position(|s| matches!(s, Slot::Row(i) if *i == idx)).unwrap_or(0);
    let first =
        if slots.len() > room { at.saturating_sub(room / 2).min(slots.len() - room) } else { 0 };
    let name_w = items.iter().map(|m| (m.label)(ctx).width()).max().unwrap_or(0);
    // Options line up within a section, as a table's columns do; across
    // sections they would push the widest choices past the frame.
    // Each section's columns once (T-838: measured per item, the frame
    // valued every row of the section per row of it).
    let mut by_group: std::collections::BTreeMap<_, Vec<usize>> = Default::default();
    for m in items {
        by_group.entry(keymap::column_group(m.verb)).or_insert_with(|| {
            let g = keymap::column_group(m.verb);
            super::settings::option_columns(
                items
                    .iter()
                    .filter(|o| keymap::column_group(o.verb) == g)
                    .filter_map(|o| keymap::value(o.verb, ctx)),
            )
        });
    }
    let cols: Vec<&Vec<usize>> =
        items.iter().map(|m| &by_group[&keymap::column_group(m.verb)]).collect();
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut cursor_at: Option<(u16, u16)> = None;
    for (n, slot) in slots.iter().enumerate().skip(first).take(room) {
        let y = body.y + (n - first) as u16;
        lines.push(match slot {
            Slot::Gap => Line::default(),
            Slot::Heading(h) => Line::from(Span::styled(h.to_string(), theme.dim3())),
            Slot::Row(i) => {
                app.hits
                    .borrow_mut()
                    .record(Rect { y, height: 1, ..body }, crate::mouse::Target::Row(*i));
                let selected = *i == idx;
                match field {
                    Some((lead, buf)) if selected => {
                        let label = truncate(&(items[*i].label)(ctx), name_w);
                        let x = 1 + name_w + 3 + lead.width();
                        let (shown, cx) = crate::text::edit_window(
                            buf.as_str(),
                            buf.width_before_cursor(),
                            width.saturating_sub(x + 1),
                        );
                        cursor_at = Some((body.x + x as u16 + cx, y));
                        let used = x + shown.width();
                        Line::from(vec![
                            Span::raw(" "),
                            Span::styled(
                                label.clone(),
                                Style::default().fg(theme.sel.base).add_modifier(Modifier::BOLD),
                            ),
                            Span::raw(" ".repeat(name_w.saturating_sub(label.width()) + 3)),
                            Span::styled(lead.to_string(), Style::default().fg(theme.sel.dim2)),
                            Span::styled(shown, Style::default().fg(theme.sel.base)),
                            Span::raw(" ".repeat(width.saturating_sub(used))),
                        ])
                        .style(theme.selected_row())
                    }
                    _ => super::settings::row_line_marked(
                        app,
                        ctx,
                        items[*i],
                        name_w,
                        cols[*i],
                        width,
                        selected,
                        marked.get(*i).copied().unwrap_or(false),
                    ),
                }
            }
        });
    }
    f.render_widget(Paragraph::new(lines), Rect { height: room as u16, ..body });
    // The selected row's detail, marquee-revealed when it overflows.
    let detail = keymap::item_detail(items[idx], ctx);
    let shown = dialog::reveal(app, &detail, width.saturating_sub(1));
    let foot = Rect { y: body.bottom().saturating_sub(1), height: 1, ..body };
    f.render_widget(Paragraph::new(Span::styled(format!(" {shown}"), theme.dim2())), foot);
    if let Some((x, y)) = cursor_at {
        let at = (x.min(body.x + body.width.saturating_sub(1)), y);
        f.set_cursor_position(at);
        super::field_spot(app, body, at);
    }
}

/// The agent-prompt list (T-353): the four sentences mesimon types into an
/// agent's box, one row each. Dense like the column dialog and for the same
/// reason — a row here becomes a text field in place, and `draw_list` has no
/// room for the cursor. The lead keeps the row's name in front of the field,
/// so the sentence being rewritten never loses its label.
pub(super) fn draw_prompts(f: &mut Frame, app: &App) {
    let Mode::Prompts { idx, editing } = &app.mode else { return };
    let ctx = app.frame_ctx();
    let items = keymap::prompt_items(&ctx);
    let lead = items
        .get(*idx)
        .and_then(|m| keymap::prompt_of(m.verb))
        .map(|w| format!("{}: ", w.label()))
        .unwrap_or_default();
    let field = editing.as_ref().map(|b| (lead.as_str(), b));
    draw_dense(f, app, &ctx, *idx, "AGENT PROMPTS", &items, field);
}

/// The team list (T-334), one level under Settings: the relay and the
/// display name are fields in place like the prompt list's rows, and the
/// lead keeps the row's name in front of the field.
/// The sharing dialog (T-334; one dialog since T-335): the identity, this
/// board and the boards this device belongs to, each under a heading the
/// cursor skips. The rows come from `App::sharing_rows`; a row that is a
/// field (the relay, the name, a code) is edited in place; the frame's
/// title carries the sync word and the drafts waiting to go, or Remote
/// Control's state.
pub(super) fn draw_sharing(f: &mut Frame, app: &App) {
    let Mode::Sharing { idx, editing, armed } = &app.mode else { return };
    let rows = app.sharing_rows();
    let words: Vec<(String, String)> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let (label, detail, _) = app.sharing_words(r, *armed && i == *idx);
            (label, detail)
        })
        .collect();
    let headings: Vec<bool> =
        rows.iter().map(|r| matches!(r, SharingRow::Heading(_) | SharingRow::Note(_))).collect();
    let title = if app.key_dialog {
        "LICENSE KEY".to_string()
    } else if app.assistant_dialog {
        "CONNECT AN ASSISTANT".to_string()
    } else if app.mesophon_dialog {
        let signed = app.team.device.as_ref().is_some_and(|d| d.registered);
        let state = if !signed {
            "NOT SIGNED IN"
        } else if !app.control.enabled {
            "OFF"
        } else if app.control.pairing_hold.is_some() {
            "WAITING"
        } else if app.control.connected {
            "CONNECTED"
        } else {
            "DISCONNECTED"
        };
        format!("REMOTE CONTROL ∙ {state}")
    } else {
        match &app.team.board {
            Some(b) => {
                let mut t = format!("SHARING ∙ {}", b.sync.state.to_uppercase());
                if b.sync.drafts > 0 {
                    t.push_str(&format!(" ∙ {} DRAFTS", b.sync.drafts));
                }
                t
            }
            None => "SHARING".to_string(),
        }
    };
    let lead = match rows.get(*idx) {
        Some(SharingRow::Relay) => "Relay: ",
        Some(SharingRow::Name) => "Display name: ",
        Some(SharingRow::LicenseKey) => "License key: ",
        Some(SharingRow::Join) => "Code: ",
        Some(SharingRow::ClaimLink) => "Link code: ",
        _ => "",
    };
    // The field says whose words it takes: two may wait at once (T-2047).
    let whose = match rows.get(*idx) {
        Some(SharingRow::Assistant(grant)) => {
            Some(match app.control.assistants.iter().find(|a| a.grant == *grant) {
                Some(a) if a.name.width() <= 24 => format!("{}'s three words: ", a.name),
                _ => "Three words: ".to_string(),
            })
        }
        _ => None,
    };
    let lead = whose.as_deref().unwrap_or(lead);
    let field = editing.as_ref().map(|b| (lead, b));
    // The empty license key field shows what goes there (T-647).
    let placeholder =
        if matches!(rows.get(*idx), Some(SharingRow::LicenseKey)) { KEY_PLACEHOLDER } else { "" };
    // The pairing code as a QR a phone's camera opens (T-497), while a code
    // is live and the theme draws pictures. The code row still says it all.
    let qr = app
        .control
        .code
        .as_deref()
        .filter(|_| app.mesophon_dialog && !app.assistant_dialog && !app.control.origin.is_empty())
        .and_then(|code| Qr::encode(&mesimon_core::mesophon::pair_link(&app.control.origin, code)))
        .zip(app.theme.qr_inks());
    let paint = |f: &mut Frame, at: Rect| {
        let Some((qr, (dark, light))) = &qr else { return };
        let (w, h) = qr.cells();
        qr.paint(f.buffer_mut(), (at.x, at.y), *dark, *light);
        *app.qr.borrow_mut() = Some(Rect { width: w, height: h, ..at });
        let caption = Line::from(Span::styled(QR_CAPTION, app.theme.dim3()));
        let below = Rect { y: at.y + h, height: 1, ..at };
        f.render_widget(Paragraph::new(caption).alignment(Alignment::Center), below);
    };
    let picture = qr.as_ref().map(|(qr, _)| {
        let (w, h) = qr.cells();
        Picture { w, h: h + 1, paint: &paint }
    });
    draw_rows_with(
        f,
        app,
        *idx,
        &title,
        &words,
        &headings,
        field,
        placeholder,
        picture,
        dialog::MAX_W,
        &[],
    );
}

/// Under the pairing QR: what to do with it.
const QR_CAPTION: &str = "scan with your phone's camera";

/// In the empty license key field: what to put there. Not a mask, because
/// the merchant's keys and a relay's own are not one shape.
const KEY_PLACEHOLDER: &str = "paste the key from your purchase";

/// The agent tiers list (T-443): a row per tier in the dialog's scope and
/// one that makes a new one, dense like the sharing list because the last
/// row becomes a name field in place. The title says the scope, the
/// Settings list's rule.
///
/// A tier's description (T-584) sits dimmed under its name, as a quiet row
/// the cursor steps over, where the screen has room for every one of them;
/// otherwise the list stays one row a tier.
pub(super) fn draw_tiers(f: &mut Frame, app: &App) {
    let Mode::Tiers { idx, naming } = &app.mode else { return };
    let rows = app.tier_rows();
    let words: Vec<(String, String)> = rows.iter().map(|r| app.tier_row_words(r)).collect();
    let field = naming.as_ref().map(|b| ("Name: ", b));
    let title = scoped(app, "TIERS");
    let targets = app.proposed_targets();
    let marked: Vec<bool> = rows.iter().map(|r| app.tier_proposed(r, &targets)).collect();
    let described: Vec<Option<String>> = rows
        .iter()
        .map(|r| match r {
            TierRow::Tier(t, _) if !t.description.is_empty() => {
                Some(mesimon_core::text::scrub_cells(&t.description, false))
            }
            _ => None,
        })
        .collect();
    let lines = words.len() + described.iter().flatten().count();
    // The frame, the blank and the detail line, and `dialog::centred`'s
    // margins: what a dialog of `lines` rows needs to show them all.
    if lines == words.len() || lines + 6 > f.area().height as usize {
        draw_rows_with(f, app, *idx, &title, &words, &[], field, "", None, dialog::MAX_W, &marked);
        return;
    }
    let (mut items, mut quiet, mut tags, mut at) = (Vec::new(), Vec::new(), Vec::new(), 0);
    for (i, (row, description)) in words.into_iter().zip(described).enumerate() {
        if i == *idx {
            at = items.len();
        }
        items.push(row);
        quiet.push(false);
        tags.push(marked[i]);
        if let Some(d) = description {
            items.push((format!("    {d}"), String::new()));
            quiet.push(true);
            tags.push(false);
        }
    }
    draw_rows_with(f, app, at, &title, &items, &quiet, field, "", None, dialog::MAX_W, &tags);
}

/// One tier's page (T-443): the column dialog's shape — a row a setting,
/// the Name and Model rows fields in place.
pub(super) fn draw_tier_edit(f: &mut Frame, app: &App) {
    let Mode::TierEdit { idx, field, armed, .. } = &app.mode else { return };
    let fields = app.tier_fields();
    let words: Vec<(String, String)> = fields
        .iter()
        .enumerate()
        .map(|(i, f)| app.tier_field_words(*f, *armed && i == *idx))
        .collect();
    let name = app.edited_tier().map(|(t, _)| t.name.to_uppercase()).unwrap_or_default();
    let proposed =
        app.edited_tier().is_some_and(|(t, _)| app.proposed_targets().tiers.contains(&t.id));
    let name = if proposed { format!("{name} ∙ change proposed") } else { name };
    let lead = match fields.get(*idx) {
        Some(TierField::Name) => "Name: ",
        Some(TierField::Model) => "Model: ",
        Some(TierField::Description) => "Description: ",
        _ => "",
    };
    let field = field.as_ref().map(|b| (lead, b));
    draw_rows(f, app, *idx, &scoped(app, &format!("TIER ∙ {name}")), &words, &[], field);
}

/// The board's helpers (T-2039): a row each, its name and its prompt's first
/// words, and one that makes a new one, which becomes its name's field.
pub(super) fn draw_helpers(f: &mut Frame, app: &App) {
    let Mode::Helpers { idx, naming } = &app.mode else { return };
    let targets = app.proposed_targets();
    let marked: Vec<bool> =
        app.board.helpers.iter().map(|h| targets.helpers.contains(&h.id)).collect();
    let rows = app.helper_rows();
    let field = naming.as_ref().map(|b| ("Name: ", b));
    draw_rows_with(f, app, *idx, "HELPERS", &rows, &[], field, "", None, dialog::MAX_W, &marked);
}

/// One helper's page (T-2039), a tier page's shape.
pub(super) fn draw_helper_edit(f: &mut Frame, app: &App) {
    let Mode::HelperEdit { idx, field, .. } = &app.mode else { return };
    let Some(h) = app.edited_helper() else { return };
    let proposed = app.proposed_targets().helpers.contains(&h.id);
    let name = mesimon_core::text::scrub_cells(&h.name, false).to_uppercase();
    let name = format!("HELPER ∙ {name}{}", if proposed { " ∙ change proposed" } else { "" });
    let field = field.as_ref().map(|b| ("Name: ", b));
    draw_rows(f, app, *idx, &name, &app.helper_page_rows(), &[], field);
}

/// The boards list (T-733), one level under Settings › Crown: the boards
/// this one reaches, the boards open on this machine that it could, and a
/// folder row, which becomes a path field in place. Dense like the tiers
/// list, whose shape it is.
pub(super) fn draw_boards(f: &mut Frame, app: &App) {
    let Mode::Boards { idx, typing, armed } = &app.mode else { return };
    let rows = app.board_rows();
    let words: Vec<(String, String)> =
        rows.iter().enumerate().map(|(i, r)| app.board_row_words(r, *armed && i == *idx)).collect();
    let field = typing.as_ref().map(|b| ("Folder: ", b));
    draw_rows(f, app, *idx, "REACHES BOARDS", &words, &[], field);
}

/// How wide the import list may be drawn (T-1532), the screen allowing.
const IMPORT_W: u16 = 84;

/// The import list (T-1532), one level under Settings › Behaviour: the
/// open boards, then the chosen one's switches, a gap, and Import. Each
/// row's words are its own line; the line under them is the page's.
pub(super) fn draw_import(f: &mut Frame, app: &App) {
    let Mode::Import { idx, .. } = &app.mode else { return };
    let (title, rows, gaps) = app.import_view();
    // Wider than a row dialog: each row carries its own facts on its line.
    draw_rows_with(f, app, *idx, &title, &rows, &gaps, None, "", None, IMPORT_W, &[]);
}

fn draw_dense(
    f: &mut Frame,
    app: &App,
    ctx: &mesimon_core::keymap::Ctx,
    idx: usize,
    name: &str,
    items: &[&'static MenuItem],
    field: Option<(&str, &crate::text::EditBuffer)>,
) {
    let words: Vec<(String, String)> =
        items.iter().map(|m| ((m.label)(ctx), (m.detail)(ctx))).collect();
    draw_rows(f, app, idx, name, &words, &[], field);
}

/// One line a row, the selected row's detail on the last inner line, and
/// an optional text field in place of the selected row's label. A row
/// `headings` marks is a section's name: drawn quiet, never selected.
fn draw_rows(
    f: &mut Frame,
    app: &App,
    idx: usize,
    name: &str,
    items: &[(String, String)],
    headings: &[bool],
    field: Option<(&str, &crate::text::EditBuffer)>,
) {
    draw_rows_with(f, app, idx, name, items, headings, field, "", None, dialog::MAX_W, &[]);
}

/// A picture a row dialog draws with its rows (the pairing QR, T-497): `w`
/// by `h` cells, painted by `paint` into the rect it is given.
struct Picture<'a> {
    w: u16,
    h: u16,
    paint: &'a dyn Fn(&mut Frame, Rect),
}

/// Where a picture goes: beside the rows where the screen is wide enough,
/// else under them where it is tall enough.
#[derive(Clone, Copy)]
enum Place {
    Beside,
    Below,
}

/// Cells between the rows and a picture beside them.
const PICTURE_GAP: u16 = 2;

/// Where `picture` fits beside or under `rows` inner rows on `screen`, if
/// anywhere: the room is what `dialog::centred` can give, the screen less
/// its margins and the frame.
fn place(screen: Rect, rows: u16, picture: &Picture) -> Option<Place> {
    let (room_w, room_h) = (screen.width.saturating_sub(6), screen.height.saturating_sub(4));
    if dialog::MAX_W + PICTURE_GAP + picture.w <= room_w && rows.max(picture.h) <= room_h {
        Some(Place::Beside)
    } else if picture.w <= dialog::MAX_W.min(room_w) && rows + 1 + picture.h <= room_h {
        Some(Place::Below)
    } else {
        None
    }
}

/// `draw_rows`, with a picture beside or under the rows when one fits. One
/// that does not is left out: the rows still say everything it does. An
/// empty field shows `placeholder` dimmed after the cursor.
///
/// A detail with a line break is two lines (T-2066: what an assistant may
/// do, whole at rest), and the dialog keeps the second row for as long as
/// any row has such a detail, so it never changes height under the cursor.
#[allow(clippy::too_many_arguments)]
fn draw_rows_with(
    f: &mut Frame,
    app: &App,
    idx: usize,
    name: &str,
    items: &[(String, String)],
    headings: &[bool],
    field: Option<(&str, &crate::text::EditBuffer)>,
    placeholder: &str,
    picture: Option<Picture>,
    max_w: u16,
    tags: &[bool],
) {
    let theme = &app.theme;
    if items.is_empty() {
        return;
    }
    let idx = idx.min(items.len() - 1);
    let second = items.iter().any(|(_, detail)| detail.contains('\n'));
    let rows_h = items.len() as u16 + 2 + second as u16;
    let placed = picture.and_then(|p| Some((place(f.area(), rows_h, &p)?, p)));
    let (inner_h, inner_max) = match &placed {
        Some((Place::Beside, p)) => (rows_h.max(p.h), max_w + PICTURE_GAP + p.w),
        Some((Place::Below, p)) => (rows_h + 1 + p.h, max_w),
        None => (rows_h, max_w),
    };
    let area = dialog::centred(f.area(), inner_h, inner_max);
    let frame_w = area.width.saturating_sub(2) as usize;
    let inner = dialog::frame(
        f,
        app,
        area,
        None,
        &theme.rest,
        dialog::Edges {
            title: dialog::title(&theme.rest, name),
            // The scope as it stands: a naming dialog's edge reads the text
            // field's `enter save ∙ esc cancel`.
            tail: dialog::keys(app, app.scope(), &theme.rest, frame_w.saturating_sub(4)),
        },
    );
    let rows_area = match &placed {
        Some((Place::Beside, p)) => {
            Rect { width: inner.width.saturating_sub(PICTURE_GAP + p.w), ..inner }
        }
        Some((Place::Below, _)) => Rect { height: rows_h.min(inner.height), ..inner },
        None => inner,
    };
    let inner_w = rows_area.width as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut cursor_at: Option<(u16, u16)> = None;
    // More rows than the screen has room for: a window that holds the
    // selected one, over the blank and the detail line (T-2039).
    let window = (rows_area.height as usize).saturating_sub(2 + second as usize).max(1);
    let first = (idx + 1).saturating_sub(window);
    for (i, item) in items.iter().enumerate().skip(first).take(window) {
        let y = (i - first) as u16;
        let selected = i == idx;
        let heading = headings.get(i).copied().unwrap_or(false);
        let style = if selected {
            theme.selected_row().fg(theme.sel.base).add_modifier(Modifier::BOLD)
        } else if heading {
            theme.dim3()
        } else {
            theme.base()
        };
        let row_style = if selected { theme.selected_row() } else { Style::default() };
        let mut hint = String::new();
        let text = match field {
            Some((lead, buf)) if selected => {
                if buf.as_str().is_empty() {
                    hint = truncate(placeholder, inner_w.saturating_sub(4 + lead.width()));
                }
                let budget = inner_w.saturating_sub(3 + lead.width() + 1);
                let (shown, cx) =
                    crate::text::edit_window(buf.as_str(), buf.width_before_cursor(), budget);
                cursor_at = Some((inner.x + 3 + lead.width() as u16 + cx, inner.y + y));
                format!("{lead}{shown}")
            }
            _ => truncate(&item.0, inner_w.saturating_sub(4)),
        };
        // A live proposal's mark at the row's right (T-1573 S5), where
        // the row's words leave it room.
        let tag = if tags.get(i).copied().unwrap_or(false) && field.is_none_or(|_| !selected) {
            let room = inner_w.saturating_sub(4 + text.width() + 2);
            let word = crate::app::proposals::proposed_word(room);
            (word.width() <= room).then_some(word)
        } else {
            None
        };
        // A heading sits one cell in, its rows three: the indent is the
        // section, the way the settings groups read.
        // Each row is the mouse's to pick (T-716); a heading is a label.
        if !heading && y < rows_area.height {
            app.hits.borrow_mut().record(
                Rect { y: rows_area.y + y, height: 1, ..rows_area },
                crate::mouse::Target::Row(i),
            );
        }
        let lead = if heading { " " } else { "   " };
        let tag_w = tag.map_or(0, |t| t.width() + 1);
        let pad = inner_w.saturating_sub(lead.len() + text.width() + hint.width() + tag_w);
        let mut spans = vec![
            Span::raw(lead),
            Span::styled(text, style),
            Span::styled(hint, theme.dim3()),
            Span::raw(" ".repeat(pad)),
        ];
        if let Some(t) = tag {
            spans.push(Span::styled(t, theme.dim2()));
            spans.push(Span::raw(" "));
        }
        lines.push(Line::from(spans).style(row_style));
    }
    lines.push(Line::default());
    // The selected row's detail, marquee-revealed when it overflows — the
    // same clock `dialog::list` runs.
    for part in items[idx].1.split('\n') {
        let body = dialog::reveal(app, part, inner_w.saturating_sub(6));
        lines.push(Line::from(Span::styled(format!("     {body}"), theme.dim3())));
    }
    f.render_widget(Paragraph::new(lines), rows_area);
    if let Some((x, y)) = cursor_at {
        let at = (x.min(rows_area.x + rows_area.width.saturating_sub(1)), y);
        f.set_cursor_position(at);
        super::field_spot(app, rows_area, at);
    }
    if let Some((place, p)) = placed {
        let at = match place {
            Place::Beside => Rect {
                x: inner.x + inner.width.saturating_sub(p.w),
                y: inner.y + inner.height.saturating_sub(p.h) / 2,
                width: p.w,
                height: p.h,
            },
            Place::Below => Rect {
                x: inner.x + inner.width.saturating_sub(p.w) / 2,
                y: inner.y + rows_h + 1,
                width: p.w,
                height: p.h,
            },
        };
        (p.paint)(f, at.intersection(inner));
    }
}

/// The menu-shaped list — a `MenuItem` a row, its key at the right edge
/// (the menu is a discovery surface, not a second way to hide the keymap)
/// and its detail under it. A suggested row wears the mark the header's
/// chips wear: same glyph, same words, same order, and they sort first, so
/// the offer the header names is the row already under the cursor.
fn draw_list(
    f: &mut Frame,
    app: &App,
    idx: usize,
    name: &str,
    scope: Scope,
    items: &[&'static MenuItem],
) {
    let ctx = app.frame_ctx();
    let mark = crate::glyphs::suggest_mark(app.theme.glyph_tier());
    // The suggestions sort first (`menu_items`) and stand as a group of
    // their own under a heading, a blank line between them and the rest
    // (T-717). Headings are lines of the drawing, not rows of the list:
    // the cursor's `idx` moves past every one drawn above it.
    let offered = items.iter().take_while(|m| keymap::is_suggested(m.verb, &ctx)).count();
    let heading = |head: &str| ListRow {
        lead: String::new(),
        lead_ink: None,
        head: head.to_string(),
        right: String::new(),
        detail: None,
        heading: true,
    };
    let mut rows: Vec<ListRow> = Vec::new();
    let mut at = idx;
    if offered > 0 {
        rows.push(heading("SUGGESTED"));
        at += 1 + usize::from(idx >= offered && offered < items.len());
    }
    for (i, item) in items.iter().enumerate() {
        if offered > 0 && i == offered {
            rows.push(heading(""));
        }
        rows.push(ListRow {
            lead: if keymap::is_suggested(item.verb, &ctx) {
                format!(" {mark} ")
            } else {
                "   ".to_string()
            },
            lead_ink: None,
            head: (item.label)(&ctx),
            right: item.key.to_string(),
            detail: Some(keymap::item_detail(item, &ctx)),
            heading: false,
        });
    }
    dialog::list(f, app, name, false, scope, at, &rows);
}
