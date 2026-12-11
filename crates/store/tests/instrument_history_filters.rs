//! F9E slice 13a, AC-3: the exchange and symbol filters of `snapshots_between` each matter.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::{InstrumentHistoryRepo, InstrumentRepo};
use bazaar_store::SqliteStore;
use chrono::NaiveDate;
use rust_decimal::Decimal;

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 1, d).unwrap()
}

fn inst(exchange: Exchange, symbol: &str, token: u64, lot: u32) -> Instrument {
    Instrument {
        instrument_token: token,
        exchange_token: token,
        tradingsymbol: symbol.to_owned(),
        name: symbol.to_owned(),
        exchange,
        instrument_type: InstrumentType::Equity,
        segment: "SEG".to_owned(),
        expiry: None,
        strike: None,
        tick_size: Decimal::new(5, 2),
        lot_size: lot,
    }
}

#[tokio::test]
async fn ac3_exchange_and_symbol_filters_exclude_other_rows() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(&dir.path().join("f.db")).await.unwrap();
    // Dates ascending (the store refuses an import older than the newest one). A BSE-only date
    // (8) sits between NSE's 5 and 10.
    let rows = [
        (Exchange::Nse, "ABC", 1, 5, 5),
        (Exchange::Bse, "ABC", 2, 7, 5),
        (Exchange::Nse, "XYZ", 3, 9, 5),
        (Exchange::Bse, "ABC", 2, 7, 8),
        (Exchange::Nse, "ABC", 1, 5, 10),
        (Exchange::Bse, "ABC", 2, 7, 10),
        (Exchange::Nse, "XYZ", 3, 9, 10),
    ];
    // One import per date: an import replaces everything stored for that date.
    for d in [5, 8, 10] {
        let batch: Vec<_> = rows
            .iter()
            .filter(|r| r.4 == d)
            .map(|(ex, sym, tok, lot, _)| inst(ex.clone(), sym, *tok, *lot))
            .collect();
        store.upsert_instruments(&batch, day(d)).await.unwrap();
    }
    for (ex, sym, lot, n) in [
        (Exchange::Nse, "ABC", 5, 2),
        (Exchange::Bse, "ABC", 7, 3),
        (Exchange::Nse, "XYZ", 9, 2),
    ] {
        let got = store
            .snapshots_between(&ex, sym, day(5), day(10))
            .await
            .unwrap();
        assert_eq!(got.len(), n, "{sym}");
        assert!(got.iter().all(|s| s.instrument.lot_size == lot), "{sym}");
    }
    // The base-row subquery is filtered too: BSE's date 8 must not become NSE's base.
    let got = store
        .snapshots_between(&Exchange::Nse, "ABC", day(9), day(12))
        .await
        .unwrap();
    let dates: Vec<_> = got.iter().map(|s| s.fetched_on).collect();
    assert_eq!(dates, vec![day(5), day(10)]);
    assert!(got.iter().all(|s| s.instrument.lot_size == 5));
}

#[tokio::test]
async fn ac3_base_row_subquery_is_filtered_by_symbol() {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::open(&dir.path().join("s.db")).await.unwrap();
    // NSE XYZ alone on day 8: it must not become NSE ABC's base row for a window from day 9.
    for (sym, tok, lot, d) in [("ABC", 1, 5, 5), ("XYZ", 3, 9, 8), ("ABC", 1, 5, 10)] {
        store
            .upsert_instruments(&[inst(Exchange::Nse, sym, tok, lot)], day(d))
            .await
            .unwrap();
    }
    let got = store
        .snapshots_between(&Exchange::Nse, "ABC", day(9), day(12))
        .await
        .unwrap();
    let dates: Vec<_> = got.iter().map(|s| s.fetched_on).collect();
    assert_eq!(dates, vec![day(5), day(10)]);
}

#[tokio::test]
async fn malformed_fetched_on_is_reported_corrupt_not_skipped() {
    use bazaar_core::ports::RepoError;
    use sqlx::sqlite::SqliteConnectOptions;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("c.db");
    let store = SqliteStore::open(&path).await.unwrap();
    store
        .upsert_instruments(&[inst(Exchange::Nse, "ABC", 1, 5)], day(5))
        .await
        .unwrap();
    let raw = sqlx::SqlitePool::connect_with(SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    // Sorts inside the window as text, but is not a date.
    sqlx::query("UPDATE instrument_snapshots SET fetched_on = '2026-01-05x'")
        .execute(&raw)
        .await
        .unwrap();
    let err = store
        .snapshots_between(&Exchange::Nse, "ABC", day(5), day(10))
        .await
        .unwrap_err();
    // The malformed text has no date to report, so the plain Corrupt is what the adapter gives.
    assert_eq!(err, RepoError::Corrupt);
}
