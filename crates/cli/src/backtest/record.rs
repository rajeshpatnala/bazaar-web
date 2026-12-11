//! The plain run record (F9E slice 15a4, BZ-105a part b2): the one place outside the store's row
//! decode that builds a `BacktestRunInput`, and only through `BacktestRunRecord::new` (AC-45,
//! AC-79). Every derived field comes from the assembly or the legs, never from the caller:
//! params text and hash from the strategy table (AC-56b), cost basis from the legs (AC-15),
//! instrument basis from the assembly (AC-84), kind `Plain` and verdict `NotAssessed` (a plain
//! run is never evidence). Nothing is stored here; the insert is slice 15b1.

use std::collections::BTreeMap;

use bazaar_backtest::engine::RunOutput;
use bazaar_backtest::metrics::Metrics;
use bazaar_backtest::{CostModel, DpLedger, Leg, Trade};
use bazaar_core::backtest_run::{
    BacktestRunInput, BacktestRunRecord, ChargesRange, CostBasis, Pooled, RunInterval, RunKind,
    Verdict,
};
use bazaar_core::clock::Clock;
use bazaar_core::segment::Segment;
use bazaar_strategies::canonical_params_text;
use rust_decimal::Decimal;

use super::{AssembleError, Assembly, params_sha256};

impl Assembly {
    /// The record of one plain run of `strategy_id` over this assembly: `runs` holds exactly one
    /// output per assembled symbol, in any order. `strategy_table` is the whole
    /// `[strategy.<id>]` table; its canonical text (without `enabled`) is the record's params
    /// text and its SHA-256 the params hash, equal to the live `Signal.params_hash`.
    ///
    /// # Errors
    /// `InvalidRequest { field: "params" }` for a table with nothing but `enabled`;
    /// `UnknownRun`, `DuplicateRun` or `MissingRun` naming the symbol when the runs do not match
    /// the universe; `InvalidRequest { field: "trades" }` when a leg is another symbol's, off
    /// the range or a trading day, or not charged by this assembly's cost model (RISK-338-1), when
    /// a trade's net is not its gross less its legs' charges, or a sum overflows; `Backtest` when a leg has no rate row;
    /// `Record` naming the field `BacktestRunRecord::new` refused. No record on any error.
    pub fn plain_record(
        &self,
        strategy_id: &str,
        strategy_version: u32,
        strategy_table: &toml::Table,
        runs: &[(String, RunOutput)],
        clock: &dyn Clock,
    ) -> Result<BacktestRunRecord, AssembleError> {
        // Nothing to key the evidence by: `{}` would otherwise hash like any other table.
        if !strategy_table.keys().any(|k| k != "enabled") {
            return Err(AssembleError::InvalidRequest { field: "params" });
        }
        let trades = self.trades_in_universe_order(runs)?;
        let params_text = canonical_params_text(strategy_id, strategy_table)
            .map_err(|_| AssembleError::InvalidRequest { field: "params" })?;
        let params_sha256 = params_sha256(&params_text);
        let cost = self.cost_model();
        let legs: Vec<&Leg> = trades
            .iter()
            .flat_map(|t| [&t.entry.leg, &t.exit.leg])
            .collect();
        let charges = match cost.used_verified_range(legs.iter().copied())? {
            Some((from, to)) => ChargesRange::Range { from, to },
            None => ChargesRange::NoneLevied,
        };
        let input = BacktestRunInput {
            strategy_id: strategy_id.to_owned(),
            strategy_version,
            params_text,
            params_sha256,
            kind: RunKind::Plain,
            interval: RunInterval::Day,
            data_from: self.from,
            data_to: self.to,
            universe: self.symbols.keys().cloned().collect::<Vec<_>>().join(","),
            cost_basis: cost_basis(&cost, &legs)?,
            instrument_basis: self.instrument_basis(),
            charges_config_sha256: self.charges_sha256.clone(),
            backtest_config_sha256: self.backtest_sha256.clone(),
            charges,
            trials: 1,
            folds: Vec::new(),
            pooled: pooled(&trades)?,
            verdict: Verdict::NotAssessed,
        };
        Ok(BacktestRunRecord::new(input, clock)?)
    }

    /// Every trade of `runs`, symbol by symbol in universe order, once each run is matched to
    /// exactly one assembled symbol.
    fn trades_in_universe_order(
        &self,
        runs: &[(String, RunOutput)],
    ) -> Result<Vec<Trade>, AssembleError> {
        let mut by_symbol: BTreeMap<&str, &RunOutput> = BTreeMap::new();
        for (symbol, out) in runs {
            if !self.symbols.contains_key(symbol) {
                return Err(AssembleError::UnknownRun {
                    symbol: symbol.clone(),
                });
            }
            if by_symbol.insert(symbol, out).is_some() {
                return Err(AssembleError::DuplicateRun {
                    symbol: symbol.clone(),
                });
            }
            self.check_legs(symbol, out)?;
        }
        let mut trades = Vec::new();
        for symbol in self.symbols.keys() {
            let out = by_symbol
                .get(symbol.as_str())
                .ok_or_else(|| AssembleError::MissingRun {
                    symbol: symbol.clone(),
                })?;
            trades.extend(out.trades.iter().cloned());
        }
        Ok(trades)
    }

    /// RISK-338-1: every leg of `symbol`'s run is that symbol's, dated on a trading day of the
    /// assembled range, and carries exactly what this assembly's cost model charges it (the
    /// depository charge once per scrip-day, in run order, as the engine's ledger books it).
    fn check_legs(&self, symbol: &str, out: &RunOutput) -> Result<(), AssembleError> {
        let bad = || AssembleError::InvalidRequest { field: "trades" };
        let cost = self.cost_model();
        let mut dp = DpLedger::new();
        for fill in out.trades.iter().flat_map(|t| [&t.entry, &t.exit]) {
            let day = fill.leg.trade_date;
            if fill.leg.symbol != symbol
                || !(self.from..=self.to).contains(&day)
                || !self.calendar.is_trading_day(day, Segment::Equity)?
                || cost.charges_with_dp(&mut dp, &fill.leg)? != fill.charges
            {
                return Err(bad());
            }
        }
        Ok(())
    }
}

/// `Approximate` when any leg was charged with a rate set other than the one in force on its
/// trade date, else `Dated` (also for no legs): the legs decide, never the policy alone.
fn cost_basis(cost: &CostModel<'_>, legs: &[&Leg]) -> Result<CostBasis, AssembleError> {
    for leg in legs {
        if cost.leg_is_approximate(leg)? {
            return Ok(CostBasis::Approximate);
        }
    }
    Ok(CostBasis::Dated)
}

/// The pooled figures: sums over the trades, each trade's net checked against its legs.
fn pooled(trades: &[Trade]) -> Result<Pooled, AssembleError> {
    let bad = || AssembleError::InvalidRequest { field: "trades" };
    let mut gross = Decimal::ZERO;
    for t in trades {
        let legs = t
            .entry
            .charges
            .total()
            .zip(t.exit.charges.total())
            .and_then(|(a, b)| a.checked_add(b))
            .ok_or_else(bad)?;
        if t.gross_pnl.checked_sub(legs) != Some(t.net_pnl) {
            return Err(bad());
        }
        gross = gross.checked_add(t.gross_pnl).ok_or_else(bad)?;
    }
    let m = Metrics::from_trades(trades, Decimal::ZERO, &[]).map_err(|_| bad())?;
    Ok(Pooled {
        trades: m.trades,
        net_before_charges: gross,
        net_after_charges: m.net_pnl,
        profit_factor: m.profit_factor,
        expectancy_r: m.expectancy_r,
    })
}
