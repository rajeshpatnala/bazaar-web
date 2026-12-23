//! The stored backtest run: a validated, immutable record with full provenance (F9E, BZ-104).
//!
//! A [`BacktestRunRecord`] can only be built through [`BacktestRunRecord::new`], which refuses
//! a record with a missing or inconsistent field, naming the field. There are no setters and no
//! `Default`, so a verdict or cost basis cannot be changed to an unchecked value afterwards.
//! Money and ratios are `Decimal`; `created_at` comes from the caller's [`Clock`] (IST).
//!
//! The SHA-256 of the params text is supplied by the caller (core has no hash dependency); the
//! record checks its shape (64 lowercase hex), not that it matches the text.

use std::future::Future;

use chrono::{DateTime, NaiveDate};
use chrono_tz::Tz;
use rust_decimal::Decimal;
use thiserror::Error;

use crate::clock::Clock;
use crate::evidence::UniverseBasis;
use crate::ports::RepoError;

/// Longest canonical params text accepted (bytes).
pub const MAX_PARAMS_TEXT_LEN: usize = 4096;
/// Most fold rows in one run.
pub const MAX_FOLDS: usize = 64;
/// Longest strategy id, universe, verdict basis or reason text (bytes).
pub const MAX_LABEL_LEN: usize = 256;
/// Most reasons on a `Fail` verdict.
pub const MAX_REASONS: usize = 32;
/// Most stocks in one run's universe (the store reuses this bound when it reads a row back).
pub const MAX_UNIVERSE_MEMBERS: usize = 600;
/// Most distinct universes `assessed_universes` lists; one more is an error, never a cut list.
pub const MAX_UNIVERSES_LISTED: usize = 64;

/// Where the stock list came from. An ad-hoc list can never be assessed as a pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UniverseSource {
    /// A named list from config; the record's `universe` label equals the name.
    ConfigNamed {
        /// The list's name (checked text).
        name: String,
    },
    /// A list typed on the command line.
    AdHoc,
}

/// One member's out-of-sample row; a member with no trades has a zero row, never a missing one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstrumentRow {
    /// Instrument token.
    pub token: u64,
    /// Trades of this stock.
    pub trades: u32,
    /// Net P&L after charges, rupees.
    pub net_after_charges: Decimal,
    /// Sum of R over this stock's trades that have an R figure.
    pub sum_r: Decimal,
}

/// The worst single-stock drawdown of a plain run (never a sum across stocks).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorstDrawdown {
    /// The stock it belongs to (a member).
    pub token: u64,
    /// Largest peak-to-trough fall, rupees.
    pub max_drawdown: Decimal,
    /// The same fall as a fraction of the peak.
    pub max_drawdown_pct: Decimal,
}

/// Plain run or walk-forward run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunKind {
    /// One pass over the range; never assessed.
    Plain,
    /// Rolling in-sample/out-of-sample folds.
    WalkForward,
}

/// Bar size of the run. Backtests are daily-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunInterval {
    /// One bar per trading day.
    Day,
}

/// Which charge rates priced the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostBasis {
    /// Every leg used the rate set dated for its trade date.
    Dated,
    /// Some leg used today's rates for an earlier date.
    Approximate,
}

/// Which lot and tick values sized the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstrumentBasis {
    /// The snapshot as of each bar's date.
    AsOf,
    /// A different snapshot stood in for some date.
    Approximate,
}

/// The charges rate range used, stated explicitly (never an `Option`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargesRange {
    /// Rate sets dated `from..=to` were used.
    Range {
        /// First rate-set date used.
        from: NaiveDate,
        /// Last rate-set date used.
        to: NaiveDate,
    },
    /// The run levied no charges (no trades).
    NoneLevied,
}

/// The named verdict of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Not judged (plain runs).
    NotAssessed,
    /// Every check held; `basis` says on which charge rates (must equal the record's cost basis).
    Pass {
        /// What the pass rests on; `Approximate` reads "approximate charges, paper only".
        basis: CostBasis,
    },
    /// At least one check failed; each reason names actual and required.
    Fail {
        /// Non-empty list of failed checks.
        reasons: Vec<String>,
    },
}

/// One out-of-sample fold's result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoldRow {
    /// Fold number in run order.
    pub index: u32,
    /// First out-of-sample date.
    pub oos_from: NaiveDate,
    /// Last out-of-sample date.
    pub oos_to: NaiveDate,
    /// Trades in the fold.
    pub trades: u32,
    /// Net P&L before charges.
    pub net_before_charges: Decimal,
    /// Net P&L after charges.
    pub net_after_charges: Decimal,
}

/// Pooled out-of-sample figures, before and after charges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pooled {
    /// Pooled trades.
    pub trades: u32,
    /// Net P&L before charges.
    pub net_before_charges: Decimal,
    /// Net P&L after charges.
    pub net_after_charges: Decimal,
    /// Profit factor after charges, if defined.
    pub profit_factor: Option<Decimal>,
    /// Expectancy in R after charges, if defined.
    pub expectancy_r: Option<Decimal>,
    /// Distinct dates on which a pooled trade was entered (at most `trades`; 0 only with no trades).
    pub distinct_entry_dates: u32,
    /// Signals not traded, summed over the run's legs.
    pub skipped: u32,
    /// Of `skipped`: refused because one lot is worth more than the G16 per-order cap.
    pub order_cap_skips: u32,
    /// Plain run only: the worst single-stock drawdown; none when no trades or walk-forward.
    pub worst_drawdown: Option<WorstDrawdown>,
}

/// Everything `BacktestRunRecord::new` checks. No `Default`: every field is stated.
#[derive(Debug, Clone)]
pub struct BacktestRunInput {
    /// Strategy id.
    pub strategy_id: String,
    /// Strategy version.
    pub strategy_version: u32,
    /// Canonical params text.
    pub params_text: String,
    /// SHA-256 of the params text (64 lowercase hex). Only the run assembler makes this
    /// hash; the record checks its shape, not that it matches `params_text`.
    pub params_sha256: String,
    /// Plain or walk-forward.
    pub kind: RunKind,
    /// Bar size.
    pub interval: RunInterval,
    /// First data date.
    pub data_from: NaiveDate,
    /// Last data date.
    pub data_to: NaiveDate,
    /// Universe label.
    pub universe: String,
    /// Where the stock list came from.
    pub universe_source: UniverseSource,
    /// Member instrument tokens: ascending, distinct, `1..=MAX_UNIVERSE_MEMBERS`.
    pub universe_members: Vec<u64>,
    /// SHA-256 of the canonical member text (64 lowercase hex).
    pub universe_sha256: String,
    /// Today's members or the members on each date.
    pub universe_basis: UniverseBasis,
    /// One out-of-sample row per member, in member order.
    pub instrument_rows: Vec<InstrumentRow>,
    /// Charge-rate basis.
    pub cost_basis: CostBasis,
    /// Lot/tick basis. An `Approximate` basis is paper-only in G01 (rule enforced in 17a/17b).
    pub instrument_basis: InstrumentBasis,
    /// SHA-256 of `charges.toml`.
    pub charges_config_sha256: String,
    /// SHA-256 of `backtest.toml`.
    pub backtest_config_sha256: String,
    /// Charges range used, or none levied.
    pub charges: ChargesRange,
    /// Distinct parameter sets tried.
    pub trials: u32,
    /// Fold rows (walk-forward only).
    pub folds: Vec<FoldRow>,
    /// Pooled figures.
    pub pooled: Pooled,
    /// The verdict.
    pub verdict: Verdict,
}

/// A record was refused; `field` names the rule. The message never echoes the values.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("backtest run record refused: {field}: {reason}")]
pub struct RunRecordError {
    field: &'static str,
    reason: &'static str,
}

impl RunRecordError {
    const fn new(field: &'static str, reason: &'static str) -> Self {
        Self { field, reason }
    }

    /// The field (rule) that refused.
    #[must_use]
    pub const fn field(&self) -> &'static str {
        self.field
    }
}

/// Id of a stored run (assigned by the store; ordering is by id, never by time).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RunId(i64);

impl From<i64> for RunId {
    fn from(v: i64) -> Self {
        Self(v)
    }
}

impl RunId {
    /// The raw id.
    #[must_use]
    pub const fn get(self) -> i64 {
        self.0
    }
}

/// A validated, immutable run record.
#[derive(Debug, Clone)]
pub struct BacktestRunRecord {
    input: BacktestRunInput,
    created_at: DateTime<Tz>,
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn label(s: &str, field: &'static str) -> Result<(), RunRecordError> {
    if s.trim().is_empty() {
        return Err(RunRecordError::new(field, "missing"));
    }
    if s.len() > MAX_LABEL_LEN {
        return Err(RunRecordError::new(field, "too long"));
    }
    if s.chars().any(char::is_control) {
        return Err(RunRecordError::new(field, "control character"));
    }
    Ok(())
}

fn hash(s: &str, field: &'static str) -> Result<(), RunRecordError> {
    if s.is_empty() {
        return Err(RunRecordError::new(field, "missing"));
    }
    if !is_sha256(s) {
        return Err(RunRecordError::new(field, "not 64 lowercase hex"));
    }
    Ok(())
}

/// The universe, per-stock rows, skip counts and drawdown rules (AC-60, AC-61, AC-88).
fn check_universe(i: &BacktestRunInput) -> Result<(), RunRecordError> {
    let err = RunRecordError::new;
    if let UniverseSource::ConfigNamed { name } = &i.universe_source {
        label(name, "universe")?;
        if *name != i.universe {
            return Err(err("universe", "label differs from the list name"));
        }
    } else if matches!(i.verdict, Verdict::Pass { .. }) {
        return Err(err("universe_source", "an ad-hoc list cannot pass"));
    }
    let m = &i.universe_members;
    if m.is_empty() || m.len() > MAX_UNIVERSE_MEMBERS {
        return Err(err("universe_members", "empty or over the cap"));
    }
    if m.windows(2).any(|w| w[0] >= w[1]) {
        return Err(err("universe_members", "not ascending and distinct"));
    }
    hash(&i.universe_sha256, "universe_sha256")?;
    // Rows are exactly the members, in member order: none missing, extra or repeated.
    if i.instrument_rows
        .iter()
        .map(|r| r.token)
        .ne(m.iter().copied())
    {
        return Err(err("instrument_rows", "not one row per member"));
    }
    let p = &i.pooled;
    let trades: u64 = i.instrument_rows.iter().map(|r| u64::from(r.trades)).sum();
    let net = i
        .instrument_rows
        .iter()
        .try_fold(Decimal::ZERO, |a, r| a.checked_add(r.net_after_charges));
    if trades != u64::from(p.trades) || net != Some(p.net_after_charges) {
        return Err(err("instrument_rows", "do not sum to the pooled figures"));
    }
    if p.distinct_entry_dates > p.trades || (p.trades > 0 && p.distinct_entry_dates == 0) {
        return Err(err("distinct_entry_dates", "inconsistent with trades"));
    }
    if p.order_cap_skips > p.skipped {
        return Err(err("order_cap_skips", "above skipped"));
    }
    // A plain run with trades names its worst stock; any other run carries none (AC-88).
    let needs = i.kind == RunKind::Plain && p.trades > 0;
    match &p.worst_drawdown {
        None if needs => Err(err("worst_drawdown", "a plain run with trades needs one")),
        Some(w)
            if !(needs
                && m.contains(&w.token)
                && w.max_drawdown >= Decimal::ZERO
                && w.max_drawdown_pct >= Decimal::ZERO) =>
        {
            Err(err(
                "worst_drawdown",
                "not a member's drawdown of a plain run",
            ))
        }
        _ => Ok(()),
    }
}

impl BacktestRunRecord {
    /// Validate a plain-run `input` and stamp `created_at` from `clock` (IST). A walk-forward
    /// input is refused whatever its verdict: it is built only by [`Self::new_walk_forward`],
    /// whose one caller is the cli seal (it re-assesses the draft before calling).
    ///
    /// # Errors
    /// [`RunRecordError`] naming `kind` for a walk-forward input, else the first field that is
    /// missing or inconsistent.
    pub fn new(input: BacktestRunInput, clock: &dyn Clock) -> Result<Self, RunRecordError> {
        if input.kind != RunKind::Plain {
            return Err(RunRecordError::new(
                "kind",
                "walk-forward needs new_walk_forward",
            ));
        }
        Self::from_stored(input, clock.now_ist())
    }

    /// Validate a walk-forward `input` (every rule of [`Self::new`]) and stamp `created_at`
    /// from `clock` (IST). Only the cli seal calls this, after its own fresh assessment.
    ///
    /// # Errors
    /// [`RunRecordError`] naming `kind` for a plain input, else the first field that is missing
    /// or inconsistent.
    pub fn new_walk_forward(
        input: BacktestRunInput,
        clock: &dyn Clock,
    ) -> Result<Self, RunRecordError> {
        if input.kind != RunKind::WalkForward {
            return Err(RunRecordError::new("kind", "plain run needs new"));
        }
        Self::from_stored(input, clock.now_ist())
    }

    /// Rebuild a record a store read back: the same validation as [`Self::new`], with the stored
    /// `created_at` (IST) instead of a clock read. A row that fails validation is a corrupt row,
    /// never defaulted.
    ///
    /// # Errors
    /// [`RunRecordError`] naming the first field that is missing or inconsistent.
    pub fn from_stored(
        input: BacktestRunInput,
        created_at: DateTime<Tz>,
    ) -> Result<Self, RunRecordError> {
        label(&input.strategy_id, "strategy_id")?;
        if input.params_text.trim().is_empty() {
            return Err(RunRecordError::new("params_text", "missing"));
        }
        if input.params_text.chars().any(char::is_control) {
            return Err(RunRecordError::new("params_text", "control character"));
        }
        if input.params_text.len() > MAX_PARAMS_TEXT_LEN {
            return Err(RunRecordError::new("params_text", "over the length cap"));
        }
        hash(&input.params_sha256, "params_sha256")?;
        label(&input.universe, "universe")?;
        check_universe(&input)?;
        hash(&input.charges_config_sha256, "charges_config_sha256")?;
        hash(&input.backtest_config_sha256, "backtest_config_sha256")?;
        if input.data_from > input.data_to {
            return Err(RunRecordError::new("data_from", "after data_to"));
        }
        if matches!(input.charges, ChargesRange::Range { from, to } if from > to) {
            return Err(RunRecordError::new("charges", "range reversed"));
        }
        if input.trials == 0 {
            return Err(RunRecordError::new("trials", "zero"));
        }
        if input.folds.len() > MAX_FOLDS {
            return Err(RunRecordError::new("folds", "more than the cap"));
        }
        if input.kind == RunKind::Plain && !input.folds.is_empty() {
            return Err(RunRecordError::new("folds", "a plain run has no folds"));
        }
        if input.folds.windows(2).any(|w| w[0].index >= w[1].index) {
            return Err(RunRecordError::new(
                "folds",
                "indexes not strictly increasing",
            ));
        }
        if input.folds.windows(2).any(|w| w[0].oos_to >= w[1].oos_from) {
            return Err(RunRecordError::new("folds", "windows overlap"));
        }
        if input.kind == RunKind::Plain && input.verdict != Verdict::NotAssessed {
            return Err(RunRecordError::new(
                "verdict",
                "a plain run is never assessed",
            ));
        }
        if input.kind == RunKind::WalkForward && input.verdict == Verdict::NotAssessed {
            return Err(RunRecordError::new(
                "verdict",
                "a walk-forward run is always Pass or Fail",
            ));
        }
        for f in &input.folds {
            if f.oos_from > f.oos_to {
                return Err(RunRecordError::new("folds", "fold range reversed"));
            }
            if f.oos_from < input.data_from || f.oos_to > input.data_to {
                return Err(RunRecordError::new("folds", "fold outside the data range"));
            }
        }
        let fold_sum: u64 = input.folds.iter().map(|f| u64::from(f.trades)).sum();
        if input.kind == RunKind::WalkForward && fold_sum != u64::from(input.pooled.trades) {
            return Err(RunRecordError::new("pooled", "trades differ from fold sum"));
        }
        if input.charges == ChargesRange::NoneLevied && input.pooled.trades > 0 {
            return Err(RunRecordError::new("charges", "none levied, has trades"));
        }
        match &input.verdict {
            Verdict::NotAssessed => {}
            Verdict::Pass { basis } => {
                if *basis != input.cost_basis {
                    return Err(RunRecordError::new(
                        "verdict",
                        "pass basis differs from the cost basis",
                    ));
                }
                if input.folds.is_empty() {
                    return Err(RunRecordError::new("verdict", "pass needs folds"));
                }
                if input.pooled.net_after_charges <= Decimal::ZERO {
                    return Err(RunRecordError::new("verdict", "pass needs positive net"));
                }
            }
            Verdict::Fail { reasons } => {
                if reasons.is_empty() || reasons.len() > MAX_REASONS {
                    return Err(RunRecordError::new("verdict", "fail needs 1..=cap reasons"));
                }
                for r in reasons {
                    label(r, "verdict")?;
                }
            }
        }
        Ok(Self { input, created_at })
    }

    /// Strategy id.
    #[must_use]
    pub fn strategy_id(&self) -> &str {
        &self.input.strategy_id
    }
    /// Strategy version.
    #[must_use]
    pub const fn strategy_version(&self) -> u32 {
        self.input.strategy_version
    }
    /// Canonical params text.
    #[must_use]
    pub fn params_text(&self) -> &str {
        &self.input.params_text
    }
    /// SHA-256 of the params text.
    #[must_use]
    pub fn params_sha256(&self) -> &str {
        &self.input.params_sha256
    }
    /// Run kind.
    #[must_use]
    pub const fn kind(&self) -> RunKind {
        self.input.kind
    }
    /// Bar size.
    #[must_use]
    pub const fn interval(&self) -> RunInterval {
        self.input.interval
    }
    /// First data date.
    #[must_use]
    pub const fn data_from(&self) -> NaiveDate {
        self.input.data_from
    }
    /// Last data date.
    #[must_use]
    pub const fn data_to(&self) -> NaiveDate {
        self.input.data_to
    }
    /// Universe label.
    #[must_use]
    pub fn universe(&self) -> &str {
        &self.input.universe
    }
    /// Where the stock list came from.
    #[must_use]
    pub const fn universe_source(&self) -> &UniverseSource {
        &self.input.universe_source
    }
    /// Member tokens, ascending and distinct.
    #[must_use]
    pub fn universe_members(&self) -> &[u64] {
        &self.input.universe_members
    }
    /// SHA-256 of the canonical member text.
    #[must_use]
    pub fn universe_sha256(&self) -> &str {
        &self.input.universe_sha256
    }
    /// Today's members or point-in-time.
    #[must_use]
    pub const fn universe_basis(&self) -> UniverseBasis {
        self.input.universe_basis
    }
    /// One out-of-sample row per member.
    #[must_use]
    pub fn instrument_rows(&self) -> &[InstrumentRow] {
        &self.input.instrument_rows
    }
    /// Charge-rate basis.
    #[must_use]
    pub const fn cost_basis(&self) -> CostBasis {
        self.input.cost_basis
    }
    /// Lot/tick basis.
    #[must_use]
    pub const fn instrument_basis(&self) -> InstrumentBasis {
        self.input.instrument_basis
    }
    /// SHA-256 of `charges.toml`.
    #[must_use]
    pub fn charges_config_sha256(&self) -> &str {
        &self.input.charges_config_sha256
    }
    /// SHA-256 of `backtest.toml`.
    #[must_use]
    pub fn backtest_config_sha256(&self) -> &str {
        &self.input.backtest_config_sha256
    }
    /// Charges range used.
    #[must_use]
    pub const fn charges(&self) -> ChargesRange {
        self.input.charges
    }
    /// Distinct parameter sets tried.
    #[must_use]
    pub const fn trials(&self) -> u32 {
        self.input.trials
    }
    /// Fold rows.
    #[must_use]
    pub fn folds(&self) -> &[FoldRow] {
        &self.input.folds
    }
    /// Pooled figures.
    #[must_use]
    pub const fn pooled(&self) -> &Pooled {
        &self.input.pooled
    }
    /// The verdict.
    #[must_use]
    pub const fn verdict(&self) -> &Verdict {
        &self.input.verdict
    }
    /// When the record was made (IST, from the caller's clock).
    #[must_use]
    pub const fn created_at(&self) -> DateTime<Tz> {
        self.created_at
    }
}

/// Storage port for backtest runs.
///
/// **No row = no evidence.** Absence of a stored, assessed run for the strategy, version and
/// params hash means `Ok(None)`, never an invented or default record. There is no update,
/// delete or reorder method: runs are append-only.
pub trait BacktestRunRepo {
    /// Store the run, its folds and its verdict as one unit: all or nothing.
    fn insert_run(
        &self,
        record: &BacktestRunRecord,
    ) -> impl Future<Output = Result<RunId, RepoError>> + Send;

    /// The newest (by run id, never time) run for this strategy, version and params hash whose
    /// verdict is `Pass` or `Fail`; `NotAssessed` runs are never returned. No row = `None`.
    fn latest_assessed(
        &self,
        strategy_id: &str,
        strategy_version: u32,
        params_hash: &str,
    ) -> impl Future<Output = Result<Option<BacktestRunRecord>, RepoError>> + Send;

    /// The distinct `universe_sha256` of this strategy version's `Pass` or `Fail` runs, ordered
    /// by first run id: a changed stock list is visible. Over [`MAX_UNIVERSES_LISTED`] is
    /// `RepoError::TooLarge`, never a truncated list.
    fn assessed_universes(
        &self,
        strategy_id: &str,
        strategy_version: u32,
    ) -> impl Future<Output = Result<Vec<String>, RepoError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_has_no_f64_and_no_wall_clock_read() {
        let src = include_str!("backtest_run.rs");
        let prod = src.split("#[cfg(test)]").next().unwrap();
        for bad in [
            "f64",
            "f32",
            "SystemTime",
            "Utc::now",
            "Local::now",
            "Instant::now",
        ] {
            assert!(!prod.contains(bad), "production code mentions {bad}");
        }
    }

    #[test]
    fn sha_shape_is_lowercase_hex_64() {
        assert!(is_sha256(&"a".repeat(64)));
        assert!(!is_sha256(&"A".repeat(64)));
        assert!(!is_sha256(&"a".repeat(63)));
        assert!(!is_sha256(&format!("{}g", "a".repeat(63))));
    }
}
