//! The 2026-12-02 unlock round (spec `2026-12-02-unlock-round-design.md`): every shape Twydo
//! wrote ("b" twin, from the state before the operation) must equal what the phone wrote for
//! the same operation on its own twin ("a") on the same local day: the whole family (live
//! resources, history copies and items), the parent and child links, every property and the
//! metadata, and the exact `RRULE` (the `COUNT` transition). Identity (UIDs, summaries'
//! a/b letter, producer) and stamps are masked; links are compared as roles, and every link
//! must name a member of the family (a link elsewhere fails the test rather than being
//! masked). Every resource outside the replayed family before the write keeps its path and
//! bytes, and a file the write adds must be a new member of the family.
//!
//! Left out of the comparison, besides identity and stamps: 2Do's attachment-sync markers
//! `X-2DOAPP-SYNC-IMAGE:1`, `X-2DOAPP-SYNC-AUDIO:1` and `X-2DOAPP-AUDIO-DURATION:0.000000`. 2Do
//! adds them, always with these values, to every resource it uploads itself; Twydo neither
//! writes them on its own resources nor drops them from 2Do's, so they tell only which
//! program serialized a twin last. `SEQUENCE` is compared.
//!
//! The fixtures hold only the round's families, each state complete for them.

mod common;

use std::collections::BTreeMap;
use std::fs;

use chrono::{DateTime, TimeZone, Utc};

use common::{Env, Line, lines};
use twydo_core::compat::{ContractId as C, Matrix, Verdict};
use twydo_core::config::WriteMode;
use twydo_core::edit::Op;
use twydo_core::ical::parse;
use twydo_core::model::meta_edit::MetaJson;

const Y1: &str = "set-repeat/yearly-from-completion";
const Y1A: &str = "1bdd6fca71e24488bf5a6721877d813f";
const Y1B: &str = "08065c5a46f24fdbb46aefe79a2dd98d";
const K: &str = "set-start/recurring-checklist";
const K1A: &str = "138a0bc79c3d4a44b2f05f8073856141";
const K1B: &str = "e3e3e9d8a2934f9895f72324f4c4e439";
const K2A: &str = "b28fd215e251460497a7f70e2cf0169b";
const K3A: &str = "be35d533045f4b23abae0c06b18b16d7";
const K3B: &str = "79c11895d3184003b53e63028174ec7f";
const ENDING: &str = "complete/ending-projects";
const PUA: &str = "6c59842c6d7447cc8e477afeb8e8fbd6";
const PUB: &str = "767ede9adefe4a4f8ba77d25f27c7035";
const PCA: &str = "302c800862fa493a94520b5a1329e035";
const PCB: &str = "ae57a07299314976b5f9d767dc19bfc4";
const YC: &str = "complete/checklist-yearly-count";
const CYA: &str = "dcf351b055d948fcb65cd44d825b79a5";
const CYB: &str = "d77714d539e3423cb1e7ca7cac18dfa4";
const CCA: &str = "f643813a630d4c599879e1bbe3b51c38";
const CCB: &str = "066907fdbdb14d8d968fe50ea397f315";
const REOPEN: &str = "reopen/ended-series";
const RMA: &str = "caa63cd40ccf4ff4a399e40f1f6f4eba";
const RMB: &str = "af30e539bdd14a6794d26aefd79cb2a5";
const RYA: &str = "b59af37363194d3d84948a54f3f1ae00";
const RYB: &str = "0fd3cc0f630149fd960234157658869c";
const RWA: &str = "3ec0855a3d2c4d64947e9caee6ce9c1b";
const RWB: &str = "da89922435f744cc952a0a65b4a93026";
const RFA: &str = "acee0683a4f64278aff7c1b25e0b5928";
const RFB: &str = "f58cd45630f745fbaa7eaa69badeca59";

/// Twydo's operations ran at 17:40 UTC, the phone's between 17:33 and 17:40: one local day
/// (2026-12-02), which is all the writer takes from the clock besides stamps.
fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 2, 17, 40, 0).unwrap()
}

/// The shipped matrix with every unlock-round row passing, whatever commit this is: the
/// twins test the writer, not the shipped verdicts.
fn candidate() -> Matrix {
    let mut m = Matrix::embedded().clone();
    for id in [
        C::SetRepeatYearlyFromCompletion,
        C::SetStartRecurringChecklist,
        C::CompleteRecurringProjectEnded,
        C::CreateRecurringChecklistYearlyCount,
        C::CompleteRecurringChecklistYearlyCount,
        C::ReopenEndedProject,
        C::ReopenEndedChecklist,
        C::ReopenRepeatingCalendar,
        C::ReopenRepeatingOther,
        C::ReopenFromCompletion,
    ] {
        common::set_contract(&mut m, id, Verdict::Pass);
    }
    m
}

/// One resource: its role in the family, its comparable lines and its metadata with every
/// link replaced by a role.
type Shape = (String, Vec<Line>, Option<MetaJson>);

fn read_state(case: &str, state: &str) -> BTreeMap<String, Vec<u8>> {
    let dir = common::case_state(case, state).join("list1");
    fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "ics"))
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, fs::read(&p).unwrap())
        })
        .collect()
}

/// `SUMMARY:K1a unlock` and `K1b unlock` are the same name: the twin letter is identity.
fn summary(value: &str) -> String {
    match value.strip_suffix(" unlock") {
        Some(head) => format!("{} unlock", &head[..head.len() - 1]),
        None => value.to_string(),
    }
}

/// One parsed resource: its file name, UID, metadata, parent UID and calendar.
type Parsed = (
    String,
    String,
    Option<MetaJson>,
    Option<String>,
    twydo_core::ical::Calendar,
);

/// The family of `head` in `files`: each member's file name and role (the head, its history
/// copies (`RUID` = head), and the items of any of them), and every parsed resource.
fn roles(
    files: &BTreeMap<String, Vec<u8>>,
    head: &str,
) -> (
    BTreeMap<String, String>,
    BTreeMap<String, String>,
    Vec<Parsed>,
) {
    let parsed: Vec<Parsed> = files
        .iter()
        .map(|(name, b)| (name.clone(), parse(b).unwrap()))
        .map(|(name, cal)| {
            let t = common::todo(&cal).clone();
            let uid = t.prop("UID").unwrap().value.clone();
            let meta = t
                .prop("X-2DOAPP-METADATA")
                .and_then(|p| MetaJson::parse(&p.value));
            let parent = t
                .props_named("RELATED-TO")
                .map(|p| p.value.clone())
                .next()
                .or_else(|| {
                    meta.as_ref()
                        .and_then(|m| m.get_str("parentuid"))
                        .filter(|p| !p.is_empty())
                        .map(str::to_string)
                });
            (name, uid, meta, parent, cal)
        })
        .collect();
    let mut roles: BTreeMap<String, String> = BTreeMap::new();
    roles.insert(head.to_string(), "head".into());
    for (_, uid, meta, _, _) in &parsed {
        if uid != head && meta.as_ref().and_then(|m| m.get_str("RUID")) == Some(head) {
            roles.insert(uid.clone(), "copy".into());
        }
    }
    let parents = roles.clone();
    for (_, uid, _, parent, _) in &parsed {
        if let Some(role) = parent.as_ref().and_then(|p| parents.get(p)) {
            roles.insert(uid.clone(), format!("item of {role}"));
        }
    }
    let names = parsed
        .iter()
        .filter(|(_, uid, ..)| roles.contains_key(uid))
        .map(|(name, uid, ..)| (name.clone(), uid.clone()))
        .collect();
    (roles, names, parsed)
}

/// The comparable shape of every member of the family of `head` in `files` (see [`roles`]).
fn family(files: &BTreeMap<String, Vec<u8>>, head: &str) -> Vec<Shape> {
    let (roles, _, parsed) = roles(files, head);
    let mut out = Vec::new();
    for (_, uid, meta, _, cal) in &parsed {
        let Some(role) = roles.get(uid) else { continue };
        // Every link names a member of the family: the twins link nowhere else.
        let role_of = |v: &str| {
            roles
                .get(v)
                .unwrap_or_else(|| panic!("{head}: {uid} links outside its family to {v}"))
                .clone()
        };
        let mut shape_lines = Vec::new();
        for mut l in lines(cal) {
            match l.1.as_str() {
                "UID" | "PRODID" | "X-2DOAPP-METADATA" => continue,
                // 2Do's attachment-sync markers: see the module documentation.
                "X-2DOAPP-AUDIO-DURATION" | "X-2DOAPP-SYNC-AUDIO" | "X-2DOAPP-SYNC-IMAGE" => {
                    continue;
                }
                "DTSTAMP" | "LAST-MODIFIED" | "COMPLETED" | "CREATED" => l.3 = "<stamp>".into(),
                "RELATED-TO" => l.3 = role_of(&l.3),
                "SUMMARY" => l.3 = summary(&l.3),
                _ => {}
            }
            shape_lines.push(l);
        }
        let meta = meta.clone().map(|mut m| {
            for key in ["uid", "RUID", "parentuid"] {
                if let Some(v) = m.get_str(key).filter(|v| !v.is_empty()).map(str::to_string) {
                    m.set_str(key, &role_of(&v));
                }
            }
            m
        });
        out.push((role.clone(), common::sorted(shape_lines), meta));
    }
    out
}

/// The same multiset of shapes, whatever the order.
fn same_family(ctx: &str, mut got: Vec<Shape>, want: Vec<Shape>) {
    assert_eq!(got.len(), want.len(), "{ctx}: resource count");
    for w in want {
        let i = got
            .iter()
            .position(|g| *g == w)
            .unwrap_or_else(|| panic!("{ctx}: no Twydo resource matches the phone's {w:?}"));
        got.remove(i);
    }
}

fn prop(files: &BTreeMap<String, Vec<u8>>, uid: &str, name: &str) -> Option<String> {
    files.values().find_map(|b| {
        let cal = parse(b).unwrap();
        let t = common::todo(&cal);
        (t.prop("UID").unwrap().value == uid)
            .then(|| t.prop(name).map(|p| p.value.clone()))
            .flatten()
    })
}

/// The live head's `RRULE` and due: the exact rule transition, asserted against what the
/// phone wrote and against `rrule` (`None`: no rule on the live task).
fn check_rule(
    ctx: &str,
    ours: (&BTreeMap<String, Vec<u8>>, &str),
    phone: (&BTreeMap<String, Vec<u8>>, &str),
    rrule: &str,
) {
    for name in ["RRULE", "DUE", "STATUS"] {
        assert_eq!(
            prop(ours.0, ours.1, name),
            prop(phone.0, phone.1, name),
            "{ctx}: {name}"
        );
    }
    assert_eq!(
        prop(ours.0, ours.1, "RRULE").as_deref(),
        Some(rrule),
        "{ctx}: RRULE"
    );
}

/// Replays `ops` on the "b" head from `pre`, comparing after each with the phone's state.
/// `steps`: (operation, phone state holding the "a" result, expected live `RRULE`).
fn twin(case: &str, pre: &str, a: &str, b: &str, steps: &[(&str, &str, &str)]) {
    let env = Env::new(WriteMode::Verified, &format!("{case}/{pre}/list1"));
    let mut store = env.store(candidate());
    for (op, phone, rrule) in steps {
        let op = match *op {
            "complete" => Op::Complete { uid: b.into() },
            "reopen" => Op::Reopen { uid: b.into() },
            other => panic!("{other}"),
        };
        let before = env.files();
        store
            .apply(&env.snap(), &op, now())
            .unwrap_or_else(|e| panic!("{case}: Twydo {op:?}: {e}"));
        let ours = env.files();
        unrelated_untouched(case, &before, &ours, b);
        let theirs = read_state(case, phone);
        let ctx = format!("{case} {phone}");
        same_family(&ctx, family(&ours, b), family(&theirs, a));
        check_rule(&ctx, (&ours, b), (&theirs, a), rrule);
    }
}

/// Every file outside the family of `head`, before or after, has the same bytes after.
fn unrelated_untouched(
    case: &str,
    before: &BTreeMap<String, Vec<u8>>,
    after: &BTreeMap<String, Vec<u8>>,
    head: &str,
) {
    // Outside files are judged by the state before the write: each keeps its path and bytes,
    // even if the write linked it into the family.
    let members_before = roles(before, head).1;
    let kept: BTreeMap<&String, &Vec<u8>> = before
        .iter()
        .filter(|(name, _)| !members_before.contains_key(*name))
        .collect();
    assert!(!kept.is_empty(), "{case}: other resources to compare");
    for (name, bytes) in &kept {
        assert_eq!(
            after.get(*name),
            Some(*bytes),
            "{case}: a resource outside the family changed: {name}"
        );
    }
    // A file the write added must be a new member of the family.
    let members_after = roles(after, head).1;
    for name in after.keys().filter(|n| !before.contains_key(*n)) {
        assert!(
            members_after.contains_key(name),
            "{case}: a new file outside the family: {name}"
        );
    }
}

/// The twins start alike, and the phone shows (does not rewrite) what Twydo wrote.
fn seeded_alike_and_kept(case: &str, a: &str, b: &str) {
    let seeded = read_state(case, "twydo-seeded");
    same_family(case, family(&seeded, b), family(&seeded, a));
    let viewed = read_state(case, "phone-viewed");
    assert_eq!(viewed, seeded, "{case}: the phone rewrote what it showed");
}

/// A link the family cannot resolve fails the comparison instead of being masked.
#[test]
#[should_panic(expected = "links outside its family")]
fn a_link_outside_the_family_is_not_masked() {
    let mut files = read_state(Y1, "twydo-seeded");
    let name = format!("{Y1B}.ics");
    let text = String::from_utf8(files[&name].clone()).unwrap().replace(
        "SUMMARY:Y1b unlock",
        "RELATED-TO:00000000000000000000000000000000\nSUMMARY:Y1b unlock",
    );
    files.insert(name, text.into_bytes());
    family(&files, Y1B);
}

/// A replay that changed a resource outside the family fails.
#[test]
#[should_panic(expected = "outside the family changed")]
fn a_change_outside_the_family_is_caught() {
    let before = read_state(Y1, "twydo-seeded");
    let mut after = before.clone();
    let name = format!("{Y1A}.ics");
    let text = String::from_utf8(after[&name].clone())
        .unwrap()
        .replace("SEQUENCE:0", "SEQUENCE:1");
    after.insert(name, text.into_bytes());
    unrelated_untouched(Y1, &before, &after, Y1B);
}

/// A file outside the family before the write that the write relinks into it is still an
/// outside file that changed.
#[test]
#[should_panic(expected = "outside the family changed")]
fn an_outside_file_relinked_into_the_family_is_caught() {
    let before = read_state(Y1, "twydo-seeded");
    let mut after = before.clone();
    let name = format!("{Y1A}.ics");
    let text = String::from_utf8(after[&name].clone()).unwrap().replace(
        "SUMMARY:Y1a unlock",
        &format!("RELATED-TO:{Y1B}\nSUMMARY:Y1a unlock"),
    );
    after.insert(name, text.into_bytes());
    unrelated_untouched(Y1, &before, &after, Y1B);
}

/// A new file that is not a member of the family after the write is caught too.
#[test]
#[should_panic(expected = "new file outside the family")]
fn a_new_file_outside_the_family_is_caught() {
    let before = read_state(Y1, "twydo-seeded");
    let mut after = before.clone();
    let text = String::from_utf8(after[&format!("{Y1A}.ics")].clone())
        .unwrap()
        .replace(Y1A, "00000000000000000000000000000001");
    after.insert(
        "00000000000000000000000000000001.ics".into(),
        text.into_bytes(),
    );
    unrelated_untouched(Y1, &before, &after, Y1B);
}

#[test]
fn twin_yearly_after_done_matches_the_phone() {
    seeded_alike_and_kept(Y1, Y1A, Y1B);
    twin(
        Y1,
        "twydo-seeded",
        Y1A,
        Y1B,
        &[("complete", "phone-completed", "FREQ=YEARLY")],
    );
}

#[test]
fn twin_k1_plain_monthly_with_start_matches_the_phone() {
    seeded_alike_and_kept(K, K1A, K1B);
    twin(
        K,
        "twydo-seeded",
        K1A,
        K1B,
        &[("complete", "phone-completed", "FREQ=MONTHLY")],
    );
}

#[test]
fn twin_k3_after_done_with_start_matches_the_phone() {
    seeded_alike_and_kept(K, K3A, K3B);
    twin(
        K,
        "twydo-seeded",
        K3A,
        K3B,
        &[("complete", "phone-completed", "FREQ=MONTHLY;INTERVAL=3")],
    );
}

/// The phone's own start on K2 (plain monthly checklist, no start before) is a date-only
/// 2026-12-07 on the checklist and nothing else: its items are untouched.
#[test]
fn checklist_start_set_on_the_phone_reads_as_date_only() {
    let env = Env::new(WriteMode::Verified, &format!("{K}/phone-k2/list1"));
    let s = env.snap();
    let k2 = &s.tasks[s.find(K2A).unwrap()];
    assert_eq!(
        k2.start,
        Some(twydo_core::ical::value::IcalDateTime::Date(
            chrono::NaiveDate::from_ymd_opt(2026, 12, 7).unwrap()
        ))
    );
    assert_eq!(k2.rrule.as_deref(), Some("FREQ=MONTHLY"));
    let before = read_state(K, "twydo-seeded");
    let after = read_state(K, "phone-k2");
    // The items' bytes are the seed's; only the checklist and (re-serialised) its items
    // carry the phone's stamps, so compare their comparable lines.
    let strip = |files: &BTreeMap<String, Vec<u8>>| -> Vec<Shape> {
        family(files, K2A)
            .into_iter()
            .filter(|(role, ..)| role.starts_with("item"))
            .collect()
    };
    same_family("K2 items", strip(&after), strip(&before));
}

#[test]
fn twin_until_project_matches_the_phone() {
    twin(
        ENDING,
        "twydo-seeded",
        PUA,
        PUB,
        &[("complete", "phone-completed", "FREQ=MONTHLY;UNTIL=20261210")],
    );
}

#[test]
fn twin_count_project_matches_the_phone() {
    twin(
        ENDING,
        "twydo-seeded",
        PCA,
        PCB,
        &[("complete", "phone-completed", "FREQ=MONTHLY;COUNT=1")],
    );
}

#[test]
fn twin_yearly_checklist_matches_the_phone() {
    twin(
        YC,
        "twydo-seeded",
        CYA,
        CYB,
        &[("complete", "phone-completed", "FREQ=YEARLY")],
    );
}

/// `COUNT=2` -> an ordinary occurrence (`COUNT=1`, a history copy), then the last one,
/// completed in place with the rule kept.
#[test]
fn twin_count_checklist_matches_the_phone_twice() {
    twin(
        YC,
        "twydo-seeded",
        CCA,
        CCB,
        &[
            ("complete", "phone-completed-once", "FREQ=MONTHLY;COUNT=1"),
            ("complete", "phone-completed", "FREQ=MONTHLY;COUNT=1"),
        ],
    );
}

/// Reopening the last occurrence: the lifecycle goes back, `COUNT` and `UNTIL` stay, the items
/// and every other resource stay as they were. (The mixed-item reopen of the seeded families
/// is a local preservation check, not phone evidence.)
#[test]
fn twin_reopen_until_project_matches_the_phone() {
    twin(
        REOPEN,
        "twydo-stage2",
        PUA,
        PUB,
        &[("reopen", "phone-reopened", "FREQ=MONTHLY;UNTIL=20261210")],
    );
}

#[test]
fn twin_reopen_count_project_matches_the_phone() {
    twin(
        REOPEN,
        "twydo-stage2",
        PCA,
        PCB,
        &[("reopen", "phone-reopened", "FREQ=MONTHLY;COUNT=1")],
    );
}

/// The phone first reopened CCa's history copy by mistake (`phone-reopened`), then reopened
/// the live checklist and re-completed the copy (`phone-reopened-cc`): the corrected sequence
/// is the evidence.
#[test]
fn twin_reopen_count_checklist_matches_the_phone() {
    twin(
        REOPEN,
        "twydo-stage2",
        CCA,
        CCB,
        &[("reopen", "phone-reopened-cc", "FREQ=MONTHLY;COUNT=1")],
    );
}

#[test]
fn twin_reopen_monthly_count_task_matches_the_phone() {
    twin(
        REOPEN,
        "twydo-stage2",
        RMA,
        RMB,
        &[("reopen", "phone-reopened", "FREQ=MONTHLY;COUNT=1")],
    );
}

#[test]
fn twin_reopen_yearly_count_task_matches_the_phone() {
    twin(
        REOPEN,
        "twydo-stage2",
        RYA,
        RYB,
        &[("reopen", "phone-reopened", "FREQ=YEARLY;COUNT=1")],
    );
}

#[test]
fn twin_reopen_weekly_count_task_matches_the_phone() {
    twin(
        REOPEN,
        "twydo-stage2",
        RWA,
        RWB,
        &[("reopen", "phone-reopened", "FREQ=WEEKLY;COUNT=1")],
    );
}

#[test]
fn twin_reopen_after_done_count_task_matches_the_phone() {
    twin(
        REOPEN,
        "twydo-stage2",
        RFA,
        RFB,
        &[("reopen", "phone-reopened", "FREQ=MONTHLY;COUNT=1")],
    );
}
