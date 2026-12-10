//! Historical candles (F3): fetch Kite bars into a [`CandleSink`] and report what is missing.
//!
//! Kite stamps a bar with its start; the store keys it by close time: start plus the interval, cut
//! at the end of the normal session (a daily bar closes at that end). The calendar says which bars
//! should exist. A row that is not one of them refuses its whole chunk, a bar still forming is
//! dropped, and a bar that never arrived is reported as a gap, never filled. Each chunk is one
//! all-or-nothing write, so a failure keeps only the earlier chunks. A rerun starts at the first
//! bar the store does not hold.

use std::collections::{BTreeMap, BTreeSet};
use std::iter::successors;

use bazaar_core::calendar::{CalendarError, MarketCalendar};
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::clock::Clock;
use bazaar_core::config::KiteSection;
use bazaar_core::ports::{CandleRange, CandleSink, CandleSource, RepoError};
use bazaar_core::segment::{InstrumentKind, Segment};
use chrono::{DateTime, Days, NaiveDate, NaiveTime, TimeDelta, TimeZone};
use chrono_tz::Asia::Kolkata;
use chrono_tz::Tz;
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::value::RawValue;
use thiserror::Error;

use super::{KiteClient, KiteCredentials, KiteError};
use crate::bars::normal_window;

/// What to fetch. Token, symbol, segment and kind come from the instrument master.
#[derive(Debug, Clone)]
pub struct CandleRequest {
    pub instrument_token: u64,
    /// The symbol the bars are stored under; nothing in the reply can change it.
    pub symbol: String,
    pub interval: Interval,
    pub segment: Segment,
    pub kind: InstrumentKind,
    /// First and last IST date, both included.
    pub from: NaiveDate,
    pub to: NaiveDate,
}

/// A run of bars that should exist and are not stored: close times of the first and last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandleGap {
    pub from: DateTime<Tz>,
    pub to: DateTime<Tz>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandleReport {
    /// Rows this run wrote.
    pub stored: u64,
    /// Oldest first. Empty means every closed bar of the range is stored.
    pub gaps: Vec<CandleGap>,
}

#[derive(Debug, Error)]
pub enum CandleFetchError {
    #[error("candle range starts after it ends")]
    InvalidRange,
    #[error("calendar cannot say which bars should exist: {0}")]
    Calendar(#[from] CalendarError),
    /// Nothing was fetched.
    #[error("stored candles could not be read: {0}")]
    Resume(#[from] RepoError),
    /// This chunk wrote nothing; earlier chunks stay.
    #[error("candle fetch failed for {from} to {to}: {cause}")]
    Chunk {
        from: NaiveDate,
        to: NaiveDate,
        cause: ChunkCause,
    },
}

#[derive(Debug, Error)]
pub enum ChunkCause {
    #[error(transparent)]
    Kite(#[from] KiteError),
    /// A fixed description: reply text is never copied into an error.
    #[error("bad response: {0}")]
    BadResponse(&'static str),
    #[error(transparent)]
    Store(#[from] RepoError),
}

/// `[time, open, high, low, close, volume]`. Prices stay as text so they never pass through `f64`.
type Row = (
    String,
    Box<RawValue>,
    Box<RawValue>,
    Box<RawValue>,
    Box<RawValue>,
    u64,
);

#[derive(Deserialize)]
struct Reply {
    candles: Vec<Row>,
}

/// Bar start (as Kite stamps it) to close time.
type Slots = BTreeMap<DateTime<Tz>, DateTime<Tz>>;

/// Fetch the closed bars of `request` that `store` lacks, oldest chunk first, and report what is
/// still missing. Chunk size is `span_days` for the interval; pacing, retries and the timeout of
/// each call are the client's.
///
/// # Errors
/// [`CandleFetchError`]. The first failed chunk stops the run.
pub async fn fetch_candles<S: CandleSource + CandleSink>(
    client: &KiteClient,
    config: &KiteSection,
    credentials: KiteCredentials<'_>,
    calendar: &MarketCalendar,
    clock: &dyn Clock,
    store: &S,
    request: &CandleRequest,
) -> Result<CandleReport, CandleFetchError> {
    if request.from > request.to {
        return Err(CandleFetchError::InvalidRange);
    }
    // Read once, before any call: a bar that closes during the run may be half formed in a reply.
    let now = clock.now_ist();
    let last_day = request.to.min(now.date_naive());
    let slots = slots(calendar, request, last_day)?;
    let adjusted = config.historical_adjusted;
    let range = CandleRange::new(
        &request.symbol,
        request.interval,
        midnight(request.from)?,
        now,
        adjusted,
    );
    let mut have: BTreeSet<_> = store
        .read_candles(&range)
        .await?
        .iter()
        .map(Candle::close_time)
        .collect();

    let span = config.span_days.for_interval(request.interval);
    let span = Days::new(span.saturating_sub(1).into());
    let mut next = slots
        .iter()
        .find(|(_, close)| **close <= now && !have.contains(*close))
        .map(|(start, _)| start.date_naive());
    let mut stored = 0;
    while let Some(from) = next.filter(|day| *day <= last_day) {
        let to = from
            .checked_add_days(span)
            .map_or(last_day, |day| day.min(last_day));
        let failed = |cause| CandleFetchError::Chunk { from, to, cause };
        let path = format!(
            "/instruments/historical/{}/{}",
            request.instrument_token,
            wire_name(request.interval)
        );
        let (first, last) = (format!("{from} 00:00:00"), format!("{to} 23:59:59"));
        let reply: Reply = client
            .get_json(&path, &[("from", &first), ("to", &last)], credentials)
            .await
            .map_err(|e| failed(e.into()))?;
        let asked = slots
            .iter()
            .filter(|(start, _)| (from..=to).contains(&start.date_naive()))
            .map(|(start, close)| (*start, *close))
            .collect();
        let mut bars = parse(reply, asked, request.interval, adjusted).map_err(failed)?;
        bars.retain(|bar| bar.close_time() <= now);
        if !bars.is_empty() {
            stored += store
                .write_candles(&request.symbol, &bars)
                .await
                .map_err(|e| failed(e.into()))?;
            have.extend(bars.iter().map(Candle::close_time));
        }
        next = to.succ_opt();
    }

    let due: Vec<_> = slots.into_values().filter(|close| *close <= now).collect();
    let gaps = due
        .split(|close| have.contains(close))
        .filter_map(|run| {
            Some(CandleGap {
                from: *run.first()?,
                to: *run.last()?,
            })
        })
        .collect();
    Ok(CandleReport { stored, gaps })
}

fn midnight(date: NaiveDate) -> Result<DateTime<Tz>, CalendarError> {
    Kolkata
        .from_local_datetime(&date.and_time(NaiveTime::MIN))
        .single()
        .ok_or(CalendarError::InvalidLocalTime(date))
}

/// Every bar of the normal sessions from `request.from` to `last_day`. A trading day with no
/// normal session is an error, never a day with nothing to miss.
fn slots(
    calendar: &MarketCalendar,
    request: &CandleRequest,
    last_day: NaiveDate,
) -> Result<Slots, CalendarError> {
    let (segment, kind) = (request.segment, request.kind);
    let mut slots = Slots::new();
    for date in request.from.iter_days().take_while(|d| *d <= last_day) {
        if !calendar.is_trading_day(date, segment)? {
            continue;
        }
        let window =
            normal_window(calendar, segment, kind, date)?.ok_or(CalendarError::NoSession {
                date,
                segment,
                kind,
            })?;
        let open = window.open.with_timezone(&Kolkata);
        let end = window.end.with_timezone(&Kolkata);
        match request.interval.minutes() {
            // Kite stamps a daily bar 00:00.
            None => {
                slots.insert(midnight(date)?, end);
            }
            Some(minutes) => {
                let step = TimeDelta::minutes(minutes.into());
                slots.extend(
                    successors(Some(open), |t| Some(*t + step))
                        .take_while(|t| *t < end)
                        .map(|t| (t, end.min(t + step))),
                );
            }
        }
    }
    Ok(slots)
}

/// All rows or none. Each row must answer one of the `asked` bars, and only once.
fn parse(
    reply: Reply,
    mut asked: Slots,
    interval: Interval,
    adjusted: bool,
) -> Result<Vec<Candle>, ChunkCause> {
    reply
        .candles
        .into_iter()
        .map(|(time, open, high, low, close, volume)| {
            let start = DateTime::parse_from_str(&time, "%Y-%m-%dT%H:%M:%S%z")
                .map_err(|_| ChunkCause::BadResponse("unreadable bar time"))?;
            let closes_at =
                asked
                    .remove(&start.with_timezone(&Kolkata))
                    .ok_or(ChunkCause::BadResponse(
                        "a bar that was not asked for, or sent twice",
                    ))?;
            let ohlc = [price(&open)?, price(&high)?, price(&low)?, price(&close)?];
            Candle::new(closes_at, interval, ohlc, volume, adjusted)
                .map_err(|_| ChunkCause::BadResponse("prices contradict each other"))
        })
        .collect()
}

fn price(raw: &RawValue) -> Result<Decimal, ChunkCause> {
    Decimal::from_str_exact(raw.get())
        .ok()
        .filter(|p| *p > Decimal::ZERO)
        .ok_or(ChunkCause::BadResponse("a price is not a positive number"))
}

/// Kite's name for the interval in the URL path.
const fn wire_name(interval: Interval) -> &'static str {
    match interval {
        Interval::Min1 => "minute",
        Interval::Min3 => "3minute",
        Interval::Min5 => "5minute",
        Interval::Min10 => "10minute",
        Interval::Min15 => "15minute",
        Interval::Min30 => "30minute",
        Interval::Min60 => "60minute",
        Interval::Day => "day",
    }
}

#[cfg(test)]
#[path = "historical/tests/acceptance.rs"]
mod acceptance;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "historical/tests/refusals.rs"]
mod refusals;
