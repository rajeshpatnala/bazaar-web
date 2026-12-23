//! F9E slice 16b2b acceptance tests (AC-119), added after the reviewers' round: the multi-instrument
//! pooled runner (`walk_forward_pooled`, which shares `summarize`) must read the cost flag from the
//! pooled OOS legs of every member, and a leg exactly on the latest `effective_from` is on-date.
//! Same fixture as `walkforward_cost_flag.rs`: NSE delivery has a newer set from 2024-01-01.
//!
//! Guard proof: flag computed in `walk_forward` and passed false by the pooled caller, or read
//! from the first member only -> `pooled_off_date_oos_leg_in_one_member_makes_the_run_exploratory`
//! (the off-date leg is in the second member); a boundary leg treated as off-date -> the boundary
//! tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::Cell;
use std::path::Path;
use std::str::FromStr;

use bazaar_backtest::engine::RunOutput;
use bazaar_backtest::metrics::Assessment;
use bazaar_backtest::types::{
    ChargeBreakdown, EvidenceLabel, Fill, FillKind, Leg, LegInstrument, LegSide,
};
use bazaar_backtest::walkforward::pooled::{
    PooledInstrument, PooledWalkForwardResult, walk_forward_pooled,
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

fn fill(side: LegSide, at: DateTime<Tz>, trade_date: NaiveDate) -> Fill {
    let price = Price::snap_to_tick(d("100"), d("0.05")).unwrap();
    Fill {
        leg: Leg {
            instrument_token: 1,
            symbol: "S1".into(),
            segment: Segment::Equity,
            instrument: LegInstrument::Cash,
            product: Product::Delivery,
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

#[derive(Clone, Copy, PartialEq)]
enum Off {
    None,
    /// Entry dated 2023-06-01 (older set), exit on-date.
    Entry,
    /// Entry exactly on the latest set's `effective_from` (2024-01-01): on-date.
    Boundary,
    /// Both legs exactly on 2024-01-01: on-date.
    BoundaryBoth,
}

fn trade(token: u32, at: DateTime<Tz>, net: &str, r: &str, off: Off) -> Trade {
    let on = at.date_naive();
    let edge = day(2024, 1, 1);
    let (e, x) = match off {
        Off::None => (on, on),
        Off::Entry => (day(2023, 6, 1), on),
        Off::Boundary => (edge, on),
        Off::BoundaryBoth => (edge, edge),
    };
    let mut t = Trade {
        strategy_id: "s".into(),
        entry: fill(LegSide::Buy, at, e),
        exit: fill(LegSide::Sell, at, x),
        gross_pnl: d(net),
        charges: ChargeBreakdown::default(),
        net_pnl: d(net),
        risk_inr: d("100"),
        r_multiple: Some(d(r)),
        regime: None,
    };
    t.entry.leg.instrument_token = token;
    t.exit.leg.instrument_token = token;
    t
}

/// 29 winners and a loser; `first` replaces the first winner.
fn passing(token: u32, at: DateTime<Tz>, first: Trade) -> Vec<Trade> {
    let mut t = vec![first];
    t.extend((1..29).map(|_| trade(token, at, "50", "0.5", Off::None)));
    t.push(trade(token, at, "-5", "-0.05", Off::None));
    t
}

/// Pooled run of two members; `off` goes on the first trade of `off_member`'s `fold`-th OOS run.
fn run_pooled(
    policy: HistoryPolicy,
    off_member: usize,
    off: Off,
    fold: usize,
) -> PooledWalkForwardResult {
    let (b, ch, ps, c) = (bars(), charges(), sets(), cfg());
    let members = [
        PooledInstrument {
            token: 1,
            sector: "A",
            bars: &b,
        },
        PooledInstrument {
            token: 2,
            sector: "B",
            bars: &b,
        },
    ];
    let seen = [Cell::new(0_usize), Cell::new(0_usize)];
    let mut run = |i: usize, w: Window, _: usize, s: &WindowBars<'_>, _: Option<_>| {
        let at = s.last().unwrap().close_time();
        let token = members[i].token;
        let mut o = Off::None;
        if w == Window::OutOfSample {
            let k = seen[i].get();
            seen[i].set(k + 1);
            if i == off_member && k == fold {
                o = off;
            }
        }
        Ok(RunOutput::hand_built(
            passing(token, at, trade(token, at, "50", "0.5", o)),
            d("100000"),
        ))
    };
    walk_forward_pooled(&c, &members, &params(&ch, &ps, policy), &mut run).unwrap()
}

fn same_assessment(a: &Assessment, b: &Assessment) {
    assert_eq!(a.label, b.label);
    assert_eq!(a.required_profit_factor, b.required_profit_factor);
    assert_eq!(a.meets_pooled_bar, b.meets_pooled_bar);
    assert_eq!(a.no_r_trades, b.no_r_trades);
}

fn strict_pooled() -> Assessment {
    let r = run_pooled(HistoryPolicy::Strict, 0, Off::None, 0);
    assert!(
        r.assessment.meets_pooled_bar,
        "fixture: passes under Strict"
    );
    assert_ne!(r.assessment.label, EvidenceLabel::Exploratory);
    r.assessment
}

#[test]
fn pooled_off_date_oos_leg_in_one_member_makes_the_run_exploratory() {
    let strict = strict_pooled();
    // The off-date leg is in the SECOND member, in a middle and in the last fold: a flag read from
    // the first member only, or passed false by the pooled caller, fails.
    for fold in [2, 4] {
        let r = run_pooled(HistoryPolicy::LatestForAll, 1, Off::Entry, fold);
        assert_eq!(
            r.assessment.label,
            EvidenceLabel::Exploratory,
            "fold {fold}"
        );
        assert!(!r.assessment.meets_pooled_bar, "fold {fold}");
        // No floor or penalty moved.
        assert_eq!(
            r.assessment.required_profit_factor,
            strict.required_profit_factor
        );
        // The same trades under Strict still pass: only the cost flag moved.
        let s = run_pooled(HistoryPolicy::Strict, 1, Off::Entry, fold);
        same_assessment(&s.assessment, &strict);
    }
    // And in the first member.
    let r = run_pooled(HistoryPolicy::LatestForAll, 0, Off::Entry, 2);
    assert_eq!(r.assessment.label, EvidenceLabel::Exploratory);
    assert!(!r.assessment.meets_pooled_bar);
}

#[test]
fn pooled_latest_for_all_with_every_leg_on_date_assesses_as_strict() {
    let strict = strict_pooled();
    let latest = run_pooled(HistoryPolicy::LatestForAll, 1, Off::None, 0);
    same_assessment(&latest.assessment, &strict);
    assert!(latest.assessment.meets_pooled_bar);
}

#[test]
fn pooled_leg_exactly_on_the_latest_effective_from_is_on_date() {
    let strict = strict_pooled();
    for off in [Off::Boundary, Off::BoundaryBoth] {
        let latest = run_pooled(HistoryPolicy::LatestForAll, 1, off, 2);
        same_assessment(&latest.assessment, &strict);
        assert!(latest.assessment.meets_pooled_bar);
    }
}

#[test]
fn leg_exactly_on_the_latest_effective_from_is_on_date_in_a_single_run() {
    let (b, ch, ps, c) = (bars(), charges(), sets(), cfg());
    let go = |policy: HistoryPolicy, off: Off| {
        let seen = Cell::new(0_usize);
        let mut run = |w: Window, _: usize, s: &WindowBars<'_>, _: Option<_>| {
            let at = s.last().unwrap().close_time();
            let o = if w == Window::OutOfSample {
                let k = seen.get();
                seen.set(k + 1);
                if k == 2 { off } else { Off::None }
            } else {
                Off::None
            };
            Ok::<_, BacktestError>(RunOutput::hand_built(
                passing(1, at, trade(1, at, "50", "0.5", o)),
                d("100000"),
            ))
        };
        walk_forward(&c, &b, &params(&ch, &ps, policy), &mut run)
            .unwrap()
            .assessment
    };
    let strict = go(HistoryPolicy::Strict, Off::None);
    assert!(strict.meets_pooled_bar);
    for off in [Off::Boundary, Off::BoundaryBoth] {
        same_assessment(&go(HistoryPolicy::LatestForAll, off), &strict);
    }
    // Control: one day-range earlier is off-date, so the boundary check is not vacuous.
    let off = go(HistoryPolicy::LatestForAll, Off::Entry);
    assert_eq!(off.label, EvidenceLabel::Exploratory);
}
