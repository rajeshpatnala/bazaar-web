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
    assert_eq!(
        names(dir.path()),
        before,
        "the app never deletes the lock file"
    );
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
            assert!(
                v.is_empty() || !text.contains(&v.to_lowercase()),
                "{k} leaked"
            );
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
    assert!(
        err.contains("stop"),
        "refusal says to stop the server: {err}"
    );
    assert!(!err.contains("accepted"), "no success wording: {err}");
    assert_eq!(names(dir.path()), after_lock, "nothing written on refusal");
    assert!(before.len() <= after_lock.len());
}

fn bytes(dir: &Path) -> Vec<(std::ffi::OsString, Vec<u8>)> {
    names(dir)
        .into_iter()
        .filter(|n| n.to_string_lossy() != "bazaar.sqlite-shm")
        .map(|n| {
            let b = std::fs::read(dir.join(&n)).unwrap();
            (n, b)
        })
        .collect()
}

/// The strongest accept-current form (replaces an existing checkpoint) is refused too, and the
/// anchor file and the database are byte-for-byte unchanged.
#[cfg(unix)]
#[tokio::test]
async fn accept_current_with_accept_missing_entries_beside_a_held_lock_changes_no_byte() {
    use bazaar_core::ports::{AuditDraft, AuditRepo};
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(bazaar_cli::commands::DB_FILE);
    {
        let s = bazaar_cli::compose::open_store(&db).await.unwrap();
        let d = AuditDraft {
            ts_ist_rfc3339: "2026-11-25T09:15:00+05:30".to_owned(),
            actor: "tester".to_owned(),
            kind: "k".to_owned(),
            payload: "{}".to_owned(),
        };
        AuditRepo::append(&s, d.clone(), bazaar_execution::audit::chain_hash)
            .await
            .unwrap();
        s.anchor_flush().await.unwrap();
        // The checkpoint now lags the tail: an early adopt would rewrite it to the new tail.
        AuditRepo::append(&s, d, bazaar_execution::audit::chain_hash)
            .await
            .unwrap();
    }
    let anchor = dir
        .path()
        .join(format!("{}.anchor", bazaar_cli::commands::DB_FILE));
    assert!(anchor.exists(), "fixture: a settled anchor");
    let _server = DataDirLock::acquire(dir.path()).unwrap();
    let before = bytes(dir.path());
    let stamp = |p: &Path| {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(p).unwrap();
        (m.ino(), m.mtime(), m.mtime_nsec(), m.len())
    };
    let anchor_before = stamp(&anchor);
    let o = cli(
        dir.path(),
        &[
            "history-checkpoint",
            "accept-current",
            "--accept-missing-entries",
        ],
    );
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr).to_lowercase();
    assert!(
        err.contains("stop"),
        "refusal says to stop the server: {err}"
    );
    assert!(bytes(dir.path()) == before, "a byte changed on refusal");
    assert_eq!(
        stamp(&anchor),
        anchor_before,
        "checkpoint file was rewritten"
    );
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
    assert!(
        !prod.contains("compose::open_store("),
        "unlocked open_store call"
    );
    assert!(prod.contains("DataDirLock"), "the lock is taken here");
}

fn cli(data: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_bazaar-cli"))
        .arg("--config-dir")
        .arg(bazaar_core::testutil::fixture_path("config"))
        .arg("--data-dir")
        .arg(data)
        .args(args)
        .output()
        .unwrap()
}

/// Tech-lead ruling: `verify` can migrate or write the anchor catch-up, so it is locked too.
#[tokio::test]
async fn checkpoint_verify_refused_while_server_holds_lock() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(bazaar_cli::commands::DB_FILE);
    drop(bazaar_cli::compose::open_store(&db).await.unwrap());
    let _server = DataDirLock::acquire(dir.path()).unwrap();
    let after_lock = names(dir.path());
    let o = cli(dir.path(), &["history-checkpoint", "verify"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr).to_lowercase();
    assert!(
        err.contains("stop"),
        "refusal says to stop the server: {err}"
    );
    assert_eq!(names(dir.path()), after_lock);
}

#[tokio::test]
async fn fetch_candles_refused_while_server_holds_lock() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(bazaar_cli::commands::DB_FILE);
    drop(bazaar_cli::compose::open_store(&db).await.unwrap());
    let _server = DataDirLock::acquire(dir.path()).unwrap();
    let after_lock = names(dir.path());
    let secrets = dir.path().join("no-secrets");
    let o = cli(
        dir.path(),
        &[
            "fetch-candles",
            "--symbol",
            "TCS",
            "--interval",
            "day",
            "--from",
            "2026-11-02",
            "--to",
            "2026-11-06",
            "--secrets-dir",
            secrets.to_str().unwrap(),
        ],
    );
    assert_eq!(o.status.code(), Some(1));
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
    .to_lowercase();
    assert!(
        all.contains("stop"),
        "refusal says to stop the server: {all}"
    );
    assert_eq!(names(dir.path()), after_lock);
}

fn production_sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == "tests") {
                continue;
            }
            production_sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Whitespace-squeezed source mentions the raw opener in any form: the call, a path to it, an
/// alias (`open_store as x`) or a brace import (`{open_store}`, `{a, open_store}`).
fn names_unlocked_open_store(squeezed: &str) -> bool {
    [
        "open_store(",
        "compose::open_store",
        "open_storeas",
        "{open_store",
        ",open_store",
        "open_store}",
    ]
    .iter()
    .any(|p| squeezed.contains(p))
}

fn squeeze(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// RISK-414-1: the scan catches an alias import, not only the call form.
#[test]
fn open_store_scan_flags_alias_and_path_forms() {
    for src in [
        "use crate::compose::open_store as x;\nfn f() { x(p); }",
        "use crate::compose::{open_store as x};",
        "use crate::compose::{self, open_store};",
        "use crate::compose::open_store;",
        "let f = crate::compose::open_store;",
        "open_store(&db).await",
    ] {
        assert!(names_unlocked_open_store(&squeeze(src)), "missed: {src}");
    }
    assert!(!names_unlocked_open_store(&squeeze(
        "let l = DataDirLock::acquire(d)?; open_locked(&db)"
    )));
}

/// Tech-lead ruling: every opener of the data-dir DB takes the lock. `compose.rs` (the opener
/// itself) and `data_lock.rs` (the one lock-taking function) are the only production files that
/// may name `open_store` in any form (call, path, alias, import); `tests.rs` files are skipped.
#[test]
fn every_store_open_takes_the_data_dir_lock() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    production_sources(&root.join("src"), &mut files);
    production_sources(&root.join("../server/src"), &mut files);
    let mut bad = Vec::new();
    for f in files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let src = std::fs::read_to_string(&f).unwrap();
        let prod = src.split("#[cfg(test)]").next().unwrap();
        let squeezed: String = prod.chars().filter(|c| !c.is_whitespace()).collect();
        // The checkpoint command is the one other file that may adopt; it must hold the lock.
        // The lock call must come before the adopt call, not merely appear in the file.
        let adopt_ok = name == "audit_anchor.rs"
            && match (
                squeezed.find("DataDirLock::acquire("),
                squeezed.find("::anchor_adopt("),
            ) {
                (Some(l), Some(a)) => l < a,
                _ => false,
            };
        let opener_ok = name == "compose.rs" || name == "data_lock.rs";
        // Test-only modules (tests.rs, declared #[cfg(test)]) may keep their alias.
        if !opener_ok && name != "tests.rs" && names_unlocked_open_store(&squeezed) {
            bad.push(format!("{} open_store", f.display()));
        }
        if !opener_ok && !adopt_ok && squeezed.contains("::anchor_adopt(") {
            bad.push(format!("{} anchor_adopt", f.display()));
        }
        // Plain opens (they migrate) are allowed only after the lock call in the same file.
        let open_ok = match (
            squeezed.find("DataDirLock::acquire("),
            squeezed.find("SqliteStore::open("),
        ) {
            (Some(l), Some(o)) => l < o,
            (_, None) => true,
            _ => false,
        };
        if !opener_ok && !open_ok {
            bad.push(format!("{} SqliteStore::open before the lock", f.display()));
        }
        // The read-only open (query_only, writes nothing) is allowed in backtest.rs only.
        if !opener_ok && name != "backtest.rs" && squeezed.contains("::open_read_only(") {
            bad.push(format!("{} open_read_only", f.display()));
        }
    }
    assert!(bad.is_empty(), "unlocked store openers: {bad:?}");
}

/// SEC-414-1: a symlink planted at `.bazaar.lock` is refused (the lock file is opened without
/// following links), and the link's target is neither created nor changed.
#[cfg(unix)]
#[test]
fn lock_file_symlink_refused() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("victim");
    std::fs::write(&target, b"keep me").unwrap();
    std::os::unix::fs::symlink(&target, dir.path().join(".bazaar.lock")).unwrap();
    let r = DataDirLock::acquire(dir.path());
    assert!(
        matches!(r, Err(LockError::Io(_))),
        "a symlinked lock file is an Io refusal, not Held and not Ok"
    );
    assert_eq!(std::fs::read(&target).unwrap(), b"keep me");
    assert_eq!(
        names(outside.path()),
        vec![std::ffi::OsString::from("victim")]
    );
    // A dangling link must not be created through either.
    let dangling = outside.path().join("never");
    let dir2 = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(&dangling, dir2.path().join(".bazaar.lock")).unwrap();
    assert!(matches!(
        DataDirLock::acquire(dir2.path()),
        Err(LockError::Io(_))
    ));
    assert!(!dangling.exists(), "the link target was created");
}

fn out_text(o: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
    .to_lowercase()
}

/// Tech-lead ruling 2026-12-21: `import-instruments` upserts the instrument master (and can
/// migrate), so it takes the lock in its own file and writes nothing beside a running server.
#[tokio::test]
async fn import_instruments_refused_while_server_holds_lock() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(bazaar_cli::commands::DB_FILE);
    drop(bazaar_cli::compose::open_store(&db).await.unwrap());
    let before = std::fs::read(&db).unwrap();
    let _server = DataDirLock::acquire(dir.path()).unwrap();
    let after_lock = names(dir.path());
    let file = bazaar_core::testutil::fixture_path("data/instruments_good.csv");
    let o = cli(
        dir.path(),
        &["import-instruments", "--file", file.to_str().unwrap()],
    );
    assert_eq!(o.status.code(), Some(1));
    let all = out_text(&o);
    assert!(
        all.contains("stop"),
        "refusal says to stop the server: {all}"
    );
    assert!(!all.contains("imported"), "nothing was imported: {all}");
    assert_eq!(names(dir.path()), after_lock);
    assert_eq!(
        std::fs::read(&db).unwrap(),
        before,
        "instrument rows untouched"
    );
}

/// Same, with no database yet: the refused import creates none.
#[test]
fn import_instruments_beside_a_held_lock_creates_no_database() {
    let dir = tempfile::tempdir().unwrap();
    let _server = DataDirLock::acquire(dir.path()).unwrap();
    let after_lock = names(dir.path());
    let file = bazaar_core::testutil::fixture_path("data/instruments_good.csv");
    let o = cli(
        dir.path(),
        &["import-instruments", "--file", file.to_str().unwrap()],
    );
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(names(dir.path()), after_lock);
}

/// Tech-lead ruling 2026-12-21: `check-connections` opens with a migration, so it takes the
/// lock too and reports `data_dir_locked`; it migrates and writes nothing.
#[tokio::test]
async fn check_connections_beside_a_held_lock_migrates_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(bazaar_cli::commands::DB_FILE);
    drop(bazaar_cli::compose::open_store(&db).await.unwrap());
    let before = std::fs::read(&db).unwrap();
    let _server = DataDirLock::acquire(dir.path()).unwrap();
    let after_lock = names(dir.path());
    let o = cli(dir.path(), &["check-connections"]);
    assert_eq!(o.status.code(), Some(1));
    let all = out_text(&o);
    assert!(
        all.contains("data_dir_locked"),
        "reported as data_dir_locked: {all}"
    );
    assert!(
        all.contains("stop"),
        "next step is to stop the server: {all}"
    );
    assert_eq!(names(dir.path()), after_lock);
    assert_eq!(
        std::fs::read(&db).unwrap(),
        before,
        "database bytes untouched"
    );
}

/// Same, with no database yet: the refused check creates none (no migration ran).
#[test]
fn check_connections_beside_a_held_lock_creates_no_database() {
    let dir = tempfile::tempdir().unwrap();
    let _server = DataDirLock::acquire(dir.path()).unwrap();
    let after_lock = names(dir.path());
    let o = cli(dir.path(), &["check-connections"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(!dir.path().join(bazaar_cli::commands::DB_FILE).exists());
    assert_eq!(names(dir.path()), after_lock);
}
