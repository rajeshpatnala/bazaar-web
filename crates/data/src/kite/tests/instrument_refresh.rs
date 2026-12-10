//! LIVE slice 9 acceptance tests (AC-91, AC-92): download, check, then replace the master.
//! Mock servers on 127.0.0.1 and temp dirs only. Wire in from `kite/mod.rs`:
//! `#[cfg(test)] #[path = "tests/instrument_refresh.rs"] mod instrument_refresh_acceptance;`
#![allow(clippy::unwrap_used, clippy::panic)]

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bazaar_core::clock::Clock;
use bazaar_core::config::{DataConfig, KiteSection, parse_str};
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType, RejectReason};
use bazaar_core::ports::{InstrumentRepo, RepoError, UpsertSummary};
use bazaar_core::secret::Secret;
use chrono::{DateTime, NaiveDate, TimeZone};
use chrono_tz::Asia::Kolkata;
use chrono_tz::Tz;

use super::client::Scheme;
use super::test_server::{Mock, MockServer, ResponseTemplate, header, method, path, raw_server};
use super::{KiteClient, KiteCredentials, KiteError};
use crate::instruments::{
    KiteInstrumentSource, ParseError, ParseLimits, RefreshError, RefreshSummary, parse_instruments,
    refresh_instruments,
};

const KEY: &str = "KEY-canary-111";
const TOKEN: &str = "TOKEN-canary-222";
const CAP: u64 = 64 * 1024;

const GOOD: &[u8] = include_bytes!("../../../../../fixtures/data/instruments_good.csv");
const GOOD_GZ: &[u8] = include_bytes!("../../../../../fixtures/data/instruments_good.csv.gz");
const CUT_GZ: &[u8] = include_bytes!("../../../../../fixtures/data/instruments_cut_trailer.csv.gz");
const BAD_CRC_GZ: &[u8] = include_bytes!("../../../../../fixtures/data/instruments_bad_crc.csv.gz");
const BAD_LEN_GZ: &[u8] =
    include_bytes!("../../../../../fixtures/data/instruments_bad_length.csv.gz");
/// About 1 KiB that unpacks to about 1 MiB.
const BOMB_GZ: &[u8] = include_bytes!("../../../../../fixtures/data/instruments_bomb.csv.gz");

struct At(DateTime<Tz>);
impl Clock for At {
    fn now_ist(&self) -> DateTime<Tz> {
        self.0
    }
}

fn at(day: u32, hour: u32) -> At {
    At(Kolkata.with_ymd_and_hms(2031, 1, day, hour, 0, 0).unwrap())
}

fn date(day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2031, 1, day).unwrap()
}

/// The master as a list of batches, so "nothing was written" is exact.
#[derive(Default)]
struct Repo {
    writes: Mutex<Vec<(Vec<Instrument>, NaiveDate)>>,
    fail: bool,
}

impl Repo {
    fn writes(&self) -> Vec<(Vec<Instrument>, NaiveDate)> {
        self.writes.lock().unwrap().clone()
    }
}

impl InstrumentRepo for Repo {
    async fn upsert_instruments(
        &self,
        rows: &[Instrument],
        fetched_on: NaiveDate,
    ) -> Result<UpsertSummary, RepoError> {
        if self.fail {
            return Err(RepoError::Unavailable);
        }
        self.writes
            .lock()
            .unwrap()
            .push((rows.to_vec(), fetched_on));
        Ok(UpsertSummary {
            written: rows.len() as u64,
        })
    }
    async fn get(&self, _: &Exchange, _: &str) -> Result<Option<Instrument>, RepoError> {
        Ok(None)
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
        Ok(self.writes().last().map(|w| w.1))
    }
    async fn ping(&self) -> Result<(), RepoError> {
        Ok(())
    }
}

fn config(base: &str) -> KiteSection {
    let text = include_str!("../../../../../config/data.toml");
    KiteSection {
        api_base: base.to_owned(),
        allowed_hosts: vec!["127.0.0.1".to_owned()],
        connect_timeout_secs: 10,
        request_timeout_secs: 10,
        max_response_bytes: CAP,
        max_retries: 0,
        retry_base_ms: 1,
        retry_max_ms: 2,
        ..parse_str::<DataConfig>(text).unwrap().kite.unwrap()
    }
}

async fn refresh_with(
    config: &KiteSection,
    repo: &Repo,
    snapshots: &Path,
    clock: &At,
    limits: &ParseLimits,
) -> Result<RefreshSummary, RefreshError> {
    let client = KiteClient::build(config, Scheme::LoopbackHttp).unwrap();
    let (api_key, access_token) = (Secret::new(KEY.into()), Secret::new(TOKEN.into()));
    let source = KiteInstrumentSource {
        client: &client,
        credentials: KiteCredentials {
            api_key: &api_key,
            access_token: &access_token,
        },
    };
    refresh_instruments(&source, repo, snapshots, clock, limits).await
}

async fn serve(response: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .respond_with(response)
        .mount(&server)
        .await;
    server
}

fn ok(body: &[u8]) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_bytes(body.to_vec())
}

/// Every file under `dir`, with its bytes, sorted. A missing directory is empty.
fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<_> = entries
        .map(|e| e.unwrap().path())
        .map(|p| {
            let bytes = std::fs::read(&p).unwrap();
            (p, bytes)
        })
        .collect();
    out.sort();
    out
}

fn rows(csv: &[u8]) -> Vec<Instrument> {
    let parsed = parse_instruments(csv, &ParseLimits::default()).unwrap();
    assert_eq!(parsed.report.rejected, 0);
    parsed.instruments
}

/// A master seeded by one good refresh on day 6.
struct Seeded {
    tmp: tempfile::TempDir,
    repo: Repo,
}

impl Seeded {
    async fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let repo = Repo::default();
        let server = serve(ok(GOOD)).await;
        refresh_with(
            &config(&server.uri()),
            &repo,
            &tmp.path().join("snapshots"),
            &at(6, 10),
            &ParseLimits::default(),
        )
        .await
        .unwrap();
        Self { tmp, repo }
    }

    fn dir(&self) -> PathBuf {
        self.tmp.path().join("snapshots")
    }

    /// Run a refresh that must fail, and prove master and snapshots are as before.
    async fn refused(&self, config: &KiteSection, limits: &ParseLimits) -> RefreshError {
        let (writes, snapshots) = (self.repo.writes(), files(&self.dir()));
        let error = refresh_with(config, &self.repo, &self.dir(), &at(7, 10), limits)
            .await
            .expect_err("the refresh must refuse");
        assert_eq!(self.repo.writes(), writes, "master changed after {error:?}");
        assert_eq!(
            files(&self.dir()),
            snapshots,
            "snapshots changed after {error:?}"
        );
        error
    }

    async fn refused_reply(&self, response: ResponseTemplate) -> RefreshError {
        let server = serve(response).await;
        self.refused(&config(&server.uri()), &ParseLimits::default())
            .await
    }
}

fn with_row(row: &str) -> Vec<u8> {
    let mut body = GOOD.to_vec();
    body.extend_from_slice(row.as_bytes());
    body
}

/// Data rows are numbered from 1, header not counted: a row appended to GOOD is row 6.
fn assert_row_refused(error: RefreshError, row: u64, reason: RejectReason) {
    let text = error.to_string();
    assert!(text.contains(&format!("row {row}")), "{text}");
    match error {
        RefreshError::InvalidRow {
            row: got_row,
            reason: got_reason,
        } => assert_eq!((got_row, got_reason), (row, reason)),
        other => panic!("expected InvalidRow, got {other:?}"),
    }
}

#[tokio::test]
async fn ac91_plain_csv_download_replaces_the_master_with_every_row() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repo::default();
    let server = MockServer::start().await;
    let auth = format!("token {KEY}:{TOKEN}");
    Mock::given(method("GET"))
        .and(path("/instruments"))
        .and(header("Authorization", auth.as_str()))
        .respond_with(ok(GOOD))
        .expect(1)
        .mount(&server)
        .await;
    let summary = refresh_with(
        &config(&server.uri()),
        &repo,
        &tmp.path().join("snapshots"),
        &at(6, 10),
        &ParseLimits::default(),
    )
    .await
    .unwrap();
    assert_eq!(summary.written, 5);
    assert_eq!(summary.as_of, date(6));
    assert_eq!(repo.writes(), vec![(rows(GOOD), date(6))]);
}

#[tokio::test]
async fn instrument_refresh_keeps_old_master_on_bad_file() {
    let seeded = Seeded::new().await;

    let bad_rows = [
        (
            "9,9,A,A,0,,0,0,1,EQ,NSE,NSE\n",
            RejectReason::NonPositiveTick,
        ),
        (
            "9,9,A,A,0,,0,0.05,0,EQ,NSE,NSE\n",
            RejectReason::NonPositiveLot,
        ),
        (
            "9,9,A,A,0,,0,0.05,1,FUT,NFO-FUT,NFO\n",
            RejectReason::InvalidExpiry,
        ),
        (
            "9,9,A,A,0,2031-13-40,0,0.05,1,FUT,NFO-FUT,NFO\n",
            RejectReason::MalformedDate,
        ),
        (
            "1001,4,TESTEQ,TEST EQUITY,0,,0,0.05,1,EQ,NSE,NSE\n",
            RejectReason::Duplicate,
        ),
        // The last row cut with no newline: the valid prefix must not be written.
        ("9,9,A,A,0,,0,0.05,1,EQ,NSE,NS", RejectReason::Truncated),
    ];
    for (row, reason) in bad_rows {
        let error = seeded.refused_reply(ok(&with_row(row))).await;
        assert_row_refused(error, 6, reason);
    }

    // A bad row ahead of the good ones is named by its own number.
    let text = std::str::from_utf8(GOOD).unwrap();
    let first_bad = text.replacen('\n', "\n9,9,A,A,0,,0,0.05,0,EQ,NSE,NSE\n", 1);
    let error = seeded.refused_reply(ok(first_bad.as_bytes())).await;
    assert_row_refused(error, 1, RejectReason::NonPositiveLot);

    let error = seeded
        .refused_reply(ok(b"instrument_token,name\n1,x\n"))
        .await;
    assert!(
        matches!(
            error,
            RefreshError::Parse(ParseError::MissingColumn("exchange_token"))
        ),
        "{error:?}"
    );

    let header_only = &GOOD[..=GOOD.iter().position(|b| *b == b'\n').unwrap()];
    let error = seeded.refused_reply(ok(header_only)).await;
    assert!(matches!(error, RefreshError::NoRows), "{error:?}");

    let error = seeded.refused_reply(ok(b"")).await;
    assert!(
        matches!(error, RefreshError::Parse(ParseError::NoHeader)),
        "{error:?}"
    );

    for page in [
        &b"<html><body>down</body></html>\n"[..],
        &br#"{"status":"error","error_type":"GeneralException"}"#[..],
    ] {
        let error = seeded.refused_reply(ok(page)).await;
        assert!(
            matches!(error, RefreshError::Parse(ParseError::MissingColumn(_))),
            "{error:?}"
        );
    }
}

#[tokio::test]
async fn ac91_control_character_in_symbol_keeps_old_master() {
    let seeded = Seeded::new().await;
    let body = with_row("9,9,AB\u{1b}CD,A,0,,0,0.05,1,EQ,NSE,NSE\n");
    let error = seeded.refused_reply(ok(&body)).await;
    assert_row_refused(error, 6, RejectReason::ControlCharacter);
}

#[tokio::test]
async fn ac91_newline_inside_name_keeps_old_master() {
    let seeded = Seeded::new().await;
    let body = with_row("9,9,A,\"AB\nCD\",0,,0,0.05,1,EQ,NSE,NSE\n");
    let error = seeded.refused_reply(ok(&body)).await;
    assert_row_refused(error, 6, RejectReason::ControlCharacter);
}

#[tokio::test]
async fn ac91_http_failures_keep_old_master_and_name_the_cause() {
    let seeded = Seeded::new().await;

    let token = r#"{"status":"error","error_type":"TokenException","message":"x"}"#;
    let error = seeded
        .refused_reply(ResponseTemplate::new(403).set_body_string(token))
        .await;
    assert!(
        matches!(error, RefreshError::Download(KiteError::LoginRequired)),
        "{error:?}"
    );

    for status in [429_u16, 500] {
        let server = serve(ResponseTemplate::new(status)).await;
        let mut config = config(&server.uri());
        config.max_retries = 2;
        let error = seeded.refused(&config, &ParseLimits::default()).await;
        let named = match status {
            429 => matches!(error, RefreshError::Download(KiteError::RateLimited)),
            _ => matches!(
                error,
                RefreshError::Download(KiteError::Upstream { status: 500, .. })
            ),
        };
        assert!(named, "{status}: {error:?}");
        let sent = server.received_requests().await.unwrap().len();
        assert!(sent <= 3, "{status}: retries are bounded, sent {sent}");
    }
}

#[tokio::test]
async fn ac91_redirect_is_not_followed_and_keeps_old_master() {
    let seeded = Seeded::new().await;
    let other = serve(ok(GOOD)).await;
    let location = format!("{}/instruments", other.uri());
    let error = seeded
        .refused_reply(ResponseTemplate::new(302).insert_header("Location", location.as_str()))
        .await;
    assert!(
        matches!(
            error,
            RefreshError::Download(KiteError::Redirect { status: 302 })
        ),
        "{error:?}"
    );
    assert!(other.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn ac91_slow_download_times_out_and_keeps_old_master() {
    let seeded = Seeded::new().await;
    let server = serve(ok(GOOD).set_delay(std::time::Duration::from_secs(5))).await;
    let mut config = config(&server.uri());
    config.request_timeout_secs = 1;
    let error = seeded.refused(&config, &ParseLimits::default()).await;
    assert!(
        matches!(error, RefreshError::Download(KiteError::Timeout)),
        "{error:?}"
    );
}

#[tokio::test]
async fn ac91_connection_cut_mid_body_keeps_old_master() {
    let seeded = Seeded::new().await;
    let part = std::str::from_utf8(&GOOD[..GOOD.len() / 2]).unwrap();
    let reply = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{part}",
        GOOD.len()
    );
    let base = raw_server(reply, 0);
    let error = seeded
        .refused(&config(&base), &ParseLimits::default())
        .await;
    assert!(
        matches!(error, RefreshError::Download(KiteError::Transport)),
        "{error:?}"
    );
}

#[tokio::test]
async fn ac91_declared_body_over_max_response_bytes_is_too_large() {
    let seeded = Seeded::new().await;
    let server = serve(ok(GOOD)).await;
    let mut config = config(&server.uri());
    config.max_response_bytes = GOOD.len() as u64 - 1;
    let error = seeded.refused(&config, &ParseLimits::default()).await;
    assert!(
        matches!(error, RefreshError::Download(KiteError::TooLarge { limit }) if limit == config.max_response_bytes),
        "{error:?}"
    );
}

#[tokio::test]
async fn ac91_chunked_body_over_max_response_bytes_is_too_large() {
    let seeded = Seeded::new().await;
    let text = std::str::from_utf8(GOOD).unwrap();
    let reply = format!(
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{text}\r\n0\r\n\r\n",
        GOOD.len()
    );
    let mut config = config(&raw_server(reply, 500));
    config.max_response_bytes = GOOD.len() as u64 - 1;
    let error = seeded.refused(&config, &ParseLimits::default()).await;
    assert!(
        matches!(error, RefreshError::Download(KiteError::TooLarge { .. })),
        "{error:?}"
    );
}

#[tokio::test]
async fn ac91_body_of_exactly_the_cap_is_accepted() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repo::default();
    let server = serve(ok(GOOD)).await;
    let mut config = config(&server.uri());
    config.max_response_bytes = GOOD.len() as u64;
    let summary = refresh_with(
        &config,
        &repo,
        &tmp.path().join("snapshots"),
        &at(6, 10),
        &ParseLimits::default(),
    )
    .await
    .unwrap();
    assert_eq!(summary.written, 5);
}

#[tokio::test]
async fn ac91_unterminated_quote_is_stopped_by_the_cap_or_refused_as_invalid() {
    let seeded = Seeded::new().await;
    let mut body = with_row("9,9,\"");
    body.extend(std::iter::repeat_n(b'a', 4096));

    let server = serve(ok(&body)).await;
    let mut small = config(&server.uri());
    small.max_response_bytes = 1024;
    let error = seeded.refused(&small, &ParseLimits::default()).await;
    assert!(
        matches!(error, RefreshError::Download(KiteError::TooLarge { .. })),
        "{error:?}"
    );

    let error = seeded.refused_reply(ok(&body)).await;
    assert!(
        matches!(error, RefreshError::InvalidRow { row: 6, .. }),
        "{error:?}"
    );
}

#[tokio::test]
async fn ac91_gzip_download_is_unpacked_and_accepted() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repo::default();
    let server = serve(ok(GOOD_GZ)).await;
    let summary = refresh_with(
        &config(&server.uri()),
        &repo,
        &tmp.path().join("snapshots"),
        &at(6, 10),
        &ParseLimits::default(),
    )
    .await
    .unwrap();
    assert_eq!(repo.writes(), vec![(rows(GOOD), date(6))]);
    assert_eq!(std::fs::read(summary.snapshot).unwrap(), GOOD);
}

#[tokio::test]
async fn ac91_cut_or_corrupt_gzip_keeps_old_master() {
    let seeded = Seeded::new().await;
    for body in [CUT_GZ, BAD_CRC_GZ, BAD_LEN_GZ] {
        let error = seeded.refused_reply(ok(body)).await;
        assert!(matches!(error, RefreshError::PartialDownload), "{error:?}");
    }
}

#[tokio::test]
async fn ac91_gzip_that_unpacks_past_the_limit_is_too_large() {
    let seeded = Seeded::new().await;
    let server = serve(ok(BOMB_GZ)).await;
    let limits = ParseLimits {
        max_bytes: 4096,
        ..ParseLimits::default()
    };
    let error = seeded.refused(&config(&server.uri()), &limits).await;
    assert!(
        matches!(
            error,
            RefreshError::Parse(ParseError::TooLarge { max: 4096, .. })
        ),
        "{error:?}"
    );
}

#[tokio::test]
async fn ac91_store_failure_names_the_store_and_leaves_no_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("snapshots");
    let repo = Repo {
        fail: true,
        ..Repo::default()
    };
    let server = serve(ok(GOOD)).await;
    let error = refresh_with(
        &config(&server.uri()),
        &repo,
        &dir,
        &at(6, 10),
        &ParseLimits::default(),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(error, RefreshError::Store(RepoError::Unavailable)),
        "{error:?}"
    );
    assert_eq!(files(&dir), Vec::new(), "no snapshot or temp file stays");
}

#[tokio::test]
async fn ac92_snapshot_failure_names_the_snapshot_and_keeps_old_master() {
    let tmp = tempfile::tempdir().unwrap();
    let not_a_dir = tmp.path().join("snapshots");
    std::fs::write(&not_a_dir, b"in the way").unwrap();
    let repo = Repo::default();
    let server = serve(ok(GOOD)).await;
    let error = refresh_with(
        &config(&server.uri()),
        &repo,
        &not_a_dir,
        &at(6, 10),
        &ParseLimits::default(),
    )
    .await
    .unwrap_err();
    assert!(matches!(error, RefreshError::Snapshot), "{error:?}");
    assert_eq!(repo.writes(), Vec::new());
    assert_eq!(std::fs::read(&not_a_dir).unwrap(), b"in the way");
}

/// Day 6, day 7, day 7 again (refused), day 8 with a changed lot and a removed symbol.
#[tokio::test]
async fn instrument_refresh_keeps_dated_snapshots() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("snapshots");
    let repo = Repo::default();
    let text = std::str::from_utf8(GOOD).unwrap();
    // The future's lot changes and the last symbol is gone.
    let changed: String = text
        .lines()
        .filter(|l| !l.contains("TESTGB"))
        .map(|l| l.replace(",50,FUT,", ",75,FUT,") + "\n")
        .collect();
    assert_eq!(rows(changed.as_bytes()).len(), 4);

    let mut made: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    for (day, body) in [(6, GOOD), (7, GOOD), (8, changed.as_bytes())] {
        if day == 8 {
            // A second run on the 7th, with different content, writes nothing.
            let server = serve(ok(changed.as_bytes())).await;
            let (writes, before) = (repo.writes(), files(&dir));
            for hour in [10, 15] {
                let error = refresh_with(
                    &config(&server.uri()),
                    &repo,
                    &dir,
                    &at(7, hour),
                    &ParseLimits::default(),
                )
                .await
                .unwrap_err();
                assert!(error.to_string().contains("already refreshed"), "{error}");
                assert!(
                    matches!(error, RefreshError::AlreadyRefreshed { on } if on == date(7)),
                    "{error:?}"
                );
                assert_eq!(repo.writes(), writes);
                assert_eq!(files(&dir), before);
            }
        }
        let server = serve(ok(body)).await;
        let summary = refresh_with(
            &config(&server.uri()),
            &repo,
            &dir,
            &at(day, 10),
            &ParseLimits::default(),
        )
        .await
        .unwrap();
        assert_eq!(summary.as_of, date(day));
        let file = summary.snapshot.file_name().unwrap().to_str().unwrap();
        assert!(file.contains(&format!("2031-01-0{day}")), "{file}");
        assert_eq!(summary.snapshot.parent(), Some(dir.as_path()));
        assert_eq!(repo.writes().last(), Some(&(rows(body), date(day))));
        made.push((summary.snapshot, body.to_vec()));
        // Every earlier snapshot is still there, byte for byte.
        let mut expected = made.clone();
        expected.sort();
        assert_eq!(files(&dir), expected, "after day {day}");
    }
}

#[tokio::test]
async fn ac92_clock_date_older_than_the_latest_import_is_refused_by_name() {
    let seeded = Seeded::new().await;
    let server = serve(ok(GOOD)).await;
    let (writes, before) = (seeded.repo.writes(), files(&seeded.dir()));
    let error = refresh_with(
        &config(&server.uri()),
        &seeded.repo,
        &seeded.dir(),
        &at(5, 10),
        &ParseLimits::default(),
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("older"), "{error}");
    assert!(
        matches!(error, RefreshError::OlderThanLatest { latest } if latest == date(6)),
        "{error:?}"
    );
    assert_eq!(seeded.repo.writes(), writes);
    assert_eq!(files(&seeded.dir()), before);
}

/// Index rows are dropped by their segment before validation, so lot 0 and tick 0 refuse nothing.
#[tokio::test]
async fn ac91_index_row_is_counted_not_stored_and_does_not_refuse_the_file() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repo::default();
    let body = with_row("9,9,TEST INDEX,TEST INDEX,0,,0,0,0,EQ,INDICES,NSE\n");
    let server = serve(ok(&body)).await;
    let summary = refresh_with(
        &config(&server.uri()),
        &repo,
        &tmp.path().join("snapshots"),
        &at(6, 10),
        &ParseLimits::default(),
    )
    .await
    .unwrap();
    assert_eq!((summary.written, summary.index_rows), (5, 1));
    assert_eq!(repo.writes(), vec![(rows(GOOD), date(6))]);
}

/// 02:00 IST on the 7th is still the 6th in UTC; 2031 is not today's wall clock.
#[tokio::test]
async fn ac92_as_of_is_the_ist_date_of_the_injected_clock() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = Repo::default();
    let server = serve(ok(GOOD)).await;
    let summary = refresh_with(
        &config(&server.uri()),
        &repo,
        &tmp.path().join("snapshots"),
        &at(7, 2),
        &ParseLimits::default(),
    )
    .await
    .unwrap();
    assert_eq!(summary.as_of, date(7));
    assert_eq!(repo.writes()[0].1, date(7));
    assert!(summary.snapshot.to_str().unwrap().contains("2031-01-07"));
}

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);
impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn ac91_errors_and_logs_hold_no_credential_or_row_content() {
    let sink = Sink::default();
    let writer = sink.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let seeded = Seeded::new().await;
    let bad_row = with_row("9,9,ROWCANARY\u{1b}[31m,A,0,,0,0.05,1,EQ,NSE,NSE\n");
    let echo = format!("{KEY} {TOKEN} ROWCANARY");
    let errors = [
        seeded.refused_reply(ok(&bad_row)).await,
        seeded
            .refused_reply(ResponseTemplate::new(403).set_body_string(echo.clone()))
            .await,
        seeded.refused_reply(ok(echo.as_bytes())).await,
    ];
    let mut seen = String::from_utf8_lossy(&sink.0.lock().unwrap()).into_owned();
    for e in &errors {
        seen.push_str(&format!("{e} {e:?}\n"));
    }
    for canary in [KEY, TOKEN, "ROWCANARY", "\u{1b}[31m", "token KEY"] {
        assert!(!seen.contains(canary), "leaked {canary:?}");
    }
}
