//! LIVE slice 10a acceptance tests (AC-101..AC-104): `fetch_candles` against a fake Kite
//! historical endpoint (wiremock on 127.0.0.1), the synthetic fixture calendars and an in-memory
//! candle store. Written before the code; no real Kite, no `data/`, no `secrets/`.
//!
//! Kite stamps a candle with its START time (offset `+0530`); the store keys it by CLOSE time.
//! Round trips run on the real tokio clock; "now" comes only from the fake `Clock`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::needless_pass_by_value,
    clippy::unused_async,
    clippy::unused_async_trait_impl,
    clippy::map_unwrap_or,
    clippy::assert_is_empty,
    // `BadResponse { .. }` leaves the developer free to give the variant fields.
    clippy::unneeded_struct_pattern
)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bazaar_core::calendar::{CalendarError, MarketCalendar};
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::clock::Clock;
use bazaar_core::config::{CalendarConfig, DataConfig, KiteSection, parse_str};
use bazaar_core::ports::{CandleRange, CandleSink, CandleSource, RepoError};
use bazaar_core::secret::Secret;
use bazaar_core::segment::{InstrumentKind, Segment};
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use chrono_tz::Asia::Kolkata;
use chrono_tz::Tz;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use wiremock::{Request, Respond};

use crate::kite::client::{KiteClient, Scheme};
use crate::kite::test_server::{Mock, MockServer, ResponseTemplate};
use crate::kite::{
    CandleFetchError, CandleGap, CandleReport, CandleRequest, ChunkCause, KiteCredentials,
    KiteError, fetch_candles,
};

const TOKEN: u64 = 408_065;
const SYMBOL: &str = "TESTSYM";
const API_KEY: &str = "APIKEYsentinel0031";
const ACCESS: &str = "ACCESSsentinel0042";

// ---------------------------------------------------------------- calendar, clock

mod overlap_range;
mod slice10b;
mod slice10b2;
mod slice10b2b;
mod slice10b_more;

const SHORT_DAY: &str = include_str!("../../../../../../fixtures/config/calendar.toml");
const REAL_HOURS: &str = include_str!("../../../../../../fixtures/config_real_hours/calendar.toml");

/// A fixture calendar and the regular session of a non-F&O cash share in it.
#[derive(Clone, Copy)]
struct Hours {
    toml: &'static str,
    open: (u32, u32),
    close: (u32, u32),
}

/// Fictional 10:00-14:00 session; 12 Mar 2026 is a holiday.
const SHORT: Hours = Hours {
    toml: SHORT_DAY,
    open: (10, 0),
    close: (14, 0),
};
/// 09:15-15:30, so the last 60-minute bar is only 15 minutes long.
const REAL: Hours = Hours {
    toml: REAL_HOURS,
    open: (9, 15),
    close: (15, 30),
};

fn calendar(hours: Hours) -> MarketCalendar {
    MarketCalendar::from_config(&parse_str::<CalendarConfig>(hours.toml).unwrap())
}

#[derive(Clone)]
struct FakeClock(Arc<Mutex<DateTime<Tz>>>);

impl Clock for FakeClock {
    fn now_ist(&self) -> DateTime<Tz> {
        *self.0.lock().unwrap()
    }
}

fn day(m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, m, d).unwrap()
}

fn ist(date: NaiveDate, h: u32, mi: u32, s: u32) -> DateTime<Tz> {
    Kolkata
        .from_local_datetime(&date.and_hms_opt(h, mi, s).unwrap())
        .unwrap()
}

fn trading_days(hours: Hours, from: NaiveDate, to: NaiveDate) -> Vec<NaiveDate> {
    let cal = calendar(hours);
    from.iter_days()
        .take_while(|d| *d <= to)
        .filter(|d| cal.is_trading_day(*d, Segment::Equity).unwrap())
        .collect()
}

/// Close times of the daily bars of every trading day in the range.
fn daily_closes(hours: Hours, from: NaiveDate, to: NaiveDate) -> Vec<DateTime<Tz>> {
    trading_days(hours, from, to)
        .into_iter()
        .map(|d| ist(d, hours.close.0, hours.close.1, 0))
        .collect()
}

/// (start, close) of every intraday bar of one session; the last one is cut at the session end.
fn session_bars(
    hours: Hours,
    date: NaiveDate,
    minutes: u32,
) -> Vec<(NaiveDateTime, NaiveDateTime)> {
    let end = date.and_time(NaiveTime::from_hms_opt(hours.close.0, hours.close.1, 0).unwrap());
    let mut start = date.and_time(NaiveTime::from_hms_opt(hours.open.0, hours.open.1, 0).unwrap());
    let mut bars = Vec::new();
    while start < end {
        let next = start + chrono::Duration::minutes(i64::from(minutes));
        bars.push((start, next.min(end)));
        start = next;
    }
    bars
}

fn local(t: NaiveDateTime) -> DateTime<Tz> {
    Kolkata.from_local_datetime(&t).unwrap()
}

// ---------------------------------------------------------------- fake Kite

#[derive(Clone)]
enum Fault {
    /// Replace the whole answer.
    Reply(ResponseTemplate),
    /// Put this row among the good rows of the answer, in place of any good row with its time.
    Row(Value),
}

#[derive(Default)]
struct Script {
    /// Bars whose START falls inside one of these (inclusive) windows are not sent.
    withheld: Vec<(NaiveDateTime, NaiveDateTime)>,
    /// Fault for the n-th distinct `from` asked for (0 = first chunk), retries included.
    fault: Option<(usize, Fault)>,
    chunks_seen: Vec<String>,
    /// Rows added to the n-th chunk's answer, after the good rows.
    extra_rows: Vec<(usize, Value)>,
}

#[derive(Clone)]
struct FakeKite {
    hours: Hours,
    clock: FakeClock,
    script: Arc<Mutex<Script>>,
}

fn query(req: &Request, name: &str) -> String {
    req.url
        .query_pairs()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

/// Kite takes `yyyy-mm-dd HH:MM:SS`; a bare date means the whole day.
fn parse_bound(text: &str, end: bool) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S")
        .ok()
        .or_else(|| {
            let date = NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?;
            if end {
                date.and_hms_opt(23, 59, 59)
            } else {
                date.and_hms_opt(0, 0, 0)
            }
        })
}

fn minutes_of(wire: &str) -> Option<u32> {
    match wire {
        "15minute" => Some(15),
        "60minute" => Some(60),
        _ => None,
    }
}

fn row(start: NaiveDateTime) -> Value {
    json!([
        start.format("%Y-%m-%dT%H:%M:%S+0530").to_string(),
        100.5,
        102.0,
        99.5,
        101.05,
        1000
    ])
}

fn candles_reply(rows: Vec<Value>) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .set_body_json(json!({"status": "success", "data": {"candles": rows}}))
}

impl Respond for FakeKite {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let raw_from = query(req, "from");
        let (Some(from), Some(to)) = (
            parse_bound(&raw_from, false),
            parse_bound(&query(req, "to"), true),
        ) else {
            return ResponseTemplate::new(400);
        };
        let wire = req.url.path().rsplit('/').next().unwrap_or_default();
        let now = self.clock.now_ist().naive_local();
        let mut script = self.script.lock().unwrap();
        if !script.chunks_seen.contains(&raw_from) {
            script.chunks_seen.push(raw_from.clone());
        }
        let chunk = script.chunks_seen.iter().position(|f| *f == raw_from);

        let mut rows = Vec::new();
        for date in trading_days(self.hours, from.date(), to.date()) {
            let starts: Vec<NaiveDateTime> = match minutes_of(wire) {
                // A daily bar is stamped 00:00 and is sent while the day is still running.
                None => vec![date.and_hms_opt(0, 0, 0).unwrap()],
                Some(n) => session_bars(self.hours, date, n)
                    .into_iter()
                    .map(|(s, _)| s)
                    .filter(|s| *s >= from && *s <= to)
                    .collect(),
            };
            for start in starts {
                let hidden = script
                    .withheld
                    .iter()
                    .any(|(a, b)| start >= *a && start <= *b);
                // Kite sends the still-forming bar, never a future one.
                if start <= now && !hidden {
                    rows.push(row(start));
                }
            }
        }
        rows.extend(
            script
                .extra_rows
                .iter()
                .filter(|(n, _)| Some(*n) == chunk)
                .map(|(_, r)| r.clone()),
        );
        match &script.fault {
            Some((n, fault)) if Some(*n) == chunk => match fault {
                Fault::Reply(reply) => reply.clone(),
                Fault::Row(bad) => {
                    // So a refusal is for the bad value, never for a repeated time.
                    rows.retain(|r| r[0] != bad[0]);
                    rows.insert(rows.len() / 2, bad.clone());
                    candles_reply(rows)
                }
            },
            _ => candles_reply(rows),
        }
    }
}

// ---------------------------------------------------------------- fake store

type Key = (String, Interval, bool, DateTime<Tz>);

#[derive(Default)]
struct MemStore {
    rows: Mutex<BTreeMap<Key, Candle>>,
    /// Every batch offered to `write_candles`, in order.
    writes: Mutex<Vec<Vec<Candle>>>,
    /// The write with this index (0 = first) fails and stores nothing.
    fail_write: Mutex<Option<usize>>,
    /// When set, `replace_candles` fails and changes nothing (slice 10b2b).
    fail_replace: Mutex<bool>,
    /// Every call to `replace_candles`: (range, batch). Fetch, resume and retry never add one.
    replaces: Mutex<Vec<(CandleRange, Vec<Candle>)>>,
}

impl MemStore {
    fn closes(&self) -> Vec<DateTime<Tz>> {
        self.rows.lock().unwrap().keys().map(|k| k.3).collect()
    }

    fn candles(&self) -> Vec<Candle> {
        self.rows.lock().unwrap().values().cloned().collect()
    }

    fn write_count(&self) -> usize {
        self.writes.lock().unwrap().len()
    }
}

impl CandleSink for MemStore {
    async fn write_candles(&self, symbol: &str, candles: &[Candle]) -> Result<u64, RepoError> {
        let index = {
            let mut writes = self.writes.lock().unwrap();
            writes.push(candles.to_vec());
            writes.len() - 1
        };
        if *self.fail_write.lock().unwrap() == Some(index) {
            return Err(RepoError::Conflict);
        }
        let mut rows = self.rows.lock().unwrap();
        for c in candles {
            let key = (
                symbol.to_owned(),
                c.interval(),
                c.adjusted(),
                c.close_time(),
            );
            rows.insert(key, c.clone());
        }
        Ok(candles.len() as u64)
    }

    /// Reference swap (slice 10b2b, AC-516): refuses an empty batch or any bar outside the
    /// range's symbol-interval-flag-window, else swaps in one step.
    async fn replace_candles(
        &self,
        range: &CandleRange,
        candles: &[Candle],
    ) -> Result<u64, RepoError> {
        self.replaces
            .lock()
            .unwrap()
            .push((range.clone(), candles.to_vec()));
        if candles.is_empty() || candles.iter().any(|c| !range.contains(c)) {
            return Err(RepoError::Conflict);
        }
        if *self.fail_replace.lock().unwrap() {
            return Err(RepoError::Other);
        }
        let mut rows = self.rows.lock().unwrap();
        rows.retain(|k, c| !(k.0 == range.symbol && range.contains(c)));
        for c in candles {
            rows.insert(
                (
                    range.symbol.clone(),
                    c.interval(),
                    c.adjusted(),
                    c.close_time(),
                ),
                c.clone(),
            );
        }
        Ok(candles.len() as u64)
    }
}

impl CandleSource for MemStore {
    async fn read_candles(&self, range: &CandleRange) -> Result<Vec<Candle>, RepoError> {
        Ok(self
            .rows
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, c)| k.0 == range.symbol && range.contains(c))
            .map(|(_, c)| c.clone())
            .collect())
    }

    async fn last_candle_ts(
        &self,
        symbol: &str,
        interval: Interval,
        adjusted: bool,
    ) -> Result<Option<DateTime<Tz>>, RepoError> {
        Ok(self
            .rows
            .lock()
            .unwrap()
            .keys()
            .filter(|k| k.0 == symbol && k.1 == interval && k.2 == adjusted)
            .map(|k| k.3)
            .max())
    }
}

// ---------------------------------------------------------------- rig

const SHIPPED: &str = include_str!("../../../../../../config/data.toml");

fn shipped() -> KiteSection {
    parse_str::<DataConfig>(SHIPPED).unwrap().kite.unwrap()
}

/// The shipped `[kite]` pointed at the mock, unpaced, 7-day chunks, no retries.
fn section(base: &str) -> KiteSection {
    let mut s = KiteSection {
        api_base: base.to_owned(),
        allowed_hosts: vec!["127.0.0.1".to_owned()],
        connect_timeout_secs: 10,
        request_timeout_secs: 10,
        historical_per_sec: 1000,
        default_per_sec: 1000,
        max_retries: 0,
        retry_base_ms: 10,
        retry_max_ms: 20,
        max_queued_requests: 64,
        ..shipped()
    };
    s.span_days.day = 7;
    s.span_days.min15 = 3;
    s.span_days.min60 = 30;
    // AC-504: small and different, so mixing the two up shows.
    s.bar_settle_secs.intraday = 5;
    s.bar_settle_secs.daily = 600;
    s
}

struct Rig {
    server: MockServer,
    kite: FakeKite,
    config: KiteSection,
    store: MemStore,
}

async fn rig_at(hours: Hours, now: DateTime<Tz>) -> Rig {
    let server = MockServer::start().await;
    let kite = FakeKite {
        hours,
        clock: FakeClock(Arc::new(Mutex::new(now))),
        script: Arc::default(),
    };
    Mock::given(wiremock::matchers::any())
        .respond_with(kite.clone())
        .mount(&server)
        .await;
    let config = section(&server.uri());
    Rig {
        server,
        kite,
        config,
        store: MemStore::default(),
    }
}

/// Fictional short session, "now" well after every range used with it.
async fn rig() -> Rig {
    rig_at(SHORT, ist(day(9, 15), 12, 0, 0)).await
}

fn request(interval: Interval, from: NaiveDate, to: NaiveDate) -> CandleRequest {
    CandleRequest {
        instrument_token: TOKEN,
        symbol: SYMBOL.to_owned(),
        interval,
        segment: Segment::Equity,
        kind: InstrumentKind::CashNonFno,
        from,
        to,
    }
}

fn daily(from: NaiveDate, to: NaiveDate) -> CandleRequest {
    request(Interval::Day, from, to)
}

/// Three 7-day chunks: Mon 3 Aug to Sun 23 Aug 2026, no fixture holiday.
fn three_weeks() -> CandleRequest {
    daily(day(8, 3), day(8, 23))
}

impl Rig {
    async fn fetch(&self, req: &CandleRequest) -> Result<CandleReport, CandleFetchError> {
        let client = KiteClient::build(&self.config, Scheme::LoopbackHttp).unwrap();
        let api_key = Secret::new(API_KEY.to_owned());
        let access_token = Secret::new(ACCESS.to_owned());
        let credentials = KiteCredentials {
            api_key: &api_key,
            access_token: &access_token,
        };
        let cal = calendar(self.kite.hours);
        tokio::time::timeout(
            Duration::from_secs(30),
            fetch_candles(
                &client,
                &self.config,
                credentials,
                &cal,
                &self.kite.clock,
                &self.store,
                req,
            ),
        )
        .await
        .expect("a fetch ends")
    }

    fn set_now(&self, now: DateTime<Tz>) {
        *self.kite.clock.0.lock().unwrap() = now;
    }

    fn withhold(&self, from: NaiveDateTime, to: NaiveDateTime) {
        self.kite.script.lock().unwrap().withheld.push((from, to));
    }

    fn withhold_days(&self, from: NaiveDate, to: NaiveDate) {
        self.withhold(
            from.and_hms_opt(0, 0, 0).unwrap(),
            to.and_hms_opt(23, 59, 59).unwrap(),
        );
    }

    fn fault(&self, chunk: usize, fault: Fault) {
        let mut script = self.kite.script.lock().unwrap();
        script.fault = Some((chunk, fault));
        script.chunks_seen.clear();
    }

    fn heal(&self) {
        let mut script = self.kite.script.lock().unwrap();
        script.fault = None;
        script.withheld.clear();
    }

    async fn requests(&self) -> Vec<Request> {
        self.server.received_requests().await.unwrap()
    }

    /// (from date, to date) of every request, in the order sent.
    async fn windows(&self) -> Vec<(NaiveDate, NaiveDate)> {
        self.requests()
            .await
            .iter()
            .map(|r| {
                let from = parse_bound(&query(r, "from"), false).expect("from is a Kite time");
                let to = parse_bound(&query(r, "to"), true).expect("to is a Kite time");
                (from.date(), to.date())
            })
            .collect()
    }
}

fn gap(from: DateTime<Tz>, to: DateTime<Tz>) -> CandleGap {
    CandleGap { from, to }
}

/// The chunk that failed and why.
fn chunk_error(
    result: Result<CandleReport, CandleFetchError>,
) -> (NaiveDate, NaiveDate, ChunkCause) {
    match result {
        Err(CandleFetchError::Chunk { from, to, cause }) => (from, to, cause),
        other => panic!("expected a failed chunk, got {other:?}"),
    }
}

// ---------------------------------------------------------------- AC-101

#[tokio::test]
async fn candle_fetch_limits_from_config() {
    let (from, to) = (day(8, 3), day(8, 22));
    let mut counts = Vec::new();
    for span in [7_u32, 30] {
        let mut rig = rig().await;
        rig.config.span_days.day = span;
        let report = rig.fetch(&daily(from, to)).await.unwrap();
        assert_eq!(report.gaps, Vec::new(), "span {span}");
        assert_eq!(
            rig.store.closes(),
            daily_closes(SHORT, from, to),
            "span {span}"
        );

        let windows = rig.windows().await;
        assert_eq!(windows.first().unwrap().0, from);
        assert_eq!(windows.last().unwrap().1, to);
        for (a, b) in &windows {
            assert!(
                a <= b && (*b - *a).num_days() <= i64::from(span),
                "{a}..{b}"
            );
        }
        for pair in windows.windows(2) {
            assert!(pair[1].0 > pair[0].0, "oldest chunk first: {windows:?}");
            assert!(
                pair[1].0 <= pair[0].1.succ_opt().unwrap(),
                "no day left between chunks: {windows:?}"
            );
        }
        for r in rig.requests().await {
            assert_eq!(r.method.as_str(), "GET");
            assert_eq!(r.url.path(), format!("/instruments/historical/{TOKEN}/day"));
            assert_eq!(
                r.headers.get("authorization").unwrap().to_str().unwrap(),
                format!("token {API_KEY}:{ACCESS}")
            );
        }
        counts.push(windows.len());
    }
    assert!(counts[0] >= 3, "20 days in 7-day chunks: {counts:?}");
    assert_eq!(counts[1], 1, "20 days fit one 30-day chunk: {counts:?}");
}

#[tokio::test]
async fn candle_fetch_limits_each_interval_reads_its_own_span_ac101() {
    // min15 = 3 days, every other span is far larger.
    let mut rig = rig().await;
    rig.config.span_days.day = 2000;
    rig.config.span_days.min60 = 400;
    let report = rig
        .fetch(&request(Interval::Min15, day(8, 3), day(8, 14)))
        .await
        .unwrap();
    assert_eq!(report.gaps, Vec::new());
    let windows = rig.windows().await;
    assert!(windows.len() >= 3, "12 days in 3-day chunks: {windows:?}");
    assert!(windows.iter().all(|(a, b)| (*b - *a).num_days() <= 3));
    for r in rig.requests().await {
        assert_eq!(
            r.url.path(),
            format!("/instruments/historical/{TOKEN}/15minute")
        );
    }
    // 16 bars of 15 minutes per fictional session, ten sessions.
    assert_eq!(rig.store.closes().len(), 160);
}

#[tokio::test]
async fn candle_fetch_limits_rate_paced_ac101() {
    let mut rig = rig().await;
    rig.config.historical_per_sec = 1;
    let started = Instant::now();
    rig.fetch(&three_weeks()).await.unwrap();
    let elapsed = started.elapsed();
    let calls = rig.requests().await.len();
    assert!(calls >= 3, "{calls}");
    let least = Duration::from_secs(calls as u64 - 1);
    assert!(elapsed >= least, "{calls} calls in {elapsed:?}");
}

#[tokio::test]
async fn candle_fetch_call_times_out_ac101() {
    let mut rig = rig().await;
    rig.config.request_timeout_secs = 1;
    rig.fault(
        0,
        Fault::Reply(candles_reply(Vec::new()).set_delay(Duration::from_secs(20))),
    );
    let started = Instant::now();
    let (_, _, cause) = chunk_error(rig.fetch(&three_weeks()).await);
    assert!(
        matches!(cause, ChunkCause::Kite(KiteError::Timeout)),
        "{cause:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(rig.store.closes().is_empty());
    assert_eq!(rig.requests().await.len(), 1);
}

/// The bounds live in the config loader (checklist L10): a limit the fetch uses cannot be zero or
/// absent in a loaded file, so there is nothing for code to default.
#[test]
fn candle_fetch_limits_bad_config_refused_ac101() {
    for (line, zero, key) in [
        ("\nday = 2000", "\nday = 0", "day"),
        ("\nmin15 = 200", "\nmin15 = 0", "min15"),
        (
            "\nhistorical_per_sec = 3",
            "\nhistorical_per_sec = 0",
            "historical_per_sec",
        ),
        (
            "\nrequest_timeout_secs = 20",
            "\nrequest_timeout_secs = 0",
            "request_timeout_secs",
        ),
    ] {
        assert!(SHIPPED.contains(line), "test bug: {line:?}");
        for replacement in [zero, ""] {
            let text = SHIPPED.replacen(line, replacement, 1);
            let error = parse_str::<DataConfig>(&text)
                .expect_err("refused")
                .to_string();
            assert!(error.contains(key), "{key}: {error}");
        }
    }
    let shipped = parse_str::<DataConfig>(SHIPPED).unwrap();
    assert!(shipped.verified_on.is_some() && !shipped.source.is_empty());
}

/// The flag is `kite.historical_adjusted`, never a literal; the store keys on it, so resume must
/// read with the same value.
#[tokio::test]
async fn candle_adjusted_flag_from_config() {
    let (from, to) = (day(8, 3), day(8, 23));
    let closes = daily_closes(SHORT, from, to);
    for flag in [true, false] {
        let mut rig = rig().await;
        rig.config.historical_adjusted = flag;
        rig.fetch(&daily(from, to)).await.unwrap();
        let stored = rig.store.candles();
        assert_eq!(stored.len(), closes.len(), "{flag}");
        assert!(stored.iter().all(|c| c.adjusted() == flag), "{flag}");

        // Same flag: resume finds those bars and does not ask for the whole range again.
        let calls = rig.requests().await.len();
        rig.fetch(&daily(from, to)).await.unwrap();
        assert!(
            rig.windows().await[calls..].iter().all(|(a, _)| *a > from),
            "resume reads with flag {flag}"
        );

        // Other flag: those bars do not count, so the whole range is fetched and kept apart.
        rig.config.historical_adjusted = !flag;
        let calls = rig.requests().await.len();
        rig.fetch(&daily(from, to)).await.unwrap();
        assert_eq!(
            rig.windows().await.get(calls).map(|w| w.0),
            Some(from),
            "bars stored as {flag} must not resume the other series"
        );
        let stored = rig.store.candles();
        for want in [flag, !flag] {
            let n = stored.iter().filter(|c| c.adjusted() == want).count();
            assert_eq!(n, closes.len(), "adjusted={want}");
        }
    }
}

#[test]
fn candle_adjusted_key_unverified_and_required_ac101() {
    const KEY: &str = "kite.historical_adjusted";
    const LINE: &str = "\nhistorical_adjusted = true";
    // Loading also proves the loader knows the key: an unknown `unverified` entry is refused.
    let config = parse_str::<DataConfig>(SHIPPED).unwrap();
    assert!(config.unverified.iter().any(|k| k == KEY), "until O13");
    assert!(config.kite.unwrap().historical_adjusted);

    assert!(SHIPPED.contains(LINE), "test bug: {LINE:?}");
    let off = SHIPPED.replacen(LINE, "\nhistorical_adjusted = false", 1);
    let off = parse_str::<DataConfig>(&off).unwrap();
    assert!(!off.kite.unwrap().historical_adjusted);

    // No default in code.
    let missing = SHIPPED.replacen(LINE, "", 1);
    let error = parse_str::<DataConfig>(&missing)
        .expect_err("refused")
        .to_string();
    assert!(error.contains("historical_adjusted"), "{error}");
}

#[tokio::test]
async fn candle_fetch_reversed_range_refused_ac101() {
    let rig = rig().await;
    let result = rig.fetch(&daily(day(8, 14), day(8, 3))).await;
    assert!(
        matches!(result, Err(CandleFetchError::InvalidRange)),
        "{result:?}"
    );
    assert_eq!(rig.requests().await.len(), 0);
    assert_eq!(rig.store.write_count(), 0);
}

// ---------------------------------------------------------------- AC-102

#[tokio::test]
async fn candle_resume_no_duplicates_drops_unclosed() {
    let (from, today) = (day(8, 3), day(8, 18));
    // One second before the fictional 14:00 close: today's bar is sent but still forming.
    let rig = rig_at(SHORT, ist(today, 13, 59, 59)).await;
    rig.fault(2, Fault::Row(row(today.and_hms_opt(13, 0, 0).unwrap())));
    let first = rig.fetch(&daily(from, today)).await.unwrap();
    assert_eq!(
        first.skipped_forming, 2,
        "today's bar and the row inside it"
    );
    let closed = daily_closes(SHORT, from, day(8, 17));
    assert_eq!(
        rig.store.closes(),
        closed,
        "close time is the session close"
    );
    assert_eq!(first.stored, closed.len() as u64);
    assert_eq!(first.gaps, Vec::new(), "a forming bar is not a gap");
    for batch in rig.store.writes.lock().unwrap().iter() {
        for c in batch {
            assert!(
                c.close_time() < ist(today, 14, 0, 0),
                "never offered to the sink"
            );
            assert_eq!(c.interval(), Interval::Day);
        }
    }
    let calls_before = rig.requests().await.len();

    // AC-504 replaces "close == now is stored": closed means close + settle <= now.
    rig.set_now(ist(today, 14, 10, 0));
    let second = rig.fetch(&daily(from, today)).await.unwrap();
    assert_eq!(rig.store.closes(), daily_closes(SHORT, from, today));
    assert_eq!(second.gaps, Vec::new());
    let resumed = &rig.windows().await[calls_before..];
    assert!(!resumed.is_empty());
    assert!(
        resumed.iter().all(|(a, _)| *a >= day(8, 17)),
        "resumes from the last stored bar, not the whole range: {resumed:?}"
    );

    // A third run with nothing new changes nothing.
    rig.fetch(&daily(from, today)).await.unwrap();
    assert_eq!(rig.store.closes(), daily_closes(SHORT, from, today));
}

#[tokio::test]
async fn candle_resume_drops_unclosed_intraday_short_last_bar_ac102() {
    let date = day(8, 3);
    let req = request(Interval::Min60, date, date);
    let all: Vec<DateTime<Tz>> = session_bars(REAL, date, 60)
        .into_iter()
        .map(|(_, close)| local(close))
        .collect();
    assert_eq!(all.last(), Some(&ist(date, 15, 30, 0)), "test bug");
    assert_eq!(all.len(), 7, "test bug");

    // (now, number of bars closed by then)
    for (now, closed) in [
        (ist(date, 12, 15, 4), 2),
        (ist(date, 12, 15, 5), 3),
        (ist(date, 15, 30, 4), 6),
        (ist(date, 15, 30, 5), 7),
    ] {
        let rig = rig_at(REAL, now).await;
        let report = rig.fetch(&req).await.unwrap();
        assert_eq!(rig.store.closes(), all[..closed], "at {now}");
        assert_eq!(report.gaps, Vec::new(), "later bars are not gaps at {now}");
    }

    // The bars dropped as unclosed arrive once they close, each once.
    let rig = rig_at(REAL, ist(date, 12, 20, 0)).await;
    rig.fetch(&req).await.unwrap();
    rig.set_now(ist(date, 16, 0, 0));
    rig.fetch(&req).await.unwrap();
    assert_eq!(rig.store.closes(), all);
}

#[tokio::test]
async fn candle_outside_requested_range_refused_ac102() {
    // Chunk 2 also returns a bar a month before, or three weeks after, anything asked for.
    for stray in [day(7, 1), day(9, 7)] {
        let rig = rig().await;
        rig.fault(1, Fault::Row(row(stray.and_hms_opt(0, 0, 0).unwrap())));
        let (from, _, cause) = chunk_error(rig.fetch(&three_weeks()).await);
        assert!(
            matches!(cause, ChunkCause::BadResponse { .. }),
            "{stray}: {cause:?}"
        );
        let windows = rig.windows().await;
        assert_eq!(windows.len(), 2);
        assert_eq!(from, windows[1].0);
        assert_eq!(
            rig.store.closes(),
            daily_closes(SHORT, day(8, 3), windows[0].1),
            "{stray}: only chunk 1 is stored"
        );
    }
}

#[tokio::test]
async fn candle_resume_earlier_history_never_silently_skipped_ac102() {
    let rig = rig().await;
    rig.fetch(&daily(day(8, 3), day(8, 14))).await.unwrap();
    let report = rig.fetch(&daily(day(7, 1), day(8, 14))).await.unwrap();
    let have = rig.store.closes();
    for close in daily_closes(SHORT, day(7, 1), day(8, 14)) {
        let reported = report.gaps.iter().any(|g| g.from <= close && close <= g.to);
        assert!(
            have.contains(&close) || reported,
            "{close} is neither stored nor reported"
        );
    }
}

// ---------------------------------------------------------------- AC-103

#[tokio::test]
async fn candle_gap_reported_never_filled() {
    let rig = rig().await;
    let (from, to) = (day(8, 3), day(8, 21));
    rig.withhold_days(day(8, 3), day(8, 4)); // start: Mon, Tue
    rig.withhold_days(day(8, 7), day(8, 10)); // middle: Fri and Mon, one range across a weekend
    rig.withhold_days(day(8, 20), day(8, 21)); // end: Thu, Fri
    let report = rig.fetch(&daily(from, to)).await.unwrap();
    let at = |d| ist(day(8, d), 14, 0, 0);
    assert_eq!(
        report.gaps,
        vec![gap(at(3), at(4)), gap(at(7), at(10)), gap(at(20), at(21))]
    );
    let missing = [3, 4, 7, 10, 20, 21].map(at);
    let expected: Vec<_> = daily_closes(SHORT, from, to)
        .into_iter()
        .filter(|c| !missing.contains(c))
        .collect();
    assert_eq!(rig.store.closes(), expected, "nothing filled in");
    assert_eq!(report.stored, expected.len() as u64);
    assert!(rig.store.candles().iter().all(|c| c.volume() == 1000));
}

#[tokio::test]
async fn candle_gap_reported_never_filled_intraday_ac103() {
    let rig = rig().await;
    let (d1, d2) = (day(8, 3), day(8, 4));
    let t = |d: NaiveDate, h, m| d.and_hms_opt(h, m, 0).unwrap();
    rig.withhold(t(d1, 10, 0), t(d1, 10, 15)); // start: first two bars
    rig.withhold(t(d1, 12, 0), t(d1, 12, 0)); // middle: one bar
    rig.withhold(t(d2, 13, 30), t(d2, 13, 45)); // end: last two bars
    let report = rig.fetch(&request(Interval::Min15, d1, d2)).await.unwrap();
    assert_eq!(
        report.gaps,
        vec![
            gap(ist(d1, 10, 15, 0), ist(d1, 10, 30, 0)),
            gap(ist(d1, 12, 15, 0), ist(d1, 12, 15, 0)),
            gap(ist(d2, 13, 45, 0), ist(d2, 14, 0, 0)),
        ]
    );
    assert_eq!(rig.store.closes().len(), 2 * 16 - 5);
}

#[tokio::test]
async fn candle_gap_empty_response_reports_whole_range_ac103() {
    let rig = rig().await;
    rig.withhold_days(day(8, 1), day(8, 31));
    let report = rig.fetch(&three_weeks()).await.unwrap();
    assert_eq!(report.stored, 0);
    assert!(rig.store.closes().is_empty());
    for close in daily_closes(SHORT, day(8, 3), day(8, 23)) {
        assert!(
            report.gaps.iter().any(|g| g.from <= close && close <= g.to),
            "{close} not reported: {:?}",
            report.gaps
        );
    }
}

#[tokio::test]
async fn candle_gap_not_reported_for_weekend_or_holiday_ac103() {
    let rig = rig().await;
    // Two weekends and the fixture holiday of Thu 12 Mar.
    let (from, to) = (day(3, 2), day(3, 20));
    let report = rig.fetch(&daily(from, to)).await.unwrap();
    assert_eq!(report.gaps, Vec::new());
    assert_eq!(rig.store.closes().len(), 14, "15 weekdays less one holiday");
}

#[tokio::test]
async fn candle_gap_interior_hole_still_reported_on_rerun_ac103() {
    let rig = rig().await;
    let req = daily(day(8, 3), day(8, 14));
    rig.withhold_days(day(8, 5), day(8, 6));
    let hole = gap(ist(day(8, 5), 14, 0, 0), ist(day(8, 6), 14, 0, 0));
    assert_eq!(rig.fetch(&req).await.unwrap().gaps, vec![hole.clone()]);
    assert_eq!(rig.fetch(&req).await.unwrap().gaps, vec![hole.clone()]);
    // Once Kite has the bars, each is either fetched or still reported.
    rig.heal();
    let report = rig.fetch(&req).await.unwrap();
    let have = rig.store.closes();
    assert!(
        report.gaps == vec![hole] && have.len() == 8
            || report.gaps.is_empty() && have == daily_closes(SHORT, day(8, 3), day(8, 14)),
        "{:?} with {} bars",
        report.gaps,
        have.len()
    );
}

#[tokio::test]
async fn candle_gap_uncovered_calendar_year_is_an_error_ac103() {
    let rig = rig().await;
    let from = NaiveDate::from_ymd_opt(2025, 12, 22).unwrap();
    let result = rig.fetch(&daily(from, day(1, 9))).await;
    assert!(
        matches!(
            result,
            Err(CandleFetchError::Calendar(CalendarError::OutOfRange(_)))
        ),
        "unknown trading days are never reported as no gap: {result:?}"
    );
    assert!(rig.store.closes().is_empty());
}

// ---------------------------------------------------------------- AC-104

#[tokio::test]
async fn candle_partial_chunk_not_committed() {
    let truncated = ResponseTemplate::new(200).set_body_raw(
        r#"{"status":"success","data":{"candles":[["2026-08-10T00:00:00+0530",100.5,"#,
        "application/json",
    );
    let high_below_low = json!(["2026-08-12T00:00:00+0530", 100.0, 99.0, 101.0, 100.0, 10]);
    for (name, fault, calls_for_chunk_2) in [
        ("http 500", Fault::Reply(ResponseTemplate::new(500)), 3),
        ("truncated body", Fault::Reply(truncated), 1),
        ("high below low", Fault::Row(high_below_low), 1),
    ] {
        let mut rig = rig().await;
        rig.config.max_retries = 2;
        rig.fault(1, fault);
        let (from, to, cause) = chunk_error(rig.fetch(&three_weeks()).await);
        match name {
            "http 500" => assert!(
                matches!(
                    cause,
                    ChunkCause::Kite(KiteError::Upstream { status: 500, .. })
                ),
                "{cause:?}"
            ),
            "truncated body" => assert!(
                matches!(
                    cause,
                    ChunkCause::Kite(KiteError::Decode { .. }) | ChunkCause::BadResponse { .. }
                ),
                "{cause:?}"
            ),
            _ => assert!(matches!(cause, ChunkCause::BadResponse { .. }), "{cause:?}"),
        }
        let windows = rig.windows().await;
        assert_eq!(windows.len(), 1 + calls_for_chunk_2, "{name}: no chunk 3");
        assert_eq!((from, to), windows[1], "{name}: the error names the range");
        let chunk_1 = daily_closes(SHORT, day(8, 3), windows[0].1);
        assert_eq!(rig.store.closes(), chunk_1, "{name}");
        assert_eq!(
            rig.store.write_count(),
            1,
            "{name}: one write per whole chunk"
        );

        // A rerun after the fault clears finishes the job, each bar once.
        rig.heal();
        let report = rig.fetch(&three_weeks()).await.unwrap();
        assert_eq!(report.gaps, Vec::new(), "{name}");
        assert_eq!(
            rig.store.closes(),
            daily_closes(SHORT, day(8, 3), day(8, 23)),
            "{name}"
        );
    }
}

#[tokio::test]
async fn candle_partial_chunk_one_write_per_chunk_ac104() {
    let rig = rig().await;
    rig.fetch(&three_weeks()).await.unwrap();
    let windows = rig.windows().await;
    let writes = rig.store.writes.lock().unwrap().clone();
    assert_eq!(writes.len(), windows.len());
    for (batch, (from, to)) in writes.iter().zip(windows) {
        assert!(!batch.is_empty());
        assert!(batch.iter().all(|c| {
            let d = c.close_time().date_naive();
            from <= d && d <= to
        }));
    }
}

#[tokio::test]
async fn candle_partial_chunk_sink_error_is_returned_ac104() {
    let rig = rig().await;
    *rig.store.fail_write.lock().unwrap() = Some(1);
    let (from, to, cause) = chunk_error(rig.fetch(&three_weeks()).await);
    assert!(
        matches!(cause, ChunkCause::Store(RepoError::Conflict)),
        "{cause:?}"
    );
    let windows = rig.windows().await;
    assert_eq!(windows.len(), 2, "stops at the failed write");
    assert_eq!((from, to), windows[1]);
    assert_eq!(
        rig.store.closes(),
        daily_closes(SHORT, day(8, 3), windows[0].1)
    );
}

#[tokio::test]
async fn candle_bad_row_refuses_whole_chunk_ac104() {
    let t = "2026-08-12T00:00:00+0530";
    // A well-formed row with an impossible value: the fetch itself must refuse it.
    let values = [
        ("zero price", json!([t, 0, 102.0, 0, 101.0, 10])),
        ("negative price", json!([t, -1.0, 102.0, -2.0, 101.0, 10])),
        ("high below low", json!([t, 100.0, 99.0, 101.0, 100.0, 10])),
        (
            "close above high",
            json!([t, 100.0, 102.0, 99.0, 103.0, 10]),
        ),
    ];
    // A row of the wrong shape: the JSON decoder may be the one that refuses it.
    let shapes = [
        ("missing column", json!([t, 100.0, 102.0, 99.0, 101.0])),
        (
            "bad time",
            json!(["yesterday", 100.0, 102.0, 99.0, 101.0, 10]),
        ),
        ("null price", json!([t, null, 102.0, 99.0, 101.0, 10])),
        ("null volume", json!([t, 100.0, 102.0, 99.0, 101.0, null])),
        ("negative volume", json!([t, 100.0, 102.0, 99.0, 101.0, -5])),
        ("huge price", json!([t, 100.0, 1e300, 99.0, 101.0, 10])),
        ("huge volume", json!([t, 100.0, 102.0, 99.0, 101.0, 1e30])),
    ];
    let cases = values
        .into_iter()
        .map(|(n, r)| (n, r, false))
        .chain(shapes.into_iter().map(|(n, r)| (n, r, true)));
    for (name, bad, shape) in cases {
        let rig = rig().await;
        rig.fault(1, Fault::Row(bad));
        let (_, _, cause) = chunk_error(rig.fetch(&three_weeks()).await);
        let decode = matches!(cause, ChunkCause::Kite(KiteError::Decode { .. }));
        assert!(
            matches!(cause, ChunkCause::BadResponse { .. }) || shape && decode,
            "{name}: {cause:?}"
        );
        let windows = rig.windows().await;
        assert_eq!(windows.len(), 2, "{name}");
        assert_eq!(
            rig.store.closes(),
            daily_closes(SHORT, day(8, 3), windows[0].1),
            "{name}: nothing of chunk 2"
        );
    }
}

#[tokio::test]
async fn candle_fetch_auth_failure_stops_ac104() {
    let mut rig = rig().await;
    rig.config.max_retries = 3;
    let refused = ResponseTemplate::new(403)
        .set_body_json(json!({"status": "error", "error_type": "TokenException"}));
    rig.fault(1, Fault::Reply(refused));
    let (_, _, cause) = chunk_error(rig.fetch(&three_weeks()).await);
    assert!(
        matches!(cause, ChunkCause::Kite(KiteError::LoginRequired)),
        "{cause:?}"
    );
    let windows = rig.windows().await;
    assert_eq!(windows.len(), 2, "no retry and no chunk 3");
    assert_eq!(
        rig.store.closes(),
        daily_closes(SHORT, day(8, 3), windows[0].1)
    );
    assert_eq!(rig.store.write_count(), 1);
}

#[tokio::test]
async fn candle_fetch_error_leaks_no_credentials_ac104() {
    for (status, kind) in [(403, "TokenException"), (500, "GeneralException")] {
        let rig = rig().await;
        let echo = ResponseTemplate::new(status).set_body_json(json!({
            "status": "error",
            "error_type": kind,
            "message": format!("token {API_KEY}:{ACCESS} rejected"),
        }));
        rig.fault(0, Fault::Reply(echo));
        let error = rig.fetch(&three_weeks()).await.expect_err("refused");
        for text in [format!("{error}"), format!("{error:?}")] {
            assert!(!text.contains(API_KEY), "{status}: {text}");
            assert!(!text.contains(ACCESS), "{status}: {text}");
        }
    }
}

/// A Kite-shaped answer: JSON numbers, `+0530` offsets, stamped with the bar's start.
#[tokio::test]
async fn candle_fetch_stores_exact_prices_ac104() {
    let rig = rig().await;
    let body = r#"{"status":"success","data":{"candles":[
        ["2026-08-03T00:00:00+0530",1234.05,1240.1,1230.95,1239.35,4294967306]
    ]}}"#;
    rig.fault(
        0,
        Fault::Reply(ResponseTemplate::new(200).set_body_raw(body, "application/json")),
    );
    rig.fetch(&daily(day(8, 3), day(8, 3))).await.unwrap();
    let stored = rig.store.candles();
    assert_eq!(stored.len(), 1);
    let c = &stored[0];
    let d = |s: &str| s.parse::<Decimal>().unwrap();
    assert_eq!(c.open(), d("1234.05"));
    assert_eq!(c.high(), d("1240.1"));
    assert_eq!(c.low(), d("1230.95"));
    assert_eq!(c.close(), d("1239.35"));
    assert_eq!(c.volume(), 4_294_967_306);
    assert_eq!(c.close_time(), ist(day(8, 3), 14, 0, 0));
    assert_eq!(
        rig.store.rows.lock().unwrap().keys().next().unwrap().0,
        SYMBOL,
        "the symbol is the caller's"
    );
}

mod special_sessions;
mod special_sessions_dev;
