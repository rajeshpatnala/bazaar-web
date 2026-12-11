//! Strategy lab slice 0 acceptance tests: the all-strategies runner (AC-3, AC-5, AC-7, AC-13, AC-19).
//!
//! Names assumed (not in the criteria), all in `bazaar_cli::lab`:
//! - `run_lab(&Assembly, symbol: &str, capital: Decimal) -> Result<LabReport, LabError>`;
//!   `LabReport` is the `LabRanking` of `lab_row.rs` (`ranked`, `low_evidence`, plus `all()`).
//!   A `LabRow` keeps the public fields of `LabRowParts` (`trade_nets`, `trade_rs`, `capital`,
//!   `folds_total`, `folds_non_thin`, `label`, ...), so a test can work the figures from the trades.
//! - `run_lab_with_hook(.., hook: &dyn LabHook)`: `LabHook::before_strategy(&self, id: &str) ->
//!   Result<(), BacktestError>` is called once per catalogue strategy just before it runs; the
//!   only test seam, a hook error is an engine error of that strategy.
//! - `LabError::Strategy { strategy: String, .. }` (display names the strategy).
//! - the catalogue is `bazaar_strategies::registry::factories()` (enabled or not).
//! - the runner reads `calendar.toml` from the config folder of the `Assembly` (AC-19).
//!
//! AC-19: `config/calendar.toml` ships 2026 only. The multi-year history below copies the shipped
//! config into a temp folder and widens `covered_years` and `effective_from` (TEST ONLY; same
//! pattern as `multi_year_config` in the walk-forward tests). The shipped file is never touched.
//!
//! Fixture: `ABC`, 2021-01-04 to 2026-03-30 (four walk-forward folds, so at least 2 OOS folds), a
//! sawtooth uptrend (40 days of +0.5%, then 8 days of -2%) with a volume burst every third day, so
//! the breakout strategy has real entries and exits. The figures a row shows are worked out below
//! from that row's own per-trade nets and R multiples, never typed in as dummies. Which strategies
//! trade is not hard-coded (the catalogue is the runner's business), but at least one must. If the
//! fixture yields no trade once the runner exists, tell the tester: the series is to be tuned, the
//! assertion stays.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod backtest_support;

use std::sync::Mutex;

use backtest_support::*;
use bazaar_backtest::BacktestError;
use bazaar_cli::lab::{LabError, LabHook, LabLabel, LabRow, run_lab, run_lab_with_hook};
use bazaar_core::candle::{Candle, Interval};
use bazaar_strategies::registry::factories;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use tempfile::TempDir;

fn catalogue() -> Vec<&'static str> {
    factories().iter().map(|f| f.id()).collect()
}

/// Test-only calendar (AC-19): 2021..=2027 covered, on a temp copy of the shipped config.
fn multi_year_config() -> TempDir {
    let dir = temp_config();
    edit(
        dir.path(),
        "calendar.toml",
        "covered_years = [2026]",
        "covered_years = [2021, 2022, 2023, 2024, 2025, 2026, 2027]",
    );
    edit(
        dir.path(),
        "calendar.toml",
        "effective_from = \"2026-01-01\"",
        "effective_from = \"2021-01-01\"",
    );
    dir
}

const A: NaiveDate = NaiveDate::from_ymd_opt(2021, 1, 4).unwrap();
const B: NaiveDate = NaiveDate::from_ymd_opt(2026, 3, 30).unwrap();

fn tick(x: Decimal) -> Decimal {
    let t = d("0.05");
    (x / t).round() * t
}

/// Sawtooth uptrend with a volume burst every third day, one bar per day in `days`.
fn sawtooth(w: &World, days: &[NaiveDate]) -> Vec<Candle> {
    let mut prev = d("100.00");
    days.iter()
        .enumerate()
        .map(|(i, day)| {
            let f = if i % 48 < 40 { d("1.005") } else { d("0.98") };
            let close = tick(prev * f);
            let (hi, lo) = if close >= prev {
                (close, prev)
            } else {
                (prev, close)
            };
            let (high, low) = (tick(hi * d("1.003")), tick(lo * d("0.997")));
            let vol = if i % 3 == 0 { 2500 } else { 1000 };
            let at = candle(&w.cal, *day, FLAT, true).close_time();
            let c = Candle::new(at, Interval::Day, [prev, high, low, close], vol, true).unwrap();
            prev = close;
            c
        })
        .collect()
}

fn history_world() -> World {
    let mut w = World::with_config(multi_year_config());
    let days = trading_days(&w.cal, A, B);
    let bars = sawtooth(&w, &days);
    w.candles.bars.insert("ABC".into(), bars);
    w.history
        .rows
        .insert("ABC".into(), vec![snapshot("ABC", A, "EQ", "0.05", 1)]);
    w
}

fn capital() -> Decimal {
    d("500000")
}

/// The figures a row must show, worked from its trades (independent of the runner).
struct Worked {
    net: Decimal,
    pf: Option<Decimal>,
    exp: Option<Decimal>,
    dd: Decimal,
}

fn worked(nets: &[Decimal], rs: &[Decimal]) -> Worked {
    let wins: Decimal = nets.iter().filter(|n| **n > Decimal::ZERO).sum();
    let losses: Decimal = -nets.iter().filter(|n| **n < Decimal::ZERO).sum::<Decimal>();
    let (mut eq, mut peak, mut dd) = (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
    for n in nets {
        eq += *n;
        peak = peak.max(eq);
        dd = dd.max(peak - eq);
    }
    Worked {
        net: nets.iter().sum(),
        pf: (losses > Decimal::ZERO).then(|| wins / losses),
        exp: (!rs.is_empty()).then(|| rs.iter().sum::<Decimal>() / Decimal::from(rs.len())),
        dd,
    }
}

fn check_row(r: &LabRow) {
    let w = worked(&r.trade_nets, &r.trade_rs);
    let id = &r.strategy_id;
    assert_eq!(
        usize::try_from(r.trades).unwrap(),
        r.trade_nets.len(),
        "{id}"
    );
    assert_eq!(r.net_after_charges, w.net, "{id}");
    assert_eq!(r.profit_factor, w.pf, "{id}");
    assert_eq!(r.expectancy_r, w.exp, "{id}");
    assert_eq!(r.max_drawdown_rs, w.dd, "{id}");
    assert_eq!(
        r.max_drawdown_pct,
        w.dd / capital() * Decimal::ONE_HUNDRED,
        "{id}"
    );
}

#[test]
fn shipped_calendar_stays_2026_only() {
    let shipped = std::fs::read_to_string(repo_config().join("calendar.toml")).unwrap();
    assert!(shipped.contains("covered_years = [2026]"));
    let cfg = multi_year_config();
    let widened = std::fs::read_to_string(cfg.path().join("calendar.toml")).unwrap();
    assert!(widened.contains("2021, 2022"));
}

#[tokio::test]
async fn lab_ranks_every_catalogue_strategy() {
    let w = history_world();
    let a = w.ok(&request_over(&["ABC"], A, B)).await;
    let report = run_lab(&a, "ABC", capital()).unwrap();
    // Every catalogue strategy appears exactly once, although every one ships `enabled = false`.
    let mut got: Vec<String> = report.all().iter().map(|r| r.strategy_id.clone()).collect();
    got.sort();
    let mut want: Vec<String> = catalogue().iter().map(|s| (*s).to_owned()).collect();
    want.sort();
    assert_eq!(got, want);
    assert_eq!(want.len(), 3);
    for r in report.all() {
        // Run at the configured parameters: one trial each, and the params text is the config's own.
        assert_eq!(r.trials, 1, "{}", r.strategy_id);
        assert!(!r.params_text.is_empty(), "{}", r.strategy_id);
        // At least 2 OOS folds were run (the fixture has four).
        assert!(
            r.folds_total >= 2,
            "{}: {} folds",
            r.strategy_id,
            r.folds_total
        );
        // Every figure agrees with the row's own trades, worked here.
        check_row(r);
        // Charges come from charges.toml's rates as of today and say so.
        assert!(
            r.warnings
                .iter()
                .any(|w| w.to_lowercase().contains("approximate")),
            "{}: {:?}",
            r.strategy_id,
            r.warnings
        );
    }
    // The point of the history: a real strategy traded, so the figures above were not all zeros.
    let trading: Vec<&LabRow> = report.all().into_iter().filter(|r| r.trades > 0).collect();
    assert!(
        !trading.is_empty(),
        "no strategy traded: {:?}",
        report.all()
    );
    assert!(trading.iter().any(|r| r.net_after_charges != Decimal::ZERO));
    // A row with no trades can never be ranked; a ranked row is never Low evidence.
    for r in &report.low_evidence {
        assert_eq!(r.label, LabLabel::LowEvidence, "{}", r.strategy_id);
    }
    for r in &report.ranked {
        assert_ne!(r.label, LabLabel::LowEvidence, "{}", r.strategy_id);
        assert!(r.trades > 0, "{}", r.strategy_id);
    }
    for r in report.all().iter().filter(|r| r.trades == 0) {
        assert_eq!(r.label, LabLabel::LowEvidence, "{}", r.strategy_id);
        assert_eq!(r.net_after_charges, Decimal::ZERO);
    }
    // Ranked rows run best profit factor first (a row without a loss counts as best).
    let pf: Vec<Option<Decimal>> = report.ranked.iter().map(|r| r.profit_factor).collect();
    assert!(
        pf.windows(2).all(|p| match (p[0], p[1]) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(x), Some(y)) => x >= y,
        }),
        "{pf:?}"
    );
}

#[tokio::test]
async fn lab_short_history_gives_zero_trade_low_evidence_rows_not_an_error() {
    // The shipped 2026-only calendar: 2026 is shorter than one fold (24m IS + 6m OOS).
    let mut w = World::with_config(temp_config());
    let (x, y) = (date(2026, 1, 1), date(2026, 12, 18));
    let days = trading_days(&w.cal, x, y);
    let bars = sawtooth(&w, &days);
    w.candles.bars.insert("ABC".into(), bars);
    w.history
        .rows
        .insert("ABC".into(), vec![snapshot("ABC", x, "EQ", "0.05", 1)]);
    let a = w.ok(&request_over(&["ABC"], x, y)).await;
    let report = run_lab(&a, "ABC", capital()).unwrap();
    assert_eq!(report.all().len(), 3);
    assert!(report.ranked.is_empty());
    assert_eq!(report.low_evidence.len(), 3);
    for r in report.all() {
        assert_eq!(r.trades, 0);
        assert_eq!(r.net_after_charges, Decimal::ZERO);
        assert_eq!(r.label, LabLabel::LowEvidence);
    }
}

#[tokio::test]
async fn lab_runner_refuses_an_unknown_symbol() {
    let w = history_world();
    let a = w.ok(&request_over(&["ABC"], A, B)).await;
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
    let w = history_world();
    let a = w.ok(&request_over(&["ABC"], A, B)).await;
    // First, middle and last of the catalogue: where the failure sits must not matter.
    for id in catalogue() {
        let hook = FailOn(id, Mutex::new(Vec::new()));
        let err = run_lab_with_hook(&a, "ABC", capital(), &hook).unwrap_err();
        match &err {
            LabError::Strategy { strategy, .. } => assert_eq!(strategy, id),
            other => panic!("expected LabError::Strategy for {id}, got {other:?}"),
        }
        assert!(err.to_string().contains(id), "{err}");
    }
    // The control: a hook that never fails gives the full report.
    let ok = FailOn("none", Mutex::new(Vec::new()));
    let report = run_lab_with_hook(&a, "ABC", capital(), &ok).unwrap();
    assert_eq!(report.all().len(), 3);
    assert_eq!(ok.1.lock().unwrap().len(), 3, "each strategy is asked once");
}

#[tokio::test]
async fn lookahead_lab_ignores_future_bars() {
    // The run ends on 2026-03-30 (four folds). Bars after it exist in the store (the fake
    // ignores the asked range), first calm, then violent: no row may move.
    let clean = history_world();
    let base = {
        let a = clean.ok(&request_over(&["ABC"], A, B)).await;
        run_lab(&a, "ABC", capital()).unwrap()
    };
    assert!(
        base.all().iter().any(|r| r.trades > 0),
        "the base must have real trades"
    );
    let plant = |shape: Row| {
        let mut w = history_world();
        w.candles.ignore_range = true;
        w.history.ignore_range = true;
        let days = trading_days(&w.cal, date(2026, 3, 31), date(2026, 12, 31));
        assert!(days.len() > 150);
        for day in days {
            let c = candle(&w.cal, day, shape, true);
            w.candles.bars.get_mut("ABC").unwrap().push(c);
        }
        w
    };
    let calm: Row = ["100.00", "100.50", "99.50", "100.20"];
    let violent: Row = ["300.00", "400.00", "10.00", "20.00"];
    for shape in [calm, violent] {
        let w = plant(shape);
        let a = w.ok(&request_over(&["ABC"], A, B)).await;
        let got = run_lab(&a, "ABC", capital()).unwrap();
        assert_eq!(got, base, "a bar after `to` moved a row: {shape:?}");
    }
    // Control: the same planted bars DO move rows once `to` reaches them (a fifth fold, then the
    // crash), so the equality above is not a vacuous one.
    let w = plant(violent);
    let a = w.ok(&request_over(&["ABC"], A, date(2026, 12, 18))).await;
    let longer = run_lab(&a, "ABC", capital()).unwrap();
    assert_ne!(
        longer, base,
        "the planted bars would not have moved a row even if seen"
    );
}

/// AC-13 and the slice's no-path guard: the library never touches orders, approvals, the gate, the
/// scanner, a store, the network, processes, secrets or the environment, never writes a file, and
/// never parses money through f64. Scans `cli/src/lab.rs` and every `.rs` under `cli/src/lab/`
/// recursively, comments excluded, case-insensitive.
#[test]
fn lab_source_has_no_forbidden_path() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![root.join("lab.rs")];
    rs_files(&root.join("lab"), &mut files);
    assert!(files[0].exists(), "cli/src/lab.rs is missing");
    let forbidden = [
        "DecisionGate",
        "GatedIntent",
        "ApprovedOrder",
        "approv",
        "bazaar_execution",
        "bazaar_paper",
        "bazaar_scanner",
        "bazaar_store",
        "bazaar_broker",
        "bazaar_kite",
        "bazaar_decision",
        "bazaar_orders",
        "sqlx",
        "rusqlite",
        "reqwest",
        "hyper",
        "TcpStream",
        "std::net",
        "tokio::net",
        "std::process",
        "Command",
        "std::env",
        "env::var",
        "option_env",
        "secret",
        "f64",
        "f32",
        "from_f64",
        "to_f64",
        "fs::write",
        "OpenOptions",
        "File::create",
        "remove_file",
        "create_dir",
        "Utc::now",
        "Local::now",
        "SystemTime",
        "Instant::now",
    ];
    for f in files {
        let code = code_only(&std::fs::read_to_string(&f).unwrap()).to_lowercase();
        for word in forbidden {
            assert!(
                !code.contains(&word.to_lowercase()),
                "{} uses `{word}`",
                f.display()
            );
        }
    }
}

/// Every `.rs` file under `dir`, recursively.
fn rs_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd {
        let p = e.unwrap().path();
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// The text without block comments (nested) and line comments: code only.
fn code_only(text: &str) -> String {
    let b: Vec<char> = text.chars().collect();
    let (mut out, mut depth, mut i) = (String::new(), 0_u32, 0);
    while i < b.len() {
        let two = (b[i], b.get(i + 1).copied().unwrap_or(' '));
        if two == ('/', '*') {
            depth += 1;
            i += 2;
        } else if depth > 0 && two == ('*', '/') {
            depth -= 1;
            i += 2;
        } else if depth == 0 && two == ('/', '/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else {
            if depth == 0 {
                out.push(b[i]);
            }
            i += 1;
        }
    }
    out
}
