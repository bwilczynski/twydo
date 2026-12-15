//! Compares the old (2Do-format, legacy rules) and the new (converted, new-format rules)
//! semantics of an account: scheduled deliveries, the digest, repeat projections, Today and
//! Next 3 Days membership and families (design section 11, step 4). Every difference is either
//! allowed by a closed list of reasons, each verified from the values, or unexpected.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;

use super::classify::{Class, Classified};
use super::convert::{Change, ConvertedTask, describe};
use super::snapshot::SourceSnapshot;
use super::{ImportError, ResourceKey};
use crate::compat::Matrix;
use crate::config::{Config, StorageFormat, WriteMode};
use crate::edit::Op;
use crate::ical::value::{IcalDateTime, Resolved};
use crate::ical::{self, Calendar};
use crate::legacy::{self, End, RRule, Trigger};
use crate::model::{Status, Task};
use crate::own;
use crate::recur::{self, Basis, Dates};
use crate::remind::{self, Cause, Settings, Timed, timed_in};
use crate::store::journal::Write;
use crate::store::plan::{Policy, plan as plan_op};
use crate::vdir::LoadReport;
use crate::views::{Expansion, Snapshot, View, build_view, compare_items};

/// What a difference is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Field {
    /// A scheduled reminder instant.
    Delivery,
    /// Membership of the morning digest.
    Digest,
    /// A repeat projection: the completion `step` (1 to 3) and what differs.
    Projection {
        step: u8,
        what: &'static str,
    },
    Today,
    Next3,
    Parent,
    Order,
    /// The current start of a converted task against its legacy start.
    Start,
}

/// The closed list of reasons a difference is expected (design section 11, step 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Allowed {
    /// A checklist item lost its dates and alerts.
    ItemDates,
    /// A start that was dropped.
    DroppedStart,
    /// A task on day 29 to 31 or 29 February returns to that day.
    DayReturns,
    /// The start moves by the calendar step of the due, not by its elapsed days.
    StartStep,
    /// An overdue or due-today task with a future start is in Today.
    FutureStart,
    /// A grandchild became a child of the top task.
    Flattened,
    /// A monthly task already drifted to the 28th: listed, nothing changed.
    Drifted28,
    /// A zero-offset automatic alarm the due still delivers.
    AutoAlarm,
    /// A dated subtask of a repeating parent moved by the parent's calendar step.
    MemberStep,
    /// A timed start beside a date-only due lost its time of day (design section 4).
    StartTimeDropped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    pub key: ResourceKey,
    pub uid: String,
    pub field: Field,
    pub old: String,
    pub new: String,
    /// The reason it is expected, `None` when nothing explains it.
    pub allowed: Option<Allowed>,
}

/// A check that could not run, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotRun {
    pub key: ResourceKey,
    pub check: String,
    pub why: String,
    /// Set when a check of a converted task could not run although the old rules could (or the
    /// reverse): the import cannot be trusted until it is explained. Informational otherwise:
    /// both sides refused, the dates-only fallback, or a read-only resource.
    pub blocking: bool,
}

/// The resource of every task of the legacy snapshot, by UID.
pub fn keys_of(c: &Classified) -> BTreeMap<String, ResourceKey> {
    c.task_of
        .iter()
        .map(|(k, &i)| (c.legacy.tasks[i].uid.clone(), k.clone()))
        .collect()
}

/// The new-format snapshot of the account as the import would write it: converted bytes for a
/// converted resource, the source bytes for a read-only one, nothing for a quarantined one.
/// Staged and read back from `scratch` (only written under it), keyed by the old collection
/// ids.
pub fn new_snapshot(
    c: &Classified,
    converted: &[ConvertedTask],
    snap: &SourceSnapshot,
    dir: &Path,
    cfg: &Config,
    scratch: &Path,
) -> Result<Snapshot, ImportError> {
    let by_key: BTreeMap<&ResourceKey, &ConvertedTask> =
        converted.iter().map(|t| (&t.key, t)).collect();
    let mut bodies: BTreeMap<ResourceKey, Vec<u8>> = BTreeMap::new();
    for (key, class) in &c.classes {
        match class {
            Class::Converted => {
                let t = by_key
                    .get(key)
                    .ok_or_else(|| ImportError::Refused(format!("{key}: not converted")))?;
                bodies.insert(key.clone(), t.bytes.clone());
            }
            Class::ReadOnly(_) => {
                bodies.insert(key.clone(), snap.body(dir, key)?);
            }
            Class::Quarantined(_) => {}
        }
    }
    // A directory of this call's own, created exclusively under `scratch`, and only it removed.
    let stage = Staging::create(scratch)?;
    snap.stage(dir, stage.path(), |k| bodies.get(k).cloned())?;
    let mut cfg = cfg.clone();
    cfg.storage.format = StorageFormat::New;
    let report = crate::vdir::load_as(stage.path(), StorageFormat::New, cfg.tz())?;
    Ok(Snapshot::new(report, cfg))
}

/// A staging directory made for one call and removed when it is dropped.
struct Staging(std::path::PathBuf);

impl Staging {
    fn create(scratch: &Path) -> std::io::Result<Staging> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        std::fs::create_dir_all(scratch)?;
        loop {
            let name = format!(
                "import-stage-{}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
                Utc::now().timestamp_nanos_opt().unwrap_or_default()
            );
            let dir = scratch.join(name);
            match std::fs::create_dir(&dir) {
                Ok(()) => return Ok(Staging(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ---------- small helpers ----------

/// The date of a value in its own frame (no zone conversion).
fn own_date(v: &IcalDateTime) -> NaiveDate {
    match v {
        IcalDateTime::Date(d) => *d,
        IcalDateTime::Floating(n) => n.date(),
        IcalDateTime::Utc(t) => t.date_naive(),
        IcalDateTime::Zoned { local, .. } => local.date(),
    }
}

fn time_of(v: &IcalDateTime) -> Option<NaiveTime> {
    match v {
        IcalDateTime::Date(_) => None,
        IcalDateTime::Floating(n) => Some(n.time()),
        IcalDateTime::Utc(t) => Some(t.time()),
        IcalDateTime::Zoned { local, .. } => Some(local.time()),
    }
}

fn local_at(date: NaiveDate, hour: u32, tz: Tz) -> DateTime<Tz> {
    let naive = date.and_hms_opt(hour, 0, 0).expect("a valid hour");
    tz.from_local_datetime(&naive)
        .earliest()
        .or_else(|| {
            tz.from_local_datetime(&(naive + Duration::hours(1)))
                .earliest()
        })
        .unwrap_or_else(|| tz.from_utc_datetime(&naive))
}

fn resolved(v: &Option<IcalDateTime>, tz: Tz) -> Option<Resolved> {
    v.as_ref().map(|v| v.resolve(tz).0)
}

fn same(a: &Option<IcalDateTime>, b: &Option<IcalDateTime>, tz: Tz) -> bool {
    resolved(a, tz) == resolved(b, tz)
}

fn show(v: &Option<IcalDateTime>) -> String {
    v.as_ref().map_or_else(|| "none".to_string(), describe)
}

fn when(t: DateTime<Utc>, tz: Tz) -> String {
    t.with_timezone(&tz).to_rfc3339()
}

fn causes_text(t: &Timed) -> String {
    t.causes
        .iter()
        .map(|c| match c {
            Cause::Due => "due".to_string(),
            Cause::Alert { index } => format!("alert {index}"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn timed_text(t: &Timed, tz: Tz) -> String {
    format!("{} ({})", when(t.at, tz), causes_text(t))
}

/// Whether the cause sets agree in shape: a due, and a number of alerts.
fn shape(t: &Timed) -> (bool, usize) {
    (
        t.causes.contains(&Cause::Due),
        t.causes
            .iter()
            .filter(|c| matches!(c, Cause::Alert { .. }))
            .count(),
    )
}

/// The completion instant of a task: noon of the local day its date falls on.
fn completion(date: NaiveDate, tz: Tz) -> DateTime<Utc> {
    local_at(date, 12, tz).with_timezone(&Utc)
}

fn read_old(cal: &Calendar, t: &Task) -> Option<Task> {
    crate::legacy::tasks_from_calendar(cal, &t.collection, &t.path)
        .into_iter()
        .next()
}

// ---------- the comparison ----------

/// A view difference: the UID, 0 for Today and 1 for Next 3 Days, whether it is the old side
/// that has the task, and the reason it is allowed.
type ViewKey = (String, u8, bool, Option<Allowed>);

struct Cx<'a> {
    old: &'a Snapshot,
    new: &'a Snapshot,
    /// The changes of each converted task, by UID.
    changes: HashMap<&'a str, &'a [Change]>,
    keys: &'a BTreeMap<String, ResourceKey>,
    now: DateTime<Utc>,
    s: &'a Settings,
    tz: Tz,
    diffs: Vec<Difference>,
    not_run: Vec<NotRun>,
    /// The old account with only one allowed change applied to one task, by task and reason.
    counterfactual: RefCell<BTreeMap<(String, Allowed), Option<Snapshot>>>,
}

/// What a checklist item's removal has to explain.
#[derive(Clone, Copy)]
enum Need<'x> {
    /// A delivery with these causes.
    Causes(&'x [Cause]),
    Start,
    /// Any of its dates (digest membership, views).
    Dates,
}

/// Compares what the old and the new snapshot say, over the windows of design call 9.
/// `keys` names the resource of each UID; a UID of `old` that is not in `converted` is
/// read-only (deliveries and digest only).
pub fn compare(
    old: &Snapshot,
    new: &Snapshot,
    converted: &[ConvertedTask],
    keys: &BTreeMap<String, ResourceKey>,
    now: DateTime<Utc>,
    s: &Settings,
) -> (Vec<Difference>, Vec<NotRun>) {
    let mut cx = Cx {
        old,
        new,
        changes: converted
            .iter()
            .map(|t| (t.uid.as_str(), t.changes.as_slice()))
            .collect(),
        keys,
        now,
        s,
        tz: s.tz,
        diffs: Vec::new(),
        not_run: Vec::new(),
        counterfactual: RefCell::new(BTreeMap::new()),
    };
    cx.deliveries();
    cx.digest();
    cx.read_only_not_run();
    cx.views();
    cx.families();
    cx.projections();
    cx.drifted28();
    cx.starts();
    (cx.diffs, cx.not_run)
}

impl<'a> Cx<'a> {
    fn key(&self, uid: &str) -> ResourceKey {
        debug_assert!(self.keys.contains_key(uid), "no resource key for {uid}");
        self.keys.get(uid).cloned().unwrap_or(ResourceKey {
            collection: String::new(),
            href: String::new(),
        })
    }

    fn ch(&self, uid: &str) -> &'a [Change] {
        self.changes.get(uid).copied().unwrap_or(&[])
    }

    fn converted(&self, uid: &str) -> bool {
        self.changes.contains_key(uid)
    }

    fn push(
        &mut self,
        uid: &str,
        field: Field,
        old: String,
        new: String,
        allowed: Option<Allowed>,
    ) {
        let key = self.key(uid);
        self.diffs.push(Difference {
            key,
            uid: uid.to_string(),
            field,
            old,
            new,
            allowed,
        });
    }

    fn old_task(&self, uid: &str) -> Option<&'a Task> {
        self.old.find(uid).map(|i| &self.old.tasks[i])
    }

    fn new_task(&self, uid: &str) -> Option<&'a Task> {
        self.new.find(uid).map(|i| &self.new.tasks[i])
    }

    fn uids(&self) -> BTreeSet<String> {
        self.old
            .tasks
            .iter()
            .chain(self.new.tasks.iter())
            .map(|t| t.uid.clone())
            .collect()
    }

    /// Whether the old task is a checklist item whose dates and alerts conversion removed, the
    /// new task has none of them left, and what `need` names derives from a removed value.
    fn item_removed(&self, uid: &str, old: &Task, new: &Task, need: Need<'_>) -> bool {
        let Some(i) = self.old.find(uid) else {
            return false;
        };
        if !self.old.is_item(i)
            || new.due.is_some()
            || new.start.is_some()
            || !new.alarms.is_empty()
        {
            return false;
        }
        let tz = self.tz;
        let anchors = deliveries(old, tz, StorageFormat::Legacy);
        self.ch(uid).iter().any(|c| match c {
            Change::ItemDatesRemoved { due, start, alerts } => {
                let due_hit = due.is_some() && old.due.as_ref().map(describe) == *due;
                let start_hit = start.is_some() && old.start.as_ref().map(describe) == *start;
                match need {
                    Need::Start => start_hit,
                    Need::Dates => due_hit || start_hit,
                    Need::Causes(causes) => causes.iter().all(|c| match c {
                        Cause::Due => due_hit,
                        Cause::Alert { index } => {
                            *index < alerts.len()
                                && match anchors
                                    .iter()
                                    .find(|d| d.index == Some(*index))
                                    .and_then(|d| d.anchor)
                                {
                                    Some(Anchor::Due) => due_hit,
                                    Some(Anchor::Start) => start_hit,
                                    None => true,
                                }
                        }
                    }),
                }
            }
            _ => false,
        })
    }

    /// Whether the old task is a checklist item that lost its dates and alerts.
    fn item_cleared(&self, uid: &str) -> bool {
        self.old.find(uid).is_some_and(|i| self.old.is_item(i))
            && self
                .ch(uid)
                .iter()
                .any(|c| matches!(c, Change::ItemDatesRemoved { .. }))
    }

    /// A dropped start (not 2Do's copy of the due) that the old task really had, at or after
    /// its due (checked from the values, not from the recorded text alone).
    fn start_dropped(&self, uid: &str, old: &Task, new: &Task) -> bool {
        let tz = self.tz;
        new.start.is_none()
            && self.ch(uid).iter().any(|c| match c {
                Change::StartDropped { was } => {
                    !was.is_empty()
                        && old.start.as_ref().map(describe).as_deref() == Some(was)
                        && match (&old.start, &old.due) {
                            (Some(s), Some(d)) => not_before(s, d, tz),
                            _ => false,
                        }
                }
                _ => false,
            })
    }

    // ---------- deliveries ----------

    fn timed_window(&self, snap: &Snapshot, uid: &str) -> Vec<Timed> {
        let from = self.now - self.s.catch_up;
        let to = self.now + Duration::days(730);
        match snap.find(uid) {
            Some(i) if remind::eligible(snap, i) => {
                timed_in(&snap.tasks[i], self.tz, snap.storage_format())
                    .into_iter()
                    .filter(|t| t.at >= from && t.at <= to)
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    fn deliveries(&mut self) {
        for uid in self.uids() {
            let old = self.timed_window(self.old, &uid);
            let new = self.timed_window(self.new, &uid);
            let mut merged: BTreeMap<DateTime<Utc>, (Option<&Timed>, Option<&Timed>)> =
                BTreeMap::new();
            for t in &old {
                merged.entry(t.at).or_default().0 = Some(t);
            }
            for t in &new {
                merged.entry(t.at).or_default().1 = Some(t);
            }
            for (_, (o, n)) in merged {
                let tz = self.tz;
                match (o, n) {
                    (Some(o), None) => {
                        let allowed = self.old_delivery_allowed(&uid, Need::Causes(&o.causes));
                        self.push(
                            &uid,
                            Field::Delivery,
                            timed_text(o, tz),
                            "none".into(),
                            allowed,
                        );
                    }
                    (None, Some(n)) => self.push(
                        &uid,
                        Field::Delivery,
                        "none".into(),
                        timed_text(n, tz),
                        None,
                    ),
                    (Some(o), Some(n)) if shape(o) != shape(n) => {
                        let allowed = self.auto_alarm_allowed(&uid, o, n);
                        self.push(
                            &uid,
                            Field::Delivery,
                            timed_text(o, tz),
                            timed_text(n, tz),
                            allowed,
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    /// A missing delivery of a checklist item whose dates or alerts were removed.
    fn old_delivery_allowed(&self, uid: &str, need: Need<'_>) -> Option<Allowed> {
        let (old, new) = (self.old_task(uid)?, self.new_task(uid)?);
        self.item_removed(uid, old, new, need)
            .then_some(Allowed::ItemDates)
    }

    /// Fewer alerts at an instant the due still delivers, by exactly the zero-offset automatic
    /// alarms that were removed.
    fn auto_alarm_allowed(&self, uid: &str, old: &Timed, new: &Timed) -> Option<Allowed> {
        let removed: BTreeSet<usize> = self
            .ch(uid)
            .iter()
            .filter_map(|c| match c {
                Change::AutoAlarmRemoved { index } => Some(*index),
                _ => None,
            })
            .collect();
        let gone = old
            .causes
            .iter()
            .filter(|c| matches!(c, Cause::Alert { index } if removed.contains(index)))
            .count();
        let (old_due, old_alerts) = shape(old);
        let (new_due, new_alerts) = shape(new);
        (gone > 0 && new_due && old_due && new_alerts + gone == old_alerts)
            .then_some(Allowed::AutoAlarm)
    }

    // ---------- digest ----------

    fn digest(&mut self) {
        let tz = self.tz;
        let first = (self.now - self.s.catch_up).with_timezone(&tz).date_naive();
        let last = (self.now + Duration::days(730))
            .with_timezone(&tz)
            .date_naive();
        let mut old_only: BTreeMap<String, Vec<NaiveDate>> = BTreeMap::new();
        let mut new_only: BTreeMap<String, Vec<NaiveDate>> = BTreeMap::new();
        let mut day = first;
        while day <= last {
            let o: HashSet<String> = remind::digest_members(self.old, day, tz)
                .into_iter()
                .collect();
            let n: HashSet<String> = remind::digest_members(self.new, day, tz)
                .into_iter()
                .collect();
            for u in o.difference(&n) {
                old_only.entry(u.clone()).or_default().push(day);
            }
            for u in n.difference(&o) {
                new_only.entry(u.clone()).or_default().push(day);
            }
            day = day.succ_opt().expect("a date");
        }
        let text = |days: &[NaiveDate]| {
            format!(
                "in the digest on {} days from {}",
                days.len(),
                days[0].format("%Y-%m-%d")
            )
        };
        for (uid, days) in old_only {
            let allowed = self.old_delivery_allowed(&uid, Need::Dates);
            self.push(&uid, Field::Digest, text(&days), "none".into(), allowed);
        }
        for (uid, days) in new_only {
            self.push(&uid, Field::Digest, "none".into(), text(&days), None);
        }
    }

    fn read_only_not_run(&mut self) {
        let uids: Vec<String> = self
            .keys
            .keys()
            .filter(|u| !self.converted(u))
            .cloned()
            .collect();
        for uid in uids {
            self.not_run.push(NotRun {
                key: self.key(&uid),
                check: "projections, Today, Next 3 Days and families".into(),
                why: "read-only: not converted".into(),
                blocking: false,
            });
        }
    }

    // ---------- views ----------

    fn view_members(snap: &Snapshot, view: &View, at: DateTime<Tz>) -> HashSet<String> {
        let exp: Expansion = snap.tasks.iter().map(|t| t.uid.clone()).collect();
        build_view(snap, view, at, &exp)
            .groups
            .iter()
            .flat_map(|(_, rows)| rows.iter())
            .map(|r| snap.tasks[r.task].uid.clone())
            .collect()
    }

    fn sample_instants(&self) -> BTreeSet<DateTime<Utc>> {
        let tz = self.tz;
        let today = self.now.with_timezone(&tz).date_naive();
        let end = self.now + Duration::days(60);
        let mut out = BTreeSet::new();
        for d in 0..60 {
            let day = today + Duration::days(d);
            for h in [0, 12] {
                out.insert(local_at(day, h, tz).with_timezone(&Utc));
            }
        }
        for snap in [self.old, self.new] {
            for t in &snap.tasks {
                for v in [&t.due, &t.start].into_iter().flatten() {
                    if matches!(v, IcalDateTime::Date(_)) {
                        continue;
                    }
                    let at = remind::instant(v, tz);
                    if at >= self.now && at <= end {
                        out.insert(at);
                        out.insert(at - Duration::seconds(1));
                    }
                }
            }
        }
        out
    }

    fn views(&mut self) {
        let tz = self.tz;
        let samples = self.sample_instants();
        let mut found: BTreeMap<ViewKey, Vec<DateTime<Utc>>> = BTreeMap::new();
        for at in samples {
            let local = at.with_timezone(&tz);
            for (n, view) in [View::Today, View::Next3Days].iter().enumerate() {
                let o = Self::view_members(self.old, view, local);
                let nw = Self::view_members(self.new, view, local);
                for uid in o.symmetric_difference(&nw) {
                    if !self.converted(uid) {
                        continue;
                    }
                    let old_only = o.contains(uid);
                    let allowed = self.view_allowed(uid, view, old_only, local);
                    found
                        .entry((uid.clone(), n as u8, old_only, allowed))
                        .or_default()
                        .push(at);
                }
            }
        }
        for ((uid, n, old_only, allowed), at) in found {
            let (field, name) = if n == 0 {
                (Field::Today, "Today")
            } else {
                (Field::Next3, "Next 3 Days")
            };
            let inn = format!("in {name} at {} ({} samples)", when(at[0], tz), at.len());
            let out = format!("not in {name}");
            let (old, new) = if old_only { (inn, out) } else { (out, inn) };
            self.push(&uid, field, old, new, allowed);
        }
    }

    /// Whether an allowed change explains a view difference: it is recorded and verified from
    /// the values, and the old account with only that change applied shows the task exactly as
    /// the new account does at the sample (so the direction agrees too).
    fn view_allowed(
        &self,
        uid: &str,
        view: &View,
        old_only: bool,
        at: DateTime<Tz>,
    ) -> Option<Allowed> {
        let (old, new) = (self.old_task(uid)?, self.new_task(uid)?);
        let explains =
            |reason: Allowed| self.counterfactual_member(uid, reason, view, at) == Some(!old_only);
        if self.item_removed(uid, old, new, Need::Dates) && explains(Allowed::ItemDates) {
            return Some(Allowed::ItemDates);
        }
        if self.start_dropped(uid, old, new) && explains(Allowed::DroppedStart) {
            return Some(Allowed::DroppedStart);
        }
        if self.start_difference_allowed(uid, old, new) == Some(Allowed::StartTimeDropped)
            && explains(Allowed::StartTimeDropped)
        {
            return Some(Allowed::StartTimeDropped);
        }
        if matches!(view, View::Today) && !old_only && self.future_start_in_today(uid, new, at) {
            return Some(Allowed::FutureStart);
        }
        None
    }

    /// Whether the task is in `view` at `at` in the old account with only `reason` applied.
    fn counterfactual_member(
        &self,
        uid: &str,
        reason: Allowed,
        view: &View,
        at: DateTime<Tz>,
    ) -> Option<bool> {
        let mut cache = self.counterfactual.borrow_mut();
        let snap = cache
            .entry((uid.to_string(), reason))
            .or_insert_with(|| self.counterfactual_snapshot(uid, reason))
            .as_ref()?;
        Some(Self::view_members(snap, view, at).contains(uid))
    }

    fn counterfactual_snapshot(&self, uid: &str, reason: Allowed) -> Option<Snapshot> {
        let new = self.new_task(uid)?;
        let mut tasks = self.old.tasks.clone();
        let t = tasks.iter_mut().find(|t| t.uid == uid)?;
        match reason {
            Allowed::ItemDates => {
                t.due = None;
                t.start = None;
                t.alarms.clear();
            }
            Allowed::DroppedStart => t.start = None,
            Allowed::StartTimeDropped => t.start = new.start.clone(),
            _ => return None,
        }
        let report = LoadReport {
            collections: self.old.collections.clone(),
            tasks,
            errors: self.old.errors.clone(),
            sources: self.old.sources().clone(),
            format: StorageFormat::Legacy,
            tz: self.old.tz(),
        };
        Some(legacy::snapshot(report, self.old.config.clone()))
    }

    /// The call 5 predicate: at the sample the task is open, eligible, overdue or due today,
    /// and its start is still ahead.
    fn future_start_in_today(&self, uid: &str, new: &Task, at: DateTime<Tz>) -> bool {
        let Some(j) = self.new.find(uid) else {
            return false;
        };
        if new.status != Status::Open || !remind::eligible(self.new, j) {
            return false;
        }
        let tz = self.tz;
        let today = at.date_naive();
        let due_ok = match resolved(&new.due, tz) {
            Some(Resolved::Date(d)) => d <= today,
            Some(Resolved::Instant(t)) => t.date_naive() <= today,
            None => false,
        };
        let start_ahead = match resolved(&new.start, tz) {
            Some(Resolved::Date(d)) => d > today,
            Some(Resolved::Instant(t)) => t > at,
            None => false,
        };
        due_ok && start_ahead
    }

    // ---------- families ----------

    fn sorted_children(snap: &Snapshot, tz: Tz, idx: usize) -> Vec<String> {
        let mut kids: Vec<usize> = snap.children(idx).to_vec();
        kids.sort_by(|&a, &b| compare_items(snap, tz, a, b));
        kids.into_iter()
            .map(|k| snap.tasks[k].uid.clone())
            .collect()
    }

    fn families(&mut self) {
        let tz = self.tz;
        let mut uids: Vec<&str> = self.changes.keys().copied().collect();
        uids.sort_unstable();
        for uid in uids {
            let (Some(i), Some(j)) = (self.old.find(uid), self.new.find(uid)) else {
                continue;
            };
            let parent_of = |s: &Snapshot, k: usize| s.parent(k).map(|p| s.tasks[p].uid.clone());
            let (op, np) = (parent_of(self.old, i), parent_of(self.new, j));
            if op != np {
                let allowed = self.flattened(uid, i, op.as_deref(), np.as_deref());
                self.push(
                    uid,
                    Field::Parent,
                    op.unwrap_or_else(|| "none".into()),
                    np.unwrap_or_else(|| "none".into()),
                    allowed,
                );
            }
            // Order: the children the task has on both sides, as a whole. The legacy order is
            // the direct children, then the deeper ones level by level (call 12: flattened
            // grandchildren after the direct children, middle parents and their children in
            // legacy order); the new order is what the new reader displays.
            let expected = Self::flat_order(self.old, tz, i);
            let actual = Self::sorted_children(self.new, tz, j);
            let common = |a: &[String], b: &[String]| -> Vec<String> {
                a.iter().filter(|u| b.contains(u)).cloned().collect()
            };
            let (co, cn) = (common(&expected, &actual), common(&actual, &expected));
            if co != cn {
                self.push(uid, Field::Order, co.join(", "), cn.join(", "), None);
            }
        }
    }

    /// The descendants of `idx` in display order: its children, then each level below in the
    /// order of the level above.
    fn flat_order(snap: &Snapshot, tz: Tz, idx: usize) -> Vec<String> {
        let mut out = Vec::new();
        let mut level = vec![idx];
        for _ in 0..64 {
            let mut next: Vec<usize> = Vec::new();
            for &p in &level {
                let mut kids: Vec<usize> = snap.children(p).to_vec();
                kids.sort_by(|&a, &b| compare_items(snap, tz, a, b));
                next.extend(kids);
            }
            if next.is_empty() {
                break;
            }
            out.extend(next.iter().map(|&k| snap.tasks[k].uid.clone()));
            level = next;
        }
        out
    }

    fn flattened(
        &self,
        uid: &str,
        i: usize,
        old_parent: Option<&str>,
        new_parent: Option<&str>,
    ) -> Option<Allowed> {
        let was = self.ch(uid).iter().find_map(|c| match c {
            Change::Flattened { was } => Some(was.as_str()),
            _ => None,
        })?;
        if old_parent != Some(was) {
            return None;
        }
        let mut top = self.old.parent(i)?;
        for _ in 0..64 {
            match self.old.parent(top) {
                Some(p) => top = p,
                None => break,
            }
        }
        (new_parent == Some(self.old.tasks[top].uid.as_str())).then_some(Allowed::Flattened)
    }

    fn drifted28(&mut self) {
        let mut uids: Vec<&str> = self.changes.keys().copied().collect();
        uids.sort_unstable();
        for uid in uids {
            if self.ch(uid).contains(&Change::Drifted28) {
                self.push(
                    uid,
                    Field::Projection {
                        step: 0,
                        what: "monthly day",
                    },
                    "drifted to the 28th".into(),
                    "kept on the 28th".into(),
                    Some(Allowed::Drifted28),
                );
            }
        }
    }

    // ---------- starts ----------

    /// Every converted task keeps its start: the same instant (or date) as the legacy reading,
    /// or a recorded drop, or the recorded loss of a time beside a date-only due.
    fn starts(&mut self) {
        let mut uids: Vec<&str> = self.changes.keys().copied().collect();
        uids.sort_unstable();
        for uid in uids {
            let (Some(old), Some(new)) = (self.old_task(uid), self.new_task(uid)) else {
                continue;
            };
            let kept = match (&old.start, &new.start) {
                (None, None) => true,
                (Some(o), Some(n)) => self.start_kept(o, n),
                _ => false,
            };
            if kept {
                continue;
            }
            let allowed = self.start_difference_allowed(uid, old, new);
            self.push(
                uid,
                Field::Start,
                show(&old.start),
                show(&new.start),
                allowed,
            );
        }
    }

    /// The same instant, the same date, or a date start written at midnight in a timed form.
    fn start_kept(&self, old: &IcalDateTime, new: &IcalDateTime) -> bool {
        match (old, new) {
            (IcalDateTime::Date(d), n) if !matches!(n, IcalDateTime::Date(_)) => {
                own_date(n) == *d && time_of(n) == Some(NaiveTime::MIN)
            }
            _ => same(&Some(old.clone()), &Some(new.clone()), self.tz),
        }
    }

    fn start_difference_allowed(&self, uid: &str, old: &Task, new: &Task) -> Option<Allowed> {
        if self.item_removed(uid, old, new, Need::Start) {
            return Some(Allowed::ItemDates);
        }
        if self.start_dropped(uid, old, new) {
            return Some(Allowed::DroppedStart);
        }
        let (os, od, ns) = (old.start.as_ref()?, old.due.as_ref()?, new.start.as_ref()?);
        let recorded = self
            .ch(uid)
            .iter()
            .any(|c| matches!(c, Change::StartWritten(_)));
        (recorded
            && matches!(od, IcalDateTime::Date(_))
            && !matches!(os, IcalDateTime::Date(_))
            && *ns == IcalDateTime::Date(own_date(os)))
        .then_some(Allowed::StartTimeDropped)
    }

    // ---------- projections ----------

    fn projections(&mut self) {
        let mut uids: Vec<&str> = self.changes.keys().copied().collect();
        uids.sort_unstable();
        for uid in uids {
            let (Some(ot), Some(nt)) = (self.old_task(uid), self.new_task(uid)) else {
                continue;
            };
            let rule_ok = |t: &Task| {
                t.rrule
                    .as_deref()
                    .is_some_and(|r| recur::parse_strict(r).is_ok())
            };
            if ot.rrule.is_some() != nt.rrule.is_some() || (ot.rrule.is_some() && !rule_ok(nt)) {
                self.push(
                    uid,
                    Field::Projection {
                        step: 1,
                        what: "rule",
                    },
                    ot.rrule.clone().unwrap_or_else(|| "none".into()),
                    nt.rrule.clone().unwrap_or_else(|| "none".into()),
                    None,
                );
                continue;
            }
            if ot.rrule.is_none() || ot.status != Status::Open {
                continue;
            }
            self.project(uid, ot, nt);
        }
    }

    /// A check that could not run and is only informational.
    fn not_run(&mut self, uid: &str, check: &str, why: impl std::fmt::Display) {
        self.push_not_run(uid, check, why, false);
    }

    /// A check of a converted task that could not run where the other side could: blocking.
    fn not_run_blocking(&mut self, uid: &str, check: &str, why: impl std::fmt::Display) {
        self.push_not_run(uid, check, why, true);
    }

    fn push_not_run(
        &mut self,
        uid: &str,
        check: &str,
        why: impl std::fmt::Display,
        blocking: bool,
    ) {
        let key = self.key(uid);
        self.not_run.push(NotRun {
            key,
            check: check.to_string(),
            why: why.to_string(),
            blocking,
        });
    }

    fn project(&mut self, uid: &str, ot0: &'a Task, nt0: &'a Task) {
        let tz = self.tz;
        let Some(old_src) = self.old.source(&ot0.path) else {
            self.not_run_blocking(uid, "projections", "no bytes loaded");
            return;
        };
        let Ok(ocal) = ical::parse(old_src) else {
            self.not_run_blocking(uid, "projections", "the resource does not parse");
            return;
        };
        let Some(vdir) = nt0.path.parent().and_then(Path::parent) else {
            self.not_run_blocking(uid, "projections", "no bytes loaded");
            return;
        };
        let mut world = World::of(self.new, vdir);
        let mut old_state = OldState::Cal(ocal, ot0.clone());
        let mut nt = nt0.clone();
        let mut noted = false;
        // The series end as it stands: the old live task is not tracked on the dates-only path.
        if let (Some(a), Some(b)) = (&ot0.rrule, &nt0.rrule)
            && let (Ok(a), Ok(b)) = (legacy::parse_rrule(a), recur::parse_strict(b))
            && let Some((x, y)) =
                self.end_difference(uid, &a.end, &b.end, nt0.due.as_ref().or(nt0.start.as_ref()))
        {
            self.push(
                uid,
                Field::Projection {
                    step: 1,
                    what: "ending",
                },
                x,
                y,
                None,
            );
        }
        self.last_occurrence(uid, ot0, nt0);
        for step in 1..=3u8 {
            // New side: the production completion of the live task, `None` when the series
            // ends, or why the new rules cannot say.
            let nwhen = nt
                .due
                .as_ref()
                .or(nt.start.as_ref())
                .map(|v| completion(local_day(v, tz), tz));
            let nres: Result<NewStep, String> = match nwhen {
                None => Err("the converted task has no date".to_string()),
                Some(w) => self.complete_new(&world, uid, w),
            };
            // Old side.
            let ot = old_state.task().clone();
            let mut note = None;
            let mut legacy_refusal = None;
            let ores: Result<Option<OldState>, String> = match ot
                .due
                .as_ref()
                .or(ot.start.as_ref())
                .map(|v| local_day(v, tz))
            {
                None => Err("the task has no date".to_string()),
                Some(oday) => {
                    let owhen = completion(oday, tz);
                    match &old_state {
                        OldState::Cal(cal, t) => {
                            match legacy::complete_recurring(
                                cal,
                                owhen,
                                oday,
                                "import-compare-copy",
                            ) {
                                Ok((live, Some(_))) => match read_old(&live, t) {
                                    Some(n) => Ok(Some(OldState::Cal(live, n))),
                                    None => Err("the old live task does not read back".to_string()),
                                },
                                Ok((_, None)) => Ok(None),
                                Err(e) => {
                                    note = Some(e.to_string());
                                    legacy_refusal = note.clone();
                                    by_date(t, None, oday)
                                }
                            }
                        }
                        OldState::Dates(t, rule) => by_date(t, Some(rule), oday),
                    }
                }
            };
            if let Some(why) = note
                && !noted
            {
                noted = true;
                self.not_run(uid, "projections by date only", why);
            }
            let (ores, nres) = match (ores, nres) {
                (Ok(o), Ok(n)) => (o, n),
                (Err(o), Err(n)) => {
                    // Call 14: nothing to compare when both sides refuse.
                    self.not_run(uid, "projections", format!("both refuse: {o}; {n}"));
                    return;
                }
                (Ok(_), Err(n)) => {
                    self.not_run_blocking(uid, "projections", n);
                    return;
                }
                (Err(o), Ok(_)) => {
                    // Only the legacy completion's own refusal of a start-only repeat (the
                    // anchor it never verified) is listed; any other one-sided refusal blocks.
                    let anchor = legacy_refusal.as_deref().is_some_and(|r| {
                        r.contains("completing a repeat without a due date is not verified")
                    }) && ot.due.is_none()
                        && ot.start.is_some();
                    if anchor {
                        self.not_run(
                            uid,
                            "projections",
                            format!("only the old rules refuse (unsupported anchor): {o}"),
                        );
                    } else {
                        self.not_run_blocking(
                            uid,
                            "projections",
                            format!("the old rules refuse: {o}"),
                        );
                    }
                    return;
                }
            };
            let ending = |s: &mut Self, old: &str, new: &str| {
                s.push(
                    uid,
                    Field::Projection {
                        step,
                        what: "ending",
                    },
                    old.into(),
                    new.into(),
                    None,
                );
            };
            match (ores, nres.live) {
                (None, None) => return,
                (Some(_), None) => {
                    ending(self, "the series continues", "the series ends");
                    return;
                }
                (None, Some(_)) => {
                    ending(self, "the series ends", "the series continues");
                    return;
                }
                (Some(o), Some(n)) => {
                    let dates_only = matches!(o, OldState::Dates(..));
                    self.compare_step(uid, step, ot0, o.task(), &n, dates_only);
                    self.members(uid, step, ot0, &n, &nres.affected, &nres.world);
                    old_state = o;
                    world = nres.world;
                    nt = n;
                }
            }
        }
    }

    /// Completes the live task on the new side the way the application does: the production
    /// selection and admission of its family, then the production plan, laid over the loaded
    /// files. A refusal is the application's refusal.
    fn complete_new(
        &self,
        world: &World,
        uid: &str,
        when: DateTime<Utc>,
    ) -> Result<NewStep, String> {
        let op = Op::Complete {
            uid: uid.to_string(),
        };
        let fx =
            own::effects(&world.snap, &op, when).map_err(|e| format!("new rules refuse: {e}"))?;
        let affected: Vec<String> = fx
            .changed
            .iter()
            .skip(1)
            .map(|m| world.snap.tasks[m.idx].uid.clone())
            .collect();
        let policy = Policy {
            matrix: Matrix::embedded(),
            mode: WriteMode::Verified,
        };
        let prepared = plan_op(&world.snap, &op, policy, when)
            .map_err(|e| format!("new rules refuse: {e}"))?;
        let next = world.apply(&prepared.entry.writes);
        let live = match next.snap.find(uid).map(|i| &next.snap.tasks[i]) {
            None => return Err("the live task does not read back".to_string()),
            Some(t) if t.status == Status::Open => Some(t.clone()),
            Some(_) => None,
        };
        Ok(NewStep {
            live,
            affected,
            world: next,
        })
    }

    /// The legacy and the new last occurrence of the series, each walked to its end
    /// independently of the three projected steps: the same number of occurrences and, apart from
    /// the recorded day return, the same last date.
    fn last_occurrence(&mut self, uid: &str, ot: &Task, nt: &Task) {
        const CAP: usize = 20_000;
        let tz = self.tz;
        let (Some(a), Some(b)) = (&ot.rrule, &nt.rrule) else {
            return;
        };
        let (Ok(mut legacy_rule), Ok(mut rule)) = (legacy::parse_rrule(a), recur::parse_strict(b))
        else {
            return;
        };
        if matches!(legacy_rule.end, End::Never) || matches!(rule.end, End::Never) {
            return;
        }
        let (Some(first), Some(_)) = (
            ot.due.as_ref().or(ot.start.as_ref()),
            nt.due.as_ref().or(nt.start.as_ref()),
        ) else {
            return;
        };
        // Legacy: by date only (`next_due`), the count consumed on every advance.
        // After-done counts from the local day of the current value, as the projection does.
        let mut cur = first.clone();
        let (mut old_steps, mut old_done) = (0usize, false);
        let mut old_err: Option<String> = None;
        for _ in 0..CAP {
            let from = ot.from_completion.then(|| local_day(&cur, tz));
            match legacy::next_due(own_date(&cur), &legacy_rule, from) {
                Ok(Some(next)) => {
                    old_steps += 1;
                    cur = with_date(&cur, next);
                    legacy_rule = recur::decrement_count(&legacy_rule);
                }
                Ok(None) => {
                    old_done = true;
                    break;
                }
                Err(e) => {
                    old_err = Some(e.to_string());
                    break;
                }
            }
        }
        let old_last = own_date(&cur);
        // New: the production occurrence rule.
        let mut dates = Dates {
            due: nt.due.clone(),
            start: nt.start.clone(),
            start_day: nt.start_day,
        };
        let (mut new_steps, mut new_done) = (0usize, false);
        let mut new_err: Option<String> = None;
        for _ in 0..CAP {
            let anchor = dates.due.as_ref().or(dates.start.as_ref());
            let basis = match (nt.from_completion, anchor) {
                (true, Some(v)) => Basis::Completion(local_day(v, tz)),
                _ => Basis::Due,
            };
            match recur::occurrence(&dates, &rule, basis) {
                Ok(Some(next)) => {
                    new_steps += 1;
                    dates = next;
                    rule = recur::decrement_count(&rule);
                }
                Ok(None) => {
                    new_done = true;
                    break;
                }
                Err(e) => {
                    new_err = Some(e.to_string());
                    break;
                }
            }
        }
        match (&old_err, &new_err) {
            (None, None) => {}
            (Some(o), Some(n)) => {
                self.not_run(uid, "series ending", format!("both refuse: {o}; {n}"));
                return;
            }
            (o, n) => {
                let why = match (o, n) {
                    (Some(e), _) => format!("the old rules refuse: {e}"),
                    (_, Some(e)) => format!("new rules refuse: {}", e),
                    _ => unreachable!(),
                };
                self.not_run_blocking(uid, "series ending", why);
                return;
            }
        }
        if !(old_done && new_done) {
            self.not_run(
                uid,
                "series ending",
                "the series runs beyond the checked horizon",
            );
            return;
        }
        let new_last = dates
            .due
            .as_ref()
            .or(dates.start.as_ref())
            .map(own_date)
            .unwrap_or(old_last);
        let returned = self
            .ch(uid)
            .iter()
            .any(|c| matches!(c, Change::DayWritten { .. }))
            && (old_last.year(), old_last.month()) == (new_last.year(), new_last.month())
            && old_last < new_last;
        if old_steps != new_steps || (old_last != new_last && !returned) {
            self.push(
                uid,
                Field::Projection {
                    step: 0,
                    what: "ending",
                },
                format!("last occurrence {old_last} after {old_steps} advances"),
                format!("last occurrence {new_last} after {new_steps} advances"),
                None,
            );
        }
    }

    fn compare_step(
        &mut self,
        uid: &str,
        step: u8,
        ot0: &Task,
        ot: &Task,
        nt: &Task,
        dates_only: bool,
    ) {
        let tz = self.tz;
        let proj = |what| Field::Projection { step, what };
        // Due.
        let mut due_allowed = None;
        if !same(&ot.due, &nt.due, tz) {
            due_allowed = self.due_allowed(uid, ot, nt);
            self.push(uid, proj("due"), show(&ot.due), show(&nt.due), due_allowed);
        }
        // Start.
        let mut start_allowed = None;
        if !dates_only && !same(&ot.start, &nt.start, tz) {
            start_allowed = self.start_allowed(uid, ot0, ot, nt);
            self.push(
                uid,
                proj("start"),
                show(&ot.start),
                show(&nt.start),
                start_allowed,
            );
        }
        // Ending: the kind and value of the series end.
        if let (Some(a), Some(b)) = (&ot.rrule, &nt.rrule)
            && let (Ok(a), Ok(b)) = (legacy::parse_rrule(a), recur::parse_strict(b))
            && !dates_only
            && let Some((x, y)) =
                self.end_difference(uid, &a.end, &b.end, nt.due.as_ref().or(nt.start.as_ref()))
        {
            self.push(uid, proj("ending"), x, y, None);
        }
        // Reminders of the live task, matched by what they are and what they count from.
        self.compare_deliveries(uid, proj("delivery"), ot, nt, due_allowed, start_allowed);
    }

    /// Whether the delivery is an alert the conversion removed as a zero-offset automatic alarm.
    fn auto_alarm_removed(&self, uid: &str, d: &Del) -> bool {
        matches!(d.id, Id::Relative { seconds: 0, .. })
            && d.index.is_some_and(|i| {
                self.ch(uid)
                    .iter()
                    .any(|c| matches!(c, Change::AutoAlarmRemoved { index } if *index == i))
            })
    }

    /// The reminders of two states of one task, matched by identity (the due, an absolute
    /// instant, or a relative alert by its anchor and offset). A pair that differs is allowed
    /// only when its anchor's change is allowed and both instants are that anchor and the
    /// same offset; a reminder on one side only is never allowed.
    fn compare_deliveries(
        &mut self,
        uid: &str,
        field: Field,
        old: &Task,
        new: &Task,
        due_allowed: Option<Allowed>,
        start_allowed: Option<Allowed>,
    ) {
        let tz = self.tz;
        let mut groups: BTreeMap<Id, (Vec<Del>, Vec<Del>)> = BTreeMap::new();
        for d in deliveries(old, tz, StorageFormat::Legacy) {
            groups.entry(d.id.clone()).or_default().0.push(d);
        }
        for d in deliveries(new, tz, StorageFormat::New) {
            groups.entry(d.id.clone()).or_default().1.push(d);
        }
        let anchor_at = |t: &Task, a: Anchor| {
            let v = match a {
                Anchor::Due => &t.due,
                Anchor::Start => &t.start,
            };
            v.as_ref().map(|v| remind::instant(v, tz))
        };
        let due_at: BTreeSet<DateTime<Utc>> = deliveries(new, tz, StorageFormat::New)
            .into_iter()
            .filter(|d| d.id == Id::Due)
            .map(|d| d.at)
            .collect();
        for (_, (mut o, mut n)) in groups {
            o.sort_by_key(|d| d.at);
            n.sort_by_key(|d| d.at);
            for k in 0..o.len().max(n.len()) {
                match (o.get(k), n.get(k)) {
                    (Some(a), Some(b)) if a.at != b.at => {
                        let allowed = match a.anchor {
                            Some(anchor) => {
                                let ok = match anchor {
                                    Anchor::Due => due_allowed,
                                    Anchor::Start => start_allowed,
                                };
                                match (anchor_at(old, anchor), anchor_at(new, anchor)) {
                                    (Some(x), Some(y)) if x != y && (a.at - x) == (b.at - y) => ok,
                                    _ => None,
                                }
                            }
                            None => None,
                        };
                        self.push(uid, field.clone(), when(a.at, tz), when(b.at, tz), allowed);
                    }
                    // A zero-offset automatic alarm the due still delivers: listed once, with the
                    // delivery comparison itself.
                    (Some(a), None)
                        if self.auto_alarm_removed(uid, a) && due_at.contains(&a.at) => {}
                    (Some(a), None) => {
                        self.push(uid, field.clone(), when(a.at, tz), "none".into(), None)
                    }
                    (None, Some(b)) => {
                        self.push(uid, field.clone(), "none".into(), when(b.at, tz), None)
                    }
                    _ => {}
                }
            }
        }
    }

    /// How the two series ends differ, if they do. An `UNTIL` in another form passes only when
    /// the conversion recorded fitting it and it is the end of the old `UNTIL`'s day in the
    /// anchor's own frame (the zone offset of that day included).
    fn end_difference(
        &self,
        uid: &str,
        o: &End,
        n: &End,
        anchor: Option<&IcalDateTime>,
    ) -> Option<(String, String)> {
        let text = |e: &End| match e {
            End::Never => "no end".to_string(),
            End::Count(c) => format!("COUNT {c}"),
            End::Until(u) => format!("UNTIL {}", describe(u)),
        };
        let same_end = match (o, n) {
            (End::Never, End::Never) => true,
            (End::Count(x), End::Count(y)) => x == y,
            (End::Until(a), End::Until(b)) => {
                resolved(&Some(a.clone()), self.tz) == resolved(&Some(b.clone()), self.tz)
                    || (self.ch(uid).contains(&Change::UntilFitted)
                        && anchor.is_some_and(|f| {
                            let end = end_of_day_in(f, own_date(a));
                            resolved(&Some(end), self.tz) == resolved(&Some(b.clone()), self.tz)
                        }))
            }
            _ => false,
        };
        (!same_end).then(|| (text(o), text(n)))
    }

    /// The call 4 shape of a due that returns to its day: the new due is the rule's day in the
    /// month the old one was clamped in.
    fn due_allowed(&self, uid: &str, old: &Task, new: &Task) -> Option<Allowed> {
        let (a, b) = (own_date(old.due.as_ref()?), own_date(new.due.as_ref()?));
        if (a.year(), a.month()) != (b.year(), b.month())
            || a >= b
            || time_of(old.due.as_ref()?) != time_of(new.due.as_ref()?)
        {
            return None;
        }
        // The rule the conversion wrote: a clamp or last-day rule that selects the new day and
        // not the clamped one.
        let returns = |rule: &RRule| {
            let clamp = rule.by_month_day.contains(&-1) || !rule.by_set_pos.is_empty();
            clamp
                && recur::selects(rule, b).unwrap_or(false)
                && !recur::selects(rule, a).unwrap_or(true)
        };
        let actual = recur::parse_strict(new.rrule.as_deref()?).ok()?;
        let written = |r: &RRule| {
            (
                r.freq,
                r.interval,
                &r.by_day,
                &r.by_month_day,
                &r.by_month,
                &r.by_set_pos,
            ) == (
                actual.freq,
                actual.interval,
                &actual.by_day,
                &actual.by_month_day,
                &actual.by_month,
                &actual.by_set_pos,
            )
        };
        self.ch(uid)
            .iter()
            .any(|c| match c {
                Change::DayWritten { to, .. } => {
                    recur::parse_strict(to).is_ok_and(|r| written(&r) && returns(&r))
                }
                _ => false,
            })
            .then_some(Allowed::DayReturns)
    }

    fn start_allowed(&self, uid: &str, ot0: &Task, ot: &Task, nt: &Task) -> Option<Allowed> {
        if ot.start.is_some() && self.start_dropped(uid, ot0, nt) {
            return Some(Allowed::DroppedStart);
        }
        let (old_start, old_due) = (ot0.start.as_ref()?, ot0.due.as_ref()?);
        let (new_start, new_due) = (nt.start.as_ref()?, nt.due.as_ref()?);
        let freq = recur::parse_strict(nt.rrule.as_deref()?).ok()?.freq;
        let by = recur::step_between(old_due, new_due, freq);
        let expect = recur::shift(old_start, by, None).ok()?;
        // The whole value: date, time and, where conversion rewrote the frame, the instant.
        same_start(self.tz, &expect, new_start).then_some(Allowed::StartStep)
    }

    /// The subtasks after the parent's completion `step`: every member of the union of the
    /// old direct children and the members the new application selects (a flattened
    /// grandchild is one), each against its original legacy values. History copies are never
    /// compared as members.
    fn members(
        &mut self,
        uid: &str,
        step: u8,
        parent_old: &Task,
        parent_new: &Task,
        affected: &[String],
        world: &World,
    ) {
        let mut set: BTreeSet<String> = affected.iter().cloned().collect();
        if let Some(i) = self.old.find(uid) {
            for &k in self.old.children(i) {
                set.insert(self.old.tasks[k].uid.clone());
            }
        }
        for id in set {
            let (Some(old), Some(j)) = (self.old_task(&id), world.snap.find(&id)) else {
                continue;
            };
            let new = &world.snap.tasks[j];
            if new.copy_of.is_some() || !self.converted(&id) || self.item_cleared(&id) {
                continue;
            }
            self.compare_member(
                &id,
                step,
                old,
                new,
                affected.contains(&id),
                parent_old,
                parent_new,
            );
        }
    }

    /// A dated subtask after the parent's completion `step`. When the application selects it,
    /// its dates are expected to be the original ones moved by the calendar step between the
    /// parent's original and current dates (design sections 5 and 7), compared as whole values
    /// or instants; its reminders only when they count from a date that moved so.
    #[allow(clippy::too_many_arguments)]
    fn compare_member(
        &mut self,
        uid: &str,
        step: u8,
        old: &Task,
        new: &Task,
        selected: bool,
        parent_old: &Task,
        parent_new: &Task,
    ) {
        let tz = self.tz;
        let freq = parent_new
            .rrule
            .as_deref()
            .and_then(|r| recur::parse_strict(r).ok())
            .map(|r| r.freq);
        let by = match (
            parent_old.due.as_ref().or(parent_old.start.as_ref()),
            parent_new.due.as_ref().or(parent_new.start.as_ref()),
            freq,
        ) {
            (Some(a), Some(b), Some(f)) => Some(recur::step_between(a, b, f)),
            _ => None,
        };
        let follows = |was: &Option<IcalDateTime>, now: &Option<IcalDateTime>| -> bool {
            let (Some(was), Some(now), Some(by)) = (was.as_ref(), now.as_ref(), by) else {
                return false;
            };
            selected && recur::shift(was, by, None).is_ok_and(|v| same_start(tz, &v, now))
        };
        let mut oks = [None, None];
        for (n, (what, o, nw)) in [
            ("subtask due", &old.due, &new.due),
            ("subtask start", &old.start, &new.start),
        ]
        .into_iter()
        .enumerate()
        {
            if !same(o, nw, tz) {
                let allowed = follows(o, nw).then_some(Allowed::MemberStep);
                oks[n] = allowed;
                self.push(
                    uid,
                    Field::Projection { step, what },
                    show(o),
                    show(nw),
                    allowed,
                );
            }
        }
        self.compare_deliveries(
            uid,
            Field::Projection {
                step,
                what: "subtask delivery",
            },
            old,
            new,
            oks[0],
            oks[1],
        );
    }
}

/// What the production completion of the live task on the new side produced.
struct NewStep {
    /// The live task after it, `None` when the series ended in place.
    live: Option<Task>,
    /// The members the application selects for the completion.
    affected: Vec<String>,
    world: World,
}

/// The loaded new-format account, with the production plan's writes laid over it.
struct World {
    report: LoadReport,
    snap: Snapshot,
}

impl World {
    fn of(snap: &Snapshot, vdir: &Path) -> World {
        let report = LoadReport {
            collections: snap.collections.clone(),
            tasks: snap.tasks.clone(),
            errors: snap.errors.clone(),
            sources: snap.sources().clone(),
            format: StorageFormat::New,
            tz: snap.tz(),
        };
        World::build(report, snap.config.clone(), vdir)
    }

    fn build(report: LoadReport, mut cfg: Config, vdir: &Path) -> World {
        cfg.storage.format = StorageFormat::New;
        cfg.vdir = vdir.to_path_buf();
        World {
            snap: Snapshot::new(report.clone(), cfg),
            report,
        }
    }

    fn apply(&self, writes: &[Write]) -> World {
        let mut report = self.report.clone();
        report.overlay_writes(&self.snap.config.vdir, writes);
        World::build(report, self.snap.config.clone(), &self.snap.config.vdir)
    }
}

/// Whether `new` is `expect` as conversion may have rewritten it: the same value, or the
/// midnight instant of a date-only start written in a timed due's form.
fn same_start(tz: Tz, expect: &IcalDateTime, new: &IcalDateTime) -> bool {
    match (expect.resolve(tz).0, new.resolve(tz).0) {
        (Resolved::Date(d), Resolved::Instant(t)) => {
            t.date_naive() == d && t.time() == NaiveTime::MIN
        }
        (a, b) => a == b,
    }
}

/// The last second of `day` in the form of `anchor`: a date stays a date, a floating or zoned
/// value is the end of the local day there, a UTC one the end of the UTC day.
fn end_of_day_in(anchor: &IcalDateTime, day: NaiveDate) -> IcalDateTime {
    let end = day.and_hms_opt(23, 59, 59).expect("a time");
    match anchor {
        IcalDateTime::Date(_) => IcalDateTime::Date(day),
        IcalDateTime::Floating(_) => IcalDateTime::Floating(end),
        IcalDateTime::Utc(_) => IcalDateTime::Utc(Utc.from_utc_datetime(&end)),
        IcalDateTime::Zoned { tzid, .. } => IcalDateTime::Zoned {
            local: end,
            tzid: tzid.clone(),
        },
    }
}

/// Whether `start` is at or after `due`, a date counting from the start of its day.
fn not_before(start: &IcalDateTime, due: &IcalDateTime, tz: Tz) -> bool {
    match (start.resolve(tz).0, due.resolve(tz).0) {
        (Resolved::Date(s), Resolved::Date(d)) => s >= d,
        (Resolved::Instant(s), Resolved::Date(d)) => s.with_timezone(&tz).date_naive() >= d,
        (Resolved::Date(s), Resolved::Instant(t)) => local_at(s, 0, tz).with_timezone(&Utc) >= t,
        (Resolved::Instant(s), Resolved::Instant(t)) => s >= t,
    }
}

/// The local civil day of a value in the configured zone: a date is its own day, an instant
/// the day it falls on there.
fn local_day(v: &IcalDateTime, tz: Tz) -> NaiveDate {
    match v.resolve(tz).0 {
        Resolved::Date(d) => d,
        Resolved::Instant(t) => t.with_timezone(&tz).date_naive(),
    }
}

/// `v` on another date, its time and frame kept.
fn with_date(v: &IcalDateTime, next: NaiveDate) -> IcalDateTime {
    match v {
        IcalDateTime::Date(_) => IcalDateTime::Date(next),
        IcalDateTime::Floating(n) => IcalDateTime::Floating(next.and_time(n.time())),
        IcalDateTime::Utc(u) => IcalDateTime::Utc(Utc.from_utc_datetime(&next.and_time(u.time()))),
        IcalDateTime::Zoned { local, tzid } => IcalDateTime::Zoned {
            local: next.and_time(local.time()),
            tzid: tzid.clone(),
        },
    }
}

/// The next occurrence by date only (`legacy::next_due`): the task with its due moved and the
/// rule with its count consumed, so the series ends where the real rules end it.
fn by_date(t: &Task, rule: Option<&RRule>, today: NaiveDate) -> Result<Option<OldState>, String> {
    let (Some(due), Some(raw)) = (t.due.clone(), &t.rrule) else {
        return Err("no due date".to_string());
    };
    let rule = match rule {
        Some(r) => r.clone(),
        None => legacy::parse_rrule(raw).map_err(|e| e.to_string())?,
    };
    let from = t.from_completion.then_some(today);
    match legacy::next_due(own_date(&due), &rule, from) {
        Ok(Some(next)) => {
            let moved = with_date(&due, next);
            let mut moved_task = t.clone();
            moved_task.due = Some(moved);
            Ok(Some(OldState::Dates(
                moved_task,
                recur::decrement_count(&rule),
            )))
        }
        Ok(None) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// What a reminder is, apart from when it fires.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Id {
    Due,
    Absolute(i64),
    Relative { start: bool, seconds: i64 },
}

/// The date a reminder counts from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Anchor {
    Due,
    Start,
}

#[derive(Debug, Clone)]
struct Del {
    id: Id,
    anchor: Option<Anchor>,
    /// The alert's position among the alarms.
    index: Option<usize>,
    at: DateTime<Utc>,
}

/// Every reminder of a task with its identity and anchor, by the rules of `format`.
fn deliveries(t: &Task, tz: Tz, format: StorageFormat) -> Vec<Del> {
    let mut out = Vec::new();
    for timed in timed_in(t, tz, format) {
        for cause in &timed.causes {
            let index = match cause {
                Cause::Due => None,
                Cause::Alert { index } => Some(*index),
            };
            let (id, anchor) = match cause {
                Cause::Due => (Id::Due, Some(Anchor::Due)),
                Cause::Alert { index } => {
                    let Some(alarm) = t.alarms.iter().find(|a| a.index == *index) else {
                        continue;
                    };
                    match &alarm.trigger {
                        Trigger::Absolute(at) => (Id::Absolute(at.timestamp()), None),
                        Trigger::Relative {
                            offset,
                            related_end,
                        } => {
                            let anchor = match format {
                                StorageFormat::Legacy => {
                                    if legacy::alert_counts_from_start(t, *related_end) {
                                        Anchor::Start
                                    } else {
                                        Anchor::Due
                                    }
                                }
                                StorageFormat::New => {
                                    if *related_end {
                                        if t.due.is_some() {
                                            Anchor::Due
                                        } else {
                                            Anchor::Start
                                        }
                                    } else if t.start.is_some() {
                                        Anchor::Start
                                    } else {
                                        Anchor::Due
                                    }
                                }
                            };
                            (
                                Id::Relative {
                                    start: anchor == Anchor::Start,
                                    seconds: offset.num_seconds(),
                                },
                                Some(anchor),
                            )
                        }
                    }
                }
            };
            out.push(Del {
                id,
                anchor,
                index,
                at: timed.at,
            });
        }
    }
    out
}

/// The old side of a projection: the whole resource while the legacy completion works, the
/// task with only its due moved (and the rule with its count consumed) once it fell back to
/// dates.
enum OldState {
    Cal(Calendar, Task),
    Dates(Task, RRule),
}

impl OldState {
    fn task(&self) -> &Task {
        match self {
            OldState::Cal(_, t) | OldState::Dates(t, _) => t,
        }
    }
}
