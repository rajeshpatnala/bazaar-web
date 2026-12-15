//! Read-only client for Kite Connect (F3). Endpoint adapters build on [`KiteClient`].
//!
//! The client can only `GET`, plus two fixed `POST`s: one trades a login for an access token
//! ([`KiteLogin`]), one asks what margin an order would need ([`KiteMargins`]). It has no way
//! to place, change or cancel an order.

mod client;
mod error;
mod historical;
mod limiter;
mod login;
mod margins;
mod quote;
mod retry;
#[cfg(test)]
#[allow(clippy::unwrap_used, dead_code, unused_imports)]
#[path = "tests/test_server.rs"]
mod test_server;

#[cfg(test)]
#[path = "tests/instrument_refresh.rs"]
mod instrument_refresh;

pub use client::{KiteClient, KiteCredentials};
pub use error::{ApiErrorType, KiteError};
pub use historical::{
    CandleFetchError, CandleGap, CandleReport, CandleRequest, ChunkCause, default_from,
    fetch_candles, replace_series,
};
pub use login::{KiteLogin, LoginError, LoginStatus, MAX_REQUEST_TOKEN_LEN};
pub use margins::{KiteMargins, MarginUnknown};
pub use quote::KiteQuotes;
