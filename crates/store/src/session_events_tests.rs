//! Paper session events (migration 0010): the upgrade from 0009, the append-only and
//! audit-link rules, and the event written by first open.

use std::path::Path;

use bazaar_core::ports::{LedgerEntry, PaperLedgerRepo, RepoError};
use rust_decimal::Decimal;
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use crate::audit::{MAX_ACTOR, append_in_tx, test_chain, test_draft, test_reset_draft};
use crate::sqlite::{SqliteStore, migrator_through};

type Event = (i64, i64, String, String, String, Option<i64>);
type Line = (
    i64,
    &'static str,
    &'static str,
    Option<&'static str>,
    &'static str,
);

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

/// A file database as the 0009 build left it, holding `rows`
/// `(epoch, kind, amount, ref_id, ts_ist)`.
async fn file_at_0009(path: &Path, rows: &[Line]) -> SqlitePool {
    let pool = raw_pool(path).await;
    migrator_through(9).run(&pool).await.unwrap();
    for &(epoch, kind, amount, ref_id, ts) in rows {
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
    pool
}

async fn strings(pool: &SqlitePool, sql: &'static str) -> Vec<String> {
    sqlx::query_scalar(sql).fetch_all(pool).await.unwrap()
}

/// Every column of every ledger row, as stored type and bytes.
async fn ledger_bytes(pool: &SqlitePool) -> Vec<String> {
    strings(
        pool,
        "SELECT typeof(id) || hex(id) || '|' || typeof(epoch) || hex(epoch) || '|' || \
         typeof(kind) || hex(kind) || '|' || typeof(amount) || hex(amount) || '|' || \
         typeof(ref_id) || hex(ref_id) || '|' || typeof(ts_ist) || hex(ts_ist) \
         FROM paper_ledger ORDER BY id",
    )
    .await
}

/// The ledger's schema objects; a rebuilt table gets a new root page.
async fn ledger_schema(pool: &SqlitePool) -> Vec<String> {
    strings(
        pool,
        "SELECT type || ' ' || name || ' ' || rootpage || ' ' || COALESCE(sql, '') \
         FROM sqlite_master WHERE tbl_name = 'paper_ledger' ORDER BY name",
    )
    .await
}

async fn ledger_sequence(pool: &SqlitePool) -> Vec<String> {
    strings(
        pool,
        "SELECT name || ' ' || seq FROM sqlite_sequence WHERE name = 'paper_ledger'",
    )
    .await
}

/// Everything a failed migration must leave alone: schema, applied versions, sequence, rows.
async fn snapshot(pool: &SqlitePool) -> [Vec<String>; 4] {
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
        ledger_sequence(pool).await,
        ledger_bytes(pool).await,
    ]
}

async fn events(pool: &SqlitePool) -> Vec<Event> {
    sqlx::query_as(
        "SELECT id, session, event, ts_ist, actor, audit_seq FROM paper_session_events \
         ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn refused(pool: &SqlitePool, sql: &'static str, why: &str) {
    let err = sqlx::query(sql).execute(pool).await.expect_err(sql);
    assert!(err.to_string().contains(why), "{sql}: {err}");
}

fn migrated(id: i64, ts: &str) -> Event {
    let (event, actor) = ("opened".to_owned(), "migration_0010".to_owned());
    (id, id, event, ts.to_owned(), actor, None)
}

const MAX_REF: &str = "340282366920938463463374607431768211455";
const TWO_EPOCHS: [Line; 7] = [
    (1, "opening", "100000", None, "2026-03-02T09:00:00+05:30"),
    (
        1,
        "charge",
        "-12.340",
        Some(MAX_REF),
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

#[tokio::test]
async fn migration_0010_upgrades_two_epoch_file_without_touching_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    let old = file_at_0009(&path, &TWO_EPOCHS).await;
    // A sequence ahead of the last id: a rebuild or a renumbering would reset it.
    sqlx::query("UPDATE sqlite_sequence SET seq = 40 WHERE name = 'paper_ledger'")
        .execute(&old)
        .await
        .unwrap();
    let rows = ledger_bytes(&old).await;
    let table = ledger_schema(&old).await;
    assert_eq!((rows.len(), table.len()), (7, 3), "table and two triggers");
    old.close().await;

    let s = SqliteStore::open(&path).await.unwrap();

    assert_eq!(ledger_bytes(&s.pool).await, rows);
    // 0011 adds three columns and two insert triggers; the old objects stay as they were.
    let now = ledger_schema(&s.pool).await;
    let with_fill = "\n, symbol TEXT, qty INTEGER, product TEXT) STRICT";
    assert_eq!(now[0], table[0].replace("\n) STRICT", with_fill));
    assert!(table[1..].iter().all(|t| now.contains(t)), "{now:?}");
    assert_eq!(ledger_sequence(&s.pool).await, ["paper_ledger 40"]);
    let backfill = [
        migrated(1, "2026-03-02T09:00:00+05:30"),
        migrated(2, "2026-03-04T09:00:00+05:30"),
    ];
    assert_eq!(events(&s.pool).await, backfill);
    for sql in [
        "UPDATE paper_ledger SET amount = '0'",
        "DELETE FROM paper_ledger",
        "UPDATE paper_session_events SET session = 1",
        "DELETE FROM paper_session_events",
    ] {
        refused(&s.pool, sql, "is append-only").await;
    }
    assert_eq!(ledger_bytes(&s.pool).await, rows);
    // Schema only: this raw `resumed` row links no audit row, so the store reader refuses it.
    sqlx::query(
        "INSERT INTO paper_session_events (session, event, ts_ist, actor, audit_seq) \
         VALUES (2, 'resumed', 't', 'a', 1)",
    )
    .execute(&s.pool)
    .await
    .unwrap();
    let mut all = backfill.to_vec();
    all.push((3, 2, "resumed".into(), "t".into(), "a".into(), Some(1)));
    assert_eq!(events(&s.pool).await, all);
    // A second open neither re-runs nor repeats the backfill.
    s.pool.close().await;
    let again = SqliteStore::open(&path).await.unwrap();
    assert_eq!(events(&again.pool).await, all);
}

#[tokio::test]
async fn migration_0010_on_an_empty_or_one_epoch_ledger() {
    for (rows, want) in [
        (&TWO_EPOCHS[..0], vec![]),
        (&TWO_EPOCHS[..4], vec![migrated(1, TWO_EPOCHS[0].4)]),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.db");
        file_at_0009(&path, rows).await.close().await;
        let s = SqliteStore::open(&path).await.unwrap();
        assert_eq!(events(&s.pool).await, want);
    }
}

/// A failed 0010 reports `why` and leaves the 0009 schema, rows and migration list.
async fn assert_0010_fails_cleanly(pool: &SqlitePool, why: &str) {
    let before = snapshot(pool).await;
    assert_eq!(before[1].len(), 9);
    let err = migrator_through(10).run(pool).await.expect_err(why);
    assert!(err.to_string().contains(why), "{why}: {err}");
    assert_eq!(snapshot(pool).await, before);
}

/// Objects that make 0010 fail part way, each with the error it must give.
const BLOCKERS: [(&str, &str); 2] = [
    // Fails the first statement.
    (
        "CREATE TABLE paper_session_events (x INTEGER)",
        "table paper_session_events already exists",
    ),
    // Fails the last statement, after the table, the backfill and three triggers.
    (
        "CREATE TRIGGER paper_session_events_audit_link BEFORE INSERT ON paper_ledger \
         BEGIN SELECT 1; END",
        "trigger paper_session_events_audit_link already exists",
    ),
];

#[tokio::test]
async fn migration_0010_failure_leaves_0009_schema() {
    for (blocker, why) in BLOCKERS {
        let dir = tempfile::tempdir().unwrap();
        let old = file_at_0009(&dir.path().join("old.db"), &TWO_EPOCHS).await;
        sqlx::query(blocker).execute(&old).await.unwrap();
        assert_0010_fails_cleanly(&old, why).await;
    }
}

#[tokio::test]
async fn store_open_refused_after_failed_0010() {
    for (blocker, _) in BLOCKERS {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.db");
        let old = file_at_0009(&path, &TWO_EPOCHS).await;
        sqlx::query(blocker).execute(&old).await.unwrap();
        let before = snapshot(&old).await;
        old.close().await;
        assert_eq!(
            SqliteStore::open(&path).await.err(),
            Some(RepoError::Schema)
        );
        assert_eq!(snapshot(&raw_pool(&path).await).await, before);
    }
}

/// The backfill never invents a time: an epoch with no opening line fails the migration.
#[tokio::test]
async fn migration_0010_refuses_an_epoch_without_an_opening_line() {
    let dir = tempfile::tempdir().unwrap();
    let mut rows = TWO_EPOCHS.to_vec();
    rows.remove(4);
    let old = file_at_0009(&dir.path().join("old.db"), &rows).await;
    assert_0010_fails_cleanly(
        &old,
        "NOT NULL constraint failed: paper_session_events.ts_ist",
    )
    .await;
}

#[tokio::test]
async fn session_event_requires_audit_link() {
    let s = SqliteStore::open_in_memory().await.unwrap();
    for sql in [
        "INSERT INTO paper_session_events (session, event, ts_ist, actor) \
         VALUES (1, 'opened', 't', 'a')",
        // The backfill's own shape is refused once the migration is done.
        "INSERT INTO paper_session_events (session, event, ts_ist, actor, audit_seq) \
         VALUES (1, 'opened', 't', 'migration_0010', NULL)",
    ] {
        refused(&s.pool, sql, "needs an audit link").await;
    }
    assert_eq!(events(&s.pool).await, []);
}

#[tokio::test]
async fn session_events_cannot_be_replaced_and_audit_seq_is_unique() {
    let s = SqliteStore::open_in_memory().await.unwrap();
    let ok = "INSERT INTO paper_session_events (id, session, event, ts_ist, actor, audit_seq) \
              VALUES (1, 1, 'opened', 't', 'a', 5)";
    sqlx::query(ok).execute(&s.pool).await.unwrap();
    let kept = events(&s.pool).await;
    for sql in [
        // The same id with a fresh audit link, then a fresh id with the same audit link.
        "INSERT OR REPLACE INTO paper_session_events \
         (id, session, event, ts_ist, actor, audit_seq) VALUES (1, 2, 'resumed', 'u', 'b', 6)",
        "INSERT OR REPLACE INTO paper_session_events \
         (id, session, event, ts_ist, actor, audit_seq) VALUES (2, 2, 'resumed', 'u', 'b', 5)",
    ] {
        refused(&s.pool, sql, "is append-only").await;
    }
    assert_eq!(events(&s.pool).await, kept);
    // The column itself is unique, with or without that trigger.
    sqlx::query("DROP TRIGGER paper_session_events_no_replace")
        .execute(&s.pool)
        .await
        .unwrap();
    refused(
        &s.pool,
        "INSERT INTO paper_session_events (session, event, ts_ist, actor, audit_seq) \
         VALUES (2, 'resumed', 'u', 'b', 5)",
        "UNIQUE constraint failed: paper_session_events.audit_seq",
    )
    .await;
}

#[tokio::test]
async fn session_event_columns_are_checked() {
    let s = SqliteStore::open_in_memory().await.unwrap();
    // (id, session, event, ts_ist, actor, audit_seq); `%.Nc` is N characters.
    for (sql, why) in [
        (
            "INSERT INTO paper_session_events VALUES (0, 1, 'opened', 't', 'a', 1)",
            "CHECK constraint failed: id >= 1",
        ),
        (
            "INSERT INTO paper_session_events VALUES (1, 0, 'opened', 't', 'a', 1)",
            "CHECK constraint failed: session >= 1",
        ),
        (
            "INSERT INTO paper_session_events VALUES (1, 'one', 'opened', 't', 'a', 1)",
            "cannot store TEXT value in INTEGER column paper_session_events.session",
        ),
        (
            "INSERT INTO paper_session_events VALUES (1, 1.5, 'opened', 't', 'a', 1)",
            "cannot store REAL value in INTEGER column paper_session_events.session",
        ),
        (
            "INSERT INTO paper_session_events VALUES (1, 1, 'closed', 't', 'a', 1)",
            "CHECK constraint failed: event IN ('opened', 'resumed')",
        ),
        (
            "INSERT INTO paper_session_events \
             VALUES (1, 1, 'opened', printf('%.65c', 't'), 'a', 1)",
            "CHECK constraint failed: length(ts_ist) <= 64",
        ),
        (
            "INSERT INTO paper_session_events \
             VALUES (1, 1, 'opened', 't', printf('%.501c', 'a'), 1)",
            "CHECK constraint failed: length(actor) <= 500",
        ),
        (
            "INSERT INTO paper_session_events VALUES (1, 1, 'opened', 't', 'a', 0)",
            "CHECK constraint failed: audit_seq >= 1",
        ),
        (
            "INSERT INTO paper_session_events VALUES (1, 1, 'opened', 't', 'a', -7)",
            "CHECK constraint failed: audit_seq >= 1",
        ),
    ] {
        refused(&s.pool, sql, why).await;
    }
    assert_eq!(events(&s.pool).await, []);
    sqlx::query(
        "INSERT INTO paper_session_events \
         VALUES (1, 1, 'opened', printf('%.64c', 't'), printf('%.500c', 'a'), 1)",
    )
    .execute(&s.pool)
    .await
    .unwrap();
    let want = (
        1,
        1,
        "opened".to_owned(),
        "t".repeat(64),
        "a".repeat(500),
        Some(1),
    );
    assert_eq!(events(&s.pool).await, [want]);
}

/// The line time and the audit time differ here, to show which one the event takes.
fn opening(epoch: u32) -> LedgerEntry {
    LedgerEntry {
        epoch,
        kind: "opening".into(),
        amount: Decimal::ONE_HUNDRED,
        ref_id: None,
        ts_ist_rfc3339: "2026-03-02T09:00:00+05:30".into(),
        fill: None,
    }
}

/// Rows in (ledger, audit log, session events).
async fn counts(s: &SqliteStore) -> (i64, i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM paper_ledger), (SELECT COUNT(*) FROM audit_log), \
         (SELECT COUNT(*) FROM paper_session_events)",
    )
    .fetch_one(&s.pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn first_open_writes_line_event_audit_atomically() {
    for boom in [
        "CREATE TRIGGER boom BEFORE INSERT ON paper_ledger BEGIN SELECT RAISE(ABORT, 'x'); END",
        "CREATE TRIGGER boom BEFORE INSERT ON audit_log BEGIN SELECT RAISE(ABORT, 'x'); END",
        "CREATE TRIGGER boom BEFORE INSERT ON paper_session_events \
         BEGIN SELECT RAISE(ABORT, 'x'); END",
    ] {
        let s = SqliteStore::open_in_memory().await.unwrap();
        sqlx::query(boom).execute(&s.pool).await.unwrap();
        let draft = test_reset_draft(1);
        assert_eq!(
            s.ledger_new_epoch(&opening(1), 0, &draft, test_chain).await,
            Err(RepoError::Other),
            "{boom}"
        );
        assert_eq!(counts(&s).await, (0, 0, 0), "{boom}");
        sqlx::query("DROP TRIGGER boom")
            .execute(&s.pool)
            .await
            .unwrap();
        assert_eq!(
            s.ledger_new_epoch(&opening(1), 0, &draft, test_chain).await,
            Ok(1)
        );
        assert_eq!(counts(&s).await, (1, 1, 1), "{boom}");
    }
}

#[tokio::test]
async fn first_open_event_links_its_audit_row() {
    let s = SqliteStore::open_in_memory().await.unwrap();
    // Earlier audit rows, so the link differs from the event id and the session number.
    for _ in 0..3 {
        let mut tx = s.pool.begin().await.unwrap();
        append_in_tx(&mut tx, &test_draft("k"), test_chain)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    // The longest actor the audit log accepts must not fail on the event.
    let mut draft = test_reset_draft(1);
    draft.actor = "a".repeat(MAX_ACTOR);
    s.ledger_new_epoch(&opening(1), 0, &draft, test_chain)
        .await
        .unwrap();
    let line_ts = opening(1).ts_ist_rfc3339;
    assert_ne!(line_ts, draft.ts_ist_rfc3339);
    let actor = draft.actor.clone();
    let want = (1, 1, "opened".to_owned(), line_ts, actor, Some(4));
    assert_eq!(events(&s.pool).await, [want]);
    let audit = s.audit_read_all().await.unwrap();
    assert_eq!((audit[3].seq, &audit[3].draft), (4, &draft));

    // A later new epoch writes its own event; a refused one writes none.
    draft.actor = "tester".into();
    draft.payload = test_reset_draft(2).payload;
    assert_eq!(
        s.ledger_new_epoch(&opening(2), 0, &draft, test_chain).await,
        Err(RepoError::Conflict)
    );
    assert_eq!(counts(&s).await, (1, 4, 1));
    s.ledger_new_epoch(&opening(2), 1, &draft, test_chain)
        .await
        .unwrap();
    let all = events(&s.pool).await;
    assert_eq!((all.len(), all[1].1, all[1].5), (2, 2, Some(5)));
}

#[tokio::test]
async fn fresh_db_restarts_after_first_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("new.db");
    let s = SqliteStore::open_anchored(&path, test_chain).await.unwrap();
    s.ledger_new_epoch(&opening(1), 0, &test_reset_draft(1), test_chain)
        .await
        .unwrap();
    let stored = events(&s.pool).await;
    s.pool.close().await;
    drop(s);
    let s = SqliteStore::open_anchored(&path, test_chain).await.unwrap();
    assert_eq!(s.ledger_current_epoch().await.unwrap(), [opening(1)]);
    assert_eq!(events(&s.pool).await, stored);
    assert_eq!(counts(&s).await, (1, 1, 1));
}

/// A session with its opening line, `paper_reset` row and linked `opened` event, written by raw
/// SQL so that event ids need not follow session numbers.
async fn raw_session(s: &SqliteStore, line: &LedgerEntry, event_ts: &str) {
    let mut tx = s.pool.begin().await.unwrap();
    let draft = test_reset_draft(line.epoch);
    let seq = append_in_tx(&mut tx, &draft, test_chain).await.unwrap();
    sqlx::query(
        "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) VALUES (?, 'opening', ?, ?)",
    )
    .bind(line.epoch)
    .bind(line.amount.to_string())
    .bind(&line.ts_ist_rfc3339)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO paper_session_events (session, event, ts_ist, actor, audit_seq) \
         VALUES (?, 'opened', ?, 'a', ?)",
    )
    .bind(line.epoch)
    .bind(event_ts)
    .bind(i64::try_from(seq).unwrap())
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// AC-15: P#1 holds the latest event id, with an earlier `ts_ist` than P#2's and a lower
/// session number, so both `MAX(epoch)` and time order would pick P#2.
#[tokio::test]
async fn active_session_is_latest_event_id() {
    let s = SqliteStore::open_in_memory().await.unwrap();
    let cash = |epoch, rupees: i64| LedgerEntry {
        amount: Decimal::from(rupees),
        ..opening(epoch)
    };
    let (one, two) = (cash(1, 40_000), cash(2, 100_000));
    raw_session(&s, &two, "2026-03-05T09:00:00+05:30").await;
    raw_session(&s, &one, "2026-03-02T09:00:00+05:30").await;
    let read = PaperLedgerRepo::current_epoch(&s).await;
    assert_eq!(read, Ok(vec![one.clone()]));

    let charge = |epoch| {
        crate::ledger::tests::pair(LedgerEntry {
            amount: Decimal::NEGATIVE_ONE,
            ..opening(epoch)
        })
    };
    let wrote = PaperLedgerRepo::append_many(&s, charge(2).to_vec()).await;
    assert_eq!(wrote, Err(RepoError::Conflict));
    assert_eq!(counts(&s).await, (2, 2, 2));
    s.ledger_append_many(&charge(1)).await.unwrap();
    let [fee, buy] = charge(1);
    assert_eq!(s.ledger_current_epoch().await, Ok(vec![one, fee, buy]));

    // The next session follows the highest number, not the active one.
    let (two, three) = (test_reset_draft(2), test_reset_draft(3));
    let reused = s.ledger_new_epoch(&opening(2), 4, &two, test_chain).await;
    assert_eq!(reused, Err(RepoError::Conflict));
    assert_eq!(counts(&s).await, (4, 2, 2));
    let next = s.ledger_new_epoch(&opening(3), 4, &three, test_chain).await;
    assert_eq!(next, Ok(3));
    assert_eq!(s.ledger_current_epoch().await, Ok(vec![opening(3)]));
    let stale = s.ledger_append_many(&charge(1)).await;
    assert_eq!(stale, Err(RepoError::Conflict));
    assert_eq!(counts(&s).await, (5, 3, 3));
}

/// CR-373-1: the P17 count is a `COUNT(*)` of the active session (the latest event's), equal to
/// `current_epoch().len()`, never of `MAX(epoch)`, which holds more lines here.
#[tokio::test]
async fn active_session_line_count_matches_current_epoch_len_on_sqlite() {
    let s = SqliteStore::open_in_memory().await.unwrap();
    let count = PaperLedgerRepo::active_session_line_count(&s).await;
    assert_eq!(count, Ok(0), "an empty ledger counts 0");
    raw_session(&s, &opening(2), "2026-03-05T09:00:00+05:30").await;
    raw_session(&s, &opening(1), "2026-03-02T09:00:00+05:30").await;
    let charge = LedgerEntry {
        amount: Decimal::NEGATIVE_ONE,
        ..opening(1)
    };
    s.ledger_append_many(&crate::ledger::tests::pair(charge))
        .await
        .unwrap();
    for _ in 0..3 {
        sqlx::query(
            "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) \
             VALUES (2, 'charge', '-1', '2026-03-05T09:15:00+05:30')",
        )
        .execute(&s.pool)
        .await
        .unwrap();
    }
    let len = s.ledger_current_epoch().await.unwrap().len();
    assert_eq!(
        (len, counts(&s).await.0),
        (3, 7),
        "active 3, session 2 holds 4"
    );
    assert_eq!(PaperLedgerRepo::active_session_line_count(&s).await, Ok(3));
    assert_eq!(
        s.ledger_active_line_count().await,
        Ok(3),
        "the override, not the default"
    );
}
