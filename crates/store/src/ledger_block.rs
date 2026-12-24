//! `LedgerBlockRepo` on the append-only `ledger_block_events` and `ledger_block_releases` tables
//! (F10 AC-78, AC-80 b, AC-82): the adapter only reads and inserts; the tables' triggers refuse
//! every other write. The block is up while the newest raise is newer than the newest release.

use bazaar_core::ports::{
    AuditDraft, ChainFn, LEDGER_BLOCK_RELEASE_ACTOR, LEDGER_BLOCK_RELEASE_REASON_MAX,
    LEDGER_BLOCK_RELEASED_KIND, LedgerBlockRepo, RepoError,
};
use bazaar_core::text_guard::is_hidden;

use crate::audit::append_in_tx;
use crate::sqlite::{SqliteStore, map_err};

/// The only writer of block events in this slice.
const ACTOR: &str = "engine";

/// Newest raise, newest release and the count of release rows whose audit row is missing or does
/// not match (kind and `through_id`); such a row is never trusted to lower the block.
const STATE: &str = "SELECT \
    (SELECT MAX(id) FROM ledger_block_events), \
    (SELECT through_id FROM ledger_block_releases ORDER BY id DESC LIMIT 1), \
    (SELECT COUNT(*) FROM ledger_block_releases r WHERE NOT EXISTS (SELECT 1 FROM audit_log a \
      WHERE a.seq = r.audit_seq AND a.kind = ?1 \
      AND CASE WHEN json_valid(a.payload) THEN json_extract(a.payload, '$.through_id') END \
          = r.through_id))";

/// 1..=max characters (not bytes), not only whitespace, no control or hidden character.
fn reason_ok(reason: &str) -> bool {
    let n = reason.chars().count();
    (1..=LEDGER_BLOCK_RELEASE_REASON_MAX).contains(&n)
        && !reason.trim().is_empty()
        && !reason.chars().any(|c| c.is_control() || is_hidden(c))
}

/// The draft must be the record of this very release: kind, actor, `through_id` and reason.
fn draft_matches(d: &AuditDraft, actor: &str, reason: &str, through_id: i64) -> bool {
    let Ok(p) = serde_json::from_str::<serde_json::Value>(&d.payload) else {
        return false;
    };
    d.kind == LEDGER_BLOCK_RELEASED_KIND
        && d.actor == actor
        && p.get("through_id").and_then(serde_json::Value::as_i64) == Some(through_id)
        && p.get("reason").and_then(serde_json::Value::as_str) == Some(reason)
}

/// `(newest raise, newest release, forged release rows)`.
async fn block_state<'e, E>(ex: E) -> Result<(Option<i64>, Option<i64>, i64), RepoError>
where
    E: sqlx::SqliteExecutor<'e>,
{
    sqlx::query_as(STATE)
        .bind(LEDGER_BLOCK_RELEASED_KIND)
        .fetch_one(ex)
        .await
        .map_err(|e| map_err(&e))
}

impl LedgerBlockRepo for SqliteStore {
    /// A release row without its matching audit row answers `Corrupt`, never "down".
    async fn get(&self) -> Result<bool, RepoError> {
        let (top, latest, forged) = block_state(&self.pool).await?;
        if forged > 0 {
            tracing::error!(forged, "ledger block release without its audit row");
            return Err(RepoError::Corrupt);
        }
        Ok(match (top, latest) {
            (None, _) => false,
            (Some(_), None) => true,
            (Some(t), Some(l)) => t > l,
        })
    }

    /// A rule that is not a lowercase code is refused by the table's CHECK.
    async fn raise(&self, order_id: u128, rule: &str, at_ns: i64) -> Result<(), RepoError> {
        sqlx::query(
            "INSERT INTO ledger_block_events (order_id, rule, actor, at_ns) VALUES (?, ?, ?, ?)",
        )
        .bind(order_id.to_string())
        .bind(rule)
        .bind(ACTOR)
        .bind(at_ns)
        .execute(&self.pool)
        .await
        .map(drop)
        .map_err(|e| map_err(&e))
    }

    /// Checks run before any query; the newest raise is read under the write lock, so a raise
    /// landing after the owner's view gives `Conflict`, never an unseen release. The release row
    /// and its audit row commit together. The reason's text is never logged.
    async fn release(
        &self,
        actor: &str,
        reason: &str,
        through_id: i64,
        at_ns: i64,
        audit: &AuditDraft,
        chain: ChainFn,
    ) -> Result<(), RepoError> {
        let refuse = |field: &'static str| {
            let reason_len = reason.chars().count();
            tracing::warn!(field, reason_len, "ledger block release refused");
            Err(RepoError::InvalidArgument(field))
        };
        if actor != LEDGER_BLOCK_RELEASE_ACTOR {
            return refuse("actor");
        }
        if !reason_ok(reason) {
            return refuse("reason");
        }
        if !draft_matches(audit, actor, reason, through_id) {
            return refuse("audit");
        }
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|e| map_err(&e))?;
        let (top, latest, _) = block_state(&mut *tx).await?;
        if top != Some(through_id) || latest.is_some_and(|l| l >= through_id) {
            tracing::warn!(through_id, "ledger block release refused: stale view");
            return Err(RepoError::Conflict);
        }
        let seq = append_in_tx(&mut tx, audit, chain).await?;
        let seq = i64::try_from(seq).map_err(|_| RepoError::Corrupt)?;
        sqlx::query(
            "INSERT INTO ledger_block_releases (through_id, actor, reason, at_ns, audit_seq) \
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(through_id)
        .bind(actor)
        .bind(reason)
        .bind(at_ns)
        .bind(seq)
        .execute(&mut *tx)
        .await
        .map_err(|e| map_err(&e))?;
        tx.commit().await.map_err(|e| map_err(&e))?;
        self.anchor_after_commit().await;
        tracing::info!(
            through_id,
            audit_seq = seq,
            "ledger block released by the owner"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_rule_that_is_not_a_code_is_refused_and_not_stored() {
        let dir = tempfile::tempdir().unwrap();
        let s = SqliteStore::open(&dir.path().join("t.db")).await.unwrap();
        for bad in ["", "Stale_Epoch", "stale epoch", "stale\nepoch"] {
            assert_eq!(s.raise(1, bad, 1).await, Err(RepoError::Other), "{bad:?}");
        }
        assert_eq!(s.get().await, Ok(false));
    }

    /// The engine re-sends a raise whose write timed out after it was stored (F10 AC-86,
    /// RISK-412-6): the repeat gets a new key and is stored again, never refused.
    #[tokio::test]
    async fn a_repeated_raise_is_stored_again_under_a_new_key() {
        let dir = tempfile::tempdir().unwrap();
        let s = SqliteStore::open(&dir.path().join("t.db")).await.unwrap();
        s.raise(7, "no_position", 1_000).await.unwrap();
        s.raise(7, "no_position", 1_000).await.unwrap();
        let rows: Vec<(i64, String, String, i64)> =
            sqlx::query_as("SELECT id, order_id, rule, at_ns FROM ledger_block_events")
                .fetch_all(&s.pool)
                .await
                .unwrap();
        let row = |id| (id, "7".into(), "no_position".into(), 1_000);
        assert_eq!(rows, vec![row(1), row(2)]);
    }

    /// A REPLACE with a valid row on a used key is refused by name and the event is kept (the
    /// signed check's row fails its column checks first, so it does not reach the trigger).
    #[tokio::test]
    async fn a_valid_replace_on_a_used_key_is_refused_and_keeps_the_event() {
        let dir = tempfile::tempdir().unwrap();
        let s = SqliteStore::open(&dir.path().join("t.db")).await.unwrap();
        s.raise(7, "stale_epoch", 1_000).await.unwrap();
        let err = sqlx::query(
            "INSERT OR REPLACE INTO ledger_block_events (id, order_id, rule, actor, at_ns) \
             VALUES (1, '9', 'charges', 'engine', 5)",
        )
        .execute(&s.pool)
        .await
        .expect_err("key reuse");
        assert!(err.to_string().contains("key reuse refused"), "{err}");
        let rows: Vec<(i64, String, String, i64)> =
            sqlx::query_as("SELECT id, order_id, rule, at_ns FROM ledger_block_events")
                .fetch_all(&s.pool)
                .await
                .unwrap();
        assert_eq!(rows, vec![(1, "7".into(), "stale_epoch".into(), 1_000)]);
    }

    fn draft(actor: &str, reason: &str, through_id: i64) -> AuditDraft {
        AuditDraft {
            ts_ist_rfc3339: "2026-03-02T09:00:00+05:30".into(),
            actor: actor.into(),
            kind: LEDGER_BLOCK_RELEASED_KIND.into(),
            payload: serde_json::json!({"through_id": through_id, "reason": reason}).to_string(),
        }
    }

    /// Developer note: a draft whose actor or reason differs from the arguments is refused before
    /// any query, so the audit row always records the release that was stored.
    #[test]
    fn a_draft_naming_another_actor_or_reason_does_not_match() {
        let ok = draft("owner", "seen", 1);
        assert!(draft_matches(&ok, "owner", "seen", 1));
        assert!(!draft_matches(
            &draft("engine", "seen", 1),
            "owner",
            "seen",
            1
        ));
        assert!(!draft_matches(
            &draft("owner", "other", 1),
            "owner",
            "seen",
            1
        ));
    }
}
