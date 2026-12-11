//! `GET /api/v1/killswitch`, `POST /api/v1/killswitch/engage` and `/release`. Writes go only
//! through the `PipelineHandle` (never the repo); the actor is the session's, never
//! the body's. Reason, actor and phrase are capped at 500 bytes (422 `TooLong`, nothing written);
//! a wrong, empty or short phrase is 403 and writes nothing. Reads fail closed: an unreadable
//! state is reported engaged (see `KillSwitchDto`). The kill switch never places an order.

use axum::extract::rejection::JsonRejection;
use axum::{Extension, Json, extract::State};
use bazaar_execution::{executor::ExecError, killswitch::ReleaseError, pipeline::PipelineError};
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    dto::{EngageRequestDto, KillSwitchDto, ReleaseRequestDto, escape_control},
    error::{ApiError, ApiJson, Problem, Recheck},
    security::Session,
    state::AppState,
};

/// Unwired stays `pipeline_closed`; a pipeline that stopped under us is `pipeline_stopped`. A
/// lost reply is `internal`: the write may have landed, so it never says "nothing was done".
fn map_err(e: PipelineError) -> ApiError {
    match e {
        PipelineError::Closed => ApiError::PipelineStopped,
        PipelineError::ReplyLost => ApiError::ResultUnknown(Recheck::KillSwitch),
        other => ApiError::from(other),
    }
}

async fn current(s: &AppState) -> Result<Json<KillSwitchDto>, ApiError> {
    let port = s.kill_switch()?;
    // Count first, then the stored row: a breaker engage landing between the two reads is never
    // paired with an older state.
    let engage_count = s.pipeline()?.engage_count();
    Ok(Json(KillSwitchDto::new(port.read().await, engage_count)))
}

/// Current kill-switch state. An unreadable state is reported `engaged: true, readable: false`.
#[utoipa::path(get, path = "/killswitch", tag = "killswitch",
    responses(
        (status = 200, body = KillSwitchDto),
        (status = 401, body = Problem, content_type = "application/problem+json"),
        (status = 503, body = Problem, content_type = "application/problem+json"),
    ))]
async fn get_state(State(s): State<AppState>) -> Result<Json<KillSwitchDto>, ApiError> {
    current(&s).await
}

/// Engage the kill switch. Already engaged writes no second row. A failed write is 503, but the
/// in-process latch stays set, so orders are still refused; the 503 body says so, and the GET
/// shows `engaged: true, latched: true` (stored OR latched). A 500 means the result is unknown.
#[utoipa::path(post, path = "/killswitch/engage", tag = "killswitch",
    request_body = EngageRequestDto,
    responses(
        (status = 200, body = KillSwitchDto),
        (status = 401, body = Problem, content_type = "application/problem+json"),
        (status = 422, body = Problem, content_type = "application/problem+json"),
        (status = 500, body = Problem, content_type = "application/problem+json"),
        (status = 503, body = Problem, content_type = "application/problem+json"),
    ))]
async fn engage(
    State(s): State<AppState>,
    Extension(sess): Extension<Session>,
    ApiJson(body): ApiJson<EngageRequestDto>,
) -> Result<Json<KillSwitchDto>, ApiError> {
    let already_engaged = s.kill_switch()?.read().await.engaged;
    s.pipeline()?
        .set_kill_switch(true, &sess.actor, &body.reason)
        .await
        .map_err(|e| match e {
            // Latched in this process but not persisted: say so.
            PipelineError::Exec(ExecError::Storage) => ApiError::KillSwitchNotSaved,
            other => map_err(other),
        })?;
    // SEC-208-1: the reason value is never logged, only its length.
    tracing::warn!(
        actor = %escape_control(&sess.actor),
        already_engaged,
        reason_len = body.reason.len(),
        "kill switch engaged"
    );
    current(&s).await
}

/// Release with the typed phrase and the dialog's `engage_count`: bad body 422, wrong phrase 403,
/// stale count 409; a refusal or failed audit write (503) leaves the switch engaged. A 500 means
/// the result is unknown.
#[utoipa::path(post, path = "/killswitch/release", tag = "killswitch",
    request_body = ReleaseRequestDto,
    responses(
        (status = 200, body = KillSwitchDto),
        (status = 401, body = Problem, content_type = "application/problem+json"),
        (status = 403, body = Problem, content_type = "application/problem+json"),
        (status = 409, body = Problem, content_type = "application/problem+json"),
        (status = 422, body = Problem, content_type = "application/problem+json"),
        (status = 500, body = Problem, content_type = "application/problem+json"),
        (status = 503, body = Problem, content_type = "application/problem+json"),
    ))]
async fn release(
    State(s): State<AppState>,
    Extension(sess): Extension<Session>,
    body: Result<Json<ReleaseRequestDto>, JsonRejection>,
) -> Result<Json<KillSwitchDto>, ApiError> {
    let Json(body) =
        body.map_err(|r| ApiError::from_json_rejection(&r, &["phrase", "engage_count"]))?;
    s.kill_switch()?;
    s.pipeline()?
        .release_if(&body.engage_count, &sess.actor, &body.phrase)
        .await
        .map_err(|e| {
            if matches!(e, PipelineError::Release(ReleaseError::WrongPhrase)) {
                // Never log the phrase itself.
                tracing::warn!(
                    actor = %escape_control(&sess.actor),
                    "kill switch release refused: wrong phrase"
                );
            }
            if matches!(e, PipelineError::CountChanged) {
                tracing::warn!(actor = %escape_control(&sess.actor), "kill switch release refused: engaged again");
            }
            map_err(e)
        })?;
    tracing::warn!(actor = %escape_control(&sess.actor), "kill switch released");
    current(&s).await
}

/// Routes of this module, relative to `/api/v1`.
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_state))
        .routes(routes!(engage))
        .routes(routes!(release))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn killswitch_reply_lost_is_result_unknown() {
        let lost = map_err(PipelineError::ReplyLost);
        assert_eq!(lost, ApiError::ResultUnknown(Recheck::KillSwitch));
        assert_eq!(
            (lost.status().as_u16(), lost.problem().type_.as_str()),
            (500, "urn:bazaar:problem:internal")
        );
        assert!(!lost.problem().detail.contains("Nothing was done"));
    }

    /// RISK-292-1: the lost-reply detail says the result is unknown and to check before a retry.
    #[test]
    fn killswitch_reply_lost_detail_says_check_before_retry() {
        let p = map_err(PipelineError::ReplyLost).problem();
        assert_eq!(
            p.detail,
            "The server lost the reply to this request, so the result is unknown. Check the kill switch state before you retry."
        );
        assert_ne!(p.detail, ApiError::Internal.problem().detail);
        assert_eq!((p.code.as_str(), p.errors.len()), ("internal", 0));
    }

    #[test]
    fn stopped_pipeline_differs_from_unwired() {
        let stopped = map_err(PipelineError::Closed);
        assert_eq!(stopped.code(), "pipeline_stopped");
        assert_ne!(stopped.code(), ApiError::PipelineClosed.code());
        assert_eq!(stopped.status(), 503);
    }

    #[test]
    fn too_long_is_422_and_wrong_phrase_is_403() {
        assert_eq!(map_err(PipelineError::TooLong).status(), 422);
        let w = map_err(PipelineError::Release(ReleaseError::WrongPhrase));
        assert_eq!(
            (w.status().as_u16(), w.code()),
            (403, "release_phrase_mismatch")
        );
    }
}
