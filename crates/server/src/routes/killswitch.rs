//! `GET /api/v1/killswitch`, `POST /api/v1/killswitch/engage` and `/release`. Writes go only
//! through the `PipelineHandle` (engage: `set_kill_switch`, release: `release_if` with the
//! `engage_count` the user saw; never the repo); the actor is the session's, never
//! the body's. Reason, actor and phrase are capped at 500 bytes (422 `TooLong`, nothing written);
//! a wrong, empty or short phrase is 403 and writes nothing. Reads fail closed: an unreadable
//! state is reported engaged (see `KillSwitchDto`). The kill switch never places an order.

use axum::{
    Extension, Json,
    extract::{State, rejection::JsonRejection},
};
use bazaar_execution::{executor::ExecError, killswitch::ReleaseError, pipeline::PipelineError};
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    dto::{EngageRequestDto, KillSwitchDto, ReleaseRequestDto, escape_control},
    error::{ApiError, ApiJson, Problem},
    security::Session,
    state::AppState,
};

/// Unwired stays `pipeline_closed`; a pipeline that stopped under us is `pipeline_stopped`.
fn map_err(e: PipelineError) -> ApiError {
    match e {
        PipelineError::Closed => ApiError::PipelineStopped,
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
/// shows `engaged: true, latched: true` (stored OR latched).
#[utoipa::path(post, path = "/killswitch/engage", tag = "killswitch",
    request_body = EngageRequestDto,
    responses(
        (status = 200, body = KillSwitchDto),
        (status = 401, body = Problem, content_type = "application/problem+json"),
        (status = 422, body = Problem, content_type = "application/problem+json"),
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

/// Release with the typed phrase and the `engage_count` the dialog showed. A missing or
/// wrong-type count is 422 naming `engage_count`; a wrong, empty or short phrase is 403; then a
/// count that is no longer current is 409 `kill_switch_changed` (engaged again since). Phrase and
/// count are compared in the actor's one `release_if` step; any refusal writes nothing. A failed
/// audit write is 503 and the switch stays engaged.
#[utoipa::path(post, path = "/killswitch/release", tag = "killswitch",
    request_body = ReleaseRequestDto,
    responses(
        (status = 200, body = KillSwitchDto),
        (status = 401, body = Problem, content_type = "application/problem+json"),
        (status = 403, body = Problem, content_type = "application/problem+json"),
        (status = 409, body = Problem, content_type = "application/problem+json"),
        (status = 422, body = Problem, content_type = "application/problem+json"),
        (status = 503, body = Problem, content_type = "application/problem+json"),
    ))]
async fn release(
    State(s): State<AppState>,
    Extension(sess): Extension<Session>,
    body: Result<Json<ReleaseRequestDto>, JsonRejection>,
) -> Result<Json<KillSwitchDto>, ApiError> {
    let Json(body) =
        body.map_err(|r| ApiError::from_json_rejection(&r, ReleaseRequestDto::FIELDS))?;
    s.kill_switch()?;
    s.pipeline()?
        .release_if(&body.engage_count, &sess.actor, &body.phrase)
        .await
        .map_err(|e| {
            // Never log the phrase or either count.
            match e {
                PipelineError::Release(ReleaseError::WrongPhrase) => tracing::warn!(
                    actor = %escape_control(&sess.actor),
                    "kill switch release refused: wrong phrase"
                ),
                PipelineError::CountChanged => tracing::warn!(
                    actor = %escape_control(&sess.actor),
                    "kill switch release refused: engaged again since the read"
                ),
                _ => {}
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
        let c = map_err(PipelineError::CountChanged);
        assert_eq!(
            (c.status().as_u16(), c.code()),
            (409, "kill_switch_changed")
        );
    }
}
