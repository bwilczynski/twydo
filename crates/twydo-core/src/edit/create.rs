/// A fresh UID: UUID v4, 32 lowercase hex digits, no dashes.
pub fn new_uid() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// The resource file name for `uid`.
pub fn file_name(uid: &str) -> String {
    format!("{uid}.ics")
}
