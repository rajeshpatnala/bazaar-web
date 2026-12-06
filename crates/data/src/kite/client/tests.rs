//! Client tests; mock servers on 127.0.0.1 only (`kite/tests/test_server.rs`).

use std::io::Write;
use std::net::TcpListener;

use crate::kite::test_server::{
    Mock, MockServer, ResponseTemplate, header, method, path, query_param, raw_server,
};
use bazaar_core::config::{DataConfig, parse_str};

use super::*;

mod retry;

const KEY: &str = "KEY-zzz111";
const TOKEN: &str = "TOKEN-zzz222";

fn shipped() -> KiteSection {
    let text = include_str!("../../../../../config/data.toml");
    parse_str::<DataConfig>(text).unwrap().kite.unwrap()
}

fn local(base: &str) -> KiteSection {
    KiteSection {
        api_base: base.to_owned(),
        allowed_hosts: vec!["127.0.0.1".to_owned()],
        // Generous, so a loaded machine cannot turn another result into `Timeout`.
        connect_timeout_secs: 10,
        request_timeout_secs: 10,
        max_response_bytes: 256,
        // No retry here, so a failing status answers at once; retry tests set their own.
        max_retries: 0,
        ..shipped()
    }
}

fn client(base: &str) -> KiteClient {
    KiteClient::build(&local(base), Scheme::LoopbackHttp).unwrap()
}

/// One signed GET of `/x` as JSON.
async fn call(client: &KiteClient) -> Result<Vec<u32>, KiteError> {
    let (api_key, access_token) = (Secret::new(KEY.into()), Secret::new(TOKEN.into()));
    let credentials = KiteCredentials {
        api_key: &api_key,
        access_token: &access_token,
    };
    client.get_json("/x", &[], credentials).await
}

async fn serve(response: ResponseTemplate) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(response)
        .mount(&server)
        .await;
    server
}

async fn answer(status: u16, body: &str) -> Result<Vec<u32>, KiteError> {
    let server = serve(ResponseTemplate::new(status).set_body_string(body)).await;
    call(&client(&server.uri())).await
}

#[test]
fn production_client_takes_the_shipped_config_and_refuses_other_targets() {
    assert!(KiteClient::new(&shipped()).is_ok());
    for base in [
        "http://api.kite.trade",
        "https://evil.example",
        "https://api.kite.trade.evil.example",
        "https://user@api.kite.trade",
        "https://:pw@api.kite.trade",
        "https://api.kite.trade:8443",
        "http://127.0.0.1:9",
        "not a url",
    ] {
        let mut config = shipped();
        config.api_base = base.to_owned();
        let got = KiteClient::new(&config).unwrap_err();
        assert_eq!(got, KiteError::DisallowedTarget, "{base}");
    }
    for base in ["https://api.kite.trade/v9", "https://api.kite.trade/?a=1"] {
        let mut config = shipped();
        config.api_base = base.to_owned();
        let got = KiteClient::new(&config).unwrap_err();
        assert_eq!(got, KiteError::Config("api_base must end at the host"));
    }
}

#[test]
fn listing_a_host_in_config_does_not_make_it_an_api_host() {
    // `kite.zerodha.com` is the shipped login host; it must not take the API credential either.
    for host in [
        "evil.example",
        "kite.zerodha.com",
        "evilkite.trade",
        "api.kite.trade.evil.example",
        "kite.trade",
        "192.0.2.1",
        "[::1]",
    ] {
        let mut config = shipped();
        config.allowed_hosts.push(host.to_owned());
        config.api_base = format!("https://{host}");
        let got = KiteClient::new(&config).unwrap_err();
        assert_eq!(got, KiteError::DisallowedTarget, "{host}");
    }
}

#[test]
fn unbounded_settings_are_refused() {
    let broken: [fn(&mut KiteSection); 3] = [
        |c| c.connect_timeout_secs = 0,
        |c| c.request_timeout_secs = 0,
        |c| c.max_response_bytes = 0,
    ];
    for change in broken {
        let mut config = shipped();
        change(&mut config);
        let got = KiteClient::new(&config);
        assert!(matches!(got, Err(KiteError::Config(_))), "{got:?}");
    }
}

#[test]
fn a_path_cannot_change_the_target() {
    let client = KiteClient::new(&shipped()).unwrap();
    for bad in [
        "quote",
        "//evil.example/x",
        "https://evil.example/x",
        "/a/../b",
        "/a/./b",
        "/a/%2e%2e/b",
        "/a?x=1",
        "/a#f",
        "/\\evil.example",
        "/a b",
    ] {
        let got = client.url(bad, &[]).unwrap_err();
        assert_eq!(got, KiteError::InvalidRequest("path is not a plain path"));
    }
    let url = client.url("/quote", &[("i", "NSE:M&M"), ("i", "NSE:X")]);
    assert_eq!(
        url.unwrap().as_str(),
        "https://api.kite.trade/quote?i=NSE%3AM%26M&i=NSE%3AX"
    );
}

#[tokio::test]
async fn signed_get_sends_headers_and_query_and_unwraps_data() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .and(query_param("i", "NSE:X"))
        .and(header("X-Kite-Version", "3"))
        .and(header(
            "Authorization",
            format!("token {KEY}:{TOKEN}").as_str(),
        ))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(r#"{"status":"success","data":[7]}"#),
        )
        .expect(1)
        .mount(&server)
        .await;
    let (api_key, access_token) = (Secret::new(KEY.into()), Secret::new(TOKEN.into()));
    let credentials = KiteCredentials {
        api_key: &api_key,
        access_token: &access_token,
    };
    let got: Vec<u32> = client(&server.uri())
        .get_json("/x", &[("i", "NSE:X")], credentials)
        .await
        .unwrap();
    assert_eq!(got, [7]);
}

#[tokio::test]
async fn a_blank_or_unsendable_credential_sends_nothing() {
    let server = MockServer::start().await;
    let client = client(&server.uri());
    let unsendable = KiteError::InvalidRequest("credential is not a header value");
    for (key, token, want) in [
        ("", TOKEN, KiteError::LoginRequired),
        (KEY, "  ", KiteError::LoginRequired),
        (KEY, "a\r\nb", unsendable),
    ] {
        let (api_key, access_token) = (Secret::new(key.into()), Secret::new(token.into()));
        let credentials = KiteCredentials {
            api_key: &api_key,
            access_token: &access_token,
        };
        let got = client.get_bytes("/x", &[], credentials).await;
        assert_eq!(got.unwrap_err(), want);
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn every_failing_status_is_a_typed_error() {
    use ApiErrorType::{General, Input, Missing, Other, Permission, Token};
    let body = |kind: &str| format!(r#"{{"status":"error","error_type":"{kind}"}}"#);
    let rejected = |status, kind| KiteError::Rejected { status, kind };
    let upstream = |status, kind| KiteError::Upstream { status, kind };
    for (status, text, want) in [
        (403, body("TokenException"), KiteError::LoginRequired),
        (403, body("PermissionException"), rejected(403, Permission)),
        (403, "<html>".into(), rejected(403, Missing)),
        // Too large to read: the status still decides.
        (403, "x".repeat(300), rejected(403, Missing)),
        (400, body("InputException"), rejected(400, Input)),
        (404, body("NewException"), rejected(404, Other)),
        (429, String::new(), KiteError::RateLimited),
        (500, body("GeneralException"), upstream(500, General)),
        (503, body("TokenException"), upstream(503, Token)),
        // A success status other than 200 may be a partial body.
        (
            206,
            r#"{"status":"success","data":[]}"#.into(),
            rejected(206, Missing),
        ),
        (200, body("InputException"), rejected(200, Input)),
        (200, r#"{"data":[1]}"#.into(), rejected(200, Missing)),
    ] {
        assert_eq!(answer(status, &text).await, Err(want), "{status} {text}");
    }
}

#[tokio::test]
async fn bad_json_is_a_decode_error() {
    for text in [
        "",
        "{",
        "<html>",
        r#"{"status":"success"}"#,
        r#"{"status":"success","data":"x"}"#,
    ] {
        let got = answer(200, text).await;
        assert!(matches!(got, Err(KiteError::Decode { .. })), "{got:?}");
    }
}

#[tokio::test]
async fn optional_data_must_be_present_and_only_null_is_none() {
    let optional = async |text: &str| {
        let server = serve(ResponseTemplate::new(200).set_body_string(text)).await;
        let (api_key, access_token) = (Secret::new(KEY.into()), Secret::new(TOKEN.into()));
        let credentials = KiteCredentials {
            api_key: &api_key,
            access_token: &access_token,
        };
        let client = client(&server.uri());
        client
            .get_json::<Option<Vec<u32>>>("/x", &[], credentials)
            .await
    };
    let missing = optional(r#"{"status":"success"}"#).await;
    assert!(
        matches!(missing, Err(KiteError::Decode { .. })),
        "{missing:?}"
    );
    let null = optional(r#"{"status":"success","data":null}"#).await;
    assert_eq!(null, Ok(None));
    let some = optional(r#"{"status":"success","data":[1]}"#).await;
    assert_eq!(some, Ok(Some(vec![1])));
}

#[tokio::test]
async fn a_redirect_is_never_followed() {
    // The destination is on the allowlist too, so only the redirect policy stops it.
    let destination = serve(ResponseTemplate::new(200)).await;
    for status in [301, 302, 307, 308] {
        let location = format!("{}/x", destination.uri());
        let reply = ResponseTemplate::new(status).insert_header("Location", location.as_str());
        let server = serve(reply).await;
        let got = call(&client(&server.uri())).await;
        assert_eq!(got, Err(KiteError::Redirect { status }));
    }
    assert!(destination.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_body_over_the_cap_is_refused_with_or_without_a_length() {
    let too_large = Err(KiteError::TooLarge { limit: 256 });
    assert_eq!(answer(200, &"x".repeat(257)).await, too_large);
    let chunk = format!("80\r\n{}\r\n", "x".repeat(128));
    let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
    // Never terminated: the cap, not the end of the stream, must stop the read.
    let base = raw_server(format!("{head}{chunk}{chunk}{chunk}"), 3000);
    assert_eq!(call(&client(&base)).await, too_large);
    // Exactly at the cap is accepted.
    let exact = format!("{:256}", r#"{"status":"success","data":[1]}"#);
    assert_eq!(answer(200, &exact).await, Ok(vec![1]));
}

#[tokio::test]
async fn slow_headers_and_a_stalled_body_time_out() {
    let impatient = |base: &str| {
        let config = KiteSection {
            connect_timeout_secs: 1,
            request_timeout_secs: 1,
            ..local(base)
        };
        KiteClient::build(&config, Scheme::LoopbackHttp).unwrap()
    };
    let slow = ResponseTemplate::new(200).set_delay(Duration::from_secs(5));
    let server = serve(slow).await;
    let got = call(&impatient(&server.uri())).await;
    assert_eq!(got, Err(KiteError::Timeout));
    let stalled = "HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{";
    let base = raw_server(stalled.into(), 5000);
    assert_eq!(call(&impatient(&base)).await, Err(KiteError::Timeout));
}

#[tokio::test]
async fn a_cut_body_or_refused_connection_is_a_transport_error() {
    let cut = "HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{";
    let base = raw_server(cut.into(), 0);
    assert_eq!(call(&client(&base)).await, Err(KiteError::Transport));
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    assert_eq!(call(&client(&base)).await, Err(KiteError::Transport));
}

#[tokio::test]
async fn no_error_or_debug_text_shows_a_credential_or_the_body() {
    let echo = format!(r#"{{"status":"success","data":"{TOKEN}"}}"#);
    let hostile = format!(r#"{{"status":"error","error_type":"{TOKEN}","message":"{KEY}"}}"#);
    let mut errors = Vec::new();
    for (status, body) in [
        (200, &echo),
        (200, &hostile),
        (403, &hostile),
        (500, &hostile),
    ] {
        errors.push(answer(status, body).await.unwrap_err());
    }
    for error in errors {
        let text = format!("{error} {error:?}");
        assert!(!text.contains("zzz"), "{text}");
    }
    let (api_key, access_token) = (Secret::new(KEY.into()), Secret::new(TOKEN.into()));
    let credentials = KiteCredentials {
        api_key: &api_key,
        access_token: &access_token,
    };
    let sent = authorization(credentials).unwrap();
    let client = KiteClient::new(&shipped()).unwrap();
    let text = format!("{credentials:?} {sent:?} {client:?}");
    assert!(!text.contains("zzz"), "{text}");
}

/// A client whose default bucket allows one call a second and queues one waiter.
fn slow_client(base: &str) -> KiteClient {
    let config = KiteSection {
        default_per_sec: 1,
        max_queued_requests: 1,
        ..local(base)
    };
    KiteClient::build(&config, Scheme::LoopbackHttp).unwrap()
}

/// Paused time jumps to the next timer while real socket I/O is pending, so these tests never
/// let a call reach the socket: the first slot is used up on the limiter directly, and every
/// call under test must stop at the limiter. The mock server proves nothing was sent.
async fn used_up(base: &str) -> KiteClient {
    let client = slow_client(base);
    client.limiter.acquire(Bucket::Default).await.unwrap();
    client
}

const OK: &str = r#"{"status":"success","data":[7]}"#;

#[derive(Clone, Default)]
struct LogBuf(Arc<std::sync::Mutex<Vec<u8>>>);

impl Write for LogBuf {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test(start_paused = true)]
async fn ac34_acquire_runs_before_send() {
    let server = serve(ResponseTemplate::new(200).set_body_string(OK)).await;
    let client = used_up(&server.uri()).await;
    // The call must wait about a second for its slot: nothing is sent meanwhile.
    let waiting = {
        let client = client.clone();
        tokio::spawn(async move { call(&client).await })
    };
    // Give a call that skipped the limiter real time to reach the socket, without moving the
    // paused clock (no await on a timer here).
    for _ in 0..200 {
        tokio::task::yield_now().await;
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!waiting.is_finished(), "the call did not wait for a slot");
    assert!(server.received_requests().await.unwrap().is_empty());
    waiting.abort();
}

#[tokio::test(start_paused = true)]
async fn ac34_busy_sends_nothing_and_clones_share_one_budget() {
    let server = serve(ResponseTemplate::new(200).set_body_string(OK)).await;
    let client = used_up(&server.uri()).await;
    let waiter = {
        let client = client.clone();
        tokio::spawn(async move { call(&client).await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    // The queue (one place) is full: a clone is refused at once and sends nothing.
    let logs = LogBuf::default();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer({
            let logs = logs.clone();
            move || logs.clone()
        })
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    let refused = call(&client.clone()).await;
    drop(guard);
    assert_eq!(refused, Err(KiteError::Busy));
    assert!(server.received_requests().await.unwrap().is_empty());
    // The cancelled waiter never sends, even after its slot has passed.
    waiter.abort();
    let _ = waiter.await;
    tokio::time::sleep(Duration::from_millis(2000)).await;
    assert!(server.received_requests().await.unwrap().is_empty());
    let text = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(text.contains("kite call refused"), "{text}");
    assert!(text.contains("attempt=1"), "{text}");
    let lower = text.to_lowercase();
    for secret in ["zzz", "authorization", "access_token", "?"] {
        assert!(!lower.contains(secret), "{secret}: {text}");
    }
}

#[tokio::test(start_paused = true)]
async fn historical_call_waits_in_historical_bucket() {
    let server = serve(ResponseTemplate::new(200).set_body_string(OK)).await;
    let config = KiteSection {
        historical_per_sec: 1,
        default_per_sec: 1000,
        ..local(&server.uri())
    };
    let client = KiteClient::build(&config, Scheme::LoopbackHttp).unwrap();
    client.limiter.acquire(Bucket::Historical).await.unwrap();
    let waiting = {
        let (client, key, token) = (
            client.clone(),
            Secret::new(KEY.into()),
            Secret::new(TOKEN.into()),
        );
        tokio::spawn(async move {
            let credentials = KiteCredentials {
                api_key: &key,
                access_token: &token,
            };
            client
                .get_bytes("/instruments/historical/1/day", &[], credentials)
                .await
        })
    };
    for _ in 0..200 {
        tokio::task::yield_now().await;
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!waiting.is_finished(), "historical call skipped its bucket");
    assert!(server.received_requests().await.unwrap().is_empty());
    let start = tokio::time::Instant::now();
    client.limiter.acquire(Bucket::Default).await.unwrap();
    assert!(start.elapsed() < Duration::from_millis(500));
    waiting.abort();
}

// Retry tests over a real socket run on the real clock with the smallest waits the loader
// allows (50 ms): paused time jumps to the next timer while socket I/O is pending, which would
// fire the request timeout. They assert counts and lower bounds only; the exact doubling and
// cap are proved on `Backoff` itself (`retry/tests/unit.rs`).
fn retrying(base: &str, max_retries: u32) -> KiteClient {
    let config = KiteSection {
        max_retries,
        retry_base_ms: 50,
        retry_max_ms: 1000,
        ..local(base)
    };
    KiteClient::build(&config, Scheme::LoopbackHttp).unwrap()
}

async fn count(server: &MockServer) -> usize {
    server.received_requests().await.unwrap().len()
}

#[tokio::test]
async fn ac32_retries_429_then_gives_up() {
    let server = serve(ResponseTemplate::new(429)).await;
    let start = std::time::Instant::now();
    let got = call(&retrying(&server.uri(), 3)).await;
    assert!(matches!(got, Err(KiteError::RateLimited)), "{got:?}");
    assert_eq!(count(&server).await, 4);
    // 50 + 100 + 200 ms at least.
    assert!(start.elapsed() >= Duration::from_millis(350));
}

#[tokio::test]
async fn ac32_login_required_not_retried() {
    for (status, body) in [
        (403, r#"{"status":"error","error_type":"TokenException"}"#),
        (400, ""),
        (404, ""),
        (200, "{"),
    ] {
        let server = serve(ResponseTemplate::new(status).set_body_string(body)).await;
        let _failed = call(&retrying(&server.uri(), 3)).await.unwrap_err();
        assert_eq!(count(&server).await, 1, "{status}");
    }
    let server = serve(ResponseTemplate::new(200).set_body_string("x".repeat(300))).await;
    let got = call(&retrying(&server.uri(), 3)).await;
    assert_eq!(got, Err(KiteError::TooLarge { limit: 256 }));
    assert_eq!(count(&server).await, 1);
}

#[tokio::test]
async fn ac32_retry_after_over_cap_gives_up() {
    let over = serve(ResponseTemplate::new(429).insert_header("Retry-After", "2")).await;
    assert_eq!(
        call(&retrying(&over.uri(), 3)).await,
        Err(KiteError::RateLimited)
    );
    assert_eq!(count(&over).await, 1);
    let within = serve(ResponseTemplate::new(429).insert_header("Retry-After", "1")).await;
    let start = std::time::Instant::now();
    let _failed = call(&retrying(&within.uri(), 1)).await.unwrap_err();
    assert_eq!(count(&within).await, 2);
    assert!(start.elapsed() >= Duration::from_millis(1000));
}

#[tokio::test(start_paused = true)]
async fn busy_refusal_log_has_attempt_number() {
    let server = serve(ResponseTemplate::new(200).set_body_string(OK)).await;
    let client = used_up(&server.uri()).await;
    let waiter = {
        let client = client.clone();
        tokio::spawn(async move { call(&client).await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    let logs = LogBuf::default();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer({
            let logs = logs.clone();
            move || logs.clone()
        })
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    assert_eq!(call(&client).await, Err(KiteError::Busy));
    drop(guard);
    waiter.abort();
    let text = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(
        text.contains("attempt=1") && text.contains("category=\"busy\""),
        "{text}"
    );
}

#[tokio::test]
async fn ac31_every_retry_attempt_waits_for_a_slot() {
    let server = serve(ResponseTemplate::new(503)).await;
    let config = KiteSection {
        default_per_sec: 1,
        max_retries: 1,
        retry_base_ms: 50,
        retry_max_ms: 1000,
        ..local(&server.uri())
    };
    let client = KiteClient::build(&config, Scheme::LoopbackHttp).unwrap();
    let start = std::time::Instant::now();
    let _failed = call(&client).await.unwrap_err();
    assert_eq!(count(&server).await, 2);
    // The retry waits for the next slot (1 s), far past its own 50 ms backoff.
    assert!(start.elapsed() >= Duration::from_millis(900));
}

#[tokio::test]
async fn ac35_retry_log_has_no_secret() {
    let server = serve(ResponseTemplate::new(503)).await;
    let logs = LogBuf::default();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer({
            let logs = logs.clone();
            move || logs.clone()
        })
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    let _failed = call(&retrying(&server.uri(), 1)).await.unwrap_err();
    drop(guard);
    let text = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(
        text.contains("will be retried")
            && text.contains("attempt=1")
            && text.contains("category=\"upstream\"")
            && text.contains("wait_ms=50"),
        "{text}"
    );
    for secret in [KEY, TOKEN, "Authorization", "127.0.0.1"] {
        assert!(!text.contains(secret), "{secret} in log: {text}");
    }
}
