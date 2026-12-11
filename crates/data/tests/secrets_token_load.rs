//! Slice 4b (BZ-406a1 part two) AC-43/44: `FileTokenStore::load` (T4 token part, T11-T15, T19).
//! Written from the must-test list before any developer code. Temp dirs only.
//!
//! Category mapping asserted here (proposed to the list, see LIVE-s4-test-notes.md): a file that
//! cannot be trusted or read (symlink, wide mode, unreadable) is `Unavailable`; content that is
//! read but wrong (bad JSON, version, blank token, bad expiry, missing field, over 4 KiB) is
//! `Corrupt`.

#![cfg(unix)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::doc_markdown,
    clippy::too_many_lines
)]

mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::Path;
use std::sync::Arc;

use bazaar_core::ports::{TokenError, TokenStore};
use bazaar_core::secret::{AccessToken, Secret};
use bazaar_data::secrets::FileTokenStore;
use chrono::Duration;
use common::*;

fn store_with(dir: &Path, clock: Arc<TestClock>) -> FileTokenStore {
    FileTokenStore::new(dir.to_path_buf(), clock)
}

fn store(dir: &Path) -> FileTokenStore {
    store_with(dir, Arc::new(TestClock::at(expiry() - Duration::hours(10))))
}

const TOKEN: &str = "TOKSENTINEL-load-77e1";

/// Every "load must refuse" case, as (label, expected error, setup that leaves a dir `d`).
type Setup = Box<dyn Fn(&Env)>;
/// (label, expected error, expected logged `rule=`, setup)
fn refused_cases() -> Vec<(&'static str, TokenError, &'static str, Setup)> {
    let c = TokenError::Corrupt;
    let u = TokenError::Unavailable;
    let w = |body: Vec<u8>| -> Setup {
        Box::new(move |e: &Env| {
            put(&e.dir, TOKEN_FILE, &body, 0o600);
        })
    };
    let json = |s: &'static str| w(s.as_bytes().to_vec());
    vec![
        ("bad_json", c, "bad_json", json("not json at all")),
        (
            "truncated",
            c,
            "bad_json",
            json(r#"{"version":1,"access_token":"TOKSENTINEL-load-77e1","expires_a"#),
        ),
        ("empty_file", c, "bad_json", json("")),
        (
            "version_0",
            c,
            "version",
            json(
                r#"{"version":0,"access_token":"TOKSENTINEL-load-77e1","expires_at":"2026-12-07T06:00:00+05:30"}"#,
            ),
        ),
        (
            "version_2",
            c,
            "version",
            json(
                r#"{"version":2,"access_token":"TOKSENTINEL-load-77e1","expires_at":"2026-12-07T06:00:00+05:30"}"#,
            ),
        ),
        (
            "blank_token",
            c,
            "blank_token",
            json(r#"{"version":1,"access_token":"   ","expires_at":"2026-12-07T06:00:00+05:30"}"#),
        ),
        (
            "bad_expires_at",
            c,
            "bad_expires_at",
            json(r#"{"version":1,"access_token":"TOKSENTINEL-load-77e1","expires_at":"tomorrow"}"#),
        ),
        (
            "missing_expires_at",
            c,
            "missing_field",
            json(r#"{"version":1,"access_token":"TOKSENTINEL-load-77e1"}"#),
        ),
        (
            "missing_version",
            c,
            "missing_field",
            json(
                r#"{"access_token":"TOKSENTINEL-load-77e1","expires_at":"2026-12-07T06:00:00+05:30"}"#,
            ),
        ),
        (
            "missing_access_token",
            c,
            "missing_field",
            json(r#"{"version":1,"expires_at":"2026-12-07T06:00:00+05:30"}"#),
        ),
        (
            "over_4_kib",
            c,
            "too_large",
            w({
                let mut b = token_json(&"x".repeat(4200), EXPIRY_TEXT);
                b.push(b'\n');
                b
            }),
        ),
        (
            "wide_file_0644",
            u,
            "file_mode",
            Box::new(|e: &Env| {
                put(&e.dir, TOKEN_FILE, &token_json(TOKEN, EXPIRY_TEXT), 0o644);
            }),
        ),
        (
            "wide_file_0660",
            u,
            "file_mode",
            Box::new(|e: &Env| {
                put(&e.dir, TOKEN_FILE, &token_json(TOKEN, EXPIRY_TEXT), 0o660);
            }),
        ),
        (
            "wide_dir_0755",
            u,
            "dir_mode",
            Box::new(|e: &Env| {
                put(&e.dir, TOKEN_FILE, &token_json(TOKEN, EXPIRY_TEXT), 0o600);
                chmod(&e.dir, 0o755);
            }),
        ),
        (
            "symlink_to_good_file",
            u,
            "symlink",
            Box::new(|e: &Env| {
                let t = put(
                    e.tmp.path(),
                    "elsewhere",
                    &token_json(TOKEN, EXPIRY_TEXT),
                    0o600,
                );
                symlink(t, e.dir.join(TOKEN_FILE)).unwrap();
            }),
        ),
        (
            "symlink_dangling",
            u,
            "symlink",
            Box::new(|e: &Env| {
                symlink(e.tmp.path().join("nowhere"), e.dir.join(TOKEN_FILE)).unwrap();
            }),
        ),
        (
            "token_is_a_directory",
            u,
            "not_regular",
            Box::new(|e: &Env| {
                fs::create_dir(e.dir.join(TOKEN_FILE)).unwrap();
            }),
        ),
    ]
}

#[tokio::test]
async fn ac43_no_file_is_none() {
    let env = fresh();
    let before = snapshot(&env.dir);
    assert!(store(&env.dir).load().await.unwrap().is_none());
    assert_eq!(snapshot(&env.dir), before);
    assert!(names(&env.dir).is_empty(), "load must create nothing");
    assert_eq!(mode_of(&env.dir), 0o700);

    // never logged in: the directory itself does not exist yet
    let ghost = env.tmp.path().join("ghost");
    assert!(store(&ghost).load().await.unwrap().is_none());
    assert!(!ghost.exists(), "load must not create the directory");
}

/// Only a truly missing directory or file is `Ok(None)`: a directory path that cannot be used
/// is an error, never "not logged in yet".
#[tokio::test]
async fn ac43_dir_not_usable_is_error_not_none() {
    let token = || AccessToken::new(Secret::new(TOKEN.to_owned()), expiry());

    // (a) the directory path is a regular file
    let env = fresh();
    let file = put(env.tmp.path(), "plain", b"KEEP", 0o600);
    let (sink, g) = capture_logs();
    assert_eq!(
        store(&file).load().await.err(),
        Some(TokenError::Unavailable)
    );
    assert_one_rule(&sink, "not_regular", "dir is a regular file");
    drop(g);
    assert_eq!(fs::read(&file).unwrap(), b"KEEP");

    // (b) the directory is a dangling symlink
    let env = fresh();
    let target = env.tmp.path().join("nowhere");
    let link = env.tmp.path().join("dangling");
    symlink(&target, &link).unwrap();
    let (sink, g) = capture_logs();
    assert_eq!(
        store(&link).load().await.err(),
        Some(TokenError::Unavailable)
    );
    assert_one_rule(&sink, "symlink", "load, dangling dir link");
    drop(g);
    let (sink, g) = capture_logs();
    assert_eq!(
        store(&link).save(&token()).await.err(),
        Some(TokenError::Unavailable)
    );
    assert_one_rule(&sink, "symlink", "save, dangling dir link");
    drop(g);
    assert!(
        fs::symlink_metadata(&target).is_err(),
        "save created the link target"
    );

    // (c) a trailing `/` or `/.` must not turn a link into the directory it points at
    let env = fresh();
    put(&env.dir, TOKEN_FILE, &token_json(TOKEN, EXPIRY_TEXT), 0o600);
    let link = env.tmp.path().join("secrets_link");
    symlink(&env.dir, &link).unwrap();
    let before = snapshot(&env.dir);
    for suffix in ["/", "/."] {
        let mut raw = link.clone().into_os_string();
        raw.push(suffix);
        let s = store(Path::new(&raw));
        for op in ["load", "save", "clear"] {
            let (sink, _g) = capture_logs();
            let err = match op {
                "load" => s.load().await.err(),
                "save" => s.save(&token()).await.err(),
                _ => s.clear().await.err(),
            };
            let ctx = format!("{op} through link{suffix}");
            assert_eq!(err, Some(TokenError::Unavailable), "{ctx}");
            assert_one_rule(&sink, "symlink", &ctx);
            assert_eq!(snapshot(&env.dir), before, "{ctx}: target changed");
        }
    }
}

#[tokio::test]
async fn ac43_corrupt_token_file_is_error_not_repaired() {
    for (label, want, _rule, setup) in refused_cases().into_iter().filter(|(l, _, _, _)| {
        !l.starts_with("wide_") && !l.starts_with("symlink") && *l != "token_is_a_directory"
    }) {
        let env = fresh();
        setup(&env);
        let before = snapshot(&env.dir);
        let got = store(&env.dir).load().await;
        assert_eq!(got.err(), Some(want), "case {label}");
        assert_eq!(
            snapshot(&env.dir),
            before,
            "case {label}: bytes, mtime or listing changed"
        );
    }
    // unreadable (mode 0000 is narrower than 0600, so only the read itself fails)
    if modes_enforced() {
        let env = fresh();
        let body = token_json(TOKEN, EXPIRY_TEXT);
        let p = put(&env.dir, TOKEN_FILE, &body, 0o000);
        // `snapshot` reads bytes, which a 0000 file refuses: compare metadata only here.
        let stat = || {
            let m = fs::symlink_metadata(&p).unwrap();
            (m.mode(), m.ino(), m.len(), m.modified().unwrap())
        };
        let before = stat();
        assert_eq!(
            store(&env.dir).load().await.err(),
            Some(TokenError::Unavailable),
            "unreadable"
        );
        assert_eq!(stat(), before, "unreadable: mode, file or mtime changed");
        let listing: Vec<_> = fs::read_dir(&env.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(listing, [TOKEN_FILE], "unreadable: listing changed");
        chmod(&p, 0o600);
        assert_eq!(fs::read(&p).unwrap(), body, "unreadable: bytes changed");
    }
}

#[tokio::test]
async fn ac43_wide_permissions_is_error() {
    for (label, mode_target) in [
        ("file 0644", 0o644),
        ("file 0660", 0o660),
        ("file 0604", 0o604),
    ] {
        let env = fresh();
        let p = put(
            &env.dir,
            TOKEN_FILE,
            &token_json(TOKEN, EXPIRY_TEXT),
            mode_target,
        );
        let before = snapshot(&env.dir);
        let (sink, _g) = capture_logs();
        assert_eq!(
            store(&env.dir).load().await.err(),
            Some(TokenError::Unavailable),
            "{label}"
        );
        assert_one_rule(&sink, "file_mode", label);
        assert_eq!(mode_of(&p), mode_target, "{label}: load must not chmod");
        assert_eq!(snapshot(&env.dir), before, "{label}: not rewritten");
    }
    for dir_mode in [0o750, 0o755, 0o770] {
        let env = fresh();
        put(&env.dir, TOKEN_FILE, &token_json(TOKEN, EXPIRY_TEXT), 0o600);
        chmod(&env.dir, dir_mode);
        let before = snapshot(&env.dir);
        let (sink, _g) = capture_logs();
        assert_eq!(
            store(&env.dir).load().await.err(),
            Some(TokenError::Unavailable),
            "dir {dir_mode:o}"
        );
        assert_one_rule(&sink, "dir_mode", &format!("dir {dir_mode:o}"));
        assert_eq!(mode_of(&env.dir), dir_mode, "load must not chmod the dir");
        assert_eq!(snapshot(&env.dir), before);
        chmod(&env.dir, 0o700);
    }
}

#[tokio::test]
async fn ac43_symlink_token_is_error() {
    // good symlink: refused, and the target (which holds a valid token) is untouched
    let env = fresh();
    let target = put(
        env.tmp.path(),
        "elsewhere",
        &token_json(TOKEN, EXPIRY_TEXT),
        0o600,
    );
    symlink(&target, env.dir.join(TOKEN_FILE)).unwrap();
    let t_before = (
        fs::read(&target).unwrap(),
        fs::metadata(&target).unwrap().modified().unwrap(),
    );
    let r = store(&env.dir).load().await;
    assert_eq!(
        r.err(),
        Some(TokenError::Unavailable),
        "a symlink must be an error, not a token"
    );
    assert_eq!(
        (
            fs::read(&target).unwrap(),
            fs::metadata(&target).unwrap().modified().unwrap()
        ),
        t_before
    );
    assert!(
        fs::symlink_metadata(env.dir.join(TOKEN_FILE))
            .unwrap()
            .file_type()
            .is_symlink(),
        "link kept"
    );

    // dangling symlink: an error, not "no token" (Ok(None))
    let env = fresh();
    symlink(env.tmp.path().join("nowhere"), env.dir.join(TOKEN_FILE)).unwrap();
    assert_eq!(
        store(&env.dir).load().await.err(),
        Some(TokenError::Unavailable)
    );

    // the secrets directory is a symlink to a good directory holding a good token
    let env = fresh();
    put(&env.dir, TOKEN_FILE, &token_json(TOKEN, EXPIRY_TEXT), 0o600);
    let link = env.tmp.path().join("secrets_link");
    symlink(&env.dir, &link).unwrap();
    let before = snapshot(&env.dir);
    let (sink, _g) = capture_logs();
    assert_eq!(
        store(&link).load().await.err(),
        Some(TokenError::Unavailable)
    );
    assert_one_rule(&sink, "symlink", "symlinked dir");
    assert_eq!(snapshot(&env.dir), before);
}

#[tokio::test]
async fn ac43_load_never_mutates() {
    for (label, _want, _rule, setup) in refused_cases() {
        let env = fresh();
        setup(&env);
        let dir_mode = mode_of(&env.dir);
        let before = snapshot(&env.dir);
        let s = store(&env.dir);
        let _ = s.load().await; // outcome checked by the tests above; here only: no change
        let _ = s.load().await; // twice: still nothing
        assert_eq!(
            snapshot(&env.dir),
            before,
            "case {label}: dir listing/bytes/modes/mtimes changed"
        );
        assert_eq!(
            mode_of(&env.dir),
            dir_mode,
            "case {label}: dir mode changed"
        );
        chmod(&env.dir, 0o700);
    }
    // success path and expired path too
    let env = fresh();
    put(&env.dir, TOKEN_FILE, &token_json(TOKEN, EXPIRY_TEXT), 0o600);
    let before = snapshot(&env.dir);
    let clock = Arc::new(TestClock::at(expiry() + Duration::hours(1)));
    assert!(store_with(&env.dir, clock).load().await.unwrap().is_none());
    assert_eq!(
        snapshot(&env.dir),
        before,
        "expired token must stay on disk"
    );
}

#[tokio::test]
async fn ac44_expired_token_not_returned() {
    let env = fresh();
    put(&env.dir, TOKEN_FILE, &token_json(TOKEN, EXPIRY_TEXT), 0o600);
    let before = snapshot(&env.dir);

    // one second before: returned, every field equal
    let clock = Arc::new(TestClock::at(expiry() - Duration::seconds(1)));
    let s = store_with(&env.dir, Arc::clone(&clock));
    let t = s
        .load()
        .await
        .unwrap()
        .expect("valid one second before expiry");
    assert_eq!(t.secret().expose(), TOKEN);
    assert_eq!(t.expires_at(), expiry());
    assert!(clock.calls() >= 1, "the store must ask the injected Clock");

    // at expiry and one second after: Ok(None), file still there
    for delta in [0, 1, 3600] {
        let clock = Arc::new(TestClock::at(expiry() + Duration::seconds(delta)));
        let s = store_with(&env.dir, Arc::clone(&clock));
        assert!(s.load().await.unwrap().is_none(), "expired at +{delta}s");
        assert!(clock.calls() >= 1, "Clock not consulted at +{delta}s");
        assert_eq!(
            snapshot(&env.dir),
            before,
            "expired token file must be left for clear"
        );
    }
}

#[tokio::test]
async fn ac44_expiry_judged_each_load() {
    let env = fresh();
    put(&env.dir, TOKEN_FILE, &token_json(TOKEN, EXPIRY_TEXT), 0o600);
    let clock = Arc::new(TestClock::at(expiry() - Duration::minutes(5)));
    let s = store_with(&env.dir, Arc::clone(&clock));
    assert!(s.load().await.unwrap().is_some());
    clock.set(expiry() + Duration::minutes(5));
    assert!(
        s.load().await.unwrap().is_none(),
        "must not cache the earlier 'valid'"
    );
    clock.set(expiry() - Duration::minutes(5)); // clock stepped back
    assert!(
        s.load().await.unwrap().is_some(),
        "must not cache the earlier 'expired'"
    );
    clock.set(expiry());
    assert!(s.load().await.unwrap().is_none());
}

/// Size cap boundary: valid JSON of exactly 4096 bytes loads; one byte more is `too_large`.
#[tokio::test]
async fn ac43_token_size_boundary() {
    let env = fresh();
    let mut body = token_json(TOKEN, EXPIRY_TEXT);
    body.resize(4096, b' ');
    put(&env.dir, TOKEN_FILE, &body, 0o600);
    let t = store(&env.dir)
        .load()
        .await
        .unwrap()
        .expect("4096 bytes must load");
    assert_eq!(t.secret().expose(), TOKEN);

    body.push(b' ');
    put(&env.dir, TOKEN_FILE, &body, 0o600);
    let before = snapshot(&env.dir);
    let (sink, _g) = capture_logs();
    assert_eq!(
        store(&env.dir).load().await.err(),
        Some(TokenError::Corrupt)
    );
    assert_one_rule(&sink, "too_large", "4097 bytes");
    assert_eq!(snapshot(&env.dir), before);
}

/// Every `.rs` file under `dir` that can hold store code: all of `src` except the modules that
/// existed before the store and any test files. A new child or sibling module is scanned.
fn store_sources(src: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(dir).expect("readable source dir") {
        let path = entry.expect("source entry").path();
        let rel = path
            .strip_prefix(src)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if ["kite", "instruments", "bars.rs"].contains(&rel.as_str())
            || ["tests", "tests.rs"].contains(&name.as_str())
        {
            continue;
        }
        if path.is_dir() {
            store_sources(src, &path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push((rel, fs::read_to_string(&path).expect("readable source")));
        }
    }
}

/// No wall-clock read in any non-test source file of the store.
#[test]
fn ac44_store_source_has_no_wall_clock() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    store_sources(&src, &src, &mut files);
    assert!(
        files
            .iter()
            .any(|(_, text)| text.contains("impl TokenStore for FileTokenStore")),
        "the scan never saw the store's TokenStore impl: it proved nothing"
    );
    for (file, text) in &files {
        // cut at an inline test module only: a test seam's own cfg(test) must not hide code
        let code = text.split("#[cfg(test)]\nmod tests {").next().unwrap();
        for banned in [
            "SystemTime::now",
            "Utc::now",
            "Local::now",
            "Instant::now",
            "SystemClock",
            ".elapsed()",
        ] {
            assert!(
                !code.contains(banned),
                "{file} reads the wall clock via {banned}"
            );
        }
    }
}

/// T12: every refusal is logged once with the file and the rule that refused it, so a wrong
/// rule (version_2 refused as bad_json) fails here even though the category is the same.
#[tokio::test]
async fn ac43_every_refusal_names_its_rule_in_the_log() {
    for (label, want, rule, setup) in refused_cases() {
        let env = fresh();
        setup(&env);
        let (sink, _g) = capture_logs();
        let got = store(&env.dir).load().await;
        assert_eq!(got.err(), Some(want), "case {label}");
        assert_one_rule(&sink, rule, label);
        let text = sink.text();
        assert!(
            !text.contains("TOKSENTINEL"),
            "case {label}: token in log: {text}"
        );
        chmod(&env.dir, 0o700);
    }
    if modes_enforced() {
        let env = fresh();
        put(&env.dir, TOKEN_FILE, &token_json(TOKEN, EXPIRY_TEXT), 0o000);
        let (sink, _g) = capture_logs();
        assert_eq!(
            store(&env.dir).load().await.err(),
            Some(TokenError::Unavailable)
        );
        assert_one_rule(&sink, "io", "unreadable 0000");
        chmod(&env.dir.join(TOKEN_FILE), 0o600);
    }
    // not UTF-8 (A3): Corrupt, rule not_utf8
    let env = fresh();
    put(&env.dir, TOKEN_FILE, b"\xff\xfe{\"version\":1}", 0o600);
    let (sink, _g) = capture_logs();
    assert_eq!(
        store(&env.dir).load().await.err(),
        Some(TokenError::Corrupt)
    );
    assert_one_rule(&sink, "not_utf8", "non-utf8");
}

/// T13 positive controls: narrower-than-0600/0700 modes load (ruling 5c); owner-exec, setuid,
/// setgid and sticky on the file are refused.
#[tokio::test]
async fn ac43_narrow_modes_load_and_owner_exec_refused() {
    let env = fresh();
    let p = put(&env.dir, TOKEN_FILE, &token_json(TOKEN, EXPIRY_TEXT), 0o400);
    let t = store(&env.dir)
        .load()
        .await
        .unwrap()
        .expect("0400 token file must load");
    assert_eq!(t.secret().expose(), TOKEN);
    assert_eq!(mode_of(&p), 0o400, "load must not chmod");

    let env = fresh();
    put(&env.dir, TOKEN_FILE, &token_json(TOKEN, EXPIRY_TEXT), 0o600);
    chmod(&env.dir, 0o500);
    let r = store(&env.dir).load().await;
    chmod(&env.dir, 0o700);
    assert!(r.unwrap().is_some(), "0500 dir must load");

    for mode in [0o700, 0o4600, 0o2600, 0o1600] {
        let env = fresh();
        put(&env.dir, TOKEN_FILE, &token_json(TOKEN, EXPIRY_TEXT), mode);
        let (sink, _g) = capture_logs();
        assert_eq!(
            store(&env.dir).load().await.err(),
            Some(TokenError::Unavailable),
            "file {mode:o}"
        );
        assert_one_rule(&sink, "file_mode", &format!("file {mode:o}"));
    }
}

/// A2: any valid RFC 3339 offset is accepted and normalised to IST. A3: unknown field ignored.
#[tokio::test]
async fn ac43_expiry_offset_normalised_and_extra_field_ignored() {
    let env = fresh();
    put(
        &env.dir,
        TOKEN_FILE,
        &token_json(TOKEN, "2026-12-07T00:30:00Z"),
        0o600,
    );
    let t = store(&env.dir).load().await.unwrap().unwrap();
    assert_eq!(t.expires_at(), expiry(), "Z value is the same instant");
    assert_eq!(
        t.expires_at().timezone(),
        chrono_tz::Asia::Kolkata,
        "normalised to IST"
    );

    put(
        &env.dir,
        TOKEN_FILE,
        format!(r#"{{"version":1,"access_token":"{TOKEN}","expires_at":"{EXPIRY_TEXT}","extra":"ignored"}}"#).as_bytes(),
        0o600,
    );
    let t = store(&env.dir)
        .load()
        .await
        .unwrap()
        .expect("unknown field tolerated");
    assert_eq!(t.secret().expose(), TOKEN);
}
