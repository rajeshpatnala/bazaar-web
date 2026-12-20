//! `LedgerBlockRepo` on the append-only `ledger_block_events` table (F10 AC-78): the adapter only
//! reads and inserts; the table's triggers refuse every other write.

use bazaar_core::ports::{LedgerBlockRepo, RepoError};

use crate::sqlite::{SqliteStore, map_err};

/// The only writer of block events in this slice.
const ACTOR: &str = "engine";

impl LedgerBlockRepo for SqliteStore {
    async fn get(&self) -> Result<bool, RepoError> {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM ledger_block_events)")
            .fetch_one(&self.pool)
            .await
            .map_err(|e| map_err(&e))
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
}
