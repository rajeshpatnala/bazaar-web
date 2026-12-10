//! The developer retry tests from BZ-405b part b; helpers live in `client/tests.rs`.

use super::*;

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
