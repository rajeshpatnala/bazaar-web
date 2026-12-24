//! F9E slice 15a acceptance tests: walk-forward records (AC-45, AC-58, AC-85, AC-89 and the
//! shared-list lines SEC-T11, SEC-T12, CR-L5).
//!
//! Names assumed (not in the criteria; Q-15a-1 proposal, tech lead ruling 2026-12-12):
//! - `Assembly::walk_forward(symbol: &str, strategy_id: &str, strategy_version: u32,
//!   strategy_table: &toml::Table, sets: &[Vec<(String, String)>], capital: Decimal,
//!   sector: &str, events: &dyn Fn(NaiveDate) -> EventFlags, run: &mut dyn FnMut(Window, usize,
//!   &[(String, String)], &[Candle], &GateEnv) -> Result<RunOutput, AssembleError>,
//!   clock: &dyn Clock) -> Result<Assembled, AssembleError>`: the closure gets the canonical
//!   distinct set for candidate `c` (SEC-T11); `strategy_table` is the whole `[strategy.<id>]`
//!   table, exactly as `plain_record` takes it.
//! - `bazaar_cli::backtest::Assembled { record: BacktestRunRecord, snapshot_dates:
//!   Vec<NaiveDate>, lot_skips: Vec<LotSkip>, tried_params: String }` with `tried_params` the
//!   joined key=value text of the distinct tried sets (`n=1.5;n=2`), display only.
//! - A table whose `[params]` equals no tried set, or a table of only `enabled`, is
//!   `InvalidRequest { field: "params" }` before the closure runs; a universe other than exactly
//!   `[symbol]` is `InvalidRequest { field: "universe" }` (SEC-T12).
//! - Extra test `walk_forward_enabled_only_table_is_refused` (AC-89's enabled-only clause).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::range_plus_one
)]

mod backtest_support;

use std::path::Path;

use backtest_support::*;
use bazaar_backtest::engine::{LotSkip, RunOutput};
use bazaar_backtest::provenance::hash_hex;
use bazaar_backtest::types::{ChargeBreakdown, Fill, FillKind, Leg, LegInstrument, LegSide};
use bazaar_backtest::walkforward::{Fold, Window, split};
use bazaar_backtest::{BacktestConfig, CostModel, HistoryPolicy, Product, Trade};
use bazaar_cli::backtest::{AssembleError, Assembled, Assembly};
use bazaar_core::backtest_run::{ChargesRange, CostBasis, InstrumentBasis, RunKind};
use bazaar_core::candle::Candle;
use bazaar_core::config::{self, ChargeExchange, ChargesConfig};
use bazaar_core::money::{Price, Qty};
use bazaar_core::segment::Segment;
use bazaar_risk::rules::inputs::EventFlags;
use bazaar_risk::types::Tri;
use bazaar_strategies::{canonical_params_text, params_hash};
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

fn gross(t: &[Trade]) -> Decimal {
    t.iter().map(|t| t.gross_pnl).sum()
}

fn net(t: &[Trade]) -> Decimal {
    t.iter().map(|t| t.net_pnl).sum()
}

fn pairs(l: &[LotSkip]) -> Vec<(NaiveDate, NaiveDate)> {
    l.iter().map(|s| (s.signal_date, s.fill_date)).collect()
}

/// Every charge head of every trade, DP included.
fn all_charges(t: &[Trade]) -> Decimal {
    t.iter()
        .map(|t| {
            let c = &t.charges;
            c.brokerage + c.stt + c.exchange_txn + c.gst + c.sebi + c.stamp + c.dp
        })
        .sum()
}

fn file_hash(dir: &Path, name: &str) -> String {
    hash_hex(&std::fs::read(dir.join(name)).unwrap())
}

fn charges_range(dir: &Path, trades: &[Trade]) -> ChargesRange {
    let cfg = config::load::<ChargesConfig>(dir).unwrap();
    let cost = CostModel::new(&cfg, HistoryPolicy::LatestForAll, ChargeExchange::Nse);
    let legs = trades.iter().flat_map(|t| [&t.entry.leg, &t.exit.leg]);
    cost.used_verified_range(legs)
        .unwrap()
        .map_or(ChargesRange::NoneLevied, |(from, to)| ChargesRange::Range {
            from,
            to,
        })
}

// ---------------------------------------------------------------- walk-forward

const A: NaiveDate = NaiveDate::from_ymd_opt(2021, 1, 4).unwrap();
const B: NaiveDate = NaiveDate::from_ymd_opt(2026, 3, 30).unwrap();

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

/// What one scripted run adds to its output.
#[derive(Default)]
struct Extra {
    dates: Vec<NaiveDate>,
    /// Lot skip between window bars 3 and 4.
    skip: bool,
    /// Signals the per-order cap refused: counted in `order_cap_skips` and in `skipped`.
    capped: u32,
}

struct Walk {
    got: Assembled,
    /// Pooled OOS trades, in fold order.
    oos: Vec<Trade>,
    /// Candidate indexes the closure was asked for.
    candidates: Vec<usize>,
    /// The parameter set handed to the closure with each candidate index.
    sets_seen: Vec<(usize, Vec<(String, String)>)>,
    /// Lot skips handed out by OOS runs, in fold order.
    oos_skips: Vec<(NaiveDate, NaiveDate)>,
    /// The instrument basis every window run (base and stress) received in its evidence.
    bases: Vec<Tri<bazaar_risk::rules::inputs::InstrumentBasis>>,
}

/// Candidate 0 clears the IS bar (+100, -5) unless its fold is `miss`; every other candidate loses.
fn walk(
    w: &World,
    a: &Assembly,
    folds: &[Fold],
    table: &toml::Table,
    sets: &[&[(&str, &str)]],
    miss: Option<usize>,
    extra: impl Fn(Window, usize, usize) -> Extra,
) -> Walk {
    let charges = config::load::<ChargesConfig>(w.config.path()).unwrap();
    let cost = CostModel::new(&charges, HistoryPolicy::LatestForAll, ChargeExchange::Nse);
    let all = a.bars("ABC").unwrap().to_vec();
    let sets: Vec<_> = sets.iter().map(|s| params(s)).collect();
    let events = |_: NaiveDate| EventFlags {
        results_window: Tri::Known(false),
        policy_day: Tri::Known(false),
        option_on_own_expiry: Tri::Known(false),
    };
    let (mut oos, mut candidates, mut oos_skips) = (Vec::new(), Vec::new(), Vec::new());
    let (mut sets_seen, mut bases) = (Vec::new(), Vec::new());
    // AC-118: OOS runs after the base pass's are the stress pass, stamped at the config multiplier.
    let (stress_m, mut base_oos) = (
        stress_multiplier(w),
        folds.len() - usize::from(miss.is_some()),
    );
    let got = a.walk_forward(
        "ABC",
        ID,
        1,
        table,
        &sets,
        d("500000"),
        "it",
        &events,
        &mut |window, c, set, bars, env| {
            bases.push(env.evidence.instrument_basis);
            if window == Window::OutOfSample {
                if base_oos == 0 {
                    return Ok(stress_run(&cost, bars, &env, stress_m));
                }
                base_oos -= 1;
            }
            candidates.push(c);
            sets_seen.push((c, set.to_vec()));
            let first = bar_date(&bars[0]);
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
            let trades = match window {
                Window::InSample if c == 0 && miss != Some(k) => vec![
                    trade(&cost, bars, "100", "1"),
                    trade(&cost, bars, "-5", "-0.05"),
                ],
                Window::InSample => vec![trade(&cost, bars, "-5", "-0.05")],
                Window::OutOfSample => {
                    let t = trade(&cost, bars, &format!("{}", 50 + k), "0.5");
                    oos.push(t.clone());
                    vec![t]
                }
            };
            let e = extra(window, k, c);
            let skip = LotSkip {
                signal_date: bar_date(&bars[3]),
                fill_date: bar_date(&bars[4]),
            };
            let lot_skips = if e.skip { vec![skip] } else { vec![] };
            // RISK-370-2: a fake gate reads the calendar once per entry, as `GatePolicy` does.
            let _asked: Vec<_> = trades
                .iter()
                .map(|t| (env.events)(t.entry.leg.trade_date))
                .collect();
            if e.skip && window == Window::OutOfSample {
                oos_skips.push((skip.signal_date, skip.fill_date));
            }
            let mut out = RunOutput::hand_built(trades, d("500000"));
            out.skipped = u32::from(e.skip) + e.capped;
            out.order_cap_skips = e.capped;
            out.lot_skips = lot_skips;
            out.snapshot_dates = e.dates;
            Ok(out.stamped_for_test(&env))
        },
        &w.clock,
    );
    Walk {
        got: done(got),
        oos,
        candidates,
        sets_seen,
        oos_skips,
        bases,
    }
}

/// The config's stress slippage multiplier (AC-118).
fn stress_multiplier(w: &World) -> Decimal {
    BacktestConfig::load(w.config.path())
        .unwrap()
        .stress_multiplier()
}

/// A stress-pass window run (AC-118): one gated trade and a lot skip between window bars 3 and 4
/// (RISK-422-4), stamped at multiplier `m`.
fn stress_run(
    cost: &CostModel<'_>,
    bars: &[Candle],
    env: &bazaar_backtest::gate_policy::GateEnv<'_>,
    m: Decimal,
) -> RunOutput {
    let t = trade(cost, bars, "40", "0.4");
    let _asked = (env.events)(t.entry.leg.trade_date);
    let mut out = RunOutput::hand_built(vec![t], d("500000"));
    out.lot_skips = vec![LotSkip {
        signal_date: bar_date(&bars[3]),
        fill_date: bar_date(&bars[4]),
    }];
    out.stamped_for_test_at(env, m)
}

/// RISK-422-4: the stress pass's lot skips are kept, in fold order, apart from the base list.
#[tokio::test]
async fn walk_forward_keeps_stress_lot_skips_apart_from_the_base_list() {
    let (w, a, folds) = long_world(&[]).await;
    let run = walk(&w, &a, &folds, &tbl(), TWO_SETS, None, |_, _, _| {
        Extra::default()
    });
    let bars = a.bars("ABC").unwrap();
    let want: Vec<_> = folds
        .iter()
        .map(|f| {
            (
                bar_date(&bars[f.oos.start + 3]),
                bar_date(&bars[f.oos.start + 4]),
            )
        })
        .collect();
    assert_eq!(pairs(run.got.stress_lot_skips()), want);
    assert!(
        run.got.lot_skips().is_empty(),
        "no stress skip in the base list"
    );
}

const TWO_SETS: &[&[(&str, &str)]] = &[&[("n", "1.50")], &[("n", "1.5")], &[("n", "2")]];

fn tbl() -> toml::Table {
    table_with_n("1.5")
}

/// QUAN-396-11: a named list is the walk-forward's universe only when it is exactly the walked
/// stock; one that names more is refused before any engine run, an exact one is recorded.
#[tokio::test]
async fn walk_forward_named_universe_must_match_the_walked_stock() {
    let (w, mut a, folds) = long_world(&[]).await;
    let dir = w.config.path();
    a.set_universe(named_spec(dir, "nifty50", &["ABC", "XYZ"], "nifty50").unwrap());
    assert_eq!(refused_walk(&w, &a, "ABC", &tbl(), TWO_SETS), "universe");

    a.set_universe(named_spec(dir, "nifty50", &["ABC"], "nifty50").unwrap());
    let run = walk(&w, &a, &folds, &tbl(), TWO_SETS, None, |_, _, _| {
        Extra::default()
    });
    let r = run.got.draft();
    assert_eq!(r.universe(), "nifty50");
    assert_eq!(
        r.universe_source(),
        &bazaar_core::backtest_run::UniverseSource::ConfigNamed {
            name: "nifty50".into()
        }
    );
}

#[tokio::test]
async fn ac45_walk_forward_record_matches_the_out_of_sample_legs() {
    let (w, a, folds) = long_world(&[]).await;
    let table = tbl();
    let run = walk(&w, &a, &folds, &table, TWO_SETS, None, |_, _, _| {
        Extra::default()
    });
    // 1.50 and 1.5 are one set: one trial, one candidate index.
    assert!(
        run.candidates.iter().all(|c| *c < 2),
        "{:?}",
        run.candidates
    );
    assert!(run.candidates.contains(&1));

    let r = run.got.draft();
    // AC-89: the record is keyed by the table, the tried sets are provenance only.
    let text = canonical_params_text(ID, &table).unwrap();
    assert_eq!(r.params_text(), text);
    assert_eq!(r.params_sha256(), hash_hex(text.as_bytes()));
    assert_eq!(run.got.tried_params(), "n=1.5;n=2");
    assert_eq!(r.trials(), 2);
    assert_eq!(r.kind(), RunKind::WalkForward);
    assert_eq!(r.cost_basis(), CostBasis::Approximate);
    assert_eq!(r.instrument_basis(), InstrumentBasis::AsOf);
    assert_eq!((r.data_from(), r.data_to()), (A, B));
    assert_eq!(
        r.charges_config_sha256(),
        file_hash(w.config.path(), "charges.toml")
    );
    assert_eq!(
        r.backtest_config_sha256(),
        file_hash(w.config.path(), "backtest.toml")
    );
    assert_eq!(r.charges(), charges_range(w.config.path(), &run.oos));

    assert_eq!(run.oos.len(), 4);
    let p = r.pooled();
    assert_eq!(p.trades, 4);
    assert_eq!(p.net_before_charges, gross(&run.oos));
    assert_eq!(p.net_after_charges, net(&run.oos));
    assert_eq!(
        p.net_before_charges - p.net_after_charges,
        all_charges(&run.oos)
    );

    let bars = a.bars("ABC").unwrap();
    for (k, row) in r.folds().iter().enumerate() {
        let one = std::slice::from_ref(&run.oos[k]);
        assert_eq!(row.index as usize, k + 1);
        assert_eq!(row.oos_from, bar_date(&bars[folds[k].oos.start]));
        assert_eq!(row.oos_to, bar_date(&bars[folds[k].oos.end - 1]));
        assert_eq!(row.trades, 1);
        assert_eq!(row.net_before_charges, gross(one));
        assert_eq!(row.net_after_charges, net(one));
    }
    assert_eq!(r.folds().len(), 4);
}

#[tokio::test]
async fn walk_forward_record_counts_only_oos_skips() {
    let (w, a, folds) = long_world(&[]).await;
    // In-sample windows skip 7 signals each (all refused by the order cap); out-of-sample fold k
    // skips k+1 by the cap, and fold 0 one more for a lot change.
    let run = walk(
        &w,
        &a,
        &folds,
        &tbl(),
        TWO_SETS,
        None,
        |window, k, _| match window {
            Window::InSample => Extra {
                skip: true,
                capped: 7,
                ..Extra::default()
            },
            Window::OutOfSample => Extra {
                skip: k == 0,
                capped: u32::try_from(k).unwrap() + 1,
                ..Extra::default()
            },
        },
    );
    let r = run.got.draft();
    // Caps 1+2+3+4 = 10; plus the one lot skip of fold 0 = 11. No in-sample run is in either.
    assert_eq!(r.pooled().order_cap_skips, 10);
    assert_eq!(r.pooled().skipped, 11);
    assert!(r.pooled().order_cap_skips <= r.pooled().skipped);
    // A walk-forward holds no worst drawdown, and one row for its one stock.
    assert!(r.pooled().worst_drawdown.is_none());
    assert_eq!(r.instrument_rows().len(), 1);
    assert_eq!(r.instrument_rows()[0].trades, 4);
    assert_eq!(r.universe(), "ABC");
}

#[tokio::test]
async fn walk_forward_skipped_fold_has_no_row_and_keeps_index() {
    let (w, a, folds) = long_world(&[]).await;
    // Fold 2 of 4 (index 1 here) has no set clearing the in-sample bar.
    let run = walk(&w, &a, &folds, &tbl(), TWO_SETS, Some(1), |_, _, _| {
        Extra::default()
    });
    let r = run.got.draft();
    let rows: Vec<u32> = r.folds().iter().map(|f| f.index).collect();
    assert_eq!(rows, vec![1, 3, 4]);
    assert_eq!(r.trials(), 2);
    assert_eq!(run.oos.len(), 3);
    assert_eq!(r.pooled().trades, 3);
    assert_eq!(r.pooled().net_before_charges, gross(&run.oos));
    assert_eq!(r.pooled().net_after_charges, net(&run.oos));
}

#[tokio::test]
async fn walk_forward_provenance_pools_snapshot_dates_and_lot_skips() {
    let (s0, s1, s2, s3) = (A, date(2021, 3, 1), date(2022, 3, 1), date(2023, 3, 1));
    let rows = [s0, s1, s2, s3].map(|on| (on, "EQ", "0.05", 1));
    let (w, a, folds) = long_world(&rows).await;
    let run = walk(&w, &a, &folds, &tbl(), TWO_SETS, None, |window, k, c| {
        match (window, k, c) {
            // A date only a losing in-sample candidate read.
            (Window::InSample, 0, 1) => Extra {
                dates: vec![s1],
                skip: true,
                capped: 0,
            },
            (Window::InSample, _, _) => Extra {
                dates: vec![s0],
                skip: true,
                capped: 0,
            },
            (Window::OutOfSample, 0, _) => Extra {
                dates: vec![s0, s2],
                skip: true,
                capped: 0,
            },
            (Window::OutOfSample, 2, _) => Extra {
                dates: vec![s3, s2],
                skip: true,
                capped: 0,
            },
            _ => Extra::default(),
        }
    });
    assert_eq!(run.got.snapshot_dates(), vec![s0, s1, s2, s3]);
    let bars = a.bars("ABC").unwrap();
    let skip_of = |k: usize| {
        let at = folds[k].oos.start;
        (bar_date(&bars[at + 3]), bar_date(&bars[at + 4]))
    };
    assert_eq!(run.oos_skips, vec![skip_of(0), skip_of(2)], "fixture");
    assert_eq!(pairs(run.got.lot_skips()), vec![skip_of(0), skip_of(2)]);
}

#[tokio::test]
async fn cr_l5_walk_forward_on_a_widened_date_is_approximate() {
    let late = date(2023, 1, 2);
    let (w, a, folds) = long_world(&[(late, "EQ", "0.05", 1)]).await;
    assert_eq!(a.history("ABC").unwrap().as_of(A).unwrap().lot_size, 1);
    let run = walk(&w, &a, &folds, &tbl(), TWO_SETS, None, |_, _, _| {
        Extra::default()
    });
    assert_eq!(
        run.got.draft().instrument_basis(),
        InstrumentBasis::Approximate
    );
}

/// QUAN-380-2: the basis every window (base and stress) judges with is the one the assembly
/// stores, on a widened and on an unwidened world; no caller picks it.
#[tokio::test]
async fn walk_forward_instrument_basis_comes_from_assembly() {
    let late = date(2023, 1, 2);
    for (rows, want) in [
        (vec![], InstrumentBasis::AsOf),
        (vec![(late, "EQ", "0.05", 1)], InstrumentBasis::Approximate),
    ] {
        let (w, a, folds) = long_world(&rows).await;
        let run = walk(&w, &a, &folds, &tbl(), TWO_SETS, None, |_, _, _| {
            Extra::default()
        });
        assert_eq!(run.got.draft().instrument_basis(), want);
        assert!(run.bases.len() > folds.len(), "base and stress windows ran");
        for b in &run.bases {
            assert_eq!(*b, Tri::Known(want.into()), "a window judged with {b:?}");
        }
    }
}

#[tokio::test]
async fn walk_forward_closure_gets_the_canonical_set_per_candidate() {
    let (w, a, folds) = long_world(&[]).await;
    let sets: &[&[(&str, &str)]] = &[&[("n", "2")], &[("n", "1.50")], &[("n", "1.5")]];
    let run = walk(&w, &a, &folds, &tbl(), sets, None, |_, _, _| {
        Extra::default()
    });
    let want = [params(&[("n", "1.5")]), params(&[("n", "2")])];
    for (c, set) in &run.sets_seen {
        assert_eq!(Some(set), want.get(*c), "candidate {c}");
    }
    assert!(run.candidates.contains(&0) && run.candidates.contains(&1));
    // The display text of the tried sets, not the record key.
    assert_eq!(run.got.tried_params(), "n=1.5;n=2");
    assert_eq!(run.got.draft().trials(), 2);
}

#[tokio::test]
async fn walk_forward_provenance_reports_real_widened_snapshot_date() {
    let late = date(2023, 1, 2);
    let (w, a, folds) = long_world(&[(late, "EQ", "0.05", 1)]).await;
    // The widened row is dated the request's `from`.
    let history = a.history("ABC").unwrap();
    assert!(history.as_of(A).is_ok());
    assert!(history.as_of(A.pred_opt().unwrap()).is_err());
    // The engine runs inside the closure, so its output carries the widened date.
    let run = walk(&w, &a, &folds, &tbl(), TWO_SETS, None, |_, _, _| Extra {
        dates: vec![A],
        skip: false,
        capped: 0,
    });
    assert_eq!(run.got.snapshot_dates(), vec![late]);
}

/// A walk-forward of `table` over `sets` that must be refused before the closure runs.
/// Returns the refused field.
fn refused_walk(
    w: &World,
    a: &Assembly,
    symbol: &str,
    table: &toml::Table,
    sets: &[&[(&str, &str)]],
) -> &'static str {
    let events = |_: NaiveDate| EventFlags {
        results_window: Tri::Known(false),
        policy_day: Tri::Known(false),
        option_on_own_expiry: Tri::Known(false),
    };
    let sets: Vec<_> = sets.iter().map(|s| params(s)).collect();
    let mut calls = 0;
    let e = err(a.walk_forward(
        symbol,
        ID,
        1,
        table,
        &sets,
        d("500000"),
        "it",
        &events,
        &mut |_window, _c, _set, _bars, _env| {
            calls += 1;
            Ok(RunOutput::hand_built(Vec::new(), Decimal::ZERO))
        },
        &w.clock,
    ));
    assert_eq!(calls, 0, "refused before any engine run: {e:?}");
    match e {
        AssembleError::InvalidRequest { field } => field,
        other => panic!("expected InvalidRequest: {other:?}"),
    }
}

#[tokio::test]
async fn sec_t12_walk_forward_on_one_symbol_of_two_is_refused() {
    let mut w = World::with_config(multi_year_config());
    w.add_over("ABC", A, B);
    w.add_over("XYZ", A, B);
    let a = w.ok(&request_over(&["ABC", "XYZ"], A, B)).await;
    assert_eq!(refused_walk(&w, &a, "ABC", &tbl(), TWO_SETS), "universe");
}

#[tokio::test]
async fn sec_t12_walk_forward_symbol_outside_the_assembly_is_refused() {
    let (w, a, _) = long_world(&[]).await;
    assert_eq!(refused_walk(&w, &a, "XYZ", &tbl(), TWO_SETS), "universe");
}

// ---------------------------------------------------------------- AC-89 (Q-15a-1)

#[tokio::test]
async fn walk_forward_record_keys_by_table_and_keeps_tried_sets() {
    let (w, a, folds) = long_world(&[]).await;
    let shipped = table("0.25");
    let run = |t: &toml::Table| {
        walk(&w, &a, &folds, t, TWO_SETS, None, |_, _, _| {
            Extra::default()
        })
    };
    let first = run(&shipped);
    let r = first.got.draft();

    // The record key is the table's canonical text and hash, exactly as a plain record's.
    let text = canonical_params_text(ID, &shipped).unwrap();
    assert_eq!(r.params_text(), text);
    assert_eq!(r.params_sha256(), hash_hex(text.as_bytes()));
    assert_eq!(r.params_sha256(), params_hash(ID, &shipped).unwrap());
    assert_ne!(r.params_text(), "n=1.5;n=2");
    assert_ne!(r.params_sha256(), hash_hex(b"n=1.5;n=2"));
    // Tried sets stay in provenance, never the key; trials count the distinct sets.
    assert_eq!(first.got.tried_params(), "n=1.5;n=2");
    assert_eq!(r.trials(), 2);

    // `enabled` is not part of the key.
    let mut off = shipped.clone();
    off.insert("enabled".into(), toml::Value::Boolean(false));
    let same = run(&off);
    assert_eq!(same.got.draft().params_text(), r.params_text());
    assert_eq!(same.got.draft().params_sha256(), r.params_sha256());

    // A changed penalty weight (same params, same tried sets) is another key.
    let mut changed = shipped.clone();
    changed["penalty_weight"] = toml::Value::Float(0.4);
    let other = run(&changed);
    assert_ne!(other.got.draft().params_sha256(), r.params_sha256());
    assert_eq!(
        other.got.draft().params_sha256(),
        params_hash(ID, &changed).unwrap()
    );
    assert_eq!(other.got.tried_params(), first.got.tried_params());
}

#[tokio::test]
async fn walk_forward_refuses_table_params_not_tried() {
    let (w, a, _) = long_world(&[]).await;
    // The table's n = 3 was never tried (n=1.5 and n=2 were): the refusal is the params rule.
    assert_eq!(
        refused_walk(&w, &a, "ABC", &table_with_n("3"), TWO_SETS),
        "params"
    );
    // A table holding one more key than the tried set is not that set either.
    let wider: toml::Table = "[params]\nn = 1.5\nm = 1\n".parse().unwrap();
    assert_eq!(refused_walk(&w, &a, "ABC", &wider, TWO_SETS), "params");
}

#[tokio::test]
async fn walk_forward_enabled_only_table_is_refused() {
    let (w, a, _) = long_world(&[]).await;
    let only_enabled: toml::Table = "enabled = true\n".parse().unwrap();
    assert_eq!(
        refused_walk(&w, &a, "ABC", &only_enabled, TWO_SETS),
        "params"
    );
}

// ---------------------------------------------------------------- SEC-T13 (control characters)

/// A walk-forward that must be refused before the closure runs: the error and the call count.
fn refused_with(
    w: &World,
    a: &Assembly,
    id: &str,
    table: &toml::Table,
    sets: &[Vec<(String, String)>],
) -> (AssembleError, u32) {
    let events = |_: NaiveDate| EventFlags {
        results_window: Tri::Known(false),
        policy_day: Tri::Known(false),
        option_on_own_expiry: Tri::Known(false),
    };
    let mut calls = 0;
    let e = err(a.walk_forward(
        "ABC",
        id,
        1,
        table,
        sets,
        d("500000"),
        "it",
        &events,
        &mut |_window, _c, _set, _bars, _env| {
            calls += 1;
            Ok(RunOutput::hand_built(Vec::new(), Decimal::ZERO))
        },
        &w.clock,
    ));
    (e, calls)
}

#[tokio::test]
async fn sec_t13_walk_forward_strategy_id_with_a_control_char_is_refused() {
    let (w, a, _) = long_world(&[]).await;
    let sets = [params(&[("n", "1.5")])];
    for id in ["fi\nre", "fire\r", "fi\u{1b}[2J", "fi\u{0}re"] {
        let (e, calls) = refused_with(&w, &a, id, &tbl(), &sets);
        let field = match &e {
            AssembleError::InvalidRequest { field } => *field,
            AssembleError::Record(r) => r.field(),
            other => panic!("{id:?}: {other:?}"),
        };
        assert_eq!(field, "strategy_id", "{id:?}");
        assert_eq!(calls, 0, "{id:?}: closure ran");
        assert!(!e.to_string().chars().any(char::is_control), "{e}");
    }
}

#[tokio::test]
async fn sec_t13_walk_forward_table_value_with_a_control_char_is_written_escaped() {
    let (w, a, folds) = long_world(&[]).await;
    for value in ["a\nb", "a\r\nb", "a\u{1b}[2J", "a\u{0}"] {
        let mut t = tbl();
        t.insert("note".into(), toml::Value::String(value.into()));
        let run = walk(&w, &a, &folds, &t, TWO_SETS, None, |_, _, _| {
            Extra::default()
        });
        let text = run.got.draft().params_text();
        assert!(!text.chars().any(char::is_control), "{value:?}: {text:?}");
        // Still keyed by the table and still matched against the tried set n=1.5.
        assert_eq!(text, canonical_params_text(ID, &t).unwrap());
        assert_eq!(run.got.tried_params(), "n=1.5;n=2");
    }
}

/// Source text of the backtest module with line comments dropped.
fn backtest_sources() -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![root.join("backtest.rs")];
    for name in ["error.rs", "params.rs", "record.rs"] {
        files.push(root.join("backtest").join(name));
    }
    let mut out = String::new();
    for p in files {
        let text = std::fs::read_to_string(&p).unwrap_or_default();
        for line in text.lines() {
            out.push_str(line.split("//").next().unwrap_or(""));
            out.push('\n');
        }
    }
    out
}

/// The text of the `{ ... }` block that starts at the first `marker`.
fn block_after(src: &str, marker: &str) -> String {
    let start = src
        .find(marker)
        .unwrap_or_else(|| panic!("`{marker}` not found in the backtest sources"));
    let rest = &src[start..];
    let open = rest.find('{').expect("block opens");
    let mut depth = 0usize;
    for (i, c) in rest[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return rest[open..open + i + 1].to_string();
                }
            }
            _ => {}
        }
    }
    panic!("unbalanced block after `{marker}`");
}

// AC-90: a walk-forward yields a draft, never a record, an input or a store row.
#[test]
fn walk_forward_returns_a_draft_never_a_record() {
    let src = backtest_sources();
    assert!(src.contains("WalkForwardDraft"), "no WalkForwardDraft type");

    // No conversion out of the draft.
    for banned in [
        "From<WalkForwardDraft>",
        "From<&WalkForwardDraft>",
        "Into<BacktestRunRecord>",
        "Into<BacktestRunInput>",
        "Deref for WalkForwardDraft",
        "AsRef<BacktestRunInput> for WalkForwardDraft",
    ] {
        assert!(!src.contains(banned), "found `{banned}`");
    }

    // The draft's own methods, in EVERY `impl WalkForwardDraft` block: no verdict, no
    // created_at, nothing record, input or store.
    let impls: Vec<usize> = src
        .match_indices("impl WalkForwardDraft")
        .map(|(i, _)| i)
        .collect();
    assert!(!impls.is_empty(), "no `impl WalkForwardDraft` block");
    for at in impls {
        let imp = block_after(&src[at..], "impl WalkForwardDraft");
        for banned in [
            "BacktestRunRecord",
            "BacktestRunInput",
            "Verdict",
            "fn verdict",
            "fn created_at",
            "fn into_",
            "fn seal",
            "fn to_record",
            "Store",
            "insert",
            "save",
            "Connection",
        ] {
            assert!(!imp.contains(banned), "draft impl has `{banned}`");
        }
    }

    // The draft keeps every field private: no `pub` token of any kind in the struct body.
    let decl = block_after(&src, "struct WalkForwardDraft");
    assert!(
        !decl
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .any(|w| w == "pub"),
        "a WalkForwardDraft field is pub: {decl}"
    );

    // The draft is never serialisable: no serde derive in the attributes just above it.
    let at = src.find("struct WalkForwardDraft").expect("draft struct");
    let head = &src[..src[..at].rfind('\n').unwrap_or(0)]; // drop the struct's own line
    let attrs: String = head
        .lines()
        .rev()
        .take_while(|l| l.trim().is_empty() || l.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    for banned in ["Serialize", "Deserialize", "serde"] {
        assert!(
            !attrs.contains(banned),
            "WalkForwardDraft carries `{banned}`: {attrs}"
        );
    }

    // walk_forward builds no record and no verdict.
    let wf = block_after(&src, "fn walk_forward");
    for banned in ["BacktestRunRecord", "Verdict", "NotAssessed", "created_at"] {
        assert!(!wf.contains(banned), "walk_forward mentions `{banned}`");
    }

    // The assembled result carries the draft, not a record.
    let asm = block_after(&src, "struct WalkForwardAssembled");
    assert!(
        asm.contains("draft"),
        "WalkForwardAssembled has no draft field"
    );
    assert!(
        !asm.contains("BacktestRunRecord"),
        "assembled result holds a record"
    );
}

#[tokio::test]
async fn sec_t13_walk_forward_tried_set_with_a_separator_or_control_char_is_refused() {
    let (w, a, _) = long_world(&[]).await;
    let bad = [
        ("n,m", "1"),
        ("n;m", "1"),
        ("n=m", "1"),
        ("n", "1,2"),
        ("n", "1;2"),
        ("n", "1=2"),
        ("n\n", "1"),
        ("n", "1\u{1b}[2J"),
        ("n", "1\u{0}"),
    ];
    for (key, value) in bad {
        let sets = [params(&[("n", "1.5")]), params(&[(key, value)])];
        let (e, calls) = refused_with(&w, &a, ID, &tbl(), &sets);
        assert!(
            matches!(
                e,
                AssembleError::Param { .. } | AssembleError::InvalidRequest { field: "params" }
            ),
            "{key:?}={value:?}: {e:?}"
        );
        assert_eq!(calls, 0, "{key:?}={value:?}: closure ran");
        assert!(!e.to_string().chars().any(char::is_control), "{e}");
    }
}

// ------------------------------------------- developer tests (AC-94, AC-95, RISK-351-1)

/// One set (`n = 1.5`, the table's) clearing every in-sample bar; out-of-sample run `k`
/// (0-based, run order) trades `oos(k, bars, cost)`.
fn scripted(
    w: &World,
    a: &Assembly,
    capital: &str,
    oos: impl FnMut(usize, &[Candle], &CostModel<'_>) -> Result<Vec<Trade>, AssembleError>,
) -> Result<Assembled, AssembleError> {
    scripted_gated(w, a, capital, (true, true), oos)
}

/// [`scripted`] whose fake gate reads the calendar per entry only when `gated.0`, and whose
/// output carries the engine's gate stamp only when `gated.1`.
fn scripted_gated(
    w: &World,
    a: &Assembly,
    capital: &str,
    gated: (bool, bool),
    mut oos: impl FnMut(usize, &[Candle], &CostModel<'_>) -> Result<Vec<Trade>, AssembleError>,
) -> Result<Assembled, AssembleError> {
    let charges = config::load::<ChargesConfig>(w.config.path()).unwrap();
    let cost = CostModel::new(&charges, HistoryPolicy::LatestForAll, ChargeExchange::Nse);
    let events = |_: NaiveDate| EventFlags {
        results_window: Tri::Known(false),
        policy_day: Tri::Known(false),
        option_on_own_expiry: Tri::Known(false),
    };
    let mut k = 0;
    let sets = [params(&[("n", "1.5")])];
    let cfg = BacktestConfig::load(w.config.path()).unwrap();
    // AC-118: every fold runs OOS here, so runs after the fold count are the stress pass.
    let folds = split(a.bars("ABC").unwrap(), &cfg).unwrap().len();
    a.walk_forward(
        "ABC",
        ID,
        1,
        &tbl(),
        &sets,
        d(capital),
        "it",
        &events,
        &mut |window, _c, _set, bars, env| {
            if window == Window::OutOfSample && k == folds {
                return Ok(stress_run(&cost, bars, &env, cfg.stress_multiplier()));
            }
            let trades = if window == Window::InSample {
                vec![
                    trade(&cost, bars, "100", "1"),
                    trade(&cost, bars, "-5", "-0.05"),
                ]
            } else {
                k += 1;
                oos(k - 1, bars, &cost)?
            };
            let asked = trades.iter().filter(|_| gated.0);
            let _asked: Vec<_> = asked
                .map(|t| (env.events)(t.entry.leg.trade_date))
                .collect();
            let out = RunOutput::hand_built(trades, d(capital));
            Ok(if gated.1 {
                out.stamped_for_test(&env)
            } else {
                out
            })
        },
        &w.clock,
    )
}

#[tokio::test]
async fn walk_forward_with_failed_fold_builds_no_record() {
    let (w, a, _) = long_world(&[]).await;
    let mut runs = 0;
    let e = err(scripted(&w, &a, "500000", |k, bars, cost| {
        runs += 1;
        if k == 1 {
            return Err(AssembleError::MissingRun {
                symbol: "fold 2".into(),
            });
        }
        Ok(vec![trade(cost, bars, "50", "0.5")])
    }));
    // The run's own error, not the runner's placeholder, and nothing after it ran.
    assert!(
        matches!(&e, AssembleError::MissingRun { symbol } if symbol == "fold 2"),
        "{e:?}"
    );
    assert_eq!(runs, 2);
}

#[tokio::test]
async fn walk_forward_record_found_by_live_params_hash() {
    let (w, a, _) = long_world(&[]).await;
    let got = done(scripted(&w, &a, "500000", |_, bars, cost| {
        Ok(vec![trade(cost, bars, "50", "0.5")])
    }));
    assert_eq!(
        got.draft().params_sha256(),
        params_hash(ID, &tbl()).unwrap()
    );
    assert_eq!(got.tried_params(), "n=1.5");
    assert_ne!(got.draft().params_sha256(), hash_hex(b"n=1.5"));
}

#[tokio::test]
async fn walk_forward_oos_fold_never_counts_a_signal_from_an_in_sample_bar() {
    let (w, a, _) = long_world(&[]).await;
    let mut runs = 0;
    let e = err(scripted(&w, &a, "500000", |k, bars, cost| {
        runs += 1;
        if k == 0 {
            return Ok(vec![trade(cost, bars, "50", "0.5")]);
        }
        // Fills on the window's first bar: only the bar before it can have signalled that.
        let early = [bars[0].clone(), bars[0].clone(), bars[1].clone()];
        Ok(vec![trade(cost, &early, "50", "0.5")])
    }));
    assert!(
        matches!(&e, AssembleError::Backtest(bazaar_backtest::BacktestError::Invalid(m))
            if m == "entry signalled before its window"),
        "{e:?}"
    );
    assert_eq!(
        runs, 2,
        "the first fold, entering on its second bar, passed"
    );
}

#[tokio::test]
async fn walk_forward_without_positive_capital_or_with_bad_strategy_id_is_refused() {
    let (w, a, _) = long_world(&[]).await;
    for capital in ["0", "-1"] {
        let mut runs = 0;
        let e = err(scripted(&w, &a, capital, |_, _, _| {
            runs += 1;
            Ok(Vec::new())
        }));
        assert!(
            matches!(e, AssembleError::InvalidRequest { field: "capital" }),
            "{capital}: {e:?}"
        );
        assert_eq!(runs, 0, "{capital}");
    }
    let sets = [params(&[("n", "1.5")])];
    for id in [String::new(), "  ".into(), "f".repeat(257)] {
        let (e, calls) = refused_with(&w, &a, &id, &tbl(), &sets);
        assert!(
            matches!(
                e,
                AssembleError::InvalidRequest {
                    field: "strategy_id"
                }
            ),
            "{id:?}: {e:?}"
        );
        assert_eq!(calls, 0, "{id:?}");
    }
}

#[tokio::test]
async fn walk_forward_refuses_ungated_window_run() {
    let (w, a, _) = long_world(&[]).await;
    // Entries that never reached the gate's event check were not judged by `GatePolicy`.
    let e = err(scripted_gated(
        &w,
        &a,
        "500000",
        (false, true),
        |_, bars, cost| Ok(vec![trade(cost, bars, "50", "0.5")]),
    ));
    assert!(
        matches!(&e, AssembleError::Backtest(bazaar_backtest::BacktestError::Invalid(m))
            if m == "window run not gated"),
        "{e:?}"
    );
}

/// AC-115: calendar reads per entry are not enough; an output without the engine's gate stamp
/// refuses the whole walk-forward and yields no draft.
#[tokio::test]
async fn walk_forward_refuses_unstamped_window_run_and_yields_no_draft() {
    let (w, a, _) = long_world(&[]).await;
    let mut oos_runs = 0;
    let got = scripted_gated(&w, &a, "500000", (true, false), |_, bars, cost| {
        oos_runs += 1;
        Ok(vec![trade(cost, bars, "50", "0.5")])
    });
    assert!(
        matches!(&got, Err(AssembleError::Backtest(bazaar_backtest::BacktestError::Invalid(m)))
            if m == "window run not gated"),
        "{:?}",
        got.as_ref().err()
    );
    // Refused at the first window run: no out-of-sample run was reached.
    assert_eq!(oos_runs, 0);
}
