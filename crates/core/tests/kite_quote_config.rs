//! LIVE slice 8a, AC-81: `[kite] quote_per_sec` and its loader bound.
#![allow(clippy::unwrap_used)]

use bazaar_core::config::{DataConfig, parse_str};

const SHIPPED: &str = include_str!("../../../config/data.toml");

/// The shipped file with the `quote_per_sec` line replaced.
fn with_line(line: &str) -> String {
    let is_key = |l: &str| l.starts_with("quote_per_sec =");
    assert!(
        SHIPPED.lines().any(is_key),
        "config/data.toml has no [kite] quote_per_sec"
    );
    SHIPPED
        .lines()
        .map(|l| if is_key(l) { line } else { l })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn ac81_shipped_quote_rate_loads_and_is_listed_unverified() {
    let config = parse_str::<DataConfig>(SHIPPED).unwrap();
    assert!(config.unverified.iter().any(|k| k == "kite.quote_per_sec"));
    assert!(!config.source.trim().is_empty());
    assert!(config.verified_on.is_some());
    let kite = config.kite().unwrap();
    assert!(kite.quote_per_sec >= 1 && kite.quote_per_sec <= kite.default_per_sec);
}

#[test]
fn ac81_loader_refuses_missing_quote_per_sec() {
    let e = parse_str::<DataConfig>(&with_line(""))
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("missing field") && e.contains("quote_per_sec"),
        "{e}"
    );
}

#[test]
fn ac81_loader_refuses_zero_or_above_default_quote_per_sec() {
    let default = parse_str::<DataConfig>(SHIPPED)
        .unwrap()
        .kite()
        .unwrap()
        .default_per_sec;
    for bad in [0, default + 1] {
        let text = with_line(&format!("quote_per_sec = {bad}"));
        let e = parse_str::<DataConfig>(&text).unwrap_err().to_string();
        assert!(e.contains("kite.quote_per_sec"), "{bad}: {e}");
    }
    for edge in [1, default] {
        let text = with_line(&format!("quote_per_sec = {edge}"));
        let config = parse_str::<DataConfig>(&text).unwrap();
        assert_eq!(config.kite().unwrap().quote_per_sec, edge);
    }
}
