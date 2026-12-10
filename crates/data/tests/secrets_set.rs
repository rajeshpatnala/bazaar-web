//! LIVE slice 5, AC-51..AC-54: the credential writer behind the HUMAN-ONLY command, driven with
//! an injected reader. Temp dirs only; every value is a made-up sentinel.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use bazaar_data::secrets::{
    CredentialErrorKind, HiddenInput, SecretName, SetSecretError, read_credentials, set_secret,
};

const KEY: &str = "kite_api_key";
const SECRET: &str = "kite_api_secret";
const SENTINEL: &str = "SENTINEL-8f3a1c-never-print";
const OLD: &str = "old-value-kept";
/// The reader's cap (AC-41: "a file over 4 KiB" is refused).
const CAP: usize = 4096;

fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777
}

/// A 0700 secrets directory holding both credentials and a token file, all 0600.
fn seeded() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("secrets");
    fs::create_dir(&dir).unwrap();
    chmod(&dir, 0o700);
    for name in [KEY, SECRET, "kite_token"] {
        let file = dir.join(name);
        fs::write(&file, format!("{OLD}-{name}")).unwrap();
        chmod(&file, 0o600);
    }
    (tmp, dir)
}

/// Every entry of the directory and its bytes: equal before and after means nothing was written
/// and no temp file was left.
fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            let name = e.file_name().into_string().unwrap();
            (name, fs::read(e.path()).unwrap_or_default())
        })
        .collect()
}

/// A fake terminal: whether it is one, what typing returns, and how often it was read.
struct Input {
    terminal: bool,
    typed: Option<io::Result<String>>,
    reads: Cell<usize>,
}

impl Input {
    fn new(typed: io::Result<String>) -> Self {
        Self {
            terminal: true,
            typed: Some(typed),
            reads: Cell::new(0),
        }
    }
}

impl HiddenInput for Input {
    fn is_terminal(&self) -> bool {
        self.terminal
    }

    fn read_hidden(&mut self) -> io::Result<String> {
        self.reads.set(self.reads.get() + 1);
        self.typed.take().expect("read twice")
    }
}

fn typed(value: &str) -> Input {
    Input::new(Ok(value.to_owned()))
}

/// What the command does: parse the name against the allow-list, only then ask for the value.
fn set(dir: &Path, name: &str, mut input: Input) -> Result<(), SetSecretError> {
    set_secret(dir, SecretName::parse(name)?, &mut input)
}

/// AC-51: only the two credential names parse; everything else is the exact refusal. The writer
/// takes the parsed type, so a refused name cannot reach the prompt or the disk.
#[test]
fn set_secret_refuses_unlisted_name_ac51() {
    for name in [
        "kite_token",
        "kite_token.tmp",
        "kite_api_key.tmp",
        "telegram_bot_token",
        "../kite_api_key",
        "/abs/path",
        "KITE_API_KEY",
        "kite_api_secret ",
        "kite_api_key\n",
        "",
    ] {
        assert_eq!(
            SecretName::parse(name).err(),
            Some(SetSecretError::UnlistedName),
            "{name:?}"
        );
    }
}

/// AC-51: the two names `read_credentials` reads are accepted, and the value is asked once.
#[test]
fn set_secret_accepts_exactly_the_two_credential_names_ac51() {
    let (_tmp, dir) = seeded();
    for name in [KEY, SECRET] {
        let mut input = typed(SENTINEL);
        let parsed = SecretName::parse(name).unwrap();
        assert_eq!(set_secret(&dir, parsed, &mut input), Ok(()), "{name}");
        assert_eq!(input.reads.get(), 1, "{name}");
        assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), SENTINEL);
    }
}

/// AC-52: without a terminal the value is never read, even if one is waiting.
#[test]
fn set_secret_refuses_no_terminal_before_reading_ac52() {
    let (_tmp, dir) = seeded();
    let before = snapshot(&dir);
    let mut input = typed(SENTINEL);
    input.terminal = false;
    let name = SecretName::parse(SECRET).unwrap();
    assert_eq!(
        set_secret(&dir, name, &mut input),
        Err(SetSecretError::NoTerminal)
    );
    assert_eq!(input.reads.get(), 0, "read without a terminal");
    assert_eq!(snapshot(&dir), before);
}

/// AC-52: each bad input gives its own refusal, keeps the old value and leaves no temp file.
#[test]
fn set_secret_refuses_empty_or_no_tty_ac52() {
    use SetSecretError::{Blank, ControlCharacter, NoTerminal, TooLarge};
    let (_tmp, dir) = seeded();
    let before = snapshot(&dir);
    for kind in [io::ErrorKind::NotFound, io::ErrorKind::UnexpectedEof] {
        let got = set(&dir, SECRET, Input::new(Err(io::Error::from(kind))));
        assert_eq!(got, Err(NoTerminal), "{kind:?}");
        assert_eq!(snapshot(&dir), before, "{kind:?}");
    }
    let too_large = "a".repeat(CAP + 1);
    for (value, want) in [
        ("", Blank),
        ("   ", Blank),
        ("\t", Blank),
        ("\n", Blank),
        ("abc\ndef", ControlCharacter),
        ("abc\rdef", ControlCharacter),
        ("abc\0def", ControlCharacter),
        (too_large.as_str(), TooLarge),
    ] {
        let got = set(&dir, SECRET, typed(value));
        assert_eq!(got, Err(want), "{} bytes", value.len());
        assert_eq!(snapshot(&dir), before, "{} bytes", value.len());
    }
}

/// AC-52: a refusal on first use writes no credential file.
#[test]
fn set_secret_refuses_without_creating_a_file_ac52() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("secrets");
    let got = set(&dir, KEY, typed(""));
    assert_eq!(got, Err(SetSecretError::Blank));
    assert!(!dir.join(KEY).exists());
}

/// AC-52, AC-53: exactly the cap is written and the reader takes it back.
#[test]
fn set_secret_accepts_a_value_at_the_readers_cap_ac52() {
    let (_tmp, dir) = seeded();
    let value = "a".repeat(CAP);
    assert_eq!(set(&dir, SECRET, typed(&value)), Ok(()));
    let read = read_credentials(&dir).unwrap();
    assert_eq!(read.api_secret().expose(), value);
}

/// AC-53: first use creates the directory 0700 and each file 0600, readable by the real reader.
#[test]
fn set_secret_writes_0600_atomically_ac53() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("secrets");
    let key = format!("{SENTINEL}-key");
    let secret = format!("{SENTINEL}-secret");
    assert_eq!(set(&dir, KEY, typed(&key)), Ok(()));
    assert_eq!(set(&dir, SECRET, typed(&secret)), Ok(()));
    assert_eq!(mode(&dir), 0o700);
    assert_eq!(mode(&dir.join(KEY)), 0o600);
    assert_eq!(mode(&dir.join(SECRET)), 0o600);
    let names: Vec<String> = snapshot(&dir).into_keys().collect();
    assert_eq!(names, [KEY, SECRET], "a temp file was left behind");
    let read = read_credentials(&dir).unwrap();
    assert_eq!(read.api_key().expose(), key);
    assert_eq!(read.api_secret().expose(), secret);
}

/// AC-53: a replacement is a new file renamed over the old one (the old inode, seen through a
/// hard link, is never rewritten), and nothing else in the directory moves.
#[test]
fn set_secret_replaces_by_rename_and_touches_one_file_ac53() {
    for name in [KEY, SECRET] {
        let (tmp, dir) = seeded();
        let old_inode = tmp.path().join("old-inode");
        fs::hard_link(dir.join(name), &old_inode).unwrap();
        let mut want = snapshot(&dir);
        want.insert(name.to_owned(), SENTINEL.as_bytes().to_vec());

        assert_eq!(set(&dir, name, typed(SENTINEL)), Ok(()));

        let got = snapshot(&dir);
        assert_eq!(
            got.keys().collect::<Vec<_>>(),
            want.keys().collect::<Vec<_>>()
        );
        for (file, bytes) in &got {
            if file != name {
                assert_eq!(bytes, &want[file], "{file} changed");
            }
        }
        let read = read_credentials(&dir).unwrap();
        let value = if name == KEY {
            read.api_key()
        } else {
            read.api_secret()
        };
        assert_eq!(value.expose(), SENTINEL);
        assert_eq!(mode(&dir.join(name)), 0o600);
        assert_eq!(
            fs::read_to_string(&old_inode).unwrap(),
            format!("{OLD}-{name}"),
            "the old file was rewritten in place"
        );
    }
}

const UMASK_CHILD: &str = "BAZAAR_TEST_UMASK_DIR";

/// AC-53: the modes do not depend on the umask. Re-runs this test binary under `umask 000`.
#[test]
fn set_secret_modes_hold_under_open_umask_ac53() {
    if let Some(dir) = std::env::var_os(UMASK_CHILD) {
        let dir = PathBuf::from(dir);
        assert_eq!(set(&dir, KEY, typed(SENTINEL)), Ok(()));
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("secrets");
    let status = Command::new("sh")
        .args(["-c", "umask 000 && exec \"$0\" \"$@\""])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "set_secret_modes_hold_under_open_umask_ac53"])
        .env(UMASK_CHILD, &dir)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(mode(&dir), 0o700);
    assert_eq!(mode(&dir.join(KEY)), 0o600);
}

/// AC-53: a linked or open directory, and a linked or non-regular target, are each refused by
/// name, and nothing changes on either side of a link.
#[test]
fn set_secret_refuses_unsafe_paths_ac53() {
    use CredentialErrorKind::{DirMode, NotRegular, Symlink};
    let refused = |dir: &Path, want| {
        let got = set(dir, SECRET, typed(SENTINEL));
        assert_eq!(got, Err(SetSecretError::File(want)), "{want:?}");
    };

    // The secrets directory is a link to a good directory.
    let (tmp, real) = seeded();
    let before = snapshot(&real);
    let link = tmp.path().join("linked");
    symlink(&real, &link).unwrap();
    refused(&link, Symlink);
    refused(&PathBuf::from(format!("{}/", link.display())), Symlink);
    assert_eq!(snapshot(&real), before);

    // The directory is open to group and others.
    let (_tmp, dir) = seeded();
    let before = snapshot(&dir);
    chmod(&dir, 0o755);
    refused(&dir, DirMode);
    assert_eq!(snapshot(&dir), before);
    assert_eq!(mode(&dir), 0o755, "the writer must not repair the mode");

    // The target is a link: a bare rename would silently replace it.
    let (tmp, dir) = seeded();
    let target = dir.join(SECRET);
    let outside = tmp.path().join("outside");
    fs::write(&outside, OLD).unwrap();
    chmod(&outside, 0o600);
    fs::remove_file(&target).unwrap();
    symlink(&outside, &target).unwrap();
    let before = snapshot(&dir);
    refused(&dir, Symlink);
    assert_eq!(fs::read_link(&target).unwrap(), outside);
    assert_eq!(fs::read_to_string(&outside).unwrap(), OLD);
    assert_eq!(snapshot(&dir), before);

    // A dangling link is a link too, and its destination is not created.
    fs::remove_file(&outside).unwrap();
    refused(&dir, Symlink);
    assert!(!outside.exists());
    assert_eq!(fs::read_link(&target).unwrap(), outside);

    // The target is a directory.
    let (_tmp, dir) = seeded();
    fs::remove_file(dir.join(SECRET)).unwrap();
    fs::create_dir(dir.join(SECRET)).unwrap();
    let before = snapshot(&dir);
    refused(&dir, NotRegular);
    assert!(dir.join(SECRET).is_dir());
    assert_eq!(snapshot(&dir), before);
}

/// AC-53, KP1: when the per-name temp file cannot be cleared, the save is reported as failed and
/// the old value stays.
#[test]
fn set_secret_failed_write_keeps_old_value_when_temp_is_blocked_ac53() {
    let (_tmp, dir) = seeded();
    fs::create_dir(dir.join(format!("{SECRET}.tmp"))).unwrap();
    let before = snapshot(&dir);
    let got = set(&dir, SECRET, typed(SENTINEL));
    assert_eq!(
        got,
        Err(SetSecretError::File(CredentialErrorKind::Unreadable))
    );
    assert_eq!(snapshot(&dir), before);
}

/// AC-53: a temp file left by a crashed run, even a link, is never written through.
#[test]
fn set_secret_never_writes_through_a_leftover_temp_ac53() {
    let (tmp, dir) = seeded();
    let outside = tmp.path().join("outside");
    fs::write(&outside, OLD).unwrap();
    symlink(&outside, dir.join(format!("{SECRET}.tmp"))).unwrap();
    assert_eq!(set(&dir, SECRET, typed(SENTINEL)), Ok(()));
    assert_eq!(fs::read_to_string(&outside).unwrap(), OLD);
    assert!(
        fs::symlink_metadata(dir.join(format!("{SECRET}.tmp"))).is_err(),
        "the temp name is still there"
    );
    assert_eq!(mode(&dir.join(SECRET)), 0o600);
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// AC-54: the value is in no error text and in no log line at TRACE, on success or failure.
#[test]
fn set_secret_never_echoes_value_ac54() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let errors = tracing::subscriber::with_default(subscriber, || {
        tracing::trace!("capture-is-on");
        let mut errors = Vec::new();
        let mut fail = |got: Result<(), SetSecretError>| errors.push(got.unwrap_err());

        let (_tmp, dir) = seeded();
        assert_eq!(set(&dir, SECRET, typed(SENTINEL)), Ok(()));
        // The value typed where the name belongs.
        fail(set(&dir, SENTINEL, typed(SENTINEL)));
        fail(set(
            &dir,
            SECRET,
            Input::new(Err(io::Error::other(SENTINEL))),
        ));
        fail(set(&dir, SECRET, typed(&SENTINEL.repeat(CAP))));
        fail(set(&dir, SECRET, typed(&format!("{SENTINEL}\n{SENTINEL}"))));
        // A failed write.
        fs::create_dir(dir.join(format!("{KEY}.tmp"))).unwrap();
        fail(set(&dir, KEY, typed(SENTINEL)));
        // A refused directory.
        chmod(&dir, 0o755);
        fail(set(&dir, SECRET, typed(SENTINEL)));
        errors
    });
    assert_eq!(errors.len(), 6);
    for e in errors {
        let text = format!("{e} | {e:?}");
        assert!(!text.contains("SENTINEL"), "{text}");
    }
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("capture-is-on"), "the log was not captured");
    assert!(!log.contains("SENTINEL"), "{log}");
}
