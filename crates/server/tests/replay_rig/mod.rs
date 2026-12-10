//! Shared rig for the decision-route replay tests: the real router in-process and the real
//! pipeline over a temp SQLite store, with a fake gate, quote source and executor and injected
//! store failures. No broker.

#![allow(dead_code, unreachable_pub)]

use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{
        Arc, Mutex, Once, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering::SeqCst},
    },
};

use crate::common::{self, HOST, ORIGIN, TestApp, body_bytes};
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
use bazaar_server::state::{KillSwitchRead, KillSwitchReading, ReadFuture};
use bazaar_store::SqliteStore;
use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use rust_decimal::Decimal;
use serde_json::Value;
use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};
use tokio::sync::Notify;

pub const RISK: &str = include_str!("../../../../fixtures/config/risk.toml");
pub const KEY: &str = "key-27a-0000001";
pub const APPROVE: &str = r#"{"decision":"approve"}"#;
pub const DECLINE: &str = r#"{"decision":"decline"}"#;
pub const UNCONFIRMED_DETAIL: &str = "Your decision was recorded, but its result could not be saved. \
                                  Do not approve again: check this order on the Orders screen.";
pub const BLOCK_REASON: &str = "position cap: Rs 25,000 is over the limit";

// ---- fakes ------------------------------------------------------------------------------------

/// Gate with a scripted verdict, counting runs.
pub struct FakeGate {
    pub verdict: Mutex<GateOutcome>,
    pub runs: AtomicU32,
    pub seen_last: Mutex<Option<Decimal>>,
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
pub struct QuoteState {
    pub calls: AtomicU32,
    pub moved_to: Mutex<Option<Decimal>>,
}

#[derive(Clone, Default)]
pub struct FeedQuote(pub Arc<QuoteState>);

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
pub struct Fee;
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

pub type Account = PaperAccount<SqliteStore, Fee>;

#[derive(Default)]
pub struct ExecState {
    /// A successful `place` books its fill here: cash and charges move like a paper fill.
    pub account: OnceLock<Arc<Account>>,
    pub placed: Mutex<Vec<IntentId>>,
    /// `Some` makes `place` fail with this error (the call is still counted).
    pub fail_place: Mutex<Option<ExecError>>,
    /// `Some` makes the pre-send guard refuse.
    pub refuse_peek: Mutex<Option<ExecError>>,
    pub hold: AtomicBool,
    /// Makes `place` panic: the pipeline task dies after it took the decision (27b3).
    pub panic_place: AtomicBool,
    pub entered: Notify,
    pub release: Notify,
}

#[derive(Clone, Default)]
pub struct FakeExec(pub Arc<ExecState>);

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
pub struct NoKillRepo;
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
pub struct Faults {
    /// Fail every `advance` whose new state is this.
    pub advance_to: Mutex<Option<&'static str>>,
    /// Fail the atomic decision write with this error.
    pub decide: Mutex<Option<RepoError>>,
    pub decide_calls: AtomicU32,
}

/// The real SQLite store with injectable write failures.
#[derive(Clone)]
pub struct FaultStore {
    pub inner: SqliteStore,
    pub faults: Arc<Faults>,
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

pub struct QuietKill;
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

// ---- rig --------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub content_type: String,
    pub retry_after: Option<String>,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("not JSON ({e}), status {}", self.status))
    }
}

/// Everything a decision can move: executor calls, gate runs, orders, approvals, audit rows.
#[derive(Debug, PartialEq, Eq)]
pub struct Moved {
    pub placed: Vec<IntentId>,
    pub gate_runs: u32,
    pub decide_calls: u32,
    pub orders: Vec<(String, String)>,
    pub approvals: Vec<(String, String)>,
    pub audit: Vec<(String, String)>,
    pub quote_calls: u32,
    /// Paper ledger: every cash and charge line with its intent.
    pub ledger: Vec<(String, String)>,
}

pub struct Rig {
    pub app: TestApp,
    pub cookie: String,
    pub csrf: String,
    pub handle: PipelineHandle,
    pub exec: FakeExec,
    pub gate: Arc<FakeGate>,
    pub quotes: FeedQuote,
    pub faults: Arc<Faults>,
    pub clock: Arc<FakeClock>,
    pub db: PathBuf,
    pub risk_toml: String,
    pub _dir: tempfile::TempDir,
}

/// A Rs 25,000 buy: 500 shares at a Rs 50 limit.
pub fn intent(id: u128, clock: &FakeClock) -> OrderIntent {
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

pub fn pass() -> GateOutcome {
    GateOutcome::Pass {
        risk_inr: Decimal::from(500),
    }
}

pub async fn rig(seed: &[u128]) -> Rig {
    rig_with(seed, RISK).await
}

/// [`rig`] on another risk config.
pub async fn rig_with(seed: &[u128], risk_toml: &str) -> Rig {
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
    let risk: RiskConfig = parse_str(risk_toml).unwrap();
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
    let replays = inner.clone();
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
    let app = wire_app(handle.clone(), replays, &risk, clock.clone());
    let (cookie, csrf) = sign_in(&app).await;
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
        risk_toml: risk_toml.to_owned(),
        _dir: dir,
    }
}

/// The app as `main.rs` wires it, on the rig's clock: replies are stamped and aged by it, and the
/// retention is the hard ceiling of the loaded config.
pub fn wire_app(
    handle: PipelineHandle,
    replays: SqliteStore,
    risk: &RiskConfig,
    clock: Arc<FakeClock>,
) -> TestApp {
    let ceiling = risk.hard_limits.max_approval_ttl_secs;
    TestApp::with_state(false, move |mut s| {
        s.clock = clock;
        s.with_pipeline(handle, Arc::new(QuietKill))
            .with_decision_replays(replays, ceiling)
    })
}

/// Log in with the launch token; returns the session cookie and its CSRF token.
pub async fn sign_in(app: &TestApp) -> (String, String) {
    let cookie = app.login().await;
    let me = common::body_json(app.get("/api/v1/auth/me", Some(&cookie)).await).await;
    let csrf = me["csrf_token"].as_str().unwrap().to_owned();
    (cookie, csrf)
}

pub fn hex(id: u128) -> String {
    format!("{id:032x}")
}

impl Rig {
    pub async fn send(&self, id: u128, key: &str, body: &str, cookie: bool, csrf: bool) -> Reply {
        let cookie = cookie.then_some(self.cookie.as_str());
        self.send_as(&hex(id), key, body, cookie, ORIGIN, csrf)
            .await
    }

    pub async fn send_as(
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
    pub async fn money(&self) -> (Decimal, Decimal) {
        let account = self.exec.0.account.get().unwrap();
        let b = account.balances().await.unwrap();
        (b.cash, b.charges_paid)
    }

    /// Drop the request while `place` is held (client gone or request timeout), then let the
    /// pipeline finish. Returns after the decision and everything queued behind it ran.
    pub async fn drop_mid_send(&self) {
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
        // The reply is stored by a task nobody waits for: wait (bounded) for its row.
        for _ in 0..2000 {
            if !self.replay_rows().await.is_empty() {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!("the dropped request's reply was never stored");
    }

    pub async fn post(&self, id: u128, key: &str, body: &str) -> Reply {
        self.send(id, key, body, true, true).await
    }

    pub async fn rows(&self, sql: &str) -> Vec<(String, String)> {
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

    pub async fn state_of(&self, id: u128) -> String {
        self.rows(&format!(
            "SELECT state, '' FROM orders WHERE order_id = '{id}'"
        ))
        .await[0]
            .0
            .clone()
    }

    pub async fn moved(&self) -> Moved {
        let placed = self.exec.0.placed.lock().unwrap().clone();
        let ledger = self
            .rows(
                "SELECT kind, amount || ' ' || COALESCE(ref_id, '') || ' ' || COALESCE(symbol, '') \
                 || ' ' || COALESCE(qty, '') FROM paper_ledger ORDER BY id",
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

    pub fn set_gate(&self, v: GateOutcome) {
        *self.gate.verdict.lock().unwrap() = v;
    }
    pub fn fail_advance(&self, state: Option<&'static str>) {
        *self.faults.advance_to.lock().unwrap() = state;
    }
    pub fn fail_decide(&self, e: Option<RepoError>) {
        *self.faults.decide.lock().unwrap() = e;
    }
    pub fn fail_place(&self, e: Option<ExecError>) {
        *self.exec.0.fail_place.lock().unwrap() = e;
    }
    pub fn refuse_peek(&self, e: Option<ExecError>) {
        *self.exec.0.refuse_peek.lock().unwrap() = e;
    }
    pub fn placed(&self) -> usize {
        self.exec.0.placed.lock().unwrap().len()
    }
    pub fn heal(&self) {
        self.fail_advance(None);
        self.fail_decide(None);
        self.fail_place(None);
        self.refuse_peek(None);
        self.set_gate(pass());
    }
}

pub fn assert_unconfirmed(r: &Reply, label: &str) {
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

pub fn assert_already_decided(r: &Reply, label: &str) {
    assert_eq!(r.status, 409, "{label}: {}", r.json());
    let v = r.json();
    assert_eq!(v["code"], "already_decided", "{label}: {v}");
    let detail = v["detail"].as_str().unwrap().to_lowercase();
    assert!(detail.contains("nothing was sent again"), "{label}: {v}");
    assert!(!detail.contains("retry"), "{label}: {v}");
}

pub fn assert_requeued(r: &Reply, label: &str) {
    assert_eq!(r.status, 503, "{label}: {}", r.json());
    assert_eq!(r.json()["code"], "storage_unavailable", "{label}");
}

// ---- log capture (event fields only, so a request span cannot satisfy an assertion) ----------

thread_local! {
    pub static EVENTS: RefCell<Vec<(tracing::Level, String)>> = const { RefCell::new(Vec::new()) };
}

pub struct Capture;

pub struct Line(String);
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
pub fn capture_logs() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        tracing::subscriber::set_global_default(Capture).expect("only subscriber in this binary");
    });
    EVENTS.with(|e| e.borrow_mut().clear());
}

pub fn events() -> Vec<(tracing::Level, String)> {
    EVENTS.with(|e| e.borrow().clone())
}

pub struct Finishing {
    pub name: &'static str,
    pub body: &'static str,
    pub arrange: fn(&Rig),
    pub outcome: &'static str,
    pub detail: Option<&'static str>,
    pub state: &'static str,
    pub placed: usize,
    pub approval_rows: usize,
}

pub fn finishing_cases() -> Vec<Finishing> {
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

/// A failure after the order left `pending_approval`, by the write that fails.
pub struct PostPending {
    pub name: &'static str,
    pub arrange: fn(&Rig),
    pub state: &'static str,
    pub placed: usize,
}

pub fn post_pending_cases() -> Vec<PostPending> {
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

impl Rig {
    /// Advance the stored order row behind the pipeline's back (another process or an earlier
    /// run got there first). The pipeline still holds the intent as pending.
    pub async fn advance_row_directly(&self, id: u128, state: &str) {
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

/// A new app and pipeline over the same database, executor and gate: the in-process memory of
/// finished decisions is gone, the stored rows stay.
pub async fn restart(old: Rig) -> Rig {
    let Rig {
        app,
        handle,
        exec,
        gate,
        quotes,
        faults,
        clock,
        db,
        risk_toml,
        _dir: dir,
        ..
    } = old;
    // The old router and pipeline are gone before the new ones are built.
    drop(app);
    drop(handle);
    let inner = open_store(&db).await.unwrap();
    let risk: RiskConfig = parse_str(&risk_toml).unwrap();
    let replays = inner.clone();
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
    let app = wire_app(handle.clone(), replays, &risk, clock.clone());
    let (cookie, csrf) = sign_in(&app).await;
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
        risk_toml,
        _dir: dir,
    }
}

// ---- the persisted replay table (27b2) ----------------------------------------------------------

/// One `decision_replays` row, every column.
pub const REPLAY_ROW_SQL: &str = "SELECT quote(actor) || '|' || quote(intent_id) || '|' || \
     quote(idem_key) || '|' || quote(decision) || '|' || quote(outcome) || '|' || \
     quote(detail) || '|' || quote(written_at), '' FROM decision_replays ORDER BY rowid";

impl Rig {
    /// Every stored reply, whole rows as text, oldest first.
    pub async fn replay_rows(&self) -> Vec<String> {
        self.rows(REPLAY_ROW_SQL)
            .await
            .into_iter()
            .map(|r| r.0)
            .collect()
    }

    /// Run test SQL on one writable connection, in order (faults are injected this way, so no
    /// test depends on how the server calls the store).
    pub async fn sql(&self, statements: &[&str]) {
        let mut c = SqliteConnectOptions::new()
            .filename(&self.db)
            .connect()
            .await
            .unwrap();
        for s in statements {
            // Test-only SQL built from constants and values made by these tests.
            sqlx::query(sqlx::AssertSqlSafe((*s).to_owned()))
                .execute(&mut c)
                .await
                .unwrap_or_else(|e| panic!("{s}: {e}"));
        }
    }

    /// Rewrite stored rows. Rows are append-only (a trigger refuses updates), so the trigger is
    /// dropped and put back around the change.
    pub async fn tamper_replays(&self, set: &str) {
        let update = format!("UPDATE decision_replays SET {set}");
        self.sql(&[
            "PRAGMA ignore_check_constraints = ON",
            "DROP TRIGGER decision_replays_no_update",
            &update,
            "CREATE TRIGGER decision_replays_no_update BEFORE UPDATE ON decision_replays \
             BEGIN SELECT RAISE(ABORT, 'decision_replays rows are never updated'); END",
        ])
        .await;
    }

    /// Every later insert of a stored reply fails.
    pub async fn break_replay_writes(&self) {
        self.sql(&[
            "CREATE TRIGGER test_fail_put BEFORE INSERT ON decision_replays \
             BEGIN SELECT RAISE(ABORT, 'forced-write-failure-text'); END",
        ])
        .await;
    }

    pub async fn heal_replay_writes(&self) {
        self.sql(&["DROP TRIGGER test_fail_put"]).await;
    }

    /// Every later delete of a stored reply (the purge) fails.
    pub async fn break_replay_purge(&self) {
        self.sql(&[
            "CREATE TRIGGER test_fail_purge BEFORE DELETE ON decision_replays \
             BEGIN SELECT RAISE(ABORT, 'forced-purge-failure-text'); END",
        ])
        .await;
    }

    pub async fn heal_replay_purge(&self) {
        self.sql(&["DROP TRIGGER test_fail_purge"]).await;
    }
}
