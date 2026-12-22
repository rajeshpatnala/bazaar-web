//! F9E slice 15c2, AC-116: `build_verdict` returns an `Assessed`; its verdict equals the old bare
//! one. Written before the code, from the criteria only. The fixtures are the baseline run of the
//! 16b1 agreed file (13 wins, 10 losses, 7 flat; 30 dates; 5 folds), copied so this file stands alone.
//!
//! Names assumed: `bazaar_backtest::verdict::Assessed` with the read accessor
//! `verdict(&self) -> &Verdict`; `Assessed` is `Debug`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::path::Path;
use std::str::FromStr;

use bazaar_backtest::BacktestConfig;
use bazaar_backtest::foldvote::FoldVote;
use bazaar_backtest::metrics::{Metrics, RunFacts, assess};
use bazaar_backtest::types::{
    ChargeBreakdown, Fill, FillKind, Leg, LegInstrument, LegSide, Product, Trade,
};
use bazaar_backtest::verdict::{Assessed, build_verdict};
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

fn assessed(case: &Case) -> Assessed {
    build_verdict(&case.cfg, &case.result, case.stress, case.basis)
}

#[test]
fn assessed_pass_matches_build_verdict() {
    let case = assemble(false, &Spec::default());
    let a = assessed(&case);
    match a.verdict() {
        Verdict::Pass { basis } => assert_eq!(*basis, CostBasis::Dated),
        other => panic!("expected Pass, got {other:?}"),
    }
    assert_eq!(
        a.verdict(),
        &Verdict::Pass {
            basis: CostBasis::Dated
        }
    );
    // The same inputs again give the same verdict.
    assert_eq!(assessed(&case).verdict(), a.verdict());
    // Approximate with the key true: Pass naming Approximate, not Dated.
    let approx = Spec {
        basis: CostBasis::Approximate,
        ..Spec::default()
    };
    assert_eq!(
        assessed(&assemble(true, &approx)).verdict(),
        &Verdict::Pass {
            basis: CostBasis::Approximate
        }
    );
    // Key false: a Fail carrying the approximate-costs reason.
    let key_off = assessed(&assemble(false, &approx));
    match key_off.verdict() {
        Verdict::Fail { reasons } => {
            assert!(
                reasons.iter().any(|r| r.contains("approximate")),
                "{reasons:?}"
            );
        }
        other => panic!("expected Fail, got {other:?}"),
    }
}

#[test]
fn assessed_fail_stays_fail() {
    // Two distinct failing checks (one is not enough): too few folds and too few dates.
    let spec = Spec {
        date_mod: 12,
        folds: 3,
        voting: 3,
        profitable: 2,
        ..Spec::default()
    };
    let case = assemble(false, &spec);
    assert_eq!(case.result.distinct_entry_dates, 12);
    let a = assessed(&case);
    let Verdict::Fail { reasons } = a.verdict() else {
        panic!("expected Fail, got {:?}", a.verdict())
    };
    let at = |s: &str| {
        reasons
            .iter()
            .position(|r| r == s)
            .unwrap_or_else(|| panic!("{s:?} missing in {reasons:?}"))
    };
    // Both exact reasons are carried, in the order the verdict builds them.
    assert!(at("folds 3 < 4") < at("entry dates 12 < 30"), "{reasons:?}");
    assert_eq!(assessed(&case).verdict(), a.verdict());
    // A single failing check gives exactly that one reason.
    let one = assessed(&assemble(
        false,
        &Spec {
            date_mod: 12,
            ..Spec::default()
        },
    ));
    assert_eq!(
        one.verdict(),
        &Verdict::Fail {
            reasons: vec!["entry dates 12 < 30".to_owned()]
        }
    );
}

#[test]
fn assessed_without_a_stress_run_stays_fail() {
    let case = assemble(
        false,
        &Spec {
            stress: None,
            ..Spec::default()
        },
    );
    let a = assessed(&case);
    let Verdict::Fail { reasons } = a.verdict() else {
        panic!("expected Fail, got {:?}", a.verdict())
    };
    assert!(
        reasons.iter().any(|r| r.starts_with("stress expectancy")),
        "{reasons:?}"
    );
}
