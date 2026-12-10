//! LIVE slice 0a, AC-01: `UniverseBasis` and `RunEvidence`.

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

/// No own trades on this stock, so no own expectancy and no own net.
fn no_own() -> RunEvidenceInput {
    RunEvidenceInput {
        own_trades: 0,
        own_net_after_charges: Decimal::ZERO,
        own_expectancy_r: None,
        ..base()
    }
}

/// A run that never traded: no pooled trades, so no pooled or own figures.
fn never_traded() -> RunEvidenceInput {
    RunEvidenceInput {
        pooled_trades: 0,
        pooled_profit_factor: None,
        pooled_expectancy_r: None,
        walk_forward_pass: false,
        traded_instruments: 0,
        ..no_own()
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

/// One case per rule, in the order `new` checks them. Each breaks no earlier rule.
#[test]
fn run_evidence_refuses_inconsistent_counts_ac1() {
    use RunEvidenceError as E;
    // (1) K = 0.
    let mut i = never_traded();
    i.universe_size = 0;
    refused(i, E::UniverseEmpty, "universe_size");

    // (2) M > K, by one.
    let mut i = base();
    i.traded_instruments = 13;
    refused(i, E::TradedAboveUniverse, "traded_instruments");

    // (3) M > N, by one.
    let mut i = no_own();
    i.pooled_trades = 8;
    refused(i, E::TradedAbovePooled, "traded_instruments");

    // (4) Own trades while no stock traded; with N 40 this also breaks (5), and (4) wins.
    for own in [1, 5] {
        let mut i = base();
        i.traded_instruments = 0;
        i.own_trades = own;
        refused(i, E::OwnTradesWithoutTradedStocks, "own_trades");
    }

    // (5) Pooled trades while no stock traded.
    let mut i = no_own();
    i.traded_instruments = 0;
    refused(i, E::PooledTradesWithoutTradedStocks, "traded_instruments");

    // (6) A pooled figure with no pooled trades.
    let mut i = never_traded();
    i.walk_forward_pass = true;
    refused(i, E::PooledFiguresWithoutTrades, "pooled_trades");

    // (7) A profit factor below 0; 0 itself is a run with no winning trade.
    let mut i = base();
    i.pooled_profit_factor = Some(dec("-0.01"));
    refused(i, E::NegativeProfitFactor, "pooled_profit_factor");
    let mut i = base();
    i.pooled_profit_factor = Some(Decimal::ZERO);
    assert!(RunEvidence::new(i).is_ok(), "PF 0 is consistent");

    // (8) The other 8 traded stocks hold at least one of the 40 trades each.
    let mut i = base();
    i.own_trades = 33;
    refused(i, E::OwnTradesAbovePooled, "own_trades");

    // (9) An expectancy with no own trades, even a zero one.
    for value in ["-0.30", "0", "0.50"] {
        let mut i = no_own();
        i.own_expectancy_r = Some(dec(value));
        refused(i, E::OwnExpectancyWithoutTrades, "own_expectancy_r");
    }
    // (9) is checked before (10).
    let mut i = base();
    i.own_trades = 0;
    refused(i, E::OwnExpectancyWithoutTrades, "own_expectancy_r");

    // (10) A rupee figure with no own trades.
    let mut i = no_own();
    i.own_net_after_charges = dec("-1234.55");
    refused(i, E::OwnNetWithoutTrades, "own_net_after_charges");

    // (11) This member did not trade, so not all K did; K - 1 can.
    let mut i = no_own();
    i.traded_instruments = 12;
    refused(i, E::UntradedMemberButAllTraded, "traded_instruments");
    let mut i = no_own();
    i.traded_instruments = 11;
    assert!(RunEvidence::new(i).is_ok(), "M == K - 1 is consistent");
}

#[test]
fn run_evidence_refuses_pooled_trades_with_no_traded_stock() {
    let mut i = no_own();
    i.traded_instruments = 0;
    assert_eq!(i.pooled_trades, 40);
    refused(
        i,
        RunEvidenceError::PooledTradesWithoutTradedStocks,
        "traded_instruments",
    );
}

#[test]
fn run_evidence_refuses_pooled_figures_without_pooled_trades() {
    assert!(RunEvidence::new(never_traded()).is_ok());
    let with = |set: fn(&mut RunEvidenceInput)| {
        let mut i = never_traded();
        set(&mut i);
        refused(
            i,
            RunEvidenceError::PooledFiguresWithoutTrades,
            "pooled_trades",
        );
    };
    with(|i| i.pooled_profit_factor = Some(dec("1.45")));
    with(|i| i.pooled_profit_factor = Some(Decimal::ZERO));
    with(|i| i.pooled_expectancy_r = Some(dec("0.21")));
    with(|i| i.pooled_expectancy_r = Some(Decimal::ZERO));
    with(|i| i.walk_forward_pass = true);
}

#[test]
fn run_evidence_refuses_own_trades_above_pooled_less_other_stocks() {
    let input = |pooled_trades, traded_instruments, own_trades| RunEvidenceInput {
        pooled_trades,
        traded_instruments,
        own_trades,
        ..base()
    };
    // (N, M, n): the most this stock can hold is N - (M - 1).
    for (n_pooled, m, own) in [(40, 9, 32), (40, 1, 40), (u32::MAX, 2, u32::MAX - 1)] {
        assert!(
            RunEvidence::new(input(n_pooled, m, own)).is_ok(),
            "N {n_pooled}, M {m}, n {own} is consistent"
        );
    }
    // u32::MAX with M 2 must refuse without wrapping or saturating into an accept.
    for (n_pooled, m, own) in [
        (40, 9, 33),
        (40, 9, 40),
        (40, 2, 40),
        (40, 1, 41),
        (u32::MAX, 2, u32::MAX),
    ] {
        refused(
            input(n_pooled, m, own),
            RunEvidenceError::OwnTradesAbovePooled,
            "own_trades",
        );
    }
}

#[test]
fn run_evidence_refuses_own_net_without_own_trades() {
    for net in ["-1234.55", "1234.55", "0.01"] {
        let mut i = no_own();
        i.own_net_after_charges = dec(net);
        refused(
            i,
            RunEvidenceError::OwnNetWithoutTrades,
            "own_net_after_charges",
        );
    }
}

#[test]
fn run_evidence_accepts_the_edges_ac1() {
    // M == K, when this stock is one of those that traded.
    let mut i = base();
    i.traded_instruments = 12;
    assert!(RunEvidence::new(i).is_ok(), "M == K is consistent");
    // M == pooled trades (one trade on each traded stock, this one included).
    let mut i = base();
    i.pooled_trades = 9;
    i.own_trades = 1;
    assert!(RunEvidence::new(i).is_ok(), "M == N is consistent");
    // M = 0 with n = 0: a run that never traded.
    assert!(
        RunEvidence::new(never_traded()).is_ok(),
        "M = 0 with n = 0 is consistent"
    );
    // n > 0 with no expectancy: every trade may lack an R figure.
    let mut i = base();
    i.own_expectancy_r = None;
    let e = RunEvidence::new(i).expect("n > 0 with None expectancy is allowed");
    assert_eq!(e.own_trades(), 5);
    assert_eq!(e.own_expectancy_r(), None);
    // n = 0 with no expectancy and no net.
    let e = RunEvidence::new(no_own()).expect("n = 0 with None is consistent");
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
