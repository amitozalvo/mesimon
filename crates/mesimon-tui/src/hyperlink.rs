//! OSC 8 hyperlinks on the board's own words (T-2194).
//!
//! A terminal takes cmd+click for itself and reads the address off its own
//! screen. The board draws every row with a cursor move, inside a column, so
//! an address that wraps is no soft-wrapped line there: the terminal finds
//! the clicked row's part of it and opens a broken link. OSC 8 says what a
//! cell links to, whatever its letters are, and `id=` says that cells on two
//! rows are one link.
//!
//! `ui::draw` says which cells of the finished frame are links (`Links`,
//! gathered by `ui::tip::hyperlinks` from the renderers' marks); `quiet.rs`
//! writes them and holds what the terminal was last told.
//!
//! **Which terminals are told** (`supported`): only one known to draw OSC 8
//! or to drop it whole. An unknown one is told nothing, and its own reading
//! of the screen is all it has, as before.
//!
//! - iTerm2, kitty, WezTerm, Ghostty and Windows Terminal draw it, and so do
//!   VS Code's terminal, foot, Alacritty and the VTE ones (GNOME Terminal)
//!   from 0.50.
//! - An outer tmux parses every OSC itself and prints none: from 3.4 it hands
//!   the link on to a terminal it knows has them, before that it drops it.
//! - Terminal.app has no OSC 8, and is told nothing.
//! - GNU screen holds an escape string in a short buffer and prints what does
//!   not fit, and it inherits every variable that names a terminal, an outer
//!   tmux's `TERM_PROGRAM` included. So its own two words are read before any
//!   of them: `STY`, which it sets in every window, and a `TERM` of
//!   `screen…`. Either one, and nothing is told, whatever the address's
//!   length. A tmux set to `default-terminal screen-256color` looks the same
//!   and is told nothing too.
//! - A tmux too old to name itself, under the outer terminal's name, is given
//!   away by its `TERM` and told nothing.

use std::sync::Arc;

use ratatui::layout::Position;

use crate::title::Terminal;

/// The longest address written: VTE and iTerm2 take no more, and a longer
/// one cut short would be the broken link this exists to end.
const MAX_URL: usize = 2083;

/// One occurrence of a link on screen.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Link {
    id: String,
    url: String,
}

impl Link {
    /// What opens it; `CLOSE` ends it.
    pub(crate) fn open(&self) -> String {
        format!("\x1b]8;id={};{}\x1b\\", self.id, self.url)
    }
}

pub(crate) const CLOSE: &str = "\x1b]8;;\x1b\\";

/// The cells of one frame that are links. `add` is the only way in, so no
/// address reaches the terminal but through `address`.
#[derive(Debug, Default)]
pub(crate) struct Links {
    cells: Vec<(Position, Arc<Link>)>,
    seen: std::collections::HashMap<String, u32>,
}

impl Links {
    /// One occurrence of `url`, on `cells`. Its id is the address and which
    /// of the frame's occurrences of it this is, never a place in a layout's
    /// table: a frame that says the same thing gives the same ids, and so
    /// writes nothing.
    pub(crate) fn add(&mut self, url: &str, cells: impl IntoIterator<Item = Position>) {
        let Some(url) = address(url) else { return };
        let hash = crate::text::hash64(&url);
        let nth = self.seen.entry(url.clone()).or_default();
        let link = Arc::new(Link { id: format!("msmn-{hash:x}-{nth}"), url });
        *nth += 1;
        self.cells.extend(cells.into_iter().map(|at| (at, Arc::clone(&link))));
    }

    pub(crate) fn into_cells(self) -> impl Iterator<Item = (Position, Arc<Link>)> {
        self.cells.into_iter()
    }

    #[cfg(test)]
    pub(crate) fn at(&self, x: u16, y: u16) -> Option<(&str, &str)> {
        let at = Position { x, y };
        self.cells.iter().find(|(p, _)| *p == at).map(|(_, l)| (l.id.as_str(), l.url.as_str()))
    }
}

/// `url` as OSC 8 may carry it, or `None`: a web address alone, never one
/// that holds a control or a format character (it is refused, not mended: an
/// address with a letter taken out is another address), nor one longer than
/// terminals take. The sequence holds printable ASCII only, so every other
/// letter goes percent-encoded, as a browser would send it.
fn address(url: &str) -> Option<String> {
    let scheme = |s: &str| url.get(..s.len()).is_some_and(|head| head.eq_ignore_ascii_case(s));
    if !(scheme("http://") || scheme("https://")) || mesimon_core::text::scrub_text(url) != url {
        return None;
    }
    let mut out = String::with_capacity(url.len());
    for b in url.bytes() {
        if b.is_ascii_graphic() {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    (out.len() <= MAX_URL).then_some(out)
}

/// The environment words `supports` reads beside the terminal's own name.
#[derive(Default)]
struct Seen<'a> {
    sty: Option<&'a str>,
    term: Option<&'a str>,
    term_program: Option<&'a str>,
    vte_version: Option<&'a str>,
}

/// Whether this process's terminal is told of links (the module's rule).
pub(crate) fn supported() -> bool {
    let var = |k: &str| std::env::var(k).ok();
    supports(
        crate::title::terminal(),
        &Seen {
            sty: var("STY").as_deref(),
            term: var("TERM").as_deref(),
            term_program: var("TERM_PROGRAM").as_deref(),
            vte_version: var("VTE_VERSION").as_deref(),
        },
    )
}

fn supports(terminal: Terminal, e: &Seen) -> bool {
    let term = e.term.unwrap_or_default();
    // GNU screen, whatever name it inherited.
    if e.sty.is_some_and(|v| !v.is_empty()) || term.starts_with("screen") {
        return false;
    }
    match terminal {
        Terminal::OuterTmux => true,
        // A tmux that wears the outer terminal's name.
        _ if term.starts_with("tmux") => false,
        Terminal::ITerm2 { .. }
        | Terminal::Kitty
        | Terminal::WezTerm
        | Terminal::Ghostty
        | Terminal::WinTerm => true,
        Terminal::Other => match e.term_program.filter(|p| !p.is_empty()) {
            Some(program) => program == "vscode",
            None => {
                matches!(term, "foot" | "foot-extra" | "alacritty")
                    || e.vte_version.and_then(|v| v.parse::<u32>().ok()).is_some_and(|v| v >= 5000)
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_terminal_known_to_take_links_is_told_of_them() {
        let bare = Seen::default();
        for t in [
            Terminal::ITerm2 { status: false },
            Terminal::ITerm2 { status: true },
            Terminal::Kitty,
            Terminal::WezTerm,
            Terminal::Ghostty,
            Terminal::WinTerm,
        ] {
            assert!(supports(t, &bare), "{t:?}");
            let old_tmux = Seen { term: Some("tmux-256color"), ..Seen::default() };
            assert!(!supports(t, &old_tmux), "{t:?} under a tmux that names itself nowhere");
        }
        let tmux = Seen { term: Some("tmux-256color"), ..Seen::default() };
        assert!(supports(Terminal::OuterTmux, &tmux));
        let other = |term, term_program, vte_version| {
            supports(Terminal::Other, &Seen { term, term_program, vte_version, sty: None })
        };
        let xterm = Some("xterm-256color");
        assert!(!other(xterm, None, None), "an unknown terminal");
        assert!(!other(xterm, Some("Apple_Terminal"), None));
        assert!(!other(xterm, Some("Apple_Terminal"), Some("7600")), "an inherited word");
        assert!(other(xterm, Some("vscode"), None));
        assert!(other(Some("foot"), None, None) && other(Some("alacritty"), None, None));
        assert!(other(xterm, None, Some("7600")) && !other(xterm, None, Some("4800")));
    }

    /// GNU screen 4.00.03 started from tmux keeps `TERM_PROGRAM=tmux`, and
    /// printed the end of a long address: its environment as measured, then
    /// with each of its two words alone.
    #[test]
    fn screen_is_told_nothing_whatever_name_it_inherited() {
        let sty = Some("40892.ttys001.host");
        let term = Some("screen.xterm-256color");
        for (terminal, term_program) in [
            (Terminal::OuterTmux, Some("tmux")),
            (Terminal::ITerm2 { status: true }, Some("iTerm.app")),
            (Terminal::Kitty, None),
            (Terminal::WezTerm, Some("WezTerm")),
            (Terminal::Ghostty, Some("ghostty")),
            (Terminal::WinTerm, None),
            (Terminal::Other, Some("vscode")),
        ] {
            let seen = |sty, term| Seen { sty, term, term_program, vte_version: None };
            assert!(!supports(terminal, &seen(sty, term)), "{terminal:?}");
            assert!(!supports(terminal, &seen(sty, Some("xterm-256color"))), "{terminal:?}: STY");
            assert!(!supports(terminal, &seen(None, term)), "{terminal:?}: TERM");
            // An empty `STY` is no screen.
            assert!(supports(terminal, &seen(Some(""), Some("xterm-256color"))), "{terminal:?}");
        }
    }

    #[test]
    fn an_address_is_a_plain_web_one_or_none() {
        for url in ["https://a.test/x?q=1&b=2;c#d", "http://a.test", "HTTPS://A.test/"] {
            assert_eq!(address(url).as_deref(), Some(url));
        }
        for url in [
            "https://a.test/\x07x",
            "https://a.test/\x1b\\\x1b]52;c;aGk=",
            "https://a.test/\r\nx",
            "https://a.test/\u{9c}x",
            "https://a.test/\u{7f}",
            "https://a.test/\u{202e}x",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "https:",
            "é",
        ] {
            assert_eq!(address(url), None, "{url:?}");
        }
        assert_eq!(address("https://a.test/é b").as_deref(), Some("https://a.test/%C3%A9%20b"));
        let long = |n| format!("https://a.test/{}", "x".repeat(n - "https://a.test/".len()));
        assert!(address(&long(MAX_URL)).is_some() && address(&long(MAX_URL + 1)).is_none());
    }

    #[test]
    fn each_occurrence_has_its_own_id_and_the_same_frame_the_same_ones() {
        let of = || {
            let mut links = Links::default();
            for y in 0..2 {
                links.add("https://a.test/x", [Position { x: 0, y }]);
            }
            let id = |y| links.at(0, y).unwrap().0.to_string();
            (id(0), id(1))
        };
        assert_ne!(of().0, of().1);
        assert_eq!(of(), of());
    }
}
