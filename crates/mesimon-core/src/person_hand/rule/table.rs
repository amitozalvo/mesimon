//! The rule's cell space and its table file, for the tests that pin the
//! rule: core's walk of every cell and the daemon's probe of the real entry
//! points. No product code reads this.

use super::{allowed, shown_on_phone, Acts, Caller, Facts, Kind, Last, Seat, Sent};
use crate::person_hand::HandStatus;
use std::collections::HashMap;

pub const WIDTH: usize = 12;
/// One value per column.
pub type Cell = [u8; WIDTH];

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

fn status(word: &str) -> HandStatus {
    HandStatus::from(if word == "unset" { "" } else { word })
}

/// Each column's name and its values' words.
pub fn columns() -> [(&'static str, Vec<&'static str>); WIDTH] {
    let yes_no = || NO_YES.to_vec();
    [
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
    ]
}

pub fn facts(c: &Cell) -> Facts {
    Facts {
        kind: Kind::ALL[c[0] as usize],
        status: status(STATUSES[c[1] as usize]),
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
    }
}

pub fn cell(f: &Facts) -> Cell {
    let at = |all: &[&str], word: &str| all.iter().position(|w| *w == word).unwrap() as u8;
    let word = match &f.status {
        HandStatus::Unset => "unset",
        HandStatus::Other(_) => "other",
        known => known.as_str(),
    };
    [
        f.kind as u8,
        at(&STATUSES, word),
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
    ]
}

/// Whether the daemon can gather these facts together. The rest of the raw
/// product names no state of a board.
pub fn coherent(f: &Facts) -> bool {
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
}

/// A row's cells: per column, the set of values it takes, as a bit mask.
pub type Pattern = [u16; WIDTH];

fn sizes() -> Cell {
    columns().map(|(_, words)| words.len() as u8)
}

/// Visit the coherent cells of `pattern` until `visit` says stop.
fn each(pattern: &Pattern, visit: &mut dyn FnMut(&Cell) -> bool) -> bool {
    fn walk(p: &Pattern, c: &mut Cell, d: usize, visit: &mut dyn FnMut(&Cell) -> bool) -> bool {
        if d == WIDTH {
            return coherent(&facts(c)) && visit(c);
        }
        (0..16u8).filter(|v| p[d] & (1 << v) != 0).any(|v| {
            c[d] = v;
            walk(p, c, d + 1, visit)
        })
    }
    walk(pattern, &mut [0; WIDTH], 0, visit)
}

/// A row's first coherent cell.
pub fn first(pattern: &Pattern) -> Option<Cell> {
    let mut found = None;
    each(pattern, &mut |c| {
        found = Some(*c);
        true
    });
    found
}

/// Every coherent cell, in column order.
pub fn cells() -> Vec<Cell> {
    let mut all = Vec::new();
    each(&sizes().map(|n| (1 << n) - 1), &mut |c| {
        all.push(*c);
        false
    });
    all
}

/// What one cell allows and shows, by caller. The board's own offer is not
/// probed yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Outcome {
    pub board_admit: Acts,
    pub v1_admit: Acts,
    pub v1_offer: Acts,
    pub phone_admit: Acts,
    pub phone_offer: Acts,
}

impl Outcome {
    pub const NAMES: [&'static str; 5] =
        ["board.admit", "phone-v1.admit", "phone-v1.offer", "phone.admit", "phone.offer"];
    pub fn sets(&self) -> [Acts; 5] {
        [self.board_admit, self.v1_admit, self.v1_offer, self.phone_admit, self.phone_offer]
    }
}

/// What the rule says of a cell.
pub fn ruled(f: &Facts) -> Outcome {
    Outcome {
        board_admit: allowed(f, Caller::Board),
        v1_admit: allowed(f, Caller::PhoneV1),
        v1_offer: shown_on_phone(f, false),
        phone_admit: allowed(f, Caller::Phone),
        phone_offer: shown_on_phone(f, true),
    }
}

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

/// The file's rows. A column holds one value, several joined by `|`, or `*`
/// for any; `#` starts a comment line.
pub fn parse(text: &str) -> Vec<Row> {
    let columns = columns();
    let mut rows = Vec::new();
    for line in text.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields[0] == columns[0].0 {
            continue;
        }
        assert_eq!(fields.len(), WIDTH + 5, "{line}");
        let mut p = [0u16; WIDTH];
        for (d, (name, words)) in columns.iter().enumerate() {
            if fields[d] == "*" {
                p[d] = (1 << words.len()) - 1;
                continue;
            }
            for word in fields[d].split('|') {
                let found = words.iter().position(|w| *w == word);
                p[d] |= 1 << found.unwrap_or_else(|| panic!("no {name} {word:?}"));
            }
        }
        let set = |i: usize| acts(fields[WIDTH + i]);
        rows.push((
            p,
            Outcome {
                board_admit: set(0),
                v1_admit: set(1),
                v1_offer: set(2),
                phone_admit: set(3),
                phone_offer: set(4),
            },
        ));
    }
    rows
}

pub fn render(rows: &[Row]) -> String {
    let columns = columns();
    let names = columns.iter().map(|(name, _)| *name).chain(Outcome::NAMES);
    let mut out = names.collect::<Vec<_>>().join("\t");
    out.push('\n');
    for (p, outcome) in rows {
        let words = (0..WIDTH).map(|d| {
            let all = &columns[d].1;
            if p[d] == (1 << all.len()) - 1 {
                return "*".to_string();
            }
            let held = all.iter().enumerate().filter(|(v, _)| p[d] & (1 << v) != 0);
            held.map(|(_, w)| *w).collect::<Vec<_>>().join("|")
        });
        let sets = outcome.sets().map(|set| format!("{set:?}"));
        out.push_str(&words.chain(sets).collect::<Vec<_>>().join("\t"));
        out.push('\n');
    }
    out
}

/// Every coherent cell the rows cover. A cell two rows cover is a broken
/// table: each cell has exactly one row.
pub fn expand(rows: &[Row]) -> HashMap<Cell, Outcome> {
    let mut map = HashMap::new();
    for (pattern, outcome) in rows {
        each(pattern, &mut |c| {
            assert!(map.insert(*c, *outcome).is_none(), "two rows cover {:?}", facts(c));
            false
        });
    }
    map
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

/// The fewest rows a handful of column orders finds for `cells`.
pub fn compress(cells: &HashMap<Cell, Outcome>) -> Vec<Row> {
    let orders = (0..WIDTH).flat_map(|turn| {
        let forward: Vec<usize> = (0..WIDTH).map(|d| (d + turn) % WIDTH).collect();
        let backward = forward.iter().rev().copied().collect();
        [forward, backward]
    });
    orders.map(|order| fold(cells, &order)).min_by_key(Vec::len).expect("twenty-four orders")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_reads_back_as_the_facts_it_was_made_from() {
        let all = cells();
        assert!(all.len() > 10_000, "{}", all.len());
        for c in all.iter().step_by(97) {
            assert_eq!(cell(&facts(c)), *c);
        }
    }

    #[test]
    fn folding_keeps_every_cell_and_its_outcome() {
        let all: HashMap<Cell, Outcome> =
            cells().into_iter().step_by(7).map(|c| (c, ruled(&facts(&c)))).collect();
        let rows = fold(&all, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]);
        assert!(rows.len() < all.len());
        assert_eq!(expand(&parse(&render(&rows))), all);
    }

    /// For a change to the file's format alone: fold it again, the same cells
    /// and outcomes, with no probe run.
    #[test]
    #[ignore]
    fn refold_the_file() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/hand_rule_asks.tsv");
        let text = std::fs::read_to_string(path).unwrap();
        let cells = expand(&parse(&text));
        let rows = compress(&cells);
        assert_eq!(expand(&rows), cells);
        let head: String =
            text.lines().filter(|l| l.starts_with('#')).map(|l| format!("{l}\n")).collect();
        std::fs::write(path, format!("{head}{}", render(&rows))).unwrap();
        eprintln!("{} cells in {} rows", cells.len(), rows.len());
    }
}
