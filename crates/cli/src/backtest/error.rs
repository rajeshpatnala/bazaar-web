//! Why a run was not assembled.

use bazaar_backtest::BacktestError;
use bazaar_core::backtest_run::RunRecordError;
use bazaar_core::calendar::CalendarError;
use bazaar_core::candle::Interval;
use bazaar_core::instrument::InstrumentType;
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

/// Why a parameter pair was refused for the canonical params text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamRule {
    /// The key or value holds `,`, `;` or `=`.
    Separator,
    /// The key or value holds whitespace or a control character.
    Whitespace,
    /// The key is empty.
    EmptyKey,
    /// The key appears twice in one set.
    DuplicateKey,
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
    /// A snapshot row the run reads is not cash equity on the requested exchange. The stored
    /// type and segment are shown escaped (`Debug`), so no stored control character is printed.
    #[error(
        "{symbol}: the instrument snapshot of {on} is not cash equity ({instrument_type:?}, segment {segment:?})"
    )]
    NonEquity {
        /// Trading symbol, as requested.
        symbol: String,
        /// The stored snapshot date.
        on: NaiveDate,
        /// Its instrument type.
        instrument_type: InstrumentType,
        /// Its segment, as stored.
        segment: String,
    },
    /// The repo returned a row for another symbol or exchange. Only the requested symbol is
    /// named, never the foreign row's text.
    #[error("{symbol}: the instrument snapshot of {on} belongs to another instrument")]
    SnapshotForOtherInstrument {
        /// Trading symbol, as requested.
        symbol: String,
        /// The stored date of the foreign row.
        on: NaiveDate,
    },
    /// A strategy parameter cannot be written into the canonical text. The key is shown escaped
    /// (`Debug`), so no control character from the caller is printed.
    #[error("strategy parameter {key:?}: {rule:?}")]
    Param {
        /// The refused key, as given.
        key: String,
        /// What was wrong with it.
        rule: ParamRule,
    },
    /// A config file could not be read or is invalid.
    #[error("config: {0}")]
    Config(String),
    /// `BacktestRunRecord::new` refused the record; the error names the field, never the value.
    #[error(transparent)]
    Record(#[from] RunRecordError),
    /// A symbol of the assembled universe has no run.
    #[error("{symbol}: no run for this symbol of the universe")]
    MissingRun {
        /// Trading symbol (from the universe).
        symbol: String,
    },
    /// A symbol was run twice.
    #[error("{symbol}: run passed twice")]
    DuplicateRun {
        /// Trading symbol (from the universe).
        symbol: String,
    },
    /// A run for a symbol that was not assembled. Shown escaped (`Debug`): it is the caller's text.
    #[error("run for {symbol:?}, which is not in the universe")]
    UnknownRun {
        /// Trading symbol, as given.
        symbol: String,
    },
}
