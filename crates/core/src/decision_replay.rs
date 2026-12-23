//! The decision-reply store contract (BZ-512 b1): the first finished reply to an approval
//! decision, keyed by (actor, intent id, idempotency key), so a retry gets the same answer
//! and never runs the decision a second time. First write wins; there is no update path.
//! A row that cannot be read back, or a failed read, is a typed error, never "no reply" and
//! never a default outcome.

use std::future::Future;

use chrono::DateTime;
use chrono_tz::Tz;

use crate::ports::ApprovalDecision;

/// Longest actor or detail text, in bytes.
pub const MAX_TEXT: usize = 500;
/// Shortest idempotency key, in bytes.
pub const KEY_MIN: usize = 8;
/// Longest idempotency key, in bytes.
pub const KEY_MAX: usize = 64;

/// How a decision finished. Only finishing outcomes exist: a not-finished reply (queued) or a
/// retryable failure (error) can never be stored, so a retry that must run again is not frozen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayOutcome {
    Declined,
    Expired,
    Blocked,
    QuoteDrifted,
    GuardBlocked,
    Placed,
    PlacedUnrecorded,
    ExecFailed,
    DecisionUnconfirmed,
}

impl ReplayOutcome {
    /// Stable lower-case code with underscores, stored in the database.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Declined => "declined",
            Self::Expired => "expired",
            Self::Blocked => "blocked",
            Self::QuoteDrifted => "quote_drifted",
            Self::GuardBlocked => "guard_blocked",
            Self::Placed => "placed",
            Self::PlacedUnrecorded => "placed_unrecorded",
            Self::ExecFailed => "exec_failed",
            Self::DecisionUnconfirmed => "decision_unconfirmed",
        }
    }

    /// Parse a stored code; `None` for anything outside the closed set.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "declined" => Self::Declined,
            "expired" => Self::Expired,
            "blocked" => Self::Blocked,
            "quote_drifted" => Self::QuoteDrifted,
            "guard_blocked" => Self::GuardBlocked,
            "placed" => Self::Placed,
            "placed_unrecorded" => Self::PlacedUnrecorded,
            "exec_failed" => Self::ExecFailed,
            "decision_unconfirmed" => Self::DecisionUnconfirmed,
            _ => return None,
        })
    }

    fn agrees_with(self, d: ApprovalDecision) -> bool {
        match self {
            Self::Declined => d == ApprovalDecision::Decline,
            Self::Expired | Self::DecisionUnconfirmed => true,
            _ => d == ApprovalDecision::Approve,
        }
    }
}

/// Why a reply could not be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReplayError {
    #[error("actor is empty, too long or has a control character")]
    InvalidActor,
    #[error("intent id is empty, too long or has a control character")]
    InvalidIntentId,
    #[error("key must be 8 to 64 printable ASCII characters")]
    InvalidKey,
    #[error("detail is empty, too long or has a control character")]
    InvalidDetail,
    #[error("outcome does not agree with the decision")]
    OutcomeDisagrees,
}

/// Store failure. `Unreadable` is a stored row that fails validation; `Unavailable` is a
/// database fault. Neither is ever read as "no reply".
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReplayStoreError {
    #[error("stored reply is unreadable")]
    Unreadable,
    #[error("reply store unavailable")]
    Unavailable,
}

/// Result of `purge_older_than`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PurgeReport {
    /// Rows deleted.
    pub removed: u64,
    /// Rows whose `written_at` could not be read; kept, never deleted.
    pub skipped: u64,
}

/// Result of `put_first`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PutOutcome {
    Stored,
    AlreadyStored,
}

/// A validated reply; the only way to build one is `new`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredReply {
    actor: String,
    intent_id: String,
    key: String,
    decision: ApprovalDecision,
    outcome: ReplayOutcome,
    detail: Option<String>,
    written_at: DateTime<Tz>,
}

/// The one idempotency-key rule, shared by the approvals route, `StoredReply` and the proposal
/// contract (`recommendation::IdempotencyKey`): `KEY_MIN` to `KEY_MAX` bytes, each printable
/// ASCII (no space, control or non-ASCII byte).
///
/// # Errors
/// `ReplayError::InvalidKey`, which never carries the key.
pub fn check_key(key: &str) -> Result<(), ReplayError> {
    let ok = (KEY_MIN..=KEY_MAX).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_graphic());
    ok.then_some(()).ok_or(ReplayError::InvalidKey)
}

fn text_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_TEXT && !s.chars().any(char::is_control)
}

impl StoredReply {
    /// # Errors
    /// A `ReplayError` naming the first field that is invalid.
    pub fn new(
        actor: &str,
        intent_id: &str,
        key: &str,
        decision: ApprovalDecision,
        outcome: ReplayOutcome,
        detail: Option<&str>,
        written_at: DateTime<Tz>,
    ) -> Result<Self, ReplayError> {
        if !text_ok(actor) {
            return Err(ReplayError::InvalidActor);
        }
        if !text_ok(intent_id) {
            return Err(ReplayError::InvalidIntentId);
        }
        check_key(key)?;
        if detail.is_some_and(|d| !text_ok(d)) {
            return Err(ReplayError::InvalidDetail);
        }
        if !outcome.agrees_with(decision) {
            return Err(ReplayError::OutcomeDisagrees);
        }
        Ok(Self {
            actor: actor.to_owned(),
            intent_id: intent_id.to_owned(),
            key: key.to_owned(),
            decision,
            outcome,
            detail: detail.map(str::to_owned),
            written_at,
        })
    }

    #[must_use]
    pub fn actor(&self) -> &str {
        &self.actor
    }
    #[must_use]
    pub fn intent_id(&self) -> &str {
        &self.intent_id
    }
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }
    #[must_use]
    pub fn decision(&self) -> ApprovalDecision {
        self.decision
    }
    #[must_use]
    pub fn outcome(&self) -> ReplayOutcome {
        self.outcome
    }
    #[must_use]
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }
    #[must_use]
    pub fn written_at(&self) -> DateTime<Tz> {
        self.written_at
    }
}

/// Durable first-wins reply store.
pub trait DecisionReplayRepo: Send + Sync {
    /// Insert unless the (actor, intent, key) triple exists; never overwrites.
    fn put_first(
        &self,
        reply: StoredReply,
    ) -> impl Future<Output = Result<PutOutcome, ReplayStoreError>> + Send;

    /// The stored reply, `None` only when the triple was never stored.
    fn get(
        &self,
        actor: &str,
        intent_id: &str,
        key: &str,
    ) -> impl Future<Output = Result<Option<StoredReply>, ReplayStoreError>> + Send;

    /// Remove rows whose `written_at` instant is before `cutoff`; reports how many were
    /// removed and how many unreadable rows were kept (skipped).
    fn purge_older_than(
        &self,
        cutoff: DateTime<Tz>,
    ) -> impl Future<Output = Result<PurgeReport, ReplayStoreError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn outcome_codes_round_trip_and_unknown_is_none() {
        for o in [
            ReplayOutcome::Declined,
            ReplayOutcome::Expired,
            ReplayOutcome::Blocked,
            ReplayOutcome::QuoteDrifted,
            ReplayOutcome::GuardBlocked,
            ReplayOutcome::Placed,
            ReplayOutcome::PlacedUnrecorded,
            ReplayOutcome::ExecFailed,
            ReplayOutcome::DecisionUnconfirmed,
        ] {
            assert_eq!(ReplayOutcome::parse(o.as_str()), Some(o));
        }
        for bad in ["queued", "error", "", "Placed"] {
            assert_eq!(ReplayOutcome::parse(bad), None);
        }
    }

    #[test]
    fn intent_id_must_be_text_ok() {
        let at = chrono_tz::Asia::Kolkata
            .with_ymd_and_hms(2026, 1, 5, 10, 0, 0)
            .unwrap();
        let mk = |i: &str| {
            StoredReply::new(
                "alice",
                i,
                "key-12345",
                ApprovalDecision::Decline,
                ReplayOutcome::Declined,
                None,
                at,
            )
        };
        assert!(mk("intent-1").is_ok());
        for bad in ["", "a\nb", "a\u{7f}b", &"x".repeat(MAX_TEXT + 1)] {
            assert_eq!(mk(bad).unwrap_err(), ReplayError::InvalidIntentId);
        }
    }
}
