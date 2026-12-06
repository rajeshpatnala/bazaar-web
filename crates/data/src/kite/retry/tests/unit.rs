use std::time::Duration;

use reqwest::Method;

use crate::kite::retry::{Backoff, category, parse_retry_after, retry_decision};
use crate::kite::{ApiErrorType, KiteError};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn only_get_and_only_transient_errors_are_retried() {
    let upstream = |status| KiteError::Upstream {
        status,
        kind: ApiErrorType::Missing,
    };
    for e in [
        KiteError::Timeout,
        KiteError::Transport,
        KiteError::RateLimited,
        upstream(500),
        upstream(502),
        upstream(503),
        upstream(504),
    ] {
        assert!(retry_decision(&Method::GET, &e), "{e:?}");
        assert!(!retry_decision(&Method::POST, &e), "POST {e:?}");
    }
    for e in [
        KiteError::Busy,
        KiteError::LoginRequired,
        upstream(501),
        upstream(505),
        KiteError::Redirect { status: 301 },
    ] {
        assert!(!retry_decision(&Method::GET, &e), "{e:?}");
    }
}

#[test]
fn backoff_doubles_is_capped_and_stops_at_max_retries() {
    let b = Backoff::new(5, 500, 3000);
    let waits: Vec<_> = (0..6).map(|r| b.wait(r, None)).collect();
    let want = [
        Some(ms(500)),
        Some(ms(1000)),
        Some(ms(2000)),
        Some(ms(3000)),
        Some(ms(3000)),
        None,
    ];
    assert_eq!(waits, want);
    assert_eq!(Backoff::new(0, 500, 3000).wait(0, None), None);
}

#[test]
fn retry_after_within_the_cap_replaces_the_backoff_and_over_it_gives_up() {
    let b = Backoff::new(3, 500, 8000);
    assert_eq!(b.wait(0, Some(ms(2000))), Some(ms(2000)));
    assert_eq!(b.wait(0, Some(ms(8000))), Some(ms(8000)));
    assert_eq!(b.wait(0, Some(ms(8001))), None);
    assert_eq!(b.wait(3, Some(ms(1000))), None);
}

#[test]
fn retry_after_is_whole_seconds_only() {
    assert_eq!(parse_retry_after(" 2 "), Some(ms(2000)));
    for bad in [
        "",
        "-1",
        "1.5",
        "Wed, 21 Oct 2026 07:28:00 GMT",
        "99999999999",
    ] {
        assert_eq!(parse_retry_after(bad), None, "{bad}");
    }
}

#[test]
fn categories_are_fixed_words() {
    assert_eq!(category(&KiteError::Busy), "busy");
    assert_eq!(category(&KiteError::RateLimited), "rate_limited");
    assert_eq!(category(&KiteError::Decode { line: 1, column: 1 }), "other");
}
