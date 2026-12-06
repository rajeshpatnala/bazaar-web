//! AC-35 (slice 3): the `[kite]` retry and queue keys, their bounds, and the shipped file.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use bazaar_core::config::{DataConfig, parse_str};

const SHIPPED: &str = include_str!("../../../config/data.toml");
const KEYS: [&str; 4] = [
    "max_retries",
    "retry_base_ms",
    "retry_max_ms",
    "max_queued_requests",
];

fn is_key_line(line: &str) -> bool {
    let name = line.split(' ').next().unwrap_or("");
    KEYS.contains(&name)
}

/// Shipped file with the four keys removed, then `extra` put right after `max_quote_batch`.
fn with_keys(extra: &str) -> String {
    let mut out = String::new();
    for line in SHIPPED.lines() {
        if is_key_line(line) {
            continue;
        }
        out.push_str(line);
        out.push('\n');
        if line.starts_with("max_quote_batch") {
            out.push_str(extra);
            out.push('\n');
        }
    }
    out
}

fn keys(retries: u32, base: u32, max: u32, queued: u32) -> String {
    with_keys(&format!(
        "max_retries = {retries}\nretry_base_ms = {base}\nretry_max_ms = {max}\nmax_queued_requests = {queued}"
    ))
}

fn ok(text: &str) -> bool {
    parse_str::<DataConfig>(text).is_ok()
}

#[test]
fn ac35_shipped_file_has_the_defaults() {
    let cfg: DataConfig = parse_str(SHIPPED).unwrap();
    let k = cfg.kite().unwrap();
    assert_eq!(k.max_retries, 3);
    assert_eq!(k.retry_base_ms, 500);
    assert_eq!(k.retry_max_ms, 8000);
    assert_eq!(k.max_queued_requests, 64);
    // engineering defaults, not Kite facts: not listed as unverified
    assert!(
        cfg.unverified
            .iter()
            .all(|u| !u.contains("retry") && !u.contains("max_queued"))
    );
    assert!(SHIPPED.contains("engineering default"));
}

#[test]
fn ac35_loader_rejects_out_of_bounds_retry_keys() {
    assert!(ok(&keys(3, 500, 8000, 64)));
    // edges that are allowed
    assert!(ok(&keys(0, 50, 50, 1)));
    assert!(ok(&keys(5, 5000, 30000, 1000)));
    // max_retries above 5
    assert!(!ok(&keys(6, 500, 8000, 64)));
    // retry_base_ms outside 50..=5000
    assert!(!ok(&keys(3, 49, 8000, 64)));
    assert!(!ok(&keys(3, 5001, 8000, 64)));
    // retry_max_ms below base or above 30000
    assert!(!ok(&keys(3, 500, 499, 64)));
    assert!(!ok(&keys(3, 500, 30001, 64)));
    // max_queued_requests 0 or above 1000
    assert!(!ok(&keys(3, 500, 8000, 0)));
    assert!(!ok(&keys(3, 500, 8000, 1001)));
}

#[test]
fn ac35_loader_rejects_a_missing_key() {
    let full = keys(3, 500, 8000, 64);
    for key in KEYS {
        let prefix = format!("{key} ");
        let text: String = full
            .lines()
            .filter(|l| !l.starts_with(&prefix))
            .map(|l| format!("{l}\n"))
            .collect();
        assert!(!ok(&text), "missing {key} must be rejected");
    }
}
