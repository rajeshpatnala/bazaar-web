//! `GET /api/v1/approvals` and `POST /api/v1/approvals/{id}/decision`. No route places an order:
//! a decision goes only through `PipelineHandle::decide`, which checks the TTL and re-runs the
//! gate with a fresh quote before any send (RISK-132-1). The actor is the session's, never the
//! body's (SEC-132-1).

use axum::{Extension, Json, extract::State, http::HeaderMap};
use bazaar_core::{
    clock::Clock,
    decision_replay::{DecisionReplayRepo, ReplayOutcome, StoredReply, check_key},
    ports::ApprovalDecision,
};
use bazaar_execution::{
    approval::{Outcome, error_category},
    executor::ExecError,
    pipeline::PipelineError,
    types::IntentId,
};
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    dto::{
        ApprovalDto, ApprovalListDto, DecisionOutcomeDto, DecisionRequestDto, OutcomeKind,
        escape_control,
    },
    error::{ApiError, ApiJson, ApiPath, FieldError, Problem, reject_repeat},
    security::Session,
    state::{AppState, DecisionReplays},
};

/// One decision reply as sent: the outcome, or the Problem (`decision_unconfirmed`).
type DecisionReply = Result<DecisionOutcomeDto, ApiError>;

/// Header that makes a retried decision return the first reply.
pub const IDEMPOTENCY_HEADER: &str = "idempotency-key";

fn bad(field: &str, message: &str) -> ApiError {
    ApiError::Validation(vec![FieldError {
        field: field.to_owned(),
        message: message.to_owned(),
    }])
}

fn parse_id(s: &str) -> Result<IntentId, ApiError> {
    if s.len() != 32 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad("id", "Must be 32 hex digits."));
    }
    u128::from_str_radix(s, 16)
        .map(IntentId)
        .map_err(|_| bad("id", "Must be 32 hex digits."))
}

fn idempotency_key(h: &HeaderMap) -> Result<String, ApiError> {
    let msg = "Required (8 to 64 printable characters).";
    let k = h
        .get(IDEMPOTENCY_HEADER)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| bad("Idempotency-Key", msg))?;
    check_key(k).map_err(|_| bad("Idempotency-Key", msg))?;
    Ok(k.to_owned())
}

fn reply(outcome: OutcomeKind, detail: Option<String>) -> DecisionOutcomeDto {
    DecisionOutcomeDto {
        outcome,
        detail: detail.map(|d| escape_control(&d)),
    }
}

/// Domain outcome to wire reply. A repeat decision is rejected before this (409).
fn outcome_dto(o: Outcome) -> DecisionOutcomeDto {
    match o {
        Outcome::Queued => reply(OutcomeKind::Queued, None),
        Outcome::Declined => reply(OutcomeKind::Declined, None),
        Outcome::Expired => reply(OutcomeKind::Expired, None),
        Outcome::GateBlocked(why) => reply(OutcomeKind::Blocked, Some(why)),
        Outcome::QuoteDrifted { new_risk } => reply(
            OutcomeKind::QuoteDrifted,
            Some(format!("new_risk={new_risk}")),
        ),
        Outcome::GuardBlocked(e) => reply(OutcomeKind::GuardBlocked, Some(e.to_string())),
        Outcome::Placed(_) => reply(OutcomeKind::Placed, None),
        Outcome::PlacedUnrecorded(_) => reply(OutcomeKind::PlacedUnrecorded, None),
        // A fixed category, never the executor's raw text (RISK-144-6).
        Outcome::ExecFailed(e) => reply(OutcomeKind::ExecFailed, Some(error_category(&e).into())),
        // Unreachable after `reject_repeat`; shown as an error, never as success.
        Outcome::AlreadyDecided(_) => reply(OutcomeKind::Error, Some("already decided".into())),
        // `finish` answers `Unconfirmed` as a Problem; shown as an error if it ever lands here.
        Outcome::Error(e) | Outcome::Unconfirmed(e) => {
            reply(OutcomeKind::Error, Some(error_category(&e).into()))
        }
    }
}

/// What is stored for a reply: its outcome and the wire detail (already escaped, never raw
/// executor text). `None` for a reply that is never stored.
fn storable(reply: &DecisionReply) -> Option<(ReplayOutcome, Option<&str>)> {
    let dto = match reply {
        Ok(dto) => dto,
        Err(ApiError::DecisionUnconfirmed) => {
            return Some((ReplayOutcome::DecisionUnconfirmed, None));
        }
        Err(_) => return None,
    };
    let outcome = match dto.outcome {
        OutcomeKind::Declined => ReplayOutcome::Declined,
        OutcomeKind::Expired => ReplayOutcome::Expired,
        OutcomeKind::Blocked => ReplayOutcome::Blocked,
        OutcomeKind::QuoteDrifted => ReplayOutcome::QuoteDrifted,
        OutcomeKind::GuardBlocked => ReplayOutcome::GuardBlocked,
        OutcomeKind::Placed => ReplayOutcome::Placed,
        OutcomeKind::PlacedUnrecorded => ReplayOutcome::PlacedUnrecorded,
        OutcomeKind::ExecFailed => ReplayOutcome::ExecFailed,
        OutcomeKind::Queued | OutcomeKind::Error => return None,
    };
    Some((outcome, dto.detail.as_deref()))
}

/// The reply a stored row stands for, byte for byte as first sent.
fn replayed(row: &StoredReply) -> DecisionReply {
    let outcome = match row.outcome() {
        ReplayOutcome::Declined => OutcomeKind::Declined,
        ReplayOutcome::Expired => OutcomeKind::Expired,
        ReplayOutcome::Blocked => OutcomeKind::Blocked,
        ReplayOutcome::QuoteDrifted => OutcomeKind::QuoteDrifted,
        ReplayOutcome::GuardBlocked => OutcomeKind::GuardBlocked,
        ReplayOutcome::Placed => OutcomeKind::Placed,
        ReplayOutcome::PlacedUnrecorded => OutcomeKind::PlacedUnrecorded,
        ReplayOutcome::ExecFailed => OutcomeKind::ExecFailed,
        ReplayOutcome::DecisionUnconfirmed => return Err(ApiError::DecisionUnconfirmed),
    };
    Ok(DecisionOutcomeDto {
        outcome,
        detail: row.detail().map(str::to_owned),
    })
}

/// Store a finished reply, then purge aged ones. A failure is logged (intent id and category
/// only) and never changes the reply: the pipeline still refuses a second decision.
async fn remember(
    replays: &DecisionReplays,
    clock: &dyn Clock,
    (actor, id, key): (&str, IntentId, &str),
    decision: ApprovalDecision,
    reply: &DecisionReply,
) {
    let Some((outcome, detail)) = storable(reply) else {
        return;
    };
    let intent = id.to_string();
    match StoredReply::new(
        actor,
        &intent,
        key,
        decision,
        outcome,
        detail,
        clock.now_ist(),
    ) {
        Ok(row) => {
            if let Err(e) = replays.store.put_first(row).await {
                tracing::error!(intent = %id, category = %e, "decision reply not stored");
            }
        }
        Err(e) => tracing::warn!(intent = %id, category = %e, "decision reply cannot be stored"),
    }
    if let Err(e) = replays.purge(clock).await {
        tracing::warn!(category = %e, "purge of old decision replies failed");
    }
}

/// The reply for a decision, and whether it is remembered under the `Idempotency-Key`. Every
/// outcome that finished the intent is (declined, expired, placed, `placed_unrecorded`, blocked,
/// `quote_drifted`, `guard_blocked`, `exec_failed` and the 500 `decision_unconfirmed`). Not remembered,
/// so a retry runs again: a storage failure while still pending (503, the intent is re-queued) and
/// an unknown intent (404). A repeat decision (409) is not remembered either. A remembered reply
/// is stored before it is sent and survives a restart for `[hard_limits] max_approval_ttl_secs`.
fn finish(o: Outcome) -> (DecisionReply, bool) {
    match reject_repeat(o) {
        Err(e) => (Err(e), false),
        Ok(Outcome::Error(ExecError::Storage)) => (Err(ApiError::StorageUnavailable), false),
        Ok(Outcome::Error(ExecError::InvalidInput("unknown intent"))) => {
            (Err(ApiError::NotFound), false)
        }
        Ok(Outcome::Unconfirmed(_)) => (Err(ApiError::DecisionUnconfirmed), true),
        Ok(o) => {
            let finished = matches!(
                o,
                Outcome::Declined
                    | Outcome::Expired
                    | Outcome::GateBlocked(_)
                    | Outcome::QuoteDrifted { .. }
                    | Outcome::GuardBlocked(_)
                    | Outcome::Placed(_)
                    | Outcome::PlacedUnrecorded(_)
                    | Outcome::ExecFailed(_)
            );
            (Ok(outcome_dto(o)), finished)
        }
    }
}

/// Orders waiting for a decision, with their expiry.
#[utoipa::path(get, path = "/approvals", tag = "approvals",
    responses(
        (status = 200, body = ApprovalListDto),
        (status = 401, body = Problem, content_type = "application/problem+json"),
        (status = 503, body = Problem, content_type = "application/problem+json"),
    ))]
async fn list_approvals(State(s): State<AppState>) -> Result<Json<ApprovalListDto>, ApiError> {
    let rows = s
        .pending()?
        .list()
        .await
        .ok_or(ApiError::StorageUnavailable)?;
    Ok(Json(ApprovalListDto {
        approvals: rows.into_iter().map(ApprovalDto::from).collect(),
    }))
}

/// Approve or decline one pending order. Approve re-checks the TTL and re-runs the gate with a
/// fresh quote; with no quote source every approve ends `blocked` and nothing is sent. A second
/// decision is 409. The same `Idempotency-Key` returns the first reply (status and body) for every
/// outcome that finished the order, including 500 `decision_unconfirmed`. A 503
/// `storage_unavailable` (order still pending) and a 404 are not remembered: retry them. Replies
/// are stored and survive a restart for `max_approval_ttl_secs` (`risk.toml` hard limit); after
/// that, or if a reply could not be stored, a retry gets 409 or 404, as may the second of two
/// simultaneous requests. A stored reply that cannot be read is 503 `storage_unavailable` and
/// nothing is decided. An order that ended `decision_unconfirmed` while still `approved` is
/// resumed by a restart and may be sent if the TTL, gate and guard checks pass. Nothing is sent
/// twice. A decision that timed out (408) may still be carried out.
#[utoipa::path(post, path = "/approvals/{id}/decision", tag = "approvals",
    params(("id" = String, Path, description = "Intent id, 32 hex digits"),
           ("Idempotency-Key" = String, Header, description = "8 to 64 printable characters")),
    request_body = DecisionRequestDto,
    responses(
        (status = 200, body = DecisionOutcomeDto),
        (status = 401, body = Problem, content_type = "application/problem+json"),
        (status = 404, body = Problem, content_type = "application/problem+json"),
        (status = 409, body = Problem, content_type = "application/problem+json"),
        (status = 422, body = Problem, content_type = "application/problem+json"),
        (status = 500, body = Problem, content_type = "application/problem+json"),
        (status = 503, body = Problem, content_type = "application/problem+json"),
    ))]
async fn decide(
    State(s): State<AppState>,
    Extension(sess): Extension<Session>,
    ApiPath(id): ApiPath<String>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<DecisionRequestDto>,
) -> Result<Json<DecisionOutcomeDto>, ApiError> {
    let id = parse_id(&id)?;
    let key = idempotency_key(&headers)?;
    let decision = ApprovalDecision::from(body.decision);
    let pipeline = s.pipeline()?.clone();
    let replays = s.replays()?.clone();
    // A failed or unreadable lookup is never "no reply": nothing reaches the pipeline.
    let first = replays
        .store
        .get(&sess.actor, &id.to_string(), &key)
        .await
        .map_err(|e| {
            tracing::error!(intent = %id, category = %e, "stored decision reply not read");
            ApiError::StorageUnavailable
        })?;
    if let Some(first) = first {
        if first.decision() != decision {
            return Err(bad(
                "Idempotency-Key",
                "Already used with a different decision.",
            ));
        }
        return replayed(&first).map(Json);
    }
    let clock = s.clock.clone();
    // Its own task: a dropped request (client gone, timeout layer) must not lose the reply.
    let task = tokio::spawn(async move {
        let (reply, keep) = match pipeline.decide(id, decision, &sess.actor).await {
            Ok(out) => finish(out),
            // The actor took the decision, then died: it may have been sent. Never "nothing was
            // done"; remembered so a retry with the key does not look like a fresh decision.
            Err(PipelineError::ReplyLost) => {
                tracing::error!(intent = %id, "pipeline stopped after it took the decision");
                (Err(ApiError::DecisionUnconfirmed), true)
            }
            Err(e) => return Err(e.into()),
        };
        if keep {
            let who = (sess.actor.as_str(), id, key.as_str());
            remember(&replays, clock.as_ref(), who, decision, &reply).await;
        }
        reply
    });
    let reply = task.await.map_err(|_| {
        tracing::error!(intent = %id, "decision task failed");
        ApiError::Internal
    })?;
    reply.map(Json)
}

/// Routes of this module, relative to `/api/v1`.
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_approvals))
        .routes(routes!(decide))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::error::FirstOutcome;

    mod replay;

    #[test]
    fn storage_failure_is_retryable_503_and_unknown_intent_is_404() {
        assert_eq!(
            finish(Outcome::Error(ExecError::Storage)),
            (Err(ApiError::StorageUnavailable), false)
        );
        assert_eq!(
            finish(Outcome::Error(ExecError::InvalidInput("unknown intent"))),
            (Err(ApiError::NotFound), false)
        );
        assert_eq!(
            finish(Outcome::AlreadyDecided(Box::new(Outcome::Declined))),
            (Err(ApiError::AlreadyDecided(FirstOutcome::Declined)), false)
        );
    }

    #[test]
    fn unfinished_outcomes_are_not_remembered_and_unconfirmed_is() {
        for o in [Outcome::Queued, Outcome::Error(ExecError::Unknown)] {
            assert!(!finish(o).1);
        }
        assert_eq!(
            finish(Outcome::Unconfirmed(ExecError::Storage)),
            (Err(ApiError::DecisionUnconfirmed), true)
        );
    }

    #[test]
    fn exec_failure_detail_is_a_fixed_category() {
        let d = outcome_dto(Outcome::ExecFailed(ExecError::InvalidInput("raw text")));
        assert_eq!(d.detail.as_deref(), Some("execution"));
    }

    /// AC-77: a buy refused at send by the ledger block reads `ledger_refused` on the wire.
    #[test]
    fn ledger_blocked_send_reads_ledger_refused() {
        let g = outcome_dto(Outcome::GuardBlocked(ExecError::LedgerBlocked));
        assert_eq!(
            (g.outcome, g.detail.as_deref()),
            (OutcomeKind::GuardBlocked, Some("ledger_refused"))
        );
        let f = outcome_dto(Outcome::ExecFailed(ExecError::LedgerBlocked));
        assert_eq!(f.detail.as_deref(), Some("ledger_refused"));
    }
}
