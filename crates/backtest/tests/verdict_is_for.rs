//! F9E slice 16b2, AC-117 b/c (settled by the tech lead 2026-12-23):
//! `Assessed::fingerprint_check(&self, cfg, result, stress, basis) -> FingerprintCheck
//! { Same, Differs, Missing }`. Names assumed: `FingerprintCheck` in `bazaar_backtest::verdict`;
//! the no-argument test-util hook `Assessed::missing_fingerprint_for_test() -> Assessed`
//! (yields only a `None` fingerprint).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::many_single_char_names
)]

use std::path::Path;
use std::str::FromStr;

use bazaar_backtest::BacktestConfig;
use bazaar_backtest::foldvote::FoldVote;
use bazaar_backtest::metrics::{Assessment, Metrics, RunFacts, assess};
use bazaar_backtest::types::{
    ChargeBreakdown, Fill, FillKind, Leg, LegInstrument, LegSide, Product, Trade,
};
use bazaar_backtest::verdict::{Assessed, FingerprintCheck, build_verdict};
use bazaar_backtest::walkforward::pooled::PooledWalkForwardResult;
use bazaar_backtest::walkforward::{FoldResult, PooledMetrics};
use bazaar_core::backtest_run::{CostBasis, Verdict};
use bazaar_core::money::{Price, Qty};
use bazaar_core::segment::Segment;
use chrono::TimeZone;
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn cfg() -> BacktestConfig {
    BacktestConfig::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")).unwrap()
}

/// One out-of-sample trade, so a fingerprint that skips `oos_trades` is caught by a one-paisa
/// change of its `net_pnl` (RG-D6, QR-16b2-3).
fn one_trade(net: &str) -> Trade {
    let at = Kolkata.with_ymd_and_hms(2026, 3, 4, 15, 30, 0).unwrap();
    let price = Price::snap_to_tick(d("100"), d("0.05")).unwrap();
    let fill = |side, kind| Fill {
        leg: Leg {
            instrument_token: 7,
            symbol: "ABC".into(),
            segment: Segment::Equity,
            instrument: LegInstrument::Cash,
            product: Product::Delivery,
            side,
            qty: Qty(1),
            price,
            trade_date: at.date_naive(),
        },
        kind,
        bar_time: at,
        reference_price: price,
        slippage_per_unit: Decimal::ZERO,
        charges: ChargeBreakdown::default(),
    };
    Trade {
        strategy_id: "s".into(),
        entry: fill(LegSide::Buy, FillKind::Entry),
        exit: fill(LegSide::Sell, FillKind::Entry),
        gross_pnl: d(net),
        charges: ChargeBreakdown::default(),
        net_pnl: d(net),
        risk_inr: d("100"),
        r_multiple: Some(d("0.5")),
        regime: None,
    }
}

/// Built from scratch on every call, so two calls are equal in content but separate values.
fn result(c: &BacktestConfig) -> PooledWalkForwardResult {
    let m = Metrics::from_trades(&[], d("100000"), &[]).unwrap();
    let folds = (0..4)
        .map(|_| FoldResult {
            chosen: 0,
            is: m.clone(),
            oos: Some(m.clone()),
            skipped_in_is: false,
            thin: false,
        })
        .collect();
    let facts = RunFacts {
        folds: 4,
        regimes: 0,
        costs_approximate: false,
        trials_in_run: 1,
    };
    PooledWalkForwardResult {
        folds,
        oos_trades: vec![one_trade("50.00")],
        pooled: PooledMetrics {
            trades: 40,
            r_trades: 40,
            net_pnl: d("1000.00"),
            profit_factor: Some(d("2")),
            expectancy_r: Some(d("0.2")),
        },
        // A real Pass: the pooled bar is met (40 R-trades, PF 2 >= 1.3, expectancy 0.2 >= 0.1).
        assessment: Assessment {
            meets_pooled_bar: true,
            required_profit_factor: d("1.3"),
            ..assess(c, &m, &facts).unwrap()
        },
        vote: FoldVote {
            voting_folds: 4,
            profitable_folds: 3,
            skipped_folds: 0,
            profitable_pct: Some(d("75")),
            vote_ok: true,
            oos_is_ratio: Some(d("1")),
            ratio_ok: true,
            single_fold_ok: true,
        },
        trials: c.trials.total_trials(1),
        param_sets: Vec::new(),
        gate_evidence: "test",
        missing: Vec::new(),
        per_instrument: Vec::new(),
        distinct_entry_dates: 40,
    }
}

const STRESS: &str = "0.05";

fn base() -> (BacktestConfig, PooledWalkForwardResult, Assessed) {
    let c = cfg();
    let r = result(&c);
    let a = build_verdict(&c, &r, Some(d(STRESS)), CostBasis::Dated);
    (c, r, a)
}

#[test]
fn is_for_true_for_the_same_inputs_even_when_rebuilt_separately() {
    let (c, r, a) = base();
    assert!(same(&a, &c, &r, Some(d(STRESS)), CostBasis::Dated));
    // Equal content, separate values (a recomputed result and config).
    let c2 = cfg();
    let r2 = result(&c2);
    assert!(same(&a, &c2, &r2, Some(d(STRESS)), CostBasis::Dated));
}

/// AC-117 b: each single changed input is a refusal. An `is_for` that compares only some inputs
/// fails one of these.
#[test]
fn is_for_false_when_any_one_input_differs() {
    let (c, r, a) = base();
    let s = Some(d(STRESS));

    let mut c_thr = cfg();
    c_thr.evidence.min_expectancy_r += d("0.01");
    assert!(
        differs(&a, &c_thr, &r, s, CostBasis::Dated),
        "one evidence threshold"
    );

    let mut c_floor = cfg();
    c_floor.walk_forward.min_pooled_oos_trades -= 1;
    assert!(
        differs(&a, &c_floor, &r, s, CostBasis::Dated),
        "trade floor lowered"
    );

    let mut c_folds = cfg();
    c_folds.walk_forward.min_folds += 1;
    assert!(differs(&a, &c_folds, &r, s, CostBasis::Dated), "min_folds");

    let mut c_pf = cfg();
    c_pf.evidence.min_profit_factor += d("0.01");
    assert!(
        differs(&a, &c_pf, &r, s, CostBasis::Dated),
        "profit-factor floor"
    );

    // One paisa on one out-of-sample trade, pooled figures unchanged.
    let mut r_trade = r.clone();
    r_trade.oos_trades[0].net_pnl += d("0.01");
    assert!(
        differs(&a, &c, &r_trade, s, CostBasis::Dated),
        "one paisa on one OOS trade"
    );

    let mut r_paisa = r.clone();
    r_paisa.pooled.net_pnl += d("0.01");
    assert!(
        differs(&a, &c, &r_paisa, s, CostBasis::Dated),
        "one paisa of pooled net"
    );

    let mut r_pf = r.clone();
    r_pf.pooled.profit_factor = Some(d("2.0001"));
    assert!(differs(&a, &c, &r_pf, s, CostBasis::Dated), "profit factor");

    let mut r_met = r.clone();
    r_met.assessment.meets_pooled_bar = !r.assessment.meets_pooled_bar;
    assert!(
        differs(&a, &c, &r_met, s, CostBasis::Dated),
        "assessment bar"
    );

    assert!(
        differs(&a, &c, &r, Some(d("0.0501")), CostBasis::Dated),
        "stress + 0.0001"
    );
    assert!(differs(&a, &c, &r, None, CostBasis::Dated), "stress None");
    assert!(
        differs(&a, &c, &r, s, CostBasis::Approximate),
        "Dated vs Approximate"
    );

    // The other direction: Approximate-built is not for a Dated draft either.
    let approx = build_verdict(&c, &r, s, CostBasis::Approximate);
    assert!(
        differs(&approx, &c, &r, s, CostBasis::Dated),
        "no Approximate-to-Dated laundering"
    );
    assert!(same(&approx, &c, &r, s, CostBasis::Approximate), "control");
}

/// AC-117 c: a `None` fingerprint is never "for" anything, `None` against `None` included.
#[test]
fn is_for_needs_both_fingerprints() {
    let (c, r, a) = base();
    let s = Some(d(STRESS));
    assert_eq!(
        a.verdict(),
        &Verdict::Pass {
            basis: CostBasis::Dated
        },
        "fixture: the real one passes"
    );
    let blank = Assessed::missing_fingerprint_for_test();
    // The no-argument hook yields a fixed Fail, never a Pass and never the caller's verdict.
    assert!(
        matches!(blank.verdict(), Verdict::Fail { .. }),
        "{:?}",
        blank.verdict()
    );
    assert_ne!(blank.verdict(), a.verdict());
    assert!(
        !same(&blank, &c, &r, s, CostBasis::Dated),
        "Assessed side None"
    );
    // Two blanks with the same verdict are different from equal-and-valid: the seal uses is_for,
    // not ==, and is_for is false for both.
    let other = Assessed::missing_fingerprint_for_test();
    assert!(!same(&other, &c, &r, s, CostBasis::Dated));
}

/// QUAN-419-3: the raw fingerprint is never exposed.
#[test]
fn assessed_never_shows_its_fingerprint() {
    let (_, _, a) = base();
    let text = format!("{a:?} {a:#?}");
    assert!(!text.to_lowercase().contains("fingerprint"), "{text}");
    let mut run = 0;
    for ch in text.chars() {
        run = if ch.is_ascii_digit() { run + 1 } else { 0 };
        assert!(run < 10, "a run of 10+ digits in {text}");
    }
    assert!(matches!(
        a.verdict(),
        Verdict::Pass { .. } | Verdict::Fail { .. }
    ));
}

fn same(
    a: &Assessed,
    c: &BacktestConfig,
    r: &PooledWalkForwardResult,
    s: Option<Decimal>,
    b: CostBasis,
) -> bool {
    matches!(a.fingerprint_check(c, r, s, b), FingerprintCheck::Same)
}

/// Exactly `Differs`: a check that answers `Missing` for a changed input (the seal would then
/// say `NoFingerprint`) fails here (QR-16b2-12).
fn differs(
    a: &Assessed,
    c: &BacktestConfig,
    r: &PooledWalkForwardResult,
    s: Option<Decimal>,
    b: CostBasis,
) -> bool {
    matches!(a.fingerprint_check(c, r, s, b), FingerprintCheck::Differs)
}

/// AC-117 c: a missing fingerprint is `Missing`, not `Differs`, so the seal can name it.
#[test]
fn fingerprint_check_names_missing_apart_from_differs() {
    let (c, r, a) = base();
    let s = Some(d(STRESS));
    let blank = Assessed::missing_fingerprint_for_test();
    assert!(matches!(
        blank.fingerprint_check(&c, &r, s, CostBasis::Dated),
        FingerprintCheck::Missing
    ));
    assert!(matches!(
        a.fingerprint_check(&c, &r, None, CostBasis::Dated),
        FingerprintCheck::Differs
    ));
    assert!(matches!(
        a.fingerprint_check(&c, &r, s, CostBasis::Dated),
        FingerprintCheck::Same
    ));
}
