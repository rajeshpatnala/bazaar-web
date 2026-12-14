//! Developer test of the print-only run (slice 15b0): entries that reach the policy are refused,
//! nothing is stored, and no metric or verdict is printed at zero trades.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bazaar_backtest::engine::{EntryPolicy, EntryVerdict, RegimeProvider, RunOutput};
use bazaar_core::calendar::MarketCalendar;
use bazaar_core::candle::Candle;
use bazaar_core::dataview::DataView;
use bazaar_core::instrument::Instrument;
use bazaar_core::ports::{CandleSink, InstrumentRepo};
use bazaar_core::testutil::FakeClock;
use bazaar_regime::{RegimeState, Trend, Tri, VolState};
use bazaar_risk::sizing::Sized;
use bazaar_strategies::testkit::{self, DRow};
use bazaar_strategies::{PortfolioView, Signal, StrategyContext};
use rust_decimal::Decimal;
use sqlx::Row;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};

use bazaar_backtest::{BacktestError, Product};
use bazaar_core::candle::Interval;
use bazaar_core::config::{self, StrategiesConfig};
use bazaar_core::disclaimer::DISCLAIMER;
use bazaar_core::instrument::Exchange;
use chrono::NaiveDate;

use super::{
    BacktestArgs, BacktestCmdError, ENTRY_LET_THROUGH, PARTIAL_BANNER, RefuseAllEntries, Totals,
    build_strategy, partial_run, report,
};
use crate::backtest::{AssembleError, AssembleRequest, assemble};
use crate::commands::DB_FILE;

fn repo(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(rel)
}

fn fixture_rows() -> Vec<DRow> {
    let text = std::fs::read_to_string(repo("fixtures/strategies/donchian_entry.csv")).unwrap();
    text.lines()
        .skip(1)
        .map(|line| {
            let c: Vec<&str> = line.split(',').collect();
            let d = |i: usize| -> Decimal { c[i].parse().unwrap() };
            ([d(0), d(1), d(2), d(3)], c[4].parse().unwrap())
        })
        .collect()
}

fn fixture_bars() -> Vec<Candle> {
    testkit::bars_dec(&fixture_rows(), true)
}

/// Settled up-trend regimes for every bar, so the strategy's entry reaches the policy.
struct UpRegimes(Vec<(RegimeState, RegimeState)>);

impl RegimeProvider for UpRegimes {
    fn context<'a>(
        &'a self,
        view: &DataView<'_>,
        instrument: &'a Instrument,
        portfolio: &'a PortfolioView,
        calendar: &'a MarketCalendar,
    ) -> Option<StrategyContext<'a>> {
        let (market, stock) = self.0.get(view.len().checked_sub(1)?)?;
        Some(StrategyContext {
            instrument,
            market_regime: market,
            stock_regime: stock,
            portfolio,
            calendar,
        })
    }
}

/// The real partial-run policy, with every verdict it gave kept.
struct Recording(RefuseAllEntries, Vec<EntryVerdict>);

impl EntryPolicy for Recording {
    fn decide(&mut self, s: &Signal, z: &Sized, equity: Decimal) -> EntryVerdict {
        let v = self.0.decide(s, z, equity);
        self.1.push(v.clone());
        v
    }
}

async fn counts(db: &Path) -> BTreeMap<String, i64> {
    let opts = SqliteConnectOptions::new().filename(db).read_only(true);
    let pool = SqlitePool::connect_with(opts).await.unwrap();
    let sql = "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'";
    let mut out = BTreeMap::new();
    for row in sqlx::query(sql).fetch_all(&pool).await.unwrap() {
        let name: String = row.get("name");
        let q = format!("SELECT COUNT(*) AS c FROM \"{name}\"");
        let c: i64 = sqlx::query(sqlx::AssertSqlSafe(q))
            .fetch_one(&pool)
            .await
            .unwrap()
            .get("c");
        out.insert(name, c);
    }
    pool.close().await;
    out
}

/// Lets every entry through: what `partial_run` must refuse to report.
struct ApproveAll;

impl EntryPolicy for ApproveAll {
    fn decide(&mut self, _: &Signal, _: &Sized, _: Decimal) -> EntryVerdict {
        EntryVerdict::Approve
    }
}

/// A temp store holding the fixture bars for each of `symbols` (tokens 7, 8, ...), the up-trend
/// regimes for those bars and the `--from`/`--to` days covering them.
struct Seeded {
    dir: tempfile::TempDir,
    db: PathBuf,
    regimes: UpRegimes,
    from: String,
    to: String,
    last: chrono::DateTime<chrono_tz::Tz>,
}

async fn seed(symbols: &[&str]) -> Seeded {
    seed_bars(symbols, fixture_bars()).await
}

async fn seed_bars(symbols: &[&str], bars: Vec<Candle>) -> Seeded {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(DB_FILE);
    let (first, last) = (bars[0].close_time(), bars[bars.len() - 1].close_time());
    let store = crate::compose::open_store(&db).await.unwrap();
    let mut master = Vec::new();
    for (token, sym) in (7u64..).zip(symbols) {
        let mut inst = testkit::instrument(Decimal::new(5, 2));
        (inst.instrument_token, inst.exchange_token) = (token, token);
        (inst.tradingsymbol, inst.name) = ((*sym).into(), (*sym).into());
        master.push(inst);
        store.write_candles(sym, &bars).await.unwrap();
    }
    store
        .upsert_instruments(&master, first.date_naive())
        .await
        .unwrap();
    drop(store);
    let up = |b: &Candle, tri| testkit::regime(Trend::Up, VolState::Normal, tri, b.close_time());
    let regimes = UpRegimes(
        bars.iter()
            .map(|b| (up(b, Tri::False), up(b, Tri::Unknown)))
            .collect(),
    );
    let (from, to) = (
        first.date_naive().to_string(),
        last.date_naive().to_string(),
    );
    Seeded {
        dir,
        db,
        regimes,
        from,
        to,
        last,
    }
}

impl Seeded {
    async fn run(
        &self,
        symbols: &str,
        policy: &mut dyn EntryPolicy,
    ) -> Result<Vec<String>, BacktestCmdError> {
        let args = BacktestArgs {
            strategy: "donchian_breakout",
            from: &self.from,
            to: &self.to,
            symbols,
        };
        let clock = FakeClock::at(self.last);
        partial_run(
            &repo("config"),
            self.dir.path(),
            args,
            &clock,
            Some(&self.regimes),
            policy,
        )
        .await
    }

    /// The engine run of ABC with `policy`, outside `partial_run`: what the policy let happen.
    async fn engine_run(&self, policy: &mut dyn EntryPolicy) -> RunOutput {
        let store = crate::compose::open_store(&self.db).await.unwrap();
        let day = |t: &str| t.parse::<NaiveDate>().unwrap();
        let req = AssembleRequest {
            exchange: Exchange::Nse,
            universe: vec!["ABC".to_owned()],
            interval: Interval::Day,
            from: day(&self.from),
            to: day(&self.to),
        };
        let clock = FakeClock::at(self.last);
        let assembly = assemble(&req, &repo("config"), &store, &store, &clock)
            .await
            .unwrap();
        let cfg = config::load::<StrategiesConfig>(&repo("config")).unwrap();
        let mut strategy = build_strategy(&cfg, "donchian_breakout").unwrap();
        let cash = Decimal::new(100_000, 0);
        let (s, r) = (strategy.as_mut(), &self.regimes);
        assembly
            .run("ABC", Product::Delivery, cash, s, r, policy)
            .unwrap()
    }
}

#[tokio::test]
async fn partial_run_refuses_an_approved_entry_that_gaps_past_its_zone() {
    // where the fixture's first approved entry fills
    let fill = seed(&["ABC"]).await.engine_run(&mut ApproveAll).await;
    let at = fill.trades[0].entry.bar_time;
    let k = fixture_bars().iter().position(|b| b.close_time() == at);
    let k = k.unwrap();
    // that bar opens far above the zone, and the bars end there: no later entry can fill
    let mut rows = fixture_rows();
    rows.truncate(k + 1);
    let gap = rows[k].0[1] * Decimal::TWO;
    (rows[k].0[0], rows[k].0[1]) = (gap, gap);
    let s = seed_bars(&["ABC"], testkit::bars_dec(&rows, true)).await;
    let out = s.engine_run(&mut ApproveAll).await;
    assert!(out.trades.is_empty() && out.lot_skips.is_empty(), "{out:?}");
    assert!(out.skipped > 0, "the approved entry must be dropped");
    let before = contents(&s.db).await;
    let err = s.run("abc", &mut ApproveAll).await.unwrap_err();
    assert!(
        matches!(&err, BacktestCmdError::Run(AssembleError::Backtest(BacktestError::Invalid(r)))
            if r == ENTRY_LET_THROUGH),
        "{err:?}"
    );
    assert_eq!(contents(&s.db).await, before, "a stored row changed");
}

#[tokio::test]
async fn partial_run_refuses_a_policy_that_lets_an_entry_through() {
    let s = seed(&["ABC"]).await;
    let before = contents(&s.db).await;
    let err = s.run("abc", &mut ApproveAll).await.unwrap_err();
    assert!(
        matches!(&err, BacktestCmdError::Run(AssembleError::Backtest(BacktestError::Invalid(r)))
            if r == ENTRY_LET_THROUGH),
        "{err:?}"
    );
    assert_eq!(contents(&s.db).await, before, "a stored row changed");
}

#[tokio::test]
async fn report_refuses_entries_and_totals_of_trades_never_wrap() {
    let s = seed(&["ABC"]).await;
    let store = crate::compose::open_store(&s.db).await.unwrap();
    let day = |t: &str| t.parse::<NaiveDate>().unwrap();
    let req = AssembleRequest {
        exchange: Exchange::Nse,
        universe: vec!["ABC".to_owned()],
        interval: Interval::Day,
        from: day(&s.from),
        to: day(&s.to),
    };
    let clock = FakeClock::at(s.last);
    let assembly = assemble(&req, &repo("config"), &store, &store, &clock)
        .await
        .unwrap();
    let cfg = config::load::<StrategiesConfig>(&repo("config")).unwrap();
    let mut strategy = build_strategy(&cfg, "donchian_breakout").unwrap();
    let cash = Decimal::new(100_000, 0);
    let out = assembly
        .run(
            "ABC",
            Product::Delivery,
            cash,
            strategy.as_mut(),
            &s.regimes,
            &mut ApproveAll,
        )
        .unwrap();
    assert!(
        !out.trades.is_empty(),
        "the fixture must trade when entries are let through"
    );
    // an entry in any run: no figures, a typed refusal
    let runs = [("ABC", out.clone())];
    let err = report("donchian_breakout", (req.from, req.to), cash, "r", &runs).unwrap_err();
    assert!(
        matches!(&err, BacktestCmdError::Run(AssembleError::Backtest(BacktestError::Invalid(r)))
            if r == ENTRY_LET_THROUGH),
        "{err:?}"
    );
    // trade-level sums are checked: before charges at the Decimal limit twice is None
    let mut big = out;
    let mut trade = big.trades[0].clone();
    trade.gross_pnl = Decimal::MAX;
    big.trades = vec![trade.clone(), trade.clone()];
    assert!(Totals::of(&big).is_none());
    // one line's charges at the limit: its own total overflows
    trade.gross_pnl = Decimal::ZERO;
    trade.charges.stt = Decimal::MAX;
    big.trades = vec![trade];
    assert!(Totals::of(&big).is_none());
}

/// Every row of every table, each quoted column joined, sorted: catches an UPDATE or a
/// DELETE plus INSERT that keeps the row counts.
async fn contents(db: &Path) -> BTreeMap<String, Vec<String>> {
    let opts = SqliteConnectOptions::new().filename(db).read_only(true);
    let pool = SqlitePool::connect_with(opts).await.unwrap();
    let mut out = BTreeMap::new();
    for name in counts(db).await.into_keys() {
        let q = format!("SELECT name FROM pragma_table_info('{name}')");
        let cols: Vec<String> = sqlx::query(sqlx::AssertSqlSafe(q))
            .fetch_all(&pool)
            .await
            .unwrap()
            .iter()
            .map(|r| format!("quote(\"{}\")", r.get::<String, _>("name")))
            .collect();
        let q = format!(
            "SELECT {} AS r FROM \"{name}\" ORDER BY r",
            cols.join(" || ',' || ")
        );
        let rows = sqlx::query(sqlx::AssertSqlSafe(q))
            .fetch_all(&pool)
            .await
            .unwrap();
        out.insert(name, rows.iter().map(|r| r.get::<String, _>("r")).collect());
    }
    pool.close().await;
    out
}

#[tokio::test]
async fn partial_run_refuses_entries_and_is_not_stored() {
    let s = seed(&["ABC", "XYZ"]).await;
    let db = &s.db;
    let before = counts(db).await;
    assert!(before.values().any(|&c| c > 0), "the store was seeded");
    let rows = contents(db).await;

    let mut policy = Recording(RefuseAllEntries, Vec::new());
    let lines = s.run("abc,xyz", &mut policy).await.unwrap();

    // (1) an entry reached the policy, and every one was refused by the no-entry-gate rule
    assert!(
        !policy.1.is_empty(),
        "no entry reached the policy:\n{lines:#?}"
    );
    for v in &policy.1 {
        assert!(
            matches!(v, EntryVerdict::Reject(r) if r == "partial run: no entry gate"),
            "{v:?}"
        );
    }
    // the same bars for both symbols and a fresh strategy each: half the refusals each, and the
    // all-symbols line is their sum
    let n = policy.1.len();
    assert_eq!(n % 2, 0, "{lines:#?}");
    let tail = |k: usize| {
        format!(
            "trades 0, before charges 0 INR, charges 0 INR, after charges 0 INR, \
             signals refused or skipped {k}"
        )
    };
    assert_eq!(lines[4], format!("ABC: {}", tail(n / 2)), "{lines:#?}");
    assert_eq!(lines[5], format!("XYZ: {}", tail(n / 2)), "{lines:#?}");
    assert_eq!(
        lines[6],
        format!("all symbols (sum of separate per-symbol runs): {}", tail(n)),
        "{lines:#?}"
    );
    // (2) nothing written anywhere: row counts and every row's content unchanged
    assert_eq!(counts(db).await, before);
    assert_eq!(contents(db).await, rows, "a stored row changed");
    // (3) the banner first, and (4) a closed set of lines: no metric, no verdict but
    // "not assessed"
    let expected = [
        PARTIAL_BANNER,
        "regimes from the given source; every entry refused",
        "strategy donchian_breakout, data ",
        "basis: capital ",
        "ABC: ",
        "XYZ: ",
        "all symbols ",
        "verdict: not assessed",
        DISCLAIMER,
    ];
    assert_eq!(lines.len(), expected.len(), "{lines:#?}");
    for (line, prefix) in lines.iter().zip(expected) {
        assert!(line.starts_with(prefix), "{line:?} is not {prefix:?}");
    }
    assert_eq!(lines[7], "verdict: not assessed");
}

/// A config copy whose `[regime]` settles inside the fixture (the shipped warm-up is 266 bars).
fn short_regime_config() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for e in std::fs::read_dir(repo("config")).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "toml") {
            std::fs::copy(&p, dir.path().join(p.file_name().unwrap())).unwrap();
        }
    }
    let p = dir.path().join("strategies.toml");
    let short = "ema_mid=5 ema_slow=10 adx_period=5 atr_period=5 slope_bars=3 confirm_bars=2 \
                 vol_lookback_bars=20";
    let (mut section, mut out) = (String::new(), String::new());
    for line in std::fs::read_to_string(&p).unwrap().lines() {
        if line.starts_with('[') {
            section = line.to_owned();
        }
        let key = line.split('=').next().map(str::trim);
        let new = short
            .split(' ')
            .find(|kv| section == "[regime]" && kv.split('=').next() == key);
        out.push_str(new.unwrap_or(line));
        out.push('\n');
    }
    std::fs::write(&p, out).unwrap();
    dir
}

#[tokio::test]
async fn partial_run_with_stored_regimes_refuses_every_entry() {
    // RISK-349-2: the production regime source (`None`) over a trending index and stock
    let rows: Vec<DRow> = (0..150)
        .map(|i| {
            let c = Decimal::new(1000 + 3 * i, 1);
            let ohlc = [
                c - Decimal::new(3, 1),
                c + Decimal::new(5, 2),
                c - Decimal::new(4, 1),
                c,
            ];
            (ohlc, if i % 3 == 0 { 3000 } else { 1000 })
        })
        .collect();
    let s = seed_bars(&["ABC", "NIFTY 50"], testkit::bars_dec(&rows, true)).await;
    let before = contents(&s.db).await;
    let mut policy = Recording(RefuseAllEntries, Vec::new());
    let args = BacktestArgs {
        strategy: "donchian_breakout",
        from: &s.from,
        to: &s.to,
        symbols: "abc",
    };
    let (cfg, clock) = (short_regime_config(), FakeClock::at(s.last));
    let lines = partial_run(cfg.path(), s.dir.path(), args, &clock, None, &mut policy)
        .await
        .unwrap();
    assert!(
        !policy.1.is_empty(),
        "no entry reached the policy:\n{lines:#?}"
    );
    for v in &policy.1 {
        assert!(
            matches!(v, EntryVerdict::Reject(r) if r == "partial run: no entry gate"),
            "{v:?}"
        );
    }
    assert_eq!(
        lines[1],
        "regimes: market from NIFTY 50, stock from its bars; vol from ATR only \
         (no India VIX, no breadth); every entry refused"
    );
    assert!(lines[4].starts_with("ABC: trades 0, "), "{lines:#?}");
    assert_eq!(contents(&s.db).await, before, "a stored row changed");
}

#[tokio::test]
async fn partial_run_short_range_notes_regime_warm_up() {
    // Shipped [regime] over fewer bars than it needs: every bar Unknown, said so (QUAN-349-7).
    let s = seed_bars(&["ABC", "NIFTY 50"], fixture_bars()).await;
    let args = BacktestArgs {
        strategy: "donchian_breakout",
        from: &s.from,
        to: &s.to,
        symbols: "abc",
    };
    let (cfg, clock) = (repo("config"), FakeClock::at(s.last));
    let strategies = config::load::<StrategiesConfig>(&cfg).unwrap();
    let need = super::regime_params(&strategies).unwrap().min_history_bars();
    let n = fixture_rows().len();
    assert!(n < need, "fixture must be shorter than the warm-up");
    let mut policy = Recording(RefuseAllEntries, Vec::new());
    let lines = partial_run(&cfg, s.dir.path(), args, &clock, None, &mut policy)
        .await
        .unwrap();
    let warm = format!(
        "ABC regime warm-up: market Unknown on {n} of {n} bars, stock Unknown on {n} of {n} \
         bars; first settled never"
    );
    let note = format!("note: regimes need {need} stored bars to settle; no entry on an Unknown bar");
    let at = lines.iter().position(|l| *l == warm).expect("no warm-up line");
    assert_eq!(lines.get(at + 1), Some(&note), "{lines:#?}");
    assert_eq!(lines.get(at + 2).map(String::as_str), Some("verdict: not assessed"));
}

#[tokio::test]
async fn partial_run_without_stored_index_bars_refuses_and_evaluates_no_entry() {
    // ABC is stored, the market index is not: the stored regime source refuses, no fallback.
    let s = seed(&["ABC"]).await;
    let before = contents(&s.db).await;
    let mut policy = Recording(RefuseAllEntries, Vec::new());
    let args = BacktestArgs {
        strategy: "donchian_breakout",
        from: &s.from,
        to: &s.to,
        symbols: "abc",
    };
    let clock = FakeClock::at(s.last);
    let (cfg, dir) = (repo("config"), s.dir.path());
    let err = partial_run(&cfg, dir, args, &clock, None, &mut policy)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, BacktestCmdError::IndexBars(t) if t.starts_with("NIFTY 50: no adjusted")),
        "{err:?}"
    );
    assert!(
        policy.1.is_empty(),
        "an entry was evaluated: {:?}",
        policy.1
    );
    assert_eq!(contents(&s.db).await, before, "a stored row changed");
}
