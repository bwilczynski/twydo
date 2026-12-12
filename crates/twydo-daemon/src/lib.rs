//! The `tdo` daemon: the wire protocol, the server and the client.

pub mod protocol;
pub mod schema;

/// The wire protocol version this build speaks.
pub const PROTOCOL: u32 = 5;

/// The wire protocol generation a new-format daemon speaks. A client that sends it in
/// `accepts` is served; one that does not is refused with the usual `protocol` error.
pub const PROTOCOL_NEW: u32 = 6;

/// The protocol generation a daemon serving storage format `f` speaks.
pub fn generation(f: twydo_core::config::StorageFormat) -> u32 {
    match f {
        twydo_core::config::StorageFormat::Legacy => PROTOCOL,
        twydo_core::config::StorageFormat::New => PROTOCOL_NEW,
    }
}
pub mod client;
pub mod paths;
pub mod server;

/// Exit code of `tdo daemon` when another daemon already serves the vdir.
pub const EXIT_ALREADY_RUNNING: i32 = 10;

/// Exit code of `tdo daemon` while an import into its vdir is unfinished.
pub const EXIT_IMPORT_UNFINISHED: i32 = 11;
