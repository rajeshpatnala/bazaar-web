//! Slice 4 (BZ-406a1) AC-41: `read_credentials`. Written from the must-test list (T1-T4), before
//! any developer code. Temp dirs only; modes set with an explicit chmod.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::fs;
use std::os::unix::fs::symlink;

use bazaar_data::secrets::{CredentialErrorKind as K, read_credentials};
use common::*;

const KEY: &str = "KEYSENTINEL-1c9e44aa";
const SECRET: &str = "SECSENTINEL-5b02d7f1";

fn good_pair(env: &Env) {
    put(&env.dir, KEY_FILE, format!("{KEY}\n").as_bytes(), 0o600);
    put(
        &env.dir,
        SECRET_FILE,
        format!("{SECRET}\n").as_bytes(),
        0o600,
    );
}

/// Error for `read_credentials`, asserting it is a refusal of `kind` that names `file` and
/// never shows a sentinel or file content.
fn refused(env: &Env, kind: K, file: &str) {
    let err = read_credentials(&env.dir).expect_err("must refuse");
    assert_eq!(err.kind(), kind, "wrong rule refused: {err}");
    assert_eq!(err.file(), file, "wrong file named: {err}");
    let text = format!("{err} | {err:?}");
    assert!(text.contains(file), "error must name the file: {text}");
    assert!(
        !text.contains(KEY) && !text.contains(SECRET),
        "secret in error: {text}"
    );
}

#[test]
fn ac41_credentials_read_and_newline_trimmed() {
    let env = fresh();
    put(&env.dir, KEY_FILE, b"abc def\n", 0o600); // inner space kept
    put(&env.dir, SECRET_FILE, b"s3cret  x\n\n", 0o600); // only ONE newline trimmed
    let before = snapshot(&env.dir);
    let c = read_credentials(&env.dir).unwrap();
    assert_eq!(c.api_key().expose(), "abc def");
    assert_eq!(c.api_secret().expose(), "s3cret  x\n");
    assert_eq!(
        snapshot(&env.dir),
        before,
        "reading must not touch the directory"
    );
    // no trailing newline at all is fine too
    put(&env.dir, KEY_FILE, b"nonl", 0o600);
    assert_eq!(
        read_credentials(&env.dir).unwrap().api_key().expose(),
        "nonl"
    );
}

#[test]
fn ac41_missing_or_blank_credential_refused() {
    // missing (either file)
    let env1 = fresh();
    put(&env1.dir, SECRET_FILE, b"x\n", 0o600);
    refused(&env1, K::Missing, KEY_FILE);
    let env2 = fresh();
    put(&env2.dir, KEY_FILE, b"x\n", 0o600);
    refused(&env2, K::Missing, SECRET_FILE);

    // empty, blank (spaces + newline), newline only
    for body in [&b""[..], b"   \n", b"\n", b" \t \n"] {
        let env = fresh();
        good_pair(&env);
        put(&env.dir, SECRET_FILE, body, 0o600);
        refused(&env, K::Blank, SECRET_FILE);
    }

    // size cap: 4097 refused, 4096 accepted (content never echoed)
    let env = fresh();
    good_pair(&env);
    put(&env.dir, KEY_FILE, &vec![b'a'; 4097], 0o600);
    refused(&env, K::TooLarge, KEY_FILE);
    put(&env.dir, KEY_FILE, &vec![b'a'; 4096], 0o600);
    let c = read_credentials(&env.dir).unwrap();
    assert_eq!(c.api_key().expose().len(), 4096);
}

#[test]
fn ac41_wide_permissions_refused() {
    for mode in [0o640, 0o644, 0o604, 0o660, 0o606] {
        let env = fresh();
        good_pair(&env);
        let p = env.dir.join(KEY_FILE);
        chmod(&p, mode);
        refused(&env, K::FileMode, KEY_FILE);
        assert_eq!(mode_of(&p), mode, "refusal must not chmod the file");
    }
    for mode in [0o750, 0o755, 0o701, 0o770] {
        let env = fresh();
        good_pair(&env);
        chmod(&env.dir, mode);
        let err = read_credentials(&env.dir).expect_err("wide dir must refuse");
        assert_eq!(err.kind(), K::DirMode, "{err}");
        assert_eq!(err.file(), KEY_FILE, "{err}");
        assert_eq!(
            mode_of(&env.dir),
            mode,
            "refusal must not chmod the directory"
        );
        let text = format!("{err} | {err:?}");
        assert!(!text.contains(KEY) && !text.contains(SECRET), "{text}");
        chmod(&env.dir, 0o700); // so the temp dir can be removed
    }
}

#[test]
fn ac41_symlink_credential_refused() {
    // good symlink to a valid 0600 file elsewhere
    let env = fresh();
    good_pair(&env);
    let outside = put(env.tmp.path(), "elsewhere", b"OUTSIDE\n", 0o600);
    fs::remove_file(env.dir.join(KEY_FILE)).unwrap();
    symlink(&outside, env.dir.join(KEY_FILE)).unwrap();
    refused(&env, K::Symlink, KEY_FILE);
    assert_eq!(
        fs::read(&outside).unwrap(),
        b"OUTSIDE\n",
        "target untouched"
    );
    assert_eq!(mode_of(&outside), 0o600);

    // dangling symlink: reported as a symlink, not as "missing"
    let env = fresh();
    good_pair(&env);
    fs::remove_file(env.dir.join(SECRET_FILE)).unwrap();
    symlink(env.tmp.path().join("nowhere"), env.dir.join(SECRET_FILE)).unwrap();
    refused(&env, K::Symlink, SECRET_FILE);

    // the secrets directory itself is a symlink to a good 0700 directory
    let env = fresh();
    good_pair(&env);
    let link = env.tmp.path().join("secrets_link");
    symlink(&env.dir, &link).unwrap();
    let err = read_credentials(&link).expect_err("symlinked dir must refuse");
    assert_eq!(err.kind(), K::Symlink, "{err}");
    assert_eq!(err.file(), KEY_FILE, "{err}");
    assert_eq!(snapshot(&env.dir).len(), 2, "target dir untouched");
}

/// Ruling 8: a root runner silently skips every mode test; in CI that must fail instead.
#[test]
fn ci_modes_enforced() {
    if std::env::var_os("CI").is_some() {
        assert!(
            modes_enforced(),
            "CI runs as root or on a filesystem that ignores modes: mode tests would be skipped"
        );
    }
}

/// T1-T4 additions: creds dir missing, key file 0000 (unreadable), 0700 (owner-exec) refused,
/// 0400 accepted, dir 0500 accepted.
#[test]
fn ac41_missing_dir_unreadable_exec_and_narrow_modes() {
    let env = fresh();
    let ghost = env.tmp.path().join("ghost");
    let err = read_credentials(&ghost).expect_err("missing dir must refuse");
    assert_eq!(err.kind(), K::Missing, "{err}");
    assert_eq!(err.file(), KEY_FILE, "{err}");
    assert!(!ghost.exists(), "must not create the directory");

    // A5: a regular file where the directory should be: refused, naming a credential file
    let plain = put(env.tmp.path(), "plain_file", b"x\n", 0o600);
    let err = read_credentials(&plain).expect_err("a file where the dir should be must refuse");
    assert_eq!(err.kind(), K::NotRegular, "{err}");
    assert_eq!(err.file(), KEY_FILE, "{err}");

    // owner-exec on a credential file is refused (ruling 5c)
    let env = fresh();
    good_pair(&env);
    chmod(&env.dir.join(KEY_FILE), 0o700);
    refused(&env, K::FileMode, KEY_FILE);

    // 0400 file and 0500 dir are accepted
    let env = fresh();
    good_pair(&env);
    chmod(&env.dir.join(KEY_FILE), 0o400);
    chmod(&env.dir.join(SECRET_FILE), 0o400);
    chmod(&env.dir, 0o500);
    let r = read_credentials(&env.dir);
    chmod(&env.dir, 0o700);
    let c = r.expect("0400 files in a 0500 dir must load");
    assert_eq!(c.api_key().expose(), KEY);

    // unreadable 0000 file: refused (not a mode refusal; the read itself fails), no secret shown
    if modes_enforced() {
        let env = fresh();
        good_pair(&env);
        chmod(&env.dir.join(KEY_FILE), 0o000);
        let err = read_credentials(&env.dir).expect_err("0000 file must refuse");
        assert_eq!(err.kind(), K::Unreadable, "{err}");
        assert_eq!(err.file(), KEY_FILE, "{err}");
        assert!(!format!("{err} | {err:?}").contains(KEY));
        chmod(&env.dir.join(KEY_FILE), 0o600);
    }
}

/// A credential that is not text, or not a regular file, is refused with its own rule and the
/// bytes never appear in the error.
#[test]
fn ac41_non_utf8_credential_refused() {
    for (file, value) in [(KEY_FILE, KEY), (SECRET_FILE, SECRET)] {
        let env = fresh();
        good_pair(&env);
        let mut body = value.as_bytes().to_vec();
        body.extend_from_slice(b"\xff\xfe");
        put(&env.dir, file, &body, 0o600);
        refused(&env, K::NotUtf8, file); // no lossy decode, no echo
    }
}

#[test]
fn ac41_directory_credential_refused() {
    let env = fresh();
    good_pair(&env);
    fs::remove_file(env.dir.join(KEY_FILE)).unwrap();
    fs::create_dir(env.dir.join(KEY_FILE)).unwrap();
    chmod(&env.dir.join(KEY_FILE), 0o600); // not wider than 0600: only the file type is wrong
    let r = read_credentials(&env.dir);
    chmod(&env.dir.join(KEY_FILE), 0o700);
    let err = r.expect_err("a directory at the credential name must refuse");
    assert_eq!(err.kind(), K::NotRegular, "{err}");
    assert_eq!(err.file(), KEY_FILE, "{err}");
}
