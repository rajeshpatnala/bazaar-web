//! The command function stops at the first failed step before any request (AC-105): no key
//! files mean `Credentials`, with the store untouched.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use bazaar_cli::commands::{CandleArgs, CandleStep, candle_fetch};
use bazaar_core::calendar::MarketCalendar;
use bazaar_core::clock::SystemClock;
use bazaar_core::config::{self, CalendarConfig, DataConfig};
use bazaar_data::kite::KiteClient;
use bazaar_store::SqliteStore;

const ARGS: CandleArgs<'static> = CandleArgs {
    symbol: "INFY",
    interval: "day",
    from: "2026-07-01",
    to: "2026-07-31",
    replace_series: false,
};

#[tokio::test]
async fn candle_cli_missing_keys_stop_at_credentials_before_any_request() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
    let data: DataConfig = config::load(&dir).unwrap();
    let kite = data.kite.expect("kite section");
    let calendar = MarketCalendar::from_config(&config::load::<CalendarConfig>(&dir).unwrap());
    let client = KiteClient::new(&kite).unwrap();
    let store = SqliteStore::open_in_memory().await.unwrap();
    let empty = tempfile::tempdir().unwrap();
    let r = candle_fetch(
        &client,
        &kite,
        &calendar,
        empty.path(),
        Arc::new(SystemClock),
        &store,
        &[],
        &ARGS,
    )
    .await;
    assert_eq!(r.unwrap_err().step(), CandleStep::Credentials);
}

#[cfg(unix)]
#[tokio::test]
async fn candle_cli_key_files_but_no_login_stop_at_login_before_any_request() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
    let data: DataConfig = config::load(&dir).unwrap();
    let kite = data.kite.expect("kite section");
    let calendar = MarketCalendar::from_config(&config::load::<CalendarConfig>(&dir).unwrap());
    let client = KiteClient::new(&kite).unwrap();
    let store = SqliteStore::open_in_memory().await.unwrap();
    let secrets = tempfile::tempdir().unwrap();
    std::fs::set_permissions(secrets.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    for name in ["kite_api_key", "kite_api_secret"] {
        let file = secrets.path().join(name);
        std::fs::write(&file, "fake-value\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let r = candle_fetch(
        &client,
        &kite,
        &calendar,
        secrets.path(),
        Arc::new(SystemClock),
        &store,
        &[],
        &ARGS,
    )
    .await;
    assert_eq!(r.unwrap_err().step(), CandleStep::Login);
}
