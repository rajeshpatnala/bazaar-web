//! F9E slice 15a4 acceptance tests: the plain run record (AC-15, AC-45, AC-56b, AC-79, AC-84,
//! and the deferred RISK-309-1, CR-309-1/2/3).
//!
//! Names assumed (not in the criteria):
//! - `Assembly::plain_record(strategy_id: &str, strategy_version: u32,
//!   strategy_table: &toml::Table, runs: &[(String, RunOutput)], clock: &dyn Clock)
//!   -> Result<BacktestRunRecord, AssembleError>`: the `[strategy.<id>]` table and one run per
//!   symbol. No basis, verdict, params text or hash is passed in. Needs `toml` in `bazaar-cli`'s
//!   `[dependencies]`.
//! - An empty strategy table (or only `enabled`) is `InvalidRequest { field: "params" }`.
//!   (`bazaar_strategies::canonical_params_text` is the tech-lead name.)
//! - `AssembleError::Record(RunRecordError)`, `MissingRun { symbol }`, `DuplicateRun { symbol }`,
//!   `UnknownRun { symbol }`.
//! - The universe label is the sorted symbols joined by `,`.
//! - The charges range is `CostModel::used_verified_range` over the legs.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::many_single_char_names
)]

mod backtest_support;
#[path = "backtest_support/run.rs"]
mod run_support;

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use backtest_support::*;
use bazaar_backtest::engine::RunOutput;
use bazaar_backtest::provenance::hash_hex;
use bazaar_cli::backtest::{AssembleError, Assembly, params_sha256, params_text};
use bazaar_core::backtest_run::{
    BacktestRunRecord, ChargesRange, CostBasis, InstrumentBasis, MAX_PARAMS_TEXT_LEN, RunInterval,
    RunKind, Verdict,
};
use bazaar_core::config::{self, StrategiesConfig};
use bazaar_strategies::{
    BuildInput, ParamError, Strategy, StrategyFactory, build_enabled, canonical_params_text,
    params_hash,
};
use chrono::NaiveDate;
use run_support::*;
use rust_decimal::Decimal;

const ID: &str = "donchian_breakout";
/// SHA-256("abc"), the AC-41 known vector.
const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

/// The effective date of every shipped rate set.
fn rates_from() -> NaiveDate {
    date(2026, 11, 20)
}

/// The shipped `[strategy.donchian_breakout]` table: several params plus regime cells.
fn table(w: &World) -> toml::Table {
    let cfg: StrategiesConfig = config::load(w.config.path()).unwrap();
    cfg.strategy[ID].clone()
}

fn try_record(
    w: &World,
    a: &Assembly,
    id: &str,
    table: &toml::Table,
    runs: &[(String, RunOutput)],
) -> Result<BacktestRunRecord, AssembleError> {
    a.plain_record(id, 1, table, d("500000"), runs, &w.clock)
}

fn record(w: &World, a: &Assembly, runs: &[(String, RunOutput)]) -> BacktestRunRecord {
    match try_record(w, a, ID, &table(w), runs) {
        Ok(r) => r,
        Err(e) => panic!("record refused: {e:?}"),
    }
}

fn one_run(
    a: &Assembly,
    symbol: &str,
    fire_at: &[usize],
    exit_at: &[usize],
) -> (String, RunOutput) {
    let out = run_with(a, symbol, "500000", &mut fire(fire_at, exit_at));
    (symbol.to_owned(), out)
}

/// `ABC` and `XYZ` over the default range (all after the rate date): two trades and one trade.
async fn two_symbols() -> (World, Assembly, Vec<(String, RunOutput)>) {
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

fn refused_field(r: Result<BacktestRunRecord, AssembleError>) -> &'static str {
    match r {
        Err(AssembleError::Record(e)) => e.field(),
        other => panic!("expected a record refusal: {other:?}"),
    }
}

// ---------------------------------------------------------------- AC-45, RISK-309-1

#[tokio::test]
async fn plain_run_is_recorded_not_assessed() {
    let (w, a, runs) = two_symbols().await;
    // Also a clearly profitable run: good figures never earn a verdict.
    let mut winning = runs.clone();
    for (_, out) in &mut winning {
        for t in &mut out.trades {
            t.gross_pnl = d("100000");
            t.net_pnl = t.gross_pnl - t.charges.total().unwrap();
        }
    }
    for runs in [&runs, &winning] {
        let r = record(&w, &a, runs);
        assert_eq!(r.verdict(), &Verdict::NotAssessed);
        assert_eq!(r.kind(), RunKind::Plain);
        assert_eq!(r.folds().len(), 0);
        assert_eq!(r.interval(), RunInterval::Day);
    }
}

#[tokio::test]
async fn assembled_record_matches_legs() {
    let (w, a, runs) = two_symbols().await;
    let r = record(&w, &a, &runs);

    let trades: Vec<_> = runs.iter().flat_map(|(_, o)| &o.trades).collect();
    let leg_charges: Decimal = trades
        .iter()
        .flat_map(|t| [&t.entry, &t.exit])
        .map(|f| f.charges.total().unwrap())
        .sum();
    let gross: Decimal = trades.iter().map(|t| t.gross_pnl).sum();
    let net: Decimal = trades.iter().map(|t| t.net_pnl).sum();
    assert!(leg_charges > Decimal::ZERO, "fixture: charges are levied");

    assert_eq!(r.pooled().trades, 3);
    assert_eq!(r.pooled().net_before_charges, gross);
    assert_eq!(r.pooled().net_after_charges, net);
    assert_eq!(
        r.pooled().net_before_charges - r.pooled().net_after_charges,
        leg_charges
    );
    assert_eq!(
        r.charges(),
        ChargesRange::Range {
            from: rates_from(),
            to: rates_from()
        }
    );
    assert_eq!(r.strategy_id(), ID);
    assert_eq!(r.strategy_version(), 1);
    assert_eq!(r.data_from(), from());
    assert_eq!(r.data_to(), to());
    assert_eq!(r.universe(), "ABC,XYZ");
    assert_eq!(r.trials(), 1);
}

#[tokio::test]
async fn ac45_charges_range_is_what_the_legs_were_charged_with() {
    // The GST table is part of every leg's charge, so its older date widens the range.
    let w = World::one();
    edit(
        w.config.path(),
        "charges.toml",
        "rate_pct = \"18\"\nverified_on = \"2026-11-20\"",
        "rate_pct = \"18\"\nverified_on = \"2026-11-01\"",
    );
    let a = w.ok(&request(&["ABC"])).await;
    let r = record(&w, &a, &[one_run(&a, "ABC", &[1], &[4])]);
    assert_eq!(
        r.charges(),
        ChargesRange::Range {
            from: date(2026, 11, 1),
            to: rates_from()
        }
    );
}

#[tokio::test]
async fn ac45_config_hashes_are_of_the_bytes_the_run_used() {
    let w = World::one();
    let read = |f: &str| std::fs::read(w.config.path().join(f)).unwrap();
    let charges = hash_hex(&read("charges.toml"));
    let backtest = hash_hex(&read("backtest.toml"));
    let a = w.ok(&request(&["ABC"])).await;
    let runs = [one_run(&a, "ABC", &[1], &[4])];
    // A file edited after the data was assembled did not price this run.
    for f in ["charges.toml", "backtest.toml"] {
        let mut bytes = read(f);
        bytes.extend_from_slice(b"\n# edited later\n");
        std::fs::write(w.config.path().join(f), bytes).unwrap();
    }
    let r = record(&w, &a, &runs);
    assert_eq!(r.charges_config_sha256(), charges);
    assert_eq!(r.backtest_config_sha256(), backtest);
    let dir = w.config.path().display().to_string();
    assert!(
        !format!("{r:?}").contains(&dir),
        "no file path in the record"
    );
}

#[tokio::test]
async fn ac45_created_at_comes_from_the_injected_clock_in_ist() {
    let (mut w, a, runs) = two_symbols().await;
    let first = record(&w, &a, &runs);
    assert_eq!(first.created_at(), clock_time());
    assert_eq!(first.created_at().timezone(), chrono_tz::Asia::Kolkata);
    let later = clock_time() + chrono::Duration::days(3);
    w.clock = bazaar_core::testutil::FakeClock::at(later);
    assert_eq!(record(&w, &a, &runs).created_at(), later);
}

#[tokio::test]
async fn assembled_record_refuses_control_chars() {
    let w = World::one();
    let a = w.ok(&request(&["ABC"])).await;
    // No trades, so nothing else can refuse first.
    let runs = [one_run(&a, "ABC", &[], &[])];
    let good = table(&w);
    assert!(try_record(&w, &a, ID, &good, &runs).is_ok(), "control");
    for id in ["don\nchian", "donchian\r", "don\u{1b}[2J", "don\u{0}"] {
        assert_eq!(
            refused_field(try_record(&w, &a, id, &good, &runs)),
            "strategy_id",
            "{id:?}"
        );
    }
    // A control character inside a param value is written escaped, never raw (tech lead,
    // 2026-12-11).
    for value in ["a\nb", "a\r\nb", "a\u{1b}[2J", "a\u{0}"] {
        let mut t = good.clone();
        t.insert("note".into(), toml::Value::String(value.into()));
        let r = try_record(&w, &a, ID, &t, &runs).unwrap();
        assert!(
            !r.params_text().chars().any(char::is_control),
            "{value:?}: {:?}",
            r.params_text()
        );
    }
}

#[tokio::test]
async fn sec_record_refusals_name_the_field_and_leak_nothing() {
    const MARKER: &str = "MARKER-7f3a";
    let w = World::one();
    let a = w.ok(&request(&["ABC"])).await;
    let runs = [one_run(&a, "ABC", &[], &[])];
    let mut long = table(&w);
    long.insert(
        "note".into(),
        toml::Value::String(format!("{MARKER}{}", "x".repeat(MAX_PARAMS_TEXT_LEN))),
    );
    let cases = [
        // Refused whole, never cut to fit.
        (try_record(&w, &a, ID, &long, &runs), "params_text"),
        (
            try_record(&w, &a, &format!("{MARKER}\n"), &table(&w), &runs),
            "strategy_id",
        ),
    ];
    for (got, field) in cases {
        match got {
            Err(ref e @ AssembleError::Record(ref inner)) => {
                assert_eq!(inner.field(), field);
                assert!(!e.to_string().contains(MARKER), "{e}");
                assert!(!format!("{e:?}").contains(MARKER), "{e:?}");
            }
            other => panic!("{field}: {other:?}"),
        }
    }
}

// ---------------------------------------------------------------- AC-45: runs match the universe

#[tokio::test]
async fn ac45_a_missing_run_is_refused_naming_the_symbol() {
    let (w, a, runs) = two_symbols().await;
    for (given, missing) in [(&runs[..1], "XYZ"), (&runs[1..], "ABC")] {
        let got = try_record(&w, &a, ID, &table(&w), given);
        assert!(
            matches!(&got, Err(AssembleError::MissingRun { symbol }) if symbol == missing),
            "{got:?}"
        );
    }
    let none = try_record(&w, &a, ID, &table(&w), &[]);
    assert!(
        matches!(&none, Err(AssembleError::MissingRun { .. })),
        "{none:?}"
    );
}

#[tokio::test]
async fn ac45_a_run_passed_twice_is_refused_naming_the_symbol() {
    let (w, a, mut runs) = two_symbols().await;
    runs.push(runs[0].clone());
    let got = try_record(&w, &a, ID, &table(&w), &runs);
    assert!(
        matches!(&got, Err(AssembleError::DuplicateRun { symbol }) if symbol == "ABC"),
        "{got:?}"
    );
}

#[tokio::test]
async fn ac45_a_run_for_a_symbol_outside_the_universe_is_refused() {
    let (w, a, runs) = two_symbols().await;
    let mut extra = runs.clone();
    extra.push(("QQQ".to_owned(), runs[0].1.clone()));
    let got = try_record(&w, &a, ID, &table(&w), &extra);
    assert!(
        matches!(&got, Err(AssembleError::UnknownRun { symbol }) if symbol == "QQQ"),
        "{got:?}"
    );
    // The message never prints a raw control character from the caller.
    extra[2].0 = "Q\u{1b}[2J".to_owned();
    let got = try_record(&w, &a, ID, &table(&w), &extra);
    match got {
        Err(e @ AssembleError::UnknownRun { .. }) => {
            assert!(!e.to_string().chars().any(char::is_control), "{e}");
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn ac45_run_order_does_not_change_the_record() {
    let (w, a, runs) = two_symbols().await;
    let reversed: Vec<_> = runs.iter().rev().cloned().collect();
    assert_eq!(
        format!("{:?}", record(&w, &a, &runs)),
        format!("{:?}", record(&w, &a, &reversed))
    );
}

// ---------------------------------------------------------------- AC-15: cost basis from the legs

/// 2026-11-02 to 2026-11-30: trading days on both sides of the rate date.
async fn november(symbols: &[&str]) -> (World, Assembly, Vec<NaiveDate>) {
    let mut w = World::with_config(temp_config());
    let (a, b) = (date(2026, 11, 2), date(2026, 11, 30));
    for s in symbols {
        w.add_over(s, a, b);
    }
    let assembly = w.ok(&request_over(symbols, a, b)).await;
    let days = trading_days(&w.cal, a, b);
    (w, assembly, days)
}

fn at(days: &[NaiveDate], day: NaiveDate) -> usize {
    days.iter().position(|x| *x == day).expect("a trading day")
}

fn leg_dates(runs: &[(String, RunOutput)]) -> Vec<NaiveDate> {
    runs.iter()
        .flat_map(|(_, o)| &o.trades)
        .flat_map(|t| [t.entry.leg.trade_date, t.exit.leg.trade_date])
        .collect()
}

#[tokio::test]
async fn ac15_legs_before_the_rates_make_the_cost_basis_approximate() {
    let (w, a, days) = november(&["ABC"]).await;
    let i = at(&days, date(2026, 11, 3));
    let runs = [one_run(&a, "ABC", &[i], &[i + 2])];
    let dates = leg_dates(&runs);
    assert!(
        dates.len() == 2 && dates.iter().all(|x| *x < rates_from()),
        "fixture: {dates:?}"
    );
    assert_eq!(record(&w, &a, &runs).cost_basis(), CostBasis::Approximate);
}

#[tokio::test]
async fn ac15_one_off_date_leg_among_many_makes_the_cost_basis_approximate() {
    // The entry is the day before the rate date, the exit on or after it.
    let (w, a, days) = november(&["ABC"]).await;
    let i = at(&days, date(2026, 11, 19));
    let runs = [one_run(&a, "ABC", &[i - 1], &[i])];
    let dates = leg_dates(&runs);
    assert!(
        dates.len() == 2 && dates[0] < rates_from() && dates[1] >= rates_from(),
        "fixture: {dates:?}"
    );
    assert_eq!(record(&w, &a, &runs).cost_basis(), CostBasis::Approximate);
}

#[tokio::test]
async fn ac15_an_off_date_leg_in_any_run_makes_the_cost_basis_approximate() {
    let (w, a, days) = november(&["ABC", "XYZ"]).await;
    let early = at(&days, date(2026, 11, 3));
    let late = at(&days, date(2026, 11, 25));
    let on_date = one_run(&a, "ABC", &[late], &[late + 1]);
    let off_date = one_run(&a, "XYZ", &[early], &[early + 2]);
    assert!(
        leg_dates(std::slice::from_ref(&on_date))
            .iter()
            .all(|x| *x >= rates_from()),
        "fixture"
    );
    assert_eq!(off_date.1.trades.len(), 1, "fixture");
    for runs in [
        [on_date.clone(), off_date.clone()],
        [off_date, on_date.clone()],
    ] {
        assert_eq!(record(&w, &a, &runs).cost_basis(), CostBasis::Approximate);
    }
}

#[tokio::test]
async fn ac15_legs_all_charged_on_date_record_dated_under_latest_for_all() {
    // The bars start before the rate date but every leg is after it: only the legs count.
    let (w, a, days) = november(&["ABC"]).await;
    let i = at(&days, date(2026, 11, 25));
    let runs = [one_run(&a, "ABC", &[i], &[i + 1])];
    let dates = leg_dates(&runs);
    assert!(
        dates.len() == 2 && dates.iter().all(|x| *x >= rates_from()),
        "fixture: {dates:?}"
    );
    assert_eq!(record(&w, &a, &runs).cost_basis(), CostBasis::Dated);
}

#[tokio::test]
async fn ac15_a_run_with_no_trade_levies_no_charges() {
    let (w, a, _) = november(&["ABC"]).await;
    let runs = [one_run(&a, "ABC", &[], &[])];
    assert!(runs[0].1.trades.is_empty(), "fixture");
    let r = record(&w, &a, &runs);
    assert_eq!(r.charges(), ChargesRange::NoneLevied);
    // No leg was charged off-date.
    assert_eq!(r.cost_basis(), CostBasis::Dated);
    assert_eq!(r.pooled().trades, 0);
    assert_eq!(r.pooled().net_before_charges, Decimal::ZERO);
    assert_eq!(r.pooled().net_after_charges, Decimal::ZERO);
    assert_eq!(r.verdict(), &Verdict::NotAssessed);
}

// ---------------------------------------------------------------- AC-84: instrument basis

#[tokio::test]
async fn record_instrument_basis_comes_from_assembly() {
    let w = World::one();
    let a = w.ok(&request(&["ABC"])).await;
    assert_eq!(a.instrument_basis(), InstrumentBasis::AsOf, "fixture");
    let r = record(&w, &a, &[one_run(&a, "ABC", &[1], &[4])]);
    assert_eq!(r.instrument_basis(), InstrumentBasis::AsOf);

    // Only the second symbol is widened; one is enough. With and without trades.
    let mut w = World::one();
    w.add("XYZ");
    let later = w.days()[1];
    w.rows("XYZ", &[(later, "EQ", "0.05", 1)]);
    let a = w.ok(&request(&["ABC", "XYZ"])).await;
    assert_eq!(a.widened_from("XYZ"), Some(later), "fixture");
    for fire_at in [&[2][..], &[]] {
        let runs = [
            one_run(&a, "ABC", fire_at, &[5]),
            one_run(&a, "XYZ", fire_at, &[5]),
        ];
        let r = record(&w, &a, &runs);
        assert_eq!(r.instrument_basis(), InstrumentBasis::Approximate);
    }
}

// ---------------------------------------------------------------- AC-56b, CR-309-1/2/3

/// Keeps the hash the live factory path hands the strategy (it becomes `Signal.params_hash`).
struct Capture(Mutex<Option<String>>);

impl StrategyFactory for Capture {
    fn id(&self) -> &'static str {
        ID
    }

    fn build(&self, input: &BuildInput<'_>) -> Result<Box<dyn Strategy>, ParamError> {
        *self.0.lock().unwrap() = Some(input.params_hash.clone());
        Ok(Box::new(fire(&[], &[])))
    }
}

fn live_hash(t: &toml::Table) -> String {
    let mut t = t.clone();
    t.insert("enabled".into(), toml::Value::Boolean(true));
    let mut cfg: StrategiesConfig = config::load(&repo_config()).unwrap();
    cfg.strategy = [(ID.to_owned(), t)].into();
    let capture = Capture(Mutex::new(None));
    build_enabled(&cfg, &[&capture]).unwrap();
    capture.0.into_inner().unwrap().expect("built")
}

#[tokio::test]
async fn run_record_params_hash_equals_live_params_hash() {
    let w = World::one();
    let a = w.ok(&request(&["ABC"])).await;
    let runs = [one_run(&a, "ABC", &[1], &[4])];
    let make = |t: &toml::Table| try_record(&w, &a, ID, t, &runs).unwrap();

    let shipped = table(&w);
    let r = make(&shipped);
    let text = canonical_params_text(ID, &shipped).unwrap();
    assert_eq!(r.params_text(), text);
    assert!(!text.chars().any(char::is_control), "{text:?}");
    assert_eq!(r.params_sha256(), hash_hex(text.as_bytes()));
    assert_eq!(r.params_sha256(), params_hash(ID, &shipped).unwrap());
    assert_eq!(r.params_sha256(), live_hash(&shipped));

    // `enabled` is not part of the evidence key.
    let mut on = shipped.clone();
    on.insert("enabled".into(), toml::Value::Boolean(true));
    assert_eq!(make(&on).params_text(), r.params_text());
    assert_eq!(make(&on).params_sha256(), r.params_sha256());

    // A param, a regime cell and the penalty weight each are.
    let mut param = shipped.clone();
    param["params"]["entry_n"] = toml::Value::Integer(21);
    let mut cell = shipped.clone();
    cell["regime_fit"]["weak_cells"] = toml::Value::Array(vec![]);
    let mut penalty = shipped.clone();
    penalty["penalty_weight"] = toml::Value::Float(0.4);
    for changed in [param, cell, penalty] {
        let c = make(&changed);
        assert_ne!(c.params_sha256(), r.params_sha256());
        assert_ne!(c.params_text(), r.params_text());
        assert_eq!(c.params_sha256(), live_hash(&changed));
    }

    // CR-309-2: the cli helper is the same hex SHA-256, with the known vector.
    assert_eq!(params_sha256("abc"), ABC);
    assert_eq!(hash_hex(b"abc"), ABC);
}

#[tokio::test]
async fn run_record_refuses_empty_params_sets() {
    let w = World::one();
    let a = w.ok(&request(&["ABC"])).await;
    let runs = [one_run(&a, "ABC", &[], &[])];
    // Nothing to hash: no table at all, or only the `enabled` switch.
    let mut only_enabled = toml::Table::new();
    only_enabled.insert("enabled".into(), toml::Value::Boolean(true));
    for t in [toml::Table::new(), only_enabled] {
        let got = try_record(&w, &a, ID, &t, &runs);
        assert!(
            matches!(got, Err(AssembleError::InvalidRequest { field: "params" })),
            "{t:?}: {got:?}"
        );
    }
    let none = params_text(&[]);
    assert!(
        matches!(none, Err(AssembleError::InvalidRequest { field: "params" })),
        "{none:?}"
    );
}

// ---------------------------------------------------------------- AC-79: one construction site

/// The function in the store that decodes a stored row.
const STORE_DECODE: &str = "decode";

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n != "tests") {
                rust_files(&p, out);
            }
        } else if p.extension().is_some_and(|x| x == "rs")
            && p.file_name().is_some_and(|n| n != "tests.rs")
        {
            out.push(p);
        }
    }
}

/// Production source of every crate: comments and everything from the first `#[cfg(test)]` module
/// on are dropped.
fn sources() -> Vec<(String, String)> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut out = Vec::new();
    for e in std::fs::read_dir(&crates).unwrap() {
        let src = e.unwrap().path().join("src");
        if !src.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            let code: Vec<&str> = text
                .lines()
                .take_while(|l| l.trim() != "#[cfg(test)]" || !text.contains("mod tests"))
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect();
            let name = f.strip_prefix(&crates).unwrap().display().to_string();
            out.push((name, code.join("\n")));
        }
    }
    out
}

/// The enclosing function of every `BacktestRunInput {` used as a value (not the struct
/// declaration or a return type).
fn literals(code: &str) -> Vec<String> {
    let mut current = String::new();
    let mut out = Vec::new();
    for l in code.lines() {
        if let Some((_, rest)) = l.split_once("fn ") {
            current = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
        }
        if l.contains("BacktestRunInput {")
            && !l.contains("struct BacktestRunInput")
            && !l.contains("-> BacktestRunInput {")
        {
            out.push(current.clone());
        }
    }
    out
}

#[test]
fn run_assembler_hashes_params_text_and_is_the_only_builder_of_run_input() {
    let sources = sources();
    let mut sites: Vec<(&str, String)> = sources
        .iter()
        .flat_map(|(n, c)| {
            let file = n.split_once("../").map_or(n.as_str(), |x| x.1);
            literals(c).into_iter().map(move |f| (file, f))
        })
        .collect();
    sites.sort_unstable();
    // The store's row decode is the one named exception: it rebuilds a stored row and re-checks it
    // through `from_stored`.
    assert_eq!(sites.len(), 2, "{sites:?}");
    assert_eq!(sites[0].0, "cli/src/backtest/record.rs", "{sites:?}");
    assert_eq!(
        (sites[1].0, sites[1].1.as_str()),
        ("store/src/backtest_runs.rs", STORE_DECODE),
        "{sites:?}"
    );
    for (name, code) in &sources {
        assert!(
            !code.contains("BacktestRunInput as "),
            "{name} renames the input type"
        );
        if name.starts_with("cli/") {
            assert!(
                !code.contains("from_stored"),
                "{name}: a new record goes through BacktestRunRecord::new"
            );
        }
    }
    let record = &sources
        .iter()
        .find(|(n, _)| n == "cli/src/backtest/record.rs")
        .expect("record.rs")
        .1;
    assert!(record.contains("BacktestRunRecord::new("));
    assert!(record.contains("canonical_params_text"));
    // No caller sets a derived value: no public signature takes one.
    let signatures: Vec<&str> = record
        .split("pub fn ")
        .skip(1)
        .map(|f| f.split_once("->").map_or(f, |x| x.0))
        .collect();
    assert_ne!(signatures.len(), 0);
    for sig in signatures {
        for banned in [
            "params_text",
            "params_sha256",
            "_hash",
            "CostBasis",
            "cost_basis",
            "InstrumentBasis",
            "instrument_basis",
            "RunKind",
            "Verdict",
        ] {
            assert!(!sig.contains(banned), "caller sets {banned}: {sig}");
        }
    }
}
