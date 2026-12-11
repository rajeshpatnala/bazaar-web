//! Secret files (ADR 0002): the Kite API credentials and the file token store.
//!
//! The caller passes the secrets directory. Nothing here logs or returns file contents, and every
//! doubt is a refusal. Permission checks are Unix only; on other targets every call is refused.

use std::path::Path;

use bazaar_core::secret::Secret;
use thiserror::Error;

#[path = "token_store.rs"]
mod token;
pub use token::{FileTokenStore, TEMP_FILE};
#[path = "secret_write.rs"]
mod write;
pub use write::{HiddenInput, SecretName, SetSecretError, set_secret};

/// The secrets directory (ADR 0002), relative to the working directory. The server never takes
/// it from the environment or a flag.
pub const SECRETS_DIR: &str = "secrets";

const KEY_FILE: &str = "kite_api_key";
const SECRET_FILE: &str = "kite_api_secret";
const MAX_BYTES: u64 = 4096;

/// Which check refused a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    Missing,
    Symlink,
    NotRegular,
    Owner,
    FileMode,
    DirMode,
    Io,
    TooLarge,
    NotUtf8,
    Blank,
}

/// Why a credential file was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialErrorKind {
    Missing,
    Blank,
    TooLarge,
    Symlink,
    FileMode,
    DirMode,
    NotRegular,
    NotUtf8,
    Unreadable,
    Owner,
}

/// A refused credential read: the file name and the category, never contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("credential file {file} refused: {kind:?}")]
pub struct CredentialError {
    kind: CredentialErrorKind,
    file: &'static str,
}

impl CredentialError {
    fn new(rule: Rule, file: &'static str) -> Self {
        use CredentialErrorKind as K;
        let kind = match rule {
            Rule::Missing => K::Missing,
            Rule::Symlink => K::Symlink,
            Rule::NotRegular => K::NotRegular,
            Rule::Owner => K::Owner,
            Rule::FileMode => K::FileMode,
            Rule::DirMode => K::DirMode,
            Rule::Io => K::Unreadable,
            Rule::TooLarge => K::TooLarge,
            Rule::NotUtf8 => K::NotUtf8,
            Rule::Blank => K::Blank,
        };
        Self { kind, file }
    }

    pub fn kind(&self) -> CredentialErrorKind {
        self.kind
    }

    pub fn file(&self) -> &'static str {
        self.file
    }
}

/// The Kite API key and secret.
#[derive(Debug)]
pub struct Credentials {
    api_key: Secret,
    api_secret: Secret,
}

impl Credentials {
    pub fn api_key(&self) -> &Secret {
        &self.api_key
    }

    pub fn api_secret(&self) -> &Secret {
        &self.api_secret
    }
}

/// Reads `kite_api_key` and `kite_api_secret` from the caller's credential directory (ADR 0002: files, not the OS keychain). The owner writes them with the HUMAN-ONLY `just set-secret <name>` command ([`set_secret`]).
///
/// One trailing newline is trimmed from each value.
pub fn read_credentials(dir: &Path) -> Result<Credentials, CredentialError> {
    sys::check_dir(dir).map_err(|r| CredentialError::new(r, KEY_FILE))?;
    let read = |file| read_value(&dir.join(file)).map_err(|r| CredentialError::new(r, file));
    Ok(Credentials {
        api_key: read(KEY_FILE)?,
        api_secret: read(SECRET_FILE)?,
    })
}

fn read_value(path: &Path) -> Result<Secret, Rule> {
    let mut text = String::from_utf8(sys::read_file(path)?).map_err(|_| Rule::NotUtf8)?;
    if text.ends_with('\n') {
        text.pop();
    }
    let value = Secret::new(text);
    if value.is_blank() {
        return Err(Rule::Blank);
    }
    Ok(value)
}

#[cfg(unix)]
mod sys {
    use std::fs::{self, Metadata, OpenOptions};
    use std::io::{self, Read};
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::path::{Path, PathBuf};

    use rustix::fs::OFlags;

    use super::{MAX_BYTES, Rule};

    fn rule_of(e: &io::Error) -> Rule {
        if e.kind() == io::ErrorKind::NotFound {
            Rule::Missing
        } else if e.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error()) {
            Rule::Symlink
        } else {
            Rule::Io
        }
    }

    /// Owned by this user, and no permission bit in `forbidden`.
    pub(super) fn check_perms(
        owner: u32,
        euid: u32,
        mode: u32,
        forbidden: u32,
        too_wide: Rule,
    ) -> Result<(), Rule> {
        if owner != euid {
            return Err(Rule::Owner);
        }
        if mode & forbidden != 0 {
            return Err(too_wide);
        }
        Ok(())
    }

    fn euid() -> u32 {
        rustix::process::geteuid().as_raw()
    }

    /// A real directory, not a link to one. No owner or mode check.
    pub(super) fn real_dir(dir: &Path) -> Result<Metadata, Rule> {
        // A trailing `/` or `/.` would make lstat follow a link; `components` drops both.
        let dir: PathBuf = dir.components().collect();
        let meta = fs::symlink_metadata(dir).map_err(|e| rule_of(&e))?;
        if meta.file_type().is_symlink() {
            return Err(Rule::Symlink);
        }
        if !meta.is_dir() {
            return Err(Rule::NotRegular);
        }
        Ok(meta)
    }

    /// A real directory (not a link), ours, closed to group and others.
    pub(super) fn check_dir(dir: &Path) -> Result<(), Rule> {
        let meta = real_dir(dir)?;
        check_perms(meta.uid(), euid(), meta.mode(), 0o077, Rule::DirMode)
    }

    /// Read at most `MAX_BYTES`, whatever the file claims its size is.
    pub(super) fn read_bounded(reader: impl Read) -> Result<Vec<u8>, Rule> {
        let mut bytes = Vec::new();
        reader
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Rule::Io)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(Rule::TooLarge);
        }
        Ok(bytes)
    }

    /// Open without following a link or blocking on a pipe, then check the open file itself.
    pub(super) fn read_file(path: &Path) -> Result<Vec<u8>, Rule> {
        let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(flags.bits().cast_signed())
            .open(path)
            .map_err(|e| rule_of(&e))?;
        let meta = file.metadata().map_err(|_| Rule::Io)?;
        if !meta.is_file() {
            return Err(Rule::NotRegular);
        }
        // Nothing beyond owner read and write: no exec, setuid, setgid or sticky.
        check_perms(meta.uid(), euid(), meta.mode(), 0o7177, Rule::FileMode)?;
        read_bounded(file)
    }
}

/// No permission checks exist here, so every call is refused.
#[cfg(not(unix))]
mod sys {
    use std::path::Path;

    use super::Rule;

    pub(super) fn check_dir(_: &Path) -> Result<(), Rule> {
        Err(Rule::Io)
    }
    pub(super) fn read_file(_: &Path) -> Result<Vec<u8>, Rule> {
        Err(Rule::Io)
    }
}

#[cfg(unix)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[cfg(test)]
#[path = "tests/secret_files.rs"]
mod tests;
