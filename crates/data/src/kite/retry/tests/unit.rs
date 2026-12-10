use std::time::Duration;

use reqwest::Method;

use crate::kite::retry::{Backoff, category, parse_retry_after, retry_decision};
use crate::kite::{ApiErrorType, KiteError};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

#[test]
fn ac33_non_get_never_retried() {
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
fn ac32_backoff_doubles_and_is_capped_without_jitter() {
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
    for bad in ["", "-1", "1.5", "Wed, 21 Oct 2026 07:28:00 GMT"] {
        assert_eq!(parse_retry_after(bad), None, "{bad}");
    }
}

#[test]
fn ac482_all_digit_retry_after_is_kept_however_large_so_it_gives_up() {
    assert_eq!(
        parse_retry_after("99999999999"),
        Some(Duration::from_secs(99_999_999_999))
    );
    assert_eq!(
        parse_retry_after("18446744073709551615"),
        Some(Duration::from_secs(u64::MAX))
    );
    let thousand_digits = "9".repeat(1000);
    let b = Backoff::new(3, 500, 30_000);
    for huge in [
        "18446744073709551616",
        "99999999999999999999",
        " 99999999999999999999 ",
        thousand_digits.as_str(),
    ] {
        let asked = parse_retry_after(huge);
        assert!(
            asked.is_some_and(|d| d > ms(u32::MAX.into())),
            "{huge:.24}: {asked:?}"
        );
        assert_eq!(b.wait(0, asked), None, "{huge:.24}");
    }
}

#[test]
fn ac482_retry_after_that_is_not_a_number_is_absent() {
    // The empty string is the trap: "every character is a digit" is true of it.
    for bad in [
        "",
        "   ",
        "-99999999999999999999",
        "99999999999999999999x",
        "12abc",
        "soon",
        "\u{0661}\u{0662}",
    ] {
        assert_eq!(parse_retry_after(bad), None, "{bad:?}");
    }
}

#[test]
fn ac482_retry_after_below_the_base_waits_the_base() {
    let b = Backoff::new(3, 500, 8000);
    assert_eq!(parse_retry_after("0"), Some(Duration::ZERO));
    // The base, on every retry (not the doubled backoff).
    assert_eq!(b.wait(0, Some(Duration::ZERO)), Some(ms(500)));
    assert_eq!(b.wait(2, Some(Duration::ZERO)), Some(ms(500)));
    assert_eq!(b.wait(0, Some(ms(100))), Some(ms(500)));
    assert_eq!(b.wait(0, Some(ms(500))), Some(ms(500)));
    assert_eq!(b.wait(2, Some(ms(2000))), Some(ms(2000)));
    // The floor does not buy extra retries.
    assert_eq!(b.wait(3, Some(Duration::ZERO)), None);
}

#[test]
fn categories_are_fixed_words() {
    assert_eq!(category(&KiteError::Busy), "busy");
    assert_eq!(category(&KiteError::RateLimited), "rate_limited");
    assert_eq!(category(&KiteError::Decode { line: 1, column: 1 }), "other");
}
