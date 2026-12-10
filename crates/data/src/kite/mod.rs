//! Read-only client for Kite Connect (F3). Endpoint adapters build on [`KiteClient`].
//!
//! The client can only `GET`, plus one fixed `POST` that trades a login for an access token
//! ([`KiteLogin`]): it has no way to place, change or cancel an order.

mod client;
mod error;
mod historical;
mod limiter;
mod login;
mod retry;
#[cfg(test)]
#[allow(clippy::unwrap_used, dead_code, unused_imports)]
#[path = "tests/test_server.rs"]
mod test_server;

pub use client::{KiteClient, KiteCredentials};
pub use error::{ApiErrorType, KiteError};
pub use historical::{
    CandleFetchError, CandleGap, CandleReport, CandleRequest, ChunkCause, fetch_candles,
};
pub use login::{KiteLogin, LoginError, LoginStatus, MAX_REQUEST_TOKEN_LEN};
