//! F9E s17a AC-28..AC-30 at scan: the source's cost basis reaches G01 through the scanner.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use bazaar_core::clock::Clock;
use bazaar_core::config::{self, ScannerConfig, StrategiesConfig};
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_regime::{Fact, RegimeState};
use bazaar_risk::baseline::{BaselineError, LimitsBaseline};
use bazaar_risk::config::{Baseline, GateConfig};
use bazaar_risk::gate::{CostModel, Gate, ModeEvidence};
use bazaar_risk::rules::exposure::ExposureInputs;
use bazaar_risk::rules::inputs::{
    CostBasis, DataInputs, EventFlags, EvidenceInputs, InstrumentBasis, MarginInputs,
};
use bazaar_risk::snapshot::PortfolioSnapshot;
use bazaar_risk::types::{Side, Tri};
use bazaar_risk::verdict::RuleId;
use bazaar_scanner::{
    AssembleCx, BlockReason, Candidate, Components, ContextUnavailable, Evidence,
    GateContextSource, Hit, ScanGateContext, ScanResult, Scored, assemble,
};
use bazaar_strategies::{ExitPlan, Signal};
use chrono::{DateTime, NaiveDate, TimeZone};
use chrono_tz::{Asia::Kolkata, Tz};
use rust_decimal::Decimal;

const TEXT: &str = include_str!("../../../fixtures/config/risk.toml");

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn now() -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(2026, 11, 19, 11, 0, 0).unwrap()
}

struct At;
impl Clock for At {
    fn now_ist(&self) -> DateTime<Tz> {
        now()
    }
}

struct Store;
impl LimitsBaseline for Store {
    fn read(&self) -> Result<Baseline, BaselineError> {
        Ok(Baseline::none())
    }
}

#[derive(Debug)]
struct Flat;
impl CostModel for Flat {
    fn cost(&self, _s: Side, _q: u32, _p: Decimal) -> Tri<Decimal> {
        Tri::Known(d("20"))
    }
}

fn snap() -> PortfolioSnapshot {
    let mut s = PortfolioSnapshot::unknown();
    s.as_of = Tri::Known(now());
    s.positions = Tri::Known(vec![]);
    s.consecutive_losses = Tri::Known(0);
    s.day_pnl = Tri::Known(Decimal::ZERO);
    s.week_pnl = Tri::Known(Decimal::ZERO);
    s.week_start = Tri::Known(NaiveDate::from_ymd_opt(2026, 11, 16).unwrap());
    s.entries_today = Tri::Known(0);
    s.orders_last_minute = Tri::Known(0);
    s.orders_today = Tri::Known(0);
    s.overrides_today = Tri::Known(0);
    s.overrides_week = Tri::Known(0);
    s.kill_switch = Tri::Known(false);
    s.charges_buffer = Tri::Known(d("20"));
    s.starting_cash = Tri::Known(d("100000"));
    s.realised_pnl = Tri::Known(Decimal::ZERO);
    s.equity_mtm = Tri::Known(d("100000"));
    s.marks = Tri::Known(vec![]);
    s.last_losing_exits = Tri::Known(vec![]);
    s
}

/// What the source claims; the scanner replaces the trade figures with its own.
fn data(basis: Tri<CostBasis>, instrument: Tri<InstrumentBasis>) -> DataInputs {
    DataInputs {
        inputs_as_of: Tri::Known(now()),
        evidence: EvidenceInputs {
            oos_trades: Tri::Known(999),
            profit_factor: Tri::Known(d("2")),
            expectancy_r: Tri::Known(d("0.3")),
            walk_forward_pass: Tri::Known(true),
            cost_basis: basis,
            instrument_basis: instrument,
        },
        ban_list: Tri::Unknown,
        stock_fno_underlying: Tri::Known(None),
        events: EventFlags {
            results_window: Tri::Known(false),
            policy_day: Tri::Known(false),
            option_on_own_expiry: Tri::Known(false),
        },
        quote_at: Tri::Known(now()),
        session_open: Tri::Known(true),
        margin: MarginInputs {
            qty: 0,
            required: Tri::Unknown,
            available: Tri::Known(d("250000")),
        },
    }
}

fn exposure() -> ExposureInputs {
    let end = now().date_naive();
    let series: Vec<(NaiveDate, Decimal)> = (0..100u32)
        .map(|i| {
            let day = end - chrono::Duration::days(i64::from(99 - i));
            (day, Decimal::new(i64::from(i % 7) - 3, 3))
        })
        .collect();
    ExposureInputs {
        sectors: BTreeMap::from([("AAA".to_owned(), "IT".to_owned())]),
        returns: BTreeMap::from([("AAA".to_owned(), series)]),
    }
}

fn scanner_cfg() -> ScannerConfig {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
    let c: StrategiesConfig = config::load(&dir).unwrap();
    c.scanner.unwrap()
}

struct Source(Tri<bool>, Tri<CostBasis>, Tri<InstrumentBasis>);
impl GateContextSource for Source {
    fn context(&self) -> Result<ScanGateContext, ContextUnavailable> {
        let cfg = GateConfig::from_toml_str(TEXT).unwrap();
        let limits = bazaar_risk::baseline::rule_ctx(&cfg, &Store, now())
            .unwrap()
            .limits;
        let mode = ModeEvidence {
            approval: None,
            compliance_fresh: Tri::Known(false),
            readiness_report: Tri::Known(false),
            owner_opt_in: Tri::Known(false),
            live: self.0,
        };
        Ok(ScanGateContext::new(
            snap(),
            limits,
            Box::new(Flat),
            mode,
            BTreeMap::from([(1, d("500"))]),
            Some(exposure()),
        ))
    }
    fn data_for(&self, _: &Instrument, _: &Hit) -> Result<DataInputs, ContextUnavailable> {
        Ok(data(self.1, self.2))
    }
}

/// One idea on AAA whose own scored evidence clears the bar.
fn scored() -> Scored {
    let fact = || Fact::new("fit", "x", "y");
    let hit = Hit {
        family: "trend".into(),
        signal: Signal {
            strategy_id: "s1",
            instrument_token: 1,
            strategy_version: 1,
            params_hash: "h".into(),
            signal_bar_time: now() - chrono::Duration::hours(20),
            entry_low: d("499.98"),
            entry_high: d("500.02"),
            stop: d("489.97"),
            targets: vec![d("520.03")],
            risk_per_share: d("10.05"),
            reference_rr: d("2"),
            exit_plan: ExitPlan {
                time_stop_bars: 10,
                rule_text: "t".into(),
            },
            facts: vec![],
            valid_until: now(),
        },
        fit: bazaar_regime::Fit::Allowed(fact()),
        penalty_weight: 0.5,
        merged_ids: vec![],
    };
    let r = RegimeState::unknown(now(), fact());
    Scored {
        candidate: Candidate {
            instrument: Instrument {
                instrument_token: 1,
                exchange_token: 1,
                tradingsymbol: "AAA".into(),
                name: "AAA".into(),
                exchange: Exchange::Nse,
                instrument_type: InstrumentType::Equity,
                segment: "NSE".into(),
                expiry: None,
                strike: None,
                tick_size: d("0.05"),
                lot_size: 1,
            },
            hits: vec![hit],
            market_regime: r.clone(),
            stock_regime: r,
            median_traded_value: d("1000000000"),
        },
        components: Components {
            confluence: 0.5,
            regime_fit: 1.0,
            liquidity: 1.0,
            evidence: 0.0,
            event_penalty: 0.0,
        },
        raw_score: 80,
        score: 80,
        low_evidence: false,
        evidence: Some(Evidence {
            trades: 50,
            win_rate: 0.5,
            profit_factor: 2.0,
            avg_r: 0.3,
            max_drawdown_pct: 5.0,
            period: "2021 to 2025".into(),
            costs_applied: true,
            out_of_sample: true,
        }),
        warnings: vec![],
    }
}

fn scan(live: Tri<bool>, basis: Tri<CostBasis>) -> ScanResult {
    scan_with(live, basis, Tri::Known(InstrumentBasis::AsOf))
}

fn scan_with(
    live: Tri<bool>,
    basis: Tri<CostBasis>,
    instrument: Tri<InstrumentBasis>,
) -> ScanResult {
    let gc = GateConfig::from_toml_str(TEXT).unwrap();
    let gate = Gate::new(&gc, &Store, &At);
    let sc = scanner_cfg();
    let src = Source(live, basis, instrument);
    let cx = AssembleCx {
        cfg: &sc,
        gate: &gate,
        source: &src,
        now: now(),
        families_total: 4,
    };
    assemble(&[scored()], vec![], &cx)
}

/// True when the one idea was blocked with G01 as a HARD failure (never a paper override).
fn g01_hard(r: &ScanResult) -> bool {
    matches!(
        r.blocked().first().map(|b| &b.reason),
        Some(BlockReason::GateHardFail(v)) if v.contains(&RuleId::G01)
    )
}

#[test]
fn ac29_a_scan_refuses_approximate_costs_unless_known_paper() {
    let approx = Tri::Known(CostBasis::Approximate);
    for live in [Tri::Known(true), Tri::Unknown] {
        let r = scan(live, approx);
        assert!(r.ideas().is_empty() && g01_hard(&r), "{:?}", r.blocked());
    }
    let r = scan(Tri::Known(false), approx);
    assert_eq!(r.ideas().len(), 1, "{:?}", r.blocked());
    assert_eq!(r.ideas()[0].gate().hard_failures, []);
    assert_eq!(r.ideas()[0].gate().paper_only, []);
}

#[test]
fn ac28_a_scan_with_an_unknown_cost_basis_is_refused() {
    let r = scan(Tri::Known(false), Tri::Unknown);
    assert!(r.ideas().is_empty() && g01_hard(&r), "{:?}", r.blocked());
}

/// F9E s17a3 AC-83: the overlay keeps the SOURCE's instrument basis next to the scanner's own
/// figures (never `AsOf` made up, never dropped): Approximate or Unknown from the source refuses a
/// live or unknown-mode idea with G01 as a hard failure; `AsOf` from the source does not.
#[test]
fn overlay_carries_source_instrument_basis() {
    let dated = Tri::Known(CostBasis::Dated);
    for bad in [Tri::Known(InstrumentBasis::Approximate), Tri::Unknown] {
        for live in [Tri::Known(true), Tri::Unknown] {
            let r = scan_with(live, dated, bad);
            assert!(
                r.ideas().is_empty() && g01_hard(&r),
                "{bad:?} {live:?}: {:?}",
                r.blocked()
            );
        }
        // Known paper with the same bad basis still passes G01 at scan.
        let r = scan_with(Tri::Known(false), dated, bad);
        assert_eq!(r.ideas().len(), 1, "{bad:?}: {:?}", r.blocked());
        assert_eq!(r.ideas()[0].gate().hard_failures, []);
    }
    let asof = Tri::Known(InstrumentBasis::AsOf);
    let ok = scan_with(Tri::Known(false), dated, asof);
    assert_eq!(ok.ideas().len(), 1, "{:?}", ok.blocked());
    // With AsOf, G01 is never among the hard failures, whatever else blocks a live idea.
    for live in [Tri::Known(true), Tri::Unknown] {
        let r = scan_with(live, dated, asof);
        assert!(!g01_hard(&r), "{live:?}: {:?}", r.blocked());
    }
}
