//! Why a run was not assembled.

use bazaar_backtest::BacktestError;
use bazaar_core::calendar::CalendarError;
use bazaar_core::candle::Interval;
use bazaar_core::ports::RepoError;
use chrono::NaiveDate;
use thiserror::Error;

/// Which stored input failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// The candle store.
    Candles,
    /// The dated instrument snapshots.
    InstrumentHistory,
}

/// A refused or failed assembly. A symbol is named only after `assemble` has refused control
/// characters in it, so no message carries a raw control character from the caller.
#[derive(Debug, Error)]
pub enum AssembleError {
    /// Backtests are daily only.
    #[error("only daily backtests are supported, not {0:?}")]
    UnsupportedInterval(Interval),
    /// A request or run argument is empty, inverted or inconsistent.
    #[error("invalid backtest request: {field}")]
    InvalidRequest {
        /// The offending field.
        field: &'static str,
    },
    /// A trading day inside the range has no candle.
    #[error("{symbol}: no candle for trading day {date}")]
    MissingTradingDay {
        /// Trading symbol.
        symbol: String,
        /// First missing day.
        date: NaiveDate,
    },
    /// The store returned a bar dated on a day the market was closed.
    #[error("{symbol}: the candle of {date} is on a day the market was closed")]
    NonTradingDayBar {
        /// Trading symbol.
        symbol: String,
        /// The first such bar's date.
        date: NaiveDate,
    },
    /// The store returned an unadjusted bar.
    #[error("{symbol}: the candle of {date} is not adjusted for corporate actions")]
    UnadjustedCandle {
        /// Trading symbol.
        symbol: String,
        /// The bar's date.
        date: NaiveDate,
    },
    /// The calendar cannot answer for a date.
    #[error(transparent)]
    Calendar(#[from] CalendarError),
    /// Reading a store failed.
    #[error("reading {origin:?} for {symbol}: {cause}")]
    Source {
        /// Which store.
        origin: SourceKind,
        /// Trading symbol.
        symbol: String,
        /// The store's error.
        cause: RepoError,
    },
    /// The engine or instrument history refused.
    #[error(transparent)]
    Backtest(#[from] BacktestError),
    /// A config file could not be read or is invalid.
    #[error("config: {0}")]
    Config(String),
}
