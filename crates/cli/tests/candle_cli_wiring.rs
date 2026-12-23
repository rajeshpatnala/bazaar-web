//! Slice 10b5 acceptance, written before the code (tests first): the `fetch-candles` wiring
//! (AC-527). No network: fakes, temp dirs and the shipped `config/` only; nothing reads `data/`.
//!
//! Names assumed (see the test list): `bazaar_cli::commands::{CandleRunner, run_candle_plan,
//! format_candle_report}`; binary flags `fetch-candles --symbol --interval --from --to
//! --secrets-dir --replace-series`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex};

use bazaar_cli::commands::{
    CandleArgs, CandleCmdError, CandleDeps, CandleMode, CandleRunner, CandleStep, candle_exit_code,
    candle_fetch, format_candle_report, plan_candle_run, run_candle_plan,
};
use bazaar_core::candle::Interval;
use bazaar_core::clock::Clock;
use bazaar_core::config::{self, CalendarConfig, DataConfig};
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::{CandleSource, TokenStore};
use bazaar_core::secret::{AccessToken, Secret};
use bazaar_core::testutil::FakeClock;
use bazaar_data::kite::{CandleFetchError, CandleGap, CandleReport, CandleRequest, KiteClient};
use bazaar_data::secrets::FileTokenStore;
use bazaar_store::SqliteStore;
use chrono::{Duration, TimeZone};

fn ist(d: u32, h: u32, m: u32, s: u32) -> chrono::DateTime<chrono_tz::Tz> {
    chrono_tz::Asia::Kolkata
        .with_ymd_and_hms(2026, 8, d, h, m, s)
        .unwrap()
}

fn config_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")
}

fn master() -> Vec<Instrument> {
    vec![Instrument {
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
    }]
}

fn args(symbol: &str, replace_series: bool) -> CandleArgs<'_> {
    CandleArgs {
        symbol,
        interval: "day",
        from: "2026-07-01",
        to: "2026-07-31",
        replace_series,
    }
}

fn report(stored: u64, gaps: usize) -> CandleReport {
    CandleReport {
        stored,
        skipped_forming: 0,
        skipped_auction: 0,
        gaps: (0..gaps)
            .map(|_| CandleGap {
                from: ist(3, 9, 15, 0),
                to: ist(3, 9, 20, 0),
            })
            .collect(),
    }
}

/// The one cli-side trait, faked: records each call and answers with a canned reply.
struct FakeRunner {
    calls: Mutex<Vec<(&'static str, CandleRequest)>>,
    reply: Mutex<Option<Result<CandleReport, CandleFetchError>>>,
}

impl FakeRunner {
    fn new(reply: Result<CandleReport, CandleFetchError>) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            reply: Mutex::new(Some(reply)),
        }
    }
    fn answer(
        &self,
        kind: &'static str,
        r: &CandleRequest,
    ) -> Result<CandleReport, CandleFetchError> {
        self.calls.lock().unwrap().push((kind, r.clone()));
        self.reply.lock().unwrap().take().expect("one call only")
    }
}

impl CandleRunner for FakeRunner {
    fn fetch(
        &self,
        request: &CandleRequest,
    ) -> impl std::future::Future<Output = Result<CandleReport, CandleFetchError>> {
        std::future::ready(self.answer("fetch", request))
    }
    fn replace(
        &self,
        request: &CandleRequest,
    ) -> impl std::future::Future<Output = Result<CandleReport, CandleFetchError>> {
        std::future::ready(self.answer("replace", request))
    }
}

#[tokio::test]
async fn candle_cli_replace_series_dispatch_end_to_end() {
    // With the flag: exactly one replace call for that symbol and interval, never a fetch.
    let plan = plan_candle_run(&master(), &args("INFY", true)).unwrap();
    assert_eq!(plan.mode, CandleMode::ReplaceSeries);
    let runner = FakeRunner::new(Ok(report(21, 0)));
    let got = run_candle_plan(&runner, &plan).await.unwrap();
    assert_eq!(got.stored, 21, "the runner's report comes back unchanged");
    {
        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 1, "one call only");
        assert_eq!(calls[0].0, "replace");
        assert_eq!(calls[0].1.symbol, "INFY");
        assert_eq!(calls[0].1.interval, Interval::Day);
        assert_eq!(calls[0].1.instrument_token, 408_065);
    }
    // Without the flag: the append call, never a replace.
    let plan = plan_candle_run(&master(), &args("INFY", false)).unwrap();
    let runner = FakeRunner::new(Ok(report(5, 0)));
    run_candle_plan(&runner, &plan).await.unwrap();
    let calls = runner.calls.lock().unwrap();
    assert_eq!(calls.iter().map(|c| c.0).collect::<Vec<_>>(), ["fetch"]);
}

#[tokio::test]
async fn candle_cli_dispatch_failure_is_the_fetch_variant_with_its_own_exit_code() {
    for replace in [false, true] {
        let plan = plan_candle_run(&master(), &args("INFY", replace)).unwrap();
        let runner = FakeRunner::new(Err(CandleFetchError::InvalidRange));
        let e = run_candle_plan(&runner, &plan).await.unwrap_err();
        assert!(
            matches!(e, CandleCmdError::Fetch(CandleFetchError::InvalidRange)),
            "{e:?}"
        );
        assert_eq!(e.step(), CandleStep::Fetch);
        assert_eq!(candle_exit_code(&Err(e)), 6);
    }
}

#[test]
fn candle_cli_main_exit_code_follows_report() {
    // The code comes from the report alone: clean 0, gap 7, nothing new 8.
    assert_eq!(candle_exit_code(&Ok(report(21, 0))), 0);
    assert_eq!(candle_exit_code(&Ok(report(21, 2))), 7);
    assert_eq!(candle_exit_code(&Ok(report(0, 0))), 8);
    // What is printed is the report's own numbers, for fetch and for replace.
    let fetched = format_candle_report(&report(21, 0), CandleMode::Append);
    assert!(fetched.contains("21"), "{fetched}");
    assert!(!fetched.to_lowercase().contains("replaced"), "{fetched}");
    let replaced = format_candle_report(&report(375, 1), CandleMode::ReplaceSeries);
    assert!(replaced.contains("375"), "{replaced}");
    assert!(replaced.to_lowercase().contains("replaced"), "{replaced}");
}

#[test]
fn candle_cli_symbol_over_cap_or_bad_character_is_refused_at_the_argument_step() {
    let over = "A".repeat(33);
    let bad = [
        over.as_str(),
        "infy",
        "IN FY",
        "INFY/X",
        "INFY.NS",
        "INFY\n",
        "\u{CF}NFY",
        "",
    ];
    for s in bad {
        let e = plan_candle_run(&master(), &args(s, false)).unwrap_err();
        assert!(
            matches!(e, CandleCmdError::Args("--symbol")),
            "{s:?}: {e:?}"
        );
        assert_eq!(candle_exit_code(&Err(e)), 2);
    }
    // The cap is 32 bytes inclusive and `_-&` are allowed: these pass the argument step and
    // are refused later, by the instrument step, because the master does not list them.
    let at_cap = "A".repeat(32);
    for s in [at_cap.as_str(), "M&M", "BAJAJ-AUTO", "A_B1"] {
        let e = plan_candle_run(&master(), &args(s, false)).unwrap_err();
        assert!(matches!(e, CandleCmdError::Instrument), "{s:?}: {e:?}");
    }
}

#[cfg(unix)]
fn private_secrets(with_keys: bool) -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    if with_keys {
        for name in ["kite_api_key", "kite_api_secret"] {
            let f = dir.path().join(name);
            std::fs::write(&f, "fake-value\n").unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
    dir
}

#[cfg(unix)]
#[tokio::test]
async fn candle_cli_expired_token_stops_before_any_request() {
    let data: DataConfig = config::load(&config_dir()).unwrap();
    let kite = data.kite.expect("kite section");
    // No request can leave: the expired run stops at Login, the control at Instrument.
    let cfg: CalendarConfig = config::load(&config_dir()).unwrap();
    let client = KiteClient::new(&kite).unwrap();
    let store = SqliteStore::open_in_memory().await.unwrap();
    let secrets = private_secrets(true);
    let clock = Arc::new(FakeClock::at(ist(3, 10, 0, 0)));
    let dynclock: Arc<dyn Clock> = clock.clone();
    FileTokenStore::new(secrets.path().to_path_buf(), Arc::clone(&dynclock))
        .save(&AccessToken::new(
            Secret::new("fake-token".to_owned()),
            ist(4, 6, 0, 0),
        ))
        .await
        .unwrap();
    let deps = CandleDeps {
        client: &client,
        config: &kite,
        calendar: &cfg,
        clock: dynclock,
        store: &store,
    };
    let a = args("INFY", false);
    // Control: while the token is valid the run gets past the login step (the empty master
    // then refuses the symbol, still with no request).
    let e = candle_fetch(&deps, secrets.path(), &[], &a)
        .await
        .unwrap_err();
    assert!(
        matches!(e, CandleCmdError::Instrument),
        "valid token: {e:?}"
    );
    // One second past the expiry by the fake clock: it stops at the login step.
    clock.set(ist(4, 6, 0, 0) + Duration::seconds(1));
    let e = candle_fetch(&deps, secrets.path(), &master(), &a)
        .await
        .unwrap_err();
    assert!(matches!(e, CandleCmdError::Login), "{e:?}");
    assert_eq!(candle_exit_code(&Err(e)), 4);
    assert_eq!(
        store
            .last_candle_ts("INFY", Interval::Day, false)
            .await
            .unwrap(),
        None
    );
}

#[cfg(unix)]
#[test]
fn candle_cli_binary_exit_code_names_the_failed_step_and_prints_no_secret() {
    use std::process::Command;
    let run = |secrets: &std::path::Path, extra: &[&str]| {
        let data = tempfile::tempdir().unwrap();
        Command::new(env!("CARGO_BIN_EXE_bazaar-cli"))
            .arg("--config-dir")
            .arg(config_dir())
            .arg("--data-dir")
            .arg(data.path())
            .args(["fetch-candles", "--symbol", "INFY", "--interval", "day"])
            .args([
                "--from",
                "2026-07-01",
                "--to",
                "2026-07-31",
                "--secrets-dir",
            ])
            .arg(secrets)
            .args(extra)
            .output()
            .unwrap()
    };
    // No key files: exit 3 (credentials), with and without the replace flag.
    let empty = private_secrets(false);
    for extra in [&[][..], &["--replace-series"][..]] {
        let o = run(empty.path(), extra);
        assert_eq!(o.status.code(), Some(3), "{extra:?}");
    }
    // Key files, no stored login: exit 4, and the key value is never printed.
    let keys = private_secrets(true);
    let o = run(keys.path(), &[]);
    assert_eq!(o.status.code(), Some(4));
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(!text.contains("fake-value"), "{text}");
}

#[cfg(unix)]
#[test]
fn candle_cli_bad_symbol_with_no_key_files_exits_3_credentials_come_first() {
    use std::process::Command;
    let empty = private_secrets(false);
    let long = "A".repeat(33);
    for symbol in ["infy", long.as_str(), "IN FY"] {
        let data = tempfile::tempdir().unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_bazaar-cli"))
            .arg("--config-dir")
            .arg(config_dir())
            .arg("--data-dir")
            .arg(data.path())
            .args(["fetch-candles", "--symbol", symbol, "--interval", "day"])
            .args([
                "--from",
                "2026-07-01",
                "--to",
                "2026-07-31",
                "--secrets-dir",
            ])
            .arg(empty.path())
            .output()
            .unwrap();
        // 3 = credentials; 2 would mean the symbol was checked first.
        assert_eq!(o.status.code(), Some(3), "{symbol:?}");
    }
}

#[test]
fn candle_cli_unknown_interval_is_a_parser_usage_error() {
    use clap::Parser;
    for interval in ["7min", "", "DAY", "1day"] {
        let r = bazaar_cli::Cli::try_parse_from([
            "bazaar-cli",
            "fetch-candles",
            "--symbol",
            "INFY",
            "--interval",
            interval,
            "--from",
            "2026-07-01",
            "--to",
            "2026-07-31",
        ]);
        let e = r.unwrap_err();
        assert_eq!(
            e.kind(),
            clap::error::ErrorKind::InvalidValue,
            "{interval:?}"
        );
    }
}

#[test]
fn candle_cli_sources_never_call_replace_candles_directly() {
    fn walk(dir: &std::path::Path, hits: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() {
                walk(&p, hits);
            } else if p.extension().is_some_and(|e| e == "rs") {
                let src = std::fs::read_to_string(&p).unwrap();
                let code: String = src
                    .lines()
                    .map(|l| l.split("//").next().unwrap_or(""))
                    .collect::<Vec<_>>()
                    .join("\n");
                if code.contains("replace_candles") {
                    hits.push(p.display().to_string());
                }
            }
        }
    }
    let mut hits = Vec::new();
    walk(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut hits,
    );
    assert!(hits.is_empty(), "direct sink replace in {hits:?}");
}

#[test]
fn candle_cli_fetch_candles_flags_parse() {
    use clap::Parser;
    let base = [
        "bazaar-cli",
        "fetch-candles",
        "--symbol",
        "INFY",
        "--interval",
        "day",
        "--from",
        "2026-07-01",
        "--to",
        "2026-07-31",
    ];
    assert!(bazaar_cli::Cli::try_parse_from(base).is_ok());
    let mut with = base.to_vec();
    with.push("--replace-series");
    assert!(bazaar_cli::Cli::try_parse_from(with).is_ok());
    // A required flag missing is a usage error, not a default.
    assert!(
        bazaar_cli::Cli::try_parse_from(["bazaar-cli", "fetch-candles", "--symbol", "INFY"])
            .is_err()
    );
}
