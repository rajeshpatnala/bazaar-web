//! Shared harness for the outcome command tests: real SQLite file DB, real gate adapter, fake
//! clock, quotes and broker.
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unused_async
)]
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unused_async
)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};

use bazaar_cli::compose::{
    BuiltPipeline, Ports, UnknownCost, build_pipeline, open_store, prod_mode_evidence,
};
use bazaar_core::calendar::MarketCalendar;
use bazaar_core::clock::Clock;
use bazaar_core::config::{CalendarConfig, RiskConfig, parse_str};
use bazaar_core::instrument::{Exchange, Instrument, InstrumentType};
use bazaar_core::ports::{
    ApprovalDecision, ApprovalRepo, AuditDraft, AuditRepo, OrderRecord, OrderRepo, QuoteSnapshot,
    QuoteSource, RepoError, SourceError,
};
use bazaar_core::testutil::FakeClock;
use bazaar_execution::approval::Outcome;
use bazaar_execution::audit::{chain_hash, verify_chain};
use bazaar_execution::breaker::{DayPnl, PnlSource};
use bazaar_execution::executor::{ApprovedOrder, ExecAck, ExecError, Executor};
use bazaar_execution::gate_adapter::{GateContext, GateInputsOwned};
use bazaar_execution::pipeline::{PipelineConfig, PipelineHandle, ReloadReport};
use bazaar_execution::types::{IntentId, OrderIntent, OrderKind, Product};
use bazaar_paper::account::{ChargeSource, FillBooking, PaperAccount};
use bazaar_risk::baseline::{BaselineError, LimitsBaseline};
use bazaar_risk::config::Baseline;
use bazaar_risk::gate::{CostModel, ModeEvidence};
use bazaar_risk::rules::behaviour::EntryZone;
use bazaar_risk::rules::exposure::ExposureInputs;
use bazaar_risk::rules::inputs::{CostBasis, DataInputs, EventFlags, EvidenceInputs, MarginInputs};
use bazaar_risk::snapshot::{Mark, PortfolioSnapshot, Position};
use bazaar_risk::types::{Side, Tri};
use bazaar_store::SqliteStore;
use chrono::{DateTime, Duration, NaiveDate, TimeZone};
use chrono_tz::{Asia::Kolkata, Tz};
use rust_decimal::Decimal;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{ConnectOptions, Connection, Row};

pub const RISK: &str = include_str!("../../../fixtures/config/risk.toml");
pub const OWNER_RISK: &str = include_str!("../../../config/risk.toml");

pub fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}
pub fn t0() -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(2026, 11, 19, 11, 0, 0).unwrap()
}

// ---- fakes ---------------------------------------------------------------------------------

#[derive(Default)]
pub struct Held(
    pub Mutex<Vec<Position>>,
    /// Orders would go to the live broker.
    pub AtomicBool,
    /// The cost basis behind the evidence; `None` means dated.
    pub Mutex<Option<Tri<CostBasis>>>,
    /// The gate cannot tell whether orders would go live.
    pub AtomicBool,
);

pub fn long(qty: u32) -> Position {
    Position {
        symbol: "ABC".into(),
        side: Side::Buy,
        qty,
        stop: Tri::Known(d("40")),
        risk_price: Tri::Known(d("50")),
        avg_cost: Tri::Known(d("50")),
    }
}

/// Market-side gate inputs (the gate-adapter unit tests' fixture), with positions we control.
pub struct Base(pub Arc<Held>, pub Arc<FakeClock>);
impl GateContext for Base {
    #[allow(clippy::too_many_lines)]
    pub fn inputs(&self, _: &OrderIntent) -> Option<GateInputsOwned> {
        let held = self.0.0.lock().unwrap().clone();
        let end = t0().date_naive();
        let series = (0..100u32)
            .map(|i| {
                (
                    end - Duration::days(i64::from(99 - i)),
                    Decimal::new(i64::from(i % 7) - 3, 3),
                )
            })
            .collect();
        let mut s = PortfolioSnapshot::unknown();
        s.as_of = Tri::Known(self.1.now_ist());
        s.positions = Tri::Known(held.clone());
        s.consecutive_losses = Tri::Known(0);
        s.day_pnl = Tri::Known(Decimal::ZERO);
        s.week_pnl = Tri::Known(Decimal::ZERO);
        s.week_start = Tri::Known(NaiveDate::from_ymd_opt(2026, 11, 16).unwrap());
        s.entries_today = Tri::Known(0);
        s.orders_last_minute = Tri::Known(0);
        s.orders_today = Tri::Known(0);
        s.overrides_today = Tri::Known(0);
        s.overrides_week = Tri::Known(0);
        s.kill_switch = Tri::Known(false); // the production context overrides this from the store
        s.charges_buffer = Tri::Known(d("20"));
        s.starting_cash = Tri::Known(d("250000"));
        s.realised_pnl = Tri::Known(Decimal::ZERO);
        s.equity_mtm = Tri::Known(d("250000"));
        s.marks = Tri::Known(
            held.iter()
                .map(|p| Mark {
                    symbol: p.symbol.clone(),
                    price: d("50"),
                })
                .collect(),
        );
        s.last_losing_exits = Tri::Known(vec![]);
        Some(GateInputsOwned {
            snapshot: s,
            data: DataInputs {
                inputs_as_of: Tri::Known(self.1.now_ist()),
                evidence: EvidenceInputs {
                    oos_trades: Tri::Known(100),
                    profit_factor: Tri::Known(d("2")),
                    expectancy_r: Tri::Known(d("0.3")),
                    walk_forward_pass: Tri::Known(true),
                    cost_basis: (self.0.2.lock().unwrap()).unwrap_or(Tri::Known(CostBasis::Dated)),
                    instrument_basis: Tri::Known(bazaar_risk::rules::inputs::InstrumentBasis::AsOf),
                },
                ban_list: Tri::Unknown,
                stock_fno_underlying: Tri::Known(None),
                events: EventFlags {
                    results_window: Tri::Known(false),
                    policy_day: Tri::Known(false),
                    option_on_own_expiry: Tri::Known(false),
                },
                quote_at: Tri::Unknown, // the adapter takes it from the quote
                session_open: Tri::Known(true),
                margin: MarginInputs {
                    qty: 10,
                    required: Tri::Known(d("5000")),
                    available: Tri::Known(d("250000")),
                },
            },
            mode: ModeEvidence {
                live: if self.0.3.load(SeqCst) {
                    Tri::Unknown
                } else {
                    Tri::Known(self.0.1.load(SeqCst))
                },
                ..prod_mode_evidence()
            },
            entry_zone: Tri::Known(EntryZone {
                low: d("49.5"),
                high: d("50.1"),
            }),
            exposure: Some(ExposureInputs {
                sectors: BTreeMap::from([("ABC".to_string(), "IT".to_string())]),
                returns: BTreeMap::from([("ABC".to_string(), series)]),
            }),
            defined_max_loss: None,
            instrument: Some(Instrument {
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
            }),
            stop: Some(d("40")),
            proposed_price: Some(d("50")),
            // The production context replaces this; a wrong value here would show.
            pending_exit_qty: Some(Decimal::from(9999)),
        })
    }
}

#[derive(Debug)]
pub struct KnownCost;
impl CostModel for KnownCost {
    pub fn cost(&self, _: Side, _: u32, _: Decimal) -> Tri<Decimal> {
        Tri::Known(d("20"))
    }
}

pub struct NoBaseline;
impl LimitsBaseline for NoBaseline {
    pub fn read(&self) -> Result<Baseline, BaselineError> {
        Ok(Baseline::none())
    }
}

pub struct Pnl;
impl PnlSource for Pnl {
    pub async fn day_pnl(&self) -> Result<DayPnl, SourceError> {
        tokio::task::yield_now().await;
        Ok(DayPnl {
            pnl: Decimal::ZERO,
            equity_base: d("250000"),
        })
    }
}

pub struct Fee;
impl ChargeSource for Fee {
    pub fn charge(
        &self,
        _: &str,
        _: bool,
        _: u32,
        _: Decimal,
        _: &str,
    ) -> Result<Decimal, SourceError> {
        Ok(Decimal::ONE)
    }
}

/// Fake quote feed: price is settable, the quote time is the (fake) clock's now.
pub struct QuoteState {
    pub last: Mutex<Decimal>,
    pub lag_secs: Mutex<i64>,
    pub down: AtomicBool,
    pub clock: Arc<FakeClock>,
}
pub struct Quotes(pub Arc<QuoteState>);
impl QuoteSource for Quotes {
    pub async fn quote(&self, _: &str) -> Result<QuoteSnapshot, SourceError> {
        tokio::task::yield_now().await;
        if self.0.down.load(SeqCst) {
            return Err(SourceError::Unavailable);
        }
        Ok(QuoteSnapshot {
            last: *self.0.last.lock().unwrap(),
            lower_circuit: None,
            upper_circuit: None,
            bar_volume: None,
            at_ist_rfc3339: (self.0.clock.now_ist()
                - Duration::seconds(*self.0.lag_secs.lock().unwrap()))
            .to_rfc3339(),
        })
    }
}

/// Fake broker/paper executor: fills in full, books the paper ledger and the position; or, when
/// told, loses the answer (`unknown`). Records every placement attempt.

/// Acks every send with nothing filled yet, so the order rests in `sent`; fills arrive later as
/// outcomes through the actor command under test.
pub struct Broker {
    pub placed: Arc<Mutex<Vec<u128>>>,
    pub lose: Arc<AtomicBool>,
    pub held: Arc<Held>,
    pub account: Arc<PaperAccount<SqliteStore, Fee>>,
}
impl Executor for Broker {
    pub async fn place(&self, order: &ApprovedOrder) -> Result<ExecAck, ExecError> {
        let i = order.intent();
        self.placed.lock().unwrap().push(i.id.0);
        Ok(ExecAck {
            intent_id: i.id,
            external_id: format!("paper-{}", i.id.0),
            filled_qty: 0,
            avg_price: None,
        })
    }
}

// ---- harness -------------------------------------------------------------------------------

pub struct Env {
    pub _dir: tempfile::TempDir,
    pub path: PathBuf,
    pub clock: Arc<FakeClock>,
    pub quotes: Arc<QuoteState>,
    pub held: Arc<Held>,
    pub placed: Arc<Mutex<Vec<u128>>>,
    pub lose: Arc<AtomicBool>,
}

impl Env {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(FakeClock::at(t0()));
        Self {
            path: dir.path().join("exec.db"),
            _dir: dir,
            quotes: Arc::new(QuoteState {
                last: Mutex::new(d("50")),
                lag_secs: Mutex::new(0),
                down: AtomicBool::new(false),
                clock: clock.clone(),
            }),
            clock,
            held: Arc::default(),
            placed: Arc::default(),
            lose: Arc::default(),
        }
    }
    pub fn advance(&self, secs: i64) {
        self.clock.advance(Duration::seconds(secs));
    }
    pub fn price(&self, p: &str) {
        *self.quotes.last.lock().unwrap() = d(p);
    }
    pub fn placed(&self) -> Vec<u128> {
        self.placed.lock().unwrap().clone()
    }
    pub fn intent(&self, id: u128, side: Side, qty: u32, reduce_only: bool) -> OrderIntent {
        OrderIntent {
            id: IntentId(id),
            symbol: "ABC".into(),
            side,
            qty,
            kind: OrderKind::Limit(d("50")),
            product: Product::Mis,
            reduce_only,
            created_at: self.clock.now_ist(),
        }
    }
}

pub type Pipe = BuiltPipeline<Broker, Pnl, Quotes, Base>;

pub fn calendar() -> MarketCalendar {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../config");
    MarketCalendar::from_config(
        &bazaar_core::config::load::<CalendarConfig>(std::path::Path::new(dir)).unwrap(),
    )
}

pub async fn build(env: &Env, cost: Arc<dyn CostModel>) -> (SqliteStore, Pipe) {
    build_with(env, cost, RISK).await
}

pub async fn build_with(env: &Env, cost: Arc<dyn CostModel>, risk: &str) -> (SqliteStore, Pipe) {
    let store = open_store(&env.path).await.unwrap();
    let cfg: RiskConfig = parse_str(risk).unwrap();
    let account = Arc::new(PaperAccount::new(
        store.clone(),
        Fee,
        env.clock.clone(),
        cfg.execution.paper_starting_cash_inr,
    ));
    if account.balances().await.unwrap().epoch.is_none() {
        account
            .reset(
                &bazaar_paper::account::ResetRequest {
                    reason: bazaar_paper::account::ResetReason::Initial,
                    actor: "test".into(),
                },
                &bazaar_paper::account::RefuseAll,
            )
            .await
            .unwrap();
    }
    let ports = Ports {
        executor: Broker {
            placed: env.placed.clone(),
            lose: env.lose.clone(),
            held: env.held.clone(),
            account: account.clone(),
        },
        pnl: Pnl,
        quotes: Quotes(env.quotes.clone()),
        base: Base(env.held.clone(), env.clock.clone()),
        clock: env.clock.clone(),
        calendar: calendar(),
        baseline: Arc::new(NoBaseline),
        cost,
        // Name assumed: the paper account rides in `Ports::ledger: Arc<dyn FillLedger>`; compose
        // opens the outcome engine over it and the SQLite block repo while it builds.
        ledger: account,
    };
    let pipe = build_pipeline(&store, risk, ports).await.unwrap();
    (store, pipe)
}

pub async fn state(s: &SqliteStore, id: u128) -> String {
    OrderRepo::get(s, id).await.unwrap().unwrap().state
}

pub const OWNER: &str = "owner";

/// Boot like startup does: build, reload (must succeed), spawn.
pub async fn boot(env: &Env) -> (SqliteStore, PipelineHandle, ReloadReport) {
    let (store, mut pipe) = build(env, Arc::new(KnownCost)).await;
    let rep = pipe.reload().await.unwrap();
    (store, pipe.spawn(), rep)
}

/// Books the ledger buy behind a held long of `qty` (since 2d replay refuses, and the account
/// will not write, a sell the active session never bought).
pub async fn bought(env: &Env, store: &SqliteStore, qty: u32) {
    let a = PaperAccount::new(store.clone(), Fee, env.clock.clone(), d("100000"));
    let b = FillBooking {
        ref_id: 900,
        symbol: "ABC".into(),
        is_buy: true,
        qty,
        price: d("50"),
        product: "mis".into(),
        held_qty: 0,
    };
    a.apply_fill(&b).await.unwrap();
}

// ---- slice 5a helpers ------------------------------------------------------------------------

use bazaar_core::ports::{LedgerEntry, PaperLedgerRepo};
use bazaar_execution::fills::{
    ALARM_ORDER_ROW_PENDING, ALARM_OUTCOME_NO_ORDER_ROW, ALARM_OUTCOME_ON_UNKNOWN_ROW,
    ALARM_OUTCOME_ON_UNSENT_ROW, ALARM_OVERFILL_REFUSED, ALARM_SYNTHETIC_ID_HAS_ROW,
};
pub use bazaar_execution::fills::{OrderOutcome, OutcomeError, OutcomeKind, OutcomeResult};
use bazaar_paper::cost_pool::PaperSessionId;
use bazaar_paper::cost_pool::replay::{PoolKey, replay_pools};
use bazaar_paper::fill::SYNTH_BASE;

pub const ORDER_QTY: u32 = 200;
/// The paper session of the first (Initial) reset; fills are sent under it.
pub const EPOCH: u32 = 1;

/// Boots a pipeline whose executor acks with nothing filled, then submits and approves a buy of
/// `ORDER_QTY` so the order rests in `sent` with its row, ready for outcomes.
pub async fn sent_order(env: &Env, id: u128) -> (SqliteStore, PipelineHandle) {
    let (store, h, _) = boot(env).await;
    h.submit(env.intent(id, Side::Buy, ORDER_QTY, false))
        .await
        .unwrap();
    h.decide(IntentId(id), ApprovalDecision::Approve, OWNER)
        .await
        .unwrap();
    assert_eq!(state(&store, id).await, "sent");
    (store, h)
}

pub fn fill(id: u128, cumulative_qty: u32, price: &str) -> OrderOutcome {
    OrderOutcome {
        intent_id: IntentId(id),
        kind: OutcomeKind::Fill { cumulative_qty },
        symbol: "ABC".into(),
        is_buy: true,
        product: Product::Mis,
        price: d(price),
        synthetic_square_off: false,
        send_epoch: EPOCH,
    }
}

/// Codes of the alarms currently up.
pub async fn alarms(h: &PipelineHandle) -> Vec<String> {
    h.outcome_alarms().await.unwrap()
}

pub async fn alarm_up(h: &PipelineHandle, code: &str) -> bool {
    alarms(h).await.iter().any(|c| c == code)
}

pub fn plain(id: u128, kind: OutcomeKind) -> OrderOutcome {
    OrderOutcome {
        kind,
        ..fill(id, 0, "50")
    }
}

pub async fn ledger(s: &SqliteStore) -> Vec<LedgerEntry> {
    PaperLedgerRepo::current_epoch(s).await.unwrap()
}

/// Trade lines (not charges) of one order, in ledger order.
pub fn trades(lines: &[LedgerEntry], id: u128) -> Vec<&LedgerEntry> {
    lines
        .iter()
        .filter(|e| e.ref_id == Some(id) && e.kind != "charge")
        .collect()
}

pub fn traded_qty(lines: &[LedgerEntry], id: u128) -> u32 {
    trades(lines, id)
        .iter()
        .map(|e| e.fill.as_ref().unwrap().qty)
        .sum()
}

/// A trigger that makes every order-row UPDATE fail, like a locked or full disk.
pub async fn fail_row_writes(env: &Env) {
    let mut c = SqliteConnectOptions::new()
        .filename(&env.path)
        .connect()
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER fail_row BEFORE UPDATE ON orders BEGIN SELECT RAISE(ABORT, 'disk'); END",
    )
    .execute(&mut c)
    .await
    .unwrap();
}

pub async fn heal_row_writes(env: &Env) {
    let mut c = SqliteConnectOptions::new()
        .filename(&env.path)
        .connect()
        .await
        .unwrap();
    sqlx::query("DROP TRIGGER fail_row")
        .execute(&mut c)
        .await
        .unwrap();
}

/// (order_events rows, audit_log rows) in the file DB, read through a separate connection.
pub async fn counts(env: &Env) -> (i64, i64) {
    let mut c = SqliteConnectOptions::new()
        .filename(&env.path)
        .read_only(true)
        .connect()
        .await
        .unwrap();
    let ev = sqlx::query_scalar("SELECT count(*) FROM order_events")
        .fetch_one(&mut c)
        .await
        .unwrap();
    let au = sqlx::query_scalar("SELECT count(*) FROM audit_log")
        .fetch_one(&mut c)
        .await
        .unwrap();
    (ev, au)
}

pub async fn version(s: &SqliteStore, id: u128) -> i64 {
    i64::try_from(OrderRepo::get(s, id).await.unwrap().unwrap().version).unwrap()
}

/// Every audit row of kind `outcome_refused` (name assumed), as (order_id, rule) from its payload,
/// which must be a JSON object with exactly those two string keys.
pub async fn refusal_audits(s: &SqliteStore) -> Vec<(String, String)> {
    AuditRepo::read_all(s)
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.draft.kind == "outcome_refused")
        .map(|r| {
            let v: serde_json::Value = serde_json::from_str(&r.draft.payload).unwrap();
            let o = v.as_object().unwrap();
            assert_eq!(o.len(), 2, "ids and a fixed code only: {}", r.draft.payload);
            (
                o["order_id"].as_str().unwrap().to_string(),
                o["rule"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

/// Runs raw SQL on the file DB through its own connection.
pub async fn sql(env: &Env, q: &str) {
    let mut c = SqliteConnectOptions::new()
        .filename(&env.path)
        .connect()
        .await
        .unwrap();
    sqlx::query(q).execute(&mut c).await.unwrap();
}

/// Refusal audit inserts fail (a trigger scoped to the refusal kind, so row moves still write
/// their own audit row) until `heal_refusal_audits`.
pub async fn fail_refusal_audits(env: &Env) {
    sql(
        env,
        "CREATE TRIGGER fail_audit BEFORE INSERT ON audit_log WHEN NEW.kind='outcome_refused' \
         BEGIN SELECT RAISE(ABORT, 'disk'); END",
    )
    .await;
}

pub async fn heal_refusal_audits(env: &Env) {
    sql(env, "DROP TRIGGER fail_audit").await;
}
