//! Backtest evidence for one strategy and one stock, taken from ONE pooled run (RES-1): the
//! pooled figures drive the G01 gate, the stock's own figures only the shrink, `low_evidence`
//! and the display. Both sit in one value, so they cannot come from two runs. Built only by
//! `RunEvidence::new`, which refuses figures that cannot be true together. With K =
//! `universe_size`, M = `traded_instruments`, N = `pooled_trades` and n = `own_trades`, it
//! checks in this order and returns the first broken rule:
//!
//! 1. K is 0.
//! 2. M is above K.
//! 3. M is above N.
//! 4. n is above 0 while M is 0.
//! 5. N is above 0 while M is 0.
//! 6. N is 0 with a pooled profit factor, pooled expectancy or walk-forward pass.
//! 7. The pooled profit factor is below 0.
//! 8. n is above 0 and n + (M - 1) is above N (each other traded stock has a pooled trade).
//! 9. n is 0 with an own expectancy.
//! 10. n is 0 with an own net other than 0.
//! 11. n is 0 and M equals K (this member did not trade, so not all K did).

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

/// The figures `RunEvidence::new` checks. Trades are out of sample. The stock asked about is
/// one of the `universe_size` members.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunEvidenceInput {
    pub run_id: RunId,
    /// N: trades of all stocks together.
    pub pooled_trades: u32,
    pub pooled_profit_factor: Option<Decimal>,
    pub pooled_expectancy_r: Option<Decimal>,
    pub walk_forward_pass: bool,
    pub cost_basis: CostBasis,
    /// K: for `PointInTime`, the distinct instruments that were members on any bar of the run
    /// window; for `CurrentMembers`, today's members.
    pub universe_size: u32,
    /// M: how many of those K have at least one trade.
    pub traded_instruments: u32,
    pub universe_basis: UniverseBasis,
    /// n: this stock's trades.
    pub own_trades: u32,
    /// After charges; may be negative. Always 0 when `own_trades` is 0.
    pub own_net_after_charges: Decimal,
    /// `None` when no own trade has an R figure; always `None` when `own_trades` is 0.
    pub own_expectancy_r: Option<Decimal>,
}

/// Checked evidence. Fields are private: `new` is the only way in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunEvidence(RunEvidenceInput);

/// Which rule refused; `field()` names the field.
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
    #[error("traded_instruments is 0 while pooled_trades is above 0")]
    PooledTradesWithoutTradedStocks,
    #[error("pooled_trades is 0 while a pooled figure or a walk-forward pass is set")]
    PooledFiguresWithoutTrades,
    #[error("pooled_profit_factor is below 0")]
    NegativeProfitFactor,
    #[error("own_trades leaves fewer than one pooled trade for each other traded stock")]
    OwnTradesAbovePooled,
    #[error("own_expectancy_r is set while own_trades is 0")]
    OwnExpectancyWithoutTrades,
    #[error("own_net_after_charges is not 0 while own_trades is 0")]
    OwnNetWithoutTrades,
    #[error("traded_instruments equals universe_size while own_trades is 0")]
    UntradedMemberButAllTraded,
}

impl RunEvidenceError {
    /// The input field the refused rule is about.
    #[must_use]
    pub fn field(self) -> &'static str {
        match self {
            Self::UniverseEmpty => "universe_size",
            Self::TradedAboveUniverse
            | Self::TradedAbovePooled
            | Self::PooledTradesWithoutTradedStocks
            | Self::UntradedMemberButAllTraded => "traded_instruments",
            Self::PooledFiguresWithoutTrades => "pooled_trades",
            Self::NegativeProfitFactor => "pooled_profit_factor",
            Self::OwnTradesWithoutTradedStocks | Self::OwnTradesAbovePooled => "own_trades",
            Self::OwnExpectancyWithoutTrades => "own_expectancy_r",
            Self::OwnNetWithoutTrades => "own_net_after_charges",
        }
    }
}

impl RunEvidence {
    /// # Errors
    /// The first rule the input breaks, in the order of the module doc.
    pub fn new(i: RunEvidenceInput) -> Result<Self, RunEvidenceError> {
        use RunEvidenceError as E;
        let no_pooled = i.pooled_trades == 0;
        let no_own = i.own_trades == 0;
        let no_stock = i.traded_instruments == 0;
        let refused = [
            (i.universe_size == 0, E::UniverseEmpty),
            (
                i.traded_instruments > i.universe_size,
                E::TradedAboveUniverse,
            ),
            (i.traded_instruments > i.pooled_trades, E::TradedAbovePooled),
            (!no_own && no_stock, E::OwnTradesWithoutTradedStocks),
            (!no_pooled && no_stock, E::PooledTradesWithoutTradedStocks),
            (
                no_pooled
                    && (i.pooled_profit_factor.is_some()
                        || i.pooled_expectancy_r.is_some()
                        || i.walk_forward_pass),
                E::PooledFiguresWithoutTrades,
            ),
            (
                i.pooled_profit_factor.is_some_and(|pf| pf < Decimal::ZERO),
                E::NegativeProfitFactor,
            ),
            // n + (M - 1) > N, in u64 so it cannot wrap.
            (
                !no_own
                    && u64::from(i.own_trades) + u64::from(i.traded_instruments)
                        > u64::from(i.pooled_trades) + 1,
                E::OwnTradesAbovePooled,
            ),
            (
                no_own && i.own_expectancy_r.is_some(),
                E::OwnExpectancyWithoutTrades,
            ),
            (
                no_own && !i.own_net_after_charges.is_zero(),
                E::OwnNetWithoutTrades,
            ),
            (
                no_own && i.traded_instruments == i.universe_size,
                E::UntradedMemberButAllTraded,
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
