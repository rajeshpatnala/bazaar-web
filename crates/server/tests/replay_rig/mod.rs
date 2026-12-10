//! Shared rig for the decision-route replay tests: the real router in-process and the real
//! pipeline over a temp SQLite store, with a fake gate, quote source and executor and injected
//! store failures. No broker.

#![allow(dead_code, unreachable_pub)]

use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, AtomicU32, Ordering::SeqCst},
};

use bazaar_core::{
    ports::{
        ApprovalDecision, ApprovalRepo, AuditDraft, ChainFn, KillSwitchRepo, OrderRecord,
        OrderRepo, QuoteSnapshot, QuoteSource, RepoError, SourceError,
    },
    testutil::FakeClock,
};
use bazaar_execution::{
    executor::{ApprovedOrder, ExecAck, ExecError, Executor},
    killswitch::{EngageCounter, KillSwitch, ReleaseError},
    pipeline::{GateOutcome, GatePort, Guarded},
    types::{IntentId, OrderIntent},
};
use bazaar_paper::account::{ChargeSource, FillBooking, PaperAccount};
use bazaar_server::state::{KillSwitchRead, KillSwitchReading, ReadFuture};
use bazaar_store::SqliteStore;
use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use rust_decimal::Decimal;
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
