//! F9E slice 16b2b acceptance test (AC-119, with AC-117 a): the seal's cost basis counts IS, OOS
//! and stress legs (the 16b2 draft basis), while the walk-forward assessment's cost flag counts
//! pooled OOS legs only. A run whose only off-date legs are in-sample therefore assesses as
//! passing (flag false) yet seals as `Pass { basis: Approximate }`, never `Pass { basis: Dated }`.
//!
//! The fixture is `backtest_seal.rs`'s passing draft (four folds of eight R-trades) with a second
//! NSE delivery rate set in force from `NEWER`: a leg dated before it was charged with the older
//! set and is off-date under `LatestForAll`. The fixture proves its own dates before it asserts.
//!
//! Names assumed (all from the 16b2 seal tests): `bazaar_cli::backtest::{seal, SealError,
//! WalkForwardDraft}`, `WalkForwardAssembled::into_draft`, `WalkForwardDraft::{cost_basis,
//! pooled_result, stress_expectancy_r}`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::range_plus_one
)]

mod backtest_support;

use std::cell::RefCell;

use backtest_support::*;
use bazaar_backtest::engine::RunOutput;
use bazaar_backtest::types::{
    ChargeBreakdown, EvidenceLabel, Fill, FillKind, Leg, LegInstrument, LegSide,
};
use bazaar_backtest::verdict::build_verdict;
use bazaar_backtest::walkforward::{Window, split};
use bazaar_backtest::{BacktestConfig, CostModel, HistoryPolicy, Product, Trade};
use bazaar_cli::backtest::{WalkForwardDraft, seal};
use bazaar_core::backtest_run::{CostBasis, Verdict};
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

const ID: &str = "fire";
const A: NaiveDate = NaiveDate::from_ymd_opt(2021, 1, 4).unwrap();
const B: NaiveDate = NaiveDate::from_ymd_opt(2026, 3, 30).unwrap();

/// The newer rate set: after the first folds' in-sample legs (2021 to early 2022), before every
/// out-of-sample leg (2023 on). The fixture asserts both.
const NEWER_OFF_IS: &str = "2022-01-01";
/// A newer set that predates every leg: nothing is off-date (the control).
const NEWER_ALL_ON: &str = "2020-06-01";

fn multi_year_config(newer: &str) -> TempDir {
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
    edit(
        dir.path(),
        "charges.toml",
        "effective_from = \"2026-11-20\"",
        "effective_from = \"2020-01-01\"",
    );
    // A second set for NSE delivery buy and sell: the latest one.
    let mut text = std::fs::read_to_string(dir.path().join("charges.toml")).unwrap();
    for side in ["buy", "sell"] {
        text.push_str(&format!(
            "\n[[rate_set]]\nexchange = \"NSE\"\nsegment = \"equity_delivery\"\nside = \"{side}\"\n\
             effective_from = \"{newer}\"\nverified_on = \"2026-11-20\"\nsource = \"test fixture\"\n\
             turnover_basis = \"notional\"\nbrokerage = {{ kind = \"zero\" }}\n\
             stt_ctt_pct = \"0.1\"\nexchange_txn_pct = \"0.00307\"\nsebi_per_crore = \"10\"\n\
             ipft_pct = \"0.0000001\"\nstamp_pct = \"0.015\"\n"
        ));
    }
    std::fs::write(dir.path().join("charges.toml"), text).unwrap();
    dir
}

fn table() -> toml::Table {
    "[params]\nn = 1.5\n".parse().unwrap()
}

fn one_set() -> Vec<Vec<(String, String)>> {
    vec![vec![("n".to_owned(), "1.5".to_owned())]]
}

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

/// The passing draft over the two-rate-set world, and the leg dates its in-sample and
/// out-of-sample (base and stress) runs used.
struct Walked {
    draft: WalkForwardDraft,
    is_dates: Vec<NaiveDate>,
    oos_dates: Vec<NaiveDate>,
}

async fn walked(newer: &str) -> Walked {
    let mut w = World::with_config(multi_year_config(newer));
    w.add_over("ABC", A, B);
    let a = w.ok(&request_over(&["ABC"], A, B)).await;
    let cfg = BacktestConfig::load(w.config.path()).unwrap();
    let folds = split(a.bars("ABC").unwrap(), &cfg).unwrap();
    assert_eq!(folds.len(), 4, "fixture: four folds");
    let stress_m = cfg.fills.stress_slippage_multiplier;
    let charges = config::load::<ChargesConfig>(w.config.path()).unwrap();
    let cost = CostModel::new(&charges, HistoryPolicy::LatestForAll, ChargeExchange::Nse);
    let events = |_: NaiveDate| EventFlags {
        results_window: Tri::Known(false),
        policy_day: Tri::Known(false),
        option_on_own_expiry: Tri::Known(false),
    };
    let (is_dates, oos_dates) = (RefCell::new(Vec::new()), RefCell::new(Vec::new()));
    let mut oos_calls = 0_usize;
    let got = a
        .walk_forward(
            "ABC",
            ID,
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
                let legs = trades
                    .iter()
                    .flat_map(|t| [t.entry.leg.trade_date, t.exit.leg.trade_date]);
                match window {
                    Window::InSample => is_dates.borrow_mut().extend(legs),
                    Window::OutOfSample => oos_dates.borrow_mut().extend(legs),
                }
                // A fake gate reads the calendar once per entry, as the real gate does.
                let _asked: Vec<_> = trades
                    .iter()
                    .map(|t| (env.events)(t.entry.leg.trade_date))
                    .collect();
                let out = RunOutput::hand_built(trades, d("500000"));
                let at = match window {
                    Window::InSample => Decimal::ONE,
                    Window::OutOfSample => {
                        oos_calls += 1;
                        if oos_calls > folds.len() {
                            stress_m
                        } else {
                            Decimal::ONE
                        }
                    }
                };
                Ok(out.stamped_for_test_at(&env, at))
            },
            &w.clock,
        )
        .unwrap_or_else(|e| panic!("fixture refused: {e:?}"));
    Walked {
        draft: got.into_draft(),
        is_dates: is_dates.into_inner(),
        oos_dates: oos_dates.into_inner(),
    }
}

fn clock_2030() -> FakeClock {
    FakeClock::at(Kolkata.with_ymd_and_hms(2030, 3, 4, 10, 15, 0).unwrap())
}

fn shipped() -> BacktestConfig {
    BacktestConfig::load(&backtest_support::repo_config()).unwrap()
}

/// AC-119: IS-only off-date legs keep the assessment's flag false (it reads pooled OOS legs) but
/// the draft basis counts them, so the seal says `Pass { Approximate }`, never `Pass { Dated }`.
#[tokio::test]
async fn seal_basis_is_approximate_when_only_is_legs_are_off_date() {
    let newer: NaiveDate = NEWER_OFF_IS.parse().unwrap();
    let x = walked(NEWER_OFF_IS).await;
    // The fixture: some in-sample leg is off-date, every out-of-sample leg is on-date.
    assert!(
        x.is_dates.iter().any(|d| *d < newer),
        "fixture: an IS leg before {newer}: {:?}",
        x.is_dates
    );
    assert!(
        x.oos_dates.iter().all(|d| *d >= newer),
        "fixture: every OOS leg from {newer}: {:?}",
        x.oos_dates
    );
    // The assessment's flag reads the pooled OOS legs only: not exploratory, bar met.
    let a = &x.draft.pooled_result().assessment;
    assert_ne!(a.label, EvidenceLabel::Exploratory);
    assert!(
        a.meets_pooled_bar,
        "OOS legs are all on-date: {:?}",
        a.label
    );
    // The draft basis counts every leg, IS included.
    assert_eq!(x.draft.cost_basis(), CostBasis::Approximate);

    let cfg = shipped();
    let assessed = build_verdict(
        &cfg,
        x.draft.pooled_result(),
        x.draft.stress_expectancy_r(),
        x.draft.cost_basis(),
    );
    let rec = seal(x.draft, &assessed, &clock_2030()).expect("the passing draft seals");
    assert_eq!(
        rec.verdict(),
        &Verdict::Pass {
            basis: CostBasis::Approximate
        }
    );
    assert_ne!(
        rec.verdict(),
        &Verdict::Pass {
            basis: CostBasis::Dated
        },
        "never Dated while an IS leg is off-date"
    );
    assert_eq!(rec.cost_basis(), CostBasis::Approximate);
}

/// The control: the same run with every leg on-date seals `Pass { Dated }` (so the test above
/// fails because of the IS legs, not because the fixture can never reach Dated).
#[tokio::test]
async fn seal_basis_is_dated_when_every_leg_is_on_date() {
    let x = walked(NEWER_ALL_ON).await;
    let newer: NaiveDate = NEWER_ALL_ON.parse().unwrap();
    assert!(x.is_dates.iter().chain(&x.oos_dates).all(|d| *d >= newer));
    assert_eq!(x.draft.cost_basis(), CostBasis::Dated);
    let cfg = shipped();
    let assessed = build_verdict(
        &cfg,
        x.draft.pooled_result(),
        x.draft.stress_expectancy_r(),
        x.draft.cost_basis(),
    );
    let rec = seal(x.draft, &assessed, &clock_2030()).expect("the passing draft seals");
    assert_eq!(
        rec.verdict(),
        &Verdict::Pass {
            basis: CostBasis::Dated
        }
    );
}
