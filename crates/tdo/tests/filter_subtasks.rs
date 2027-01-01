//! The `/` filter over tasks looks inside collapsed parents: what it shows, that it leaves the
//! expansion alone, and which task the keys then act on. Synthetic names; Monday 2026-11-02
//! 10:00 in Warsaw.

mod common;

use std::fs;

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use common::WriteDaemon;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Drawn, Outcome, Pane};
use tdo::ui::draw;
use tdo::write::Request;
use twydo_core::config::{Config, StorageFormat};
use twydo_core::edit::{Op, Placement};
use twydo_core::filters::Filter;
use twydo_core::store::queue;
use twydo_core::views::{Expansion, NEXT_7_DAYS, Snapshot, View};

const WARSAW: Tz = chrono_tz::Europe::Warsaw;
const TODAY: &str = "DUE;VALUE=DATE:20261102\r\n";
const TOMORROW: &str = "DUE;VALUE=DATE:20261103\r\n";
const DONE: &str = "STATUS:COMPLETED\r\nCOMPLETED:20261101T080000Z\r\n";
const EXPLAINED: &str = "the / filter shows matching subtasks; Esc clears it";
const CHANGED: &str = "the view changed; check the selection and try again";

fn now() -> DateTime<Tz> {
    WARSAW.with_ymd_and_hms(2026, 11, 2, 10, 0, 0).unwrap()
}

/// `(uid, title, parent or "", other lines)`; siblings keep the order they are given in.
type Item<'a> = (&'a str, &'a str, &'a str, &'a str);

struct Env {
    _tmp: tempfile::TempDir,
    cfg: Config,
}

impl Env {
    /// The list `home` with `tasks`.
    fn new(tasks: &[Item]) -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config::with_vdir(tmp.path().join("vdir"));
        cfg.timezone = Some("Europe/Warsaw".into());
        cfg.state_dir = Some(tmp.path().join("state"));
        cfg.storage.format = StorageFormat::New;
        cfg.default_list = Some("home".into());
        fs::create_dir_all(cfg.vdir.join("home")).unwrap();
        let env = Env { _tmp: tmp, cfg };
        for (n, task) in tasks.iter().enumerate() {
            env.write(n, task);
        }
        env
    }

    fn write(&self, order: usize, (uid, title, parent, extra): &Item) {
        let parent = match *parent {
            "" => String::new(),
            p => format!("RELATED-TO:{p}\r\nX-TWYDO-ORDER:{order}\r\n"),
        };
        let body = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//twydo test//EN\r\nBEGIN:VTODO\r\n\
             UID:{uid}\r\nSUMMARY:{title}\r\n{parent}{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
        );
        fs::write(self.cfg.vdir.join(format!("home/{uid}.ics")), body).unwrap();
    }

    fn snapshot(&self) -> Snapshot {
        let vdir = &self.cfg.vdir;
        let report = twydo_core::vdir::load_as(vdir, StorageFormat::New, WARSAW).unwrap();
        queue::view(report, self.cfg.clone())
    }

    fn app(&self, view: View) -> App {
        let mut a = App::new(self.snapshot(), now());
        a.view = view;
        a.focus = Pane::Tasks;
        a
    }

    /// Write what the key asked for and reload, as the loop does.
    fn save(&self, a: &mut App, outcome: Outcome) {
        let Outcome::Write(request) = outcome else {
            panic!("nothing written: {outcome:?} {:?}", a.message)
        };
        let daemon = WriteDaemon::start(self.cfg.clone());
        let result = daemon.run(&request);
        assert!(result.is_ok(), "{result:?}");
        common::answer_with(a, daemon.snapshot(), result);
    }
}

fn home() -> View {
    View::List("home".into())
}

/// Two families with a subtask of one title, one subtask that matches by its notes, and a task
/// without a family.
fn trips() -> Env {
    Env::new(&[
        ("pack", "Packing list", "", ""),
        ("pack-pass", "Passport", "pack", ""),
        (
            "pack-tick",
            "Tickets",
            "pack",
            "DESCRIPTION:Show the passport too\r\n",
        ),
        ("pack-sock", "Socks", "pack", ""),
        ("work", "Work trip", "", ""),
        ("work-pass", "Passport", "work", ""),
        ("work-badge", "Badge", "work", ""),
        ("cover", "Renew passport cover", "", ""),
    ])
}

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn code(a: &mut App, c: KeyCode) -> Outcome {
    a.handle_key(KeyEvent::new(c, KeyModifiers::NONE))
}

fn press(a: &mut App, keys: &str) -> Outcome {
    let mut last = Outcome::Continue;
    for c in keys.chars() {
        last = a.handle_key(key(c));
    }
    last
}

/// `/text` and `Enter`.
fn filter(a: &mut App, text: &str) {
    press(a, "/");
    press(a, text);
    code(a, KeyCode::Enter);
}

fn uids(a: &App) -> Vec<String> {
    let rows = a.visible_rows();
    rows.iter()
        .map(|r| a.snapshot.tasks[r.task].uid.clone())
        .collect()
}

fn selected(a: &App) -> String {
    let i = a.selected().expect("a selected task");
    a.snapshot.tasks[i].uid.clone()
}

fn select(a: &mut App, uid: &str) {
    let at = uids(a).iter().position(|u| u == uid);
    a.cursor = at.unwrap_or_else(|| panic!("no row {uid}: {:?}", uids(a)));
}

/// The op a key wrote.
fn op(o: Outcome) -> Op {
    match o {
        Outcome::Write(Request::Apply(op)) => op,
        o => panic!("not a write: {o:?}"),
    }
}

fn screen(a: &mut App, w: u16, h: u16) -> Vec<String> {
    a.resize(w, h);
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| draw(f, a)).unwrap();
    let buf = term.backend().buffer();
    (0..h)
        .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect())
        .collect()
}

/// The lines inside the Tasks pane at 100 columns, where there is no Details pane.
fn pane(a: &mut App) -> Vec<String> {
    let lines = screen(a, 100, 24);
    let inside = |l: &String| {
        let parts: Vec<&str> = l.split('│').collect();
        let last = parts.len().checked_sub(2)?;
        Some(parts[last].trim_end().to_string())
    };
    let lines: Vec<String> = lines[1..22].iter().filter_map(inside).collect();
    lines.into_iter().filter(|l| !l.trim().is_empty()).collect()
}

/// The pane's line with `text`, and the column its text starts in.
fn line(a: &mut App, text: &str) -> (String, usize) {
    let lines = pane(a);
    let found = lines.iter().find(|l| l.contains(text));
    let line = found.unwrap_or_else(|| panic!("no {text:?} in {lines:#?}"));
    let at = line[..line.find(text).unwrap()].chars().count();
    (line.clone(), at)
}

fn status(a: &mut App, w: u16) -> String {
    screen(a, w, 24)[23].clone()
}

// ---------- what is shown ----------

#[test]
fn subtasks_match_whether_their_parent_is_open_or_not() {
    let env = trips();
    let expected = ["cover", "pack-pass", "pack-tick", "work-pass"];
    for open in [vec![], vec!["pack"], vec!["pack", "work"]] {
        let mut a = env.app(home());
        for uid in &open {
            a.expansion.open(uid);
        }
        press(&mut a, "/passport");
        let typed = uids(&a);
        code(&mut a, KeyCode::Enter);
        assert_eq!(uids(&a), typed, "Enter keeps the rows, open: {open:?}");
        let mut sorted = typed;
        sorted.sort();
        assert_eq!(sorted, expected, "open: {open:?}");
    }
}

#[test]
fn a_match_names_the_parent_that_the_filter_hides() {
    let env = trips();
    for open in [false, true] {
        let mut a = env.app(home());
        if open {
            a.expansion.open("pack");
        }
        filter(&mut a, "passport");
        let lines = pane(&mut a);
        for l in ["Passport  ↳ Packing list", "Tickets  ↳ Packing list"] {
            assert!(lines.iter().any(|x| x.ends_with(l)), "{l}: {lines:#?}");
        }
        assert!(lines.iter().any(|x| x.ends_with("Passport  ↳ Work trip")));
        let top = line(&mut a, "Renew passport").1;
        assert_eq!(line(&mut a, "Tickets").1, top, "no indent");
        assert!(
            lines[0].ends_with(" 4"),
            "the group counts them: {lines:#?}"
        );
        assert!(status(&mut a, 160).trim_end().ends_with("·1/4"));
    }
}

#[test]
fn a_match_stays_beneath_a_parent_that_matches_too() {
    let env = Env::new(&[
        ("pack", "Pack", "", ""),
        ("bag", "Pack the bag", "pack", ""),
        ("sock", "Socks", "pack", ""),
        ("other", "Packets", "", ""),
        ("other-sub", "Stamps", "other", ""),
    ]);
    let mut a = env.app(home());
    filter(&mut a, "pack");
    assert_eq!(uids(&a), ["pack", "bag", "other"]);
    let (l, at) = line(&mut a, "Pack the bag");
    assert!(!l.contains('↳'), "{l}");
    assert_eq!(at, line(&mut a, "Packets").1 + 2);
}

#[test]
fn an_empty_prompt_shows_the_view_as_it_was() {
    let mut a = trips().app(home());
    let before = uids(&a);
    press(&mut a, "/");
    assert_eq!(uids(&a), before);
    press(&mut a, "p");
    assert_ne!(uids(&a), before);
    code(&mut a, KeyCode::Backspace);
    assert_eq!(uids(&a), before);
}

#[test]
fn today_finds_what_expanding_would_show_and_nothing_twice() {
    let env = Env::new(&[
        ("trip", "Trip", "", TODAY),
        ("plain", "Pack plain", "trip", ""),
        ("dated", "Pack dated", "trip", TODAY),
        (
            "later",
            "Pack later",
            "trip",
            "DTSTART:20261102T140000Z\r\nDUE:20261102T170000Z\r\n",
        ),
        (
            "not-yet",
            "Pack not yet",
            "trip",
            "DTSTART;VALUE=DATE:20261103\r\n",
        ),
        ("ticked", "Pack ticked", "trip", DONE),
        (
            "history",
            "Pack history",
            "trip",
            "STATUS:COMPLETED\r\nCOMPLETED:20260901T080000Z\r\n",
        ),
    ]);
    let mut a = env.app(View::Today);
    let closed = uids(&a);
    assert!(!closed.contains(&"plain".to_string()), "{closed:?}");
    filter(&mut a, "pack");
    let mut found = uids(&a);
    found.sort();
    assert_eq!(found, ["dated", "later", "not-yet", "plain", "ticked"]);
    code(&mut a, KeyCode::Esc);
    assert_eq!(uids(&a), closed);
}

#[test]
fn a_search_and_a_saved_filter_are_searched_with_their_own_families() {
    let mut env = trips();
    env.cfg.filters.list = vec![Filter {
        name: "Packing".into(),
        query: "packing".into(),
    }];
    for view in [View::Search, View::Filter("Packing".into())] {
        let mut a = env.app(View::Today);
        if view == View::Search {
            press(&mut a, "fpacking");
            code(&mut a, KeyCode::Enter);
        } else {
            a.view = view.clone();
        }
        assert_eq!(uids(&a), ["pack"], "{view:?}");
        filter(&mut a, "socks");
        assert_eq!(uids(&a), ["pack-sock"], "{view:?}");
        assert!(line(&mut a, "Socks").0.contains("↳ Packing list"));
        code(&mut a, KeyCode::Esc);
        assert_eq!(uids(&a), ["pack"], "{view:?}");
        assert_eq!(selected(&a), "pack");
    }
}

#[test]
fn no_match_counts_the_rows_that_esc_brings_back() {
    let mut a = trips().app(home());
    filter(&mut a, "zzz");
    let lines = pane(&mut a).join("\n");
    assert!(lines.contains("3 tasks hidden · Esc show all"), "{lines}");
    code(&mut a, KeyCode::Esc);
    assert_eq!(uids(&a).len(), 3);
}

// ---------- the expansion ----------

#[test]
fn clearing_and_cancelling_leave_families_as_they_were() {
    let env = trips();
    for keys in ["/passport", "/passport\n"] {
        let mut a = env.app(home());
        a.expansion.open("work");
        let (before, rows) = (a.expansion.clone(), uids(&a));
        for c in keys.chars() {
            match c {
                '\n' => code(&mut a, KeyCode::Enter),
                c => press(&mut a, &c.to_string()),
            };
        }
        assert_ne!(uids(&a), rows);
        code(&mut a, KeyCode::Esc);
        assert_eq!(a.expansion, before);
        assert_eq!(uids(&a), rows);
    }
}

#[test]
fn enter_on_a_parent_under_a_filter_explains_and_changes_nothing() {
    let mut a = trips().app(home());
    select(&mut a, "pack");
    assert!(status(&mut a, 160).contains("Enter expand"));
    assert!(screen(&mut a, 160, 24).join("\n").contains("Enter: expand"));
    filter(&mut a, "packing");
    let before = a.expansion.clone();
    assert_eq!(selected(&a), "pack");
    let s = screen(&mut a, 160, 24).join("\n");
    assert!(
        !s.contains("Enter expand") && !s.contains("Enter: expand"),
        "{s}"
    );
    assert_eq!(code(&mut a, KeyCode::Enter), Outcome::Continue);
    assert_eq!(a.message.as_deref(), Some(EXPLAINED));
    assert_eq!(a.expansion, before);
    code(&mut a, KeyCode::Esc);
    code(&mut a, KeyCode::Enter);
    assert!(uids(&a).contains(&"pack-sock".to_string()));
}

#[test]
fn enter_on_a_parent_whose_subtasks_stand_alone_says_so_as_before() {
    let env = Env::new(&[
        ("trip", "Trip", "", TODAY),
        ("hotel", "Hotel", "trip", TODAY),
    ]);
    let mut a = env.app(View::Today);
    filter(&mut a, "trip");
    code(&mut a, KeyCode::Enter);
    let said = a.message.clone().unwrap();
    assert!(said.contains("shown on their own rows"), "{said}");
}

#[test]
fn reopening_a_match_leaves_its_parent_closed() {
    let env = Env::new(&[("trip", "Trip", "", ""), ("bag", "Pack bag", "trip", DONE)]);
    let mut a = env.app(View::All);
    filter(&mut a, "pack");
    let write = press(&mut a, "x");
    env.save(&mut a, write);
    assert_eq!(uids(&a), ["bag"]);
    assert_eq!(a.expansion, Expansion::default());
    code(&mut a, KeyCode::Esc);
    assert_eq!(uids(&a), ["trip"]);
    assert_eq!(selected(&a), "trip");
}

#[test]
fn a_reopened_match_stays_in_a_search_for_done_only_with_its_parent() {
    for parent_done in [true, false] {
        let trip = if parent_done { DONE } else { "" };
        let env = Env::new(&[
            ("trip", "Trip", "", trip),
            ("bag", "Pack bag", "trip", DONE),
        ]);
        let mut a = env.app(View::Today);
        press(&mut a, "fis:done");
        code(&mut a, KeyCode::Enter);
        filter(&mut a, "pack");
        assert_eq!(uids(&a), ["bag"]);
        let write = press(&mut a, "x");
        env.save(&mut a, write);
        assert_eq!(uids(&a).len(), usize::from(parent_done));
        assert_eq!(a.query.expansion, Expansion::default());
    }
}

#[test]
fn cloning_a_match_leaves_its_parent_closed() {
    let env = trips();
    let mut a = env.app(home());
    filter(&mut a, "socks");
    let write = press(&mut a, "c");
    env.save(&mut a, write);
    let new = uids(&a).into_iter().find(|u| u != "pack-sock").unwrap();
    a.follow_clone(new.clone());
    assert_eq!(selected(&a), new);
    assert_eq!(a.expansion, Expansion::default());
}

#[test]
fn a_clone_the_filtered_view_lacks_is_shown_open_in_its_list() {
    let env = Env::new(&[("trip", "Trip", "", ""), ("bag", "Pack bag", "trip", DONE)]);
    let mut a = env.app(View::Done);
    filter(&mut a, "pack");
    let write = press(&mut a, "c");
    env.save(&mut a, write);
    let known = ["trip", "bag"];
    let new = a.snapshot.tasks.iter().map(|t| t.uid.clone());
    let new = new.into_iter().find(|u| !known.contains(&u.as_str()));
    a.follow_clone(new.clone().unwrap());
    assert_eq!((a.view.clone(), a.search.clone()), (home(), None));
    assert_eq!(Some(selected(&a)), new);
}

// ---------- the selection ----------

#[test]
fn clearing_on_a_match_hidden_again_selects_its_parent() {
    let mut a = trips().app(home());
    filter(&mut a, "passport");
    select(&mut a, "work-pass");
    code(&mut a, KeyCode::Esc);
    assert_eq!(selected(&a), "work");
}

#[test]
fn clearing_on_a_match_of_an_open_family_keeps_it() {
    let mut a = trips().app(home());
    a.expansion.open("work");
    filter(&mut a, "passport");
    select(&mut a, "work-pass");
    code(&mut a, KeyCode::Esc);
    assert_eq!(selected(&a), "work-pass");
}

#[test]
fn a_new_prompt_over_a_hidden_match_starts_from_its_parent() {
    let mut a = trips().app(home());
    filter(&mut a, "passport");
    select(&mut a, "work-pass");
    press(&mut a, "/");
    assert_eq!(selected(&a), "work");
    press(&mut a, "sock");
    assert_eq!(selected(&a), "pack-sock");
    code(&mut a, KeyCode::Esc);
    assert_eq!(selected(&a), "work");
}

#[test]
fn a_reload_keeps_the_match_under_its_closed_parent() {
    let env = trips();
    let mut a = env.app(home());
    filter(&mut a, "passport");
    select(&mut a, "work-pass");
    env.write(0, &("new", "A passport photo", "", ""));
    a.reload(env.snapshot());
    assert_eq!(uids(&a).len(), 5);
    assert_eq!(selected(&a), "work-pass");
    a.tick(now());
    assert_eq!(selected(&a), "work-pass");
}

// ---------- the keys ----------

#[test]
fn keys_act_on_the_match_under_the_cursor() {
    let env = trips();
    let mut a = env.app(home());
    filter(&mut a, "passport");
    for uid in ["pack-pass", "work-pass"] {
        select(&mut a, uid);
        let parent = if uid == "work-pass" {
            "Work trip"
        } else {
            "Packing list"
        };
        let lines = pane(&mut a);
        let marked = lines.iter().find(|l| l.contains('›')).unwrap();
        assert!(marked.contains(parent), "{marked}");
        let done = Op::Complete { uid: uid.into() };
        assert_eq!(op(press(&mut a, "x")), done);
        assert_eq!(op(press(&mut a, "dd")), Op::Delete { uid: uid.into() });
        code(&mut a, KeyCode::Enter);
        assert_eq!(a.form.as_ref().unwrap().uid.as_deref(), Some(uid));
        code(&mut a, KeyCode::Esc);
    }
    let out = Op::Reparent {
        uid: "work-pass".into(),
        collection: "home".into(),
        parent: None,
    };
    assert_eq!(op(press(&mut a, "<<")), out);
}

#[test]
fn completing_a_match_keeps_the_cursor_on_its_row() {
    let env = trips();
    let mut a = env.app(home());
    filter(&mut a, "passport");
    select(&mut a, "pack-pass");
    let write = press(&mut a, "x");
    env.save(&mut a, write);
    assert_eq!(selected(&a), "pack-tick");
}

#[test]
fn siblings_move_past_each_other_under_a_closed_parent() {
    let mut a = trips().app(home());
    filter(&mut a, "passport");
    select(&mut a, "pack-pass");
    let down = Op::Reorder {
        uid: "pack-pass".into(),
        anchor: "pack-tick".into(),
        placement: Placement::After,
    };
    assert_eq!(op(press(&mut a, "J")), down);
    select(&mut a, "pack-tick");
    // The next match belongs to another family.
    assert_eq!(press(&mut a, "J"), Outcome::Continue);
    assert_eq!(a.message.as_deref(), Some("already the last visible item"));
    let up = Op::Reorder {
        uid: "pack-tick".into(),
        anchor: "pack-pass".into(),
        placement: Placement::Before,
    };
    assert_eq!(op(press(&mut a, "K")), up);
}

#[test]
fn a_subtask_with_a_row_of_its_own_keeps_its_group_and_does_not_move() {
    let env = Env::new(&[
        ("trip", "Trip pack", "", ""),
        ("bag", "Pack bag", "trip", ""),
        ("old", "Pack old", "trip", DONE),
        ("home", "Pack up", "", DONE),
        ("left", "Pack left", "home", ""),
    ]);
    let mut a = env.app(View::All);
    filter(&mut a, "pack");
    // A closed subtask is beneath its open parent, an open one of a closed parent is not.
    assert_eq!(uids(&a), ["left", "trip", "bag", "old", "home"]);
    for nested in ["Pack bag", "Pack old"] {
        assert!(!line(&mut a, nested).0.contains('↳'));
    }
    let (l, at) = line(&mut a, "Pack left");
    assert!(l.contains("↳ Pack up"), "{l}");
    assert!(at < line(&mut a, "Pack up").1);
    select(&mut a, "left");
    assert_eq!(press(&mut a, "K"), Outcome::Continue);
    assert!(a.message.as_deref().unwrap().contains("reorder nested"));
}

// ---------- new subtasks ----------

#[test]
fn a_new_sibling_stands_where_it_is_saved() {
    for keys in ["o", "a"] {
        let env = trips();
        let mut a = env.app(home());
        filter(&mut a, "socks");
        press(&mut a, keys);
        press(&mut a, "Warm socks");
        let lines = pane(&mut a);
        let at = lines.iter().position(|l| l.contains("Warm socks")).unwrap();
        assert!(
            lines[at - 1].contains("Socks  ↳ Packing list"),
            "{lines:#?}"
        );
        let column = line(&mut a, "Warm socks").1;
        let write = code(&mut a, KeyCode::Enter);
        env.save(&mut a, write);
        assert_eq!(
            a.message.as_deref().map(|m| m.contains("Added")),
            Some(false)
        );
        assert_eq!(a.expansion, Expansion::default(), "{keys}");
        // The next row of the chain comes after the saved one.
        let lines = pane(&mut a);
        assert!(
            lines[at].contains("Warm socks  ↳ Packing list"),
            "{lines:#?}"
        );
        assert_eq!(line(&mut a, "Warm socks").1, column, "{keys}");
        assert!(lines[at + 1].trim_start().starts_with('›'), "{lines:#?}");
        code(&mut a, KeyCode::Esc);
        assert_eq!(selected(&a), uids(&a)[1]);
        code(&mut a, KeyCode::Esc);
        assert_eq!(selected(&a), "pack");
    }
}

#[test]
fn o_on_a_match_puts_the_sibling_right_below_it() {
    let env = trips();
    let mut a = env.app(home());
    filter(&mut a, "passport");
    select(&mut a, "pack-pass");
    press(&mut a, "oOld passport");
    let order = |a: &mut App| {
        let lines = pane(a);
        let at = |t: &str| lines.iter().position(|l| l.contains(t)).unwrap();
        (at("Old passport"), at("Passport  ↳ Packing"), at("Tickets"))
    };
    let (new, above, below) = order(&mut a);
    assert_eq!((new, below), (above + 1, above + 2));
    let write = code(&mut a, KeyCode::Enter);
    env.save(&mut a, write);
    code(&mut a, KeyCode::Esc);
    assert_eq!(order(&mut a), (new, above, below));
}

/// Today with a lone subtask of a family without a row, between two other tasks.
fn lone_match() -> (Env, App) {
    let env = Env::new(&[
        ("desk", "Pack desk", "", TODAY),
        ("trip", "Trip", "", ""),
        ("hotel", "Pack hotel", "trip", TODAY),
        ("tent", "Pack tent", "", TODAY),
    ]);
    let mut a = env.app(View::Today);
    filter(&mut a, "pack");
    select(&mut a, "hotel");
    (env, a)
}

#[test]
fn a_new_subtask_beside_a_lone_match_is_drawn_below_it() {
    let (env, mut a) = lone_match();
    press(&mut a, "aPack map");
    let lines = pane(&mut a);
    let at = |t: &str| lines.iter().position(|l| l.contains(t)).unwrap();
    assert_eq!(at("Pack map"), at("Pack hotel") + 1, "{lines:#?}");
    let write = code(&mut a, KeyCode::Enter);
    env.save(&mut a, write);
    let lines = pane(&mut a);
    let saved = lines.iter().filter(|l| l.contains("Pack map"));
    let saved: Vec<_> = saved.collect();
    assert_eq!(saved.len(), 1, "{lines:#?}");
    assert!(saved[0].contains("↳ Trip"), "{lines:#?}");
    let top = line(&mut a, "Pack hotel").1;
    assert_eq!(line(&mut a, "Pack map").1, top, "a row of its own");
    // The next row of the chain stands below the saved one.
    let at = lines.iter().position(|l| l.contains("Pack map")).unwrap();
    assert!(lines[at + 1].trim_start().starts_with('›'), "{lines:#?}");
}

#[test]
fn the_next_subtask_stays_beside_the_match_when_the_saved_one_is_hidden() {
    let (env, mut a) = lone_match();
    press(&mut a, "aSun hat");
    let write = code(&mut a, KeyCode::Enter);
    env.save(&mut a, write);
    assert_eq!(uids(&a), ["desk", "hotel", "tent"]);
    press(&mut a, "Rain hat");
    let lines = pane(&mut a);
    let at = |t: &str| lines.iter().position(|l| l.contains(t)).unwrap();
    assert_eq!(at("Rain hat"), at("Pack hotel") + 1, "{lines:#?}");
}

#[test]
fn a_new_subtask_never_moves_beside_another_family() {
    let (env, mut a) = lone_match();
    press(&mut a, "aSun hat");
    env.write(2, &("hotel", "Book hotel", "trip", TODAY));
    a.reload(env.snapshot());
    assert_eq!(uids(&a), ["desk", "tent"]);
    let lines = pane(&mut a);
    // Without its family in sight it stands at the top.
    assert!(lines[0].contains("Sun hat"), "{lines:#?}");

    // The same when the parent is gone and the match belongs to another one.
    let (env, mut a) = lone_match();
    press(&mut a, "aSun hat");
    fs::remove_file(env.cfg.vdir.join("home/trip.ics")).unwrap();
    env.write(2, &("hotel", "Pack hotel", "desk", TODAY));
    a.reload(env.snapshot());
    assert!(uids(&a).contains(&"hotel".to_string()));
    let lines = pane(&mut a);
    assert!(lines[0].contains("Sun hat"), "{lines:#?}");
}

#[test]
fn the_draft_says_what_the_reload_shows() {
    for (view, title, why) in [
        (home(), "Red socks", None),
        (home(), "Shoes", Some("does not match /socks")),
        // Beneath its parent it needs no due date.
        (NEXT_7_DAYS, "Red socks", None),
    ] {
        let env = Env::new(&[
            ("pack", "Pack socks", "", TOMORROW),
            ("sock", "Socks", "pack", TOMORROW),
        ]);
        let mut a = env.app(view);
        filter(&mut a, "socks");
        select(&mut a, "pack");
        press(&mut a, "a");
        press(&mut a, title);
        assert_eq!(a.draft().unwrap().hidden.as_deref(), why);
        let write = code(&mut a, KeyCode::Enter);
        env.save(&mut a, write);
        let shown = uids(&a).len() == 3;
        assert_eq!(shown, why.is_none(), "{title}");
    }
}

// ---------- keys that cross a reload ----------

/// The first key of `keys` pressed on `drawn`, the others on what is there then.
fn crossed(a: &mut App, drawn: &Drawn, keys: &str) -> Outcome {
    let mut chars = keys.chars();
    a.key_drawn(key(chars.next().unwrap()), now(), drawn);
    assert_eq!(a.message.as_deref(), Some(CHANGED));
    chars.fold(Outcome::Continue, |_, c| a.key_at(key(c), now()))
}

#[test]
fn an_indent_whose_parent_changed_unseen_is_dropped() {
    let tasks: [Item; 4] = [
        ("a", "A work", "", ""),
        ("b", "B", "", "DESCRIPTION:work\r\n"),
        ("c", "C work", "b", ""),
        ("d", "D work", "", ""),
    ];
    let env = Env::new(&tasks);
    let mut a = env.app(home());
    filter(&mut a, "work");
    assert_eq!(uids(&a), ["a", "b", "c", "d"]);
    select(&mut a, "d");
    let drawn = a.drawn();
    env.write(1, &("b", "B", "", ""));
    a.reload(env.snapshot());
    assert_eq!(uids(&a), ["a", "c", "d"]);
    // The first `>` does not wait, so the second one is only a first.
    assert_eq!(crossed(&mut a, &drawn, ">>"), Outcome::Continue);
    // Seen, it goes where it now aims.
    let Op::Reparent { parent, .. } = op(a.key_at(key('>'), now())) else {
        panic!("not a reparent")
    };
    assert_eq!(parent.as_deref(), Some("a"));
}

#[test]
fn a_move_whose_target_stayed_is_kept() {
    let env = Env::new(&[
        ("a", "A pack", "", ""),
        ("trip", "Trip", "", ""),
        ("one", "Pack one", "trip", ""),
        ("two", "Pack two", "trip", ""),
        ("three", "Pack three", "trip", ""),
    ]);
    for k in ['J', 'K', '<'] {
        let mut a = env.app(home());
        filter(&mut a, "pack");
        select(&mut a, "two");
        let drawn = a.drawn();
        // Only `>>` would have gone there.
        env.write(0, &("a", "A", "", ""));
        a.reload(env.snapshot());
        assert_eq!(selected(&a), "two");
        let mut out = a.key_drawn(key(k), now(), &drawn);
        if k == '<' {
            out = a.key_at(key(k), now());
        }
        op(out);
        env.write(0, &("a", "A pack", "", ""));
    }
}

#[test]
fn a_move_that_became_possible_unseen_is_dropped() {
    // The rows of two siblings nest once they lose their dates.
    let env = Env::new(&[
        ("trip", "Trip", "", TOMORROW),
        ("one", "Pack one", "trip", TOMORROW),
        ("two", "Pack two", "trip", TOMORROW),
    ]);
    let mut a = env.app(NEXT_7_DAYS);
    filter(&mut a, "pack");
    let drawn = a.drawn();
    env.write(1, &("one", "Pack one", "trip", ""));
    env.write(2, &("two", "Pack two", "trip", ""));
    a.reload(env.snapshot());
    assert_eq!(uids(&a), ["one", "two"]);
    assert_eq!(crossed(&mut a, &drawn, "J"), Outcome::Continue);
    op(a.key_at(key('J'), now()));

    // The next row becomes a sibling when it is completed like its parent.
    let env = Env::new(&[
        ("trip", "Trip", "", DONE),
        ("one", "Pack one", "trip", DONE),
        ("two", "Pack two", "trip", ""),
    ]);
    let mut a = env.app(View::All);
    filter(&mut a, "pack");
    assert_eq!(uids(&a), ["two", "one"]);
    select(&mut a, "one");
    let drawn = a.drawn();
    env.write(2, &("two", "Pack two", "trip", DONE));
    a.reload(env.snapshot());
    assert_eq!(uids(&a), ["one", "two"]);
    assert_eq!(crossed(&mut a, &drawn, "J"), Outcome::Continue);
    op(a.key_at(key('J'), now()));
}
