//! Slice 27a (AC-271..AC-275): `Idempotency-Key` replay on the decision route and the
//! `decision_unconfirmed` reply. The real router in-process, the real pipeline over a temp SQLite
//! store, with a fake gate, quote source and executor and injected store failures. No broker.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unused_async_trait_impl
)]

mod common;

use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{
        Arc, Mutex, Once, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering::SeqCst},
    },
};

use axum::{
    body::Body,
    http::{Request, header},
};
use bazaar_cli::compose::open_store;
use bazaar_core::{
    clock::Clock,
    config::{RiskConfig, parse_str},
    ports::{
        ApprovalDecision, ApprovalRepo, AuditDraft, ChainFn, KillSwitchRepo, OrderRecord,
        OrderRepo, QuoteSnapshot, QuoteSource, RepoError, SourceError,
    },
    testutil::FakeClock,
};
use bazaar_execution::{
    audit::chain_hash,
    executor::{ApprovedOrder, ExecAck, ExecError, Executor},
    killswitch::{EngageCounter, KillSwitch, ReleaseError},
    pipeline::{GateOutcome, GatePort, Guarded, Pipeline, PipelineConfig, PipelineHandle},
    types::{IntentId, OrderIntent, OrderKind, Product},
};
use bazaar_paper::account::{
    ChargeSource, FillBooking, PaperAccount, RefuseAll, ResetReason, ResetRequest,
};
use bazaar_risk::types::Side;
use bazaar_server::state::{IDEMPOTENCY_CAP, KillSwitchRead, KillSwitchReading, ReadFuture};
use bazaar_store::SqliteStore;
use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use common::{HOST, ORIGIN, TestApp, body_bytes};
use rust_decimal::Decimal;
use serde_json::Value;
use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};
use tokio::sync::Notify;

const RISK: &str = include_str!("../../../fixtures/config/risk.toml");
const KEY: &str = "key-27a-0000001";
const APPROVE: &str = r#"{"decision":"approve"}"#;
const DECLINE: &str = r#"{"decision":"decline"}"#;
const UNCONFIRMED_DETAIL: &str = "Your decision was recorded, but its result could not be saved. \
                                  Do not approve again: check this order on the Orders screen.";
const BLOCK_REASON: &str = "position cap: Rs 25,000 is over the limit";

// ---- fakes ------------------------------------------------------------------------------------

/// Gate with a scripted verdict, counting runs.
struct FakeGate {
    verdict: Mutex<GateOutcome>,
    runs: AtomicU32,
    seen_last: Mutex<Option<Decimal>>,
}

impl GatePort for FakeGate {
    fn gate(&self, _: &OrderIntent, q: Option<&QuoteSnapshot>) -> GateOutcome {
        *self.seen_last.lock().unwrap() = q.map(|q| q.last);
        self.runs.fetch_add(1, SeqCst);
        self.verdict.lock().unwrap().clone()
    }
}

/// Quote feed counting calls, with a settable price (Rs 50 until a test moves it).
#[derive(Default)]
struct QuoteState {
    calls: AtomicU32,
    moved_to: Mutex<Option<Decimal>>,
}

#[derive(Clone, Default)]
struct FeedQuote(Arc<QuoteState>);

impl QuoteSource for FeedQuote {
    async fn quote(&self, _: &str) -> Result<QuoteSnapshot, SourceError> {
        self.0.calls.fetch_add(1, SeqCst);
        let moved = *self.0.moved_to.lock().unwrap();
        Ok(QuoteSnapshot {
            last: moved.unwrap_or_else(|| Decimal::from(50)),
            lower_circuit: None,
            upper_circuit: None,
            bar_volume: None,
            at_ist_rfc3339: "2026-11-19T11:00:00+05:30".into(),
        })
    }
}

/// Rs 1 per fill.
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

type Account = PaperAccount<SqliteStore, Fee>;

#[derive(Default)]
struct ExecState {
    /// A successful `place` books its fill here: cash and charges move like a paper fill.
    account: OnceLock<Arc<Account>>,
    placed: Mutex<Vec<IntentId>>,
    /// `Some` makes `place` fail with this error (the call is still counted).
    fail_place: Mutex<Option<ExecError>>,
    /// `Some` makes the pre-send guard refuse.
    refuse_peek: Mutex<Option<ExecError>>,
    hold: AtomicBool,
    /// Makes `place` panic: the pipeline task dies after it took the decision (27b3).
    panic_place: AtomicBool,
    entered: Notify,
    release: Notify,
}

#[derive(Clone, Default)]
struct FakeExec(Arc<ExecState>);

impl Executor for FakeExec {
    async fn place(&self, order: &ApprovedOrder) -> Result<ExecAck, ExecError> {
        self.0.placed.lock().unwrap().push(order.intent().id);
        if self.0.hold.load(SeqCst) {
            self.0.entered.notify_one();
            self.0.release.notified().await;
        }
        assert!(
            !self.0.panic_place.load(SeqCst),
            "test: the pipeline task dies mid-send"
        );
        if let Some(e) = self.0.fail_place.lock().unwrap().clone() {
            return Err(e);
        }
        if let Some(account) = self.0.account.get() {
            let i = order.intent();
            account
                .apply_fill(&FillBooking {
                    ref_id: i.id.0,
                    symbol: i.symbol.clone(),
                    is_buy: true,
                    qty: i.qty,
                    price: Decimal::from(50),
                    product: i.product.as_str().into(),
                    held_qty: 0,
                })
                .await
                .map_err(|_| ExecError::Storage)?;
        }
        Ok(ExecAck {
            intent_id: order.intent().id,
            external_id: "fake".into(),
            filled_qty: order.intent().qty,
            avg_price: None,
        })
    }
}

/// Stub repo: an `EngageCounter` can only be made inside a `KillSwitch`.
struct NoKillRepo;
impl KillSwitchRepo for NoKillRepo {
    async fn is_engaged(&self) -> Result<bool, RepoError> {
        Ok(false)
    }
    async fn set(&self, _: bool, _: &str, _: AuditDraft, _: ChainFn) -> Result<(), RepoError> {
        Ok(())
    }
}

impl Guarded for FakeExec {
    async fn peek(&self, _: &OrderIntent, _: DateTime<Tz>) -> Result<(), ExecError> {
        self.0
            .refuse_peek
            .lock()
            .unwrap()
            .clone()
            .map_or(Ok(()), Err)
    }
    async fn engage(&self, _: &str, _: &str) -> Result<(), ExecError> {
        Ok(())
    }
    async fn release(&self, _: &str, _: &str) -> Result<(), ReleaseError> {
        Ok(())
    }
    async fn release_if(&self, _: &str, _: &str, _: &str) -> Result<(), ReleaseError> {
        Ok(())
    }
    fn engage_counter(&self) -> Arc<EngageCounter> {
        KillSwitch::new(
            NoKillRepo,
            Arc::new(FakeClock::at(
                chrono_tz::Asia::Kolkata
                    .with_ymd_and_hms(2026, 11, 19, 11, 0, 0)
                    .unwrap(),
            )),
            "RELEASE KILL SWITCH".into(),
            true,
        )
        .expect("test kill switch")
        .engage_counter()
    }
    fn latch_flag(&self) -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }
}

#[derive(Default)]
struct Faults {
    /// Fail every `advance` whose new state is this.
    advance_to: Mutex<Option<&'static str>>,
    /// Fail the atomic decision write with this error.
    decide: Mutex<Option<RepoError>>,
    decide_calls: AtomicU32,
}

/// The real SQLite store with injectable write failures.
#[derive(Clone)]
struct FaultStore {
    inner: SqliteStore,
    faults: Arc<Faults>,
}

impl OrderRepo for FaultStore {
    async fn insert(
        &self,
        order: OrderRecord,
        audit: AuditDraft,
        chain: ChainFn,
    ) -> Result<(), RepoError> {
        OrderRepo::insert(&self.inner, order, audit, chain).await
    }
    async fn get(&self, id: u128) -> Result<Option<OrderRecord>, RepoError> {
        OrderRepo::get(&self.inner, id).await
    }
    async fn advance(
        &self,
        id: u128,
        version: u32,
        new_state: String,
        event: String,
        audit: AuditDraft,
        chain: ChainFn,
    ) -> Result<u32, RepoError> {
        let failing = *self.faults.advance_to.lock().unwrap();
        if failing == Some(new_state.as_str()) {
            return Err(RepoError::Unavailable);
        }
        self.inner
            .advance(id, version, new_state, event, audit, chain)
            .await
    }
    async fn list_in_state(&self, state: &str, limit: u32) -> Result<Vec<OrderRecord>, RepoError> {
        self.inner.list_in_state(state, limit).await
    }
}

impl ApprovalRepo for FaultStore {
    async fn decide_and_advance(
        &self,
        id: u128,
        decision: ApprovalDecision,
        actor: &str,
        version: u32,
        new_state: String,
        event: String,
        audit: AuditDraft,
        chain: ChainFn,
    ) -> Result<u32, RepoError> {
        self.faults.decide_calls.fetch_add(1, SeqCst);
        let failing = self
            .faults
            .decide
            .lock()
            .unwrap()
            .as_ref()
            .map(|e| matches!(e, RepoError::Conflict));
        match failing {
            Some(true) => return Err(RepoError::Conflict),
            Some(false) => return Err(RepoError::Unavailable),
            None => {}
        }
        self.inner
            .decide_and_advance(id, decision, actor, version, new_state, event, audit, chain)
            .await
    }
    async fn reconcile_stray_decisions(
        &self,
        ts: &str,
        chain: ChainFn,
    ) -> Result<Vec<u128>, RepoError> {
        self.inner.reconcile_stray_decisions(ts, chain).await
    }
}

struct QuietKill;
impl KillSwitchRead for QuietKill {
    fn read(&self) -> ReadFuture<'_> {
        Box::pin(async {
            KillSwitchReading {
                engaged: false,
                reason: None,
                readable: true,
                latched: false,
            }
        })
    }
}

// ---- log capture (event fields only, so a request span cannot satisfy an assertion) ----------

thread_local! {
    static EVENTS: RefCell<Vec<(tracing::Level, String)>> = const { RefCell::new(Vec::new()) };
}

struct Capture;

struct Line(String);
impl tracing::field::Visit for Line {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        use std::fmt::Write as _;
        let _ = write!(self.0, "{}={value:?};", field.name());
    }
}

impl tracing::Subscriber for Capture {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut line = Line(String::new());
        event.record(&mut line);
        EVENTS.with(|e| e.borrow_mut().push((*event.metadata().level(), line.0)));
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// Start capturing on this test's thread (the current-thread runtime runs the router and the
/// pipeline task on it).
fn capture_logs() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        tracing::subscriber::set_global_default(Capture).expect("only subscriber in this binary");
    });
    EVENTS.with(|e| e.borrow_mut().clear());
}

fn events() -> Vec<(tracing::Level, String)> {
    EVENTS.with(|e| e.borrow().clone())
}

// ---- rig --------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct Reply {
    status: u16,
    content_type: String,
    retry_after: Option<String>,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("not JSON ({e}), status {}", self.status))
    }
}

/// Everything a decision can move: executor calls, gate runs, orders, approvals, audit rows.
#[derive(Debug, PartialEq, Eq)]
struct Moved {
    placed: Vec<IntentId>,
    gate_runs: u32,
    decide_calls: u32,
    orders: Vec<(String, String)>,
    approvals: Vec<(String, String)>,
    audit: Vec<(String, String)>,
    quote_calls: u32,
    /// Paper ledger: every cash and charge line with its intent.
    ledger: Vec<(String, String)>,
}

struct Rig {
    app: TestApp,
    cookie: String,
    csrf: String,
    handle: PipelineHandle,
    exec: FakeExec,
    gate: Arc<FakeGate>,
    quotes: FeedQuote,
    faults: Arc<Faults>,
    clock: Arc<FakeClock>,
    db: PathBuf,
    _dir: tempfile::TempDir,
}

/// A Rs 25,000 buy: 500 shares at a Rs 50 limit.
fn intent(id: u128, clock: &FakeClock) -> OrderIntent {
    OrderIntent {
        id: IntentId(id),
        symbol: "ABC".into(),
        side: Side::Buy,
        qty: 500,
        kind: OrderKind::Limit(Decimal::from(50)),
        product: Product::Mis,
        reduce_only: false,
        created_at: clock.now_ist(),
    }
}

fn pass() -> GateOutcome {
    GateOutcome::Pass {
        risk_inr: Decimal::from(500),
    }
}

async fn rig(seed: &[u128]) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("t.db");
    let clock = Arc::new(FakeClock::at(
        chrono_tz::Asia::Kolkata
            .with_ymd_and_hms(2026, 11, 19, 11, 0, 0)
            .unwrap(),
    ));
    let inner = open_store(&db).await.unwrap();
    for &id in seed {
        let draft = AuditDraft {
            ts_ist_rfc3339: clock.now_ist().to_rfc3339(),
            actor: "seed".into(),
            kind: "proposed".into(),
            payload: format!("{{\"intent\":\"{}\"}}", IntentId(id)),
        };
        OrderRepo::insert(
            &inner,
            OrderRecord {
                intent_id: id,
                version: 0,
                state: "pending_approval".into(),
                payload: intent(id, &clock).to_payload(),
            },
            draft,
            chain_hash,
        )
        .await
        .unwrap();
    }
    let risk: RiskConfig = parse_str(RISK).unwrap();
    let account = Arc::new(Account::new(
        inner.clone(),
        Fee,
        clock.clone(),
        risk.execution.paper_starting_cash_inr,
    ));
    account
        .reset(
            &ResetRequest {
                reason: ResetReason::Initial,
                actor: "test".into(),
            },
            &RefuseAll,
        )
        .await
        .unwrap();
    let faults = Arc::new(Faults::default());
    let store = FaultStore {
        inner,
        faults: faults.clone(),
    };
    let exec = FakeExec::default();
    assert!(exec.0.account.set(account).is_ok());
    let quotes = FeedQuote::default();
    let gate = Arc::new(FakeGate {
        verdict: Mutex::new(pass()),
        runs: AtomicU32::new(0),
        seen_last: Mutex::new(None),
    });
    let mut pipe = Pipeline::new(
        exec.clone(),
        gate.clone(),
        quotes.clone(),
        Arc::new(store.clone()),
        store,
        PipelineConfig::from_section(&risk.execution),
        clock.clone(),
    );
    pipe.reload().await.unwrap();
    let handle = pipe.spawn();
    let wired = handle.clone();
    let app = TestApp::with_state(false, |s| s.with_pipeline(wired, Arc::new(QuietKill)));
    let cookie = app.login().await;
    let me = common::body_json(app.get("/api/v1/auth/me", Some(&cookie)).await).await;
    let csrf = me["csrf_token"].as_str().unwrap().to_owned();
    Rig {
        app,
        cookie,
        csrf,
        handle,
        exec,
        gate,
        quotes,
        faults,
        clock,
        db,
        _dir: dir,
    }
}

fn hex(id: u128) -> String {
    format!("{id:032x}")
}

impl Rig {
    async fn send(&self, id: u128, key: &str, body: &str, cookie: bool, csrf: bool) -> Reply {
        let cookie = cookie.then_some(self.cookie.as_str());
        self.send_as(&hex(id), key, body, cookie, ORIGIN, csrf)
            .await
    }

    async fn send_as(
        &self,
        id: &str,
        key: &str,
        body: &str,
        cookie: Option<&str>,
        origin: &str,
        csrf: bool,
    ) -> Reply {
        let mut b = Request::post(format!("/api/v1/approvals/{id}/decision"))
            .header(header::HOST, HOST)
            .header(header::ORIGIN, origin)
            .header(header::CONTENT_TYPE, "application/json")
            .header("idempotency-key", key);
        if let Some(c) = cookie {
            b = b.header(header::COOKIE, c);
        }
        if csrf {
            b = b.header("x-csrf-token", &self.csrf);
        }
        let res = self
            .app
            .send(b.body(Body::from(body.to_owned())).unwrap())
            .await;
        let status = res.status().as_u16();
        let text = |name: header::HeaderName| {
            res.headers()
                .get(name)
                .map(|v| v.to_str().unwrap().to_owned())
        };
        let content_type = text(header::CONTENT_TYPE).unwrap_or_default();
        let retry_after = text(header::RETRY_AFTER);
        Reply {
            status,
            content_type,
            retry_after,
            body: body_bytes(res).await,
        }
    }

    /// Paper cash and charges paid, from the real ledger.
    async fn money(&self) -> (Decimal, Decimal) {
        let account = self.exec.0.account.get().unwrap();
        let b = account.balances().await.unwrap();
        (b.cash, b.charges_paid)
    }

    /// Drop the request while `place` is held (client gone or request timeout), then let the
    /// pipeline finish. Returns after the decision and everything queued behind it ran.
    async fn drop_mid_send(&self) {
        self.exec.0.hold.store(true, SeqCst);
        tokio::select! {
            biased;
            () = self.exec.0.entered.notified() => {}
            res = self.post(1, KEY, APPROVE) => panic!("answered while held: {}", res.status),
        }
        self.exec.0.hold.store(false, SeqCst);
        self.exec.0.release.notify_one();
        // Queued behind the held decision in the pipeline, so it answers only after it.
        let probe = self.post(1, "key-probe-000001", APPROVE).await;
        assert_already_decided(&probe, "probe");
        for _ in 0..200 {
            tokio::task::yield_now().await;
        }
    }

    async fn post(&self, id: u128, key: &str, body: &str) -> Reply {
        self.send(id, key, body, true, true).await
    }

    async fn rows(&self, sql: &str) -> Vec<(String, String)> {
        let mut c = SqliteConnectOptions::new()
            .filename(&self.db)
            .read_only(true)
            .connect()
            .await
            .unwrap();
        // Test-only SQL built from constants and numbers made in this file.
        sqlx::query_as(sqlx::AssertSqlSafe(sql.to_owned()))
            .fetch_all(&mut c)
            .await
            .unwrap()
    }

    async fn state_of(&self, id: u128) -> String {
        self.rows(&format!(
            "SELECT state, '' FROM orders WHERE order_id = '{id}'"
        ))
        .await[0]
            .0
            .clone()
    }

    async fn moved(&self) -> Moved {
        let placed = self.exec.0.placed.lock().unwrap().clone();
        let ledger = self
            .rows(
                "SELECT kind, amount || ' ' || COALESCE(ref_id, '') FROM paper_ledger ORDER BY id",
            )
            .await;
        Moved {
            quote_calls: self.quotes.0.calls.load(SeqCst),
            ledger,
            placed,
            gate_runs: self.gate.runs.load(SeqCst),
            decide_calls: self.faults.decide_calls.load(SeqCst),
            orders: self
                .rows("SELECT order_id, state FROM orders ORDER BY order_id")
                .await,
            approvals: self.rows("SELECT decision, actor FROM approvals").await,
            audit: self
                .rows("SELECT kind, actor FROM audit_log ORDER BY seq")
                .await,
        }
    }

    fn set_gate(&self, v: GateOutcome) {
        *self.gate.verdict.lock().unwrap() = v;
    }
    fn fail_advance(&self, state: Option<&'static str>) {
        *self.faults.advance_to.lock().unwrap() = state;
    }
    fn fail_decide(&self, e: Option<RepoError>) {
        *self.faults.decide.lock().unwrap() = e;
    }
    fn fail_place(&self, e: Option<ExecError>) {
        *self.exec.0.fail_place.lock().unwrap() = e;
    }
    fn refuse_peek(&self, e: Option<ExecError>) {
        *self.exec.0.refuse_peek.lock().unwrap() = e;
    }
    fn placed(&self) -> usize {
        self.exec.0.placed.lock().unwrap().len()
    }
    fn heal(&self) {
        self.fail_advance(None);
        self.fail_decide(None);
        self.fail_place(None);
        self.refuse_peek(None);
        self.set_gate(pass());
    }
}

fn assert_unconfirmed(r: &Reply, label: &str) {
    assert_eq!(r.status, 500, "{label}: {}", r.json());
    assert_eq!(r.content_type, "application/problem+json", "{label}");
    assert_eq!(r.retry_after, None, "{label}");
    let v = r.json();
    assert_eq!(v["code"], "decision_unconfirmed", "{label}: {v}");
    assert_eq!(v["detail"], UNCONFIRMED_DETAIL, "{label}");
    let text = v.to_string().to_lowercase();
    for banned in ["retry", "nothing changed", "storage_unavailable"] {
        assert!(!text.contains(banned), "{label}: says {banned}: {v}");
    }
}

fn assert_already_decided(r: &Reply, label: &str) {
    assert_eq!(r.status, 409, "{label}: {}", r.json());
    let v = r.json();
    assert_eq!(v["code"], "already_decided", "{label}: {v}");
    let detail = v["detail"].as_str().unwrap().to_lowercase();
    assert!(detail.contains("nothing was sent again"), "{label}: {v}");
    assert!(!detail.contains("retry"), "{label}: {v}");
}

fn assert_requeued(r: &Reply, label: &str) {
    assert_eq!(r.status, 503, "{label}: {}", r.json());
    assert_eq!(r.json()["code"], "storage_unavailable", "{label}");
}

// ---- AC-271 -----------------------------------------------------------------------------------

struct Finishing {
    name: &'static str,
    body: &'static str,
    arrange: fn(&Rig),
    outcome: &'static str,
    detail: Option<&'static str>,
    state: &'static str,
    placed: usize,
    approval_rows: usize,
}

fn finishing_cases() -> Vec<Finishing> {
    let case = |name, body, arrange, outcome, detail, state, placed, approval_rows| Finishing {
        name,
        body,
        arrange,
        outcome,
        detail,
        state,
        placed,
        approval_rows,
    };
    vec![
        case(
            "declined",
            DECLINE,
            |_| {},
            "declined",
            None,
            "declined",
            0,
            1,
        ),
        case(
            "expired",
            APPROVE,
            |r| r.clock.advance(chrono::Duration::seconds(301)),
            "expired",
            None,
            "expired",
            0,
            0,
        ),
        case("placed", APPROVE, |_| {}, "placed", None, "filled", 1, 1),
        case(
            "placed_unrecorded",
            APPROVE,
            |r| r.fail_advance(Some("filled")),
            "placed_unrecorded",
            None,
            "sent",
            1,
            1,
        ),
        case(
            "blocked",
            APPROVE,
            |r| r.set_gate(GateOutcome::Block(BLOCK_REASON.into())),
            "blocked",
            Some(BLOCK_REASON),
            "blocked",
            0,
            0,
        ),
        case(
            "quote_drifted",
            APPROVE,
            |r| {
                r.set_gate(GateOutcome::Drifted {
                    new_risk: Decimal::new(61250, 2),
                });
            },
            "quote_drifted",
            Some("new_risk=612.50"),
            "blocked",
            0,
            0,
        ),
        case(
            "guard_blocked",
            APPROVE,
            |r| r.refuse_peek(Some(ExecError::KillSwitch)),
            "guard_blocked",
            Some("kill switch engaged"),
            "blocked",
            0,
            1,
        ),
        case(
            "exec_failed rejected",
            APPROVE,
            |r| r.fail_place(Some(ExecError::InsufficientFunds)),
            "exec_failed",
            Some("execution"),
            "rejected",
            1,
            1,
        ),
        case(
            "exec_failed unknown send",
            APPROVE,
            |r| r.fail_place(Some(ExecError::Unknown)),
            "exec_failed",
            Some("execution"),
            "unknown",
            1,
            1,
        ),
    ]
}

#[tokio::test]
async fn every_finishing_outcome_replays_under_its_key_ac271() {
    for c in finishing_cases() {
        let name = c.name;
        let r = rig(&[1]).await;
        (c.arrange)(&r);
        let first = r.post(1, KEY, c.body).await;
        assert_eq!(first.status, 200, "{name}: {}", first.json());
        let v = first.json();
        assert_eq!(v["outcome"], c.outcome, "{name}: {v}");
        assert_eq!(v["detail"].as_str(), c.detail, "{name}: {v}");
        assert_eq!(r.state_of(1).await, c.state, "{name}");
        assert_eq!(r.placed(), c.placed, "{name}");
        let after_first = r.moved().await;
        assert_eq!(after_first.approvals.len(), c.approval_rows, "{name}");

        // Everything that made the first reply is gone: only a replay can repeat it.
        r.heal();
        for n in 0..2 {
            let again = r.post(1, KEY, c.body).await;
            assert_eq!(again, first, "{name}: retry {n}");
        }
        assert_eq!(r.moved().await, after_first, "{name}");
    }
}

#[tokio::test]
async fn blocked_approve_then_same_key_retry_returns_blocked_ac271() {
    let r = rig(&[1]).await;
    r.set_gate(GateOutcome::Block(BLOCK_REASON.into()));
    let first = r.post(1, KEY, APPROVE).await;
    assert_eq!(first.status, 200);
    assert_eq!(first.json()["outcome"], "blocked");
    assert_eq!(first.json()["detail"], BLOCK_REASON);
    assert_eq!(r.gate.runs.load(SeqCst), 1);

    // The gate would now pass: a second run would place the Rs 25,000 order.
    r.set_gate(pass());
    let again = r.post(1, KEY, APPROVE).await;
    assert_eq!(again.status, 200, "never 409: {}", again.json());
    assert_eq!(again, first);
    assert_eq!(r.gate.runs.load(SeqCst), 1, "never a second gate run");
    assert_eq!(r.placed(), 0);
    assert_eq!(r.state_of(1).await, "blocked");
}

#[tokio::test]
async fn replay_never_calls_the_executor_again_ac271() {
    for (name, arrange, status) in [
        ("placed", (|_| {}) as fn(&Rig), 200),
        ("placed_unrecorded", |r| r.fail_advance(Some("filled")), 200),
        (
            "exec_failed",
            |r| r.fail_place(Some(ExecError::Unknown)),
            200,
        ),
        (
            "unconfirmed after send",
            |r| {
                r.fail_place(Some(ExecError::InsufficientFunds));
                r.fail_advance(Some("rejected"));
            },
            500,
        ),
    ] {
        let r = rig(&[1]).await;
        arrange(&r);
        let first = r.post(1, KEY, APPROVE).await;
        assert_eq!(first.status, status, "{name}: {}", first.json());
        assert_eq!(r.placed(), 1, "{name}");
        r.heal();
        // Past the approval TTL too: the remembered reply does not turn into another outcome.
        r.clock.advance(chrono::Duration::seconds(600));
        for _ in 0..3 {
            assert_eq!(r.post(1, KEY, APPROVE).await, first, "{name}");
        }
        assert_eq!(r.placed(), 1, "{name}: one placement only");
        assert_eq!(r.gate.runs.load(SeqCst), 1, "{name}");
    }
}

// ---- AC-272 -----------------------------------------------------------------------------------

/// A failure after the order left `pending_approval`, by the write that fails.
struct PostPending {
    name: &'static str,
    arrange: fn(&Rig),
    state: &'static str,
    placed: usize,
}

fn post_pending_cases() -> Vec<PostPending> {
    vec![
        PostPending {
            name: "send write fails",
            arrange: |r| r.fail_advance(Some("sent")),
            state: "approved",
            placed: 0,
        },
        PostPending {
            name: "guard refusal write fails",
            arrange: |r| {
                r.refuse_peek(Some(ExecError::InvalidInput("raw-guard-text-9q")));
                r.fail_advance(Some("blocked"));
            },
            state: "approved",
            placed: 0,
        },
        PostPending {
            name: "kill switch refusal write fails",
            arrange: |r| {
                r.refuse_peek(Some(ExecError::KillSwitch));
                r.fail_advance(Some("blocked"));
            },
            state: "approved",
            placed: 0,
        },
        PostPending {
            name: "reject write fails after the send",
            arrange: |r| {
                r.fail_place(Some(ExecError::InvalidInput("raw-exec-text-7z")));
                r.fail_advance(Some("rejected"));
            },
            state: "sent",
            placed: 1,
        },
        PostPending {
            name: "unknown-outcome write fails after the send",
            arrange: |r| {
                r.fail_place(Some(ExecError::Unknown));
                r.fail_advance(Some("unknown"));
            },
            state: "sent",
            placed: 1,
        },
    ]
}

#[tokio::test]
async fn post_pending_failure_is_unconfirmed_not_retry_ac272() {
    for c in post_pending_cases() {
        let name = c.name;
        let r = rig(&[1]).await;
        (c.arrange)(&r);
        let first = r.post(1, KEY, APPROVE).await;
        assert_unconfirmed(&first, name);
        assert_eq!(r.state_of(1).await, c.state, "{name}");
        assert_eq!(r.placed(), c.placed, "{name}");
        let after = r.moved().await;
        assert_eq!(after.approvals.len(), 1, "{name}: decision row is written");

        // The owner approving again under a new key gets 409, never a second send.
        r.heal();
        let new_key = r.post(1, "key-27a-0000002", APPROVE).await;
        assert_already_decided(&new_key, name);
        assert_eq!(r.moved().await, after, "{name}");
    }
}

#[tokio::test]
async fn unconfirmed_is_logged_with_category_ac272() {
    capture_logs();
    for (n, c) in post_pending_cases().into_iter().enumerate() {
        let name = c.name;
        let id = 0xabc0 + n as u128;
        let r = rig(&[id]).await;
        (c.arrange)(&r);
        EVENTS.with(|e| e.borrow_mut().clear());
        assert_unconfirmed(&r.post(id, KEY, APPROVE).await, name);
        let seen = events();
        let intent = IntentId(id).to_string();
        let errors: Vec<&String> = seen
            .iter()
            .filter(|(level, line)| *level == tracing::Level::ERROR && line.contains(&intent))
            .map(|(_, line)| line)
            .collect();
        assert_eq!(
            errors.len(),
            1,
            "{name}: one error event with the intent id, got {seen:?}"
        );
        let category = errors[0].to_lowercase();
        assert!(
            category.contains("storage") || category.contains("execution"),
            "{name}: no fixed category in {category}"
        );
        let token = r.cookie.split_once('=').unwrap().1;
        let secrets = [
            KEY,
            token,
            r.csrf.as_str(),
            "raw-guard-text-9q",
            "raw-exec-text-7z",
        ];
        for banned in secrets {
            for (_, line) in &seen {
                assert!(!line.contains(banned), "{name}: log holds {banned}: {line}");
            }
        }
        let reply = String::from_utf8(r.post(id, KEY, APPROVE).await.body).unwrap();
        for banned in secrets {
            assert!(!reply.contains(banned), "{name}: reply holds {banned}");
        }
    }
}

#[tokio::test]
async fn unconfirmed_replays_under_key_ac272() {
    for c in post_pending_cases() {
        let name = c.name;
        let r = rig(&[1]).await;
        (c.arrange)(&r);
        let first = r.post(1, KEY, APPROVE).await;
        assert_unconfirmed(&first, name);
        let after = r.moved().await;
        r.heal();
        for _ in 0..2 {
            assert_eq!(r.post(1, KEY, APPROVE).await, first, "{name}");
        }
        assert_eq!(r.moved().await, after, "{name}");
    }
}

// ---- AC-273 -----------------------------------------------------------------------------------

#[tokio::test]
async fn requeued_storage_failure_is_not_remembered_ac273() {
    struct Case {
        name: &'static str,
        body: &'static str,
        arrange: fn(&Rig),
        then: &'static str,
        placed: usize,
    }
    let cases = [
        Case {
            name: "approve write unavailable",
            body: APPROVE,
            arrange: |r| r.fail_decide(Some(RepoError::Unavailable)),
            then: "placed",
            placed: 1,
        },
        Case {
            name: "approve write lost a race, still pending",
            body: APPROVE,
            arrange: |r| r.fail_decide(Some(RepoError::Conflict)),
            then: "placed",
            placed: 1,
        },
        Case {
            name: "decline write unavailable",
            body: DECLINE,
            arrange: |r| r.fail_decide(Some(RepoError::Unavailable)),
            then: "declined",
            placed: 0,
        },
        Case {
            name: "gate-block write unavailable",
            body: APPROVE,
            arrange: |r| {
                r.set_gate(GateOutcome::Block(BLOCK_REASON.into()));
                r.fail_advance(Some("blocked"));
            },
            then: "placed",
            placed: 1,
        },
        Case {
            name: "expiry write unavailable",
            body: APPROVE,
            arrange: |r| {
                r.clock.advance(chrono::Duration::seconds(301));
                r.fail_advance(Some("expired"));
            },
            then: "expired",
            placed: 0,
        },
    ];
    for c in cases {
        let name = c.name;
        let r = rig(&[1]).await;
        (c.arrange)(&r);
        assert_requeued(&r.post(1, KEY, c.body).await, name);
        assert_eq!(r.state_of(1).await, "pending_approval", "{name}");
        let one = r.moved().await;
        assert_eq!((one.placed.len(), one.approvals.len()), (0, 0), "{name}");

        // Same key, still broken: the decision runs again (not replayed, not 409).
        assert_requeued(&r.post(1, KEY, c.body).await, name);
        let two = r.moved().await;
        assert!(
            two.gate_runs + two.decide_calls > one.gate_runs + one.decide_calls
                || name.starts_with("expiry"),
            "{name}: the retry did not run the decision: {one:?} {two:?}"
        );

        r.heal();
        let ok = r.post(1, KEY, c.body).await;
        assert_eq!(ok.status, 200, "{name}: {}", ok.json());
        assert_eq!(ok.json()["outcome"], c.then, "{name}");
        assert_eq!(r.placed(), c.placed, "{name}");
        assert_eq!(r.post(1, KEY, c.body).await, ok, "{name}: now remembered");
        assert_eq!(r.placed(), c.placed, "{name}");
    }
}

#[tokio::test]
async fn unknown_intent_is_404_and_not_remembered_ac273() {
    let r = rig(&[]).await;
    let first = r.post(99, KEY, APPROVE).await;
    assert_eq!(first.status, 404);
    assert_eq!(first.json()["code"], "not_found");
    // The intent now exists: the same key must run the decision, not repeat the 404.
    r.handle.submit(intent(99, &r.clock)).await.unwrap();
    let again = r.post(99, KEY, APPROVE).await;
    assert_eq!(again.status, 200, "{}", again.json());
    assert_eq!(again.json()["outcome"], "placed");
    assert_eq!(r.placed(), 1);
}

#[tokio::test]
async fn same_key_other_decision_is_422_ac273() {
    for (name, arrange, body, other) in [
        ("placed", (|_| {}) as fn(&Rig), APPROVE, DECLINE),
        (
            "blocked",
            |r| r.set_gate(GateOutcome::Block(BLOCK_REASON.into())),
            APPROVE,
            DECLINE,
        ),
        (
            "unconfirmed",
            |r| r.fail_advance(Some("sent")),
            APPROVE,
            DECLINE,
        ),
        ("declined", |_| {}, DECLINE, APPROVE),
    ] {
        let r = rig(&[1]).await;
        arrange(&r);
        let first = r.post(1, KEY, body).await;
        let before = r.moved().await;
        r.heal();
        let res = r.post(1, KEY, other).await;
        assert_eq!(res.status, 422, "{name}: {}", res.json());
        assert_eq!(res.json()["code"], "validation_error", "{name}");
        assert_eq!(
            res.json()["errors"][0]["field"],
            "Idempotency-Key",
            "{name}"
        );
        assert_eq!(r.moved().await, before, "{name}");
        assert_eq!(
            r.post(1, KEY, body).await,
            first,
            "{name}: first reply kept"
        );
    }
}

#[tokio::test]
async fn key_is_scoped_to_the_intent_ac273() {
    let r = rig(&[1, 2]).await;
    let one = r.post(1, KEY, DECLINE).await;
    assert_eq!(one.json()["outcome"], "declined");
    let two = r.post(2, KEY, APPROVE).await;
    assert_eq!(two.status, 200, "{}", two.json());
    assert_eq!(two.json()["outcome"], "placed");
    assert_eq!(r.exec.0.placed.lock().unwrap().clone(), vec![IntentId(2)]);
}

#[tokio::test]
async fn replay_still_needs_session_and_csrf_ac273() {
    let r = rig(&[1]).await;
    r.fail_advance(Some("sent"));
    assert_unconfirmed(&r.post(1, KEY, APPROVE).await, "first");
    r.heal();
    let before = r.moved().await;
    let id = hex(1);
    let live = Some(r.cookie.as_str());
    let dead = Some("bz_session=deadbeef");
    let evil = "http://evil.example";
    for (name, cookie, origin, csrf, status, code) in [
        ("no session", None, ORIGIN, true, 401, "unauthenticated"),
        ("dead session", dead, ORIGIN, true, 401, "unauthenticated"),
        ("foreign origin", live, evil, true, 403, "forbidden_origin"),
        ("no csrf", live, ORIGIN, false, 403, "csrf_invalid"),
    ] {
        let res = r.send_as(&id, KEY, APPROVE, cookie, origin, csrf).await;
        assert_eq!(res.status, status, "{name}: {}", res.json());
        assert_eq!(res.json()["code"], code, "{name}");
    }
    assert_eq!(r.moved().await, before);
}

/// The other spelling of the same id is the same intent: replayed, not decided again.
#[tokio::test]
async fn upper_case_id_replays_under_the_same_key_ac273() {
    let r = rig(&[0xabc]).await;
    let first = r.post(0xabc, KEY, APPROVE).await;
    assert_eq!(first.json()["outcome"], "placed");
    let before = r.moved().await;
    let upper = hex(0xabc).to_uppercase();
    let again = r
        .send_as(&upper, KEY, APPROVE, Some(&r.cookie), ORIGIN, true)
        .await;
    assert_eq!(again, first);
    assert_eq!(r.moved().await, before);
}

/// Refused requests are never stored, so any number of them evicts nothing.
#[tokio::test]
async fn refused_requests_never_evict_a_remembered_reply_ac273() {
    let r = rig(&[1]).await;
    let first = r.post(1, KEY, APPROVE).await;
    assert_eq!(first.json()["outcome"], "placed");
    let before = r.moved().await;
    for n in 0..=IDEMPOTENCY_CAP {
        let key = format!("refused-{n:08}");
        let unknown = r.post(5000, &key, APPROVE).await;
        assert_eq!(unknown.json()["code"], "not_found");
        assert_already_decided(&r.post(1, &key, APPROVE).await, "new key");
        let body = r.post(1, &key, r#"{"decision":"maybe"}"#).await;
        assert_eq!(body.status, 422);
        let anon = r.send(1, &key, APPROVE, false, true).await;
        assert_eq!(anon.status, 401);
    }
    assert_eq!(r.post(1, KEY, DECLINE).await.status, 422);
    assert_eq!(r.post(1, KEY, APPROVE).await, first);
    assert_eq!(r.placed(), 1);
    assert_eq!(r.moved().await.ledger, before.ledger);
}

/// A replayed `placed` debits the paper account once.
#[tokio::test]
async fn placed_replay_debits_once_ac271() {
    let r = rig(&[1]).await;
    let (start, no_charges) = r.money().await;
    assert_eq!(no_charges, Decimal::ZERO);
    let first = r.post(1, KEY, APPROVE).await;
    assert_eq!(first.json()["outcome"], "placed");
    let paid = (start - Decimal::from(25_001), Decimal::ONE);
    assert_eq!(r.money().await, paid);
    let before = r.moved().await;
    for _ in 0..3 {
        assert_eq!(r.post(1, KEY, APPROVE).await, first);
    }
    assert_eq!(r.money().await, paid);
    assert_eq!(r.moved().await, before);
}

/// The reply is remembered even when the first request was dropped mid-send.
#[tokio::test]
async fn dropped_request_still_remembers_the_reply_ac271() {
    let r = rig(&[1]).await;
    r.drop_mid_send().await;
    assert_eq!(r.state_of(1).await, "filled");
    let before = r.moved().await;
    let retry = r.post(1, KEY, APPROVE).await;
    assert_eq!(retry.status, 200, "{}", retry.json());
    assert_eq!(retry.json()["outcome"], "placed");
    assert_eq!(r.moved().await, before);
    assert_eq!(before.placed, vec![IntentId(1)]);
}

/// The unconfirmed twin: still logged and still remembered with nobody waiting.
#[tokio::test]
async fn dropped_request_still_logs_and_remembers_unconfirmed_ac272() {
    capture_logs();
    EVENTS.with(|e| e.borrow_mut().clear());
    let r = rig(&[1]).await;
    r.fail_place(Some(ExecError::InsufficientFunds));
    r.fail_advance(Some("rejected"));
    r.drop_mid_send().await;
    let intent = IntentId(1).to_string();
    assert!(
        events()
            .iter()
            .any(|(level, line)| *level == tracing::Level::ERROR && line.contains(&intent)),
        "no error event for the lost result: {:?}",
        events()
    );
    assert_unconfirmed(&r.post(1, KEY, APPROVE).await, "retry after drop");
    assert_eq!(r.placed(), 1);
}

/// A retry after a 503 prices and gates afresh; it never uses the first attempt's quote.
#[tokio::test]
async fn requeued_retry_uses_a_fresh_quote_ac273() {
    let r = rig(&[1]).await;
    r.fail_decide(Some(RepoError::Unavailable));
    assert_requeued(&r.post(1, KEY, APPROVE).await, "first");
    assert_eq!(r.quotes.0.calls.load(SeqCst), 1);
    r.heal();
    *r.quotes.0.moved_to.lock().unwrap() = Some(Decimal::from(60));
    r.set_gate(GateOutcome::Drifted {
        new_risk: Decimal::new(61250, 2),
    });
    let retry = r.post(1, KEY, APPROVE).await;
    assert_eq!(retry.status, 200, "{}", retry.json());
    assert_eq!(retry.json()["outcome"], "quote_drifted");
    assert_eq!(retry.json()["detail"], "new_risk=612.50");
    assert_eq!(r.quotes.0.calls.load(SeqCst), 2);
    assert_eq!(*r.gate.seen_last.lock().unwrap(), Some(Decimal::from(60)));
    assert_eq!(r.placed(), 0);
}

/// A retry after a 503 re-checks the approval TTL and the pre-send guards.
#[tokio::test]
async fn requeued_retry_rechecks_ttl_and_kill_switch_ac273() {
    let risk: RiskConfig = parse_str(RISK).unwrap();
    let past_ttl = i64::from(risk.execution.approval_ttl_secs) + 1;

    let r = rig(&[1]).await;
    r.fail_decide(Some(RepoError::Unavailable));
    assert_requeued(&r.post(1, KEY, APPROVE).await, "ttl, first");
    r.heal();
    r.clock.advance(chrono::Duration::seconds(past_ttl));
    let late = r.post(1, KEY, APPROVE).await;
    assert_eq!(late.json()["outcome"], "expired", "{}", late.json());
    assert_eq!(r.placed(), 0);

    let r = rig(&[1]).await;
    r.fail_decide(Some(RepoError::Unavailable));
    assert_requeued(&r.post(1, KEY, APPROVE).await, "kill, first");
    r.heal();
    r.refuse_peek(Some(ExecError::KillSwitch));
    let stopped = r.post(1, KEY, APPROVE).await;
    assert_eq!(stopped.json()["outcome"], "guard_blocked");
    assert_eq!(stopped.json()["detail"], "kill switch engaged");
    assert_eq!(r.placed(), 0);
}

// ---- AC-274 -----------------------------------------------------------------------------------

#[tokio::test]
async fn concurrent_same_key_one_decision_ac274() {
    let r = rig(&[1]).await;
    r.exec.0.hold.store(true, SeqCst);
    let (a, b, ()) = tokio::join!(r.post(1, KEY, APPROVE), r.post(1, KEY, APPROVE), async {
        r.exec.0.entered.notified().await;
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        r.exec.0.release.notify_one();
    });
    assert_one_placed_and_other_is_replay_or_409(&r, &a, &b).await;
}

async fn assert_one_placed_and_other_is_replay_or_409(r: &Rig, a: &Reply, b: &Reply) {
    let (first, other) = if a.status == 200 { (a, b) } else { (b, a) };
    assert_eq!(first.status, 200, "{}", first.json());
    assert_eq!(first.json()["outcome"], "placed");
    if other != first {
        assert_already_decided(other, "second of two");
    }
    let m = r.moved().await;
    assert_eq!(m.placed, vec![IntentId(1)]);
    assert_eq!(m.decide_calls, 1);
    assert_eq!(m.gate_runs, 1);
    assert_eq!(m.approvals.len(), 1);
    assert_eq!(r.money().await.1, Decimal::ONE, "charged once");
    // The loser never replaced the winner's reply.
    assert_eq!(&r.post(1, KEY, APPROVE).await, first);
}

#[tokio::test]
async fn concurrent_same_key_unconfirmed_never_says_retry_ac274() {
    let r = rig(&[1]).await;
    r.fail_place(Some(ExecError::InsufficientFunds));
    r.fail_advance(Some("rejected"));
    r.exec.0.hold.store(true, SeqCst);
    let (a, b, ()) = tokio::join!(r.post(1, KEY, APPROVE), r.post(1, KEY, APPROVE), async {
        r.exec.0.entered.notified().await;
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        r.exec.0.release.notify_one();
    });
    let (first, other) = if a.status == 500 { (&a, &b) } else { (&b, &a) };
    assert_unconfirmed(first, "one of two");
    if other != first {
        assert_already_decided(other, "second of two");
    }
    let m = r.moved().await;
    assert_eq!((m.placed.len(), m.decide_calls), (1, 1));
    assert_eq!(&r.post(1, KEY, APPROVE).await, first);
}

#[tokio::test]
async fn evicted_key_retry_is_409_not_second_order_ac274() {
    let fill: Vec<u128> = (0..IDEMPOTENCY_CAP as u128).map(|n| 1000 + n).collect();
    let mut seed = vec![1, 2];
    seed.extend(&fill);
    let r = rig(&seed).await;
    let placed = r.post(1, KEY, APPROVE).await;
    assert_eq!(placed.json()["outcome"], "placed");
    r.fail_advance(Some("sent"));
    let lost = r.post(2, KEY, APPROVE).await;
    assert_unconfirmed(&lost, "second order");
    r.heal();
    // CAP entries in all: both are still held.
    let (within, over) = fill.split_at(IDEMPOTENCY_CAP - 2);
    for (n, id) in within.iter().enumerate() {
        let res = r.post(*id, &format!("evict-{n:08}"), DECLINE).await;
        assert_eq!(res.status, 200, "fill {n}: {}", res.json());
    }
    assert_eq!(r.post(1, KEY, APPROVE).await, placed, "at the cap");
    assert_eq!(r.post(2, KEY, APPROVE).await, lost, "at the cap");
    for (n, id) in over.iter().enumerate() {
        let res = r.post(*id, &format!("over-{n:08}"), DECLINE).await;
        assert_eq!(res.status, 200, "over {n}: {}", res.json());
    }
    let before = r.moved().await;
    assert_already_decided(&r.post(1, KEY, APPROVE).await, "evicted placed");
    assert_already_decided(&r.post(2, KEY, APPROVE).await, "evicted unconfirmed");
    assert_eq!(r.moved().await, before);
    assert_eq!(before.placed, vec![IntentId(1)]);
}

// ---- AC-275 -----------------------------------------------------------------------------------

#[test]
fn f10_record_marks_both_deferrals_done_ac275() {
    let record = include_str!("../../../docs/features/F10-execution-pipeline.md");
    for id in ["CR-183-4", "RISK-144-7"] {
        assert!(
            record
                .lines()
                .any(|l| l.contains(id) && l.contains("done in 27a; persisted keys: slice 27b")),
            "{id} is not marked done in the F10 record"
        );
    }
}

#[test]
fn route_docs_and_old_unit_test_are_updated_ac275() {
    let source = include_str!("../src/routes/approvals.rs");
    assert!(
        !source.contains("only_final_outcomes_are_remembered"),
        "the old test is replaced by AC-271's tests"
    );
    let doc = serde_json::to_value(bazaar_server::openapi::document()).unwrap();
    let post = &doc["paths"]["/api/v1/approvals/{id}/decision"]["post"];
    assert!(
        post["responses"]["500"].is_object(),
        "500 decision_unconfirmed is declared"
    );
    let text = format!("{} {}", post["summary"], post["description"]).to_lowercase();
    assert!(!text.contains("only for final"), "stale route doc: {text}");
}

// ---- slice 27b3 (AC-2710..AC-2712) ------------------------------------------------------------

fn assert_no_first_outcome(r: &Reply, label: &str) {
    let v = r.json();
    assert!(
        v.get("first_outcome").is_none(),
        "{label}: first_outcome must be absent (not null) here: {v}"
    );
}

#[tokio::test]
async fn already_decided_carries_first_outcome_ac2710() {
    for c in finishing_cases() {
        let name = c.name;
        let r = rig(&[1]).await;
        (c.arrange)(&r);
        let first = r.post(1, KEY, c.body).await;
        assert_eq!(first.status, 200, "{name}: {}", first.json());
        let first_kind = first.json()["outcome"].as_str().unwrap().to_owned();
        r.heal();
        let before = r.moved().await;
        for (n, body) in [APPROVE, DECLINE].into_iter().enumerate() {
            let second = r.post(1, &format!("key-27b3-other-{n:03}"), body).await;
            assert_already_decided(&second, name);
            let v = second.json();
            assert_eq!(v["first_outcome"], first_kind.as_str(), "{name}: {v}");
            assert_eq!(
                v["detail"], "This approval was already decided; nothing was sent again.",
                "{name}"
            );
        }
        assert_eq!(
            r.moved().await,
            before,
            "{name}: a 409 never calls the executor"
        );
    }
}

#[tokio::test]
async fn already_decided_after_unconfirmed_names_a_first_outcome_ac2710() {
    let r = rig(&[1]).await;
    r.fail_advance(Some("sent"));
    assert_unconfirmed(&r.post(1, KEY, APPROVE).await, "first");
    r.heal();
    let before = r.moved().await;
    let second = r.post(1, "key-27b3-other-000", APPROVE).await;
    assert_already_decided(&second, "after unconfirmed");
    let v = second.json();
    // Tech lead ruling D1: exactly this string, not just "not placed".
    assert_eq!(
        v["first_outcome"], "decision_unconfirmed",
        "an unconfirmed first decision (Outcome::Error) maps to decision_unconfirmed: {v}"
    );
    assert_eq!(r.moved().await, before);
}

#[tokio::test]
async fn concurrent_pair_second_gets_the_winners_first_outcome_ac2710() {
    let r = rig(&[1]).await;
    let (a, b) = tokio::join!(
        r.post(1, "key-27b3-pair-001", APPROVE),
        r.post(1, "key-27b3-pair-002", DECLINE)
    );
    let (won, lost) = if a.status == 200 { (&a, &b) } else { (&b, &a) };
    assert_eq!(won.status, 200, "{}", won.json());
    assert_already_decided(lost, "loser");
    assert_eq!(lost.json()["first_outcome"], won.json()["outcome"]);
    // Exact: a winner that placed sent once, a winner that declined sent nothing; one order row.
    let expected_sent = usize::from(won.json()["outcome"] == "placed");
    assert_eq!(r.placed(), expected_sent, "winner {}", won.json());
    let m = r.moved().await;
    assert_eq!(m.orders.len(), 1, "one order row: {:?}", m.orders);
    assert_eq!(m.placed.len(), expected_sent);
}

#[tokio::test]
async fn aged_out_key_retry_names_first_outcome_ac2710() {
    let fill: Vec<u128> = (0..IDEMPOTENCY_CAP as u128).map(|n| 1000 + n).collect();
    let mut seed = vec![1];
    seed.extend(&fill);
    let r = rig(&seed).await;
    assert_eq!(r.post(1, KEY, APPROVE).await.json()["outcome"], "placed");
    for (n, id) in fill.iter().enumerate() {
        let res = r.post(*id, &format!("evict-{n:08}"), DECLINE).await;
        assert_eq!(res.status, 200, "fill {n}");
    }
    let before = r.moved().await;
    let again = r.post(1, KEY, APPROVE).await;
    assert_already_decided(&again, "evicted");
    assert_eq!(again.json()["first_outcome"], "placed");
    assert_eq!(r.moved().await, before);
}

#[tokio::test]
async fn first_outcome_omitted_on_other_problems_ac2712() {
    let r = rig(&[1, 2]).await;
    let unknown = r.post(99, KEY, APPROVE).await;
    assert_eq!(unknown.status, 404);
    assert_no_first_outcome(&unknown, "404");
    assert_eq!(r.post(1, KEY, DECLINE).await.status, 200);
    let other = r.post(1, KEY, APPROVE).await;
    assert_eq!(other.status, 422, "{}", other.json());
    assert_no_first_outcome(&other, "422");
    r.fail_decide(Some(RepoError::Unavailable));
    let requeued = r.post(2, "key-27b3-other-000", APPROVE).await;
    assert_requeued(&requeued, "503");
    assert_no_first_outcome(&requeued, "503");
    r.heal();
    r.fail_advance(Some("sent"));
    let lost = r.post(2, "key-27b3-other-001", APPROVE).await;
    assert_unconfirmed(&lost, "500");
    assert_no_first_outcome(&lost, "500");
    let anon = r.send(2, "key-27b3-other-002", APPROVE, false, true).await;
    assert_eq!(anon.status, 401);
    assert_no_first_outcome(&anon, "401");
    // The same-key replay of the 500 is the stored Problem: still no first_outcome.
    let replay = r.post(2, "key-27b3-other-001", APPROVE).await;
    assert_eq!(replay, lost, "500 replays byte for byte");
    assert_no_first_outcome(&replay, "500 replay");
    // The kill-switch refusal Problem (code kill_switch_engaged) never carries it either.
    let kill = render(bazaar_server::error::ApiError::KillSwitchEngaged).await;
    assert_eq!(kill.status, 409);
    assert_eq!(kill.json()["code"], "kill_switch_engaged");
    assert_no_first_outcome(&kill, "kill_switch_engaged");
    for e in [
        bazaar_server::error::ApiError::PipelineClosed,
        bazaar_server::error::ApiError::StorageUnavailable,
    ] {
        let rendered = render(e).await;
        assert_eq!(rendered.status, 503);
        assert_no_first_outcome(&rendered, "503");
    }
}

async fn render(e: bazaar_server::error::ApiError) -> Reply {
    use axum::response::IntoResponse;
    let res = e.into_response();
    Reply {
        status: res.status().as_u16(),
        content_type: String::new(),
        retry_after: None,
        body: body_bytes(res).await,
    }
}

const FIRST_OUTCOMES: [&str; 9] = [
    "declined",
    "expired",
    "placed",
    "placed_unrecorded",
    "blocked",
    "quote_drifted",
    "guard_blocked",
    "exec_failed",
    "decision_unconfirmed",
];

/// Every string value of `enum` / `const` reachable from `node`, following local `$ref`s.
fn enum_values(root: &Value, node: &Value, out: &mut Vec<String>) {
    match node {
        Value::Object(m) => {
            if let Some(r) = m.get("$ref").and_then(Value::as_str) {
                let target = r
                    .trim_start_matches("#/")
                    .split('/')
                    .fold(root, |v, k| &v[k]);
                enum_values(root, target, out);
            }
            for (k, v) in m {
                match (k.as_str(), v) {
                    ("enum", Value::Array(a)) => {
                        out.extend(a.iter().filter_map(|x| x.as_str().map(str::to_owned)));
                    }
                    ("const", Value::String(c)) => out.push(c.clone()),
                    ("$ref", _) => {}
                    _ => enum_values(root, v, out),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|v| enum_values(root, v, out)),
        _ => {}
    }
}

fn assert_exact_first_outcome_enum(root: &Value, label: &str) {
    let problem = &root["components"]["schemas"]["Problem"];
    let prop = &problem["properties"]["first_outcome"];
    assert!(prop.is_object(), "{label}: first_outcome declared");
    let mut got = Vec::new();
    enum_values(root, prop, &mut got);
    got.sort();
    got.dedup();
    let mut want: Vec<String> = FIRST_OUTCOMES.iter().map(|s| (*s).to_owned()).collect();
    want.sort();
    assert_eq!(got, want, "{label}: exactly the closed list: {prop}");
    let required = problem["required"].as_array().unwrap();
    assert!(
        !required.iter().any(|k| k == "first_outcome"),
        "{label}: optional"
    );
}

#[test]
fn first_outcome_is_optional_and_a_closed_enum_in_openapi_ac2712() {
    let doc = serde_json::to_value(bazaar_server::openapi::document()).unwrap();
    assert_exact_first_outcome_enum(&doc, "server document");
    let shipped: Value = serde_json::from_str(include_str!("../../../web/openapi.json")).unwrap();
    assert_exact_first_outcome_enum(&shipped, "web/openapi.json");
    let ts = include_str!("../../../web/src/api/schema.d.ts");
    assert!(ts.contains("first_outcome"));
    for kind in FIRST_OUTCOMES {
        assert!(
            ts.contains(&format!("\"{kind}\"")),
            "schema.d.ts lacks {kind}"
        );
    }
}

#[tokio::test]
async fn first_outcome_leaks_no_first_reply_text_ac2710() {
    for c in finishing_cases() {
        let name = c.name;
        let r = rig(&[1]).await;
        (c.arrange)(&r);
        assert_eq!(r.post(1, KEY, c.body).await.status, 200, "{name}");
        r.heal();
        let second = r.post(1, "key-27b3-other-000", APPROVE).await;
        assert_already_decided(&second, name);
        let v = second.json();
        let kind = v["first_outcome"]
            .as_str()
            .unwrap_or_else(|| panic!("{name}: {v}"));
        assert!(FIRST_OUTCOMES.contains(&kind), "{name}: {kind}");
        let text = String::from_utf8(second.body.clone()).unwrap();
        for banned in [BLOCK_REASON, "position cap", "new_risk=612.50", "612.50"] {
            assert!(!text.contains(banned), "{name}: 409 body holds {banned}");
        }
    }
}

/// Second post under a new key B after the first decision: 409 each time with the same
/// `first_outcome`, and nothing is stored under B or moved.
#[tokio::test]
async fn already_decided_is_not_stored_under_new_key_ac2710() {
    let r = rig(&[1]).await;
    assert_eq!(r.post(1, KEY, APPROVE).await.json()["outcome"], "placed");
    let before = r.moved().await;
    let b1 = r.post(1, "key-27b3-keyb-001", APPROVE).await;
    assert_already_decided(&b1, "B first");
    assert_eq!(b1.json()["first_outcome"], "placed");
    let b2 = r.post(1, "key-27b3-keyb-001", APPROVE).await;
    assert_already_decided(&b2, "B second");
    assert_eq!(b2.json()["first_outcome"], "placed");
    assert_eq!(b2, b1, "the same 409 each time");
    // Even a different decision under B is a 409 (not a 422 from a stored B reply).
    let b3 = r.post(1, "key-27b3-keyb-001", DECLINE).await;
    assert_already_decided(&b3, "B other decision");
    assert_eq!(b3.json()["first_outcome"], "placed");
    assert_eq!(r.moved().await, before);
    assert_eq!(r.placed(), 1);
}

impl Rig {
    /// Advance the stored order row behind the pipeline's back (another process or an earlier
    /// run got there first). The pipeline still holds the intent as pending.
    async fn advance_row_directly(&self, id: u128, state: &str) {
        let mut c = SqliteConnectOptions::new()
            .filename(&self.db)
            .connect()
            .await
            .unwrap();
        // Test-only SQL built from constants and numbers made in this file.
        let done = sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE orders SET state = '{state}', version = version + 1 WHERE order_id = '{id}'"
        )))
        .execute(&mut c)
        .await
        .unwrap();
        assert_eq!(done.rows_affected(), 1);
    }
}

/// D1: the stored row is already approved, sent or filled while the pipeline still holds the
/// intent as pending, so the decision takes the `after_conflict` path. The 409 says
/// `decision_unconfirmed`, never a "nothing sent" kind.
#[tokio::test]
async fn conflict_prior_resolved_first_outcome_is_not_nothing_sent_ac2710() {
    for state in ["approved", "sent", "filled"] {
        for body in [APPROVE, DECLINE] {
            let r = rig(&[1]).await;
            r.advance_row_directly(1, state).await;
            let before = r.moved().await;
            let second = r.post(1, "key-27b3-conflict-000", body).await;
            let label = format!("{state} {body}");
            assert_already_decided(&second, &label);
            let v = second.json();
            assert_eq!(v["first_outcome"], "decision_unconfirmed", "{label}: {v}");
            // Not the whole `moved()`: this path runs the gate, quote and decide call before
            // the conflict, so those counters are 1. Only what must not move is compared.
            let after = r.moved().await;
            assert_eq!(after.placed, before.placed, "{label}: nothing sent");
            assert_eq!(after.orders, before.orders, "{label}: orders");
            assert_eq!(after.ledger, before.ledger, "{label}: ledger");
            assert_eq!(after.audit, before.audit, "{label}: audit");
            assert_eq!(after.approvals, before.approvals, "{label}: approvals");
            assert_eq!(r.placed(), 0, "{label}");
        }
    }
}

/// After an in-process restart a filled order is not reloaded: the route answers 404 (AC-2710
/// bullet 4), not a 409 and not stored under the key.
#[tokio::test]
async fn decision_after_restart_of_a_filled_order_is_404_ac2710() {
    let r = rig(&[1]).await;
    assert_eq!(r.post(1, KEY, APPROVE).await.json()["outcome"], "placed");
    let r = restart(r).await;
    let before = r.moved().await;
    let second = r.post(1, "key-27b3-restart-000", APPROVE).await;
    assert_eq!(second.status, 404, "{}", second.json());
    assert_eq!(second.json()["code"], "not_found");
    assert_no_first_outcome(&second, "404 after restart");
    assert_eq!(r.moved().await, before);
    assert_eq!(r.placed(), 1);
}

/// A new app and pipeline over the same database, executor and gate: the in-process memory of
/// finished decisions is gone, the stored rows stay.
async fn restart(old: Rig) -> Rig {
    let Rig {
        exec,
        gate,
        quotes,
        faults,
        clock,
        db,
        _dir: dir,
        ..
    } = old;
    let inner = open_store(&db).await.unwrap();
    let risk: RiskConfig = parse_str(RISK).unwrap();
    let store = FaultStore {
        inner,
        faults: faults.clone(),
    };
    let mut pipe = Pipeline::new(
        exec.clone(),
        gate.clone(),
        quotes.clone(),
        Arc::new(store.clone()),
        store,
        PipelineConfig::from_section(&risk.execution),
        clock.clone(),
    );
    pipe.reload().await.unwrap();
    let handle = pipe.spawn();
    let wired = handle.clone();
    let app = TestApp::with_state(false, |s| s.with_pipeline(wired, Arc::new(QuietKill)));
    let cookie = app.login().await;
    let me = common::body_json(app.get("/api/v1/auth/me", Some(&cookie)).await).await;
    let csrf = me["csrf_token"].as_str().unwrap().to_owned();
    Rig {
        app,
        cookie,
        csrf,
        handle,
        exec,
        gate,
        quotes,
        faults,
        clock,
        db,
        _dir: dir,
    }
}

#[test]
fn reply_lost_maps_like_closed_on_other_routes_ac2711() {
    use axum::response::IntoResponse;
    use bazaar_execution::pipeline::PipelineError;
    let lost = bazaar_server::error::ApiError::from(PipelineError::ReplyLost);
    let closed = bazaar_server::error::ApiError::from(PipelineError::Closed);
    assert_eq!(lost, closed, "every route but decide maps them alike");
    assert_eq!(lost, bazaar_server::error::ApiError::PipelineClosed);
    assert_eq!(
        lost.into_response().status(),
        closed.into_response().status()
    );
}

#[tokio::test]
async fn closed_after_accept_is_decision_unconfirmed_ac2711() {
    capture_logs();
    let r = rig(&[1]).await;
    r.exec.0.panic_place.store(true, SeqCst);
    let lost = r.post(1, KEY, APPROVE).await;
    let intent = IntentId(1).to_string();
    let errors: Vec<String> = events()
        .into_iter()
        .filter(|(l, line)| *l == tracing::Level::ERROR && line.contains(&intent))
        .map(|(_, line)| line)
        .collect();
    assert_eq!(
        errors.len(),
        1,
        "one error line with the intent id: {errors:?}"
    );
    assert!(
        !errors[0].contains(KEY),
        "no key value in the log: {}",
        errors[0]
    );
    assert_unconfirmed(&lost, "reply lost after accept");
    assert!(!lost.json().to_string().contains("Nothing was done"));
    assert_eq!(r.placed(), 1, "the actor took it and reached the executor");
    // Stored through the 27b2 store: the same key replays the same 500.
    let again = r.post(1, KEY, APPROVE).await;
    assert_eq!(again, lost, "stored under the key");
    assert_eq!(r.placed(), 1);
}

#[tokio::test]
async fn closed_before_accept_stays_pipeline_closed_ac2711() {
    let r = rig(&[1]).await;
    r.exec.0.panic_place.store(true, SeqCst);
    let _ = r.post(1, KEY, APPROVE).await;
    let res = r.post(1, "key-27b3-other-000", APPROVE).await;
    assert_eq!(res.status, 503, "{}", res.json());
    let v = res.json();
    assert_eq!(v["code"], "pipeline_closed", "{v}");
    assert!(v["detail"].as_str().unwrap().contains("Nothing was done"));
    assert_no_first_outcome(&res, "closed before accept");
    // A failed hand-off is not stored: same key answers the same 503, not a replayed 500.
    let res2 = r.post(1, "key-27b3-other-000", APPROVE).await;
    assert_eq!(res2.json()["code"], "pipeline_closed");
    // Other decision on the same key: still 503, so nothing was stored (a stored entry is 422).
    let res3 = r.post(1, "key-27b3-other-000", DECLINE).await;
    assert_eq!(res3.status, 503, "{}", res3.json());
    assert_eq!(res3.json()["code"], "pipeline_closed");
    assert_eq!(r.placed(), 1);
}

#[tokio::test]
async fn reply_lost_only_after_accept_ac2712() {
    use bazaar_execution::pipeline::PipelineError;
    let r = rig(&[1]).await;
    r.exec.0.panic_place.store(true, SeqCst);
    let first = r
        .handle
        .decide(IntentId(1), ApprovalDecision::Approve, "u")
        .await;
    assert!(
        matches!(first, Err(PipelineError::ReplyLost)),
        "accepted, then the reply dropped: {first:?}"
    );
    let second = r
        .handle
        .decide(IntentId(1), ApprovalDecision::Approve, "u")
        .await;
    assert!(
        matches!(second, Err(PipelineError::Closed)),
        "never accepted: {second:?}"
    );
    assert!(matches!(
        r.handle.expire_stale().await,
        Err(PipelineError::Closed)
    ));
}

#[test]
fn f10_record_marks_27b3_leftovers_ac2712() {
    let record = include_str!("../../../docs/features/F10-execution-pipeline.md");
    for id in ["RISK-271-4", "CR-271-1", "TS-271-2", "SEC-271-2"] {
        assert!(
            record
                .lines()
                .any(|l| l.contains(id) && l.contains("done in 27b3")),
            "{id} is not marked done in 27b3 in the F10 record"
        );
    }
}
