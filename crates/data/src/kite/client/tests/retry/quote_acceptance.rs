//! LIVE slice 8a acceptance tests (AC-81..AC-86): REST quotes against a mock server on
//! 127.0.0.1. Real tokio clock (see the note in `retry.rs`); timing is a lower bound, plus
//! loose upper bounds.

use std::time::{Duration, Instant};

use bazaar_core::ports::{QuoteSnapshot, QuoteSource, SourceError};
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

fn source(client: &KiteClient, config: &KiteSection) -> KiteQuotes {
    KiteQuotes::new(
        client.clone(),
        config,
        Secret::new(KEY.into()),
        Secret::new(TOKEN.into()),
    )
}

fn quotes_of(config: &KiteSection) -> KiteQuotes {
    source(&client_of(config), config)
}

/// One instrument as Kite's `/quote` sends it. `timestamp` is the exchange time in IST.
fn full() -> Value {
    json!({
        "instrument_token": 408_065,
        "timestamp": "2026-12-11 10:15:30",
        "last_trade_time": "2026-12-11 10:15:02",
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
    assert_eq!(
        Bucket::for_path("/instruments/historical/1/day"),
        Bucket::Historical
    );
}

#[tokio::test]
async fn quote_bucket_paced_at_configured_rate_ac81() {
    within_30s(async {
        let server = serve(ResponseTemplate::new(200).set_body_string(OK_BODY)).await;
        // Every other bucket is fast: only `quote_per_sec` can slow these down.
        let config = KiteSection {
            quote_per_sec: 2,
            ..quote_cfg(&server.uri())
        };
        let client = client_of(&config);
        let start = Instant::now();
        // The three paths share the one quote lane.
        for path in ["/quote", "/quote/ohlc", "/quote/ltp"] {
            get_path(&client, path).await.unwrap();
        }
        let took = start.elapsed();
        assert!(took >= Duration::from_millis(1000), "{took:?}");
        assert!(took < Duration::from_secs(5), "{took:?}");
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
        waiter.abort();
    })
    .await;
}

#[tokio::test]
async fn quote_wait_past_request_timeout_is_unknown_and_never_sent_ac82() {
    within_30s(async {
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
    })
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
async fn quote_full_answer_gives_exact_decimals_from_the_quote_endpoint_ac84() {
    within_30s(async {
        let server = serve_quote(full()).await;
        let quotes = quotes_of(&quote_cfg(&server.uri()));
        let got = quotes.quote("INFY").await.unwrap();
        assert_eq!(got.last, dec("1412.95"));
        assert_eq!(got.lower_circuit, Some(dec("1250.7")));
        assert_eq!(got.upper_circuit, Some(dec("1528.6")));
        let sent = &server.received_requests().await.unwrap()[0];
        assert_eq!(sent.url.path(), "/quote");
        let keys = asked(sent);
        assert_eq!(keys.len(), 1);
        assert!(keys[0].ends_with("INFY"), "{keys:?}");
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
        // A quote from long ago: its own time is kept, so its age against the Clock is real.
        let old = with_value("timestamp", json!("2020-01-02 09:15:07"));
        let got = read_one(old).await.unwrap();
        assert_eq!(got.at_ist_rfc3339, "2020-01-02T09:15:07+05:30");
        let got = read_one(full()).await.unwrap();
        assert_eq!(got.at_ist_rfc3339, "2026-12-11T10:15:30+05:30");
    })
    .await;
}

const SYMBOLS: [&str; 5] = ["AAA", "BBB", "CCC", "DDD", "EEE"];

/// Request sizes for the five symbols at this batch cap.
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
    let mut keys: Vec<String> = requests.iter().flat_map(asked).collect();
    keys.sort();
    assert_eq!(keys.len(), SYMBOLS.len(), "{keys:?}");
    for (key, symbol) in keys.iter().zip(SYMBOLS) {
        assert!(key.ends_with(symbol), "{key} {symbol}");
    }
    let mut sizes: Vec<usize> = requests.iter().map(|r| asked(r).len()).collect();
    sizes.sort_unstable();
    sizes
}

#[tokio::test]
async fn quote_batches_at_config_cap_ac85() {
    within_30s(async {
        assert_eq!(batch_sizes(2).await, [1, 2, 2]);
        assert_eq!(batch_sizes(3).await, [2, 3]);
        assert_eq!(batch_sizes(5).await, [5]);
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
                if keys.iter().any(|k| k.ends_with("CCC")) {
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
            max_quote_batch: 2,
            ..quote_cfg(&server.uri())
        };
        let got = quotes_of(&config).quotes(&SYMBOLS).await;
        let last: Vec<_> = got.into_iter().map(|r| r.map(|q| q.last)).collect();
        let unknown = Err(SourceError::Unavailable);
        assert_eq!(
            last,
            [
                Ok(dec("65")),
                Ok(dec("66")),
                unknown,
                unknown,
                Ok(dec("69"))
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
        assert!(got.is_empty());
        assert_eq!(hits(&server).await, 0);
    })
    .await;
}
