//! The byte check: a converted resource differs from its source only where a recorded change
//! says so.
//!
//! Both sides are read as trees of raw content lines (folds and line endings included), without
//! the iCalendar layer conversion used, so the check does not share its mistakes. Within each
//! component, the lines the recorded changes do not name must be identical, in order; a
//! component that is not removed by a recorded change must have the same begin and end lines.

use std::collections::BTreeSet;

use super::convert::{Change, ConvertedTask};

/// One logical content line.
struct Line {
    /// Uppercased property name; empty for a blank line or a byte-order mark.
    name: String,
    raw: Vec<u8>,
    /// A `RELATED-TO` that names a parent (no `RELTYPE`, or `PARENT`).
    parent_link: bool,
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
fn head(content: &str) -> (String, Vec<(String, String)>) {
    let mut in_quotes = false;
    let mut end = content.len();
    for (i, ch) in content.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            ':' if !in_quotes => {
                end = i;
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
    (name, params)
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
            let (name, params) = head(&content);
            let parent_link = name == "RELATED-TO"
                && params
                    .iter()
                    .find(|(k, _)| k == "RELTYPE")
                    .is_none_or(|(_, v)| v.eq_ignore_ascii_case("PARENT"));
            stack.last_mut().ok_or("unbalanced")?.lines.push(Line {
                name,
                raw,
                parent_link,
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
}

impl Allowed {
    fn of(changes: &[Change]) -> Allowed {
        let mut a = Allowed::default();
        for c in changes {
            match c {
                Change::StartWritten(_) => a.dtstart = true,
                Change::StartDropped { .. } => {
                    a.dtstart = true;
                    a.dtstart_gone = true;
                }
                Change::AlertRelatedEnd { index } | Change::AlertElapsed { index, .. } => {
                    a.trigger.insert(*index);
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
                Change::RepeatFrom => a.repeat_from = true,
                Change::DayWritten { .. } | Change::UntilFitted => a.rrule = true,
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
    let a = Allowed::of(&converted.changes);
    compare("", None, &s, &o, &a)
}
