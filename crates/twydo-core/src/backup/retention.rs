//! Which backups to remove. Every rule keeps backups on its own; one goes only when none does.
use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Datelike as _, Duration, Utc};
use chrono_tz::Tz;

use super::store::{Manifest, Reason};

const RECENT_HOURS: i64 = 48;
const DAYS: usize = 30;
const MONTHS: usize = 12;
const UPGRADES: usize = 3;
const SPECIAL_DAYS: i64 = 30;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plan {
    pub remove: Vec<String>,
    /// Backups found damaged while looking for the one to keep.
    pub damaged: Vec<String>,
}

/// What reading a backup in full said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Good,
    Damaged,
    /// It could not be read just now, which says nothing about its bytes.
    Unsure,
}

impl Health {
    pub fn of<T>(r: &std::io::Result<T>) -> Health {
        r.as_ref().map_or_else(Health::of_error, |_| Health::Good)
    }

    pub fn of_error(e: &std::io::Error) -> Health {
        use std::io::ErrorKind::{InvalidData, NotFound};
        match e.kind() {
            InvalidData | NotFound => Health::Damaged,
            _ => Health::Unsure,
        }
    }
}

fn clean(m: &Manifest) -> bool {
    m.incomplete.is_empty() && m.drop.is_none()
}

/// Plans the removal among `all`. `pins` are protected by the user's open warnings. `verify`
/// reads a backup in full; it is asked only about those a removal relies on.
pub fn plan(
    all: &[Manifest],
    now: DateTime<Utc>,
    tz: Tz,
    pins: &BTreeSet<String>,
    verify: &mut dyn FnMut(&str) -> Health,
) -> Plan {
    let mut newest: Vec<&Manifest> = all.iter().collect();
    newest.sort_by_key(|m| std::cmp::Reverse(m.sequence));
    // A backup dated in the future has a negative age: new.
    let younger = |m: &Manifest, d: Duration| now - m.created < d;
    let mut keep: BTreeSet<&str> = newest.first().map(|m| m.id.as_str()).into_iter().collect();
    let mut upgrades = 0;
    for m in &newest {
        let stays = match m.reason {
            Reason::Manual | Reason::Unknown => true,
            Reason::Auto => younger(m, Duration::hours(RECENT_HOURS)),
            Reason::BeforeRestore => younger(m, Duration::days(SPECIAL_DAYS)),
            Reason::Upgrade => {
                upgrades += 1;
                upgrades <= UPGRADES || younger(m, Duration::days(SPECIAL_DAYS))
            }
        };
        if stays || pins.contains(&m.id) {
            keep.insert(&m.id);
        }
    }
    if keep.len() == all.len() {
        return Plan::default();
    }

    let mut checked: BTreeMap<String, Health> = BTreeMap::new();
    let mut good =
        |id: &str| *checked.entry(id.to_string()).or_insert_with(|| verify(id)) == Health::Good;
    let whole = |m: &&&Manifest| m.incomplete.is_empty() && m.tasks() > 0;
    match newest.iter().filter(whole).find(|m| good(&m.id)) {
        Some(m) => {
            keep.insert(&m.id);
        }
        // None that is known to be good: then none goes.
        None => keep.extend(newest.iter().filter(whole).map(|m| m.id.as_str())),
    }
    let mut days: BTreeMap<(i32, u32), Vec<&Manifest>> = BTreeMap::new();
    let mut months: BTreeMap<(i32, u32), Vec<&Manifest>> = BTreeMap::new();
    for m in newest.iter().filter(|m| m.reason == Reason::Auto) {
        let d = m.created.with_timezone(&tz).date_naive();
        days.entry((d.year(), d.ordinal())).or_default().push(m);
        months.entry((d.year(), d.month())).or_default().push(m);
    }
    let fixed = keep.clone();
    let periods = days
        .into_values()
        .rev()
        .take(DAYS)
        .chain(months.into_values().rev().take(MONTHS));
    for mut period in periods {
        // Newest first already; clean ones before marked ones.
        period.sort_by_key(|m| !clean(m));
        let losing = period.len() > 1 && period.iter().any(|m| !fixed.contains(m.id.as_str()));
        if !losing {
            keep.extend(period.iter().map(|m| m.id.as_str()));
            continue;
        }
        match period.iter().find(|m| good(&m.id)) {
            Some(m) => {
                keep.insert(&m.id);
            }
            None => keep.extend(period.iter().map(|m| m.id.as_str())),
        }
    }
    let mut remove: Vec<&Manifest> = all
        .iter()
        .filter(|m| !keep.contains(m.id.as_str()) && checked.get(&m.id) != Some(&Health::Unsure))
        .collect();
    remove.sort_by_key(|m| m.sequence);
    Plan {
        remove: remove.into_iter().map(|m| m.id.clone()).collect(),
        damaged: checked
            .into_iter()
            .filter(|(_, h)| *h == Health::Damaged)
            .map(|(id, _)| id)
            .collect(),
    }
}
