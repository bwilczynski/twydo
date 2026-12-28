//! Restoring tasks into another list: what is copied, what stays alone and what is refused.
mod common;

use std::fs;

use common::own::OwnEnv;
use common::restore::*;
use twydo_core::backup::copy::{copy_uid, rewrite};
use twydo_core::backup::restore::{Item, Now, Plan, Selection, Source, State, plan};
use twydo_core::backup::store::Affected;
use twydo_core::store::journal::Journal;

const TO: &str = "recovered";

/// The shared tasks and an empty list to restore to.
fn with_list() -> OwnEnv {
    let env = env();
    fs::create_dir_all(env.vdir.join(TO)).unwrap();
    env
}

fn to(sel: Selection) -> Selection {
    Selection {
        to: Some(TO.into()),
        ..sel
    }
}

fn list(name: &str) -> Selection {
    Selection {
        list: Some(name.into()),
        ..Selection::default()
    }
}

/// Where the copy of a task goes, without `.ics`.
fn at(uid: &str) -> String {
    format!("{TO}/{}", copy_uid(uid, TO))
}

fn copied(text: &str) -> Vec<u8> {
    rewrite(text.as_bytes(), TO).unwrap()
}

fn item<'a>(p: &'a Plan, uid: &str) -> &'a Item {
    p.preview.items.iter().find(|i| i.uid == uid).unwrap()
}

fn try_plan(env: &OwnEnv, src: &Source, sel: &Selection) -> Result<Plan, String> {
    let current = Now::read(&env.vdir, &env.state).unwrap();
    plan(src, &current, sel, now(), env.cfg.tz())
}

fn uids(p: &Plan) -> Vec<&str> {
    p.preview.items.iter().map(|i| i.uid.as_str()).collect()
}

/// Completed copies of the repeating task `r`.
fn history(uid: &str) -> String {
    ics(uid, "Water plants", &format!("{DONE}X-TWYDO-COPY-OF:r\r\n"))
}

const DAILY: &str = "DUE;VALUE=DATE:20261226\r\nRRULE:FREQ=DAILY\r\n";

#[test]
fn a_lost_list_comes_back_in_another_one_and_undo_takes_only_the_copies() {
    let env = with_list();
    let src = backup(&env);
    let old = files(&env);
    fs::remove_dir_all(env.vdir.join("home")).unwrap();
    put(&env, "recovered/own", ics("own", "Own", ""));
    let before = files(&env);
    let p = planned(&env, &src, &to(list("home")));
    assert_eq!(restored(&p), ["a", "b", "p", "s1", "s2"]);
    let shown = p.preview.to.as_ref().unwrap();
    assert_eq!((shown.id.as_str(), shown.name.as_str()), (TO, TO));
    let id = run(&env, &p).unwrap();
    let mut want = before.clone();
    for uid in ["a", "b", "p", "s1", "s2"] {
        let text = std::str::from_utf8(&old[&format!("data/home/{uid}.ics")]).unwrap();
        want.insert(format!("data/{}.ics", at(uid)), copied(text));
    }
    let after = files(&env);
    assert_eq!(after, want);
    let subtask = &after[&format!("data/{}.ics", at("s1"))];
    let link = format!("RELATED-TO:{}\r\n", copy_uid("p", TO));
    assert!(std::str::from_utf8(subtask).unwrap().contains(&link));
    let entry = Journal::open(&env.state)
        .unwrap()
        .get(&id)
        .unwrap()
        .unwrap();
    assert!(entry.uids.contains(&copy_uid("a", TO)));

    let again = planned(&env, &src, &to(list("home")));
    assert!(again.writes.is_empty());
    assert_eq!(state(&again, "a").0, State::Same);
    undo(&env, &id);
    assert_eq!(files(&env), before);
}

#[test]
fn restoring_from_two_backups_makes_one_copy_and_a_deleted_copy_comes_back() {
    let env = with_list();
    let first = backup(&env);
    put(&env, "home/b", ics("b", "Beta later", ""));
    let second = backup(&env);
    rm(&env, &["home/a", "home/b", "home/p", "home/s1", "home/s2"]);
    let sel = to(list("home"));
    run(&env, &planned(&env, &first, &sel)).unwrap();
    let p = planned(&env, &second, &sel);
    assert!(p.writes.is_empty());
    assert_eq!(state(&p, "a").0, State::Same);
    assert_eq!(state(&p, "b").0, State::Changed);
    assert_eq!(
        restored(&planned(&env, &second, &changed(sel.clone()))),
        ["b"]
    );
    rm(&env, &[&at("a")]);
    assert_eq!(restored(&planned(&env, &first, &sel)), ["a"]);
}

#[test]
fn a_task_that_is_still_there_is_copied_only_when_named() {
    let env = with_list();
    let src = backup(&env);
    rm(&env, &["home/b"]);
    put(&env, "home/a", ics("a", "Alpha newer", ""));
    let p = planned(&env, &src, &to(list("home")));
    assert_eq!(restored(&p), ["b"]);
    assert_eq!(state(&p, "a").0, State::StillHere);
    let original = item(&p, "a")
        .copy
        .as_ref()
        .unwrap()
        .original
        .as_ref()
        .unwrap();
    assert_eq!((original.list.as_str(), original.changed), ("home", true));
    let original = item(&p, "p").copy.as_ref().unwrap().original.as_ref();
    assert!(!original.unwrap().changed);
    assert!(item(&p, "b").copy.as_ref().unwrap().original.is_none());
    // No option but its name copies it.
    let every = Selection {
        rewind: true,
        ..replacing(changed(to(list("home"))))
    };
    assert_eq!(restored(&planned(&env, &src, &every)), ["b"]);

    let p = planned(&env, &src, &to(tasks(&["a"])));
    assert_eq!(restored(&p), ["a"]);
    let copy = item(&p, "a").copy.as_ref().unwrap();
    assert_eq!(copy.uid, copy_uid("a", TO));
    assert_eq!(copy.path, format!("{}.ics", at("a")));
    assert_eq!(item(&p, "a").path, "home/a.ics");
    run(&env, &p).unwrap();
    assert!(env.file("home/a.ics").contains("Alpha newer"));
    assert!(
        env.file(&format!("{}.ics", at("a")))
            .contains("SUMMARY:Alpha\r\n")
    );
}

#[test]
fn a_task_that_only_moved_to_another_list_is_still_there() {
    let env = with_list();
    let src = backup(&env);
    fs::rename(env.vdir.join("home/a.ics"), env.vdir.join("work/a.ics")).unwrap();
    let p = planned(&env, &src, &to(list("home")));
    assert_eq!(state(&p, "a").0, State::StillHere);
    let original = item(&p, "a").copy.as_ref().unwrap().original.as_ref();
    assert_eq!(original.unwrap().list, "work");
}

/// Each option writes exactly the copies it is for.
#[test]
fn an_existing_copy_is_replaced_only_with_the_option_for_it() {
    let uids = ["same", "edited", "done", "locked", "broken", "other"];
    let texts: Vec<(&str, String)> = uids.iter().map(|u| (*u, ics(u, u, ""))).collect();
    let all: Vec<(&str, &str, &str)> = texts
        .iter()
        .map(|(u, t)| ("home", *u, t.as_str()))
        .collect();
    for gone in [true, false] {
        let env = OwnEnv::from_files(&all);
        for d in [TO, "work"] {
            fs::create_dir_all(env.vdir.join(d)).unwrap();
        }
        let src = backup(&env);
        let named = to(tasks(&uids));
        run(&env, &planned(&env, &src, &named)).unwrap();
        if gone {
            fs::remove_dir_all(env.vdir.join("home")).unwrap();
        }
        let edit = |uid: &str, title: &str, extra: &str| {
            put(&env, &at(uid), copied(&ics(uid, title, extra)));
        };
        edit("edited", "Another title", "");
        edit("done", "done", DONE);
        edit("locked", "locked", TWO_DUES);
        put(&env, &at("broken"), "BEGIN:VCAL");
        let other = format!("{}.ics", at("other"));
        let moved = other.replace(TO, "work");
        fs::rename(env.vdir.join(other), env.vdir.join(moved)).unwrap();

        let whole = to(list("home"));
        let p = planned(&env, &src, &whole);
        let got: Vec<State> = uids.iter().map(|u| state(&p, u).0).collect();
        assert_eq!(
            got,
            [
                State::Same,
                State::Changed,
                State::MovedOn,
                State::ReadOnly,
                State::Unidentified,
                State::Elsewhere
            ],
            "{gone}"
        );
        assert!(p.writes.is_empty());
        let sorted = |sel: Selection| {
            let p = planned(&env, &src, &sel);
            let mut v: Vec<String> = restored(&p).iter().map(|s| s.to_string()).collect();
            v.sort();
            v
        };
        assert_eq!(sorted(changed(whole.clone())), ["edited"]);
        assert_eq!(sorted(replacing(whole.clone())), ["broken", "locked"]);
        let rewind = Selection {
            rewind: true,
            ..changed(whole.clone())
        };
        assert_eq!(sorted(rewind), ["done", "edited"]);
        // Naming the task names its original, not its copy.
        assert!(sorted(named.clone()).is_empty());
        assert_eq!(sorted(changed(named.clone())), ["done", "edited"]);
        let p = planned(&env, &src, &changed(whole));
        assert_eq!(
            item(&p, "edited").fields[0].before.as_deref(),
            Some("Another title")
        );
    }
}

#[test]
fn a_task_that_may_have_moved_is_copied_only_when_named() {
    let env = with_list();
    let src = backup(&env);
    let text = env.file("home/a.ics").replace("UID:a\r\n", "UID:fresh\r\n");
    put(&env, "work/fresh", text);
    rm(&env, &["home/a", "home/b"]);
    let p = planned(&env, &src, &to(list("home")));
    assert_eq!(restored(&p), ["b"]);
    assert_eq!(state(&p, "a").0, State::MaybeMoved);
    assert_eq!(restored(&planned(&env, &src, &to(tasks(&["a"])))), ["a"]);
}

/// Title and creation time are the same for all of them, as completing an occurrence leaves it.
#[test]
fn a_repeating_task_and_its_copies_do_not_pass_for_each_other() {
    let created = |text: String| {
        let at = text.find("CREATED:").unwrap();
        let end = at + text[at..].find("\r\n").unwrap();
        format!("{}CREATED:20261201T080000Z{}", &text[..at], &text[end..])
    };
    let series = created(ics("r", "Water plants", DAILY));
    let (c1, c2) = (created(history("c1")), created(history("c2")));
    let env = OwnEnv::from_files(&[
        ("home", "r", &series),
        ("home", "c1", &c1),
        ("home", "c2", &c2),
    ]);
    fs::create_dir_all(env.vdir.join(TO)).unwrap();
    let src = backup(&env);
    // The series is still there.
    rm(&env, &["home/c1", "home/c2"]);
    let p = planned(&env, &src, &to(list("home")));
    assert_eq!(restored(&p), ["c1", "c2"]);
    assert_eq!(state(&p, "r").0, State::StillHere);
    // Nothing is left but one copy.
    run(&env, &planned(&env, &src, &to(tasks(&["r"])))).unwrap();
    rm(&env, &["home/r"]);
    let p = planned(&env, &src, &to(list("home")));
    assert_eq!(restored(&p), ["c1", "c2"]);
    assert!(p.preview.repeats.is_empty() && p.preview.histories.is_empty());
    rm(&env, &[&at("r")]);
    assert_eq!(restored(&planned(&env, &src, &to(list("home")))).len(), 3);
}

#[test]
fn completed_copies_made_since_are_named_under_both_ids() {
    let texts = [ics("r", "Water plants", DAILY), history("c1")];
    for (since, series_gone) in [("r".to_string(), true), (copy_uid("r", TO), false)] {
        let env = OwnEnv::from_files(&[("home", "r", &texts[0]), ("home", "c1", &texts[1])]);
        fs::create_dir_all(env.vdir.join(TO)).unwrap();
        let src = backup(&env);
        rm(&env, &["home/r", "home/c1"]);
        // The backup's own copy is no newer one.
        let p = planned(&env, &src, &to(list("home")));
        assert!(p.preview.repeats.is_empty() && p.preview.histories.is_empty());
        if !series_gone {
            run(&env, &planned(&env, &src, &to(tasks(&["r"])))).unwrap();
        }
        let new = ics(
            "new",
            "Later",
            &format!("{DONE}X-TWYDO-COPY-OF:{since}\r\n"),
        );
        put(&env, "home/new", new);
        let p = planned(&env, &src, &to(list("home")));
        if series_gone {
            assert_eq!(p.preview.repeats, ["Water plants"]);
            assert!(p.preview.histories.is_empty());
        } else {
            // Only the old completed copy comes, to a series that is there.
            assert_eq!(restored(&p), ["c1"]);
            assert!(p.preview.repeats.is_empty());
            assert_eq!(p.preview.histories, ["Water plants"]);
        }
    }
}

#[test]
fn a_parent_and_its_subtask_restored_in_two_steps_belong_together() {
    let env = with_list();
    let src = backup(&env);
    // The original of the parent is still there, but its copy is what counts.
    rm(&env, &["home/s1"]);
    let p = planned(&env, &src, &to(tasks(&["p"])));
    // A lost subtask comes with it, one that is there does not follow.
    assert_eq!(restored(&p), ["p", "s1"]);
    assert!(item(&p, "s1").added);
    run(&env, &p).unwrap();
    let p = planned(&env, &src, &to(tasks(&["s2"])));
    assert_eq!(restored(&p), ["s2"]);
    run(&env, &p).unwrap();
    let now = files(&env);
    let report = twydo_core::backup::drops::load(&now, env.cfg.tz());
    for s in ["s1", "s2"] {
        let uid = copy_uid(s, TO);
        let t = report.tasks.iter().find(|t| t.uid == uid).unwrap();
        assert_eq!(t.parent, Some(copy_uid("p", TO)));
        assert_eq!(t.blocked, None);
    }
}

#[test]
fn a_subtask_whose_parent_is_still_elsewhere_waits_and_the_reason_says_what_to_do() {
    for extra in ["", "STATUS:CANCELLED\r\n"] {
        let env = with_list();
        put(
            &env,
            "home/s1",
            ics("s1", "First step", &format!("{CHILD}{extra}")),
        );
        let src = backup(&env);
        rm(&env, &["home/s1"]);
        let p = planned(&env, &src, &to(tasks(&["s1"])));
        assert!(p.writes.is_empty());
        let (s, why) = state(&p, "s1");
        assert_eq!(s, State::Blocked);
        for part in [
            "\"Parent\"",
            "still in your tasks",
            "--task",
            "without --to",
        ] {
            assert!(why.contains(part), "{why}");
        }
        // The parent is shown although nobody selected it.
        assert_eq!(state(&p, "p").0, State::StillHere);
        assert!(item(&p, "p").added);
        let both = planned(&env, &src, &to(tasks(&["p", "s1"])));
        assert_eq!(restored(&both), ["p", "s1"]);
    }
}

#[test]
fn a_subtask_does_not_go_below_one_that_became_a_subtask() {
    for extra in ["", "STATUS:CANCELLED\r\n"] {
        let env = with_list();
        put(
            &env,
            "home/s1",
            ics("s1", "First step", &format!("{CHILD}{extra}")),
        );
        let src = backup(&env);
        rm(&env, &["home/s1", "home/s2"]);
        run(&env, &planned(&env, &src, &to(tasks(&["p"])))).unwrap();
        rm(&env, &[&at("s1"), &at("s2")]);
        put(&env, "recovered/top", ics("top", "Top", ""));
        let under = env
            .file(&format!("{}.ics", at("p")))
            .replace("END:VTODO", "RELATED-TO:top\r\nEND:VTODO");
        put(&env, &at("p"), under);
        let p = planned(&env, &src, &to(tasks(&["s1"])));
        assert!(p.writes.is_empty(), "{extra}");
        assert!(
            state(&p, "s1").1.contains("subtask"),
            "{:?}",
            state(&p, "s1")
        );
    }
}

#[test]
fn a_blocked_relative_keeps_its_family_out_and_is_shown_but_no_other_family() {
    let env = with_list();
    let mut src = backup(&env);
    src.backup.manifest.incomplete = vec![Affected {
        path: "home/s2.ics".into(),
        why: "half done".into(),
    }];
    rm(&env, &["home/a", "home/p", "home/s1", "home/s2"]);
    let p = planned(&env, &src, &to(tasks(&["p", "a"])));
    assert_eq!(restored(&p), ["a"]);
    assert!(state(&p, "s2").1.contains("half done"));
    assert!(item(&p, "s2").added);
    assert_eq!(state(&p, "p").0, State::Blocked);
}

#[test]
fn a_relative_whose_file_cannot_be_copied_keeps_its_place_in_the_family() {
    let env = with_list();
    // A line folded in the middle of a character: a task, but no text.
    let text = ics("s2", "Second", CHILD);
    let (start, end) = text.split_once("Second").unwrap();
    let bytes = [start.as_bytes(), b"\xc5\r\n \xbc", end.as_bytes()].concat();
    put(&env, "home/s2", bytes);
    let src = backup(&env);
    rm(&env, &["home/a", "home/p", "home/s1", "home/s2"]);
    let p = planned(&env, &src, &to(tasks(&["p", "a"])));
    assert_eq!(restored(&p), ["a"]);
    assert!(
        state(&p, "s2").1.contains("not text"),
        "{:?}",
        state(&p, "s2")
    );
}

#[test]
fn a_task_that_was_read_only_is_copied_when_missing_and_replaces_nothing() {
    let env = with_list();
    let cancelled = ics("a", "Alpha", "STATUS:CANCELLED\r\n");
    put(&env, "home/a", &cancelled);
    let src = backup(&env);
    rm(&env, &["home/a"]);
    let sel = to(tasks(&["a"]));
    run(&env, &planned(&env, &src, &sel)).unwrap();
    assert_eq!(
        files(&env)[&format!("data/{}.ics", at("a"))],
        copied(&cancelled)
    );
    for now in [
        String::from_utf8(copied(&ics("a", "Mine", ""))).unwrap(),
        "BEGIN:VCAL".into(),
    ] {
        put(&env, &at("a"), &now);
        let p = planned(&env, &src, &replacing(changed(sel.clone())));
        assert!(p.writes.is_empty(), "{now}");
        assert!(state(&p, "a").1.contains("read-only in the backup"));
    }
}

#[test]
fn what_is_wrong_in_the_backup_or_with_the_original_stops_the_copy() {
    // One id in two lists of the backup, one of them selected.
    let env = with_list();
    put(&env, "work/a", ics("a", "Alpha too", ""));
    let src = backup(&env);
    rm(&env, &["home/a", "work/a"]);
    let p = planned(&env, &src, &to(tasks(&["a", "w"])));
    assert_eq!(restored(&p), ["w"]);
    assert!(state(&p, "a").1.contains("in the backup more than once"));

    // Ids that differ only in spaces are one.
    for (x, y) in [("a", "z"), ("z", "a")] {
        let env = with_list();
        rm(&env, &["home/a"]);
        put(&env, &format!("home/{x}"), ics("a", "One", ""));
        put(&env, &format!("home/{y}"), ics(" a ", "Other", ""));
        let src = backup(&env);
        rm(&env, &["home/a", "home/z"]);
        let p = planned(&env, &src, &to(list("home")));
        assert!(!restored(&p).contains(&"a"));
        assert!(state(&p, "a").1.contains("in the backup more than once"));
    }

    // The original is in two files now.
    let env = with_list();
    let src = backup(&env);
    put(&env, "work/a", ics("a", "Alpha", ""));
    let p = planned(&env, &src, &to(tasks(&["a"])));
    assert!(p.writes.is_empty());
    assert!(state(&p, "a").1.contains("in your tasks more than once"));
}

#[test]
fn a_file_not_named_after_its_task_is_copied_and_doubts_about_it_count() {
    let env = with_list();
    rm(&env, &["home/a"]);
    let text = ics("a", "Alpha", "");
    put(&env, "home/odd", &text);
    // Another task of the backup has the file name the copy gets.
    let taken = copy_uid("a", TO);
    put(&env, &format!("home/{taken}"), ics(&taken, "Other", ""));
    let mut src = backup(&env);
    rm(&env, &["home/odd", "home/b", &format!("home/{taken}")]);
    let p = planned(&env, &src, &to(tasks(&["a"])));
    assert_eq!(p.writes.len(), 1);
    assert_eq!(
        p.writes[0].after.as_ref().unwrap().as_bytes(),
        copied(&text)
    );
    src.backup.manifest.incomplete = vec![Affected {
        path: "home/odd.ics".into(),
        why: "half done".into(),
    }];
    let p = planned(&env, &src, &to(tasks(&["a", "b"])));
    assert_eq!(restored(&p), ["b"]);
    assert!(state(&p, "a").1.contains("half done"));
}

#[test]
fn the_destination_must_be_free_and_another_list() {
    let env = with_list();
    let src = backup(&env);
    rm(&env, &["home/a", "home/b"]);
    put(&env, &at("a"), ics("mine", "Mine", ""));
    let p = planned(&env, &src, &to(list("home")));
    assert_eq!(restored(&p), ["b"]);
    assert!(state(&p, "a").1.contains("another task has its file name"));

    let into = |name: &str, sel: Selection| Selection {
        to: Some(name.into()),
        ..sel
    };
    let p = planned(&env, &src, &into("home", list("home")));
    assert!(p.writes.is_empty());
    assert!(state(&p, "b").1.contains("without --to"));

    let refused = |sel: Selection| try_plan(&env, &src, &sel).err().unwrap();
    assert!(refused(to(all())).contains("choose --list or --task with --to"));
    assert!(refused(into("nope", list("home"))).contains("nope"));
    // By name, when only one list has it.
    fs::write(env.vdir.join("recovered/displayname"), "Back").unwrap();
    let p = planned(&env, &src, &into("Back", list("home")));
    let shown = p.preview.to.unwrap();
    assert_eq!((shown.id.as_str(), shown.name.as_str()), (TO, "Back"));
    fs::write(env.vdir.join("work/displayname"), "Back").unwrap();
    assert!(refused(into("Back", list("home"))).contains("several lists"));
}

#[test]
fn a_list_the_server_lost_can_be_copied_whole_but_not_written_to() {
    let env = with_list();
    let src = backup(&env);
    rm(&env, &["home/a"]);
    put(&env, "home/b", ics("b", "Beta newer", ""));
    sync_state(&env, "home", "emptied-remote", &["b", "p", "s1", "s2"]);
    let p = planned(&env, &src, &to(list("home")));
    assert_eq!(restored(&p), ["a", "b", "p", "s1", "s2"]);
    let original = item(&p, "b").copy.as_ref().unwrap().original.as_ref();
    assert!(original.unwrap().changed);

    let env = with_list();
    let src = backup(&env);
    rm(&env, &["home/a"]);
    put(&env, "recovered/own", ics("own", "Own", ""));
    sync_state(&env, TO, "emptied-remote", &["own"]);
    let p = planned(&env, &src, &to(list("home")));
    assert!(p.writes.is_empty());
    assert!(state(&p, "a").1.contains("emptied on the server"));
}

/// Unlike the list's own tasks, a copy never makes it whole again.
#[test]
fn nothing_is_copied_to_a_list_whose_files_vanished_here() {
    let env = with_list();
    let src = backup(&env);
    rm(&env, &["home/a"]);
    for known in [&["own"][..], &[&copy_uid("a", TO)]] {
        sync_state(&env, TO, "ok", known);
        let p = planned(&env, &src, &to(tasks(&["a"])));
        assert!(p.writes.is_empty());
        assert!(
            state(&p, "a").1.contains("vanished here"),
            "{:?}",
            state(&p, "a")
        );
    }
}

#[test]
fn a_change_the_preview_relied_on_changes_the_digest() {
    let digest =
        |env: &OwnEnv, src: &Source| planned(env, src, &to(tasks(&["a", "b"]))).preview.digest;
    let change = |what: &dyn Fn(&OwnEnv)| {
        let env = with_list();
        put(&env, "home/a", ics("a", "Alpha", ""));
        let src = backup(&env);
        rm(&env, &["home/b"]);
        put(&env, "home/a", ics("a", "Newer", ""));
        let before = digest(&env, &src);
        assert_eq!(digest(&env, &src), before);
        what(&env);
        assert_ne!(digest(&env, &src), before);
    };
    // It was changed before, so the preview says the same.
    change(&|env| put(env, "home/a", ics("a", "Newest", "")));
    change(&|env| fs::write(env.vdir.join("recovered/displayname"), "Else").unwrap());
    change(&|env| rm(env, &["home/a"]));
    change(&|env| sync_state(env, "home", "emptied-remote", &["a"]));
}

#[test]
fn an_edit_of_an_original_does_not_stop_the_undo_of_its_copy() {
    let env = with_list();
    let src = backup(&env);
    let id = run(&env, &planned(&env, &src, &to(tasks(&["a", "p", "s1"])))).unwrap();
    put(&env, "home/a", ics("a", "Newer", ""));
    put(&env, "home/p", ics("p", "Newer", ""));
    let want = env.file("home/a.ics");
    undo(&env, &id);
    assert_eq!(env.file("home/a.ics"), want);
    assert!(!files(&env).keys().any(|f| f.starts_with("data/recovered/")));
}

#[test]
fn a_task_selection_may_cover_several_lists_and_shows_the_list_of_each() {
    let env = with_list();
    let src = backup(&env);
    rm(&env, &["home/a", "work/w"]);
    let p = planned(&env, &src, &to(tasks(&["a", "w"])));
    assert_eq!(uids(&p), ["a", "w"]);
    assert_eq!(
        (item(&p, "a").list.as_str(), item(&p, "w").list.as_str()),
        ("home", "work")
    );
}

const CANCELLED: &str = "RELATED-TO:p\r\nSTATUS:CANCELLED\r\n";

/// Twydo shows one fault of a task, and that one can hide that its parent is not there.
#[test]
fn a_read_only_subtask_does_not_go_without_its_parent() {
    let env = with_list();
    put(&env, "home/s1", ics("s1", "First step", CANCELLED));
    let src = backup(&env);
    rm(&env, &["home/s1"]);
    run(&env, &planned(&env, &src, &to(tasks(&["p"])))).unwrap();
    rm(&env, &[&at("s1")]);
    let copy = format!("{}.ics", at("p"));
    let moved = env.vdir.join(copy.replace(TO, "work"));
    fs::rename(env.vdir.join(&copy), moved).unwrap();
    let p = planned(&env, &src, &to(tasks(&["s1"])));
    assert!(p.writes.is_empty());
    let why = state(&p, "s1").1;
    assert!(
        why.contains("the copy of its parent \"Parent\" is in another list"),
        "{why}"
    );

    let env = with_list();
    put(&env, "home/s1", ics("s1", "First step", CANCELLED));
    let src = backup(&env);
    let text = env.file("home/p.ics").replace("UID:p\r\n", "UID:fresh\r\n");
    put(&env, "work/fresh", text);
    rm(&env, &["home/p", "home/s1"]);
    let p = planned(&env, &src, &to(tasks(&["s1"])));
    assert!(p.writes.is_empty());
    let why = state(&p, "s1").1;
    assert!(why.contains("may have moved"), "{why}");
    assert_eq!(
        restored(&planned(&env, &src, &to(tasks(&["p", "s1"])))),
        ["p", "s1"]
    );
}

#[test]
fn a_link_across_lists_makes_no_family_and_a_broken_task_does_not_become_whole() {
    let env = with_list();
    put(&env, "work/s1", ics("s1", "First step", CHILD));
    rm(&env, &["home/s1"]);
    let src = backup(&env);
    fs::remove_dir_all(env.vdir.join("home")).unwrap();
    rm(&env, &["work/s1", "work/w"]);
    assert_eq!(
        restored(&planned(&env, &src, &to(list("home")))),
        ["a", "b", "p", "s2"]
    );
    let p = planned(&env, &src, &to(list("work")));
    assert_eq!(restored(&p), ["w"]);
    assert!(
        state(&p, "s1").1.contains("read-only"),
        "{:?}",
        state(&p, "s1")
    );
    let p = planned(&env, &src, &to(tasks(&["p", "s1"])));
    assert_eq!(restored(&p), ["p", "s2"]);
    assert!(
        state(&p, "s1").1.contains("was read-only"),
        "{:?}",
        state(&p, "s1")
    );
}

#[test]
fn a_damaged_file_at_the_path_of_the_copy_counts_before_a_copy_elsewhere() {
    let env = with_list();
    let src = backup(&env);
    let path = format!("{}.ics", at("a"));
    fs::write(
        env.vdir.join(path.replace(TO, "work")),
        copied(&ics("a", "Alpha", "")),
    )
    .unwrap();
    put(&env, &at("a"), "BEGIN:VCAL");
    let p = planned(&env, &src, &to(tasks(&["a"])));
    assert_eq!(state(&p, "a").0, State::Unidentified);
    // Then its id would be there twice.
    let p = planned(&env, &src, &replacing(to(tasks(&["a"]))));
    assert!(p.writes.is_empty());
    assert_eq!(state(&p, "a").0, State::Blocked);
}

#[test]
fn an_unresolved_conflict_on_the_task_or_its_copy_stops_it() {
    use twydo_core::conflicts::{ConflictKind, ConflictStore, NewConflict, Side};
    let copy = copy_uid("p", TO);
    for (uid, list) in [("p", "home"), (copy.as_str(), TO)] {
        for sel_parent in [true, false] {
            let sel = tasks(&[if sel_parent { "p" } else { "s1" }, "a"]);
            let env = with_list();
            let src = backup(&env);
            rm(&env, &["home/a", "home/s1"]);
            if list == TO {
                run(&env, &planned(&env, &src, &to(tasks(&["p"])))).unwrap();
                rm(&env, &[&at("s1")]);
            }
            let conflict = NewConflict {
                uid: uid.into(),
                collection: list.into(),
                path: format!("{list}/{uid}.ics"),
                kind: ConflictKind::Journal,
                held: false,
                vdir_holds: Side::Local,
                local: Some(env.file(&format!("{list}/{uid}.ics"))),
                remote: Some(ics(uid, "Theirs", "")),
            };
            let store = ConflictStore::open_as(&env.state, env.cfg.storage.format).unwrap();
            store.record_for(conflict, now(), "op-x").unwrap();
            let p = planned(&env, &src, &changed(to(sel)));
            assert_eq!(restored(&p), ["a"], "{list}");
            let named = if sel_parent { "p" } else { "s1" };
            // A copy that is the same needs nothing, whatever is open about it.
            if list == TO && sel_parent {
                assert_eq!(state(&p, named).0, State::Same);
            } else {
                assert!(state(&p, named).1.contains("conflict"));
            }
        }
    }
}

#[test]
fn a_conflict_about_a_copy_that_is_gone_stops_a_new_one() {
    use twydo_core::conflicts::{ConflictKind, ConflictStore, NewConflict, Side};
    let env = with_list();
    let src = backup(&env);
    rm(&env, &["home/a", "home/b"]);
    let uid = copy_uid("a", TO);
    let conflict = NewConflict {
        path: format!("{TO}/{uid}.ics"),
        remote: Some(ics(&uid, "Theirs", "")),
        uid,
        collection: TO.into(),
        kind: ConflictKind::Journal,
        held: false,
        vdir_holds: Side::Local,
        local: None,
    };
    let store = ConflictStore::open_as(&env.state, env.cfg.storage.format).unwrap();
    store.record_for(conflict, now(), "op-x").unwrap();
    let p = planned(&env, &src, &to(tasks(&["a", "b"])));
    assert_eq!(restored(&p), ["b"]);
    assert!(state(&p, "a").1.contains("conflict"));
}

#[test]
fn a_list_with_an_id_that_another_list_has_too_names_the_blocked_task() {
    for other in ["a", "z"] {
        // Read before or after the other one.
        for (id, title) in [("aaa", "Alpha first"), ("zzz", "Alpha last")] {
            let env = with_list();
            fs::create_dir_all(env.vdir.join(id)).unwrap();
            put(&env, &format!("{id}/{other}"), ics("a", title, ""));
            let src = backup(&env);
            rm(&env, &["home/a", &format!("{id}/{other}")]);
            for (name, path) in [
                ("home", "home/a.ics".to_string()),
                (id, format!("{id}/{other}.ics")),
            ] {
                let p = planned(&env, &src, &to(list(name)));
                assert!(!restored(&p).contains(&"a"));
                let i = p.preview.items.iter().find(|i| i.path == path);
                let i = i.unwrap_or_else(|| panic!("{path} is not shown: {:?}", p.preview.items));
                assert_eq!(i.state, State::Blocked, "{path}");
                assert_eq!(i.title, if name == "home" { "Alpha" } else { title });
                assert!(!i.added);
                assert_eq!(i.copy.as_ref().unwrap().path, format!("{}.ics", at("a")));
                let ambiguous = p.preview.items.iter().filter(|i| i.uid == "a");
                assert_eq!(ambiguous.count(), 1, "only the one of the chosen list");
            }
        }
    }
}

#[test]
fn a_named_parent_does_not_bring_subtasks_still_here_from_a_list_the_server_lost() {
    let env = with_list();
    let src = backup(&env);
    rm(&env, &["home/s1"]);
    sync_state(&env, "home", "emptied-remote", &["a", "b", "p", "s2"]);
    let mut p = restored(&planned(&env, &src, &to(tasks(&["p"]))))
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>();
    p.sort();
    assert_eq!(p, ["p", "s1"], "s2 is still here and was not named");
    let whole = planned(&env, &src, &to(list("home")));
    assert_eq!(restored(&whole).len(), 5);
}

#[test]
fn a_task_in_one_file_with_another_one_is_not_copied_whichever_comes_first() {
    let env = with_list();
    let src = backup(&env);
    let both = |first: &str, second: &str| {
        let body = &second[second.find("BEGIN:VTODO").unwrap()..];
        first.replace("END:VCALENDAR\r\n", body)
    };
    let (a, x) = (ics("a", "Alpha", ""), ics("x", "Other", ""));
    for text in [both(&a, &x), both(&x, &a)] {
        put(&env, "home/a", &text);
        for held in [false, true] {
            if held {
                sync_state(&env, "home", "emptied-remote", &["a", "b", "p", "s1", "s2"]);
            }
            for damaged in [false, true] {
                if damaged {
                    put(&env, &at("a"), "BEGIN:VCAL");
                }
                let p = planned(&env, &src, &replacing(to(tasks(&["a"]))));
                assert!(p.writes.is_empty(), "{held} {damaged}: {text}");
                let (found, why) = state(&p, "a");
                assert_eq!(found, State::Blocked);
                assert!(why.contains("beside another task"), "{why}");
                if held {
                    let p = planned(&env, &src, &replacing(to(list("home"))));
                    assert!(!restored(&p).contains(&"a"));
                }
                let _ = fs::remove_file(env.vdir.join(format!("{}.ics", at("a"))));
            }
        }
        fs::remove_dir_all(env.state.join("sync")).unwrap();
    }
}

#[test]
fn a_read_only_subtask_does_not_go_below_a_parent_that_is_there_twice() {
    for beside in [false, true] {
        let env = with_list();
        put(
            &env,
            "home/s1",
            ics("s1", "First step", &format!("{CHILD}STATUS:CANCELLED\r\n")),
        );
        let src = backup(&env);
        rm(&env, &["home/p", "home/s1", "home/s2"]);
        let there = String::from_utf8(copied(&ics("p", "Parent", ""))).unwrap();
        if beside {
            let more = ics("other", "Other", "");
            let more = &more[more.find("BEGIN:VTODO").unwrap()..];
            put(&env, &at("p"), there.replace("END:VCALENDAR\r\n", more));
        } else {
            put(&env, &at("p"), &there);
            put(&env, &format!("{TO}/twin"), &there);
        }
        let p = planned(&env, &src, &to(tasks(&["s1"])));
        assert!(p.writes.is_empty(), "{beside}: {:?}", p.preview.items);
        assert_eq!(state(&p, "s1").0, State::Blocked);
    }
}

#[test]
fn a_blocked_subtask_is_shown_without_the_task_of_another_list_that_has_its_id() {
    let env = with_list();
    put(&env, "work/s1", ics("s1", "Unrelated", ""));
    let src = backup(&env);
    rm(&env, &["home/p", "home/s1", "work/s1"]);
    let p = planned(&env, &src, &to(list("home")));
    let blocked = p.preview.items.iter();
    let blocked = blocked.filter(|i| i.state == State::Blocked);
    let mut paths: Vec<&str> = blocked.map(|i| i.path.as_str()).collect();
    paths.sort();
    assert_eq!(paths, ["home/p.ics", "home/s1.ics"]);
}
