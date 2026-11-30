//! F10 slice 10 / 2b acceptance (AC-17, AC-42): the production start refuses a database whose
//! session events disagree with the ledger or the audit log, and writes nothing.
//! `runtime::start` only builds the runtime: nothing binds and no broker or feed is wired.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;

use bazaar_core::calendar::MarketCalendar;
use bazaar_core::config::{CalendarConfig, load};
use bazaar_core::testutil::FakeClock;
use bazaar_server::runtime::{Runtime, StartError, start};
use chrono::TimeZone;
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;

const RISK: &str = include_str!("../../../fixtures/config/risk.toml");

async fn boot(db: &Path) -> Result<Runtime, StartError> {
    let config = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
    let calendar = MarketCalendar::from_config(&load::<CalendarConfig>(&config).unwrap());
    let now = chrono_tz::Asia::Kolkata.with_ymd_and_hms(2026, 11, 19, 11, 0, 0);
    let clock = Arc::new(FakeClock::at(now.unwrap()));
    start(db, RISK, &config, clock, calendar).await
}

/// After a fresh-install start and a second one (the control: a good database starts), forges
/// rows and starts again. The refusal must be paper setup reading corrupt data, writing nothing.
async fn assert_startup_refused(case: &str, forge: &[&'static str]) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("x.db");
    for run in ["fresh install", "restart"] {
        let started = boot(&db).await;
        assert!(started.is_ok(), "{case}: {run}: {:?}", started.err());
    }
    let pool = SqlitePool::connect_with(SqliteConnectOptions::new().filename(&db)).await;
    let pool = pool.unwrap();
    for &sql in forge {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
    let rows = "SELECT (SELECT COUNT(*) FROM paper_ledger), (SELECT COUNT(*) FROM audit_log), \
                (SELECT COUNT(*) FROM paper_session_events)";
    let before: (i64, i64, i64) = sqlx::query_as(rows).fetch_one(&pool).await.unwrap();
    match boot(&db).await {
        Err(StartError::Paper(why)) => {
            assert!(why.contains("stored data is corrupt"), "{case}: {why}");
        }
        Err(other) => panic!("{case}: refused by another rule: {other}"),
        Ok(_) => panic!("{case}: startup was not refused"),
    }
    let after: (i64, i64, i64) = sqlx::query_as(rows).fetch_one(&pool).await.unwrap();
    assert_eq!(after, before, "{case}: wrote a row");
}

const EPOCH_2: &str = "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) \
                       VALUES (2, 'opening', '1', '2026-11-19T11:00:00+05:30')";

#[tokio::test]
async fn session_events_inconsistent_with_ledger_is_corrupt_ac17_startup() {
    assert_startup_refused("epoch without opened", &[EPOCH_2]).await;
}

#[tokio::test]
async fn session_event_without_audit_row_is_corrupt_ac42_startup() {
    let event = "INSERT INTO paper_session_events VALUES (NULL, 2, 'opened', 't', 'tester', 999)";
    assert_startup_refused("no audit row", &[EPOCH_2, event]).await;
}
