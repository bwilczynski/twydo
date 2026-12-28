//! How backups, what changed since one and what a restore would do are worded, for the commands and the terminal UI alike.

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use twydo_core::backup::compare::{FieldChange, Kind};
use twydo_core::backup::overview::Entry;
use twydo_core::backup::restore::{Item, Preview, Selection, State};
use twydo_core::backup::store::{Affected, Reason};
use twydo_daemon::protocol::backup::BackupBrief;

use crate::ui::flatten;

/// `today 07:00`, `yesterday 07:15`, else the date and time.
pub fn when(t: DateTime<Utc>, now: DateTime<Utc>, tz: Tz) -> String {
    let (at, today) = (t.with_timezone(&tz), now.with_timezone(&tz).date_naive());
    let time = at.format("%H:%M");
    match (today - at.date_naive()).num_days() {
        0 => format!("today {time}"),
        1 => format!("yesterday {time}"),
        _ => at.format("%Y-%m-%d %H:%M").to_string(),
    }
}

pub fn count(n: usize, one: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    }
}

/// What the user should know, one line each; nothing while all is well.
pub fn problems(b: &BackupBrief, now: DateTime<Utc>, tz: Tz) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(e) = &b.error {
        let since = b
            .error_since
            .map(|t| format!(" (since {})", when(t, now, tz)))
            .unwrap_or_default();
        out.push(format!("no backups{since}: {e}"));
    }
    for w in &b.warnings {
        let kept = match &w.protects {
            Some(id) => format!("; backup {id} from before is kept"),
            None => String::new(),
        };
        out.push(format!(
            "{}: {}{kept}. Once you have looked: tdo backup dismiss {}",
            when(w.at, now, tz),
            w.text,
            w.id
        ));
    }
    if b.damaged > 0 {
        out.push(format!(
            "{} damaged; see tdo backup status",
            count(b.damaged, "backup")
        ));
    }
    out
}

/// For how many whole days no check has gone well, once it is at least one.
pub fn days_without(b: &BackupBrief, now: DateTime<Utc>) -> Option<i64> {
    let since = match (b.checked, b.error_since) {
        _ if !b.enabled || b.error.is_none() => return None,
        (Some(t), _) => t,
        (None, since) => since?,
    };
    Some((now - since).num_days()).filter(|d| *d >= 1)
}

/// Why a backup was made, in one word.
pub fn reason(r: Option<Reason>) -> &'static str {
    match r {
        Some(Reason::Auto) => "auto",
        Some(Reason::Upgrade) => "upgrade",
        Some(Reason::BeforeRestore) => "before-restore",
        Some(Reason::Manual) => "manual",
        Some(Reason::Unknown) => "other",
        None => "",
    }
}

/// What to know about a backup before it is used.
pub fn mark_words(e: &Entry) -> Vec<String> {
    let mut out = Vec::new();
    if !e.incomplete.is_empty() {
        out.push(format!("incomplete ({} in doubt)", e.incomplete.len()));
    }
    if let Some(d) = &e.drop {
        out.push(format!("sudden loss: {}", flatten(d)));
    }
    if let Some(e) = &e.error {
        out.push(format!("damaged: {}", flatten(e)));
    }
    out
}

/// The kinds of differences in the order they are counted.
pub const KINDS: [(Kind, &str); 5] = [
    (Kind::Missing, "missing"),
    (Kind::Added, "added"),
    (Kind::Changed, "changed"),
    (Kind::MaybeMoved, "maybe moved"),
    (Kind::Unreadable, "unreadable"),
];

pub fn kind_word(k: Kind) -> &'static str {
    KINDS.iter().find(|(o, _)| *o == k).map_or("other", |k| k.1)
}

/// `before -> after`; for text of several lines only how many differ.
pub fn change(f: &FieldChange) -> String {
    let (Some(b), Some(a)) = (&f.before, &f.after) else {
        return match (&f.before, &f.after) {
            (None, None) => "changed".into(),
            (Some(b), None) => format!("{} -> none", short(b)),
            (_, Some(a)) => format!("none -> {}", short(a)),
        };
    };
    if f.name != "notes" && !a.contains('\n') && !b.contains('\n') {
        return format!("{} -> {}", short(b), short(a));
    }
    let only = |x: &str, y: &str| {
        let mut left: Vec<&str> = y.lines().collect();
        x.lines()
            .filter(|l| match left.iter().position(|o| o == l) {
                Some(i) => {
                    left.swap_remove(i);
                    false
                }
                None => true,
            })
            .count()
    };
    format!("changed (+{} -{} lines)", only(a, b), only(b, a))
}

fn short(s: &str) -> String {
    const MOST: usize = 60;
    let s = flatten(s);
    match s.char_indices().nth(MOST) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

pub fn doubt(a: &Affected) -> String {
    format!("in doubt in the backup: {}: {}", flatten(&a.path), a.why)
}

/// How to get what a restore leaves alone, in the words of who shows the preview.
pub struct Hints {
    pub changed: String,
    pub moved_on: String,
    pub damaged: String,
    pub maybe_moved: String,
    pub still_here: String,
}

/// Whether an old version is copied beside a newer one.
pub fn outdated(i: &Item) -> bool {
    let original = i.copy.as_ref().and_then(|c| c.original.as_ref());
    i.restore && original.is_some_and(|o| o.changed)
}

/// Whether the restore replaces a copy made earlier.
fn has_copy(i: &Item) -> bool {
    use State::{Changed, MovedOn, ReadOnly, Unidentified};
    matches!(i.state, Changed | MovedOn | ReadOnly | Unidentified)
}

/// The groups in the order they are shown, with what is said of each.
pub fn groups<'a>(
    items: &'a [Item],
    sel: &Selection,
    hints: &Hints,
) -> Vec<(&'static str, String, Vec<&'a Item>)> {
    let since = |n: usize| format!("{n} changed since");
    let moved_on = |n: usize| format!("{n} completed, reopened or repeated since");
    let locked = |n: usize| format!("{n} that Twydo can no longer edit");
    let broken = |n: usize| format!("{n} whose file cannot be read now");
    let mut out = Vec::new();
    let mut add = |what, items: Vec<&'a Item>, say: &dyn Fn(usize) -> String| {
        if !items.is_empty() {
            out.push((what, say(items.len()), items));
        }
    };
    let of = |s: State, restore: bool, added: bool| {
        let it = items.iter();
        it.filter(|i| i.state == s && i.restore == restore && (!i.restore || i.added == added))
            .collect::<Vec<_>>()
    };
    add("restore", of(State::Missing, true, false), &|n| {
        count(n, "missing task")
    });
    add("restore", of(State::MaybeMoved, true, false), &|n| {
        format!("{n} maybe moved to another list, so you may get a second copy")
    });
    add("put back", of(State::Changed, true, false), &since);
    add("put back", of(State::MovedOn, true, false), &moved_on);
    add("replace", of(State::ReadOnly, true, false), &locked);
    add("replace", of(State::Unidentified, true, false), &broken);
    let survivors = |old: bool| {
        let it = items
            .iter()
            .filter(|i| i.restore && !i.added || outdated(i));
        it.filter(|i| i.state == State::StillHere && outdated(i) == old)
            .collect::<Vec<_>>()
    };
    add("copy", survivors(false), &|n| {
        format!("{n} still in your tasks, so you get a second one")
    });
    add("copy", survivors(true), &|n| {
        format!("{n} as in the backup; the newer version stays where it is")
    });
    let added = items.iter();
    let added = added.filter(|i| i.restore && i.added && !outdated(i));
    let added = added.collect();
    add("restore", added, &|n| {
        format!("{n} more of the same families")
    });
    let newer = items.iter();
    let newer = newer.filter(|i| outdated(i) && i.state != State::StillHere && has_copy(i));
    add("leave alone", newer.collect(), &|n| {
        format!("{n} newer in your tasks than what is put back")
    });
    // What stays, and what would change that.
    let how = |text: String, off: bool, hint: &str| match off && !hint.is_empty() {
        true => format!("{text} ({hint})"),
        false => text,
    };
    let left = |s| of(s, false, false);
    add("leave alone", left(State::Changed), &|n| {
        how(since(n), !sel.changed, &hints.changed)
    });
    add("leave alone", left(State::MovedOn), &|n| {
        how(moved_on(n), true, &hints.moved_on)
    });
    add("leave alone", left(State::ReadOnly), &|n| {
        how(locked(n), !sel.replace_damaged, &hints.damaged)
    });
    add("leave alone", left(State::Unidentified), &|n| {
        how(broken(n), !sel.replace_damaged, &hints.damaged)
    });
    add("leave alone", left(State::Elsewhere), &|n| {
        format!("{n} in another place")
    });
    add("leave alone", left(State::MaybeMoved), &|n| {
        how(
            format!("{n} maybe moved to another list"),
            true,
            &hints.maybe_moved,
        )
    });
    add("leave alone", left(State::StillHere), &|n| {
        how(format!("{n} still in your tasks"), true, &hints.still_here)
    });
    add("leave alone", left(State::Same), &|n| {
        format!("{n} unchanged")
    });
    add("blocked", left(State::Blocked), &|n| count(n, "task"));
    out
}

/// What to know before a restore: nothing when it writes nothing.
pub fn cautions(p: &Preview) -> Vec<String> {
    if !p.items.iter().any(|i| i.restore) {
        return Vec::new();
    }
    let mut note = "These will sync to all your devices.".to_string();
    match p.reminders {
        0 => {}
        1 => note.push_str(" 1 has a reminder that can notify again."),
        n => note.push_str(&format!(" {n} have reminders that can notify again.")),
    }
    let mut out = vec![note];
    if !p.repeats.is_empty() {
        out.push(
            "Repeating, with copies completed since; completing one again makes a second copy:"
                .into(),
        );
        out.extend(p.repeats.iter().map(|t| format!("  {}", flatten(t))));
    }
    if !p.histories.is_empty() {
        out.push(
            "Repeating, with copies completed since; the same one may now be there twice:".into(),
        );
        out.extend(p.histories.iter().map(|t| format!("  {}", flatten(t))));
    }
    out
}

/// What of the backup cannot be restored because it cannot be read.
pub fn unusable(p: &Preview) -> Vec<String> {
    let damaged = p.damaged.iter();
    let mut out: Vec<String> = damaged
        .map(|d| format!("damaged in the backup: {}", flatten(d)))
        .collect();
    out.extend(p.unreadable.iter().map(|f| {
        format!(
            "not readable when it was backed up (tdo backup extract gives you the file): {}",
            flatten(f)
        )
    }));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};

    #[test]
    fn a_failure_is_counted_in_days_from_the_last_good_check() {
        let now = Utc.with_ymd_and_hms(2026, 12, 27, 9, 0, 0).unwrap();
        let mut b = BackupBrief {
            enabled: true,
            last: None,
            checked: Some(now - Duration::hours(80)),
            error: Some("disk full".into()),
            error_since: Some(now - Duration::hours(2)),
            warnings: Vec::new(),
            damaged: 0,
        };
        assert_eq!(days_without(&b, now), Some(3));
        assert_eq!(
            problems(&b, now, Tz::UTC),
            ["no backups (since today 07:00): disk full"]
        );
        b.checked = Some(now - Duration::hours(23));
        assert_eq!(days_without(&b, now), None);
        b.checked = None;
        assert_eq!(days_without(&b, now), None);
        // A laptop that was off: no failure, no alarm.
        b.checked = Some(now - Duration::days(9));
        b.error = None;
        assert_eq!(days_without(&b, now), None);
        assert!(problems(&b, now, Tz::UTC).is_empty());
    }
}
