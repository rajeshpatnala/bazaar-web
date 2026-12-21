//! The data-folder lock (AC-35): one process at a time may use the database folder. The lock is
//! an exclusive advisory `flock` on a file inside the canonical data directory, held by the
//! [`DataDirLock`] value until it is dropped, and released by the OS when the process dies. The
//! lock file is never deleted (a stale file from a dead process is simply free).
//!
//! Every opener of the store goes through [`open_locked_store`] (or, when the caller already holds
//! the lock, [`open_store_under`]): the lock is taken BEFORE the database is opened, so a second
//! server or checkpoint command is refused before any migration, restore, reconcile or catch-up
//! write. Any lock error other than "held" also refuses: nothing ever runs unlocked.

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};

use bazaar_core::ports::RepoError;
use bazaar_store::SqliteStore;
use thiserror::Error;

/// Name of the lock file inside the data directory.
pub const LOCK_FILE: &str = ".bazaar.lock";

/// Why the lock was not taken. The texts are fixed: no paths, no env values.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum LockError {
    /// Another handle (this or another process) holds the lock.
    #[error(
        "data_dir_locked: another Bazaar process (the server or a checkpoint command) is using \
         this data folder; stop it first, then run this again"
    )]
    Held,
    /// The lock could not be taken for any other reason (missing folder, no permission, a
    /// filesystem without locks). The run is refused, never carried on unlocked.
    #[error(
        "data_dir_lock_unavailable: the data folder could not be locked ({0:?}); check that the \
         folder exists and is writable, then run this again; nothing was started"
    )]
    Io(io::ErrorKind),
}

/// The held lock. Dropping it releases the lock.
#[derive(Debug)]
pub struct DataDirLock {
    _file: File,
    dir: PathBuf,
}

impl DataDirLock {
    /// Take the lock on `data_dir` (canonicalised first, so a symlink or a dotted path shares the
    /// lock with the real path). Creates only the lock file; a missing directory is `Io`.
    ///
    /// # Errors
    /// [`LockError::Held`] when another handle holds it; [`LockError::Io`] on any other failure.
    pub fn acquire(data_dir: &Path) -> Result<Self, LockError> {
        Self::acquire_with(data_dir, File::try_lock)
    }

    /// [`Self::acquire`] with the lock call injected, so a test can fake a filesystem without
    /// lock support. Production code passes `File::try_lock`.
    ///
    /// # Errors
    /// As [`Self::acquire`].
    pub fn acquire_with(
        data_dir: &Path,
        locker: impl FnOnce(&File) -> Result<(), TryLockError>,
    ) -> Result<Self, LockError> {
        let dir = std::fs::canonicalize(data_dir).map_err(|e| LockError::Io(e.kind()))?;
        let mut opts = OpenOptions::new();
        opts.create(true).truncate(false).write(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let file = opts
            .open(dir.join(LOCK_FILE))
            .map_err(|e| LockError::Io(e.kind()))?;
        match locker(&file) {
            Ok(()) => Ok(Self { _file: file, dir }),
            Err(TryLockError::WouldBlock) => Err(LockError::Held),
            Err(TryLockError::Error(e)) => Err(LockError::Io(e.kind())),
        }
    }

    /// The canonical data directory this lock covers.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

/// Why a locked open failed.
#[derive(Debug, Error)]
pub enum OpenLockedError {
    /// The lock was not taken; the database was not opened.
    #[error(transparent)]
    Lock(#[from] LockError),
    /// The lock is held but the verified open failed.
    #[error("store: {0}")]
    Store(#[from] RepoError),
}

/// A verified store and the lock that covers it. Keep both alive for as long as the store is used.
#[derive(Debug)]
pub struct LockedStore {
    pub store: SqliteStore,
    pub lock: DataDirLock,
}

/// The one lock-taking open: lock the folder that holds `db`, then open the verified store.
///
/// # Errors
/// [`OpenLockedError::Lock`] before the database is touched; [`OpenLockedError::Store`] when the
/// verified open refuses.
pub async fn open_locked_store(db: &Path) -> Result<LockedStore, OpenLockedError> {
    open_locked_store_with(db, File::try_lock).await
}

/// [`open_locked_store`] with the lock call injected (test seam for an unsupported filesystem).
///
/// # Errors
/// As [`open_locked_store`].
pub async fn open_locked_store_with(
    db: &Path,
    locker: impl FnOnce(&File) -> Result<(), TryLockError>,
) -> Result<LockedStore, OpenLockedError> {
    let dir = db.parent().filter(|p| !p.as_os_str().is_empty());
    let lock = DataDirLock::acquire_with(dir.unwrap_or_else(|| Path::new(".")), locker)?;
    let store = open_store_under(&lock, db).await?;
    Ok(LockedStore { store, lock })
}

/// Open the plain (non-anchored) store for the offline tools that write the master or report on
/// it (`import-instruments`, `check-connections`) with the lock held, so they cannot migrate or
/// write beside a running server.
///
/// # Errors
/// As [`open_locked_store`].
pub async fn open_plain_locked(db: &Path) -> Result<(SqliteStore, DataDirLock), OpenLockedError> {
    let dir = db.parent().filter(|p| !p.as_os_str().is_empty());
    let lock = DataDirLock::acquire(dir.unwrap_or_else(|| Path::new(".")))?;
    let store = SqliteStore::open(db).await?;
    Ok((store, lock))
}

/// Open the store read-only, with no lock: a read-only WAL reader neither migrates nor writes, so
/// it cannot race the server's single writer (`backtest` reads stored bars this way).
///
/// # Errors
/// The store's `RepoError`.
pub async fn open_read_only_unlocked(db: &Path) -> Result<SqliteStore, RepoError> {
    SqliteStore::open_read_only(db).await
}

/// Open the verified store while the caller holds `lock` (the guard is taken by type, so no
/// caller can open without one).
///
/// # Errors
/// The store's `RepoError`.
pub async fn open_store_under(_lock: &DataDirLock, db: &Path) -> Result<SqliteStore, RepoError> {
    crate::compose::open_store(db).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unsupported(_: &File) -> Result<(), TryLockError> {
        Err(TryLockError::Error(io::ErrorKind::Unsupported.into()))
    }

    #[test]
    fn an_unsupported_filesystem_is_a_lock_error_not_held() {
        let dir = tempfile::tempdir().unwrap();
        let r = DataDirLock::acquire_with(dir.path(), unsupported);
        assert_eq!(r.unwrap_err(), LockError::Io(io::ErrorKind::Unsupported));
    }

    #[tokio::test]
    async fn lock_error_refuses_and_never_opens_the_database() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join(crate::commands::DB_FILE);
        let r = open_locked_store_with(&db, unsupported).await;
        assert!(matches!(r, Err(OpenLockedError::Lock(LockError::Io(_)))));
        let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(names.len(), 1, "only the lock file exists, no database");
        assert!(!db.exists());
    }

    #[tokio::test]
    async fn a_lock_file_path_that_is_a_directory_refuses_with_a_lock_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(LOCK_FILE)).unwrap();
        let db = dir.path().join(crate::commands::DB_FILE);
        let r = open_locked_store(&db).await;
        assert!(matches!(r, Err(OpenLockedError::Lock(LockError::Io(_)))));
        assert!(!db.exists());
    }

    #[tokio::test]
    async fn a_held_lock_refuses_before_the_database_is_created() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join(crate::commands::DB_FILE);
        let _held = DataDirLock::acquire(dir.path()).unwrap();
        let r = open_locked_store(&db).await;
        assert!(matches!(r, Err(OpenLockedError::Lock(LockError::Held))));
        assert!(!db.exists());
    }
}
