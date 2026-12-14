//! Unit tests of the private walk-forward helpers (AC-93).

#![allow(clippy::unwrap_used)]

use bazaar_backtest::{ChargeBreakdown, Fill, FillKind, LegInstrument, LegSide, Product};
use bazaar_core::candle::Interval;
use bazaar_core::money::{Price, Qty};
use chrono::TimeZone;
use chrono_tz::Asia::Kolkata;

use bazaar_backtest::{Leg, Trade};
use bazaar_core::backtest_run::FoldRow;
use bazaar_core::candle::Candle;
use bazaar_core::segment::Segment;
use chrono::NaiveDate;
use rust_decimal::Decimal;

use super::fold_row;
use crate::backtest::BacktestError;

fn bar(day: u32) -> Candle {
    let at = Kolkata.with_ymd_and_hms(2025, 1, day, 15, 30, 0).unwrap();
    let p = Decimal::ONE_HUNDRED;
    Candle::new(at, Interval::Day, [p; 4], 1, true).unwrap()
}

/// For `fold_row` only, which sums gross and net as given: net 2 is not gross 10 minus the
/// (empty) charges, so this trade would fail any check of that rule (QR-351-2).
fn trade(entry_day: u32, exit_day: u32) -> Trade {
    let price = Price::snap_to_tick(Decimal::ONE_HUNDRED, Decimal::ONE).unwrap();
    let fill = |side, kind, day| Fill {
        leg: Leg {
            instrument_token: 7,
            symbol: "ABC".into(),
            segment: Segment::Equity,
            instrument: LegInstrument::Cash,
            product: Product::Delivery,
            side,
            qty: Qty(1),
            price,
            trade_date: NaiveDate::from_ymd_opt(2025, 1, day).unwrap(),
        },
        kind,
        bar_time: bar(day).close_time(),
        reference_price: price,
        slippage_per_unit: Decimal::ZERO,
        charges: ChargeBreakdown::default(),
    };
    Trade {
        strategy_id: "s".into(),
        entry: fill(LegSide::Buy, FillKind::Entry, entry_day),
        exit: fill(LegSide::Sell, FillKind::TimeExit, exit_day),
        gross_pnl: Decimal::TEN,
        charges: ChargeBreakdown::default(),
        net_pnl: Decimal::TWO,
        risk_inr: Decimal::ONE,
        r_multiple: None,
        regime: None,
    }
}

/// AC-93: an in-sample or next-fold trade never adds to a fold's P&L or trade count.
#[test]
fn fold_row_refuses_trade_outside_oos_window() {
    let bars = [bar(6), bar(7), bar(8)];
    for (entry, exit) in [(5, 7), (6, 9), (5, 9), (2, 3), (9, 10)] {
        let got = fold_row(2, &bars, &[trade(6, 7), trade(entry, exit)]);
        assert!(
            matches!(&got, Err(BacktestError::Invalid(m)) if m.contains("out-of-sample window")),
            "entry {entry}, exit {exit}: {got:?}"
        );
    }
    let row = fold_row(2, &bars, &[trade(6, 6), trade(6, 8)]).unwrap();
    let day = |d| NaiveDate::from_ymd_opt(2025, 1, d).unwrap();
    let want = FoldRow {
        index: 2,
        oos_from: day(6),
        oos_to: day(8),
        trades: 2,
        net_before_charges: Decimal::from(20),
        net_after_charges: Decimal::from(4),
    };
    assert_eq!(row, want);
}

/// AC-93: one bad trade among valid ones refuses the whole fold, wherever it sits in the list.
#[test]
fn fold_row_one_bad_trade_among_valid_ones_refuses_the_whole_fold() {
    let bars = [bar(6), bar(7), bar(8)];
    let bad = trade(5, 7);
    let sets = [
        vec![bad.clone(), trade(6, 7), trade(7, 8)],
        vec![trade(6, 7), bad.clone(), trade(7, 8)],
        vec![trade(6, 7), trade(7, 8), bad.clone()],
    ];
    for set in &sets {
        let got = fold_row(1, &bars, set);
        assert!(
            matches!(&got, Err(BacktestError::Invalid(m)) if m.contains("out-of-sample window")),
            "{got:?}"
        );
    }
}

/// QR-351-1: the window is first..=last bar, so bars out of date order (or a repeated date)
/// are refused, never read as an empty or wrong window.
#[test]
fn fold_row_refuses_unordered_bars() {
    for bars in [
        vec![bar(8), bar(7), bar(6)],
        vec![bar(6), bar(8), bar(7)],
        vec![bar(6), bar(6)],
    ] {
        let got = fold_row(0, &bars, &[]);
        assert!(
            matches!(&got, Err(BacktestError::Invalid(m)) if m == "out-of-sample bars out of order"),
            "{got:?}"
        );
    }
}

/// AC-93: a plain in-window fold keeps its exact figures, and a refused call leaves the next
/// call on the same inputs unchanged.
#[test]
fn fold_row_plain_fold_figures_are_unchanged() {
    let bars = [bar(6), bar(7), bar(8)];
    let good = [trade(6, 7), trade(7, 8)];
    let first = fold_row(0, &bars, &good).unwrap();
    assert!(fold_row(0, &bars, &[trade(6, 7), trade(5, 7)]).is_err());
    let second = fold_row(0, &bars, &good).unwrap();
    assert_eq!(first, second);
    assert_eq!(first.trades, 2);
    assert_eq!(first.net_before_charges, Decimal::from(20));
    assert_eq!(first.net_after_charges, Decimal::from(4));
    let none = fold_row(3, &bars, &[]).unwrap();
    assert_eq!((none.trades, none.net_before_charges), (0, Decimal::ZERO));
    let empty = fold_row(3, &[], &good);
    assert!(
        matches!(&empty, Err(BacktestError::Invalid(m)) if m.contains("empty")),
        "{empty:?}"
    );
}
