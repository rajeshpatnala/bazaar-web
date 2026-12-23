//! The stress pass of a walk-forward (AC-118): every fold's out-of-sample window re-run with the
//! base pass's chosen set at the config's `fills.stress_slippage_multiplier`, never re-selected
//! and never at a multiplier a caller picks. Its figure is the pooled expectancy in R of the
//! stress trades, the input `verdict::build_verdict` fails without.

use bazaar_core::candle::Candle;
use bazaar_risk::config::GateConfig;
use chrono::DateTime;
use chrono_tz::{Asia::Kolkata, Tz};
use rust_decimal::Decimal;

use super::{
    Fold, GatedRun, WalkForwardResult, WfParams, Window, checked_range, gated,
    measurement_evidence, run_cost_basis, split, window, window_env,
};
use crate::config::BacktestConfig;
use crate::gate_policy::EventsFor;
use crate::metrics::Metrics;
use crate::types::{BacktestError, Trade};

/// Re-runs the OOS window of every fold of `base` that ran one, in fold order, with that fold's
/// chosen set, its gate env built here from the fold's IS metrics (as the base pass did), and
/// pools the stress trades. `None` when no stress trade carries an R multiple. The caller must
/// pass the base it just computed from these bars (its `chosen` sets and IS metrics are trusted,
/// SEC-422-1); the 16b2 seal binds the draft, the base and the stress figure. The stress legs'
/// charges range and approximate flag are only checked here, not returned: the caller records
/// that provenance itself (as `Assembly::walk_forward` does, RISK-422-3).
///
/// # Errors
/// `Invalid` when `base` is not of these bars under `cfg` (fold count, or its pooled OOS trades
/// are not, fold by fold, entered inside that fold's OOS window); as
/// `walk_forward_gated` for each run (not gated, charges mismatch); `SlippageMultiplierMismatch`
/// naming the OOS window for a run not stamped at the config multiplier; any error of `run`.
/// Nothing runs after an error.
#[expect(
    clippy::too_many_arguments,
    reason = "the gated runner's inputs plus the base result it re-runs"
)]
pub fn stress_pass_gated(
    cfg: &BacktestConfig,
    gate: &GateConfig,
    bars: &[Candle],
    p: &WfParams<'_>,
    sector: &str,
    events: EventsFor<'_>,
    base: &WalkForwardResult,
    run: &mut GatedRun<'_>,
) -> Result<Option<Decimal>, BacktestError> {
    let folds = split(bars, cfg)?;
    let warm = usize::try_from(cfg.walk_forward.warmup_bars).unwrap_or(usize::MAX);
    base_is_of_these_bars(bars, &folds, base)?;
    let (basis, instr) = (run_cost_basis(&p.cost), p.instrument_basis.into());
    let expected = (Window::OutOfSample, cfg.stress_multiplier());
    let mut trades: Vec<Trade> = Vec::new();
    for (fold, res) in folds.iter().zip(&base.folds) {
        if res.oos.is_none() {
            continue;
        }
        let b = window(bars, &fold.oos, warm)?;
        let ev = Some(measurement_evidence(&res.is, basis, instr));
        let env = window_env(
            Window::OutOfSample,
            ev,
            basis,
            instr,
            sector.to_owned(),
            events,
        )?
        .under(gate);
        let id = env.identity();
        let out = run(Window::OutOfSample, res.chosen, &b, env)?;
        let out = gated(id, p.capital, expected, &b, out)?;
        checked_range(&p.cost, &out)?;
        trades.extend(out.trades);
    }
    Ok(Metrics::from_trades(&trades, p.capital, &[])?.expectancy_r)
}

/// `base` came from these bars: one result per fold, and every fold that ran OOS holds exactly
/// its own count of the pooled trades, in fold order, each entered inside that fold's OOS window.
fn base_is_of_these_bars(
    bars: &[Candle],
    folds: &[Fold],
    base: &WalkForwardResult,
) -> Result<(), BacktestError> {
    let bad = || BacktestError::Invalid("stress pass: base result is not of these bars".into());
    if folds.len() != base.folds.len() {
        return Err(bad());
    }
    let day = |t: DateTime<Tz>| t.with_timezone(&Kolkata).date_naive();
    let mut rest = base.oos_trades.iter();
    for (fold, res) in folds.iter().zip(&base.folds) {
        let Some(m) = &res.oos else { continue };
        // The OOS bars only: a trade entered in the warm-up bars is not of this window.
        let b = bars.get(fold.oos.clone()).ok_or_else(bad)?;
        let (Some(first), Some(last)) = (b.first(), b.last()) else {
            return Err(bad());
        };
        // Compared by IST day: right for daily bars only. With intraday bars (F17) compare
        // `bar_time` with the first and last OOS bar times instead (RISK-425-4).
        let span = day(first.close_time())..=day(last.close_time());
        for _ in 0..m.trades {
            let t = rest.next().ok_or_else(bad)?;
            if !span.contains(&day(t.entry.bar_time)) {
                return Err(bad());
            }
        }
    }
    rest.next().map_or(Ok(()), |_| Err(bad()))
}
