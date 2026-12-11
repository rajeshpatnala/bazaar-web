//! `[lab]` and `[lab.grid.<strategy_id>]`: the strategy lab's parameter grids (research only).
//!
//! Values are decimal strings, kept as `Decimal`; each one is checked against the strategy's own
//! ranges (`StrategyFactory::check_param`), so the ranges live once, in the strategy. Which keys
//! may be in a grid is the plan's policy D6 (owner, market-strategist 2026-12-12), not a number.

use std::collections::BTreeMap;
use std::str::FromStr;

use bazaar_strategies::registry::factories;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde::Deserialize;

use super::{BacktestConfigError, invalid, require_source};

/// Policy D6: the only keys a grid may vary, per strategy (`atr_period`, `entry_zone_atr_frac`
/// and `min_rr` never; every other key stays at `strategies.toml`).
const GRID_KEYS: [(&str, [&str; 2]); 3] = [
    ("donchian_breakout", ["entry_n", "stop_atr_mult"]),
    ("trend_pullback", ["ema_pullback", "target_r"]),
    ("bollinger_reversion", ["bb_k", "max_hold_bars"]),
];
/// Values per key: one (fixed) to three (D6 is 3 x 3).
const MAX_VALUES_PER_KEY: usize = 3;

/// `[lab]`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LabConfig {
    pub source: String,
    pub verified_on: NaiveDate,
    /// Policy D2: the product of a strategy's value counts may not exceed this.
    pub max_sets_per_strategy: u32,
    grid: BTreeMap<String, LabGrid>,
}

/// One `[lab.grid.<strategy_id>]` table.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawGrid")]
pub struct LabGrid {
    pub source: String,
    pub verified_on: NaiveDate,
    values: BTreeMap<String, Vec<Decimal>>,
}

#[derive(Deserialize)]
struct RawGrid {
    source: String,
    verified_on: NaiveDate,
    #[serde(flatten)]
    values: BTreeMap<String, Vec<String>>,
}

impl TryFrom<RawGrid> for LabGrid {
    type Error = String;

    fn try_from(raw: RawGrid) -> Result<Self, String> {
        let mut values = BTreeMap::new();
        for (key, list) in raw.values {
            let parsed = list
                .iter()
                .map(|s| Decimal::from_str(s).map_err(|_| format!("{key}: {s:?} is not a decimal")))
                .collect::<Result<Vec<_>, _>>()?;
            values.insert(key, parsed);
        }
        Ok(Self {
            source: raw.source,
            verified_on: raw.verified_on,
            values,
        })
    }
}

impl LabConfig {
    /// The grid of `strategy_id`, if the file has one.
    #[must_use]
    pub fn grid(&self, strategy_id: &str) -> Option<&LabGrid> {
        self.grid.get(strategy_id)
    }

    /// Every table well formed, every catalogue strategy has a grid and nothing else does; any
    /// bad table refuses the whole file.
    pub(super) fn validate(&self) -> Result<(), BacktestConfigError> {
        require_source("lab.source", &self.source)?;
        if self.max_sets_per_strategy == 0 {
            return Err(invalid("lab.max_sets_per_strategy", "must be at least 1"));
        }
        for id in self.grid.keys() {
            if !GRID_KEYS.iter().any(|(k, _)| k == id) {
                return Err(invalid(&format!("lab.{id}"), "not a catalogue strategy"));
            }
        }
        for (id, keys) in GRID_KEYS {
            let g = self
                .grid
                .get(id)
                .ok_or_else(|| invalid(&format!("lab.{id}"), "grid table missing"))?;
            g.validate(id, &keys, self.max_sets_per_strategy)?;
        }
        Ok(())
    }
}

impl LabGrid {
    /// The values of `key`, in file order.
    #[must_use]
    pub fn values(&self, key: &str) -> Option<&[Decimal]> {
        self.values.get(key).map(Vec::as_slice)
    }

    fn validate(&self, id: &str, keys: &[&str], cap: u32) -> Result<(), BacktestConfigError> {
        require_source(&format!("lab.{id}.source"), &self.source)?;
        let factory = factories()
            .into_iter()
            .find(|f| f.id() == id)
            .ok_or_else(|| invalid(&format!("lab.{id}"), "no strategy builds this id"))?;
        let mut sets: u64 = 1;
        for (key, list) in &self.values {
            let at = format!("lab.{id}.{key}");
            if !keys.contains(&key.as_str()) {
                return Err(invalid(&at, "not a grid key (policy D6)"));
            }
            if list.is_empty() || list.len() > MAX_VALUES_PER_KEY {
                return Err(invalid(&at, "needs 1 to 3 values"));
            }
            for (i, v) in list.iter().enumerate() {
                if list[..i].contains(v) {
                    return Err(invalid(&at, "repeated value"));
                }
                check_value(factory, key, *v).map_err(|reason| invalid(&at, &reason))?;
            }
            sets = sets.saturating_mul(list.len() as u64);
        }
        if sets > u64::from(cap) {
            return Err(invalid(
                &format!("lab.{id}"),
                "more parameter sets than lab.max_sets_per_strategy",
            ));
        }
        Ok(())
    }
}

/// Check `v` against the strategy's range. The params are `f64`/integers, so a value is converted
/// here, at this one boundary. A value whose float is not written the same (more digits than a
/// float holds) is also checked at the next float on its side, so rounding can never pull an
/// out-of-range value inside (fail closed).
fn check_value(
    factory: &dyn bazaar_strategies::StrategyFactory,
    key: &str,
    v: Decimal,
) -> Result<(), String> {
    let check = |t: toml::Value| factory.check_param(key, t).map_err(|e| e.to_string());
    if v.fract().is_zero() {
        let n = v.to_i64().ok_or_else(|| "out of range".to_owned())?;
        return check(toml::Value::Integer(n));
    }
    let f = v.to_f64().ok_or_else(|| "out of range".to_owned())?;
    check(toml::Value::Float(f))?;
    // `f64` Display is the shortest text that reads back as `f`.
    match Decimal::from_str(&f.to_string()).map(|back| v.cmp(&back)) {
        Ok(std::cmp::Ordering::Equal) => Ok(()),
        Ok(std::cmp::Ordering::Greater) => check(toml::Value::Float(f.next_up())),
        Ok(std::cmp::Ordering::Less) => check(toml::Value::Float(f.next_down())),
        Err(_) => Err("not representable".to_owned()),
    }
}
