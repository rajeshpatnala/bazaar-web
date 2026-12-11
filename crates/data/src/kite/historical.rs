//! Historical candles (F3): fetch Kite bars into a [`CandleSink`] and report what is missing.
//!
//! A bar that has not closed is never stored, and a bar that never arrived is reported as a gap,
//! never filled. Each chunk is one all-or-nothing write, so a failure keeps only the earlier
//! chunks. A rerun starts at the first bar the store does not hold. Errors and logs never carry
//! reply text, and the client caps the size of every reply (`kite.max_response_bytes`).
//!
//! Kite stamps a bar with its start; the store keys it by close time. An intraday bar closes at
//! start plus the interval, cut at the end of the normal session. A daily bar closes at the
//! calendar's close of the day, after any closing auction. The calendar says which bars should
//! exist, and a row that is not one of them refuses the whole reply. A day with a special
//! session (muhurat and the like, not a mock) is an error until special hours are turned into bars.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::iter::successors;

use bazaar_core::calendar::{CalendarError, MarketCalendar, Session};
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
    /// Rows left out because their bar was still forming.
    pub skipped_forming: u64,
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

/// Why a chunk failed.
#[derive(Debug, Error)]
pub enum ChunkCause {
    /// Holds no body or parser text, only a position or a status.
    #[error(transparent)]
    Kite(#[from] KiteError),
    /// Our own words, with at most a parsed time: reply text is never copied into an error.
    #[error("bad response: {0}")]
    BadResponse(Cow<'static, str>),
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
/// still missing. Chunk size is `span_days` for the interval; pacing, retries, the timeout and
/// the size cap of each call are the client's.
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
    // Read once: a bar that closes during the run may be half formed in a reply already sent.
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
    let (mut stored, mut skipped_forming) = (0, 0);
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
        let mut reply: Reply = client
            .get_json(&path, &[("from", &first), ("to", &last)], credentials)
            .await
            .map_err(|e| failed(e.into()))?;
        // A bar that opened while we waited for the reply is forming too, so look again.
        skipped_forming += drop_forming(&mut reply, &slots, now, clock.now_ist());
        let asked = slots
            .iter()
            .filter(|(start, close)| (from..=to).contains(&start.date_naive()) && **close <= now)
            .map(|(start, close)| (*start, *close))
            .collect();
        let bars = parse(reply, asked, request.interval, adjusted).map_err(failed)?;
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
    Ok(CandleReport {
        stored,
        skipped_forming,
        gaps,
    })
}

/// Remove and count the rows stamped inside a bar that had not closed at `now` but had opened by
/// `received`. A row for a bar further ahead stays, and `parse` refuses it.
fn drop_forming(
    reply: &mut Reply,
    slots: &Slots,
    now: DateTime<Tz>,
    received: DateTime<Tz>,
) -> u64 {
    let mut dropped = 0;
    reply.candles.retain(|row| {
        let forming = bar_time(&row.0).is_some_and(|at| {
            slots
                .range(..=at)
                .next_back()
                .is_some_and(|(start, close)| at < *close && *close > now && *start <= received)
        });
        dropped += u64::from(forming);
        !forming
    });
    dropped
}

fn bar_time(text: &str) -> Option<DateTime<Tz>> {
    DateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%z")
        .ok()
        .map(|t| t.with_timezone(&Kolkata))
}

fn midnight(date: NaiveDate) -> Result<DateTime<Tz>, CalendarError> {
    Kolkata
        .from_local_datetime(&date.and_time(NaiveTime::MIN))
        .single()
        .ok_or(CalendarError::InvalidLocalTime(date))
}

/// Is there a special session on `date` that trades? A mock session does not.
fn has_special_session(
    calendar: &MarketCalendar,
    segment: Segment,
    kind: InstrumentKind,
    date: NaiveDate,
) -> Result<bool, CalendarError> {
    let start = midnight(date)?.to_utc();
    for minute in 0..1440 {
        let at = start + TimeDelta::minutes(minute);
        if let Session::Special(name) = calendar.session_at(at, segment, kind)?
            && name != "mock"
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Every daily or normal-session bar from `request.from` to `last_day`. A trading day with no
/// normal session is an error, never a day with nothing to miss. So is a day with a special
/// session: the regular hours could stamp its bar closed before that session had begun.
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
        let window = if has_special_session(calendar, segment, kind, date)? {
            None
        } else {
            normal_window(calendar, segment, kind, date)?
        };
        let window = window.ok_or(CalendarError::NoSession {
            date,
            segment,
            kind,
        })?;
        let open = window.open.with_timezone(&Kolkata);
        let end = window.end.with_timezone(&Kolkata);
        match request.interval.minutes() {
            // Kite stamps a daily bar 00:00. Its closing price exists only after any auction.
            None => {
                let close = calendar.close_time(date, segment, kind)?;
                slots.insert(midnight(date)?, close.with_timezone(&Kolkata));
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

/// All rows or none. Each row must answer one of the `asked` bars, and only once. Candles come
/// back in the order sent, which is not checked.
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
            let start = bar_time(&time).ok_or_else(|| bad("unreadable bar time"))?;
            // Also the answer to a special session the calendar lacks: refused, never skipped.
            let closes_at = asked.remove(&start).ok_or_else(|| {
                ChunkCause::BadResponse(Cow::Owned(format!(
                    "the calendar expects no bar at {start} in this request, or it was sent twice"
                )))
            })?;
            let ohlc = [price(&open)?, price(&high)?, price(&low)?, price(&close)?];
            Candle::new(closes_at, interval, ohlc, volume, adjusted)
                .map_err(|_| bad("prices contradict each other"))
        })
        .collect()
}

const fn bad(rule: &'static str) -> ChunkCause {
    ChunkCause::BadResponse(Cow::Borrowed(rule))
}

fn price(raw: &RawValue) -> Result<Decimal, ChunkCause> {
    Decimal::from_str_exact(raw.get())
        .ok()
        .filter(|p| *p > Decimal::ZERO)
        .ok_or_else(|| bad("a price is not a positive number"))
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
#[path = "historical/tests/bar_list.rs"]
mod bar_list;
#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "historical/tests/fetch_guards.rs"]
mod fetch_guards;
#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "historical/tests/mock_day.rs"]
mod mock_day;
