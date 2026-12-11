//! AC-50: a ledger read the account cannot decode while it opens stays a store refusal.

use super::*;

/// An undecodable line in the active session refuses the start as `StartError::Store(Corrupt)`
/// (not a paper refusal) before any restore, and the refused start writes nothing.
#[tokio::test]
async fn undecodable_active_session_line_is_a_store_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("a.db");
    let (c, cal) = (clock(), calendar());
    drop(
        start(&db, RISK, &cfg(), c.clone(), cal.clone())
            .await
            .unwrap(),
    );
    let raw = sqlx::SqlitePool::connect(&format!("sqlite://{}", db.display()))
        .await
        .unwrap();
    // The amount triggers check trade and charge lines only: the store's decode refuses this one.
    sqlx::query(
        "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) VALUES (1, 'opening', 'x', ?)",
    )
    .bind(c.now_ist().to_rfc3339())
    .execute(&raw)
    .await
    .unwrap();
    let count = "SELECT (SELECT COUNT(*) FROM paper_ledger) + (SELECT COUNT(*) FROM audit_log)";
    let rows = || sqlx::query_scalar::<_, i64>(count).fetch_one(&raw);
    let before = rows().await.unwrap();
    let e = start(&db, RISK, &cfg(), c, cal).await.map(drop);
    assert!(
        matches!(e, Err(StartError::Store(RepoError::Corrupt))),
        "{e:?}"
    );
    assert_eq!(rows().await.unwrap(), before, "a refused start wrote");
}
