//! RISK-274-3: no writer stores a key below 1, and the append-only key triggers would make every
//! later append to that table fail on one (an exit's among them), so the store refuses to open.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::borrow::Cow;
use std::path::Path;
use std::sync::{Arc, Mutex};

use bazaar_core::ports::RepoError;
use bazaar_store::SqliteStore;
use sqlx::migrate::{Migration, MigrationType, Migrator};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{AssertSqlSafe, SqlStr, SqlitePool};

macro_rules! sql {
    ($file:literal) => {
        include_str!(concat!("../migrations/", $file))
    };
}

/// The shipped 0001-0011; sqlx checks version and checksum, so the store accepts this history.
const OLD: [&str; 11] = [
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
    sql!("0011_paper_ledger_fill_fields.sql"),
];

async fn run(pool: &SqlitePool, sql: &str) {
    let query = sqlx::query(AssertSqlSafe(sql.to_owned()));
    assert_eq!(query.execute(pool).await.unwrap().rows_affected(), 1);
}

/// A file database as the 0011 build left it, with one order to hang an approval on.
async fn file_at_0011(path: &Path) -> SqlitePool {
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .unwrap();
    let list = OLD.iter().zip(1..).map(|(sql, version)| {
        Migration::new(
            version,
            Cow::Borrowed("old"),
            MigrationType::Simple,
            SqlStr::from_static(sql),
            false,
        )
    });
    let migrator = Migrator::with_migrations(list.collect());
    migrator.run(&pool).await.unwrap();
    run(
        &pool,
        "INSERT INTO orders VALUES ('2', 'approved', 2, '{}', 1, 2)",
    )
    .await;
    pool
}

/// Keeps the ERROR events, the only place the refused table is named.
#[derive(Clone, Default)]
struct Errors(Arc<Mutex<Vec<String>>>);

impl tracing::Subscriber for Errors {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        if *event.metadata().level() == tracing::Level::ERROR {
            self.0.lock().unwrap().push(format!("{event:?}"));
        }
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[tokio::test]
async fn key_one_rows_still_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    let old = file_at_0011(&path).await;
    for insert in [
        "INSERT INTO paper_ledger (id, epoch, kind, amount, ts_ist) VALUES (1, 1, 'opening', '5', 't')",
        "INSERT INTO approvals VALUES (1, '2', 'declined', 'x', 9)",
        "INSERT INTO kill_switch_events VALUES (1, 0, 'x', 'r', 9)",
    ] {
        run(&old, insert).await;
    }
    old.close().await;
    assert!(SqliteStore::open(&path).await.is_ok());
}

#[tokio::test]
async fn nonpositive_key_row_refuses_store_open() {
    let errors = Errors::default();
    let _scope = tracing::subscriber::set_default(errors.clone());
    for key in [-1, 0] {
        for (table, insert) in [
            (
                "paper_ledger",
                "INSERT INTO paper_ledger (id, epoch, kind, amount, ts_ist) \
                 VALUES (KEY, 1, 'opening', '5', 't')",
            ),
            (
                "approvals",
                "INSERT INTO approvals VALUES (KEY, '2', 'declined', 'x', 9)",
            ),
            (
                "kill_switch_events",
                "INSERT INTO kill_switch_events VALUES (KEY, 0, 'x', 'r', 9)",
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("old.db");
            let old = file_at_0011(&path).await;
            run(&old, &insert.replace("KEY", &key.to_string())).await;
            old.close().await;
            // The first open runs any later migration; the second has none left to run.
            for open in ["migrating", "migrated"] {
                let got = SqliteStore::open(&path).await.map(|_| ());
                assert_eq!(got, Err(RepoError::Corrupt), "{table} {key} {open}");
                let named: Vec<String> = errors.0.lock().unwrap().drain(..).collect();
                assert_eq!(named.len(), 1, "{table} {key} {open}: {named:?}");
                assert!(named[0].contains(table), "{table} {key}: {named:?}");
            }
        }
    }
}
