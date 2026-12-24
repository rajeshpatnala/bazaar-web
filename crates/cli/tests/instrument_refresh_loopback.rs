//! LIVE slice 9, AC-93: the refresh command against a mock Kite on 127.0.0.1 (loopback client,
//! feature `test-util`): the success path, and that a refusal sends no request.
#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bazaar_cli::commands::{DB_FILE, refresh_with_client};
use bazaar_core::config::{DataConfig, KiteSection, parse_str};
use bazaar_core::instrument::Exchange;
use bazaar_core::ports::{InstrumentRepo, TokenStore};
use bazaar_core::secret::{AccessToken, Secret};
use bazaar_core::testutil::{FakeClock, fixture_path};
use bazaar_data::kite::KiteClient;
use bazaar_data::secrets::FileTokenStore;
use bazaar_store::SqliteStore;
use chrono::TimeZone;
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const KEY: &str = "KEY-canary-111";
const TOKEN: &str = "TOKEN-canary-222";

fn clock(hour: u32) -> FakeClock {
    FakeClock::at(Kolkata.with_ymd_and_hms(2031, 1, 6, hour, 0, 0).unwrap())
}

fn local(base: &str) -> KiteSection {
    let text = include_str!("../../../config/data.toml");
    KiteSection {
        api_base: base.to_owned(),
        allowed_hosts: vec!["127.0.0.1".to_owned()],
        max_retries: 0,
        ..parse_str::<DataConfig>(text).unwrap().kite.unwrap()
    }
}

/// A 0700 secrets dir with both key files and a login valid until 06:00 IST on the 7th.
async fn secrets(root: &Path) -> PathBuf {
    let dir = root.join("secrets");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    for (name, value) in [
        ("kite_api_key", KEY),
        ("kite_api_secret", "SECRET-canary-333"),
    ] {
        let file = dir.join(name);
        std::fs::write(&file, value).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let expiry = Kolkata.with_ymd_and_hms(2031, 1, 7, 6, 0, 0).unwrap();
    let token = AccessToken::new(Secret::new(TOKEN.to_owned()), expiry);
    FileTokenStore::new(dir.clone(), Arc::new(clock(10)))
        .save(&token)
        .await
        .unwrap();
    dir
}

async fn served(body: Vec<u8>) -> (MockServer, KiteClient) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
        .mount(&server)
        .await;
    let client = KiteClient::for_loopback(&local(&server.uri())).unwrap();
    (server, client)
}

#[tokio::test]
async fn instrument_cli_refresh_success_replaces_master() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = secrets(tmp.path()).await;
    let data = tmp.path().join("data");
    let gz = std::fs::read(fixture_path("data/instruments_good.csv.gz")).unwrap();
    let (server, client) = served(gz).await;

    let (code, text) = refresh_with_client(&client, &data, &dir, &clock(10)).await;

    assert_eq!(code, 0, "{text}");
    assert!(text.starts_with("refresh-instruments: ok:"), "{text}");
    for canary in [KEY, TOKEN, "SECRET-canary-333"] {
        assert!(!text.contains(canary), "a secret leaked in: {text}");
    }
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    let store = SqliteStore::open_read_only(&data.join(DB_FILE))
        .await
        .unwrap();
    let day = chrono::NaiveDate::from_ymd_opt(2031, 1, 6).unwrap();
    assert_eq!(store.last_fetched_on().await.unwrap(), Some(day));
    let eq = store.get(&Exchange::Nse, "TESTEQ").await.unwrap().unwrap();
    assert_eq!((eq.instrument_token, eq.lot_size), (1001, 1));
    // The facts sizing and rounding read: the NFO lot, a 0.05 tick, the expiry, a non-0.05 tick.
    let fut = store
        .get(&Exchange::Nfo, "TESTU25JANFUT")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(fut.lot_size, 50);
    assert_eq!(fut.tick_size, Decimal::new(5, 2));
    assert_eq!(fut.expiry, chrono::NaiveDate::from_ymd_opt(2031, 1, 29));
    let gb = store.get(&Exchange::Nse, "TESTGB").await.unwrap().unwrap();
    assert_eq!(gb.tick_size, Decimal::new(25, 4));
}

#[tokio::test]
async fn ac93_a_second_run_the_same_day_and_an_early_run_send_no_request() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = secrets(tmp.path()).await;
    let data = tmp.path().join("data");
    let gz = std::fs::read(fixture_path("data/instruments_good.csv.gz")).unwrap();
    let (server, client) = served(gz).await;
    assert_eq!(
        refresh_with_client(&client, &data, &dir, &clock(10))
            .await
            .0,
        0
    );
    let sent = server.received_requests().await.unwrap().len();

    let (code, text) = refresh_with_client(&client, &data, &dir, &clock(18)).await;
    assert_eq!((code, text.contains("same_day")), (5, true), "{text}");
    let tomorrow = FakeClock::at(Kolkata.with_ymd_and_hms(2031, 1, 7, 0, 30, 0).unwrap());
    let (code, text) = refresh_with_client(&client, &data, &dir, &tomorrow).await;
    assert_eq!((code, text.contains("before_publish")), (1, true), "{text}");
    assert_eq!(server.received_requests().await.unwrap().len(), sent);
}
