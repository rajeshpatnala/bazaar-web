//! Typed loading of one `[strategy.<id>]` table of `config/strategies.toml`.
//!
//! Every key is UNVERIFIED (convention or proposal), accepted by the owner on 2026-11-20 and never
//! tuned on strategy P&L. An unknown key or an out-of-range value is a load error.

use std::fmt::Write;

use bazaar_regime::{RegimeFit, RegimeFitError, Trend, VolState};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

/// Why a strategy table could not be used.
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ParamError {
    #[error("strategy {id}: {reason}")]
    Parse { id: String, reason: String },
    #[error("strategy {id}: {key}: {reason}")]
    Invalid {
        id: String,
        key: &'static str,
        reason: &'static str,
    },
    #[error("strategy {id}: regime_fit: {source}")]
    RegimeFit { id: String, source: RegimeFitError },
    #[error("strategies.toml has [strategy.{0}] but no factory builds it")]
    UnknownStrategy(String),
}

/// A params struct: `Default` (the spec defaults), serde with `deny_unknown_fields`, and ranges.
pub trait ParamSet: DeserializeOwned + Default {
    /// Check every range.
    ///
    /// # Errors
    /// `ParamError::Invalid` naming the key.
    fn validate(&self, id: &str) -> Result<(), ParamError>;
}

/// Regime cells as written in the file: `"up:normal"`; trends `up|down|range`, vols `low|normal|high`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegimeFitConfig {
    pub market_trends: Vec<String>,
    pub stock_cells: Vec<String>,
    /// Allowed but weaker cells (must be in `stock_cells`).
    #[serde(default)]
    pub weak_cells: Vec<String>,
}

/// The `[strategy.<id>]` table.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StrategyConfig {
    pub enabled: bool,
    /// Score multiplier the scanner applies to a `Penalised` fit, in (0, 1). UNVERIFIED.
    pub penalty_weight: f64,
    pub regime_fit: RegimeFitConfig,
    pub params: toml::Table,
}

fn trend(id: &str, s: &str) -> Result<Trend, ParamError> {
    match s {
        "up" => Ok(Trend::Up),
        "down" => Ok(Trend::Down),
        "range" => Ok(Trend::Range),
        _ => Err(invalid(id, "regime_fit", "trend must be up, down or range")),
    }
}

/// Long-only: the market gate is Up or Range, so `down` is a load error.
fn market_trend(id: &str, s: &str) -> Result<Trend, ParamError> {
    match trend(id, s)? {
        Trend::Down => Err(invalid(
            id,
            "regime_fit",
            "market_trends may not include down (long-only)",
        )),
        t => Ok(t),
    }
}

fn cell(id: &str, s: &str) -> Result<(Trend, VolState), ParamError> {
    let (t, v) = s
        .split_once(':')
        .ok_or_else(|| invalid(id, "regime_fit", "cell must look like up:normal"))?;
    let vol = match v {
        "low" => VolState::Low,
        "normal" => VolState::Normal,
        "high" => VolState::High,
        _ => return Err(invalid(id, "regime_fit", "vol must be low, normal or high")),
    };
    Ok((trend(id, t)?, vol))
}

fn invalid(id: &str, key: &'static str, reason: &'static str) -> ParamError {
    ParamError::Invalid {
        id: id.to_owned(),
        key,
        reason,
    }
}

impl StrategyConfig {
    /// Parse and validate one strategy table. Its `params` keys and ranges are checked by each
    /// strategy's `parse_params` (every strategy slice's shipped-config test covers disabled tables).
    ///
    /// # Errors
    /// Unknown key, wrong type, `penalty_weight` outside (0, 1), or a bad regime declaration.
    pub fn from_table(id: &str, table: &toml::Table) -> Result<Self, ParamError> {
        let c: Self = table
            .clone()
            .try_into()
            .map_err(|e: toml::de::Error| ParamError::Parse {
                id: id.to_owned(),
                reason: e.message().to_owned(),
            })?;
        if !(c.penalty_weight > 0.0 && c.penalty_weight < 1.0) {
            return Err(invalid(id, "penalty_weight", "must be above 0 and below 1"));
        }
        c.regime_fit(id)?;
        Ok(c)
    }

    /// The declared regime cells, checked with `RegimeFit::check` (a bad declaration only suppresses,
    /// so it is rejected here, at load).
    ///
    /// # Errors
    /// A parse problem, or the `RegimeFitError` from `check`.
    pub fn regime_fit(&self, id: &str) -> Result<RegimeFit, ParamError> {
        let cells = |v: &[String]| v.iter().map(|s| cell(id, s)).collect::<Result<Vec<_>, _>>();
        let fit = RegimeFit {
            market_trends: self
                .regime_fit
                .market_trends
                .iter()
                .map(|s| market_trend(id, s))
                .collect::<Result<_, _>>()?,
            stock_cells: cells(&self.regime_fit.stock_cells)?,
            weak_cells: cells(&self.regime_fit.weak_cells)?,
        };
        fit.check().map_err(|source| ParamError::RegimeFit {
            id: id.to_owned(),
            source,
        })?;
        Ok(fit)
    }
}

/// Parse `[strategy.<id>.params]` into `P` (unknown key = error) and validate its ranges.
///
/// # Errors
/// `Parse` for an unknown key or wrong type, `Invalid` for an out-of-range value.
pub fn parse_params<P: ParamSet>(id: &str, table: &toml::Table) -> Result<P, ParamError> {
    let p: P = table
        .clone()
        .try_into()
        .map_err(|e: toml::de::Error| ParamError::Parse {
            id: id.to_owned(),
            reason: e.message().to_owned(),
        })?;
    p.validate(id)?;
    Ok(p)
}

/// Check one value of key `key` against `P`'s own ranges, every other key at its spec default
/// (the strategy lab's grid check: the ranges live once, in `validate`).
///
/// # Errors
/// `Parse` for a key `P` does not have or a wrong type, `Invalid` for an out-of-range value.
pub fn check_param<P: ParamSet + serde::Serialize>(
    id: &str,
    key: &str,
    value: toml::Value,
) -> Result<(), ParamError> {
    let parse = |reason: String| ParamError::Parse {
        id: id.to_owned(),
        reason,
    };
    let mut table =
        toml::Table::try_from(P::default()).map_err(|e| parse(format!("defaults: {e}")))?;
    let slot = table
        .get_mut(key)
        .ok_or_else(|| parse(format!("{key}: unknown key")))?;
    *slot = value;
    parse_params::<P>(id, &table).map(|_| ())
}

/// The canonical text of a whole `[strategy.<id>]` table except `enabled` (AC-87; the run record
/// stores it per AC-56b): ONE line of
/// inline TOML with keys sorted (`toml::Table` is a sorted map), e.g. `{ a = 1, b = { c = "x" } }`.
/// Strings are basic strings with every control character and every hidden character of
/// `bazaar_core::text_guard::is_hidden` (bidi, U+2028/U+2029, ...) escaped (`\n`; U+202E as a `\u` escape), never
/// the raw multi-line form `toml` would pick, so the text holds no control character and two
/// tables that differ only in a line break never share a text. It is the run record's
/// `params_text` and exactly what [`params_hash`] hashes.
///
/// # Errors
/// `Parse` when a value cannot be rendered (never silently rendered as empty).
pub fn canonical_params_text(id: &str, table: &toml::Table) -> Result<String, ParamError> {
    let mut out = String::new();
    write_table(
        &mut out,
        table.iter().filter(|(k, _)| k.as_str() != "enabled"),
    )
    .map_err(|_| ParamError::Parse {
        id: id.to_owned(),
        reason: "a value cannot be rendered as TOML".to_owned(),
    })?;
    Ok(out)
}

fn write_table<'a>(
    out: &mut String,
    entries: impl Iterator<Item = (&'a String, &'a toml::Value)>,
) -> std::fmt::Result {
    let mut empty = true;
    for (key, value) in entries {
        out.push_str(if empty { "{ " } else { ", " });
        empty = false;
        let bare = !key.is_empty()
            && key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if bare {
            out.push_str(key);
        } else {
            write_string(out, key)?;
        }
        out.push_str(" = ");
        write_value(out, value)?;
    }
    out.push_str(if empty { "{}" } else { " }" });
    Ok(())
}

fn write_string(out: &mut String, s: &str) -> std::fmt::Result {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // SEC-318-1: bidi, separator and other hidden characters too, never written raw.
            c if c.is_control() || bazaar_core::text_guard::is_hidden(c) => {
                if u32::from(c) > 0xFFFF {
                    write!(out, "\\U{:08X}", u32::from(c))?;
                } else {
                    write!(out, "\\u{:04X}", u32::from(c))?;
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    Ok(())
}

fn write_value(out: &mut String, value: &toml::Value) -> std::fmt::Result {
    match value {
        toml::Value::String(s) => write_string(out, s),
        toml::Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_value(out, item)?;
            }
            out.push(']');
            Ok(())
        }
        toml::Value::Table(t) => write_table(out, t.iter()),
        // Numbers, booleans and datetimes: one token, no string content.
        other => write!(out, "{other}"),
    }
}

/// Provenance hash of a whole `[strategy.<id>]` table except `enabled`: params, regime cells and
/// penalty weight all change behaviour. Hex SHA-256 of [`canonical_params_text`] (one code path),
/// so a run record's `params_sha256` equals the live `Signal.params_hash`.
///
/// # Errors
/// As [`canonical_params_text`] (never silently hashed as empty).
pub fn params_hash(id: &str, table: &toml::Table) -> Result<String, ParamError> {
    let text = canonical_params_text(id, table)?;
    Ok(Sha256::digest(text.as_bytes())
        .iter()
        .fold(String::new(), |mut acc, b| {
            let _ = write!(acc, "{b:02x}");
            acc
        }))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(deny_unknown_fields)]
    pub(crate) struct Demo {
        n: usize,
    }
    impl Default for Demo {
        fn default() -> Self {
            Self { n: 20 }
        }
    }
    impl ParamSet for Demo {
        fn validate(&self, id: &str) -> Result<(), ParamError> {
            if (15..=30).contains(&self.n) {
                Ok(())
            } else {
                Err(invalid(id, "n", "must be 15..=30"))
            }
        }
    }

    fn tbl(s: &str) -> toml::Table {
        s.parse().unwrap()
    }

    const OK: &str = r#"
enabled = false
penalty_weight = 0.5
params = { n = 20 }
[regime_fit]
market_trends = ["up", "range"]
stock_cells = ["up:low", "up:normal", "up:high"]
weak_cells = ["up:high"]
"#;

    #[test]
    fn good_table_loads_and_builds_a_checked_regime_fit() {
        let c = StrategyConfig::from_table("d", &tbl(OK)).unwrap();
        assert!(!c.enabled);
        let fit = c.regime_fit("d").unwrap();
        assert_eq!(fit.weak_cells, vec![(Trend::Up, VolState::High)]);
        assert_eq!(fit.market_trends, vec![Trend::Up, Trend::Range]);
    }

    #[test]
    fn bad_tables_are_load_errors() {
        let e = |s: String| StrategyConfig::from_table("d", &tbl(&s)).unwrap_err();
        assert!(matches!(
            e(format!("{OK}\nextra = 1")),
            ParamError::Parse { .. }
        ));
        assert!(matches!(
            e(OK.replace("0.5", "1.5")),
            ParamError::Invalid {
                key: "penalty_weight",
                ..
            }
        ));
        assert!(matches!(
            e(OK.replace(
                "weak_cells = [\"up:high\"]",
                "weak_cells = [\"range:high\"]"
            )),
            ParamError::RegimeFit {
                source: RegimeFitError::WeakNotDeclared,
                ..
            }
        ));
        assert!(matches!(
            e(OK.replace("\"range\"", "\"mixed\"")),
            ParamError::Invalid {
                key: "regime_fit",
                ..
            }
        ));
        assert!(matches!(
            e(OK.replace("[\"up\", \"range\"]", "[\"up\", \"down\"]")),
            ParamError::Invalid {
                key: "regime_fit",
                ..
            }
        ));
        assert!(matches!(
            e(OK.replace("up:low", "uplow")),
            ParamError::Invalid {
                key: "regime_fit",
                ..
            }
        ));
    }

    #[test]
    fn params_reject_unknown_keys_and_out_of_range_values() {
        assert_eq!(
            parse_params::<Demo>("d", &tbl("n = 25")).unwrap(),
            Demo { n: 25 }
        );
        assert!(matches!(
            parse_params::<Demo>("d", &tbl("n = 25\nz = 1")),
            Err(ParamError::Parse { .. })
        ));
        assert!(matches!(
            parse_params::<Demo>("d", &tbl("n = 5")),
            Err(ParamError::Invalid { key: "n", .. })
        ));
    }

    #[test]
    fn params_hash_is_stable_and_changes_with_values() {
        assert_eq!(
            params_hash("d", &tbl("a = 1\nb = 2")).unwrap(),
            params_hash("d", &tbl("b = 2\na = 1")).unwrap()
        );
        assert_ne!(
            params_hash("d", &tbl("a = 1")).unwrap(),
            params_hash("d", &tbl("a = 2")).unwrap()
        );
        // Regime cells and penalty are in the hash; `enabled` is not.
        let h = |t: &str| params_hash("d", &tbl(t)).unwrap();
        assert_ne!(h("penalty_weight = 0.5"), h("penalty_weight = 0.4"));
        assert_eq!(h("enabled = true\nx = 1"), h("enabled = false\nx = 1"));
        assert_eq!(h("a = 1").len(), 64);
    }

    #[test]
    fn canonical_params_text_is_one_sorted_inline_table() {
        let t = tbl(concat!(
            "enabled = true\nz = 1.5\na = [1, 2]\n\"odd key\" = \"q\\\"\\\\\\u0007\"\n",
            "[cells]\nb = { c = \"x\\ny\" }\n"
        ));
        assert_eq!(
            canonical_params_text("d", &t).unwrap(),
            r#"{ a = [1, 2], cells = { b = { c = "x\ny" } }, "odd key" = "q\"\\\u0007", z = 1.5 }"#
        );
        assert_eq!(
            canonical_params_text("d", &tbl("enabled = true")).unwrap(),
            "{}"
        );
        let text = canonical_params_text("d", &t).unwrap();
        let hex = Sha256::digest(text.as_bytes())
            .iter()
            .fold(String::new(), |mut acc, b| {
                let _ = write!(acc, "{b:02x}");
                acc
            });
        assert_eq!(params_hash("d", &t).unwrap(), hex);
    }

    #[test]
    fn shipped_config_has_three_disabled_valid_tables() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
        let cfg: bazaar_core::config::StrategiesConfig = bazaar_core::config::load(&dir).unwrap();
        let ids = ["donchian_breakout", "trend_pullback", "bollinger_reversion"];
        assert_eq!(cfg.strategy.keys().count(), ids.len());
        for id in ids {
            let c = StrategyConfig::from_table(id, &cfg.strategy[id]).unwrap();
            assert!(!c.enabled, "{id} must ship disabled");
        }
    }
}
