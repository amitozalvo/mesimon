//! The intro (T-869): the ש in משימון takes a breath, fills out into the
//! shin, wakes, looks at its neighbours and then at you, waves and hops.
//! A person sees it once per machine, on the first board this machine
//! opens (fullscreen, before the board). A marker file under the state root
//! says it was seen to its end or skipped by a key; a run that never got
//! that far marks nothing and plays again. An update is not an installation
//! and asks nothing. A terminal too narrow or too short for the word, or one
//! with no colour, plays nothing and marks nothing, so a wider one plays it.
//! `MESIMON_ANIMATE=1` plays it on a launch whatever the marker says, and
//! leaves a marker that is there as it was (T-1839).
//!
//! Which word plays is the computer's (T-1979): משימון where its clock is
//! Israel's, "mesimon" everywhere else and wherever the clock cannot be
//! read. The English word's second m is the ש standing on its head: it
//! turns over in the air, lands as the letter, and from there plays the
//! Hebrew intro's own beats. `MESIMON_ANIMATE=en` or `=he` plays that one.
//! One marker serves both: seeing either is seeing it.
//!
//! The installer played it inline until T-903: ratatui's inline viewport
//! asks the cursor position, and under `install.sh`'s `</dev/tty` macOS
//! cannot watch that descriptor, so crossterm's read for the answer spun
//! forever in raw mode, Ctrl+C a key nobody read. The road here asks the
//! terminal nothing.
//!
//! The letters are drawn here in the shin's own weight and rim light; the
//! shin itself is `creature.rs`'s, face and inks included.

use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use ratatui::backend::Backend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::Terminal;

use crate::creature::{self, Anim, Eyes, Frame, Mouth, Role, Size, Stroke};
use crate::osc::ReplySwallow;
use crate::theme::{CreatureInk, Theme};

// -- the word -------------------------------------------------------------------

/// The ש as a letter: three stems on a base, in the shin's weight.
const SHIN: &[&str] = &[
    "####...####...####",
    "####...####...####",
    "####...####...####",
    "####...####...####",
    "####...####...####",
    "####...####...####",
    "####...####...####",
    "####...####...####",
    "####...####...####",
    "####...####...####",
    "#####..####..#####",
    "##################",
    "##################",
    "##################",
    ".################.",
    "..##############..",
];
/// מ opens at its bottom left.
const MEM: &[&str] = &[
    "####............",
    "#####..########.",
    ".#####.#########",
    "..##############",
    "..##############",
    "..####......####",
    "..####......####",
    "..####......####",
    "..####......####",
    "..####......####",
    "..####......####",
    "..####......####",
    "........########",
    ".......#########",
    ".......#########",
    ".......########.",
];
const YOD: &[&str] = &["######.", "#######", "#######", "...####", "...###.", "..###..", "..##..."];
const VAV: &[&str] = &[
    "######.", "#######", "#######", "...####", "...####", "...####", "...####", "...####",
    "...####", "...####", "...####", "...####", "...####", "...####", "...####", "...####",
];
/// ן: a ו whose stem runs below the line.
const NUN: &[&str] = &[
    "######.", "#######", "#######", "...####", "...####", "...####", "...####", "...####",
    "...####", "...####", "...####", "...####", "...####", "...####", "...####", "...####",
    "...####", "...####", "...####", "...####", "...####", "...####",
];

/// m: the ש upside down, row for row, so the English word's m turns over
/// into the very letter the Hebrew breath starts from.
const M: &[&str] = &[
    "..##############..",
    ".################.",
    "##################",
    "##################",
    "##################",
    "#####..####..#####",
    "####...####...####",
    "####...####...####",
    "####...####...####",
    "####...####...####",
    "####...####...####",
    "####...####...####",
    "####...####...####",
    "####...####...####",
    "####...####...####",
    "####...####...####",
];
const E: &[&str] = &[
    "..########..",
    ".##########.",
    "############",
    "#####..#####",
    "####....####",
    "####....####",
    "############",
    "############",
    "############",
    "####........",
    "####........",
    "#####.......",
    "############",
    "############",
    ".##########.",
    "..########..",
];
const S: &[&str] = &[
    "..##########",
    ".###########",
    "############",
    "#####.......",
    "####........",
    "#####.......",
    "###########.",
    "############",
    ".###########",
    ".......#####",
    "........####",
    ".......#####",
    "############",
    "############",
    "###########.",
    "##########..",
];
/// i: its dot stands in the headroom, six pixels over the top line.
const I: &[&str] = &[
    ".##.", "####", "####", ".##.", "....", "....", "####", "####", "####", "####", "####", "####",
    "####", "####", "####", "####", "####", "####", "####", "####", "####", "####",
];
const O: &[&str] = &[
    "..########..",
    ".##########.",
    "############",
    "############",
    "#####..#####",
    "####....####",
    "####....####",
    "####....####",
    "####....####",
    "####....####",
    "####....####",
    "#####..#####",
    "############",
    "############",
    ".##########.",
    "..########..",
];
const N: &[&str] = &[
    "..########..",
    ".##########.",
    "############",
    "############",
    "############",
    "#####..#####",
    "####....####",
    "####....####",
    "####....####",
    "####....####",
    "####....####",
    "####....####",
    "####....####",
    "####....####",
    "####....####",
    "####....####",
];

/// A word on the stage.
#[derive(Debug)]
pub(crate) struct Word {
    /// Its letters as they stand on screen, left to right.
    letters: &'static [&'static [&'static str]],
    /// How far each letter stands over the top line, in pixels.
    above: &'static [i16],
    /// The letter that wakes: the ש letter, or one that turns into it.
    hero: usize,
    /// It comes up out of the ground the way it reads.
    rtl: bool,
    /// Its letter turns over in the air before it breathes in.
    flips: bool,
    /// The narrowest terminal it plays in: the word, the shin's nudge and
    /// its sparkles, and a margin.
    min_cols: u16,
}

/// משימון as it stands on screen, left to right: ן ו מ י ש מ.
const HEBREW: Word = Word {
    letters: &[NUN, VAV, MEM, YOD, SHIN, MEM],
    above: &[0, 0, 0, 0, 0, 0],
    hero: 4,
    rtl: true,
    flips: false,
    min_cols: 88,
};
/// mesimon: its second m wakes, near the middle, between the i and the o.
const ENGLISH: Word = Word {
    letters: &[M, E, S, I, M, O, N],
    above: &[0, 0, 0, 6, 0, 0, 0],
    hero: 4,
    rtl: false,
    flips: true,
    min_cols: 107,
};
const GAP: i16 = 2;

impl Word {
    /// The word's width in pixels (one per column), its letter standing.
    fn width(&self) -> i16 {
        self.letters.iter().map(|g| Glyph::of(g).w).sum::<i16>()
            + GAP * (self.letters.len() as i16 - 1)
    }
}
/// The shin's stage: the letter is 18 pixels wide, the shin 20, one more
/// each side for its sparkles' columns.
const LETTER_W: i16 = 18;

/// A letter as pixels, lit as the shin is lit.
struct Glyph {
    w: i16,
    h: i16,
    px: Vec<Option<Role>>,
    /// The shin's face, where it is written on whole cells.
    face: Vec<Stroke>,
}

impl Glyph {
    fn of(rows: &[&str]) -> Glyph {
        let w = rows.iter().map(|r| r.len()).max().unwrap_or(0) as i16;
        let h = rows.len() as i16;
        let grid: Vec<Option<Role>> = rows
            .iter()
            .flat_map(|r| (0..w as usize).map(move |x| r.as_bytes().get(x) == Some(&b'#')))
            .map(|on| on.then_some(Role::Body))
            .collect();
        Glyph { w, h, px: creature::light(&grid, w, h, 0), face: Vec::new() }
    }

    fn at(&self, x: i16, y: i16) -> Option<Role> {
        (x >= 0 && y >= 0 && x < self.w && y < self.h)
            .then(|| self.px[(y * self.w + x) as usize])
            .flatten()
    }

    /// `rows` resized to `w`×`h` as a shape, nearest pixel, and lit after:
    /// a letter turning over keeps a rim on its own edges at every height.
    fn of_resized(rows: &[&str], w: i16, h: i16) -> Glyph {
        let src = Glyph::of(rows);
        let mut grid = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let sx = ((2 * x + 1) * src.w / (2 * w)).min(src.w - 1);
                let sy = ((2 * y + 1) * src.h / (2 * h)).min(src.h - 1);
                grid.push(src.px[(sy * src.w + sx) as usize].map(|_| Role::Body));
            }
        }
        Glyph { w, h, px: creature::light(&grid, w, h, 0), face: Vec::new() }
    }

    /// Squash and stretch: resampled to `w`×`h`, nearest pixel.
    fn resample(&self, w: i16, h: i16) -> Glyph {
        let mut px = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let sx = ((2 * x + 1) * self.w / (2 * w)).min(self.w - 1);
                let sy = ((2 * y + 1) * self.h / (2 * h)).min(self.h - 1);
                px.push(self.px[(sy * self.w + sx) as usize]);
            }
        }
        let face = self.face.iter().map(|s| Stroke {
            x: (2 * s.x + 1) * w / (2 * self.w),
            y: (2 * s.y + 1) * h / (2 * self.h),
            ..*s
        });
        Glyph { w, h, px, face: face.collect() }
    }

    fn of_picture(pic: &creature::Picture, face: Vec<Stroke>) -> Glyph {
        let px = (0..pic.h).flat_map(|y| (0..pic.w).map(move |x| pic.at(x, y))).collect();
        Glyph { w: pic.w, h: pic.h, px, face }
    }
}

fn shin_frame(fr: &Frame, theme: &Theme) -> Glyph {
    let (pic, face) = creature::figure(Size::Medium, fr, theme.block_gaps);
    Glyph::of_picture(&pic, face)
}

// -- the morph ------------------------------------------------------------------

/// The stage margin each side of the morph, so its swell has room.
const MPAD: i16 = 2;

/// The letter and the shin as distance fields on one stage (positive
/// inside). A frame of the morph is their blend: the stems swell, the gaps
/// close, the arms slide to where the shin keeps them.
struct Morph {
    w: i16,
    h: i16,
    letter: Vec<f32>,
    shin: Vec<f32>,
    top: i16,
}

fn morph() -> &'static Morph {
    static MORPH: OnceLock<Morph> = OnceLock::new();
    MORPH.get_or_init(|| {
        let letter = Glyph::of(SHIN);
        let (sw, sh, solid, top) = creature::silhouette(Size::Medium);
        let (w, h) = (sw + 2 * MPAD, sh + MPAD);
        // The letter stands a pixel in from the shin's left edge.
        let in_letter = |x: i16, y: i16| letter.at(x - MPAD - 1, y - MPAD).is_some();
        let in_shin = |x: i16, y: i16| {
            let (sx, sy) = (x - MPAD, y - MPAD);
            sx >= 0 && sy >= 0 && sx < sw && sy < sh && solid[(sy * sw + sx) as usize]
        };
        let field = |inside: &dyn Fn(i16, i16) -> bool| -> Vec<f32> {
            let mut d = Vec::with_capacity((w * h) as usize);
            for y in 0..h {
                for x in 0..w {
                    let me = inside(x, y);
                    let mut best = f32::MAX;
                    for yy in -4..h + 4 {
                        for xx in -4..w + 4 {
                            if inside(xx, yy) != me {
                                let (dx, dy) = (f32::from(xx - x), f32::from(yy - y));
                                best = best.min((dx * dx + dy * dy).sqrt());
                            }
                        }
                    }
                    d.push(if me { best - 0.5 } else { 0.5 - best });
                }
            }
            d
        };
        Morph { w, h, letter: field(&in_letter), shin: field(&in_shin), top: top + MPAD }
    })
}

/// The morph at `t`: the bottom rows lead, so the letter fills from the
/// bottom up, and past 1 the body (never the arms, whose heads would run
/// together) swells a pixel, a breath held.
fn morph_at(t: f32) -> Glyph {
    let m = morph();
    let mut grid = Vec::with_capacity((m.w * m.h) as usize);
    for y in 0..m.h {
        let lag = 0.3 * (1.0 - f32::from(y) / f32::from(m.h - 1));
        let te = ((t - lag) / 0.7).clamp(0.0, 1.0);
        let swell = if t > 1.0 && y >= m.top { 0.5 } else { 0.0 };
        for x in 0..m.w {
            let i = (y * m.w + x) as usize;
            let v = m.letter[i] + (m.shin[i] - m.letter[i]) * te + swell;
            grid.push((v > 0.0).then_some(Role::Body));
        }
    }
    Glyph { w: m.w, h: m.h, px: creature::light(&grid, m.w, m.h, m.top), face: Vec::new() }
}

// -- the storyboard ---------------------------------------------------------------

/// What the waking letter is in a beat.
#[derive(Debug, Clone, Copy)]
enum Hero {
    /// The letter, shivered `dx` and resampled to a size while it hops.
    Letter {
        dx: i16,
        size: Option<(i16, i16)>,
    },
    /// Turning over: the word's own letter (`over` false) or, once it has
    /// turned, the ש letter, at `size`. Aloft it turns about its middle;
    /// otherwise it stands on the line.
    Flip {
        over: bool,
        size: (i16, i16),
        aloft: bool,
    },
    Morph(f32),
    /// The shin, resampled: a landing's squash or a take-off's stretch.
    Squash(Frame, (i16, i16)),
    Shin(Frame),
}

/// One beat: how long it holds and what the screen shows.
#[derive(Debug, Clone, Copy)]
struct Beat {
    ms: u32,
    /// How far the word has come up out of the ground, 0 to 1.
    fade: f32,
    hero: Hero,
    /// The hero lifted, in pixels.
    dy: i16,
    /// The neighbours nudged aside, in pixels.
    push: i16,
    sparkle: Option<u8>,
    /// How many of the closing lines are up.
    tail: u8,
    /// While true, "any key skips" stands where the next words will come.
    skip: bool,
}

const fn face(eyes: Eyes, mouth: Mouth) -> Frame {
    creature::pose(eyes, mouth, 0, false, true)
}

fn storyboard(word: &Word) -> Vec<Beat> {
    let mut beats = Vec::new();
    let mut s = Beat {
        ms: 0,
        fade: 0.0,
        hero: Hero::Letter { dx: 0, size: None },
        dy: 0,
        push: 0,
        sparkle: None,
        tail: 0,
        skip: true,
    };
    let mut at = |ms: u32, change: &dyn Fn(&mut Beat)| {
        change(&mut s);
        s.ms = ms;
        beats.push(s);
    };
    let letter = |dx| Hero::Letter { dx, size: None };
    let asleep = |eyes, mouth| Hero::Shin(creature::pose(eyes, mouth, 0, false, false));

    // The word comes up out of the dark, right to left as it reads.
    for f in 1..=14u8 {
        at(70, &|b| b.fade = f32::from(f) / 14.0);
    }
    at(900, &|_| {});
    // The letter stirs, shivers, and takes a breath.
    at(200, &|b| b.dy = 1);
    at(160, &|b| b.dy = 0);
    at(700, &|_| {});
    for dx in [1, -1, 1, -1, 0] {
        at(60, &|b| b.hero = letter(dx));
    }
    at(250, &|_| {});
    if word.flips {
        // The m is the ש on its head: it crouches, springs, turns over in
        // the air and lands on its stems, the letter the breath starts from.
        // Both squashes stand on the line, and wide as they are they leave a
        // clear column each side.
        let flip = |over, size, aloft| Hero::Flip { over, size, aloft };
        at(90, &|b| b.hero = flip(false, (20, 13), false));
        at(80, &|b| {
            b.hero = flip(false, (17, 18), false);
            b.dy = 2;
        });
        at(70, &|b| {
            b.hero = flip(false, (18, 12), true);
            b.dy = 6;
        });
        at(70, &|b| {
            b.hero = flip(false, (18, 5), true);
            b.dy = 10;
        });
        at(70, &|b| {
            b.hero = flip(true, (18, 5), true);
            b.dy = 11;
        });
        at(70, &|b| {
            b.hero = flip(true, (18, 12), true);
            b.dy = 8;
        });
        at(80, &|b| {
            b.hero = flip(true, (18, 16), false);
            b.dy = 4;
        });
        at(80, &|b| {
            b.hero = flip(true, (17, 18), false);
            b.dy = 1;
        });
        at(100, &|b| {
            b.hero = flip(true, (20, 12), false);
            b.dy = 0;
        });
        at(90, &|b| b.hero = flip(true, (19, 17), false));
        at(450, &|b| b.hero = flip(true, (18, 16), false));
    }
    for (i, t) in [0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.82, 1.0, 1.1, 1.1, 1.0].into_iter().enumerate() {
        at(if i < 7 { 80 } else { 100 }, &|b| {
            b.hero = Hero::Morph(t);
            b.push = if t < 0.4 {
                0
            } else if t > 1.0 {
                2
            } else {
                1
            };
        });
    }
    // A face on the finished body, eyes shut, and mesimon is ready with it.
    at(160, &|b| {
        b.hero = asleep(Eyes::Closed, Mouth::None);
        b.tail = 1;
    });
    at(160, &|b| b.tail = 3);
    // Asleep, half awake, asleep again, and then awake at once.
    at(700, &|_| {});
    at(500, &|b| b.hero = asleep(Eyes::Lid, Mouth::Flat));
    at(350, &|b| b.hero = asleep(Eyes::Closed, Mouth::Flat));
    at(550, &|b| {
        b.hero = asleep(Eyes::Wide, Mouth::O);
        b.dy = 1;
    });
    at(100, &|b| {
        b.hero = asleep(Eyes::Blink, Mouth::Flat);
        b.dy = 0;
    });
    // Who is this? One neighbour, the other; then you, and a blush.
    let looking = |look| Hero::Shin(creature::pose(Eyes::Open, Mouth::Flat, look, false, false));
    at(650, &|b| b.hero = looking(-1));
    at(200, &|b| b.hero = looking(0));
    at(650, &|b| b.hero = looking(1));
    at(100, &|b| b.hero = asleep(Eyes::Blink, Mouth::Flat));
    at(500, &|b| b.hero = Hero::Shin(face(Eyes::Open, Mouth::Smile)));
    let wave = Hero::Shin(creature::pose(Eyes::Open, Mouth::Grin, 0, true, true));
    let grin = Hero::Shin(face(Eyes::Open, Mouth::Grin));
    at(280, &|b| b.hero = wave);
    at(200, &|b| b.hero = grin);
    at(280, &|b| b.hero = wave);
    at(400, &|b| b.hero = grin);
    // A happy hop with a sparkle.
    let happy = face(Eyes::Happy, Mouth::Grin);
    at(90, &|b| b.hero = Hero::Squash(happy, (22, 14)));
    at(90, &|b| {
        b.hero = Hero::Squash(happy, (19, 18));
        b.dy = 3;
    });
    at(110, &|b| {
        b.hero = Hero::Shin(happy);
        b.dy = 7;
        b.sparkle = Some(0);
    });
    at(140, &|b| b.dy = 8);
    at(110, &|b| {
        b.dy = 6;
        b.sparkle = Some(1);
    });
    at(90, &|b| {
        b.hero = Hero::Squash(happy, (19, 18));
        b.dy = 2;
    });
    at(110, &|b| {
        b.hero = Hero::Squash(happy, (22, 14));
        b.dy = 0;
        b.sparkle = Some(0);
    });
    at(700, &|b| {
        b.hero = Hero::Shin(happy);
        b.sparkle = Some(1);
    });
    at(500, &|b| {
        b.hero = Hero::Shin(face(Eyes::Happy, Mouth::Smile));
        b.sparkle = None;
    });
    at(150, &|b| b.hero = Hero::Shin(face(Eyes::Blink, Mouth::Grin)));
    at(400, &|b| b.hero = Hero::Shin(face(Eyes::Open, Mouth::Smile)));
    at(300, &|b| b.skip = false);
    beats
}

fn total(beats: &[Beat]) -> u64 {
    beats.iter().map(|b| u64::from(b.ms)).sum()
}

/// The beat `ms` in, or `None` once the storyboard is over.
fn beat_at(beats: &[Beat], ms: u64) -> Option<Beat> {
    let mut t = ms;
    for b in beats {
        if t < u64::from(b.ms) {
            return Some(*b);
        }
        t -= u64::from(b.ms);
    }
    None
}

// -- one frame ------------------------------------------------------------------

/// Five rows of headroom for the hop, eight for the word and three for the
/// ן's stem, a blank, and the closing lines under it.
const HEAD: u16 = 5;
const LINE_A: u16 = 17;
const LINE_B: u16 = 19;
/// The rows it draws in, centred on the board's screen.
const ROWS: u16 = LINE_B + 1;
/// Room for the whole of `word`: below this nothing plays and nothing is
/// marked, so a bigger terminal plays it.
fn fits(word: &Word, cols: u16, rows: u16) -> bool {
    cols >= word.min_cols && rows >= ROWS + 2
}

const TAGLINE: &str = "a terminal kanban board that runs your coding agents";
const OPENS: &str = "enter opens your board";
const SKIPS: &str = "any key skips";

/// Draw `word` at `beat` into `area`, the block centred in it.
fn render(
    buf: &mut Buffer,
    area: Rect,
    word: &Word,
    beat: &Beat,
    theme: &Theme,
    ink: &CreatureInk,
) {
    // The page's ground first, as the board's own frames begin: a dark theme
    // on a white terminal wrote its cream words on the white (T-2181).
    if let Some(bg) = theme.bg {
        buf.set_style(area, Style::default().bg(bg));
    }
    picture(buf, area, word, beat, theme, ink);
}

/// The picture and its words, on whatever ground is there.
fn picture(
    buf: &mut Buffer,
    area: Rect,
    word: &Word,
    beat: &Beat,
    theme: &Theme,
    ink: &CreatureInk,
) {
    let rows = ROWS;
    let top = area.y + area.height.saturating_sub(rows) / 2;
    let canvas = || creature::Canvas::new(area.width as i16, rows as i16 * 2);
    let (mut cv, mut hopping) = (canvas(), canvas());
    // In whole cells the hero hops by whole rows, on a canvas of its own: a
    // shin between two rows would be drawn from other rows of its pixels.
    let (dy, up) =
        if theme.block_gaps { (0, (beat.dy * 3 + 4).div_euclid(8)) } else { (beat.dy, 0) };
    let put = |cv: &mut creature::Canvas, g: &Glyph, x0: i16, y0: i16, keep: f32| {
        for y in 0..g.h {
            for x in 0..g.w {
                if let Some(role) = g.at(x, y) {
                    cv.put(x0 + x, y0 + y, role, keep);
                }
            }
        }
        for s in &g.face {
            cv.write(Stroke { x: x0 + s.x, y: y0 + s.y, ..*s }, keep);
        }
    };
    // The word's bottom pixel row.
    let base = (HEAD as i16 + 8) * 2 - 1;
    let n = word.letters.len();
    let mut x = (area.width as i16 - word.width()) / 2;
    let mut marks: Vec<(i16, i16, char)> = Vec::new();
    for (i, rows) in word.letters.iter().enumerate() {
        let g = Glyph::of(rows);
        let at = x;
        x += g.w + GAP;
        // The way it reads, each letter a little after the one before it.
        let order = if word.rtl { n - 1 - i } else { i } as f32;
        let keep = (beat.fade * (1.0 + (n as f32 - 1.0) * 0.5) - order * 0.5).clamp(0.0, 1.0);
        if keep <= 0.0 {
            continue;
        }
        if i != word.hero {
            let nudge = if i < word.hero { -beat.push } else { beat.push };
            // Every letter hangs from the same top line: the י stays up there
            // and the ן's stem runs on below; the i's dot stands over it.
            put(&mut cv, &g, at + nudge, base + 1 - 16 - word.above[i], keep);
            continue;
        }
        let mut aloft = false;
        let (pic, ox) = match beat.hero {
            Hero::Letter { dx, size } => {
                let p = match size {
                    Some((w, h)) => g.resample(w, h),
                    None => g,
                };
                let ox = (LETTER_W - p.w) / 2 + dx;
                (p, ox)
            }
            Hero::Flip { over, size: (w, h), aloft: up } => {
                aloft = up;
                let p = Glyph::of_resized(if over { SHIN } else { rows }, w, h);
                let ox = (LETTER_W - p.w) / 2;
                (p, ox)
            }
            Hero::Morph(t) => (morph_at(t), -1 - MPAD),
            Hero::Squash(fr, (w, h)) => {
                let p = shin_frame(&fr, theme);
                // A stretch of two pixels costs a whole cell its middle stem.
                let stretched = theme.block_gaps && h > p.h;
                let p = if stretched { p } else { p.resample(w, h) };
                let ox = -1 + (20 - p.w) / 2;
                (p, ox)
            }
            Hero::Shin(fr) => (shin_frame(&fr, theme), -1),
        };
        // A letter turning in the air keeps its middle where the standing
        // letter's was; everything else stands on the line.
        let y = if aloft { base + 1 - 16 + (16 - pic.h) / 2 - dy } else { base + 1 - pic.h - dy };
        put(if up == 0 { &mut cv } else { &mut hopping }, &pic, at + ox, y, keep);
        if let Some(s) = beat.sparkle {
            let (bx, row) = (at - 1, (base + 1 - 16 - beat.dy).div_euclid(2));
            let spots = if s == 0 { [(-2, 3), (21, 1)] } else { [(-2, 1), (21, 3)] };
            for (c, r) in spots {
                marks.push((bx + c, row + r, if s == 0 { '✦' } else { '✧' }));
            }
        }
    }
    // Pixels to half blocks, as the shin's own stage does.
    let (origin, ground) = (Position::new(area.x, top), base + 1);
    cv.blit(buf, origin, (ground / 2, ground), ink, theme);
    if up != 0 {
        hopping.blit(buf, origin, (ground / 2 - up, ground), ink, theme);
    }
    for (c, r, ch) in marks {
        if c < 0 || r < 0 {
            continue;
        }
        let at = Position::new(area.x + c as u16, top + r as u16);
        if buf.area.contains(at) && buf[at].symbol() == " " {
            buf[at].set_char(ch).set_style(Style::default().fg(ink.calm));
        }
    }
    let text = |buf: &mut Buffer, col: u16, row: u16, s: &str, style: Style| {
        if row < rows && (col as usize + s.chars().count()) <= area.width as usize {
            buf.set_string(area.x + col, top + row, s, style);
        }
    };
    let centre = |s: &str| (area.width.saturating_sub(s.chars().count() as u16)) / 2;
    if beat.tail >= 1 {
        text(buf, centre(TAGLINE), LINE_A, TAGLINE, theme.base());
    }
    if beat.tail >= 3 {
        text(buf, centre(OPENS), LINE_B, OPENS, theme.quiet_words());
    }
    // The hint holds the place of the words; once they are up, enter is the
    // way on.
    if beat.skip && beat.fade > 0.0 && beat.tail == 0 {
        text(buf, centre(SKIPS), LINE_A, SKIPS, theme.quiet_words());
    }
}

// -- playing it -------------------------------------------------------------------

/// How the person saw it: to its last frame, or cut short by a key. Either
/// is seen, and the marker says which.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    Played,
    Skipped,
}

/// Ctrl+C, which raw mode turns into a key: the way out, at once.
fn is_interrupt(&(code, mods): &crate::osc::RawKey) -> bool {
    code == KeyCode::Char('c') && mods.contains(KeyModifiers::CONTROL)
}

/// Play the storyboard on `term`, `pace` times as fast as it was cut. A key
/// skips to its end, where the shin keeps the seat's invitation until a key
/// opens the board; Ctrl+C opens it at once. The marker is written the
/// moment it is seen, so a run killed before that plays again. `swallow`
/// keeps a late answer to the colour query, which is not a person, from
/// skipping anything.
fn play<B: Backend<Error = io::Error>>(
    term: &mut Terminal<B>,
    word: &Word,
    theme: &Theme,
    ink: &CreatureInk,
    marker: Option<&Path>,
    pace: u64,
    swallow: &mut ReplySwallow,
) -> io::Result<()> {
    let beats = storyboard(word);
    let end = total(&beats);
    let last = *beats.last().expect("a storyboard has beats");
    let start = Instant::now();
    let mut ahead = 0u64;
    let mut seen = None;
    loop {
        let ms = start.elapsed().as_millis() as u64 * pace + ahead;
        let beat = beat_at(&beats, ms).unwrap_or_else(|| Beat {
            hero: Hero::Shin(*creature::frame_at(Size::Medium, Anim::Seat, ms - end)),
            ..last
        });
        term.draw(|f| {
            let area = f.area();
            render(f.buffer_mut(), area, word, &beat, theme, ink);
        })?;
        if ms >= end && seen.is_none() {
            seen = Some(Seen::Played);
            marker.inspect(|m| mark(m, Seen::Played));
        }
        if !event::poll(Duration::from_millis(25))? {
            continue;
        }
        let Event::Key(key) = event::read()? else { continue };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        let crate::osc::Feed::Pass(keys) = swallow.feed(key.code, key.modifiers) else {
            continue;
        };
        if keys.is_empty() {
            continue;
        }
        if seen.is_none() {
            seen = Some(Seen::Skipped);
            marker.inspect(|m| mark(m, Seen::Skipped));
        }
        if ms >= end || keys.iter().any(is_interrupt) {
            return Ok(());
        }
        ahead = end.saturating_sub(start.elapsed().as_millis() as u64 * pace);
    }
}

/// `~/.local/state/mesimon/welcomed`: at the state root beside `prefs.json`,
/// keyed off `HOME` as it is, because the intro is the machine's, not a
/// board's.
fn marker_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".local/state/mesimon/welcomed"))
}

/// `played board <version>` or `skipped board <version>`: where it was seen
/// and how. A marker that cannot be written plays it again next time, which
/// is the lesser harm.
fn mark(path: &Path, how: Seen) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let how = match how {
        Seen::Played => "played",
        Seen::Skipped => "skipped",
    };
    let _ = std::fs::write(path, format!("{how} board {}\n", env!("CARGO_PKG_VERSION")));
}

/// Whether the marker says it was seen. Before T-903 it read `mesimon
/// <version>` and was written before the intro played, so an install whose
/// intro hung counted as seen; that marker is not believed, and everyone
/// who had one sees it once more on the next board.
fn seen(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .is_ok_and(|s| matches!(s.split_whitespace().next(), Some("played" | "skipped")))
}

/// What `MESIMON_ANIMATE` asks of this launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ask {
    /// Unset or any other value: the once-per-machine rule.
    Nothing,
    /// `1`: play it, in this computer's word.
    Again,
    /// `en` or `he`: play it, in that word.
    In(Lang),
}

/// `MESIMON_ANIMATE`'s value: `1`, `en` or `he` and nothing else asks.
pub(crate) fn animate_asked(value: Option<&std::ffi::OsStr>) -> Ask {
    match value.and_then(|v| v.to_str()) {
        Some("1") => Ask::Again,
        Some("en") => Ask::In(Lang::English),
        Some("he") => Ask::In(Lang::Hebrew),
        _ => Ask::Nothing,
    }
}

// -- which word -------------------------------------------------------------------

/// Which word plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lang {
    Hebrew,
    English,
}

impl Lang {
    fn word(self) -> &'static Word {
        match self {
            Lang::Hebrew => &HEBREW,
            Lang::English => &ENGLISH,
        }
    }

    /// This computer's: Hebrew where its clock is Israel's, English
    /// everywhere else and wherever that cannot be read. Read in this
    /// process when the intro is due, from four variables and two fixed
    /// system files; nothing is kept, logged or sent.
    fn of_computer() -> Lang {
        let var = |k: &str| std::env::var_os(k).map(|v| v.to_string_lossy().into_owned());
        let tz = var("TZ");
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"].map(var);
        Lang::of_clock(
            tz.as_deref(),
            || std::fs::read_link("/etc/localtime").ok(),
            etc_timezone,
            locale.each_ref().map(|l| l.as_deref()),
        )
    }

    /// The rule over what the computer says: `tz` as `TZ` holds it, `link`
    /// reading where `/etc/localtime` points (asked only when `TZ` leaves
    /// the zone to the system), `timezone` reading `/etc/timezone` (asked
    /// only when neither names a zone), `locale` as `LC_ALL`, `LC_CTYPE`
    /// and `LANG` hold them.
    fn of_clock(
        tz: Option<&str>,
        link: impl FnOnce() -> Option<PathBuf>,
        timezone: impl FnOnce() -> Option<String>,
        locale: [Option<&str>; 3],
    ) -> Lang {
        // `TZ` names the zone, unless it names the system's own file. Only
        // its words are read, never a file it names. An empty one is UTC,
        // and a POSIX rule (`IST-2IDT,M3.5.5,M10.5.0`) tells an offset, not
        // a place: both are English.
        let tz = tz.map(|t| t.strip_prefix(':').unwrap_or(t));
        if let Some(zone) = tz.filter(|t| *t != "/etc/localtime") {
            return Lang::of_zone(zone);
        }
        if let Some(link) = link() {
            return Lang::of_zone(&link.to_string_lossy());
        }
        if let Some(zone) = timezone().filter(|z| !z.is_empty()) {
            return Lang::of_zone(&zone);
        }
        // No zone to read: the first locale set, by its region alone.
        let first = locale.into_iter().flatten().find(|l| !l.is_empty());
        let region = first.and_then(|l| l.split(['.', '@']).next()?.split_once('_'));
        match region {
            Some((_, "IL")) => Lang::Hebrew,
            _ => Lang::English,
        }
    }

    /// A zone by its name or its file's path: Israel's by whole path
    /// components, its old aliases `Asia/Tel_Aviv` and `Israel` included.
    fn of_zone(zone: &str) -> Lang {
        let parts: Vec<&str> = zone.split('/').collect();
        let israel = parts.ends_with(&["Asia", "Jerusalem"])
            || parts.ends_with(&["Asia", "Tel_Aviv"])
            || parts.last() == Some(&"Israel");
        if israel {
            Lang::Hebrew
        } else {
            Lang::English
        }
    }
}

/// `/etc/timezone`'s zone name, from a regular file no longer than a name
/// can be; anything else names nothing.
fn etc_timezone() -> Option<String> {
    use std::io::Read;
    const MAX: u64 = 256;
    let path = Path::new("/etc/timezone");
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path).ok()?.take(MAX).read_to_string(&mut text).ok()?;
    Some(text.lines().next().unwrap_or("").trim().to_string())
}

/// Whether it plays, and with which marker to write once seen: the
/// machine's when it never saw it, none when it did and `animate` asked for
/// it anyway, so a replay leaves the marker as it was.
fn marker_to_write(path: PathBuf, animate: bool) -> Option<Option<PathBuf>> {
    match (seen(&path), animate) {
        (false, _) => Some(Some(path)),
        (true, true) => Some(None),
        (true, false) => None,
    }
}

/// Whether this machine is still to see it (or `ask` asks), in which
/// word, and in this terminal. The word is the computer's unless `ask`
/// names one, read only once everything else says it plays.
fn due(theme: &Theme, ask: Ask) -> Option<(Option<PathBuf>, CreatureInk, &'static Word)> {
    let marker = marker_to_write(marker_path()?, ask != Ask::Nothing)?;
    if !io::stdout().is_terminal() {
        return None;
    }
    let ink = theme.creature_ink(false)?;
    let word = match ask {
        Ask::In(lang) => lang,
        Ask::Nothing | Ask::Again => Lang::of_computer(),
    }
    .word();
    let (cols, rows) = ratatui::crossterm::terminal::size().ok()?;
    fits(word, cols, rows).then_some((marker, ink, word))
}

/// The board's turn, before its first frame: the intro fullscreen, once,
/// or on every launch `ask` asks.
pub(crate) fn before_board<B: Backend<Error = io::Error>>(
    term: &mut Terminal<B>,
    theme: &Theme,
    ask: Ask,
    swallow: &mut ReplySwallow,
) -> io::Result<()> {
    road(term, theme, 1, ask, swallow)
}

fn road<B: Backend<Error = io::Error>>(
    term: &mut Terminal<B>,
    theme: &Theme,
    pace: u64,
    ask: Ask,
    swallow: &mut ReplySwallow,
) -> io::Result<()> {
    let Some((marker, ink, word)) = due(theme, ask) else { return Ok(()) };
    term.hide_cursor()?;
    // A terminal it cannot read keys from ends it unmarked; the board's own
    // loop is what says so.
    let _ = play(term, word, theme, &ink, marker.as_deref(), pace, swallow);
    crate::quiet::clear(term)
}

/// `mesimon welcome`, which an `install.sh` from before T-903 runs after an
/// install, though only while `--help` lists it, which it no longer does.
/// The intro is the first board's alone now, so this plays nothing and
/// exits 1, and that installer prints its own picture and `next:` lines.
pub fn welcome_command() -> i32 {
    1
}

/// The actual opening animations, both words, exported by the terminal
/// replay test.
#[cfg(test)]
pub(crate) fn comparison_frames(theme: &Theme, w: u16, h: u16) -> Vec<(String, u64, Buffer)> {
    let Some(ink) = theme.creature_ink(false) else { return Vec::new() };
    let area = Rect::new(0, 0, w, h);
    let mut out = Vec::new();
    for (name, word) in [("opening animation", &HEBREW), ("English opening animation", &ENGLISH)] {
        if !fits(word, w, h) {
            continue;
        }
        out.extend(storyboard(word).into_iter().enumerate().map(|(i, beat)| {
            let mut buf = Buffer::empty(area);
            render(&mut buf, area, word, &beat, theme, &ink);
            (format!("{name} {}", i + 1), u64::from(beat.ms), buf)
        }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Flavor, Profile};
    use ratatui::style::Color;

    fn draw(word: &Word, beat: &Beat, w: u16, h: u16) -> Buffer {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let ink = theme.creature_ink(false).expect("truecolor draws the shin");
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        render(&mut buf, area, word, beat, &theme, &ink);
        buf
    }

    fn screen(word: &Word, beat: &Beat, w: u16, h: u16) -> String {
        let buf = draw(word, beat, w, h);
        (0..h)
            .map(|y| {
                let row: String = (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect();
                row.trim_end().to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn golden(name: &str, got: &str) {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/golden").join(name);
        if std::env::var_os("MESIMON_UPDATE_GOLDEN").is_some() {
            std::fs::write(&path, got).expect("write golden");
            return;
        }
        let want = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(want == got, "{} drifted; review + MESIMON_UPDATE_GOLDEN=1\n{got}", path.display());
    }

    /// Its words and its letters read on a white terminal in every theme
    /// and depth (T-2181), on the ground the cells really have; a dark
    /// theme brings its own page. The dark themes' prompt keeps its ink.
    #[test]
    fn the_opening_reads_on_a_white_terminal_and_on_a_black_one() {
        use crate::live::{contrast, fixed_rgb, indexed_rgb};
        use crate::theme::Ground;
        let rgb = |c: Color, unset: (u8, u8, u8)| match c {
            Color::Reset => unset,
            Color::Indexed(n) if n < 16 => fixed_rgb(indexed_rgb(n)).unwrap(),
            c => fixed_rgb(c).unwrap(),
        };
        let area = Rect::new(0, 0, 120, 30);
        let (white, black) = ((255, 255, 255), (0, 0, 0));
        let profiles = [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Ansi8];
        for (paper, words_on_it) in [(white, black), (black, white)] {
            for (profile, flavor) in profiles.into_iter().flat_map(|p| Flavor::ALL.map(|f| (p, f)))
            {
                let theme = Theme::new(flavor, profile)
                    .on_terminal(Some(Color::Rgb(paper.0, paper.1, paper.2)), Ground::Light);
                let ink = theme.creature_ink(false).unwrap();
                let beats = storyboard(&ENGLISH);
                let skip = beats.iter().rfind(|b| b.skip && b.fade > 0.0 && b.tail == 0).unwrap();
                for (beat, words) in
                    [(beats.last().unwrap(), &[TAGLINE, OPENS][..]), (skip, &[SKIPS])]
                {
                    let mut buf = Buffer::empty(area);
                    render(&mut buf, area, &ENGLISH, beat, &theme, &ink);
                    let what = format!("{flavor:?} {profile:?} on {paper:?}");
                    let page = theme.bg.unwrap_or(Color::Reset);
                    assert_eq!(buf[(0, 0)].bg, page, "{what}: the page is painted");
                    for &said in words {
                        let row =
                            |y| -> String { (0..120).map(|x| buf[(x, y)].symbol()).collect() };
                        let (y, x) = (0..30)
                            .find_map(|y| row(y).find(said).map(|x| (y, x as u16)))
                            .unwrap_or_else(|| panic!("{what}: no {said}"));
                        let cell = &buf[(x, y)];
                        let ratio = contrast(rgb(cell.fg, words_on_it), rgb(cell.bg, paper));
                        let floor = match (said == TAGLINE, theme.ground()) {
                            (true, _) => 7.0,
                            (_, Ground::Light) => 3.9,
                            // The dark themes' own quiet ink, on their page.
                            (_, Ground::Dark) => 2.0,
                        };
                        assert!(ratio >= floor, "{what} {said:?}: {ratio:.2}:1");
                    }
                    // No pixel of a letter is the paper's own colour.
                    for c in [ink.hi, ink.body, ink.shade, ink.deep] {
                        let ratio = contrast(rgb(c, words_on_it), rgb(page, paper));
                        assert!(ratio >= 1.4, "{what} {c:?}: {ratio:.2}:1");
                    }
                }
            }
        }
    }

    #[test]
    fn every_intro_solid_pixel_fills_the_cell_background() {
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let ink = theme.creature_ink(false).unwrap();
        let area = Rect::new(0, 0, 110, 24);
        let mut solids = 0;
        for (word, beat) in [&HEBREW, &ENGLISH]
            .into_iter()
            .flat_map(|w| storyboard(w).into_iter().map(move |b| (w, b)))
        {
            let mut buf = Buffer::empty(area);
            render(&mut buf, area, word, &beat, &theme, &ink);
            for cell in &buf.content {
                if cell.symbol() == "█" {
                    solids += 1;
                    assert_eq!(cell.bg, cell.fg);
                    assert_ne!(cell.bg, Color::Reset);
                }
            }
        }
        assert!(solids > 0);
    }

    #[test]
    fn the_word_ends_with_the_shin_in_it_where_the_letter_stood() {
        let beats = storyboard(&HEBREW);
        let last = *beats.last().expect("beats");
        golden("intro-board-end.txt", &screen(&HEBREW, &last, 100, 24));
        // Mid-breath: the letter half way to the shin.
        let mid = beats.iter().find(|b| matches!(b.hero, Hero::Morph(t) if t == 0.5));
        golden("intro-morph.txt", &screen(&HEBREW, mid.expect("a mid-morph beat"), 100, 24));
    }

    /// T-1979: the English word's m turns over, edge on at the top of its
    /// leap, and ends as the shin where the m stood.
    #[test]
    fn the_english_m_turns_over_and_ends_as_the_shin() {
        let beats = storyboard(&ENGLISH);
        let w = ENGLISH.min_cols;
        golden("intro-en-end.txt", &screen(&ENGLISH, beats.last().expect("beats"), w, 24));
        let edge =
            beats.iter().find(|b| matches!(b.hero, Hero::Flip { over: true, size: (_, 5), .. }));
        golden("intro-en-flip.txt", &screen(&ENGLISH, edge.expect("an edge-on beat"), w, 24));
        let mid = beats.iter().find(|b| matches!(b.hero, Hero::Morph(t) if t == 0.5));
        golden("intro-en-morph.txt", &screen(&ENGLISH, mid.expect("a mid-morph beat"), w, 24));
    }

    /// The m is the ש letter upside down, so its flip lands on exactly the
    /// letter the breath starts from, and from there the English intro is
    /// the Hebrew one, beat for beat.
    #[test]
    fn the_m_is_the_shin_upside_down() {
        let reversed: Vec<&str> = SHIN.iter().rev().copied().collect();
        assert_eq!(M, reversed.as_slice());
        let (en, he) = (storyboard(&ENGLISH), storyboard(&HEBREW));
        let morph = en.iter().position(|b| matches!(b.hero, Hero::Morph(_))).expect("a breath");
        let Hero::Flip { over: true, size: (18, 16), aloft: false } = en[morph - 1].hero else {
            panic!("the flip does not land standing: {:?}", en[morph - 1].hero);
        };
        let landed = Glyph::of_resized(SHIN, 18, 16);
        assert_eq!(landed.px, Glyph::of(SHIN).px, "the landed m is the ש letter, lit the same");
        let flips = en.iter().filter(|b| matches!(b.hero, Hero::Flip { .. })).count();
        assert_eq!(en.len(), he.len() + flips, "the flip is all English adds");
        let tail = |b: &[Beat], from: usize| format!("{:?}", &b[from..]);
        let he_morph = he.iter().position(|b| matches!(b.hero, Hero::Morph(_))).expect("a breath");
        assert_eq!(tail(&en, morph), tail(&he, he_morph), "the breath on is the Hebrew's");
    }

    /// The flip's squashes stand on the line, its turns stay in the
    /// headroom, and no pose touches a neighbour.
    #[test]
    fn the_flip_stands_on_the_line_and_clears_its_neighbours() {
        let base = (HEAD as i16 + 8) * 2 - 1;
        for b in storyboard(&ENGLISH) {
            let Hero::Flip { size: (w, h), aloft, .. } = b.hero else { continue };
            let ox = (LETTER_W - w) / 2;
            assert!(ox >= 1 - GAP && ox + w < LETTER_W + GAP, "{w} wide leaves no clear column");
            let bottom =
                if aloft { base + 1 - 16 + (16 - h) / 2 - b.dy + h - 1 } else { base - b.dy };
            if !aloft && b.dy == 0 {
                assert_eq!(bottom, base, "a squash floats");
            }
            assert!(bottom <= base, "{:?} sinks below the line", b.hero);
            let top = bottom - h + 1;
            assert!(top >= 0, "{:?} leaves the stage", b.hero);
        }
        // And on screen: the landing's columns end one short of the o.
        let beats = storyboard(&ENGLISH);
        let land =
            beats.iter().find(|b| matches!(b.hero, Hero::Flip { over: true, size: (20, 12), .. }));
        let s = screen(&ENGLISH, land.expect("a landing"), ENGLISH.min_cols, 24);
        assert!(
            s.lines().all(|l| !l.contains("█████████████████████")),
            "the landing joins a neighbour\n{s}"
        );
    }

    /// A letter turning over is lit after it is resized: its bottom row is
    /// all deep edge and its top row all rim, at every height of the turn.
    #[test]
    fn a_turning_letter_is_lit_at_its_own_height() {
        for rows in [M, SHIN] {
            for h in [5, 12, 13, 17, 18] {
                let g = Glyph::of_resized(rows, 18, h);
                let row = |y: i16| (0..g.w).filter_map(|x| g.at(x, y)).collect::<Vec<_>>();
                assert!(
                    row(h - 1).iter().all(|&r| r == Role::Deep),
                    "{h} rows: the bottom edge is lost"
                );
                assert!(row(0).iter().all(|&r| r == Role::Hi), "{h} rows: the top rim is lost");
            }
        }
    }

    #[test]
    fn the_morph_starts_on_the_letter_and_ends_on_the_shin() {
        let m = morph();
        let solid = |g: &Glyph| g.px.iter().map(Option::is_some).collect::<Vec<_>>();
        let letter = Glyph::of(SHIN);
        let want: Vec<bool> = (0..m.h)
            .flat_map(|y| (0..m.w).map(move |x| (x, y)))
            .map(|(x, y)| letter.at(x - MPAD - 1, y - MPAD).is_some())
            .collect();
        assert_eq!(solid(&morph_at(0.0)), want, "t = 0 is the letter");
        let (sw, sh, body, _) = creature::silhouette(Size::Medium);
        let want: Vec<bool> = (0..m.h)
            .flat_map(|y| (0..m.w).map(move |x| (x, y)))
            .map(|(x, y)| {
                let (sx, sy) = (x - MPAD, y - MPAD);
                sx >= 0 && sy >= 0 && sx < sw && sy < sh && body[(sy * sw + sx) as usize]
            })
            .collect();
        assert_eq!(solid(&morph_at(1.0)), want, "t = 1 is the shin");
    }

    #[test]
    fn the_storyboard_is_short_and_says_ready_as_the_morph_ends() {
        for word in [&HEBREW, &ENGLISH] {
            let beats = storyboard(word);
            let ms = total(&beats);
            assert!((10_000..16_000).contains(&ms), "{ms} ms");
            let ready = beats.iter().position(|b| b.tail > 0).expect("its words come");
            assert!(matches!(beats[ready - 1].hero, Hero::Morph(t) if t == 1.0));
            assert!(matches!(beats[ready].hero, Hero::Shin(_)), "a face with the words");
            assert!(!beats.last().expect("beats").skip, "the hint is gone at the end");
        }
        assert_eq!(total(&storyboard(&HEBREW)), 13_020, "the Hebrew intro's length");
        assert_eq!(total(&storyboard(&ENGLISH)), 14_270, "the Hebrew's and the flip's");
    }

    /// The pixels of a screen, as cells from the word's left edge and the
    /// block's top row: what a clipped pose would lose.
    fn pixels(word: &Word, beat: &Beat, w: u16, h: u16) -> Vec<(i32, i32, String)> {
        let buf = draw(word, beat, w, h);
        let (x0, y0) = ((i32::from(w) - i32::from(word.width())) / 2, i32::from((h - ROWS) / 2));
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let sym = buf[(x, y)].symbol();
                if ["█", "▀", "▄", "✦", "✧"].contains(&sym) {
                    px.push((i32::from(x) - x0, i32::from(y) - y0, sym.to_string()));
                }
            }
        }
        px
    }

    #[test]
    fn it_plays_only_where_the_word_fits() {
        for word in [&HEBREW, &ENGLISH] {
            let min = word.min_cols;
            assert!(fits(word, min, 22));
            assert!(!fits(word, min - 1, 40));
            assert!(!fits(word, 160, 21));
            assert!(word.width() + 6 <= min as i16);
            // Every frame at the narrowest is the wide one's, pixel for
            // pixel: nothing of the word, its nudge or its sparkles clipped.
            for b in storyboard(word) {
                assert_eq!(pixels(word, &b, min, 22), pixels(word, &b, 160, 40), "{:?}", b.hero);
            }
        }
        assert_eq!(HEBREW.min_cols, 88);
        assert_eq!(ENGLISH.min_cols, 107);
    }

    /// T-1979: the clock decides, read as words; the locale only when no
    /// zone can be read; nothing readable is English.
    #[test]
    fn the_clock_says_which_word() {
        use Lang::{English as En, Hebrew as He};
        let no_locale: [Option<&str>; 3] = [None, None, None];
        let link = |p: &'static str| Some(Path::new(p));
        let case =
            |tz: Option<&str>, l: Option<&Path>, tzfile: Option<&str>, loc: [Option<&str>; 3]| {
                Lang::of_clock(tz, || l.map(Path::to_path_buf), || tzfile.map(str::to_string), loc)
            };
        // The zone, by name, path or alias, with or without the colon.
        for tz in [
            "Asia/Jerusalem",
            ":Asia/Jerusalem",
            "Asia/Tel_Aviv",
            "Israel",
            ":Israel",
            "/usr/share/zoneinfo/Asia/Jerusalem",
            ":/usr/share/zoneinfo/posix/Asia/Jerusalem",
            "/var/db/timezone/zoneinfo/Israel",
        ] {
            assert_eq!(case(Some(tz), None, None, no_locale), He, "{tz}");
        }
        // Any other zone, UTC, an empty TZ (UTC), a POSIX rule, a near miss
        // or garbage is English, whatever the host or the locale says.
        let israeli = [None, None, Some("he_IL.UTF-8")];
        for tz in [
            "Europe/Berlin",
            "UTC",
            "",
            ":",
            "IST-2IDT,M3.5.5,M10.5.0",
            "Asia/Jerusalem2",
            "Jerusalem",
            "Asia/Jerusalem/",
            "XAsia/Jerusalem",
            "Asia\\Jerusalem",
            "\u{0}",
        ] {
            assert_eq!(
                case(Some(tz), link("/usr/share/zoneinfo/Asia/Jerusalem"), Some("Israel"), israeli),
                En,
                "{tz:?}"
            );
        }
        // TZ naming the system's own file reads the system's link.
        for tz in [":/etc/localtime", "/etc/localtime"] {
            assert_eq!(
                case(Some(tz), link("/var/db/timezone/zoneinfo/Asia/Jerusalem"), None, no_locale),
                He
            );
            assert_eq!(case(Some(tz), link("/usr/share/zoneinfo/UTC"), None, israeli), En);
        }
        // The link: this Mac's, a Linux relative one, a foreign one.
        assert_eq!(
            case(None, link("/var/db/timezone/zoneinfo/Asia/Jerusalem"), None, no_locale),
            He
        );
        assert_eq!(case(None, link("../usr/share/zoneinfo/Asia/Jerusalem"), None, no_locale), He);
        assert_eq!(case(None, link("../usr/share/zoneinfo/Etc/UTC"), None, israeli), En);
        // No link (a copied or missing file): /etc/timezone, then the locale.
        assert_eq!(case(None, None, Some("Asia/Jerusalem"), no_locale), He);
        assert_eq!(case(None, None, Some("America/New_York"), israeli), En);
        assert_eq!(case(None, None, Some(""), israeli), He, "an empty file names nothing");
        let asked = std::cell::Cell::new(false);
        let l = Lang::of_clock(
            None,
            || Some(PathBuf::from("/usr/share/zoneinfo/Israel")),
            || {
                asked.set(true);
                None
            },
            no_locale,
        );
        assert!(l == He && !asked.get(), "/etc/timezone read though the link named a zone");
        // A TZ that names a zone reads no system file at all.
        let read = std::cell::Cell::new(false);
        let link = || -> Option<PathBuf> {
            read.set(true);
            None
        };
        let tzfile = || -> Option<String> {
            read.set(true);
            None
        };
        let l = Lang::of_clock(Some("Europe/Berlin"), link, tzfile, israeli);
        assert!(l == En && !read.get(), "a system file read though TZ named the zone");
        // The locale: the first one set, by its exact region.
        for loc in [
            [None, None, Some("he_IL.UTF-8")],
            [Some("en_IL"), None, None],
            [None, Some("ar_IL.UTF-8@x"), Some("C")],
            [Some(""), None, Some("he_IL")],
        ] {
            assert_eq!(case(None, None, None, loc), He, "{loc:?}");
        }
        for loc in [
            [Some("C"), None, Some("he_IL.UTF-8")],
            [None, Some("en_US.UTF-8"), Some("he_IL")],
            [None, None, Some("he")],
            [None, None, Some("he_ILX")],
            [None, None, Some("C.UTF-8")],
        ] {
            assert_eq!(case(None, None, None, loc), En, "{loc:?}");
        }
        // An empty container: nothing at all.
        assert_eq!(case(None, None, None, no_locale), En);
    }

    /// The pty test tells the words apart by a row of the English e.
    #[test]
    fn only_the_english_word_draws_its_e() {
        let rows = |word: &Word, b: &Beat| screen(word, b, 120, 30);
        assert!(storyboard(&HEBREW).iter().all(|b| !rows(&HEBREW, b).contains(E_ROW)));
        // From the moment the word stands, every English frame draws it.
        let en = storyboard(&ENGLISH);
        let stands = en.iter().position(|b| b.fade >= 1.0).expect("the word stands");
        assert!(en[stands..].iter().all(|b| rows(&ENGLISH, b).contains(E_ROW)));
    }

    /// A row of the English e, its rim and counter in half blocks: a run
    /// no Hebrew frame draws.
    const E_ROW: &str = "████▀▀▀▀███▀";

    /// The installer prints its picture and never plays the intro (T-903).
    #[test]
    fn install_sh_never_runs_the_intro() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../install.sh");
        let sh = std::fs::read_to_string(path).expect("install.sh");
        assert!(!sh.contains("welcome"), "install.sh runs `mesimon welcome`");
        assert!(sh.contains("mesimon doctor"), "install.sh prints its next lines");
        assert_eq!(welcome_command(), 1, "an older install.sh prints its picture");
    }

    /// The marker says how it was seen; the one an install wrote before
    /// T-903 said nothing of the kind and was written before the intro
    /// played, so it is not believed and that machine sees it once more.
    #[test]
    fn only_a_marker_that_says_how_it_was_seen_is_believed() {
        let dir = std::env::temp_dir().join(format!("msmn-intro-{}", uuid::Uuid::new_v4()));
        let path = dir.join("state/welcomed");
        assert!(!seen(&path), "no marker: due");
        std::fs::create_dir_all(dir.join("state")).expect("dir");
        std::fs::write(&path, "mesimon 0.1.0-beta.11\n").expect("old marker");
        assert!(!seen(&path), "the old marker: due once more");
        std::fs::write(&path, "").expect("empty marker");
        assert!(!seen(&path), "an empty marker: due");
        mark(&path, Seen::Played);
        assert!(seen(&path));
        let v = env!("CARGO_PKG_VERSION");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), format!("played board {v}\n"));
        std::fs::remove_dir_all(dir.join("state")).expect("rm");
        mark(&path, Seen::Skipped);
        assert!(seen(&path), "mark makes its directory");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), format!("skipped board {v}\n"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The pty test's child: the board's road on the terminal it was born
    /// on, at the pace its parent names. Inert unless that test spawned it.
    #[test]
    #[ignore = "run by the_board_road_asks_the_terminal_nothing, inside its pty"]
    fn pty_child() {
        let Some(pace) = std::env::var("INTRO_PTY_PACE").ok().and_then(|p| p.parse().ok()) else {
            return;
        };
        use ratatui::crossterm::terminal::{disable_raw_mode, enable_raw_mode};
        enable_raw_mode().expect("raw mode");
        let mono = std::env::var_os("INTRO_PTY_MONO").is_some();
        let theme =
            Theme::new(Flavor::Graphite, if mono { Profile::Mono } else { Profile::TrueColor });
        let mut term = Terminal::new(crate::quiet::Quiet::new(io::stdout())).expect("terminal");
        let ask = animate_asked(std::env::var_os("MESIMON_ANIMATE").as_deref());
        road(&mut term, &theme, pace, ask, &mut ReplySwallow::default()).expect("the road");
        disable_raw_mode().expect("cooked mode");
    }

    /// A child running the board's road in a pty this test holds, which
    /// answers nothing the child asks: the terminal of T-903's hang.
    struct Pty {
        master: std::fs::File,
        child: std::process::Child,
        out: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
        home: PathBuf,
        born: Instant,
    }

    /// How a child is born: its pace, the marker's words before it, its
    /// `MESIMON_ANIMATE`, its clock and its terminal.
    #[derive(Clone, Copy)]
    struct Birth<'a> {
        pace: u64,
        marker: Option<&'a str>,
        animate: Option<&'a str>,
        tz: &'a str,
        cols: u16,
        rows: u16,
        mono: bool,
    }

    /// A Hebrew child: Israel's clock, the Hebrew word's narrowest terminal.
    const HE: Birth<'static> = Birth {
        pace: 1,
        marker: None,
        animate: None,
        tz: "Asia/Jerusalem",
        cols: 88,
        rows: 40,
        mono: false,
    };
    /// An English child: another clock, the English word's narrowest.
    const EN: Birth<'static> = Birth { tz: "Europe/Berlin", cols: 107, ..HE };
    const OLD_MARKER: &str = "mesimon 0.1.0-beta.11\n";

    impl Pty {
        /// `marker`'s words in the home's marker first, the child run with
        /// `MESIMON_ANIMATE` as `animate` says, `TZ` as `tz` and a terminal
        /// `cols`×`rows` wide, in colour unless `mono`.
        fn spawn(b: Birth) -> Pty {
            use std::os::fd::{FromRawFd, OwnedFd};
            use std::os::unix::process::CommandExt;
            let home = std::env::temp_dir().join(format!("msmn-intro-{}", uuid::Uuid::new_v4()));
            let marker = home.join(".local/state/mesimon/welcomed");
            std::fs::create_dir_all(marker.parent().expect("dir")).expect("home");
            if let Some(words) = b.marker {
                std::fs::write(&marker, words).expect("marker");
            }
            let (mut m, mut s) = (0, 0);
            let (name, termp, winp) =
                (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            assert_eq!(unsafe { libc::openpty(&mut m, &mut s, name, termp, winp) }, 0, "openpty");
            let ws = libc::winsize { ws_row: b.rows, ws_col: b.cols, ws_xpixel: 0, ws_ypixel: 0 };
            assert_eq!(unsafe { libc::ioctl(s, libc::TIOCSWINSZ, &ws) }, 0, "winsize");
            let master = unsafe { std::fs::File::from_raw_fd(m) };
            let slave = unsafe { OwnedFd::from_raw_fd(s) };
            let tty = || std::process::Stdio::from(slave.try_clone().expect("slave"));
            let mut cmd =
                std::process::Command::new(mesimon_core::exe::current_exe().expect("exe"));
            cmd.args(["--exact", "intro::tests::pty_child", "--ignored", "--nocapture"])
                .env("INTRO_PTY_PACE", b.pace.to_string())
                .env("HOME", &home)
                .env("TZ", b.tz)
                .env_remove("MESIMON_ANIMATE")
                .env_remove("INTRO_PTY_MONO")
                .stdin(tty())
                .stdout(tty())
                .stderr(tty());
            if let Some(value) = b.animate {
                cmd.env("MESIMON_ANIMATE", value);
            }
            if b.mono {
                cmd.env("INTRO_PTY_MONO", "1");
            }
            // Its own session with the pty as its terminal, as a shell gives
            // a board: a Ctrl+C not read as a key would be a SIGINT.
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let child = cmd.spawn().expect("spawn the child");
            drop(cmd);
            drop(slave);
            let out = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
            let (mut reader, sink) = (master.try_clone().expect("master"), out.clone());
            std::thread::spawn(move || {
                use std::io::Read;
                let mut buf = [0u8; 8192];
                while let Ok(n @ 1..) = reader.read(&mut buf) {
                    sink.lock().expect("out").extend_from_slice(&buf[..n]);
                }
            });
            Pty { master, child, out, home, born: Instant::now() }
        }

        fn has(&self, what: &str) -> bool {
            let out = self.out.lock().expect("out");
            out.windows(what.len()).any(|w| w == what.as_bytes())
        }

        /// What it drew, its colours left out and every other escape a
        /// break: a run of cells written together reads as it stands.
        fn text(&self) -> String {
            let out = String::from_utf8_lossy(&self.out.lock().expect("out")).into_owned();
            let mut text = String::new();
            let mut chars = out.chars().peekable();
            while let Some(c) = chars.next() {
                if c != '\x1b' {
                    text.push(c);
                    continue;
                }
                let mut seq = String::new();
                while let Some(&n) = chars.peek() {
                    chars.next();
                    seq.push(n);
                    if n.is_ascii_alphabetic() && seq.len() > 1 || n == '\x07' {
                        break;
                    }
                }
                if !(seq.starts_with('[') && seq.ends_with('m')) {
                    text.push('\n');
                }
            }
            text
        }

        /// The board's road plays nothing here: it ends at once, draws no
        /// pixel and leaves the marker as it was.
        fn plays_nothing(&mut self, marker: Option<&str>) {
            assert!(self.ends(Duration::from_secs(10)), "it waited");
            assert!(!self.has("▀") && !self.has("▄"), "it drew the intro");
            assert_eq!(self.marker().as_deref(), marker, "it marked what it did not show");
        }

        /// Waits for `what` on the screen, up to `within`.
        fn shows(&self, what: &str, within: Duration) -> bool {
            let until = Instant::now() + within;
            while Instant::now() < until {
                if self.has(what) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            false
        }

        fn press(&mut self, bytes: &[u8]) {
            io::Write::write_all(&mut self.master, bytes).expect("type");
        }

        fn marker(&self) -> Option<String> {
            std::fs::read_to_string(self.home.join(".local/state/mesimon/welcomed")).ok()
        }

        /// Waits for the child to exit, up to `within`; kills it after.
        fn ends(&mut self, within: Duration) -> bool {
            let until = Instant::now() + within;
            while Instant::now() < until {
                if let Some(st) = self.child.try_wait().expect("wait") {
                    assert!(st.success(), "the child failed: {st}");
                    return true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            false
        }

        /// It asked the terminal nothing: no cursor position, no colour,
        /// no device attributes, no keyboard protocol.
        fn asked_nothing(&self) {
            for query in ["\x1b[6n", "\x1b]11;?", "\x1b]10;?", "\x1b[c", "\x1b[?u"] {
                assert!(!self.has(query), "the road asked the terminal {query:?}");
            }
        }
    }

    impl Drop for Pty {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            let _ = std::fs::remove_dir_all(&self.home);
        }
    }

    /// T-903: on a terminal that answers nothing the board's road draws at
    /// once, marks nothing before it is seen, and a key ends it at once,
    /// Ctrl+C included; left alone, it plays to its end and marks that.
    #[test]
    fn the_board_road_asks_the_terminal_nothing_and_a_key_ends_it() {
        let v = env!("CARGO_PKG_VERSION");
        let soon = Duration::from_secs(2);
        // The bound on its first frame is the child's own start, a test
        // binary's exec; the road itself waits on nothing.
        let first = Duration::from_secs(10);
        let shin = "▀";

        // Ctrl+C mid-play, on a machine whose install wrote the old marker.
        let mut p = Pty::spawn(Birth { marker: Some(OLD_MARKER), ..HE });
        assert!(p.shows(shin, first), "no frame in {:?}", p.born.elapsed());
        assert_eq!(p.marker().as_deref(), Some("mesimon 0.1.0-beta.11\n"), "marked before seen");
        p.press(b"\x03");
        let pressed = Instant::now();
        assert!(p.ends(soon), "Ctrl+C left it playing");
        assert!(pressed.elapsed() < soon);
        assert_eq!(p.marker(), Some(format!("skipped board {v}\n")));
        p.asked_nothing();

        // Any other key skips to the words, and the next opens the board.
        let mut p = Pty::spawn(HE);
        assert!(p.shows(shin, first), "no frame in {:?}", p.born.elapsed());
        assert_eq!(p.marker(), None, "marked before seen");
        p.press(b"x");
        assert!(p.shows("opens", soon), "a key did not skip to the end");
        assert_eq!(p.marker(), Some(format!("skipped board {v}\n")));
        assert!(!p.ends(Duration::ZERO), "the board's invitation waits for a key");
        p.press(b"\r");
        assert!(p.ends(soon), "enter left the intro up");
        p.asked_nothing();

        // Left alone it ends on its own and marks it played (twenty times
        // its pace), then the seat waits for a key.
        let mut p = Pty::spawn(Birth { pace: 20, ..HE });
        let played = Some(format!("played board {v}\n"));
        let until =
            Instant::now() + first + Duration::from_millis(total(&storyboard(&HEBREW)) / 20);
        while p.marker() != played && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(p.marker(), played, "not marked played in {:?}", p.born.elapsed());
        assert!(p.shows("opens", soon), "its end is not on screen");
        assert!(!p.ends(Duration::ZERO), "the board's invitation waits for a key");
        p.press(b"q");
        assert!(p.ends(soon), "a key left the intro up");
        p.asked_nothing();
        assert!(!p.text().contains(E_ROW), "Israel's clock played the English word");
    }

    /// T-1979: another clock plays the English word, at its own narrowest
    /// terminal, to its end and its mark; a column or a row short, or no
    /// colour, plays nothing and marks nothing, in either word.
    #[test]
    fn another_clock_plays_the_english_word_where_it_fits() {
        let v = env!("CARGO_PKG_VERSION");
        let first = Duration::from_secs(10);
        let soon = Duration::from_secs(2);
        let mut p = Pty::spawn(Birth { pace: 20, ..EN });
        let played = Some(format!("played board {v}\n"));
        let until =
            Instant::now() + first + Duration::from_millis(total(&storyboard(&ENGLISH)) / 20);
        while p.marker() != played && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(p.marker(), played, "not marked played in {:?}", p.born.elapsed());
        assert!(p.shows("opens", soon), "its end is not on screen");
        assert!(p.text().contains(E_ROW), "another clock played the Hebrew word");
        p.press(b"q");
        assert!(p.ends(soon), "a key left the intro up");
        p.asked_nothing();

        Pty::spawn(Birth { cols: 106, ..EN }).plays_nothing(None);
        Pty::spawn(Birth { cols: 87, ..HE }).plays_nothing(None);
        Pty::spawn(Birth { rows: 21, ..EN }).plays_nothing(None);
        Pty::spawn(Birth { rows: 21, ..HE }).plays_nothing(None);
        Pty::spawn(Birth { mono: true, ..EN }).plays_nothing(None);
        Pty::spawn(Birth { mono: true, ..HE }).plays_nothing(None);
        // The English word needs its own width even where Hebrew would fit.
        Pty::spawn(Birth { cols: 100, ..EN }).plays_nothing(None);
    }

    /// T-1839: `MESIMON_ANIMATE=1` plays it on a machine that saw it and
    /// writes nothing; a machine that never saw it still marks it. T-1979:
    /// `en` and `he` pick the word, whatever the clock says.
    #[test]
    fn animate_plays_it_again_and_leaves_the_marker_as_it_was() {
        assert_eq!(animate_asked(Some("1".as_ref())), Ask::Again);
        assert_eq!(animate_asked(Some("en".as_ref())), Ask::In(Lang::English));
        assert_eq!(animate_asked(Some("he".as_ref())), Ask::In(Lang::Hebrew));
        for other in ["", "0", "true", "yes", " 1", "EN", "en ", "english", "il"] {
            assert_eq!(animate_asked(Some(other.as_ref())), Ask::Nothing, "{other:?} asked for it");
        }
        assert_eq!(animate_asked(None), Ask::Nothing);

        let dir = std::env::temp_dir().join(format!("msmn-intro-{}", uuid::Uuid::new_v4()));
        let path = dir.join("welcomed");
        assert_eq!(marker_to_write(path.clone(), false), Some(Some(path.clone())), "never seen");
        assert_eq!(marker_to_write(path.clone(), true), Some(Some(path.clone())), "still marks");
        mark(&path, Seen::Skipped);
        assert_eq!(marker_to_write(path.clone(), false), None, "seen: plays nothing");
        assert_eq!(marker_to_write(path.clone(), true), Some(None), "seen: plays, marks nothing");
        let _ = std::fs::remove_dir_all(&dir);

        // In a terminal: a seen machine sees nothing without it, and with it
        // the intro plays to the seat's words while the marker stays put.
        let first = Duration::from_secs(10);
        let soon = Duration::from_secs(2);
        let words = "skipped board 0.1.0\n";
        Pty::spawn(Birth { marker: Some(words), ..HE }).plays_nothing(Some(words));

        let mut p = Pty::spawn(Birth { marker: Some(words), animate: Some("1"), ..HE });
        assert!(p.shows("▀", first), "MESIMON_ANIMATE=1 drew nothing on a seen machine");
        p.press(b"x");
        assert!(p.shows("opens", soon), "a key did not skip to the end");
        p.press(b"\r");
        assert!(p.ends(soon), "enter left the intro up");
        assert_eq!(p.marker().as_deref(), Some(words), "the replay rewrote the marker");
        assert!(!p.text().contains(E_ROW), "=1 under Israel's clock played English");

        // `en` on Israel's clock plays the English word, `he` on another
        // clock the Hebrew; both leave a seen machine's marker alone.
        let mut p = Pty::spawn(Birth { marker: Some(words), animate: Some("en"), cols: 107, ..HE });
        assert!(p.shows("▀", first), "MESIMON_ANIMATE=en drew nothing");
        p.press(b"x");
        assert!(p.shows("opens", soon), "a key did not skip to the end");
        assert!(p.text().contains(E_ROW), "MESIMON_ANIMATE=en played Hebrew");
        p.press(b"\r");
        assert!(p.ends(soon), "enter left the intro up");
        assert_eq!(p.marker().as_deref(), Some(words), "the replay rewrote the marker");
        let mut p = Pty::spawn(Birth { marker: Some(words), animate: Some("he"), cols: 88, ..EN });
        assert!(p.shows("▀", first), "MESIMON_ANIMATE=he drew nothing");
        p.press(b"x");
        assert!(p.shows("opens", soon), "a key did not skip to the end");
        p.press(b"\r");
        assert!(p.ends(soon), "enter left the intro up");
        assert!(!p.text().contains(E_ROW), "MESIMON_ANIMATE=he played English");
        assert_eq!(p.marker().as_deref(), Some(words), "the replay rewrote the marker");
        // Forced on a machine that never saw it, it still marks it.
        let mut p = Pty::spawn(Birth { animate: Some("en"), ..EN });
        assert!(p.shows("▀", first), "MESIMON_ANIMATE=en drew nothing");
        p.press(b"x");
        assert!(p.shows("opens", soon), "a key did not skip to the end");
        p.press(b"\r");
        assert!(p.ends(soon), "enter left the intro up");
        assert_eq!(p.marker(), Some(format!("skipped board {}\n", env!("CARGO_PKG_VERSION"))));
    }

    #[test]
    fn the_marker_is_at_the_state_root() {
        let p = marker_path().expect("HOME is set under test");
        assert!(p.ends_with(".local/state/mesimon/welcomed"));
    }

    fn hex(c: Color) -> Option<String> {
        match c {
            Color::Rgb(r, g, b) => Some(format!("#{r:02x}{g:02x}{b:02x}")),
            Color::Reset => None,
            other => panic!("the intro draws in truecolor, not {other:?}"),
        }
    }

    /// A screen decoded back to the canvas's pixels (`creature::pixel_cell`
    /// in reverse: a half block's two inks are its top and bottom pixels),
    /// with its sparkles at their cells; the words are not pixels.
    struct Decoded {
        px: Vec<(i32, i32, String)>,
        marks: Vec<(i32, i32, char, String)>,
    }

    fn decode(buf: &Buffer) -> Decoded {
        let (mut px, mut marks) = (Vec::new(), Vec::new());
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                let cell = &buf[(x, y)];
                let (top, bottom) = match cell.symbol() {
                    "█" => (hex(cell.fg), hex(cell.fg)),
                    "▀" => (hex(cell.fg), hex(cell.bg)),
                    "▄" => (hex(cell.bg), hex(cell.fg)),
                    s @ ("✦" | "✧") => {
                        let ch = s.chars().next().expect("a sparkle");
                        let ink = hex(cell.fg).expect("a sparkle has an ink");
                        marks.push((i32::from(x), i32::from(y) * 2, ch, ink));
                        continue;
                    }
                    _ => continue,
                };
                let (x, y) = (i32::from(x), i32::from(y) * 2);
                px.extend(top.map(|c| (x, y, c)));
                px.extend(bottom.map(|c| (x, y + 1, c)));
            }
        }
        px.sort_by_key(|a| (a.1, a.0));
        Decoded { px, marks }
    }

    /// One path per ink, a run of pixels per subpath, from (x0, y0):
    /// separate shapes side by side leave hairline seams where a renderer
    /// antialiases. A sparkle is a four-pointed star over its cell, filled
    /// for ✦ and drawn in outline for ✧.
    fn svg_body(d: &Decoded, x0: i32, y0: i32) -> String {
        let px = &d.px;
        let mut inks: std::collections::BTreeMap<&str, String> = Default::default();
        let mut i = 0;
        while i < px.len() {
            let (x, y, ref c) = px[i];
            let mut run = 1;
            while i + run < px.len() && px[i + run] == (x + run as i32, y, c.clone()) {
                run += 1;
            }
            inks.entry(c).or_default().push_str(&format!("M{} {}h{run}v1h-{run}z", x - x0, y - y0));
            i += run;
        }
        let mut out: String =
            inks.iter().map(|(c, d)| format!("<path fill=\"{c}\" d=\"{d}\"/>")).collect();
        for &(x, y, ch, ref ink) in &d.marks {
            let (cx, cy) = (f64::from(x - x0) + 0.5, f64::from(y - y0) + 1.0);
            let (r, k) = (0.9, 0.22);
            let pts =
                [(0.0, -r), (k, -k), (r, 0.0), (k, k), (0.0, r), (-k, k), (-r, 0.0), (-k, -k)];
            let d: Vec<String> =
                pts.iter().map(|(dx, dy)| format!("{:.2} {:.2}", cx + dx, cy + dy)).collect();
            let paint = if ch == '✦' {
                format!("fill=\"{ink}\"")
            } else {
                format!("fill=\"none\" stroke=\"{ink}\" stroke-width=\"0.16\" stroke-linejoin=\"round\"")
            };
            out.push_str(&format!(
                "<path shape-rendering=\"geometricPrecision\" {paint} d=\"M{}z\"/>",
                d.join("L")
            ));
        }
        out
    }

    /// The English intro's screens without its words, each with how long
    /// it holds: the storyboard once, then the seat's own cycle, which the
    /// board's intro plays after its last beat until a key. The number of
    /// story screens comes with them.
    fn header_screens(flavor: Flavor) -> (Vec<(Buffer, u64)>, usize) {
        let theme = Theme::new(flavor, Profile::TrueColor);
        let ink = theme.creature_ink(false).expect("truecolor draws the shin");
        let area = Rect::new(0, 0, ENGLISH.min_cols, ROWS + 2);
        let mut beats = storyboard(&ENGLISH);
        let story = beats.len();
        let last = *beats.last().expect("beats");
        for (fr, ms) in creature::cycle(Size::Medium, Anim::Seat) {
            beats.push(Beat { ms: ms as u32, hero: Hero::Shin(fr), ..last });
        }
        let screens = beats
            .into_iter()
            .map(|mut b| {
                (b.tail, b.skip) = (0, false);
                let mut buf = Buffer::empty(area);
                // It stands on GitHub's own page.
                picture(&mut buf, area, &ENGLISH, &b, &theme, &ink);
                (buf, u64::from(b.ms))
            })
            .collect();
        (screens, story)
    }

    /// A distinct screen of the header: its paths, and the (from, to)
    /// moments it is up in the story and in the cycle.
    type HeaderGroup = (String, Vec<(u64, u64)>, Vec<(u64, u64)>);

    /// CSS keyframes that show a group over `on` (from, to) moments of a
    /// `total` long play and hide it otherwise.
    fn keyframes(name: &str, on: &[(u64, u64)], total: u64) -> String {
        let pct = |t: u64| format!("{:.3}%", t as f64 * 100.0 / total as f64);
        let state = |v: bool| if v { "visible" } else { "hidden" };
        let mut stops = format!("0%{{visibility:{}}}", state(on.first().is_some_and(|o| o.0 == 0)));
        for &(a, b) in on {
            if a > 0 {
                stops.push_str(&format!("{}{{visibility:visible}}", pct(a)));
            }
            if b < total {
                stops.push_str(&format!("{}{{visibility:hidden}}", pct(b)));
            }
        }
        let end = state(on.last().is_some_and(|o| o.1 == total));
        format!("@keyframes {name}{{{stops}100%{{visibility:{end}}}}}")
    }

    /// The README's and the site's header (T-1979): the English intro as
    /// an SVG in `flavor`'s inks, its words left out. Each distinct screen
    /// is a group, and CSS keyframes show it at its moments: the story once
    /// at its real timing, then the seat's cycle over and over. No script,
    /// so GitHub plays it. Every group's own attribute hides it except the
    /// story's last screen, so a viewer without animation, without the
    /// style, or asking for reduced motion sees the finished word.
    fn header_svg(flavor: Flavor) -> String {
        let (screens, story) = header_screens(flavor);
        let decoded: Vec<Decoded> = screens.iter().map(|(b, _)| decode(b)).collect();
        let xs = decoded
            .iter()
            .flat_map(|d| d.px.iter().map(|p| p.0).chain(d.marks.iter().map(|m| m.0)));
        let ys = decoded.iter().flat_map(|d| {
            d.px.iter().map(|p| p.1).chain(d.marks.iter().flat_map(|m| [m.1, m.1 + 1]))
        });
        let (x0, x1) = (xs.clone().min().expect("pixels"), xs.max().expect("pixels"));
        let (y0, y1) = (ys.clone().min().expect("pixels"), ys.max().expect("pixels"));
        let (w, h) = (x1 - x0 + 1, y1 - y0 + 1);
        // Distinct screens, and when each is up in the story and the cycle.
        let mut groups: Vec<HeaderGroup> = Vec::new();
        let (mut t, mut phase_start) = (0u64, 0u64);
        let mut index = Vec::new();
        for (i, (d, (_, ms))) in decoded.iter().zip(&screens).enumerate() {
            if i == story {
                phase_start = t;
            }
            let body = svg_body(d, x0, y0);
            let k = groups.iter().position(|g| g.0 == body).unwrap_or_else(|| {
                groups.push((body, Vec::new(), Vec::new()));
                groups.len() - 1
            });
            let (a, b) = (t - phase_start, t - phase_start + ms);
            let on = if i < story { &mut groups[k].1 } else { &mut groups[k].2 };
            match on.last_mut() {
                Some(last) if last.1 == a => last.1 = b,
                _ => on.push((a, b)),
            }
            index.push(k);
            t += ms;
        }
        let (story_ms, cycle_ms) = (phase_start, t - phase_start);
        let finished = index[story - 1];
        let mut css = String::from("@keyframes h{0%,100%{visibility:hidden}}");
        let mut body = String::new();
        for (k, (paths, once, cycle)) in groups.iter().enumerate() {
            let mut anims = Vec::new();
            if !once.is_empty() {
                css.push_str(&keyframes(&format!("s{k}"), once, story_ms));
                anims.push(format!("s{k} {story_ms}ms steps(1)"));
            }
            if !cycle.is_empty() {
                css.push_str(&keyframes(&format!("r{k}"), cycle, cycle_ms));
                anims.push(format!("r{k} {cycle_ms}ms steps(1) {story_ms}ms infinite"));
            } else if k == finished {
                anims.push(format!("h {cycle_ms}ms {story_ms}ms infinite"));
            }
            css.push_str(&format!(".f{k}{{animation:{}}}", anims.join(",")));
            let shown = if k == finished { "visible" } else { "hidden" };
            body.push_str(&format!("<g class=\"f{k}\" visibility=\"{shown}\">{paths}</g>\n"));
        }
        css.push_str("@media (prefers-reduced-motion:reduce){g{animation:none!important}}");
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {w} {h}\" width=\"{}\" \
             height=\"{}\" shape-rendering=\"crispEdges\" role=\"img\" \
             aria-label=\"mesimon: its m turns over into the shin, the ש of משימון\">\n\
             <style>{css}</style>\n{body}</svg>\n",
            w * 5,
            h * 5
        )
    }

    /// The README's header is the English intro, in graphite for a dark
    /// page and chalk for a light one; a change to a letter, the shin or
    /// the storyboard fails here until the header is drawn again.
    #[test]
    fn the_readme_header_is_the_english_intro() {
        let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        for (name, flavor) in
            [("intro-en-dark.svg", Flavor::Graphite), ("intro-en-light.svg", Flavor::Chalk)]
        {
            let (path, got) = (assets.join(name), header_svg(flavor));
            if std::env::var_os("MESIMON_UPDATE_GOLDEN").is_some() {
                std::fs::write(&path, &got).expect("write the header");
                continue;
            }
            let want = std::fs::read_to_string(&path).unwrap_or_default();
            assert!(want == got, "{} drifted; review + MESIMON_UPDATE_GOLDEN=1", path.display());
        }
    }

    /// What a viewer that plays nothing sees is the finished word, the
    /// sparkles are drawn, and the cycle is exactly the seat's.
    #[test]
    fn the_header_rests_on_the_finished_word() {
        let svg = header_svg(Flavor::Graphite);
        assert_eq!(svg.matches("visibility=\"visible\"").count(), 1, "one screen shows still");
        let cycle: u64 = creature::cycle(Size::Medium, Anim::Seat).iter().map(|f| f.1).sum();
        assert_eq!(cycle, 5_200);
        assert!(svg.contains("ms steps(1) 14270ms infinite"), "the cycle starts as the story ends");
        assert!(
            svg.contains(&format!("r0 {cycle}ms"))
                || svg.contains(&format!(" {cycle}ms steps(1) 14270ms"))
        );
        assert!(svg.contains("stroke-linejoin"), "the ✧ sparkle is drawn");
        assert!(svg.contains("geometricPrecision"), "the sparkles are drawn");
        let (screens, story) = header_screens(Flavor::Graphite);
        let still = decode(&screens[story - 1].0);
        let theme = Theme::new(Flavor::Graphite, Profile::TrueColor);
        let mut wide = Buffer::empty(screens[0].0.area);
        let last = *storyboard(&ENGLISH).last().expect("beats");
        let ink = theme.creature_ink(false).expect("truecolor draws the shin");
        picture(&mut wide, screens[0].0.area, &ENGLISH, &last, &theme, &ink);
        assert_eq!(still.px, decode(&wide).px, "the still is the intro's last frame");
    }

    /// The frames of both words, both grounds, as the page that shows them
    /// reads them: `MESIMON_INTRO_FRAMES=<file> cargo test -p mesimon-tui
    /// export_intro_frames -- --ignored`. Drawn by `render`, as the board.
    #[test]
    #[ignore = "writes the intro's frames to MESIMON_INTRO_FRAMES for a page"]
    fn export_intro_frames() {
        let Some(path) = std::env::var_os("MESIMON_INTRO_FRAMES") else { return };
        const LETTERS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
        let letter = |i: usize| {
            LETTERS
                .chars()
                .nth(i)
                .unwrap_or_else(|| char::from_u32(0xC0 + (i - 52) as u32).expect("a letter"))
        };
        let q = |s: &str| serde_json::to_string(s).expect("a string");
        let mut words = Vec::new();
        for (name, word) in [("he", &HEBREW), ("en", &ENGLISH)] {
            let area = Rect::new(0, 0, word.min_cols, ROWS + 2);
            let mut beats = storyboard(word);
            let story = beats.len();
            let last = *beats.last().expect("beats");
            for (fr, ms) in creature::cycle(Size::Medium, Anim::Seat) {
                beats.push(Beat { ms: ms as u32, hero: Hero::Shin(fr), ..last });
            }
            let mut grounds = Vec::new();
            for (ground, flavor) in [("dark", Flavor::Graphite), ("light", Flavor::Chalk)] {
                let theme = Theme::new(flavor, Profile::TrueColor);
                let ink = theme.creature_ink(false).expect("truecolor");
                let mut pal: Vec<String> = Vec::new();
                let mut frames = Vec::new();
                for b in &beats {
                    let mut buf = Buffer::empty(area);
                    render(&mut buf, area, word, b, &theme, &ink);
                    let d = decode(&buf);
                    let mut grid = vec![vec!['.'; area.width as usize]; area.height as usize * 2];
                    for (x, y, c) in &d.px {
                        let i = pal.iter().position(|p| p == c).unwrap_or_else(|| {
                            pal.push(c.clone());
                            pal.len() - 1
                        });
                        grid[*y as usize][*x as usize] = letter(i);
                    }
                    let rows: Vec<String> = grid
                        .iter()
                        .map(|r| {
                            let mut out = String::new();
                            let mut i = 0;
                            while i < r.len() {
                                let n = r[i..].iter().take_while(|&&c| c == r[i]).count();
                                if n > 1 {
                                    out.push_str(&n.to_string());
                                }
                                out.push(r[i]);
                                i += n;
                            }
                            q(&out)
                        })
                        .collect();
                    let mut text = Vec::new();
                    for y in 0..area.height {
                        let mut x = 0;
                        while x < area.width {
                            let cell = &buf[(x, y)];
                            let sym = cell.symbol();
                            if [" ", "█", "▀", "▄"].contains(&sym) {
                                x += 1;
                                continue;
                            }
                            let (fg, start) = (hex(cell.fg).unwrap_or_default(), x);
                            let mut run = String::new();
                            while x < area.width
                                && hex(buf[(x, y)].fg).unwrap_or_default() == fg
                                && !["█", "▀", "▄"].contains(&buf[(x, y)].symbol())
                            {
                                run.push_str(buf[(x, y)].symbol());
                                x += 1;
                            }
                            text.push(format!("[{start},{y},{},{}]", q(run.trim_end()), q(&fg)));
                        }
                    }
                    frames.push(format!(
                        "{{\"ms\":{},\"px\":[{}],\"w\":[{}]}}",
                        b.ms,
                        rows.join(","),
                        text.join(",")
                    ));
                }
                let bg = format!("#{:06x}", flavor.palette().truecolor.bg);
                let pal: Vec<String> = pal.iter().map(|p| q(p)).collect();
                grounds.push(format!(
                    "{}:{{\"bg\":{},\"pal\":[{}],\"frames\":[{}]}}",
                    q(ground),
                    q(&bg),
                    pal.join(","),
                    frames.join(",")
                ));
            }
            words.push(format!(
                "{}:{{\"w\":{},\"h\":{},\"story\":{story},\"themes\":{{{}}}}}",
                q(name),
                area.width,
                area.height * 2,
                grounds.join(",")
            ));
        }
        std::fs::write(path, format!("window.FRAMES={{{}}};\n", words.join(","))).expect("write");
    }
}
