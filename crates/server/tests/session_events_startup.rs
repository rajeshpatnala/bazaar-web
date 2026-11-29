//! F10 slice 10 / 2b acceptance (AC-16, AC-17, AC-42): the production start refuses a database
//! whose session events disagree with the ledger or the audit log, and writes nothing.
//! `runtime::start` only builds the runtime: nothing binds and no broker or quote feed is wired.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use bazaar_core::calendar::MarketCalendar;
use bazaar_core::config::{CalendarConfig, load};
use bazaar_core::ports::{AuditDraft, AuditRepo};
use bazaar_core::testutil::FakeClock;
use bazaar_execution::audit::chain_hash;
use bazaar_server::runtime::{Runtime, StartError, start};
use bazaar_store::SqliteStore;
use chrono::TimeZone;
use chrono_tz::Asia::Kolkata;
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

const RISK: &str = include_str!("../../../fixtures/config/risk.toml");
const TS: &str = "2026-11-19T11:00:00+05:30";

async fn boot(db: &Path) -> Result<Runtime, StartError> {
    let config: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
    let calendar = MarketCalendar::from_config(&load::<CalendarConfig>(&config).unwrap());
    let clock = Arc::new(FakeClock::at(
        Kolkata.with_ymd_and_hms(2026, 11, 19, 11, 0, 0).unwrap(),
    ));
    start(db, RISK, &config, clock, calendar).await
}

async fn raw_pool(path: &Path) -> SqlitePool {
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(path))
        .await
        .unwrap()
}

/// A database after one fresh-install start.
async fn installed() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("x.db");
    let first = boot(&db).await;
    assert!(first.is_ok(), "fresh install: {:?}", first.err());
    drop(first);
    (dir, db)
}

/// A correctly chained audit row, so the chain check at open cannot be what refuses.
async fn audit(db: &Path, kind: &str, payload: &str) -> i64 {
    let store = SqliteStore::open(db).await.unwrap();
    let draft = AuditDraft {
        ts_ist_rfc3339: TS.to_owned(),
        actor: "tester".to_owned(),
        kind: kind.to_owned(),
        payload: payload.to_owned(),
    };
    let row = AuditRepo::append(&store, draft, chain_hash).await.unwrap();
    i64::try_from(row.seq).unwrap()
}

async fn event(pool: &SqlitePool, session: i64, event: &'static str, audit_seq: i64) {
    sqlx::query(
        "INSERT INTO paper_session_events (session, event, ts_ist, actor, audit_seq) \
         VALUES (?, ?, ?, 'tester', ?)",
    )
    .bind(session)
    .bind(event)
    .bind(TS)
    .bind(audit_seq)
    .execute(pool)
    .await
    .unwrap();
}

async fn opening_line(pool: &SqlitePool, epoch: i64) {
    sqlx::query(
        "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) \
         VALUES (?, 'opening', '250000', ?)",
    )
    .bind(epoch)
    .bind(TS)
    .execute(pool)
    .await
    .unwrap();
}

async fn dump(pool: &SqlitePool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT 'L ' || quote(id) || quote(epoch) || quote(kind) || quote(amount) \
           FROM paper_ledger \
         UNION ALL SELECT 'E ' || quote(id) || quote(session) || quote(event) || \
           quote(audit_seq) FROM paper_session_events \
         UNION ALL SELECT 'A ' || quote(seq) || quote(kind) || quote(payload) FROM audit_log",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Startup stops in paper setup because the ledger read is corrupt, and no row changes.
async fn assert_startup_refused(db: &Path, case: &str) {
    let pool = raw_pool(db).await;
    let before = dump(&pool).await;
    match boot(db).await {
        Err(StartError::Paper(why)) => {
            assert!(why.contains("stored data is corrupt"), "{case}: {why}");
        }
        Err(other) => panic!("{case}: refused by another rule: {other}"),
        Ok(_) => panic!("{case}: startup was not refused"),
    }
    assert_eq!(dump(&pool).await, before, "{case}: wrote or repaired a row");
}

#[tokio::test]
async fn ac16_ac42_fresh_install_restarts() {
    let (_dir, db) = installed().await;
    for run in ["second start", "third start"] {
        let again = boot(&db).await;
        assert!(again.is_ok(), "{run}: {:?}", again.err());
    }
}

#[tokio::test]
async fn session_events_inconsistent_with_ledger_is_corrupt_ac17_startup_orphan_event() {
    let (_dir, db) = installed().await;
    let seq = audit(&db, "paper_reset", r#"{"epoch":2}"#).await;
    event(&raw_pool(&db).await, 2, "opened", seq).await;
    assert_startup_refused(&db, "event above the max epoch").await;
}

#[tokio::test]
async fn session_events_inconsistent_with_ledger_is_corrupt_ac17_startup_missing_opened() {
    let (_dir, db) = installed().await;
    opening_line(&raw_pool(&db).await, 2).await;
    assert_startup_refused(&db, "epoch without opened").await;
}

#[tokio::test]
async fn session_event_without_audit_row_is_corrupt_ac42_startup() {
    for (case, link) in [
        ("no audit row", None),
        ("wrong kind", Some(("approve", r#"{"epoch":2}"#))),
        ("wrong session", Some(("paper_reset", r#"{"epoch":1}"#))),
    ] {
        let (_dir, db) = installed().await;
        let seq = match link {
            Some((kind, payload)) => audit(&db, kind, payload).await,
            None => 999,
        };
        let pool = raw_pool(&db).await;
        opening_line(&pool, 2).await;
        event(&pool, 2, "opened", seq).await;
        assert_startup_refused(&db, case).await;
    }
}

#[tokio::test]
async fn session_event_without_audit_row_is_corrupt_ac42_startup_resumed() {
    let (_dir, db) = installed().await;
    let seq = audit(&db, "paper_reset", r#"{"epoch":1}"#).await;
    event(&raw_pool(&db).await, 1, "resumed", seq).await;
    assert_startup_refused(&db, "resumed").await;
}
