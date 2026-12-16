//! `RegimeParams`: the `[regime]` table of `config/strategies.toml` (spec section 4).
//! Every value is an UNVERIFIED convention that lives only in the config file: there is no `Default`.

use bazaar_core::config::{REGIME_HISTORY_BARS_KEY, RegimeWarmUp, StrategiesConfig};
use serde::Deserialize;

/// Where market volatility comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarketVolSource {
    /// India VIX percentile when present, else index ATR%.
    VixIfAvailable,
    /// Always index ATR%.
    IndexAtr,
}

/// Why `[regime]` could not be used.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ParamsError {
    #[error("[regime] is missing from strategies.toml")]
    Missing,
    #[error("[regime] does not parse: {0}")]
    Parse(String),
    #[error("[regime].{key}: {reason}")]
    Invalid {
        key: &'static str,
        reason: &'static str,
    },
}

/// The `[regime]` key naming the market index whose daily bars give the market regime.
pub const MARKET_INDEX_KEY: &str = "market_index";

/// Classifier definitions. Not fitted parameters: never tune on strategy P&L.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegimeParams {
    pub ema_mid: usize,
    pub ema_slow: usize,
    pub adx_period: usize,
    /// ATR period for the volatility percentile (separate from `adx_period`).
    pub atr_period: usize,
    pub adx_trend_enter: f64,
    pub adx_trend_stay: f64,
    pub adx_range_max: f64,
    pub slope_bars: usize,
    pub slope_flat_max_pct: f64,
    pub confirm_bars: usize,
    pub vol_lookback_bars: usize,
    pub vol_low_pct: f64,
    pub vol_high_pct: f64,
    pub breadth_breakdown_max_pct: f64,
    pub market_vol_source: MarketVolSource,
}

fn bad(key: &'static str, reason: &'static str) -> ParamsError {
    ParamsError::Invalid { key, reason }
}

fn pct(v: f64) -> bool {
    v.is_finite() && v > 0.0 && v < 100.0
}

impl RegimeParams {
    /// Parse and validate the `[regime]` table of a loaded `strategies.toml`. Its
    /// [`MARKET_INDEX_KEY`] names a data series, not a classifier definition: it is skipped here
    /// and read (and checked) by the caller that loads the index bars.
    pub fn from_config(cfg: &StrategiesConfig) -> Result<Self, ParamsError> {
        let mut table = cfg.regime.clone().ok_or(ParamsError::Missing)?;
        table.remove(MARKET_INDEX_KEY);
        table.remove(REGIME_HISTORY_BARS_KEY); // a data read, checked at config load
        let p: Self = table
            .try_into()
            .map_err(|e: toml::de::Error| ParamsError::Parse(e.message().to_owned()))?;
        p.validate()?;
        Ok(p)
    }

    /// Sanity bounds (wider than the spec's stability-sweep ranges, which are for checks, not limits).
    pub fn validate(&self) -> Result<(), ParamsError> {
        if !(2..=400).contains(&self.ema_mid) {
            return Err(bad("ema_mid", "must be 2..=400"));
        }
        if !(2..=400).contains(&self.ema_slow) || self.ema_slow <= self.ema_mid {
            return Err(bad("ema_slow", "must be 2..=400 and above ema_mid"));
        }
        if !(2..=100).contains(&self.adx_period) {
            return Err(bad("adx_period", "must be 2..=100"));
        }
        if !(2..=100).contains(&self.atr_period) {
            return Err(bad("atr_period", "must be 2..=100"));
        }
        if !pct(self.adx_trend_enter) || !pct(self.adx_trend_stay) || !pct(self.adx_range_max) {
            return Err(bad("adx_*", "must be between 0 and 100 exclusive"));
        }
        if self.adx_trend_stay > self.adx_trend_enter {
            return Err(bad("adx_trend_stay", "must not exceed adx_trend_enter"));
        }
        // Keeps Range_raw (ADX < range_max) and a held trend (ADX >= stay) from overlapping.
        if self.adx_range_max > self.adx_trend_stay {
            return Err(bad("adx_range_max", "must not exceed adx_trend_stay"));
        }
        if !(1..=100).contains(&self.slope_bars) {
            return Err(bad("slope_bars", "must be 1..=100"));
        }
        if !(self.slope_flat_max_pct.is_finite()
            && self.slope_flat_max_pct > 0.0
            && self.slope_flat_max_pct <= 20.0)
        {
            return Err(bad("slope_flat_max_pct", "must be in (0, 20]"));
        }
        if !(1..=20).contains(&self.confirm_bars) {
            return Err(bad("confirm_bars", "must be 1..=20"));
        }
        if !(20..=1000).contains(&self.vol_lookback_bars) {
            return Err(bad("vol_lookback_bars", "must be 20..=1000"));
        }
        if !pct(self.vol_low_pct)
            || !pct(self.vol_high_pct)
            || self.vol_low_pct >= self.vol_high_pct
        {
            return Err(bad(
                "vol_low_pct",
                "need 0 < vol_low_pct < vol_high_pct < 100",
            ));
        }
        if !pct(self.breadth_breakdown_max_pct) {
            return Err(bad(
                "breadth_breakdown_max_pct",
                "must be between 0 and 100 exclusive",
            ));
        }
        Ok(())
    }

    /// Bars needed before any label. The indicators warm up side by side over the same bars, so
    /// the need is a max, not a sum: EMA slow (`ema_slow`), ADX (`2 * adx_period`), the EMA-mid
    /// slope (`ema_mid + slope_bars`) and a full ATR% percentile window
    /// (`atr_period + vol_lookback_bars`: the first ATR needs `atr_period + 1` bars, then
    /// `vol_lookback_bars - 1` more); then `confirm_bars - 1` more closes to confirm.
    /// 266 at the shipped config; a classification is possible at exactly this many bars.
    /// One formula, core's [`RegimeWarmUp::bars`], which also checks `history_bars` at load.
    pub fn min_history_bars(&self) -> usize {
        RegimeWarmUp {
            ema_mid: self.ema_mid,
            ema_slow: self.ema_slow,
            adx_period: self.adx_period,
            atr_period: self.atr_period,
            slope_bars: self.slope_bars,
            confirm_bars: self.confirm_bars,
            vol_lookback_bars: self.vol_lookback_bars,
        }
        .bars()
    }
}

/// Params from the shipped `config/strategies.toml` (the only source of values), for tests.
#[cfg(test)]
pub(crate) fn shipped_params() -> RegimeParams {
    use bazaar_core::config::load;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
    let c: StrategiesConfig = load(&dir).expect("strategies.toml loads");
    RegimeParams::from_config(&c).expect("params")
}

#[cfg(test)]
mod tests {
    use super::*;
    use bazaar_core::config::{load, parse_str};
    use std::path::Path;

    fn cfg(body: &str) -> StrategiesConfig {
        let t = format!("schema_version = 1\nsource = \"x\"\nverified_on = \"2026-11-20\"\n{body}");
        parse_str(&t).expect("fixture parses")
    }

    fn real_regime_text() -> String {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/strategies.toml");
        let text = std::fs::read_to_string(p).expect("config readable");
        let start = text.find("\n[regime]\n").expect("has [regime]") + 1;
        text[start..].to_owned()
    }

    fn shipped() -> RegimeParams {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
        let c: StrategiesConfig = load(&dir).expect("strategies.toml loads");
        RegimeParams::from_config(&c).expect("params")
    }

    #[test]
    fn real_config_loads_with_expected_provenance() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
        let c: StrategiesConfig = load(&dir).expect("strategies.toml loads");
        assert!(!c.placeholder);
        assert_eq!(
            c.verified_on.map(|d| d.to_string()).as_deref(),
            Some("2026-11-20")
        );
        assert!(
            c.source
                .starts_with("owner decision 2026-11-20: UNVERIFIED")
        );
        let p = RegimeParams::from_config(&c).expect("params");
        assert_eq!(p.ema_slow, 200);
        assert_eq!(p.atr_period, 14);
        assert_eq!(p.min_history_bars(), 266);
    }

    #[test]
    fn missing_table_is_an_error() {
        assert_eq!(
            RegimeParams::from_config(&cfg("")),
            Err(ParamsError::Missing)
        );
    }

    #[test]
    fn unknown_and_missing_keys_are_errors() {
        let extra = real_regime_text().replacen("[regime]\n", "[regime]\nfoo = 1\n", 1);
        assert!(matches!(
            RegimeParams::from_config(&cfg(&extra)),
            Err(ParamsError::Parse(_))
        ));
        // a missing period is still a parse error here when the load check is bypassed
        let raw: StrategiesConfig =
            toml::from_str("schema_version = 1\nsource = \"x\"\n[regime]\nema_mid = 50\n").unwrap();
        assert!(matches!(
            RegimeParams::from_config(&raw),
            Err(ParamsError::Parse(_))
        ));
        // and refused at config load since CR-379-2, naming the first missing one
        let t = "schema_version = 1\nsource = \"x\"\nverified_on = \"2026-11-20\"\n[regime]\nema_mid = 50\nhistory_bars = 1\n";
        let e = parse_str::<StrategiesConfig>(t).unwrap_err().to_string();
        assert!(e.contains("regime.ema_slow"), "{e}");
    }

    #[test]
    fn market_index_is_skipped_not_a_classifier_key() {
        // The shipped key, and any value in its place: skipped either way.
        let text = real_regime_text();
        let any = text.replacen("market_index = \"NIFTY 50\"\n", "market_index = 5\n", 1);
        assert_ne!(any, text, "the shipped [regime] has market_index");
        for body in [&text, &any] {
            assert_eq!(RegimeParams::from_config(&cfg(body)), Ok(shipped()));
        }
    }

    fn with(key: &str, val: &str) -> Result<RegimeParams, ParamsError> {
        let body: Vec<String> = real_regime_text()
            .lines()
            .map(|l| {
                if l.starts_with(&format!("{key} ")) {
                    format!("{key} = {val}")
                } else {
                    l.to_owned()
                }
            })
            .collect();
        RegimeParams::from_config(&cfg(&body.join("\n")))
    }

    #[test]
    fn out_of_range_values_are_errors() {
        for (k, v) in [
            ("ema_mid", "1"),
            ("ema_slow", "40"),
            ("adx_period", "0"),
            ("adx_trend_enter", "150.0"),
            ("adx_trend_stay", "30.0"),
            ("adx_range_max", "26.0"),
            ("adx_range_max", "21.0"),
            ("atr_period", "1"),
            ("slope_bars", "0"),
            ("slope_flat_max_pct", "-1.0"),
            ("confirm_bars", "0"),
            ("vol_lookback_bars", "5"),
            ("vol_low_pct", "80.0"),
            ("vol_high_pct", "100.0"),
            ("breadth_breakdown_max_pct", "0.0"),
            ("market_vol_source", "\"guess\""),
        ] {
            assert!(with(k, v).is_err(), "{k}={v} should be refused");
        }
        assert_eq!(with("confirm_bars", "4").unwrap().confirm_bars, 4);
        assert_eq!(
            with("market_vol_source", "\"index_atr\"")
                .unwrap()
                .market_vol_source,
            MarketVolSource::IndexAtr
        );
    }

    #[test]
    fn min_history_is_a_max_not_a_sum() {
        let p = shipped();
        // 14 + 250 = 264 (ATR% window) beats 200 (EMA), 28 (ADX), 60 (slope); plus 2 confirm closes.
        assert_eq!(p.min_history_bars(), 264 + 2);
        let q = RegimeParams { ema_slow: 300, ..p };
        assert_eq!(q.min_history_bars(), 300 + 2);
    }

    #[test]
    fn nan_is_refused() {
        let p = RegimeParams {
            adx_trend_enter: f64::NAN,
            ..shipped()
        };
        assert!(p.validate().is_err());
    }
}
