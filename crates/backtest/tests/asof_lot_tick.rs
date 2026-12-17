//! F9E slice 13b acceptance tests (AC-5, AC-6, AC-37, AC-38): lot and tick as of each bar's date.
//!
//! Names assumed (not in the criteria): `RunSpec::history: &InstrumentHistory` (replaces
//! `instrument`); `InstrumentHistory::single(InstrumentSnapshot) -> Result<Self, BacktestError>`;
//! `RunOutput::lot_skips` (each with `signal_date`, `fill_date`, `Display`);
//! `RunOutput::snapshot_dates: Vec<NaiveDate>`, fed to `ProvenanceInputs::snapshot_dates`, shown as
//! `Provenance::snapshot_dates`; AC-38 reasons "lot size is zero" / "tick size is not positive".

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use bazaar_backtest::engine::{
    EntryPolicy, EntryVerdict, RegimeProvider, RunOutput, RunParts, RunSpec, run, run_with_stress,
};
use bazaar_backtest::gate_policy::{GateEnv, GatePolicy};
use bazaar_backtest::provenance::{ChargesEvidence, ProvenanceInputs, RunKind, build};
use bazaar_backtest::{
    BacktestConfig, BacktestError, CostModel, FillKind, HistoryPolicy, InstrumentHistory, Product,
    Trade,
};
use bazaar_core::calendar::MarketCalendar;
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::config::{self, CalendarConfig, ChargeExchange, ChargesConfig};
use bazaar_core::dataview::DataView;
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::InstrumentSnapshot;
use bazaar_core::segment::{InstrumentKind, Segment};
use bazaar_regime::{Fact, RegimeFit, RegimeState};
use bazaar_risk::config::{Baseline, EffectiveLimits, GateConfig};
use bazaar_risk::rules::inputs::{CostBasis, EventFlags, EvidenceInputs};
use bazaar_risk::sizing::Sized;
use bazaar_risk::types::Tri;
use bazaar_strategies::{
    ExitAction, ExitPlan, OpenPosition, PortfolioView, Signal, Strategy, StrategyContext,
    StrategyMeta,
};
use chrono::{Days, NaiveDate};
use rust_decimal::Decimal;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config")
}

type Row = [&'static str; 4];

/// A quiet bar (`open, high, low, close`) inside the 100 to 101.30 zone, above the 96.20 stop.
const FLAT: Row = ["100.10", "100.40", "99.90", "100.10"];
/// A quiet bar for the 39.50 to 40.50 zone; it closes off the 0.10 grid.
const LOW: Row = ["40.00", "40.20", "39.90", "40.07"];

struct Rig {
    cal: MarketCalendar,
    cfg: BacktestConfig,
    charges: ChargesConfig,
    gate: GateConfig,
    limits: EffectiveLimits,
    bars: Vec<Candle>,
    product: Product,
    warmup: usize,
}

/// Daily bars on trading days from 2026-11-23.
fn rig(rows: &[Row]) -> Rig {
    let cal = MarketCalendar::from_config(&config::load::<CalendarConfig>(&dir()).unwrap());
    let mut day = NaiveDate::from_ymd_opt(2026, 11, 23).unwrap();
    let mut bars = Vec::new();
    for r in rows {
        let close = cal
            .close_time(day, Segment::Equity, InstrumentKind::CashNonFno)
            .unwrap()
            .with_timezone(&chrono_tz::Asia::Kolkata);
        bars.push(Candle::new(close, Interval::Day, r.map(d), 1000, true).unwrap());
        day = cal.next_trading_day(day, Segment::Equity).unwrap();
    }
    let risk = std::fs::read_to_string(dir().join("risk.toml")).unwrap();
    let gate = GateConfig::from_toml_str(&risk).unwrap();
    let limits = gate.effective(&Baseline::none());
    Rig {
        cal,
        cfg: BacktestConfig::load(&dir()).unwrap(),
        charges: config::load::<ChargesConfig>(&dir()).unwrap(),
        gate,
        limits,
        bars,
        product: Product::Delivery,
        warmup: 0,
    }
}

impl Rig {
    fn day(&self, i: usize) -> NaiveDate {
        self.bars[i].close_time().date_naive()
    }

    fn cost(&self) -> CostModel<'_> {
        CostModel::new(&self.charges, HistoryPolicy::Strict, ChargeExchange::Nse)
    }

    fn spec<'a>(&'a self, history: &'a InstrumentHistory) -> RunSpec<'a> {
        RunSpec {
            bars: &self.bars,
            history,
            calendar: &self.cal,
            config: &self.cfg,
            cost: self.cost(),
            limits: &self.limits,
            product: self.product,
            capital: d("100000"),
            slippage_multiplier: d("1"),
            warmup: self.warmup,
            kind: bazaar_core::segment::InstrumentKind::CashNonFno,
        }
    }

    fn regimes(&self) -> Regimes {
        Regimes {
            states: self
                .bars
                .iter()
                .map(|b| RegimeState::unknown(b.close_time(), Fact::new("t", "n/a", "fixture")))
                .collect(),
            rows: RefCell::new(Vec::new()),
        }
    }

    fn try_run(&self, h: &InstrumentHistory, mut s: Fire) -> Result<RunOutput, BacktestError> {
        run(&self.spec(h), &mut s, &self.regimes(), &mut ApproveAll)
    }

    fn run(&self, h: &InstrumentHistory, s: Fire) -> RunOutput {
        self.try_run(h, s).unwrap()
    }
}

/// Records `(tick, lot)` of the instrument row each decision bar was given.
struct Regimes {
    states: Vec<RegimeState>,
    rows: RefCell<Vec<(Decimal, u32)>>,
}

impl RegimeProvider for Regimes {
    fn context<'a>(
        &'a self,
        view: &DataView<'_>,
        instrument: &'a Instrument,
        portfolio: &'a PortfolioView,
        calendar: &'a MarketCalendar,
    ) -> Option<StrategyContext<'a>> {
        self.rows
            .borrow_mut()
            .push((instrument.tick_size, instrument.lot_size));
        let r = self.states.get(view.len() - 1)?;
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

/// Fires once at decision index `at`.
#[derive(Clone, Copy)]
struct Levels {
    low: &'static str,
    high: &'static str,
    stop: &'static str,
    target: &'static str,
}

const HUNDRED: Levels = Levels {
    low: "100",
    high: "101.30",
    stop: "96.20",
    target: "130",
};
const FORTY: Levels = Levels {
    low: "39.50",
    high: "40.50",
    stop: "38.03",
    target: "60",
};

struct Fire {
    meta: StrategyMeta,
    at: Option<usize>,
    levels: Levels,
    exit_on: Option<usize>,
    tighten: Option<(usize, &'static str)>,
    /// Days the signal's bar time is stamped before its bar.
    backdate: u64,
}

fn fire(at: usize, levels: Levels) -> Fire {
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
        at: Some(at),
        levels,
        exit_on: None,
        tighten: None,
        backdate: 0,
    }
}

fn silent() -> Fire {
    Fire {
        at: None,
        ..fire(0, HUNDRED)
    }
}

impl Strategy for Fire {
    fn meta(&self) -> &StrategyMeta {
        &self.meta
    }

    fn on_bar(&mut self, view: &DataView<'_>, _: &StrategyContext<'_>) -> Option<Signal> {
        if self.at != Some(view.len() - 1) {
            return None;
        }
        let at = view.last()?.close_time();
        let l = self.levels;
        let (high, stop, target) = (d(l.high), d(l.stop), d(l.target));
        Some(Signal {
            strategy_id: "fire",
            instrument_token: 7,
            strategy_version: 1,
            params_hash: "h".into(),
            signal_bar_time: at - Days::new(self.backdate),
            entry_low: d(l.low),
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
    ) -> Result<ExitAction, bazaar_strategies::ExitError> {
        if self.exit_on == Some(view.len() - 1) {
            return Ok(ExitAction::Exit("rule".into()));
        }
        if let Some((_, s)) = self.tighten.filter(|(i, _)| *i == view.len() - 1) {
            return Ok(ExitAction::TightenStop(d(s)));
        }
        Ok(ExitAction::Hold)
    }
}

fn snapshot(on: NaiveDate, tick: &str, lot: u32) -> InstrumentSnapshot {
    InstrumentSnapshot {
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
            tick_size: d(tick),
            lot_size: lot,
        },
    }
}

fn history(rows: &[(NaiveDate, &str, u32)]) -> InstrumentHistory {
    InstrumentHistory::new(rows.iter().map(|r| snapshot(r.0, r.1, r.2)).collect()).unwrap()
}

fn one(out: &RunOutput) -> &Trade {
    assert_eq!(out.trades.len(), 1, "{out:?}");
    &out.trades[0]
}

fn qty(t: &Trade) -> Decimal {
    Decimal::from(t.entry.leg.qty.0)
}

/// Quantity the run sizes when one tick and lot apply throughout.
fn sized_qty(r: &Rig, levels: Levels, tick: &str, lot: u32) -> u32 {
    let h = history(&[(r.day(0), tick, lot)]);
    one(&r.run(&h, fire(1, levels))).entry.leg.qty.0
}

// ---------------------------------------------------------------- AC-5

/// Tick 0.05 up to the signal bar, 0.10 from the fill bar: sizing uses the signal date's tick,
/// the fill price, booked stop, mark and stop exit use the later one.
#[test]
fn tick_change_mid_run_uses_as_of_tick() {
    let r = rig(&[LOW, LOW, LOW, ["39.00", "39.20", "37.50", "38.00"], LOW]);
    let h = history(&[(r.day(0), "0.05", 1), (r.day(2), "0.10", 1)]);
    let out = r.run(&h, fire(1, FORTY));
    let t = one(&out);

    let fine = sized_qty(&r, FORTY, "0.05", 1);
    assert_ne!(
        fine,
        sized_qty(&r, FORTY, "0.10", 1),
        "fixture must tell the ticks apart"
    );
    assert_eq!(
        t.entry.leg.qty.0, fine,
        "sized with the signal date's tick (no look-ahead)"
    );

    assert_eq!(t.entry.reference_price.value(), d("40.00"));
    assert_eq!(t.entry.slippage_per_unit, d("0.10"));
    assert_eq!(
        t.entry.leg.price.value(),
        d("40.10"),
        "40.05 means the old tick was used"
    );
    assert_eq!(
        t.risk_inr,
        d("2.10") * qty(t),
        "booked stop is 38.00, not 38.05"
    );

    assert_eq!(t.exit.kind, FillKind::Stop);
    assert_eq!(t.exit.reference_price.value(), d("38.00"));
    assert_eq!(
        t.exit.leg.price.value(),
        d("37.90"),
        "37.95 means the old tick was used"
    );

    let gross = (d("37.90") - d("40.10")) * qty(t);
    let charges = t.entry.charges.total().unwrap() + t.exit.charges.total().unwrap();
    assert_eq!(t.gross_pnl, gross);
    assert_eq!(t.charges.total().unwrap(), charges);
    assert_eq!(t.net_pnl, gross - charges);
    for f in [&t.entry, &t.exit] {
        let mut want = r.cost().charges_excl_dp(&f.leg).unwrap();
        want.dp = f.charges.dp;
        assert_eq!(
            f.charges, want,
            "charged on the slipped price of the as-of tick"
        );
    }
    // Fill bar closes 40.07: marked at 40.10 (the entry price), so only the entry charges show.
    assert_eq!(
        out.equity[2].equity,
        d("100000") - t.entry.charges.total().unwrap()
    );
    assert_eq!(out.equity.last().unwrap().equity, d("100000") + t.net_pnl);
}

#[test]
fn ac5_the_mark_snaps_with_the_tick_of_the_marked_bar() {
    let r = rig(&[LOW, LOW, LOW, LOW, LOW]);
    let h = history(&[(r.day(0), "0.05", 1), (r.day(3), "0.10", 1)]);
    let out = r.run(&h, fire(1, FORTY));
    let t = one(&out);
    assert_eq!(
        t.entry.leg.price.value(),
        d("40.05"),
        "entry before the change: tick 0.05"
    );
    assert_eq!(
        out.equity[3].equity - out.equity[2].equity,
        d("0.05") * qty(t),
        "close 40.07 marks at 40.05 before the change and 40.10 from it"
    );
}

/// Open on tick 0.05; tick 0.50 applies from bar 3, where the exit happens.
fn exit_after_change(bar3: Row, more: bool, s: Fire) -> (Decimal, Decimal, FillKind) {
    let mut rows = vec![FLAT, FLAT, FLAT, bar3];
    if more {
        rows.push(FLAT);
    }
    let r = rig(&rows);
    let h = history(&[(r.day(0), "0.05", 1), (r.day(3), "0.50", 1)]);
    let out = r.run(&h, s);
    let t = one(&out);
    assert_eq!(t.exit.bar_time.date_naive(), r.day(3));
    (
        t.exit.reference_price.value(),
        t.exit.leg.price.value(),
        t.exit.kind,
    )
}

#[test]
fn ac5_a_strategy_exit_at_the_open_uses_the_exit_bar_tick() {
    let s = Fire {
        exit_on: Some(2),
        ..fire(1, HUNDRED)
    };
    let got = exit_after_change(FLAT, true, s);
    assert_eq!(got, (d("100.00"), d("99.50"), FillKind::TimeExit));
}

#[test]
fn ac5_the_end_of_data_close_uses_the_last_bar_tick() {
    let got = exit_after_change(FLAT, false, fire(1, HUNDRED));
    assert_eq!(got, (d("100.00"), d("99.50"), FillKind::TimeExit));
}

#[test]
fn ac5_a_target_is_rounded_and_slipped_with_the_exit_bar_tick() {
    let s = fire(
        1,
        Levels {
            target: "104.20",
            ..HUNDRED
        },
    );
    let got = exit_after_change(["101.00", "106.00", "100.00", "105.00"], true, s);
    assert_eq!(got, (d("104.50"), d("104.00"), FillKind::Target));
}

#[test]
fn ac5_a_tightened_stop_never_uses_a_later_bar_tick() {
    // Tightened to 98.30 at the close of bar 2 (tick 0.05). Snapping it with bar 3's tick (0.50)
    // at the decision would store 98.50 and fill at 98.00.
    let s = Fire {
        tighten: Some((2, "98.30")),
        ..fire(1, HUNDRED)
    };
    let (_, price, kind) = exit_after_change(["99.00", "99.50", "97.00", "98.50"], true, s);
    assert_eq!((price, kind), (d("97.50"), FillKind::Stop));
}

#[test]
fn ac5_a_stop_tightened_after_the_change_snaps_with_the_new_tick() {
    let r = rig(&[
        FLAT,
        FLAT,
        FLAT,
        FLAT,
        ["99.00", "99.50", "97.00", "98.50"],
        FLAT,
    ]);
    let h = history(&[(r.day(0), "0.05", 1), (r.day(3), "0.50", 1)]);
    let s = Fire {
        tighten: Some((3, "98.30")),
        ..fire(1, HUNDRED)
    };
    let out = r.run(&h, s);
    let t = one(&out);
    assert_eq!(t.exit.reference_price.value(), d("98.50"));
    assert_eq!(t.exit.leg.price.value(), d("98.00"));
}

/// Stop 38.05 booked under tick 0.05, tick 0.10 from bar 3: it still triggers at 38.05 (a low of
/// exactly 38.05) and the sell fill rounds down on the new grid.
#[test]
fn ac5_a_held_stop_triggers_at_its_stored_level_after_a_tick_change() {
    let r = rig(&[LOW, LOW, LOW, ["39.00", "39.20", "38.05", "39.00"], LOW]);
    let h = history(&[(r.day(0), "0.05", 1), (r.day(3), "0.10", 1)]);
    // On the 0.05 grid, off the 0.10 grid.
    let levels = Levels {
        stop: "38.05",
        ..FORTY
    };
    let out = r.run(&h, fire(1, levels));
    let t = one(&out);
    assert_eq!(t.risk_inr, d("2.00") * qty(t), "booked 40.05 against 38.05");
    assert_eq!(t.exit.kind, FillKind::Stop);
    assert_eq!(t.exit.bar_time.date_naive(), r.day(3));
    assert_eq!(t.exit.leg.price.value(), d("37.90"));
}

#[test]
fn ac5_the_intraday_square_off_uses_the_bar_tick() {
    let mut r = rig(&[FLAT, FLAT, FLAT, FLAT]);
    r.product = Product::Intraday;
    let h = history(&[(r.day(0), "0.05", 1), (r.day(2), "0.50", 1)]);
    let out = r.run(&h, fire(1, HUNDRED));
    let t = one(&out);
    assert_eq!(t.entry.leg.price.value(), d("100.50"));
    assert_eq!(t.exit.reference_price.value(), d("100.00"));
    assert_eq!(t.exit.leg.price.value(), d("99.50"));
}

#[test]
fn ac5_sizing_uses_the_lot_in_force_on_the_signal_date() {
    let r = rig(&[FLAT, FLAT, FLAT, FLAT]);
    let h = history(&[(r.day(0), "0.05", 1), (r.day(1), "0.05", 50)]);
    let got = one(&r.run(&h, fire(1, HUNDRED))).entry.leg.qty.0;
    assert_eq!(got, sized_qty(&r, HUNDRED, "0.05", 50));
    assert_ne!(got, sized_qty(&r, HUNDRED, "0.05", 1));
    assert_eq!(got % 50, 0);
}

#[test]
fn ac5_the_strategy_context_gets_the_row_of_the_decision_bar() {
    let r = rig(&[FLAT; 6]);
    let h = history(&[(r.day(0), "0.05", 1), (r.day(3), "0.50", 25)]);
    let regimes = r.regimes();
    run(&r.spec(&h), &mut silent(), &regimes, &mut ApproveAll).unwrap();
    let (old, new) = ((d("0.05"), 1), (d("0.50"), 25));
    assert_eq!(*regimes.rows.borrow(), vec![old, old, old, new, new]);
}

#[test]
fn provenance_lists_only_snapshot_dates_used() {
    let r = rig(&[FLAT; 6]);
    let superseded = r.day(0).checked_sub_days(Days::new(30)).unwrap();
    let unused = r.day(5).checked_add_days(Days::new(30)).unwrap();
    let h = history(&[
        (superseded, "0.05", 1),
        (r.day(0), "0.05", 1),
        (r.day(3), "0.50", 1),
        (unused, "0.05", 1),
    ]);
    let out = r.run(&h, fire(1, HUNDRED));
    assert_eq!(out.snapshot_dates, vec![r.day(0), r.day(3)]);

    // A row only warm-up bars could have read is not "used".
    let mut warm = rig(&[FLAT; 6]);
    warm.warmup = 3;
    let h2 = history(&[(warm.day(0), "0.05", 1), (warm.day(3), "0.50", 1)]);
    assert_eq!(warm.run(&h2, silent()).snapshot_dates, vec![warm.day(3)]);

    // Provenance carries them, sorted, without repeats (pooled runs concatenate them).
    let legs = out.trades.iter().flat_map(|t| [&t.entry.leg, &t.exit.leg]);
    let dates = [r.day(3), r.day(0), r.day(3)];
    let p = build(&ProvenanceInputs {
        config_files: &[],
        charges: &r.charges,
        data_from: r.day(0),
        data_to: r.day(5),
        universe: &["ABC".to_owned()],
        parameter_sets: &[],
        trials: &r.cfg.trials,
        kind: RunKind::Plain,
        charges_used: ChargesEvidence::from_legs(&r.cost(), legs).unwrap(),
        snapshot_dates: &dates,
    })
    .unwrap();
    assert_eq!(p.snapshot_dates, vec![r.day(0), r.day(3)]);
}

// ---------------------------------------------------------------- AC-6

fn missing(on: NaiveDate, first: NaiveDate) -> BacktestError {
    BacktestError::NoInstrumentSnapshot {
        symbol: "ABC".into(),
        on,
        first: Some(first),
    }
}

#[test]
fn decision_before_first_snapshot_fails_whole_run() {
    for warmup in [0, 1] {
        let mut r = rig(&[FLAT; 6]);
        r.warmup = warmup;
        // Every bar after `warmup` has a snapshot and would trade: still no result at all.
        let first = r.day(warmup + 1);
        let h = history(&[(first, "0.05", 1)]);
        let text = missing(r.day(warmup), first).to_string();
        assert!(text.contains(&r.day(warmup).to_string()), "{text}");
        assert!(text.contains(&first.to_string()), "{text}");
        let want = Err(missing(r.day(warmup), first));
        assert_eq!(r.try_run(&h, fire(warmup + 2, HUNDRED)), want);
        // A decision bar is any bar the engine decides on, with or without a signal.
        assert_eq!(r.try_run(&h, silent()), want);
    }
}

#[test]
fn ac6_warmup_bars_need_no_snapshot() {
    let mut r = rig(&[FLAT; 6]);
    r.warmup = 2;
    let exact = r.run(&history(&[(r.day(2), "0.05", 1)]), fire(2, HUNDRED));
    let early = r.run(&history(&[(r.day(0), "0.05", 1)]), fire(2, HUNDRED));
    one(&exact);
    assert_eq!(exact.trades, early.trades);
    assert_eq!(exact.equity, early.equity);

    // All bars are warm-up: nothing is decided, so no snapshot is needed.
    r.warmup = r.bars.len();
    let late = r.day(5).checked_add_days(Days::new(30)).unwrap();
    let out = r.run(&history(&[(late, "0.05", 1)]), fire(2, HUNDRED));
    assert!(out.trades.is_empty() && out.equity.is_empty());
}

fn quiet(_: NaiveDate) -> EventFlags {
    EventFlags {
        results_window: Tri::Known(false),
        policy_day: Tri::Known(false),
        option_on_own_expiry: Tri::Known(false),
    }
}

fn gate_env() -> GateEnv<'static> {
    GateEnv {
        evidence: EvidenceInputs {
            oos_trades: Tri::Known(200),
            profit_factor: Tri::Known(d("3")),
            expectancy_r: Tri::Known(d("1")),
            walk_forward_pass: Tri::Known(true),
            cost_basis: Tri::Known(CostBasis::Dated),
            instrument_basis: Tri::Known(bazaar_risk::rules::inputs::InstrumentBasis::AsOf),
        },
        sector: "IT".into(),
        events: &quiet,
    }
}

#[test]
fn ac6_a_gated_run_fails_with_the_missing_snapshot_not_a_rejection() {
    let r = rig(&[FLAT; 5]);
    let first = r.day(2);
    let h = history(&[(first, "0.05", 1)]);
    let spec = r.spec(&h);
    let got = GatePolicy::new(&spec, &r.gate, gate_env())
        .and_then(|mut p| run(&spec, &mut fire(1, HUNDRED), &r.regimes(), &mut p));
    assert_eq!(got, Err(missing(r.day(0), first)));
}

#[test]
fn ac6_a_stress_run_fails_whole() {
    let r = rig(&[FLAT; 5]);
    let first = r.day(2);
    let h = history(&[(first, "0.05", 1)]);
    let got = run_with_stress(&r.spec(&h), &mut || RunParts {
        strategy: Box::new(fire(3, HUNDRED)),
        regimes: Box::new(r.regimes()),
        policy: Box::new(ApproveAll),
    });
    assert_eq!(got, Err(missing(r.day(0), first)));
}

// ---------------------------------------------------------------- AC-37

/// A lot (above 1, below `q`) that does not divide `q`, so a resize would be possible.
fn non_divisor(q: u32) -> u32 {
    [7, 11, 13, 17]
        .into_iter()
        .find(|l| !q.is_multiple_of(*l) && *l < q)
        .unwrap()
}

#[test]
fn lot_revision_between_decision_and_fill() {
    let r = rig(&[FLAT; 6]);
    // Control: without the revision the same signal fills (not stale, gapped or unsized).
    let q = sized_qty(&r, HUNDRED, "0.05", 1);
    // The lot goes back to 1 a bar later: the skipped order is not retried.
    let h = history(&[
        (r.day(0), "0.05", 1),
        (r.day(2), "0.05", non_divisor(q)),
        (r.day(3), "0.05", 1),
    ]);
    let out = r.run(&h, fire(1, HUNDRED));
    assert!(
        out.trades.is_empty(),
        "never filled, never resized: {out:?}"
    );
    assert_eq!(out.skipped, 1);
    assert_eq!(out.lot_skips.len(), 1);
    let skip = &out.lot_skips[0];
    assert_eq!((skip.signal_date, skip.fill_date), (r.day(1), r.day(2)));
    let text = skip.to_string();
    assert!(text.contains("lot changed"), "{text}");
    assert!(text.contains(&r.day(1).to_string()), "{text}");
    assert!(text.contains(&r.day(2).to_string()), "{text}");
    assert_eq!(out.equity.len(), r.bars.len());
    assert!(
        out.equity.iter().all(|p| p.equity == d("100000")),
        "no position, charge or cash movement"
    );
}

#[test]
fn ac37_a_quantity_that_divides_the_new_lot_fills_unchanged() {
    let r = rig(&[FLAT; 5]);
    let q50 = sized_qty(&r, HUNDRED, "0.05", 50);
    let q1 = sized_qty(&r, HUNDRED, "0.05", 1);
    assert_ne!(q50, q1);
    // (lot at T, lot at T+1, expected quantity): the rule is divisibility, not equality of lots,
    // and a smaller lot never tops the order up.
    for (at_t, at_fill, want) in [(1, q1, q1), (50, 25, q50), (50, 1, q50)] {
        let h = history(&[(r.day(0), "0.05", at_t), (r.day(2), "0.05", at_fill)]);
        let out = r.run(&h, fire(1, HUNDRED));
        assert_eq!(one(&out).entry.leg.qty.0, want, "lot {at_t} to {at_fill}");
        assert_eq!(out.lot_skips, []);
        assert_eq!(out.skipped, 0);
    }
}

#[test]
fn ac37_a_filled_order_keeps_its_quantity_and_takes_the_fill_bar_tick() {
    let r = rig(&[LOW; 5]);
    let q = sized_qty(&r, FORTY, "0.05", 50);
    let h = history(&[(r.day(0), "0.05", 50), (r.day(2), "0.10", 25)]);
    let out = r.run(&h, fire(1, FORTY));
    let t = one(&out);
    assert_eq!(t.entry.leg.qty.0, q);
    assert_eq!(t.entry.leg.price.value(), d("40.10"));
    // Initial risk and R use the snapped fill-bar prices (40.10 against 38.00). Tech-lead ruling
    // until the owner decides on a risk re-check at fill: that rule would change this test.
    assert_eq!(t.risk_inr, d("2.10") * qty(t));
    assert_eq!(out.lot_skips, []);
}

#[test]
fn ac37_an_open_position_still_exits_after_a_lot_revision() {
    let r = rig(&[FLAT; 5]);
    let q = sized_qty(&r, HUNDRED, "0.05", 1);
    let h = history(&[(r.day(0), "0.05", 1), (r.day(3), "0.05", non_divisor(q))]);
    let out = r.run(&h, fire(1, HUNDRED));
    let t = one(&out);
    assert_eq!((t.entry.leg.qty.0, t.exit.leg.qty.0), (q, q));
    assert_eq!(out.skipped, 0);
    assert_eq!(t.gross_pnl, (d("100.00") - d("100.20")) * qty(t));
    assert!(
        out.lot_skips.is_empty(),
        "the entry re-check never traps a position"
    );
}

fn gated(r: &Rig, h: &InstrumentHistory) -> (RunOutput, u32, Vec<String>) {
    let spec = r.spec(h);
    let mut p = GatePolicy::new(&spec, &r.gate, gate_env()).unwrap();
    let out = run(&spec, &mut fire(1, HUNDRED), &r.regimes(), &mut p).unwrap();
    let why = p
        .rejections()
        .iter()
        .flat_map(|x| x.reasons.clone())
        .collect();
    (out, p.approved(), why)
}

#[test]
fn ac37_the_gate_judges_at_the_signal_date_and_the_fill_rechecks_the_lot() {
    let r = rig(&[FLAT; 5]);
    let q = sized_qty(&r, HUNDRED, "0.05", 1);
    let h = history(&[(r.day(0), "0.05", 1), (r.day(2), "0.05", non_divisor(q))]);
    let (out, approved, why) = gated(&r, &h);
    // The gate must not see the later lot: it approves; the fill-date re-check skips.
    assert_eq!((approved, why), (1, Vec::<String>::new()));
    assert_eq!(out.trades, []);
    assert_eq!((out.skipped, out.lot_skips.len()), (1, 1));
}

#[test]
fn ac5_gate_judges_with_signal_date_lot_and_tick() {
    let r = rig(&[FLAT; 5]);
    // Lot and tick both change before the signal, in each direction. A gate still reading the
    // first row would refuse the quantity or the price.
    for (first, now) in [(("0.50", 50), ("0.05", 1)), (("0.05", 1), ("0.50", 50))] {
        let h = history(&[(r.day(0), first.0, first.1), (r.day(1), now.0, now.1)]);
        let want = sized_qty(&r, HUNDRED, now.0, now.1);
        assert_ne!(want, sized_qty(&r, HUNDRED, first.0, first.1));
        let (out, approved, why) = gated(&r, &h);
        assert_eq!((approved, why), (1, Vec::<String>::new()));
        assert_eq!(one(&out).entry.leg.qty.0, want);
    }
}

// ---------------------------------------------------------------- AC-38

#[test]
fn ac4_zero_lot_or_tick_is_refused_naming_the_date() {
    let day = |n| NaiveDate::from_ymd_opt(2026, 1, n).unwrap();
    let cases = [
        ("0.05", 0, "lot size is zero"),
        ("0", 1, "tick size is not positive"),
        ("-0.05", 1, "tick size is not positive"),
    ];
    for (tick, lot, reason) in cases {
        let bad = snapshot(day(20), tick, lot);
        let want = BacktestError::InconsistentSnapshots {
            on: day(20),
            reason: reason.to_owned(),
        };
        assert!(want.to_string().contains("2026-01-20"));
        // Between two good rows, after one, before one, and alone through `single`.
        let three = vec![
            snapshot(day(10), "0.05", 1),
            bad.clone(),
            snapshot(day(25), "0.05", 1),
        ];
        assert_eq!(InstrumentHistory::new(three).unwrap_err(), want);
        for other in [day(10), day(25)] {
            let list = vec![snapshot(other, "0.05", 1), bad.clone()];
            assert_eq!(InstrumentHistory::new(list).unwrap_err(), want);
        }
        assert_eq!(InstrumentHistory::new(vec![bad.clone()]).unwrap_err(), want);
        assert_eq!(InstrumentHistory::single(bad).unwrap_err(), want);
    }
}

#[test]
fn ac38_the_empty_list_has_one_variant_and_message() {
    assert_eq!(
        InstrumentHistory::new(vec![]).unwrap_err(),
        BacktestError::Invalid("instrument history needs at least one snapshot".into())
    );
}

#[test]
fn ac38_single_builds_a_strict_one_row_history() {
    let on = NaiveDate::from_ymd_opt(2026, 1, 10).unwrap();
    let h = InstrumentHistory::single(snapshot(on, "0.05", 25)).unwrap();
    assert_eq!(h.as_of(on).unwrap().lot_size, 25);
    let before = on.pred_opt().unwrap();
    assert_eq!(h.as_of(before).unwrap_err(), missing(before, on));
}

// ---------------------------------------------------------------- PR 268 findings

/// Stop 38.05 is on the signal bar's 0.05 grid and off the fill bar's 0.10 grid: the order rests
/// at 38.00, so risk and R are booked against 38.00, not the nearest tick 38.10.
#[test]
fn ac37_booked_risk_uses_the_resting_stop_when_the_fill_tick_moves_it_off_grid() {
    let r = rig(&[LOW, LOW, LOW, ["39.00", "39.20", "37.50", "38.00"], LOW]);
    let h = history(&[(r.day(0), "0.05", 1), (r.day(2), "0.10", 1)]);
    let levels = Levels {
        stop: "38.05",
        ..FORTY
    };
    let out = r.run(&h, fire(1, levels));
    let t = one(&out);
    assert_eq!(t.entry.leg.price.value(), d("40.10"));
    assert_eq!(t.exit.kind, FillKind::Stop);
    assert_eq!(t.exit.reference_price.value(), d("38.00"));
    assert_eq!(t.risk_inr, d("2.10") * qty(t));
    // R is stored to 4 places.
    assert_eq!(t.r_multiple, Some((t.net_pnl / t.risk_inr).round_dp(4)));
}

#[test]
fn ac5_risk_uses_the_resting_trigger_after_a_tick_change() {
    ac37_booked_risk_uses_the_resting_stop_when_the_fill_tick_moves_it_off_grid();
}

#[test]
fn a_signal_not_stamped_with_the_decision_bar_is_refused() {
    let r = rig(&[LOW; 5]);
    let h = history(&[(r.day(0), "0.05", 1)]);
    let stale = Fire {
        backdate: 1,
        ..fire(1, FORTY)
    };
    assert_eq!(
        r.try_run(&h, stale),
        Err(BacktestError::Invalid(
            "signal bar time is not the decision bar".into()
        ))
    );
}

// ---------------------------------------------------------------- F9E s17a AC-59

#[test]
fn ac59_an_approximate_backtest_trades_as_a_dated_one_and_unknown_is_rejected() {
    let r = rig(&[FLAT; 5]);
    let h = history(&[(r.day(0), "0.05", 1)]);
    let spec = r.spec(&h);
    let with_basis = |basis| {
        let mut env = gate_env();
        env.evidence.cost_basis = basis;
        let mut p = GatePolicy::new(&spec, &r.gate, env).unwrap();
        let out = run(&spec, &mut fire(1, HUNDRED), &r.regimes(), &mut p).unwrap();
        (out, p.rejections().to_vec())
    };
    let (dated, none) = with_basis(Tri::Known(CostBasis::Dated));
    assert!(!dated.trades.is_empty() && none.is_empty(), "{none:?}");
    // The backtest gate is not live, so Approximate changes no number.
    let (approx, none) = with_basis(Tri::Known(CostBasis::Approximate));
    assert!(none.is_empty(), "{none:?}");
    assert_eq!(approx.trades, dated.trades);
    assert_eq!(approx.equity, dated.equity);

    let (unknown, refused) = with_basis(Tri::Unknown);
    assert_eq!(unknown.trades, []);
    assert_eq!(refused[0].rules, [bazaar_risk::verdict::RuleId::G01]);
    assert!(
        refused[0]
            .reasons
            .iter()
            .any(|x| x.contains("cost basis unknown")),
        "{refused:?}"
    );
}
