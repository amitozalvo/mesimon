//! Card and session glyphs (07 §4.2 owns the precedence; 06 §3.2/§4.2 own the
//! codepoints and registers). One aggregate glyph per card, never two;
//! `throttled` is deliberately absent from the card tier — it is a board
//! banner (M6), not a per-card flag (D14/D19).

use mesimon_core::board::{
    Confidence, ExitReason, Reason, SessionKind, SessionRecord, SessionState, StopReason,
};

/// Working-spinner frames. Braille dots on the unicode tier (one cell, Neutral
/// width), the classic bar on ascii. Cadence and frames are deliberately
/// hardcoded — configurability is deferred with the rest of the M6 polish.
const SPIN_UNICODE: &[char] = &['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
const SPIN_ASCII: &[char] = &['|', '/', '-', '\\'];

/// One spinner step per redraw-clock interval (see `App::spin_frame`).
pub(crate) const SPIN_STEP_MS: u64 = 100;

/// The working arc's frames on `tier`: the spinner's, and launching's slower.
fn spin_frames(tier: Tier) -> &'static [char] {
    if tier == Tier::Ascii {
        SPIN_ASCII
    } else {
        SPIN_UNICODE
    }
}

/// The frame of `frames` that `frame` shows, one step every `steps` redraw
/// ticks (`frame_clock::phase`, which asks for the frame of the next step).
pub(crate) fn cycle(frames: &[char], frame: usize, steps: usize) -> char {
    frames[crate::frame_clock::phase(frame, steps) % frames.len()]
}

/// Is `frame` in the lit half of a blink whose halves are `steps` redraw
/// ticks long (`frame_clock::phase`, which asks for the next half's frame)?
pub(crate) fn lit(frame: usize, steps: usize) -> bool {
    crate::frame_clock::phase(frame, steps).is_multiple_of(2)
}

/// Waiting frames: a TWO-dot braille pair walking the ring, against the
/// working spinner's three-dot arc — two thirds of the ink at a quarter of
/// the speed. An uncertain session is not working and must not read as if it
/// were; it must still read as something (a single dot vanishes at dim2 —
/// author 2026-08-31, "no glyph at all"). Ascii tier drops a pair down the
/// cell instead, avoiding `.` (the idle mark) so no frame ever impersonates
/// a settled state.
const WAIT_UNICODE: &[char] = &['⠉', '⠘', '⠰', '⠤', '⠆', '⠃'];
const WAIT_ASCII: &[char] = &['"', ':', ','];

/// Redraw ticks per SLOW step: 4 × `SPIN_STEP_MS` = 400 ms a frame, four
/// times slower than the spinner. Waiting is not progress and launching is
/// not yet progress; neither should do more than barely move (D19's motion
/// ban bends for the spinner — it must not bend twice at the same speed).
/// Waiting and launching share this one cadence deliberately: the board has
/// a fast register and a slow one, and a third speed would be a third thing
/// moving.
const SLOW_STEP_TICKS: usize = 4;

/// The peek's activity mark: a bullet that BLINKS rather than spins. The row
/// beside it already names the step, so a second spinner would be two things
/// moving at one speed — D19's motion ban bends for the working spinner, and
/// it must not bend twice at the same cadence. So this holds its shape and
/// only changes weight, on a beat ten times slower than the spinner.
pub(crate) fn pulse(tier: Tier) -> char {
    // U+25CF, outside the 0x2500–0x259F structure range the L1 law bans, and
    // full-size on purpose: the small bullet reads as punctuation.
    if tier == Tier::Ascii {
        '*'
    } else {
        '●'
    }
}

/// Redraw ticks per half-blink: 10 × `SPIN_STEP_MS` = a one-second on/off
/// beat, slow enough that a whole test render lands inside the lit half.
const PULSE_STEP_TICKS: usize = 10;

/// Is the pulse in its lit half on `frame`? The unlit half drops one dim
/// tier — never the terminal's blink attribute, which is unreliable and
/// which nothing else on the board uses.
pub(crate) fn pulse_lit(frame: usize) -> bool {
    lit(frame, PULSE_STEP_TICKS)
}

/// The animated working glyph for `frame` (any monotonically increasing
/// counter; wraps internally).
pub(crate) fn spinner(tier: Tier, frame: usize) -> char {
    cycle(spin_frames(tier), frame, 1)
}

/// The waiting glyph for `frame` (same redraw-clock counter the spinner
/// rides; the divisor is what makes it slower).
pub(crate) fn waiting(tier: Tier, frame: usize) -> char {
    let frames = if tier == Tier::Ascii { WAIT_ASCII } else { WAIT_UNICODE };
    cycle(frames, frame, SLOW_STEP_TICKS)
}

/// The launching glyph: the WORKING arc at the slow cadence. Spawning is not
/// a different thing from working — it is working that has not started yet —
/// so a different shape would overstate the difference. The slowness is the
/// whole message: the same arc, not turning over yet.
///
/// Deliberately NOT disjoint from the spinner, where `waiting` must be and
/// is: `Unknown` means the daemon has lost track, and a still frame of that
/// must never read as progress. Launching resolves into working within
/// seconds and both mean the same thing to the reader — the agent is going,
/// leave it alone.
pub(crate) fn launching(tier: Tier, frame: usize) -> char {
    cycle(spin_frames(tier), frame, SLOW_STEP_TICKS)
}

/// Background-parked frames: a TWO-dot braille bar turning through the
/// CENTRE of the cell — `—`, `/`, `\` — against `waiting`'s two-dot pair
/// hugging the rim and the spinner's three-dot arc. Same ink as `waiting` by
/// necessity: one dot was measured invisible at dim2 (author 2026-08-31, "no
/// glyph at all"), which is why that glyph carries two, and this one may not
/// carry three without claiming the spinner's "work in flight here".
///
/// Ascii cannot borrow the same idea: `| / - \` are the spinner's frames and
/// a turning bar spelled in them IS the spinner. `~` is throttled, `. : , "`
/// are idle and waiting. So the ascii tier breathes instead of turning — a
/// ring swelling and shrinking, on the same clock.
const BG_UNICODE: &[char] = &['⠒', '⠌', '⠡'];
const BG_ASCII: &[char] = &['o', 'O'];

/// The background-parked glyph: the turn ended, but a task the agent
/// backgrounded is still running, so the work is not finished and the pane
/// has stopped painting. It rides the SLOW cadence — `waiting`'s and
/// `launching`'s — because something genuinely is in flight, just not in this
/// pane; a still mark would say the board had gone quiet when it had not.
/// No third speed is added: the board keeps one fast register and one slow.
pub(crate) fn background(tier: Tier, frame: usize) -> char {
    let frames = if tier == Tier::Ascii { BG_ASCII } else { BG_UNICODE };
    cycle(frames, frame, SLOW_STEP_TICKS)
}

/// Compaction frames (T-894): the cell pressed down and let go — all six
/// dots, the lower four, the bottom pair, the lower four — on the SLOW
/// cadence. Claude Code is summarizing the conversation, and the agent is
/// not working, so the spinner would lie (the brief's own ask: slow, and
/// distinct from the working spinner); nor is the seat idle, which a still
/// mark would say, and said (T-894: "currently looks idle"). No frame is the
/// spinner's, which never draws a full cell or a lower square; the bottom
/// pair is one of `waiting`'s six for one beat, inside a press nothing else
/// on the board makes. Ascii presses the same way, `# % _`: `=` is the plan
/// mark, `-` archived, `~` throttled, and the rest are taken above.
const COMPACT_UNICODE: &[char] = &['⠿', '⠶', '⠤', '⠶'];
const COMPACT_ASCII: &[char] = &['#', '%', '_', '%'];

/// The compacting glyph for `frame` — see `COMPACT_UNICODE`. A compaction
/// is something in flight that is not the agent's work, so it rides the
/// slow register with `launching` and `background`: one fast speed on the
/// board, one slow, and no third.
pub(crate) fn compacting(tier: Tier, frame: usize) -> char {
    let frames = if tier == Tier::Ascii { COMPACT_ASCII } else { COMPACT_UNICODE };
    cycle(frames, frame, SLOW_STEP_TICKS)
}

/// The activity row's words while a seat compacts (T-894), on the card and
/// the ticket page both: one spelling of one fact, short enough for a card
/// on a four-column board at 100 cells, where a longer row was cut mid-word.
pub(crate) const COMPACTING_WORDS: &str = "compacting context";

/// Whether this seat shows its compaction window (T-894). Attention and
/// failure take precedence, and the window requires a pane.
pub(crate) fn is_compacting(rec: &SessionRecord) -> bool {
    rec.compacting
        && rec.state.has_pane()
        && !matches!(rec.state, SessionState::RequiresAction { .. } | SessionState::Failed { .. })
}

/// Owed frames (2026-09-04): mesimon will act on this ticket on its own
/// clock — a queued ask waiting for its checkout to go quiet, a merge or a
/// rebase ask the train will make when the board does. A TWO-dot pair on
/// the HALF-diagonals (`⠑ ⠢ ⠔ ⠊`: dots 1+5, 2+6, 3+5, 2+4), the six pairs the
/// spinner's arcs, `waiting`'s rim pairs and `background`'s centre bar all
/// leave unused, so no frame of it can impersonate any of them. Two dots for
/// the reason `waiting` has two: one is invisible at dim2. It rides the SLOW
/// cadence — nothing is happening here yet, and the board keeps one fast
/// register and one slow; a third speed would be a third thing moving. Ascii
/// alternates parentheses: a bracket says "held", and `( )` sit in no other
/// table. Grey, never the accent: the user owes nothing, mesimon does.
const QUEUED_UNICODE: &[char] = &['⠑', '⠢', '⠔', '⠊'];
const QUEUED_ASCII: &[char] = &['(', ')'];

/// The owed glyph for `frame` — see `QUEUED_UNICODE`.
pub(crate) fn queued(tier: Tier, frame: usize) -> char {
    let frames = if tier == Tier::Ascii { QUEUED_ASCII } else { QUEUED_UNICODE };
    cycle(frames, frame, SLOW_STEP_TICKS)
}

/// Lay the owed mark over a card's session glyph. It replaces NOTHING that
/// moves or shouts: a working spinner, a launching arc, a parked bar and a
/// waiting pair all say something truer about the card right now, and the
/// accent and the error mark outrank everything. It takes the STILL marks —
/// done, idle, asleep, interrupted — and an empty slot, which is where a
/// ticket waiting on somebody else's turn sits.
pub(crate) fn queued_over(
    glyph: Option<(char, Register)>,
    tier: Tier,
    frame: usize,
) -> Option<(char, Register)> {
    let owed = || Some((queued(tier, frame), Register::Grey));
    match glyph {
        None => owed(),
        Some((_, Register::Attn | Register::Err)) => glyph,
        Some((g, _)) if is_still_mark(g, tier) => owed(),
        Some(_) => glyph,
    }
}

/// The marks that do not move: done (seen or not), idle, asleep, interrupted.
fn is_still_mark(g: char, tier: Tier) -> bool {
    if tier == Tier::Ascii {
        matches!(g, '+' | '.' | 'z' | ';')
    } else {
        matches!(g, '✓' | '✔' | '◦' | 'z' | '⊘')
    }
}

/// The plan-review mark: stacked lines read as a list of steps (U+2261
/// IDENTICAL TO — same Ambiguous-width class as the ✓ we already ship).
/// NOT U+2630 TRIGRAM FOR HEAVEN: Unicode 16 reclassified the trigrams
/// Neutral→Wide, so terminals with current tables render ☰ two cells while
/// unicode-width 0.2.0 (ours AND ratatui's) says one — every line after the
/// glyph shifts on screen and the diff cursor desyncs, leaving stale cells.
/// Rides the same attention register as `!` — the reason differs, the
/// urgency does not.
fn plan_mark(tier: Tier) -> char {
    if tier == Tier::Ascii {
        '='
    } else {
        '≡'
    }
}

/// The interrupted mark: the user pressed Esc on a turn and the agent sits
/// with the prompt handed back. Not done (no `✓`), not working, not lost
/// (`waiting` is for a state we cannot see) and not the plain `◦` of a
/// session nobody has asked anything yet. Before this the card carried NO
/// glyph for it — identical to a ticket nobody had ever opened (author
/// 2026-09-04: "it looks like no session exists there"). `⊘` U+2298
/// CIRCLED DIVISION SLASH: the halt sign — the one shape whose meaning
/// survives at one cell and at the grey register, and which collides with
/// none of `✓` done, `x` failed, `z` asleep, `◦` idle. EAW=Neutral, Emoji=No,
/// Mathematical Operators (every Menlo-family face). The intuitive marks are
/// all barred by the width law: `⏸`/`⏹` are emoji-presentation codepoints
/// and `‖`/`■` are Ambiguous, any of which can paint two cells. `¦` BROKEN
/// BAR shipped for an hour and was too thin to read (author: "doesn't read
/// nicely"). ASCII `;`, a sentence stopped short: `|` is a spinner frame,
/// `.` the idle mark, `-` archived, `"`/`:`/`,` the waiting frames.
pub(crate) fn interrupted(tier: Tier) -> char {
    if tier == Tier::Ascii {
        ';'
    } else {
        '⊘'
    }
}

/// The idle mark (06 §4.2): `◦` U+25E6, a small ring with nothing inside —
/// an agent up and at its prompt. ASCII `.`, §4.1's own fallback.
pub(crate) fn idle_mark(tier: Tier) -> char {
    if tier == Tier::Ascii {
        '.'
    } else {
        '◦'
    }
}

/// A hand that came down (T-888): `¡` U+00A1, the needs-you `!` turned
/// over, on the hand row while the lowered words stay. ASCII `i`, the same
/// stroke with its dot on top.
pub(crate) fn lowered_mark(tier: Tier) -> char {
    if tier == Tier::Ascii {
        'i'
    } else {
        '¡'
    }
}

/// The suggestion mark. NOT a chevron: `›` reads as "you are here" — every
/// terminal prompt has trained that — and a suggestion is the opposite, an
/// offer you have not taken. NOT `◊` either: a full-height diamond outline is
/// louder than the offer it introduces (author 2026-08-31, "a bit big"). `◦`
/// U+25E6 is a small mid-height ring, directionless, EAW=N, and 06 §4.1 scores
/// it 6/7 present.
///
/// It is 06 §4.2's `idle` mark reused, deliberately: that glyph
/// lives on cards, this one lives in the chrome, and the two never share a
/// region — no row ever shows both. The ASCII tier falls back to `*` rather
/// than §4.1's `.`, which is too faint to read as a mark of its own.
///
/// It appears in exactly two places, and that is the point: on the header's
/// suggestion chip and on the Esc-menu rows that chip stands in front of.
pub(crate) fn suggest_mark(tier: Tier) -> char {
    if tier == Tier::Ascii {
        '*'
    } else {
        '◦'
    }
}

/// The breadcrumb separator (T-348). `›` U+203A is EAW=N — one cell,
/// outside the banned box range — and sits in every monospace font; the
/// bare `>` it replaced read as an operator, not a path step. The ascii
/// tier keeps `>`, and the daemon's tmux status line spells the unicode
/// form directly (it is theme-blind, so it has no tier to ask).
pub(crate) fn crumb(tier: Tier) -> &'static str {
    if tier == Tier::Ascii {
        ">"
    } else {
        "›"
    }
}

/// Equal-width wake glyphs keep the header still as the hold changes.
/// The preference controls visibility; the crescent means enabled but idle.
pub(crate) fn awake_label(tier: Tier, held: bool) -> &'static str {
    match (tier == Tier::Ascii, held) {
        (false, true) => "☕️",  // VS16 explicitly requests emoji presentation.
        (false, false) => "☾ ", // Pad the text crescent to the emoji's two cells.
        (true, true) => "@",
        (true, false) => "z",
    }
}

/// A running pipeline's frames (T-747): a quarter-circle clock hand
/// sweeping clockwise, `◴ ◷ ◶ ◵` (U+25F4–25F7, East Asian Neutral, one
/// cell). Ascii points the hand the same way round, `' > v <`: `^` is the
/// deployed mark, so the up frame is the tick at the top of the cell.
const PIPE_UNICODE: &[char] = &['◴', '◷', '◶', '◵'];
const PIPE_ASCII: &[char] = &['\'', '>', 'v', '<'];

/// Redraw ticks per sweep step: 10 × `SPIN_STEP_MS` = one second a frame,
/// the slowest motion on the board. A pipeline is not the agent working and
/// must not move at the agent's speed — D19's motion ban bends for the
/// working spinner, and it must not bend twice at one cadence — nor at the
/// slow register's, which says a session is in flight. A clock hand says
/// "in progress somewhere else" and nothing more.
const PIPE_STEP_TICKS: usize = 10;

/// A pull request's one glyph (T-739), from its state word and its
/// pipeline word as the snapshot spells them, and the redraw clock's frame
/// for the sweep: a failed pipeline is the loudest and wears the err
/// register, as `⎇!` does; an open PR whose pipeline passed is a person's
/// turn (review, the merge button) and wears the calm register `⎇↑` offers
/// a merge in, and one waiting on a manual job is a target in the same
/// register (T-747) — a person must press it; a running one sweeps, grey; a
/// merged one is grey, and one deployed somewhere is the filled diamond. A
/// merged PR's merge-commit pipeline that is running or waiting moves the
/// mark the same way until it settles (T-758), deployed or not (T-781): a
/// board with deploy columns deploys to staging and then waits on the
/// manual production job, and that wait is the one thing to press. A PR
/// closed unmerged is the struck ring `⊘`, grey whatever its pipeline was
/// (T-797): the team set it aside, and nothing about it is anyone's turn.
/// Everything else — open with no pipeline, or one the forge did not name —
/// is the hollow ring. One cell on both tiers.
pub(crate) fn pr_mark(
    tier: Tier,
    state: &str,
    pipeline: &str,
    deployed: bool,
    frame: usize,
) -> (char, Register) {
    let ascii = tier == Tier::Ascii;
    match (state, pipeline) {
        ("closed", _) => (if ascii { '-' } else { '⊘' }, Register::Grey),
        (_, "failed") => (if ascii { 'x' } else { '✗' }, Register::Err),
        (_, "waiting") => (if ascii { '@' } else { '◎' }, Register::Calm),
        (_, "running") => {
            let frames = if ascii { PIPE_ASCII } else { PIPE_UNICODE };
            (cycle(frames, frame, PIPE_STEP_TICKS), Register::Grey)
        }
        ("merged", _) if deployed => (if ascii { '^' } else { '◆' }, Register::Grey),
        ("merged", _) => (if ascii { '*' } else { '●' }, Register::Grey),
        (_, "passed") => (if ascii { 'O' } else { '◉' }, Register::Calm),
        _ => (if ascii { 'o' } else { '◯' }, Register::Grey),
    }
}

/// The branch glyph `⎇` U+2387 and the two arrows the board's own checkout
/// (the header, T-124) and a ticket's worktree (the card's `⎇↑`/`⎇↓`) share.
/// One home so the two surfaces cannot drift: `↑` is "ahead, push/merge
/// due" and `↓` is "behind, pull/rebase due" wherever they appear. `↑`
/// U+2191 / `↓` U+2193 are EAW=N, one cell, outside the banned box range;
/// the ASCII tier reads `& ^ v`.
pub(crate) fn branch_mark(tier: Tier) -> char {
    if tier == Tier::Ascii {
        '&'
    } else {
        '⎇'
    }
}

/// The column header's one optional mark (T-117): this column DOES
/// something to a ticket — moves it on an edge, starts a claude, reaches
/// the merge train. `→` U+2192, one cell, outside the banned box range,
/// drawn in the header's quiet register and dropped first when the row is
/// tight; the ASCII tier reads `>`.
pub(crate) fn auto_mark(tier: Tier) -> char {
    if tier == Tier::Ascii {
        '>'
    } else {
        '→'
    }
}

pub(crate) fn ahead_mark(tier: Tier) -> char {
    if tier == Tier::Ascii {
        '^'
    } else {
        '↑'
    }
}

pub(crate) fn behind_mark(tier: Tier) -> char {
    if tier == Tier::Ascii {
        'v'
    } else {
        '↓'
    }
}

/// What a scrolled list leaves out, as a board column and the notes rail
/// say it: `↑ 3 above`, `↓ 2 below`.
pub(crate) fn overflow_cue(tier: Tier, count: usize, up: bool) -> String {
    let (arrow, word) = if up { (ahead_mark(tier), "above") } else { (behind_mark(tier), "below") };
    format!("{arrow} {count} {word}")
}

/// A branch whose work has landed: the thin check `✓` U+2713 the card's
/// worktree mark has always worn, and the ticket page's per-leg clause
/// since T-368; the ASCII tier reads `+`.
pub(crate) fn merged_mark(tier: Tier) -> char {
    if tier == Tier::Ascii {
        '+'
    } else {
        '✓'
    }
}

/// The done mark while its reply is UNREAD (T-173): `✔` U+2714, the heavy
/// check, against the thin `✓` U+2713 `card_glyph` gives a finished agent
/// once the cursor has been on the card. Same idea, thicker stroke — the
/// unread state is the same state, louder. EAW=N and one cell in
/// `unicode-width`; it does carry the Emoji property (text-default
/// presentation), which 07 §18 rule 2 refuses on principle — a terminal
/// that prefers emoji presentation draws it two cells wide and in colour.
/// The author chose it on iTerm2, where it is a narrow text glyph, over the
/// safer bold-`✓` (author 2026-09-04); if it misbehaves somewhere, that is
/// the fallback, and this is the one function to change. The ASCII tier
/// has no thicker `+`, so there the colour step alone says unread.
pub(crate) fn done_unread(tier: Tier) -> char {
    if tier == Tier::Ascii {
        '+'
    } else {
        '✔'
    }
}

/// Which colour family a glyph rides (06 §2.1: exactly three chromatic tokens;
/// everything else is the grey ramp).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Register {
    /// The one saturated colour — needs-you, persistent (L2/L3).
    Attn,
    /// Errored — never the accent.
    Err,
    /// Done-UNSEEN: `card.rs` demotes it to `Grey` once the cursor has been
    /// on the card for the reply it stands for (T-173, `App::spoke`). The
    /// rail keeps it calm — the ticket page is the looking.
    Calm,
    Grey,
    /// Parked — no process, nothing to watch. `dim3`, the de-emphasis floor
    /// (06 §4.2 specifies the sleeping mark there), one step under `Grey`:
    /// on `Grey` the `z` sat as loud as the idle ring and the working
    /// spinner beside it, while the card's own bar had already faded to
    /// its neutral resting level (`tags::bar_spans`). The glyph is the one element
    /// on a parked card that was not walking the ladder, and that — not the
    /// letter — is what read as low effort (author 2026-09-02). The letter
    /// stays: `⏾` U+23FE is present in 2 of 06 §4.1's seven faces and `☾`
    /// U+263E in 3, both under the `⚑` the doc rejected at 3/7.
    Dormant,
}

/// Glyph tier: unicode is the default; ascii is forced under mono terminals
/// (06 §4.2 — `auto ≡ unicode`, nerd never auto-selected).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tier {
    Unicode,
    Ascii,
}

/// The crown (T-411): `♛` U+265B, BLACK CHESS QUEEN — East Asian Width N,
/// one cell, in the Miscellaneous Symbols block every §4.1 font carries —
/// and `K` where the tier is ASCII. The one card on the board that wears it
/// is the coordinator's.
pub(crate) fn crown(tier: Tier) -> &'static str {
    match tier {
        Tier::Unicode => "♛",
        Tier::Ascii => "K",
    }
}

/// A ticket whose notes lead somewhere (T-1132): `↗` U+2197 NORTH EAST
/// ARROW, on the open card's key row, before `^k` in the board's footer and
/// in the links dialog's title. East Asian Width A, one cell where the
/// board already draws `→` and `↑`; the ASCII tier reads `@`.
pub(crate) fn links_mark(tier: Tier) -> &'static str {
    match tier {
        Tier::Unicode => "↗",
        Tier::Ascii => "@",
    }
}

/// The bolt before a linked board's lit word in the header (T-733): `↯`
/// U+21AF DOWNWARDS ZIGZAG ARROW, East Asian Width N — one cell, where the
/// high-voltage sign is an emoji and two.
pub(crate) fn bolt(tier: Tier) -> &'static str {
    match tier {
        Tier::Unicode => "↯",
        Tier::Ascii => "~",
    }
}

/// A held Stop has the existing background-parked presentation. The
/// underlying Running state still keeps the daemon's work gates closed.
pub(crate) fn display_state(rec: &SessionRecord) -> &SessionState {
    if rec.hook_wait.is_some() && rec.state.has_pane() {
        &SessionState::Idle { stop_reason: StopReason::Monitoring }
    } else {
        &rec.state
    }
}

/// Does this session's `Running` mean work is in flight? An agent's does. A
/// shell has no hook stream, so the daemon pins it at `Running` for the
/// whole life of its pane (D15: "a live pane is all running means") — that
/// is liveness, not activity, and the working spinner on it told the board
/// a shell sitting at its prompt was busy (dogfood 2026-09-01). What a shell
/// HAS is a foreground (T-366): the daemon reads `#{pane_current_command}`
/// off its pane, and a `cargo build` in it is something actually moving —
/// the one thing D19's motion ban bends for.
///
/// An agent's foreground is the `!` command a person runs in Claude's own
/// composer (T-707): bash mode fires no hook, so the record stays `Idle`
/// while a long `cargo test` runs under it — the foreground is what says it
/// is busy, and it spins exactly as a shell's does.
pub(crate) fn is_working(rec: &SessionRecord) -> bool {
    if rec.hook_wait.is_some() {
        return false;
    }
    match rec.kind {
        SessionKind::Bash => rec.state == SessionState::Running && rec.foreground.is_some(),
        _ => {
            rec.kind.is_agent()
                && (matches!(
                    rec.state,
                    SessionState::Running
                        | SessionState::Idle { stop_reason: StopReason::Background }
                ) || (rec.state.has_pane() && rec.foreground.is_some()))
        }
    }
}

/// The `!` command an idle agent's pane is running (T-707), as the person
/// typed it (T-1106): the daemon fills `foreground` on an idle Claude record
/// only for that, and a shell's foreground rides a `Running` state instead.
pub(crate) fn bash_mode_command(rec: &SessionRecord) -> Option<&str> {
    let idle = matches!(rec.state, SessionState::Idle { .. });
    (rec.kind.is_agent() && idle && rec.state.has_pane()).then_some(rec.foreground.as_deref())?
}

/// Is this session still in its launch window — the pane opening, or the
/// composed prompt typed and not yet accepted?
///
/// `Spawning` is only the first half of it. Shift+Enter's Enter is DEFERRED
/// to the `SessionStart` frame (paste detection swallows one sent with the
/// text), and that same frame moves the record to `Idle{Unknown}` — a state
/// that then carried no glyph, because an idle agent is one waiting for you
/// (it wears the still idle ring since T-546, `is_ready`). So the card went
/// dark for the ~500 ms between the session starting and `UserPromptSubmit`
/// acking the prompt, mid-launch (dogfood 2026-09-01).
/// `pending_submit` is precisely what says that wait is OURS: the daemon is
/// still pressing Enter on a 500 ms cadence and the turn has not begun.
///
/// It mirrors the daemon's own `pressable` predicate (server.rs
/// `settle_owed`) — the launch mark is shown exactly while the
/// daemon still expects the prompt to land — minus its `Running` arm, which
/// the spinner outranks here: once work is in flight the fast arc is the
/// truthful one. A stale flag cannot strand the mark: the daemon clears it on
/// the ack, on giving up, and on any state where the pane stopped being
/// pressable, and no state outside these two ever consults it.
pub(crate) fn is_launching(rec: &SessionRecord) -> bool {
    if rec.hook_wait.is_some() {
        return false;
    }
    match &rec.state {
        SessionState::Spawning => true,
        // `EndTurn` is a turn that FINISHED, which is only reachable through
        // the ack that clears the flag — so it never rides this path live,
        // and a record reloaded holding a stale one keeps `done`, which is
        // both the truer word and the one the card already preferred.
        SessionState::Idle { stop_reason } => {
            rec.pending_submit && !matches!(stop_reason, StopReason::EndTurn)
        }
        _ => false,
    }
}

/// Is this an agent up at its prompt that no turn has ended on — woken, or
/// started with nothing asked (T-546)? That is the `Idle{Unknown}` a
/// `SessionStart` lands in. A composed launch's owed Enter is the launch
/// window's (`is_launching`), and a shell is never one: its pane is alive
/// from spawn to death and has no turns.
pub(crate) fn is_ready(rec: &SessionRecord) -> bool {
    rec.kind.is_agent()
        && rec.state == (SessionState::Idle { stop_reason: StopReason::Unknown })
        && !is_launching(rec)
}

/// The mark helper `rec` wears on a closed card (T-2034), None while it is
/// quiet: it needs someone (`asks`: a hand of its own is up), it failed, or
/// it is at work. Finished, parked and idle say nothing there.
pub(crate) fn helper_mark(
    rec: &SessionRecord,
    asks: bool,
    tier: Tier,
    spin: usize,
) -> Option<(char, Register)> {
    let waits = matches!(rec.confidence, Confidence::High | Confidence::Medium)
        && matches!(display_state(rec), SessionState::RequiresAction { .. });
    if waits && !asks {
        return Some(match display_state(rec) {
            SessionState::RequiresAction { reason: Reason::Plan } => {
                (plan_mark(tier), Register::Attn)
            }
            _ => ('!', Register::Attn),
        });
    }
    if asks || rec.unsent_words().is_some() || (rec.tasks_need_you && rec.state.on_tasks()) {
        return Some(('!', Register::Attn));
    }
    if rec.resume_failure().is_some()
        || matches!(
            rec.state,
            SessionState::Failed { .. } | SessionState::Exited { reason: ExitReason::Crashed }
        )
    {
        return Some(('x', Register::Err));
    }
    (is_compacting(rec) || is_working(rec) || is_launching(rec))
        .then(|| session_glyph(rec, tier, spin))
}

/// The card's aggregate state glyph, or None when nothing is abnormal —
/// a normal card starts its title at T[0] (07 §4.1).
///
/// Precedence (07 §4.2, D34.9 removes unclaimed, no dependency model yet):
/// requires_action > failed/exited{!=0} > idle{end_turn} unseen > running >
/// launching (`is_launching`) > background > interrupted > ready
/// (`is_ready`) > sleeping (all sessions) > unknown. Running is a deviation from
/// 07 §4.1's "normal card has no glyph": the ticking age alone read as
/// ambiguous, so a working card carries the grey spinner (author 2026-08-30),
/// and spawning followed it for the same reason one press later. `spin` is
/// the redraw-clock frame; it matters for the working, launching and waiting
/// glyphs.
pub(crate) fn card_glyph(
    sessions: &[&SessionRecord],
    terminal_busy: bool,
    tier: Tier,
    spin: usize,
) -> Option<(char, Register)> {
    if sessions.is_empty() {
        // The ticket's `!` terminal (T-366) is no session, but a
        // command running in it is work on the ticket, at the spinner's
        // own rank: below anything an agent has to say, above a parked one.
        return terminal_busy.then(|| (spinner(tier, spin), Register::Grey));
    }
    let usable =
        |s: &&&SessionRecord| matches!(s.confidence, Confidence::High | Confidence::Medium);
    // Plan approval gets its own mark, but only when it is the whole story —
    // any other pending reason (permission ranks above plan) keeps the bang.
    let mut has_attn = false;
    let mut all_plan = true;
    for s in sessions.iter().filter(usable) {
        if let SessionState::RequiresAction { reason } = display_state(s) {
            has_attn = true;
            all_plan &= matches!(reason, Reason::Plan);
        }
    }
    if has_attn {
        return Some((if all_plan { plan_mark(tier) } else { '!' }, Register::Attn));
    }
    // Past needs-you the mark is the ticket's own agent's (T-2034): what a
    // helper is at is its own row's (`helper_mark`).
    let own: Vec<&SessionRecord>;
    let sessions = if sessions.iter().any(|s| s.role.is_some()) {
        own = sessions.iter().copied().filter(|s| s.role.is_none()).collect();
        if own.is_empty() {
            return terminal_busy.then(|| (spinner(tier, spin), Register::Grey));
        }
        &own[..]
    } else {
        sessions
    };
    if sessions.iter().any(|s| {
        matches!(
            s.state,
            SessionState::Failed { .. } | SessionState::Exited { reason: ExitReason::Crashed }
        )
    }) {
        return Some(('x', Register::Err));
    }
    // A compaction in flight (T-894) is what the seat is doing NOW, and it
    // outranks the done mark and the spinner both: the ✓ said the turn was
    // over and a quiet compaction began there (T-728), the spinner says the
    // agent is working and it is not. Under needs-you and the error mark,
    // which outrank everything. The ✓ comes back when the window closes.
    if sessions.iter().any(|s| is_compacting(s)) {
        return Some((compacting(tier, spin), Register::Grey));
    }
    // A finished agent outranks a shell's work — but not its own: an idle
    // Claude running a `!` command (T-707) is busy, and the card spins.
    if sessions.iter().any(|s| {
        matches!(s.state, SessionState::Idle { stop_reason: StopReason::EndTurn }) && !is_working(s)
    }) {
        return Some((if tier == Tier::Ascii { '+' } else { '✓' }, Register::Calm));
    }
    if terminal_busy || sessions.iter().any(|s| is_working(s)) {
        return Some((spinner(tier, spin), Register::Grey));
    }
    // Spawning is the launch window, and until Shift+Enter nobody watched it:
    // every other spawn hands the focus straight to the pane, so the card had
    // nothing to say and 07 §4.1's "a normal card has no glyph" cost nothing.
    // The composer's Shift+Enter stays on the board on purpose — the card IS
    // how the user watches the work land — and for the seconds between the
    // press and the first hook the card was a title with no sign of life
    // (author 2026-09-01). It is the slow arc, never the spinner: nothing is
    // in flight yet.
    if sessions.iter().any(|s| is_launching(s)) {
        return Some((launching(tier, spin), Register::Grey));
    }
    // Parked on a backgrounded task: not working, not done, and not waiting on
    // the user. Before this the card fell through every arm and carried NO
    // glyph — identical to a ticket nobody had ever opened — for as long as
    // the task ran (dogfood 2026-09-01, T-128: two minutes on a build-poll).
    // Under the spinner deliberately: if any session on the ticket is really
    // working, that is the louder and truer thing to say.
    if sessions.iter().any(|s| {
        matches!(display_state(s), SessionState::Idle { stop_reason: StopReason::Monitoring })
    }) {
        return Some((background(tier, spin), Register::Grey));
    }
    // Interrupted by the user: a known fact, so above `waiting` (which says
    // we lost track) and under everything in flight or finished.
    if sessions
        .iter()
        .any(|s| matches!(s.state, SessionState::Idle { stop_reason: StopReason::Interrupted }))
    {
        return Some((interrupted(tier), Register::Grey));
    }
    // An agent up and at its prompt that no turn has ended on: woken, or
    // started with nothing asked. The card carried NO glyph for it — the
    // `z` went and nothing came — identical to a ticket nobody had ever
    // opened (T-546). It wears the idle ring the rail already gives it.
    // Agents only: a shell's quiet pane says nothing about the ticket.
    if sessions.iter().any(|s| is_ready(s)) {
        return Some((idle_mark(tier), Register::Grey));
    }
    if sessions.iter().all(|s| matches!(s.state, SessionState::Sleeping)) {
        return Some(('z', Register::Dormant));
    }
    if sessions.iter().any(|s| matches!(s.state, SessionState::Unknown { .. })) {
        return Some((waiting(tier, spin), Register::Grey));
    }
    None
}

/// Per-session liveness glyph (06 §3.2) — the meta-strip dots, the accordion
/// rows, and the ticket-screen rail. Never blended with the card glyph (D28).
/// `spin` animates the working and waiting glyphs, exactly as on the card.
pub(crate) fn session_glyph(rec: &SessionRecord, tier: Tier, spin: usize) -> (char, Register) {
    let ascii = tier == Tier::Ascii;
    if rec.hook_wait.is_some() && rec.state.has_pane() {
        return (background(tier, spin), Register::Grey);
    }
    // A compaction in flight (T-894) wears its own slow mark below
    // attention and failure, exactly as the card does.
    if is_compacting(rec) {
        return (compacting(tier, spin), Register::Grey);
    }
    // A live shell is quiet, not working (`is_working`): it wears the idle
    // mark for as long as its pane lives, because pane death is the only
    // shell event there is.
    if rec.state == SessionState::Running && !is_working(rec) {
        return (idle_mark(tier), Register::Grey);
    }
    // The launch window, which outlives `Spawning`: the composed prompt is
    // typed but not yet accepted, so this `Idle` is not a settled state.
    if is_launching(rec) {
        return (launching(tier, spin), Register::Grey);
    }
    // An idle agent with a foreground is running a `!` command (T-707): the
    // state says the turn ended, the pane's children say it is busy.
    if matches!(rec.state, SessionState::Idle { .. }) && is_working(rec) {
        return (spinner(tier, spin), Register::Grey);
    }
    match display_state(rec) {
        SessionState::Spawning => (launching(tier, spin), Register::Grey),
        SessionState::Running => (spinner(tier, spin), Register::Grey),
        SessionState::RequiresAction { reason: Reason::Plan } => (plan_mark(tier), Register::Attn),
        SessionState::RequiresAction { .. } => ('!', Register::Attn),
        SessionState::Idle { stop_reason: StopReason::EndTurn } => {
            (if ascii { '+' } else { '✓' }, Register::Calm)
        }
        SessionState::Idle { stop_reason: StopReason::Background } => {
            (spinner(tier, spin), Register::Grey)
        }
        SessionState::Idle { stop_reason: StopReason::Monitoring } => {
            (background(tier, spin), Register::Grey)
        }
        SessionState::Idle { stop_reason: StopReason::Interrupted } => {
            (interrupted(tier), Register::Grey)
        }
        SessionState::Idle { .. } => (idle_mark(tier), Register::Grey),
        SessionState::Sleeping => ('z', Register::Dormant),
        SessionState::Exited { reason: ExitReason::Crashed } => ('x', Register::Err),
        SessionState::Exited { .. } => (if ascii { '+' } else { '✓' }, Register::Grey),
        SessionState::Failed { .. } => ('x', Register::Err),
        SessionState::Throttled => ('~', Register::Grey),
        SessionState::Unknown { .. } => (waiting(tier, spin), Register::Grey),
    }
}

/// The session-kind mark: `✻` is the mark Claude Code itself uses (U+273B,
/// Emoji=No, Neutral width — one cell), `>` for Codex, `$` for a shell, `ᐱ`
/// for agy (U+1431, Neutral width; the person's pick, T-1234: an arch, like
/// Antigravity's own). Ascii tier spells Claude's mark `*` and agy's `^`;
/// all marks remain one cell.
pub(crate) fn kind_mark(kind: mesimon_core::board::SessionKind, tier: Tier) -> char {
    use mesimon_core::board::SessionKind;
    match (kind, tier) {
        (SessionKind::Claude, Tier::Unicode) => '✻',
        (SessionKind::Claude, Tier::Ascii) => '*',
        (SessionKind::Bash, _) => '$',
        (SessionKind::Codex, _) => '>',
        (SessionKind::Agy, Tier::Unicode) => 'ᐱ',
        (SessionKind::Agy, Tier::Ascii) => '^',
    }
}

/// A note row's mark on the ticket rail: three lines of text, and its
/// ASCII spelling.
pub(crate) fn note_mark(tier: Tier) -> char {
    match tier {
        Tier::Unicode => '≡',
        Tier::Ascii => '=',
    }
}

/// A rail note's mark by what it opens (T-1410): an arrow out for a page
/// an agent published, a page of lines for an agy artifact file, the plain
/// note's three lines otherwise (a target the board does not accept too).
pub(crate) fn note_mark_of(meta: &mesimon_core::board::NoteMeta, tier: Tier) -> char {
    let opens = meta.artifact.as_ref().map(|a| &a.opens);
    match (opens, tier) {
        (Some(o), Tier::Unicode) if o.page().is_some() => '↗',
        (Some(o), Tier::Ascii) if o.page().is_some() => '*',
        (Some(o), Tier::Unicode) if o.agy_file().is_some() => '▤',
        (Some(o), Tier::Ascii) if o.agy_file().is_some() => '#',
        _ => note_mark(tier),
    }
}

/// The search picker's prompt lead (T-349): the one cell that says "type
/// here". `>` is the ASCII spelling, and it is also what telescope's own
/// prompt draws on a terminal without the angle quote.
///
/// It spells the same two characters as [`crumb`] and is deliberately NOT
/// that function. They are two roles that happen to agree today — a step in
/// a path against a place to type — and each has to be able to move without
/// dragging the other: `>` for a breadcrumb would not make the prompt an
/// operator, and `❯` for the prompt would not make a breadcrumb one. Every
/// mark in this module is named for its role for exactly that reason.
pub(crate) fn prompt_mark(tier: Tier) -> char {
    match tier {
        Tier::Unicode => '\u{203A}',
        Tier::Ascii => '>',
    }
}

/// The record's state word: `state_word`'s, except while a compaction is in
/// flight (T-894) — a fact about the seat the state does not carry, said in
/// the state's own slot so the page keeps one vocabulary.
pub(crate) fn record_word(rec: &SessionRecord) -> &'static str {
    if is_compacting(rec) {
        "compacting"
    } else {
        state_word(display_state(rec))
    }
}

/// The session's lowercase state word for the ticket rail (06 §3.2/§3.3:
/// UPPERCASE ⟺ a human is required — those come from `reason_word`).
pub(crate) fn state_word(state: &SessionState) -> &'static str {
    match state {
        SessionState::Spawning => "spawning",
        SessionState::Running => "working",
        SessionState::RequiresAction { .. } => "NEEDS YOU",
        SessionState::Idle { stop_reason: StopReason::EndTurn } => "done",
        // Lowercase: nothing is required of the user. The turn is paused on
        // work the agent started, and it will resume itself.
        SessionState::Idle { stop_reason: StopReason::Background } => "working",
        SessionState::Idle { stop_reason: StopReason::Monitoring } => "monitoring",
        // Lowercase too: the user stopped it and knows; the next prompt is
        // theirs to write when they choose.
        SessionState::Idle { stop_reason: StopReason::Interrupted } => "interrupted",
        SessionState::Idle { .. } => "idle",
        SessionState::Sleeping => "sleeping",
        // A deliberate kill is not a failure — the corpse stays resumable.
        SessionState::Exited { reason: ExitReason::Killed } => "killed",
        SessionState::Exited { reason: ExitReason::Crashed } => "FAILED",
        SessionState::Exited { .. } => "exited",
        SessionState::Failed { .. } => "FAILED",
        SessionState::Throttled => "throttled",
        SessionState::Unknown { .. } => "unavailable",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// T-1234: agy's mark is one cell in both tiers, and plain ASCII where
    /// the terminal draws only that.
    #[test]
    fn agys_mark_is_one_cell_and_ascii_where_asked() {
        use unicode_width::UnicodeWidthChar;
        let kind = mesimon_core::board::SessionKind::Agy;
        assert_eq!(kind_mark(kind, Tier::Unicode), '\u{1431}');
        assert_eq!(kind_mark(kind, Tier::Ascii), '^');
        for tier in [Tier::Ascii, Tier::Unicode] {
            let mark = kind_mark(kind, tier);
            assert_eq!(mark.width(), Some(1));
            assert_eq!(mark.width_cjk(), Some(1), "no ambiguous width");
        }
    }

    #[test]
    fn codex_mark_and_activity_obey_common_geometry() {
        for tier in [Tier::Ascii, Tier::Unicode] {
            assert_eq!(kind_mark(mesimon_core::board::SessionKind::Codex, tier), '>');
        }
        let mut rec = SessionRecord::new(
            uuid::Uuid::nil(),
            mesimon_core::board::SessionKind::Codex,
            ulid::Ulid::nil(),
            Vec::new(),
            "/repo".into(),
            SessionState::Running,
        );
        assert!(is_working(&rec));
        rec.kind = mesimon_core::board::SessionKind::Bash;
        assert!(!is_working(&rec));
    }
    use mesimon_core::board::{FailReason, Reason, SessionKind, SessionRecord, UnknownReason};

    fn rec(state: SessionState) -> SessionRecord {
        SessionRecord::new(
            uuid::Uuid::new_v4(),
            SessionKind::Claude,
            ulid::Ulid::new(),
            vec![],
            String::new(),
            state,
        )
    }

    #[test]
    fn running_card_shows_spinner() {
        let a = rec(SessionState::Running);
        let b = rec(SessionState::Spawning);
        assert_eq!(card_glyph(&[&a, &b], false, Tier::Unicode, 0), Some(('⠋', Register::Grey)));
        assert_eq!(card_glyph(&[&a], false, Tier::Ascii, 0), Some(('|', Register::Grey)));
        // The frame advances the glyph — that IS the animation.
        assert_ne!(
            card_glyph(&[&a], false, Tier::Unicode, 1),
            card_glyph(&[&a], false, Tier::Unicode, 0)
        );
        // A working session outranks a launching one on the same card: the
        // fast arc is the truthful one while anything is actually in flight.
        assert_eq!(
            card_glyph(&[&b, &a], false, Tier::Unicode, 0),
            Some((spinner(Tier::Unicode, 0), Register::Grey))
        );
        assert_eq!(card_glyph(&[], false, Tier::Unicode, 0), None);
    }

    /// Shift+Enter mints a ticket, spawns claude and STAYS on the board — the
    /// card is the only thing the user can watch. It used to show a title and
    /// nothing else until the first hook landed, so the launch window now
    /// carries the working arc at a quarter speed: the same shape as work,
    /// visibly not working yet.
    #[test]
    fn spawning_launches_slowly() {
        use unicode_width::UnicodeWidthChar;
        let spawning = rec(SessionState::Spawning);
        for tier in [Tier::Unicode, Tier::Ascii] {
            assert_eq!(
                card_glyph(&[&spawning], false, tier, 0),
                Some((launching(tier, 0), Register::Grey)),
                "a spawning card says nothing"
            );
            // The rail and the accordion dots say it too.
            assert_eq!(session_glyph(&spawning, tier, 0), (launching(tier, 0), Register::Grey));
            for f in 0..3 {
                assert_eq!(launching(tier, f), launching(tier, f + 1), "held for four ticks");
            }
            assert_ne!(launching(tier, 3), launching(tier, 4), "and then it steps");
            let cycle =
                if tier == Tier::Ascii { SPIN_ASCII } else { SPIN_UNICODE }.len() * SLOW_STEP_TICKS;
            assert_eq!(launching(tier, 0), launching(tier, cycle), "wraps cleanly");
            for f in 0..48 {
                assert_eq!(
                    launching(tier, f).width(),
                    Some(1),
                    "{:?} not one cell",
                    launching(tier, f)
                );
                // It is the WORKING arc, slowed — never a shape of its own,
                // and never one of the waiting frames, which mean the daemon
                // has lost track rather than not started yet.
                assert!((0..48).any(|w| spinner(tier, w) == launching(tier, f)));
                for w in 0..48 {
                    assert_ne!(
                        waiting(tier, w),
                        launching(tier, f),
                        "launching wore the waiting mark"
                    );
                }
            }
        }
    }

    /// The launch window does not end at `SessionStart`. That frame moves the
    /// record to `Idle{Unknown}` AND is when the deferred Enter is first
    /// pressed; the turn only begins at the `UserPromptSubmit` ack ~500 ms
    /// later. Between them the card went dark and then came back spinning
    /// (dogfood 2026-09-01, "for half a second it removed the animated
    /// glyph"). `pending_submit` is what keeps the mark lit across the seam.
    #[test]
    fn the_owed_enter_is_still_launching() {
        let mut composed = rec(SessionState::Idle { stop_reason: StopReason::Unknown });
        composed.pending_submit = true;
        // The same record without the owed Enter is an ordinary idle agent
        // waiting for YOU, and wears the still idle ring (T-546), never an arc.
        let plain = rec(SessionState::Idle { stop_reason: StopReason::Unknown });
        for tier in [Tier::Unicode, Tier::Ascii] {
            assert!(is_launching(&composed));
            assert!(!is_launching(&plain));
            assert_eq!(
                card_glyph(&[&composed], false, tier, 0),
                Some((launching(tier, 0), Register::Grey)),
                "the card went dark mid-launch"
            );
            assert_eq!(
                card_glyph(&[&plain], false, tier, 0),
                Some((idle_mark(tier), Register::Grey))
            );
            assert_eq!(session_glyph(&composed, tier, 0), (launching(tier, 0), Register::Grey));
            // And the whole press-to-turn path is one unbroken mark: spawn,
            // session start, ack. Only the last frame changes what it says.
            let spawning = rec(SessionState::Spawning);
            let running = rec(SessionState::Running);
            assert_eq!(
                card_glyph(&[&spawning], false, tier, 0),
                card_glyph(&[&composed], false, tier, 0)
            );
            assert_eq!(
                card_glyph(&[&running], false, tier, 0),
                Some((spinner(tier, 0), Register::Grey)),
                "the ack hands over to the working arc"
            );
        }
    }

    /// The flag is only ever read inside the launch window. A record that
    /// carries it into any other state — a restart reloads it from disk — is
    /// not launching, and must keep the mark its own state earned.
    #[test]
    fn a_stale_owed_enter_never_relabels_a_state() {
        for state in [
            SessionState::Unknown { reason: UnknownReason::DaemonRestarted },
            SessionState::Sleeping,
            SessionState::Exited { reason: ExitReason::UserQuit },
            SessionState::Failed { reason: FailReason::Server },
            SessionState::Idle { stop_reason: StopReason::EndTurn },
        ] {
            let mut owed = rec(state.clone());
            owed.pending_submit = true;
            let clean = rec(state.clone());
            assert_eq!(
                session_glyph(&owed, Tier::Unicode, 0),
                session_glyph(&clean, Tier::Unicode, 0),
                "{state:?} was relabelled by a stale owed Enter"
            );
            assert_eq!(
                card_glyph(&[&owed], false, Tier::Unicode, 0),
                card_glyph(&[&clean], false, Tier::Unicode, 0),
                "{state:?} was relabelled by a stale owed Enter"
            );
        }
    }

    /// Everything abnormal still outranks the launch window: a card with a
    /// spawning session and a pending question is a card that needs you.
    #[test]
    fn launching_yields_to_every_real_state() {
        let spawning = rec(SessionState::Spawning);
        let attn = rec(SessionState::RequiresAction { reason: Reason::Question });
        let done = rec(SessionState::Idle { stop_reason: StopReason::EndTurn });
        let fail = rec(SessionState::Failed { reason: FailReason::Server });
        assert_eq!(
            card_glyph(&[&spawning, &attn], false, Tier::Unicode, 0).unwrap().1,
            Register::Attn
        );
        assert_eq!(
            card_glyph(&[&spawning, &fail], false, Tier::Unicode, 0),
            Some(('x', Register::Err))
        );
        assert_eq!(
            card_glyph(&[&spawning, &done], false, Tier::Unicode, 0),
            Some(('✓', Register::Calm))
        );
        // But it outranks a parked session: `z` means nothing is happening.
        let sleep = rec(SessionState::Sleeping);
        assert_eq!(
            card_glyph(&[&sleep, &spawning], false, Tier::Unicode, 0),
            Some((launching(Tier::Unicode, 0), Register::Grey))
        );
    }

    /// A shell is `Running` from spawn to pane death (D15) — that is the
    /// pane being alive, never a command being in flight — so it must not
    /// wear the working spinner. Dogfood 2026-09-01: a shell idling at its
    /// prompt read as loading, forever.
    #[test]
    fn a_shell_never_spins() {
        let mut sh = rec(SessionState::Running);
        sh.kind = SessionKind::Bash;
        let agent = rec(SessionState::Running);
        assert!(!is_working(&sh));
        assert!(is_working(&agent));
        for tier in [Tier::Unicode, Tier::Ascii] {
            let idle = session_glyph(
                &rec(SessionState::Idle { stop_reason: StopReason::Unknown }),
                tier,
                0,
            );
            for f in 0..24 {
                let (g, reg) = session_glyph(&sh, tier, f);
                assert_ne!(g, spinner(tier, f), "the shell picked up the spinner");
                assert_eq!((g, reg), idle, "a live shell wears the idle mark, unmoving");
            }
            // And it carries no aggregate glyph of its own: nothing about an
            // open shell is abnormal, so the title starts at T[0].
            assert_eq!(card_glyph(&[&sh], false, tier, 0), None);
            // An agent on the same card still spins.
            assert_eq!(
                card_glyph(&[&sh, &agent], false, tier, 0),
                Some((spinner(tier, 0), Register::Grey))
            );
        }
    }

    /// A shell WITH a foreground command is working (T-366): the rail row
    /// spins, the card spins, and the `!` terminal's busy spins the
    /// card too — below anything an agent has to say, above a parked one.
    #[test]
    fn a_busy_shell_spins() {
        let mut sh = rec(SessionState::Running);
        sh.kind = SessionKind::Bash;
        sh.foreground = Some("cargo".into());
        assert!(is_working(&sh));
        let done = rec(SessionState::Idle { stop_reason: StopReason::EndTurn });
        let sleep = rec(SessionState::Sleeping);
        for tier in [Tier::Unicode, Tier::Ascii] {
            assert_eq!(session_glyph(&sh, tier, 3), (spinner(tier, 3), Register::Grey));
            assert_eq!(
                card_glyph(&[&sh], false, tier, 0),
                Some((spinner(tier, 0), Register::Grey))
            );
            assert_eq!(card_glyph(&[], true, tier, 0), Some((spinner(tier, 0), Register::Grey)));
            assert_eq!(
                card_glyph(&[&sleep], true, tier, 0),
                Some((spinner(tier, 0), Register::Grey))
            );
            // A finished agent still outranks the shell's work.
            assert_eq!(
                card_glyph(&[&done, &sh], false, tier, 0).map(|g| g.0),
                Some(if tier == Tier::Ascii { '+' } else { '✓' })
            );
            assert_eq!(
                card_glyph(&[&done], true, tier, 0).map(|g| g.0),
                Some(if tier == Tier::Ascii { '+' } else { '✓' })
            );
        }
        // A parked shell keeps no foreground: its pane is gone.
        sh.state = SessionState::Sleeping;
        assert!(!is_working(&sh));
    }

    /// An idle Claude running a `!` command is working (T-707): the daemon
    /// read the command off the pane's children into the record's
    /// foreground, and the card spins as a busy shell's does. Without a pane
    /// (parked) a foreground cannot exist, and a bare idle is still idle.
    #[test]
    fn an_idle_agent_with_a_bash_mode_command_spins() {
        let mut agent = rec(SessionState::Idle { stop_reason: StopReason::EndTurn });
        assert!(!is_working(&agent));
        agent.foreground = Some("cargo".into());
        assert!(is_working(&agent));
        for tier in [Tier::Unicode, Tier::Ascii] {
            assert_eq!(session_glyph(&agent, tier, 3), (spinner(tier, 3), Register::Grey));
            assert_eq!(
                card_glyph(&[&agent], false, tier, 0),
                Some((spinner(tier, 0), Register::Grey))
            );
        }
        agent.state = SessionState::Sleeping;
        assert!(!is_working(&agent));
    }

    #[test]
    fn spinner_frames_wrap_and_stay_one_cell() {
        use unicode_width::UnicodeWidthChar;
        for tier in [Tier::Unicode, Tier::Ascii] {
            for f in 0..24 {
                let c = spinner(tier, f);
                assert_eq!(c.width(), Some(1), "{c:?} not one cell");
            }
            assert_eq!(spinner(tier, 0), spinner(tier, 20)); // 10- and 4-frame cycles
        }
    }

    /// Uncertain is a WAITING state, not a `?`: one braille dot orbiting on a
    /// quarter of the spinner's cadence, so it never reads as work in
    /// progress. Deviates from 06 §4.2's `?` (STALE-MAP "Uncertain waits").
    #[test]
    fn unknown_waits_instead_of_asking() {
        use unicode_width::UnicodeWidthChar;
        let unk = rec(SessionState::Unknown { reason: UnknownReason::DaemonRestarted });
        for tier in [Tier::Unicode, Tier::Ascii] {
            let (g, reg) = session_glyph(&unk, tier, 0);
            assert_ne!(g, '?', "the question mark is retired");
            assert_eq!(reg, Register::Grey, "waiting never leaves the grey ramp");
            assert_eq!(card_glyph(&[&unk], false, tier, 0), Some((g, Register::Grey)));
            // A frame of waiting is never a frame of working: the two glyph
            // sets are disjoint, so no still frame is ambiguous.
            for f in 0..40 {
                assert_eq!(
                    waiting(tier, f).width(),
                    Some(1),
                    "{:?} not one cell",
                    waiting(tier, f)
                );
                for w in 0..40 {
                    assert_ne!(
                        waiting(tier, f),
                        spinner(tier, w),
                        "waiting frame collides with the spinner"
                    );
                }
            }
        }
    }

    /// A turn parked on a backgrounded task gets its own mark, and it must
    /// not be mistakable for any other: not the spinner (work in flight in
    /// THIS pane), not `waiting` (we have lost track), not the idle mark, and
    /// never the calm `✓` (which would say the ticket is ready to review).
    /// It rides the slow cadence — no third speed on the board.
    /// An Esc-interrupted turn wears a mark of its own: the card fell through
    /// every arm and drew NOTHING for it, the look of a ticket with no session
    /// (author 2026-09-04). Still, not done, not lost, not plain idle, one cell.
    /// A compaction in flight (T-894) wears a slow mark of its own: not the
    /// spinner (the agent is not working), not any still mark (the seat is
    /// not settled), on the slow cadence, grey, and under needs-you. A
    /// parked record's flag says nothing: no pane, nothing compacting.
    #[test]
    fn a_compaction_wears_its_own_slow_mark() {
        use unicode_width::UnicodeWidthChar;
        let mut done = rec(SessionState::Idle { stop_reason: StopReason::EndTurn });
        done.compacting = true;
        let mut busy = rec(SessionState::Running);
        busy.compacting = true;
        let mut parked = rec(SessionState::Sleeping);
        parked.compacting = true;
        let asked = rec(SessionState::RequiresAction { reason: Reason::Permission });
        for tier in [Tier::Unicode, Tier::Ascii] {
            for f in 0..40 {
                let g = compacting(tier, f);
                assert_eq!(g.width(), Some(1), "{g:?} not one cell");
                assert!(!is_still_mark(g, tier), "{g:?} is a still mark");
                assert_ne!(g, idle_mark(tier));
                assert_ne!(g, interrupted(tier));
                assert_ne!(g, plan_mark(tier));
                assert_ne!(g, '!');
                assert_ne!(g, 'x');
                for w in 0..40 {
                    assert_ne!(g, spinner(tier, w), "a compaction frame is the spinner's");
                }
            }
            // The slow cadence: a frame holds for `SLOW_STEP_TICKS` redraws.
            assert_eq!(compacting(tier, 0), compacting(tier, SLOW_STEP_TICKS - 1));
            assert_ne!(compacting(tier, 0), compacting(tier, SLOW_STEP_TICKS));
            for (rec, why) in [(&done, "over the done mark"), (&busy, "over the spinner")] {
                assert_eq!(
                    session_glyph(rec, tier, 7),
                    (compacting(tier, 7), Register::Grey),
                    "{why}"
                );
                assert_eq!(
                    card_glyph(&[rec], false, tier, 7),
                    Some((compacting(tier, 7), Register::Grey)),
                    "{why}"
                );
            }
            assert_eq!(session_glyph(&parked, tier, 0), ('z', Register::Dormant));
            assert_eq!(card_glyph(&[&parked], false, tier, 0), Some(('z', Register::Dormant)));
            assert_eq!(card_glyph(&[&done, &asked], false, tier, 0), Some(('!', Register::Attn)));
        }
        assert_eq!(record_word(&done), "compacting");
        assert_eq!(record_word(&parked), "sleeping");
    }

    #[test]
    fn codex_attention_and_failure_take_precedence_over_compaction() {
        use mesimon_core::board::{FailReason, SessionKind};

        for (state, glyph, word) in [
            (
                SessionState::RequiresAction { reason: Reason::Permission },
                ('!', Register::Attn),
                "NEEDS YOU",
            ),
            (SessionState::Failed { reason: FailReason::Unknown }, ('x', Register::Err), "FAILED"),
        ] {
            let mut seat = rec(state);
            seat.kind = SessionKind::Codex;
            seat.compacting = true;
            assert!(!is_compacting(&seat));
            assert_eq!(record_word(&seat), word);
            for tier in [Tier::Unicode, Tier::Ascii] {
                assert_eq!(session_glyph(&seat, tier, 0), glyph);
                assert_eq!(card_glyph(&[&seat], false, tier, 0), Some(glyph));
            }
        }
    }

    #[test]
    fn an_interrupted_turn_has_its_own_still_mark() {
        use unicode_width::UnicodeWidthChar;
        let cut = rec(SessionState::Idle { stop_reason: StopReason::Interrupted });
        for tier in [Tier::Unicode, Tier::Ascii] {
            let (g, reg) = session_glyph(&cut, tier, 0);
            assert_eq!(reg, Register::Grey, "an interrupt asks nothing of the user");
            assert_eq!(card_glyph(&[&cut], false, tier, 0), Some((g, Register::Grey)));
            assert_eq!(g.width(), Some(1));
            assert_ne!(g, if tier == Tier::Ascii { '+' } else { '✓' }, "not done");
            assert_ne!(g, if tier == Tier::Ascii { '.' } else { '◦' }, "not plain idle");
            assert_ne!(g, 'z', "not asleep");
            for f in 0..40 {
                assert_ne!(g, spinner(tier, f), "not working");
                assert_ne!(g, waiting(tier, f), "not lost");
                assert_ne!(g, background(tier, f), "not parked");
                assert_eq!(session_glyph(&cut, tier, f).0, g, "still: it does not move");
            }
        }
        assert_eq!(state_word(&cut.state), "interrupted");
        // Under anything in flight or finished, over a lost session.
        let busy = rec(SessionState::Running);
        let done = rec(SessionState::Idle { stop_reason: StopReason::EndTurn });
        let lost = rec(SessionState::Unknown { reason: UnknownReason::DaemonRestarted });
        assert_eq!(
            card_glyph(&[&cut, &busy], false, Tier::Unicode, 0),
            Some((spinner(Tier::Unicode, 0), Register::Grey))
        );
        assert_eq!(
            card_glyph(&[&cut, &done], false, Tier::Unicode, 0),
            Some(('✓', Register::Calm))
        );
        assert_eq!(
            card_glyph(&[&lost, &cut], false, Tier::Unicode, 0),
            Some((interrupted(Tier::Unicode), Register::Grey))
        );
    }

    /// A woken agent that has not run yet sits at `Idle{Unknown}` — the
    /// `SessionStart` of the wake put it there and no turn has ended since —
    /// and the card said nothing at all: the `z` went and nothing came, so it
    /// read as a ticket with no agent (T-546). It wears the idle ring, still,
    /// on the grey ramp, exactly what the rail already shows for it.
    #[test]
    fn a_woken_agent_that_has_not_run_wears_the_idle_ring() {
        let woken = rec(SessionState::Idle { stop_reason: StopReason::Unknown });
        assert!(is_ready(&woken));
        for tier in [Tier::Unicode, Tier::Ascii] {
            let ring = Some((idle_mark(tier), Register::Grey));
            assert_eq!(card_glyph(&[&woken], false, tier, 0), ring);
            assert_eq!(Some(session_glyph(&woken, tier, 0)), ring, "the card and the rail agree");
            for f in 0..40 {
                assert_eq!(card_glyph(&[&woken], false, tier, f), ring, "still: nothing is moving");
            }
            // Still, so an owed ask lays its mark over it like any resting one.
            assert_eq!(queued_over(ring, tier, 0), Some((queued(tier, 0), Register::Grey)));
        }
        assert_eq!(idle_mark(Tier::Unicode), '◦');
        assert_eq!(idle_mark(Tier::Ascii), '.');
        // Codex wakes the same way.
        let mut codex = woken.clone();
        codex.kind = SessionKind::Codex;
        assert!(is_ready(&codex));
        // A shell is never ready: its pane is all it has, and a card with only
        // a quiet shell still starts its title at T[0].
        let mut sh = rec(SessionState::Idle { stop_reason: StopReason::Unknown });
        sh.kind = SessionKind::Bash;
        assert!(!is_ready(&sh));
        assert_eq!(card_glyph(&[&sh], false, Tier::Unicode, 0), None);
        // Under every state with something to say; over a lost session.
        let busy = rec(SessionState::Running);
        let done = rec(SessionState::Idle { stop_reason: StopReason::EndTurn });
        let cut = rec(SessionState::Idle { stop_reason: StopReason::Interrupted });
        let watch = rec(SessionState::Idle { stop_reason: StopReason::Monitoring });
        let lost = rec(SessionState::Unknown { reason: UnknownReason::DaemonRestarted });
        let mut composed = woken.clone();
        composed.pending_submit = true;
        let u = Tier::Unicode;
        assert_eq!(
            card_glyph(&[&woken, &busy], false, u, 0),
            Some((spinner(u, 0), Register::Grey))
        );
        assert_eq!(card_glyph(&[&woken, &done], false, u, 0), Some(('✓', Register::Calm)));
        assert_eq!(
            card_glyph(&[&woken, &cut], false, u, 0),
            Some((interrupted(u), Register::Grey))
        );
        assert_eq!(
            card_glyph(&[&woken, &watch], false, u, 0),
            Some((background(u, 0), Register::Grey))
        );
        assert!(!is_ready(&composed), "an owed Enter is the launch window's");
        assert_eq!(card_glyph(&[&composed], false, u, 0), Some((launching(u, 0), Register::Grey)));
        assert_eq!(card_glyph(&[&lost, &woken], false, u, 0), Some((idle_mark(u), Register::Grey)));
        // Every other idle is not this one.
        for idle in [&done, &cut, &watch, &busy] {
            assert!(!is_ready(idle), "{:?} is not ready", idle.state);
        }
    }

    #[test]
    fn background_words_and_glyphs_match_liveness() {
        let agent = rec(SessionState::Idle { stop_reason: StopReason::Background });
        let watch = rec(SessionState::Idle { stop_reason: StopReason::Monitoring });
        assert_eq!(state_word(&agent.state), "working");
        assert_eq!(state_word(&watch.state), "monitoring");
        assert!(is_working(&agent));
        assert!(!is_working(&watch));
        for tier in [Tier::Unicode, Tier::Ascii] {
            assert_eq!(session_glyph(&agent, tier, 0), (spinner(tier, 0), Register::Grey));
            assert_eq!(
                card_glyph(&[&watch, &agent], false, tier, 0),
                Some((spinner(tier, 0), Register::Grey))
            );
        }
    }

    #[test]
    fn a_parked_turn_has_its_own_slow_mark() {
        use unicode_width::UnicodeWidthChar;
        let parked = rec(SessionState::Idle { stop_reason: StopReason::Monitoring });
        for tier in [Tier::Unicode, Tier::Ascii] {
            let (g, reg) = session_glyph(&parked, tier, 0);
            assert_eq!(reg, Register::Grey, "a parked turn asks nothing of the user");
            assert_eq!(card_glyph(&[&parked], false, tier, 0), Some((g, Register::Grey)));
            assert_ne!(g, if tier == Tier::Ascii { '+' } else { '✓' }, "not done");
            assert_ne!(g, if tier == Tier::Ascii { '.' } else { '◦' }, "not plain idle");
            for f in 0..40 {
                let b = background(tier, f);
                assert_eq!(b.width(), Some(1), "{b:?} not one cell");
                for w in 0..40 {
                    assert_ne!(b, spinner(tier, w), "collides with the spinner");
                    assert_ne!(b, waiting(tier, w), "collides with waiting");
                }
            }
            // Slow cadence, and it wraps.
            for f in 0..3 {
                assert_eq!(background(tier, f), background(tier, f + 1), "held four ticks");
            }
            assert_ne!(background(tier, 3), background(tier, 4), "and then it steps");
            let frames = if tier == Tier::Ascii { BG_ASCII } else { BG_UNICODE };
            let cycle = frames.len() * SLOW_STEP_TICKS;
            assert_eq!(background(tier, 0), background(tier, cycle), "wraps cleanly");
        }
    }

    #[test]
    fn an_owed_ticket_has_its_own_slow_mark() {
        use unicode_width::UnicodeWidthChar;
        for tier in [Tier::Unicode, Tier::Ascii] {
            for f in 0..40 {
                let q = queued(tier, f);
                assert_eq!(q.width(), Some(1), "{q:?} not one cell");
                assert!(!(0x2500..=0x259F).contains(&(q as u32)), "{q:?} is in the range L1 bans");
                assert!(!is_still_mark(q, tier), "{q:?} impersonates a still mark");
                assert!(!matches!(q, 'x' | '!' | '~' | '=' | '*' | '-'), "{q:?} is another mark");
                for w in 0..40 {
                    assert_ne!(q, spinner(tier, w), "collides with the spinner");
                    assert_ne!(q, waiting(tier, w), "collides with waiting");
                    assert_ne!(q, background(tier, w), "collides with the parked bar");
                }
            }
            for f in 0..3 {
                assert_eq!(queued(tier, f), queued(tier, f + 1), "held four ticks");
            }
            assert_ne!(queued(tier, 3), queued(tier, 4), "and then it steps");
            let frames = if tier == Tier::Ascii { QUEUED_ASCII } else { QUEUED_UNICODE };
            let cycle = frames.len() * SLOW_STEP_TICKS;
            assert_eq!(queued(tier, 0), queued(tier, cycle), "wraps cleanly");
        }
    }

    /// The owed mark takes an empty slot and the still marks, and yields to
    /// everything that moves or shouts.
    #[test]
    fn queued_over_yields_to_moving_and_loud_marks() {
        for tier in [Tier::Unicode, Tier::Ascii] {
            let owed = Some((queued(tier, 7), Register::Grey));
            assert_eq!(queued_over(None, tier, 7), owed, "an empty slot");
            let done = rec(SessionState::Idle { stop_reason: StopReason::EndTurn });
            let idle = rec(SessionState::Idle { stop_reason: StopReason::Unknown });
            let asleep = rec(SessionState::Sleeping);
            let cut = rec(SessionState::Idle { stop_reason: StopReason::Interrupted });
            for still in [&done, &idle, &asleep, &cut] {
                let g = card_glyph(&[still], false, tier, 7);
                assert_eq!(queued_over(g, tier, 7), owed, "{:?} is still", still.state);
            }
            assert_eq!(
                queued_over(Some((done_unread(tier), Register::Calm)), tier, 7),
                owed,
                "the heavy check is still too"
            );
            let busy = rec(SessionState::Running);
            let parked = rec(SessionState::Idle { stop_reason: StopReason::Monitoring });
            let lost = rec(SessionState::unknown());
            let mut launching = rec(SessionState::Spawning);
            launching.pending_submit = true;
            let attn = rec(SessionState::RequiresAction { reason: Reason::Permission });
            let crashed = rec(SessionState::Exited { reason: ExitReason::Crashed });
            for loud in [&busy, &parked, &lost, &launching, &attn, &crashed] {
                let g = card_glyph(&[loud], false, tier, 7);
                assert!(g.is_some());
                assert_eq!(queued_over(g, tier, 7), g, "{:?} keeps its mark", loud.state);
            }
        }
    }

    /// A really-working session on the same ticket outranks a parked one: the
    /// spinner is the louder and truer thing to say about that card.
    #[test]
    fn working_outranks_a_parked_turn_on_one_card() {
        let parked = rec(SessionState::Idle { stop_reason: StopReason::Monitoring });
        let busy = rec(SessionState::Running);
        assert_eq!(
            card_glyph(&[&parked, &busy], false, Tier::Unicode, 0),
            Some((spinner(Tier::Unicode, 0), Register::Grey))
        );
    }

    /// Slower is the whole point: the waiting glyph holds for four redraw
    /// ticks (400 ms) where the spinner moves every one, and it still cycles.
    #[test]
    fn waiting_is_four_times_slower_than_working() {
        for tier in [Tier::Unicode, Tier::Ascii] {
            for f in 0..3 {
                assert_eq!(waiting(tier, f), waiting(tier, f + 1), "held for four ticks");
                assert_ne!(spinner(tier, f), spinner(tier, f + 1), "the spinner still steps");
            }
            assert_ne!(waiting(tier, 3), waiting(tier, 4), "and then it steps");
            let frames = if tier == Tier::Ascii { WAIT_ASCII } else { WAIT_UNICODE };
            let cycle = frames.len() * SLOW_STEP_TICKS;
            assert_eq!(waiting(tier, 0), waiting(tier, cycle), "wraps cleanly");
        }
    }

    #[test]
    fn attention_wins_over_everything() {
        let attn = rec(SessionState::RequiresAction { reason: Reason::Permission });
        let fail = rec(SessionState::Failed { reason: FailReason::Server });
        assert_eq!(
            card_glyph(&[&fail, &attn], false, Tier::Unicode, 0),
            Some(('!', Register::Attn))
        );
    }

    #[test]
    fn plan_gets_its_own_mark_unless_outranked() {
        use unicode_width::UnicodeWidthChar;
        let plan = rec(SessionState::RequiresAction { reason: Reason::Plan });
        let perm = rec(SessionState::RequiresAction { reason: Reason::Permission });
        assert_eq!(card_glyph(&[&plan], false, Tier::Unicode, 0), Some(('≡', Register::Attn)));
        assert_eq!(card_glyph(&[&plan], false, Tier::Ascii, 0), Some(('=', Register::Attn)));
        // A co-pending non-plan reason keeps the generic bang on the card.
        assert_eq!(
            card_glyph(&[&plan, &perm], false, Tier::Unicode, 0),
            Some(('!', Register::Attn))
        );
        assert_eq!(session_glyph(&plan, Tier::Unicode, 0), ('≡', Register::Attn));
        assert_eq!(session_glyph(&perm, Tier::Unicode, 0).0, '!');
        assert_eq!('≡'.width(), Some(1));
    }

    #[test]
    fn low_confidence_attention_never_lights() {
        // 11 §11.5.4: Low/Stale never gets the saturated colour.
        let mut attn = rec(SessionState::RequiresAction { reason: Reason::Question });
        attn.confidence = Confidence::Low;
        assert_eq!(card_glyph(&[&attn], false, Tier::Unicode, 0), None);
    }

    #[test]
    fn failed_beats_done_beats_sleeping() {
        let fail = rec(SessionState::Failed { reason: FailReason::Server });
        let done = rec(SessionState::Idle { stop_reason: StopReason::EndTurn });
        let sleep = rec(SessionState::Sleeping);
        assert_eq!(
            card_glyph(&[&done, &fail], false, Tier::Unicode, 0),
            Some(('x', Register::Err))
        );
        assert_eq!(
            card_glyph(&[&sleep, &done], false, Tier::Unicode, 0),
            Some(('✓', Register::Calm))
        );
    }

    #[test]
    fn z_requires_all_sessions_sleeping() {
        let sleep = rec(SessionState::Sleeping);
        let run = rec(SessionState::Running);
        assert_eq!(card_glyph(&[&sleep], false, Tier::Unicode, 0), Some(('z', Register::Dormant)));
        assert_eq!(
            card_glyph(&[&sleep, &run], false, Tier::Unicode, 0),
            Some(('⠋', Register::Grey))
        );
    }

    #[test]
    fn crashed_exit_is_err_clean_exit_is_not() {
        let crashed = rec(SessionState::Exited { reason: ExitReason::Crashed });
        let clean = rec(SessionState::Exited { reason: ExitReason::UserQuit });
        assert_eq!(card_glyph(&[&crashed], false, Tier::Unicode, 0), Some(('x', Register::Err)));
        assert_eq!(card_glyph(&[&clean], false, Tier::Unicode, 0), None);
    }

    #[test]
    fn ascii_tier_substitutes() {
        let done = rec(SessionState::Idle { stop_reason: StopReason::EndTurn });
        assert_eq!(card_glyph(&[&done], false, Tier::Ascii, 0), Some(('+', Register::Calm)));
        let run = rec(SessionState::Running);
        assert_eq!(session_glyph(&run, Tier::Ascii, 0).0, '|');
        assert_eq!(session_glyph(&run, Tier::Unicode, 0).0, '⠋');
        assert_eq!(queued(Tier::Ascii, 0), '(');
        assert_eq!(queued(Tier::Unicode, 0), '⠑');
    }

    /// The suggestion mark is its own thing at both tiers, and one cell wide
    /// wherever it lands — the chrome it rides is width-critical (06 §4.1).
    #[test]
    fn suggest_mark_is_one_cell_at_both_tiers() {
        use unicode_width::UnicodeWidthChar;
        assert_eq!(suggest_mark(Tier::Unicode), '◦');
        assert_eq!(suggest_mark(Tier::Ascii), '*');
        assert_eq!('◦'.width(), Some(1));
    }

    #[test]
    fn awake_states_have_equal_display_width_at_both_tiers() {
        use unicode_width::UnicodeWidthStr;
        for (tier, width) in [(Tier::Unicode, 2), (Tier::Ascii, 1)] {
            assert_ne!(awake_label(tier, true), awake_label(tier, false));
            for held in [false, true] {
                assert_eq!(awake_label(tier, held).width(), width);
            }
        }
    }

    /// T-747: a pull request's marks are one cell, out of the banned box
    /// range, and pairwise distinct on each tier — every frame of the sweep
    /// included — and the sweep turns clockwise, slower than anything else
    /// that moves on the board.
    #[test]
    fn pr_marks_are_distinct_one_cell_and_the_sweep_is_the_slowest() {
        use unicode_width::UnicodeWidthChar;
        let cases = [
            ("open", "none", false),
            ("open", "waiting", false),
            ("open", "passed", false),
            ("open", "failed", false),
            ("merged", "passed", false),
            ("merged", "passed", true),
            ("closed", "none", false),
        ];
        for tier in [Tier::Unicode, Tier::Ascii] {
            let mut marks: Vec<char> =
                cases.iter().map(|&(s, p, d)| pr_mark(tier, s, p, d, 0).0).collect();
            let sweep: Vec<char> = (0..4)
                .map(|i| pr_mark(tier, "open", "running", false, i * PIPE_STEP_TICKS).0)
                .collect();
            marks.extend(&sweep);
            for (i, a) in marks.iter().enumerate() {
                assert_eq!(a.width(), Some(1), "{a:?}");
                assert!(!(0x2500..=0x259F).contains(&(*a as u32)), "{a:?} is in the range L1 bans");
                assert!(!marks[i + 1..].contains(a), "{a:?} names two states on {tier:?}");
            }
            assert_eq!(
                pr_mark(tier, "open", "unknown", false, 0),
                pr_mark(tier, "open", "none", false, 0)
            );
            // A frame holds for a whole step, then the hand moves on.
            let held = pr_mark(tier, "open", "running", false, PIPE_STEP_TICKS - 1).0;
            assert_eq!(held, sweep[0]);
        }
        assert_eq!(
            (0..4)
                .map(|i| pr_mark(Tier::Unicode, "open", "running", false, i * PIPE_STEP_TICKS).0)
                .collect::<String>(),
            "◴◷◶◵",
            "clockwise from the top"
        );
        assert_eq!(pr_mark(Tier::Unicode, "open", "waiting", false, 0), ('◎', Register::Calm));
        assert_eq!(pr_mark(Tier::Ascii, "open", "waiting", false, 0), ('@', Register::Calm));
        assert_eq!(pr_mark(Tier::Unicode, "open", "running", false, 0).1, Register::Grey);
        // Closed unmerged (T-797): struck and grey, whatever the pipeline
        // last said.
        for tier in [Tier::Unicode, Tier::Ascii] {
            for pipeline in ["failed", "waiting", "running", "passed", "none"] {
                assert_eq!(
                    pr_mark(tier, "closed", pipeline, false, 0),
                    (if tier == Tier::Ascii { '-' } else { '⊘' }, Register::Grey)
                );
            }
        }
        // A merged PR's merge-commit pipeline moves the mark while it is
        // not settled (T-758); failed and deployed keep their own.
        for tier in [Tier::Unicode, Tier::Ascii] {
            for i in 0..4 {
                let f = i * PIPE_STEP_TICKS;
                assert_eq!(
                    pr_mark(tier, "merged", "running", false, f),
                    pr_mark(tier, "open", "running", false, f)
                );
            }
            assert_eq!(
                pr_mark(tier, "merged", "waiting", false, 0),
                pr_mark(tier, "open", "waiting", false, 0)
            );
            // Deployed to staging and waiting on production (T-781): the
            // unsettled pipeline wins over `◆`.
            for i in 0..4 {
                let f = i * PIPE_STEP_TICKS;
                assert_eq!(
                    pr_mark(tier, "merged", "running", true, f),
                    pr_mark(tier, "open", "running", false, f)
                );
            }
            assert_eq!(
                pr_mark(tier, "merged", "waiting", true, 0),
                pr_mark(tier, "open", "waiting", false, 0)
            );
            let deployed = pr_mark(tier, "merged", "passed", true, 0);
            assert_eq!(deployed.0, if tier == Tier::Ascii { '^' } else { '◆' });
            assert_eq!(pr_mark(tier, "merged", "none", true, 0), deployed);
            assert_eq!(
                pr_mark(tier, "merged", "none", false, 0),
                pr_mark(tier, "merged", "passed", false, 0)
            );
            assert_eq!(pr_mark(tier, "merged", "failed", true, 0).1, Register::Err);
        }
        // The slowest motion on the board: slower than the slow register,
        // which is itself slower than the spinner's one tick a frame.
        const { assert!(PIPE_STEP_TICKS > SLOW_STEP_TICKS && SLOW_STEP_TICKS > 1) };
    }

    /// The branch glyph and both arrows are one cell at both tiers and stay
    /// out of the banned box range — the header row is width-critical.
    #[test]
    fn branch_marks_are_one_cell_at_both_tiers() {
        use unicode_width::UnicodeWidthChar;
        for tier in [Tier::Unicode, Tier::Ascii] {
            for c in [
                branch_mark(tier),
                ahead_mark(tier),
                behind_mark(tier),
                auto_mark(tier),
                merged_mark(tier),
            ] {
                assert_eq!(c.width(), Some(1), "{c:?}");
                assert!(!(0x2500..=0x259F).contains(&(c as u32)), "{c:?}");
            }
        }
        assert_eq!(
            (branch_mark(Tier::Unicode), ahead_mark(Tier::Unicode), behind_mark(Tier::Unicode)),
            ('⎇', '↑', '↓')
        );
        assert_eq!(
            (branch_mark(Tier::Ascii), ahead_mark(Tier::Ascii), behind_mark(Tier::Ascii)),
            ('&', '^', 'v')
        );
    }

    /// The unread done mark pins its literal and its width, and is not the
    /// read one: the pair is the whole signal at the glyph level.
    #[test]
    fn done_unread_is_the_heavy_check_one_cell_wide() {
        use unicode_width::UnicodeWidthChar;
        assert_eq!(done_unread(Tier::Unicode), '✔');
        assert_eq!(done_unread(Tier::Ascii), '+');
        assert_eq!('✔'.width(), Some(1));
        assert!(!(0x2500..=0x259F).contains(&('✔' as u32)));
        let done = SessionRecord::new(
            uuid::Uuid::from_u128(1),
            SessionKind::Claude,
            ulid::Ulid(1),
            vec!["claude".into()],
            "/repo".into(),
            SessionState::Idle { stop_reason: StopReason::EndTurn },
        );
        let (read, reg) = card_glyph(&[&done], false, Tier::Unicode, 0).expect("a done glyph");
        assert_eq!(reg, Register::Calm);
        assert_ne!(read, done_unread(Tier::Unicode), "read and unread differ in shape");
    }

    #[test]
    fn uppercase_iff_human_required() {
        // 06 §3.3's case rule, spot-checked.
        assert_eq!(state_word(&SessionState::Running), "working");
        assert_eq!(state_word(&SessionState::RequiresAction { reason: Reason::Plan }), "NEEDS YOU");
        assert_eq!(state_word(&SessionState::Failed { reason: FailReason::Server }), "FAILED");
        assert_eq!(state_word(&SessionState::Sleeping), "sleeping");
    }
}

/// The six cells a dialog's frame is drawn from. The ONE place the L1 law
/// admits box drawing (author 2026-09-03, T-158): a floating dialog's own
/// perimeter, and nothing else — `test_no_drawn_structure` checks every
/// box-drawing cell on screen against the frames the draw recorded. The
/// ascii tier (mono) spells the same frame with `+ - |`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrameGlyphs {
    pub tl: char,
    pub tr: char,
    pub bl: char,
    pub br: char,
    pub h: char,
    pub v: char,
    /// The notch a dialog hung from a card (T-817) sets into its top edge
    /// under the card, and its twin for the bottom edge of one hung over it.
    pub up: char,
    pub down: char,
}

pub(crate) fn frame_set(tier: Tier) -> FrameGlyphs {
    match tier {
        Tier::Unicode => {
            FrameGlyphs {
                tl: '╭', tr: '╮', bl: '╰', br: '╯', h: '─', v: '│', up: '┴', down: '┬'
            }
        }
        Tier::Ascii => {
            FrameGlyphs { tl: '+', tr: '+', bl: '+', br: '+', h: '-', v: '|', up: '+', down: '+' }
        }
    }
}
