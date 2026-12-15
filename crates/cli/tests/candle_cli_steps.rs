//! The command function stops at the first failed step before any request (AC-105): no key
//! files mean `Credentials`, with the store untouched.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use bazaar_cli::commands::{
    CandleArgs, CandleDeps, CandleStep, candle_fetch, plan_candle_run, refuse_unverified_auction,
};
use bazaar_core::clock::SystemClock;
use bazaar_core::config::{self, CalendarConfig, DataConfig};
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::segment::{InstrumentKind, Segment};
use bazaar_data::kite::{CandleRequest, KiteClient};
use bazaar_store::SqliteStore;

const ARGS: CandleArgs<'static> = CandleArgs {
    symbol: "INFY",
    interval: "day",
    from: "2026-07-01",
    to: "2026-07-31",
    replace_series: false,
};

fn config_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")
}

fn row(ty: InstrumentType, symbol: &str) -> Instrument {
    Instrument {
        instrument_token: 1,
        exchange_token: 1,
        tradingsymbol: symbol.to_owned(),
        name: "INFY".to_owned(),
        exchange: Exchange::Nse,
        instrument_type: ty,
        segment: "NSE".to_owned(),
        expiry: None,
        strike: None,
        tick_size: rust_decimal::Decimal::new(5, 2),
        lot_size: 1,
    }
}

fn fno_request(from: &str, to: &str) -> CandleRequest {
    let master = [
        row(InstrumentType::Equity, "INFY"),
        row(InstrumentType::Future, "INFYFUT"),
    ];
    let args = CandleArgs { from, to, ..ARGS };
    plan_candle_run(&master, &args).unwrap().request
}

#[test]
fn candle_cli_kind_is_cash_fno_only_with_derivatives_under_the_name() {
    let plain = [row(InstrumentType::Equity, "INFY")];
    let both = [
        row(InstrumentType::Equity, "INFY"),
        row(InstrumentType::Future, "INFYFUT"),
    ];
    let kind = |m: &[Instrument]| plan_candle_run(m, &ARGS).unwrap().request;
    assert_eq!(kind(&plain).kind, InstrumentKind::CashNonFno);
    assert_eq!(kind(&both).kind, InstrumentKind::CashFno);
    assert_eq!(kind(&both).segment, Segment::Equity);
}

#[test]
fn cash_fno_fetch_refused_while_auction_row_unverified() {
    let mut cfg: CalendarConfig = config::load(&config_dir()).unwrap();
    let after = fno_request("2026-08-03", "2026-08-10");
    let e = refuse_unverified_auction(&cfg, &after).unwrap_err();
    assert_eq!(e.step(), CandleStep::Calendar, "{e:?}");
    assert_eq!(bazaar_cli::commands::candle_exit_code(&Err(e)), 9);
    let mut lower = cfg.clone();
    for s in &mut lower.session {
        s.source = s.source.to_lowercase();
    }
    assert!(refuse_unverified_auction(&lower, &after).is_err());
    // Before the row starts, or for a non-F&O kind, nothing is refused.
    assert!(refuse_unverified_auction(&cfg, &fno_request("2026-07-01", "2026-07-31")).is_ok());
    let mut plain = after.clone();
    plain.kind = InstrumentKind::CashNonFno;
    assert!(refuse_unverified_auction(&cfg, &plain).is_ok());
    // Once the row's source no longer says UNVERIFIED, the fetch is allowed.
    for s in &mut cfg.session {
        s.source = s.source.replace("UNVERIFIED", "verified");
    }
    assert!(refuse_unverified_auction(&cfg, &after).is_ok());
}

#[tokio::test]
async fn candle_cli_placeholder_calendar_refused_before_any_request() {
    let data: DataConfig = config::load(&config_dir()).unwrap();
    let kite = data.kite.expect("kite section");
    let mut cfg: CalendarConfig = config::load(&config_dir()).unwrap();
    cfg.placeholder = true;
    let client = KiteClient::new(&kite).unwrap();
    let store = SqliteStore::open_in_memory().await.unwrap();
    let empty = tempfile::tempdir().unwrap();
    let deps = CandleDeps {
        client: &client,
        config: &kite,
        calendar: &cfg,
        clock: Arc::new(SystemClock),
        store: &store,
    };
    let r = candle_fetch(&deps, empty.path(), &[], &ARGS).await;
    assert_eq!(r.unwrap_err().step(), CandleStep::Calendar);
}

#[tokio::test]
async fn candle_cli_missing_keys_stop_at_credentials_before_any_request() {
    let data: DataConfig = config::load(&config_dir()).unwrap();
    let kite = data.kite.expect("kite section");
    let cfg: CalendarConfig = config::load(&config_dir()).unwrap();
    let client = KiteClient::new(&kite).unwrap();
    let store = SqliteStore::open_in_memory().await.unwrap();
    let empty = tempfile::tempdir().unwrap();
    let deps = CandleDeps {
        client: &client,
        config: &kite,
        calendar: &cfg,
        clock: Arc::new(SystemClock),
        store: &store,
    };
    let r = candle_fetch(&deps, empty.path(), &[], &ARGS).await;
    assert_eq!(r.unwrap_err().step(), CandleStep::Credentials);
}

#[cfg(unix)]
#[tokio::test]
async fn candle_cli_key_files_but_no_login_stop_at_login_before_any_request() {
    use std::os::unix::fs::PermissionsExt;
    let data: DataConfig = config::load(&config_dir()).unwrap();
    let kite = data.kite.expect("kite section");
    let cfg: CalendarConfig = config::load(&config_dir()).unwrap();
    let client = KiteClient::new(&kite).unwrap();
    let store = SqliteStore::open_in_memory().await.unwrap();
    let secrets = tempfile::tempdir().unwrap();
    std::fs::set_permissions(secrets.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    for name in ["kite_api_key", "kite_api_secret"] {
        let file = secrets.path().join(name);
        std::fs::write(&file, "fake-value\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let deps = CandleDeps {
        client: &client,
        config: &kite,
        calendar: &cfg,
        clock: Arc::new(SystemClock),
        store: &store,
    };
    let r = candle_fetch(&deps, secrets.path(), &[], &ARGS).await;
    assert_eq!(r.unwrap_err().step(), CandleStep::Login);
}
