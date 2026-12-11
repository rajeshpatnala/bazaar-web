//! Required margin for one order, from Kite's order-margins calculation. Nothing is ordered.
//!
//! Unknown fails closed: no usable figure means a [`MarginUnknown`] naming why, never 0 and
//! never an earlier value; nothing is cached. A total of 0 or below is unknown on buys and
//! sells alike. Exits must not depend on this source: margin is an input to entries only.
//!
//! The port carries no price, so the figure is for a market order at the current price. Ask
//! again for the order's own quantity before approving it.
//!
//! No token is kept: the caller passes the current login's token on every read. Each read is
//! sent once, with one deadline of `request_timeout_secs` that includes the queue wait.

use std::sync::Arc;
use std::time::Duration;

use bazaar_core::clock::Clock;
use bazaar_core::config::KiteSection;
use bazaar_core::ports::{MarginSource, SourceError};
use bazaar_core::secret::{AccessToken, Secret};
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::json;
use serde_json::value::RawValue;
use thiserror::Error;

use super::quote::is_symbol;
use super::{KiteClient, KiteCredentials, KiteError};

/// The app trades NSE cash only and the port carries no exchange.
const EXCHANGE: &str = "NSE";

const PRODUCTS: [&str; 3] = ["CNC", "MIS", "NRML"];

/// Why there is no margin figure. Holds no upstream text, so it can be logged or shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum MarginUnknown {
    /// No token, an expired one, or Kite rejected the session.
    #[error("kite login required for the margin")]
    LoginRequired,
    /// The symbol, quantity or product cannot be sent; nothing was.
    #[error("margin was asked for an order that cannot be sent")]
    InvalidRequest,
    /// Too many calls already wait for a rate slot; nothing was sent.
    #[error("kite client is too busy to ask for the margin")]
    Busy,
    #[error("margin call timed out")]
    Timeout,
    /// A status other than 200, a redirect, an error reply or a failed connection.
    #[error("kite did not give a margin")]
    Refused,
    /// Not JSON, too large, or not exactly one row for the order asked.
    #[error("kite margin reply cannot be read")]
    BadReply,
    /// The row's `total` is absent, `null` or not a number a `Decimal` holds exactly.
    #[error("kite margin reply has no usable total")]
    MissingTotal,
    #[error("kite margin total is not above zero")]
    NonPositive,
}

impl From<KiteError> for MarginUnknown {
    fn from(error: KiteError) -> Self {
        match error {
            KiteError::LoginRequired => Self::LoginRequired,
            KiteError::InvalidRequest(_) => Self::InvalidRequest,
            KiteError::Busy => Self::Busy,
            KiteError::Timeout => Self::Timeout,
            KiteError::TooLarge { .. } | KiteError::Decode { .. } => Self::BadReply,
            KiteError::Config(_)
            | KiteError::DisallowedTarget
            | KiteError::RateLimited
            | KiteError::Redirect { .. }
            | KiteError::Rejected { .. }
            | KiteError::Upstream { .. }
            | KiteError::Transport => Self::Refused,
        }
    }
}

/// The fields read from the reply's one row. `total` stays as the sent text.
#[derive(Deserialize)]
struct WireMargin {
    tradingsymbol: String,
    exchange: String,
    total: Option<Box<RawValue>>,
}

/// NSE order margins from Kite.
pub struct KiteMargins {
    client: KiteClient,
    api_key: Secret,
    clock: Arc<dyn Clock>,
    deadline: Duration,
}

/// Shows nothing: no credential and no address.
impl std::fmt::Debug for KiteMargins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KiteMargins").finish_non_exhaustive()
    }
}

impl KiteMargins {
    #[must_use]
    pub fn new(
        client: KiteClient,
        config: &KiteSection,
        api_key: Secret,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            client,
            api_key,
            clock,
            deadline: Duration::from_secs(config.request_timeout_secs.into()),
        }
    }

    /// Rupees of margin for `qty` of the plain NSE `symbol`; `product` is CNC, MIS or NRML.
    pub async fn margin(
        &self,
        token: &AccessToken,
        symbol: &str,
        qty: u32,
        is_buy: bool,
        product: &str,
    ) -> Result<Decimal, MarginUnknown> {
        if !is_symbol(symbol) || qty == 0 || !PRODUCTS.contains(&product) {
            return Err(MarginUnknown::InvalidRequest);
        }
        if !token.is_valid_at(self.clock.now_ist()) {
            return Err(MarginUnknown::LoginRequired);
        }
        let credentials = KiteCredentials {
            api_key: &self.api_key,
            access_token: token.secret(),
        };
        let orders = json!([{
            "exchange": EXCHANGE,
            "tradingsymbol": symbol,
            "transaction_type": if is_buy { "BUY" } else { "SELL" },
            "variety": "regular",
            "product": product,
            "order_type": "MARKET",
            "quantity": qty,
        }]);
        let call = self.client.post_order_margins(&orders, credentials);
        // Dropping the call frees its queue place and sends nothing more.
        let [row]: [WireMargin; 1] = tokio::time::timeout(self.deadline, call)
            .await
            .unwrap_or(Err(KiteError::Timeout))?;
        if row.tradingsymbol != symbol || row.exchange != EXCHANGE {
            return Err(MarginUnknown::BadReply);
        }
        let total = row
            .total
            .and_then(|raw| Decimal::from_str_exact(raw.get()).ok())
            .ok_or(MarginUnknown::MissingTotal)?;
        (total > Decimal::ZERO)
            .then_some(total)
            .ok_or(MarginUnknown::NonPositive)
    }

    /// The core [`MarginSource`] port for the current login, borrowed for as long as it is used.
    #[must_use]
    pub fn with_token<'a>(&'a self, token: &'a AccessToken) -> impl MarginSource + 'a {
        WithToken {
            margins: self,
            token,
        }
    }
}

struct WithToken<'a> {
    margins: &'a KiteMargins,
    token: &'a AccessToken,
}

impl MarginSource for WithToken<'_> {
    /// Every unknown is `Unavailable`; the log line keeps the reason.
    async fn required_margin(
        &self,
        symbol: &str,
        qty: u32,
        is_buy: bool,
        product: &str,
    ) -> Result<Decimal, SourceError> {
        self.margins
            .margin(self.token, symbol, qty, is_buy, product)
            .await
            .map_err(|reason| {
                tracing::warn!(?reason, "kite margin unknown");
                SourceError::Unavailable
            })
    }
}

#[cfg(test)]
#[path = "margins/tests/acceptance.rs"]
mod acceptance;
