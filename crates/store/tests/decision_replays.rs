//! F10 slice 27b1 acceptance (AC-2701..AC-2704): the decision-reply store. Not wired to the
//! server yet; every test opens a temp SQLite file.
//!
//! Names assumed (see the shared list): `bazaar_core::decision_replay::{StoredReply, ReplayOutcome,
//! PutOutcome, ReplayError, ReplayStoreError, DecisionReplayRepo, MAX_TEXT}`; the decision is the
//! existing `bazaar_core::ports::ApprovalDecision`; `StoredReply::new(actor, intent_id, key,
//! decision, outcome, detail, written_at)`; table `decision_replays` with columns actor,
//! `intent_id`, `idem_key`, decision, outcome, detail, `written_at`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use bazaar_core::decision_replay::{
    DecisionReplayRepo, PutOutcome, ReplayError, ReplayOutcome, ReplayStoreError, StoredReply,
};
use bazaar_core::ports::ApprovalDecision;
use bazaar_store::SqliteStore;
use chrono::DateTime;
use chrono::TimeZone;
use chrono_tz::{Asia::Kolkata, Tz};
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;

const KEY: &str = "key-aaaa-0001";
const INTENT: &str = "intent-1";
const INSERT: &str = "INSERT INTO decision_replays \
    (actor, intent_id, idem_key, decision, outcome, detail, written_at) VALUES ";

fn at(h: u32, m: u32, s: u32) -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(2026, 3, 2, h, m, s).unwrap()
}

fn decision_for(outcome: ReplayOutcome) -> ApprovalDecision {
    if outcome == ReplayOutcome::Declined {
        ApprovalDecision::Decline
    } else {
        ApprovalDecision::Approve
    }
}

fn reply(
    actor: &str,
    intent: &str,
    key: &str,
    outcome: ReplayOutcome,
    written: DateTime<Tz>,
) -> StoredReply {
    let d = decision_for(outcome);
    StoredReply::new(actor, intent, key, d, outcome, Some("detail"), written).unwrap()
}

fn base(outcome: ReplayOutcome) -> StoredReply {
    reply("alice", INTENT, KEY, outcome, at(10, 0, 0))
}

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
        let opts = SqliteConnectOptions::new().filename(&path);
        let raw = SqlitePool::connect_with(opts).await.unwrap();
        Self {
            _dir: dir,
            store,
            raw,
        }
    }

    async fn count(&self) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM decision_replays")
            .fetch_one(&self.raw)
            .await
            .unwrap()
    }

    async fn exec(&self, sql: &str) {
        sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()))
            .execute(&self.raw)
            .await
            .unwrap();
    }
}

// ---- AC-2701 ----

#[tokio::test]
async fn put_first_keeps_the_first_reply() {
    let db = Db::new().await;
    let first = base(ReplayOutcome::Blocked);
    assert_eq!(
        db.store.put_first(first.clone()).await.unwrap(),
        PutOutcome::Stored
    );
    // Same triple, different decision, outcome, detail and time: AlreadyStored, row unchanged.
    let second = StoredReply::new(
        "alice",
        INTENT,
        KEY,
        ApprovalDecision::Decline,
        ReplayOutcome::Declined,
        Some("a different detail"),
        at(10, 5, 0),
    )
    .unwrap();
    assert_ne!(second, first);
    assert_eq!(
        db.store.put_first(second).await.unwrap(),
        PutOutcome::AlreadyStored
    );
    assert_eq!(db.count().await, 1);
    let got = db.store.get("alice", INTENT, KEY).await.unwrap().unwrap();
    assert_eq!(got, first);
}

#[tokio::test]
async fn ac2701_placed_first_then_exec_failed_keeps_placed() {
    let db = Db::new().await;
    let first = base(ReplayOutcome::Placed);
    assert_eq!(
        db.store.put_first(first.clone()).await.unwrap(),
        PutOutcome::Stored
    );
    let second = reply(
        "alice",
        INTENT,
        KEY,
        ReplayOutcome::ExecFailed,
        at(10, 5, 0),
    );
    assert_eq!(
        db.store.put_first(second).await.unwrap(),
        PutOutcome::AlreadyStored
    );
    assert_eq!(db.count().await, 1);
    assert_eq!(
        db.store.get("alice", INTENT, KEY).await.unwrap().unwrap(),
        first
    );
}

#[tokio::test]
async fn ac2701_two_puts_at_once_keep_exactly_one_row() {
    let db = Db::new().await;
    let a = base(ReplayOutcome::Blocked);
    let b = reply("alice", INTENT, KEY, ReplayOutcome::Placed, at(10, 0, 1));
    let (ra, rb) = tokio::join!(db.store.put_first(a.clone()), db.store.put_first(b.clone()));
    let mut got = [ra.unwrap(), rb.unwrap()];
    got.sort_by_key(|o| matches!(o, PutOutcome::AlreadyStored));
    assert_eq!(got, [PutOutcome::Stored, PutOutcome::AlreadyStored]);
    assert_eq!(db.count().await, 1);
    let kept = db.store.get("alice", INTENT, KEY).await.unwrap().unwrap();
    assert!(kept == a || kept == b);
}

#[tokio::test]
async fn persisted_key_is_scoped_to_actor() {
    let db = Db::new().await;
    let alice = base(ReplayOutcome::Blocked);
    let bob = reply("bob", INTENT, KEY, ReplayOutcome::Placed, at(10, 0, 0));
    let other_intent = reply(
        "alice",
        "intent-2",
        KEY,
        ReplayOutcome::Expired,
        at(10, 0, 0),
    );
    let other_key = reply(
        "alice",
        INTENT,
        "key-aaaa-0002",
        ReplayOutcome::Declined,
        at(10, 0, 0),
    );
    for r in [&alice, &bob, &other_intent, &other_key] {
        assert_eq!(
            db.store.put_first(r.clone()).await.unwrap(),
            PutOutcome::Stored
        );
    }
    assert_eq!(db.count().await, 4);
    let g = |a: &'static str, i: &'static str, k: &'static str| {
        let s = &db.store;
        async move { s.get(a, i, k).await.unwrap() }
    };
    assert_eq!(g("alice", INTENT, KEY).await.unwrap(), alice);
    assert_eq!(g("bob", INTENT, KEY).await.unwrap(), bob);
    assert_eq!(g("alice", "intent-2", KEY).await.unwrap(), other_intent);
    assert_eq!(
        g("alice", INTENT, "key-aaaa-0002").await.unwrap(),
        other_key
    );
    // A triple never stored is None: not an error and not a neighbour's row.
    assert!(g("carol", INTENT, KEY).await.is_none());
}

#[tokio::test]
async fn ac2701_every_outcome_round_trips_with_and_without_detail() {
    let db = Db::new().await;
    let all = [
        ReplayOutcome::Declined,
        ReplayOutcome::Expired,
        ReplayOutcome::Blocked,
        ReplayOutcome::QuoteDrifted,
        ReplayOutcome::GuardBlocked,
        ReplayOutcome::Placed,
        ReplayOutcome::PlacedUnrecorded,
        ReplayOutcome::ExecFailed,
        ReplayOutcome::DecisionUnconfirmed,
    ];
    for (i, o) in all.into_iter().enumerate() {
        let key = format!("key-round-{i:04}");
        let detail = (i % 2 == 0).then_some("reason text");
        let r = StoredReply::new(
            "alice",
            INTENT,
            &key,
            decision_for(o),
            o,
            detail,
            at(9, 15, 0),
        )
        .unwrap();
        db.store.put_first(r.clone()).await.unwrap();
        let got = db.store.get("alice", INTENT, &key).await.unwrap().unwrap();
        assert_eq!(got, r);
    }
    assert_eq!(db.count().await, 9);
}

#[tokio::test]
async fn ac2701_schema_outcome_check_refuses_an_unknown_code() {
    let db = Db::new().await;
    let sql = format!(
        "{INSERT}('a','i','key-aaaa-0001','approve','made_up',NULL,'2026-03-02T10:00:00+05:30')"
    );
    assert!(
        sqlx::query(sqlx::AssertSqlSafe(sql.clone()))
            .execute(&db.raw)
            .await
            .is_err(),
        "CHECK on the outcome code set must refuse"
    );
}

#[tokio::test]
async fn ac2701_queued_and_error_are_never_stored() {
    // ReplayOutcome has no Queued or Error value (the enum is the finishing set only);
    // the migration CHECK refuses them on a raw insert, and a forged row reads Unreadable.
    let db = Db::new().await;
    for (i, code) in ["queued", "error"].into_iter().enumerate() {
        let sql = format!(
            "{INSERT}('a','i','key-qe-000{i}','approve','{code}',NULL,'2026-03-02T10:00:00+05:30')"
        );
        assert!(
            sqlx::query(sqlx::AssertSqlSafe(sql.clone()))
                .execute(&db.raw)
                .await
                .is_err(),
            "CHECK refuses {code}"
        );
        let err = forged(&db, "approve", code, None, &format!("key-qe-forge{i}")).await;
        assert_eq!(err, ReplayStoreError::Unreadable, "{code}");
    }
    assert_eq!(db.count().await, 2, "only the two forged rows exist");
}

// ---- AC-2702 ----

fn mk(actor: &str, key: &str, detail: Option<&str>) -> Result<StoredReply, ReplayError> {
    StoredReply::new(
        actor,
        INTENT,
        key,
        ApprovalDecision::Approve,
        ReplayOutcome::Placed,
        detail,
        at(10, 0, 0),
    )
}

#[test]
fn stored_reply_refuses_control_chars_per_field() {
    assert!(mk("alice", KEY, Some("ok")).is_ok());
    assert!(mk("alice", KEY, None).is_ok());
    for bad in [
        "",
        "ali\nce",
        "ali\rce",
        "ali\tce",
        "ali\u{0}ce",
        "ali\u{7f}ce",
    ] {
        assert_eq!(
            mk(bad, KEY, None).unwrap_err(),
            ReplayError::InvalidActor,
            "{bad:?}"
        );
    }
    // key: 8..=64 printable ASCII, as the route.
    for bad in [
        "",
        "short12",
        "key-with\nnewline",
        "key-with\rreturn",
        "key with space",
        "key-\u{e9}-0001",
        "ke\u{7f}y-00001",
    ] {
        assert_eq!(
            mk("alice", bad, None).unwrap_err(),
            ReplayError::InvalidKey,
            "{bad:?}"
        );
    }
    for bad in [
        "",
        "line\nbreak",
        "cr\rhere",
        "tab\there",
        "nul\u{0}",
        "del\u{7f}",
        "esc\u{1b}[0m",
    ] {
        assert_eq!(
            mk("alice", KEY, Some(bad)).unwrap_err(),
            ReplayError::InvalidDetail,
            "{bad:?}"
        );
    }
}

#[test]
fn ac2702_key_and_text_bounds_are_exact() {
    assert!(mk("a", &"k".repeat(8), None).is_ok());
    assert!(mk("a", &"k".repeat(64), None).is_ok());
    assert_eq!(
        mk("a", &"k".repeat(7), None).unwrap_err(),
        ReplayError::InvalidKey
    );
    assert_eq!(
        mk("a", &"k".repeat(65), None).unwrap_err(),
        ReplayError::InvalidKey
    );
    let max = bazaar_core::decision_replay::MAX_TEXT;
    assert!(mk(&"a".repeat(max), KEY, Some(&"d".repeat(max))).is_ok());
    assert_eq!(
        mk(&"a".repeat(max + 1), KEY, None).unwrap_err(),
        ReplayError::InvalidActor
    );
    assert_eq!(
        mk("a", KEY, Some(&"d".repeat(max + 1))).unwrap_err(),
        ReplayError::InvalidDetail
    );
}

#[test]
fn stored_reply_outcome_agrees_with_decision() {
    use ApprovalDecision::{Approve, Decline};
    use ReplayOutcome::{
        Blocked, DecisionUnconfirmed, Declined, ExecFailed, Expired, GuardBlocked, Placed,
        PlacedUnrecorded, QuoteDrifted,
    };
    let mk = |d, o| StoredReply::new("alice", INTENT, KEY, d, o, None, at(10, 0, 0));
    let approve_only = [
        Placed,
        PlacedUnrecorded,
        Blocked,
        QuoteDrifted,
        GuardBlocked,
        ExecFailed,
    ];
    for o in approve_only {
        assert!(mk(Approve, o).is_ok(), "{o:?} with approve");
        assert_eq!(
            mk(Decline, o).unwrap_err(),
            ReplayError::OutcomeDisagrees,
            "{o:?} with decline"
        );
    }
    assert!(mk(Decline, Declined).is_ok());
    assert_eq!(
        mk(Approve, Declined).unwrap_err(),
        ReplayError::OutcomeDisagrees
    );
    for d in [Approve, Decline] {
        assert!(mk(d, Expired).is_ok());
        assert!(mk(d, DecisionUnconfirmed).is_ok());
    }
}

/// Forge a row with CHECKs off on one connection, then read it through the store.
async fn forged(
    db: &Db,
    decision: &str,
    outcome: &str,
    detail: Option<&str>,
    key: &str,
) -> ReplayStoreError {
    forged_at(
        db,
        decision,
        outcome,
        detail,
        key,
        "2026-03-02T10:00:00+05:30",
    )
    .await
}

async fn forged_at(
    db: &Db,
    decision: &str,
    outcome: &str,
    detail: Option<&str>,
    key: &str,
    written: &str,
) -> ReplayStoreError {
    let mut c = db.raw.acquire().await.unwrap();
    sqlx::query("PRAGMA ignore_check_constraints = ON")
        .execute(&mut *c)
        .await
        .unwrap();
    let sql = format!("{INSERT}('alice', ?, ?, ?, ?, ?, ?)");
    sqlx::query(sqlx::AssertSqlSafe(sql.clone()))
        .bind(INTENT)
        .bind(key.to_owned())
        .bind(decision.to_owned())
        .bind(outcome.to_owned())
        .bind(detail.map(str::to_owned))
        .bind(written.to_owned())
        .execute(&mut *c)
        .await
        .unwrap();
    drop(c);
    db.store.get("alice", INTENT, key).await.unwrap_err()
}

#[tokio::test]
async fn unreadable_row_is_an_error_not_a_default() {
    let db = Db::new().await;
    let cases = [
        ("approve", "made_up", None, "key-unread-01"), // unknown outcome code
        ("decline", "placed", None, "key-unread-02"),  // disagrees with decision
        ("approve", "declined", None, "key-unread-03"), // disagrees with decision
        ("approve", "blocked", Some("a\nb"), "key-unread-04"), // control char in detail
        ("maybe", "blocked", None, "key-unread-05"),   // unknown decision
        ("approve", "blocked", None, "short"),         // key out of bounds
    ];
    for (d, o, detail, key) in cases {
        let err = forged(&db, d, o, detail, key).await;
        assert_eq!(
            err,
            ReplayStoreError::Unreadable,
            "{d} {o} {detail:?} {key}"
        );
    }
    // A healthy row beside the bad ones still reads.
    db.store
        .put_first(base(ReplayOutcome::Blocked))
        .await
        .unwrap();
    assert!(db.store.get("alice", INTENT, KEY).await.unwrap().is_some());
}

#[tokio::test]
async fn unreadable_row_is_an_error_with_empty_actor_or_del_in_detail() {
    let db = Db::new().await;
    let mut c = db.raw.acquire().await.unwrap();
    sqlx::query("PRAGMA ignore_check_constraints = ON")
        .execute(&mut *c)
        .await
        .unwrap();
    let sql = format!(
        "{INSERT}('', ?, 'key-emptyact-1', 'approve', 'blocked', NULL, '2026-03-02T10:00:00+05:30')"
    );
    sqlx::query(sqlx::AssertSqlSafe(sql.clone()))
        .bind(INTENT)
        .execute(&mut *c)
        .await
        .unwrap();
    drop(c);
    let err = db
        .store
        .get("", INTENT, "key-emptyact-1")
        .await
        .unwrap_err();
    assert_eq!(err, ReplayStoreError::Unreadable, "empty actor");
    let err = forged(
        &db,
        "approve",
        "blocked",
        Some("de\u{7f}l"),
        "key-deldetail1",
    )
    .await;
    assert_eq!(err, ReplayStoreError::Unreadable, "DEL in detail");
}

#[tokio::test]
async fn unreadable_row_is_an_error_when_written_at_is_bad() {
    let db = Db::new().await;
    let bad = [
        "not-a-time",                // unparseable
        "",                          // empty
        "2026-03-02T04:30:00+00:00", // right instant, not +05:30
        "2026-03-02T10:00:00",       // no offset
    ];
    for (i, w) in bad.into_iter().enumerate() {
        let key = format!("key-badtime-{i:02}");
        let err = forged_at(&db, "approve", "blocked", None, &key, w).await;
        assert_eq!(err, ReplayStoreError::Unreadable, "written_at {w:?}");
    }
}

// ---- AC-2703 ----

#[tokio::test]
async fn ac2703_purge_boundary_holds_with_sub_second_times() {
    // Cutoff 10:00:00.000; rows at -1 ms, +0, +1 ns, +1 ms. Instants, not text order:
    // only the -1 ms row goes.
    let db = Db::new().await;
    let cutoff = at(10, 0, 0);
    let ms = chrono::Duration::milliseconds;
    let ns = chrono::Duration::nanoseconds;
    let rows = [
        ("key-subsec-0001", cutoff - ms(1)), // removed
        ("key-subsec-0002", cutoff),         // kept
        ("key-subsec-0003", cutoff + ns(1)), // kept
        ("key-subsec-0004", cutoff + ms(1)), // kept
    ];
    for (k, w) in rows {
        db.store
            .put_first(reply("alice", INTENT, k, ReplayOutcome::Blocked, w))
            .await
            .unwrap();
    }
    assert_eq!(db.store.purge_older_than(cutoff).await.unwrap().removed, 1);
    assert!(
        db.store
            .get("alice", INTENT, "key-subsec-0001")
            .await
            .unwrap()
            .is_none()
    );
    for k in ["key-subsec-0002", "key-subsec-0003", "key-subsec-0004"] {
        assert!(
            db.store.get("alice", INTENT, k).await.unwrap().is_some(),
            "{k}"
        );
    }
    // A cutoff 1 ns later now passes the whole-second row.
    assert_eq!(
        db.store
            .purge_older_than(cutoff + ns(1))
            .await
            .unwrap()
            .removed,
        1
    );
}

#[tokio::test]
async fn ac2703_written_at_round_trips_to_the_nanosecond() {
    let db = Db::new().await;
    let w = at(10, 0, 0) + chrono::Duration::nanoseconds(123_456_789);
    db.store
        .put_first(reply("alice", INTENT, KEY, ReplayOutcome::Blocked, w))
        .await
        .unwrap();
    let got = db.store.get("alice", INTENT, KEY).await.unwrap().unwrap();
    assert_eq!(got.written_at(), w);
}

#[tokio::test]
async fn purge_removes_only_rows_before_cutoff() {
    let db = Db::new().await;
    let cutoff = at(10, 0, 0);
    let rows = [
        ("key-purge-0001", at(9, 59, 59)), // removed
        ("key-purge-0002", at(9, 0, 0)),   // removed
        ("key-purge-0003", at(10, 0, 0)),  // at the cutoff: kept
        ("key-purge-0004", at(10, 0, 1)),  // kept
        ("key-purge-0005", at(15, 30, 0)), // kept
    ];
    for (k, w) in rows {
        let r = reply("alice", INTENT, k, ReplayOutcome::Blocked, w);
        db.store.put_first(r).await.unwrap();
    }
    assert_eq!(db.store.purge_older_than(cutoff).await.unwrap().removed, 2);
    assert_eq!(db.count().await, 3);
    for k in ["key-purge-0001", "key-purge-0002"] {
        assert!(
            db.store.get("alice", INTENT, k).await.unwrap().is_none(),
            "{k}"
        );
    }
    for k in ["key-purge-0003", "key-purge-0004", "key-purge-0005"] {
        assert!(
            db.store.get("alice", INTENT, k).await.unwrap().is_some(),
            "{k}"
        );
    }
    assert_eq!(db.store.purge_older_than(cutoff).await.unwrap().removed, 0);
}

#[tokio::test]
async fn ac2703_purge_compares_instants_not_text_offsets() {
    // 09:59:59 IST is before a 10:00 IST cutoff even when the cutoff is handed in as UTC.
    let db = Db::new().await;
    let r = reply("alice", INTENT, KEY, ReplayOutcome::Blocked, at(9, 59, 59));
    db.store.put_first(r).await.unwrap();
    let cutoff_utc = at(10, 0, 0).with_timezone(&chrono_tz::UTC);
    assert_eq!(
        db.store.purge_older_than(cutoff_utc).await.unwrap().removed,
        1
    );
}

#[tokio::test]
async fn ac2703_purge_on_an_empty_table_removes_zero() {
    let db = Db::new().await;
    assert_eq!(
        db.store
            .purge_older_than(at(23, 0, 0))
            .await
            .unwrap()
            .removed,
        0
    );
}

#[tokio::test]
async fn ac2703_written_at_is_the_callers_clock_in_ist() {
    let db = Db::new().await;
    db.store
        .put_first(base(ReplayOutcome::Blocked))
        .await
        .unwrap();
    let w: String = sqlx::query_scalar("SELECT written_at FROM decision_replays")
        .fetch_one(&db.raw)
        .await
        .unwrap();
    assert!(w.starts_with("2026-03-02T10:00:00"), "{w}");
    assert!(w.ends_with("+05:30"), "stored in IST: {w}");
}

// ---- AC-2704 ----

#[tokio::test]
async fn put_failure_leaves_no_row() {
    let db = Db::new().await;
    db.exec(
        "CREATE TRIGGER fail_put BEFORE INSERT ON decision_replays \
         BEGIN SELECT RAISE(ABORT, 'forced'); END",
    )
    .await;
    let err = db
        .store
        .put_first(base(ReplayOutcome::Blocked))
        .await
        .unwrap_err();
    assert_ne!(
        err,
        ReplayStoreError::Unreadable,
        "a write failure is not an unreadable row"
    );
    assert_eq!(db.count().await, 0);
    // The triple is free afterwards: once the fault is gone the first put stores.
    db.exec("DROP TRIGGER fail_put").await;
    assert_eq!(
        db.store
            .put_first(base(ReplayOutcome::Blocked))
            .await
            .unwrap(),
        PutOutcome::Stored
    );
}

#[tokio::test]
async fn ac2704_get_and_purge_failures_are_typed_and_remove_nothing() {
    let db = Db::new().await;
    db.store
        .put_first(base(ReplayOutcome::Blocked))
        .await
        .unwrap();
    db.exec(
        "CREATE TRIGGER fail_del BEFORE DELETE ON decision_replays \
         BEGIN SELECT RAISE(ABORT, 'forced'); END",
    )
    .await;
    assert!(db.store.purge_older_than(at(23, 0, 0)).await.is_err());
    assert_eq!(db.count().await, 1);
    db.exec("DROP TRIGGER fail_del").await;
    // The table is gone: the read fails typed (never None, never a default).
    db.exec("ALTER TABLE decision_replays RENAME TO decision_replays_gone")
        .await;
    assert!(db.store.get("alice", INTENT, KEY).await.is_err());
    assert!(db.store.purge_older_than(at(23, 0, 0)).await.is_err());
}

#[tokio::test]
async fn ac2704_schema_shape() {
    let db = Db::new().await;
    let cols: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT name, \"notnull\", pk FROM pragma_table_info('decision_replays') ORDER BY cid",
    )
    .fetch_all(&db.raw)
    .await
    .unwrap();
    assert!(!cols.is_empty(), "table decision_replays exists");
    let pk = |n: &str| cols.iter().find(|c| c.0 == n).map(|c| c.2).unwrap();
    assert_eq!((pk("actor"), pk("intent_id"), pk("idem_key")), (1, 2, 3));
    for (name, notnull, pk) in &cols {
        if name != "detail" {
            assert!(*notnull == 1 || *pk > 0, "{name} must be NOT NULL");
        }
    }
    let idx: Vec<String> = sqlx::query_scalar(
        "SELECT ii.name FROM pragma_index_list('decision_replays') il, \
         pragma_index_info(il.name) ii",
    )
    .fetch_all(&db.raw)
    .await
    .unwrap();
    assert!(
        idx.iter().any(|n| n == "written_at"),
        "index on written_at: {idx:?}"
    );
    // The database itself refuses a duplicate triple and a NULL outcome.
    let ok = format!(
        "{INSERT}('a','i','key-aaaa-0001','approve','placed',NULL,'2026-03-02T10:00:00+05:30')"
    );
    db.exec(&ok).await;
    assert!(
        sqlx::query(sqlx::AssertSqlSafe(ok.clone()))
            .execute(&db.raw)
            .await
            .is_err()
    );
    let null_outcome = format!(
        "{INSERT}('a','i','key-aaaa-0002','approve',NULL,NULL,'2026-03-02T10:00:00+05:30')"
    );
    assert!(
        sqlx::query(sqlx::AssertSqlSafe(null_outcome.clone()))
            .execute(&db.raw)
            .await
            .is_err()
    );
}

// ---- fix round 279 ----

#[tokio::test]
async fn purge_skips_unreadable_row_and_removes_old_rows() {
    let db = Db::new().await;
    for (k, t) in [
        ("key-fixr-0001", at(9, 0, 0)),
        ("key-fixr-0002", at(9, 30, 0)),
    ] {
        db.store
            .put_first(reply("alice", INTENT, k, ReplayOutcome::Blocked, t))
            .await
            .unwrap();
    }
    let bad = format!(
        "{INSERT}('alice','intent-1','key-fixr-0003','approve','blocked',NULL,'not-a-time')"
    );
    db.exec(&bad).await;
    assert_eq!(
        db.store
            .purge_older_than(at(10, 0, 0))
            .await
            .unwrap()
            .removed,
        2
    );
    assert_eq!(db.count().await, 1);
}

#[tokio::test]
async fn update_on_decision_replays_is_refused() {
    let db = Db::new().await;
    db.store
        .put_first(base(ReplayOutcome::Blocked))
        .await
        .unwrap();
    let msg = refusal(&db, "UPDATE decision_replays SET outcome = 'placed'".into()).await;
    assert!(msg.contains("never updated"), "{msg}");
    let o: String = sqlx::query_scalar("SELECT outcome FROM decision_replays")
        .fetch_one(&db.raw)
        .await
        .unwrap();
    assert_eq!(o, "blocked");
    let empty = format!(
        "{INSERT}('alice','','key-fixr-0009','approve','blocked',NULL,'2026-03-02T10:00:00+05:30')"
    );
    let msg = refusal(&db, empty).await;
    assert!(msg.contains("intent_id"), "{msg}");
}

#[tokio::test]
async fn purge_reports_skipped_unreadable_rows() {
    let db = Db::new().await;
    db.store
        .put_first(reply(
            "alice",
            INTENT,
            "key-skip-0001",
            ReplayOutcome::Blocked,
            at(9, 0, 0),
        ))
        .await
        .unwrap();
    db.exec(&format!(
        "{INSERT}('alice','{INTENT}','key-skip-0002','approve','blocked',NULL,'not-a-time')"
    ))
    .await;
    let report = db.store.purge_older_than(at(23, 0, 0)).await.unwrap();
    assert_eq!((report.removed, report.skipped), (1, 1));
    assert_eq!(db.count().await, 1, "the unreadable row is kept");
}

async fn refusal(db: &Db, sql: String) -> String {
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .execute(&db.raw)
        .await
        .unwrap_err()
        .to_string()
}

#[tokio::test]
async fn insert_or_replace_cannot_overwrite_a_stored_reply() {
    let db = Db::new().await;
    db.store
        .put_first(base(ReplayOutcome::Blocked))
        .await
        .unwrap();
    let sql = "INSERT OR REPLACE INTO decision_replays \
        (actor, intent_id, idem_key, decision, outcome, detail, written_at) VALUES \
        ('alice','intent-1','key-aaaa-0001','approve','placed',NULL,'2026-03-02T10:00:00+05:30')";
    let msg = refusal(&db, sql.to_owned()).await;
    assert!(msg.contains("never replaced"), "{msg}");
    let o: String = sqlx::query_scalar("SELECT outcome FROM decision_replays")
        .fetch_one(&db.raw)
        .await
        .unwrap();
    assert_eq!(o, "blocked");
    // The normal path still reports AlreadyStored.
    let again = db
        .store
        .put_first(base(ReplayOutcome::Placed))
        .await
        .unwrap();
    assert_eq!(again, PutOutcome::AlreadyStored);
}

#[tokio::test]
async fn insert_or_replace_with_a_reused_rowid_is_refused() {
    let db = Db::new().await;
    db.store
        .put_first(base(ReplayOutcome::Blocked))
        .await
        .unwrap();
    let rid: i64 = sqlx::query_scalar("SELECT rowid FROM decision_replays")
        .fetch_one(&db.raw)
        .await
        .unwrap();
    let sql = format!(
        "INSERT OR REPLACE INTO decision_replays \
         (rowid, actor, intent_id, idem_key, decision, outcome, detail, written_at) VALUES \
         ({rid},'alice','intent-1','key-bbbb-0002','approve','placed',NULL,'2026-03-02T10:00:00+05:30')"
    );
    let msg = refusal(&db, sql).await;
    assert!(msg.contains("never replaced"), "{msg}");
    assert_eq!(db.count().await, 1);
    assert!(db.store.get("alice", INTENT, KEY).await.unwrap().is_some());
}

#[tokio::test]
async fn schema_checks_refuse_bad_decision_key_length_and_actor() {
    let db = Db::new().await;
    let row = |actor: &str, key: &str, decision: &str| {
        format!(
            "{INSERT}('{actor}','intent-1','{key}','{decision}','blocked',NULL,'2026-03-02T10:00:00+05:30')"
        )
    };
    let m = refusal(&db, row("alice", "key-aaaa-0001", "maybe")).await;
    assert!(m.contains("decision"), "{m}");
    let m = refusal(&db, row("alice", "1234567", "approve")).await;
    assert!(m.contains("idem_key"), "{m}");
    let m = refusal(&db, row("alice", &"k".repeat(65), "approve")).await;
    assert!(m.contains("idem_key"), "{m}");
    let m = refusal(&db, row("", "key-aaaa-0001", "approve")).await;
    assert!(m.contains("actor"), "{m}");
    assert_eq!(db.count().await, 0);
}

#[test]
fn route_and_store_share_key_bounds() {
    use bazaar_core::decision_replay::{KEY_MAX, KEY_MIN};
    assert_eq!((KEY_MIN, KEY_MAX), (8, 64));
}
