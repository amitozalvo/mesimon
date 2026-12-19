//! The rule's cell spaces and their table files, for the tests that pin the
//! rule: core's walk of every cell and the daemon's probe of the real entry
//! points. No product code reads this: it is compiled for tests alone
//! (`test-support`).

use super::{allowed, shown_on_board, shown_on_phone, Acts, Caller, Facts, Kind, Last, Seat, Sent};
use super::{Body, Proposal, Said};
use crate::person_hand::HandStatus;
use std::collections::HashMap;

pub const WIDTH: usize = 13;
/// One value per column.
pub type Cell = [u8; WIDTH];
/// What one cell allows and shows: a set of acts per outcome column, in the
/// space's order; the columns a space lacks stay empty.
pub type Outcome = [Acts; 7];

/// One kind of hand's fact space: its columns, which cells name a state of a
/// board, and what the rule says of one.
pub struct Space {
    pub columns: [(&'static str, Vec<&'static str>); WIDTH],
    pub outcomes: &'static [&'static str],
    coherent: fn(&Cell) -> bool,
    pub ruled: fn(&Cell) -> Outcome,
}

const STATUSES: [&str; 15] = [
    "unset",
    "open",
    "queued",
    "sending",
    "waiting",
    "delivered",
    "delivery_unknown",
    "unsafe_input",
    "asker_unavailable",
    "stale",
    "not_sent",
    "withdrawn",
    "cancelled",
    "acknowledged",
    "other",
];
const NO_YES: [&str; 2] = ["no", "yes"];

fn status(at: u8) -> HandStatus {
    let word = STATUSES[at as usize];
    HandStatus::from(if word == "unset" { "" } else { word })
}

fn status_at(status: &HandStatus) -> u8 {
    let word = match status {
        HandStatus::Unset => "unset",
        HandStatus::Other(_) => "other",
        known => known.as_str(),
    };
    STATUSES.iter().position(|w| *w == word).expect("every status has a column word") as u8
}

/// An ask's outcome columns.
pub mod ask {
    pub const BOARD: usize = 0;
    pub const V1: usize = 1;
    pub const V1_OFFER: usize = 2;
    pub const PHONE: usize = 3;
    pub const PHONE_OFFER: usize = 4;
    /// What the board's own page offers: the board client's probe writes it.
    pub const BOARD_OFFER: usize = 5;
}

/// The space of every ask and hand of words alone.
pub fn asks() -> Space {
    let yes_no = || NO_YES.to_vec();
    Space {
        columns: [
            ("kind", Kind::ALL.iter().map(|k| k.word()).collect()),
            ("status", STATUSES.to_vec()),
            ("last", Last::ALL.iter().map(|k| k.word()).collect()),
            ("sent", Sent::ALL.iter().map(|k| k.word()).collect()),
            ("conversation", yes_no()),
            ("declined", yes_no()),
            ("alone", yes_no()),
            ("viewer", yes_no()),
            ("held", yes_no()),
            ("seat", Seat::ALL.iter().map(|k| k.word()).collect()),
            ("same", yes_no()),
            ("crown", yes_no()),
            ("phoned", yes_no()),
        ],
        outcomes: &[
            "board.admit",
            "phone-v1.admit",
            "phone-v1.offer",
            "phone.admit",
            "phone.offer",
            "board.offer",
        ],
        coherent: |c| coherent(&facts(c)),
        ruled: |c| {
            let f = facts(c);
            [
                allowed(&f, Caller::Board),
                allowed(&f, Caller::PhoneV1),
                shown_on_phone(&f, false),
                allowed(&f, Caller::Phone),
                shown_on_phone(&f, true),
                shown_on_board(&f),
                Acts::NONE,
            ]
        },
    }
}

pub fn facts(c: &Cell) -> Facts {
    Facts {
        kind: Kind::ALL[c[0] as usize],
        status: status(c[1]),
        last: Last::ALL[c[2] as usize],
        sent: Sent::ALL[c[3] as usize],
        conversation: c[4] == 1,
        declined: c[5] == 1,
        alone: c[6] == 1,
        viewer: c[7] == 1,
        held: c[8] == 1,
        seat: Seat::ALL[c[9] as usize],
        same: c[10] == 1,
        crown: c[11] == 1,
        phoned: c[12] == 1,
    }
}

pub fn cell(f: &Facts) -> Cell {
    [
        f.kind as u8,
        status_at(&f.status),
        f.last as u8,
        f.sent as u8,
        f.conversation.into(),
        f.declined.into(),
        f.alone.into(),
        f.viewer.into(),
        f.held.into(),
        f.seat as u8,
        f.same.into(),
        f.crown.into(),
        f.phoned.into(),
    ]
}

/// Whether the daemon can gather these facts together. The rest of the raw
/// product names no state of a board.
fn coherent(f: &Facts) -> bool {
    let seated = matches!(f.seat, Seat::Parked | Seat::Pane);
    let known = seated || f.seat == Seat::Idle;
    let undelivered = matches!(
        f.status,
        HandStatus::UnsafeInput | HandStatus::DeliveryUnknown | HandStatus::AskerUnavailable
    ) && f.last != Last::None;
    // Words go somewhere; with none there is no address to compare.
    (f.last != Last::None || f.sent == Sent::Nowhere)
        // Only a conversation known here can be the same one, or the one
        // the words went to.
        && (known || !f.same && !matches!(f.sent, Sent::Current | Sent::Moved))
        // The crown's reply road needs the ticket's own agent and a
        // conversation on the hand, which being the same one needs too.
        && (seated || !f.crown)
        && (f.conversation || !f.same && !f.crown)
        // A sibling's run is a ticket held there, found by its conversation.
        && (f.seat != Seat::Sibling || !f.held && f.conversation)
        // Only the board's owner has other computers of its seat.
        && (!f.viewer || f.held)
        // Gathered only where they are read.
        && (!f.declined || f.status == HandStatus::Open && f.last != Last::None)
        && (f.alone || undelivered)
        && (!f.phoned || undelivered)
}

/// A proposal's outcome columns.
pub mod change {
    pub const BOARD: usize = 0;
    pub const V1: usize = 1;
    pub const PHONE: usize = 2;
    pub const V1_OFFER: usize = 3;
    /// The typed-answer page that does not decide proposals.
    pub const TYPED_OFFER: usize = 4;
    pub const PHONE_OFFER: usize = 5;
}

/// The seats a proposal's hand is gathered with.
const SEATS: [Seat; 5] = [Seat::Away, Seat::Idle, Seat::Parked, Seat::Pane, Seat::Sibling];

/// The space of every proposed setup change.
pub fn proposals() -> Space {
    let yes_no = || NO_YES.to_vec();
    Space {
        columns: [
            ("status", STATUSES.to_vec()),
            ("said", Said::ALL.iter().map(|k| k.word()).collect()),
            ("sent", Sent::ALL.iter().map(|k| k.word()).collect()),
            ("body", Body::ALL.iter().map(|k| k.word()).collect()),
            ("conversation", yes_no()),
            ("alone", yes_no()),
            ("viewer", yes_no()),
            ("held", yes_no()),
            ("crowned", yes_no()),
            ("seat", SEATS.iter().map(|k| k.word()).collect()),
            ("agent", yes_no()),
            ("same", yes_no()),
            ("phoned", yes_no()),
        ],
        outcomes: &[
            "board.admit",
            "phone-v1.admit",
            "phone.admit",
            "phone-v1.offer",
            "phone-answers.offer",
            "phone.offer",
        ],
        coherent: |c| coherent_proposal(&proposal(c)),
        ruled: |c| {
            let p = proposal(c);
            [
                p.allowed(Caller::Board),
                p.allowed(Caller::PhoneV1),
                p.allowed(Caller::Phone),
                p.shown_on_phone(false, false),
                p.shown_on_phone(true, false),
                p.shown_on_phone(true, true),
                Acts::NONE,
            ]
        },
    }
}

pub fn proposal(c: &Cell) -> Proposal {
    Proposal {
        status: status(c[0]),
        said: Said::ALL[c[1] as usize],
        sent: Sent::ALL[c[2] as usize],
        body: Body::ALL[c[3] as usize],
        conversation: c[4] == 1,
        alone: c[5] == 1,
        viewer: c[6] == 1,
        held: c[7] == 1,
        crowned: c[8] == 1,
        seat: SEATS[c[9] as usize],
        agent: c[10] == 1,
        same: c[11] == 1,
        phoned: c[12] == 1,
    }
}

pub fn proposal_cell(p: &Proposal) -> Cell {
    [
        status_at(&p.status),
        p.said as u8,
        p.sent as u8,
        p.body as u8,
        p.conversation.into(),
        p.alone.into(),
        p.viewer.into(),
        p.held.into(),
        p.crowned.into(),
        SEATS.iter().position(|s| *s == p.seat).expect("a seat of the proposals' space") as u8,
        p.agent.into(),
        p.same.into(),
        p.phoned.into(),
    ]
}

fn coherent_proposal(p: &Proposal) -> bool {
    let seated = matches!(p.seat, Seat::Parked | Seat::Pane);
    let known = seated || p.seat == Seat::Idle;
    let undelivered = matches!(
        p.status,
        HandStatus::UnsafeInput | HandStatus::DeliveryUnknown | HandStatus::AskerUnavailable
    );
    let open =
        matches!(p.body, Body::ForeignPartial | Body::StalePartial | Body::Clean | Body::Partial);
    let ended = matches!(p.body, Body::Decided | Body::Applied);
    // Words go somewhere; with none there is no address to compare.
    (p.said != Said::None || p.sent == Sent::Nowhere)
        // Gathered only where they are read: a question's batch, and words
        // a phone sent that did not arrive.
        && (p.alone || undelivered && p.said == Said::Clarify)
        && (!p.phoned || undelivered && p.said != Said::None)
        && (known || !p.same && !matches!(p.sent, Sent::Current | Sent::Moved))
        && (p.conversation || !p.same)
        // The ticket's agent with a conversation known here is seated; one
        // with none is away, as a stranger is.
        && (p.agent == seated || p.seat == Seat::Away)
        // A sibling's run is a ticket held there, found by its conversation.
        && (p.seat != Seat::Sibling || !p.held && p.conversation)
        && (!p.viewer || p.held)
        // A body awaits an answer only while the hand does, and ends only
        // once the hand has.
        && if p.said.live() { !ended } else { !open }
}

/// The head of a table file.
pub const HEAD: &str = "# What the person may do with an open hand, by cell (T-1952). Written by\n\
# the probes of the real entry points, never by hand: the daemon's for what\n\
# the writers admit and the phone is offered, the board client's for\n\
# `board.offer` (`MESIMON_HAND_RULE=write`, the daemon's first). `*` is any\n\
# value, `a|b` either. A change here is a change to what the writers admit\n\
# or a surface offers: the person's decision.\n";

/// A row's cells: per column, the set of values it takes, as a bit mask.
pub type Pattern = [u16; WIDTH];
pub type Row = (Pattern, Outcome);

fn acts(words: &str) -> Acts {
    if words == "-" {
        return Acts::NONE;
    }
    words.split(',').fold(Acts::NONE, |set, word| {
        let act = super::Act::ALL.iter().find(|a| a.word() == word);
        set.with(*act.unwrap_or_else(|| panic!("no act {word:?}")))
    })
}

impl Space {
    /// Visit the coherent cells of `pattern` until `visit` says stop.
    fn each(&self, pattern: &Pattern, visit: &mut dyn FnMut(&Cell) -> bool) -> bool {
        fn walk(
            s: &Space,
            p: &Pattern,
            c: &mut Cell,
            d: usize,
            visit: &mut dyn FnMut(&Cell) -> bool,
        ) -> bool {
            if d == WIDTH {
                return (s.coherent)(c) && visit(c);
            }
            (0..16u8).filter(|v| p[d] & (1 << v) != 0).any(|v| {
                c[d] = v;
                walk(s, p, c, d + 1, visit)
            })
        }
        walk(self, pattern, &mut [0; WIDTH], 0, visit)
    }

    fn any(&self, d: usize) -> u16 {
        (1 << self.columns[d].1.len()) - 1
    }

    /// A row's first coherent cell.
    pub fn first(&self, pattern: &Pattern) -> Option<Cell> {
        let mut found = None;
        self.each(pattern, &mut |c| {
            found = Some(*c);
            true
        });
        found
    }

    /// Every coherent cell, in column order.
    pub fn cells(&self) -> Vec<Cell> {
        let mut all = Vec::new();
        self.each(&std::array::from_fn(|d| self.any(d)), &mut |c| {
            all.push(*c);
            false
        });
        all
    }

    /// The file's rows. A column holds one value, several joined by `|`, or
    /// `*` for any; `#` starts a comment line. The head line names the
    /// file's columns: one of the space's that an older file lacks takes
    /// any value, and an outcome it lacks is empty.
    pub fn parse(&self, text: &str) -> Vec<Row> {
        let mut lines = text.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty());
        let head: Vec<&str> = lines.next().expect("a head line").split('\t').collect();
        let at = |name: &str| head.iter().position(|h| *h == name);
        let mut rows = Vec::new();
        for line in lines {
            let fields: Vec<&str> = line.split('\t').collect();
            assert_eq!(fields.len(), head.len(), "{line}");
            let mut p = [0u16; WIDTH];
            for (d, (name, words)) in self.columns.iter().enumerate() {
                let field = at(name).map_or("*", |i| fields[i]);
                if field == "*" {
                    p[d] = self.any(d);
                    continue;
                }
                for word in field.split('|') {
                    let found = words.iter().position(|w| *w == word);
                    p[d] |= 1 << found.unwrap_or_else(|| panic!("no {name} {word:?}"));
                }
            }
            let mut outcome = Outcome::default();
            for (set, name) in outcome.iter_mut().zip(self.outcomes) {
                *set = at(name).map_or(Acts::NONE, |i| acts(fields[i]));
            }
            rows.push((p, outcome));
        }
        rows
    }

    pub fn render(&self, rows: &[Row]) -> String {
        let names = self.columns.iter().map(|(name, _)| *name).chain(self.outcomes.iter().copied());
        let mut out = names.collect::<Vec<_>>().join("\t");
        out.push('\n');
        for (p, outcome) in rows {
            let words = (0..WIDTH).map(|d| {
                if p[d] == self.any(d) {
                    return "*".to_string();
                }
                let held =
                    self.columns[d].1.iter().enumerate().filter(|(v, _)| p[d] & (1 << v) != 0);
                held.map(|(_, w)| *w).collect::<Vec<_>>().join("|")
            });
            let sets = outcome.iter().take(self.outcomes.len()).map(|set| format!("{set:?}"));
            out.push_str(&words.chain(sets).collect::<Vec<_>>().join("\t"));
            out.push('\n');
        }
        out
    }

    /// Every coherent cell the rows cover. A cell two rows cover is a
    /// broken table: each cell has exactly one row.
    pub fn expand(&self, rows: &[Row]) -> HashMap<Cell, Outcome> {
        let mut map = HashMap::new();
        for (pattern, outcome) in rows {
            self.each(pattern, &mut |c| {
                assert!(map.insert(*c, *outcome).is_none(), "two rows cover {c:?}");
                false
            });
        }
        map
    }

    /// The fewest rows a handful of column orders finds for `cells`.
    pub fn compress(&self, cells: &HashMap<Cell, Outcome>) -> Vec<Row> {
        let orders = (0..WIDTH).flat_map(|turn| {
            let forward: Vec<usize> = (0..WIDTH).map(|d| (d + turn) % WIDTH).collect();
            let backward = forward.iter().rev().copied().collect();
            [forward, backward]
        });
        orders.map(|order| fold(cells, &order)).min_by_key(Vec::len).expect("twenty-four orders")
    }

    /// A table file of `rows`, under its head.
    pub fn file(&self, rows: &[Row]) -> String {
        format!("{HEAD}{}", self.render(rows))
    }

    /// The file's cells with `probed`'s sets in the `slots` columns: what
    /// a probe of those columns writes. Another probe's columns stay as
    /// the file has them, and are empty in a cell it lacks.
    pub fn merged(
        &self,
        text: &str,
        slots: &[usize],
        probed: &HashMap<Cell, Outcome>,
    ) -> HashMap<Cell, Outcome> {
        let file = self.expand(&self.parse(text));
        let merge = |(c, real): (&Cell, &Outcome)| {
            let mut out = file.get(c).copied().unwrap_or_default();
            for &slot in slots {
                out[slot] = real[slot];
            }
            (*c, out)
        };
        probed.iter().map(merge).collect()
    }

    /// The probed cells whose `slots` columns are not what the file's rows
    /// say, each with its differences; sorted.
    pub fn strays(
        &self,
        text: &str,
        slots: &[usize],
        probed: &HashMap<Cell, Outcome>,
    ) -> Vec<String> {
        let rows = self.expand(&self.parse(text));
        let stray = |(c, real): (&Cell, &Outcome)| {
            let Some(row) = rows.get(c) else { return Some(format!("{}: no row", self.words(c))) };
            // Only this probe's columns are its own to compare.
            let mut held = *row;
            for &slot in slots {
                held[slot] = real[slot];
            }
            let lines = self.differences(row, &held);
            (!lines.is_empty()).then(|| format!("{}: {}", self.words(c), lines.join("; ")))
        };
        let mut wrong: Vec<String> = probed.iter().filter_map(stray).collect();
        wrong.sort();
        wrong
    }

    /// The outcome columns where `is` and `was` differ, each named as a
    /// widening or a narrowing.
    pub fn differences(&self, was: &Outcome, is: &Outcome) -> Vec<String> {
        let mut lines = Vec::new();
        for ((name, was), is) in self.outcomes.iter().zip(was).zip(is) {
            if !is.beyond(*was).is_empty() {
                lines.push(format!("{name} WIDENED by {:?}", is.beyond(*was)));
            }
            if !was.beyond(*is).is_empty() {
                lines.push(format!("{name} narrowed by {:?}", was.beyond(*is)));
            }
        }
        lines
    }

    /// A cell in its columns' words.
    pub fn words(&self, c: &Cell) -> String {
        let named = self
            .columns
            .iter()
            .zip(c)
            .map(|((name, words), v)| format!("{name}={}", words[*v as usize]));
        named.collect::<Vec<_>>().join(" ")
    }
}

/// Rows alike but for one column, with the same outcome, become one row
/// holding both columns' values, until none are left. The rows cover the
/// cells given and no other coherent cell: nothing is folded on a guess.
fn fold(cells: &HashMap<Cell, Outcome>, order: &[usize]) -> Vec<Row> {
    let mut rows: Vec<Row> = cells.iter().map(|(c, o)| (c.map(|v| 1u16 << v), *o)).collect();
    loop {
        let before = rows.len();
        for &d in order {
            let mut groups: HashMap<(Pattern, Outcome), u16> = HashMap::new();
            for (p, outcome) in &rows {
                let mut rest = *p;
                rest[d] = 0;
                *groups.entry((rest, *outcome)).or_default() |= p[d];
            }
            rows = groups
                .into_iter()
                .map(|((mut p, outcome), values)| {
                    p[d] = values;
                    (p, outcome)
                })
                .collect();
        }
        if rows.len() == before {
            break;
        }
    }
    rows.sort_by_key(|(p, _)| {
        p.map(|mask| mask.trailing_zeros() as u16 * 256 + mask.count_ones() as u16)
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_reads_back_as_the_facts_it_was_made_from() {
        let all = asks().cells();
        assert!(all.len() > 10_000, "{}", all.len());
        for c in all.iter().step_by(97) {
            assert_eq!(cell(&facts(c)), *c);
        }
        let all = proposals().cells();
        assert!(all.len() > 10_000, "{}", all.len());
        for c in all.iter().step_by(97) {
            assert_eq!(proposal_cell(&proposal(c)), *c);
        }
    }

    #[test]
    fn folding_keeps_every_cell_and_its_outcome() {
        for space in [asks(), proposals()] {
            let all: HashMap<Cell, Outcome> =
                space.cells().into_iter().step_by(7).map(|c| (c, (space.ruled)(&c))).collect();
            let rows = fold(&all, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
            assert!(rows.len() < all.len());
            assert_eq!(space.expand(&space.parse(&space.render(&rows))), all);
        }
    }

    /// For a change to a file's format alone: fold it again, the same cells
    /// and outcomes, with no probe run.
    /// Names an intended change to a table, cell by cell: `HAND_RULE_WAS` and
    /// `HAND_RULE_IS` are two files of the space `HAND_RULE_SPACE` (`asks` or
    /// `proposals`). Run with `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn name_the_cells_that_differ() {
        let read = |name: &str| std::fs::read_to_string(std::env::var(name).unwrap()).unwrap();
        let space = match std::env::var("HAND_RULE_SPACE").unwrap().as_str() {
            "asks" => asks(),
            _ => proposals(),
        };
        let was = space.expand(&space.parse(&read("HAND_RULE_WAS")));
        let is = space.expand(&space.parse(&read("HAND_RULE_IS")));
        // A file written before the space grew has no row for the new cells.
        for (cell, after) in &is {
            match was.get(cell) {
                Some(before) => {
                    for line in space.differences(before, after) {
                        println!("{line}\t{}", space.words(cell));
                    }
                }
                None => println!("new\t{}", space.words(cell)),
            }
        }
        assert!(was.keys().all(|cell| is.contains_key(cell)), "a cell was dropped");
    }

    /// Names where a surface and its writer part: every cell of
    /// `HAND_RULE_SPACE` whose `HAND_RULE_OFFER` column is not its
    /// `HAND_RULE_ADMIT` column, with the acts offered and refused, and
    /// those admitted and not offered. Run with `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn name_the_cells_a_surface_and_its_writer_part_in() {
        let (space, name) = match std::env::var("HAND_RULE_SPACE").unwrap().as_str() {
            "asks" => (asks(), "asks"),
            _ => (proposals(), "proposals"),
        };
        let path = format!("{}/testdata/hand_rule_{name}.tsv", env!("CARGO_MANIFEST_DIR"));
        let at = |var: &str| {
            let column = std::env::var(var).unwrap();
            space.outcomes.iter().position(|o| *o == column).expect("an outcome column")
        };
        let (offer, admit) = (at("HAND_RULE_OFFER"), at("HAND_RULE_ADMIT"));
        for (cell, out) in space.expand(&space.parse(&std::fs::read_to_string(path).unwrap())) {
            let (refused, hidden) = (out[offer].beyond(out[admit]), out[admit].beyond(out[offer]));
            if !refused.is_empty() {
                println!("offered, refused: {refused:?}\t{}", space.words(&cell));
            }
            if !hidden.is_empty() {
                println!("admitted, not offered: {hidden:?}\t{}", space.words(&cell));
            }
        }
    }

    #[test]
    #[ignore]
    fn refold_the_files() {
        for (space, name) in [(asks(), "asks"), (proposals(), "proposals")] {
            let path = format!("{}/testdata/hand_rule_{name}.tsv", env!("CARGO_MANIFEST_DIR"));
            let text = std::fs::read_to_string(&path).unwrap();
            let cells = space.expand(&space.parse(&text));
            let rows = space.compress(&cells);
            assert_eq!(space.expand(&rows), cells);
            std::fs::write(&path, space.file(&rows)).unwrap();
            eprintln!("{name}: {} cells in {} rows", cells.len(), rows.len());
        }
    }
}
