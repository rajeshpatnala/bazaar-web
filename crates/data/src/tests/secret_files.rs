use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use super::*;

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn secrets_dir() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("secrets");
    fs::create_dir(&dir).unwrap();
    chmod(&dir, 0o700);
    (tmp, dir)
}

#[test]
fn owner_mismatch_refused_rule_owner() {
    let rule = sys::check_perms(501, 502, 0o600, 0o7177, Rule::FileMode).unwrap_err();
    assert_eq!(rule, Rule::Owner);
    let error = CredentialError::new(rule, KEY_FILE);
    assert_eq!(error.kind(), CredentialErrorKind::Owner);
    assert_eq!(
        sys::check_perms(501, 501, 0o600, 0o7177, Rule::FileMode),
        Ok(())
    );
}

fn mkfifo(path: &Path) {
    let made = std::process::Command::new("mkfifo")
        .args(["-m", "600"])
        .arg(path)
        .status()
        .unwrap();
    assert!(made.success());
}

/// A blocking open must fail the test, not hang it.
#[test]
fn fifo_credential_does_not_hang() {
    for file in [KEY_FILE, SECRET_FILE] {
        let (_tmp, dir) = secrets_dir();
        for other in [KEY_FILE, SECRET_FILE] {
            if other == file {
                mkfifo(&dir.join(other));
            } else {
                fs::write(dir.join(other), "x").unwrap();
                chmod(&dir.join(other), 0o600);
            }
        }
        let (done, result) = mpsc::channel();
        std::thread::spawn(move || done.send(read_credentials(&dir).map(|_| ())));
        let error = result
            .recv_timeout(Duration::from_secs(10))
            .expect("blocked on a pipe")
            .unwrap_err();
        assert_eq!(error.kind(), CredentialErrorKind::NotRegular);
        assert_eq!(error.file(), file);
    }
}

#[test]
fn over_size_enforced_by_bounded_read() {
    let mut endless = io::repeat(b'a').take(1 << 20);
    assert_eq!(sys::read_bounded(&mut endless), Err(Rule::TooLarge));
    assert_eq!(endless.limit(), (1 << 20) - (MAX_BYTES + 1));
}

#[test]
fn credentials_debug_shows_no_values() {
    let (_tmp, dir) = secrets_dir();
    for (file, value) in [(KEY_FILE, "KEYSENTINEL"), (SECRET_FILE, "SECSENTINEL")] {
        fs::write(dir.join(file), value).unwrap();
        chmod(&dir.join(file), 0o600);
    }
    let text = format!("{:?}", read_credentials(&dir).unwrap());
    assert!(text.contains("api_key"), "{text}");
    assert!(!text.contains("SENTINEL"), "{text}");
}

/// `link/` and `link/.` would make lstat follow the link.
#[test]
fn symlinked_dir_with_trailing_slash_or_dot_refused() {
    let (tmp, dir) = secrets_dir();
    let link = tmp.path().join("link");
    symlink(&dir, &link).unwrap();
    for suffix in ["", "/", "/.", "/./"] {
        let path = PathBuf::from(format!("{}{suffix}", link.display()));
        assert_eq!(sys::check_dir(&path), Err(Rule::Symlink), "{suffix:?}");
    }
}
