//! In-crate token store tests: forced file system failures through the store, the write lock, and
//! the checks that need a private entry point. Temp dirs only.

use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::Duration;

use chrono::TimeZone;

use super::disk::{Ops, RealOps};
use super::disk_tests::{Failing, Step};
use super::*;

struct At;
impl Clock for At {
    fn now_ist(&self) -> DateTime<chrono_tz::Tz> {
        Kolkata.with_ymd_and_hms(2026, 12, 6, 9, 0, 0).unwrap()
    }
}

fn token(value: &str) -> AccessToken {
    let expiry = Kolkata.with_ymd_and_hms(2026, 12, 7, 6, 0, 0).unwrap();
    AccessToken::new(Secret::new(value.to_owned()), expiry)
}

fn secrets_dir() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("secrets");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    (tmp, dir)
}

fn store(dir: &Path, ops: Arc<dyn Ops>) -> FileTokenStore {
    FileTokenStore {
        dir: dir.to_path_buf(),
        clock: Arc::new(At),
        ops,
    }
}

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);
impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Sink {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone())
            .unwrap()
            .replace('"', "")
    }

    /// The `rule=` value of every refusal line for the token file.
    fn rules(&self) -> Vec<String> {
        let text = self.text();
        let lines = text.lines();
        lines
            .filter_map(|l| l.split_once("file=kite_token rule="))
            .map(|(_, rule)| rule.trim().to_owned())
            .collect()
    }
}

fn capture() -> (Sink, tracing::subscriber::DefaultGuard) {
    let sink = Sink::default();
    let writer = sink.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .with_ansi(false)
        .finish();
    (sink, tracing::subscriber::set_default(subscriber))
}

/// Save "old-tok", then save "new-tok" with `ops`, which must be refused. Returns the old file
/// bytes and the logged rules.
async fn failed_save(dir: &Path, ops: Failing) -> (Vec<u8>, Vec<String>) {
    let good = store(dir, Arc::new(RealOps));
    good.save(&token("old-tok")).await.unwrap();
    let old = fs::read(dir.join(TOKEN_FILE)).unwrap();
    let (sink, _guard) = capture();
    let result = store(dir, Arc::new(ops)).save(&token("new-tok")).await;
    assert_eq!(result, Err(TokenError::Unavailable));
    assert!(!sink.text().contains("-tok"), "token logged");
    (old, sink.rules())
}

/// A failed directory sync comes after the rename, so only there is the new token in place.
#[tokio::test]
async fn ac42_failed_steps_are_unavailable_rule_io() {
    for (name, step, old_kept) in [
        ("create", Step::Create, true),
        ("write", Step::Write, true),
        ("fsync", Step::Sync, true),
        ("rename", Step::Rename, true),
        ("dir fsync", Step::SyncDir, false),
    ] {
        let (_tmp, dir) = secrets_dir();
        let (old, rules) = failed_save(&dir, Failing::at(step, false)).await;
        assert_eq!(rules, ["io"], "{name}");
        let kept = fs::read(dir.join(TOKEN_FILE)).unwrap() == old;
        assert_eq!(kept, old_kept, "{name}");
        assert!(!dir.join(TEMP_FILE).exists(), "{name}: temp left behind");
    }
}

#[tokio::test]
async fn ac42_failed_cleanup_logs_both_rules() {
    let (_tmp, dir) = secrets_dir();
    let (old, rules) = failed_save(&dir, Failing::at(Step::Write, true)).await;
    assert_eq!(rules, ["io", "io"]);
    assert_eq!(fs::read(dir.join(TOKEN_FILE)).unwrap(), old);
}

/// A file owned by someone else cannot be made without root, so the check is fed the ids.
#[test]
fn owner_mismatch_refused_rule_owner() {
    let rule = sys::check_perms(501, 502, 0o600, 0o7177, Rule::FileMode).unwrap_err();
    assert_eq!(rule, Rule::Owner);
    let (sink, _guard) = capture();
    assert_eq!(refuse(rule), TokenError::Unavailable);
    assert_eq!(sink.rules(), ["owner"]);
}

/// Run on a thread, so a blocking open fails the test instead of hanging it.
#[test]
fn fifo_token_does_not_hang_rule_not_regular() {
    let (_tmp, dir) = secrets_dir();
    let made = std::process::Command::new("mkfifo")
        .args(["-m", "600"])
        .arg(dir.join(TOKEN_FILE))
        .status()
        .unwrap();
    assert!(made.success());
    let (done, outcome) = mpsc::channel();
    std::thread::spawn(move || {
        let (sink, _guard) = capture();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let result = runtime.block_on(store(&dir, Arc::new(RealOps)).load());
        done.send((result.map(|t| t.is_some()), sink.rules()))
    });
    let (result, rules) = outcome
        .recv_timeout(Duration::from_secs(10))
        .expect("blocked on a pipe");
    assert_eq!(result, Err(TokenError::Unavailable));
    assert_eq!(rules, ["not_regular"]);
}

/// A 1 TiB sparse file: only a bounded read can answer `too_large`.
#[tokio::test]
async fn over_size_token_enforced_by_bounded_read() {
    let (_tmp, dir) = secrets_dir();
    let file = RealOps.create(&dir.join(TOKEN_FILE)).unwrap();
    file.set_len(1 << 40).unwrap();
    let (sink, _guard) = capture();
    let result = store(&dir, Arc::new(RealOps)).load().await;
    assert_eq!(result.map(|t| t.is_some()), Err(TokenError::Corrupt));
    assert_eq!(sink.rules(), ["too_large"]);
}

/// Real operations that stop inside `write` until released.
struct Paused {
    entered: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl Ops for Paused {
    fn write(&self, file: &mut File, body: &[u8]) -> io::Result<()> {
        self.entered.send(()).unwrap();
        let release = self.release.lock().unwrap();
        release.recv_timeout(Duration::from_secs(10)).unwrap();
        RealOps.write(file, body)
    }
}

/// Start a save that stops mid-write, maybe drop its future, then `clear`.
async fn clear_during_save(drop_save: bool) {
    let (_tmp, dir) = secrets_dir();
    let (entered, has_entered) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let paused = Arc::new(Paused {
        entered,
        release: Mutex::new(released),
    });
    let slow = store(&dir, paused);
    let mut save = tokio::spawn(async move { slow.save(&token("late-tok")).await });
    tokio::task::spawn_blocking(move || has_entered.recv_timeout(Duration::from_secs(10)))
        .await
        .unwrap()
        .unwrap();
    if drop_save {
        save.abort();
        assert!((&mut save).await.unwrap_err().is_cancelled());
    }
    let other = store(&dir, Arc::new(RealOps));
    let mut clear = tokio::spawn(async move { other.clear().await });
    let early = tokio::time::timeout(Duration::from_millis(200), &mut clear).await;
    assert!(early.is_err(), "clear overtook a running save");
    release.send(()).unwrap();
    clear.await.unwrap().unwrap();
    if !drop_save {
        save.await.unwrap().unwrap();
    }
    assert!(!dir.join(TOKEN_FILE).exists(), "a save landed after clear");
    assert!(!dir.join(TEMP_FILE).exists());
}

#[tokio::test]
async fn ac45_clear_waits_for_in_flight_save() {
    clear_during_save(false).await;
}

#[tokio::test]
async fn ac42_dropped_save_keeps_lock() {
    clear_during_save(true).await;
}
