//! F9E-evidence slice 16b2a (AC-118), tests first: `Assembly::walk_forward` also runs a stress
//! pass (the base folds and each fold's chosen set, out-of-sample windows only, at
//! `fills.stress_slippage_multiplier`, no re-selection) and keeps its pooled OOS expectancy.
//!
//! Names assumed (the criteria give none):
//! - `WalkForwardDraft::stress_expectancy_r() -> Option<Decimal>` (None = no stress trades);
//! - `RunOutput::stamped_for_test_at(&env, multiplier)` stamps as the engine would at that
//!   slippage multiplier; `stamped_for_test(&env)` is multiplier 1;
//! - the refusal is `BacktestError::SlippageMultiplierMismatch { window, expected, stamped }`
//!   (both `Decimal`), arriving as `AssembleError::Backtest(..)`; an unstamped run keeps
//!   `Invalid("window run not gated")`;
//! - the closure signature of `WindowRun` is unchanged: the tests tell the passes apart by order
//!   (the stress pass runs after every base window) and stamp what each pass would have run at.
//! - the stress figure is the mean `r_multiple` of the pooled OOS trades (not a mean of folds).
#![allow(
    dead_code,
    unused_imports,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::range_plus_one,
    unused_variables,
    clippy::format_collect
)]

mod backtest_support;

use std::path::Path;

use backtest_support::*;
use bazaar_backtest::engine::{LotSkip, RunOutput};
use bazaar_backtest::types::{ChargeBreakdown, Fill, FillKind, Leg, LegInstrument, LegSide};
use bazaar_backtest::walkforward::{Fold, Window, split};
use bazaar_backtest::{BacktestConfig, BacktestError, CostModel, HistoryPolicy, Product, Trade};
use bazaar_cli::backtest::{AssembleError, Assembled, Assembly};
use bazaar_core::candle::Candle;
use bazaar_core::config::{self, ChargeExchange, ChargesConfig};
use bazaar_core::money::{Price, Qty};
use bazaar_core::segment::Segment;
use bazaar_risk::rules::inputs::EventFlags;
use bazaar_risk::types::Tri;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use tempfile::TempDir;

const ID: &str = "fire";

fn done<T>(r: Result<T, AssembleError>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("unexpected refusal: {e:?}"),
    }
}

fn params(p: &[(&str, &str)]) -> Vec<(String, String)> {
    p.iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// Test-only calendar: weekdays of 2021..=2027 are trading days except the shipped 2026 holidays.
fn multi_year_config() -> TempDir {
    let dir = temp_config();
    edit(
        dir.path(),
        "calendar.toml",
        "covered_years = [2026]",
        "covered_years = [2021, 2022, 2023, 2024, 2025, 2026, 2027]",
    );
    edit(
        dir.path(),
        "calendar.toml",
        "effective_from = \"2026-01-01\"",
        "effective_from = \"2021-01-01\"",
    );
    dir
}

/// The `[strategy.fire]` table the walk-forward validates: `[params] n = 1.5` plus keys that are
/// part of the evidence key (penalty weight) and one that is not (`enabled`).
fn table(penalty: &str) -> toml::Table {
    format!("enabled = true\npenalty_weight = {penalty}\n\n[params]\nn = 1.5\n")
        .parse()
        .unwrap()
}

fn table_with_n(n: &str) -> toml::Table {
    format!("[params]\nn = {n}\n").parse().unwrap()
}

/// `ABC` over about five years on the test calendar: four folds.
async fn long_world(rows: &[(NaiveDate, &str, &str, u32)]) -> (World, Assembly, Vec<Fold>) {
    let mut w = World::with_config(multi_year_config());
    w.add_over("ABC", A, B);
    if !rows.is_empty() {
        w.rows("ABC", rows);
    }
    let a = w.ok(&request_over(&["ABC"], A, B)).await;
    let cfg = BacktestConfig::load(w.config.path()).unwrap();
    let folds = split(a.bars("ABC").unwrap(), &cfg).unwrap();
    assert_eq!(folds.len(), 4, "fixture: four folds");
    (w, a, folds)
}

/// A one-share-lot trade on `bars[1]`..`bars[2]` with real charges and the given net P&L.
fn trade(cost: &CostModel<'_>, bars: &[Candle], net_pnl: &str, r: &str) -> Trade {
    let price = Price::snap_to_tick(d("100"), d("0.05")).unwrap();
    let fill = |side, kind, at: &Candle| {
        let leg = Leg {
            instrument_token: 7,
            symbol: "ABC".into(),
            segment: Segment::Equity,
            instrument: LegInstrument::Cash,
            product: Product::Delivery,
            side,
            qty: Qty(10),
            price,
            trade_date: bar_date(at),
        };
        Fill {
            charges: cost.charges_excl_dp(&leg).unwrap(),
            leg,
            kind,
            bar_time: at.close_time(),
            reference_price: price,
            slippage_per_unit: Decimal::ZERO,
        }
    };
    let entry = fill(LegSide::Buy, FillKind::Entry, &bars[1]);
    let exit = fill(LegSide::Sell, FillKind::TimeExit, &bars[2]);
    let (x, y) = (&entry.charges, &exit.charges);
    let charges = ChargeBreakdown {
        brokerage: x.brokerage + y.brokerage,
        stt: x.stt + y.stt,
        exchange_txn: x.exchange_txn + y.exchange_txn,
        gst: x.gst + y.gst,
        sebi: x.sebi + y.sebi,
        stamp: x.stamp + y.stamp,
        dp: Decimal::ZERO,
    };
    let net_pnl = d(net_pnl);
    Trade {
        strategy_id: "fire".into(),
        gross_pnl: net_pnl + charges.total().unwrap(),
        net_pnl,
        charges,
        risk_inr: d("100"),
        r_multiple: Some(d(r)),
        regime: None,
        entry,
        exit,
    }
}
const A: NaiveDate = NaiveDate::from_ymd_opt(2021, 1, 4).unwrap();
const B: NaiveDate = NaiveDate::from_ymd_opt(2026, 3, 30).unwrap();

fn tbl() -> toml::Table {
    table_with_n("1.5")
}

/// What the scripted closure did, in call order.
#[derive(Default)]
struct Calls {
    /// `(window, candidate, set text)` of every run.
    runs: Vec<(Window, usize, String)>,
    /// First and last bar date of each run, parallel to `runs`.
    bounds: Vec<(NaiveDate, NaiveDate)>,
}

/// Runs the walk-forward with a scripted closure. Candidate 0 clears the in-sample bar except in
/// fold `miss`. Out-of-sample base run `k` trades `base(k)` as `(net, r)` pairs; stress runs
/// (every OOS run after the last base window) trade `stress(k)`. The stamp each pass carries is
/// `stamp(is_stress)`: `None` leaves the output unstamped.
fn scripted_pass(
    w: &World,
    a: &Assembly,
    folds: &[Fold],
    miss: Option<usize>,
    base: impl Fn(usize) -> Vec<(&'static str, &'static str)>,
    stress: impl Fn(usize) -> Vec<(&'static str, &'static str)>,
    stamp: impl Fn(bool) -> Option<Decimal>,
) -> (Result<Assembled, AssembleError>, Calls) {
    scripted_pass_ex(w, a, folds, miss, None, base, stress, stamp)
}

/// As `scripted_pass`; in fold `cand1_fold` candidate 1 (n=2) is the in-sample winner instead of
/// candidate 0, so a stress pass that re-selected (always candidate 0) would be caught.
#[allow(clippy::too_many_arguments)]
fn scripted_pass_ex(
    w: &World,
    a: &Assembly,
    folds: &[Fold],
    miss: Option<usize>,
    cand1_fold: Option<usize>,
    base: impl Fn(usize) -> Vec<(&'static str, &'static str)>,
    stress: impl Fn(usize) -> Vec<(&'static str, &'static str)>,
    stamp: impl Fn(bool) -> Option<Decimal>,
) -> (Result<Assembled, AssembleError>, Calls) {
    let charges = config::load::<ChargesConfig>(w.config.path()).unwrap();
    let cost = CostModel::new(&charges, HistoryPolicy::LatestForAll, ChargeExchange::Nse);
    let all = a.bars("ABC").unwrap().to_vec();
    let sets = [params(&[("n", "1.5")]), params(&[("n", "2")])];
    let events = |_: NaiveDate| EventFlags {
        results_window: Tri::Known(false),
        policy_day: Tri::Known(false),
        option_on_own_expiry: Tri::Known(false),
    };
    let active = folds.len() - usize::from(miss.is_some());
    let mut calls = Calls::default();
    let mut oos_seen = 0_usize;
    let got = a.walk_forward(
        "ABC",
        ID,
        1,
        &tbl(),
        &sets,
        d("500000"),
        "it",
        &events,
        &mut |window, c, set, bars, env| {
            calls.runs.push((
                window,
                c,
                set.iter().map(|(k, v)| format!("{k}={v}")).collect(),
            ));
            let first = bar_date(&bars[0]);
            calls
                .bounds
                .push((first, bar_date(bars.last().expect("a window has bars"))));
            let k = folds
                .iter()
                .position(|f| {
                    let start = match window {
                        Window::InSample => f.is.start,
                        Window::OutOfSample => f.oos.start,
                    };
                    bar_date(&all[start]) == first
                })
                .expect("a window of one fold");
            let is_stress = window == Window::OutOfSample && oos_seen >= active;
            if window == Window::OutOfSample {
                oos_seen += 1;
            }
            let rows: Vec<(&str, &str)> = match window {
                Window::InSample if c == usize::from(cand1_fold == Some(k)) && miss != Some(k) => {
                    vec![("100", "1"), ("-5", "-0.05")]
                }
                Window::InSample => vec![("-5", "-0.05")],
                Window::OutOfSample if is_stress => stress(k),
                Window::OutOfSample => base(k),
            };
            let trades: Vec<Trade> = rows
                .iter()
                .map(|(net, r)| trade(&cost, bars, net, r))
                .collect();
            let _asked: Vec<_> = trades
                .iter()
                .map(|t| (env.events)(t.entry.leg.trade_date))
                .collect();
            let out = RunOutput::hand_built(trades, d("500000"));
            let m = stamp(is_stress);
            Ok(match m {
                Some(m) => out.stamped_for_test_at(&env, m),
                None => out,
            })
        },
        &w.clock,
    );
    (got, calls)
}

fn stress_multiplier(w: &World) -> Decimal {
    BacktestConfig::load(w.config.path())
        .unwrap()
        .fills
        .stress_slippage_multiplier
}

fn base_rows(_: usize) -> Vec<(&'static str, &'static str)> {
    vec![("50", "0.5")]
}

/// Fold 0 has two stress trades, the others one: the pooled mean of R is not the mean of the
/// fold means. R values 0.1, 0.3, 0.5, 0.5, 0.5 -> pooled 1.9 / 5 = 0.38 (fold means: 0.425).
fn stress_rows(k: usize) -> Vec<(&'static str, &'static str)> {
    if k == 0 {
        vec![("10", "0.1"), ("30", "0.3")]
    } else {
        vec![("50", "0.5")]
    }
}

fn win_stamp(w: &World) -> impl Fn(bool) -> Option<Decimal> {
    let m = stress_multiplier(w);
    move |stress| Some(if stress { m } else { Decimal::ONE })
}

#[tokio::test]
async fn walk_forward_stress_figure_is_pooled_oos_at_the_config_multiplier() {
    let (w, a, folds) = long_world(&[]).await;
    assert_eq!(stress_multiplier(&w), d("2"), "shipped config: 2x");
    let (got, calls) = scripted_pass(&w, &a, &folds, None, base_rows, stress_rows, win_stamp(&w));
    let got = done(got);
    // Hand computed: (0.1 + 0.3 + 0.5 + 0.5 + 0.5) / 5 = 0.38, not the base figure 0.5 and not
    // the mean of the fold means 0.425.
    assert_eq!(got.draft().stress_expectancy_r(), Some(d("0.38")));
    // The base figures of the draft are the base pass's, untouched by the stress pass.
    assert_eq!(got.draft().pooled().trades, 4);
    assert_eq!(got.draft().folds().len(), 4);
    // 4 folds x 2 candidates in sample, then 4 OOS base runs, then exactly 4 OOS stress runs.
    let is = calls
        .runs
        .iter()
        .filter(|r| r.0 == Window::InSample)
        .count();
    let oos: Vec<_> = calls
        .runs
        .iter()
        .filter(|r| r.0 == Window::OutOfSample)
        .collect();
    assert_eq!(
        is, 8,
        "no in-sample run in the stress pass (no re-selection)"
    );
    assert_eq!(oos.len(), 8);
    // Every stress run uses the set the base pass chose for that fold (candidate 0, n=1.5).
    for r in &oos[4..] {
        assert_eq!(
            (r.1, r.2.as_str()),
            (0, "n=1.5"),
            "stress re-selected a set"
        );
    }
}

/// A fold skipped in sample stays skipped in the stress pass: three stress windows, not four.
#[tokio::test]
async fn walk_forward_stress_pass_keeps_a_skipped_fold_skipped() {
    let (w, a, folds) = long_world(&[]).await;
    let (got, calls) = scripted_pass(
        &w,
        &a,
        &folds,
        Some(1),
        base_rows,
        stress_rows,
        win_stamp(&w),
    );
    let got = done(got);
    let oos = calls
        .runs
        .iter()
        .filter(|r| r.0 == Window::OutOfSample)
        .count();
    assert_eq!(oos, 6, "3 base + 3 stress OOS windows");
    // Folds 0, 2, 3 stress trades: 0.1, 0.3, 0.5, 0.5 -> 1.4 / 4 = 0.35.
    assert_eq!(got.draft().stress_expectancy_r(), Some(d("0.35")));
}

/// A config stress multiplier below the floor (2) is refused at load, never run: 1 would make the
/// stress pass a copy of the base pass. The refusal names the file and the key.
#[tokio::test]
async fn walk_forward_refuses_a_config_stress_multiplier_below_two() {
    for low in ["1", "1.9"] {
        let w = World::with_config(multi_year_config());
        edit(
            w.config.path(),
            "backtest.toml",
            "stress_slippage_multiplier = \"2\"",
            &format!("stress_slippage_multiplier = \"{low}\""),
        );
        let e = err(w.assemble(&request_over(&["ABC"], A, B)).await);
        assert!(
            matches!(&e, AssembleError::Config(msg)
                if msg.contains("backtest.toml")
                    && msg.contains("fills.stress_slippage_multiplier")),
            "multiplier {low}: {e:?}"
        );
        // The loader itself refuses it, so no later code can see a lowered floor.
        assert!(BacktestConfig::load(w.config.path()).is_err(), "{low}");
    }
}

/// The stress pass runs at the CONFIG multiplier, not a hard-coded 2: at 3 the stress windows
/// stamped 3 build a draft (8 OOS runs, figure 0.38), the same windows stamped 2 are refused
/// naming expected 3 and stamped 2, and the base windows are still held to 1.
#[tokio::test]
async fn walk_forward_stress_uses_the_config_multiplier() {
    let world = || async {
        let mut w = World::with_config(multi_year_config());
        w.add_over("ABC", A, B);
        edit(
            w.config.path(),
            "backtest.toml",
            "stress_slippage_multiplier = \"2\"",
            "stress_slippage_multiplier = \"3\"",
        );
        let a = w.ok(&request_over(&["ABC"], A, B)).await;
        let cfg = BacktestConfig::load(w.config.path()).unwrap();
        let folds = split(a.bars("ABC").unwrap(), &cfg).unwrap();
        (w, a, folds)
    };
    let (w, a, folds) = world().await;
    assert_eq!(stress_multiplier(&w), d("3"));
    let (got, calls) = scripted_pass(&w, &a, &folds, None, base_rows, stress_rows, win_stamp(&w));
    let got = done(got);
    assert_eq!(got.draft().stress_expectancy_r(), Some(d("0.38")));
    let oos = calls
        .runs
        .iter()
        .filter(|r| r.0 == Window::OutOfSample)
        .count();
    assert_eq!(oos, 8);

    // Stress windows stamped 2 while the config says 3.
    let (w, a, folds) = world().await;
    let (got, _) = scripted_pass(&w, &a, &folds, None, base_rows, stress_rows, |s| {
        Some(if s { d("2") } else { Decimal::ONE })
    });
    let e = err(got);
    assert!(
        matches!(
            &e,
            AssembleError::Backtest(BacktestError::SlippageMultiplierMismatch {
                window: Window::OutOfSample,
                expected,
                stamped,
            }) if *expected == d("3") && *stamped == d("2")
        ),
        "{e:?}"
    );

    // Base windows stamped at the stress multiplier: expected 1, stamped 3.
    let (w, a, folds) = world().await;
    let (got, _) = scripted_pass(&w, &a, &folds, None, base_rows, stress_rows, |_| {
        Some(d("3"))
    });
    let e = err(got);
    assert!(
        matches!(
            &e,
            AssembleError::Backtest(BacktestError::SlippageMultiplierMismatch { expected, stamped, .. })
                if *expected == d("1") && *stamped == d("3")
        ),
        "{e:?}"
    );
}

/// A stress pass with no trades has NO figure: `None`, not `Some(0)` and not the base figure; and
/// the verdict over it fails with the stress reason. Trades without an R multiple are the same.
#[tokio::test]
async fn walk_forward_stress_none_is_a_fail() {
    use bazaar_backtest::CostBasis;
    use bazaar_backtest::verdict::{Verdict, build_verdict};
    let (w, a, folds) = long_world(&[]).await;
    let none_rows = |_: usize| Vec::<(&'static str, &'static str)>::new();
    let (got, _) = scripted_pass(&w, &a, &folds, None, base_rows, none_rows, win_stamp(&w));
    let got = done(got);
    assert_eq!(got.draft().stress_expectancy_r(), None);
    let cfg = BacktestConfig::load(w.config.path()).unwrap();
    let a = build_verdict(
        &cfg,
        got.draft().pooled_result(),
        got.draft().stress_expectancy_r(),
        CostBasis::Dated,
    );
    let Verdict::Fail { reasons } = a.verdict() else {
        panic!("a missing stress figure must fail: {:?}", a.verdict());
    };
    assert!(
        reasons.iter().any(|r| r == "stress expectancy n/a R <= 0"),
        "{reasons:?}"
    );
}

/// The stress closure that ran at 1x: refused naming the window and both values, no draft.
#[tokio::test]
async fn walk_forward_refuses_a_stress_window_run_at_the_wrong_multiplier() {
    let (w, a, folds) = long_world(&[]).await;
    let (got, _) = scripted_pass(&w, &a, &folds, None, base_rows, stress_rows, |_| {
        Some(Decimal::ONE)
    });
    let e = err(got);
    assert!(
        matches!(
            &e,
            AssembleError::Backtest(BacktestError::SlippageMultiplierMismatch {
                window: Window::OutOfSample,
                expected,
                stamped,
            }) if *expected == d("2") && *stamped == d("1")
        ),
        "{e:?}"
    );
}

/// The base pass is held to 1x as well: a base window stamped at 2x is refused.
#[tokio::test]
async fn walk_forward_refuses_a_base_window_run_at_the_stress_multiplier() {
    let (w, a, folds) = long_world(&[]).await;
    let (got, _) = scripted_pass(&w, &a, &folds, None, base_rows, stress_rows, |_| {
        Some(d("2"))
    });
    let e = err(got);
    assert!(
        matches!(
            &e,
            AssembleError::Backtest(BacktestError::SlippageMultiplierMismatch { expected, stamped, .. })
                if *expected == d("1") && *stamped == d("2")
        ),
        "{e:?}"
    );
}

/// An unstamped stress window (base passes) is refused as not gated, and yields no draft.
#[tokio::test]
async fn walk_forward_stress_windows_are_gated() {
    let (w, a, folds) = long_world(&[]).await;
    let m = stress_multiplier(&w);
    let (got, calls) = scripted_pass(&w, &a, &folds, None, base_rows, stress_rows, move |s| {
        if s { None } else { Some(Decimal::ONE) }
    });
    let _ = m;
    let e = err(got);
    assert!(
        matches!(&e, AssembleError::Backtest(BacktestError::Invalid(msg))
            if msg == "window run not gated"),
        "{e:?}"
    );
    // The base pass ran in full before the stress pass was reached.
    assert!(
        calls
            .runs
            .iter()
            .filter(|r| r.0 == Window::OutOfSample)
            .count()
            >= 5
    );
}

/// A stress run that fails with its own error fails the walk-forward with that error (no draft
/// from the base folds alone).
#[tokio::test]
async fn walk_forward_stress_pass_failure_builds_no_draft() {
    let (w, a, folds) = long_world(&[]).await;
    let charges = config::load::<ChargesConfig>(w.config.path()).unwrap();
    let cost = CostModel::new(&charges, HistoryPolicy::LatestForAll, ChargeExchange::Nse);
    let events = |_: NaiveDate| EventFlags {
        results_window: Tri::Known(false),
        policy_day: Tri::Known(false),
        option_on_own_expiry: Tri::Known(false),
    };
    let sets = [params(&[("n", "1.5")])];
    let mut oos = 0;
    let got = a.walk_forward(
        "ABC",
        ID,
        1,
        &tbl(),
        &sets,
        d("500000"),
        "it",
        &events,
        &mut |window, _c, _set, bars, env| {
            let trades = if window == Window::InSample {
                vec![
                    trade(&cost, bars, "100", "1"),
                    trade(&cost, bars, "-5", "-0.05"),
                ]
            } else {
                oos += 1;
                if oos == 6 {
                    return Err(AssembleError::MissingRun {
                        symbol: "stress fold 2".into(),
                    });
                }
                vec![trade(&cost, bars, "50", "0.5")]
            };
            let _asked: Vec<_> = trades
                .iter()
                .map(|t| (env.events)(t.entry.leg.trade_date))
                .collect();
            let m = if oos > 4 { d("2") } else { Decimal::ONE };
            Ok(RunOutput::hand_built(trades, d("500000")).stamped_for_test_at(&env, m))
        },
        &w.clock,
    );
    let e = err(got);
    assert!(
        matches!(&e, AssembleError::MissingRun { symbol } if symbol == "stress fold 2"),
        "{e:?}"
    );
    assert_eq!(oos, 6, "nothing ran after the failed stress window");
}

/// Fold 2's in-sample winner is candidate 1 (n=2). The stress pass must reuse each fold's own
/// chosen set (no re-selection, never "candidate 0 everywhere") on exactly that fold's
/// out-of-sample bars, and pool the stress trades of each fold as returned.
#[tokio::test]
async fn walk_forward_stress_reuses_each_folds_own_set_and_oos_window() {
    let (w, a, folds) = long_world(&[]).await;
    let stress = |k: usize| -> Vec<(&'static str, &'static str)> {
        match k {
            0 => vec![("10", "0.1"), ("30", "0.3")],
            2 => vec![("20", "0.2")],
            _ => vec![("50", "0.5")],
        }
    };
    let (got, calls) = scripted_pass_ex(
        &w,
        &a,
        &folds,
        None,
        Some(2),
        base_rows,
        stress,
        win_stamp(&w),
    );
    let got = done(got);
    // Hand computed: (0.1 + 0.3 + 0.5 + 0.2 + 0.5) / 5 = 1.6 / 5 = 0.32.
    assert_eq!(got.draft().stress_expectancy_r(), Some(d("0.32")));
    let is = calls
        .runs
        .iter()
        .filter(|r| r.0 == Window::InSample)
        .count();
    assert_eq!(is, 8, "no in-sample run in the stress pass");
    let oos: Vec<usize> = (0..calls.runs.len())
        .filter(|i| calls.runs[*i].0 == Window::OutOfSample)
        .collect();
    assert_eq!(oos.len(), 8);
    for k in 0..4 {
        let (base_i, stress_i) = (oos[k], oos[4 + k]);
        let want = if k == 2 { (1, "n=2") } else { (0, "n=1.5") };
        for i in [base_i, stress_i] {
            assert_eq!(
                (calls.runs[i].1, calls.runs[i].2.as_str()),
                want,
                "fold {k} run {i} used the wrong set"
            );
        }
        assert_eq!(
            calls.bounds[stress_i], calls.bounds[base_i],
            "fold {k}: the stress window is the base fold's out-of-sample window"
        );
    }
}
