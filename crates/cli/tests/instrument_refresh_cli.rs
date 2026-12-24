//! LIVE slice 9, AC-93: the HUMAN-ONLY `refresh-instruments` command over the merged refresh
//! (`bazaar_data::instruments::refresh_instruments`). Temp dirs, the shipped `data.toml` and fake
//! clocks only: nothing here sends a request, reaches Kite or touches `data/`. Every case stops
//! before the download (a refusal inside the command), which is the point: the command must stop
//! at the named step and write nothing.
//!
//! Names assumed (the developer meets them):
//! - `bazaar_cli::commands::refresh_instruments_cmd(config_dir, data_dir, secrets_dir, &dyn Clock)
//!   -> (u8, String)`: the exit code and the line to print (nothing printed inside), like
//!   `fetch_candles_cmd`.
//! - Exit codes: 1 = the refresh refused for any reason not listed (text names the refusal, e.g.
//!   `before_publish`, `stale_file`), 2 = config, 3 = credentials, 4 = login (no token or an
//!   expired one), 5 = `same_day` (a second run on one day). Text starts `refresh-instruments:`
//!   then the step word (`lock`, `config`, `credentials`, `login`, `store`, `refresh`).
//! - Binary subcommand `refresh-instruments` with no argument of its own; `--secrets-dir` is
//!   not taken either (the shared `SECRETS_DIR` constant is used).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;

use bazaar_cli::commands::{DB_FILE, refresh_instruments_cmd};
use bazaar_cli::data_lock::DataDirLock;
use bazaar_core::clock::Clock;
use bazaar_core::config::{DataConfig, parse_str};
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::{InstrumentRepo, TokenStore};
use bazaar_core::secret::{AccessToken, Secret};
use bazaar_core::testutil::FakeClock;
use bazaar_data::secrets::FileTokenStore;
use bazaar_store::SqliteStore;
use chrono::TimeZone;
use chrono_tz::Asia::Kolkata;

const KEY: &str = "KEY-canary-111";
const API_SECRET: &str = "SECRET-canary-333";
const TOKEN: &str = "TOKEN-canary-222";

fn clock(day: u32, hour: u32, min: u32) -> FakeClock {
    FakeClock::at(
        Kolkata
            .with_ymd_and_hms(2031, 1, day, hour, min, 0)
            .unwrap(),
    )
}

/// A config dir holding only the shipped `data.toml`, or nothing when `shipped` is false.
fn config_dir(root: &Path, shipped: bool) -> PathBuf {
    let dir = root.join("config");
    std::fs::create_dir(&dir).unwrap();
    if shipped {
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/data.toml"),
            dir.join("data.toml"),
        )
        .unwrap();
    }
    dir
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

/// A token saved on the 6th at 10:00 IST, valid until 06:00 IST on the 7th.
async fn save_token(dir: &Path) {
    let expiry = Kolkata.with_ymd_and_hms(2031, 1, 7, 6, 0, 0).unwrap();
    let token = AccessToken::new(Secret::new(TOKEN.to_owned()), expiry);
    FileTokenStore::new(dir.to_path_buf(), Arc::new(clock(6, 10, 0)))
        .save(&token)
        .await
        .unwrap();
}

fn infy() -> Instrument {
    Instrument {
        instrument_token: 408_065,
        exchange_token: 1594,
        tradingsymbol: "INFY".to_owned(),
        name: "INFOSYS".to_owned(),
        exchange: Exchange::Nse,
        instrument_type: InstrumentType::Equity,
        segment: "NSE".to_owned(),
        expiry: None,
        strike: None,
        tick_size: rust_decimal::Decimal::new(5, 2),
        lot_size: 1,
    }
}

/// An earlier refresh on the 6th: master of one row, one dated snapshot.
async fn seed_refresh_on_the_6th(data: &Path) {
    let store = SqliteStore::open(&data.join(DB_FILE)).await.unwrap();
    let day = chrono::NaiveDate::from_ymd_opt(2031, 1, 6).unwrap();
    store
        .upsert_instruments_new_day(&[infy()], day)
        .await
        .unwrap();
}

/// What the store holds, as text: `None` when there is no database file at all.
async fn master(data: &Path) -> Option<Vec<String>> {
    if !data.join(DB_FILE).exists() {
        return None;
    }
    let store = SqliteStore::open_read_only(&data.join(DB_FILE))
        .await
        .ok()?;
    let last = store.last_fetched_on().await.unwrap();
    let infy = store.get(&Exchange::Nse, "INFY").await.unwrap();
    Some(vec![format!("{last:?}"), format!("{infy:?}")])
}

fn assert_clean(text: &str) {
    for canary in [KEY, API_SECRET, TOKEN] {
        assert!(!text.contains(canary), "a secret value leaked in: {text}");
    }
}

/// One refusal: the exact code, the step word in the text, no secret value, and no write.
async fn refused(
    config: &Path,
    data: &Path,
    secrets: &Path,
    now: &FakeClock,
    (code, step): (u8, &str),
) {
    let before = master(data).await;
    let (got, text) = refresh_instruments_cmd(config, data, secrets, now as &dyn Clock).await;
    assert_eq!(got, code, "{text}");
    assert!(text.starts_with("refresh-instruments:"), "{text}");
    assert!(text.contains(step), "wanted `{step}` in: {text}");
    assert_clean(&text);
    assert_eq!(master(data).await, before, "the store changed: {text}");
}

#[tokio::test]
async fn instrument_cli_exit_codes_config_credentials_and_login_steps() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let now = clock(6, 10, 0);

    // config: no data.toml at all.
    let empty = config_dir(tmp.path(), false);
    let dir = secrets(tmp.path());
    save_token(&dir).await;
    refused(&empty, &data, &dir, &now, (2, "config")).await;
    assert_eq!(master(&data).await, None, "a config refusal opened a store");

    // credentials: missing folder, then a key file wider than 0600 (a missing key is one case,
    // a wide one is another: both stop here).
    let config = tmp.path().join("config");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/data.toml"),
        config.join("data.toml"),
    )
    .unwrap();
    refused(
        &config,
        &data,
        &tmp.path().join("none"),
        &now,
        (3, "credentials"),
    )
    .await;
    std::fs::set_permissions(
        dir.join("kite_api_key"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    refused(&config, &data, &dir, &now, (3, "credentials")).await;
    std::fs::set_permissions(
        dir.join("kite_api_key"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();

    // login: a valid token that is expired at the clock (the 7th, 06:00 IST) is refused too.
    refused(&config, &data, &dir, &clock(7, 6, 0), (4, "login")).await;
    std::fs::remove_file(dir.join("kite_access_token")).ok();
    let bare = tmp.path().join("bare");
    std::fs::create_dir(&bare).unwrap();
    let bare_dir = secrets(&bare);
    refused(&config, &data, &bare_dir, &now, (4, "login")).await;
    assert_eq!(master(&data).await, None, "a failed step created a store");
}

#[tokio::test]
async fn instrument_cli_exit_codes_second_run_on_one_day_is_same_day() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let config = config_dir(tmp.path(), true);
    let dir = secrets(tmp.path());
    save_token(&dir).await;
    seed_refresh_on_the_6th(&data).await;
    // After the shipped ready time on the same IST day: refused before any request.
    refused(&config, &data, &dir, &clock(6, 18, 0), (5, "same_day")).await;
}

#[tokio::test]
async fn instrument_cli_exit_codes_before_publish_is_a_refusal_that_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let config = config_dir(tmp.path(), true);
    let dir = secrets(tmp.path());
    save_token(&dir).await;
    seed_refresh_on_the_6th(&data).await;
    // The 7th at 00:30 IST is before the configured publish time: code 1, step `refresh`, the
    // master and the day unchanged (nothing is requested, so the day is not used up).
    refused(
        &config,
        &data,
        &dir,
        &clock(7, 0, 30),
        (1, "before_publish"),
    )
    .await;
}

#[tokio::test]
async fn instrument_cli_exit_codes_lock_held_stops_before_anything_is_read() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let config = config_dir(tmp.path(), true);
    let dir = secrets(tmp.path());
    save_token(&dir).await;
    let _held = DataDirLock::acquire(&data).unwrap();
    refused(&config, &data, &dir, &clock(6, 18, 0), (1, "lock")).await;
    assert_eq!(master(&data).await, None);
}

/// The shipped `data.toml` carries the ready-time key the refusal above reads; a copy that
/// lost it would make the command refuse every run as config, never as "no limit".
#[test]
fn ac93_shipped_data_toml_has_the_publish_time_the_command_relies_on() {
    let text = include_str!("../../../config/data.toml");
    let kite = parse_str::<DataConfig>(text).unwrap().kite.unwrap();
    assert!(
        !kite.api_base.is_empty(),
        "data.toml kite api_base is empty"
    );
    assert!(text.contains("instruments_ready_after_ist"));
}

fn binary(cwd: &Path, config: &Path, data: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bazaar-cli"))
        .current_dir(cwd)
        .env_clear()
        // Linux CI finds libduckdb through the loader path; without it the binary exits 127.
        .envs(
            [
                "LD_LIBRARY_PATH",
                "DYLD_FALLBACK_LIBRARY_PATH",
                "LLVM_PROFILE_FILE",
            ]
            .iter()
            .filter_map(|k| Some((k, std::env::var_os(k)?))),
        )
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
    let config = config_dir(tmp.path(), true);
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
        "--secrets-dir",
        "--file",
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

/// The binary exits with the command's own code and names the step on stderr; no store is made.
#[test]
fn ac93_binary_exits_non_zero_naming_the_step_and_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let config = config_dir(tmp.path(), false);
    let data = tmp.path().join("fresh-data");
    let o = binary(tmp.path(), &config, &data, &["refresh-instruments"]);
    assert_eq!(o.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&o.stderr);
    assert!(stderr.contains("config"), "{stderr}");
    assert!(o.stdout.is_empty(), "a refused run wrote to stdout");
    assert!(!data.join(DB_FILE).exists());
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
            assert!(
                !text.contains("refresh_instruments") && !text.contains("refresh_with_client"),
                "{} calls the refresh",
                file.display()
            );
            scanned += 1;
        }
    }
    assert!(scanned > 20, "the scan saw only {scanned} files");
}
