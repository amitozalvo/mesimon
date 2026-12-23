//! Ticket-local pictures. Pure limits, metadata and Markdown references.
mod file_type;
pub use file_type::FileType;

use serde::{Deserialize, Serialize};
use ulid::Ulid;

/// The maximum raw file bytes one tool result can carry.
pub const READ_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilePart {
    pub offset: usize,
    pub next_offset: usize,
    pub encoding: String,
    pub data: String,
}

pub const MAX_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_PIXELS: u64 = 25_000_000;
pub const DRAFT_MAX_BYTES: usize = 50 * 1024 * 1024;
pub const CHUNK_BYTES: usize = 256 * 1024;
pub const PREFIX: &str = "mesimon-attachment:";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileUpload {
    pub ticket: Ulid,
    pub name: String,
}

/// A basename is display data. Only the daemon's ID becomes a filesystem path.
pub fn valid_basename(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 255
        && !matches!(name, "." | "..")
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
        && crate::text::scrub_text(name) == name
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Png,
    File {
        name: String,
        #[serde(default)]
        mime_type: FileType,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    #[serde(default)]
    pub kind: Kind,
    pub id: Ulid,
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
}

pub fn target(id: Ulid) -> String {
    format!("{PREFIX}{id}")
}

pub fn parse_target(text: &str) -> Option<Ulid> {
    text.strip_prefix(PREFIX)?.parse().ok()
}

pub fn references(text: &str) -> Vec<Ulid> {
    crate::links::words(text)
        .into_iter()
        .filter_map(|link| match link.target {
            crate::links::Found::Attachment(id) => Some(id),
            _ => None,
        })
        .collect()
}

/// `text` with nothing of an attachment left in it (T-2047): every
/// `[label](mesimon-attachment:…)` goes whole, label and target, a picture's
/// leading `!` with it, then any bare target and any `[Image #N]` marker a
/// draft left behind. For a reader that is sent no attachment and is told
/// of none: a file's name is its label, so the label goes too.
///
/// A label is read back from its `]` by matching brackets. Where a file's
/// name leaves them unmatched the cut widens to the line's first unmatched
/// `[` (or, with none, to where the last cut ended): too much of a line
/// gone, never a piece of a name left.
pub fn strip(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        out.push_str(&strip_markers(&strip_bare(&strip_links(line))));
    }
    out
}

/// One line without its attachment links.
fn strip_links(line: &str) -> String {
    let needle = format!("]({PREFIX}");
    let mut out = String::new();
    // Where the part of the line not yet written out begins.
    let mut floor = 0;
    let mut search = 0;
    while let Some(found) = line[search..].find(&needle) {
        let close = search + found;
        let label = &line[floor..close];
        // The label's `[`: the bracket that matches this `]`, widened to the
        // first `[` before it that nothing closes.
        let mut depth = 1usize;
        let mut open = None;
        for (i, c) in label.char_indices().rev() {
            match c {
                ']' => depth += 1,
                '[' => {
                    depth -= 1;
                    if depth == 0 {
                        open = Some(i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let open = match open {
            Some(matched) => {
                let mut unmatched: Vec<usize> = Vec::new();
                for (i, c) in label[..matched].char_indices() {
                    match c {
                        '[' => unmatched.push(i),
                        ']' => {
                            unmatched.pop();
                        }
                        _ => {}
                    }
                }
                unmatched.first().copied().unwrap_or(matched)
            }
            None => label.find('[').unwrap_or(0),
        };
        let mut keep = &label[..open];
        if let Some(without) = keep.strip_suffix('!') {
            keep = without;
        }
        out.push_str(keep);
        // The target runs to its `)`, or to the line's end where a cap cut it.
        let target = close + needle.len();
        let end = line[target..].find(')').map_or(line.len(), |at| target + at + 1);
        floor = end;
        search = end;
    }
    out.push_str(&line[floor..]);
    out
}

/// A target outside a link: the scheme and the id after it.
fn strip_bare(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(at) = rest.find(PREFIX) {
        out.push_str(&rest[..at]);
        let after = &rest[at + PREFIX.len()..];
        let end = after.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(after.len());
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// `[Image #N]`, the marker a draft's picture wears before it is saved.
fn strip_markers(line: &str) -> String {
    const MARK: &str = "[Image #";
    let mut out = String::new();
    let mut rest = line;
    while let Some(at) = rest.find(MARK) {
        let after = &rest[at + MARK.len()..];
        let digits = after.find(|c: char| !c.is_ascii_digit()).unwrap_or(after.len());
        if digits > 0 && after[digits..].starts_with(']') {
            out.push_str(&rest[..at]);
            rest = &after[digits + 1..];
        } else {
            out.push_str(&rest[..at + MARK.len()]);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

pub fn next_number(text: &str) -> usize {
    text.split("[Image #")
        .skip(1)
        .filter_map(|part| part.split_once(']')?.0.parse::<usize>().ok())
        .max()
        .unwrap_or(0)
        .saturating_add(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_links_are_ticket_local_ids_and_numbers_survive_gaps() {
        let id = Ulid::new();
        let body = format!("Before [Image #1]({}) and [Image #4]({}).", target(id), target(id));
        assert_eq!(references(&body), vec![id]);
        assert_eq!(next_number(&body), 5);
        assert_eq!(parse_target("mesimon-attachment:../../other"), None);
        assert_eq!(parse_target("https://example.org/image.png"), None);
    }

    /// Nothing of an attachment survives `strip`: not the marker, the file's
    /// name or the id, whatever brackets the name holds.
    #[test]
    fn strip_leaves_no_marker_name_or_id() {
        let id = Ulid::new();
        let t = target(id);
        for (text, want) in [
            (format!("Before [Image #1]({t}) and after."), "Before  and after.".to_string()),
            (format!("![Image #2]({t})"), String::new()),
            (format!("see [sales.csv]({t}) [sales.csv #2]({t})."), "see  .".into()),
            // Brackets in a file's name, matched and not.
            (format!("a [q[1].csv]({t}) b"), "a  b".into()),
            (format!("a [open[.csv]({t}) b"), "a  b".into()),
            (format!("a [shut].csv]({t}) b"), "a  b".into()),
            (format!("a ].csv]({t}) b"), " b".into()),
            // Prose in brackets before a link stays; a link elsewhere stays.
            (format!("[note] then [Image #1]({t})"), "[note] then ".into()),
            (
                format!("[docs](https://example.org) [x.png]({t})"),
                "[docs](https://example.org) ".into(),
            ),
            // A bare target, a draft's marker, and a name cut by a cap.
            (format!("raw {t} here"), "raw  here".into()),
            ("look [Image #3] now".to_string(), "look  now".into()),
            ("[Image #x] stays".to_string(), "[Image #x] stays".into()),
            (format!("# [plan.pdf]({}", &t[..t.len() - 6]), "# ".into()),
            (format!("one\n[a.png]({t})\nthree"), "one\n\nthree".into()),
        ] {
            let got = strip(&text);
            assert_eq!(got, want, "{text}");
            assert!(!got.contains(PREFIX) && !got.contains(&id.to_string()), "{got}");
            assert!(!got.contains("csv") && !got.contains("png") && !got.contains("pdf"), "{got}");
        }
        assert_eq!(
            strip("plain words, [a link](T-12) and `code`"),
            "plain words, [a link](T-12) and `code`"
        );
    }
}
