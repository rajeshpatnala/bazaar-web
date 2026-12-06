//! F9E slice 13a, AC-3: `InstrumentHistoryRepo::snapshots_between` on a temp SQLite file.
//!
//! Names assumed (not in the criteria): `bazaar_core::ports::InstrumentSnapshot { fetched_on,
//! instrument }`, `RepoError::InvalidRange`, `RepoError::CorruptSnapshot(NaiveDate)`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::str::FromStr;

use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::{InstrumentHistoryRepo, InstrumentRepo, InstrumentSnapshot, RepoError};
use bazaar_store::SqliteStore;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Connection};

fn day(m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, m, d).unwrap()
}

fn inst(tick: &str, lot: u32) -> Instrument {
    Instrument {
        instrument_token: 11,
        exchange_token: 22,
        tradingsymbol: "ABC".to_owned(),
        name: "ABC".to_owned(),
        exchange: Exchange::Nse,
        instrument_type: InstrumentType::Equity,
        segment: "SEG".to_owned(),
        expiry: None,
        strike: None,
        tick_size: Decimal::from_str(tick).unwrap(),
        lot_size: lot,
    }
}

/// Snapshots for ABC on Jan 5, Jan 10, Jan 20 (lot size = the day, to tell them apart).
async fn seeded(path: &Path) -> SqliteStore {
    let store = SqliteStore::open(path).await.unwrap();
    for (d, lot) in [(day(1, 5), 5), (day(1, 10), 10), (day(1, 20), 20)] {
        store
            .upsert_instruments(&[inst("0.05", lot)], d)
            .await
            .unwrap();
    }
    store
}

fn dates(v: &[InstrumentSnapshot]) -> Vec<NaiveDate> {
    v.iter().map(|s| s.fetched_on).collect()
}

#[tokio::test]
async fn ac3_returns_latest_at_or_before_from_plus_those_in_range_ordered() {
    let dir = tempfile::tempdir().unwrap();
    let store = seeded(&dir.path().join("h.db")).await;
    // from falls between two snapshots: Jan 10 is the base, Jan 20 is inside (from, to].
    let got = store
        .snapshots_between(&Exchange::Nse, "ABC", day(1, 12), day(1, 25))
        .await
        .unwrap();
    assert_eq!(dates(&got), vec![day(1, 10), day(1, 20)]);
    assert_eq!(got[0].instrument.lot_size, 10);
    assert_eq!(got[1].instrument.lot_size, 20);
}

#[tokio::test]
async fn ac3_snapshot_exactly_on_from_is_the_base_and_not_duplicated() {
    let dir = tempfile::tempdir().unwrap();
    let store = seeded(&dir.path().join("h.db")).await;
    let got = store
        .snapshots_between(&Exchange::Nse, "ABC", day(1, 10), day(1, 20))
        .await
        .unwrap();
    assert_eq!(dates(&got), vec![day(1, 10), day(1, 20)]);
}

#[tokio::test]
async fn ac3_to_is_inclusive_and_later_snapshots_are_excluded() {
    let dir = tempfile::tempdir().unwrap();
    let store = seeded(&dir.path().join("h.db")).await;
    let got = store
        .snapshots_between(&Exchange::Nse, "ABC", day(1, 5), day(1, 10))
        .await
        .unwrap();
    assert_eq!(dates(&got), vec![day(1, 5), day(1, 10)]);
}

#[tokio::test]
async fn ac3_from_equal_to_is_allowed_and_returns_the_base_only() {
    let dir = tempfile::tempdir().unwrap();
    let store = seeded(&dir.path().join("h.db")).await;
    let got = store
        .snapshots_between(&Exchange::Nse, "ABC", day(1, 12), day(1, 12))
        .await
        .unwrap();
    assert_eq!(dates(&got), vec![day(1, 10)]);
}

#[tokio::test]
async fn ac3_no_snapshot_at_or_before_from_returns_only_those_in_range() {
    let dir = tempfile::tempdir().unwrap();
    let store = seeded(&dir.path().join("h.db")).await;
    let got = store
        .snapshots_between(&Exchange::Nse, "ABC", day(1, 1), day(1, 12))
        .await
        .unwrap();
    assert_eq!(dates(&got), vec![day(1, 5), day(1, 10)]);
}

#[tokio::test]
async fn ac3_other_symbols_are_not_mixed_in_and_unknown_symbol_is_empty() {
    let dir = tempfile::tempdir().unwrap();
    // Seed oldest first (the stale-import guard refuses an earlier date after a later one),
    // with a second symbol XYZ imported alongside ABC on every date.
    let store = SqliteStore::open(&dir.path().join("h.db")).await.unwrap();
    for (d, lot) in [(day(1, 5), 5), (day(1, 10), 10), (day(1, 20), 20)] {
        let mut other = inst("0.05", 99);
        other.tradingsymbol = "XYZ".to_owned();
        store
            .upsert_instruments(&[inst("0.05", lot), other], d)
            .await
            .unwrap();
    }
    let abc = store
        .snapshots_between(&Exchange::Nse, "ABC", day(1, 1), day(1, 31))
        .await
        .unwrap();
    assert!(abc.iter().all(|s| s.instrument.tradingsymbol == "ABC"));
    assert_eq!(abc.len(), 3);
    let none = store
        .snapshots_between(&Exchange::Nse, "NOPE", day(1, 1), day(1, 31))
        .await
        .unwrap();
    assert_eq!(none, Vec::<InstrumentSnapshot>::new());
}

#[tokio::test]
async fn ac3_symbol_with_quote_and_percent_characters_returns_no_foreign_rows() {
    let dir = tempfile::tempdir().unwrap();
    let store = seeded(&dir.path().join("h.db")).await;
    for sym in ["A'BC", "ABC' OR '1'='1", "%", "AB%", "A_C", "ABC\"; --"] {
        let got = store
            .snapshots_between(&Exchange::Nse, sym, day(1, 1), day(1, 31))
            .await
            .unwrap();
        assert!(got.is_empty(), "symbol {sym:?} returned rows");
    }
}

#[tokio::test]
async fn ac3_reimport_of_a_date_keeps_one_row_per_date() {
    let dir = tempfile::tempdir().unwrap();
    let store = seeded(&dir.path().join("h.db")).await;
    store
        .upsert_instruments(&[inst("0.05", 77)], day(1, 20))
        .await
        .unwrap();
    let got = store
        .snapshots_between(&Exchange::Nse, "ABC", day(1, 1), day(1, 31))
        .await
        .unwrap();
    assert_eq!(dates(&got), vec![day(1, 5), day(1, 10), day(1, 20)]);
    assert_eq!(got[2].instrument.lot_size, 77);
}

#[tokio::test]
async fn ac3_from_after_to_is_the_invalid_range_error() {
    let dir = tempfile::tempdir().unwrap();
    let store = seeded(&dir.path().join("h.db")).await;
    let err = store
        .snapshots_between(&Exchange::Nse, "ABC", day(1, 20), day(1, 10))
        .await
        .unwrap_err();
    assert_eq!(err, RepoError::InvalidRange);
}

/// Write one raw row (bypassing the typed upsert) so a stored value can be made unreadable.
async fn raw_row(path: &Path, fetched_on: &str, tick: &str, lot: i64) {
    let mut c = SqliteConnectOptions::new()
        .filename(path)
        .connect()
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO instrument_snapshots (fetched_on, exchange, tradingsymbol, \
         instrument_token, exchange_token, name, instrument_type, segment, expiry, strike, \
         tick_size, lot_size) VALUES (?, 'NSE', 'ABC', 11, 22, 'ABC', 'EQ', 'SEG', NULL, NULL, ?, ?)",
    )
    .bind(fetched_on)
    .bind(tick)
    .bind(lot)
    .execute(&mut c)
    .await
    .unwrap();
    c.close().await.unwrap();
}

async fn corrupt_case(tick: &str, lot: i64) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("h.db");
    drop(seeded(&path).await);
    raw_row(&path, "2026-01-15", tick, lot).await;
    let store = SqliteStore::open(&path).await.unwrap();
    let err = store
        .snapshots_between(&Exchange::Nse, "ABC", day(1, 1), day(1, 31))
        .await
        .unwrap_err();
    // Never skipped, and the error names the bad row's date.
    assert_eq!(
        err,
        RepoError::CorruptSnapshot(day(1, 15)),
        "tick {tick} lot {lot}"
    );
}

#[tokio::test]
async fn ac3_bad_tick_text_is_a_typed_error_naming_the_date() {
    corrupt_case("not-a-number", 1).await;
}

#[tokio::test]
async fn ac3_tick_zero_is_a_typed_error_naming_the_date() {
    corrupt_case("0", 1).await;
}

#[tokio::test]
async fn ac3_negative_tick_is_a_typed_error_naming_the_date() {
    corrupt_case("-0.05", 1).await;
}

#[tokio::test]
async fn ac3_lot_zero_is_a_typed_error_naming_the_date() {
    corrupt_case("0.05", 0).await;
}

#[tokio::test]
async fn ac3_unreadable_row_outside_the_range_does_not_fail_the_query() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("h.db");
    drop(seeded(&path).await);
    raw_row(&path, "2026-03-01", "bad", 1).await;
    let store = SqliteStore::open(&path).await.unwrap();
    let got = store
        .snapshots_between(&Exchange::Nse, "ABC", day(1, 1), day(1, 31))
        .await
        .unwrap();
    assert_eq!(got.len(), 3);
}
