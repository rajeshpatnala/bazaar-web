//! Slice 10b3 acceptance, written before the code (tests first): the HUMAN-RUN candle command
//! (AC-105, AC-509). Pure functions and fixtures only; no request is sent, nothing reads `data/`.
//! Names assumed (see the test list): `bazaar_cli::commands::{CandleArgs, CandleCmdError,
//! CandleStep, CandleMode, plan_candle_run, candle_exit_code}`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use bazaar_cli::commands::{
    CandleArgs, CandleCmdError, CandleMode, CandleStep, candle_exit_code, plan_candle_run,
};
use bazaar_core::candle::Interval;
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_data::kite::{CandleFetchError, CandleGap, CandleReport};
use chrono::{NaiveDate, TimeZone};
use rust_decimal::Decimal;

fn ist(h: u32, m: u32) -> chrono::DateTime<chrono_tz::Tz> {
    chrono_tz::Asia::Kolkata
        .with_ymd_and_hms(2026, 8, 3, h, m, 0)
        .unwrap()
}

fn report(stored: u64, gaps: usize) -> CandleReport {
    CandleReport {
        stored,
        skipped_forming: 0,
        skipped_auction: 0,
        gaps: (0..gaps)
            .map(|_| CandleGap {
                from: ist(9, 15),
                to: ist(9, 20),
            })
            .collect(),
    }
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
        tick_size: Decimal::new(5, 2),
        lot_size: 1,
    }]
}

fn args<'a>(symbol: &'a str, interval: &'a str, replace_series: bool) -> CandleArgs<'a> {
    CandleArgs {
        symbol,
        interval,
        from: "2026-07-01",
        to: "2026-07-31",
        replace_series,
    }
}

#[test]
fn candle_cli_exit_codes() {
    // A clean run is the only 0: every closed bar stored, no gap.
    assert_eq!(candle_exit_code(&Ok(report(375, 0))), 0);
    // A gap is never 0, whether one or many, and whatever was stored (0 stored = empty reply).
    // Mixed (some stored plus a gap) and the empty reply (nothing stored, no gap) are non-zero too.
    for (stored, gaps) in [(374, 1), (300, 3), (0, 1), (1, 1), (0, 0)] {
        assert_ne!(
            candle_exit_code(&Ok(report(stored, gaps))),
            0,
            "{stored}/{gaps}"
        );
    }
    // Every error names its step and maps to non-zero.
    let errors = [
        (CandleCmdError::Args("--interval"), CandleStep::Arguments),
        (
            CandleCmdError::Calendar("placeholder"),
            CandleStep::Calendar,
        ),
        (CandleCmdError::Credentials, CandleStep::Credentials),
        (CandleCmdError::Login, CandleStep::Login),
        (CandleCmdError::Instrument, CandleStep::Instrument),
        (
            CandleCmdError::Fetch(CandleFetchError::InvalidRange),
            CandleStep::Fetch,
        ),
    ];
    let mut codes = Vec::new();
    for (e, step) in errors {
        assert_eq!(e.step(), step, "{e:?}");
        let code = candle_exit_code(&Err(e));
        assert_ne!(code, 0);
        codes.push(code);
    }
    // The steps, a gap and the empty reply are told apart by their exit code (0 and 2 to 9).
    codes.push(candle_exit_code(&Ok(report(1, 1))));
    codes.push(candle_exit_code(&Ok(report(0, 0))));
    codes.push(candle_exit_code(&Ok(report(1, 0))));
    let mut unique = codes.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), codes.len(), "one code per step: {codes:?}");
}

#[test]
fn candle_cli_error_text_names_the_step_and_never_the_typed_symbol() {
    let e = CandleCmdError::Args("--interval");
    let shown = format!("{e} | {e:?}");
    assert!(shown.contains("--interval"), "{shown}");
    let e = plan_candle_run(&master(), &args("QZX\u{202E}ABC", "day", false)).unwrap_err();
    let shown = format!("{e} | {e:?}");
    assert!(
        !shown.contains("QZX"),
        "the typed symbol was echoed: {shown}"
    );
}

#[test]
fn candle_cli_unknown_symbol_is_refused_naming_the_instrument_step() {
    let e = plan_candle_run(&master(), &args("NOSUCH", "day", false)).unwrap_err();
    assert_eq!(e.step(), CandleStep::Instrument, "{e:?}");
    // An empty master (missing or unreadable) is the same refusal, not a panic or a 0.
    let e = plan_candle_run(&[], &args("INFY", "day", false)).unwrap_err();
    assert_eq!(e.step(), CandleStep::Instrument, "{e:?}");
    // Even with --replace-series an unknown symbol plans nothing.
    let e = plan_candle_run(&master(), &args("NOSUCH", "day", true)).unwrap_err();
    assert_eq!(e.step(), CandleStep::Instrument, "{e:?}");
}

#[test]
fn candle_cli_malformed_arguments_are_refused_at_the_argument_step() {
    let cases = [
        args("INFY", "7min", false),
        args("", "day", false),
        args("INFY", "", false),
        args("INFY\0", "day", false),
        args("INFY/../x", "day", false),
        CandleArgs {
            from: "2026-13-01",
            ..args("INFY", "day", false)
        },
        CandleArgs {
            from: "not-a-day",
            ..args("INFY", "day", false)
        },
        CandleArgs {
            from: "2026-08-01",
            to: "2026-07-01",
            ..args("INFY", "day", false)
        },
    ];
    for c in &cases {
        let e = plan_candle_run(&master(), c).unwrap_err();
        assert_eq!(e.step(), CandleStep::Arguments, "{c:?} gave {e:?}");
    }
}

#[test]
fn candle_cli_replace_series_flag() {
    let with = plan_candle_run(&master(), &args("INFY", "day", true)).unwrap();
    assert_eq!(with.mode, CandleMode::ReplaceSeries);
    assert_eq!(with.request.symbol, "INFY");
    assert_eq!(with.request.interval, Interval::Day);
    assert_eq!(with.request.instrument_token, 408_065);
    assert_eq!(
        with.request.from,
        NaiveDate::from_ymd_opt(2026, 7, 1).unwrap()
    );
    // Without the flag the plan is an append and never a replace, for every interval.
    for name in ["minute", "5minute", "15minute", "60minute", "day"] {
        let p = plan_candle_run(&master(), &args("INFY", name, false)).unwrap();
        assert_eq!(p.mode, CandleMode::Append, "{name}");
    }
    // The flag covers the one symbol and interval typed, nothing wider.
    let p = plan_candle_run(&master(), &args("INFY", "5minute", true)).unwrap();
    assert_eq!(
        (p.request.symbol.as_str(), p.request.interval),
        ("INFY", Interval::Min5)
    );
}

#[test]
fn candle_cli_step_order_and_earlier_failure_stops_before_any_plan() {
    assert!(CandleStep::Arguments < CandleStep::Credentials);
    assert!(CandleStep::Credentials < CandleStep::Login);
    assert!(CandleStep::Login < CandleStep::Instrument);
    assert!(CandleStep::Instrument < CandleStep::Fetch);
    // Bad arguments and an unknown symbol together: the earlier step is the one named, so
    // nothing later ran and no plan exists.
    let e = plan_candle_run(&master(), &args("NOSUCH\0", "7min", false)).unwrap_err();
    assert_eq!(e.step(), CandleStep::Arguments, "{e:?}");
    // An empty master with bad arguments still names Arguments, not Instrument.
    let e = plan_candle_run(&[], &args("INFY", "7min", false)).unwrap_err();
    assert_eq!(e.step(), CandleStep::Arguments, "{e:?}");
}

#[test]
fn candle_cli_no_error_variant_can_hold_a_token() {
    // Credentials and Login carry no payload: Debug is the bare variant name.
    assert_eq!(format!("{:?}", CandleCmdError::Credentials), "Credentials");
    assert_eq!(format!("{:?}", CandleCmdError::Login), "Login");
    let marker = "TOKEN-MARKER-9f3a";
    let all = [
        CandleCmdError::Args("--interval"),
        CandleCmdError::Credentials,
        CandleCmdError::Login,
        CandleCmdError::Instrument,
        CandleCmdError::Fetch(CandleFetchError::InvalidRange),
    ];
    for e in &all {
        let shown = format!("{e} | {e:?}");
        assert!(!shown.contains(marker), "{shown}");
    }
    // The marker typed as every argument never reaches the error text.
    let a = CandleArgs {
        symbol: marker,
        interval: marker,
        from: marker,
        to: marker,
        replace_series: false,
    };
    let e = plan_candle_run(&master(), &a).unwrap_err();
    let shown = format!("{e} | {e:?}");
    assert!(!shown.contains(marker), "{shown}");
}

#[test]
fn candle_cli_command_source_reads_no_env_or_secret_files_and_keeps_step_order() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands/candle_fetch.rs");
    let raw = std::fs::read_to_string(path).expect("candle_fetch.rs exists");
    // Comments and doc lines never count: strip them before every scan (CR-365-5).
    let src: String = raw
        .lines()
        .map(|l| l.split("//").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    for banned in ["env::var", "std::env", "dotenv", ".env", "File::open"] {
        assert!(!src.contains(banned), "the command file uses `{banned}`");
    }
    for banned in ["access_token:", "api_secret:", "token:"] {
        assert!(!src.contains(banned), "a token parameter `{banned}`");
    }
    // Only the body of `candle_fetch`, anchored on the error variants it returns (CR-365-9):
    // calendar, credentials, login, then plan (instrument), the auction refusal, the first fetch.
    let start = src.find("fn candle_fetch").expect("candle_fetch exists");
    let body = &src[start..];
    let body = &body[..body.find("\n}\n").expect("end of candle_fetch")];
    let at = |needle: &str| {
        body.find(needle)
            .unwrap_or_else(|| panic!("`{needle}` missing in candle_fetch"))
    };
    let order = [
        at("CandleCmdError::Calendar("),
        at("read_credentials("),
        at("CandleCmdError::Credentials"),
        at("CandleCmdError::Login"),
        at("plan_candle_run("),
        at("refuse_unverified_auction("),
        at("run_candle_plan("),
        at("fetch_candles("),
    ];
    assert!(
        order.windows(2).all(|w| w[0] < w[1]),
        "step order: {order:?}"
    );
}

#[test]
fn candle_cli_command_source_replaces_only_through_replace_series() {
    // Source scan (L6): the command calls kite::replace_series, never the sink's
    // `replace_candles` directly, and keeps the plain append call for the no-flag path.
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands/candle_fetch.rs");
    let src = std::fs::read_to_string(path)
        .expect("the command lives in crates/cli/src/commands/candle_fetch.rs");
    assert!(src.contains("replace_series("), "the flag has no caller");
    assert!(!src.contains("replace_candles"), "direct sink replace");
    assert!(src.contains("fetch_candles("), "no append path");
}

#[test]
fn candle_cli_real_runner_keeps_fetch_and_replace_apart() {
    // A swap in KiteRunner would append on the flag and replace without it; the fakes cannot see it.
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands/candle_fetch.rs");
    let raw = std::fs::read_to_string(path).expect("candle_fetch.rs exists");
    let src: String = raw
        .lines()
        .map(|l| l.split("//").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join("\n");
    let imp = &src[src
        .find("impl<S: CandleSource + CandleSink> CandleRunner for KiteRunner")
        .expect("KiteRunner impl")..];
    let f = imp.find("fn fetch(").expect("fn fetch");
    let r = imp.find("fn replace(").expect("fn replace");
    assert!(f < r, "fetch comes first in the impl");
    let tail = &imp[r..];
    let (fetch_body, replace_body) = (
        &imp[f..r],
        &tail[..tail.find("\n    }\n").expect("end of replace")],
    );
    assert!(fetch_body.contains("fetch_candles(") && !fetch_body.contains("replace_series("));
    assert!(replace_body.contains("replace_series(") && !replace_body.contains("fetch_candles("));
}
