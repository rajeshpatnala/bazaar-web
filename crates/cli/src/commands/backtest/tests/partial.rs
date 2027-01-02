//! Developer test of the backtest run (slices 15b0, 15b1): entries that reach the policy are
//! refused, one record is stored last, and no metric is printed at zero trades.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::cast_possible_wrap,
    clippy::format_push_string
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bazaar_backtest::engine::{EntryPolicy, EntryVerdict, RegimeProvider, RunOutput};
use bazaar_core::calendar::MarketCalendar;
use bazaar_core::candle::Candle;
use bazaar_core::dataview::DataView;
use bazaar_core::instrument::Instrument;
use bazaar_core::ports::{CandleRange, CandleSink, CandleSource, InstrumentRepo, RepoError};
use bazaar_core::testutil::FakeClock;
use bazaar_regime::{RegimeState, Trend, Tri, VolState};
use bazaar_risk::sizing::Sized;
use bazaar_store::SqliteStore;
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
use bazaar_core::segment::{InstrumentKind, Segment};
use chrono::NaiveDate;
use chrono_tz::Asia::Kolkata;

use super::{
    BacktestArgs, BacktestCmdError, ENTRY_LET_THROUGH, RefuseAllEntries, Totals, build_strategy,
    partial_run, report,
};
use crate::backtest::{AssembleError, AssembleRequest, assemble};
use crate::commands::DB_FILE;
use crate::data_lock::{DataDirLock, LockError};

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
    let runs = [("ABC".to_owned(), out.clone())];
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

/// The first line of the first run stored in a fresh store.
const STORED_LINE: &str = "stored run 1: every entry refused, so no trades; not evidence";

/// One run and its one verdict were added; every table but the run's own is unchanged.
fn assert_one_run_added(
    before: &BTreeMap<String, Vec<String>>,
    after: &BTreeMap<String, Vec<String>>,
) {
    for (table, rows) in after {
        if !table.starts_with("backtest_") {
            assert_eq!(before.get(table), Some(rows), "{table} changed");
        }
    }
    for table in ["backtest_runs", "backtest_verdicts"] {
        assert_eq!(after[table].len(), before[table].len() + 1, "{table}");
    }
}

#[tokio::test]
async fn partial_run_is_refused_while_the_data_folder_is_locked() {
    let s = seed(&["ABC"]).await;
    let before = contents(&s.db).await;
    let _server = DataDirLock::acquire(s.dir.path()).unwrap();
    let mut policy = Recording(RefuseAllEntries, Vec::new());
    let err = s.run("abc", &mut policy).await.unwrap_err();
    assert!(
        matches!(err, BacktestCmdError::Locked(LockError::Held)),
        "{err:?}"
    );
    assert!(policy.1.is_empty(), "refused before the run, not after it");
    assert_eq!(contents(&s.db).await, before, "a stored row changed");
}

#[tokio::test]
async fn partial_run_whose_insert_fails_halfway_leaves_no_row() {
    let s = seed(&["ABC"]).await;
    let opts = SqliteConnectOptions::new().filename(&s.db);
    let pool = SqlitePool::connect_with(opts).await.unwrap();
    // the run row goes in first, its verdict last: the insert fails after the run row
    sqlx::query(
        "CREATE TRIGGER fail_verdict BEFORE INSERT ON backtest_verdicts \
         BEGIN SELECT RAISE(ABORT, 'secret detail'); END",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let before = contents(&s.db).await;
    let mut policy = Recording(RefuseAllEntries, Vec::new());
    let err = s.run("abc", &mut policy).await.unwrap_err();
    assert!(!policy.1.is_empty(), "the run finished before the write");
    assert!(matches!(err, BacktestCmdError::NotStored(_)), "{err:?}");
    assert!(!err.to_string().contains("secret"), "{err}");
    assert_eq!(contents(&s.db).await, before, "a stored row changed");
}

#[tokio::test]
async fn partial_run_refuses_entries_and_stores_one_record() {
    let s = seed(&["ABC", "XYZ"]).await;
    let db = &s.db;
    let rows = contents(db).await;
    assert!(rows.values().any(|r| !r.is_empty()), "the store was seeded");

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
    // (2) the one record is the only write
    assert_one_run_added(&rows, &contents(db).await);
    // (3) the stored line first, and (4) a closed set of lines: no metric, no verdict but
    // "not assessed"
    let expected = [
        STORED_LINE,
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
    // AC-112: the key is required; 40 is above this config's need of 26
    set_regime_key(dir.path(), "history_bars", Some("40"));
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
    assert_one_run_added(&before, &contents(&s.db).await);
}

fn trend_rows(n: i64) -> Vec<DRow> {
    (0..n)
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
        .collect()
}

/// The real refuse-all policy, keeping the day of every signal that reached it.
struct Dated(Vec<NaiveDate>);

impl EntryPolicy for Dated {
    fn decide(&mut self, s: &Signal, z: &Sized, equity: Decimal) -> EntryVerdict {
        self.0.push(s.signal_bar_time.date_naive());
        RefuseAllEntries.decide(s, z, equity)
    }
}

type Stored = (tempfile::TempDir, PathBuf);

/// A temp store holding each `(symbol, bars)`, listed in the instrument master (tokens 7, 8, ...).
async fn store_series(series: &[(&str, &[Candle])]) -> Stored {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(DB_FILE);
    let store = crate::compose::open_store(&db).await.unwrap();
    let mut master = Vec::new();
    for (token, (sym, bars)) in (7u64..).zip(series) {
        let mut inst = testkit::instrument(Decimal::new(5, 2));
        (inst.instrument_token, inst.exchange_token) = (token, token);
        (inst.tradingsymbol, inst.name) = ((*sym).into(), (*sym).into());
        master.push(inst);
        store.write_candles(sym, bars).await.unwrap();
    }
    let first = series
        .iter()
        .map(|(_, b)| b[0].close_time().date_naive())
        .min()
        .unwrap();
    store.upsert_instruments(&master, first).await.unwrap();
    (dir, db)
}

fn day(bars: &[Candle], i: usize) -> NaiveDate {
    bars[i].close_time().date_naive()
}

/// One partial run of `symbols` over `range` with the production regime source and `cfg`: the
/// printed lines and the day of every entry that reached the policy. Also checks, for every
/// caller, that no stored row changed and that no path was printed.
async fn run_range(
    cfg: &Path,
    store: &Stored,
    range: (NaiveDate, NaiveDate),
    symbols: &str,
    now: chrono::DateTime<chrono_tz::Tz>,
) -> (Vec<String>, Vec<NaiveDate>) {
    let before = contents(&store.1).await;
    let (from, to) = (range.0.to_string(), range.1.to_string());
    let args = BacktestArgs {
        strategy: "donchian_breakout",
        from: &from,
        to: &to,
        symbols,
    };
    let mut policy = Dated(Vec::new());
    let clock = FakeClock::at(now);
    let lines = partial_run(cfg, store.0.path(), args, &clock, None, &mut policy)
        .await
        .unwrap();
    assert_one_run_added(&before, &contents(&store.1).await);
    let dir = store.0.path().to_string_lossy().into_owned();
    assert!(
        !lines.iter().any(|l| l.contains(&dir)),
        "a path was printed:\n{lines:#?}"
    );
    (lines, policy.0)
}

fn need_of(cfg: &Path) -> usize {
    let strategies = config::load::<StrategiesConfig>(cfg).unwrap();
    super::regime_params(&strategies)
        .unwrap()
        .min_history_bars()
}

/// AC-111's note, with `need` from `min_history_bars()` and `from` as the run printed it.
fn all_unknown_note(need: usize, from: NaiveDate) -> String {
    format!(
        "no entry evaluated: regimes still warming up (needs {need} bars up to and including {from})"
    )
}

/// AC-111's per-symbol line, whole: `market` and `stock` Unknown counts of `m`, `first` settled.
fn warm_line(
    sym: &str,
    (market, stock): (usize, usize),
    m: usize,
    first: Option<NaiveDate>,
) -> String {
    let first = first.map_or("never".to_owned(), |d| d.to_string());
    format!(
        "{sym} regime warm-up: market Unknown on {market} of {m} bars, stock Unknown on \
         {stock} of {m} bars; first settled {first}"
    )
}

fn has(lines: &[String], want: &str) -> bool {
    lines.iter().any(|l| l == want)
}

fn no_note(lines: &[String]) {
    assert!(
        !lines.iter().any(|l| l.contains("no entry evaluated")),
        "{lines:#?}"
    );
}

/// A copy of the shipped config, for tests that edit a key of `[regime]`.
fn copy_config() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for e in std::fs::read_dir(repo("config")).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "toml") {
            std::fs::copy(&p, dir.path().join(p.file_name().unwrap())).unwrap();
        }
    }
    dir
}

/// Sets (`Some`) or removes (`None`) `[regime] key` in the strategies file of the config `dir`.
fn set_regime_key(dir: &Path, key: &str, value: Option<&str>) {
    let p = dir.join("strategies.toml");
    let (mut in_regime, mut done, mut out) = (false, false, String::new());
    for line in std::fs::read_to_string(&p).unwrap().lines() {
        if line.starts_with('[') {
            in_regime = line.trim() == "[regime]";
        }
        if in_regime && line.split('=').next().map(str::trim) == Some(key) {
            // already written under the header: drop the shipped line, never a second key
            if let (Some(v), false) = (value, done) {
                out.push_str(&format!("{key} = {v}\n"));
            }
            done = true;
            continue;
        }
        out.push_str(line);
        out.push('\n');
        if let (Some(v), false, "[regime]") = (value, done, line.trim()) {
            out.push_str(&format!("{key} = {v}\n"));
            done = true;
        }
    }
    std::fs::write(&p, out).unwrap();
}

/// The short-warm-up config (need 26) with `[regime] history_bars = hb`.
fn short_config_with_history(hb: &str) -> tempfile::TempDir {
    let dir = short_regime_config();
    set_regime_key(dir.path(), "history_bars", Some(hb));
    dir
}

#[tokio::test]
async fn partial_run_short_range_notes_regime_warm_up() {
    // AC-111: shipped [regime] over fewer bars than it needs: every bar Unknown, said so.
    let cfg = repo("config");
    let need = need_of(&cfg);
    let rows = fixture_rows();
    let n = rows.len();
    assert!(n < need, "fixture must be shorter than the warm-up");
    let bars = testkit::bars_dec(&rows, true);
    let store = store_series(&[("NIFTY 50", &bars), ("ABC", &bars)]).await;
    let (from, to) = (day(&bars, 0), day(&bars, n - 1));
    let (lines, _) = run_range(&cfg, &store, (from, to), "abc", bars[n - 1].close_time()).await;
    let at = lines
        .iter()
        .position(|l| *l == warm_line("ABC", (n, n), n, None));
    let at = at.unwrap_or_else(|| panic!("no warm-up line:\n{lines:#?}"));
    assert_eq!(
        lines.get(at + 1),
        Some(&all_unknown_note(need, from)),
        "{lines:#?}"
    );
    assert_eq!(lines.last().map(String::as_str), Some(DISCLAIMER));
    assert!(has(&lines, "verdict: not assessed"));
}

#[tokio::test]
async fn partial_run_warm_up_note_reads_the_loaded_config_not_a_literal() {
    // AC-111 literal guard (C7, L10): need 26 under the short config, 266 shipped; 20 bars.
    let cfg = short_regime_config();
    let need = need_of(cfg.path());
    assert_eq!(need, 26, "the short config's warm-up");
    assert_ne!(need, need_of(&repo("config")));
    let bars = testkit::bars_dec(&trend_rows(20), true);
    let store = store_series(&[("NIFTY 50", &bars), ("ABC", &bars)]).await;
    let (from, to) = (day(&bars, 0), day(&bars, 19));
    let now = bars[19].close_time();
    let (lines, entries) = run_range(cfg.path(), &store, (from, to), "abc", now).await;
    let at = lines
        .iter()
        .position(|l| *l == warm_line("ABC", (20, 20), 20, None));
    let at = at.unwrap_or_else(|| panic!("no warm-up line:\n{lines:#?}"));
    assert_eq!(
        lines.get(at + 1),
        Some(&all_unknown_note(26, from)),
        "{lines:#?}"
    );
    assert!(
        entries.is_empty(),
        "an entry was evaluated on an Unknown bar"
    );
}

#[tokio::test]
async fn partial_run_long_range_notes_unknown_count_and_first_settled() {
    // AC-111: longer than the warm-up: k Unknown, first settled = bar k's date, no all-Unknown note.
    let cfg = short_regime_config();
    let need = need_of(cfg.path());
    let (m, k) = (150usize, need - 1);
    let bars = testkit::bars_dec(&trend_rows(m as i64), true);
    let store = store_series(&[("NIFTY 50", &bars), ("ABC", &bars)]).await;
    let (from, to) = (day(&bars, 0), day(&bars, m - 1));
    let now = bars[m - 1].close_time();
    let (lines, entries) = run_range(cfg.path(), &store, (from, to), "abc", now).await;
    let want = warm_line("ABC", (k, k), m, Some(day(&bars, k)));
    assert!(has(&lines, &want), "{lines:#?}");
    no_note(&lines);
    assert!(!entries.is_empty(), "no entry was evaluated:\n{lines:#?}");
}

#[tokio::test]
async fn partial_run_warm_up_boundary_settles_on_last_bar() {
    // AC-111 boundary: exactly `need` bars settle on the last bar; one fewer is all Unknown.
    let cfg = short_regime_config();
    let need = need_of(cfg.path());
    let bars = testkit::bars_dec(&trend_rows(need as i64), true);
    let store = store_series(&[("NIFTY 50", &bars), ("ABC", &bars)]).await;
    let last = need - 1;
    let now = bars[last].close_time();
    let range = (day(&bars, 0), day(&bars, last));
    let (lines, _) = run_range(cfg.path(), &store, range, "abc", now).await;
    let want = warm_line("ABC", (last, last), need, Some(day(&bars, last)));
    assert!(has(&lines, &want), "{lines:#?}");
    no_note(&lines);

    let m = need - 1;
    let range = (day(&bars, 0), day(&bars, m - 1));
    let (lines, _) = run_range(cfg.path(), &store, range, "abc", now).await;
    let at = lines
        .iter()
        .position(|l| *l == warm_line("ABC", (m, m), m, None));
    let at = at.unwrap_or_else(|| panic!("no warm-up line:\n{lines:#?}"));
    let note = all_unknown_note(need, range.0);
    assert_eq!(lines.get(at + 1), Some(&note), "{lines:#?}");
}

#[tokio::test]
async fn partial_run_counts_market_and_stock_unknown_separately() {
    // AC-111 (L3): NIFTY 50 stored on all 150 days, ABC on the last 140, with 40 stored bars of
    // lookback: the market settles 10 bars before the stock. Unknown is counted per series.
    let cfg = short_config_with_history("40");
    let need = 26;
    let all = testkit::bars_dec(&trend_rows(150), true);
    let store = store_series(&[("NIFTY 50", &all), ("ABC", &all[10..])]).await;
    let range = (day(&all, 10), day(&all, 149));
    let (lines, _) = run_range(cfg.path(), &store, range, "abc", all[149].close_time()).await;
    let counts = (need - 1 - 10, need - 1);
    let want = warm_line("ABC", counts, 140, Some(day(&all, 10 + need - 1)));
    assert!(has(&lines, &want), "{lines:#?}");
    no_note(&lines);
}

#[tokio::test]
async fn partial_run_half_unknown_prints_both_counts_and_the_note() {
    // AC-111 half-right: the market is Unknown on every bar, the stock has settled bars;
    // the note still prints (tech lead 2026-12-16: it follows `first settled never`).
    let cfg = short_config_with_history("40");
    let all = testkit::bars_dec(&trend_rows(150), true);
    let store = store_series(&[("NIFTY 50", &all[130..]), ("ABC", &all)]).await;
    let range = (day(&all, 130), day(&all, 149));
    let (lines, _) = run_range(cfg.path(), &store, range, "abc", all[149].close_time()).await;
    assert!(
        has(&lines, &warm_line("ABC", (20, 0), 20, None)),
        "{lines:#?}"
    );
    let at = lines
        .iter()
        .position(|l| *l == warm_line("ABC", (20, 0), 20, None));
    let at = at.unwrap_or_else(|| panic!("no warm-up line:\n{lines:#?}"));
    // settled means both known: first settled never, so the note prints though the stock settled
    assert_eq!(
        lines.get(at + 1),
        Some(&all_unknown_note(26, range.0)),
        "{lines:#?}"
    );
}

#[tokio::test]
async fn partial_run_two_symbols_each_print_their_own_warm_up_line() {
    // AC-111: no bleed between symbols with different stored lengths (ABC 100 bars, XYZ 60: it
    // starts at --from, because every symbol needs a bar on every trading day of the range).
    let cfg = short_config_with_history("40");
    let all = testkit::bars_dec(&trend_rows(100), true);
    let store = store_series(&[("NIFTY 50", &all), ("ABC", &all), ("XYZ", &all[40..])]).await;
    let range = (day(&all, 40), day(&all, 99));
    let now = all[99].close_time();
    let (lines, _) = run_range(cfg.path(), &store, range, "abc,xyz", now).await;
    let abc = warm_line("ABC", (0, 0), 60, Some(day(&all, 40)));
    let xyz = warm_line("XYZ", (0, 25), 60, Some(day(&all, 65)));
    assert!(has(&lines, &abc), "{lines:#?}");
    assert!(has(&lines, &xyz), "{lines:#?}");
    no_note(&lines);
}

#[tokio::test]
async fn regimes_warm_up_on_stored_bars_before_from() {
    // AC-112: `history_bars` stored bars before --from feed the regimes as warm-up only.
    let cfg = short_config_with_history("40");
    let all = testkit::bars_dec(&trend_rows(100), true);
    let store = store_series(&[("NIFTY 50", &all), ("ABC", &all)]).await;
    let (from, to) = (day(&all, 40), day(&all, 99));
    let now = all[99].close_time();
    let (lines, entries) = run_range(cfg.path(), &store, (from, to), "abc", now).await;
    assert!(
        has(&lines, &warm_line("ABC", (0, 0), 60, Some(from))),
        "{lines:#?}"
    );
    no_note(&lines);
    assert!(!entries.is_empty(), "no entry was evaluated:\n{lines:#?}");
    let all_in_range = entries.iter().all(|d| *d >= from && *d <= to);
    assert!(all_in_range, "an entry outside the range: {entries:?}");
    // the closed set of lines: banner, data range as --from..--to, refused count, verdict
    assert_eq!(lines[0], STORED_LINE);
    let data = format!("strategy donchian_breakout, data {from} to {to} (NSE, daily)");
    assert!(has(&lines, &data), "{lines:#?}");
    let k = entries.len();
    let refused = format!(
        "trades 0, before charges 0 INR, charges 0 INR, after charges 0 INR, \
         signals refused or skipped {k}"
    );
    assert!(has(&lines, &format!("ABC: {refused}")), "{lines:#?}");
    assert!(
        has(
            &lines,
            &format!("all symbols (sum of separate per-symbol runs): {refused}")
        ),
        "{lines:#?}"
    );
    assert!(has(&lines, "verdict: not assessed"), "{lines:#?}");
    // no line names a bar before --from (the data line included)
    let early: Vec<String> = (0..40).map(|i| day(&all, i).to_string()).collect();
    for l in &lines {
        assert!(
            !early.iter().any(|d| l.contains(d.as_str())),
            "warm-up bar named: {l}"
        );
    }
}

#[tokio::test]
async fn regimes_never_read_stored_bars_after_to_or_beyond_the_lookback() {
    // AC-112 no look-ahead. Changes that WOULD move the output if read, each with a control
    // showing they do: a crash after --to (30 bars at a tenth of the price), and a 10x level
    // shift on the oldest stored bars.
    let cfg = short_config_with_history("40");
    let rows = trend_rows(130);
    let (plain, scale) = (testkit::bars_dec(&rows, true), Decimal::from(10));
    let (from, to) = (day(&plain, 60), day(&plain, 99));
    let now = plain[129].close_time();
    let run = |rows: Vec<DRow>, end: usize, to: NaiveDate| {
        let cfg = cfg.path().to_owned();
        async move {
            let bars = testkit::bars_dec(&rows, true);
            let store = store_series(&[("NIFTY 50", &bars[..end]), ("ABC", &bars[..end])]).await;
            run_range(&cfg, &store, (from, to), "abc", now).await
        }
    };
    let base = run(rows.clone(), 100, to).await;

    let mut crash = rows.clone();
    for r in &mut crash[100..] {
        r.0 = r.0.map(|x| x / scale);
    }
    assert_eq!(
        run(crash.clone(), 130, to).await,
        base,
        "a bar after --to was read"
    );
    // control: the same crash inside the range moves the output
    let long = day(&plain, 129);
    let uncrashed = run(rows.clone(), 130, long).await;
    let control = run(crash, 130, long).await;
    assert_ne!(
        control, uncrashed,
        "the crash must show when it is in range"
    );

    // the lookback is the 40 bars before --from (idx 20..59); idx 0..19 are older
    let mut old = rows.clone();
    for r in &mut old[..20] {
        r.0 = r.0.map(|x| x * scale);
    }
    assert_eq!(
        run(old, 100, to).await,
        base,
        "a bar older than the lookback was read"
    );
    // control: the same shift on the lookback's own bars moves the output
    let mut inside = rows.clone();
    for r in &mut inside[20..60] {
        r.0 = r.0.map(|x| x * scale);
    }
    assert_ne!(
        run(inside, 100, to).await,
        base,
        "the shift must show when it is in the lookback"
    );
}

#[tokio::test]
async fn partial_run_names_symbol_short_of_regime_history() {
    // AC-112: ABC has 10 stored bars before --from where 40 are wanted, the index has all 40.
    let cfg = short_config_with_history("40");
    let all = testkit::bars_dec(&trend_rows(100), true);
    let range = (day(&all, 40), day(&all, 99));
    let now = all[99].close_time();
    let settled = day(&all, 55); // need 26, 10 stored before: 15 Unknown bars in the range
    let store = store_series(&[("NIFTY 50", &all), ("ABC", &all[30..])]).await;
    let (lines, entries) = run_range(cfg.path(), &store, range, "abc", now).await;
    assert!(
        has(&lines, &warm_line("ABC", (0, 15), 60, Some(settled))),
        "{lines:#?}"
    );
    let short: Vec<&String> = lines
        .iter()
        .filter(|l| l.contains("short of regime history"))
        .collect();
    assert_eq!(short.len(), 1, "{lines:#?}");
    assert!(short[0].contains("ABC") && has_count(short[0]), "{short:?}");
    assert!(!short[0].contains("NIFTY 50"), "{short:?}");
    assert!(
        entries.iter().all(|d| *d >= settled),
        "entry on an Unknown bar: {entries:?}"
    );

    // the reverse: the index is the short one
    let store = store_series(&[("NIFTY 50", &all[30..]), ("ABC", &all)]).await;
    let (lines, entries) = run_range(cfg.path(), &store, range, "abc", now).await;
    assert!(
        has(&lines, &warm_line("ABC", (15, 0), 60, Some(settled))),
        "{lines:#?}"
    );
    let short: Vec<&String> = lines
        .iter()
        .filter(|l| l.contains("short of regime history"))
        .collect();
    assert_eq!(short.len(), 1, "{lines:#?}");
    assert!(
        short[0].contains("NIFTY 50") && has_count(short[0]),
        "{short:?}"
    );
    assert!(!short[0].contains("ABC"), "{short:?}");
    assert!(
        entries.iter().all(|d| *d >= settled),
        "entry on an Unknown bar: {entries:?}"
    );
}

#[tokio::test]
async fn regime_lookback_stops_at_a_missing_stored_day() {
    // AC-112 (dev): a gap 5 trading days before --from keeps only the 4 bars after it
    let cfg = short_config_with_history("40");
    let all = testkit::bars_dec(&trend_rows(100), true);
    let gapped: Vec<Candle> = [&all[..35], &all[36..]].concat();
    let store = store_series(&[("NIFTY 50", &all), ("ABC", &gapped)]).await;
    let (from, to) = (day(&all, 40), day(&all, 99));
    let (lines, _) = run_range(cfg.path(), &store, (from, to), "abc", all[99].close_time()).await;
    let short: Vec<&String> = lines.iter().filter(|l| l.contains("short of")).collect();
    let gap = day(&all, 35);
    let want = format!(
        "ABC short of regime history: 4 bars stored before {from}, 40 wanted; stopped at missing \
         day {gap}"
    );
    assert_eq!(short, [&want], "{lines:#?}");
    // CR-379-4/RISK-379-1: the notes sit before the verdict, the disclaimer stays last
    let at = |p: &str| lines.iter().position(|l| l.starts_with(p));
    assert!(at("ABC short of") < at("verdict:"), "{lines:#?}");
    assert_eq!(lines.last().map(String::as_str), Some(DISCLAIMER));
}

#[tokio::test]
async fn regime_lookback_names_an_unadjusted_day() {
    // QUAN-379-2: an unadjusted stored bar stops the warm-up read and is named with its day
    // (the store keeps adjusted and raw rows apart, so a source that mixes them is faked)
    let cfg = short_config_with_history("40");
    let rows = trend_rows(100);
    let all = testkit::bars_dec(&rows, true);
    let store = store_series(&[("NIFTY 50", &all), ("ABC", &all)]).await;
    let db = crate::compose::open_store(&store.1).await.unwrap();
    let spiked = Spiked(db, testkit::bars_dec(&rows, false).swap_remove(37), false);
    let (from, to) = (day(&all, 40), day(&all, 99));
    let req = AssembleRequest {
        exchange: Exchange::Nse,
        universe: vec!["ABC".into()],
        interval: Interval::Day,
        from,
        to,
    };
    let clock = FakeClock::at(all[99].close_time());
    let assembly = assemble(&req, cfg.path(), &spiked, &spiked.0, &clock)
        .await
        .unwrap();
    let mut notes = Vec::new();
    let bars = super::lookback((&assembly, from), "ABC", &spiked, 40, &mut notes).await;
    assert_eq!(bars.unwrap().len(), 2);
    let bad = day(&all, 37);
    let want = format!(
        "ABC short of regime history: 2 bars stored before {from}, 40 wanted; stopped at \
         unadjusted day {bad}"
    );
    assert_eq!(notes, [want]);
}

#[tokio::test]
async fn regime_lookback_names_a_doubled_day() {
    // QUAN-379-5: two stored bars on one day stop the warm-up read and the day is named
    let cfg = short_config_with_history("40");
    let all = testkit::bars_dec(&trend_rows(100), true);
    let store = store_series(&[("NIFTY 50", &all), ("ABC", &all)]).await;
    let db = crate::compose::open_store(&store.1).await.unwrap();
    let doubled = Spiked(db, all[37].clone(), true);
    let (from, to) = (day(&all, 40), day(&all, 99));
    let req = AssembleRequest {
        exchange: Exchange::Nse,
        universe: vec!["ABC".into()],
        interval: Interval::Day,
        from,
        to,
    };
    let clock = FakeClock::at(all[99].close_time());
    let assembly = assemble(&req, cfg.path(), &doubled, &doubled.0, &clock)
        .await
        .unwrap();
    let mut notes = Vec::new();
    let bars = super::lookback((&assembly, from), "ABC", &doubled, 40, &mut notes).await;
    assert_eq!(bars.unwrap().len(), 2);
    let want = format!(
        "ABC short of regime history: 2 bars stored before {from}, 40 wanted; stopped at doubled \
         day {}",
        day(&all, 37)
    );
    assert_eq!(notes, [want]);
}

#[tokio::test]
async fn regime_lookback_names_the_start_of_the_calendar() {
    // RISK-379-4: bars stored from the first day the calendar covers; the walk back ends there
    let cfg = short_config_with_history("40");
    let cal = testkit::calendar();
    let (eq, kind) = (Segment::Equity, InstrumentKind::CashNonFno);
    let mut d = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    while !cal.is_trading_day(d, eq).unwrap() {
        d = d.succ_opt().unwrap();
    }
    let first = d;
    let mut all = Vec::new();
    for (ohlc, v) in trend_rows(60) {
        let at = cal.close_time(d, eq, kind).unwrap().with_timezone(&Kolkata);
        all.push(Candle::new(at, Interval::Day, ohlc, v, true).unwrap());
        d = cal.next_trading_day(d, eq).unwrap();
    }
    let store = store_series(&[("NIFTY 50", &all), ("ABC", &all)]).await;
    let (from, to) = (day(&all, 10), day(&all, 59));
    let (lines, _) = run_range(cfg.path(), &store, (from, to), "abc", all[59].close_time()).await;
    let short: Vec<&String> = lines
        .iter()
        .filter(|l| l.contains("ABC short of"))
        .collect();
    let want = format!(
        "ABC short of regime history: 10 bars stored before {from}, 40 wanted; stopped at the \
         start of the calendar ({first})"
    );
    assert_eq!(short, [&want], "{lines:#?}");
}

/// The store's bars with the one at `.1`'s close time replaced by `.1`, or with `.1` added
/// beside it when `.2` (a doubled day).
struct Spiked(SqliteStore, Candle, bool);

impl CandleSource for Spiked {
    async fn read_candles(&self, r: &CandleRange) -> Result<Vec<Candle>, RepoError> {
        let mut out = Vec::new();
        for c in self.0.read_candles(r).await? {
            if c.close_time() != self.1.close_time() {
                out.push(c);
            } else if self.2 {
                out.extend([c, self.1.clone()]);
            } else {
                out.push(self.1.clone());
            }
        }
        Ok(out)
    }
    async fn last_candle_ts(
        &self,
        s: &str,
        i: Interval,
        a: bool,
    ) -> Result<Option<chrono::DateTime<chrono_tz::Tz>>, RepoError> {
        self.0.last_candle_ts(s, i, a).await
    }
}

/// The line says "10 bars" (the word 10 then bars), never "10" inside a date.
fn has_count(line: &str) -> bool {
    line.split(|c: char| !c.is_alphanumeric() && c != '-')
        .collect::<Vec<_>>()
        .windows(2)
        .any(|w| w[0] == "10" && w[1].starts_with("bar"))
}

/// The strategies config of `base` with `[regime] history_bars` set (or removed), loaded.
fn load_with_history(base: &Path, value: Option<&str>) -> Result<StrategiesConfig, String> {
    let dir = copy_config();
    std::fs::copy(
        base.join("strategies.toml"),
        dir.path().join("strategies.toml"),
    )
    .unwrap();
    set_regime_key(dir.path(), "history_bars", value);
    config::load::<StrategiesConfig>(dir.path()).map_err(|e| e.to_string())
}

#[test]
fn regime_history_bars_is_checked_at_config_load() {
    // AC-112: `history_bars` is at least `min_history_bars()` of the same file, no default.
    let shipped = repo("config");
    let need = need_of(&shipped);
    let kept = config::load::<StrategiesConfig>(&shipped).unwrap();
    let hb = kept
        .regime
        .as_ref()
        .and_then(|t| t.get("history_bars"))
        .and_then(toml::Value::as_integer);
    assert!(
        hb.is_some_and(|h| h >= need as i64),
        "shipped history_bars {hb:?} < {need}"
    );

    let names_key = |e: &str, case: &str| {
        assert!(
            e.contains("history_bars"),
            "{case}: the error must name history_bars: {e}"
        );
    };
    // below the minimum: refused, naming the key and the number it needed
    let e = load_with_history(&shipped, Some(&(need - 1).to_string())).unwrap_err();
    names_key(&e, "below minimum");
    assert!(
        e.contains(&need.to_string()),
        "the error must name {need}: {e}"
    );
    let exact = load_with_history(&shipped, Some(&need.to_string()));
    assert!(
        exact.is_ok(),
        "exactly the minimum loads: {:?}",
        exact.err()
    );
    // missing, zero and negative
    names_key(&load_with_history(&shipped, None).unwrap_err(), "missing");
    names_key(&load_with_history(&shipped, Some("0")).unwrap_err(), "zero");
    names_key(
        &load_with_history(&shipped, Some("-5")).unwrap_err(),
        "negative",
    );

    // the minimum is read from the same file: 26 under the short warm-up, not the shipped 266
    let short = short_regime_config();
    let e = load_with_history(short.path(), Some("25")).unwrap_err();
    names_key(&e, "short below minimum");
    assert!(e.contains("26") && !e.contains("266"), "{e}");
    assert!(load_with_history(short.path(), Some("26")).is_ok());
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

// ---------------------------------------------------------------- slice 10b2b (AC-123)
//
// Names assumed: `bazaar_backtest::engine::CloseMethodChange { symbol: String,
// first_auction_date: NaiveDate }` and the one warning line, which names the symbol and the
// date, says "closing auction" and says the kind is the instrument master's current kind.

fn quiet_run(changes: Vec<bazaar_backtest::engine::CloseMethodChange>) -> RunOutput {
    let mut run = RunOutput::hand_built(Vec::new(), rust_decimal::Decimal::ZERO);
    run.close_method_changes = changes;
    run
}

fn change(symbol: &str, date: &str) -> bazaar_backtest::engine::CloseMethodChange {
    bazaar_backtest::engine::CloseMethodChange {
        symbol: symbol.to_owned(),
        first_auction_date: date.parse().unwrap(),
    }
}

fn auction_lines(runs: &[(&str, RunOutput)]) -> Vec<String> {
    let day = NaiveDate::from_ymd_opt(2026, 7, 27).unwrap();
    let end = NaiveDate::from_ymd_opt(2026, 8, 7).unwrap();
    let runs: Vec<_> = runs
        .iter()
        .map(|(s, out)| ((*s).to_owned(), out.clone()))
        .collect();
    report("x", (day, end), Decimal::ONE, "r", &runs)
        .unwrap()
        .into_iter()
        .filter(|l| l.to_lowercase().contains("auction"))
        .collect()
}

#[test]
fn close_method_change_prints_one_warning_line_for_the_spanning_symbol_only() {
    let runs = [
        ("ABC", quiet_run(vec![change("ABC", "2026-08-03")])),
        ("XYZ", quiet_run(Vec::new())),
    ];
    let lines = auction_lines(&runs);
    assert_eq!(lines.len(), 1, "{lines:?}");
    let line = &lines[0];
    assert!(
        line.contains("ABC") && line.contains("2026-08-03"),
        "{line}"
    );
    assert!(!line.contains("XYZ"), "{line}");
    assert!(
        line.to_lowercase().contains("current"),
        "says the kind is today's: {line}"
    );
    assert!(line.to_lowercase().contains("unverified"), "{line}");
}

#[test]
fn close_method_change_two_spanning_symbols_are_two_entries_one_line_each_run_total() {
    let runs = [
        ("ABC", quiet_run(vec![change("ABC", "2026-08-03")])),
        ("XYZ", quiet_run(vec![change("XYZ", "2026-08-03")])),
    ];
    let lines = auction_lines(&runs);
    let text = lines.join("\n");
    assert!(text.contains("ABC") && text.contains("XYZ"), "{text}");
}

#[test]
fn close_method_no_change_prints_no_auction_line() {
    assert_eq!(
        auction_lines(&[
            ("ABC", quiet_run(Vec::new())),
            ("XYZ", quiet_run(Vec::new()))
        ])
        .len(),
        0
    );
}

#[tokio::test]
async fn the_kind_comes_from_the_master_listing() {
    let s = seed(&["ABC", "XYZ"]).await;
    let store = crate::compose::open_store(&s.db).await.unwrap();
    let mut fut = testkit::instrument(Decimal::new(5, 2));
    (fut.instrument_token, fut.exchange_token) = (90, 90);
    (fut.tradingsymbol, fut.name) = ("ABCFUT".into(), "ABC".into());
    fut.exchange = Exchange::Nfo;
    fut.instrument_type = bazaar_core::instrument::InstrumentType::Future;
    fut.expiry = NaiveDate::from_ymd_opt(2030, 1, 31);
    let day = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
    let mut rows = vec![fut];
    for (token, sym) in [(7u64, "ABC"), (8, "XYZ")] {
        let mut eq = testkit::instrument(Decimal::new(5, 2));
        (eq.instrument_token, eq.exchange_token) = (token, token);
        (eq.tradingsymbol, eq.name) = (sym.into(), sym.into());
        rows.push(eq);
    }
    store.upsert_instruments(&rows, day).await.unwrap();
    let universe = vec!["ABC".to_owned(), "XYZ".to_owned()];
    let got = super::cash_fno_symbols(&store, &universe).await.unwrap();
    assert_eq!(got, vec!["ABC".to_owned()], "only ABC has a derivative");
}

/// Weekday daily bars from 2026-07-20 to 2026-08-14: they span the placeholder auction start.
fn spanning_bars() -> Vec<Candle> {
    use chrono::{Datelike, TimeZone, Weekday};
    let mut day = NaiveDate::from_ymd_opt(2026, 7, 20).unwrap();
    let mut out = Vec::new();
    while day <= NaiveDate::from_ymd_opt(2026, 8, 14).unwrap() {
        if !matches!(day.weekday(), Weekday::Sat | Weekday::Sun) {
            let close = chrono_tz::Asia::Kolkata
                .from_local_datetime(&day.and_hms_opt(15, 30, 0).unwrap())
                .unwrap();
            let k = ["100.00", "102.00", "99.00", "101.00"].map(|v| v.parse().unwrap());
            out.push(Candle::new(close, Interval::Day, k, 1000, true).unwrap());
        }
        day = day.succ_opt().unwrap();
    }
    out
}

async fn fno_run(with_future: bool) -> Result<Vec<String>, BacktestCmdError> {
    let s = seed_bars(&["ABC"], spanning_bars()).await;
    if with_future {
        let store = crate::compose::open_store(&s.db).await.unwrap();
        let mut fut = testkit::instrument(Decimal::new(5, 2));
        (fut.instrument_token, fut.exchange_token) = (90, 90);
        (fut.tradingsymbol, fut.name) = ("ABCFUT".into(), "ABC".into());
        fut.exchange = Exchange::Nfo;
        fut.instrument_type = bazaar_core::instrument::InstrumentType::Future;
        fut.expiry = NaiveDate::from_ymd_opt(2030, 1, 31);
        let mut eq = testkit::instrument(Decimal::new(5, 2));
        (eq.instrument_token, eq.exchange_token) = (7, 7);
        (eq.tradingsymbol, eq.name) = ("ABC".into(), "ABC".into());
        let day = NaiveDate::from_ymd_opt(2026, 7, 20).unwrap();
        store.upsert_instruments(&[eq, fut], day).await.unwrap();
    }
    s.run("abc", &mut RefuseAllEntries).await
}

#[tokio::test]
async fn partial_run_labels_fno_symbol_spanning_the_auction_start() {
    let lines = fno_run(true).await.unwrap();
    let hits = lines
        .iter()
        .filter(|l| l.contains("closing auction"))
        .count();
    assert_eq!(hits, 1, "{lines:#?}");
    let line = lines
        .iter()
        .find(|l| l.contains("closing auction"))
        .unwrap();
    assert!(line.contains("ABC from 2026-08-03"), "{line}");
}

#[tokio::test]
async fn partial_run_fno_symbol_spanning_auction_prints_warning() {
    let lines = fno_run(true).await.unwrap();
    let line = lines
        .iter()
        .find(|l| l.contains("closing auction"))
        .unwrap();
    assert!(line.to_lowercase().contains("unverified"), "{line}");
    // The same bars on a cash-only symbol carry no warning.
    let plain = fno_run(false).await.unwrap();
    assert!(
        !plain.iter().any(|l| l.contains("closing auction")),
        "{plain:#?}"
    );
}

#[tokio::test]
async fn cash_fno_symbols_refuses_on_unreadable_master() {
    let s = seed(&["ABC", "XYZ"]).await;
    let opts = SqliteConnectOptions::new().filename(&s.db);
    let pool = SqlitePool::connect_with(opts).await.unwrap();
    sqlx::query("DROP TABLE instruments")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    let store = crate::compose::open_store(&s.db).await.unwrap();
    let universe = vec!["ABC".to_owned(), "XYZ".to_owned()];
    let err = super::cash_fno_symbols(&store, &universe).await;
    assert!(matches!(err, Err(BacktestCmdError::Store(_))), "{err:?}");
}
