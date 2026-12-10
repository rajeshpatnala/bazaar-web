//! The credential writer's disk steps, with forced file system failures. Temp dirs only.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use bazaar_core::secret::Secret;

use super::disk::{Ops, RealOps};
use super::disk_tests::{Failing, Step};
use crate::secrets::write::write_value;
use crate::secrets::{CredentialErrorKind, SecretName, SetSecretError};

const OLD: &str = "old-value";
const NEW: &str = "new-value";
const NOT_SAVED: SetSecretError = SetSecretError::File(CredentialErrorKind::Unreadable);

fn with_old_value() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("secrets");
    write(&dir, OLD, &RealOps).unwrap();
    (tmp, dir)
}

fn write(dir: &Path, value: &str, ops: &dyn Ops) -> Result<(), SetSecretError> {
    write_value(dir, SecretName::ApiSecret, &Secret::new(value.into()), ops)
}

fn stored(dir: &Path) -> String {
    fs::read_to_string(dir.join("kite_api_secret")).unwrap()
}

fn temp_present(dir: &Path) -> bool {
    fs::symlink_metadata(dir.join("kite_api_secret.tmp")).is_ok()
}

#[test]
fn set_secret_failed_write_keeps_old_value() {
    for (name, step) in [
        ("create", Step::Create),
        ("write", Step::Write),
        ("sync", Step::Sync),
        ("rename", Step::Rename),
    ] {
        let (_tmp, dir) = with_old_value();
        let got = write(&dir, NEW, &Failing::at(step, false));
        assert_eq!(got, Err(NOT_SAVED), "{name}");
        assert_eq!(stored(&dir), OLD, "{name}");
        assert!(!temp_present(&dir), "{name}: temp left behind");
    }
}

/// After the rename the new value is whole in place, and it is still reported as not saved.
#[test]
fn set_secret_failed_dir_sync_is_reported_as_not_saved() {
    let (_tmp, dir) = with_old_value();
    let got = write(&dir, NEW, &Failing::at(Step::SyncDir, false));
    assert_eq!(got, Err(NOT_SAVED));
    assert_eq!(stored(&dir), NEW);
    assert!(!temp_present(&dir));
}

#[test]
fn set_secret_failed_temp_removal_is_reported() {
    let (_tmp, dir) = with_old_value();
    let error = write(&dir, NEW, &Failing::at(Step::Write, true)).unwrap_err();
    assert_eq!(error, SetSecretError::TempLeft("kite_api_secret"));
    assert_eq!(stored(&dir), OLD);
    assert!(temp_present(&dir), "the removal did not fail");
    let text = error.to_string();
    assert!(text.contains("kite_api_secret.tmp"), "{text}");
    assert!(!text.contains(NEW), "{text}");
}

#[derive(Default)]
struct ModeAtRename(Mutex<Option<u32>>);

impl Ops for ModeAtRename {
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        *self.0.lock().unwrap() = Some(fs::symlink_metadata(from)?.permissions().mode() & 0o7777);
        RealOps.rename(from, to)
    }

    fn write(&self, file: &mut File, body: &[u8]) -> io::Result<()> {
        // Already closed to others before any byte of the value is in it.
        assert_eq!(file.metadata()?.permissions().mode() & 0o7777, 0o600);
        RealOps.write(file, body)
    }
}

#[test]
fn set_secret_temp_is_0600_before_rename() {
    let (_tmp, dir) = with_old_value();
    let seen = ModeAtRename::default();
    write(&dir, NEW, &seen).unwrap();
    assert_eq!(*seen.0.lock().unwrap(), Some(0o600));
}
