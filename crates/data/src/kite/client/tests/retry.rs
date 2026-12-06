//! BZ-405b slice 3 acceptance tests (AC-31..AC-35), written before the code exists.
//! Mock servers on 127.0.0.1 only, tokio time paused: no test waits on the wall clock.
//!
//! Assumed names (see the hand-back): `KiteError::Busy`, `KiteClient: Clone`, the config
//! fields `max_retries`, `retry_base_ms`, `retry_max_ms`, `max_queued_requests`, and
//! `crate::kite::retry::retry_decision(&Method, &KiteError) -> bool` (true = try again).

use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::kite::test_server::{Mock, MockServer, ResponseTemplate, method};
use bazaar_core::config::{DataConfig, parse_str};
use tokio::time::Instant;

use super::*;

const KEY: &str = "KEY-zzz111";
const TOKEN: &str = "TOKEN-zzz222";
const HISTORICAL: &str = "/instruments/historical/408065/minute";
const OK_BODY: &str = r#"{"status":"success","data":[1]}"#;

fn shipped() -> KiteSection {
    let text = include_str!("../../../../../../config/data.toml");
    parse_str::<DataConfig>(text).unwrap().kite.unwrap()
}

/// Local server, large rate limits (so only the test's own knobs pace), 3600 s timeouts so a
/// paused clock never turns a slow mock into a timeout unless the test asks for it.
fn cfg(base: &str) -> KiteSection {
    KiteSection {
        api_base: base.to_owned(),
        allowed_hosts: vec!["127.0.0.1".to_owned()],
        connect_timeout_secs: 3600,
        request_timeout_secs: 3600,
        max_response_bytes: 256,
        historical_per_sec: 1000,
        default_per_sec: 1000,
        max_retries: 3,
        retry_base_ms: 500,
        retry_max_ms: 8000,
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

async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

fn spawn_get(client: &KiteClient) -> tokio::task::JoinHandle<Result<Vec<u32>, KiteError>> {
    let c = client.clone();
    tokio::spawn(async move { get(&c).await })
}

// ---- AC-31: pacing -------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn ac31_paces_calls_to_config_rate() {
    let server = serve(ResponseTemplate::new(200).set_body_string(OK_BODY)).await;
    // Default bucket at 2 per second: six calls cannot finish before ~2 s (a burst of the
    // first two, then one every 500 ms), and must not take much more than 3 s.
    let mut config = cfg(&server.uri());
    config.default_per_sec = 2;
    let client = client_of(&config);
    let start = Instant::now();
    for _ in 0..6 {
        assert_eq!(get(&client).await, Ok(vec![1]));
    }
    let took = secs(start);
    assert!(
        took >= 2.0,
        "six calls at 2/s finished in {took}s: not paced"
    );
    assert!(
        took <= 4.0,
        "six calls at 2/s took {took}s: paced too slowly"
    );

    // The historical bucket is separate, and takes its own rate from config.
    let mut config = cfg(&server.uri());
    config.historical_per_sec = 1;
    config.default_per_sec = 1000;
    let client = client_of(&config);
    let start = Instant::now();
    for _ in 0..20 {
        get(&client).await.unwrap();
    }
    assert!(
        secs(start) < 1.0,
        "default calls were held by the historical rate"
    );
    let start = Instant::now();
    for _ in 0..4 {
        get_path(&client, HISTORICAL).await.unwrap();
    }
    let took = secs(start);
    assert!(
        took >= 3.0,
        "four historical calls at 1/s finished in {took}s"
    );
    assert!(took <= 5.0, "four historical calls at 1/s took {took}s");
}

#[tokio::test(start_paused = true)]
async fn ac31_every_retry_attempt_waits_for_a_slot() {
    let server = serve(ResponseTemplate::new(503)).await;
    let mut config = cfg(&server.uri());
    config.default_per_sec = 1;
    config.max_retries = 3;
    config.retry_base_ms = 50;
    config.retry_max_ms = 50;
    let client = client_of(&config);
    let start = Instant::now();
    let got = get(&client).await;
    assert!(
        matches!(got, Err(KiteError::Upstream { status: 503, .. })),
        "{got:?}"
    );
    assert_eq!(received(&server).await, 4);
    // Four attempts at one slot per second, backoff of only 50 ms: the slots, not the
    // backoff, set the time.
    let took = secs(start);
    assert!(
        took >= 3.0,
        "four attempts at 1/s took {took}s: retries skipped the limiter"
    );
}

#[tokio::test(start_paused = true)]
async fn ac31_clones_share_one_budget() {
    let server = serve(ResponseTemplate::new(200).set_body_string(OK_BODY)).await;
    let mut config = cfg(&server.uri());
    config.default_per_sec = 1;
    let a = client_of(&config);
    let b = a.clone();
    let start = Instant::now();
    // Two tasks at once, two calls each: one shared budget of 1/s needs about 3 s; two
    // separate budgets would need about 1 s.
    tokio::join!(
        async {
            get(&a).await.unwrap();
            get(&a).await.unwrap();
        },
        async {
            get(&b).await.unwrap();
            get(&b).await.unwrap();
        }
    );
    let took = secs(start);
    assert!(
        took >= 3.0,
        "four calls on two clones at 1/s finished in {took}s"
    );
    assert_eq!(received(&server).await, 4);
}

// ---- AC-32: bounded retry ------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn ac32_retries_429_then_gives_up() {
    let server = serve(ResponseTemplate::new(429)).await;
    let mut config = cfg(&server.uri());
    config.max_retries = 3;
    config.retry_base_ms = 500;
    config.retry_max_ms = 8000;
    let client = client_of(&config);
    let start = Instant::now();
    let got = get(&client).await;
    assert_eq!(got, Err(KiteError::RateLimited));
    // First try plus exactly max_retries retries.
    assert_eq!(received(&server).await, 4);
    // Backoff 500 + 1000 + 2000 ms, no jitter.
    let took = secs(start);
    assert!(
        (3.5..3.6).contains(&took),
        "backoff took {took}s, expected 3.5s"
    );
}

#[tokio::test(start_paused = true)]
async fn ac32_every_listed_status_is_retried_and_the_last_error_returned() {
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
}

#[tokio::test(start_paused = true)]
async fn ac32_a_retry_that_succeeds_returns_the_data() {
    let server = serve_sequence(&[503, 429]).await;
    let got = get(&client_of(&cfg(&server.uri()))).await;
    assert_eq!(got, Ok(vec![1]));
    assert_eq!(received(&server).await, 3);
}

#[tokio::test(start_paused = true)]
async fn ac32_max_retries_zero_never_retries() {
    let server = serve(ResponseTemplate::new(503)).await;
    let mut config = cfg(&server.uri());
    config.max_retries = 0;
    let got = get(&client_of(&config)).await;
    assert!(
        matches!(got, Err(KiteError::Upstream { status: 503, .. })),
        "{got:?}"
    );
    assert_eq!(received(&server).await, 1);
}

#[tokio::test(start_paused = true)]
async fn ac32_backoff_doubles_and_is_capped_without_jitter() {
    let server = serve(ResponseTemplate::new(503)).await;
    let mut config = cfg(&server.uri());
    config.max_retries = 5;
    config.retry_base_ms = 1000;
    config.retry_max_ms = 3000;
    let start = Instant::now();
    let _failed = get(&client_of(&config)).await.unwrap_err();
    assert_eq!(received(&server).await, 6);
    // 1000 + 2000 + 3000 + 3000 + 3000 = 12 s. Without the cap: 31 s.
    let took = secs(start);
    assert!(
        (12.0..12.5).contains(&took),
        "backoff took {took}s, expected 12s"
    );
}

#[tokio::test(start_paused = true)]
async fn ac32_retry_after_within_the_cap_is_used() {
    let server = serve(ResponseTemplate::new(429).insert_header("Retry-After", "2")).await;
    let mut config = cfg(&server.uri());
    config.max_retries = 1;
    config.retry_base_ms = 500;
    config.retry_max_ms = 8000;
    let start = Instant::now();
    let got = get(&client_of(&config)).await;
    assert_eq!(got, Err(KiteError::RateLimited));
    assert_eq!(received(&server).await, 2);
    let took = secs(start);
    assert!(took >= 2.0, "Retry-After: 2 was not honoured ({took}s)");
    assert!(
        took < 2.5,
        "waited {took}s: Retry-After is the wait, not added to the backoff"
    );
}

#[tokio::test(start_paused = true)]
async fn ac32_retry_after_over_cap_gives_up() {
    let server = serve(ResponseTemplate::new(429).insert_header("Retry-After", "9")).await;
    let mut config = cfg(&server.uri());
    config.retry_max_ms = 8000;
    let start = Instant::now();
    let got = get(&client_of(&config)).await;
    assert_eq!(got, Err(KiteError::RateLimited));
    assert_eq!(
        received(&server).await,
        1,
        "must give up at once, not retry"
    );
    assert!(secs(start) < 1.0, "must not wait before giving up");
}

#[tokio::test(start_paused = true)]
async fn ac32_a_request_timeout_is_retried_then_returned() {
    let server = serve(
        ResponseTemplate::new(200)
            .set_body_string(OK_BODY)
            .set_delay(Duration::from_secs(120)),
    )
    .await;
    let mut config = cfg(&server.uri());
    config.request_timeout_secs = 5;
    config.max_retries = 2;
    let got = get(&client_of(&config)).await;
    assert_eq!(got, Err(KiteError::Timeout));
    assert_eq!(received(&server).await, 3);
}

#[tokio::test(start_paused = true)]
async fn ac32_login_required_not_retried() {
    let body = r#"{"status":"error","error_type":"TokenException"}"#;
    let server = serve(ResponseTemplate::new(403).set_body_string(body)).await;
    let got = get(&client_of(&cfg(&server.uri()))).await;
    assert_eq!(got, Err(KiteError::LoginRequired));
    assert_eq!(received(&server).await, 1);
}

#[tokio::test(start_paused = true)]
async fn ac32_other_refusals_bad_json_and_oversize_are_never_retried() {
    let permission = r#"{"status":"error","error_type":"PermissionException"}"#;
    let cases: [(u16, &str); 8] = [
        (400, ""),
        (401, ""),
        (403, permission),
        (404, ""),
        (418, ""),
        (501, ""),
        (302, ""),
        (200, "not json"),
    ];
    for (status, body) in cases {
        let server = serve(ResponseTemplate::new(status).set_body_string(body)).await;
        let _failed = get(&client_of(&cfg(&server.uri()))).await.unwrap_err();
        assert_eq!(received(&server).await, 1, "status {status} was retried");
    }
    // A 200 whose envelope does not say success is an answer, not a transport fault.
    let server = serve(ResponseTemplate::new(200).set_body_string(r#"{"status":"error"}"#)).await;
    let _failed = get(&client_of(&cfg(&server.uri()))).await.unwrap_err();
    assert_eq!(received(&server).await, 1);
    // Body over max_response_bytes (256 in `cfg`).
    let server = serve(ResponseTemplate::new(200).set_body_string("x".repeat(1000))).await;
    let got = get(&client_of(&cfg(&server.uri()))).await;
    assert_eq!(got, Err(KiteError::TooLarge { limit: 256 }));
    assert_eq!(received(&server).await, 1);
}

#[tokio::test(start_paused = true)]
async fn ac32_blank_credential_sends_nothing() {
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
}

// ---- AC-33: non-GET ------------------------------------------------------------------

#[test]
fn ac33_non_get_never_retried() {
    use crate::kite::retry::retry_decision;
    use reqwest::Method;

    let retryable = [
        KiteError::Timeout,
        KiteError::Transport,
        KiteError::RateLimited,
        KiteError::Upstream {
            status: 500,
            kind: ApiErrorType::Missing,
        },
        KiteError::Upstream {
            status: 502,
            kind: ApiErrorType::Missing,
        },
        KiteError::Upstream {
            status: 503,
            kind: ApiErrorType::General,
        },
        KiteError::Upstream {
            status: 504,
            kind: ApiErrorType::Missing,
        },
    ];
    for error in &retryable {
        assert!(
            retry_decision(&Method::GET, error),
            "GET must retry {error:?}"
        );
    }
    for verb in [
        Method::POST,
        Method::PUT,
        Method::PATCH,
        Method::DELETE,
        Method::HEAD,
        Method::OPTIONS,
    ] {
        for error in &retryable {
            assert!(
                !retry_decision(&verb, error),
                "{verb} must never retry {error:?}"
            );
        }
    }
}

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
    ];
    for error in &final_answers {
        assert!(
            !retry_decision(&Method::GET, error),
            "GET must not retry {error:?}"
        );
    }
}

// ---- AC-34: bounded queue ------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn ac34_full_queue_refuses_at_once() {
    let server = serve(ResponseTemplate::new(200).set_body_string(OK_BODY)).await;
    let mut config = cfg(&server.uri());
    config.default_per_sec = 1;
    config.max_queued_requests = 2;
    let client = client_of(&config);

    // The first call takes the free slot; the next two wait for one (queue exactly full).
    let first = spawn_get(&client);
    settle().await;
    let waiting = [spawn_get(&client), spawn_get(&client)];
    settle().await;

    // One more is refused at once: no virtual time passes and nothing is sent for it.
    let start = Instant::now();
    let got = get(&client).await;
    assert_eq!(got, Err(KiteError::Busy));
    assert!(secs(start) < 0.01, "refusal waited {}s", secs(start));

    // The queued callers are still served (exactly full is not over full), and the refused
    // call never reached the server.
    assert_eq!(first.await.unwrap(), Ok(vec![1]));
    for w in waiting {
        assert_eq!(w.await.unwrap(), Ok(vec![1]));
    }
    assert_eq!(received(&server).await, 3);
}

#[tokio::test(start_paused = true)]
async fn ac34_a_busy_call_is_not_retried() {
    let server = serve(ResponseTemplate::new(200).set_body_string(OK_BODY)).await;
    let mut config = cfg(&server.uri());
    config.default_per_sec = 1;
    config.max_queued_requests = 1;
    config.max_retries = 3;
    let client = client_of(&config);
    let first = spawn_get(&client);
    settle().await;
    let waiting = spawn_get(&client);
    settle().await;
    let start = Instant::now();
    assert_eq!(get(&client).await, Err(KiteError::Busy));
    assert!(secs(start) < 0.01, "Busy was retried or waited");
    first.await.unwrap().unwrap();
    waiting.await.unwrap().unwrap();
    assert_eq!(received(&server).await, 2);
}

#[tokio::test(start_paused = true)]
async fn ac34_dropped_caller_sends_nothing() {
    let server = serve(ResponseTemplate::new(200).set_body_string(OK_BODY)).await;
    let mut config = cfg(&server.uri());
    config.default_per_sec = 1;
    config.max_queued_requests = 1;
    let client = client_of(&config);

    let first = spawn_get(&client);
    settle().await;
    let doomed = spawn_get(&client);
    settle().await;
    // The queue is full; drop the waiting caller.
    doomed.abort();
    assert!(doomed.await.unwrap_err().is_cancelled());
    settle().await;

    // Its place is free again: a new caller queues instead of being refused.
    let replacement = spawn_get(&client);
    settle().await;
    first.await.unwrap().unwrap();
    assert_eq!(replacement.await.unwrap(), Ok(vec![1]));

    // Let plenty of virtual time pass: the dropped caller must not fire later.
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(received(&server).await, 2, "first + replacement only");
}

// ---- AC-35: logs ---------------------------------------------------------------------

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

#[tokio::test(start_paused = true)]
async fn ac35_retry_log_has_no_secret() {
    let capture = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(capture.clone())
        // Our own target only: hyper logs the peer address at TRACE, which the production
        // filter never enables and this crate cannot control (reviewer: tester test narrowed).
        .with_env_filter("bazaar_data=trace")
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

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
