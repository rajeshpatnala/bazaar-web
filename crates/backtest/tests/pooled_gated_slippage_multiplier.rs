//! F9E-evidence slice 16b2a (AC-118), tests first: the gated pooled runner takes the multiplier
//! the caller expects and refuses a window run whose gate stamp records another one.
//!
//! Names assumed (the criteria give none): the runner's new argument sits right before the run
//! closure; `RunOutput::stamped_for_test_at(&env, multiplier)` stamps as the engine would at that
//! slippage multiplier (`stamped_for_test(&env)` is multiplier 1); the refusal is
//! `BacktestError::SlippageMultiplierMismatch { window, expected, stamped }` (both `Decimal`),
//! returned as is (not wrapped in `PooledRun`), like the unstamped refusal.
#![allow(clippy::unwrap_used, clippy::expect_used, dead_code, unused_imports)]
#![allow(
    clippy::many_single_char_names,
    clippy::type_complexity,
    clippy::doc_markdown
)]

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::Path;
use std::str::FromStr;

use bazaar_backtest::BacktestConfig;
use bazaar_backtest::cost::CostModel;
use bazaar_backtest::engine::RunOutput;
use bazaar_backtest::gate_policy::GateEnv;
use bazaar_backtest::metrics::Metrics;
use bazaar_backtest::provenance::ChargesEvidence;
use bazaar_backtest::types::{
    BacktestError, ChargeBreakdown, Fill, FillKind, HistoryPolicy, Leg, LegInstrument, LegSide,
    Product, Trade,
};
use bazaar_backtest::walkforward::pooled::{
    MissingBars, PooledInstrument, PooledWalkForwardResult, walk_forward_pooled,
    walk_forward_pooled_gated,
};
use bazaar_backtest::walkforward::{ParamSet, WfParams, Window, WindowBars, split, walk_forward};
use bazaar_core::backtest_run::InstrumentBasis;
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::config::{self, ChargeExchange, ChargesConfig};
use bazaar_core::money::{Price, Qty};
use bazaar_core::segment::Segment;
use bazaar_risk::rules::inputs::{CostBasis, EventFlags, EvidenceInputs};
use bazaar_risk::types::Tri;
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

fn ist(date: NaiveDate, h: u32, min: u32) -> DateTime<Tz> {
    Kolkata
        .with_ymd_and_hms(date.year(), date.month(), date.day(), h, min, 0)
        .unwrap()
}

fn config_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")
}

fn gate() -> bazaar_risk::config::GateConfig {
    let text = std::fs::read_to_string(config_dir().join("risk.toml")).unwrap();
    bazaar_risk::config::GateConfig::from_toml_str(&text).unwrap()
}

/// 4 months in-sample, 2 out, step 2, no warm-up: 5 whole folds over Jan 2024 - Feb 2025.
fn cfg() -> BacktestConfig {
    let mut c = BacktestConfig::load(&config_dir()).unwrap();
    c.walk_forward.in_sample_months = 4;
    c.walk_forward.out_of_sample_months = 2;
    c.walk_forward.step_months = 2;
    c.walk_forward.warmup_bars = 0;
    c
}

/// `(first bar, last bar)` of each fold's in-sample window on the full weekday calendar.
fn is_windows() -> [(NaiveDate, NaiveDate); 5] {
    [
        (day(2024, 1, 1), day(2024, 4, 30)),
        (day(2024, 3, 1), day(2024, 6, 28)),
        (day(2024, 5, 1), day(2024, 8, 30)),
        (day(2024, 7, 1), day(2024, 10, 31)),
        (day(2024, 9, 2), day(2024, 12, 31)),
    ]
}

/// `(first bar, last bar)` of each fold's out-of-sample window on the full weekday calendar.
fn oos_windows() -> [(NaiveDate, NaiveDate); 5] {
    [
        (day(2024, 5, 1), day(2024, 6, 28)),
        (day(2024, 7, 1), day(2024, 8, 30)),
        (day(2024, 9, 2), day(2024, 10, 31)),
        (day(2024, 11, 1), day(2024, 12, 31)),
        (day(2025, 1, 1), day(2025, 2, 28)),
    ]
}

/// Weekday bars Jan 2024 - Feb 2025 closing at `close` (between 99 and 101).
fn bars(close: &str) -> Vec<Candle> {
    let mut out = Vec::new();
    let mut date = day(2024, 1, 1);
    while date <= day(2025, 2, 28) {
        if !matches!(date.weekday(), Weekday::Sat | Weekday::Sun) {
            let px = [d("100"), d("101"), d("99"), d(close)];
            out.push(Candle::new(ist(date, 15, 30), Interval::Day, px, 1000, true).unwrap());
        }
        date = date.succ_opt().unwrap();
    }
    out
}

fn date_of(c: &Candle) -> NaiveDate {
    c.close_time().with_timezone(&Kolkata).date_naive()
}

fn member(token: u32, bars: &[Candle]) -> PooledInstrument<'_> {
    PooledInstrument {
        token,
        sector: "IT",
        bars,
    }
}

/// The expected missing list from `(fold, token)` pairs, in that order.
fn missing(pairs: &[(usize, u32)]) -> Vec<MissingBars> {
    pairs
        .iter()
        .map(|&(fold, token)| MissingBars { token, fold })
        .collect()
}

fn fill(token: u32, side: LegSide, kind: FillKind, at: DateTime<Tz>) -> Fill {
    let price = Price::snap_to_tick(d("100"), d("0.05")).unwrap();
    Fill {
        leg: Leg {
            instrument_token: token,
            symbol: format!("S{token}"),
            segment: Segment::Equity,
            instrument: LegInstrument::Cash,
            product: Product::Delivery,
            side,
            qty: Qty(1),
            price,
            trade_date: at.with_timezone(&Kolkata).date_naive(),
        },
        kind,
        bar_time: at,
        reference_price: price,
        slippage_per_unit: Decimal::ZERO,
        charges: ChargeBreakdown::default(),
    }
}

/// A trade with 2 rupees of charges, so `gross_pnl` differs from the after-charges `net_pnl`.
fn trade_between(
    token: u32,
    entry: DateTime<Tz>,
    exit: DateTime<Tz>,
    net: Decimal,
    r: Option<Decimal>,
) -> Trade {
    let charges = ChargeBreakdown {
        stt: d("2"),
        ..ChargeBreakdown::default()
    };
    Trade {
        strategy_id: "s".into(),
        entry: fill(token, LegSide::Buy, FillKind::Entry, entry),
        exit: fill(token, LegSide::Sell, FillKind::Entry, exit),
        gross_pnl: net + d("2"),
        charges,
        net_pnl: net,
        risk_inr: d("100"),
        r_multiple: r,
        regime: None,
    }
}

fn trade(token: u32, at: DateTime<Tz>, net: &str, r: &str) -> Trade {
    trade_between(token, at, at, d(net), Some(d(r)))
}

fn out(trades: Vec<Trade>) -> RunOutput {
    RunOutput::hand_built(trades, d("100000"))
}

/// A winner and a small loser at the window's last bar; nothing when the window has no bars.
fn winner_loser(token: u32, s: &WindowBars<'_>, net: &str, r: &str) -> RunOutput {
    let Some(last) = s.last() else {
        return out(Vec::new());
    };
    let at = last.close_time().with_timezone(&Kolkata);
    out(vec![
        trade(token, at, net, r),
        trade(token, at, "-5", "-0.05"),
    ])
}

fn charges() -> ChargesConfig {
    config::load::<ChargesConfig>(&config_dir()).unwrap()
}

fn sets(n: usize) -> Vec<ParamSet> {
    (0..n)
        .map(|i| ParamSet {
            id: "s".into(),
            params: format!("p={i}"),
        })
        .collect()
}

fn params<'a>(ch: &'a ChargesConfig, sets: &'a [ParamSet]) -> WfParams<'a> {
    WfParams {
        capital: d("100000"),
        sets,
        cost: CostModel::new(ch, HistoryPolicy::Strict, ChargeExchange::Nse),
        instrument_basis: InstrumentBasis::AsOf,
    }
}

/// Run the pooled walk-forward with `n_sets` parameter sets over `members`.
fn run_pooled(
    members: &[PooledInstrument<'_>],
    n_sets: usize,
    run: &mut dyn FnMut(
        usize,
        Window,
        usize,
        &WindowBars<'_>,
        Option<EvidenceInputs>,
    ) -> Result<RunOutput, BacktestError>,
) -> Result<PooledWalkForwardResult, BacktestError> {
    let (ch, ps) = (charges(), sets(n_sets));
    walk_forward_pooled(&cfg(), members, &params(&ch, &ps), run)
}

/// Index of the fold whose OOS window ends on the slice's last bar.
fn oos_fold(s: &WindowBars<'_>) -> usize {
    let last = date_of(s.last().expect("OOS window has bars"));
    oos_windows()
        .iter()
        .position(|w| w.1 == last)
        .expect("a known OOS end")
}

// --- The gated runner: the gate environment and the charges check stay with the runner. ---

fn quiet(_: NaiveDate) -> EventFlags {
    EventFlags {
        results_window: Tri::Known(false),
        policy_day: Tri::Known(false),
        option_on_own_expiry: Tri::Known(false),
    }
}

/// 2024 bars predate the shipped rate sets, so gated runs use latest-for-all.
fn approx_params<'a>(ch: &'a ChargesConfig, sets: &'a [ParamSet]) -> WfParams<'a> {
    WfParams {
        cost: CostModel::new(ch, HistoryPolicy::LatestForAll, ChargeExchange::Nse),
        ..params(ch, sets)
    }
}

/// The trades with the charges the cost model gives each leg, as a real engine records them.
fn costed(cost: &CostModel<'_>, mut o: RunOutput) -> RunOutput {
    for t in &mut o.trades {
        for f in [&mut t.entry, &mut t.exit] {
            f.charges = cost.charges_excl_dp(&f.leg).unwrap();
        }
    }
    o
}

fn approx_run(
    p: &WfParams<'_>,
    members: &[PooledInstrument<'_>],
    m: usize,
    s: &WindowBars<'_>,
) -> RunOutput {
    costed(&p.cost, winner_loser(members[m].token, s, "50", "0.5"))
}

fn run_with_expected(
    expected: Decimal,
    stamp_for: impl Fn(Window) -> Option<Decimal>,
) -> Result<(), BacktestError> {
    let (a, b) = (bars("100"), bars("100.5"));
    let members = [member(1, &a), member(2, &b)];
    let (ch, ps) = (charges(), sets(1));
    let p = approx_params(&ch, &ps);
    let mut run = |m: usize, w: Window, _: usize, s: &WindowBars<'_>, env: GateEnv<'_>| {
        let o = approx_run(&p, &members, m, s);
        Ok(match stamp_for(w) {
            Some(x) => o.stamped_for_test_at(&env, x),
            None => o,
        })
    };
    walk_forward_pooled_gated(&cfg(), &gate(), &members, &p, &quiet, expected, &mut run).map(|_| ())
}

/// Accepted when every window is stamped at the expected multiplier (the argument is not a
/// refusal-only knob), for the base value and for the stress value.
#[test]
fn pooled_gated_accepts_windows_stamped_at_the_expected_multiplier() {
    run_with_expected(d("1"), |_| Some(d("1"))).unwrap();
    run_with_expected(d("2"), |_| Some(d("2"))).unwrap();
}

/// The stress closure that quietly ran at 1x is the hostile case: it would fake the cost test.
#[test]
fn walk_forward_refuses_a_stress_window_run_at_the_wrong_multiplier() {
    let e = run_with_expected(d("2"), |_| Some(d("1"))).expect_err("stamped 1, expected 2");
    // The first window run is in-sample; the error names that window and both values.
    assert!(
        matches!(
            &e,
            BacktestError::SlippageMultiplierMismatch { window: Window::InSample, expected, stamped }
                if *expected == d("2") && *stamped == d("1")
        ),
        "{e:?}"
    );
}

/// The base pass is held to its own multiplier too: a window run at 2x where 1 is expected.
#[test]
fn pooled_gated_refuses_a_base_window_run_at_the_stress_multiplier() {
    let e = run_with_expected(d("1"), |_| Some(d("2"))).expect_err("stamped 2, expected 1");
    assert!(
        matches!(
            &e,
            BacktestError::SlippageMultiplierMismatch { expected, stamped, .. }
                if *expected == d("1") && *stamped == d("2")
        ),
        "{e:?}"
    );
}

/// One wrong window among right ones is enough (all, not most): only the last fold's OOS window
/// of the second member differs, and the error names OutOfSample.
#[test]
fn pooled_gated_refuses_one_wrong_window_among_right_ones() {
    let (a, b) = (bars("100"), bars("100.5"));
    let members = [member(1, &a), member(2, &b)];
    let (ch, ps) = (charges(), sets(1));
    let p = approx_params(&ch, &ps);
    let last_fold_end = oos_windows()[4].1;
    let mut run = |m: usize, w: Window, _: usize, s: &WindowBars<'_>, env: GateEnv<'_>| {
        let o = approx_run(&p, &members, m, s);
        let bad = m == 1 && w == Window::OutOfSample && date_of(s.last().unwrap()) == last_fold_end;
        Ok(o.stamped_for_test_at(&env, if bad { d("1.5") } else { d("2") }))
    };
    let e = walk_forward_pooled_gated(&cfg(), &gate(), &members, &p, &quiet, d("2"), &mut run)
        .map(|_| ())
        .expect_err("one window at 1.5");
    assert!(
        matches!(
            &e,
            BacktestError::SlippageMultiplierMismatch { window: Window::OutOfSample, expected, stamped }
                if *expected == d("2") && *stamped == d("1.5")
        ),
        "{e:?}"
    );
}

/// An unstamped window output is refused whatever multiplier is expected; the rule that refused
/// is the not-gated one, not a multiplier mismatch.
#[test]
fn walk_forward_stress_windows_are_gated() {
    for expected in [d("1"), d("2")] {
        let e = run_with_expected(expected, |_| None).expect_err("unstamped");
        assert!(
            matches!(&e, BacktestError::Invalid(m) if m == "window run not gated"),
            "{e:?}"
        );
    }
}

/// A stamp minted under another window's env is not this window's stamp, at any multiplier.
#[test]
fn pooled_gated_refuses_a_stamp_from_another_windows_env() {
    let (a, b) = (bars("100"), bars("100.5"));
    let members = [member(1, &a), member(2, &b)];
    let (ch, ps) = (charges(), sets(1));
    let p = approx_params(&ch, &ps);
    let mut kept: Option<RunOutput> = None;
    let mut run = |m: usize, _w: Window, _: usize, s: &WindowBars<'_>, env: GateEnv<'_>| {
        let fresh = approx_run(&p, &members, m, s).stamped_for_test_at(&env, d("2"));
        Ok(match kept.clone() {
            None => {
                kept = Some(fresh.clone());
                fresh
            }
            Some(old) => old,
        })
    };
    let e = walk_forward_pooled_gated(&cfg(), &gate(), &members, &p, &quiet, d("2"), &mut run)
        .map(|_| ())
        .expect_err("a stamp from another window's env");
    assert!(
        matches!(&e, BacktestError::Invalid(m) if m == "window run not gated"),
        "{e:?}"
    );
}

/// QUAN-422-1: the runner takes only 1 (base) or the config's stress multiplier; 1.5 is refused
/// before any window runs, even when every window is stamped at 1.5.
#[test]
fn pooled_gated_refuses_an_expected_multiplier_not_from_config() {
    let e = run_with_expected(d("1.5"), |_| Some(d("1.5"))).expect_err("1.5 is not from config");
    assert!(
        matches!(&e, BacktestError::Invalid(m) if m == "expected multiplier not from config"),
        "{e:?}"
    );
}
