# Text field cursor Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every TUI text field gets a movable cursor with readline keys, so a typo in the middle of
a title can be fixed in place (#203).

**Architecture:** A new `tdo::lineedit` module holds a `Caret`, a key handler, an insert function
for pastes and a drawing helper. It replaces `form::edit_line` and the hand-written typing in the
search, command and picker handlers. Each owner keeps its text where it is today and adds a
`Caret` next to it; the core `Form` is unchanged.

**Tech Stack:** Rust, ratatui 0.30 / crossterm 0.29 `KeyEvent`, `unicode-width`.

**Spec:** `docs/superpowers/specs/2026-12-19-text-field-cursor-design.md`

## Global Constraints

- The keys, exactly as the spec lists them:
  - `←`/`→` and `Ctrl-b`/`Ctrl-f` move one character.
  - `Alt-b`/`Alt-f`, `Ctrl-←`/`Ctrl-→` and `Alt-←`/`Alt-→` move one word.
  - `Home`/`End` and `Ctrl-a`/`Ctrl-e` go to the start / end.
  - `Backspace` deletes the character before the cursor; `Delete`/`Ctrl-d` the character under it.
  - `Ctrl-w` deletes the word before the cursor, `Ctrl-u` to the start, `Ctrl-k` to the end.
  - Typing and paste insert at the cursor.
- No `Ctrl-Backspace`, no `Ctrl-h` binding, no vim keys.
- `Esc`, `Enter`, `Tab`/`BackTab`/`↑`/`↓` and `Ctrl-s` keep their current meaning everywhere.
  Every existing guard runs before the editor: the discard question, a read-only Alert, Notes and
  List fields, and a busy or pending list form.
- Words are runs of non-whitespace. `Ctrl-w` works as in bash, zsh and vim: it deletes the
  whitespace directly before the cursor and the word, and keeps the space before the word.
- The list form's Color field keeps **bare** `←`/`→` (no modifiers) for cycling the palette.
- The picker keeps **bare** `j`/`k`/`/` while not filtering.
- The cursor glyph is `▏`, drawn at the cursor.
- The cursor goes to the end whenever a field gains focus, a card or row opens, a card is rebased,
  a prompt opens, or a chain `Enter` empties the new row.
- Positions are char indices; widths are measured with `unicode-width`.
- Every commit builds and passes `cargo test -p tdo`.
- Tests isolate `XDG_CONFIG_HOME`, `XDG_STATE_HOME` and `TWYDO_SOCKET`, as the existing helpers
  already do.
- Commit headers pass commitlint: `type(scope): lowercase subject`, at most 100 characters, with
  no agent attribution.

## Review Focus

- **Focus moving away and back without an edit** (Title → `Home` → `Tab` → `BackTab`) must
  reopen the field at its end, and so must a focus set directly in code (`app.rs:1075,1143`,
  `app/newrow.rs:221`, `app/lists.rs:145,221,413`). Pinned in Task 2 (`caret_resets_on_round_trip`,
  `caret_resets_when_focus_is_set_directly`) and Task 3 (`list_form_caret_resets_on_focus`).
- **A paste while the picker is open over a card** must go into the picker's filter, not the
  card. Pinned in Task 3 (`paste_goes_to_picker_over_card`).
- **Non-ASCII and wide characters** (`ą`, `ż`, CJK). Moving and deleting step whole chars, and
  the window never overflows its cells. Pinned in Task 1 (`edits_multibyte_text`,
  `window_counts_wide_chars`).
- **Cursor-only keys are not edits.** They must not dirty a clean card, reset the picker
  selection, refilter the search or clear the new row's error. Pinned in Task 2
  (`motion_keeps_card_clean`, `row_arrow_keeps_error`) and Task 3 (`picker_arrow_keeps_selection`,
  `search_arrow_keeps_selection`).
- **Alt plus a letter that isn't a binding** (`Alt-x`) must not type `x`; today it does. Shift
  plus a letter still types. Pinned in Task 1 (`alt_letter_is_not_typed`).

---

### Task 1: The line editor

**Files:**
- Create: `crates/tdo/src/lineedit.rs`
- Modify: `crates/tdo/src/lib.rs` (add `pub mod lineedit;`)
- Test: `crates/tdo/tests/lineedit.rs`

**Interfaces:**
- Produces:
  - `#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)] pub enum Caret { #[default] End, At(usize) }`
    is a char index, or the end of the text, which follows the text as it grows.
  - `impl Caret { pub fn index(self, text: &str) -> usize }` returns the index clamped to
    `text.chars().count()`; `End` gives the count.
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum Edit { Ignored, Moved, Changed }`.
  - `pub fn edit(text: &mut String, caret: &mut Caret, k: KeyEvent) -> Edit` applies one key.
    After a handled key the caret is normalised: an index equal to the char count is stored as
    `End`.
  - `pub fn insert(text: &mut String, caret: &mut Caret, s: &str)` inserts `s` verbatim at the
    caret and leaves the caret after it. Callers flatten pastes with `form::one_line` first.
  - `pub fn window(text: &str, caret: Caret, width: usize) -> String` returns the visible part of
    `text`, with control chars shown as spaces and `▏` at the caret, in at most `width` cells.

**Key rules for `edit`:**
- **Typing:** `Char(c)` with neither `CONTROL` nor `ALT` (`SHIFT` allowed) inserts and returns
  `Changed`.
- **Not handled:** any other `Char` with `ALT` or `CONTROL` that is not in the table returns
  `Ignored`. So do `Esc`, `Enter`, `Tab`, `BackTab`, `Up`, `Down` and every key not listed.
- **Return values:** a motion returns `Moved`, even at a boundary. A deletion returns `Changed`
  if it removed text, else `Moved`, so the caller still treats the key as consumed.
- **Words:** word left skips whitespace, then non-whitespace. Word right skips whitespace, then
  non-whitespace, landing after the word (readline's `forward-word`).
- **`Ctrl-w`:** delete what word left skips (whitespace, then non-whitespace).
- **Window:**
  - At width 0 it returns `""`; at width 1, `"▏"`.
  - If the text with `▏` fits, show all of it.
  - Otherwise, if the longest suffix that fits contains the `▏`, show that suffix.
  - Otherwise start at the char that leaves at most `width / 3` cells before the `▏` and fill to
    `width` cells.
  - Never use an ellipsis. Measure every char with `UnicodeWidthChar` (0 for none).

- [ ] **Step 1: Write the failing tests** in `crates/tdo/tests/lineedit.rs`, with helpers `key`,
  `ctrl`, `alt`, `code`, `run(text, caret, keys) -> (String, Caret)`:
  - `typing_inserts_at_caret`: `"helo"`, caret `At(3)`, type `l` gives `("hello", At(4))`.
  - `typing_at_end_stays_end`: `"ab"`, `End`, type `c` gives `("abc", End)`.
  - `left_right_and_ctrl_b_f`: `"abc"`, `End`; `←` gives `At(2)`, `Ctrl-b` gives `At(1)`,
    `→` gives `At(2)`, `Ctrl-f` gives `End`. `→` at `End` returns `Edit::Moved` and stays `End`.
  - `home_end_ctrl_a_e`: `"abc"`; `Home` gives `At(0)`, `End` gives `End`, `Ctrl-a` gives
    `At(0)`, `Ctrl-e` gives `End`.
  - `word_motions`: `"fix the  typo"`, `End`.
    - `Alt-b` gives `At(9)`, then `Ctrl-←` gives `At(4)`, then `Alt-←` gives `At(0)`.
    - Then `Alt-f` gives `At(3)`, `Ctrl-→` gives `At(7)`, `Alt-→` gives `End`.
  - `backspace_and_delete`:
    - `"abc"`, `At(1)`: `Backspace` gives `("bc", At(0))`; `Delete` from `At(1)` gives `("ac", At(1))`.
    - `Ctrl-d` at `End` returns `Edit::Moved` and leaves the text unchanged.
  - `ctrl_w_works_like_a_shell`:
    - `"Call the plumber"`, `End` gives `("Call the ", End)`.
    - `"Zażółć gęśl"`, `End` gives `("Zażółć ", End)`, then again gives `("", End)`.
    - `"abc  "`, `End` gives `("", End)`.
    - `"fix teh typo"`, `At(7)` gives `("fix  typo", At(4))`.
    - `"   "`, `End` gives `("", End)`.
  - `ctrl_u_and_ctrl_k`: `"fix teh typo"`, `At(4)`. `Ctrl-u` gives `("teh typo", At(0))`;
    from the original, `Ctrl-k` gives `("fix ", End)`. `Ctrl-u` at `End` empties the field.
  - `alt_letter_is_not_typed`: `Alt-x` returns `Edit::Ignored` and leaves the text unchanged.
    `'X'` with `SHIFT` inserts `X`.
  - `form_keys_are_ignored`: `Esc`, `Enter`, `Tab`, `BackTab`, `Up` and `Down` each return
    `Edit::Ignored`, with text and caret unchanged.
  - `edits_multibyte_text`: `"zażółć"`, `At(3)`. `Backspace` gives `("zaółć", At(2))`; then `→`
    then `Delete` gives `("zaóć", At(3))`.
  - `stale_caret_clamps_to_end`: `""` with `At(5)`: `index` gives 0, and typing `a` gives
    `("a", End)`.
  - `insert_pastes_at_caret`: `"ab"`, `At(1)`, `insert("XY")` gives `("aXYb", At(3))`.
  - `window_shows_cursor_mid_text`: `window("abcdef", At(2), 20)` gives `"ab▏cdef"`.
  - `window_keeps_tail_near_end`: `window("abcdefghij", End, 5)` gives `"ghij▏"`.
  - `window_follows_cursor_far_from_end`: `window("abcdefghij", At(1), 6)` gives `"a▏bcde"`.
    `window("abcdefghij", At(3), 6)` gives `"bc▏def"`.
  - `window_tiny_widths`: `window("abc", At(1), 0)` gives `""`; at width 1 it gives `"▏"`.
  - `window_counts_wide_chars`: `window("日本語テキスト", End, 6)` gives `"スト▏"`.
    `window("日本語テキスト", At(0), 6)` gives `"▏日本"`.
  - `window_flattens_control_chars`: `window("a\tb", End, 10)` gives `"a b▏"`.
- [ ] **Step 2: Run the tests and check that they fail.** Run
  `cargo test -p tdo --test lineedit`. Expected: compile error, because `tdo::lineedit` doesn't
  exist yet.
- [ ] **Step 3: Implement `crates/tdo/src/lineedit.rs`** to the interfaces and rules above, with
  a module doc comment saying it is the shared one-line editor for every TUI text field.
- [ ] **Step 4: Run the tests and check that they pass.** Run
  `cargo test -p tdo --test lineedit`. Expected: all pass.
- [ ] **Step 5: Commit** with
  `git commit -m "feat(tui): add a one-line editor with a movable cursor"`.

### Task 2: Edit card and new row

**Files:**
- Modify: `crates/tdo/src/form.rs`
  - `EditForm` gets the caret
  - `step` resets it
  - `key` and `paste` use `lineedit`
  - `edit_line` stays for `listform.rs` until Task 3
- Modify: `crates/tdo/src/app/newrow.rs` (`NewRow` gets `pub caret: Caret`, initialised at
  `newrow.rs:144`; `row_key`, `row_paste`)
- Modify: `crates/tdo/src/app.rs:1418` (the chain `Enter` sets `row.caret = Caret::End` where it
  clears `row.title`)
- Modify: `crates/tdo/src/ui/card.rs` (`value` takes the caret and draws the focused field with
  `lineedit::window`)
- Modify: `crates/tdo/src/ui/tasks.rs` (`new_row_line` draws with `lineedit::window`; delete `tail`
  if nothing else uses it)
- Test: `crates/tdo/tests/form.rs`, `crates/tdo/tests/app_keys.rs`, `crates/tdo/tests/ui_render.rs`

**Interfaces:**
- Consumes: `Caret`, `Edit`, `edit`, `insert` and `window` from Task 1.
- Produces:
  - `EditForm` keeps a private `caret: (Field, Caret)`.
  - `pub fn caret(&self) -> Caret` returns the stored caret when its field equals `self.focus`,
    else `Caret::End`. That covers a focus set directly in code.
  - `step` stores `(new_focus, Caret::End)`, which covers a round trip by keys.
  - After an edit, `key` and `paste` store `(self.focus, new_caret)`.
  - `wrap`, and so `open`, `new_task` and `rebase`, starts at `(Field::Title, Caret::End)`.

- [ ] **Step 1: Write the failing tests.**
  - `tests/form.rs` `fixes_a_typo_mid_title`: open a sample task, `Ctrl-u`, type
    `"fix teh typo"`. Press `←` five times, `Backspace` twice, type `"he"`. `f.title` is
    `"fix the typo"`.
  - `tests/form.rs` `edits_mid_text_in_every_text_field`: for each of Due, Start, Repeat and an
    editable Alert, reached with the existing `focus` helper: `Ctrl-u`, type `"ac"`, `←`, type
    `"b"`. The field's text is `"abc"`.
  - `tests/form.rs` `caret_resets_on_round_trip`: in Title, `Ctrl-u`, type `"abc"`, `Home`, `Tab`,
    `BackTab`, type `"z"`. `f.title` is `"abcz"`.
  - `tests/form.rs` `caret_resets_when_focus_is_set_directly`: in Title, type `"abc"`, `Home`.
    Set `f.focus = Field::Due` and type `"x"`: `f.due` ends with `x`. Set `f.focus = Field::Title`
    and type `"z"`: `f.title` ends with `z`.
  - `tests/form.rs` `paste_goes_in_at_caret`: Title `"ab"`, `←`, `f.paste("X\n")` gives title
    `"aXb"`.
  - `tests/form.rs` `motion_keeps_card_clean`: open a sample task, press `←`, `Home`, `Alt-f`,
    `End`. `f.is_dirty()` is false, and `Esc` returns `FormAction::Cancel`.
  - `tests/form.rs` `rebase_puts_caret_at_end`: in Title, `Home`. Rebase onto a freshly opened
    form of the same task, type `"z"`: the title ends with `z`.
  - Update the existing `backspace_and_ctrl_w_are_char_aware` in `tests/form.rs`: the first
    `Ctrl-w` now gives `"Zażółć "` (space kept), the second `""`. The `Ctrl-u` tests pass
    unchanged.
  - `tests/app_keys.rs` `row_edits_mid_title`: `o`, type `"ac"`, `←`, type `"b"`. The row's title
    is `"abc"`. Update the existing `row_editing_keys_and_paste`: `Ctrl-w` now gives
    `"Call the "`, and the `Backspace` after it gives `"Call the"`.
  - `tests/app_keys.rs` `row_arrow_keeps_error`: give the row an error, the way the existing
    refused-save tests do, then `←`. `row.error` is still `Some`; typing a char clears it.
  - `tests/app_keys.rs` `chain_row_starts_at_end`: inside a parent, type a title, `Home`, `Enter`,
    and complete the write the way the existing chain tests do. Type `"x"`: the row's title is
    `"x"`.
  - `tests/ui_render.rs` `card_draws_cursor_mid_field`: open the card on a sample task, `Ctrl-u`,
    type `"abcd"`, `←` twice. The rendered buffer contains `"ab▏cd"`.
  - `tests/ui_render.rs` `new_row_draws_cursor_mid_title`: the same for the new row, found with
    `find_in_tasks`.
- [ ] **Step 2: Run the tests and check that they fail.** Run
  `cargo test -p tdo --test form --test app_keys --test ui_render`. Expected: the new tests fail.
- [ ] **Step 3: Wire up the card and the new row.**
  - **Card:** the `EditForm::key` fallback arm calls `lineedit::edit` on `text_mut(focus)` with
    `self.caret()`. `paste` calls `lineedit::insert(t, caret, &one_line(text))`.
  - **New row:** `row_key` clears `row.error` only on `Edit::Changed`. `row_paste` uses `insert`.
  - **Chain reset:** set `row.caret = Caret::End` at `app.rs:1418`, and only there, so a refused
    save keeps its text and caret.
- [ ] **Step 4: Run the tests and check that they pass.** Run `cargo test -p tdo`. Expected:
  everything passes.
- [ ] **Step 5: Commit** with
  `git commit -m "feat(tui): move the cursor in card fields and the new row"`.

### Task 3: List form, picker, search, command, paste routing, and docs

**Files:**
- Modify: `crates/tdo/src/listform.rs`
  - add `caret: (ListField, Caret)` and `pub fn caret(&self) -> Caret`, with the same rules as
    `EditForm`, including the reset on `Tab`/`Up`/`Down`
  - change `key` and `paste`
  - palette cycling only on bare `←`/`→`
- Modify: `crates/tdo/src/form.rs` (delete `edit_line`)
- Modify: `crates/tdo/src/app.rs`
  - `ListPicker` gets `pub query_caret: Caret`
  - `App` gets `pub input_caret: Caret`, initialised at `app.rs:278`
  - change `search_key`, `command_key` and the picker key handler (`app.rs:1287-1300`)
  - `paste` routing
- Modify: the other `ListPicker` literals, which set `query_caret: Caret::End`:
  `crates/tdo/src/app/lists.rs:188`, `crates/tdo/src/app/recovery.rs:79` and
  `crates/tdo/src/term.rs:600` (a test)
- Modify: every place that opens a prompt or clears or takes `input`, which also sets
  `input_caret = Caret::End`: the `/` and `:` entries in `app.rs`, `app.rs:1490`,
  `app/lists.rs:93` and `app/recovery.rs:238`
- Modify: `crates/tdo/src/ui/listcard.rs`, `crates/tdo/src/ui/status.rs`,
  `crates/tdo/src/ui/picker.rs` (drawing, see below)
- Modify: `docs/tui.md`
- Test: `crates/tdo/tests/lists.rs`, `crates/tdo/tests/app_keys.rs`, `crates/tdo/tests/ui_render.rs`

**Interfaces:**
- Consumes: Task 1's API, and the `caret()` pattern from Task 2.
- Produces: `ListForm::caret()`, `ListPicker::query_caret`, `App::input_caret`.

**Behaviour:**
- **Command:**
  - `Backspace` on an empty `:` line leaves command mode; check this before calling `edit`.
  - `Backspace` at the start of a non-empty line stays in command mode.
- **Search:**
  - `Esc` and `Enter` keep exactly what they do today, including resetting `self.cursor`.
  - Otherwise `self.search` is updated and `self.cursor` reset only on `Edit::Changed`.
  - `Backspace` on an empty query is `Moved`, so it changes nothing.
  - `Edit::Ignored` returns without touching anything.
- **Picker:**
  - `Esc`, `Enter` (with its stale-revision guard), `Up`/`Down`, and bare `j`/`k`/`/` while not
    filtering are matched before `edit`.
  - `Edit::Changed` sets `filtering = true` and `p.cursor = 0`. `Edit::Moved` changes neither.
- **List form:** bare `←`/`→` on Color cycle the palette, matched before `edit`; set the caret to
  `End` after cycling. Every other key on Name or Color goes to `edit`.
- **Paste routing** in `App::paste`, first match wins:
  1. picker open: `insert` the `one_line` text into `p.query`, set `filtering = true` and
     `p.cursor = 0`
  2. list form
  3. card
  4. new row
  5. `Mode::Search`: insert into `input`, and update `search` and `cursor` as a typed char would
  6. `Mode::Command`: insert into `input`

  A paste never runs a command or saves. In normal mode it stays a no-op.
- **Drawing:** every field is drawn on one line with `lineedit::window(text, caret, w)`, where `w`
  is the width left after everything else on that line:
  - **List card:** the focused Name or Color value. `w` is the inner width minus the `Name: ` or
    `Color: ` label. The Color hint `(Left/Right: presets)` is dropped when it doesn't fit.
  - **Picker:** while filtering, `Filter: ` plus the window. `w` is the inner width minus
    `Filter: `. The filter row stays visible on a short overlay: the target rows give way first.
  - **Status line:** the `/` and `:` prompts. `w` is the width left after the mode badge and any
    unreadable or sync warning, minus one for the prefix (saturating). The prompt takes priority
    over the focus label and position, as the existing 66-cell test (`ui_render.rs:903-918`)
    requires.

- [ ] **Step 1: Write the failing tests.**
  - `tests/lists.rs`:
    - `list_form_edits_mid_name`: open the list form on a synthetic list, `Ctrl-u`. Type `"Hme"`,
      press `←` twice, type `"o"`. `form.name` is `"Home"`.
    - `list_form_caret_resets_on_focus`: in Name, `Home`, `Tab` to Color, `BackTab` back to Name,
      type `"x"`. Name ends with `x`.
    - `color_bare_arrows_cycle_palette`: on Color, `→` sets it to the next `PALETTE` entry and `←`
      back. Assert the exact entries.
    - `color_modified_arrows_edit_text`: Color `"#ff0000"`, `Alt-←` then type `"x"`. Color is
      exactly `"x#ff0000"`, and `Ctrl-a` then `"y"` gives `"yx#ff0000"`.
  - `tests/app_keys.rs`:
    - `search_edits_mid_query`: `/`, type `"gaden"`, `←` three times, type `"r"`. `a.search` is
      `Some("garden")`.
    - `search_arrow_keeps_selection`: set up a search that matches at least two synthetic tasks,
      `Enter`, move the selection with `j` and assert `a.cursor` is non-zero. Then `/` and `←`:
      `a.cursor` is unchanged. Typing a char resets it to 0.
    - `command_edits_mid_line`: `:`, type `"lst"`, `←` twice, type `"i"`, `Enter`. The command run
      is `list`; assert on its visible effect, as the existing `:list` tests do.
    - `command_backspace_rules`: `:` then `Backspace` returns to `Mode::Normal`. `:`, type `"ab"`,
      `Home`, `Backspace` stays in `Mode::Command` with input `"ab"`.
    - `prompt_reopens_at_end`: `:`, type `"ab"`, `Home`, `Esc`, `:`, type `"c"`. Input is `"c"`
      and the caret is `End`.
    - `picker_edits_mid_filter`: open the picker with `m`, as `press_m_on` does. Type a filter, `←`,
      type a char: the char is at the caret in `p.query`.
    - `picker_arrow_keeps_selection`: open the picker, type a filter matching at least two targets,
      `Down`, and assert `p.cursor` is non-zero. Then `←`: `p.cursor` is unchanged.
    - `picker_bare_keys_only`: with no filter typed, `j` moves the selection; `Ctrl-k` doesn't.
    - `paste_goes_to_picker_over_card`: open a card, open the list picker from its List field, and
      paste `"ab"`. The picker's query is `"ab"` and the card's text is unchanged.
    - `paste_into_search_and_command`: `/` then paste `"gar"` gives `a.search == Some("gar")`. `:`
      then paste `"li\nst"` gives input `"li st"`, still in command mode.
  - `tests/ui_render.rs`:
    - `search_prompt_draws_cursor_mid_query`: `/`, `"abcd"`, `←` twice. The status line contains
      `"/ab▏cd"`.
    - `long_prompt_keeps_cursor_visible`: on a 40-column terminal, `/`, type 60 chars, `Home`.
      The status line contains `"/▏"`.
    - `picker_and_list_card_draw_cursor`: the picker's filter shows `"Filter: a▏b"` after `"ab"`
      and `←`. The list card's Name shows `"Na▏me"` after typing `"Name"` and `←` twice.
  - The existing tests in all three files pass unchanged.
- [ ] **Step 2: Run the tests and check that they fail.** Run
  `cargo test -p tdo --test lists --test app_keys --test ui_render`. Expected: the new tests fail.
- [ ] **Step 3: Implement the wiring, routing and drawing** described above. Then check that no
  other field edits text by itself: review every match of
  `grep -rn "KeyCode::Char\|push_str\|\.pop()\|\.push(c)\|edit_line\|fn paste" crates/tdo/src`.
  Text editing should remain only in `lineedit.rs`; Notes stay in `$EDITOR`.
- [ ] **Step 4: Update `docs/tui.md`.**
  - Add an "Editing text" section with the spec's key table. Note that `Alt` keys and modified
    arrows depend on the terminal (on macOS, "use Option as Meta").
  - Replace the key lists at lines 251–252 (new row) and 297–298 (card) with a sentence linking to
    it. Keep the one-line paste note.
  - Mention the section where the list form, `/`, `:` and the picker are described.
- [ ] **Step 5: Run everything and check that it passes.**
  - `cargo test -p tdo`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo fmt --check`
  - `python3 tools/check_links.py`

  Expected: all clean.
- [ ] **Step 6: Commit** with
  `git commit -m "feat(tui): move the cursor in list, picker, search and command fields"`.
