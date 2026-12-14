//! Developer tests for fetch guards the acceptance list does not name: an unreadable store, the
//! reply size cap, reply text in errors, and which rows count as still forming.

use std::future::ready;

use bazaar_core::config::{CalendarConfig, DataConfig, parse_str};
use bazaar_core::secret::Secret;

use super::*;
use crate::kite::client::Scheme;
use crate::kite::test_server::{Mock, MockServer, ResponseTemplate};

const CALENDAR: &str = include_str!("../../../../../../fixtures/config/calendar.toml");
const DATA: &str = include_str!("../../../../../../config/data.toml");
const SENTINEL: &str = "REPLYsentinel0099";
const ROW: &str = r#"["2026-08-03T00:00:00+0530",100,102,99,101,10]"#;

/// Reads nothing, or fails every read; every write fails.
struct Store {
    readable: bool,
}

impl CandleSource for Store {
    fn read_candles(
        &self,
        _: &CandleRange,
    ) -> impl Future<Output = Result<Vec<Candle>, RepoError>> + Send {
        ready(if self.readable {
            Ok(Vec::new())
        } else {
            Err(RepoError::Conflict)
        })
    }

    fn last_candle_ts(
        &self,
        _: &str,
        _: Interval,
        _: bool,
    ) -> impl Future<Output = Result<Option<DateTime<Tz>>, RepoError>> + Send {
        ready(Ok(None))
    }
}

impl CandleSink for Store {
    fn write_candles(
        &self,
        _: &str,
        _: &[Candle],
    ) -> impl Future<Output = Result<u64, RepoError>> + Send {
        ready(Err(RepoError::Conflict))
    }
}

struct At(DateTime<Tz>);

impl Clock for At {
    fn now_ist(&self) -> DateTime<Tz> {
        self.0
    }
}

fn request(interval: Interval) -> CandleRequest {
    let day = NaiveDate::from_ymd_opt(2026, 8, 3).unwrap();
    CandleRequest {
        instrument_token: 1,
        symbol: "TESTSYM".to_owned(),
        interval,
        segment: Segment::Equity,
        kind: InstrumentKind::CashNonFno,
        from: day,
        to: day,
    }
}

fn calendar() -> MarketCalendar {
    MarketCalendar::from_config(&parse_str::<CalendarConfig>(CALENDAR).unwrap())
}

/// Fetch one daily bar (3 August 2026), well after it closed, from a mock that answers `row`.
async fn fetch(row: &str, cap: u64, readable: bool) -> (CandleFetchError, usize) {
    let later = bar_time("2026-09-01T00:00:00+0530").unwrap();
    fetch_at(later, Interval::Day, row, cap, readable).await
}

/// Fetch 3 August 2026 at `now` from a mock that answers `row`; also the calls it saw.
async fn fetch_at(
    now: DateTime<Tz>,
    interval: Interval,
    row: &str,
    cap: u64,
    readable: bool,
) -> (CandleFetchError, usize) {
    let (result, server) = run(&At(now), &request(interval), row, cap, readable).await;
    let calls = server.received_requests().await.unwrap().len();
    (result.unwrap_err(), calls)
}

/// One fetch against a mock that answers every call with `row`; daily calls span 3 days.
async fn run(
    clock: &dyn Clock,
    asked: &CandleRequest,
    row: &str,
    cap: u64,
    readable: bool,
) -> (Result<CandleReport, CandleFetchError>, MockServer) {
    let server = MockServer::start().await;
    let body = format!(r#"{{"status":"success","data":{{"candles":[{row}]}}}}"#);
    Mock::given(wiremock::matchers::any())
        .respond_with(ResponseTemplate::new(200).set_body_raw(body, "application/json"))
        .mount(&server)
        .await;
    let mut config = parse_str::<DataConfig>(DATA).unwrap().kite.unwrap();
    config.api_base = server.uri();
    config.allowed_hosts = vec!["127.0.0.1".to_owned()];
    config.max_retries = 0;
    config.max_response_bytes = cap;
    config.span_days.day = 3;
    let secret = Secret::new("x".to_owned());
    let result = fetch_candles(
        &KiteClient::build(&config, Scheme::LoopbackHttp).unwrap(),
        &config,
        KiteCredentials {
            api_key: &secret,
            access_token: &secret,
        },
        &calendar(),
        clock,
        &Store { readable },
        asked,
    )
    .await;
    (result, server)
}

/// The first call is for 3 to 5 August. A row for the 6th is inside the request but not this call.
#[tokio::test]
async fn candle_row_from_another_chunk_is_refused() {
    let mut asked = request(Interval::Day);
    asked.to = NaiveDate::from_ymd_opt(2026, 8, 12).unwrap();
    let later = bar_time("2026-09-01T00:00:00+0530").unwrap();
    let row = ROW.replace("2026-08-03", "2026-08-06");
    let (result, _) = run(&At(later), &asked, &row, 1000, true).await;
    assert!(
        matches!(
            result,
            Err(CandleFetchError::Chunk {
                cause: ChunkCause::BadResponse(_),
                ..
            })
        ),
        "{result:?}"
    );
}

/// Gives the first time once, then the second: the reply arrives later than the run started.
struct Advancing(std::sync::atomic::AtomicBool, [DateTime<Tz>; 2]);

impl Clock for Advancing {
    fn now_ist(&self) -> DateTime<Tz> {
        let again = self.0.swap(true, std::sync::atomic::Ordering::SeqCst);
        self.1[usize::from(again)]
    }
}

/// The third hourly bar opens while the reply is on its way: skipped and counted, not refused.
#[tokio::test]
async fn candle_bar_opened_while_waiting_is_skipped() {
    let asked = request(Interval::Min60);
    let slots = slots(&calendar(), &asked, asked.to).unwrap();
    let (third_open, _) = slots.into_iter().nth(2).unwrap();
    let second = TimeDelta::seconds(1);
    let clock = Advancing(false.into(), [third_open - second, third_open + second]);
    let row = ROW.replace(
        "2026-08-03T00:00:00+0530",
        &third_open.format("%Y-%m-%dT%H:%M:%S%z").to_string(),
    );
    let (result, _) = run(&clock, &asked, &row, 1000, true).await;
    assert_eq!(result.unwrap().skipped_forming, 1);
}

/// A span of 3 days means 3 dates in a call, both ends included: never 4.
#[tokio::test]
async fn candle_each_call_covers_no_more_dates_than_the_span() {
    let mut asked = request(Interval::Day);
    asked.to = NaiveDate::from_ymd_opt(2026, 8, 12).unwrap();
    let later = bar_time("2026-09-01T00:00:00+0530").unwrap();
    let (result, server) = run(&At(later), &asked, "", 1000, true).await;
    result.unwrap();
    let windows: Vec<Vec<String>> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| {
            r.url
                .query_pairs()
                .map(|(_, v)| v[..10].to_owned())
                .collect()
        })
        .collect();
    assert_eq!(
        windows,
        [
            ["2026-08-03", "2026-08-05"],
            ["2026-08-06", "2026-08-08"],
            ["2026-08-09", "2026-08-11"],
            ["2026-08-12", "2026-08-12"],
        ]
    );
}

#[tokio::test]
async fn candle_unreadable_store_fetches_nothing() {
    let (error, calls) = fetch(ROW, 1000, false).await;
    assert!(
        matches!(error, CandleFetchError::Resume(RepoError::Conflict)),
        "{error:?}"
    );
    assert_eq!(calls, 0);
}

/// The store refuses writes, so a reply that got that far would show as `Store`, not `TooLarge`.
#[tokio::test]
async fn candle_oversized_reply_is_refused() {
    let (error, _) = fetch(ROW, 40, true).await;
    assert!(
        matches!(
            error,
            CandleFetchError::Chunk {
                cause: ChunkCause::Kite(KiteError::TooLarge { limit: 40 }),
                ..
            }
        ),
        "{error:?}"
    );
}

#[tokio::test]
async fn candle_errors_carry_no_reply_text() {
    for row in [
        // serde_json's own message would quote this one: invalid type: string "..".
        ROW.replace(",10]", &format!(r#","{SENTINEL}"]"#)),
        ROW.replace("2026-08-03T00:00:00+0530", SENTINEL),
        ROW.replace(",100,", &format!(r#","{SENTINEL}","#)),
    ] {
        let (error, _) = fetch(&row, 1000, true).await;
        for text in [format!("{error}"), format!("{error:?}")] {
            assert!(!text.contains(SENTINEL), "{text}");
        }
    }
}

/// Only 3 August was asked for. A row dated after the clock is not a forming bar to skip.
#[tokio::test]
async fn candle_row_not_yet_open_refuses_the_chunk() {
    let (error, _) = fetch(&ROW.replace("2026-08-03", "2026-09-02"), 1000, true).await;
    assert!(
        matches!(
            error,
            CandleFetchError::Chunk {
                cause: ChunkCause::BadResponse(_),
                ..
            }
        ),
        "{error:?}"
    );
}

/// The first hourly bar of today has just closed and the third has not opened. The third is on a
/// requested day, but it was not asked for. The store refuses writes, so accepting the row would
/// show as `Store`.
#[tokio::test]
async fn candle_row_later_today_not_yet_open_is_never_stored() {
    let asked = request(Interval::Min60);
    let slots = slots(&calendar(), &asked, asked.to).unwrap();
    let mut bars = slots.into_iter();
    let (_, first_close) = bars.next().unwrap();
    let (third_open, _) = bars.nth(1).unwrap();
    let row = ROW.replace(
        "2026-08-03T00:00:00+0530",
        &third_open.format("%Y-%m-%dT%H:%M:%S%z").to_string(),
    );
    let (error, _) = fetch_at(
        first_close + chrono::TimeDelta::minutes(2),
        Interval::Min60,
        &row,
        1000,
        true,
    )
    .await;
    assert!(
        matches!(
            error,
            CandleFetchError::Chunk {
                cause: ChunkCause::BadResponse(_),
                ..
            }
        ),
        "{error:?}"
    );
}

/// Hourly bars; `now` is 10:59:59 and the reply arrives at 11:00:05. The 10:00 bar and the 11:00
/// bar, which opened while we waited, are forming. The closed 09:00 row and the not yet open
/// 12:00 row are left for `parse` to judge.
#[test]
fn candle_only_forming_rows_are_dropped_and_counted() {
    let at = |time: &str| bar_time(&format!("2026-08-03T{time}+0530")).unwrap();
    let slots: Slots = [("09", "10"), ("10", "11"), ("11", "12"), ("12", "13")]
        .map(|(a, b)| (at(&format!("{a}:00:00")), at(&format!("{b}:00:00"))))
        .into();
    let rows = ["09:00:00", "10:00:00", "10:30:00", "11:00:00", "12:00:00"]
        .map(|t| ROW.replace("00:00:00", t))
        .join(",");
    let mut reply: Reply = serde_json::from_str(&format!(r#"{{"candles":[{rows}]}}"#)).unwrap();
    let dropped = drop_forming(&mut reply, &slots, (at("10:59:59"), 0), at("11:00:05"));
    assert_eq!(dropped, 3);
    let kept: Vec<_> = reply.candles.iter().map(|r| &r.0[11..16]).collect();
    assert_eq!(kept, ["09:00", "12:00"]);
}
