//! AC-2704: a purge that fails part-way removes nothing (the purge runs in one transaction).
#![allow(clippy::unwrap_used)]

use bazaar_core::decision_replay::{
    DecisionReplayRepo, ReplayOutcome, ReplayStoreError, StoredReply,
};
use bazaar_core::ports::ApprovalDecision;
use bazaar_store::SqliteStore;
use chrono::TimeZone;
use chrono_tz::Asia::Kolkata;
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;

#[tokio::test]
async fn purge_failing_on_the_second_delete_rolls_back_the_first() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let store = SqliteStore::open(&path).await.unwrap();
    let old = Kolkata.with_ymd_and_hms(2026, 3, 2, 9, 0, 0).unwrap();
    for key in ["key-aaaa-0001", "key-aaaa-0002"] {
        let r = StoredReply::new(
            "alice",
            "intent-1",
            key,
            ApprovalDecision::Decline,
            ReplayOutcome::Declined,
            None,
            old,
        )
        .unwrap();
        store.put_first(r).await.unwrap();
    }
    let raw = SqlitePool::connect_with(SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    // Abort only on the row deleted second, so the first delete has already happened.
    let rows: Vec<String> =
        sqlx::query_scalar("SELECT idem_key FROM decision_replays ORDER BY rowid")
            .fetch_all(&raw)
            .await
            .unwrap();
    let trigger = format!(
        "CREATE TRIGGER fail_second BEFORE DELETE ON decision_replays \
         WHEN OLD.idem_key = '{}' BEGIN SELECT RAISE(ABORT, 'forced'); END",
        rows[1]
    );
    sqlx::query(sqlx::AssertSqlSafe(trigger))
        .execute(&raw)
        .await
        .unwrap();
    let cutoff = Kolkata.with_ymd_and_hms(2026, 3, 2, 23, 0, 0).unwrap();
    assert_eq!(
        store.purge_older_than(cutoff).await,
        Err(ReplayStoreError::Unavailable)
    );
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM decision_replays")
        .fetch_one(&raw)
        .await
        .unwrap();
    assert_eq!(left, 2, "the first delete was rolled back");
}
