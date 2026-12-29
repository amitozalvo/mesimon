//! The built-in themes (06 §2), each a `Palette` TABLE materialized per colour
//! profile by one builder. Graphite (dark, default) and chalk (light) are the
//! paper pair the terminal's light/dark answer picks between; blue, amber and
//! green are chosen by hand (2026-09-02, user request — the author's Neovim
//! `blue` scheme, and two phosphor monitors to keep it company). Only tokens
//! M3.5 actually renders exist here; the six-surface elevation model is
//! deliberately collapsed to two painted surfaces (bg + selected) in every
//! profile — that is 06 §2.6's 256-colour rule applied one tier up, and the
//! full elevation ramp is an M6 refinement. Capability negotiation is
//! per-client (06 §2.9): the daemon never sees any of this.
//!
//! **A theme is data, and `Flavor::palette` is the gate.** Every per-flavor
//! decision — the hexes, the hand-authored 256/16/8 tables, which fade target
//! `faded` blends toward, whether there is a tag ring at all — sits on the
//! table, and the colour-law tests read the table rather than a transcription
//! of it. A sixth flavor does not compile until `palette`, `name`, `blurb`
//! and `from_name` have all classified it.

use ratatui::style::{Color, Modifier, Style};

use crate::glyphs::Tier;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Profile {
    TrueColor,
    Ansi256,
    Ansi16,
    /// `TERM=linux` class: 8 colours, no value ramp; bars fall back to the
    /// mono ASCII ladder (06 §2.7).
    Ansi8,
    /// `NO_COLOR` / `--color=never`: structure carries everything (06 §2.8).
    Mono,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flavor {
    Graphite,
    Chalk,
    /// Navy and gold — the Borland / Norton Commander look, from the
    /// author's Neovim `blue` scheme.
    Blue,
    /// Amber on black, white base text.
    Amber,
    /// White ink on green-black, the green spent on the accent.
    Green,
    /// Solarized light: cream paper, blue-grey ink.
    Solarized,
    /// Graphite's tokens on true black, for OLED panels (T-529).
    Void,
    /// Nord: the arctic blue-grey ground and its snow ink.
    Nord,
    /// Catppuccin Mocha: lavender-tinted ink on a violet-black ground.
    Mocha,
    /// Tokyo Night: periwinkle ink on a night ground.
    Tokyo,
    /// Rosé Pine: plum ground, gold needs-you.
    Rose,
    /// Gruvbox dark: warm cream ink, bright yellow needs-you.
    Gruvbox,
    /// Catppuccin Latte: cool paper, slate ink.
    Latte,
    /// Gruvbox light: cream-yellow paper, warm ink.
    GruvboxLight,
    /// A VFD cyan glow on a teal-black ground, white ink.
    Ice,
}

/// Which of the terminal's two answers a theme sits on. The OSC 11 query
/// only ever says light or dark; a preference maps each answer to a flavor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ground {
    Dark,
    Light,
}

impl Ground {
    /// The slot's name — in `prefs.json`, the picker and the Settings row.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Ground::Dark => "dark",
            Ground::Light => "light",
        }
    }

    /// The other slot: what a follow of the OS appearance flips to, and
    /// where Tab in the picker goes first (T-485).
    /// A terminal's, by its background's side of the middle grey black and
    /// white read on alike; `unasked` where the colour is not known.
    pub(crate) fn of_terminal(background: Option<Color>, unasked: Ground) -> Ground {
        use crate::live::{contrast, fixed_rgb};
        match background.and_then(fixed_rgb) {
            Some(bg) if contrast((0, 0, 0), bg) > contrast((255, 255, 255), bg) => Ground::Light,
            Some(_) => Ground::Dark,
            None => unasked,
        }
    }

    pub(crate) fn other(self) -> Ground {
        match self {
            Ground::Dark => Ground::Light,
            Ground::Light => Ground::Dark,
        }
    }
}

/// What a pick in the theme picker is saved for (T-485): one ground's
/// slot, or both at once. Tab cycles it from the ground the board is on —
/// current, the other, both — so the picker opens on the state you are in
/// and the other two are one and two presses away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Slot {
    One(Ground),
    Both,
}

impl Slot {
    /// The picker's header word and the status line's.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Slot::One(g) => g.word(),
            Slot::Both => "both",
        }
    }

    /// Tab's next stop, cycling from `current`: its slot, the other, both.
    pub(crate) fn next(self, current: Ground) -> Slot {
        match self {
            Slot::One(g) if g == current => Slot::One(g.other()),
            Slot::One(_) => Slot::Both,
            Slot::Both => Slot::One(current),
        }
    }

    /// The grounds a pick writes.
    pub(crate) fn grounds(self) -> &'static [Ground] {
        match self {
            Slot::One(Ground::Dark) => &[Ground::Dark],
            Slot::One(Ground::Light) => &[Ground::Light],
            Slot::Both => &[Ground::Dark, Ground::Light],
        }
    }
}

/// What the colour law asks of a palette. Four kinds because four shapes of
/// screen exist: ink on paper (greys plus three registers), neutral ink on a
/// COLOURED paper (the ground is a hue, the ink is not), a phosphor glow
/// (the ground and the accent share one hue, the ink is white, and `err` is
/// a red off that hue), and a phosphor LADDER (the glow plus the three dim
/// steps and the bars on the hue too, under the beam — only the base step
/// is white). The fourth was argued 2026-09-03: amber's author wanted the
/// original monitor back with white titles, and green's author wanted the
/// glow kept, and one clause cannot say "the dims are grey" and "the dims are
/// amber" at once. The fifth is TINTED paper (Solarized light): the paper
/// is warm and the ink is cool, both carrying a chroma Paper forbids
/// (C* 10 on the cream, 9 on the blue-grey) and nowhere near a chromatic
/// ground's 40 — so the clause holds both under 16 and ≥ 90° apart, which
/// is what keeps the ink from reading as a tint of the paper. The sixth is a
/// ported terminal SCHEME (T-529, 2026-10-01): the ground and the ink may
/// each carry a hue up to C* 24, with no relation demanded between them —
/// Nord's ground is C* 8.4, Catppuccin's ink is C* 16 on the ground's own
/// hue, Gruvbox's cream is C* 22 on a neutral ground — and everything else
/// (the contrast matrix, the register budget, the bars, the ring, `attn`'s
/// provenance) is the law as written. The law tests match on this
/// exhaustively, so a seventh shape needs a seventh clause, argued.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Paper,
    ChromaticGround,
    Phosphor,
    Ladder,
    TintedPaper,
    Scheme,
}

impl Flavor {
    /// Every flavor, in picker order. The paper pair first because they are
    /// the defaults; the rest in the order they were built.
    pub const ALL: [Flavor; 15] = [
        Flavor::Graphite,
        Flavor::Chalk,
        Flavor::Blue,
        Flavor::Amber,
        Flavor::Green,
        Flavor::Solarized,
        Flavor::Void,
        Flavor::Nord,
        Flavor::Mocha,
        Flavor::Tokyo,
        Flavor::Rose,
        Flavor::Gruvbox,
        Flavor::Latte,
        Flavor::GruvboxLight,
        Flavor::Ice,
    ];

    /// The stable id: what `prefs.json` stores and `MESIMON_THEME` accepts.
    pub fn name(self) -> &'static str {
        match self {
            Flavor::Graphite => "graphite",
            Flavor::Chalk => "chalk",
            Flavor::Blue => "blue",
            Flavor::Amber => "amber",
            Flavor::Green => "green",
            Flavor::Solarized => "solarized",
            Flavor::Void => "void",
            Flavor::Nord => "nord",
            Flavor::Mocha => "mocha",
            Flavor::Tokyo => "tokyo",
            Flavor::Rose => "rose",
            Flavor::Gruvbox => "gruvbox",
            Flavor::Latte => "latte",
            Flavor::GruvboxLight => "gruvbox-light",
            Flavor::Ice => "ice",
        }
    }

    /// The inverse of `name`, plus the two aliases `MESIMON_THEME` has
    /// accepted since M3.5: `dark` is graphite and `light` is chalk.
    pub fn from_name(s: &str) -> Option<Flavor> {
        match s {
            "dark" => return Some(Flavor::Graphite),
            "light" => return Some(Flavor::Chalk),
            _ => {}
        }
        Flavor::ALL.into_iter().find(|f| f.name() == s)
    }

    /// One line for the picker row.
    pub fn blurb(self) -> &'static str {
        match self {
            Flavor::Graphite => "dark, the default",
            Flavor::Chalk => "light, paper",
            Flavor::Blue => "navy and gold, the Borland look",
            Flavor::Amber => "amber on black",
            Flavor::Green => "green-black, white ink, a green glow",
            Flavor::Solarized => "solarized light, cream and blue-grey",
            Flavor::Void => "graphite on true black",
            Flavor::Nord => "nord, arctic blue-grey",
            Flavor::Mocha => "catppuccin mocha, lavender ink",
            Flavor::Tokyo => "tokyo night, periwinkle ink",
            Flavor::Rose => "rosé pine, gold on plum",
            Flavor::Gruvbox => "gruvbox dark, warm cream ink",
            Flavor::Latte => "catppuccin latte, cool paper",
            Flavor::GruvboxLight => "gruvbox light, cream-yellow paper",
            Flavor::Ice => "teal-black, white ink, a cyan glow",
        }
    }

    pub fn ground(self) -> Ground {
        self.palette().ground
    }

    /// Read by the law tests, which match on it exhaustively.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn kind(self) -> Kind {
        self.palette().kind
    }

    /// THE exhaustive gate: fifteen arms, no `_`.
    pub(crate) fn palette(self) -> &'static Palette {
        match self {
            Flavor::Graphite => &GRAPHITE,
            Flavor::Chalk => &CHALK,
            Flavor::Blue => &BLUE,
            Flavor::Amber => &AMBER,
            Flavor::Green => &GREEN,
            Flavor::Solarized => &SOLARIZED,
            Flavor::Void => &VOID,
            Flavor::Nord => &NORD,
            Flavor::Mocha => &MOCHA,
            Flavor::Tokyo => &TOKYO,
            Flavor::Rose => &ROSE,
            Flavor::Gruvbox => &GRUVBOX,
            Flavor::Latte => &LATTE,
            Flavor::GruvboxLight => &GRUVBOX_LIGHT,
            Flavor::Ice => &ICE,
        }
    }

    /// The standing warnings' ink (T-2177), as (truecolor, 256-colour): a
    /// quiet straw yellow, one hue in every theme (CIELAB h 98 to 100),
    /// under the needs-you colour by at least 12 of chroma and readable at
    /// 4.5:1 on the ground and on the cursor surface. The person asked for
    /// a yellow that tells warnings from the grey quota line beside them,
    /// which is the one exception the saturated-colour law now names: it
    /// is a second hue, never a second saturated one (`test_chroma_law`).
    /// `None` is a theme with one hue to its name, where the chip is bold
    /// bright ink and its `△` instead, as it is on 16 colours and fewer.
    /// Fifteen arms, no `_`, hand-set as every palette is.
    pub(crate) fn warn(self) -> Option<(u32, u8)> {
        match self {
            Flavor::Graphite | Flavor::Void => Some((0xEBDD9C, 186)),
            Flavor::Blue | Flavor::Green => Some((0xEEDE89, 186)),
            Flavor::Gruvbox => Some((0xEBDF89, 186)),
            Flavor::Nord => Some((0xE7DEAC, 187)),
            Flavor::Mocha => Some((0xE6DEB0, 187)),
            Flavor::Rose => Some((0xE8DDB0, 187)),
            Flavor::Tokyo | Flavor::Ice => Some((0xEADDA4, 187)),
            Flavor::Chalk => Some((0x6B643C, 58)),
            Flavor::Solarized => Some((0x6E663E, 58)),
            Flavor::Latte => Some((0x6A6210, 58)),
            Flavor::GruvboxLight => Some((0x666021, 58)),
            // Amber is one hue by design: a straw beside it is a second.
            Flavor::Amber => None,
        }
    }
}

/// The 4-step value ramp of one component state (06 §2.1, D19).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ramp {
    pub base: Color,
    pub dim1: Color,
    pub dim2: Color,
    pub dim3: Color,
}

impl Ramp {
    const fn of(c: [Color; 4]) -> Self {
        Ramp { base: c[0], dim1: c[1], dim2: c[2], dim3: c[3] }
    }
}

/// Accent-bar weight (06 §2.4a). The bar is a background-painted space in
/// colour profiles and an ASCII ladder character in mono/8-colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BarWeight {
    /// Board behind an overlay / MOVE origin slot — no producer until the M6
    /// decay/overlay pass, but the ladder (and its tests) keep the weight.
    #[allow(dead_code)]
    Ghost,
    Dormant,
    /// Full-value state hue: the register decides which.
    Live(crate::glyphs::Register),
    Cursor,
}

/// Selection levels for the neutral bar. Tagged bars always keep their color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TagLevel {
    Selected,
    Rest,
}

// -- the tables ---------------------------------------------------------------

/// One theme, every profile. The truecolor half is the design; the indexed
/// halves are hand-authored, never nearest-matched (06 §2.6).
pub(crate) struct Palette {
    pub ground: Ground,
    /// Which clause of the law this palette is held to (`test_chroma_law`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub kind: Kind,
    pub truecolor: TrueColor,
    pub ansi256: Ansi256,
    pub ansi16: Ansi16,
    /// Shared: the dark themes all degrade to the same eight colours, because
    /// eight colours cannot hold a navy ground or a phosphor — and saying so
    /// is the 06 §2.7 rule.
    pub ansi8: &'static Ansi8,
}

pub(crate) struct TrueColor {
    pub bg: u32,
    pub selected: u32,
    pub rest: [u32; 4],
    pub sel: [u32; 4],
    pub attn: u32,
    pub err: u32,
    pub calm: u32,
    pub attn_ink: u32,
    pub ghost: u32,
    pub dormant: u32,
    pub cursor: u32,
    /// The diff pane's (add, del) line grounds; `None` where there is no
    /// second hue to blend toward.
    pub diff: Option<(u32, u32)>,
    /// The grounds of the changed words on a paired line (T-454): each line
    /// ground one step further from the page, on its own hue — 9 L* on a
    /// dark ground, 7 on a light one, chroma ×1.3 (×1 on the navy, already
    /// the most chromatic ground there is). Present exactly when `diff` is.
    pub diff_hi: Option<(u32, u32)>,
    /// The tag ring. Every shipped palette has one — the phosphors were built
    /// without and the author asked for it back the same day ("it's simply
    /// amber / green"); the `Option` stays because a palette with no second
    /// hue at all is a legitimate thing to declare.
    pub tints: Option<Tints>,
    /// Neutral target for fading an untagged bar. Colored grounds keep a
    /// neutral at similar lightness so the neutral bar does not pick up hue.
    pub shadow: u32,
}

pub(crate) struct Tints {
    pub ring: [u32; PIPS],
    /// Blend factor for an untagged bar off the cursor.
    pub fade: f32,
}

pub(crate) struct Ansi256 {
    pub bg: Option<u8>,
    pub selected: Option<u8>,
    pub ramp: [u8; 4],
    pub attn: u8,
    pub err: u8,
    pub calm: u8,
    pub attn_ink: u8,
    pub ghost: u8,
    pub dormant: u8,
    pub cursor: u8,
}

pub(crate) struct Ansi16 {
    pub bg: Option<u8>,
    pub selected: Option<u8>,
    pub ramp: [Color; 4],
    pub attn: u8,
    pub err: u8,
    pub calm: u8,
    pub attn_ink: u8,
}

pub(crate) struct Ansi8 {
    pub ramp: [Color; 4],
    pub attn: u8,
    pub err: u8,
    pub calm: u8,
    pub attn_ink: u8,
}

const I7: Color = Color::Indexed(7);
const I8: Color = Color::Indexed(8);
const I0: Color = Color::Indexed(0);

/// Graphite's eight-colour form, shared by every dark theme.
static DARK_ANSI8: Ansi8 =
    Ansi8 { ramp: [Color::Reset, I7, I8, I8], attn: 3, err: 1, calm: 6, attn_ink: 0 };
static LIGHT_ANSI8: Ansi8 =
    Ansi8 { ramp: [Color::Reset, I0, I8, I8], attn: 3, err: 1, calm: 6, attn_ink: 15 };

/// 06 §2.2 (truecolor), §2.6 (256), §2.7 (16/8), §2.8 (mono).
static GRAPHITE: Palette = Palette {
    ground: Ground::Dark,
    kind: Kind::Paper,
    truecolor: TrueColor {
        bg: 0x131417,
        selected: 0x272B31,
        rest: [0xE9E7E1, 0xB6B2A9, 0x8C8880, 0x5E5B55],
        sel: [0xF1EFE9, 0xC3BFB6, 0x9A968D, 0x6B675F],
        attn: 0xF0A93A,
        err: 0xD5809A,
        calm: 0x6FBFB0,
        attn_ink: 0x131417,
        ghost: 0x5E5B55,
        dormant: 0x8C8880,
        cursor: 0xF1EFE9,
        diff: Some((0x1E2C28, 0x2E2127)),
        diff_hi: Some((0x2D413B, 0x45333B)),
        tints: Some(Tints {
            // Shared Graphite hue identities in OKLCH; lightness/chroma adapted
            // to this ground, gamut-mapped at fixed hue. No selection fade.
            ring: [
                0xF47A7A, 0xBAA601, 0x7EB850, 0x20C188, 0x00BCB9, 0x00B8D8, 0x46ACFC, 0x9697FF,
                0xD182DA, 0xEB79AA,
            ],
            fade: 0.70,
        }),
        shadow: 0x131417,
    },
    ansi256: Ansi256 {
        bg: Some(234),
        selected: Some(236),
        // 246 fails AA on the selected surface — 06 §2.6 says use 248 on
        // 236; one ramp means 248 everywhere.
        ramp: [253, 250, 248, 241],
        attn: 214,
        err: 175,
        calm: 73,
        attn_ink: 234,
        ghost: 241,
        dormant: 246,
        cursor: 253,
    },
    ansi16: Ansi16 {
        bg: None,
        selected: Some(8),
        ramp: [Color::Reset, I7, I8, I8],
        attn: 11,
        err: 1,
        calm: 6,
        attn_ink: 0,
    },
    ansi8: &DARK_ANSI8,
};

/// 06 §2.3 (truecolor), §2.6 light (256), §2.7 (16/8), §2.8 (mono).
static CHALK: Palette = Palette {
    ground: Ground::Light,
    kind: Kind::Paper,
    truecolor: TrueColor {
        bg: 0xFAF8F4,
        selected: 0xE7E3DA,
        rest: [0x22252B, 0x4C4F57, 0x5F6169, 0x8B8D94],
        sel: [0x1B1E23, 0x43464E, 0x585A62, 0x82848B],
        attn: 0x8F5600,
        err: 0x732E41,
        calm: 0x0B5F55,
        attn_ink: 0xFFFFFF,
        ghost: 0x8B8D94,
        dormant: 0x5F6169,
        cursor: 0x1B1E23,
        diff: Some((0xDFEBE4, 0xF2E0E4)),
        diff_hi: Some((0xC9D8CF, 0xE2CBD0)),
        tints: Some(Tints {
            // Shared Graphite hue identities in OKLCH; lightness/chroma adapted
            // to this ground, gamut-mapped at fixed hue. No selection fade.
            ring: [
                0xA12E36, 0x6A5E00, 0x3C6D00, 0x006F4C, 0x006C6A, 0x00697C, 0x00629E, 0x534DAE,
                0x84398D, 0x9A2F63,
            ],
            fade: 0.76,
        }),
        shadow: 0xFAF8F4,
    },
    ansi256: Ansi256 {
        bg: None,
        // 06 §2.6: light-256 never paints `selected` (fails AA); the cursor
        // card is signalled structurally only.
        selected: None,
        ramp: [235, 238, 241, 243],
        attn: 94,
        err: 125,
        calm: 23,
        attn_ink: 255,
        ghost: 243,
        dormant: 241,
        cursor: 235,
    },
    ansi16: Ansi16 {
        bg: None,
        selected: Some(7),
        ramp: [Color::Reset, I0, I8, I8],
        attn: 3,
        err: 1,
        calm: 6,
        attn_ink: 15,
    },
    ansi8: &LIGHT_ANSI8,
};

/// Neovim's `blue.vim` as a mesimon theme: the navy is verbatim, the gold is
/// spent on needs-you alone (navy ink on a gold title row — the Borland menu
/// bar), and the body is cream. Two things did NOT survive the numbers: the
/// scheme's `#005faf` cursor line is L* 40 and a mid-ramp grey measures 2.7:1
/// on it, so the cursor card is one step up on the navy's own hue; and a tag
/// tint faded INTO the navy takes on its hue, so the fade target is a neutral
/// at the ground's lightness (`shadow`).
static BLUE: Palette = Palette {
    ground: Ground::Dark,
    kind: Kind::ChromaticGround,
    truecolor: TrueColor {
        bg: 0x000087,
        selected: 0x2C3590,
        rest: [0xF6F0E7, 0xD1CBC3, 0xB0AAA2, 0x7B766F],
        sel: [0xFCF6ED, 0xD6D1C8, 0xB5B0A7, 0x868179],
        attn: 0xFFD700,
        err: 0xFF7F50,
        calm: 0x59D3D3,
        attn_ink: 0x000087,
        ghost: 0x7B766F,
        dormant: 0xB0AAA2,
        cursor: 0xFCF6ED,
        diff: Some((0x102695, 0x2E177D)),
        diff_hi: Some((0x383AAE, 0x482C95)),
        tints: Some(Tints {
            // Shared Graphite hue identities in OKLCH; lightness/chroma adapted
            // to this ground, gamut-mapped at fixed hue. No selection fade.
            ring: [
                0xFF8887, 0xBFAC15, 0x80BB52, 0x21C289, 0x00BFBB, 0x00BBDC, 0x52B2FF, 0xA0A2FF,
                0xDE8EE6, 0xF986B7,
            ],
            fade: 0.70,
        }),
        shadow: 0x242424,
    },
    ansi256: Ansi256 {
        bg: Some(18),
        // 19, not 25: the same hue one step lighter. 25 (`#005faf`) puts
        // dim2 at 3.0 on it.
        selected: Some(19),
        ramp: [255, 252, 249, 245],
        attn: 220,
        err: 209,
        calm: 80,
        attn_ink: 18,
        ghost: 245,
        dormant: 249,
        cursor: 255,
    },
    ansi16: Ansi16 {
        bg: Some(4),
        // Not 6 (Norton's black-on-cyan): `code_bg()` is this surface and
        // rest-ramp text on cyan is 2.8:1.
        selected: Some(12),
        ramp: [Color::Indexed(15), I7, I7, I8],
        attn: 11,
        // Bright red and bright cyan: the dark pair is 1.7:1 on navy.
        err: 9,
        calm: 14,
        attn_ink: 4,
    },
    ansi8: &DARK_ANSI8,
};

/// Amber on black with white base text (2026-09-03). The ground, the cursor
/// surface, the three dim steps, the bars and `calm` are amber, a step less
/// bright than the first cut; the base step of each ramp is cream-white;
/// `attn` is the amber at full beam, above every other amber token by ≥ 8
/// L*; `err` is red so the armed-delete flash is red; the diff has tints.
/// It shipped first with every token amber (body text included) and then
/// for an hour as a glow with grey dims; the author asked for this shape.
static AMBER: Palette = Palette {
    ground: Ground::Dark,
    kind: Kind::Ladder,
    truecolor: TrueColor {
        // The original ground and one step up on it (L* 6 / 14.6).
        bg: 0x1B1201,
        selected: 0x322205,
        // Base cream-white (C* 7.6); the dims are the original ladder's
        // rungs a step less bright — L* 61 / 52 / 34, contrast 6.1 / 4.5 /
        // 2.25 on the ground.
        rest: [0xF3ECDE, 0xC08B1E, 0xA0751C, 0x664A14],
        sel: [0xF9F3E7, 0xC9931F, 0xAA7D1F, 0x70521A],
        // The beam: L* 77.5, C* 82.7, hue 77°.
        attn: 0xFFB000,
        // Red, 57° off the phosphor: L* 62.7, C* 55.5, 6.4 on the ground.
        err: 0xF26D78,
        // The original pale rung: C* 45, dE ≥ 20 from every ramp step.
        calm: 0xDEAE65,
        attn_ink: 0x1B1201,
        ghost: 0x664A14,
        dormant: 0xA0751C,
        // L* 68: a rung under the beam, above dim1.
        cursor: 0xD59B2C,
        // The ground one step toward calm and toward err; the del tint is
        // 49° off the phosphor and dE 22 from the cursor surface, which is
        // what makes the delete flash a RED flash here.
        diff: Some((0x33280A, 0x4E1717)),
        diff_hi: Some((0x4A3B14, 0x6F2324)),
        tints: Some(Tints {
            // Shared Graphite hue identities in OKLCH; lightness/chroma adapted
            // to this ground, gamut-mapped at fixed hue. No selection fade.
            ring: [
                0xF47A7A, 0xBAA601, 0x7EB850, 0x20C188, 0x00BCB9, 0x00B8D8, 0x46ACFC, 0x9697FF,
                0xD182DA, 0xEB79AA,
            ],
            fade: 0.70,
        }),
        shadow: 0x161616,
    },
    ansi256: Ansi256 {
        // The cube has no dark amber, so the ground is the grey ramp's; the
        // base is 230 (`#ffffd7`), the cube's cream, over the original
        // 172 / 136 / 94 rungs.
        bg: Some(232),
        selected: Some(234),
        ramp: [230, 172, 136, 94],
        attn: 214,
        err: 203,
        calm: 179,
        attn_ink: 232,
        ghost: 94,
        dormant: 136,
        cursor: 178,
    },
    ansi16: Ansi16 {
        bg: None,
        // With the dims on 8 nothing survives a surface of 8, and 7 is lighter
        // than 3: the cursor card is structural, the chalk-256 road.
        selected: None,
        ramp: [Color::Reset, Color::Indexed(3), I8, I8],
        attn: 11,
        // Bright red: the dark one is what the flash has to be seen against.
        err: 9,
        calm: 6,
        attn_ink: 0,
    },
    ansi8: &DARK_ANSI8,
};

/// A phosphor GLOW (author 2026-09-03, "make it more beautiful and white
/// text"): the ground and the accent share the hue and the INK is white —
/// both ramps a cool white leaned onto the phosphor's hue (C* ≤ 8.2, like
/// paper's), `attn` the phosphor at full beam, `calm` mint, `err` a red 124°
/// off the hue so the armed-delete flash is red, and the diff tinted. The
/// first green painted every token green (a P1 monitor) and was a screen
/// you squint at; the author kept this shape ("green leave as is, it was
/// good") when amber went back to its ladder.
static GREEN: Palette = Palette {
    ground: Ground::Dark,
    kind: Kind::Phosphor,
    truecolor: TrueColor {
        // L* 7.4, hue 149°.
        bg: 0x081A0C,
        selected: 0x18301E,
        rest: [0xE8F1E6, 0xB9C3B7, 0x8D968B, 0x5F675E],
        sel: [0xF0F8EE, 0xC1CBBF, 0x949D92, 0x6A736A],
        // L* 81.2, C* 81.7, hue 144°.
        attn: 0x45E66B,
        err: 0xF26D78,
        // Mint: C* 28.
        calm: 0xA3D6AE,
        attn_ink: 0x081A0C,
        ghost: 0x5F675E,
        dormant: 0x8D968B,
        // L* 84, C* 35.
        cursor: 0x9FE0AF,
        diff: Some((0x123A20, 0x4A171A)),
        diff_hi: Some((0x19512D, 0x6A2428)),
        tints: Some(Tints {
            // Shared Graphite hue identities in OKLCH; lightness/chroma adapted
            // to this ground, gamut-mapped at fixed hue. No selection fade.
            ring: [
                0xF47A7A, 0xBAA601, 0x7EB850, 0x20C188, 0x00BCB9, 0x00B8D8, 0x46ACFC, 0x9697FF,
                0xD182DA, 0xEB79AA,
            ],
            fade: 0.70,
        }),
        shadow: 0x161616,
    },
    ansi256: Ansi256 {
        bg: Some(233),
        selected: Some(236),
        ramp: [255, 250, 248, 241],
        attn: 41,
        err: 203,
        calm: 114,
        attn_ink: 233,
        ghost: 241,
        dormant: 246,
        cursor: 157,
    },
    ansi16: Ansi16 {
        bg: None,
        selected: Some(8),
        ramp: [Color::Reset, I7, I8, I8],
        attn: 10,
        err: 9,
        calm: 2,
        attn_ink: 0,
    },
    ansi8: &DARK_ANSI8,
};

/// Solarized light (Ethan Schoonover), as far as the laws let it be: the
/// ground, the cursor surface and the four grey rungs are the canonical
/// values (base3, base2, base02 / base01 / base00 / base1), and that is the
/// look — warm cream paper, cool blue-grey ink. Two things did not survive
/// the numbers. Solarized's accents all sit at L* 49–60, so none of them
/// clears 4.5 on the cream (yellow is 2.98, red 4.29, cyan 2.93): the three
/// registers keep Solarized's hues and are darkened until they do. And
/// base01 / base00 fall to 4.39 / 3.64 on base2, so the `sel` dims are a
/// step darker than the canonical greys, the way chalk's are. The ring is
/// chalk's (measured on this cream: ≥ 6.4 on bg, ≥ 5.3 on base2) and it
/// fades into the cream itself — measured drift ≤ 20°, so no neutral
/// shadow is needed.
static SOLARIZED: Palette = Palette {
    ground: Ground::Light,
    kind: Kind::TintedPaper,
    truecolor: TrueColor {
        bg: 0xFDF6E3,
        selected: 0xEEE8D5,
        rest: [0x073642, 0x586E75, 0x657B83, 0x93A1A1],
        sel: [0x073642, 0x4E646B, 0x5C717A, 0x8A9898],
        // Solarized yellow (hue 84°) at L* 45: 4.9 on the cream, white ink
        // 5.3 on it.
        attn: 0x8A6600,
        // Solarized red darkened and quieted to C* 40, a register under attn.
        err: 0x9A4247,
        // Solarized cyan at L* 42, C* 25.
        calm: 0x1E6F6A,
        attn_ink: 0xFFFFFF,
        // base1 / base01 / base02: L* 65 / 45 / 20 (base00 sat exactly 15
        // L* under base1, on the bar ladder's line).
        ghost: 0x93A1A1,
        dormant: 0x586E75,
        cursor: 0x073642,
        // The cream a step toward green and toward red.
        diff: Some((0xE9EBCB, 0xF6DDD3)),
        diff_hi: Some((0xD5D8AF, 0xE7C8BB)),
        tints: Some(Tints {
            // Shared Graphite hue identities in OKLCH; lightness/chroma adapted
            // to this ground, gamut-mapped at fixed hue. No selection fade.
            ring: [
                0xA12E36, 0x6A5E00, 0x3C6D00, 0x006F4C, 0x006C6A, 0x00697C, 0x00629E, 0x534DAE,
                0x84398D, 0x9A2F63,
            ],
            fade: 0.76,
        }),
        shadow: 0xFDF6E3,
    },
    ansi256: Ansi256 {
        // Solarized's own cube mapping: base3 230, base02 235, base01 240,
        // base00 241, base1 245. Light-256 never paints `selected` (06 §2.6).
        bg: Some(230),
        selected: None,
        ramp: [235, 240, 241, 245],
        // The canonical accents (136 / 160 / 37) fail on 230 the same way
        // the truecolor ones do; these are chalk's darker indices.
        attn: 94,
        err: 124,
        calm: 30,
        attn_ink: 255,
        ghost: 245,
        dormant: 241,
        cursor: 235,
    },
    ansi16: Ansi16 {
        bg: None,
        selected: Some(7),
        ramp: [Color::Reset, I0, I8, I8],
        attn: 3,
        err: 1,
        calm: 6,
        attn_ink: 15,
    },
    ansi8: &LIGHT_ANSI8,
};

/// Graphite's sixteen-colour form, shared by every dark scheme (T-529):
/// sixteen colours cannot hold a tinted ground or a tinted ink, and saying
/// so is 06 §2.7.
const DARK_ANSI16: Ansi16 = Ansi16 {
    bg: None,
    selected: Some(8),
    ramp: [Color::Reset, I7, I8, I8],
    attn: 11,
    err: 1,
    calm: 6,
    attn_ink: 0,
};

/// Chalk's sixteen-colour form, shared by every light scheme.
const LIGHT_ANSI16: Ansi16 = Ansi16 {
    bg: None,
    selected: Some(7),
    ramp: [Color::Reset, I0, I8, I8],
    attn: 3,
    err: 1,
    calm: 6,
    attn_ink: 15,
};

/// Graphite on true black (T-529): every token graphite's, the ground
/// `#000000` for an OLED panel, and the diff tints re-stepped from it.
/// Every contrast rises (dim3 3.1 on the ground); Paper's clauses hold
/// unchanged.
static VOID: Palette = Palette {
    ground: Ground::Dark,
    kind: Kind::Paper,
    truecolor: TrueColor {
        bg: 0x000000,
        selected: 0x1C1D20,
        rest: [0xE9E7E1, 0xB6B2A9, 0x8C8880, 0x5E5B55],
        sel: [0xF1EFE9, 0xC3BFB6, 0x9A968D, 0x6B675F],
        attn: 0xF0A93A,
        err: 0xD5809A,
        calm: 0x6FBFB0,
        attn_ink: 0x000000,
        ghost: 0x5E5B55,
        dormant: 0x8C8880,
        cursor: 0xF1EFE9,
        diff: Some((0x0E1F1A, 0x22141A)),
        diff_hi: Some((0x1E3730, 0x3A2630)),
        tints: Some(Tints {
            // Graphite's ring: its hues at its lightness clear both surfaces
            // here by more, not less.
            ring: [
                0xF47A7A, 0xBAA601, 0x7EB850, 0x20C188, 0x00BCB9, 0x00B8D8, 0x46ACFC, 0x9697FF,
                0xD182DA, 0xEB79AA,
            ],
            fade: 0.70,
        }),
        shadow: 0x000000,
    },
    ansi256: Ansi256 {
        // The cube's black, then graphite's surface and ramp.
        bg: Some(16),
        selected: Some(235),
        ramp: [253, 250, 248, 241],
        attn: 214,
        err: 175,
        calm: 73,
        attn_ink: 16,
        ghost: 241,
        dormant: 246,
        cursor: 253,
    },
    ansi16: DARK_ANSI16,
    ansi8: &DARK_ANSI8,
};

/// Nord (Arctic Ice Studio) as a mesimon theme (T-529): nord0 is the
/// ground, nord1 the cursor surface, nord6 the ink, nord3 / nord8 the bars
/// and `calm`. Nord has no loud yellow — nord13 is C* 35 — so needs-you is
/// a yellow a step louder (C* 50, hue 82°) that still clears nord11's red
/// by the register budget; the red is lightened to L* 71 so the delete
/// flash reads on its hi tint over this soft L* 22 ground. The dims are
/// derived from the ink at graphite's contrast proportions; the ring is
/// graphite's hues re-lit for both surfaces (worst 4.5:1).
static NORD: Palette = Palette {
    ground: Ground::Dark,
    kind: Kind::Scheme,
    truecolor: TrueColor {
        bg: 0x2E3440,
        selected: 0x3B4252,
        rest: [0xECEFF4, 0xB5B8C0, 0x9398A0, 0x656A75],
        sel: [0xECEFF4, 0xB4B8C2, 0xA5AAB4, 0x737986],
        attn: 0xF2C26B,
        err: 0xED969E,
        calm: 0x88C0D0,
        attn_ink: 0x2E3440,
        ghost: 0x4C566A,
        dormant: 0x8A94A6,
        cursor: 0xECEFF4,
        diff: Some((0x274851, 0x583B3D)),
        diff_hi: Some((0x295764, 0x6D4649)),
        tints: Some(Tints {
            // Shared Graphite hue identities in OKLCH, lightness raised for
            // 4.5:1 on this L* 22 ground and its surface.
            ring: [
                0xFF8F8E, 0xC3AF1D, 0x84BF56, 0x2BC68D, 0x08C3C0, 0x05BEDF, 0x5CB5FF, 0xA4A7FE,
                0xE292EB, 0xFD89BA,
            ],
            fade: 0.70,
        }),
        shadow: 0x2E3440,
    },
    ansi256: Ansi256 {
        bg: Some(236),
        selected: Some(238),
        ramp: [255, 252, 248, 243],
        attn: 221,
        err: 210,
        calm: 110,
        attn_ink: 236,
        ghost: 243,
        dormant: 248,
        cursor: 255,
    },
    ansi16: DARK_ANSI16,
    ansi8: &DARK_ANSI8,
};

/// Catppuccin Mocha (T-529): `base` is the ground, `surface0` the cursor
/// surface, `text` the ink — lavender-tinted at C* 16 on the ground's own
/// hue, which is the whole look and what Paper's 8.2 refused. `peach` is
/// needs-you, deepened from `#FAB387` to C* 52 so it clears `maroon` by
/// the register budget; `teal` is `calm`; `surface2` / `overlay2` the bars.
static MOCHA: Palette = Palette {
    ground: Ground::Dark,
    kind: Kind::Scheme,
    truecolor: TrueColor {
        bg: 0x1E1E2E,
        selected: 0x313244,
        rest: [0xCDD6F4, 0x9DA4BE, 0x7D829A, 0x54576C],
        sel: [0xCDD6F4, 0x9DA4BE, 0x9196B0, 0x65697F],
        attn: 0xFFA46B,
        err: 0xEBA0AC,
        calm: 0x94E2D5,
        attn_ink: 0x1E1E2E,
        ghost: 0x585B70,
        dormant: 0x9399B2,
        cursor: 0xCDD6F4,
        diff: Some((0x1B3A35, 0x44282D)),
        diff_hi: Some((0x255049, 0x5F3940)),
        tints: Some(Tints {
            // Graphite's ring: ≥ 4.7:1 on both surfaces here.
            ring: [
                0xF47A7A, 0xBAA601, 0x7EB850, 0x20C188, 0x00BCB9, 0x00B8D8, 0x46ACFC, 0x9697FF,
                0xD182DA, 0xEB79AA,
            ],
            fade: 0.70,
        }),
        shadow: 0x1E1E2E,
    },
    ansi256: Ansi256 {
        // The cube's periwinkle column (189 / 146 / 103 / 60) is the ink's
        // hue at four values; the ground and surface are the grey ramp's.
        bg: Some(234),
        selected: Some(237),
        ramp: [189, 146, 103, 60],
        attn: 216,
        err: 217,
        calm: 80,
        attn_ink: 234,
        ghost: 60,
        dormant: 103,
        cursor: 189,
    },
    ansi16: DARK_ANSI16,
    ansi8: &DARK_ANSI8,
};

/// Tokyo Night (T-529): `bg` and `bg_highlight` are the surfaces, `fg` the
/// ink — C* 23, the most tinted ink in the set, and the dims stay on its
/// hue. `orange` is needs-you; the red is quieted to C* 40 so the orange
/// stays the loudest; `teal` is `calm`; `fg_gutter` and `comment` the bars.
static TOKYO: Palette = Palette {
    ground: Ground::Dark,
    kind: Kind::Scheme,
    truecolor: TrueColor {
        bg: 0x1A1B26,
        selected: 0x292E42,
        rest: [0xC0CAF5, 0x929ABC, 0x787F9C, 0x51546A],
        sel: [0xC0CAF5, 0x929BBF, 0x8891B3, 0x5D6480],
        attn: 0xFF9E64,
        err: 0xE4849C,
        calm: 0x73DACA,
        attn_ink: 0x1A1B26,
        ghost: 0x414868,
        dormant: 0x7982A9,
        cursor: 0xC0CAF5,
        diff: Some((0x173631, 0x40252B)),
        diff_hi: Some((0x214C45, 0x5B363E)),
        tints: Some(Tints {
            // Graphite's ring: ≥ 5.0:1 on both surfaces here.
            ring: [
                0xF47A7A, 0xBAA601, 0x7EB850, 0x20C188, 0x00BCB9, 0x00B8D8, 0x46ACFC, 0x9697FF,
                0xD182DA, 0xEB79AA,
            ],
            fade: 0.70,
        }),
        shadow: 0x1A1B26,
    },
    ansi256: Ansi256 {
        bg: Some(234),
        selected: Some(236),
        ramp: [189, 146, 103, 60],
        attn: 215,
        err: 211,
        calm: 80,
        attn_ink: 234,
        ghost: 60,
        dormant: 103,
        cursor: 189,
    },
    ansi16: DARK_ANSI16,
    ansi8: &DARK_ANSI8,
};

/// Rosé Pine (T-529): `base` and `overlay` are the surfaces, `text` the
/// ink. `gold` is needs-you, pushed to C* 57, and `love` is quieted to
/// C* 44 so the one loud colour is still needs-you; `foam` is `calm`;
/// `highlight_med` and `subtle` the bars.
static ROSE: Palette = Palette {
    ground: Ground::Dark,
    kind: Kind::Scheme,
    truecolor: TrueColor {
        bg: 0x191724,
        selected: 0x26233A,
        rest: [0xE0DEF4, 0xACAABE, 0x848294, 0x575565],
        sel: [0xE0DEF4, 0xACAAC1, 0x89869D, 0x5E5B72],
        attn: 0xF8B95A,
        err: 0xE17893,
        calm: 0x9CCFD8,
        attn_ink: 0x191724,
        ghost: 0x403D52,
        dormant: 0x817D9E,
        cursor: 0xE0DEF4,
        diff: Some((0x0D3237, 0x3C2128)),
        diff_hi: Some((0x13484F, 0x57323B)),
        tints: Some(Tints {
            // Graphite's ring: ≥ 5.7:1 on both surfaces here.
            ring: [
                0xF47A7A, 0xBAA601, 0x7EB850, 0x20C188, 0x00BCB9, 0x00B8D8, 0x46ACFC, 0x9697FF,
                0xD182DA, 0xEB79AA,
            ],
            fade: 0.70,
        }),
        shadow: 0x191724,
    },
    ansi256: Ansi256 {
        bg: Some(233),
        selected: Some(236),
        ramp: [189, 146, 103, 60],
        attn: 222,
        err: 211,
        calm: 152,
        attn_ink: 233,
        ghost: 60,
        dormant: 103,
        cursor: 189,
    },
    ansi16: DARK_ANSI16,
    ansi8: &DARK_ANSI8,
};

/// Gruvbox dark (T-529): `bg` / `bg1` the surfaces, `fg` the ink — a C* 22
/// cream on a neutral ground, which no earlier kind admitted. `yellow` is
/// the beam at C* 74; the red is lightened to `#F58A74` so the delete flash
/// reads on its hi tint; `aqua` is `calm`; `bg2` / `gray` the bars. The
/// 256 form is gruvbox's own (223 / 187 / 144 / 101 over 235 / 237).
static GRUVBOX: Palette = Palette {
    ground: Ground::Dark,
    kind: Kind::Scheme,
    truecolor: TrueColor {
        bg: 0x282828,
        selected: 0x3C3836,
        rest: [0xEBDBB2, 0xB3A88B, 0x938A74, 0x635F53],
        sel: [0xEBDBB2, 0xB4A88B, 0xA89D83, 0x766E5F],
        attn: 0xFABD2F,
        err: 0xF58A74,
        calm: 0x8EC07C,
        attn_ink: 0x282828,
        ghost: 0x504945,
        dormant: 0x928374,
        cursor: 0xEBDBB2,
        diff: Some((0x303D2B, 0x4A302A)),
        diff_hi: Some((0x3A4C34, 0x5E3B33)),
        tints: Some(Tints {
            // Shared Graphite hue identities in OKLCH; the red, violet and
            // pink lifted a step for 4.5:1 on the L* 24 surface.
            ring: [
                0xF87D7D, 0xBAA600, 0x7EB84F, 0x21C188, 0x04BCB9, 0x09B8D7, 0x45ACFC, 0x9697FF,
                0xD485DE, 0xEF7CAD,
            ],
            fade: 0.70,
        }),
        shadow: 0x282828,
    },
    ansi256: Ansi256 {
        bg: Some(235),
        selected: Some(237),
        ramp: [223, 187, 144, 101],
        attn: 214,
        err: 209,
        calm: 108,
        attn_ink: 235,
        ghost: 239,
        dormant: 245,
        cursor: 223,
    },
    ansi16: DARK_ANSI16,
    ansi8: &DARK_ANSI8,
};

/// Catppuccin Latte (T-529): `base` is the paper, `crust` the cursor
/// surface, `text` the ink — slate on a cool paper, the ink on the paper's
/// own hue, which TintedPaper's 90° clause refused. Latte's `peach` is L*
/// 60 and 3.3:1 on the paper, so needs-you is a darker peach at L* 44;
/// `red` and `teal` are darkened the same way, as Solarized's accents were.
/// The cursor bar is a step under the ink so the bar ladder holds.
static LATTE: Palette = Palette {
    ground: Ground::Light,
    kind: Kind::Scheme,
    truecolor: TrueColor {
        bg: 0xEFF1F5,
        selected: 0xDCE0E8,
        rest: [0x4C4F69, 0x64677E, 0x6D7086, 0x9E9FB0],
        sel: [0x4C4F69, 0x5A5C75, 0x63657D, 0x9092A5],
        attn: 0xB04A00,
        err: 0xA8323F,
        calm: 0x0F6B70,
        attn_ink: 0xFFFFFF,
        ghost: 0x9CA0B0,
        dormant: 0x6C6F85,
        cursor: 0x33354A,
        diff: Some((0xC9ECEE, 0xFCDBDA)),
        diff_hi: Some((0xACDADD, 0xEFC5C4)),
        tints: Some(Tints {
            // Chalk's ring: ≥ 4.7:1 on both surfaces here.
            ring: [
                0xA12E36, 0x6A5E00, 0x3C6D00, 0x006F4C, 0x006C6A, 0x00697C, 0x00629E, 0x534DAE,
                0x84398D, 0x9A2F63,
            ],
            fade: 0.76,
        }),
        shadow: 0xEFF1F5,
    },
    ansi256: Ansi256 {
        // Light-256 never paints `selected` (06 §2.6); chalk's darker
        // accent indices, since Latte's own fail on 255 as its truecolor
        // ones fail on the paper.
        bg: Some(255),
        selected: None,
        ramp: [236, 239, 242, 245],
        attn: 130,
        err: 125,
        calm: 30,
        attn_ink: 231,
        ghost: 245,
        dormant: 242,
        cursor: 236,
    },
    ansi16: LIGHT_ANSI16,
    ansi8: &LIGHT_ANSI8,
};

/// Gruvbox light (T-529): `bg` / `bg1` the surfaces — a C* 22 cream-yellow
/// paper, twice what TintedPaper allows — `fg` the ink. Every accent is
/// darkened to clear the paper, Solarized's move: `yellow` to L* 42,
/// `red` to L* 40 and C* 38 under the register budget, `aqua` to L* 41.
/// The 256 form is gruvbox's own greys (237 / 239 / 241 / 243 on 230).
static GRUVBOX_LIGHT: Palette = Palette {
    ground: Ground::Light,
    kind: Kind::Scheme,
    truecolor: TrueColor {
        bg: 0xFBF1C7,
        selected: 0xEBDBB2,
        rest: [0x3C3836, 0x605B52, 0x777063, 0xA7A088],
        sel: [0x3C3836, 0x615A51, 0x6B6358, 0x9A9079],
        attn: 0x8A5A06,
        err: 0x974546,
        calm: 0x386A4B,
        attn_ink: 0xFFFFFF,
        ghost: 0x928374,
        dormant: 0x665C54,
        cursor: 0x3C3836,
        diff: Some((0xD4EBDB, 0xFBDBD9)),
        diff_hi: Some((0xBBD9C4, 0xEEC5C3)),
        tints: Some(Tints {
            // Chalk's ring: ≥ 4.5:1 on both surfaces here.
            ring: [
                0xA12E36, 0x6A5E00, 0x3C6D00, 0x006F4C, 0x006C6A, 0x00697C, 0x00629E, 0x534DAE,
                0x84398D, 0x9A2F63,
            ],
            fade: 0.76,
        }),
        // A neutral at the paper's lightness: the paper is C* 22, and a
        // bar faded into it would go yellow.
        shadow: 0xF2F2F2,
    },
    ansi256: Ansi256 {
        bg: Some(230),
        selected: None,
        ramp: [237, 239, 241, 243],
        attn: 94,
        err: 124,
        calm: 29,
        attn_ink: 231,
        ghost: 243,
        dormant: 241,
        cursor: 237,
    },
    ansi16: LIGHT_ANSI16,
    ansi8: &LIGHT_ANSI8,
};

/// A VFD cyan glow (T-529): green's shape at hue 192°. sRGB cannot make a
/// cyan past C* 45 (`#00FFFF` is C* 50 in Lab), so the Phosphor clause's
/// beam floor is 45 with the beam the most chromatic token by ≥ 12 —
/// which is what "C* ≥ 60" was for on amber and green. The ink is green's
/// cool white leaned onto the hue; `err` is a red quieted to C* 32 so it
/// sits the budget under the beam; `calm` is the hue gone pale at L* 88,
/// held dE ≥ 20 from every ramp step by its lightness.
static ICE: Palette = Palette {
    ground: Ground::Dark,
    kind: Kind::Phosphor,
    truecolor: TrueColor {
        // L* 8.2, hue 193°.
        bg: 0x071B1A,
        selected: 0x153030,
        rest: [0xE6F1F2, 0xADBBBB, 0x829190, 0x526262],
        sel: [0xEEF8F9, 0xB2C1C1, 0x849797, 0x546766],
        // The beam: L* 83.2, C* 45.2, hue 192°.
        attn: 0x2EE6E0,
        // L* 67, C* 32, hue 10°: 7.0 on the ground.
        err: 0xDC8D9A,
        calm: 0xA1EAE5,
        attn_ink: 0x071B1A,
        ghost: 0x526262,
        dormant: 0x829190,
        // L* 84, C* 30: the hue without the beam.
        cursor: 0x83E1DC,
        diff: Some((0x0F3130, 0x3B2025)),
        diff_hi: Some((0x174745, 0x563137)),
        tints: Some(Tints {
            // Graphite's ring: ≥ 5.2:1 on both surfaces here.
            ring: [
                0xF47A7A, 0xBAA601, 0x7EB850, 0x20C188, 0x00BCB9, 0x00B8D8, 0x46ACFC, 0x9697FF,
                0xD182DA, 0xEB79AA,
            ],
            fade: 0.70,
        }),
        shadow: 0x161616,
    },
    ansi256: Ansi256 {
        bg: Some(233),
        selected: Some(236),
        ramp: [255, 250, 248, 241],
        attn: 51,
        err: 210,
        calm: 159,
        attn_ink: 233,
        ghost: 241,
        dormant: 246,
        cursor: 152,
    },
    ansi16: Ansi16 {
        bg: None,
        selected: Some(8),
        ramp: [Color::Reset, I7, I8, I8],
        attn: 14,
        err: 9,
        calm: 6,
        attn_ink: 0,
    },
    ansi8: &DARK_ANSI8,
};

pub(crate) struct Theme {
    pub profile: Profile,
    /// Decoration support is independent of foreground/background color depth.
    pub underline_colors: bool,
    /// Block glyphs may stop short of cell edges in font-based renderers.
    pub block_gaps: bool,
    /// The terminal's own ground, where known (T-2181). Sixteen and eight
    /// colours paint no page under most themes, so there it is the ground.
    terminal: Option<Ground>,
    pub flavor: Flavor,
    /// Painted page background; None rides the terminal default.
    pub bg: Option<Color>,
    /// Cursor-card surface; None where the profile cannot paint it
    /// (mono, and light-256 per 06 §2.6 — signalled structurally instead).
    pub selected_bg: Option<Color>,
    pub rest: Ramp,
    pub sel: Ramp,
    pub attn: Color,
    pub err: Color,
    pub calm: Color,
    pub attn_ink: Color,
    bar_ghost: Color,
    bar_dormant: Color,
    bar_cursor: Color,
}

/// The shin's inks for one frame (`Theme::creature_ink`): the body's four
/// values, the face, and the props by meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CreatureInk {
    pub hi: Color,
    pub body: Color,
    pub shade: Color,
    pub deep: Color,
    pub eye: Color,
    pub glint: Color,
    pub blush: Color,
    pub dim: Color,
    pub drop: Color,
    pub calm: Color,
    pub attn: Color,
    pub err: Color,
    pub bezel: Color,
    pub screen: Color,
    pub code: Color,
    pub add: Color,
    /// The crown on the stems (T-1186), or `None` where the theme does not
    /// paint tags and the stems stay as they are.
    pub crown: Option<CrownInk>,
    /// The egg the shin hatches from (T-1252).
    pub shell: ShellInk,
}

/// The egg's shell (T-1252): a step lighter than the body on a dark ground
/// and a step nearer the ground on a light one, lit and shaded as the body
/// is; the shaded edge also inks its speckles. Greys only, none of them the
/// body's own, so a shard over the hatched shin stands apart from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShellInk {
    pub lit: Color,
    pub face: Color,
    pub shade: Color,
}

/// The crown's inks on the shin's stems (T-1186): its tint lit, plain and
/// shaded as the body is, and the flash it gives as its lightning leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CrownInk {
    pub lit: Color,
    pub tint: Color,
    pub shade: Color,
    pub flash: Color,
}

/// How many tag tints exist. A tag's index is `stable_hash(name) % PIPS`, so
/// the same tag is the same colour on every machine and in every screenshot —
/// never its position in a list, or two people see different boards.
///
/// Ten, because that is `MAX_TAGS_PER_GROUP`: one axis can now be entirely
/// colour-distinct, which is the only count that makes the tint mean anything
/// within a group. Six shipped first and ran out in use (author 2026-09-01) —
/// a board with two axes was collapsing four names onto the same tint. The
/// two constants are pinned together by `tag_tints_agree`.
pub const PIPS: usize = 10;

const fn hex(rgb: u32) -> Color {
    Color::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// How much of the needs-you colour a lowered hand keeps (T-888).
const LOWERED_KEEP: f32 = 0.5;

/// How much lighter the jump pill's ground is under the pointer, per
/// channel (T-1174): Claude Code's own step, 15 dark and 12 light.
const PILL_HOVER_STEP: u8 = 14;

/// `a` weighted `k` against `b`, channel by channel. Only two RGB colours
/// have a halfway; anything else is `a` from the half up and `b` below it.
pub(crate) fn mix(a: Color, b: Color, k: f32) -> Color {
    let (Color::Rgb(ar, ag, ab), Color::Rgb(br, bg, bb)) = (a, b) else {
        return if k >= 0.5 { a } else { b };
    };
    let k = k.clamp(0.0, 1.0);
    let ch = |x: u8, y: u8| (x as f32 * k + y as f32 * (1.0 - k)).round() as u8;
    Color::Rgb(ch(ar, br), ch(ag, bg), ch(ab, bb))
}

/// How much of its lift the shimmer's crest gives `cell` of `cells`,
/// `at_ms` into its clock (T-794): a soft crest crosses the cells right to
/// left in `PR_SHIMMER_MS`, back left to right in as long (T-858), then
/// rests for `PR_SHIMMER_REST_MS`, again. 0 off the crest,
/// `PR_SHIMMER_PEAK` on it. Book the next sweep frame independently
/// of the pipeline glyph, sleeping through the rest.
fn shimmer_crest(at_ms: u64, cells: usize, cell: usize) -> f32 {
    if cells == 0 {
        return 0.0;
    }
    let cycle = 2 * PR_SHIMMER_MS + PR_SHIMMER_REST_MS;
    let at = at_ms % cycle;
    if at >= 2 * PR_SHIMMER_MS {
        crate::frame_clock::after_ms(cycle - at);
        return 0.0;
    }
    crate::frame_clock::after_ms(50);
    let t = (at % PR_SHIMMER_MS) as f32 / PR_SHIMMER_MS as f32;
    let span = cells as f32 + 2.0 * PR_SHIMMER_BAND;
    let front = if at < PR_SHIMMER_MS {
        cells as f32 + PR_SHIMMER_BAND - span * ease(t)
    } else {
        -PR_SHIMMER_BAND + span * ease(t)
    };
    crest(front, cell, PR_SHIMMER_BAND, PR_SHIMMER_PEAK)
}

/// A soft crest's lift on `cell`, its front at `front` (in cells): 0 from
/// `band` cells off it, `peak` on it.
fn crest(front: f32, cell: usize, band: f32, peak: f32) -> f32 {
    let d = 1.0 - ((cell as f32 + 0.5) - front).abs() / band;
    if d <= 0.0 {
        return 0.0;
    }
    d * d * (3.0 - 2.0 * d) * peak
}

/// How much of its lift the picked link's crest gives `cell` of `cells`,
/// `at_ms` into its clock (T-1192): one soft crest crossing left to right in
/// `PICK_SHIMMER_MS`, a short rest, again — for as long as the link is
/// picked, so the pick never reads as a resting mark. 0 off the crest,
/// `PICK_SHIMMER_PEAK` on it.
fn pick_crest(at_ms: u64, cells: usize, cell: usize) -> f32 {
    if cells == 0 {
        return 0.0;
    }
    let at = at_ms % (PICK_SHIMMER_MS + PICK_SHIMMER_REST_MS);
    if at >= PICK_SHIMMER_MS {
        return 0.0;
    }
    let t = at as f32 / PICK_SHIMMER_MS as f32;
    let span = cells as f32 + 2.0 * PICK_SHIMMER_BAND;
    let front = -PICK_SHIMMER_BAND + span * ease(t);
    crest(front, cell, PICK_SHIMMER_BAND, PICK_SHIMMER_PEAK)
}

/// How far an acted pick's flash has faded, `ms` after the act, once its
/// hold is over (`ms >= LINK_ACK_HOLD_MS`): 0 at the hold's end, 1 at
/// `LINK_ACK_MS`.
fn ack_fade(ms: u64) -> f32 {
    ease((ms - LINK_ACK_HOLD_MS) as f32 / (LINK_ACK_MS - LINK_ACK_HOLD_MS) as f32)
}

/// Sine ease-in-out over `0..=1`: starts and lands gently.
fn ease(t: f32) -> f32 {
    0.5 - 0.5 * (std::f32::consts::PI * t.clamp(0.0, 1.0)).cos()
}

/// The selected question's crest crosses its words in this long, whatever
/// their length, at a steady reading pace, then rests `QUESTION_REST_MS`
/// (phase 1, the person: slower and more highlighted than the heading's
/// glint, which nobody could see).
pub(crate) const QUESTION_SWEEP_MS: u64 = 2_200;
const QUESTION_REST_MS: u64 = 400;
/// Cells either side of the question's crest that it brightens.
const QUESTION_BAND: f32 = 6.0;

/// A picked link's crest (T-1192, the author: "a slight constant shimmer
/// to prevent users from forgetting it's this state") crosses it in this
/// long, whatever its length, then rests `PICK_SHIMMER_REST_MS`.
pub(crate) const PICK_SHIMMER_MS: u64 = 1_400;
const PICK_SHIMMER_REST_MS: u64 = 600;
/// Cells either side of the pick's crest that it lifts.
const PICK_SHIMMER_BAND: f32 = 4.0;
/// How far the crest lifts the pick's ground toward the brightest ink.
const PICK_SHIMMER_PEAK: f32 = 0.8;
/// How long an acted pick flashes before it is let go (T-1192, the author:
/// "when clicking enter or copying the current selection I would animate
/// it before it being deselected"): up to the brightest ink in
/// `LINK_ACK_UP_MS`, held until `LINK_ACK_HOLD_MS`, then eased back to the
/// words as they were while the receded frame comes back.
pub(crate) const LINK_ACK_MS: u64 = 450;
const LINK_ACK_UP_MS: u64 = 90;
const LINK_ACK_HOLD_MS: u64 = 170;
/// A ticket key's tip comes up in the act flash's rise (T-1576), then holds.
pub(crate) const TIP_RISE_MS: u64 = LINK_ACK_UP_MS;

/// A 256-colour ground taken a step darker for the tip's shadow (T-1576):
/// two steps down the grey ramp, one step down each channel of the colour
/// cube (Solarized Light's 230 is cube yellow-white). The darkest of either,
/// and the sixteen terminal colours, have no darker step the theme knows.
fn shadow_256(n: u8) -> Option<Color> {
    match n {
        // The ramp's floor is 232: 233 steps to it, never to 231, the
        // cube's white (T-1576 review).
        233..=255 => Some(Color::Indexed((n - 2).max(232))),
        232 => None,
        17..=231 => {
            let c = n - 16;
            let (r, g, b) = (c / 36, c / 6 % 6, c % 6);
            let down = |v: u8| v.saturating_sub(1);
            Some(Color::Indexed(16 + 36 * down(r) + 6 * down(g) + down(b)))
        }
        _ => None,
    }
}

/// How long the crowning runs on a newly crowned card and page (T-411): the
/// time its wavefront takes to cross the title (T-442), whatever the title's
/// length — a card's twenty cells and a page's hundred finish together.
pub(crate) const CROWN_FLASH_MS: u64 = 1_300;
/// Cells of glow the wavefront trails, at most (half the title, at least
/// two, on a short one).
const CROWN_GLOW: f32 = 6.0;
/// Glow strength from which a lit cell's letter is written in ground ink;
/// below it the letter is bright ink cooling to the look it settles in.
const CROWN_INK_K: f32 = 0.6;
/// How long a card the crown just touched stays lit with the word for what
/// was done to it (T-411). With the lightning on (T-544) the beat counts
/// from the bolt's landing; the residue stays until the cursor rests there.
pub(crate) const CROWN_LIT_MS: u64 = 2_000;
/// How long the board's workflow mark stays lit after its workflow acted
/// (T-811): the train merged or asked, or a forge read found an edge. A
/// step up the grey ramp, drawn on the board's 100 ms frames.
pub(crate) const WORKFLOW_LIT_MS: u64 = 4_000;
/// How long a linked board's name in the header says what just went between
/// the crowns (T-733, the author: "in blue for a few seconds"), in the
/// crown's tint, before it settles back to the name alone.
pub(crate) const LINK_LIT_MS: u64 = 4_000;
/// The summary's wave crosses a card row in this long (T-696), whatever
/// the row's width; a finishing tick crosses twice.
pub(crate) const SUMMARY_SWEEP_MS: u64 = 700;
/// The board's first read of a summary fades its underline in over this
/// long (T-696; the author: "slower reveal and less noticeable, try to fade
/// easily"): no head, a long soft front easing each cell from the ground's
/// colour to its resting ink, left to right.
pub(crate) const SUMMARY_REVEAL_MS: u64 = 1_800;
/// Cells over which the reveal's front fades a cell in.
const SUMMARY_REVEAL_FADE: f32 = 12.0;
/// A resting card's new reply (T-720) fades in over this long: no head, a
/// soft front easing each cell from the ground to the row's muted ink, left
/// to right, the summary reveal's motion at a reader's pace.
pub(crate) const REPLY_REVEAL_MS: u64 = 1_400;
/// Cells over which the reply's front fades a cell in.
const REPLY_REVEAL_FADE: f32 = 10.0;
/// A running pipeline's words on a card or ticket page wear a shimmer: a soft
/// lift crosses them right to left in this long and back left to right in
/// as long (T-858), then rests for `PR_SHIMMER_REST_MS`, again for as long
/// as the pipeline runs.
pub(crate) const PR_SHIMMER_MS: u64 = 1_600;
const PR_SHIMMER_REST_MS: u64 = 800;
/// How much of its own colour a cell keeps when the board recedes behind
/// a card's dialog (T-817).
const RECEDE: f32 = 0.4;
/// Cells either side of the shimmer's crest that it lifts.
const PR_SHIMMER_BAND: f32 = 5.0;
/// The crest reaches the ramp's base ink, still neutral.
const PR_SHIMMER_PEAK: f32 = 1.0;
/// How much of the crown's tint a crown message's line keeps over the
/// ground (T-783): the colour reads as the crown's, the weight as a note's.
const CROWN_QUIET: f32 = 0.7;

/// The *Add a crown* card's crest (T-2079): how long it takes to cross, how
/// long it rests, its half-width in cells, how far past the tint it lifts
/// toward the brightest ink, and how much of the tint it lays on the ground.
pub(crate) const CROWN_SHIMMER_MS: u64 = 2_400;
pub(crate) const CROWN_SHIMMER_REST_MS: u64 = 800;
const CROWN_SHIMMER_BAND: f32 = 6.0;
const CROWN_SHIMMER_LIFT: f32 = 0.35;
const CROWN_SHIMMER_WASH: f32 = 0.12;
/// The landing's front crosses the struck title in this long (T-544),
/// whatever the title's length, like the crowning's.
pub(crate) const LAND_SWEEP_MS: u64 = 600;
/// The end of the lit beat, over which the title eases back to its own
/// look rather than snapping there.
pub(crate) const LAND_FADE_MS: u64 = 400;
/// Heat under which a cell of the bolt has cooled away.
const BOLT_GONE: f32 = 0.06;

/// One run of text under the crowning's sweep (T-442): how long ago the
/// crowning was, the run's width in cells, the look the text wears until the
/// front reaches it and the look it is left in, and the row's ground, which
/// the glow cools into.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CrownSweep {
    pub elapsed: u64,
    pub cells: usize,
    pub before: Style,
    pub after: Style,
    pub surface: Option<Color>,
}

/// What the crown's bolt does to the title it lands on (T-544), by the
/// word for what the crown did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LandKind {
    /// Lights it: the front leaves the crown's tint behind it.
    Lit,
    /// Puts it to sleep: the front leaves it dim (`parked`).
    Dim,
    /// Writes it in: no letter until the front reaches it (`created`,
    /// `restored` — a card that was not on the board a moment ago).
    Write,
    /// Burns it away: no letter once the glow has passed (`archived`).
    Burn,
}

impl LandKind {
    pub(crate) fn of(action: &str) -> Self {
        match action {
            "parked" => LandKind::Dim,
            "created" | "restored" => LandKind::Write,
            "archived" => LandKind::Burn,
            _ => LandKind::Lit,
        }
    }
}

/// One title the bolt landed on (T-544): how long ago it landed (negative
/// while the bolt is still on its way), the run's width in cells, the
/// title's own look, the look the landing holds it in for the beat, and
/// the row's ground, which the glow cools into.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Landing {
    pub kind: LandKind,
    pub ms: i64,
    pub cells: usize,
    pub plain: Style,
    pub held: Style,
    pub surface: Option<Color>,
}

impl Theme {
    /// Materialize one flavor at one profile from its table. Mono is derived
    /// rather than tabled: every ramp step is `Reset`, every register is
    /// `Reset`, and only the ink survives (for the profiles that paint it).
    pub fn new(flavor: Flavor, profile: Profile) -> Self {
        Self::dress(flavor, profile, None)
    }

    fn dress(flavor: Flavor, profile: Profile, terminal: Option<Ground>) -> Self {
        let p = flavor.palette();
        // A theme that leaves the page to a terminal of the other ground
        // would write light greys on white, or dark ones on black: there it
        // wears that ground's own table. A page of its own would not do: some
        // words are left to the terminal's ink, which is the page's colour.
        let other = terminal.filter(|t| *t != p.ground);
        let ansi16 = match other.filter(|_| p.ansi16.bg.is_none()) {
            Some(Ground::Light) => &LIGHT_ANSI16,
            Some(Ground::Dark) => &GRAPHITE.ansi16,
            None => &p.ansi16,
        };
        let ansi8 = match other {
            Some(Ground::Light) => &LIGHT_ANSI8,
            Some(Ground::Dark) => GRAPHITE.ansi8,
            None => p.ansi8,
        };
        // Only light Chalk leaves its page here, so only black is the other.
        let ansi256 = match other.filter(|_| p.ansi256.bg.is_none()) {
            Some(Ground::Dark) => &GRAPHITE.ansi256,
            _ => &p.ansi256,
        };
        let idx = Color::Indexed;
        let (bg, selected_bg, rest, sel, attn, err, calm, attn_ink, ghost, dormant, cursor) =
            match profile {
                Profile::TrueColor => {
                    let t = &p.truecolor;
                    (
                        Some(hex(t.bg)),
                        Some(hex(t.selected)),
                        Ramp::of(t.rest.map(hex)),
                        Ramp::of(t.sel.map(hex)),
                        hex(t.attn),
                        hex(t.err),
                        hex(t.calm),
                        hex(t.attn_ink),
                        hex(t.ghost),
                        hex(t.dormant),
                        hex(t.cursor),
                    )
                }
                Profile::Ansi256 => {
                    let a = ansi256;
                    let r = Ramp::of(a.ramp.map(idx));
                    (
                        a.bg.map(idx),
                        a.selected.map(idx),
                        r,
                        r,
                        idx(a.attn),
                        idx(a.err),
                        idx(a.calm),
                        idx(a.attn_ink),
                        idx(a.ghost),
                        idx(a.dormant),
                        idx(a.cursor),
                    )
                }
                Profile::Ansi16 => {
                    let a = ansi16;
                    let r = Ramp::of(a.ramp);
                    (
                        a.bg.map(idx),
                        a.selected.map(idx),
                        r,
                        r,
                        idx(a.attn),
                        idx(a.err),
                        idx(a.calm),
                        idx(a.attn_ink),
                        Color::Reset,
                        Color::Reset,
                        Color::Reset,
                    )
                }
                Profile::Ansi8 => {
                    let a = ansi8;
                    let r = Ramp::of(a.ramp);
                    (
                        None,
                        None,
                        r,
                        r,
                        idx(a.attn),
                        idx(a.err),
                        idx(a.calm),
                        idx(a.attn_ink),
                        Color::Reset,
                        Color::Reset,
                        Color::Reset,
                    )
                }
                Profile::Mono => (
                    None,
                    None,
                    MONO_RAMP,
                    MONO_RAMP,
                    Color::Reset,
                    Color::Reset,
                    Color::Reset,
                    idx(p.ansi16.attn_ink),
                    Color::Reset,
                    Color::Reset,
                    Color::Reset,
                ),
            };
        Theme {
            profile,
            underline_colors: true,
            block_gaps: false,
            terminal,
            flavor,
            bg,
            selected_bg,
            rest,
            sel,
            attn,
            err,
            calm,
            attn_ink,
            bar_ghost: ghost,
            bar_dormant: dormant,
            bar_cursor: cursor,
        }
    }

    pub fn with_underline_colors(mut self, supported: bool) -> Self {
        self.underline_colors = supported;
        self
    }

    pub fn with_block_gaps(mut self, gaps: bool) -> Self {
        self.block_gaps = gaps;
        self
    }

    /// The same theme on a terminal whose own background is `background`,
    /// or, where it did not say, `unasked`. Light is taken on that word;
    /// dark is not, being also what a board with no word at all goes by.
    pub(crate) fn on_terminal(&self, background: Option<Color>, unasked: Ground) -> Self {
        let ground = Ground::of_terminal(background, unasked);
        let known = background.is_some() || ground == Ground::Light;
        Self::dress(self.flavor, self.profile, known.then_some(ground))
            .with_underline_colors(self.underline_colors)
            .with_block_gaps(self.block_gaps)
    }

    /// The ground this theme's inks stand on: its own, except where the page
    /// is left to the terminal's (`dress`).
    pub(crate) fn ground(&self) -> Ground {
        let bare = match self.profile {
            Profile::Ansi256 => self.flavor.palette().ansi256.bg.is_none(),
            Profile::Ansi16 => self.bg.is_none(),
            Profile::Ansi8 => true,
            _ => false,
        };
        self.terminal.filter(|_| bare).unwrap_or(self.flavor.ground())
    }

    pub fn for_terminal(self, program: Option<&str>) -> Self {
        self.with_underline_colors(crate::underline::colors_supported(program))
            .with_block_gaps(program == Some("Apple_Terminal"))
    }

    /// Theme previews and appearance changes retain the endpoint's capabilities.
    pub fn variant(&self, flavor: Flavor) -> Self {
        Self::dress(flavor, self.profile, self.terminal)
            .with_underline_colors(self.underline_colors)
            .with_block_gaps(self.block_gaps)
    }

    /// Diff-pane line tints (M4b dogfood: full-line green/red grounds like
    /// every diff viewer): the page bg one step toward the calm/err
    /// registers — quiet by construction, so the one-saturated-colour law
    /// stands. TrueColor only; the indexed cube has no tint this quiet, so
    /// 256/16/8/mono keep the fg-register + glyph encoding alone. Every
    /// shipped flavor tints (the phosphors since 2026-09-03: a red `err`
    /// gave them a second hue); `None` stays for a palette that declares
    /// no `diff`.
    pub fn diff_add_bg(&self) -> Option<Color> {
        self.diff_tints().map(|(add, _)| add)
    }

    pub fn diff_del_bg(&self) -> Option<Color> {
        self.diff_tints().map(|(_, del)| del)
    }

    fn diff_tints(&self) -> Option<(Color, Color)> {
        if self.profile != Profile::TrueColor {
            return None;
        }
        self.flavor.palette().truecolor.diff.map(|(a, d)| (hex(a), hex(d)))
    }

    /// The changed words of a paired diff line (T-454) sit on their line's
    /// ground one step stronger, in bold. Value and weight only — the same
    /// hue as the line, and nothing that rivals `attn` (`test_chroma_law`).
    /// TrueColor only, like the line grounds; below it the bold is the mark.
    pub fn diff_add_hi(&self) -> Option<Color> {
        self.diff_hi().map(|(add, _)| add)
    }

    pub fn diff_del_hi(&self) -> Option<Color> {
        self.diff_hi().map(|(_, del)| del)
    }

    fn diff_hi(&self) -> Option<(Color, Color)> {
        if self.profile != Profile::TrueColor {
            return None;
        }
        self.flavor.palette().truecolor.diff_hi.map(|(a, d)| (hex(a), hex(d)))
    }

    /// The surface a transcript's code sits on. There is exactly ONE
    /// elevated surface in this design (the module header's two-painted-
    /// surfaces collapse), and the cursor card is only its first tenant —
    /// a code slab is the second, on a screen that has no cursor card to
    /// confuse it with. `None` where the profile paints no elevation
    /// (chalk-256, mono): there the code span keeps its backticks instead,
    /// the same call `pip()` makes for tag tints.
    pub fn code_bg(&self) -> Option<Color> {
        self.selected_bg
    }

    pub fn glyph_tier(&self) -> Tier {
        if self.profile == Profile::Mono {
            Tier::Ascii
        } else {
            Tier::Unicode
        }
    }

    pub(crate) fn has_colour(&self) -> bool {
        self.profile != Profile::Mono
    }

    /// SGR-7 is legal only in Mono/Ansi8 (06 §5.1).
    fn reverse_allowed(&self) -> bool {
        matches!(self.profile, Profile::Mono | Profile::Ansi8)
    }

    /// The tag ring, where this profile of this flavor has one.
    fn tints(&self) -> Option<&'static Tints> {
        if self.profile != Profile::TrueColor {
            return None;
        }
        self.flavor.palette().truecolor.tints.as_ref()
    }

    // -- text styles ---------------------------------------------------------

    pub fn base(&self) -> Style {
        Style::default().fg(self.rest.base)
    }
    pub fn dim1(&self) -> Style {
        Style::default().fg(self.rest.dim1)
    }
    pub fn dim2(&self) -> Style {
        Style::default().fg(self.rest.dim2)
    }
    pub fn dim3(&self) -> Style {
        Style::default().fg(self.rest.dim3)
    }
    /// Words read last. On paper the ramp's last step is a mark's ink, about
    /// 3:1 and less, too faint for a sentence (T-2181).
    pub fn quiet_words(&self) -> Style {
        match self.ground() {
            Ground::Light => self.dim2(),
            Ground::Dark => self.dim3(),
        }
    }

    /// The standing warnings' chip and mark (T-2177, `Flavor::warn`): the
    /// quiet yellow where the terminal can show one apart from needs-you's,
    /// bold bright ink where it cannot (16 colours and fewer, where the
    /// only yellow IS needs-you's, and a one-hue theme).
    pub fn warn_text(&self) -> Style {
        // A theme wearing the other ground's greys (T-2181: light Chalk on a
        // black terminal it leaves the page to) wears that ground's yellow
        // too: its own would be dark on dark.
        let worn = match self.ground() {
            g if g == self.flavor.ground() => self.flavor,
            Ground::Dark => Flavor::Graphite,
            Ground::Light => Flavor::Chalk,
        };
        let quiet = match (self.profile, worn.warn()) {
            (Profile::TrueColor, Some((rgb, _))) => Some(hex(rgb)),
            (Profile::Ansi256, Some((_, idx))) => Some(Color::Indexed(idx)),
            _ => None,
        };
        match quiet {
            Some(ink) => Style::default().fg(ink),
            None => self.base().add_modifier(Modifier::BOLD),
        }
    }
    pub fn attn_text(&self) -> Style {
        if self.has_colour() {
            Style::default().fg(self.attn)
        } else {
            Style::default().add_modifier(Modifier::BOLD)
        }
    }
    /// The crown's tint (T-411): the last ring colour, low-chroma by the tag
    /// law, so the one saturated colour stays needs-you's. No bold — the
    /// mark is the glyph, and one card in a hundred wearing it is what makes
    /// it read. Below the tinted profiles it is the quiet ramp, and the
    /// glyph carries it alone.
    pub fn crown_text(&self) -> Style {
        Style::default().fg(self.pip(5))
    }
    /// Ten stable hue identities shared by all themes. Only lightness and
    /// chroma adapt to the surfaces; tags keep their color off the cursor.
    /// Below TrueColor the named chips and underline carry the information.
    pub fn pip(&self, n: usize) -> Color {
        match self.tints() {
            Some(t) => hex(t.ring[n % PIPS]),
            None => self.rest.dim2,
        }
    }

    /// Fade only an untagged bar toward its neutral shadow. Tag colors no
    /// longer share the selection ladder: dimming them hid their identity.
    /// A card the collection left out (T-1579): the move trail's grey for
    /// every ink, the tag bar faded most of the way into the ground, no
    /// weight. `err` keeps its hue — an alarm holds in a de-emphasis — and
    /// where the profile has no ramp to step down, the terminal's dim.
    pub(crate) fn muted(&self, s: Style) -> Style {
        let mut s = s.remove_modifier(Modifier::BOLD);
        if s.fg != Some(self.err) {
            s.fg = Some(self.rest.dim3);
        }
        if s.underline_color.is_some() {
            s.underline_color = Some(self.rest.dim3);
        }
        if let Some(bg) = s.bg.filter(|bg| Some(*bg) != self.bg) {
            s.bg = Some(self.muted_tag_bar(bg));
        }
        if !self.has_colour() {
            s = s.add_modifier(Modifier::DIM);
        }
        s
    }

    /// A tag tint on a receded card (T-1579): 35% of it over the ground in
    /// truecolor, where a mix exists; the ghost bar below that, which has
    /// one grey and no ground to blend into.
    pub(crate) fn muted_tag_bar(&self, c: Color) -> Color {
        if self.profile == Profile::TrueColor {
            let ground = self.bg.unwrap_or(hex(self.flavor.palette().truecolor.shadow));
            mix(c, ground, 0.35)
        } else {
            self.bar_ghost
        }
    }

    /// The tag channel's cells on a receded card (T-1579): whichever of fg
    /// and bg carries a tint fades by `muted_tag_bar`; the ground stays the
    /// ground (the stripe end's gap is the surface in fg), and mono dims.
    pub(crate) fn muted_tag(&self, s: Style) -> Style {
        let mut s = s;
        let tint = |c: Color| Some(c) != self.bg && c != Color::Reset;
        if let Some(bg) = s.bg.filter(|c| tint(*c)) {
            s.bg = Some(self.muted_tag_bar(bg));
        }
        if let Some(fg) = s.fg.filter(|c| tint(*c)) {
            s.fg = Some(self.muted_tag_bar(fg));
        }
        if !self.has_colour() {
            s = s.add_modifier(Modifier::DIM);
        }
        s
    }

    pub(crate) fn faded(&self, base: Color, level: TagLevel) -> Color {
        // A tintless palette still fades its neutral block: the ladder is the
        // card's, not the ring's.
        let k = match level {
            TagLevel::Selected => return base,
            TagLevel::Rest => self.tints().map_or(0.70, |t| t.fade),
        };
        if self.profile != Profile::TrueColor {
            return base; // no ground to blend into, and one grey to blend
        }
        mix(base, hex(self.flavor.palette().truecolor.shadow), k)
    }

    /// Are the ten tag tints actually distinguishable here?
    ///
    /// Only in TrueColor, and only on a flavor with a ring. `pip()` collapses
    /// every tint to one grey otherwise, so anything that leans on colour
    /// alone (the picker's swatches, the ticket page's chips) has to say the
    /// name instead.
    pub fn paints_tags(&self) -> bool {
        self.tints().is_some()
    }

    /// The grey a tag with no colour is drawn in (T-1184): its chip's
    /// ground, under `tag_ink`, and its `░░` swatch in the picker. The ramp's
    /// second ink, which stands off the page at least as far as a tint does
    /// (the third falls under 4.5:1 on Amber) and has no hue to mistake for
    /// one.
    pub fn colorless_tag(&self) -> Color {
        self.rest.dim1
    }

    /// Ink for a name written on a tag-tinted ground: the page ground, which
    /// is the surface every tint was contrast-checked against.
    pub fn tag_ink(&self) -> Color {
        self.bg.unwrap_or(hex(self.flavor.palette().truecolor.bg))
    }

    pub fn err_text(&self) -> Style {
        Style::default().fg(self.err)
    }
    pub fn calm_text(&self) -> Style {
        Style::default().fg(self.calm)
    }

    /// The shin's inks (T-451), every one a token this theme already has.
    /// The value ramp carries the form: top edges catch the light and the
    /// underside falls away. The tag ring lends the blush and the drop their
    /// tints, and `attn` is the needs-you "!" and nothing else of it. The
    /// laptop's screen types its line in `calm` above old code in a quiet
    /// ink, on a screen darker than the ground.
    /// Truecolor may blend two of its own tokens; an indexed profile picks
    /// from its ramp, with no blush where there is no ring. No ink is ever
    /// `Reset`: a half block paints its lower pixel as a background, where
    /// `Reset` means the terminal's ground, not its ink. Mono draws no
    /// picture at all: `None`, and the page keeps the wordmark. `faded` is
    /// the exited body, sunk toward the ground.
    pub(crate) fn creature_ink(&self, faded: bool) -> Option<CreatureInk> {
        let light = self.ground() == Ground::Light;
        let (i0, i7, i8, i15) = (I0, I7, I8, Color::Indexed(15));
        let r = &self.rest;
        // The ground where the theme paints none: the flavor's own.
        let bg = self.bg.unwrap_or(hex(self.flavor.palette().truecolor.bg));
        let (hi, body, shade, deep, eye, glint) = match self.profile {
            Profile::Mono => return None,
            Profile::TrueColor => {
                if light {
                    (mix(r.dim3, bg, 0.45), mix(r.dim3, bg, 0.75), r.dim3, r.dim2, r.base, bg)
                } else {
                    (r.base, r.dim1, r.dim2, r.dim3, bg, self.sel.base)
                }
            }
            Profile::Ansi256 if light => (r.dim3, r.dim3, r.dim2, r.dim1, r.base, i15),
            Profile::Ansi256 => (r.base, r.dim1, r.dim2, r.dim3, self.bg.unwrap_or(i0), r.base),
            // Not 7 for the lit edge: it is the paper, and the figure lost its top.
            Profile::Ansi16 | Profile::Ansi8 if light => (i8, i8, i8, i0, i0, i15),
            Profile::Ansi16 => (i15, i7, i8, i8, i0, i15),
            Profile::Ansi8 => (i7, i7, i8, i8, i0, i7),
        };
        let blush = match self.tints() {
            Some(_) => mix(self.pip(9), body, if light { 0.55 } else { 0.65 }),
            None => body,
        };
        // The laptop: a frame a step off the body, a screen darker than
        // anything around it, and old code in a quiet ink on it.
        let (bezel, screen, code) = match self.profile {
            Profile::TrueColor if light => (r.dim1, r.base, r.dim3),
            Profile::TrueColor => (r.dim3, mix(bg, Color::Rgb(0, 0, 0), 0.65), r.dim1),
            Profile::Ansi256 if light => (r.dim1, r.base, r.dim3),
            Profile::Ansi256 => (r.dim3, Color::Indexed(16), r.dim1),
            _ => (i8, i0, i7),
        };
        // The crown's tint (`crown_text`'s), lit toward the ground's far end
        // the way the body's top edge is, shaded toward its near end; its
        // flash is the far end itself on a dark ground, and the ink, tinted,
        // on a light one, where the ground would erase the stems.
        let crown = self.tints().map(|_| {
            let tint = self.pip(5);
            if light {
                let (lit, shade) = (mix(tint, bg, 0.62), mix(tint, r.base, 0.7));
                CrownInk { lit, tint, shade, flash: mix(tint, r.base, 0.35) }
            } else {
                let (lit, shade) = (mix(tint, r.base, 0.7), mix(tint, bg, 0.7));
                CrownInk { lit, tint, shade, flash: self.sel.base }
            }
        });
        let shell = match self.profile {
            Profile::TrueColor => {
                if light {
                    let (lit, face) = (mix(r.dim3, bg, 0.55), mix(r.dim3, bg, 0.85));
                    ShellInk { lit, face, shade: mix(r.dim3, bg, 0.3) }
                } else {
                    let (face, shade) = (mix(r.base, r.dim1, 0.3), mix(r.base, r.dim1, 0.75));
                    ShellInk { lit: r.base, face, shade }
                }
            }
            Profile::Ansi256 if light => ShellInk { lit: r.dim3, face: r.dim3, shade: r.dim2 },
            Profile::Ansi256 => ShellInk { lit: r.base, face: r.base, shade: r.dim1 },
            Profile::Ansi16 | Profile::Ansi8 if light => ShellInk { lit: i8, face: i7, shade: i8 },
            Profile::Ansi16 => ShellInk { lit: i15, face: i15, shade: i7 },
            Profile::Ansi8 | Profile::Mono => ShellInk { lit: i7, face: i7, shade: i8 },
        };
        let mut ink = CreatureInk {
            hi,
            body,
            shade,
            deep,
            eye,
            glint,
            blush,
            dim: r.dim2,
            drop: self.pip(5),
            calm: self.calm,
            attn: self.attn,
            err: self.err,
            bezel,
            screen,
            code,
            add: self.calm,
            crown,
            shell,
        };
        if faded {
            let sink = |c: Color| match self.bg {
                Some(bg) if self.profile == Profile::TrueColor => mix(c, bg, 0.4),
                _ => r.dim3,
            };
            ink.hi = sink(ink.hi);
            ink.body = sink(ink.body);
            ink.shade = sink(ink.shade);
            ink.deep = sink(ink.deep);
            ink.glint = sink(ink.glint);
            ink.blush = ink.body;
            ink.crown = ink.crown.map(|c| CrownInk {
                lit: sink(c.lit),
                tint: sink(c.tint),
                shade: sink(c.shade),
                flash: sink(c.flash),
            });
            if light {
                ink.eye = sink(ink.eye);
            }
        }
        Some(ink)
    }

    /// The pairing QR's inks (T-497), dark modules then light, from tokens
    /// this theme already has. A camera reads a code dark on light whatever
    /// the ground, so a dark theme paints it on its own ink: the ground for
    /// the modules and the base ink for the paper, the pair every word on the
    /// board already stands on. Never `Reset`, for the half block's sake, as
    /// `creature_ink`. Mono draws no picture: `None`.
    pub(crate) fn qr_inks(&self) -> Option<(Color, Color)> {
        let light = self.ground() == Ground::Light;
        let r = &self.rest;
        match self.profile {
            Profile::Mono => None,
            Profile::TrueColor => {
                let bg = self.bg.unwrap_or(hex(self.flavor.palette().truecolor.bg));
                Some(if light { (r.base, bg) } else { (bg, r.base) })
            }
            Profile::Ansi256 if light => Some((r.base, self.bg.unwrap_or(Color::Indexed(15)))),
            Profile::Ansi256 => Some((self.bg.unwrap_or(I0), r.base)),
            Profile::Ansi16 => Some((I0, Color::Indexed(15))),
            Profile::Ansi8 => Some((I0, I7)),
        }
    }

    /// The MOVE ghost's blink (author 2026-08-30, "I press `<`, I expect the
    /// ticket to blink in place"): the grabbed card's title fg square-waves
    /// down the sel ramp — `sel.base` 400 ms, `sel.dim3` 400 ms — until it is
    /// dropped or the grab is cancelled. Grey ramp only, so the
    /// one-saturated-colour law (`test_attn_provenance*`) is untouched, and
    /// this is fg repainting on the redraw clock — real SGR blink stays
    /// banned for everything else (06 §8; the held card is the one sanctioned
    /// exception, superseding D19's blanket ban — STALE-MAP). BOLD rides both
    /// phases: it is the cursor-title treatment, not the blink. Mono's ramp
    /// is all Reset — no luminance to blink — so the ghost holds the steady
    /// cursor treatment there; its reversed surface already marks the grab.
    pub fn move_blink(&self, frame: usize) -> Style {
        const PHASE_FRAMES: usize = 4; // 4 × 100 ms redraw-clock frames
        let dark = self.has_colour() && !crate::glyphs::lit(frame, PHASE_FRAMES);
        let fg = if dark { self.sel.dim3 } else { self.sel.base };
        Style::default().fg(fg).add_modifier(Modifier::BOLD)
    }

    /// The pending-delete card (author 2026-09-03, "flash with a red tint
    /// until either delete or cancel"): from the first `d` to the second, or
    /// the stray key that cancels, the card square-waves between the diff's
    /// deleted-line treatment — `diff_del_bg` ground, `err` title — and its
    /// ordinary cursor surface, on the MOVE ghost's cadence (400 ms a phase).
    /// Same clause as that blink: fg/bg repainting on the redraw clock, never
    /// SGR 5, for a card awaiting a second gesture. Both colours are ones the
    /// diff already spends, so the one-saturated-colour law is untouched.
    /// `delete_lit` is the phase; `delete_row` is the lit ground, which falls
    /// back to the cursor surface where the profile has no tint (256 and
    /// below) — there the `err` title carries the flash alone. Every flavor
    /// tints in truecolor, the phosphors since they took a white ramp and a
    /// red `err` (2026-09-03): on the first amber the flash was amber.
    pub fn delete_lit(&self, frame: usize) -> bool {
        const PHASE_FRAMES: usize = 4; // 4 × 100 ms redraw-clock frames
        !self.has_colour() || crate::glyphs::lit(frame, PHASE_FRAMES)
    }

    /// The pending-archive card (T-545, "like delete, but different. maybe
    /// flashing semi-transparent?"): from the first `a` to the second, or the
    /// stray key that cancels, the card square-waves between its ordinary
    /// cursor look and the move trail's semi-transparent one — no surface,
    /// the ghost bar, every ink at `rest.dim3` — on the delete's cadence
    /// (400 ms a phase, the faded one first). An archived card leaves the
    /// board, and it fades the way it will go; the red stays a deletion's.
    /// Grey ramp only, repainting on the redraw clock, never SGR 5. Mono has
    /// no luminance to fade, so the card holds the cursor look there, as the
    /// MOVE ghost does, and the footer carries the arming alone.
    pub fn archive_faded(&self, frame: usize) -> bool {
        const PHASE_FRAMES: usize = 4; // 4 × 100 ms redraw-clock frames
        self.has_colour() && crate::glyphs::lit(frame, PHASE_FRAMES)
    }

    pub fn delete_row(&self) -> Style {
        match self.diff_del_bg() {
            Some(bg) => Style::default().bg(bg),
            None => self.selected_row(),
        }
    }

    /// The crowning (T-442, replacing T-411's square wave, which the cursor
    /// card's own title treatment hid): a lit wavefront flows out of the
    /// crown and across the run one letter at a time, turning each letter
    /// from `before` to `after` as it passes — the title's plain look to the
    /// crown's tint. `cell` is this letter's column in the run.
    ///
    /// The front eases across in `CROWN_FLASH_MS`. Its head is a solid
    /// crown-tint cell written in ground ink, the tag chip's pairing; the
    /// cell ahead fades in with the front's fraction, so the motion glides
    /// rather than steps; behind it the glow falls off over `CROWN_GLOW`
    /// cells, its letter bright ink easing to `after`'s. Nothing ahead of the
    /// front changes, and nothing behind the glow changes back.
    ///
    /// Only TrueColor has a tint and a halfway. Below it the head alone walks
    /// the run, `before`'s ink and the ground swapped — painted colours,
    /// never SGR 7, so only where the profile paints that ground. Mono is
    /// `after` from the start and the glyph carries it, the move blink's
    /// rule. Fg/bg repainted on the frame clock, never SGR 5, never `attn`.
    pub fn crown_sweep(&self, run: &CrownSweep, cell: usize) -> Style {
        if !self.has_colour() || run.cells == 0 || run.elapsed >= CROWN_FLASH_MS {
            return run.after;
        }
        let t = run.elapsed as f32 / CROWN_FLASH_MS as f32;
        self.wave(t, run.cells, cell, run.before, run.after, run.surface)
    }

    /// Cells of glow a wavefront over `cells` trails: none below the ring,
    /// where the head walks alone.
    fn wave_glow(&self, cells: usize) -> f32 {
        if self.paints_tags() {
            CROWN_GLOW.min(cells as f32 / 2.0).max(2.0)
        } else {
            0.0
        }
    }

    /// Where the front is at `t` (0..1) over `cells`: from one cell short of
    /// the run to past its end by the glow, so the first frame lights
    /// nothing and the last leaves nothing lit.
    fn wave_front(&self, t: f32, cells: usize) -> f32 {
        -1.0 + (cells as f32 + self.wave_glow(cells) + 1.0) * ease(t)
    }

    /// One cell under a wavefront crossing `cells` as `t` runs 0..1: the
    /// crowning's sweep (T-442) and the bolt's landing (T-544) are both
    /// this, on their own clocks — `before` ahead of it, `after` behind it.
    fn wave(
        &self,
        t: f32,
        cells: usize,
        cell: usize,
        before: Style,
        after: Style,
        surface: Option<Color>,
    ) -> Style {
        let rich = self.paints_tags();
        let glow = self.wave_glow(cells);
        let front = self.wave_front(t, cells);
        let d = front - cell as f32; // how far behind the front this cell is
        let plain = if d < 0.0 { before } else { after };
        if !rich {
            return match (before.fg, surface) {
                (Some(ink), Some(ground)) if (0.0..1.0).contains(&d) => {
                    after.fg(ground).bg(ink).add_modifier(Modifier::BOLD)
                }
                _ => plain,
            };
        }
        let k = if d <= -1.0 {
            0.0
        } else if d < 0.0 {
            d + 1.0
        } else if d < 1.0 {
            1.0
        } else {
            (1.0 - (d - 1.0) / glow).max(0.0).powi(2)
        };
        if k <= 0.0 {
            return plain;
        }
        let tint = self.pip(5); // `crown_text`'s ink
        let lit = match surface {
            Some(ground) => plain.bg(mix(tint, ground, k)),
            None if k >= CROWN_INK_K => plain.bg(tint),
            None => plain,
        };
        let lit = if k >= CROWN_INK_K {
            lit.fg(self.tag_ink())
        } else if d < 0.0 {
            lit // the leading edge: its letter keeps the `before` ink
        } else {
            lit.fg(mix(self.sel.base, after.fg.unwrap_or(tint), k / CROWN_INK_K))
        };
        if k >= 1.0 {
            lit.add_modifier(Modifier::BOLD)
        } else {
            lit
        }
    }

    /// The bolt landing on a title (T-544): one cell of it, or `None` where
    /// no letter stands — one the front has not written yet, or one the
    /// glow has burnt away. The front runs out of where the bolt struck,
    /// the title's first letter, in `LAND_SWEEP_MS`, on the crowning's
    /// wave: a `Lit` title is left in `held` (the crown's tint), a `Dim`
    /// one in `held` too (the quiet ink a park leaves), a `Write` one has
    /// no letter ahead of the front, a `Burn` one none behind the glow,
    /// whose letters cool to the quietest ink as they go. The beat holds
    /// to `CROWN_LIT_MS` and eases back over its last `LAND_FADE_MS`.
    ///
    /// Before the landing every letter is `plain` (a `Write` title is not
    /// there yet); after the beat every letter is `plain` again (a `Burn`
    /// title is gone). Below TrueColor the head walks alone and the fade is
    /// a step; mono holds still. Fg/bg repainted on the frame clock, never
    /// SGR 5, never `attn`.
    pub fn crown_land(&self, run: &Landing, cell: usize) -> Option<Style> {
        let write = run.kind == LandKind::Write;
        let burn = run.kind == LandKind::Burn;
        if run.ms < 0 {
            return (!write).then_some(run.plain);
        }
        let ms = run.ms as u64;
        if burn && ms >= LAND_SWEEP_MS {
            return None;
        }
        if ms >= CROWN_LIT_MS {
            return Some(run.plain);
        }
        if !self.has_colour() || run.cells == 0 {
            return (!burn).then_some(run.held);
        }
        if ms < LAND_SWEEP_MS {
            let t = ms as f32 / LAND_SWEEP_MS as f32;
            let d = self.wave_front(t, run.cells) - cell as f32;
            if write && d <= -1.0 {
                return None;
            }
            if burn && d >= 1.0 + self.wave_glow(run.cells) {
                return None;
            }
            // A burning letter cools to the quietest ink on its way out.
            let after = if burn { self.dim3() } else { run.held };
            return Some(self.wave(t, run.cells, cell, run.plain, after, run.surface));
        }
        let fade_from = CROWN_LIT_MS - LAND_FADE_MS;
        if ms < fade_from {
            return Some(run.held);
        }
        let k = ease((ms - fade_from) as f32 / LAND_FADE_MS as f32);
        Some(match (run.plain.fg, run.held.fg) {
            (Some(plain), Some(held)) if self.paints_tags() => run.plain.fg(mix(plain, held, k)),
            _ if k < 0.5 => run.held,
            _ => run.plain,
        })
    }

    /// The crown's bolt (T-544): the ink one cell of it wears at `heat` —
    /// 2 is the white-hot head of the leader and the return stroke, 1 the
    /// channel in the crown's tint, below 1 that tint cooling into `ground`
    /// (the cell's own surface, or the page's). `None` once it has cooled
    /// away, and always in mono, where no bolt is drawn. Below the ring it
    /// is the value ramp alone, hottest first. Never `attn`: the crown is
    /// status, and the one saturated colour stays needs-you's.
    pub fn bolt_ink(&self, heat: f32, ground: Option<Color>) -> Option<Color> {
        if !self.has_colour() || heat <= BOLT_GONE {
            return None;
        }
        if self.paints_tags() {
            let tint = self.pip(5);
            return Some(if heat >= 1.0 {
                mix(self.sel.base, tint, (heat - 1.0).min(1.0))
            } else {
                mix(tint, ground.unwrap_or_else(|| self.tag_ink()), ease(heat))
            });
        }
        Some(if heat >= 1.5 {
            self.sel.base
        } else if heat >= 1.0 {
            self.rest.base
        } else if heat >= 0.66 {
            self.rest.dim1
        } else if heat >= 0.33 {
            self.rest.dim2
        } else {
            self.rest.dim3
        })
    }

    /// The glow behind the bolt (T-544): the ground of a lettered cell its
    /// channel passes behind, the crown's tint a quarter-strength or so
    /// into `ground` at its hottest and gone as it cools — a halo, not a
    /// fill, so the letter still reads. A blank cell takes a dot and no
    /// glow (T-556). Only where the ring has a halfway; below it the bolt
    /// is its dots alone.
    pub fn bolt_glow(&self, heat: f32, ground: Option<Color>) -> Option<Color> {
        if !self.paints_tags() {
            return None;
        }
        let k = if heat >= 1.0 { 0.12 + 0.2 * (heat - 1.0).min(1.0) } else { 0.12 * heat * heat };
        (k >= 0.02).then(|| mix(self.pip(5), ground.unwrap_or_else(|| self.tag_ink()), k))
    }

    /// The inverted needs-you title row (06 §2.4b): `attn` ground, `attn_ink`
    /// text. In mono this is one of the three sanctioned SGR-7 uses.
    pub fn attn_row(&self) -> Style {
        if self.has_colour() {
            Style::default().bg(self.attn).fg(self.attn_ink)
        } else {
            Style::default().add_modifier(Modifier::REVERSED)
        }
    }

    /// The ground under the pointer (T-716): halfway from the page to the
    /// cursor card's surface, so a hovered row reads as reachable and never
    /// as selected. True colour only — an indexed profile has no halfway
    /// it was authored with, and the hover there is the ink's lift alone.
    pub fn hover_bg(&self) -> Option<Color> {
        match (self.profile, self.bg, self.selected_bg) {
            (Profile::TrueColor, Some(bg), Some(sel)) => Some(mix(sel, bg, 0.5)),
            _ => None,
        }
    }

    /// A ticket key's tip (T-1576), the inks `ui::tip` draws it in. Grey
    /// only: the frame and its notch say "laid on top", so no hue is spent.
    /// The ground is the raised surface; where the profile paints none, the
    /// page's own ground, painted, so the words under the box are gone
    /// either way. No SGR 7 on the box: the frame carries it on mono.
    pub fn tip_ground(&self) -> Option<Color> {
        self.selected_bg.or(self.bg)
    }

    /// The tip's frame: a step brighter than a dialog's (`dim3`), as it
    /// sits on live words rather than on a receded board.
    pub fn tip_frame(&self) -> Style {
        Style::default().fg(self.rest.dim1)
    }

    /// The tip's title, bold where there is no raised ground to set it off.
    pub fn tip_title(&self) -> Style {
        let s = Style::default().fg(self.rest.base);
        if self.selected_bg.is_none() {
            s.add_modifier(Modifier::BOLD)
        } else {
            s
        }
    }

    /// The tip's column row.
    pub fn tip_meta(&self) -> Style {
        Style::default().fg(self.rest.dim1)
    }

    /// The tip's key words in its bottom edge, in a dialog edge's register.
    pub fn tip_keys(&self) -> Style {
        Style::default().fg(self.rest.dim1).add_modifier(Modifier::BOLD)
    }

    /// The tip's shadow (T-1576): the page's ground taken darker, on the
    /// profiles with a ground of their own to darken. A 16-colour or mono
    /// terminal has none, and the frame says "on top" alone there.
    pub fn tip_shadow(&self) -> Option<Color> {
        let light = self.ground() == Ground::Light;
        match (self.profile, self.bg) {
            (Profile::TrueColor, Some(Color::Rgb(r, g, b))) => {
                let k = if light { 0.9 } else { 0.5 };
                let ch = |c: u8| (c as f32 * k).round() as u8;
                Some(Color::Rgb(ch(r), ch(g), ch(b)))
            }
            (Profile::Ansi256, Some(Color::Indexed(n))) => shadow_256(n),
            _ => None,
        }
    }

    /// The conversation's jump pill (T-1174), Claude Code's: base ink on
    /// the person's raised ground, and under the pointer that ground a step
    /// lighter, as Claude Code's `userMessageBackgroundHover` is (55 → 70
    /// dark, 240 → 252 light). An indexed profile has no lighter step it was
    /// authored with: the pointer adds weight there. With no ground at all
    /// (mono, light-256) the pill is bold, and the pointer inverts it where
    /// SGR 7 is legal, else underlines it.
    pub fn pill(&self, hovered: bool) -> Style {
        let ink = Style::default().fg(self.rest.base);
        match (self.selected_bg, self.profile) {
            (Some(Color::Rgb(r, g, b)), Profile::TrueColor) if hovered => {
                let up = |c: u8| c.saturating_add(PILL_HOVER_STEP);
                ink.bg(Color::Rgb(up(r), up(g), up(b)))
            }
            (Some(bg), _) if hovered => ink.bg(bg).add_modifier(Modifier::BOLD),
            (Some(bg), _) => ink.bg(bg),
            (None, _) if hovered && self.reverse_allowed() => {
                ink.add_modifier(Modifier::BOLD | Modifier::REVERSED)
            }
            (None, _) if hovered => ink.add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            (None, _) => ink.add_modifier(Modifier::BOLD),
        }
    }

    /// `fg` one step up its ramp (T-716's hover): `dim3` to `dim2` and so
    /// on to `base`. `None` for a colour on no ramp's dim steps — a full
    /// ink, a state hue, the needs-you colour — which the hover leaves be.
    pub fn lift(&self, fg: Color) -> Option<Color> {
        [&self.rest, &self.sel].into_iter().find_map(|r| {
            if fg == r.dim1 && r.dim1 != r.base {
                Some(r.base)
            } else if fg == r.dim2 && r.dim2 != r.dim1 {
                Some(r.dim1)
            } else if fg == r.dim3 && r.dim3 != r.dim2 {
                Some(r.dim2)
            } else {
                None
            }
        })
    }

    /// A text selection being dragged (T-716): the text inverted — the full
    /// ink as its ground, the page as its letters — so it reads on every
    /// surface the board paints, the cursor's own included, which a
    /// selection on that surface did not. Painted, not SGR 7, wherever the
    /// profile has colour; the reverse attribute where it is the only tool.
    pub fn selection(&self) -> Style {
        if self.reverse_allowed() {
            return Style::default().add_modifier(Modifier::REVERSED);
        }
        let dark = self.ground() == Ground::Dark;
        // A ramp whose full ink is the terminal's own default (16 colours)
        // has no colour to make a ground of: the two greys stand in.
        let ink = match self.rest.base {
            Color::Reset if dark => Color::Indexed(7),
            Color::Reset => Color::Indexed(0),
            c => c,
        };
        let letters = match self.bg {
            Some(bg) if self.rest.base != Color::Reset => bg,
            _ if dark => Color::Indexed(0),
            _ => Color::Indexed(15),
        };
        Style::default().bg(ink).fg(letters).underline_color(letters)
    }

    /// The ticket's closed-input and trust keys share the footer key's ink
    /// and surface. A painted chip must never inherit the terminal's ink.
    pub(crate) fn ticket_keycap(&self) -> Style {
        if self.sel.base != Color::Reset {
            // Light-256 has no selected surface. Use its page, or xterm white
            // on Chalk where the page itself belongs to the terminal.
            let bg = self.selected_bg.or(self.bg).unwrap_or(Color::Indexed(231));
            return Style::default().fg(self.sel.base).bg(bg);
        }
        match self.selected_bg {
            // Sixteen-colour ramps can leave the body ink to the terminal
            // even when they paint a surface. Supply both neutral colours.
            Some(bg) if self.ground() == Ground::Light => Style::default().fg(I0).bg(bg),
            Some(_) => Style::default().fg(Color::Indexed(15)).bg(I0),
            // With neither ink nor surface, the terminal owns the pair, as
            // in the footer. Keep its bold weight even for a held key since
            // terminals can choose a separate bold foreground. Reverse on
            // mono and eight colours preserves the contrast of the pair.
            None => {
                self.selected_row().fg(Color::Reset).bg(Color::Reset).add_modifier(Modifier::BOLD)
            }
        }
    }

    /// The ticket frame uses the raised surface. Its selected rail row and
    /// title chip share the preview ground, keeping their original inks.
    pub(crate) fn ticket_selection(&self) -> Style {
        if self.selected_bg.is_some() {
            Style::default().bg(self.bg.unwrap_or(Color::Reset))
        } else {
            self.selected_row()
        }
    }

    /// The cursor card's surface + title treatment pieces (06 §7): callers
    /// combine `selected_row` (surface) with `sel` ramp text and BOLD.
    pub fn selected_row(&self) -> Style {
        match self.selected_bg {
            Some(bg) => Style::default().bg(bg),
            None if self.reverse_allowed() => Style::default().add_modifier(Modifier::REVERSED),
            // Light-256 (and a phosphor at 16): no painted surface; bar
            // weight + bold carry it.
            None => Style::default(),
        }
    }

    /// The accent bar cell: painted space in colour profiles, ASCII ladder in
    /// mono/8-colour (06 §2.4a / §2.8: `.` ghost, `:` dormant, `|` live,
    /// `#` cursor).
    pub fn bar(&self, weight: BarWeight) -> (char, Style) {
        use crate::glyphs::Register;
        let ladder = self.profile == Profile::Mono || self.profile == Profile::Ansi8;
        if ladder {
            let ch = match weight {
                BarWeight::Ghost => '.',
                BarWeight::Dormant => ':',
                BarWeight::Live(_) => '|',
                BarWeight::Cursor => '#',
            };
            let style = match weight {
                BarWeight::Live(Register::Attn) => self.attn_text(),
                BarWeight::Live(Register::Err) => self.err_text(),
                BarWeight::Live(Register::Calm) => self.calm_text(),
                _ => Style::default(),
            };
            return (ch, style);
        }
        let colour = match weight {
            BarWeight::Ghost => self.bar_ghost,
            BarWeight::Dormant => self.bar_dormant,
            BarWeight::Cursor => self.bar_cursor,
            BarWeight::Live(Register::Attn) => self.attn,
            BarWeight::Live(Register::Err) => self.err,
            BarWeight::Live(Register::Calm) => self.calm,
            BarWeight::Live(Register::Grey) => self.rest.dim1,
            // A parked mark never asks for a live bar (`card.rs` routes the
            // register to `Dormant` before it gets here); the arm exists so
            // the enum stays exhaustive and says what it would mean.
            BarWeight::Live(Register::Dormant) => self.bar_dormant,
        };
        (' ', Style::default().bg(colour))
    }

    /// The underline one cell of the row wears for `count` (T-696): the
    /// done share of `cells` as the run, the rest as the track, by
    /// [`Theme::summary_under`]. `None` where the tier draws none.
    pub fn summary_under_at(
        &self,
        cursorish: bool,
        cells: usize,
        cell: usize,
        count: mesimon_core::summary::Count,
    ) -> Option<Style> {
        let done_cells =
            (count.done * cells + count.total / 2).checked_div(count.total).unwrap_or(0);
        self.summary_under(cursorish, cell < done_cells)
    }

    /// One cell of a resting card's new reply (T-720), `elapsed` after the
    /// reply was seen arrive, in a row `cells` wide: `None` ahead of the
    /// front (the cell is not written yet), the row's quiet ink once the
    /// front is a fade's length past. Between the two the cell eases from
    /// the ground's colour; where the ground or the ink is not a colour it
    /// steps from the faintest ink to the quiet one, so every tier reveals.
    pub fn reply_reveal(&self, elapsed: u64, cells: usize, cell: usize) -> Option<Style> {
        self.reveal(elapsed, cells, cell, self.rest.dim2)
    }

    /// The same reveal for words between the crown and an agent (T-783),
    /// settling on `crown_quiet`: the crown's tint says whose words they
    /// are, held under a title's weight.
    pub fn crown_reveal(&self, elapsed: u64, cells: usize, cell: usize) -> Option<Style> {
        self.reveal(elapsed, cells, cell, self.crown_quiet())
    }

    /// The crown's tint (`crown_text`) at `CROWN_QUIET` over the ground
    /// (T-783): a line under a card's title in the crown's colour, quieter
    /// than the title it sits under. Where the ground or the tint is not a
    /// colour it is the tint itself.
    pub fn crown_quiet(&self) -> Color {
        match self.bg {
            Some(g @ Color::Rgb(..)) => mix(self.pip(5), g, CROWN_QUIET),
            _ => self.pip(5),
        }
    }

    /// Whether the *Add a crown* card has a shimmer to run: a tint and a
    /// ground to mix it over.
    pub fn crown_shimmers(&self) -> bool {
        self.tints().is_some() && matches!(self.bg, Some(Color::Rgb(..)))
    }

    /// One cell of the *Add a crown* card (T-2079) at `now_ms`: the crown's
    /// quiet tint, lifted past the whole tint under a soft crest that crosses
    /// the card left to right and rests, a faint wash of the tint under it.
    /// `on` is the cursor's surface. Ice's needs-you colour is the crown's
    /// own hue, so its crest stops at the tint: lifted, it would come within
    /// `the_crown_shimmer_stays_clear_of_needs_you`'s distance.
    pub fn crown_shimmer(&self, now_ms: u64, cells: usize, cell: usize, on: bool) -> Style {
        let tint = self.pip(5);
        if !self.crown_shimmers() {
            return Style::default().fg(tint);
        }
        let ground = self.selected_bg.filter(|_| on).or(self.bg).unwrap_or_default();
        let quiet = mix(tint, ground, CROWN_QUIET);
        let at = now_ms % (CROWN_SHIMMER_MS + CROWN_SHIMMER_REST_MS);
        let k = if at < CROWN_SHIMMER_MS && cells > 0 {
            let span = cells as f32 + 2.0 * CROWN_SHIMMER_BAND;
            let front = -CROWN_SHIMMER_BAND + span * at as f32 / CROWN_SHIMMER_MS as f32;
            crest(front, cell, CROWN_SHIMMER_BAND, 1.0)
        } else {
            0.0
        };
        if k <= 0.0 {
            return Style::default().fg(quiet);
        }
        let lift = if self.flavor == Flavor::Ice { 0.0 } else { CROWN_SHIMMER_LIFT };
        Style::default().fg(mix(mix(self.rest.base, tint, lift), quiet, k)).bg(mix(
            tint,
            ground,
            CROWN_SHIMMER_WASH * k,
        ))
    }

    /// A cell's colour with the board receded behind a card's dialog
    /// (T-817): most of the way to the ground, so the cards the dialog is
    /// not about step back and the one it is about stands. An ink the
    /// terminal owns is the ramp's base first; where there is no ground to
    /// mix toward it is the ramp's quietest step. Mono has no step to
    /// take and keeps what it has.
    pub fn recede(&self, c: Color) -> Color {
        self.toward_ground(c, RECEDE)
    }

    /// A painted ground (a tag bar, a band) receded the same way; a ground
    /// with no colour to mix keeps its own, since a band turned grey would
    /// read as a different band.
    pub fn recede_ground(&self, c: Color) -> Color {
        self.recede_ground_by(c, RECEDE)
    }

    /// A painted ground with `keep` of it left over the page's ground, the
    /// same rule (T-817): no colour to mix keeps its own.
    pub fn recede_ground_by(&self, c: Color, keep: f32) -> Color {
        match (c, self.bg) {
            (Color::Rgb(..), Some(g @ Color::Rgb(..))) if self.has_colour() => mix(c, g, keep),
            _ => c,
        }
    }

    /// One cell of a running pipeline's words (T-794) at `now_ms`: `ink`,
    /// lifted toward `lift` under a crest that crosses the `cells` slowly,
    /// grey on grey, so the line says it is moving without a colour of its
    /// own. Still where the profile has no colour to mix.
    pub fn pr_shimmer(
        &self,
        now_ms: u64,
        cells: usize,
        cell: usize,
        ink: Color,
        lift: Color,
    ) -> Style {
        let still = Style::default().fg(ink);
        if !self.has_colour() || ink == lift {
            return still;
        }
        match shimmer_crest(now_ms, cells, cell) {
            k if k > 0.0 => Style::default().fg(mix(lift, ink, k)),
            _ => still,
        }
    }

    /// The picked link's inks (T-1192), where the profile mixes colour:
    /// its ground (the quiet full ink), the crest's (the brightest), and
    /// its letters (the page's ground). `None` holds the pick still as the
    /// drag selection's inversion.
    fn pick_inks(&self) -> Option<(Color, Color, Color)> {
        if !self.has_colour() {
            return None;
        }
        match (self.rest.dim1, self.sel.base, self.bg) {
            (g @ Color::Rgb(..), c @ Color::Rgb(..), Some(l @ Color::Rgb(..))) => Some((g, c, l)),
            _ => None,
        }
    }

    /// The selected open question's letters at rest (phase 1): the
    /// needs-you ink on the transcript's own ground, bold where the profile
    /// has no colour. What motion off and a profile that cannot mix show.
    pub fn question_rest(&self) -> Style {
        self.attn_text()
    }

    /// One letter of the selected open question (phase 1), the `cell`th of
    /// `cells` in reading order across its wrapped rows, at `now_ms`: the
    /// needs-you ink, a broad crest brightening it toward the palette's
    /// brightest ink as it crosses the words in `QUESTION_SWEEP_MS`, then a
    /// short rest, again. Foreground only: the ground is the transcript's,
    /// never a selection's (the person: a link's surface reads as its
    /// keys). Books its own next frame. Below truecolour, `question_rest`.
    pub fn question_ink(&self, now_ms: u64, cells: usize, cell: usize) -> Style {
        let (Profile::TrueColor, ink @ Color::Rgb(..), peak @ Color::Rgb(..)) =
            (self.profile, self.attn, self.sel.base)
        else {
            return self.question_rest();
        };
        let cycle = QUESTION_SWEEP_MS + QUESTION_REST_MS;
        let at = now_ms % cycle;
        crate::frame_clock::after_ms(if at >= QUESTION_SWEEP_MS { cycle - at } else { 50 });
        if at >= QUESTION_SWEEP_MS || cells == 0 {
            return Style::default().fg(ink);
        }
        let span = cells as f32 + 2.0 * QUESTION_BAND;
        let front = -QUESTION_BAND + span * at as f32 / QUESTION_SWEEP_MS as f32;
        let k = crest(front, cell, QUESTION_BAND, 1.0);
        Style::default().fg(mix(peak, ink, k))
    }

    /// One cell of a picked link (T-1192), the `cell`th of `cells`, at
    /// `now_ms`: the words inverted, a crest lifting the ground as it
    /// crosses. Grey on grey, so the one saturated colour stays needs-you's;
    /// fg/bg repainted on the frame clock, never SGR 5. Where the profile
    /// cannot mix, the drag selection's inversion, still.
    pub fn link_pick(&self, now_ms: u64, cells: usize, cell: usize) -> Style {
        let Some((ground, crest, letters)) = self.pick_inks() else { return self.selection() };
        // The rest between crossings lights no cell (`pick_crest`): its next
        // change is the next crossing's first frame.
        let cycle = PICK_SHIMMER_MS + PICK_SHIMMER_REST_MS;
        let at = now_ms % cycle;
        crate::frame_clock::after_ms(if at >= PICK_SHIMMER_MS { cycle - at } else { 100 });
        let k = pick_crest(now_ms, cells, cell);
        Style::default().bg(mix(crest, ground, k)).fg(letters)
    }

    /// One cell of a pick acted on `ms` ago (T-1192): its ground rises to
    /// the crest's ink, holds, then both ground and letters ease back to
    /// the cell's own `fg` and `bg`. Without colour to mix, the inversion
    /// holds through the rise and the cell is its own after.
    pub fn link_ack(&self, ms: u64, fg: Color, bg: Color) -> Style {
        let Some((ground, crest, letters)) = self.pick_inks() else {
            return if ms < LINK_ACK_HOLD_MS {
                self.selection()
            } else {
                Style::default().fg(fg).bg(bg)
            };
        };
        if ms < LINK_ACK_UP_MS {
            let k = ease(ms as f32 / LINK_ACK_UP_MS as f32);
            return Style::default().bg(mix(crest, ground, k)).fg(letters);
        }
        if ms < LINK_ACK_HOLD_MS {
            return Style::default().bg(crest).fg(letters);
        }
        let k = ack_fade(ms);
        let own = if bg == Color::Reset { self.bg.unwrap_or(bg) } else { bg };
        Style::default().bg(mix(own, crest, k)).fg(mix(fg, letters, k))
    }

    /// How much of the recess a pick holds the rest of the frame in
    /// (T-1192): all of it while live (`None`) and through an act's rise and
    /// hold, easing to none as the act's flash fades.
    pub fn pick_recess(ack_ms: Option<u64>) -> f32 {
        match ack_ms {
            Some(ms) if ms >= LINK_ACK_HOLD_MS => 1.0 - ack_fade(ms),
            _ => 1.0,
        }
    }

    /// An ink `k` of the way into the board's recess (`recede`): where the
    /// colours do not mix, receded from the half up.
    pub fn recede_by(&self, c: Color, k: f32) -> Color {
        mix(self.recede(c), c, k)
    }

    /// A painted ground `k` of the way into the recess (`recede_ground`).
    pub fn recede_ground_k(&self, c: Color, k: f32) -> Color {
        mix(self.recede_ground(c), c, k)
    }

    /// A lowered hand's words (T-888): the needs-you colour faded half way
    /// to the ground, so it reads as the hand that WAS up and is no longer
    /// the one saturated colour. Without a known ground to fade into it is
    /// the grey ramp's middle step, never attn itself.
    pub fn attn_faded(&self) -> Style {
        match (self.attn, self.bg) {
            (Color::Rgb(..), Some(Color::Rgb(..))) => {
                Style::default().fg(self.toward_ground(self.attn, LOWERED_KEEP))
            }
            _ => self.dim2(),
        }
    }

    /// A colour some of the way to the ground (T-817): `keep` of it stays.
    /// An ink the terminal owns is the ramp's base first; where there is
    /// no ground to mix toward, it holds above the half and is the ramp's
    /// quietest step below it. Mono keeps what it has.
    pub fn toward_ground(&self, c: Color, keep: f32) -> Color {
        if !self.has_colour() || keep >= 1.0 {
            return c;
        }
        let c = if c == Color::Reset { self.rest.base } else { c };
        match (c, self.bg) {
            (Color::Rgb(..), Some(g @ Color::Rgb(..))) => mix(c, g, keep),
            _ if keep >= 0.5 => c,
            _ => self.rest.dim3,
        }
    }

    fn reveal(&self, elapsed: u64, cells: usize, cell: usize, ink: Color) -> Option<Style> {
        let settled = Style::default().fg(ink);
        if cells == 0 || elapsed >= REPLY_REVEAL_MS {
            return Some(settled);
        }
        let t = elapsed as f32 / REPLY_REVEAL_MS as f32;
        let front = -1.0 + (cells as f32 + REPLY_REVEAL_FADE + 1.0) * ease(t);
        let d = front - cell as f32;
        if d < 0.0 {
            return None;
        }
        let k = (d / REPLY_REVEAL_FADE).clamp(0.0, 1.0);
        let k = k * k * (3.0 - 2.0 * k);
        Some(match (self.bg, ink) {
            (Some(g @ Color::Rgb(..)), ink @ Color::Rgb(..)) => Style::default().fg(mix(ink, g, k)),
            _ if k < 0.5 => self.dim3(),
            _ => settled,
        })
    }

    /// How long a change to the boxes plays on the row (T-696): the
    /// crowning's wave (T-442) crosses the row once, revealing the new run
    /// behind its head; when the change ticked the last box it crosses a
    /// second time over the finished run, the glint that says done. The
    /// first read (`before` none) crosses once whatever it reveals.
    pub fn summary_pulse_ms(
        before: Option<mesimon_core::summary::Count>,
        after: mesimon_core::summary::Count,
    ) -> u64 {
        let finished = after.total > 0 && after.done == after.total;
        if before.is_none() {
            SUMMARY_REVEAL_MS
        } else if finished && before.is_some_and(|b| b.done != b.total) {
            2 * SUMMARY_SWEEP_MS
        } else {
            SUMMARY_SWEEP_MS
        }
    }

    /// One cell of the row's underline while a change plays (author: "show
    /// the line animated when it changes … flashing it from start to end
    /// while adding the ticked underline, or when all done, show a nice
    /// animation that indicates it"). `elapsed` is since the change; ahead
    /// of the head the cell wears `before`'s underline — none at all on
    /// the board's first read of the summary — behind it `after`'s,
    /// and the head itself is the ramp's brightest ink with a glow cooling
    /// back to `after`'s over the cells behind it — the crowning's wave on
    /// the underline channel. Past the pulse, and on every tier that cannot
    /// colour an underline, it is the plain `after`.
    pub fn summary_wave(
        &self,
        elapsed: u64,
        cells: usize,
        cell: usize,
        cursorish: bool,
        before: Option<mesimon_core::summary::Count>,
        after: mesimon_core::summary::Count,
    ) -> Option<Style> {
        let at_rest = self.summary_under_at(cursorish, cells, cell, after);
        let colour =
            self.underline_colors && matches!(self.profile, Profile::TrueColor | Profile::Ansi256);
        if !colour || cells == 0 || elapsed >= Self::summary_pulse_ms(before, after) {
            return at_rest;
        }
        // The first read: a slow, soft fade-in. No head; a long front, and
        // every cell behind it eases from the ground's colour — an
        // underline nobody sees — to its resting ink. Where the ground is
        // not a colour there is nothing to ease from, so the front draws
        // the resting underline as it passes.
        if before.is_none() {
            let settled = at_rest?;
            let t = elapsed as f32 / SUMMARY_REVEAL_MS as f32;
            let front = -1.0 + (cells as f32 + SUMMARY_REVEAL_FADE + 1.0) * ease(t);
            let d = front - cell as f32;
            if d < 0.0 {
                return None;
            }
            let k = (d / SUMMARY_REVEAL_FADE).clamp(0.0, 1.0);
            let k = k * k * (3.0 - 2.0 * k);
            let ground = if cursorish { self.selected_bg.or(self.bg) } else { self.bg };
            let (Some(ground), Some(ink)) = (ground, settled.underline_color) else {
                return Some(settled);
            };
            return Some(settled.underline_color(mix(ink, ground, k)));
        }
        let pass = elapsed / SUMMARY_SWEEP_MS;
        let t = (elapsed % SUMMARY_SWEEP_MS) as f32 / SUMMARY_SWEEP_MS as f32;
        let glow = self.wave_glow(cells);
        let front = self.wave_front(t, cells);
        let d = front - cell as f32;
        // The second pass runs over the finished run: ahead of it the new
        // state already stands.
        let ahead = if pass == 0 {
            before.and_then(|b| self.summary_under_at(cursorish, cells, cell, b))
        } else {
            at_rest
        };
        if d < 0.0 {
            return ahead;
        }
        let settled = at_rest?;
        let ramp = if cursorish { &self.sel } else { &self.rest };
        let k = if d < 1.0 { 1.0 } else { (1.0 - (d - 1.0) / glow).max(0.0).powi(2) };
        if k <= 0.0 {
            return Some(settled);
        }
        let cool = settled.underline_color.unwrap_or(ramp.dim3);
        Some(settled.underline_color(mix(ramp.base, cool, k)))
    }

    /// The card row's progress underline (T-696): the ticket's summary
    /// boxes as a run from the cell after the bar's pad to the age, the
    /// done share in the calm register — the done mark's own ink, never
    /// the accent — and the rest, the track, in `dim3` on the row's ramp.
    /// The underline channel is free on the row (tags spend it on the
    /// bar's cells, below TrueColor only). Where the terminal cannot
    /// colour an underline the track would be as loud as the run, so the
    /// 16-colour tier draws the run alone, plain; the ladder tiers draw
    /// nothing and the open card's rows carry the count there.
    pub fn summary_under(&self, cursorish: bool, done: bool) -> Option<Style> {
        if !self.underline_colors && matches!(self.profile, Profile::TrueColor | Profile::Ansi256) {
            return done.then(|| Style::default().add_modifier(Modifier::UNDERLINED));
        }
        let ramp = if cursorish { &self.sel } else { &self.rest };
        match self.profile {
            Profile::TrueColor | Profile::Ansi256 => {
                Some(Style::default().add_modifier(Modifier::UNDERLINED).underline_color(if done {
                    self.calm
                } else {
                    ramp.dim3
                }))
            }
            Profile::Ansi16 => done.then(|| Style::default().add_modifier(Modifier::UNDERLINED)),
            Profile::Ansi8 | Profile::Mono => None,
        }
    }
}

const MONO_RAMP: Ramp =
    Ramp { base: Color::Reset, dim1: Color::Reset, dim2: Color::Reset, dim3: Color::Reset };

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glyphs::Register;

    /// A theme that leaves its page to the terminal goes by the terminal's
    /// ground and never paints a page against it: words with no ink of
    /// their own would be the page's colour (T-2181: `TICKET (T-1)`).
    #[test]
    fn a_theme_with_no_page_never_paints_one_against_the_terminal() {
        let mut met = 0;
        for profile in [Profile::Ansi256, Profile::Ansi16, Profile::Ansi8] {
            for flavor in Flavor::ALL {
                let bare = Theme::new(flavor, profile);
                if bare.bg.is_some() {
                    continue;
                }
                for (c, ground) in [(0, Ground::Dark), (255, Ground::Light)] {
                    met += 1;
                    let what = format!("{flavor:?} {profile:?} on {c}");
                    let worn = bare.on_terminal(Some(Color::Rgb(c, c, c)), Ground::Light);
                    assert_eq!(worn.ground(), ground, "{what}");
                    let page = worn.bg.map(|bg| Ground::of_terminal(Some(bg), ground));
                    assert_eq!(page.unwrap_or(ground), ground, "{what}");
                }
                // A board with no answer keeps the theme as it was.
                let unasked = bare.on_terminal(None, Ground::Dark);
                assert_eq!((unasked.bg, unasked.base()), (bare.bg, bare.base()), "{flavor:?}");
            }
        }
        assert!(met > 20, "{met}");
    }

    /// The jump pill's hover (T-1174) shows on every profile: a lighter
    /// ground in true colour, on every flavour, light and dark; weight
    /// where the ground is indexed; inversion in mono, an underline on a
    /// light 256-colour page, which has no ground to raise.
    #[test]
    fn the_jump_pill_lights_under_the_pointer_on_every_profile() {
        for flavor in Flavor::ALL {
            for profile in [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Mono] {
                let theme = Theme::new(flavor, profile);
                let (rest, lit) = (theme.pill(false), theme.pill(true));
                assert_ne!(rest, lit, "{flavor:?} {profile:?}");
                assert_eq!(lit.fg, rest.fg, "the words keep their ink: {flavor:?} {profile:?}");
                if let (Some(Color::Rgb(r, ..)), Some(Color::Rgb(l, ..))) = (rest.bg, lit.bg) {
                    assert!(l > r || r == 255, "lighter: {flavor:?} {profile:?}");
                }
            }
        }
    }

    #[test]
    fn plain_summary_progress_keeps_its_fraction_through_pulses_and_theme_changes() {
        use mesimon_core::summary::Count;
        for flavor in Flavor::ALL {
            for profile in [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16] {
                let theme = Theme::new(flavor, profile).with_underline_colors(false);
                for next in Flavor::ALL {
                    assert!(!theme.variant(next).underline_colors);
                }
                for focused in [false, true] {
                    for width in [0, 1, 9, 40] {
                        for done in 0..=5 {
                            let after = Count { done, total: 5 };
                            for elapsed in [0, 300, 700, 3_000] {
                                let underlined = (0..width)
                                    .filter(|cell| {
                                        let style = theme.summary_wave(
                                            elapsed,
                                            width,
                                            *cell,
                                            focused,
                                            Some(Count { done: 0, total: 5 }),
                                            after,
                                        );
                                        if let Some(style) = style {
                                            assert_eq!(style.underline_color, None);
                                            assert_eq!(style.fg, None);
                                            assert_eq!(style.bg, None);
                                            assert!(style
                                                .add_modifier
                                                .contains(Modifier::UNDERLINED));
                                        }
                                        style.is_some()
                                    })
                                    .count();
                                assert_eq!(underlined, (done * width + 2) / 5);
                            }
                        }
                    }
                }
            }
        }
    }

    /// sRGB → CIE L*a*b*, for the colour-law tests (06 §12). Test-only.
    fn lab(rgb: u32) -> (f64, f64, f64) {
        let srgb = |v: u32| {
            let c = (v & 0xFF) as f64 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let (r, g, b) = (srgb(rgb >> 16), srgb(rgb >> 8), srgb(rgb));
        let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047;
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883;
        let f = |t: f64| {
            if t > 0.008856 {
                t.cbrt()
            } else {
                7.787 * t + 16.0 / 116.0
            }
        };
        let (fx, fy, fz) = (f(x), f(y), f(z));
        (116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz))
    }

    /// Lightness and chroma — what most of the laws are stated in.
    fn lch(rgb: u32) -> (f64, f64) {
        let (l, a, b) = lab(rgb);
        (l, (a * a + b * b).sqrt())
    }

    /// Hue angle in degrees, 0..360.
    fn hue(rgb: u32) -> f64 {
        let (_, a, b) = lab(rgb);
        b.atan2(a).to_degrees().rem_euclid(360.0)
    }

    /// The shorter way round the wheel between two hues.
    fn hue_gap(a: u32, b: u32) -> f64 {
        let d = (hue(a) - hue(b)).abs() % 360.0;
        d.min(360.0 - d)
    }

    /// CIE76 distance. Coarse next to CIEDE2000, but the tag ramp is one
    /// lightness and one chroma, so the only thing separating two tints is
    /// the hue angle — exactly where CIE76 is at its most honest.
    fn delta_e(a: u32, b: u32) -> f64 {
        let (l1, a1, b1) = lab(a);
        let (l2, a2, b2) = lab(b);
        ((l1 - l2).powi(2) + (a1 - a2).powi(2) + (b1 - b2).powi(2)).sqrt()
    }

    fn contrast(a: u32, b: u32) -> f64 {
        let lum = |rgb: u32| {
            let srgb = |v: u32| {
                let c = (v & 0xFF) as f64 / 255.0;
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * srgb(rgb >> 16) + 0.7152 * srgb(rgb >> 8) + 0.0722 * srgb(rgb)
        };
        let (la, lb) = (lum(a), lum(b));
        let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
        (hi + 0.05) / (lo + 0.05)
    }

    fn tc(f: Flavor) -> &'static TrueColor {
        &f.palette().truecolor
    }

    /// A `Color::Rgb` back to the hex the laws are stated in.
    #[test]
    fn cost_ring_stays_clear_of_attention_and_reads_on_both_surfaces() {
        use crate::ui::cost::plot::Paint;
        for f in Flavor::ALL {
            let t = Theme::new(f, Profile::TrueColor);
            let p = Paint::new(&t);
            if f == Flavor::Graphite {
                assert_eq!(
                    p.stops.iter().copied().map(rgb).collect::<Vec<_>>(),
                    [
                        0x193E5B, 0x27608D, 0x7576C7, 0x8F8FF2, 0xD388DC, 0xEE8EB8, 0xF8AEAE,
                        0xFCDADA
                    ]
                );
            }
            let ground = rgb(t.bg.unwrap());
            let mut prev = lab(ground).0;
            for &stop in &p.stops {
                // 1.5:1 on the ground keeps the foot visible. The cursor
                // wash lifts the paper slightly (Graphite reads 1.498:1),
                // so its floor is 1.45:1 to keep the approved blue intact.
                let v = rgb(stop);
                assert!(
                    contrast(v, ground) >= 1.5 && contrast(v, rgb(p.wash)) >= 1.45,
                    "{f:?} {stop:?}"
                );
                let l = lab(v).0;
                assert!(if f.ground() == Ground::Dark { l > prev } else { l < prev }, "{f:?}");
                prev = l;
            }
            let safe = |color| assert!(delta_e(rgb(color), rgb(t.attn)) >= 25., "{f:?} {color:?}");
            safe(p.wash);
            // Every attainable half-cell and cap, including one-eighth bars.
            for height in 4..=19 {
                for bar in 1..=height * 8 {
                    for z in 1..=bar {
                        safe(p.sample(
                            0.74 * (z as f64 / (height * 8) as f64).powf(0.76)
                                + 0.26 * z as f64 / bar as f64,
                        ));
                    }
                }
            }
            safe(p.sample(1.));
        }
    }

    fn rgb(c: Color) -> u32 {
        let Color::Rgb(r, g, b) = c else { panic!("{c:?} is not truecolor") };
        ((r as u32) << 16) | ((g as u32) << 8) | b as u32
    }

    /// The chroma budget shared by every kind that has three registers:
    /// C*(attn) ≥ C*(err)+12 and ≥ C*(calm)+20.
    fn assert_register_budget(f: Flavor) {
        let t = tc(f);
        let (_, ca) = lch(t.attn);
        let (_, ce) = lch(t.err);
        let (_, cc) = lch(t.calm);
        assert!(ca >= ce + 12.0, "{f:?}: C*(attn) {ca:.1} < C*(err) {ce:.1} + 12");
        assert!(ca >= cc + 20.0, "{f:?}: C*(attn) {ca:.1} < C*(calm) {cc:.1} + 20");
    }

    /// The *Add a crown* card's shimmer (T-2079) is never the needs-you
    /// colour nor as saturated as it, at any step of its crest in any theme,
    /// at rest and under the cursor.
    #[test]
    fn the_crown_shimmer_stays_clear_of_needs_you() {
        let hex = |c: Color| match c {
            Color::Rgb(r, g, b) => u32::from_be_bytes([0, r, g, b]),
            other => panic!("a colour, not {other:?}"),
        };
        for f in Flavor::ALL {
            let theme = Theme::new(f, Profile::TrueColor);
            let attn = tc(f).attn;
            if !theme.crown_shimmers() {
                continue;
            }
            for on in [false, true] {
                let mut inks = std::collections::BTreeSet::new();
                for now in (0..CROWN_SHIMMER_MS + CROWN_SHIMMER_REST_MS).step_by(50) {
                    for cell in 0..30 {
                        let style = theme.crown_shimmer(now, 30, cell, on);
                        inks.extend([style.fg, style.bg].into_iter().flatten().map(hex));
                    }
                }
                assert!(inks.len() > 4, "{f:?}: it moves");
                for ink in inks {
                    let far = delta_e(ink, attn);
                    assert!(far >= 25.0, "{f:?}: {ink:06X} is {far:.1} from needs-you");
                    let (c, loud) = (lch(ink).1, lch(attn).1);
                    assert!(c < loud, "{f:?}: {ink:06X} has C* {c:.1}, needs-you {loud:.1}");
                }
            }
        }
    }

    /// L2 (06 §0), stated per kind. Paper: exactly three chromatic tokens;
    /// every grey C* ≤ 8.2 (V1); the register budget. A chromatic ground: the
    /// GROUND is a colour and the ink is not — both ramps stay grey, the two
    /// surfaces share a hue, every register sits ≥ 60° of hue away from the
    /// ground so nothing chromatic can be mistaken for it, and the fade
    /// target is a neutral at the ground's lightness. A phosphor glow: the
    /// ground, its cursor surface, `calm` and the cursor bar all sit within
    /// 15° of `attn`, which IS the phosphor at full beam (C* ≥ 60, and the
    /// most chromatic token); the ink is white — both ramps neutral, base
    /// L* ≥ 90; `err` is ≥ 45° of hue off the phosphor so it reads as its
    /// own colour (the armed-delete flash was invisible on the first amber,
    /// whose `err` was amber); `calm` is the hue gone pale (C* ≤ 35, dE ≥ 20
    /// from every ramp step); the diff tints exist, and the del tint is red
    /// (≥ 45° off the phosphor, a step up from the ground); the fade target
    /// is a neutral at the ground's lightness. A ladder: the glow's clauses
    /// with the dims moved onto the hue — the base step of each ramp is
    /// white, every other amber token (dims, bars, surfaces) sits within 15°
    /// of `attn` AND under it by ≥ 8 L* and in chroma, so the beam is the
    /// top of the ladder; `calm` is held by distance (dE ≥ 20 from every
    /// ramp step) and the register budget, not by a chroma cap. Tinted paper:
    /// the ground and its cursor surface carry a chroma between 5 and 16 on
    /// one hue (the surface a step DOWN, it is a light ground), every ink
    /// rung is under C* 16 and ≥ 90° of hue from the paper, the register
    /// budget holds, the diff tints are a step down from the paper, and the
    /// fade target is the paper itself (measured: the ring drifts ≤ 20°).
    /// A scheme (T-529): the ground and its surface carry at most C* 24 on
    /// one hue, every ink rung at most C* 24 with no hue relation demanded
    /// (Nord's ink is nearly grey, Catppuccin's shares the ground's hue,
    /// Gruvbox's is a warm cream on a neutral), the register budget holds,
    /// the diff tints are a step off the ground, and the fade target is the
    /// ground under C* 12 and a neutral above it. The phosphor's beam floor
    /// is 45 since the same ticket — sRGB has no cyan past C* 45 — with the
    /// beam the most chromatic token by ≥ 12, which is what 60 was for.
    /// Every kind: the changed-word tints are their lines' tints a step
    /// stronger (`assert_diff_hi`), and the warnings' yellow is a hue of its
    /// own that never rivals needs-you (`assert_warn_is_quiet`, T-2177: the
    /// person's own exception to "nothing chromatic but the registers").
    #[test]
    fn test_chroma_law() {
        for f in Flavor::ALL {
            let t = tc(f);
            let greys = t.rest.iter().chain(t.sel.iter());
            match f.kind() {
                Kind::Paper => {
                    for grey in greys.chain([t.bg, t.selected].iter()) {
                        let (_, c) = lch(*grey);
                        assert!(c <= 8.2, "{f:?}: grey {grey:06X} has C* {c:.1} > 8.2");
                    }
                    assert_register_budget(f);
                    assert_eq!(t.shadow, t.bg, "{f:?}: paper fades into its own ground");
                }
                Kind::ChromaticGround => {
                    let (lb, cb) = lch(t.bg);
                    assert!(cb >= 40.0, "{f:?}: the ground is a colour, C* {cb:.1}");
                    let gap = hue_gap(t.bg, t.selected);
                    assert!(gap <= 15.0, "{f:?}: selected is {gap:.1}° off the ground's hue");
                    let (ls, _) = lch(t.selected);
                    assert!(
                        ls - lb >= 8.0,
                        "{f:?}: selected is not a step up ({ls:.1} vs {lb:.1})"
                    );
                    for grey in greys {
                        let (_, c) = lch(*grey);
                        assert!(c <= 8.2, "{f:?}: ink {grey:06X} has C* {c:.1} > 8.2");
                    }
                    for (name, reg) in [("attn", t.attn), ("err", t.err), ("calm", t.calm)] {
                        let gap = hue_gap(reg, t.bg);
                        assert!(gap >= 60.0, "{f:?}: {name} is only {gap:.1}° from the ground");
                    }
                    assert_register_budget(f);
                    let (lsh, csh) = lch(t.shadow);
                    assert!(csh <= 8.2, "{f:?}: the shadow is not neutral, C* {csh:.1}");
                    assert!((lsh - lb).abs() <= 3.0, "{f:?}: shadow L* {lsh:.1} vs ground {lb:.1}");
                }
                Kind::Phosphor => {
                    let (la, ca) = lch(t.attn);
                    // 45, not 60 (T-529): sRGB has no cyan past C* 45, and
                    // what the floor was for — the beam out-shouting every
                    // other token — is the ≥ 12 margin below.
                    assert!(ca >= 45.0, "{f:?}: attn is not the beam, C* {ca:.1}");
                    let phosphor = hue(t.attn);
                    for (name, c) in [
                        ("bg", t.bg),
                        ("selected", t.selected),
                        ("calm", t.calm),
                        ("cursor", t.cursor),
                    ] {
                        let gap = hue_gap(c, t.attn);
                        assert!(
                            gap <= 15.0,
                            "{f:?}: {name} {c:06X} is {gap:.1}° off {phosphor:.0}°"
                        );
                    }
                    let (lb, cb) = lch(t.bg);
                    assert!(cb >= 5.0, "{f:?}: the ground is untinted, C* {cb:.1}");
                    let (ls, _) = lch(t.selected);
                    assert!(
                        ls - lb >= 8.0,
                        "{f:?}: selected is not a step up ({ls:.1} vs {lb:.1})"
                    );
                    for ink in greys {
                        let (_, c) = lch(*ink);
                        assert!(c <= 8.2, "{f:?}: ink {ink:06X} has C* {c:.1} > 8.2");
                    }
                    let (lr, _) = lch(t.rest[0]);
                    assert!(lr >= 90.0, "{f:?}: the ink is not white, L* {lr:.1}");
                    let gap = hue_gap(t.err, t.attn);
                    assert!(gap >= 45.0, "{f:?}: err is only {gap:.1}° off the phosphor");
                    let (_, cc) = lch(t.calm);
                    assert!(cc <= 35.0, "{f:?}: calm is not pale, C* {cc:.1}");
                    for step in t.rest.iter().chain(t.sel.iter()) {
                        let d = delta_e(t.calm, *step);
                        assert!(d >= 20.0, "{f:?}: calm is dE {d:.1} from ramp step {step:06X}");
                    }
                    assert_register_budget(f);
                    // The tokens the accent must out-shout: every other
                    // chromatic thing on the board sits a register-budget
                    // margin under it in chroma.
                    for (name, c) in [("cursor", t.cursor), ("calm", t.calm), ("err", t.err)] {
                        let (_, cx) = lch(c);
                        assert!(cx + 12.0 <= ca, "{f:?}: {name} C* {cx:.1} rivals attn C* {ca:.1}");
                    }
                    let _ = la;
                    assert_eq!(t.attn_ink, t.bg, "{f:?}: the ink on the beam is the ground");
                    let (add, del) = t.diff.expect("a glow has two tints to blend toward");
                    let (ld, _) = lch(del);
                    assert!(ld - lb >= 6.0, "{f:?}: the del tint is not a step up from the ground");
                    let gap = hue_gap(del, t.attn);
                    assert!(gap >= 45.0, "{f:?}: the del tint is only {gap:.1}° off the phosphor");
                    let (ladd, _) = lch(add);
                    assert!(
                        ladd - lb >= 6.0,
                        "{f:?}: the add tint is not a step up from the ground"
                    );
                    // The ground is tinted, so a fade into it would drain a
                    // tint of the opposite hue through grey (47° of drift,
                    // C* 4.7 at the sleeping level): the shadow is neutral.
                    let (lsh, csh) = lch(t.shadow);
                    assert!(csh <= 8.2, "{f:?}: the shadow is not neutral, C* {csh:.1}");
                    assert!((lsh - lb).abs() <= 3.0, "{f:?}: shadow L* {lsh:.1} vs ground {lb:.1}");
                }
                Kind::Ladder => {
                    let (la, ca) = lch(t.attn);
                    assert!(ca >= 60.0, "{f:?}: attn is not the beam, C* {ca:.1}");
                    let phosphor = hue(t.attn);
                    let (lb, cb) = lch(t.bg);
                    assert!(cb >= 5.0, "{f:?}: the ground is untinted, C* {cb:.1}");
                    let (ls, _) = lch(t.selected);
                    assert!(
                        ls - lb >= 8.0,
                        "{f:?}: selected is not a step up ({ls:.1} vs {lb:.1})"
                    );
                    for base in [t.rest[0], t.sel[0]] {
                        let (l, c) = lch(base);
                        assert!(c <= 8.2, "{f:?}: base {base:06X} has C* {c:.1} > 8.2");
                        assert!(l >= 90.0, "{f:?}: base {base:06X} is not white, L* {l:.1}");
                    }
                    // Every rung is on the hue and under the beam.
                    let rungs = [
                        ("bg", t.bg),
                        ("selected", t.selected),
                        ("ghost", t.ghost),
                        ("dormant", t.dormant),
                        ("cursor", t.cursor),
                        ("calm", t.calm),
                        ("dim1", t.rest[1]),
                        ("dim2", t.rest[2]),
                        ("dim3", t.rest[3]),
                        ("sel dim1", t.sel[1]),
                        ("sel dim2", t.sel[2]),
                        ("sel dim3", t.sel[3]),
                    ];
                    for (name, c) in rungs {
                        let gap = hue_gap(c, t.attn);
                        assert!(
                            gap <= 15.0,
                            "{f:?}: {name} {c:06X} is {gap:.1}° off {phosphor:.0}°"
                        );
                        let (l, cx) = lch(c);
                        assert!(cx < ca, "{f:?}: {name} C* {cx:.1} rivals attn C* {ca:.1}");
                        if name != "calm" {
                            assert!(
                                l <= la - 8.0,
                                "{f:?}: {name} L* {l:.1} is not under the beam L* {la:.1}"
                            );
                        }
                    }
                    for step in t.rest.iter().chain(t.sel.iter()) {
                        let d = delta_e(t.calm, *step);
                        assert!(d >= 20.0, "{f:?}: calm is dE {d:.1} from ramp step {step:06X}");
                    }
                    assert_register_budget(f);
                    let gap = hue_gap(t.err, t.attn);
                    assert!(gap >= 45.0, "{f:?}: err is only {gap:.1}° off the phosphor");
                    assert_eq!(t.attn_ink, t.bg, "{f:?}: the ink on the beam is the ground");
                    let (add, del) = t.diff.expect("a ladder has two tints to blend toward");
                    let (ld, _) = lch(del);
                    assert!(ld - lb >= 6.0, "{f:?}: the del tint is not a step up from the ground");
                    let gap = hue_gap(del, t.attn);
                    assert!(gap >= 45.0, "{f:?}: the del tint is only {gap:.1}° off the phosphor");
                    let (ladd, _) = lch(add);
                    assert!(
                        ladd - lb >= 6.0,
                        "{f:?}: the add tint is not a step up from the ground"
                    );
                    let (lsh, csh) = lch(t.shadow);
                    assert!(csh <= 8.2, "{f:?}: the shadow is not neutral, C* {csh:.1}");
                    assert!((lsh - lb).abs() <= 3.0, "{f:?}: shadow L* {lsh:.1} vs ground {lb:.1}");
                }
                Kind::TintedPaper => {
                    let (lb, cb) = lch(t.bg);
                    assert!((5.0..=16.0).contains(&cb), "{f:?}: paper C* {cb:.1} is not a tint");
                    let (ls, cs) = lch(t.selected);
                    assert!((5.0..=16.0).contains(&cs), "{f:?}: surface C* {cs:.1} is not a tint");
                    let gap = hue_gap(t.bg, t.selected);
                    assert!(gap <= 15.0, "{f:?}: selected is {gap:.1}° off the paper's hue");
                    assert!(
                        lb - ls >= 4.0,
                        "{f:?}: selected is not a step down ({ls:.1} vs {lb:.1})"
                    );
                    for ink in greys {
                        let (_, c) = lch(*ink);
                        assert!(c <= 16.0, "{f:?}: ink {ink:06X} has C* {c:.1} > 16");
                        let gap = hue_gap(*ink, t.bg);
                        assert!(
                            gap >= 90.0,
                            "{f:?}: ink {ink:06X} is only {gap:.1}° off the paper"
                        );
                    }
                    assert_register_budget(f);
                    let (add, del) = t.diff.expect("tinted paper has two tints");
                    for (name, tint) in [("add", add), ("del", del)] {
                        let (l, _) = lch(tint);
                        assert!(
                            (2.0..=10.0).contains(&(lb - l)),
                            "{f:?}: the {name} tint is not a step down from the paper ({l:.1})"
                        );
                    }
                    assert_eq!(t.shadow, t.bg, "{f:?}: tinted paper fades into its own ground");
                }
                Kind::Scheme => {
                    let (lb, cb) = lch(t.bg);
                    let (ls, cs) = lch(t.selected);
                    assert!(cb <= 24.0, "{f:?}: the ground is a colour, C* {cb:.1}");
                    assert!(cs <= 24.0, "{f:?}: the surface is a colour, C* {cs:.1}");
                    if cb >= 3.0 && cs >= 3.0 {
                        let gap = hue_gap(t.bg, t.selected);
                        assert!(gap <= 20.0, "{f:?}: selected is {gap:.1}° off the ground's hue");
                    }
                    match f.ground() {
                        Ground::Dark => assert!(
                            ls - lb >= 6.0,
                            "{f:?}: selected is not a step up ({ls:.1} vs {lb:.1})"
                        ),
                        Ground::Light => assert!(
                            lb - ls >= 4.0,
                            "{f:?}: selected is not a step down ({ls:.1} vs {lb:.1})"
                        ),
                    }
                    for ink in greys {
                        let (_, c) = lch(*ink);
                        assert!(c <= 24.0, "{f:?}: ink {ink:06X} has C* {c:.1} > 24");
                    }
                    assert_register_budget(f);
                    let (add, del) = t.diff.expect("a scheme has two tints");
                    for (name, tint) in [("add", add), ("del", del)] {
                        let (l, _) = lch(tint);
                        let step = match f.ground() {
                            Ground::Dark => l - lb,
                            Ground::Light => lb - l,
                        };
                        assert!(
                            (2.0..=12.0).contains(&step),
                            "{f:?}: the {name} tint is not a step off the ground ({l:.1})"
                        );
                    }
                    // A ground under C* 12 fades its own bar without lending
                    // it a hue (Solarized's measurement); above it, a neutral.
                    if cb <= 12.0 {
                        assert_eq!(t.shadow, t.bg, "{f:?}: a quiet scheme fades into its ground");
                    } else {
                        let (lsh, csh) = lch(t.shadow);
                        assert!(csh <= 8.2, "{f:?}: the shadow is not neutral, C* {csh:.1}");
                        assert!((lsh - lb).abs() <= 3.0, "{f:?}: shadow L* {lsh:.1} vs {lb:.1}");
                    }
                }
            }
            assert_diff_hi(f);
            assert_warn_is_quiet(f);
        }
    }

    /// An xterm 256-colour index as the colour xterm draws: the 6×6×6 cube
    /// and the grey ramp (the first sixteen are the terminal's own).
    fn xterm(i: u8) -> u32 {
        if i >= 232 {
            let v = 8 + 10 * (i as u32 - 232);
            return (v << 16) | (v << 8) | v;
        }
        let i = i as u32 - 16;
        let level = |n: u32| [0, 95, 135, 175, 215, 255][n as usize];
        (level(i / 36) << 16) | (level((i / 6) % 6) << 8) | level(i % 6)
    }

    /// The warnings' yellow (T-2177), in truecolor and in 256 colours: AA
    /// text (4.5:1) on the ground and on the cursor surface; one straw hue;
    /// under needs-you by a register's margin of chroma and far enough from
    /// it and from every ink to be told apart; and no colour the palette
    /// already spends.
    fn assert_warn_is_quiet(f: Flavor) {
        let Some((warn, idx)) = f.warn() else {
            assert_eq!(f, Flavor::Amber, "{f:?}: only the one-hue theme goes without");
            return;
        };
        let t = tc(f);
        for surface in [t.bg, t.selected] {
            let ratio = contrast(warn, surface);
            assert!(ratio >= 4.5, "{f:?}: warn {warn:06X} on {surface:06X} is {ratio:.2}:1");
        }
        let (_, cw) = lch(warn);
        let (_, ca) = lch(t.attn);
        assert!((93.0..=103.0).contains(&hue(warn)), "{f:?}: warn hue {:.0}", hue(warn));
        assert!(cw >= 20.0, "{f:?}: warn C* {cw:.1} reads as grey beside the quota line");
        assert!(cw + 12.0 <= ca, "{f:?}: warn C* {cw:.1} rivals attn C* {ca:.1}");
        assert!(
            delta_e(warn, t.attn) >= 20.0,
            "{f:?}: warn is {:.0} from attn",
            delta_e(warn, t.attn)
        );
        for ink in t.rest.iter().chain(t.sel.iter()).chain([&t.err, &t.calm]) {
            assert!(
                delta_e(warn, *ink) >= 15.0,
                "{f:?}: warn is {:.0} from {ink:06X}",
                delta_e(warn, *ink)
            );
        }
        // 256 colours: the cube has few yellows, so the floor is AA on the
        // palette's own surfaces, under needs-you in chroma, and unspent.
        let a = &f.palette().ansi256;
        let ground = a.bg.map_or(t.bg, xterm);
        for surface in [ground, a.selected.map_or(ground, xterm)] {
            let ratio = contrast(xterm(idx), surface);
            assert!(ratio >= 4.5, "{f:?}: warn {idx} on {surface:06X} is {ratio:.2}:1");
        }
        assert!(lch(xterm(idx)).1 < lch(xterm(a.attn)).1, "{f:?}: 256 warn rivals attn");
        let spent = [a.attn, a.err, a.calm, a.ghost, a.dormant, a.cursor];
        assert!(!spent.iter().chain(a.ramp.iter()).any(|c| *c == idx), "{f:?}: {idx} is spent");
    }

    /// Where no yellow can be told from needs-you's (16 colours and fewer,
    /// no colour at all, a one-hue theme) the chip is bold bright ink and
    /// never the needs-you colour; elsewhere it is its own colour, unbold.
    /// T-2181 met T-2177: a theme that leaves its page to a terminal of the
    /// other ground wears that ground's greys, and its warning yellow goes
    /// with them, legible on the page actually drawn.
    #[test]
    fn warn_follows_the_ground_a_theme_is_drawn_on() {
        use crate::live::contrast;
        let rgb = |c: Color| match c {
            Color::Indexed(i) => {
                let v = xterm(i);
                ((v >> 16) as u8, (v >> 8) as u8, v as u8)
            }
            other => panic!("an indexed ink: {other:?}"),
        };
        let mut worn_elsewhere = 0;
        for (flavor, page, other) in [
            (Flavor::Chalk, (0, 0, 0), Ground::Dark),
            (Flavor::Graphite, (255, 255, 255), Ground::Light),
        ] {
            let own = Theme::new(flavor, Profile::Ansi256);
            if flavor.palette().ansi256.bg.is_some() {
                continue; // it paints its own page: nothing is left to the terminal
            }
            let (r, g, b) = page;
            let worn = own.on_terminal(Some(Color::Rgb(r, g, b)), flavor.ground());
            assert_eq!(worn.ground(), other, "{flavor:?}");
            let ink = worn.warn_text().fg.unwrap();
            assert_ne!(Some(ink), own.warn_text().fg, "{flavor:?}: not its own yellow");
            assert!(contrast(rgb(ink), page) >= 4.5, "{flavor:?}: {:.2}", contrast(rgb(ink), page));
            worn_elsewhere += 1;
        }
        assert!(worn_elsewhere > 0, "Chalk leaves its 256-colour page to the terminal");
    }

    #[test]
    fn warn_falls_back_to_bold_ink_and_is_never_attn() {
        for f in Flavor::ALL {
            for p in [
                Profile::TrueColor,
                Profile::Ansi256,
                Profile::Ansi16,
                Profile::Ansi8,
                Profile::Mono,
            ] {
                let t = Theme::new(f, p);
                let s = t.warn_text();
                let coloured =
                    matches!(p, Profile::TrueColor | Profile::Ansi256) && f != Flavor::Amber;
                assert_eq!(!s.add_modifier.contains(Modifier::BOLD), coloured, "{f:?}/{p:?}");
                if p != Profile::Mono {
                    assert_ne!(s.fg, Some(t.attn), "{f:?}/{p:?}");
                }
                if coloured {
                    assert!(![t.rest.base, t.rest.dim1, t.rest.dim2, t.err, t.calm]
                        .contains(&s.fg.unwrap()));
                } else {
                    assert_eq!(s.fg, Some(t.rest.base), "{f:?}/{p:?}");
                }
            }
        }
    }

    /// Every kind, one clause (T-454): a changed word's ground is its line's
    /// ground one visible step further from the page on the line's own hue
    /// — value, not a new colour — its register stays legible on it in
    /// bold, and it sits a register-budget margin under `attn` in chroma, so
    /// the Diff screen spends nothing saturated.
    fn assert_diff_hi(f: Flavor) {
        let t = tc(f);
        assert_eq!(t.diff.is_some(), t.diff_hi.is_some(), "{f:?}: hi tints without line tints");
        let (Some((add, del)), Some((add_hi, del_hi))) = (t.diff, t.diff_hi) else { return };
        let (lb, _) = lch(t.bg);
        let (_, ca) = lch(t.attn);
        for (name, line, hi, reg) in [("add", add, add_hi, t.calm), ("del", del, del_hi, t.err)] {
            let gap = hue_gap(hi, line);
            assert!(gap <= 5.0, "{f:?}: the {name} hi tint is {gap:.1}° off its line");
            let ((ll, _), (lh, ch)) = (lch(line), lch(hi));
            let step = match f.ground() {
                Ground::Dark => lh - ll,
                Ground::Light => ll - lh,
            };
            assert!(
                step >= 5.0 && (lh - lb).abs() > (ll - lb).abs(),
                "{f:?}: the {name} hi tint L* {lh:.1} is not a step past its line's {ll:.1}"
            );
            let c = contrast(reg, hi);
            assert!(c >= 3.5, "{f:?}: the {name} register is {c:.2}:1 on its hi tint");
            assert!(ca - ch >= 12.0, "{f:?}: the {name} hi tint C* {ch:.1} rivals attn C* {ca:.1}");
        }
    }

    /// Tag identity survives theme changes, with useful contrast and pair
    /// separation. Attention retains its own token and full title band;
    /// tags no longer share its old chroma ceiling or forbidden hue bands.
    #[test]
    fn tag_colors_are_legible_distinct_and_keep_their_hue_across_themes() {
        // OKLab, independent of the CIE Lab model used for the older palette
        // laws. Compare hue after 8-bit RGB rounding, with one degree tolerance.
        let oklab = |rgb: u32| {
            let linear = |v: u32| {
                let c = (v & 255) as f64 / 255.0;
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            };
            let (r, g, b) = (linear(rgb >> 16), linear(rgb >> 8), linear(rgb));
            let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
            let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
            let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
            (
                1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
                0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
            )
        };
        let reference = Theme::new(Flavor::Graphite, Profile::TrueColor);
        for flavor in Flavor::ALL {
            let theme = Theme::new(flavor, Profile::TrueColor);
            let tab = tc(flavor);
            for n in 0..PIPS {
                let color = rgb(theme.pip(n));
                for surface in [tab.bg, tab.selected] {
                    assert!(
                        contrast(color, surface) >= 4.5,
                        "{flavor:?} tint {n} on {surface:06X}"
                    );
                }
                assert_ne!(color, tab.attn, "tags cannot use the attention token");
                let (a, b) = oklab(color);
                assert!(a.hypot(b) >= 0.08, "{flavor:?} tint {n} lost its chroma");
                let (ra, rb) = oklab(rgb(reference.pip(n)));
                let gap =
                    ((b.atan2(a) - rb.atan2(ra)).to_degrees() + 180.0).rem_euclid(360.0) - 180.0;
                assert!(gap.abs() <= 1.0, "{flavor:?} tint {n} drifted {gap:.2} degrees");
                for other in 0..n {
                    let d = delta_e(color, rgb(theme.pip(other)));
                    assert!(d >= 12.0, "{flavor:?} tints {other}/{n} only dE {d:.1} apart");
                }
            }
        }
    }

    /// A colorless tag's chip (T-1184) is held to a tint's bar: its name in
    /// `tag_ink` reads at 4.5:1 on its grey, on every theme.
    #[test]
    fn a_colorless_tag_chip_reads_like_a_tinted_one() {
        for flavor in Flavor::ALL {
            let theme = Theme::new(flavor, Profile::TrueColor);
            let ratio = contrast(rgb(theme.tag_ink()), rgb(theme.colorless_tag()));
            assert!(ratio >= 4.5, "{flavor:?}: only {ratio:.1}:1");
        }
    }

    /// The pairing QR (T-497) reads dark on light on every theme that draws
    /// pictures: neither ink is `Reset`, the dark one really is the darker,
    /// and on truecolor the two stand at least 7:1 apart.
    #[test]
    fn the_pairing_qr_reads_dark_on_light_on_every_theme() {
        for flavor in Flavor::ALL {
            for profile in [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Ansi8] {
                let (dark, light) = Theme::new(flavor, profile).qr_inks().expect("a picture");
                assert!(dark != Color::Reset && light != Color::Reset, "{flavor:?} {profile:?}");
            }
            let (dark, light) = Theme::new(flavor, Profile::TrueColor).qr_inks().unwrap();
            let (dark, light) = (rgb(dark), rgb(light));
            assert!(lab(dark).0 < lab(light).0, "{flavor:?}: modules lighter than the paper");
            let ratio = contrast(dark, light);
            assert!(ratio >= 7.0, "{flavor:?}: only {ratio:.1}:1");
        }
        assert!(Theme::new(Flavor::Graphite, Profile::Mono).qr_inks().is_none());
    }

    /// The tint index is stored in `columns.toml` by `mesimon-core`, which
    /// cannot see the theme, and read back here — so the two moduli have to
    /// be the same number or a saved colour lands on a different hue than the
    /// one that was picked. The doc comment on `TAG_TINTS` promises this test
    /// exists; it now does.
    #[test]
    fn tag_tints_agree() {
        assert_eq!(PIPS, mesimon_core::board::TAG_TINTS as usize);
        assert_eq!(PIPS, mesimon_core::board::MAX_TAGS_PER_GROUP, "an axis cannot be all-distinct");
    }

    /// Below TrueColor the tint is abandoned, not approximated: every pip is
    /// the same grey and the name carries the tag.
    #[test]
    fn test_pips_lose_the_tint_below_truecolor() {
        for flavor in Flavor::ALL {
            for p in [Profile::Ansi256, Profile::Ansi16, Profile::Ansi8, Profile::Mono] {
                let t = Theme::new(flavor, p);
                assert!(!t.paints_tags(), "{flavor:?}/{p:?} claims to paint tags");
                for n in 0..PIPS {
                    assert_eq!(t.pip(n), t.rest.dim2, "{flavor:?}/{p:?} pip {n} kept a tint");
                }
            }
        }
    }

    /// Every shipped theme paints its tags in truecolor — the phosphors
    /// included, since 2026-09-02's second cut.
    #[test]
    fn every_flavor_paints_tags_in_truecolor() {
        for f in Flavor::ALL {
            assert!(Theme::new(f, Profile::TrueColor).paints_tags(), "{f:?}");
        }
    }

    /// 06 §12: every text role ≥ 4.5:1 on its legal surfaces (dim3 ≥ 3:1 is
    /// explicitly relaxed — it is a de-emphasis role); attn_ink on attn ≥ 4.5.
    #[test]
    fn test_contrast_matrix() {
        for f in Flavor::ALL {
            let t = tc(f);
            for (ramp, surface) in [(t.rest, t.bg), (t.sel, t.selected)] {
                assert!(contrast(ramp[0], surface) >= 4.5, "{f:?}: base on {surface:06X}");
                assert!(contrast(ramp[1], surface) >= 4.5, "{f:?}: dim1 on {surface:06X}");
                assert!(contrast(ramp[2], surface) >= 4.0, "{f:?}: dim2 on {surface:06X}");
                assert!(contrast(ramp[3], surface) >= 2.0, "{f:?}: dim3 on {surface:06X}");
            }
            for chroma in [t.attn, t.err, t.calm] {
                assert!(contrast(chroma, t.bg) >= 4.5, "{f:?}: {chroma:06X} on bg");
            }
            assert!(contrast(t.attn_ink, t.attn) >= 4.5, "{f:?}: attn_ink on attn");
        }
    }

    /// 06 §2.4a: adjacent bar weights ≥ 15 L* apart.
    #[test]
    fn test_bar_ladder() {
        for f in Flavor::ALL {
            let t = tc(f);
            let ls: Vec<f64> = [t.ghost, t.dormant, t.cursor].iter().map(|c| lch(*c).0).collect();
            assert!((ls[0] - ls[1]).abs() >= 15.0, "{f:?}: ghost vs dormant");
            assert!((ls[1] - ls[2]).abs() >= 15.0, "{f:?}: dormant vs cursor");
        }
    }

    /// The one saturated colour is its OWN colour at every profile that has
    /// colour: never a ramp step, never another register, never a surface, a
    /// bar or a tint. On paper this is redundant with the chroma law; on a
    /// phosphor, where the ground, the bar and `calm` share the accent's hue,
    /// it is what keeps `test_attn_provenance*` meaningful — and it is what
    /// forbids the tempting `{3,3,3,3}` eight-colour ramp, whose base IS the
    /// accent.
    #[test]
    fn attn_is_its_own_colour() {
        for f in Flavor::ALL {
            for p in [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Ansi8] {
                let t = Theme::new(f, p);
                let mut others = vec![
                    t.rest.base,
                    t.rest.dim1,
                    t.rest.dim2,
                    t.rest.dim3,
                    t.sel.base,
                    t.sel.dim1,
                    t.sel.dim2,
                    t.sel.dim3,
                    t.err,
                    t.calm,
                    t.bar_ghost,
                    t.bar_dormant,
                    t.bar_cursor,
                ];
                others.extend(t.bg);
                others.extend(t.selected_bg);
                others.extend(t.diff_add_bg());
                others.extend(t.diff_del_bg());
                others.extend(t.diff_add_hi());
                others.extend(t.diff_del_hi());
                others.extend((0..PIPS).map(|n| t.pip(n)));
                assert!(!others.contains(&t.attn), "{f:?}/{p:?}: attn {:?} is spent twice", t.attn);
            }
        }
    }

    #[test]
    fn every_flavor_round_trips_its_name() {
        for f in Flavor::ALL {
            assert_eq!(Flavor::from_name(f.name()), Some(f));
            assert!(!f.blurb().is_empty());
        }
        assert_eq!(Flavor::from_name("dark"), Some(Flavor::Graphite));
        assert_eq!(Flavor::from_name("light"), Some(Flavor::Chalk));
        assert_eq!(Flavor::from_name("sepia"), None);
        let names: std::collections::HashSet<_> = Flavor::ALL.iter().map(|f| f.name()).collect();
        assert_eq!(names.len(), Flavor::ALL.len(), "two flavors share a name");
    }

    #[test]
    fn mono_bar_is_the_ascii_ladder() {
        let t = Theme::new(Flavor::Graphite, Profile::Mono);
        assert_eq!(t.bar(BarWeight::Ghost).0, '.');
        assert_eq!(t.bar(BarWeight::Dormant).0, ':');
        assert_eq!(t.bar(BarWeight::Live(Register::Grey)).0, '|');
        assert_eq!(t.bar(BarWeight::Cursor).0, '#');
        // Colour profiles paint a space instead.
        let t = Theme::new(Flavor::Graphite, Profile::TrueColor);
        assert_eq!(t.bar(BarWeight::Cursor).0, ' ');
    }

    /// 06 §2.6: light-256 never paints `selected` (fails AA); every dark
    /// ground does.
    #[test]
    fn selected_is_painted_by_ground_at_256() {
        for f in Flavor::ALL {
            let painted = Theme::new(f, Profile::Ansi256).selected_bg.is_some();
            assert_eq!(painted, f.ground() == Ground::Dark, "{f:?}");
        }
    }

    /// At sixteen colours a ladder has nothing to paint its cursor card
    /// with (the dims sit on 8, and 7 is lighter than the phosphor's own
    /// index), so the card is structural — and everything else paints one,
    /// the glow included since its ramp went white.
    #[test]
    fn ladder_16_never_paints_selected() {
        for f in Flavor::ALL {
            let painted = Theme::new(f, Profile::Ansi16).selected_bg.is_some();
            assert_eq!(painted, f.kind() != Kind::Ladder, "{f:?}");
        }
    }

    #[test]
    fn reverse_only_in_mono_and_8() {
        for f in Flavor::ALL {
            for p in [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16] {
                let t = Theme::new(f, p);
                assert!(!t.selected_row().add_modifier.contains(Modifier::REVERSED), "{f:?}/{p:?}");
                assert!(!t.attn_row().add_modifier.contains(Modifier::REVERSED), "{f:?}/{p:?}");
            }
            // Mono's inverted needs-you row is real SGR-7; Ansi8 still has the
            // three chromatic indices so its row is painted, but its
            // cursor-card surface (no painted selected) falls back to the
            // sanctioned reverse.
            let t = Theme::new(f, Profile::Mono);
            assert!(t.attn_row().add_modifier.contains(Modifier::REVERSED));
            let t = Theme::new(f, Profile::Ansi8);
            assert!(t.attn_row().bg.is_some());
            assert!(t.selected_row().add_modifier.contains(Modifier::REVERSED));
        }
    }

    #[test]
    fn move_blink_rides_the_sel_ramp_only() {
        for flavor in Flavor::ALL {
            for p in [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Ansi8] {
                let t = Theme::new(flavor, p);
                let chromatic = [t.attn, t.err, t.calm];
                let ramp = [t.sel.base, t.sel.dim3];
                let mut seen = std::collections::HashSet::new();
                for f in 0..16 {
                    let s = t.move_blink(f);
                    let fg = s.fg.expect("blink always paints a fg");
                    // Mono's "chromatic" tokens are Reset like the ramp —
                    // the collision check only means something with colour.
                    if t.has_colour() {
                        assert!(
                            !chromatic.contains(&fg),
                            "{flavor:?}/{p:?} frame {f}: chromatic blink"
                        );
                    }
                    assert!(ramp.contains(&fg), "{flavor:?}/{p:?} frame {f}: off-ramp blink");
                    // Luminance repainting only — never real SGR blink.
                    assert!(!s.add_modifier.contains(Modifier::SLOW_BLINK));
                    seen.insert(format!("{fg:?}"));
                }
                // It actually blinks: both phases appear across a cycle.
                assert_eq!(seen.len(), 2, "{flavor:?}/{p:?}: blink is flat");
            }
            // Mono has no ramp to blink: steady cursor treatment.
            let t = Theme::new(flavor, Profile::Mono);
            assert_eq!(t.move_blink(0), t.move_blink(5));
        }
    }

    /// The pending archive (T-545) fades on the delete's 400 ms square wave
    /// wherever there is colour, faded first, and holds still in Mono.
    #[test]
    fn archive_fade_square_waves_except_in_mono() {
        for flavor in Flavor::ALL {
            for p in [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Ansi8] {
                let t = Theme::new(flavor, p);
                let wave: Vec<bool> = (0..16).map(|f| t.archive_faded(f)).collect();
                let want: Vec<bool> = (0..16).map(|f| (f / 4) % 2 == 0).collect();
                assert_eq!(wave, want, "{flavor:?}/{p:?}");
            }
            let t = Theme::new(flavor, Profile::Mono);
            assert!((0..16).all(|f| !t.archive_faded(f)), "{flavor:?}: Mono holds still");
        }
    }

    /// The crowning (T-442): one solid head walks the run left to right and
    /// never back; every letter ahead of it keeps the plain look, every letter
    /// the glow has passed is left in the crown's tint and stays there, and
    /// the glow cools behind the head — never in `attn`, never SGR 5.
    #[test]
    fn crown_sweep_turns_the_run_from_plain_to_the_crowns_tint() {
        const N: usize = 24;
        let dist = |a: Option<Color>, b: Color| match (a, b) {
            (Some(Color::Rgb(r, g, b1)), Color::Rgb(x, y, z)) => {
                r.abs_diff(x) as u32 + g.abs_diff(y) as u32 + b1.abs_diff(z) as u32
            }
            _ => u32::MAX,
        };
        for flavor in Flavor::ALL {
            let t = Theme::new(flavor, Profile::TrueColor);
            let tint = t.pip(5);
            // Off the cursor: the plain title, then the holder's unbolded
            // tint, so the head is the one bold cell.
            let before = Style::default().fg(t.rest.base);
            let after = t.crown_text();
            let run = |elapsed| {
                let run = CrownSweep { elapsed, cells: N, before, after, surface: t.bg };
                (0..N).map(|c| t.crown_sweep(&run, c)).collect::<Vec<_>>()
            };
            assert_eq!(run(0), vec![before; N], "{flavor:?}: lit on the first frame");
            let mut last = 0;
            for ms in (0..CROWN_FLASH_MS).step_by(16) {
                let cells = run(ms);
                for s in &cells {
                    assert_ne!(s.fg, Some(t.attn), "{flavor:?} at {ms} ms");
                    assert_ne!(s.bg, Some(t.attn), "{flavor:?} at {ms} ms");
                    assert!(!s.add_modifier.contains(Modifier::SLOW_BLINK));
                }
                let heads: Vec<usize> =
                    (0..N).filter(|&c| cells[c].add_modifier.contains(Modifier::BOLD)).collect();
                assert!(heads.len() <= 1, "{flavor:?} at {ms} ms: heads {heads:?}");
                let Some(&h) = heads.first() else { continue };
                assert!(h >= last, "{flavor:?} at {ms} ms: the head went back to {h}");
                last = h;
                assert_eq!(cells[h].bg, Some(tint), "{flavor:?}: the head is the tint");
                assert_eq!(cells[h].fg, Some(t.tag_ink()), "{flavor:?}: in ground ink");
                // Ahead of the fading-in cell nothing has changed yet.
                assert!(cells[(h + 2).min(N)..].iter().all(|s| *s == before), "{flavor:?} {ms}");
                // Behind the head the glow only cools, and past it is the tint.
                let lit: Vec<u32> = (0..h)
                    .rev()
                    .take_while(|&c| cells[c].bg.is_some())
                    .map(|c| dist(cells[c].bg, tint))
                    .collect();
                assert!(lit.windows(2).all(|w| w[0] <= w[1]), "{flavor:?} at {ms} ms: {lit:?}");
                assert!(cells[..h - lit.len()].iter().all(|s| *s == after), "{flavor:?} {ms}");
            }
            assert_eq!(last, N - 1, "{flavor:?}: the head never reached the end");
            // Over: the tint, and nothing turns it back.
            assert_eq!(run(CROWN_FLASH_MS), vec![after; N], "{flavor:?}: not left in the tint");
            assert_eq!(run(CROWN_FLASH_MS * 10), vec![after; N]);
        }
    }

    /// The bolt's landing (T-544), every flavor and profile: before it, the
    /// title is its plain self (a written one is not there yet); the front
    /// runs out of the first letter and leaves the held look behind it (a
    /// burnt title nothing); the beat eases back to plain and ends there.
    /// Never `attn`, never SGR 5.
    #[test]
    fn crown_land_writes_lights_dims_and_burns_from_the_first_letter() {
        const N: usize = 20;
        for flavor in Flavor::ALL {
            for profile in [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16] {
                let t = Theme::new(flavor, profile);
                let plain = Style::default().fg(t.rest.base);
                for kind in [LandKind::Lit, LandKind::Dim, LandKind::Write, LandKind::Burn] {
                    let held = if kind == LandKind::Dim { t.dim2() } else { t.crown_text() };
                    let at = |ms: i64| {
                        let run = Landing { kind, ms, cells: N, plain, held, surface: t.bg };
                        (0..N).map(|c| t.crown_land(&run, c)).collect::<Vec<_>>()
                    };
                    let tag = format!("{flavor:?}/{profile:?}/{kind:?}");
                    let before = at(-100);
                    if kind == LandKind::Write {
                        assert!(before.iter().all(Option::is_none), "{tag}: written early");
                    } else {
                        assert!(before.iter().all(|c| *c == Some(plain)), "{tag}: lit early");
                    }
                    for ms in (0..CROWN_LIT_MS as i64).step_by(16) {
                        let cells = at(ms);
                        for s in cells.iter().flatten() {
                            assert_ne!(s.fg, Some(t.attn), "{tag} at {ms}");
                            assert_ne!(s.bg, Some(t.attn), "{tag} at {ms}");
                            assert!(!s.add_modifier.contains(Modifier::SLOW_BLINK));
                        }
                        // A written title fills from its first letter, a burnt
                        // one empties from it: never a hole behind or ahead.
                        let shown: Vec<bool> = cells.iter().map(Option::is_some).collect();
                        match kind {
                            LandKind::Write => {
                                assert!(shown.windows(2).all(|w| w[0] || !w[1]), "{tag} {ms}")
                            }
                            LandKind::Burn => {
                                assert!(shown.windows(2).all(|w| !w[0] || w[1]), "{tag} {ms}")
                            }
                            _ => assert!(shown.iter().all(|s| *s), "{tag} {ms}"),
                        }
                    }
                    let swept = at(LAND_SWEEP_MS as i64);
                    match kind {
                        LandKind::Burn => assert!(swept.iter().all(Option::is_none), "{tag}"),
                        _ => assert!(swept.iter().all(|c| *c == Some(held)), "{tag}: {swept:?}"),
                    }
                    let over = at(CROWN_LIT_MS as i64);
                    match kind {
                        LandKind::Burn => assert!(over.iter().all(Option::is_none), "{tag}"),
                        _ => assert!(over.iter().all(|c| *c == Some(plain)), "{tag}: {over:?}"),
                    }
                }
            }
        }
    }

    /// The bolt's inks (T-544): hottest is the cursor's bright ink, the
    /// channel the crown's tint, and it cools into the ground and away;
    /// its glow is a halo only where the ring has a halfway. Mono draws
    /// none of it, and nothing is ever `attn`.
    #[test]
    fn the_bolt_runs_hot_to_tint_to_ground_and_never_attn() {
        for flavor in Flavor::ALL {
            for profile in [Profile::TrueColor, Profile::Ansi256, Profile::Ansi16, Profile::Ansi8] {
                let t = Theme::new(flavor, profile);
                let tag = format!("{flavor:?}/{profile:?}");
                assert_eq!(t.bolt_ink(2.0, t.bg), Some(t.sel.base), "{tag}: hot");
                assert_eq!(t.bolt_ink(0.01, t.bg), None, "{tag}: cooled away");
                if t.paints_tags() {
                    assert_eq!(t.bolt_ink(1.0, t.bg), Some(t.pip(5)), "{tag}: the tint");
                    assert!(t.bolt_glow(2.0, t.bg).is_some_and(|g| Some(g) != t.bg));
                    assert_eq!(t.bolt_glow(0.1, t.bg), None, "{tag}: the glow goes first");
                } else {
                    assert_eq!(t.bolt_glow(2.0, t.bg), None, "{tag}: no halfway, no glow");
                }
                for h in (1..=40).map(|i| i as f32 / 20.0) {
                    for c in [t.bolt_ink(h, t.bg), t.bolt_glow(h, t.bg)].into_iter().flatten() {
                        assert_ne!(c, t.attn, "{tag} at heat {h}");
                    }
                }
            }
            let mono = Theme::new(flavor, Profile::Mono);
            assert_eq!(mono.bolt_ink(2.0, None), None);
            assert_eq!(mono.bolt_glow(2.0, None), None);
        }
    }

    /// Below TrueColor the head alone walks the run — `before`'s ink and the
    /// ground swapped, painted — with `after` behind it and `before` ahead;
    /// mono is `after` throughout.
    #[test]
    fn crown_sweep_below_truecolor_is_a_walking_head() {
        const N: usize = 12;
        for flavor in Flavor::ALL {
            for p in [Profile::Ansi256, Profile::Ansi16, Profile::Ansi8] {
                let t = Theme::new(flavor, p);
                let before = Style::default().fg(t.rest.base);
                let after = t.crown_text();
                for ms in (0..CROWN_FLASH_MS).step_by(16) {
                    let run = CrownSweep { elapsed: ms, cells: N, before, after, surface: t.bg };
                    // after* head? before*, read as a word.
                    let word: String = (0..N)
                        .map(|c| match t.crown_sweep(&run, c) {
                            s if s.bg.is_some() => {
                                assert_eq!((s.fg, s.bg), (t.bg, before.fg), "{flavor:?}/{p:?}");
                                assert!(!s.add_modifier.contains(Modifier::REVERSED), "SGR 7");
                                'h'
                            }
                            s if s == after => 'a',
                            s if s == before => 'b',
                            s => panic!("{flavor:?}/{p:?} at {ms} ms: {s:?}"),
                        })
                        .collect();
                    let rest = word.trim_start_matches('a').trim_start_matches('h');
                    assert!(
                        word.matches('h').count() <= 1 && rest.chars().all(|c| c == 'b'),
                        "{flavor:?}/{p:?} at {ms} ms: {word}"
                    );
                }
            }
            let t = Theme::new(flavor, Profile::Mono);
            let after = t.crown_text();
            for ms in (0..CROWN_FLASH_MS).step_by(50) {
                let run =
                    CrownSweep { elapsed: ms, cells: N, before: t.base(), after, surface: t.bg };
                assert!((0..N).all(|c| t.crown_sweep(&run, c) == after));
            }
        }
    }

    /// T-1192: a picked link is inverted under a crest that crosses it left
    /// to right, rests, and comes again; its letters are the page's ground
    /// throughout. Acted on, it rises to the crest's ink, holds, and lands
    /// on the cell's own colours while the recess lets go. Grey on grey on
    /// every flavor; mono holds the drag selection's inversion.
    #[test]
    fn a_pick_shimmers_and_an_act_flashes_back_to_the_words() {
        const N: usize = 20;
        for flavor in Flavor::ALL {
            let t = Theme::new(flavor, Profile::TrueColor);
            let Some((ground, crest, letters)) = t.pick_inks() else { continue };
            let lit = |ms: u64| -> Vec<usize> {
                (0..N).filter(|&c| t.link_pick(ms, N, c).bg != Some(ground)).collect()
            };
            for ms in (0..PICK_SHIMMER_MS + PICK_SHIMMER_REST_MS).step_by(100) {
                for c in 0..N {
                    assert_eq!(t.link_pick(ms, N, c).fg, Some(letters), "{flavor:?}");
                }
            }
            let early = lit(PICK_SHIMMER_MS / 3);
            let late = lit(PICK_SHIMMER_MS * 2 / 3);
            assert!(!early.is_empty() && early.len() < N, "{flavor:?}: a crest");
            assert!(early[0] < late[0], "{flavor:?}: left to right");
            assert!(lit(PICK_SHIMMER_MS + PICK_SHIMMER_REST_MS / 2).is_empty(), "{flavor:?}");
            let (fg, bg) = (t.rest.dim1, t.bg.unwrap());
            assert_eq!(t.link_ack(LINK_ACK_UP_MS, fg, bg).bg, Some(crest), "{flavor:?}: risen");
            assert_eq!(t.link_ack(LINK_ACK_MS, fg, bg), Style::default().fg(fg).bg(bg));
            assert_eq!(Theme::pick_recess(None), 1.0);
            assert_eq!(Theme::pick_recess(Some(LINK_ACK_HOLD_MS - 1)), 1.0);
            assert_eq!(Theme::pick_recess(Some(LINK_ACK_MS)), 0.0);
        }
        let mono = Theme::new(Flavor::Graphite, Profile::Mono);
        assert_eq!(mono.link_pick(300, N, 3), mono.selection(), "mono holds still");
    }

    /// T-794: a running pipeline's words shimmer — a crest crossing them
    /// right to left and back left to right (T-858), lifting `ink` toward
    /// `lift` and never past it, then a rest at `ink`. Grey on grey: no
    /// colour of its own. Mono holds still.
    #[test]
    fn a_running_pipelines_shimmer_crosses_slowly_then_rests() {
        const N: usize = 16;
        for flavor in Flavor::ALL {
            let t = Theme::new(flavor, Profile::TrueColor);
            let (ink, lift) = (t.rest.dim2, t.rest.base);
            let lit = |ms: u64| -> Vec<usize> {
                (0..N).filter(|&c| t.pr_shimmer(ms, N, c, ink, lift).fg != Some(ink)).collect()
            };
            assert!(lit(0).is_empty(), "{flavor:?}: the first frame lights nothing");
            assert_eq!(t.pr_shimmer(PR_SHIMMER_MS / 2, 15, 7, ink, lift).fg, Some(lift));
            let early = lit(PR_SHIMMER_MS / 3);
            let late = lit(PR_SHIMMER_MS * 2 / 3);
            assert!(!early.is_empty() && !late.is_empty(), "{flavor:?}: the crest is on");
            assert!(early.len() < N, "{flavor:?}: a crest, not the whole line");
            assert!(early[0] > late[0], "{flavor:?}: right to left first");
            assert!(lit(PR_SHIMMER_MS).is_empty(), "{flavor:?}: off the left edge");
            let back_early = lit(PR_SHIMMER_MS + PR_SHIMMER_MS / 3);
            let back_late = lit(PR_SHIMMER_MS + PR_SHIMMER_MS * 2 / 3);
            assert!(!back_early.is_empty(), "{flavor:?}: the crest comes back");
            assert!(back_early[0] < back_late[0], "{flavor:?}: then left to right");
            assert!(lit(2 * PR_SHIMMER_MS).is_empty(), "{flavor:?}: off the right edge");
            assert!(
                lit(2 * PR_SHIMMER_MS + PR_SHIMMER_REST_MS / 2).is_empty(),
                "{flavor:?}: rests"
            );
            for ms in (0..2 * PR_SHIMMER_MS).step_by(50) {
                for c in 0..N {
                    let fg = t.pr_shimmer(ms, N, c, ink, lift).fg.expect("an ink");
                    assert_ne!(fg, t.attn, "{flavor:?}: never the needs-you colour");
                    let selected = t.pr_shimmer(ms, N, c, t.sel.dim2, t.sel.base);
                    assert_ne!(selected.fg, Some(t.attn), "{flavor:?}: selected card");
                    if let (Color::Rgb(a, ..), Color::Rgb(i, ..), Color::Rgb(l, ..)) =
                        (fg, ink, lift)
                    {
                        assert!(a >= i.min(l) && a <= i.max(l), "{flavor:?}: between the two");
                    }
                }
            }
            let mono = Theme::new(flavor, Profile::Mono);
            for ms in (0..2 * PR_SHIMMER_MS).step_by(50) {
                let (still, next) = crate::frame_clock::collect(|| {
                    (0..N).all(|c| mono.pr_shimmer(ms, N, c, ink, lift).fg == Some(ink))
                });
                assert!(still);
                assert_eq!(next, None);
            }
        }
    }
}
