//! The board's fuzzy search (T-349) — ranking, nothing else. The picker's
//! keys are `keymap::Scope::Search` and its pixels are `tui/src/ui/search.rs`;
//! what lives here is the pure question "which tickets does this query mean,
//! and in what order".
//!
//! **The matcher is `nucleo-matcher`, not ours.** It is the engine behind
//! Helix's picker: fzf's v2 scoring (Smith-Waterman with the word-boundary,
//! camelCase and path-separator bonuses), unicode normalisation, and — the
//! part that is hard to write and easy to get subtly wrong — the match
//! *indices*, so the picker can underline the characters the query actually
//! landed on.
//!
//! **A word is a substring, and case never matters** (T-882). The grammar is
//! fzf's `--exact` mode: space-separated words are ANDed, each one must
//! appear whole somewhere in the row, `^foo` and `foo$` anchor, `!foo`
//! excludes, and `'foo` is the one that goes fuzzy (fzf's "unquote"). Fuzzy
//! by default was the T-349 call and it was wrong for a board: `promo` over
//! 749 cards matched 224 of them on scattered letters and ranked "Design
//! Shin's Garden" first, and smart case made `Promo` and `promo` two
//! different searches. A reader typing into `/` types words, not
//! abbreviations of file paths, and a word either is in the title or it is
//! not.
//!
//! **The row IS the haystack.** A hit is scored against the exact text the
//! picker draws — key, title, column, tags — so a highlighted character is
//! always one the reader can see, and there is no hidden field that explains
//! why a card matched. That is the whole reason [`Hit`] carries the three
//! fields split out rather than one string: matching wants them joined,
//! drawing wants them apart, and splitting the indices at the join is cheaper
//! and more honest than matching three times.
//!
//! **A note is searched by the line, and the line is drawn** (T-882). A
//! ticket whose row does not match is still a hit when one line of one of
//! its notes does — the whole query on that one line, grep's rule — and the
//! hit carries that line as an [`Excerpt`] the picker draws under the row,
//! lit where the words landed, so the rule above holds: what explains the
//! hit is on the screen. The bodies are not on the snapshot; the picker
//! fetches them (`App::poll_bodies`) and hands them in as [`Bodies`]. Row
//! hits rank above note hits inside a tier: the ticket's name outranks a
//! line somebody wrote under it.
//!
//! **Archived tickets rank below live ones, never among them** (user, T-349).
//! A hard tier rather than a score penalty: a penalty makes "where did that
//! ticket go" a question about weights, and the answer has to be "keep
//! scrolling", which a tier says once.
//!
//! The picker keeps the ordered searchable rows between snapshots. Sessions,
//! usage and other board activity do not change those rows. Large searches
//! rank an immutable copy of the rows and corpus off the input thread.

use std::collections::HashMap;

use nucleo_matcher::pattern::{Atom, AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::board::{Board, Ticket};

/// A query that matches a ticket's short key outright wins its tier. Typing
/// `T-3` is a jump, not a search, and `T-3` substring-matches `T-34` too.
const EXACT_KEY: u32 = 1_000_000;

/// One field of a row: the text, and which of ITS characters matched.
/// Indices are character offsets into `text`, sorted and deduplicated.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Field {
    pub text: String,
    pub matched: Vec<u32>,
}

/// The mark a windowed excerpt opens with: one character, never lit.
pub const CUT: char = '…';

impl Field {
    /// Is the character at `i` (a char offset) one the query matched?
    pub fn is_match(&self, i: usize) -> bool {
        self.matched.binary_search(&(i as u32)).is_ok()
    }

    /// This field cut to open near its first match, for a line too long for
    /// its column: a note line can run to hundreds of characters with the
    /// word at the end, and a row that shows its first `width` characters
    /// shows a line with nothing lit on it. Untouched when the first match
    /// already sits inside the first `width` characters; otherwise the text
    /// restarts about a third of the way before the match, at a word
    /// boundary where one is near, behind a [`CUT`] mark that is not part
    /// of the haystack and never lights.
    pub fn windowed(&self, width: usize) -> Field {
        let Some(&first) = self.matched.first() else { return self.clone() };
        let first = first as usize;
        if first + 1 < width {
            return self.clone();
        }
        let mut start = first.saturating_sub(width / 3);
        let chars: Vec<char> = self.text.chars().collect();
        if let Some(space) = (start..first.min(start + 12)).find(|&i| chars[i] == ' ') {
            start = space + 1;
        }
        let text = std::iter::once(CUT).chain(chars[start..].iter().copied()).collect();
        let matched = self
            .matched
            .iter()
            .filter(|&&i| i as usize >= start)
            .map(|&i| i - start as u32 + 1)
            .collect();
        Field { text, matched }
    }
}

/// One note's body as the search reads it: its lines, scrubbed for cells
/// once at the fetch rather than on every keystroke, blank lines dropped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Body {
    lines: Vec<Line>,
}

/// One line of a note, with the copy the precheck reads: every character
/// through [`fold`], so a plain `contains` of the folded needle can refuse
/// the line before the matcher is asked. The fold is the matcher's own
/// lowercasing and normalisation, so a line it refuses is one the matcher
/// would have refused: a necessary condition, never the verdict. On the
/// author's board (19,000 lines) it took a debug build's note pass from
/// 150 ms a keystroke to a few.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    text: String,
    folded: String,
}

/// A character as the matcher compares it under `CaseMatching::Ignore` and
/// `Normalization::Smart`: lowercased, then its diacritics shed (`É` → `e`).
/// An ASCII character skips the matcher's tables (T-1293), which fold it to
/// its ASCII lowercase all the same (`ascii_folds_as_the_matcher_does`):
/// 88 % of the author's note lines are ASCII, and the tables were 1 s of a
/// debug build's first keystroke over 52,000 lines.
fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    nucleo_matcher::chars::normalize(nucleo_matcher::chars::to_lower_case(c))
}

impl Body {
    pub fn new(text: &str) -> Self {
        let lines = text
            .lines()
            .map(|l| crate::text::scrub_cells(l, false).trim().to_string())
            .filter(|l| !l.is_empty())
            .map(|text| Line { folded: text.chars().map(fold).collect(), text })
            .collect();
        Self { lines }
    }
}

/// Where the ranker finds a note's body by its id. The picker's cache
/// (`App::bodies`); `()` for a caller with none, which searches rows alone.
pub trait Bodies {
    /// The note's body at `rev`: a live cache can receive bodies ahead of or
    /// behind its snapshot.
    fn body_at(&self, note: ulid::Ulid, rev: u64) -> Option<&Body>;
}

impl Bodies for () {
    fn body_at(&self, _: ulid::Ulid, _: u64) -> Option<&Body> {
        None
    }
}

impl Bodies for HashMap<ulid::Ulid, Body> {
    fn body_at(&self, note: ulid::Ulid, _: u64) -> Option<&Body> {
        self.get(&note)
    }
}

/// The note line a hit was found on, when its row was not where the query
/// landed: which note, and the line with the matched characters marked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Excerpt {
    pub note: ulid::Ulid,
    pub line: Field,
}

/// One row of the picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub id: ulid::Ulid,
    /// The ticket's short key (`T-12`).
    pub key: Field,
    pub title: Field,
    /// The column, then the tags, then `archived` or `snoozed` — the words
    /// that say where a card is without leaving the picker, and that a query
    /// can name: `review feature` narrows to exactly that.
    pub trail: Field,
    /// The note line that matched, for a hit whose row did not (T-882).
    pub excerpt: Option<Excerpt>,
    /// A matching pull request row, when the ticket row and notes did not match.
    pub pr: Option<Field>,
    pub archived: bool,
    pub score: u32,
}

/// Cached forge text associated with one ticket. Search never reads the forge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    pub ticket: ulid::Ulid,
    pub text: String,
}

/// Exactly the snapshot data a ranking can observe, in tie-break order.
/// Note revisions make an edit visible before its replacement body arrives.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Rows(Vec<Row>);

#[derive(Debug, PartialEq, Eq)]
struct Row {
    id: ulid::Ulid,
    short_key: String,
    title: String,
    trail: String,
    /// `short_key`, `title` and `trail` joined by the single space the picker
    /// draws between them, with each field's length in characters: built
    /// once per snapshot, not per keystroke.
    haystack: String,
    key_len: usize,
    title_len: usize,
    trail_len: usize,
    archived: bool,
    notes: Vec<(ulid::Ulid, u64)>,
    prs: Vec<String>,
}

impl Rows {
    pub fn new(board: &Board, archived: bool, prs: impl IntoIterator<Item = PullRequest>) -> Self {
        let mut by_ticket: HashMap<_, Vec<_>> = HashMap::new();
        for pr in prs {
            by_ticket.entry(pr.ticket).or_default().push(pr.text);
        }
        let live = board.sorted_columns().into_iter().flat_map(|c| board.column_tickets(&c.name));
        let rest = if archived { board.archived_tickets() } else { Vec::new() };
        Self(
            live.chain(rest)
                .map(|t| {
                    let short_key = t.short_key.clone();
                    let title = crate::text::scrub_cells(&t.title, false);
                    let trail = trail_of(t);
                    Row {
                        id: t.id,
                        haystack: format!("{short_key} {title} {trail}"),
                        key_len: short_key.chars().count(),
                        title_len: title.chars().count(),
                        trail_len: trail.chars().count(),
                        short_key,
                        title,
                        trail,
                        archived: t.is_archived(),
                        notes: t.notes.iter().map(|n| (n.id, n.rev)).collect(),
                        prs: by_ticket.remove(&t.id).unwrap_or_default(),
                    }
                })
                .collect(),
        )
    }
}

/// A reusable matcher. `Matcher::new` eagerly allocates ~135 KB of scoring
/// matrix, so one is kept for the life of the picker rather than minted per
/// keystroke — which is also what the crate's own documentation asks for.
pub struct Searcher {
    matcher: Matcher,
    pattern: Pattern,
    /// The pattern's positive, contiguous needles, folded: what a note line
    /// must contain whole before the matcher is asked.
    needles: Vec<String>,
    /// `Utf32Str`'s scratch, reused across every haystack in a pass.
    buf: Vec<char>,
    indices: Vec<u32>,
}

impl Default for Searcher {
    fn default() -> Self {
        Self::new()
    }
}

/// The query's words as atoms, in fzf's exact mode: a bare word is a
/// substring, `'word` is fuzzy, and `^`, `$` and `!` keep their meaning.
/// Case is ignored on every atom — `Promo`, `promo` and `PROMO` are one
/// search — and so is a word's normalisation (`é` finds `e`).
fn atoms(query: &str) -> Vec<Atom> {
    query
        .split_whitespace()
        .filter_map(|word| {
            let atom = match word.strip_prefix('\'') {
                Some(rest) => Atom::new(
                    rest,
                    CaseMatching::Ignore,
                    Normalization::Smart,
                    AtomKind::Fuzzy,
                    false,
                ),
                None => {
                    let mut atom = Atom::parse(word, CaseMatching::Ignore, Normalization::Smart);
                    if atom.kind == AtomKind::Fuzzy {
                        atom.kind = AtomKind::Substring;
                    }
                    atom
                }
            };
            (!atom.needle_text().is_empty()).then_some(atom)
        })
        .collect()
}

impl Searcher {
    pub fn new() -> Self {
        Self {
            matcher: Matcher::new(Config::DEFAULT),
            pattern: Pattern::default(),
            needles: Vec::new(),
            buf: Vec::new(),
            indices: Vec::new(),
        }
    }

    /// The board's tickets that `query` means, best first.
    ///
    /// An empty query matches everything at score 0, so the picker opens as
    /// the board's own list — live cards in board order, archived after them,
    /// newest archive first. That is not a special case in here; it is what
    /// `Pattern` with no atoms does, and leaning on it is what keeps "open
    /// the picker" and "clear the query" the same screen.
    pub fn rank(
        &mut self,
        board: &Board,
        query: &str,
        archived: bool,
        bodies: &dyn Bodies,
    ) -> Vec<Hit> {
        self.rank_rows(&Rows::new(board, archived, []), query, bodies)
    }

    /// Like `rank`, also searches the forge rows already cached by the picker.
    #[cfg(test)]
    pub fn rank_with_prs(
        &mut self,
        board: &Board,
        query: &str,
        archived: bool,
        bodies: &dyn Bodies,
        prs: &[PullRequest],
    ) -> Vec<Hit> {
        self.rank_rows(&Rows::new(board, archived, prs.iter().cloned()), query, bodies)
    }

    pub fn rank_rows(&mut self, rows: &Rows, query: &str, bodies: &dyn Bodies) -> Vec<Hit> {
        self.pattern.atoms = atoms(query);
        self.needles = self
            .pattern
            .atoms
            .iter()
            .filter(|a| !a.negative && a.kind != AtomKind::Fuzzy)
            .map(|a| a.needle_text().chars().map(fold).collect::<String>())
            .collect();
        let trimmed = query.trim();
        // The notes are asked only for a query that names something: `!foo`
        // alone matches every line that lacks it, which is every ticket.
        let notes = self.pattern.atoms.iter().any(|a| !a.negative);
        let mut out: Vec<(bool, u8, u32, usize, Hit)> = Vec::new();

        for (rank, t) in rows.0.iter().enumerate() {
            let hit = self
                .score(t, trimmed)
                .or_else(|| notes.then(|| self.pr_excerpt(t)).flatten())
                .or_else(|| notes.then(|| self.excerpt(t, bodies)).flatten());
            if let Some(hit) = hit {
                let tier = if hit.pr.is_some() {
                    1
                } else if hit.excerpt.is_some() {
                    2
                } else {
                    0
                };
                out.push((hit.archived, tier, hit.score, rank, hit));
            }
        }
        // Archived below live; inside a tier, the rows the query landed on
        // before PR/MR title hits, then note hits; then score and board order
        // second — so an empty query is the board, and equal scores never
        // shuffle between frames.
        out.sort_by(|a, b| {
            a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(b.2.cmp(&a.2)).then(a.3.cmp(&b.3))
        });
        out.into_iter().map(|(_, _, _, _, hit)| hit).collect()
    }

    fn pr_excerpt(&mut self, ticket: &Row) -> Option<Hit> {
        let mut best: Option<(u32, &String)> = None;
        for pr in &ticket.prs {
            let Some(score) =
                self.pattern.score(Utf32Str::new(pr, &mut self.buf), &mut self.matcher)
            else {
                continue;
            };
            if best.is_none_or(|(old, _)| score > old) {
                best = Some((score, pr));
            }
        }
        let (score, pr) = best?;
        let text = pr.clone();
        let mut matched = self.matched(&text);
        // Pattern indices are sparse for substring atoms in nucleo. Record
        // each positive contiguous needle's visible span explicitly.
        let folded: Vec<char> = text.chars().map(fold).collect();
        for needle in &self.needles {
            let needle: Vec<char> = needle.chars().collect();
            if needle.is_empty() {
                continue;
            }
            if let Some(at) = folded.windows(needle.len()).position(|window| window == needle) {
                matched.extend((at..at + needle.len()).map(|i| i as u32));
            }
        }
        matched.sort_unstable();
        matched.dedup();
        Some(Hit { pr: Some(Field { text, matched }), ..bare_hit(ticket, score) })
    }

    /// The pattern's character offsets into `text`, sorted, each once.
    fn matched(&mut self, text: &str) -> Vec<u32> {
        self.indices.clear();
        self.pattern.indices(
            Utf32Str::new(text, &mut self.buf),
            &mut self.matcher,
            &mut self.indices,
        );
        self.indices.sort_unstable();
        self.indices.dedup();
        std::mem::take(&mut self.indices)
    }

    fn score(&mut self, ticket: &Row, query: &str) -> Option<Hit> {
        let key = &ticket.short_key;
        let title = &ticket.title;
        let trail = &ticket.trail;
        // One haystack, joined by the single space the picker draws between
        // the fields, so a query may cross a field boundary the way the eye
        // does: `t-3 redirect` is one atom per word and both land.
        self.indices.clear();
        let score = self.pattern.indices(
            Utf32Str::new(&ticket.haystack, &mut self.buf),
            &mut self.matcher,
            &mut self.indices,
        )?;
        self.indices.sort_unstable();
        self.indices.dedup();

        // Split the indices back over the three fields. Every offset is a
        // CHARACTER offset — nucleo counts characters, and so does the draw.
        let (key_len, title_len) = (ticket.key_len, ticket.title_len);
        let title_at = key_len + 1;
        let trail_at = title_at + title_len + 1;
        let cut = |lo: usize, hi: usize| -> Vec<u32> {
            self.indices
                .iter()
                .filter(|i| (**i as usize) >= lo && (**i as usize) < hi)
                .map(|i| *i - lo as u32)
                .collect()
        };
        let hit = Hit {
            id: ticket.id,
            key: Field { matched: cut(0, key_len), text: key.clone() },
            title: Field { matched: cut(title_at, title_at + title_len), text: title.clone() },
            trail: Field {
                matched: cut(trail_at, trail_at + ticket.trail_len),
                text: trail.clone(),
            },
            excerpt: None,
            pr: None,
            archived: ticket.archived,
            score: score + exact_key_bonus(ticket, query),
        };
        Some(hit)
    }

    /// The ticket as a note hit: the best-scoring line across its notes,
    /// each line judged whole against the pattern. The row's fields are
    /// unlit — nothing in them matched, and a highlight that is not a match
    /// would be a lie the eye catches.
    fn excerpt(&mut self, ticket: &Row, bodies: &dyn Bodies) -> Option<Hit> {
        let mut best: Option<(u32, ulid::Ulid, &str)> = None;
        for &(note, rev) in &ticket.notes {
            let Some(body) = bodies.body_at(note, rev) else { continue };
            for line in &body.lines {
                if !self.needles.iter().all(|n| line.folded.contains(n.as_str())) {
                    continue;
                }
                let Some(score) =
                    self.pattern.score(Utf32Str::new(&line.text, &mut self.buf), &mut self.matcher)
                else {
                    continue;
                };
                if best.is_none_or(|(s, _, _)| score > s) {
                    best = Some((score, note, line.text.as_str()));
                }
            }
        }
        let (score, note, line) = best?;
        let matched = self.matched(line);
        Some(Hit {
            excerpt: Some(Excerpt { note, line: Field { text: line.to_string(), matched } }),
            ..bare_hit(ticket, score)
        })
    }
}

/// The ticket's row with nothing lit: a note or PR hit shows its match in
/// the excerpt, and a highlight in a field that did not match would be a
/// lie the eye catches.
fn bare_hit(ticket: &Row, score: u32) -> Hit {
    Hit {
        id: ticket.id,
        key: Field { text: ticket.short_key.clone(), matched: Vec::new() },
        title: Field { text: ticket.title.clone(), matched: Vec::new() },
        trail: Field { text: ticket.trail.clone(), matched: Vec::new() },
        excerpt: None,
        pr: None,
        archived: ticket.archived,
        score,
    }
}

/// The words under the title: where the card is, what it wears, and whether
/// it is off the board. All of them searchable, which is what makes `review`,
/// `feature` and `archived` filters without a grammar to learn.
fn trail_of(ticket: &Ticket) -> String {
    // The column in the register the board draws it in, so the word in the
    // row is the word on the screen behind it.
    let mut parts: Vec<String> = vec![ticket.column.to_uppercase()];
    parts.extend(ticket.tags.iter().map(|t| t.name.clone()));
    if ticket.is_archived() {
        parts
            .push(if ticket.snooze_until_secs().is_some() { "snoozed" } else { "archived" }.into());
    }
    parts.join(" ")
}

fn exact_key_bonus(ticket: &Row, query: &str) -> u32 {
    if !query.is_empty() && query.eq_ignore_ascii_case(&ticket.short_key) {
        EXACT_KEY
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Archived, Board, Column, TagRef, Ticket};
    use std::collections::HashMap;

    fn ulid_n(n: u128) -> ulid::Ulid {
        ulid::Ulid::from(n)
    }

    fn ticket(n: u128, key: &str, title: &str, column: &str) -> Ticket {
        Ticket {
            id: ulid_n(n),
            short_key: key.into(),
            title: title.into(),
            column: column.into(),
            order: format!("{n:04}"),
            created_at: "2026-09-01T00:00:00Z".into(),
            created_by: String::new(),
            created_from: None,
            entered_at: None,
            last_agent_wake_at: None,
            woke_at: None,
            manual_merge: false,
            execution_policy: Default::default(),
            workspace_defaulted: false,
            asks_sent: 0,
            ask_baseline: 0,
            first_ask_ms: None,
            ask_landing_id: Some(String::new()),
            prs_aside: Vec::new(),
            work_counts: Default::default(),
            tier: None,
            workspace: None,
            import_origin: None,
            assistant: Default::default(),
            envelope: None,
            raised: None,
            helper_hands: Vec::new(),
            open_hands: Vec::new(),
            closed_hands: Vec::new(),
            previous_column: None,
            picked: None,
            tags: Vec::new(),
            notes: Vec::new(),
            archived: None,
        }
    }

    fn board() -> Board {
        Board {
            columns: vec![Column::new("TODO", "a"), Column::new("REVIEW", "b")],
            tickets: vec![
                ticket(1, "T-1", "Fix auth redirect", "TODO"),
                ticket(2, "T-2", "Login page copy", "REVIEW"),
                ticket(3, "T-3", "Auth middleware", "REVIEW"),
            ],
            ..Board::default()
        }
    }

    fn archived(at: &str, until: Option<&str>) -> Archived {
        Archived {
            at: at.into(),
            by: "local".into(),
            until: until.map(Into::into),
            needs_you: false,
        }
    }

    fn keys(hits: &[Hit]) -> Vec<&str> {
        hits.iter().map(|h| h.key.text.as_str()).collect()
    }

    fn pr(ticket: u128, text: &str) -> PullRequest {
        PullRequest { ticket: ulid_n(ticket), text: text.into() }
    }

    /// The precheck is a necessary condition only while `fold` is the
    /// matcher's own fold: every ASCII character, taken the short way,
    /// lands where the matcher's tables put it (T-1293).
    #[test]
    fn ascii_folds_as_the_matcher_does() {
        for c in (0u8..128).map(char::from) {
            let tables = nucleo_matcher::chars::normalize(nucleo_matcher::chars::to_lower_case(c));
            assert_eq!(fold(c), tables, "{c:?}");
        }
        assert_eq!("Café ÉTÉ".chars().map(fold).collect::<String>(), "cafe ete");
    }

    #[test]
    fn an_empty_query_is_the_board_in_board_order() {
        let mut s = Searcher::new();
        let hits = s.rank(&board(), "", true, &());
        assert_eq!(keys(&hits), ["T-1", "T-2", "T-3"]);
        assert!(hits.iter().all(|h| h.score == 0));
        assert!(hits.iter().all(|h| h.key.matched.is_empty() && h.title.matched.is_empty()));
    }

    #[test]
    fn a_query_matches_across_the_fields_it_draws() {
        let mut s = Searcher::new();
        let hits = s.rank(&board(), "auth", true, &());
        assert_eq!(keys(&hits), ["T-1", "T-3"]);
        // The highlight lands on the title, at the characters the eye sees.
        let t3 = hits.iter().find(|h| h.key.text == "T-3").expect("T-3");
        assert_eq!(t3.title.matched, vec![0, 1, 2, 3]);
        assert!(t3.title.is_match(0) && !t3.title.is_match(4));
    }

    #[test]
    fn the_column_and_the_tags_are_searchable() {
        let mut b = board();
        b.tickets[0].tags.push(TagRef { name: "FEATURE".into(), group: 1 });
        let mut s = Searcher::new();
        assert_eq!(keys(&s.rank(&b, "review", true, &())), ["T-2", "T-3"]);
        // The row says the column the way the board does.
        assert!(s.rank(&b, "review", true, &())[0].trail.text.starts_with("REVIEW"));
        assert_eq!(keys(&s.rank(&b, "feature", true, &())), ["T-1"]);
        // Two words are ANDed, fzf's rule and telescope's.
        assert_eq!(keys(&s.rank(&b, "auth review", true, &())), ["T-3"]);
    }

    #[test]
    fn an_exact_short_key_wins_its_tier() {
        let mut b = board();
        b.tickets.push(ticket(4, "T-34", "Auth retries", "TODO"));
        let mut s = Searcher::new();
        // `T-3` fuzzy-matches `T-34` too, and it is the earlier card; the
        // ticket the reader NAMED is still first.
        assert_eq!(s.rank(&b, "T-3", true, &())[0].key.text, "T-3");
        assert_eq!(s.rank(&b, "t-3", true, &())[0].key.text, "T-3");
    }

    #[test]
    fn archived_tickets_rank_below_every_live_one() {
        let mut b = board();
        b.tickets[2].archived = Some(archived("@1757030400", None));
        let mut s = Searcher::new();
        // T-3's title is the better match for `auth`, and it still comes
        // second: the tier outranks the score.
        let hits = s.rank(&b, "auth", true, &());
        assert_eq!(keys(&hits), ["T-1", "T-3"]);
        assert!(hits[1].archived);
        assert!(hits[1].trail.text.ends_with("archived"));
        // And the word is searchable, which is the filter with no grammar.
        assert_eq!(keys(&s.rank(&b, "archived", true, &())), ["T-3"]);
        // Excluded, it is not there at all.
        assert_eq!(keys(&s.rank(&b, "auth", false, &())), ["T-1"]);
        assert!(s.rank(&b, "archived", false, &()).is_empty());
    }

    #[test]
    fn a_snoozed_ticket_says_snoozed() {
        let mut b = board();
        b.tickets[1].archived = Some(archived("@1757030400", Some("@1758326400")));
        let mut s = Searcher::new();
        assert_eq!(keys(&s.rank(&b, "snoozed", true, &())), ["T-2"]);
        assert!(s.rank(&b, "archived", true, &()).is_empty());
    }

    #[test]
    fn fzf_syntax_reaches_the_query() {
        let mut b = board();
        b.tickets.push(ticket(4, "T-4", "Authorise the webhook", "TODO"));
        let mut s = Searcher::new();
        // The exclusion, and the anchor.
        let hits = s.rank(&b, "auth !middleware", true, &());
        assert_eq!(keys(&hits), ["T-1", "T-4"]);
        assert_eq!(keys(&s.rank(&b, "^t-4", true, &())), ["T-4"]);
        // `$` anchors on the row's end, and the row ends in the trail.
        assert_eq!(keys(&s.rank(&b, "todo$", true, &())), ["T-1", "T-4"]);
    }

    /// A word is a substring (T-882): `fat` is not in "Fix auth redirect",
    /// however many of its letters are, and `'fat` is the one that asks for
    /// them scattered. Fuzzy by default matched 224 of 749 real cards on
    /// `promo` and ranked a garden first.
    #[test]
    fn a_word_is_a_substring_and_a_quote_makes_it_fuzzy() {
        let mut s = Searcher::new();
        assert!(s.rank(&board(), "fat", true, &()).is_empty());
        assert_eq!(keys(&s.rank(&board(), "'fat", true, &())), ["T-1"]);
        // A fuzzy word still lights the characters it landed on.
        let hit = &s.rank(&board(), "'fat", true, &())[0];
        assert_eq!(hit.title.matched.len(), 3, "{:?}", hit.title);
    }

    /// Case never matters (T-882): smart case made `Promo` and `promo` two
    /// searches, and a title's capital is not something a reader remembers.
    #[test]
    fn case_never_matters() {
        let mut s = Searcher::new();
        for q in ["auth", "Auth", "AUTH", "aUtH"] {
            assert_eq!(keys(&s.rank(&board(), q, true, &())), ["T-1", "T-3"], "{q}");
        }
        assert_eq!(keys(&s.rank(&board(), "Review", true, &())), ["T-2", "T-3"]);
    }

    fn bodies() -> HashMap<ulid::Ulid, Body> {
        let mut m = HashMap::new();
        m.insert(
            ulid_n(90),
            Body::new(
                "# Built\n\nFive never-expiring codes minted, labelled `friend-1` … `friend-5`.\n",
            ),
        );
        m.insert(ulid_n(91), Body::new("Repro\n\n1. open the board\n2. press p\n"));
        m
    }

    fn noted() -> Board {
        let mut b = board();
        let meta = |n: u128| crate::board::NoteMeta {
            id: ulid_n(n),
            name: String::new(),
            rev: 1,
            created_at: "@1".into(),
            created_by: "local".into(),
            edited_at: "@1".into(),
            edited_by: "local".into(),
            helper: None,
            artifact: None,
        };
        b.tickets[1].notes.push(meta(90));
        b.tickets[1].notes.push(meta(91));
        b
    }

    /// A ticket is a hit when one line of one of its notes holds the whole
    /// query (T-882), and the hit carries that line, lit where the words
    /// landed, so the picker can show why the row is there.
    #[test]
    fn a_note_line_is_a_hit_and_the_hit_carries_the_line() {
        let b = noted();
        let mut s = Searcher::new();
        let hits = s.rank(&b, "friend codes", true, &bodies());
        assert_eq!(keys(&hits), ["T-2"]);
        let ex = hits[0].excerpt.as_ref().expect("an excerpt");
        assert_eq!(ex.note, ulid_n(90));
        assert!(ex.line.text.starts_with("Five never-expiring codes"), "{:?}", ex.line.text);
        assert!(ex.line.is_match(ex.line.text.find("codes").unwrap()));
        assert!(ex.line.is_match(ex.line.text.find("friend").unwrap()));
        // The row itself is unlit: nothing in it matched.
        assert!(hits[0].title.matched.is_empty() && hits[0].trail.matched.is_empty());
        // Two words on two different lines are not one line: grep's rule.
        assert!(s.rank(&b, "friend board", true, &bodies()).is_empty());
        // Without bodies, no excerpt and no hit.
        assert!(s.rank(&b, "friend", true, &()).is_empty());
    }

    #[test]
    fn pull_request_number_title_repo_state_and_url_are_searchable_and_highlighted() {
        let mut b = board();
        let rows = [
            pr(1, "#812 Add auth redirects acme/service open https://github.com/acme/service/pull/812"),
            pr(2, "!44 Login copy acme/web merged https://gitlab.com/acme/web/-/merge_requests/44"),
        ];
        let mut s = Searcher::new();
        for (query, expected) in [
            ("812", "T-1"),
            ("redirects", "T-1"),
            ("service", "T-1"),
            ("open", "T-1"),
            ("gitlab.com", "T-2"),
            ("merged", "T-2"),
        ] {
            let hits = s.rank_with_prs(&b, query, true, &(), &rows);
            assert_eq!(keys(&hits), [expected], "{query}");
            let field = hits[0].pr.as_ref().expect("visible PR/MR match row");
            let byte_at =
                field.text.to_lowercase().find(&query.to_lowercase()).expect("matched query");
            let char_at = field.text[..byte_at].chars().count();
            assert!(field.is_match(char_at), "{query} should highlight its visible text");
            assert!(hits[0].excerpt.is_none());
        }
        b.tickets[0].title = "Add auth redirects".into();
        assert_eq!(keys(&s.rank_with_prs(&b, "redirects", true, &(), &rows)), ["T-1"]);
    }

    #[test]
    fn pull_request_hits_rank_after_ticket_rows_before_notes_and_preserve_note_hits() {
        let mut b = noted();
        b.tickets[0].title = "friend codes".into();
        b.tickets[0].column = "TODO".into();
        b.tickets[0].tags.clear();
        let prs = [pr(1, "friend codes in PR #812"), pr(3, "friend codes in MR !44")];
        let mut s = Searcher::new();
        let hits = s.rank_with_prs(&b, "friend codes", true, &bodies(), &prs);
        assert_eq!(keys(&hits), ["T-1", "T-3", "T-2"]);
        assert!(
            hits.iter().any(|h| h.key.text == "T-1" && h.pr.is_none() && h.excerpt.is_none()),
            "ticket row match stays ahead of PR hits"
        );
        assert!(hits[1].pr.is_some() && hits[1].excerpt.is_none(), "PR/MR hit precedes note hit");
        assert!(hits[2].pr.is_none() && hits[2].excerpt.is_some(), "note hit remains available");
        assert!(hits[1].pr.as_ref().unwrap().is_match(0));
        assert_eq!(keys(&s.rank(&b, "friend codes", true, &bodies())), ["T-1", "T-2"]);
    }

    /// The precheck is the matcher's own fold: an ASCII word finds its
    /// accented spelling on a note line, in any case, as the matcher would.
    #[test]
    fn the_note_precheck_refuses_nothing_the_matcher_takes() {
        let mut b = noted();
        b.tickets[1].notes.push(crate::board::NoteMeta {
            id: ulid_n(92),
            name: String::new(),
            rev: 1,
            created_at: "@1".into(),
            created_by: "local".into(),
            edited_at: "@1".into(),
            edited_by: "local".into(),
            helper: None,
            artifact: None,
        });
        let mut bodies = bodies();
        bodies.insert(ulid_n(92), Body::new("Le CAFÉ du coin, ouvert tôt.\n"));
        let mut s = Searcher::new();
        for q in ["cafe", "Café", "CAFÉ du", "tot"] {
            let hits = s.rank(&b, q, true, &bodies);
            assert_eq!(keys(&hits), ["T-2"], "{q}");
            assert_eq!(hits[0].excerpt.as_ref().map(|e| e.note), Some(ulid_n(92)), "{q}");
        }
    }

    /// Inside a tier the rows the query landed on come before the notes it
    /// landed in, whatever the scores say.
    #[test]
    fn a_row_hit_outranks_a_note_hit() {
        let mut b = noted();
        b.tickets[2].title = "The board".into();
        let mut s = Searcher::new();
        let hits = s.rank(&b, "board", true, &bodies());
        assert_eq!(keys(&hits), ["T-3", "T-2"]);
        assert!(hits[0].excerpt.is_none() && hits[1].excerpt.is_some());
        // An exclusion alone asks nothing of the notes: every line lacks
        // something, and that is not a reason to list every ticket.
        let hits = s.rank(&b, "!auth", true, &bodies());
        assert_eq!(keys(&hits), ["T-2", "T-3"]);
        assert!(hits.iter().all(|h| h.excerpt.is_none()));
    }

    /// A long line opens near its first match, behind the cut mark, and the
    /// indices move with the text; a short one is left as it is.
    #[test]
    fn a_windowed_field_opens_near_its_first_match() {
        let text = "one two three four five six seven eight nine ten eleven twelve thirteen";
        let at = text.find("twelve").unwrap() as u32;
        let f = Field { text: text.into(), matched: (at..at + 6).collect() };
        let w = f.windowed(30);
        assert!(w.text.starts_with(CUT), "{:?}", w.text);
        // Restarted at a word boundary, the cut mark in front of it.
        assert!(w.text[CUT.len_utf8()..].starts_with("eleven twelve"), "{:?}", w.text);
        let lit: String =
            w.text.chars().enumerate().filter(|(i, _)| w.is_match(*i)).map(|(_, c)| c).collect();
        assert_eq!(lit, "twelve");
        assert!(!w.is_match(0), "the cut mark is never lit");
        // Fits: untouched.
        assert_eq!(f.windowed(80), f);
        let none = Field { text: text.into(), matched: Vec::new() };
        assert_eq!(none.windowed(10), none);
    }

    #[test]
    fn a_query_nothing_matches_is_empty_and_not_everything() {
        let mut s = Searcher::new();
        assert!(s.rank(&board(), "zzzzzz", true, &()).is_empty());
    }

    #[test]
    fn a_multi_line_title_is_flattened_before_it_is_matched() {
        let mut b = board();
        b.tickets[0].title = "Fix auth\nredirect".into();
        let mut s = Searcher::new();
        let hits = s.rank(&b, "auth", true, &());
        assert!(!hits[0].title.text.contains('\n'), "{:?}", hits[0].title.text);
    }

    /// Not an assertion about wall clock — a printed number, so the figures
    /// in the module header are ones someone can check. A timing assertion
    /// here would be a flake on a loaded machine and would measure the
    /// machine rather than the code.
    #[test]
    #[ignore = "prints a timing; run with --ignored"]
    fn how_long_a_big_board_takes() {
        let mut b = board();
        b.tickets.clear();
        for n in 0..500u128 {
            let mut t = ticket(n + 10, &format!("T-{n}"), "Fix the auth redirect loop", "TODO");
            t.tags.push(TagRef { name: "FEATURE".into(), group: 1 });
            b.tickets.push(t);
        }
        let mut s = Searcher::new();
        for q in ["", "auth", "fix auth red", "zzzz"] {
            let t0 = std::time::Instant::now();
            let mut hits = 0;
            for _ in 0..100 {
                hits = s.rank(&b, q, true, &()).len();
            }
            println!(
                "{:>14} {:>5} hits {:>8.1}µs",
                format!("{q:?}"),
                hits,
                t0.elapsed().as_micros() as f64 / 100.0
            );
        }
    }

    /// The notes' pass: the author's board's shape (700 notes, 18,500
    /// lines), every line judged, printed like the one above.
    #[test]
    #[ignore = "prints a timing; run with --ignored"]
    fn how_long_the_notes_take() {
        let mut b = board();
        b.tickets.clear();
        let mut bodies = HashMap::new();
        let line = "The daemon reads the transcript tail and the hook frames land as signals.\n";
        for n in 0..700u128 {
            let mut t = ticket(n + 10, &format!("T-{n}"), "Fix the auth redirect loop", "TODO");
            t.notes.push(crate::board::NoteMeta {
                id: ulid_n(n + 5000),
                name: String::new(),
                rev: 1,
                created_at: "@1".into(),
                created_by: "local".into(),
                edited_at: "@1".into(),
                edited_by: "local".into(),
                helper: None,
                artifact: None,
            });
            bodies.insert(ulid_n(n + 5000), Body::new(&line.repeat(26)));
            b.tickets.push(t);
        }
        let mut s = Searcher::new();
        for q in ["promo", "transcript", "hook frames land", "zzzz"] {
            let t0 = std::time::Instant::now();
            let mut hits = 0;
            for _ in 0..20 {
                hits = s.rank(&b, q, true, &bodies).len();
            }
            println!(
                "{:>20} {:>5} hits {:>8.1}µs",
                format!("{q:?}"),
                hits,
                t0.elapsed().as_micros() as f64 / 20.0
            );
        }
    }
}
