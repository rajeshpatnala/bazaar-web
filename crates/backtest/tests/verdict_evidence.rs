//! F9E slice 16b1 acceptance tests: the walk-forward verdict (AC-25, AC-26, AC-27, AC-51, AC-52,
//! AC-67, AC-68). Written before the code, from the criteria only.
//!
//! Assumed public names (see the test list): `bazaar_backtest::verdict::build_verdict(&cfg,
//! &PooledWalkForwardResult, stress_expectancy_r: Option<Decimal>, CostBasis) -> Verdict`
//! (core's `Verdict`), config fields `walk_forward.min_distinct_entry_dates: u32` and
//! `evidence.approximate_costs_count_for_paper: bool`. Reason texts are matched on the words and
//! numbers they must hold, except the three the criteria spell out ("folds 3 < 4", "entry dates
//! 12 < 30", "<symbol> carries the profit: without it x R, PF y (need > 0, > 1)").
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::path::Path;
use std::str::FromStr;

use bazaar_backtest::BacktestConfig;
use bazaar_backtest::BacktestConfigError;
use bazaar_backtest::foldvote::FoldVote;
use bazaar_backtest::metrics::{Metrics, RunFacts, assess};
use bazaar_backtest::types::{
    ChargeBreakdown, Fill, FillKind, Leg, LegInstrument, LegSide, Product, Trade,
};
use bazaar_backtest::verdict::build_verdict;
use bazaar_backtest::walkforward::pooled::{InstrumentOosRow, PooledWalkForwardResult};
use bazaar_backtest::walkforward::{FoldResult, PooledMetrics};
use bazaar_core::backtest_run::{CostBasis, Verdict};
use bazaar_core::money::{Price, Qty};
use bazaar_core::segment::Segment;
use chrono::{DateTime, Days, NaiveDate, TimeZone};
use chrono_tz::Asia::Kolkata;
use chrono_tz::Tz;
use rust_decimal::Decimal;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn config_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")
}

fn shipped_text() -> String {
    std::fs::read_to_string(config_dir().join("backtest.toml")).unwrap()
}

/// The shipped file with the dates floor pinned at 30 (P7) and the approximate key set.
fn cfg(approx_key: bool) -> BacktestConfig {
    let mut c = BacktestConfig::load(&config_dir()).unwrap();
    c.walk_forward.min_distinct_entry_dates = 30;
    c.evidence.approximate_costs_count_for_paper = approx_key;
    c.trials.prior_trials = 0;
    c
}

fn entry_time(offset: u64) -> DateTime<Tz> {
    let base = NaiveDate::from_ymd_opt(2024, 7, 1).unwrap();
    let date = base.checked_add_days(Days::new(offset)).unwrap();
    Kolkata
        .with_ymd_and_hms(
            chrono::Datelike::year(&date),
            chrono::Datelike::month(&date),
            chrono::Datelike::day(&date),
            10,
            0,
            0,
        )
        .unwrap()
}

fn fill(token: u32, symbol: &str, side: LegSide, at: DateTime<Tz>, charge: Decimal) -> Fill {
    let price = Price::snap_to_tick(d("100"), d("0.05")).unwrap();
    Fill {
        leg: Leg {
            instrument_token: token,
            symbol: symbol.to_owned(),
            segment: Segment::Equity,
            instrument: LegInstrument::Cash,
            product: Product::Delivery,
            side,
            qty: Qty(1),
            price,
            trade_date: at.date_naive(),
        },
        kind: FillKind::Entry,
        bar_time: at,
        reference_price: price,
        slippage_per_unit: Decimal::ZERO,
        charges: ChargeBreakdown {
            stt: charge,
            ..ChargeBreakdown::default()
        },
    }
}

/// `gross_pnl = net + charge`: the after-charges figure is `net_pnl`.
fn mk_trade(
    token: u32,
    symbol: &str,
    day: u64,
    net: Decimal,
    r: Option<Decimal>,
    charge: Decimal,
) -> Trade {
    let at = entry_time(day);
    Trade {
        strategy_id: "s".into(),
        entry: fill(token, symbol, LegSide::Buy, at, Decimal::ZERO),
        exit: fill(token, symbol, LegSide::Sell, at, charge),
        gross_pnl: net + charge,
        charges: ChargeBreakdown {
            stt: charge,
            ..ChargeBreakdown::default()
        },
        net_pnl: net,
        risk_inr: d("100"),
        r_multiple: r,
        regime: None,
    }
}

/// One passing run, adjustable one figure at a time. Baseline: 13 wins, 10 losses of -10 and
/// `n_flat` flat trades (net 0, R 0.1) over tokens 1..=3, one trade a day.
///   profit factor = `gross_profit` / 100 (1.3 at 130); expectancy = (2.3 + 0.1 x `n_flat`) / (23 + `n_flat`)
///   = 0.1; three-way tie in net per token (10 each); 30 distinct entry dates; 5 folds, 3 profitable.
#[derive(Clone)]
struct Spec {
    gross_profit: Decimal,
    n_flat: usize,
    first_flat_r: Decimal,
    /// Entry day of trade k is `k % date_mod`.
    date_mod: u64,
    folds: usize,
    voting: u32,
    profitable: u32,
    force_vote_ok: Option<bool>,
    stress: Option<Decimal>,
    basis: CostBasis,
    trials: u32,
    charge: Decimal,
    tokens: Vec<u32>,
    drop_r: bool,
    no_losses: bool,
}

impl Default for Spec {
    fn default() -> Self {
        Self {
            gross_profit: d("130"),
            n_flat: 7,
            first_flat_r: d("0.1"),
            date_mod: 1000,
            folds: 5,
            voting: 5,
            profitable: 3,
            force_vote_ok: None,
            stress: Some(d("0.05")),
            basis: CostBasis::Dated,
            trials: 1,
            charge: d("2"),
            tokens: vec![1, 2, 3],
            drop_r: false,
            no_losses: false,
        }
    }
}

impl Spec {
    fn trades(&self) -> Vec<Trade> {
        let tk = |i: usize| self.tokens[i % self.tokens.len()];
        let sym = |t: u32| format!("S{t}");
        let r = |v: &str| if self.drop_r { None } else { Some(d(v)) };
        let mut out = Vec::new();
        let mut k = 0_u64;
        let mut push = |token: u32, net: Decimal, rr: Option<Decimal>, out: &mut Vec<Trade>| {
            out.push(mk_trade(
                token,
                &sym(token),
                k % self.date_mod,
                net,
                rr,
                self.charge,
            ));
            k += 1;
        };
        let first_win = self.gross_profit - d("120");
        for i in 0..13 {
            let net = if i == 0 { first_win } else { d("10") };
            push(tk(i), net, r("0.5"), &mut out);
        }
        if !self.no_losses {
            for i in 0..10 {
                push(tk(i), d("-10"), r("-0.42"), &mut out);
            }
        }
        for i in 0..self.n_flat {
            let rr = if i == 0 { self.first_flat_r } else { d("0.1") };
            push(tk(i), Decimal::ZERO, r(&rr.to_string()), &mut out);
        }
        out
    }
}

struct Case {
    cfg: BacktestConfig,
    result: PooledWalkForwardResult,
    stress: Option<Decimal>,
    basis: CostBasis,
}

fn vote_of(c: &BacktestConfig, voting: u32, profitable: u32) -> FoldVote {
    let pct = if voting == 0 {
        None
    } else {
        Some(
            (Decimal::from(profitable) * d("100") / Decimal::from(voting))
                .round_dp_with_strategy(4, rust_decimal::RoundingStrategy::ToZero),
        )
    };
    let ok = pct.is_some_and(|p| p >= c.evidence.min_profitable_fold_pct)
        && voting >= c.walk_forward.min_folds;
    FoldVote {
        voting_folds: voting,
        profitable_folds: profitable,
        skipped_folds: 0,
        profitable_pct: pct,
        vote_ok: ok,
        oos_is_ratio: Some(d("1")),
        ratio_ok: true,
        single_fold_ok: profitable > 1,
    }
}

fn assemble_trades(approx_key: bool, spec: &Spec, trades: Vec<Trade>, members: &[u32]) -> Case {
    let c = cfg(approx_key);
    let m = Metrics::from_trades(&trades, d("100000"), &[]).unwrap();
    let empty = Metrics::from_trades(&[], d("100000"), &[]).unwrap();
    let folds: Vec<FoldResult> = (0..spec.folds)
        .map(|_| FoldResult {
            chosen: 0,
            is: empty.clone(),
            oos: Some(empty.clone()),
            skipped_in_is: false,
            thin: false,
        })
        .collect();
    let facts = RunFacts {
        folds: u32::try_from(spec.folds).unwrap(),
        regimes: 0,
        costs_approximate: spec.basis == CostBasis::Approximate,
        trials_in_run: spec.trials,
    };
    let assessment = assess(&c, &m, &facts).unwrap();
    let mut vote = vote_of(&c, spec.voting, spec.profitable);
    if let Some(ok) = spec.force_vote_ok {
        vote.vote_ok = ok;
    }
    let dates: BTreeSet<NaiveDate> = trades
        .iter()
        .map(|t| t.entry.bar_time.date_naive())
        .collect();
    let per_instrument = members
        .iter()
        .map(|&t| {
            let mine: Vec<&Trade> = trades
                .iter()
                .filter(|x| x.entry.leg.instrument_token == t)
                .collect();
            InstrumentOosRow {
                token: t,
                trades: u32::try_from(mine.len()).unwrap(),
                net_pnl: mine.iter().map(|x| x.net_pnl).sum(),
                sum_r: mine.iter().filter_map(|x| x.r_multiple).sum(),
            }
        })
        .collect();
    let result = PooledWalkForwardResult {
        folds,
        pooled: PooledMetrics {
            trades: m.trades,
            r_trades: m.r_trades,
            net_pnl: m.net_pnl,
            profit_factor: m.profit_factor,
            expectancy_r: m.expectancy_r,
        },
        oos_trades: trades,
        assessment,
        vote,
        trials: spec.trials,
        param_sets: Vec::new(),
        gate_evidence: "test",
        missing: Vec::new(),
        per_instrument,
        distinct_entry_dates: u32::try_from(dates.len()).unwrap(),
    };
    Case {
        cfg: c,
        result,
        stress: spec.stress,
        basis: spec.basis,
    }
}

fn assemble(approx_key: bool, spec: &Spec) -> Case {
    assemble_trades(approx_key, spec, spec.trades(), &spec.tokens.clone())
}

fn run(case: &Case) -> Verdict {
    build_verdict(&case.cfg, &case.result, case.stress, case.basis)
}

fn reasons_of(v: Verdict) -> Vec<String> {
    match v {
        Verdict::Fail { reasons } => reasons,
        other => panic!("expected Fail, got {other:?}"),
    }
}

/// Exactly one reason, holding every word and number.
fn assert_sole_reason(v: Verdict, parts: &[&str]) {
    let reasons = reasons_of(v);
    assert_eq!(reasons.len(), 1, "expected one reason, got {reasons:?}");
    for p in parts {
        assert!(
            reasons[0].contains(p),
            "{p:?} missing from {:?}",
            reasons[0]
        );
    }
}

fn has_reason(reasons: &[String], parts: &[&str]) -> bool {
    reasons.iter().any(|r| parts.iter().all(|p| r.contains(p)))
}

const TRADES: &[&str] = &["trades", "29", "30"];
const PF: &[&str] = &["profit factor", "1.2999", "1.3"];
const EXP: &[&str] = &["expectancy", "0.0999", "0.1"];
const VOTE: &[&str] = &["profitable", "40", "60"];
const STRESS: &[&str] = &["stress"];

/// Each check as (name, exactly met, missed by the smallest step, words of the failing reason).
fn boundary_cases(approx_key: bool) -> Vec<(&'static str, Case, Case, &'static [&'static str])> {
    let mut v = Vec::new();

    // Pooled OOS R-trades: 30 met, 29 missed (dates floor relaxed so only trades is judged).
    let met = assemble(approx_key, &Spec::default());
    let mut miss = assemble(
        approx_key,
        &Spec {
            n_flat: 6,
            ..Spec::default()
        },
    );
    miss.cfg.walk_forward.min_distinct_entry_dates = 29;
    v.push(("trades", met, miss, TRADES));

    // Folds: 4 met, 3 missed (the vote's own fold minimum left true so only folds is judged).
    let met = assemble(
        approx_key,
        &Spec {
            folds: 4,
            voting: 4,
            profitable: 3,
            ..Spec::default()
        },
    );
    let miss = assemble(
        approx_key,
        &Spec {
            folds: 3,
            voting: 3,
            profitable: 2,
            force_vote_ok: Some(true),
            ..Spec::default()
        },
    );
    v.push(("folds", met, miss, &["folds 3 < 4"][..]));

    // Profit factor: 1.3000 met, 1.2999 missed.
    let met = assemble(approx_key, &Spec::default());
    let miss = assemble(
        approx_key,
        &Spec {
            gross_profit: d("129.99"),
            ..Spec::default()
        },
    );
    v.push(("profit_factor", met, miss, PF));

    // Expectancy: 0.1000 met, 0.0999 missed.
    let met = assemble(approx_key, &Spec::default());
    let miss = assemble(
        approx_key,
        &Spec {
            first_flat_r: d("0.0999"),
            ..Spec::default()
        },
    );
    v.push(("expectancy", met, miss, EXP));

    // Fold vote: 3 of 5 (60) met, 2 of 5 (40) missed.
    let met = assemble(approx_key, &Spec::default());
    let miss = assemble(
        approx_key,
        &Spec {
            profitable: 2,
            ..Spec::default()
        },
    );
    v.push(("fold_vote", met, miss, VOTE));

    // 2x slippage stress: expectancy just above zero met, exactly zero missed.
    let met = assemble(
        approx_key,
        &Spec {
            stress: Some(d("0.0001")),
            ..Spec::default()
        },
    );
    let miss = assemble(
        approx_key,
        &Spec {
            stress: Some(Decimal::ZERO),
            ..Spec::default()
        },
    );
    v.push(("stress", met, miss, STRESS));

    // Distinct entry dates: 30 met, 29 missed (30 trades on 29 days).
    let met = assemble(approx_key, &Spec::default());
    let miss = assemble(
        approx_key,
        &Spec {
            date_mod: 29,
            ..Spec::default()
        },
    );
    v.push(("entry_dates", met, miss, &["entry dates 29 < 30"][..]));
    v
}

// ---------------------------------------------------------------------------------------------
// AC-25, AC-51: each threshold met exactly passes, missed by the smallest step fails naming it.

#[test]
fn verdict_threshold_boundaries() {
    for (name, met, miss, parts) in boundary_cases(false) {
        assert_eq!(
            run(&met),
            Verdict::Pass {
                basis: CostBasis::Dated
            },
            "{name}: met exactly must pass"
        );
        let reasons = reasons_of(run(&miss));
        assert_eq!(
            reasons.len(),
            1,
            "{name}: only its own check fails: {reasons:?}"
        );
        for p in parts {
            assert!(
                reasons[0].contains(p),
                "{name}: {p:?} missing from {:?}",
                reasons[0]
            );
        }
    }
}

#[test]
fn verdict_baseline_is_the_plain_pass() {
    // The shared baseline itself: every figure at its bar.
    let case = assemble(false, &Spec::default());
    assert_eq!(case.result.pooled.profit_factor, Some(d("1.3")));
    assert_eq!(case.result.pooled.expectancy_r, Some(d("0.1")));
    assert_eq!(case.result.pooled.r_trades, 30);
    assert_eq!(case.result.distinct_entry_dates, 30);
    assert_eq!(
        run(&case),
        Verdict::Pass {
            basis: CostBasis::Dated
        }
    );
}

#[test]
fn verdict_all_failures_listed() {
    let spec = Spec {
        gross_profit: d("129.99"),
        folds: 3,
        voting: 3,
        profitable: 2,
        force_vote_ok: Some(true),
        stress: Some(d("-0.01")),
        date_mod: 12,
        ..Spec::default()
    };
    let reasons = reasons_of(run(&assemble(false, &spec)));
    assert_eq!(
        reasons.len(),
        4,
        "every failed check listed once: {reasons:?}"
    );
    assert!(reasons.contains(&"folds 3 < 4".to_owned()), "{reasons:?}");
    assert!(
        reasons.contains(&"entry dates 12 < 30".to_owned()),
        "{reasons:?}"
    );
    assert!(has_reason(&reasons, PF), "{reasons:?}");
    assert!(has_reason(&reasons, STRESS), "{reasons:?}");
    for r in &reasons {
        assert!(r.chars().all(|c| !c.is_control()), "control char in {r:?}");
    }
}

#[test]
fn verdict_fails_when_trades_cluster_on_few_dates() {
    let case = assemble(
        false,
        &Spec {
            date_mod: 12,
            ..Spec::default()
        },
    );
    assert_eq!(case.result.distinct_entry_dates, 12);
    assert_eq!(
        reasons_of(run(&case)),
        vec!["entry dates 12 < 30".to_owned()]
    );
}

#[test]
fn verdict_threshold_comes_from_config_not_a_literal() {
    // Raising each floor by one step flips the baseline; the reason carries the config number.
    let mut c = assemble(false, &Spec::default());
    c.cfg.walk_forward.min_pooled_oos_trades = 31;
    assert_sole_reason(run(&c), &["trades", "30", "31"]);

    let mut c = assemble(false, &Spec::default());
    c.cfg.walk_forward.min_folds = 6;
    assert!(has_reason(&reasons_of(run(&c)), &["folds 5 < 6"]));

    let mut c = assemble(false, &Spec::default());
    c.cfg.evidence.min_expectancy_r = d("0.1001");
    assert_sole_reason(run(&c), &["expectancy", "0.1", "0.1001"]);

    let mut c = assemble(false, &Spec::default());
    c.cfg.evidence.min_profit_factor = d("1.3001");
    assert_sole_reason(run(&c), &["profit factor", "1.3", "1.3001"]);

    let mut c = assemble(false, &Spec::default());
    c.cfg.walk_forward.min_distinct_entry_dates = 31;
    assert_eq!(reasons_of(run(&c)), vec!["entry dates 30 < 31".to_owned()]);
}

// ---------------------------------------------------------------------------------------------
// AC-51: trial penalty worked example; zero cases never panic.

/// The profit factor the bar needs, worked by hand from the config numbers (not the loader's helper).
fn required_pf(c: &BacktestConfig, total_trials: u32) -> Decimal {
    let add = if total_trials <= 1 {
        Decimal::ZERO
    } else if total_trials <= c.trials.tier1_max_trials {
        c.trials.tier1_pf_add
    } else if total_trials <= c.trials.tier2_max_trials {
        c.trials.tier2_pf_add
    } else {
        c.trials.tier3_pf_add
    };
    c.evidence.min_profit_factor + add
}

#[test]
fn verdict_trial_penalty_worked_example() {
    let c = cfg(false);
    // With the shipped numbers: 1 trial 1.3; 2..=10 1.4; 11..=50 1.5; 51+ 1.6.
    assert_eq!(required_pf(&c, 1), d("1.3"));
    assert_eq!(required_pf(&c, 2), d("1.4"));
    assert_eq!(required_pf(&c, 11), d("1.5"));
    assert_eq!(required_pf(&c, 51), d("1.6"));
    for trials in [1_u32, 2, 10, 11, 50, 51] {
        let need = required_pf(&c, trials);
        let gp = need * d("100");
        let met = assemble(
            false,
            &Spec {
                gross_profit: gp,
                trials,
                ..Spec::default()
            },
        );
        assert_eq!(met.result.pooled.profit_factor, Some(need));
        assert_eq!(
            run(&met),
            Verdict::Pass {
                basis: CostBasis::Dated
            },
            "trials {trials}: PF {need} exactly meets the bar"
        );
        let miss = assemble(
            false,
            &Spec {
                gross_profit: gp - d("0.01"),
                trials,
                ..Spec::default()
            },
        );
        let missed = (need - d("0.0001")).to_string();
        assert_sole_reason(run(&miss), &["profit factor", &missed, &need.to_string()]);
    }
}

#[test]
fn verdict_pf_between_floor_and_floor_plus_penalty_fails() {
    // Two trials: PF 1.3 clears the floor but not floor + 0.1.
    let case = assemble(
        false,
        &Spec {
            trials: 2,
            ..Spec::default()
        },
    );
    assert_sole_reason(run(&case), &["profit factor", "1.3", "1.4"]);
}

#[test]
fn verdict_zero_folds_and_zero_trades_fail_named() {
    let spec = Spec {
        folds: 0,
        voting: 0,
        profitable: 0,
        n_flat: 0,
        ..Spec::default()
    };
    // No trades at all.
    let case = assemble_trades(false, &spec, Vec::new(), &[1, 2]);
    let reasons = reasons_of(run(&case));
    assert!(reasons.contains(&"folds 0 < 4".to_owned()), "{reasons:?}");
    assert!(has_reason(&reasons, &["trades", "0", "30"]), "{reasons:?}");
    assert!(reasons.iter().all(|r| !r.is_empty()));
    // No fold but plenty of trades, and no stress figure either.
    let case = assemble(
        false,
        &Spec {
            folds: 0,
            voting: 0,
            profitable: 0,
            stress: None,
            ..Spec::default()
        },
    );
    let reasons = reasons_of(run(&case));
    assert!(reasons.contains(&"folds 0 < 4".to_owned()), "{reasons:?}");
}

#[test]
fn verdict_trades_without_r_do_not_count() {
    let case = assemble(
        false,
        &Spec {
            drop_r: true,
            ..Spec::default()
        },
    );
    assert_eq!(case.result.pooled.r_trades, 0);
    let reasons = reasons_of(run(&case));
    assert!(has_reason(&reasons, &["trades", "0", "30"]), "{reasons:?}");
}

#[test]
fn verdict_no_losing_trade_is_a_named_fail_not_a_pass() {
    // Profit factor undefined (no loss): never passes, never divides by zero.
    let case = assemble(
        false,
        &Spec {
            no_losses: true,
            n_flat: 17,
            ..Spec::default()
        },
    );
    assert_eq!(case.result.pooled.profit_factor, None);
    let reasons = reasons_of(run(&case));
    assert!(has_reason(&reasons, &["profit factor"]), "{reasons:?}");
}

#[test]
fn verdict_one_stock_or_few_days_cannot_pass_on_a_huge_pf() {
    // 29 trades with an enormous profit factor still fail the trades check.
    let mut case = assemble(
        false,
        &Spec {
            n_flat: 6,
            gross_profit: d("100000"),
            ..Spec::default()
        },
    );
    case.cfg.walk_forward.min_distinct_entry_dates = 29;
    assert_sole_reason(run(&case), TRADES);
}

// ---------------------------------------------------------------------------------------------
// AC-26, AC-52: the approximate key.

#[test]
fn approximate_pass_needs_key_true() {
    let spec = Spec {
        basis: CostBasis::Approximate,
        ..Spec::default()
    };
    assert_eq!(
        run(&assemble(true, &spec)),
        Verdict::Pass {
            basis: CostBasis::Approximate
        }
    );
    let reasons = reasons_of(run(&assemble(false, &spec)));
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(reasons[0].contains("approximate costs"), "{reasons:?}");
    // A dated run never looks at the key.
    for key in [true, false] {
        assert_eq!(
            run(&assemble(key, &Spec::default())),
            Verdict::Pass {
                basis: CostBasis::Dated
            }
        );
    }
}

#[test]
fn approximate_key_loosens_no_number() {
    for key in [true, false] {
        let dated = boundary_cases(false);
        let approx: Vec<_> = boundary_cases(key)
            .into_iter()
            .map(|(n, mut met, mut miss, p)| {
                met.basis = CostBasis::Approximate;
                miss.basis = CostBasis::Approximate;
                // The run facts match the basis, as a real approximate run's would.
                for c in [&mut met, &mut miss] {
                    let m = Metrics::from_trades(&c.result.oos_trades, d("100000"), &[]).unwrap();
                    let facts = RunFacts {
                        folds: u32::try_from(c.result.folds.len()).unwrap(),
                        regimes: 0,
                        costs_approximate: true,
                        trials_in_run: c.result.trials,
                    };
                    c.result.assessment = assess(&c.cfg, &m, &facts).unwrap();
                }
                (n, met, miss, p)
            })
            .collect();
        for ((name, _, dmiss, _), (_, amet, amiss, parts)) in dated.iter().zip(&approx) {
            let base = reasons_of(run(dmiss));
            let got = reasons_of(run(amiss));
            // Same threshold reasons with the key either way; the key never removes one.
            for r in &base {
                assert!(got.contains(r), "{name}/key {key}: lost {r:?} in {got:?}");
            }
            for p in *parts {
                assert!(has_reason(&got, &[p]), "{name}/key {key}: {p:?} in {got:?}");
            }
            let extra: Vec<_> = got.iter().filter(|r| !base.contains(r)).collect();
            if key {
                assert!(
                    extra.is_empty(),
                    "{name}: key true adds no reason: {extra:?}"
                );
            } else {
                assert_eq!(extra.len(), 1, "{name}: {extra:?}");
                assert!(extra[0].contains("approximate costs"));
            }
            // Met exactly with the key true passes; the other basis labels it.
            let pass = run(amet);
            if key {
                assert_eq!(
                    pass,
                    Verdict::Pass {
                        basis: CostBasis::Approximate
                    },
                    "{name}"
                );
            }
        }
    }
}

fn parse_without(path: &str, key: &str) -> Result<BacktestConfig, BacktestConfigError> {
    let mut root: toml::Table = shipped_text().parse().unwrap();
    let mut t = &mut root;
    for part in path.split('.') {
        t = t.get_mut(part).unwrap().as_table_mut().unwrap();
    }
    t.remove(key);
    BacktestConfig::parse_str(&toml::to_string(&root).unwrap())
}

fn parse_with(
    path: &str,
    key: &str,
    val: toml::Value,
) -> Result<BacktestConfig, BacktestConfigError> {
    let mut root: toml::Table = shipped_text().parse().unwrap();
    let mut t = &mut root;
    for part in path.split('.') {
        t = t.get_mut(part).unwrap().as_table_mut().unwrap();
    }
    t.insert(key.to_owned(), val);
    BacktestConfig::parse_str(&toml::to_string(&root).unwrap())
}

#[test]
fn missing_approximate_key_is_load_error() {
    let key = "approximate_costs_count_for_paper";
    match parse_without("evidence", key) {
        Err(BacktestConfigError::Parse(msg)) => {
            assert!(msg.contains(key), "error must name the key: {msg}");
        }
        other => panic!("expected Parse naming the key, got {other:?}"),
    }
    // A wrong type is an error too, never read as false.
    for bad in [toml::Value::String("true".into()), toml::Value::Integer(1)] {
        assert!(matches!(
            parse_with("evidence", key, bad),
            Err(BacktestConfigError::Parse(_))
        ));
    }
    // Both booleans load, and the value reaches the struct.
    assert!(
        parse_with("evidence", key, toml::Value::Boolean(true))
            .unwrap()
            .evidence
            .approximate_costs_count_for_paper
    );
    assert!(
        !parse_with("evidence", key, toml::Value::Boolean(false))
            .unwrap()
            .evidence
            .approximate_costs_count_for_paper
    );
}

#[test]
fn missing_min_distinct_entry_dates_or_zero_is_load_error() {
    let key = "min_distinct_entry_dates";
    match parse_without("walk_forward", key) {
        Err(BacktestConfigError::Parse(msg)) => assert!(msg.contains(key), "{msg}"),
        other => panic!("expected Parse naming the key, got {other:?}"),
    }
    match parse_with("walk_forward", key, toml::Value::Integer(0)) {
        Err(BacktestConfigError::Invalid { key: k, .. }) => {
            assert_eq!(k, "walk_forward.min_distinct_entry_dates");
        }
        other => panic!("expected Invalid for 0, got {other:?}"),
    }
    assert!(matches!(
        parse_with("walk_forward", key, toml::Value::String("30".into())),
        Err(BacktestConfigError::Parse(_))
    ));
    assert!(parse_with("walk_forward", key, toml::Value::Integer(1)).is_ok());
}

#[test]
fn shipped_config_loads_with_every_new_key() {
    let c = BacktestConfig::load(&config_dir()).unwrap();
    assert!(c.walk_forward.min_distinct_entry_dates >= 1);
    // Loosening is never the shipped default: the key ships off unless the owner flips it.
    assert!(!c.evidence.approximate_costs_count_for_paper);
}

// ---------------------------------------------------------------------------------------------
// AC-27: after-charges figures; no literal thresholds.

#[test]
fn verdict_uses_after_charges_not_before() {
    // Net profit factor 1.2 (fail); the before-charges figures are far above the bar.
    let bad = assemble(
        false,
        &Spec {
            gross_profit: d("120"),
            charge: d("3"),
            ..Spec::default()
        },
    );
    let gross_profit: Decimal = bad
        .result
        .oos_trades
        .iter()
        .filter(|t| t.gross_pnl > Decimal::ZERO)
        .map(|t| t.gross_pnl)
        .sum();
    let gross_loss: Decimal = bad
        .result
        .oos_trades
        .iter()
        .filter(|t| t.gross_pnl < Decimal::ZERO)
        .map(|t| -t.gross_pnl)
        .sum();
    assert!(
        gross_profit / gross_loss > d("1.4"),
        "setup: before charges looks good"
    );
    assert_sole_reason(run(&bad), &["profit factor", "1.2", "1.3"]);
    // Reverse: after-charges good passes.
    let good = assemble(false, &Spec::default());
    assert!(matches!(run(&good), Verdict::Pass { .. }));
}

#[test]
fn verdict_no_literal_thresholds() {
    let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/verdict.rs"))
        .unwrap();
    // Production code only: stop at the test module.
    let prod = src.split("#[cfg(test)]").next().unwrap();
    let mut stripped = String::new();
    let mut in_str = false;
    let mut prev = ' ';
    for line in prod.lines() {
        let line = line.split("//").next().unwrap_or("");
        for ch in line.chars() {
            if ch == '"' && prev != '\\' {
                in_str = !in_str;
            } else if !in_str {
                stripped.push(ch);
            }
            prev = ch;
        }
        stripped.push('\n');
    }
    let chars: Vec<char> = stripped.chars().collect();
    let mut i = 0;
    let mut bad = Vec::new();
    while i < chars.len() {
        let ch = chars[i];
        let starts_num = ch.is_ascii_digit()
            && (i == 0
                || !(chars[i - 1].is_alphanumeric() || chars[i - 1] == '_' || chars[i - 1] == '.'));
        if starts_num {
            let mut j = i;
            while j < chars.len()
                && (chars[j].is_ascii_digit() || chars[j] == '_' || chars[j] == '.')
            {
                j += 1;
            }
            let lit: String = chars[i..j].iter().collect();
            if lit != "0" && lit != "1" {
                bad.push(lit);
            }
            i = j;
        } else {
            i += 1;
        }
    }
    assert!(
        bad.is_empty(),
        "numeric literals in verdict.rs production code: {bad:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// AC-67: leave the best stock out.

/// Ten stocks as in the criterion: A 6 x +3 R, the other 34 x -0.3 R; pool +0.195 R.
fn ten_stock_trades() -> Vec<Trade> {
    let mut out = Vec::new();
    let mut day = 0_u64;
    for _ in 0..6 {
        out.push(mk_trade(1, "S1", day, d("300"), Some(d("3")), d("2")));
        day += 1;
    }
    // 34 losing trades over tokens 2..=10 (4 each, the last two stocks 3 each).
    let counts = [4, 4, 4, 4, 4, 4, 4, 3, 3];
    for (idx, n) in counts.iter().enumerate() {
        let token = u32::try_from(idx).unwrap() + 2;
        for _ in 0..*n {
            out.push(mk_trade(
                token,
                &format!("S{token}"),
                day,
                d("-30"),
                Some(d("-0.3")),
                d("2"),
            ));
            day += 1;
        }
    }
    out
}

#[test]
fn pooled_verdict_fails_when_one_instrument_carries_profit() {
    let members: Vec<u32> = (1..=10).collect();
    let trades = ten_stock_trades();
    assert_eq!(trades.len(), 40);
    let case = assemble_trades(false, &Spec::default(), trades, &members);
    assert_eq!(case.result.pooled.expectancy_r, Some(d("0.195")));
    // Everything else passes: this is the only reason.
    let reasons = reasons_of(run(&case));
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(
        reasons[0].starts_with("S1 carries the profit: without it -0.3 R, PF ")
            && reasons[0].ends_with(" (need > 0, > 1)"),
        "{:?}",
        reasons[0]
    );
}

#[test]
fn one_instrument_universe_skips_leave_one_out() {
    // K = 1: every trade is one stock's; the check is skipped, the verdict is Pass.
    let spec = Spec {
        tokens: vec![7],
        ..Spec::default()
    };
    let case = assemble(false, &spec);
    assert_eq!(case.result.per_instrument.len(), 1);
    assert_eq!(
        run(&case),
        Verdict::Pass {
            basis: CostBasis::Dated
        }
    );
}

#[test]
fn leave_one_out_zero_trades_left_is_a_named_fail() {
    // K = 2 members, but only one made trades: removing it leaves nothing.
    let spec = Spec {
        tokens: vec![4],
        ..Spec::default()
    };
    let case = assemble_trades(false, &spec, spec.trades(), &[4, 9]);
    assert_eq!(case.result.per_instrument.len(), 2);
    let reasons = reasons_of(run(&case));
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(
        reasons[0].starts_with("S4 carries the profit: without it "),
        "{reasons:?}"
    );
    assert!(reasons[0].ends_with(" (need > 0, > 1)"), "{reasons:?}");
}

#[test]
fn leave_one_out_removes_the_highest_after_charges_net_tie_broken_by_token() {
    // Tokens 5 and 9 tie on net (+1000). Without 5 the rest (token 9) has negative R and fails;
    // without 9 the rest (token 5) would pass. The lower token is the one removed.
    let mut trades = Vec::new();
    let mut day = 0_u64;
    for i in 0..10 {
        let (net, r) = if i < 9 {
            ("120", "0.5")
        } else {
            ("-80", "-0.1")
        };
        trades.push(mk_trade(5, "S5", day, d(net), Some(d(r)), d("2")));
        day += 1;
    }
    for i in 0..5 {
        let (net, r) = if i < 3 {
            ("400", "0.01")
        } else {
            ("-100", "-0.5")
        };
        trades.push(mk_trade(9, "S9", day, d(net), Some(d(r)), d("2")));
        day += 1;
    }
    // 15 trades; pad token 9 to 10 trades with flat ones so counts stay simple.
    for _ in 0..5 {
        trades.push(mk_trade(9, "S9", day, Decimal::ZERO, Some(d("0")), d("2")));
        day += 1;
    }
    let mut case = assemble_trades(false, &Spec::default(), trades, &[5, 9]);
    case.cfg.walk_forward.min_pooled_oos_trades = 20;
    case.cfg.walk_forward.min_distinct_entry_dates = 20;
    let reasons = reasons_of(run(&case));
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(
        reasons[0].starts_with("S5 carries the profit: without it "),
        "{reasons:?}"
    );
}

#[test]
fn leave_one_out_remaining_pool_must_clear_both_breakeven_values() {
    // Without the top stock the rest has positive R but PF exactly 1: still a fail (need > 1).
    let mut trades = Vec::new();
    let mut day = 0_u64;
    for _ in 0..10 {
        trades.push(mk_trade(1, "S1", day, d("500"), Some(d("1")), d("2")));
        day += 1;
    }
    for i in 0..10 {
        let (net, r) = if i % 2 == 0 {
            ("10", "0.3")
        } else {
            ("-10", "0.1")
        };
        trades.push(mk_trade(2, "S2", day, d(net), Some(d(r)), d("2")));
        day += 1;
    }
    let mut case = assemble_trades(false, &Spec::default(), trades, &[1, 2]);
    case.cfg.walk_forward.min_pooled_oos_trades = 20;
    case.cfg.walk_forward.min_distinct_entry_dates = 20;
    let reasons = reasons_of(run(&case));
    assert!(
        reasons
            .iter()
            .any(|r| r.starts_with("S1 carries the profit: without it ")),
        "{reasons:?}"
    );
}

#[test]
fn verdict_reasons_never_hold_control_characters() {
    // A symbol with a newline must never reach a reason text raw.
    let mut trades = ten_stock_trades();
    for t in &mut trades {
        if t.entry.leg.instrument_token == 1 {
            t.entry.leg.symbol = "S\n1\r".to_owned();
            t.exit.leg.symbol = "S\n1\r".to_owned();
        }
    }
    let members: Vec<u32> = (1..=10).collect();
    let case = assemble_trades(false, &Spec::default(), trades, &members);
    for r in reasons_of(run(&case)) {
        assert!(r.chars().all(|c| !c.is_control()), "control char in {r:?}");
    }
}

#[test]
fn missing_any_verdict_threshold_key_is_load_error() {
    // Every key the verdict reads: removed in turn, the load fails with a Parse error naming it.
    let keys = [
        ("walk_forward", "min_folds"),
        ("walk_forward", "min_pooled_oos_trades"),
        ("walk_forward", "min_distinct_entry_dates"),
        ("evidence", "min_profit_factor"),
        ("evidence", "min_expectancy_r"),
        ("evidence", "min_profitable_fold_pct"),
        ("evidence", "approximate_costs_count_for_paper"),
        ("fills", "stress_slippage_multiplier"),
        ("trials", "prior_trials"),
        ("trials", "tier1_max_trials"),
        ("trials", "tier1_pf_add"),
        ("trials", "tier2_max_trials"),
        ("trials", "tier2_pf_add"),
        ("trials", "tier3_pf_add"),
    ];
    for (table, key) in keys {
        match parse_without(table, key) {
            Err(BacktestConfigError::Parse(msg)) => {
                assert!(
                    msg.contains(key),
                    "{table}.{key}: error must name the key: {msg}"
                );
            }
            other => panic!("{table}.{key}: expected Parse naming the key, got {other:?}"),
        }
    }
}
