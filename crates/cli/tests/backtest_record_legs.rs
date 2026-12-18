//! F9E slice 15a4, developer tests: the pooled totals are checked against the legs, so a run
//! output whose trade net disagrees with its legs' charges builds no record.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod backtest_support;
#[path = "backtest_support/run.rs"]
mod run_support;

use backtest_support::*;
use bazaar_backtest::ChargeBreakdown;
use bazaar_backtest::engine::RunOutput;
use bazaar_cli::backtest::{AssembleError, Assembly};
use bazaar_core::backtest_run::BacktestRunRecord;
use bazaar_core::config::{self, StrategiesConfig};
use bazaar_core::segment::Segment;
use chrono::NaiveDate;
use run_support::*;
use rust_decimal::Decimal;

const ID: &str = "donchian_breakout";

async fn runs() -> (World, Assembly, Vec<(String, RunOutput)>) {
    let w = World::one();
    let a = w.ok(&request(&["ABC"])).await;
    let out = run_with(&a, "ABC", "500000", &mut fire(&[1, 8], &[4]));
    assert_eq!(out.trades.len(), 2, "fixture");
    (w, a, vec![("ABC".to_owned(), out)])
}

fn try_record(
    w: &World,
    a: &Assembly,
    runs: &[(String, RunOutput)],
) -> Result<BacktestRunRecord, AssembleError> {
    let cfg: StrategiesConfig = config::load(w.config.path()).unwrap();
    a.plain_record(ID, 1, &cfg.strategy[ID], d("500000"), runs, &w.clock)
}

fn refused_as_trades(got: &Result<BacktestRunRecord, AssembleError>) {
    assert!(
        matches!(got, Err(AssembleError::InvalidRequest { field: "trades" })),
        "{got:?}"
    );
}

#[tokio::test]
async fn a_trade_net_that_disagrees_with_its_legs_builds_no_record() {
    let (w, a, runs) = runs().await;
    assert!(try_record(&w, &a, &runs).is_ok(), "control");

    // The net is off by one paisa.
    let mut net = runs.clone();
    net[0].1.trades[1].net_pnl += Decimal::new(1, 2);
    refused_as_trades(&try_record(&w, &a, &net));

    // A leg's charge changed, the trade's net did not.
    let mut leg = runs.clone();
    leg[0].1.trades[0].exit.charges.stt += Decimal::ONE;
    refused_as_trades(&try_record(&w, &a, &leg));
}

/// RISK-338-1: legs this assembly did not price are refused, even when each trade's net agrees
/// with the charges it carries.
#[tokio::test]
async fn record_refuses_legs_not_priced_by_this_assembly() {
    let (w, a, runs) = runs().await;
    let refused = |mut bad: Vec<(String, RunOutput)>| {
        for t in &mut bad[0].1.trades {
            let charges = t.entry.charges.total().unwrap() + t.exit.charges.total().unwrap();
            t.net_pnl = t.gross_pnl - charges;
        }
        refused_as_trades(&try_record(&w, &a, &bad));
    };
    // Charged nothing (another charges.toml), net kept consistent.
    let mut zero = runs.clone();
    zero[0].1.trades[0].entry.charges = ChargeBreakdown::default();
    refused(zero);
    // One rupee less brokerage on the exit.
    let mut less = runs.clone();
    less[0].1.trades[1].exit.charges.brokerage -= Decimal::ONE;
    refused(less);
    // A leg dated after the assembled range.
    let mut late = runs.clone();
    late[0].1.trades[1].exit.leg.trade_date = NaiveDate::from_ymd_opt(2099, 1, 1).unwrap();
    refused(late);
    // A leg dated on a closed day inside the range.
    let first = runs[0].1.trades[0].entry.leg.trade_date;
    let last = runs[0].1.trades[1].exit.leg.trade_date;
    let closed = first
        .iter_days()
        .take_while(|d| *d <= last)
        .find(|d| !w.cal.is_trading_day(*d, Segment::Equity).unwrap())
        .expect("fixture: a closed day between the legs");
    let mut shut = runs.clone();
    shut[0].1.trades[0].exit.leg.trade_date = closed;
    refused(shut);
    // A leg of another symbol inside this symbol's run.
    let mut other = runs.clone();
    other[0].1.trades[0].exit.leg.symbol = "XYZ".into();
    refused(other);
}

/// CR-338-1: the record's universe is the symbols joined with `,`, so a symbol holding a comma is
/// refused before any record exists.
#[tokio::test]
async fn universe_symbol_with_a_comma_is_refused() {
    let w = World::one();
    let e = w.refused(&request(&["AB,C"])).await;
    assert!(
        matches!(e, AssembleError::InvalidRequest { field: "universe" }),
        "{e:?}"
    );
}

#[tokio::test]
async fn pooled_totals_overflowing_build_no_record() {
    let (w, a, runs) = runs().await;
    let mut big = runs.clone();
    for t in &mut big[0].1.trades {
        let charges = t.entry.charges.total().unwrap() + t.exit.charges.total().unwrap();
        t.gross_pnl = Decimal::MAX;
        t.net_pnl = Decimal::MAX - charges;
    }
    refused_as_trades(&try_record(&w, &a, &big));
}

/// SEC-338-1: a FIFO in place of a hashed config file is refused naming the file; opening it would
/// block until a writer appears, so the assembly runs on its own thread with a deadline.
#[test]
fn config_fifo_is_refused_not_hung() {
    for file in ["risk.toml", "charges.toml", "backtest.toml"] {
        let w = World::one();
        let path = w.config.path().join(file);
        std::fs::remove_file(&path).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap();
        assert!(made.success(), "mkfifo");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let e = rt.block_on(w.refused(&request(&["ABC"])));
            let _ = tx.send(e.to_string());
        });
        let got = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap_or_else(|_| panic!("{file}: assemble hung on a FIFO"));
        assert_eq!(
            got,
            format!("config: {file}: cannot read file (invalid input parameter)"),
            "{file}"
        );
    }
}

/// The config bytes are read once, capped, and must be a regular file; the refusal names the file.
#[tokio::test]
async fn config_files_are_read_once_from_regular_files_within_the_cap() {
    for file in ["charges.toml", "backtest.toml"] {
        let w = World::one();
        let path = w.config.path().join(file);
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        let e = w.refused(&request(&["ABC"])).await;
        assert!(
            matches!(&e, AssembleError::Config(m) if m.starts_with(file)),
            "{file}: {e:?}"
        );

        let w = World::one();
        let path = w.config.path().join(file);
        let mut text = std::fs::read_to_string(&path).unwrap();
        let cap = usize::try_from(config::MAX_CONFIG_BYTES).unwrap();
        text.push_str(&"#".repeat(cap));
        std::fs::write(&path, text).unwrap();
        let e = w.refused(&request(&["ABC"])).await;
        let want = format!("{file}: file: larger than the size cap");
        assert!(
            matches!(&e, AssembleError::Config(m) if *m == want),
            "{file}: {e:?}"
        );
    }
}
