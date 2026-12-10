//! The disk steps under the Kite access token file `<dir>/kite_token` (ADR 0002).
//!
//! A child module of `secrets`, sharing its file checks. Nothing here logs: a failure is returned
//! as the rule that refused, never contents, a path or I/O error text. The caller must not run
//! `save` or `clear` twice at once, because both touch the same files.

#![cfg_attr(
    not(test),
    expect(dead_code, reason = "called by FileTokenStore in slice 4b")
)]

use super::{Rule, sys};

/// Temp file of an atomic save; the name is fixed.
const TEMP_FILE: &str = "kite_token.tmp";
const TOKEN_FILE: &str = "kite_token";

/// A failed save: the first rule, and a second one when the temp file could not be removed.
#[derive(Debug)]
struct SaveFailure {
    rule: Rule,
    cleanup: Option<Rule>,
}

impl From<Rule> for SaveFailure {
    fn from(rule: Rule) -> Self {
        Self {
            rule,
            cleanup: None,
        }
    }
}

#[cfg(unix)]
mod disk {
    use std::fs::{self, DirBuilder, File, OpenOptions};
    use std::io::{self, Write};
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    use std::path::Path;

    use rustix::fs::OFlags;

    use super::{Rule, SaveFailure, TEMP_FILE, TOKEN_FILE, sys};

    /// The file system steps of `save` and `clear`, replaceable by tests to fail one of them.
    pub(super) trait Ops: Send + Sync {
        /// A new file, 0600 from its first instant; never an existing file or a link.
        fn create(&self, path: &Path) -> io::Result<File> {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .custom_flags(OFlags::NOFOLLOW.bits().cast_signed())
                .open(path)
        }
        fn write(&self, file: &mut File, body: &[u8]) -> io::Result<()> {
            file.write_all(body)
        }
        fn sync(&self, file: &File) -> io::Result<()> {
            file.sync_all()
        }
        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            fs::rename(from, to)
        }
        fn sync_dir(&self, dir: &Path) -> io::Result<()> {
            File::open(dir)?.sync_all()
        }
        /// Remove a file, or a link itself; one that is already gone is fine.
        fn remove(&self, path: &Path) -> io::Result<()> {
            match fs::remove_file(path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                other => other,
            }
        }
    }

    pub(super) struct RealOps;
    impl Ops for RealOps {}

    /// Temp file born 0600, write, fsync, rename over the token, fsync the directory.
    pub(super) fn save(dir: &Path, body: &[u8], ops: &dyn Ops) -> Result<(), SaveFailure> {
        let full = std::path::absolute(dir).map_err(|_| Rule::Io)?;
        let missing = full.ancestors().take_while(|d| !d.exists()).count();
        match sys::check_dir(dir) {
            Err(Rule::Missing) => {
                DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(dir)
                    .map_err(|_| Rule::Io)?;
                sys::check_dir(dir)?;
            }
            other => other?,
        }
        let temp = dir.join(TEMP_FILE);
        // A leftover temp is never reused: its mode or link target is not ours to trust.
        ops.remove(&temp).map_err(|_| Rule::Io)?;
        let mut file = ops.create(&temp).map_err(|_| Rule::Io)?;
        let moved = ops
            .write(&mut file, body)
            .and_then(|()| ops.sync(&file))
            .and_then(|()| ops.rename(&temp, &dir.join(TOKEN_FILE)));
        if moved.is_err() {
            return Err(SaveFailure {
                rule: Rule::Io,
                cleanup: ops.remove(&temp).err().map(|_| Rule::Io),
            });
        }
        // The new token is in place; a failure here still means "not saved" to the caller.
        // The parent is synced every time (a retry must not skip it), higher ones when created.
        for synced in full.ancestors().take(missing.max(1) + 1) {
            ops.sync_dir(synced).map_err(|_| Rule::Io)?;
        }
        Ok(())
    }

    /// Remove the token. No mode checks (this is the way out of a wide directory or file), but a
    /// linked directory is refused. The directory is synced even when the file was already gone,
    /// so a retry after a failed sync cannot report an unsynced removal as done.
    pub(super) fn clear(dir: &Path, ops: &dyn Ops) -> Result<(), Rule> {
        match sys::real_dir(dir) {
            Err(Rule::Missing) => return Ok(()),
            other => other?,
        };
        ops.remove(&dir.join(TOKEN_FILE)).map_err(|_| Rule::Io)?;
        ops.sync_dir(dir).map_err(|_| Rule::Io)
    }
}

/// No permission checks exist here, so every call is refused.
#[cfg(not(unix))]
mod disk {
    use std::path::Path;

    use super::{Rule, SaveFailure};

    pub(super) trait Ops: Send + Sync {}
    pub(super) struct RealOps;
    impl Ops for RealOps {}

    pub(super) fn save(_: &Path, _: &[u8], _: &dyn Ops) -> Result<(), SaveFailure> {
        Err(Rule::Io.into())
    }
    pub(super) fn clear(_: &Path, _: &dyn Ops) -> Result<(), Rule> {
        Err(Rule::Io)
    }
}

#[cfg(unix)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[cfg(test)]
#[path = "tests/token_disk.rs"]
mod disk_tests;
