//! Changing `config.toml` in place. The file may be a symlink into a dotfiles directory: the
//! link stays and its target is replaced. Every writer takes one lock beside the path Twydo was
//! given, so nothing appears in the dotfiles; two different links to one file do not share it.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::store::fsio::sync_dir;

/// Why a change planned on older bytes is refused.
pub const CHANGED: &str = "configuration changed; reload and try again";
/// How long a change waits for another one.
const LOCK_WAIT: Duration = Duration::from_secs(3);
const LOCK: &str = ".twydo-config.lock";
const MAX_LINKS: usize = 40;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, message.into())
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// What `path` leads to through symlinks (a relative target counts from its link's directory).
/// The end may be missing; anything else that cannot be looked at is an error.
fn resolve(path: &Path) -> io::Result<PathBuf> {
    let mut cur = path.to_path_buf();
    for _ in 0..MAX_LINKS {
        match fs::symlink_metadata(&cur) {
            Ok(m) if m.is_symlink() => {
                let to = fs::read_link(&cur)?;
                cur = parent(&cur).join(to);
            }
            Ok(_) => return Ok(cur),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(cur),
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("too many levels of symbolic links"))
}

/// Locks the configuration at `path` until the file is dropped. A change takes a moment; one that
/// takes longer than [`LOCK_WAIT`] is not waited for.
fn lock(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(parent(path).join(LOCK))
        .map_err(|e| match e.raw_os_error() {
            Some(libc::ELOOP) => invalid("configuration lock is not a plain file"),
            _ => e,
        })?;
    if !file.metadata()?.is_file() {
        return Err(invalid("configuration lock is not a plain file"));
    }
    let end = Instant::now() + LOCK_WAIT;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(TryLockError::WouldBlock) => {
                let why = "another program is changing the configuration; try again";
                return Err(io::Error::new(ErrorKind::TimedOut, why));
            }
            Err(TryLockError::Error(e)) => return Err(e),
        }
    }
}

/// The file a change was read from, to be replaced only while it is still that file.
struct Held {
    target: PathBuf,
    /// `None` when there is no file yet.
    file: Option<Seen>,
}

struct Seen {
    id: (u64, u64),
    mode: u32,
    bytes: Vec<u8>,
}

impl Held {
    fn read(path: &Path) -> io::Result<Held> {
        let target = resolve(path)?;
        // Opened for writing too: a rename would replace a file the user made read-only.
        let open = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
            .open(&target);
        let mut file = match open {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                return Ok(Held { target, file: None });
            }
            Err(e) => {
                let why = format!("cannot write {}: {e}", target.display());
                return Err(io::Error::new(e.kind(), why));
            }
        };
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(invalid("configuration must be a plain file"));
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(Held {
            target,
            file: Some(Seen {
                id: (meta.dev(), meta.ino()),
                mode: meta.mode() & 0o7777,
                bytes,
            }),
        })
    }

    /// Whether `path` still leads to the same file with the same bytes and permissions.
    fn is_current(&self, path: &Path) -> io::Result<bool> {
        let now = Held::read(path)?;
        Ok(now.target == self.target
            && match (&self.file, &now.file) {
                (None, None) => true,
                (Some(a), Some(b)) => a.id == b.id && a.mode == b.mode && a.bytes == b.bytes,
                _ => false,
            })
    }

    /// Replaces the file with `text`, atomically. `path` is the one this was read through.
    fn replace(&self, path: &Path, text: &str) -> io::Result<()> {
        let dir = parent(&self.target);
        let tmp = dir.join(format!(".twydo-config-{}.tmp", uuid::Uuid::new_v4()));
        let result = (|| {
            let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
            let mode = self.file.as_ref().map_or(0o644, |f| f.mode);
            file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            #[cfg(test)]
            tests::before_rename();
            if !self.is_current(path)? {
                return Err(invalid(CHANGED));
            }
            fs::rename(&tmp, &self.target)?;
            // The change is made: that it might not outlast a power cut is no reason to call it
            // refused. An error of this module means that nothing was written.
            let _ = sync_dir(dir);
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }
}

/// Replaces the text of the existing configuration at `path`, which must belong to `vdir`, with
/// what `change` makes of it. The result must load. Returns it as loaded.
pub fn edit(
    path: &Path,
    vdir: &Path,
    change: impl FnOnce(&str) -> io::Result<String>,
) -> io::Result<Config> {
    let load = |text: &str| Config::from_text(path, text).map_err(|e| invalid(e.to_string()));
    if !path.try_exists()? {
        return Err(invalid("there is no configuration file to change"));
    }
    let _lock = lock(path)?;
    let held = Held::read(path)?;
    let Some(file) = &held.file else {
        return Err(invalid("there is no configuration file to change"));
    };
    let text = std::str::from_utf8(&file.bytes).map_err(|e| invalid(e.to_string()))?;
    // Checked on the very bytes being changed: the link may have been switched meanwhile.
    if fs::canonicalize(load(text)?.vdir)? != fs::canonicalize(vdir)? {
        return Err(invalid("configuration belongs to a different vdir"));
    }
    let new = change(text)?;
    let config = load(&new)?;
    if new != text {
        held.replace(path, &new)?;
    }
    Ok(config)
}

/// Writes the whole configuration at `path`, if it still holds `expected` (`None`: no file).
/// Missing directories are created.
pub fn write(path: &Path, expected: Option<&[u8]>, text: &str) -> io::Result<()> {
    fs::create_dir_all(parent(path))?;
    fs::create_dir_all(parent(&resolve(path)?))?;
    let _lock = lock(path)?;
    let held = Held::read(path)?;
    if held.file.as_ref().map(|f| f.bytes.as_slice()) != expected {
        return Err(invalid(CHANGED));
    }
    held.replace(path, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::os::unix::fs::{PermissionsExt, symlink};

    thread_local! {
        static HOOK: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    }

    pub(super) fn before_rename() {
        if let Some(f) = HOOK.with(|h| h.borrow_mut().take()) {
            f();
        }
    }

    fn at_rename(f: impl FnOnce() + 'static) {
        HOOK.with(|h| *h.borrow_mut() = Some(Box::new(f)));
    }

    /// `dots/a.toml` and `dots/b.toml`, for the vdirs `a` and `b`, and `home/config.toml`, a
    /// relative link to the first.
    struct Env {
        dir: tempfile::TempDir,
    }

    impl Env {
        fn new() -> Env {
            let e = Env {
                dir: tempfile::tempdir().unwrap(),
            };
            for d in ["a", "b", "home", "dots"] {
                fs::create_dir(e.at(d)).unwrap();
            }
            for n in ["a", "b"] {
                fs::write(e.at(&format!("dots/{n}.toml")), e.text(n)).unwrap();
            }
            symlink("../dots/a.toml", e.cfg()).unwrap();
            e
        }
        fn at(&self, p: &str) -> PathBuf {
            self.dir.path().join(p)
        }
        fn cfg(&self) -> PathBuf {
            self.at("home/config.toml")
        }
        fn text(&self, vdir: &str) -> String {
            format!("vdir = {:?}\n", self.at(vdir).to_str().unwrap())
        }
        fn read(&self, p: &str) -> String {
            fs::read_to_string(self.at(p)).unwrap()
        }
        fn add(&self) -> io::Result<Config> {
            edit(&self.cfg(), &self.at("a"), |t| Ok(format!("{t}# more\n")))
        }
        fn names(&self, d: &str) -> Vec<String> {
            let mut v: Vec<_> = fs::read_dir(self.at(d))
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            v.sort();
            v
        }
    }

    #[test]
    fn a_relative_link_stays_and_nothing_else_appears_beside_its_target() {
        let e = Env::new();
        e.add().unwrap();
        assert_eq!(fs::read_link(e.cfg()).unwrap(), Path::new("../dots/a.toml"));
        assert_eq!(e.read("dots/a.toml"), e.text("a") + "# more\n");
        assert_eq!(e.names("dots"), ["a.toml", "b.toml"]);
    }

    #[test]
    fn an_absolute_chain_of_links_is_followed() {
        let e = Env::new();
        fs::remove_file(e.cfg()).unwrap();
        symlink(e.at("dots/a.toml"), e.at("dots/mid")).unwrap();
        symlink(e.at("dots/mid"), e.cfg()).unwrap();
        e.add().unwrap();
        assert!(e.read("dots/a.toml").ends_with("# more\n"));
        assert_eq!(fs::read_link(e.cfg()).unwrap(), e.at("dots/mid"));
    }

    #[test]
    fn a_link_switched_before_the_replacement_changes_neither_file() {
        let e = Env::new();
        let (cfg, b) = (e.cfg(), e.at("dots/b.toml"));
        at_rename(move || {
            fs::remove_file(&cfg).unwrap();
            symlink(b, &cfg).unwrap();
        });
        assert_eq!(e.add().unwrap_err().to_string(), CHANGED);
        assert_eq!(e.read("dots/a.toml"), e.text("a"));
        assert_eq!(e.read("dots/b.toml"), e.text("b"));
        assert_eq!(e.names("dots"), ["a.toml", "b.toml"]);
    }

    #[test]
    fn a_link_to_another_accounts_file_is_refused() {
        let e = Env::new();
        fs::remove_file(e.cfg()).unwrap();
        symlink("../dots/b.toml", e.cfg()).unwrap();
        assert!(e.add().unwrap_err().to_string().contains("different vdir"));
        assert_eq!(e.read("dots/b.toml"), e.text("b"));
    }

    #[test]
    fn an_edit_made_before_the_replacement_is_kept() {
        let e = Env::new();
        let (a, new) = (e.at("dots/a.toml"), e.text("a") + "# by hand\n");
        let text = new.clone();
        at_rename(move || fs::write(a, text).unwrap());
        assert!(e.add().is_err());
        assert_eq!(e.read("dots/a.toml"), new);
    }

    #[test]
    fn permissions_changed_meanwhile_are_not_undone() {
        let e = Env::new();
        let a = e.at("dots/a.toml");
        fs::set_permissions(&a, fs::Permissions::from_mode(0o644)).unwrap();
        let before = e.read("dots/a.toml");
        let path = a.clone();
        at_rename(move || fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap());
        assert_eq!(e.add().unwrap_err().to_string(), CHANGED);
        assert_eq!(fs::metadata(&a).unwrap().mode() & 0o777, 0o600);
        assert_eq!(e.read("dots/a.toml"), before);
    }

    #[test]
    fn the_mode_is_kept_and_a_read_only_file_is_refused() {
        let e = Env::new();
        let a = e.at("dots/a.toml");
        let mode = |m| fs::set_permissions(&a, fs::Permissions::from_mode(m)).unwrap();
        mode(0o600);
        e.add().unwrap();
        assert_eq!(fs::metadata(&a).unwrap().mode() & 0o777, 0o600);
        mode(0o444);
        if OpenOptions::new().write(true).open(&a).is_ok() {
            return; // Root writes to anything.
        }
        let before = e.read("dots/a.toml");
        assert!(e.add().unwrap_err().to_string().starts_with("cannot write"));
        assert_eq!(e.read("dots/a.toml"), before);
    }

    #[test]
    fn a_linked_lock_a_missing_file_and_a_broken_result_are_refused() {
        let e = Env::new();
        let bad = edit(&e.cfg(), &e.at("a"), |t| Ok(format!("{t}nonsense = 1\n")));
        assert!(bad.is_err());
        fs::remove_file(e.at("home").join(LOCK)).unwrap();
        symlink(e.at("dots/b.toml"), e.at("home").join(LOCK)).unwrap();
        assert!(e.add().unwrap_err().to_string().contains("lock"));
        assert_eq!(e.read("dots/a.toml"), e.text("a"));
        fs::remove_file(e.at("dots/a.toml")).unwrap();
        assert!(
            e.add()
                .unwrap_err()
                .to_string()
                .contains("no configuration")
        );
    }

    #[test]
    fn a_whole_write_needs_the_bytes_it_was_planned_on() {
        let e = Env::new();
        assert!(write(&e.cfg(), None, "x").is_err());
        assert!(write(&e.cfg(), Some(b"old"), "x").is_err());
        write(&e.cfg(), Some(e.text("a").as_bytes()), "x").unwrap();
        assert_eq!(e.read("dots/a.toml"), "x");
        // A link whose target is not there yet, in a directory that is not there either.
        let new = e.at("new/config.toml");
        fs::create_dir(e.at("new")).unwrap();
        symlink("../later/c.toml", &new).unwrap();
        write(&new, None, "y").unwrap();
        assert_eq!(e.read("later/c.toml"), "y");
    }
}
