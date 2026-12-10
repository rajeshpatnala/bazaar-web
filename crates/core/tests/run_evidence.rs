//! LIVE slice 0, AC-01: `UniverseBasis` and `RunEvidence`. Written before the code: every name
//! below is assumed (see the shared test list); adjust `base()` in ONE place if a name moves.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::str::FromStr;

use bazaar_core::backtest_run::{CostBasis, RunId};
use bazaar_core::evidence::{RunEvidence, RunEvidenceError, RunEvidenceInput, UniverseBasis};
use rust_decimal::Decimal;

fn dec(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

/// Every count is distinct (N 40, K 12, M 9, n 5), so a swapped field is caught.
fn base() -> RunEvidenceInput {
    RunEvidenceInput {
        run_id: RunId::from(7),
        pooled_trades: 40,
        pooled_profit_factor: Some(dec("1.45")),
        pooled_expectancy_r: Some(dec("0.21")),
        walk_forward_pass: true,
        cost_basis: CostBasis::Approximate,
        universe_size: 12,
        traded_instruments: 9,
        universe_basis: UniverseBasis::CurrentMembers,
        own_trades: 5,
        own_net_after_charges: dec("-1234.55"),
        own_expectancy_r: Some(dec("-0.30")),
    }
}

/// The exact variant refused, and it names the field.
fn refused(input: RunEvidenceInput, want: RunEvidenceError, field: &str) {
    let err = RunEvidence::new(input).expect_err("must be refused");
    assert_eq!(err, want, "wrong rule refused: {err}");
    assert_eq!(err.field(), field);
    assert!(
        err.to_string().contains(field),
        "message does not name {field}: {err}"
    );
}

#[test]
fn run_evidence_refuses_inconsistent_counts_ac1() {
    // K = 0 (everything else zero, so no other rule can be the one that fires).
    let mut i = base();
    i.universe_size = 0;
    i.traded_instruments = 0;
    i.pooled_trades = 0;
    i.own_trades = 0;
    i.own_expectancy_r = None;
    refused(i, RunEvidenceError::UniverseEmpty, "universe_size");

    // M > K, by one.
    let mut i = base();
    i.traded_instruments = 13;
    refused(
        i,
        RunEvidenceError::TradedAboveUniverse,
        "traded_instruments",
    );

    // M > pooled trades, by one (M 9 is within K 12, own 5 within the 8 pooled).
    let mut i = base();
    i.pooled_trades = 8;
    refused(i, RunEvidenceError::TradedAbovePooled, "traded_instruments");

    // Own trades on this stock while no stock traded at all.
    for own in [1, 5] {
        let mut i = base();
        i.traded_instruments = 0;
        i.own_trades = own;
        refused(
            i,
            RunEvidenceError::OwnTradesWithoutTradedStocks,
            "own_trades",
        );
    }

    // n > pooled trades, by one.
    let mut i = base();
    i.own_trades = 41;
    refused(i, RunEvidenceError::OwnTradesAbovePooled, "own_trades");

    // An expectancy with no own trades, even a zero one.
    for value in ["-0.30", "0", "0.50"] {
        let mut i = base();
        i.own_trades = 0;
        i.own_expectancy_r = Some(dec(value));
        refused(
            i,
            RunEvidenceError::OwnExpectancyWithoutTrades,
            "own_expectancy_r",
        );
    }
}

#[test]
fn run_evidence_accepts_the_edges_ac1() {
    // M == K.
    let mut i = base();
    i.traded_instruments = 12;
    assert!(RunEvidence::new(i).is_ok(), "M == K is consistent");
    // n == pooled trades.
    let mut i = base();
    i.own_trades = 40;
    assert!(RunEvidence::new(i).is_ok(), "n == N is consistent");
    // M == pooled trades (one trade on each traded stock).
    let mut i = base();
    i.pooled_trades = 9;
    assert!(RunEvidence::new(i).is_ok(), "M == N is consistent");
    // M = 0 with n = 0: a run that never traded.
    let mut i = base();
    i.pooled_trades = 0;
    i.traded_instruments = 0;
    i.own_trades = 0;
    i.own_expectancy_r = None;
    assert!(
        RunEvidence::new(i).is_ok(),
        "M = 0 with n = 0 is consistent"
    );
    // n > 0 with no expectancy: every trade may lack an R figure.
    let mut i = base();
    i.own_expectancy_r = None;
    let e = RunEvidence::new(i).expect("n > 0 with None expectancy is allowed");
    assert_eq!(e.own_trades(), 5);
    assert_eq!(e.own_expectancy_r(), None);
    // n = 0 with no expectancy.
    let mut i = base();
    i.own_trades = 0;
    i.own_net_after_charges = Decimal::ZERO;
    i.own_expectancy_r = None;
    let e = RunEvidence::new(i).expect("n = 0 with None is consistent");
    assert_eq!(e.own_trades(), 0);
    assert_eq!(e.own_expectancy_r(), None);
}

#[test]
fn run_evidence_keeps_pooled_and_own_figures_in_one_value_ac1() {
    let e = RunEvidence::new(base()).unwrap();
    assert_eq!(e.run_id(), RunId::from(7));
    assert_eq!(e.pooled_trades(), 40);
    assert_eq!(e.pooled_profit_factor(), Some(dec("1.45")));
    assert_eq!(e.pooled_expectancy_r(), Some(dec("0.21")));
    assert!(e.walk_forward_pass());
    assert_eq!(e.cost_basis(), CostBasis::Approximate);
    assert_eq!(e.universe_size(), 12);
    assert_eq!(e.traded_instruments(), 9);
    assert_eq!(e.universe_basis(), UniverseBasis::CurrentMembers);
    assert_eq!(e.own_trades(), 5);
    let net: Decimal = e.own_net_after_charges();
    assert_eq!(net, dec("-1234.55"));
    assert_eq!(e.own_expectancy_r(), Some(dec("-0.30")));
}

#[test]
fn run_evidence_keeps_a_failed_walk_forward_and_point_in_time_ac1() {
    let mut i = base();
    i.walk_forward_pass = false;
    i.cost_basis = CostBasis::Dated;
    i.universe_basis = UniverseBasis::PointInTime;
    i.pooled_profit_factor = None;
    i.pooled_expectancy_r = None;
    let e = RunEvidence::new(i).unwrap();
    assert!(!e.walk_forward_pass());
    assert_eq!(e.cost_basis(), CostBasis::Dated);
    assert_eq!(e.universe_basis(), UniverseBasis::PointInTime);
    assert_eq!(e.pooled_profit_factor(), None);
    assert_eq!(e.pooled_expectancy_r(), None);
}

/// `new` is the only way in: no `Default` and no `Deserialize` to skip the count rules.
#[test]
fn run_evidence_cannot_be_built_around_new_ac1() {
    let prod = include_str!("../src/evidence.rs")
        .split("#[cfg(test)]")
        .next()
        .unwrap();
    for line in prod.lines().map(str::trim) {
        if line.starts_with("#[derive(") {
            assert!(!line.contains("Default"), "derived Default: {line}");
            assert!(!line.contains("Deserialize"), "derived Deserialize: {line}");
        }
    }
    assert!(!prod.contains("impl Default for"));
    assert!(
        !prod.contains("f64"),
        "evidence money and ratios are Decimal"
    );
}
