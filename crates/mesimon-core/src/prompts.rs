//! The sentences mesimon itself types into an agent's box, and the user's
//! right to rewrite them (T-353).
//!
//! These are visible turns in the agent's composer. A board can rewrite
//! each template under Settings › Agent prompts.
//!
//! The shape is deliberately the smallest one that works:
//!
//! - a template is ONE LINE: [`sanitize_template`] is the boundary it crosses
//!   on the way in and it removes every newline (a typed ask keeps its lines
//!   since T-380; a template is a sentence mesimon types, and stays one).
//!   A field, not a document;
//! - a placeholder is `{name}` from a FIXED per-prompt list ([`AgentPrompt::fields`]),
//!   substituted by literal replacement. An unknown `{word}` is left exactly
//!   as written — a template is the user's text, and guessing at it would be
//!   mesimon adding a token again;
//! - `None` means mesimon's own words. There is no copy of the default on
//!   disk, so a default that improves in a later build reaches every board
//!   that never overrode it, and "put it back" is one empty field.

use serde::{Deserialize, Serialize};

/// One of the sentences mesimon writes for an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentPrompt {
    /// The default branch moved past this ticket's branch and the merge
    /// cannot fast-forward: `MergeToAgent { request: Rebase }`, sent by `m`
    /// and by the merge train.
    Rebase,
    /// The branch was merged: `MergeToAgent { request: MergedNotice }`, sent
    /// by `m` and, while the notice switch is on, by the train.
    Merged,
    /// A committed branch is waiting for live background tasks at Stop.
    BackgroundTaskNotice,
    /// A note on the ticket changed under a working agent: `NoteToAgent`.
    NoteUpdated,
    /// A worker delivered, answered the crown's ask or raised its hand
    /// (T-414, T-469): the daemon's `crown_wake` rule, into the crown's own
    /// box. `{events}` is the clause list mesimon builds, each with what
    /// changed (`T-14 "fix the thing" delivered (merge_state ahead, column
    /// REVIEW); T-15 "add tests" raised its hand: "which fixture?"`, the
    /// hand's reason in quotes since T-1266) and `{keys}` the keys alone.
    CrownWake,
    /// Another board's crown asked this board's crown (T-733): the words
    /// that land on the crown's card and go in as its next prompt. `{board}`
    /// is the asking board's name, `{key}` and `{title}` its crown's ticket,
    /// `{text}` the crown's own words.
    BoardAsk,
    /// Another board's crown answered an ask this board's crown made
    /// (T-733): the same road, said as a reply.
    BoardReply,
    /// A connected assistant asked this board's crown (T-2062): the words
    /// that land on the crown's card and go in as its next prompt.
    /// `{assistant}` is the name the person's dialog shows it under,
    /// `{reply}` the handle the board made for this one ask, which
    /// `answer_assistant` takes, and `{text}` the assistant's own words.
    AssistantAsk,
}

impl AgentPrompt {
    /// The ring, in the order the Settings list shows them: the two halves of
    /// the merge flow in the order they happen, then the note nudge, then
    /// the crown's wake, then the two sentences between boards, then a
    /// connected assistant's.
    pub const ALL: [AgentPrompt; 8] = [
        AgentPrompt::Rebase,
        AgentPrompt::Merged,
        AgentPrompt::BackgroundTaskNotice,
        AgentPrompt::NoteUpdated,
        AgentPrompt::CrownWake,
        AgentPrompt::BoardAsk,
        AgentPrompt::BoardReply,
        AgentPrompt::AssistantAsk,
    ];

    /// The row's name — what the setting IS, in the user's words.
    pub fn label(self) -> &'static str {
        match self {
            AgentPrompt::Rebase => "Rebase ask",
            AgentPrompt::Merged => "Merged notice",
            AgentPrompt::BackgroundTaskNotice => "Background task notice",
            AgentPrompt::NoteUpdated => "Note nudge",
            AgentPrompt::CrownWake => "Crown wake",
            AgentPrompt::BoardAsk => "Board ask",
            AgentPrompt::BoardReply => "Board reply",
            AgentPrompt::AssistantAsk => "Assistant ask",
        }
    }

    /// When mesimon sends it — the row's detail while the field is closed.
    pub fn when(self) -> &'static str {
        match self {
            AgentPrompt::Rebase => "when the base branch moved past this one",
            AgentPrompt::Merged => "after this ticket's branch was merged",
            AgentPrompt::BackgroundTaskNotice => {
                "when background tasks hold a committed branch at turn end"
            }
            AgentPrompt::NoteUpdated => "when a note on the ticket changed",
            AgentPrompt::CrownWake => {
                "when an agent the crown started delivers, is merged, answers or raises its hand"
            }
            AgentPrompt::BoardAsk => "when a linked board's crown asks this board's crown",
            AgentPrompt::BoardReply => "when a linked board's crown answers this crown's ask",
            AgentPrompt::AssistantAsk => "when a connected assistant asks this board's crown",
        }
    }

    /// mesimon's own words, with every placeholder in place.
    pub fn default_text(self) -> &'static str {
        match self {
            AgentPrompt::Rebase => {
                "Rebase your current branch {branch} onto {base} and resolve any conflicts before we merge."
            }
            AgentPrompt::Merged => "Your branch {branch} has been merged into {base}.",
            AgentPrompt::BackgroundTaskNotice => "The merge train waits for this branch's background work to finish ({count} still running). {tasks}",
            AgentPrompt::NoteUpdated => {
                "Note \"{note}\" on this ticket was just updated; read_note with id {id} \
                 returns the new text."
            }
            AgentPrompt::CrownWake => "{events} ∙ get_ticket key={keys} for state and notes",
            AgentPrompt::BoardAsk => {
                "The crown of the {board} board ({key} \"{title}\") asks: {text} ∙ ask_board \
                 board={board} replies to it"
            }
            AgentPrompt::BoardReply => "The crown of the {board} board replied: {text}",
            AgentPrompt::AssistantAsk => {
                "{assistant}, an assistant the person connected to this board, asks: {text} ∙ \
                 answer_assistant reply={reply} replies to it"
            }
        }
    }

    /// The placeholders this prompt fills, in the order a person meets them.
    /// Nothing else is substituted — see the module note.
    pub fn fields(self) -> &'static [&'static str] {
        match self {
            AgentPrompt::Rebase | AgentPrompt::Merged => &["branch", "base"],
            AgentPrompt::BackgroundTaskNotice => &["count", "tasks"],
            AgentPrompt::NoteUpdated => &["note", "id"],
            AgentPrompt::CrownWake => &["events", "keys"],
            AgentPrompt::BoardAsk => &["board", "key", "title", "text"],
            AgentPrompt::BoardReply => &["board", "text"],
            // The assistant's own words last: nothing in them is a
            // placeholder for a later value to fill.
            AgentPrompt::AssistantAsk => &["assistant", "reply", "text"],
        }
    }

    /// `{branch} {base}` — the placeholder list as the editor prints it.
    pub fn fields_hint(self) -> String {
        self.fields().iter().map(|f| format!("{{{f}}}")).collect::<Vec<_>>().join(" ")
    }

    /// `columns.toml`'s and the wire's spelling, for `doctor` and for tests.
    pub fn key(self) -> &'static str {
        match self {
            AgentPrompt::Rebase => "rebase",
            AgentPrompt::Merged => "merged",
            AgentPrompt::BackgroundTaskNotice => "background_task_notice",
            AgentPrompt::NoteUpdated => "note_updated",
            AgentPrompt::CrownWake => "crown_wake",
            AgentPrompt::BoardAsk => "board_ask",
            AgentPrompt::BoardReply => "board_reply",
            AgentPrompt::AssistantAsk => "assistant_ask",
        }
    }
}

/// The board's templates: `None` is mesimon's own words.
///
/// Separate `Option<String>`s and not a map, for one reason that is about disk:
/// these ride `columns.toml` as SCALARS beside `system_prompt` and
/// `default_column`, and a map would serialize as a TOML table, which may not
/// be followed by any scalar. The enum above is what keeps their names consistent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptSet {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rebase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_task_notice: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background_task_notice_off: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_updated: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crown_wake: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_ask: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_reply: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assistant_ask: Option<String>,
}

impl PromptSet {
    /// The user's template, or `None` where mesimon's words still stand.
    pub fn custom(&self, which: AgentPrompt) -> Option<&str> {
        match which {
            AgentPrompt::Rebase => self.rebase.as_deref(),
            AgentPrompt::Merged => self.merged.as_deref(),
            AgentPrompt::BackgroundTaskNotice => self.background_task_notice.as_deref(),
            AgentPrompt::NoteUpdated => self.note_updated.as_deref(),
            AgentPrompt::CrownWake => self.crown_wake.as_deref(),
            AgentPrompt::BoardAsk => self.board_ask.as_deref(),
            AgentPrompt::BoardReply => self.board_reply.as_deref(),
            AgentPrompt::AssistantAsk => self.assistant_ask.as_deref(),
        }
    }

    /// The template that will actually be sent — theirs if they wrote one
    /// that fits. One past `PROMPT_MAX_BYTES` — only a hand-edited
    /// `columns.toml` holds one, since the daemon and the field refuse it —
    /// is never sent cut mid-sentence (T-896): mesimon's own words go, and
    /// the Settings row and `doctor` say so ([`PromptSet::over_limit`]).
    pub fn text(&self, which: AgentPrompt) -> &str {
        self.custom(which)
            .filter(|t| t.len() <= crate::command::PROMPT_MAX_BYTES)
            .unwrap_or_else(|| which.default_text())
    }

    /// How long a template past the limit is, in bytes, or `None` where
    /// the one standing fits (T-896): the row's and `doctor`'s word.
    pub fn over_limit(&self, which: AgentPrompt) -> Option<usize> {
        self.custom(which).map(str::len).filter(|n| *n > crate::command::PROMPT_MAX_BYTES)
    }

    pub fn is_custom(&self, which: AgentPrompt) -> bool {
        self.custom(which).is_some()
    }

    /// How many templates are the user's — the door row's label.
    pub fn custom_count(&self) -> usize {
        AgentPrompt::ALL.iter().filter(|w| self.is_custom(**w)).count()
    }

    /// Write one, or `None` to put mesimon's words back.
    pub fn set(&mut self, which: AgentPrompt, text: Option<String>) {
        let slot = match which {
            AgentPrompt::Rebase => &mut self.rebase,
            AgentPrompt::Merged => &mut self.merged,
            AgentPrompt::BackgroundTaskNotice => &mut self.background_task_notice,
            AgentPrompt::NoteUpdated => &mut self.note_updated,
            AgentPrompt::CrownWake => &mut self.crown_wake,
            AgentPrompt::BoardAsk => &mut self.board_ask,
            AgentPrompt::BoardReply => &mut self.board_reply,
            AgentPrompt::AssistantAsk => &mut self.assistant_ask,
        };
        *slot = text;
    }

    /// The sentence itself: the template with its placeholders filled.
    ///
    /// `vars` is `(name, value)` in [`AgentPrompt::fields`] order; a name the
    /// prompt does not declare is not substituted, so a template can never
    /// reach for a value the caller has no business supplying.
    pub fn render(&self, which: AgentPrompt, vars: &[(&str, &str)]) -> String {
        let mut out = self.text(which).to_string();
        for field in which.fields() {
            let Some((_, value)) = vars.iter().find(|(n, _)| n == field) else { continue };
            out = out.replace(&format!("{{{field}}}"), value);
        }
        out
    }

    pub fn is_default(&self) -> bool {
        *self == PromptSet::default()
    }
}

/// The boundary a template crosses on the way in, and the twin of
/// [`crate::command::sanitize_prompt`] with one difference: every newline
/// goes, because a template is one line by law — the row that edits it is a
/// one-line field, and the sentence is typed into a box as one turn. Only
/// ever removes, and blank is `Ok(None)` (mesimon's own words back). One
/// past `PROMPT_MAX_BYTES` is `Err` in words, never cut (T-896): a sentence
/// cut mid-word would be typed into a box as something else. Stored
/// sanitized, so the bytes on disk are the bytes the tty receives.
pub fn sanitize_template(raw: &str) -> Result<Option<String>, String> {
    crate::command::bounded(crate::text::scrub_text(raw), "template")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::sanitize_prompt;

    #[test]
    fn a_board_without_overrides_renders_the_default_messages() {
        let p = PromptSet::default();
        assert_eq!(
            p.render(AgentPrompt::Rebase, &[("branch", "msmn/T-1-x"), ("base", "main")]),
            "Rebase your current branch msmn/T-1-x onto main and resolve any conflicts before we merge."
        );
        assert_eq!(
            p.render(AgentPrompt::Merged, &[("branch", "msmn/T-1-x"), ("base", "main")]),
            "Your branch msmn/T-1-x has been merged into main."
        );
        assert_eq!(
            p.render(AgentPrompt::NoteUpdated, &[("note", "Design"), ("id", "01ABC")]),
            "Note \"Design\" on this ticket was just updated; read_note with id 01ABC returns \
             the new text."
        );
        assert_eq!(
            p.render(
                AgentPrompt::CrownWake,
                &[("events", "T-14 \"fix the thing\" delivered"), ("keys", "T-14")]
            ),
            "T-14 \"fix the thing\" delivered ∙ get_ticket key=T-14 for state and notes"
        );
    }

    /// Every default names every placeholder it declares, or the declared
    /// list is a lie the editor prints under the field.
    #[test]
    fn every_default_uses_every_field_it_declares() {
        for which in AgentPrompt::ALL {
            for field in which.fields() {
                assert!(
                    which.default_text().contains(&format!("{{{field}}}")),
                    "{}'s default never uses {{{field}}}",
                    which.key()
                );
            }
        }
    }

    /// A template is one line with no control characters: whatever a person
    /// types, `sanitize_template` is the boundary it crosses, and a default
    /// that did not already survive it — or the ask sanitizer the words
    /// cross on delivery — would be delivered as something else.
    #[test]
    fn every_default_survives_the_prompt_sanitizer_unchanged() {
        for which in AgentPrompt::ALL {
            let text = which.default_text();
            assert_eq!(
                sanitize_template(text),
                Ok(Some(text.to_string())),
                "{}'s default is not what the tty would receive",
                which.key()
            );
            assert_eq!(sanitize_prompt(text), Ok(Some(text.to_string())), "{}", which.key());
        }
    }

    /// The template road (T-896): a 10 KiB template arrives whole, one past
    /// the note cap is refused in words, and one that reached the board
    /// over the limit anyway (a hand-edited `columns.toml`) is never sent
    /// cut — mesimon's words go, and the row can say why.
    #[test]
    fn a_long_template_arrives_whole_and_a_longer_one_is_refused_or_stood_down() {
        use crate::command::PROMPT_MAX_BYTES;
        let ten_kib = format!("rebase {{branch}} onto {{base}} {}", "x".repeat(10 * 1024));
        assert_eq!(sanitize_template(&ten_kib), Ok(Some(ten_kib.clone())));
        let over = format!("rebase {{branch}} {}", "y".repeat(PROMPT_MAX_BYTES));
        let why = sanitize_template(&over).expect_err("refused");
        assert!(why.starts_with(&format!("template is {} bytes", over.len())), "{why}");
        assert!(why.contains(&format!("limit is {PROMPT_MAX_BYTES} bytes (32 KiB)")), "{why}");

        let mut p = PromptSet::default();
        p.set(AgentPrompt::Rebase, Some(ten_kib.clone()));
        assert_eq!(p.over_limit(AgentPrompt::Rebase), None);
        assert!(p.render(AgentPrompt::Rebase, &[("branch", "b"), ("base", "m")]).len() > 10 * 1024);
        p.set(AgentPrompt::Rebase, Some(over.clone()));
        assert!(p.is_custom(AgentPrompt::Rebase), "the person's words are kept");
        assert_eq!(p.over_limit(AgentPrompt::Rebase), Some(over.len()));
        assert_eq!(p.text(AgentPrompt::Rebase), AgentPrompt::Rebase.default_text());
        assert_eq!(
            p.render(AgentPrompt::Rebase, &[("branch", "msmn/T-1-x"), ("base", "main")]),
            PromptSet::default()
                .render(AgentPrompt::Rebase, &[("branch", "msmn/T-1-x"), ("base", "main")]),
            "never a sentence cut mid-word"
        );
    }

    /// A template stays one line where an ask keeps its lines (T-380): the
    /// newline goes, the CR goes, and the rest is what was typed.
    #[test]
    fn a_template_is_one_line() {
        assert_eq!(sanitize_template("  a\r\nb\nc  "), Ok(Some("abc".into())));
        assert_eq!(sanitize_prompt("a\nb"), Ok(Some("a\nb".into())), "the ask keeps its line");
        assert_eq!(sanitize_template(" \n "), Ok(None));
    }

    /// The user's words win, and only the fields the prompt declares are
    /// substituted — a `{whoami}` in somebody's template is their text.
    #[test]
    fn a_custom_template_is_substituted_but_never_second_guessed() {
        let mut p = PromptSet::default();
        p.set(AgentPrompt::Rebase, Some("catch {branch} up to {base} please {whoami}".into()));
        assert!(p.is_custom(AgentPrompt::Rebase));
        assert_eq!(p.custom_count(), 1);
        assert_eq!(
            p.render(AgentPrompt::Rebase, &[("branch", "b"), ("base", "main"), ("whoami", "x")]),
            "catch b up to main please {whoami}"
        );
        // And a template that names nothing is sent as written.
        p.set(AgentPrompt::Merged, Some("done".into()));
        assert_eq!(p.render(AgentPrompt::Merged, &[("branch", "b"), ("base", "main")]), "done");
    }

    /// Putting it back is emptying the field, not copying the default in:
    /// the default a board falls back to is the BINARY's, so one that
    /// improves later reaches every board that never overrode it.
    #[test]
    fn clearing_one_restores_mesimons_words_and_writes_nothing() {
        let mut p = PromptSet::default();
        p.set(AgentPrompt::NoteUpdated, Some("a note changed".into()));
        assert!(!p.is_default());
        p.set(AgentPrompt::NoteUpdated, None);
        assert!(p.is_default(), "cleared is indistinguishable from never set");
        assert_eq!(p.text(AgentPrompt::NoteUpdated), AgentPrompt::NoteUpdated.default_text());
        assert_eq!(serde_json::to_string(&p).unwrap(), "{}", "defaults are absent, not written");
    }

    /// The keys are the disk's and the wire's: distinct, and stable.
    #[test]
    fn the_keys_are_distinct_and_serde_spells_them() {
        let mut seen = std::collections::BTreeSet::new();
        for which in AgentPrompt::ALL {
            assert!(seen.insert(which.key()), "{} twice", which.key());
            assert_eq!(
                serde_json::to_string(&which).unwrap(),
                format!("\"{}\"", which.key()),
                "serde and key() disagree about {which:?}"
            );
        }
        assert_eq!(AgentPrompt::Rebase.fields_hint(), "{branch} {base}");
    }
}
