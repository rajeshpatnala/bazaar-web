//! F9E slice 16b2 acceptance tests, core side (AC-91, AC-117 d): `BacktestRunRecord::new` never
//! builds a walk-forward record; `new_walk_forward` does, with every 14a rule and the injected
//! clock.
//!
//! Names assumed: `BacktestRunRecord::new_walk_forward(input: BacktestRunInput, clock: &dyn
//! Clock) -> Result<BacktestRunRecord, RunRecordError>` (same shape as `new`); that it refuses a
//! `RunKind::Plain` input naming `kind` (the mirror of `new`; open question in the shared list).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::str::FromStr;

use bazaar_core::backtest_run::{
    BacktestRunInput, BacktestRunRecord, ChargesRange, CostBasis, FoldRow, InstrumentBasis,
    InstrumentRow, Pooled, RunInterval, RunKind, UniverseSource, Verdict,
};
use bazaar_core::clock::Clock;
use bazaar_core::evidence::UniverseBasis;
use bazaar_core::testutil::FakeClock;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

fn dec(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

/// A 2030 instant: a wall-clock read (2026 or later "now") cannot equal it.
fn clock() -> FakeClock {
    FakeClock::at(Kolkata.with_ymd_and_hms(2030, 3, 4, 10, 15, 0).unwrap())
}

fn fold(i: u32, from: NaiveDate, to: NaiveDate) -> FoldRow {
    FoldRow {
        index: i,
        oos_from: from,
        oos_to: to,
        trades: 12,
        net_before_charges: dec("1500.50"),
        net_after_charges: dec("1210.25"),
    }
}

fn walk_forward_input(verdict: Verdict) -> BacktestRunInput {
    BacktestRunInput {
        strategy_id: "orb".into(),
        strategy_version: 3,
        params_text: "k=1.5;n=20".into(),
        params_sha256: "a".repeat(64),
        kind: RunKind::WalkForward,
        interval: RunInterval::Day,
        data_from: d(2022, 1, 3),
        data_to: d(2026, 12, 4),
        universe: "nifty50".into(),
        universe_source: UniverseSource::ConfigNamed {
            name: "nifty50".into(),
        },
        universe_members: vec![101],
        universe_sha256: "d".repeat(64),
        universe_basis: UniverseBasis::CurrentMembers,
        instrument_rows: vec![InstrumentRow {
            token: 101,
            trades: 24,
            net_after_charges: dec("4800.00"),
            sum_r: Decimal::ZERO,
        }],
        cost_basis: CostBasis::Dated,
        instrument_basis: InstrumentBasis::AsOf,
        charges_config_sha256: "b".repeat(64),
        backtest_config_sha256: "c".repeat(64),
        charges: ChargesRange::Range {
            from: d(2026, 1, 5),
            to: d(2026, 11, 20),
        },
        trials: 6,
        folds: vec![
            fold(0, d(2024, 1, 1), d(2024, 6, 28)),
            fold(1, d(2024, 7, 1), d(2024, 12, 31)),
        ],
        pooled: Pooled {
            trades: 24,
            net_before_charges: dec("6000.00"),
            net_after_charges: dec("4800.00"),
            profit_factor: Some(dec("1.45")),
            expectancy_r: Some(dec("0.21")),
            distinct_entry_dates: 10,
            skipped: 0,
            order_cap_skips: 0,
            worst_drawdown: None,
        },
        verdict,
    }
}

fn pass(basis: CostBasis) -> Verdict {
    Verdict::Pass { basis }
}

fn fail() -> Verdict {
    Verdict::Fail {
        reasons: vec!["trades 3 < 20".into()],
    }
}

/// AC-117 d: `new` refuses a walk-forward input with EACH verdict, naming `kind`. Refusing only
/// Pass (or only `NotAssessed`) is half right.
#[test]
fn walk_forward_record_needs_assessed_new_refuses_every_verdict_naming_kind() {
    let verdicts = [
        ("NotAssessed", Verdict::NotAssessed),
        ("Pass Dated", pass(CostBasis::Dated)),
        ("Pass Approximate", pass(CostBasis::Approximate)),
        ("Fail", fail()),
    ];
    for (name, v) in verdicts {
        let err = BacktestRunRecord::new(walk_forward_input(v), &clock())
            .expect_err(&format!("{name}: new must refuse a walk-forward input"));
        assert_eq!(err.field(), "kind", "{name}: wrong rule refused: {err}");
    }
}

/// Controls: `new` still builds a plain run, and the plain-run verdict rule is unchanged.
#[test]
fn walk_forward_record_needs_assessed_new_still_builds_plain() {
    let mut plain = walk_forward_input(Verdict::NotAssessed);
    plain.kind = RunKind::Plain;
    plain.folds.clear();
    plain.pooled.worst_drawdown = Some(bazaar_core::backtest_run::WorstDrawdown {
        token: 101,
        max_drawdown: Decimal::ONE,
        max_drawdown_pct: Decimal::ONE,
    });
    let r = BacktestRunRecord::new(plain.clone(), &clock()).expect("plain + NotAssessed builds");
    assert_eq!(r.kind(), RunKind::Plain);

    plain.verdict = pass(CostBasis::Dated);
    let err = BacktestRunRecord::new(plain, &clock()).expect_err("plain + Pass");
    assert_eq!(err.field(), "verdict", "{err}");
}

/// AC-91: `new_walk_forward` builds with the injected clock and keeps every field.
#[test]
fn new_walk_forward_builds_with_the_injected_clock() {
    let i = walk_forward_input(pass(CostBasis::Dated));
    let r = BacktestRunRecord::new_walk_forward(i.clone(), &clock()).unwrap();
    assert_eq!(r.created_at(), clock().now_ist());
    assert_eq!(r.created_at().timezone(), Kolkata);
    assert_eq!(r.kind(), RunKind::WalkForward);
    assert_eq!(r.params_sha256(), i.params_sha256);
    assert_eq!(r.cost_basis(), CostBasis::Dated);
    assert_eq!(r.instrument_basis(), InstrumentBasis::AsOf);
    assert_eq!(r.folds().len(), 2);
    assert_eq!(r.pooled().net_after_charges, dec("4800.00"));
    assert_eq!(r.verdict(), &pass(CostBasis::Dated));

    let f = BacktestRunRecord::new_walk_forward(walk_forward_input(fail()), &clock()).unwrap();
    assert_eq!(f.verdict(), &fail(), "a failed trial is a record too");
}

/// AC-91: every 14a rule still runs inside `new_walk_forward`, each naming its own field.
#[test]
fn new_walk_forward_still_runs_every_14a_rule() {
    // Pass basis differs from the cost basis (Approximate pass on Dated costs).
    let err = BacktestRunRecord::new_walk_forward(
        walk_forward_input(pass(CostBasis::Approximate)),
        &clock(),
    )
    .expect_err("approximate pass on dated costs");
    assert_eq!(err.field(), "verdict", "{err}");

    // NotAssessed is no walk-forward verdict.
    let err =
        BacktestRunRecord::new_walk_forward(walk_forward_input(Verdict::NotAssessed), &clock())
            .expect_err("NotAssessed");
    assert_eq!(err.field(), "verdict", "{err}");

    // Pooled trades must equal the fold sum.
    let mut i = walk_forward_input(fail());
    i.folds[0].trades = 1;
    let err = BacktestRunRecord::new_walk_forward(i, &clock()).expect_err("fold sum");
    assert_eq!(err.field(), "pooled", "{err}");

    // Overlapping folds.
    let mut i = walk_forward_input(fail());
    i.folds[1].oos_from = d(2024, 6, 1);
    let err = BacktestRunRecord::new_walk_forward(i, &clock()).expect_err("overlap");
    assert_eq!(err.field(), "folds", "{err}");

    // Zero trials, empty strategy id.
    let mut i = walk_forward_input(fail());
    i.trials = 0;
    assert_eq!(
        BacktestRunRecord::new_walk_forward(i, &clock())
            .unwrap_err()
            .field(),
        "trials"
    );
    let mut i = walk_forward_input(fail());
    i.strategy_id = String::new();
    assert_eq!(
        BacktestRunRecord::new_walk_forward(i, &clock())
            .unwrap_err()
            .field(),
        "strategy_id"
    );
}

/// Mirror rule (name assumed): `new_walk_forward` is for walk-forward only.
#[test]
fn new_walk_forward_refuses_a_plain_input_naming_kind() {
    let mut plain = walk_forward_input(Verdict::NotAssessed);
    plain.kind = RunKind::Plain;
    plain.folds.clear();
    let err = BacktestRunRecord::new_walk_forward(plain, &clock()).expect_err("plain input");
    assert_eq!(err.field(), "kind", "{err}");
}
