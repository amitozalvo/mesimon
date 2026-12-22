//! A published artifact as a ticket note (T-1410).
//!
//! An agent that publishes a page (Claude Code's `Artifact` tool) or writes
//! an artifact agy marks as meant for the person gets a note on its ticket,
//! and the note opens what it names: the page in the browser, the file with
//! the system's opener. This module is the pure half: which addresses and
//! names are accepted, what the note says, and the digest that tells a
//! replay from a revision. No filesystem, no board.

/// The longest artifact id the board accepts in a page's address.
const ID_MAX: usize = 64;

/// The page's address when it is exactly one the board opens:
/// `https://claude.ai/artifact/<id>` or `https://claude.ai/code/artifact/<id>`,
/// the id letters, digits and `-`. The whole raw string is matched, so no
/// userinfo, port, query, fragment, trailing slash, other host or scheme
/// gets through, and nothing is rewritten into an accepted form.
pub fn page_url(raw: &str) -> Option<&str> {
    let rest = raw.strip_prefix("https://claude.ai/")?;
    let id = rest.strip_prefix("artifact/").or_else(|| rest.strip_prefix("code/artifact/"))?;
    let ok = !id.is_empty()
        && id.len() <= ID_MAX
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    ok.then_some(raw)
}

/// An agy conversation id as agy spells it: hex and `-`, at most 64, never
/// leading with `-`. The one rule the daemon's agy adapter reads ids by.
pub fn valid_lead(word: &str) -> bool {
    !word.is_empty()
        && word.len() <= 64
        && word.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
        && !word.starts_with('-')
}

/// A Markdown artifact's basename: a single path component, `.md`.
pub fn valid_md_name(name: &str) -> bool {
    crate::attachment::valid_basename(name) && name.len() > 3 && name.ends_with(".md")
}

/// The note a published page gets: its title as the name, its address, and
/// the version the publish reported.
pub fn page_note(title: &str, url: &str, version: Option<u64>) -> String {
    let title = title.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Published page");
    let title = title.trim_start_matches('#').trim();
    let title = if title.is_empty() { "Published page" } else { title };
    match version {
        Some(v) => format!("# {title}\n\n{url}\n\nVersion {v}\n"),
        None => format!("# {title}\n\n{url}\n"),
    }
}

/// The last line of an agy artifact's note: the file's basename, never the
/// host's path (the note's text goes to a paired phone).
pub fn agy_footer(name: &str) -> String {
    format!("\n\n---\n\nagy artifact: {name}\n")
}

/// An artifact's text with the host's paths out of it (T-1410): a note's
/// body goes to a paired phone and the relay's shelf, so no absolute path of
/// this machine rides it. A path under one of `roots` (the checkout, the
/// seat's worktree) is written relative to it; any other absolute path, a
/// `file://` address or a `~/` path, as its last component. A path is a word
/// that starts with `/` (two components or more, so `/clear` stays) or `~/`,
/// at the start of the text or after a space, an opening bracket or quote, or
/// Markdown emphasis (`**`, `_`, `~~`), whose closing marks and any trailing
/// punctuation stay outside it. A web address (`http://`, `https://`) is
/// copied whole before any of that is looked at, so nothing inside one, an
/// underscore or a path of its own, is ever read as a path.
pub fn redact_host_paths(text: &str, roots: &[&str]) -> String {
    const OPENS: &[char] = &['(', '[', '<', '`', '"', '\'', '=', '{', '*', '_', '~'];
    const ENDS: &[char] = &[')', ']', '>', '`', '"', '\'', '<', '|', '*', '}'];
    let mut roots: Vec<&str> =
        roots.iter().map(|r| r.trim_end_matches('/')).filter(|r| r.len() > 1).collect();
    roots.sort_by_key(|r| std::cmp::Reverse(r.len()));
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut prev: Option<char> = None;
    while let Some(c) = rest.chars().next() {
        let web = rest.get(..8).is_some_and(|h| h.eq_ignore_ascii_case("https://"))
            || rest.get(..7).is_some_and(|h| h.eq_ignore_ascii_case("http://"));
        if web {
            // The address runs to a space, a character no address holds
            // unescaped (`<`, `>`, `"`, a backtick, `|` a table's cell edge,
            // `{`, `}`, `^`, `\`) or a bracket it did not open; `*`, `'`
            // and `_` inside it are its own. Only what ends it can be
            // emphasis or punctuation.
            let (mut parens, mut squares) = (0usize, 0usize);
            let mut end = rest.len();
            for (i, ch) in rest.char_indices() {
                let stop = match ch {
                    _ if ch.is_whitespace() => true,
                    '<' | '>' | '"' | '`' | '|' | '{' | '}' | '^' | '\\' => true,
                    '(' => {
                        parens += 1;
                        false
                    }
                    '[' => {
                        squares += 1;
                        false
                    }
                    ')' => parens.checked_sub(1).map(|p| parens = p).is_none(),
                    ']' => squares.checked_sub(1).map(|s| squares = s).is_none(),
                    _ => false,
                };
                if stop {
                    end = i;
                    break;
                }
            }
            let url =
                rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', '*', '_', '~', '\'']);
            out.push_str(url);
            prev = url.chars().last();
            rest = &rest[url.len()..];
            continue;
        }
        let boundary = prev.is_none_or(|p| p.is_whitespace() || OPENS.contains(&p));
        let (lead, body) = match rest.strip_prefix("file://") {
            Some(after) if boundary && after.starts_with('/') => ("file://".len(), after),
            _ => (0, rest),
        };
        let starts = boundary
            && ((body.starts_with('/') && !body.starts_with("//"))
                || (body.starts_with("~/") && prev != Some('~')));
        if starts {
            let end = body
                .find(|ch: char| ch.is_whitespace() || ENDS.contains(&ch))
                .unwrap_or(body.len());
            let word = body[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', '*', '_', '~']);
            let components =
                word.trim_start_matches(['~', '/']).split('/').filter(|p| !p.is_empty()).count();
            let host = lead > 0 || word.starts_with("~/") || components >= 2;
            if host && !word.is_empty() {
                let under = roots.iter().find_map(|root| {
                    word.strip_prefix(root).and_then(|tail| tail.strip_prefix('/'))
                });
                let shown = match under {
                    Some(tail) if !tail.is_empty() => tail,
                    _ => word.rsplit('/').find(|p| !p.is_empty()).unwrap_or(""),
                };
                out.push_str(shown);
                let used = lead + word.len();
                prev = rest[..used].chars().last();
                rest = &rest[used..];
                continue;
            }
        }
        out.push(c);
        prev = Some(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// The digest of a note body the board wrote, persisted beside it.
pub fn digest(text: &str) -> String {
    format!("{:016x}", crate::text::fnv1a(text.bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_url_takes_both_claude_forms_whole() {
        for ok in [
            "https://claude.ai/artifact/Q6FTXzzxjp32L5DRxM6KA1",
            "https://claude.ai/code/artifact/bafdd159-b720-494a-8c06-22635d5665fa",
        ] {
            assert_eq!(page_url(ok), Some(ok), "{ok}");
        }
    }

    #[test]
    fn page_url_refuses_every_other_address() {
        for bad in [
            "",
            "javascript:alert(1)",
            "http://claude.ai/artifact/abc",
            "https://claude.ai/artifact/",
            "https://claude.ai/artifact/abc/",
            "https://claude.ai/artifact/abc?x=1",
            "https://claude.ai/artifact/abc#frag",
            "https://claude.ai/artifact/a%2Fb",
            "https://claude.ai/artifact/../x",
            "https://claude.ai.evil.example/artifact/abc",
            "https://evil.example/https://claude.ai/artifact/abc",
            "https://user@claude.ai/artifact/abc",
            "https://claude.ai:443/artifact/abc",
            "HTTPS://claude.ai/artifact/abc",
            " https://claude.ai/artifact/abc",
            "https://claude.ai/artifact/abc ",
            "https://claude.ai/artifact/abc\n",
            "https://claude.ai/chat/abc",
            "-https://claude.ai/artifact/abc",
            &format!("https://claude.ai/artifact/{}", "a".repeat(ID_MAX + 1)),
        ] {
            assert_eq!(page_url(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn leads_and_names_are_single_safe_words() {
        assert!(valid_lead("8f1c2d3e-aa"));
        for bad in ["", "-8f", "../x", "8f/1c", "zz", &"a".repeat(65)] {
            assert!(!valid_lead(bad), "{bad:?}");
        }
        assert!(valid_md_name("walkthrough.md"));
        for bad in ["", ".md", "a.txt", "../a.md", "a/b.md", "a\n.md", ".."] {
            assert!(!valid_md_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_page_note_is_named_by_its_title() {
        let url = "https://claude.ai/artifact/abc";
        let note = page_note("Pending crown words", url, Some(2));
        assert_eq!(note, "# Pending crown words\n\nhttps://claude.ai/artifact/abc\n\nVersion 2\n");
        assert_eq!(crate::board::note_name(&note), "Pending crown words");
        assert!(page_note("\n  \n", url, None).starts_with("# Published page\n"));
        assert!(page_note("## ", url, None).starts_with("# Published page\n"));
        assert!(page_note("first\nsecond", url, None).starts_with("# first\n"));
    }

    /// No host path survives into a shared body: the checkout's and the
    /// worktree's become relative, any other one its last component, and
    /// what only looks like a path is left alone.
    #[test]
    fn host_paths_leave_the_shared_text() {
        let roots = ["/Users/a/code/mesimon", "/Users/a/.local/state/w/T-1"];
        let cases = [
            ("See /Users/a/code/mesimon/src/x.rs:12.", "See src/x.rs:12."),
            ("[x](file:///Users/a/code/mesimon/src/x.rs)", "[x](src/x.rs)"),
            ("`/Users/a/.local/state/w/T-1/crates/y.rs`", "`crates/y.rs`"),
            ("open /etc/ssh/sshd_config now", "open sshd_config now"),
            ("(/Users/a/secret/plan.md)", "(plan.md)"),
            ("at ~/notes/todo.md", "at todo.md"),
            ("![p](file:///private/tmp/x/shot.png)", "![p](shot.png)"),
            ("\"/Users/a/code/mesimon\"", "\"mesimon\""),
            ("/Users/b/x/y\n/opt/z/w", "y\nw"),
            ("**/Users/alice/private/report.md**", "**report.md**"),
            ("_/Users/alice/private/report.md_,", "_report.md_,"),
            ("~~/Users/alice/old/plan.md~~", "~~plan.md~~"),
            ("***~/notes/a.md***!", "***a.md***!"),
            (
                "|https://docs.test|**/Users/alice/private/report.md**|",
                "|https://docs.test|**report.md**|",
            ),
        ];
        for (raw, want) in cases {
            assert_eq!(redact_host_paths(raw, &roots), want, "{raw:?}");
        }
        for kept in [
            "run /clear first",
            "**/clear** and _/review_",
            "**https://claude.ai/artifact/abc/x**",
            "**https://docs.test/guide/_/api/v1**",
            "[API](https://docs.test/releases/*/api/v1)",
            "https://docs.test/O'Brien/_/api/v1",
            "(see https://en.test/wiki/A_(b)/c_d/e) and **/clear**",
            "see _https://docs.test/a/_b_/c_ and (http://h/x/_/y).",
            "HTTPS://Docs.Test/_/a/b",
            "https://claude.ai/artifact/abc/x and http://h/a/b",
            "and/or 1/2 a / b",
            "//cdn.example/x/y",
            "# Walkthrough",
            "",
        ] {
            assert_eq!(redact_host_paths(kept, &roots), kept, "{kept:?}");
        }
        let fenced = "```\ncat /Users/a/code/mesimon/Cargo.toml\n```";
        assert_eq!(redact_host_paths(fenced, &roots), "```\ncat Cargo.toml\n```");
        assert_eq!(redact_host_paths("/Users/ü/x/ñ.md", &[]), "ñ.md");
    }

    #[test]
    fn the_footer_names_the_file_alone() {
        assert_eq!(agy_footer("walkthrough.md"), "\n\n---\n\nagy artifact: walkthrough.md\n");
        assert_ne!(digest("a"), digest("b"));
        assert_eq!(digest("a"), digest("a"));
    }

    /// The target survives the ticket file's TOML and the snapshot's JSON,
    /// and a value forged on disk reads as nothing to open.
    #[test]
    fn note_opens_round_trips_and_validates_when_read() {
        use crate::board::{NoteArtifact, NoteMeta, NoteOpens};
        let meta = |opens| NoteMeta {
            id: ulid::Ulid::from(7u128),
            name: "n".into(),
            rev: 3,
            created_at: "@1".into(),
            created_by: "agent:x".into(),
            edited_at: "@1".into(),
            edited_by: "agent:x".into(),
            helper: None,
            artifact: Some(NoteArtifact {
                rev: 3,
                digest: "d".into(),
                seq: None,
                intent: None,
                opens,
            }),
        };
        #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
        struct Holder {
            notes: Vec<NoteMeta>,
        }
        for opens in [
            NoteOpens::Page { url: "https://claude.ai/artifact/abc".into() },
            NoteOpens::AgyFile { lead: "8f1c".into(), name: "walkthrough.md".into() },
        ] {
            let h = Holder { notes: vec![meta(opens)] };
            let toml = toml::to_string(&h).unwrap();
            assert_eq!(toml::from_str::<Holder>(&toml).unwrap(), h, "{toml}");
            let json = serde_json::to_string(&h).unwrap();
            assert_eq!(serde_json::from_str::<Holder>(&json).unwrap(), h);
        }
        let old: NoteMeta =
            serde_json::from_str(r#"{"id":"01M8HKWNVGRCR76TK4RWWYDSW9","created_at":"@1"}"#)
                .unwrap();
        assert_eq!(old.artifact, None);
        let forged = NoteOpens::Page { url: "javascript:alert(1)".into() };
        assert_eq!(forged.page(), None);
        let forged = NoteOpens::AgyFile { lead: "../x".into(), name: "a.md".into() };
        assert_eq!(forged.agy_file(), None);
        let forged = NoteOpens::AgyFile { lead: "8f".into(), name: "../a.md".into() };
        assert_eq!(forged.agy_file(), None);
        let good = NoteOpens::Page { url: "https://claude.ai/artifact/abc".into() };
        assert_eq!(good.page(), Some("https://claude.ai/artifact/abc"));
        assert_eq!(good.key(), "page:https://claude.ai/artifact/abc");
    }
}
