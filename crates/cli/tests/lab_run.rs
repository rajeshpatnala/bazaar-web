//! Strategy lab slice 0 acceptance tests: the all-strategies runner (AC-3, AC-5, AC-7, AC-13).
//!
//! Names assumed (not in the criteria), all in `bazaar_cli::lab`:
//! - `run_lab(&Assembly, symbol: &str, capital: Decimal) -> Result<LabReport, LabError>`;
//!   `LabReport` is the `LabRanking` of `lab_row.rs` (`ranked`, `low_evidence`, plus `all()`).
//! - `run_lab_with_hook(.., hook: &dyn LabHook)`: `LabHook::before_strategy(&self, id: &str) ->
//!   Result<(), BacktestError>` is called once per catalogue strategy just before it runs; the
//!   only test seam, a hook error is an engine error of that strategy.
//! - `LabError::Strategy { strategy: String, .. }` (display names the strategy).
//! - the catalogue is `bazaar_strategies::registry::factories()` (enabled or not).
//!
//! KNOWN WEAKNESS (see the shared list): `config/calendar.toml` covers 2026 only, so a six-year
//! history cannot be assembled here. The history below is the 2026 trading days, which is shorter
//! than one walk-forward fold: every strategy has no OOS trades. The tests still pin "one row per
//! catalogue strategy", the failure rule and the no-future-bar rule; they cannot show trades.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod backtest_support;

use std::sync::Mutex;

use backtest_support::*;
use bazaar_backtest::BacktestError;
use bazaar_cli::lab::{LabError, LabHook, run_lab, run_lab_with_hook};
use bazaar_strategies::registry::factories;
use chrono::NaiveDate;
use rust_decimal::Decimal;

fn catalogue() -> Vec<&'static str> {
    factories().iter().map(|f| f.id()).collect()
}

/// A wandering but deterministic close for day `i`.
fn row_for(i: usize, scale: usize) -> [String; 4] {
    let close = 100 + ((i * 7 + scale) % 23) as i64 - 11;
    [
        format!("{close}.00"),
        format!("{}.50", close + 1),
        format!("{}.00", close - 1),
        format!("{close}.20"),
    ]
}

fn world(last: NaiveDate) -> World {
    let mut w = World::with_config(temp_config());
    let days = trading_days(&w.cal, date(2026, 1, 1), last);
    let bars = days
        .iter()
        .enumerate()
        .map(|(i, day)| {
            let r = row_for(i, 0);
            let close = w
                .cal
                .close_time(
                    *day,
                    bazaar_core::segment::Segment::Equity,
                    bazaar_core::segment::InstrumentKind::CashNonFno,
                )
                .unwrap()
                .with_timezone(&chrono_tz::Asia::Kolkata);
            bazaar_core::candle::Candle::new(
                close,
                bazaar_core::candle::Interval::Day,
                [d(&r[0]), d(&r[1]), d(&r[2]), d(&r[3])],
                1000,
                true,
            )
            .unwrap()
        })
        .collect();
    w.candles.bars.insert("ABC".into(), bars);
    w.history.rows.insert(
        "ABC".into(),
        vec![snapshot("ABC", date(2026, 1, 1), "EQ", "0.05", 1)],
    );
    w
}

fn req(w: &World, to: NaiveDate) -> bazaar_cli::backtest::AssembleRequest {
    let _ = w;
    request_over(&["ABC"], date(2026, 1, 1), to)
}

const LAST: (i32, u32, u32) = (2026, 12, 18);

fn last() -> NaiveDate {
    date(LAST.0, LAST.1, LAST.2)
}

fn capital() -> Decimal {
    d("500000")
}

#[tokio::test]
async fn lab_ranks_every_catalogue_strategy() {
    let w = world(last());
    let a = w.ok(&req(&w, last())).await;
    let report = run_lab(&a, "ABC", capital()).unwrap();
    // Every catalogue strategy appears exactly once, although every one ships `enabled = false`.
    let mut got: Vec<String> = report.all().iter().map(|r| r.strategy_id.clone()).collect();
    got.sort();
    let mut want: Vec<String> = catalogue().iter().map(|s| (*s).to_owned()).collect();
    want.sort();
    assert_eq!(got, want);
    assert_eq!(want.len(), 3);
    // Run at the configured parameters: one trial each, and the params text is the config's own.
    for r in report.all() {
        assert_eq!(r.trials, 1, "{}", r.strategy_id);
        assert!(!r.params_text.is_empty(), "{}", r.strategy_id);
        // History shorter than one fold: nothing to rank, and said so (never Provisional).
        assert_eq!(r.trades, 0);
        assert_eq!(r.net_after_charges, Decimal::ZERO);
    }
    assert!(report.ranked.is_empty());
    assert_eq!(report.low_evidence.len(), 3);
    // Charges come from charges.toml's rates as of today and say so.
    assert!(
        report.all().iter().all(|r| r
            .warnings
            .iter()
            .any(|w| w.to_lowercase().contains("approximate"))),
        "{:?}",
        report.all()
    );
}

#[tokio::test]
async fn lab_runner_refuses_an_unknown_symbol() {
    let w = world(last());
    let a = w.ok(&req(&w, last())).await;
    assert!(run_lab(&a, "NOPE", capital()).is_err());
}

struct FailOn(&'static str, Mutex<Vec<String>>);

impl LabHook for FailOn {
    fn before_strategy(&self, id: &str) -> Result<(), BacktestError> {
        self.1.lock().unwrap().push(id.to_owned());
        if id == self.0 {
            Err(BacktestError::Invalid("injected engine error".into()))
        } else {
            Ok(())
        }
    }
}

#[tokio::test]
async fn lab_one_failed_strategy_fails_the_run() {
    let w = world(last());
    let a = w.ok(&req(&w, last())).await;
    // First, middle and last of the catalogue: where the failure sits must not matter.
    for id in catalogue() {
        let hook = FailOn(id, Mutex::new(Vec::new()));
        let err = run_lab_with_hook(&a, "ABC", capital(), &hook).unwrap_err();
        match &err {
            LabError::Strategy { strategy, .. } => assert_eq!(strategy, id),
            other => panic!("expected LabError::Strategy for {id}, got {other:?}"),
        }
        assert!(err.to_string().contains(id), "{err}");
        // No report came back (the Result is the Err) even though other strategies were fine.
        let _: LabError = err;
    }
    // The control: a hook that never fails gives the full report.
    let ok = FailOn("none", Mutex::new(Vec::new()));
    let report = run_lab_with_hook(&a, "ABC", capital(), &ok).unwrap();
    assert_eq!(report.all().len(), 3);
    assert_eq!(ok.1.lock().unwrap().len(), 3, "each strategy is asked once");
}

#[tokio::test]
async fn lookahead_lab_ignores_future_bars() {
    // The run ends on 2026-12-18. Bars after it exist in the store (the fake ignores the asked
    // range), first calm, then violent: the rows must not move.
    let clean = world(last());
    let base = {
        let a = clean.ok(&req(&clean, last())).await;
        run_lab(&a, "ABC", capital()).unwrap()
    };
    for shape in [
        ["100.00", "100.50", "99.50", "100.20"],
        ["300.00", "400.00", "10.00", "20.00"],
    ] {
        let mut w = world(last());
        w.candles.ignore_range = true;
        w.history.ignore_range = true;
        let days = trading_days(&w.cal, date(2026, 12, 21), date(2026, 12, 31));
        assert!(!days.is_empty());
        for day in days {
            let c = candle(&w.cal, day, shape, true);
            w.candles.bars.get_mut("ABC").unwrap().push(c);
        }
        let a = w.ok(&req(&w, last())).await;
        let got = run_lab(&a, "ABC", capital()).unwrap();
        assert_eq!(got, base, "a bar after `to` moved a row: {shape:?}");
    }
}

/// AC-13 and the slice's no-path guard: the library never touches orders, the gate, the scanner,
/// a store, the network, secrets or the environment, and never parses money through f64.
#[test]
fn lab_source_has_no_forbidden_path() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![root.join("lab.rs")];
    if let Ok(dir) = std::fs::read_dir(root.join("lab")) {
        files.extend(
            dir.map(|e| e.unwrap().path())
                .filter(|p| p.extension().is_some_and(|x| x == "rs")),
        );
    }
    assert!(files[0].exists(), "cli/src/lab.rs is missing");
    let forbidden = [
        "DecisionGate",
        "GatedIntent",
        "ApprovedOrder",
        "bazaar_execution",
        "bazaar_paper",
        "bazaar_scanner",
        "bazaar_store",
        "bazaar_broker",
        "reqwest",
        "hyper",
        "std::env",
        "env::var",
        "secret",
        "Secret",
        "f64",
        "f32",
        "from_f64",
        "to_f64",
        "std::fs::write",
        "File::create",
        "Utc::now",
        "Local::now",
        "SystemTime",
        "Instant::now",
    ];
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        // Doc and line comments may mention the words; code may not.
        let code: String = text
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for word in forbidden {
            assert!(!code.contains(word), "{} uses `{word}`", f.display());
        }
    }
}
