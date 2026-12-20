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
}
