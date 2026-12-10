//! REST quotes (`GET /quote`) for the gate re-run and paper fills. Read-only.
//!
//! Unknown fails closed: no usable price or exchange time means no snapshot
//! (`SourceError::Unavailable`), never 0 and never an earlier value; nothing is cached. A
//! circuit limit that is missing or not above zero is `None`. `bar_volume` is always `None`:
//! Kite's `volume` is the day's total, which would loosen the paper participation cap.
//! `timestamp` can be fresh while the price is from an old trade, so a quote is also unknown
//! unless its `last_trade_time` is at most `max_quote_age` before `timestamp`, and not after it.
//!
//! No token is kept: the caller passes the current login's token on every read, so a logout
//! or a new login takes effect at once.
//!
//! Each batch of at most `max_quote_batch` symbols has one deadline of `request_timeout_secs`
//! covering the queue wait, every attempt and the backoff. Batches run one after another, and
//! a failed one makes only its own symbols unknown.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use bazaar_core::clock::Clock;
use bazaar_core::config::KiteSection;
use bazaar_core::ports::{QuoteSnapshot, QuoteSource, SourceError};
use bazaar_core::secret::{AccessToken, Secret};
use chrono::{DateTime, NaiveDateTime, TimeDelta, TimeZone};
use chrono_tz::{Asia::Kolkata, Tz};
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::value::RawValue;

use super::retry::category;
use super::{KiteClient, KiteCredentials, KiteError};

/// Longer than any exchange symbol; a bound on what goes into the request.
const MAX_SYMBOL_LEN: usize = 64;

/// The reply's `data`, keyed by the instrument asked for (`NSE:INFY`).
type Reply = HashMap<String, Box<RawValue>>;

/// The fields read from one instrument. Prices stay as the sent text, so no `f64` is involved.
#[derive(Deserialize)]
struct WireQuote {
    /// Exchange time in IST, without an offset.
    timestamp: Option<String>,
    /// When the trade behind `last_price` happened, in the same form.
    last_trade_time: Option<String>,
    last_price: Option<Box<RawValue>>,
    lower_circuit_limit: Option<Box<RawValue>>,
    upper_circuit_limit: Option<Box<RawValue>>,
}

/// NSE quotes from Kite.
pub struct KiteQuotes {
    client: KiteClient,
    api_key: Secret,
    clock: Arc<dyn Clock>,
    max_batch: usize,
    deadline: Duration,
    max_trade_gap: TimeDelta,
}

/// Shows nothing: no credential and no address.
impl std::fmt::Debug for KiteQuotes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KiteQuotes").finish_non_exhaustive()
    }
}

impl KiteQuotes {
    /// `max_quote_age` is the risk config's `data.max_quote_age_secs` (G15).
    #[must_use]
    pub fn new(
        client: KiteClient,
        config: &KiteSection,
        api_key: Secret,
        max_quote_age: Duration,
        clock: Arc<dyn Clock>,
    ) -> Self {
        // The loader refuses 0; `chunks_mut(0)` would panic.
        let max_batch = usize::try_from(config.max_quote_batch).unwrap_or(usize::MAX);
        Self {
            client,
            api_key,
            clock,
            max_batch: max_batch.max(1),
            deadline: Duration::from_secs(config.request_timeout_secs.into()),
            // Out of range gives the strictest bound, never a looser one.
            max_trade_gap: TimeDelta::from_std(max_quote_age).unwrap_or_else(|_| TimeDelta::zero()),
        }
    }

    /// A [`QuoteSource`] for one read with this token. Build it for each read from the
    /// current login; never keep it.
    #[must_use]
    pub fn with_token<'a>(&'a self, token: &'a AccessToken) -> KiteQuotesRead<'a> {
        KiteQuotesRead {
            quotes: self,
            token,
        }
    }

    /// One result per symbol (plain NSE symbols), in the order given. A symbol that cannot be
    /// sent as one instrument is unknown and is not sent.
    pub async fn quotes(
        &self,
        token: &AccessToken,
        symbols: &[&str],
    ) -> Vec<Result<QuoteSnapshot, SourceError>> {
        let mut results = vec![Err(SourceError::Unavailable); symbols.len()];
        let mut wanted: Vec<_> = symbols
            .iter()
            .zip(&mut results)
            .filter(|(symbol, _)| is_symbol(symbol))
            .map(|(symbol, result)| (format!("NSE:{symbol}"), result))
            .collect();
        for batch in wanted.chunks_mut(self.max_batch) {
            let keys: Vec<String> = batch.iter().map(|(key, _)| key.clone()).collect();
            match self.fetch(token, &keys).await {
                Ok(reply) => {
                    let now = self.clock.now_ist();
                    // By key, never by position: an instrument Kite left out stays unknown.
                    for (key, result) in batch {
                        let found = reply
                            .get(key.as_str())
                            .and_then(|q| snapshot(q, now, self.max_trade_gap));
                        **result = found.ok_or(SourceError::Unavailable);
                    }
                }
                Err(error) => tracing::warn!(
                    category = category(&error),
                    symbols = batch.len(),
                    "kite quotes unknown"
                ),
            }
        }
        results
    }

    /// One `/quote` call. An expired or blank login sends nothing.
    async fn fetch(&self, token: &AccessToken, keys: &[String]) -> Result<Reply, KiteError> {
        if !token.is_valid_at(self.clock.now_ist()) {
            return Err(KiteError::LoginRequired);
        }
        let credentials = KiteCredentials {
            api_key: &self.api_key,
            access_token: token.secret(),
        };
        let query: Vec<_> = keys.iter().map(|key| ("i", key.as_str())).collect();
        let call = self.client.get_json("/quote", &query, credentials);
        // Dropping the call frees its queue place and sends nothing more.
        tokio::time::timeout(self.deadline, call)
            .await
            .unwrap_or(Err(KiteError::Timeout))
    }
}

/// [`KiteQuotes`] with a borrowed token, from [`KiteQuotes::with_token`].
pub struct KiteQuotesRead<'a> {
    quotes: &'a KiteQuotes,
    token: &'a AccessToken,
}

/// Shows nothing, like [`KiteQuotes`].
impl std::fmt::Debug for KiteQuotesRead<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KiteQuotesRead").finish_non_exhaustive()
    }
}

impl QuoteSource for KiteQuotesRead<'_> {
    async fn quote(&self, symbol: &str) -> Result<QuoteSnapshot, SourceError> {
        let mut results = self.quotes.quotes(self.token, &[symbol]).await;
        results.pop().unwrap_or(Err(SourceError::Unavailable))
    }
}

/// Printable ASCII without `:`, which separates the exchange from the symbol.
fn is_symbol(symbol: &str) -> bool {
    (1..=MAX_SYMBOL_LEN).contains(&symbol.len())
        && symbol
            .bytes()
            .all(|b| (b.is_ascii_graphic() && b != b':') || b == b' ')
}

/// `None` without a price above zero, an exchange time that is not after `now`, and a last
/// trade at most `max_trade_gap` before that time.
fn snapshot(raw: &RawValue, now: DateTime<Tz>, max_trade_gap: TimeDelta) -> Option<QuoteSnapshot> {
    let wire: WireQuote = serde_json::from_str(raw.get()).ok()?;
    let at = ist_time(&wire.timestamp?)?;
    // A time in the future would give a negative age, which must never read as fresh.
    if at > now {
        return None;
    }
    let gap = at.signed_duration_since(ist_time(&wire.last_trade_time?)?);
    if gap < TimeDelta::zero() || gap > max_trade_gap {
        return None;
    }
    Some(QuoteSnapshot {
        last: price(wire.last_price.as_deref())?,
        lower_circuit: price(wire.lower_circuit_limit.as_deref()),
        upper_circuit: price(wire.upper_circuit_limit.as_deref()),
        bar_volume: None,
        at_ist_rfc3339: at.to_rfc3339(),
    })
}

/// Kite sends times in IST, without an offset.
fn ist_time(text: &str) -> Option<DateTime<Tz>> {
    let local = NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").ok()?;
    Kolkata.from_local_datetime(&local).single()
}

/// A price above zero, exactly as sent; anything else (`null`, text, 0) is unknown.
fn price(raw: Option<&RawValue>) -> Option<Decimal> {
    Decimal::from_str_exact(raw?.get())
        .ok()
        .filter(|p| *p > Decimal::ZERO)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
