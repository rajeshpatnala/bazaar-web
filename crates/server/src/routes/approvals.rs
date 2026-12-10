//! `GET /api/v1/approvals` and `POST /api/v1/approvals/{id}/decision`. No route places an order:
//! a decision goes only through `PipelineHandle::decide`, which checks the TTL and re-runs the
//! gate with a fresh quote before any send (RISK-132-1). The actor is the session's, never the
//! body's (SEC-132-1).

use axum::{Extension, Json, extract::State, http::HeaderMap};
use bazaar_core::ports::ApprovalDecision;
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
    state::{AppState, DecisionReply},
};

/// Header that makes a retried decision return the first reply.
pub const IDEMPOTENCY_HEADER: &str = "idempotency-key";
use bazaar_core::decision_replay::{KEY_MAX, KEY_MIN};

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
    if !(KEY_MIN..=KEY_MAX).contains(&k.len()) || !k.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(bad("Idempotency-Key", msg));
    }
    Ok(k.to_owned())
}

/// Idempotency cache key: one entry per actor, order and header value.
fn cache_key(actor: &str, id: IntentId, key: &str) -> String {
    format!("{actor}:{id}:{key}")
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

/// The reply for a decision, and whether it is remembered under the `Idempotency-Key`. Every
/// outcome that finished the intent is (declined, expired, placed, `placed_unrecorded`, blocked,
/// `quote_drifted`, `guard_blocked`, `exec_failed` and the 500 `decision_unconfirmed`). Not remembered,
/// so a retry runs again: a storage failure while still pending (503, the intent is re-queued) and
/// an unknown intent (404). A repeat decision (409) is not remembered either.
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
/// `storage_unavailable` (order still pending) and a 404 are not remembered: retry them. The cache
/// is in memory: after an eviction at 256 keys a retry gets 409, as may the second of two
/// simultaneous requests; after a restart a finished order is 404, except one that ended
/// `decision_unconfirmed` while still `approved`: the restart resumes it and may send it if the
/// TTL, gate and guard checks pass. Nothing is sent twice (persisted keys: slice 27b). A decision
/// that timed out (408) may still be carried out.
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
    let key = cache_key(&sess.actor, id, &idempotency_key(&headers)?);
    let decision = ApprovalDecision::from(body.decision);
    let approve = decision == ApprovalDecision::Approve;
    if let Some((first_approve, first)) = s.idempotency().get(&key) {
        if first_approve != approve {
            return Err(bad(
                "Idempotency-Key",
                "Already used with a different decision.",
            ));
        }
        return first.map(Json);
    }
    let pipeline = s.pipeline()?.clone();
    let cache = s.idempotency().clone();
    // Its own task: a dropped request (client gone, timeout layer) must not lose the reply.
    let task = tokio::spawn(async move {
        let out = match pipeline.decide(id, decision, &sess.actor).await {
            Ok(out) => out,
            // The actor took the decision, then died: it may have been sent. Never "nothing was
            // done"; remembered so a retry with the key does not look like a fresh decision.
            Err(PipelineError::ReplyLost) => {
                tracing::error!(intent = %id, "pipeline stopped after it took the decision");
                let reply = Err(ApiError::DecisionUnconfirmed);
                cache.put(key, approve, reply.clone());
                return reply;
            }
            Err(e) => return Err(e.into()),
        };
        let (reply, remember) = finish(out);
        if remember {
            cache.put(key, approve, reply.clone());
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
    fn cache_key_is_scoped_to_actor() {
        let id = parse_id(&"a".repeat(32)).unwrap();
        let k = cache_key("owner", id, "key-0001");
        assert_ne!(k, cache_key("other", id, "key-0001"));
        assert_ne!(k, cache_key("owner", id, "key-0002"));
        let other = parse_id(&"b".repeat(32)).unwrap();
        assert_ne!(k, cache_key("owner", other, "key-0001"));
        assert_eq!(k, cache_key("owner", id, "key-0001"));
    }

    #[test]
    fn exec_failure_detail_is_a_fixed_category() {
        let d = outcome_dto(Outcome::ExecFailed(ExecError::InvalidInput("raw text")));
        assert_eq!(d.detail.as_deref(), Some("execution"));
    }
}
