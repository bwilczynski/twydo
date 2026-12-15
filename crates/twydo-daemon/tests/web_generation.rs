//! The phone app names the protocol generation it speaks; it must be the daemon's,
//! or a current page would be closed as out of date (or an old one let through).

#[test]
fn the_page_and_daemon_use_the_same_generation() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../web/src/data.ts");
    let source = std::fs::read_to_string(path).unwrap();
    let literal = source
        .lines()
        .find_map(|l| l.strip_prefix("export const PAGE_GENERATION = "))
        .and_then(|rest| rest.trim_end_matches(';').trim().parse::<u32>().ok())
        .expect("web/src/data.ts declares PAGE_GENERATION as a number");
    assert_eq!(literal, twydo_daemon::PROTOCOL);
}
