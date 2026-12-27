//! The home folder guard (T-2134): `mesimon` run straight after the
//! installer, from `~`, would make the whole home folder a board. So before
//! anything is dialled or made there, one screen says what it would do and
//! asks. Leaving is under the cursor, so Enter twice, the first run's own
//! keys, makes nothing; a board there takes choosing the second row.
//!
//! It runs before `Client::connect`, because the daemon's start is what
//! makes `.mesimon/`. A home folder that already is a board opens as any
//! other does.

use std::io;
use std::path::Path;

use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};

use crate::osc::{Feed, RawKey, ReplySwallow};
use crate::theme::Theme;

/// `root` is the home folder and holds no board yet.
pub(crate) fn asks(root: &Path, home: Option<&Path>) -> bool {
    let Some(home) = home.filter(|h| !h.as_os_str().is_empty()) else { return false };
    let (Ok(root), Ok(home)) = (root.canonicalize(), home.canonicalize()) else { return false };
    root == home && !root.join(".mesimon/board").is_dir()
}

/// What a key did to the question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    Waiting,
    /// Leave the folder as it is.
    Leave,
    /// Make the board there all the same.
    Make,
}

/// The question's two rows, and the one under the cursor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Warning {
    /// The cursor is on the second row, which makes the board.
    pub make: bool,
}

impl Warning {
    pub(crate) fn key(&mut self, (code, mods): RawKey) -> Answer {
        match code {
            KeyCode::Char('c') if mods.contains(KeyModifiers::CONTROL) => return Answer::Leave,
            KeyCode::Char('q') | KeyCode::Esc => return Answer::Leave,
            KeyCode::Enter if self.make => return Answer::Make,
            KeyCode::Enter => return Answer::Leave,
            KeyCode::Char('j' | 'k') | KeyCode::Down | KeyCode::Up => self.make = !self.make,
            _ => {}
        }
        Answer::Waiting
    }
}

/// Ask on `term` until answered: true to make the board there.
pub(crate) fn ask(term: &mut crate::Term, theme: &Theme) -> io::Result<bool> {
    let mut warning = Warning::default();
    // A late answer to the colour query is not a person's key.
    let mut swallow = ReplySwallow::default();
    loop {
        crate::quiet::draw(term, |f| crate::ui::home::draw(f, theme, &warning))?;
        let Event::Key(key) = event::read()? else { continue };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        let Feed::Pass(keys) = swallow.feed(key.code, key.modifiers) else { continue };
        for key in keys {
            match warning.key(key) {
                Answer::Waiting => {}
                answer => return Ok(answer == Answer::Make),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(w: &mut Warning, code: KeyCode) -> Answer {
        w.key((code, KeyModifiers::NONE))
    }

    /// Enter twice, the first run's own keys, never makes a board: only the
    /// second row does, and every way out leaves.
    #[test]
    fn only_choosing_it_makes_a_board() {
        let mut w = Warning::default();
        assert_eq!(press(&mut w, KeyCode::Enter), Answer::Leave);
        for code in [KeyCode::Char('q'), KeyCode::Esc] {
            for make in [false, true] {
                assert_eq!(press(&mut Warning { make }, code), Answer::Leave, "{code:?}");
            }
        }
        let interrupt = (KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(Warning { make: true }.key(interrupt), Answer::Leave);
        for code in [KeyCode::Char('y'), KeyCode::Char('c'), KeyCode::Char(' ')] {
            assert_eq!(press(&mut w, code), Answer::Waiting, "{code:?} answers nothing");
        }
        assert_eq!(press(&mut w, KeyCode::Char('j')), Answer::Waiting);
        assert_eq!(press(&mut w, KeyCode::Enter), Answer::Make);
        press(&mut w, KeyCode::Up);
        assert_eq!(press(&mut w, KeyCode::Enter), Answer::Leave);
    }

    /// The home folder by any spelling, until it holds a board; no other
    /// folder, and nothing where there is no `HOME`.
    #[test]
    fn it_asks_in_the_home_folder_until_that_is_a_board() {
        let dir = std::env::temp_dir().join(format!("msmn-home-{}", uuid::Uuid::new_v4()));
        let home = dir.join("me");
        std::fs::create_dir_all(home.join("code")).unwrap();
        let link = dir.join("link");
        std::os::unix::fs::symlink(&home, &link).unwrap();
        assert!(asks(&home, Some(&home)));
        assert!(asks(&link, Some(&home)) && asks(&home, Some(&link)), "one folder, two names");
        assert!(!asks(&home.join("code"), Some(&home)), "a project in it");
        assert!(!asks(&dir, Some(&home)), "the folder over it");
        assert!(!asks(&home, None) && !asks(&home, Some(Path::new(""))));
        std::fs::create_dir_all(home.join(".mesimon/board")).unwrap();
        assert!(!asks(&home, Some(&home)), "a board already");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
