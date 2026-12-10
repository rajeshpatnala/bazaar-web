//! SQLite impl of [`DecisionReplayRepo`]: insert-or-nothing (first wins, no update path),
//! `written_at` as RFC3339 IST text from the caller's clock, purge by parsed instants.
//! A row that fails validation on read is `Unreadable`, never a default.

use bazaar_core::decision_replay::{
    DecisionReplayRepo, PurgeReport, PutOutcome, ReplayOutcome, ReplayStoreError, StoredReply,
};
use bazaar_core::ports::ApprovalDecision;
use chrono::{DateTime, SecondsFormat};
use chrono_tz::{Asia::Kolkata, Tz};
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::sqlite::SqliteStore;

const IST_OFFSET_SECS: i32 = 5 * 3600 + 30 * 60;

fn db_err(e: &sqlx::Error) -> ReplayStoreError {
    match e {
        sqlx::Error::ColumnDecode { .. } | sqlx::Error::Decode(_) => ReplayStoreError::Unreadable,
        _ => ReplayStoreError::Unavailable,
    }
}

fn fmt_at(t: DateTime<Tz>) -> String {
    t.with_timezone(&Kolkata)
        .to_rfc3339_opts(SecondsFormat::Nanos, false)
}

/// Parse a stored time: RFC3339 with the +05:30 offset, else `Unreadable`.
fn parse_at(s: &str) -> Result<DateTime<Tz>, ReplayStoreError> {
    let t = DateTime::parse_from_rfc3339(s).map_err(|_| ReplayStoreError::Unreadable)?;
    if t.offset().local_minus_utc() != IST_OFFSET_SECS {
        return Err(ReplayStoreError::Unreadable);
    }
    Ok(t.with_timezone(&Kolkata))
}

fn to_reply(r: &SqliteRow) -> Result<StoredReply, ReplayStoreError> {
    let col = |n: &str| r.try_get::<String, _>(n).map_err(|e| db_err(&e));
    let decision =
        ApprovalDecision::parse(&col("decision")?).map_err(|_| ReplayStoreError::Unreadable)?;
    let outcome = ReplayOutcome::parse(&col("outcome")?).ok_or(ReplayStoreError::Unreadable)?;
    let detail = r
        .try_get::<Option<String>, _>("detail")
        .map_err(|e| db_err(&e))?;
    StoredReply::new(
        &col("actor")?,
        &col("intent_id")?,
        &col("idem_key")?,
        decision,
        outcome,
        detail.as_deref(),
        parse_at(&col("written_at")?)?,
    )
    .map_err(|_| ReplayStoreError::Unreadable)
}

impl DecisionReplayRepo for SqliteStore {
    async fn put_first(&self, reply: StoredReply) -> Result<PutOutcome, ReplayStoreError> {
        let done = sqlx::query(
            "INSERT INTO decision_replays \
             (actor, intent_id, idem_key, decision, outcome, detail, written_at) \
             SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7 WHERE NOT EXISTS \
             (SELECT 1 FROM decision_replays WHERE actor = ?1 AND intent_id = ?2 AND idem_key = ?3)",
        )
        .bind(reply.actor())
        .bind(reply.intent_id())
        .bind(reply.key())
        .bind(reply.decision().as_str())
        .bind(reply.outcome().as_str())
        .bind(reply.detail())
        .bind(fmt_at(reply.written_at()))
        .execute(&self.pool)
        .await
        .map_err(|e| db_err(&e))?;
        Ok(if done.rows_affected() == 1 {
            PutOutcome::Stored
        } else {
            PutOutcome::AlreadyStored
        })
    }

    async fn get(
        &self,
        actor: &str,
        intent_id: &str,
        key: &str,
    ) -> Result<Option<StoredReply>, ReplayStoreError> {
        let row = sqlx::query(
            "SELECT actor, intent_id, idem_key, decision, outcome, detail, written_at \
             FROM decision_replays WHERE actor = ? AND intent_id = ? AND idem_key = ?",
        )
        .bind(actor)
        .bind(intent_id)
        .bind(key)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| db_err(&e))?;
        row.as_ref().map(to_reply).transpose()
    }

    async fn purge_older_than(
        &self,
        cutoff: DateTime<Tz>,
    ) -> Result<PurgeReport, ReplayStoreError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(|e| db_err(&e))?;
        let rows = sqlx::query("SELECT rowid, written_at FROM decision_replays")
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| db_err(&e))?;
        let mut old = Vec::new();
        let mut skipped: u64 = 0;
        for r in &rows {
            let id: i64 = r.try_get("rowid").map_err(|e| db_err(&e))?;
            // An unreadable row (bad text or undecodable value) is kept and counted, never
            // deleted, and never stops the purge.
            match r
                .try_get::<String, _>("written_at")
                .ok()
                .map(|a| parse_at(&a))
            {
                Some(Ok(t)) if t < cutoff => old.push(id),
                Some(Ok(_)) => {}
                _ => skipped = skipped.saturating_add(1),
            }
        }
        if skipped > 0 {
            tracing::warn!(skipped, "decision_replays purge skipped unreadable rows");
        }
        for id in &old {
            sqlx::query("DELETE FROM decision_replays WHERE rowid = ?")
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(|e| db_err(&e))?;
        }
        tx.commit().await.map_err(|e| db_err(&e))?;
        Ok(PurgeReport {
            removed: u64::try_from(old.len()).unwrap_or(u64::MAX),
            skipped,
        })
    }
}
