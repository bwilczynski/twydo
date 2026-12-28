//! What a task becomes when it is restored into another list (task backups design, section 8.5).
//! It depends on nothing but the old file and the destination, so restoring twice finds the
//! first copy, and relatives restored one after the other still belong together.

use sha2::{Digest, Sha256};

use crate::ical::value::{escape_text, unescape_text};
use crate::ical::{parse, serialize};

/// The UID in list `destination` (its id) of the task that had UID `old`.
pub fn copy_uid(old: &str, destination: &str) -> String {
    let mut hash = Sha256::new();
    for part in ["twydo-restore-1", "\0", old.trim(), "\0", destination] {
        hash.update(part.as_bytes());
    }
    let first = hash.finalize()[..16].try_into().expect("16 of 32 bytes");
    // Version 8: a hash of our own.
    uuid::Builder::from_custom_bytes(first)
        .into_uuid()
        .to_string()
}

/// The file of a task for list `destination`: its UID and every reference to another task are
/// those of the copies, all other lines are the same bytes. `None` when it is not a text file
/// that can be read.
pub fn rewrite(source: &[u8], destination: &str) -> Option<Vec<u8>> {
    std::str::from_utf8(source).ok()?;
    let mut cal = parse(source).ok()?;
    let map = |old: &str| {
        let old = old.trim();
        (!old.is_empty()).then(|| copy_uid(old, destination))
    };
    for todo in cal.root.children_named_mut("VTODO") {
        for p in &mut todo.props {
            let is = |name: &str| p.name.eq_ignore_ascii_case(name);
            let new = if is("UID") || is("RELATED-TO") {
                map(&p.value)
            } else if is("X-TWYDO-COPY-OF") {
                map(&unescape_text(&p.value)).map(|new| escape_text(&new))
            } else {
                None
            };
            if let Some(new) = new {
                p.set_value(&new);
            }
        }
    }
    Some(serialize(&cal))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TO: &str = "recovered";

    #[test]
    fn a_uid_is_always_the_same_for_a_task_and_a_list() {
        // Fixed for good: other values would make second copies.
        assert_eq!(copy_uid("a", TO), "f65e6470-9ee9-8d5f-8c48-65a5b69a91cc");
        assert_eq!(
            copy_uid("Zadanie, ż@example.test", TO),
            "8a823add-772d-80b0-9486-b793294835b0"
        );
        assert_eq!(copy_uid(" a\t", TO), copy_uid("a", TO));
        assert_ne!(copy_uid("a", "other"), copy_uid("a", TO));
    }

    #[test]
    fn every_other_line_keeps_its_bytes() {
        let text = |uid: &str, parent: &str| {
            format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nX-ODD;P=\"a:b\":1\\,2\r\nBEGIN:VTODO\r\nuid:{uid}\r\n\
                 DTSTAMP:20261201T080000Z\r\nLAST-MODIFIED:20261201T080000Z\r\nSUMMARY:folded in\r\n  \
                 an odd place\r\nX-OTHER:a\r\nRELATED-TO;RELTYPE=PARENT:{parent}\r\nBEGIN:VALARM\r\n\
                 UID:a\r\nRELATED-TO:a\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
            )
        };
        let got = rewrite(text("a", "p").as_bytes(), TO).unwrap();
        let want = text(&copy_uid("a", TO), &copy_uid("p", TO)).replace("uid:", "UID:");
        let got = String::from_utf8(got).unwrap().replace("uid:", "UID:");
        assert_eq!(got, want);
    }

    #[test]
    fn a_folded_uid_and_unix_line_ends_are_read_as_one_value() {
        let text =
            "BEGIN:VCALENDAR\nBEGIN:VTODO\nUID:long-\n name\nSUMMARY:x\nEND:VTODO\nEND:VCALENDAR\n";
        let got = String::from_utf8(rewrite(text.as_bytes(), TO).unwrap()).unwrap();
        assert!(got.contains(&format!("UID:{}\nSUMMARY:x\n", copy_uid("long-name", TO))));
        assert!(!got.contains('\r'));
    }

    #[test]
    fn links_of_every_type_and_an_escaped_copy_link_follow() {
        let text = "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:a\r\nRELATED-TO;RELTYPE=SIBLING:s\r\n\
                    RELATED-TO:p\r\nX-TWYDO-COPY-OF:one\\, two\r\nRELATED-TO:\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
        let got = String::from_utf8(rewrite(text.as_bytes(), TO).unwrap()).unwrap();
        for line in [
            format!("RELATED-TO;RELTYPE=SIBLING:{}", copy_uid("s", TO)),
            format!("RELATED-TO:{}", copy_uid("p", TO)),
            format!("X-TWYDO-COPY-OF:{}", copy_uid("one, two", TO)),
            "RELATED-TO:".to_string(),
        ] {
            assert!(got.lines().any(|l| l == line), "{line} in {got}");
        }
    }

    #[test]
    fn a_file_that_is_no_text_has_no_copy() {
        assert!(rewrite(b"BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:\xff\r\n", TO).is_none());
        assert!(rewrite(b"cut", TO).is_none());
    }
}
