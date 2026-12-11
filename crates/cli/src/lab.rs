//! Strategy lab (research only): one row per catalogue strategy, its figures worked from its own
//! out-of-sample trades, labelled against the unchanged F9 bar and ranked by policy D3. Nothing
//! here is stored, feeds the scanner or counts as evidence.

use std::cmp::Ordering;

use bazaar_backtest::BacktestConfig;
use bazaar_core::text_guard::is_hidden;
use rust_decimal::Decimal;

/// F9 policy section 3 labels. Only `Provisional` and `Trusted` meet the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabLabel {
    LowEvidence,
    Provisional,
    Trusted,
}

/// Why a row was refused: the first field that disagrees with the trades or holds a control char.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LabRowError {
    #[error("lab row: {field} disagrees with the row's trades or the bar")]
    Inconsistent { field: &'static str },
    #[error("lab row: {field} holds a control or hidden character")]
    ControlChar { field: &'static str },
}

/// Everything a row is built from; [`LabRow::new`] checks every figure against the trades.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabRowParts {
    pub strategy_id: String,
    pub params_text: String,
    /// Net Rs after charges of each OOS trade, in exit order.
    pub trade_nets: Vec<Decimal>,
    /// R multiple of each OOS trade, same order.
    pub trade_rs: Vec<Decimal>,
    pub capital: Decimal,
    pub trades: u32,
    pub net_after_charges: Decimal,
    /// `None` when no trade lost.
    pub profit_factor: Option<Decimal>,
    /// `None` when there is no trade.
    pub expectancy_r: Option<Decimal>,
    pub max_drawdown_rs: Decimal,
    pub max_drawdown_pct: Decimal,
    pub folds_profitable: u32,
    pub folds_non_thin: u32,
    pub folds_total: u32,
    pub oos_is_ratio: Decimal,
    pub regimes_covered: u32,
    pub label: LabLabel,
    pub trials: u32,
    pub warnings: Vec<String>,
}

/// One checked row. Built only through [`LabRow::new`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabRow {
    pub strategy_id: String,
    pub params_text: String,
    pub trade_nets: Vec<Decimal>,
    pub trade_rs: Vec<Decimal>,
    pub capital: Decimal,
    pub trades: u32,
    pub net_after_charges: Decimal,
    pub profit_factor: Option<Decimal>,
    pub expectancy_r: Option<Decimal>,
    pub max_drawdown_rs: Decimal,
    pub max_drawdown_pct: Decimal,
    pub folds_profitable: u32,
    pub folds_non_thin: u32,
    pub folds_total: u32,
    pub oos_is_ratio: Decimal,
    pub regimes_covered: u32,
    pub label: LabLabel,
    pub trials: u32,
    pub warnings: Vec<String>,
    _sealed: (),
}

/// Figures worked from the trades alone.
struct Worked {
    net: Decimal,
    pf: Option<Decimal>,
    exp: Option<Decimal>,
    dd: Decimal,
}

fn work(nets: &[Decimal], rs: &[Decimal]) -> Option<Worked> {
    let mut wins = Decimal::ZERO;
    let mut losses = Decimal::ZERO;
    let (mut eq, mut peak, mut dd) = (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO);
    for n in nets {
        if n.is_sign_positive() {
            wins = wins.checked_add(*n)?;
        } else {
            losses = losses.checked_sub(*n)?;
        }
        eq = eq.checked_add(*n)?;
        peak = peak.max(eq);
        dd = dd.max(peak.checked_sub(eq)?);
    }
    let sum_r = rs.iter().try_fold(Decimal::ZERO, |a, r| a.checked_add(*r))?;
    let exp = if rs.is_empty() {
        None
    } else {
        Some(sum_r.checked_div(Decimal::from(rs.len()))?)
    };
    Some(Worked {
        net: eq,
        pf: wins.checked_div(losses),
        exp,
        dd,
    })
}

/// The label the unchanged F9 bar gives (penalised by the row's trials), or `None` on overflow.
fn bar_label(p: &LabRowParts, cfg: &BacktestConfig) -> Option<LabLabel> {
    let ev = &cfg.evidence;
    let pf_bar = ev
        .min_profit_factor
        .checked_add(cfg.trials.profit_factor_penalty(p.trials))?;
    let folds_pct = Decimal::from(p.folds_profitable)
        .checked_mul(Decimal::ONE_HUNDRED)?
        .checked_div(Decimal::from(p.folds_non_thin));
    let passes = p.trades >= ev.provisional_min_trades
        && p.folds_total >= cfg.walk_forward.min_folds
        && p.profit_factor.is_some_and(|pf| pf >= pf_bar)
        && p.expectancy_r.is_some_and(|e| e >= ev.min_expectancy_r)
        && p.oos_is_ratio >= ev.min_oos_is_ratio
        && folds_pct.is_some_and(|pct| pct >= ev.min_profitable_fold_pct);
    Some(if !passes {
        LabLabel::LowEvidence
    } else if p.trades >= ev.trusted_min_trades
        && p.regimes_covered >= ev.trusted_min_regimes
        && !cfg.trials.caps_label(p.trials)
    {
        LabLabel::Trusted
    } else {
        LabLabel::Provisional
    })
}

fn clean(s: &str) -> bool {
    !s.chars().any(|c| c.is_control() || is_hidden(c))
}

impl LabRow {
    /// A row whose every figure agrees with its own trades and whose label agrees with the bar.
    ///
    /// # Errors
    /// `ControlChar` naming the text field, `Inconsistent` naming the first figure that disagrees.
    pub fn new(p: LabRowParts, cfg: &BacktestConfig) -> Result<Self, LabRowError> {
        let bad = |field| LabRowError::Inconsistent { field };
        for (field, ok) in [
            ("strategy_id", clean(&p.strategy_id)),
            ("params_text", clean(&p.params_text)),
            ("warnings", p.warnings.iter().all(|w| clean(w))),
        ] {
            if !ok {
                return Err(LabRowError::ControlChar { field });
            }
        }
        if usize::try_from(p.trades).ok() != Some(p.trade_nets.len()) {
            return Err(bad("trades"));
        }
        if p.trade_rs.len() != p.trade_nets.len() {
            return Err(bad("trade_rs"));
        }
        if p.capital <= Decimal::ZERO {
            return Err(bad("capital"));
        }
        let w = work(&p.trade_nets, &p.trade_rs).ok_or(bad("trade_nets"))?;
        let dd_pct = w
            .dd
            .checked_div(p.capital)
            .and_then(|x| x.checked_mul(Decimal::ONE_HUNDRED))
            .ok_or(bad("max_drawdown_pct"))?;
        for (field, ok) in [
            ("net_after_charges", p.net_after_charges == w.net),
            ("profit_factor", p.profit_factor == w.pf),
            ("expectancy_r", p.expectancy_r == w.exp),
            ("max_drawdown_rs", p.max_drawdown_rs == w.dd),
            ("max_drawdown_pct", p.max_drawdown_pct == dd_pct),
            ("folds_profitable", p.folds_profitable <= p.folds_non_thin),
            ("folds_non_thin", p.folds_non_thin <= p.folds_total),
            ("label", bar_label(&p, cfg) == Some(p.label)),
        ] {
            if !ok {
                return Err(bad(field));
            }
        }
        Ok(Self {
            strategy_id: p.strategy_id,
            params_text: p.params_text,
            trade_nets: p.trade_nets,
            trade_rs: p.trade_rs,
            capital: p.capital,
            trades: p.trades,
            net_after_charges: p.net_after_charges,
            profit_factor: p.profit_factor,
            expectancy_r: p.expectancy_r,
            max_drawdown_rs: p.max_drawdown_rs,
            max_drawdown_pct: p.max_drawdown_pct,
            folds_profitable: p.folds_profitable,
            folds_non_thin: p.folds_non_thin,
            folds_total: p.folds_total,
            oos_is_ratio: p.oos_is_ratio,
            regimes_covered: p.regimes_covered,
            label: p.label,
            trials: p.trials,
            warnings: p.warnings,
            _sealed: (),
        })
    }
}

/// Rows meeting the bar, ranked; the rest in their own group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabRanking {
    pub ranked: Vec<LabRow>,
    pub low_evidence: Vec<LabRow>,
}

impl LabRanking {
    /// Ranked rows first, then the low-evidence group.
    #[must_use]
    pub fn all(&self) -> Vec<&LabRow> {
        self.ranked.iter().chain(&self.low_evidence).collect()
    }
}

/// D3: profit factor descending (no losing trade = highest), then expectancy R descending, then
/// strategy id and params text so input order never matters. Never win rate or raw profit.
fn d3(a: &LabRow, b: &LabRow) -> Ordering {
    let pf = |r: &LabRow| (r.profit_factor.is_none(), r.profit_factor);
    pf(b)
        .cmp(&pf(a))
        .then_with(|| b.expectancy_r.cmp(&a.expectancy_r))
        .then_with(|| a.strategy_id.cmp(&b.strategy_id))
        .then_with(|| a.params_text.cmp(&b.params_text))
}

/// Split by label and sort each group by D3.
#[must_use]
pub fn rank_rows(rows: Vec<LabRow>) -> LabRanking {
    let (mut ranked, mut low_evidence): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .partition(|r| r.label != LabLabel::LowEvidence);
    ranked.sort_by(d3);
    low_evidence.sort_by(d3);
    LabRanking {
        ranked,
        low_evidence,
    }
}
