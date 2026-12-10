//! Developer tests for refusals the acceptance list does not name.

use std::future::ready;

use bazaar_core::config::{CalendarConfig, DataConfig, parse_str};
use bazaar_core::secret::Secret;

use super::*;
use crate::kite::client::Scheme;

const T: &str = "2026-08-03T00:00:00+0530";
const CALENDAR: &str = include_str!("../../../../../../fixtures/config/calendar.toml");
const DATA: &str = include_str!("../../../../../../config/data.toml");

fn calendar() -> MarketCalendar {
    MarketCalendar::from_config(&parse_str::<CalendarConfig>(CALENDAR).unwrap())
}

fn request(kind: InstrumentKind) -> CandleRequest {
    let day = NaiveDate::from_ymd_opt(2026, 8, 3).unwrap();
    CandleRequest {
        instrument_token: 1,
        symbol: "TESTSYM".to_owned(),
        interval: Interval::Day,
        segment: Segment::Equity,
        kind,
        from: day,
        to: day,
    }
}

struct Unreadable;

impl CandleSource for Unreadable {
    fn read_candles(
        &self,
        _: &CandleRange,
    ) -> impl Future<Output = Result<Vec<Candle>, RepoError>> + Send {
        ready(Err(RepoError::Conflict))
    }

    fn last_candle_ts(
        &self,
        _: &str,
        _: Interval,
        _: bool,
    ) -> impl Future<Output = Result<Option<DateTime<Tz>>, RepoError>> + Send {
        ready(Err(RepoError::Conflict))
    }
}

impl CandleSink for Unreadable {
    fn write_candles(
        &self,
        _: &str,
        _: &[Candle],
    ) -> impl Future<Output = Result<u64, RepoError>> + Send {
        ready(Err(RepoError::Conflict))
    }
}

struct After;

impl Clock for After {
    fn now_ist(&self) -> DateTime<Tz> {
        midnight(NaiveDate::from_ymd_opt(2026, 9, 1).unwrap()).unwrap()
    }
}

/// The client points at a closed loopback port: the read fails before any call.
#[tokio::test]
async fn candle_unreadable_store_fetches_nothing() {
    let mut config = parse_str::<DataConfig>(DATA).unwrap().kite.unwrap();
    config.api_base = "http://127.0.0.1:1".to_owned();
    config.allowed_hosts = vec!["127.0.0.1".to_owned()];
    config.max_retries = 0;
    let secret = Secret::new("x".to_owned());
    let result = fetch_candles(
        &KiteClient::build(&config, Scheme::LoopbackHttp).unwrap(),
        &config,
        KiteCredentials {
            api_key: &secret,
            access_token: &secret,
        },
        &calendar(),
        &After,
        &Unreadable,
        &request(InstrumentKind::CashNonFno),
    )
    .await;
    assert!(
        matches!(result, Err(CandleFetchError::Resume(RepoError::Conflict))),
        "{result:?}"
    );
}

#[test]
fn candle_trading_day_without_session_hours_is_an_error() {
    let request = request(InstrumentKind::Derivative);
    let result = slots(&calendar(), &request, request.to);
    assert!(
        matches!(result, Err(CalendarError::NoSession { .. })),
        "{result:?}"
    );
}

fn reply(rows: &str) -> Reply {
    serde_json::from_str(&format!(r#"{{"candles":[{rows}]}}"#)).unwrap()
}

fn asked() -> Slots {
    let start = DateTime::parse_from_str(T, "%Y-%m-%dT%H:%M:%S%z")
        .unwrap()
        .with_timezone(&Kolkata);
    Slots::from([(start, start + TimeDelta::hours(14))])
}

#[test]
fn candle_same_bar_sent_twice_is_refused() {
    let row = format!(r#"["{T}",100,102,99,101,10]"#);
    let once = parse(reply(&row), asked(), Interval::Day, true).unwrap();
    assert_eq!(once.len(), 1);
    let twice = parse(reply(&format!("{row},{row}")), asked(), Interval::Day, true);
    assert!(
        matches!(
            twice,
            Err(ChunkCause::BadResponse(
                "a bar that was not asked for, or sent twice"
            ))
        ),
        "{twice:?}"
    );
}
