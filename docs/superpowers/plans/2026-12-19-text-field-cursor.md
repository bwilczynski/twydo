# Text field cursor Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every TUI text field gets a movable cursor with readline keys, so a typo in the middle of
a title can be fixed in place (#203).

**Architecture:** A new `tdo::lineedit` module holds a `Caret`, a key handler and a drawing helper.
It replaces `form::edit_line` and the hand-written typing code in the search, command and picker
handlers. Each owner keeps its text where it is today and adds a `Caret` next to it. The core
`Form` is unchanged.

**Tech Stack:** Rust, ratatui 0.30 / crossterm `KeyEvent`, `unicode-width`.

**Spec:** `docs/superpowers/specs/2026-12-19-text-field-cursor-design.md`

## Global Constraints

- The keys, exactly as the spec lists them:
  - `←`/`→` and `Ctrl-b`/`Ctrl-f` move one character.
  - `Alt-b`/`Alt-f`, `Ctrl-←`/`Ctrl-→` and `Alt-←`/`Alt-→` move one word.
  - `Home`/`End` and `Ctrl-a`/`Ctrl-e` go to the start / end.
  - `Backspace` deletes the character before the cursor; `Delete`/`Ctrl-d` the character under it.
  - `Ctrl-w` deletes the word before the cursor, `Ctrl-u` to the start, `Ctrl-k` to the end.
  - Typing and paste insert at the cursor.
- No `Ctrl-Backspace`. No vim keys.
- `Esc`, `Enter`, `Tab`/`BackTab`/`↑`/`↓` and `Ctrl-s` keep their current meaning in every field.
- Words are runs of non-whitespace (the rule `Ctrl-w` already uses).
- The list form's Color field keeps `←`/`→` for cycling the palette.
- The picker keeps `j`/`k` while not filtering.
- The cursor glyph is `▏`, drawn at the cursor.
- The cursor is at the end whenever a field gains focus, a card or row opens, or a card is rebased.
- Positions are char indices; widths are measured with `unicode-width`.
- Tests isolate `XDG_CONFIG_HOME`, `XDG_STATE_HOME` and `TWYDO_SOCKET` (as the existing test
  helpers already do).
- Commit headers pass commitlint: `type(scope): lowercase subject`, at most 100 characters, with
  no agent attribution.

## Review Focus

- **Non-ASCII and wide characters** (`ą`, `ż`, CJK, emoji). Moving and deleting step whole chars,
  never split UTF-8. The window measures cells, so a wide char never overflows the field. Pinned in
  Task 1 (`edits_multibyte_text`, `window_counts_wide_chars`).
- **A cursor left behind by a focus change made outside `key()`**, for example `form.focus = …` in
  `app.rs:1075`, `newrow.rs:221` or `lists.rs:145`. The newly focused field must start at its end,
  not at a stale index. Pinned in Task 2 (`caret_resets_when_focus_is_set_directly`) and Task 3
  (`list_form_caret_resets_on_focus`).
- **Alt plus a letter that is not a binding** (for example `Alt-x`) must not type `x`. Today it
  does, because only `Ctrl` is checked. Shift plus a letter must still type. Pinned in Task 1
  (`alt_letter_is_not_typed`).
- **Cursor-only keys must not count as edits.** They must not reset the picker selection, refilter
  the search or clear the new row's error. Pinned in Task 3 (`picker_arrow_keeps_selection`) and
  Task 2 (`row_arrow_keeps_error`).
- **A field emptied under the caret** (the new row clears its title after `Enter` in a chain; a
  rebase replaces text). Typing must go in at the end. Pinned in Task 1
  (`stale_caret_clamps_to_end`).

---

### Task 1: The line editor

**Files:**
- Create: `crates/tdo/src/lineedit.rs`
- Modify: `crates/tdo/src/lib.rs` (add `pub mod lineedit;`)
- Test: `crates/tdo/tests/lineedit.rs`

**Interfaces:**
- Produces:
  - `#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)] pub enum Caret { #[default] End, At(usize) }`
    is a char index, or the end of the text, which follows it as it grows.
  - `impl Caret { pub fn index(self, text: &str) -> usize }` returns the char index clamped to
    `text.chars().count()`; `End` gives the count.
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum Edit { Ignored, Moved, Changed }`.
  - `pub fn edit(text: &mut String, caret: &mut Caret, k: KeyEvent) -> Edit` applies one key.
    After any handled key the caret is normalised: an index equal to the char count is stored as
    `End`.
  - `pub fn insert(text: &mut String, caret: &mut Caret, s: &str)` inserts `s` verbatim at the
    caret and leaves the caret after it. Callers flatten a paste with `form::one_line` first.
  - `pub fn window(text: &str, caret: Caret, width: usize) -> String` returns the visible part of
    `text`, with control chars shown as spaces, and `▏` at the caret, in at most `width` cells.

**Key rules for `edit`:**
- **Typing:** `Char(c)` with neither `CONTROL` nor `ALT` (`SHIFT` allowed) inserts and returns
  `Changed`.
- **Not handled:** any other `Char` with `ALT` or `CONTROL` that is not in the table returns
  `Ignored`. So do `Esc`, `Enter`, `Tab`, `BackTab`, `Up` and `Down`, which the caller handles.
- **Return values:** a motion returns `Moved` even at a boundary. A deletion returns `Changed`
  only if text was removed, else `Moved`. That way the caller still treats the key as consumed.
- **Words:** word left skips whitespace, then non-whitespace. Word right skips whitespace, then
  non-whitespace, landing after the word (readline's `forward-word`). `Ctrl-w` deletes
  what word left would skip.
- **Window:** if the text with `▏` fits, show all of it. Otherwise show the longest suffix that
  fits, when that suffix contains the `▏`. Otherwise start at the char that leaves at most
  `width / 3` cells before the `▏` and fill to `width` cells. Never use an ellipsis.

- [ ] **Step 1: Write the failing tests** in `crates/tdo/tests/lineedit.rs`, with helpers `key`,
  `ctrl`, `alt`, `code`, `run(text, caret, keys) -> (String, Caret)`:
  - `typing_inserts_at_caret`: `"helo"`, caret `At(3)`, type `l` gives `("hello", At(4))`.
  - `typing_at_end_stays_end`: `"ab"`, `End`, type `c` gives `("abc", End)`.
  - `left_right_and_ctrl_b_f`: `"abc"`, `End`; `←` gives `At(2)`, `Ctrl-b` gives `At(1)`,
    `→` gives `At(2)`, `Ctrl-f` gives `End`. `→` at `End` gives `Edit::Moved` and stays `End`.
  - `home_end_ctrl_a_e`: `"abc"`; `Home` gives `At(0)`, `End` gives `End`, `Ctrl-a` gives
    `At(0)`, `Ctrl-e` gives `End`.
  - `word_motions`: `"fix the  typo"`, `End`.
    - `Alt-b` gives `At(9)`, then `Ctrl-←` gives `At(4)`, then `Alt-←` gives `At(0)`.
    - Then `Alt-f` gives `At(3)`, `Ctrl-→` gives `At(7)`, `Alt-→` gives `End`.
  - `backspace_and_delete`:
    - `"abc"`, `At(1)`: `Backspace` gives `("bc", At(0))`; `Delete` from `At(1)` gives `("ac", At(1))`.
    - `Ctrl-d` at `End` gives `Edit::Moved` and leaves the text unchanged.
  - `ctrl_w_deletes_word_before_caret`: `"fix teh typo"`, `At(7)`, `Ctrl-w` gives
    `("fix  typo", At(4))`.
  - `ctrl_u_and_ctrl_k`: `"fix teh typo"`, `At(4)`. `Ctrl-u` gives `("teh typo", At(0))`;
    from the original, `Ctrl-k` gives `("fix ", End)`. `Ctrl-u` at `End` empties the field.
  - `alt_letter_is_not_typed`: `Alt-x` gives `Edit::Ignored` and leaves the text unchanged.
    A shifted `'X'` with `SHIFT` inserts `X`.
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
    `window("abcdefghij", At(3), 6)` gives `"bc▏def"` (6 / 3 = 2 cells before the `▏`).
  - `window_counts_wide_chars`: `window("日本語テキスト", End, 6)` is at most 6 cells wide
    (`unicode_width`) and ends with `▏`.
- [ ] **Step 2: Run the tests and check that they fail.** Run
  `cargo test -p tdo --test lineedit`. Expected: compile error, because `tdo::lineedit` doesn't
  exist yet.
- [ ] **Step 3: Implement `crates/tdo/src/lineedit.rs`** to the interfaces and key rules above.
  Give it a module doc comment saying it is the shared one-line editor for every TUI text field.
- [ ] **Step 4: Run the tests and check that they pass.** Run
  `cargo test -p tdo --test lineedit`. Expected: all pass.
- [ ] **Step 5: Commit** with
  `git commit -m "feat(tui): add a one-line editor with a movable cursor"`.

### Task 2: Edit card and new row

**Files:**
- Modify: `crates/tdo/src/form.rs`
  - remove `edit_line`
  - add the caret to `EditForm`
  - `paste` inserts at the caret
- Modify: `crates/tdo/src/app/newrow.rs` (`NewRow` gets `pub caret: Caret`; `row_key`, `row_paste`)
- Modify: `crates/tdo/src/ui/card.rs` (`value` draws with `lineedit::window`)
- Modify: `crates/tdo/src/ui/tasks.rs` (`new_row_line` draws with `lineedit::window`; delete
  `tail` if nothing else uses it)
- Test: `crates/tdo/tests/form.rs`, `crates/tdo/tests/app_keys.rs`, `crates/tdo/tests/ui_render.rs`

**Interfaces:**
- Consumes: `Caret`, `Edit`, `edit`, `insert` and `window` from Task 1.
- Produces:
  - `EditForm` keeps a private `caret: (Field, Caret)`.
  - `pub fn caret(&self) -> Caret` returns the stored caret when its field equals `self.focus`,
    else `Caret::End`. This is what makes direct `focus` assignments safe.
  - After an edit, `key` stores `(self.focus, new_caret)`.
  - `wrap` (and therefore `open`, `new_task` and `rebase`) starts at `(Field::Title, Caret::End)`.

- [ ] **Step 1: Write the failing tests.**
  - `tests/form.rs` `fixes_a_typo_mid_title`: open a sample task and focus Title, then `Ctrl-u` and
    type `"fix teh typo"`. Press `←` four times, `Backspace` twice, type `"he"`.
    `f.title` is `"fix the typo"`.
  - `tests/form.rs` `caret_resets_when_focus_is_set_directly`: in Title, type `"abc"` and press
    `Home`. Set `f.focus = Field::Due` and type `"x"`; `f.due` ends with `x`. Set
    `f.focus = Field::Title` and type `"z"`; `f.title` ends with `z`.
  - `tests/form.rs` `paste_goes_in_at_caret`: Title `"ab"`, `←`, `f.paste("X\n")` gives title
    `"aXb"`.
  - Existing `Ctrl-u` and `Ctrl-w` tests in `tests/form.rs` still pass unchanged (the caret is at
    the end).
  - `tests/app_keys.rs` `row_edits_mid_title`: open a new row with `o`, type `"ac"`, press `←`,
    type `"b"`. The row's title is `"abc"`.
  - `tests/app_keys.rs` `row_arrow_keeps_error`: give the row an error (the way the existing
    refused-save tests do), press `←`. `row.error` is still `Some`. Typing a char clears it.
  - `tests/ui_render.rs` `card_draws_cursor_mid_field`: open the card on a sample task, `Ctrl-u`,
    type `"abcd"`, `←` twice. The rendered buffer contains `"ab▏cd"`.
  - `tests/ui_render.rs` `new_row_draws_cursor_mid_title`: the same for the new row, found with
    `find_in_tasks`.
- [ ] **Step 2: Run the tests and check that they fail.** Run
  `cargo test -p tdo --test form --test app_keys --test ui_render`. Expected: the new tests fail.
- [ ] **Step 3: Wire up the card and the new row.**
  - **`EditForm::key`:** the fallback arm calls `lineedit::edit` on `text_mut(focus)` with the
    current caret.
  - **`paste`:** call `lineedit::insert(t, caret, &one_line(text))`.
  - **`row_key`:** clear `row.error` only on `Edit::Changed`. `row_paste` uses `insert`.
  - **After a chain `Enter`:** wherever `save_row` empties `row.title`, set `row.caret` to `End`.
  - **Drawing:** `card::value` for the focused field calls
    `lineedit::window(text, form.caret(), w)`, so `value` takes the caret as a parameter.
    `new_row_line` uses `window(&row.title, row.caret, title_w)`.
- [ ] **Step 4: Run the tests and check that they pass.** Run `cargo test -p tdo`. Expected:
  everything passes.
- [ ] **Step 5: Commit** with
  `git commit -m "feat(tui): move the cursor in card fields and the new row"`.

### Task 3: List form, picker, search, command, and docs

**Files:**
- Modify: `crates/tdo/src/listform.rs` (add `caret: (ListField, Caret)` with
  `pub fn caret(&self) -> Caret`, same rule as `EditForm`; `key` and `paste`)
- Modify: `crates/tdo/src/app.rs`
  - `ListPicker` gets `pub query_caret: Caret`
  - `App` gets `pub input_caret: Caret`
  - change `search_key`, `command_key` and the picker's key handler
  - reset `input_caret` to `End` wherever `input` is cleared or a mode is entered
- Modify: `crates/tdo/src/ui/listcard.rs` (the focused Name or Color value is drawn with `window`)
- Modify: `crates/tdo/src/ui/status.rs` (the `/` and `:` prompts are drawn with
  `window(&app.input, app.input_caret, w)`, where `w` is the prompt's width minus the one-char
  prefix)
- Modify: `crates/tdo/src/ui/picker.rs` (draw `Filter: ` plus `window(query, query_caret, w)`
  while filtering)
- Modify: `docs/tui.md`
- Test: `crates/tdo/tests/lists.rs`, `crates/tdo/tests/app_keys.rs`, `crates/tdo/tests/ui_render.rs`

**Interfaces:**
- Consumes: Task 1's API, and the `caret()` pattern from Task 2.
- Produces: `ListForm::caret()`, `ListPicker::query_caret`, `App::input_caret`.

**Behaviour to keep:**
- `Backspace` on an empty `:` line leaves command mode. Check this before calling `edit`.
- Search sets `self.search` and resets `self.cursor` only on `Edit::Changed`. On `Edit::Ignored`
  it returns without touching anything (today's `_ => return`).
- In the picker, `j`/`k`/`/` while not filtering and `Up`/`Down` are matched before `edit`.
  `Edit::Changed` sets `filtering = true` and `p.cursor = 0`. `Edit::Moved` changes neither.
- In the list form, `←`/`→` on Color still cycle the palette, matched before `edit`; set the caret
  to `End` after cycling. Other keys go to `edit` for Name and Color.

- [ ] **Step 1: Write the failing tests.**
  - `tests/lists.rs` `list_form_edits_mid_name`: open the list form on a synthetic list and
    `Ctrl-u`. Type `"Hme"`, press `←` twice, type `"o"`. `form.name` is `"Home"`.
  - `tests/lists.rs` `list_form_caret_resets_on_focus`: in Name, press `Home`, `Tab` to Color,
    type `"x"`. Color ends with `x`.
  - `tests/lists.rs` `color_arrows_still_cycle_palette`: the existing palette test still passes.
    Add `Ctrl-a` then type `"#"` on Color: the text starts with `#`.
  - `tests/app_keys.rs` `search_edits_mid_query`: `/`, type `"gaden"`, `←` three times, type
    `"r"`. `a.search` is `Some("garden")`.
  - `tests/app_keys.rs` `search_arrow_does_not_refilter`: after `/` and some typing, move the
    selection down, then press `←`. `a.cursor` is unchanged.
  - `tests/app_keys.rs` `command_edits_mid_line` and `command_backspace_on_empty_leaves`: `:`,
    type `"lst"`, `←` twice, type `"i"`, `Enter`. The command run is `list` (assert on its visible
    effect, as the existing `:list` tests do). `:` then `Backspace` returns to `Mode::Normal`.
  - `tests/app_keys.rs` `picker_edits_mid_filter` and `picker_arrow_keeps_selection`: open the
    picker (`m`, as `press_m_on` does). Type a filter, `←`, then type a char: the query has the char
    at the caret. With no filter typed, `j` moves the selection; with a filter typed, `←` keeps
    `p.cursor`.
  - `tests/ui_render.rs` `search_prompt_draws_cursor_mid_query`: `/`, `"abcd"`, `←` twice. The
    status line contains `"/ab▏cd"`.
- [ ] **Step 2: Run the tests and check that they fail.** Run
  `cargo test -p tdo --test lists --test app_keys --test ui_render`. Expected: the new tests fail.
- [ ] **Step 3: Implement the wiring** described under the Files and Behaviour sections above.
  Afterwards, `grep -rn "\.push(c)\|edit_line" crates/tdo/src` finds no text-field typing left
  outside `lineedit.rs`.
- [ ] **Step 4: Update `docs/tui.md`.**
  - Add an "Editing text" section with the spec's key table, plus a note that `Alt` keys on macOS
    need "use Option as Meta".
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
