//! F10 slice 10 / 5a2r acceptance (AC-78 (a), (e), (f)): the `LedgerBlockRepo` SQLite adapter on
//! the append-only `ledger_block_events` table. A raised block survives closing and reopening the
//! same file; UPDATE and DELETE are refused.
//!
//! Names assumed: `LedgerBlockRepo::get(&self) -> Result<bool, RepoError>` and
//! `raise(&self, order_id: u128, rule: &str, at_ns: i64) -> Result<(), RepoError>` on
//! `SqliteStore`; table `ledger_block_events` with a text column `actor` (value `engine`); the
//! append-only trigger message names the table and says "append-only" (as `kill_switch_events`).
//! The migration number is the next free one (0015 is taken by `recommendation_snapshots`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::path::Path;

use bazaar_core::ports::LedgerBlockRepo;
use bazaar_store::SqliteStore;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{AssertSqlSafe, SqlitePool};

async fn raw_pool(path: &Path) -> SqlitePool {
    let opts = SqliteConnectOptions::new().filename(path);
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .unwrap()
}

async fn run(pool: &SqlitePool, sql: &str) -> Result<u64, String> {
    sqlx::query(AssertSqlSafe(sql.to_owned()))
        .execute(pool)
        .await
        .map(|r| r.rows_affected())
        .map_err(|e| e.to_string())
}

async fn count(pool: &SqlitePool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM ledger_block_events")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Every column of every row as one text line each, whatever the column names are.
async fn dump(pool: &SqlitePool) -> Vec<String> {
    let cols: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('ledger_block_events')")
            .fetch_all(pool)
            .await
            .unwrap();
    let expr = cols
        .iter()
        .map(|c| format!("quote({c})"))
        .collect::<Vec<_>>()
        .join(" || ' ' || ");
    sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT {expr} FROM ledger_block_events ORDER BY rowid"
    )))
    .fetch_all(pool)
    .await
    .unwrap()
}

/// AC-78 (a), (e): empty means no block; a raise survives reopening the same file, with actor
/// `engine` and the rule's fixed code as given; a second raise is a second event, one block.
#[tokio::test]
async fn ac78_ledger_block_raise_survives_reopen_in_the_same_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    {
        let s = SqliteStore::open(&path).await.unwrap();
        assert_eq!(
            LedgerBlockRepo::get(&s).await,
            Ok(false),
            "empty = no block"
        );
        assert_eq!(
            LedgerBlockRepo::raise(&s, 7, "stale_epoch", 1_000).await,
            Ok(())
        );
        assert_eq!(LedgerBlockRepo::get(&s).await, Ok(true));
    }
    let s = SqliteStore::open(&path).await.unwrap();
    assert_eq!(LedgerBlockRepo::get(&s).await, Ok(true), "survives reopen");
    let raw = raw_pool(&path).await;
    let rows = dump(&raw).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].contains("'engine'"), "{rows:?}");
    assert!(rows[0].contains("'stale_epoch'"), "{rows:?}");
    assert!(rows[0].contains("1000"), "{rows:?}");

    // A second refusal: a second event, still one answer.
    assert_eq!(
        LedgerBlockRepo::raise(&s, 8, "charges", 2_000).await,
        Ok(())
    );
    assert_eq!(count(&raw).await, 2);
    assert_eq!(LedgerBlockRepo::get(&s).await, Ok(true));
    drop(s);
    let s = SqliteStore::open(&path).await.unwrap();
    assert_eq!(LedgerBlockRepo::get(&s).await, Ok(true));
    assert_eq!(count(&raw).await, 2, "reopen adds and drops nothing");
}

/// AC-78 (f): UPDATE and DELETE are refused whatever the row, naming the table, and leave every
/// row as it was; an UPDATE that changes nothing is refused too (the trigger fires per statement
/// on each row), and the block stays up.
#[tokio::test]
async fn ac78_ledger_block_events_append_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let s = SqliteStore::open(&path).await.unwrap();
    LedgerBlockRepo::raise(&s, 1, "no_position", 10)
        .await
        .unwrap();
    LedgerBlockRepo::raise(&s, 2, "corrupt", 20).await.unwrap();
    let raw = raw_pool(&path).await;
    let before = dump(&raw).await;
    assert_eq!(before.len(), 2);

    for sql in [
        "UPDATE ledger_block_events SET actor = 'someone'",
        "UPDATE ledger_block_events SET actor = actor",
        "UPDATE ledger_block_events SET actor = 'x' WHERE rowid = 1",
        "DELETE FROM ledger_block_events",
        "DELETE FROM ledger_block_events WHERE rowid = 2",
    ] {
        let err = run(&raw, sql).await.expect_err(sql);
        assert!(
            err.contains("ledger_block_events is append-only"),
            "{sql}: {err}"
        );
        assert_eq!(dump(&raw).await, before, "{sql}");
    }
    // REPLACE of an existing row would delete it without the DELETE trigger: it must not remove one.
    let _ = run(
        &raw,
        "INSERT OR REPLACE INTO ledger_block_events (rowid, actor) VALUES (1, 'x')",
    )
    .await;
    assert_eq!(
        dump(&raw).await,
        before,
        "a REPLACE must not rewrite an event"
    );
    assert_eq!(LedgerBlockRepo::get(&s).await, Ok(true));
}
