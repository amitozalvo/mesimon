//! The crown's lightning (T-544): a bolt from the crowned card to the card
//! the crown just touched, and the clock the touched card's landing reads.
//!
//! A touch off the snapshot (`CrownTouch`) becomes a `Strike` the moment
//! this board first sees it, so every phase counts from what the person saw
//! and not from the daemon's stamp. The leader runs from the crown's `♛` to
//! the touched card in `LEADER_MS`, a stepped leader that jumps rather than
//! slides; the bolt lands, the return stroke burns the whole channel white,
//! flickers once, and the channel cools into the ground by `BOLT_MS`. The
//! card's title lands on the same clock (`Theme::crown_land`): the word for
//! what was done appears as the bolt arrives, not before it.
//!
//! The bolt is drawn in braille, two dots by four to a cell, one dot wide
//! in every phase, and never over a letter: its dots go in the board's
//! blank cells, not in the gap between two words, and a cell it passes
//! behind — a letter, a word's gap — takes a faint glow of the crown's tint
//! behind what is written there, so it reads unbroken, passing behind the
//! cards it crosses, and every title stays legible. A blank cell takes the
//! dot alone, no ground: glowing those too made a one-dot line read as a
//! one-cell ribbon (T-556). Drawn over the letters, or between them, a
//! title read as corrupted rather than struck. It arcs over the board rather than running straight,
//! so a crown and a card on one row are joined over the row, and it lands
//! from above on the struck title's first letter, where the landing's light
//! starts. Neither the struck title's row nor the one the bolt leaves from
//! is drawn on — a bolt threading the crown's own words read as noise — and
//! the crown's mark flares as it fires. Nothing is drawn in mono, where the
//! glyph tier has no braille, or when the person turned it off
//! (`Prefs::crown_lightning`).
//!
//! A move leaves a trail: for the bolt's life the card is still drawn, as a
//! ghost in the move trail's own look, in the place it left, and the bolt
//! runs through it — crown, where the card was, where it is — so the column
//! it came from is on the screen and not only the one it went to.
//!
//! It is status, never a demand: the crown's tint and the bright ink of the
//! cursor's ramp, never `attn`.

use std::collections::HashMap;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use crate::app::App;
use crate::creature::CHARGE_MS;
use crate::text::truncate;
use crate::theme::{LandKind, Theme, CROWN_FLASH_MS, CROWN_LIT_MS, LAND_FADE_MS, LAND_SWEEP_MS};

/// The leader's run from the crown to the card. The touch lands at its end.
pub(crate) const LEADER_MS: u64 = 240;
/// The leader advances in this many jumps.
const LEADER_STEPS: f32 = 6.0;
/// The return stroke: the whole channel at its hottest.
const STROKE_MS: u64 = 90;
/// Then one flicker: dark for this long, and hot again for as long.
const FLICKER_MS: u64 = 60;
/// The channel has cooled into the ground by now, counted from the strike.
pub(crate) const BOLT_MS: u64 = 800;
/// A burnt card leaves its column this long after its title is gone.
const BURN_TAIL_MS: u64 = 120;
/// How far the arc bows from the straight line, against its length.
const BEND: f32 = 0.22;
/// How far each fractal step may push its midpoint, against its length.
/// 0.28 let the path wander a cell or two off its line (T-556).
const ROUGH: f32 = 0.18;

/// One crown touch as this board animates it.
#[derive(Debug, Clone)]
pub(crate) struct Strike {
    pub target: ulid::Ulid,
    /// Whose card the bolt leaves from: the touch's own `from`, which is
    /// the crown — or the worker, for the `woke` a worker's news gives it.
    pub from: Option<ulid::Ulid>,
    pub action: String,
    /// The daemon's stamp: with `target`, the touch's identity.
    pub at_ms: u64,
    /// When this board first saw it, in Unix ms: every phase counts here.
    pub seen: u64,
    /// Where a moved card was on this board before the move — its column
    /// and its order there — for the trail it leaves. `None` for any other
    /// touch, and for a move this board never saw the card's old place of.
    pub was: Option<(String, String)>,
}

impl Strike {
    pub(crate) fn new(
        touch: &mesimon_core::command::CrownTouch,
        seen: u64,
        was: Option<(String, String)>,
    ) -> Self {
        Strike {
            target: touch.ticket,
            from: touch.from,
            action: touch.action.clone(),
            at_ms: touch.at_ms,
            seen,
            was,
        }
    }

    pub(crate) fn kind(&self) -> LandKind {
        LandKind::of(&self.action)
    }

    fn target_column<'a>(&self, app: &'a App) -> Option<&'a str> {
        app.board
            .ticket(self.target)
            .or_else(|| app.burnt.iter().find(|c| c.id == self.target))
            .map(|c| c.column.as_str())
    }

    /// Ms since the bolt landed at `now`; negative while it is on its way.
    pub(crate) fn landed(&self, now: u64) -> i64 {
        now as i64 - (self.seen + LEADER_MS) as i64
    }

    /// The landing's front: the crowning's own sweep where the bolt lands
    /// on the crown (`woke`), the landing's elsewhere.
    fn sweep_ms(&self) -> u64 {
        if self.action == "woke" {
            CROWN_FLASH_MS
        } else {
            LAND_SWEEP_MS
        }
    }

    /// Is any of it moving at `now` — the bolt, the landing's front, or
    /// the lit title easing back? The frame loop runs fast while it is.
    pub(crate) fn moving(&self, now: u64) -> bool {
        let landed = self.landed(now);
        now.saturating_sub(self.seen) < BOLT_MS
            || (0..self.sweep_ms() as i64).contains(&landed)
            || ((CROWN_LIT_MS - LAND_FADE_MS) as i64..CROWN_LIT_MS as i64).contains(&landed)
    }

    /// Nothing of it is drawn any more.
    pub(crate) fn over(&self, now: u64) -> bool {
        self.landed(now) >= CROWN_LIT_MS as i64
    }

    /// A moved card's ghost still standing where it was at `now`: for as
    /// long as the bolt that runs through it.
    pub(crate) fn trailing(&self, now: u64) -> bool {
        self.was.is_some() && now.saturating_sub(self.seen) < BOLT_MS
    }

    /// An archived card still burning in its column at `now`.
    pub(crate) fn burning(&self, now: u64) -> bool {
        self.kind() == LandKind::Burn && self.landed(now) < (LAND_SWEEP_MS + BURN_TAIL_MS) as i64
    }

    /// The bolt's shape: one per touch, the same on every frame.
    fn seed(&self) -> u64 {
        let id = u128::from(self.target);
        (id as u64) ^ ((id >> 64) as u64) ^ self.at_ms.wrapping_mul(0x9E37_79B9_7F4A_7C15)
    }
}

/// A bolt between the crown's card and a linked board's name in the header
/// (T-733): upward for words that left this board, downward for words that
/// came. The same leader, stroke and cooling as a card's.
#[derive(Debug, Clone)]
pub(crate) struct LinkStrike {
    pub board: String,
    pub up: bool,
    /// This board's crown at the time: the card the bolt leaves from or
    /// lands on.
    pub crown: Option<ulid::Ulid>,
    /// The daemon's stamp: with `board`, the touch's identity.
    pub at_ms: u64,
    /// When this board first saw it: every phase counts here.
    pub seen: u64,
}

impl LinkStrike {
    pub(crate) fn moving(&self, now: u64) -> bool {
        now.saturating_sub(self.seen) < BOLT_MS
    }

    fn seed(&self) -> u64 {
        self.board.bytes().fold(0xA5A5_u64, |h, b| h.rotate_left(5) ^ u64::from(b))
            ^ self.at_ms.wrapping_mul(0x9E37_79B9_7F4A_7C15)
    }
}

/// Where the last draw put each card and column, for the bolt to join:
/// a fact of the frame, like `App::cursor_card`. `ui::draw` clears it.
#[derive(Debug, Default)]
pub(crate) struct Spots {
    pub cards: Vec<CardSpot>,
    /// The ghosts moved cards left where they were, for the bolt to run
    /// through: the same ticket also has its card where it went.
    pub trails: Vec<CardSpot>,
    /// First visible name letter on each one-cell column (the count if no
    /// letter fits). The blank row below the name separates it from a verb.
    pub spines: Vec<SpineSpot>,
    /// Each drawn column's index and cells across (`x`, width), for the
    /// header's `h`/`l` to step down onto the one under a chip (T-681).
    pub columns: Vec<(usize, u16, u16)>,
    /// Each drawn chip on the board's top row and its cells across.
    pub chips: Vec<(mesimon_core::keymap::HeaderChip, u16, u16)>,
    /// Each linked board's name on the header row (T-733): the name, and
    /// the cell its first letter is in, for a bolt to leave from or land on.
    pub links: Vec<(String, u16, u16)>,
    /// The card a board dialog is about, whole on screen (T-817): what
    /// the dialog hangs from.
    pub about: Option<Rect>,
    /// Each drawn column's header row, whole (T-1240): where it flies from
    /// and lands when the board turns into its table and back, and where
    /// `head` finds a bolt's cell.
    pub head_rows: Vec<(String, Rect)>,
    /// Each open column's own rectangle, by its index (T-1465): a stacked
    /// pair's two are one above the other, which is how `h`/`l` find the
    /// member level with the cursor.
    pub members: Vec<(usize, Rect)>,
}

#[derive(Debug)]
pub(crate) struct SpineSpot {
    pub column: String,
    pub contact: (u16, u16),
    pub verb_y: u16,
    /// The row past the spine's own run: a stacked pair's upper name stops
    /// above the lower one's (T-1465), so its word does too.
    pub bottom: u16,
}

/// One card's title row on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CardSpot {
    pub id: ulid::Ulid,
    pub x: u16,
    pub y: u16,
    pub width: u16,
    /// How many of its rows are on screen, from the title row down
    /// (T-817): what a move fades.
    pub rows: u16,
    /// The crown's mark on the holder's card, its column.
    pub mark: Option<u16>,
}

impl Spots {
    pub(crate) fn card(&self, id: ulid::Ulid) -> Option<&CardSpot> {
        self.cards.iter().find(|c| c.id == id)
    }

    pub(crate) fn trail(&self, id: ulid::Ulid) -> Option<&CardSpot> {
        self.trails.iter().find(|c| c.id == id)
    }

    /// Where a hidden source fires from: its folded name or, for a card
    /// scrolled out of an open column, the header just past the tag bar.
    pub(crate) fn head(&self, column: &str) -> Option<(u16, u16)> {
        if let Some(contact) = self.spine(column) {
            return Some(contact);
        }
        let (_, row) = self.head_rows.iter().find(|(n, _)| n == column)?;
        let past_bar = if row.width > 1 { crate::tags::BAR as u16 + 1 } else { 0 };
        Some((row.x + past_bar, row.y))
    }

    fn spine(&self, column: &str) -> Option<(u16, u16)> {
        self.spines.iter().find(|s| s.column == column).map(|s| s.contact)
    }
}

/// One braille dot of a bolt: where (two to a cell across, four down), how
/// far along the strike it is (0 at the crown, 1 at the card), and whether
/// it is on a fork rather than the channel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Dot {
    pub x: i32,
    pub y: i32,
    pub s: f32,
    pub fork: bool,
}

/// A tiny deterministic generator (SplitMix64): the bolt's shape is the
/// touch's, so it holds still from frame to frame.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in -1..1.
    fn signed(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
    }
}

type Pt = (f32, f32);

fn dist(a: Pt, b: Pt) -> f32 {
    (b.0 - a.0).hypot(b.1 - a.1)
}

/// Midpoint displacement from `a` to `b`: each half's middle pushed off
/// its line by up to `rough` of its length, `depth` times. Pushes the
/// points after `a`.
fn jag(out: &mut Vec<Pt>, a: Pt, b: Pt, rough: f32, depth: u32, rng: &mut Rng) {
    let len = dist(a, b);
    if depth == 0 || len < 3.0 {
        out.push(b);
        return;
    }
    let (nx, ny) = ((a.1 - b.1) / len, (b.0 - a.0) / len);
    let off = rng.signed() * len * rough;
    let m = ((a.0 + b.0) / 2.0 + nx * off, (a.1 + b.1) / 2.0 + ny * off);
    jag(out, a, m, rough, depth - 1, rng);
    jag(out, m, b, rough, depth - 1, rng);
}

/// The dots of a polyline, joined cell to cell (8-connected), in order.
fn trace(points: &[Pt]) -> Vec<(i32, i32)> {
    let mut out: Vec<(i32, i32)> = Vec::new();
    for w in points.windows(2) {
        let (mut x, mut y) = (w[0].0.round() as i32, w[0].1.round() as i32);
        let (x1, y1) = (w[1].0.round() as i32, w[1].1.round() as i32);
        let (dx, dy) = ((x1 - x).abs(), -(y1 - y).abs());
        let (sx, sy) = ((x1 - x).signum(), (y1 - y).signum());
        let mut err = dx + dy;
        loop {
            if out.last() != Some(&(x, y)) {
                out.push((x, y));
            }
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }
    out
}

/// A bolt through the cells `stops` — the crown, any card it passes on its
/// way, the card it lands on — as dots. Each leg bows away from its
/// straight line — upward, or leftward when the line is vertical — never
/// above dot row `top * 4`, and every step of it is pushed off its line by
/// the fractal; one to three forks branch off its middle.
pub(crate) fn bolt(seed: u64, stops: &[(u16, u16)], top: u16) -> Vec<Dot> {
    let mut rng = Rng(seed);
    let at = |(x, y): (u16, u16)| (f32::from(x) * 2.0 + 0.5, f32::from(y) * 4.0 + 1.5);
    let ceiling = f32::from(top) * 4.0;
    // The fractal may push a point past the top row; it rides along it.
    let under = |pts: &mut Vec<Pt>| pts.iter_mut().for_each(|p| p.1 = p.1.max(ceiling));
    let Some(&first) = stops.first() else { return Vec::new() };
    let mut points = vec![at(first)];
    let mut len = 0.0;
    for leg in stops.windows(2) {
        let (a, b) = (at(leg[0]), at(leg[1]));
        let span = dist(a, b).max(1.0);
        len += span;
        // The arc's control point: the middle, pushed along the normal that
        // points up (or left, for a vertical line), held under the top row.
        let (mut nx, mut ny) = ((b.1 - a.1) / span, (a.0 - b.0) / span);
        if ny > 0.0 || (ny == 0.0 && nx > 0.0) {
            (nx, ny) = (-nx, -ny);
        }
        let bend = span * BEND;
        let c = ((a.0 + b.0) / 2.0 + nx * bend, ((a.1 + b.1) / 2.0 + ny * bend).max(ceiling));
        let curve = |t: f32| {
            let u = 1.0 - t;
            (
                u * u * a.0 + 2.0 * u * t * c.0 + t * t * b.0,
                u * u * a.1 + 2.0 * u * t * c.1 + t * t * b.1,
            )
        };
        for i in 1..=4 {
            let prev = *points.last().unwrap_or(&a);
            jag(&mut points, prev, curve(i as f32 / 4.0), ROUGH, 4, &mut rng);
        }
    }
    let len: f32 = len.max(1.0);
    under(&mut points);
    let main = trace(&points);
    let n = main.len().max(2) - 1;
    let mut dots: Vec<Dot> = main
        .iter()
        .enumerate()
        .map(|(i, &(x, y))| Dot { x, y, s: i as f32 / n as f32, fork: false })
        .collect();
    // Forks: from the middle of the channel, angled off its direction there
    // and leaning down, the way a leader's branches fall.
    let forks = 1 + usize::from(len > 60.0) + usize::from(len > 120.0);
    for _ in 0..forks {
        let i = ((0.45 + 0.25 * rng.signed()) * n as f32) as usize;
        let (Some(&(x0, y0)), Some(&(x1, y1))) = (main.get(i), main.get((i + 4).min(n))) else {
            continue;
        };
        let (dx, dy) = ((x1 - x0) as f32, (y1 - y0) as f32);
        let dl = dx.hypot(dy).max(1.0);
        let turn = (0.5 + 0.35 * rng.signed().abs()) * rng.signed().signum();
        let (cs, sn) = (turn.cos(), turn.sin());
        let dir = ((dx * cs - dy * sn) / dl, ((dx * sn + dy * cs) / dl + 0.35).min(1.0));
        let flen = (len * (0.16 + 0.06 * rng.signed())).max(6.0);
        let start = (x0 as f32, y0 as f32);
        let end = (start.0 + dir.0 * flen, start.1 + dir.1 * flen);
        let mut pts = vec![start];
        jag(&mut pts, start, end, ROUGH, 3, &mut rng);
        under(&mut pts);
        let path = trace(&pts);
        let s0 = i as f32 / n as f32;
        let m = path.len().max(2) - 1;
        dots.extend(path.iter().enumerate().skip(1).map(|(j, &(x, y))| Dot {
            x,
            y,
            s: s0 + (j as f32 / m as f32) * flen / len,
            fork: true,
        }));
    }
    dots
}

/// How hot one dot is `t` ms into the strike: 2 the hottest, 1 the
/// channel's tint, 0 not there.
pub(crate) fn heat(dot: &Dot, t: u64) -> f32 {
    if t < LEADER_MS {
        // The stepped leader: the channel so far, its newest jump hot. The
        // first frame draws nothing, and the last jump is the return
        // stroke's, so the bolt touches the card as it lands.
        let reach = ((t as f32 / LEADER_MS as f32) * LEADER_STEPS).floor() / LEADER_STEPS;
        return if dot.s > reach || reach <= 0.0 {
            0.0
        } else if dot.s > reach - 1.0 / LEADER_STEPS {
            2.0
        } else if dot.fork {
            0.8
        } else {
            1.0
        };
    }
    let r = t - LEADER_MS;
    if dot.fork {
        // The forks go out with the return stroke: only the channel carries it.
        return if r < STROKE_MS { 1.0 - r as f32 / STROKE_MS as f32 } else { 0.0 };
    }
    let cool = STROKE_MS + 2 * FLICKER_MS;
    if r < STROKE_MS {
        2.0
    } else if r < STROKE_MS + FLICKER_MS {
        0.55
    } else if r < cool {
        1.8
    } else {
        let span = BOLT_MS.saturating_sub(LEADER_MS + cool).max(1);
        (1.0 - (r - cool) as f32 / span as f32).max(0.0)
    }
}

/// U+2800's bit for a dot at (column, row) inside its cell.
const BRAILLE: [[u8; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

/// Paint `bolts` (each a dot list and its age in ms) into `buf` inside
/// `area`, every bolt's dots merged cell by cell first so two crossing
/// bolts share their cells. Only a blank cell takes a dot — a letter, a
/// glyph, half of a wide character and the gap between two words stay —
/// and only those cells take the glow, a faint ground of the crown's tint
/// behind what is written there, so the bolt runs unbroken behind the
/// titles it crosses; a cell that took a dot keeps its own ground, so the
/// channel is a line and not a ribbon. `skip` names the cells it takes
/// neither on, and a painted cell — a tag bar, a needs-you row, a chord's
/// flash: any ground but the page's and the cursor's surface — is never
/// touched, because what is painted there is the board's structure.
pub(crate) fn paint(
    buf: &mut Buffer,
    area: Rect,
    theme: &Theme,
    bolts: &[(Vec<Dot>, u64)],
    skip: &dyn Fn(u16, u16) -> bool,
) {
    let mut cells: HashMap<(i32, i32), (u8, f32)> = HashMap::new();
    for (dots, t) in bolts {
        for d in dots {
            let h = heat(d, *t);
            if h <= 0.0 {
                continue;
            }
            // One dot wide in every phase: the return stroke is hotter by
            // its ink alone, never by a second column (T-556).
            let cell = cells.entry((d.x.div_euclid(2), d.y.div_euclid(4))).or_insert((0, 0.0));
            cell.0 |= BRAILLE[d.y.rem_euclid(4) as usize][d.x.rem_euclid(2) as usize];
            cell.1 = cell.1.max(h);
        }
    }
    for ((cx, cy), (bits, h)) in cells {
        let (Ok(x), Ok(y)) = (u16::try_from(cx), u16::try_from(cy)) else { continue };
        if x < area.x || y < area.y || x >= area.right() || y >= area.bottom() || skip(x, y) {
            continue;
        }
        let bg = buf[(x, y)].bg;
        if bg != Color::Reset && Some(bg) != theme.bg && Some(bg) != theme.selected_bg {
            continue;
        }
        let ground = match buf[(x, y)].bg {
            c @ Color::Rgb(..) => Some(c),
            _ => theme.bg,
        };
        // Blank, and not a word's gap — a blank between two letters is
        // part of the words it parts — nor the cell under a wide
        // character's second half. Anything else the bolt passes behind,
        // and the glow is what carries it there.
        let blank = |x: u16| buf[(x, y)].symbol() == " ";
        let left = (x > area.x).then(|| x - 1);
        let right = (x + 1 < area.right()).then_some(x + 1);
        if !blank(x)
            || left.is_some_and(|l| buf[(l, y)].symbol().width() > 1)
            || (left.is_some_and(|l| !blank(l)) && right.is_some_and(|r| !blank(r)))
        {
            if let Some(g) = theme.bolt_glow(h, ground) {
                buf[(x, y)].set_bg(g);
            }
            continue;
        }
        let Some(ink) = theme.bolt_ink(h, ground) else { continue };
        let Some(ch) = char::from_u32(0x2800 + u32::from(bits)) else { continue };
        let style = Style::default().fg(ink).remove_modifier(Modifier::all());
        buf[(x, y)].set_char(ch).set_style(style);
    }
}

/// The board's bolts, over the columns `area` this frame drew: after the
/// columns and before any dialog, so a dialog covers them. `header` is the
/// board's top row, where a bolt to or from a linked board's name ends
/// (T-733): those bolts are painted over the header and the columns both.
pub(crate) fn draw(f: &mut Frame, app: &App, header: Rect, area: Rect) {
    if !app.motion() {
        return;
    }
    let now = (app.now)();
    let spots = app.spots.borrow();
    let theme = &app.theme;
    // A bolt lands on a title, one pad past the tag bar.
    let lead = crate::tags::BAR as u16 + 1;
    let mut bolts: Vec<(Vec<Dot>, u64)> = Vec::new();
    // The title rows no bolt draws on — the struck card's and the one it
    // leaves from — as (y, x, width), and the crown marks that flare.
    let mut rows: Vec<(u16, u16, u16)> = Vec::new();
    let mut marks: Vec<((u16, u16), u64)> = Vec::new();
    for s in &app.strikes {
        let t = now.saturating_sub(s.seen);
        if t >= BOLT_MS {
            continue;
        }
        let hit = if let Some(to) = spots.card(s.target) {
            rows.push((to.y, to.x, to.width));
            (to.x + lead, to.y)
        } else if let Some(cell) = s.target_column(app).and_then(|c| spots.spine(c)) {
            cell
        } else {
            continue;
        };
        let Some(from_id) = s.from.or(app.board.crown) else { continue };
        let from = match spots.card(from_id) {
            Some(c) => {
                let x = c.mark.unwrap_or(c.x + lead);
                if c.mark.is_some() {
                    marks.push(((x, c.y), t));
                }
                rows.push((c.y, c.x, c.width));
                (x, c.y)
            }
            // A card scrolled out of its column fires from the header.
            None => match app.board.ticket(from_id).and_then(|t| spots.head(&t.column)) {
                Some(head) => head,
                None => continue,
            },
        };
        // A moved card's ghost is on the way: the bolt runs through it.
        let mut stops = vec![from];
        if let Some(ghost) = spots.trail(s.target) {
            rows.push((ghost.y, ghost.x, ghost.width));
            stops.push((ghost.x + lead, ghost.y));
        } else if let Some(cell) = s.was.as_ref().and_then(|(col, _)| spots.spine(col)) {
            stops.push(cell);
        }
        stops.push(hit);
        stops.dedup();
        if stops.len() > 1 {
            bolts.push((bolt(s.seed(), &stops, area.y), t));
        }
    }
    // Between the crown's card and a linked board's name (T-733): the same
    // bolt, one end on the header row. A crown scrolled out of its column
    // fires from, or takes it at, its column's header.
    let mut over_header = false;
    for s in &app.link_strikes {
        let t = now.saturating_sub(s.seen);
        if t >= BOLT_MS {
            continue;
        }
        let Some(&(_, cx, cy)) = spots.links.iter().find(|(name, ..)| *name == s.board) else {
            continue;
        };
        let Some(crown_id) = s.crown.or(app.board.crown) else { continue };
        let card = match spots.card(crown_id) {
            Some(c) => {
                let x = c.mark.unwrap_or(c.x + lead);
                if c.mark.is_some() {
                    marks.push(((x, c.y), t));
                }
                rows.push((c.y, c.x, c.width));
                (x, c.y)
            }
            None => match app.board.ticket(crown_id).and_then(|t| spots.head(&t.column)) {
                Some(head) => head,
                None => continue,
            },
        };
        let chip = (cx, cy);
        if card == chip {
            continue;
        }
        over_header = true;
        let stops = if s.up { vec![card, chip] } else { vec![chip, card] };
        bolts.push((bolt(s.seed(), &stops, header.y), t));
    }
    draw_spine_landings(f.buffer_mut(), app, &spots, area, now);
    if bolts.is_empty() {
        return;
    }
    let skip = |x: u16, y: u16| rows.iter().any(|&(ry, rx, rw)| y == ry && x >= rx && x < rx + rw);
    let canvas = if over_header {
        Rect {
            x: area.x,
            y: header.y.min(area.y),
            width: area.width,
            height: area.bottom().saturating_sub(header.y.min(area.y)),
        }
    } else {
        area
    };
    paint(f.buffer_mut(), canvas, theme, &bolts, &skip);
    // The crown flares as it fires, through the return stroke.
    for ((x, y), t) in marks {
        if t < LEADER_MS + STROKE_MS + 2 * FLICKER_MS {
            if let Some(ink) = theme.bolt_ink(2.0, None) {
                f.buffer_mut()[(x, y)].set_fg(ink);
            }
        }
    }
}

/// The destination keeps its word after the channel cools, including
/// when both ends share a spine and there was no channel to draw.
fn draw_spine_landings(buf: &mut Buffer, app: &App, spots: &Spots, area: Rect, now: u64) {
    for spine in &spots.spines {
        let Some(s) = app.strikes.iter().rev().find(|s| {
            s.landed(now) >= 0 && !s.over(now) && s.target_column(app) == Some(&spine.column)
        }) else {
            continue;
        };
        let ms = s.landed(now) as u64;
        let heat = if ms < STROKE_MS {
            2.0
        } else {
            ((CROWN_LIT_MS - ms) as f32 / LAND_FADE_MS as f32).min(1.0)
        };
        let contact = &mut buf[spine.contact];
        if let Some(ink) = app.theme.bolt_ink(heat, Some(contact.fg)) {
            contact.set_fg(ink);
        }
        let Some(ink) = app.theme.bolt_ink(heat, app.theme.bg) else { continue };
        // CrownTouch actions are the daemon's ASCII words, one cell each.
        let bottom = area.bottom().min(spine.bottom);
        if s.action.len() <= usize::from(bottom.saturating_sub(spine.verb_y)) {
            for (y, letter) in (spine.verb_y..).zip(s.action.chars()) {
                buf[(spine.contact.0, y)].set_char(letter).set_fg(ink);
            }
        }
    }
}

/// The ticket page's word for the bolt (T-1162), right of its header row
/// while it is lit: on a worker's page, which crown did what to it
/// (`♛ T-1 moved`); on the crown's own, what its words did across boards
/// (`↯ sent ask to relay`). The bolt leaves from it or lands on it. Unlit,
/// it counts the words still queued to arrive here (`waiting_label`), so
/// the bolt that fires as they go in leaves from where they waited.
pub(crate) fn page_label(app: &App, ticket: ulid::Ulid, now: u64) -> Option<PageLabel> {
    let tier = app.theme.glyph_tier();
    let crowned = app.board.crown == Some(ticket);
    if let Some(lit) = app.link_lit().filter(|l| crowned && !l.refused) {
        return Some(PageLabel::Lit(format!("{} {}", crate::glyphs::bolt(tier), lit.words)));
    }
    let lit = app
        .strikes
        .iter()
        .rev()
        .find(|s| s.target == ticket && s.from.is_some_and(|f| f != ticket) && !s.over(now));
    if let Some(s) = lit {
        if let Some(key) = s.from.and_then(|f| app.board.ticket(f)).map(|t| t.short_key.clone()) {
            let words = format!("{} {key} {}", crate::glyphs::crown(tier), s.action);
            return Some(PageLabel::Lit(words));
        }
    }
    waiting_label(app, ticket).map(PageLabel::Waiting)
}

/// `page_label`'s word before the header gives it room (`fit`).
pub(crate) enum PageLabel {
    Lit(String),
    Waiting(Waiting),
}

/// Words still to arrive: whose (`name`, empty for several), how many, and
/// what the first of them waits for when that is another ticket.
pub(crate) struct Waiting {
    mark: &'static str,
    name: String,
    count: usize,
    why: Option<String>,
}

/// The cells a sender's name keeps once the title does not fit beside it
/// (T-2114).
const NAME_CELLS: usize = 12;

impl PageLabel {
    /// The word for `room` cells, on a row whose title wants `title` of
    /// them. The reason is said whole or not at all, and only beside a whole
    /// title; then a long name gives way to the title; the count goes last.
    pub(crate) fn fit(&self, room: usize, title: usize) -> String {
        let w = match self {
            PageLabel::Lit(words) => return truncate(words, room),
            PageLabel::Waiting(w) => w,
        };
        let whole = w.named(&w.name);
        if let Some(why) = &w.why {
            // One sender's one message is counted by its name.
            let one = w.count == 1 && !w.name.is_empty();
            let lead = if one { format!("{} {}", w.mark, w.name) } else { whole.clone() };
            let said = format!("{lead} ∙ {why}");
            if said.width() + title <= room {
                return said;
            }
        }
        if whole.width() + title <= room {
            return whole;
        }
        // The name's cells once the mark, its blank and the count have theirs.
        let left = room.saturating_sub(w.named("").width() + 1).min(NAME_CELLS);
        // One cell would be the cut's own mark and no name.
        let name = if left > 1 { truncate(&w.name, left) } else { String::new() };
        truncate(&w.named(&name), room)
    }
}

impl Waiting {
    fn named(&self, name: &str) -> String {
        let gap = if name.is_empty() { "" } else { " " };
        format!("{}{gap}{name} +{}", self.mark, self.count)
    }
}

/// What waits to land in `ticket`'s session and will wake it (T-1486):
/// on a worker's page the crown's words, `♛ T-1 +1`; on the crown's own,
/// a linked board's crown's words and the tickets whose news the crown's
/// wake will carry (their turns, hands, answers, forge news), `↯ relay +2`,
/// `↯ T-12 +1`, or `↯ +3` from more than one. Only arrivals: the words this
/// ticket's agent sent elsewhere have left it, and are counted where they
/// wait; a person's own queued words are theirs, and say so in the box.
/// Behind another ticket the label says so, `↯ relay +2 ∙ after T-12`
/// (T-2114); this agent's own turn is on the page already.
fn waiting_label(app: &App, ticket: ulid::Ulid) -> Option<Waiting> {
    use mesimon_core::command::PendingAction;
    let tier = app.theme.glyph_tier();
    // The seat the page is on (T-2034): a helper's waits are its own row's.
    let seat = app
        .ask_target(ticket)
        .seat()
        .unwrap_or_else(|| mesimon_core::seat::SeatKey::primary(ticket));
    let rows = app.pending_rows(seat);
    let asks = rows.clone().filter(|p| p.is_queued_ask());
    let crowns: Vec<&str> = asks.clone().filter_map(|p| p.by.as_deref()).collect();
    if let Some(key) = crowns.first() {
        return Some(Waiting {
            mark: crate::glyphs::crown(tier),
            name: key.to_string(),
            count: crowns.len(),
            why: asks.clone().find(|p| p.by.is_some()).and_then(|p| app.after_others(p)),
        });
    }
    let why = asks.clone().find(|p| p.from_board.is_some()).and_then(|p| app.after_others(p));
    let news = rows.filter(|p| p.action == PendingAction::CrownWake);
    let from: Vec<&str> = asks
        .filter_map(|p| p.from_board.as_deref())
        .chain(news.flat_map(|p| p.news_from.iter().map(String::as_str)))
        .collect();
    let first = from.first()?;
    // A board's name is a folder's: drawn only scrubbed (T-1872).
    let name = if from.iter().all(|b| b == first) {
        mesimon_core::text::scrub_cells(first, false).to_string()
    } else {
        String::new()
    };
    Some(Waiting { mark: crate::glyphs::bolt(tier), name, count: from.len(), why })
}

/// Where `page_label` stands on the header row: right-aligned, a cell in.
pub(crate) fn page_label_at(header: Rect, label: &str) -> (u16, u16) {
    let w = label.width() as u16;
    (header.right().saturating_sub(w + 1).max(header.x), header.y)
}

/// The newest crown head drawn in the conversation (T-1162): the lowest
/// row of `zone` whose crown or bolt mark is in the crown's tint.
fn newest_crown_head(buf: &Buffer, zone: Rect, theme: &Theme) -> Option<(u16, u16)> {
    let tint = theme.crown_text().fg?;
    let tier = theme.glyph_tier();
    let marks = [crate::glyphs::crown(tier), crate::glyphs::bolt(tier)];
    (zone.y..zone.bottom()).rev().find_map(|y| {
        (zone.x..zone.right())
            .find(|&x| buf[(x, y)].fg == tint && marks.contains(&buf[(x, y)].symbol()))
            .map(|x| (x, y))
    })
}

/// The bolt on the ticket page (T-1162), drawn over the finished frame: on
/// a worker's page from the header's word to the crown's newest row in the
/// conversation; on the crown's own from the shin to that row for an act on
/// another ticket, and between the shin and the header's word for words
/// across boards — up for words that left, down for words that came. A bolt
/// that leaves the shin waits `CHARGE_MS` while the shin winds up; a bolt
/// that comes to the page lands on its shin from the header's word: the
/// crown's touch on a worker's page, a wake (a worker's news, the forge's)
/// on the crown's own, as words from another board do (T-1575).
pub(crate) fn draw_page(f: &mut Frame, app: &App, ticket: ulid::Ulid, zone: Rect) {
    if !app.motion() {
        return;
    }
    let now = (app.now)();
    // Nothing lit, the common frame: no word, shin or crown row is looked for.
    let lit = |seen: u64| now.saturating_sub(seen) < BOLT_MS + CHARGE_MS;
    let crowned = app.board.crown == Some(ticket);
    if !app.strikes.iter().any(|s| lit(s.seen))
        && !(crowned && app.link_strikes.iter().any(|s| lit(s.seen)))
    {
        return;
    }
    let screen = f.area();
    let header = Rect { height: 1, ..screen };
    // Where the header drew it, in the room this frame gave it.
    let label = app.page_label_at.get();
    let shin = app.mascot.borrow().as_ref().map(|d| (d.rect.x + d.rect.width / 2, d.rect.y));
    let theme = &app.theme;
    let row = newest_crown_head(f.buffer_mut(), zone, theme);
    let foot = (zone.x + 3, zone.bottom().saturating_sub(1));
    let mut bolts: Vec<(Vec<Dot>, u64)> = Vec::new();
    // Whether a bolt lands on the crown's row, which it is then not drawn on.
    let mut on_row = false;
    // The bolt's clock: from the touch, or from the end of the shin's
    // wind-up for a bolt that leaves it; `None` before it starts or once over.
    let clock = |seen: u64, wind_up: bool| {
        let t = now.saturating_sub(seen).checked_sub(if wind_up { CHARGE_MS } else { 0 })?;
        (t < BOLT_MS).then_some(t)
    };
    for s in &app.strikes {
        let from_crown = s.from.is_some_and(|f| f != ticket);
        let from_shin = s.from == Some(ticket) && s.target != ticket;
        let Some(t) = clock(s.seen, from_shin) else { continue };
        let ends = match (s.target == ticket && from_crown, from_shin) {
            (true, _) => label.zip(shin),
            (false, true) => shin.map(|m| (m, row.unwrap_or(foot))),
            _ => None,
        };
        on_row |= ends.is_some() && from_shin;
        if let Some((a, b)) = ends.filter(|(a, b)| a != b) {
            bolts.push((bolt(s.seed(), &[a, b], header.y), t));
        }
    }
    if crowned {
        for s in &app.link_strikes {
            let (Some(l), Some(m)) = (label, shin) else { continue };
            let Some(t) = clock(s.seen, s.up) else { continue };
            if l == m {
                continue;
            }
            let stops = if s.up { [m, l] } else { [l, m] };
            bolts.push((bolt(s.seed(), &stops, header.y), t));
        }
    }
    if bolts.is_empty() {
        return;
    }
    // Never over the word it leaves from, nor the row it lands on.
    let skip = |x: u16, y: u16| {
        label.is_some_and(|(lx, ly)| y == ly && x >= lx)
            || (on_row && row.is_some_and(|(_, ry)| y == ry))
    };
    paint(f.buffer_mut(), screen, theme, &bolts, &skip);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adjacent(a: &Dot, b: &Dot) -> bool {
        (a.x - b.x).abs() <= 1 && (a.y - b.y).abs() <= 1
    }

    /// The channel runs from the crown's cell to the card's, unbroken and
    /// in order, and the same touch draws the same bolt every frame.
    #[test]
    fn the_bolt_joins_the_crown_to_the_card() {
        for (from, to) in [
            ((5, 3), (70, 12)),
            ((70, 12), (5, 3)),
            ((40, 4), (90, 4)),
            ((40, 20), (41, 2)),
            ((10, 2), (10, 25)),
            ((3, 2), (4, 3)),
        ] {
            for seed in 0..40u64 {
                let dots = bolt(seed, &[from, to], 0);
                let main: Vec<&Dot> = dots.iter().filter(|d| !d.fork).collect();
                let (first, last) = (main[0], main[main.len() - 1]);
                assert_eq!((first.x / 2, first.y / 4), (from.0 as i32, from.1 as i32));
                assert_eq!((last.x / 2, last.y / 4), (to.0 as i32, to.1 as i32));
                assert!(main.windows(2).all(|w| adjacent(w[0], w[1])), "{from:?} {to:?} {seed}");
                assert!(main.windows(2).all(|w| w[0].s <= w[1].s), "in order");
                assert!(dots.iter().all(|d| d.y >= 0), "never above the top row");
                assert_eq!(bolt(seed, &[from, to], 0), dots, "deterministic");
            }
        }
        // A crown and a card on one row are joined over the row, not along it.
        let dots = bolt(7, &[(40, 6), (90, 6)], 0);
        let above = dots.iter().filter(|d| !d.fork && d.y / 4 < 6).count();
        let along = dots.iter().filter(|d| !d.fork && d.y / 4 == 6).count();
        assert!(above > along * 3, "the arc rides over the row: {above} above, {along} on it");
    }

    /// A bolt with a stop on its way — a moved card's ghost — passes through
    /// that cell, unbroken, and still lands where it was going.
    #[test]
    fn the_bolt_runs_through_the_place_a_card_left() {
        for seed in 0..40u64 {
            let dots = bolt(seed, &[(40, 4), (6, 8), (70, 10)], 0);
            let main: Vec<&Dot> = dots.iter().filter(|d| !d.fork).collect();
            assert!(main.windows(2).all(|w| adjacent(w[0], w[1])), "{seed}");
            assert!(main.iter().any(|d| (d.x / 2, d.y / 4) == (6, 8)), "{seed}: not through it");
            let last = main[main.len() - 1];
            assert_eq!((last.x / 2, last.y / 4), (70, 10), "{seed}");
        }
    }

    /// The leader reaches further at every jump and only the newest jump
    /// is hot; the return stroke lights the whole channel; then it cools
    /// and is gone at `BOLT_MS`.
    #[test]
    fn the_leader_strikes_then_the_channel_cools_away() {
        let dots = bolt(3, &[(5, 3), (70, 12)], 0);
        let lit = |t: u64| dots.iter().filter(|d| !d.fork && heat(d, t) > 0.0).count();
        let hot = |t: u64| dots.iter().filter(|d| !d.fork && heat(d, t) >= 2.0).count();
        let main = dots.iter().filter(|d| !d.fork).count();
        assert_eq!(lit(0), 0, "the first frame draws nothing");
        let mut reach = 0;
        for t in (0..LEADER_MS).step_by(10) {
            let now = lit(t);
            assert!(now >= reach, "the leader never pulls back: {reach} then {now} at {t}");
            assert!(now < main, "the leader has not landed at {t}");
            let first = t < 2 * LEADER_MS / LEADER_STEPS as u64;
            assert!(hot(t) < now || first, "only the newest jump is hot at {t}");
            reach = now;
        }
        assert_eq!(lit(LEADER_MS), main, "the return stroke lights the whole channel");
        assert_eq!(hot(LEADER_MS), main);
        assert!(lit(LEADER_MS + STROKE_MS + 10) == main && hot(LEADER_MS + STROKE_MS + 10) == 0);
        let cooling: Vec<f32> = (LEADER_MS + STROKE_MS + 2 * FLICKER_MS..BOLT_MS)
            .step_by(20)
            .map(|t| heat(dots.iter().find(|d| !d.fork).expect("a dot"), t))
            .collect();
        assert!(cooling.windows(2).all(|w| w[0] >= w[1]), "it only cools: {cooling:?}");
        assert_eq!(lit(BOLT_MS), 0, "gone");
        assert!(dots.iter().filter(|d| d.fork).all(|d| heat(d, LEADER_MS + STROKE_MS) == 0.0));
    }

    /// Painted, the bolt is braille in the bolt's inks and nothing else: only
    /// blank cells, none it may not take, no wide character cut, never
    /// `attn`.
    #[test]
    fn the_bolt_paints_braille_and_leaves_what_it_must() {
        use crate::theme::{Flavor, Profile};
        for flavor in Flavor::ALL {
            for profile in [Profile::TrueColor, Profile::Ansi256, Profile::Mono] {
                let theme = Theme::new(flavor, profile);
                let area = Rect::new(0, 0, 100, 30);
                let mut buf = Buffer::empty(area);
                buf.set_string(30, 9, "漢字 title", Style::default());
                // A row of words across the bolt's whole path.
                buf.set_string(0, 12, "xx ".repeat(33), Style::default());
                let dots = bolt(11, &[(5, 3), (70, 20)], 0);
                let skip = |x: u16, y: u16| y == 20 || (x, y) == (5, 3);
                paint(&mut buf, area, &theme, &[(dots.clone(), LEADER_MS + 10)], &skip);
                let mut drawn = 0;
                for y in 0..30 {
                    for x in 0..100 {
                        let c = &buf[(x, y)];
                        let Some(ch) = c.symbol().chars().next() else { continue };
                        if !(0x2800..=0x28FF).contains(&(ch as u32)) {
                            continue;
                        }
                        drawn += 1;
                        assert!(y != 20 && (x, y) != (5, 3), "{flavor:?}: a skipped cell");
                        assert_ne!(c.fg, theme.attn, "{flavor:?}/{profile:?}: attn");
                        assert!(c.modifier.is_empty(), "no SGR on the bolt");
                        assert_eq!(c.bg, Color::Reset, "a dot's cell keeps its own ground");
                        // Exactly the dots, no second column.
                        let own = dots
                            .iter()
                            .filter(|d| {
                                (d.x.div_euclid(2), d.y.div_euclid(4)) == (x.into(), y.into())
                            })
                            .fold(0u32, |b, d| {
                                b | u32::from(
                                    BRAILLE[d.y.rem_euclid(4) as usize][d.x.rem_euclid(2) as usize],
                                )
                            });
                        assert_eq!(
                            ch as u32 - 0x2800,
                            own,
                            "{flavor:?}: more than its dots at {x},{y}"
                        );
                    }
                }
                // The glow is behind the letters the channel crosses, and
                // only there.
                let glowing = (0..100).filter(|&x| buf[(x, 12)].bg != Color::Reset).count();
                if theme.paints_tags() {
                    assert!(glowing > 0, "{flavor:?}/{profile:?}: no glow behind the words");
                    assert!(glowing < 20, "{flavor:?}/{profile:?}: {glowing} cells glow");
                } else {
                    assert_eq!(glowing, 0, "{flavor:?}/{profile:?}: glow below the ring");
                }
                assert_eq!(buf[(30, 9)].symbol(), "漢", "a wide character is never cut");
                let words = (0..99).map(|x| buf[(x, 12)].symbol()).collect::<String>();
                assert_eq!(words, "xx ".repeat(33), "letters and the gaps between them stay");
                if profile == Profile::Mono {
                    assert_eq!(drawn, 0, "mono draws no bolt");
                } else {
                    assert!(drawn > 20, "{flavor:?}/{profile:?}: the bolt is there ({drawn})");
                }
            }
        }
    }
}
