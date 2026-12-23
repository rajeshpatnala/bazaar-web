//! `SqliteStore::open_read_only` (F9E-evidence 15b0a, AC-102): reads work, every write fails, a
//! missing file is never created and a database whose applied migrations are not exactly this
//! build's is `RepoError::Schema`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use bazaar_core::ports::{CandleSink, CandleSource, RepoError};
use bazaar_store::SqliteStore;
use common::{at, range};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};

#[tokio::test]
async fn reads_work_and_every_write_fails() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.db");
    let rw = SqliteStore::open(&path).await.unwrap();
    rw.write_candles("ABC", &common::fixture_candles())
        .await
        .unwrap();
    drop(rw);
    // `drop` does not wait for the writer's pool to close, and the closing connection may still
    // checkpoint the WAL into s.db. SqliteStore has no close(), so settle the file explicitly:
    // a TRUNCATE checkpoint from our own connection waits (busy timeout) for the writer and
    // leaves an empty WAL, so nothing is left for the late close to write. No sleeps.
    let pool = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(&path)
            .busy_timeout(std::time::Duration::from_secs(10)),
    )
    .await
    .unwrap();
    let row: (i64, i64, i64) = sqlx::query_as("PRAGMA wal_checkpoint(TRUNCATE)")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row.0, 0, "checkpoint was blocked");
    pool.close().await;
    let before = std::fs::read(&path).unwrap();
    let ro = SqliteStore::open_read_only(&path).await.unwrap();
    let r = range("ABC", at(9, 0), at(15, 30), false);
    assert_eq!(
        ro.read_candles(&r).await.unwrap(),
        common::fixture_candles()
    );
    // A write to a new symbol and a write that would add to an existing one both fail.
    for sym in ["XYZ", "ABC"] {
        assert!(
            ro.write_candles(sym, &common::fixture_candles())
                .await
                .is_err(),
            "write for {sym} succeeded through a read-only open"
        );
    }
    // A failed write left nothing behind: reads see no new symbol, the file is byte-identical.
    assert_eq!(
        ro.read_candles(&range("XYZ", at(9, 0), at(15, 30), false))
            .await
            .unwrap(),
        vec![]
    );
    assert_eq!(
        ro.read_candles(&r).await.unwrap(),
        common::fixture_candles()
    );
    drop(ro);
    assert_eq!(std::fs::read(&path).unwrap(), before, "file changed");
}

#[tokio::test]
async fn a_missing_file_is_not_created() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nope/s.db");
    assert!(SqliteStore::open_read_only(&path).await.is_err());
    assert!(!dir.path().join("nope").exists());
    let path = dir.path().join("s.db");
    assert!(SqliteStore::open_read_only(&path).await.is_err());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn an_unmigrated_database_is_a_schema_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.db");
    // An empty file: no migration table at all.
    std::fs::write(&path, b"").unwrap();
    assert_eq!(
        SqliteStore::open_read_only(&path).await.unwrap_err(),
        RepoError::Schema
    );
    assert_eq!(std::fs::metadata(&path).unwrap().len(), 0, "file written");

    // "Exactly this build's": one migration missing, and one extra, are each refused.
    for (name, sql) in [
        (
            "missing",
            "DELETE FROM _sqlx_migrations WHERE version = (SELECT MAX(version) FROM _sqlx_migrations)",
        ),
        (
            "extra",
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
             VALUES (999999999, 'future', 1, x'00', 0)",
        ),
        (
            "failed",
            "UPDATE _sqlx_migrations SET success = 0 WHERE version = (SELECT MAX(version) FROM _sqlx_migrations)",
        ),
    ] {
        let p = dir.path().join(format!("{name}.db"));
        drop(SqliteStore::open(&p).await.unwrap());
        let pool = SqlitePool::connect_with(SqliteConnectOptions::new().filename(&p))
            .await
            .unwrap();
        sqlx::query(sql).execute(&pool).await.unwrap();
        pool.close().await;
        assert_eq!(
            SqliteStore::open_read_only(&p).await.unwrap_err(),
            RepoError::Schema,
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_fully_migrated_database_opens() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("ok.db");
    drop(SqliteStore::open(&p).await.unwrap());
    assert!(SqliteStore::open_read_only(&p).await.is_ok());
}
