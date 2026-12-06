//! F9E 14a developer tests beyond the tester's file: caps, plain-run verdict, fold order,
//! `from_stored`, and the error not echoing params text.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use bazaar_core::backtest_run::{
    BacktestRunInput, BacktestRunRecord, ChargesRange, CostBasis, FoldRow, InstrumentBasis,
    MAX_LABEL_LEN, MAX_PARAMS_TEXT_LEN, MAX_REASONS, Pooled, RunInterval, RunKind, Verdict,
};
use bazaar_core::testutil::FakeClock;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

fn clock() -> FakeClock {
    FakeClock::at(Kolkata.with_ymd_and_hms(2026, 12, 8, 9, 30, 0).unwrap())
}

fn fold(i: u32, from: NaiveDate, to: NaiveDate) -> FoldRow {
    FoldRow {
        index: i,
        oos_from: from,
        oos_to: to,
        trades: 1,
        net_before_charges: Decimal::ONE,
        net_after_charges: Decimal::ONE,
    }
}

fn base() -> BacktestRunInput {
    BacktestRunInput {
        strategy_id: "orb".into(),
        strategy_version: 1,
        params_text: "k=1".into(),
        params_sha256: "a".repeat(64),
        kind: RunKind::WalkForward,
        interval: RunInterval::Day,
        data_from: d(2022, 1, 3),
        data_to: d(2026, 12, 4),
        universe: "nifty50".into(),
        cost_basis: CostBasis::Dated,
        instrument_basis: InstrumentBasis::AsOf,
        charges_config_sha256: "b".repeat(64),
        backtest_config_sha256: "c".repeat(64),
        charges: ChargesRange::NoneLevied,
        trials: 1,
        folds: vec![fold(0, d(2024, 1, 1), d(2024, 2, 1))],
        pooled: Pooled {
            trades: 1,
            net_before_charges: Decimal::ONE,
            net_after_charges: Decimal::ONE,
            profit_factor: None,
            expectancy_r: None,
        },
        verdict: Verdict::Pass { basis: "ok".into() },
    }
}

fn field_of(i: BacktestRunInput) -> &'static str {
    BacktestRunRecord::new(i, &clock())
        .expect_err("must be refused")
        .field()
}

#[test]
fn label_and_reason_caps_name_their_field() {
    let mut ok = base();
    ok.strategy_id = "x".repeat(MAX_LABEL_LEN);
    assert!(BacktestRunRecord::new(ok, &clock()).is_ok());
    let mut i = base();
    i.strategy_id = "x".repeat(MAX_LABEL_LEN + 1);
    assert_eq!(field_of(i), "strategy_id");
    let mut i = base();
    i.universe = "x".repeat(MAX_LABEL_LEN + 1);
    assert_eq!(field_of(i), "universe");
    let mut i = base();
    i.verdict = Verdict::Fail {
        reasons: vec!["r".into(); MAX_REASONS + 1],
    };
    assert_eq!(field_of(i), "verdict");
    let mut i = base();
    i.verdict = Verdict::Fail {
        reasons: vec!["ok".into(), " ".into()],
    };
    assert_eq!(field_of(i), "verdict");
}

#[test]
fn plain_run_with_an_assessed_verdict_names_verdict() {
    let mut i = base();
    i.kind = RunKind::Plain;
    i.folds = vec![];
    i.verdict = Verdict::Fail {
        reasons: vec!["x".into()],
    };
    assert_eq!(field_of(i), "verdict");
}

#[test]
fn duplicate_or_out_of_order_fold_index_names_folds() {
    let mut i = base();
    i.folds = vec![
        fold(1, d(2024, 1, 1), d(2024, 2, 1)),
        fold(1, d(2024, 3, 1), d(2024, 4, 1)),
    ];
    assert_eq!(field_of(i), "folds");
    let mut i = base();
    i.folds = vec![
        fold(2, d(2024, 1, 1), d(2024, 2, 1)),
        fold(1, d(2024, 3, 1), d(2024, 4, 1)),
    ];
    assert_eq!(field_of(i), "folds");
}

#[test]
fn from_stored_keeps_the_stored_time_and_validates_like_new() {
    let at = Kolkata.with_ymd_and_hms(2026, 1, 2, 10, 0, 0).unwrap();
    let r = BacktestRunRecord::from_stored(base(), at).unwrap();
    assert_eq!(r.created_at(), at);
    let mut bad = base();
    bad.universe = String::new();
    assert_eq!(
        BacktestRunRecord::from_stored(bad, at).unwrap_err().field(),
        "universe"
    );
}

#[test]
fn over_cap_params_text_is_not_echoed_in_the_error() {
    let mut i = base();
    i.params_text = "SECRETPARAMS".repeat(MAX_PARAMS_TEXT_LEN);
    let e = BacktestRunRecord::new(i, &clock()).unwrap_err();
    assert!(!e.to_string().contains("SECRETPARAMS"));
    assert!(e.to_string().len() < 200);
}
