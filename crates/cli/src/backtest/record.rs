//! The plain run record (F9E slice 15a4, BZ-105a part b2): the one place outside the store's row
//! decode that builds a `BacktestRunInput`, and only through `BacktestRunRecord::new` (AC-45,
//! AC-79). Every derived field comes from the assembly or the legs, never from the caller:
//! params text and hash from the strategy table (AC-56b), cost basis from the legs (AC-15),
//! instrument basis from the assembly (AC-84), kind `Plain` and verdict `NotAssessed` (a plain
//! run is never evidence). Nothing is stored here; the insert is slice 15b1.
//!
//! A walk-forward (slice 15a) yields a `WalkForwardDraft`, never a record (AC-90, RG-280-1);
//! [`seal`] alone turns it into one, through `BacktestRunRecord::new_walk_forward` (slice 16b2,
//! AC-91, AC-117). The seal takes the `Assessed` that `bazaar_backtest::verdict::build_verdict`
//! returned, never a bare `Verdict`, assesses the draft itself with the draft's own config and
//! figures, and refuses an `Assessed` that is not of exactly those inputs.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};

use bazaar_backtest::engine::{LotSkip, RunOutput};
use bazaar_backtest::gate_policy::{EventsFor, GateEnv};
use bazaar_backtest::ledger::max_drawdown;
use bazaar_backtest::metrics::Metrics;
use bazaar_backtest::provenance::hash_hex;
use bazaar_backtest::verdict::{Assessed, FingerprintCheck, build_verdict};
use bazaar_backtest::walkforward::pooled::PooledWalkForwardResult;
use bazaar_backtest::walkforward::stress::stress_pass_gated;
use bazaar_backtest::walkforward::{ParamSet, WfParams, Window, WindowBars, walk_forward_gated};
use bazaar_backtest::{BacktestError, CostModel, DpLedger, Leg, Trade};
use bazaar_core::backtest_run::{
    BacktestRunInput, BacktestRunRecord, ChargesRange, CostBasis, FoldRow, InstrumentRow,
    MAX_LABEL_LEN, Pooled, RunInterval, RunKind, RunRecordError, UniverseSource, Verdict,
    WorstDrawdown,
};
use bazaar_core::candle::Candle;
use bazaar_core::clock::Clock;
use bazaar_core::evidence::UniverseBasis;
use bazaar_core::segment::Segment;
use bazaar_risk::rules::inputs::EventFlags;
use bazaar_strategies::canonical_params_text;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use thiserror::Error;

use super::params::{canonical, canonical_sets};
use super::{AssembleError, Assembly, WalkForwardDraft, params_sha256, trade_date};

/// A walk-forward draft and the provenance printed beside it (slice 15b prints both lists).
/// Fields are private so no caller swaps in another draft (SEC-370-1).
#[derive(Debug)]
pub struct WalkForwardAssembled {
    draft: WalkForwardDraft,
    snapshot_dates: Vec<NaiveDate>,
    lot_skips: Vec<LotSkip>,
    stress_lot_skips: Vec<LotSkip>,
    tried_params: String,
}

impl WalkForwardAssembled {
    /// The unassessed run, keyed by the strategy table (AC-89); never a record (AC-90).
    #[must_use]
    pub const fn draft(&self) -> &WalkForwardDraft {
        &self.draft
    }
    /// The draft itself, for [`seal`] (which takes it by value: one walk-forward, one record).
    #[must_use]
    pub fn into_draft(self) -> WalkForwardDraft {
        self.draft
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
    /// Entries the stress pass skipped for a lot change, in fold order: its sample can be
    /// smaller than the base pass's (RISK-422-4).
    #[must_use]
    pub fn stress_lot_skips(&self) -> &[LotSkip] {
        &self.stress_lot_skips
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

/// Why [`seal`] refused. No text shows a figure or a digest (QUAN-419-3).
#[derive(Error)]
pub enum SealError {
    /// The `Assessed` was built from other inputs than this draft's (config, pooled result,
    /// stress figure or cost basis).
    #[error("the assessment is not of this walk-forward draft")]
    AssessedNotForThisDraft,
    /// The `Assessed` (or the draft side) has no digest to compare: never accepted.
    #[error("the assessment cannot be tied to any inputs")]
    NoFingerprint,
    /// The record itself was refused.
    #[error(transparent)]
    Record(#[from] RunRecordError),
}

/// The variant's text only, so no `{:?}` shows more than `{}` (QUAN-419-3).
impl std::fmt::Debug for SealError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SealError({self})")
    }
}

/// Seals a walk-forward draft into its record (AC-91, AC-117). The verdict is the seal's own
/// `build_verdict` over the draft's own config, pooled result, stress figure and cost basis;
/// `assessed` must be of exactly those inputs. A failing draft seals as a Fail: failed trials
/// count. The creation time comes from `clock`. Once the fingerprint is `Same`, `assessed`'s
/// verdict equals the seal's own by construction (`build_verdict` is pure over the hashed
/// inputs); the own call stays so the stored verdict never comes from the caller's value.
///
/// # Errors
/// `NoFingerprint` when either side has no digest, `AssessedNotForThisDraft` when `assessed` was
/// built from any other input, `Record` when the record's own rules refuse.
pub fn seal(
    draft: WalkForwardDraft,
    assessed: &Assessed,
    clock: &dyn Clock,
) -> Result<BacktestRunRecord, SealError> {
    let (cfg, result, stress) = (&draft.config, &draft.result, draft.stress_expectancy_r);
    let basis = draft.input.cost_basis;
    match assessed.fingerprint_check(cfg, result, stress, basis) {
        FingerprintCheck::Same => {}
        FingerprintCheck::Differs => return Err(SealError::AssessedNotForThisDraft),
        FingerprintCheck::Missing => return Err(SealError::NoFingerprint),
    }
    let own = build_verdict(cfg, result, stress, basis);
    let mut input = draft.input;
    input.verdict = own.verdict().clone();
    Ok(BacktestRunRecord::new_walk_forward(input, clock)?)
}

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
    /// the universe; `InvalidRequest { field: "capital" }` for a capital of zero or less or not the
    /// one a run used (the drawdown is measured from it, as the ledger does); `InvalidRequest { field: "universe" }`
    /// for a named list whose members are not exactly the assembled stocks;
    /// `InvalidRequest { field: "trades" }` when a leg is another symbol's, off
    /// the range or a trading day, or not charged by this assembly's cost model (RISK-338-1), when
    /// a trade's net is not its gross less its legs' charges, or a sum overflows; `Backtest` when a leg has no rate row;
    /// `Record` naming the field `BacktestRunRecord::new` refused. No record on any error.
    pub fn plain_record(
        &self,
        strategy_id: &str,
        strategy_version: u32,
        strategy_table: &toml::Table,
        capital: Decimal,
        runs: &[(String, RunOutput)],
        clock: &dyn Clock,
    ) -> Result<BacktestRunRecord, AssembleError> {
        if capital <= Decimal::ZERO {
            return Err(AssembleError::InvalidRequest { field: "capital" });
        }
        // The drawdown is measured from the capital the runs started with (QUAN-396-10).
        if runs.iter().any(|(_, o)| o.capital != capital) {
            return Err(AssembleError::InvalidRequest { field: "capital" });
        }
        self.check_spec()?;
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
        let per_symbol: Vec<(&str, &RunOutput)> =
            runs.iter().map(|(s, o)| (s.as_str(), o)).collect();
        let (rows, worst) = self.rows_and_worst(capital, &per_symbol)?;
        let sum = |f: fn(&RunOutput) -> u32| {
            runs.iter()
                .try_fold(0_u32, |a, (_, o)| a.checked_add(f(o)))
                .ok_or(AssembleError::InvalidRequest { field: "trades" })
        };
        let skips = Skips {
            skipped: sum(|o| o.skipped)?,
            order_cap: sum(|o| o.order_cap_skips)?,
        };
        let outcome = Outcome {
            kind: RunKind::Plain,
            params_text,
            universe: self
                .universe_label(self.symbols.keys().cloned().collect::<Vec<_>>().join(",")),
            cost_basis: cost_basis(&cost, &legs)?,
            charges,
            trials: 1,
            folds: Vec::new(),
            pooled: pooled(&trades, skips, worst)?,
            rows,
        };
        let input = self.run_input(strategy_id, strategy_version, outcome);
        Ok(BacktestRunRecord::new(input, clock)?)
    }

    /// The one `BacktestRunInput` built from run results (AC-79, AC-84, AC-92): what the
    /// assembly itself knows plus `o`; the params hash is computed here from `o`'s text, never
    /// taken from a caller. The verdict is `NotAssessed`: nothing here assesses a run.
    fn run_input(&self, strategy_id: &str, strategy_version: u32, o: Outcome) -> BacktestRunInput {
        let universe_members: Vec<u64> = o.rows.iter().map(|r| r.token).collect();
        let canonical = universe_members
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(",");
        BacktestRunInput {
            universe_source: self.universe_source(),
            universe_members,
            universe_sha256: hash_hex(canonical.as_bytes()),
            universe_basis: UniverseBasis::CurrentMembers,
            instrument_rows: o.rows,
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
    /// did not judge (`window run not gated`: the runner refuses an output without the engine's
    /// gate stamp, AC-115; fewer calendar reads than entries is a second check, RISK-370-2).
    /// No draft on any error.
    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "agreed 15a signature; clock is used by the seal slice; one run, one flow"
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
        self.check_spec()?;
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
            &self.gate,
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
                let out = screened(out, bars, asked.get().saturating_sub(before))?;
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
                w.skipped = w
                    .skipped
                    .checked_add(out.skipped)
                    .ok_or(BacktestError::Overflow("skipped"))?;
                w.order_cap_skips = w
                    .order_cap_skips
                    .checked_add(out.order_cap_skips)
                    .ok_or(BacktestError::Overflow("order_cap_skips"))?;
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
        // AC-118: every OOS window again with its fold's chosen set at the config multiplier.
        let stress = stress_pass_gated(
            &self.config,
            &self.gate,
            &inputs.bars,
            &p,
            sector,
            &counted,
            &result,
            &mut |window, c, bars, env| {
                let set = tried.get(c).ok_or(BacktestError::Overflow("candidate"))?;
                let before = asked.get();
                let out = run(window, c, &set.1, bars, env).map_err(|e| {
                    w.failed.get_or_insert(e);
                    BacktestError::Invalid("a window run failed".into())
                })?;
                let out = screened(out, bars, asked.get().saturating_sub(before))?;
                w.note_legs(&cost, &out.trades)?;
                w.stress_lot_skips.extend_from_slice(&out.lot_skips);
                Ok(out)
            },
        );
        if let Some(e) = w.failed.take() {
            return Err(e);
        }
        let stress_expectancy_r = stress?;
        let token = u32::try_from(inputs.history.token()).map_err(|_| invalid("universe"))?;
        let tried_params: Vec<&str> = tried.iter().map(|(t, _)| t.as_str()).collect();
        let outcome =
            Outcome {
                kind: RunKind::WalkForward,
                params_text,
                universe: self.universe_label(symbol.to_owned()),
                rows: vec![
                    instrument_row(inputs.history.token(), &result.oos_trades)
                        .ok_or(invalid("trades"))?,
                ],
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
                pooled: pooled(
                    &result.oos_trades,
                    Skips {
                        skipped: w.skipped,
                        order_cap: w.order_cap_skips,
                    },
                    None,
                )?,
            };
        Ok(WalkForwardAssembled {
            draft: WalkForwardDraft {
                input: self.run_input(strategy_id, strategy_version, outcome),
                result: PooledWalkForwardResult::of_one(token, result)?,
                stress_expectancy_r,
                config: self.config.clone(),
            },
            snapshot_dates: w.dates.into_iter().collect(),
            lot_skips: w.lot_skips,
            stress_lot_skips: w.stress_lot_skips,
            tried_params: tried_params.join(";"),
        })
    }

    /// The record's universe label: the list's name when it is a config list, else `adhoc`.
    fn universe_label(&self, adhoc: String) -> String {
        self.universe_spec
            .as_ref()
            .map_or(adhoc, |u| u.name.clone())
    }

    /// Where the stock list came from: the resolved config list, else ad hoc. Every record's
    /// basis is `CurrentMembers`: no point-in-time list exists yet (AC-64).
    fn universe_source(&self) -> UniverseSource {
        self.universe_spec
            .as_ref()
            .map_or(UniverseSource::AdHoc, |u| UniverseSource::ConfigNamed {
                name: u.name.clone(),
            })
    }

    /// A named list is the record's list only when its members are exactly the assembled
    /// stocks (QUAN-396-1): the record's members come from the assembly, never the name.
    fn check_spec(&self) -> Result<(), AssembleError> {
        let Some(spec) = &self.universe_spec else {
            return Ok(());
        };
        let listed: BTreeSet<&str> = spec.symbols.iter().map(String::as_str).collect();
        let assembled: BTreeSet<&str> = self.symbols.keys().map(String::as_str).collect();
        if listed == assembled {
            Ok(())
        } else {
            Err(AssembleError::InvalidRequest { field: "universe" })
        }
    }

    /// One row per assembled stock, ascending by instrument token (every member has exactly one
    /// run, `MissingRun` refused earlier, so an empty row is a run with no trades), and for a
    /// plain run the stock with the worst drawdown, measured from `capital` as the ledger does.
    /// Two symbols sharing a token are refused: the list would not be distinct.
    fn rows_and_worst(
        &self,
        capital: Decimal,
        runs: &[(&str, &RunOutput)],
    ) -> Result<(Vec<InstrumentRow>, Option<WorstDrawdown>), AssembleError> {
        let bad = |field| AssembleError::InvalidRequest { field };
        let mut rows: BTreeMap<u64, InstrumentRow> = BTreeMap::new();
        let mut worst: Option<WorstDrawdown> = None;
        for (symbol, inputs) in &self.symbols {
            let token = inputs.history.token();
            let out = runs.iter().find(|(s, _)| s == symbol).map(|(_, o)| *o);
            let trades = out.map_or(&[][..], |o| o.trades.as_slice());
            let row = instrument_row(token, trades).ok_or(bad("trades"))?;
            if rows.insert(token, row).is_some() {
                return Err(bad("universe"));
            }
            let Some(o) = out.filter(|_| !trades.is_empty()) else {
                continue;
            };
            let d = max_drawdown(capital, &o.equity).map_err(|_| bad("trades"))?;
            if worst
                .as_ref()
                .is_none_or(|w| d.max_pct > w.max_drawdown_pct)
            {
                worst = Some(WorstDrawdown {
                    token,
                    max_drawdown: d.max_abs,
                    max_drawdown_pct: d.max_pct,
                });
            }
        }
        Ok((rows.into_values().collect(), worst))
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
    universe: String,
    cost_basis: CostBasis,
    charges: ChargesRange,
    trials: u32,
    folds: Vec<FoldRow>,
    pooled: Pooled,
    /// One row per stock, ascending by token: the record's stock list.
    rows: Vec<InstrumentRow>,
}

/// Signals not traded, and the part of them refused by the per-order cap.
#[derive(Clone, Copy)]
struct Skips {
    skipped: u32,
    order_cap: u32,
}

/// One stock's row: its trades, net after charges and summed R (trades with no R add nothing).
/// `None` on overflow.
fn instrument_row(token: u64, trades: &[Trade]) -> Option<InstrumentRow> {
    let mut net = Decimal::ZERO;
    let mut sum_r = Decimal::ZERO;
    for t in trades {
        net = net.checked_add(t.net_pnl)?;
        sum_r = sum_r.checked_add(t.r_multiple.unwrap_or(Decimal::ZERO))?;
    }
    Some(InstrumentRow {
        token,
        trades: u32::try_from(trades.len()).ok()?,
        net_after_charges: net,
        sum_r,
    })
}

/// What a walk-forward's runs leave behind for the record and its provenance (slice 15a).
#[derive(Default)]
struct Walked {
    skipped: u32,
    order_cap_skips: u32,
    in_sample_runs: usize,
    folds: Vec<FoldRow>,
    dates: BTreeSet<NaiveDate>,
    lot_skips: Vec<LotSkip>,
    stress_lot_skips: Vec<LotSkip>,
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

/// `out` when the gate judged each of its entries (no fewer calendar reads, `asked`, than
/// trades: RISK-370-2) and no entry filled on or before the window's first bar, which only a
/// warm-up bar's signal can (RISK-351-1). Base and stress windows alike.
fn screened(out: RunOutput, bars: &[Candle], asked: usize) -> Result<RunOutput, BacktestError> {
    if asked < out.trades.len() {
        return Err(BacktestError::Invalid("window run not gated".into()));
    }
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
    Ok(out)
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
fn pooled(
    trades: &[Trade],
    skips: Skips,
    worst_drawdown: Option<WorstDrawdown>,
) -> Result<Pooled, AssembleError> {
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
        distinct_entry_dates: u32::try_from(
            trades
                .iter()
                .map(|t| t.entry.leg.trade_date)
                .collect::<BTreeSet<_>>()
                .len(),
        )
        .map_err(|_| bad())?,
        skipped: skips.skipped,
        order_cap_skips: skips.order_cap,
        worst_drawdown,
    })
}

#[cfg(test)]
mod tests;
