//! Developer test of the print-only run (slice 15b0): entries that reach the policy are refused,
//! nothing is stored, and no metric or verdict is printed at zero trades.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bazaar_backtest::engine::{EntryPolicy, EntryVerdict, RegimeProvider};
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

use super::{BacktestArgs, PARTIAL_BANNER, RefuseAllEntries, partial_run};
use crate::commands::DB_FILE;

fn repo(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(rel)
}

fn fixture_bars() -> Vec<Candle> {
    let text = std::fs::read_to_string(repo("fixtures/strategies/donchian_entry.csv")).unwrap();
    let rows: Vec<DRow> = text
        .lines()
        .skip(1)
        .map(|line| {
            let c: Vec<&str> = line.split(',').collect();
            let d = |i: usize| -> Decimal { c[i].parse().unwrap() };
            ([d(0), d(1), d(2), d(3)], c[4].parse().unwrap())
        })
        .collect();
    testkit::bars_dec(&rows, true)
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

#[tokio::test]
async fn partial_run_refuses_entries_and_is_not_stored() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join(DB_FILE);
    let bars = fixture_bars();
    let (first, last) = (bars[0].close_time(), bars[bars.len() - 1].close_time());
    {
        let store = crate::compose::open_store(&db).await.unwrap();
        let inst = testkit::instrument(Decimal::new(5, 2));
        store
            .upsert_instruments(&[inst], first.date_naive())
            .await
            .unwrap();
        store.write_candles("ABC", &bars).await.unwrap();
    }
    let before = counts(&db).await;
    assert!(before.values().any(|&c| c > 0), "the store was seeded");

    let up = |b: &Candle, tri| testkit::regime(Trend::Up, VolState::Normal, tri, b.close_time());
    let regimes = UpRegimes(
        bars.iter()
            .map(|b| (up(b, Tri::False), up(b, Tri::Unknown)))
            .collect(),
    );
    let mut policy = Recording(RefuseAllEntries, Vec::new());
    let (from, to) = (
        first.date_naive().to_string(),
        last.date_naive().to_string(),
    );
    let args = BacktestArgs {
        strategy: "donchian_breakout",
        from: &from,
        to: &to,
        symbols: "abc",
    };
    let lines = partial_run(
        &repo("config"),
        dir.path(),
        args,
        &FakeClock::at(last),
        &regimes,
        &mut policy,
    )
    .await
    .unwrap();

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
    let skipped = format!(
        "trades 0, before charges 0 INR, charges 0 INR, after charges 0 INR, \
         signals refused or skipped {}",
        policy.1.len()
    );
    assert_eq!(
        lines.iter().filter(|l| l.ends_with(&skipped)).count(),
        2,
        "{lines:#?}"
    );
    // (2) no row written anywhere
    assert_eq!(counts(&db).await, before);
    // (3) the banner first
    assert_eq!(lines[0], PARTIAL_BANNER);
    // (4) at zero trades no metric, and no verdict but "not assessed"
    let text = lines.join("\n").to_lowercase();
    for metric in ["win rate", "profit factor", "expectancy"] {
        assert!(!text.contains(metric), "{metric} printed:\n{text}");
    }
    let verdicts: Vec<&String> = lines.iter().filter(|l| l.contains("verdict")).collect();
    assert_eq!(verdicts, ["verdict: not assessed"]);
}
