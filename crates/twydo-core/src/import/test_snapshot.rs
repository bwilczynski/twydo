use super::fixture_support::{fixture, snapshot_from};
use crate::import::snapshot::SourceSnapshot;
use std::collections::BTreeSet;

fn seed() -> std::path::PathBuf {
    fixture("complete/recurrence-profiles/seed/list1")
}

#[test]
fn staged_snapshot_loads_with_the_legacy_reader() {
    let tmp = snapshot_from(&[("list1", &seed())]);
    let (snap, _) = SourceSnapshot::load(tmp.path()).unwrap();
    let staged = tempfile::tempdir().unwrap();
    snap.stage(tmp.path(), staged.path(), |k| snap.body(tmp.path(), k).ok())
        .unwrap();
    let uids = |dir: &std::path::Path| -> BTreeSet<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|file| {
                let path = file.unwrap().path();
                (path.extension().is_some_and(|ext| ext == "ics")).then_some(path)
            })
            .flat_map(|path| {
                let cal = crate::ical::parse(&std::fs::read(&path).unwrap()).unwrap();
                super::legacy::tasks_from_calendar(&cal, "list1", &path)
                    .into_iter()
                    .map(|t| t.uid.clone())
                    .collect::<Vec<_>>()
            })
            .collect()
    };
    let staged_uids = uids(&staged.path().join("list1"));
    assert!(!staged_uids.is_empty());
    assert_eq!(staged_uids, uids(&seed()));
}
