//! LIVE slice 9, AC-93 (and the store side of AC-91, AC-92): the HUMAN-ONLY refresh command.
//! Fixtures, a fake source and temp dirs only: nothing here can reach Kite or `data/`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;

use bazaar_cli::commands::{DB_FILE, RefreshFailure, kite_instrument_source, refresh_instruments};
use bazaar_core::config::{DataConfig, KiteSection, parse_str};
use bazaar_core::ports::TokenStore;
use bazaar_core::secret::{AccessToken, Secret};
use bazaar_core::testutil::{FakeClock, fixture_path};
use bazaar_data::instruments::{InstrumentSource, ParseLimits, RefreshSummary};
use bazaar_data::kite::KiteError;
use bazaar_data::secrets::FileTokenStore;
use chrono::TimeZone;
use chrono_tz::Asia::Kolkata;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};

const KEY: &str = "KEY-canary-111";
const API_SECRET: &str = "SECRET-canary-333";
const TOKEN: &str = "TOKEN-canary-222";

/// A source that answers with fixed bytes or a fixed error.
struct Fixed(Result<Vec<u8>, KiteError>);

impl InstrumentSource for Fixed {
    async fn download(&self) -> Result<Vec<u8>, KiteError> {
        self.0.clone()
    }
}

fn clock(day: u32, hour: u32) -> FakeClock {
    FakeClock::at(Kolkata.with_ymd_and_hms(2031, 1, day, hour, 0, 0).unwrap())
}

fn good() -> Vec<u8> {
    std::fs::read(fixture_path("data/instruments_good.csv")).unwrap()
}

async fn run_refresh(
    data: &Path,
    source: &Fixed,
    day: u32,
) -> Result<RefreshSummary, RefreshFailure> {
    refresh_instruments(data, source, &clock(day, 10), &ParseLimits::default()).await
}

/// Every row of the three instrument tables, as text.
async fn tables(data: &Path) -> Vec<String> {
    let options = SqliteConnectOptions::new().filename(data.join(DB_FILE));
    let pool = SqlitePool::connect_with(options).await.unwrap();
    let mut out = Vec::new();
    for sql in [
        "SELECT 'master|'||exchange||'|'||tradingsymbol||'|'||instrument_token||'|'||name||'|'\
         ||tick_size||'|'||lot_size||'|'||fetched_on FROM instruments ORDER BY 1",
        "SELECT 'snapshot|'||fetched_on||'|'||exchange||'|'||tradingsymbol||'|'||tick_size||'|'\
         ||lot_size FROM instrument_snapshots ORDER BY 1",
        "SELECT 'import|'||fetched_on||'|'||row_count FROM instrument_imports ORDER BY 1",
    ] {
        let rows: Vec<(String,)> = sqlx::query_as(sql).fetch_all(&pool).await.unwrap();
        out.extend(rows.into_iter().map(|r| r.0));
    }
    pool.close().await;
    out
}

/// Every file under `dir` except the database's own files.
fn other_files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries {
        let p = entry.unwrap().path();
        if p.is_dir() {
            out.extend(other_files(&p));
        } else if !p
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with(DB_FILE)
        {
            let bytes = std::fs::read(&p).unwrap();
            out.push((p, bytes));
        }
    }
    out.sort();
    out
}

/// Run a refresh that must fail at `step`, writing nothing.
async fn refused_at(data: &Path, source: Fixed, day: u32, step: &str) {
    let before = (tables(data).await, other_files(data));
    let failure = run_refresh(data, &source, day).await.unwrap_err();
    assert_eq!(failure.step(), step, "{failure}");
    let text = format!("{failure} {failure:?}");
    assert!(failure.to_string().contains(step), "{failure}");
    for canary in [KEY, API_SECRET, TOKEN] {
        assert!(!text.contains(canary));
    }
    assert_eq!((tables(data).await, other_files(data)), before, "at {step}");
}

#[tokio::test]
async fn instrument_cli_exit_codes() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");

    // Success: the function the binary turns into exit 0.
    let summary = run_refresh(&data, &Fixed(Ok(good())), 6).await.unwrap();
    assert_eq!(summary.written, 5);
    assert!(summary.snapshot.starts_with(&data));
    assert_eq!(std::fs::read(&summary.snapshot).unwrap(), good());
    let master = tables(&data).await;
    assert_eq!(
        master.iter().filter(|r| r.starts_with("master|")).count(),
        5
    );
    assert!(master.contains(&"import|2031-01-06|5".to_owned()));

    refused_at(&data, Fixed(Err(KiteError::LoginRequired)), 7, "login").await;
    refused_at(&data, Fixed(Err(KiteError::Timeout)), 7, "download").await;
    refused_at(
        &data,
        Fixed(Err(KiteError::TooLarge { limit: 10 })),
        7,
        "download",
    )
    .await;
    refused_at(&data, Fixed(Ok(b"a,b\n1,2\n".to_vec())), 7, "parse").await;
    let mut bad = good();
    bad.extend_from_slice(b"9,9,A,A,0,,0,0.05,0,EQ,NSE,NSE\n");
    refused_at(&data, Fixed(Ok(bad)), 7, "validate").await;
    // The same IST day again, then a clock behind the latest import: each named.
    for (day, cause) in [(6, "already refreshed"), (5, "older")] {
        refused_at(&data, Fixed(Ok(good())), day, "store").await;
        let failure = run_refresh(&data, &Fixed(Ok(good())), day)
            .await
            .unwrap_err();
        assert!(failure.to_string().contains(cause), "{failure}");
    }

    // The binary exits 1 and names the step. An empty config dir means it can reach nothing.
    let empty_config = tmp.path().join("config");
    std::fs::create_dir(&empty_config).unwrap();
    let fresh = tmp.path().join("fresh-data");
    let o = binary(tmp.path(), &empty_config, &fresh, &["refresh-instruments"]);
    assert_eq!(o.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(stderr.contains("config"), "{stderr}");
    assert!(!fresh.join(DB_FILE).exists());
}

fn binary(cwd: &Path, config: &Path, data: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bazaar-cli"))
        .current_dir(cwd)
        .env_clear()
        .env("HOME", cwd)
        .arg("--config-dir")
        .arg(config)
        .arg("--data-dir")
        .arg(data)
        .args(args)
        .output()
        .unwrap()
}

/// `--help` is always added, so the command never runs even if a flag were accepted.
#[test]
fn ac93_command_takes_no_url_host_key_or_token_argument() {
    let tmp = tempfile::tempdir().unwrap();
    let config = fixture_path("config");
    let help = binary(
        tmp.path(),
        &config,
        tmp.path(),
        &["refresh-instruments", "--help"],
    );
    assert_eq!(help.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&help.stdout).contains("HUMAN-ONLY"));
    for flag in [
        "--api-base",
        "--url",
        "--host",
        "--api-key",
        "--access-token",
    ] {
        let o = binary(
            tmp.path(),
            &config,
            tmp.path(),
            &["refresh-instruments", flag, "x", "--help"],
        );
        assert_eq!(o.status.code(), Some(2), "{flag}");
        assert!(String::from_utf8_lossy(&o.stderr).contains(flag), "{flag}");
    }
}

/// The write fails on the last row, after four rows went into the transaction.
#[tokio::test]
async fn ac91_store_failure_on_a_late_row_changes_no_table_and_no_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    run_refresh(data, &Fixed(Ok(good())), 6).await.unwrap();
    let options = SqliteConnectOptions::new().filename(data.join(DB_FILE));
    let pool = SqlitePool::connect_with(options).await.unwrap();
    sqlx::query(
        "CREATE TRIGGER fail_late BEFORE INSERT ON instruments \
         WHEN NEW.tradingsymbol = 'TESTGB' BEGIN SELECT RAISE(ABORT, 'late'); END",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    refused_at(data, Fixed(Ok(good())), 7, "store").await;
}

/// The real store: the master is replaced, and earlier snapshots keep what left it.
#[tokio::test]
async fn ac92_delisted_symbol_leaves_the_master_and_stays_in_earlier_snapshots() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    let first = run_refresh(data, &Fixed(Ok(good())), 6).await.unwrap();
    let second = run_refresh(data, &Fixed(Ok(good())), 7).await.unwrap();
    let earlier: Vec<String> = tables(data)
        .await
        .into_iter()
        .filter(|r| r.starts_with("snapshot|"))
        .collect();
    assert_eq!(earlier.len(), 10);

    // The future's lot changes and TESTGB is gone.
    let changed: String = String::from_utf8(good())
        .unwrap()
        .lines()
        .filter(|l| !l.contains("TESTGB"))
        .map(|l| l.replace(",50,FUT,", ",75,FUT,") + "\n")
        .collect();
    let changed = changed.into_bytes();
    refused_at(data, Fixed(Ok(changed.clone())), 7, "store").await;
    let third = run_refresh(data, &Fixed(Ok(changed.clone())), 8)
        .await
        .unwrap();

    let now = tables(data).await;
    let master: Vec<&String> = now.iter().filter(|r| r.starts_with("master|")).collect();
    assert_eq!(master.len(), 4, "{master:?}");
    assert!(!master.iter().any(|r| r.contains("|TESTGB|")), "{master:?}");
    assert!(
        master
            .iter()
            .any(|r| r.contains("|TESTU25JANFUT|") && r.ends_with("|75|2031-01-08")),
        "{master:?}"
    );
    // Both earlier days read back row for row, TESTGB and the old lot included.
    for row in &earlier {
        assert!(now.contains(row), "lost {row}");
    }
    assert!(
        earlier
            .iter()
            .any(|r| r.starts_with("snapshot|2031-01-06|NSE|TESTGB|"))
    );
    assert_eq!(std::fs::read(first.snapshot).unwrap(), good());
    assert_eq!(std::fs::read(second.snapshot).unwrap(), good());
    assert_eq!(std::fs::read(third.snapshot).unwrap(), changed);
}

fn shipped_kite() -> KiteSection {
    let text = include_str!("../../../config/data.toml");
    parse_str::<DataConfig>(text).unwrap().kite.unwrap()
}

/// A 0700 secrets dir with both credential files at 0600.
fn secrets(root: &Path) -> PathBuf {
    let dir = root.join("secrets");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    for (name, value) in [("kite_api_key", KEY), ("kite_api_secret", API_SECRET)] {
        let file = dir.join(name);
        std::fs::write(&file, value).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    dir
}

async fn save_token(dir: &Path) {
    // Saved on the 6th at 10:00 IST, valid until 06:00 IST on the 7th.
    let expiry = Kolkata.with_ymd_and_hms(2031, 1, 7, 6, 0, 0).unwrap();
    let token = AccessToken::new(Secret::new(TOKEN.to_owned()), expiry);
    FileTokenStore::new(dir.to_path_buf(), Arc::new(clock(6, 10)))
        .save(&token)
        .await
        .unwrap();
}

/// Building the source reads files only; it sends nothing.
async fn source_step(config: &KiteSection, dir: &Path, now: FakeClock) -> Option<&'static str> {
    match kite_instrument_source(config, dir, Arc::new(now)).await {
        Ok(_) => None,
        Err(failure) => {
            let text = format!("{failure} {failure:?}");
            for canary in [KEY, API_SECRET, TOKEN] {
                assert!(!text.contains(canary), "leaked in {text}");
            }
            Some(failure.step())
        }
    }
}

#[tokio::test]
async fn ac93_missing_or_wide_credential_files_stop_at_the_credentials_step() {
    let tmp = tempfile::tempdir().unwrap();
    let config = shipped_kite();
    let missing = tmp.path().join("none");
    assert_eq!(
        source_step(&config, &missing, clock(6, 10)).await,
        Some("credentials")
    );
    let dir = secrets(tmp.path());
    save_token(&dir).await;
    std::fs::set_permissions(
        dir.join("kite_api_key"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert_eq!(
        source_step(&config, &dir, clock(6, 10)).await,
        Some("credentials")
    );
}

#[tokio::test]
async fn ac93_no_token_or_expired_token_stops_at_the_login_step() {
    let tmp = tempfile::tempdir().unwrap();
    let config = shipped_kite();
    let dir = secrets(tmp.path());
    assert_eq!(
        source_step(&config, &dir, clock(6, 10)).await,
        Some("login")
    );
    save_token(&dir).await;
    assert_eq!(source_step(&config, &dir, clock(6, 11)).await, None);
    assert_eq!(source_step(&config, &dir, clock(7, 6)).await, Some("login"));
}

#[tokio::test]
async fn ac93_api_base_off_the_allowlist_stops_at_the_config_step() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = secrets(tmp.path());
    save_token(&dir).await;
    for base in ["http://api.kite.trade", "https://evil.example"] {
        let mut config = shipped_kite();
        config.api_base = base.to_owned();
        assert_eq!(
            source_step(&config, &dir, clock(6, 11)).await,
            Some("config"),
            "{base}"
        );
    }
}

fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let p = entry.unwrap().path();
        if p.is_dir() {
            rust_sources(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

/// Only the CLI (and `bazaar-data`, which defines it) may reach the refresh.
#[test]
fn ac93_no_server_or_other_crate_calls_the_instrument_refresh() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut scanned = 0;
    for entry in std::fs::read_dir(crates).unwrap() {
        let krate = entry.unwrap().path();
        let name = krate.file_name().unwrap().to_str().unwrap().to_owned();
        if name == "cli" || name == "data" || !krate.join("src").is_dir() {
            continue;
        }
        let mut files = Vec::new();
        rust_sources(&krate.join("src"), &mut files);
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            for word in ["refresh_instruments", "KiteInstrumentSource"] {
                assert!(!text.contains(word), "{} uses {word}", file.display());
            }
            scanned += 1;
        }
    }
    assert!(scanned > 20, "the scan saw only {scanned} files");
}
