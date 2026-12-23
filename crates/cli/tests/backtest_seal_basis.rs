//! F9E slice 16b2 acceptance test: the seal's cost basis (AC-120).
//!
//! A walk-forward over a NAMED universe whose only off-date legs are in-sample (every out-of-sample
//! and stress leg is on-date) under a temp config with `approximate_costs_count_for_paper = true`
//! (never the shipped `config/backtest.toml`, whose key is false) seals as exactly
//! `Pass { basis: Approximate }`, and its assessment label is not Exploratory. The control, every
//! leg on-date over the same named universe, seals `Pass { basis: Dated }`.
//!
//! Names assumed: as in `backtest_seal.rs` (`seal`, `WalkForwardAssembled::into_draft`, draft
//! read accessors `pooled_result()`, `stress_expectancy_r()`, `cost_basis()`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::range_plus_one
)]

mod backtest_support;

use backtest_support::*;
use bazaar_backtest::engine::RunOutput;
use bazaar_backtest::types::{
    ChargeBreakdown, EvidenceLabel, Fill, FillKind, Leg, LegInstrument, LegSide,
};
use bazaar_backtest::verdict::build_verdict;
use bazaar_backtest::walkforward::{Fold, Window, split};
use bazaar_backtest::{BacktestConfig, CostModel, HistoryPolicy, Product, Trade};
use bazaar_cli::backtest::{Assembly, WalkForwardDraft, seal};
use bazaar_core::backtest_run::{BacktestRunRecord, CostBasis, UniverseSource, Verdict};
use bazaar_core::candle::Candle;
use bazaar_core::config::{self, ChargeExchange, ChargesConfig};
use bazaar_core::money::{Price, Qty};
use bazaar_core::segment::Segment;
use bazaar_core::testutil::FakeClock;
use bazaar_risk::rules::inputs::EventFlags;
use bazaar_risk::types::Tri;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;
use tempfile::TempDir;

const A: NaiveDate = NaiveDate::from_ymd_opt(2021, 1, 4).unwrap();
const B: NaiveDate = NaiveDate::from_ymd_opt(2026, 3, 30).unwrap();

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

/// A 2030 instant: a wall-clock read cannot equal it.
fn clock_2030() -> FakeClock {
    FakeClock::at(Kolkata.with_ymd_and_hms(2030, 3, 4, 10, 15, 0).unwrap())
}

fn table() -> toml::Table {
    "[params]\nn = 1.5\n".parse().unwrap()
}

fn one_set() -> Vec<Vec<(String, String)>> {
    vec![vec![("n".to_owned(), "1.5".to_owned())]]
}

/// A one-share trade entering on `bars[k]`, leaving on `bars[k + 1]`, real charges.
fn trade_at(cost: &CostModel<'_>, bars: &[Candle], k: usize, net_pnl: &str, r: &str) -> Trade {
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
    let entry = fill(LegSide::Buy, FillKind::Entry, &bars[k]);
    let exit = fill(LegSide::Sell, FillKind::TimeExit, &bars[k + 1]);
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

struct World5 {
    w: World,
    a: Assembly,
    folds: Vec<Fold>,
}

/// `charges_from`: the date every rate set starts at in the temp config (2020-01-01 puts every
/// leg on-date). The temp `backtest.toml` has the paper key true. The universe is the named list
/// `nifty50` holding exactly the walked stock.
async fn world_from(charges_from: &str, key: bool) -> World5 {
    let config = multi_year_config();
    edit(
        config.path(),
        "charges.toml",
        "effective_from = \"2026-11-20\"",
        &format!("effective_from = \"{charges_from}\""),
    );
    if key {
        edit(
            config.path(),
            "backtest.toml",
            "approximate_costs_count_for_paper = false",
            "approximate_costs_count_for_paper = true",
        );
    }
    let mut w = World::with_config(config);
    w.add_over("ABC", A, B);
    let mut a = w.ok(&request_over(&["ABC"], A, B)).await;
    a.set_universe(named_spec(w.config.path(), "nifty50", &["ABC"], "nifty50").unwrap());
    let cfg = BacktestConfig::load(w.config.path()).unwrap();
    let folds = split(a.bars("ABC").unwrap(), &cfg).unwrap();
    assert_eq!(folds.len(), 4, "fixture: four folds");
    World5 { w, a, folds }
}

/// Every leg on-date.
async fn dated_world() -> World5 {
    world_from("2020-01-01", true).await
}

/// Rate sets start on the first out-of-sample bar of fold one: that fold's in-sample legs (all
/// earlier) are off-date, every out-of-sample and stress leg (on or after it) is on-date.
async fn is_off_date_world() -> World5 {
    is_off_date_world_key(true).await
}

async fn is_off_date_world_key(key: bool) -> World5 {
    let probe = dated_world().await;
    let first_oos = bar_date(&probe.a.bars("ABC").unwrap()[probe.folds[0].oos.start]);
    world_from(&first_oos.to_string(), key).await
}

/// Four folds of eight out-of-sample R-trades (the passing shape of `backtest_seal.rs`),
/// in-sample trades entering on the second bar of each window; the stress windows run after the
/// base ones, stamped at the config multiplier.
fn draft(x: &World5) -> WalkForwardDraft {
    let stress_m = BacktestConfig::load(x.w.config.path())
        .unwrap()
        .fills
        .stress_slippage_multiplier;
    let base_oos = x.folds.len();
    let mut oos_calls = 0_usize;
    let charges = config::load::<ChargesConfig>(x.w.config.path()).unwrap();
    let cost = CostModel::new(&charges, HistoryPolicy::LatestForAll, ChargeExchange::Nse);
    let events = |_: NaiveDate| EventFlags {
        results_window: Tri::Known(false),
        policy_day: Tri::Known(false),
        option_on_own_expiry: Tri::Known(false),
    };
    x.a.walk_forward(
        "ABC",
        "fire",
        1,
        &table(),
        &one_set(),
        d("500000"),
        "it",
        &events,
        &mut |window, _c, _set, bars, env| {
            let trades = match window {
                Window::InSample => vec![
                    trade_at(&cost, bars, 1, "100", "1"),
                    trade_at(&cost, bars, 1, "-5", "-0.05"),
                ],
                Window::OutOfSample => (0..8)
                    .map(|j| {
                        if j < 6 {
                            trade_at(&cost, bars, 1 + 3 * j, "60", "0.6")
                        } else {
                            trade_at(&cost, bars, 1 + 3 * j, "-30", "-0.3")
                        }
                    })
                    .collect(),
            };
            let _asked: Vec<_> = trades
                .iter()
                .map(|t| (env.events)(t.entry.leg.trade_date))
                .collect();
            let out = RunOutput::hand_built(trades, d("500000"));
            let stamp_at = match window {
                Window::InSample => Decimal::ONE,
                Window::OutOfSample => {
                    oos_calls += 1;
                    if oos_calls > base_oos {
                        stress_m
                    } else {
                        Decimal::ONE
                    }
                }
            };
            Ok(out.stamped_for_test_at(&env, stamp_at))
        },
        &x.w.clock,
    )
    .unwrap_or_else(|e| panic!("fixture refused: {e:?}"))
    .into_draft()
}

fn sealed(x: &World5) -> (BacktestRunRecord, EvidenceLabel, CostBasis) {
    let cfg = BacktestConfig::load(x.w.config.path()).unwrap();
    let d = draft(x);
    let label = d.pooled_result().assessment.label;
    let basis = d.cost_basis();
    let a = build_verdict(&cfg, d.pooled_result(), d.stress_expectancy_r(), basis);
    let rec = seal(d, &a, &clock_2030()).unwrap_or_else(|e| panic!("seal refused: {e:?}"));
    (rec, label, basis)
}

fn is_named(rec: &BacktestRunRecord) {
    assert_eq!(rec.universe(), "nifty50");
    assert_eq!(
        rec.universe_source(),
        &UniverseSource::ConfigNamed {
            name: "nifty50".into()
        }
    );
}

#[tokio::test]
async fn seal_basis_is_approximate_when_only_is_legs_are_off_date() {
    let x = is_off_date_world().await;
    let (rec, label, basis) = sealed(&x);
    assert_eq!(
        basis,
        CostBasis::Approximate,
        "the draft basis still counts IS legs"
    );
    assert_ne!(
        label,
        EvidenceLabel::Exploratory,
        "OOS legs are all on-date"
    );
    assert_eq!(
        rec.verdict(),
        &Verdict::Pass {
            basis: CostBasis::Approximate
        },
        "never Pass{{Dated}} for an IS-approximate run"
    );
    assert_eq!(rec.cost_basis(), CostBasis::Approximate);
    is_named(&rec);
}

#[tokio::test]
async fn seal_basis_is_dated_when_every_leg_is_on_date() {
    let x = dated_world().await;
    let (rec, label, basis) = sealed(&x);
    assert_eq!(basis, CostBasis::Dated);
    assert_ne!(label, EvidenceLabel::Exploratory);
    assert_eq!(
        rec.verdict(),
        &Verdict::Pass {
            basis: CostBasis::Dated
        }
    );
    assert_eq!(rec.cost_basis(), CostBasis::Dated);
    is_named(&rec);
}

/// RG-D12: the same world as the Approximate case but with the shipped key (false) left alone:
/// the run seals as a Fail for exactly that reason, with the Approximate basis recorded, and its
/// label is the one the key-true run gets (the key changes the verdict, never the label).
#[tokio::test]
async fn seal_basis_is_approximate_fails_under_the_shipped_key() {
    let (_, key_label, _) = sealed(&is_off_date_world().await);
    let x = is_off_date_world_key(false).await;
    let (rec, label, basis) = sealed(&x);
    assert_eq!(basis, CostBasis::Approximate);
    assert_eq!(label, key_label);
    assert_ne!(label, EvidenceLabel::Exploratory);
    assert_eq!(
        rec.verdict(),
        &Verdict::Fail {
            reasons: vec!["approximate costs do not count as evidence".to_owned()]
        }
    );
    assert_eq!(rec.cost_basis(), CostBasis::Approximate);
    is_named(&rec);
}
