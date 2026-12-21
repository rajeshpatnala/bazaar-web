//! F10 slice 10, slice 7, AC-35: a second server start is refused before the store is opened,
//! so before restore and reconcile (RG-194-1). Assumed names: `StartError::Lock(LockError)`
//! (matched exactly as `Held`), and `Runtime` holds the data-dir lock until dropped.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;

use bazaar_cli::commands::DB_FILE;
use bazaar_cli::data_lock::{DataDirLock, LockError};
use bazaar_core::calendar::MarketCalendar;
use bazaar_core::config::{CalendarConfig, load};
use bazaar_core::testutil::FakeClock;
use bazaar_server::runtime::{Runtime, StartError, start};
use chrono::TimeZone;

const RISK: &str = include_str!("../../../fixtures/config/risk.toml");

async fn boot(db: &Path) -> Result<Runtime, StartError> {
    let config = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
    let calendar = MarketCalendar::from_config(&load::<CalendarConfig>(&config).unwrap());
    let now = chrono_tz::Asia::Kolkata
        .with_ymd_and_hms(2026, 11, 19, 11, 0, 0)
        .unwrap();
    start(db, RISK, &config, Arc::new(FakeClock::at(now)), calendar).await
}

#[tokio::test]
async fn second_server_start_refused_before_reconcile() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(DB_FILE);
    let other = DataDirLock::acquire(dir.path()).unwrap();
    match boot(&db).await {
        Err(StartError::Lock(LockError::Held)) => {}
        Err(e) => panic!("wrong rule refused: {e}"),
        Ok(_) => panic!("second server started"),
    }
    assert!(!db.exists(), "the store was opened before the lock check");
    drop(other);
    let r = boot(&db).await;
    assert!(!matches!(r, Err(StartError::Lock(_))));
}

#[tokio::test]
async fn a_running_server_holds_the_lock_until_it_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(DB_FILE);
    let rt = boot(&db).await.unwrap();
    assert!(matches!(
        DataDirLock::acquire(dir.path()),
        Err(LockError::Held)
    ));
    assert!(matches!(
        boot(&db).await,
        Err(StartError::Lock(LockError::Held))
    ));
    drop(rt);
    assert!(DataDirLock::acquire(dir.path()).is_ok());
}

#[cfg(unix)]
#[tokio::test]
async fn a_start_through_a_symlinked_data_dir_hits_the_same_lock() {
    let real = tempfile::tempdir().unwrap();
    let links = tempfile::tempdir().unwrap();
    let link = links.path().join("l");
    std::os::unix::fs::symlink(real.path(), &link).unwrap();
    let _held = DataDirLock::acquire(real.path()).unwrap();
    assert!(matches!(
        boot(&link.join(DB_FILE)).await,
        Err(StartError::Lock(LockError::Held))
    ));
}

/// RISK-414-4: a data dir whose `.bazaar.lock` is a directory cannot be locked; start fails with
/// the Io rule (not Held) and no database file is created.
#[tokio::test]
async fn a_lock_path_that_is_a_directory_refuses_start_with_io_and_creates_no_db() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(DB_FILE);
    std::fs::create_dir(dir.path().join(".bazaar.lock")).unwrap();
    match boot(&db).await {
        Err(StartError::Lock(LockError::Io(_))) => {}
        Err(e) => panic!("wrong rule refused: {e}"),
        Ok(_) => panic!("server started without a lock"),
    }
    assert!(
        !db.exists(),
        "the store was opened despite the lock failure"
    );
}

/// L6: server start reaches the store only through the locked path.
#[test]
fn no_unlocked_open_store_in_server_start() {
    let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/runtime.rs"))
        .unwrap();
    let prod = src.split("#[cfg(test)]").next().unwrap();
    assert!(
        !prod.contains("compose::open_store("),
        "unlocked open_store call"
    );
}
