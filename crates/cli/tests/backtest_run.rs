//! F9E slice 15a3 acceptance tests: `Assembly::run` sees no bar after `to` (AC-16) and holds the
//! G16 per-order cap (AC-17).
//!
//! Names assumed (not in the criteria): `Assembly::run(symbol: &str, product: Product,
//! capital: Decimal, strategy: &mut dyn Strategy, regimes: &dyn RegimeProvider,
//! policy: &mut dyn EntryPolicy) -> Result<RunOutput, AssembleError>`; a symbol that is not in
//! the assembly is `AssembleError::InvalidRequest { field: "symbol" }`; an engine error is
//! `AssembleError::Backtest(_)` carrying the engine's own `BacktestError`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::many_single_char_names
)]

mod backtest_support;
#[path = "backtest_support/run.rs"]
mod run_support;

use backtest_support::*;
use bazaar_backtest::engine::RunOutput;
use bazaar_backtest::{BacktestError, FillKind};
use bazaar_cli::backtest::AssembleError;
use bazaar_risk::config::{Baseline, EffectiveLimits, GateConfig};
use bazaar_strategies::ExitError;
use chrono::NaiveDate;
use run_support::*;
use rust_decimal::Decimal;

// ---------------------------------------------------------------- AC-16: no bar after the range

/// A 40% gap down, far below the 96.20 stop.
const CRASH: Row = ["60.00", "61.00", "50.00", "60.00"];
/// A gap far above the 130 target.
const SPIKE: Row = ["150.00", "200.00", "149.00", "180.00"];
/// Opens inside the entry zone, so a signal on the `to` bar would fill on it if it leaked.
const FILLABLE: Row = FLAT;

fn later_days(w: &World) -> Vec<NaiveDate> {
    trading_days(&w.cal, date(2026, 12, 21), date(2026, 12, 31))
}

/// The default world plus bars (and a lot and tick change) after `to`, behind a source and a repo
/// that ignore the asked range, so the fakes are not what keeps them out.
fn with_later_bars(rows: &[Row]) -> World {
    let mut w = World::one();
    w.candles.ignore_range = true;
    w.history.ignore_range = true;
    for (i, day) in later_days(&w).into_iter().enumerate() {
        let c = candle(&w.cal, day, rows[i % rows.len()], true);
        w.candles.bars.get_mut("ABC").unwrap().push(c);
    }
    let later = snapshot("ABC", date(2026, 12, 21), "EQ", "0.10", 50);
    w.history.rows.get_mut("ABC").unwrap().push(later);
    w
}

async fn run_world(w: &World, strategy: &mut Fire) -> RunOutput {
    let a = w.ok(&request(&["ABC"])).await;
    run_with(&a, "ABC", "500000", strategy)
}

#[tokio::test]
async fn lookahead_runner_ignores_bars_after_to() {
    let clean = World::one();
    let crashed = with_later_bars(&[CRASH, SPIKE]);
    let spiked = with_later_bars(&[SPIKE, CRASH]);

    // One closed round trip and then a second position that is still open on `to`.
    let strategy = || fire(&[1, 8], &[4]);
    let base = run_world(&clean, &mut strategy()).await;
    assert_eq!(base.trades.len(), 2, "fixture: {base:?}");
    for w in [&crashed, &spiked] {
        let mut s = strategy();
        let got = run_world(w, &mut s).await;
        // Trades (dates, prices, quantity, charges, P&L), equity, skips, snapshot dates.
        assert_eq!(got, base);
        // Nothing is decided on the last bar, so the newest bar shown is the day before `to`.
        let days = w.days();
        assert_eq!(s.seen.iter().max(), Some(&days[days.len() - 2]));
    }
    // The bar dated on `to` is used: the open position is closed on it.
    let last = &base.trades[1].exit;
    assert_eq!(last.bar_time.date_naive(), to());
    assert_eq!(last.kind, FillKind::TimeExit);
}

#[tokio::test]
async fn lookahead_runner_ignores_bars_after_to_for_a_position_open_at_to() {
    let up = run_world(&with_later_bars(&[SPIKE]), &mut fire(&[1], &[])).await;
    let down = run_world(&with_later_bars(&[CRASH]), &mut fire(&[1], &[])).await;
    let none = run_world(&World::one(), &mut fire(&[1], &[])).await;
    assert_eq!(none.trades.len(), 1, "fixture: open at the end");
    let t = &none.trades[0];
    assert_eq!(t.exit.bar_time.date_naive(), to());
    assert_eq!(t.exit.kind, FillKind::TimeExit);
    // Valued near the `to` close of 100.10, neither stopped by the crash nor paid the spike.
    assert!(
        t.exit.leg.price.value() > d("99") && t.exit.leg.price.value() <= d("100.10"),
        "{:?}",
        t.exit.leg.price
    );
    for other in [up, down] {
        assert_eq!(other.trades[0].net_pnl, t.net_pnl);
        assert_eq!(other.trades[0].charges, t.charges);
        assert_eq!(other, none);
    }
}

#[tokio::test]
async fn lookahead_runner_ignores_bars_after_to_so_a_signal_on_to_never_fills() {
    let clean = World::one();
    let dirty = with_later_bars(&[FILLABLE]);
    let at_to = clean.days().len() - 1;
    // `fire_at` also holds the index before `to`, which proves a late signal can fill.
    let control = run_world(&clean, &mut fire(&[at_to - 1], &[])).await;
    assert_eq!(control.trades.len(), 1, "fixture: fills on `to`");
    for w in [&clean, &dirty] {
        let got = run_world(w, &mut fire(&[at_to], &[])).await;
        assert!(got.trades.is_empty(), "{:?}", got.trades);
    }
}

// ---------------------------------------------------------------- AC-17: G16

/// Entry 600, stop 590: risk sizing and the position-value cap both allow far more than G16.
const AT_600: Levels = ["597", "600", "590", "650"];
const BAR_600: Row = ["598.00", "598.80", "597.50", "598.00"];

fn limits(w: &World) -> EffectiveLimits {
    let text = std::fs::read_to_string(w.config.path().join("risk.toml")).unwrap();
    GateConfig::from_toml_str(&text)
        .unwrap()
        .effective(&Baseline::none())
}

fn lower_cap(w: &World, value: &str) {
    // The `[limits]` row only; the `[hard_limits]` row is followed by another key.
    edit(
        w.config.path(),
        "risk.toml",
        "max_notional_per_order_inr = \"25000\"    # G16, rupees; owner confirmed 2026-12-05 (Q61)\nmin_charges",
        &format!("max_notional_per_order_inr = \"{value}\"\nmin_charges"),
    );
}

/// The default range with every bar equal to `row` and one snapshot with `lot`.
fn priced(row: Row, lot: u32) -> World {
    let mut w = World::one();
    let bars = w
        .days()
        .into_iter()
        .map(|x| candle(&w.cal, x, row, true))
        .collect();
    w.candles.bars.insert("ABC".into(), bars);
    w.rows("ABC", &[(from(), "EQ", "0.05", lot)]);
    w
}

#[tokio::test]
async fn capital_5_lakh_is_capped_by_g16() {
    // (lowered cap, lot size, expected shares): the shipped cap, a lower one, and a lot of 20.
    for (lowered, lot, shares) in [(None, 1, 41_u32), (Some("10000"), 1, 16), (None, 20, 40)] {
        let w = priced(BAR_600, lot);
        if let Some(v) = lowered {
            lower_cap(&w, v);
        }
        let lim = limits(&w);
        let cap = lim.max_notional_per_order_inr;
        // G16 is what binds: the position-value cap on 5,00,000 is far higher.
        assert!(cap < d("500000") * lim.max_position_value_pct / d("100"));
        let out = run_world(&w, &mut fire_with(AT_600, &[1], &[4])).await;
        assert_eq!(out.trades.len(), 1, "{out:?}");
        let leg = &out.trades[0].entry.leg;
        let lots = (cap / d("600") / Decimal::from(lot)).floor();
        assert_eq!(Decimal::from(leg.qty.0), lots * Decimal::from(lot));
        assert_eq!(leg.qty.0, shares, "cap {cap}, lot {lot}");
        let qty = Decimal::from(leg.qty.0);
        assert!(qty * d("600") <= cap, "order value at the limit price");
        assert!(qty * leg.price.value() <= cap, "order value as filled");
    }
}

#[tokio::test]
async fn capital_5_lakh_is_capped_by_g16_so_a_lot_above_the_cap_takes_no_trade() {
    // One share just under the cap trades; one share just over it never does.
    let under = priced(["23950", "23960", "23940", "23950"], 1);
    let levels: Levels = ["23900", "24000", "23800", "25000"];
    let out = run_world(&under, &mut fire_with(levels, &[1], &[4])).await;
    assert_eq!(out.trades.len(), 1, "control: {out:?}");
    assert_eq!(out.trades[0].entry.leg.qty.0, 1);

    let over = priced(["25950", "25960", "25940", "25950"], 1);
    assert!(limits(&over).max_notional_per_order_inr < d("26000"));
    let levels: Levels = ["25900", "26000", "25800", "27000"];
    let out = run_world(&over, &mut fire_with(levels, &[1], &[4])).await;
    assert!(out.trades.is_empty(), "{:?}", out.trades);
    // A sizing refusal is counted; the engine gives no reason text, and it is not a lot change.
    assert_eq!(out.skipped, 1);
    assert_eq!(out.lot_skips, Vec::new());
}

// ---------------------------------------------------------------- the run uses the assembly

#[tokio::test]
async fn ac16_run_over_a_widened_assembly_uses_its_dated_history() {
    // Deferred from 15a2 (AC-46): widened from days[1]; the lot changes on the fill bar of a
    // signal taken on days[2].
    let mut w = World::one();
    let days = w.days();
    w.rows(
        "ABC",
        &[(days[1], "EQ", "0.05", 1), (days[3], "EQ", "0.05", 100)],
    );
    let a = w.ok(&request(&["ABC"])).await;
    let out = run_with(&a, "ABC", "500000", &mut fire(&[2], &[]));
    assert!(out.trades.is_empty(), "{out:?}");
    let skips: Vec<_> = out
        .lot_skips
        .iter()
        .map(|s| (s.signal_date, s.fill_date))
        .collect();
    assert_eq!(skips, vec![(days[2], days[3])]);
    // The later row's own date; how the re-dated first row is reported is AC-85's.
    assert_eq!(out.snapshot_dates.last(), Some(&days[3]));
    assert_eq!(a.widened_from("ABC"), Some(days[1]));
}

#[tokio::test]
async fn ac16_run_for_a_symbol_outside_the_assembly_is_refused_naming_symbol() {
    let w = World::one();
    let a = w.ok(&request(&["ABC"])).await;
    let mut s = fire(&[1], &[]);
    let e = err(try_run(&a, "XYZ", "500000", &mut s));
    assert!(
        matches!(e, AssembleError::InvalidRequest { field: "symbol" }),
        "{e:?}"
    );
    assert!(s.seen.is_empty(), "nothing ran");
}

#[tokio::test]
async fn ac16_run_returns_the_engine_error_unchanged() {
    let w = World::one();
    let a = w.ok(&request(&["ABC"])).await;
    let mut s = fire(&[1], &[]);
    s.manage_fails = Some("fixture fault");
    let e = err(try_run(&a, "ABC", "500000", &mut s));
    let want = ExitError::Context("fixture fault".into()).to_string();
    assert!(
        matches!(&e, AssembleError::Backtest(BacktestError::Invalid(m)) if *m == want),
        "{e:?}"
    );
}
