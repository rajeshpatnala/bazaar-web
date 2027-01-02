//! F9E-evidence slice 15b0b, written before the code (tests first): the partial run gets real
//! regimes from the stored index and symbol bars (AC-106, AC-107, AC-108). Temp dirs, generated
//! bars and the real binary only; nothing reads `data/` and the clock is never the wall clock
//! for a decision.
//!
//! Names assumed (nothing in the AC fixes them): `bazaar_cli::commands::CliRegimes`, a
//! `RegimeProvider` built once per symbol with
//! `CliRegimes::new(&RegimeParams, &[Candle] /* index bars */, &[Candle] /* the symbol's bars */)
//! -> Result<CliRegimes, _>`; the regime for a view is looked up by the view's last bar, so the
//! market regime uses the index bars closed on or before that day and the stock regime the
//! symbol's own bars. `Reference` below is the scanner formula written out, used both as the
//! oracle and (swap `Under`) to prove these fixtures before the code exists.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::cast_precision_loss,
    clippy::many_single_char_names,
    clippy::single_match_else,
    clippy::format_push_string,
    clippy::collapsible_if,
    dead_code
)]

mod backtest_support;

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Output};

use backtest_support::*;
use bazaar_backtest::Product;
use bazaar_backtest::engine::{EntryPolicy, EntryVerdict, RegimeProvider};
use bazaar_core::calendar::MarketCalendar;
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::config::{self, StrategiesConfig};
use bazaar_core::dataview::DataView;
use bazaar_core::instrument::Instrument;
use bazaar_core::ports::CandleSink;
use bazaar_core::segment::{InstrumentKind, Segment};
use bazaar_core::testutil::fixture_path;
use bazaar_regime::{ClassifyError, Extras, RegimeParams, RegimeState, Series, Trend, classify};
use bazaar_risk::sizing::Sized;
use bazaar_strategies::registry::factories;
use bazaar_strategies::{PortfolioView, Signal, StrategyContext, build_one};
use chrono::NaiveDate;
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;
use sqlx::Row;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};

/// The provider under test. (Proving the fixtures before the code exists: `type Under = Reference;`.)
type Under = bazaar_cli::commands::CliRegimes;

const BANNER: &str = "PARTIAL RUN - not stored, not evidence";
const STRATEGY: &str = "donchian_breakout";
const INDEX: &str = "NIFTY 50";
const FIRST: (i32, u32, u32) = (2026, 1, 2);
const LAST: (i32, u32, u32) = (2026, 12, 4);

// ------------------------------------------------------------ the scanner formula, as the oracle

/// What `scanner/src/runner.rs` does for one decision day: market regime over the index bars up to
/// and including the day, stock regime over the symbol's bars up to and including it.
fn expect_market(p: &RegimeParams, index: &[Candle], day: NaiveDate) -> RegimeState {
    let n = index.partition_point(|c| bar_date(c) <= day);
    classify(&index[..n], p, Series::Market, Extras::default()).unwrap()
}

fn expect_stock(p: &RegimeParams, stock: &[Candle], i: usize) -> RegimeState {
    classify(&stock[..=i], p, Series::Stock, Extras::default()).unwrap()
}

/// The oracle as a provider, only to prove the fixtures (see `Under`).
struct Reference(Vec<(RegimeState, RegimeState)>);

impl Reference {
    fn new(p: &RegimeParams, index: &[Candle], stock: &[Candle]) -> Result<Self, ClassifyError> {
        let mut out = Vec::new();
        for (i, b) in stock.iter().enumerate() {
            let n = index.partition_point(|c| bar_date(c) <= bar_date(b));
            out.push((
                classify(&index[..n], p, Series::Market, Extras::default())?,
                classify(&stock[..=i], p, Series::Stock, Extras::default())?,
            ));
        }
        Ok(Self(out))
    }
}

impl RegimeProvider for Reference {
    fn context<'a>(
        &'a self,
        view: &DataView<'_>,
        instrument: &'a Instrument,
        portfolio: &'a PortfolioView,
        calendar: &'a MarketCalendar,
    ) -> Option<StrategyContext<'a>> {
        let (m, s) = self.0.get(view.len().checked_sub(1)?)?;
        Some(StrategyContext {
            instrument,
            market_regime: m,
            stock_regime: s,
            portfolio,
            calendar,
        })
    }
}

// ------------------------------------------------------------ fixtures

fn day(t: (i32, u32, u32)) -> NaiveDate {
    date(t.0, t.1, t.2)
}

fn money(v: f64) -> Decimal {
    format!("{v:.2}").parse().unwrap()
}

/// One daily bar closing at `close` with a 0.45 range; `open` 0.30 below the close (a 0.30 step opens at the last close).
fn bar(cal: &MarketCalendar, on: NaiveDate, close: f64, volume: u64, adjusted: bool) -> Candle {
    let t = cal
        .close_time(on, Segment::Equity, InstrumentKind::CashNonFno)
        .unwrap()
        .with_timezone(&Kolkata);
    let ohlc = [close - 0.3, close + 0.05, close - 0.4, close].map(money);
    Candle::new(t, Interval::Day, ohlc, volume, adjusted).unwrap()
}

fn all_days(cal: &MarketCalendar) -> Vec<NaiveDate> {
    trading_days(cal, day(FIRST), day(LAST))
}

/// Bars of a series: `close(i)` and `volume(i)` for the i-th trading day.
fn make(
    cal: &MarketCalendar,
    close: impl Fn(usize) -> f64,
    volume: impl Fn(usize) -> u64,
    adjusted: bool,
) -> Vec<Candle> {
    all_days(cal)
        .into_iter()
        .enumerate()
        .map(|(i, d)| bar(cal, d, close(i), volume(i), adjusted))
        .collect()
}

/// A steady rise with a volume spike every third day: the Donchian entry fires again and again.
fn rising(cal: &MarketCalendar, start: f64, step: f64) -> Vec<Candle> {
    make(
        cal,
        |i| step.mul_add(i as f64, start),
        |i| if i % 3 == 0 { 3000 } else { 1000 },
        true,
    )
}

/// Swings with their own period and phase, so index and stock disagree on many days.
fn waves(cal: &MarketCalendar, start: f64, amp: f64, period: f64, phase: f64) -> Vec<Candle> {
    make(
        cal,
        |i| start + amp * (i as f64 / period + phase).sin() + 0.1 * i as f64,
        |i| 1000 + (i as u64 % 7) * 100,
        true,
    )
}

/// A private config whose `[regime]` warm-up is short enough to settle inside the 2026 calendar
/// (the shipped 266-bar warm-up cannot), with `market_index` set to `index` (`None`: key absent).
fn regime_config(index: Option<&str>) -> tempfile::TempDir {
    let dir = temp_config();
    let p = dir.path().join("strategies.toml");
    let text = std::fs::read_to_string(&p).unwrap();
    let short = [
        ("ema_mid", "5"),
        ("ema_slow", "10"),
        ("adx_period", "5"),
        ("atr_period", "5"),
        ("slope_bars", "3"),
        ("confirm_bars", "2"),
        ("vol_lookback_bars", "20"),
    ];
    let mut in_regime = false;
    let mut out = String::new();
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with('[') {
            in_regime = t.starts_with("[regime]");
        }
        let key = t.split('=').next().unwrap().trim();
        if in_regime && key == "market_index" {
            continue; // the shipped key, replaced below
        }
        match short.iter().find(|(k, _)| in_regime && *k == key) {
            Some((k, v)) => out.push_str(&format!("{k} = {v}\n")),
            None => {
                out.push_str(line);
                out.push('\n');
            }
        }
        if in_regime && t.starts_with("[regime]") {
            if let Some(name) = index {
                out.push_str(&format!("market_index = {name}\n"));
            }
        }
    }
    std::fs::write(&p, out).unwrap();
    dir
}

/// The key's value as TOML text: a string.
fn q(name: &str) -> String {
    format!("\"{name}\"")
}

fn params(dir: &Path) -> RegimeParams {
    let cfg = config::load::<StrategiesConfig>(dir).unwrap();
    RegimeParams::from_config(&cfg).unwrap()
}

fn abc() -> Instrument {
    snapshot("ABC", day(FIRST), "EQ", "0.05", 1).instrument
}

/// The regime pair the provider gives for the `i`-th bar of `stock`.
fn ask(
    r: &Under,
    stock: &[Candle],
    i: usize,
    cal: &MarketCalendar,
) -> Option<(RegimeState, RegimeState)> {
    let (inst, pf) = (abc(), PortfolioView::default());
    let view = DataView::ending_at(stock, i).unwrap();
    r.context(&view, &inst, &pf, cal)
        .map(|c| (c.market_regime.clone(), c.stock_regime.clone()))
}

// ------------------------------------------------------------ AC-106: the same classify as the scanner

#[test]
fn partial_regimes_match_scanner_classify() {
    let cfg = regime_config(Some(&q(INDEX)));
    let (p, cal) = (params(cfg.path()), calendar(cfg.path()));
    let index = waves(&cal, 200.0, 30.0, 17.0, 0.0);
    // Two symbols with their own shapes: neither follows the index.
    let stocks = [
        waves(&cal, 100.0, 15.0, 11.0, 2.0),
        waves(&cal, 400.0, 40.0, 29.0, 4.0),
    ];
    let first_settled = p.min_history_bars();
    let mut market_trends = std::collections::HashSet::new();
    let mut differing = 0;
    let mut settled = 0;
    for stock in &stocks {
        let r = Under::new(&p, &index, stock).unwrap();
        for i in 0..stock.len() {
            let (m, s) = ask(&r, stock, i, &cal).unwrap_or_else(|| panic!("no context at bar {i}"));
            assert_eq!(
                m,
                expect_market(&p, &index, bar_date(&stock[i])),
                "market, bar {i}"
            );
            assert_eq!(s, expect_stock(&p, stock, i), "stock, bar {i}");
            if i >= first_settled {
                settled += 1;
                market_trends.insert(format!("{:?}", m.trend));
                differing += usize::from(m != s);
            }
        }
    }
    // The fixtures can tell a swapped Series, the wrong series or a flat Unknown apart.
    assert!(settled > 300, "fixture too short: {settled}");
    assert!(
        differing > 50,
        "index and stock regimes barely differ: {differing}"
    );
    assert!(
        market_trends.len() >= 2,
        "market regime never changes: {market_trends:?}"
    );
}

#[test]
fn regimes_with_too_few_bars_equal_classifys_warm_up_result() {
    // The shipped params need 266 bars; the 2026 calendar has fewer: every day is warm-up.
    let cal = calendar(&repo_config());
    let p = params(&repo_config());
    let index = rising(&cal, 100.0, 0.5);
    let stock = rising(&cal, 50.0, 0.3);
    assert!(stock.len() < p.min_history_bars());
    let r = Under::new(&p, &index, &stock).unwrap();
    for i in [0, 1, 20, stock.len() - 1] {
        let (m, s) =
            ask(&r, &stock, i, &cal).expect("warm-up is a regime, not a skipped bar or an error");
        assert_eq!(m, expect_market(&p, &index, bar_date(&stock[i])));
        assert_eq!(s, expect_stock(&p, &stock, i));
        assert_eq!((m.trend, s.trend), (Trend::Unknown, Trend::Unknown));
    }
}

// ------------------------------------------------------------ AC-107: closed bars on or before the day

fn bumped(bars: &[Candle], cal: &MarketCalendar, i: usize, delta: f64) -> Candle {
    let c = bars[i].close();
    let close: f64 = c.to_string().parse().unwrap();
    bar(cal, bar_date(&bars[i]), close + delta, 5000, true)
}

#[test]
fn regime_provider_ignores_bars_after_the_decision_day() {
    let cfg = regime_config(Some(&q(INDEX)));
    let (p, cal) = (params(cfg.path()), calendar(cfg.path()));
    let index = waves(&cal, 200.0, 30.0, 17.0, 0.0);
    let stock = waves(&cal, 100.0, 15.0, 11.0, 2.0);
    let ix_of = |d: NaiveDate| index.iter().position(|c| bar_date(c) == d).unwrap();
    for d in [60, 120, 180] {
        let base = ask(&Under::new(&p, &index, &stock).unwrap(), &stock, d, &cal).unwrap();
        let dd = ix_of(bar_date(&stock[d]));
        // Index bars after d: the very next one, the very last one, and all of them.
        for later in [
            vec![dd + 1],
            vec![index.len() - 1],
            (dd + 1..index.len()).collect(),
        ] {
            let mut idx = index.clone();
            for j in later {
                idx[j] = bumped(&index, &cal, j, 40.0);
            }
            let got = ask(&Under::new(&p, &idx, &stock).unwrap(), &stock, d, &cal).unwrap();
            assert_eq!(got, base, "index bar after day {d} moved the regime");
        }
        // Symbol bars after d likewise (the view ends at d; the rest must not leak in).
        for later in [
            vec![d + 1],
            vec![stock.len() - 1],
            (d + 1..stock.len()).collect(),
        ] {
            let mut st = stock.clone();
            for j in later {
                st[j] = bumped(&stock, &cal, j, -40.0);
            }
            let got = ask(&Under::new(&p, &index, &st).unwrap(), &st, d, &cal).unwrap();
            assert_eq!(got, base, "symbol bar after day {d} moved the regime");
        }
        // The same change ON day d is used (the guard is not just ignoring everything).
        let mut idx = index.clone();
        idx[dd] = bumped(&index, &cal, dd, 40.0);
        let got = ask(&Under::new(&p, &idx, &stock).unwrap(), &stock, d, &cal).unwrap();
        assert_ne!(got.0, base.0, "index bar on day {d} was not used");
        let mut st = stock.clone();
        st[d] = bumped(&stock, &cal, d, -40.0);
        let got = ask(&Under::new(&p, &index, &st).unwrap(), &st, d, &cal).unwrap();
        assert_ne!(got.1, base.1, "symbol bar on day {d} was not used");
    }
}

// ------------------------------------------------------------ AC-106: a trending fixture trades

struct ApproveAll(usize);

impl EntryPolicy for ApproveAll {
    fn decide(&mut self, _: &Signal, _: &Sized, _: Decimal) -> EntryVerdict {
        self.0 += 1;
        EntryVerdict::Approve
    }
}

/// Real assembler over fake sources, the real Donchian strategy, the provider under test and a
/// policy that approves (the command's own policy refuses every entry, so a trade exists only
/// here, outside the command).
async fn engine_trades(
    index: Vec<Candle>,
    stock: Vec<Candle>,
    cfg: tempfile::TempDir,
) -> (usize, usize) {
    let p = params(cfg.path());
    let mut w = World::with_config(cfg);
    let (a, b) = (day(FIRST), day(LAST));
    w.candles.bars.insert("ABC".into(), stock.clone());
    w.history
        .rows
        .insert("ABC".into(), vec![snapshot("ABC", a, "EQ", "0.05", 1)]);
    let asm = w.ok(&request_over(&["ABC"], a, b)).await;
    let bars = asm.bars("ABC").unwrap().to_vec();
    let regimes = Under::new(&p, &index, &bars).unwrap();
    let strategies = config::load::<StrategiesConfig>(w.config.path()).unwrap();
    let f = factories()
        .into_iter()
        .find(|f| f.id() == STRATEGY)
        .unwrap();
    let mut strategy = build_one(&strategies, f).unwrap();
    let mut policy = ApproveAll(0);
    let out = asm
        .run(
            "ABC",
            Product::Delivery,
            d("1000000"),
            strategy.as_mut(),
            &regimes,
            &mut policy,
        )
        .unwrap();
    (out.trades.len(), policy.0)
}

#[tokio::test]
async fn backtest_cmd_partial_run_with_regimes_trades() {
    let cfg = regime_config(Some(&q(INDEX)));
    let cal = calendar(cfg.path());
    let (index, stock) = (rising(&cal, 100.0, 0.4), rising(&cal, 100.0, 0.3));
    let (trades, asked) = engine_trades(index.clone(), stock.clone(), cfg).await;
    assert!(
        asked >= 1,
        "no entry reached the policy: the regimes let nothing through"
    );
    assert!(trades >= 1, "a trending fixture produced no trade");
    // The other way round: a falling market and stock never reach the entry policy.
    let cfg = regime_config(Some(&q(INDEX)));
    let falling = |s, step| rising(&cal, s, step);
    let (trades, asked) = engine_trades(falling(300.0, -0.4), falling(300.0, -0.3), cfg).await;
    assert_eq!((trades, asked), (0, 0), "a falling market was traded");
}

// ------------------------------------------------------------ the binary

fn cli(config: &Path, data: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bazaar-cli"))
        .arg("--config-dir")
        .arg(config)
        .arg("--data-dir")
        .arg(data)
        .args(args)
        .output()
        .unwrap()
}

fn run_args() -> Vec<&'static str> {
    vec![
        "backtest",
        "--strategy",
        STRATEGY,
        "--from",
        "2026-01-02",
        "--to",
        "2026-12-04",
        "--symbols",
        "ABC",
    ]
}

fn text(o: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// What a test changes about the stored index.
#[derive(Clone, Copy)]
enum Index {
    Good,
    Absent,
    MissingDay,
    Unadjusted,
}

/// ABC (adjusted, in the instrument master) and the index `name` in a fresh store.
async fn seed(data: &Path, cfg: &Path, name: &str, index: Index) {
    let header = "instrument_token,exchange_token,tradingsymbol,name,expiry,strike,\
tick_size,lot_size,instrument_type,segment,exchange\n";
    let file = data.join("instruments.csv");
    std::fs::write(&file, format!("{header}1,1,ABC,ABC,,0,0.05,1,EQ,NSE,NSE\n")).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_bazaar-cli"))
        .arg("--config-dir")
        .arg(fixture_path("config"))
        .arg("--data-dir")
        .arg(data)
        .args(["import-instruments", "--file"])
        .arg(&file)
        .output()
        .unwrap();
    assert!(o.status.success(), "seed import failed");
    std::fs::remove_file(&file).unwrap();
    let cal = calendar(cfg);
    let store = bazaar_cli::compose::open_store(&data.join("bazaar.sqlite"))
        .await
        .unwrap();
    store
        .write_candles("ABC", &rising(&cal, 100.0, 0.3))
        .await
        .unwrap();
    let mut bars = match index {
        Index::Unadjusted => make(&cal, |i| 100.0 + 0.4 * i as f64, |_| 1000, false),
        _ => rising(&cal, 100.0, 0.4),
    };
    if matches!(index, Index::MissingDay) {
        bars.remove(bars.len() / 2);
    }
    if !matches!(index, Index::Absent) {
        store.write_candles(name, &bars).await.unwrap();
    }
}

async fn counts(data: &Path) -> BTreeMap<String, i64> {
    let opts = SqliteConnectOptions::new()
        .filename(data.join("bazaar.sqlite"))
        .read_only(true);
    let pool = SqlitePool::connect_with(opts).await.unwrap();
    let names: Vec<String> = sqlx::query(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_all(&pool)
    .await
    .unwrap()
    .iter()
    .map(|r| r.get::<String, _>("name"))
    .collect();
    let mut out = BTreeMap::new();
    for n in names {
        let c: i64 = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT COUNT(*) AS c FROM \"{n}\""
        )))
        .fetch_one(&pool)
        .await
        .unwrap()
        .get("c");
        out.insert(n, c);
    }
    pool.close().await;
    out
}

/// A refusal: non-zero exit, nothing on stdout (no banner, no figures), the store untouched.
async fn assert_refused(data: &Path, cfg: &Path, before: &BTreeMap<String, i64>) -> String {
    let o = cli(cfg, data, &run_args());
    let (out, err) = text(&o);
    assert!(!o.status.success(), "exit was 0; stdout: {out}");
    assert!(out.is_empty(), "something was printed on a refusal: {out}");
    assert!(!out.contains(BANNER) && !out.contains("regimes not wired"));
    assert_eq!(&counts(data).await, before, "a stored row changed");
    err
}

#[tokio::test]
async fn backtest_cmd_partial_run_with_regimes_drops_the_not_wired_line() {
    let cfg = regime_config(Some(&q(INDEX)));
    let tmp = tempfile::tempdir().unwrap();
    seed(tmp.path(), cfg.path(), INDEX, Index::Good).await;
    let before = counts(tmp.path()).await;
    let o = cli(cfg.path(), tmp.path(), &run_args());
    let (out, err) = text(&o);
    assert_eq!(o.status.code(), Some(0), "stderr: {err}");
    // 15b1: the banner is replaced by the stored-record line.
    assert!(!out.contains(BANNER), "the PARTIAL banner is still printed");
    assert!(
        out.lines()
            .next()
            .unwrap_or_default()
            .to_lowercase()
            .contains("stored")
    );
    assert!(
        !out.to_lowercase().contains("not wired"),
        "the regimes-not-wired line is still there:\n{out}"
    );
    assert!(out.contains("ABC: trades 0"), "no symbol line:\n{out}");
    // Only the run tables may grow (one record); every other table is unchanged.
    let after = counts(tmp.path()).await;
    for (t, n) in &before {
        if t.starts_with("backtest_") {
            continue;
        }
        assert_eq!(after.get(t), Some(n), "table {t} changed");
    }
    assert_eq!(after["backtest_runs"], before["backtest_runs"] + 1);
}

#[tokio::test]
async fn backtest_cmd_partial_names_missing_index_bars() {
    for (case, index) in [
        ("no index bars at all", Index::Absent),
        ("index missing a day inside the range", Index::MissingDay),
        ("index bars unadjusted", Index::Unadjusted),
    ] {
        let cfg = regime_config(Some(&q(INDEX)));
        let tmp = tempfile::tempdir().unwrap();
        seed(tmp.path(), cfg.path(), INDEX, index).await;
        let before = counts(tmp.path()).await;
        let err = assert_refused(tmp.path(), cfg.path(), &before).await;
        assert!(err.contains(INDEX), "{case}: the index is not named: {err}");
        assert!(
            err.to_lowercase().contains("price fetch"),
            "{case}: no next step: {err}"
        );
        // ABC itself is fine: it must not be blamed.
        assert!(!err.contains("ABC"), "{case}: named the good symbol: {err}");
    }
}

#[tokio::test]
async fn regime_config_without_market_index_is_refused() {
    // Key absent: the index bars exist under the shipped name, so only the key is at fault.
    let cfg = regime_config(None);
    let tmp = tempfile::tempdir().unwrap();
    seed(tmp.path(), cfg.path(), INDEX, Index::Good).await;
    let before = counts(tmp.path()).await;
    let err = assert_refused(tmp.path(), cfg.path(), &before).await;
    assert!(err.contains("market_index"), "the key is not named: {err}");

    // Malformed and hostile values: refused naming the key, never echoed, never a fallback.
    for bad in [
        "\"\"",
        "5",
        "\"   \"",
        "\"../../etc/passwd\"",
        "\"NIFTY\\n50\"",
        "[\"NIFTY 50\"]",
    ] {
        let cfg = regime_config(Some(bad));
        let err = assert_refused(tmp.path(), cfg.path(), &before).await;
        assert!(
            err.contains("market_index"),
            "{bad}: the key is not named: {err}"
        );
        assert!(
            !err.contains("passwd"),
            "{bad}: the value was echoed: {err}"
        );
    }
}

#[tokio::test]
async fn regime_market_index_name_comes_from_config_not_from_code() {
    // Bars stored under "NIFTY 50" only, config names another index: that one is wanted.
    let other = "NIFTY BANK";
    let cfg = regime_config(Some(&q(other)));
    let tmp = tempfile::tempdir().unwrap();
    seed(tmp.path(), cfg.path(), INDEX, Index::Good).await;
    let before = counts(tmp.path()).await;
    let err = assert_refused(tmp.path(), cfg.path(), &before).await;
    assert!(
        err.contains(other),
        "the configured index is not named: {err}"
    );
    assert!(!err.contains(INDEX), "the hardcoded name was used: {err}");

    // Bars under the configured name: runs.
    let tmp = tempfile::tempdir().unwrap();
    seed(tmp.path(), cfg.path(), other, Index::Good).await;
    let o = cli(cfg.path(), tmp.path(), &run_args());
    assert_eq!(o.status.code(), Some(0), "stderr: {}", text(&o).1);
}

#[test]
fn shipped_config_has_market_index_with_source_and_regime_params_still_load() {
    let file = repo_config().join("strategies.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    let mut in_regime = false;
    let mut found = None;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with('[') {
            in_regime = t.starts_with("[regime]");
        }
        if in_regime && t.starts_with("market_index") {
            found = Some(t.to_owned());
        }
    }
    let line = found.expect("[regime] market_index is missing");
    assert!(line.contains(&q(INDEX)), "wrong value: {line}");
    // The file's own source and verified_on cover the table; neither may be dropped.
    let top = text.split("\n[regime]").next().unwrap();
    for key in ["source", "verified_on"] {
        assert!(
            top.lines()
                .any(|l| l.starts_with(&format!("{key} = \"")) && l.len() > key.len() + 8),
            "{key} missing or empty"
        );
    }
    // The classifier's table must still parse with the extra key present.
    let _ = params(&repo_config());
}
