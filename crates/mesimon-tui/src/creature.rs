//! The shin creature (T-451): the letter ש as a creature, acting out what its
//! session is doing. One source of pixels (`assets/mascot/shin.txt`), a face
//! stamped over its anchors, props around it, and a timeline per animation.
//! The ticket page draws it; the notification icons and the installer's
//! welcome are rendered from it by the goldens at the bottom of this file.
//!
//! A cell holds two square pixels: `▀` inks the upper one, `▄` the lower,
//! `█` both, and a `▀` with a background paints two colours. The L1 law
//! admits `▄` and `█` only at the cells a draw records (`Drawn`).

use std::ops::RangeInclusive;
use std::sync::OnceLock;

use mesimon_core::board::{ExitReason, Reason, SessionState, StopReason};
use mesimon_core::step::StepKind;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};

use crate::theme::{CreatureInk, Theme};

const SOURCE: &str = include_str!("../../../assets/mascot/shin.txt");

/// Which drawing: the companion beside a transcript, the preview's own, and
/// the installer's (never animated, so only the goldens draw it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Size {
    Small,
    Medium,
    #[cfg_attr(not(test), allow(dead_code))]
    Large,
}

impl Size {
    /// The size a shrunk body wears, or `None` for `TINY`.
    fn smaller(self) -> Option<Size> {
        match self {
            Size::Small => None,
            Size::Medium => Some(Size::Small),
            Size::Large => Some(Size::Medium),
        }
    }

    fn blush_w(self) -> i16 {
        match self {
            Size::Small => 1,
            Size::Medium => 2,
            Size::Large => 3,
        }
    }

    /// How many of the stems' top rows the crown tints (T-1186): two of the
    /// small one's three, three of the medium's five, as a crown sits on a
    /// head and leaves the neck.
    fn crown_rows(self) -> i16 {
        match self {
            Size::Small => 2,
            Size::Medium => 3,
            Size::Large => 4,
        }
    }
}

// -- the crown ------------------------------------------------------------------

/// One row's step as the crown fills the stems or drains off them, and one
/// beat of its flash (T-1186): two steps of the redraw clock.
pub(crate) const CROWN_STEP_MS: u64 = 200;
/// How long the crown takes to drain off every row it can tint: the
/// longest `Crown::Going` a shin draws.
pub(crate) const CROWN_OFF_MS: u64 = CROWN_STEP_MS * 4;
/// How long the shin throws the crown's lightning when its agent acts on
/// another ticket (T-1575): the wind-up, the throw, the pride after.
pub(crate) const CROWN_ACT_MS: u64 = beats_ms(THROW);
/// How long the shin winds up before the bolt leaves it: the page draws a
/// bolt from the shin this much after the touch (`strike::draw_page`).
pub(crate) const CHARGE_MS: u64 = beats_ms(CHARGE);
/// How long a bolt that lands on the shin plays on it, counted from the
/// touch: the look up while the leader runs, the jolt, the grin after.
pub(crate) const CROWN_STRUCK_MS: u64 = beats_ms(STRUCK);

/// The crown on the shin (T-1186): while its ticket wears the crown, the
/// top of its stems is in the crown's tint. It fills in from the top as the
/// crown comes on, with a smile and a sparkle; drains back up as it comes
/// off; winds up and throws the crown's lightning as it leaves the shin, and
/// takes the jolt of one that lands on it (T-1575).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Crown {
    #[default]
    Off,
    On,
    /// Crowned `ms` ago.
    Coming(u64),
    /// Uncrowned `ms` ago.
    Going(u64),
    /// The crown acted on another ticket, or sent words to another board,
    /// `ms` ago: the shin throws the bolt.
    Acting(u64),
    /// A wake or words from another board struck the crown's shin `ms` ago.
    Struck(u64),
    /// The crown's bolt struck a worker's shin `ms` ago: the jolt, with no
    /// crown on its stems.
    Hit(u64),
}

/// What a crown does to one frame: rows tinted from the top, whether they
/// flash, whether the shin cheers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Gild {
    rows: i16,
    flash: bool,
    cheer: bool,
}

impl Crown {
    fn gild(self, size: Size) -> Gild {
        let full = size.crown_rows();
        let step = |ms: u64| i16::try_from(ms / CROWN_STEP_MS).unwrap_or(i16::MAX);
        match self {
            Crown::Off => Gild::default(),
            Crown::On => Gild { rows: full, ..Gild::default() },
            Crown::Coming(ms) => {
                let rows = (step(ms) + 1).min(full);
                Gild { rows, cheer: step(ms) >= full, ..Gild::default() }
            }
            Crown::Going(ms) => Gild { rows: (full - 1 - step(ms)).max(0), ..Gild::default() },
            Crown::Acting(_) | Crown::Struck(_) => Gild {
                rows: full,
                flash: self.beat().is_some_and(|b| b.jolt.flash),
                ..Gild::default()
            },
            Crown::Hit(_) => Gild::default(),
        }
    }

    /// The jolt's beat now, while one plays.
    fn beat(self) -> Option<&'static Beat> {
        match self {
            Crown::Acting(ms) => beat_at(THROW, ms),
            Crown::Struck(ms) | Crown::Hit(ms) => beat_at(STRUCK, ms),
            _ => None,
        }
    }
}

// -- the body -----------------------------------------------------------------

/// One drawing from the source, parsed once.
struct Body {
    w: i16,
    /// Even: a half-block cell holds two rows.
    h: i16,
    solid: Vec<bool>,
    eyes: Vec<(i16, i16)>,
    mouth: (i16, i16),
    blush: Vec<(i16, i16)>,
    light: Option<(i16, i16)>,
    drops: Vec<(i16, i16)>,
    /// The right arm's first column.
    split: i16,
    /// The body's first row: everything above it is arms.
    top: i16,
}

impl Body {
    fn get(size: Size) -> &'static Body {
        static BODIES: OnceLock<[Body; 3]> = OnceLock::new();
        let all = BODIES.get_or_init(|| [parse("small"), parse("medium"), parse("large")]);
        &all[size as usize]
    }

    fn solid(&self, x: i16, y: i16) -> bool {
        x >= 0 && y >= 0 && x < self.w && y < self.h && self.solid[(y * self.w + x) as usize]
    }

    /// Row `y`'s solid runs, as (start, length).
    fn runs(&self, y: i16) -> Vec<(i16, i16)> {
        let mut runs: Vec<(i16, i16)> = Vec::new();
        for x in 0..self.w {
            if !self.solid(x, y) {
                continue;
            }
            match runs.last_mut() {
                Some((start, len)) if *start + *len == x => *len += 1,
                _ => runs.push((x, 1)),
            }
        }
        runs
    }
}

fn parse(name: &str) -> Body {
    let header = format!("[{name}]");
    let rows: Vec<&str> =
        SOURCE.lines().skip_while(|l| *l != header).skip(1).take_while(|l| !l.is_empty()).collect();
    let w = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    let h = rows.len() + rows.len() % 2;
    let mut b = Body {
        w: w as i16,
        h: h as i16,
        solid: vec![false; w * h],
        eyes: Vec::new(),
        mouth: (0, 0),
        blush: Vec::new(),
        light: None,
        drops: Vec::new(),
        split: 0,
        top: 0,
    };
    for (y, row) in rows.iter().enumerate() {
        for (x, ch) in row.bytes().enumerate() {
            let at = (x as i16, y as i16);
            match ch {
                b'#' => {}
                b'E' => b.eyes.push(at),
                b'M' => b.mouth = at,
                b'B' => b.blush.push(at),
                b'L' => b.light = Some(at),
                b'D' => {
                    b.drops.push(at);
                    continue;
                }
                _ => continue,
            }
            b.solid[y * w + x] = true;
        }
    }
    b.split = b.runs(0).last().map_or(0, |r| r.0);
    b.top = (0..b.h).find(|&y| b.runs(y).iter().any(|r| r.1 * 2 >= b.w)).unwrap_or(0);
    b
}

// -- the face and the props -----------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Eyes {
    Open,
    Blink,
    Closed,
    Happy,
    Wide,
    Lid,
    X,
    /// White eyes, the pupils rolled up to the right or the left: thinking.
    /// A solid eye cannot look anywhere, so this is the one face with whites.
    UpRight,
    UpLeft,
    /// Squeezed shut, `> <`, as it winds up to throw the crown's lightning
    /// (T-1575): the left eye's pattern, mirrored for the right.
    Squeeze,
}

impl Eyes {
    /// Whether a click on the shin shuts these eyes for its blink (T-1177):
    /// eyes open, wide, heavy or rolled up. Eyes already shut, or the happy
    /// arcs and the X of a failure, stay as the frame draws them.
    fn shut_by_a_click(self) -> bool {
        matches!(self, Eyes::Open | Eyes::Wide | Eyes::Lid | Eyes::UpRight | Eyes::UpLeft)
    }
}

/// An eye, from its top-left anchor: `o` is the eye, `*` its glint (or the
/// white of an eye that has one), `.` leaves the body showing.
fn eye(size: Size, e: Eyes) -> &'static [&'static str] {
    match (size, e) {
        (Size::Small, Eyes::Open) => &["*o", "oo"],
        (Size::Small, Eyes::Blink | Eyes::Closed) => &["..", "oo"],
        (Size::Small, Eyes::Happy) => &["oo", ".."],
        (Size::Small, Eyes::Wide) => &["*o", "oo", "oo"],
        (Size::Small, Eyes::Lid) => &["..", "*o"],
        (Size::Small, Eyes::X) => &["o.", ".o"],
        (Size::Small, Eyes::UpRight) => &["*o", "**"],
        (Size::Small, Eyes::UpLeft) => &["o*", "**"],
        (Size::Medium, Eyes::Open) => &["*oo", "ooo", "oo*"],
        (Size::Medium, Eyes::Blink) => &["...", "ooo", "..."],
        (Size::Medium, Eyes::Closed) => &["...", "o.o", ".o."],
        (Size::Medium, Eyes::Happy) => &[".o.", "o.o", "..."],
        (Size::Medium, Eyes::Wide) => &["*oo", "ooo", "ooo", "oo*"],
        (Size::Medium, Eyes::Lid) => &["...", "*oo", "ooo"],
        (Size::Medium, Eyes::X) => &["o.o", ".o.", "o.o"],
        (Size::Medium, Eyes::UpRight) => &["*oo", "*oo", "***"],
        (Size::Medium, Eyes::UpLeft) => &["oo*", "oo*", "***"],
        (Size::Large, Eyes::Open) => &["*ooo", "oooo", "oooo", "oo*o"],
        (Size::Large, Eyes::Blink) => &["....", "....", "oooo", "...."],
        (Size::Large, Eyes::Closed) => &["....", "o..o", ".oo.", "...."],
        (Size::Large, Eyes::Happy) => &["....", ".oo.", "o..o", "...."],
        (Size::Large, Eyes::Wide) => &["*ooo", "oooo", "oooo", "oooo", "oo*o"],
        (Size::Large, Eyes::Lid) => &["....", "*ooo", "oooo", "oo*o"],
        (Size::Large, Eyes::X) => &["o..o", ".oo.", ".oo.", "o..o"],
        (Size::Large, Eyes::UpRight) => &["**oo", "**oo", "****", "****"],
        (Size::Large, Eyes::UpLeft) => &["oo**", "oo**", "****", "****"],
        (Size::Small, Eyes::Squeeze) => &["o.", ".o"],
        (Size::Medium, Eyes::Squeeze) => &["o..", ".oo", "o.."],
        (Size::Large, Eyes::Squeeze) => &["oo..", "..oo", "oo.."],
    }
}

/// The right eye: the left's own pattern but where it faces in, as the
/// squeezed `>` becomes a `<`.
fn right_eye(size: Size, e: Eyes) -> &'static [&'static str] {
    match (size, e) {
        (Size::Small, Eyes::Squeeze) => &[".o", "o."],
        (Size::Medium, Eyes::Squeeze) => &["..o", "oo.", "..o"],
        (Size::Large, Eyes::Squeeze) => &["..oo", "oo..", "..oo"],
        _ => eye(size, e),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mouth {
    Smile,
    Flat,
    O,
    Grin,
    Wavy,
    /// A short line pushed to one side: "hmm".
    Hmm,
    None,
}

fn mouth(size: Size, m: Mouth) -> &'static [&'static str] {
    match (size, m) {
        (_, Mouth::None) => &[],
        (Size::Small, Mouth::O) => &["oo", "oo"],
        (Size::Small, Mouth::Hmm) => &[".o"],
        (Size::Small, _) => &["oo"],
        // The larger shin's smile is a small V (T-1575, the person: "the
        // smile can be a little less cringe"); the large one's is the icons'.
        (Size::Medium, Mouth::Smile) => &["o.o", ".o."],
        (_, Mouth::Smile) => &["o..o", ".oo."],
        (_, Mouth::Flat) => &["....", ".oo."],
        (_, Mouth::O) => &[".oo.", ".oo."],
        (_, Mouth::Grin) => &["oooo", ".oo."],
        (_, Mouth::Wavy) => &["o.o.", ".o.o"],
        (_, Mouth::Hmm) => &["....", "..oo"],
    }
}

/// What stands around the body. A mark is a text glyph in a cell no pixel
/// touches; `Light` and `Drop` are pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prop {
    /// "?" over the middle.
    Ask,
    /// The needs-you "!" beside the right arm: the creature's one `attn`.
    Bang,
    /// The sleeper's rising z, small or big, by rung.
    Z(usize),
    BigZ(usize),
    Sparkle(usize),
    Star(usize),
    /// The right arm's head, lit like a status light.
    Light,
    /// The sweat drop, by rung down its path.
    Drop(usize),
}

/// What stands beside the body and widens the stage for it: the laptop the
/// creature types at, the cloud it thinks in, and the props of T-1467.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scene {
    /// The laptop with line `line` of its code being typed, `chars` of it
    /// so far, and the hand pressing a key or raised.
    Laptop { line: u8, chars: u8, press: bool },
    /// The thought cloud with its first n dots filled in.
    Cloud(u8),
    /// Something held out in the hand.
    Held(Item),
    /// A helper typing at its own laptop (`t` keys in), or waiting for work
    /// while a note is handed to it: held out (`Some(1)`), let go (`Some(0)`).
    Helper { t: u8, typing: bool, note: Option<u8> },
    /// The hourglass, `n` grains through.
    Hourglass { n: u8, falling: bool, tap: bool },
    /// The laptop with nobody typing at it.
    Screen(Screen),
}

// -- frames and timelines ---------------------------------------------------------

/// One pose: a face, where the arms are, what stands around, and for how
/// long. Every `ms` is a multiple of 100, the redraw clock's step.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Frame {
    eyes: Eyes,
    mouth: Mouth,
    /// Up one pixel: half a cell, which a half block can draw.
    lift: bool,
    look: (i16, i16),
    /// The right arm's head, leaned out a pixel.
    wave: i16,
    /// The heads, spread (1) or drawn in (-1).
    wig: i16,
    /// The arms, leaned together.
    tilt: i16,
    /// Squeezed down a pixel: the arms sink into the body's first row.
    squash: bool,
    /// Drawn a size smaller on the same floor (T-1575): the compaction's
    /// shrink. The smallest shrinks to `TINY`.
    shrink: bool,
    faded: bool,
    blush: bool,
    /// Without its face, which `squat` writes on the body as characters.
    bare: bool,
    props: &'static [Prop],
    scene: Option<Scene>,
    ms: u32,
}

const fn f(ms: u32) -> Frame {
    Frame {
        eyes: Eyes::Open,
        mouth: Mouth::Smile,
        lift: false,
        look: (0, 0),
        wave: 0,
        wig: 0,
        tilt: 0,
        squash: false,
        shrink: false,
        faded: false,
        blush: true,
        bare: false,
        props: &[],
        scene: None,
        ms,
    }
}

impl Frame {
    const fn eyes(self, eyes: Eyes) -> Self {
        Frame { eyes, ..self }
    }
    const fn mouth(self, mouth: Mouth) -> Self {
        Frame { mouth, ..self }
    }
    const fn lift(self) -> Self {
        Frame { lift: true, ..self }
    }
    const fn look(self, x: i16, y: i16) -> Self {
        Frame { look: (x, y), ..self }
    }
    const fn wave(self) -> Self {
        Frame { wave: 1, ..self }
    }
    const fn wig(self, wig: i16) -> Self {
        Frame { wig, ..self }
    }
    const fn tilt(self, tilt: i16) -> Self {
        Frame { tilt, ..self }
    }
    const fn squash(self) -> Self {
        Frame { squash: true, ..self }
    }
    const fn shrink(self) -> Self {
        Frame { shrink: true, ..self }
    }
    const fn props(self, props: &'static [Prop]) -> Self {
        Frame { props, ..self }
    }
    const fn gone(self) -> Self {
        Frame { faded: true, blush: false, ..self }
    }
    const fn scene(self, scene: Scene) -> Self {
        Frame { scene: Some(scene), ..self }
    }
}
// -- the crown's lightning on the shin (T-1575) ----------------------------------

/// What a bolt does to the shin over its pose: the person asked for it
/// "pikachu like … cute and funny". Every effect is in the crown's inks or
/// the bolt's white (`Role::CrownFlash`), never `attn`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Jolt {
    /// A beat plays: the hands leave the keys and the thought cloud pops.
    on: bool,
    /// The cheeks lit in the bolt's white.
    spark: bool,
    /// Sparks beside the cheeks, in one of two patterns that alternate.
    crackle: u8,
    /// The whole body flashes the bolt's white.
    zap: bool,
    /// The body shaken a pixel sideways.
    jit: i16,
    /// The crowned stems flash.
    flash: bool,
    /// Smoke over the stems, by rung.
    puff: u8,
}

/// One beat of a jolt: the face and arms it puts over the pose, for `fr.ms`.
#[derive(Debug, Clone, Copy)]
struct Beat {
    fr: Frame,
    jolt: Jolt,
}

const fn beat(fr: Frame) -> Beat {
    Beat {
        fr,
        jolt: Jolt {
            on: true,
            spark: false,
            crackle: 0,
            zap: false,
            jit: 0,
            flash: false,
            puff: 0,
        },
    }
}

impl Beat {
    const fn spark(self) -> Self {
        Beat { jolt: Jolt { spark: true, ..self.jolt }, ..self }
    }
    const fn crackle(self, n: u8) -> Self {
        Beat { jolt: Jolt { crackle: n, ..self.jolt }, ..self }
    }
    const fn zap(self, jit: i16) -> Self {
        Beat { jolt: Jolt { zap: true, jit, ..self.jolt }, ..self }
    }
    const fn jit(self, jit: i16) -> Self {
        Beat { jolt: Jolt { jit, ..self.jolt }, ..self }
    }
    const fn flash(self) -> Self {
        Beat { jolt: Jolt { flash: true, ..self.jolt }, ..self }
    }
    const fn puff(self, n: u8) -> Self {
        Beat { jolt: Jolt { puff: n, ..self.jolt }, ..self }
    }

    /// The beat over `pose`: its face and arms; the pose's props, its fade
    /// and its scene stay, but for a thought cloud, which the jolt pops.
    fn over(&self, pose: &Frame) -> Frame {
        let scene = pose.scene.filter(|s| !matches!(s, Scene::Cloud(_)));
        Frame { props: pose.props, scene, faded: pose.faded, ms: pose.ms, ..self.fr }
    }
}

const fn squeeze(ms: u32) -> Frame {
    f(ms).eyes(Eyes::Squeeze).mouth(Mouth::Flat).squash()
}
const fn yell(ms: u32) -> Frame {
    f(ms).eyes(Eyes::Squeeze).mouth(Mouth::O).lift().wig(1)
}
const fn jolted(ms: u32) -> Frame {
    alarmed(ms).wig(1)
}
/// The wind-up: eyes squeezed shut, crouched, the cheeks crackling.
const CHARGE: &[Beat] = &[
    beat(squeeze(100)).spark().crackle(1),
    beat(squeeze(100)).crackle(2),
    beat(squeeze(100).mouth(Mouth::Grin)).spark().crackle(1),
];
/// The wind-up, then the throw as the bolt leaves (`CHARGE_MS` in): a hop
/// and a yell, the stems spread and flashing; then proud, a puff of smoke.
const THROW: &[Beat] = &[
    CHARGE[0],
    CHARGE[1],
    CHARGE[2],
    beat(yell(100)).spark().crackle(2).flash(),
    beat(yell(100)).spark().crackle(1),
    beat(yell(100)).spark().crackle(2).flash(),
    beat(f(200).eyes(Eyes::Happy)).spark().crackle(1),
    beat(f(300).eyes(Eyes::Happy)).puff(1),
];
/// A bolt landing on the shin: it looks up while the leader runs, flashes
/// white twice as it shakes with its stems on end, and blinks under a puff
/// of smoke. The grin and the hop after it are cut (the author: "cut the
/// last frames of incoming zap animation (the jump and smile)").
const STRUCK: &[Beat] = &[
    beat(alarmed(200).look(0, -1)),
    beat(alarmed(100).look(0, -1)),
    beat(jolted(100)).zap(1),
    beat(jolted(100)).jit(-1),
    beat(jolted(100)).zap(1),
    beat(jolted(100)).jit(-1),
    beat(f(300).eyes(Eyes::Blink).mouth(Mouth::Flat).wig(1)).puff(1),
];
const fn beats_ms(beats: &[Beat]) -> u64 {
    let mut ms = 0;
    let mut i = 0;
    while i < beats.len() {
        ms += beats[i].fr.ms as u64;
        i += 1;
    }
    ms
}
/// The beat `ms` into `beats`, asking the redraw clock for the next one.
fn beat_at(beats: &'static [Beat], ms: u64) -> Option<&'static Beat> {
    let mut t = ms;
    for b in beats {
        if t < u64::from(b.fr.ms) {
            crate::frame_clock::after_ms(u64::from(b.fr.ms) - t);
            return Some(b);
        }
        t -= u64::from(b.fr.ms);
    }
    None
}

/// A pose for the intro (T-869), which plays its own clock: a face, where
/// it looks, and whether the right arm waves and the cheeks show.
pub(crate) const fn pose(eyes: Eyes, mouth: Mouth, look: i16, wave: bool, blush: bool) -> Frame {
    Frame { eyes, mouth, look: (look, 0), wave: wave as i16, blush, ..f(100) }
}

/// A drawing's silhouette: its size, its solid pixels and the row its body
/// starts at, for a picture that grows into it (the intro's morph).
pub(crate) fn silhouette(size: Size) -> (i16, i16, &'static [bool], i16) {
    let b = Body::get(size);
    (b.w, b.h, &b.solid, b.top)
}

const fn alarmed(ms: u32) -> Frame {
    f(ms).eyes(Eyes::Wide).mouth(Mouth::O)
}
const fn asleep(ms: u32) -> Frame {
    f(ms).eyes(Eyes::Closed).mouth(Mouth::None)
}
const fn tired(ms: u32) -> Frame {
    f(ms).eyes(Eyes::Lid).mouth(Mouth::Wavy)
}
const fn dizzy(ms: u32) -> Frame {
    f(ms).eyes(Eyes::X).mouth(Mouth::Wavy).wig(1)
}
const fn plain(ms: u32) -> Frame {
    f(ms).mouth(Mouth::Flat)
}

const BLINK: Frame = f(100).eyes(Eyes::Blink);
const BANG: &[Prop] = &[Prop::Bang];
const ASK: &[Prop] = &[Prop::Ask];
const LIGHT: &[Prop] = &[Prop::Light];

/// The invitation: looks at you, blinks, waves now and then.
const SEAT: &[Frame] = &[
    f(1500),
    BLINK,
    f(1100),
    f(300).mouth(Mouth::Grin).wave(),
    f(200).mouth(Mouth::Grin),
    f(300).mouth(Mouth::Grin).wave(),
    f(900).mouth(Mouth::Grin),
    BLINK,
    f(700),
];
/// Waiting for a first prompt: glances left and right.
const IDLE: &[Frame] =
    &[f(1200), f(900).look(-1, 0), f(300), f(900).look(1, 0), f(500), BLINK, f(900)];
/// Waking: shut, heavy, shut again, then open with a stretch.
const SPAWNING: &[Frame] = &[
    f(900).eyes(Eyes::Closed).mouth(Mouth::Flat),
    f(500).eyes(Eyes::Lid).mouth(Mouth::Flat),
    f(300).eyes(Eyes::Closed).mouth(Mouth::Flat),
    alarmed(500).lift(),
    BLINK,
    f(400),
    BLINK,
];
const fn ponder(ms: u32, eyes: Eyes, dots: u8) -> Frame {
    f(ms).eyes(eyes).mouth(Mouth::Hmm).scene(Scene::Cloud(dots))
}
/// Eyes rolled up, a "hmm", the head tilted toward a thought cloud whose
/// dots fill in one by one; now and then a glance the other way.
const THINKING: &[Frame] = &[
    ponder(400, Eyes::UpRight, 0).tilt(1),
    ponder(400, Eyes::UpRight, 1).tilt(1),
    ponder(400, Eyes::UpRight, 2).tilt(1),
    ponder(600, Eyes::UpRight, 3).tilt(1),
    ponder(100, Eyes::Blink, 3).tilt(1),
    ponder(300, Eyes::UpRight, 0).tilt(1),
    ponder(400, Eyes::UpLeft, 1),
    ponder(400, Eyes::UpLeft, 2),
    ponder(600, Eyes::UpLeft, 3),
    ponder(300, Eyes::UpLeft, 0),
];

/// At the laptop, eyes on the screen: line `line` of the code being typed,
/// `chars` of it so far.
const fn typing(ms: u32, line: u8, chars: u8, press: bool) -> Frame {
    f(ms).look(1, 0).mouth(Mouth::Flat).scene(Scene::Laptop { line, chars, press })
}
/// Typing at the laptop, a loop with no seam (T-1150): each line of the
/// size's `Laptop::code` types out a keystroke a character, then an Enter,
/// with a nod, scrolls the screen up a line, so the last frame leads into
/// the first. One face the whole time, eyes on the screen, and one blink.
fn working(size: Size) -> &'static [Frame] {
    fn typed(code: &[(i16, i16)]) -> Vec<Frame> {
        let mut frames = Vec::new();
        for (line, &(_, len)) in code.iter().enumerate() {
            let (line, len) = (line as u8, len as u8);
            frames.push(typing(300, line, 0, true).tilt(1));
            frames.push(typing(200, line, 0, false));
            for chars in 1..=len {
                frames.push(typing(200, line, chars, true));
                frames.push(typing(100, line, chars, false));
            }
            if line == 1 {
                frames.push(typing(300, line, len, false));
                frames.push(typing(100, line, len, false).eyes(Eyes::Blink));
            } else {
                frames.push(typing(400, line, len, false));
            }
        }
        frames
    }
    static LOOPS: OnceLock<[Vec<Frame>; 2]> = OnceLock::new();
    let loops = LOOPS.get_or_init(|| [typed(SMALL_LAPTOP.code), typed(MEDIUM_LAPTOP.code)]);
    &loops[usize::from(size != Size::Small)]
}
/// Wide eyes on you, the right arm waving beside an amber "!".
const NEEDS_YOU: &[Frame] = &[
    alarmed(300).wave().props(BANG),
    alarmed(300).props(BANG),
    alarmed(300).wave().props(BANG),
    alarmed(300),
    alarmed(900).props(BANG),
    f(100).eyes(Eyes::Blink).mouth(Mouth::O).props(BANG),
    alarmed(500).props(BANG),
];
/// Two hops with a sparkle, then a quiet smile.
const DONE: &[Frame] = &[
    f(200).eyes(Eyes::Happy).mouth(Mouth::Grin).lift().props(&[Prop::Sparkle(0)]),
    f(200).eyes(Eyes::Happy).mouth(Mouth::Grin).props(&[Prop::Sparkle(1)]),
    f(200).eyes(Eyes::Happy).mouth(Mouth::Grin).lift().props(&[Prop::Sparkle(0)]),
    f(900).eyes(Eyes::Happy).mouth(Mouth::Grin).props(&[Prop::Sparkle(1)]),
    f(1300).eyes(Eyes::Happy),
];
const CONTENT: &[Frame] = &[f(2000), BLINK, f(1500), f(600).eyes(Eyes::Happy)];
/// Keeping watch: eyes sweep, the right arm's head blinks like a light.
const MONITORING: &[Frame] = &[
    plain(700).look(-1, 0).props(LIGHT),
    plain(700).look(-1, 0),
    plain(500).props(LIGHT),
    plain(700).look(1, 0),
    plain(700).look(1, 0).props(LIGHT),
    plain(500),
];
/// A startled hop and a "?", then it looks around.
const INTERRUPTED: &[Frame] = &[
    alarmed(300).lift().props(ASK),
    alarmed(800).props(ASK),
    plain(100).eyes(Eyes::Blink).props(ASK),
];
const LOOKING: &[Frame] = &[
    plain(900).look(-1, 0).props(ASK),
    plain(900).look(1, 0),
    plain(1200),
    plain(100).eyes(Eyes::Blink),
];
/// Shut eyes, slow breath, a snore, z Z drifting away.
const SLEEPING: &[Frame] = &[
    asleep(700).props(&[Prop::Z(0)]),
    asleep(700).props(&[Prop::Z(0), Prop::Z(1)]),
    asleep(700).mouth(Mouth::O).lift().props(&[Prop::Z(1), Prop::BigZ(2)]),
    asleep(700).mouth(Mouth::O).lift().props(&[Prop::BigZ(2)]),
    asleep(700),
];
/// Tired, a wobbly mouth and a sweat drop sliding down.
const THROTTLED: &[Frame] = &[
    tired(400).props(&[Prop::Drop(0)]),
    tired(400).props(&[Prop::Drop(1)]),
    tired(400).props(&[Prop::Drop(2)]),
    f(100).eyes(Eyes::Blink).mouth(Mouth::Wavy),
    tired(900),
];
/// X eyes, splayed heads, a star circling.
const FAILED: &[Frame] = &[
    dizzy(300).props(&[Prop::Star(0)]),
    dizzy(300).props(&[Prop::Star(1)]),
    dizzy(300).props(&[Prop::Star(2)]),
    dizzy(300).props(&[Prop::Star(3)]),
    dizzy(300).props(&[Prop::Star(2)]),
    dizzy(300).props(&[Prop::Star(1)]),
];
/// Sunk into the ground, eyes shut, still.
const EXITED: &[Frame] = &[f(1000).eyes(Eyes::Blink).mouth(Mouth::None).gone()];
/// A head tilt one way, then the other, with a "?".
const UNKNOWN: &[Frame] = &[
    plain(900).tilt(1).look(1, 0).props(ASK),
    plain(100).tilt(1).look(1, 0).eyes(Eyes::Blink).props(ASK),
    plain(700).tilt(1).look(1, 0).props(ASK),
    plain(400),
    plain(900).tilt(-1).look(-1, 0).props(ASK),
    plain(500),
];

// -- T-1467: what else the shin can tell apart --------------------------------------

/// A compaction (T-1467), as the person asked (T-1575): "like a shrinking
/// mario animation of the mascot itself". It notices and flickers down a
/// size, once; then it stays small for as long as the compaction lasts,
/// blinking and looking round (the author: "too disruptive … stay on the
/// smaller mascot frames for longer"), and is its size again with the state
/// that follows.
const fn small(ms: u32) -> Frame {
    plain(ms).shrink()
}
const SHRINKING: &[Frame] = &[
    alarmed(500).look(0, -1),
    alarmed(100).shrink(),
    alarmed(100),
    alarmed(100).shrink(),
    alarmed(100),
    small(200).eyes(Eyes::Wide).mouth(Mouth::O),
];
const COMPACTING: &[Frame] = &[
    small(2400),
    small(100).eyes(Eyes::Blink),
    small(1500).look(-1, 0),
    small(1200),
    small(1500).look(1, 0),
    small(100).eyes(Eyes::Blink),
    small(1800),
];

const BANG_ASK: &[Prop] = &[Prop::Bang, Prop::Ask];
/// Waiting on the person, calmly: eyes on them and a smile, the "!"
/// pulsing, `item` held out; a glance at it and a blink.
const fn gentle(item: Item) -> [Frame; 7] {
    let held = Some(Scene::Held(item));
    [
        Frame { scene: held, ..f(900).props(BANG) },
        Frame { scene: held, ..f(400) },
        Frame { scene: held, ..f(700).look(1, 0).props(BANG) },
        Frame { scene: held, ..BLINK.look(1, 0).props(BANG) },
        Frame { scene: held, ..f(500).look(1, 0) },
        Frame { scene: held, ..f(900).props(BANG) },
        Frame { scene: held, ..f(400) },
    ]
}
/// A question for the person: the head tilted away from the "!" (which
/// the right arm would cover), a "?" over it.
const ASKING: &[Frame] = &[
    f(900).tilt(-1).props(BANG_ASK),
    f(400).tilt(-1).props(ASK),
    BLINK.tilt(-1).props(BANG_ASK),
    f(800).tilt(-1).props(BANG_ASK),
    f(900).props(BANG_ASK),
    f(400).props(ASK),
];
/// A plan waiting for approval: the page held out.
const PLAN: &[Frame] = &gentle(Item::Page(0));
/// A sign-in or a secret: the key held out.
const SIGN_IN: &[Frame] = &gentle(Item::Key);
/// Words that never reached the agent: the envelope held out.
const UNSENT: &[Frame] = &gentle(Item::Envelope);

const fn helping(ms: u32, t: u8) -> Frame {
    f(ms).look(1, 0).scene(Scene::Helper { t, typing: true, note: None })
}
/// Helpers at work: a small shin types at its own laptop; the shin sits
/// back and watches it.
const HELPERS: &[Frame] = &[
    helping(300, 0),
    helping(300, 1),
    helping(300, 2),
    helping(300, 3),
    helping(300, 4),
    helping(300, 5),
    helping(100, 6).eyes(Eyes::Blink),
    helping(300, 7),
    helping(300, 8),
    helping(300, 9),
];

const fn timing(ms: u32, n: u8, falling: bool, tap: bool) -> Frame {
    f(ms).look(1, 0).mouth(Mouth::Flat).scene(Scene::Hourglass { n, falling, tap })
}
/// Waiting on the checks that run at a turn's end: sand runs through an
/// hourglass grain by grain while the hand taps the floor beside it.
const CHECKS: &[Frame] = &[
    timing(500, 0, true, false),
    timing(300, 0, true, true),
    timing(400, 1, true, false),
    timing(500, 1, true, false),
    timing(300, 1, true, false),
    timing(400, 2, true, false),
    timing(500, 2, true, false),
    timing(300, 2, true, true),
    timing(400, 3, true, false).eyes(Eyes::Blink),
    timing(500, 3, true, false),
    timing(300, 3, true, false),
    timing(400, 4, false, false),
    timing(800, 4, false, false),
    timing(100, 4, false, false).eyes(Eyes::Blink),
];

const fn watching(ms: u32, step: u8) -> Frame {
    f(ms)
        .look(1, 0)
        .mouth(Mouth::Flat)
        .scene(Scene::Screen(Screen::Output { step, cursor: step.is_multiple_of(2) }))
}
/// A command running: hands off the keys, it watches the output scroll.
const COMMAND: &[Frame] = &[
    watching(400, 0),
    watching(400, 1),
    watching(400, 2),
    watching(400, 3),
    watching(400, 4),
    watching(100, 5).eyes(Eyes::Blink),
    watching(400, 6),
    watching(400, 7),
];

const fn reading(ms: u32, line: u8) -> Frame {
    f(ms).look(1, 0).mouth(Mouth::Flat).scene(Scene::Held(Item::Page(line)))
}
/// Reading: a page held up, a line lit at a time as it reads down it.
const READING: &[Frame] =
    &[reading(800, 1), reading(800, 2), reading(800, 3), reading(100, 3).eyes(Eyes::Blink)];

const fn bar(ms: u32, filled: u8, passed: bool) -> Frame {
    f(ms).look(1, 0).mouth(Mouth::Flat).scene(Scene::Screen(Screen::Bar { filled, passed }))
}
/// The shin watches the test bar fill, turn green and reset.
const TESTING: &[Frame] = &[
    bar(500, 0, false),
    bar(500, 1, false),
    bar(500, 2, false),
    bar(500, 3, false),
    bar(500, 4, true),
    bar(300, 0, false),
];

const fn sweep(ms: u32, dx: i16) -> Frame {
    f(ms).look(1, 0).mouth(Mouth::Hmm).scene(Scene::Held(Item::Lens(dx)))
}
/// Searching: a magnifier held out, swept a pixel to and fro.
const SEARCHING: &[Frame] =
    &[sweep(600, 0), sweep(600, 1), sweep(100, 1).eyes(Eyes::Blink), sweep(600, 0), sweep(600, 0)];

/// Handing work to a helper: a note held out over its head, let go, and
/// the helper starts typing.
const DELEGATING: &[Frame] = &[
    f(700).look(1, 0).mouth(Mouth::Flat).scene(Scene::Helper {
        t: 0,
        typing: false,
        note: Some(1),
    }),
    f(400).look(1, 0).scene(Scene::Helper { t: 0, typing: false, note: Some(0) }),
    f(300).eyes(Eyes::Happy).scene(Scene::Helper { t: 1, typing: true, note: None }),
    f(300).eyes(Eyes::Happy).scene(Scene::Helper { t: 2, typing: true, note: None }),
    helping(300, 3),
    helping(400, 4),
];

/// Done a long while: heavy eyes close, the head nods, the eyes come half
/// open, and it nods off again. No z: a z is a parked seat's.
const DOZING: &[Frame] = &[
    f(2200).eyes(Eyes::Lid).mouth(Mouth::Flat),
    f(1600).eyes(Eyes::Closed).mouth(Mouth::Flat),
    f(1800).eyes(Eyes::Closed).mouth(Mouth::Flat).tilt(1),
    f(1400).eyes(Eyes::Lid).mouth(Mouth::Flat),
    f(2400).eyes(Eyes::Closed).mouth(Mouth::Flat).tilt(1),
    f(900).eyes(Eyes::Lid).mouth(Mouth::Flat),
];

/// Half asleep, the cheeks not yet showing: the waking shin's first poses.
const fn drowsy(ms: u32, eyes: Eyes, mouth: Mouth) -> Frame {
    Frame { blush: false, ..f(ms).eyes(eyes).mouth(mouth) }
}
/// The shin just hatched (T-1252), as the intro's wakes: asleep, heavy,
/// shut again, awake at once, then a look at each neighbour.
const WAKING: &[Frame] = &[
    drowsy(800, Eyes::Closed, Mouth::None),
    drowsy(500, Eyes::Lid, Mouth::Flat),
    drowsy(300, Eyes::Closed, Mouth::Flat),
    Frame { blush: false, ..alarmed(500).lift() },
    BLINK,
    plain(600).look(-1, 0),
    plain(200),
    plain(600).look(1, 0),
    BLINK,
];
/// The launch over and the agent at its box (T-1156): the intro's smile,
/// wave and happy hop with its sparkle.
const READY: &[Frame] = &[
    f(300).mouth(Mouth::Grin).wave(),
    f(200).mouth(Mouth::Grin),
    f(200).mouth(Mouth::Grin),
    f(300).mouth(Mouth::Grin).wave(),
    f(400).mouth(Mouth::Grin),
    f(200).eyes(Eyes::Happy).mouth(Mouth::Grin).lift().props(&[Prop::Sparkle(0)]),
    f(200).eyes(Eyes::Happy).mouth(Mouth::Grin).props(&[Prop::Sparkle(1)]),
    f(200).eyes(Eyes::Happy).mouth(Mouth::Grin).lift().props(&[Prop::Sparkle(0)]),
    f(700).eyes(Eyes::Happy).mouth(Mouth::Grin).props(&[Prop::Sparkle(1)]),
    f(500).eyes(Eyes::Happy),
];

// -- the egg (T-1252) -----------------------------------------------------------

/// The egg the shin hatches from on a ticket with no agent yet, on the
/// small body's own rows and centred on its twelve columns, so its stage
/// is the shin's to the cell. Speckles are the shell's darker pixels.
const EGG: &[&str] = &[
    "...####...",
    "..######..",
    ".##s#####.",
    ".######s#.",
    "##########",
    "##########",
    "######s###",
    "##########",
    ".###s####.",
    "..######..",
];
/// The small egg where it is drawn in whole cells (T-2165), four rows of
/// them: these are the rows they are drawn from, repeated.
const SQUAT_EGG: &[&str] = &[
    "...######...",
    "...######...",
    "...######...",
    ".#######s##.",
    ".##########.",
    "############",
    "###s########",
    ".##########.",
    ".##########.",
    ".##########.",
];
/// The larger shin's egg (T-1575), on its sixteen rows and centred on its
/// twenty columns.
const BIG_EGG: &[&str] = &[
    "......####......",
    "....########....",
    "...##########...",
    "..###s########..",
    "..############..",
    ".##########s###.",
    ".##############.",
    "################",
    "#####s##########",
    "################",
    "################",
    "############s###",
    "################",
    ".##############.",
    "..############..",
    "....########....",
];

/// One size's egg: its pixels, its left column on the body, and the row the
/// crack zigzags down from (it runs over that row and the next).
struct Egg {
    rows: &'static [&'static str],
    x: i16,
    crack: i16,
}

impl Egg {
    /// The egg as `squat` draws it.
    fn squat(size: Size) -> Option<&'static Egg> {
        const SMALL: Egg = Egg { rows: SQUAT_EGG, x: 0, crack: 4 };
        if size == Size::Small {
            Some(&SMALL)
        } else {
            Egg::of(size)
        }
    }

    fn of(size: Size) -> Option<&'static Egg> {
        const SMALL: Egg = Egg { rows: EGG, x: 1, crack: 4 };
        const MEDIUM: Egg = Egg { rows: BIG_EGG, x: 2, crack: 6 };
        match size {
            Size::Small => Some(&SMALL),
            Size::Medium => Some(&MEDIUM),
            Size::Large => None,
        }
    }

    fn w(&self) -> i16 {
        self.rows[0].len() as i16
    }

    /// The crack's row in column `x`: the top piece above it and the bottom
    /// piece below.
    fn crack_row(&self, x: i16) -> i16 {
        self.crack + i16::from(x % 2 == 0)
    }
}

/// What the egg is in a beat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EggBeat {
    /// Whole: its top half rocked `rock` pixels, up a pixel or not, and
    /// the crack open across `crack` of its columns (from the middle out).
    Whole { rock: i16, lift: bool, crack: i16 },
    /// Hatched: the shin, asleep, with the top piece moved by `top` or gone
    /// and the bottom piece dropped by `bottom` or gone.
    Hatched { top: Option<(i16, i16)>, bottom: Option<i16>, lift: bool },
}
const fn whole(ms: u32, rock: i16, lift: bool, crack: i16) -> (u32, EggBeat) {
    (ms, EggBeat::Whole { rock, lift, crack })
}
/// A breath, a long hold, a rock to and fro, a hold: the egg while the
/// worktree is made and its init script runs.
const ROCKING: &[(u32, EggBeat)] = &[
    whole(1200, 0, false, 0),
    whole(200, 0, true, 0),
    whole(200, 0, false, 0),
    whole(900, 0, false, 0),
    whole(100, 1, false, 0),
    whole(100, -1, false, 0),
    whole(100, 1, false, 0),
    whole(100, -1, false, 0),
    whole(100, 0, false, 0),
    whole(600, 0, false, 0),
];
/// The hatch as the agent starts: the crack runs out from the middle, the
/// egg rocks once, the top flies off, the shin sits asleep in the bottom
/// half, hops out of it; then `WAKING`.
const HATCH: &[(u32, EggBeat)] = &[
    whole(300, 0, false, 0),
    whole(300, 0, false, 4),
    whole(200, 0, false, 10),
    whole(100, 1, false, 10),
    whole(100, -1, false, 10),
    whole(200, 0, false, 10),
    (100, EggBeat::Hatched { top: Some((-1, -2)), bottom: Some(0), lift: false }),
    (200, EggBeat::Hatched { top: Some((-2, -5)), bottom: Some(0), lift: false }),
    (700, EggBeat::Hatched { top: None, bottom: Some(0), lift: false }),
    (100, EggBeat::Hatched { top: None, bottom: Some(2), lift: true }),
    (200, EggBeat::Hatched { top: None, bottom: None, lift: false }),
];
fn shell_ms(beats: &[(u32, EggBeat)]) -> u64 {
    beats.iter().map(|b| u64::from(b.0)).sum()
}
/// The egg's beat `ms` into `anim` at `size`, or `None` where the shin's
/// own poses play: past the hatch, in every other animation, and at a size
/// with no egg (the large one, which never hatches).
fn egg_beat(size: Size, anim: Anim, ms: u64) -> Option<EggBeat> {
    Egg::of(size)?;
    let (beats, mut t) = match anim {
        Anim::Egg => return Some(EggBeat::Whole { rock: 0, lift: false, crack: 0 }),
        Anim::Rocking => (ROCKING, ms % shell_ms(ROCKING)),
        Anim::Waking if ms < shell_ms(HATCH) => (HATCH, ms),
        _ => return None,
    };
    for b in beats {
        if t < u64::from(b.0) {
            crate::frame_clock::after_ms(u64::from(b.0) - t);
            return Some(b.1);
        }
        t -= u64::from(b.0);
    }
    None
}
/// How far into `anim` the shin's poses start: past the hatch on a waking
/// shin with an egg, at once everywhere else.
fn poses_from(size: Size, anim: Anim) -> u64 {
    if Egg::of(size).is_some() && anim == Anim::Waking {
        shell_ms(HATCH)
    } else {
        0
    }
}
/// Where the shell's pieces stand, as one grid two rows taller than the
/// body (its first two rows are above it): `Some(true)` a speckle.
struct Shards {
    w: i16,
    rise: i16,
    px: Vec<Option<bool>>,
}

impl Shards {
    fn new(w: i16, h: i16, rise: i16) -> Shards {
        Shards { w, rise, px: vec![None; (w * (h + rise)) as usize] }
    }

    fn get(&self, x: i16, y: i16) -> Option<bool> {
        let i = (y + self.rise) * self.w + x;
        (x >= 0 && x < self.w && i >= 0)
            .then(|| self.px.get(i as usize).copied().flatten())
            .flatten()
    }

    /// The egg's pixels `keep` picks, moved by `(dx, dy)`.
    fn place(&mut self, egg: &Egg, keep: &dyn Fn(i16, i16) -> bool, (dx, dy): (i16, i16)) {
        for (y, row) in egg.rows.iter().enumerate() {
            for (x, c) in row.bytes().enumerate() {
                let (x, y) = (x as i16, y as i16);
                let (sx, sy) = (x + egg.x + dx, y + dy);
                if c == b'.' || !keep(x, y) || sx < 0 || sx >= self.w || sy < -self.rise {
                    continue;
                }
                if let Some(slot) = self.px.get_mut(((sy + self.rise) * self.w + sx) as usize) {
                    *slot = Some(c == b's');
                }
            }
        }
    }

    /// Every piece lit as one: the top and left edges catch the light, the
    /// bottom and right edges and the speckles fall into shade.
    fn ink(&self, put: &mut dyn FnMut(i16, i16, Role)) {
        let solid = |x: i16, y: i16| self.get(x, y).is_some();
        let h = self.px.len() as i16 / self.w - self.rise;
        for y in -self.rise..h {
            for x in 0..self.w {
                let Some(speck) = self.get(x, y) else { continue };
                let role = if !solid(x, y + 1) || !solid(x + 1, y) || speck {
                    Role::ShellShade
                } else if !solid(x, y - 1) || !solid(x - 1, y) {
                    Role::ShellHi
                } else {
                    Role::Shell
                };
                put(x, y, role);
            }
        }
    }
}

/// The egg's stage in a beat: the shin's own stage, the hatched shin
/// composed under what is left of the shell.
fn egg_stage(size: Size, beat: EggBeat, ink: &CreatureInk, block_gaps: bool) -> Stage {
    let b = Body::get(size);
    let (w, h) = (b.w, b.h);
    // Two pixel rows above the body, the stage's `ABOVE` row, for a lift
    // and the top piece as it flies.
    let rise = 2 * ABOVE as i16;
    let mut px: Vec<Option<Role>> = vec![None; (w * (h + rise)) as usize];
    let mut put = |x: i16, y: i16, role: Role| {
        if x >= 0 && x < w && y >= -rise && y < h {
            px[((y + rise) * w + x) as usize] = Some(role);
        }
    };
    let mut shards = Shards::new(w, h, rise);
    let egg = if block_gaps { Egg::squat(size) } else { Egg::of(size) };
    let Some(egg) = egg else { unreachable!("egg_beat: a size with an egg") };
    // In whole cells the crack is written on the shell, as a face is on the
    // shin, and a lift of one pixel is not drawn.
    let mut written = Vec::new();
    match beat {
        EggBeat::Whole { rock, lift, crack } => {
            let dy = -i16::from(lift && !block_gaps);
            // The beats count the crack on the small egg's ten columns.
            let crack = crack * egg.w() / 10;
            let mid = egg.w() / 2;
            let (from, to) = (mid - crack / 2, mid - 1 + (crack + 1) / 2);
            let open =
                |x: i16, y: i16| !block_gaps && y == egg.crack_row(x) && (from..=to).contains(&x);
            if block_gaps {
                let write = |x: i16, y: i16, ch, role| {
                    let rock = if y <= egg.crack { rock } else { 0 };
                    Stroke { x: x + egg.x + rock, y: y + rise, ch, role }
                };
                for (y, row) in (0..).zip(egg.rows) {
                    let specks = (0..).zip(row.bytes()).filter(|(_, c)| *c == b's');
                    written.extend(specks.map(|(x, _)| write(x, y, '•', Role::Dim)));
                }
                if crack > 0 {
                    let zigzag = |x: i16| if x % 2 == 0 { '/' } else { '\\' };
                    let row = egg.crack - 1;
                    written.extend((from..=to).map(|x| write(x, row, zigzag(x), Role::Dim)));
                }
            }
            shards.place(egg, &|x, y| y <= egg.crack && !open(x, y), (rock, dy));
            shards.place(egg, &|x, y| y > egg.crack && !open(x, y), (0, dy));
        }
        EggBeat::Hatched { top, bottom, lift } => {
            let asleep = drowsy(100, Eyes::Closed, Mouth::None);
            let lift = lift && !block_gaps;
            let (pic, face) = figure(size, &Frame { lift, ..asleep }, block_gaps);
            written.extend(face.into_iter().map(|s| Stroke { y: s.y + rise, ..s }));
            for y in -rise..h {
                for x in 0..w {
                    if let Some(role) = pic.at(x, y) {
                        put(x, y, role);
                    }
                }
            }
            // One row of cells has no room for the top to fly in: it is gone.
            if let Some(off) = top.filter(|_| !block_gaps) {
                shards.place(egg, &|x, y| y < egg.crack_row(x), off);
            }
            if let Some(dy) = bottom {
                let below = |x, y| if block_gaps { y > egg.crack } else { y > egg.crack_row(x) };
                shards.place(egg, &below, (0, dy));
            }
        }
    }
    shards.ink(&mut put);
    let pic = Picture { w, h: h + rise, px, lift: false, marks: Vec::new() };
    // The shell is over the face behind it.
    let shown = |s: &Stroke| s.role == Role::Dim || !pic.at(s.x, s.y).is_some_and(Role::shell);
    written.retain(shown);
    let mut st = if block_gaps { squat_stage(size, &pic, ink, &written) } else { stage(&pic, ink) };
    // The picture held the stage's `ABOVE` row as pixels: drop the empty
    // row `stage` put over it, so the stage is the shin's to the cell.
    st.cells.drain(..st.cols as usize);
    st.rows -= 1;
    st.body = w as u16;
    st
}
/// How long the launch's last act plays before the shin settles (T-1156).
pub(crate) fn ready_ms() -> u64 {
    READY.iter().map(|f| u64::from(f.ms)).sum()
}

/// What the creature acts out: the empty seat's invitation, or a session's
/// state as the rail names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Anim {
    Seat,
    Spawning,
    Idle,
    Thinking,
    Working,
    NeedsYou,
    Done,
    Monitoring,
    Interrupted,
    Sleeping,
    Throttled,
    Failed,
    Exited,
    Unknown,
    /// The rail's egg on a ticket with no agent yet (T-1252), still.
    Egg,
    /// The egg rocking while the agent's worktree is made and its init
    /// script runs: a breath, a hold, now and then a rock to and fro.
    Rocking,
    /// The shin hatching as the agent starts: the egg cracks and its top
    /// flies off, then asleep, half awake, awake, a look round; then `IDLE`.
    Waking,
    /// The agent ready, the launch over: a smile, a wave, the happy hop;
    /// then `IDLE`.
    Ready,
    /// T-1467: a compaction in flight.
    Compacting,
    /// Needs-you, by what it needs: a question or a form, a plan to
    /// approve, a sign-in or a secret, words that never reached the agent.
    Asking,
    Plan,
    SignIn,
    Unsent,
    /// The lead parked while its helpers work.
    Helpers,
    /// A turn over, its end-of-turn checks still running.
    Checks,
    /// A command running: the person's own `!`, or the agent's step.
    Command,
    /// Working, by the kind of step (`StepKind`).
    Reading,
    Searching,
    Testing,
    Delegating,
    /// Done a long while (`DOZE_AFTER_MS`).
    Dozing,
}

impl Anim {
    #[cfg(test)]
    pub(crate) const ALL: [Anim; 31] = [
        Anim::Seat,
        Anim::Spawning,
        Anim::Idle,
        Anim::Thinking,
        Anim::Working,
        Anim::NeedsYou,
        Anim::Done,
        Anim::Monitoring,
        Anim::Interrupted,
        Anim::Sleeping,
        Anim::Throttled,
        Anim::Failed,
        Anim::Exited,
        Anim::Unknown,
        Anim::Egg,
        Anim::Rocking,
        Anim::Waking,
        Anim::Ready,
        Anim::Compacting,
        Anim::Asking,
        Anim::Plan,
        Anim::SignIn,
        Anim::Unsent,
        Anim::Helpers,
        Anim::Checks,
        Anim::Command,
        Anim::Reading,
        Anim::Searching,
        Anim::Testing,
        Anim::Delegating,
        Anim::Dozing,
    ];

    /// A session's animation. Exhaustive: a new state does not compile until
    /// someone decides what the creature does in it. `thinking` is the peek's
    /// word for a turn with no tool in flight.
    pub(crate) fn of(state: &SessionState, thinking: bool) -> Anim {
        match state {
            SessionState::Spawning => Anim::Spawning,
            SessionState::Running if thinking => Anim::Thinking,
            SessionState::Running => Anim::Working,
            SessionState::RequiresAction { reason } => match reason {
                Reason::Question | Reason::Elicitation => Anim::Asking,
                Reason::Plan => Anim::Plan,
                Reason::Auth | Reason::Secret => Anim::SignIn,
                Reason::Permission
                | Reason::QuotaResume
                | Reason::Trust
                | Reason::StartupModal
                | Reason::ResumeDialog => Anim::NeedsYou,
            },
            SessionState::Idle { stop_reason: StopReason::EndTurn } => Anim::Done,
            SessionState::Idle { stop_reason: StopReason::Background } => Anim::Helpers,
            SessionState::Idle { stop_reason: StopReason::Monitoring } => Anim::Monitoring,
            SessionState::Idle { stop_reason: StopReason::Interrupted } => Anim::Interrupted,
            SessionState::Idle { stop_reason: StopReason::Unknown } => Anim::Idle,
            SessionState::Sleeping => Anim::Sleeping,
            SessionState::Throttled => Anim::Throttled,
            SessionState::Failed { .. } | SessionState::Exited { reason: ExitReason::Crashed } => {
                Anim::Failed
            }
            SessionState::Exited { .. } => Anim::Exited,
            SessionState::Unknown { .. } => Anim::Unknown,
        }
    }

    /// The poses that wait on the person, and the only ones that wear
    /// `attn`.
    #[cfg(test)]
    pub(crate) fn needs_you(self) -> bool {
        matches!(self, Anim::NeedsYou | Anim::Asking | Anim::Plan | Anim::SignIn | Anim::Unsent)
    }

    /// A working agent's animation by its step's kind: typing at the
    /// laptop where the kind is unknown or an edit.
    pub(crate) fn of_step(step: Option<StepKind>) -> Anim {
        match step {
            Some(StepKind::Read) => Anim::Reading,
            Some(StepKind::Search) => Anim::Searching,
            Some(StepKind::Run) => Anim::Command,
            Some(StepKind::Test) => Anim::Testing,
            Some(StepKind::Delegate) => Anim::Delegating,
            None => Anim::Working,
        }
    }

    /// Where the old static mark stood: the invitation, and a session not
    /// yet spoken to. Mono's wordmark keeps exactly that reach.
    pub(crate) fn unspoken(self) -> bool {
        matches!(self, Anim::Seat | Anim::Spawning | Anim::Idle)
    }

    /// Frames played once from the moment the animation starts, then a
    /// cycle that repeats for as long as it lasts.
    fn timeline(self, size: Size) -> (&'static [Frame], &'static [Frame]) {
        match self {
            Anim::Seat => (&[], SEAT),
            Anim::Spawning => (SPAWNING, IDLE),
            Anim::Idle => (&[], IDLE),
            Anim::Thinking => (&[], THINKING),
            Anim::Working => (&[], working(size)),
            Anim::NeedsYou => (&[], NEEDS_YOU),
            Anim::Done => (DONE, CONTENT),
            Anim::Monitoring => (&[], MONITORING),
            Anim::Interrupted => (INTERRUPTED, LOOKING),
            Anim::Sleeping => (&[], SLEEPING),
            Anim::Throttled => (&[], THROTTLED),
            Anim::Failed => (&[], FAILED),
            Anim::Exited => (&[], EXITED),
            Anim::Unknown => (&[], UNKNOWN),
            // The egg's beats are pixels, not poses (`egg_beat`); the cycle
            // here is what a size with no egg plays.
            Anim::Egg | Anim::Rocking => (&[], IDLE),
            Anim::Waking => (WAKING, IDLE),
            Anim::Ready => (READY, IDLE),
            Anim::Compacting => (SHRINKING, COMPACTING),
            Anim::Asking => (&[], ASKING),
            Anim::Plan => (&[], PLAN),
            Anim::SignIn => (&[], SIGN_IN),
            Anim::Unsent => (&[], UNSENT),
            Anim::Helpers => (&[], HELPERS),
            Anim::Checks => (&[], CHECKS),
            Anim::Command => (&[], COMMAND),
            Anim::Reading => (&[], READING),
            Anim::Searching => (&[], SEARCHING),
            Anim::Testing => (&[], TESTING),
            Anim::Delegating => (&[], DELEGATING),
            Anim::Dozing => (&[], DOZING),
        }
    }
}

/// The frames `anim` repeats at `size` once its own intro has played, each
/// with how long it holds.
#[cfg(test)]
pub(crate) fn cycle(size: Size, anim: Anim) -> Vec<(Frame, u64)> {
    anim.timeline(size).1.iter().map(|f| (*f, u64::from(f.ms))).collect()
}

/// The pose `ms` into `anim` at `size`.
pub(crate) fn frame_at(size: Size, anim: Anim, ms: u64) -> &'static Frame {
    let (intro, cycle) = anim.timeline(size);
    let total = |frames: &[Frame]| frames.iter().map(|f| u64::from(f.ms)).sum::<u64>();
    let intro_ms = total(intro);
    let (frames, mut t) =
        if ms < intro_ms { (intro, ms) } else { (cycle, (ms - intro_ms) % total(cycle).max(1)) };
    for fr in frames {
        if t < u64::from(fr.ms) {
            if ms < intro_ms || frames.len() > 1 {
                crate::frame_clock::after_ms(u64::from(fr.ms) - t);
            }
            return fr;
        }
        t -= u64::from(fr.ms);
    }
    &frames[0]
}

// -- composing ----------------------------------------------------------------

/// What a pixel or a mark is, before a theme says what colour that is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Hi,
    Body,
    Shade,
    Deep,
    Eye,
    Glint,
    Blush,
    Dim,
    Drop,
    Calm,
    Attn,
    Err,
    /// The laptop: its frame, its dark screen, and the diff on it.
    Bezel,
    Screen,
    Code,
    Add,
    /// The crown's tint on the stems (T-1186), lit as the body is: the
    /// lit edge, the face, the shaded edge.
    CrownHi,
    Crown,
    CrownDeep,
    /// Every stem pixel in the crown, as its lightning leaves the shin; the
    /// cheeks and the sparks of a jolt (T-1575).
    CrownFlash,
    /// The body as a bolt strikes it (T-1575): the bolt's white, and its
    /// shaded edge.
    Zap,
    ZapShade,
    /// The egg's shell (T-1252): its lit edge, its face, its shaded edge
    /// and speckles.
    ShellHi,
    Shell,
    ShellShade,
}

impl Role {
    /// The body's own four values, which `light` gives a solid pixel.
    fn lit_body(self) -> bool {
        matches!(self, Role::Hi | Role::Body | Role::Shade | Role::Deep)
    }

    fn shell(self) -> bool {
        matches!(self, Role::ShellHi | Role::Shell | Role::ShellShade)
    }

    /// A line or a dot on a prop's surface, not a surface of its own.
    fn written(self) -> bool {
        matches!(self, Role::Eye | Role::Glint | Role::Dim | Role::Calm | Role::Code | Role::Add)
    }

    /// The crown's own inks on the stems.
    fn crowned(self) -> bool {
        matches!(self, Role::CrownHi | Role::Crown | Role::CrownDeep | Role::CrownFlash)
    }

    pub(crate) fn ink(self, ink: &CreatureInk) -> Color {
        match self {
            Role::Hi => ink.hi,
            Role::Body => ink.body,
            Role::Shade => ink.shade,
            Role::Deep => ink.deep,
            Role::Eye => ink.eye,
            Role::Glint => ink.glint,
            Role::Blush => ink.blush,
            Role::Dim => ink.dim,
            Role::Drop => ink.drop,
            Role::Calm => ink.calm,
            Role::Attn => ink.attn,
            Role::Err => ink.err,
            Role::Bezel => ink.bezel,
            Role::Screen => ink.screen,
            Role::Code => ink.code,
            Role::Add => ink.add,
            Role::CrownHi => ink.crown.map_or(ink.hi, |c| c.lit),
            Role::Crown => ink.crown.map_or(ink.body, |c| c.tint),
            Role::CrownDeep => ink.crown.map_or(ink.shade, |c| c.shade),
            Role::CrownFlash => ink.crown.map_or(ink.glint, |c| c.flash),
            Role::Zap => ink.crown.map_or(ink.glint, |c| c.flash),
            Role::ZapShade => ink.crown.map_or(ink.hi, |c| c.lit),
            Role::ShellHi => ink.shell.lit,
            Role::Shell => ink.shell.face,
            Role::ShellShade => ink.shell.shade,
        }
    }
}

/// A text glyph beside the body, at a cell relative to the body's top-left
/// cell (negative is above or left of it).
#[derive(Debug, Clone, Copy)]
struct Mark {
    col: i16,
    row: i16,
    ch: char,
    role: Role,
    bold: bool,
}

/// One frame, composed: every pixel's role, and the marks.
pub(crate) struct Picture {
    pub(crate) w: i16,
    pub(crate) h: i16,
    px: Vec<Option<Role>>,
    lift: bool,
    marks: Vec<Mark>,
}

impl Picture {
    /// The role at screen pixel (x, y), the lift applied.
    pub(crate) fn at(&self, x: i16, y: i16) -> Option<Role> {
        let y = y + i16::from(self.lift);
        (x >= 0 && y >= 0 && x < self.w && y < self.h)
            .then(|| self.px[(y * self.w + x) as usize])
            .flatten()
    }
}

/// The room a frame's prop asks for beside the body, when it has one that
/// fits this size.
fn scene_pad(size: Size, fr: &Frame) -> Option<i16> {
    match fr.scene? {
        Scene::Laptop { .. } | Scene::Screen(_) => laptop(size).map(|l| l.pad),
        Scene::Cloud(_) => cloud(size).map(|c| c.pad),
        scene => {
            // As wide as its rightmost pixel, against this size's side.
            let mut right = 0;
            draw_prop(size, scene, &mut |x, _, _| right = right.max(x + 1));
            Some((right - Body::get(size).w).max(0))
        }
    }
}

/// A T-1467 prop beside the shin, in its own size's pixels (the larger
/// shin's were drawn for it in T-1575); the large one, which never acts,
/// draws none.
fn draw_prop(size: Size, scene: Scene, put: &mut impl FnMut(i16, i16, Role)) {
    match size {
        Size::Small => small_prop(scene, put),
        Size::Medium => medium_prop(scene, put),
        Size::Large => {}
    }
}

/// A prop in the small shin's pixels: its floor on row 9, its right side
/// at column 11.
fn small_prop(scene: Scene, put: &mut impl FnMut(i16, i16, Role)) {
    match scene {
        Scene::Held(item) => item.draw(put),
        Scene::Helper { t, typing, note } => {
            helper(put, t, typing);
            if let Some(held) = note {
                // A note three pixels square over the helper's head: held
                // out in the hand, then let go a pixel on, to the helper.
                let x = if held > 0 { 14 } else { 15 };
                fill(put, x..=x + 2, 2..=4, Role::Shell);
                put(x + 1, 3, Role::Dim);
                if held > 0 {
                    hand(put, 12, 3);
                }
            }
        }
        Scene::Hourglass { n, falling, tap } => hourglass(put, n, falling, tap),
        Scene::Laptop { .. } | Scene::Cloud(_) | Scene::Screen(_) => {}
    }
}

/// Rim light over a grid's `Body` pixels: top and left edges catch it, the
/// right edge falls away, and an underside below row `top` (the arms are
/// above it) sits in the deepest shade.
pub(crate) fn light(grid: &[Option<Role>], w: i16, h: i16, top: i16) -> Vec<Option<Role>> {
    let solid =
        |x: i16, y: i16| x >= 0 && y >= 0 && x < w && y < h && grid[(y * w + x) as usize].is_some();
    let mut px = grid.to_vec();
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            if grid[i] != Some(Role::Body) {
                continue;
            }
            px[i] = Some(if !solid(x, y + 1) {
                if y >= top {
                    Role::Deep
                } else {
                    Role::Shade
                }
            } else if !solid(x, y - 1) || !solid(x - 1, y) {
                Role::Hi
            } else if !solid(x + 1, y) {
                Role::Shade
            } else {
                Role::Body
            });
        }
    }
    px
}

/// Move the pixels of `rows` whose column passes `cols` by `dx`.
fn shift(
    grid: &mut [Option<Role>],
    w: i16,
    rows: RangeInclusive<i16>,
    cols: impl Fn(i16) -> bool,
    dx: i16,
) {
    for y in rows {
        let row = &mut grid[(y * w) as usize..((y + 1) * w) as usize];
        let old = row.to_vec();
        for x in (0..w).filter(|&x| cols(x)) {
            row[x as usize] = None;
        }
        for x in (0..w).filter(|&x| cols(x) && old[x as usize].is_some()) {
            if (0..w).contains(&(x + dx)) {
                row[(x + dx) as usize] = old[x as usize];
            }
        }
    }
}

/// One frame, composed `pad` pixels wider than the body so a scene fits
/// beside it (`anim_pad`: every frame of an animation gets its widest).
pub(crate) fn compose(size: Size, fr: &Frame, pad: i16) -> Picture {
    compose_crowned(size, fr, pad, Gild::default())
}

/// `compose` with the crown's tint over the stems' top `gild.rows` rows
/// (T-1186), before the props and the scene: the status light still lights
/// over it, and a cloud or a laptop beside the shin keeps its own inks.
fn compose_crowned(size: Size, fr: &Frame, pad: i16, gild: Gild) -> Picture {
    compose_jolted(size, fr, pad, gild, Jolt::default())
}

/// `compose_crowned` with a bolt's jolt over it (T-1575).
fn compose_jolted(size: Size, fr: &Frame, pad: i16, gild: Gild, jolt: Jolt) -> Picture {
    if fr.shrink {
        return shrunk(size, fr, pad);
    }
    let b = Body::get(size);
    let (bw, h) = (b.w, b.h);
    let w = bw + pad;
    let idx = |x: i16, y: i16| (x >= 0 && y >= 0 && x < w && y < h).then(|| (y * w + x) as usize);
    let mut grid: Vec<Option<Role>> = vec![None; (w * h) as usize];
    for y in 0..h {
        for x in (0..bw).filter(|&x| b.solid(x, y)) {
            grid[(y * w + x) as usize] = Some(Role::Body);
        }
    }

    // The arms first, so the face is stamped on a body that stands still.
    let split = b.split;
    if fr.wave != 0 {
        shift(&mut grid, w, 0..=b.top / 2, |x| x >= split, fr.wave);
    }
    if fr.wig != 0 {
        shift(&mut grid, w, 0..=b.top / 4, |x| x < split, -fr.wig);
        shift(&mut grid, w, 0..=b.top / 4, |x| x >= split, fr.wig);
    }
    if fr.tilt != 0 {
        shift(&mut grid, w, 0..=b.top / 2, |_| true, fr.tilt);
    }
    if fr.squash {
        // Each arm row down one, over the body's first row.
        for y in (1..=b.top).rev() {
            let from = ((y - 1) * w) as usize;
            grid.copy_within(from..from + w as usize, (y * w) as usize);
        }
        grid[..w as usize].fill(None);
    }

    let stamp = |grid: &mut Vec<Option<Role>>, pat: &[&str], ax: i16, ay: i16| {
        for (dy, line) in pat.iter().enumerate() {
            for (dx, ch) in line.bytes().enumerate() {
                let role = match ch {
                    b'o' => Role::Eye,
                    b'*' => Role::Glint,
                    _ => continue,
                };
                if let Some(i) = idx(ax + dx as i16, ay + dy as i16) {
                    grid[i] = Some(role);
                }
            }
        }
    };
    for (k, &(x, y)) in b.eyes.iter().enumerate().filter(|_| !fr.bare) {
        let pat = if k == 0 { eye(size, fr.eyes) } else { right_eye(size, fr.eyes) };
        stamp(&mut grid, pat, x + fr.look.0, y + fr.look.1);
    }
    if !fr.bare {
        stamp(&mut grid, mouth(size, fr.mouth), b.mouth.0, b.mouth.1);
    }
    if fr.blush && !fr.bare {
        for &(x, y) in &b.blush {
            for i in (0..size.blush_w()).filter_map(|dx| idx(x + dx, y)) {
                if grid[i] == Some(Role::Body) {
                    grid[i] = Some(if jolt.spark { Role::CrownFlash } else { Role::Blush });
                }
            }
        }
    }

    let mut px = light(&grid, w, h, b.top);
    for cell in px.iter_mut().take((gild.rows.min(b.top) * w) as usize) {
        *cell = match *cell {
            Some(r) if gild.flash && r.lit_body() => Some(Role::CrownFlash),
            Some(Role::Hi) => Some(Role::CrownHi),
            Some(Role::Body) => Some(Role::Crown),
            Some(Role::Shade | Role::Deep) => Some(Role::CrownDeep),
            other => other,
        };
    }
    if jolt.zap {
        for cell in px.iter_mut() {
            *cell = match *cell {
                Some(Role::Shade | Role::Deep | Role::CrownDeep) => Some(Role::ZapShade),
                Some(r) if r.lit_body() || r.crowned() || r == Role::Blush => Some(Role::Zap),
                other => other,
            };
        }
    }
    if jolt.jit != 0 {
        shift(&mut px, w, 0..=h - 1, |_| true, jolt.jit);
    }

    let mut marks = Vec::new();
    let mut mark = |(col, row): (i16, i16), ch: char, role: Role| {
        marks.push(Mark { col, row, ch, role, bold: role == Role::Attn });
    };
    // Marks stand around the body itself, not around its scene.
    let zz = [(bw - 1, 1), (bw, 0), (bw + 1, -1)];
    let sparkle = [[(-1, 3), (bw, 1)], [(-1, 1), (bw, 3)]];
    let stars = [(bw / 5, -1), (2 * bw / 5, -1), (3 * bw / 5, -1), (4 * bw / 5, -1)];
    for &p in fr.props {
        match p {
            Prop::Ask => mark((bw / 2, -1), '?', Role::Dim),
            Prop::Bang => mark((bw - 1, 0), '!', Role::Attn),
            Prop::Z(i) => mark(zz[i.min(2)], 'z', Role::Dim),
            Prop::BigZ(i) => mark(zz[i.min(2)], 'Z', Role::Dim),
            Prop::Sparkle(i) => {
                for at in sparkle[i.min(1)] {
                    mark(at, if i == 0 { '✦' } else { '✧' }, Role::Calm);
                }
            }
            Prop::Star(i) => mark(stars[i.min(3)], '✶', Role::Err),
            Prop::Light => {
                if let Some(i) = b.light.and_then(|(x, y)| idx(x, y)) {
                    px[i] = Some(Role::Calm);
                }
            }
            Prop::Drop(i) => {
                let at = b.drops.get(i).or(b.drops.last()).and_then(|&(x, y)| idx(x, y));
                if let Some(i) = at.filter(|&i| px[i].is_none()) {
                    px[i] = Some(Role::Drop);
                }
            }
        }
    }
    // The bolt's sparks beside the cheeks, and its smoke over the stems.
    if jolt.crackle > 0 {
        let row = b.blush.first().map_or(b.h / 4, |&(_, y)| y / 2);
        let (l, r) = if jolt.crackle == 1 { ('⠢', '⠔') } else { ('⠔', '⠢') };
        mark((-1, row), l, Role::CrownFlash);
        mark((bw, row), r, Role::CrownFlash);
        if jolt.crackle == 2 {
            mark((-1, row - 1), '⠂', Role::Crown);
            mark((bw, row + 1), '⠐', Role::Crown);
        }
    }
    if jolt.puff > 0 {
        let col = bw / 2 + if jolt.puff == 1 { -1 } else { 1 };
        mark((col, -1), '∽', Role::Dim);
        if jolt.puff == 2 {
            mark((col - 3, -1), '~', Role::Dim);
        }
    }
    // The crown landing: a sparkle either side of its head, in its tint.
    if gild.cheer {
        mark((-1, -1), '✦', Role::CrownHi);
        mark((bw, -1), '✦', Role::CrownHi);
    }
    // The scene last, over everything: the hand rests in front of the body.
    // A squat body is a flat face to its edge, so there a scene is beside it.
    let from = if fr.bare { bw } else { 0 };
    let mut put = |x: i16, y: i16, role: Role| {
        if let Some(i) = idx(x, y).filter(|_| x >= from) {
            px[i] = Some(role);
        }
    };
    match fr.scene {
        Some(Scene::Laptop { line, chars, press }) => {
            if let Some(l) = laptop(size) {
                l.draw(line as usize, i16::from(chars), press, !jolt.on, &mut put);
            }
        }
        Some(Scene::Cloud(dots)) => {
            if let Some(c) = cloud(size) {
                c.draw(dots as usize, &mut put);
            }
        }
        Some(Scene::Screen(screen)) => screen.draw(size, &mut put),
        Some(Scene::Held(item)) if fr.bare && squat_item(size, item, &mut put) => {}
        Some(scene) => draw_prop(size, scene, &mut put),
        None => {}
    }
    Picture { w, h, px, lift: fr.lift, marks }
}

/// The smallest shin, for the small one's shrink: three stems over two eyes.
const TINY: [&str; 5] = ["#.#.#", "#####", "#o#o#", "#####", ".###."];

/// A frame drawn a size smaller (T-1575), centred on the body's columns and
/// standing on its floor, in a picture the body's own size: the stage does
/// not move. Its face is the frame's; the crown, the props and the scene
/// stay off until it grows back.
fn shrunk(size: Size, fr: &Frame, pad: i16) -> Picture {
    let b = Body::get(size);
    let (w, h) = (b.w + pad, b.h);
    let grown = Frame { shrink: false, lift: false, props: &[], scene: None, ..*fr };
    let sub = match size {
        Size::Large => compose(Size::Medium, &grown, 0),
        Size::Medium => compose(Size::Small, &grown, 0),
        Size::Small => {
            let (tw, th) = (TINY[0].len() as i16, TINY.len() as i16);
            let shut = matches!(fr.eyes, Eyes::Blink | Eyes::Closed | Eyes::Happy | Eyes::Squeeze);
            let grid: Vec<Option<Role>> = TINY
                .iter()
                .flat_map(|r| r.bytes())
                .map(|c| match c {
                    b'.' => None,
                    b'o' if !shut && !fr.bare => Some(Role::Eye),
                    _ => Some(Role::Body),
                })
                .collect();
            let mut px = light(&grid, tw, th, 1);
            for (p, g) in px.iter_mut().zip(&grid) {
                if *g == Some(Role::Eye) {
                    *p = Some(Role::Eye);
                }
            }
            Picture { w: tw, h: th, px, lift: false, marks: Vec::new() }
        }
    };
    // Squat, the tiniest shin is its stems over its eyes, and its feet go.
    let sunk = i16::from(fr.bare && size == Size::Small);
    let (ox, oy) = ((b.w - sub.w) / 2, h - sub.h + sunk);
    let mut px = vec![None; (w * h) as usize];
    for y in 0..sub.h - sunk {
        for x in 0..sub.w {
            if let Some(role) = sub.px[(y * sub.w + x) as usize] {
                px[((y + oy) * w + x + ox) as usize] = Some(role);
            }
        }
    }
    Picture { w, h, px, lift: fr.lift, marks: Vec::new() }
}

// -- the scenes -----------------------------------------------------------------

/// The laptop beside a body, open and facing the reader: its screen's bezel,
/// the deck in front of it, the hand's two poses, the key a press lights,
/// the columns it adds to the stage, and the code its screen shows: lines
/// as (indent, length), typed in turn and scrolled up `rows` at a time on
/// every other row of the screen, the last one wrapping to the first.
struct Laptop {
    screen: (i16, i16, i16, i16),
    deck: &'static [(i16, i16, i16, Role)],
    up: &'static [(i16, i16, Role)],
    down: &'static [(i16, i16, Role)],
    key: (i16, i16),
    pad: i16,
    rows: usize,
    code: &'static [(i16, i16)],
}

const SMALL_LAPTOP: Laptop = Laptop {
    screen: (13, 2, 18, 7),
    deck: &[(12, 19, 8, Role::Bezel), (11, 20, 9, Role::Deep)],
    up: &[(12, 6, Role::Hi), (13, 6, Role::Hi), (12, 7, Role::Body), (13, 7, Role::Shade)],
    down: &[(12, 7, Role::Hi), (13, 7, Role::Hi), (12, 8, Role::Body), (13, 8, Role::Shade)],
    key: (14, 8),
    pad: 9,
    rows: 2,
    code: &[(0, 3), (1, 2), (1, 1)],
};

/// Tight against the body (T-1575), its hand on the body's edge, so the
/// stage fits the wide rail's 34 columns.
const MEDIUM_LAPTOP: Laptop = Laptop {
    screen: (21, 5, 27, 12),
    deck: &[(20, 27, 13, Role::Bezel), (19, 27, 14, Role::Deep)],
    up: &[
        (19, 11, Role::Hi),
        (20, 11, Role::Hi),
        (21, 11, Role::Hi),
        (19, 12, Role::Body),
        (20, 12, Role::Body),
        (21, 12, Role::Shade),
    ],
    down: &[
        (19, 12, Role::Hi),
        (20, 12, Role::Hi),
        (21, 12, Role::Hi),
        (19, 13, Role::Body),
        (20, 13, Role::Body),
        (21, 13, Role::Shade),
    ],
    key: (22, 13),
    pad: 8,
    rows: 3,
    code: &[(0, 4), (1, 3), (1, 2)],
};

fn laptop(size: Size) -> Option<&'static Laptop> {
    match size {
        Size::Small => Some(&SMALL_LAPTOP),
        Size::Medium => Some(&MEDIUM_LAPTOP),
        Size::Large => None,
    }
}

impl Laptop {
    /// The screen with line `line` being typed, `chars` of it so far: the
    /// lines before it quiet above, it in `calm`, the cursor after it.
    fn draw(
        &self,
        line: usize,
        chars: i16,
        press: bool,
        hands: bool,
        put: &mut impl FnMut(i16, i16, Role),
    ) {
        let (x0, y0, x1, y1) = self.screen;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let edge = y == y0 || y == y1 || x == x0 || x == x1;
                put(x, y, if edge { Role::Bezel } else { Role::Screen });
            }
        }
        let n = self.code.len();
        let mut end = (x0 + 1, y0 + 1);
        for row in 0..self.rows {
            let back = self.rows - 1 - row;
            let (indent, len) = self.code[(line + n * self.rows - back) % n];
            let (len, role) =
                if back == 0 { (chars.min(len), Role::Add) } else { (len, Role::Code) };
            let y = y0 + 1 + 2 * row as i16;
            for x in 0..len {
                put(x0 + 1 + indent + x, y, role);
            }
            end = (x0 + 1 + indent + len, y);
        }
        put(end.0, end.1, Role::Glint);
        for &(from, to, y, role) in self.deck {
            for x in from..=to {
                put(x, y, role);
            }
        }
        if !hands {
            return;
        }
        for &(x, y, role) in if press { self.down } else { self.up } {
            put(x, y, role);
        }
        if press {
            put(self.key.0, self.key.1, Role::Glint);
        }
    }
}

/// The thought cloud beside a body: the trailing bubbles (x, y, side), the
/// cloud's own pixels from its top-left, its dots and their size, and the
/// columns it adds to the stage.
struct Cloud {
    trail: &'static [(i16, i16, i16)],
    rows: &'static [&'static str],
    at: (i16, i16),
    dots: [(i16, i16); 3],
    dot: i16,
    pad: i16,
}

const SMALL_CLOUD: Cloud = Cloud {
    trail: &[(12, 3, 1)],
    rows: &[".##.###.", "########", "########", "########", ".###.##."],
    at: (14, 0),
    dots: [(2, 2), (4, 2), (6, 2)],
    dot: 1,
    pad: 10,
};

/// Beside the head, clear of the right stem (T-1575); its dots a pixel in
/// from either edge and a pixel apart.
const MEDIUM_CLOUD: Cloud = Cloud {
    trail: &[],
    rows: &[".###..###.", "##########", "##########", "##########", "##########", ".###.####."],
    at: (18, 0),
    dots: [(1, 2), (4, 2), (7, 2)],
    dot: 2,
    pad: 8,
};

fn cloud(size: Size) -> Option<&'static Cloud> {
    match size {
        Size::Small => Some(&SMALL_CLOUD),
        Size::Medium => Some(&MEDIUM_CLOUD),
        Size::Large => None,
    }
}

impl Cloud {
    fn draw(&self, dots: usize, put: &mut impl FnMut(i16, i16, Role)) {
        for &(x, y, side) in self.trail {
            for dy in 0..side {
                for dx in 0..side {
                    put(x + dx, y + dy, Role::Hi);
                }
            }
        }
        let (ax, ay) = self.at;
        for (y, row) in self.rows.iter().enumerate() {
            for (x, ch) in row.bytes().enumerate() {
                if ch == b'#' {
                    put(ax + x as i16, ay + y as i16, Role::Hi);
                }
            }
        }
        for &(x, y) in self.dots.iter().take(dots) {
            for dy in 0..self.dot {
                for dx in 0..self.dot {
                    put(ax + x + dx, ay + y + dy, Role::Eye);
                }
            }
        }
    }
}

// -- the props (T-1467) -----------------------------------------------------------

/// Something held out in the hand toward the reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    /// A page of three lines, line `lit` (1 to 3) lit as it is read, or 0.
    Page(u8),
    Key,
    Envelope,
    /// A magnifier, swept `dx` pixels out.
    Lens(i16),
}

/// What the laptop's screen shows while nobody types at it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    /// Output scrolling, `step` lines along, the cursor lit or not.
    Output { step: u8, cursor: bool },
    /// A test run's bar, `filled` of four, green once `passed`.
    Bar { filled: u8, passed: bool },
}

fn fill(
    put: &mut impl FnMut(i16, i16, Role),
    xs: RangeInclusive<i16>,
    ys: RangeInclusive<i16>,
    role: Role,
) {
    for y in ys {
        for x in xs.clone() {
            put(x, y, role);
        }
    }
}

/// The hand: two pixels square out of the body's right side, as the
/// laptop's is, lit on top.
fn hand(put: &mut impl FnMut(i16, i16, Role), x: i16, y: i16) {
    fill(put, x..=x + 1, y..=y, Role::Hi);
    put(x, y + 1, Role::Body);
    put(x + 1, y + 1, Role::Shade);
}

impl Item {
    fn draw(&self, put: &mut impl FnMut(i16, i16, Role)) {
        match *self {
            Item::Page(lit) => {
                fill(put, 14..=17, 1..=7, Role::Shell);
                fill(put, 18..=18, 2..=8, Role::ShellShade);
                fill(put, 14..=18, 8..=8, Role::ShellShade);
                for (i, (y, len)) in [(2, 3), (4, 2), (6, 3)].into_iter().enumerate() {
                    let role = if usize::from(lit) == i + 1 { Role::Calm } else { Role::Dim };
                    fill(put, 15..=14 + len, y..=y, role);
                }
                hand(put, 12, 5);
            }
            Item::Key => {
                // A ring with a hole, a shaft, two teeth.
                for (x, y) in
                    [(14, 4), (15, 4), (16, 4), (14, 5), (16, 5), (14, 6), (15, 6), (16, 6)]
                {
                    put(x, y, Role::ShellHi);
                }
                fill(put, 17..=20, 5..=5, Role::ShellHi);
                fill(put, 19..=20, 6..=6, Role::ShellShade);
                hand(put, 12, 5);
            }
            Item::Envelope => {
                fill(put, 14..=19, 4..=6, Role::Shell);
                fill(put, 14..=19, 7..=7, Role::ShellShade);
                for (x, y) in [(15, 4), (16, 5), (17, 5), (18, 4)] {
                    put(x, y, Role::Dim);
                }
                hand(put, 12, 5);
            }
            Item::Lens(dx) => {
                for y in 0..=3 {
                    for x in 16..=19 {
                        let edge = y == 0 || y == 3 || x == 16 || x == 19;
                        let role = match (edge, x, y) {
                            (true, _, 0) | (true, 16, _) => Role::Hi,
                            (true, ..) => Role::Shade,
                            (false, 17, 1) => Role::Glint,
                            _ => Role::Drop,
                        };
                        put(x + dx, y, role);
                    }
                }
                put(15 + dx, 4, Role::Bezel);
                put(14 + dx, 5, Role::Bezel);
                if dx > 0 {
                    // The arm reaching out after it.
                    put(12, 5, Role::Hi);
                    put(12, 6, Role::Shade);
                }
                hand(put, 12 + dx, 5);
            }
        }
    }
}

/// A small shin, the letter's three stems over a face with two eyes, lit as
/// the body is.
const HELPER: [&str; 5] = ["#.#.#", "#####", "#o#o#", "#####", ".###."];

/// The helper at column 14 on the floor, its own small laptop at its right:
/// `t` keys typed (the screen fills four cells and clears) with its hand on
/// the keys, or waiting with its hands off when not `typing`.
fn helper(put: &mut impl FnMut(i16, i16, Role), t: u8, typing: bool) {
    let (x0, y0) = (14, 5);
    let solid = |x: i16, y: i16| {
        HELPER
            .get(y as usize)
            .and_then(|r| r.as_bytes().get(x as usize))
            .is_some_and(|c| *c != b'.')
            && x >= 0
            && y >= 0
    };
    for (y, row) in HELPER.iter().enumerate() {
        for (x, c) in row.bytes().enumerate() {
            let (x, y) = (x as i16, y as i16);
            let role = match c {
                b'.' => continue,
                b'o' => Role::Eye,
                _ if !solid(x, y + 1) => Role::Deep,
                _ if !solid(x, y - 1) || !solid(x - 1, y) => Role::Hi,
                _ if !solid(x + 1, y) => Role::Shade,
                _ => Role::Body,
            };
            put(x0 + x, y0 + y, role);
        }
    }
    for y in 4..=7 {
        for x in 20..=23 {
            let edge = y == 4 || y == 7 || x == 20 || x == 23;
            put(x, y, if edge { Role::Bezel } else { Role::Screen });
        }
    }
    fill(put, 19..=23, 8..=8, Role::Bezel);
    fill(put, 19..=23, 9..=9, Role::Deep);
    if typing {
        for &(x, y) in [(21, 5), (22, 5), (21, 6), (22, 6)].iter().take(usize::from(t % 5)) {
            put(x, y, Role::Add);
        }
        put(19, if t % 2 == 1 { 7 } else { 6 }, Role::Hi);
    }
}

/// The hourglass: a frame top and bottom, the glass between, sand in the
/// bulbs. `n` of its four grains have run through, one falling in the neck
/// or not; the hand on the floor beside it tapping or still.
fn hourglass(put: &mut impl FnMut(i16, i16, Role), n: u8, falling: bool, tap: bool) {
    const GLASS: [&str; 7] = ["FFFFF", "gTTTg", ".gTg.", "..N..", ".gBg.", "gBBBg", "FFFFF"];
    // The top drains from its surface; the bottom fills from the floor up.
    const TOPS: [(i16, i16); 4] = [(1, 1), (3, 1), (2, 1), (2, 2)];
    const BOTS: [(i16, i16); 4] = [(2, 5), (1, 5), (3, 5), (2, 4)];
    let n = usize::from(n.min(4));
    for (y, row) in GLASS.iter().enumerate() {
        for (x, c) in row.bytes().enumerate() {
            let at = (x as i16, y as i16);
            let role = match c {
                b'F' => Some(Role::Bezel),
                b'g' => Some(Role::Dim),
                b'N' => Some(if falling { Role::ShellHi } else { Role::Dim }),
                b'T' => TOPS[n..].contains(&at).then_some(Role::ShellHi),
                b'B' => BOTS[..n].contains(&at).then_some(Role::ShellHi),
                _ => None,
            };
            if let Some(role) = role {
                put(14 + at.0, 3 + at.1, role);
            }
        }
    }
    hand(put, 12, if tap { 8 } else { 7 });
}

// -- the larger shin's props (T-1575) ---------------------------------------------

/// A pattern's pixels from (x0, y0), each byte to a role or nothing.
fn pattern(
    put: &mut impl FnMut(i16, i16, Role),
    rows: &[&str],
    (x0, y0): (i16, i16),
    role: impl Fn(u8) -> Option<Role>,
) {
    for (y, row) in rows.iter().enumerate() {
        for (x, c) in row.bytes().enumerate() {
            if let Some(r) = role(c) {
                put(x0 + x as i16, y0 + y as i16, r);
            }
        }
    }
}

/// The larger shin's hand: three pixels wide out of its right side, as the
/// laptop's is.
fn big_hand(put: &mut impl FnMut(i16, i16, Role), x: i16, y: i16) {
    fill(put, x..=x + 2, y..=y, Role::Hi);
    fill(put, x..=x + 1, y + 1..=y + 1, Role::Body);
    put(x + 2, y + 1, Role::Shade);
}

/// The paper and ink of a held thing: `S` its face, `s` its shaded edge,
/// `H` its lit face, `d` a quiet line.
fn paper(c: u8) -> Option<Role> {
    match c {
        b'S' => Some(Role::Shell),
        b's' => Some(Role::ShellShade),
        b'H' => Some(Role::ShellHi),
        b'd' => Some(Role::Dim),
        _ => None,
    }
}

/// A prop in the larger shin's pixels: its floor on row 15, its right side
/// at column 19, tight against it and nothing past column 27, so every stage
/// fits the wide rail (T-1575). The hand rests on the body's edge.
fn medium_prop(scene: Scene, put: &mut impl FnMut(i16, i16, Role)) {
    match scene {
        Scene::Held(Item::Page(lit)) => {
            const PAGE: [&str; 11] = [
                "SSSSSSS.", "SSSSSSSs", "S1111SSs", "SSSSSSSs", "S222SSSs", "SSSSSSSs", "S3333SSs",
                "SSSSSSSs", "S44SSSSs", "SSSSSSSs", ".sssssss",
            ];
            pattern(put, &PAGE, (20, 2), |c| match c {
                b'1'..=b'3' if c - b'0' == lit => Some(Role::Calm),
                b'1'..=b'4' => Some(Role::Dim),
                c => paper(c),
            });
            big_hand(put, 17, 7);
        }
        Scene::Held(Item::Key) => {
            const KEY: [&str; 5] = ["HHHH....", "H..HHHHH", "H..Hssss", "HHHH.s.s", ".....s.s"];
            pattern(put, &KEY, (20, 6), paper);
            big_hand(put, 17, 7);
        }
        Scene::Held(Item::Envelope) => {
            const ENVELOPE: [&str; 6] =
                ["SdSSSSdS", "SSdSSdSS", "SSSddSSS", "SSSSSSSS", "SSSSSSSS", "ssssssss"];
            pattern(put, &ENVELOPE, (20, 5), paper);
            big_hand(put, 17, 7);
        }
        Scene::Held(Item::Lens(dx)) => {
            const LENS: [&str; 6] = ["HHHHHH", "HgwwwS", "HwwwwS", "HwwwwS", "HwwwwS", "SSSSSS"];
            pattern(put, &LENS, (21 + dx, 1), |c| match c {
                b'H' => Some(Role::Hi),
                b'S' => Some(Role::Shade),
                b'g' => Some(Role::Glint),
                b'w' => Some(Role::Drop),
                _ => None,
            });
            put(20 + dx, 7, Role::Bezel);
            put(19 + dx, 8, Role::Bezel);
            big_hand(put, 17 + dx, 8);
        }
        Scene::Helper { t, typing, note } => {
            // A small shin of its own on the floor, its small laptop at its right.
            lit_sprite(put, &TINY, (20, 11));
            for y in 11..=13 {
                for x in 25..=27 {
                    let edge = y == 11 || y == 13 || x == 25 || x == 27;
                    put(x, y, if edge { Role::Bezel } else { Role::Screen });
                }
            }
            fill(put, 25..=27, 14..=14, Role::Bezel);
            fill(put, 25..=27, 15..=15, Role::Deep);
            if typing && t % 2 == 1 {
                put(26, 12, Role::Add);
            }
            if let Some(held) = note {
                // A note three pixels square over the helper's head: held out
                // in the hand, then let go a pixel on, to the helper.
                let x = if held > 0 { 20 } else { 21 };
                fill(put, x..=x + 2, 6..=8, Role::Shell);
                put(x + 1, 7, Role::Dim);
                if held > 0 {
                    big_hand(put, 17, 6);
                }
            }
        }
        Scene::Hourglass { n, falling, tap } => {
            const GLASS: [&str; 10] = [
                "FFFFF", "gTTTg", "gTTTg", ".gTg.", "..N..", "..N..", ".gBg.", "gBBBg", "gBBBg",
                "FFFFF",
            ];
            // The top drains from its surface; the bottom fills from the floor.
            const TOPS: [(i16, i16); 7] = [(1, 1), (3, 1), (2, 1), (1, 2), (3, 2), (2, 2), (2, 3)];
            const BOTS: [(i16, i16); 7] = [(2, 8), (1, 8), (3, 8), (2, 7), (1, 7), (3, 7), (2, 6)];
            let k = (usize::from(n.min(4)) * TOPS.len()).div_ceil(4);
            for (y, row) in GLASS.iter().enumerate() {
                for (x, c) in row.bytes().enumerate() {
                    let at = (x as i16, y as i16);
                    let role = match c {
                        b'F' => Some(Role::Bezel),
                        b'g' => Some(Role::Dim),
                        b'N' => Some(if falling { Role::ShellHi } else { Role::Dim }),
                        b'T' => TOPS[k..].contains(&at).then_some(Role::ShellHi),
                        b'B' => BOTS[..k].contains(&at).then_some(Role::ShellHi),
                        _ => None,
                    };
                    if let Some(role) = role {
                        put(23 + at.0, 6 + at.1, role);
                    }
                }
            }
            big_hand(put, 20, if tap { 14 } else { 13 });
        }
        Scene::Laptop { .. } | Scene::Cloud(_) | Scene::Screen(_) => {}
    }
}

/// A held thing too fine for whole cells (T-2165), drawn for the two rows of
/// them it takes, and whether this is one.
fn squat_item(size: Size, item: Item, put: &mut impl FnMut(i16, i16, Role)) -> bool {
    let small = size == Size::Small;
    let rows: &[&str] = match item {
        Item::Key if small => &["H.HHHHH", "H.HHHHH", "HHH.s.s", "HHH.s.s", "HHH.s.s"],
        Item::Key => &["H..HHHHH", "H..HHHHH", "H..HHHHH", "HHHH.s.s", "HHHH.s.s"],
        Item::Envelope if small => &["SSSSSS", "SddddS", "ssssss", "ssssss", "ssssss"],
        Item::Envelope => &["SSSSSSSS", "SSSSSSSS", "SddddddS", "ssssssss", "ssssssss"],
        _ => return false,
    };
    pattern(put, rows, if small { (14, 2) } else { (20, 5) }, paper);
    if small {
        hand(put, 12, 5);
    }
    true
}

/// A sprite of `#` lit as the body is, `o` its eyes.
fn lit_sprite(put: &mut impl FnMut(i16, i16, Role), rows: &[&str], (x0, y0): (i16, i16)) {
    let solid = |x: i16, y: i16| {
        x >= 0
            && y >= 0
            && rows
                .get(y as usize)
                .and_then(|r| r.as_bytes().get(x as usize))
                .is_some_and(|c| *c != b'.')
    };
    for (y, row) in rows.iter().enumerate() {
        for (x, c) in row.bytes().enumerate() {
            let (x, y) = (x as i16, y as i16);
            let role = match c {
                b'.' => continue,
                b'o' => Role::Eye,
                _ if !solid(x, y + 1) => Role::Deep,
                _ if !solid(x, y - 1) || !solid(x - 1, y) => Role::Hi,
                _ if !solid(x + 1, y) => Role::Shade,
                _ => Role::Body,
            };
            put(x0 + x, y0 + y, role);
        }
    }
}

impl Screen {
    fn draw(&self, size: Size, put: &mut impl FnMut(i16, i16, Role)) {
        let Some(l) = laptop(size) else { return };
        let (x0, y0, x1, y1) = l.screen;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let edge = y == y0 || y == y1 || x == x0 || x == x1;
                put(x, y, if edge { Role::Bezel } else { Role::Screen });
            }
        }
        for &(from, to, y, role) in l.deck {
            fill(put, from..=to, y..=y, role);
        }
        let inner = x1 - x0 - 1;
        match *self {
            Screen::Output { step, cursor } => {
                // A line on every other row, as the typed code is, each
                // step scrolling them up one; the newest in `add`.
                const OUT: [i16; 8] = [3, 1, 2, 3, 1, 3, 2, 1];
                let lines = (y1 - y0) / 2;
                for k in 0..lines {
                    let len = OUT[(usize::from(step) + k as usize) % OUT.len()].min(inner - 1);
                    let newest = k == lines - 1;
                    let y = y0 + 1 + 2 * k;
                    fill(
                        put,
                        x0 + 1..=x0 + len,
                        y..=y,
                        if newest { Role::Add } else { Role::Code },
                    );
                    if cursor && newest {
                        put(x0 + 1 + len, y, Role::Glint);
                    }
                }
            }
            Screen::Bar { filled, passed } => {
                let label = (inner - 1).min(3);
                fill(put, x0 + 1..=x0 + label, y0 + 1..=y0 + 1, Role::Code);
                let bar = (y0 + y1) / 2 + 1;
                for i in 0..inner {
                    let lit = i * 4 < i16::from(filled) * inner;
                    let role = match (lit, passed) {
                        (true, true) => Role::Calm,
                        (true, false) => Role::Add,
                        _ => Role::Bezel,
                    };
                    put(x0 + 1 + i, bar, role);
                }
            }
        }
    }
}

/// How much wider than the body an animation draws: its widest scene.
fn anim_pad(size: Size, anim: Anim) -> i16 {
    let (intro, cycle) = anim.timeline(size);
    intro.iter().chain(cycle).filter_map(|fr| scene_pad(size, fr)).max().unwrap_or(0)
}

// -- the stage ------------------------------------------------------------------

/// Room around the body for its props: a column left, three right, and a
/// row above, which is as high as any mark stands.
pub(crate) const LEFT: u16 = 1;
const RIGHT: u16 = 3;
const ABOVE: u16 = 1;

/// A picture in terminal cells, inked: `None` is a cell the creature leaves
/// alone. `body` is the body's own columns, which a layout centres; the rest
/// is margin and scene.
pub(crate) struct Stage {
    pub cols: u16,
    pub rows: u16,
    pub body: u16,
    cells: Vec<Option<(char, Style)>>,
}

/// The stage for `anim`, `ms` into it, in `theme`'s inks. `None` where the
/// theme draws no picture (mono). Every frame of one animation has the same
/// stage, so a reply beside it wraps once per state, not once per frame.
/// `blink`: a click's blink (T-1177) shuts the frame's eyes where they are
/// open, and nothing else of the frame or its clock changes; the egg has
/// no face to blink. `crown`: the crown on the stems (T-1186), in the
/// crown's tint where the theme paints tags and nowhere else; the egg
/// wears none.
pub(crate) fn stage_for(
    size: Size,
    anim: Anim,
    ms: u64,
    blink: bool,
    crown: Crown,
    theme: &Theme,
) -> Option<Stage> {
    // The egg (T-1252), on the body's own rows, so its stage is the
    // shin's to the cell. A size with no egg plays the poses instead.
    if let Some(beat) = egg_beat(size, anim, ms) {
        let ink = theme.creature_ink(false)?;
        return Some(egg_stage(size, beat, &ink, theme.block_gaps));
    }
    // The waking shin's poses start where its hatch ends.
    let ms = ms.saturating_sub(poses_from(size, anim));
    let mut frame = *frame_at(size, anim, ms);
    // A bolt leaving or landing on the shin puts its beat over the pose.
    let beat = crown.beat();
    if let Some(b) = beat {
        frame = b.over(&frame);
    }
    let ink = theme.creature_ink(frame.faded)?;
    let gild = if ink.crown.is_some() { crown.gild(size) } else { Gild::default() };
    // The crown landing: open eyes turn happy and the mouth grins; a shin
    // asleep, shut or failed keeps its face.
    if gild.cheer && frame.eyes.shut_by_a_click() {
        frame.eyes = Eyes::Happy;
        frame.mouth = Mouth::Grin;
    }
    if blink && frame.eyes.shut_by_a_click() {
        frame.eyes = Eyes::Blink;
    }
    let jolt = beat.map(|b| b.jolt).unwrap_or_default();
    let pad = anim_pad(size, anim);
    let mut st = if theme.block_gaps {
        let bare = Frame { bare: true, lift: false, squash: false, ..frame };
        let pic = compose_jolted(size, &bare, pad, gild, jolt);
        squat_stage(size, &pic, &ink, &face(size, &frame, jolt))
    } else {
        stage(&compose_jolted(size, &frame, pad, gild, jolt), &ink)
    };
    st.body = Body::get(size).w as u16;
    Some(st)
}

/// The most rows any stage of `size` takes, whatever it acts out, when and
/// crowned or not (T-1605): what a layout keeps for the shin, so the rows
/// around it hold still as its animation changes.
pub(crate) fn stage_rows(size: Size) -> u16 {
    Body::get(size).h as u16 / 2 + ABOVE
}

/// Two pixels, one above the other, as one cell.
fn pixel_cell(top: Option<Color>, bottom: Option<Color>) -> Option<(char, Style)> {
    let style = Style::default();
    Some(match (top, bottom) {
        (Some(t), Some(b)) if t == b => ('█', style.fg(t).bg(t)),
        (Some(t), Some(b)) => ('▀', style.fg(t).bg(b)),
        (Some(t), None) => ('▀', style.fg(t)),
        (None, Some(b)) => ('▄', style.fg(b)),
        (None, None) => return None,
    })
}

// -- squat: whole cells, where a font leaves gaps (T-2165) -------------------------
//
// Terminal.app adds a font's line spacing around the block glyphs, and the
// cell's background shows there: half a cell's other colour, in a line across
// the picture. A cell of one colour has no line, and a character written on
// one has its own colour all around it. So there the picture is whole cells,
// with the face written on them. A cell is over twice as tall as a pixel's
// column is wide, so three rows of cells stand for eight of pixels: the shin
// keeps its shape, wider than tall, and does not tower.

/// How far up from the floor the pixel row stands that cell row `k` is drawn
/// from, `k` counted up from the floor too (and below it when negative): one
/// of the rows `squat_row` puts in it, the one that keeps the shape.
fn squat_y(size: Size, k: i16) -> i16 {
    match (size, k) {
        (Size::Small, 0..=3) => [1, 4, 6, 10][k as usize],
        _ => (8 * k + 6).div_euclid(3),
    }
}

/// The cell row a pixel `up` rows from the floor falls in, the one standing
/// on it being 1.
fn squat_row(up: i16) -> i16 {
    ((up - 1) * 3).div_euclid(8)
}

/// A character on a picture, at a pixel of it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Stroke {
    pub x: i16,
    pub y: i16,
    pub ch: char,
    pub role: Role,
}

/// A frame's picture; where `block_gaps`, its face comes apart, to be written.
pub(crate) fn figure(size: Size, fr: &Frame, block_gaps: bool) -> (Picture, Vec<Stroke>) {
    if !block_gaps {
        return (compose(size, fr, 0), Vec::new());
    }
    let bare = Frame { bare: true, squash: false, ..*fr };
    (compose(size, &bare, 0), face(size, fr, Jolt::default()))
}

fn face(size: Size, fr: &Frame, jolt: Jolt) -> Vec<Stroke> {
    let full = Body::get(size);
    if fr.shrink {
        let Some(smaller) = size.smaller() else {
            let y = full.h - 1;
            let ch = if fr.eyes.shut_by_a_click() { '▪' } else { '-' };
            let x = (full.w - TINY[0].len() as i16) / 2;
            return [1, 3].map(|dx| Stroke { x: x + dx, y, ch, role: Role::Eye }).to_vec();
        };
        let b = Body::get(smaller);
        let mut strokes = face(smaller, &Frame { shrink: false, ..*fr }, jolt);
        for s in &mut strokes {
            s.x += (full.w - b.w) / 2;
            s.y += full.h - b.h;
        }
        return strokes;
    }
    let b = full;
    let mut out = Vec::new();
    let mut put = |x: i16, y: i16, ch: char, role: Role| {
        out.push(Stroke { x: x + jolt.jit, y, ch, role });
    };
    let (left, right) = match fr.eyes {
        Eyes::Open | Eyes::Wide | Eyes::UpRight | Eyes::UpLeft => ('■', '■'),
        Eyes::Blink | Eyes::Closed | Eyes::Lid => ('–', '–'),
        Eyes::Happy => ('^', '^'),
        Eyes::X => ('×', '×'),
        Eyes::Squeeze => ('>', '<'),
    };
    let gaze = fr.look.0
        + match fr.eyes {
            Eyes::UpRight => 1,
            Eyes::UpLeft => -1,
            _ => 0,
        };
    // The eyes stand as far from the mouth on one side as on the other. The
    // small face is one row, where the mouth turns with them.
    let middle = b.w / 2 - 1;
    let (ex, ey) = b.eyes[0];
    let (apart, eyes, lips, turn) = match size {
        Size::Small => (middle - ex, ey, ey, gaze),
        _ => (middle - ex - 1, ey + 1, b.mouth.1, i16::from(fr.mouth == Mouth::Hmm)),
    };
    if fr.blush {
        let role = if jolt.spark { Role::CrownFlash } else { Role::Blush };
        for &(x, y) in &b.blush {
            for dx in 0..size.blush_w() {
                put(x + dx, y.min(lips), '▄', role);
            }
        }
    }
    for (side, ch) in [(-1, left), (1, right)] {
        put(middle + side * apart + gaze, eyes, ch, Role::Eye);
    }
    let mouth = match fr.mouth {
        Mouth::Smile | Mouth::Grin => Some('ᴗ'),
        Mouth::Flat | Mouth::Hmm => Some('-'),
        Mouth::O => Some('o'),
        Mouth::Wavy => Some('~'),
        Mouth::None => None,
    };
    if let Some(ch) = mouth {
        put(middle + turn, lips, ch, Role::Eye);
    }
    out
}

/// One whole cell: the pixel it is drawn from, what it is, and what is
/// written on it.
struct Whole {
    x: i16,
    y: i16,
    role: Option<Role>,
    mark: Option<Role>,
}

/// What a prop's cell is, from its pixels top to bottom: the surface most of
/// them are, and the lowest pixel written on it. A cell most of which is
/// blank stays blank, unless a frame's thin edge crosses it.
fn surface(pixels: &[Option<Role>]) -> (Option<Role>, Option<Role>) {
    let there: Vec<Role> = pixels.iter().copied().flatten().collect();
    let blank = pixels.len() - there.len();
    let drawn = there.len() > blank
        || (there.len() == blank && pixels.first().is_some_and(Option::is_some))
        || there.contains(&Role::Bezel);
    if !drawn {
        return (None, None);
    }
    // Code is written on a screen, whichever of its own pixels are here.
    let under = |r: &Role| match r {
        Role::Code | Role::Add => Some(Role::Screen),
        r => (!r.written()).then_some(*r),
    };
    let mut surfaces: Vec<Role> = there.iter().filter_map(under).collect();
    let mark = there.iter().rev().copied().find(|r| r.written() && !surfaces.is_empty());
    if surfaces.is_empty() {
        surfaces = there;
    }
    let count = |r: &Role| (surfaces.iter().filter(|q| *q == r).count(), *r == Role::Screen);
    // The highest of two as common: `max_by_key` keeps the last.
    (surfaces.iter().rev().copied().max_by_key(count), mark)
}

/// Pixels to whole cells, `floor` the cell row and `ground` the pixel row the
/// picture stands on. Columns before `body` are the body: its light is its
/// side edges' alone, as a lit row would be a slab a whole cell tall. The
/// rest is props, where a cell is the surface most of its pixels are and a
/// lone pixel, a line of code or a cloud's dot, is written on it.
fn squat(
    size: Size,
    (cols, rows): (i16, i16),
    (floor, ground): (i16, i16),
    body: i16,
    at: impl Fn(i16, i16) -> Option<Role>,
    mut put: impl FnMut(i16, i16, Whole),
) {
    for r in 0..rows {
        let k = floor - 1 - r;
        let y = ground - squat_y(size, k);
        for x in 0..cols {
            if x >= body {
                let band = (y - 3..=y + 3).filter(|&y| y >= 0 && squat_row(ground - y) == k);
                let pixels: Vec<_> = band.map(|y| at(x, y)).collect();
                let (role, mark) = surface(&pixels);
                // A dot is one character, however many columns it has.
                let mark = mark.filter(|&m| m != Role::Eye || at(x + 1, y) != Some(m));
                put(x, r, Whole { x, y, role, mark });
                continue;
            }
            let Some(role) = at(x, y) else { continue };
            let [lit, face, shade] = match role {
                Role::Hi | Role::Body | Role::Shade | Role::Deep => {
                    [Role::Hi, Role::Body, Role::Shade]
                }
                Role::CrownHi | Role::Crown | Role::CrownDeep => {
                    [Role::CrownHi, Role::Crown, Role::CrownDeep]
                }
                r if r.shell() => [Role::ShellHi, Role::Shell, Role::ShellShade],
                other => [other; 3],
            };
            let role = if at(x - 1, y).is_none() {
                lit
            } else if x + 1 == body || at(x + 1, y).is_none() {
                shade
            } else {
                face
            };
            put(x, r, Whole { x, y, role: Some(role), mark: None });
        }
    }
}

fn squat_stage(size: Size, pic: &Picture, ink: &CreatureInk, face: &[Stroke]) -> Stage {
    let cols = pic.w as u16 + LEFT + RIGHT;
    let rows = pic.h as u16 / 2 + ABOVE;
    let mut cells = vec![None; cols as usize * rows as usize];
    let index = |c: i16, r: i16| {
        (c >= 0 && r >= 0 && c < cols as i16 && r < rows as i16)
            .then(|| (r as u16 * cols + c as u16) as usize)
    };
    let at = |x: i16, y: i16| pic.at(x - LEFT as i16, y);
    let area = (cols as i16, rows as i16);
    let body = LEFT as i16 + Body::get(size).w;
    squat(size, area, (rows as i16, pic.h), body, at, |c, r, whole| {
        let Some(i) = index(c, r) else { return };
        let [surface, mark] = [whole.role, whole.mark].map(|r| r.map(|r| r.ink(ink)));
        let style = surface.map_or(Style::default(), |c| Style::default().fg(c).bg(c));
        cells[i] = match (mark, whole.mark) {
            (Some(c), Some(Role::Eye)) => Some(('•', style.fg(c))),
            (Some(c), _) => Some(('▄', style.fg(c))),
            (None, _) => surface.map(|_| ('█', style)),
        };
    });
    let row = |y: i16| rows as i16 - 1 - squat_row(pic.h - y);
    for s in face {
        if let Some(Some((ch, style))) = index(s.x + LEFT as i16, row(s.y)).map(|i| &mut cells[i]) {
            *ch = s.ch;
            *style = style.fg(s.role.ink(ink)).add_modifier(Modifier::BOLD);
        }
    }
    let marks = pic.marks.iter().map(|m| Mark { row: row(2 * m.row) - ABOVE as i16, ..*m });
    mark(&mut cells, (cols, rows), marks, ink);
    Stage { cols, rows, body: pic.w as u16, cells }
}

/// Write `marks` on the cells no pixel took.
fn mark(
    cells: &mut [Option<(char, Style)>],
    (cols, rows): (u16, u16),
    marks: impl Iterator<Item = Mark>,
    ink: &CreatureInk,
) {
    for m in marks {
        let (c, r) = (m.col + LEFT as i16, m.row + ABOVE as i16);
        if c < 0 || r < 0 || c >= cols as i16 || r >= rows as i16 {
            continue;
        }
        let cell = &mut cells[(r as u16 * cols + c as u16) as usize];
        if cell.is_none() {
            let style = Style::default().fg(m.role.ink(ink));
            *cell = Some((m.ch, if m.bold { style.add_modifier(Modifier::BOLD) } else { style }));
        }
    }
}

/// A scene's pixels: one column and half a row each, with how much of its ink
/// each has. The intro and the loader paint into one and `blit` it as cells,
/// the way a stage lays a picture.
pub(crate) struct Canvas {
    w: i16,
    h: i16,
    px: Vec<Option<(Role, f32)>>,
    face: Vec<(Stroke, f32)>,
}

impl Canvas {
    pub(crate) fn new(w: i16, h: i16) -> Canvas {
        let px = vec![None; w.max(0) as usize * h.max(0) as usize];
        Canvas { w, h, px, face: Vec::new() }
    }

    pub(crate) fn put(&mut self, x: i16, y: i16, role: Role, keep: f32) {
        if x >= 0 && y >= 0 && x < self.w && y < self.h {
            self.px[(y * self.w + x) as usize] = Some((role, keep));
        }
    }

    /// A face's character, where the canvas is drawn in whole cells.
    pub(crate) fn write(&mut self, stroke: Stroke, keep: f32) {
        self.face.push((stroke, keep));
    }

    pub(crate) fn get(&self, x: i16, y: i16) -> Option<(Role, f32)> {
        (x >= 0 && y >= 0 && x < self.w && y < self.h)
            .then(|| self.px[(y * self.w + x) as usize])
            .flatten()
    }

    /// Pixels to cells from `origin`, inside the buffer's area; squat ones
    /// stand the pixel row `ground` on the cell row `floor`.
    pub(crate) fn blit(
        &self,
        buf: &mut Buffer,
        origin: Position,
        (floor, ground): (i16, i16),
        ink: &CreatureInk,
        theme: &Theme,
    ) {
        let colour = |role: Role, keep| theme.toward_ground(role.ink(ink), keep);
        let area = buf.area;
        let spot = |c: i16, r: i16| {
            let at = Position::new(origin.x + c as u16, origin.y + r as u16);
            (c >= 0 && r >= 0 && area.contains(at)).then_some(at)
        };
        if theme.block_gaps {
            let at = |x: i16, y: i16| self.get(x, y).map(|(role, _)| role);
            let area = (self.w, self.h / 2);
            squat(Size::Medium, area, (floor, ground), self.w, at, |c, r, whole| {
                let (Some(at), Some((_, keep))) = (spot(c, r), self.get(whole.x, whole.y)) else {
                    return;
                };
                if let Some(role) = whole.role {
                    let c = colour(role, keep);
                    buf[at].set_char('█').set_fg(c).set_bg(c);
                }
            });
            for (s, keep) in &self.face {
                let Some(at) = spot(s.x, floor - 1 - squat_row(ground - s.y)) else { continue };
                if buf[at].symbol() == "█" {
                    buf[at].set_char(s.ch).set_fg(colour(s.role, *keep));
                }
            }
            return;
        }
        for r in 0..self.h / 2 {
            for c in 0..self.w {
                let paint = |y| self.get(c, y).map(|(role, keep)| colour(role, keep));
                let cell = pixel_cell(paint(2 * r), paint(2 * r + 1));
                if let (Some((ch, style)), Some(at)) = (cell, spot(c, r)) {
                    buf[at].set_char(ch).set_style(style);
                }
            }
        }
    }
}

fn stage(pic: &Picture, ink: &CreatureInk) -> Stage {
    let above = ABOVE;
    let cols = pic.w as u16 + LEFT + RIGHT;
    let rows = pic.h as u16 / 2 + above;
    let mut cells = vec![None; cols as usize * rows as usize];
    for r in 0..rows {
        for c in 0..cols {
            let x = c as i16 - LEFT as i16;
            let y = (r as i16 - above as i16) * 2;
            let paint = |y: i16| pic.at(x, y).map(|role| role.ink(ink));
            cells[(r * cols + c) as usize] = pixel_cell(paint(y), paint(y + 1));
        }
    }
    mark(&mut cells, (cols, rows), pic.marks.iter().copied(), ink);
    Stage { cols, rows, body: pic.w as u16, cells }
}

impl Stage {
    fn row(&self, r: u16) -> &[Option<(char, Style)>] {
        &self.cells[(r * self.cols) as usize..((r + 1) * self.cols) as usize]
    }

    /// Row `r` as a line, `pad` columns in. Trailing empty cells are left
    /// off, so the line is no wider than what it draws.
    #[cfg(test)]
    pub(crate) fn line(&self, r: u16, pad: usize) -> ratatui::text::Line<'static> {
        let row = self.row(r);
        let Some(last) = row.iter().rposition(Option::is_some) else {
            return ratatui::text::Line::default();
        };
        let mut spans = vec![ratatui::text::Span::raw(" ".repeat(pad))];
        let mut gap = 0;
        for cell in &row[..=last] {
            match cell {
                None => gap += 1,
                Some((ch, style)) => {
                    if gap > 0 {
                        spans.push(ratatui::text::Span::raw(" ".repeat(gap)));
                        gap = 0;
                    }
                    spans.push(ratatui::text::Span::styled(ch.to_string(), *style));
                }
            }
        }
        ratatui::text::Line::from(spans)
    }

    /// Paint the stage with its top-left cell at (x, y), inside `clip`. A
    /// pixel cell always lands; a mark only on a blank cell, so a prop never
    /// writes over a word.
    pub(crate) fn paint(&self, buf: &mut Buffer, x: u16, y: u16, clip: Rect) {
        for r in 0..self.rows {
            for (c, cell) in self.row(r).iter().enumerate() {
                let Some((ch, style)) = cell else { continue };
                let at = Position::new(x + c as u16, y + r);
                if !clip.contains(at) || !buf.area.contains(at) {
                    continue;
                }
                let target = &mut buf[at];
                let pixel = style.bg.is_some() || matches!(ch, '▀' | '▄' | '█');
                if !pixel && target.symbol() != " " {
                    continue;
                }
                target.set_char(*ch).set_style(*style);
            }
        }
    }

    /// The record the L1 law reads: what this stage puts where, when its
    /// top-left cell is at (x, y).
    pub(crate) fn drawn(&self, x: u16, y: u16) -> Drawn {
        Drawn {
            rect: Rect::new(x, y, self.cols, self.rows),
            glyphs: self.cells.iter().map(|c| c.map_or(' ', |(ch, _)| ch)).collect(),
        }
    }
}

/// Where the creature stood in the last frame, and what it drew there. The
/// L1 law admits `▄` and `█` at exactly these cells and nowhere else.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Drawn {
    pub rect: Rect,
    glyphs: Vec<char>,
}

impl Drawn {
    /// The same picture `by` columns to the right, as a sliding rail
    /// carries it (T-2029).
    pub(crate) fn moved(mut self, by: u16) -> Self {
        self.rect.x += by;
        self
    }

    /// The glyph this draw put at (x, y), or `None` off the stage.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn glyph(&self, x: u16, y: u16) -> Option<char> {
        let r = self.rect;
        (x >= r.x && y >= r.y && x < r.right() && y < r.bottom())
            .then(|| self.glyphs[((y - r.y) * r.width + (x - r.x)) as usize])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Flavor, Profile};
    use mesimon_core::board::{FailReason, Reason, UnknownReason};

    const SIZES: [Size; 3] = [Size::Small, Size::Medium, Size::Large];

    fn frames(size: Size, anim: Anim) -> Vec<&'static Frame> {
        let (intro, cycle) = anim.timeline(size);
        intro.iter().chain(cycle).collect()
    }

    #[test]
    fn testing_keeps_watching_as_the_bar_passes() {
        for size in SIZES {
            let frames = frames(size, Anim::Testing);
            assert!(frames.iter().any(|fr| {
                matches!(fr.scene, Some(Scene::Screen(Screen::Bar { filled: 4, passed: true })))
            }));
            for fr in frames {
                assert_eq!((fr.eyes, fr.mouth, fr.look), (Eyes::Open, Mouth::Flat, (1, 0)));
            }
        }
    }

    /// `stage_rows` is every stage's envelope (T-1605): no animation, beat,
    /// blink or crown draws taller, and the plain idle shin fills it.
    #[test]
    fn stage_rows_bounds_every_stage() {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let crowns = [Crown::Off, Crown::On, Crown::Coming(300), Crown::Acting(100)];
        for size in SIZES {
            let most = stage_rows(size);
            for anim in Anim::ALL {
                for ms in (0..12_000).step_by(150) {
                    for crown in crowns {
                        for blink in [false, true] {
                            let st = stage_for(size, anim, ms, blink, crown, &theme).expect("ink");
                            assert!(st.rows <= most, "{size:?} {anim:?} at {ms}: {}", st.rows);
                        }
                    }
                }
            }
            let idle = stage_for(size, Anim::Idle, 0, false, Crown::Off, &theme).expect("ink");
            assert_eq!(idle.rows, most, "{size:?}: the idle shin fills its envelope");
        }
    }

    /// The crown (T-1186): worn, the stems' top rows take the crown's inks,
    /// lit as the body is, and nothing else of any frame changes: the face,
    /// the props, a scene beside the shin and every row under the crown.
    #[test]
    fn the_crown_tints_the_stems_top_and_nothing_else() {
        for size in SIZES {
            let (b, rows) = (Body::get(size), size.crown_rows());
            for anim in Anim::ALL {
                let pad = anim_pad(size, anim);
                for fr in frames(size, anim) {
                    let off = compose(size, fr, pad);
                    let on = compose_crowned(size, fr, pad, Crown::On.gild(size));
                    if fr.shrink {
                        // Shrunk, the shin has lost its crown until it grows.
                        assert_eq!(off.px, on.px, "{size:?} {anim:?}: a shrunk crown");
                        continue;
                    }
                    // The shin alone, for the pixels that are its and not a
                    // scene's: the larger shin's cloud stands by its stems.
                    let alone = compose(size, &Frame { scene: None, ..*fr }, pad);
                    let mut tinted = 0;
                    for (i, (was, is)) in off.px.iter().zip(&on.px).enumerate() {
                        let (x, y) = (i as i16 % on.w, i as i16 / on.w);
                        if was != is {
                            assert!(y < rows, "{size:?} {anim:?}: ({x},{y}) under the crown");
                            let want = match was {
                                Some(Role::Hi) => Role::CrownHi,
                                Some(Role::Body) => Role::Crown,
                                _ => Role::CrownDeep,
                            };
                            assert_eq!(*is, Some(want), "{size:?} {anim:?}: ({x},{y})");
                            tinted += 1;
                        }
                        // Every stem pixel up there wears it; a scene's own
                        // pixels do not.
                        if y < rows && x < b.w + 2 && alone.px[i].is_some_and(Role::lit_body) {
                            assert!(!is.is_some_and(Role::lit_body), "{size:?} {anim:?} ({x},{y})");
                        }
                    }
                    assert!(tinted > 0, "{size:?} {anim:?}: no crown");
                    let marks = |p: &Picture| {
                        p.marks.iter().map(|m| (m.col, m.row, m.ch)).collect::<Vec<_>>()
                    };
                    assert_eq!(marks(&off), marks(&on), "{size:?} {anim:?}: the props moved");
                }
            }
        }
    }

    /// The crown's beats (T-1186): it fills the stems from the top and the
    /// shin cheers once it is whole; it drains back up off them before
    /// `CROWN_OFF_MS`; it flashes on the redraw clock's steps and settles
    /// worn by `CROWN_ACT_MS`.
    #[test]
    fn the_crown_fills_down_drains_up_and_flashes() {
        for size in SIZES {
            let full = size.crown_rows();
            assert_eq!(Crown::Off.gild(size), Gild::default());
            assert_eq!(Crown::On.gild(size), Gild { rows: full, ..Gild::default() });
            let coming: Vec<Gild> =
                (0..2_000).step_by(100).map(|ms| Crown::Coming(ms).gild(size)).collect();
            assert_eq!(coming[0].rows, 1, "{size:?}: the top row first");
            assert!(coming.windows(2).all(|w| w[0].rows <= w[1].rows), "{size:?}: it fills");
            assert!(
                coming.iter().all(|g| !g.cheer || g.rows == full),
                "{size:?}: cheer when whole"
            );
            assert!(coming.iter().any(|g| g.cheer), "{size:?}: and it cheers");
            let going: Vec<i16> =
                (0..CROWN_OFF_MS).step_by(100).map(|ms| Crown::Going(ms).gild(size).rows).collect();
            assert!(going[0] < full, "{size:?}: it leaves at once");
            assert!(going.windows(2).all(|w| w[0] >= w[1]), "{size:?}: it drains");
            assert_eq!(going.last(), Some(&0), "{size:?}: off before CROWN_OFF_MS");
            // The stems flash as the bolt leaves, after the wind-up (T-1575).
            let flash = |ms| Crown::Acting(ms).gild(size);
            assert!(!flash(0).flash && flash(CHARGE_MS).flash, "{size:?}: it flashes on the throw");
            assert!(
                !flash(CHARGE_MS + 100).flash && flash(CHARGE_MS + 200).flash,
                "{size:?}: twice"
            );
            assert!(flash(0).rows == full, "{size:?}: worn throughout");
            assert_eq!(flash(CROWN_ACT_MS), Crown::On.gild(size), "{size:?}: then is worn");
            let struck = |ms| Crown::Struck(ms).gild(size);
            assert!((0..CROWN_STRUCK_MS).step_by(100).all(|ms| struck(ms).rows == full));
            assert_eq!(struck(CROWN_STRUCK_MS), Crown::On.gild(size), "{size:?}: then is worn");
        }
    }

    /// The crown's lightning on the shin (T-1575): the wind-up squeezes the
    /// eyes `> <` and sparks the cheeks in the bolt's white, the stems flash
    /// as the bolt leaves, a bolt landing flashes the body white; no beat
    /// adds `attn`, and no beat changes the stage's size, so nothing beside
    /// the shin moves; once over, the crown is simply worn.
    #[test]
    fn the_crown_s_lightning_jolts_the_shin_in_place() {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let white = theme.creature_ink(false).and_then(|i| i.crown).expect("tinted").flash;
        let lit =
            |st: &Stage| st.cells.iter().flatten().filter(|(_, s)| s.fg == Some(white)).count();
        let braille = |st: &Stage| {
            st.cells.iter().flatten().filter(|(c, _)| ('\u{2801}'..='\u{28FF}').contains(c)).count()
        };
        // The needs-you "!" is the pose's own, and a crouch may uncover it.
        let attn = |st: &Stage| {
            st.cells.iter().flatten().filter(|(c, s)| s.fg == Some(theme.attn) && *c != '!').count()
        };
        for size in [Size::Small, Size::Medium] {
            let b = Body::get(size);
            let pic = compose(size, &f(100).eyes(Eyes::Squeeze), 0);
            let pat = eye(size, Eyes::Squeeze);
            let (w, h) = (pat[0].len() as i16, pat.len() as i16);
            let eye_at = |x: i16, y: i16| pic.px[(y * pic.w + x) as usize] == Some(Role::Eye);
            let ((lx, ly), (rx, ry)) = (b.eyes[0], b.eyes[1]);
            for (dx, dy) in (0..w).flat_map(|dx| (0..h).map(move |dy| (dx, dy))) {
                assert_eq!(
                    eye_at(lx + dx, ly + dy),
                    eye_at(rx + w - 1 - dx, ry + dy),
                    "{size:?}: > <"
                );
            }
            for anim in Anim::ALL {
                let beats = [
                    (Crown::Acting as fn(u64) -> Crown, CROWN_ACT_MS, Crown::On),
                    (Crown::Struck, CROWN_STRUCK_MS, Crown::On),
                    // A worker's shin, struck by the crown: no crown on it.
                    (Crown::Hit, CROWN_STRUCK_MS, Crown::Off),
                ];
                for (crown, end, after) in beats {
                    let worn = stage_for(size, anim, 0, false, after, &theme).expect("drawn");
                    for ms in (0..end).step_by(100) {
                        let st = stage_for(size, anim, 0, false, crown(ms), &theme).expect("drawn");
                        assert_eq!(
                            (st.cols, st.rows),
                            (worn.cols, worn.rows),
                            "{size:?} {anim:?} {ms}"
                        );
                        assert!(attn(&st) <= attn(&worn), "{size:?} {anim:?} {ms}: attn");
                    }
                    let after = stage_for(size, anim, 0, false, crown(end), &theme).expect("drawn");
                    assert_eq!(after.cells, worn.cells, "{size:?} {anim:?}: then worn");
                }
            }
            let at = |crown| stage_for(size, Anim::Idle, 0, false, crown, &theme).expect("drawn");
            let worn = at(Crown::On);
            assert_eq!(braille(&worn), 0);
            assert!(braille(&at(Crown::Acting(0))) >= 2, "{size:?}: the cheeks crackle");
            assert!(lit(&at(Crown::Acting(0))) > lit(&worn), "{size:?}: in the bolt's white");
            assert!(
                lit(&at(Crown::Acting(CHARGE_MS))) > lit(&at(Crown::Acting(0))),
                "{size:?}: the stems flash as the bolt leaves"
            );
            let zapped = |ms| beat_at(STRUCK, ms).is_some_and(|b| b.jolt.zap);
            let leader = crate::strike::LEADER_MS;
            assert!((0..leader).step_by(10).all(|ms| !zapped(ms)), "not hit before it lands");
            assert!(zapped(leader + 60), "hit as it lands");
            let body = b.solid.iter().filter(|s| **s).count() / 2;
            assert!(
                lit(&at(Crown::Struck(crate::strike::LEADER_MS + 60))) * 2 > body,
                "{size:?}: the body flashes white as the bolt lands"
            );
        }
    }

    /// A compaction (T-1575, "like a shrinking mario animation"): the shin
    /// opens at its own size and flickers down a size once, then stays a
    /// size smaller, centred on the same floor, for as long as it lasts.
    #[test]
    fn compacting_shrinks_the_shin_once_and_keeps_it_small() {
        for size in [Size::Small, Size::Medium] {
            let b = Body::get(size);
            let (intro, cycle) = Anim::Compacting.timeline(size);
            assert!(!intro[0].shrink && intro[intro.len() - 1].shrink, "{size:?}: it shrinks");
            let flips = intro.windows(2).filter(|w| w[0].shrink != w[1].shrink).count();
            assert!(flips >= 4, "{size:?}: it flickers ({flips})");
            assert!(cycle.iter().all(|fr| fr.shrink), "{size:?}: and stays small");
            let cycle = frames(size, Anim::Compacting);
            let smaller = match size {
                Size::Medium => Body::get(Size::Small).w,
                _ => TINY[0].len() as i16,
            };
            let pad = anim_pad(size, Anim::Compacting);
            for fr in cycle.iter().filter(|fr| fr.shrink) {
                let pic = compose(size, fr, pad);
                let solid: Vec<(i16, i16)> = (0..pic.h)
                    .flat_map(|y| (0..pic.w).map(move |x| (x, y)))
                    .filter(|&(x, y)| pic.px[(y * pic.w + x) as usize].is_some())
                    .collect();
                let (x0, x1) = (solid.iter().map(|p| p.0).min(), solid.iter().map(|p| p.0).max());
                let (Some(x0), Some(x1)) = (x0, x1) else { panic!("{size:?}: drawn") };
                assert!(x1 - x0 < smaller, "{size:?}: a size smaller");
                assert!((x0 - (b.w - 1 - x1)).abs() <= 1, "{size:?}: centred ({x0}..{x1})");
                assert_eq!(
                    solid.iter().map(|p| p.1).max(),
                    Some(b.h - 1),
                    "{size:?}: on its floor"
                );
            }
        }
    }

    /// The larger shin's props (T-1575): every one is drawn at its size,
    /// tight against it, on its floor, and every stage fits the wide rail's
    /// 34 columns.
    #[test]
    fn the_larger_shin_holds_its_own_props_within_the_wide_rail() {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let b = Body::get(Size::Medium);
        for anim in Anim::ALL {
            for fr in frames(Size::Medium, anim) {
                let Some(scene) = fr.scene else { continue };
                if matches!(scene, Scene::Laptop { .. } | Scene::Cloud(_) | Scene::Screen(_)) {
                    continue;
                }
                let mut px = Vec::new();
                draw_prop(Size::Medium, scene, &mut |x, y, _| px.push((x, y)));
                assert!(px.len() >= 20, "{anim:?}: drawn at its size ({})", px.len());
                // Tight against it: the hand on the body's edge, the thing
                // beside it, nothing past column 27.
                let inside =
                    |&(x, y): &(i16, i16)| (b.w - 3..=27).contains(&x) && (0..b.h).contains(&y);
                assert!(px.iter().all(inside), "{anim:?}: {px:?}");
                assert!(px.iter().any(|&(x, _)| x >= b.w), "{anim:?}: beside it");
            }
            let st = stage_for(Size::Medium, anim, 0, false, Crown::Off, &theme).expect("drawn");
            assert!(st.cols < 33, "{anim:?}: {} columns past the wide rail", st.cols);
        }
    }

    /// The larger shin hatches from an egg of its own size (T-1575), on its
    /// stage, then plays its poses.
    #[test]
    fn the_larger_shin_hatches_from_its_own_egg() {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let idle =
            stage_for(Size::Medium, Anim::Idle, 0, false, Crown::Off, &theme).expect("drawn");
        for (anim, ms) in
            [(Anim::Egg, 0), (Anim::Rocking, 1_300), (Anim::Waking, 700), (Anim::Waking, 1_600)]
        {
            assert!(egg_beat(Size::Medium, anim, ms).is_some(), "{anim:?} {ms}");
            let st = stage_for(Size::Medium, anim, ms, false, Crown::Off, &theme).expect("drawn");
            assert_eq!((st.cols, st.rows), (idle.cols, idle.rows), "{anim:?} {ms}");
            let shell = st.cells.iter().flatten().count();
            assert!(shell > 60, "{anim:?} {ms}: the larger egg ({shell} cells)");
        }
        assert!(egg_beat(Size::Medium, Anim::Waking, shell_ms(HATCH)).is_none(), "then the poses");
        assert!(egg_beat(Size::Large, Anim::Egg, 0).is_none(), "the large shin never hatches");
    }

    /// The crown in a theme (T-1186): the crown's own tint where the theme
    /// paints tags, nothing where it does not, and none on the egg.
    #[test]
    fn the_crown_is_the_crown_s_tint_and_only_where_tags_are_painted() {
        let cells = |theme: &Theme, anim, crown| {
            stage_for(Size::Small, anim, 0, false, crown, theme).map(|s| s.cells)
        };
        let tc = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let ink = tc.creature_ink(false).and_then(|i| i.crown).expect("tinted");
        let (lit, tint, shade) = (ink.lit, ink.tint, ink.shade);
        assert_eq!(tc.crown_text().fg, Some(tint), "the crown's own tint");
        let worn = cells(&tc, Anim::Idle, Crown::On).expect("truecolor draws it");
        assert_ne!(Some(&worn), cells(&tc, Anim::Idle, Crown::Off).as_ref());
        let crowned = |c: Option<Color>| c.is_some_and(|c| [lit, tint, shade].contains(&c));
        assert!(
            worn.iter().flatten().any(|(_, st)| crowned(st.fg) || crowned(st.bg)),
            "the crown's inks on the stems"
        );
        let landing = stage_for(Size::Small, Anim::Idle, 1_000, false, Crown::Coming(1_000), &tc)
            .expect("drawn");
        assert!(landing.cells.iter().flatten().any(|(ch, _)| *ch == '✦'), "a sparkle as it lands");
        // The flash stands off the ground on every flavor: a light ground's
        // own colour would erase the stems instead of lighting them.
        for flavor in Flavor::ALL {
            let theme = Theme::new(flavor, Profile::TrueColor);
            let Some(c) = theme.creature_ink(false).and_then(|i| i.crown) else { continue };
            assert_ne!(theme.bg, Some(c.flash), "{flavor:?}: the flash is the ground");
            assert_ne!(c.flash, c.lit, "{flavor:?}: the flash is the crown's lit edge");
        }
        let plain = Theme::new(Flavor::Graphite, Profile::Ansi256);
        assert_eq!(cells(&plain, Anim::Idle, Crown::On), cells(&plain, Anim::Idle, Crown::Off));
        assert_eq!(cells(&tc, Anim::Egg, Crown::On), cells(&tc, Anim::Egg, Crown::Off));
    }

    /// A click's blink (T-1177): every frame whose eyes are open draws them
    /// shut and changes nothing else; a frame with its eyes already shut,
    /// happy or X'd, and the egg, draws as it always does.
    #[test]
    fn a_click_blinks_open_eyes_and_leaves_the_rest_of_the_frame() {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        for size in SIZES {
            for anim in Anim::ALL {
                let (intro, cycle) = anim.timeline(size);
                let span: u64 = intro.iter().chain(cycle).map(|f| u64::from(f.ms)).sum::<u64>()
                    + poses_from(size, anim);
                for ms in (0..span).step_by(100) {
                    let cells = |blink| {
                        stage_for(size, anim, ms, blink, Crown::Off, &theme).map(|s| s.cells)
                    };
                    let (open, blinked) = (cells(false), cells(true));
                    let pose_ms = ms.saturating_sub(poses_from(size, anim));
                    let fr = frame_at(size, anim, pose_ms);
                    // The egg has no face, and its hatch blinks none.
                    let face = egg_beat(size, anim, ms).is_none();
                    if face && fr.eyes.shut_by_a_click() {
                        assert_ne!(open, blinked, "{size:?} {anim:?} at {ms}: the eyes shut");
                        let as_blink = fr.eyes(Eyes::Blink);
                        let ink = theme.creature_ink(fr.faded).expect("truecolor");
                        let pic = compose(size, &as_blink, anim_pad(size, anim));
                        assert_eq!(
                            blinked,
                            Some(stage(&pic, &ink).cells),
                            "{size:?} {anim:?} at {ms}: the same frame, its eyes shut"
                        );
                    } else {
                        assert_eq!(open, blinked, "{size:?} {anim:?} at {ms}: nothing to blink");
                    }
                }
            }
        }
    }

    #[test]
    fn the_source_parses_into_three_shins_with_their_anchors() {
        for size in SIZES {
            let b = Body::get(size);
            assert!(b.w >= 12 && b.h >= 10 && b.h % 2 == 0, "{size:?}: {}x{}", b.w, b.h);
            assert_eq!(b.eyes.len(), 2, "{size:?}: two eyes");
            assert_eq!(b.blush.len(), 2, "{size:?}: two cheeks");
            assert!(b.solid(b.mouth.0, b.mouth.1), "{size:?}: the mouth sits on the body");
            // The letter: the right arm stands apart, and the left run of row
            // 0 holds two heads (the middle arm joins the left arm below).
            let heads = b.runs(0);
            assert!(heads.len() >= 2, "{size:?}: arms in row 0: {heads:?}");
            assert!(b.split > b.w / 2 && b.top > 0 && b.top < b.h / 2, "{size:?}");
            for &(x, y) in &b.drops {
                assert!(!b.solid(x, y), "{size:?}: the drop falls through air at {x},{y}");
            }
            if let Some((x, y)) = b.light {
                assert!(b.solid(x, y) && x >= b.split, "{size:?}: the light is on the right arm");
            }
        }
        for size in [Size::Small, Size::Medium] {
            assert!(Body::get(size).light.is_some() && !Body::get(size).drops.is_empty());
        }
    }

    /// Every pose at every animated size: the face stays on the body, every
    /// mark lands inside the stage and off the body, and the arms never
    /// leave the drawing.
    #[test]
    fn every_pose_composes_inside_its_stage() {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        for size in [Size::Small, Size::Medium] {
            let b = Body::get(size);
            for anim in Anim::ALL {
                let pad = anim_pad(size, anim);
                for fr in frames(size, anim) {
                    let pic = compose(size, fr, pad);
                    let solid = pic.px.iter().filter(|p| p.is_some()).count();
                    let body = b.solid.iter().filter(|s| **s).count();
                    assert!(
                        solid + 4 >= body || fr.shrink,
                        "{size:?} {anim:?}: the arms lost pixels"
                    );
                    for m in &pic.marks {
                        assert!(
                            m.col >= -(LEFT as i16)
                                && m.col < b.w + RIGHT as i16
                                && m.row >= -(ABOVE as i16),
                            "{size:?} {anim:?}: {:?} off the stage at {},{}",
                            m.ch,
                            m.col,
                            m.row
                        );
                    }
                    let ink = theme.creature_ink(fr.faded).expect("truecolor draws");
                    let st = stage(&pic, &ink);
                    for (ch, style) in st.cells.iter().flatten() {
                        if *ch == '█' {
                            assert_eq!(
                                style.bg, style.fg,
                                "{size:?} {anim:?}: solid pixels fill the cell"
                            );
                            assert!(style.bg.is_some());
                        }
                    }
                    let want = (b.w as u16 + pad as u16 + 4, b.h as u16 / 2 + ABOVE);
                    assert_eq!((st.cols, st.rows), want, "{size:?} {anim:?}");
                }
            }
        }
    }

    /// What a whole cell can be painted as, for a character to be written on.
    const SURFACES: [Role; 14] = [
        Role::Hi,
        Role::Body,
        Role::Shade,
        Role::Deep,
        Role::CrownHi,
        Role::Crown,
        Role::CrownDeep,
        Role::Zap,
        Role::ZapShade,
        Role::ShellHi,
        Role::Shell,
        Role::ShellShade,
        Role::Screen,
        Role::Bezel,
    ];

    /// T-2165: where a font leaves gaps around the block glyphs, every cell of
    /// the mascot and the intro is one colour, or a character on one: a gap
    /// has only the character's own cell to show. The eyes are characters too.
    #[test]
    fn a_font_that_leaves_gaps_gets_whole_cells_with_the_face_written_on_them() {
        let area = Rect::new(0, 0, 60, 14);
        for flavor in [Flavor::Graphite, Flavor::Chalk] {
            let theme = Theme::new(flavor, Profile::TrueColor).with_block_gaps(true);
            let ink = theme.creature_ink(false).unwrap();
            let faded = theme.creature_ink(true).unwrap();
            let surfaces: Vec<Color> =
                SURFACES.into_iter().flat_map(|role| [role.ink(&ink), role.ink(&faded)]).collect();
            let written = [Role::Blush, Role::Dim, Role::Calm, Role::Code, Role::Add, Role::Glint]
                .into_iter()
                .chain([Role::CrownFlash])
                .map(|r| r.ink(&ink))
                .collect::<Vec<_>>();
            let check = |buf: &Buffer, at: &str, intro: bool| {
                for c in &buf.content {
                    match c.symbol() {
                        "▀" => panic!("{at}: half a cell"),
                        "█" => {
                            // On paper a laptop's screen has the eyes' ink.
                            let eye = c.fg == ink.eye && ink.eye != ink.screen;
                            assert!(c.fg == c.bg && !eye, "{at}: {c:?}");
                        }
                        "▄" => {
                            assert!(intro || written.contains(&c.fg), "{at}: {c:?}");
                            assert!(intro || surfaces.contains(&c.bg), "{at}: {c:?}");
                            assert_ne!(c.bg, Color::Reset, "{at}: {c:?}");
                        }
                        _ => {}
                    }
                }
            };
            for size in [Size::Small, Size::Medium] {
                let draw = |anim, ms, crown| {
                    let mut buf = Buffer::empty(area);
                    let stage = stage_for(size, anim, ms, false, crown, &theme).unwrap();
                    stage.paint(&mut buf, 2, 1, area);
                    buf
                };
                for anim in Anim::ALL {
                    for ms in (0..12_000).step_by(100) {
                        let buf = draw(anim, ms, Crown::Off);
                        let at = format!("{flavor:?}/{size:?}/{anim:?} {ms} ms");
                        check(&buf, &at, false);
                        // Two eyes, but on an egg, a shin still in half its
                        // shell and a body that is gone.
                        let shell = egg_beat(size, anim, ms).is_some();
                        if !shell && anim != Anim::Exited {
                            let eyes = |c: &&ratatui::buffer::Cell| {
                                c.fg == ink.eye
                                    && surfaces.contains(&c.bg)
                                    && matches!(c.symbol(), "■" | "▪" | "–" | "-" | "^" | "×")
                            };
                            assert!(buf.content.iter().filter(eyes).count() >= 2, "{at}: eyes");
                        }
                    }
                }
                for ms in (0..CROWN_STRUCK_MS).step_by(100) {
                    for crown in [Crown::Hit(ms), Crown::Struck(ms), Crown::Acting(ms)] {
                        check(&draw(Anim::Seat, ms, crown), &format!("{size:?} {crown:?}"), false);
                    }
                }
            }
            for (name, _, buf) in crate::intro::comparison_frames(&theme, 120, 30) {
                check(&buf, &name, true);
            }
        }
    }

    /// T-2165: whole cells keep the shin wider than tall, in the narrowest
    /// cell measured (Meslo 12 in Terminal.app: 14 by 36), and on its floor.
    #[test]
    fn whole_cells_keep_the_shin_wider_than_tall() {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor).with_block_gaps(true);
        for size in [Size::Small, Size::Medium] {
            let st = stage_for(size, Anim::Seat, 0, false, Crown::Off, &theme).unwrap();
            let row = |r: u16| {
                let from = usize::from(r * st.cols);
                let cells = &st.cells[from..from + usize::from(st.cols)];
                cells.iter().flatten().any(|(_, style)| style.bg.is_some())
            };
            let rows = (0..st.rows).filter(|&r| row(r)).count();
            assert!(usize::from(st.body) * 14 > rows * 36, "{size:?}: {rows} rows");
            assert!(row(st.rows - 1), "{size:?} stands on its floor");
        }
    }

    /// The redraw clock steps every 100 ms, so a frame of any other length
    /// would lie about its length; and every cycle has something to repeat.
    #[test]
    fn every_timeline_steps_on_the_redraw_clock() {
        for size in SIZES {
            for anim in Anim::ALL {
                let (intro, cycle) = anim.timeline(size);
                assert!(!cycle.is_empty(), "{anim:?}");
                for fr in intro.iter().chain(cycle) {
                    assert!(fr.ms > 0 && fr.ms % 100 == 0, "{anim:?}: {} ms", fr.ms);
                }
                let first = intro.first().unwrap_or(&cycle[0]);
                assert!(std::ptr::eq(frame_at(size, anim, 0), first));
            }
        }
        // An intro plays once and the cycle takes over for good.
        let intro: u64 = DONE.iter().map(|f| u64::from(f.ms)).sum();
        assert_eq!(frame_at(Size::Medium, Anim::Done, intro).eyes, Eyes::Open);
        assert_eq!(frame_at(Size::Medium, Anim::Done, 0).eyes, Eyes::Happy);
    }

    /// The one saturated colour keeps its one job on the creature too: only
    /// the needs-you pose wears `attn`, and it always does.
    #[test]
    fn only_needs_you_wears_attn() {
        for size in [Size::Small, Size::Medium] {
            for anim in Anim::ALL {
                let lit = frames(size, anim).into_iter().any(|fr| {
                    let pic = compose(size, fr, anim_pad(size, anim));
                    pic.marks.iter().any(|m| m.role == Role::Attn)
                        || pic.px.contains(&Some(Role::Attn))
                });
                assert_eq!(lit, anim.needs_you(), "{size:?} {anim:?}");
            }
        }
    }

    #[test]
    fn every_state_has_its_animation() {
        use SessionState as S;
        let idle = |r| S::Idle { stop_reason: r };
        let cases = [
            (S::Spawning, false, Anim::Spawning),
            (S::Running, false, Anim::Working),
            (S::Running, true, Anim::Thinking),
            (S::RequiresAction { reason: Reason::Permission }, false, Anim::NeedsYou),
            (S::RequiresAction { reason: Reason::QuotaResume }, false, Anim::NeedsYou),
            (S::RequiresAction { reason: Reason::Question }, false, Anim::Asking),
            (S::RequiresAction { reason: Reason::Elicitation }, false, Anim::Asking),
            (S::RequiresAction { reason: Reason::Plan }, false, Anim::Plan),
            (S::RequiresAction { reason: Reason::Auth }, false, Anim::SignIn),
            (S::RequiresAction { reason: Reason::Secret }, false, Anim::SignIn),
            (idle(StopReason::EndTurn), false, Anim::Done),
            (idle(StopReason::Background), false, Anim::Helpers),
            (idle(StopReason::Monitoring), false, Anim::Monitoring),
            (idle(StopReason::Interrupted), false, Anim::Interrupted),
            (idle(StopReason::Unknown), false, Anim::Idle),
            (S::Sleeping, false, Anim::Sleeping),
            (S::Throttled, false, Anim::Throttled),
            (S::Failed { reason: FailReason::Server }, false, Anim::Failed),
            (S::Exited { reason: ExitReason::Crashed }, false, Anim::Failed),
            (S::Exited { reason: ExitReason::Killed }, false, Anim::Exited),
            (S::Unknown { reason: UnknownReason::NoSignal }, false, Anim::Unknown),
        ];
        for (state, thinking, want) in cases {
            assert_eq!(Anim::of(&state, thinking), want, "{state:?}");
        }
    }

    /// No two animations open on the same face but the two waits (the
    /// invitation and a session not yet prompted, which are one wait seen
    /// from either side of the press), and every one but the exited body
    /// moves within its first cycle.
    #[test]
    fn the_states_are_told_apart() {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        // Every stage as wide as the widest, so a prop beside the body
        // tells two states apart as plainly as the face does (T-1467).
        let pad = Anim::ALL.into_iter().map(|a| anim_pad(Size::Medium, a)).max().unwrap_or(0);
        let glyphs = |fr: &Frame| {
            let ink = theme.creature_ink(fr.faded).expect("ink");
            stage(&compose(Size::Medium, fr, pad), &ink).cells
        };
        // The egg's two (T-1252) are pixels, not poses: `egg_beat`.
        let posed: Vec<Anim> =
            Anim::ALL.into_iter().filter(|a| !matches!(a, Anim::Egg | Anim::Rocking)).collect();
        let firsts: Vec<_> = posed.iter().map(|&a| glyphs(frame_at(Size::Medium, a, 0))).collect();
        for (i, a) in posed.iter().enumerate() {
            for (j, b) in posed.iter().enumerate().skip(i + 1) {
                if [*a, *b] != [Anim::Seat, Anim::Idle] {
                    assert_ne!(firsts[i], firsts[j], "{a:?} and {b:?} open on the same face");
                }
            }
        }
        for anim in posed.into_iter().filter(|a| *a != Anim::Exited) {
            let moves = frames(Size::Medium, anim).windows(2).any(|w| glyphs(w[0]) != glyphs(w[1]));
            assert!(moves, "{anim:?} never moves");
        }
        assert_eq!(frames(Size::Medium, Anim::Exited).len(), 1, "the exited body is still");
    }

    /// Working is typing at a laptop in a loop with no seam (T-1150): the
    /// code fits the screen, each frame either types one more character or
    /// scrolls to the next line on an Enter (the last frame into the first
    /// too), the scrolled screen is the one before it moved up a row, the
    /// face never changes but for one blink, the head nods only on an Enter,
    /// and the hand comes down on every key.
    #[test]
    fn working_types_line_after_line_with_no_seam() {
        for size in [Size::Small, Size::Medium] {
            let l = laptop(size).expect("an animated size has a laptop");
            let (x0, y0, x1, y1) = l.screen;
            assert!(y0 + 1 + 2 * (l.rows as i16 - 1) < y1, "{size:?}: the rows fit the screen");
            for &(indent, len) in l.code {
                // A line and the cursor after it stay inside the screen.
                assert!(x0 + 1 + indent + len < x1, "{size:?}: a line runs off the screen");
            }
            let cycle = working(size);
            let at = |fr: &Frame| match fr.scene {
                Some(Scene::Laptop { line, chars, press }) => (line as usize, chars as i16, press),
                _ => panic!("{size:?}: every working frame is at the laptop"),
            };
            let pad = anim_pad(size, Anim::Working);
            let w = Body::get(size).w + pad;
            // Each screen row's code, as the columns it covers.
            let rows = |fr: &Frame| -> Vec<Vec<i16>> {
                let px = compose(size, fr, pad).px;
                (0..l.rows as i16)
                    .map(|r| {
                        let y = y0 + 1 + 2 * r;
                        (x0 + 1..x1)
                            .filter(|&x| {
                                matches!(px[(y * w + x) as usize], Some(Role::Code | Role::Add))
                            })
                            .collect()
                    })
                    .collect()
            };
            let n = l.code.len();
            for i in 0..cycle.len() {
                let (a, b) = (&cycle[i], &cycle[(i + 1) % cycle.len()]);
                let ((la, ca, _), (lb, cb, _)) = (at(a), at(b));
                if la == lb {
                    assert!(cb == ca || cb == ca + 1, "{size:?}: frame {i} types one at a time");
                } else {
                    assert_eq!(lb, (la + 1) % n, "{size:?}: frame {i} scrolls to the next line");
                    assert_eq!((ca, cb), (l.code[la].1, 0), "{size:?}: a full line, then Enter");
                    assert_eq!(rows(b)[..l.rows - 1], rows(a)[1..], "{size:?}: frame {i} scrolls");
                    assert!(b.tilt == 1, "{size:?}: the Enter nods");
                }
                if la == lb {
                    assert_eq!(b.tilt, 0, "{size:?}: frame {}: only an Enter nods", i + 1);
                }
                assert!(a.mouth == Mouth::Flat && a.look == (1, 0), "{size:?}: one face");
            }
            let blinks = cycle.iter().filter(|fr| fr.eyes == Eyes::Blink).count();
            assert!(cycle.iter().all(|fr| matches!(fr.eyes, Eyes::Open | Eyes::Blink)));
            assert_eq!(blinks, 1, "{size:?}: one blink a loop");
            let lines: std::collections::BTreeSet<usize> =
                cycle.iter().map(|fr| at(fr).0).collect();
            assert_eq!(lines.len(), n, "{size:?}: every line is typed");
            let press = cycle.iter().find(|fr| at(fr).2).expect("a press");
            let raised = cycle.iter().find(|fr| !at(fr).2).expect("a raise");
            let &(hx, hy, _) = l.down.last().expect("a hand");
            let hand = |fr: &Frame| compose(size, fr, pad).px[(hy * w + hx) as usize];
            assert_ne!(hand(press), hand(raised), "{size:?}: the hand moves");
        }
    }

    /// Thinking is white eyes rolled up and a cloud beside the head whose
    /// dots fill in; the cloud stays inside the stage it widens.
    #[test]
    fn thinking_rolls_its_eyes_up_at_a_cloud() {
        for size in [Size::Small, Size::Medium] {
            let pad = anim_pad(size, Anim::Thinking);
            let bw = Body::get(size).w;
            assert!(pad > 0, "{size:?}: the cloud widens the stage");
            let beside = |fr: &Frame, role: Role| {
                let pic = compose(size, fr, pad);
                (0..pic.h)
                    .any(|y| (bw..pic.w).any(|x| pic.px[(y * pic.w + x) as usize] == Some(role)))
            };
            assert!(THINKING.iter().all(|fr| beside(fr, Role::Hi)), "{size:?}: the cloud stays");
            assert!(THINKING.iter().any(|fr| beside(fr, Role::Eye)), "{size:?}: its dots fill in");
            assert!(THINKING.iter().any(|fr| !beside(fr, Role::Eye)), "{size:?}: and clear");
            let whites = compose(size, &THINKING[0], pad)
                .px
                .iter()
                .filter(|p| **p == Some(Role::Glint))
                .count();
            assert!(whites >= 4, "{size:?}: the eyes have whites to roll in");
        }
    }

    /// Every dot sits inside its cloud: cloud on each side of it, so the last
    /// dot does not touch the cloud's edge (T-1575).
    #[test]
    fn the_thought_cloud_s_dots_sit_inside_it() {
        for c in [&SMALL_CLOUD, &MEDIUM_CLOUD] {
            let ink = |x: i16, y: i16| {
                usize::try_from(y)
                    .ok()
                    .and_then(|y| c.rows.get(y))
                    .zip(usize::try_from(x).ok())
                    .is_some_and(|(row, x)| row.as_bytes().get(x) == Some(&b'#'))
            };
            for &(x, y) in &c.dots {
                for dy in 0..c.dot {
                    assert!(ink(x - 1, y + dy) && ink(x + c.dot, y + dy), "dot at {x}: walled");
                }
                for dx in 0..c.dot {
                    assert!(ink(x + dx, y - 1) && ink(x + dx, y + c.dot), "dot at {x}: roofed");
                }
            }
        }
    }

    // -- the assets: goldens of this engine --------------------------------------

    fn golden(path: &std::path::Path, bytes: &[u8]) {
        if std::env::var_os("MESIMON_UPDATE_GOLDEN").is_some() {
            std::fs::write(path, bytes).expect("write asset");
            return;
        }
        let want = std::fs::read(path).unwrap_or_default();
        assert!(
            want == bytes,
            "{} drifted from the shin's pixels; review + MESIMON_UPDATE_GOLDEN=1",
            path.display()
        );
    }

    fn asset(name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/mascot").join(name)
    }

    /// The installer's welcome (T-2182): the resting shin as a terminal that
    /// leaves gaps draws it, in two tones. `#` is a cell of body. The
    /// installer reverses each run, so the body and the face are the
    /// terminal's own two colours on any ground, and no glyph draws the body.
    /// The cheeks are a third tone, and half cells, so they stay body.
    fn installer_art() -> String {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor).with_block_gaps(true);
        let st = stage_for(Size::Medium, Anim::Seat, 0, false, Crown::Off, &theme).unwrap();
        let mut out = String::new();
        for r in 0..st.rows {
            let row: String = st.row(r)[usize::from(LEFT)..]
                .iter()
                .map(|cell| match cell {
                    Some(('█' | '▄', _)) => '#',
                    Some((ch, _)) => *ch,
                    None => ' ',
                })
                .collect();
            if !row.trim().is_empty() {
                out.push_str(&format!("  {}\n", row.trim_end()));
            }
        }
        out
    }

    #[test]
    fn creature_the_installer_welcomes_with_the_whole_cell_shin() {
        let art = installer_art();
        assert_eq!(art.lines().count(), 6);
        assert!(art.lines().all(|l| l.chars().count() <= 22));
        assert_eq!(art.matches('■').count(), 2, "square eyes");
        assert!(!art.contains(['█', '▀', '▄']), "no block glyph, whole or half");
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../install.sh");
        let original = std::fs::read_to_string(&path).expect("install.sh");
        let (start, end) = ("<<'MESIMON_SHIN'\n", "MESIMON_SHIN\n# mascot:end");
        let (before, tail) = original.split_once(start).expect("the mascot's heredoc");
        let (_, after) = tail.split_once(end).expect("mascot:end");
        golden(&path, format!("{before}{start}{art}{end}{after}").as_bytes());
    }

    /// A notification icon: the medium shin as pixel art on the graphite
    /// tile, ten image pixels to a shin pixel. Needs-you is the pose the
    /// ticket page opens it on, its "!" drawn in pixels beside the arm.
    fn icon_png(needs_you: bool) -> Vec<u8> {
        icon_png_on(needs_you, false)
    }

    /// `tab`: the TAB's needs-you icon (T-492). At the sixteen pixels a
    /// tab gives an icon the "!" is a fraction of a pixel, so that icon
    /// wears an attention-colour badge in its top-right corner — the
    /// board's one saturated colour, a quarter of the tile, readable from
    /// across the tab strip — and the shin keeps its own inks (a dark
    /// silhouette on the amber tile read as a black blob, dogfood
    /// 2026-09-29).
    fn icon_png_on(needs_you: bool, tab: bool) -> Vec<u8> {
        tile_png(256, 10, Some(54.0), needs_you, tab)
    }

    /// The shin on the graphite tile, `size` image pixels a side and `scale`
    /// to a shin pixel. `radius` rounds the tile's corners; `None` is a full
    /// bleed square, for a platform that cuts its own shape (T-497: a
    /// maskable icon, and the apple touch icon, whose transparency iOS
    /// paints black).
    fn tile_png(size: u32, scale: i32, radius: Option<f32>, needs_you: bool, tab: bool) -> Vec<u8> {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let ink = theme.creature_ink(false).expect("truecolor draws");
        let anim = if needs_you { Anim::NeedsYou } else { Anim::Seat };
        let fr = frame_at(Size::Medium, anim, 0);
        let mut pic = compose(Size::Medium, fr, 0);
        if fr.props.contains(&Prop::Bang) {
            let x = pic.w - 1;
            for y in [0, 1, 2, 4] {
                pic.px[(y * pic.w + x) as usize] = Some(Role::Attn);
            }
        }
        let rgb = |c: Color| match c {
            Color::Rgb(r, g, b) => [r, g, b],
            other => panic!("truecolor ink {other:?}"),
        };
        let ground = rgb(theme.bg.expect("graphite paints its ground"));
        let badge = tab.then(|| rgb(theme.attn));
        // The badge: a disc in the top-right corner, its centre inside the
        // tile's rounded corner so it never spills past the tile's edge.
        let (bx, by, br) = (size as f32 - 62.0, 62.0, 46.0f32);
        let (ox, oy) =
            ((size as i32 - pic.w as i32 * scale) / 2, (size as i32 - pic.h as i32 * scale) / 2);
        // The tile's rounded corners, antialiased; everything inside it is
        // square pixels on whole image pixels, so it needs none.
        let coverage = |x: u32, y: u32| {
            let Some(radius) = radius else { return 255 };
            let mut hits = 0;
            for sy in 0..4 {
                for sx in 0..4 {
                    let (px, py) =
                        (x as f32 + (sx as f32 + 0.5) / 4.0, y as f32 + (sy as f32 + 0.5) / 4.0);
                    let cx = px.clamp(radius, size as f32 - radius);
                    let cy = py.clamp(radius, size as f32 - radius);
                    if (px - cx).powi(2) + (py - cy).powi(2) <= radius * radius {
                        hits += 1;
                    }
                }
            }
            (hits * 255 / 16) as u8
        };
        let img = image::RgbaImage::from_fn(size, size, |x, y| {
            let (sx, sy) = ((x as i32 - ox).div_euclid(scale), (y as i32 - oy).div_euclid(scale));
            let role = pic.at(sx as i16, sy as i16);
            let mut px = role.map_or(ground, |r| rgb(r.ink(&ink)));
            if let Some(amber) = badge {
                // Antialiased on the same 4x4 grid as the corners.
                let mut hits = 0;
                for sy in 0..4 {
                    for sx in 0..4 {
                        let (fx, fy) = (
                            x as f32 + (sx as f32 + 0.5) / 4.0,
                            y as f32 + (sy as f32 + 0.5) / 4.0,
                        );
                        if (fx - bx).powi(2) + (fy - by).powi(2) <= br * br {
                            hits += 1;
                        }
                    }
                }
                if hits > 0 {
                    let k = hits as f32 / 16.0;
                    for (c, a) in px.iter_mut().zip(amber) {
                        *c = (*c as f32 * (1.0 - k) + a as f32 * k).round() as u8;
                    }
                }
            }
            let [r, g, b] = px;
            image::Rgba([r, g, b, coverage(x, y)])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).expect("encode");
        out.into_inner()
    }

    fn web_icon(name: &str) -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/mesophon/icons").join(name)
    }

    /// Remote Control's home-screen icons (T-497): the resting shin on the
    /// graphite tile, at the notification icon's proportions. The maskable
    /// one bleeds to the edge and keeps the shin inside the central circle
    /// a platform may cut to (radius 40% of the side).
    #[test]
    fn creature_the_home_screen_icons_are_the_shin_s_own_pixels() {
        let pic = compose(Size::Medium, frame_at(Size::Medium, Anim::Seat, 0), 0);
        let half_diagonal = |scale: i32| {
            (((pic.w as i32 * scale) as f32 / 2.0).powi(2)
                + ((pic.h as i32 * scale) as f32 / 2.0).powi(2))
            .sqrt()
        };
        assert!(half_diagonal(15) <= 512.0 * 0.4, "the maskable shin leaves the safe zone");
        golden(&web_icon("icon-192.png"), &tile_png(192, 7, Some(40.5), false, false));
        golden(&web_icon("icon-512.png"), &tile_png(512, 20, Some(108.0), false, false));
        golden(&web_icon("maskable-512.png"), &tile_png(512, 15, None, false, false));
        golden(&web_icon("apple-touch-icon.png"), &tile_png(180, 7, None, false, false));
    }

    #[test]
    fn creature_the_notification_icons_are_the_shin_s_own_pixels() {
        let (resting, waiting) = (icon_png(false), icon_png(true));
        assert_ne!(resting, waiting);
        golden(&asset("resting.png"), &resting);
        golden(&asset("needs-you.png"), &waiting);
        golden(&asset("tab-needs-you.png"), &icon_png_on(true, true));
    }
}
