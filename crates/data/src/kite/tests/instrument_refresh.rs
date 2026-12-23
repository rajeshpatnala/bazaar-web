//! LIVE slice 9b acceptance tests (AC-91, AC-92): the instrument download and the dated snapshot.
//! Written before the code. A mock server on 127.0.0.1 and an in-memory repo; no real Kite, no
//! `data/`, no `secrets/`. "Now" comes only from the fake `Clock`; network round trips run on the
//! REAL tokio clock.
//!
//! Wiring (developer): in `data/src/kite/mod.rs` add
//! `#[cfg(test)] #[path = "tests/instrument_refresh.rs"] mod instrument_refresh;` and add `flate2`
//! to `data/Cargo.toml` (these tests build gzip bodies with it).
//!
//! NAMES ASSUMED (the criteria give none), all in `crate::instruments`:
//! `refresh_instruments(&KiteClient, KiteCredentials, &R: InstrumentRepo, &dyn Clock, &ParseLimits)
//!  -> Result<RefreshReport, RefreshError>` with `RefreshReport { fetched_on: NaiveDate, written: u64,
//! index_rows: u64 }` (`Display` says "<n> index rows, not tradable"). `RefreshError` is
//! `std::error::Error + Debug + Display`; a cause is asserted by words in its `Display` (and its
//! `source()` chain), never by variant, so the developer may shape the enum freely. The download is
//! `GET /instruments`. `ParseLimits::max_bytes` is the DECOMPRESSED cap; the compressed cap is
//! `kite.max_response_bytes`; the timeout is `kite.request_timeout_secs`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::large_futures,
    clippy::unused_async,
    clippy::unused_async_trait_impl,
    clippy::format_push_string,
    clippy::single_char_pattern,
    clippy::items_after_statements
)]

use std::io::Write;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use bazaar_core::clock::Clock;
use bazaar_core::config::{DataConfig, KiteSection, parse_str};
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::{InstrumentRepo, RepoError, UpsertSummary};
use bazaar_core::secret::Secret;
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use chrono_tz::{Asia::Kolkata, Tz};
use flate2::Compression;
use flate2::write::GzEncoder;

use crate::instruments::{ParseLimits, refresh_instruments};
use crate::kite::client::{KiteClient, KiteCredentials, Scheme};
use crate::kite::test_server::{Mock, MockServer, ResponseTemplate, method, path, raw_server};

const KEY: &str = "KEY-sentinel-111";
const TOKEN: &str = "TOKEN-sentinel-222";
const HEADER: &str = "instrument_token,exchange_token,tradingsymbol,name,expiry,strike,\
                      tick_size,lot_size,instrument_type,segment,exchange,pad\n";

// ---------------------------------------------------------------- fakes and helpers

struct FakeClock(Mutex<DateTime<Tz>>);

impl FakeClock {
    fn at(now: DateTime<Tz>) -> Self {
        Self(Mutex::new(now))
    }
    fn set(&self, now: DateTime<Tz>) {
        *self.0.lock().unwrap() = now;
    }
}

impl Clock for FakeClock {
    fn now_ist(&self) -> DateTime<Tz> {
        *self.0.lock().unwrap()
    }
}

fn ist(day: u32, h: u32, m: u32) -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(2026, 12, day, h, m, 0).unwrap()
}

fn date(day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, day).unwrap()
}

#[derive(Default, Clone, PartialEq, Debug)]
struct State {
    master: Vec<Instrument>,
    snapshots: Vec<(NaiveDate, Instrument)>,
    imports: Vec<NaiveDate>,
}

/// In-memory repo: a whole-file replace with dated snapshots, like the SQLite store (AC-96).
/// `upsert_instruments` allows a same-day second import (as the store does); the refresh must
/// write only through `upsert_instruments_new_day`, which refuses a same-day import INSIDE the
/// write, under the one lock (AC-523).
#[derive(Default)]
struct FakeRepo {
    state: Mutex<State>,
    /// `Some(why)`: the next write is refused with this `InvalidArgument`, nothing changes.
    refuse: Mutex<Option<&'static str>>,
    /// `true`: the next write fails with `Other` (a read-only disk), nothing changes.
    fail: Mutex<bool>,
    writes: Mutex<u32>,
    /// Calls to the plain `upsert_instruments`: the refresh must never use it (always 0).
    plain_calls: Mutex<u32>,
}

impl FakeRepo {
    fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }
    fn plain_calls(&self) -> u32 {
        *self.plain_calls.lock().unwrap()
    }
    fn writes(&self) -> u32 {
        *self.writes.lock().unwrap()
    }
}

impl FakeRepo {
    fn write(
        &self,
        rows: &[Instrument],
        fetched_on: NaiveDate,
        new_day: bool,
    ) -> Result<UpsertSummary, RepoError> {
        *self.writes.lock().unwrap() += 1;
        if let Some(why) = self.refuse.lock().unwrap().take() {
            return Err(RepoError::InvalidArgument(why));
        }
        if std::mem::take(&mut *self.fail.lock().unwrap()) {
            return Err(RepoError::Other);
        }
        let mut s = self.state.lock().unwrap();
        if new_day && s.imports.contains(&fetched_on) {
            return Err(RepoError::InvalidArgument("same_day"));
        }
        let before = s.master.len() as u64;
        s.master = rows.to_vec();
        for r in rows {
            s.snapshots.retain(|(d, i)| {
                !(*d == fetched_on
                    && i.exchange == r.exchange
                    && i.tradingsymbol == r.tradingsymbol)
            });
            s.snapshots.push((fetched_on, r.clone()));
        }
        s.imports.push(fetched_on);
        Ok(UpsertSummary {
            written: rows.len() as u64,
            master_before: before,
            master_after: rows.len() as u64,
        })
    }
}

impl InstrumentRepo for FakeRepo {
    async fn upsert_instruments(
        &self,
        rows: &[Instrument],
        fetched_on: NaiveDate,
    ) -> Result<UpsertSummary, RepoError> {
        *self.plain_calls.lock().unwrap() += 1;
        self.write(rows, fetched_on, false)
    }
    async fn upsert_instruments_new_day(
        &self,
        rows: &[Instrument],
        fetched_on: NaiveDate,
    ) -> Result<UpsertSummary, RepoError> {
        self.write(rows, fetched_on, true)
    }
    async fn get(&self, e: &Exchange, sym: &str) -> Result<Option<Instrument>, RepoError> {
        let s = self.state.lock().unwrap();
        Ok(s.master
            .iter()
            .find(|i| &i.exchange == e && i.tradingsymbol == sym)
            .cloned())
    }
    async fn next_expiry(
        &self,
        _: &Exchange,
        _: &str,
        _: &InstrumentType,
        _: NaiveDate,
    ) -> Result<Option<NaiveDate>, RepoError> {
        Ok(None)
    }
    async fn is_cash_fno(&self, _: &str) -> Result<bool, RepoError> {
        Ok(false)
    }
    async fn last_fetched_on(&self) -> Result<Option<NaiveDate>, RepoError> {
        Ok(self.state.lock().unwrap().imports.iter().max().copied())
    }
    async fn ping(&self) -> Result<(), RepoError> {
        Ok(())
    }
}

fn shipped() -> KiteSection {
    let text = include_str!("../../../../../config/data.toml");
    parse_str::<DataConfig>(text).unwrap().kite.unwrap()
}

/// Local server, no retries (so one request is one request), the given caps and timeout.
fn cfg(base: &str, max_bytes: u64, timeout_secs: u32) -> KiteSection {
    KiteSection {
        api_base: base.to_owned(),
        allowed_hosts: vec!["127.0.0.1".to_owned()],
        connect_timeout_secs: timeout_secs,
        request_timeout_secs: timeout_secs,
        max_response_bytes: max_bytes,
        historical_per_sec: 1000,
        default_per_sec: 1000,
        max_retries: 0,
        retry_base_ms: 10,
        retry_max_ms: 10,
        max_queued_requests: 64,
        ..shipped()
    }
}

fn row(token: u64, sym: &str, lot: &str, tick: &str, segment: &str) -> String {
    format!("{token},{token},{sym},{sym},,0,{tick},{lot},EQ,{segment},NSE,\n")
}

fn good(token: u64, sym: &str) -> String {
    row(token, sym, "1", "0.05", "NSE")
}

fn csv(rows: &[String]) -> String {
    format!("{HEADER}{}", rows.concat())
}

fn gzip_with(level: Compression, bytes: &[u8]) -> Vec<u8> {
    let mut e = GzEncoder::new(Vec::new(), level);
    e.write_all(bytes).unwrap();
    e.finish().unwrap()
}

fn gz(text: &str) -> Vec<u8> {
    gzip_with(Compression::default(), text.as_bytes())
}

/// A csv of exactly `len` bytes: two good rows, the `pad` column of the last row grown to fit.
fn csv_of_len(len: usize) -> String {
    let base = csv(&[good(1, "AAA"), good(2, "BBB")]);
    assert!(len > base.len());
    let mut s = base.trim_end().to_owned();
    s.push_str(&"x".repeat(len - s.len() - 1));
    s.push('\n');
    assert_eq!(s.len(), len);
    s
}

async fn serve(reply: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .respond_with(reply)
        .mount(&server)
        .await;
    server
}

fn ok_body(body: Vec<u8>) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_bytes(body)
}

struct Rig {
    client: KiteClient,
    key: Secret,
    token: Secret,
    repo: FakeRepo,
    clock: FakeClock,
}

impl Rig {
    fn new(config: &KiteSection) -> Self {
        Self {
            client: KiteClient::build(config, Scheme::LoopbackHttp).unwrap(),
            key: Secret::new(KEY.into()),
            token: Secret::new(TOKEN.into()),
            repo: FakeRepo::default(),
            clock: FakeClock::at(ist(11, 10, 0)),
        }
    }

    async fn run(&self, limits: &ParseLimits) -> Result<crate::instruments::RefreshReport, String> {
        let creds = KiteCredentials {
            api_key: &self.key,
            access_token: &self.token,
        };
        let r = refresh_instruments(&self.client, creds, &self.repo, &self.clock, limits).await;
        // Every successful refresh wrote only through `upsert_instruments_new_day`.
        if r.is_ok() {
            assert_eq!(self.repo.plain_calls(), 0, "refresh used the plain upsert");
        }
        r.map_err(|e| {
            // Never a secret in any error text (Display, Debug, or the source chain).
            let mut all = format!("{e} || {e:?}");
            let mut src = std::error::Error::source(&e);
            while let Some(s) = src {
                all.push_str(&format!(" || {s} || {s:?}"));
                src = s.source();
            }
            assert!(
                !all.contains(KEY) && !all.contains(TOKEN),
                "secret leaked: {all}"
            );
            assert!(!all.contains("authorization"), "header echoed: {all}");
            format!("{e} || {all}").to_lowercase()
        })
    }
}

/// A rig on a server that serves `body`, with a first successful refresh on the 11th done.
async fn rig_with_master(body: Vec<u8>, max_bytes: u64) -> (Rig, MockServer) {
    let server = serve(ok_body(body)).await;
    let rig = Rig::new(&cfg(&server.uri(), max_bytes, 10));
    rig.run(&ParseLimits::default()).await.unwrap();
    assert_eq!(rig.repo.state().master.len(), 2, "setup: master of two");
    (rig, server)
}

fn assert_says(err: &str, words: &[&str]) {
    for w in words {
        assert!(err.contains(w), "error should say `{w}`, got: {err}");
    }
}

const BIG: u64 = 1 << 20;

// ---------------------------------------------------------------- AC-91: the happy path

#[tokio::test]
async fn ac91_good_file_replaces_master_and_counts_index_rows() {
    let body = csv(&[
        good(1, "AAA"),
        // An INDICES row is dropped by name BEFORE validation, even malformed (lot 0, tick 0).
        row(900, "NIFTY 50", "0", "0", "INDICES"),
        good(2, "BBB"),
        row(901, "BANK\u{7}X", "0", "0", "INDICES"),
    ]);
    let server = serve(ok_body(gz(&body))).await;
    let rig = Rig::new(&cfg(&server.uri(), BIG, 10));
    let report = rig.run(&ParseLimits::default()).await.unwrap();
    assert_eq!(report.index_rows, 2);
    assert_eq!(report.written, 2);
    assert!(report.to_string().contains("2 index rows, not tradable"));
    let s = rig.repo.state();
    let names: Vec<_> = s.master.iter().map(|i| i.tradingsymbol.as_str()).collect();
    assert_eq!(names, ["AAA", "BBB"], "index rows are not in the master");
    let reqs = server.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].url.path(), "/instruments");
}

#[tokio::test]
async fn ac91_same_shape_row_that_is_not_indices_is_refused() {
    // Exactly the malformed index row above, but segment NSE: refused, not dropped.
    let body = csv(&[good(1, "AAA"), row(900, "NIFTY", "0", "0", "NSE")]);
    let server = serve(ok_body(gz(&body))).await;
    let rig = Rig::new(&cfg(&server.uri(), BIG, 10));
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["row 2"]);
    assert_eq!(rig.repo.state(), State::default());
}

// ---------------------------------------------------------------- AC-91: one bad row refuses the whole file

/// `(case, rows, row number, rule words)`: each bad row sits AFTER a good one and BEFORE another.
fn bad_row_cases() -> Vec<(&'static str, String, &'static str, &'static str)> {
    let sandwich = |bad: String| csv(&[good(1, "AAA"), bad, good(3, "CCC")]);
    vec![
        (
            "zero lot",
            sandwich(row(2, "BBB", "0", "0.05", "NSE")),
            "row 2",
            "nonpositivelot",
        ),
        (
            "zero tick",
            sandwich(row(2, "BBB", "1", "0", "NSE")),
            "row 2",
            "nonpositivetick",
        ),
        (
            "bad expiry",
            sandwich(row(2, "BBB", "1", "0.05", "NSE").replace(",,0,", ",2026-13-45,0,")),
            "row 2",
            "malformeddate",
        ),
        (
            "control char in symbol",
            sandwich(row(2, "B\u{7}B", "1", "0.05", "NSE")),
            "row 2",
            "controlcharacter",
        ),
        (
            "control char in name",
            sandwich("2,2,BBB,B\u{1b}B,,0,0.05,1,EQ,NSE,NSE,\n".to_owned()),
            "row 2",
            "controlcharacter",
        ),
        ("duplicate", sandwich(good(1, "AAA")), "row 2", "duplicate"),
        (
            "truncated last row",
            format!("{HEADER}{}{}", good(1, "AAA"), "2,2,BBB,BBB,,0,0.0"),
            "row 2",
            "truncated",
        ),
    ]
}

#[tokio::test]
async fn ac91_one_bad_row_refuses_the_whole_file_naming_row_and_rule() {
    for (case, body, row_no, rule) in bad_row_cases() {
        // Old master of two symbols (AAA, BBB) is in place; the bad file must leave it as it was.
        let old = csv(&[good(1, "AAA"), good(2, "BBB")]);
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/instruments"))
            .respond_with(ok_body(gz(&old)))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/instruments"))
            .respond_with(ok_body(gz(&body)))
            .mount(&server)
            .await;
        let rig = Rig::new(&cfg(&server.uri(), BIG, 10));
        rig.run(&ParseLimits::default()).await.unwrap();
        let before = rig.repo.state();
        rig.clock.set(ist(12, 10, 0));
        let err = rig.run(&ParseLimits::default()).await.unwrap_err();
        assert_says(&err, &[row_no, rule]);
        assert_eq!(
            rig.repo.state(),
            before,
            "{case}: master and snapshots unchanged"
        );
        assert_eq!(
            rig.repo.writes(),
            1,
            "{case}: the store was never written to"
        );
    }
}

#[tokio::test]
async fn instrument_refresh_keeps_old_master_on_bad_file() {
    // Each broken body keeps the old master row for row and names its cause.
    let good_body = gz(&csv(&[good(1, "AAA"), good(2, "BBB")]));
    let mut cut = good_body.clone();
    cut.truncate(cut.len() - 10);
    let mut bad_crc = good_body.clone();
    let n = bad_crc.len();
    bad_crc[n - 8] ^= 0xff;
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("truncated gzip", cut, "gzip"),
        ("flipped crc", bad_crc, "gzip"),
        ("not gzip", b"<html>nope</html>".to_vec(), "gzip"),
        ("empty body", Vec::new(), "gzip"),
        ("gzip of nothing useful", gz(""), "header"),
    ];
    for (case, body, cause) in cases {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/instruments"))
            .respond_with(ok_body(good_body.clone()))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/instruments"))
            .respond_with(ok_body(body))
            .mount(&server)
            .await;
        let rig = Rig::new(&cfg(&server.uri(), BIG, 10));
        rig.run(&ParseLimits::default()).await.unwrap();
        let before = rig.repo.state();
        rig.clock.set(ist(12, 10, 0));
        let err = rig.run(&ParseLimits::default()).await.unwrap_err();
        assert_says(&err, &[cause]);
        assert_eq!(rig.repo.state(), before, "{case}");
    }
}

// ---------------------------------------------------------------- AC-91: caps

#[tokio::test]
async fn ac91_compressed_cap_boundary_exactly_at_cap_passes_one_over_refuses() {
    // Stored (uncompressed) gzip grows linearly with the pad, so a pad can be found whose gzip is
    // exactly `target` bytes.
    let target = 700usize;
    let mut found = None;
    let base_len = csv(&[good(1, "AAA"), good(2, "BBB")]).len();
    for len in base_len + 1..=target {
        let g = gzip_with(Compression::none(), csv_of_len(len).as_bytes());
        if g.len() == target {
            found = Some(g);
            break;
        }
    }
    let body = found.expect("a gzip of exactly the target size");
    let server = serve(ok_body(body.clone())).await;
    let at = Rig::new(&cfg(&server.uri(), target as u64, 10));
    at.run(&ParseLimits::default()).await.unwrap();
    assert_eq!(at.repo.state().master.len(), 2, "exactly at the cap passes");

    let over = Rig::new(&cfg(&server.uri(), target as u64 - 1, 10));
    let err = over.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &[&format!("exceeds {} bytes", target - 1)]);
    assert_eq!(over.repo.state(), State::default());
}

#[tokio::test]
async fn ac91_oversize_body_without_content_length_stops_reading_at_the_cap() {
    // No Content-Length, connection held open after a 64 KiB body: the cap (1 KiB) must end the
    // read long before the server lets go.
    let junk = "z".repeat(64 * 1024);
    let reply = format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{junk}");
    let base = raw_server(reply, 8000);
    let rig = Rig::new(&cfg(&base, 1024, 20));
    let started = Instant::now();
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["exceeds 1024 bytes"]);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "read stopped at the cap"
    );
    assert_eq!(rig.repo.state(), State::default());
}

#[tokio::test]
async fn ac91_content_length_over_the_cap_is_refused_whatever_the_body() {
    // A declared 10 MiB with a 1 KiB cap; only a few bytes are ever sent.
    let reply = "HTTP/1.1 200 OK\r\nContent-Length: 10485760\r\n\r\nabc".to_owned();
    let base = raw_server(reply, 8000);
    let rig = Rig::new(&cfg(&base, 1024, 20));
    let started = Instant::now();
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["exceeds 1024 bytes"]);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(rig.repo.state(), State::default());
}

#[tokio::test]
async fn ac91_gzip_bomb_is_refused_at_the_decompressed_cap() {
    // About 2 MiB of one letter squeezes into a few KiB, under the compressed cap.
    let bomb = gz(&csv_of_len(2 * 1024 * 1024));
    assert!(bomb.len() < 8 * 1024, "setup: the bomb is small");
    let server = serve(ok_body(bomb)).await;
    let rig = Rig::new(&cfg(&server.uri(), BIG, 10));
    let limits = ParseLimits {
        max_bytes: 64 * 1024,
        ..ParseLimits::default()
    };
    let started = Instant::now();
    let err = rig.run(&limits).await.unwrap_err();
    assert_says(&err, &["decompressed"]);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(rig.repo.state(), State::default());
}

#[tokio::test]
async fn ac91_decompressed_cap_boundary_exactly_at_cap_passes_one_over_refuses() {
    let n = 4096usize;
    let server = serve(ok_body(gz(&csv_of_len(n)))).await;
    let limits = |max_bytes| ParseLimits {
        max_bytes,
        ..ParseLimits::default()
    };
    let at = Rig::new(&cfg(&server.uri(), BIG, 10));
    at.run(&limits(n)).await.unwrap();
    assert_eq!(at.repo.state().master.len(), 2, "exactly at the cap passes");

    let over = Rig::new(&cfg(&server.uri(), BIG, 10));
    let err = over.run(&limits(n - 1)).await.unwrap_err();
    assert_says(&err, &["decompressed"]);
    assert_eq!(over.repo.state(), State::default());
}

// ---------------------------------------------------------------- AC-91: timeout, redirect, status

#[tokio::test]
async fn ac91_a_stalled_download_times_out_naming_timeout_and_keeps_the_master() {
    let old = gz(&csv(&[good(1, "AAA"), good(2, "BBB")]));
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .respond_with(ok_body(old.clone()))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .respond_with(ok_body(old).set_delay(Duration::from_secs(4)))
        .mount(&server)
        .await;
    let rig = Rig::new(&cfg(&server.uri(), BIG, 1));
    rig.run(&ParseLimits::default()).await.unwrap();
    let before = rig.repo.state();
    rig.clock.set(ist(12, 10, 0));
    let started = Instant::now();
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["timed out"]);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "the configured 1 s timeout applied"
    );
    assert_eq!(rig.repo.state(), before);
}

#[tokio::test]
async fn ac91_a_redirect_is_refused_not_followed() {
    // A second server stands for "another host / plain http": it must never be asked.
    let elsewhere = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ok_body(gz(&csv(&[good(1, "AAA")]))))
        .mount(&elsewhere)
        .await;
    for status in [301, 302, 307] {
        let to = format!("{}/instruments", elsewhere.uri());
        let server =
            serve(ResponseTemplate::new(status).insert_header("Location", to.as_str())).await;
        let rig = Rig::new(&cfg(&server.uri(), BIG, 10));
        let err = rig.run(&ParseLimits::default()).await.unwrap_err();
        assert_says(&err, &["redirect", &status.to_string()]);
        assert_eq!(rig.repo.state(), State::default(), "{status}");
    }
    assert!(
        elsewhere.received_requests().await.unwrap().is_empty(),
        "the redirect target was never contacted"
    );
}

#[tokio::test]
async fn ac91_a_non_200_keeps_the_master_and_never_echoes_the_token() {
    for status in [403u16, 500, 429] {
        let server =
            serve(ResponseTemplate::new(status).set_body_string(format!("{KEY} {TOKEN}"))).await;
        let rig = Rig::new(&cfg(&server.uri(), BIG, 10));
        // `run` also asserts no secret in any error text.
        let err = rig.run(&ParseLimits::default()).await.unwrap_err();
        assert_says(&err, &[&status.to_string()]);
        assert_eq!(rig.repo.state(), State::default(), "{status}");
    }
}

#[tokio::test]
async fn ac91_every_error_path_hides_secrets_and_the_url_query() {
    // The bad-file, bad-gzip, over-cap and store-refusal paths all run through `Rig::run`, which
    // asserts neither the api key, the token nor the header name appears in any error text.
    let server = serve(ok_body(gz(&csv(&[good(1, "AAA"), good(1, "AAA")])))).await;
    let rig = Rig::new(&cfg(&server.uri(), BIG, 10));
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["duplicate"]);
    assert!(
        !err.contains("?") && !err.contains("http://127.0.0.1"),
        "url echoed: {err}"
    );
}

// ---------------------------------------------------------------- AC-91 / AC-92: the store

#[tokio::test]
async fn ac91_a_store_refusal_keeps_the_master_and_names_the_cause() {
    let (rig, _server) = rig_with_master(gz(&csv(&[good(1, "AAA"), good(2, "BBB")])), BIG).await;
    let before = rig.repo.state();
    rig.clock.set(ist(12, 10, 0));
    *rig.repo.refuse.lock().unwrap() = Some("rows_dropped_today");
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["rows_dropped_today"]);
    assert!(!err.contains("master unavailable"), "{err}");
    assert_eq!(rig.repo.state(), before);
}

#[tokio::test]
async fn ac92_a_failed_snapshot_write_keeps_everything_and_does_not_use_up_the_day() {
    let (rig, _server) = rig_with_master(gz(&csv(&[good(1, "AAA"), good(2, "BBB")])), BIG).await;
    let before = rig.repo.state();
    rig.clock.set(ist(12, 10, 0));
    *rig.repo.fail.lock().unwrap() = true;
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["store"]);
    assert_eq!(
        rig.repo.state(),
        before,
        "no partial snapshot, master unchanged"
    );
    // A failed refresh, a bad file or a store failure never burns the day: a retry succeeds.
    let report = rig.run(&ParseLimits::default()).await.unwrap();
    assert_eq!(report.fetched_on, date(12));
    assert_eq!(rig.repo.state().imports, [date(11), date(12)]);
}

#[tokio::test]
async fn ac92_a_bad_file_does_not_use_up_the_day() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .respond_with(ok_body(gz(&csv(&[
            good(1, "AAA"),
            row(2, "BBB", "0", "0.05", "NSE"),
        ]))))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .respond_with(ok_body(gz(&csv(&[good(1, "AAA"), good(2, "BBB")]))))
        .mount(&server)
        .await;
    let rig = Rig::new(&cfg(&server.uri(), BIG, 10));
    rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_eq!(rig.repo.state(), State::default());
    let report = rig.run(&ParseLimits::default()).await.unwrap();
    assert_eq!(report.fetched_on, date(11));
}

// ---------------------------------------------------------------- AC-92: dated snapshots

#[tokio::test]
#[allow(clippy::similar_names)]
async fn instrument_refresh_keeps_dated_snapshots() {
    let day1 = csv(&[good(1, "AAA"), good(2, "BBB"), good(3, "CCC")]);
    let day2 = csv(&[good(1, "AAA"), good(2, "BBB"), good(4, "DDD")]);
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .respond_with(ok_body(gz(&day1)))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .respond_with(ok_body(gz(&day2)))
        .mount(&server)
        .await;
    let rig = Rig::new(&cfg(&server.uri(), BIG, 10));

    // As-of from the Clock (re-signed for AC-524: the early-morning cases moved after the shipped
    // 08:30 ready time): 03:30 UTC on the 12th is 09:00 IST on the 12th.
    rig.clock.set(
        Utc.with_ymd_and_hms(2026, 12, 12, 3, 30, 0)
            .unwrap()
            .with_timezone(&Kolkata),
    );
    let first = rig.run(&ParseLimits::default()).await.unwrap();
    assert_eq!(first.fetched_on, date(12));
    let after_first = rig.repo.state();
    assert_eq!(after_first.imports, [date(12)]);
    assert_eq!(after_first.snapshots.len(), 3);

    // A second refresh the same IST day (23:59 IST) is refused naming that cause, and writes
    // nothing: not even a call to the store.
    rig.clock.set(ist(12, 23, 59));
    let writes = rig.repo.writes();
    let requests = server.received_requests().await.unwrap().len();
    assert_eq!(requests, 1, "setup: one download so far");
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["same day"]);
    assert_eq!(rig.repo.state(), after_first, "first snapshot untouched");
    assert_eq!(rig.repo.writes(), writes, "no write attempted");
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        requests,
        "refused before the download: zero new requests"
    );

    // The next IST day (09:00 on the 13th, after the ready time) succeeds; the earlier snapshot
    // is identical.
    rig.clock.set(ist(13, 9, 0));
    let second = rig.run(&ParseLimits::default()).await.unwrap();
    assert_eq!(second.fetched_on, date(13));
    let s = rig.repo.state();
    let on = |d: u32| -> Vec<String> {
        s.snapshots
            .iter()
            .filter(|(f, _)| *f == date(d))
            .map(|(_, i)| i.tradingsymbol.clone())
            .collect()
    };
    let old: Vec<_> = after_first
        .snapshots
        .iter()
        .map(|(_, i)| i.tradingsymbol.clone())
        .collect();
    assert_eq!(on(12), old, "the 12th's snapshot is exactly as written");
    assert!(
        after_first
            .snapshots
            .iter()
            .all(|x| s.snapshots.contains(x)),
        "no earlier snapshot row deleted or changed"
    );
    assert_eq!(on(13), ["AAA", "BBB", "DDD"]);

    // Replace, not upsert: CCC left the master but is still readable in the 12th's snapshot.
    let master: Vec<_> = s.master.iter().map(|i| i.tradingsymbol.as_str()).collect();
    assert_eq!(master, ["AAA", "BBB", "DDD"]);
    assert!(on(12).contains(&"CCC".to_owned()));
    assert_eq!(s.imports, [date(12), date(13)]);
}

// ---------------------------------------------------------------- AC-91/AC-92: reviewer gaps

#[tokio::test]
async fn ac91_a_file_with_no_tradable_rows_never_wipes_the_master() {
    // Only INDICES rows under a valid header, and a header-only file: both parse cleanly to zero
    // tradable rows, so only an explicit empty-file refusal keeps the master from being wiped.
    let bodies = [
        (
            "indices only",
            csv(&[
                row(900, "NIFTY 50", "0", "0", "INDICES"),
                row(901, "BANKNIFTY", "0", "0", "INDICES"),
            ]),
        ),
        ("header only", csv(&[])),
    ];
    for (case, body) in bodies {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/instruments"))
            .respond_with(ok_body(gz(&csv(&[good(1, "AAA"), good(2, "BBB")]))))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/instruments"))
            .respond_with(ok_body(gz(&body)))
            .mount(&server)
            .await;
        let rig = Rig::new(&cfg(&server.uri(), BIG, 10));
        rig.run(&ParseLimits::default()).await.unwrap();
        let before = rig.repo.state();
        let writes = rig.repo.writes();
        rig.clock.set(ist(12, 10, 0));
        let err = rig.run(&ParseLimits::default()).await.unwrap_err();
        assert_says(&err, &["empty"]);
        assert!(!err.contains("master unavailable"), "{case}: {err}");
        assert_eq!(
            rig.repo.state(),
            before,
            "{case}: master, snapshots and imports unchanged"
        );
        assert_eq!(rig.repo.writes(), writes, "{case}: no write attempted");
        assert_eq!(
            rig.repo.last_fetched_on().await.unwrap(),
            Some(date(11)),
            "{case}"
        );
    }
}

#[tokio::test]
async fn ac91_a_plain_body_cut_at_a_row_boundary_is_refused_naming_truncation() {
    // The seed comes from a first server; the cut body from a raw server that promises more
    // bytes (Content-Length) than it sends and then closes. The cut falls on a row boundary, so
    // every received row parses: only the length check can catch it.
    let (seeded, _server) = rig_with_master(gz(&csv(&[good(1, "AAA"), good(2, "BBB")])), BIG).await;
    let before = seeded.repo.state();
    let full = csv(&[
        good(1, "AAA"),
        good(2, "BBB"),
        good(3, "CCC"),
        good(4, "DDD"),
    ]);
    let cut = csv(&[good(1, "AAA"), good(2, "BBB")]);
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{cut}",
        full.len()
    );
    let base = raw_server(reply, 200);
    let mut rig = Rig::new(&cfg(&base, BIG, 10));
    rig.repo = seeded.repo;
    rig.clock.set(ist(12, 10, 0));
    let writes = rig.repo.writes();
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["truncat"]);
    assert!(!err.contains("master unavailable"), "{err}");
    assert_eq!(
        rig.repo.state(),
        before,
        "master, snapshots and imports unchanged"
    );
    assert_eq!(rig.repo.writes(), writes, "no write attempted");
}

#[tokio::test]
async fn ac92_a_clock_moved_back_before_the_latest_import_is_refused_naming_fetched_on() {
    let (rig, _server) = rig_with_master(gz(&csv(&[good(1, "AAA"), good(2, "BBB")])), BIG).await;
    let before = rig.repo.state();
    assert_eq!(before.imports, [date(11)]);
    let writes = rig.repo.writes();
    // The Clock now reads the 10th: a snapshot must never be back-dated before the 11th's.
    rig.clock.set(ist(10, 10, 0));
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["fetched_on"]);
    assert!(
        !err.contains("same day"),
        "a different rule from the same-day refusal: {err}"
    );
    assert_eq!(
        rig.repo.state(),
        before,
        "no back-dated snapshot, master unchanged"
    );
    assert_eq!(rig.repo.writes(), writes, "no write attempted");
}

#[tokio::test]
async fn ac91_a_gzip_cut_exactly_at_its_trailer_is_refused_naming_gzip_truncation() {
    // The last 8 bytes (CRC32 and ISIZE) are missing, the deflate data is whole: the rows
    // decompress cleanly, so only the trailer check stops a master that dropped held symbols.
    let full = gz(&csv(&[good(1, "AAA"), good(2, "BBB"), good(3, "CCC")]));
    let mut cut = full.clone();
    cut.truncate(full.len() - 8);
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .respond_with(ok_body(gz(&csv(&[good(1, "AAA"), good(2, "BBB")]))))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .respond_with(ok_body(cut))
        .mount(&server)
        .await;
    let rig = Rig::new(&cfg(&server.uri(), BIG, 10));
    rig.run(&ParseLimits::default()).await.unwrap();
    let before = rig.repo.state();
    let writes = rig.repo.writes();
    rig.clock.set(ist(12, 10, 0));
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["gzip", "truncat"]);
    assert_eq!(
        rig.repo.state(),
        before,
        "master, snapshots and imports unchanged"
    );
    assert_eq!(rig.repo.writes(), writes, "no write attempted");
}

#[tokio::test]
async fn ac91_a_small_declared_content_length_does_not_let_a_larger_body_through() {
    // The server declares 10 bytes and then sends 64 KiB. Only the declared 10 bytes may be
    // taken as the body (never the extra), and 10 bytes are no gzip file: refused naming gzip.
    let extra = "z".repeat(64 * 1024);
    let reply =
        format!("HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n{extra}");
    let base = raw_server(reply, 200);
    let rig = Rig::new(&cfg(&base, 1024, 10));
    let started = Instant::now();
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["gzip"]);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(rig.repo.state(), State::default());
    assert_eq!(rig.repo.writes(), 0);
}

#[tokio::test]
#[allow(clippy::similar_names)]
async fn instrument_refresh_two_at_once_one_wins() {
    // Two refreshes at once on one IST day, each against its own slow server serving a different
    // file. Both pass the early same-day check (nothing imported yet) and are in flight together;
    // the same-day refusal must hold inside the write (`upsert_instruments_new_day`).
    let file_a = csv(&[good(1, "AAA"), good(2, "BBB")]);
    let file_b = csv(&[good(3, "CCC"), good(4, "DDD"), good(5, "EEE")]);
    let slow = |file: &str| ok_body(gz(file)).set_delay(Duration::from_millis(600));
    let server_a = serve(slow(&file_a)).await;
    let server_b = serve(slow(&file_b)).await;
    let rig_a = Rig::new(&cfg(&server_a.uri(), BIG, 10));
    let rig_b = Rig::new(&cfg(&server_b.uri(), BIG, 10));
    let limits = ParseLimits::default();
    fn creds(r: &Rig) -> KiteCredentials<'_> {
        KiteCredentials {
            api_key: &r.key,
            access_token: &r.token,
        }
    }
    let (ra, rb) = tokio::join!(
        refresh_instruments(
            &rig_a.client,
            creds(&rig_a),
            &rig_a.repo,
            &rig_a.clock,
            &limits
        ),
        // The same repo and the same Clock: one master, one day.
        refresh_instruments(
            &rig_b.client,
            creds(&rig_b),
            &rig_a.repo,
            &rig_a.clock,
            &limits
        ),
    );
    let (winner_syms, loser) = match (ra, rb) {
        (Ok(report), Err(e)) => {
            assert_eq!(report.fetched_on, date(11));
            (vec!["AAA", "BBB"], e.to_string().to_lowercase())
        }
        (Err(e), Ok(report)) => {
            assert_eq!(report.fetched_on, date(11));
            (vec!["CCC", "DDD", "EEE"], e.to_string().to_lowercase())
        }
        (Ok(_), Ok(_)) => panic!("both refreshes succeeded: the second overwrote the first"),
        (Err(a), Err(b)) => panic!("neither succeeded: {a} / {b}"),
    };
    assert_says(&loser, &["same day"]);
    assert_eq!(rig_a.repo.plain_calls(), 0, "refresh used the plain upsert");
    let s = rig_a.repo.state();
    assert_eq!(s.imports, [date(11)], "imported once");
    let master: Vec<_> = s.master.iter().map(|i| i.tradingsymbol.as_str()).collect();
    assert_eq!(
        master, winner_syms,
        "the master is the winner's file, row for row"
    );
    let snap: Vec<_> = s
        .snapshots
        .iter()
        .map(|(_, i)| i.tradingsymbol.as_str())
        .collect();
    assert_eq!(
        snap, winner_syms,
        "the day's snapshot is the winner's file, row for row"
    );
}

#[tokio::test]
async fn instrument_refresh_loses_to_an_import_made_during_its_download() {
    // Rows for the direct import come from a throwaway rig (one symbol, ZZZ).
    let other_server = serve(ok_body(gz(&csv(&[good(9, "ZZZ")])))).await;
    let other = Rig::new(&cfg(&other_server.uri(), BIG, 10));
    other.run(&ParseLimits::default()).await.unwrap();
    let direct_rows = other.repo.state().master;
    assert_eq!(direct_rows.len(), 1);

    // The refresh passes the early check (nothing imported), then spends 600 ms downloading.
    let slow =
        ok_body(gz(&csv(&[good(1, "AAA"), good(2, "BBB")]))).set_delay(Duration::from_millis(600));
    let server = serve(slow).await;
    let rig = Rig::new(&cfg(&server.uri(), BIG, 10));
    let limits = ParseLimits::default();
    let creds = KiteCredentials {
        api_key: &rig.key,
        access_token: &rig.token,
    };
    let (refreshed, direct) = tokio::join!(
        refresh_instruments(&rig.client, creds, &rig.repo, &rig.clock, &limits),
        async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            rig.repo
                .upsert_instruments_new_day(&direct_rows, date(11))
                .await
        },
    );
    direct.unwrap();
    let err = refreshed.unwrap_err().to_string().to_lowercase();
    assert_says(&err, &["same day"]);
    let s = rig.repo.state();
    assert_eq!(s.imports, [date(11)], "only the direct import");
    let master: Vec<_> = s.master.iter().map(|i| i.tradingsymbol.as_str()).collect();
    assert_eq!(master, ["ZZZ"]);
    let snap: Vec<_> = s
        .snapshots
        .iter()
        .map(|(_, i)| i.tradingsymbol.as_str())
        .collect();
    assert_eq!(snap, ["ZZZ"]);
    assert_eq!(rig.repo.plain_calls(), 0);
}

// ================================================================ slice 9b2 (AC-524..AC-526)
//
// NAMES ASSUMED (9b2): the ready time is `KiteSection.instruments_ready_after_ist`, a string
// "HH:MM" under `[kite]` in `config/data.toml` (key `kite.instruments_ready_after_ist`), read at
// config load (a bad value is a `parse_str::<DataConfig>` error naming the key). The refresh gets
// it through the `KiteClient` built from that section: `refresh_instruments`' signature is
// unchanged. The causes are asserted by their words: `before_publish`, `stale_file`, and for a
// plain-CSV body the existing "gzip file is not valid". The tests set the key by editing the TOML
// text, so the field's Rust type does not matter.

const READY_LINE: &str = "instruments_ready_after_ist";

/// The shipped `data.toml` with the ready-time line replaced (`None`: the line removed).
fn data_toml_with_ready(value: Option<&str>) -> String {
    let text = include_str!("../../../../../config/data.toml");
    let mut out = String::new();
    let mut seen = false;
    for line in text.lines() {
        if line.trim_start().starts_with(READY_LINE) {
            seen = true;
            if let Some(v) = value {
                out.push_str(&format!("{READY_LINE} = \"{v}\"\n"));
            }
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    assert!(
        seen,
        "config/data.toml must carry `{READY_LINE}` under [kite]"
    );
    out
}

fn cfg_ready(base: &str, ready: &str) -> KiteSection {
    let kite = parse_str::<DataConfig>(&data_toml_with_ready(Some(ready)))
        .unwrap()
        .kite
        .unwrap();
    KiteSection {
        api_base: base.to_owned(),
        allowed_hosts: vec!["127.0.0.1".to_owned()],
        connect_timeout_secs: 10,
        request_timeout_secs: 10,
        max_response_bytes: BIG,
        historical_per_sec: 1000,
        default_per_sec: 1000,
        max_retries: 0,
        retry_base_ms: 10,
        retry_max_ms: 10,
        max_queued_requests: 64,
        ..kite
    }
}

fn ist_s(day: u32, h: u32, m: u32, s: u32) -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(2026, 12, day, h, m, s).unwrap()
}

fn utc(day: u32, h: u32, m: u32, s: u32) -> DateTime<Tz> {
    Utc.with_ymd_and_hms(2026, 12, day, h, m, s)
        .unwrap()
        .with_timezone(&Kolkata)
}

/// A derivative row (NFO future) with the given expiry (ISO date).
fn fut(token: u64, sym: &str, expiry: &str) -> String {
    format!("{token},{token},{sym},{sym},{expiry},0,0.05,50,FUT,NFO-FUT,NFO,\n")
}

// NOTE: this test pins the UNVERIFIED "08:30" placeholder on purpose. Whoever closes owner input
// O17 (the real publish time) must edit it here, in the same change that updates config/data.toml.
#[test]
fn ac524_shipped_config_carries_the_key_as_an_unverified_placeholder() {
    let text = include_str!("../../../../../config/data.toml");
    let line = text
        .lines()
        .find(|l| l.trim_start().starts_with(READY_LINE))
        .expect("key present");
    assert!(
        line.contains("\"08:30\""),
        "UNVERIFIED placeholder 08:30: {line}"
    );
    let unverified = text
        .split("unverified = [")
        .nth(1)
        .unwrap()
        .split(']')
        .next()
        .unwrap();
    assert!(
        unverified.contains("kite.instruments_ready_after_ist"),
        "the key stays in `unverified` until O17"
    );
    assert!(text.contains("O17"), "the note names owner input O17");
    parse_str::<DataConfig>(text).unwrap();
}

#[test]
fn ac524_ready_time_key_missing_or_malformed_is_config_error() {
    let bad: [(&str, Option<&str>); 7] = [
        ("absent", None),
        ("empty", Some("")),
        ("blank", Some("  ")),
        ("12 hour clock", Some("8:30pm")),
        ("hour out of range", Some("25:99")),
        ("minute out of range", Some("08:60")),
        ("not a time", Some("abc")),
    ];
    for (what, v) in bad {
        let err = parse_str::<DataConfig>(&data_toml_with_ready(v))
            .map(|_| ())
            .expect_err(what);
        let text = format!("{err} || {err:?}");
        assert!(
            text.contains(READY_LINE),
            "{what}: the config error names the key, got: {text}"
        );
        assert!(
            !text.contains("before_publish"),
            "{what}: a config error, not a refresh refusal"
        );
    }
    for ok in ["00:00", "08:30", "23:59"] {
        parse_str::<DataConfig>(&data_toml_with_ready(Some(ok)))
            .unwrap_or_else(|e| panic!("{ok} is a valid ready time: {e}"));
    }
}

#[test]
fn ac524_no_literal_ready_time_in_refresh_code() {
    let code = include_str!("../../instruments/refresh.rs");
    let code = code.split("#[cfg(test)]").next().unwrap();
    for lit in ["08:30", "8:30", "from_hms_opt(8", "(8, 30"] {
        assert!(!code.contains(lit), "literal time `{lit}` in refresh.rs");
    }
}

#[tokio::test]
async fn refresh_before_publish_time_is_refused_and_keeps_the_day() {
    let first = gz(&csv(&[good(1, "AAA"), good(2, "BBB")]));
    let later = gz(&csv(&[good(1, "AAA"), good(5, "EEE")]));
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .respond_with(ok_body(first))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .respond_with(ok_body(later))
        .mount(&server)
        .await;
    let rig = Rig::new(&cfg_ready(&server.uri(), "08:30"));
    rig.run(&ParseLimits::default()).await.unwrap(); // the 11th, 10:00: after the ready time
    let before = rig.repo.state();
    let writes = rig.repo.writes();
    assert_eq!(server.received_requests().await.unwrap().len(), 1);

    // Early on the 12th: midnight, 00:01, 00:30 IST (19:00 UTC on the 11th), 06:00 and one
    // second before the ready time. Each is refused naming `before_publish`, before any request.
    let early = [
        ist_s(12, 0, 0, 0),
        ist_s(12, 0, 1, 0),
        utc(11, 19, 0, 0),
        ist_s(12, 6, 0, 0),
        ist_s(12, 8, 29, 59),
    ];
    for now in early {
        rig.clock.set(now);
        let err = rig.run(&ParseLimits::default()).await.unwrap_err();
        assert_says(&err, &["before_publish"]);
        assert!(!err.contains("same day"), "not the same-day rule: {err}");
        assert_eq!(
            rig.repo.state(),
            before,
            "master, snapshots, last_fetched_on as they were"
        );
        assert_eq!(rig.repo.writes(), writes, "no store call");
        assert_eq!(
            server.received_requests().await.unwrap().len(),
            1,
            "{now}: refused before any request is sent"
        );
    }
    assert_eq!(rig.repo.state().imports, [date(11)]);

    // The day was not used up: a later refresh the same IST day succeeds.
    rig.clock.set(ist(12, 9, 0));
    let report = rig.run(&ParseLimits::default()).await.unwrap();
    assert_eq!(report.fetched_on, date(12));
    assert_eq!(rig.repo.state().imports, [date(11), date(12)]);
}

#[tokio::test]
async fn refresh_before_publish_time_on_the_first_ever_refresh_writes_nothing() {
    let server = serve(ok_body(gz(&csv(&[good(1, "AAA")])))).await;
    let rig = Rig::new(&cfg_ready(&server.uri(), "08:30"));
    rig.clock.set(ist_s(11, 8, 29, 59));
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["before_publish"]);
    assert_eq!(rig.repo.state(), State::default());
    assert_eq!(rig.repo.writes(), 0);
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn refresh_at_exactly_ready_time_is_allowed() {
    // Inclusive boundary, on the IST time of day (not UTC): 03:00 UTC is 08:30 IST.
    let server = serve(ok_body(gz(&csv(&[good(1, "AAA")])))).await;
    let rig = Rig::new(&cfg_ready(&server.uri(), "08:30"));
    rig.clock.set(utc(11, 2, 59, 59));
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["before_publish"]);
    rig.clock.set(utc(11, 3, 0, 0));
    let report = rig.run(&ParseLimits::default()).await.unwrap();
    assert_eq!(report.fetched_on, date(11));
    assert_eq!(rig.repo.state().master.len(), 1);
}

#[tokio::test]
async fn ac524_changing_the_configured_time_moves_the_cutoff() {
    for (ready, refused_at, allowed_at) in [
        ("10:30", Some(ist_s(11, 10, 29, 59)), ist_s(11, 10, 30, 0)),
        ("00:00", None, ist_s(11, 0, 0, 0)),
        ("23:59", Some(ist_s(11, 23, 58, 59)), ist_s(11, 23, 59, 0)),
    ] {
        let server = serve(ok_body(gz(&csv(&[good(1, "AAA")])))).await;
        let rig = Rig::new(&cfg_ready(&server.uri(), ready));
        if let Some(at) = refused_at {
            rig.clock.set(at);
            let err = rig.run(&ParseLimits::default()).await.unwrap_err();
            assert_says(&err, &["before_publish"]);
            assert!(
                server.received_requests().await.unwrap().is_empty(),
                "{ready}"
            );
        }
        rig.clock.set(allowed_at);
        rig.run(&ParseLimits::default())
            .await
            .unwrap_or_else(|e| panic!("{ready}: {e}"));
    }
}

// ---- AC-525: stale file

#[tokio::test]
async fn refresh_file_with_expired_contract_is_refused_as_stale() {
    let mut rows = vec![good(1, "AAA"), fut(500, "OLDFUT", "2026-12-11")];
    rows.extend((10..40).map(|n| fut(n, &format!("FUT{n}"), "2026-12-31")));
    let stale = csv(&rows);
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .respond_with(ok_body(gz(&csv(&[good(1, "AAA"), good(2, "BBB")]))))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .respond_with(ok_body(gz(&stale)))
        .mount(&server)
        .await;
    let rig = Rig::new(&cfg_ready(&server.uri(), "08:30"));
    rig.run(&ParseLimits::default()).await.unwrap(); // the 11th
    let before = rig.repo.state();
    let writes = rig.repo.writes();

    // ONE row expired (the 11th) among 31 valid rows, on the 12th: the whole file is refused.
    rig.clock.set(ist(12, 10, 0));
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["stale_file"]);
    assert!(!err.contains("row 2"), "not a parse refusal: {err}");
    assert_eq!(
        rig.repo.state(),
        before,
        "master, snapshots, last_fetched_on unchanged"
    );
    assert_eq!(rig.repo.writes(), writes, "refused before the write");
}

#[tokio::test]
async fn refresh_stale_refusal_does_not_use_up_the_day() {
    let mut rows = vec![fut(500, "OLDFUT", "2026-12-11"), good(1, "AAA")];
    rows.extend((10..20).map(|n| fut(n, &format!("FUT{n}"), "2026-12-31")));
    let fixed = gz(&csv(&[good(1, "AAA"), fut(10, "FUT10", "2026-12-31")]));
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .respond_with(ok_body(gz(&csv(&rows))))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .respond_with(ok_body(fixed))
        .mount(&server)
        .await;
    let rig = Rig::new(&cfg_ready(&server.uri(), "08:30"));
    rig.clock.set(ist(12, 10, 0));
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["stale_file"]);
    assert_eq!(rig.repo.state(), State::default());
    rig.clock.set(ist(12, 15, 0));
    let report = rig.run(&ParseLimits::default()).await.unwrap();
    assert_eq!(report.fetched_on, date(12));
    assert_eq!(rig.repo.state().imports, [date(12)]);
}

#[tokio::test]
async fn refresh_accepts_expiry_equal_to_today_and_ignores_non_derivative_rows() {
    // Expiry equal to the IST date is not stale; equity rows (no expiry) never trigger it.
    let body = csv(&[
        good(1, "AAA"),
        fut(2, "TODAYFUT", "2026-12-12"),
        fut(3, "LATERFUT", "2027-01-28"),
    ]);
    let server = serve(ok_body(gz(&body))).await;
    let rig = Rig::new(&cfg_ready(&server.uri(), "08:30"));
    rig.clock.set(ist(12, 10, 0));
    let report = rig.run(&ParseLimits::default()).await.unwrap();
    assert_eq!(report.written, 3);

    // One day later the same file is stale: TODAYFUT's expiry is now yesterday.
    let server = serve(ok_body(gz(&body))).await;
    let rig = Rig::new(&cfg_ready(&server.uri(), "08:30"));
    rig.clock.set(ist(13, 10, 0));
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["stale_file"]);
    assert_eq!(rig.repo.state(), State::default());
}

#[tokio::test]
async fn ac525_stale_check_uses_the_clock_ist_date_not_utc() {
    // Ready time "00:00" so a refresh can run just after midnight IST. 19:00 UTC on the 11th is
    // 00:30 IST on the 12th: an expiry of the 11th is expired by the IST date (a UTC date would
    // call it today and pass); an expiry of the 12th is today and passes.
    let stale = csv(&[good(1, "AAA"), fut(2, "OLD", "2026-12-11")]);
    let server = serve(ok_body(gz(&stale))).await;
    let rig = Rig::new(&cfg_ready(&server.uri(), "00:00"));
    rig.clock.set(utc(11, 19, 0, 0));
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["stale_file"]);
    assert_eq!(rig.repo.state(), State::default());

    let today = csv(&[good(1, "AAA"), fut(2, "TODAY", "2026-12-12")]);
    let server = serve(ok_body(gz(&today))).await;
    let rig = Rig::new(&cfg_ready(&server.uri(), "00:00"));
    rig.clock.set(utc(11, 19, 0, 0));
    let report = rig.run(&ParseLimits::default()).await.unwrap();
    assert_eq!(report.fetched_on, date(12));
}

// ---- AC-526: gzip asked for explicitly, no second decode path

#[tokio::test]
async fn instrument_refresh_asks_for_gzip() {
    let server = serve(ok_body(gz(&csv(&[good(1, "AAA")])))).await;
    let rig = Rig::new(&cfg_ready(&server.uri(), "08:30"));
    rig.run(&ParseLimits::default()).await.unwrap();
    let reqs = server.received_requests().await.unwrap();
    assert_eq!(reqs.len(), 1);
    let accept = reqs[0]
        .headers
        .get("accept-encoding")
        .map(|v| v.to_str().unwrap().to_ascii_lowercase())
        .expect("Accept-Encoding sent");
    assert!(accept.contains("gzip"), "asks for gzip, got: {accept}");

    // A plain-CSV body is still refused as gzip invalid; nothing written, no second request
    // (no fallback decode).
    let plain = csv(&[good(1, "AAA"), good(2, "BBB")]);
    let server = serve(ok_body(plain.into_bytes())).await;
    let rig = Rig::new(&cfg_ready(&server.uri(), "08:30"));
    let err = rig.run(&ParseLimits::default()).await.unwrap_err();
    assert_says(&err, &["gzip", "not valid"]);
    assert!(!err.contains("truncated"), "invalid, not cut short: {err}");
    assert_eq!(rig.repo.state(), State::default());
    assert_eq!(rig.repo.writes(), 0);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}
