//! F9E slice 16b2b acceptance tests (AC-119): the walk-forward assessment's cost flag comes from
//! the legs of the pooled out-of-sample trades, not from the history policy (ADR 0004 decision 1).
//!
//! Only public API: `walk_forward` over hand-built trades whose legs carry the dates the test
//! wants. Charges: every shipped row is in force from 2023-01-01, and NSE delivery buy and sell
//! have a newer set from 2024-01-01 (the latest). A leg dated from 2024-01-01 is on-date; a leg
//! dated in 2023 was charged with the older set and is off-date under `LatestForAll`.
//!
//! These tests replace `costs_approximate_comes_from_the_cost_model` (the in-crate test that
//! reads the policy). Names assumed: none beyond the criterion's; the two named tests are
//! `latest_for_all_with_no_off_date_leg_assesses_as_strict` and
//! `one_off_date_oos_leg_makes_the_run_exploratory`.
//!
//! Guard proof (each fails under one wrong implementation):
//! - flag from the policy only: `latest_for_all_with_no_off_date_leg_assesses_as_strict`;
//! - flag hardcoded false: `one_off_date_oos_leg_makes_the_run_exploratory`;
//! - lookup error turned into false: `a_leg_lookup_error_propagates_from_the_walk_forward`;
//! - flag read from IS trades too: `off_date_legs_only_in_is_leave_the_flag_false`;
//! - only entries or only exits read: the two cases of the one-leg test.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::Cell;
use std::path::Path;
use std::str::FromStr;

use bazaar_backtest::engine::RunOutput;
use bazaar_backtest::metrics::Assessment;
use bazaar_backtest::types::{
    ChargeBreakdown, EvidenceLabel, Fill, FillKind, Leg, LegInstrument, LegSide,
};
use bazaar_backtest::walkforward::{ParamSet, WfParams, Window, WindowBars, walk_forward};
use bazaar_backtest::{BacktestConfig, BacktestError, CostModel, HistoryPolicy, Product, Trade};
use bazaar_core::backtest_run::InstrumentBasis;
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::config::{self, ChargeExchange, ChargeSegment, ChargeSide, ChargesConfig};
use bazaar_core::money::{Price, Qty};
use bazaar_core::segment::Segment;
use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Weekday};
use chrono_tz::Asia::Kolkata;
use chrono_tz::Tz;
use rust_decimal::Decimal;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn day(y: i32, m: u32, dd: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, dd).unwrap()
}

/// 4 months in-sample, 2 out, step 2, no warm-up: 5 whole folds over 14 months of weekdays.
fn cfg() -> BacktestConfig {
    let mut c =
        BacktestConfig::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")).unwrap();
    c.walk_forward.in_sample_months = 4;
    c.walk_forward.out_of_sample_months = 2;
    c.walk_forward.step_months = 2;
    c.walk_forward.warmup_bars = 0;
    c
}

fn bars() -> Vec<Candle> {
    let mut out = Vec::new();
    let mut date = day(2024, 1, 1);
    while date <= day(2025, 2, 28) {
        if !matches!(date.weekday(), Weekday::Sat | Weekday::Sun) {
            let t = Kolkata
                .with_ymd_and_hms(date.year(), date.month(), date.day(), 15, 30, 0)
                .unwrap();
            let px = [d("100"), d("101"), d("99"), d("100")];
            out.push(Candle::new(t, Interval::Day, px, 1000, true).unwrap());
        }
        date = date.succ_opt().unwrap();
    }
    out
}

/// Every shipped row from 2023-01-01, plus a newer NSE delivery buy and sell set from 2024-01-01.
fn charges() -> ChargesConfig {
    let mut ch =
        config::load::<ChargesConfig>(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config"))
            .unwrap();
    for r in &mut ch.rate_set {
        r.effective_from = day(2023, 1, 1);
    }
    let newer: Vec<_> = ch
        .rate_set
        .iter()
        .filter(|r| {
            r.exchange == ChargeExchange::Nse
                && r.segment == ChargeSegment::EquityDelivery
                && matches!(r.side, ChargeSide::Buy | ChargeSide::Sell)
        })
        .cloned()
        .map(|mut r| {
            r.effective_from = day(2024, 1, 1);
            r
        })
        .collect();
    assert_eq!(newer.len(), 2, "fixture: NSE delivery buy and sell rows");
    ch.rate_set.extend(newer);
    ch
}

fn sets() -> Vec<ParamSet> {
    vec![ParamSet {
        id: "s".into(),
        params: "p=0".into(),
    }]
}

fn params<'a>(ch: &'a ChargesConfig, sets: &'a [ParamSet], policy: HistoryPolicy) -> WfParams<'a> {
    WfParams {
        capital: d("100000"),
        sets,
        cost: CostModel::new(ch, policy, ChargeExchange::Nse),
        instrument_basis: InstrumentBasis::AsOf,
    }
}

fn fill(side: LegSide, product: Product, at: DateTime<Tz>, trade_date: NaiveDate) -> Fill {
    let price = Price::snap_to_tick(d("100"), d("0.05")).unwrap();
    Fill {
        leg: Leg {
            instrument_token: 1,
            symbol: "S1".into(),
            segment: Segment::Equity,
            instrument: LegInstrument::Cash,
            product,
            side,
            qty: Qty(1),
            price,
            trade_date,
        },
        kind: FillKind::Entry,
        bar_time: at,
        reference_price: price,
        slippage_per_unit: Decimal::ZERO,
        charges: ChargeBreakdown::default(),
    }
}

/// Which leg of a trade is moved off its rate set (to 2023-06-01: charged with the older set).
#[derive(Clone, Copy, PartialEq)]
enum Off {
    None,
    Entry,
    Exit,
    /// Both legs, a date before any rate set (no set in force: the leg is off-date, not an error).
    BeforeAnyRateSet,
}

fn trade(at: DateTime<Tz>, net: &str, r: &str, off: Off) -> Trade {
    let on = at.date_naive();
    let older = day(2023, 6, 1);
    let (e, x) = match off {
        Off::None => (on, on),
        Off::Entry => (older, on),
        Off::Exit => (on, older),
        Off::BeforeAnyRateSet => (day(2020, 1, 1), day(2020, 1, 1)),
    };
    Trade {
        strategy_id: "s".into(),
        entry: fill(LegSide::Buy, Product::Delivery, at, e),
        exit: fill(LegSide::Sell, Product::Delivery, at, x),
        gross_pnl: d(net),
        charges: ChargeBreakdown::default(),
        net_pnl: d(net),
        risk_inr: d("100"),
        r_multiple: Some(d(r)),
        regime: None,
    }
}

/// 29 winners and a loser (far above every bar), all legs on-date; `first` replaces the first
/// winner so one trade can carry an off-date leg.
fn passing(at: DateTime<Tz>, first: Trade) -> Vec<Trade> {
    let mut t = vec![first];
    t.extend((1..29).map(|_| trade(at, "50", "0.5", Off::None)));
    t.push(trade(at, "-5", "-0.05", Off::None));
    t
}

/// What the closure puts off-date, and in which window of the run.
struct Plan {
    /// IS trades get this treatment on their first trade, in every IS run.
    is_off: Off,
    /// The OOS trade of the `oos_fold`-th OOS run (0-based) gets this treatment on its first trade.
    oos_off: Off,
    oos_fold: usize,
    /// Replace the first OOS trade's entry product with carry: the leg lookup errors.
    broken_oos_leg: bool,
}

const CLEAN: Plan = Plan {
    is_off: Off::None,
    oos_off: Off::None,
    oos_fold: 2,
    broken_oos_leg: false,
};

fn run_plan(
    policy: HistoryPolicy,
    plan: &Plan,
) -> Result<bazaar_backtest::walkforward::WalkForwardResult, BacktestError> {
    let (b, ch, ps) = (bars(), charges(), sets());
    let c = cfg();
    let oos_seen = Cell::new(0_usize);
    let mut run = |w: Window, _: usize, s: &WindowBars<'_>, _: Option<_>| {
        let at = s.last().unwrap().close_time();
        let off = match w {
            Window::InSample => plan.is_off,
            Window::OutOfSample => {
                let k = oos_seen.get();
                oos_seen.set(k + 1);
                if k == plan.oos_fold {
                    plan.oos_off
                } else {
                    Off::None
                }
            }
        };
        let mut first = trade(at, "50", "0.5", off);
        if w == Window::OutOfSample && plan.broken_oos_leg && oos_seen.get() == plan.oos_fold + 1 {
            first.entry.leg.product = Product::Carry;
        }
        Ok(RunOutput::hand_built(passing(at, first), d("100000")))
    };
    walk_forward(&c, &b, &params(&ch, &ps, policy), &mut run)
}

fn same_assessment(a: &Assessment, b: &Assessment) {
    assert_eq!(a.label, b.label);
    assert_eq!(a.required_profit_factor, b.required_profit_factor);
    assert_eq!(a.meets_pooled_bar, b.meets_pooled_bar);
    assert_eq!(a.no_r_trades, b.no_r_trades);
}

/// The fixture's control: a clean run under Strict passes the pooled bar and is not exploratory.
fn strict_clean() -> Assessment {
    let r = run_plan(HistoryPolicy::Strict, &CLEAN).unwrap();
    assert_eq!(r.folds.iter().filter(|f| f.oos.is_some()).count(), 5);
    assert!(
        r.assessment.meets_pooled_bar,
        "fixture: passes under Strict"
    );
    assert_ne!(r.assessment.label, EvidenceLabel::Exploratory);
    r.assessment
}

#[test]
fn latest_for_all_with_no_off_date_leg_assesses_as_strict() {
    let strict = strict_clean();
    let latest = run_plan(HistoryPolicy::LatestForAll, &CLEAN).unwrap();
    // Every leg is dated from the latest set: the policy alone changes nothing.
    same_assessment(&latest.assessment, &strict);
    assert!(latest.assessment.meets_pooled_bar);
}

#[test]
fn one_off_date_oos_leg_makes_the_run_exploratory() {
    let strict = strict_clean();
    // One leg of one trade among 150 pooled OOS trades: an entry-only and an exit-only case, so
    // a flag that reads only one side fails the other.
    for off in [Off::Entry, Off::Exit] {
        let plan = Plan {
            oos_off: off,
            ..CLEAN
        };
        let latest = run_plan(HistoryPolicy::LatestForAll, &plan).unwrap();
        assert_eq!(latest.assessment.label, EvidenceLabel::Exploratory);
        assert!(!latest.assessment.meets_pooled_bar);
        // Only the cost flag moved: the floor and the penalty are the Strict run's, and the same
        // trades under Strict still pass.
        assert_eq!(
            latest.assessment.required_profit_factor,
            strict.required_profit_factor
        );
        let s = run_plan(HistoryPolicy::Strict, &plan).unwrap();
        same_assessment(&s.assessment, &strict);
    }
}

#[test]
fn the_off_date_oos_leg_counts_in_any_fold() {
    // First and last OOS run: a flag that reads only the first (or last) fold fails one.
    for fold in [0, 4] {
        let plan = Plan {
            oos_off: Off::Entry,
            oos_fold: fold,
            ..CLEAN
        };
        let r = run_plan(HistoryPolicy::LatestForAll, &plan).unwrap();
        assert_eq!(
            r.assessment.label,
            EvidenceLabel::Exploratory,
            "fold {fold}"
        );
        assert!(!r.assessment.meets_pooled_bar, "fold {fold}");
    }
}

#[test]
fn strict_policy_never_sets_costs_approximate() {
    let strict = strict_clean();
    // Legs that are off-date under LatestForAll (in the older set, and before any set).
    for off in [Off::Entry, Off::Exit, Off::BeforeAnyRateSet] {
        let plan = Plan {
            is_off: off,
            oos_off: off,
            ..CLEAN
        };
        let r = run_plan(HistoryPolicy::Strict, &plan).unwrap();
        same_assessment(&r.assessment, &strict);
    }
}

#[test]
fn a_leg_before_any_rate_set_is_off_date_not_an_error() {
    let plan = Plan {
        oos_off: Off::BeforeAnyRateSet,
        ..CLEAN
    };
    let r = run_plan(HistoryPolicy::LatestForAll, &plan).unwrap();
    assert_eq!(r.assessment.label, EvidenceLabel::Exploratory);
    assert!(!r.assessment.meets_pooled_bar);
}

#[test]
fn off_date_legs_only_in_is_leave_the_flag_false() {
    let strict = strict_clean();
    for off in [Off::Entry, Off::Exit, Off::BeforeAnyRateSet] {
        let plan = Plan {
            is_off: off,
            ..CLEAN
        };
        let r = run_plan(HistoryPolicy::LatestForAll, &plan).unwrap();
        same_assessment(&r.assessment, &strict);
    }
}

#[test]
fn a_leg_lookup_error_propagates_from_the_walk_forward() {
    let plan = Plan {
        broken_oos_leg: true,
        ..CLEAN
    };
    // A cash leg on the carry product has no charge segment: that exact error, not Ok(false).
    match run_plan(HistoryPolicy::LatestForAll, &plan) {
        Err(BacktestError::Invalid(m)) => {
            assert!(m.contains("carry"), "wrong rule refused: {m}");
        }
        Err(e) => panic!("wrong error: {e:?}"),
        Ok(r) => panic!("the lookup error was swallowed: {:?}", r.assessment.label),
    }
    // Control: under Strict no leg is looked up for the flag, so the same trades assess.
    assert!(run_plan(HistoryPolicy::Strict, &plan).is_ok());
}
