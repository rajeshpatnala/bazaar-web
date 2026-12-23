//! F9E slice 16a2 acceptance tests: the gated multi-instrument pooled walk-forward
//! (AC-23, AC-48, AC-78). Moved unchanged from the slice 16a list. Written before the code.
#![allow(dead_code, unused_imports)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(clippy::type_complexity)]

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

#[test]
fn pooled_ac23_gated_runner_builds_each_members_gate_env() {
    let (a, b) = (bars("100"), bars("100.5"));
    let mut members = [member(1, &a), member(2, &b)];
    members[1].sector = "ENERGY";
    let (ch, ps) = (charges(), sets(1));
    let p = approx_params(&ch, &ps);
    let seen: RefCell<Vec<(Window, NaiveDate, EvidenceInputs)>> = RefCell::new(Vec::new());
    let mut run = |m: usize, w: Window, _: usize, s: &WindowBars<'_>, env: GateEnv<'_>| {
        assert_eq!(env.sector, members[m].sector);
        let last = date_of(s.last().unwrap());
        seen.borrow_mut().push((w, last, env.evidence));
        // Fold 1 clears no in-sample bar.
        let net = if w == Window::InSample && last == is_windows()[1].1 {
            ("-50", "-0.5")
        } else {
            ("50", "0.5")
        };
        Ok(costed(&p.cost, winner_loser(members[m].token, s, net.0, net.1)).stamped_for_test(&env))
    };
    let (r, _) = walk_forward_pooled_gated(
        &cfg(),
        &gate(),
        &members,
        &p,
        &quiet,
        Decimal::ONE,
        &mut run,
    )
    .unwrap();
    assert!(r.folds[1].skipped_in_is);
    let seen = seen.into_inner();
    // 5 IS runs and 4 OOS runs per member: the skipped fold runs OOS for nobody.
    assert_eq!(seen.iter().filter(|x| x.0 == Window::InSample).count(), 10);
    assert_eq!(
        seen.iter().filter(|x| x.0 == Window::OutOfSample).count(),
        8
    );
    for (w, last, ev) in seen {
        assert_eq!(ev.cost_basis, Tri::Known(CostBasis::Approximate));
        if w == Window::InSample {
            assert_eq!(ev.oos_trades, Tri::Known(u32::MAX));
            continue;
        }
        let fold = oos_windows().iter().position(|x| x.1 == last).unwrap();
        let is = &r.folds[fold].is;
        // The pooled in-sample figures of the chosen set: 2 trades from each member.
        assert_eq!(is.r_trades, 4);
        assert_eq!(ev.oos_trades, Tri::Known(4));
        assert_eq!(ev.profit_factor, Tri::Known(is.profit_factor.unwrap()));
        assert_eq!(ev.expectancy_r, Tri::Known(is.expectancy_r.unwrap()));
    }
}

#[test]
fn pooled_ac48_gated_runner_refuses_another_cost_models_charges_naming_the_member() {
    let (a, b) = (bars("100"), bars("100.5"));
    let members = [member(1, &a), member(2, &b)];
    let (ch, ps) = (charges(), sets(1));
    let p = approx_params(&ch, &ps);
    for (window, last) in [
        (Window::InSample, is_windows()[2].1),
        (Window::OutOfSample, oos_windows()[2].1),
    ] {
        let mut run = |m: usize, w: Window, _: usize, s: &WindowBars<'_>, env: GateEnv<'_>| {
            let mut o = costed(&p.cost, winner_loser(members[m].token, s, "50", "0.5"));
            if m == 1 && w == window && date_of(s.last().unwrap()) == last {
                o.trades[0].exit.charges.stt += d("1");
            }
            Ok(o.stamped_for_test(&env))
        };
        let err = walk_forward_pooled_gated(
            &cfg(),
            &gate(),
            &members,
            &p,
            &quiet,
            Decimal::ONE,
            &mut run,
        )
        .map(|_| ())
        .expect_err("tampered charges");
        match err {
            BacktestError::PooledRun {
                token,
                fold,
                window: failed,
                source,
            } => {
                assert_eq!((token, fold, failed), (2, 2, window));
                assert!(
                    source
                        .to_string()
                        .contains("recorded charges differ from the runner's cost model"),
                    "{source}"
                );
            }
            other => panic!("wrong error: {other:?}"),
        }
    }
}

/// Delivery charges whose buy and sell rate sets carry different `verified_on` dates.
fn dated_charges() -> ChargesConfig {
    let row = |side: &str, v: &str| {
        format!(
            "[[rate_set]]\nexchange = \"NSE\"\nsegment = \"equity_delivery\"\nside = \"{side}\"\n\
             effective_from = \"2026-01-01\"\nverified_on = \"{v}\"\nsource = \"test\"\n\
             turnover_basis = \"notional\"\nbrokerage = {{ kind = \"zero\" }}\n\
             stt_ctt_pct = \"0\"\nexchange_txn_pct = \"0\"\nsebi_per_crore = \"0\"\n\
             ipft_pct = \"0\"\nstamp_pct = \"0\"\n\n"
        )
    };
    let mut t = String::from(
        "schema_version = 1\nverified_on = \"2026-03-10\"\nsource = \"test\"\n\n\
         [meta]\nbroker = \"t\"\ncurrency = \"INR\"\nmax_age_days = 90\n\
         history_policy = \"effective_dated\"\n\n\
         [gst]\nrate_pct = \"18\"\nverified_on = \"2026-03-01\"\nsource = \"test\"\n\n\
         [dp]\nper_scrip_total = \"15.34\"\nincludes_gst = true\nverified_on = \"2026-03-15\"\n\
         source = \"test\"\n\n",
    );
    t += &row("buy", "2026-02-01");
    t += &row("sell", "2026-04-01");
    config::parse_str(&t).unwrap()
}

#[test]
fn pooled_ac23_gated_charges_range_covers_every_members_runs() {
    let (a, b) = (bars("100"), bars("100.5"));
    let members = [member(1, &a), member(2, &b)];
    let (ch, ps) = (dated_charges(), sets(1));
    let p = approx_params(&ch, &ps);
    // AAA only ever charges buy legs; only BBB's in-sample runs charge sell legs.
    let one_sided = |token: u32, side: LegSide, s: &WindowBars<'_>| {
        let at = s.last().unwrap().close_time().with_timezone(&Kolkata);
        let mut t = trade(token, at, "10", "0.1");
        t.entry.leg.side = side;
        t.exit.leg.side = side;
        t
    };
    let mut run = |m: usize, w: Window, _: usize, s: &WindowBars<'_>, env: GateEnv<'_>| {
        let trades = match (m, w) {
            (0, _) => vec![one_sided(1, LegSide::Buy, s)],
            (_, Window::InSample) => vec![one_sided(2, LegSide::Sell, s)],
            _ => Vec::new(),
        };
        Ok(costed(&p.cost, out(trades)).stamped_for_test(&env))
    };
    let (_, used) = walk_forward_pooled_gated(
        &cfg(),
        &gate(),
        &members,
        &p,
        &quiet,
        Decimal::ONE,
        &mut run,
    )
    .unwrap();
    let legs = [LegSide::Buy, LegSide::Sell]
        .map(|side| fill(1, side, FillKind::Entry, ist(day(2024, 5, 7), 15, 30)).leg);
    assert_eq!(used, ChargesEvidence::from_legs(&p.cost, &legs).unwrap());
    let text = format!("{used:?}");
    assert!(
        text.contains("2026-02-01") && text.contains("2026-04-01"),
        "{text}"
    );
}

/// PR 387 deferral (QUAN-387-6): a member with no bars in a window adds no capital to that
/// window's drawdown percentage.
#[test]
fn pooled_fold_drawdown_pct_excludes_members_without_bars() {
    let a = bars("100");
    // Member 2 has no November or December 2024: fold 3's out-of-sample window.
    let b: Vec<Candle> = bars("100.5")
        .into_iter()
        .filter(|c| !(date_of(c).year() == 2024 && date_of(c).month() >= 11))
        .collect();
    let members = [member(1, &a), member(2, &b)];
    let mut run = |m: usize, _: Window, _: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
        let mut o = winner_loser(members[m].token, s, "90", "0.9");
        let at = |c: &Candle| c.close_time().with_timezone(&Kolkata);
        if let (Some(f), Some(l)) = (s.first(), s.last()) {
            let end = if m == 0 { "99000" } else { "100000" };
            o.equity = vec![
                bazaar_backtest::types::EquityPoint {
                    time: at(f),
                    equity: d("100000"),
                },
                bazaar_backtest::types::EquityPoint {
                    time: at(l),
                    equity: d(end),
                },
            ];
        }
        Ok(o)
    };
    let r = run_pooled(&members, 1, &mut run).unwrap();
    let m3 = r.folds[3].oos.as_ref().expect("fold 3 runs out of sample");
    assert_eq!(m3.drawdown.max_abs, d("1000"));
    // Only member 1 (capital 100000) is in the window: 1000 / 100000, not 1000 / 200000.
    assert_eq!(m3.drawdown.max_pct, d("0.01"));
    // A window where both members have bars still uses both members' capital.
    let m0 = r.folds[0].oos.as_ref().expect("fold 0 runs out of sample");
    assert_eq!(m0.drawdown.max_pct, d("0.005"));
}

/// PR 387 deferral (CR-387-2, SEC-387-1): the shared calendar is the sorted union of close
/// times, whatever the member order or overlap; interleaved members give the same folds as
/// one member holding every bar.
#[test]
fn pooled_calendar_is_sorted_union_of_close_times() {
    let all = bars("100");
    let odd: Vec<Candle> = all.iter().step_by(2).cloned().collect();
    // Odd-position bars plus every third bar: overlaps `odd` on shared close times.
    let rest: Vec<Candle> = all
        .iter()
        .enumerate()
        .filter(|(i, _)| i % 2 == 1 || i % 3 == 0)
        .map(|(_, c)| c.clone())
        .collect();
    let folds_of = |members: &[PooledInstrument<'_>]| {
        let mut run =
            |m: usize, _: Window, _: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
                Ok(winner_loser(members[m].token, s, "50", "0.5"))
            };
        let r = run_pooled(members, 1, &mut run).unwrap();
        (
            r.folds.len(),
            r.folds
                .iter()
                .map(|f| f.oos.as_ref().map(|m| m.trades))
                .collect::<Vec<_>>(),
            r.missing.len(),
        )
    };
    let single = folds_of(&[member(9, &all)]);
    let forward = folds_of(&[member(1, &odd), member(2, &rest)]);
    let reversed = folds_of(&[member(2, &rest), member(1, &odd)]);
    assert_eq!(forward.0, single.0, "same fold calendar as the full member");
    assert_eq!(forward, reversed, "member order never changes the calendar");
}
