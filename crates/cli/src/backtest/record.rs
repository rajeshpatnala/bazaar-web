//! The plain run record (F9E slice 15a4, BZ-105a part b2): the one place outside the store's row
//! decode that builds a `BacktestRunInput`, and only through `BacktestRunRecord::new` (AC-45,
//! AC-79). Every derived field comes from the assembly or the legs, never from the caller:
//! params text and hash from the strategy table (AC-56b), cost basis from the legs (AC-15),
//! instrument basis from the assembly (AC-84), kind `Plain` and verdict `NotAssessed` (a plain
//! run is never evidence). Nothing is stored here; the insert is slice 15b1.
//!
//! A walk-forward (slice 15a) yields a `WalkForwardDraft`, never a record (AC-90, RG-280-1);
//! slice 16b2 seals it with the 16b1 verdict through `BacktestRunRecord::new`.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use bazaar_backtest::engine::{LotSkip, RunOutput};
use bazaar_backtest::gate_policy::{EventsFor, GateEnv};
use bazaar_backtest::metrics::Metrics;
use bazaar_backtest::walkforward::{ParamSet, WfParams, Window, WindowBars, walk_forward_gated};
use bazaar_backtest::{BacktestError, CostModel, DpLedger, Leg, Trade};
use bazaar_core::backtest_run::{
    BacktestRunInput, BacktestRunRecord, ChargesRange, CostBasis, FoldRow, MAX_LABEL_LEN, Pooled,
    RunInterval, RunKind, Verdict,
};
use bazaar_core::candle::Candle;
use bazaar_core::clock::Clock;
use bazaar_core::segment::Segment;
use bazaar_risk::rules::inputs::EventFlags;
use bazaar_strategies::canonical_params_text;
use chrono::NaiveDate;
use rust_decimal::Decimal;

use super::params::{canonical, canonical_sets};
use super::{AssembleError, Assembly, UniverseSpec, WalkForwardDraft, params_sha256, trade_date};

/// A walk-forward draft and the provenance printed beside it (slice 15b prints both lists).
/// Fields are private so no caller swaps in another draft (SEC-370-1).
#[derive(Debug)]
pub struct WalkForwardAssembled {
    draft: WalkForwardDraft,
    snapshot_dates: Vec<NaiveDate>,
    lot_skips: Vec<LotSkip>,
    tried_params: String,
}

impl WalkForwardAssembled {
    /// The unassessed run, keyed by the strategy table (AC-89); never a record (AC-90).
    #[must_use]
    pub const fn draft(&self) -> &WalkForwardDraft {
        &self.draft
    }
    /// Real stored dates of every snapshot any run read, in- and out-of-sample, ascending and
    /// distinct (AC-58, AC-85).
    #[must_use]
    pub fn snapshot_dates(&self) -> &[NaiveDate] {
        &self.snapshot_dates
    }
    /// Entries skipped for a lot change in the out-of-sample runs, in fold order (AC-58).
    #[must_use]
    pub fn lot_skips(&self) -> &[LotSkip] {
        &self.lot_skips
    }
    /// The distinct tried sets' canonical texts joined by `;` (`n=1.5;n=2`): display and
    /// provenance only, never hashed as the record key.
    #[must_use]
    pub fn tried_params(&self) -> &str {
        &self.tried_params
    }
}

/// The name the agreed tests and AC-89 use for [`WalkForwardAssembled`].
pub type Assembled = WalkForwardAssembled;

/// Runs one walk-forward window: `(window, candidate index, that candidate's canonical set, the
/// window's bars with warm-up history, gate environment)`. The strategy must be built from the
/// set handed in, never looked up by the index; warm-up bars must stay `RunSpec::warmup`.
pub type WindowRun<'a> = dyn FnMut(
        Window,
        usize,
        &[(String, String)],
        &WindowBars<'_>,
        GateEnv<'_>,
    ) -> Result<RunOutput, AssembleError>
    + 'a;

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
            universe: self
                .universe_spec(&self.symbols.keys().map(String::as_str).collect::<Vec<_>>())?,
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
            universe: o.universe.label().to_owned(),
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

    /// Walk-forward of the assembly's one symbol over the distinct canonical sets of `sets`
    /// (1.5 and 1.50 are one set, one trial), keyed by `strategy_table` exactly as a plain record
    /// (AC-89): the table's own `[params]` must be one of the tried sets. `run` gets, for
    /// candidate `c`, that canonical set itself (SEC-T11). A fold where no set cleared the
    /// in-sample bar has no row; later rows keep their fold number.
    ///
    /// Yields a draft, never a record (AC-90): 15a has no verdict to seal it with. The clock is
    /// not read (a draft has no creation time); it stays in the agreed signature for the seal.
    ///
    /// # Errors
    /// Before anything runs: `InvalidRequest` naming `strategy_id` (blank, too long or a control
    /// character), `universe` (the universe is not exactly `symbol`, SEC-T12), `capital`, or
    /// `params` (an `enabled`-only table, or its `[params]` is no tried set); `Param` naming a
    /// refused key of a tried set. Then the first error of `run` itself (AC-94), or any error of
    /// `walk_forward_gated` as `Backtest`, including an entry on a window's first bar, which only
    /// a signal from a warm-up bar can fill (RISK-351-1), or a window run whose entries the gate
    /// did not judge (`window run not gated`, RISK-370-2). No draft on any error.
    #[expect(
        clippy::too_many_arguments,
        reason = "agreed 15a signature; clock is used by the seal slice"
    )]
    pub fn walk_forward(
        &self,
        symbol: &str,
        strategy_id: &str,
        strategy_version: u32,
        strategy_table: &toml::Table,
        sets: &[Vec<(String, String)>],
        capital: Decimal,
        sector: &str,
        events: EventsFor<'_>,
        run: &mut WindowRun<'_>,
        _clock: &dyn Clock,
    ) -> Result<WalkForwardAssembled, AssembleError> {
        let invalid = |field| AssembleError::InvalidRequest { field };
        // The record's universe is the assembly's: it may not claim more than ran (SEC-T12).
        let one = self.symbols.len() == 1 && self.symbols.contains_key(symbol);
        let tried = tried_sets(strategy_id, one, capital, strategy_table, sets)?;
        let inputs = self.symbols.get(symbol).ok_or(invalid("universe"))?;
        let params_text =
            canonical_params_text(strategy_id, strategy_table).map_err(|_| invalid("params"))?;
        let candidates: Vec<ParamSet> = tried
            .iter()
            .map(|(text, _)| ParamSet {
                id: strategy_id.to_owned(),
                params: text.clone(),
            })
            .collect();
        let cost = self.cost_model();
        let p = WfParams {
            capital,
            sets: &candidates,
            cost: self.cost_model(),
            // From what assembly did (widened history = Approximate), never assumed.
            instrument_basis: self.instrument_basis(),
        };
        let mut w = Walked::default();
        // RISK-370-2: a window with more entries than calendar reads did not run through the gate.
        let asked = Cell::new(0_usize);
        let counted = counting(&asked, events);
        let gated = walk_forward_gated(
            &self.config,
            &inputs.bars,
            &p,
            sector,
            &counted,
            &mut |window, c, bars, env| {
                let set = tried.get(c).ok_or(BacktestError::Overflow("candidate"))?;
                let before = asked.get();
                let out = run(window, c, &set.1, bars, env).map_err(|e| {
                    w.failed.get_or_insert(e);
                    BacktestError::Invalid("a window run failed".into())
                })?;
                if asked.get().saturating_sub(before) < out.trades.len() {
                    return Err(BacktestError::Invalid("window run not gated".into()));
                }
                // RISK-351-1: a signal decided in the window fills on its second bar at the
                // earliest; an entry on or before the first came from a warm-up bar.
                let first = bars.first().map(trade_date);
                if out
                    .trades
                    .iter()
                    .any(|t| Some(t.entry.leg.trade_date) <= first)
                {
                    return Err(BacktestError::Invalid(
                        "entry signalled before its window".into(),
                    ));
                }
                // Widened entries report the real stored date (AC-85), never the run's start.
                w.dates.extend(out.snapshot_dates.iter().map(|d| {
                    inputs
                        .widened_from
                        .filter(|_| *d == self.from)
                        .unwrap_or(*d)
                }));
                w.note_legs(&cost, &out.trades)?;
                if window == Window::InSample {
                    w.in_sample_runs += 1;
                    return Ok(out);
                }
                // In-sample windows overlap, so only out-of-sample skips are listed (AC-58).
                w.lot_skips.extend_from_slice(&out.lot_skips);
                // Every fold runs each candidate in-sample before its out-of-sample run.
                let index = w
                    .in_sample_runs
                    .checked_div(tried.len())
                    .and_then(|k| u32::try_from(k).ok())
                    .ok_or(BacktestError::Overflow("fold index"))?;
                w.folds.push(fold_row(index, bars, &out.trades)?);
                Ok(out)
            },
        );
        // AC-94: a failed run fails the walk-forward with its own error, whatever the runner
        // made of it, before any draft is built from the folds that did run.
        if let Some(e) = w.failed.take() {
            return Err(e);
        }
        let (result, _) = gated?;
        let tried_params: Vec<&str> = tried.iter().map(|(t, _)| t.as_str()).collect();
        let outcome =
            Outcome {
                kind: RunKind::WalkForward,
                params_text,
                universe: self.universe_spec(&[symbol])?,
                cost_basis: if w.approximate {
                    CostBasis::Approximate
                } else {
                    CostBasis::Dated
                },
                charges: w.charges.map_or(ChargesRange::NoneLevied, |(from, to)| {
                    ChargesRange::Range { from, to }
                }),
                trials: u32::try_from(tried.len()).map_err(|_| invalid("params"))?,
                folds: w.folds,
                pooled: pooled(&result.oos_trades)?,
            };
        Ok(WalkForwardAssembled {
            draft: WalkForwardDraft {
                input: self.run_input(strategy_id, strategy_version, outcome),
            },
            snapshot_dates: w.dates.into_iter().collect(),
            lot_skips: w.lot_skips,
            tried_params: tried_params.join(";"),
        })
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

/// `events`, counting every call in `asked`: `GatePolicy` reads the event calendar once for
/// every entry it judges, so a gated window run has at least one read per trade (RISK-370-2).
fn counting<'a>(
    asked: &'a Cell<usize>,
    events: EventsFor<'a>,
) -> impl Fn(NaiveDate) -> EventFlags + 'a {
    move |day| {
        asked.set(asked.get().saturating_add(1));
        events(day)
    }
}

/// One distinct tried set: its canonical text and its pairs.
type TriedSet = (String, Vec<(String, String)>);

/// The walk-forward's checks before anything runs, in order: the strategy id, the universe
/// (`one`: exactly the walked symbol), the capital and the params; then the distinct canonical
/// sets of `sets`, sorted by text, of which the table's own `[params]` must be one.
fn tried_sets(
    strategy_id: &str,
    one: bool,
    capital: Decimal,
    table: &toml::Table,
    sets: &[Vec<(String, String)>],
) -> Result<Vec<TriedSet>, AssembleError> {
    let invalid = |field| AssembleError::InvalidRequest { field };
    let id_ok = !strategy_id.trim().is_empty() && strategy_id.len() <= MAX_LABEL_LEN;
    if !id_ok || strategy_id.chars().any(char::is_control) {
        return Err(invalid("strategy_id"));
    }
    if !one {
        return Err(invalid("universe"));
    }
    if capital <= Decimal::ZERO {
        return Err(invalid("capital"));
    }
    if !table.keys().any(|k| k != "enabled") {
        return Err(invalid("params"));
    }
    let tried: Vec<_> = canonical_sets(sets)?.into_iter().collect();
    let own = table_set(table).and_then(|s| canonical(&s).ok());
    if !own.is_some_and(|(text, _)| tried.iter().any(|(t, _)| *t == text)) {
        return Err(invalid("params"));
    }
    Ok(tried)
}

/// What differs between a plain run and a walk-forward; `Assembly::run_input` adds the rest.
struct Outcome {
    kind: RunKind,
    params_text: String,
    universe: UniverseSpec,
    cost_basis: CostBasis,
    charges: ChargesRange,
    trials: u32,
    folds: Vec<FoldRow>,
    pooled: Pooled,
}

/// What a walk-forward's runs leave behind for the record and its provenance (slice 15a).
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
/// is not visible here: `Assembly::walk_forward` refuses an entry a warm-up bar signalled.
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
