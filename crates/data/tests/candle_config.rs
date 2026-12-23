//! The `kite.historical_adjusted` key: shipped, listed as unverified, and with no default in code.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use bazaar_core::config::{DataConfig, parse_str};

#[test]
fn candle_adjusted_key_is_unverified_and_has_no_default() {
    const SHIPPED: &str = include_str!("../../../config/data.toml");
    const LINE: &str = "\nhistorical_adjusted = true";
    let shipped = parse_str::<DataConfig>(SHIPPED).unwrap();
    let key = "kite.historical_adjusted";
    assert!(shipped.unverified.iter().any(|k| k == key), "until O13");
    assert!(shipped.kite.unwrap().historical_adjusted);
    assert!(SHIPPED.contains(LINE));

    let off = SHIPPED.replacen(LINE, "\nhistorical_adjusted = false", 1);
    let off = parse_str::<DataConfig>(&off).unwrap().kite.unwrap();
    assert!(!off.historical_adjusted);

    let missing = parse_str::<DataConfig>(&SHIPPED.replacen(LINE, "", 1))
        .expect_err("refused")
        .to_string();
    assert!(missing.contains("historical_adjusted"), "{missing}");
}

/// AC-504: `[kite.bar_settle_secs]` with `intraday` and `daily`, unverified, no default in code.
#[test]
fn candle_bar_settle_config_required() {
    const SHIPPED: &str = include_str!("../../../config/data.toml");
    let shipped = parse_str::<DataConfig>(SHIPPED).unwrap();
    // Parsing also proves the listed name is a known key.
    let key = "kite.bar_settle_secs";
    assert!(shipped.unverified.iter().any(|k| k == key), "until O13");
    assert!(SHIPPED.contains("\n[kite.bar_settle_secs]"));

    // The shipped file with the line of `name` replaced (or dropped).
    let edited = |name: &str, new: Option<&str>| {
        let prefix = format!("{name} = ");
        assert_eq!(
            SHIPPED.lines().filter(|l| l.starts_with(&prefix)).count(),
            1,
            "one `{name} =` line"
        );
        SHIPPED
            .lines()
            .filter_map(|l| {
                if l.starts_with(&prefix) {
                    new.map(|v| format!("{prefix}{v}"))
                } else {
                    Some(l.to_owned())
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    for name in ["intraday", "daily"] {
        for bad in [None, Some("-1"), Some("1.5"), Some("\"60\"")] {
            let error = parse_str::<DataConfig>(&edited(name, bad))
                .expect_err("refused")
                .to_string();
            assert!(error.contains(name), "{name} {bad:?}: {error}");
        }
    }
}
