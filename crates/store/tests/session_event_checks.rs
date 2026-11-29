//! F10 slice 10 / 2b acceptance (AC-9, AC-16, AC-17, AC-42): the session event checks on the
//! ledger read side, through the store's public API on temp file databases.
//!
//! `RepoError` has one `Corrupt` category, so "which rule refused" is proved by construction:
//! every refused database has exactly one defect, and `valid_event_sets_are_accepted` shows the
//! same builder without a defect is accepted.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

use bazaar_core::ports::{AuditDraft, AuditRepo, LedgerEntry, RepoError};
use bazaar_store::SqliteStore;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::SqlitePool;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

const TS: &str = "2026-03-02T09:00:00+05:30";

/// Not the production hash: these stores are opened without chain verification, or with this
/// same function.
fn chain(prev: &[u8; 32], seq: u64, d: &AuditDraft) -> [u8; 32] {
    let mut h = *prev;
    h[0] = h[0].wrapping_add(1);
    h[1] = u8::try_from(seq % 251).unwrap();
    h[2] = u8::try_from(d.payload.len() % 251).unwrap();
    h
}

fn draft(kind: &str, payload: &str) -> AuditDraft {
    AuditDraft {
        ts_ist_rfc3339: TS.to_owned(),
        actor: "tester".to_owned(),
        kind: kind.to_owned(),
        payload: payload.to_owned(),
    }
}

/// The payload shape the paper account writes for a reset.
fn payload(epoch: u32) -> String {
    format!(r#"{{"actor":"tester","epoch":{epoch},"opening":"100000","reason":"initial"}}"#)
}

fn entry(epoch: u32, kind: &str, amount: i64) -> LedgerEntry {
    LedgerEntry {
        epoch,
        kind: kind.to_owned(),
        amount: Decimal::from(amount),
        ref_id: None,
        ts_ist_rfc3339: TS.to_owned(),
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

/// A migrated temp file database: the store under test and a raw connection to forge rows.
struct Db {
    _dir: tempfile::TempDir,
    path: PathBuf,
    store: SqliteStore,
    raw: SqlitePool,
}

impl Db {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let store = SqliteStore::open(&path).await.unwrap();
        let raw = raw_pool(&path).await;
        Self {
            _dir: dir,
            path,
            store,
            raw,
        }
    }

    async fn exec(&self, sql: &'static str) {
        sqlx::query(sql).execute(&self.raw).await.unwrap();
    }

    async fn line(&self, epoch: u32, kind: &str) {
        sqlx::query(
            "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) VALUES (?, ?, '100000', ?)",
        )
        .bind(i64::from(epoch))
        .bind(kind.to_owned())
        .bind(TS)
        .execute(&self.raw)
        .await
        .unwrap();
    }

    /// A real audit row; returns its `seq`.
    async fn audit(&self, kind: &str, payload: &str) -> i64 {
        let row = AuditRepo::append(&self.store, draft(kind, payload), chain)
            .await
            .unwrap();
        i64::try_from(row.seq).unwrap()
    }

    async fn event(&self, session: u32, event: &str, actor: &str, audit_seq: Option<i64>) {
        sqlx::query(
            "INSERT INTO paper_session_events (session, event, ts_ist, actor, audit_seq) \
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(i64::from(session))
        .bind(event.to_owned())
        .bind(TS)
        .bind(actor.to_owned())
        .bind(audit_seq)
        .execute(&self.raw)
        .await
        .unwrap();
    }

    /// An `opened` event with its own correct `paper_reset` audit row.
    async fn linked_opened(&self, session: u32) {
        let seq = self.audit("paper_reset", &payload(session)).await;
        self.event(session, "opened", "tester", Some(seq)).await;
    }

    /// A consistent session: opening line, audit row and `opened` event.
    async fn session(&self, session: u32) {
        self.line(session, "opening").await;
        self.linked_opened(session).await;
    }

    /// Session 1 whose only `opened` event links to an audit row of `kind` and `payload`.
    async fn with_link(kind: &str, payload: &str) -> Self {
        let db = Self::new().await;
        db.line(1, "opening").await;
        let seq = db.audit(kind, payload).await;
        db.event(1, "opened", "tester", Some(seq)).await;
        db
    }

    /// Every stored row of the three tables, so a refused call can be shown to write nothing.
    async fn dump(&self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT 'L ' || quote(id) || quote(epoch) || quote(kind) || quote(amount) || \
               quote(ref_id) || quote(ts_ist) FROM paper_ledger \
             UNION ALL SELECT 'E ' || quote(id) || quote(session) || quote(event) || \
               quote(ts_ist) || quote(actor) || quote(audit_seq) FROM paper_session_events \
             UNION ALL SELECT 'A ' || quote(seq) || quote(kind) || quote(payload) || \
               quote(hash) FROM audit_log",
        )
        .fetch_all(&self.raw)
        .await
        .unwrap()
    }

    /// (highest ledger epoch, ledger tail id)
    async fn max_epoch_and_tail(&self) -> (u32, u64) {
        let (e, t): (i64, i64) = sqlx::query_as(
            "SELECT COALESCE(MAX(epoch), 0), COALESCE(MAX(id), 0) FROM paper_ledger",
        )
        .fetch_one(&self.raw)
        .await
        .unwrap();
        (u32::try_from(e).unwrap(), u64::try_from(t).unwrap())
    }

    /// The read, both appends and a new epoch are each `Corrupt` and write nothing. Every
    /// write is otherwise valid (current epoch, right tail, matching audit draft).
    async fn assert_corrupt(&self, case: &str) {
        let before = self.dump().await;
        let (max, tail) = self.max_epoch_and_tail().await;
        assert_eq!(
            self.store.ledger_current_epoch().await,
            Err(RepoError::Corrupt),
            "{case}: read"
        );
        let line = entry(max.max(1), "charge", -1);
        assert_eq!(
            self.store.ledger_append(&line).await,
            Err(RepoError::Corrupt),
            "{case}: append"
        );
        assert_eq!(
            self.store.ledger_append_many(&[line.clone(), line]).await,
            Err(RepoError::Corrupt),
            "{case}: append_many"
        );
        assert_eq!(
            self.store
                .ledger_new_epoch(
                    &entry(max + 1, "opening", 100_000),
                    tail,
                    &draft("paper_reset", &payload(max + 1)),
                    chain,
                )
                .await,
            Err(RepoError::Corrupt),
            "{case}: new_epoch"
        );
        assert_eq!(self.dump().await, before, "{case}: wrote or repaired a row");
    }

    /// The read, an append and a new epoch all succeed, and the result still reads.
    async fn assert_accepted(&self, case: &str) {
        let (max, _) = self.max_epoch_and_tail().await;
        let lines = self.store.ledger_current_epoch().await;
        assert!(lines.is_ok(), "{case}: read {lines:?}");
        assert_eq!(
            self.store.ledger_append(&entry(max, "charge", -1)).await,
            Ok(()),
            "{case}: append"
        );
        let (_, tail) = self.max_epoch_and_tail().await;
        let next = entry(max + 1, "opening", 100_000);
        assert_eq!(
            self.store
                .ledger_new_epoch(&next, tail, &draft("paper_reset", &payload(max + 1)), chain)
                .await,
            Ok(max + 1),
            "{case}: new_epoch"
        );
        assert_eq!(
            self.store.ledger_current_epoch().await,
            Ok(vec![next]),
            "{case}: read after new_epoch"
        );
    }
}

// Positive controls

#[tokio::test]
async fn valid_event_sets_are_accepted() {
    let one = Db::new().await;
    one.session(1).await;
    one.assert_accepted("one session").await;

    let two = Db::new().await;
    // Unrelated audit rows, so a link's seq differs from the session and event ids.
    two.audit("order.created", "{}").await;
    two.session(1).await;
    two.audit("order.created", "{}").await;
    two.session(2).await;
    two.assert_accepted("two sessions").await;
}

#[tokio::test]
async fn ac17_empty_ledger_with_no_events_is_not_corrupt() {
    let db = Db::new().await;
    assert_eq!(db.store.ledger_current_epoch().await, Ok(vec![]));
    assert_eq!(
        db.store.ledger_append(&entry(1, "charge", -1)).await,
        Err(RepoError::Conflict)
    );
    assert_eq!(db.dump().await, Vec::<String>::new());
}

#[tokio::test]
async fn ac16_ac42_fresh_db_first_open_restarts_not_corrupt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("new.db");
    let opening = entry(1, "opening", 100_000);
    let first = SqliteStore::open_anchored(&path, chain).await.unwrap();
    assert_eq!(
        first
            .ledger_new_epoch(&opening, 0, &draft("paper_reset", &payload(1)), chain)
            .await,
        Ok(1)
    );
    assert_eq!(
        first.ledger_current_epoch().await,
        Ok(vec![opening.clone()])
    );
    drop(first);
    let again = SqliteStore::open_anchored(&path, chain).await.unwrap();
    assert_eq!(again.ledger_current_epoch().await, Ok(vec![opening]));
    assert_eq!(again.ledger_append(&entry(1, "charge", -1)).await, Ok(()));
    assert_eq!(again.ledger_current_epoch().await.unwrap().len(), 2);
}

// AC-17: events and ledger disagree

#[tokio::test]
async fn session_events_inconsistent_with_ledger_is_corrupt_ac17_ledger_without_events() {
    let db = Db::new().await;
    db.line(1, "opening").await;
    db.assert_corrupt("non-empty ledger with no event").await;
}

#[tokio::test]
async fn session_events_inconsistent_with_ledger_is_corrupt_ac17_events_on_empty_ledger() {
    let db = Db::new().await;
    db.linked_opened(1).await;
    db.assert_corrupt("event on an empty ledger").await;
}

#[tokio::test]
async fn session_events_inconsistent_with_ledger_is_corrupt_ac17_event_without_opening_line() {
    // Above the highest ledger epoch.
    let above = Db::new().await;
    above.session(1).await;
    above.linked_opened(2).await;
    above.assert_corrupt("event above the max epoch").await;

    // Inside the range, but the session has no line at all.
    let gap = Db::new().await;
    gap.session(1).await;
    gap.session(3).await;
    gap.linked_opened(2).await;
    gap.assert_corrupt("event for a session with no lines")
        .await;

    // The session has lines but no opening line.
    let headless = Db::new().await;
    headless.session(1).await;
    headless.line(2, "charge").await;
    headless.linked_opened(2).await;
    headless
        .assert_corrupt("event for a session with no opening line")
        .await;
}

#[tokio::test]
async fn session_events_inconsistent_with_ledger_is_corrupt_ac17_resumed_before_opened() {
    let db = Db::new().await;
    db.line(1, "opening").await;
    let seq = db.audit("paper_reset", &payload(1)).await;
    db.event(1, "resumed", "tester", Some(seq)).await;
    db.linked_opened(1).await;
    db.assert_corrupt("resumed before opened").await;
}

#[tokio::test]
async fn session_events_inconsistent_with_ledger_is_corrupt_ac17_epoch_without_opened() {
    // The newest epoch lacks its event.
    let newest = Db::new().await;
    newest.session(1).await;
    newest.line(2, "opening").await;
    newest.assert_corrupt("newest epoch without opened").await;

    // An older epoch lacks its event: every epoch is checked, not only the current one.
    let older = Db::new().await;
    older.line(1, "opening").await;
    older.session(2).await;
    older.assert_corrupt("older epoch without opened").await;

    // Lines of an epoch that has neither an opening line nor an event.
    let stray = Db::new().await;
    stray.line(1, "charge").await;
    stray.session(2).await;
    stray.assert_corrupt("stray lines without opened").await;
}

/// "Every ledger read" (AC-17) includes the cross-session read, whatever day it asks for.
#[tokio::test]
async fn ac17_lines_since_is_corrupt_on_an_event_mismatch() {
    let good = Db::new().await;
    good.session(1).await;
    assert!(good.store.ledger_lines_since(NaiveDate::MIN).await.is_ok());

    let no_event = Db::new().await;
    no_event.line(1, "opening").await;
    let orphan = Db::new().await;
    orphan.linked_opened(1).await;
    let bad_link = Db::with_link("approve", &payload(1)).await;
    for (case, db) in [
        ("ledger without events", no_event),
        ("events on an empty ledger", orphan),
        ("mismatched audit link", bad_link),
    ] {
        for day in [NaiveDate::MIN, NaiveDate::MAX] {
            assert_eq!(
                db.store.ledger_lines_since(day).await,
                Err(RepoError::Corrupt),
                "{case} {day}"
            );
        }
    }
}

/// Events or audit rows that cannot be read are never taken as consistent.
#[tokio::test]
async fn ac17_ac42_unreadable_events_or_audit_log_fail_closed() {
    for (table, drop_sql) in [
        ("paper_session_events", "DROP TABLE paper_session_events"),
        ("audit_log", "DROP TABLE audit_log"),
    ] {
        let db = Db::new().await;
        db.session(1).await;
        db.exec(drop_sql).await;
        assert!(db.store.ledger_current_epoch().await.is_err(), "{table}");
        assert!(
            db.store
                .ledger_append(&entry(1, "charge", -1))
                .await
                .is_err(),
            "{table}"
        );
        assert!(
            db.store
                .ledger_new_epoch(
                    &entry(2, "opening", 100_000),
                    1,
                    &draft("paper_reset", &payload(2)),
                    chain,
                )
                .await
                .is_err(),
            "{table}"
        );
        assert_eq!(db.max_epoch_and_tail().await, (1, 1), "{table}");
    }
}

/// One read transaction: a new epoch landing during a check never makes a good database look
/// inconsistent. It cannot fail falsely; it catches split reads only when they interleave.
#[tokio::test]
async fn ac17_reads_racing_new_epochs_never_see_a_half_state() {
    let db = Db::new().await;
    db.session(1).await;
    for next in 2..=60_u32 {
        let (_, tail) = db.max_epoch_and_tail().await;
        let line = entry(next, "opening", 100_000);
        let audit = draft("paper_reset", &payload(next));
        let (a, b, wrote, c, d) = tokio::join!(
            db.store.ledger_current_epoch(),
            db.store.ledger_current_epoch(),
            db.store.ledger_new_epoch(&line, tail, &audit, chain),
            db.store.ledger_current_epoch(),
            db.store.ledger_current_epoch(),
        );
        assert_eq!(wrote, Ok(next));
        for read in [a, b, c, d] {
            let read = read.expect("a racing read of a consistent database");
            assert_eq!(read.len(), 1);
            assert!(read[0].epoch == next || read[0].epoch == next - 1);
        }
    }
}

// AC-42: the audit link

#[tokio::test]
async fn session_event_without_audit_row_is_corrupt_ac42_missing_row() {
    let db = Db::new().await;
    db.line(1, "opening").await;
    db.event(1, "opened", "tester", Some(999)).await;
    db.assert_corrupt("audit_seq with no audit row").await;
}

#[tokio::test]
async fn session_event_without_audit_row_is_corrupt_ac42_wrong_kind() {
    for kind in [
        "approve",
        "order.created",
        "paper_reset_",
        "PAPER_RESET",
        "paper_resume",
    ] {
        let db = Db::with_link(kind, &payload(1)).await;
        db.assert_corrupt(kind).await;
    }
}

#[tokio::test]
async fn session_event_without_audit_row_is_corrupt_ac42_wrong_session_in_payload() {
    for bad in [
        r#"{"epoch":2}"#,
        // Substring matching would accept these.
        r#"{"epoch":10}"#,
        r#"{"note":"\"epoch\":1","epoch":2}"#,
        r#"{"reason":"\"epoch\":1"}"#,
        r#"{"inner":{"epoch":1}}"#,
        // Not the number 1.
        r#"{"epoch":"1"}"#,
        r#"{"epoch":null}"#,
        r#"{"epoch":-1}"#,
        r#"{"epoch":1.5}"#,
        // 2^32 + 1: a truncating cast would read it as 1.
        r#"{"epoch":4294967297}"#,
        r#"{"epoch":[1]}"#,
        r#"{"Epoch":1}"#,
        "{}",
    ] {
        let db = Db::with_link("paper_reset", bad).await;
        db.assert_corrupt(bad).await;
    }
}

#[tokio::test]
async fn session_event_without_audit_row_is_corrupt_ac42_payload_not_json() {
    for bad in [
        "",
        "epoch=1",
        r#"{"epoch":1"#,
        r#"{"epoch":1} trailing"#,
        r#""epoch":1"#,
        r#"[{"epoch":1}]"#,
        "1",
    ] {
        let db = Db::with_link("paper_reset", bad).await;
        db.assert_corrupt(bad).await;
    }
}

/// The payload is parsed, so key order and spacing do not matter.
#[tokio::test]
async fn ac42_payload_is_parsed_as_json_not_matched_as_text() {
    let db = Db::with_link(
        "paper_reset",
        "{ \"reason\" : \"initial\",\n \"epoch\" : 1 }",
    )
    .await;
    db.assert_accepted("reordered and spaced payload").await;
}

#[tokio::test]
async fn session_event_without_audit_row_is_corrupt_ac42_every_event_is_checked() {
    // An older event's link is bad while the newest is good.
    let older = Db::new().await;
    older.line(1, "opening").await;
    older.event(1, "opened", "tester", Some(999)).await;
    older.session(2).await;
    older.assert_corrupt("older event unlinked").await;

    // Two real paper_reset rows, linked to each other's session.
    let swapped = Db::new().await;
    swapped.line(1, "opening").await;
    swapped.line(2, "opening").await;
    let one = swapped.audit("paper_reset", &payload(1)).await;
    let two = swapped.audit("paper_reset", &payload(2)).await;
    swapped.event(1, "opened", "tester", Some(two)).await;
    swapped.event(2, "opened", "tester", Some(one)).await;
    swapped.assert_corrupt("swapped links").await;
}

/// The check reads the row the event names, not "some matching row".
#[tokio::test]
async fn session_event_without_audit_row_is_corrupt_ac42_matching_row_elsewhere() {
    let db = Db::new().await;
    db.line(1, "opening").await;
    db.audit("paper_reset", &payload(1)).await;
    let other = db.audit("order.created", "{}").await;
    db.event(1, "opened", "tester", Some(other)).await;
    db.assert_corrupt("a matching row exists but is not the linked one")
        .await;
}

/// Until slice 8 adds the switch kind, no `resumed` event is acceptable, however it is linked.
#[tokio::test]
async fn session_event_without_audit_row_is_corrupt_ac42_any_resumed() {
    for kind in ["paper_reset", "paper_resume", "paper_switch"] {
        let db = Db::new().await;
        db.session(1).await;
        db.session(2).await;
        let seq = db.audit(kind, &payload(1)).await;
        db.event(1, "resumed", "tester", Some(seq)).await;
        db.assert_corrupt(kind).await;
    }
}

/// A first open whose audit payload names another session is never readable as good: either
/// the write is refused with nothing stored, or every later read is `Corrupt`.
#[tokio::test]
async fn ac42_first_open_with_a_mismatched_payload_is_never_accepted() {
    let db = Db::new().await;
    let wrote = db
        .store
        .ledger_new_epoch(
            &entry(1, "opening", 100_000),
            0,
            &draft("paper_reset", &payload(2)),
            chain,
        )
        .await;
    if wrote.is_ok() {
        assert_eq!(
            db.store.ledger_current_epoch().await,
            Err(RepoError::Corrupt)
        );
    } else {
        assert_eq!(db.dump().await, Vec::<String>::new());
    }
}

#[tokio::test]
async fn forged_migration_actor_is_not_exempt_ac42() {
    // The backfill's actor text with a link to nothing.
    let missing = Db::new().await;
    missing.line(1, "opening").await;
    missing
        .event(1, "opened", "migration_0010", Some(999))
        .await;
    missing.assert_corrupt("forged actor, no audit row").await;

    // ... and with a link to a row that does not match.
    for (kind, body) in [("approve", payload(1)), ("paper_reset", payload(2))] {
        let db = Db::new().await;
        db.line(1, "opening").await;
        let seq = db.audit(kind, &body).await;
        db.event(1, "opened", "migration_0010", Some(seq)).await;
        db.assert_corrupt(kind).await;
    }
}

/// The exemption is the NULL link alone, whatever the actor says. Only the backfill can store
/// NULL, so the insert trigger is dropped to build the row.
#[tokio::test]
async fn ac42_only_a_null_audit_seq_is_exempt() {
    let db = Db::new().await;
    db.line(1, "opening").await;
    db.exec("DROP TRIGGER paper_session_events_audit_link")
        .await;
    db.event(1, "opened", "someone", None).await;
    db.assert_accepted("NULL link, other actor").await;
}

#[tokio::test]
async fn ac42_a_null_link_does_not_excuse_a_resumed_event() {
    let db = Db::new().await;
    db.line(1, "opening").await;
    db.exec("DROP TRIGGER paper_session_events_audit_link")
        .await;
    db.event(1, "opened", "migration_0010", None).await;
    db.event(1, "resumed", "migration_0010", None).await;
    db.assert_corrupt("resumed with a NULL link").await;
}

// AC-9 and RG-218-1: an upgraded database

/// A two-epoch database as the 0009 build left it, then upgraded by opening the store.
async fn upgraded_two_epochs() -> Db {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    let old_migrations = dir.path().join("through_0009");
    std::fs::create_dir(&old_migrations).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for file in std::fs::read_dir(source).unwrap() {
        let file = file.unwrap();
        let name = file.file_name().into_string().unwrap();
        if name.as_str() < "0010" {
            std::fs::copy(file.path(), old_migrations.join(name)).unwrap();
        }
    }
    let old = raw_pool(&path).await;
    Migrator::new(old_migrations.as_path())
        .await
        .unwrap()
        .run(&old)
        .await
        .unwrap();
    for (epoch, kind) in [(1_i64, "opening"), (1, "charge"), (2, "opening")] {
        sqlx::query(
            "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) VALUES (?, ?, '100000', ?)",
        )
        .bind(epoch)
        .bind(kind)
        .bind(TS)
        .execute(&old)
        .await
        .unwrap();
    }
    old.close().await;
    let store = SqliteStore::open(&path).await.unwrap();
    let raw = raw_pool(&path).await;
    Db {
        _dir: dir,
        path,
        store,
        raw,
    }
}

#[tokio::test]
async fn forged_migration_actor_is_not_exempt_ac42_backfill_rows_are() {
    let db = upgraded_two_epochs().await;
    assert_eq!(
        db.store.ledger_current_epoch().await,
        Ok(vec![entry(2, "opening", 100_000)]),
        "AC-9: the highest epoch is active after the upgrade"
    );
    // Backfilled NULL rows and a new linked row live together.
    db.assert_accepted("upgraded database").await;
}

/// RG-218-1: the raw `resumed` row of the upgrade fixture (`audit_seq` 1, no matching row) is
/// refused, whether open itself or the first ledger read does the refusing.
#[tokio::test]
async fn upgrade_fixture_forged_resumed_is_corrupt() {
    // No audit row 1 at all; then a real row 1 that is a reset of that same session.
    for with_audit_row in [false, true] {
        let db = upgraded_two_epochs().await;
        if with_audit_row {
            assert_eq!(db.audit("paper_reset", &payload(2)).await, 1);
        }
        db.event(2, "resumed", "a", Some(1)).await;
        db.assert_corrupt("upgrade fixture resumed").await;
        let before = db.dump().await;
        match SqliteStore::open(&db.path).await {
            Ok(reopened) => assert_eq!(
                reopened.ledger_current_epoch().await,
                Err(RepoError::Corrupt)
            ),
            Err(e) => assert_eq!(e, RepoError::Corrupt),
        }
        assert_eq!(db.dump().await, before);
    }
}
