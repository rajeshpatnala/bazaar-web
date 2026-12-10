use std::io;
use std::sync::Mutex;

use bazaar_core::config::{DataConfig, parse_str};
use serde_json::{Value, json};
use tracing_subscriber::fmt::MakeWriter;

use super::*;
use crate::kite::client::Scheme;
use crate::kite::test_server::{Mock, MockServer, ResponseTemplate, method};

fn now() -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(2026, 12, 11, 10, 16, 0).unwrap()
}

fn read(quote: &Value) -> Option<QuoteSnapshot> {
    snapshot(&serde_json::value::to_raw_value(quote).unwrap(), now())
}

#[test]
fn negative_or_text_circuit_limit_is_unknown() {
    for bad in [json!(-1110.65), json!("1110.65")] {
        let quote = json!({
            "timestamp": "2026-12-11 10:15:30",
            "last_price": 1234.05,
            "lower_circuit_limit": bad,
            "upper_circuit_limit": bad,
        });
        let got = read(&quote).unwrap();
        assert_eq!((got.lower_circuit, got.upper_circuit), (None, None));
    }
}

#[test]
fn a_time_equal_to_now_is_kept_and_one_second_later_is_not() {
    let at = |time: &str| read(&json!({"timestamp": time, "last_price": 10}));
    assert!(at("2026-12-11 10:16:00").is_some());
    assert!(at("2026-12-11 10:16:01").is_none());
}

#[test]
fn symbol_length_is_bounded() {
    assert!(is_symbol(&"A".repeat(MAX_SYMBOL_LEN)));
    assert!(!is_symbol(&"A".repeat(MAX_SYMBOL_LEN + 1)));
    assert!(is_symbol("NIFTY 50"));
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl io::Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Capture {
    type Writer = Self;

    fn make_writer(&'a self) -> Self {
        self.clone()
    }
}

struct Now;

impl Clock for Now {
    fn now_ist(&self) -> DateTime<Tz> {
        now()
    }
}

fn quotes_at(base: String) -> KiteQuotes {
    let text = include_str!("../../../../../config/data.toml");
    let shipped = parse_str::<DataConfig>(text).unwrap().kite.unwrap();
    let config = KiteSection {
        api_base: base,
        allowed_hosts: vec!["127.0.0.1".to_owned()],
        max_retries: 0,
        ..shipped
    };
    let expires = now() + chrono::Duration::hours(1);
    KiteQuotes::new(
        KiteClient::build(&config, Scheme::LoopbackHttp).unwrap(),
        &config,
        Secret::new("KEY-zzz111".into()),
        AccessToken::new(Secret::new("TOKEN-zzz222".into()), expires),
        Arc::new(Now),
    )
}

/// Every level, down to trace, over a good reply and a failed one.
#[tokio::test]
async fn trace_logs_carry_no_key_token_url_or_body() {
    let capture = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(capture.clone())
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    for status in [200, 500] {
        let server = MockServer::start().await;
        let body = r#"{"status":"success","data":{},"message":"BODYLEAK"}"#;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .mount(&server)
            .await;
        assert!(quotes_at(server.uri()).quote("INFY").await.is_err());
    }
    let logs = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(logs.contains("kite quotes unknown"), "nothing captured");
    for leak in ["zzz111", "zzz222", "BODYLEAK", "http://", "/quote", "INFY"] {
        assert!(!logs.contains(leak), "log leaks {leak}: {logs}");
    }
}
