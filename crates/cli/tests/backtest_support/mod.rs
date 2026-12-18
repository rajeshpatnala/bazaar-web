//! Fakes and fixtures for the F9E slice 15a1 tests (run assembler). In-memory candle source and
//! instrument history, a temp copy of `config/` and a fake clock. Nothing reads the owner's data
//! and nothing reads the wall clock.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    dead_code,
    unreachable_pub
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Mutex;

use bazaar_cli::backtest::{AssembleError, AssembleRequest, Assembly, assemble};
use bazaar_core::calendar::MarketCalendar;
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::config::{self, CalendarConfig};
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::{
    CandleRange, CandleSource, InstrumentHistoryRepo, InstrumentSnapshot, RepoError,
};
use bazaar_core::segment::{InstrumentKind, Segment};
use bazaar_core::testutil::FakeClock;
use chrono::{DateTime, NaiveDate, TimeZone};
use chrono_tz::{Asia::Kolkata, Tz};
use rust_decimal::Decimal;
use tempfile::TempDir;

pub fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

pub fn date(y: i32, m: u32, dd: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, dd).unwrap()
}

/// Default first and last day of a run (both trading days; 2026-11-24 is a holiday).
pub fn from() -> NaiveDate {
    date(2026, 11, 23)
}
pub fn to() -> NaiveDate {
    date(2026, 12, 18)
}

pub type Row = [&'static str; 4];
/// A quiet bar inside the 100 to 101.30 zone, above the 96.20 stop.
pub const FLAT: Row = ["100.10", "100.40", "99.90", "100.10"];

pub fn repo_config() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")
}

/// A private copy of `config/*.toml`.
pub fn temp_config() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for e in std::fs::read_dir(repo_config()).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "toml") {
            std::fs::copy(&p, dir.path().join(p.file_name().unwrap())).unwrap();
        }
    }
    dir
}

pub fn edit(dir: &Path, file: &str, from: &str, to: &str) {
    let p = dir.join(file);
    let text = std::fs::read_to_string(&p).unwrap();
    assert!(text.contains(from), "{file} no longer has {from}");
    std::fs::write(&p, text.replace(from, to)).unwrap();
}

/// The list `name` of `symbols`, loaded from a `watchlists.toml` written into the temp config
/// (the only way to build a spec: it reads the file, RISK-396-9). `None` when `name` is absent.
pub fn named_spec(
    dir: &Path,
    file_name: &str,
    symbols: &[&str],
    ask: &str,
) -> Option<bazaar_cli::backtest::UniverseSpec> {
    let list = symbols
        .iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let text = format!(
        "schema_version = 1\nverified_on = \"2026-11-18\"\nsource = \"test\"\n\n[[watchlist]]\nname = \"{file_name}\"\nsymbols = [{list}]\n"
    );
    std::fs::write(dir.join("watchlists.toml"), text).unwrap();
    bazaar_cli::backtest::UniverseSpec::load(dir, ask)
}

pub fn calendar(dir: &Path) -> MarketCalendar {
    MarketCalendar::from_config(&config::load::<CalendarConfig>(dir).unwrap())
}

pub fn trading_days(cal: &MarketCalendar, a: NaiveDate, b: NaiveDate) -> Vec<NaiveDate> {
    a.iter_days()
        .take_while(|x| *x <= b)
        .filter(|x| cal.is_trading_day(*x, Segment::Equity).unwrap())
        .collect()
}

pub fn candle(cal: &MarketCalendar, day: NaiveDate, row: Row, adjusted: bool) -> Candle {
    let close = cal
        .close_time(day, Segment::Equity, InstrumentKind::CashNonFno)
        .unwrap()
        .with_timezone(&Kolkata);
    Candle::new(close, Interval::Day, row.map(d), 1000, adjusted).unwrap()
}

pub fn bar_date(c: &Candle) -> NaiveDate {
    c.close_time().date_naive()
}

pub fn snapshot(
    symbol: &str,
    on: NaiveDate,
    kind: &str,
    tick: &str,
    lot: u32,
) -> InstrumentSnapshot {
    InstrumentSnapshot {
        fetched_on: on,
        instrument: Instrument {
            // One token per symbol (a stock list holds each token once).
            instrument_token: symbol
                .bytes()
                .fold(7, |a: u64, b| a.wrapping_mul(31).wrapping_add(u64::from(b))),
            exchange_token: 7,
            tradingsymbol: symbol.into(),
            name: symbol.into(),
            exchange: Exchange::parse("NSE"),
            instrument_type: InstrumentType::parse(kind),
            segment: "NSE".into(),
            expiry: None,
            strike: None,
            tick_size: d(tick),
            lot_size: lot,
        },
    }
}

/// Candle source. `ignore_range` returns every stored bar whatever was asked.
#[derive(Default)]
pub struct FakeCandles {
    pub bars: BTreeMap<String, Vec<Candle>>,
    pub ignore_range: bool,
    pub fail: Option<(String, RepoError)>,
    pub calls: Mutex<Vec<CandleRange>>,
}

impl CandleSource for FakeCandles {
    fn read_candles(
        &self,
        range: &CandleRange,
    ) -> impl Future<Output = Result<Vec<Candle>, RepoError>> + Send {
        self.calls.lock().unwrap().push(range.clone());
        let failed = self
            .fail
            .as_ref()
            .filter(|f| f.0 == range.symbol)
            .map(|f| f.1);
        let out: Vec<Candle> = self
            .bars
            .get(&range.symbol)
            .into_iter()
            .flatten()
            // An unadjusted bar is handed back whatever was asked, to model a broken store.
            .filter(|c| {
                self.ignore_range
                    || (c.interval() == range.interval
                        && c.close_time() >= range.from
                        && c.close_time() <= range.to)
            })
            .cloned()
            .collect();
        async move { failed.map_or(Ok(out), Err) }
    }

    fn last_candle_ts(
        &self,
        symbol: &str,
        _: Interval,
        _: bool,
    ) -> impl Future<Output = Result<Option<DateTime<Tz>>, RepoError>> + Send {
        let last = self
            .bars
            .get(symbol)
            .and_then(|b| b.last())
            .map(Candle::close_time);
        async move { Ok(last) }
    }
}

/// Instrument history with the real repo's range rule: the latest row at or before `from` plus
/// every row in `(from, to]`.
#[derive(Default)]
pub struct FakeHistory {
    pub rows: BTreeMap<String, Vec<InstrumentSnapshot>>,
    pub ignore_range: bool,
    pub fail: Option<(String, RepoError)>,
    /// Fails only a read that asks past this date (the extra read widening needs).
    pub fail_past: Option<(NaiveDate, RepoError)>,
    /// `(symbol, from, to)` of every read.
    pub calls: Mutex<Vec<(String, NaiveDate, NaiveDate)>>,
}

impl InstrumentHistoryRepo for FakeHistory {
    fn snapshots_between(
        &self,
        _: &Exchange,
        tradingsymbol: &str,
        from: NaiveDate,
        to: NaiveDate,
    ) -> impl Future<Output = Result<Vec<InstrumentSnapshot>, RepoError>> + Send {
        self.calls
            .lock()
            .unwrap()
            .push((tradingsymbol.to_owned(), from, to));
        let failed = self
            .fail
            .as_ref()
            .filter(|f| f.0 == tradingsymbol)
            .map(|f| f.1)
            .or_else(|| self.fail_past.filter(|f| to > f.0).map(|f| f.1));
        let mut all = self.rows.get(tradingsymbol).cloned().unwrap_or_default();
        all.sort_by_key(|s| s.fetched_on);
        let out = if self.ignore_range {
            Ok(all)
        } else if from > to {
            Err(RepoError::InvalidRange)
        } else {
            let before = all.iter().rev().find(|s| s.fetched_on <= from).cloned();
            Ok(before
                .into_iter()
                .chain(
                    all.iter()
                        .filter(|s| s.fetched_on > from && s.fetched_on <= to)
                        .cloned(),
                )
                .collect())
        };
        async move { failed.map_or(out, Err) }
    }
}

pub struct World {
    pub config: TempDir,
    pub cal: MarketCalendar,
    pub candles: FakeCandles,
    pub history: FakeHistory,
    pub clock: FakeClock,
}

pub fn clock_time() -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(2027, 1, 4, 10, 0, 0).unwrap()
}

impl World {
    pub fn with_config(config: TempDir) -> Self {
        Self {
            cal: calendar(config.path()),
            config,
            candles: FakeCandles::default(),
            history: FakeHistory::default(),
            clock: FakeClock::at(clock_time()),
        }
    }

    /// Flat adjusted bars on every trading day of `a..=b`, one cash-equity row dated `a`.
    pub fn add_over(&mut self, symbol: &str, a: NaiveDate, b: NaiveDate) {
        let bars = trading_days(&self.cal, a, b)
            .into_iter()
            .map(|x| candle(&self.cal, x, FLAT, true))
            .collect();
        self.candles.bars.insert(symbol.into(), bars);
        self.history
            .rows
            .insert(symbol.into(), vec![snapshot(symbol, a, "EQ", "0.05", 1)]);
    }

    pub fn add(&mut self, symbol: &str) {
        self.add_over(symbol, from(), to());
    }

    /// One symbol, `ABC`, over the default range.
    pub fn one() -> Self {
        let mut w = Self::with_config(temp_config());
        w.add("ABC");
        w
    }

    pub fn days(&self) -> Vec<NaiveDate> {
        trading_days(&self.cal, from(), to())
    }

    pub fn remove_bar(&mut self, symbol: &str, day: NaiveDate) {
        let bars = self.candles.bars.get_mut(symbol).unwrap();
        let n = bars.len();
        bars.retain(|c| bar_date(c) != day);
        assert_eq!(bars.len() + 1, n, "no bar on {day}");
    }

    pub fn rows(&mut self, symbol: &str, rows: &[(NaiveDate, &str, &str, u32)]) {
        self.history.rows.insert(
            symbol.into(),
            rows.iter()
                .map(|r| snapshot(symbol, r.0, r.1, r.2, r.3))
                .collect(),
        );
    }

    pub async fn assemble(&self, req: &AssembleRequest) -> Result<Assembly, AssembleError> {
        assemble(
            req,
            self.config.path(),
            &self.candles,
            &self.history,
            &self.clock,
        )
        .await
    }

    pub async fn ok(&self, req: &AssembleRequest) -> Assembly {
        match self.assemble(req).await {
            Ok(a) => a,
            Err(e) => panic!("assemble refused: {e:?}"),
        }
    }

    pub async fn refused(&self, req: &AssembleRequest) -> AssembleError {
        err(self.assemble(req).await)
    }
}

pub fn err<T>(r: Result<T, AssembleError>) -> AssembleError {
    match r {
        Ok(_) => panic!("expected a refusal"),
        Err(e) => e,
    }
}

/// The request holds the run's inputs only. A full literal on purpose (SEC-T1): a params text,
/// hash, cost or instrument basis, verdict, trial count or config hash field would not compile.
pub fn request_over(universe: &[&str], a: NaiveDate, b: NaiveDate) -> AssembleRequest {
    AssembleRequest {
        exchange: Exchange::parse("NSE"),
        universe: universe.iter().map(|s| (*s).to_owned()).collect(),
        interval: Interval::Day,
        from: a,
        to: b,
    }
}

pub fn request(universe: &[&str]) -> AssembleRequest {
    request_over(universe, from(), to())
}
