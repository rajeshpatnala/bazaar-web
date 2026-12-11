//! The server's view of the daily Kite login (LIVE slice 7): a small trait so the routes are
//! tested with an in-memory fake, and the one adapter over `bazaar_data`'s `KiteLogin`.
//! No rule lives here: nonce, token bound and expiry are all `KiteLogin`'s.

use std::{future::Future, pin::Pin};

use bazaar_core::ports::TokenStore;
use bazaar_data::kite::{KiteLogin, LoginError, LoginStatus};
use chrono::DateTime;
use chrono_tz::Tz;

/// Boxed future so the trait is object safe.
pub type ExchangeFuture<'a> = Pin<Box<dyn Future<Output = Result<(), LoginError>> + Send + 'a>>;

/// What the Kite routes need from the login. It never hands out a token.
pub trait KiteAuth: Send + Sync {
    /// The link to send the owner to.
    fn login_url(&self) -> Result<String, LoginError>;
    /// Finish the login from the callback.
    fn exchange<'a>(&'a self, request_token: &'a str, state: &'a str) -> ExchangeFuture<'a>;
    /// Whether a token is held and unexpired now.
    fn status(&self) -> LoginStatus;
    /// When the held token expires; `None` without a valid one.
    fn expires_at(&self) -> Option<DateTime<Tz>>;
}

impl<S: TokenStore> KiteAuth for KiteLogin<S> {
    fn login_url(&self) -> Result<String, LoginError> {
        self.start().map(String::from)
    }

    fn exchange<'a>(&'a self, request_token: &'a str, state: &'a str) -> ExchangeFuture<'a> {
        Box::pin(self.complete(request_token, state))
    }

    fn status(&self) -> LoginStatus {
        KiteLogin::status(self)
    }

    fn expires_at(&self) -> Option<DateTime<Tz>> {
        KiteLogin::expires_at(self)
    }
}
