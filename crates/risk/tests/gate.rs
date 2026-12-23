//! Gate core tests: order, fail-closed paths, reference price, mode inputs, override through the gate.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use bazaar_core::clock::Clock;
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::money::Qty;
use bazaar_risk::baseline::{BaselineError, LimitsBaseline};
use bazaar_risk::config::{Baseline, GateConfig};
use bazaar_risk::gate::{
    CostModel, Evaluation, Gate, GateInputs, GateReject, ModeEvidence, live_trading_compiled,
};
use bazaar_risk::override_::{
    IntentDigest, OverrideChallenge, OverrideError, OverrideRequest, ReasonType, evaluate,
};
use bazaar_risk::rules::behaviour::EntryZone;
use bazaar_risk::rules::exposure::ExposureInputs;
use bazaar_risk::rules::inputs::{
    CostBasis, DataInputs, EventFlags, EvidenceInputs, InstrumentBasis, MarginInputs,
};
use bazaar_risk::snapshot::{Mark, PortfolioSnapshot, Position};
use bazaar_risk::types::{OrderIntent, Side, Tri};
use bazaar_risk::verdict::{GateVerdict, RuleId, RuleResult};
use chrono::{DateTime, Duration, NaiveDate, TimeZone};
use chrono_tz::{Asia::Kolkata, Tz};
use rust_decimal::Decimal;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};

const TEXT: &str = include_str!("../../../fixtures/config/risk.toml");

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn now() -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(2026, 11, 19, 11, 0, 0).unwrap()
}

/// Counts reads so a test can prove the gate reads the clock once.
struct CountingClock(AtomicU32);
impl Clock for CountingClock {
    fn now_ist(&self) -> DateTime<Tz> {
        let n = self.0.fetch_add(1, Ordering::SeqCst);
        now() + Duration::seconds(i64::from(n))
    }
}

struct At(DateTime<Tz>);
impl Clock for At {
    fn now_ist(&self) -> DateTime<Tz> {
        self.0
    }
}

struct Store(Result<Baseline, BaselineError>);
impl LimitsBaseline for Store {
    fn read(&self) -> Result<Baseline, BaselineError> {
        self.0.clone()
    }
}

fn intent(side: Side, qty: u32) -> OrderIntent {
    OrderIntent {
        symbol: "ABC".into(),
        side,
        qty: Qty(qty),
        price: d("500"),
        stop: Some(d("490")),
        new_stop: None,
        lot_size: 1,
        tick_size: d("0.05"),
    }
}

fn instrument() -> Instrument {
    Instrument {
        instrument_token: 1,
        exchange_token: 1,
        tradingsymbol: "ABC".into(),
        name: "ABC".into(),
        exchange: Exchange::Nse,
        instrument_type: InstrumentType::Equity,
        segment: "NSE".into(),
        expiry: None,
        strike: None,
        tick_size: d("0.05"),
        lot_size: 1,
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
    s.starting_cash = Tri::Known(d("250000"));
    s.realised_pnl = Tri::Known(Decimal::ZERO);
    s.equity_mtm = Tri::Known(d("250000"));
    s.marks = Tri::Known(vec![]);
    s.last_losing_exits = Tri::Known(vec![]);
    s
}

fn held_long(qty: u32) -> Position {
    Position {
        symbol: "ABC".into(),
        side: Side::Buy,
        qty,
        stop: Tri::Known(d("490")),
        risk_price: Tri::Known(d("500")),
        avg_cost: Tri::Known(d("500")),
    }
}

fn data(oos: u32) -> DataInputs {
    DataInputs {
        inputs_as_of: Tri::Known(now()),
        evidence: EvidenceInputs {
            oos_trades: Tri::Known(oos),
            profit_factor: Tri::Known(d("2")),
            expectancy_r: Tri::Known(d("0.3")),
            walk_forward_pass: Tri::Known(true),
            cost_basis: Tri::Known(CostBasis::Dated),
            instrument_basis: Tri::Known(InstrumentBasis::AsOf),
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
            qty: 10,
            required: Tri::Known(d("5000")),
            available: Tri::Known(d("250000")),
        },
    }
}

fn series(end: NaiveDate) -> Vec<(NaiveDate, Decimal)> {
    (0..100u32)
        .map(|i| {
            let day = end - Duration::days(i64::from(99 - i));
            (day, Decimal::new(i64::from(i % 7) - 3, 3))
        })
        .collect()
}

fn exposure(end: NaiveDate) -> ExposureInputs {
    ExposureInputs {
        sectors: BTreeMap::from([("ABC".to_string(), "IT".to_string())]),
        returns: BTreeMap::from([("ABC".to_string(), series(end))]),
    }
}

fn mode_evidence(approval: Option<IntentDigest>) -> ModeEvidence {
    ModeEvidence {
        approval,
        compliance_fresh: Tri::Known(false),
        readiness_report: Tri::Known(false),
        owner_opt_in: Tri::Known(false),
        live: Tri::Known(false),
    }
}

/// Fake F9 cost: `base + per * qty`.
#[derive(Debug)]
struct Linear(Decimal, Decimal);
impl CostModel for Linear {
    fn cost(&self, _side: Side, qty: u32, _price: Decimal) -> Tri<Decimal> {
        Tri::Known(self.0 + self.1 * Decimal::from(qty))
    }
}

struct Rig {
    cfg: GateConfig,
    data: DataInputs,
    inst: Instrument,
    mode: ModeEvidence,
    exposure: ExposureInputs,
    live: Tri<Decimal>,
    drop_inst: bool,
    drop_exposure: bool,
    cost: Linear,
}

impl Rig {
    fn new(text: &str) -> Self {
        Self {
            cfg: GateConfig::from_toml_str(text).unwrap(),
            data: data(50),
            inst: instrument(),
            mode: mode_evidence(None),
            exposure: exposure(now().date_naive()),
            live: Tri::Known(d("500")),
            drop_inst: false,
            drop_exposure: false,
            cost: Linear(d("20"), Decimal::ZERO),
        }
    }

    fn run(
        &self,
        store: &Store,
        clock: &dyn Clock,
        i: &OrderIntent,
        s: &PortfolioSnapshot,
    ) -> Result<Evaluation, GateReject> {
        let inputs = GateInputs {
            cost: &self.cost,
            data: &self.data,
            instrument: (!self.drop_inst).then_some(&self.inst),
            defined_max_loss: None,
            mode: &self.mode,
            entry_zone: Tri::Known(EntryZone {
                low: d("499"),
                high: d("501"),
            }),
            live_price: self.live,
            exposure: (!self.drop_exposure).then_some(&self.exposure),
        };
        Gate::new(&self.cfg, store, clock).evaluate(i, s, &inputs)
    }

    fn eval(&self, i: &OrderIntent, s: &PortfolioSnapshot) -> Evaluation {
        self.run(&Store(Ok(Baseline::none())), &At(now()), i, s)
            .unwrap()
    }
}

fn failed(e: &Evaluation) -> Vec<RuleId> {
    e.verdict()
        .failures()
        .map(bazaar_risk::verdict::RuleResult::rule)
        .collect()
}

#[test]
fn clean_entry_passes_every_rule_in_order_and_is_deterministic() {
    let rig = Rig::new(TEXT);
    let (i, s) = (intent(Side::Buy, 10), snap());
    let a = rig.eval(&i, &s);
    assert_eq!(failed(&a), vec![], "{:?}", a.verdict().results());
    let order: Vec<RuleId> = a
        .verdict()
        .results()
        .iter()
        .map(bazaar_risk::verdict::RuleResult::rule)
        .collect();
    assert_eq!(order, RuleId::EVALUATION_ORDER.to_vec());
    let b = rig.eval(&i, &s);
    assert_eq!(a.verdict(), b.verdict());
    assert_eq!(a.limits_digest(), b.limits_digest());
    assert_eq!(a.verdict().intent_digest(), Some(&IntentDigest::of(&i)));
}

#[test]
fn unknown_snapshot_rejects_the_entry_and_lists_every_failure() {
    let rig = Rig::new(TEXT);
    let e = rig.eval(&intent(Side::Buy, 10), &PortfolioSnapshot::unknown());
    let f = failed(&e);
    for r in [
        RuleId::G16,
        RuleId::G15,
        RuleId::G03,
        RuleId::G08,
        RuleId::G19,
        RuleId::G18,
        RuleId::G17,
        RuleId::G02,
        RuleId::G14,
        RuleId::G04a,
        RuleId::G04b,
    ] {
        assert!(f.contains(&r), "{r} should fail on an unknown snapshot");
    }
    assert!(!e.verdict().passed());
    assert_eq!(e.verdict().results().len(), RuleId::EVALUATION_ORDER.len());
}

#[test]
fn non_canonical_symbols_are_rejected() {
    let rig = Rig::new(TEXT);
    for bad in [
        "abc",
        "AB C",
        "",
        "ABC\n",
        "ABC\u{200b}",
        "ÀBC",
        &"A".repeat(33),
    ] {
        let mut i = intent(Side::Buy, 10);
        i.symbol = bad.into();
        let r = rig.run(&Store(Ok(Baseline::none())), &At(now()), &i, &snap());
        assert!(matches!(r, Err(GateReject::Symbol(_))), "{bad:?}");
    }
    // Differs from the instrument master's trading symbol.
    let mut other = Rig::new(TEXT);
    other.inst.tradingsymbol = "XYZ".into();
    let r = other.run(
        &Store(Ok(Baseline::none())),
        &At(now()),
        &intent(Side::Buy, 10),
        &snap(),
    );
    assert!(matches!(r, Err(GateReject::Symbol(_))));
    // A non-canonical held symbol in the snapshot.
    let mut s = snap();
    let mut p = held_long(5);
    p.symbol = "abc".into();
    s.positions = Tri::Known(vec![p]);
    let r = rig.run(
        &Store(Ok(Baseline::none())),
        &At(now()),
        &intent(Side::Buy, 10),
        &s,
    );
    assert!(matches!(r, Err(GateReject::Symbol(_))));
    for ok in ["M&M", "BAJAJ-AUTO", "NIFTY26NOVFUT", "A_1"] {
        let mut i = intent(Side::Buy, 10);
        i.symbol = ok.into();
        let mut rig = Rig::new(TEXT);
        rig.inst.tradingsymbol = ok.into();
        assert!(
            rig.run(&Store(Ok(Baseline::none())), &At(now()), &i, &snap())
                .is_ok(),
            "{ok}"
        );
    }
}

#[test]
fn baseline_read_error_is_a_reject_with_no_verdict() {
    let rig = Rig::new(TEXT);
    let store = Store(Err(BaselineError("disk".into())));
    let r = rig.run(&store, &At(now()), &intent(Side::Buy, 10), &snap());
    assert!(matches!(r, Err(GateReject::Baseline(_))));
}

#[test]
fn unclassifiable_order_is_a_reject() {
    let rig = Rig::new(TEXT);
    let r = rig.run(
        &Store(Ok(Baseline::none())),
        &At(now()),
        &intent(Side::Buy, 0),
        &snap(),
    );
    assert!(matches!(r, Err(GateReject::Classify(_))));
}

#[test]
fn limits_digest_follows_the_baseline() {
    let rig = Rig::new(TEXT);
    let (i, s) = (intent(Side::Buy, 10), snap());
    let loose = rig.eval(&i, &s);
    let tight = Store(Ok(Baseline {
        max_risk_per_trade_pct: Some(d("0.1")),
        ..Baseline::none()
    }));
    let t = rig.run(&tight, &At(now()), &i, &s).unwrap();
    assert_ne!(loose.limits_digest(), t.limits_digest());
    assert_eq!(loose.verdict().config_hash(), t.verdict().config_hash());
}

#[test]
fn one_reference_price_is_the_worse_of_intent_and_live() {
    let mut rig = Rig::new(TEXT);
    let (i, s) = (intent(Side::Buy, 10), snap());
    rig.live = Tri::Known(d("500.5"));
    assert_eq!(rig.eval(&i, &s).ref_price(), d("500.5"));
    rig.live = Tri::Known(d("499.5"));
    assert_eq!(rig.eval(&i, &s).ref_price(), d("500"));
    rig.live = Tri::Unknown;
    let e = rig.eval(&i, &s);
    assert_eq!(e.ref_price(), d("500"));
    assert!(
        failed(&e).contains(&RuleId::G10),
        "unknown live price rejects G10"
    );
}

#[test]
fn clock_is_read_once_and_the_override_clock_is_the_same_instant() {
    let rig = Rig::new(TEXT);
    let clock = CountingClock(AtomicU32::new(0));
    let e = rig
        .run(
            &Store(Ok(Baseline::none())),
            &clock,
            &intent(Side::Buy, 10),
            &snap(),
        )
        .unwrap();
    assert_eq!(clock.0.load(Ordering::SeqCst), 1);
    assert_eq!(e.ctx().now, e.clock().now_ist());
    assert_eq!(e.clock().now_ist(), e.clock().now_ist());
}

#[test]
fn entry_blocked_at_day_loss_but_exit_and_tighter_stop_pass() {
    let rig = Rig::new(TEXT);
    let mut s = snap();
    s.positions = Tri::Known(vec![held_long(10)]);
    s.marks = Tri::Known(vec![Mark {
        symbol: "ABC".into(),
        price: d("500"),
    }]);
    s.day_pnl = Tri::Known(d("-9000"));
    let entry = rig.eval(&intent(Side::Buy, 5), &s);
    assert!(failed(&entry).contains(&RuleId::G03));
    // Sell more than held is an entry for the excess: still blocked.
    let flip = rig.eval(&intent(Side::Sell, 15), &s);
    assert!(failed(&flip).contains(&RuleId::G03));
    let exit = rig.eval(&intent(Side::Sell, 10), &s);
    assert!(!failed(&exit).contains(&RuleId::G03));
    // G09 sees the raw intent on a stop move: widening fails, tightening passes.
    let mut mv = intent(Side::Sell, 0);
    mv.stop = None;
    mv.new_stop = Some(d("480"));
    assert!(failed(&rig.eval(&mv, &s)).contains(&RuleId::G09));
    mv.new_stop = Some(d("495"));
    assert!(!failed(&rig.eval(&mv, &s)).contains(&RuleId::G09));
}

#[test]
fn entry_without_a_stop_is_rejected() {
    let rig = Rig::new(TEXT);
    let mut i = intent(Side::Buy, 10);
    i.stop = None;
    let e = rig.eval(&i, &snap());
    assert!(failed(&e).contains(&RuleId::G02));
}

#[test]
fn option_kind_comes_from_the_instrument_only() {
    let mut rig = Rig::new(TEXT);
    rig.inst.instrument_type = InstrumentType::Call;
    rig.inst.expiry = NaiveDate::from_ymd_opt(2026, 11, 26);
    rig.inst.strike = Some(d("500"));
    let e = rig.eval(&intent(Side::Sell, 10), &snap());
    assert!(
        failed(&e).contains(&RuleId::G13),
        "a sold option is a naked short"
    );
    rig.inst.instrument_type = InstrumentType::Other("XX".into());
    assert!(failed(&rig.eval(&intent(Side::Buy, 10), &snap())).contains(&RuleId::G13));
}

#[test]
fn stale_or_future_g05_series_rejects_entries() {
    let mut rig = Rig::new(TEXT);
    let s = snap();
    for end in [
        now().date_naive() - Duration::days(6),
        now().date_naive() + Duration::days(1),
    ] {
        rig.exposure = exposure(end);
        let e = rig.eval(&intent(Side::Buy, 10), &s);
        let g05 = e.verdict().failures().find(|r| r.rule() == RuleId::G05);
        assert!(
            g05.is_some_and(bazaar_risk::verdict::RuleResult::is_input_missing),
            "{end}"
        );
    }
    rig.exposure = exposure(now().date_naive() - Duration::days(5));
    assert!(!failed(&rig.eval(&intent(Side::Buy, 10), &s)).contains(&RuleId::G05));
}

fn semi_auto_text() -> String {
    TEXT.replace(
        "execution_mode = \"paper\"",
        "execution_mode = \"semi_auto\"",
    )
}

#[test]
fn approval_is_bound_to_the_intent_digest() {
    let i = intent(Side::Buy, 10);
    let mut rig = Rig::new(&semi_auto_text());
    let s = snap();
    assert!(
        failed(&rig.eval(&i, &s)).contains(&RuleId::G16),
        "no approval"
    );
    rig.mode = mode_evidence(Some(IntentDigest::of(&intent(Side::Buy, 11))));
    assert!(
        failed(&rig.eval(&i, &s)).contains(&RuleId::G16),
        "other order"
    );
    rig.mode = mode_evidence(Some(IntentDigest::of(&i)));
    assert!(!failed(&rig.eval(&i, &s)).contains(&RuleId::G16));
}

#[test]
fn live_needs_the_build_feature_which_the_caller_cannot_claim() {
    let i = intent(Side::Buy, 10);
    let mut rig = Rig::new(&semi_auto_text());
    rig.mode = mode_evidence(Some(IntentDigest::of(&i)));
    rig.mode.live = Tri::Known(true);
    let e = rig.eval(&i, &snap());
    assert_eq!(failed(&e).contains(&RuleId::G16), !live_trading_compiled());
    // Paper never goes live.
    let mut paper = Rig::new(TEXT);
    paper.mode.live = Tri::Known(true);
    assert!(failed(&paper.eval(&i, &snap())).contains(&RuleId::G16));
}

/// Opens a challenge on `open_on`, then asks `run_on` to accept it.
fn try_override(
    open_on: &Evaluation,
    i: &OrderIntent,
    run_on: &Evaluation,
    s: &PortfolioSnapshot,
) -> Result<(), OverrideError> {
    let wait = i64::from(open_on.ctx().limits.override_confirm_delay_secs);
    let at = At(now() - Duration::seconds(wait));
    let ch = OverrideChallenge::open(&at, i, open_on.verdict())?;
    let req = OverrideRequest {
        challenge: ch,
        reason: ReasonType::NewInformation,
        note: "Fresh results changed my view of the evidence here.".into(),
    };
    let a = evaluate(req, i, run_on.verdict(), s, run_on.ctx(), run_on.clock())?;
    assert_eq!(a.accepted_at(), run_on.ctx().now);
    Ok(())
}

fn override_for(
    e: &Evaluation,
    i: &OrderIntent,
    s: &PortfolioSnapshot,
) -> Result<(), OverrideError> {
    try_override(e, i, e, s)
}

#[test]
fn g01_override_is_accepted_in_paper_only() {
    let i = intent(Side::Buy, 10);
    let s = snap();
    let mut paper = Rig::new(TEXT);
    paper.data = data(5);
    let e = paper.eval(&i, &s);
    assert_eq!(failed(&e), vec![RuleId::G01]);
    assert_eq!(override_for(&e, &i, &s), Ok(()));

    let mut semi = Rig::new(&semi_auto_text());
    semi.data = data(5);
    semi.mode = mode_evidence(Some(IntentDigest::of(&i)));
    let e = semi.eval(&i, &s);
    assert_eq!(failed(&e), vec![RuleId::G01]);
    assert_eq!(
        override_for(&e, &i, &s),
        Err(OverrideError::PaperOnly(RuleId::G01))
    );
}

fn short(qty: u32) -> OrderIntent {
    let mut i = intent(Side::Sell, qty);
    i.stop = Some(d("510"));
    i
}

#[test]
fn sell_entry_risk_uses_the_lower_price_and_notional_the_higher() {
    let mut rig = Rig::new(TEXT);
    let s = snap();
    // Budget 0.5% of 2,50,000 = Rs 1,250. Live 498: 12 per share + Rs 20 charges.
    rig.live = Tri::Known(d("498"));
    assert!(!failed(&rig.eval(&short(102), &s)).contains(&RuleId::G02));
    let over = rig.eval(&short(103), &s);
    assert!(failed(&over).contains(&RuleId::G02), "Rs 1,256 is over");
    assert_eq!((over.ref_price(), over.risk_ref()), (d("500"), d("498")));
    // At the intent price alone 103 would pass: the lower live price is what bites.
    rig.live = Tri::Known(d("500"));
    assert!(!failed(&rig.eval(&short(103), &s)).contains(&RuleId::G02));
    // Live above intent: notional takes the higher, risk the intent price for a Sell.
    rig.live = Tri::Known(d("505"));
    let up = rig.eval(&short(10), &s);
    assert_eq!((up.ref_price(), up.risk_ref()), (d("505"), d("500")));
    // Buy: both use the higher price.
    let buy = rig.eval(&intent(Side::Buy, 10), &s);
    assert_eq!((buy.ref_price(), buy.risk_ref()), (d("505"), d("505")));
}

fn text_for(mode: &str) -> String {
    TEXT.replace(
        "execution_mode = \"paper\"",
        &format!("execution_mode = \"{mode}\""),
    )
}

fn auto_rig(which: usize, bad: Tri<bool>) -> Rig {
    let mut r = Rig::new(&text_for("auto"));
    r.mode.compliance_fresh = Tri::Known(true);
    r.mode.readiness_report = Tri::Known(true);
    r.mode.owner_opt_in = Tri::Known(true);
    match which {
        0 => r.mode.compliance_fresh = bad,
        1 => r.mode.readiness_report = bad,
        2 => r.mode.owner_opt_in = bad,
        _ => {}
    }
    r
}

#[test]
fn auto_needs_every_unlock_input() {
    let (i, s) = (intent(Side::Buy, 10), snap());
    let ok = auto_rig(9, Tri::Unknown).eval(&i, &s);
    assert!(!failed(&ok).contains(&RuleId::G16), "all present");
    for which in 0..3 {
        for bad in [Tri::Known(false), Tri::Unknown] {
            let e = auto_rig(which, bad).eval(&i, &s);
            assert!(failed(&e).contains(&RuleId::G16), "{which}");
        }
    }
}

#[cfg(feature = "live-trading")]
#[test]
fn live_passes_g16_when_compiled_in_and_approved() {
    let i = intent(Side::Buy, 10);
    let mut rig = Rig::new(&semi_auto_text());
    rig.mode = mode_evidence(Some(IntentDigest::of(&i)));
    rig.mode.live = Tri::Known(true);
    assert!(!failed(&rig.eval(&i, &snap())).contains(&RuleId::G16));
}

#[test]
fn each_missing_input_rejects_its_rule() {
    type Tweak = fn(&mut Rig);
    let cases: [(RuleId, Tweak); 8] = [
        (RuleId::G01, |r| r.data.evidence.oos_trades = Tri::Unknown),
        (RuleId::G06, |r| r.data.stock_fno_underlying = Tri::Unknown),
        (RuleId::G07, |r| r.data.events.results_window = Tri::Unknown),
        (RuleId::G15, |r| r.data.inputs_as_of = Tri::Unknown),
        (RuleId::X01, |r| r.data.session_open = Tri::Unknown),
        (RuleId::X03, |r| r.data.margin.required = Tri::Unknown),
        (RuleId::G13, |r| r.drop_inst = true),
        (RuleId::G05, |r| r.drop_exposure = true),
    ];
    for (rule, tweak) in cases {
        let mut rig = Rig::new(TEXT);
        tweak(&mut rig);
        let e = rig.eval(&intent(Side::Buy, 10), &snap());
        assert!(failed(&e).contains(&rule), "{rule:?} must fail closed");
    }
}

#[test]
fn override_is_refused_when_a_hard_rule_fails_or_it_is_bound_wrongly() {
    let i = intent(Side::Buy, 10);
    let mut rig = Rig::new(TEXT);
    rig.data = data(5);
    let mut s = snap();
    s.kill_switch = Tri::Known(true);
    let e = rig.eval(&i, &s);
    assert!(failed(&e).contains(&RuleId::G01));
    assert!(matches!(
        override_for(&e, &i, &s),
        Err(OverrideError::NotOverridable(_))
    ));
    // A challenge opened for another order is refused.
    let ok = rig.eval(&i, &snap());
    let other = rig.eval(&intent(Side::Buy, 9), &snap());
    assert_eq!(
        try_override(&other, &i, &ok, &snap()),
        Err(OverrideError::IntentMismatch)
    );
    // A challenge from a run under another config text is refused on this run.
    let mut edited = Rig::new(&format!("{TEXT}\n# edited\n"));
    edited.data = data(5);
    let from_edited = edited.eval(&i, &snap());
    assert_eq!(
        try_override(&from_edited, &i, &ok, &snap()),
        Err(OverrideError::ConfigMismatch)
    );
    // Once the day's count is used up, the next request is refused.
    let mut used = snap();
    used.overrides_today = Tri::Known(ok.ctx().limits.override_max_per_day);
    assert!(matches!(
        override_for(&ok, &i, &used),
        Err(OverrideError::DayCapReached { .. })
    ));
}

#[test]
fn day_loss_turns_from_pass_to_block_once_near_the_limit() {
    // Fixture limit 2% of Rs 2,50,000 = Rs 5,000 (sized on post-loss equity, so slightly earlier).
    let rig = Rig::new(TEXT);
    let blocked = |loss: i64| {
        let mut s = snap();
        s.day_pnl = Tri::Known(Decimal::new(-loss, 0));
        failed(&rig.eval(&intent(Side::Buy, 10), &s)).contains(&RuleId::G03)
    };
    let flips: Vec<i64> = (0..=60)
        .map(|k| k * 100)
        .filter(|&l| blocked(l) && !blocked((l - 100).max(0)))
        .collect();
    assert_eq!(flips.len(), 1, "one clean boundary: {flips:?}");
    assert!((4800..=5000).contains(&flips[0]), "{flips:?}");
    assert!(!blocked(4000) && blocked(5100));
}

#[test]
fn g05_freshness_edge_cases() {
    let (i, s) = (intent(Side::Buy, 10), snap());
    let mut rig = Rig::new(TEXT);
    // An empty series has no end date: freshness skips it (the rule itself judges the data).
    rig.exposure.returns.insert("ABC".into(), vec![]);
    let _ = rig.eval(&i, &s);
    // One of two series stale: rejects.
    rig.exposure = exposure(now().date_naive());
    rig.exposure.sectors.insert("XYZ".into(), "IT".into());
    rig.exposure
        .returns
        .insert("XYZ".into(), series(now().date_naive() - Duration::days(9)));
    assert!(failed(&rig.eval(&i, &s)).contains(&RuleId::G05));
    // Unknown snapshot time: reject. A date at the edge of the calendar: reject, no overflow.
    rig.exposure = exposure(now().date_naive());
    let mut unknown = snap();
    unknown.as_of = Tri::Unknown;
    assert!(failed(&rig.eval(&i, &unknown)).contains(&RuleId::G05));
    let mut edge = snap();
    edge.as_of = Tri::Known(chrono::DateTime::<chrono::Utc>::MIN_UTC.with_timezone(&Kolkata));
    assert!(failed(&rig.eval(&i, &edge)).contains(&RuleId::G05));
    // An exit does not run the freshness check.
    let mut held = snap();
    held.positions = Tri::Known(vec![held_long(10)]);
    rig.exposure = exposure(now().date_naive() - Duration::days(30));
    assert!(!failed(&rig.eval(&intent(Side::Sell, 10), &held)).contains(&RuleId::G05));
}

#[test]
fn symbol_check_precedes_the_baseline_and_the_clock() {
    let rig = Rig::new(TEXT);
    let clock = CountingClock(AtomicU32::new(0));
    let mut i = intent(Side::Buy, 10);
    i.symbol = "bad".into();
    let store = Store(Err(BaselineError("disk".into())));
    assert!(matches!(
        rig.run(&store, &clock, &i, &snap()),
        Err(GateReject::Symbol(_))
    ));
    assert_eq!(clock.0.load(Ordering::SeqCst), 0);
}

#[test]
fn a_bad_held_symbol_blocks_entries_but_never_exits_or_stop_moves() {
    let rig = Rig::new(TEXT);
    let mut s = snap();
    let mut bad = held_long(10);
    bad.symbol = "bad row".into();
    s.positions = Tri::Known(vec![held_long(10), bad]);
    let go = |i: &OrderIntent| rig.run(&Store(Ok(Baseline::none())), &At(now()), i, &s);
    assert!(matches!(
        go(&intent(Side::Buy, 5)),
        Err(GateReject::Symbol(_))
    ));
    let mut mv = intent(Side::Sell, 0);
    mv.stop = None;
    mv.new_stop = Some(d("495"));
    assert!(go(&mv).is_ok());
    assert!(go(&intent(Side::Sell, 5)).is_ok());
}

#[test]
fn limits_digest_is_pinned() {
    // Debug output feeds the digest; this golden value flags any change to EffectiveLimits.
    let e = Rig::new(TEXT).eval(&intent(Side::Buy, 10), &snap());
    assert_eq!(
        e.limits_digest().as_str(),
        "94b528797cb980ce8c9053c5b72d8f6bf2316cc1cabf874b2070860da0339add"
    );
}

#[test]
fn only_a_missing_approval_is_pending_and_the_verdict_still_fails() {
    let i = intent(Side::Buy, 10);
    let s = snap();
    let mut rig = Rig::new(&semi_auto_text());
    let e = rig.eval(&i, &s);
    assert_eq!(failed(&e), vec![RuleId::G16]);
    assert!(e.verdict().approval_pending_only() && !e.verdict().passed());
    // An approval for another order is not "pending".
    rig.mode = mode_evidence(Some(IntentDigest::of(&intent(Side::Buy, 11))));
    let e = rig.eval(&i, &s);
    assert_eq!(failed(&e), vec![RuleId::G16]);
    assert!(!e.verdict().approval_pending_only());
    // Approved: passes, not pending.
    rig.mode = mode_evidence(Some(IntentDigest::of(&i)));
    let e = rig.eval(&i, &s);
    assert!(e.verdict().passed() && !e.verdict().approval_pending_only());
    // Kill switch beside the missing approval: G16 names both, not pending.
    rig.mode = mode_evidence(None);
    let mut killed = snap();
    killed.kill_switch = Tri::Known(true);
    let e = rig.eval(&i, &killed);
    let g16 = e
        .verdict()
        .failures()
        .find(|r| r.rule() == RuleId::G16)
        .unwrap();
    assert!(g16.message().contains("approval") && g16.message().contains("kill switch"));
    assert!(!e.verdict().approval_pending_only());
    // Paper never pending.
    let e = Rig::new(TEXT).eval(&i, &s);
    assert!(e.verdict().passed() && !e.verdict().approval_pending_only());
}

#[test]
fn capped_qty_passes_g16_at_a_higher_reference_and_the_uncapped_one_fails_it() {
    use bazaar_risk::sizing::{SizingInput, size_with_cost, size_with_reference};
    let mut rig = Rig::new(TEXT);
    rig.live = Tri::Known(d("600"));
    let limits = rig.cfg.effective(&Baseline::none());
    let input = SizingInput {
        equity: d("250000"),
        side: Side::Buy,
        entry: d("500"),
        stop: d("490"),
        lot_size: 1,
        tick_size: d("0.05"),
        buffer: Tri::Known(d("20")),
        overridden: false,
    };
    let cost = |_q: u32| Tri::Known(d("20"));
    let uncapped = size_with_cost(&limits, &input, &cost).unwrap();
    let capped = size_with_reference(&limits, &input, &cost, d("600")).unwrap();
    assert!(capped.qty < uncapped.qty && capped.capped_by_order_cap);
    // The gate's reference is max(intent.price, live) = 600 and the cap is the config's.
    assert!(d("600") * Decimal::from(capped.qty) <= limits.max_notional_per_order_inr);
    let s = snap();
    let ok = rig.eval(&intent(Side::Buy, capped.qty), &s);
    assert!(
        !failed(&ok).contains(&RuleId::G16),
        "{:?}",
        ok.verdict().results()
    );
    let bad = rig.eval(&intent(Side::Buy, uncapped.qty), &s);
    let g16 = bad
        .verdict()
        .failures()
        .find(|r| r.rule() == RuleId::G16)
        .unwrap();
    assert!(g16.message().contains("per-order cap"), "{}", g16.message());
}

// ---- F9E s17a: G01 and the cost basis -----------------------------------------------------

const NO_BASIS: &str = "Refused: cost basis unknown. (G01)";
const PAPER_ONLY: &str = "Refused: approximate costs count for paper only. (G01)";
const SHIPPED: &str = include_str!("../../../config/risk.toml");

fn g01_of(e: &Evaluation) -> &RuleResult {
    let found = e
        .verdict()
        .results()
        .iter()
        .find(|r| r.rule() == RuleId::G01);
    found.expect("G01 result")
}

/// AC-28, AC-29, AC-30, AC-53 (with TL RG-D1): config mode x basis x live x side.
#[test]
fn g01_cost_basis_matrix() {
    let dated = Tri::Known(CostBasis::Dated);
    let approx = Tri::Known(CostBasis::Approximate);
    let (yes, no, dunno) = (Tri::Known(true), Tri::Known(false), Tri::Unknown);
    // Expected entry outcome per (basis, live) for the paper, semi_auto and auto configurations.
    let (ok, nb, po) = (None, Some(NO_BASIS), Some(PAPER_ONLY));
    let table = [
        (dated, yes, [ok, ok, ok]),
        (dated, no, [ok, ok, ok]),
        (dated, dunno, [ok, ok, ok]),
        (approx, yes, [po, po, po]),
        (approx, no, [ok, po, po]),
        (approx, dunno, [po, po, po]),
        (Tri::Unknown, yes, [nb, nb, nb]),
        (Tri::Unknown, no, [nb, nb, nb]),
        (Tri::Unknown, dunno, [nb, nb, nb]),
    ];
    let auto = TEXT.replace("execution_mode = \"paper\"", "execution_mode = \"auto\"");
    let texts = [TEXT.to_string(), semi_auto_text(), auto];
    for (basis, live, wants) in table {
        for (text, want) in texts.iter().zip(wants) {
            let mut rig = Rig::new(text);
            rig.data.evidence.cost_basis = basis;
            rig.mode.live = live;
            let case = format!("{basis:?} live={live:?} {want:?}");

            let e = rig.eval(&intent(Side::Buy, 10), &snap());
            let r = g01_of(&e);
            assert_eq!(r.passed(), want.is_none(), "{case}: {}", r.message());
            if let Some(text) = want {
                assert_eq!(r.message(), text, "{case}");
                assert!(r.is_input_missing(), "no override lifts it: {case}");
            } else {
                let says = r.message().contains("approximate charges");
                assert_eq!(says, basis == approx, "{case}: {}", r.message());
                assert_eq!(r.message().contains("approximate"), basis == approx);
            }

            // Exits and a tighter stop pass in every cell.
            let mut held = snap();
            held.positions = Tri::Known(vec![held_long(10)]);
            let exit = rig.eval(&intent(Side::Sell, 10), &held);
            assert!(g01_of(&exit).passed(), "exit {case}");
            let mut tighten = intent(Side::Sell, 0);
            tighten.new_stop = Some(d("495"));
            let moved = rig.eval(&tighten, &held);
            assert!(g01_of(&moved).passed(), "stop move {case}");
        }
    }
}

/// An order that closes and reverses opens exposure, so it is refused as an entry.
#[test]
fn ac29_a_reversing_order_is_refused_as_an_entry() {
    let mut rig = Rig::new(TEXT);
    rig.data.evidence.cost_basis = Tri::Unknown;
    let mut held = snap();
    held.positions = Tri::Known(vec![held_long(10)]);
    let e = rig.eval(&intent(Side::Sell, 20), &held);
    assert_eq!(g01_of(&e).message(), NO_BASIS);
}

/// Puts the real G01 result in an otherwise all-pass verdict, so no other rule (G16) can be the
/// one that refuses the override.
fn override_g01_alone(rig: &Rig) -> Result<(), OverrideError> {
    let i = intent(Side::Buy, 10);
    let s = snap();
    let e = rig.eval(&i, &s);
    let results: Vec<RuleResult> = e
        .verdict()
        .results()
        .iter()
        .map(|r| match r.rule() {
            RuleId::G01 => r.clone(),
            other => RuleResult::pass(other, "ok", "ok"),
        })
        .collect();
    let v = GateVerdict::new(e.verdict().config_hash().clone(), &results)
        .unwrap()
        .bound_to(IntentDigest::of(&i));
    assert!(!v.overridable(), "{}", g01_of(&e).message());
    let wait = i64::from(e.ctx().limits.override_confirm_delay_secs);
    let at = At(now() - Duration::seconds(wait));
    let req = OverrideRequest {
        challenge: OverrideChallenge::open(&at, &i, &v)?,
        reason: ReasonType::NewInformation,
        note: "Fresh results changed my view of the evidence here.".into(),
    };
    evaluate(req, &i, &v, &s, e.ctx(), e.clock()).map(|_| ())
}

#[test]
fn g01_approximate_refusal_is_not_overridable() {
    let approx = Tri::Known(CostBasis::Approximate);
    for (text, basis, live) in [
        (TEXT.to_string(), Tri::Unknown, Tri::Known(false)),
        (TEXT.to_string(), approx, Tri::Known(true)),
        (TEXT.to_string(), approx, Tri::Unknown),
        (semi_auto_text(), approx, Tri::Known(true)),
        (semi_auto_text(), approx, Tri::Unknown),
        (semi_auto_text(), approx, Tri::Known(false)),
    ] {
        let mut rig = Rig::new(&text);
        rig.data.evidence.cost_basis = basis;
        rig.mode.live = live;
        assert_eq!(
            override_g01_alone(&rig),
            Err(OverrideError::InputMissing(RuleId::G01)),
            "{basis:?} {live:?}"
        );
    }
    // Through the whole paper gate, G01 is the only failure.
    let i = intent(Side::Buy, 10);
    let mut rig = Rig::new(TEXT);
    rig.data.evidence.cost_basis = Tri::Unknown;
    let e = rig.eval(&i, &snap());
    assert_eq!(failed(&e), vec![RuleId::G01]);
    assert!(!e.verdict().overridable());
    assert_eq!(
        override_for(&e, &i, &snap()),
        Err(OverrideError::InputMissing(RuleId::G01))
    );
}

#[test]
fn g01_cost_basis_refusal_survives_failing_figures() {
    let weak = data(5).evidence;
    let mut unknown = weak;
    unknown.oos_trades = Tri::Unknown;
    unknown.profit_factor = Tri::Unknown;
    unknown.expectancy_r = Tri::Unknown;
    unknown.walk_forward_pass = Tri::Unknown;
    let mut bad_pf = weak;
    bad_pf.profit_factor = Tri::Known(d("0.5"));
    // `require_walk_forward_pass = false` is refused when the config loads, so it has no case here.
    let approx = Tri::Known(CostBasis::Approximate);
    for mut evidence in [weak, unknown, bad_pf] {
        for (basis, live, want) in [
            (Tri::Unknown, Tri::Known(false), NO_BASIS),
            (approx, Tri::Known(true), PAPER_ONLY),
            (approx, Tri::Unknown, PAPER_ONLY),
        ] {
            let mut rig = Rig::new(TEXT);
            evidence.cost_basis = basis;
            rig.data.evidence = evidence;
            rig.mode.live = live;
            let e = rig.eval(&intent(Side::Buy, 10), &snap());
            assert_eq!(g01_of(&e).message(), want, "{evidence:?}");
            assert!(g01_of(&e).is_input_missing());
        }
    }
}

/// AC-30: in paper an approximate basis changes the text only, never the bar or the override.
#[test]
fn g01_approximate_paper_pass_text_and_boundary() {
    let run = |oos: u32, pf: &str, ex: &str, basis| {
        let mut rig = Rig::new(SHIPPED);
        rig.data.evidence.oos_trades = Tri::Known(oos);
        rig.data.evidence.profit_factor = Tri::Known(d(pf));
        rig.data.evidence.expectancy_r = Tri::Known(d(ex));
        rig.data.evidence.cost_basis = Tri::Known(basis);
        let e = rig.eval(&intent(Side::Buy, 10), &snap());
        g01_of(&e).clone()
    };
    let at = run(30, "1.3", "0.1", CostBasis::Approximate);
    assert!(at.passed(), "{}", at.message());
    assert!(at.message().contains("approximate charges"));
    let dated = run(30, "1.3", "0.1", CostBasis::Dated);
    assert!(dated.passed() && !dated.message().contains("approximate"));
    for (oos, pf, ex) in [(29, "1.3", "0.1"), (30, "1.29", "0.1"), (30, "1.3", "0.09")] {
        let r = run(oos, pf, ex, CostBasis::Approximate);
        assert!(!r.passed() && !r.is_input_missing(), "{}", r.message());
        assert!(r.message().contains("exploratory"), "{}", r.message());
    }
    let mut rig = Rig::new(TEXT);
    rig.data = data(5);
    rig.data.evidence.cost_basis = Tri::Known(CostBasis::Approximate);
    let i = intent(Side::Buy, 10);
    let e = rig.eval(&i, &snap());
    assert_eq!(override_for(&e, &i, &snap()), Ok(()));
}

/// LIVE AC-83: a quote that could not be read leaves no quote time, and G15 refuses the entry.
#[test]
fn unknown_kite_quote_blocks_gate_g15_ac83() {
    let mut rig = Rig::new(TEXT);
    rig.data.quote_at = Tri::Unknown;
    let e = rig.eval(&intent(Side::Buy, 10), &snap());
    assert_eq!(failed(&e), vec![RuleId::G15], "{:?}", e.verdict().results());
    assert!(!e.verdict().passed());
    assert!(!e.verdict().overridable());
}

// ---- F9E s17a3: G01 and the instrument basis (AC-83) ---------------------------------------

const LOT_TICK_PAPER_ONLY: &str = "approximate lot and tick count for paper only";
/// Assumed whole message (same shape as `PAPER_ONLY` for the cost basis).
const G01_LOT_TICK_REFUSED: &str = "Refused: approximate lot and tick count for paper only. (G01)";

/// AC-83: every instrument basis x `mode.live` x side, in the paper, `semi_auto` and auto configs.
/// Only `AsOf` passes a live or unknown-mode entry; `Known(false)` passes Approximate and Unknown; exits
/// and stop moves never refuse; no override lifts the refusal.
#[test]
fn g01_instrument_basis_matrix() {
    let (asof, approx) = (
        Tri::Known(InstrumentBasis::AsOf),
        Tri::Known(InstrumentBasis::Approximate),
    );
    let (yes, no, dunno) = (Tri::Known(true), Tri::Known(false), Tri::Unknown);
    let table = [
        (asof, yes, false),
        (asof, no, false),
        (asof, dunno, false),
        (approx, yes, true),
        (approx, no, true),
        (approx, dunno, true),
        (Tri::Unknown, yes, true),
        (Tri::Unknown, no, true),
        (Tri::Unknown, dunno, true),
    ];
    let auto = TEXT.replace("execution_mode = \"paper\"", "execution_mode = \"auto\"");
    let texts = [TEXT.to_string(), semi_auto_text(), auto];
    for (basis, live, bad) in table {
        for (cfg, text) in texts.iter().enumerate() {
            // Same predicate as the cost-basis rule: a bad basis passes only when
            // live == Known(false) AND the configured mode is paper (cfg 0).
            let refused = bad && !(live == no && cfg == 0);
            let mut rig = Rig::new(text);
            rig.data.evidence.instrument_basis = basis;
            rig.mode.live = live;
            let case = format!("{basis:?} live={live:?} cfg={cfg}");

            let e = rig.eval(&intent(Side::Buy, 10), &snap());
            let r = g01_of(&e);
            assert_eq!(r.rule(), RuleId::G01, "{case}");
            assert_eq!(r.passed(), !refused, "{case}: {}", r.message());
            // Close-and-reverse opens exposure, so it is an entry too.
            let mut long = snap();
            long.positions = Tri::Known(vec![held_long(10)]);
            let rev = rig.eval(&intent(Side::Sell, 20), &long);
            assert_eq!(g01_of(&rev).passed(), !refused, "reverse {case}");
            if refused {
                assert_eq!(r.message(), G01_LOT_TICK_REFUSED, "{case}");
                assert_eq!(
                    g01_of(&rev).message(),
                    G01_LOT_TICK_REFUSED,
                    "reverse {case}"
                );
                assert!(
                    r.message().contains(LOT_TICK_PAPER_ONLY),
                    "{case}: {}",
                    r.message()
                );
                assert!(r.is_input_missing(), "no override lifts it: {case}");
                assert!(!e.verdict().overridable(), "{case}");
            } else if bad {
                // Paper pass with a bad basis is labelled (TL Q3).
                assert!(
                    r.message().contains(", approximate lot and tick"),
                    "{case}: {}",
                    r.message()
                );
            } else {
                assert!(
                    !r.message().contains("lot and tick"),
                    "{case}: {}",
                    r.message()
                );
            }

            // Exits and a tighter stop pass in every cell.
            let mut held = snap();
            held.positions = Tri::Known(vec![held_long(10)]);
            let exit = rig.eval(&intent(Side::Sell, 10), &held);
            assert!(g01_of(&exit).passed(), "exit {case}");
            let mut tighten = intent(Side::Sell, 0);
            tighten.new_stop = Some(d("495"));
            let moved = rig.eval(&tighten, &held);
            assert!(g01_of(&moved).passed(), "stop move {case}");
        }
    }
}

/// AC-83 (all/only): the refusal is G01's alone, and an override request is refused naming G01.
#[test]
fn ac83_instrument_basis_refusal_is_not_overridable_and_is_g01_alone() {
    for (basis, live) in [
        (Tri::Known(InstrumentBasis::Approximate), Tri::Known(true)),
        (Tri::Known(InstrumentBasis::Approximate), Tri::Unknown),
        (Tri::Unknown, Tri::Known(true)),
        (Tri::Unknown, Tri::Unknown),
    ] {
        let mut rig = Rig::new(TEXT);
        rig.data.evidence.instrument_basis = basis;
        rig.mode.live = live;
        assert_eq!(
            override_g01_alone(&rig),
            Err(OverrideError::InputMissing(RuleId::G01)),
            "{basis:?} {live:?}"
        );
        let e = rig.eval(&intent(Side::Buy, 10), &snap());
        // G16 (mode check) also refuses live Known(true)/Unknown in the paper config.
        let f = failed(&e);
        assert!(f.contains(&RuleId::G01), "{basis:?} {live:?}: {f:?}");
        assert!(f.contains(&RuleId::G16), "{basis:?} {live:?}: {f:?}");
        assert_eq!(f.len(), 2, "no other rule fails: {basis:?} {live:?}: {f:?}");
    }
}

/// AC-83: the refusal holds even when the figures would fail or are unknown.
#[test]
fn ac83_instrument_basis_refusal_survives_failing_figures() {
    let weak = data(5).evidence;
    let mut unknown = weak;
    unknown.oos_trades = Tri::Unknown;
    unknown.profit_factor = Tri::Unknown;
    unknown.expectancy_r = Tri::Unknown;
    unknown.walk_forward_pass = Tri::Unknown;
    let mut bad_pf = weak;
    bad_pf.profit_factor = Tri::Known(d("0.5"));
    for mut evidence in [weak, unknown, bad_pf] {
        for basis in [Tri::Unknown, Tri::Known(InstrumentBasis::Approximate)] {
            // (config text, live): live, unknown mode, and the paper config with live Unknown.
            for (text, live) in [
                (TEXT.to_string(), Tri::Known(true)),
                (TEXT.to_string(), Tri::Unknown),
                (semi_auto_text(), Tri::Known(false)),
            ] {
                let mut rig = Rig::new(&text);
                evidence.instrument_basis = basis;
                rig.data.evidence = evidence;
                rig.mode.live = live;
                let e = rig.eval(&intent(Side::Buy, 10), &snap());
                let r = g01_of(&e);
                let case = format!("{basis:?} {live:?} {evidence:?}");
                assert_eq!(r.message(), G01_LOT_TICK_REFUSED, "{case}");
                assert!(r.is_input_missing(), "{case}");
            }
        }
    }
}

/// AC-83 (minor): a paper entry with both bases Approximate passes and says "approximate charges".
#[test]
fn ac83_paper_entry_with_both_bases_approximate_passes_and_says_charges() {
    let mut rig = Rig::new(SHIPPED);
    rig.data.evidence.cost_basis = Tri::Known(CostBasis::Approximate);
    rig.data.evidence.instrument_basis = Tri::Known(InstrumentBasis::Approximate);
    rig.mode.live = Tri::Known(false);
    let e = rig.eval(&intent(Side::Buy, 10), &snap());
    let r = g01_of(&e);
    assert!(r.passed(), "{}", r.message());
    assert!(
        r.message().contains("approximate charges"),
        "{}",
        r.message()
    );
}

/// AC-83: a live entry with a bad cost basis and a bad instrument basis lists both reasons, in
/// this order, in the one G01 message (whole text compared; assumed format, see the test list).
#[test]
fn ac83_both_bad_bases_list_both_reasons() {
    for (cost, instrument, want) in [
        (
            Tri::Known(CostBasis::Approximate),
            Tri::Known(InstrumentBasis::Approximate),
            "Refused: approximate costs count for paper only; approximate lot and tick count for paper only. (G01)",
        ),
        (
            Tri::Unknown,
            Tri::Unknown,
            "Refused: cost basis unknown; approximate lot and tick count for paper only. (G01)",
        ),
    ] {
        let mut rig = Rig::new(TEXT);
        rig.data.evidence.cost_basis = cost;
        rig.data.evidence.instrument_basis = instrument;
        rig.mode.live = Tri::Known(true);
        let e = rig.eval(&intent(Side::Buy, 10), &snap());
        assert_eq!(g01_of(&e).message(), want);
        assert!(g01_of(&e).is_input_missing());
    }
}

/// AC-83 (approval re-run): proposed with `AsOf`, approved after the basis turned Approximate or
/// Unknown: the gate re-run at approval refuses with G01.
#[test]
fn ac83_basis_change_between_propose_and_approval_is_refused_by_g01() {
    let i = intent(Side::Buy, 10);
    let s = snap();
    for later in [Tri::Known(InstrumentBasis::Approximate), Tri::Unknown] {
        let mut rig = Rig::new(&semi_auto_text());
        rig.mode = mode_evidence(Some(IntentDigest::of(&i)));
        rig.mode.live = Tri::Known(true);
        rig.data.evidence.instrument_basis = Tri::Known(InstrumentBasis::AsOf);
        let proposed = rig.eval(&i, &s);
        assert!(
            g01_of(&proposed).passed(),
            "{}",
            g01_of(&proposed).message()
        );

        rig.data.evidence.instrument_basis = later;
        let approved = rig.eval(&i, &s);
        assert!(
            g01_of(&approved).message().contains(LOT_TICK_PAPER_ONLY),
            "{later:?}"
        );
        assert_eq!(g01_of(&approved).rule(), RuleId::G01);
        assert!(failed(&approved).contains(&RuleId::G01), "{later:?}");
        assert!(!approved.verdict().passed() && !approved.verdict().overridable());
    }
}

/// AC-83 (TL Q3): a paper pass with an approximate or unknown lot and tick adds
/// ", approximate lot and tick" after ", approximate charges"; the whole message is compared.
#[test]
fn ac83_paper_pass_labels_approximate_lot_and_tick() {
    let run = |cost, instrument| {
        let mut rig = Rig::new(SHIPPED);
        rig.data.evidence.oos_trades = Tri::Known(30);
        rig.data.evidence.profit_factor = Tri::Known(d("1.3"));
        rig.data.evidence.expectancy_r = Tri::Known(d("0.1"));
        rig.data.evidence.cost_basis = Tri::Known(cost);
        rig.data.evidence.instrument_basis = instrument;
        rig.mode.live = Tri::Known(false);
        let e = rig.eval(&intent(Side::Buy, 10), &snap());
        let r = g01_of(&e).clone();
        assert!(r.passed(), "{}", r.message());
        r.message().to_string()
    };
    let asof = Tri::Known(InstrumentBasis::AsOf);
    let plain = run(CostBasis::Dated, asof);
    assert!(!plain.contains("approximate"), "{plain}");
    let with = |label: &str| plain.replacen("0.1 R", &format!("0.1 R{label}"), 1);
    assert_ne!(
        plain,
        with("x"),
        "the figures text must end in `0.1 R`: {plain}"
    );
    for instrument in [Tri::Known(InstrumentBasis::Approximate), Tri::Unknown] {
        assert_eq!(
            run(CostBasis::Dated, instrument),
            with(", approximate lot and tick"),
            "{instrument:?}"
        );
        assert_eq!(
            run(CostBasis::Approximate, instrument),
            with(", approximate charges, approximate lot and tick"),
            "{instrument:?}"
        );
    }
    assert_eq!(
        run(CostBasis::Approximate, asof),
        with(", approximate charges")
    );
}

/// AC-83: at paper an Approximate instrument basis changes nothing about the figure bar.
#[test]
fn ac83_approximate_instrument_basis_paper_keeps_the_figure_bar() {
    let mut rig = Rig::new(TEXT);
    rig.data = data(5);
    rig.data.evidence.instrument_basis = Tri::Known(InstrumentBasis::Approximate);
    rig.mode.live = Tri::Known(false);
    let e = rig.eval(&intent(Side::Buy, 10), &snap());
    let r = g01_of(&e);
    assert!(!r.passed() && !r.is_input_missing(), "{}", r.message());
    assert!(
        !r.message().contains(LOT_TICK_PAPER_ONLY),
        "{}",
        r.message()
    );
}
