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
