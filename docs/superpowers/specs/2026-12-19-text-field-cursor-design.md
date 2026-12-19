# Text field cursor (#203)

## Intent

Fixing a typo in the middle of a title means backspacing to it and retyping everything after it,
because no TUI text field has a movable cursor: every one is append-only, and the `▏` is always
drawn at the end. Give every text field a cursor that moves and edits where it stands, with the
keys a shell prompt uses.

- **Goal:** move to any spot in the text and insert or delete there, in all six text fields.
- **Non-goal:** vim modes. They may come later, built on the same line editor.
- **Anti-goal:** changing what `Esc`, `Enter`, `Tab`/`↑`/`↓` or `Ctrl-s` mean in any field or
  form.

## Approaches

- **A. A cursor with readline keys, shared by all fields (chosen).** It is non-modal, uses the
  same keys as a shell prompt, and leaves `Esc` alone.
- **B. A plus vim normal mode.** This was the user's stated preference in the issue, but it makes
  `Esc` mean two things (normal mode, then cancel), needs a mode indicator and is about three
  times the work. Deferred: the user chose A and will add vim later if it is still missed.
- **C. A crate (`tui-input`, `edtui`).** It ties us to a crate keeping up with ratatui 0.30 and to
  its own handling of `Esc` and drawing, and saves little over A.

## Design

**Fields covered:** the edit card's text fields (title, due, start, repeat, alert), the new row
(`o`/`O`), the list form (name, colour), `/` search, `:` command, and the picker's filter.

**Keys, the same in every field:**

| Key | Action |
|---|---|
| `←` / `→`, `Ctrl-b` / `Ctrl-f` | one character left / right |
| `Alt-b` / `Alt-f`, `Ctrl-←` / `Ctrl-→`, `Alt-←` / `Alt-→` | one word left / right |
| `Home` / `End`, `Ctrl-a` / `Ctrl-e` | start / end |
| `Backspace` | delete the character before the cursor |
| `Delete`, `Ctrl-d` | delete the character under the cursor |
| `Ctrl-w` | delete the word before the cursor |
| `Ctrl-u` | delete to the start (whole field when the cursor is at the end, as today) |
| `Ctrl-k` | delete to the end |
| typing, paste | insert at the cursor (paste still flattened to one line) |

**Shape:** one line editor in `crates/tdo/src/form.rs` replaces `edit_line` and the three copies of
the code in `app.rs` (search, command, picker). It takes the text, a cursor (a char index) and a
key. The cursor belongs to the TUI, not to `twydo_core::form::Form`, which keeps plain strings.

**Behaviour:**

- The cursor goes to the end of a field when the field gains focus, when a card or row opens, and
  after a rebase. It is clamped whenever the text changes underneath it.
- `Backspace` on an empty `:` line still leaves command mode. Search still filters on every edit.
- `Delete`/`Ctrl-d` at the end of the field does nothing.

**Drawing:** the `▏` is drawn at the cursor rather than at the end. A field too long for its width
scrolls so the cursor stays in view: the end is shown while the cursor is near it (as today),
otherwise a window around the cursor.

## Builder's calls (proposed, correctable)

- **Words** are runs of non-whitespace, the same rule `Ctrl-w` uses today, so `Alt-b`, `Alt-f` and
  `Ctrl-w` agree with each other.
- **The list form's colour field** keeps `←`/`→` for cycling the palette. The other cursor keys
  still work there.
- **The picker** keeps `j`/`k` for moving through the list while no filter is being typed.
- **The cursor glyph** stays `▏`, inserted at the cursor position, rather than the terminal's
  hardware cursor.
- **Tests:** unit tests for the line editor, plus key-level tests in each field's existing test
  style. `docs/tui.md` gets a single editing-keys table that the new-row and card sections link
  to.
- **Keyboard encoding:** tdo keeps the terminal's standard encoding (no kitty keyboard protocol).
  Every key above arrives distinctly on common Linux terminals. `Ctrl-Backspace` is left out
  because many terminals send it as `Backspace` or `Ctrl-h`; `Ctrl-w` does that job. On macOS,
  `Alt`/`Option` keys need the terminal's "use Option as Meta" setting.
