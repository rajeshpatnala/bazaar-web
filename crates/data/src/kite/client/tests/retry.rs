//! BZ-405b slice 3c acceptance tests (AC-31..AC-36): the real `KiteClient` against a mock
//! server on 127.0.0.1.
//!
//! Every test here completes HTTP round trips, so every test runs on the REAL tokio clock
//! (AC-36: paused time jumps to the next timer while socket I/O is pending and would fire the
//! request timeout at random). Timing is asserted as lower bounds (a tokio sleep never ends
//! early) plus loose upper bounds of at least 3x the expected time, and every body sits inside
//! a 30 s `tokio::time::timeout`. Waits use the smallest values the loader allows. The exact
//! limiter interval and the exact backoff doubling are proved on paused time at unit level
//! (`limiter/tests/unit.rs`, `retry/tests/unit.rs`), never here. Tests that 3b's `retry_dev.rs`
//! already holds (429 then give up, Retry-After over and within the cap, 403 not retried,
//! every retry attempt waits for a slot, the retry log line) are not repeated; those below
//! add the cases 3b does not reach.
//!
//! Names come from 3b's types: `KiteClient`, `KiteError`, `KiteSection` and `retry_decision`.

use std::future::Future;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::kite::test_server::{Mock, MockServer, ResponseTemplate, method};
use bazaar_core::config::{DataConfig, parse_str};

use super::*;

const KEY: &str = "KEY-zzz111";
const TOKEN: &str = "TOKEN-zzz222";
const HISTORICAL: &str = "/instruments/historical/408065/minute";
const OK_BODY: &str = r#"{"status":"success","data":[1]}"#;

fn shipped() -> KiteSection {
    let text = include_str!("../../../../../../config/data.toml");
    parse_str::<DataConfig>(text).unwrap().kite.unwrap()
}

/// Local server, large rate limits (so only the test's own knobs pace), the smallest retry
/// waits the loader allows (50 ms), and timeouts generous enough for a loaded machine.
fn cfg(base: &str) -> KiteSection {
    KiteSection {
        api_base: base.to_owned(),
        allowed_hosts: vec!["127.0.0.1".to_owned()],
        connect_timeout_secs: 10,
        request_timeout_secs: 10,
        max_response_bytes: 256,
        historical_per_sec: 1000,
        default_per_sec: 1000,
        max_retries: 3,
        retry_base_ms: 50,
        retry_max_ms: 1000,
        max_queued_requests: 64,
        ..shipped()
    }
}

fn client_of(config: &KiteSection) -> KiteClient {
    KiteClient::build(config, Scheme::LoopbackHttp).unwrap()
}

async fn get_path(client: &KiteClient, path: &str) -> Result<Vec<u32>, KiteError> {
    let (api_key, access_token) = (Secret::new(KEY.into()), Secret::new(TOKEN.into()));
    let credentials = KiteCredentials {
        api_key: &api_key,
        access_token: &access_token,
    };
    client.get_json(path, &[], credentials).await
}

async fn get(client: &KiteClient) -> Result<Vec<u32>, KiteError> {
    get_path(client, "/x").await
}

/// Every test body runs inside this: a hang fails the test instead of the run.
async fn within_30s<F: Future>(body: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(30), body)
        .await
        .expect("test body exceeded 30 s")
}

async fn serve(response: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(response)
        .mount(&server)
        .await;
    server
}

/// Answers `statuses` in order (one each), then 200 OK for every further request.
async fn serve_sequence(statuses: &[u16]) -> MockServer {
    let server = MockServer::start().await;
    for status in statuses {
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(*status))
            .up_to_n_times(1)
            .mount(&server)
            .await;
    }
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_string(OK_BODY))
        .mount(&server)
        .await;
    server
}

async fn received(server: &MockServer) -> usize {
    server.received_requests().await.unwrap().len()
}

fn secs(from: Instant) -> f64 {
    from.elapsed().as_secs_f64()
}

fn spawn_get(client: &KiteClient) -> tokio::task::JoinHandle<Result<Vec<u32>, KiteError>> {
    let c = client.clone();
    tokio::spawn(async move { get(&c).await })
}

/// Real time for spawned callers to reach the limiter (a lower bound on the wait, not a race).
async fn let_callers_queue() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}

// ---- AC-31: pacing -------------------------------------------------------------------

#[tokio::test]
async fn ac31_paces_calls_to_config_rate() {
    within_30s(async {
        let server = serve(ResponseTemplate::new(200).set_body_string(OK_BODY)).await;
        // Default bucket at 2 per second: six GETs cannot all finish before 2.5 s (a first slot
        // at once, then five gaps of 500 ms and a bit). Upper bound: well over 3x that.
        let mut config = cfg(&server.uri());
        config.default_per_sec = 2;
        let client = client_of(&config);
        let start = Instant::now();
        for _ in 0..6 {
            assert_eq!(get(&client).await, Ok(vec![1]));
        }
        let took = secs(start);
        assert!(
            took >= 2.5,
            "six GETs at 2/s finished in {took}s: not paced"
        );
        assert!(
            took <= 8.0,
            "six GETs at 2/s took {took}s: paced too slowly"
        );

        // The historical bucket is separate and takes its own rate from config: with
        // historical 1/s and default 1000/s, twenty default GETs must not be held by the
        // historical rate (a wrong bucket needs >= 19 s).
        let server = serve(ResponseTemplate::new(200).set_body_string(OK_BODY)).await;
        let mut config = cfg(&server.uri());
        config.historical_per_sec = 1;
        config.default_per_sec = 1000;
        let client = client_of(&config);
        let start = Instant::now();
        for _ in 0..20 {
            assert_eq!(get(&client).await, Ok(vec![1]));
        }
        let took = secs(start);
        assert!(
            took < 5.0,
            "default GETs were held by the historical rate ({took}s)"
        );

        // Four historical GETs, each awaited to completion (never aborted): three gaps of
        // >= 1 s. The mock server saw exactly four requests on the historical path.
        let start = Instant::now();
        for _ in 0..4 {
            assert_eq!(get_path(&client, HISTORICAL).await, Ok(vec![1]));
        }
        let took = secs(start);
        assert!(
            took >= 3.0,
            "four historical GETs at 1/s finished in {took}s"
        );
        assert!(took <= 10.0, "four historical GETs at 1/s took {took}s");
        let on_path = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path() == HISTORICAL)
            .count();
        assert_eq!(on_path, 4);
    })
    .await;
}

#[tokio::test]
async fn ac31_clones_share_one_budget() {
    within_30s(async {
        let server = serve(ResponseTemplate::new(200).set_body_string(OK_BODY)).await;
        let mut config = cfg(&server.uri());
        config.default_per_sec = 1;
        let a = client_of(&config);
        let b = a.clone();
        let start = Instant::now();
        // Two tasks at once, two calls each: one shared budget of 1/s needs >= 3 s (four
        // slots, three gaps); two separate budgets would need about 1 s.
        let (first, second) = tokio::join!(
            async {
                let one = get(&a).await;
                let two = get(&a).await;
                (one, two)
            },
            async {
                let one = get(&b).await;
                let two = get(&b).await;
                (one, two)
            }
        );
        for got in [first.0, first.1, second.0, second.1] {
            assert_eq!(got, Ok(vec![1]));
        }
        let took = secs(start);
        assert!(
            took >= 3.0,
            "four calls on two clones at 1/s finished in {took}s"
        );
        assert!(took <= 12.0, "four calls on two clones at 1/s took {took}s");
        assert_eq!(received(&server).await, 4);
    })
    .await;
}

// ---- AC-32: bounded retry ------------------------------------------------------------

#[tokio::test]
async fn ac32_every_listed_status_is_retried_and_the_last_error_returned() {
    within_30s(async {
        for status in [429_u16, 500, 502, 503, 504] {
            let server = serve(ResponseTemplate::new(status)).await;
            let mut config = cfg(&server.uri());
            config.max_retries = 2;
            let got = get(&client_of(&config)).await;
            assert_eq!(received(&server).await, 3, "status {status}");
            match status {
                429 => assert_eq!(got, Err(KiteError::RateLimited)),
                _ => assert!(
                    matches!(got, Err(KiteError::Upstream { status: s, .. }) if s == status),
                    "{status}: {got:?}"
                ),
            }
        }
        // The error returned is the LAST attempt's, not the first's.
        let server = MockServer::start().await;
        for status in [500_u16, 502] {
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(status))
                .up_to_n_times(1)
                .mount(&server)
                .await;
        }
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(504))
            .mount(&server)
            .await;
        let mut config = cfg(&server.uri());
        config.max_retries = 2;
        let got = get(&client_of(&config)).await;
        assert!(
            matches!(got, Err(KiteError::Upstream { status: 504, .. })),
            "{got:?}"
        );
    })
    .await;
}

#[tokio::test]
async fn ac32_a_retry_that_succeeds_returns_the_data() {
    within_30s(async {
        let server = serve_sequence(&[503, 429]).await;
        let got = get(&client_of(&cfg(&server.uri()))).await;
        assert_eq!(got, Ok(vec![1]));
        assert_eq!(received(&server).await, 3);
    })
    .await;
}

#[tokio::test]
async fn ac32_max_retries_zero_never_retries() {
    within_30s(async {
        let server = serve(ResponseTemplate::new(503)).await;
        let mut config = cfg(&server.uri());
        config.max_retries = 0;
        let got = get(&client_of(&config)).await;
        assert!(
            matches!(got, Err(KiteError::Upstream { status: 503, .. })),
            "{got:?}"
        );
        assert_eq!(received(&server).await, 1);
    })
    .await;
}

#[tokio::test]
async fn ac32_the_retry_cap_is_max_retries_and_no_more() {
    within_30s(async {
        // max_retries = 1 on a server that always fails: exactly two attempts, and the wait
        // between them is at least the backoff (50 ms), never zero.
        let server = serve(ResponseTemplate::new(500)).await;
        let mut config = cfg(&server.uri());
        config.max_retries = 1;
        let start = Instant::now();
        let got = get(&client_of(&config)).await;
        assert!(
            matches!(got, Err(KiteError::Upstream { status: 500, .. })),
            "{got:?}"
        );
        assert_eq!(received(&server).await, 2);
        assert!(secs(start) >= 0.05, "retry did not back off");
    })
    .await;
}

#[tokio::test]
async fn ac32_a_request_timeout_is_retried_then_returned() {
    within_30s(async {
        let server = serve(
            ResponseTemplate::new(200)
                .set_body_string(OK_BODY)
                .set_delay(Duration::from_secs(4)),
        )
        .await;
        let mut config = cfg(&server.uri());
        config.connect_timeout_secs = 1;
        config.request_timeout_secs = 1;
        config.max_retries = 1;
        let start = Instant::now();
        let got = get(&client_of(&config)).await;
        assert_eq!(got, Err(KiteError::Timeout));
        assert_eq!(received(&server).await, 2);
        // Two attempts of 1 s each, plus the backoff.
        assert!(secs(start) >= 2.0, "timeouts were not each waited out");
    })
    .await;
}

#[tokio::test]
async fn ac32_other_refusals_bad_json_and_oversize_are_never_retried() {
    within_30s(async {
        let permission = r#"{"status":"error","error_type":"PermissionException"}"#;
        let cases: [(u16, &str); 8] = [
            (401, ""),
            (403, permission),
            (418, ""),
            (501, ""),
            (302, ""),
            (200, "not json"),
            (200, r#"{"status":"error"}"#),
            (200, ""),
        ];
        for (status, body) in cases {
            let server = serve(ResponseTemplate::new(status).set_body_string(body)).await;
            let _failed = get(&client_of(&cfg(&server.uri()))).await.unwrap_err();
            assert_eq!(
                received(&server).await,
                1,
                "status {status} body {body:?} was retried"
            );
        }
        // Body over max_response_bytes (256 in `cfg`).
        let server = serve(ResponseTemplate::new(200).set_body_string("x".repeat(1000))).await;
        let got = get(&client_of(&cfg(&server.uri()))).await;
        assert_eq!(got, Err(KiteError::TooLarge { limit: 256 }));
        assert_eq!(received(&server).await, 1);
    })
    .await;
}

#[tokio::test]
async fn ac32_blank_credential_sends_nothing() {
    within_30s(async {
        let server = serve(ResponseTemplate::new(200).set_body_string(OK_BODY)).await;
        let client = client_of(&cfg(&server.uri()));
        let (blank, token) = (Secret::new(String::new()), Secret::new(TOKEN.into()));
        let credentials = KiteCredentials {
            api_key: &blank,
            access_token: &token,
        };
        let got = client.get_json::<Vec<u32>>("/x", &[], credentials).await;
        assert_eq!(got, Err(KiteError::LoginRequired));
        assert_eq!(received(&server).await, 0);
    })
    .await;
}

// ---- AC-33: the one decision ---------------------------------------------------------
// `ac33_non_get_never_retried` lives in `retry/tests/unit.rs` (3b). This pins the other half:
// a GET does not retry any final answer. No clock, no socket.

#[test]
fn ac33_get_is_not_retried_for_final_answers() {
    use crate::kite::retry::retry_decision;
    use reqwest::Method;

    let final_answers = [
        KiteError::LoginRequired,
        KiteError::Rejected {
            status: 400,
            kind: ApiErrorType::Input,
        },
        KiteError::Rejected {
            status: 404,
            kind: ApiErrorType::Missing,
        },
        KiteError::Rejected {
            status: 403,
            kind: ApiErrorType::Permission,
        },
        KiteError::Upstream {
            status: 501,
            kind: ApiErrorType::Missing,
        },
        KiteError::Redirect { status: 302 },
        KiteError::TooLarge { limit: 1 },
        KiteError::Decode { line: 1, column: 1 },
        KiteError::DisallowedTarget,
        KiteError::InvalidRequest("x"),
        KiteError::Config("x"),
        KiteError::Busy,
    ];
    for error in &final_answers {
        assert!(
            !retry_decision(&Method::GET, error),
            "GET must not retry {error:?}"
        );
    }
}

// ---- AC-34: bounded queue ------------------------------------------------------------
// Real clock: the first call of each test takes the free slot and completes a round trip.

#[tokio::test]
async fn ac34_full_queue_refuses_at_once() {
    within_30s(async {
        let server = serve(ResponseTemplate::new(200).set_body_string(OK_BODY)).await;
        let mut config = cfg(&server.uri());
        config.default_per_sec = 1;
        config.max_queued_requests = 2;
        let client = client_of(&config);

        // The first call takes the free slot; the next two wait for one (queue exactly full).
        let first = spawn_get(&client);
        let waiting = [spawn_get(&client), spawn_get(&client)];
        let_callers_queue().await;

        // One more is refused at once (far inside the 1 s slot gap): nothing is sent for it.
        let start = Instant::now();
        let got = get(&client).await;
        assert_eq!(got, Err(KiteError::Busy));
        assert!(secs(start) < 0.5, "refusal waited {}s", secs(start));

        // The queued callers are still served (exactly full is not over full).
        assert_eq!(first.await.unwrap(), Ok(vec![1]));
        for w in waiting {
            assert_eq!(w.await.unwrap(), Ok(vec![1]));
        }
        assert_eq!(
            received(&server).await,
            3,
            "the refused call reached the server"
        );
    })
    .await;
}

#[tokio::test]
async fn ac34_a_busy_call_is_not_retried() {
    within_30s(async {
        let server = serve(ResponseTemplate::new(200).set_body_string(OK_BODY)).await;
        let mut config = cfg(&server.uri());
        config.default_per_sec = 1;
        config.max_queued_requests = 1;
        config.max_retries = 3;
        // A retried Busy would wait at least 2 s, far over the 0.5 s bound below.
        config.retry_base_ms = 2000;
        config.retry_max_ms = 2000;
        let client = client_of(&config);
        let first = spawn_get(&client);
        let waiting = spawn_get(&client);
        let_callers_queue().await;
        let start = Instant::now();
        assert_eq!(get(&client).await, Err(KiteError::Busy));
        assert!(secs(start) < 0.5, "Busy was retried or waited");
        first.await.unwrap().unwrap();
        waiting.await.unwrap().unwrap();
        assert_eq!(received(&server).await, 2);
    })
    .await;
}

#[tokio::test]
async fn ac34_dropped_caller_sends_nothing() {
    within_30s(async {
        let server = serve(ResponseTemplate::new(200).set_body_string(OK_BODY)).await;
        let mut config = cfg(&server.uri());
        config.default_per_sec = 1;
        config.max_queued_requests = 1;
        let client = client_of(&config);

        let first = spawn_get(&client);
        let_callers_queue().await;
        let doomed = spawn_get(&client);
        let_callers_queue().await;
        // The queue is full; drop the waiting caller.
        doomed.abort();
        assert!(doomed.await.unwrap_err().is_cancelled());

        // Its place is free again: a new caller queues instead of being refused.
        let replacement = spawn_get(&client);
        let_callers_queue().await;
        first.await.unwrap().unwrap();
        assert_eq!(replacement.await.unwrap(), Ok(vec![1]));

        // Wait past the slot the dropped caller would have used: it must not fire later.
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert_eq!(received(&server).await, 2, "first + replacement only");
    })
    .await;
}

// ---- AC-35: logs ---------------------------------------------------------------------
// 3b's `ac35_retry_log_has_no_secret` checks the key, token, Authorization and the address.
// This one adds what an attacker-influenced call could leak: the URL query, a response header
// and the response body.

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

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
    type Writer = Capture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[tokio::test]
async fn ac35_retry_log_has_no_secret() {
    let capture = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(capture.clone())
        // Default INFO level, as production: hyper's peer-address lines are TRACE only.
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    within_30s(async {
        let server = serve(
            ResponseTemplate::new(503)
                .insert_header("X-Leak", "HEADERLEAK")
                .set_body_string(r#"{"error_type":"GeneralException","message":"BODYLEAK"}"#),
        )
        .await;
        let mut config = cfg(&server.uri());
        config.max_retries = 2;
        let client = client_of(&config);
        let (api_key, access_token) = (Secret::new(KEY.into()), Secret::new(TOKEN.into()));
        let credentials = KiteCredentials {
            api_key: &api_key,
            access_token: &access_token,
        };
        let got = client
            .get_json::<Vec<u32>>("/x", &[("tradingsymbol", "QUERYLEAK")], credentials)
            .await;
        assert!(got.is_err());
    })
    .await;

    let log = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    let lower = log.to_lowercase();
    assert!(
        lower.contains("attempt"),
        "each retry must be logged with its attempt number: {log:?}"
    );
    for leak in [
        KEY,
        TOKEN,
        "QUERYLEAK",
        "tradingsymbol",
        "BODYLEAK",
        "HEADERLEAK",
        "authorization",
        "token ",
        "127.0.0.1",
        "http://",
    ] {
        assert!(
            !lower.contains(&leak.to_lowercase()),
            "log leaks {leak}: {log}"
        );
    }
}

// ---- Transport, backoff, caps, hostile Retry-After and the remaining log cases ----------

/// A 127.0.0.1 port nobody listens on: bind, note the port, drop the listener.
async fn closed_base() -> (String, u16) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    (format!("http://127.0.0.1:{port}"), port)
}

/// A listener that accepts and at once drops every connection, counting accepts on the
/// SERVER side. The client sees a failed connection, i.e. `Transport`.
async fn drop_connections() -> (String, Arc<Mutex<usize>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let accepted = Arc::new(Mutex::new(0_usize));
    let counter = Arc::clone(&accepted);
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            *counter.lock().unwrap() += 1;
            drop(socket);
        }
    });
    (base, accepted)
}

#[tokio::test]
async fn ac32_a_refused_connection_is_retried_then_transport_is_returned() {
    within_30s(async {
        let mut config = cfg(&closed_base().await.0);
        config.max_retries = 2;
        let start = Instant::now();
        let got = get(&client_of(&config)).await;
        assert_eq!(got, Err(KiteError::Transport));
        // Two retries back off 50 + 100 ms at least: a refusal is not answered at once.
        assert!(
            secs(start) >= 0.15,
            "Transport was not retried with backoff"
        );
    })
    .await;
}

#[tokio::test]
async fn ac32_a_dropped_connection_gives_one_plus_max_retries_attempts() {
    within_30s(async {
        let (base, accepted) = drop_connections().await;
        let mut config = cfg(&base);
        config.max_retries = 2;
        let got = get(&client_of(&config)).await;
        assert_eq!(got, Err(KiteError::Transport));
        assert_eq!(*accepted.lock().unwrap(), 3, "1 + max_retries attempts");

        let (base, accepted) = drop_connections().await;
        let mut config = cfg(&base);
        config.max_retries = 0;
        assert_eq!(get(&client_of(&config)).await, Err(KiteError::Transport));
        assert_eq!(*accepted.lock().unwrap(), 1, "max_retries = 0 retried");
    })
    .await;
}

#[tokio::test]
async fn ac32_backoff_doubles_and_is_capped_without_jitter() {
    within_30s(async {
        let server = serve(ResponseTemplate::new(503)).await;
        let mut config = cfg(&server.uri());
        config.max_retries = 6;
        config.retry_base_ms = 50;
        config.retry_max_ms = 100;
        let start = Instant::now();
        let _failed = get(&client_of(&config)).await.unwrap_err();
        assert_eq!(received(&server).await, 7);
        // Capped: 50 + 5 x 100 = 550 ms at least (a sleep never ends early).
        // Uncapped doubling would wait 50 + 100 + 200 + 400 + 800 + 1600 = 3150 ms.
        let took = secs(start);
        assert!(
            took >= 0.55,
            "backoff took {took}s: shorter than the doubling"
        );
        assert!(took < 1.65, "backoff took {took}s: the cap was not applied");
    })
    .await;
}

#[tokio::test]
async fn ac32_max_retries_five_sends_exactly_six_requests() {
    within_30s(async {
        let server = serve(ResponseTemplate::new(500)).await;
        let mut config = cfg(&server.uri());
        config.max_retries = 5;
        config.retry_base_ms = 50;
        config.retry_max_ms = 100;
        let got = get(&client_of(&config)).await;
        assert!(
            matches!(got, Err(KiteError::Upstream { status: 500, .. })),
            "{got:?}"
        );
        assert_eq!(received(&server).await, 6);
    })
    .await;
}

#[tokio::test]
async fn ac32_hostile_retry_after_values_never_panic_or_exceed_the_caps() {
    within_30s(async {
        // Whole seconds only; anything else is not a usable wait. Whatever the client does with
        // each value, it stays inside max_retries + 1 requests and never waits longer than
        // retry_max_ms per retry.
        // Exact requests per value: a number above retry_max_ms (1000), however many digits,
        // gives up at once (1 request); "0" waits retry_base_ms and a value that is not a
        // number is ignored for the backoff (both 1 + max_retries = 3 requests).
        let values = [
            ("0", 3),
            ("-1", 3),
            ("Wed, 21 Oct 2026 07:28:00 GMT", 3),
            ("99999999999999999999", 1),
            ("3600", 1),
            ("1.5", 3),
            ("", 3),
            (" 2 ", 1),
        ];
        for (value, expected) in values {
            let server =
                serve(ResponseTemplate::new(429).insert_header("Retry-After", value)).await;
            let mut config = cfg(&server.uri());
            config.max_retries = 2;
            config.retry_base_ms = 50;
            config.retry_max_ms = 1000;
            let start = Instant::now();
            let got = get(&client_of(&config)).await;
            assert_eq!(got, Err(KiteError::RateLimited), "Retry-After {value:?}");
            let sent = received(&server).await;
            assert_eq!(sent, expected, "Retry-After {value:?}: {sent} requests");
            // Two retries of at most 1 s each, plus slack (3x).
            assert!(
                secs(start) < 6.0,
                "Retry-After {value:?} waited {}s",
                secs(start)
            );
        }
        // Above retry_max_ms: gives up at once, one request, no wait.
        let server = serve(ResponseTemplate::new(429).insert_header("Retry-After", "3600")).await;
        let mut config = cfg(&server.uri());
        config.retry_max_ms = 1000;
        let start = Instant::now();
        assert_eq!(get(&client_of(&config)).await, Err(KiteError::RateLimited));
        assert_eq!(received(&server).await, 1);
        assert!(secs(start) < 0.9, "gave up only after {}s", secs(start));
    })
    .await;
}

fn capture_logs() -> (Capture, tracing::subscriber::DefaultGuard) {
    let capture = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(capture.clone())
        .with_ansi(false)
        .finish();
    (capture, tracing::subscriber::set_default(subscriber))
}

/// Nothing secret or identifying in `text`: key, token, query, header, body, host, address,
/// scheme, and any `extra` (the port).
fn assert_clean(text: &str, what: &str, extra: &[String]) {
    let lower = text.to_lowercase();
    let fixed = [
        KEY,
        TOKEN,
        "QUERYLEAK",
        "tradingsymbol",
        "BODYLEAK",
        "HEADERLEAK",
        "authorization",
        "token ",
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

async fn failing_get(client: &KiteClient) -> KiteError {
    let (api_key, access_token) = (Secret::new(KEY.into()), Secret::new(TOKEN.into()));
    let credentials = KiteCredentials {
        api_key: &api_key,
        access_token: &access_token,
    };
    client
        .get_json::<Vec<u32>>("/x", &[("tradingsymbol", "QUERYLEAK")], credentials)
        .await
        .unwrap_err()
}

#[tokio::test]
async fn ac35_transport_and_timeout_logs_and_errors_have_no_secret() {
    let (capture, _guard) = capture_logs();
    within_30s(async {
        // Transport: a refused connection, retried once.
        let (base, port) = closed_base().await;
        let mut config = cfg(&base);
        config.max_retries = 1;
        let error = failing_get(&client_of(&config)).await;
        assert_eq!(error, KiteError::Transport);
        assert_clean(
            &format!("{error} {error:?}"),
            "Transport error text",
            &[port.to_string()],
        );

        // Timeout: the mock holds the answer past a 1 s request timeout.
        let server = serve(
            ResponseTemplate::new(200)
                .insert_header("X-Leak", "HEADERLEAK")
                .set_body_string(OK_BODY)
                .set_delay(Duration::from_secs(4)),
        )
        .await;
        let mut config = cfg(&server.uri());
        config.connect_timeout_secs = 1;
        config.request_timeout_secs = 1;
        config.max_retries = 1;
        let error = failing_get(&client_of(&config)).await;
        assert_eq!(error, KiteError::Timeout);
        let mock_port = server.uri().rsplit(':').next().unwrap().to_owned();
        assert_clean(
            &format!("{error} {error:?}"),
            "Timeout error text",
            std::slice::from_ref(&mock_port),
        );
        let log = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
        let lower = log.to_lowercase();
        assert!(lower.contains("attempt"), "retries not logged: {log:?}");
        assert!(
            lower.contains("transport") && lower.contains("timeout"),
            "each failure category must be logged by name: {log:?}"
        );
        assert_clean(&log, "log", &[port.to_string(), mock_port]);
    })
    .await;
}

#[tokio::test]
async fn ac35_busy_refusal_log_has_no_secret() {
    let (capture, _guard) = capture_logs();
    within_30s(async {
        let server = serve(ResponseTemplate::new(200).set_body_string(OK_BODY)).await;
        let mut config = cfg(&server.uri());
        config.default_per_sec = 1;
        config.max_queued_requests = 1;
        let client = client_of(&config);
        let first = spawn_get(&client);
        let_callers_queue().await;
        let waiting = spawn_get(&client);
        let_callers_queue().await;
        let error = failing_get(&client).await;
        assert_eq!(error, KiteError::Busy);
        let mock_port = server.uri().rsplit(':').next().unwrap().to_owned();
        assert_clean(
            &format!("{error} {error:?}"),
            "Busy error text",
            std::slice::from_ref(&mock_port),
        );
        first.await.unwrap().unwrap();
        waiting.await.unwrap().unwrap();
        let log = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
        let lower = log.to_lowercase();
        assert!(
            lower.contains("busy") && lower.contains("attempt"),
            "the refusal must be logged with category and attempt number: {log:?}"
        );
        assert_clean(&log, "log", &[mock_port]);
    })
    .await;
}

// ---- AC-481: a retry refused by a full queue -----------------------------------------

/// Keeps the default lane's one-place queue full. These waiters stop at the limiter, so they
/// send nothing; a slot that passes is refilled within a few milliseconds.
fn keep_queue_full(client: &KiteClient) -> tokio::task::JoinHandle<()> {
    let limiter = Arc::clone(&client.limiter);
    tokio::spawn(async move {
        loop {
            let limiter = Arc::clone(&limiter);
            tokio::spawn(async move { limiter.acquire(Bucket::Default).await });
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
}

/// One call a second, one queued waiter, and a backoff long enough to fill the queue in.
fn one_place_cfg(base: &str) -> KiteSection {
    KiteSection {
        default_per_sec: 1,
        max_queued_requests: 1,
        max_retries: 3,
        retry_base_ms: 300,
        retry_max_ms: 1000,
        ..cfg(base)
    }
}

/// Starts a call, lets it send `sent` attempts, then fills the queue so the next retry is
/// refused. Returns the call's error.
async fn refuse_retry_after(server: &MockServer, config: &KiteSection, sent: usize) -> KiteError {
    let client = client_of(config);
    let call = {
        let client = client.clone();
        tokio::spawn(async move { failing_get(&client).await })
    };
    while received(server).await < sent {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let filler = keep_queue_full(&client);
    let error = call.await.unwrap();
    filler.abort();
    error
}

fn leaky(status: u16) -> ResponseTemplate {
    ResponseTemplate::new(status)
        .insert_header("X-Leak", "HEADERLEAK")
        .set_body_string(r#"{"error_type":"GeneralException","message":"BODYLEAK"}"#)
}

/// Exactly one refusal line, at warn, for `attempt` and the upstream error's `category`; and
/// nothing secret anywhere in the log or the error.
fn assert_refusal_logged(
    capture: &Capture,
    server: &MockServer,
    error: &KiteError,
    attempt: u32,
    category: &str,
) {
    let log = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    let refusals: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("kite call refused"))
        .collect();
    assert_eq!(refusals.len(), 1, "one refusal line: {log}");
    let line = refusals[0];
    assert!(line.contains("WARN"), "not at warn: {line}");
    assert!(line.contains(&format!("attempt={attempt}")), "{line}");
    assert!(
        line.contains(&format!("category=\"{category}\"")),
        "the category is the upstream error's, {category}: {line}"
    );
    let mock_port = server.uri().rsplit(':').next().unwrap().to_owned();
    assert_clean(&log, "log", std::slice::from_ref(&mock_port));
    assert_clean(
        &format!("{error} {error:?}"),
        "error text",
        std::slice::from_ref(&mock_port),
    );
}

#[tokio::test]
async fn busy_on_retry_returns_last_upstream_error() {
    within_30s(async {
        // 429
        let (capture, guard) = capture_logs();
        let server = serve(leaky(429)).await;
        let error = refuse_retry_after(&server, &one_place_cfg(&server.uri()), 1).await;
        assert_eq!(error, KiteError::RateLimited);
        assert_eq!(received(&server).await, 1, "the refused retry was sent");
        assert_refusal_logged(&capture, &server, &error, 2, "rate_limited");
        drop(guard);

        // 503
        let (capture, guard) = capture_logs();
        let server = serve(leaky(503)).await;
        let error = refuse_retry_after(&server, &one_place_cfg(&server.uri()), 1).await;
        assert!(
            matches!(error, KiteError::Upstream { status: 503, .. }),
            "{error:?}"
        );
        assert_eq!(received(&server).await, 1, "the refused retry was sent");
        assert_refusal_logged(&capture, &server, &error, 2, "upstream");
        drop(guard);

        // Request timeout: the mock holds the answer past a 1 s request timeout.
        let (capture, guard) = capture_logs();
        let server = serve(leaky(200).set_delay(Duration::from_secs(4))).await;
        let mut config = one_place_cfg(&server.uri());
        config.connect_timeout_secs = 1;
        config.request_timeout_secs = 1;
        let error = refuse_retry_after(&server, &config, 1).await;
        assert_eq!(error, KiteError::Timeout);
        assert_eq!(received(&server).await, 1, "the refused retry was sent");
        assert_refusal_logged(&capture, &server, &error, 2, "timeout");
        drop(guard);
    })
    .await;
}

/// AC-481: the LAST upstream error, not the first one.
#[tokio::test]
async fn busy_on_a_later_retry_returns_the_latest_error() {
    let (capture, _guard) = capture_logs();
    within_30s(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(leaky(429))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(leaky(503))
            .mount(&server)
            .await;
        let error = refuse_retry_after(&server, &one_place_cfg(&server.uri()), 2).await;
        assert!(
            matches!(error, KiteError::Upstream { status: 503, .. }),
            "{error:?}"
        );
        assert_eq!(received(&server).await, 2);
        assert_refusal_logged(&capture, &server, &error, 3, "upstream");
    })
    .await;
}

// ---- AC-482: Retry-After floor and overflow ------------------------------------------

fn retry_after(status: u16, value: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).insert_header("Retry-After", value)
}

fn assert_status_error(error: &KiteError, status: u16, what: &str) {
    match status {
        429 => assert_eq!(*error, KiteError::RateLimited, "{what}"),
        _ => assert!(
            matches!(error, KiteError::Upstream { status: s, .. } if *s == status),
            "{what}: {error:?}"
        ),
    }
}

#[tokio::test]
async fn retry_after_zero_waits_at_least_base() {
    within_30s(async {
        for status in [429_u16, 503] {
            let (capture, guard) = capture_logs();
            let server = serve(retry_after(status, "0")).await;
            let mut config = cfg(&server.uri());
            config.max_retries = 2;
            config.retry_base_ms = 300;
            let start = Instant::now();
            let error = get(&client_of(&config)).await.unwrap_err();
            let took = secs(start);
            assert_status_error(&error, status, "Retry-After 0");
            assert_eq!(received(&server).await, 3, "status {status}");
            assert!(took >= 0.6, "status {status}: retried after only {took}s");
            assert!(took < 5.0, "status {status}: took {took}s");
            // max(asked, base) both times: the base, never zero and not the doubled backoff.
            let log = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
            assert_eq!(log.matches("wait_ms=300").count(), 2, "{log}");
            drop(guard);
        }
    })
    .await;
}

#[tokio::test]
async fn numeric_retry_after_overflow_gives_up() {
    within_30s(async {
        let thousand_digits = "9".repeat(1000);
        let values = [
            "2",                    // a plain number above retry_max_ms
            "4294967296",           // one past u32
            "99999999999",          // above u32, fits u64
            "18446744073709551615", // u64::MAX
            "18446744073709551616", // one past u64
            "99999999999999999999",
            thousand_digits.as_str(),
        ];
        for status in [429_u16, 503] {
            for value in values {
                let what = format!("{status}, Retry-After {value:.24}");
                let server = serve(retry_after(status, value)).await;
                let mut config = cfg(&server.uri());
                // A wrongly taken backoff would wait at least 1 s.
                config.retry_base_ms = 1000;
                config.retry_max_ms = 1000;
                let start = Instant::now();
                let error = get(&client_of(&config)).await.unwrap_err();
                assert_status_error(&error, status, &what);
                assert_eq!(received(&server).await, 1, "{what}: retried");
                assert!(secs(start) < 0.9, "{what}: waited {}s", secs(start));
            }
        }
    })
    .await;
}

#[tokio::test]
async fn http_date_retry_after_uses_backoff() {
    within_30s(async {
        let values = [
            "Wed, 21 Oct 2026 07:28:00 GMT",
            "soon",
            "",
            "-1",
            "-99999999999999999999",
            "1.5",
            "99999999999999999999x",
        ];
        for value in values {
            let (capture, guard) = capture_logs();
            let server = serve(retry_after(429, value)).await;
            let mut config = cfg(&server.uri());
            config.max_retries = 2;
            config.retry_base_ms = 100;
            let start = Instant::now();
            let got = get(&client_of(&config)).await;
            let took = secs(start);
            assert_eq!(got, Err(KiteError::RateLimited), "{value:?}");
            assert_eq!(received(&server).await, 3, "{value:?}: 1 + max_retries");
            assert!(took >= 0.3, "{value:?}: no backoff, {took}s");
            // Treated as absent: the doubling backoff, not the Retry-After floor.
            let log = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
            assert_eq!(log.matches("wait_ms=100").count(), 1, "{value:?}: {log}");
            assert_eq!(log.matches("wait_ms=200").count(), 1, "{value:?}: {log}");
            drop(guard);
        }
    })
    .await;
}

/// AC-482: a `Retry-After` never makes a final answer retryable.
#[tokio::test]
async fn ac482_retry_after_does_not_retry_a_rejected_token() {
    within_30s(async {
        let server = serve(
            retry_after(403, "0")
                .set_body_string(r#"{"status":"error","error_type":"TokenException"}"#),
        )
        .await;
        let got = get(&client_of(&cfg(&server.uri()))).await;
        assert_eq!(got, Err(KiteError::LoginRequired));
        assert_eq!(
            received(&server).await,
            1,
            "a rejected token was sent again"
        );
    })
    .await;
}

// LIVE slice 8a acceptance tests (kite/quote.rs).
mod quote_acceptance;
