//! F10-slice10 slice 5a (tests first): the pipeline actor's outcome command against a temp SQLite
//! (real store, real gate adapter, fake clock, quotes and executor). AC-32: each outcome moves the
//! order row, ledger line first and row second; a cumulative fill becomes its increment once; a
//! retry or duplicate is a no-op; a terminal state never changes; a failed row write goes to a
//! bounded pending set that retries and alarms, never drops; a synthetic square-off id writes no
//! row. AC-19 (5a part): the written fill is this increment and replays into the pool.
//!
//! Names assumed (the developer's code may differ; adjust the test, not the rule):
//! `PipelineHandle::apply_outcome(OrderOutcome) -> Result<OutcomeResult, PipelineError>`,
//! `PipelineHandle::retry_pending_outcomes() -> Result<usize, PipelineError>` (entries cleared),
//! `PipelineHandle::pending_outcomes() -> Result<usize, PipelineError>`,
//! `PipelineHandle::alarm_codes() -> Result<Vec<String>, PipelineError>` (codes currently up; the
//! alarms are asserted by their `fills::ALARM_*` code, never by a count), `OrderOutcome {
//! intent_id, kind, symbol, is_buy, product, price, synthetic_square_off: bool }` (the typed
//! square-off marker, set by paper, never inferred from the id), `OutcomeKind::{Fill {
//! cumulative_qty }, Reject, SquareOffCancel, Expiry}`, `OutcomeResult::{Applied, NoOp, Pending}`,
//! a full pending set = `Err(PipelineError::Outcome(OutcomeError::PendingFull { max }))`,
//! `OutcomeError::{NotSent { state }, SyntheticIdHasRow { id }}`, `fills::{ALARM_OUTCOME_ON_UNSENT_ROW,
//! ALARM_SYNTHETIC_ID_HAS_ROW}`, `PipelineHandle::alarm_snapshot() -> Result<Vec<(String, String)>, PipelineError>` (code,
//! message of each alarm up), `OutcomeError: Display`,
//! `fills::{ALARM_ORDER_ROW_PENDING, ALARM_OUTCOME_NO_ORDER_ROW, ALARM_OUTCOME_ON_UNKNOWN_ROW,
//! ALARM_OVERFILL_REFUSED}: &str`, config key `execution.pending_outcomes_max` (loader range
//! 1..=1000), field `ExecutionSection::pending_outcomes_max`.
#![allow(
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

const RISK: &str = include_str!("../../../fixtures/config/risk.toml");
const OWNER_RISK: &str = include_str!("../../../config/risk.toml");

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}
fn t0() -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(2026, 11, 19, 11, 0, 0).unwrap()
}

// ---- fakes ---------------------------------------------------------------------------------

#[derive(Default)]
struct Held(
    Mutex<Vec<Position>>,
    /// Orders would go to the live broker.
    AtomicBool,
    /// The cost basis behind the evidence; `None` means dated.
    Mutex<Option<Tri<CostBasis>>>,
    /// The gate cannot tell whether orders would go live.
    AtomicBool,
);

fn long(qty: u32) -> Position {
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
struct Base(Arc<Held>, Arc<FakeClock>);
impl GateContext for Base {
    #[allow(clippy::too_many_lines)]
    fn inputs(&self, _: &OrderIntent) -> Option<GateInputsOwned> {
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
struct KnownCost;
impl CostModel for KnownCost {
    fn cost(&self, _: Side, _: u32, _: Decimal) -> Tri<Decimal> {
        Tri::Known(d("20"))
    }
}

struct NoBaseline;
impl LimitsBaseline for NoBaseline {
    fn read(&self) -> Result<Baseline, BaselineError> {
        Ok(Baseline::none())
    }
}

struct Pnl;
impl PnlSource for Pnl {
    async fn day_pnl(&self) -> Result<DayPnl, SourceError> {
        tokio::task::yield_now().await;
        Ok(DayPnl {
            pnl: Decimal::ZERO,
            equity_base: d("250000"),
        })
    }
}

struct Fee;
impl ChargeSource for Fee {
    fn charge(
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
struct QuoteState {
    last: Mutex<Decimal>,
    lag_secs: Mutex<i64>,
    down: AtomicBool,
    clock: Arc<FakeClock>,
}
struct Quotes(Arc<QuoteState>);
impl QuoteSource for Quotes {
    async fn quote(&self, _: &str) -> Result<QuoteSnapshot, SourceError> {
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
struct Broker {
    placed: Arc<Mutex<Vec<u128>>>,
    lose: Arc<AtomicBool>,
    held: Arc<Held>,
    account: Arc<PaperAccount<SqliteStore, Fee>>,
}
impl Executor for Broker {
    async fn place(&self, order: &ApprovedOrder) -> Result<ExecAck, ExecError> {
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

struct Env {
    _dir: tempfile::TempDir,
    path: PathBuf,
    clock: Arc<FakeClock>,
    quotes: Arc<QuoteState>,
    held: Arc<Held>,
    placed: Arc<Mutex<Vec<u128>>>,
    lose: Arc<AtomicBool>,
}

impl Env {
    fn new() -> Self {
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
    fn advance(&self, secs: i64) {
        self.clock.advance(Duration::seconds(secs));
    }
    fn price(&self, p: &str) {
        *self.quotes.last.lock().unwrap() = d(p);
    }
    fn placed(&self) -> Vec<u128> {
        self.placed.lock().unwrap().clone()
    }
    fn intent(&self, id: u128, side: Side, qty: u32, reduce_only: bool) -> OrderIntent {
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

type Pipe = BuiltPipeline<Broker, Pnl, Quotes, Base>;

fn calendar() -> MarketCalendar {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../config");
    MarketCalendar::from_config(
        &bazaar_core::config::load::<CalendarConfig>(std::path::Path::new(dir)).unwrap(),
    )
}

async fn build(env: &Env, cost: Arc<dyn CostModel>) -> (SqliteStore, Pipe) {
    build_with(env, cost, RISK).await
}

async fn build_with(env: &Env, cost: Arc<dyn CostModel>, risk: &str) -> (SqliteStore, Pipe) {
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
    };
    let pipe = build_pipeline(&store, risk, ports).await.unwrap().with_ledger(account);
    (store, pipe)
}

async fn state(s: &SqliteStore, id: u128) -> String {
    OrderRepo::get(s, id).await.unwrap().unwrap().state
}

const OWNER: &str = "owner";

/// Boot like startup does: build, reload (must succeed), spawn.
async fn boot(env: &Env) -> (SqliteStore, PipelineHandle, ReloadReport) {
    let (store, mut pipe) = build(env, Arc::new(KnownCost)).await;
    let rep = pipe.reload().await.unwrap();
    (store, pipe.spawn(), rep)
}

/// Books the ledger buy behind a held long of `qty` (since 2d replay refuses, and the account
/// will not write, a sell the active session never bought).
async fn bought(env: &Env, store: &SqliteStore, qty: u32) {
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
use bazaar_execution::pipeline::{
    OrderOutcome, OutcomeError, OutcomeKind, OutcomeResult, PipelineError,
};
use bazaar_paper::cost_pool::PaperSessionId;
use bazaar_paper::cost_pool::replay::{PoolKey, replay_pools};
use bazaar_paper::fill::SYNTH_BASE;

const ORDER_QTY: u32 = 200;

/// Boots a pipeline whose executor acks with nothing filled, then submits and approves a buy of
/// `ORDER_QTY` so the order rests in `sent` with its row, ready for outcomes.
async fn sent_order(env: &Env, id: u128) -> (SqliteStore, PipelineHandle) {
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

fn fill(id: u128, cumulative_qty: u32, price: &str) -> OrderOutcome {
    OrderOutcome {
        intent_id: IntentId(id),
        kind: OutcomeKind::Fill { cumulative_qty },
        symbol: "ABC".into(),
        is_buy: true,
        product: Product::Mis,
        price: d(price),
        synthetic_square_off: false,
    }
}

/// Codes of the alarms currently up.
async fn alarms(h: &PipelineHandle) -> Vec<String> {
    h.alarm_codes().await.unwrap()
}

async fn alarm_up(h: &PipelineHandle, code: &str) -> bool {
    alarms(h).await.iter().any(|c| c == code)
}

fn plain(id: u128, kind: OutcomeKind) -> OrderOutcome {
    OrderOutcome {
        kind,
        ..fill(id, 0, "50")
    }
}

async fn ledger(s: &SqliteStore) -> Vec<LedgerEntry> {
    PaperLedgerRepo::current_epoch(s).await.unwrap()
}

/// Trade lines (not charges) of one order, in ledger order.
fn trades(lines: &[LedgerEntry], id: u128) -> Vec<&LedgerEntry> {
    lines
        .iter()
        .filter(|e| e.ref_id == Some(id) && e.kind != "charge")
        .collect()
}

fn traded_qty(lines: &[LedgerEntry], id: u128) -> u32 {
    trades(lines, id)
        .iter()
        .map(|e| e.fill.as_ref().unwrap().qty)
        .sum()
}

/// A trigger that makes every order-row UPDATE fail, like a locked or full disk.
async fn fail_row_writes(env: &Env) {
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

async fn heal_row_writes(env: &Env) {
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
async fn counts(env: &Env) -> (i64, i64) {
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

async fn version(s: &SqliteStore, id: u128) -> i64 {
    i64::try_from(OrderRepo::get(s, id).await.unwrap().unwrap().version).unwrap()
}

// ---- AC-32 -------------------------------------------------------------------------------------

/// Each outcome kind moves the row to its state; a partial and a full fill both land.
#[tokio::test]
async fn outcome_command_moves_order_row() {
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    assert_eq!(
        h.apply_outcome(fill(1, 50, "50")).await.unwrap(),
        OutcomeResult::Applied
    );
    assert_eq!(state(&store, 1).await, "partially_filled");
    assert_eq!(
        h.apply_outcome(fill(1, ORDER_QTY, "50")).await.unwrap(),
        OutcomeResult::Applied
    );
    assert_eq!(state(&store, 1).await, "filled");

    for (id, kind, want) in [
        (2u128, OutcomeKind::Reject, "rejected"),
        (3, OutcomeKind::SquareOffCancel, "cancelled"),
        // DAY expiry of a sent order is a cancel (Expire is legal only from pending_approval)
        (4, OutcomeKind::Expiry, "cancelled"),
    ] {
        let (store, h) = sent_order(&Env::new(), id).await;
        assert_eq!(
            h.apply_outcome(plain(id, kind)).await.unwrap(),
            OutcomeResult::Applied
        );
        assert_eq!(state(&store, id).await, want, "outcome {kind:?}");
        assert!(
            trades(&ledger(&store).await, id).is_empty(),
            "no fill, no ledger trade line"
        );
    }
}

/// Ledger line first, row second: with the row write failing, the ledger already holds the fill
/// (so a later retry must not write it again), and the row is still `sent`.
#[tokio::test]
async fn outcome_command_writes_ledger_line_before_the_row() {
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    let (v0, c0) = (version(&store, 1).await, counts(&env).await);
    fail_row_writes(&env).await;
    assert_eq!(
        h.apply_outcome(fill(1, 50, "50")).await.unwrap(),
        OutcomeResult::Pending
    );
    assert_eq!(
        traded_qty(&ledger(&store).await, 1),
        50,
        "ledger line written first"
    );
    assert_eq!(state(&store, 1).await, "sent", "row not moved");
    heal_row_writes(&env).await;
    assert_eq!(counts(&env).await, c0, "no event or audit row while parked");
    assert_eq!(h.retry_pending_outcomes().await.unwrap(), 1);
    assert_eq!(state(&store, 1).await, "partially_filled");
    assert_eq!(
        traded_qty(&ledger(&store).await, 1),
        50,
        "the retry wrote no second ledger line"
    );
    assert_eq!(version(&store, 1).await, v0 + 1, "version +1");
    assert_eq!(
        counts(&env).await,
        (c0.0 + 1, c0.1 + 1),
        "one event, one audit row"
    );
    assert_eq!(h.pending_outcomes().await.unwrap(), 0, "pending set empty");
    assert!(
        !alarm_up(&h, ALARM_ORDER_ROW_PENDING).await,
        "alarm cleared"
    );
    assert_eq!(
        h.apply_outcome(fill(1, 50, "50")).await.unwrap(),
        OutcomeResult::NoOp,
        "resending the same fill"
    );
    assert_eq!(traded_qty(&ledger(&store).await, 1), 50);
    assert_eq!(counts(&env).await, (c0.0 + 1, c0.1 + 1));
}

/// 50 then 150 then 200 cumulative are the increments 50, 100, 50; a repeat of the same cumulative
/// (retry) writes nothing; the sum never exceeds the order qty.
#[tokio::test]
async fn cumulative_fill_applied_once_on_retry() {
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    let (base_v, base_c) = (version(&store, 1).await, counts(&env).await);
    assert_eq!(
        h.apply_outcome(fill(1, 50, "50")).await.unwrap(),
        OutcomeResult::Applied
    );
    assert_eq!(
        h.apply_outcome(fill(1, 50, "50")).await.unwrap(),
        OutcomeResult::NoOp,
        "retry"
    );
    assert_eq!(
        version(&store, 1).await,
        base_v + 1,
        "one move, retry added none"
    );
    assert_eq!(counts(&env).await, (base_c.0 + 1, base_c.1 + 1));
    assert_eq!(
        h.apply_outcome(fill(1, 150, "50")).await.unwrap(),
        OutcomeResult::Applied
    );
    // out of order: a lower cumulative after a higher one is late, not a negative fill
    assert_eq!(
        h.apply_outcome(fill(1, 100, "50")).await.unwrap(),
        OutcomeResult::NoOp,
        "late"
    );
    assert_eq!(
        h.apply_outcome(fill(1, 150, "50")).await.unwrap(),
        OutcomeResult::NoOp,
        "dup"
    );
    let lines = ledger(&store).await;
    let qtys: Vec<u32> = trades(&lines, 1)
        .iter()
        .map(|e| e.fill.as_ref().unwrap().qty)
        .collect();
    assert_eq!(qtys, vec![50, 100], "increments, never cumulative");
    assert_eq!(state(&store, 1).await, "partially_filled");
    // a cumulative above the order qty is refused as a whole: no line, no row change
    let (v_before, c_before) = (version(&store, 1).await, counts(&env).await);
    let over = h.apply_outcome(fill(1, ORDER_QTY + 1, "50")).await;
    assert_eq!(
        traded_qty(&ledger(&store).await, 1),
        150,
        "exactly 150, not just <= 200"
    );
    assert_eq!(
        version(&store, 1).await,
        v_before,
        "version unchanged by the refusal"
    );
    assert_eq!(
        counts(&env).await,
        c_before,
        "no event or audit row for a refusal"
    );
    assert!(
        matches!(over, Err(PipelineError::Outcome(OutcomeError::Overfill))),
        "refused by the overfill rule, not Filled and not parked: {over:?}"
    );
    assert_eq!(h.pending_outcomes().await.unwrap(), 0);
    assert!(alarm_up(&h, ALARM_OVERFILL_REFUSED).await);
    assert!(
        traded_qty(&ledger(&store).await, 1) <= ORDER_QTY,
        "ledger qty never above order qty"
    );
    assert_eq!(
        h.apply_outcome(fill(1, ORDER_QTY, "50")).await.unwrap(),
        OutcomeResult::Applied
    );
    assert_eq!(traded_qty(&ledger(&store).await, 1), ORDER_QTY);
    assert_eq!(state(&store, 1).await, "filled");
    // three Applied moves (50, 150, 200): version +3, three events, three audit rows, chain intact
    assert_eq!(version(&store, 1).await, base_v + 3);
    assert_eq!(counts(&env).await, (base_c.0 + 3, base_c.1 + 3));
    verify_chain(&AuditRepo::read_all(&store).await.unwrap()).unwrap();
}

/// A terminal state never changes: after filled, a reject, a cancel, an expiry and another fill
/// are all no-ops (each kind, not only one), and rows and ledger stay as they were.
#[tokio::test]
async fn terminal_state_never_changes() {
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    h.apply_outcome(fill(1, ORDER_QTY, "50")).await.unwrap();
    let before = ledger(&store).await;
    for kind in [
        OutcomeKind::Reject,
        OutcomeKind::SquareOffCancel,
        OutcomeKind::Expiry,
    ] {
        assert_eq!(
            h.apply_outcome(plain(1, kind)).await.unwrap(),
            OutcomeResult::NoOp,
            "{kind:?}"
        );
        assert_eq!(state(&store, 1).await, "filled");
    }
    assert_eq!(
        h.apply_outcome(fill(1, ORDER_QTY, "50")).await.unwrap(),
        OutcomeResult::NoOp
    );
    assert_eq!(ledger(&store).await, before, "the ledger is untouched");

    // and the other way: a rejected order takes no later fill
    let (store2, h2) = sent_order(&Env::new(), 2).await;
    h2.apply_outcome(plain(2, OutcomeKind::Reject))
        .await
        .unwrap();
    assert_eq!(
        h2.apply_outcome(fill(2, 10, "50")).await.unwrap(),
        OutcomeResult::NoOp
    );
    assert_eq!(state(&store2, 2).await, "rejected");
    assert!(trades(&ledger(&store2).await, 2).is_empty());
}

/// A failed row write is parked, not dropped; the set is bounded by `pending_outcomes_max`; at the
/// bound a new entry alarms and is refused loudly while every parked entry stays and retries.
#[tokio::test]
async fn pending_set_bounded_alarms_never_drops() {
    let env = Env::new();
    let (store, h, _) = boot(&env).await;
    let max = parse_str::<RiskConfig>(RISK)
        .unwrap()
        .execution
        .pending_outcomes_max;
    assert!(
        max >= 1 && max <= 1000,
        "bound comes from config within its loader range"
    );
    let n = u128::from(max);
    for id in 1..=n + 1 {
        h.submit(env.intent(id, Side::Buy, ORDER_QTY, false))
            .await
            .unwrap();
        h.decide(IntentId(id), ApprovalDecision::Approve, OWNER)
            .await
            .unwrap();
    }
    fail_row_writes(&env).await;
    assert!(!alarm_up(&h, ALARM_ORDER_ROW_PENDING).await, "quiet before");
    for id in 1..=n {
        assert_eq!(
            h.apply_outcome(fill(id, 10, "50")).await.unwrap(),
            OutcomeResult::Pending
        );
    }
    assert_eq!(
        h.pending_outcomes().await.unwrap(),
        usize::try_from(max).unwrap()
    );
    assert!(
        alarm_up(&h, ALARM_ORDER_ROW_PENDING).await,
        "a parked write alarms"
    );
    let over = h.apply_outcome(fill(n + 1, 10, "50")).await;
    assert!(
        matches!(
            over,
            Err(PipelineError::Outcome(OutcomeError::PendingFull { max: m })) if m == usize::try_from(max).unwrap()
        ),
        "one over the bound is a typed PendingFull error, never an Ok result: {over:?}"
    );
    assert!(
        alarm_up(&h, ALARM_ORDER_ROW_PENDING).await,
        "still alarming at the bound"
    );
    // pending_full_moves_no_money: the refused outcome wrote no ledger line and moved no row
    assert_eq!(
        traded_qty(&ledger(&store).await, n + 1),
        0,
        "no ledger line for the refused id"
    );
    assert_eq!(state(&store, n + 1).await, "sent");
    assert_eq!(
        h.pending_outcomes().await.unwrap(),
        usize::try_from(max).unwrap(),
        "nothing dropped"
    );
    // still failing: a retry clears none and drops none
    assert_eq!(h.retry_pending_outcomes().await.unwrap(), 0);
    assert_eq!(
        h.pending_outcomes().await.unwrap(),
        usize::try_from(max).unwrap()
    );
    // healed: every parked entry lands (one stuck entry never blocked the others)
    heal_row_writes(&env).await;
    assert_eq!(
        h.retry_pending_outcomes().await.unwrap(),
        usize::try_from(max).unwrap()
    );
    assert_eq!(h.pending_outcomes().await.unwrap(), 0);
    assert!(
        !alarm_up(&h, ALARM_ORDER_ROW_PENDING).await,
        "the pending alarm clears when the set is empty"
    );
    for id in 1..=n {
        assert_eq!(state(&store, id).await, "partially_filled");
        assert_eq!(
            traded_qty(&ledger(&store).await, id),
            10,
            "one ledger line per parked fill"
        );
    }
    // resending the refused outcome applies exactly once
    assert_eq!(
        h.apply_outcome(fill(n + 1, 10, "50")).await.unwrap(),
        OutcomeResult::Applied
    );
    assert_eq!(
        traded_qty(&ledger(&store).await, n + 1),
        10,
        "its increment, once"
    );
    assert_eq!(state(&store, n + 1).await, "partially_filled");
}

/// A late lower cumulative and an exact duplicate change neither the row (version) nor the ledger.
#[tokio::test]
async fn late_or_duplicate_outcome_is_noop() {
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    h.apply_outcome(fill(1, 150, "50")).await.unwrap();
    let row = OrderRepo::get(&store, 1).await.unwrap().unwrap();
    let lines = ledger(&store).await;
    assert_eq!(
        h.apply_outcome(fill(1, 100, "50")).await.unwrap(),
        OutcomeResult::NoOp,
        "late"
    );
    assert_eq!(
        h.apply_outcome(fill(1, 150, "50")).await.unwrap(),
        OutcomeResult::NoOp,
        "dup"
    );
    assert_eq!(
        OrderRepo::get(&store, 1).await.unwrap().unwrap(),
        row,
        "version kept"
    );
    assert_eq!(ledger(&store).await, lines);
}

/// A reject, square-off cancel or expiry of a partly filled order becomes `cancelled` keeping its
/// fills (Rejected is legal only from sent), never parked as an illegal transition.
#[tokio::test]
async fn reject_after_partial_fill_cancels_and_keeps_fills() {
    for (i, kind) in [
        OutcomeKind::Reject,
        OutcomeKind::SquareOffCancel,
        OutcomeKind::Expiry,
    ]
    .into_iter()
    .enumerate()
    {
        let (store, h) = sent_order(&Env::new(), 1).await;
        h.apply_outcome(fill(1, 50, "50")).await.unwrap();
        assert_eq!(
            h.apply_outcome(plain(1, kind)).await.unwrap(),
            OutcomeResult::Applied,
            "case {i}"
        );
        assert_eq!(state(&store, 1).await, "cancelled", "case {i}");
        assert_eq!(traded_qty(&ledger(&store).await, 1), 50, "fills kept");
        assert_eq!(h.pending_outcomes().await.unwrap(), 0);
        assert!(!alarm_up(&h, ALARM_ORDER_ROW_PENDING).await);
    }
}

/// A row in `unknown` is never moved by this command, whatever the outcome: row unchanged, no
/// ledger line, never parked, and ALARM_OUTCOME_ON_UNKNOWN_ROW is up (slice 6 resolves it).
#[tokio::test]
async fn terminal_state_never_changes_unknown_row_untouched() {
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    let mut c = SqliteConnectOptions::new()
        .filename(&env.path)
        .connect()
        .await
        .unwrap();
    sqlx::query("UPDATE orders SET state = 'unknown'")
        .execute(&mut c)
        .await
        .unwrap();
    let row = OrderRepo::get(&store, 1).await.unwrap().unwrap();
    let before = ledger(&store).await;
    assert!(!alarm_up(&h, ALARM_OUTCOME_ON_UNKNOWN_ROW).await);
    for o in [
        fill(1, 50, "50"),
        fill(1, ORDER_QTY, "50"),
        plain(1, OutcomeKind::Reject),
        plain(1, OutcomeKind::SquareOffCancel),
        plain(1, OutcomeKind::Expiry),
    ] {
        let r = h.apply_outcome(o).await.unwrap();
        assert_eq!(r, OutcomeResult::NoOp, "unknown row: nothing applied");
        let now = OrderRepo::get(&store, 1).await.unwrap().unwrap();
        assert_eq!(now.state, "unknown");
        assert_eq!(now.version, row.version, "version kept");
        assert_eq!(ledger(&store).await, before, "no ledger line");
        assert_eq!(h.pending_outcomes().await.unwrap(), 0, "never parked");
        assert!(
            alarm_up(&h, ALARM_OUTCOME_ON_UNKNOWN_ROW).await,
            "alarm up by its code"
        );
    }
}

/// Each terminal state x each outcome kind: nothing moves, the result is NoOp (never parked).
#[tokio::test]
async fn terminal_state_never_changes_for_every_kind() {
    for (end, want) in [
        (OutcomeKind::Reject, "rejected"),
        (OutcomeKind::SquareOffCancel, "cancelled"),
        (OutcomeKind::Expiry, "cancelled"),
        (
            OutcomeKind::Fill {
                cumulative_qty: ORDER_QTY,
            },
            "filled",
        ),
    ] {
        let (store, h) = sent_order(&Env::new(), 1).await;
        let first = match end {
            OutcomeKind::Fill { cumulative_qty } => fill(1, cumulative_qty, "50"),
            k => plain(1, k),
        };
        h.apply_outcome(first).await.unwrap();
        assert_eq!(state(&store, 1).await, want);
        let row = OrderRepo::get(&store, 1).await.unwrap().unwrap();
        let lines = ledger(&store).await;
        for k in [
            OutcomeKind::Reject,
            OutcomeKind::SquareOffCancel,
            OutcomeKind::Expiry,
            OutcomeKind::Fill { cumulative_qty: 10 },
        ] {
            let o = match k {
                OutcomeKind::Fill { cumulative_qty } => fill(1, cumulative_qty, "50"),
                k => plain(1, k),
            };
            assert_eq!(
                h.apply_outcome(o).await.unwrap(),
                OutcomeResult::NoOp,
                "{want} x {k:?}"
            );
        }
        assert_eq!(
            OrderRepo::get(&store, 1).await.unwrap().unwrap(),
            row,
            "{want}"
        );
        assert_eq!(ledger(&store).await, lines, "{want}");
        assert_eq!(
            h.pending_outcomes().await.unwrap(),
            0,
            "a no-op is not parked"
        );
    }
}

/// A held fill for order A keeps a later cancel for A behind it; a stuck A never blocks B.
#[tokio::test]
async fn pending_outcomes_for_one_order_apply_in_order() {
    let env = Env::new();
    let (store, h, _) = boot(&env).await;
    for id in [1u128, 2] {
        h.submit(env.intent(id, Side::Buy, ORDER_QTY, false))
            .await
            .unwrap();
        h.decide(IntentId(id), ApprovalDecision::Approve, OWNER)
            .await
            .unwrap();
    }
    fail_row_writes(&env).await;
    assert_eq!(
        h.apply_outcome(fill(1, 50, "50")).await.unwrap(),
        OutcomeResult::Pending
    );
    assert_eq!(
        h.apply_outcome(plain(1, OutcomeKind::SquareOffCancel))
            .await
            .unwrap(),
        OutcomeResult::Pending,
        "queued behind the held fill"
    );
    assert_eq!(
        h.apply_outcome(fill(2, 20, "50")).await.unwrap(),
        OutcomeResult::Pending
    );
    heal_row_writes(&env).await;
    assert_eq!(h.retry_pending_outcomes().await.unwrap(), 3);
    assert_eq!(state(&store, 1).await, "cancelled");
    assert_eq!(
        traded_qty(&ledger(&store).await, 1),
        50,
        "filled kept = ledger qty"
    );
    assert_eq!(state(&store, 2).await, "partially_filled");
}

/// A write that hangs past io_timeout is parked. SQLite's write lock is per file, so a held lock
/// stalls the LEDGER write first (a row-only hang cannot be built on SQLite; the row-write failure
/// with the ledger line already in is `outcome_command_writes_ledger_line_before_the_row`). While
/// parked: no ledger line, row still sent, no event or audit row. After the lock clears the retry
/// lands exactly one ledger line, one row move (version +1), one event and one audit row, and a
/// second retry adds nothing.
#[tokio::test(start_paused = true)]
async fn timed_out_row_write_lands_once() {
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    let (v0, c0) = (version(&store, 1).await, counts(&env).await);
    let mut c = SqliteConnectOptions::new()
        .filename(&env.path)
        .connect()
        .await
        .unwrap();
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut c)
        .await
        .unwrap();
    let r = h.apply_outcome(fill(1, 50, "50")).await.unwrap();
    assert_eq!(r, OutcomeResult::Pending, "timed out, parked");
    assert!(alarm_up(&h, ALARM_ORDER_ROW_PENDING).await);
    sqlx::query("COMMIT").execute(&mut c).await.unwrap();
    assert_eq!(state(&store, 1).await, "sent", "row not moved while parked");
    assert_eq!(counts(&env).await, c0, "no event or audit row while parked");
    h.retry_pending_outcomes().await.unwrap();
    assert_eq!(state(&store, 1).await, "partially_filled");
    assert_eq!(traded_qty(&ledger(&store).await, 1), 50, "one ledger line");
    assert_eq!(version(&store, 1).await, v0 + 1, "one row move");
    assert_eq!(
        counts(&env).await,
        (c0.0 + 1, c0.1 + 1),
        "one event, one audit row"
    );
    assert_eq!(h.pending_outcomes().await.unwrap(), 0);
    h.retry_pending_outcomes().await.unwrap();
    assert_eq!(
        traded_qty(&ledger(&store).await, 1),
        50,
        "second retry adds nothing"
    );
    assert_eq!(counts(&env).await, (c0.0 + 1, c0.1 + 1));
    assert!(!alarm_up(&h, ALARM_ORDER_ROW_PENDING).await);
}

/// Source scan (L6): the fill, partial fill, reject and cancel transitions live only in the
/// actor command's files (execution pipeline.rs, fills.rs, state.rs) across EVERY crate, and
/// `FillHandler` is no longer public.
#[test]
fn outcome_writer_is_actor_only() {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    let mut stack = vec![crates.clone()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() {
                let n = p.file_name().unwrap().to_string_lossy().to_string();
                if n != "target" && n != "tests" && n != "benches" {
                    stack.push(p);
                }
            } else if p.extension().is_some_and(|e| e == "rs")
                && p.to_string_lossy().contains("/src/")
            {
                files.push(p);
            }
        }
    }
    assert!(
        files.len() > 20,
        "the scan sees the workspace: {}",
        files.len()
    );
    for p in files {
        let rel = p
            .strip_prefix(&crates)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let allowed = [
            "execution/src/pipeline.rs",
            "execution/src/fills.rs",
            "execution/src/state.rs",
        ];
        if allowed.contains(&rel.as_str()) || rel.ends_with("tests.rs") || rel.contains("/tests/") {
            continue;
        }
        let src = std::fs::read_to_string(&p).unwrap();
        let prod = src.split("#[cfg(test)]").next().unwrap();
        for ev in ["Fill", "PartialFill", "Reject", "Cancel"] {
            assert!(
                !prod.contains(&format!("ExecEvent::{ev}")),
                "{rel}: ExecEvent::{ev} belongs to the actor command"
            );
        }
    }
    let fills = std::fs::read_to_string(crates.join("execution/src/fills.rs")).unwrap();
    assert!(
        !fills.contains("pub struct FillHandler"),
        "FillHandler stays private"
    );
}

/// A paper square-off outcome (typed `synthetic_square_off` marker) has no order row: the command
/// writes none, books no trade line and raises no alarm. An UNFLAGGED outcome whose id has no row
/// writes nothing and raises ALARM_OUTCOME_NO_ORDER_ROW, also at or above paper's `SYNTH_BASE`.
#[tokio::test]
async fn synthetic_square_off_id_writes_no_row() {
    let env = Env::new();
    let (store, h, _) = boot(&env).await;
    let before = ledger(&store).await;
    for id in [SYNTH_BASE, SYNTH_BASE | 7, u128::MAX] {
        for kind in [
            OutcomeKind::Fill { cumulative_qty: 5 },
            OutcomeKind::SquareOffCancel,
        ] {
            let mut o = plain(id, kind);
            o.synthetic_square_off = true;
            assert_eq!(h.apply_outcome(o).await.unwrap(), OutcomeResult::NoOp);
        }
        assert!(
            OrderRepo::get(&store, id).await.unwrap().is_none(),
            "no row for {id}"
        );
    }
    assert_eq!(
        h.pending_outcomes().await.unwrap(),
        0,
        "skipped, not parked"
    );
    assert_eq!(ledger(&store).await, before, "no ledger line");
    assert!(
        !alarm_up(&h, ALARM_OUTCOME_NO_ORDER_ROW).await,
        "a flagged square-off is expected, not an alarm"
    );
    // unflagged: the id alone never marks a square-off, so each of these alarms and writes nothing
    for id in [SYNTH_BASE, SYNTH_BASE | 7, SYNTH_BASE - 1] {
        let r = h.apply_outcome(fill(id, 5, "50")).await;
        assert!(
            !matches!(r, Ok(OutcomeResult::Applied | OutcomeResult::Pending)),
            "{id}: {r:?}"
        );
        assert!(OrderRepo::get(&store, id).await.unwrap().is_none());
        assert!(
            alarm_up(&h, ALARM_OUTCOME_NO_ORDER_ROW).await,
            "unflagged id {id} raises by code"
        );
        assert_eq!(h.pending_outcomes().await.unwrap(), 0);
        assert_eq!(ledger(&store).await, before);
    }
}

/// An outcome for an order id the store has never seen creates no row and no ledger trade line,
/// raises ALARM_OUTCOME_NO_ORDER_ROW and is never parked.
#[tokio::test]
async fn unknown_order_id_writes_nothing() {
    let env = Env::new();
    let (store, h, _) = boot(&env).await;
    let before = ledger(&store).await.len();
    let _ = h.apply_outcome(fill(777, 5, "50")).await;
    assert!(OrderRepo::get(&store, 777).await.unwrap().is_none());
    assert_eq!(ledger(&store).await.len(), before);
    assert!(alarm_up(&h, ALARM_OUTCOME_NO_ORDER_ROW).await);
    assert_eq!(h.pending_outcomes().await.unwrap(), 0);
}

/// The new bound is a config key with core bounds: missing, zero and above the max are refused.
#[test]
fn pending_outcomes_max_is_bounded_in_core_config() {
    let key = "pending_outcomes_max";
    let stripped = |v: &str| {
        let mut out = String::new();
        for l in RISK.lines() {
            if l.starts_with(key) {
                out.push_str(&format!("{key} = {v}\n"));
            } else {
                out.push_str(l);
                out.push('\n');
            }
        }
        out
    };
    assert!(
        RISK.contains(key),
        "fixtures/config/risk.toml and config/risk.toml carry the key"
    );
    assert!(OWNER_RISK.contains(key));
    assert!(
        parse_str::<RiskConfig>(&stripped("0")).is_err(),
        "zero refused"
    );
    assert!(
        parse_str::<RiskConfig>(&stripped("1001")).is_err(),
        "above the max refused"
    );
    assert!(parse_str::<RiskConfig>(&stripped("1")).is_ok());
    assert!(parse_str::<RiskConfig>(&stripped("1000")).is_ok());
    let without: String = RISK
        .lines()
        .filter(|l| !l.starts_with(key))
        .map(|l| format!("{l}\n"))
        .collect();
    assert!(
        parse_str::<RiskConfig>(&without).is_err(),
        "missing refused"
    );
}

// ---- AC-19 (5a part) --------------------------------------------------------------------------

/// The fill the command writes: exact symbol, this increment (50 then 100, never 150), product,
/// signed amount = qty x price exactly, trade line preceded by its charge, one ref_id, and the
/// replay of the stored lines gives the pool the order's cumulative fill.
#[tokio::test]
async fn booked_fill_round_trips_into_pool() {
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    h.apply_outcome(fill(1, 50, "50.05")).await.unwrap();
    h.apply_outcome(fill(1, 150, "51.10")).await.unwrap();
    let lines = ledger(&store).await;
    let t = trades(&lines, 1);
    assert_eq!(t.len(), 2);
    for (e, qty, price) in [(t[0], 50u32, "50.05"), (t[1], 100, "51.10")] {
        assert_eq!(e.kind, "buy");
        let f = e.fill.as_ref().unwrap();
        assert_eq!(
            (f.symbol.as_str(), f.qty, f.product.as_str()),
            ("ABC", qty, "mis")
        );
        assert_eq!(
            e.amount,
            -(d(price) * Decimal::from(qty)),
            "buy < 0, qty x price exactly"
        );
    }
    let charges = lines
        .iter()
        .filter(|e| e.ref_id == Some(1) && e.kind == "charge")
        .count();
    assert_eq!(charges, 2, "one charge per fill");
    let replayed = replay_pools(
        lines.iter().map(bazaar_paper::account::replay_line),
        t0().date_naive(),
    )
    .unwrap();
    let key = PoolKey {
        session: PaperSessionId::new(1).unwrap(),
        symbol: "ABC".into(),
        product: Product::Mis,
    };
    assert_eq!(
        replayed.pools[&key].qty(),
        150,
        "the pool holds the sum of the increments"
    );
}

// ---- reviewers' cases (code-reviewer, security-reviewer 2026-12-17T18:16) ------------------------

/// Every move of the row is version +1 with exactly one order_event and one audit row; every
/// no-op or refusal leaves version and both counts as they were.
#[tokio::test]
async fn outcome_command_moves_order_row_version_event_audit_counts() {
    for (i, (kind, partial_first)) in [
        (OutcomeKind::Fill { cumulative_qty: 50 }, false),
        (
            OutcomeKind::Fill {
                cumulative_qty: ORDER_QTY,
            },
            false,
        ),
        (OutcomeKind::Reject, false),
        (OutcomeKind::SquareOffCancel, false),
        (OutcomeKind::Expiry, false),
        (OutcomeKind::Reject, true),
    ]
    .into_iter()
    .enumerate()
    {
        let env = Env::new();
        let (store, h) = sent_order(&env, 1).await;
        if partial_first {
            h.apply_outcome(fill(1, 50, "50")).await.unwrap();
        }
        let (v0, (e0, a0)) = (version(&store, 1).await, counts(&env).await);
        let o = plain(1, kind);
        let o = OrderOutcome { kind, ..o };
        assert_eq!(
            h.apply_outcome(o).await.unwrap(),
            OutcomeResult::Applied,
            "case {i}"
        );
        assert_eq!(version(&store, 1).await, v0 + 1, "case {i}: version +1");
        assert_eq!(
            counts(&env).await,
            (e0 + 1, a0 + 1),
            "case {i}: one event, one audit"
        );
        // the same outcome again is a no-op: nothing moves
        let o = OrderOutcome {
            kind,
            ..plain(1, kind)
        };
        let r = h.apply_outcome(o).await.unwrap();
        assert_eq!(r, OutcomeResult::NoOp, "case {i}: repeat");
        assert_eq!(version(&store, 1).await, v0 + 1, "case {i}: version kept");
        assert_eq!(
            counts(&env).await,
            (e0 + 1, a0 + 1),
            "case {i}: counts kept"
        );
    }
}

/// The key's refusals (missing, 0, 1001) name `pending_outcomes_max`, not only fail; the
/// committed owner file carries 64 with its source and verified_on and the actor holds no second
/// literal for the bound.
#[test]
fn pending_outcomes_max_refusals_name_the_key_and_owner_value_is_64() {
    let key = "pending_outcomes_max";
    let with = |v: Option<&str>| {
        let mut out = String::new();
        for l in RISK.lines() {
            match (l.starts_with(key), v) {
                (true, Some(v)) => out.push_str(&format!("{key} = {v}\n")),
                (true, None) => {}
                _ => {
                    out.push_str(l);
                    out.push('\n');
                }
            }
        }
        out
    };
    for v in [None, Some("0"), Some("1001")] {
        let e = parse_str::<RiskConfig>(&with(v)).unwrap_err().to_string();
        assert!(e.contains(key), "{v:?}: the refusal names the key: {e}");
    }
    let owner = parse_str::<RiskConfig>(OWNER_RISK).unwrap();
    assert_eq!(owner.execution.pending_outcomes_max, 64, "owner Q324 value");
    let lines: Vec<&str> = OWNER_RISK.lines().collect();
    let at = lines.iter().position(|l| l.starts_with(key)).unwrap();
    let near = lines[at.saturating_sub(1)..=at].join(" ");
    assert!(
        near.contains("source") && near.contains("verified_on"),
        "the key carries its source and verified_on: {near}"
    );
    // no second literal for the bound in the execution crate
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../execution/src");
    for entry in std::fs::read_dir(&dir).unwrap() {
        let p = entry.unwrap().path();
        let src = std::fs::read_to_string(&p).unwrap();
        let prod = src.split("#[cfg(test)]").next().unwrap();
        for l in prod
            .lines()
            .filter(|l| l.to_lowercase().contains("pending"))
        {
            let code = l.split("//").next().unwrap();
            assert!(
                !code.contains("64") && !code.contains("1000"),
                "{}: second literal for the pending bound: {l}",
                p.display()
            );
        }
    }
}

/// With the pending set at max, a duplicate, a terminal-state outcome, an Unknown-row outcome and
/// a flagged square-off each still answer by their own rule (NoOp), take no slot and never return
/// PendingFull; only a NEW row-write failure gets PendingFull.
#[tokio::test]
async fn full_set_does_not_block_noop_paths() {
    let env = Env::new();
    let (store, h, _) = boot(&env).await;
    let max = parse_str::<RiskConfig>(RISK)
        .unwrap()
        .execution
        .pending_outcomes_max;
    let n = u128::from(max);
    let (dup, term, unk) = (n + 1, n + 2, n + 3);
    for id in 1..=n + 3 {
        h.submit(env.intent(id, Side::Buy, ORDER_QTY, false))
            .await
            .unwrap();
        h.decide(IntentId(id), ApprovalDecision::Approve, OWNER)
            .await
            .unwrap();
    }
    h.apply_outcome(fill(dup, 10, "50")).await.unwrap();
    h.apply_outcome(fill(term, ORDER_QTY, "50")).await.unwrap();
    let unk_row = OrderRepo::get(&store, unk).await.unwrap().unwrap().intent_id.to_string();
    let mut c = SqliteConnectOptions::new()
        .filename(&env.path)
        .connect()
        .await
        .unwrap();
    sqlx::query("UPDATE orders SET state = 'unknown' WHERE order_id = ?")
        .bind(unk_row)
        .execute(&mut c)
        .await
        .unwrap();
    fail_row_writes(&env).await;
    for id in 1..=n {
        assert_eq!(
            h.apply_outcome(fill(id, 10, "50")).await.unwrap(),
            OutcomeResult::Pending
        );
    }
    let full = usize::try_from(max).unwrap();
    assert_eq!(h.pending_outcomes().await.unwrap(), full);
    let mut square = plain(SYNTH_BASE, OutcomeKind::SquareOffCancel);
    square.synthetic_square_off = true;
    for (what, o) in [
        ("duplicate", fill(dup, 10, "50")),
        ("terminal", plain(term, OutcomeKind::Reject)),
        ("unknown row", fill(unk, 10, "50")),
        ("flagged square-off", square),
    ] {
        let r = h.apply_outcome(o).await;
        assert!(
            matches!(r, Ok(OutcomeResult::NoOp)),
            "{what}: answers by its own rule, not PendingFull: {r:?}"
        );
        assert_eq!(h.pending_outcomes().await.unwrap(), full, "{what}: no slot");
    }
    assert!(alarm_up(&h, ALARM_OUTCOME_ON_UNKNOWN_ROW).await);
    let over = h.apply_outcome(fill(dup, 20, "50")).await;
    assert!(
        matches!(
            over,
            Err(PipelineError::Outcome(OutcomeError::PendingFull { max: m })) if m == full
        ),
        "a new row-write failure is the only PendingFull: {over:?}"
    );
    assert_eq!(
        traded_qty(&ledger(&store).await, dup),
        10,
        "the PendingFull refusal wrote no ledger line"
    );
}

/// A flagged outcome whose id HAS a real row is refused with `SyntheticIdHasRow` (neither applied
/// nor skipped: a mis-set flag and an id collision cannot be told apart): no ledger line, row,
/// event or audit row moves, nothing is parked, and its alarm is up by code. Both a fill and a
/// cancel are refused, and an order with the same flag-free outcome still works afterwards.
#[tokio::test]
async fn synthetic_flag_cannot_bypass_a_real_row() {
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    let (row0, ledger0, c0) = (
        OrderRepo::get(&store, 1).await.unwrap().unwrap(),
        ledger(&store).await,
        counts(&env).await,
    );
    assert!(!alarm_up(&h, ALARM_SYNTHETIC_ID_HAS_ROW).await);
    for kind in [
        OutcomeKind::Fill { cumulative_qty: 50 },
        OutcomeKind::SquareOffCancel,
    ] {
        let mut o = plain(1, kind);
        o.synthetic_square_off = true;
        let r = h.apply_outcome(o).await;
        assert!(
            matches!(r, Err(PipelineError::Outcome(OutcomeError::SyntheticIdHasRow { id })) if id == 1),
            "{kind:?}: refused by the synthetic-id rule, not NotSent or NoOp: {r:?}"
        );
        assert_eq!(OrderRepo::get(&store, 1).await.unwrap().unwrap(), row0);
        assert_eq!(ledger(&store).await, ledger0, "no ledger line");
        assert_eq!(counts(&env).await, c0, "no event, no audit row");
        assert_eq!(h.pending_outcomes().await.unwrap(), 0, "not parked");
        assert!(alarm_up(&h, ALARM_SYNTHETIC_ID_HAS_ROW).await);
    }
    assert!(
        !alarm_up(&h, ALARM_OUTCOME_NO_ORDER_ROW).await,
        "other code stays quiet"
    );
    assert_eq!(
        h.apply_outcome(fill(1, 50, "50")).await.unwrap(),
        OutcomeResult::Applied,
        "the unflagged outcome is the real one"
    );
}

/// An outcome for an order not yet sent (pending_approval) is refused with `NotSent { state }`
/// BEFORE any ledger write: nothing moves, nothing is parked, the alarm is up by code. A declined
/// row stays a plain NoOp (a different rule), so a half-right "everything unsent errors" fails.
#[tokio::test]
async fn outcome_on_unsent_row_is_refused_before_the_ledger() {
    let env = Env::new();
    let (store, h, _) = boot(&env).await;
    h.submit(env.intent(1, Side::Buy, ORDER_QTY, false))
        .await
        .unwrap();
    assert_eq!(state(&store, 1).await, "pending_approval");
    let (row0, ledger0, c0) = (
        OrderRepo::get(&store, 1).await.unwrap().unwrap(),
        ledger(&store).await,
        counts(&env).await,
    );
    for kind in [
        OutcomeKind::Fill { cumulative_qty: 50 },
        OutcomeKind::Reject,
        OutcomeKind::SquareOffCancel,
        OutcomeKind::Expiry,
    ] {
        let r = h.apply_outcome(plain(1, kind)).await;
        assert!(
            matches!(
                &r,
                Err(PipelineError::Outcome(OutcomeError::NotSent { state })) if format!("{state:?}").to_lowercase().contains("pending")
            ),
            "{kind:?}: refused by the not-sent rule: {r:?}"
        );
        assert_eq!(OrderRepo::get(&store, 1).await.unwrap().unwrap(), row0);
        assert_eq!(ledger(&store).await, ledger0, "no ledger line");
        assert_eq!(counts(&env).await, c0);
        assert_eq!(h.pending_outcomes().await.unwrap(), 0, "never parked");
        assert!(alarm_up(&h, ALARM_OUTCOME_ON_UNSENT_ROW).await);
    }
    // an approved-but-not-sent row is refused the same way (the row is set directly: the fake
    // executor sends at approval)
    let env4 = Env::new();
    let (store4, h4) = sent_order(&env4, 4).await;
    let mut c = SqliteConnectOptions::new()
        .filename(&env4.path)
        .connect()
        .await
        .unwrap();
    sqlx::query("UPDATE orders SET state = 'approved'")
        .execute(&mut c)
        .await
        .unwrap();
    let (row4, ledger4, c4) = (
        OrderRepo::get(&store4, 4).await.unwrap().unwrap(),
        ledger(&store4).await,
        counts(&env4).await,
    );
    for kind in [
        OutcomeKind::Fill { cumulative_qty: 50 },
        OutcomeKind::Reject,
    ] {
        let r = h4.apply_outcome(plain(4, kind)).await;
        assert!(
            matches!(
                &r,
                Err(PipelineError::Outcome(OutcomeError::NotSent { state })) if format!("{state:?}").to_lowercase().contains("approved")
            ),
            "approved row, {kind:?}: {r:?}"
        );
        assert_eq!(OrderRepo::get(&store4, 4).await.unwrap().unwrap(), row4);
        assert_eq!(ledger(&store4).await, ledger4);
        assert_eq!(counts(&env4).await, c4);
        assert_eq!(h4.pending_outcomes().await.unwrap(), 0);
        assert!(alarm_up(&h4, ALARM_OUTCOME_ON_UNSENT_ROW).await);
    }
    // a declined order is terminal: NoOp, not NotSent
    h.submit(env.intent(2, Side::Buy, ORDER_QTY, false))
        .await
        .unwrap();
    h.decide(IntentId(2), ApprovalDecision::Decline, OWNER)
        .await
        .unwrap();
    assert_eq!(state(&store, 2).await, "declined");
    assert_eq!(
        h.apply_outcome(fill(2, 10, "50")).await.unwrap(),
        OutcomeResult::NoOp
    );
}

/// Alarm codes are the exact strings named in AC-32; alarm messages and the PendingFull and
/// Overfill error text carry ids and counts only (no price, account id or path).
#[tokio::test]
async fn alarms_and_errors_carry_ids_and_counts_only() {
    assert_eq!(ALARM_ORDER_ROW_PENDING, "order_row_pending");
    assert_eq!(ALARM_OUTCOME_NO_ORDER_ROW, "outcome_no_order_row");
    assert_eq!(ALARM_OUTCOME_ON_UNKNOWN_ROW, "outcome_on_unknown_row");
    assert_eq!(ALARM_OVERFILL_REFUSED, "overfill_refused");
    assert_eq!(ALARM_OUTCOME_ON_UNSENT_ROW, "outcome_on_unsent_row");
    assert_eq!(ALARM_SYNTHETIC_ID_HAS_ROW, "synthetic_id_has_row");
    let env = Env::new();
    let (store, h, _) = boot(&env).await;
    let max = parse_str::<RiskConfig>(RISK)
        .unwrap()
        .execution
        .pending_outcomes_max;
    let n = u128::from(max);
    for id in 1..=n + 1 {
        h.submit(env.intent(id, Side::Buy, ORDER_QTY, false))
            .await
            .unwrap();
        h.decide(IntentId(id), ApprovalDecision::Approve, OWNER)
            .await
            .unwrap();
    }
    let price = "73.37";
    let over = h.apply_outcome(fill(n + 1, ORDER_QTY + 1, price)).await;
    let over_text = format!("{:?}", over.as_ref().unwrap_err());
    let over_disp = match over {
        Err(PipelineError::Outcome(e)) => e.to_string(),
        other => panic!("expected the overfill error: {other:?}"),
    };
    h.apply_outcome(fill(777_777, 5, price)).await.ok();
    h.submit(env.intent(n + 2, Side::Buy, ORDER_QTY, false))
        .await
        .unwrap();
    let unsent = match h.apply_outcome(fill(n + 2, 5, price)).await {
        Err(PipelineError::Outcome(e @ OutcomeError::NotSent { .. })) => e.to_string(),
        other => panic!("expected NotSent: {other:?}"),
    };
    let mut flagged = fill(1, 5, price);
    flagged.synthetic_square_off = true;
    let synth = match h.apply_outcome(flagged).await {
        Err(PipelineError::Outcome(e @ OutcomeError::SyntheticIdHasRow { .. })) => e.to_string(),
        other => panic!("expected SyntheticIdHasRow: {other:?}"),
    };
    fail_row_writes(&env).await;
    for id in 1..=n {
        h.apply_outcome(fill(id, 10, price)).await.unwrap();
    }
    let full = h.apply_outcome(fill(n + 1, 10, price)).await;
    let full_disp = match full {
        Err(PipelineError::Outcome(e @ OutcomeError::PendingFull { .. })) => e.to_string(),
        other => panic!("expected PendingFull: {other:?}"),
    };
    let snap = h.alarm_snapshot().await.unwrap();
    let mut texts: Vec<String> = vec![over_text, over_disp, full_disp, unsent, synth];
    texts.extend(snap.iter().map(|(c, m)| format!("{c} {m}")));
    for code in [
        ALARM_ORDER_ROW_PENDING,
        ALARM_OVERFILL_REFUSED,
        ALARM_OUTCOME_NO_ORDER_ROW,
        ALARM_OUTCOME_ON_UNSENT_ROW,
        ALARM_SYNTHETIC_ID_HAS_ROW,
    ] {
        assert!(snap.iter().any(|(c, _)| c == code), "{code} is up");
    }
    let path = env.path.to_string_lossy().to_string();
    for t in &texts {
        assert!(!t.contains(price), "no price in: {t}");
        assert!(!t.contains(&path), "no path in: {t}");
        assert!(!t.contains("owner"), "no account or user in: {t}");
    }
    let _ = store;
}

/// A reduce-only sell fill books amount = +qty x price exactly and its charge line is
/// -(ChargeSource value); the buy side's charge line carries the same amount (AC-19, minor).
#[tokio::test]
async fn sell_outcome_books_positive_amount_and_charge() {
    let env = Env::new();
    let (store, h, _) = boot(&env).await;
    bought(&env, &store, 200).await;
    env.held.0.lock().unwrap().push(long(200));
    h.submit(env.intent(1, Side::Sell, 200, true))
        .await
        .unwrap();
    env.advance(2);
    h.decide(IntentId(1), ApprovalDecision::Approve, OWNER)
        .await
        .unwrap();
    assert_eq!(state(&store, 1).await, "sent");
    let mut o = fill(1, 80, "52.35");
    o.is_buy = false;
    assert_eq!(h.apply_outcome(o).await.unwrap(), OutcomeResult::Applied);
    let lines = ledger(&store).await;
    let t = trades(&lines, 1);
    assert_eq!(t.len(), 1);
    let f = t[0].fill.as_ref().unwrap();
    assert_eq!(
        (f.symbol.as_str(), f.qty, f.product.as_str()),
        ("ABC", 80, "mis")
    );
    assert_eq!(t[0].kind, "sell");
    assert_eq!(
        t[0].amount,
        d("52.35") * Decimal::from(80),
        "sell > 0, qty x price exactly"
    );
    let charges: Vec<_> = lines
        .iter()
        .filter(|e| e.ref_id == Some(1) && e.kind == "charge")
        .collect();
    assert_eq!(charges.len(), 1);
    assert_eq!(
        charges[0].amount,
        -Decimal::ONE,
        "charge = -(ChargeSource value)"
    );
}

// ---- risk-guardian money-path lines (2026-12-17T18:19 / 18:31) -------------------------------

async fn sql(env: &Env, q: &str) {
    let mut c = SqliteConnectOptions::new()
        .filename(&env.path)
        .connect()
        .await
        .unwrap();
    sqlx::query(sqlx::AssertSqlSafe(q.to_owned())).execute(&mut c).await.unwrap();
}

/// A ledger INSERT that fails leaves the row where it was: sent, same version, no event or audit
/// row; the result is not Applied (the row never claims a fill the ledger lacks).
#[tokio::test]
async fn ledger_write_failure_never_advances_row() {
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    let (row0, c0) = (
        OrderRepo::get(&store, 1).await.unwrap().unwrap(),
        counts(&env).await,
    );
    let ledger0 = ledger(&store).await;
    sql(
        &env,
        "CREATE TRIGGER fail_ledger BEFORE INSERT ON paper_ledger BEGIN SELECT RAISE(ABORT, 'disk'); END",
    )
    .await;
    let r = h.apply_outcome(fill(1, 50, "50")).await;
    assert!(
        !matches!(r, Ok(OutcomeResult::Applied)),
        "a failed ledger write is never Applied: {r:?}"
    );
    assert_eq!(
        OrderRepo::get(&store, 1).await.unwrap().unwrap(),
        row0,
        "row untouched"
    );
    assert_eq!(counts(&env).await, c0, "no event, no audit row");
    assert_eq!(ledger(&store).await, ledger0, "no ledger line");
}

/// A trigger that fails the orders UPDATE only for order A holds A and B; one retry lands B (one
/// ledger line) while A stays held with the alarm up; after A heals it lands once, alarm clears.
#[tokio::test]
async fn stuck_entry_never_blocks_others() {
    let env = Env::new();
    let (store, h, _) = boot(&env).await;
    for id in [1u128, 2] {
        h.submit(env.intent(id, Side::Buy, ORDER_QTY, false))
            .await
            .unwrap();
        h.decide(IntentId(id), ApprovalDecision::Approve, OWNER)
            .await
            .unwrap();
    }
    let a = OrderRepo::get(&store, 1).await.unwrap().unwrap().intent_id.to_string();
    // A first, so a retry loop that stops at the first failure never reaches B
    fail_row_writes(&env).await;
    assert_eq!(
        h.apply_outcome(fill(1, 50, "50")).await.unwrap(),
        OutcomeResult::Pending
    );
    assert_eq!(
        h.apply_outcome(fill(2, 70, "50")).await.unwrap(),
        OutcomeResult::Pending
    );
    heal_row_writes(&env).await;
    sql(
        &env,
        &format!(
            "CREATE TRIGGER fail_a BEFORE UPDATE ON orders WHEN OLD.order_id = '{a}' BEGIN SELECT RAISE(ABORT, 'disk'); END"
        ),
    )
    .await;
    assert_eq!(h.pending_outcomes().await.unwrap(), 2, "A and B held");
    assert_eq!(
        h.retry_pending_outcomes().await.unwrap(),
        1,
        "B lands, A stays"
    );
    assert_eq!(state(&store, 2).await, "partially_filled");
    assert_eq!(
        traded_qty(&ledger(&store).await, 2),
        70,
        "B: increments 20 and 50, once each"
    );
    assert_eq!(state(&store, 1).await, "sent");
    assert_eq!(h.pending_outcomes().await.unwrap(), 1);
    assert!(
        alarm_up(&h, ALARM_ORDER_ROW_PENDING).await,
        "alarm up while A is held"
    );
    sql(&env, "DROP TRIGGER fail_a").await;
    assert_eq!(h.retry_pending_outcomes().await.unwrap(), 1);
    assert_eq!(state(&store, 1).await, "partially_filled");
    assert_eq!(traded_qty(&ledger(&store).await, 1), 50, "A lands once");
    assert_eq!(h.pending_outcomes().await.unwrap(), 0);
    assert!(
        !alarm_up(&h, ALARM_ORDER_ROW_PENDING).await,
        "alarm clears when empty"
    );
}

/// The bound is read from the loaded config: with the key set to 2 and to 3 (never the committed
/// value) the held count and `PendingFull { max }` follow that value, so any literal fails.
#[tokio::test]
async fn pending_bound_read_from_loaded_config_not_a_literal() {
    for n in [2u128, 3] {
        let risk: String = RISK
            .lines()
            .map(|l| {
                if l.starts_with("pending_outcomes_max") {
                    format!("pending_outcomes_max = {n}\n")
                } else {
                    format!("{l}\n")
                }
            })
            .collect();
        let env = Env::new();
        let (store, mut pipe) = build_with(&env, Arc::new(KnownCost), &risk).await;
        pipe.reload().await.unwrap();
        let h = pipe.spawn();
        for id in 1..=n + 1 {
            h.submit(env.intent(id, Side::Buy, ORDER_QTY, false))
                .await
                .unwrap();
            h.decide(IntentId(id), ApprovalDecision::Approve, OWNER)
                .await
                .unwrap();
        }
        fail_row_writes(&env).await;
        for id in 1..=n {
            assert_eq!(
                h.apply_outcome(fill(id, 10, "50")).await.unwrap(),
                OutcomeResult::Pending
            );
        }
        assert_eq!(
            h.pending_outcomes().await.unwrap(),
            usize::try_from(n).unwrap(),
            "N={n}"
        );
        let over = h.apply_outcome(fill(n + 1, 10, "50")).await;
        assert!(
            matches!(
                over,
                Err(PipelineError::Outcome(OutcomeError::PendingFull { max })) if max == usize::try_from(n).unwrap()
            ),
            "N={n}: {over:?}"
        );
        assert_eq!(
            traded_qty(&ledger(&store).await, n + 1),
            0,
            "N={n}: no money moved"
        );
    }
}
