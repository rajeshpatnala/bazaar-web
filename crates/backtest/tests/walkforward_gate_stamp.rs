//! F9E slice 15c1 acceptance tests (AC-115, RISK-370-2 rest): every walk-forward window run must
//! carry the gate stamp the engine mints under the runner's gate env. Written before the code.
//!
//! Only public API is used. An "unstamped" output is a real engine run under a non-gate policy
//! (`ApproveAll`); a "foreign" one is a genuine gated output replayed into another window or
//! member; a "stamped" one is a real engine run under `GatePolicy::new` with the runner's env.
//! No names assumed beyond the criteria: `walk_forward_gated`, `walk_forward_pooled_gated`,
//! `BacktestError::Invalid("window run not gated")`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(clippy::type_complexity)]

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use bazaar_backtest::engine::{EntryPolicy, EntryVerdict, RegimeProvider, RunOutput, RunSpec, run};
use bazaar_backtest::gate_policy::{GateEnv, GatePolicy};
use bazaar_backtest::metrics::Metrics;
use bazaar_backtest::walkforward::pooled::{PooledInstrument, walk_forward_pooled_gated};
use bazaar_backtest::walkforward::{
    ParamSet, WalkForwardResult, WfParams, Window, WindowBars, split, walk_forward_gated,
};
use bazaar_backtest::{
    BacktestConfig, BacktestError, CostModel, HistoryPolicy, InstrumentHistory, Product,
};
use bazaar_core::backtest_run::InstrumentBasis;
use bazaar_core::calendar::MarketCalendar;
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::config::{self, CalendarConfig, ChargeExchange, ChargesConfig};
use bazaar_core::dataview::DataView;
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::InstrumentSnapshot;
use bazaar_core::segment::{InstrumentKind, Segment};
use bazaar_regime::{Fact, RegimeFit, RegimeState};
use bazaar_risk::config::{Baseline, EffectiveLimits, GateConfig};
use bazaar_risk::rules::inputs::EventFlags;
use bazaar_risk::sizing::Sized;
use bazaar_risk::types::Tri;
use bazaar_strategies::{
    ExitAction, ExitPlan, OpenPosition, PortfolioView, Signal, Strategy, StrategyContext,
    StrategyMeta,
};
use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;

const REFUSED: &str = "window run not gated";

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")
}

// ---- rig: real engine, real GatePolicy, flat bars, one signal per window ----

struct Rig {
    cal: MarketCalendar,
    cfg: BacktestConfig,
    charges: ChargesConfig,
    gate: GateConfig,
    limits: EffectiveLimits,
    bars: Vec<Candle>,
    sets: Vec<ParamSet>,
}

/// 1 month in-sample, 1 out, step 1, no warm-up; flat daily bars on trading days from
/// 2026-01-01 for 200 trading days.
fn rig() -> Rig {
    let cal = MarketCalendar::from_config(&config::load::<CalendarConfig>(&dir()).unwrap());
    let mut cfg = BacktestConfig::load(&dir()).unwrap();
    cfg.walk_forward.in_sample_months = 1;
    cfg.walk_forward.out_of_sample_months = 1;
    cfg.walk_forward.step_months = 1;
    cfg.walk_forward.warmup_bars = 0;
    let mut day = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    let mut bars = Vec::new();
    for _ in 0..200 {
        let close = cal
            .close_time(day, Segment::Equity, InstrumentKind::CashNonFno)
            .unwrap()
            .with_timezone(&chrono_tz::Asia::Kolkata);
        // First half of a month: a bar that reaches the 130 target (a big winner). Second half:
        // a bar that trades through the 96.20 stop (a small loser). So every window of a month
        // holds one winner and one loser and clears the in-sample bar.
        let px = if day.day() <= 15 {
            ["100.10", "135", "99.90", "100.10"]
        } else {
            ["100.10", "100.40", "95", "100.10"]
        }
        .map(d);
        bars.push(Candle::new(close, Interval::Day, px, 1000, true).unwrap());
        day = cal.next_trading_day(day, Segment::Equity).unwrap();
    }
    let gate =
        GateConfig::from_toml_str(&std::fs::read_to_string(dir().join("risk.toml")).unwrap())
            .unwrap();
    let limits = gate.effective(&Baseline::none());
    Rig {
        cal,
        cfg,
        charges: config::load::<ChargesConfig>(&dir()).unwrap(),
        gate,
        limits,
        bars,
        sets: vec![ParamSet {
            id: "fire".into(),
            params: "p=0".into(),
        }],
    }
}

impl Rig {
    fn cost(&self) -> CostModel<'_> {
        CostModel::new(
            &self.charges,
            HistoryPolicy::LatestForAll,
            ChargeExchange::Nse,
        )
    }

    fn params(&self) -> WfParams<'_> {
        WfParams {
            capital: d("100000"),
            sets: &self.sets,
            cost: self.cost(),
            instrument_basis: InstrumentBasis::AsOf,
        }
    }

    fn history(&self) -> InstrumentHistory {
        let on = self.bars[0].close_time().date_naive();
        InstrumentHistory::new(vec![InstrumentSnapshot {
            fetched_on: on,
            instrument: Instrument {
                instrument_token: 7,
                exchange_token: 7,
                tradingsymbol: "ABC".into(),
                name: "ABC".into(),
                exchange: Exchange::parse("NSE"),
                instrument_type: InstrumentType::parse("EQ"),
                segment: "NSE".into(),
                expiry: None,
                strike: None,
                tick_size: d("0.05"),
                lot_size: 1,
            },
        }])
        .unwrap()
    }

    /// A real engine run of one window. `Some(env)`: under the real `GatePolicy` with the env the
    /// runner passed. `None`: under an approve-everything policy (not the runner's gate).
    fn engine(&self, s: &WindowBars<'_>, env: Option<GateEnv<'_>>) -> RunOutput {
        self.engine_at(s, env, "1")
    }

    /// As `engine`, with the spec slippage multiplier `slip`.
    fn engine_at(&self, s: &WindowBars<'_>, env: Option<GateEnv<'_>>, slip: &str) -> RunOutput {
        let h = self.history();
        let spec = RunSpec {
            bars: s.with_history(),
            history: &h,
            calendar: &self.cal,
            config: &self.cfg,
            cost: self.cost(),
            limits: &self.limits,
            product: Product::Delivery,
            capital: d("100000"),
            slippage_multiplier: d(slip),
            warmup: s.warmup(),
            kind: InstrumentKind::CashNonFno,
        };
        let regimes = Regimes(
            s.with_history()
                .iter()
                .map(|b| RegimeState::unknown(b.close_time(), Fact::new("t", "n/a", "fixture")))
                .collect(),
        );
        let mut strat = Fire::at(s.warmup() + 1, s.warmup() + 17);
        match env {
            Some(env) => {
                let mut policy = GatePolicy::new(&spec, &self.gate, env).unwrap();
                run(&spec, &mut strat, &regimes, &mut policy).unwrap()
            }
            None => run(&spec, &mut strat, &regimes, &mut ApproveAll).unwrap(),
        }
    }

    /// A real gated run with the runner's env that is wrong in one way (`how`): the policy judged
    /// another spec, holds another gate config, the run used another capital, or it ran on the
    /// whole series instead of the window it was given.
    fn engine_as(&self, s: &WindowBars<'_>, env: GateEnv<'_>, how: How) -> RunOutput {
        let h = self.history();
        let risk = std::fs::read_to_string(dir().join("risk.toml")).unwrap();
        // A looser config, the dangerous direction: G04a allows 4 open positions, with its
        // `[hard_limits]` ceiling raised in the same text. Both lines must match, or the test fails.
        let loose = "max_open_positions = 3 ";
        assert_eq!(risk.matches(loose).count(), 2, "value and ceiling");
        let other =
            GateConfig::from_toml_str(&risk.replace(loose, "max_open_positions = 4 ")).unwrap();
        assert_eq!(other.effective(&Baseline::none()).max_open_positions, 4);
        let (gate, limits) = if how == How::OtherConfig {
            (&other, other.effective(&Baseline::none()))
        } else {
            (&self.gate, self.limits.clone())
        };
        let s = if how == How::OtherWindow {
            WindowBars::new(&self.bars, 0)
        } else {
            *s
        };
        let capital = d(if how == How::OtherCapital {
            "50000"
        } else {
            "100000"
        });
        let spec = |slip: &str| RunSpec {
            bars: s.with_history(),
            history: &h,
            calendar: &self.cal,
            config: &self.cfg,
            cost: self.cost(),
            limits: &limits,
            product: Product::Delivery,
            capital,
            slippage_multiplier: d(slip),
            warmup: s.warmup(),
            kind: InstrumentKind::CashNonFno,
        };
        let (judged, ran) = (
            spec("1"),
            spec(if how == How::OtherSpec { "3" } else { "1" }),
        );
        let regimes = Regimes(
            s.with_history()
                .iter()
                .map(|b| RegimeState::unknown(b.close_time(), Fact::new("t", "n/a", "fixture")))
                .collect(),
        );
        let mut strat = Fire::at(s.warmup() + 1, s.warmup() + 17);
        let mut policy = GatePolicy::new(&judged, gate, env).unwrap();
        let used = if how == How::OtherSpec { &ran } else { &judged };
        run(used, &mut strat, &regimes, &mut policy).unwrap()
    }
}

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

struct ApproveAll;

impl EntryPolicy for ApproveAll {
    fn decide(&mut self, _: &Signal, _: &Sized, _: Decimal) -> EntryVerdict {
        EntryVerdict::Approve
    }
}

struct Fire {
    meta: StrategyMeta,
    at: [usize; 2],
}

impl Fire {
    fn at(a: usize, b: usize) -> Self {
        Self {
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
            at: [a, b],
        }
    }
}

impl Strategy for Fire {
    fn meta(&self) -> &StrategyMeta {
        &self.meta
    }

    fn on_bar(&mut self, view: &DataView<'_>, _: &StrategyContext<'_>) -> Option<Signal> {
        if !self.at.contains(&(view.len() - 1)) {
            return None;
        }
        let at = view.last()?.close_time();
        let (high, stop, target) = (d("101.30"), d("98"), d("130"));
        Some(Signal {
            strategy_id: "fire",
            instrument_token: 7,
            strategy_version: 1,
            params_hash: "h".into(),
            signal_bar_time: at,
            entry_low: d("100"),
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
        _: &DataView<'_>,
        _: &StrategyContext<'_>,
        _: &OpenPosition,
    ) -> Result<ExitAction, bazaar_strategies::ExitError> {
        Ok(ExitAction::Hold)
    }
}

fn quiet(_: NaiveDate) -> EventFlags {
    flags(false)
}

fn flags(policy_day: bool) -> EventFlags {
    EventFlags {
        results_window: Tri::Known(false),
        policy_day: Tri::Known(policy_day),
        option_on_own_expiry: Tri::Known(false),
    }
}

/// What the caller's closure does with each window.
#[derive(Clone, Copy, PartialEq)]
enum How {
    /// Engine under the real gate with the runner's env.
    Real,
    /// Engine under a non-gate policy: no stamp.
    Ungated,
    /// The first window is real; every later one replays that first output (another window).
    ReplayFirst,
    /// Only the call numbered `n` (0-based) is ungated; all others real.
    UngatedAt(usize),
    /// Real gate with the runner's env, wrong in one way (`Rig::engine_as`).
    OtherSpec,
    OtherConfig,
    OtherCapital,
    OtherWindow,
}

type SingleOut = Result<
    (
        WalkForwardResult,
        bazaar_backtest::provenance::ChargesEvidence,
    ),
    BacktestError,
>;

fn single(r: &Rig, how: How, events: &dyn Fn(NaiveDate) -> EventFlags) -> SingleOut {
    let (first, calls): (RefCell<Option<RunOutput>>, RefCell<usize>) =
        (RefCell::new(None), RefCell::new(0));
    walk_forward_gated(
        &r.cfg,
        &r.gate,
        &r.bars,
        &r.params(),
        "IT",
        events,
        &mut |_: Window, _: usize, s: &WindowBars<'_>, env: GateEnv<'_>| {
            let n = {
                let mut c = calls.borrow_mut();
                *c += 1;
                *c - 1
            };
            Ok(match how {
                How::Ungated => r.engine(s, None),
                How::UngatedAt(k) if k == n => r.engine(s, None),
                How::Real | How::UngatedAt(_) => r.engine(s, Some(env)),
                How::OtherSpec | How::OtherConfig | How::OtherCapital | How::OtherWindow => {
                    r.engine_as(s, env, how)
                }
                How::ReplayFirst => {
                    let seen = first.borrow().clone();
                    seen.unwrap_or_else(|| {
                        let o = r.engine(s, Some(env));
                        *first.borrow_mut() = Some(o.clone());
                        o
                    })
                }
            })
        },
    )
}

fn assert_refused<T: std::fmt::Debug>(got: Result<T, BacktestError>, why: &str) {
    match got {
        Err(BacktestError::Invalid(m)) => assert_eq!(m, REFUSED, "{why}"),
        other => panic!("{why}: expected Invalid({REFUSED:?}), got {other:?}"),
    }
}

fn assert_no_trades(m: &Metrics) {
    assert_eq!((m.trades, m.wins, m.losses, m.r_trades), (0, 0, 0, 0));
    assert_eq!(
        (m.net_pnl, m.gross_profit, m.gross_loss),
        (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO)
    );
    assert_eq!((m.profit_factor, m.expectancy_r), (None, None));
    // RISK-417-3: every money field, drawdown included.
    assert_eq!((m.win_rate, m.no_r_trades), (Decimal::ZERO, 0));
    assert_eq!(
        (m.drawdown.max_abs, m.drawdown.max_pct),
        (Decimal::ZERO, Decimal::ZERO)
    );
}

// ---- single runner ----

/// Positive control: real gated runs are accepted, and the rig really trades.
#[test]
fn walk_forward_stamped_runs_are_accepted() {
    let r = rig();
    let (res, _) = single(&r, How::Real, &quiet).expect("engine-stamped runs pass");
    assert_ne!(res.folds.len(), 0);
    assert!(
        res.folds.iter().all(|f| f.is.trades > 0),
        "the rig must trade or the refusal tests prove nothing"
    );
}

#[test]
fn walk_forward_unstamped_run_refused() {
    let r = rig();
    assert_refused(single(&r, How::Ungated, &quiet), "every run ungated");
}

// ---- fix round PR 417: a genuine stamp for the wrong run (QUAN-417-1/2, RISK-417-1) ----

#[test]
fn walk_forward_stamp_under_policy_of_another_spec_refused() {
    let r = rig();
    assert_refused(
        single(&r, How::OtherSpec, &quiet),
        "policy judged spec A, run on B",
    );
    assert_refused(
        pooled(&r, How::OtherSpec, &quiet),
        "pooled: policy of spec A",
    );
}

#[test]
fn walk_forward_stamp_under_another_gate_config_refused() {
    let r = rig();
    assert_refused(
        single(&r, How::OtherConfig, &quiet),
        "gate config not the caller's",
    );
    assert_refused(
        pooled(&r, How::OtherConfig, &quiet),
        "pooled: other gate config",
    );
}

#[test]
fn walk_forward_stamp_with_other_capital_refused() {
    let r = rig();
    assert_refused(
        single(&r, How::OtherCapital, &quiet),
        "run at 50000, runner 100000",
    );
    assert_refused(
        pooled(&r, How::OtherCapital, &quiet),
        "pooled: other capital",
    );
}

#[test]
fn walk_forward_refuses_a_stamped_run_at_another_capital_or_window() {
    // Other capital: `walk_forward_stamp_with_other_capital_refused`, single and pooled.
    let r = rig();
    assert_refused(
        single(&r, How::OtherWindow, &quiet),
        "trades outside the window",
    );
    assert_refused(
        pooled(&r, How::OtherWindow, &quiet),
        "pooled: outside the window",
    );
}

/// Half right: one unstamped run among many stamped ones (first, a middle one, the last) still
/// refuses the whole walk-forward, no draft.
#[test]
fn walk_forward_one_unstamped_run_among_stamped_refuses_whole() {
    let r = rig();
    let total = {
        let mut n = 0;
        walk_forward_gated(
            &r.cfg,
            &r.gate,
            &r.bars,
            &r.params(),
            "IT",
            &quiet,
            &mut |_, _, s, env| {
                n += 1;
                Ok(r.engine(s, Some(env)))
            },
        )
        .unwrap();
        n
    };
    assert!(total > 2);
    for k in [0, total / 2, total - 1] {
        assert_refused(
            single(&r, How::UngatedAt(k), &quiet),
            &format!("run {k} of {total}"),
        );
    }
}

#[test]
fn walk_forward_stamp_from_other_env_refused() {
    let r = rig();
    // A genuine engine stamp, minted for the first window, offered for every other window.
    assert_refused(
        single(&r, How::ReplayFirst, &quiet),
        "stamp of another window",
    );
}

/// A stamp minted under a different sector's env is not this run's.
#[test]
fn walk_forward_stamp_from_another_sector_env_refused() {
    let r = rig();
    let other: RefCell<Option<RunOutput>> = RefCell::new(None);
    // First walk-forward (sector ENERGY) leaves one stamped output behind.
    walk_forward_gated(
        &r.cfg,
        &r.gate,
        &r.bars,
        &r.params(),
        "ENERGY",
        &quiet,
        &mut |_, _, s, env| {
            let o = r.engine(s, Some(env));
            other.borrow_mut().get_or_insert(o.clone());
            Ok(o)
        },
    )
    .unwrap();
    let stolen = other.into_inner().unwrap();
    // Second walk-forward (sector IT) returns it for its first window: same window, other env.
    let got = walk_forward_gated(
        &r.cfg,
        &r.gate,
        &r.bars,
        &r.params(),
        "IT",
        &quiet,
        &mut |_, _, _, _| Ok(stolen.clone()),
    );
    assert_refused(got, "stamp of another sector's env");
}

/// A signal the real `GatePolicy` refuses is absent from folds and pooled: counts and every
/// money field. A control with the same bars and a quiet calendar proves the rig trades.
#[test]
fn walk_forward_real_gate_refused_signal_absent_from_pooled() {
    let r = rig();
    // Out of sample the real gate refuses (G01: the in-sample window holds too few trades),
    // while the same window under an approve-all policy WOULD trade: the refused signal exists.
    let would: RefCell<Vec<usize>> = RefCell::new(Vec::new());
    let (res, _) = walk_forward_gated(
        &r.cfg,
        &r.gate,
        &r.bars,
        &r.params(),
        "IT",
        &quiet,
        &mut |w, _, s, env| {
            if w == Window::OutOfSample {
                would.borrow_mut().push(r.engine(s, None).trades.len());
            }
            Ok(r.engine(s, Some(env)))
        },
    )
    .unwrap();
    assert!(
        res.folds.iter().all(|f| f.is.trades > 0 && f.oos.is_some()),
        "{:?}",
        res.folds[0]
    );
    let would = would.into_inner();
    assert_eq!(would.len(), res.folds.len());
    assert!(would.iter().all(|n| *n > 0), "the signal exists: {would:?}");
    for f in &res.folds {
        assert_no_trades(f.oos.as_ref().unwrap());
    }
    // A policy day on every date: the gate also refuses every in-sample entry.
    let (none, _) = single(&r, How::Real, &|_| flags(true)).unwrap();
    for f in &none.folds {
        assert_no_trades(&f.is);
    }
    assert_eq!(res.oos_trades.len(), 0);
    assert_eq!(
        (res.pooled.trades, res.pooled.r_trades, res.pooled.net_pnl),
        (0, 0, Decimal::ZERO)
    );
    assert_eq!(
        (res.pooled.profit_factor, res.pooled.expectancy_r),
        (None, None)
    );
}

/// Half right: refusing only the later dates removes exactly the later folds' trades and keeps
/// the earlier folds' figures equal to the control's.
#[test]
fn walk_forward_real_gate_refusal_removes_only_the_refused_folds() {
    let r = rig();
    let folds = split(&r.bars, &r.cfg).unwrap();
    let mid = folds.len() / 2;
    assert!(mid > 0);
    let cutoff = r.bars[folds[mid].is.start].close_time().date_naive();
    let (control, _) = single(&r, How::Real, &quiet).unwrap();
    let (res, _) = single(&r, How::Real, &|day| flags(day >= cutoff)).unwrap();
    for (k, (f, c)) in res.folds.iter().zip(&control.folds).enumerate() {
        if k < mid {
            assert_eq!(f.is, c.is, "fold {k} ends before the cutoff: unchanged");
        } else {
            assert_no_trades(&f.is);
        }
    }
}

// ---- pooled runner ----

fn members(bars: &[Candle]) -> [PooledInstrument<'_>; 2] {
    [
        PooledInstrument {
            token: 1,
            sector: "IT",
            bars,
        },
        PooledInstrument {
            token: 2,
            sector: "ENERGY",
            bars,
        },
    ]
}

fn pooled(
    r: &Rig,
    how: How,
    events: &dyn Fn(NaiveDate) -> EventFlags,
) -> Result<bazaar_backtest::walkforward::pooled::PooledWalkForwardResult, BacktestError> {
    let ms = members(&r.bars);
    let (stash, calls): (RefCell<Option<RunOutput>>, RefCell<usize>) =
        (RefCell::new(None), RefCell::new(0));
    walk_forward_pooled_gated(
        &r.cfg,
        &r.gate,
        &ms,
        &r.params(),
        events,
        Decimal::ONE,
        &mut |m: usize, _: Window, _: usize, s: &WindowBars<'_>, env: GateEnv<'_>| {
            let n = {
                let mut c = calls.borrow_mut();
                *c += 1;
                *c - 1
            };
            Ok(match how {
                How::Ungated => r.engine(s, None),
                How::UngatedAt(k) if k == n => r.engine(s, None),
                How::Real | How::UngatedAt(_) => r.engine(s, Some(env)),
                How::OtherSpec | How::OtherConfig | How::OtherCapital | How::OtherWindow => {
                    r.engine_as(s, env, how)
                }
                // Member 0's genuine output is handed to member 1 for the same window.
                How::ReplayFirst if m == 0 => {
                    let o = r.engine(s, Some(env));
                    *stash.borrow_mut() = Some(o.clone());
                    o
                }
                How::ReplayFirst => stash
                    .borrow()
                    .clone()
                    .unwrap_or_else(|| r.engine(s, Some(env))),
            })
        },
    )
    .map(|(res, _)| res)
}

#[test]
fn pooled_stamped_runs_are_accepted() {
    let r = rig();
    let res = pooled(&r, How::Real, &quiet).expect("engine-stamped runs pass");
    assert!(res.folds.iter().all(|f| f.is.trades > 0));
}

#[test]
fn pooled_unstamped_run_refused() {
    let r = rig();
    assert_refused(pooled(&r, How::Ungated, &quiet), "every member run ungated");
}

/// Half right: one unstamped run among many stamped ones still refuses the whole run.
#[test]
fn pooled_one_unstamped_run_among_stamped_refuses_whole() {
    let r = rig();
    for k in [0, 1, 7] {
        assert_refused(pooled(&r, How::UngatedAt(k), &quiet), &format!("call {k}"));
    }
}

#[test]
fn pooled_stamp_from_other_member_env_refused() {
    let r = rig();
    assert_refused(
        pooled(&r, How::ReplayFirst, &quiet),
        "member 0's stamp offered for member 1",
    );
}

#[test]
fn pooled_real_gate_refused_signal_absent_from_pooled() {
    let r = rig();
    let ms = members(&r.bars);
    let would: RefCell<Vec<usize>> = RefCell::new(Vec::new());
    let (res, _) = walk_forward_pooled_gated(
        &r.cfg,
        &r.gate,
        &ms,
        &r.params(),
        &quiet,
        Decimal::ONE,
        &mut |_, w, _, s, env| {
            if w == Window::OutOfSample {
                would.borrow_mut().push(r.engine(s, None).trades.len());
            }
            Ok(r.engine(s, Some(env)))
        },
    )
    .unwrap();
    assert!(res.folds.iter().all(|f| f.is.trades > 0 && f.oos.is_some()));
    assert!(!would.borrow().is_empty() && would.borrow().iter().all(|n| *n > 0));
    for f in &res.folds {
        assert_no_trades(f.oos.as_ref().unwrap());
    }
    assert_eq!(res.oos_trades.len(), 0);
    assert_eq!(
        (res.pooled.trades, res.pooled.r_trades, res.pooled.net_pnl),
        (0, 0, Decimal::ZERO)
    );
    assert_eq!(res.distinct_entry_dates, 0);
    assert!(
        res.per_instrument
            .iter()
            .all(|i| i.trades == 0 && i.net_pnl == Decimal::ZERO && i.sum_r == Decimal::ZERO)
    );
}

// ---- forgery guard: the stamp cannot be built outside the engine ----

/// The stamp lives in `types.rs` as a private field and is minted only by engine and gate policy.
/// Source scan (no pub field, no pub constructor, no Default or Deserialize on `RunOutput` or its
/// stamp type, no struct-literal `RunOutput {` outside the engine files and test code).
#[test]
fn run_output_stamp_cannot_be_forged_outside_the_engine() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let home = walk(&src)
        .into_iter()
        .find(|p| {
            std::fs::read_to_string(p)
                .unwrap()
                .contains("pub struct RunOutput")
        })
        .expect("RunOutput is defined in the crate");
    let types = std::fs::read_to_string(&home).unwrap();
    let at = types.find("pub struct RunOutput").unwrap();
    let head = &types[types[..at].rfind("\n\n").unwrap_or(0)..at];
    for banned in ["Default", "Deserialize"] {
        assert!(!head.contains(banned), "RunOutput derives {banned}");
    }
    assert!(!types.contains("impl Default for RunOutput"));
    let body_end = at + types[at..].find("\n}\n").expect("end of struct");
    let body = &types[at..body_end];
    let stamp_lines: Vec<_> = body
        .lines()
        .filter(|l| l.to_lowercase().contains("stamp") || l.to_lowercase().contains("gate"))
        .filter(|l| l.trim_start().starts_with("pub ") && l.contains(':'))
        .collect();
    assert!(
        stamp_lines.is_empty(),
        "stamp field is pub: {stamp_lines:?}"
    );
    assert!(
        body.to_lowercase().contains("stamp") || body.to_lowercase().contains("gate"),
        "RunOutput carries no gate stamp field"
    );
    // No struct literal of RunOutput in library code outside engine and gate policy.
    for entry in walk(&src) {
        let rel = entry
            .strip_prefix(&src)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if matches!(rel.as_str(), "types.rs" | "gate_policy.rs" | "engine.rs")
            || rel.starts_with("engine")
            || rel.ends_with("tests.rs")
            || rel.contains("/tests/")
        {
            continue;
        }
        let text = std::fs::read_to_string(&entry).unwrap();
        assert!(
            !text.contains("RunOutput {"),
            "{rel} builds a RunOutput literal outside the engine"
        );
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
    out
}

// ---- stress multiplier: what the engine really does at 2x ----

/// A real gated run at spec multiplier 2: every fill's slippage is larger than at 1x, each leg's
/// charges are recomputed on its stressed price, and net P&L is strictly lower. The stamp the
/// engine puts on the output is the multiplier its fills used (a run at 2x is accepted where 2
/// is expected and refused where 1 is expected, and the reverse).
#[test]
fn engine_stamp_records_the_multiplier_its_fills_used() {
    let r = rig();
    let run_all = |slip: &'static str| {
        let outs = RefCell::new(Vec::new());
        let got = walk_forward_gated(
            &r.cfg,
            &r.gate,
            &r.bars,
            &r.params(),
            "IT",
            &quiet,
            &mut |_: Window, _: usize, s: &WindowBars<'_>, env: GateEnv<'_>| {
                let o = r.engine_at(s, Some(env), slip);
                outs.borrow_mut().push(o.clone());
                Ok(o)
            },
        );
        (got, outs.into_inner())
    };
    let (ok1, base) = run_all("1");
    ok1.expect("1x runs are accepted as base windows");
    let (got2, stressed) = run_all("2");
    // Base windows are held to 1x: the 2x stamp is refused naming both values.
    assert!(
        matches!(&got2, Err(BacktestError::SlippageMultiplierMismatch { expected, stamped, .. })
            if *expected == d("1") && *stamped == d("2")),
        "{got2:?}"
    );
    let cost = r.cost();
    let (mut t1, mut t2) = (0, 0);
    for (a, b) in base.iter().zip(&stressed) {
        assert_eq!(a.trades.len(), b.trades.len(), "same signals, same trades");
        for (x, y) in a.trades.iter().zip(&b.trades) {
            for (f1, f2) in [(&x.entry, &y.entry), (&x.exit, &y.exit)] {
                assert!(f1.slippage_per_unit > Decimal::ZERO, "fixture has slippage");
                assert!(f2.slippage_per_unit > f1.slippage_per_unit, "2x slips more");
                // The sell leg also carries the engine's stateful DP charge (excluded here).
                assert_eq!(
                    bazaar_backtest::ChargeBreakdown {
                        dp: Decimal::ZERO,
                        ..f2.charges
                    },
                    cost.charges_excl_dp(&f2.leg).unwrap(),
                    "charges recomputed on the stressed leg"
                );
                // DP does not depend on price: 2x charges exactly what 1x did (RISK-422-1).
                assert_eq!(f2.charges.dp, f1.charges.dp, "DP unchanged at 2x");
            }
            assert!(y.net_pnl < x.net_pnl, "stress net P&L is strictly lower");
            t1 += 1;
            t2 += 1;
        }
    }
    assert!(t1 > 0 && t1 == t2, "the rig really trades");
}
