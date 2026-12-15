//! LIVE slice 10b2b (AC-516): `CandleSink::replace_candles` on the SQLite adapter swaps one
//! symbol, interval and adjusted-flag series inside a range in one transaction, or changes
//! nothing.
//!
//! Names assumed (not in the criteria): `replace_candles(&self, range: &CandleRange, candles:
//! &[Candle]) -> Result<u64, RepoError>`; an empty batch, a mixed interval or flag, a bar that is
//! not the range's interval and flag or lies outside its window, and a duplicate or out-of-order
//! close time are all `RepoError::Conflict` and change nothing. Returns the rows written.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use bazaar_core::candle::{Candle, Interval};
use bazaar_core::ports::{CandleRange, CandleSink, CandleSource, RepoError};
use bazaar_store::SqliteStore;
use chrono::{DateTime, TimeZone};
use chrono_tz::{Asia::Kolkata, Tz};
use rust_decimal::Decimal;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{Connection, SqliteConnection};

fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Local wide-range helper: a daily bar closing 15:30 IST on `day` of January 2026 (the shared
/// `common::bar` is one five-minute day only), with a close, volume, interval and flag.
fn bar(day: u32, close: &str, vol: u64, interval: Interval, adjusted: bool) -> Candle {
    Candle::new(
        t(day),
        interval,
        [dec("100.10"), dec("300.00"), dec("0.50"), dec(close)],
        vol,
        adjusted,
    )
    .unwrap()
}

fn t(day: u32) -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(2026, 1, day, 15, 30, 0).unwrap()
}

fn day_bar(day: u32, close: &str, vol: u64) -> Candle {
    bar(day, close, vol, Interval::Day, false)
}

fn rng(symbol: &str, from: u32, to: u32) -> CandleRange {
    CandleRange::new(symbol, Interval::Day, t(from), t(to), false)
}

fn wide(symbol: &str, interval: Interval, adjusted: bool) -> CandleRange {
    CandleRange::new(symbol, interval, t(1), t(31), adjusted)
}

/// Every stored row of the symbol, interval and flag, all fields, whole month.
async fn dump(s: &SqliteStore, symbol: &str, interval: Interval, adjusted: bool) -> Vec<Candle> {
    s.read_candles(&wide(symbol, interval, adjusted))
        .await
        .unwrap()
}

/// All six bystander series: other symbol, other interval, other flag, plus the target.
async fn everything(s: &SqliteStore) -> Vec<Vec<Candle>> {
    let mut all = Vec::new();
    for (sym, iv, adj) in [
        ("ABC", Interval::Day, false),
        ("ABC", Interval::Day, true),
        ("ABC", Interval::Min60, false),
        ("XYZ", Interval::Day, false),
    ] {
        all.push(dump(s, sym, iv, adj).await);
    }
    all
}

async fn seeded() -> SqliteStore {
    let s = SqliteStore::open_in_memory().await.unwrap();
    for sym in ["ABC", "XYZ"] {
        s.write_candles(
            sym,
            &[
                day_bar(5, "50.00", 1),
                day_bar(6, "51.00", 2),
                day_bar(7, "52.00", 3),
            ],
        )
        .await
        .unwrap();
    }
    s.write_candles(
        "ABC",
        &[
            bar(5, "60.00", 4, Interval::Day, true),
            bar(6, "61.00", 5, Interval::Day, true),
        ],
    )
    .await
    .unwrap();
    s.write_candles(
        "ABC",
        &[
            bar(5, "70.00", 6, Interval::Min60, false),
            bar(6, "71.00", 7, Interval::Min60, false),
        ],
    )
    .await
    .unwrap();
    // The target series has rows inside and outside the range 6..=20.
    s.write_candles(
        "ABC",
        &[
            day_bar(2, "1.00", 8),
            day_bar(8, "2.00", 9),
            day_bar(10, "3.00", 10),
            day_bar(25, "4.00", 11),
        ],
    )
    .await
    .unwrap();
    s
}

#[tokio::test]
async fn replace_candles_swaps_the_range_and_keeps_everything_else() {
    let s = seeded().await;
    let before = everything(&s).await;
    let outside_before: Vec<Candle> = dump(&s, "ABC", Interval::Day, false)
        .await
        .into_iter()
        .filter(|c| c.close_time() < t(6) || c.close_time() > t(20))
        .collect();
    assert_eq!(outside_before.len(), 3, "day 2, day 5 and day 25");

    // Fewer rows than stored in the range (6, 7, 8, 10 stored; 2 come back, one new).
    let n = s
        .replace_candles(
            &rng("ABC", 6, 20),
            &[day_bar(8, "200.00", 90), day_bar(9, "201.00", 91)],
        )
        .await
        .unwrap();
    assert_eq!(n, 2);

    let after = dump(&s, "ABC", Interval::Day, false).await;
    let closes: Vec<_> = after
        .iter()
        .map(|c| (c.close_time(), c.close(), c.volume()))
        .collect();
    assert_eq!(
        closes,
        vec![
            (t(2), dec("1.00"), 8),
            (t(5), dec("50.00"), 1),
            (t(8), dec("200.00"), 90),
            (t(9), dec("201.00"), 91),
            (t(25), dec("4.00"), 11),
        ],
        "stale in-range rows (6, 7, 10) gone, rows outside the range kept with every field"
    );
    // Other flag, other interval, other symbol: identical to the last field.
    let now = everything(&s).await;
    assert_eq!(now[1..], before[1..]);
    // The marker follows the data.
    assert_eq!(
        s.last_candle_ts("ABC", Interval::Day, false).await.unwrap(),
        Some(t(25))
    );
}

#[tokio::test]
async fn replace_candles_marker_follows_when_the_newest_row_was_replaced() {
    let s = seeded().await;
    s.replace_candles(&rng("ABC", 6, 30), &[day_bar(9, "5.00", 1)])
        .await
        .unwrap();
    assert_eq!(
        s.last_candle_ts("ABC", Interval::Day, false).await.unwrap(),
        Some(t(9)),
        "the day-25 row was in range and is gone"
    );
}

#[tokio::test]
async fn replace_candles_refuses_each_bad_batch_with_conflict_and_changes_nothing() {
    let s = seeded().await;
    let before = everything(&s).await;
    let range = rng("ABC", 6, 20);
    let cases: Vec<(&str, Vec<Candle>)> = vec![
        ("empty batch", vec![]),
        (
            "mixed interval",
            vec![
                day_bar(8, "9.00", 1),
                bar(9, "9.00", 1, Interval::Min60, false),
            ],
        ),
        (
            "mixed flag",
            vec![
                day_bar(8, "9.00", 1),
                bar(9, "9.00", 1, Interval::Day, true),
            ],
        ),
        (
            "whole batch on the other flag",
            vec![bar(8, "9.00", 1, Interval::Day, true)],
        ),
        (
            "whole batch on the other interval",
            vec![bar(8, "9.00", 1, Interval::Min60, false)],
        ),
        (
            "bar before the range",
            vec![day_bar(8, "9.00", 1), day_bar(3, "9.00", 1)],
        ),
        (
            "bar after the range",
            vec![day_bar(8, "9.00", 1), day_bar(21, "9.00", 1)],
        ),
        (
            "duplicate close time",
            vec![day_bar(8, "9.00", 1), day_bar(8, "9.50", 2)],
        ),
        (
            "out of order",
            vec![day_bar(9, "9.00", 1), day_bar(8, "9.00", 1)],
        ),
    ];
    for (name, batch) in cases {
        let err = s.replace_candles(&range, &batch).await.unwrap_err();
        assert!(matches!(err, RepoError::Conflict), "{name}: {err:?}");
        assert_eq!(everything(&s).await, before, "{name}: nothing changed");
    }
}

#[tokio::test]
async fn replace_candles_failed_swap_rolls_back_the_delete_and_every_insert() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("c.db");
    let s = SqliteStore::open(&path).await.unwrap();
    s.write_candles(
        "ABC",
        &[
            day_bar(6, "51.00", 2),
            day_bar(7, "52.00", 3),
            day_bar(30, "9.00", 4),
        ],
    )
    .await
    .unwrap();
    let before = dump(&s, "ABC", Interval::Day, false).await;
    let mut raw = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    // The trigger rejects the third row of the batch, after the delete and two inserts ran.
    sqlx::query(
        "CREATE TRIGGER no_999 BEFORE INSERT ON candles WHEN NEW.volume = 999 \
         BEGIN SELECT RAISE(ABORT, 'boom'); END",
    )
    .execute(&mut raw)
    .await
    .unwrap();
    let batch = [
        day_bar(8, "1.00", 1),
        day_bar(9, "1.00", 2),
        day_bar(10, "1.00", 999),
    ];
    assert!(s.replace_candles(&rng("ABC", 6, 20), &batch).await.is_err());
    assert_eq!(dump(&s, "ABC", Interval::Day, false).await, before);
    assert_eq!(
        s.last_candle_ts("ABC", Interval::Day, false).await.unwrap(),
        Some(t(30))
    );
}

#[tokio::test]
async fn replace_candles_hostile_symbol_is_data_and_touches_only_itself() {
    let s = seeded().await;
    let evil = "A'; DROP TABLE candles; --";
    s.write_candles(evil, &[day_bar(8, "5.00", 1)])
        .await
        .unwrap();
    let before = everything(&s).await;
    s.replace_candles(&rng(evil, 1, 31), &[day_bar(9, "6.00", 2)])
        .await
        .unwrap();
    assert_eq!(everything(&s).await, before);
    let got = dump(&s, evil, Interval::Day, false).await;
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].close(), dec("6.00"));
}

#[tokio::test]
async fn replace_candles_into_an_unknown_series_just_writes_it() {
    let s = SqliteStore::open_in_memory().await.unwrap();
    let n = s
        .replace_candles(&rng("NEW", 1, 31), &[day_bar(8, "5.00", 1)])
        .await
        .unwrap();
    assert_eq!(n, 1);
    assert_eq!(dump(&s, "NEW", Interval::Day, false).await.len(), 1);
}
