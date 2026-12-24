//! Run assembler, input side (F9E slices 15a1 and 15a2, BZ-105a): [`assemble`] reads one
//! backtest's adjusted daily candles (one on every trading day) and its instrument snapshots.
//! Every snapshot row returned must be the requested symbol on the requested exchange, and every
//! row the run reads must be cash equity (segment equal to the exchange code, verbatim).
//! Dates before the first snapshot use the earliest one (owner's P3 = Q139): the assembler
//! re-dates that row to the run's start and the run's instrument basis is `Approximate`;
//! `InstrumentHistory::as_of` stays strict. Any failure fails the whole run; nothing is written.
//! [`Assembly::run`] runs the engine on one symbol with the limits of `risk.toml` (G16 included)
//! and today's charge rates (`LatestForAll`, labelled approximate; owner's O2 = B).
//! [`Assembly::plain_record`] (slice 15a4) turns the runs into the run record;
//! [`Assembly::walk_forward`] (slice 15a) runs a walk-forward into an unassessed draft.

mod error;
mod params;
mod record;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use bazaar_backtest::engine::{EntryPolicy, RegimeProvider, RunOutput, RunSpec};
use bazaar_backtest::provenance::hash_hex;
use bazaar_backtest::walkforward::pooled::PooledWalkForwardResult as PooledResult;
use bazaar_backtest::{
    BacktestConfig, BacktestError, CostModel, HistoryPolicy, InstrumentHistory, Product,
};
use bazaar_core::backtest_run::{
    BacktestRunInput, ChargesRange, CostBasis, FoldRow, InstrumentBasis, InstrumentRow, Pooled,
    RunKind, UniverseSource,
};
use bazaar_core::calendar::MarketCalendar;
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::clock::Clock;
use bazaar_core::config::{self, CalendarConfig, ChargeExchange, ChargesConfig, WatchlistsConfig};
use bazaar_core::instrument::{Exchange, InstrumentType};
use bazaar_core::ports::{
    CandleRange, CandleSource, InstrumentHistoryRepo, InstrumentSnapshot, RepoError,
};
use bazaar_core::segment::{InstrumentKind, Segment};
use bazaar_risk::config::{Baseline, EffectiveLimits, GateConfig};
use bazaar_strategies::Strategy;
use chrono::{DateTime, NaiveDate, NaiveTime, TimeZone};
use chrono_tz::{Asia::Kolkata, Tz};
use rust_decimal::Decimal;

pub use error::{AssembleError, ParamRule, SourceKind};
pub use params::{params_sha256, params_text};
pub use record::{Assembled, SealError, WalkForwardAssembled, WindowRun, seal};

/// End of the read that looks for the earliest snapshot after the range. A four-digit year, so
/// its text form still compares as a date in the store (`NaiveDate::MAX` would not).
const LAST_SNAPSHOT_DAY: (i32, u32, u32) = (9999, 12, 31);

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
    /// Bars dated after `to` never reach here ([`read_bars`]), so no run sees them (AC-16).
    symbols: BTreeMap<String, Inputs>,
    calendar: MarketCalendar,
    config: BacktestConfig,
    charges: ChargesConfig,
    exchange: ChargeExchange,
    /// `risk.toml` itself: every walk-forward window's gate must hold an equal config (RISK-417-1).
    gate: GateConfig,
    /// From `risk.toml`, no baseline: the G16 per-order cap holds in every run (AC-17).
    limits: EffectiveLimits,
    /// The requested range, inclusive: the record's data range.
    from: NaiveDate,
    to: NaiveDate,
    /// SHA-256 of the very `charges.toml` and `backtest.toml` bytes parsed above, taken once at
    /// load: the record never re-reads a path.
    charges_sha256: String,
    backtest_sha256: String,
    /// The configured list these stocks are, until [`Assembly::set_universe`]: none means ad hoc.
    universe_spec: Option<UniverseSpec>,
}

/// A configured watchlist, resolved: its name and its symbols. Only [`UniverseSpec::load`]
/// builds one, and it reads `watchlists.toml` itself from the config directory (never a caller's
/// struct), so a record cannot name a list that is not configured (QUAN-396-1, RISK-396-2,
/// RISK-396-9). Its basis is always current members (AC-64).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UniverseSpec {
    name: String,
    symbols: Vec<String>,
}

impl UniverseSpec {
    /// The list called `name` in the `watchlists.toml` of `config_dir`, or `None` when that file
    /// cannot be loaded or holds no list by that name.
    #[must_use]
    pub fn load(config_dir: &Path, name: &str) -> Option<Self> {
        let lists = config::load::<WatchlistsConfig>(config_dir).ok()?;
        lists
            .watchlist
            .iter()
            .find(|w| w.name == name)
            .map(|w| Self {
                name: w.name.clone(),
                symbols: w.symbols.clone(),
            })
    }
}

#[derive(Debug)]
struct Inputs {
    bars: Vec<Candle>,
    history: InstrumentHistory,
    /// The stored date of the earliest row, when it was re-dated to the run's start.
    widened_from: Option<NaiveDate>,
    /// The master's current kind; `CashNonFno` until [`Assembly::set_kind`].
    kind: InstrumentKind,
}

impl Assembly {
    /// Say that these stocks are the resolved config list. A record refuses (`universe`) unless
    /// the assembled stocks are exactly the list's. An assembly starts ad hoc, which can never
    /// pass evidence.
    pub fn set_universe(&mut self, spec: UniverseSpec) {
        self.universe_spec = Some(spec);
    }

    /// Record the master's current kind of `symbol` (AC-123); false if it was not assembled.
    pub fn set_kind(&mut self, symbol: &str, kind: InstrumentKind) -> bool {
        self.symbols
            .get_mut(symbol)
            .map(|s| s.kind = kind)
            .is_some()
    }

    /// The bars the run sees for `symbol`.
    #[must_use]
    pub fn bars(&self, symbol: &str) -> Option<&[Candle]> {
        self.symbols.get(symbol).map(|s| s.bars.as_slice())
    }

    /// The dated lot and tick the run uses for `symbol`.
    #[must_use]
    pub fn history(&self, symbol: &str) -> Option<&InstrumentHistory> {
        self.symbols.get(symbol).map(|s| &s.history)
    }

    /// `Approximate` when any symbol's history was widened, else `AsOf`: paper only (P3),
    /// enforced by slice 17a3 (AC-83). Set only here, from what [`assemble`] did.
    #[must_use]
    pub fn instrument_basis(&self) -> InstrumentBasis {
        if self.symbols.values().any(|s| s.widened_from.is_some()) {
            InstrumentBasis::Approximate
        } else {
            InstrumentBasis::AsOf
        }
    }

    /// The real stored date of the snapshot that stands in for the dates before it, or `None`
    /// when `symbol` was not widened (or is not in the run).
    #[must_use]
    pub fn widened_from(&self, symbol: &str) -> Option<NaiveDate> {
        self.symbols.get(symbol).and_then(|s| s.widened_from)
    }

    /// Daily bars of another series (the market index) over the assembled range, held to the
    /// run's own bar rules (adjusted, every trading day, in range), with the same errors.
    pub(crate) async fn read_series<C: CandleSource>(
        &self,
        symbol: &str,
        source: &C,
    ) -> Result<Vec<Candle>, AssembleError> {
        let req = AssembleRequest {
            exchange: Exchange::Nse,
            universe: Vec::new(),
            interval: Interval::Day,
            from: self.from,
            to: self.to,
        };
        read_bars(&req, symbol, &self.calendar, source).await
    }

    /// Up to `n` stored daily bars of `symbol` before `from`, as regime warm-up only (AC-112): one
    /// on each of the `n` trading days before `from`, oldest first, kept back to the first missing,
    /// unadjusted or doubled day, named with the bars when fewer than `n` are kept. Nothing on or
    /// after `from` is read. The walk back stops where the calendar does (also named).
    pub(crate) async fn read_lookback<C: CandleSource>(
        &self,
        symbol: &str,
        source: &C,
        n: usize,
    ) -> Result<(Vec<Candle>, Option<String>), AssembleError> {
        let mut days = Vec::new(); // newest first
        let mut d = self.from;
        let mut stop = None;
        while days.len() < n {
            let Ok(p) = self.calendar.prev_trading_day(d, Segment::Equity) else {
                stop = Some(format!("the start of the calendar ({d})"));
                break;
            };
            days.push(p);
            d = p;
        }
        let (Some(&first), Some(&last)) = (days.last(), days.first()) else {
            return Ok((Vec::new(), stop));
        };
        let (start, end) = (daily_window(first, first)?.0, daily_window(last, last)?.1);
        let range = CandleRange::new(symbol, Interval::Day, start, end, true);
        let bars = source
            .read_candles(&range)
            .await
            .map_err(|cause| AssembleError::Source {
                origin: SourceKind::Candles,
                symbol: symbol.to_owned(),
                cause,
            })?;
        let mut by_day: BTreeMap<NaiveDate, Vec<Candle>> = BTreeMap::new();
        for c in bars.into_iter().filter(|c| c.interval() == Interval::Day) {
            by_day.entry(trade_date(&c)).or_default().push(c);
        }
        let mut out = Vec::new();
        for day in &days {
            let why = match by_day.remove(day).as_deref() {
                Some([one]) if one.adjusted() => {
                    out.push(one.clone());
                    continue;
                }
                None | Some([]) => "missing",
                Some([_]) => "unadjusted",
                Some(_) => "doubled",
            };
            stop = Some(format!("{why} day {day}"));
            break;
        }
        out.reverse();
        Ok((out, stop))
    }

    /// One plain engine run of `symbol` over the assembled range: its bars and dated history,
    /// `risk.toml` limits and today's charge rates for every date. This is the plain, ungated run:
    /// its output is always recorded as `NotAssessed`, never as evidence (that is `walk_forward_gated`).
    ///
    /// # Errors
    /// `InvalidRequest { field: "symbol" }` for a symbol that was not assembled, or
    /// `{ field: "capital" }` for a capital of zero or less (nothing runs); the engine's own
    /// errors unchanged as `Backtest`.
    pub fn run(
        &self,
        symbol: &str,
        product: Product,
        capital: Decimal,
        strategy: &mut dyn Strategy,
        regimes: &dyn RegimeProvider,
        policy: &mut dyn EntryPolicy,
    ) -> Result<RunOutput, AssembleError> {
        let inputs = self
            .symbols
            .get(symbol)
            .ok_or(AssembleError::InvalidRequest { field: "symbol" })?;
        if capital <= Decimal::ZERO {
            return Err(AssembleError::InvalidRequest { field: "capital" });
        }
        let spec = RunSpec {
            bars: &inputs.bars,
            history: &inputs.history,
            calendar: &self.calendar,
            config: &self.config,
            cost: self.cost_model(),
            limits: &self.limits,
            product,
            capital,
            slippage_multiplier: Decimal::ONE,
            warmup: 0,
            kind: inputs.kind,
        };
        Ok(bazaar_backtest::engine::run(
            &spec, strategy, regimes, policy,
        )?)
    }

    /// The one cost model of every run and of the record: today's rates for every date (O2 = B).
    fn cost_model(&self) -> CostModel<'_> {
        CostModel::new(&self.charges, HistoryPolicy::LatestForAll, self.exchange)
    }
}

fn config_error(file: &str, e: impl std::fmt::Display) -> AssembleError {
    AssembleError::Config(format!("{file}: {e}"))
}

/// `dir/<file>` read as every config load reads it (core `config::read_text`) and the SHA-256 of
/// those bytes, so the hash in the record is of exactly the text that is parsed.
fn read_hashed(dir: &Path, file: &'static str) -> Result<(String, String), AssembleError> {
    let text = config::read_text(dir, file).map_err(|e| AssembleError::Config(e.to_string()))?;
    let sha = hash_hex(text.as_bytes());
    Ok((text, sha))
}

/// The limits a run sizes with: `risk.toml` as written, no baseline. Read through the capped
/// config read, so a FIFO in its place is refused, not waited on (SEC-338-1).
fn read_limits(config_dir: &Path) -> Result<(GateConfig, EffectiveLimits), AssembleError> {
    let file = "risk.toml";
    let text =
        config::read_text(config_dir, file).map_err(|e| AssembleError::Config(e.to_string()))?;
    let gate = GateConfig::from_toml_str(&text).map_err(|e| config_error(file, e))?;
    let limits = gate.effective(&Baseline::none());
    Ok((gate, limits))
}

/// Longest trading symbol a request accepts (AC-82).
pub const MAX_SYMBOL_LEN: usize = 32;

/// A symbol as `check_request` accepts it (AC-82, AC-86): 1 to [`MAX_SYMBOL_LEN`] characters,
/// each an ASCII upper-case letter, a digit, `&`, `-`, `_` or a space, and not padded. A comma
/// would make the joined universe label ambiguous; anything else could spoof the terminal.
#[must_use]
pub fn symbol_allowed(s: &str) -> bool {
    let ok = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || "&-_ ".contains(c);
    (1..=MAX_SYMBOL_LEN).contains(&s.len()) && s.trim() == s && s.chars().all(ok)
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
        if !symbol_allowed(s) || !universe.insert(s.as_str()) {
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

pub(crate) fn trade_date(c: &Candle) -> NaiveDate {
    c.close_time().with_timezone(&Kolkata).date_naive()
}

/// The IST read window of the daily bars of `from..=to`: start of `from` to the last second of `to`.
pub(crate) fn daily_window(
    from: NaiveDate,
    to: NaiveDate,
) -> Result<(DateTime<Tz>, DateTime<Tz>), AssembleError> {
    let end =
        NaiveTime::from_hms_opt(23, 59, 59).ok_or(AssembleError::InvalidRequest { field: "to" })?;
    Ok((ist(from, NaiveTime::MIN, "from")?, ist(to, end, "to")?))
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
    let (start, end) = daily_window(req.from, req.to)?;
    let range = CandleRange::new(symbol, Interval::Day, start, end, true);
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

/// Every row the repo returned is the requested instrument (AC-81), also a row dropped later.
fn check_identity(
    req: &AssembleRequest,
    symbol: &str,
    rows: &[InstrumentSnapshot],
) -> Result<(), AssembleError> {
    let foreign = rows
        .iter()
        .find(|r| r.instrument.tradingsymbol != symbol || r.instrument.exchange != req.exchange);
    foreign.map_or(Ok(()), |r| {
        Err(AssembleError::SnapshotForOtherInstrument {
            symbol: symbol.to_owned(),
            on: r.fetched_on,
        })
    })
}

/// Every row the run reads is cash equity: type `EQ` and segment equal to the requested
/// exchange's code, compared verbatim (a Kite index row is type `EQ`, segment `INDICES`).
fn check_cash_equity(
    req: &AssembleRequest,
    symbol: &str,
    rows: &[InstrumentSnapshot],
) -> Result<(), AssembleError> {
    let bad = rows.iter().find(|r| {
        r.instrument.instrument_type != InstrumentType::Equity
            || r.instrument.segment != req.exchange.as_str()
    });
    bad.map_or(Ok(()), |r| {
        Err(AssembleError::NonEquity {
            symbol: symbol.to_owned(),
            on: r.fetched_on,
            instrument_type: r.instrument.instrument_type.clone(),
            segment: r.instrument.segment.clone(),
        })
    })
}

/// The rows the run reads for `symbol`: the row in force on `from` plus the rows dated inside
/// the range; when there is none, only the earliest later row. Checked before any history is
/// built.
async fn read_rows<H: InstrumentHistoryRepo>(
    req: &AssembleRequest,
    symbol: &str,
    repo: &H,
) -> Result<Vec<InstrumentSnapshot>, AssembleError> {
    let failed = |cause| AssembleError::Source {
        origin: SourceKind::InstrumentHistory,
        symbol: symbol.to_owned(),
        cause,
    };
    let mut rows = repo
        .snapshots_between(&req.exchange, symbol, req.from, req.to)
        .await
        .map_err(failed)?;
    check_identity(req, symbol, &rows)?;
    if rows.is_empty() {
        let (y, m, d) = LAST_SNAPSHOT_DAY;
        let last = NaiveDate::from_ymd_opt(y, m, d)
            .ok_or(AssembleError::InvalidRequest { field: "to" })?;
        rows = repo
            .snapshots_between(&req.exchange, symbol, req.to, last)
            .await
            .map_err(failed)?;
        check_identity(req, symbol, &rows)?;
    }
    rows.sort_by_key(|r| r.fetched_on);
    // Rows after `to` are dropped, except the earliest when nothing earlier exists.
    let keep = rows.iter().take_while(|r| r.fetched_on <= req.to).count();
    rows.truncate(keep.max(1));
    if rows.is_empty() {
        return Err(BacktestError::NoInstrumentSnapshot {
            symbol: symbol.to_owned(),
            on: req.from,
            first: None,
        }
        .into());
    }
    check_cash_equity(req, symbol, &rows)?;
    Ok(rows)
}

/// The history the run reads for `symbol`, built through `InstrumentHistory::new`. When the
/// earliest row is dated after `first_bar` it is re-dated to `from` (P3 = Q139) and its stored
/// date is returned; the constructor checks run on the stored dates first, so a refusal names
/// the real date.
async fn read_history<H: InstrumentHistoryRepo>(
    req: &AssembleRequest,
    symbol: &str,
    first_bar: NaiveDate,
    repo: &H,
) -> Result<(InstrumentHistory, Option<NaiveDate>), AssembleError> {
    let mut rows = read_rows(req, symbol, repo).await?;
    let stored = InstrumentHistory::new(rows.clone())?;
    let earliest = rows.first_mut().filter(|r| r.fetched_on > first_bar);
    let (history, widened_from) = match earliest {
        Some(row) => {
            let real = row.fetched_on;
            row.fetched_on = req.from;
            (InstrumentHistory::new(rows)?, Some(real))
        }
        None => (stored, None),
    };
    history.as_of(first_bar)?;
    Ok((history, widened_from))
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
    let (text, charges_sha256) = read_hashed(config_dir, "charges.toml")?;
    let charges =
        config::parse_str::<ChargesConfig>(&text).map_err(|e| config_error("charges.toml", e))?;
    let (text, backtest_sha256) = read_hashed(config_dir, "backtest.toml")?;
    let backtest =
        BacktestConfig::parse_str(&text).map_err(|e| config_error("backtest.toml", e))?;
    let (gate, limits) = read_limits(config_dir)?;
    let exchange = match req.exchange {
        Exchange::Nse => ChargeExchange::Nse,
        Exchange::Bse => ChargeExchange::Bse,
        _ => return Err(AssembleError::InvalidRequest { field: "exchange" }),
    };
    let mut symbols = BTreeMap::new();
    for name in universe {
        let bars = read_bars(req, name, &calendar, candles).await?;
        let first_bar = bars.first().map_or(req.from, trade_date);
        let (history, widened_from) = read_history(req, name, first_bar, instruments).await?;
        let inputs = Inputs {
            bars,
            history,
            widened_from,
            kind: InstrumentKind::CashNonFno,
        };
        symbols.insert(name.to_owned(), inputs);
    }
    Ok(Assembly {
        symbols,
        calendar,
        config: backtest,
        charges,
        exchange,
        gate,
        limits,
        from: req.from,
        to: req.to,
        charges_sha256,
        backtest_sha256,
        universe_spec: None,
    })
}

/// An unassessed walk-forward: every figure of the run record except a verdict and a creation
/// time, read-only. Only [`Assembly::walk_forward`] builds one; only [`seal`] turns it into a
/// record, after its own assessment (AC-90, AC-117): its fields are private, no method hands the
/// input out and none takes `&mut self`. `config` is the one parsed from the hashed
/// `backtest.toml` at walk time; the seal judges with it, never with a caller's.
#[derive(Debug)]
pub struct WalkForwardDraft {
    input: BacktestRunInput,
    result: PooledResult,
    stress_expectancy_r: Option<Decimal>,
    config: BacktestConfig,
}

impl WalkForwardDraft {
    /// The walk-forward result the verdict is built from (AC-118).
    #[must_use]
    pub const fn pooled_result(&self) -> &PooledResult {
        &self.result
    }
    /// Pooled expectancy in R of the stress pass's OOS trades at the config multiplier (AC-118);
    /// `None` when no stress trade has an R multiple.
    #[must_use]
    pub const fn stress_expectancy_r(&self) -> Option<Decimal> {
        self.stress_expectancy_r
    }
    /// Canonical text of the strategy table (AC-89).
    #[must_use]
    pub fn params_text(&self) -> &str {
        &self.input.params_text
    }
    /// SHA-256 of the params text: the live `Signal.params_hash` (AC-95).
    #[must_use]
    pub fn params_sha256(&self) -> &str {
        &self.input.params_sha256
    }
    /// Run kind (always `WalkForward`).
    #[must_use]
    pub const fn kind(&self) -> RunKind {
        self.input.kind
    }
    /// First data date.
    #[must_use]
    pub const fn data_from(&self) -> NaiveDate {
        self.input.data_from
    }
    /// Last data date.
    #[must_use]
    pub const fn data_to(&self) -> NaiveDate {
        self.input.data_to
    }
    /// Universe label (the one symbol).
    #[must_use]
    pub fn universe(&self) -> &str {
        &self.input.universe
    }
    /// Where the stock list came from: a configured list or ad hoc.
    #[must_use]
    pub const fn universe_source(&self) -> &UniverseSource {
        &self.input.universe_source
    }
    /// Charge-rate basis.
    #[must_use]
    pub const fn cost_basis(&self) -> CostBasis {
        self.input.cost_basis
    }
    /// Lot/tick basis.
    #[must_use]
    pub const fn instrument_basis(&self) -> InstrumentBasis {
        self.input.instrument_basis
    }
    /// SHA-256 of `charges.toml`.
    #[must_use]
    pub fn charges_config_sha256(&self) -> &str {
        &self.input.charges_config_sha256
    }
    /// SHA-256 of `backtest.toml`.
    #[must_use]
    pub fn backtest_config_sha256(&self) -> &str {
        &self.input.backtest_config_sha256
    }
    /// Charges range used.
    #[must_use]
    pub const fn charges(&self) -> ChargesRange {
        self.input.charges
    }
    /// Distinct parameter sets tried.
    #[must_use]
    pub const fn trials(&self) -> u32 {
        self.input.trials
    }
    /// One row per out-of-sample run, fold numbers kept.
    #[must_use]
    pub fn folds(&self) -> &[FoldRow] {
        &self.input.folds
    }
    /// Pooled out-of-sample figures.
    #[must_use]
    pub const fn pooled(&self) -> &Pooled {
        &self.input.pooled
    }
    /// One row for the walked stock, from its out-of-sample trades.
    #[must_use]
    pub fn instrument_rows(&self) -> &[InstrumentRow] {
        &self.input.instrument_rows
    }
}
