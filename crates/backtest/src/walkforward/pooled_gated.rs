//! The gated pooled walk-forward: the runner, never the caller's closure, builds every window's
//! gate environment and verifies every run's recorded charges (mirrors `walk_forward_gated`).

use bazaar_risk::config::GateConfig;
use chrono::NaiveDate;

use super::pooled::{PooledInstrument, PooledWalkForwardResult, walk_forward_pooled};
use super::{
    NOT_GATED, WfParams, Window, WindowBars, checked_range, gated, merge_range, run_cost_basis,
    window_env,
};
use crate::config::BacktestConfig;
use crate::engine::RunOutput;
use crate::gate_policy::{EventsFor, GateEnv};
use crate::provenance::ChargesEvidence;
use crate::types::BacktestError;

/// Runs one member's window with the runner's gate env: `(index in the caller's member list,
/// window, index into the distinct sets, that member's window bars with warm-up, gate env)`.
pub type GatedPooledRun<'a> = dyn FnMut(usize, Window, usize, &WindowBars<'_>, GateEnv<'_>) -> Result<RunOutput, BacktestError>
    + 'a;

/// [`walk_forward_pooled`] with each gate environment built here from that member's sector (IS:
/// selection evidence; OOS: evidence from the pooled IS metrics of the chosen set), and every
/// run's charges checked against `p.cost`. The returned range covers rate sets any member's run
/// used (IS or OOS).
///
/// # Errors
/// As [`walk_forward_pooled`]; a charges mismatch is `PooledRun` naming member, fold and window.
/// A run the engine did not stamp under that member's window env refuses the whole walk-forward
/// as plain `Invalid("window run not gated")` (AC-115), not wrapped in `PooledRun`; so does a
/// run under a config other than `gate`, another spec, another capital or other bars.
pub fn walk_forward_pooled_gated(
    cfg: &BacktestConfig,
    gate: &GateConfig,
    members: &[PooledInstrument<'_>],
    p: &WfParams<'_>,
    events: EventsFor<'_>,
    run: &mut GatedPooledRun<'_>,
) -> Result<(PooledWalkForwardResult, ChargesEvidence), BacktestError> {
    let mut range: Option<(NaiveDate, NaiveDate)> = None;
    let mut ungated = false;
    let basis = run_cost_basis(&p.cost);
    let instr = p.instrument_basis.into();
    let result = walk_forward_pooled(cfg, members, p, &mut |m, w, c, bars, ev| {
        let sector = members
            .get(m)
            .ok_or_else(|| BacktestError::Invalid("member index out of range".into()))?
            .sector
            .to_owned();
        let env = window_env(w, ev, basis, instr, sector, events)?.under(gate);
        let id = env.identity();
        let out =
            gated(id, p.capital, bars, run(m, w, c, bars, env)?).inspect_err(|_| ungated = true)?;
        range = merge_range(range, checked_range(&p.cost, &out)?);
        Ok(out)
    });
    if ungated {
        return Err(BacktestError::Invalid(NOT_GATED.into()));
    }
    Ok((result?, ChargesEvidence::from_range(&p.cost, range)))
}
