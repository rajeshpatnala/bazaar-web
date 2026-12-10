//! Slice 4b (BZ-406a1 part two) AC-45: `FileTokenStore::clear` and secrecy (T16-T18). Written from the
//! must-test list before any developer code. Temp dirs only.
//!

#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::assert_is_empty,
    clippy::too_many_lines
)]

mod common;

use std::fs;
use std::path::Path;
use std::sync::Arc;

use bazaar_core::ports::{TokenError, TokenStore};
use bazaar_core::secret::{AccessToken, Secret};
use bazaar_data::secrets::{FileTokenStore, read_credentials};
use chrono::Duration;
use common::*;

fn store(dir: &Path) -> FileTokenStore {
    FileTokenStore::new(
        dir.to_path_buf(),
        Arc::new(TestClock::at(expiry() - Duration::hours(1))),
    )
}

#[tokio::test]
async fn ac45_clear_failure_is_error() {
    // present: removed
    let env = fresh();
    put(
        &env.dir,
        TOKEN_FILE,
        &token_json("TOKSENTINEL-clr", EXPIRY_TEXT),
        0o600,
    );
    store(&env.dir).clear().await.unwrap();
    assert!(
        !env.dir.join(TOKEN_FILE).exists(),
        "file must be gone after Ok"
    );
    assert!(store(&env.dir).load().await.unwrap().is_none());

    // missing: Ok(()), and nothing created
    let env2 = fresh();
    store(&env2.dir).clear().await.unwrap();
    assert!(names(&env2.dir).is_empty());
    // missing directory too: nothing to clear, nothing created
    let ghost = env2.tmp.path().join("ghost");
    store(&ghost).clear().await.unwrap();
    assert!(!ghost.exists(), "clear must not create the directory");

    // removal fails (read-only directory): TokenError, never reported as cleared, file still there
    if modes_enforced() {
        let env3 = fresh();
        let p = put(
            &env3.dir,
            TOKEN_FILE,
            &token_json("TOKSENTINEL-clr", EXPIRY_TEXT),
            0o600,
        );
        let before = fs::read(&p).unwrap();
        chmod(&env3.dir, 0o500);
        let (sink, _g) = capture_logs();
        let r = store(&env3.dir).clear().await;
        chmod(&env3.dir, 0o700);
        assert_eq!(
            r.err(),
            Some(TokenError::Unavailable),
            "failed removal must be an error"
        );
        assert_one_rule(&sink, "io", "failed removal");
        assert_eq!(
            fs::read(&p).unwrap(),
            before,
            "file must still be there, unchanged"
        );
    }
}

#[tokio::test]
async fn ac45_clear_removes_only_kite_token() {
    let env = fresh();
    put(&env.dir, KEY_FILE, b"KEYSENTINEL-sib\n", 0o600);
    put(&env.dir, SECRET_FILE, b"SECSENTINEL-sib\n", 0o600);
    put(
        &env.dir,
        TOKEN_FILE,
        &token_json("TOKSENTINEL-sib", EXPIRY_TEXT),
        0o600,
    );
    put(&env.dir, "kite_token.bak", b"unrelated", 0o600);
    let mut want = snapshot(&env.dir);
    want.remove(TOKEN_FILE);

    store(&env.dir).clear().await.unwrap();

    assert_eq!(
        snapshot(&env.dir),
        want,
        "only kite_token may disappear; bytes, modes, mtimes of the rest equal"
    );
    assert_eq!(mode_of(&env.dir), 0o700);
}

/// Clear must not follow a symlink at the token name and delete the target.
#[tokio::test]
async fn ac45_clear_on_symlink_never_touches_target() {
    let env = fresh();
    let target = put(env.tmp.path(), "elsewhere", b"PRECIOUS", 0o600);
    std::os::unix::fs::symlink(&target, env.dir.join(TOKEN_FILE)).unwrap();
    let before = (
        fs::read(&target).unwrap(),
        mode_of(&target),
        fs::metadata(&target).unwrap().modified().unwrap(),
    );
    store(&env.dir)
        .clear()
        .await
        .expect("ruling 5b: clear unlinks the link itself and returns Ok");
    assert_eq!(
        (
            fs::read(&target).unwrap(),
            mode_of(&target),
            fs::metadata(&target).unwrap().modified().unwrap()
        ),
        before,
        "target removed or changed"
    );
    assert!(
        fs::symlink_metadata(env.dir.join(TOKEN_FILE)).is_err(),
        "link must be gone"
    );
}

/// The token directory is a symlink to a good directory: clear must not delete a file in another
/// directory and report success.
#[tokio::test]
async fn ac45_clear_symlinked_dir_refused() {
    let env = fresh();
    put(
        &env.dir,
        TOKEN_FILE,
        &token_json("TOKSENTINEL-ld", EXPIRY_TEXT),
        0o600,
    );
    let link = env.tmp.path().join("secrets_link");
    std::os::unix::fs::symlink(&env.dir, &link).unwrap();
    let before = snapshot(&env.dir);
    // a trailing slash must not turn the link into the directory it points at
    for path in [link.clone(), link.join("")] {
        let (sink, _g) = capture_logs();
        assert_eq!(
            store(&path).clear().await.err(),
            Some(TokenError::Unavailable),
            "{}",
            path.display()
        );
        assert_one_rule(&sink, "symlink", "symlinked dir");
        assert!(!sink.text().contains("TOKSENTINEL"));
        assert_eq!(snapshot(&env.dir), before, "target directory changed");
    }
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink(),
        "link kept"
    );
}

/// Ruling 5b: clear does no mode checks, so it can recover a wide dir or a wide file.
#[tokio::test]
async fn ac45_clear_works_on_wide_dir_and_file() {
    let env = fresh();
    let p = put(
        &env.dir,
        TOKEN_FILE,
        &token_json("TOKSENTINEL-w", EXPIRY_TEXT),
        0o644,
    );
    chmod(&env.dir, 0o755);
    let r = store(&env.dir).clear().await;
    chmod(&env.dir, 0o700);
    r.unwrap();
    assert!(!p.exists(), "wide file must be removed");
}

/// Ruling 5b: token path is a directory: `Unavailable`, directory and its content kept.
#[tokio::test]
async fn ac45_clear_on_directory_token_refused() {
    let env = fresh();
    let d = env.dir.join(TOKEN_FILE);
    fs::create_dir(&d).unwrap();
    put(&d, "inner", b"KEEP", 0o600);
    let before = snapshot(&d);
    let (sink, _g) = capture_logs();
    assert_eq!(
        store(&env.dir).clear().await.err(),
        Some(TokenError::Unavailable)
    );
    assert_one_rule(&sink, "io", "token path is a directory");
    assert!(fs::symlink_metadata(&d).unwrap().is_dir());
    assert_eq!(snapshot(&d), before);
}

#[tokio::test]
async fn ac45_no_secret_in_debug_errors_or_logs() {
    const TOK: &str = "TOKSENTINEL-9d41f0b7";
    const KEY: &str = "KEYSENTINEL-9d41f0b7";
    const SEC: &str = "SECSENTINEL-9d41f0b7";
    const ECHO: &str = "TOKSENT-x"; // A1: a value serde/chrono might echo into an error
    let (sink, _guard) = capture_logs(); // current-thread runtime: covers the awaits

    let mut texts: Vec<String> = Vec::new();
    let mut note = |label: &str, s: String| texts.push(format!("[{label}] {s}"));

    // ok paths: store Debug, credentials Debug, token Debug
    let env = fresh();
    put(&env.dir, KEY_FILE, format!("{KEY}\n").as_bytes(), 0o600);
    put(&env.dir, SECRET_FILE, format!("{SEC}\n").as_bytes(), 0o600);
    let s = store(&env.dir);
    note("store", format!("{s:?} {s:#?}"));
    let creds = read_credentials(&env.dir).unwrap();
    note("creds", format!("{creds:?} {creds:#?}"));
    let t = AccessToken::new(Secret::new(TOK.to_owned()), expiry());
    s.save(&t).await.unwrap();
    let loaded = s.load().await.unwrap().unwrap();
    note("loaded", format!("{loaded:?} {loaded:#?}"));
    note("token", format!("{t:?} {t:#?}"));
    // a store that has held a token must not show it either
    note("store_after_use", format!("{s:?} {s:#?}"));
    s.clear().await.unwrap();

    // error paths: credential refusals carrying real secrets in the dir
    for (label, setup) in [
        ("cred_wide_file", 0_u8),
        ("cred_blank", 1),
        ("cred_big", 2),
        ("cred_symlink", 3),
        ("cred_missing", 4),
    ] {
        let e = fresh();
        put(&e.dir, KEY_FILE, format!("{KEY}\n").as_bytes(), 0o600);
        put(&e.dir, SECRET_FILE, format!("{SEC}\n").as_bytes(), 0o600);
        match setup {
            0 => chmod(&e.dir.join(KEY_FILE), 0o644),
            1 => {
                put(&e.dir, SECRET_FILE, b"  \n", 0o600);
            }
            2 => {
                put(
                    &e.dir,
                    KEY_FILE,
                    format!("{KEY}{}", "z".repeat(5000)).as_bytes(),
                    0o600,
                );
            }
            3 => {
                let out = put(e.tmp.path(), "o", format!("{KEY}\n").as_bytes(), 0o600);
                fs::remove_file(e.dir.join(KEY_FILE)).unwrap();
                std::os::unix::fs::symlink(out, e.dir.join(KEY_FILE)).unwrap();
            }
            _ => fs::remove_file(e.dir.join(KEY_FILE)).unwrap(),
        }
        let err = read_credentials(&e.dir).expect_err(label);
        note(label, format!("{err} | {err:?} | {err:#?}"));
    }

    // error paths: token store refusals with the token inside the file
    let wide = fresh();
    put(&wide.dir, TOKEN_FILE, &token_json(TOK, EXPIRY_TEXT), 0o644);
    let corrupt = fresh();
    put(
        &corrupt.dir,
        TOKEN_FILE,
        format!(r#"{{"version":9,"access_token":"{TOK}","expires_at":"{EXPIRY_TEXT}"}}"#)
            .as_bytes(),
        0o600,
    );
    // A1: serde / chrono error text must not echo the offending value
    let echo_version = fresh();
    put(
        &echo_version.dir,
        TOKEN_FILE,
        format!(r#"{{"version":"{ECHO}"}}"#).as_bytes(),
        0o600,
    );
    let echo_expiry = fresh();
    put(
        &echo_expiry.dir,
        TOKEN_FILE,
        format!(r#"{{"version":1,"access_token":123,"expires_at":"{ECHO}"}}"#).as_bytes(),
        0o600,
    );
    let echo_expiry2 = fresh();
    put(
        &echo_expiry2.dir,
        TOKEN_FILE,
        format!(r#"{{"version":1,"access_token":"{TOK}","expires_at":"{ECHO}"}}"#).as_bytes(),
        0o600,
    );
    let expired = fresh();
    put(
        &expired.dir,
        TOKEN_FILE,
        &token_json(TOK, EXPIRY_TEXT),
        0o600,
    );
    for (label, dir) in [
        ("tok_wide", &wide.dir),
        ("tok_corrupt", &corrupt.dir),
        ("tok_echo_version", &echo_version.dir),
        ("tok_echo_expiry", &echo_expiry.dir),
        ("tok_echo_expiry2", &echo_expiry2.dir),
    ] {
        let e = store(dir).load().await.expect_err(label);
        note(label, format!("{e} | {e:?} | {e:#?}"));
    }
    let late = FileTokenStore::new(
        expired.dir.clone(),
        Arc::new(TestClock::at(expiry() + Duration::seconds(1))),
    );
    assert!(late.load().await.unwrap().is_none());
    let ro = fresh();
    if modes_enforced() {
        chmod(&ro.dir, 0o500);
        let e = store(&ro.dir).save(&t).await.expect_err("read-only dir");
        note("save_ro", format!("{e} | {e:?}"));
        let e2 = store(&ro.dir).clear().await; // nothing to clear: Ok
        note("clear_ro", format!("{e2:?}"));
        chmod(&ro.dir, 0o700);
        // a failed removal, with the token in the file
        put(&ro.dir, TOKEN_FILE, &token_json(TOK, EXPIRY_TEXT), 0o600);
        chmod(&ro.dir, 0o500);
        let e3 = store(&ro.dir).clear().await.expect_err("failed removal");
        note("clear_fail", format!("{e3} | {e3:?}"));
        chmod(&ro.dir, 0o700);
    }

    let logs = sink.text();
    note("logs", logs.clone());
    // non-vacuous: the refusals above must really have been logged, each with file and rule
    assert!(
        !logs.trim().is_empty(),
        "nothing was logged: the log check proved nothing"
    );
    let rules = sink.rule_lines();
    assert!(
        rules.iter().all(|l| l.contains("file=kite_token")),
        "a refusal line without the file: {rules:?}"
    );
    for want in ["rule=file_mode", "rule=version", "rule=bad_expires_at"] {
        assert!(
            rules.iter().any(|l| l.contains(want)),
            "no log line with {want}: {rules:?}"
        );
    }
    if modes_enforced() {
        assert!(
            rules.iter().any(|l| l.contains("rule=io")),
            "no log line with rule=io: {rules:?}"
        );
    }
    for text in &texts {
        for secret in [TOK, KEY, SEC, ECHO] {
            assert!(!text.contains(secret), "secret {secret} found in: {text}");
        }
        for banned in [
            "expected",
            "invalid type",
            "unknown variant",
            "ParseError",
            "premature end",
        ] {
            if text.starts_with("[tok_") || text.starts_with("[logs]") {
                assert!(
                    !text.contains(banned),
                    "serde/chrono error text ({banned}) in: {text}"
                );
            }
        }
    }
    // category only: no directory path and no io::Error text in any log line or error.
    // Every temp dir of this test sits under the system temp dir (store Debug is not checked).
    let tmp_root = std::env::temp_dir();
    let tmp_root = tmp_root.to_str().unwrap().trim_end_matches('/');
    assert!(
        env.dir.to_str().unwrap().starts_with(tmp_root),
        "the path check would prove nothing"
    );
    for text in texts.iter().filter(|t| !t.starts_with("[store")) {
        for banned in [tmp_root, "os error", "Permission denied", "No such file"] {
            assert!(
                !text.contains(banned),
                "path or io text ({banned}) in: {text}"
            );
        }
    }
    // credential errors name the file and the category: spot-check one
    let e = fresh();
    put(&e.dir, KEY_FILE, b"x\n", 0o644);
    put(&e.dir, SECRET_FILE, b"x\n", 0o600);
    let msg = read_credentials(&e.dir).unwrap_err().to_string();
    assert!(msg.contains(KEY_FILE), "{msg}");
}
