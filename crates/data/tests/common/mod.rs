//! Shared helpers for the slice-4 secret-file tests (BZ-406a1). Unix only; temp dirs only.
//! Not a test file itself: each `secrets_*.rs` test crate pulls it in with `mod common;`.

#![allow(dead_code, unreachable_pub, clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use bazaar_core::clock::Clock;
use chrono::{DateTime, TimeZone};
use chrono_tz::Asia::Kolkata;
use chrono_tz::Tz;

pub const TOKEN_FILE: &str = "kite_token";
pub const KEY_FILE: &str = "kite_api_key";
pub const SECRET_FILE: &str = "kite_api_secret";

/// A fresh temp tree with an explicit-chmod 0700 `secrets` dir. Dropping removes everything.
pub struct Env {
    pub tmp: tempfile::TempDir,
    pub dir: PathBuf,
}

pub fn fresh() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("secrets");
    fs::create_dir(&dir).unwrap();
    chmod(&dir, 0o700);
    Env { tmp, dir }
}

pub fn chmod(p: &Path, mode: u32) {
    fs::set_permissions(p, fs::Permissions::from_mode(mode)).unwrap();
}

/// Mode bits of the entry itself (a symlink is not followed).
pub fn mode_of(p: &Path) -> u32 {
    fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777
}

/// Write `bytes` to `dir/name` and set exactly `mode` (explicit chmod, umask-independent).
pub fn put(dir: &Path, name: &str, bytes: &[u8], mode: u32) -> PathBuf {
    let p = dir.join(name);
    fs::write(&p, bytes).unwrap();
    chmod(&p, mode);
    p
}

#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub is_symlink: bool,
    pub bytes: Vec<u8>,
    pub mode: u32,
    pub mtime: SystemTime,
}

/// Name -> (kind, bytes, mode, mtime) for every entry of `dir`, symlinks not followed.
pub fn snapshot(dir: &Path) -> BTreeMap<String, Entry> {
    let mut out = BTreeMap::new();
    for e in fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        let m = fs::symlink_metadata(e.path()).unwrap();
        let is_symlink = m.file_type().is_symlink();
        let bytes = if m.is_file() {
            fs::read(e.path()).unwrap()
        } else {
            Vec::new()
        };
        out.insert(
            e.file_name().to_string_lossy().into_owned(),
            Entry {
                is_symlink,
                bytes,
                mode: m.permissions().mode() & 0o777,
                mtime: m.modified().unwrap(),
            },
        );
    }
    out
}

pub fn names(dir: &Path) -> Vec<String> {
    snapshot(dir).into_keys().collect()
}

pub fn ist(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(y, mo, d, h, mi, s).unwrap()
}

/// The fixed expiry used by the load tests: 2026-12-07 06:00:00 IST.
pub fn expiry() -> DateTime<Tz> {
    ist(2026, 12, 7, 6, 0, 0)
}

pub const EXPIRY_TEXT: &str = "2026-12-07T06:00:00+05:30";

/// Token file body as the store must write it (version 1).
pub fn token_json(token: &str, expires_at: &str) -> Vec<u8> {
    format!(r#"{{"version":1,"access_token":"{token}","expires_at":"{expires_at}"}}"#).into_bytes()
}

/// Fake clock that counts reads, so a test can prove the store asked it.
pub struct TestClock {
    now: Mutex<DateTime<Tz>>,
    calls: AtomicUsize,
}

impl TestClock {
    pub fn at(t: DateTime<Tz>) -> Self {
        Self {
            now: Mutex::new(t),
            calls: AtomicUsize::new(0),
        }
    }
    pub fn set(&self, t: DateTime<Tz>) {
        *self.now.lock().unwrap() = t;
    }
    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl Clock for TestClock {
    fn now_ist(&self) -> DateTime<Tz> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self.now.lock().unwrap()
    }
}

/// True when the OS really enforces file modes for this process (false when running as root).
pub fn modes_enforced() -> bool {
    let t = tempfile::tempdir().unwrap();
    let d = t.path().join("locked");
    fs::create_dir(&d).unwrap();
    chmod(&d, 0o000);
    let enforced = fs::read_dir(&d).is_err();
    chmod(&d, 0o700);
    enforced
}

/// Run `body` in a child process whose umask is `mask` (octal text, e.g. "000"), by re-running
/// this very test binary through `sh -c 'umask ..; exec ..'`. The umask is process-wide, so it
/// cannot be changed inside a multi-test binary. `test_name` is this test's own function name.
pub fn under_umask(mask: &str, test_name: &str, body: impl FnOnce()) {
    match std::env::var("BZ_TEST_UMASK_CHILD") {
        Ok(m) if m == mask => return body(),
        Ok(_) => return, // a child for another mask: this call is not ours
        Err(_) => {}
    }
    let exe = std::env::current_exe().unwrap();
    let out = std::process::Command::new("sh")
        .args([
            "-c",
            r#"umask "$1"; exec "$2" --exact "$3" --nocapture --test-threads=1"#,
            "sh",
            mask,
        ])
        .arg(&exe)
        .arg(test_name)
        .env("BZ_TEST_UMASK_CHILD", mask)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "child under umask {mask} failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("1 passed"),
        "child under umask {mask} ran no test (name wrong?)"
    );
}

/// In-memory log sink for `tracing_subscriber::fmt` (the log-capture tests).
#[derive(Clone, Default)]
pub struct Sink(pub Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Sink {
    type Writer = Sink;
    fn make_writer(&'a self) -> Sink {
        self.clone()
    }
}

impl Sink {
    /// Captured log text with double quotes removed, so `rule="x"` and `rule=x` both read `rule=x`.
    pub fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone())
            .unwrap()
            .replace('"', "")
    }
    /// Lines that carry a `rule=` field (one per refusal).
    pub fn rule_lines(&self) -> Vec<String> {
        self.text()
            .lines()
            .filter(|l| l.contains("rule="))
            .map(str::to_owned)
            .collect()
    }
}

/// Capture every tracing event on this thread until the guard drops. Use with a current-thread
/// runtime (`#[tokio::test]` default) so awaited work logs on this thread.
pub fn capture_logs() -> (Sink, tracing::subscriber::DefaultGuard) {
    let sink = Sink::default();
    let sub = tracing_subscriber::fmt()
        .with_writer(sink.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    (sink.clone(), tracing::subscriber::set_default(sub))
}

/// Assert the log holds exactly one rule line, naming file `kite_token` and rule `rule`.
pub fn assert_one_rule(sink: &Sink, rule: &str, ctx: &str) {
    let lines = sink.rule_lines();
    assert_eq!(
        lines.len(),
        1,
        "{ctx}: want exactly one rule line, got {lines:?}"
    );
    assert!(
        lines[0].contains("file=kite_token"),
        "{ctx}: file not named: {}",
        lines[0]
    );
    let want = format!("rule={rule}");
    let rest = lines[0].split(&want).nth(1);
    let exact = rest.is_some_and(|r| !r.starts_with(|c: char| c.is_alphanumeric() || c == '_'));
    assert!(exact, "{ctx}: want {want}: {}", lines[0]);
}
