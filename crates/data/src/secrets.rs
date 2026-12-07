//! Secret files (ADR 0002): the Kite API credentials.
//!
//! The caller passes the secrets directory. Nothing here logs or returns file contents, and every
//! doubt is a refusal. Permission checks are Unix only; on other targets every call is refused.

use std::path::Path;

use bazaar_core::secret::Secret;
use thiserror::Error;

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

/// The API key and secret written by `just set-secret`.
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

/// Read `kite_api_key` and `kite_api_secret` from `dir`, trimming one trailing newline.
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
    use std::fs::{self, OpenOptions};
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

    /// A real directory (not a link), ours, closed to group and others.
    pub(super) fn check_dir(dir: &Path) -> Result<(), Rule> {
        // A trailing `/` or `/.` would make lstat follow a link; `components` drops both.
        let dir: PathBuf = dir.components().collect();
        let meta = fs::symlink_metadata(dir).map_err(|e| rule_of(&e))?;
        if meta.file_type().is_symlink() {
            return Err(Rule::Symlink);
        }
        if !meta.is_dir() {
            return Err(Rule::NotRegular);
        }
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
mod tests {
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
}
