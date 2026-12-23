//! The pass or fail verdict of a pooled walk-forward run (F9E slice 16b1).
//!
//! Pass needs every check: pooled out-of-sample R-trades, folds, distinct entry dates, profit
//! factor (floor plus the trial penalty), expectancy, the fold vote and the 2x slippage stress,
//! plus the leave-the-best-stock-out check. All figures are after charges and slippage. Every
//! threshold comes from `config/backtest.toml`; the only literals here are the break-even values
//! 0 and 1 of the leave-one-out check. A failed check is one named reason holding the actual and
//! the required number; reason texts are fixed templates with numbers (and one stock symbol,
//! stripped of control characters) only. Nothing here panics or divides.

use std::hash::{DefaultHasher, Hasher};

pub use bazaar_core::backtest_run::{CostBasis, Verdict};
use rust_decimal::Decimal;

use crate::config::BacktestConfig;
use crate::engine::stamp::hash_debug;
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

/// The verdict `build_verdict` gave for the inputs it was handed (AC-116): the fields are
/// private and only `build_verdict` fills them. The private fingerprint (a digest of the config,
/// result, stress figure and basis judged) ties it to those inputs: the cli seal re-assesses its
/// own draft and seals only when [`Assessed::is_for`] holds (QUAN-419-1). The fingerprint lives
/// in this process only: never shown, stored or sent (QUAN-419-3). No `PartialEq`: two values
/// with no fingerprint must never compare equal; compare with [`Assessed::fingerprint_check`].
///
/// ```compile_fail,E0369
/// fn same(a: &bazaar_backtest::verdict::Assessed) -> bool { a == a }
/// ```
pub struct Assessed {
    verdict: Verdict,
    fingerprint: Option<u64>,
}

/// How an [`Assessed`] relates to a set of inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FingerprintCheck {
    /// Assessed from exactly these inputs.
    Same,
    /// Assessed from other inputs.
    Differs,
    /// A fingerprint is missing on either side; never treated as equal.
    Missing,
}

impl Assessed {
    /// The verdict, read only.
    #[must_use]
    pub const fn verdict(&self) -> &Verdict {
        &self.verdict
    }

    /// Whether this was assessed from exactly `cfg`, `result`, `stress_expectancy_r`, `basis`.
    #[must_use]
    pub fn fingerprint_check(
        &self,
        cfg: &BacktestConfig,
        result: &PooledWalkForwardResult,
        stress_expectancy_r: Option<Decimal>,
        basis: CostBasis,
    ) -> FingerprintCheck {
        let draft = fingerprint(cfg, result, stress_expectancy_r, basis);
        fingerprint_state(self.fingerprint, draft)
    }

    /// True only when [`Self::fingerprint_check`] is `Same`.
    #[must_use]
    pub fn is_for(
        &self,
        cfg: &BacktestConfig,
        result: &PooledWalkForwardResult,
        stress_expectancy_r: Option<Decimal>,
        basis: CostBasis,
    ) -> bool {
        self.fingerprint_check(cfg, result, stress_expectancy_r, basis) == FingerprintCheck::Same
    }
}

// test-util: the one way to get an Assessed with no fingerprint (a fixed Fail), so the seal's
// Missing path can be driven from outside; it takes nothing a caller could choose.
#[cfg(feature = "test-util")]
impl Assessed {
    /// A fixed Fail with no fingerprint (test-util only).
    #[must_use]
    pub fn missing_fingerprint_for_test() -> Assessed {
        Assessed {
            verdict: Verdict::Fail {
                reasons: vec!["test: no fingerprint".to_owned()],
            },
            fingerprint: None,
        }
    }
}

/// Shows the verdict only; the fingerprint never leaves the process (QUAN-419-3).
impl std::fmt::Debug for Assessed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Assessed")
            .field("verdict", &self.verdict)
            .finish_non_exhaustive()
    }
}

/// Compares the assessed side with the draft side; a `None` on either side is `Missing`.
const fn fingerprint_state(assessed: Option<u64>, draft: Option<u64>) -> FingerprintCheck {
    match (assessed, draft) {
        (Some(a), Some(d)) if a == d => FingerprintCheck::Same,
        (Some(_), Some(_)) => FingerprintCheck::Differs,
        _ => FingerprintCheck::Missing,
    }
}

/// Builds the verdict. `stress_expectancy_r` is the after-charges expectancy of the same run at
/// the stress slippage multiple (`None` = not run, a fail).
#[must_use]
pub fn build_verdict(
    cfg: &BacktestConfig,
    result: &PooledWalkForwardResult,
    stress_expectancy_r: Option<Decimal>,
    basis: CostBasis,
) -> Assessed {
    let mut why: Vec<String> = Vec::new();
    let (wf, ev) = (&cfg.walk_forward, &cfg.evidence);
    let pooled = &result.pooled;

    if pooled.r_trades < wf.min_pooled_oos_trades {
        why.push(format!(
            "trades {} < {}",
            pooled.r_trades, wf.min_pooled_oos_trades
        ));
    }
    // Only folds that ran out of sample count, the rule `assess` is fed (QUAN-401-1).
    let ran = result.folds.iter().filter(|f| f.oos.is_some()).count();
    let folds = u32::try_from(ran).unwrap_or(u32::MAX);
    if folds < wf.min_folds {
        why.push(format!("folds {folds} < {}", wf.min_folds));
    }
    if result.distinct_entry_dates < wf.min_distinct_entry_dates {
        why.push(format!(
            "entry dates {} < {}",
            result.distinct_entry_dates, wf.min_distinct_entry_dates
        ));
    }
    // The assessment counted prior trials once; `result.trials` is already a total (QUAN-401-2).
    let need_pf = result.assessment.required_profit_factor;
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
    if basis == CostBasis::Dated && !result.assessment.meets_pooled_bar {
        why.push("pooled assessment does not meet the bar".to_owned());
    }
    let verdict = if why.is_empty() {
        Verdict::Pass { basis }
    } else {
        Verdict::Fail { reasons: why }
    };
    let fingerprint = fingerprint(cfg, result, stress_expectancy_r, basis);
    Assessed {
        verdict,
        fingerprint,
    }
}

/// Digest of everything `build_verdict` judged (QUAN-419-1); `None` when formatting fails, which
/// no seal may accept.
fn fingerprint(
    cfg: &BacktestConfig,
    result: &PooledWalkForwardResult,
    stress_expectancy_r: Option<Decimal>,
    basis: CostBasis,
) -> Option<u64> {
    let mut h = DefaultHasher::new();
    hash_debug(&mut h, &(cfg, result, stress_expectancy_r, basis))?;
    Some(h.finish())
}

/// A symbol for a reason text: an allowlist of what NSE symbols use, at most 32 characters (SEC-401-1, SEC-401-4).
fn clean_symbol(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '&' | '-' | '_' | '.'))
        .take(32)
        .collect()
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
            |t| clean_symbol(&t.entry.leg.symbol),
        );
    Some(format!(
        "{name} carries the profit: without it {} R, PF {} (need > 0, > 1)",
        opt(exp),
        opt(pf)
    ))
}

#[cfg(test)]
#[path = "verdict/tests/fixes.rs"]
mod fixes;
