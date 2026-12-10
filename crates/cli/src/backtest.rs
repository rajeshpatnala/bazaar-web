//! Run assembler, input side (F9E slice 15a1, BZ-105a): [`assemble`] reads one backtest's adjusted
//! daily candles (one on every trading day) and its instrument snapshots strictly in or before the
//! range, never widened. Any failure fails the whole run; nothing is written.

mod error;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use bazaar_backtest::{BacktestError, InstrumentHistory};
use bazaar_core::calendar::MarketCalendar;
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::clock::Clock;
use bazaar_core::config::{self, CalendarConfig};
use bazaar_core::instrument::Exchange;
use bazaar_core::ports::{CandleRange, CandleSource, InstrumentHistoryRepo, RepoError};
use bazaar_core::segment::Segment;
use chrono::{DateTime, NaiveDate, NaiveTime, TimeZone};
use chrono_tz::{Asia::Kolkata, Tz};

pub use error::{AssembleError, SourceKind};

/// The inputs of a run. It deliberately holds nothing a verdict later rests on.
#[derive(Debug, Clone)]
pub struct AssembleRequest {
    /// NSE or BSE.
    pub exchange: Exchange,
    /// Trading symbols, each once.
    pub universe: Vec<String>,
    /// Must be daily.
    pub interval: Interval,
    /// First day of the run (IST), inclusive.
    pub from: NaiveDate,
    /// Last day of the run (IST), inclusive.
    pub to: NaiveDate,
}

/// Checked inputs, ready to run. Built only by [`assemble`].
#[derive(Debug)]
pub struct Assembly {
    symbols: BTreeMap<String, (Vec<Candle>, InstrumentHistory)>,
}

impl Assembly {
    /// The bars the run sees for `symbol`.
    #[must_use]
    pub fn bars(&self, symbol: &str) -> Option<&[Candle]> {
        self.symbols.get(symbol).map(|s| s.0.as_slice())
    }

    /// The dated lot and tick the run uses for `symbol`.
    #[must_use]
    pub fn history(&self, symbol: &str) -> Option<&InstrumentHistory> {
        self.symbols.get(symbol).map(|s| &s.1)
    }
}

fn check_request(req: &AssembleRequest) -> Result<BTreeSet<&str>, AssembleError> {
    let invalid = |field| AssembleError::InvalidRequest { field };
    if req.interval != Interval::Day {
        return Err(AssembleError::UnsupportedInterval(req.interval));
    }
    if req.from > req.to {
        return Err(invalid("from"));
    }
    // Cash-equity exchanges only.
    if !matches!(req.exchange, Exchange::Nse | Exchange::Bse) {
        return Err(invalid("exchange"));
    }
    let mut universe = BTreeSet::new();
    for s in &req.universe {
        // A comma would make the joined universe label ambiguous.
        let bad = s.trim().is_empty() || s.chars().any(|c| c.is_control() || c == ',');
        if bad || !universe.insert(s.as_str()) {
            return Err(invalid("universe"));
        }
    }
    if universe.is_empty() {
        return Err(invalid("universe"));
    }
    Ok(universe)
}

fn ist(day: NaiveDate, at: NaiveTime, field: &'static str) -> Result<DateTime<Tz>, AssembleError> {
    Kolkata
        .from_local_datetime(&day.and_time(at))
        .single()
        .ok_or(AssembleError::InvalidRequest { field })
}

fn trade_date(c: &Candle) -> NaiveDate {
    c.close_time().with_timezone(&Kolkata).date_naive()
}

/// Adjusted daily bars of `symbol`, one on every trading day of the range and none outside it.
async fn read_bars<C: CandleSource>(
    req: &AssembleRequest,
    symbol: &str,
    calendar: &MarketCalendar,
    source: &C,
) -> Result<Vec<Candle>, AssembleError> {
    let failed = |cause| AssembleError::Source {
        origin: SourceKind::Candles,
        symbol: symbol.to_owned(),
        cause,
    };
    let end =
        NaiveTime::from_hms_opt(23, 59, 59).ok_or(AssembleError::InvalidRequest { field: "to" })?;
    let range = CandleRange::new(
        symbol,
        Interval::Day,
        ist(req.from, NaiveTime::MIN, "from")?,
        ist(req.to, end, "to")?,
        true,
    );
    let mut bars = source.read_candles(&range).await.map_err(failed)?;
    // The source is not trusted with the range: nothing after `to` may reach the run.
    bars.retain(|c| (req.from..=req.to).contains(&trade_date(c)));
    if bars.is_empty() {
        return Err(AssembleError::InvalidRequest { field: "candles" });
    }
    let mut days = BTreeSet::new();
    let mut previous = None;
    for c in &bars {
        let day = trade_date(c);
        if c.interval() != Interval::Day {
            return Err(AssembleError::UnsupportedInterval(c.interval()));
        }
        if !c.adjusted() {
            return Err(AssembleError::UnadjustedCandle {
                symbol: symbol.to_owned(),
                date: day,
            });
        }
        // Two bars on one day, or out of order, is a broken store.
        if previous.is_some_and(|p| p >= day) {
            return Err(failed(RepoError::Corrupt));
        }
        if !calendar.is_trading_day(day, Segment::Equity)? {
            return Err(AssembleError::NonTradingDayBar {
                symbol: symbol.to_owned(),
                date: day,
            });
        }
        previous = Some(day);
        days.insert(day);
    }
    for day in req.from.iter_days().take_while(|d| *d <= req.to) {
        if calendar.is_trading_day(day, Segment::Equity)? && !days.contains(&day) {
            return Err(AssembleError::MissingTradingDay {
                symbol: symbol.to_owned(),
                date: day,
            });
        }
    }
    Ok(bars)
}

/// The history the run reads for `symbol`: the row in force on `from` plus the rows dated inside
/// the range, built through `InstrumentHistory::new`. A row after `to` is dropped even when the
/// repo returns it; a bar dated before the first row refuses the run (no widening).
async fn read_history<H: InstrumentHistoryRepo>(
    req: &AssembleRequest,
    symbol: &str,
    first_bar: NaiveDate,
    repo: &H,
) -> Result<InstrumentHistory, AssembleError> {
    let mut rows = repo
        .snapshots_between(&req.exchange, symbol, req.from, req.to)
        .await
        .map_err(|cause| AssembleError::Source {
            origin: SourceKind::InstrumentHistory,
            symbol: symbol.to_owned(),
            cause,
        })?;
    rows.retain(|r| r.fetched_on <= req.to);
    if rows.is_empty() {
        return Err(BacktestError::NoInstrumentSnapshot {
            symbol: symbol.to_owned(),
            on: req.from,
            first: None,
        }
        .into());
    }
    let history = InstrumentHistory::new(rows)?;
    history.as_of(first_bar)?;
    Ok(history)
}

/// Read and check the stored data one run needs. The clock is part of the agreed signature and
/// is not read here.
///
/// # Errors
/// A typed [`AssembleError`] naming what was refused; no partial result.
pub async fn assemble<C: CandleSource, H: InstrumentHistoryRepo>(
    req: &AssembleRequest,
    config_dir: &Path,
    candles: &C,
    instruments: &H,
    _clock: &(dyn Clock + Sync),
) -> Result<Assembly, AssembleError> {
    let universe = check_request(req)?;
    let config = config::load::<CalendarConfig>(config_dir)
        .map_err(|e| AssembleError::Config(e.to_string()))?;
    let calendar = MarketCalendar::from_config(&config);
    let mut symbols = BTreeMap::new();
    for name in universe {
        let bars = read_bars(req, name, &calendar, candles).await?;
        let first_bar = bars.first().map_or(req.from, trade_date);
        let history = read_history(req, name, first_bar, instruments).await?;
        symbols.insert(name.to_owned(), (bars, history));
    }
    Ok(Assembly { symbols })
}
