//! Tests first for slice 15b0c (AC-109): the run helpers of the backtest command. Written from
//! the acceptance criterion. Names assumed (see the shared list): `build_strategy(&StrategiesConfig,
//! &str)`, `probe_no_bars(&source, &[String], from, to, plain: AssembleError) -> BacktestCmdError`
//! (async), `RefuseAllEntries` (unit struct), `NoStore` and `UnknownSymbol`
//! unit variants, `NoBars(String)`, `Store(&'static str)`.
#![allow(
    clippy::panic,
    clippy::unused_async_trait_impl,
    clippy::map_unwrap_or,
    clippy::assert_is_empty
)]

use std::collections::HashMap;

use bazaar_backtest::engine::{EntryPolicy, EntryVerdict, RegimeProvider};
use bazaar_core::calendar::MarketCalendar;
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::config::StrategiesConfig;
use bazaar_core::dataview::DataView;
use bazaar_core::ports::{CandleRange, CandleSource, RepoError};
use bazaar_risk::sizing::Sized;
use bazaar_strategies::testkit;
use bazaar_strategies::{ExitPlan, PortfolioView, Signal};
use chrono::{DateTime, Duration, NaiveDate};
use chrono_tz::Tz;
use rust_decimal::Decimal;

use super::super::*;
use crate::backtest::AssembleError;

// ---------- strategy table ----------

const REAL: &str = include_str!("../../../../../../config/strategies.toml");

fn table() -> toml::Table {
    REAL.parse().unwrap()
}

fn cfg_from(t: toml::Table) -> StrategiesConfig {
    toml::Value::Table(t).try_into().unwrap()
}

fn donchian(t: &mut toml::Table) -> &mut toml::Table {
    t.get_mut("strategy")
        .unwrap()
        .get_mut("donchian_breakout")
        .unwrap()
        .as_table_mut()
        .unwrap()
}

fn params(t: &mut toml::Table) -> &mut toml::Table {
    donchian(t)
        .get_mut("params")
        .unwrap()
        .as_table_mut()
        .unwrap()
}

fn reason(e: BacktestCmdError) -> &'static str {
    match e {
        BacktestCmdError::Strategy(r) => r,
        other => panic!("expected Strategy(_), got {other:?}"),
    }
}

fn refused(cfg: &StrategiesConfig, id: &str) -> &'static str {
    match build_strategy(cfg, id) {
        Err(e) => reason(e),
        Ok(_) => panic!("{id} must be refused"),
    }
}

#[test]
fn strategy_is_built_from_its_table_and_refused_otherwise() {
    // builds when enabled and when disabled (the shipped file is disabled)
    for enabled in [true, false] {
        let mut t = table();
        donchian(&mut t).insert("enabled".into(), enabled.into());
        let s = build_strategy(&cfg_from(t), "donchian_breakout")
            .unwrap_or_else(|e| panic!("enabled={enabled} must build: {e:?}"));
        assert_eq!(s.meta().id, "donchian_breakout");
    }

    // the table of --strategy is the one used: params and penalty differ and are observed
    let mut a = table();
    donchian(&mut a).insert("penalty_weight".into(), 0.5.into());
    params(&mut a).insert("entry_n".into(), 20.into());
    let mut b = table();
    donchian(&mut b).insert("penalty_weight".into(), 0.25.into());
    params(&mut b).insert("entry_n".into(), 25.into());
    let sa = build_strategy(&cfg_from(a), "donchian_breakout").unwrap();
    let sb = build_strategy(&cfg_from(b), "donchian_breakout").unwrap();
    assert!((sa.meta().penalty_weight - 0.5).abs() < 1e-9);
    assert!((sb.meta().penalty_weight - 0.25).abs() < 1e-9);
    assert_ne!(sa.meta().min_history_bars, sb.meta().min_history_bars);

    // another strategy's table is not used for this id
    let other = build_strategy(&cfg_from(table()), "bollinger_reversion").unwrap();
    assert_eq!(other.meta().id, "bollinger_reversion");

    // refusals: exact variant, three different reasons
    let cfg = cfg_from(table());
    let unknown = refused(&cfg, "no_such_strategy");
    assert_eq!(unknown, "unknown strategy id");

    let mut t = table();
    t.get_mut("strategy")
        .unwrap()
        .as_table_mut()
        .unwrap()
        .remove("trend_pullback");
    let missing = refused(&cfg_from(t), "trend_pullback");
    assert!(
        missing.contains("missing"),
        "missing-table reason: {missing}"
    );

    // invalid: out of range, wrong type and an unknown key all name the invalid table
    let mut t = table();
    params(&mut t).insert("entry_n".into(), 5000.into());
    let out_of_range = refused(&cfg_from(t), "donchian_breakout");
    assert!(
        out_of_range.contains("invalid"),
        "invalid-table reason: {out_of_range}"
    );
    let mut t = table();
    params(&mut t).insert("entry_n".into(), "twenty".into());
    // a wrong type may already fail to load as config; then the helper is not reachable
    if let Ok(c) = toml::Value::Table(t).try_into::<StrategiesConfig>() {
        assert_eq!(refused(&c, "donchian_breakout"), out_of_range);
    }
    let mut t = table();
    params(&mut t).insert("no_such_param".into(), 1.into());
    assert_eq!(refused(&cfg_from(t), "donchian_breakout"), out_of_range);

    assert_ne!(unknown, missing);
    assert_ne!(unknown, out_of_range);
    assert_ne!(missing, out_of_range);
}

#[test]
fn ac109_unknown_id_is_refused_by_the_exact_reason_and_never_echoed() {
    let cfg = cfg_from(table());
    for id in [
        "",
        "DONCHIAN_BREAKOUT",
        "donchian_breakout ",
        "x\u{202e}y",
        "a\nb",
    ] {
        assert_eq!(refused(&cfg, id), "unknown strategy id", "id {id:?}");
    }
}

// ---------- the symbol probe ----------

fn day(i: usize) -> NaiveDate {
    testkit::session_time(i).date_naive()
}

fn bar(i: usize, adjusted: bool) -> Candle {
    let p = Decimal::from(100);
    Candle::new(
        testkit::session_time(i),
        Interval::Day,
        [p; 4],
        10,
        adjusted,
    )
    .unwrap()
}

#[derive(Default)]
struct Fake {
    bars: HashMap<String, Vec<Candle>>,
    fail: HashMap<String, RepoError>,
}

impl Fake {
    fn with(mut self, sym: &str, bars: Vec<Candle>) -> Self {
        self.bars.insert(sym.into(), bars);
        self
    }
    fn failing(mut self, sym: &str, e: RepoError) -> Self {
        self.fail.insert(sym.into(), e);
        self
    }
}

impl CandleSource for Fake {
    async fn read_candles(&self, range: &CandleRange) -> Result<Vec<Candle>, RepoError> {
        if let Some(e) = self.fail.get(&range.symbol) {
            return Err(clone_err(e));
        }
        Ok(self
            .bars
            .get(&range.symbol)
            .map(|v| v.iter().filter(|c| range.contains(c)).cloned().collect())
            .unwrap_or_default())
    }
    async fn last_candle_ts(
        &self,
        _: &str,
        _: Interval,
        _: bool,
    ) -> Result<Option<DateTime<Tz>>, RepoError> {
        Ok(None)
    }
}

fn clone_err(e: &RepoError) -> RepoError {
    match e {
        RepoError::Unavailable => RepoError::Unavailable,
        RepoError::Schema => RepoError::Schema,
        RepoError::Corrupt => RepoError::Corrupt,
        _ => RepoError::Other,
    }
}

fn syms(s: &[&str]) -> Vec<String> {
    s.iter().map(|x| (*x).to_string()).collect()
}

fn plain() -> AssembleError {
    AssembleError::InvalidRequest { field: "candles" }
}

async fn probe(src: &Fake, s: &[&str]) -> BacktestCmdError {
    probe_no_bars(src, &syms(s), day(0), day(4), plain()).await
}

fn full(adj: bool) -> Vec<Candle> {
    (0..5).map(|i| bar(i, adj)).collect()
}

#[tokio::test]
async fn the_first_symbol_without_bars_is_named_in_request_order() {
    let src = Fake::default()
        .with("AAA", full(true))
        .with("ZZZ", vec![])
        .with("MMM", vec![]);
    // two lack bars: the first of them in request order is named, not alphabetical
    match probe(&src, &["AAA", "ZZZ", "MMM"]).await {
        BacktestCmdError::NoBars(s) => assert_eq!(s, "ZZZ"),
        other => panic!("expected NoBars(ZZZ), got {other:?}"),
    }
    match probe(&src, &["AAA", "MMM", "ZZZ"]).await {
        BacktestCmdError::NoBars(s) => assert_eq!(s, "MMM"),
        other => panic!("expected NoBars(MMM), got {other:?}"),
    }
    // a symbol with no entry at all in the store, listed first
    match probe(&src, &["NEW", "AAA"]).await {
        BacktestCmdError::NoBars(s) => assert_eq!(s, "NEW"),
        other => panic!("expected NoBars(NEW), got {other:?}"),
    }
}

#[tokio::test]
async fn ac109_bars_outside_the_range_or_unadjusted_count_as_none_one_in_range_is_enough() {
    let src = Fake::default()
        .with("OUT", vec![bar(10, true), bar(11, true)])
        .with("RAW", full(false))
        .with("ONE", vec![bar(2, true)]);
    match probe(&src, &["ONE", "OUT", "RAW"]).await {
        BacktestCmdError::NoBars(s) => assert_eq!(s, "OUT"),
        other => panic!("expected NoBars(OUT), got {other:?}"),
    }
    match probe(&src, &["ONE", "RAW", "OUT"]).await {
        BacktestCmdError::NoBars(s) => assert_eq!(s, "RAW"),
        other => panic!("expected NoBars(RAW), got {other:?}"),
    }
    // one bar in range is enough to not be the culprit
    assert!(!matches!(
        probe(&src, &["ONE"]).await,
        BacktestCmdError::NoBars(_)
    ));
}

#[tokio::test]
async fn the_probe_keeps_the_plain_refusal_when_it_finds_no_culprit() {
    let src = Fake::default()
        .with("AAA", full(true))
        .with("BBB", vec![bar(0, true)]);
    for list in [&["AAA"][..], &["AAA", "BBB"], &["BBB", "AAA"]] {
        match probe(&src, list).await {
            BacktestCmdError::Run(AssembleError::InvalidRequest { field }) => {
                assert_eq!(field, "candles", "list {list:?}");
            }
            other => panic!("expected the plain candles refusal for {list:?}, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn ac109_a_store_read_error_is_store_category_and_never_the_price_fetch() {
    // the failing read is the first symbol, then a later one after earlier ones had bars
    for (list, failing) in [
        (&["AAA", "BBB"][..], "AAA"),
        (&["AAA", "BBB", "CCC"], "CCC"),
    ] {
        let src = Fake::default()
            .with("AAA", full(true))
            .with("BBB", full(true))
            .failing(failing, RepoError::Unavailable);
        match probe(&src, list).await {
            BacktestCmdError::Store(c) => assert_eq!(c, "unavailable"),
            other => panic!("expected Store(unavailable), got {other:?}"),
        }
    }
    // other kinds still map to Store with a non-empty category and no raw text
    for e in [RepoError::Schema, RepoError::Corrupt, RepoError::Other] {
        let src = Fake::default().with("AAA", vec![]).failing("AAA", e);
        match probe(&src, &["AAA"]).await {
            BacktestCmdError::Store(c) => {
                assert!(!c.is_empty());
                let text = BacktestCmdError::Store(c).to_string();
                assert!(!text.contains('/') && !text.to_lowercase().contains("select"));
                assert!(!text.to_lowercase().contains("price fetch"));
            }
            other => panic!("expected Store(_), got {other:?}"),
        }
    }
    // an earlier symbol without bars is named before a later read error is reached
    let src = Fake::default()
        .with("AAA", vec![])
        .failing("BBB", RepoError::Unavailable);
    assert!(matches!(
        probe(&src, &["AAA", "BBB"]).await,
        BacktestCmdError::NoBars(ref s) if s == "AAA"
    ));
}

// ---------- messages ----------

#[test]
fn store_and_master_refusals_name_what_to_fix() {
    let no_store = BacktestCmdError::NoStore.to_string();
    let unknown = BacktestCmdError::UnknownSymbol.to_string();
    let store = BacktestCmdError::Store("unavailable").to_string();
    let no_bars = BacktestCmdError::NoBars("INFY".into()).to_string();

    assert!(no_store.to_lowercase().contains("store"), "{no_store}");
    assert!(unknown.to_lowercase().contains("symbol"), "{unknown}");
    assert!(store.contains("unavailable"), "{store}");
    // a read error is not a data gap: it never says to run the price fetch
    for t in [&no_store, &unknown, &store] {
        assert!(!t.to_lowercase().contains("price fetch"), "{t}");
        assert!(!t.contains('\n'));
    }
    // missing bars is a data gap: that one does
    assert!(no_bars.contains("INFY"));
    assert!(no_bars.to_lowercase().contains("price fetch"), "{no_bars}");
    // all four differ
    let all = [&no_store, &unknown, &store, &no_bars];
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            assert_ne!(a, b);
        }
    }
}

// ---------- partial-run policy ----------

fn signal_at(time: DateTime<Tz>, entry: &str, stop: &str) -> Signal {
    let d = |s: &str| s.parse::<Decimal>().unwrap();
    Signal {
        strategy_id: "x",
        instrument_token: 7,
        strategy_version: 1,
        params_hash: "h".into(),
        signal_bar_time: time,
        entry_low: d(entry),
        entry_high: d(entry),
        stop: d(stop),
        targets: vec![d("500")],
        risk_per_share: d(entry) - d(stop),
        reference_rr: d("3"),
        exit_plan: ExitPlan {
            time_stop_bars: 3,
            rule_text: "t".into(),
        },
        facts: vec![],
        valid_until: time + Duration::days(4),
    }
}

fn sized(qty: u32) -> Sized {
    Sized {
        qty,
        lots: qty,
        risk_at_stop: Decimal::from(500),
        budget: Decimal::from(1000),
        notional: Decimal::from(10_000),
        capped_by_position_cap: false,
        capped_by_order_cap: false,
        reduced_by_override: false,
    }
}

#[test]
fn ac109_the_entry_policy_refuses_every_entry() {
    let mut p = RefuseAllEntries;
    for (i, (entry, stop, qty, equity)) in [
        ("100", "95", 1_u32, "100000"),
        ("100", "99.5", 1000, "100000"),
        ("2500", "2400", 5, "1000000000"),
        ("10", "9", 1, "1"),
    ]
    .into_iter()
    .enumerate()
    {
        let sig = signal_at(testkit::session_time(i), entry, stop);
        let v = p.decide(&sig, &sized(qty), equity.parse().unwrap());
        assert!(
            matches!(&v, EntryVerdict::Reject(r) if r == "partial run: no entry gate"),
            "entry {i} must be refused by the no-entry-gate rule, got {v:?}"
        );
    }
    // still refusing after many calls (no counter that lets one through)
    for i in 0..50 {
        let sig = signal_at(testkit::session_time(i % 5), "100", "95");
        assert!(matches!(
            p.decide(&sig, &sized(1), Decimal::from(100_000)),
            EntryVerdict::Reject(r) if r == "partial run: no entry gate"
        ));
    }
}

#[test]
fn built_strategy_signals_carry_the_live_params_hash() {
    use bazaar_regime::{Trend as T, VolState as V};
    use bazaar_strategies::params_hash;
    use bazaar_strategies::testkit::{DRow, World, bars_dec};
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/strategies/donchian_entry.csv");
    let dec = |text: &str| -> Decimal { text.parse().unwrap() };
    let rows: Vec<DRow> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .skip(1)
        .map(|line| {
            let col: Vec<&str> = line.split(',').collect();
            (
                [dec(col[0]), dec(col[1]), dec(col[2]), dec(col[3])],
                col[4].parse().unwrap(),
            )
        })
        .collect();
    let candles = bars_dec(&rows, true);
    for enabled in [true, false] {
        let mut tbl = table();
        donchian(&mut tbl).insert("enabled".into(), enabled.into());
        let want = params_hash("donchian_breakout", donchian(&mut tbl)).unwrap();
        let mut strat = build_strategy(&cfg_from(tbl), "donchian_breakout").unwrap();
        let world = World::new(T::Up, V::Normal, T::Up, V::Normal).at(30);
        let sig = strat
            .on_bar(&DataView::ending_at(&candles, 30).unwrap(), &world.ctx())
            .unwrap_or_else(|| panic!("enabled={enabled}: fixture must fire on bar 30"));
        assert_eq!(sig.params_hash, want, "enabled={enabled}");
    }
}

#[test]
fn stored_regimes_need_the_index_day_and_answer_only_for_their_own_bars() {
    let bars = testkit::bars(&[(100, 101, 99, 100, 10); 5], true);
    let inst = testkit::instrument("0.05".parse().unwrap());
    let cal: MarketCalendar = testkit::calendar();
    let portfolio = PortfolioView::default();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
    let cfg = bazaar_core::config::load::<StrategiesConfig>(&dir).unwrap();
    let p = bazaar_regime::RegimeParams::from_config(&cfg).unwrap();
    // The index lacks the stock's last day: refused, naming the day.
    let err = CliRegimes::new(&p, &bars[..4], &bars).unwrap_err();
    let last = crate::backtest::trade_date(&bars[4]);
    assert!(
        matches!(err, RegimesError::NoIndexBar(d) if d == last),
        "{err:?}"
    );
    let r = CliRegimes::new(&p, &bars, &bars).unwrap();
    let other = &bars[1..];
    for end in 0..4 {
        let own = DataView::ending_at(&bars, end).unwrap();
        assert!(
            r.context(&own, &inst, &portfolio, &cal).is_some(),
            "bar {end}"
        );
        // A view over other bars (its last bar is not the one at that position): no regime.
        let view = DataView::ending_at(other, end).unwrap();
        assert!(
            r.context(&view, &inst, &portfolio, &cal).is_none(),
            "other {end}"
        );
    }
}

// ---------- inert ----------

#[test]
fn ac109_backtest_helpers_stay_private_and_offline() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for f in ["main.rs", "lib.rs", "commands/mod.rs"] {
        let text = std::fs::read_to_string(src.join(f)).unwrap();
        for name in [
            "build_strategy",
            "probe_no_bars",
            "RefuseAllEntries",
            "config_error",
        ] {
            assert!(!text.contains(name), "{f} references {name}");
        }
    }
    let own = std::fs::read_to_string(src.join("commands/backtest.rs")).unwrap();
    let code: String = own
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    // AC-109 is superseded by AC-97/AC-101: slice 15b0 wires the helpers, so the
    // `expect(dead_code)` marker is gone by design and is no longer asserted.
    for banned in [
        "std::env",
        "reqwest",
        "hyper",
        "TcpStream",
        "secret",
        ".env",
    ] {
        assert!(!code.contains(banned), "backtest.rs uses {banned}");
    }
}
