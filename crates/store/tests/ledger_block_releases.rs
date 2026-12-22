//! F10 slice 10 / 5a3c acceptance (AC-82, AC-80 b): the owner's release of the ledger-refused
//! block on the new append-only `ledger_block_releases` table (migration 0018).
//!
//! Names assumed: `LedgerBlockRepo::release(&self, actor: &str, reason: &str, through_id: i64,
//! at_ns: i64) -> Result<(), RepoError>` on `SqliteStore` (the store builds the audit row of kind
//! `ledger_block_released` itself; the port has no chain argument); a refused reason is
//! `RepoError::Other` (as a refused rule in `raise`); a stale `through_id`, a release with no
//! raise and a repeat release are `RepoError::Conflict`; table columns `id`, `through_id`,
//! `actor`, `reason`, `at_ns`, `audit_seq` (the actor stored as given); trigger messages say
//! "ledger_block_releases is append-only".
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::path::Path;

use bazaar_core::ports::{LedgerBlockRepo, RepoError};
use bazaar_store::SqliteStore;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{AssertSqlSafe, SqlitePool};

const OWNER: &str = "owner";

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

async fn count(pool: &SqlitePool, table: &str) -> i64 {
    sqlx::query_scalar(AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Every column of every row of `table` as one text line each, whatever the column names are.
async fn dump(pool: &SqlitePool, table: &str) -> Vec<String> {
    let cols: Vec<String> = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT name FROM pragma_table_info('{table}')"
    )))
    .fetch_all(pool)
    .await
    .unwrap();
    let expr = cols
        .iter()
        .map(|c| format!("quote({c})"))
        .collect::<Vec<_>>()
        .join(" || ' ' || ");
    sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT {expr} FROM {table} ORDER BY rowid"
    )))
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Everything a refused release must leave alone: block events, releases, audit rows.
async fn world(pool: &SqlitePool) -> (Vec<String>, Vec<String>, Vec<String>) {
    (
        dump(pool, "ledger_block_events").await,
        dump(pool, "ledger_block_releases").await,
        dump(pool, "audit_log").await,
    )
}

async fn fresh() -> (tempfile::TempDir, std::path::PathBuf, SqliteStore) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let s = SqliteStore::open(&path).await.unwrap();
    (dir, path, s)
}

/// AC-82: the release is a row with its audit row, `get` answers down, the block events are
/// untouched, and all of it survives closing and reopening the same file.
#[tokio::test]
async fn owner_release_lowers_block_and_survives_restart() {
    let (_dir, path, s) = fresh().await;
    s.raise(7, "stale_epoch", 1_000).await.unwrap();
    s.raise(8, "charges", 2_000).await.unwrap();
    assert_eq!(s.get().await, Ok(true));
    let raw = raw_pool(&path).await;
    let events = dump(&raw, "ledger_block_events").await;
    let audit_before = count(&raw, "audit_log").await;

    assert_eq!(
        s.release(OWNER, "checked the books", 2, 5_000).await,
        Ok(())
    );
    assert_eq!(s.get().await, Ok(false), "down once released");
    drop(s);
    let s = SqliteStore::open(&path).await.unwrap();
    assert_eq!(s.get().await, Ok(false), "stays down after a restart");

    // The release row: every field as given; its audit_seq links one audit row of the new kind.
    let rows: Vec<(i64, String, String, i64, i64)> = sqlx::query_as(
        "SELECT through_id, actor, reason, at_ns, audit_seq FROM ledger_block_releases",
    )
    .fetch_all(&raw)
    .await
    .unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let (through_id, actor, reason, at_ns, audit_seq) = rows[0].clone();
    assert_eq!(
        (through_id, actor.as_str(), reason.as_str(), at_ns),
        (2, OWNER, "checked the books", 5_000)
    );
    assert_eq!(
        count(&raw, "audit_log").await,
        audit_before + 1,
        "one audit row"
    );
    let kind: String = sqlx::query_scalar("SELECT kind FROM audit_log WHERE seq = ?")
        .bind(audit_seq)
        .fetch_one(&raw)
        .await
        .unwrap();
    assert_eq!(kind, "ledger_block_released");
    // No raise row was touched, none added.
    assert_eq!(dump(&raw, "ledger_block_events").await, events);
}

/// AC-82: a raise after the release puts the block up again, and that survives a restart; a
/// later release must name the new highest id.
#[tokio::test]
async fn raise_after_release_blocks_again() {
    let (_dir, path, s) = fresh().await;
    s.raise(1, "no_position", 10).await.unwrap();
    s.release(OWNER, "first look", 1, 20).await.unwrap();
    assert_eq!(s.get().await, Ok(false));
    s.raise(2, "charges", 30).await.unwrap();
    assert_eq!(
        s.get().await,
        Ok(true),
        "a raise above through_id blocks again"
    );
    drop(s);
    let s = SqliteStore::open(&path).await.unwrap();
    assert_eq!(s.get().await, Ok(true), "still up after a restart");
    // The old view (through_id 1) no longer matches the highest raise id (2).
    assert_eq!(
        s.release(OWNER, "old view", 1, 40).await,
        Err(RepoError::Conflict)
    );
    assert_eq!(s.get().await, Ok(true));
    s.release(OWNER, "second look", 2, 50).await.unwrap();
    assert_eq!(s.get().await, Ok(false));
    // Not "any release lowers it for good": a third raise is up again, with two releases kept.
    s.raise(3, "corrupt", 60).await.unwrap();
    assert_eq!(s.get().await, Ok(true));
    let raw = raw_pool(&path).await;
    assert_eq!(count(&raw, "ledger_block_releases").await, 2);
}

/// AC-82: only the exact current highest raise id releases; every other view, a release with no
/// raise and a repeat release are `Conflict` and write nothing (no release row, no audit row).
#[tokio::test]
async fn release_with_stale_through_id_is_refused() {
    let (_dir, path, s) = fresh().await;
    let raw = raw_pool(&path).await;

    // No raise at all.
    let before = world(&raw).await;
    for id in [0, 1, -1] {
        assert_eq!(
            s.release(OWNER, "nothing", id, 5).await,
            Err(RepoError::Conflict),
            "{id}"
        );
    }
    assert_eq!(world(&raw).await, before, "no raise: nothing written");

    // Two raises: below, above, zero and negative are all stale; only 2 is current.
    s.raise(1, "no_position", 10).await.unwrap();
    s.raise(2, "charges", 20).await.unwrap();
    let before = world(&raw).await;
    for id in [1, 3, 0, -1, i64::MAX] {
        assert_eq!(
            s.release(OWNER, "stale", id, 30).await,
            Err(RepoError::Conflict),
            "{id}"
        );
        assert_eq!(world(&raw).await, before, "{id}: nothing written");
        assert_eq!(s.get().await, Ok(true), "{id}: block stays up");
    }

    // A repeat of an applied release (block already down, no raise above) is refused as well.
    s.release(OWNER, "ok", 2, 40).await.unwrap();
    let before = world(&raw).await;
    assert_eq!(
        s.release(OWNER, "again", 2, 50).await,
        Err(RepoError::Conflict)
    );
    assert_eq!(world(&raw).await, before, "duplicate release writes nothing");
    assert_eq!(count(&raw, "ledger_block_releases").await, 1);
}

/// AC-82 / L4 / L13: the reason is 1..=200 characters of text; empty, 201, control characters
/// and newlines are refused and nothing is written; 1 and 200 characters (counted as chars, not
/// bytes) pass.
#[tokio::test]
async fn release_reason_refuses_control_chars() {
    let (_dir, path, s) = fresh().await;
    s.raise(1, "no_position", 10).await.unwrap();
    let raw = raw_pool(&path).await;
    let before = world(&raw).await;
    let too_long = "x".repeat(201);
    let bad: Vec<&str> = vec![
        "",
        &too_long,
        "a\nb",
        "a\rb",
        "a\tb",
        "a\u{0}b",
        "a\u{7f}b",
        "a\u{1b}[31mb",
        "\n",
        "a\u{85}b",
        "a\u{2028}b",
    ];
    for reason in bad {
        assert_eq!(
            s.release(OWNER, reason, 1, 20).await,
            Err(RepoError::Other),
            "{reason:?}"
        );
        assert_eq!(world(&raw).await, before, "{reason:?}: nothing written");
        assert_eq!(s.get().await, Ok(true));
    }
    // Boundaries pass, each on its own store (a pass lowers the block).
    for ok in [
        "x".to_owned(),
        "x".repeat(200),
        "é".repeat(200),
        "reason with spaces".to_owned(),
    ] {
        let (_d, _p, s) = fresh().await;
        s.raise(1, "no_position", 10).await.unwrap();
        assert_eq!(
            s.release(OWNER, &ok, 1, 20).await,
            Ok(()),
            "{} chars",
            ok.chars().count()
        );
        assert_eq!(s.get().await, Ok(false));
    }
}

/// AC-82 (C6): UPDATE, DELETE and REPLACE on the release table are refused by name and leave
/// every row as it was; the block stays down.
#[tokio::test]
async fn ledger_block_releases_append_only() {
    let (_dir, path, s) = fresh().await;
    s.raise(1, "no_position", 10).await.unwrap();
    s.release(OWNER, "one", 1, 20).await.unwrap();
    s.raise(2, "charges", 30).await.unwrap();
    s.release(OWNER, "two", 2, 40).await.unwrap();
    let raw = raw_pool(&path).await;
    let before = world(&raw).await;
    assert_eq!(before.1.len(), 2);

    for sql in [
        "UPDATE ledger_block_releases SET reason = 'edited'",
        "UPDATE ledger_block_releases SET reason = reason",
        "UPDATE ledger_block_releases SET through_id = 99 WHERE rowid = 1",
        "DELETE FROM ledger_block_releases",
        "DELETE FROM ledger_block_releases WHERE rowid = 2",
    ] {
        let err = run(&raw, sql).await.expect_err(sql);
        assert!(
            err.contains("ledger_block_releases is append-only"),
            "{sql}: {err}"
        );
        assert_eq!(world(&raw).await, before, "{sql}");
    }
    // A REPLACE on a used key would delete the old row without the DELETE trigger.
    let replace = "INSERT OR REPLACE INTO ledger_block_releases \
         (id, through_id, actor, reason, at_ns, audit_seq) VALUES (1, 9, 'owner', 'x', 1, 1)";
    let _ = run(&raw, replace).await;
    assert_eq!(
        world(&raw).await,
        before,
        "a REPLACE must not rewrite a release"
    );
    let plain = "INSERT INTO ledger_block_releases \
         (id, through_id, actor, reason, at_ns, audit_seq) VALUES (1, 9, 'owner', 'x', 1, 1)";
    let err = run(&raw, plain).await.expect_err("key reuse");
    assert!(err.contains("append-only"), "{err}");
    assert_eq!(s.get().await, Ok(false));
}

/// AC-82 (C6): the table has the named columns, all NOT NULL, and the 0017 table keeps its
/// columns and its three append-only triggers (0017 is never edited).
#[tokio::test]
async fn release_table_shape_and_block_events_untouched() {
    let (_dir, path, _s) = fresh().await;
    let raw = raw_pool(&path).await;
    let cols: Vec<(String, i64)> = sqlx::query_as(
        "SELECT name, \"notnull\" FROM pragma_table_info('ledger_block_releases') ORDER BY name",
    )
    .fetch_all(&raw)
    .await
    .unwrap();
    for must in ["actor", "at_ns", "audit_seq", "reason", "through_id"] {
        let c = cols
            .iter()
            .find(|(n, _)| n == must)
            .unwrap_or_else(|| panic!("{must}: {cols:?}"));
        assert_eq!(c.1, 1, "{must} is NOT NULL");
    }
    let events_cols: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM pragma_table_info('ledger_block_events') ORDER BY cid",
    )
    .fetch_all(&raw)
    .await
    .unwrap();
    assert_eq!(events_cols, ["id", "order_id", "rule", "actor", "at_ns"]);
    let triggers: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM sqlite_master WHERE type = 'trigger' \
         AND tbl_name = 'ledger_block_events' ORDER BY name",
    )
    .fetch_all(&raw)
    .await
    .unwrap();
    assert_eq!(
        triggers,
        [
            "ledger_block_events_no_delete",
            "ledger_block_events_no_replace",
            "ledger_block_events_no_update"
        ]
    );
}

/// AC-82 (C1): the release row and its audit row are one transaction. An audit write that fails
/// leaves no release row and the block up; a release-row write that fails leaves no audit row.
#[tokio::test]
async fn release_row_and_audit_row_are_all_or_nothing() {
    let (_dir, path, s) = fresh().await;
    s.raise(1, "no_position", 10).await.unwrap();
    let raw = raw_pool(&path).await;
    // Audit insert fails.
    run(
        &raw,
        "CREATE TRIGGER t_audit_fail BEFORE INSERT ON audit_log \
         WHEN NEW.kind = 'ledger_block_released' BEGIN SELECT RAISE(ABORT, 'audit down'); END",
    )
    .await
    .unwrap();
    let before = world(&raw).await;
    assert!(s.release(OWNER, "will not stick", 1, 20).await.is_err());
    assert_eq!(
        world(&raw).await,
        before,
        "no release row without its audit row"
    );
    assert_eq!(s.get().await, Ok(true), "block still up");
    run(&raw, "DROP TRIGGER t_audit_fail").await.unwrap();

    // Release-row insert fails.
    run(
        &raw,
        "CREATE TRIGGER t_rel_fail BEFORE INSERT ON ledger_block_releases \
         BEGIN SELECT RAISE(ABORT, 'releases down'); END",
    )
    .await
    .unwrap();
    assert!(s.release(OWNER, "will not stick", 1, 20).await.is_err());
    assert_eq!(
        world(&raw).await,
        before,
        "no audit row without its release row"
    );
    assert_eq!(s.get().await, Ok(true));
    run(&raw, "DROP TRIGGER t_rel_fail").await.unwrap();

    // With both healthy, the same call lands: one release row, one audit row.
    s.release(OWNER, "now it sticks", 1, 20).await.unwrap();
    assert_eq!(count(&raw, "ledger_block_releases").await, 1);
    assert_eq!(
        count(&raw, "audit_log").await,
        i64::try_from(before.2.len()).unwrap() + 1
    );
}
