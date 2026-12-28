//! Backups of the task files: dated folders of plain copies that can be checked and read
//! without the daemon, its state or a configuration. The design is in
//! `docs/superpowers/specs/2026-12-27-task-backups-design.md`.
pub mod capture;
pub mod compare;
pub mod copy;
pub mod drops;
pub mod extract;
pub mod find;
pub mod keeper;
pub mod overview;
pub mod restore;
pub mod retention;
pub mod store;
