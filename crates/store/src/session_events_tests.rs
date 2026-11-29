//! Paper session events (migration 0010): the upgrade from 0009, the append-only and
//! audit-link rules, the event written by first open, and the check every ledger read makes.

use std::path::Path;

use bazaar_core::ports::{LedgerEntry, RepoError};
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
    assert_eq!(ledger_schema(&s.pool).await, table);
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
    // A linked event takes the id after the backfill.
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

async fn raw_line(s: &SqliteStore, epoch: i64, kind: &str) {
    sqlx::query(
        "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) \
         VALUES (?, ?, '1', '2026-03-02T09:00:00+05:30')",
    )
    .bind(epoch)
    .bind(kind)
    .execute(&s.pool)
    .await
    .unwrap();
}

/// A real audit row; returns its seq.
async fn audit_row(s: &SqliteStore, kind: &str, payload: &str) -> i64 {
    let mut draft = test_draft(kind);
    draft.payload = payload.to_owned();
    let mut tx = s.pool.begin().await.unwrap();
    let seq = append_in_tx(&mut tx, &draft, test_chain).await.unwrap();
    tx.commit().await.unwrap();
    i64::try_from(seq).unwrap()
}

async fn raw_event(s: &SqliteStore, session: i64, event: &str, actor: &str, link: Option<i64>) {
    sqlx::query(
        "INSERT INTO paper_session_events (session, event, ts_ist, actor, audit_seq) \
         VALUES (?, ?, 't', ?, ?)",
    )
    .bind(session)
    .bind(event)
    .bind(actor)
    .bind(link)
    .execute(&s.pool)
    .await
    .unwrap();
}

/// An event with a correct link, so only what the caller leaves out or adds can be wrong.
async fn linked_event(s: &SqliteStore, session: i64, event: &str) {
    let payload = format!("{{\"epoch\":{session}}}");
    let seq = audit_row(s, "paper_reset", &payload).await;
    raw_event(s, session, event, "tester", Some(seq)).await;
}

/// No events, and one opening line for each of `epochs`, written past the app.
async fn bare_epochs(epochs: &[i64]) -> SqliteStore {
    let s = SqliteStore::open_in_memory().await.unwrap();
    for &epoch in epochs {
        raw_line(&s, epoch, "opening").await;
    }
    s
}

/// Epoch 1 opened the real way.
async fn one_session() -> SqliteStore {
    let s = SqliteStore::open_in_memory().await.unwrap();
    s.ledger_new_epoch(&opening(1), 0, &test_reset_draft(1), test_chain)
        .await
        .unwrap();
    s
}

/// Both reads, the append check and a new epoch are `Corrupt`, and nothing is written. The
/// writes are otherwise valid (current epoch, true tail, a draft naming the next epoch).
async fn assert_corrupt(s: &SqliteStore, case: &str) {
    let (max, tail): (u32, u32) =
        sqlx::query_as("SELECT COALESCE(MAX(epoch), 0), COALESCE(MAX(id), 0) FROM paper_ledger")
            .fetch_one(&s.pool)
            .await
            .unwrap();
    let before = (counts(s).await, events(&s.pool).await);
    let corrupt = Some(RepoError::Corrupt);
    assert_eq!(s.ledger_current_epoch().await.err(), corrupt, "{case}");
    let since = s.ledger_lines_since(chrono::NaiveDate::MIN).await;
    assert_eq!(since.err(), corrupt, "{case}");
    let mut line = opening(max.max(1));
    line.kind = "charge".into();
    assert_eq!(s.ledger_append(&line).await.err(), corrupt, "{case}");
    assert_eq!(s.ledger_append_many(&[]).await.err(), corrupt, "{case}");
    let (next, draft) = (opening(max + 1), test_reset_draft(max + 1));
    let new = s
        .ledger_new_epoch(&next, u64::from(tail), &draft, test_chain)
        .await;
    assert_eq!(new.err(), corrupt, "{case}");
    // A stale tail too: the broken state is reported before any other refusal.
    let stale = s
        .ledger_new_epoch(&next, u64::from(tail) + 1, &draft, test_chain)
        .await;
    assert_eq!(stale.err(), corrupt, "{case}");
    assert_eq!((counts(s).await, events(&s.pool).await), before, "{case}");
}

#[tokio::test]
async fn session_events_inconsistent_with_ledger_is_corrupt() {
    // A non-empty ledger with no event.
    assert_corrupt(&bare_epochs(&[1]).await, "lines, no event").await;
    // Events on an empty ledger.
    let s = bare_epochs(&[]).await;
    linked_event(&s, 1, "opened").await;
    assert_corrupt(&s, "event, empty ledger").await;
    // An event for a session whose lines have no opening line.
    let s = one_session().await;
    raw_line(&s, 2, "charge").await;
    linked_event(&s, 2, "opened").await;
    assert_corrupt(&s, "no opening line").await;
    // An event above the max epoch.
    let s = one_session().await;
    linked_event(&s, 2, "opened").await;
    assert_corrupt(&s, "above the max epoch").await;
    // `resumed` before `opened`.
    let s = bare_epochs(&[1]).await;
    linked_event(&s, 1, "resumed").await;
    linked_event(&s, 1, "opened").await;
    assert_corrupt(&s, "resumed before opened").await;
    // An epoch with lines but no `opened`: the newest, then an older one.
    let s = one_session().await;
    raw_line(&s, 2, "opening").await;
    assert_corrupt(&s, "newest epoch not opened").await;
    let s = bare_epochs(&[1, 2]).await;
    linked_event(&s, 2, "opened").await;
    assert_corrupt(&s, "older epoch not opened").await;
    // Two `opened` events for one session.
    let s = one_session().await;
    linked_event(&s, 1, "opened").await;
    assert_corrupt(&s, "opened twice").await;
}

#[tokio::test]
async fn session_event_without_audit_row_is_corrupt() {
    // (audit kind, payload) linked from session 1's `opened` event.
    for (kind, payload) in [
        ("approval", r#"{"epoch":1}"#),
        ("paper_reset", r#"{"epoch":2}"#),
        ("paper_reset", r#"{"epoch":12}"#),
        ("paper_reset", r#"{"epoch":"1"}"#),
        ("paper_reset", r#"{"epoch":1.0}"#),
        ("paper_reset", r#"{"session":{"epoch":1}}"#),
        ("paper_reset", r#"{"note":"\"epoch\":1"}"#),
        ("paper_reset", r#"{"epoch":1"#),
        ("paper_reset", r#"{"epoch":1}x"#),
        ("paper_reset", "{}"),
    ] {
        let s = bare_epochs(&[1]).await;
        let seq = audit_row(&s, kind, payload).await;
        raw_event(&s, 1, "opened", "tester", Some(seq)).await;
        assert_corrupt(&s, &format!("{kind} {payload}")).await;
    }
    // A link to a row that does not exist.
    let s = bare_epochs(&[1]).await;
    raw_event(&s, 1, "opened", "tester", Some(99)).await;
    assert_corrupt(&s, "no audit row").await;
    // Any `resumed` is `Corrupt` until slice 8, even with a matching row.
    let s = one_session().await;
    linked_event(&s, 1, "resumed").await;
    assert_corrupt(&s, "resumed").await;
    // Also in `opened`'s place, where the one-event-per-epoch rule cannot be what refuses.
    let s = bare_epochs(&[1]).await;
    linked_event(&s, 1, "resumed").await;
    assert_corrupt(&s, "resumed only").await;
    // The payload is parsed: spacing, key order and other keys do not matter.
    let s = bare_epochs(&[1]).await;
    let seq = audit_row(&s, "paper_reset", r#"{ "a": [2], "epoch" : 1 }"#).await;
    raw_event(&s, 1, "opened", "tester", Some(seq)).await;
    assert_eq!(s.ledger_current_epoch().await.map(|l| l.len()), Ok(1));
}

/// RG-217-3: only a NULL link is exempt. The actor text decides nothing.
#[tokio::test]
async fn forged_migration_actor_is_not_exempt() {
    let s = bare_epochs(&[1]).await;
    raw_event(&s, 1, "opened", "migration_0010", Some(99)).await;
    assert_corrupt(&s, "forged actor").await;
    let s = bare_epochs(&[1]).await;
    sqlx::query("DROP TRIGGER paper_session_events_audit_link")
        .execute(&s.pool)
        .await
        .unwrap();
    raw_event(&s, 1, "opened", "someone else", None).await;
    assert_eq!(s.ledger_current_epoch().await.map(|l| l.len()), Ok(1));
    // The exemption is from the link only: an unlinked `resumed` is still refused.
    raw_event(&s, 1, "resumed", "migration_0010", None).await;
    assert_corrupt(&s, "unlinked resumed").await;
}

/// RG-218-1: the upgrade fixture's `resumed` row links to an audit row that does not exist.
#[tokio::test]
async fn upgrade_fixture_forged_resumed_is_corrupt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    file_at_0009(&path, &TWO_EPOCHS).await.close().await;
    let s = SqliteStore::open_anchored(&path, test_chain).await.unwrap();
    // The backfill alone is accepted, with no audit rows at all.
    assert_eq!(s.ledger_current_epoch().await.map(|l| l.len()), Ok(3));
    raw_event(&s, 2, "resumed", "a", Some(1)).await;
    s.pool.close().await;
    drop(s);
    let s = SqliteStore::open_anchored(&path, test_chain).await.unwrap();
    assert_corrupt(&s, "upgrade fixture").await;
}

/// The check runs again before the commit, so a reset can't store what no read would accept.
#[tokio::test]
async fn new_epoch_whose_audit_row_does_not_name_it_stores_nothing() {
    let s = one_session().await;
    let lines = s.ledger_current_epoch().await.unwrap();
    for draft in [test_reset_draft(1), test_draft("paper_reset")] {
        assert_eq!(
            s.ledger_new_epoch(&opening(2), 1, &draft, test_chain).await,
            Err(RepoError::Corrupt),
            "{}",
            draft.payload
        );
        assert_eq!(counts(&s).await, (1, 1, 1), "{}", draft.payload);
    }
    assert_eq!(s.ledger_current_epoch().await, Ok(lines));
    let ok = s
        .ledger_new_epoch(&opening(2), 1, &test_reset_draft(2), test_chain)
        .await;
    assert_eq!(ok, Ok(2));
}
