//! The Kite login (BZ-406a): the link the owner opens, then the one exchange of the returned
//! `request_token` for an access token that lasts until the next `[kite] token_expiry_*` time.
//!
//! Fails closed. A `state` nonce ties the callback to a login this app started and works once.
//! `LoggedIn` means a token that was saved, or restored, and has not expired by the `Clock`.
//! A failed exchange keeps a token already held; a failed save drops it and clears the store.
//! No secret, nonce or upstream text reaches a log, an error or `Debug`.

use std::fmt::{self, Write as _};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use bazaar_core::clock::Clock;
use bazaar_core::config::KiteSection;
use bazaar_core::ports::{TokenError, TokenStore};
use bazaar_core::secret::{AccessToken, Secret};
use chrono::{DateTime, Days, NaiveTime};
use chrono_tz::Asia::Kolkata;
use chrono_tz::Tz;
use reqwest::Url;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use thiserror::Error;

use super::{KiteClient, KiteError};

/// Longest `request_token` accepted from the callback.
pub const MAX_REQUEST_TOKEN_LEN: usize = 128;
/// The owner is sent only to hosts under this domain. Not in config, so config cannot widen it.
const LOGIN_DOMAIN_SUFFIX: &str = ".zerodha.com";

/// Why a login step did nothing. Carries a category only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum LoginError {
    #[error("no kite login is waiting for a reply")]
    NotStarted,
    #[error("the reply does not belong to the login this app started")]
    StateMismatch,
    #[error("another kite login step is still running")]
    Busy,
    #[error("the request token is not a plain token")]
    BadRequestToken,
    #[error("the kite login page setting is not an allowed https address")]
    BadLoginUrl,
    #[error("the system random source failed")]
    Random,
    #[error("kite token exchange failed: {0}")]
    Exchange(#[from] KiteError),
    #[error("kite answered without an access token")]
    BadResponse,
    #[error("kite login could not be stored: {0}")]
    Store(#[from] TokenError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginStatus {
    LoggedIn,
    LoggedOut,
}

#[derive(Default)]
struct State {
    /// The nonce of the link last handed out, until a callback uses it up.
    pending: Option<String>,
    token: Option<AccessToken>,
}

/// The owner's Kite session. `Debug` shows nothing of it.
pub struct KiteLogin<S> {
    client: KiteClient,
    login_url: Url,
    api_key: Secret,
    api_secret: Secret,
    expiry: NaiveTime,
    store: S,
    clock: Arc<dyn Clock>,
    /// Held while a step runs, so an exchange, restore and logout never overlap. Dropping a
    /// cancelled step releases it.
    step: tokio::sync::Mutex<()>,
    /// Never held across an `await`, so `status` always answers at once.
    state: Mutex<State>,
}

impl<S> fmt::Debug for KiteLogin<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KiteLogin").finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct Session {
    access_token: Option<String>,
}

impl<S: TokenStore> KiteLogin<S> {
    /// Starts logged out; call [`Self::restore`] to pick up a stored token.
    pub fn new(
        client: KiteClient,
        config: &KiteSection,
        api_key: Secret,
        api_secret: Secret,
        store: S,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, LoginError> {
        let expiry = NaiveTime::from_hms_opt(
            config.token_expiry_hour_ist,
            config.token_expiry_minute_ist,
            0,
        )
        .ok_or(KiteError::Config("token expiry is not a time of day"))?;
        Ok(Self {
            client,
            login_url: login_url(config)?,
            api_key,
            api_secret,
            expiry,
            store,
            clock,
            step: tokio::sync::Mutex::new(()),
            state: Mutex::default(),
        })
    }

    /// The link to send the owner to. Replaces any login still waiting; keeps a held token.
    pub fn start(&self) -> Result<Url, LoginError> {
        let _step = self.step.try_lock().map_err(|_| LoginError::Busy)?;
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|_| LoginError::Random)?;
        let nonce = hex(&bytes);
        let mut url = self.login_url.clone();
        url.query_pairs_mut()
            .append_pair("v", "3")
            .append_pair("api_key", self.api_key.expose())
            .append_pair("redirect_params", &format!("state={nonce}"));
        self.state().pending = Some(nonce);
        Ok(url)
    }

    /// Finish the login from the callback. Any call uses up the waiting nonce, and the
    /// exchange is sent once, never retried.
    pub async fn complete(&self, request_token: &str, state: &str) -> Result<(), LoginError> {
        // Lock before taking the nonce, so no `logout` can run between the two.
        let step = self.step.try_lock();
        let pending = self.state().pending.take();
        let _step = step.map_err(|_| LoginError::Busy)?;
        let pending = pending.ok_or(LoginError::NotStarted)?;
        if !bool::from(pending.as_bytes().ct_eq(state.as_bytes())) {
            return Err(LoginError::StateMismatch);
        }
        if !(1..=MAX_REQUEST_TOKEN_LEN).contains(&request_token.len())
            || !request_token.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return Err(LoginError::BadRequestToken);
        }
        let result = self.exchange(request_token).await;
        match &result {
            Ok(()) => tracing::info!("kite login completed"),
            Err(error) => tracing::warn!(%error, "kite login failed"),
        }
        result
    }

    async fn exchange(&self, request_token: &str) -> Result<(), LoginError> {
        // Read before sending: a reply that crosses the cutoff must not gain a day.
        let expires_at = self.next_expiry(self.clock.now_ist())?;
        let api_key = self.api_key.expose();
        let signed = format!("{api_key}{request_token}{}", self.api_secret.expose());
        let checksum = hex(&Sha256::digest(signed.as_bytes()));
        let session: Session = self
            .client
            .post_session_token(&[
                ("api_key", api_key),
                ("request_token", request_token),
                ("checksum", &checksum),
            ])
            .await?;
        let value = session
            .access_token
            .filter(|t| !t.trim().is_empty())
            .ok_or(LoginError::BadResponse)?;
        let token = AccessToken::new(Secret::new(value), expires_at);
        if let Err(error) = self.store.save(&token).await {
            // Kite has issued a new token, so the old one can no longer be trusted.
            self.state().token = None;
            if let Err(clear) = self.store.clear().await {
                tracing::warn!(error = %clear, "old kite token could not be cleared");
            }
            return Err(error.into());
        }
        self.state().token = Some(token);
        Ok(())
    }

    /// `LoggedIn` only while the held token is valid now.
    pub fn status(&self) -> LoginStatus {
        let now = self.clock.now_ist();
        match &self.state().token {
            Some(token) if token.is_valid_at(now) => LoginStatus::LoggedIn,
            _ => LoginStatus::LoggedOut,
        }
    }

    /// When the held token expires, only while it is valid now. Never the token itself.
    pub fn expires_at(&self) -> Option<DateTime<Tz>> {
        let now = self.clock.now_ist();
        let state = self.state();
        let token = state.token.as_ref().filter(|t| t.is_valid_at(now))?;
        Some(token.expires_at())
    }

    /// Pick up the stored token. An unreadable store, an expired token, or one that claims to
    /// outlive the next cutoff is `LoggedOut`; the store is not changed.
    pub async fn restore(&self) -> Result<LoginStatus, LoginError> {
        let _step = self.step.try_lock().map_err(|_| LoginError::Busy)?;
        let stored = self.store.load().await.unwrap_or_else(|error| {
            tracing::warn!(%error, "stored kite token could not be read");
            None
        });
        let latest = self.next_expiry(self.clock.now_ist())?;
        // An expired token is left to `status`, which judges it at every call.
        self.state().token = stored.filter(|t| t.expires_at() <= latest);
        Ok(self.status())
    }

    /// Clear the store, then forget the token and any waiting login. A failed clear changes
    /// nothing.
    pub async fn logout(&self) -> Result<(), LoginError> {
        let _step = self.step.try_lock().map_err(|_| LoginError::Busy)?;
        self.store.clear().await?;
        *self.state() = State::default();
        Ok(())
    }

    /// The first configured IST expiry time strictly after `now`.
    fn next_expiry(&self, now: DateTime<Tz>) -> Result<DateTime<Tz>, KiteError> {
        let today = now.with_timezone(&Kolkata).date_naive();
        (0..=1)
            .filter_map(|ahead| today.checked_add_days(Days::new(ahead)))
            .filter_map(|day| {
                day.and_time(self.expiry)
                    .and_local_timezone(Kolkata)
                    .single()
            })
            .find(|at| *at > now)
            .ok_or(KiteError::Config("no next token expiry time"))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// `[kite] login_url`, only if it is plain https on an allowed Zerodha host with nothing added.
fn login_url(config: &KiteSection) -> Result<Url, LoginError> {
    Url::parse(&config.login_url)
        .ok()
        .filter(|url| {
            url.scheme() == "https"
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
                && url.host_str().is_some_and(|host| {
                    host.ends_with(LOGIN_DOMAIN_SUFFIX)
                        && config.allowed_hosts.iter().any(|h| h == host)
                })
        })
        .ok_or(LoginError::BadLoginUrl)
}

/// Lowercase hex.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, b| {
        // Writing to a `String` cannot fail.
        let _infallible = write!(out, "{b:02x}");
        out
    })
}

#[cfg(test)]
#[path = "login/tests/acceptance.rs"]
mod acceptance;
