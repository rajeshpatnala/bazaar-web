//! The event-driven loop: one instrument, one strategy, closed bars only.
//!
//! Bar `i` closes, the strategy decides on `DataView::ending_at(bars, i)` (the structural
//! no-look-ahead guard), and the order fills at bar `i + 1` through the fill model. Entries need an
//! [`EntryPolicy`] verdict (the real `DecisionGate` adapter is slice 4c; this crate ships no
//! approve-all policy), a size from `risk::size_with_cost` priced by the real cost model, and
//! regimes from a caller [`RegimeProvider`] that must be as of the closed bar. Every fill is
//! booked through `Ledger::apply`, so every leg carries its charges. Intraday positions square off
//! at the close of the bar they entered on (daily bars only; other intervals are refused); anything
//! still open at the end of the data is closed at the last close (`TimeExit`). Pyramiding and partial exits are not modelled.
//!
//! Lot and tick are those of the snapshot as of each bar's IST date (F9E): a signal is sized and
//! judged with the decision bar's row; it fills, and every stop, target and mark is snapped, with
//! the row of the bar it happens on. A sized quantity that is not a whole number of the fill bar's
//! lots is not filled ([`LotSkip`]). A bar after the warm-up with no snapshot fails the run.
//! A resting stop keeps the level it was set at when the tick changes; its fill is rounded against
//! the trader on the exit bar's tick.

use std::collections::BTreeSet;

use bazaar_core::calendar::MarketCalendar;
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::dataview::DataView;
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::segment::InstrumentKind;
use bazaar_risk::config::EffectiveLimits;
use bazaar_risk::sizing::Sized;
use bazaar_strategies::{PortfolioView, Signal, Strategy, StrategyContext};
use chrono::NaiveDate;
use rust_decimal::Decimal;

use crate::config::BacktestConfig;
use crate::cost::CostModel;
use crate::fill::{FillParams, trade_date};
use crate::instrument_history::InstrumentHistory;
use crate::ledger::Ledger;
use crate::types::{BacktestError, EquityPoint, Product, SlippageClass, Trade};

mod close_method;
mod sizing;
pub(crate) mod stamp;
mod state;
mod stress;

pub use close_method::CloseMethodChange;
pub(crate) use sizing::round_trip_cost;
use state::Engine;
pub(crate) use state::{invalid, snap};
pub use stress::{RunParts, StressedRun, run_with_stress};

/// A verdict on one sized entry. There is no default implementation outside tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryVerdict {
    Approve,
    Reject(String),
}

/// Decides whether a sized signal may enter (slice 4c adapts the `DecisionGate` to this).
pub trait EntryPolicy {
    /// Called at every decision bar before any entry is judged, with every trade closed so far
    /// (oldest first). A stateful policy (the gate adapter) derives its day and week figures from
    /// it; the default ignores it.
    fn observe(&mut self, _closed: &[Trade]) {}

    fn decide(&mut self, signal: &Signal, sized: &Sized, equity: Decimal) -> EntryVerdict;

    /// The identity of the runner-issued gate env this policy judges with (AC-115). Only
    /// `GatePolicy` answers: the argument cannot be named outside this crate, so no other policy
    /// can override (or forward) it. `spec` is the spec `run` was given.
    #[doc(hidden)]
    fn gate_identity(&self, _: stamp::Seal, _spec: &RunSpec<'_>) -> Option<u64> {
        None
    }
}

/// Builds the strategy context for a decision bar. The implementation owns the regimes and must
/// return them as of `view.last()` only (the strategy's `check_closed_bar` rejects anything else);
/// `None` skips the bar.
pub trait RegimeProvider {
    fn context<'a>(
        &'a self,
        view: &DataView<'_>,
        instrument: &'a Instrument,
        portfolio: &'a PortfolioView,
        calendar: &'a MarketCalendar,
    ) -> Option<StrategyContext<'a>>;
}

/// Everything one run needs besides the strategy, regimes and policy.
#[derive(Debug)]
pub struct RunSpec<'a> {
    pub bars: &'a [Candle],
    /// Dated lot and tick of the one instrument this run trades.
    pub history: &'a InstrumentHistory,
    pub calendar: &'a MarketCalendar,
    pub config: &'a BacktestConfig,
    pub cost: CostModel<'a>,
    pub limits: &'a EffectiveLimits,
    pub product: Product,
    pub capital: Decimal,
    /// `>= 1`: 1 normally, `fills.stress_slippage_multiplier` for the stress run (QUAN-84-8).
    pub slippage_multiplier: Decimal,
    /// The first `warmup` bars are history only: strategies and indicators see them, but nothing
    /// is decided, traded or marked on them (walk-forward gives each window its past bars).
    /// At most `bars.len()`; 0 for a plain run.
    pub warmup: usize,
    /// The master's current kind of the symbol; decides the closing-price method label (AC-123).
    pub kind: InstrumentKind,
}

/// What a run produced. Only [`run`] builds one: the private gate stamp (AC-115) cannot be set,
/// copied onto other content or filled by struct update outside the engine:
///
/// ```compile_fail,E0451
/// # fn f(o: bazaar_backtest::engine::RunOutput) -> bazaar_backtest::engine::RunOutput {
/// bazaar_backtest::engine::RunOutput { skipped: 0, ..o }
/// # }
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct RunOutput {
    pub trades: Vec<Trade>,
    pub equity: Vec<EquityPoint>,
    /// Signals not traded: policy reject, sizing refusal, an entry zone the open gapped past, a
    /// stale signal, or a changed lot (the last also listed in `lot_skips`).
    pub skipped: u32,
    /// Of `skipped`: signals refused because one lot is worth more than the G16 per-order cap.
    pub order_cap_skips: u32,
    /// Approved entries not filled because the lot changed between decision and fill.
    pub lot_skips: Vec<LotSkip>,
    /// Dates of the snapshots read, ascending and distinct (warm-up bars read none).
    pub snapshot_dates: Vec<NaiveDate>,
    /// The closing-price method break inside the bars, if any (AC-123): shown, never hidden.
    pub close_method_changes: Vec<CloseMethodChange>,
    /// The starting capital this run was sized and measured from: a record's drawdown must use
    /// this very figure (QUAN-396-10).
    pub capital: rust_decimal::Decimal,
    /// Set by [`run`] only, under a `GatePolicy` with a runner-issued env.
    gate: Option<stamp::GateStamp>,
}

/// An entry sized on `signal_date` whose quantity is not a whole number of `fill_date`'s lots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LotSkip {
    pub signal_date: NaiveDate,
    pub fill_date: NaiveDate,
}

impl std::fmt::Display for LotSkip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "lot changed: signal {}, fill {}",
            self.signal_date, self.fill_date
        )
    }
}

fn validate(spec: &RunSpec<'_>) -> Result<(), BacktestError> {
    if spec.slippage_multiplier < Decimal::ONE {
        return Err(invalid("slippage multiplier must be at least 1"));
    }
    if spec.warmup > spec.bars.len() {
        return Err(invalid("warm-up is longer than the bars"));
    }
    let inst = spec.history.identity();
    let cash_equity = inst.instrument_type == InstrumentType::Equity
        && matches!(inst.exchange, Exchange::Nse | Exchange::Bse);
    if !cash_equity {
        return Err(invalid("only NSE/BSE cash equity is modelled"));
    }
    if spec
        .bars
        .windows(2)
        .any(|w| w[0].close_time() >= w[1].close_time())
    {
        return Err(invalid("bars must be strictly increasing in time"));
    }
    if spec.product == Product::Intraday && spec.bars.iter().any(|b| b.interval() != Interval::Day)
    {
        return Err(invalid(
            "intraday runs need daily bars (square-off at the bar close is a daily-bar approximation)",
        ));
    }
    Ok(())
}

/// The fill parameters on a bar whose tick is `tick`; the gate adapter prices its cost estimate
/// with the same ones.
pub(crate) fn fill_params<'a>(spec: &'a RunSpec<'_>, tick: Decimal) -> FillParams<'a> {
    FillParams {
        tick,
        slippage: spec.config.slippage.for_class(SlippageClass::Equity),
        fills: &spec.config.fills,
        slippage_multiplier: spec.slippage_multiplier,
    }
}

/// Run the loop. Single instrument: the whole `capital` is available to it, so pooling several
/// runs overstates capacity and must not be reported as a portfolio result. Intraday needs daily
/// bars (square-off at the bar close is a daily-bar approximation).
///
/// # Errors
/// `Invalid` for a bad spec (multiplier `< 1`, unsorted bars, a non-equity instrument, intraday
/// on non-daily bars) or an invalid signal, regime or `manage` answer; `NoInstrumentSnapshot`
/// for a bar after the warm-up dated before the first snapshot; fill-model, cost-model
/// (`NoRateSet` included: never a silent skip) and ledger errors; `Overflow`.
pub fn run(
    spec: &RunSpec<'_>,
    strategy: &mut dyn Strategy,
    regimes: &dyn RegimeProvider,
    policy: &mut dyn EntryPolicy,
) -> Result<RunOutput, BacktestError> {
    validate(spec)?;
    let token =
        u32::try_from(spec.history.identity().token).map_err(|_| invalid("token too large"))?;
    let mut e = Engine {
        spec,
        ledger: Ledger::new(spec.cost, spec.capital),
        token,
        sid: strategy.meta().id,
        pending: None,
        open: None,
        exit_next: false,
        skipped: 0,
        order_cap_skips: 0,
        lot_skips: Vec::new(),
    };
    let mut snapshot_dates = BTreeSet::new();
    for (i, bar) in spec.bars.iter().enumerate().skip(spec.warmup) {
        // The only lot and tick this bar may use.
        let day = trade_date(bar.close_time());
        let snapshot = spec.history.snapshot_as_of(day)?;
        snapshot_dates.insert(snapshot.fetched_on);
        let row = &snapshot.instrument;
        if e.pending.is_some() {
            e.enter(bar, row)?;
        } else {
            e.exit_at_open(bar, row)?;
        }
        e.check_stops(bar, row)?;
        e.square_off(bar, row)?;
        let last = i + 1 == spec.bars.len();
        e.end_of_bar(bar, row, last)?;
        if !last {
            e.decide(i, row, strategy, regimes, policy)?;
        }
    }
    Ok(RunOutput {
        trades: e.ledger.trades().to_vec(),
        equity: e.ledger.equity_curve().to_vec(),
        skipped: e.skipped,
        order_cap_skips: e.order_cap_skips,
        lot_skips: e.lot_skips,
        snapshot_dates: snapshot_dates.into_iter().collect(),
        close_method_changes: close_method::changes(spec),
        capital: spec.capital,
        gate: None,
    }
    .mint(
        policy.gate_identity(stamp::Seal, spec),
        spec.slippage_multiplier,
    ))
}

#[cfg(test)]
mod tests;
