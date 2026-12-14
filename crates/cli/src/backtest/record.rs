//! The plain run record (F9E slice 15a4, BZ-105a part b2): the one place outside the store's row
//! decode that builds a `BacktestRunInput`, and only through `BacktestRunRecord::new` (AC-45,
//! AC-79). Every derived field comes from the assembly or the legs, never from the caller:
//! params text and hash from the strategy table (AC-56b), cost basis from the legs (AC-15),
//! instrument basis from the assembly (AC-84), kind `Plain` and verdict `NotAssessed` (a plain
//! run is never evidence). Nothing is stored here; the insert is slice 15b1.

use std::collections::{BTreeMap, BTreeSet};

use bazaar_backtest::engine::{LotSkip, RunOutput};
use bazaar_backtest::metrics::Metrics;
use bazaar_backtest::{BacktestError, CostModel, DpLedger, Leg, Trade};
use bazaar_core::backtest_run::{
    BacktestRunInput, BacktestRunRecord, ChargesRange, CostBasis, FoldRow, Pooled, RunInterval,
    RunKind, Verdict,
};
use bazaar_core::candle::Candle;
use bazaar_core::clock::Clock;
use bazaar_core::segment::Segment;
use bazaar_strategies::canonical_params_text;
use chrono::NaiveDate;
use rust_decimal::Decimal;

use super::{AssembleError, Assembly, params_sha256, trade_date};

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
        let cost = self.cost_model();
        let legs: Vec<&Leg> = trades
            .iter()
            .flat_map(|t| [&t.entry.leg, &t.exit.leg])
            .collect();
        let charges = match cost.used_verified_range(legs.iter().copied())? {
            Some((from, to)) => ChargesRange::Range { from, to },
            None => ChargesRange::NoneLevied,
        };
        let outcome = Outcome {
            kind: RunKind::Plain,
            params_text,
            universe: self.symbols.keys().cloned().collect::<Vec<_>>().join(","),
            cost_basis: cost_basis(&cost, &legs)?,
            charges,
            trials: 1,
            folds: Vec::new(),
            pooled: pooled(&trades)?,
        };
        let input = self.run_input(strategy_id, strategy_version, outcome);
        Ok(BacktestRunRecord::new(input, clock)?)
    }

    /// The one `BacktestRunInput` built from run results (AC-79, AC-84, AC-92): what the
    /// assembly itself knows plus `o`; the params hash is computed here from `o`'s text, never
    /// taken from a caller. The verdict is `NotAssessed`: nothing here assesses a run.
    fn run_input(&self, strategy_id: &str, strategy_version: u32, o: Outcome) -> BacktestRunInput {
        BacktestRunInput {
            strategy_id: strategy_id.to_owned(),
            strategy_version,
            params_sha256: params_sha256(&o.params_text),
            params_text: o.params_text,
            kind: o.kind,
            interval: RunInterval::Day,
            data_from: self.from,
            data_to: self.to,
            universe: o.universe,
            cost_basis: o.cost_basis,
            instrument_basis: self.instrument_basis(),
            charges_config_sha256: self.charges_sha256.clone(),
            backtest_config_sha256: self.backtest_sha256.clone(),
            charges: o.charges,
            trials: o.trials,
            folds: o.folds,
            pooled: o.pooled,
            verdict: Verdict::NotAssessed,
        }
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

/// What differs between a plain run and a walk-forward; `Assembly::run_input` adds the rest.
struct Outcome {
    kind: RunKind,
    params_text: String,
    universe: String,
    cost_basis: CostBasis,
    charges: ChargesRange,
    trials: u32,
    folds: Vec<FoldRow>,
    pooled: Pooled,
}

/// What a walk-forward's runs leave behind for the record and its provenance (slice 15a).
#[expect(dead_code, reason = "slice 15a's walk-forward fills it")]
#[derive(Default)]
struct Walked {
    in_sample_runs: usize,
    folds: Vec<FoldRow>,
    dates: BTreeSet<NaiveDate>,
    lot_skips: Vec<LotSkip>,
    charges: Option<(NaiveDate, NaiveDate)>,
    approximate: bool,
    failed: Option<AssembleError>,
}

impl Walked {
    /// Every run's legs, in-sample ones included, count for the charges range and the basis.
    #[expect(dead_code, reason = "slice 15a's walk-forward calls it")]
    fn note_legs(&mut self, cost: &CostModel<'_>, trades: &[Trade]) -> Result<(), BacktestError> {
        let legs: Vec<&Leg> = trades
            .iter()
            .flat_map(|t| [&t.entry.leg, &t.exit.leg])
            .collect();
        for leg in &legs {
            self.approximate |= cost.leg_is_approximate(leg)?;
        }
        if let Some((lo, hi)) = cost.used_verified_range(legs)? {
            let merged = self
                .charges
                .map_or((lo, hi), |(l, h)| (l.min(lo), h.max(hi)));
            self.charges = Some(merged);
        }
        Ok(())
    }
}

/// One out-of-sample run's row: its window's dates and the sums over its trades, each of whose
/// entry and exit fills must be dated inside the window (AC-93), so no other window's P&L joins
/// the fold. The bars must be in strictly ascending date order. Where a fill's signal came from
/// is not visible here: the 15a runner starts signals only inside the window (RISK-351-1).
#[cfg_attr(not(test), expect(dead_code, reason = "15a's walk-forward calls it"))]
fn fold_row(index: u32, bars: &[Candle], trades: &[Trade]) -> Result<FoldRow, BacktestError> {
    let (Some(first), Some(last)) = (bars.first(), bars.last()) else {
        return Err(BacktestError::Invalid("empty out-of-sample window".into()));
    };
    if bars
        .windows(2)
        .any(|w| matches!(w, [a, b] if trade_date(a) >= trade_date(b)))
    {
        return Err(BacktestError::Invalid(
            "out-of-sample bars out of order".into(),
        ));
    }
    let window = trade_date(first)..=trade_date(last);
    let overflow = || BacktestError::Overflow("fold totals");
    let (mut before, mut after) = (Decimal::ZERO, Decimal::ZERO);
    for t in trades {
        if ![t.entry.leg.trade_date, t.exit.leg.trade_date]
            .iter()
            .all(|d| window.contains(d))
        {
            return Err(BacktestError::Invalid(
                "trade outside the out-of-sample window".into(),
            ));
        }
        before = before.checked_add(t.gross_pnl).ok_or_else(overflow)?;
        after = after.checked_add(t.net_pnl).ok_or_else(overflow)?;
    }
    Ok(FoldRow {
        index,
        oos_from: *window.start(),
        oos_to: *window.end(),
        trades: u32::try_from(trades.len()).map_err(|_| overflow())?,
        net_before_charges: before,
        net_after_charges: after,
    })
}

/// The table's own `[params]` as key=value pairs (none when it has no `[params]`), strings
/// unquoted and other values as TOML writes them; `None` when `params` is not a table.
#[expect(dead_code, reason = "slice 15a's walk-forward calls it")]
fn table_set(table: &toml::Table) -> Option<Vec<(String, String)>> {
    let Some(params) = table.get("params") else {
        return Some(Vec::new());
    };
    let text = |v: &toml::Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
    let pairs = params.as_table()?.iter().map(|(k, v)| (k.clone(), text(v)));
    Some(pairs.collect())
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

#[cfg(test)]
mod tests;
