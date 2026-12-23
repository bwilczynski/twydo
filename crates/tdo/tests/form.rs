//! The edit form's state machine, on synthetic sample tasks.

use std::path::PathBuf;

use chrono::{NaiveDate, NaiveTime, Weekday};
use chrono_tz::Tz;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::form::{EditForm, Field, FormAction, NO_CHANGES, NewTarget, Rebased};
use twydo_core::edit::{Change, Due, NewTask, Op};
use twydo_core::ical::value::IcalDateTime;
use twydo_core::model::Task;
use twydo_core::repeatinput::{self, EXAMPLES};

const NY: Tz = chrono_tz::America::New_York;
const WD: [Weekday; 5] = [
    Weekday::Mon,
    Weekday::Tue,
    Weekday::Wed,
    Weekday::Thu,
    Weekday::Fri,
];

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, 4).unwrap()
}

fn tasks() -> Vec<Task> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/standard-vdir");
    twydo_core::vdir::load(&root).unwrap().tasks
}

fn task(summary: &str) -> Task {
    tasks().into_iter().find(|t| t.summary == summary).unwrap()
}

fn item_of(t: &Task) -> bool {
    t.parent.is_some()
}

fn form(summary: &str) -> EditForm {
    let t = task(summary);
    EditForm::open(&t, item_of(&t), NY)
}

fn changes(f: &EditForm) -> Result<Vec<Change>, String> {
    f.changes(today(), &WD)
}

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn type_str(f: &mut EditForm, s: &str) {
    for c in s.chars() {
        f.key(key(c));
    }
}

/// Move focus to `field` with Tab.
fn focus(f: &mut EditForm, field: Field) {
    for _ in 0..12 {
        if f.focus == field {
            return;
        }
        f.key(code(KeyCode::Tab));
    }
    panic!("cannot reach {field:?}");
}

#[test]
fn unchanged_form_has_no_changes() {
    for s in [
        "Pay water bill",
        "Pay rent",
        "Read the saved article",
        "Packing list",
    ] {
        assert_eq!(changes(&form(s)), Ok(vec![]), "{s}");
    }
}

#[test]
fn typed_due_becomes_change() {
    let mut f = form("Pay water bill");
    focus(&mut f, Field::Due);
    f.key(ctrl('u'));
    type_str(&mut f, "fri 5pm");
    let at = NaiveDate::from_ymd_opt(2026, 11, 6)
        .unwrap()
        .and_time(NaiveTime::from_hms_opt(17, 0, 0).unwrap());
    assert_eq!(changes(&f), Ok(vec![Change::Due(Some(Due::Time(at)))]));
}

#[test]
fn cleared_due_is_none() {
    let mut f = form("Buy stamps");
    focus(&mut f, Field::Due);
    f.key(ctrl('u'));
    assert_eq!(changes(&f), Ok(vec![Change::Due(None)]));
}

#[test]
fn bad_due_is_error() {
    let mut f = form("Buy stamps");
    focus(&mut f, Field::Due);
    f.key(ctrl('u'));
    type_str(&mut f, "someday");
    assert_eq!(changes(&f), Err("due: can't read date \"someday\"".into()));
}

#[test]
fn timed_start_input() {
    let mut f = form("Buy stamps");
    focus(&mut f, Field::Start);
    type_str(&mut f, "fri 10am");
    let at = NaiveDate::from_ymd_opt(2026, 11, 6)
        .unwrap()
        .and_time(NaiveTime::from_hms_opt(10, 0, 0).unwrap());
    assert_eq!(changes(&f), Ok(vec![Change::Start(Some(Due::Time(at)))]));
    assert_eq!(
        f.preview(Field::Start, today(), &WD).as_deref(),
        Some("→ Fri 6 Nov 10:00")
    );
}

/// A card on a task whose start has a time.
fn timed_start_form() -> EditForm {
    let mut t = task("Buy stamps");
    t.start = Some(IcalDateTime::Floating(
        NaiveDate::from_ymd_opt(2026, 11, 6)
            .unwrap()
            .and_time(NaiveTime::from_hms_opt(10, 0, 0).unwrap()),
    ));
    EditForm::open(&t, item_of(&t), NY)
}

/// Review focus 1: opening and saving a timed start unchanged writes nothing.
#[test]
fn unchanged_timed_start_writes_nothing() {
    let f = timed_start_form();
    assert_eq!(changes(&f), Ok(vec![]));
    assert_eq!(
        f.preview(Field::Start, today(), &WD).as_deref(),
        Some("→ Fri 6 Nov 10:00")
    );
}

/// Review focus 5: a bare date drops only the time; an empty field removes the start.
#[test]
fn bare_date_drops_start_time() {
    let mut f = timed_start_form();
    focus(&mut f, Field::Start);
    f.key(ctrl('u'));
    type_str(&mut f, "fri");
    assert_eq!(
        changes(&f),
        Ok(vec![Change::Start(
            NaiveDate::from_ymd_opt(2026, 11, 6).map(Due::Date)
        )])
    );
    f.key(ctrl('u'));
    assert_eq!(changes(&f), Ok(vec![Change::Start(None)]));
}

#[test]
fn empty_title_is_error() {
    let mut f = form("Buy stamps");
    f.key(ctrl('u'));
    assert_eq!(changes(&f), Err("title must not be empty".into()));
    type_str(&mut f, "  ");
    assert_eq!(changes(&f), Err("title must not be empty".into()));
}

#[test]
fn title_and_notes_changes_in_field_order() {
    let mut t = task("Pay water bill");
    t.description = Some("n".into());
    let mut f = EditForm::open(&t, false, NY);
    f.set_notes(String::new());
    type_str(&mut f, "!");
    assert_eq!(
        changes(&f),
        Ok(vec![
            Change::Summary("Pay water bill!".into()),
            Change::Description(None)
        ])
    );
    f.set_notes("a\nb".into());
    assert_eq!(
        changes(&f).unwrap()[1],
        Change::Description(Some("a\nb".into()))
    );
}

#[test]
fn backspace_and_ctrl_w_are_char_aware() {
    let mut f = form("Buy stamps");
    f.key(ctrl('u'));
    type_str(&mut f, "Zażółć gęślą");
    f.key(code(KeyCode::Backspace));
    assert_eq!(f.title, "Zażółć gęśl");
    f.key(ctrl('w'));
    assert_eq!(f.title, "Zażółć ");
    f.key(ctrl('w'));
    assert_eq!(f.title, "");
    f.key(code(KeyCode::Backspace));
    assert_eq!(f.title, "");
}

#[test]
fn enter_saves_or_asks_for_editor() {
    let mut f = form("Buy stamps");
    assert_eq!(f.key(code(KeyCode::Enter)), FormAction::Save);
    assert_eq!(f.key(ctrl('s')), FormAction::Save);
    assert_eq!(f.key(code(KeyCode::Esc)), FormAction::Cancel);
    focus(&mut f, Field::Notes);
    assert_eq!(f.key(code(KeyCode::Enter)), FormAction::EditNotes);
    assert_eq!(f.key(key('q')), FormAction::None);
    assert_eq!(f.notes, "", "typing does not edit notes");
}

#[test]
fn preview_shows_parsed_or_error() {
    let mut f = form("Buy stamps");
    assert_eq!(
        f.preview(Field::Due, today(), &WD).as_deref(),
        Some("→ Mon 2 Nov")
    );
    assert_eq!(
        f.preview(Field::Start, today(), &WD).as_deref(),
        Some("→ none")
    );
    assert_eq!(f.preview(Field::Title, today(), &WD), None);
    focus(&mut f, Field::Due);
    f.key(ctrl('u'));
    type_str(&mut f, "fri 5pm");
    assert_eq!(
        f.preview(Field::Due, today(), &WD).as_deref(),
        Some("→ Fri 6 Nov 17:00")
    );
    type_str(&mut f, "x");
    assert_eq!(
        f.preview(Field::Due, today(), &WD).as_deref(),
        Some("can't read date \"fri 5pmx\"")
    );
}

#[test]
fn paste_inserts_one_line_into_focused_field() {
    let mut f = form("Buy stamps");
    f.key(ctrl('u'));
    f.paste("fix door\nand\twindow\r\n");
    assert_eq!(f.title, "fix door and window");
    focus(&mut f, Field::Notes);
    f.paste("ignored");
    assert_eq!(f.notes, "");
}

#[test]
fn title_is_saved_trimmed() {
    let mut f = form("Buy stamps");
    f.key(ctrl('u'));
    type_str(&mut f, "  New title  ");
    assert_eq!(changes(&f), Ok(vec![Change::Summary("New title".into())]));
}

#[test]
fn title_with_only_added_spaces_is_no_change() {
    let mut f = form("Buy stamps");
    type_str(&mut f, "  ");
    assert_eq!(changes(&f), Ok(vec![]));
}

#[test]
fn open_fills_fields() {
    let f = form("Pay water bill");
    assert_eq!(f.uid.as_deref(), Some(task("Pay water bill").uid.as_str()));
    assert_eq!(f.title, "Pay water bill");
    assert_eq!(f.list, "bills");
    assert_eq!(f.due, "2026-11-06 09:00");
    assert_eq!(f.start, "");
    assert_eq!(f.repeat, "");
    assert_eq!(f.notes, "");
    let mut t = task("Pay water bill");
    t.description = Some("line 1\nline 2".into());
    assert_eq!(EditForm::open(&t, false, NY).notes, "line 1\nline 2");
    assert_eq!(f.focus, Field::Title);
    assert_eq!(
        f.fields(),
        vec![
            Field::Title,
            Field::List,
            Field::Due,
            Field::Start,
            Field::Repeat,
            Field::Alert,
            Field::Notes
        ]
    );
    assert_eq!(form("Read the saved article").start, "2026-11-10");
}

#[test]
fn tab_cycles_through_every_field() {
    let mut f = form("Buy stamps");
    let mut seen = vec![f.focus];
    for _ in 0..7 {
        f.key(code(KeyCode::Tab));
        seen.push(f.focus);
    }
    assert_eq!(
        seen,
        vec![
            Field::Title,
            Field::List,
            Field::Due,
            Field::Start,
            Field::Repeat,
            Field::Alert,
            Field::Notes,
            Field::Title
        ]
    );
    f.key(code(KeyCode::BackTab));
    assert_eq!(f.focus, Field::Notes);
    f.key(code(KeyCode::Up));
    assert_eq!(f.focus, Field::Alert);
    f.key(code(KeyCode::Down));
    assert_eq!(f.focus, Field::Notes);
}

#[test]
fn repeat_field_prefills_rule_text() {
    assert_eq!(form("Water plants").repeat, "wed");
    assert_eq!(form("Renew car insurance").repeat, "yearly");
    assert_eq!(form("Buy stamps").repeat, "", "no repeat: empty field");
    for s in ["Water plants", "Renew car insurance"] {
        assert_eq!(changes(&form(s)), Ok(vec![]), "{s}");
    }

    // A rule the syntax cannot say (monthly on a fixed day) is kept as it is: the field
    // starts empty, saving writes no repeat change, and the preview names the rule.
    let mut f = form("Pay rent");
    assert_eq!(f.repeat, "");
    assert_eq!(changes(&f), Ok(vec![]));
    let p = f.preview(Field::Repeat, today(), &WD).unwrap();
    assert!(p.starts_with("→ ") && p.contains("kept"), "{p}");
    // Typing `none` removes it.
    focus(&mut f, Field::Repeat);
    type_str(&mut f, "none");
    assert_eq!(changes(&f), Ok(vec![Change::Repeat(None)]));
}

#[test]
fn repeat_typed_text_becomes_one_change() {
    let mut f = form("Water plants");
    focus(&mut f, Field::Repeat);
    f.key(ctrl('u'));
    type_str(&mut f, "2w after done");
    let want = repeatinput::parse("2w after done", today(), &WD).unwrap();
    assert_eq!(changes(&f), Ok(vec![Change::Repeat(want)]));
    // The same rule in other words is no change.
    f.key(ctrl('u'));
    type_str(&mut f, "every wed");
    assert_eq!(changes(&f), Ok(vec![]));
    f.key(ctrl('u'));
    type_str(&mut f, "fortnightly");
    assert!(changes(&f).unwrap_err().starts_with("repeat: "));
    f.key(ctrl('u'));
    assert_eq!(
        changes(&f),
        Ok(vec![Change::Repeat(None)]),
        "emptied: removed"
    );
}

#[test]
fn repeat_without_due_does_not_invent_one() {
    let mut f = form("Buy stamps");
    focus(&mut f, Field::Repeat);
    type_str(&mut f, "monthly");
    assert!(matches!(
        changes(&f).unwrap().as_slice(),
        [Change::Repeat(Some(_))]
    ));
}

#[test]
fn repeat_preview_and_examples() {
    let mut f = form("Buy stamps");
    assert_eq!(
        f.preview(Field::Repeat, today(), &WD),
        None,
        "unfocused: none"
    );
    focus(&mut f, Field::Repeat);
    assert_eq!(
        f.preview(Field::Repeat, today(), &WD).as_deref(),
        Some(EXAMPLES)
    );
    type_str(&mut f, "monthly");
    assert_eq!(
        f.preview(Field::Repeat, today(), &WD).as_deref(),
        Some("→ Monthly on the 2nd · from due date"),
        "anchored on the due date"
    );
    f.key(ctrl('u'));
    type_str(&mut f, "none");
    assert_eq!(
        f.preview(Field::Repeat, today(), &WD).as_deref(),
        Some("→ none")
    );
    f.key(ctrl('u'));
    type_str(&mut f, "15th");
    assert_eq!(
        f.preview(Field::Repeat, today(), &WD),
        repeatinput::parse("15th", today(), &WD).err(),
        "the parse error"
    );
}

#[test]
fn enter_on_list_picks_and_set_list_moves() {
    let mut f = form("Buy stamps");
    focus(&mut f, Field::List);
    assert_eq!(f.key(code(KeyCode::Enter)), FormAction::PickList);
    f.key(key('x'));
    assert_eq!(f.list, "inbox", "the list is not typed");
    f.set_list("personal".into());
    assert_eq!(f.list, "personal");
}

#[test]
fn save_builds_one_op_with_list_change() {
    let t = task("Buy stamps");
    let mut f = form("Buy stamps");
    assert_eq!(f.save(today(), &WD), Err(NO_CHANGES.to_string()));
    type_str(&mut f, "!");
    assert_eq!(
        f.save(today(), &WD),
        Ok(Op::Save {
            uid: t.uid.clone(),
            changes: vec![Change::Summary("Buy stamps!".into())],
            to: None,
        }),
        "an unchanged list sends no move"
    );
    f.set_list("personal".into());
    assert_eq!(
        f.save(today(), &WD),
        Ok(Op::Save {
            uid: t.uid.clone(),
            changes: vec![Change::Summary("Buy stamps!".into())],
            to: Some("personal".into()),
        })
    );
    // A move alone is a save too; moving back is none.
    let mut f = form("Buy stamps");
    f.set_list("personal".into());
    assert_eq!(
        f.save(today(), &WD),
        Ok(Op::Save {
            uid: t.uid.clone(),
            changes: vec![],
            to: Some("personal".into()),
        })
    );
    f.set_list("inbox".into());
    assert_eq!(f.save(today(), &WD), Err(NO_CHANGES.to_string()));
    f.key(ctrl('u'));
    assert_eq!(
        f.save(today(), &WD),
        Err("title must not be empty".to_string())
    );
}

#[test]
fn new_task_saves_as_create() {
    let target = NewTarget {
        collection: "inbox".into(),
        parent: None,

        due_today: true,
    };
    let mut f = EditForm::new_task(target, "Plan the garden".into(), NY);
    assert_eq!(f.uid, None);
    assert_eq!(f.due, "today");
    assert_eq!(f.focus, Field::Title);
    focus(&mut f, Field::Repeat);
    type_str(&mut f, "monthly");
    let repeat = repeatinput::parse("monthly", today(), &WD).unwrap();
    assert_eq!(
        f.save(today(), &WD),
        Ok(Op::Create(NewTask {
            due: Some(Due::Date(today())),
            repeat,
            ..NewTask::plain("inbox", "Plan the garden")
        }))
    );

    // An item with no dates; a repeat on an undated new task makes it due today.
    let target = NewTarget {
        collection: "personal".into(),
        parent: Some("sv-personal-2".into()),

        due_today: false,
    };
    let f = EditForm::new_task(target, "Socks".into(), NY);
    assert!(!f.fields().contains(&Field::List));
    assert_eq!(
        f.save(today(), &WD),
        Ok(Op::Create(NewTask {
            parent: Some("sv-personal-2".into()),
            ..NewTask::plain("personal", "Socks")
        }))
    );
    let target = NewTarget {
        collection: "inbox".into(),
        parent: None,

        due_today: false,
    };
    let mut f = EditForm::new_task(target, "Stretch".into(), NY);
    focus(&mut f, Field::Repeat);
    type_str(&mut f, "daily");
    assert!(
        matches!(f.save(today(), &WD), Ok(Op::Create(t)) if t.due.is_none() && t.repeat.is_some())
    );
    let f = EditForm::new_task(
        NewTarget {
            collection: "inbox".into(),
            parent: None,

            due_today: false,
        },
        " ".into(),
        NY,
    );
    assert_eq!(
        f.save(today(), &WD),
        Err("title must not be empty".to_string())
    );
}

/// A new item's card shows only what its parent allows, and saves only that: a checklist item
/// added in Today gets no due date, a project item does.
#[test]
fn new_item_saves_only_the_fields_it_shows() {
    let target = NewTarget {
        collection: "personal".into(),
        parent: Some("sv-personal-2".into()),
        due_today: true,
    };
    let mut f = EditForm::new_task(target, "Socks".into(), NY);
    assert!(f.is_subtask);
    assert!(!f.fields().contains(&Field::List));
    assert!(f.fields().contains(&Field::Due));
    focus(&mut f, Field::Due);
    f.key(ctrl('u'));
    type_str(&mut f, "tomorrow");
    assert!(
        matches!(f.save(today(), &WD), Ok(Op::Create(t)) if t.due == Some(Due::Date(today().succ_opt().unwrap())))
    );
}

#[test]
fn emptying_the_repeat_of_a_repeating_task_says_it_removes_it() {
    let mut f = form("Water plants");
    focus(&mut f, Field::Repeat);
    f.key(ctrl('u'));
    let removes = Some("→ none (removes the repeat)");
    assert_eq!(f.preview(Field::Repeat, today(), &WD).as_deref(), removes);
    assert_eq!(changes(&f), Ok(vec![Change::Repeat(None)]));
    type_str(&mut f, "none");
    assert_eq!(f.preview(Field::Repeat, today(), &WD).as_deref(), removes);
    // Unfocused, the cue stays.
    let mut g = form("Water plants");
    focus(&mut g, Field::Repeat);
    g.key(ctrl('u'));
    focus(&mut g, Field::Notes);
    assert_eq!(g.preview(Field::Repeat, today(), &WD).as_deref(), removes);
}

fn esc() -> KeyEvent {
    code(KeyCode::Esc)
}

#[test]
fn clean_card_cancels_on_esc() {
    let mut f = form("Pay water bill");
    assert_eq!(f.key(esc()), FormAction::Cancel);
    assert!(!f.discarding);
}

#[test]
fn edited_back_card_is_clean() {
    let mut f = form("Pay water bill");
    type_str(&mut f, "x");
    f.key(code(KeyCode::Backspace));
    assert!(!f.is_dirty());
    assert_eq!(f.key(esc()), FormAction::Cancel);
}

#[test]
fn dirty_card_asks_before_discarding() {
    let mut f = form("Pay water bill");
    type_str(&mut f, "!");
    assert!(f.is_dirty());
    assert_eq!(f.key(esc()), FormAction::None);
    assert!(f.discarding);
    assert_eq!(f.key(key('y')), FormAction::Cancel);
}

#[test]
fn keep_editing_keeps_fields() {
    let mut f = form("Pay water bill");
    type_str(&mut f, "!");
    for answer in [key('n'), esc()] {
        assert_eq!(f.key(esc()), FormAction::None);
        assert!(f.discarding);
        assert_eq!(f.key(answer), FormAction::None);
        assert!(!f.discarding);
        assert!(f.title.ends_with('!'), "{}", f.title);
        assert_eq!(f.focus, Field::Title);
    }
}

#[test]
fn discard_question_ignores_other_keys_and_paste() {
    let mut f = form("Pay water bill");
    type_str(&mut f, "!");
    f.key(esc());
    let title = f.title.clone();
    assert_eq!(f.key(key('z')), FormAction::None);
    assert_eq!(f.key(ctrl('s')), FormAction::None);
    f.paste("abc");
    assert!(f.discarding);
    assert_eq!(f.title, title);
}

#[test]
fn picked_list_makes_card_dirty() {
    let mut f = form("Pay water bill");
    f.set_list("other".into());
    assert!(f.is_dirty());
}

#[test]
fn new_task_card_dirty_while_titled() {
    let target = || NewTarget {
        collection: "personal".into(),
        parent: None,

        due_today: false,
    };
    assert!(EditForm::new_task(target(), "Socks".into(), NY).is_dirty());
    assert!(!EditForm::new_task(target(), String::new(), NY).is_dirty());
}

#[test]
fn untitled_new_task_card_with_fields_is_dirty() {
    let target = NewTarget {
        collection: "personal".into(),
        parent: None,

        due_today: true,
    };
    let mut f = EditForm::new_task(target, String::new(), NY);
    assert!(!f.is_dirty(), "defaults such as Due today are not changes");
    f.set_notes("x".into());
    assert!(f.is_dirty());
    assert_eq!(f.key(esc()), FormAction::None);
    assert!(f.discarding);
}

#[test]
fn discard_answer_accepts_shift_but_not_alt() {
    let mut f = form("Pay water bill");
    type_str(&mut f, "!");
    f.key(esc());
    let alt = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT);
    let shift = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT);
    assert_eq!(f.key(alt('y')), FormAction::None);
    assert!(f.discarding, "Alt-y is not an answer");
    assert_eq!(f.key(shift('N')), FormAction::None);
    assert!(!f.discarding, "Shift-N keeps editing");
    f.key(esc());
    assert_eq!(f.key(shift('Y')), FormAction::Cancel);
}

/// A task from the alerts round (`fixtures/set-alert/phone-encodings`).
fn alert_task(_state: &str, uid: &str) -> Task {
    let alarm = if uid == A1 {
        "BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER;RELATED=END:-PT15M\r\nEND:VALARM\r\n"
    } else {
        ""
    };
    let text = format!(
        "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:{uid}\r\nSUMMARY:Synthetic\r\nDUE:20261121T090000\r\n{alarm}END:VTODO\r\nEND:VCALENDAR\r\n"
    );
    let cal = twydo_core::ical::parse(text.as_bytes()).unwrap();
    twydo_core::model::tasks_from_calendar(&cal, "list1", std::path::Path::new("list1/task.ics"))
        .pop()
        .unwrap()
}
const A1: &str = "ae49d9b7655647d5aa1788c1bff3ac8f";
const A2: &str = "981428f9f4604164ad5acffd30bf54d5";

fn type_into(f: &mut EditForm, s: &str) {
    for c in s.chars() {
        f.key(key(c));
    }
}

fn clear(f: &mut EditForm) {
    for _ in 0..20 {
        f.key(code(KeyCode::Backspace));
    }
}

fn alert(n: u32) -> Change {
    Change::Alert(twydo_core::model::AlertOffset::new(n))
}

#[test]
fn unchanged_alert_writes_nothing() {
    let f = EditForm::open(&alert_task("phone-a-batch1", A1), false, NY);
    assert_eq!(f.alert, "15m");
    assert!(f.fields().contains(&Field::Alert));
    assert_eq!(changes(&f), Ok(vec![]));
    assert!(!f.is_dirty());
    // The same offset typed differently is no change either.
    let mut f = f;
    f.focus = Field::Alert;
    clear(&mut f);
    type_into(&mut f, "15min before");
    assert_eq!(changes(&f), Ok(vec![]));
}

#[test]
fn alert_field_sets_and_clears() {
    let mut f = EditForm::open(&alert_task("phone-a-batch2", A2), false, NY);
    assert_eq!(f.alert, "");
    f.focus = Field::Alert;
    type_into(&mut f, "4h");
    assert_eq!(changes(&f), Ok(vec![alert(240)]));
    assert!(f.is_dirty());
    let mut f = EditForm::open(&alert_task("phone-a-batch1", A1), false, NY);
    f.focus = Field::Alert;
    clear(&mut f);
    type_into(&mut f, "none");
    assert_eq!(changes(&f), Ok(vec![Change::Alert(None)]));
    clear(&mut f);
    assert_eq!(changes(&f), Ok(vec![Change::Alert(None)]));
    type_into(&mut f, "15x");
    assert!(changes(&f).unwrap_err().starts_with("alert: "));
}

#[test]
fn alert_follows_a_due_change_in_one_save() {
    let mut f = EditForm::open(&alert_task("phone-a-batch2", A2), false, NY);
    f.focus = Field::Due;
    clear(&mut f);
    type_into(&mut f, "2026-11-21 9am");
    f.focus = Field::Alert;
    type_into(&mut f, "1d");
    let c = changes(&f).unwrap();
    assert!(
        matches!(c.as_slice(), [Change::Due(Some(_)), Change::Alert(Some(_))]),
        "{c:?}"
    );
}

#[test]
fn alert_visible_on_existing_subtasks_and_hidden_on_new_tasks() {
    assert!(form("Passport").fields().contains(&Field::Alert));
    let f = EditForm::new_task(
        NewTarget {
            collection: "list1".into(),
            parent: None,
            due_today: false,
        },
        "x".into(),
        NY,
    );
    assert!(!f.fields().contains(&Field::Alert));
}

#[test]
fn unsupported_alert_is_read_only() {
    let mut t = alert_task("phone-a-batch1", A1);
    t.custom_alert = twydo_core::model::CustomAlert::Unsupported;
    let mut f = EditForm::open(&t, false, NY);
    f.focus = Field::Alert;
    type_into(&mut f, "4h");
    assert_eq!(f.alert, "");
    assert_eq!(
        f.error.as_deref(),
        Some("this task has alerts Twydo can't edit")
    );
    assert_eq!(changes(&f), Ok(vec![]));
}

/// `?` opens the help on a read-only Alert without touching it: typing is still refused and
/// the read-only preview stays.
#[test]
fn unsupported_alert_shows_help_and_stays_read_only() {
    let mut t = alert_task("phone-a-batch1", A1);
    t.custom_alert = twydo_core::model::CustomAlert::Unsupported;
    let mut f = EditForm::open(&t, false, NY);
    f.set_focus(Field::Alert);
    f.key(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE));
    assert!(f.help && f.shown_help().is_some());
    assert_eq!((f.alert.as_str(), f.error.as_deref()), ("", None));
    assert!(!f.is_dirty());
    f.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    type_into(&mut f, "4h");
    assert_eq!(f.alert, "");
    assert_eq!(
        f.error.as_deref(),
        Some("this task has alerts Twydo can't edit")
    );
    assert_eq!(changes(&f), Ok(vec![]));
    let preview = f.preview(Field::Alert, today(), &WD).unwrap();
    assert!(preview.contains("can't edit"), "{preview}");
}

#[test]
fn alert_preview() {
    let mut f = EditForm::open(&alert_task("phone-a-batch1", A1), false, NY);
    assert_eq!(
        f.preview(Field::Alert, today(), &WD).as_deref(),
        Some("→ 15 min before due")
    );
    f.focus = Field::Alert;
    clear(&mut f);
    assert_eq!(
        f.preview(Field::Alert, today(), &WD).as_deref(),
        Some("→ none (removes the alert)")
    );
    let mut f = EditForm::open(&alert_task("phone-a-batch2", A2), false, NY);
    f.focus = Field::Alert;
    assert_eq!(
        f.preview(Field::Alert, today(), &WD).as_deref(),
        Some(twydo_core::alertinput::EXAMPLES)
    );
}

/// Review finding 2: 2Do's automatic alert shows as `at due` and `none` removes it.
#[test]
fn automatic_alert_shows_as_at_due_and_can_be_removed() {
    let mut t = alert_task("phone-a-batch1", A1);
    t.custom_alert = twydo_core::model::CustomAlert::AtDue;
    let mut f = EditForm::open(&t, false, NY);
    assert_eq!(f.alert, "at due");
    assert_eq!(changes(&f), Ok(vec![]));
    assert_eq!(
        f.preview(Field::Alert, today(), &WD).as_deref(),
        Some("→ at the due time")
    );
    f.focus = Field::Alert;
    clear(&mut f);
    type_into(&mut f, "due");
    assert_eq!(changes(&f), Ok(vec![]), "the same alert typed differently");
    clear(&mut f);
    assert_eq!(changes(&f), Ok(vec![Change::Alert(None)]));
    type_into(&mut f, "15 min");
    assert_eq!(changes(&f), Ok(vec![alert(15)]));
    // `at due` can't add the automatic alert to a task without one.
    let mut f = EditForm::open(&alert_task("phone-a-batch2", A2), false, NY);
    f.focus = Field::Alert;
    type_into(&mut f, "at due");
    assert!(changes(&f).unwrap_err().contains("comes with a due time"));
}

/// The card after a refused save on a task that changed meanwhile: the saved version with
/// the typing on top (issue #110).
#[test]
fn rebase_keeps_the_typing_over_the_saved_version() {
    let t = task("Pay water bill");
    let mut f = EditForm::open(&t, item_of(&t), NY);
    focus(&mut f, Field::Start);
    f.key(ctrl('u'));
    type_str(&mut f, "3d");
    let mut saved = t.clone();
    saved.summary = "Renamed elsewhere".into();
    let (r, rebased) = f.rebase(EditForm::open(&saved, item_of(&t), NY));
    assert_eq!(r.title, "Renamed elsewhere");
    assert_eq!(r.start, "3d");
    assert_eq!(rebased, Rebased::default());
    assert!(r.is_dirty(), "Esc must still ask");
    // Only the typed field is written.
    let ch = changes(&r).unwrap();
    assert_eq!(ch.len(), 1, "{ch:?}");
    assert!(matches!(ch[0], Change::Start(_)), "{ch:?}");
}

#[test]
fn rebase_names_a_typed_field_the_saved_version_changed_too() {
    let t = task("Pay water bill");
    let mut f = EditForm::open(&t, item_of(&t), NY);
    f.key(ctrl('u'));
    type_str(&mut f, "Mine");
    let mut saved = t.clone();
    saved.summary = "Theirs".into();
    let (r, rebased) = f.rebase(EditForm::open(&saved, item_of(&t), NY));
    assert_eq!(r.title, "Mine");
    assert_eq!(rebased.overlap, vec![Field::Title]);
    // Typed the same as the saved value: nothing to warn about, nothing left to save.
    let mut same = t.clone();
    same.summary = "Mine".into();
    let (r, rebased) = f.rebase(EditForm::open(&same, item_of(&t), NY));
    assert_eq!(rebased, Rebased::default());
    assert!(!r.is_dirty());
}

#[test]
fn rebase_of_an_untouched_card_is_the_saved_version() {
    let t = task("Pay water bill");
    let f = EditForm::open(&t, item_of(&t), NY);
    let mut saved = t.clone();
    saved.summary = "Theirs".into();
    let onto = EditForm::open(&saved, item_of(&t), NY);
    let (r, rebased) = f.rebase(onto.clone());
    assert_eq!(r, onto);
    assert_eq!(rebased, Rebased::default());
}

/// The task became a checklist item meanwhile: its card has no Due, so the typed due is lost
/// and reported, and the card is clean.
#[test]
fn rebase_reports_typing_the_saved_card_has_no_field_for() {
    let t = task("Pay water bill");
    let mut f = EditForm::open(&t, false, NY);
    f.set_list("personal".into());
    let (r, rebased) = f.rebase(EditForm::open(&t, true, NY));
    assert_eq!(rebased.dropped, vec![Field::List]);
    assert!(!r.is_dirty());
}

#[test]
fn rebase_reports_a_typed_alert_the_saved_version_makes_read_only() {
    use twydo_core::model::CustomAlert;
    let mut t = task("Pay water bill");
    t.custom_alert = CustomAlert::None;
    let mut f = EditForm::open(&t, item_of(&t), NY);
    focus(&mut f, Field::Alert);
    type_str(&mut f, "1h");
    assert_eq!(f.alert, "1h");
    let mut saved = t.clone();
    saved.custom_alert = CustomAlert::Unsupported;
    let (r, rebased) = f.rebase(EditForm::open(&saved, item_of(&t), NY));
    assert_eq!(rebased.dropped, vec![Field::Alert]);
    assert!(!r.is_dirty());
}

// ---- The cursor in text fields (#203) ----

fn alt(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT)
}

#[test]
fn fixes_a_typo_mid_title() {
    let mut f = form("Buy stamps");
    f.key(ctrl('u'));
    type_str(&mut f, "fix teh typo");
    for _ in 0..5 {
        f.key(code(KeyCode::Left));
    }
    f.key(code(KeyCode::Backspace));
    f.key(code(KeyCode::Backspace));
    type_str(&mut f, "he");
    assert_eq!(f.title, "fix the typo");
}

#[test]
fn edits_mid_text_in_every_text_field() {
    for field in [Field::Due, Field::Start, Field::Repeat, Field::Alert] {
        let mut f = form("Buy stamps");
        focus(&mut f, field);
        f.key(ctrl('u'));
        type_str(&mut f, "ac");
        f.key(code(KeyCode::Left));
        type_str(&mut f, "b");
        let text = match field {
            Field::Due => &f.due,
            Field::Start => &f.start,
            Field::Repeat => &f.repeat,
            _ => &f.alert,
        };
        assert_eq!(text, "abc", "{field:?}");
    }
}

#[test]
fn caret_resets_on_round_trip() {
    let mut f = form("Buy stamps");
    f.key(ctrl('u'));
    type_str(&mut f, "abc");
    f.key(code(KeyCode::Home));
    f.key(code(KeyCode::Tab));
    f.key(code(KeyCode::BackTab));
    type_str(&mut f, "z");
    assert_eq!(f.title, "abcz");
}

#[test]
fn caret_resets_when_focus_is_set_directly() {
    let mut f = form("Buy stamps");
    f.key(ctrl('u'));
    type_str(&mut f, "abc");
    f.key(code(KeyCode::Home));
    f.focus = Field::Due;
    type_str(&mut f, "x");
    assert!(f.due.ends_with('x'), "{}", f.due);
    f.focus = Field::Title;
    type_str(&mut f, "z");
    assert_eq!(f.title, "abcz");
}

#[test]
fn paste_goes_in_at_caret() {
    let mut f = form("Buy stamps");
    f.key(ctrl('u'));
    type_str(&mut f, "ab");
    f.key(code(KeyCode::Left));
    f.paste("X\n");
    assert_eq!(f.title, "aXb");
}

#[test]
fn motion_keeps_card_clean() {
    let mut f = form("Buy stamps");
    for k in [
        code(KeyCode::Left),
        code(KeyCode::Home),
        alt('f'),
        code(KeyCode::End),
    ] {
        f.key(k);
    }
    assert!(!f.is_dirty());
    assert_eq!(f.key(code(KeyCode::Esc)), FormAction::Cancel);
}

#[test]
fn rebase_puts_caret_at_end() {
    let t = task("Buy stamps");
    let mut f = form("Buy stamps");
    f.key(code(KeyCode::Home));
    let (mut r, _) = f.rebase(EditForm::open(&t, item_of(&t), NY));
    r.key(key('z'));
    assert!(r.title.ends_with('z'), "{}", r.title);
}

#[test]
fn set_focus_resets_the_caret_on_a_round_trip() {
    let mut f = form("Buy stamps");
    f.key(ctrl('u'));
    type_str(&mut f, "abc");
    f.key(code(KeyCode::Home));
    f.set_focus(Field::Due);
    f.set_focus(Field::Title);
    type_str(&mut f, "z");
    assert_eq!(f.title, "abcz");
    // Setting the field that already has focus keeps the cursor.
    f.key(code(KeyCode::Home));
    f.set_focus(Field::Title);
    type_str(&mut f, "y");
    assert_eq!(f.title, "yabcz");
}

fn asking() -> EditForm {
    let mut f = form("Pay water bill");
    focus(&mut f, Field::Due);
    let complete = Op::Complete { uid: "once".into() };
    let delete = Op::Delete {
        uid: "series".into(),
    };
    f.due_question = Some((complete, delete));
    f
}

#[test]
fn the_due_question_is_answered_by_enter_or_f() {
    assert_eq!(asking().key(code(KeyCode::Enter)), FormAction::OnlyThisOne);
    assert_eq!(asking().key(key('f')), FormAction::AndFuture);
}

#[test]
fn esc_leaves_the_due_question_with_text_and_focus() {
    let mut f = asking();
    let due = f.due.clone();
    assert_eq!(f.key(esc()), FormAction::None);
    assert!(f.due_question.is_none() && !f.discarding);
    assert_eq!((f.due.clone(), f.focus), (due, Field::Due));
}

#[test]
fn the_due_question_owns_keys_and_paste() {
    let mut f = asking();
    let before = f.clone();
    let alt_f = KeyEvent::new(KeyCode::Char('f'), KeyModifiers::ALT);
    for k in [key('x'), key('?'), code(KeyCode::Tab), ctrl('s'), ctrl('f')] {
        assert_eq!(f.key(k), FormAction::None, "{k:?}");
    }
    assert_eq!(f.key(alt_f), FormAction::None);
    f.paste("pasted");
    assert_eq!(f, before);
}

#[test]
fn a_rebased_card_drops_the_due_question() {
    let f = asking();
    let (rebased, _) = f.rebase(form("Pay water bill"));
    assert!(rebased.due_question.is_none());
}
