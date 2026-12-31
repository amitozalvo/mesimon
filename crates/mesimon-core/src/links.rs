//! The links a note carries (T-256).
//!
//! A ticket's notes are markdown, and what a person wants to reach next is
//! usually in them: the Jira issue the ticket mirrors, the parent ticket, the
//! file the agent named in its plan. `extract` reads a body and says what in
//! it can be followed — a URL, a ticket key, a path — so the TUI can list them
//! (`^k`) and open one. Pure: no filesystem, no board. A path is only a
//! CANDIDATE here (it may not exist, it may be `and/or`); the caller checks
//! the disk, and a ticket key is resolved against the live board at the
//! same time. Derived on every ask and never persisted: the recogniser will
//! grow, and derived data on disk drifts from its deriver.
//!
//! This is the second markdown-link parser in the tree — `tui/src/rich.rs`
//! has one for DRAWING a body, and its walk returns painted spans. The two
//! agree on `[label](target)`, and share the fence rule (`fence_open`,
//! `fence_closes`) and the shell fence's commands (`commands`, T-1141), so
//! the command a list names is the rows the draw marks.

use crate::board::KEY_PREFIX;
use crate::forge::{preview_number, valid_preview_path, Forge};

/// What a link points at, as written. `Path` is a candidate until the caller
/// finds the file; `Ticket` is a key until the caller finds the ticket.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Found {
    Attachment(ulid::Ulid),
    /// `http://` or `https://`, as written (trailing prose punctuation off).
    Url(String),
    /// `T-12`: a ticket's short key.
    Ticket(String),
    /// Shorthand in prose or an explicit markdown destination.
    Forge(ForgeRef),
    /// A path as written, with a `:LINE` (or `:LINE:COL`) suffix split off.
    Path {
        path: String,
        line: Option<u32>,
    },
    /// A command from a shell fence (T-1141), its prompt off and its
    /// continuation lines kept, joined by `\n`: what pasted into a shell
    /// runs as written. Copied, never run.
    Command(String),
}

impl Found {
    /// The target as a body spells it: the address itself, a path with its
    /// `:LINE` back on, an attachment's `attachment:` word.
    pub fn spelling(&self) -> String {
        match self {
            Found::Url(s) | Found::Ticket(s) | Found::Command(s) => s.clone(),
            Found::Forge(reference) => reference.spelling.clone(),
            Found::Path { path, line } => {
                line.map_or_else(|| path.clone(), |n| format!("{path}:{n}"))
            }
            Found::Attachment(id) => crate::attachment::target(*id),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ForgeRef {
    pub spelling: String,
    pub forge: Forge,
    pub project: String,
    pub number: u64,
    /// An explicit destination or prose cue can use a cold fallback.
    pub explicit: bool,
    /// A known PR on this ticket can still match a guarded token.
    pub guarded: bool,
}

impl ForgeRef {
    fn parse(word: &str, prefix: &str, explicit: bool) -> Option<Self> {
        let at = word.rfind(['#', '!'])?;
        let (project, suffix) = word.split_at(at);
        let digits = &suffix[1..];
        let number = preview_number(digits)?;
        if !project.is_empty() && !valid_preview_path(project) {
            return None;
        }
        let forge = if suffix.starts_with('#') { Forge::GitHub } else { Forge::GitLab };
        let prefix = prefix.rsplit(['\n', '\x0b']).next().unwrap_or("").trim();
        let cue = prefix
            .trim_end_matches(['*', '_', '~', ' '])
            .split_whitespace()
            .next_back()
            .map(|word| word.trim_matches(['*', '_', '~', ':']))
            .is_some_and(|word| {
                word.eq_ignore_ascii_case(match forge {
                    Forge::GitHub => "pr",
                    Forge::GitLab => "mr",
                })
            });
        let rank = forge == Forge::GitHub
            && (prefix.trim_matches(['*', '_', '~']).is_empty()
                || prefix.split_whitespace().all(|word| {
                    matches!(
                        word,
                        "-" | "*"
                            | "+"
                            | ">"
                            | "["
                            | "]"
                            | "[x]"
                            | "[X]"
                            | "|"
                            | "#"
                            | "##"
                            | "###"
                            | "####"
                            | "#####"
                            | "######"
                    ) || word.bytes().all(|c| c.is_ascii_digit() || b".)".contains(&c))
                }));
        let hex = forge == Forge::GitHub && matches!(digits.len(), 3 | 4 | 6 | 8);
        Some(Self {
            spelling: word.to_owned(),
            forge,
            project: project.to_owned(),
            number,
            explicit: explicit || cue,
            guarded: project.is_empty() && !explicit && (rank || (hex && !cue)),
        })
    }

    /// Preserve the existing path resolver for an unmatched qualified word.
    pub fn path_candidate(&self) -> Option<Found> {
        path_candidate(&self.spelling)
    }
}

/// One link in document order: the markdown label when there was one, and
/// the target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub label: Option<String>,
    pub target: Found,
}

/// Git's rule for "is this text": no NUL in the first 8 KiB. An empty file
/// is text.
pub fn looks_text(head: &[u8]) -> bool {
    !head.iter().take(8192).any(|b| *b == 0)
}

/// Every link in `body`, document order, deduplicated by target (the first
/// occurrence keeps its label). A shell fence's lines are its commands
/// (`commands`) and nothing else; an untagged fence's command lines are
/// commands and its other lines prose; every other line is prose, a fence of
/// another language included. In prose a `[label](target)` is one link,
/// never a label and a bare target, an inline code span that is a command
/// (`inline_command`) is that command, and every other whitespace-delimited
/// word is read on its own.
pub fn extract(body: &str) -> Vec<Link> {
    let mut out: Vec<Link> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut push = |link: Link| {
        if seen.insert(link.target.clone()) {
            out.push(link);
        }
    };
    let lines: Vec<&str> = body.lines().collect();
    let mut prose = String::new();
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at];
        at += 1;
        let Some((ch, len, info)) = fence_open(line) else {
            prose.push_str(line);
            prose.push('\n');
            continue;
        };
        scan(&prose, true, true, &mut push);
        prose.clear();
        let start = at;
        while at < lines.len() && !fence_closes(lines[at], ch, len) {
            at += 1;
        }
        let rows = &lines[start..at];
        if holds_commands(info) {
            // An untagged fence's other rows are prose; a shell fence's are
            // its comments and output.
            let loose = info.is_empty();
            let mut row = 0;
            for (command, span) in commands(info, rows) {
                if loose {
                    for r in &rows[row..span.start] {
                        scan(r, true, false, &mut push);
                    }
                }
                push(Link { label: None, target: Found::Command(command) });
                row = span.end;
            }
            if loose {
                for r in &rows[row..] {
                    scan(r, true, false, &mut push);
                }
            }
        } else {
            for row in rows {
                scan(row, true, false, &mut push);
            }
        }
        at += 1; // the closing line, if there is one
    }
    scan(&prose, true, true, &mut push);
    out
}

/// Every target `body` names in its words, every fence's rows and code span
/// read as prose too: `extract` before T-1141. What a picture's reference check
/// reads, so a picture named anywhere in the words stays named.
pub fn words(body: &str) -> Vec<Link> {
    let mut out: Vec<Link> = Vec::new();
    scan(body, false, false, &mut |link: Link| {
        if !out.iter().any(|l| l.target == link.target) {
            out.push(link);
        }
    });
    out
}

/// The prose walk: markdown links and bare words, in order, and with
/// `spans` a code span that is a command (`inline_command`) as that command.
fn scan(body: &str, spans: bool, shorthand: bool, push: &mut impl FnMut(Link)) {
    let chars: Vec<char> = body.chars().collect();
    let mut word = String::new();
    let mut start = 0;
    let mut line = 0;
    let mut i = 0;
    let flush = |word: &mut String, line: usize, start: usize, push: &mut dyn FnMut(Link)| {
        if word.is_empty() {
            return;
        }
        let prefix = if shorthand && (word.contains('#') || word.contains('!')) {
            // Only whether this is a leading token and the immediately preceding
            // prose cue matter. Stop at the prior non-decoration word.
            chars[line.max(start.saturating_sub(128))..start].iter().collect::<String>()
        } else {
            String::new()
        };
        if let Some(target) = classify_word(word, &prefix, shorthand) {
            push(Link { label: None, target });
        }
        word.clear();
    };
    while i < chars.len() {
        let c = chars[i];
        if spans && c == '`' {
            let ticks = chars[i..].iter().take_while(|x| **x == '`').count();
            if let Some(close) = span_close(&chars, i + ticks, ticks) {
                let code: String = chars[i + ticks..close].iter().collect();
                flush(&mut word, line, start, push);
                if let Some(command) = inline_command(&code) {
                    push(Link { label: None, target: Found::Command(command) });
                } else {
                    scan(&code, false, false, push);
                }
                i = close + ticks;
                continue;
            }
        }
        if c == '[' || (c == '!' && chars.get(i + 1) == Some(&'[')) {
            let open = if c == '!' { i + 1 } else { i };
            if let Some((link, end)) = markdown_link(&chars, open, shorthand) {
                flush(&mut word, line, start, push);
                if let Some(link) = link {
                    push(link);
                }
                i = end;
                continue;
            }
        }
        if c.is_whitespace() {
            flush(&mut word, line, start, push);
            if c == '\n' {
                line = i + 1;
            }
            start = i + 1;
        } else {
            if word.is_empty() {
                start = i;
            }
            word.push(c);
        }
        i += 1;
    }
    flush(&mut word, line, start, push);
}

/// Where a code span opened by `len` backticks closes: the next run of
/// exactly `len` on the same line (rich.rs's rule, held to the line).
fn span_close(chars: &[char], from: usize, len: usize) -> Option<usize> {
    let mut i = from;
    while i < chars.len() && chars[i] != '\n' {
        let n = chars[i..].iter().take_while(|x| **x == '`').count();
        if n == len {
            return Some(i);
        }
        i += n.max(1);
    }
    None
}

/// A fence's opening line: three or more backticks or tildes, indented or
/// not, and the first word of its info string (`bash` of ```` ```bash ````,
/// empty when it names none).
pub fn fence_open(line: &str) -> Option<(char, usize, &str)> {
    let t = line.trim_start();
    for ch in ['`', '~'] {
        let n = t.chars().take_while(|c| *c == ch).count();
        if n >= 3 {
            let info = t[n..].trim_start();
            let end = info.find(|c: char| c.is_whitespace() || c == '{' || c == ',');
            return Some((ch, n, &info[..end.unwrap_or(info.len())]));
        }
    }
    None
}

/// Does `line` close a fence opened by `len` of `ch`: a run at least as
/// long, and nothing else on the line?
pub fn fence_closes(line: &str, ch: char, len: usize) -> bool {
    let t = line.trim();
    t.chars().count() >= len && t.chars().all(|c| c == ch)
}

/// The info words that say a fence holds shell (T-1141). An untagged fence
/// is not one: it holds output and trees as often as commands, so only its
/// command lines are commands (`commands`).
pub fn is_shell(info: &str) -> bool {
    ["sh", "bash", "zsh", "shell", "console", "shell-session", "shellsession", "fish", "ksh"]
        .iter()
        .any(|w| w.eq_ignore_ascii_case(info))
}

/// Does a fence tagged `info` hold commands: a shell fence, or an untagged
/// one (its command lines only)?
pub fn holds_commands(info: &str) -> bool {
    info.is_empty() || is_shell(info)
}

/// A fence's commands, each with the rows it spans. One command per line; a
/// blank line and a `#` comment are none; a leading `$ ` or `% ` prompt
/// comes off. A line ending in `\`, `|`, `&&` or `||` runs on into the
/// next, and a heredoc (`<<EOF`) runs to its terminator, so the command
/// keeps every row it needs, joined by `\n`; a line that only sets shell
/// variables keeps the lines that read them (`with_readers`). In a `console` fence only a
/// prompted line starts a command: the rest is the session's output. In an
/// untagged fence (`info` empty) a line starts one when it is prompted, the
/// agent's `! ` included, or led by a known program (`led_by_program`).
pub fn commands(info: &str, rows: &[&str]) -> Vec<(String, std::ops::Range<usize>)> {
    let session =
        ["console", "shell-session", "shellsession"].iter().any(|w| w.eq_ignore_ascii_case(info));
    let loose = info.is_empty();
    let mut out = Vec::new();
    let mut at = 0;
    while at < rows.len() {
        let start = at;
        let line = rows[at].trim();
        at += 1;
        let line = match prompt_off(line, loose) {
            Some(rest) => rest,
            None if session => continue,
            None if loose && !led_by_program(line) => continue,
            None => line,
        };
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut text = line.to_string();
        let mut last = line.to_string();
        loop {
            if let Some(word) = heredoc(&last) {
                while at < rows.len() {
                    let row = rows[at].trim_end();
                    at += 1;
                    text.push('\n');
                    text.push_str(row);
                    if row.trim() == word {
                        break;
                    }
                }
            }
            if !runs_on(&last) || at >= rows.len() {
                break;
            }
            let row = rows[at].trim();
            at += 1;
            // A session's continuation wears the shell's `> `.
            let row = if session { row.strip_prefix("> ").unwrap_or(row) } else { row };
            text.push('\n');
            text.push_str(row);
            last = row.to_string();
        }
        out.push((text, start..at));
    }
    if loose {
        out
    } else {
        with_readers(out)
    }
}

/// A command that only sets shell variables (`dir=…`, `export DIR=…`)
/// takes the fence's later commands through the last that reads one of them
/// (T-1483), so `dir=…` then `ls "$dir"` is one pick that runs where it is
/// pasted; a command that reads none stays its own. An untagged fence keeps
/// one a line: the rows between are its prose.
fn with_readers(
    out: Vec<(String, std::ops::Range<usize>)>,
) -> Vec<(String, std::ops::Range<usize>)> {
    let mut joined = Vec::new();
    let mut i = 0;
    while i < out.len() {
        let mut names = assigned(&out[i].0);
        let mut end = i;
        if !names.is_empty() {
            for j in i + 1..out.len() {
                if names.iter().any(|n| reads(&out[j].0, n)) {
                    for (text, _) in &out[end + 1..=j] {
                        names.extend(assigned(text));
                    }
                    end = j;
                }
            }
        }
        let text = out[i..=end].iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>().join("\n");
        joined.push((text, out[i].1.start..out[end].1.end));
        i = end + 1;
    }
    joined
}

/// The names a command sets when it does nothing else: `a=1 b="$x y"`,
/// `export A=$(pwd)`. Empty for anything that runs a program (`A=1 make`).
fn assigned(command: &str) -> Vec<String> {
    let s = command.trim();
    let s = s.strip_prefix("export ").map(str::trim_start).unwrap_or(s);
    let chars: Vec<char> = s.chars().collect();
    let mut names = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let name: String =
            chars[at..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == '_').collect();
        if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit()) {
            return Vec::new();
        }
        at += name.chars().count();
        if chars.get(at) != Some(&'=') {
            return Vec::new();
        }
        at += 1;
        // The value: to the first blank or `;` outside quotes and `$( )`.
        let (mut quote, mut depth) = (None, 0usize);
        while at < chars.len() {
            let c = chars[at];
            match (quote, c) {
                (Some('\''), '\'') => quote = None,
                (Some('\''), _) => {}
                (_, '\\') => at += 1,
                (Some('"'), '"') => quote = None,
                (None, '\'' | '"' | '`') | (Some('"'), '`') => quote = Some(c),
                (Some('`'), '`') => quote = None,
                (Some(_), _) => {}
                (None, '(') => depth += 1,
                (None, ')') => depth = depth.saturating_sub(1),
                (None, c) if depth == 0 && (c.is_whitespace() || c == ';') => break,
                _ => {}
            }
            at += 1;
        }
        names.push(name);
        while chars.get(at).is_some_and(|c| c.is_whitespace() || *c == ';') {
            at += 1;
        }
    }
    names
}

/// Does `command` read the shell variable `name`: `$name` or `${name…}`?
fn reads(command: &str, name: &str) -> bool {
    let word = |rest: &str| !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
    command.match_indices('$').any(|(at, _)| {
        let rest = &command[at + 1..];
        let rest = rest.strip_prefix('{').unwrap_or(rest);
        rest.strip_prefix(name).is_some_and(word)
    })
}

/// `$ cmd` or `% cmd` → `cmd`, and with `bang` Claude Code's `! cmd` too
/// (in a shell fence `!` is the shell's own); a bare `$` is an empty
/// command.
pub fn prompt_off(line: &str, bang: bool) -> Option<&str> {
    if line == "$" || line == "%" {
        return Some("");
    }
    line.strip_prefix("$ ")
        .or_else(|| line.strip_prefix("% "))
        .or_else(|| line.strip_prefix("! ").filter(|_| bang))
        .map(str::trim_start)
}

/// The programs whose name leading a line or a code span outside a shell
/// fence makes it a command (T-1141).
const PROGRAMS: &[&str] = &[
    "apt",
    "apt-get",
    "aws",
    "bash",
    "brew",
    "bun",
    "cargo",
    "cat",
    "cd",
    "chmod",
    "chown",
    "claude",
    "cmake",
    "code",
    "codex",
    "cp",
    "curl",
    "deno",
    "df",
    "diff",
    "docker",
    "du",
    "echo",
    "env",
    "export",
    "fd",
    "find",
    "gcloud",
    "gh",
    "git",
    "go",
    "grep",
    "head",
    "helm",
    "jq",
    "just",
    "kill",
    "kubectl",
    "less",
    "ln",
    "ls",
    "make",
    "man",
    "mesimon",
    "mkdir",
    "mv",
    "node",
    "npm",
    "npx",
    "nvim",
    "open",
    "pip",
    "pip3",
    "pkill",
    "pnpm",
    "printf",
    "ps",
    "psql",
    "python",
    "python3",
    "rg",
    "rm",
    "rmdir",
    "rsync",
    "rustc",
    "rustup",
    "scp",
    "sed",
    "sh",
    "source",
    "sqlite3",
    "ssh",
    "sudo",
    "tail",
    "tar",
    "terraform",
    "tmux",
    "touch",
    "uv",
    "vim",
    "wget",
    "which",
    "xdg-open",
    "yarn",
    "zip",
    "unzip",
    "zsh",
    "awk",
];

/// Is `line` led by a known program, past any `NAME=value` assignments?
pub fn led_by_program(line: &str) -> bool {
    let assignment = |w: &str| {
        w.split_once('=').is_some_and(|(name, _)| {
            name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    };
    line.split_whitespace().find(|w| !assignment(w)).is_some_and(|w| PROGRAMS.contains(&w))
}

/// The command an inline code span holds, if it holds one: a prompted span
/// (`$ `, `% `, `! `) past its prompt, or a span led by a known program and
/// given an argument (`cat ~/a.txt`, never a bare `git`).
pub fn inline_command(span: &str) -> Option<String> {
    let s = span.trim();
    if s.contains('\n') {
        return None;
    }
    let command = match prompt_off(s, true) {
        Some(rest) => rest,
        None if led_by_program(s) && s.split_whitespace().count() > 1 => s,
        None => return None,
    };
    (!command.is_empty()).then(|| command.to_string())
}

/// Does the shell read on past this line?
fn runs_on(line: &str) -> bool {
    let l = line.trim_end();
    (l.ends_with('\\') && !l.ends_with("\\\\")) || l.ends_with('|') || l.ends_with("&&")
}

/// The terminator of a heredoc this line opens: `<<EOF`, `<<-EOF`,
/// `<< 'EOF'`, `<<"EOF"`. A here-string (`<<<`) opens none, nor a `<<`
/// inside quotes or arithmetic (`$((1 << 3))`), nor one whose word does not
/// start as a name does (`<< 3`).
fn heredoc(line: &str) -> Option<String> {
    let mut quote = None;
    let mut arith = 0usize;
    let mut chars = line.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '(') if line[at + 1..].starts_with('(') => {
                arith += 1;
                chars.next();
            }
            (None, ')') if arith > 0 && line[at + 1..].starts_with(')') => {
                arith -= 1;
                chars.next();
            }
            (None, '<') if arith == 0 && line[at + 1..].starts_with('<') => {
                let rest = &line[at + 2..];
                if rest.starts_with('<') {
                    return None;
                }
                let rest = rest.strip_prefix('-').unwrap_or(rest).trim_start();
                let rest = rest.trim_start_matches(['\'', '"']);
                if !rest.starts_with(|c: char| c.is_alphabetic() || c == '_') {
                    return None;
                }
                let word: String =
                    rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                return Some(word);
            }
            _ => {}
        }
    }
    None
}

/// `[label](target)` with `chars[open] == '['`: the link, if the target
/// classifies, and the index just past the closing `)`. A `(target "title")`
/// keeps the target only; an `<angle>` target loses its brackets. No nesting
/// of links and no escapes — rich.rs's rule, and enough for a note.
fn markdown_link(chars: &[char], open: usize, shorthand: bool) -> Option<(Option<Link>, usize)> {
    let close = (open + 1..chars.len()).find(|&j| chars[j] == ']' || chars[j] == '\n')?;
    if chars[close] != ']' || chars.get(close + 1) != Some(&'(') {
        return None;
    }
    let end = target_end(chars, close + 2)?;
    let label: String = chars[open + 1..close].iter().collect();
    let raw: String = chars[close + 2..end].iter().collect();
    let label = label.trim();
    let link = target(&raw, shorthand)
        .map(|target| Link { label: (!label.is_empty()).then(|| label.to_string()), target });
    Some((link, end + 1))
}

/// Where the `)` that closes a markdown link's `(target)` is, the target
/// starting at `from`: rich.rs asks here too. Parentheses the target's own
/// word opens and closes are its own (T-2194:
/// `[x](https://a/Rust_(language))` is whole); a word that leaves one open
/// ends at the first `)`. After the word a title may come, and it ends at
/// its first `)`; any other words are prose, and the word's `(` was left open.
pub fn target_end(chars: &[char], from: usize) -> Option<usize> {
    let line = &chars[from.min(chars.len())..];
    let line = &line[..line.iter().position(|c| matches!(c, '\n' | '\x0b')).unwrap_or(line.len())];
    let first = |at: usize| line[at..].iter().position(|c| *c == ')').map(|n| from + at + n);
    let mut depth = 0usize;
    let word = line.iter().take_while(|c| c.is_whitespace()).count();
    for (at, c) in line.iter().enumerate().skip(word) {
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => return Some(from + at),
            ')' => depth -= 1,
            c if c.is_whitespace() => {
                let next = line[at..].iter().find(|c| !c.is_whitespace());
                let title = matches!(next, Some('"' | '\'' | '(' | ')'));
                let plain = !line[..at].contains(&'(');
                return first(if depth == 0 && (title || plain) { at } else { 0 });
            }
            _ => {}
        }
    }
    first(0)
}

/// What a markdown link's `(target)` points at, if anything: the first
/// word of it, its `<angle>` brackets off, classified as a word of prose
/// is. A target broken across lines is no link, as `extract` reads it.
pub fn classify_target(raw: &str) -> Option<Found> {
    target(raw, true)
}

fn target(raw: &str, shorthand: bool) -> Option<Found> {
    if raw.contains('\n') {
        return None;
    }
    let target = raw.split_whitespace().next().unwrap_or("");
    let target = target.strip_prefix('<').and_then(|t| t.strip_suffix('>')).unwrap_or(target);
    classify(target, "", shorthand, true)
}

const LEAD: &[char] = &['(', '[', '<', '{', '"', '\'', '`', '*', '_'];
const TRAIL: &[char] =
    &[')', ']', '>', '}', '"', '\'', '`', '*', '_', ',', '.', ';', ':', '!', '?'];

/// Whether `word` is an exact ticket short key (`T-1`, `T-841`).
pub fn is_ticket_key(word: &str) -> bool {
    word.strip_prefix(KEY_PREFIX)
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The stem before a possessive suffix, allowing punctuation after the suffix.
pub fn strip_possessive(word: &str) -> Option<&str> {
    let word = word.trim_end_matches(TRAIL);
    word.strip_suffix("'s").or_else(|| word.strip_suffix("’s"))
}

/// One whitespace-delimited word of prose, or one markdown target: what it
/// points at, if anything.
pub fn classify_word(word: &str, prefix: &str, shorthand: bool) -> Option<Found> {
    classify(word, prefix, shorthand, false)
}

fn classify(raw: &str, prefix: &str, shorthand: bool, explicit: bool) -> Option<Found> {
    if let Some(id) = crate::attachment::parse_target(raw) {
        return Some(Found::Attachment(id));
    }
    let word = raw.trim_start_matches(LEAD);
    if word.is_empty() {
        return None;
    }
    let lower = word.to_ascii_lowercase();
    // A URL anywhere in the word: `[x](https://…` with its `)` on the next
    // line, `url=https://…`. The scheme is unambiguous, so what precedes it
    // is prose. The first of either scheme: one after it is the address's own
    // (T-2194: `https://web.archive.org/web/2025/http://a.test/` is the
    // archive's, never `a.test`'s).
    if let Some(at) = [lower.find("http://"), lower.find("https://")].into_iter().flatten().min() {
        let url = trim_url(&word[at..]);
        return (url.len() > "https://".len()).then(|| Found::Url(url.to_string()));
    }
    let word = word.trim_end_matches(TRAIL);
    if let Some(rest) = lower.strip_prefix("file://") {
        let path = &word[word.len() - rest.len()..];
        return path_candidate(path.trim_end_matches(TRAIL));
    }
    let key = if explicit { word } else { strip_possessive(word).unwrap_or(word) };
    if is_ticket_key(key) {
        return Some(Found::Ticket(key.to_string()));
    }
    if shorthand && word.contains(['#', '!']) && !raw.contains('`') {
        // Underscores are valid project characters. Strip them as inline
        // emphasis only when a closing delimiter follows the number.
        let candidate = raw
            .trim_start_matches(|ch| ch != '_' && LEAD.contains(&ch))
            .trim_end_matches(|ch| ch != '_' && TRAIL.contains(&ch));
        let trailing = candidate.len() - candidate.trim_end_matches('_').len();
        let leading = candidate.len() - candidate.trim_start_matches('_').len();
        let name = if !explicit && leading > 0 && leading == trailing {
            &candidate[leading..candidate.len() - trailing]
        } else {
            candidate
        };
        if let Some(reference) = ForgeRef::parse(name, prefix, explicit) {
            if !command_prefix(prefix) {
                return Some(Found::Forge(reference));
            }
        }
    }
    path_candidate(word)
}

fn command_prefix(prefix: &str) -> bool {
    let line = prefix.rsplit(['\n', '\x0b']).next().unwrap_or("").trim_start();
    prompt_off(line, true).is_some() || led_by_program(line)
}

/// A URL keeps its own punctuation and loses the sentence's: a trailing
/// `.,;:!?` or quote is prose, a closing bracket is prose unless the URL
/// opened one (`https://x/a_(b)` is whole; `(https://x/a)` is not).
fn trim_url(word: &str) -> &str {
    let mut s = word;
    loop {
        let Some(last) = s.chars().last() else { return s };
        let cut = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '"' | '\'' | '`' | '*' | '_' | '>' | ']' | '}' => {
                true
            }
            ')' => s.matches('(').count() < s.matches(')').count(),
            _ => false,
        };
        if !cut {
            return s;
        }
        s = &s[..s.len() - last.len_utf8()];
    }
}

/// A path-shaped word: rooted (`/`, `./`, `../`, `~/`) or carrying a `/`
/// somewhere, never a scheme. `:LINE` and `:LINE:COL` come off the end.
fn path_candidate(word: &str) -> Option<Found> {
    if word.contains("://") || word.len() < 2 {
        return None;
    }
    let rooted = word.starts_with('/')
        || word.starts_with("./")
        || word.starts_with("../")
        || word.starts_with("~/");
    if !rooted && !word.contains('/') {
        return None;
    }
    let (path, line) = split_line(word);
    if path.trim_matches(|c| c == '/' || c == '.').is_empty() {
        return None;
    }
    Some(Found::Path { path: path.to_string(), line })
}

/// `a/b.rs:42` → (`a/b.rs`, 42); `a/b.rs:42:7` → (`a/b.rs`, 42); a suffix
/// that is not digits stays on the path.
fn split_line(word: &str) -> (&str, Option<u32>) {
    let mut parts = word.rsplitn(3, ':');
    let last = parts.next().unwrap_or("");
    let mid = parts.next();
    let head = parts.next();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match (head, mid) {
        // `path:LINE:COL`
        (Some(h), Some(m)) if digits(last) && digits(m) => (h, m.parse().ok()),
        // `a:b:LINE` — the head still holds a colon; treat as `path:LINE`.
        (Some(_), Some(_)) if digits(last) => {
            let cut = word.len() - last.len() - 1;
            (&word[..cut], last.parse().ok())
        }
        (None, Some(m)) if digits(last) => (m, last.parse().ok()),
        _ => (word, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Found {
        Found::Url(s.into())
    }
    fn path(p: &str, line: Option<u32>) -> Found {
        Found::Path { path: p.into(), line }
    }
    fn targets(body: &str) -> Vec<Found> {
        extract(body).into_iter().map(|l| l.target).collect()
    }

    #[test]
    fn a_markdown_link_keeps_its_label() {
        let got = extract("see [the Jira ticket](https://jira.example.com/browse/ABC-1) first");
        assert_eq!(
            got,
            vec![Link {
                label: Some("the Jira ticket".into()),
                target: url("https://jira.example.com/browse/ABC-1")
            }]
        );
    }

    #[test]
    fn an_image_an_angle_target_and_a_title_are_the_target_alone() {
        assert_eq!(targets("![shot](./shot.png)"), vec![path("./shot.png", None)]);
        assert_eq!(targets("[x](<https://a.test/b c>)"), vec![url("https://a.test/b")]);
        assert_eq!(targets("[x](https://a.test/b \"a title\")"), vec![url("https://a.test/b")]);
        // The label is not also read as prose, and the target is not read twice.
        assert_eq!(targets("[docs/a.md](docs/a.md)").len(), 1);
    }

    #[test]
    fn a_bare_url_loses_the_sentence_punctuation_and_keeps_its_own() {
        assert_eq!(
            targets("go to https://a.test/x?y=1&z=2."),
            vec![url("https://a.test/x?y=1&z=2")]
        );
        assert_eq!(targets("(see https://a.test/p)"), vec![url("https://a.test/p")]);
        assert_eq!(targets("https://a.test/w_(x)"), vec![url("https://a.test/w_(x)")]);
        assert_eq!(targets("`https://a.test/c`, then"), vec![url("https://a.test/c")]);
        assert_eq!(targets("<https://a.test/auto>"), vec![url("https://a.test/auto")]);
        assert_eq!(targets("HTTP://A.test/up"), vec![url("HTTP://A.test/up")]);
        assert_eq!(targets("https://"), vec![]);
    }

    #[test]
    fn a_ticket_key_is_word_bounded() {
        assert_eq!(
            targets("blocks T-12, after (T-7)."),
            vec![Found::Ticket("T-12".into()), Found::Ticket("T-7".into())]
        );
        assert_eq!(targets("T- T-x T-1a NOT-12 aT-3"), vec![]);
    }

    #[test]
    fn possessive_ticket_keys_keep_the_whole_number() {
        assert_eq!(
            targets("T-12's branch follows (T-123’s)."),
            vec![Found::Ticket("T-12".into()), Found::Ticket("T-123".into())]
        );
        assert!(targets("T-12s T-12x AT-12's T-12'suffix T-12’ll").is_empty());
    }

    #[test]
    fn a_path_is_rooted_or_has_a_slash_and_sheds_its_line() {
        assert_eq!(
            targets("edit `crates/core/src/board.rs:42` now"),
            vec![path("crates/core/src/board.rs", Some(42))]
        );
        assert_eq!(targets("at src/x.rs:10:5"), vec![path("src/x.rs", Some(10))]);
        assert_eq!(
            targets("/etc/hosts, ~/notes.md and ../up.txt"),
            vec![path("/etc/hosts", None), path("~/notes.md", None), path("../up.txt", None)]
        );
        assert_eq!(targets("file:///tmp/a.txt"), vec![path("/tmp/a.txt", None)]);
        assert_eq!(targets("./"), vec![]);
        assert_eq!(targets("/"), vec![]);
        // Not a path: no slash, an email, a scheme.
        assert_eq!(targets("board.rs a@b.test ssh://h/p"), vec![]);
        // `and/or` IS a candidate — existence is the caller's check.
        assert_eq!(targets("and/or"), vec![path("and/or", None)]);
    }

    #[test]
    fn duplicates_collapse_to_the_first_and_order_is_the_documents() {
        let body =
            "https://a.test/1 then T-3 and [again](https://a.test/1)\n\n- T-3 x\n- docs/a.md";
        assert_eq!(
            targets(body),
            vec![url("https://a.test/1"), Found::Ticket("T-3".into()), path("docs/a.md", None)]
        );
        assert_eq!(extract(body)[0].label, None);
    }

    #[test]
    fn an_address_inside_an_address_is_the_outer_ones() {
        for whole in [
            "https://web.archive.org/web/20250101000000/http://example.org/guide/a.html",
            "http://web.archive.org/web/20250101000000/https://example.org/guide/a.html",
        ] {
            for body in [whole.to_string(), format!("({whole})."), format!("[Read]({whole})")] {
                let found: Vec<_> = extract(&body).into_iter().map(|l| l.target).collect();
                assert_eq!(found, [url(whole)], "{body}");
            }
        }
    }

    #[test]
    fn a_markdown_target_keeps_the_parentheses_it_opened() {
        let rust = "https://en.wikipedia.org/wiki/Rust_(programming_language)";
        for (body, want) in [
            (format!("[Read]({rust}) on"), rust),
            (format!("([Read]({rust}))"), rust),
            (format!("[Read]({rust} \"the page\") on (or not)"), rust),
            (format!("[Read]( {rust} )"), rust),
            ("[a](https://a.test/x) (b)".into(), "https://a.test/x"),
            // Left open, the first `)` ends it, whatever comes later.
            ("[a](https://a.test/(x) and (b))".into(), "https://a.test/(x"),
            ("[a](https://a.test/(x) and on".into(), "https://a.test/(x"),
            ("[a](https://a.test/(x), and (b)".into(), "https://a.test/(x"),
            ("[a](https://a.test/x (a title)) b".into(), "https://a.test/x"),
        ] {
            let found: Vec<_> = extract(&body).into_iter().map(|l| l.target).collect();
            assert_eq!(found, [url(want)], "{body}");
        }
    }

    #[test]
    fn a_broken_markdown_link_is_read_as_prose() {
        // No `(` after `]`, or the `)` is on another line: the words stay words.
        assert_eq!(targets("[x] https://a.test/y"), vec![url("https://a.test/y")]);
        assert_eq!(targets("[x](https://a.test/z\n)"), vec![url("https://a.test/z")]);
    }

    fn command(s: &str) -> Found {
        Found::Command(s.into())
    }

    #[test]
    fn a_shell_fence_holds_one_command_a_line() {
        let body = "Run:\n\n```bash\n# build first\n$ cargo ut\n\ncargo build --workspace\n```\n\nthen `cargo ut` again";
        assert_eq!(targets(body), vec![command("cargo ut"), command("cargo build --workspace")]);
        // `console` is a session: only a prompted line is a command.
        let session = "```console\n$ ls src/\nmain.rs lib.rs\n$ echo hi\nhi\n```";
        assert_eq!(targets(session), vec![command("ls src/"), command("echo hi")]);
        // Indented in a list item, tagged with attributes, tildes.
        assert_eq!(targets("- x\n  ```sh {.copy}\n  make\n  ```"), vec![command("make")]);
        assert_eq!(targets("~~~zsh\nmake\n~~~"), vec![command("make")]);
    }

    #[test]
    fn a_command_keeps_the_rows_it_runs_on() {
        let body = "```sh\ncargo test -p x \\\n  --test hook_e2e\nls |\n  wc -l\ncat <<'EOF' > a.txt\none\n  two\nEOF\necho done\n```";
        assert_eq!(
            targets(body),
            vec![
                command("cargo test -p x \\\n--test hook_e2e"),
                command("ls |\nwc -l"),
                command("cat <<'EOF' > a.txt\none\n  two\nEOF"),
                command("echo done"),
            ]
        );
        let rows: Vec<&str> = body.lines().skip(1).take(9).collect();
        let spans: Vec<_> = commands("sh", &rows).into_iter().map(|(_, r)| r).collect();
        assert_eq!(spans, vec![0..2, 2..4, 4..8, 8..9]);
        // A here-string is one line.
        assert_eq!(targets("```bash\ngrep x <<< \"$v\"\nls\n```").len(), 2);
        // A shift in arithmetic or a `<<` in quotes opens no heredoc.
        for line in ["echo $((1<<3))", "echo $((1 << 3))", "echo \"a << b\"", "let x=1<<3"] {
            let fence = format!("```bash\n{line}\nmake\n```");
            assert_eq!(targets(&fence), vec![command(line), command("make")], "{line}");
        }
        assert_eq!(
            targets("```sh\ncat <<-\"END\"\nx\nEND\nls\n```"),
            vec![command("cat <<-\"END\"\nx\nEND"), command("ls")]
        );
    }

    #[test]
    fn a_variable_and_the_lines_that_read_it_are_one_command() {
        // The ticket's fence: the second line is nothing pasted alone.
        let body = "   ```sh\n   phase1=\"$HOME/w/T-1\"\n   \"$phase1/ci/testboard\" demo --bin \"$phase1/m\"\n   ```";
        assert_eq!(
            targets(body),
            vec![command(
                "phase1=\"$HOME/w/T-1\"\n\"$phase1/ci/testboard\" demo --bin \"$phase1/m\""
            )]
        );
        // Through the last reader, with what lies between and what a joined
        // assignment brings; a later line reading none stays its own.
        let body = "```bash\nexport A=$(git rev-parse --show-toplevel); b='x y'\n\ncargo ut\nc=\"${A}/z\"\nls $c\nmake\n```";
        let rows: Vec<&str> = body.lines().skip(1).take(6).collect();
        assert_eq!(
            commands("bash", &rows),
            vec![
                ("export A=$(git rev-parse --show-toplevel); b='x y'\ncargo ut\nc=\"${A}/z\"\nls $c".into(), 0..5),
                ("make".into(), 5..6),
            ]
        );
        // Not an assignment: an env prefix, a comparison; not a read: a
        // longer name. Each stays one a line.
        for fence in ["A=1 make\necho $A", "a=1\necho $ab", "[ a = b ]\necho $a"] {
            assert_eq!(targets(&format!("```sh\n{fence}\n```")).len(), 2, "{fence}");
        }
        // An untagged fence keeps one a line (its other rows are prose).
        assert_eq!(targets("```\n$ a=1\nout\n$ echo $a\n```").len(), 2);
    }

    #[test]
    fn a_shell_fence_holds_commands_and_another_language_none() {
        assert_eq!(targets("```rust\nlet x = 1;\ncat(a, b);\n```"), vec![]);
        // A shell fence's words are its commands, not paths; prose around
        // it keeps its links, in document order; an unterminated fence runs
        // to the end, as the draw shows it.
        assert_eq!(
            targets("see T-4\n```bash\npython3 ci/rig.py\n```\nand docs/a.md\n```sh\nmake"),
            vec![
                Found::Ticket("T-4".into()),
                command("python3 ci/rig.py"),
                path("docs/a.md", None),
                command("make"),
            ]
        );
        // A fence inside another (a longer run) is its row, not a fence.
        assert_eq!(targets("````md\n```bash\nmake\n```\n````"), vec![]);
        assert_eq!(fence_open("```bash title=x"), Some(('`', 3, "bash")));
        assert!(fence_closes("  ````  ", '`', 3) && !fence_closes("``", '`', 3));
    }

    #[test]
    fn an_untagged_fence_holds_its_prompted_and_program_led_lines() {
        // The agent's `! ` comes off; the line's path is the command's.
        let body = "Run:\n\n```\n! bash /tmp/s/reset.sh\n```\n";
        assert_eq!(targets(body), vec![command("bash /tmp/s/reset.sh")]);
        // Its other rows are prose, so a tree's path is a path; a program's
        // output line (`cat: x`) and code are not commands.
        let body = "```\nsrc/a.rs\nRUST_LOG=1 cargo ut \\\n  -q\ncat: x: No such file\n$ make\nfoo(bar)\n```";
        assert_eq!(
            targets(body),
            vec![path("src/a.rs", None), command("RUST_LOG=1 cargo ut \\\n-q"), command("make")]
        );
        // In a shell fence `!` is the shell's own.
        assert_eq!(targets("```sh\n! grep -q x a\n```"), vec![command("! grep -q x a")]);
    }

    #[test]
    fn a_code_span_is_a_command_when_prompted_or_led_by_a_program() {
        let body = "Then `cat ~/.cache/s/owner.pw`, type it in as `a@b.test`, run `$ make up`.";
        assert_eq!(targets(body), vec![command("cat ~/.cache/s/owner.pw"), command("make up")]);
        // A bare program, an identifier, a path: not commands; a path stays a path.
        assert_eq!(
            targets("use `git`, call `find(x)`, edit `src/a.rs:3` or ``ls `x` ``"),
            vec![path("src/a.rs", Some(3)), command("ls `x`")]
        );
        // Its order is the document's, and an unclosed tick is a word's.
        assert_eq!(
            targets("T-1 `git status` T-2 `oops docs/a.md"),
            vec![
                Found::Ticket("T-1".into()),
                command("git status"),
                Found::Ticket("T-2".into()),
                path("docs/a.md", None),
            ]
        );
        // `words` reads a span as words.
        assert_eq!(
            words("`cat ~/a.txt`").into_iter().map(|l| l.target).collect::<Vec<_>>(),
            vec![path("~/a.txt", None)]
        );
    }

    #[test]
    fn words_read_a_shell_fence_as_prose() {
        let body = "```bash\nopen docs/a.md\n```";
        assert_eq!(targets(body), vec![command("open docs/a.md")]);
        let words: Vec<Found> = words(body).into_iter().map(|l| l.target).collect();
        assert_eq!(words, vec![path("docs/a.md", None)]);
    }

    #[test]
    fn text_is_the_absence_of_nul() {
        assert!(looks_text(b""));
        assert!(looks_text("fn main() {}\n".as_bytes()));
        assert!(!looks_text(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR"));
    }
}

#[cfg(test)]
mod forge_links {
    use super::*;
    use crate::forge::PrIdentity;

    #[test]
    fn prose_marks_forge_intent_without_turning_code_into_shorthand() {
        let text = "Opened #482, then PR **#483**. See my.group/api!7 and repo!66.\n\
                    #1 ranked\n> see !9\n[review](#484)\nsee _owner/repo#42 and _owner/repo#43_\n\
                    `gh pr view #91` `#92` x=#93 #99aa66\n\
                    ~~~rust\n#94 and api!95\n~~~\n\
                    gh pr view #96\nMR !18446744073709551616";
        let refs: Vec<_> = extract(text)
            .into_iter()
            .filter_map(|link| match link.target {
                Found::Forge(r) => Some((r.spelling, r.explicit, r.guarded)),
                _ => None,
            })
            .collect();
        assert_eq!(
            refs,
            [
                ("#482", false, true),
                ("#483", true, false),
                ("my.group/api!7", false, false),
                ("repo!66", false, false),
                ("#1", false, true),
                ("!9", false, false),
                ("#484", true, false),
                ("_owner/repo#42", false, false),
                ("owner/repo#43", false, false),
            ]
            .map(|(s, explicit, guarded)| (s.to_owned(), explicit, guarded))
        );
    }

    #[test]
    fn browser_url_keeps_its_suffix_and_metadata_validates_the_base() {
        let address = "https://GitLab.example/my.group/api/-/merge_requests/7?diff=split#note_2";
        let links = extract(&format!("[review]({address})."));
        assert_eq!(links[0].target, Found::Url(address.into()));
        let identity = PrIdentity::from_url(address).unwrap();
        assert_eq!(identity.path, "my.group/api");
        assert_eq!(identity.url(), "https://gitlab.example/my.group/api/-/merge_requests/7");
        for invalid in [
            "https://user@github.com/org/repo/pull/7",
            "https://github.com:444/org/repo/pull/7",
            "https://github.com/org/-repo/pull/7",
            "https://github.com/org/../repo/pull/7",
            "https://github.com/org/re%2fpo/pull/7",
            "https://github.com/org/repo/pull/0",
            "https://github.com/org/repo/pull/+7",
            "https://github.com/org/repo/pull/18446744073709551616",
        ] {
            assert!(PrIdentity::from_url(invalid).is_none(), "{invalid}");
            assert_eq!(extract(invalid)[0].target, Found::Url(invalid.into()));
        }
    }
}
