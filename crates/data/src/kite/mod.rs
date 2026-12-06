//! Read-only client for Kite Connect (F3). Endpoint adapters build on [`KiteClient`].
//!
//! The client can only `GET`: it has no way to place, change or cancel an order.

mod client;
mod error;
mod limiter;
mod retry;
#[cfg(test)]
#[allow(clippy::unwrap_used, dead_code, unused_imports)]
#[path = "tests/test_server.rs"]
mod test_server;

pub use client::{KiteClient, KiteCredentials};
pub use error::{ApiErrorType, KiteError};
