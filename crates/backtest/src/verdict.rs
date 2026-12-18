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
    if why.is_empty() {
        Verdict::Pass { basis }
    } else {
        Verdict::Fail { reasons: why }
    }
}

/// A symbol for a reason text: control, bidi and other format characters dropped (SEC-401-1).
fn clean_symbol(s: &str) -> String {
    s.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{200B}'..='\u{200F}'
                        | '\u{202A}'..='\u{202E}'
                        | '\u{2060}'..='\u{2069}'
                        | '\u{FEFF}'
                )
        })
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
mod tests {
    use std::path::Path;
    use std::str::FromStr;

    use super::*;
    use crate::foldvote::FoldVote;
    use crate::metrics::{RunFacts, assess};
    use crate::walkforward::{FoldResult, PooledMetrics};

    fn d(s: &str) -> Decimal {
        Decimal::from_str(s).unwrap()
    }

    fn cfg() -> BacktestConfig {
        BacktestConfig::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")).unwrap()
    }

    /// An empty-trade result with `ran` folds that had an OOS run and `skipped` that had none.
    fn result(
        c: &BacktestConfig,
        ran: usize,
        skipped: usize,
        pf: &str,
        in_run: u32,
    ) -> PooledWalkForwardResult {
        let m = Metrics::from_trades(&[], d("100000"), &[]).unwrap();
        let fold = |oos: bool| FoldResult {
            chosen: 0,
            is: m.clone(),
            oos: oos.then(|| m.clone()),
            skipped_in_is: !oos,
            thin: false,
        };
        let folds = (0..ran)
            .map(|_| fold(true))
            .chain((0..skipped).map(|_| fold(false)));
        let facts = RunFacts {
            folds: u32::try_from(ran).unwrap(),
            regimes: 0,
            costs_approximate: false,
            trials_in_run: in_run,
        };
        PooledWalkForwardResult {
            folds: folds.collect(),
            oos_trades: Vec::new(),
            pooled: PooledMetrics {
                trades: 0,
                r_trades: 0,
                net_pnl: Decimal::ZERO,
                profit_factor: Some(d(pf)),
                expectancy_r: Some(d("0.2")),
            },
            assessment: assess(c, &m, &facts).unwrap(),
            vote: FoldVote {
                voting_folds: 0,
                profitable_folds: 0,
                skipped_folds: 0,
                profitable_pct: None,
                vote_ok: true,
                oos_is_ratio: None,
                ratio_ok: true,
                single_fold_ok: true,
            },
            trials: c.trials.total_trials(in_run),
            param_sets: Vec::new(),
            gate_evidence: "test",
            missing: Vec::new(),
            per_instrument: Vec::new(),
            distinct_entry_dates: 0,
        }
    }

    fn reasons(c: &BacktestConfig, r: &PooledWalkForwardResult) -> Vec<String> {
        match build_verdict(c, r, Some(Decimal::ONE), CostBasis::Dated) {
            Verdict::Fail { reasons } => reasons,
            _ => Vec::new(),
        }
    }

    #[test]
    fn verdict_folds_count_only_folds_with_an_oos_run() {
        let c = cfg();
        let r = result(&c, 3, 1, "2", 1);
        let why = reasons(&c, &r);
        assert!(why.contains(&"folds 3 < 4".to_owned()), "{why:?}");
    }

    #[test]
    fn verdict_prior_trials_counted_once() {
        let mut c = cfg();
        // Total 41 is tier 2 (+0.2): bar 1.5. Counted twice (81) it would be tier 3: 1.6.
        c.trials.prior_trials = 40;
        let r = result(&c, 4, 0, "1.55", 1);
        assert_eq!(r.assessment.required_profit_factor, d("1.5"));
        let why = reasons(&c, &r);
        assert!(
            !why.iter().any(|w| w.starts_with("profit factor")),
            "{why:?}"
        );
    }

    #[test]
    fn verdict_refuses_a_dated_pass_the_assessment_does_not_back() {
        let c = cfg();
        let mut r = result(&c, 4, 0, "2", 1);
        r.assessment.meets_pooled_bar = false;
        let why = reasons(&c, &r);
        assert!(
            why.iter().any(|w| w.starts_with("pooled assessment")),
            "{why:?}"
        );
    }

    #[test]
    fn symbol_bidi_and_format_characters_are_stripped() {
        assert_eq!(
            clean_symbol("AB\u{202E}C\u{2066}D\u{2069}\u{200B}&-_1\n"),
            "ABCD&-_1"
        );
    }
}
