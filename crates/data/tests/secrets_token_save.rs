//! Slice 4b (BZ-406a1 part two) AC-42: `FileTokenStore::save` (T5-T10). Written from the must-test list
//! before any developer code. Temp dirs only.
//!
//! `TokenError` (core, unchanged) has only `Unavailable` and `Corrupt`, so a save refusal is
//! asserted as `Unavailable` plus the guarded side effect not happening.

#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::collapsible_if,
    clippy::print_stderr
)]

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use bazaar_core::ports::{TokenError, TokenStore};
use bazaar_core::secret::{AccessToken, Secret};
use bazaar_data::secrets::{FileTokenStore, TEMP_FILE};
use common::*;

fn store(dir: &std::path::Path) -> FileTokenStore {
    FileTokenStore::new(
        dir.to_path_buf(),
        Arc::new(TestClock::at(ist(2026, 12, 6, 9, 0, 0))),
    )
}

fn tok(value: &str, exp: chrono::DateTime<chrono_tz::Tz>) -> AccessToken {
    AccessToken::new(Secret::new(value.to_owned()), exp)
}

fn body_of_save_into_missing_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("fresh_secrets");
    let s = store(&dir);
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    rt.block_on(s.save(&tok("TOKSENTINEL-a1", expiry())))
        .unwrap();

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
    assert_eq!(
        v.as_object().unwrap().len(),
        3,
        "exactly version, access_token, expires_at"
    );

    // round trip through load (clock is before expiry)
    let back = rt.block_on(s.load()).unwrap().unwrap();
    assert_eq!(back.secret().expose(), "TOKSENTINEL-a1");
    assert_eq!(back.expires_at(), expiry());
}

#[test]
fn ac42_saved_file_is_0600_in_0700_dir() {
    // umask 000 and 077 must give the same result: modes come from creation, not the umask.
    under_umask(
        "000",
        "ac42_saved_file_is_0600_in_0700_dir",
        body_of_save_into_missing_dir,
    );
    under_umask(
        "077",
        "ac42_saved_file_is_0600_in_0700_dir",
        body_of_save_into_missing_dir,
    );
    body_of_save_into_missing_dir(); // and whatever the runner's own umask is
}

#[tokio::test]
async fn ac42_wide_existing_dir_refused_not_changed() {
    // group-only and other-only bits count too, not just 0755
    for wide in [0o755, 0o750, 0o770, 0o701] {
        let env = fresh();
        chmod(&env.dir, wide);
        let before = snapshot(&env.dir);
        let (sink, _g) = capture_logs();
        let err = store(&env.dir)
            .save(&tok("TOKSENTINEL-b1", expiry()))
            .await
            .unwrap_err();
        assert_eq!(err, TokenError::Unavailable, "dir {wide:o}");
        assert_one_rule(&sink, "dir_mode", &format!("dir {wide:o}"));
        assert_eq!(
            mode_of(&env.dir),
            wide,
            "refused, not silently chmod'd to 0700"
        );
        assert_eq!(snapshot(&env.dir), before);
        assert!(names(&env.dir).is_empty(), "no temp, no kite_token");
        chmod(&env.dir, 0o700);
    }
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
    let (sink, _g) = capture_logs();
    let r = s
        .save(&tok("TOKSENTINEL-new", ist(2026, 12, 8, 6, 0, 0)))
        .await;
    chmod(&env.dir, 0o700);

    assert_eq!(r.unwrap_err(), TokenError::Unavailable);
    assert_one_rule(&sink, "io", "failed save");
    assert_eq!(
        fs::read(env.dir.join(TOKEN_FILE)).unwrap(),
        old,
        "old bytes identical"
    );
    assert_eq!(
        snapshot(&env.dir),
        before,
        "nothing else changed, no temp left"
    );
    let back = s.load().await.unwrap().unwrap();
    assert_eq!(back.secret().expose(), "TOKSENTINEL-old");
    assert_eq!(
        back.expires_at(),
        expiry(),
        "both token fields still the old ones"
    );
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
    let seen_n = Arc::new(AtomicUsize::new(0));
    let seen_n2 = Arc::clone(&seen_n);
    let watcher = std::thread::spawn(move || {
        let mut seen = Vec::new();
        while !stop2.load(Ordering::SeqCst) {
            if let Ok(rd) = fs::read_dir(&dir) {
                for e in rd.flatten() {
                    if e.file_name() != TOKEN_FILE {
                        if let Ok(m) = fs::symlink_metadata(e.path()) {
                            seen.push(m.permissions().mode() & 0o777);
                            seen_n2.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                }
            }
        }
        seen
    });
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let s = store(&env.dir);
    // at least 300 saves, then keep going (capped) until the watcher has caught a temp
    let mut i = 0;
    while i < 300 || (seen_n.load(Ordering::SeqCst) == 0 && i < 20_000) {
        rt.block_on(s.save(&tok(&format!("TOKSENTINEL-t{i}"), expiry())))
            .unwrap();
        i += 1;
    }
    stop.store(true, Ordering::SeqCst);
    let seen = watcher.join().unwrap();
    assert!(
        !seen.is_empty(),
        "watcher never saw a temp in {i} saves: the test proved nothing"
    );
    assert!(
        seen.iter().all(|m| *m == 0o600),
        "temp seen with a mode other than 0o600 (decimal 384): {seen:?}"
    );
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

    assert_eq!(
        fs::read(&victim).unwrap(),
        b"VICTIM-ORIGINAL",
        "symlink target written through"
    );
    assert_eq!(mode_of(&victim), 0o644, "symlink target chmod'd");
    assert_eq!(fs::metadata(&victim).unwrap().modified().unwrap(), mtime);
    match r {
        Ok(()) => {
            // replaced safely: the token is a regular 0600 file with the new token
            let f = env.dir.join(TOKEN_FILE);
            assert!(fs::symlink_metadata(&f).unwrap().file_type().is_file());
            assert_eq!(mode_of(&f), 0o600);
            assert_eq!(
                s.load().await.unwrap().unwrap().secret().expose(),
                "TOKSENTINEL-c1"
            );
            assert!(
                !env.dir.join(TEMP_FILE).exists(),
                "stale temp replaced and renamed away"
            );
        }
        Err(e) => {
            assert_eq!(e, TokenError::Unavailable);
            assert!(
                !env.dir.join(TOKEN_FILE).exists(),
                "refused save must not create the token"
            );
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
            assert_eq!(
                mode_of(&env.dir.join(TOKEN_FILE)),
                0o600,
                "stale 0644 temp must not decide the mode"
            );
            assert_eq!(names(&env.dir), vec![TOKEN_FILE.to_owned()]);
        }
        Err(e) => assert_eq!(e, TokenError::Unavailable),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ac42_two_saves_never_mix() {
    let env = fresh();
    let s = Arc::new(store(&env.dir));
    never_mix(&env, Arc::clone(&s), Arc::clone(&s)).await;
}

/// Ruling 6: the save lock is process-wide, so two store instances on one dir never mix either.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ac42_two_instances_same_dir_never_mix() {
    let env = fresh();
    let (a, b) = (Arc::new(store(&env.dir)), Arc::new(store(&env.dir)));
    never_mix(&env, a, b).await;
}

async fn never_mix(env: &Env, store_a: Arc<FileTokenStore>, store_b: Arc<FileTokenStore>) {
    let s = Arc::clone(&store_a);
    // the file must exist before the reader starts, so it cannot read nothing for lack of a file
    s.save(&tok(
        "TOKSENTINEL-AAAAAAAAAAAAAAAA",
        ist(2026, 12, 7, 6, 0, 0),
    ))
    .await
    .unwrap();
    let exp_a = ist(2026, 12, 7, 6, 0, 0);
    let exp_b = ist(2026, 12, 8, 6, 0, 0);
    let (tok_a, tok_b) = (
        "TOKSENTINEL-AAAAAAAAAAAAAAAA",
        "TOKSENTINEL-BBBBBBBBBBBBBBBBBBBBBBBB",
    );

    let file = env.dir.join(TOKEN_FILE);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_r = Arc::clone(&stop);
    let reader = tokio::task::spawn_blocking(move || {
        let mut reads = 0_u32;
        while !stop_r.load(Ordering::SeqCst) {
            if let Ok(bytes) = fs::read(&file) {
                let v: serde_json::Value = serde_json::from_slice(&bytes).expect("torn file");
                let pair = (
                    v["access_token"].as_str().unwrap().to_owned(),
                    v["expires_at"].as_str().unwrap().to_owned(),
                );
                let a = (tok_a.to_owned(), "2026-12-07T06:00:00+05:30".to_owned());
                let b = (tok_b.to_owned(), "2026-12-08T06:00:00+05:30".to_owned());
                assert!(pair == a || pair == b, "mixed token/expiry: {pair:?}");
                reads += 1;
            }
        }
        reads
    });

    let mut hs = Vec::new();
    for (t, e, s) in [(tok_a, exp_a, store_a), (tok_b, exp_b, store_b)] {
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
    let reads = reader.await.unwrap();
    assert!(
        reads > 0,
        "reader never read the token: the test proved nothing"
    );

    let back = s.load().await.unwrap().unwrap();
    let pair = (back.secret().expose().to_owned(), back.expires_at());
    assert!(
        pair == (tok_a.to_owned(), exp_a) || pair == (tok_b.to_owned(), exp_b),
        "{pair:?}"
    );
    assert_eq!(names(&env.dir), vec![TOKEN_FILE.to_owned()], "no temp left");
}

/// The token is data, never JSON syntax: a value that looks like more fields stays one string.
#[tokio::test]
async fn ac42_token_with_quotes_and_backslash_round_trips() {
    const ODD: &str =
        "TOKSENTINEL-\"q\\b\nl\",\"version\":2,\"expires_at\":\"2099-01-01T00:00:00+05:30";
    let env = fresh();
    let s = store(&env.dir);
    s.save(&tok(ODD, expiry())).await.unwrap();

    let bytes = fs::read(env.dir.join(TOKEN_FILE)).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v.as_object().unwrap().len(), 3, "no field added");
    assert_eq!(v["version"], 1);
    assert_eq!(v["access_token"], ODD);
    assert_eq!(v["expires_at"], EXPIRY_TEXT);

    let back = s.load().await.unwrap().unwrap();
    assert_eq!(back.secret().expose(), ODD);
    assert_eq!(back.expires_at(), expiry());
}

#[test]
fn ac42_temp_name_is_fixed() {
    assert_eq!(
        TEMP_FILE, "kite_token.tmp",
        "ruling 4: fixed temp name, taken only under the save lock"
    );
}

/// Ruling 5a: a planted symlink at `kite_token` is replaced by the rename; the target is untouched.
#[tokio::test]
async fn ac42_save_replaces_symlink_token_target_untouched() {
    let env = fresh();
    let target = put(env.tmp.path(), "elsewhere", b"PRECIOUS", 0o644);
    let mtime = fs::metadata(&target).unwrap().modified().unwrap();
    symlink(&target, env.dir.join(TOKEN_FILE)).unwrap();

    let s = store(&env.dir);
    s.save(&tok("TOKSENTINEL-d1", expiry())).await.unwrap();

    assert_eq!(
        fs::read(&target).unwrap(),
        b"PRECIOUS",
        "write-through to the symlink target"
    );
    assert_eq!(mode_of(&target), 0o644);
    assert_eq!(fs::metadata(&target).unwrap().modified().unwrap(), mtime);
    let f = env.dir.join(TOKEN_FILE);
    assert!(
        fs::symlink_metadata(&f).unwrap().file_type().is_file(),
        "link replaced by a regular file"
    );
    assert_eq!(mode_of(&f), 0o600);
    assert_eq!(names(&env.dir), vec![TOKEN_FILE.to_owned()]);
    assert_eq!(
        s.load().await.unwrap().unwrap().secret().expose(),
        "TOKSENTINEL-d1"
    );
}

/// Ruling 5a: token path is a directory: `Unavailable`, temp cleaned, directory untouched.
#[tokio::test]
async fn ac42_save_over_directory_token_refused_and_cleaned() {
    let env = fresh();
    let d = env.dir.join(TOKEN_FILE);
    fs::create_dir(&d).unwrap();
    put(&d, "inner", b"KEEP", 0o600);
    let before = snapshot(&d);
    let (sink, _g) = capture_logs();
    let r = store(&env.dir).save(&tok("TOKSENTINEL-d2", expiry())).await;
    assert_eq!(r.unwrap_err(), TokenError::Unavailable);
    assert_one_rule(&sink, "io", "token path is a directory");
    assert!(fs::symlink_metadata(&d).unwrap().is_dir(), "directory kept");
    assert_eq!(snapshot(&d), before, "directory content untouched");
    assert_eq!(
        names(&env.dir),
        vec![TOKEN_FILE.to_owned()],
        "temp must be cleaned up"
    );
}

/// Ruling 4: a stale temp that is a directory is refused, nothing else is created.
#[tokio::test]
async fn ac42_stale_temp_directory_refused() {
    let env = fresh();
    fs::create_dir(env.dir.join(TEMP_FILE)).unwrap();
    let (sink, _g) = capture_logs();
    let r = store(&env.dir).save(&tok("TOKSENTINEL-d3", expiry())).await;
    assert_eq!(r.unwrap_err(), TokenError::Unavailable);
    assert_one_rule(&sink, "io", "stale temp is a directory");
    assert!(
        !env.dir.join(TOKEN_FILE).exists(),
        "refused save must not create the token"
    );
    assert!(
        fs::symlink_metadata(env.dir.join(TEMP_FILE))
            .unwrap()
            .is_dir()
    );
}

/// T12 for save: refusals log one rule line naming the file; never the token.
#[tokio::test]
async fn ac42_save_refusals_name_their_rule_in_the_log() {
    let env = fresh();
    chmod(&env.dir, 0o755);
    let (sink, g) = capture_logs();
    assert_eq!(
        store(&env.dir)
            .save(&tok("TOKSENTINEL-e1", expiry()))
            .await
            .unwrap_err(),
        TokenError::Unavailable
    );
    assert_one_rule(&sink, "dir_mode", "wide dir");
    assert!(!sink.text().contains("TOKSENTINEL"));
    drop(g);
    chmod(&env.dir, 0o700);

    if modes_enforced() {
        let env = fresh();
        chmod(&env.dir, 0o500);
        let (sink, _g) = capture_logs();
        let r = store(&env.dir).save(&tok("TOKSENTINEL-e2", expiry())).await;
        chmod(&env.dir, 0o700);
        assert_eq!(r.unwrap_err(), TokenError::Unavailable);
        assert_one_rule(&sink, "io", "read-only dir");
        assert!(!sink.text().contains("TOKSENTINEL"));
    }
}

/// The secrets directory is a symlink to a good directory: save refuses it (rule `symlink`) and
/// writes nothing into the target.
#[tokio::test]
async fn ac42_save_symlinked_dir_refused() {
    let env = fresh();
    put(
        &env.dir,
        TOKEN_FILE,
        &token_json("TOKSENTINEL-old", EXPIRY_TEXT),
        0o600,
    );
    let link = env.tmp.path().join("secrets_link");
    symlink(&env.dir, &link).unwrap();
    let before = snapshot(&env.dir);
    let (sink, _g) = capture_logs();
    let r = store(&link).save(&tok("TOKSENTINEL-f1", expiry())).await;
    assert_eq!(r.unwrap_err(), TokenError::Unavailable);
    assert_one_rule(&sink, "symlink", "symlinked dir");
    assert_eq!(
        snapshot(&env.dir),
        before,
        "target directory written through the link"
    );
    assert!(!sink.text().contains("TOKSENTINEL"));
}
