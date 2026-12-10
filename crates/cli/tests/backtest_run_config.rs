//! F9E slice 15a3: the run's limits, charges and backtest policy are read at assembly; a missing
//! or invalid file fails the assembly naming the file, before any run.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod backtest_support;
#[path = "backtest_support/run.rs"]
mod run_support;

use backtest_support::*;
use bazaar_cli::backtest::AssembleError;
use run_support::*;

#[tokio::test]
async fn assembly_without_a_valid_run_config_is_refused_naming_the_file() {
    for file in ["risk.toml", "charges.toml", "backtest.toml"] {
        let w = World::one();
        std::fs::remove_file(w.config.path().join(file)).unwrap();
        match w.refused(&request(&["ABC"])).await {
            AssembleError::Config(m) => assert!(m.starts_with(file), "{file}: {m}"),
            other => panic!("{file}: {other:?}"),
        }
    }
    // Present but invalid: the G16 cap missing is not a default.
    let w = World::one();
    edit(
        w.config.path(),
        "risk.toml",
        "max_notional_per_order_inr = \"25000\"    # G16, rupees; owner confirmed 2026-12-05 (Q61)\nmin_charges",
        "min_charges",
    );
    match w.refused(&request(&["ABC"])).await {
        AssembleError::Config(m) => assert!(m.starts_with("risk.toml"), "{m}"),
        other => panic!("{other:?}"),
    }
}

/// RISK-309-2: a zero or negative capital is refused, not a silent zero-trade run.
#[tokio::test]
async fn run_with_zero_or_negative_capital_is_refused_naming_capital() {
    let w = World::one();
    let a = w.ok(&request(&["ABC"])).await;
    for capital in ["0", "-1"] {
        let mut s = fire(&[1], &[]);
        let e = err(try_run(&a, "ABC", capital, &mut s));
        assert!(
            matches!(e, AssembleError::InvalidRequest { field: "capital" }),
            "{capital}: {e:?}"
        );
        assert!(s.seen.is_empty(), "{capital}: nothing ran");
    }
}
