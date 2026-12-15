//! The byte check: a converted resource differs from its source only where a recorded change
//! says so.
//!
//! Both sides are read as trees of raw content lines (folds and line endings included), without
//! the iCalendar layer conversion used, so the check does not share its mistakes. Within each
//! component, the lines the recorded changes do not name must be identical, in order; a
//! component that is not removed by a recorded change must have the same begin and end lines.

use std::collections::BTreeSet;

use super::convert::{Change, ConvertedTask, Expect, StartExpect};
use crate::ical::value::{IcalDateTime, parse_date_time};
use crate::ical::{Param, Property};

/// One logical content line.
struct Line {
    /// Uppercased property name; empty for a blank line or a byte-order mark.
    name: String,
    raw: Vec<u8>,
    /// A `RELATED-TO` that names a parent (no `RELTYPE`, or `PARENT`).
    parent_link: bool,
    /// Parameters, names uppercased, in order.
    params: Vec<(String, String)>,
    /// The value text after the first unquoted colon.
    value: String,
}

#[derive(Default)]
struct Node {
    name: String,
    begin: Vec<u8>,
    end: Vec<u8>,
    lines: Vec<Line>,
    children: Vec<Node>,
}

/// The name and parameters of a content line: `NAME;K=V;K=V:value`.
fn head(content: &str) -> (String, Vec<(String, String)>, String) {
    let mut in_quotes = false;
    let mut end = content.len();
    let mut value = String::new();
    for (i, ch) in content.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ':' if !in_quotes => {
                end = i;
                value = content[i + 1..].to_string();
                break;
            }
            _ => {}
        }
    }
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut q = false;
    for ch in content[..end].chars() {
        match ch {
            '"' => {
                q = !q;
                cur.push(ch);
            }
            ';' if !q => parts.push(std::mem::take(&mut cur)),
            _ => cur.push(ch),
        }
    }
    parts.push(cur);
    let name = parts.remove(0).to_ascii_uppercase();
    let params = parts
        .into_iter()
        .filter_map(|p| {
            let (k, v) = p.split_once('=')?;
            Some((k.to_ascii_uppercase(), v.trim_matches('"').to_string()))
        })
        .collect();
    (name, params, value)
}

fn marker(content: &str, keyword: &str) -> Option<String> {
    let k = keyword.len();
    (content.len() > k
        && content.is_char_boundary(k)
        && content[..k].eq_ignore_ascii_case(keyword)
        && content.as_bytes()[k] == b':')
        .then(|| content[k + 1..].trim().to_ascii_uppercase())
}

/// Reads `bytes` as a tree whose root is a nameless node holding the `VCALENDAR`.
fn read(bytes: &[u8]) -> Result<Node, String> {
    let mut stack: Vec<Node> = vec![Node::default()];
    let mut logical: Vec<Vec<u8>> = Vec::new();
    let (bom, rest) = match bytes.strip_prefix(b"\xEF\xBB\xBF") {
        Some(r) => (Some(b"\xEF\xBB\xBF".to_vec()), r),
        None => (None, bytes),
    };
    let mut pos = 0;
    while pos < rest.len() {
        let end = rest[pos..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(rest.len(), |i| pos + i + 1);
        let phys = &rest[pos..end];
        match (phys.first(), logical.last_mut()) {
            (Some(b' ' | b'\t'), Some(prev)) => prev.extend_from_slice(phys),
            _ => logical.push(phys.to_vec()),
        }
        pos = end;
    }
    if let Some(b) = bom {
        stack[0].lines.push(Line {
            name: String::new(),
            raw: b,
            parent_link: false,
            params: Vec::new(),
            value: String::new(),
        });
    }
    for raw in logical {
        // Unfolded content, without the terminator.
        let mut content = Vec::new();
        for (n, phys) in raw.split_inclusive(|&b| b == b'\n').enumerate() {
            let body = phys
                .strip_suffix(b"\n")
                .map_or(phys, |s| s.strip_suffix(b"\r").unwrap_or(s));
            content.extend_from_slice(if n == 0 { body } else { &body[1..] });
        }
        let content = String::from_utf8(content).map_err(|_| "not valid UTF-8".to_string())?;
        if content.is_empty() {
            stack.last_mut().ok_or("unbalanced")?.lines.push(Line {
                name: String::new(),
                raw,
                parent_link: false,
                params: Vec::new(),
                value: String::new(),
            });
        } else if let Some(name) = marker(&content, "BEGIN") {
            stack.push(Node {
                name,
                begin: raw,
                ..Node::default()
            });
        } else if let Some(name) = marker(&content, "END") {
            let mut done = stack.pop().ok_or("END without BEGIN")?;
            if stack.is_empty() || done.name != name {
                return Err(format!("END:{name} does not match its BEGIN"));
            }
            done.end = raw;
            stack.last_mut().ok_or("unbalanced")?.children.push(done);
        } else {
            let (name, params, value) = head(&content);
            let parent_link = name == "RELATED-TO"
                && params
                    .iter()
                    .find(|(k, _)| k == "RELTYPE")
                    .is_none_or(|(_, v)| v.eq_ignore_ascii_case("PARENT"));
            stack.last_mut().ok_or("unbalanced")?.lines.push(Line {
                name,
                raw,
                parent_link,
                params,
                value,
            });
        }
    }
    if stack.len() != 1 {
        return Err("a component is not closed".to_string());
    }
    stack.pop().ok_or_else(|| "empty".to_string())
}

/// What the recorded changes allow.
#[derive(Default)]
struct Allowed {
    dtstart: bool,
    due: bool,
    rrule: bool,
    parent: bool,
    repeat_from: bool,
    copy_of: bool,
    order: bool,
    /// Alarms whose trigger was edited.
    trigger: BTreeSet<usize>,
    /// Alarms removed.
    alarms: BTreeSet<usize>,
    all_alarms: bool,
    dtstart_gone: bool,
    expect: Expect,
    until_fitted: bool,
    /// Alarms whose trigger was rewritten as hours.
    elapsed: BTreeSet<usize>,
    /// Derived from the source alone: the relative alarms legacy counts from the due.
    due_anchored: BTreeSet<usize>,
    /// The source task's due and start as the old reader reads them.
    source_due: Option<IcalDateTime>,
    source_start: Option<IcalDateTime>,
    /// The source's `RRULE`, parsed.
    source_rule: Option<crate::legacy::RRule>,
}

impl Allowed {
    fn of(changes: &[Change], expect: &Expect, source: &[u8]) -> Allowed {
        let mut a = Allowed {
            expect: expect.clone(),
            ..Allowed::default()
        };
        if let Ok(cal) = crate::ical::parse(source) {
            // The old reader's view of the source.
            let tasks = crate::legacy::tasks_from_calendar(&cal, "", std::path::Path::new(""));
            // The rule the source's own task is to carry (the day written for a plain monthly
            // or yearly rule), derived here from the source alone.
            a.source_due = tasks.first().and_then(|t| t.due.clone());
            a.source_start = tasks.first().and_then(|t| t.start.clone());
            a.source_rule = tasks.first().and_then(|t| {
                super::classify::rule_for(t, t.from_completion)
                    .ok()
                    .flatten()
            });
            if let Some(t) = tasks.first().filter(|t| t.due.is_some()) {
                for al in &t.alarms {
                    if matches!(
                        al.trigger,
                        crate::model::Trigger::Relative {
                            related_end: false,
                            ..
                        }
                    ) && !crate::legacy::alert_counts_from_start(t, false)
                    {
                        a.due_anchored.insert(al.index);
                    }
                }
            }
        }
        for c in changes {
            match c {
                Change::StartWritten(_) => a.dtstart = true,
                Change::StartDropped { .. } => {
                    a.dtstart = true;
                    a.dtstart_gone = true;
                }
                Change::AlertRelatedEnd { index } => {
                    a.trigger.insert(*index);
                }
                Change::AlertElapsed { index, .. } => {
                    a.trigger.insert(*index);
                    a.elapsed.insert(*index);
                }
                Change::AutoAlarmRemoved { index } => {
                    a.alarms.insert(*index);
                }
                Change::ItemDatesRemoved { .. } => {
                    a.dtstart = true;
                    a.dtstart_gone = true;
                    a.due = true;
                    a.all_alarms = true;
                }
                Change::ItemLinesRemoved(_) => {}
                Change::RepeatFrom => a.repeat_from = true,
                Change::DayWritten { .. } => {
                    a.rrule = true;
                }
                Change::UntilFitted => {
                    a.rrule = true;
                    a.until_fitted = true;
                }
                Change::Parent(_) | Change::Flattened { .. } => a.parent = true,
                Change::Order(_) => a.order = true,
                Change::CopyOf(_) => a.copy_of = true,
                Change::Drifted28 | Change::HistoryWithoutSeries => {}
            }
        }
        a
    }

    /// Whether `l` is a line the changes may have rewritten, added or removed at `path`.
    fn covers(&self, path: &str, alarm: Option<usize>, l: &Line) -> bool {
        if l.name.starts_with("X-2DOAPP-") {
            return true;
        }
        match path {
            "VCALENDAR" => l.name == "PRODID",
            "VCALENDAR/VTODO" => match l.name.as_str() {
                "DTSTART" => self.dtstart,
                "DUE" => self.due,
                "RRULE" => self.rrule,
                "RELATED-TO" => self.parent && l.parent_link,
                "X-TWYDO-REPEAT-FROM" => self.repeat_from,
                "X-TWYDO-COPY-OF" => self.copy_of,
                "X-TWYDO-ORDER" => self.order,
                _ => false,
            },
            "VCALENDAR/VTODO/VALARM" => {
                l.name == "TRIGGER" && alarm.is_some_and(|i| self.trigger.contains(&i))
            }
            _ => false,
        }
    }
}

fn label(l: &Line) -> String {
    String::from_utf8_lossy(&l.raw).trim_end().to_string()
}

fn compare(
    path: &str,
    alarm: Option<usize>,
    s: &Node,
    o: &Node,
    a: &Allowed,
) -> Result<(), String> {
    if s.begin != o.begin || s.end != o.end {
        return Err(format!("{path}: the begin or end line changed"));
    }
    let keep_s: Vec<&Line> = s
        .lines
        .iter()
        .filter(|l| !a.covers(path, alarm, l))
        .collect();
    let keep_o: Vec<&Line> = o
        .lines
        .iter()
        .filter(|l| !a.covers(path, alarm, l))
        .collect();
    for (i, (x, y)) in keep_s.iter().zip(&keep_o).enumerate() {
        if x.raw != y.raw {
            return Err(format!(
                "{path}: line {} changed: {:?} became {:?}",
                i + 1,
                label(x),
                label(y)
            ));
        }
    }
    if keep_s.len() != keep_o.len() {
        let (long, what) = if keep_s.len() > keep_o.len() {
            (&keep_s[keep_o.len()], "lost")
        } else {
            (&keep_o[keep_s.len()], "gained")
        };
        return Err(format!("{path}: {what} the line {:?}", label(long)));
    }
    // Lines a change may touch appear at most once in the output.
    let mut seen = BTreeSet::new();
    for l in o.lines.iter().filter(|l| a.covers(path, alarm, l)) {
        if l.name.starts_with("X-2DOAPP-") {
            return Err(format!("{path}: kept the 2Do property {}", l.name));
        }
        let key = if l.parent_link {
            "PARENT-LINK".to_string()
        } else {
            l.name.clone()
        };
        if !seen.insert(key) {
            return Err(format!("{path}: repeated the line {:?}", label(l)));
        }
    }
    if path == "VCALENDAR/VTODO" {
        let has = |n: &str| o.lines.iter().any(|l| l.name == n);
        if a.dtstart_gone && has("DTSTART") {
            return Err(format!("{path}: DTSTART should be gone"));
        }
        if a.all_alarms && (has("DUE") || o.children.iter().any(|c| c.name == "VALARM")) {
            return Err(format!("{path}: a checklist item kept its dates or alerts"));
        }
    }

    check_values(path, alarm, s, o, a)?;

    // Children: the recorded removals aside, each one pairs with its own copy, in order.
    let mut alarm_no = 0;
    let mut kept: Vec<(Option<usize>, &Node)> = Vec::new();
    for c in &s.children {
        if path == "VCALENDAR/VTODO" && c.name == "VALARM" {
            let i = alarm_no;
            alarm_no += 1;
            if a.all_alarms || a.alarms.contains(&i) {
                continue;
            }
            kept.push((Some(i), c));
        } else {
            kept.push((None, c));
        }
    }
    if kept.len() != o.children.len() {
        return Err(format!(
            "{path}: {} components became {}",
            kept.len(),
            o.children.len()
        ));
    }
    for ((i, sc), oc) in kept.into_iter().zip(&o.children) {
        if sc.name != oc.name {
            return Err(format!("{path}: {} became {}", sc.name, oc.name));
        }
        let child = if path.is_empty() {
            sc.name.clone()
        } else {
            format!("{path}/{}", sc.name)
        };
        compare(&child, i, sc, oc, a)?;
    }
    Ok(())
}

/// Checks that `converted` differs from `source` only as its recorded changes say.
pub fn check(source: &[u8], converted: &ConvertedTask) -> Result<(), String> {
    let s = read(source).map_err(|e| format!("source: {e}"))?;
    let o = read(&converted.bytes).map_err(|e| format!("converted: {e}"))?;
    let a = Allowed::of(&converted.changes, &converted.expect, source);
    compare("", None, &s, &o, &a)
}

fn named<'a>(n: &'a Node, name: &str) -> Vec<&'a Line> {
    n.lines.iter().filter(|l| l.name == name).collect()
}

/// The one line of that name, or why not.
fn only<'a>(path: &str, lines: &[&'a Line], name: &str) -> Result<&'a Line, String> {
    match lines {
        [l] => Ok(l),
        other => Err(format!(
            "{path}: {} {name} lines, expected one",
            other.len()
        )),
    }
}

fn property(l: &Line) -> Property {
    let params = l
        .params
        .iter()
        .map(|(k, v)| Param {
            name: k.clone(),
            values: vec![v.clone()],
        })
        .collect();
    Property::new(&l.name, params, &l.value)
}

fn param_pairs(l: &Line, without: Option<&str>) -> Vec<(String, String)> {
    l.params
        .iter()
        .filter(|(k, _)| Some(k.as_str()) != without)
        .cloned()
        .collect()
}

/// Every rewritten line holds exactly the value its recorded change says, with its unrelated
/// parameters unchanged.
fn check_values(
    path: &str,
    alarm: Option<usize>,
    s: &Node,
    o: &Node,
    a: &Allowed,
) -> Result<(), String> {
    let e = &a.expect;
    match path {
        "VCALENDAR" => {
            let l = only(path, &named(o, "PRODID"), "PRODID")?;
            if l.value.trim() != crate::edit::own::PRODID {
                return Err(format!("{path}: PRODID is {:?}", l.value));
            }
        }
        "VCALENDAR/VTODO" => {
            if a.dtstart {
                let lines = named(o, "DTSTART");
                match &e.start {
                    StartExpect::Unchanged => {
                        return Err(format!("{path}: DTSTART changed with no decided value"));
                    }
                    StartExpect::Gone => {
                        if !lines.is_empty() {
                            return Err(format!("{path}: DTSTART should be gone"));
                        }
                    }
                    StartExpect::Is(v) => {
                        let l = only(path, &lines, "DTSTART")?;
                        if parse_date_time(&property(l)).as_ref() != Ok(v) {
                            return Err(format!("{path}: DTSTART is {:?}, not {v:?}", label(l)));
                        }
                        // The other parameters are the source's.
                        let other = |l: &Line| -> Vec<(String, String)> {
                            l.params
                                .iter()
                                .filter(|(k, _)| k != "TZID" && k != "VALUE")
                                .cloned()
                                .collect()
                        };
                        let kept = named(s, "DTSTART")
                            .first()
                            .map(|l| other(l))
                            .unwrap_or_default();
                        if other(l) != kept {
                            return Err(format!("{path}: DTSTART lost or gained a parameter"));
                        }
                    }
                }
            } else if e.start != StartExpect::Unchanged {
                return Err(format!("{path}: a DTSTART change is not recorded"));
            }
            if a.rrule && e.rule.is_none() {
                return Err(format!(
                    "{path}: RRULE changed on a task that does not repeat"
                ));
            }
            if let Some(src) = &a.source_rule {
                let l = only(path, &named(o, "RRULE"), "RRULE")?;
                let out = crate::recur::parse_strict(&l.value)
                    .map_err(|_| format!("{path}: RRULE {:?} does not parse", label(l)))?;
                // The source rule with only the permitted edits.
                let mut want = src.clone();
                if a.until_fitted
                    && let crate::legacy::End::Until(u) = &src.end
                {
                    // The end of the source UNTIL's named day, in the form of the anchor the
                    // converted task has: its due, else its start as written.
                    let written = named(o, "DTSTART")
                        .first()
                        .and_then(|l| parse_date_time(&property(l)).ok());
                    let anchor = a
                        .source_due
                        .clone()
                        .or(written)
                        .or_else(|| a.source_start.clone());
                    let Some(anchor) = anchor else {
                        return Err(format!("{path}: UNTIL fitted on a task with no date"));
                    };
                    let day = match (u, &a.source_due.as_ref().or(a.source_start.as_ref())) {
                        // A UTC end read as a day of the old anchor's zone (a zone-less form).
                        (IcalDateTime::Utc(t), Some(IcalDateTime::Zoned { tzid, .. }))
                            if !matches!(
                                anchor,
                                IcalDateTime::Utc(_) | IcalDateTime::Zoned { .. }
                            ) =>
                        {
                            tzid.parse::<chrono_tz::Tz>().map_or_else(
                                |_| t.date_naive(),
                                |z| t.with_timezone(&z).date_naive(),
                            )
                        }
                        (IcalDateTime::Date(d), _) => *d,
                        (IcalDateTime::Floating(n), _) => n.date(),
                        (IcalDateTime::Utc(t), _) => t.date_naive(),
                        (IcalDateTime::Zoned { local, .. }, _) => local.date(),
                    };
                    let end = super::convert::end_of_day_in(&anchor, day)
                        .map_err(|e| format!("{path}: {e}"))?;
                    want.end = crate::legacy::End::Until(end);
                }
                if out != want {
                    return Err(format!(
                        "{path}: RRULE is {:?}, not the source's {src:?}",
                        label(l)
                    ));
                }
            } else if e.rule.is_some()
                || !named(o, "RRULE").is_empty() && named(s, "RRULE").is_empty()
            {
                return Err(format!("{path}: a repeat rule the source does not have"));
            }
            if a.repeat_from && !e.repeat_from {
                return Err(format!("{path}: repeat mode recorded but not decided"));
            }
            let from = named(o, "X-TWYDO-REPEAT-FROM");
            if e.repeat_from {
                let l = only(path, &from, "X-TWYDO-REPEAT-FROM")?;
                if l.value.trim() != "COMPLETION" || !l.params.is_empty() {
                    return Err(format!("{path}: repeat mode is {:?}", label(l)));
                }
            } else if !from.is_empty() {
                return Err(format!("{path}: an unexpected repeat mode"));
            }
            if a.parent {
                let want = e
                    .parent
                    .as_deref()
                    .ok_or_else(|| format!("{path}: parent changed with no decided target"))?;
                let src: Vec<&Line> = s.lines.iter().filter(|l| l.parent_link).collect();
                let out: Vec<&Line> = o.lines.iter().filter(|l| l.parent_link).collect();
                let (src, out) = (only(path, &src, "parent")?, only(path, &out, "parent")?);
                let mut params = param_pairs(src, None);
                if !params.iter().any(|(k, _)| k == "RELTYPE") {
                    params.push(("RELTYPE".to_string(), "PARENT".to_string()));
                }
                if out.value.trim() != want || out.params != params {
                    return Err(format!(
                        "{path}: parent link is {:?}, expected {want:?} with {params:?}",
                        label(out)
                    ));
                }
            }
            if a.copy_of {
                let want = e
                    .copy_of
                    .as_deref()
                    .ok_or_else(|| format!("{path}: copy-of recorded but not decided"))?;
                let l = only(path, &named(o, "X-TWYDO-COPY-OF"), "X-TWYDO-COPY-OF")?;
                if l.value != want || !l.params.is_empty() {
                    return Err(format!("{path}: copy-of is {:?}, not {want:?}", label(l)));
                }
            }
            if a.order {
                let want = e
                    .order
                    .ok_or_else(|| format!("{path}: order recorded but not decided"))?;
                let l = only(path, &named(o, "X-TWYDO-ORDER"), "X-TWYDO-ORDER")?;
                if l.value.trim() != want.to_string() || !l.params.is_empty() {
                    return Err(format!("{path}: order is {:?}, not {want}", label(l)));
                }
            }
        }
        "VCALENDAR/VTODO/VALARM" => {
            if let Some(i) = alarm.filter(|i| a.due_anchored.contains(i) && !a.trigger.contains(i))
            {
                return Err(format!(
                    "{path}: alarm {i} counts from the due but kept its anchor"
                ));
            }
            if let Some(i) = alarm.filter(|i| a.trigger.contains(i)) {
                let src = only(path, &named(s, "TRIGGER"), "TRIGGER")?;
                let out = only(path, &named(o, "TRIGGER"), "TRIGGER")?;
                // Counts from the due, by the legacy rule applied to the source itself.
                let end = a.due_anchored.contains(&i);
                if e.alerts.get(&i).is_some_and(|x| x.end != end) {
                    return Err(format!(
                        "{path}: trigger {i} anchor disagrees with the source"
                    ));
                }
                let mut params = param_pairs(src, end.then_some("RELATED"));
                if end {
                    params.push(("RELATED".to_string(), "END".to_string()));
                }
                if out.params != params {
                    return Err(format!(
                        "{path}: trigger is {:?}, expected parameters {params:?}",
                        label(out)
                    ));
                }
                if a.elapsed.contains(&i) {
                    // The same total, as hours, minutes and seconds only.
                    let (was, now) = (seconds(&src.value), seconds(&out.value));
                    if was.is_none() || was != now || !time_parts_only(&out.value) {
                        return Err(format!(
                            "{path}: trigger {:?} is not the same total as {:?} in hours",
                            label(out),
                            src.value
                        ));
                    }
                } else if out.value.trim() != src.value.trim() {
                    return Err(format!("{path}: trigger value changed: {:?}", label(out)));
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// A duration's total in seconds (`[-+]P[nW][nD][T[nH][nM][nS]]`), read independently.
fn seconds(v: &str) -> Option<i64> {
    let v = v.trim();
    let (neg, rest) = match v.as_bytes().first()? {
        b'-' => (true, &v[1..]),
        b'+' => (false, &v[1..]),
        _ => (false, v),
    };
    let rest = rest.strip_prefix('P')?;
    let (date, time) = rest.split_once('T').unwrap_or((rest, ""));
    let mut total = 0i64;
    let mut num = String::new();
    for (part, in_time) in [(date, false), (time, true)] {
        for ch in part.chars() {
            if ch.is_ascii_digit() {
                num.push(ch);
                continue;
            }
            let n: i64 = std::mem::take(&mut num).parse().ok()?;
            total += n * match (ch, in_time) {
                ('W', false) => 604_800,
                ('D', false) => 86_400,
                ('H', true) => 3_600,
                ('M', true) => 60,
                ('S', true) => 1,
                _ => return None,
            };
        }
        if !num.is_empty() {
            return None;
        }
    }
    Some(if neg { -total } else { total })
}

/// Whether the duration has no week or day part.
fn time_parts_only(v: &str) -> bool {
    let rest = v.trim().trim_start_matches(['-', '+']);
    rest.strip_prefix('P').is_some_and(|r| r.starts_with('T'))
}
