//! Strategy lab slice 0 acceptance tests: the `[lab]` tables of `config/backtest.toml` (AC-1, AC-18).
//!
//! Names assumed (not in the criteria):
//! - file shape: `[lab]` (`source`, `verified_on`, `max_sets_per_strategy`) and one
//!   `[lab.grid.<strategy_id>]` table per catalogue strategy (`source`, `verified_on`, then
//!   `<param key> = ["15", "20"]`, values as strings like every money-like number in the file).
//! - `BacktestConfig::parse_str` refuses with `BacktestConfigError::Invalid { key, reason }`; for a
//!   lab refusal `key` names the strategy and the param key (`lab.<strategy_id>.<param key>`), or
//!   the strategy alone for the cap (`lab.<strategy_id>`). Each case below breaks exactly ONE rule
//!   (the other rules hold), so the refusal's key plus the case tell the rules apart.
//! - accessors `cfg.lab.max_sets_per_strategy: u32` and `cfg.lab.grid(id) -> Option<&LabGrid>`,
//!   `LabGrid::values(key) -> Option<&[Decimal]>`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::str::FromStr;

use bazaar_backtest::{BacktestConfig, BacktestConfigError};
use rust_decimal::Decimal;

/// The repo's `backtest.toml` without any `[lab...]` table (the developer adds the real one).
fn base() -> String {
    let text = include_str!("../../../config/backtest.toml");
    let mut kept = String::new();
    for line in text.lines() {
        if line.trim_start().starts_with("[lab") {
            break;
        }
        kept.push_str(line);
        kept.push('\n');
    }
    kept
}

const SOURCE: &str = "source = \"owner policy: D6 grid, strategist 2026-12-12\"\n";
const VERIFIED: &str = "verified_on = \"2026-12-12\"\n";

/// A lab with the given cap and per-strategy grid bodies; every table carries source and date.
fn lab_with(head: &str, tables: [&str; 3]) -> String {
    format!(
        "[lab]\n{head}\n\
         [lab.grid.donchian_breakout]\n{SOURCE}{VERIFIED}{}\n\
         [lab.grid.trend_pullback]\n{SOURCE}{VERIFIED}{}\n\
         [lab.grid.bollinger_reversion]\n{SOURCE}{VERIFIED}{}\n",
        tables[0], tables[1], tables[2]
    )
}

fn lab(cap: u32, donchian: &str, pullback: &str, bollinger: &str) -> String {
    lab_with(
        &format!("{SOURCE}{VERIFIED}max_sets_per_strategy = {cap}"),
        [donchian, pullback, bollinger],
    )
}

// D6 values, all inside the spec ranges.
const D_OK: &str =
    "entry_n = [\"15\", \"20\", \"25\"]\nstop_atr_mult = [\"2.0\", \"2.5\", \"3.0\"]";
const P_OK: &str =
    "ema_pullback = [\"15\", \"20\", \"30\"]\ntarget_r = [\"1.5\", \"2.0\", \"2.5\"]";
const B_OK: &str = "bb_k = [\"1.8\", \"2.0\", \"2.2\"]\nmax_hold_bars = [\"5\", \"8\", \"12\"]";
const D_ONE: &str = "entry_n = [\"20\"]\nstop_atr_mult = [\"2.5\"]";
const P_ONE: &str = "ema_pullback = [\"20\"]\ntarget_r = [\"2.0\"]";
const B_ONE: &str = "bb_k = [\"2.0\"]\nmax_hold_bars = [\"8\"]";

fn parse(lab_text: &str) -> Result<BacktestConfig, BacktestConfigError> {
    BacktestConfig::parse_str(&format!("{}\n{lab_text}", base()))
}

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

/// The refusal's `key`; panics when the file loaded or the refusal is another variant.
fn refused_key(r: Result<BacktestConfig, BacktestConfigError>) -> String {
    match r {
        Err(BacktestConfigError::Invalid { key, .. }) => key,
        other => panic!("expected BacktestConfigError::Invalid, got {other:?}"),
    }
}

fn assert_names(got: &str, strategy: &str, key: &str) {
    assert!(got.contains(strategy) && got.contains(key), "{got}");
}

#[test]
fn lab_grid_loads_the_d6_values() {
    let cfg = parse(&lab(9, D_OK, P_OK, B_OK)).unwrap();
    assert_eq!(cfg.lab.max_sets_per_strategy, 9);
    let g = cfg.lab.grid("donchian_breakout").unwrap();
    assert_eq!(
        g.values("entry_n").unwrap(),
        [d("15"), d("20"), d("25")].as_slice()
    );
    assert_eq!(g.values("stop_atr_mult").unwrap().len(), 3);
    assert!(cfg.lab.grid("trend_pullback").is_some());
    assert!(cfg.lab.grid("bollinger_reversion").is_some());
}

#[test]
fn lab_grid_refuses_out_of_range_value() {
    // Spec ranges: entry_n 15-30, stop_atr_mult 2.0-3.0 (donchian); one case per bound and key.
    let cases = [
        (
            "entry_n = [\"14\", \"20\"]\nstop_atr_mult = [\"2.5\"]",
            "entry_n",
        ),
        (
            "entry_n = [\"20\", \"31\"]\nstop_atr_mult = [\"2.5\"]",
            "entry_n",
        ),
        (
            "entry_n = [\"20\"]\nstop_atr_mult = [\"1.9\", \"2.5\"]",
            "stop_atr_mult",
        ),
        (
            "entry_n = [\"20\"]\nstop_atr_mult = [\"2.5\", \"3.1\"]",
            "stop_atr_mult",
        ),
    ];
    for (donchian, key) in cases {
        // Products are at most 2, far under the cap of 9: only the range rule can refuse.
        assert_names(
            &refused_key(parse(&lab(9, donchian, P_OK, B_OK))),
            "donchian_breakout",
            key,
        );
    }
    // The bounds themselves are inside the range: both ends load.
    let edge = "entry_n = [\"15\", \"30\"]\nstop_atr_mult = [\"2.0\", \"3.0\"]";
    parse(&lab(9, edge, P_OK, B_OK)).unwrap();
    // The same rule on the other two strategies (bb_k 1.8-2.5, ema_pullback 10-30).
    let got = refused_key(parse(&lab(
        9,
        D_OK,
        P_OK,
        "bb_k = [\"2.6\"]\nmax_hold_bars = [\"8\"]",
    )));
    assert_names(&got, "bollinger_reversion", "bb_k");
    let got = refused_key(parse(&lab(
        9,
        D_OK,
        "ema_pullback = [\"9\"]\ntarget_r = [\"2.0\"]",
        B_OK,
    )));
    assert_names(&got, "trend_pullback", "ema_pullback");
}

#[test]
fn lab_grid_refuses_unknown_key() {
    // atr_period is a real strategy key but D6 says never in the grid; a typo is unknown too.
    for bad in ["atr_period", "entry_nn"] {
        let donchian = format!("entry_n = [\"20\"]\n{bad} = [\"14\"]");
        assert_names(
            &refused_key(parse(&lab(9, &donchian, P_OK, B_OK))),
            "donchian_breakout",
            bad,
        );
    }
}

#[test]
fn lab_grid_refuses_duplicate_value() {
    // A repeated value, including the same number written two ways (1 vs 1.0 as Decimal).
    let cases = [
        (
            "entry_n = [\"20\", \"20\"]\nstop_atr_mult = [\"2.5\"]",
            "entry_n",
        ),
        (
            "entry_n = [\"15\", \"20\", \"15.0\"]\nstop_atr_mult = [\"2.5\"]",
            "entry_n",
        ),
        (
            "entry_n = [\"20\"]\nstop_atr_mult = [\"2.5\", \"3.0\", \"2.50\"]",
            "stop_atr_mult",
        ),
    ];
    for (donchian, key) in cases {
        assert_names(
            &refused_key(parse(&lab(9, donchian, P_OK, B_OK))),
            "donchian_breakout",
            key,
        );
    }
    // On a later strategy and a later key it names that strategy and key.
    let got = refused_key(parse(&lab(
        9,
        D_OK,
        P_OK,
        "bb_k = [\"2.0\"]\nmax_hold_bars = [\"8\", \"8\"]",
    )));
    assert_names(&got, "bollinger_reversion", "max_hold_bars");
    // Distinct values that only look alike are fine.
    parse(&lab(
        9,
        "entry_n = [\"20\", \"21\"]\nstop_atr_mult = [\"2.5\"]",
        P_OK,
        B_OK,
    ))
    .unwrap();
}

#[test]
fn lab_grid_refuses_zero_or_four_values_per_key() {
    let zero = "entry_n = []\nstop_atr_mult = [\"2.5\"]";
    assert_names(
        &refused_key(parse(&lab(9, zero, P_OK, B_OK))),
        "donchian_breakout",
        "entry_n",
    );
    // Four distinct in-range values, product 4 under the cap of 9: one more than 1-3 allows.
    let four = "entry_n = [\"15\", \"20\", \"25\", \"30\"]\nstop_atr_mult = [\"2.5\"]";
    assert_names(
        &refused_key(parse(&lab(9, four, P_OK, B_OK))),
        "donchian_breakout",
        "entry_n",
    );
    // One and three are accepted.
    parse(&lab(
        9,
        "entry_n = [\"20\"]\nstop_atr_mult = [\"2.0\", \"2.5\", \"3.0\"]",
        P_OK,
        B_OK,
    ))
    .unwrap();
}

#[test]
fn lab_grid_refuses_product_over_cap() {
    // 2 x 3 = 6 sets; every value in range and distinct, so only the cap can refuse it.
    let six = "entry_n = [\"15\", \"20\"]\nstop_atr_mult = [\"2.0\", \"2.5\", \"3.0\"]";
    let got = refused_key(parse(&lab(5, six, P_ONE, B_ONE)));
    assert!(got.contains("donchian_breakout"), "{got}");
    // Exactly the cap loads, cap + 1 sets is refused: the bound is inclusive, not off by one.
    parse(&lab(6, six, P_ONE, B_ONE)).unwrap();
    // The cap is per strategy and every strategy is checked, not only the first.
    let got = refused_key(parse(&lab(4, D_ONE, P_OK, B_ONE))); // trend_pullback has 9 sets
    assert!(got.contains("trend_pullback"), "{got}");
    let got = refused_key(parse(&lab(4, D_ONE, P_ONE, B_OK))); // bollinger_reversion has 9 sets
    assert!(got.contains("bollinger_reversion"), "{got}");
    // The smallest lab: product 1 under a cap of 1.
    parse(&lab(1, D_ONE, P_ONE, B_ONE)).unwrap();
}

#[test]
fn lab_grid_refuses_zero_cap() {
    let got = refused_key(parse(&lab(0, D_ONE, P_ONE, B_ONE)));
    assert!(
        got.contains("max_sets_per_strategy") || got.starts_with("lab"),
        "{got}"
    );
}

#[test]
fn lab_grid_refuses_missing_source_or_verified_on() {
    // [lab] and each of the three strategy tables must say where the numbers come from and when:
    // removing the line from any ONE table must refuse the file (one table is not enough).
    let full = lab(9, D_OK, P_OK, B_OK);
    assert!(parse(&full).is_ok());
    for needle in [SOURCE, VERIFIED] {
        let spots: Vec<usize> = full.match_indices(needle).map(|(i, _)| i).collect();
        assert_eq!(
            spots.len(),
            4,
            "[lab] and three strategy tables carry {needle}"
        );
        for i in spots {
            let mut cut = full.clone();
            cut.replace_range(i..i + needle.len(), "");
            assert!(parse(&cut).is_err(), "loaded without {needle} at byte {i}");
        }
    }
}

#[test]
fn lab_grid_one_bad_table_refuses_the_whole_file() {
    // One bad strategy among good ones: no partial grid comes back, the file does not load.
    let bad = "entry_n = [\"99\"]\nstop_atr_mult = [\"2.5\"]";
    assert!(parse(&lab(9, D_OK, P_OK, B_OK)).is_ok());
    assert!(
        parse(&lab(
            9,
            D_OK,
            P_OK,
            "bb_k = [\"2.0\"]\nmax_hold_bars = [\"99\"]"
        ))
        .is_err()
    );
    assert!(parse(&lab(9, bad, P_OK, B_OK)).is_err());
}

#[test]
fn lab_grid_values_are_decimal_exact() {
    // Beyond f64 precision: through a float these two would be the same number (and one would be
    // refused as a duplicate). 2.5 and 2.5000000000000000001 are both in range 2.0-3.0.
    let donchian = "entry_n = [\"20\"]\nstop_atr_mult = [\"2.5\", \"2.5000000000000000001\"]";
    let cfg = parse(&lab(9, donchian, P_OK, B_OK)).unwrap();
    let v = cfg
        .lab
        .grid("donchian_breakout")
        .unwrap()
        .values("stop_atr_mult")
        .unwrap();
    assert_eq!(v, [d("2.5"), d("2.5000000000000000001")].as_slice());
}
