//! `backtest`: one run over the listed symbols, stored as one `NotAssessed` record (F9E slices
//! 15b0 and 15b1). It checks the flags before it touches any file, takes the data-folder lock,
//! reads through a read-only store, runs each symbol with the scanner's regimes over the stored
//! market index and its own bars (slice 15b0b) and an entry policy that refuses every entry, and
//! prints totals, never a metric. The one insert is the last step, so an interrupted or failed
//! run leaves no row. It is not evidence.
//!
//! Flag values are checked against allow-lists and never echoed back.

mod regimes;

use std::path::Path;

use bazaar_backtest::engine::{EntryPolicy, EntryVerdict, RegimeProvider, RunOutput};
use bazaar_backtest::{BacktestError, Product, Trade};
use bazaar_core::backtest_run::{BacktestRunRecord, BacktestRunRepo, MAX_LABEL_LEN};
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::clock::Clock;
use bazaar_core::config::{
    self, ConfigError, REGIME_HISTORY_BARS_KEY, RiskConfig, StrategiesConfig,
};
use bazaar_core::disclaimer::DISCLAIMER;
use bazaar_core::instrument::Exchange;
use bazaar_core::ports::{CandleRange, CandleSource, InstrumentRepo, RepoError};
use bazaar_core::segment::InstrumentKind;
use bazaar_regime::{MARKET_INDEX_KEY, ParamsError, RegimeParams};
use bazaar_risk::sizing::Sized;
use bazaar_store::SqliteStore;
use bazaar_strategies::registry::factories;
use bazaar_strategies::{Signal, Strategy, build_one};
use chrono::NaiveDate;
use rust_decimal::Decimal;
use thiserror::Error;

pub use self::regimes::{CliRegimes, RegimesError};
use super::DB_FILE;
use crate::backtest::{
    AssembleError, AssembleRequest, Assembly, assemble, daily_window, symbol_allowed, trade_date,
};
use crate::data_lock::{self, DataDirLock, LockError};

/// The raw flag values, exactly as typed.
#[derive(Debug, Clone, Copy)]
pub struct BacktestArgs<'a> {
    /// `--strategy`: a strategy id.
    pub strategy: &'a str,
    /// `--from`: first day, `YYYY-MM-DD`.
    pub from: &'a str,
    /// `--to`: last day, `YYYY-MM-DD`.
    pub to: &'a str,
    /// `--symbols`: comma-separated NSE symbols.
    pub symbols: &'a str,
}

/// Why nothing was stored. The text names the flag, never the raw value typed; a symbol is
/// named only once it has passed the allow-list.
#[derive(Debug, Error)]
pub enum BacktestCmdError {
    /// `--strategy` failed its allow-list or names no usable `strategies.toml` table.
    #[error("--strategy: {0}")]
    Strategy(&'static str),
    /// `--symbols` failed its allow-list.
    #[error("--symbols: {0}")]
    Symbols(&'static str),
    /// The named symbol is not in the NSE instrument master.
    #[error("--symbols: {0} is not in the instrument master (NSE); import the instruments")]
    UnknownSymbol(String),
    /// `--from` is not a day, or is after `--to`.
    #[error("--from: {0}")]
    From(&'static str),
    /// `--to` is not a day.
    #[error("--to: {0}")]
    To(&'static str),
    /// No database file in `--data-dir`; nothing is created.
    #[error("--data-dir: no price store (database file) there; nothing was created")]
    NoStore,
    /// A store read failed; the label is the `RepoError` category only.
    #[error("store read failed ({0}); check --data-dir and that nothing else holds the store")]
    Store(&'static str),
    /// Another process (the server) holds the data folder, or it cannot be locked.
    #[error(transparent)]
    Locked(#[from] LockError),
    /// The run finished but its one write failed; the label is the `RepoError` category only.
    #[error("the run was not stored: store write failed ({0}); no row was added")]
    NotStored(&'static str),
    /// A stored bar is missing or unadjusted: the price fetch is the fix.
    #[error("{0}; run the price fetch first")]
    Data(AssembleError),
    /// No adjusted daily bar of the symbol in the range (none stored, or only unadjusted ones).
    #[error("{0}: no adjusted daily candles stored in the range; run the price fetch first")]
    NoBars(String),
    /// `strategies.toml` `[regime] market_index` is absent or not an index name (never echoed).
    #[error("strategies.toml [regime] market_index: {0}")]
    MarketIndex(&'static str),
    /// The bars of the market index (named by `market_index`) are missing or unadjusted.
    #[error("market index ([regime] market_index) {0}; run the price fetch first")]
    IndexBars(String),
    /// The regimes of a symbol's bars could not be built.
    #[error("regimes: {0}")]
    Regimes(#[from] RegimesError),
    /// The assembler or the run refused (config, range, snapshot); the text names the cause.
    #[error("{0}")]
    Run(AssembleError),
}

impl From<AssembleError> for BacktestCmdError {
    fn from(e: AssembleError) -> Self {
        match e {
            AssembleError::UnadjustedCandle { .. } | AssembleError::MissingTradingDay { .. } => {
                Self::Data(e)
            }
            // No snapshot at all: the symbol is not in the instrument master.
            AssembleError::Backtest(BacktestError::NoInstrumentSnapshot {
                symbol,
                first: None,
                ..
            }) => Self::UnknownSymbol(symbol),
            other => Self::Run(other),
        }
    }
}

/// A strategy id: 1 to `MAX_LABEL_LEN` characters of `a-z`, `0-9` and `_`.
pub(crate) fn check_strategy(s: &str) -> Result<&str, BacktestCmdError> {
    if s.len() > MAX_LABEL_LEN {
        return Err(BacktestCmdError::Strategy("too long"));
    }
    let ok = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
    if s.is_empty() || !s.chars().all(ok) {
        return Err(BacktestCmdError::Strategy(
            "must be a strategy id (a-z, 0-9, _)",
        ));
    }
    Ok(s)
}

/// Most symbols one `--symbols` list may hold (each one is a separate store read and run).
pub(crate) const MAX_SYMBOLS: usize = 100;

/// `--symbols` split on commas, each item trimmed of spaces and upper-cased, then held to the
/// request's allow-list ([`symbol_allowed`]); no empty item, no repeat, at most [`MAX_SYMBOLS`].
pub(crate) fn canonical_symbols(raw: &str) -> Result<Vec<String>, BacktestCmdError> {
    let mut out: Vec<String> = Vec::new();
    for item in raw.split(',') {
        if out.len() == MAX_SYMBOLS {
            return Err(BacktestCmdError::Symbols("too many symbols"));
        }
        let s = item.trim_matches(' ').to_ascii_uppercase();
        if !symbol_allowed(&s) {
            return Err(BacktestCmdError::Symbols(
                "each symbol is A-Z, 0-9, &, -, _ or an inner space, within the length cap",
            ));
        }
        if out.contains(&s) {
            return Err(BacktestCmdError::Symbols("a symbol is listed twice"));
        }
        out.push(s);
    }
    Ok(out)
}

/// A `YYYY-MM-DD` day, or `None`.
pub(crate) fn parse_day(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()
}

/// `--from` and `--to` as days, in order.
fn check_days(args: &BacktestArgs<'_>) -> Result<(NaiveDate, NaiveDate), BacktestCmdError> {
    let day = "must be a YYYY-MM-DD day";
    let from = parse_day(args.from).ok_or(BacktestCmdError::From(day))?;
    let to = parse_day(args.to).ok_or(BacktestCmdError::To(day))?;
    if from > to {
        return Err(BacktestCmdError::From("is after --to"));
    }
    Ok((from, to))
}

/// `[regime] market_index`: an index name as the request allow-list holds symbols to
/// ([`symbol_allowed`]); anything else is refused without echoing it. Never defaulted.
fn market_index(cfg: &StrategiesConfig) -> Result<String, BacktestCmdError> {
    let value = cfg.regime.as_ref().and_then(|t| t.get(MARKET_INDEX_KEY));
    match value.map(|v| v.as_str()) {
        None => Err(BacktestCmdError::MarketIndex(
            "missing; name the market index",
        )),
        Some(Some(s)) if symbol_allowed(s) => Ok(s.to_owned()),
        Some(_) => Err(BacktestCmdError::MarketIndex(
            "must be an index name (A-Z, 0-9, &, -, _ or an inner space, within the length cap)",
        )),
    }
}

/// The `[regime]` params as the scanner loads them; a parse error is named, never quoted.
fn regime_params(cfg: &StrategiesConfig) -> Result<RegimeParams, BacktestCmdError> {
    RegimeParams::from_config(cfg).map_err(|e| {
        let text = match e {
            ParamsError::Parse(_) => "strategies.toml: [regime] does not parse".to_owned(),
            other => format!("strategies.toml: {other}"),
        };
        AssembleError::Config(text).into()
    })
}

/// Fails closed: a partial run has no entry gate, so any entry that reached it is refused.
struct RefuseAllEntries;

impl EntryPolicy for RefuseAllEntries {
    fn decide(&mut self, _: &Signal, _: &Sized, _: Decimal) -> EntryVerdict {
        EntryVerdict::Reject("partial run: no entry gate".into())
    }
}

/// The given policy, noting whether it approved any entry.
struct NoteApprovals<'a>(&'a mut dyn EntryPolicy, bool);

impl EntryPolicy for NoteApprovals<'_> {
    fn observe(&mut self, closed: &[Trade]) {
        self.0.observe(closed);
    }

    fn decide(&mut self, signal: &Signal, sized: &Sized, equity: Decimal) -> EntryVerdict {
        let verdict = self.0.decide(signal, sized, equity);
        self.1 |= verdict == EntryVerdict::Approve;
        verdict
    }
}

/// The strategy `id` built from its own `[strategy.<id>]` table (enabled or not: a backtest may
/// try a strategy before it is turned on). Only ids in the factory list are built.
fn build_strategy(cfg: &StrategiesConfig, id: &str) -> Result<Box<dyn Strategy>, BacktestCmdError> {
    let factory = factories()
        .into_iter()
        .find(|f| f.id() == id)
        .ok_or(BacktestCmdError::Strategy("unknown strategy id"))?;
    if !cfg.strategy.contains_key(factory.id()) {
        return Err(BacktestCmdError::Strategy(
            "its strategies.toml table is missing",
        ));
    }
    build_one(cfg, factory)
        .map_err(|_| BacktestCmdError::Strategy("its strategies.toml table is invalid"))
}

/// The universe symbols the master lists as cash plus F&O. A failed read is an error, never "non-F&O".
async fn cash_fno_symbols(
    repo: &impl InstrumentRepo,
    universe: &[String],
) -> Result<Vec<String>, BacktestCmdError> {
    let mut out = Vec::new();
    for symbol in universe {
        match repo.is_cash_fno(symbol).await {
            Ok(true) => out.push(symbol.clone()),
            Ok(false) => {}
            Err(e) => return Err(BacktestCmdError::Store(e.safe_reason())),
        }
    }
    Ok(out)
}

/// The assembler refuses a symbol with no adjusted daily bar in `from..=to` without naming it:
/// name the first such symbol of `universe` (request order) so the owner knows what to fetch.
/// A read error is `Store(<category>)`; with no culprit found, `plain` is kept.
async fn probe_no_bars<C: CandleSource>(
    source: &C,
    universe: &[String],
    from: NaiveDate,
    to: NaiveDate,
    plain: AssembleError,
) -> BacktestCmdError {
    let (start, end) = match daily_window(from, to) {
        Ok(w) => w,
        Err(e) => return e.into(),
    };
    for s in universe {
        let range = CandleRange::new(s, Interval::Day, start, end, true);
        match source.read_candles(&range).await {
            // The same trade-date filter as the assembler: a bar outside the range is none.
            Ok(mut bars) => {
                bars.retain(|c| (from..=to).contains(&trade_date(c)));
                if bars.is_empty() {
                    return BacktestCmdError::NoBars(s.clone());
                }
            }
            Err(e) => return BacktestCmdError::Store(e.safe_reason()),
        }
    }
    plain.into()
}

/// A config file that failed to load, as the assembler's config refusal: the file name and a
/// category only, never the loader's text (it may hold a path or a config fragment).
fn config_error(e: &ConfigError) -> BacktestCmdError {
    let text = match e {
        ConfigError::Io { file, .. } => format!("{file}: cannot read the file"),
        ConfigError::Parse {
            file,
            line: Some(line),
            ..
        } => format!("{file}: not valid for its schema (line {line})"),
        ConfigError::Parse { file, .. } => format!("{file}: not valid for its schema"),
        ConfigError::Invalid { file, .. } => {
            format!("{file}: a value is out of range or inconsistent")
        }
    };
    AssembleError::Config(text).into()
}

/// Why a partial run shows no figures: an entry got through the policy it was given.
pub(crate) const ENTRY_LET_THROUGH: &str =
    "partial run: an entry was let through, so no figures are shown";

/// The run: the lines to print, the stored record's run id first. The store is read through a
/// read-only open and never created; the one write is the record, last. With every entry refused,
/// it shows only totals at today's charges; it is never evidence. The regimes are [`CliRegimes`]
/// over the stored bars of `[regime] market_index` and of each symbol; missing or unadjusted index
/// bars refuse the run (never an Unknown fallback). After the stored line come those of `report`
/// (slice 15b0d): the regimes line, the basis line with capital `paper_starting_cash_inr` and
/// product `Delivery`, per-symbol and summed totals, `verdict: not assessed` and the disclaimer.
/// With the stored regimes, `[regime] history_bars` stored bars before `--from` warm them up
/// (AC-112), and before the verdict each symbol gets its warm-up line (AC-111), plus a line for
/// any series short of that history.
///
/// # Errors
/// A [`BacktestCmdError`] naming the flag, symbol, file or config key to fix.
pub async fn backtest(
    config_dir: &Path,
    data_dir: &Path,
    args: BacktestArgs<'_>,
    clock: &(dyn Clock + Sync),
) -> Result<Vec<String>, BacktestCmdError> {
    let mut policy = RefuseAllEntries;
    partial_run(config_dir, data_dir, args, clock, None, &mut policy).await
}

/// [`backtest`] with its regime source (`given`: unit tests only, forced to `None` = the stored
/// regimes in every other build) and entry policy given. Fails closed: if the policy lets any entry
/// through, it is a `Run` error, never a figure or a stored row.
async fn partial_run(
    config_dir: &Path,
    data_dir: &Path,
    args: BacktestArgs<'_>,
    clock: &(dyn Clock + Sync),
    given: Option<&dyn RegimeProvider>,
    policy: &mut dyn EntryPolicy,
) -> Result<Vec<String>, BacktestCmdError> {
    // Release builds have one regime source, the stored one (RISK-349-1).
    #[cfg(not(test))]
    let given = given.and(None::<&dyn RegimeProvider>);
    let id = check_strategy(args.strategy)?;
    let universe = canonical_symbols(args.symbols)?;
    let (from, to) = check_days(&args)?;
    let strategies = config::load::<StrategiesConfig>(config_dir).map_err(|e| config_error(&e))?;
    let version = build_strategy(&strategies, id)?.meta().version;
    let index = market_index(&strategies)?;
    let params = regime_params(&strategies)?;
    let risk = config::load::<RiskConfig>(config_dir).map_err(|e| config_error(&e))?;
    let cash = risk.execution.paper_starting_cash_inr;
    let path = data_dir.join(DB_FILE);
    if !path.is_file() {
        return Err(BacktestCmdError::NoStore);
    }
    // Held from the first read to the insert, and refused before a long run, not after it.
    let lock = DataDirLock::acquire(data_dir)?;
    let store = SqliteStore::open_read_only(&path)
        .await
        .map_err(|e| BacktestCmdError::Store(e.safe_reason()))?;
    let req = AssembleRequest {
        exchange: Exchange::Nse,
        universe,
        interval: Interval::Day,
        from,
        to,
    };
    let mut assembly = match assemble(&req, config_dir, &store, &store, clock).await {
        Ok(a) => a,
        Err(plain @ AssembleError::InvalidRequest { field: "candles" }) => {
            return Err(probe_no_bars(&store, &req.universe, from, to, plain).await);
        }
        Err(e) => return Err(e.into()),
    };
    for symbol in cash_fno_symbols(&store, &req.universe).await? {
        if !assembly.set_kind(&symbol, InstrumentKind::CashFno) {
            return Err(BacktestCmdError::UnknownSymbol(symbol));
        }
    }
    let want = history_bars(&strategies)?;
    // AC-111/AC-112 lines, printed before the verdict
    let mut notes = Vec::new();
    let mut index_bars = Vec::new();
    if given.is_none() {
        index_bars = lookback((&assembly, from), &index, &store, want, &mut notes).await?;
        index_bars.extend(read_index(&assembly, &index, &store).await?);
    }
    // Every verdict passes through here: an approval that the engine later drops (stale, gapped
    // past its zone, lot changed) leaves no trade, but it still was let through.
    let mut policy = NoteApprovals(policy, false);
    let mut runs = Vec::with_capacity(req.universe.len());
    for symbol in &req.universe {
        let bars = assembly
            .bars(symbol)
            .ok_or(AssembleError::InvalidRequest { field: "symbol" })?;
        let stored;
        let regimes: &dyn RegimeProvider = if let Some(r) = given {
            r
        } else {
            let at = (&assembly, from);
            let mut series = lookback(at, symbol, &store, want, &mut notes).await?;
            let warm = series.len();
            series.extend_from_slice(bars);
            stored = CliRegimes::with_warm_up(&params, &index_bars, &series, warm)?;
            notes.extend(stored.warm_up(symbol, from, params.min_history_bars()));
            &stored
        };
        // A fresh strategy per symbol: no state carries from one symbol's bars to the next.
        let mut strategy = build_strategy(&strategies, id)?;
        let out = assembly.run(
            symbol,
            Product::Delivery,
            cash,
            strategy.as_mut(),
            regimes,
            &mut policy,
        )?;
        runs.push((symbol.clone(), out));
    }
    if policy.1 {
        return Err(entry_let_through());
    }
    let regimes = if given.is_some() {
        "regimes from the given source; every entry refused".to_owned()
    } else {
        format!(
            "regimes: market from {index}, stock from its bars; vol from ATR only \
             (no India VIX, no breadth); every entry refused"
        )
    };
    let mut lines = report(id, (from, to), cash, &regimes, &runs)?;
    let verdict = lines.iter().position(|l| l.starts_with("verdict:"));
    let at = verdict.unwrap_or(lines.len()); // before the verdict and the disclaimer
    lines.splice(at..at, notes);
    let table = strategies.strategy.get(id);
    let table = table.ok_or(AssembleError::InvalidRequest { field: "params" })?;
    let record = assembly.plain_record(id, version, table, cash, &runs, clock)?;
    let run = store_run(&lock, &path, &record).await?;
    // Fixed text: any approval, trade or lot skip was refused above, so a stored run has none.
    lines.insert(
        0,
        format!("stored run {run}: every entry refused, so no trades; not evidence"),
    );
    Ok(lines)
}

/// `[regime] history_bars`, checked at config load (AC-112); refused here only if absent.
fn history_bars(cfg: &StrategiesConfig) -> Result<usize, BacktestCmdError> {
    let value = cfg
        .regime
        .as_ref()
        .and_then(|t| t.get(REGIME_HISTORY_BARS_KEY));
    let text = "strategies.toml: [regime] history_bars must be a whole number".to_owned();
    value
        .and_then(toml::Value::as_integer)
        .and_then(|h| usize::try_from(h).ok())
        .ok_or_else(|| AssembleError::Config(text).into())
}

/// The warm-up bars of `name` before the run's `--from` (AC-112), with a `short of regime
/// history` line in `notes` when fewer than `want` are stored.
async fn lookback<C: CandleSource>(
    (assembly, from): (&Assembly, NaiveDate),
    name: &str,
    source: &C,
    want: usize,
    notes: &mut Vec<String>,
) -> Result<Vec<Candle>, BacktestCmdError> {
    let (bars, stop) = assembly.read_lookback(name, source, want).await?;
    if let Some(stop) = stop {
        let h = bars.len();
        notes.push(format!(
            "{name} short of regime history: {h} bars stored before {from}, {want} wanted; \
             stopped at {stop}"
        ));
    }
    Ok(bars)
}

/// The market index bars of the run's range, held to the same rules as a symbol's; any gap or
/// unadjusted bar refuses the run naming the index (never an Unknown fallback).
async fn read_index<C: CandleSource>(
    assembly: &Assembly,
    index: &str,
    source: &C,
) -> Result<Vec<Candle>, BacktestCmdError> {
    match assembly.read_series(index, source).await {
        Ok(bars) => Ok(bars),
        Err(AssembleError::InvalidRequest { field: "candles" }) => Err(
            BacktestCmdError::IndexBars(format!("{index}: no adjusted daily candles in the range")),
        ),
        Err(e @ AssembleError::Source { .. }) => Err(BacktestCmdError::Run(e)),
        Err(e) => Err(BacktestCmdError::IndexBars(e.to_string())),
    }
}

fn entry_let_through() -> BacktestCmdError {
    BacktestCmdError::Run(BacktestError::Invalid(ENTRY_LET_THROUGH.to_owned()).into())
}

/// Before charges, charges and after charges of `trades`, summed with overflow checks.
#[derive(Debug, Default, Clone, Copy)]
struct Totals {
    trades: usize,
    gross: Decimal,
    charges: Decimal,
    net: Decimal,
    skipped: u32,
}

impl Totals {
    /// The field-by-field sum; `None` when any field would overflow.
    fn add(self, other: Self) -> Option<Self> {
        Some(Self {
            trades: self.trades.checked_add(other.trades)?,
            gross: self.gross.checked_add(other.gross)?,
            charges: self.charges.checked_add(other.charges)?,
            net: self.net.checked_add(other.net)?,
            skipped: self.skipped.checked_add(other.skipped)?,
        })
    }

    fn of(out: &RunOutput) -> Option<Self> {
        let start = Self {
            skipped: out.skipped,
            ..Self::default()
        };
        out.trades.iter().try_fold(start, |t, trade| {
            t.add(Self {
                trades: 1,
                gross: trade.gross_pnl,
                charges: trade.charges.total()?,
                net: trade.net_pnl,
                skipped: 0,
            })
        })
    }

    fn line(&self, name: &str) -> String {
        format!(
            "{name}: trades {}, before charges {} INR, charges {} INR, after charges {} INR, \
             signals refused or skipped {}",
            self.trades, self.gross, self.charges, self.net, self.skipped
        )
    }
}

/// The printed result below the stored line: the regimes line, the range and basis, one line per
/// symbol and their sum, the verdict and the disclaimer. No metric is shown: none is assessed. Any
/// trade or lot-skipped entry in a run is [`ENTRY_LET_THROUGH`], never a figure (`partial_run`
/// also refuses any approval, filled or not).
fn report(
    id: &str,
    (from, to): (NaiveDate, NaiveDate),
    cash: Decimal,
    regimes: &str,
    runs: &[(String, RunOutput)],
) -> Result<Vec<String>, BacktestCmdError> {
    if runs
        .iter()
        .any(|(_, out)| !out.trades.is_empty() || !out.lot_skips.is_empty())
    {
        return Err(entry_let_through());
    }
    let mut lines = vec![
        regimes.to_owned(),
        format!("strategy {id}, data {from} to {to} (NSE, daily)"),
        format!(
            "basis: capital {cash} INR per symbol (risk.toml paper_starting_cash_inr), product \
             Delivery; approximate charges, today's rates; universe: current members"
        ),
    ];
    let all = runs
        .iter()
        .try_fold(Totals::default(), |all, (symbol, out)| {
            let t = Totals::of(out)?;
            lines.push(t.line(symbol));
            all.add(t)
        })
        .ok_or_else(totals_overflow)?;
    // One line for the closing-price method break (AC-123): shown, never hidden.
    let changes: Vec<String> = runs
        .iter()
        .flat_map(|(_, out)| &out.close_method_changes)
        .map(|c| format!("{} from {}", c.symbol, c.first_auction_date))
        .collect();
    if !changes.is_empty() {
        lines.push(format!(
            "warning: closing price method changes inside the range (closing auction starts; unverified placeholder date, O16): \
             {}; daily closes before and after are not directly comparable; uses the master's current kind",
            changes.join(", ")
        ));
    }
    // Each symbol ran alone on the full capital: the total is a sum of separate accounts.
    lines.push(all.line("all symbols (sum of separate per-symbol runs)"));
    lines.push("verdict: not assessed".to_owned());
    lines.push(DISCLAIMER.to_owned());
    Ok(lines)
}

/// Totals that would overflow: refused as a run error, never wrapped or panicked.
fn totals_overflow() -> BacktestCmdError {
    BacktestCmdError::Run(BacktestError::Overflow("partial-run totals").into())
}

/// The run's one write, and its last step (AC-21): any error or stop before it leaves no row.
async fn store_run(
    lock: &DataDirLock,
    path: &Path,
    record: &BacktestRunRecord,
) -> Result<i64, BacktestCmdError> {
    let failed = |e: RepoError| BacktestCmdError::NotStored(e.safe_reason());
    let store = data_lock::open_store_under(lock, path)
        .await
        .map_err(failed)?;
    let run = store.insert_run(record).await.map_err(failed)?;
    Ok(run.get())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "backtest/tests/partial.rs"]
mod partial_tests;
