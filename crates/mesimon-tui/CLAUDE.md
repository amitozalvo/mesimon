# crates/mesimon-tui

Loaded when a session works under this directory; the root `CLAUDE.md` still applies.

**A paste is one event, and only a text field takes it.** `App::tick` routes `Event::Paste` to
`App::on_paste`; `EditBuffer::paste` flattens to one line (newlines become spaces) under the
field's byte `limit` — the same number the daemon caps at. A new text field passes its limit to
`EditBuffer::new` and joins `App::text_field`, or the layout pause (T-458) reads its Hebrew as
a stray key. `TextArea::paste` is the multi-line counterpart: newlines kept, CRLF
normalised, same limit.

## Standing dialog and failure rules (owner, 2026-12-29)

1. **Every dialog has a backdrop.** Use `dialog::frame` on every screen. It dims the screen once
   per draw, keeping the footer, the Board's anchor card and the lit phase of a linked card
   clear. Omitting the backdrop requires explicit owner approval.
2. **Never let the person wait unknowingly.** Show a non-dismissible `Fixing` dialog in plain
   English before starting a repair. Close it on success or turn it into a dismissible
   `Failed` dialog in place by a bounded deadline.
3. **Use one shared failure funnel.** One data-driven dialog handles `Fixing` → `Failed`.
   Callers supply only plain words and an optional retry. Remove old one-off failure strings
   as callers migrate. Keep per-case UI branches and duplicate dialogs out.
4. **Route failures to whoever started the action.** For a person's action, show the shared
   dialog if they are still on that ticket or view. If they moved on while the action ran,
   mark the card and keep their draft. Report a crown's or agent's failure clearly back to
   that initiator so they can retry. Never open a dialog for the person in that case.

## Traps that were measured

- **tmux keeps one XTVERSION reply per client and types the next one.** Its own attach-time
  query takes iTerm2's `ESC P >|iTerm2 …`; a pane that asks again through a passthrough gets
  the reply back as M-P plus text (T-488). `extended-keys` stays `on`, never `always`: snacks.nvim
  routes its probe around tmux only under `on`, and the root `S-Enter` bind carries Shift+Enter
  to the panes that never asked.
- **iTerm2 does not repaint a cell whose only change is its underline colour** (3.6, T-696): a
  whole line rewritten shows the new colour, one cell rewritten keeps the old. `quiet.rs` writes
  such a cell twice, bare then underlined, inside the frame's synchronized update.
- **A terminal reads a wrapped address one row at a time** (T-2194): the board's rows are cursor
  moves, never soft wraps. A web link reaches the terminal as OSC 8 through `quiet::draw_linked`,
  from the marks a renderer leaves (`rich::MarkedLink`); find links before wrapping, never row by
  row. `hyperlink.rs` has the rule for which terminals are told.
- **A kitty key-release report outlives the keypress, and tmux types it.** Under the pushed
  flags a release is `CSI code;mods:3 u`; tmux 3.6a's CSI-u parser stops at the `:` and passes
  it to the pane as text. `restore_terminal` pops the flags and then fences on a
  cursor-position reply before the attach (`settle_key_reports`), so nothing reported under the
  flags reaches the tmux client.
