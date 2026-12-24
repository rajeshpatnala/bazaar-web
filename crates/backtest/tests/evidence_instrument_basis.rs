//! F9E s17a3 AC-83: the evidence a walk-forward gates its windows with carries the run's own
//! instrument basis (never a hardcoded `AsOf`).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use bazaar_backtest::engine::RunOutput;
use bazaar_backtest::types::{
    ChargeBreakdown, Fill, FillKind, Leg, LegInstrument, LegSide, Product,
};
use bazaar_backtest::walkforward::{ParamSet, WfParams, Window, walk_forward_gated};
use bazaar_backtest::{BacktestConfig, CostModel, HistoryPolicy, Trade};
use bazaar_core::backtest_run::InstrumentBasis as RunBasis;
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::config::{self, ChargeExchange, ChargesConfig};
use bazaar_core::money::{Price, Qty};
use bazaar_core::segment::Segment;
use bazaar_risk::rules::inputs::{EventFlags, InstrumentBasis};
use bazaar_risk::types::Tri;
use chrono::{Datelike, NaiveDate, TimeZone, Weekday};
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")
}

fn gate() -> bazaar_risk::config::GateConfig {
    let text = std::fs::read_to_string(dir().join("risk.toml")).unwrap();
    bazaar_risk::config::GateConfig::from_toml_str(&text).unwrap()
}

fn bars() -> Vec<Candle> {
    let mut date = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
    let mut out = Vec::new();
    while date <= NaiveDate::from_ymd_opt(2028, 2, 28).unwrap() {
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

fn trade(cost: &CostModel<'_>, bar: &Candle, net: &str, r: &str) -> Trade {
    let price = Price::snap_to_tick(d("100"), d("0.05")).unwrap();
    let fill = |side| {
        let leg = Leg {
            instrument_token: 1,
            symbol: "S1".into(),
            segment: Segment::Equity,
            instrument: LegInstrument::Cash,
            product: Product::Delivery,
            side,
            qty: Qty(1),
            price,
            trade_date: bar.close_time().date_naive(),
        };
        let charges: ChargeBreakdown = cost.charges_excl_dp(&leg).unwrap();
        Fill {
            leg,
            kind: FillKind::Entry,
            bar_time: bar.close_time(),
            reference_price: price,
            slippage_per_unit: Decimal::ZERO,
            charges,
        }
    };
    Trade {
        strategy_id: "s".into(),
        entry: fill(LegSide::Buy),
        exit: fill(LegSide::Sell),
        gross_pnl: d(net),
        charges: ChargeBreakdown::default(),
        net_pnl: d(net),
        risk_inr: d("100"),
        r_multiple: Some(d(r)),
        regime: None,
    }
}

fn quiet(_: NaiveDate) -> EventFlags {
    EventFlags {
        results_window: Tri::Known(false),
        policy_day: Tri::Known(false),
        option_on_own_expiry: Tri::Known(false),
    }
}

/// Names assumed: `WfParams.instrument_basis: bazaar_core::backtest_run::InstrumentBasis`.
#[test]
fn walk_forward_evidence_carries_the_runs_instrument_basis() {
    let mut cfg = BacktestConfig::load(&dir()).unwrap();
    cfg.walk_forward.in_sample_months = 4;
    cfg.walk_forward.out_of_sample_months = 2;
    cfg.walk_forward.step_months = 2;
    cfg.walk_forward.warmup_bars = 0;
    let charges: ChargesConfig = config::load(&dir()).unwrap();
    let sets = [ParamSet {
        id: "s".into(),
        params: "p=0".into(),
    }];
    for (run_basis, want) in [
        (RunBasis::AsOf, InstrumentBasis::AsOf),
        (RunBasis::Approximate, InstrumentBasis::Approximate),
    ] {
        let cost = CostModel::new(&charges, HistoryPolicy::Strict, ChargeExchange::Nse);
        let p = WfParams {
            capital: d("100000"),
            sets: &sets,
            cost,
            instrument_basis: run_basis,
        };
        let mut seen = Vec::new();
        walk_forward_gated(
            &cfg,
            &gate(),
            &bars(),
            &p,
            "IT",
            &quiet,
            &mut |w, _, b, env| {
                seen.push((w, env.evidence.instrument_basis));
                let bar = b.last().unwrap();
                let trades = vec![
                    trade(&cost, bar, "50", "0.5"),
                    trade(&cost, bar, "-5", "-0.05"),
                ];
                Ok(RunOutput::hand_built(trades, p.capital).stamped_for_test(&env))
            },
        )
        .unwrap();
        for window in [Window::InSample, Window::OutOfSample] {
            assert!(seen.iter().any(|(w, _)| *w == window), "no {window:?} run");
        }
        for (w, basis) in seen {
            assert_eq!(basis, Tri::Known(want), "{run_basis:?} {w:?}");
        }
    }
}
