//! `backtest` helpers (F9E slices 15b0a and 15b0c): the flag checks the print-only command of
//! slice 15b0 runs before it touches any file, and its run helpers (strategy from its table,
//! the no-bars probe, the partial-run policies). Not wired into `main.rs` yet, hence `dead_code`.
//!
//! Flag values are checked against allow-lists and never echoed back.
#![expect(
    dead_code,
    reason = "inert until the backtest command is wired in slice 15b0"
)]

use bazaar_backtest::engine::{EntryPolicy, EntryVerdict, RegimeProvider};
use bazaar_core::backtest_run::MAX_LABEL_LEN;
use bazaar_core::calendar::MarketCalendar;
use bazaar_core::candle::Interval;
use bazaar_core::config::StrategiesConfig;
use bazaar_core::dataview::DataView;
use bazaar_core::instrument::Instrument;
use bazaar_core::ports::{CandleRange, CandleSource};
use bazaar_risk::sizing::Sized;
use bazaar_strategies::registry::factories;
use bazaar_strategies::{
    BuildInput, PortfolioView, Signal, Strategy, StrategyConfig, StrategyContext, params_hash,
};
use chrono::{NaiveDate, NaiveTime, TimeZone};
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;
use thiserror::Error;

use crate::backtest::{AssembleError, symbol_allowed};

/// The first line of every successful run.
pub(crate) const PARTIAL_BANNER: &str = "PARTIAL RUN - not stored, not evidence";

/// The raw flag values, exactly as typed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BacktestArgs<'a> {
    pub(crate) strategy: &'a str,
    pub(crate) from: &'a str,
    pub(crate) to: &'a str,
    pub(crate) symbols: &'a str,
}

/// Why nothing ran. The text names the flag, never the raw value typed; a symbol is named only
/// once it has passed the allow-list.
#[derive(Debug, Error)]
pub(crate) enum BacktestCmdError {
    #[error("--strategy: {0}")]
    Strategy(&'static str),
    #[error("--symbols: {0}")]
    Symbols(&'static str),
    /// A symbol is not in the NSE instrument master.
    #[error("--symbols: a symbol is not in the instrument master (NSE); import the instruments")]
    UnknownSymbol,
    #[error("--from: {0}")]
    From(&'static str),
    #[error("--to: {0}")]
    To(&'static str),
    /// No database file in `--data-dir`; nothing is created.
    #[error("--data-dir: no price store (database file) there; nothing was created")]
    NoStore,
    /// A store read failed; the label is the `RepoError` category only.
    #[error("store read failed ({0}); check --data-dir and that nothing else holds the store")]
    Store(&'static str),
    /// A stored bar is missing or unadjusted: the price fetch is the fix.
    #[error("{0}; run the price fetch first")]
    Data(AssembleError),
    /// No adjusted daily bar of the symbol in the range (none stored, or only unadjusted ones).
    #[error("{0}: no adjusted daily candles stored in the range; run the price fetch first")]
    NoBars(String),
    #[error("{0}")]
    Run(AssembleError),
}

impl From<AssembleError> for BacktestCmdError {
    fn from(e: AssembleError) -> Self {
        match e {
            AssembleError::UnadjustedCandle { .. } | AssembleError::MissingTradingDay { .. } => {
                Self::Data(e)
            }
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

/// `--symbols` split on commas, each item trimmed of spaces and upper-cased, then held to the
/// request's allow-list ([`symbol_allowed`]); no empty item, no repeat.
pub(crate) fn canonical_symbols(raw: &str) -> Result<Vec<String>, BacktestCmdError> {
    let mut out: Vec<String> = Vec::new();
    for item in raw.split(',') {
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

/// The placeholder regime source until slice 15b0b: no bar gets a context, so no entry is
/// evaluated (the engine skips a bar without one).
struct UnknownRegimes;

impl RegimeProvider for UnknownRegimes {
    fn context<'a>(
        &'a self,
        _: &DataView<'_>,
        _: &'a Instrument,
        _: &'a PortfolioView,
        _: &'a MarketCalendar,
    ) -> Option<StrategyContext<'a>> {
        None
    }
}

/// Fails closed: a partial run has no entry gate, so any entry that reached it is refused.
struct RefuseAllEntries;

impl EntryPolicy for RefuseAllEntries {
    fn decide(&mut self, _: &Signal, _: &Sized, _: Decimal) -> EntryVerdict {
        EntryVerdict::Reject("partial run: no entry gate".into())
    }
}

/// The strategy `id` built from its own `[strategy.<id>]` table (enabled or not: a backtest may
/// try a strategy before it is turned on). Only ids in the factory list are built.
fn build_strategy(cfg: &StrategiesConfig, id: &str) -> Result<Box<dyn Strategy>, BacktestCmdError> {
    let factory = factories()
        .into_iter()
        .find(|f| f.id() == id)
        .ok_or(BacktestCmdError::Strategy("unknown strategy id"))?;
    let table = cfg
        .strategy
        .get(factory.id())
        .ok_or(BacktestCmdError::Strategy(
            "its strategies.toml table is missing",
        ))?;
    let bad = |_| BacktestCmdError::Strategy("its strategies.toml table is invalid");
    let config = StrategyConfig::from_table(factory.id(), table).map_err(bad)?;
    let input = BuildInput {
        params: &config.params,
        params_hash: params_hash(factory.id(), table).map_err(bad)?,
        config: &config,
    };
    factory.build(&input).map_err(bad)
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
    let ist = |d: NaiveDate, t: NaiveTime| Kolkata.from_local_datetime(&d.and_time(t)).single();
    let end = NaiveTime::from_hms_opt(23, 59, 59);
    let (Some(start), Some(end)) = (ist(from, NaiveTime::MIN), end.and_then(|e| ist(to, e))) else {
        return plain.into();
    };
    for s in universe {
        let range = CandleRange::new(s, Interval::Day, start, end, true);
        match source.read_candles(&range).await {
            Ok(bars) if bars.is_empty() => return BacktestCmdError::NoBars(s.clone()),
            Ok(_) => {}
            Err(e) => return BacktestCmdError::Store(e.safe_reason()),
        }
    }
    plain.into()
}

/// A config file that failed to load, as the assembler's config refusal.
fn config_error(e: impl std::fmt::Display) -> BacktestCmdError {
    AssembleError::Config(e.to_string()).into()
}

#[cfg(test)]
mod tests;
