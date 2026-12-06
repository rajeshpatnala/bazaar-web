//! Slice 4 (BZ-406a1) AC-42: `FileTokenStore::save` (T5-T10). Written from the must-test list
//! before any developer code. Temp dirs only.
//!
//! `TokenError` (core, unchanged) has only `Unavailable` and `Corrupt`, so a save refusal is
//! asserted as `Unavailable` plus the guarded side effect not happening.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bazaar_core::ports::{TokenError, TokenStore};
use bazaar_core::secret::{AccessToken, Secret};
use bazaar_data::secrets::{FileTokenStore, TEMP_FILE};
use common::*;

fn store(dir: &std::path::Path) -> FileTokenStore {
    FileTokenStore::new(dir.to_path_buf(), Arc::new(TestClock::at(ist(2026, 12, 6, 9, 0, 0))))
}

fn tok(value: &str, exp: chrono::DateTime<chrono_tz::Tz>) -> AccessToken {
    AccessToken::new(Secret::new(value.to_owned()), exp)
}

fn body_of_save_into_missing_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("fresh_secrets");
    let s = store(&dir);
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    rt.block_on(s.save(&tok("TOKSENTINEL-a1", expiry()))).unwrap();

    assert_eq!(mode_of(&dir), 0o700, "created dir must be 0700");
    let file = dir.join(TOKEN_FILE);
    assert_eq!(mode_of(&file), 0o600, "token file must be 0600");
    assert_eq!(names(&dir), vec![TOKEN_FILE.to_owned()], "no temp left");

    let v: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    assert_eq!(v["version"], 1);
    assert_eq!(v["access_token"], "TOKSENTINEL-a1");
    let at = v["expires_at"].as_str().unwrap();
    assert!(at.ends_with("+05:30"), "expiry must be IST RFC 3339: {at}");
    assert_eq!(chrono::DateTime::parse_from_rfc3339(at).unwrap(), expiry());
    assert_eq!(v.as_object().unwrap().len(), 3, "exactly version, access_token, expires_at");

    // round trip through load (clock is before expiry)
    let back = rt.block_on(s.load()).unwrap().unwrap();
    assert_eq!(back.secret().expose(), "TOKSENTINEL-a1");
    assert_eq!(back.expires_at(), expiry());
}

#[test]
fn ac42_saved_file_is_0600_in_0700_dir() {
    // umask 000 and 077 must give the same result: modes come from creation, not the umask.
    under_umask("000", "ac42_saved_file_is_0600_in_0700_dir", body_of_save_into_missing_dir);
    under_umask("077", "ac42_saved_file_is_0600_in_0700_dir", body_of_save_into_missing_dir);
    body_of_save_into_missing_dir(); // and whatever the runner's own umask is
}

#[tokio::test]
async fn ac42_wide_existing_dir_refused_not_changed() {
    let env = fresh();
    chmod(&env.dir, 0o755);
    let before = snapshot(&env.dir);
    let err = store(&env.dir).save(&tok("TOKSENTINEL-b1", expiry())).await.unwrap_err();
    assert_eq!(err, TokenError::Unavailable);
    assert_eq!(mode_of(&env.dir), 0o755, "refused, not silently chmod'd to 0700");
    assert_eq!(snapshot(&env.dir), before);
    assert!(names(&env.dir).is_empty(), "no temp, no kite_token");
    chmod(&env.dir, 0o700);
}

/// Real failure without a seam: a read-only (0500) directory makes the temp-file create fail.
/// The old token must be byte-identical, loadable, and no temp may be left.
#[tokio::test]
async fn ac42_failed_rename_keeps_old_token() {
    if !modes_enforced() {
        eprintln!("skipped: modes not enforced (running as root)");
        return;
    }
    let env = fresh();
    let s = store(&env.dir);
    s.save(&tok("TOKSENTINEL-old", expiry())).await.unwrap();
    let old = fs::read(env.dir.join(TOKEN_FILE)).unwrap();
    let before = snapshot(&env.dir);

    chmod(&env.dir, 0o500); // narrower than 0700: allowed by the dir check, but not writable
    let r = s.save(&tok("TOKSENTINEL-new", ist(2026, 12, 8, 6, 0, 0))).await;
    chmod(&env.dir, 0o700);

    assert_eq!(r.unwrap_err(), TokenError::Unavailable);
    assert_eq!(fs::read(env.dir.join(TOKEN_FILE)).unwrap(), old, "old bytes identical");
    assert_eq!(snapshot(&env.dir), before, "nothing else changed, no temp left");
    let back = s.load().await.unwrap().unwrap();
    assert_eq!(back.secret().expose(), "TOKSENTINEL-old");
    assert_eq!(back.expires_at(), expiry(), "both token fields still the old ones");
}

/// The temp file must never be visible with a wider mode than 0600, even for an instant.
/// A watcher thread polls the directory while the main thread saves many times, under umask 000.
/// (Probabilistic by nature: a chmod-after-create bug is caught with high probability, not always.)
fn body_of_temp_born_0600() {
    use std::os::unix::fs::PermissionsExt;
    let env = fresh();
    let dir = env.dir.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = Arc::clone(&stop);
    let watcher = std::thread::spawn(move || {
        let mut seen = Vec::new();
        while !stop2.load(Ordering::SeqCst) {
            if let Ok(rd) = fs::read_dir(&dir) {
                for e in rd.flatten() {
                    if e.file_name() != TOKEN_FILE {
                        if let Ok(m) = fs::symlink_metadata(e.path()) {
                            seen.push(m.permissions().mode() & 0o777);
                        }
                    }
                }
            }
        }
        seen
    });
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let s = store(&env.dir);
    for i in 0..300 {
        rt.block_on(s.save(&tok(&format!("TOKSENTINEL-t{i}"), expiry()))).unwrap();
    }
    stop.store(true, Ordering::SeqCst);
    let seen = watcher.join().unwrap();
    assert!(seen.iter().all(|m| *m == 0o600), "temp seen with modes {seen:o?}");
}

#[test]
fn ac42_temp_file_born_0600() {
    under_umask("000", "ac42_temp_file_born_0600", body_of_temp_born_0600);
}

/// A leftover temp name that is a symlink must not be written through.
#[tokio::test]
async fn ac42_stale_temp_symlink_not_followed() {
    let env = fresh();
    let victim = put(env.tmp.path(), "victim", b"VICTIM-ORIGINAL", 0o644);
    let mtime = fs::metadata(&victim).unwrap().modified().unwrap();
    symlink(&victim, env.dir.join(TEMP_FILE)).unwrap();

    let s = store(&env.dir);
    let r = s.save(&tok("TOKSENTINEL-c1", expiry())).await;

    assert_eq!(fs::read(&victim).unwrap(), b"VICTIM-ORIGINAL", "symlink target written through");
    assert_eq!(mode_of(&victim), 0o644, "symlink target chmod'd");
    assert_eq!(fs::metadata(&victim).unwrap().modified().unwrap(), mtime);
    match r {
        Ok(()) => {
            // replaced safely: the token is a regular 0600 file with the new token
            let f = env.dir.join(TOKEN_FILE);
            assert!(fs::symlink_metadata(&f).unwrap().file_type().is_file());
            assert_eq!(mode_of(&f), 0o600);
            assert_eq!(s.load().await.unwrap().unwrap().secret().expose(), "TOKSENTINEL-c1");
            assert!(!env.dir.join(TEMP_FILE).exists(), "stale temp replaced and renamed away");
        }
        Err(e) => {
            assert_eq!(e, TokenError::Unavailable);
            assert!(!env.dir.join(TOKEN_FILE).exists(), "refused save must not create the token");
        }
    }
}

/// Same, with a stale temp that is a plain (wide-mode) file: the result must still be 0600.
#[tokio::test]
async fn ac42_stale_temp_file_does_not_leak_mode() {
    let env = fresh();
    put(&env.dir, TEMP_FILE, b"STALE", 0o644);
    let s = store(&env.dir);
    match s.save(&tok("TOKSENTINEL-c2", expiry())).await {
        Ok(()) => {
            assert_eq!(mode_of(&env.dir.join(TOKEN_FILE)), 0o600, "stale 0644 temp must not decide the mode");
            assert_eq!(names(&env.dir), vec![TOKEN_FILE.to_owned()]);
        }
        Err(e) => assert_eq!(e, TokenError::Unavailable),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ac42_two_saves_never_mix() {
    let env = fresh();
    let s = Arc::new(store(&env.dir));
    let exp_a = ist(2026, 12, 7, 6, 0, 0);
    let exp_b = ist(2026, 12, 8, 6, 0, 0);
    let (tok_a, tok_b) = ("TOKSENTINEL-AAAAAAAAAAAAAAAA", "TOKSENTINEL-BBBBBBBBBBBBBBBBBBBBBBBB");

    let file = env.dir.join(TOKEN_FILE);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_r = Arc::clone(&stop);
    let reader = tokio::task::spawn_blocking(move || {
        let mut reads = 0_u32;
        while !stop_r.load(Ordering::SeqCst) {
            if let Ok(bytes) = fs::read(&file) {
                let v: serde_json::Value = serde_json::from_slice(&bytes).expect("torn file");
                let pair = (v["access_token"].as_str().unwrap().to_owned(), v["expires_at"].as_str().unwrap().to_owned());
                let a = (tok_a.to_owned(), "2026-12-07T06:00:00+05:30".to_owned());
                let b = (tok_b.to_owned(), "2026-12-08T06:00:00+05:30".to_owned());
                assert!(pair == a || pair == b, "mixed token/expiry: {pair:?}");
                reads += 1;
            }
        }
        reads
    });

    let mut hs = Vec::new();
    for (t, e) in [(tok_a, exp_a), (tok_b, exp_b)] {
        let s = Arc::clone(&s);
        hs.push(tokio::spawn(async move {
            for _ in 0..50 {
                s.save(&tok(t, e)).await.unwrap();
            }
        }));
    }
    for h in hs {
        h.await.unwrap();
    }
    stop.store(true, Ordering::SeqCst);
    reader.await.unwrap();

    let back = s.load().await.unwrap().unwrap();
    let pair = (back.secret().expose().to_owned(), back.expires_at());
    assert!(pair == (tok_a.to_owned(), exp_a) || pair == (tok_b.to_owned(), exp_b), "{pair:?}");
    assert_eq!(names(&env.dir), vec![TOKEN_FILE.to_owned()], "no temp left");
}
