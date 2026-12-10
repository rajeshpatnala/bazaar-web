//! The token file's disk steps, with forced file system failures. Temp dirs only.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::disk::{self, Ops, RealOps};
use super::{Rule, TEMP_FILE, TOKEN_FILE};

const OLD: &[u8] = b"old-token-body";
const NEW: &[u8] = b"new-token-body";

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Step {
    Create,
    Write,
    Sync,
    Rename,
    SyncDir,
}

/// Real file operations with one step failing, and optionally the temp removal after it.
pub(super) struct Failing {
    step: Step,
    cleanup_too: bool,
    failed: AtomicBool,
}

impl Failing {
    pub(super) fn at(step: Step, cleanup_too: bool) -> Self {
        Self {
            step,
            cleanup_too,
            failed: false.into(),
        }
    }

    fn hit(&self, step: Step) -> io::Result<()> {
        if self.step != step {
            return Ok(());
        }
        self.failed.store(true, Ordering::SeqCst);
        Err(io::Error::other("forced"))
    }
}

impl Ops for Failing {
    fn create(&self, path: &Path) -> io::Result<File> {
        self.hit(Step::Create)?;
        RealOps.create(path)
    }
    fn write(&self, file: &mut File, body: &[u8]) -> io::Result<()> {
        // A partial write is the worst case.
        RealOps.write(file, &body[..body.len() / 2])?;
        self.hit(Step::Write)?;
        RealOps.write(file, &body[body.len() / 2..])
    }
    fn sync(&self, file: &File) -> io::Result<()> {
        self.hit(Step::Sync)?;
        RealOps.sync(file)
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.hit(Step::Rename)?;
        RealOps.rename(from, to)
    }
    fn sync_dir(&self, dir: &Path) -> io::Result<()> {
        self.hit(Step::SyncDir)?;
        RealOps.sync_dir(dir)
    }
    fn remove(&self, path: &Path) -> io::Result<()> {
        if self.cleanup_too && self.failed.load(Ordering::SeqCst) {
            return Err(io::Error::other("forced cleanup"));
        }
        RealOps.remove(path)
    }
}

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn mode_of(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
}

/// Also true for a dangling link, which `Path::exists` would miss.
fn present(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn secrets_dir() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("secrets");
    fs::create_dir(&dir).unwrap();
    chmod(&dir, 0o700);
    (tmp, dir)
}

/// A secrets directory already holding the old token.
fn with_old_token() -> (tempfile::TempDir, PathBuf) {
    let (tmp, dir) = secrets_dir();
    disk::save(&dir, OLD, &RealOps).unwrap();
    (tmp, dir)
}

fn assert_old_kept(step: Step) {
    let (_tmp, dir) = with_old_token();
    let failure = disk::save(&dir, NEW, &Failing::at(step, false)).unwrap_err();
    assert_eq!(failure.rule, Rule::Io);
    assert_eq!(failure.cleanup, None);
    assert_eq!(fs::read(dir.join(TOKEN_FILE)).unwrap(), OLD);
    assert!(!present(&dir.join(TEMP_FILE)), "temp left behind");
}

#[test]
fn ac42_failed_create_keeps_old_token() {
    assert_old_kept(Step::Create);
}

#[test]
fn ac42_failed_write_keeps_old_token() {
    assert_old_kept(Step::Write);
}

#[test]
fn ac42_failed_fsync_keeps_old_token() {
    assert_old_kept(Step::Sync);
}

#[test]
fn ac42_failed_rename_keeps_old_token() {
    assert_old_kept(Step::Rename);
}

/// After the rename the old bytes are gone by design: the new token is whole, and save fails.
#[test]
fn ac42_failed_dir_fsync_keeps_old_token() {
    let (_tmp, dir) = with_old_token();
    let failure = disk::save(&dir, NEW, &Failing::at(Step::SyncDir, false)).unwrap_err();
    assert_eq!(failure.rule, Rule::Io);
    assert_eq!(failure.cleanup, None);
    assert_eq!(fs::read(dir.join(TOKEN_FILE)).unwrap(), NEW);
    assert_eq!(mode_of(&dir.join(TOKEN_FILE)), 0o600);
    assert!(!present(&dir.join(TEMP_FILE)));
}

#[test]
fn ac42_failed_cleanup_keeps_first_error() {
    let (_tmp, dir) = with_old_token();
    let failure = disk::save(&dir, NEW, &Failing::at(Step::Write, true)).unwrap_err();
    assert_eq!(failure.rule, Rule::Io);
    assert_eq!(failure.cleanup, Some(Rule::Io));
    assert_eq!(fs::read(dir.join(TOKEN_FILE)).unwrap(), OLD);
    assert!(present(&dir.join(TEMP_FILE)), "the removal did not fail");
}

/// Also on the retry, when the file is already gone: still not reported as cleared.
#[test]
fn ac45_failed_dir_fsync_on_clear_is_error() {
    let (_tmp, dir) = with_old_token();
    let failing = Failing::at(Step::SyncDir, false);
    assert_eq!(disk::clear(&dir, &failing), Err(Rule::Io), "first");
    assert!(!present(&dir.join(TOKEN_FILE)));
    assert_eq!(disk::clear(&dir, &failing), Err(Rule::Io), "retry");
}

#[test]
fn ac48_clear_removes_only_token() {
    let (_tmp, dir) = with_old_token();
    let other = dir.join("kite_api_key");
    fs::write(&other, b"other-bytes").unwrap();
    chmod(&other, 0o600);
    assert_eq!(disk::clear(&dir, &RealOps), Ok(()));
    assert!(!present(&dir.join(TOKEN_FILE)));
    assert_eq!(fs::read(&other).unwrap(), b"other-bytes");
}

#[test]
fn ac48_clear_refuses_linked_dir() {
    let (tmp, dir) = with_old_token();
    let link = tmp.path().join("link");
    symlink(&dir, &link).unwrap();
    assert_eq!(disk::clear(&link, &RealOps), Err(Rule::Symlink));
    assert_eq!(fs::read(dir.join(TOKEN_FILE)).unwrap(), OLD);
}

struct FailSyncOf(PathBuf);
impl Ops for FailSyncOf {
    fn sync_dir(&self, dir: &Path) -> io::Result<()> {
        if dir == self.0 {
            return Err(io::Error::other("forced"));
        }
        RealOps.sync_dir(dir)
    }
}

#[test]
fn save_missing_parent_dir_returns_io() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("a/secrets");
    let failure = disk::save(&dir, NEW, &RealOps).unwrap_err();
    assert_eq!(failure.rule, Rule::Io);
    assert!(!present(&tmp.path().join("a")), "parent was created");
}

/// The token directory and its parent are synced on every save: when made, and on a retry.
#[test]
fn ac48_failed_parent_fsync_is_error() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("secrets");
    for synced in [tmp.path(), tmp.path(), &dir] {
        let failure = disk::save(&dir, NEW, &FailSyncOf(synced.into())).unwrap_err();
        assert_eq!(failure.rule, Rule::Io, "{synced:?}");
    }
}

/// The umask is process-wide; it only widens here, and is restored before anything can panic.
#[test]
fn ac42_open_helper_born_0600_under_umask_000() {
    let (_tmp, dir) = secrets_dir();
    let before = rustix::process::umask(rustix::fs::Mode::empty());
    let file = RealOps.create(&dir.join(TEMP_FILE));
    rustix::process::umask(before);
    let mode = file.unwrap().metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o7777, 0o600);
}

/// Save over whatever `leave` put at the temp path.
fn assert_stale_temp_replaced(dir: &Path, leave: impl FnOnce(&Path)) {
    leave(&dir.join(TEMP_FILE));
    disk::save(dir, NEW, &RealOps).unwrap();
    let token = dir.join(TOKEN_FILE);
    assert!(fs::symlink_metadata(&token).unwrap().is_file());
    assert_eq!(mode_of(&token), 0o600);
    assert_eq!(fs::read(&token).unwrap(), NEW);
    assert!(!present(&dir.join(TEMP_FILE)));
}

#[test]
fn ac48_stale_temp_removed_before_create() {
    let (_tmp, dir) = with_old_token();
    assert_stale_temp_replaced(&dir, |temp| {
        fs::write(temp, b"stale").unwrap();
        chmod(temp, 0o644);
    });

    let (tmp, dir) = with_old_token();
    let victim = tmp.path().join("victim");
    fs::write(&victim, b"victim-bytes").unwrap();
    chmod(&victim, 0o644);
    assert_stale_temp_replaced(&dir, |temp| symlink(&victim, temp).unwrap());
    assert_eq!(fs::read(&victim).unwrap(), b"victim-bytes");
    assert_eq!(mode_of(&victim), 0o644);
}

/// The create step refuses what is there by itself, without the removal before it.
#[test]
fn ac48_create_refuses_existing_file_or_link() {
    let (tmp, dir) = secrets_dir();
    let existing = dir.join("existing");
    fs::write(&existing, b"keep").unwrap();
    let error = RealOps.create(&existing).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&existing).unwrap(), b"keep");

    let target = tmp.path().join("not-there");
    let link = dir.join("dangling");
    symlink(&target, &link).unwrap();
    let error = RealOps.create(&link).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert!(!present(&target), "created through the link");
}
