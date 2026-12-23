//! Multi-instrument pooled walk-forward: one shared fold calendar, one parameter set per fold.
//!
//! The calendar is the union of every member's bar dates. A member's window is its own bars
//! between the fold's dates; one lacking bars is listed in `missing`, never padded. The IS bar is
//! checked on pooled metrics as in `walk_forward`; sets clearing it are ranked by summed R (never
//! rupees; ties: lowest index). The chosen set runs OOS for every member and the trades pool.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use bazaar_core::candle::Candle;
use bazaar_risk::rules::inputs::EvidenceInputs;
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;

use super::{
    FoldResult, GATE_EVIDENCE, ParamSet, PooledMetrics, WalkForwardResult, WfParams, Window,
    WindowBars, bar_met, check_increasing, distinct_sets, measurement_evidence, run_cost_basis,
    split, summarize, trial_bar, window,
};
use crate::config::BacktestConfig;
use crate::engine::RunOutput;
use crate::fill::trade_date;
use crate::foldvote::FoldVote;
use crate::metrics::{Assessment, Metrics};
use crate::types::{BacktestError, EquityPoint, Trade};

pub use super::pooled_gated::{GatedPooledRun, walk_forward_pooled_gated};

/// One member of the pool: unique token, sector (for the gate environment) and its own bars
/// (strictly increasing in time).
#[derive(Debug, Clone, Copy)]
pub struct PooledInstrument<'a> {
    pub token: u32,
    pub sector: &'a str,
    pub bars: &'a [Candle],
}

/// A member that lacks bars for part of a fold (IS or OOS window); never padded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingBars {
    pub token: u32,
    pub fold: usize,
}

/// One member's share of the pooled OOS trades (zeros when it made none): count, net P&L after
/// charges, and summed R (trades without an R multiple add nothing).
#[derive(Debug, Clone, PartialEq)]
pub struct InstrumentOosRow {
    pub token: u32,
    pub trades: u32,
    pub net_pnl: Decimal,
    pub sum_r: Decimal,
}

/// The pooled run: the first eight fields mean what they mean in `WalkForwardResult`, with IS
/// and OOS metrics and trades pooled over members (trades per fold in exit-time then token
/// order; `trials` counts distinct sets, not times the members).
#[derive(Debug, Clone, PartialEq)]
pub struct PooledWalkForwardResult {
    pub folds: Vec<FoldResult>,
    pub oos_trades: Vec<Trade>,
    pub pooled: PooledMetrics,
    pub assessment: Assessment,
    pub vote: FoldVote,
    pub trials: u32,
    pub param_sets: Vec<ParamSet>,
    pub gate_evidence: &'static str,
    /// Members lacking bars in a fold, fold then token order.
    pub missing: Vec<MissingBars>,
    /// One row per member in token order.
    pub per_instrument: Vec<InstrumentOosRow>,
    /// Distinct IST entry dates of the pooled OOS trades.
    pub distinct_entry_dates: u32,
}

/// Runs one member's window: `(index in the caller's member list, window, index into the distinct
/// sets, that member's window bars with warm-up, evidence)`. `evidence` is `Some` for OOS only.
pub type RunPooled<'a> = dyn FnMut(
        usize,
        Window,
        usize,
        &WindowBars<'_>,
        Option<EvidenceInputs>,
    ) -> Result<RunOutput, BacktestError>
    + 'a;

/// This member's bars between the calendar's dates for `r`, with its own warm-up history.
fn member_window<'a>(
    cal: &[Candle],
    bars: &'a [Candle],
    r: &Range<usize>,
    warm: usize,
) -> Result<WindowBars<'a>, BacktestError> {
    let at = |i: usize| {
        cal.get(i).map_or(bars.len(), |c| {
            bars.partition_point(|b| trade_date(b.close_time()) < trade_date(c.close_time()))
        })
    };
    window(bars, &(at(r.start)..at(r.end)), warm)
}

fn sum_r(trades: &[Trade]) -> Result<Decimal, BacktestError> {
    trades
        .iter()
        .filter_map(|t| t.r_multiple)
        .try_fold(Decimal::ZERO, Decimal::checked_add)
        .ok_or(BacktestError::Overflow("summed R"))
}

impl FoldResult {
    fn new(cfg: &BacktestConfig, chosen: usize, is: Metrics, oos: Option<Metrics>) -> Self {
        let thin = oos
            .as_ref()
            .is_some_and(|m| m.r_trades < cfg.walk_forward.thin_fold_trades);
        Self {
            chosen,
            is,
            skipped_in_is: oos.is_none(),
            oos,
            thin,
        }
    }
}

impl InstrumentOosRow {
    fn new(token: u32) -> Self {
        Self {
            token,
            trades: 0,
            net_pnl: Decimal::ZERO,
            sum_r: Decimal::ZERO,
        }
    }

    fn add(&mut self, t: &[Trade]) -> Result<(), BacktestError> {
        let n = u32::try_from(t.len()).map_err(|_| BacktestError::Overflow("OOS trades"))?;
        self.trades = (self.trades.checked_add(n)).ok_or(BacktestError::Overflow("OOS trades"))?;
        self.net_pnl = t
            .iter()
            .try_fold(self.net_pnl, |a, x| a.checked_add(x.net_pnl))
            .ok_or(BacktestError::Overflow("OOS net P&L"))?;
        self.sum_r =
            (self.sum_r.checked_add(sum_r(t)?)).ok_or(BacktestError::Overflow("summed R"))?;
        Ok(())
    }
}

impl PooledWalkForwardResult {
    /// One instrument's walk-forward as the result a verdict reads (AC-118): its folds, pooled
    /// OOS trades, figures, vote and trials unchanged; nothing missing; one row for `token`.
    ///
    /// # Errors
    /// `Overflow` when a count or sum overflows.
    pub fn of_one(token: u32, r: WalkForwardResult) -> Result<Self, BacktestError> {
        let mut row = InstrumentOosRow::new(token);
        row.add(&r.oos_trades)?;
        Ok(Self {
            distinct_entry_dates: entry_dates(&r.oos_trades)?,
            per_instrument: vec![row],
            missing: Vec::new(),
            folds: r.folds,
            oos_trades: r.oos_trades,
            pooled: r.pooled,
            assessment: r.assessment,
            vote: r.vote,
            trials: r.trials,
            param_sets: r.param_sets,
            gate_evidence: r.gate_evidence,
        })
    }
}

/// The fold's pooled equity curve: members' curves summed at every timestamp any of them has
/// (a member's last value carried forward, its capital before its first point), starting from
/// `capital` per member. Drawdown is measured on this, never left at zero.
///
/// A member with an empty curve adds no capital (it had no bars in the window). That cannot hide
/// a member that ran: the ledger records an equity point at every mark, so a run over non-empty
/// bars does not return an empty curve today.
fn combined_curve(
    capital: Decimal,
    curves: &[Vec<EquityPoint>],
) -> Result<(Decimal, Vec<EquityPoint>), BacktestError> {
    let ov = || BacktestError::Overflow("pooled equity");
    // Capital counts only members with points in the window (a member without bars adds none).
    let live = curves.iter().filter(|c| !c.is_empty()).count();
    let n = Decimal::from(u32::try_from(live.max(1)).map_err(|_| ov())?);
    let start = capital.checked_mul(n).ok_or_else(ov)?;
    let times: BTreeSet<_> = curves.iter().flatten().map(|e| e.time).collect();
    let mut cursor = vec![(0_usize, capital); curves.len()];
    let mut out = Vec::new();
    for time in times {
        let mut total = Decimal::ZERO;
        for (c, cur) in curves
            .iter()
            .zip(cursor.iter_mut())
            .filter(|(c, _)| !c.is_empty())
        {
            while let Some(e) = c.get(cur.0).filter(|e| e.time <= time) {
                cur.1 = e.equity;
                cur.0 += 1;
            }
            total = total.checked_add(cur.1).ok_or_else(ov)?;
        }
        out.push(EquityPoint {
            time,
            equity: total,
        });
    }
    Ok((start, out))
}

/// Metrics of the pooled trades on the summed curve; the starting capital is `capital` per member
/// that has points in the window.
fn pooled_metrics(
    trades: &[Trade],
    capital: Decimal,
    curves: &[Vec<EquityPoint>],
) -> Result<Metrics, BacktestError> {
    let (start, curve) = combined_curve(capital, curves)?;
    Metrics::from_trades(trades, start, &curve)
}

/// Member indices in token order; refuses an empty or repeated pool.
fn token_order(members: &[PooledInstrument<'_>]) -> Result<Vec<usize>, BacktestError> {
    let mut order: Vec<usize> = (0..members.len()).collect();
    order.sort_by_key(|&i| members[i].token);
    if order.is_empty() {
        return Err(BacktestError::PooledEmpty);
    }
    match order
        .windows(2)
        .find(|w| members[w[0]].token == members[w[1]].token)
    {
        Some(w) => Err(BacktestError::PooledDuplicateInstrument {
            token: members[w[0]].token,
        }),
        None => Ok(order),
    }
}

/// The shared calendar: every member's bars, one per close time, after each member's own order check.
fn calendar(members: &[PooledInstrument<'_>]) -> Result<Vec<Candle>, BacktestError> {
    members.iter().try_for_each(|m| check_increasing(m.bars))?;
    // Keyed by close time (sorted, one entry per time); only the distinct bars are copied out.
    let union: BTreeMap<_, &Candle> = members
        .iter()
        .flat_map(|m| m.bars.iter())
        .map(|c| (c.close_time(), c))
        .collect();
    Ok(union.into_values().cloned().collect())
}

fn entry_dates(trades: &[Trade]) -> Result<u32, BacktestError> {
    let dates: BTreeSet<_> = trades
        .iter()
        .map(|t| t.entry.bar_time.with_timezone(&Kolkata).date_naive())
        .collect();
    u32::try_from(dates.len()).map_err(|_| BacktestError::Overflow("entry dates"))
}

/// Run every fold for every member through `run`. See the module doc for the flow.
///
/// # Errors
/// `PooledEmpty`, `PooledDuplicateInstrument`; `Invalid` for no parameter sets, a bad step or a
/// member's unsorted bars; `PooledRun` (instrument, fold, window) when a member's run fails, with
/// no partial result; `Overflow`.
pub fn walk_forward_pooled(
    cfg: &BacktestConfig,
    members: &[PooledInstrument<'_>],
    p: &WfParams<'_>,
    run: &mut RunPooled<'_>,
) -> Result<PooledWalkForwardResult, BacktestError> {
    let order = token_order(members)?;
    let sets = distinct_sets(p.sets);
    if sets.is_empty() {
        return Err(BacktestError::Invalid("at least one parameter set".into()));
    }
    let (trials, required_pf) = trial_bar(cfg, sets.len())?;
    let cal = calendar(members)?;
    let warm = usize::try_from(cfg.walk_forward.warmup_bars).unwrap_or(usize::MAX);
    let (basis, instrument) = (run_cost_basis(&p.cost), p.instrument_basis.into());
    let mut rows: Vec<_> = order
        .iter()
        .map(|&i| members[i].token)
        .map(InstrumentOosRow::new)
        .collect();
    let (mut results, mut pooled, mut missing) = (Vec::new(), Vec::new(), Vec::new());
    for (k, fold) in split(&cal, cfg)?.iter().enumerate() {
        let mut wins = Vec::new();
        for &i in &order {
            let (is_w, oos_w) = (
                member_window(&cal, members[i].bars, &fold.is, warm)?,
                member_window(&cal, members[i].bars, &fold.oos, warm)?,
            );
            if is_w.len() < fold.is.len() || oos_w.len() < fold.oos.len() || oos_w.is_empty() {
                missing.push(MissingBars {
                    token: members[i].token,
                    fold: k,
                });
            }
            wins.push((i, is_w, oos_w));
        }
        // Every member's trades for one window and candidate, in token order.
        let mut go = |w: Window, c: usize, ev: Option<EvidenceInputs>| {
            wins.iter()
                .map(|(i, is_w, oos_w)| {
                    let bars = if w == Window::InSample { is_w } else { oos_w };
                    if bars.is_empty() {
                        return Ok((Vec::new(), Vec::new()));
                    }
                    run(*i, w, c, bars, ev)
                        .map(|o| (o.trades, o.equity))
                        .map_err(|e| BacktestError::PooledRun {
                            token: members[*i].token,
                            fold: k,
                            window: w,
                            source: Box::new(e),
                        })
                })
                .collect::<Result<Vec<(Vec<Trade>, Vec<EquityPoint>)>, BacktestError>>()
        };
        let mut all = Vec::new();
        for c in 0..sets.len() {
            let (parts, curves): (Vec<_>, Vec<_>) =
                go(Window::InSample, c, None)?.into_iter().unzip();
            let trades: Vec<Trade> = parts.concat();
            all.push((
                c,
                pooled_metrics(&trades, p.capital, &curves)?,
                sum_r(&trades)?,
            ));
        }
        let best = |keep: &dyn Fn(&Metrics) -> bool| {
            all.iter()
                .filter(|e| keep(&e.1))
                .reduce(|b, e| if e.2 > b.2 { e } else { b })
        };
        let met = best(&|m| bar_met(cfg, m, required_pf));
        let Some((chosen, is, _)) = met.or_else(|| best(&|_| true)).cloned() else {
            continue;
        };
        let oos = if met.is_some() {
            let ev = measurement_evidence(&is, basis, instrument);
            let (per, curves): (Vec<_>, Vec<_>) = go(Window::OutOfSample, chosen, Some(ev))?
                .into_iter()
                .unzip();
            rows.iter_mut()
                .zip(&per)
                .try_for_each(|(row, t)| row.add(t))?;
            let mut fold_trades = per.concat();
            fold_trades.sort_by_key(|t| (t.exit.bar_time, t.exit.leg.instrument_token));
            let m = pooled_metrics(&fold_trades, p.capital, &curves)?;
            pooled.extend(fold_trades);
            Some(m)
        } else {
            None
        };
        results.push(FoldResult::new(cfg, chosen, is, oos));
    }
    let (vote, assessment, pooled_metrics) = summarize(cfg, p, &results, &pooled, trials)?;
    Ok(PooledWalkForwardResult {
        vote,
        folds: results,
        assessment,
        pooled: pooled_metrics,
        trials: cfg.trials.total_trials(trials),
        param_sets: sets,
        gate_evidence: GATE_EVIDENCE,
        missing,
        per_instrument: rows,
        distinct_entry_dates: entry_dates(&pooled)?,
        oos_trades: pooled,
    })
}
