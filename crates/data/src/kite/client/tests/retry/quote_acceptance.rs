//! LIVE slice 8a acceptance tests (AC-81..AC-86): REST quotes against a mock server on
//! 127.0.0.1. Real tokio clock (see the note in `retry.rs`); timing is a lower bound, plus
//! loose upper bounds.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bazaar_core::clock::Clock;
use bazaar_core::ports::{QuoteSnapshot, QuoteSource, SourceError};
use bazaar_core::secret::AccessToken;
use chrono::{DateTime, TimeZone};
use chrono_tz::{Asia::Kolkata, Tz};
use rust_decimal::Decimal;
use serde_json::{Map, Value, json};
use wiremock::Request;

use super::*;
use crate::kite::KiteQuotes;

/// Large rates and no retry, so each test sets only the knob it is about.
fn quote_cfg(base: &str) -> KiteSection {
    KiteSection {
        quote_per_sec: 1000,
        max_response_bytes: 65_536,
        max_retries: 0,
        ..cfg(base)
    }
}

/// The fake clock: 40 s after the exchange time in `full()`.
struct At(DateTime<Tz>);

impl Clock for At {
    fn now_ist(&self) -> DateTime<Tz> {
        self.0
    }
}

fn ist(day: u32, h: u32, m: u32, s: u32) -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(2026, 12, day, h, m, s).unwrap()
}

fn now() -> DateTime<Tz> {
    ist(11, 10, 16, 10)
}

/// The source and the login's token, which is passed on every read.
struct Source {
    inner: KiteQuotes,
    token: AccessToken,
}

impl Source {
    async fn quote(&self, symbol: &str) -> Result<QuoteSnapshot, SourceError> {
        self.inner.with_token(&self.token).quote(symbol).await
    }

    async fn quotes(&self, symbols: &[&str]) -> Vec<Result<QuoteSnapshot, SourceError>> {
        self.inner.quotes(&self.token, symbols).await
    }
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let one_read = self.inner.with_token(&self.token);
        write!(f, "{:?} {one_read:?}", self.inner)
    }
}

/// The token expires at 06:00 IST on the 12th.
fn source_at(client: &KiteClient, config: &KiteSection, token: &str, at: DateTime<Tz>) -> Source {
    let inner = KiteQuotes::new(
        client.clone(),
        config,
        Secret::new(KEY.into()),
        // The shipped `data.max_quote_age_secs` (G15).
        Duration::from_secs(5),
        Arc::new(At(at)),
    );
    let token = AccessToken::new(Secret::new(token.into()), ist(12, 6, 0, 0));
    Source { inner, token }
}

fn source(client: &KiteClient, config: &KiteSection) -> Source {
    source_at(client, config, TOKEN, now())
}

fn quotes_of(config: &KiteSection) -> Source {
    source(&client_of(config), config)
}

/// One instrument as Kite's `/quote` sends it. `timestamp` is the exchange time in IST.
fn full() -> Value {
    json!({
        "instrument_token": 408_065,
        "timestamp": "2026-12-11 10:15:30",
        "last_trade_time": "2026-12-11 10:15:27",
        "last_price": 1412.95,
        "volume": 7_360_198,
        "lower_circuit_limit": 1250.7,
        "upper_circuit_limit": 1528.6
    })
}

fn asked(request: &Request) -> Vec<String> {
    request
        .url
        .query_pairs()
        .filter(|(k, _)| k == "i")
        .map(|(_, v)| v.into_owned())
        .collect()
}

/// A success envelope holding `quote` under every key the request asked for.
fn echo(request: &Request, quote: &Value) -> ResponseTemplate {
    let data: Map<String, Value> = asked(request)
        .into_iter()
        .map(|key| (key, quote.clone()))
        .collect();
    ResponseTemplate::new(200).set_body_json(json!({"status": "success", "data": data}))
}

async fn serve_quote(quote: Value) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(move |r: &Request| echo(r, &quote))
        .mount(&server)
        .await;
    server
}

async fn read_one(quote: Value) -> Result<QuoteSnapshot, SourceError> {
    let server = serve_quote(quote).await;
    quotes_of(&quote_cfg(&server.uri())).quote("INFY").await
}

fn without(field: &str) -> Value {
    let mut quote = full();
    quote.as_object_mut().unwrap().remove(field);
    quote
}

fn with_value(field: &str, value: Value) -> Value {
    let mut quote = full();
    quote[field] = value;
    quote
}

fn dec(text: &str) -> Decimal {
    text.parse().unwrap()
}

async fn hits(server: &MockServer) -> usize {
    server.received_requests().await.unwrap().len()
}

#[test]
fn quote_paths_use_their_own_bucket_ac81() {
    for path in ["/quote", "/quote/ohlc", "/quote/ltp"] {
        assert_eq!(Bucket::for_path(path), Bucket::Quote, "{path}");
    }
    assert_eq!(Bucket::for_path("/instruments"), Bucket::Default);
    assert_eq!(Bucket::for_path("/quotes"), Bucket::Default);
    assert_eq!(
        Bucket::for_path("/instruments/historical/1/day"),
        Bucket::Historical
    );
}

#[tokio::test]
async fn quote_bucket_paced_at_configured_rate_ac81() {
    within_30s(async {
        let server = serve(ResponseTemplate::new(200).set_body_string(OK_BODY)).await;
        for rate in [2_u32, 4] {
            // Every other bucket is fast: only `quote_per_sec` can slow these down.
            let config = KiteSection {
                quote_per_sec: rate,
                ..quote_cfg(&server.uri())
            };
            let client = client_of(&config);
            let start = Instant::now();
            // rate + 1 calls need at least 1 s; the three paths share the one lane.
            let paths = ["/quote", "/quote/ohlc", "/quote/ltp"].into_iter().cycle();
            for path in paths.take(rate as usize + 1) {
                get_path(&client, path).await.unwrap();
            }
            let took = start.elapsed();
            assert!(took >= Duration::from_secs(1), "{rate}: {took:?}");
            assert!(took < Duration::from_secs(5), "{rate}: {took:?}");
        }
    })
    .await;
}

#[tokio::test]
async fn quote_retry_waits_in_the_quote_bucket_ac81() {
    within_30s(async {
        let server = serve(ResponseTemplate::new(429)).await;
        let config = KiteSection {
            quote_per_sec: 1,
            max_retries: 1,
            ..quote_cfg(&server.uri())
        };
        let start = Instant::now();
        let got = get_path(&client_of(&config), "/quote").await;
        assert_eq!(got, Err(KiteError::RateLimited));
        assert_eq!(hits(&server).await, 2);
        // The backoff is 50 ms; only the 1 per second quote lane makes this take 1 s.
        assert!(start.elapsed() >= Duration::from_secs(1));
    })
    .await;
}

#[tokio::test]
async fn quote_read_not_queued_behind_bulk_calls_ac82() {
    within_30s(async {
        let server = serve_quote(full()).await;
        let config = KiteSection {
            historical_per_sec: 1,
            default_per_sec: 1,
            max_queued_requests: 2,
            ..quote_cfg(&server.uri())
        };
        let client = client_of(&config);
        let quotes = source(&client, &config);
        // One call takes the slot and two wait, in both bulk lanes.
        let bulk: Vec<_> = ["/instruments", HISTORICAL]
            .into_iter()
            .flat_map(|path| [path; 3])
            .map(|path| {
                let client = client.clone();
                tokio::spawn(async move { get_path(&client, path).await })
            })
            .collect();
        tokio::time::sleep(Duration::from_millis(100)).await;
        for path in ["/instruments", HISTORICAL] {
            let got = get_path(&client, path).await;
            assert_eq!(got, Err(KiteError::Busy), "{path}");
        }
        let start = Instant::now();
        let got = quotes.quote("INFY").await;
        let took = start.elapsed();
        assert!(got.is_ok(), "{got:?}");
        assert!(took < Duration::from_millis(800), "behind bulk: {took:?}");
        bulk.iter().for_each(tokio::task::JoinHandle::abort);
    })
    .await;
}

#[tokio::test]
async fn full_quote_lane_does_not_block_bulk_calls_ac82() {
    within_30s(async {
        let server = serve(ResponseTemplate::new(200).set_body_string(OK_BODY)).await;
        let config = KiteSection {
            quote_per_sec: 1,
            max_queued_requests: 1,
            ..quote_cfg(&server.uri())
        };
        let client = client_of(&config);
        get_path(&client, "/quote").await.unwrap();
        let waiter = {
            let client = client.clone();
            tokio::spawn(async move { get_path(&client, "/quote").await })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(get_path(&client, "/quote").await, Err(KiteError::Busy));
        assert_eq!(get_path(&client, "/instruments").await, Ok(vec![1]));
        assert_eq!(get_path(&client, HISTORICAL).await, Ok(vec![1]));
        // A cancelled waiter frees its place in the queue.
        waiter.abort();
        assert!(waiter.await.unwrap_err().is_cancelled());
        assert_eq!(get_path(&client, "/quote").await, Ok(vec![1]));
    })
    .await;
}

#[tokio::test]
async fn quote_wait_past_request_timeout_is_unknown_and_never_sent_ac82() {
    Box::pin(within_30s(async {
        let server = serve_quote(full()).await;
        let config = KiteSection {
            quote_per_sec: 1,
            connect_timeout_secs: 1,
            request_timeout_secs: 1,
            ..quote_cfg(&server.uri())
        };
        let quotes = quotes_of(&config);
        let start = Instant::now();
        // Slots fall at about 0, 1, 2 and 3 s; the last two are past the 1 s limit.
        let (a, b, c, d) = tokio::join!(
            quotes.quote("INFY"),
            quotes.quote("INFY"),
            quotes.quote("INFY"),
            quotes.quote("INFY"),
        );
        let took = start.elapsed();
        let got = [a, b, c, d];
        assert!(got[0].is_ok(), "{got:?}");
        assert_eq!(got[2], Err(SourceError::Unavailable), "{got:?}");
        assert_eq!(got[3], Err(SourceError::Unavailable), "{got:?}");
        assert!(took < Duration::from_millis(2500), "{took:?}");
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert!(hits(&server).await <= 2, "a given-up read was sent later");
    }))
    .await;
}

/// AC-83. "Unknown" is `Err(Unavailable)`: there is no snapshot, so no quote time reaches the
/// gate, and `risk/tests/gate.rs` (`unknown_kite_quote_blocks_gate_g15_ac83`) proves an
/// unknown quote time is refused by G15.
#[tokio::test]
async fn kite_busy_or_rate_limited_quote_blocks_gate_g15_ac83() {
    within_30s(async {
        // Busy: one read took the slot, one waits, the third is refused at once.
        let server = serve_quote(full()).await;
        let config = KiteSection {
            quote_per_sec: 1,
            max_queued_requests: 1,
            ..quote_cfg(&server.uri())
        };
        let quotes = std::sync::Arc::new(quotes_of(&config));
        quotes.quote("INFY").await.unwrap();
        let waiter = {
            let quotes = quotes.clone();
            tokio::spawn(async move { quotes.quote("INFY").await })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        let start = Instant::now();
        assert_eq!(quotes.quote("INFY").await, Err(SourceError::Unavailable));
        assert!(start.elapsed() < Duration::from_millis(500), "busy waited");
        waiter.abort();

        // 429 after the retries are used up.
        let server = serve(ResponseTemplate::new(429)).await;
        let config = KiteSection {
            max_retries: 1,
            ..quote_cfg(&server.uri())
        };
        let got = quotes_of(&config).quote("INFY").await;
        assert_eq!(got, Err(SourceError::Unavailable));
        assert_eq!(hits(&server).await, 2, "retried once, then gave up");

        // A good answer that arrives after the timeout.
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(|r: &Request| echo(r, &full()).set_delay(Duration::from_secs(4)))
            .mount(&server)
            .await;
        let config = KiteSection {
            connect_timeout_secs: 1,
            request_timeout_secs: 1,
            ..quote_cfg(&server.uri())
        };
        let start = Instant::now();
        let got = quotes_of(&config).quote("INFY").await;
        assert_eq!(got, Err(SourceError::Unavailable));
        assert!(start.elapsed() < Duration::from_millis(3500));
    })
    .await;
}

#[tokio::test]
async fn quote_prices_parse_exact_decimal_and_day_volume_is_not_bar_volume_ac84() {
    within_30s(async {
        let mut quote = full();
        quote["last_price"] = json!(1234.05);
        quote["lower_circuit_limit"] = json!(1110.65);
        quote["upper_circuit_limit"] = json!(1357.45);
        let server = serve_quote(quote).await;
        let quotes = quotes_of(&quote_cfg(&server.uri()));
        let got = quotes.quote("INFY").await.unwrap();
        assert_eq!(
            got,
            QuoteSnapshot {
                last: dec("1234.05"),
                lower_circuit: Some(dec("1110.65")),
                upper_circuit: Some(dec("1357.45")),
                // Kite's `volume` is the day's total, not the current bar's.
                bar_volume: None,
                at_ist_rfc3339: "2026-12-11T10:15:30+05:30".to_owned(),
            }
        );
        let sent = &server.received_requests().await.unwrap()[0];
        assert_eq!(sent.method.as_str(), "GET");
        assert_eq!(sent.url.path(), "/quote");
        assert_eq!(asked(sent), ["NSE:INFY"]);
    })
    .await;
}

#[tokio::test]
async fn quote_missing_field_is_unknown_ac84() {
    within_30s(async {
        // No usable price: no snapshot at all, never a 0 price.
        for bad in [
            without("last_price"),
            with_value("last_price", Value::Null),
            with_value("last_price", json!(0)),
            with_value("last_price", json!(-1.5)),
        ] {
            let got = read_one(bad.clone()).await;
            assert_eq!(got, Err(SourceError::Unavailable), "{bad}");
        }
        // No usable exchange time: unknown, never the fetch time or the last trade time.
        for bad in [
            without("timestamp"),
            with_value("timestamp", Value::Null),
            with_value("timestamp", json!("")),
            with_value("timestamp", json!("not a time")),
        ] {
            let got = read_one(bad.clone()).await;
            assert_eq!(got, Err(SourceError::Unavailable), "{bad}");
        }
        // A band that is missing, null or 0 is unknown; the other one is kept.
        for value in [None, Some(Value::Null), Some(json!(0))] {
            let change = |field: &str| match &value {
                None => without(field),
                Some(v) => with_value(field, v.clone()),
            };
            let got = read_one(change("lower_circuit_limit")).await.unwrap();
            assert_eq!(got.lower_circuit, None, "{value:?}");
            assert_eq!(got.upper_circuit, Some(dec("1528.6")));
            let got = read_one(change("upper_circuit_limit")).await.unwrap();
            assert_eq!(got.upper_circuit, None, "{value:?}");
            assert_eq!(got.lower_circuit, Some(dec("1250.7")));
        }
    })
    .await;
}

#[tokio::test]
async fn quote_never_repeats_the_last_value_and_absent_symbol_is_unknown_ac84() {
    within_30s(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(|r: &Request| echo(r, &full()))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        // Kite leaves a symbol it has no quote for out of `data`.
        let empty = json!({"status": "success", "data": {}});
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_json(empty))
            .mount(&server)
            .await;
        let quotes = quotes_of(&quote_cfg(&server.uri()));
        assert!(quotes.quote("INFY").await.is_ok());
        assert_eq!(quotes.quote("INFY").await, Err(SourceError::Unavailable));
    })
    .await;
}

#[tokio::test]
async fn quote_time_is_exchange_time_ac84() {
    within_30s(async {
        // Not the fetch time (10:16:10), not the last trade time, not read as UTC.
        let got = read_one(full()).await.unwrap();
        assert_eq!(got.at_ist_rfc3339, "2026-12-11T10:15:30+05:30");
        let at = DateTime::parse_from_rfc3339(&got.at_ist_rfc3339).unwrap();
        assert_eq!((now().fixed_offset() - at).num_seconds(), 40);
        // A quote from long ago keeps its own time, so the gate sees its real age.
        let mut old = with_value("timestamp", json!("2020-01-02 09:15:07"));
        old["last_trade_time"] = old["timestamp"].clone();
        let got = read_one(old).await.unwrap();
        assert_eq!(got.at_ist_rfc3339, "2020-01-02T09:15:07+05:30");
    })
    .await;
}

#[tokio::test]
async fn quote_future_time_never_fresh_ac84() {
    within_30s(async {
        // Five minutes ahead of the clock: a negative age must never pass as fresh.
        let mut ahead = with_value("timestamp", json!("2026-12-11 10:21:10"));
        // A matching trade time, so only the future time can refuse it.
        ahead["last_trade_time"] = ahead["timestamp"].clone();
        assert_eq!(read_one(ahead).await, Err(SourceError::Unavailable));
    })
    .await;
}

#[tokio::test]
async fn quote_maps_by_symbol_key_not_position_ac84() {
    within_30s(async {
        let body = json!({"status": "success", "data": {
            "NSE:TCS": with_value("last_price", json!(4100.5)),
            "NSE:WIPRO": with_value("last_price", json!(250)),
        }});
        let server = serve(ResponseTemplate::new(200).set_body_json(body)).await;
        let quotes = quotes_of(&quote_cfg(&server.uri()));
        let got = quotes.quotes(&["INFY", "TCS"]).await;
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], Err(SourceError::Unavailable));
        assert_eq!(got[1].as_ref().map(|q| q.last), Ok(dec("4100.5")));
    })
    .await;
}

const SYMBOLS: [&str; 7] = ["AAA", "BBB", "CCC", "DDD", "EEE", "FFF", "M&M"];

/// Request sizes for the seven symbols at this batch cap.
async fn batch_sizes(cap: u32) -> Vec<usize> {
    let server = serve_quote(full()).await;
    let config = KiteSection {
        max_quote_batch: cap,
        ..quote_cfg(&server.uri())
    };
    let got = quotes_of(&config).quotes(&SYMBOLS).await;
    assert_eq!(got.len(), SYMBOLS.len());
    assert!(got.iter().all(Result::is_ok), "{got:?}");
    let requests = server.received_requests().await.unwrap();
    for r in &requests {
        assert_eq!((r.method.as_str(), r.url.path()), ("GET", "/quote"));
    }
    let mut keys: Vec<String> = requests.iter().flat_map(asked).collect();
    keys.sort();
    assert_eq!(keys, SYMBOLS.map(|s| format!("NSE:{s}")));
    let mut sizes: Vec<usize> = requests.iter().map(|r| asked(r).len()).collect();
    sizes.sort_unstable();
    sizes
}

#[tokio::test]
async fn quote_batches_at_config_cap_ac85() {
    within_30s(async {
        assert_eq!(batch_sizes(3).await, [1, 3, 3]);
        assert_eq!(batch_sizes(4).await, [3, 4]);
        assert_eq!(batch_sizes(7).await, [7]);
    })
    .await;
}

#[tokio::test]
async fn quote_failed_batch_makes_only_its_symbols_unknown_ac85() {
    within_30s(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(|r: &Request| {
                let keys = asked(r);
                if keys.iter().any(|k| k.ends_with("DDD")) {
                    return ResponseTemplate::new(500);
                }
                // A distinct price per symbol, so a mixed-up order shows.
                let data: Map<String, Value> = keys
                    .into_iter()
                    .map(|k| {
                        let price = u32::from(k.as_bytes()[k.len() - 1]);
                        (k, with_value("last_price", json!(price)))
                    })
                    .collect();
                ResponseTemplate::new(200).set_body_json(json!({"status": "success", "data": data}))
            })
            .mount(&server)
            .await;
        let config = KiteSection {
            max_quote_batch: 3,
            ..quote_cfg(&server.uri())
        };
        let got = quotes_of(&config).quotes(&SYMBOLS).await;
        let last: Vec<_> = got.into_iter().map(|r| r.map(|q| q.last)).collect();
        let unknown = Err(SourceError::Unavailable);
        // The middle batch (DDD, EEE, FFF) failed; "M" is 77.
        assert_eq!(
            last,
            [
                Ok(dec("65")),
                Ok(dec("66")),
                Ok(dec("67")),
                unknown,
                unknown,
                unknown,
                Ok(dec("77")),
            ]
        );
    })
    .await;
}

#[tokio::test]
async fn quote_no_symbols_sends_nothing_ac85() {
    within_30s(async {
        let server = serve_quote(full()).await;
        let got = quotes_of(&quote_cfg(&server.uri())).quotes(&[]).await;
        assert_eq!(got.len(), 0);
        assert_eq!(hits(&server).await, 0);
    })
    .await;
}

#[tokio::test]
async fn sec_quote_symbol_cannot_alter_request_ac85() {
    within_30s(async {
        let server = serve_quote(full()).await;
        let quotes = quotes_of(&quote_cfg(&server.uri()));
        let long = "A".repeat(200);
        for symbol in ["", long.as_str(), "IN\nFY", "IN\u{0}FY", "BSE:INFY"] {
            let got = quotes.quote(symbol).await;
            assert_eq!(got, Err(SourceError::Unavailable), "{symbol:?}");
        }
        assert_eq!(hits(&server).await, 0, "a bad symbol was sent");
        // A bad symbol does not spoil the good ones beside it.
        let got = quotes.quotes(&["M&M", "BSE:INFY", "TCS"]).await;
        assert!(got[0].is_ok() && got[2].is_ok(), "{got:?}");
        assert_eq!(got[1], Err(SourceError::Unavailable));
        let sent = &server.received_requests().await.unwrap()[0];
        assert!(sent.url.query().unwrap().contains("i=NSE%3AM%26M"));
        assert_eq!(asked(sent), ["NSE:M&M", "NSE:TCS"]);
    })
    .await;
}

#[tokio::test]
async fn sec_quote_without_valid_login_sends_nothing_ac83() {
    within_30s(async {
        let server = serve_quote(full()).await;
        let config = quote_cfg(&server.uri());
        let client = client_of(&config);
        // A blank token, then a token at its expiry time on the clock.
        for (token, at) in [("", now()), (TOKEN, ist(12, 6, 0, 0))] {
            let got = source_at(&client, &config, token, at).quote("INFY").await;
            assert_eq!(got, Err(SourceError::Unavailable), "{token:?} {at}");
        }
        assert_eq!(hits(&server).await, 0);
    })
    .await;
}

#[tokio::test]
async fn sec_quote_bad_reply_is_unknown_ac84() {
    within_30s(async {
        let rejected = r#"{"status":"error","error_type":"TokenException","data":{}}"#;
        let filler = "a".repeat(70_000);
        let oversize = format!(r#"{{"status":"success","data":{{}},"x":"{filler}"}}"#);
        let replies = [
            ResponseTemplate::new(403).set_body_string(rejected),
            ResponseTemplate::new(200).set_body_string(rejected),
            ResponseTemplate::new(200).set_body_string("not json"),
            ResponseTemplate::new(200).set_body_string(oversize),
        ];
        for reply in replies {
            let server = serve(reply).await;
            let config = KiteSection {
                max_retries: 3,
                ..quote_cfg(&server.uri())
            };
            let got = quotes_of(&config).quote("INFY").await;
            assert_eq!(got, Err(SourceError::Unavailable));
            assert_eq!(hits(&server).await, 1, "sent once, not retried");
        }
        // A redirect is not followed.
        let target = serve_quote(full()).await;
        let location = format!("{}/quote?i=NSE%3AINFY", target.uri());
        let redirect = ResponseTemplate::new(302).insert_header("Location", location.as_str());
        let server = serve(redirect).await;
        let got = quotes_of(&quote_cfg(&server.uri())).quote("INFY").await;
        assert_eq!(got, Err(SourceError::Unavailable));
        assert_eq!(hits(&target).await, 0);
    })
    .await;
}

/// One deadline of `request_timeout_secs` covers the queue wait, attempts and backoff.
#[tokio::test]
async fn sec_quote_total_wait_is_bounded_ac82() {
    within_30s(async {
        let replies = [
            ResponseTemplate::new(429).insert_header("Retry-After", "3600"),
            // Five retries with backoff would take over 4 s.
            ResponseTemplate::new(503),
            // Six attempts that each time out would take over 6 s.
            ResponseTemplate::new(200).set_delay(Duration::from_secs(10)),
        ];
        for reply in replies {
            let server = serve(reply).await;
            let config = KiteSection {
                connect_timeout_secs: 1,
                request_timeout_secs: 1,
                max_retries: 5,
                retry_base_ms: 500,
                ..quote_cfg(&server.uri())
            };
            let start = Instant::now();
            let got = quotes_of(&config).quote("INFY").await;
            let took = start.elapsed();
            assert_eq!(got, Err(SourceError::Unavailable));
            assert!(took < Duration::from_millis(1800), "{took:?}");
            let sent = hits(&server).await;
            tokio::time::sleep(Duration::from_millis(1500)).await;
            assert_eq!(hits(&server).await, sent, "sent after giving up");
        }
    })
    .await;
}

#[tokio::test]
async fn sec_quote_failures_leak_nothing_ac83() {
    let (capture, _guard) = capture_logs();
    within_30s(async {
        let body = r#"{"error_type":"GeneralException","message":"BODYLEAK"}"#;
        let reply = |status| ResponseTemplate::new(status).set_body_string(body);
        let replies = [
            reply(403),
            reply(429),
            reply(500),
            // A body without a success envelope, bad JSON, and a timeout.
            reply(200),
            ResponseTemplate::new(200).set_body_string("{BODYLEAK"),
            reply(200).set_delay(Duration::from_secs(4)),
        ];
        for reply in replies {
            let server = serve(reply).await;
            let config = KiteSection {
                connect_timeout_secs: 1,
                request_timeout_secs: 1,
                max_retries: 1,
                ..quote_cfg(&server.uri())
            };
            let quotes = quotes_of(&config);
            let error = quotes.quote("INFY").await.unwrap_err();
            let port = server.address().port().to_string();
            let shown = format!("{error} {error:?} {quotes:?}");
            assert_clean(&shown, "error or Debug", &[port]);
        }
    })
    .await;
    let logs = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert_clean(&logs, "log", &[]);
}
