//! Historical candles (F3): fetch Kite bars into a [`CandleSink`] and report what is missing.
//!
//! A bar that has not closed is never stored, and a bar that never arrived is reported as a gap,
//! never filled. Each chunk is one all-or-nothing write, so a failure keeps only the earlier
//! chunks. A rerun starts at the first bar the store does not hold. Errors and logs never carry
//! reply text, and the client caps the size of every reply (`kite.max_response_bytes`).
//!
//! Kite stamps a bar with its start; the store keys it by close time. An intraday bar closes at
//! start plus the interval, cut at the end of the normal session. A daily bar closes at the
//! calendar's close of the day (the normal session end; a closing-auction row never moves it). The calendar says which bars should
//! exist, and a row that is not one of them refuses the whole reply. A day whose only trading is a
//! special session (muhurat and the like, not a mock) takes its bars from that session's listed
//! hours; without hours, or beside regular trading, it is an error.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::iter::successors;

use bazaar_core::calendar::{CalendarError, MarketCalendar, Session};
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::clock::Clock;
use bazaar_core::config::{HistorySection, KiteSection};
use bazaar_core::ports::{CandleRange, CandleSink, CandleSource, RepoError};
use bazaar_core::segment::{InstrumentKind, Segment};
use chrono::{DateTime, Days, Months, NaiveDate, NaiveTime, TimeDelta, TimeZone, Utc};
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
    /// Rows left out because they are stamped inside the closing auction (F&O stock, intraday).
    pub skipped_auction: u64,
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
    /// Overlap check failed: the last stored bar differs from Kite's (a corporate action
    /// re-adjusted its history). Nothing was written; the series stays refused
    /// until it is replaced as a whole (a later slice).
    #[error(
        "overlap check refused: bar of {date} differs from Kite's now in its open, high, low or \
         close (stored close {stored_close}, Kite close {fetched_close}); the price basis changed"
    )]
    BasisMismatch {
        date: NaiveDate,
        stored_close: Decimal,
        fetched_close: Decimal,
    },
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

/// Everything one run shares across its calls.
struct Run<'a> {
    client: &'a KiteClient,
    credentials: KiteCredentials<'a>,
    calendar: &'a MarketCalendar,
    clock: &'a dyn Clock,
    request: &'a CandleRequest,
    slots: Slots,
    now: DateTime<Tz>,
    settle: i64,
    adjusted: bool,
}

/// Bars from one chunk and the rows left out: forming, closing-auction.
struct Chunk {
    bars: Vec<Candle>,
    forming: u64,
    auction: u64,
}

impl Run<'_> {
    fn settled(&self, close: DateTime<Tz>) -> bool {
        is_settled(close, self.settle, self.now)
    }

    /// One call for `from` to `to`, all rows or none (a failure writes nothing).
    async fn chunk(
        &self,
        from: NaiveDate,
        to: NaiveDate,
        only_days: bool,
    ) -> Result<Chunk, CandleFetchError> {
        let failed = |cause| CandleFetchError::Chunk { from, to, cause };
        let path = format!(
            "/instruments/historical/{}/{}",
            self.request.instrument_token,
            wire_name(self.request.interval)
        );
        let (first, last) = (format!("{from} 00:00:00"), format!("{to} 23:59:59"));
        let mut reply: Reply = self
            .client
            .get_json(&path, &[("from", &first), ("to", &last)], self.credentials)
            .await
            .map_err(|e| failed(e.into()))?;
        if only_days {
            // The overlap check needs one bar: rows of other days are not its business.
            reply.candles.retain(|row| {
                bar_time(&row.0).is_none_or(|at| (from..=to).contains(&at.date_naive()))
            });
        }
        // A bar that opened while we waited for the reply is forming too, so look again.
        let forming = drop_forming(
            &mut reply,
            &self.slots,
            (self.now, self.settle),
            self.clock.now_ist(),
        );
        let auction = drop_auction(&mut reply, self.calendar, self.request).map_err(failed)?;
        let asked = self
            .slots
            .iter()
            .filter(|(start, close)| {
                (from..=to).contains(&start.date_naive()) && self.settled(**close)
            })
            .map(|(start, close)| (*start, *close))
            .collect();
        let bars = parse(reply, asked, self.request.interval, self.adjusted).map_err(failed)?;
        Ok(Chunk {
            bars,
            forming,
            auction,
        })
    }

    /// Resume guard: the last stored bar, fetched again, must equal what is stored. A differing
    /// open, high, low or close means Kite re-adjusted its history (a corporate action), so new
    /// bars would sit on another price basis. One fetch; nothing is written or replaced.
    async fn overlap(&self, stored: &Candle) -> Result<(), CandleFetchError> {
        let date = stored.close_time().date_naive();
        // The stored bar may lie before the request's range: expect exactly that one day.
        let one_day = CandleRequest {
            from: date,
            to: date,
            ..self.request.clone()
        };
        let day = Run {
            request: &one_day,
            slots: slots(self.calendar, &one_day, date)?,
            ..*self
        };
        let fetched = day.chunk(date, date, true).await?;
        let fresh = fetched
            .bars
            .iter()
            .find(|c| c.close_time() == stored.close_time())
            .ok_or_else(|| CandleFetchError::Chunk {
                from: date,
                to: date,
                cause: bad("the last stored bar is missing from the overlap check"),
            })?;
        let same = (fresh.open(), fresh.high(), fresh.low(), fresh.close())
            == (stored.open(), stored.high(), stored.low(), stored.close());
        if same {
            Ok(())
        } else {
            Err(CandleFetchError::BasisMismatch {
                date,
                stored_close: stored.close(),
                fetched_close: fresh.close(),
            })
        }
    }

    /// Chunk size is `span_days` for the interval, so each call stays inside Kite's window.
    fn span(config: &KiteSection, interval: Interval) -> Days {
        Days::new(
            config
                .span_days
                .for_interval(interval)
                .saturating_sub(1)
                .into(),
        )
    }

    /// End date of the chunk that starts on `from`.
    fn chunk_end(from: NaiveDate, span: Days, last_day: NaiveDate) -> NaiveDate {
        from.checked_add_days(span)
            .map_or(last_day, |day| day.min(last_day))
    }
}

/// Fetch the closed bars of `request` that `store` lacks, oldest chunk first, and report what is
/// still missing. Chunk size is `span_days` for the interval; pacing, retries, the timeout and
/// the size cap of each call are the client's.
///
/// A run that resumes over stored bars first fetches the last one again: if it differs, the run
/// is refused with [`CandleFetchError::BasisMismatch`] and writes nothing. It never replaces
/// anything by itself.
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
    let run = start(client, config, credentials, calendar, clock, request)?;
    let last_day = request.to.min(run.now.date_naive());
    let range = CandleRange::new(
        &request.symbol,
        request.interval,
        // Read the whole stored series: the overlap bar may lie before `request.from`.
        midnight(NaiveDate::default())?,
        run.now,
        run.adjusted,
    );
    let stored = store.read_candles(&range).await?;
    // Newest stored bar on or before the request's end; with none (a backfill before every
    // stored bar) the oldest stored bar, so new bars never sit next to an old basis.
    let inside = stored
        .iter()
        .filter(|c| c.close_time().date_naive() <= request.to);
    let check = inside
        .max_by_key(|c| c.close_time())
        .or_else(|| stored.iter().min_by_key(|c| c.close_time()));
    if let Some(bar) = check {
        run.overlap(bar).await?;
    }
    let mut have: BTreeSet<_> = stored.iter().map(Candle::close_time).collect();

    let span = Run::span(config, request.interval);
    let mut next = run
        .slots
        .iter()
        .find(|(_, close)| run.settled(**close) && !have.contains(*close))
        .map(|(start, _)| start.date_naive());
    let (mut written, mut skipped_forming, mut skipped_auction) = (0, 0, 0);
    while let Some(from) = next.filter(|day| *day <= last_day) {
        let to = Run::chunk_end(from, span, last_day);
        let chunk = run.chunk(from, to, false).await?;
        skipped_forming += chunk.forming;
        skipped_auction += chunk.auction;
        if !chunk.bars.is_empty() {
            written += store
                .write_candles(&request.symbol, &chunk.bars)
                .await
                .map_err(|e| CandleFetchError::Chunk {
                    from,
                    to,
                    cause: e.into(),
                })?;
            have.extend(chunk.bars.iter().map(Candle::close_time));
        }
        next = to.succ_opt();
    }

    Ok(CandleReport {
        stored: written,
        skipped_forming,
        skipped_auction,
        gaps: gaps(&run, &have),
    })
}

/// Re-fetch the whole range of `request` and swap it into `store` in one step: the one way out of
/// a [`CandleFetchError::BasisMismatch`] (AC-516). Nothing is written until every chunk is in and
/// every closed bar of the range is present, so a failed, short or empty re-fetch leaves every
/// old row as it was. A series with stored bars outside the range is refused before any fetch.
/// Only this symbol, interval and adjusted flag inside the range change.
/// Nothing but this function calls `replace_candles`; the owner starts it by name.
///
/// # Errors
/// [`CandleFetchError`]: `Chunk` with `BadResponse` for an empty or short re-fetch or a bad bar,
/// `Kite` for a failed call, `Store` for a failed swap.
pub async fn replace_series<S: CandleSource + CandleSink>(
    client: &KiteClient,
    config: &KiteSection,
    credentials: KiteCredentials<'_>,
    calendar: &MarketCalendar,
    clock: &dyn Clock,
    store: &S,
    request: &CandleRequest,
) -> Result<CandleReport, CandleFetchError> {
    let run = start(client, config, credentials, calendar, clock, request)?;
    let last_day = request.to.min(run.now.date_naive());
    let whole = |cause| CandleFetchError::Chunk {
        from: request.from,
        to: request.to,
        cause,
    };
    // A swap of part of a series would leave old-basis bars next to new ones: refuse, no fetch.
    let all = CandleRange::new(
        &request.symbol,
        request.interval,
        midnight(NaiveDate::default())?,
        run.now,
        run.adjusted,
    );
    let outside = store
        .read_candles(&all)
        .await
        .map_err(|e| whole(e.into()))?
        .iter()
        .any(|c| !(request.from..=request.to).contains(&c.close_time().date_naive()));
    if outside {
        return Err(whole(bad(
            "stored bars of this series lie outside the range: replace must cover the whole series",
        )));
    }
    let span = Run::span(config, request.interval);
    let (mut bars, mut skipped_forming, mut skipped_auction) = (Vec::new(), 0, 0);
    let mut next = Some(request.from);
    while let Some(from) = next.filter(|day| *day <= last_day) {
        let to = Run::chunk_end(from, span, last_day);
        let chunk = run.chunk(from, to, false).await?;
        skipped_forming += chunk.forming;
        skipped_auction += chunk.auction;
        bars.extend(chunk.bars);
        next = to.succ_opt();
    }
    if bars.is_empty() {
        return Err(whole(bad("the re-fetch returned no closed bars")));
    }
    let have: BTreeSet<_> = bars.iter().map(Candle::close_time).collect();
    let gaps = gaps(&run, &have);
    if !gaps.is_empty() {
        return Err(whole(bad(
            "the re-fetch is missing closed bars of the range",
        )));
    }
    let end = request
        .to
        .succ_opt()
        .ok_or(CalendarError::OutOfRange(request.to))?;
    let range = CandleRange::new(
        &request.symbol,
        request.interval,
        midnight(request.from)?,
        midnight(end)? - TimeDelta::seconds(1),
        run.adjusted,
    );
    let stored = store
        .replace_candles(&range, &bars)
        .await
        .map_err(|e| whole(e.into()))?;
    Ok(CandleReport {
        stored,
        skipped_forming,
        skipped_auction,
        gaps,
    })
}

fn start<'a>(
    client: &'a KiteClient,
    config: &KiteSection,
    credentials: KiteCredentials<'a>,
    calendar: &'a MarketCalendar,
    clock: &'a dyn Clock,
    request: &'a CandleRequest,
) -> Result<Run<'a>, CandleFetchError> {
    if request.from > request.to {
        return Err(CandleFetchError::InvalidRange);
    }
    // Both ends must lie in calendar years the calendar covers: never clipped to them.
    for date in [request.from, request.to] {
        calendar.is_trading_day(date, request.segment)?;
    }
    // Read once: a bar that closes during the run may be half formed in a reply already sent.
    let now = clock.now_ist();
    let last_day = request.to.min(now.date_naive());
    Ok(Run {
        client,
        credentials,
        calendar,
        clock,
        request,
        slots: slots(calendar, request, last_day)?,
        now,
        settle: i64::from(config.bar_settle_secs.for_interval(request.interval)),
        adjusted: config.historical_adjusted,
    })
}

/// Runs of settled bars of the range that are not in `have`, oldest first.
fn gaps(run: &Run<'_>, have: &BTreeSet<DateTime<Tz>>) -> Vec<CandleGap> {
    let due: Vec<_> = run
        .slots
        .values()
        .copied()
        .filter(|close| run.settled(*close))
        .collect();
    due.split(|close| have.contains(close))
        .filter_map(|run| {
            Some(CandleGap {
                from: *run.first()?,
                to: *run.last()?,
            })
        })
        .collect()
}

/// A bar is final once `settle` seconds have passed since its close. Overflow means never.
fn is_settled(close: DateTime<Tz>, settle: i64, now: DateTime<Tz>) -> bool {
    TimeDelta::try_seconds(settle)
        .and_then(|d| close.checked_add_signed(d))
        .is_some_and(|t| t <= now)
}

/// Remove and count the rows stamped inside a bar that was not settled at `now` (the clock and
/// settle seconds) but had opened by `received`. A row for a bar further ahead stays, and `parse`
/// refuses it.
fn drop_forming(
    reply: &mut Reply,
    slots: &Slots,
    (now, settle): (DateTime<Tz>, i64),
    received: DateTime<Tz>,
) -> u64 {
    let mut dropped = 0;
    reply.candles.retain(|row| {
        let forming = bar_time(&row.0).is_some_and(|at| {
            slots
                .range(..=at)
                .next_back()
                .is_some_and(|(start, close)| {
                    at < *close && !is_settled(*close, settle, now) && *start <= received
                })
        });
        dropped += u64::from(forming);
        !forming
    });
    dropped
}

/// Remove and count intraday rows of an F&O stock stamped inside the closing auction, whose
/// window the calendar gives for that date. Each stamp may appear once: a repeat refuses the
/// chunk. Any other unexpected row stays for `parse` to refuse.
fn drop_auction(
    reply: &mut Reply,
    calendar: &MarketCalendar,
    request: &CandleRequest,
) -> Result<u64, ChunkCause> {
    if request.interval.minutes().is_none() || request.kind != InstrumentKind::CashFno {
        return Ok(0);
    }
    let (mut seen, mut repeated) = (BTreeSet::new(), false);
    let mut dropped = 0;
    reply.candles.retain(|row| {
        let stamp = bar_time(&row.0).filter(|at| {
            calendar
                .session_at(at.with_timezone(&Utc), request.segment, request.kind)
                .is_ok_and(|s| s == Session::ClosingAuction)
        });
        let in_auction = stamp.is_some();
        if let Some(at) = stamp {
            repeated |= !seen.insert(at);
        }
        dropped += u64::from(in_auction);
        !in_auction
    });
    if repeated {
        return Err(bad("the same closing-auction bar was sent twice"));
    }
    Ok(dropped)
}

/// First day of a default backfill: `today` less the configured years for the interval, or the
/// day before in a shorter month (29 February). Not a market fact; the years are in `[history]`.
#[must_use]
pub fn default_from(interval: Interval, history: &HistorySection, today: NaiveDate) -> NaiveDate {
    let years = match interval {
        Interval::Day => history.daily_years,
        _ => history.min15_years,
    };
    years
        .checked_mul(12)
        .and_then(|months| today.checked_sub_months(Months::new(months)))
        .unwrap_or(NaiveDate::MIN)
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

/// Every daily or in-session bar from `request.from` to `last_day`: of the normal session, or of
/// a special session that is the day's only trading. A trading day with neither is an error,
/// never a day with nothing to miss.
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
        let special = calendar.special_window(date, segment, kind)?;
        let (open, end) = if let Some(hours) = special {
            hours
        } else {
            let window = normal_window(calendar, segment, kind, date)?;
            let window = window.ok_or(CalendarError::NoSession {
                date,
                segment,
                kind,
            })?;
            (window.open, window.end)
        };
        let (open, end) = (open.with_timezone(&Kolkata), end.with_timezone(&Kolkata));
        match request.interval.minutes() {
            // Kite stamps a daily bar 00:00. Stamped at the normal-session end, never the auction row's.
            None => {
                // `close_time` would also count regular hours, which a special day does not run.
                let close = match special {
                    Some(_) => end,
                    None => calendar
                        .close_time(date, segment, kind)?
                        .with_timezone(&Kolkata),
                };
                slots.insert(midnight(date)?, close);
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
