//! Kite login routes (LIVE slice 7). `login-url` and `status` need a session; the callback is
//! the one exempt path, because Kite's redirect carries no app cookie. Its guard is the one-use
//! `state` nonce checked by the login itself. Nothing from the request is echoed or logged.

use std::sync::Arc;

use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
};
use bazaar_data::kite::{LoginError, LoginStatus};
use serde::Deserialize;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::{
    dto::{KiteLoginUrlDto, KiteStatusDto, KiteStatusReason},
    error::{ApiError, Problem},
    kite::KiteAuth,
    state::AppState,
};

const LOGGED_IN: &str = "Kite login complete. You can close this tab and go back to Bazaar.";
const EXPIRED: &str = "Login required: this Kite session has already expired. \
Start the Kite login again from Bazaar.";

/// What Kite's redirect must carry; its other parameters are ignored.
#[derive(Deserialize)]
pub struct CallbackQuery {
    request_token: String,
    state: String,
}

impl std::fmt::Debug for CallbackQuery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallbackQuery").finish_non_exhaustive()
    }
}

/// `GET /api/v1/kite/callback` (public, not in the `OpenAPI` document).
///
/// The exchange runs in its own task, so a browser that disconnects cannot stop it between
/// Kite issuing the token and the token being saved.
pub async fn callback(
    State(s): State<AppState>,
    query: Result<Query<CallbackQuery>, QueryRejection>,
) -> Result<&'static str, ApiError> {
    let kite = Arc::clone(s.kite().ok_or(ApiError::KiteNotConfigured)?);
    // A missing or repeated parameter. The rejection is dropped: it may quote the query.
    let Ok(Query(q)) = query else {
        return Err(ApiError::KiteCallbackRejected);
    };
    let task = {
        let kite = Arc::clone(&kite);
        tokio::spawn(async move { kite.exchange(&q.request_token, &q.state).await })
    };
    match task.await {
        // `Ok` is not enough: a reply that landed after the cutoff is already expired.
        Ok(Ok(())) => Ok(match kite.status() {
            LoginStatus::LoggedIn => LOGGED_IN,
            LoginStatus::LoggedOut => EXPIRED,
        }),
        Ok(Err(error)) => Err(callback_error(error)),
        Err(_) => {
            tracing::error!("kite login task stopped before it finished");
            Err(ApiError::KiteLoginFailed)
        }
    }
}

/// A refusal before anything was sent is a 400; anything after that is one fixed failure.
fn callback_error(error: LoginError) -> ApiError {
    match error {
        LoginError::NotStarted
        | LoginError::StateMismatch
        | LoginError::BadRequestToken
        | LoginError::Busy => ApiError::KiteCallbackRejected,
        LoginError::Exchange(_)
        | LoginError::BadResponse
        | LoginError::Store(_)
        | LoginError::BadLoginUrl
        | LoginError::Random => ApiError::KiteLoginFailed,
    }
}

/// The link that starts a Kite login. Asking for one replaces any login still waiting.
#[utoipa::path(get, path = "/kite/login-url", tag = "kite",
    responses(
        (status = 200, body = KiteLoginUrlDto),
        (status = 401, body = Problem, content_type = "application/problem+json"),
        (status = 409, body = Problem, content_type = "application/problem+json"),
        (status = 500, body = Problem, content_type = "application/problem+json"),
        (status = 503, body = Problem, content_type = "application/problem+json"),
    ))]
#[allow(clippy::unused_async)] // axum handlers must be async fns
async fn kite_login_url(State(s): State<AppState>) -> Result<Json<KiteLoginUrlDto>, ApiError> {
    let kite = s.kite().ok_or(ApiError::KiteNotConfigured)?;
    match kite.login_url() {
        Ok(url) => Ok(Json(KiteLoginUrlDto { url })),
        Err(LoginError::Busy) => Err(ApiError::KiteLoginBusy),
        Err(error) => {
            tracing::error!(%error, "kite login link could not be built");
            Err(ApiError::Internal)
        }
    }
}

/// Whether the daily Kite login is in place. Never carries a token.
#[utoipa::path(get, path = "/kite/status", tag = "kite",
    responses(
        (status = 200, body = KiteStatusDto),
        (status = 401, body = Problem, content_type = "application/problem+json"),
    ))]
#[allow(clippy::unused_async)] // axum handlers must be async fns
async fn kite_status(State(s): State<AppState>) -> Json<KiteStatusDto> {
    Json(read_status(s.kite().map(AsRef::as_ref)))
}

/// Logged in only when the login says so and can name the expiry.
fn read_status(kite: Option<&dyn KiteAuth>) -> KiteStatusDto {
    let expires_at = kite
        .filter(|k| k.status() == LoginStatus::LoggedIn)
        .and_then(KiteAuth::expires_at)
        .map(|at| at.to_rfc3339());
    let reason = match (kite, &expires_at) {
        (None, _) => Some(KiteStatusReason::NotConfigured),
        (Some(_), None) => Some(KiteStatusReason::LoginRequired),
        (Some(_), Some(_)) => None,
    };
    KiteStatusDto {
        logged_in: expires_at.is_some(),
        expires_at,
        reason,
    }
}

/// Session routes of this module, relative to `/api/v1`. The callback is wired in `app::build`.
pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(kite_login_url))
        .routes(routes!(kite_status))
}
