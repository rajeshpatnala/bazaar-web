//! Historical candles (F3): which bars should exist, and what Kite's reply must look like.
//!
//! Kite stamps a bar with its start; the store keys it by close time. An intraday bar closes at
//! start plus the interval, cut at the end of the normal session. A daily bar closes at the
//! calendar's close of the day, after any closing auction. The calendar says which bars should
//! exist, and a row that is not one of them refuses the whole reply. A day with a special
//! session (muhurat and the like, not a mock) is an error until special hours are turned into bars.
//! Nothing here fetches or stores: the loop that does has not been added yet.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::iter::successors;

use bazaar_core::calendar::{CalendarError, MarketCalendar, Session};
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::segment::{InstrumentKind, Segment};
use chrono::{DateTime, NaiveDate, NaiveTime, TimeDelta, TimeZone};
use chrono_tz::Asia::Kolkata;
use chrono_tz::Tz;
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::value::RawValue;
use thiserror::Error;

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

/// Why a reply was refused.
#[derive(Debug, Error)]
pub enum ChunkCause {
    /// Our own words, with at most a parsed time: reply text is never copied into an error.
    #[error("bad response: {0}")]
    BadResponse(Cow<'static, str>),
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
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "its caller, the fetch loop, is the next change")
)]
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
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "its caller, the fetch loop, is the next change")
)]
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
                .map_err(|_| bad("unreadable bar time"))?
                .with_timezone(&Kolkata);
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
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "its caller, the fetch loop, is the next change")
)]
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
#[path = "historical/tests/bar_list.rs"]
mod bar_list;
#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "historical/tests/mock_day.rs"]
mod mock_day;
