//! The credential writer's disk steps, with forced file system failures. Temp dirs only.

use std::fs;
use std::path::Path;

use bazaar_core::secret::Secret;

use super::disk::{Ops, RealOps};
use super::disk_tests::{Failing, Step};
use crate::secrets::write::write_value;
use crate::secrets::{CredentialErrorKind, SecretName, SetSecretError};

const FILE: &str = "kite_api_secret";
const TEMP: &str = "kite_api_secret.tmp";
const NOT_SAVED: SetSecretError = SetSecretError::File(CredentialErrorKind::Unreadable);

fn write(dir: &Path, value: &str, ops: &dyn Ops) -> Result<(), SetSecretError> {
    write_value(dir, SecretName::ApiSecret, &Secret::new(value.into()), ops)
}

/// A failed directory sync comes after the rename: the new value is in place, and it is still
/// reported as not saved. Every earlier failure keeps the old one.
#[test]
fn set_secret_failed_write_keeps_old_value() {
    for (step, left) in [
        (Step::Create, "old"),
        (Step::Write, "old"),
        (Step::Sync, "old"),
        (Step::Rename, "old"),
        (Step::SyncDir, "new"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("secrets");
        write(&dir, "old", &RealOps).unwrap();
        let got = write(&dir, "new", &Failing::at(step, false));
        assert_eq!(got, Err(NOT_SAVED));
        assert_eq!(fs::read_to_string(dir.join(FILE)).unwrap(), left);
        assert!(!dir.join(TEMP).exists(), "temp left behind");
    }
}

#[test]
fn set_secret_failed_temp_removal_is_reported() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("secrets");
    write(&dir, "old", &RealOps).unwrap();
    let error = write(&dir, "new", &Failing::at(Step::Write, true)).unwrap_err();
    assert_eq!(error, SetSecretError::TempLeft(FILE));
    assert_eq!(fs::read_to_string(dir.join(FILE)).unwrap(), "old");
    assert!(dir.join(TEMP).exists(), "the removal did not fail");
    assert!(error.to_string().contains(TEMP), "{error}");
}
