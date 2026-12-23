//! Rolling walk-forward (policy `docs/strategy/F9-backtest-policy.md` sections 3 and 4).
//!
//! Folds are calendar-month windows over the bars, starting after `warmup_bars`: in-sample (IS)
//! then out-of-sample (OOS), stepping by `step_months` (never below the OOS length), so OOS windows
//! never overlap and no OOS bar is ever inside an IS slice. Per fold, each parameter set runs over
//! the IS slice only; only a set that clears the IS bar can be chosen and run over the OOS slice.
//! The caller's closure builds a fresh strategy, `RunSpec` and `GatePolicy` for every window (a
//! policy's counters are stale on reuse). Each window is a fresh run, so indicators are rebuilt per
//! window: a 6-month OOS window is about 125 daily bars, shorter than the 250-bar `warmup_bars`, so
//! a strategy that needs more history than that trades nothing in OOS (a known limit; the run shows
//! it as a thin fold).
//!
//! G01 evidence for an OOS fold is `measurement_evidence` of the chosen set's IS metrics: same
//! costs and slippage, window strictly before the first OOS decision bar. IS runs get `None`
//! evidence: they use a selection-only policy the caller supplies, never the OOS gate; IS metrics
//! are only for selection and for the OOS evidence figures, and IS trades are never pooled. A
//! looser IS policy inflates those figures (slice 7 defines it as the real `GatePolicy`).
//!
//! Selection: max IS net P&L among sets clearing the IS bar (profit factor with the trial penalty,
//! and expectancy); ties go to the lowest index. A thin IS pick cannot pass the G01 trade-count
//! evidence in OOS, and no extra minimum-trades rule exists beyond it. A fold where no set clears
//! the bar is skipped (`skipped_in_is`) and does not count toward `min_folds`. The trial count is
//! the distinct sets declared in `WfParams::sets`.

use std::ops::Range;

use bazaar_core::backtest_run;
use bazaar_core::candle::Candle;
use bazaar_risk::config::GateConfig;
use bazaar_risk::rules::inputs::{CostBasis, EvidenceInputs, InstrumentBasis};
use bazaar_risk::types::Tri;
use chrono::{Days, Months, NaiveDate};
use rust_decimal::Decimal;

use crate::config::BacktestConfig;
use crate::cost::CostModel;
use crate::engine::RunOutput;
use crate::fill::trade_date;
use crate::foldvote::{FoldVote, vote};
use crate::gate_policy::{EventsFor, GateEnv};
use crate::metrics::{Assessment, Metrics, RunFacts, assess};
use crate::provenance::ChargesEvidence;
use crate::types::{BacktestError, ChargeBreakdown, HistoryPolicy, Trade};

/// What the provenance records about the gate's evidence in a walk-forward run.
pub const GATE_EVIDENCE: &str = "chosen-candidate IS window; walk_forward_pass assumed true \
    (measurement context only; the verdict comes from pooled OOS trades)";

/// Which slice a run is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Window {
    /// The in-sample slice (candidate selection; no gate evidence).
    InSample,
    /// The out-of-sample slice (only the chosen set; gate evidence from IS).
    OutOfSample,
}

/// One fold as bar index ranges: `is` ends where `oos` starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fold {
    /// In-sample bar indices.
    pub is: Range<usize>,
    /// Out-of-sample bar indices (never overlaps another fold's OOS).
    pub oos: Range<usize>,
}

/// One parameter set tried in IS: a strategy id and its parameters in a stable text form.
/// Two sets with the same `(id, params)` are the same trial.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamSet {
    /// Strategy id.
    pub id: String,
    /// Canonical parameter text.
    pub params: String,
}

/// The distinct sets in first-seen order. The closure's candidate index and
/// `WalkForwardResult::param_sets` both refer to this list.
#[must_use]
pub fn distinct_sets(sets: &[ParamSet]) -> Vec<ParamSet> {
    let mut out: Vec<ParamSet> = Vec::new();
    for s in sets {
        if !out.contains(s) {
            out.push(s.clone());
        }
    }
    out
}

/// One window's bars: the window itself (what the slice derefs to) preceded by history-only
/// warm-up bars. History is strictly before the window (for OOS it includes the IS bars, which
/// are past data); a run must give it to the engine as `RunSpec::warmup`, so strategies see it
/// but nothing is traded on it.
#[derive(Debug, Clone, Copy)]
pub struct WindowBars<'a> {
    all: &'a [Candle],
    warmup: usize,
}

impl<'a> WindowBars<'a> {
    /// The window's own bars preceded by `warmup` history bars (`all` is history then window).
    #[must_use]
    pub const fn new(all: &'a [Candle], warmup: usize) -> Self {
        Self { all, warmup }
    }

    /// History and window together: `RunSpec::bars`.
    #[must_use]
    pub const fn with_history(&self) -> &'a [Candle] {
        self.all
    }

    /// Number of leading history-only bars: `RunSpec::warmup`.
    #[must_use]
    pub const fn warmup(&self) -> usize {
        self.warmup
    }
}

impl std::ops::Deref for WindowBars<'_> {
    type Target = [Candle];

    fn deref(&self) -> &[Candle] {
        self.all.get(self.warmup..).unwrap_or(&[])
    }
}

/// Builds and runs one window: `(window, index into the distinct sets, that window's bars with
/// its warm-up history, evidence)`. `evidence` is `Some` for OOS only. The closure must read
/// nothing but the bars it is given (it can capture the full series; the caller-side leak test is
/// the guard).
pub type RunWindow<'a> = dyn FnMut(
        Window,
        usize,
        &WindowBars<'_>,
        Option<EvidenceInputs>,
    ) -> Result<RunOutput, BacktestError>
    + 'a;

/// Inputs outside the bars and config.
#[derive(Debug, Clone, Copy)]
pub struct WfParams<'a> {
    /// Starting capital of each window's run.
    pub capital: Decimal,
    /// Every parameter set the closure may run in IS. Duplicates count once; the distinct count is
    /// the trial count (the closure must run exactly these sets, nothing hidden behind an index).
    pub sets: &'a [ParamSet],
    /// The cost model of the runs; `costs_approximate` comes from its check of the pooled OOS legs, never the caller.
    pub cost: CostModel<'a>,
    /// Lot and tick basis of the run (from its assembly); G01 evidence carries it, never a constant.
    pub instrument_basis: backtest_run::InstrumentBasis,
}

/// One fold's outcome.
#[derive(Debug, Clone, PartialEq)]
pub struct FoldResult {
    /// Index of the chosen set (best IS net P&L among sets clearing the IS bar; if none clears,
    /// the best IS net P&L overall, shown but not run OOS).
    pub chosen: usize,
    /// The chosen set's IS metrics.
    pub is: Metrics,
    /// `None` when no set cleared the IS bar and no OOS run was made.
    pub oos: Option<Metrics>,
    /// No set cleared the IS bar, so there is no OOS run. Slice 7's profitable-fold vote must count
    /// these as failures, never drop them from the denominator.
    pub skipped_in_is: bool,
    /// Meaningful only when `oos` is `Some`: fewer R trades than `thin_fold_trades` (shown, left
    /// out of the profitable-folds vote). Always false for a skipped fold.
    pub thin: bool,
}

/// Pooled OOS metrics. No drawdown: fold equity curves restart at capital, so a chained curve
/// (slice 7) is needed and a zero would be a fabricated number.
#[derive(Debug, Clone, PartialEq)]
pub struct PooledMetrics {
    /// Pooled OOS trades.
    pub trades: u32,
    /// Trades with an R multiple.
    pub r_trades: u32,
    /// Net P&L after costs and slippage.
    pub net_pnl: Decimal,
    /// Pooled profit factor (`None` with no losing trade).
    pub profit_factor: Option<Decimal>,
    /// Pooled mean R (`None` with no R trades).
    pub expectancy_r: Option<Decimal>,
}

/// The whole walk-forward run.
#[derive(Debug, Clone, PartialEq)]
pub struct WalkForwardResult {
    /// One entry per fold, including those skipped in IS.
    pub folds: Vec<FoldResult>,
    /// Pooled OOS trades (only folds with an OOS run).
    pub oos_trades: Vec<Trade>,
    /// Pooled OOS metrics, without drawdown.
    pub pooled: PooledMetrics,
    /// Label and the partial bar (`folds` counts only folds with an OOS run).
    pub assessment: Assessment,
    /// OOS/IS ratio, profitable-fold vote (skipped folds count as failures) and the
    /// single-fold check.
    pub vote: FoldVote,
    /// Declared prior trials plus the distinct sets of this run.
    pub trials: u32,
    /// The distinct parameter sets tried (the closure's candidate index points into this).
    pub param_sets: Vec<ParamSet>,
    /// Provenance text on the gate evidence assumption.
    pub gate_evidence: &'static str,
}

/// From the run's cost model, never a constant or the caller.
fn run_cost_basis(cost: &CostModel<'_>) -> CostBasis {
    CostBasis::from(match cost.policy() {
        HistoryPolicy::Strict => backtest_run::CostBasis::Dated,
        HistoryPolicy::LatestForAll => backtest_run::CostBasis::Approximate,
    })
}

/// G01 evidence for measuring a candidate in the OOS window from its IS metrics.
///
/// `walk_forward_pass` is set `Known(true)` HERE and nowhere else: it is measurement context only
/// (an OOS fold cannot pass a walk-forward it is part of). The real verdict is computed after the
/// fact from pooled OOS trades (policy section 3), never from this flag. Crate-private on purpose:
/// never reuse this for a live or scanner gate. Unmeasurable figures stay `Unknown`, so the gate
/// fails closed. The IS trade count is passed as `oos_trades`, so a G01 rejection line reading
/// "N out-of-sample trades" counts IS trades here.
#[must_use]
pub(crate) fn measurement_evidence(
    is: &Metrics,
    basis: CostBasis,
    instrument: InstrumentBasis,
) -> EvidenceInputs {
    EvidenceInputs {
        oos_trades: Tri::Known(is.r_trades),
        profit_factor: is.profit_factor.map_or(Tri::Unknown, Tri::Known),
        expectancy_r: is.expectancy_r.map_or(Tri::Unknown, Tri::Known),
        walk_forward_pass: Tri::Known(true),
        cost_basis: Tri::Known(basis),
        instrument_basis: Tri::Known(instrument),
    }
}

/// The evidence an IS run is gated with: the G01 leg passes by construction (maximal figures, no
/// threshold literal here), so IS runs measure the strategy under every OTHER gate rule. It is a
/// selection-only policy: IS trades are never pooled and never reach a verdict. Never reuse it.
/// Only G01 reads these fields (a test runs the real gate on them); if another rule ever reads
/// the evidence, these sentinels must be revisited.
fn selection_evidence(basis: CostBasis, instrument: InstrumentBasis) -> EvidenceInputs {
    EvidenceInputs {
        oos_trades: Tri::Known(u32::MAX),
        profit_factor: Tri::Known(Decimal::MAX),
        expectancy_r: Tri::Known(Decimal::MAX),
        walk_forward_pass: Tri::Known(true),
        cost_basis: Tri::Known(basis),
        instrument_basis: Tri::Known(instrument),
    }
}

/// The gate environment for one window: the intended path for a walk-forward closure to get its
/// evidence (the 7b runner must use it, so no caller picks a looser policy). IS gets the selection-only evidence (any `evidence` argument is
/// ignored); OOS must be given the evidence the engine computed from the chosen set's IS window.
///
/// # Errors
/// `Invalid` for an OOS window without evidence.
pub(crate) fn window_env(
    window: Window,
    evidence: Option<EvidenceInputs>,
    basis: CostBasis,
    instrument: InstrumentBasis,
    sector: String,
    events: EventsFor<'_>,
) -> Result<GateEnv<'_>, BacktestError> {
    let evidence = match (window, evidence) {
        (Window::InSample, _) => selection_evidence(basis, instrument),
        (Window::OutOfSample, Some(e)) => e,
        (Window::OutOfSample, None) => {
            return Err(BacktestError::Invalid(
                "OOS window needs gate evidence".into(),
            ));
        }
    };
    Ok(GateEnv::issued(evidence, sector, events))
}

/// The refusal of a window run the engine did not stamp under its runner-issued env (AC-115).
pub(crate) const NOT_GATED: &str = "window run not gated";

/// `out` when the engine stamped exactly it under the env whose identity is `id`, at the
/// runner's `capital`, with every trade inside the `window` bars it was given (QUAN-417-1).
///
/// # Errors
/// `Invalid(NOT_GATED)` otherwise: hand-built, edited after the run, run under another policy,
/// spec or gate config, under another window's or member's env, at another capital, or on
/// other bars than the window's. A gated run whose stamp records another slippage multiplier
/// than `expected` is `SlippageMultiplierMismatch` naming `w` (AC-118).
pub(crate) fn gated(
    id: Option<u64>,
    capital: Decimal,
    (w, expected): (Window, Decimal),
    window: &[Candle],
    out: RunOutput,
) -> Result<RunOutput, BacktestError> {
    let day = |b: &Candle| trade_date(b.close_time());
    let (first, last) = (window.first().map(day), window.last().map(day));
    let inside = out.trades.iter().all(|t| {
        first.is_some_and(|f| t.entry.leg.trade_date >= f)
            && last.is_some_and(|l| t.exit.leg.trade_date <= l)
    });
    match out.stamped_for(id) {
        Some(m) if out.capital == capital && inside && m == expected => Ok(out),
        Some(stamped) if out.capital == capital && inside => {
            Err(BacktestError::SlippageMultiplierMismatch {
                window: w,
                expected,
                stamped,
            })
        }
        _ => Err(BacktestError::Invalid(NOT_GATED.into())),
    }
}

fn first_at_or_after(bars: &[Candle], day: NaiveDate) -> usize {
    bars.partition_point(|b| trade_date(b.close_time()) < day)
}

/// # Errors
/// `Invalid` when the bars are not strictly increasing in time.
fn check_increasing(bars: &[Candle]) -> Result<(), BacktestError> {
    if bars
        .windows(2)
        .any(|p| p[0].close_time() >= p[1].close_time())
    {
        return Err(BacktestError::Invalid(
            "bars must be strictly increasing in time".into(),
        ));
    }
    Ok(())
}

/// The rolling folds over `bars`, starting at `bars[warmup_bars]`. Only whole windows count: a
/// fold whose OOS calendar window runs past the last bar's date is dropped (so a window ending on
/// a weekend or holiday after the last bar loses its fold: conservative).
///
/// # Errors
/// `Invalid` when the step is below the OOS length (OOS windows would overlap) or the bars are not
/// strictly increasing in time.
pub fn split(bars: &[Candle], cfg: &BacktestConfig) -> Result<Vec<Fold>, BacktestError> {
    let w = &cfg.walk_forward;
    if w.step_months < w.out_of_sample_months || w.step_months == 0 {
        return Err(BacktestError::Invalid(
            "walk-forward step must be at least the OOS length".into(),
        ));
    }
    check_increasing(bars)?;
    let warm = usize::try_from(w.warmup_bars).unwrap_or(usize::MAX);
    let (Some(first), Some(last)) = (bars.get(warm), bars.last()) else {
        return Ok(Vec::new());
    };
    let (start, end) = (
        trade_date(first.close_time()),
        trade_date(last.close_time()),
    );
    let mut folds = Vec::new();
    for k in 0_u32.. {
        let at =
            |months: Option<u32>| months.and_then(|m| start.checked_add_months(Months::new(m)));
        let off = k.checked_mul(w.step_months);
        let is_start = at(off);
        let is_end = at(off.and_then(|o| o.checked_add(w.in_sample_months)));
        let oos_end = at(off
            .and_then(|o| o.checked_add(w.in_sample_months))
            .and_then(|o| o.checked_add(w.out_of_sample_months)));
        // The OOS window must lie fully inside the data (its last day is the day before `oos_end`).
        let (Some(a), Some(b), Some(c)) = (is_start, is_end, oos_end) else {
            break;
        };
        if c.checked_sub_days(Days::new(1)).is_none_or(|d| d > end) {
            break;
        }
        let (i0, i1, i2) = (
            first_at_or_after(bars, a),
            first_at_or_after(bars, b),
            first_at_or_after(bars, c),
        );
        folds.push(Fold {
            is: i0..i1,
            oos: i1..i2,
        });
    }
    Ok(folds)
}

/// The window `r` with up to `warmup_bars` bars of history before it.
fn window<'a>(
    bars: &'a [Candle],
    r: &Range<usize>,
    warmup_bars: usize,
) -> Result<WindowBars<'a>, BacktestError> {
    let hist = warmup_bars.min(r.start);
    let all = bars
        .get(r.start - hist..r.end)
        .ok_or_else(|| BacktestError::Invalid("fold range outside the bars".into()))?;
    Ok(WindowBars::new(all, hist))
}

/// Distinct market-trend tags with at least `min_per_regime` trades each (config
/// `evidence.min_trades_per_regime`: one trade does not make a regime). Derived from the
/// engine's per-trade tags (the trend on the entry decision's bar), not from a caller-supplied
/// count; the tags are only as trustworthy as the closure that ran the engine (as `Trade.regime`
/// says). Trades without a settled trend add nothing.
#[must_use]
pub fn regimes_covered(trades: &[Trade], min_per_regime: u32) -> u32 {
    let mut counts: std::collections::BTreeMap<&str, u32> = std::collections::BTreeMap::new();
    for tag in trades.iter().filter_map(|t| t.regime.as_deref()) {
        let n = counts.entry(tag).or_insert(0);
        *n = n.saturating_add(1);
    }
    let n = counts.values().filter(|&&c| c >= min_per_regime).count();
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The trial count and the profit factor a set must reach with that many trials.
fn trial_bar(cfg: &BacktestConfig, sets: usize) -> Result<(u32, Decimal), BacktestError> {
    let trials = u32::try_from(sets).map_err(|_| BacktestError::Overflow("parameter set count"))?;
    let pf = cfg
        .evidence
        .min_profit_factor
        .checked_add(cfg.trials.profit_factor_penalty(trials))
        .ok_or(BacktestError::Overflow("required profit factor"))?;
    Ok((trials, pf))
}

fn bar_met(cfg: &BacktestConfig, m: &Metrics, required_pf: Decimal) -> bool {
    m.profit_factor.is_some_and(|pf| pf >= required_pf)
        && m.expectancy_r
            .is_some_and(|e| e >= cfg.evidence.min_expectancy_r)
}

/// Max net P&L among the entries (optionally only those clearing the bar); ties: lowest index.
fn pick(all: &[(usize, Metrics)], keep: impl Fn(&Metrics) -> bool) -> Option<&(usize, Metrics)> {
    let mut best: Option<&(usize, Metrics)> = None;
    for e in all {
        if keep(&e.1) && best.is_none_or(|b| e.1.net_pnl > b.1.net_pnl) {
            best = Some(e);
        }
    }
    best
}

/// Run every fold through `run`. See the module doc for the flow.
///
/// # Errors
/// `Invalid` for no parameter sets, a bad step or unsorted bars; any error from `run`; `Overflow`.
pub fn walk_forward(
    cfg: &BacktestConfig,
    bars: &[Candle],
    p: &WfParams<'_>,
    run: &mut RunWindow<'_>,
) -> Result<WalkForwardResult, BacktestError> {
    let sets = distinct_sets(p.sets);
    if sets.is_empty() {
        return Err(BacktestError::Invalid("at least one parameter set".into()));
    }
    let (trials, required_pf) = trial_bar(cfg, sets.len())?;
    let folds = split(bars, cfg)?;
    let warm = usize::try_from(cfg.walk_forward.warmup_bars).unwrap_or(usize::MAX);
    let (mut results, mut pooled) = (Vec::new(), Vec::new());
    for fold in &folds {
        let is_bars = window(bars, &fold.is, warm)?;
        let oos_bars = window(bars, &fold.oos, warm)?;
        let mut all: Vec<(usize, Metrics)> = Vec::new();
        for c in 0..sets.len() {
            let out = run(Window::InSample, c, &is_bars, None)?;
            all.push((
                c,
                Metrics::from_trades(&out.trades, p.capital, &out.equity)?,
            ));
        }
        let met = pick(&all, |m| bar_met(cfg, m, required_pf));
        let Some((chosen, is)) = met.or_else(|| pick(&all, |_| true)).cloned() else {
            continue;
        };
        let oos = if met.is_some() {
            let ev = Some(measurement_evidence(
                &is,
                run_cost_basis(&p.cost),
                p.instrument_basis.into(),
            ));
            let out = run(Window::OutOfSample, chosen, &oos_bars, ev)?;
            let m = Metrics::from_trades(&out.trades, p.capital, &out.equity)?;
            pooled.extend(out.trades);
            Some(m)
        } else {
            None
        };
        let thin = oos
            .as_ref()
            .is_some_and(|m| m.r_trades < cfg.walk_forward.thin_fold_trades);
        results.push(FoldResult {
            chosen,
            is,
            skipped_in_is: oos.is_none(),
            oos,
            thin,
        });
    }
    let (vote, assessment, pooled_metrics) = summarize(cfg, p, &results, &pooled, trials)?;
    Ok(WalkForwardResult {
        vote,
        folds: results,
        oos_trades: pooled,
        assessment,
        pooled: pooled_metrics,
        trials: cfg.trials.total_trials(trials),
        param_sets: sets,
        gate_evidence: GATE_EVIDENCE,
    })
}

/// The vote, label and pooled figures of a run's folds and pooled OOS trades.
fn summarize(
    cfg: &BacktestConfig,
    p: &WfParams<'_>,
    results: &[FoldResult],
    pooled: &[Trade],
    trials: u32,
) -> Result<(FoldVote, Assessment, PooledMetrics), BacktestError> {
    let all_m = Metrics::from_trades(pooled, p.capital, &[])?;
    let ran = results.iter().filter(|f| f.oos.is_some()).count();
    // ADR 0004 decision 1: the pooled OOS legs decide, never the policy alone. Every leg is
    // checked (no short-circuit), so a lookup error always surfaces.
    let off_date = pooled
        .iter()
        .flat_map(|t| [&t.entry.leg, &t.exit.leg])
        .try_fold(false, |any, leg| {
            Ok::<_, BacktestError>(p.cost.leg_is_approximate(leg)? | any)
        })?;
    let facts = RunFacts {
        folds: u32::try_from(ran).map_err(|_| BacktestError::Overflow("fold count"))?,
        regimes: regimes_covered(pooled, cfg.evidence.min_trades_per_regime),
        costs_approximate: off_date,
        trials_in_run: trials,
    };
    let metrics = PooledMetrics {
        trades: all_m.trades,
        r_trades: all_m.r_trades,
        net_pnl: all_m.net_pnl,
        profit_factor: all_m.profit_factor,
        expectancy_r: all_m.expectancy_r,
    };
    Ok((vote(cfg, results)?, assess(cfg, &all_m, &facts)?, metrics))
}

/// Builds and runs one window with the gate environment the runner made for it: `(window, index
/// into the distinct sets, that window's bars preceded by its history-only warm-up, gate env)`. The env is `window_env`'s, so no caller picks its own evidence.
pub type GatedRun<'a> =
    dyn FnMut(Window, usize, &WindowBars<'_>, GateEnv<'_>) -> Result<RunOutput, BacktestError> + 'a;

/// [`walk_forward`] with the gate environments built here (via `window_env`) and the charged legs
/// of EVERY run collected: IS runs of all candidates and the OOS runs. The returned
/// [`ChargesEvidence`] is the verified range (and the cost model's history policy) over all of them, so a rate set only an IS run used still
/// counts (QUAN-93-3). A run with no legs says no charges were levied. Every run's `GatePolicy`
/// must hold a config equal to `gate` and judge the very spec it runs, at `p.capital`. This is the
/// base pass: every run must be stamped at slippage multiplier 1 (AC-118).
///
/// # Errors
/// As [`walk_forward`], plus `SlippageMultiplierMismatch` for a run stamped at another
/// multiplier, a missing rate, GST or DP table for any leg, and `Invalid` when a
/// trade's recorded charges differ from what `p.cost` charges that leg (the closure's engine was
/// built from another cost model: QUAN-99-3). The depository charge is stateful per run, so it is NOT
/// rechecked: a closure engine built from a cost model with a different `[dp]` table passes.
pub fn walk_forward_gated(
    cfg: &BacktestConfig,
    gate: &GateConfig,
    bars: &[Candle],
    p: &WfParams<'_>,
    sector: &str,
    events: EventsFor<'_>,
    run: &mut GatedRun<'_>,
) -> Result<(WalkForwardResult, ChargesEvidence), BacktestError> {
    // Running range merged per run: no leg is kept (CR-94-2).
    let mut range: Option<(NaiveDate, NaiveDate)> = None;
    let basis = run_cost_basis(&p.cost);
    let instr = p.instrument_basis.into();
    let result = walk_forward(cfg, bars, p, &mut |w, c, b, ev| {
        let env = window_env(w, ev, basis, instr, sector.to_owned(), events)?.under(gate);
        let id = env.identity();
        let out = gated(id, p.capital, (w, Decimal::ONE), b, run(w, c, b, env)?)?;
        range = merge_range(range, checked_range(&p.cost, &out)?);
        Ok(out)
    })?;
    let used = ChargesEvidence::from_range(&p.cost, range);
    Ok((result, used))
}

/// Verifies every leg's recorded charges against `cost` (QUAN-99-3) and returns the verified-on
/// range of the rate sets the run's legs used.
pub(crate) fn checked_range(
    cost: &CostModel<'_>,
    out: &RunOutput,
) -> Result<Option<(NaiveDate, NaiveDate)>, BacktestError> {
    for fill in out.trades.iter().flat_map(|t| [&t.entry, &t.exit]) {
        let want = cost.charges_excl_dp(&fill.leg)?;
        let got = ChargeBreakdown {
            dp: Decimal::ZERO,
            ..fill.charges
        };
        if got != want {
            return Err(BacktestError::Invalid(format!(
                "{}: recorded charges differ from the runner's cost model (the run's engine \
                 must be built from the same CostModel)",
                fill.leg.symbol
            )));
        }
    }
    cost.used_verified_range(out.trades.iter().flat_map(|t| [&t.entry.leg, &t.exit.leg]))
}

/// Widens a running verified-on range by another run's.
pub(crate) fn merge_range(
    a: Option<(NaiveDate, NaiveDate)>,
    b: Option<(NaiveDate, NaiveDate)>,
) -> Option<(NaiveDate, NaiveDate)> {
    match (a, b) {
        (Some((l, h)), Some((lo, hi))) => Some((l.min(lo), h.max(hi))),
        (x, None) | (None, x) => x,
    }
}

pub mod pooled;
pub mod pooled_gated;
pub mod stress;

#[cfg(test)]
mod tests;
