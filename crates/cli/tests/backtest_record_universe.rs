//! F9E slice 14c/14d (cli side): the plain run record carries the stock list, one row per stock,
//! the skip counts, the distinct entry dates and the worst single-stock drawdown (AC-60, AC-61,
//! AC-88).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod backtest_support;
#[path = "backtest_support/run.rs"]
mod run_support;

use backtest_support::*;
use bazaar_backtest::EquityPoint;
use bazaar_backtest::engine::RunOutput;
use bazaar_backtest::ledger::max_drawdown;
use bazaar_backtest::provenance::hash_hex;
use bazaar_cli::backtest::{AssembleError, Assembly, UniverseSpec};
use bazaar_core::backtest_run::{BacktestRunRecord, UniverseSource};
use bazaar_core::config::{self, StrategiesConfig};
use bazaar_core::evidence::UniverseBasis;
use run_support::*;
use rust_decimal::Decimal;

const ID: &str = "donchian_breakout";

fn table(w: &World) -> toml::Table {
    let cfg: StrategiesConfig = config::load(w.config.path()).unwrap();
    cfg.strategy[ID].clone()
}

fn record(w: &World, a: &Assembly, runs: &[(String, RunOutput)]) -> BacktestRunRecord {
    a.plain_record(ID, 1, &table(w), d("500000"), runs, &w.clock)
        .unwrap()
}

fn one_run(a: &Assembly, s: &str, fire_at: &[usize], exit_at: &[usize]) -> (String, RunOutput) {
    (
        s.to_owned(),
        run_with(a, s, "500000", &mut fire(fire_at, exit_at)),
    )
}

async fn two() -> (World, Assembly, Vec<(String, RunOutput)>) {
    let mut w = World::one();
    w.add("XYZ");
    let a = w.ok(&request(&["ABC", "XYZ"])).await;
    let runs = vec![
        one_run(&a, "ABC", &[1, 8], &[4]),
        one_run(&a, "XYZ", &[2], &[6]),
    ];
    assert_eq!(runs[0].1.trades.len(), 2, "fixture");
    assert_eq!(runs[1].1.trades.len(), 1, "fixture");
    (w, a, runs)
}

fn token(a: &Assembly, s: &str) -> u64 {
    a.history(s).unwrap().token()
}

#[tokio::test]
async fn plain_record_holds_members_hash_and_one_row_per_stock() {
    let (w, a, runs) = two().await;
    let r = record(&w, &a, &runs);
    let mut tokens = vec![token(&a, "ABC"), token(&a, "XYZ")];
    tokens.sort_unstable();
    assert_eq!(r.universe_members(), tokens);
    let text = tokens
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    assert_eq!(r.universe_sha256(), hash_hex(text.as_bytes()));
    let rows = r.instrument_rows();
    assert_eq!(rows.iter().map(|x| x.token).collect::<Vec<_>>(), tokens);
    for (sym, out) in &runs {
        let row = rows.iter().find(|x| x.token == token(&a, sym)).unwrap();
        assert_eq!(usize::try_from(row.trades).unwrap(), out.trades.len());
        let net: Decimal = out.trades.iter().map(|t| t.net_pnl).sum();
        assert_eq!(row.net_after_charges, net);
        let r_sum: Decimal = out.trades.iter().filter_map(|t| t.r_multiple).sum();
        assert_eq!(row.sum_r, r_sum);
    }
    assert_eq!(r.pooled().trades, 3);
}

#[tokio::test]
async fn an_assembly_is_ad_hoc_until_it_is_told_otherwise() {
    let (w, mut a, runs) = two().await;
    let r = record(&w, &a, &runs);
    assert_eq!(r.universe_source(), &UniverseSource::AdHoc);
    assert_eq!(r.universe_basis(), UniverseBasis::CurrentMembers);
    assert_eq!(r.universe(), "ABC,XYZ");

    let spec = spec(&w, &["XYZ", "ABC"]).unwrap();
    a.set_universe(spec);
    let r = record(&w, &a, &runs);
    assert_eq!(
        r.universe_source(),
        &UniverseSource::ConfigNamed {
            name: "nifty50".into()
        }
    );
    // The basis is never the caller's to choose (RISK-396-1).
    assert_eq!(r.universe_basis(), UniverseBasis::CurrentMembers);
    assert_eq!(r.universe(), "nifty50");
}

/// The configured list `nifty50` of `symbols`, read back from the temp config's file.
fn spec(w: &World, symbols: &[&str]) -> Option<UniverseSpec> {
    named_spec(w.config.path(), "nifty50", symbols, "nifty50")
}

/// QUAN-396-10: the drawdown is measured from the capital the runs used, so a record asked for
/// another capital is refused (naming `capital`), not measured from the wrong figure.
#[tokio::test]
async fn plain_record_refuses_capital_other_than_the_runs() {
    let (w, a, runs) = two().await;
    assert_eq!(
        runs[0].1.capital,
        d("500000"),
        "the run carries its capital"
    );
    let r = a.plain_record(ID, 1, &table(&w), d("400000"), &runs, &w.clock);
    assert!(
        matches!(r, Err(AssembleError::InvalidRequest { field: "capital" })),
        "wrong rule refused: {r:?}"
    );
    record(&w, &a, &runs);
}

/// RISK-396-9: a spec is built from the config directory's own file; a name that file does not
/// hold, or a directory with no readable file, yields none.
#[tokio::test]
async fn a_spec_exists_only_for_a_list_in_the_loaded_file() {
    let w = World::one();
    assert!(named_spec(w.config.path(), "nifty50", &["ABC"], "not a list").is_none());
    assert!(UniverseSpec::load(std::path::Path::new("/nonexistent-config-dir"), "x").is_none());
}

#[tokio::test]
async fn config_named_universe_must_match_assembled_members() {
    let (w, mut a, runs) = two().await;
    // More than ran, fewer than ran, or other stocks: refused, naming `universe`.
    for symbols in [&["ABC", "XYZ", "QQQ"][..], &["ABC"], &["ABC", "QQQ"]] {
        a.set_universe(spec(&w, symbols).unwrap());
        let r = a.plain_record(ID, 1, &table(&w), d("500000"), &runs, &w.clock);
        assert!(
            matches!(r, Err(AssembleError::InvalidRequest { field: "universe" })),
            "{symbols:?}: wrong rule refused: {r:?}"
        );
    }
    a.set_universe(spec(&w, &["ABC", "XYZ"]).unwrap());
    record(&w, &a, &runs);
}

/// RISK-396-1: no code path can record a point-in-time basis: the CLI source never names it.
#[test]
fn no_assembly_records_point_in_time_basis() {
    fn scan(dir: &std::path::Path, hits: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                scan(&p, hits);
            } else if p.extension().is_some_and(|x| x == "rs")
                && std::fs::read_to_string(&p).unwrap().contains("PointInTime")
            {
                hits.push(p.display().to_string());
            }
        }
    }
    let mut hits = Vec::new();
    scan(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut hits,
    );
    assert!(hits.is_empty(), "PointInTime named in {hits:?}");
}

#[tokio::test]
async fn plain_record_keeps_order_cap_skips() {
    let (w, a, mut runs) = two().await;
    runs[0].1.skipped = 5;
    runs[0].1.order_cap_skips = 2;
    runs[1].1.skipped = 3;
    runs[1].1.order_cap_skips = 1;
    let p = record(&w, &a, &runs).pooled().clone();
    assert_eq!((p.skipped, p.order_cap_skips), (8, 3));
}

/// A real run: one lot is worth more than the configured per-order cap, so the engine itself
/// refuses each signal (G16) and the record carries its exact count.
#[tokio::test]
async fn plain_record_counts_a_real_order_cap_refusal() {
    let mut w = World::one();
    edit(
        w.config.path(),
        "risk.toml",
        "max_notional_per_order_inr = \"25000\"",
        "max_notional_per_order_inr = \"50\"",
    );
    w.add("XYZ");
    let a = w.ok(&request(&["ABC", "XYZ"])).await;
    let runs = vec![
        one_run(&a, "ABC", &[1, 8], &[4]),
        one_run(&a, "XYZ", &[2], &[6]),
    ];
    assert!(runs.iter().all(|(_, o)| o.trades.is_empty()), "fixture");
    assert_eq!(runs[0].1.order_cap_skips, 2);
    assert_eq!(runs[1].1.order_cap_skips, 1);
    let p = record(&w, &a, &runs).pooled().clone();
    assert_eq!((p.skipped, p.order_cap_skips, p.trades), (3, 3, 0));
}

#[tokio::test]
async fn plain_record_counts_distinct_entry_dates() {
    let (w, a, runs) = two().await;
    let r = record(&w, &a, &runs);
    let mut dates: Vec<_> = runs
        .iter()
        .flat_map(|(_, o)| o.trades.iter().map(|t| t.entry.leg.trade_date))
        .collect();
    dates.sort_unstable();
    dates.dedup();
    assert_eq!(
        usize::try_from(r.pooled().distinct_entry_dates).unwrap(),
        dates.len()
    );
    assert!(r.pooled().distinct_entry_dates >= 1);
}

#[tokio::test]
async fn worst_drawdown_names_the_stock_with_the_deepest_fall() {
    let (w, a, mut runs) = two().await;
    // Hand-written curves, capital 500000. ABC loses from its first bar: 500000 -> 450000 is a
    // fall of 50000 = 0.1 of the starting capital (a curve seeded from its own first point would
    // see only 10000). XYZ peaks at 520000 and falls to 480000: 40000 = 0.076923.
    let curve = |run: &mut (String, RunOutput), pts: &[&str]| {
        let time = run.1.equity[0].time;
        run.1.equity = pts
            .iter()
            .map(|p| EquityPoint { time, equity: d(p) })
            .collect();
    };
    curve(&mut runs[0], &["450000", "460000", "455000"]);
    curve(&mut runs[1], &["500000", "520000", "480000"]);
    let r = record(&w, &a, &runs);
    let worst = r.pooled().worst_drawdown.clone().unwrap();
    // The worst is one stock's, not a sum: 50000 and 0.1, not 90000 and 0.176923.
    assert_eq!(worst.token, token(&a, "ABC"));
    assert_eq!(worst.max_drawdown, d("50000"));
    assert_eq!(worst.max_drawdown_pct, d("0.1"));
    // And the other stock's figures differ, so the pick is real.
    let other = max_drawdown(d("500000"), &runs[1].1.equity).unwrap();
    assert_eq!((other.max_abs, other.max_pct), (d("40000"), d("0.076923")));
}

#[tokio::test]
async fn a_run_with_no_trades_has_no_worst_drawdown_and_empty_rows() {
    let w = World::one();
    let a = w.ok(&request(&["ABC"])).await;
    let runs = [one_run(&a, "ABC", &[], &[])];
    let r = record(&w, &a, &runs);
    assert!(r.pooled().worst_drawdown.is_none());
    assert_eq!(r.pooled().distinct_entry_dates, 0);
    assert_eq!(r.instrument_rows().len(), 1);
    assert_eq!(r.instrument_rows()[0].trades, 0);
}
