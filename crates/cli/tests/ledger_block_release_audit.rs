//! AC-82 (RG T4, security 5): the release's audit row verifies in the production hash chain.
//! Here (not in `store/tests`) because `store` may not depend on `execution`, which owns
//! `verify_chain`. Names assumed as in `store/tests/ledger_block_releases.rs`: the store writes the
//! `ledger_block_released` row itself with the production chain, actor = the owner constant,
//! payload JSON with number `through_id` and string `reason`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use bazaar_core::ports::{AuditDraft, AuditRepo, LEDGER_BLOCK_RELEASE_ACTOR, LedgerBlockRepo};
use bazaar_execution::audit::verify_chain;
use bazaar_store::SqliteStore;

fn draft(reason: &str, through_id: i64) -> AuditDraft {
    AuditDraft {
        ts_ist_rfc3339: "2026-03-02T09:00:00+05:30".into(),
        actor: LEDGER_BLOCK_RELEASE_ACTOR.into(),
        kind: "ledger_block_released".into(),
        payload: serde_json::json!({"through_id": through_id, "reason": reason}).to_string(),
    }
}

#[tokio::test]
async fn release_audit_row_verifies_in_the_chain_after_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    {
        let s = SqliteStore::open(&path).await.unwrap();
        s.raise(1, "no_position", 10).await.unwrap();
        s.release(
            LEDGER_BLOCK_RELEASE_ACTOR,
            "checked the books",
            1,
            20,
            &draft("checked the books", 1),
            bazaar_execution::audit::chain_hash,
        )
        .await
        .unwrap();
        s.raise(2, "charges", 30).await.unwrap();
        s.release(
            LEDGER_BLOCK_RELEASE_ACTOR,
            "again",
            2,
            40,
            &draft("again", 2),
            bazaar_execution::audit::chain_hash,
        )
        .await
        .unwrap();
    }
    let s = SqliteStore::open(&path).await.unwrap();
    let rows = s.read_all().await.unwrap();
    assert_eq!(verify_chain(&rows), Ok(()));
    let rel: Vec<_> = rows
        .iter()
        .filter(|r| r.draft.kind == "ledger_block_released")
        .collect();
    assert_eq!(rel.len(), 2);
    for (r, (through, reason)) in rel.iter().zip([(1, "checked the books"), (2, "again")]) {
        assert_eq!(r.draft.actor, LEDGER_BLOCK_RELEASE_ACTOR);
        let p: serde_json::Value = serde_json::from_str(&r.draft.payload).unwrap();
        assert_eq!(p["through_id"], serde_json::json!(through));
        assert_eq!(p["reason"], serde_json::json!(reason));
    }
}
