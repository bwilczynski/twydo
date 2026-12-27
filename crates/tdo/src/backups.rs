//! How the state of the backups is worded, for the commands and the terminal UI alike.

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use twydo_daemon::protocol::backup::BackupBrief;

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
