//! LIVE slice 27b3, AC-2711/AC-2712: a pipeline task that dies AFTER it took a decision yields
//! `ReplyLost` (the order may or may not have been sent); one that was already closed yields
//! `Closed` (nothing was done). In-memory fakes, no store, no clock reads.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unused_async_trait_impl,
    clippy::too_many_arguments
)]

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, atomic::AtomicBool},
};

use bazaar_core::{
    clock::Clock,
    config::{RiskConfig, parse_str},
    ports::{
        ApprovalDecision, ApprovalRepo, AuditDraft, ChainFn, KillSwitchRepo, OrderRecord,
        OrderRepo, QuoteSnapshot, QuoteSource, RepoError, SourceError,
    },
};
use bazaar_execution::{
    executor::{ApprovedOrder, ExecAck, ExecError, Executor},
    killswitch::{EngageCounter, KillSwitch, ReleaseError},
    pipeline::{GateOutcome, GatePort, Guarded, Pipeline, PipelineConfig, PipelineError},
    types::{IntentId, OrderIntent, OrderKind, Product},
};
use bazaar_risk::types::Side;
use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use rust_decimal::Decimal;

const RISK: &str = include_str!("../../../fixtures/config/risk.toml");

#[derive(Clone, Default)]
struct Exec {
    placed: Arc<Mutex<Vec<IntentId>>>,
}

impl Executor for Exec {
    async fn place(&self, order: &ApprovedOrder) -> Result<ExecAck, ExecError> {
        self.placed.lock().unwrap().push(order.intent().id);
        panic!("test: the pipeline task dies mid-send");
    }
}

struct NoKillRepo;
impl KillSwitchRepo for NoKillRepo {
    async fn is_engaged(&self) -> Result<bool, RepoError> {
        Ok(false)
    }
    async fn set(&self, _: bool, _: &str, _: AuditDraft, _: ChainFn) -> Result<(), RepoError> {
        Ok(())
    }
}

struct FakeClock;
impl Clock for FakeClock {
    fn now_ist(&self) -> DateTime<Tz> {
        chrono_tz::Asia::Kolkata
            .with_ymd_and_hms(2026, 11, 19, 11, 0, 0)
            .unwrap()
    }
}

fn clock() -> Arc<FakeClock> {
    Arc::new(FakeClock)
}

impl Guarded for Exec {
    async fn peek(&self, _: &OrderIntent, _: DateTime<Tz>) -> Result<(), ExecError> {
        Ok(())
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
        KillSwitch::new(NoKillRepo, clock(), "RELEASE KILL SWITCH".into(), true)
            .expect("test kill switch")
            .engage_counter()
    }
    fn latch_flag(&self) -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }
}

struct Pass;
impl GatePort for Pass {
    fn gate(&self, _: &OrderIntent, _: Option<&QuoteSnapshot>) -> GateOutcome {
        GateOutcome::Pass {
            risk_inr: Decimal::from(500),
        }
    }
}

#[derive(Clone)]
struct Quote;
impl QuoteSource for Quote {
    async fn quote(&self, _: &str) -> Result<QuoteSnapshot, SourceError> {
        Ok(QuoteSnapshot {
            last: Decimal::from(50),
            lower_circuit: None,
            upper_circuit: None,
            bar_volume: None,
            at_ist_rfc3339: clock().now_ist().to_rfc3339(),
        })
    }
}

/// One in-memory table behind both repo ports, with the real repos' version checks.
#[derive(Default)]
struct Mem {
    orders: Mutex<HashMap<u128, OrderRecord>>,
    decided: Mutex<Vec<u128>>,
}

impl OrderRepo for Mem {
    async fn insert(&self, o: OrderRecord, _: AuditDraft, _: ChainFn) -> Result<(), RepoError> {
        let mut m = self.orders.lock().unwrap();
        if m.contains_key(&o.intent_id) {
            return Err(RepoError::Conflict);
        }
        m.insert(o.intent_id, o);
        Ok(())
    }
    async fn get(&self, id: u128) -> Result<Option<OrderRecord>, RepoError> {
        Ok(self.orders.lock().unwrap().get(&id).cloned())
    }
    async fn advance(
        &self,
        id: u128,
        ver: u32,
        st: String,
        _: String,
        _: AuditDraft,
        _: ChainFn,
    ) -> Result<u32, RepoError> {
        let mut m = self.orders.lock().unwrap();
        let o = m.get_mut(&id).ok_or(RepoError::Other)?;
        if o.version != ver {
            return Err(RepoError::Conflict);
        }
        o.version += 1;
        o.state = st;
        Ok(o.version)
    }
    async fn list_in_state(&self, st: &str, _: u32) -> Result<Vec<OrderRecord>, RepoError> {
        Ok(self
            .orders
            .lock()
            .unwrap()
            .values()
            .filter(|o| o.state == st)
            .cloned()
            .collect())
    }
}

#[derive(Clone, Default)]
struct Approvals(Arc<Mem>);
impl ApprovalRepo for Approvals {
    async fn decide_and_advance(
        &self,
        id: u128,
        _: ApprovalDecision,
        _: &str,
        ver: u32,
        st: String,
        ev: String,
        au: AuditDraft,
        chain: ChainFn,
    ) -> Result<u32, RepoError> {
        if self.0.decided.lock().unwrap().contains(&id) {
            return Err(RepoError::Conflict);
        }
        let v = self.0.advance(id, ver, st, ev, au, chain).await?;
        self.0.decided.lock().unwrap().push(id);
        Ok(v)
    }
    async fn reconcile_stray_decisions(&self, _: &str, _: ChainFn) -> Result<Vec<u128>, RepoError> {
        Ok(vec![])
    }
}

fn intent(clock: &FakeClock) -> OrderIntent {
    OrderIntent {
        id: IntentId(1),
        symbol: "ABC".into(),
        side: Side::Buy,
        qty: 500,
        kind: OrderKind::Limit(Decimal::from(50)),
        product: Product::Mis,
        reduce_only: false,
        created_at: clock.now_ist(),
    }
}

/// The task took the Approve, then died in the send. The handle answers `ReplyLost` (not
/// `Closed`), and a later call is `Closed`.
#[tokio::test]
async fn closed_after_accept_is_decision_unconfirmed() {
    let clk = clock();
    let exec = Exec::default();
    let mem = Arc::new(Mem::default());
    let risk: RiskConfig = parse_str(RISK).unwrap();
    let pipe = Pipeline::new(
        exec.clone(),
        Arc::new(Pass),
        Quote,
        mem.clone(),
        Approvals(mem),
        PipelineConfig::from_section(&risk.execution),
        clk.clone(),
    );
    let handle = pipe.spawn();
    handle.submit(intent(&clk)).await.expect("queued");

    let first = handle
        .decide(IntentId(1), ApprovalDecision::Approve, "u")
        .await;
    assert!(
        matches!(first, Err(PipelineError::ReplyLost)),
        "accepted, then the reply dropped: {first:?}"
    );
    assert_eq!(*exec.placed.lock().unwrap(), vec![IntentId(1)]);

    let second = handle
        .decide(IntentId(1), ApprovalDecision::Approve, "u")
        .await;
    assert!(
        matches!(second, Err(PipelineError::Closed)),
        "never accepted: {second:?}"
    );
}
