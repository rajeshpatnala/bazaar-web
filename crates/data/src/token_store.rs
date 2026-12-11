//! The file [`TokenStore`] (ADR 0002): the Kite access token in `<dir>/kite_token`.
//!
//! A child module of `secrets`, sharing its file checks. A refusal is logged as the file name and
//! the rule, never contents, a path or I/O error text, to the caller's log subscriber, even when
//! the caller has stopped waiting. The disk steps in `disk` log nothing.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use bazaar_core::clock::Clock;
use bazaar_core::ports::{TokenError, TokenStore};
use bazaar_core::secret::{AccessToken, Secret};
use chrono::DateTime;
use chrono_tz::Asia::Kolkata;

use super::{MAX_BYTES, Rule, sys};

/// Temp file of an atomic save; fixed, and only touched under the write lock.
pub const TEMP_FILE: &str = "kite_token.tmp";
const TOKEN_FILE: &str = "kite_token";
const VERSION: u64 = 1;

/// One process-wide lock for `save`, `clear` and `set_secret`. The blocking work owns the guard,
/// so a dropped future cannot let a later call overtake a write that is still running.
pub(super) static WRITE_LOCK: LazyLock<Arc<tokio::sync::Mutex<()>>> = LazyLock::new(Arc::default);

/// Why the token was refused: a file check, or the content of a file that passed them.
#[derive(Debug, Clone, Copy)]
enum Refusal {
    File(Rule),
    BadJson,
    Version,
    BadExpiresAt,
    MissingField,
}

impl From<Rule> for Refusal {
    fn from(rule: Rule) -> Self {
        Self::File(rule)
    }
}

/// Log the refusing rule and map it to the port's error: `Corrupt` when the content is wrong,
/// `Unavailable` when the file cannot be trusted, read or written.
fn refuse(refusal: impl Into<Refusal>) -> TokenError {
    use TokenError::{Corrupt, Unavailable};
    let (rule, error) = match refusal.into() {
        Refusal::File(Rule::Missing) => ("missing", Unavailable),
        Refusal::File(Rule::Symlink) => ("symlink", Unavailable),
        Refusal::File(Rule::NotRegular) => ("not_regular", Unavailable),
        Refusal::File(Rule::Owner) => ("owner", Unavailable),
        Refusal::File(Rule::FileMode) => ("file_mode", Unavailable),
        Refusal::File(Rule::DirMode) => ("dir_mode", Unavailable),
        Refusal::File(Rule::Io) => ("io", Unavailable),
        Refusal::File(Rule::TooLarge) => ("too_large", Corrupt),
        Refusal::File(Rule::NotUtf8) => ("not_utf8", Corrupt),
        Refusal::File(Rule::Blank) => ("blank_token", Corrupt),
        Refusal::BadJson => ("bad_json", Corrupt),
        Refusal::Version => ("version", Corrupt),
        Refusal::BadExpiresAt => ("bad_expires_at", Corrupt),
        Refusal::MissingField => ("missing_field", Corrupt),
    };
    tracing::warn!(file = TOKEN_FILE, rule, "kite token refused");
    error
}

/// The access token in `<dir>/kite_token`.
pub struct FileTokenStore {
    dir: PathBuf,
    clock: Arc<dyn Clock>,
    ops: Arc<dyn disk::Ops>,
}

impl fmt::Debug for FileTokenStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileTokenStore").finish_non_exhaustive()
    }
}

impl FileTokenStore {
    /// `dir` is the secrets directory, whose parent must exist; `clock` decides whether a stored
    /// token has expired.
    pub fn new(dir: PathBuf, clock: Arc<dyn Clock>) -> Self {
        Self {
            dir,
            clock,
            ops: Arc::new(disk::RealOps),
        }
    }
}

/// The stored token, expired or not; `None` when there is no directory or no file.
fn read_token(dir: &Path) -> Result<Option<AccessToken>, Refusal> {
    let bytes = match sys::check_dir(dir).and_then(|()| sys::read_file(&dir.join(TOKEN_FILE))) {
        Err(Rule::Missing) => return Ok(None),
        other => other?,
    };
    parse_token(bytes).map(Some)
}

/// Parser errors are dropped on purpose: their text can quote the value.
fn parse_token(bytes: Vec<u8>) -> Result<AccessToken, Refusal> {
    let text = String::from_utf8(bytes).map_err(|_| Rule::NotUtf8)?;
    let json: serde_json::Value = serde_json::from_str(&text).map_err(|_| Refusal::BadJson)?;
    let json = json.as_object().ok_or(Refusal::BadJson)?;
    let field = |name| json.get(name).ok_or(Refusal::MissingField);
    if field("version")?.as_u64() != Some(VERSION) {
        return Err(Refusal::Version);
    }
    let token = field("access_token")?.as_str();
    let token = Secret::new(token.ok_or(Refusal::MissingField)?.to_owned());
    if token.is_blank() {
        return Err(Rule::Blank.into());
    }
    let expires_at = field("expires_at")?
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .ok_or(Refusal::BadExpiresAt)?;
    Ok(AccessToken::new(token, expires_at.with_timezone(&Kolkata)))
}

/// Run `work` on the blocking pool under the caller's log subscriber, so a refusal it logs is not
/// lost when the caller drops this future.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, TokenError> + Send + 'static,
) -> Result<T, TokenError> {
    let log = tracing::dispatcher::get_default(Clone::clone);
    tokio::task::spawn_blocking(move || tracing::dispatcher::with_default(&log, work))
        .await
        .map_err(|_| refuse(Rule::Io))?
}

/// [`blocking`] while `work` owns the write lock.
async fn locked(
    work: impl FnOnce() -> Result<(), TokenError> + Send + 'static,
) -> Result<(), TokenError> {
    let guard = Arc::clone(&WRITE_LOCK).lock_owned().await;
    blocking(move || {
        let _guard = guard;
        work()
    })
    .await
}

impl TokenStore for FileTokenStore {
    async fn load(&self) -> Result<Option<AccessToken>, TokenError> {
        let dir = self.dir.clone();
        let token = blocking(move || read_token(&dir).map_err(refuse)).await?;
        Ok(token.filter(|t| t.is_valid_at(self.clock.now_ist())))
    }

    async fn save(&self, token: &AccessToken) -> Result<(), TokenError> {
        // What `load` would refuse is never written over a good token.
        if token.secret().is_blank() {
            return Err(refuse(Rule::Blank));
        }
        let body = serde_json::json!({
            "version": VERSION,
            "access_token": token.secret().expose(),
            "expires_at": token.expires_at().with_timezone(&Kolkata).to_rfc3339(),
        })
        .to_string();
        if body.len() as u64 > MAX_BYTES {
            return Err(refuse(Rule::TooLarge));
        }
        let (dir, ops) = (self.dir.clone(), Arc::clone(&self.ops));
        locked(move || {
            disk::save(&dir, body.as_bytes(), ops.as_ref()).map_err(|failure| {
                let error = refuse(failure.rule);
                // A second line: the temp file, holding a token, may still be there.
                failure.cleanup.map(refuse);
                error
            })
        })
        .await
    }

    async fn clear(&self) -> Result<(), TokenError> {
        let (dir, ops) = (self.dir.clone(), Arc::clone(&self.ops));
        locked(move || disk::clear(&dir, ops.as_ref()).map_err(refuse)).await
    }
}

/// A failed save: the first rule, and a second one when the temp file could not be removed.
#[derive(Debug)]
pub(super) struct SaveFailure {
    pub(super) rule: Rule,
    pub(super) cleanup: Option<Rule>,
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
pub(super) mod disk {
    use std::fs::{self, DirBuilder, File, OpenOptions};
    use std::io::{self, Write};
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    use std::path::Path;

    use rustix::fs::OFlags;

    use super::{Rule, SaveFailure, TEMP_FILE, TOKEN_FILE, sys};

    /// The file system steps of `save` and `clear`, replaceable by tests to fail one of them.
    pub(in crate::secrets) trait Ops: Send + Sync {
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

    pub(in crate::secrets) struct RealOps;
    impl Ops for RealOps {}

    /// [`save_as`] the token file.
    pub(super) fn save(dir: &Path, body: &[u8], ops: &dyn Ops) -> Result<(), SaveFailure> {
        save_as(dir, TOKEN_FILE, TEMP_FILE, body, ops)
    }

    /// A target that is absent or a regular file; a link or anything else is refused.
    pub(in crate::secrets) fn check_target(path: &Path) -> Result<(), Rule> {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_symlink() => Err(Rule::Symlink),
            Ok(meta) if !meta.is_file() => Err(Rule::NotRegular),
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(Rule::Io),
            _ => Ok(()),
        }
    }

    /// Temp file born 0600, write, fsync, rename over `name`, fsync the directory.
    pub(in crate::secrets) fn save_as(
        dir: &Path,
        name: &str,
        temp: &str,
        body: &[u8],
        ops: &dyn Ops,
    ) -> Result<(), SaveFailure> {
        let full = std::path::absolute(dir).map_err(|_| Rule::Io)?;
        match sys::check_dir(dir) {
            Err(Rule::Missing) => {
                DirBuilder::new()
                    .mode(0o700)
                    .create(dir)
                    .map_err(|_| Rule::Io)?;
                sys::check_dir(dir)?;
            }
            other => other?,
        }
        let temp = dir.join(temp);
        // A leftover temp is never reused: its mode or link target is not ours to trust.
        ops.remove(&temp).map_err(|_| Rule::Io)?;
        let mut file = ops.create(&temp).map_err(|_| Rule::Io)?;
        let moved = ops
            .write(&mut file, body)
            .and_then(|()| ops.sync(&file))
            .and_then(|()| ops.rename(&temp, &dir.join(name)));
        if moved.is_err() {
            return Err(SaveFailure {
                rule: Rule::Io,
                cleanup: ops.remove(&temp).err().map(|_| Rule::Io),
            });
        }
        // The file is in place, but a failed sync of its directory or the parent is "not saved".
        for synced in full.ancestors().take(2) {
            ops.sync_dir(synced).map_err(|_| Rule::Io)?;
        }
        Ok(())
    }

    /// Remove the token, and a temp file a crashed save left holding one. No mode checks (this is
    /// the way out of a wide directory or file), but a linked directory is refused. The directory
    /// is synced even when the files were already gone, so a retry after a failed sync cannot
    /// report an unsynced removal as done.
    pub(super) fn clear(dir: &Path, ops: &dyn Ops) -> Result<(), Rule> {
        match sys::real_dir(dir) {
            Err(Rule::Missing) => return Ok(()),
            other => other?,
        };
        for name in [TOKEN_FILE, TEMP_FILE] {
            ops.remove(&dir.join(name)).map_err(|_| Rule::Io)?;
        }
        ops.sync_dir(dir).map_err(|_| Rule::Io)
    }
}

/// No permission checks exist here, so every call is refused.
#[cfg(not(unix))]
pub(super) mod disk {
    use std::path::Path;

    use super::{Rule, SaveFailure};

    pub(in crate::secrets) trait Ops: Send + Sync {}
    pub(in crate::secrets) struct RealOps;
    impl Ops for RealOps {}

    pub(in crate::secrets) fn check_target(_: &Path) -> Result<(), Rule> {
        Err(Rule::Io)
    }
    pub(in crate::secrets) fn save_as(
        _: &Path,
        _: &str,
        _: &str,
        _: &[u8],
        _: &dyn Ops,
    ) -> Result<(), SaveFailure> {
        Err(Rule::Io.into())
    }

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

#[cfg(unix)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[cfg(test)]
#[path = "tests/token_store.rs"]
mod tests;

#[cfg(unix)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[cfg(test)]
#[path = "tests/secret_write.rs"]
mod write_tests;
