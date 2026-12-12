//! `backtest` argument helpers (F9E slice 15b0a): the checks the print-only command of slice
//! 15b0 runs before it touches any file. Not wired into `main.rs` yet, hence `dead_code`.
//!
//! Flag values are checked against allow-lists and never echoed back.
#![expect(
    dead_code,
    reason = "inert until the backtest command is wired in slice 15b0"
)]

use bazaar_core::backtest_run::MAX_LABEL_LEN;
use chrono::NaiveDate;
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

/// Why nothing ran. The text names the flag, never the raw value typed.
#[derive(Debug, Error)]
pub(crate) enum BacktestCmdError {
    #[error("--strategy: {0}")]
    Strategy(&'static str),
    #[error("--symbols: {0}")]
    Symbols(&'static str),
    #[error("--from: {0}")]
    From(&'static str),
    #[error("--to: {0}")]
    To(&'static str),
    /// A stored bar is missing or unadjusted: the price fetch is the fix.
    #[error("{0}; run the price fetch first")]
    Data(AssembleError),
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

#[cfg(test)]
mod tests;
