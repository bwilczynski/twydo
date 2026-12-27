//! Which backups go and which sudden losses are reported.
use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, TimeZone, Utc};
use chrono_tz::Tz;
use twydo_core::backup::drops::{Contents, sudden_drop};
use twydo_core::backup::retention::{Health, Plan, plan};
use twydo_core::backup::store::{Affected, Manifest, Reason};
use twydo_core::config::StorageFormat;

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 0, 30, 0).unwrap()
}

fn backup(sequence: u64, created: DateTime<Utc>, reason: Reason) -> Manifest {
    Manifest {
        format: 1,
        id: format!("b{sequence:05}"),
        sequence,
        created,
        reason,
        version: "0".into(),
        storage: StorageFormat::New,
        lists: BTreeMap::from([("home".into(), 5)]),
        files: BTreeMap::new(),
        incomplete: Vec::new(),
        drop: None,
    }
}

fn incomplete(mut m: Manifest) -> Manifest {
    m.incomplete = vec![Affected {
        path: "home/a.ics".into(),
        why: "x".into(),
    }];
    m
}

fn run(all: &[Manifest], now: DateTime<Utc>, bad: &[&str]) -> Plan {
    plan(all, now, Tz::Europe__Warsaw, &BTreeSet::new(), &mut |id| {
        if bad.contains(&id) {
            Health::Damaged
        } else {
            Health::Good
        }
    })
}

/// Applies the plan and returns what is left.
fn rotate(all: Vec<Manifest>, now: DateTime<Utc>) -> Vec<Manifest> {
    let gone = run(&all, now, &[]).remove;
    all.into_iter().filter(|m| !gone.contains(&m.id)).collect()
}

/// Hourly backups for `days` days from [`t0`], rotated after each.
fn hourly(days: i64, make: impl Fn(Manifest) -> Manifest) -> (Vec<Manifest>, DateTime<Utc>) {
    let mut all = Vec::new();
    let mut now = t0();
    for h in 0..days * 24 {
        now = t0() + Duration::hours(h);
        all.push(make(backup(h as u64 + 1, now, Reason::Auto)));
        all = rotate(all, now);
    }
    (all, now)
}

#[test]
fn a_year_of_hours_leaves_two_days_thirty_days_and_twelve_months() {
    let (all, now) = hourly(420, |m| m);
    let recent = all
        .iter()
        .filter(|m| now - m.created < Duration::hours(48))
        .count();
    assert_eq!(recent, 48);
    let tz = Tz::Europe__Warsaw;
    let days: BTreeSet<_> = all
        .iter()
        .map(|m| m.created.with_timezone(&tz).date_naive())
        .collect();
    let months: BTreeSet<_> = days.iter().map(|d| d.format("%Y-%m").to_string()).collect();
    assert!(days.len() >= 30, "{}", days.len());
    assert_eq!(months.len(), 12);
    assert!(all.len() <= 48 + 30 + 12, "{}", all.len());
}

#[test]
fn a_long_gap_keeps_the_old_copies() {
    let (all, now) = hourly(40, |m| m);
    let before = all.len();
    let later = now + Duration::days(200);
    let mut all = all;
    all.push(backup(9999, later, Reason::Auto));
    let left = rotate(all, later);
    // Only the hours of the last two days thin out.
    assert!(left.len() >= 30, "{} of {before}", left.len());
}

#[test]
fn a_clock_set_back_removes_nothing_new() {
    let now = t0();
    let all = vec![
        backup(1, now + Duration::days(400), Reason::Auto),
        backup(2, now, Reason::Auto),
    ];
    assert!(run(&all, now, &[]).remove.is_empty());
}

#[test]
fn a_healthy_upgrade_copy_outlives_the_damaged_hourly_one_of_the_same_day() {
    let up = backup(1, t0(), Reason::Upgrade);
    let mut all = vec![up.clone()];
    for i in 0..30 {
        all.push(backup(
            2 + i,
            t0() + Duration::minutes(5 + i as i64),
            Reason::Auto,
        ));
    }
    let left = rotate(all, t0() + Duration::days(29));
    assert!(left.iter().any(|m| m.id == up.id));
}

#[test]
fn upgrade_and_restore_copies_go_after_a_month_except_the_newest_three_upgrades() {
    let mut all: Vec<_> = (1..=5).map(|i| backup(i, t0(), Reason::Upgrade)).collect();
    all.push(backup(6, t0(), Reason::BeforeRestore));
    all.push(backup(7, t0(), Reason::Manual));
    all.push(backup(8, t0(), Reason::Unknown));
    let later = t0() + Duration::days(31);
    all.push(backup(9, later, Reason::Auto));
    assert_eq!(
        run(&all, t0() + Duration::days(29), &[]).remove,
        Vec::<String>::new()
    );
    assert_eq!(run(&all, later, &[]).remove, ["b00001", "b00002", "b00006"]);
}

#[test]
fn months_of_incomplete_backups_never_push_out_the_last_complete_one() {
    let good = backup(0, t0() - Duration::days(1), Reason::Auto);
    let mut all = vec![good.clone()];
    let mut now = t0();
    for h in 0..500 * 4 {
        now = t0() + Duration::hours(h * 6);
        all.push(incomplete(backup(h as u64 + 1, now, Reason::Auto)));
        all = rotate(all, now);
    }
    assert!(all.iter().any(|m| m.id == good.id), "gone by {now}");
}

#[test]
fn an_emptied_vdir_never_pushes_out_the_last_backup_with_tasks() {
    let good = backup(0, t0() - Duration::days(1), Reason::Auto);
    let mut all = vec![good.clone()];
    for h in 0..500 * 4 {
        let now = t0() + Duration::hours(h * 6);
        let mut m = backup(h as u64 + 1, now, Reason::Auto);
        m.lists = BTreeMap::from([("home".into(), 0)]);
        all.push(m);
        all = rotate(all, now);
    }
    assert!(all.iter().any(|m| m.id == good.id));
}

#[test]
fn a_day_keeps_a_clean_copy_rather_than_a_newer_marked_one() {
    let clean = backup(1, t0(), Reason::Auto);
    let marked = incomplete(backup(2, t0() + Duration::hours(1), Reason::Auto));
    let newest = backup(3, t0() + Duration::days(5), Reason::Auto);
    let left = rotate(vec![clean, marked, newest], t0() + Duration::days(5));
    let ids: Vec<_> = left.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["b00001", "b00003"]);
}

#[test]
fn a_damaged_copy_gives_way_to_a_good_one_and_stops_only_its_own_period() {
    // Two days with three backups each, then a newer one.
    let mut all = Vec::new();
    for d in 0..2 {
        for h in 0..3 {
            let at = t0() + Duration::days(d) + Duration::hours(h);
            all.push(backup((d * 3 + h + 1) as u64, at, Reason::Auto));
        }
    }
    let now = t0() + Duration::days(9);
    all.push(backup(7, now, Reason::Auto));
    let p = run(&all, now, &["b00003"]);
    assert_eq!(p.remove, ["b00001", "b00003", "b00004", "b00005"]);
    let p = run(&all, now, &["b00001", "b00002", "b00003"]);
    assert_eq!(p.remove, ["b00004", "b00005"]);
    assert_eq!(p.damaged, ["b00001", "b00002", "b00003"]);
}

#[test]
fn a_protected_backup_stays() {
    let all = vec![
        backup(1, t0(), Reason::Auto),
        backup(2, t0() + Duration::hours(1), Reason::Auto),
        backup(3, t0() + Duration::days(9), Reason::Auto),
    ];
    let now = t0() + Duration::days(9);
    assert_eq!(run(&all, now, &[]).remove, ["b00001"]);
    let pins = BTreeSet::from(["b00001".to_string()]);
    assert!(
        plan(&all, now, Tz::UTC, &pins, &mut |_| Health::Good)
            .remove
            .is_empty()
    );
}

fn ics(uid: &str, extra: &str) -> Vec<u8> {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Twydo//Test//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         DTSTAMP:20261201T080000Z\r\nSUMMARY:Synthetic\r\n{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
    )
    .into_bytes()
}

/// Lists by id with that many tasks each.
fn contents(lists: &[(&str, usize)]) -> Contents {
    let mut files = BTreeMap::new();
    for (list, n) in lists {
        for i in 0..*n {
            files.insert(
                format!("data/{list}/{list}-{i}.ics"),
                ics(&format!("{list}-{i}"), ""),
            );
        }
    }
    let ids = lists.iter().map(|(l, _)| l.to_string());
    Contents::of(ids, &files, Tz::UTC)
}

#[test]
fn small_changes_and_ordinary_clean_ups_do_not_warn() {
    for (before, after) in [
        (vec![("home", 100)], vec![("home", 100)]),
        (vec![("home", 100)], vec![("home", 81)]),
        (vec![("home", 10)], vec![("home", 6)]),
        (
            vec![("inbox", 4), ("home", 40)],
            vec![("inbox", 0), ("home", 40)],
        ),
        (vec![("home", 300)], vec![("home", 251)]),
        (vec![("home", 10)], vec![("home", 90), ("new", 0)]),
    ] {
        assert_eq!(
            sudden_drop(&contents(&before), &contents(&after)),
            None,
            "{before:?}"
        );
    }
}

#[test]
fn sudden_losses_warn() {
    for (before, after) in [
        (vec![("home", 100)], vec![("home", 80)]),
        (vec![("home", 25)], vec![("home", 20)]),
        (
            vec![("inbox", 5), ("home", 90)],
            vec![("inbox", 0), ("home", 90)],
        ),
        (vec![("inbox", 0), ("home", 90)], vec![("home", 90)]),
        (vec![("home", 300)], vec![("home", 250)]),
    ] {
        assert!(
            sudden_drop(&contents(&before), &contents(&after)).is_some(),
            "{before:?}"
        );
    }
}

#[test]
fn tasks_that_can_no_longer_be_read_or_edited_warn() {
    let good: BTreeMap<_, _> = (0..20)
        .map(|i| (format!("data/home/{i}.ics"), ics(&i.to_string(), "")))
        .collect();
    let harm = |n: usize, text: &dyn Fn(usize) -> Vec<u8>| {
        let mut files = good.clone();
        for i in 0..n {
            files.insert(format!("data/home/{i}.ics"), text(i));
        }
        let of = |f| Contents::of(["home".to_string()], f, Tz::UTC);
        sudden_drop(&of(&good), &of(&files))
    };
    let cut = |_| b"BEGIN:VCALENDAR\r\nBEGIN:VTO".to_vec();
    let doubled = |i: usize| {
        ics(
            &i.to_string(),
            "DUE;VALUE=DATE:20270101\r\nDUE;VALUE=DATE:20270102\r\n",
        )
    };
    assert!(harm(5, &cut).is_some());
    assert!(harm(5, &doubled).is_some());
    assert!(harm(4, &cut).is_none());
    assert!(harm(4, &doubled).is_none());
}

#[test]
fn an_unreadable_moment_never_costs_the_last_complete_copy() {
    let mut all = vec![backup(1, t0(), Reason::Auto)];
    for d in 1..400 {
        all.push(incomplete(backup(
            d + 1,
            t0() + Duration::days(d as i64),
            Reason::Auto,
        )));
    }
    let now = t0() + Duration::days(399);
    for health in [Health::Unsure, Health::Damaged] {
        let p = plan(&all, now, Tz::UTC, &BTreeSet::new(), &mut |id| {
            if id == "b00001" { health } else { Health::Good }
        });
        assert!(!p.remove.is_empty());
        assert!(!p.remove.contains(&"b00001".to_string()), "{health:?}");
        assert_eq!(p.damaged.is_empty(), health == Health::Unsure);
    }
}

#[test]
fn a_copy_that_cannot_be_read_right_now_is_not_removed() {
    let mut all: Vec<Manifest> = (1..=3).map(|n| backup(n, t0(), Reason::Auto)).collect();
    for d in 1..400 {
        all.push(incomplete(backup(
            d + 3,
            t0() + Duration::days(d as i64),
            Reason::Auto,
        )));
    }
    let now = t0() + Duration::days(399);
    let removed = |health| {
        let p = plan(&all, now, Tz::UTC, &BTreeSet::new(), &mut |id| {
            if id == "b00003" { health } else { Health::Good }
        });
        p.remove.contains(&"b00003".to_string())
    };
    assert!(removed(Health::Damaged));
    assert!(!removed(Health::Unsure));
}
