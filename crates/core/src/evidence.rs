//! Backtest evidence for one strategy and one stock, taken from ONE pooled run (RES-1): the
//! pooled figures drive the G01 gate, the stock's own figures only the shrink, `low_evidence`
//! and the display. Both sit in one value, so they cannot come from two runs. Built only by
//! `RunEvidence::new`, which refuses counts that cannot be true together.

use rust_decimal::Decimal;

use crate::backtest_run::{CostBasis, RunId};

/// Which universe the run traded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UniverseBasis {
    /// The members on each bar's date.
    PointInTime,
    /// Today's members, applied to the whole history (survivorship bias possible).
    CurrentMembers,
}

/// The figures `RunEvidence::new` checks. K = `universe_size`, M = `traded_instruments`,
/// N = `pooled_trades`, n = `own_trades`. Trades are out of sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunEvidenceInput {
    pub run_id: RunId,
    pub pooled_trades: u32,
    pub pooled_profit_factor: Option<Decimal>,
    pub pooled_expectancy_r: Option<Decimal>,
    pub walk_forward_pass: bool,
    pub cost_basis: CostBasis,
    pub universe_size: u32,
    pub traded_instruments: u32,
    pub universe_basis: UniverseBasis,
    pub own_trades: u32,
    /// After charges; may be negative.
    pub own_net_after_charges: Decimal,
    /// `None` when no own trade has an R figure; always `None` when `own_trades` is 0.
    pub own_expectancy_r: Option<Decimal>,
}

/// Checked evidence. Fields are private: `new` is the only way in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunEvidence(RunEvidenceInput);

/// Which count rule refused; `field()` names the field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RunEvidenceError {
    #[error("universe_size is 0")]
    UniverseEmpty,
    #[error("traded_instruments is above universe_size")]
    TradedAboveUniverse,
    #[error("traded_instruments is above pooled_trades")]
    TradedAbovePooled,
    #[error("own_trades is above 0 while traded_instruments is 0")]
    OwnTradesWithoutTradedStocks,
    #[error("own_trades is above pooled_trades")]
    OwnTradesAbovePooled,
    #[error("own_expectancy_r is set while own_trades is 0")]
    OwnExpectancyWithoutTrades,
}

impl RunEvidenceError {
    /// The input field the refused rule is about.
    #[must_use]
    pub fn field(self) -> &'static str {
        match self {
            Self::UniverseEmpty => "universe_size",
            Self::TradedAboveUniverse | Self::TradedAbovePooled => "traded_instruments",
            Self::OwnTradesWithoutTradedStocks | Self::OwnTradesAbovePooled => "own_trades",
            Self::OwnExpectancyWithoutTrades => "own_expectancy_r",
        }
    }
}

impl RunEvidence {
    /// # Errors
    /// The first count rule the input breaks.
    pub fn new(i: RunEvidenceInput) -> Result<Self, RunEvidenceError> {
        use RunEvidenceError as E;
        let refused = [
            (i.universe_size == 0, E::UniverseEmpty),
            (
                i.traded_instruments > i.universe_size,
                E::TradedAboveUniverse,
            ),
            (i.traded_instruments > i.pooled_trades, E::TradedAbovePooled),
            (
                i.own_trades > 0 && i.traded_instruments == 0,
                E::OwnTradesWithoutTradedStocks,
            ),
            (i.own_trades > i.pooled_trades, E::OwnTradesAbovePooled),
            (
                i.own_trades == 0 && i.own_expectancy_r.is_some(),
                E::OwnExpectancyWithoutTrades,
            ),
        ];
        match refused.into_iter().find(|(broken, _)| *broken) {
            Some((_, err)) => Err(err),
            None => Ok(Self(i)),
        }
    }

    getters!(0;
        run_id: RunId,
        pooled_trades: u32,
        pooled_profit_factor: Option<Decimal>,
        pooled_expectancy_r: Option<Decimal>,
        walk_forward_pass: bool,
        cost_basis: CostBasis,
        universe_size: u32,
        traded_instruments: u32,
        universe_basis: UniverseBasis,
        own_trades: u32,
        own_net_after_charges: Decimal,
        own_expectancy_r: Option<Decimal>,
    );
}
