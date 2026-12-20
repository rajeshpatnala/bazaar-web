//! F10 slice 10, slice 7, AC-35: the data-folder lock. Temp dirs and real handles only.
//!
//! Names assumed (the developer meets them): `bazaar_cli::data_lock::{DataDirLock, LockError}`,
//! `DataDirLock::acquire(&Path) -> Result<DataDirLock, LockError>` (canonicalises, then takes an
//! exclusive lock held until the value is dropped), `LockError::Held` (another handle holds it),
//! `LockError::Io(_)` (any other failure, incl. a missing data dir). Refusal text names the data
//! dir's next step ("stop" the other server).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::process::Command;

use bazaar_cli::data_lock::{DataDirLock, LockError};

fn is_held(r: &Result<DataDirLock, LockError>) -> bool {
    matches!(r, Err(LockError::Held))
}

fn names(p: &Path) -> Vec<std::ffi::OsString> {
    let mut v: Vec<_> = std::fs::read_dir(p)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    v.sort();
    v
}

#[test]
fn second_handle_refused_before_db_open() {
    let dir = tempfile::tempdir().unwrap();
    let first = DataDirLock::acquire(dir.path()).unwrap();
    // Two more at once: one refusal is not enough, every extra handle is refused.
    assert!(is_held(&DataDirLock::acquire(dir.path())));
    assert!(is_held(&DataDirLock::acquire(dir.path())));
    // Refusal opened no database and wrote no store file.
    assert!(!dir.path().join(bazaar_cli::commands::DB_FILE).exists());
    drop(first);
    // Held until the first handle is gone, then free again.
    assert!(DataDirLock::acquire(dir.path()).is_ok());
}

#[cfg(unix)]
#[test]
fn symlinked_data_dir_shares_lock() {
    let real = tempfile::tempdir().unwrap();
    let links = tempfile::tempdir().unwrap();
    let link = links.path().join("link");
    std::os::unix::fs::symlink(real.path(), &link).unwrap();
    std::fs::create_dir(real.path().join("sub")).unwrap();
    let dotted = real.path().join("sub").join("..");

    let first = DataDirLock::acquire(&link).unwrap();
    assert!(is_held(&DataDirLock::acquire(real.path())));
    assert!(is_held(&DataDirLock::acquire(&dotted)));
    drop(first);
    // And the other way round: the real path first, the link refused.
    let first = DataDirLock::acquire(real.path()).unwrap();
    assert!(is_held(&DataDirLock::acquire(&link)));
    drop(first);
}

#[test]
fn different_data_dirs_do_not_share_a_lock() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let _a = DataDirLock::acquire(a.path()).unwrap();
    assert!(DataDirLock::acquire(b.path()).is_ok());
}

#[test]
fn a_missing_data_dir_is_a_lock_error_not_held_and_creates_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("nope");
    let r = DataDirLock::acquire(&missing);
    assert!(matches!(r, Err(LockError::Io(_))), "not Held, not Ok");
    assert!(!missing.exists());
}

#[test]
fn a_stale_lock_file_from_a_dead_process_is_free_and_never_deleted() {
    let dir = tempfile::tempdir().unwrap();
    drop(DataDirLock::acquire(dir.path()).unwrap());
    let before = names(dir.path());
    assert_eq!(before.len(), 1, "only the lock file is created: {before:?}");
    let h = DataDirLock::acquire(dir.path()).unwrap();
    drop(h);
    assert_eq!(names(dir.path()), before, "the app never deletes the lock file");
}

#[test]
fn the_refusal_gives_the_next_step_and_leaks_no_env_values() {
    let dir = tempfile::tempdir().unwrap();
    let _first = DataDirLock::acquire(dir.path()).unwrap();
    let e = DataDirLock::acquire(dir.path()).err().unwrap();
    let text = e.to_string().to_lowercase();
    assert!(text.contains("stop"), "next step missing: {text}");
    for (k, v) in std::env::vars() {
        if k.contains("SECRET") || k.contains("TOKEN") || k.contains("KEY") {
            assert!(v.is_empty() || !text.contains(&v.to_lowercase()), "{k} leaked");
        }
    }
}

fn accept_current(data: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_bazaar-cli"))
        .arg("--config-dir")
        .arg(bazaar_core::testutil::fixture_path("config"))
        .arg("--data-dir")
        .arg(data)
        .args(["history-checkpoint", "accept-current"])
        .output()
        .unwrap()
}

#[tokio::test]
async fn accept_current_beside_a_held_lock_is_refused_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(bazaar_cli::commands::DB_FILE);
    drop(bazaar_cli::compose::open_store(&db).await.unwrap());
    let before = names(dir.path());
    let _server = DataDirLock::acquire(dir.path()).unwrap();
    let after_lock = names(dir.path()); // the lock file itself may appear
    let o = accept_current(dir.path());
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr).to_lowercase();
    assert!(err.contains("stop"), "refusal says to stop the server: {err}");
    assert!(!err.contains("accepted"), "no success wording: {err}");
    assert_eq!(names(dir.path()), after_lock, "nothing written on refusal");
    assert!(before.len() <= after_lock.len());
}

#[tokio::test]
async fn accept_current_runs_when_no_server_holds_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(bazaar_cli::commands::DB_FILE);
    drop(bazaar_cli::compose::open_store(&db).await.unwrap());
    let o = accept_current(dir.path());
    let err = String::from_utf8_lossy(&o.stderr).to_lowercase();
    assert!(
        !err.contains("lock") && !err.contains("another"),
        "must not refuse on the lock: {err}"
    );
}

/// L6: the checkpoint command opens the store only through the locked path.
#[test]
fn no_unlocked_open_store_caller_remains_in_checkpoint_command() {
    let src = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands/audit_anchor.rs"),
    )
    .unwrap();
    let prod = src.split("#[cfg(test)]").next().unwrap();
    assert!(!prod.contains("compose::open_store("), "unlocked open_store call");
    assert!(prod.contains("DataDirLock"), "the lock is taken here");
}
