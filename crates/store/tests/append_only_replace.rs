//! F10 slice 10 / 2e acceptance (AC-45): the append-only tables refuse a REPLACE that reuses a
//! primary or UNIQUE key. A REPLACE removes the old row without firing the DELETE trigger, so
//! only a BEFORE INSERT trigger stops it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::borrow::Cow;
use std::path::Path;
use std::sync::{Arc, Mutex};

use bazaar_core::ports::{
    ApprovalDecision, ApprovalRepo, AuditDraft, KillSwitchRepo, LedgerEntry, LedgerFill, RepoError,
};
use bazaar_store::SqliteStore;
use rust_decimal::Decimal;
use sqlx::migrate::{Migration, MigrationType, Migrator};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{AssertSqlSafe, SqlStr, SqlitePool};

const TS: &str = "2026-03-02T09:00:00+05:30";
const TABLES: [&str; 4] = [
    "paper_ledger",
    "approvals",
    "order_events",
    "kill_switch_events",
];

/// Not the production hash: these stores are opened without chain verification.
fn chain(prev: &[u8; 32], seq: u64, _: &AuditDraft) -> [u8; 32] {
    let mut h = *prev;
    h[0] = u8::try_from(seq % 251).unwrap();
    h
}

fn draft(kind: &str, payload: &str) -> AuditDraft {
    AuditDraft {
        ts_ist_rfc3339: TS.into(),
        actor: "tester".into(),
        kind: kind.into(),
        payload: payload.into(),
    }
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

async fn run(pool: &SqlitePool, sql: &str) -> Result<u64, String> {
    sqlx::query(AssertSqlSafe(sql.to_owned()))
        .execute(pool)
        .await
        .map(|r| r.rows_affected())
        .map_err(|e| e.to_string())
}

/// Every column of every row of the append-only tables, and the id sequences.
async fn dump(pool: &SqlitePool) -> Vec<String> {
    let mut all = Vec::new();
    for sql in [
        "SELECT 'ledger ' || id || ' ' || epoch || ' ' || quote(kind) || quote(amount) || \
         quote(ref_id) || quote(ts_ist) || quote(symbol) || quote(qty) || quote(product) \
         FROM paper_ledger ORDER BY id",
        "SELECT 'approval ' || approval_id || ' ' || quote(order_id) || quote(decision) || \
         quote(actor) || decided_ns FROM approvals ORDER BY approval_id",
        "SELECT 'event ' || quote(order_id) || version || quote(event) || quote(from_state) || \
         quote(to_state) || at_ns FROM order_events ORDER BY order_id, version",
        "SELECT 'kill ' || version || ' ' || engaged || quote(actor) || quote(reason) || \
         changed_ns FROM kill_switch_events ORDER BY version",
        "SELECT 'audit ' || seq || quote(kind) || quote(payload) || quote(hash) \
         FROM audit_log ORDER BY seq",
        "SELECT 'session ' || id || ' ' || session || quote(event) || quote(actor) || \
         quote(audit_seq) FROM paper_session_events ORDER BY id",
        "SELECT 'seq ' || name || ' ' || seq FROM sqlite_sequence ORDER BY name",
    ] {
        let rows: Vec<String> = sqlx::query_scalar(sql).fetch_all(pool).await.unwrap();
        all.extend(rows);
    }
    all
}

async fn decide(
    store: &SqliteStore,
    intent: u128,
    version: u32,
    decision: ApprovalDecision,
) -> Result<u32, RepoError> {
    let (state, event) = match decision {
        ApprovalDecision::Approve => ("approved", "approve"),
        ApprovalDecision::Decline => ("declined", "decline"),
    };
    store
        .decide_and_advance(
            intent,
            decision,
            "tester",
            version,
            state.into(),
            event.into(),
            draft("approval", "{}"),
            chain,
        )
        .await
}

/// A temp file database written through the store: an opening ledger line, orders "1" and "3"
/// approved (two approval rows, order events 1 and 2 each), order "2" pending, one kill switch
/// event.
struct Db {
    _dir: tempfile::TempDir,
    store: SqliteStore,
    raw: SqlitePool,
}

impl Db {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let store = SqliteStore::open(&path).await.unwrap();
        let raw = raw_pool(&path).await;
        let opening = LedgerEntry {
            epoch: 1,
            kind: "opening".into(),
            amount: Decimal::from(100_000),
            ref_id: None,
            ts_ist_rfc3339: TS.into(),
            fill: None,
        };
        let reset = draft("paper_reset", "{\"epoch\":1}");
        let opened = store.ledger_new_epoch(&opening, 0, &reset, chain).await;
        assert_eq!(opened, Ok(1));
        for id in ["1", "2", "3"] {
            store
                .order_create(id, "pending_approval", "{}", 1)
                .await
                .unwrap();
        }
        assert_eq!(decide(&store, 1, 0, ApprovalDecision::Approve).await, Ok(1));
        assert_eq!(decide(&store, 3, 0, ApprovalDecision::Approve).await, Ok(1));
        assert_eq!(store.kill_switch_set(1, true, "me", "halt", 5).await, Ok(2));
        Self {
            _dir: dir,
            store,
            raw,
        }
    }
}

/// (table, what is reused, columns, values). Every row is valid apart from the reused key.
const REUSE: [(&str, &str, &str, &str); 14] = [
    (
        "paper_ledger",
        "id",
        "(id, epoch, kind, amount, ts_ist)",
        "(1, 1, 'opening', '5', 't')",
    ),
    (
        "paper_ledger",
        "id, erasing the amount",
        "(id, epoch, kind, amount, ts_ist)",
        "(1, 1, 'opening', '0', 't')",
    ),
    (
        "paper_ledger",
        "id as rowid",
        "(rowid, epoch, kind, amount, ts_ist)",
        "(1, 1, 'opening', '5', 't')",
    ),
    (
        "paper_ledger",
        "id as _rowid_",
        "(_rowid_, epoch, kind, amount, ts_ist)",
        "(1, 1, 'opening', '5', 't')",
    ),
    (
        "paper_ledger",
        "id in the second row of one statement",
        "(id, epoch, kind, amount, ts_ist)",
        "(90, 1, 'opening', '5', 't'), (1, 1, 'opening', '5', 't')",
    ),
    (
        "approvals",
        "approval_id only",
        "(approval_id, order_id, decision, actor, decided_ns)",
        "(1, '2', 'declined', 'x', 9)",
    ),
    (
        "approvals",
        "approval_id as oid",
        "(oid, order_id, decision, actor, decided_ns)",
        "(1, '2', 'declined', 'x', 9)",
    ),
    (
        "approvals",
        "order_id only",
        "(order_id, decision, actor, decided_ns)",
        "('1', 'declined', 'x', 9)",
    ),
    (
        "approvals",
        "order_id with a new approval_id",
        "(approval_id, order_id, decision, actor, decided_ns)",
        "(50, '1', 'declined', 'x', 9)",
    ),
    (
        "approvals",
        "one row's approval_id and another's order_id",
        "(approval_id, order_id, decision, actor, decided_ns)",
        "(1, '3', 'declined', 'x', 9)",
    ),
    (
        "order_events",
        "(order_id, version)",
        "(order_id, version, event, from_state, to_state, at_ns)",
        "('1', 2, 'forged', NULL, 'declined', 9)",
    ),
    (
        "order_events",
        "(order_id, version) with the version as text",
        "(order_id, version, event, from_state, to_state, at_ns)",
        "('1', '1', 'forged', NULL, 'declined', 9)",
    ),
    (
        "kill_switch_events",
        "version",
        "(version, engaged, actor, reason, changed_ns)",
        "(2, 0, 'x', 'never engaged', 9)",
    ),
    (
        "kill_switch_events",
        "version as rowid",
        "(rowid, engaged, actor, reason, changed_ns)",
        "(2, 0, 'x', 'never engaged', 9)",
    ),
];

#[tokio::test]
async fn append_only_tables_refuse_insert_or_replace() {
    let db = Db::new().await;
    // Control: with recursive triggers on, the DELETE trigger would do the refusing.
    let recursive: i64 = sqlx::query_scalar("PRAGMA recursive_triggers")
        .fetch_one(&db.raw)
        .await
        .unwrap();
    assert_eq!(recursive, 0);
    let before = dump(&db.raw).await;
    let mut holes = Vec::new();
    // The plain INSERT proves the new trigger refuses by ABORT (an IGNORE would report success).
    for verb in ["INSERT OR REPLACE INTO", "REPLACE INTO", "INSERT INTO"] {
        for (table, what, columns, values) in REUSE {
            let sql = format!("{verb} {table} {columns} VALUES {values}");
            let want = format!("{table} is append-only: key reuse refused");
            match run(&db.raw, &sql).await {
                Err(e) if e.contains(&want) => {}
                other => holes.push(format!("{verb} {table} reusing {what}: {other:?}")),
            }
        }
    }
    assert!(holes.is_empty(), "{}", holes.join("\n"));
    assert_eq!(dump(&db.raw).await, before);

    // An upsert is refused as well.
    for (table, sql) in [
        (
            "paper_ledger",
            "INSERT INTO paper_ledger (id, epoch, kind, amount, ts_ist) \
             VALUES (1, 1, 'opening', '5', 't') ON CONFLICT (id) DO UPDATE SET amount = '5'",
        ),
        (
            "approvals",
            "INSERT INTO approvals (order_id, decision, actor, decided_ns) \
             VALUES ('1', 'declined', 'x', 9) \
             ON CONFLICT (order_id) DO UPDATE SET decision = 'declined'",
        ),
        (
            "order_events",
            "INSERT INTO order_events (order_id, version, event, to_state, at_ns) \
             VALUES ('1', 1, 'e', 's', 9) ON CONFLICT (order_id, version) DO UPDATE SET at_ns = 9",
        ),
        (
            "kill_switch_events",
            "INSERT INTO kill_switch_events (version, engaged, actor, reason, changed_ns) \
             VALUES (2, 0, 'x', 'r', 9) ON CONFLICT (version) DO UPDATE SET engaged = 0",
        ),
    ] {
        let err = run(&db.raw, sql).await.expect_err(sql);
        let want = format!("{table} is append-only: key reuse refused");
        assert!(err.contains(&want), "{sql}: {err}");
    }

    // The two tables already closed (0008, 0010) stay closed.
    for (sql, want) in [
        (
            "INSERT OR REPLACE INTO audit_log SELECT * FROM audit_log \
             ORDER BY seq DESC LIMIT 1",
            "audit_log seq must follow the last row",
        ),
        (
            "REPLACE INTO paper_session_events SELECT * FROM paper_session_events LIMIT 1",
            "paper_session_events is append-only",
        ),
    ] {
        let err = run(&db.raw, sql).await.expect_err(sql);
        assert!(err.contains(want), "{sql}: {err}");
    }
    assert_eq!(dump(&db.raw).await, before);

    // The REPLACE conflict clause on an UPDATE stays closed too.
    run(
        &db.raw,
        "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) VALUES (1, 'opening', '1', 't')",
    )
    .await
    .unwrap();
    let before = dump(&db.raw).await;
    for (table, set) in [
        ("paper_ledger", "id = 1 WHERE id <> 1"),
        ("approvals", "order_id = '2'"),
        ("order_events", "version = 1 WHERE version = 2"),
        ("kill_switch_events", "version = 3"),
    ] {
        let sql = format!("UPDATE OR REPLACE {table} SET {set}");
        let err = run(&db.raw, &sql).await.expect_err(&sql);
        let want = format!("{table} is append-only");
        assert!(err.contains(&want), "{sql}: {err}");
    }
    assert_eq!(dump(&db.raw).await, before);

    // Control: the guard is keyed on the existing row; a new key is still accepted.
    for sql in [
        "INSERT OR REPLACE INTO paper_ledger (id, epoch, kind, amount, ts_ist) \
         VALUES (70, 1, 'opening', '5', 't')",
        "INSERT OR REPLACE INTO approvals (order_id, decision, actor, decided_ns) \
         VALUES ('2', 'declined', 'x', 9)",
        "INSERT OR REPLACE INTO order_events (order_id, version, event, to_state, at_ns) \
         VALUES ('1', 3, 'e', 's', 9)",
        "INSERT OR REPLACE INTO order_events (order_id, version, event, to_state, at_ns) \
         VALUES ('2', 2, 'e', 's', 9)",
        "INSERT OR REPLACE INTO kill_switch_events (version, engaged, actor, reason, changed_ns) \
         VALUES (3, 0, 'x', 'r', 9)",
    ] {
        assert_eq!(run(&db.raw, sql).await, Ok(1), "{sql}");
    }
}

#[tokio::test]
async fn approval_second_decision_still_already_decided() {
    // A second click after a decision: the store's "already decided" is `Conflict`.
    let db = Db::new().await;
    let before = dump(&db.raw).await;
    for (version, decision) in [
        (0, ApprovalDecision::Decline),
        (1, ApprovalDecision::Decline),
        (0, ApprovalDecision::Approve),
    ] {
        let got = decide(&db.store, 1, version, decision).await;
        assert_eq!(got, Err(RepoError::Conflict), "{version} {decision:?}");
    }
    assert_eq!(dump(&db.raw).await, before);

    // The order still reads pending, so the state check passes and the approvals INSERT itself
    // meets the existing row: the new trigger must not turn "already decided" into `Other`.
    run(
        &db.raw,
        "INSERT INTO approvals (order_id, decision, actor, decided_ns) \
         VALUES ('2', 'approved', 'first', 3)",
    )
    .await
    .unwrap();
    let before = dump(&db.raw).await;
    for decision in [ApprovalDecision::Approve, ApprovalDecision::Decline] {
        let got = decide(&db.store, 2, 0, decision).await;
        assert_eq!(got, Err(RepoError::Conflict), "{decision:?}");
    }
    assert_eq!(dump(&db.raw).await, before);
    let order = db.store.order_get("2").await.unwrap().unwrap();
    assert_eq!(
        (order.state.as_str(), order.version),
        ("pending_approval", 1)
    );
    let stored = db.store.approval_get("2").await.unwrap().unwrap();
    assert_eq!((stored.actor.as_str(), stored.decided_ns), ("first", 3));
}

/// A real storage fault on the approvals write must never read as "already decided".
#[tokio::test]
async fn other_trigger_abort_is_not_already_decided_ac45() {
    let db = Db::new().await;
    run(
        &db.raw,
        "CREATE TRIGGER boom BEFORE INSERT ON approvals \
         BEGIN SELECT RAISE(ABORT, 'disk on fire'); END",
    )
    .await
    .unwrap();
    let before = dump(&db.raw).await;
    let got = decide(&db.store, 2, 0, ApprovalDecision::Approve).await;
    assert_eq!(got, Err(RepoError::Other));
    assert_eq!(dump(&db.raw).await, before);
}

/// Inside a BEFORE INSERT trigger an unset id reads as -1, so one stored row with id -1 would
/// make the guard refuse every later append, for good. Such a key is never stored.
#[tokio::test]
async fn nonpositive_id_cannot_freeze_append_only_table_ac45() {
    let db = Db::new().await;
    let before = dump(&db.raw).await;
    for key in [-1_i64, 0] {
        for (table, sql) in [
            (
                "paper_ledger",
                "INSERT INTO paper_ledger (id, epoch, kind, amount, ts_ist) \
                 VALUES (?, 1, 'opening', '5', 't')",
            ),
            (
                "approvals",
                "INSERT INTO approvals (approval_id, order_id, decision, actor, decided_ns) \
                 VALUES (?, '2', 'declined', 'x', 9)",
            ),
            (
                "kill_switch_events",
                "INSERT INTO kill_switch_events (version, engaged, actor, reason, changed_ns) \
                 VALUES (?, 0, 'x', 'r', 9)",
            ),
        ] {
            let got = sqlx::query(sql).bind(key).execute(&db.raw).await;
            let err = got.expect_err(table).to_string();
            let want = format!("{table} key must be positive");
            assert!(err.contains(&want), "{table} {key}: {err}");
        }
    }
    assert_eq!(dump(&db.raw).await, before);
    let declined = decide(&db.store, 2, 0, ApprovalDecision::Decline).await;
    assert_eq!(declined, Ok(1));
}

/// The app's own appends pass the new triggers (an unset id reads as -1 inside them).
#[tokio::test]
async fn store_appends_still_work_after_no_replace_ac45() {
    let db = Db::new().await;
    let line = |kind: &str, amount: i64, fill| LedgerEntry {
        epoch: 1,
        kind: kind.into(),
        amount: Decimal::from(amount),
        ref_id: Some(7),
        ts_ist_rfc3339: TS.into(),
        fill,
    };
    let fill = Some(LedgerFill {
        symbol: "INFY".into(),
        qty: 1,
        product: "cnc".into(),
    });
    let pair = [line("charge", -1, None), line("buy", -10, fill)];
    assert_eq!(db.store.ledger_append_many(&pair).await, Ok(()));
    assert_eq!(db.store.ledger_append_many(&pair).await, Ok(()));
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM paper_ledger ORDER BY id")
        .fetch_all(&db.raw)
        .await
        .unwrap();
    assert_eq!(ids, [1, 2, 3, 4, 5]);
    let declined = decide(&db.store, 2, 0, ApprovalDecision::Decline).await;
    assert_eq!(declined, Ok(1));
    let released = db.store.kill_switch_set(2, false, "me", "go", 6).await;
    assert_eq!(released, Ok(3));
    let halt = draft("kill_switch", "{}");
    let engaged = KillSwitchRepo::set(&db.store, true, "halt", halt, chain).await;
    assert!(engaged.is_ok(), "{engaged:?}");
    let versions: Vec<i64> =
        sqlx::query_scalar("SELECT version FROM kill_switch_events ORDER BY version")
            .fetch_all(&db.raw)
            .await
            .unwrap();
    assert_eq!(versions, [2, 3, 4]);
    assert_eq!(db.store.order_events("2").await.unwrap().len(), 2);
}

macro_rules! sql {
    ($file:literal) => {
        include_str!(concat!("../migrations/", $file))
    };
}

/// The shipped 0001-0011. sqlx checks version and checksum, so the store accepts this history
/// (an edited applied migration would break it).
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

/// A file database as the 0011 build left it, with rows in all four tables (two ledger sessions,
/// and an old ledger kind and sign that no current writer produces: a migration never judges
/// stored rows).
async fn file_at_0011(path: &Path) -> SqlitePool {
    let pool = raw_pool(path).await;
    let list = OLD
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
    Migrator::with_migrations(list).run(&pool).await.unwrap();
    for sql in [
        "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) \
         VALUES (1, 'opening', '100.50', 't'), (1, 'k', '1', 't'), (1, 'charge', '1', 't'), \
         (2, 'opening', '9', 't')",
        "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist, symbol, qty, product) \
         VALUES (2, 'buy', '-5', '7', 't', 'INFY', 1, 'cnc')",
        "UPDATE sqlite_sequence SET seq = 40 WHERE name = 'paper_ledger'",
        "INSERT INTO orders VALUES ('1', 'approved', 2, '{}', 1, 2)",
        "INSERT INTO order_events VALUES ('1', 1, 'created', NULL, 'pending_approval', 1)",
        "INSERT INTO approvals VALUES (4, '1', 'approved', 'me', 2)",
        "INSERT INTO kill_switch_events VALUES (2, 1, 'me', 'halt', 5)",
    ] {
        run(&pool, sql).await.unwrap();
    }
    pool
}

/// Tables with their root pages, every trigger and the applied versions.
async fn schema(pool: &SqlitePool) -> Vec<String> {
    let mut all = Vec::new();
    for sql in [
        "SELECT type || ' ' || name || ' ' || rootpage || ' ' || COALESCE(sql, '') \
         FROM sqlite_master ORDER BY type, name",
        "SELECT 'version ' || version || ' ' || success FROM _sqlx_migrations ORDER BY version",
    ] {
        let rows: Vec<String> = sqlx::query_scalar(sql).fetch_all(pool).await.unwrap();
        all.extend(rows);
    }
    all
}

#[tokio::test]
async fn migration_0012_adds_triggers_only_ac45() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    let old = file_at_0011(&path).await;
    let (rows, before) = (dump(&old).await, schema(&old).await);
    old.close().await;

    drop(SqliteStore::open(&path).await.unwrap());
    let pool = raw_pool(&path).await;
    assert_eq!(dump(&pool).await, rows, "no row, id or sequence touched");
    let after = schema(&pool).await;
    // Every old object is unchanged (no rebuild, old triggers kept); only triggers are new.
    let gone: Vec<_> = before.iter().filter(|o| !after.contains(o)).collect();
    assert!(gone.is_empty(), "{gone:?}");
    let new = after.iter().filter(|o| !before.contains(o));
    let (triggers, rest): (Vec<_>, Vec<_>) = new.partition(|o| o.starts_with("trigger "));
    for table in TABLES {
        let on = format!(" ON {table}");
        assert!(triggers.iter().any(|t| t.contains(&on)), "{table}");
    }
    assert_eq!(rest, ["version 12 1"]);
}

#[tokio::test]
async fn migration_0012_failure_leaves_0011_schema_ac45() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    let old = file_at_0011(&path).await;
    // Fails after every statement of 0012: the version row is in the same transaction.
    run(
        &old,
        "CREATE TRIGGER forced_failure BEFORE INSERT ON _sqlx_migrations \
         WHEN NEW.version = 12 BEGIN SELECT RAISE(ABORT, 'forced'); END",
    )
    .await
    .unwrap();
    let (rows, before) = (dump(&old).await, schema(&old).await);
    old.close().await;

    let got = SqliteStore::open(&path).await.map(|_| ());
    assert_eq!(got, Err(RepoError::Schema));
    let pool = raw_pool(&path).await;
    assert_eq!(schema(&pool).await, before);
    assert_eq!(dump(&pool).await, rows);
    // Control: the blocker alone made it fail.
    run(&pool, "DROP TRIGGER forced_failure").await.unwrap();
    pool.close().await;
    assert!(SqliteStore::open(&path).await.is_ok());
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

/// A key below 1 stored before 0012 would make later appends fail, an exit's among them, so the
/// store refuses to open instead (RISK-274-3).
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
            let order = "INSERT INTO orders VALUES ('2', 'approved', 2, '{}', 1, 2)";
            run(&old, order).await.unwrap();
            let insert = insert.replace("KEY", &key.to_string());
            assert_eq!(run(&old, &insert).await, Ok(1), "{table} {key}");
            old.close().await;
            // The first open migrates to 0012; the second finds it already there.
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
