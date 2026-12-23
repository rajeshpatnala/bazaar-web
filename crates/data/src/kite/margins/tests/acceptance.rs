//! LIVE slice 8b acceptance tests (AC-87): order margins from `POST /margins/orders` against a
//! mock server on 127.0.0.1. Written before the code; no real Kite, no `secrets/`.
//!
//! Unknown is never a number: every failure names its `MarginUnknown` reason, and through the
//! `MarginSource` port it is `SourceError::Unavailable` with that reason in one warning (the
//! variant name; case and `_` are not significant). Round trips run on the REAL tokio clock
//! (AC-36) inside a 30 s outer timeout; "now" comes only from the fake `Clock`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::large_futures
)]

use std::future::Future;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bazaar_core::clock::Clock;
use bazaar_core::config::{DataConfig, KiteSection, parse_str};
use bazaar_core::ports::{MarginSource, SourceError};
use bazaar_core::secret::{AccessToken, Secret};
use chrono::{DateTime, TimeZone};
use chrono_tz::{Asia::Kolkata, Tz};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use wiremock::Request;

use crate::kite::client::{KiteClient, KiteCredentials, Scheme};
use crate::kite::test_server::{Mock, MockServer, ResponseTemplate, method, path, raw_server};
use crate::kite::{KiteMargins, MarginUnknown};

const KEY: &str = "KEY-zzz111";
const TOKEN: &str = "TOKEN-zzz222";
const MAX_BYTES: u64 = 4096;

// ---------------------------------------------------------------- fakes and helpers

#[derive(Clone)]
struct FakeClock(Arc<Mutex<DateTime<Tz>>>);

impl FakeClock {
    fn set(&self, now: DateTime<Tz>) {
        *self.0.lock().unwrap() = now;
    }
}

impl Clock for FakeClock {
    fn now_ist(&self) -> DateTime<Tz> {
        *self.0.lock().unwrap()
    }
}

fn ist(day: u32, h: u32, m: u32, s: u32) -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(2026, 12, day, h, m, s).unwrap()
}

/// The login's token; it expires at 06:00 IST on the 12th.
fn token_of(value: &str) -> AccessToken {
    AccessToken::new(Secret::new(value.into()), ist(12, 6, 0, 0))
}

fn shipped() -> KiteSection {
    let text = include_str!("../../../../../../config/data.toml");
    parse_str::<DataConfig>(text).unwrap().kite.unwrap()
}

/// Local server, large rate limits and generous timeouts. Retries are ON, so "sent once" is a
/// property of the margins call and not of `max_retries = 0`.
fn cfg(base: &str) -> KiteSection {
    KiteSection {
        api_base: base.to_owned(),
        allowed_hosts: vec!["127.0.0.1".to_owned()],
        connect_timeout_secs: 10,
        request_timeout_secs: 10,
        max_response_bytes: MAX_BYTES,
        historical_per_sec: 1000,
        default_per_sec: 1000,
        max_retries: 3,
        retry_base_ms: 50,
        retry_max_ms: 1000,
        max_queued_requests: 64,
        ..shipped()
    }
}

/// As `cfg`, with the 1 s request timeout.
fn quick(base: &str) -> KiteSection {
    KiteSection {
        connect_timeout_secs: 1,
        request_timeout_secs: 1,
        ..cfg(base)
    }
}

/// The source, its fake clock (10:16:10 IST on the 11th) and the login's token.
struct Rig {
    margins: KiteMargins,
    clock: FakeClock,
    token: AccessToken,
}

impl Rig {
    fn new(config: &KiteSection) -> Self {
        let client = KiteClient::build(config, Scheme::LoopbackHttp).unwrap();
        Self::with_client(client, config)
    }

    fn with_client(client: KiteClient, config: &KiteSection) -> Self {
        let clock = FakeClock(Arc::new(Mutex::new(ist(11, 10, 16, 10))));
        let margins = KiteMargins::new(
            client,
            config,
            Secret::new(KEY.into()),
            Arc::new(clock.clone()),
        );
        Self {
            margins,
            clock,
            token: token_of(TOKEN),
        }
    }

    async fn ask(
        &self,
        symbol: &str,
        qty: u32,
        is_buy: bool,
        product: &str,
    ) -> Result<Decimal, MarginUnknown> {
        self.margins
            .margin(&self.token, symbol, qty, is_buy, product)
            .await
    }

    /// Buy 10 INFY, delivery.
    async fn infy(&self) -> Result<Decimal, MarginUnknown> {
        self.ask("INFY", 10, true, "CNC").await
    }

    /// The same order through the core port.
    async fn infy_port(&self) -> Result<Decimal, SourceError> {
        self.margins
            .with_token(&self.token)
            .required_margin("INFY", 10, true, "CNC")
            .await
    }
}

fn dec(text: &str) -> Decimal {
    Decimal::from_str_exact(text).unwrap()
}

/// One row as Kite's order-margins reply sends it. Every component differs from `total`, and
/// `charges` holds its own nested `total`.
fn row() -> Value {
    json!({
        "type": "equity",
        "tradingsymbol": "INFY",
        "exchange": "NSE",
        "span": 101,
        "exposure": 102,
        "option_premium": 103,
        "additional": 104,
        "bo": 0,
        "cash": 105,
        "var": 106,
        "pnl": {"realised": 0, "unrealised": 0},
        "leverage": 1,
        "charges": {"total": 16.5},
        "total": 1498.25
    })
}

fn envelope(data: &Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({"status": "success", "data": data}))
}

fn good() -> ResponseTemplate {
    envelope(&json!([row()]))
}

/// A success reply whose `total` is exactly the text `total`, not a re-encoded float.
fn with_total_text(total: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_string(format!(
        r#"{{"status":"success","data":[{{"type":"equity","tradingsymbol":"INFY","exchange":"NSE","var":106,"total":{total}}}]}}"#
    ))
}

async fn serve(reply: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(reply)
        .mount(&server)
        .await;
    server
}

/// Answers `first` once, then `rest` for every later request.
async fn serve_then(first: ResponseTemplate, rest: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(first)
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(rest)
        .mount(&server)
        .await;
    server
}

/// The one order in a request body.
fn order_of(request: &Request) -> Value {
    let body: Value = serde_json::from_slice(&request.body).expect("the body is JSON");
    let orders = body.as_array().expect("the body is a JSON array");
    assert_eq!(orders.len(), 1, "one order per call: {body}");
    orders[0].clone()
}

/// Answers a good row under whatever symbol was asked.
async fn serve_echo() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(|r: &Request| {
            let mut reply = row();
            reply["tradingsymbol"] = order_of(r)["tradingsymbol"].clone();
            envelope(&json!([reply]))
        })
        .mount(&server)
        .await;
    server
}

async fn hits(server: &MockServer) -> usize {
    server.received_requests().await.unwrap().len()
}

/// Every test body runs inside this: a hang fails the test instead of the run.
async fn within_30s<F: Future>(body: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(30), body)
        .await
        .expect("test body exceeded 30 s")
}

// ---------------------------------------------------------------- the good answer

#[tokio::test]
async fn margins_returns_total_exactly_as_sent_ac87() {
    within_30s(async {
        // 19 significant digits: an f64 on the way would give 12345678901234568.
        let big = "12345678901234567.89";
        let server = serve_then(with_total_text(big), with_total_text("1234.05")).await;
        let rig = Rig::new(&cfg(&server.uri()));
        assert_eq!(rig.infy().await, Ok(dec(big)));
        // The same order again is asked again: the new figure, never a cached one.
        assert_eq!(rig.infy().await, Ok(dec("1234.05")));
        assert_eq!(hits(&server).await, 2);

        // `total`, never a component, a sum of them or `charges.total`.
        let server = serve(good()).await;
        let rig = Rig::new(&cfg(&server.uri()));
        assert_eq!(rig.infy().await, Ok(dec("1498.25")));
        assert_eq!(rig.infy_port().await, Ok(dec("1498.25")));
        assert_eq!(hits(&server).await, 2);
    })
    .await;
}

#[tokio::test]
async fn margins_uses_total_field_as_decimal_ac87() {
    within_30s(async {
        // More digits than an f64 holds, and the smallest amounts.
        for text in ["12345.678901234567891", "25000.00", "0.05"] {
            let server = serve(with_total_text(text)).await;
            let rig = Rig::new(&cfg(&server.uri()));
            assert_eq!(rig.infy().await, Ok(dec(text)), "{text}");
            assert_eq!(rig.infy_port().await, Ok(dec(text)), "{text}");
        }
    })
    .await;
}

#[tokio::test]
async fn margins_never_returns_cached_figure_ac87() {
    within_30s(async {
        let server = MockServer::start().await;
        for reply in [
            with_total_text("20000.00"),
            ResponseTemplate::new(503),
            with_total_text("40000.00"),
            ResponseTemplate::new(503),
        ] {
            Mock::given(method("POST"))
                .respond_with(reply)
                .up_to_n_times(1)
                .mount(&server)
                .await;
        }
        let rig = Rig::new(&cfg(&server.uri()));
        assert_eq!(rig.infy().await, Ok(dec("20000.00")));
        // The same order again, and Kite fails: not Rs 20,000.
        assert_eq!(rig.infy().await, Err(MarginUnknown::Refused));
        // Twice the quantity is asked afresh and gets its own figure.
        let doubled = rig.ask("INFY", 20, true, "CNC").await;
        assert_eq!(doubled, Ok(dec("40000.00")));
        assert_eq!(rig.infy_port().await, Err(SourceError::Unavailable));
        let requests = server.received_requests().await.unwrap();
        let sent: Vec<_> = requests
            .iter()
            .map(|r| order_of(r)["quantity"].clone())
            .collect();
        assert_eq!(sent, [json!(10), json!(10), json!(20), json!(10)]);
    })
    .await;
}

#[tokio::test]
async fn margins_request_shape_sec_only_post_is_margins_orders_ac87() {
    within_30s(async {
        let server = serve_echo().await;
        let config = cfg(&server.uri());
        let rig = Rig::new(&config);
        rig.ask("INFY", 37, true, "CNC").await.unwrap();
        rig.ask("TCS", 250, false, "MIS").await.unwrap();
        rig.ask("SBIN", 1500, false, "NRML").await.unwrap();

        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 3, "one request per call");
        let wanted = [
            ("INFY", 37, "BUY", "CNC"),
            ("TCS", 250, "SELL", "MIS"),
            ("SBIN", 1500, "SELL", "NRML"),
        ];
        for (request, (symbol, qty, side, product)) in requests.iter().zip(wanted) {
            assert_eq!(request.method.as_str(), "POST");
            assert_eq!(request.url.path(), "/margins/orders");
            assert_eq!(request.url.query(), None);
            let header = |name: &str| -> Vec<&str> {
                let all = request.headers.get_all(name);
                all.iter().map(|v| v.to_str().unwrap()).collect()
            };
            assert_eq!(header("content-type"), ["application/json"]);
            assert_eq!(header("x-kite-version"), [config.api_version.as_str()]);
            assert_eq!(header("authorization"), [format!("token {KEY}:{TOKEN}")]);
            let body = String::from_utf8(request.body.clone()).unwrap();
            assert!(!body.contains(KEY) && !body.contains(TOKEN), "{body}");

            let order = order_of(request);
            assert_eq!(order["exchange"], json!("NSE"));
            assert_eq!(order["tradingsymbol"], json!(symbol));
            assert_eq!(order["transaction_type"], json!(side));
            assert_eq!(order["variety"], json!("regular"));
            assert_eq!(order["product"], json!(product));
            // The port carries no price, so the margin is asked at market.
            assert_eq!(order["order_type"], json!("MARKET"));
            assert_eq!(order["quantity"], json!(qty));
        }
    })
    .await;
}

#[tokio::test]
async fn sec_margins_input_cannot_alter_request_ac87() {
    within_30s(async {
        let server = serve_echo().await;
        let rig = Rig::new(&cfg(&server.uri()));
        // Quotes, a backslash and braces stay inside the one string.
        let hostile = r#"A","quantity",999,"x\{}]"#;
        for symbol in ["M&M", hostile] {
            let got = rig.ask(symbol, 10, true, "CNC").await;
            assert_eq!(got, Ok(dec("1498.25")), "{symbol:?}");
            let requests = server.received_requests().await.unwrap();
            let order = order_of(requests.last().unwrap());
            assert_eq!(order["tradingsymbol"], json!(symbol));
            assert_eq!(order["quantity"], json!(10));
            assert_eq!(order["transaction_type"], json!("BUY"));
            assert_eq!(order["product"], json!("CNC"));
        }
        assert_eq!(hits(&server).await, 2);

        let long = "A".repeat(200);
        let bad_symbols = [
            "",
            long.as_str(),
            "IN\nFY",
            "IN\u{0}FY",
            "INFY\r",
            "BSE:INFY",
        ];
        for symbol in bad_symbols {
            let got = rig.ask(symbol, 10, true, "CNC").await;
            assert_eq!(got, Err(MarginUnknown::InvalidRequest), "{symbol:?}");
        }
        let got = rig.ask("INFY", 0, true, "CNC").await;
        assert_eq!(got, Err(MarginUnknown::InvalidRequest), "qty 0");
        for product in ["", "cnc", "CO", "BO", "CNC ", "MIS\n", "CNC&x=1"] {
            let got = rig.ask("INFY", 10, true, product).await;
            assert_eq!(got, Err(MarginUnknown::InvalidRequest), "{product:?}");
        }
        let port = rig.margins.with_token(&rig.token);
        let got = port.required_margin("INFY", 0, true, "CNC").await;
        assert_eq!(got, Err(SourceError::Unavailable));
        assert_eq!(hits(&server).await, 2, "a refused order was sent");
    })
    .await;
}

// ---------------------------------------------------------------- login

#[tokio::test]
async fn sec_margins_without_valid_login_sends_nothing_ac87() {
    within_30s(async {
        let server = serve(good()).await;
        let mut rig = Rig::new(&cfg(&server.uri()));
        assert_eq!(rig.infy().await, Ok(dec("1498.25")));

        // The same source, with a blank token (logged out).
        rig.token = token_of("");
        assert_eq!(rig.infy().await, Err(MarginUnknown::LoginRequired));
        assert_eq!(rig.infy_port().await, Err(SourceError::Unavailable));

        // The same source and token, at and after its 06:00 IST expiry on the clock.
        rig.token = token_of(TOKEN);
        for at in [ist(12, 6, 0, 0), ist(12, 9, 30, 0)] {
            rig.clock.set(at);
            assert_eq!(rig.infy().await, Err(MarginUnknown::LoginRequired), "{at}");
            assert_eq!(rig.infy_port().await, Err(SourceError::Unavailable));
        }
        assert_eq!(hits(&server).await, 1, "sent without a valid login");

        // A new login's token takes effect at once: the source keeps none of its own.
        rig.clock.set(ist(11, 11, 0, 0));
        rig.token = token_of("TOKEN-second");
        assert_eq!(rig.infy().await, Ok(dec("1498.25")));
        let requests = server.received_requests().await.unwrap();
        let sent = requests[1].headers.get("authorization").unwrap();
        assert_eq!(sent.to_str().unwrap(), format!("token {KEY}:TOKEN-second"));
    })
    .await;
}

#[tokio::test]
async fn sec_margins_rejected_session_is_login_required_and_sent_once_ac87() {
    within_30s(async {
        let rejected = r#"{"status":"error","error_type":"TokenException","message":"x"}"#;
        let server = serve_then(good(), ResponseTemplate::new(403).set_body_string(rejected)).await;
        let rig = Rig::new(&cfg(&server.uri()));
        assert_eq!(rig.infy().await, Ok(dec("1498.25")));
        assert_eq!(rig.infy().await, Err(MarginUnknown::LoginRequired));
        assert_eq!(hits(&server).await, 2, "sent once, not retried");
    })
    .await;
}

// ---------------------------------------------------------------- failed calls

#[tokio::test]
async fn margins_fail_is_unknown_ac87() {
    within_30s(async {
        // A refused call. Each reply follows one good answer on the same source, so a cached
        // figure would show. A 429, 500 or 503 would be retried for a GET; this POST is not.
        let body = r#"{"status":"error","error_type":"InputException","data":[]}"#;
        // A 200 that does not say success, even though it carries a full row.
        let not_success = json!({"status": "error", "data": [row()]});
        let refused = [
            ("403", ResponseTemplate::new(403)),
            ("429", ResponseTemplate::new(429)),
            ("500", ResponseTemplate::new(500)),
            ("503", ResponseTemplate::new(503)),
            ("400", ResponseTemplate::new(400).set_body_string(body)),
            (
                "201",
                ResponseTemplate::new(201)
                    .set_body_json(json!({"status": "success", "data": [row()]})),
            ),
            (
                "200 status=error",
                ResponseTemplate::new(200).set_body_json(not_success),
            ),
        ];
        for (name, reply) in refused {
            let server = serve_then(good(), reply).await;
            let rig = Rig::new(&cfg(&server.uri()));
            assert_eq!(rig.infy().await, Ok(dec("1498.25")), "{name}");
            assert_eq!(rig.infy().await, Err(MarginUnknown::Refused), "{name}");
            assert_eq!(hits(&server).await, 2, "{name}: sent once, not retried");
            assert_eq!(
                rig.infy_port().await,
                Err(SourceError::Unavailable),
                "{name}"
            );
            assert_eq!(hits(&server).await, 3, "{name}: sent once, not retried");
        }

        // A reply that cannot be read.
        let filler = "a".repeat(5000);
        let oversize = json!({"status": "success", "data": [row()], "x": filler});
        let unreadable = [
            (
                "not json",
                ResponseTemplate::new(200).set_body_string("not json"),
            ),
            (
                "cut off",
                ResponseTemplate::new(200).set_body_string(r#"{"status":"success","data":[{"#),
            ),
            ("empty", ResponseTemplate::new(200)),
            (
                "too large",
                ResponseTemplate::new(200).set_body_json(oversize),
            ),
        ];
        for (name, reply) in unreadable {
            let server = serve_then(good(), reply).await;
            let rig = Rig::new(&cfg(&server.uri()));
            assert_eq!(rig.infy().await, Ok(dec("1498.25")), "{name}");
            assert_eq!(rig.infy().await, Err(MarginUnknown::BadReply), "{name}");
            assert_eq!(hits(&server).await, 2, "{name}: sent once, not retried");
        }

        // A dropped connection.
        let base = raw_server(String::new(), 0);
        let rig = Rig::new(&cfg(&base));
        assert_eq!(rig.infy().await, Err(MarginUnknown::Refused), "dropped");

        // Nothing listening: the port is free again once the listener is dropped.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", closed.local_addr().unwrap());
        drop(closed);
        let rig = Rig::new(&cfg(&base));
        assert_eq!(rig.infy().await, Err(MarginUnknown::Refused), "no server");
        assert_eq!(rig.infy_port().await, Err(SourceError::Unavailable));
    })
    .await;
}

#[tokio::test]
async fn margins_fail_redirect_is_not_followed_ac87() {
    within_30s(async {
        // 307 and 308 would repeat the POST, with its body, at the new address.
        for status in [302, 307, 308] {
            let target = serve(good()).await;
            let location = format!("{}/margins/orders", target.uri());
            let reply = ResponseTemplate::new(status).insert_header("Location", location.as_str());
            let server = serve(reply).await;
            let rig = Rig::new(&cfg(&server.uri()));
            assert_eq!(rig.infy().await, Err(MarginUnknown::Refused), "{status}");
            assert_eq!(hits(&server).await, 1, "{status}");
            assert_eq!(hits(&target).await, 0, "{status} was followed");
        }
    })
    .await;
}

#[tokio::test]
async fn margins_timeout_is_unknown_and_never_sent_again_ac87() {
    within_30s(async {
        // A good answer that arrives after the 1 s limit, following a good one in time.
        let server = serve_then(good(), good().set_delay(Duration::from_secs(10))).await;
        let rig = Rig::new(&quick(&server.uri()));
        assert_eq!(rig.infy().await, Ok(dec("1498.25")));
        let start = Instant::now();
        assert_eq!(rig.infy().await, Err(MarginUnknown::Timeout));
        assert!(start.elapsed() < Duration::from_millis(2500));
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(hits(&server).await, 2, "sent again after giving up");
    })
    .await;
}

#[tokio::test]
async fn sec_margins_total_wait_is_bounded_ac87() {
    within_30s(async {
        let server = serve(good()).await;
        let config = KiteSection {
            default_per_sec: 1,
            ..quick(&server.uri())
        };
        let rig = Rig::new(&config);
        let start = Instant::now();
        // Slots fall at about 0, 1, 2 and 3 s; the last two are past the 1 s limit, which
        // covers the queue wait too.
        let (a, b, c, d) = tokio::join!(rig.infy(), rig.infy(), rig.infy(), rig.infy());
        let took = start.elapsed();
        let got = [a, b, c, d];
        assert_eq!(got[0], Ok(dec("1498.25")), "{got:?}");
        assert_eq!(got[2], Err(MarginUnknown::Timeout), "{got:?}");
        assert_eq!(got[3], Err(MarginUnknown::Timeout), "{got:?}");
        assert!(took < Duration::from_millis(2500), "{took:?}");
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert!(hits(&server).await <= 2, "a given-up call was sent later");
    })
    .await;
}

#[tokio::test]
async fn margins_fail_full_queue_is_busy_ac87() {
    within_30s(async {
        let server = serve(good()).await;
        let config = KiteSection {
            default_per_sec: 1,
            max_queued_requests: 1,
            ..cfg(&server.uri())
        };
        let rig = Arc::new(Rig::new(&config));
        rig.infy().await.unwrap();
        let waiter = {
            let rig = rig.clone();
            tokio::spawn(async move { rig.infy().await })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        let start = Instant::now();
        assert_eq!(rig.infy().await, Err(MarginUnknown::Busy));
        assert!(start.elapsed() < Duration::from_millis(500), "busy waited");
        assert_eq!(hits(&server).await, 1, "a refused call was sent");
        waiter.abort();
    })
    .await;
}

#[tokio::test]
async fn sec_margins_waits_in_the_shared_default_bucket_ac87() {
    within_30s(async {
        let server = serve(good()).await;
        Mock::given(method("GET"))
            .and(path("/user/profile"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        let config = KiteSection {
            default_per_sec: 1,
            ..cfg(&server.uri())
        };
        let client = KiteClient::build(&config, Scheme::LoopbackHttp).unwrap();
        let rig = Rig::with_client(client.clone(), &config);
        let (key, token) = (Secret::new(KEY.into()), Secret::new(TOKEN.into()));
        let credentials = KiteCredentials {
            api_key: &key,
            access_token: &token,
        };
        let start = Instant::now();
        // Another user of the same client spends this second's slot.
        client
            .get_bytes("/user/profile", &[], credentials)
            .await
            .unwrap();
        // So the first margin call waits its turn: a limiter of its own, or another
        // bucket, would send at once.
        rig.infy().await.unwrap();
        assert!(start.elapsed() >= Duration::from_secs(1), "not shared");
    })
    .await;
}

// ---------------------------------------------------------------- missing or wrong fields

#[tokio::test]
async fn margins_missing_field_is_unknown_ac87() {
    within_30s(async {
        // Each reply follows one good answer on the same source.
        async fn after_good(reply: ResponseTemplate) -> Result<Decimal, MarginUnknown> {
            let server = serve_then(good(), reply).await;
            let rig = Rig::new(&cfg(&server.uri()));
            assert_eq!(rig.infy().await, Ok(dec("1498.25")));
            let got = rig.infy().await;
            assert_eq!(hits(&server).await, 2);
            got
        }
        let changed = |field: &str, value: Option<Value>| {
            let mut changed = row();
            match value {
                Some(v) => changed[field] = v,
                None => {
                    changed.as_object_mut().unwrap().remove(field);
                }
            }
            changed
        };

        // No usable `total`, although every component and `charges.total` are there.
        let bad_totals = [
            None,
            Some(Value::Null),
            Some(json!("1498.25")),
            Some(json!("")),
            Some(json!(true)),
            Some(json!({"amount": 1498.25})),
        ];
        for total in bad_totals {
            let got = after_good(envelope(&json!([changed("total", total.clone())]))).await;
            assert_eq!(got, Err(MarginUnknown::MissingTotal), "{total:?}");
        }
        // A number no Decimal can hold is not rounded or cut to fit.
        for text in ["1e400", "123456789012345678901234567890123"] {
            let got = after_good(with_total_text(text)).await;
            assert_eq!(got, Err(MarginUnknown::MissingTotal), "{text}");
        }

        // Not exactly one row for the order asked: never another row's figure.
        let other = changed("tradingsymbol", Some(json!("TCS")));
        let bad_rows = [
            ("no row", json!([])),
            ("two rows", json!([row(), row()])),
            ("right row second", json!([other, row()])),
            ("other symbol", json!([other])),
            (
                "other exchange",
                json!([changed("exchange", Some(json!("BSE")))]),
            ),
            (
                "derivative exchange",
                json!([changed("exchange", Some(json!("NFO")))]),
            ),
            ("no exchange", json!([changed("exchange", None)])),
            (
                "null exchange",
                json!([changed("exchange", Some(Value::Null))]),
            ),
            ("no symbol", json!([changed("tradingsymbol", None)])),
            (
                "null symbol",
                json!([changed("tradingsymbol", Some(Value::Null))]),
            ),
            ("object, not array", row()),
            ("null data", Value::Null),
            ("number data", json!(1498.25)),
            ("row is a number", json!([1498.25])),
        ];
        for (name, data) in bad_rows {
            let got = after_good(envelope(&data)).await;
            assert_eq!(got, Err(MarginUnknown::BadReply), "{name}");
        }
        // No `data` key at all.
        let bare = ResponseTemplate::new(200).set_body_json(json!({"status": "success"}));
        assert_eq!(after_good(bare).await, Err(MarginUnknown::BadReply));

        // Through the port it is Unknown, never 0.
        let server = serve(envelope(&json!([changed("total", None)]))).await;
        let rig = Rig::new(&cfg(&server.uri()));
        assert_eq!(rig.infy_port().await, Err(SourceError::Unavailable));
    })
    .await;
}

#[tokio::test]
async fn margins_non_positive_total_is_unknown_ac87() {
    within_30s(async {
        // A Rs 0 figure would let every funds check pass, so it is Unknown on both sides.
        for total in ["0", "0.0", "0.00", "-100.00", "-1498.25"] {
            for is_buy in [true, false] {
                let case = format!("{total}, buy {is_buy}");
                let server = serve_then(good(), with_total_text(total)).await;
                let rig = Rig::new(&cfg(&server.uri()));
                assert_eq!(rig.infy().await, Ok(dec("1498.25")), "{case}");
                let got = rig.ask("INFY", 10, is_buy, "CNC").await;
                assert_eq!(got, Err(MarginUnknown::NonPositive), "{case}");
                let port = rig.margins.with_token(&rig.token);
                let got = port.required_margin("INFY", 10, is_buy, "CNC").await;
                assert_eq!(got, Err(SourceError::Unavailable), "{case}");
                assert_eq!(hits(&server).await, 3, "{case}: sent once each");
            }
        }
    })
    .await;
}

// ---------------------------------------------------------------- nothing leaks

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Self;

    fn make_writer(&'a self) -> Self {
        self.clone()
    }
}

/// Everything this thread logs, at every level.
fn capture_logs() -> (Capture, tracing::subscriber::DefaultGuard) {
    let capture = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(capture.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    (capture, tracing::subscriber::set_default(subscriber))
}

/// The reasons a caller of the port can only see in the log.
const REASONS: [&str; 8] = [
    "loginrequired",
    "invalidrequest",
    "busy",
    "timeout",
    "refused",
    "badreply",
    "missingtotal",
    "nonpositive",
];

/// Where the margin source's own log lines come from.
const TARGET: &str = "bazaar_data::kite::margins:";

/// One failed call through the port logs one warning that names `reason` and no other reason.
async fn assert_logs_reason(capture: &Capture, rig: &Rig, qty: u32, reason: &str) {
    capture.0.lock().unwrap().clear();
    let got = rig
        .margins
        .with_token(&rig.token)
        .required_margin("INFY", qty, true, "CNC")
        .await;
    assert_eq!(got, Err(SourceError::Unavailable), "{reason}");
    let logs = capture.text();
    // Only what follows the target is the message and its fields. Lower case without `_`,
    // so `MissingTotal` and `missing_total` read the same.
    let warnings: Vec<String> = logs
        .lines()
        .filter(|l| l.contains(" WARN "))
        .filter_map(|l| l.split_once(TARGET))
        .map(|(_, rest)| rest.to_lowercase().replace('_', ""))
        .collect();
    assert_eq!(warnings.len(), 1, "{reason}: {logs}");
    assert!(warnings[0].contains(reason), "{reason} not named: {logs}");
    for other in REASONS.iter().filter(|r| **r != reason) {
        assert!(
            !warnings[0].contains(other),
            "{reason} also names {other}: {logs}"
        );
    }
}

#[tokio::test]
async fn margins_fail_is_unknown_through_the_port_and_logs_the_reason_ac87() {
    let (capture, _guard) = capture_logs();
    within_30s(async {
        let rejected = r#"{"status":"error","error_type":"TokenException"}"#;
        let no_total = json!([{"tradingsymbol": "INFY", "exchange": "NSE"}]);
        let cases = [
            (ResponseTemplate::new(500), "refused"),
            (ResponseTemplate::new(429), "refused"),
            (
                ResponseTemplate::new(403).set_body_string(rejected),
                "loginrequired",
            ),
            (
                ResponseTemplate::new(200).set_body_string("not json"),
                "badreply",
            ),
            (envelope(&json!([])), "badreply"),
            (envelope(&no_total), "missingtotal"),
            (with_total_text("0"), "nonpositive"),
            (good().set_delay(Duration::from_secs(10)), "timeout"),
        ];
        for (reply, reason) in cases {
            let server = serve(reply).await;
            let rig = Rig::new(&quick(&server.uri()));
            assert_logs_reason(&capture, &rig, 10, reason).await;
        }

        // Refused before anything is sent.
        let server = serve(good()).await;
        let mut rig = Rig::new(&cfg(&server.uri()));
        assert_logs_reason(&capture, &rig, 0, "invalidrequest").await;
        rig.token = token_of("");
        assert_logs_reason(&capture, &rig, 10, "loginrequired").await;
        assert_eq!(hits(&server).await, 0);

        // A full queue.
        let config = KiteSection {
            default_per_sec: 1,
            max_queued_requests: 1,
            ..cfg(&server.uri())
        };
        let rig = Arc::new(Rig::new(&config));
        rig.infy().await.unwrap();
        let waiter = {
            let rig = rig.clone();
            tokio::spawn(async move { rig.infy().await })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_logs_reason(&capture, &rig, 10, "busy").await;
        waiter.abort();
    })
    .await;
}

/// No key, token, symbol, body text, header or address in `text`.
fn assert_clean(text: &str, what: &str, extra: &[String]) {
    let lower = text.to_lowercase();
    let fixed = [
        KEY,
        TOKEN,
        "SYMLEAK",
        "BODYLEAK",
        "tradingsymbol",
        "authorization",
        "127.0.0.1",
        "localhost",
        "http://",
    ];
    for leak in fixed
        .iter()
        .copied()
        .chain(extra.iter().map(String::as_str))
    {
        assert!(
            !lower.contains(&leak.to_lowercase()),
            "{what} leaks {leak}: {text}"
        );
    }
}

#[tokio::test]
async fn sec_margins_failures_leak_nothing_ac87() {
    let (capture, _guard) = capture_logs();
    within_30s(async {
        let body = r#"{"status":"error","error_type":"GeneralException","message":"BODYLEAK"}"#;
        let reply = |status| ResponseTemplate::new(status).set_body_string(body);
        let no_total = json!([{"tradingsymbol": "SYMLEAK", "note": "BODYLEAK"}]);
        let wrong_row = json!([{"tradingsymbol": "BODYLEAK", "total": 5}]);
        let replies = [
            reply(403),
            reply(429),
            reply(500),
            reply(200),
            ResponseTemplate::new(200).set_body_string("{BODYLEAK"),
            envelope(&no_total),
            envelope(&wrong_row),
            reply(200).set_delay(Duration::from_secs(4)),
        ];
        for reply in replies {
            let server = serve(reply).await;
            let rig = Rig::new(&quick(&server.uri()));
            let error = rig.ask("SYMLEAK", 10, true, "CNC").await.unwrap_err();
            let port = rig.margins.with_token(&rig.token);
            let through_port = port
                .required_margin("SYMLEAK", 10, true, "CNC")
                .await
                .unwrap_err();
            let number = server.address().port().to_string();
            let shown = format!(
                "{error} {error:?} {through_port} {through_port:?} {:?}",
                rig.margins
            );
            assert_clean(&shown, "error or Debug", &[number]);
        }

        // Refused before anything is sent: the rejected input is not echoed.
        let server = serve(good()).await;
        let rig = Rig::new(&cfg(&server.uri()));
        let forged = "SYMLEAK\n2026-12-11T04:46:10Z  WARN bazaar_data::kite::margins: SYMLEAK";
        let refused = [
            ("BSE:SYMLEAK", "CNC", 11, MarginUnknown::InvalidRequest),
            (forged, "CNC", 11, MarginUnknown::InvalidRequest),
            ("INFY", "SYMLEAK", 11, MarginUnknown::InvalidRequest),
            // The token expired at 06:00 IST on the 12th.
            ("SYMLEAK", "CNC", 12, MarginUnknown::LoginRequired),
        ];
        for (symbol, product, day, reason) in refused {
            rig.clock.set(ist(day, 10, 16, 10));
            let error = rig.ask(symbol, 10, true, product).await.unwrap_err();
            assert_eq!(error, reason, "{symbol:?} {product}");
            let port = rig.margins.with_token(&rig.token);
            let through_port = port
                .required_margin(symbol, 10, true, product)
                .await
                .unwrap_err();
            let shown = format!(
                "{error} {error:?} {through_port} {through_port:?} {:?}",
                rig.margins
            );
            assert_clean(&shown, "refusal or Debug", &[]);
        }
        assert_eq!(hits(&server).await, 0, "a refused order was sent");
    })
    .await;
    let logs = capture.text();
    // An empty log must not pass by default.
    assert!(logs.contains("WARN"), "nothing logged: {logs}");
    // No line from any library may carry a secret, the symbol or the reply body. The HTTP
    // libraries name the loopback address at trace level, so that is held against our lines only.
    let lower = logs.to_lowercase();
    for secret in [KEY, TOKEN, "SYMLEAK", "BODYLEAK"] {
        assert!(
            !lower.contains(&secret.to_lowercase()),
            "log leaks {secret}: {logs}"
        );
    }
    let ours: Vec<&str> = logs
        .lines()
        .filter(|line| line.contains(" bazaar_data::"))
        .collect();
    assert_clean(&ours.join("\n"), "log", &[]);
}
