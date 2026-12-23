//! F9E 14b developer guard tests (pre-PR findings): read guards and a reused-rowid replace.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use bazaar_core::backtest_run::{
    BacktestRunInput, BacktestRunRecord, BacktestRunRepo, ChargesRange, CostBasis, FoldRow,
    InstrumentBasis, InstrumentRow, Pooled, RunInterval, RunKind, UniverseSource, Verdict,
    WorstDrawdown,
};
use bazaar_core::evidence::UniverseBasis;
use bazaar_core::ports::RepoError;
use bazaar_core::testutil::FakeClock;
use bazaar_store::SqliteStore;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{AssertSqlSafe, SqlitePool};

const TEXT: &str = "k=1";

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

fn sha(t: &str) -> String {
    use std::fmt::Write;
    Sha256::digest(t.as_bytes())
        .iter()
        .fold(String::new(), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

fn record(verdict: Verdict) -> BacktestRunRecord {
    build(input(verdict))
}

fn build(input: BacktestRunInput) -> BacktestRunRecord {
    let clock = FakeClock::at(Kolkata.with_ymd_and_hms(2026, 12, 8, 9, 0, 0).unwrap());
    make_record(input, &clock).unwrap()
}

fn input(verdict: Verdict) -> BacktestRunInput {
    let fold = |i: u32, f: NaiveDate, t: NaiveDate| FoldRow {
        index: i,
        oos_from: f,
        oos_to: t,
        trades: 5,
        net_before_charges: Decimal::new(100, 0),
        net_after_charges: Decimal::new(90, 0),
    };
    BacktestRunInput {
        strategy_id: "orb".into(),
        strategy_version: 1,
        params_text: TEXT.into(),
        params_sha256: sha(TEXT),
        kind: RunKind::WalkForward,
        interval: RunInterval::Day,
        data_from: d(2022, 1, 3),
        data_to: d(2026, 12, 4),
        universe: "u".into(),
        universe_source: UniverseSource::ConfigNamed { name: "u".into() },
        universe_members: vec![101],
        universe_sha256: sha("101"),
        universe_basis: UniverseBasis::CurrentMembers,
        instrument_rows: vec![InstrumentRow {
            token: 101,
            trades: 10,
            net_after_charges: Decimal::new(180, 0),
            sum_r: Decimal::ZERO,
        }],
        cost_basis: CostBasis::Dated,
        instrument_basis: InstrumentBasis::AsOf,
        charges_config_sha256: "b".repeat(64),
        backtest_config_sha256: "c".repeat(64),
        charges: ChargesRange::Range {
            from: d(2026, 1, 5),
            to: d(2026, 11, 20),
        },
        trials: 2,
        folds: vec![
            fold(0, d(2024, 1, 1), d(2024, 6, 28)),
            fold(1, d(2024, 7, 1), d(2024, 12, 31)),
        ],
        pooled: Pooled {
            trades: 10,
            net_before_charges: Decimal::new(200, 0),
            net_after_charges: Decimal::new(180, 0),
            profit_factor: None,
            expectancy_r: None,
            distinct_entry_dates: 1,
            skipped: 0,
            order_cap_skips: 0,
            worst_drawdown: None,
        },
        verdict,
    }
}

async fn setup() -> (tempfile::TempDir, SqliteStore, SqlitePool) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let store = SqliteStore::open(&path).await.unwrap();
    let raw = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    store
        .insert_run(&record(Verdict::Pass {
            basis: CostBasis::Dated,
        }))
        .await
        .unwrap();
    (dir, store, raw)
}

async fn exec(raw: &SqlitePool, sql: &str) -> Result<(), sqlx::Error> {
    sqlx::query(AssertSqlSafe(sql.to_string()))
        .execute(raw)
        .await
        .map(|_| ())
}

/// Damage a stored row (update triggers dropped, so the read guard is what is tested).
async fn read_after(sql: &str) -> Result<Option<BacktestRunRecord>, RepoError> {
    let (_dir, store, raw) = setup().await;
    exec(&raw, "DROP TRIGGER backtest_runs_no_update")
        .await
        .unwrap();
    exec(&raw, "DROP TRIGGER backtest_verdicts_no_update")
        .await
        .unwrap();
    let r = sqlx::query(AssertSqlSafe(sql.to_string()))
        .execute(&raw)
        .await
        .unwrap();
    assert!(r.rows_affected() >= 1, "damage did not land: {sql}");
    store.latest_assessed("orb", 1, &sha(TEXT)).await
}

#[tokio::test]
async fn created_at_with_another_offset_is_corrupt() {
    let r = read_after("UPDATE backtest_runs SET created_at = '2026-12-08T09:00:00+00:00'").await;
    assert!(matches!(r, Err(RepoError::Corrupt)), "{r:?}");
}

#[tokio::test]
async fn non_plain_decimal_text_is_corrupt() {
    for bad in [
        "+1",
        "1_000",
        "0.00000000000000000000000000001",
        "1e3",
        " 1",
    ] {
        let r = read_after(&format!(
            "UPDATE backtest_runs SET pooled_net_after_charges = '{bad}'"
        ))
        .await;
        assert!(matches!(r, Err(RepoError::Corrupt)), "{bad}: {r:?}");
    }
}

#[tokio::test]
async fn inconsistent_not_assessed_verdict_is_corrupt_not_skipped() {
    // The verdict text says not_assessed but a basis is still set: not a well-formed NotAssessed
    // row, so the newest run reads as Corrupt and is never skipped for an older one.
    let r = read_after("UPDATE backtest_verdicts SET verdict = 'not_assessed'").await;
    assert!(matches!(r, Err(RepoError::Corrupt)), "{r:?}");
}

#[tokio::test]
async fn plain_not_assessed_with_basis_or_reasons_is_corrupt_not_skipped() {
    // Older WF Pass (run 1), newer plain run (run 2). Only a clean NotAssessed row is skipped:
    // with a basis or reasons set it must read as Corrupt, never fall back to the older Pass.
    for set in ["basis = 'dated'", "reasons = '[]'"] {
        let (_dir, store, raw) = setup().await;
        let mut plain = input(Verdict::NotAssessed);
        plain.kind = RunKind::Plain;
        plain.folds = vec![];
        plain.pooled.worst_drawdown = Some(WorstDrawdown {
            token: 101,
            max_drawdown: rust_decimal::Decimal::ONE,
            max_drawdown_pct: rust_decimal::Decimal::ONE,
        });
        store.insert_run(&build(plain)).await.unwrap();
        exec(&raw, "DROP TRIGGER backtest_verdicts_no_update")
            .await
            .unwrap();
        exec(
            &raw,
            &format!("UPDATE backtest_verdicts SET {set} WHERE run_id = 2"),
        )
        .await
        .unwrap();
        let r = store.latest_assessed("orb", 1, &sha(TEXT)).await;
        assert!(matches!(r, Err(RepoError::Corrupt)), "{set}: {r:?}");
    }
}

#[tokio::test]
async fn unknown_stored_text_is_corrupt() {
    for set in [
        "instrument_basis = 'bogus'",
        "interval = 'bogus'",
        "charges_kind = 'bogus'",
        // 'none' must come with no dates; the stored range dates are still set.
        "charges_kind = 'none'",
    ] {
        let r = read_after(&format!("UPDATE backtest_runs SET {set}")).await;
        assert!(matches!(r, Err(RepoError::Corrupt)), "{set}: {r:?}");
    }
}

#[tokio::test]
async fn replace_by_reused_rowid_is_refused() {
    let (_dir, _store, raw) = setup().await;
    let e = exec(
        &raw,
        "INSERT OR REPLACE INTO backtest_folds (rowid, run_id, fold_index, oos_from, oos_to, \
         trades, net_before_charges, net_after_charges) \
         VALUES (1, 99, 7, '2025-01-01', '2025-02-01', 1, '1', '1')",
    )
    .await
    .expect_err("a reused rowid must be refused")
    .to_string();
    assert!(e.contains("backtest_folds is append-only"), "{e}");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM backtest_folds WHERE run_id = 1")
        .fetch_one(&raw)
        .await
        .unwrap();
    assert_eq!(n, 2);
}

#[tokio::test]
async fn walk_forward_not_assessed_newest_is_corrupt_not_skipped() {
    // Older WF Pass (run 1), newer WF run (run 2) whose verdict row is rewritten to a clean
    // not_assessed. Only plain runs may be NotAssessed, so the newest is Corrupt, never skipped.
    let (_dir, store, raw) = setup().await;
    let pass = Verdict::Pass {
        basis: CostBasis::Dated,
    };
    store.insert_run(&record(pass)).await.unwrap();
    exec(&raw, "DROP TRIGGER backtest_verdicts_no_update")
        .await
        .unwrap();
    exec(
        &raw,
        "UPDATE backtest_verdicts SET verdict = 'not_assessed', basis = NULL, reasons = NULL \
         WHERE run_id = 2",
    )
    .await
    .unwrap();
    let r = store.latest_assessed("orb", 1, &sha(TEXT)).await;
    assert!(matches!(r, Err(RepoError::Corrupt)), "{r:?}");
}

/// 16b2 (AC-91): a walk-forward record is built only by `new_walk_forward`, a plain one by `new`.
/// Fixtures keep calling this one name; the constructor follows the input's kind.
fn make_record(
    i: bazaar_core::backtest_run::BacktestRunInput,
    clock: &dyn bazaar_core::clock::Clock,
) -> Result<bazaar_core::backtest_run::BacktestRunRecord, bazaar_core::backtest_run::RunRecordError>
{
    if i.kind == bazaar_core::backtest_run::RunKind::WalkForward {
        bazaar_core::backtest_run::BacktestRunRecord::new_walk_forward(i, clock)
    } else {
        bazaar_core::backtest_run::BacktestRunRecord::new(i, clock)
    }
}
