//! The credential writer behind the HUMAN-ONLY `set-secret` command.
//!
//! A child module of `secrets`. It writes through the token store's disk steps, under the same
//! write lock. Nothing here logs, and no error carries what was typed.

use std::io;
use std::path::Path;
use std::time::Duration;

use bazaar_core::secret::Secret;
use thiserror::Error;

use super::token::{WRITE_LOCK, disk};
use super::{CredentialError, CredentialErrorKind, KEY_FILE, MAX_BYTES, Rule, SECRET_FILE};

/// The only files `set-secret` may write: the two `read_credentials` reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretName {
    ApiKey,
    ApiSecret,
}

impl SecretName {
    /// Exact match only.
    pub fn parse(name: &str) -> Result<Self, SetSecretError> {
        [Self::ApiKey, Self::ApiSecret]
            .into_iter()
            .find(|n| n.file() == name)
            .ok_or(SetSecretError::UnlistedName)
    }

    pub fn file(self) -> &'static str {
        match self {
            Self::ApiKey => KEY_FILE,
            Self::ApiSecret => SECRET_FILE,
        }
    }
}

/// Where the value is typed.
pub trait HiddenInput {
    fn is_terminal(&self) -> bool;
    /// One line, read without echo.
    fn read_hidden(&mut self) -> io::Result<String>;
}

/// Why the value was not saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SetSecretError {
    #[error("not saved: not an allowed name; use kite_api_key or kite_api_secret")]
    UnlistedName,
    #[error("not saved: no terminal; run this yourself in a terminal and type the value there")]
    NoTerminal,
    #[error("not saved: the value is blank")]
    Blank,
    #[error("not saved: the value holds a line break or another control character")]
    ControlCharacter,
    #[error("not saved: the value is over {MAX_BYTES} bytes")]
    TooLarge,
    #[error("not saved: the secrets directory or file failed a check ({0:?})")]
    File(CredentialErrorKind),
    #[error(
        "not saved, and the temporary file {0}.tmp in the secrets directory could not be removed: \
         delete it, it may hold the value"
    )]
    TempLeft(&'static str),
}

/// Asks for the value of `name` on a terminal and stores it in `<dir>/<name>`: 0600 in a 0700
/// directory, replaced atomically. Every refusal keeps the old value, except a failed directory
/// sync, where the new value may be in place but is reported as not saved.
pub fn set_secret(
    dir: &Path,
    name: SecretName,
    input: &mut impl HiddenInput,
) -> Result<(), SetSecretError> {
    if !input.is_terminal() {
        return Err(SetSecretError::NoTerminal);
    }
    // The reader's error is dropped on purpose: its text could quote what was typed.
    let value = input
        .read_hidden()
        .map(Secret::new)
        .map_err(|_| SetSecretError::NoTerminal)?;
    // What `read_credentials` would refuse or change is never written.
    if value.is_blank() {
        return Err(SetSecretError::Blank);
    }
    if value.expose().chars().any(char::is_control) {
        return Err(SetSecretError::ControlCharacter);
    }
    if value.expose().len() as u64 > MAX_BYTES {
        return Err(SetSecretError::TooLarge);
    }
    write_value(dir, name, &value, &disk::RealOps)
}

/// The disk part of [`set_secret`], with replaceable file system steps.
pub(super) fn write_value(
    dir: &Path,
    name: SecretName,
    value: &Secret,
    ops: &dyn disk::Ops,
) -> Result<(), SetSecretError> {
    let file = name.file();
    let refused = |rule| SetSecretError::File(CredentialError::new(rule, file).kind());
    // The token store's lock, polled for at most 5 s: `blocking_lock` panics inside a runtime.
    let _guard = (0..500)
        .find_map(|_| {
            let guard = WRITE_LOCK.try_lock().ok();
            if guard.is_none() {
                std::thread::sleep(Duration::from_millis(10));
            }
            guard
        })
        .ok_or_else(|| refused(Rule::Io))?;
    // The rename would silently replace a link, so the target is checked first.
    disk::check_target(&dir.join(file)).map_err(refused)?;
    let temp = format!("{file}.tmp");
    disk::save_as(dir, file, &temp, value.expose().as_bytes(), ops).map_err(|failure| match failure
        .cleanup
    {
        Some(_) => SetSecretError::TempLeft(file),
        None => refused(failure.rule),
    })
}
