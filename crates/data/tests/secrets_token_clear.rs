//! Slice 4 (BZ-406a1) AC-45: `FileTokenStore::clear` and secrecy (T16-T18). Written from the
//! must-test list before any developer code. Temp dirs only.
//!
//! The log test needs `tracing` and `tracing-subscriber` as dev-dependencies of `bazaar-data`
//! (workspace versions already exist); the developer adds them to `crates/data/Cargo.toml`.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};

use bazaar_core::ports::{TokenError, TokenStore};
use bazaar_core::secret::{AccessToken, Secret};
use bazaar_data::secrets::{FileTokenStore, read_credentials};
use chrono::Duration;
use common::*;
use tracing_subscriber::fmt::MakeWriter;

fn store(dir: &Path) -> FileTokenStore {
    FileTokenStore::new(dir.to_path_buf(), Arc::new(TestClock::at(expiry() - Duration::hours(1))))
}

#[tokio::test]
async fn ac45_clear_failure_is_error() {
    // present: removed
    let env = fresh();
    put(&env.dir, TOKEN_FILE, &token_json("TOKSENTINEL-clr", EXPIRY_TEXT), 0o600);
    store(&env.dir).clear().await.unwrap();
    assert!(!env.dir.join(TOKEN_FILE).exists(), "file must be gone after Ok");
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
        let p = put(&env3.dir, TOKEN_FILE, &token_json("TOKSENTINEL-clr", EXPIRY_TEXT), 0o600);
        let before = fs::read(&p).unwrap();
        chmod(&env3.dir, 0o500);
        let r = store(&env3.dir).clear().await;
        chmod(&env3.dir, 0o700);
        assert_eq!(r.err(), Some(TokenError::Unavailable), "failed removal must be an error");
        assert_eq!(fs::read(&p).unwrap(), before, "file must still be there, unchanged");
    }
}

#[tokio::test]
async fn ac45_clear_removes_only_kite_token() {
    let env = fresh();
    put(&env.dir, KEY_FILE, b"KEYSENTINEL-sib\n", 0o600);
    put(&env.dir, SECRET_FILE, b"SECSENTINEL-sib\n", 0o600);
    put(&env.dir, TOKEN_FILE, &token_json("TOKSENTINEL-sib", EXPIRY_TEXT), 0o600);
    put(&env.dir, "kite_token.bak", b"unrelated", 0o600);
    let mut want = snapshot(&env.dir);
    want.remove(TOKEN_FILE);

    store(&env.dir).clear().await.unwrap();

    assert_eq!(snapshot(&env.dir), want, "only kite_token may disappear; bytes, modes, mtimes of the rest equal");
    assert_eq!(mode_of(&env.dir), 0o700);
}

/// Clear must not follow a symlink at the token name and delete the target.
#[tokio::test]
async fn ac45_clear_on_symlink_never_touches_target() {
    let env = fresh();
    let target = put(env.tmp.path(), "elsewhere", b"PRECIOUS", 0o600);
    std::os::unix::fs::symlink(&target, env.dir.join(TOKEN_FILE)).unwrap();
    let r = store(&env.dir).clear().await;
    assert!(target.exists() && fs::read(&target).unwrap() == b"PRECIOUS", "target removed or changed");
    // removing the link itself or refusing are both safe; a lie ("cleared" with the link still
    // there) is not.
    if r.is_ok() {
        assert!(fs::symlink_metadata(env.dir.join(TOKEN_FILE)).is_err(), "Ok but link still present");
    }
}

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);
impl Write for Sink {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl<'a> MakeWriter<'a> for Sink {
    type Writer = Sink;
    fn make_writer(&'a self) -> Sink {
        self.clone()
    }
}

#[tokio::test]
async fn ac45_no_secret_in_debug_errors_or_logs() {
    const TOK: &str = "TOKSENTINEL-9d41f0b7";
    const KEY: &str = "KEYSENTINEL-9d41f0b7";
    const SEC: &str = "SECSENTINEL-9d41f0b7";
    let sink = Sink::default();
    let sub = tracing_subscriber::fmt()
        .with_writer(sink.clone())
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let _guard = tracing::subscriber::set_default(sub); // current-thread runtime: covers the awaits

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
    note("loaded", format!("{loaded:?}"));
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
                put(&e.dir, KEY_FILE, format!("{KEY}{}", "z".repeat(5000)).as_bytes(), 0o600);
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
    put(&corrupt.dir, TOKEN_FILE, format!(r#"{{"version":9,"access_token":"{TOK}"}}"#).as_bytes(), 0o600);
    let expired = fresh();
    put(&expired.dir, TOKEN_FILE, &token_json(TOK, EXPIRY_TEXT), 0o600);
    for (label, dir) in [("tok_wide", &wide.dir), ("tok_corrupt", &corrupt.dir)] {
        let e = store(dir).load().await.expect_err(label);
        note(label, format!("{e} | {e:?}"));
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
    }

    let logs = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
    note("logs", logs.clone());
    for text in &texts {
        for secret in [TOK, KEY, SEC] {
            assert!(!text.contains(secret), "secret {secret} found in: {text}");
        }
    }
    // credential errors name the file and the category: spot-check one
    let e = fresh();
    put(&e.dir, KEY_FILE, b"x\n", 0o644);
    put(&e.dir, SECRET_FILE, b"x\n", 0o600);
    let msg = read_credentials(&e.dir).unwrap_err().to_string();
    assert!(msg.contains(KEY_FILE), "{msg}");
}
