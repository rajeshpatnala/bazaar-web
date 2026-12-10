//! F9E slice 16a acceptance tests: the multi-instrument pooled walk-forward
//! (AC-23, AC-24, AC-48, AC-49, AC-50, AC-66). Written before the code.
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
    PooledMember, PooledResult, pooled_walk_forward, pooled_walk_forward_gated,
};
use bazaar_backtest::walkforward::{ParamSet, WfParams, Window, WindowBars, split, walk_forward};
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

fn member<'a>(token: u32, symbol: &'a str, bars: &'a [Candle]) -> PooledMember<'a> {
    PooledMember {
        instrument_token: token,
        symbol,
        sector: "IT",
        bars,
    }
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
    RunOutput {
        trades,
        equity: Vec::new(),
        skipped: 0,
        lot_skips: Vec::new(),
        snapshot_dates: Vec::new(),
    }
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
    }
}

/// Run the pooled walk-forward with `n_sets` parameter sets over `members`.
fn run_pooled(
    members: &[PooledMember<'_>],
    n_sets: usize,
    run: &mut dyn FnMut(
        usize,
        Window,
        usize,
        &WindowBars<'_>,
        Option<EvidenceInputs>,
    ) -> Result<RunOutput, BacktestError>,
) -> Result<PooledResult, BacktestError> {
    let (ch, ps) = (charges(), sets(n_sets));
    pooled_walk_forward(&cfg(), members, &params(&ch, &ps), run)
}

/// Index of the fold whose OOS window ends on the slice's last bar.
fn oos_fold(s: &WindowBars<'_>) -> usize {
    let last = date_of(s.last().expect("OOS window has bars"));
    oos_windows()
        .iter()
        .position(|w| w.1 == last)
        .expect("a known OOS end")
}

#[test]
fn pooled_ac23_shares_one_fold_calendar_pools_oos_and_counts_distinct_sets() {
    // The first member is the short one: the calendar is not simply the first member's.
    let (full, late) = (bars("100"), bars("100.5"));
    let late: Vec<Candle> = late
        .into_iter()
        .filter(|c| date_of(c) >= day(2024, 7, 1))
        .collect();
    let third = bars("99.5");
    let members = [
        member(1, "LATE", &late),
        member(2, "AAA", &full),
        member(3, "BBB", &third),
    ];
    // Four declared sets, three distinct.
    let mut declared = sets(3);
    declared.push(declared[1].clone());
    let oos_calls: RefCell<Vec<(usize, usize, usize)>> = RefCell::new(Vec::new());
    let handed_out: RefCell<u32> = RefCell::new(0);
    let full_calls: RefCell<BTreeSet<(bool, NaiveDate, NaiveDate)>> = RefCell::new(BTreeSet::new());
    let mut run = |m: usize, w: Window, c: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
        if m != 0 {
            full_calls.borrow_mut().insert((
                w == Window::OutOfSample,
                date_of(s.first().unwrap()),
                date_of(s.last().unwrap()),
            ));
        }
        if w == Window::OutOfSample {
            // The fold by the window's last date (every member's data runs to its window end).
            oos_calls.borrow_mut().push((oos_fold(s), m, c));
            *handed_out.borrow_mut() += 2;
        }
        let token = u32::try_from(m).unwrap() + 1;
        Ok(winner_loser(
            token,
            s,
            ["40", "60", "50"][c],
            ["0.4", "0.6", "0.5"][c],
        ))
    };
    let (ch, cfg) = (charges(), cfg());
    let r = pooled_walk_forward(&cfg, &members, &params(&ch, &declared), &mut run).unwrap();

    let expected: BTreeSet<_> = is_windows()
        .iter()
        .map(|w| (false, w.0, w.1))
        .chain(oos_windows().iter().map(|w| (true, w.0, w.1)))
        .collect();
    assert_eq!(full_calls.into_inner(), expected, "one shared calendar");
    assert_eq!(r.walk_forward.folds.len(), 5);
    // Distinct sets (3), not the declared 4 and not times the 3 instruments.
    assert_eq!(r.walk_forward.trials, cfg.trials.total_trials(3));
    assert_eq!(r.walk_forward.param_sets, sets(3));
    // One choice per fold, used by every instrument's OOS run.
    for (fold, _, cand) in oos_calls.into_inner() {
        assert_eq!(cand, r.walk_forward.folds[fold].chosen);
        assert_eq!(cand, 1);
    }
    // Every OOS trade of every instrument is pooled.
    let handed_out = handed_out.into_inner();
    assert!(handed_out >= 20, "AAA and BBB alone make 20");
    assert_eq!(r.walk_forward.pooled.trades, handed_out);
    assert_eq!(r.walk_forward.oos_trades.len(), handed_out as usize);
}

#[test]
fn pooled_ac23_trial_penalty_is_for_distinct_sets_not_times_instruments() {
    let (a, b, c) = (bars("100"), bars("100.5"), bars("99.5"));
    let members = [
        member(1, "AAA", &a),
        member(2, "BBB", &b),
        member(3, "CCC", &c),
    ];
    // Profit factor 1.35: clears the one-trial bar (1.3), not the bar for 3 trials (1.4).
    let mut run = |m: usize, _: Window, _: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
        let at = s.last().unwrap().close_time().with_timezone(&Kolkata);
        let token = members[m].instrument_token;
        Ok(out(vec![
            trade(token, at, "135", "1.35"),
            trade(token, at, "-100", "-1.0"),
        ]))
    };
    let r = run_pooled(&members, 1, &mut run).unwrap();
    assert!(r.walk_forward.folds.iter().all(|f| !f.skipped_in_is));
    assert_eq!(r.walk_forward.trials, cfg().trials.total_trials(1));
}

#[test]
fn pooled_is_choice_uses_r_not_rupees() {
    let (a, b) = (bars("100"), bars("100.5"));
    let members = [member(1, "AAA", &a), member(2, "BBB", &b)];
    let oos_candidates: RefCell<Vec<usize>> = RefCell::new(Vec::new());
    let mut run = |m: usize, w: Window, c: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
        if w == Window::OutOfSample {
            oos_candidates.borrow_mut().push(c);
        }
        let token = u32::try_from(m).unwrap() + 1;
        let at = s.last().unwrap().close_time().with_timezone(&Kolkata);
        // Set 0: 9,900 rupees, sum 1.95 R (higher mean R). Set 1: 95 rupees, sum 4.95 R.
        // Set 2: far more gross rupees than any, but only 0.95 R after charges.
        let trades = if c == 2 {
            let mut win = trade(token, at, "100", "1.0");
            win.gross_pnl = d("100000");
            win.charges.stt = d("99900");
            vec![win, trade(token, at, "-5", "-0.05")]
        } else if c == 0 {
            vec![
                trade(token, at, "10000", "2.0"),
                trade(token, at, "-100", "-0.05"),
            ]
        } else {
            let mut t = vec![trade(token, at, "10", "0.5"); 10];
            t.push(trade(token, at, "-5", "-0.05"));
            t
        };
        Ok(out(trades))
    };
    let r = run_pooled(&members, 3, &mut run).unwrap();
    assert!(r.walk_forward.folds.iter().all(|f| f.chosen == 1));
    assert!(oos_candidates.into_inner().iter().all(|&c| c == 1));
}

#[test]
fn pooled_ac23_is_choice_sums_r_across_instruments() {
    let (a, b) = (bars("100"), bars("100.5"));
    // AAA alone prefers set 0 (3 R vs 2 R); the pool prefers set 1 (4 R vs 3.5 R).
    for flipped in [false, true] {
        let mut members = [member(1, "AAA", &a), member(2, "BBB", &b)];
        if flipped {
            members.reverse();
        }
        let tokens = [members[0].instrument_token, members[1].instrument_token];
        let mut run =
            |m: usize, _: Window, c: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
                let token = tokens[m];
                let (net, r) = match (token, c) {
                    (1, 0) => ("305", "3.05"),
                    (1, _) => ("205", "2.05"),
                    (_, 0) => ("55", "0.55"),
                    _ => ("205", "2.05"),
                };
                Ok(winner_loser(token, s, net, r))
            };
        let r = run_pooled(&members, 2, &mut run).unwrap();
        assert!(
            r.walk_forward.folds.iter().all(|f| f.chosen == 1),
            "flipped={flipped}"
        );
        // The IS metrics shown for the fold are the pooled ones: 2 trades from each instrument.
        assert!(r.walk_forward.folds.iter().all(|f| f.is.trades == 4));
    }
}

/// Chosen set and skip flag of each fold when every run of set `c` returns `per_set[c]`
/// (a list of `(net, r)` trades) for both instruments.
fn choices(per_set: &[&[(&str, &str)]]) -> Vec<(usize, bool)> {
    let (a, b) = (bars("100"), bars("100.5"));
    let members = [member(1, "AAA", &a), member(2, "BBB", &b)];
    let mut run = |m: usize, _: Window, c: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
        let at = s.last().unwrap().close_time().with_timezone(&Kolkata);
        let token = members[m].instrument_token;
        Ok(out(per_set[c]
            .iter()
            .map(|(net, r)| trade(token, at, net, r))
            .collect()))
    };
    run_pooled(&members, per_set.len(), &mut run)
        .unwrap()
        .walk_forward
        .folds
        .iter()
        .map(|f| (f.chosen, f.skipped_in_is))
        .collect()
}

#[test]
fn pooled_ac23_tie_on_summed_r_takes_the_lowest_index() {
    // Equal summed R; set 1 earns ten times the rupees.
    let got = choices(&[
        &[("100", "1.0"), ("-5", "-0.05")],
        &[("1000", "1.0"), ("-50", "-0.05")],
    ]);
    assert_eq!(got, vec![(0, false); 5]);
}

#[test]
fn pooled_ac23_only_sets_that_clear_the_is_bar_are_ranked_on_r() {
    // Set 1 has the higher summed R but profit factor 1.11 on rupees: below the bar.
    let got = choices(&[
        &[("100", "1.0"), ("-5", "-0.05")],
        &[("100", "5.0"), ("-90", "-0.1")],
    ]);
    assert_eq!(got, vec![(0, false); 5]);
}

#[test]
fn pooled_ac23_when_no_set_clears_the_bar_the_best_summed_r_is_shown_and_not_run() {
    // Both lose rupees overall. Set 0 loses fewer rupees, set 1 has the higher summed R.
    let got = choices(&[&[("-1", "-0.9")], &[("-100", "-0.2")]]);
    assert_eq!(got, vec![(1, true); 5]);
}

#[test]
fn pooled_ac24_missing_bars_are_listed_and_never_padded() {
    let full = bars("100");
    // Listed from June 2024: lacks bars in folds 0, 1 and 2.
    let late: Vec<Candle> = bars("100.5")
        .into_iter()
        .filter(|c| date_of(c) >= day(2024, 6, 3))
        .collect();
    // A hole over November 2024: inside folds 3 and 4 only.
    let holed: Vec<Candle> = bars("99.5")
        .into_iter()
        .filter(|c| !(date_of(c).year() == 2024 && date_of(c).month() == 11))
        .collect();
    let members = [
        member(1, "LATE", &late),
        member(2, "FULL", &full),
        member(3, "HOLE", &holed),
    ];
    let mut run = |m: usize, _: Window, _: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
        let own = members[m].bars;
        let given = s.with_history();
        // Exactly a stretch of this member's own bars: nothing invented, filled or borrowed.
        assert!(!s.is_empty(), "no run for a window without bars");
        assert!(
            own.windows(given.len()).any(|w| w == given),
            "{} was given bars it does not have",
            members[m].symbol
        );
        Ok(winner_loser(members[m].instrument_token, s, "50", "0.5"))
    };
    let r = run_pooled(&members, 1, &mut run).unwrap();
    assert_eq!(r.walk_forward.folds.len(), 5);
    assert_eq!(
        r.missing,
        vec![
            vec!["LATE".to_owned()],
            vec!["LATE".to_owned()],
            vec!["LATE".to_owned()],
            vec!["HOLE".to_owned()],
            vec!["HOLE".to_owned()],
        ]
    );
}

#[test]
fn pooled_ac24_nothing_is_listed_missing_when_every_member_has_every_bar() {
    let (a, b) = (bars("100"), bars("100.5"));
    let members = [member(1, "AAA", &a), member(2, "BBB", &b)];
    let mut run = |m: usize, _: Window, _: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
        Ok(winner_loser(members[m].instrument_token, s, "50", "0.5"))
    };
    let r = run_pooled(&members, 1, &mut run).unwrap();
    assert_eq!(r.missing, vec![Vec::<String>::new(); 5]);
}

#[test]
fn pooled_ac24_a_fold_window_no_member_has_counts_as_zero_and_lists_everyone() {
    // Nobody has November or December 2024: fold 3's whole out-of-sample window.
    let cut = |close: &str| -> Vec<Candle> {
        bars(close)
            .into_iter()
            .filter(|c| !(date_of(c).year() == 2024 && date_of(c).month() >= 11))
            .collect()
    };
    let (a, b) = (cut("100"), cut("100.5"));
    let members = [member(1, "AAA", &a), member(2, "BBB", &b)];
    let mut run = |m: usize, _: Window, _: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
        assert!(!s.is_empty(), "no run for a window without bars");
        Ok(winner_loser(members[m].instrument_token, s, "50", "0.5"))
    };
    let r = run_pooled(&members, 1, &mut run).unwrap();
    assert_eq!(r.walk_forward.folds.len(), 5, "the fold is not dropped");
    assert_eq!(
        r.walk_forward.folds[3].oos.as_ref().map_or(0, |m| m.trades),
        0
    );
    assert_eq!(r.missing[3], vec!["AAA".to_owned(), "BBB".to_owned()]);
}

#[test]
fn pooled_run_fails_whole_on_instrument_error() {
    let (a, b, c) = (bars("100"), bars("100.5"), bars("99.5"));
    let members = [
        member(1, "AAA", &a),
        member(2, "BBB", &b),
        member(3, "CCC", &c),
    ];
    // Fold index 2, once in its in-sample run and once in its out-of-sample run.
    for (window, last) in [
        (Window::InSample, is_windows()[2].1),
        (Window::OutOfSample, oos_windows()[2].1),
    ] {
        let mut run =
            |m: usize, w: Window, _: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
                if m == 2 && w == window && date_of(s.last().unwrap()) == last {
                    return Err(BacktestError::Invalid("engine boom".into()));
                }
                Ok(winner_loser(members[m].instrument_token, s, "50", "0.5"))
            };
        let err = run_pooled(&members, 1, &mut run).expect_err("no partial pooled result");
        assert!(err.to_string().contains("CCC"), "{err}");
        match err {
            BacktestError::PooledInstrument {
                symbol,
                fold,
                source,
            } => {
                assert_eq!(symbol, "CCC", "{window:?}");
                assert_eq!(fold, 2, "{window:?}");
                assert_eq!(*source, BacktestError::Invalid("engine boom".into()));
            }
            other => panic!("wrong error: {other:?}"),
        }
    }
}

#[test]
fn pooled_one_instrument_matches_single() {
    let b = bars("100");
    let c = cfg();
    // Rupees are 100 x R, so choosing on R and on rupees agree. Results differ per fold and
    // candidate: fold 1 clears no in-sample bar, fold 2 has no OOS trade.
    let result_for = |w: Window, cand: usize, s: &WindowBars<'_>| {
        let last = date_of(s.last().unwrap());
        if w == Window::InSample && last == is_windows()[1].1 {
            let at = ist(last, 15, 30);
            return out(vec![
                trade(1, at, "-10", "-0.1"),
                trade(1, at, "-5", "-0.05"),
            ]);
        }
        if w == Window::OutOfSample && last == oos_windows()[2].1 {
            return out(Vec::new());
        }
        let favourite = usize::try_from(last.month()).unwrap() % 3;
        if cand == favourite {
            winner_loser(1, s, "90", "0.9")
        } else {
            winner_loser(1, s, "40", "0.4")
        }
    };
    let (ch, ps) = (charges(), sets(3));
    let mut single_run = |w: Window, cand: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
        Ok(result_for(w, cand, s))
    };
    let single = walk_forward(&c, &b, &params(&ch, &ps), &mut single_run).unwrap();
    let evidence: RefCell<Vec<(Window, Option<EvidenceInputs>)>> = RefCell::new(Vec::new());
    let mut pooled_run =
        |_: usize, w: Window, cand: usize, s: &WindowBars<'_>, ev: Option<EvidenceInputs>| {
            evidence.borrow_mut().push((w, ev));
            Ok(result_for(w, cand, s))
        };
    let members = [member(1, "AAA", &b)];
    let pooled = pooled_walk_forward(&c, &members, &params(&ch, &ps), &mut pooled_run).unwrap();

    // The fixture really exercises a skipped fold and an empty OOS fold.
    assert!(single.folds[1].skipped_in_is);
    assert_eq!(single.folds[2].oos.as_ref().map(|m| m.trades), Some(0));
    assert_eq!(pooled.walk_forward, single);
    // IS runs get no gate evidence; OOS runs always do.
    assert!(
        evidence
            .into_inner()
            .iter()
            .all(|(w, ev)| ev.is_some() == (*w == Window::OutOfSample))
    );
}

#[test]
fn pooled_totals_equal_instrument_sums() {
    let (a, b, c) = (bars("100"), bars("100.5"), bars("99.5"));
    let members = [
        member(1, "AAA", &a),
        member(2, "BBB", &b),
        member(3, "CCC", &c),
    ];
    let expected: RefCell<[(u32, Decimal); 5]> = RefCell::new([(0, Decimal::ZERO); 5]);
    let mut run = |m: usize, w: Window, _: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
        let token = members[m].instrument_token;
        if w == Window::InSample {
            // Fold 1 clears no in-sample bar, so it has no OOS run.
            if date_of(s.last().unwrap()) == is_windows()[1].1 {
                return Ok(winner_loser(token, s, "-50", "-0.5"));
            }
            return Ok(winner_loser(token, s, "50", "0.5"));
        }
        let fold = oos_fold(s);
        assert_ne!(fold, 1, "a skipped fold has no OOS run");
        // Fold 2 has no OOS trade in any instrument.
        if fold == 2 {
            return Ok(out(Vec::new()));
        }
        let at = s.last().unwrap().close_time().with_timezone(&Kolkata);
        // Member m makes m + 1 trades, with paise that differ per member and fold.
        let trades: Vec<Trade> = (0..=m)
            .map(|i| {
                let net = Decimal::new(i64::try_from(1005 + 700 * m + 13 * fold + i).unwrap(), 2);
                trade_between(token, at, at, net, Some(d("0.5")))
            })
            .collect();
        let mut e = expected.borrow_mut();
        for t in &trades {
            e[fold].0 += 1;
            e[fold].1 += t.net_pnl;
        }
        Ok(out(trades))
    };
    let r = run_pooled(&members, 1, &mut run).unwrap();
    let expected = expected.into_inner();
    assert_eq!(
        r.walk_forward.folds.len(),
        5,
        "empty and skipped folds are not dropped"
    );
    for (i, fold) in r.walk_forward.folds.iter().enumerate() {
        let got = fold
            .oos
            .as_ref()
            .map_or((0, Decimal::ZERO), |m| (m.trades, m.net_pnl));
        assert_eq!(got, expected[i], "fold {i}");
        assert_eq!(fold.skipped_in_is, i == 1, "fold {i}");
        assert_eq!(fold.oos.is_none(), i == 1, "fold {i}");
    }
    assert_eq!(expected[1], (0, Decimal::ZERO));
    assert_eq!(expected[2], (0, Decimal::ZERO));
    assert_eq!(expected[0].0, 6);
    assert_eq!(r.walk_forward.pooled.trades, 18);
    assert_eq!(
        r.walk_forward.pooled.net_pnl,
        expected.iter().map(|e| e.1).sum::<Decimal>()
    );
}

#[test]
fn pooled_is_choice_ignores_oos_bars() {
    let (base_a, base_b) = (bars("100"), bars("100.5"));
    // Set 1 wins only if it can see a close above 150.
    let folds_with = |a: &[Candle], b: &[Candle]| -> Vec<(usize, Metrics)> {
        let members = [member(1, "AAA", a), member(2, "BBB", b)];
        let mut run =
            |m: usize, _: Window, cand: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
                let seen = s.with_history().iter().any(|x| x.close() > d("150"));
                let (net, r) = match (cand, seen) {
                    (0, _) => ("105", "1.05"),
                    (_, true) => ("305", "3.05"),
                    (_, false) => ("55", "0.55"),
                };
                Ok(winner_loser(members[m].instrument_token, s, net, r))
            };
        run_pooled(&members, 2, &mut run)
            .unwrap()
            .walk_forward
            .folds
            .iter()
            .map(|f| (f.chosen, f.is.clone()))
            .collect()
    };
    let base = folds_with(&base_a, &base_b);
    assert!(base.iter().all(|f| f.0 == 0));

    for k in 0..5 {
        // Rewrite every bar of both instruments after fold k's in-sample end.
        let rewrite = |bars: &[Candle]| -> Vec<Candle> {
            bars.iter()
                .map(|x| {
                    if date_of(x) > is_windows()[k].1 {
                        let px = [d("100"), d("200"), d("99"), d("180")];
                        Candle::new(x.close_time(), Interval::Day, px, 1000, true).unwrap()
                    } else {
                        x.clone()
                    }
                })
                .collect()
        };
        let changed = folds_with(&rewrite(&base_a), &rewrite(&base_b));
        assert_eq!(changed[..=k], base[..=k], "fold {k}");
        // The rewrite is visible to the next fold's in-sample window, so the probe works.
        if k + 1 < 5 {
            assert_eq!(changed[k + 1].0, 1, "fold {}", k + 1);
        }
    }
}

#[test]
fn pooled_ac50_uneven_histories_never_see_past_their_window() {
    let mut c = cfg();
    c.walk_forward.warmup_bars = 20;
    let full = bars("100");
    let late: Vec<Candle> = bars("100.5")
        .into_iter()
        .filter(|x| date_of(x) >= day(2024, 6, 3))
        .collect();
    let holed: Vec<Candle> = bars("99.5")
        .into_iter()
        .filter(|x| !(date_of(x).year() == 2024 && date_of(x).month() == 3))
        .collect();
    let members = [
        member(1, "LATE", &late),
        member(2, "FULL", &full),
        member(3, "HOLE", &holed),
    ];
    // The shared calendar is the full one; folds are cut by date, never by bar index.
    let folds = split(&full, &c).unwrap();
    assert!(folds.len() >= 3);
    let dates = |r: &std::ops::Range<usize>| (date_of(&full[r.start]), date_of(&full[r.end - 1]));
    let is: Vec<_> = folds.iter().map(|f| dates(&f.is)).collect();
    let oos: Vec<_> = folds.iter().map(|f| dates(&f.oos)).collect();
    assert!(is.iter().zip(&oos).all(|(i, o)| i.1 < o.0), "disjoint");
    let mut run = |m: usize, w: Window, _: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
        let own = members[m].bars;
        let windows = if w == Window::InSample { &is } else { &oos };
        let given: Vec<Candle> = s.to_vec();
        // The window is exactly this member's bars between one fold's two dates.
        let (from, _) = windows
            .iter()
            .find(|(from, to)| {
                let want: Vec<Candle> = own
                    .iter()
                    .filter(|x| date_of(x) >= *from && date_of(x) <= *to)
                    .cloned()
                    .collect();
                want == given
            })
            .copied()
            .unwrap_or_else(|| panic!("{}: not a fold window", members[m].symbol));
        // Warm-up is this member's own bars, all before the window.
        let history = &s.with_history()[..s.warmup()];
        let before: Vec<Candle> = own.iter().filter(|x| date_of(x) < from).cloned().collect();
        assert!(history.len() <= 20);
        assert_eq!(history, &before[before.len() - history.len()..]);
        Ok(winner_loser(members[m].instrument_token, s, "50", "0.5"))
    };
    let (ch, ps) = (charges(), sets(1));
    let r = pooled_walk_forward(&c, &members, &params(&ch, &ps), &mut run).unwrap();
    assert_eq!(r.walk_forward.folds.len(), folds.len());
}

#[test]
fn per_instrument_table_sums_to_pooled() {
    let (a, b, c) = (bars("100"), bars("100.5"), bars("99.5"));
    // Given out of token order; NOBARS has no bar at all.
    let members = [
        member(22, "BBB", &b),
        member(33, "IDLE", &c),
        member(11, "AAA", &a),
        member(44, "NOBARS", &[]),
    ];
    // (trades, net after charges, sum R) the closure handed out in OOS, per member.
    let expected: RefCell<[(u32, Decimal, Decimal); 4]> =
        RefCell::new([(0, Decimal::ZERO, Decimal::ZERO); 4]);
    let mut run = |m: usize, w: Window, _: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
        let token = members[m].instrument_token;
        let at = s.last().unwrap().close_time().with_timezone(&Kolkata);
        if w == Window::InSample {
            return Ok(winner_loser(token, s, "50", "0.5"));
        }
        let trades = match token {
            11 => vec![
                trade_between(token, at, at, d("30.15"), Some(d("0.3015"))),
                // No R multiple: counts as a trade and as rupees, adds nothing to sum R.
                trade_between(token, at, at, d("7.40"), None),
            ],
            22 => vec![trade(token, at, "-12.35", "-0.1235")],
            _ => Vec::new(),
        };
        let mut e = expected.borrow_mut();
        for t in &trades {
            e[m].0 += 1;
            e[m].1 += t.net_pnl;
            e[m].2 += t.r_multiple.unwrap_or_default();
        }
        Ok(out(trades))
    };
    let r = run_pooled(&members, 1, &mut run).unwrap();
    let expected = expected.into_inner();

    // Known vector over 5 folds.
    assert_eq!(expected[2], (10, d("187.75"), d("1.5075")));
    assert_eq!(expected[0], (5, d("-61.75"), d("-0.6175")));
    assert_eq!(r.instruments.len(), 4, "one row per member");
    let order: Vec<u32> = r.instruments.iter().map(|x| x.instrument_token).collect();
    assert_eq!(order, vec![11, 22, 33, 44]);
    assert!(r.missing.iter().all(|f| f == &["NOBARS".to_owned()]));
    // The trades without an R multiple count as trades, not as R trades.
    assert_eq!(r.walk_forward.pooled.trades, 15);
    assert_eq!(r.walk_forward.pooled.r_trades, 10);
    for (m, want) in members.iter().zip(expected) {
        let row = r
            .instruments
            .iter()
            .find(|row| row.instrument_token == m.instrument_token)
            .expect("a row per member, zeros when no trades");
        assert_eq!(row.symbol, m.symbol);
        assert_eq!((row.trades, row.net_pnl, row.sum_r), want, "{}", m.symbol);
    }
    let rows = &r.instruments;
    assert_eq!(
        rows.iter().map(|x| x.trades).sum::<u32>(),
        r.walk_forward.pooled.trades
    );
    assert_eq!(
        rows.iter().map(|x| x.net_pnl).sum::<Decimal>(),
        r.walk_forward.pooled.net_pnl
    );
    assert_eq!(
        rows.iter().map(|x| x.sum_r).sum::<Decimal>(),
        r.walk_forward
            .oos_trades
            .iter()
            .filter_map(|t| t.r_multiple)
            .sum::<Decimal>()
    );
}

#[test]
fn pooled_ac66_rows_are_all_zero_when_no_fold_runs_out_of_sample() {
    let (a, b) = (bars("100"), bars("100.5"));
    let members = [member(1, "AAA", &a), member(2, "BBB", &b)];
    // Only losers in-sample, so no set clears the bar and nothing runs OOS.
    let mut run = |m: usize, w: Window, _: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
        assert_eq!(w, Window::InSample);
        let at = s.last().unwrap().close_time().with_timezone(&Kolkata);
        let token = members[m].instrument_token;
        Ok(out(vec![trade(token, at, "-10", "-0.1")]))
    };
    let r = run_pooled(&members, 1, &mut run).unwrap();
    assert!(r.walk_forward.folds.iter().all(|f| f.skipped_in_is));
    assert_eq!(r.walk_forward.folds.len(), 5);
    assert_eq!(r.instruments.len(), 2);
    for row in &r.instruments {
        assert_eq!(
            (row.trades, row.net_pnl, row.sum_r),
            (0, Decimal::ZERO, Decimal::ZERO)
        );
    }
    assert_eq!(r.distinct_entry_dates, 0);
}

#[test]
fn distinct_entry_dates_counted_in_ist() {
    let (a, b) = (bars("100"), bars("100.5"));
    let members = [member(1, "AAA", &a), member(2, "BBB", &b)];
    let mut run = |m: usize, w: Window, _: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
        let token = members[m].instrument_token;
        if w == Window::InSample {
            return Ok(winner_loser(token, s, "50", "0.5"));
        }
        if oos_fold(s) != 0 {
            return Ok(out(Vec::new()));
        }
        // Exit dates all differ, so counting exits gives another number.
        let t = |entry: DateTime<Tz>, exit_day: u32| {
            trade_between(
                token,
                entry,
                ist(day(2024, 5, exit_day), 15, 30),
                d("10"),
                Some(d("0.1")),
            )
        };
        // 19:00 UTC on 6 May is 00:30 IST on 7 May.
        let late_utc = chrono_tz::UTC
            .with_ymd_and_hms(2024, 5, 6, 19, 0, 0)
            .unwrap();
        Ok(out(if m == 0 {
            vec![
                t(ist(day(2024, 5, 7), 9, 15), 9),
                t(ist(day(2024, 5, 7), 15, 30), 10),
            ]
        } else {
            vec![t(late_utc, 13), t(ist(day(2024, 5, 8), 15, 30), 14)]
        }))
    };
    let r = run_pooled(&members, 1, &mut run).unwrap();
    assert_eq!(r.walk_forward.pooled.trades, 4);
    // 7 May (both stocks, three trades) and 8 May. IS entry dates are not counted.
    assert_eq!(r.distinct_entry_dates, 2);
}

#[test]
fn pooled_ac66_result_does_not_depend_on_member_order() {
    let full = bars("100");
    let late: Vec<Candle> = bars("100.5")
        .into_iter()
        .filter(|c| date_of(c) >= day(2024, 6, 3))
        .collect();
    let holed: Vec<Candle> = bars("99.5")
        .into_iter()
        .filter(|c| !(date_of(c).year() == 2024 && date_of(c).month() == 11))
        .collect();
    let result = |members: &[PooledMember<'_>]| {
        let mut run =
            |m: usize, _: Window, c: usize, s: &WindowBars<'_>, _: Option<EvidenceInputs>| {
                let token = members[m].instrument_token;
                let last = date_of(s.last().unwrap());
                // Exit hour falls as the token rises, so token order is not exit order.
                let at = ist(last, 15 - token, 0);
                let net = Decimal::from(40 + 10 * token) + Decimal::from(u32::try_from(c).unwrap());
                Ok(out(vec![
                    trade_between(token, at, at, net, Some(net / d("100"))),
                    trade_between(token, at, at, d("-5"), Some(d("-0.05"))),
                ]))
            };
        run_pooled(members, 2, &mut run).unwrap()
    };
    let mut members = [
        member(1, "HOLE", &holed),
        member(2, "FULL", &full),
        member(3, "LATE", &late),
    ];
    let forward = result(&members);
    members.reverse();
    let reversed = result(&members);
    assert_eq!(forward, reversed);
    // Pooled trades are in exit-time order, then token.
    let keys: Vec<_> = forward
        .walk_forward
        .oos_trades
        .iter()
        .map(|t| (t.exit.bar_time, t.exit.leg.instrument_token))
        .collect();
    assert!(!keys.is_empty(), "some trades were pooled");
    assert!(keys.windows(2).all(|w| w[0] <= w[1]), "{keys:?}");
}

#[test]
fn pooled_ac23_refuses_a_bad_member_list_before_any_run() {
    let (a, b) = (bars("100"), bars("100.5"));
    let mut unsorted = bars("99.5");
    unsorted.swap(10, 11);
    let mut repeated = bars("99.5");
    repeated.insert(10, repeated[10].clone());
    let cases: [(Vec<PooledMember<'_>>, usize, &str); 5] = [
        (Vec::new(), 1, "at least one instrument"),
        (
            // Same token under another symbol text: it would double the OOS trade count.
            vec![member(1, "AAA", &a), member(1, "AAA-BE", &b)],
            1,
            "duplicate instrument token 1",
        ),
        (vec![member(1, "AAA", &a)], 0, "at least one parameter set"),
        (
            vec![member(1, "AAA", &a), member(2, "BBB", &unsorted)],
            1,
            "BBB: bars must be strictly increasing in time",
        ),
        (
            vec![member(1, "AAA", &a), member(2, "BBB", &repeated)],
            1,
            "BBB: bars must be strictly increasing in time",
        ),
    ];
    for (members, n_sets, reason) in cases {
        let mut run = |_: usize,
                       _: Window,
                       _: usize,
                       _: &WindowBars<'_>,
                       _: Option<EvidenceInputs>|
         -> Result<RunOutput, BacktestError> {
            panic!("{reason}: nothing may run")
        };
        assert_eq!(
            run_pooled(&members, n_sets, &mut run),
            Err(BacktestError::Invalid(reason.into()))
        );
    }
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
    let mut members = [member(1, "AAA", &a), member(2, "BBB", &b)];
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
        Ok(costed(
            &p.cost,
            winner_loser(members[m].instrument_token, s, net.0, net.1),
        ))
    };
    let (r, _) = pooled_walk_forward_gated(&cfg(), &members, &p, &quiet, &mut run).unwrap();
    assert!(r.walk_forward.folds[1].skipped_in_is);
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
        let is = &r.walk_forward.folds[fold].is;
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
    let members = [member(1, "AAA", &a), member(2, "BBB", &b)];
    let (ch, ps) = (charges(), sets(1));
    let p = approx_params(&ch, &ps);
    for (window, last) in [
        (Window::InSample, is_windows()[2].1),
        (Window::OutOfSample, oos_windows()[2].1),
    ] {
        let mut run = |m: usize, w: Window, _: usize, s: &WindowBars<'_>, _: GateEnv<'_>| {
            let mut o = costed(
                &p.cost,
                winner_loser(members[m].instrument_token, s, "50", "0.5"),
            );
            if m == 1 && w == window && date_of(s.last().unwrap()) == last {
                o.trades[0].exit.charges.stt += d("1");
            }
            Ok(o)
        };
        let err = pooled_walk_forward_gated(&cfg(), &members, &p, &quiet, &mut run)
            .map(|_| ())
            .expect_err("tampered charges");
        match err {
            BacktestError::PooledInstrument {
                symbol,
                fold,
                source,
            } => {
                assert_eq!((symbol.as_str(), fold), ("BBB", 2), "{window:?}");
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
    let members = [member(1, "AAA", &a), member(2, "BBB", &b)];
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
    let mut run = |m: usize, w: Window, _: usize, s: &WindowBars<'_>, _: GateEnv<'_>| {
        let trades = match (m, w) {
            (0, _) => vec![one_sided(1, LegSide::Buy, s)],
            (_, Window::InSample) => vec![one_sided(2, LegSide::Sell, s)],
            _ => Vec::new(),
        };
        Ok(costed(&p.cost, out(trades)))
    };
    let (_, used) = pooled_walk_forward_gated(&cfg(), &members, &p, &quiet, &mut run).unwrap();
    let legs = [LegSide::Buy, LegSide::Sell]
        .map(|side| fill(1, side, FillKind::Entry, ist(day(2024, 5, 7), 15, 30)).leg);
    assert_eq!(used, ChargesEvidence::from_legs(&p.cost, &legs).unwrap());
    let text = format!("{used:?}");
    assert!(
        text.contains("2026-02-01") && text.contains("2026-04-01"),
        "{text}"
    );
}
