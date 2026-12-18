//! F9E slice 14c/14d (cli side): the plain run record carries the stock list, one row per stock,
//! the skip counts, the distinct entry dates and the worst single-stock drawdown (AC-60, AC-61,
//! AC-88).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod backtest_support;
#[path = "backtest_support/run.rs"]
mod run_support;

use backtest_support::*;
use bazaar_backtest::engine::RunOutput;
use bazaar_backtest::ledger::max_drawdown;
use bazaar_backtest::provenance::hash_hex;
use bazaar_cli::backtest::Assembly;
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
    a.plain_record(ID, 1, &table(w), runs, &w.clock).unwrap()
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

    a.set_universe(
        UniverseSource::ConfigNamed {
            name: "nifty50".into(),
        },
        UniverseBasis::PointInTime,
    );
    let r = record(&w, &a, &runs);
    assert_eq!(
        r.universe_source(),
        &UniverseSource::ConfigNamed {
            name: "nifty50".into()
        }
    );
    assert_eq!(r.universe_basis(), UniverseBasis::PointInTime);
    assert_eq!(r.universe(), "nifty50");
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
    let (w, a, runs) = two().await;
    let r = record(&w, &a, &runs);
    let worst = r.pooled().worst_drawdown.clone().unwrap();
    let per_stock: Vec<(u64, Decimal)> = runs
        .iter()
        .map(|(s, o)| {
            let start = o.equity.first().unwrap().equity;
            (
                token(&a, s),
                max_drawdown(start, &o.equity).unwrap().max_pct,
            )
        })
        .collect();
    let max = per_stock.iter().map(|x| x.1).max().unwrap();
    assert_eq!(worst.max_drawdown_pct, max);
    assert!(per_stock.iter().any(|x| x.0 == worst.token && x.1 == max));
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
