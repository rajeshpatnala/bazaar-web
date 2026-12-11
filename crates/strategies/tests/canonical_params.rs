//! F9E slice 15a4, AC-56b: the one-line canonical params text behind `params_hash`
//! (tech-lead decision 2026-12-11).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fmt::Write as _;
use std::path::Path;

use bazaar_core::backtest_run::MAX_PARAMS_TEXT_LEN;
use bazaar_core::config::{self, StrategiesConfig};
use bazaar_core::text_guard::is_hidden;
use bazaar_strategies::{canonical_params_text, params_hash};
use sha2::{Digest, Sha256};

fn shipped() -> StrategiesConfig {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
    config::load(&dir).unwrap()
}

fn sha(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .fold(String::new(), |mut acc, b| {
            let _ = write!(acc, "{b:02x}");
            acc
        })
}

/// The text read back as TOML.
fn parsed(text: &str) -> toml::Table {
    let doc: toml::Table = toml::from_str(&format!("t = {text}")).unwrap();
    doc["t"].as_table().expect("an inline table").clone()
}

#[test]
fn canonical_params_text_is_one_line_for_every_shipped_table() {
    let cfg = shipped();
    assert!(cfg.strategy.len() >= 3, "fixture");
    for (id, table) in &cfg.strategy {
        let text = canonical_params_text(id, table).unwrap();
        assert!(!text.chars().any(char::is_control), "{id}: {text:?}");
        assert!(text.len() <= MAX_PARAMS_TEXT_LEN, "{id}: {}", text.len());
        // Nothing is lost or added: it is the whole table without `enabled`.
        let mut expected = table.clone();
        assert!(expected.remove("enabled").is_some(), "fixture: {id}");
        assert_eq!(parsed(&text), expected, "{id}");
        // One code path: the live hash is the hash of exactly this text.
        assert_eq!(params_hash(id, table).unwrap(), sha(&text), "{id}");
    }
}

#[test]
fn canonical_params_text_escapes_string_newline() {
    let base = shipped().strategy["donchian_breakout"].clone();
    let with = |value: &str| {
        let mut t = base.clone();
        t.insert("note".into(), toml::Value::String(value.into()));
        t
    };
    // Each differs only in how the string breaks.
    let values = [
        "a\nb",
        "ab",
        "a b",
        "a\\nb",
        "a\r\nb",
        "a\u{1b}b",
        "a\u{0}b",
        "a\u{2028}b",
        "a\u{2029}b",
        "a\u{202E}b",
        "a\u{2066}b",
        "a\u{200F}b",
        "a\u{E0041}b",
    ];
    let mut texts = Vec::new();
    let mut hashes = Vec::new();
    for v in values {
        let t = with(v);
        let text = canonical_params_text("donchian_breakout", &t).unwrap();
        assert!(!text.chars().any(char::is_control), "{v:?}: {text:?}");
        // SEC-318-1: bidi and line/paragraph separators are escaped too, never written raw.
        assert!(!text.chars().any(is_hidden), "{v:?}: {text:?}");
        assert_eq!(parsed(&text)["note"].as_str(), Some(v), "{v:?}: {text:?}");
        hashes.push(params_hash("donchian_breakout", &t).unwrap());
        texts.push(text);
    }
    for list in [&mut texts, &mut hashes] {
        list.sort();
        list.dedup();
        assert_eq!(list.len(), values.len(), "{list:?}");
    }
}
