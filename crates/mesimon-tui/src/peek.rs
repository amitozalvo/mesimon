//! Transcript peek (board `p`): the cursor card's latest assistant text,
//! read straight from the session's transcript file. No daemon round-trip —
//! the snapshot already carries `transcript_path`, and the read is observe-
//! tier and read-only, so the single-writer rule (D22) is untouched.
//!
//! Cost model: the board redraws ~10/s (60/s through a glide) and asks per
//! OPEN card — every card with a transcript under `P` — so the draw's
//! steady cost is a `metadata()` call per open card per frame, unless the
//! entry was checked within `FRESH` (T-255), in which case it is a map
//! lookup. The 64 KiB tail re-reads only when the file's (len, mtime) moves. Since T-173 the cache is per PATH,
//! because `App::scan_spoke` reads every paned claude's transcript once a
//! second to learn whether it spoke (`Peek::reply_key`): one `metadata()`
//! per card per second at rest, and for a Running session — whose file
//! moves on every tool result — one reverse scan per second, 64 KiB (256 KiB
//! when the window holds neither reply nor prompt) plus a `serde_json`
//! parse per line walked. Ten busy agents cost the draw thread ~10–20 ms a
//! second. Entries for paths no session names any more are pruned there.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mesimon_core::board::{SessionKind, SessionRecord};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(crate) use mesimon_daemon::agents::AgentActivity as Doing;

/// A transcript's preview as the board draws it: the daemon's
/// `AgentPreview`, sanitized, with the card's words (`card_words`) worked
/// out once per read — a card asks per frame, and they are a markdown parse.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Peek {
    /// Markdown source for the message reader and link extraction.
    pub text: Option<String>,
    pub activity: Option<Doing>,
    /// The kind of `activity`'s call (T-1467): what the shin acts out.
    pub step: Option<mesimon_core::step::StepKind>,
    pub reply_key: Option<u64>,
    /// The short card's words, `None` exactly when `text` is.
    pub card: Option<String>,
    /// The date of the record `text` is from (`AgentPreview::said_ms`), for
    /// the live words' overlay (T-1111).
    pub said_ms: Option<u64>,
    /// Whether `text` is an intermediate thought summary rather than a reply
    /// spoken to the person (T-1536).
    pub thought: bool,
    /// First observation of these thought words, or the file's mtime on a
    /// cold read. agy's record date is when its planner step began.
    pub thought_arrived_ms: Option<u64>,
}

/// Read cache, one entry per transcript path. It was one slot — only the
/// cursor card peeked — until the spoke mark (T-173) made every paned
/// claude's transcript a once-a-second read; see the module doc for what
/// that costs.
#[derive(Default)]
pub(crate) struct PeekCache {
    entries: RefCell<HashMap<String, Entry>>,
    staged: RefCell<HashMap<String, Rc<Peek>>>,
    /// The file's peek with the record's live words laid over it (T-1111),
    /// by path: worked out once per (file read, words) pair, since the
    /// overlay's `card_words` is a markdown parse and a card asks per frame.
    overlays: RefCell<HashMap<String, Overlaid>>,
    // File reads the current screen depends on, including absent files.
    displayed: RefCell<HashMap<String, Displayed>>,
}

/// A file read the screen drew: the session's kind and the read, `None` when
/// the file was absent.
type Displayed = (SessionKind, Option<Rc<Peek>>);

struct Overlaid {
    /// The file read the overlay was laid on, held so its identity is its
    /// own: a dropped read's address could be a new read's.
    over: Rc<Peek>,
    /// The words it laid, by their arrival.
    said_at_ms: u64,
    peek: Rc<Peek>,
}

struct Entry {
    kind: SessionKind,
    len: u64,
    mtime_ms: u64,
    peek: Rc<Peek>,
    /// The read `peek` was sanitized from: the next read of the grown file
    /// resumes where it stood (T-755).
    read: mesimon_daemon::agents::PreviewRead,
    /// When the file was last stat'ed. A read under `FRESH` after it is
    /// answered from the entry without touching the disk.
    checked_at: Instant,
}

/// How long a stat stays good for. A reply lands on a card at most this
/// late — well inside the 1 s spoke scan, which already bounds how fresh
/// the card's verdict can be.
const FRESH: Duration = Duration::from_millis(250);

impl PeekCache {
    /// Sanitized preview of `path`, re-read only when the file's (len, mtime)
    /// changed since the cached read. Shared, not cloned: the board asks per
    /// open card per frame, and the reply text is the bulk of it.
    #[cfg(test)]
    pub(crate) fn peek(&self, path: &str) -> Option<Rc<Peek>> {
        self.peek_for(SessionKind::Claude, path)
    }

    pub(crate) fn peek_for(&self, kind: SessionKind, path: &str) -> Option<Rc<Peek>> {
        self.read(kind, path, true)
    }

    pub(crate) fn begin_frame(&self) {
        self.displayed.borrow_mut().clear();
    }

    pub(crate) fn displayed(&self, s: &SessionRecord) -> Option<Rc<Peek>> {
        let path = preview_path(s)?;
        let file = self.peek_for(s.kind, path);
        self.displayed.borrow_mut().insert(path.to_owned(), (s.kind, file.clone()));
        self.overlay(s, path, file?)
    }

    pub(crate) fn display_changed(&self) -> bool {
        self.displayed.borrow_mut().iter_mut().any(|(path, (kind, was))| {
            match (was.as_mut(), self.peek_for(*kind, path)) {
                (Some(old), Some(new)) => {
                    if Rc::ptr_eq(old, &new) {
                        false
                    } else if **old == *new {
                        // An equal re-read: keep the new `Rc` so the next
                        // pump stops at the pointer check.
                        *old = new;
                        false
                    } else {
                        true
                    }
                }
                (None, None) => false,
                _ => true,
            }
        })
    }

    /// A session's peek as the board draws it: its transcript's words with
    /// the sentence its mod heard live laid over them (T-1111,
    /// `SessionRecord::said`), until the file's copy is as new
    /// (`AgentPreview::with_said`, the one rule, shared with the phone).
    /// The step and the reply key stay the file's. `None` as `peek_for`.
    pub(crate) fn peek_of(&self, s: &SessionRecord) -> Option<Rc<Peek>> {
        let path = preview_path(s)?;
        let file = self.peek_for(s.kind, path)?;
        self.overlay(s, path, file)
    }

    fn overlay(&self, s: &SessionRecord, path: &str, file: Rc<Peek>) -> Option<Rc<Peek>> {
        let Some(said) = s.said.as_ref() else { return Some(file) };
        if let Some(o) = self.overlays.borrow().get(path) {
            if Rc::ptr_eq(&o.over, &file) && o.said_at_ms == said.at_ms {
                return Some(Rc::clone(&o.peek));
            }
        }
        // Compare the file and live words in the same source form.
        let clean = mesimon_core::board::Said { text: reply_source(&said.text), at_ms: said.at_ms };
        let laid = mesimon_daemon::agents::AgentPreview {
            text: file.text.clone(),
            activity: None,
            reply_key: file.reply_key,
            said_ms: file.said_ms,
            step: None,
            thought: file.thought,
            activity_row: None,
        }
        .with_said(Some(&clean));
        let peek = if laid.text == file.text && laid.thought == file.thought {
            Rc::clone(&file)
        } else {
            let text = laid.text;
            Rc::new(Peek {
                card: Some(card_words(&sanitize(&said.text))),
                text,
                activity: file.activity.clone(),
                step: file.step,
                reply_key: file.reply_key,
                said_ms: file.said_ms,
                thought: laid.thought,
                thought_arrived_ms: file.thought_arrived_ms.filter(|_| laid.thought),
            })
        };
        self.overlays.borrow_mut().insert(
            path.to_string(),
            Overlaid { over: file, said_at_ms: said.at_ms, peek: Rc::clone(&peek) },
        );
        Some(peek)
    }

    /// `peek_for` without the stat window: the once-a-second spoke scan
    /// (`App::scan_spoke`) always asks the disk, which is what makes it the
    /// bound on how late a reply can show. Its stat renews the entry, so the
    /// frames that follow it are the ones the window spares.
    pub(crate) fn peek_fresh(&self, kind: SessionKind, path: &str) -> Option<Rc<Peek>> {
        self.read(kind, path, false)
    }

    /// What a practice board's agent says (T-816): the scene's words for
    /// `path`, read in place of a transcript the practice board never has.
    pub(crate) fn stage(&self, path: &str, text: &str) {
        let peek = Peek {
            text: Some(reply_source(text)),
            activity: None,
            step: None,
            reply_key: None,
            card: Some(card_words(&sanitize(text))),
            said_ms: None,
            thought: false,
            thought_arrived_ms: None,
        };
        self.staged.borrow_mut().insert(path.to_string(), Rc::new(peek));
    }

    fn read(&self, kind: SessionKind, path: &str, windowed: bool) -> Option<Rc<Peek>> {
        if !kind.is_agent() {
            return None;
        }
        if let Some(p) = self.staged.borrow().get(path) {
            return Some(Rc::clone(p));
        }
        let now = Instant::now();
        let mut map = self.entries.borrow_mut();
        if windowed {
            if let Some(e) = map.get(path) {
                if e.kind == kind && now.duration_since(e.checked_at) < FRESH {
                    return Some(Rc::clone(&e.peek));
                }
            }
        }
        let meta = std::fs::metadata(path).ok()?;
        let len = meta.len();
        let mtime_ms = meta.modified().ok().and_then(mesimon_core::clock::epoch_ms).unwrap_or(0);
        if let Some(e) = map.get_mut(path) {
            if e.kind == kind && e.len == len && e.mtime_ms == mtime_ms {
                e.checked_at = now;
                return Some(Rc::clone(&e.peek));
            }
        }
        let prior = map.get(path).filter(|e| e.kind == kind);
        let read = mesimon_daemon::agents::read_preview_after(
            kind,
            Path::new(path),
            prior.map(|e| &e.read),
        )?;
        let raw = &read.preview;
        let thought_arrived_ms = raw.thought.then(|| match prior {
            Some(e) if e.read.preview.thought && e.read.preview.text == raw.text => {
                e.peek.thought_arrived_ms.unwrap_or(mtime_ms)
            }
            Some(_) => mesimon_core::clock::now_ms(),
            None => mtime_ms,
        });
        let peek = Rc::new(Peek {
            card: raw.text.as_deref().map(|text| card_words(&sanitize(text))),
            text: raw.text.as_deref().map(reply_source),
            activity: raw.activity.as_ref().map(|d| match d {
                // A step title is a row, never a block: flatten it here.
                Doing::Tool(t) => Doing::Tool(crate::text::one_line(&sanitize(t))),
                Doing::Thinking => Doing::Thinking,
            }),
            step: raw.step,
            reply_key: raw.reply_key,
            said_ms: raw.said_ms,
            thought: raw.thought,
            thought_arrived_ms,
        });
        map.insert(
            path.to_string(),
            Entry { kind, len, mtime_ms, peek: Rc::clone(&peek), read, checked_at: now },
        );
        Some(peek)
    }

    /// Drop every entry whose path `keep` refuses — the scan calls it with
    /// the set of transcripts the snapshot still names, so a session that
    /// left the board takes its 64 KiB of cached tail with it.
    pub(crate) fn retain(&self, keep: impl Fn(&str) -> bool) {
        self.entries.borrow_mut().retain(|p, _| keep(p));
        self.overlays.borrow_mut().retain(|p, _| keep(p));
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.borrow().len()
    }

    /// Age every stat past `FRESH`, so the next read goes to the disk — a
    /// test's stand-in for the 250 ms a real frame sequence would wait.
    #[cfg(test)]
    pub(crate) fn expire(&self) {
        let old = Instant::now() - FRESH * 2;
        for e in self.entries.borrow_mut().values_mut() {
            e.checked_at = old;
        }
    }
}

/// Provider-neutral preview location. Codex's normalized artifact is separate
/// from its native history; a Claude transcript only reaches the Claude reader.
pub(crate) fn preview_path(session: &SessionRecord) -> Option<&str> {
    session.agent_preview_path.as_deref().or(session.transcript_path.as_deref())
}

/// Strip what a card row must never carry: control chars and the
/// drawn-structure range 0x2500–0x259F,
/// which the L1 law bans anywhere on the board and which transcript text is
/// full of the moment the agent prints a table. Also dropped: the invisible
/// width hazards — VS15/VS16 (U+FE0F turns a narrow symbol into a two-cell
/// emoji the width crate still counts as one), ZWJ and the other zero-width
/// format chars, and the combining keycap. A terminal-vs-unicode-width
/// disagreement on a peek row shifts every later cell of the selected
/// surface one column right, stranding a `selected_bg` cell past the card
/// edge that the diff never repaints (dogfood 2026-08-30, same trap as the
/// ☰ plan mark).
///
/// Newlines SURVIVE (author 2026-08-31): the ticket page renders the reply as
/// rich text (rich.rs), and a reply's block structure — its bullets, its
/// fences, its paragraphs — is carried entirely by them. The board card is
/// unaffected: `wrap` splits on whitespace, so a newline was only ever a word
/// break there. Anything that must stay on ONE row flattens at its own
/// boundary (`text::one_line`), which is where that call belongs.
pub(crate) fn sanitize(s: &str) -> String {
    mesimon_core::text::scrub_cells(s, true)
}

/// Remove unsafe controls before reading a message, keeping the source
/// characters a command or link can name. Rich text scrubs cells at layout.
pub(crate) fn reply_source(s: &str) -> String {
    mesimon_core::text::scrub_lines(&s.replace('\t', " "))
}

/// A reply as a card draws it (T-893): `rich::plain`'s words, with no
/// fence, `#`, `**` or backtick spending the two rows the card has. Only the
/// head is parsed — a card shows a sentence or two, and `CARD_HEAD` bytes
/// of source are far more than two rows of words. Read once per peek
/// (`Peek::card`).
pub(crate) fn card_words(text: &str) -> String {
    let mut end = text.len().min(CARD_HEAD);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let head = crate::rich::plain(&text[..end]);
    if end < text.len() {
        // Words past the head still exist: one more keeps `wrap`'s cut marker.
        return format!("{head} ~");
    }
    head
}

/// How much of a reply `card_words` reads.
const CARD_HEAD: usize = 4096;

/// Greedy display-cell word wrap to at most `max_lines`; a word wider than
/// `width` hard-splits by grapheme. When content is cut, the last line ends
/// in the `~` marker (07 §4.1's vocabulary, via `text::truncate`).
pub(crate) fn wrap(s: &str, width: usize, max_lines: usize) -> Vec<String> {
    if width == 0 || max_lines == 0 {
        return Vec::new();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0usize;
    let mut truncated = false;
    'words: for word in s.split_whitespace() {
        let mut word = word.to_string();
        loop {
            let ww = word.width();
            let sep = if cur_w == 0 { 0 } else { 1 };
            if cur_w + sep + ww <= width {
                if sep == 1 {
                    cur.push(' ');
                }
                cur.push_str(&word);
                cur_w += sep + ww;
                continue 'words;
            }
            // Line is full: flush, or hard-split an over-wide word.
            if cur_w > 0 {
                lines.push(std::mem::take(&mut cur));
                cur_w = 0;
                if lines.len() == max_lines {
                    truncated = true;
                    break 'words;
                }
                continue;
            }
            let mut head = String::new();
            let mut head_w = 0usize;
            for g in word.graphemes(true) {
                let gw = g.width();
                if head_w + gw > width {
                    break;
                }
                head_w += gw;
                head.push_str(g);
            }
            if head.is_empty() {
                continue 'words; // a single cluster wider than the column
            }
            lines.push(head.clone());
            if lines.len() == max_lines {
                truncated = true;
                break 'words;
            }
            word = word[head.len()..].to_string();
        }
    }
    if cur_w > 0 {
        if lines.len() < max_lines {
            lines.push(cur);
        } else {
            truncated = true;
        }
    }
    if truncated {
        if let Some(last) = lines.last_mut() {
            if last.width() < width {
                last.push('~');
            } else {
                *last = crate::text::truncate(last, width);
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;

    #[test]
    fn codex_preview_uses_its_adapter_and_cache_cannot_cross_provider() {
        use mesimon_daemon::agents::{AgentActivity, AgentPreview};
        let path = tmp("codex-provider-cache");
        let preview = AgentPreview {
            text: Some("Reply with https://example.com\u{1b}[31m".into()),
            activity: Some(AgentActivity::Tool("checking\nfiles".into())),
            reply_key: Some(42),
            said_ms: None,
            step: Some(mesimon_core::step::StepKind::Search),
            thought: false,
            activity_row: None,
        };
        std::fs::write(&path, serde_json::to_vec(&preview).unwrap()).unwrap();
        let cache = PeekCache::default();
        let name = path.to_str().unwrap();
        let codex = cache.peek_for(SessionKind::Codex, name).unwrap();
        assert_eq!(codex.reply_key, Some(42));
        assert!(!codex.text.as_ref().unwrap().contains('\u{1b}'));
        assert_eq!(codex.activity, Some(Doing::Tool("checking files".into())));
        assert_eq!(codex.step, Some(mesimon_core::step::StepKind::Search), "the step kind rides");
        // Same path and metadata must not return another provider's cached
        // record. Claude's own reader cannot interpret this artifact.
        assert_eq!(cache.peek_for(SessionKind::Claude, name).unwrap().reply_key, None);
        assert_eq!(cache.peek_for(SessionKind::Codex, name).unwrap().reply_key, Some(42));
        assert!(cache.peek_for(SessionKind::Bash, name).is_none());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn agy_thought_arrival_uses_the_first_read_and_survives_generic_appends() {
        use std::time::UNIX_EPOCH;

        let path = tmp("agy-thought-clock");
        let name = path.to_str().unwrap();
        let thought = |text| {
            serde_json::json!({
                "source": "MODEL", "type": "PLANNER_RESPONSE",
                "created_at": "2024-11-27T17:08:31Z", "status": "DONE", "thinking": text
            })
        };
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(f, "{}", thought("Paragraph one")).unwrap();
        let file_ms = mesimon_core::adopt::iso_ms("2024-11-27T17:08:34Z").unwrap() + 250;
        f.set_modified(UNIX_EPOCH + Duration::from_millis(file_ms)).unwrap();
        let cache = PeekCache::default();
        let peek = || cache.peek_fresh(SessionKind::Agy, name).unwrap();
        let cold = peek();
        assert_eq!(cold.thought_arrived_ms, Some(file_ms));

        writeln!(f, "{}", thought("Paragraph one\n\nParagraph two")).unwrap();
        let before = mesimon_core::clock::now_ms();
        let warm = peek();
        assert_eq!(warm.text.as_deref(), Some("Paragraph two"));
        assert_eq!(warm.said_ms, cold.said_ms, "both observations belong to the same step");
        let arrived = warm.thought_arrived_ms.unwrap();
        assert!((before..=mesimon_core::clock::now_ms()).contains(&arrived));

        writeln!(f, r#"{{"type":"GENERIC","source":"MODEL","content":"tool output"}}"#).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_millis(arrived + 2_000)).unwrap();
        assert_eq!(peek().thought_arrived_ms, Some(arrived));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("msmn-peek-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("t.jsonl")
    }

    fn reply(uuid: &str, text: &str) -> String {
        format!(
            "{{\"uuid\":\"{uuid}\",\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"{text}\"}}]}}}}\n"
        )
    }

    /// T-1111: the words the mod heard live sit on the card over the file's,
    /// with the file's step and key, until the file holds them; then the
    /// file's own read is handed back, the same text, nothing redrawn.
    #[test]
    fn live_words_lay_over_the_card_until_the_file_has_them() {
        use mesimon_core::board::{Said, SessionState};
        let p = tmp("said");
        let dated = |uuid: &str, text: &str, at: &str| {
            format!(
                "{{\"uuid\":\"{uuid}\",\"type\":\"assistant\",\"timestamp\":\"{at}\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"{text}\"}}]}}}}\n"
            )
        };
        std::fs::write(&p, dated("u1", "one", "2026-11-02T10:00:00.000Z")).unwrap();
        let cache = PeekCache::default();
        let mut s = SessionRecord::new(
            uuid::Uuid::from_u128(1),
            SessionKind::Claude,
            ulid::Ulid(1),
            vec![],
            "/".into(),
            SessionState::Running,
        );
        s.transcript_path = Some(p.to_string_lossy().to_string());
        let file = cache.peek_of(&s).unwrap();
        assert_eq!(file.text.as_deref(), Some("one"));
        let key = file.reply_key.expect("a reply has a key");
        let at_ms = mesimon_core::adopt::iso_ms("2026-11-02T10:00:30.000Z").unwrap();
        s.said = Some(Said { text: "two **bold**".into(), at_ms });
        let live = cache.peek_of(&s).unwrap();
        assert_eq!(live.text.as_deref(), Some("two **bold**"));
        assert_eq!(live.card.as_deref(), Some("two bold"), "the card's words are parsed once");
        assert_eq!(live.reply_key, Some(key), "the spoke mark moves with the file");
        assert!(Rc::ptr_eq(&live, &cache.peek_of(&s).unwrap()), "laid once per read and words");
        // The file lands the same block, dated at its end a moment before
        // the words arrived: the file's read is the peek again, same text.
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        write!(f, "{}", dated("u2", "two **bold**", "2026-11-02T10:00:29.800Z")).unwrap();
        f.flush().unwrap();
        cache.expire();
        let landed = cache.peek_of(&s).unwrap();
        assert_eq!(landed.text.as_deref(), Some("two **bold**"));
        assert_ne!(landed.reply_key, Some(key), "a new record, a new key");
        assert!(Rc::ptr_eq(
            &landed,
            &cache.peek_for(SessionKind::Claude, &s.transcript_path.clone().unwrap()).unwrap()
        ));
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    #[test]
    fn cache_rereads_only_on_growth() {
        let p = tmp("cache");
        std::fs::write(
            &p,
            "{\"uuid\":\"u1\",\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"one\"}]}}\n",
        )
        .unwrap();
        let cache = PeekCache::default();
        let path = p.to_string_lossy().to_string();
        let txt = |c: &PeekCache| c.peek(&path).and_then(|p| p.text.clone());
        assert_eq!(txt(&cache).as_deref(), Some("one"));
        assert_eq!(txt(&cache).as_deref(), Some("one"));
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        writeln!(
            f,
            "{{\"uuid\":\"u2\",\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"two\"}}]}}}}"
        )
        .unwrap();
        f.flush().unwrap();
        // Within the stat window the growth is not yet seen; past it, it is.
        assert_eq!(txt(&cache).as_deref(), Some("one"), "under FRESH, no stat");
        cache.expire();
        assert_eq!(txt(&cache).as_deref(), Some("two"));
        // The scan's read never waits for the window.
        writeln!(f, "{}", reply("u3", "three").trim_end()).unwrap();
        f.flush().unwrap();
        let fresh = cache.peek_fresh(SessionKind::Claude, &path).and_then(|p| p.text.clone());
        assert_eq!(fresh.as_deref(), Some("three"), "peek_fresh stats at once");
        assert_eq!(txt(&cache).as_deref(), Some("three"), "and renews the entry for the draw");
        std::fs::remove_dir_all(p.parent().unwrap()).ok();
    }

    /// One entry per path: two transcripts are cached side by side, each
    /// invalidated by its own file, and `retain` drops one without the other.
    #[test]
    fn cache_holds_every_path_and_prunes_on_request() {
        let a = tmp("cache-a");
        let b = tmp("cache-b");
        std::fs::write(&a, reply("a1", "alpha")).unwrap();
        std::fs::write(&b, reply("b1", "beta")).unwrap();
        let cache = PeekCache::default();
        let (pa, pb) = (a.to_string_lossy().to_string(), b.to_string_lossy().to_string());
        assert_eq!(cache.peek(&pa).unwrap().text.as_deref(), Some("alpha"));
        assert_eq!(cache.peek(&pb).unwrap().text.as_deref(), Some("beta"));
        assert_eq!(cache.len(), 2, "reading b must not evict a");
        // A's growth is visible through len alone, whatever the filesystem's
        // mtime granularity.
        let mut f = std::fs::OpenOptions::new().append(true).open(&a).unwrap();
        write!(f, "{}", reply("a2", "alpha two")).unwrap();
        f.flush().unwrap();
        cache.expire();
        assert_eq!(cache.peek(&pa).unwrap().text.as_deref(), Some("alpha two"));
        assert_eq!(cache.peek(&pb).unwrap().text.as_deref(), Some("beta"));
        cache.retain(|p| p == pb);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.peek(&pa).unwrap().text.as_deref(), Some("alpha two"), "a re-reads");
        std::fs::remove_dir_all(a.parent().unwrap()).ok();
        std::fs::remove_dir_all(b.parent().unwrap()).ok();
    }

    #[test]
    fn sanitize_strips_structure_and_control() {
        // The newline lives (rich.rs needs the block structure); the tab,
        // the bell and the drawn glyph do not.
        assert_eq!(sanitize("a\u{2502}b\nc\td\u{7}e"), "ab\nc de");
    }

    #[test]
    fn sanitize_strips_width_hazards() {
        // VS16 emoji presentation, ZWJ sequences, keycaps, BOM: the base
        // chars survive, the invisible width-flippers don't.
        assert_eq!(sanitize("done \u{2705} ok \u{26A0}\u{FE0F}!"), "done \u{2705} ok \u{26A0}!");
        assert_eq!(sanitize("a\u{200D}b\u{200B}c 1\u{FE0F}\u{20E3}"), "abc 1");
        assert_eq!(sanitize("\u{FEFF}x\u{2060}y"), "xy");
    }

    #[test]
    fn card_words_drop_the_fence_and_mark_a_long_reply() {
        let words = card_words("Ship it:\n```\nmake ship\n```");
        assert_eq!(wrap(&words, 40, 2), vec!["Ship it: make ship"]);
        // Past the parsed head, the cut still shows.
        let long = format!("{}```", "word ".repeat(CARD_HEAD));
        assert!(card_words(&long).ends_with(" ~"));
    }

    #[test]
    fn wrap_breaks_on_words_and_marks_the_cut() {
        assert_eq!(wrap("one two three four", 9, 2), vec!["one two", "three~"]);
        assert_eq!(wrap("short", 10, 3), vec!["short"]);
        assert!(wrap("", 10, 3).is_empty());
        // An over-wide word hard-splits instead of vanishing.
        assert_eq!(wrap("abcdefgh", 4, 3), vec!["abcd", "efgh"]);
    }
}
