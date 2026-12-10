//! Strategy, regime and policy fakes for running an `Assembly` (F9E slice 15a3). A separate file
//! from `mod.rs` so the earlier assembler tests do not need these crates.
//!
//! Needs `bazaar-strategies` and `bazaar-regime` in `[dev-dependencies]` of `bazaar-cli`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    dead_code,
    unreachable_pub,
    clippy::struct_field_names
)]

use bazaar_backtest::Product;
use bazaar_backtest::engine::{EntryPolicy, EntryVerdict, RegimeProvider, RunOutput};
use bazaar_cli::backtest::{AssembleError, Assembly};
use bazaar_core::calendar::MarketCalendar;
use bazaar_core::dataview::DataView;
use bazaar_core::instrument::Instrument;
use bazaar_regime::{Fact, RegimeFit, RegimeState};
use bazaar_risk::sizing::Sized;
use bazaar_strategies::{
    ExitAction, ExitError, ExitPlan, OpenPosition, PortfolioView, Signal, Strategy,
    StrategyContext, StrategyMeta,
};
use chrono::NaiveDate;
use rust_decimal::Decimal;

use crate::backtest_support::d;

struct Regimes(Vec<RegimeState>);

impl RegimeProvider for Regimes {
    fn context<'a>(
        &'a self,
        view: &DataView<'_>,
        instrument: &'a Instrument,
        portfolio: &'a PortfolioView,
        calendar: &'a MarketCalendar,
    ) -> Option<StrategyContext<'a>> {
        let r = self.0.get(view.len() - 1)?;
        Some(StrategyContext {
            instrument,
            market_regime: r,
            stock_regime: r,
            portfolio,
            calendar,
        })
    }
}

/// Approves everything, so only sizing can hold an order down.
struct ApproveAll;

impl EntryPolicy for ApproveAll {
    fn decide(&mut self, _: &Signal, _: &Sized, _: Decimal) -> EntryVerdict {
        EntryVerdict::Approve
    }
}

/// Entry zone low, entry zone high, stop, target.
pub type Levels = [&'static str; 4];
/// Matches the `FLAT` bar: zone 100 to 101.30, stop 96.20.
pub const LEVELS: Levels = ["100", "101.30", "96.20", "130"];

/// Fires a long on each bar index in `fire_at`, exits by rule on each index in `exit_at`, fails
/// `manage` when `manage_fails` is set, and records every bar date it was shown.
pub struct Fire {
    meta: StrategyMeta,
    levels: Levels,
    fire_at: Vec<usize>,
    exit_at: Vec<usize>,
    pub manage_fails: Option<&'static str>,
    pub seen: Vec<NaiveDate>,
}

pub fn fire(fire_at: &[usize], exit_at: &[usize]) -> Fire {
    fire_with(LEVELS, fire_at, exit_at)
}

pub fn fire_with(levels: Levels, fire_at: &[usize], exit_at: &[usize]) -> Fire {
    Fire {
        meta: StrategyMeta {
            id: "fire",
            name: "Fire",
            version: 1,
            min_history_bars: 1,
            regime_fit: RegimeFit {
                market_trends: vec![],
                stock_cells: vec![],
                weak_cells: vec![],
            },
            penalty_weight: 0.5,
        },
        levels,
        fire_at: fire_at.to_vec(),
        exit_at: exit_at.to_vec(),
        manage_fails: None,
        seen: Vec::new(),
    }
}

impl Strategy for Fire {
    fn meta(&self) -> &StrategyMeta {
        &self.meta
    }

    fn on_bar(&mut self, view: &DataView<'_>, _: &StrategyContext<'_>) -> Option<Signal> {
        let at = view.last()?.close_time();
        self.seen.push(at.date_naive());
        if !self.fire_at.contains(&(view.len() - 1)) {
            return None;
        }
        let [low, high, stop, target] = self.levels.map(d);
        Some(Signal {
            strategy_id: "fire",
            instrument_token: 7,
            strategy_version: 1,
            params_hash: "h".into(),
            signal_bar_time: at,
            entry_low: low,
            entry_high: high,
            stop,
            targets: vec![target],
            risk_per_share: high - stop,
            reference_rr: (target - high) / (high - stop),
            exit_plan: ExitPlan {
                time_stop_bars: 50,
                rule_text: "t".into(),
            },
            facts: vec![],
            valid_until: at + chrono::Duration::days(5),
        })
    }

    fn manage(
        &mut self,
        view: &DataView<'_>,
        _: &StrategyContext<'_>,
        _: &OpenPosition,
    ) -> Result<ExitAction, ExitError> {
        self.seen
            .extend(view.last().map(|b| b.close_time().date_naive()));
        if let Some(why) = self.manage_fails {
            return Err(ExitError::Context(why.to_owned()));
        }
        Ok(if self.exit_at.contains(&(view.len() - 1)) {
            ExitAction::Exit("rule".into())
        } else {
            ExitAction::Hold
        })
    }
}

/// `Assembly::run` for one symbol, delivery, with regimes built from the assembly's own bars.
pub fn try_run(
    a: &Assembly,
    symbol: &str,
    capital: &str,
    strategy: &mut Fire,
) -> Result<RunOutput, AssembleError> {
    let regimes = Regimes(
        a.bars(symbol)
            .unwrap_or_default()
            .iter()
            .map(|b| RegimeState::unknown(b.close_time(), Fact::new("t", "n/a", "fixture")))
            .collect(),
    );
    a.run(
        symbol,
        Product::Delivery,
        d(capital),
        strategy,
        &regimes,
        &mut ApproveAll,
    )
}

pub fn run_with(a: &Assembly, symbol: &str, capital: &str, strategy: &mut Fire) -> RunOutput {
    match try_run(a, symbol, capital, strategy) {
        Ok(out) => out,
        Err(e) => panic!("run refused: {e:?}"),
    }
}
