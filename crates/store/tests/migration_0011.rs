//! F10 slice 10 / 2c acceptance (AC-43): 0011 adds the fill columns to a 0010 file database
//! without touching a row, in one transaction.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::borrow::Cow;
use std::path::Path;

use bazaar_core::ports::{LedgerEntry, LedgerFill, RepoError};
use bazaar_store::SqliteStore;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::SqlStr;
use sqlx::SqlitePool;
use sqlx::migrate::{Migration, MigrationType, Migrator};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

macro_rules! sql {
    ($file:literal) => {
        include_str!(concat!("../migrations/", $file))
    };
}

/// The shipped 0001-0010. sqlx checks version and checksum, so the store accepts this history.
const OLD: [&str; 10] = [
    sql!("0001_instruments.sql"),
    sql!("0002_candles.sql"),
    sql!("0003_orders.sql"),
    sql!("0004_approvals.sql"),
    sql!("0005_killswitch.sql"),
    sql!("0006_audit_log.sql"),
    sql!("0007_kill_switch_events.sql"),
    sql!("0008_audit_continuity.sql"),
    sql!("0009_paper_ledger.sql"),
    sql!("0010_paper_session_events.sql"),
];

fn through(version: usize) -> Migrator {
    let list = OLD[..version]
        .iter()
        .zip(1..)
        .map(|(sql, v)| {
            Migration::new(
                v,
                Cow::Borrowed("old"),
                MigrationType::Simple,
                SqlStr::from_static(sql),
                false,
            )
        })
        .collect();
    Migrator::with_migrations(list)
}

async fn raw_pool(path: &Path) -> SqlitePool {
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true);
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .unwrap()
}

type Row = (
    i64,
    &'static str,
    &'static str,
    Option<&'static str>,
    &'static str,
);

const ROWS: [Row; 7] = [
    (1, "opening", "100000", None, "2026-03-02T09:00:00+05:30"),
    (
        1,
        "charge",
        "-12.340",
        Some("7"),
        "2026-03-02T09:20:00+05:30",
    ),
    (1, "buy", "-5000.00", Some("7"), "2026-03-02T09:20:01+05:30"),
    (
        1,
        "sell",
        "4800.50",
        Some("8"),
        "2026-03-03T10:00:00.25+05:30",
    ),
    (2, "opening", "100000.00", None, "2026-03-04T09:00:00+05:30"),
    (2, "charge", "-1", Some("9"), "2026-03-04T09:30:00+05:30"),
    (2, "buy", "-10", Some("9"), "2026-03-04T09:30:01+05:30"),
];

/// A file database exactly as the 0010 build left it: rows written at 0009, events by 0010.
async fn file_at_0010(path: &Path) -> SqlitePool {
    let pool = raw_pool(path).await;
    through(9).run(&pool).await.unwrap();
    for (epoch, kind, amount, ref_id, ts) in ROWS {
        sqlx::query(
            "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist) \
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(epoch)
        .bind(kind)
        .bind(amount)
        .bind(ref_id)
        .bind(ts)
        .execute(&pool)
        .await
        .unwrap();
    }
    // Ahead of the last id: a rebuild or renumbering would reset it.
    sqlx::query("UPDATE sqlite_sequence SET seq = 40 WHERE name = 'paper_ledger'")
        .execute(&pool)
        .await
        .unwrap();
    through(10).run(&pool).await.unwrap();
    pool
}

async fn strings(pool: &SqlitePool, sql: &'static str) -> Vec<String> {
    sqlx::query_scalar(sql).fetch_all(pool).await.unwrap()
}

/// Every old column of every ledger and event row, as stored type and bytes.
async fn rows(pool: &SqlitePool) -> [Vec<String>; 3] {
    [
        strings(
            pool,
            "SELECT typeof(id) || hex(id) || '|' || typeof(epoch) || hex(epoch) || '|' || \
             typeof(kind) || hex(kind) || '|' || typeof(amount) || hex(amount) || '|' || \
             typeof(ref_id) || hex(ref_id) || '|' || typeof(ts_ist) || hex(ts_ist) \
             FROM paper_ledger ORDER BY id",
        )
        .await,
        strings(
            pool,
            "SELECT typeof(id) || hex(id) || '|' || typeof(session) || hex(session) || '|' || \
             typeof(event) || hex(event) || '|' || typeof(ts_ist) || hex(ts_ist) || '|' || \
             typeof(actor) || hex(actor) || '|' || typeof(audit_seq) || hex(audit_seq) \
             FROM paper_session_events ORDER BY id",
        )
        .await,
        strings(
            pool,
            "SELECT name || ' ' || seq FROM sqlite_sequence WHERE name = 'paper_ledger'",
        )
        .await,
    ]
}

/// Schema, applied versions and ledger columns.
async fn schema(pool: &SqlitePool) -> [Vec<String>; 3] {
    [
        strings(
            pool,
            "SELECT type || ' ' || name || ' ' || rootpage || ' ' || COALESCE(sql, '') \
             FROM sqlite_master ORDER BY name",
        )
        .await,
        strings(
            pool,
            "SELECT version || ' ' || success FROM _sqlx_migrations ORDER BY version",
        )
        .await,
        strings(pool, "SELECT name FROM pragma_table_info('paper_ledger')").await,
    ]
}

async fn root_page(pool: &SqlitePool) -> i64 {
    sqlx::query_scalar("SELECT rootpage FROM sqlite_master WHERE name = 'paper_ledger'")
        .fetch_one(pool)
        .await
        .unwrap()
}

const OLD_COLUMNS: [&str; 6] = ["id", "epoch", "kind", "amount", "ref_id", "ts_ist"];

#[tokio::test]
async fn migration_0011_upgrades_without_touching_rows_ac43() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    let old = file_at_0010(&path).await;
    let before = rows(&old).await;
    assert_eq!((before[0].len(), before[1].len()), (7, 2));
    assert_eq!(schema(&old).await[2], OLD_COLUMNS);
    let page = root_page(&old).await;
    old.close().await;

    let store = SqliteStore::open(&path).await.unwrap();
    let pool = raw_pool(&path).await;

    assert_eq!(rows(&pool).await, before);
    assert_eq!(root_page(&pool).await, page, "no table rebuild");
    let mut columns = schema(&pool).await[2].clone();
    assert_eq!(columns[..6], OLD_COLUMNS);
    columns.drain(..6);
    columns.sort();
    assert_eq!(columns, ["product", "qty", "symbol"]);
    let filled: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM paper_ledger \
         WHERE symbol IS NOT NULL OR qty IS NOT NULL OR product IS NOT NULL",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(filled, 0, "old rows get no invented fill");

    // Old buy and sell lines still read (refusing to start on them is slice 3).
    let day = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    let all = store.ledger_lines_since(day).await.unwrap().lines;
    assert_eq!(all.len(), 7);
    assert!(all.iter().all(|e| e.fill.is_none()));
    let current = store.ledger_current_epoch().await.unwrap();
    assert_eq!(current, all[4..]);
    let cash: Decimal = current.iter().map(|e| e.amount).sum();
    assert_eq!(cash, Decimal::from(99_989));

    // The append-only rule survives, for old and new columns.
    for sql in [
        "UPDATE paper_ledger SET amount = '0'",
        "UPDATE paper_ledger SET symbol = 'INFY' WHERE id = 3",
        "UPDATE paper_ledger SET qty = 1 WHERE id = 3",
        "UPDATE paper_ledger SET product = 'cnc' WHERE id = 3",
        "DELETE FROM paper_ledger",
    ] {
        let err = sqlx::query(sql).execute(&pool).await.expect_err(sql);
        let err = err.to_string();
        assert!(err.contains("paper_ledger is append-only"), "{sql}: {err}");
    }
    assert_eq!(rows(&pool).await, before);

    // A new pair appends after the old lines.
    let line = |kind: &str, amount: i64, fill| LedgerEntry {
        epoch: 2,
        kind: kind.into(),
        amount: Decimal::from(amount),
        ref_id: Some(11),
        ts_ist_rfc3339: "2026-03-05T09:30:00+05:30".into(),
        fill,
    };
    let fill = Some(LedgerFill {
        symbol: "INFY".into(),
        qty: 1,
        product: "cnc".into(),
    });
    let pair = [line("charge", -1, None), line("buy", -10, fill)];
    assert_eq!(store.ledger_append_many(&pair).await, Ok(()));
    assert_eq!(store.ledger_current_epoch().await.unwrap()[3..], pair);
    let err = sqlx::query("UPDATE paper_ledger SET qty = 2 WHERE qty = 1")
        .execute(&pool)
        .await
        .expect_err("a filled line is append-only too")
        .to_string();
    assert!(err.contains("paper_ledger is append-only"), "{err}");
}

/// Ways to make 0011 fail: part way through its own statements, and after all of them (the
/// version row is written in the same transaction). Each with its undo.
const BLOCKERS: [(&str, &str); 2] = [
    (
        "ALTER TABLE paper_ledger ADD COLUMN product TEXT",
        "ALTER TABLE paper_ledger DROP COLUMN product",
    ),
    (
        "CREATE TRIGGER forced_failure BEFORE INSERT ON _sqlx_migrations \
         WHEN NEW.version = 11 BEGIN SELECT RAISE(ABORT, 'forced'); END",
        "DROP TRIGGER forced_failure",
    ),
];

#[tokio::test]
async fn migration_0011_failure_leaves_0010_schema_ac43() {
    for (blocker, undo) in BLOCKERS {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.db");
        let old = file_at_0010(&path).await;
        sqlx::query(blocker).execute(&old).await.unwrap();
        let (before_schema, before_rows) = (schema(&old).await, rows(&old).await);
        old.close().await;

        let got = SqliteStore::open(&path).await.map(|_| ());
        assert_eq!(got, Err(RepoError::Schema), "{blocker}");

        let pool = raw_pool(&path).await;
        assert_eq!(schema(&pool).await, before_schema, "{blocker}");
        assert_eq!(rows(&pool).await, before_rows, "{blocker}");
        // Control: the blocker alone made it fail.
        sqlx::query(undo).execute(&pool).await.unwrap();
        pool.close().await;
        assert!(SqliteStore::open(&path).await.is_ok(), "{blocker} undone");
        let pool = raw_pool(&path).await;
        assert!(schema(&pool).await[2].contains(&"symbol".to_owned()));
    }
}
