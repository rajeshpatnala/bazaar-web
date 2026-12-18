//! The pass or fail verdict of a pooled walk-forward run (F9E slice 16b1).
//!
//! Pass needs every check: pooled out-of-sample R-trades, folds, distinct entry dates, profit
//! factor (floor plus the trial penalty), expectancy, the fold vote and the 2x slippage stress,
//! plus the leave-the-best-stock-out check. All figures are after charges and slippage. Every
//! threshold comes from `config/backtest.toml`; the only literals here are the break-even values
//! 0 and 1 of the leave-one-out check. A failed check is one named reason holding the actual and
//! the required number; reason texts are fixed templates with numbers (and one stock symbol,
//! stripped of control characters) only. Nothing here panics or divides.

use bazaar_core::backtest_run::{CostBasis, Verdict};
use rust_decimal::Decimal;

use crate::config::BacktestConfig;
use crate::metrics::Metrics;
use crate::types::Trade;
use crate::walkforward::pooled::PooledWalkForwardResult;

/// A number as shown in a reason: trailing zeros dropped.
fn n(v: Decimal) -> String {
    v.normalize().to_string()
}

fn opt(v: Option<Decimal>) -> String {
    v.map_or_else(|| "n/a".to_owned(), n)
}

/// Builds the verdict. `stress_expectancy_r` is the after-charges expectancy of the same run at
/// the stress slippage multiple (`None` = not run, a fail).
#[must_use]
pub fn build_verdict(
    cfg: &BacktestConfig,
    result: &PooledWalkForwardResult,
    stress_expectancy_r: Option<Decimal>,
    basis: CostBasis,
) -> Verdict {
    let mut why: Vec<String> = Vec::new();
    let (wf, ev) = (&cfg.walk_forward, &cfg.evidence);
    let pooled = &result.pooled;

    if pooled.r_trades < wf.min_pooled_oos_trades {
        why.push(format!(
            "trades {} < {}",
            pooled.r_trades, wf.min_pooled_oos_trades
        ));
    }
    let folds = u32::try_from(result.folds.len()).unwrap_or(u32::MAX);
    if folds < wf.min_folds {
        why.push(format!("folds {folds} < {}", wf.min_folds));
    }
    if result.distinct_entry_dates < wf.min_distinct_entry_dates {
        why.push(format!(
            "entry dates {} < {}",
            result.distinct_entry_dates, wf.min_distinct_entry_dates
        ));
    }
    // The trial penalty is recomputed from the config, so the bar is the one in force.
    let need_pf = ev
        .min_profit_factor
        .saturating_add(cfg.trials.profit_factor_penalty(result.trials.max(1)));
    if pooled.profit_factor.is_none_or(|pf| pf < need_pf) {
        why.push(format!(
            "profit factor {} < {}",
            opt(pooled.profit_factor),
            n(need_pf)
        ));
    }
    if pooled.expectancy_r.is_none_or(|e| e < ev.min_expectancy_r) {
        why.push(format!(
            "expectancy {} R < {}",
            opt(pooled.expectancy_r),
            n(ev.min_expectancy_r)
        ));
    }
    vote_reasons(cfg, result, &mut why);
    if stress_expectancy_r.is_none_or(|e| e <= Decimal::ZERO) {
        why.push(format!(
            "stress expectancy {} R <= 0",
            opt(stress_expectancy_r)
        ));
    }
    if let Some(r) = leave_best_out(result) {
        why.push(r);
    }
    if basis == CostBasis::Approximate && !ev.approximate_costs_count_for_paper {
        why.push("approximate costs do not count as evidence".to_owned());
    }
    if why.is_empty() {
        Verdict::Pass { basis }
    } else {
        Verdict::Fail { reasons: why }
    }
}

fn vote_reasons(cfg: &BacktestConfig, result: &PooledWalkForwardResult, why: &mut Vec<String>) {
    let (v, ev) = (&result.vote, &cfg.evidence);
    if !v.vote_ok {
        let pct_ok = v
            .profitable_pct
            .is_some_and(|p| p >= ev.min_profitable_fold_pct);
        if pct_ok {
            why.push(format!(
                "voting folds {} < {}",
                v.voting_folds, cfg.walk_forward.min_folds
            ));
        } else {
            why.push(format!(
                "profitable folds {} % < {}",
                opt(v.profitable_pct),
                n(ev.min_profitable_fold_pct)
            ));
        }
    }
    if !v.ratio_ok {
        why.push(format!(
            "oos/is ratio {} < {}",
            opt(v.oos_is_ratio),
            n(ev.min_oos_is_ratio)
        ));
    }
    if !v.single_fold_ok {
        why.push(format!("profitable folds {} <= 1", v.profitable_folds));
    }
}

/// Removes the stock with the highest after-charges net (ties: lowest token); the rest must keep
/// expectancy above 0 R and profit factor above 1 (break-even values, not keys). Skipped with
/// fewer than two members.
fn leave_best_out(result: &PooledWalkForwardResult) -> Option<String> {
    if result.per_instrument.len() <= 1 {
        return None;
    }
    let mut best: Option<(u32, Decimal)> = None;
    for row in &result.per_instrument {
        if best.is_none_or(|(_, net)| row.net_pnl > net) {
            best = Some((row.token, row.net_pnl));
        }
    }
    let (token, _) = best?;
    let rest: Vec<Trade> = result
        .oos_trades
        .iter()
        .filter(|t| t.entry.leg.instrument_token != token)
        .cloned()
        .collect();
    let m = Metrics::from_trades(&rest, Decimal::ONE, &[]).ok();
    let (exp, pf) = m.map_or((None, None), |m| (m.expectancy_r, m.profit_factor));
    if exp.is_some_and(|e| e > Decimal::ZERO) && pf.is_some_and(|p| p > Decimal::ONE) {
        return None;
    }
    let name: String = result
        .oos_trades
        .iter()
        .find(|t| t.entry.leg.instrument_token == token)
        .map_or_else(
            || format!("token {token}"),
            |t| {
                t.entry
                    .leg
                    .symbol
                    .chars()
                    .filter(|c| !c.is_control())
                    .collect()
            },
        );
    Some(format!(
        "{name} carries the profit: without it {} R, PF {} (need > 0, > 1)",
        opt(exp),
        opt(pf)
    ))
}
