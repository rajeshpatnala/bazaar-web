//! `SafetyGuard` (kill switch, breaker, rate limit in that fixed order) and the `GuardedExecutor`
//! decorator that re-checks it right before `inner.place`. The pipeline (slice 3) pre-checks with
//! the non-consuming `peek`; only `GuardedExecutor::place` consumes a rate slot, so one order uses
//! exactly one slot (CR-105-1). This is the second layer: a caller holding only the guarded
//! wrapper cannot skip a guard.

use std::sync::Arc;

use bazaar_core::clock::Clock;
use bazaar_core::ports::{AuditRepo, KillSwitchRepo};
use chrono::DateTime;
use chrono_tz::Tz;

use crate::breaker::{DailyLossBreaker, PnlSource, Refusal};
use crate::executor::{ApprovedOrder, ExecAck, ExecError, Executor};
use crate::killswitch::KillSwitch;
use crate::ratelimit::RateLimiter;
use crate::types::OrderIntent;

/// The three pre-send guards. Generic over the stores, never `dyn`.
pub struct SafetyGuard<R: KillSwitchRepo, P: PnlSource, A: AuditRepo> {
    kill: KillSwitch<R>,
    breaker: DailyLossBreaker<P, A>,
    limiter: RateLimiter,
    /// `execution.breaker_engages_kill_switch`.
    breaker_engages_kill_switch: bool,
}

impl<R: KillSwitchRepo, P: PnlSource, A: AuditRepo> std::fmt::Debug for SafetyGuard<R, P, A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SafetyGuard").finish_non_exhaustive()
    }
}

impl<R: KillSwitchRepo, P: PnlSource, A: AuditRepo> SafetyGuard<R, P, A> {
    pub const fn new(
        kill: KillSwitch<R>,
        breaker: DailyLossBreaker<P, A>,
        limiter: RateLimiter,
        breaker_engages_kill_switch: bool,
    ) -> Self {
        Self {
            kill,
            breaker,
            limiter,
            breaker_engages_kill_switch,
        }
    }

    /// The kill switch the guard checks (the pipeline engages and releases it here).
    pub const fn kill(&self) -> &KillSwitch<R> {
        &self.kill
    }

    /// Pipeline pre-check: the same refusals as `place` but no rate slot is consumed.
    ///
    /// # Errors
    /// `KillSwitch`, `BreakerTripped` or `RateLimited`.
    pub async fn peek(&self, intent: &OrderIntent, now: DateTime<Tz>) -> Result<(), ExecError> {
        self.run(intent, now, false).await
    }

    /// First refusal wins; the limiter is consumed only when everything before it passed.
    pub(crate) async fn check(
        &self,
        intent: &OrderIntent,
        now: DateTime<Tz>,
    ) -> Result<(), ExecError> {
        self.run(intent, now, true).await
    }

    async fn run(
        &self,
        intent: &OrderIntent,
        now: DateTime<Tz>,
        consume: bool,
    ) -> Result<(), ExecError> {
        self.kill.admits(intent.reduce_only).await?;
        match self.breaker.check(now).await {
            None => {}
            Some(Refusal::Tripped { .. }) if self.breaker_engages_kill_switch => {
                // Idempotent; a failed write still leaves the latch set (refuses). After a
                // same-day release the next check engages again (and audits it): a tripped day
                // stays blocked (RISK-105-6).
                if let Err(e) = self.kill.engage("breaker", "daily loss limit").await {
                    tracing::warn!(error = %e, "breaker could not persist the kill switch");
                }
                self.kill.admits(intent.reduce_only).await?;
            }
            // `AwaitingMarks` (before the open, no price yet) never engages the kill switch and
            // never clears: an entry is refused, an exit passes (RISK-384-1).
            Some(_) if !intent.reduce_only => return Err(ExecError::BreakerTripped),
            Some(_) => {}
        }
        if consume {
            self.limiter.try_acquire(now, intent.reduce_only)
        } else {
            self.limiter.peek(now, intent.reduce_only)
        }
    }
}

/// Wraps an executor so every placement is guarded.
pub struct GuardedExecutor<E: Executor, R: KillSwitchRepo, P: PnlSource, A: AuditRepo> {
    inner: E,
    guard: SafetyGuard<R, P, A>,
    clock: Arc<dyn Clock>,
}

impl<E: Executor, R: KillSwitchRepo, P: PnlSource, A: AuditRepo> std::fmt::Debug
    for GuardedExecutor<E, R, P, A>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GuardedExecutor").finish_non_exhaustive()
    }
}

impl<E: Executor, R: KillSwitchRepo, P: PnlSource, A: AuditRepo> GuardedExecutor<E, R, P, A> {
    pub const fn new(inner: E, guard: SafetyGuard<R, P, A>, clock: Arc<dyn Clock>) -> Self {
        Self {
            inner,
            guard,
            clock,
        }
    }

    /// The guard, for the pipeline's non-consuming pre-check and kill-switch commands.
    pub const fn guard(&self) -> &SafetyGuard<R, P, A> {
        &self.guard
    }
}

impl<E: Executor, R: KillSwitchRepo, P: PnlSource, A: AuditRepo> Executor
    for GuardedExecutor<E, R, P, A>
{
    async fn place(&self, order: &ApprovedOrder) -> Result<ExecAck, ExecError> {
        self.guard
            .check(order.intent(), self.clock.now_ist())
            .await?;
        self.inner.place(order).await
    }
}

#[cfg(test)]
#[allow(clippy::unused_async_trait_impl)]
mod tests {
    use super::*;
    use crate::breaker::fakes::{FakePnl, breaker_on};
    use crate::killswitch::fakes::{At, MemRepo, Shared};
    use crate::types::{IntentId, OrderKind, Product};
    use bazaar_risk::types::Side;
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

    struct Recording(Arc<AtomicU32>);
    impl Executor for Recording {
        async fn place(&self, o: &ApprovedOrder) -> Result<ExecAck, ExecError> {
            self.0.fetch_add(1, SeqCst);
            Ok(ExecAck {
                intent_id: o.intent().id,
                external_id: "x".into(),
                filled_qty: o.intent().qty,
                avg_price: None,
            })
        }
    }

    struct Fixed(DateTime<Tz>);
    impl Clock for Fixed {
        fn now_ist(&self) -> DateTime<Tz> {
            self.0
        }
    }

    fn intent(reduce_only: bool) -> OrderIntent {
        OrderIntent {
            id: IntentId(1),
            symbol: "ABC".into(),
            side: Side::Buy,
            qty: 1,
            kind: OrderKind::Market,
            product: Product::Mis,
            reduce_only,
            created_at: At.now_ist(),
        }
    }

    struct Rig {
        ex: GuardedExecutor<Recording, Shared, FakePnl, MemRepo>,
        calls: Arc<AtomicU32>,
        repo: Arc<MemRepo>,
    }

    async fn rig(pnl: i64, per_min: u32, engage: bool, allow_reduce: bool) -> Rig {
        let repo = Arc::new(MemRepo::default());
        let calls = Arc::new(AtomicU32::new(0));
        let kill = KillSwitch::new(
            Shared(repo.clone()),
            Arc::new(At),
            "RELEASE KILL SWITCH".into(),
            allow_reduce,
        )
        .unwrap();
        let breaker = breaker_on(FakePnl::set(pnl, false), &repo, At.now_ist()).await;
        let guard = SafetyGuard::new(
            kill,
            breaker,
            RateLimiter::new(100, per_min, 100).unwrap(),
            engage,
        );
        let ex = GuardedExecutor::new(Recording(calls.clone()), guard, Arc::new(At));
        Rig { ex, calls, repo }
    }

    async fn place(r: &Rig, reduce: bool) -> Result<ExecAck, ExecError> {
        r.ex.place(&ApprovedOrder::new(intent(reduce))).await
    }

    #[tokio::test]
    async fn passing_intent_reaches_inner_once() {
        let r = rig(0, 10, false, true).await;
        assert!(place(&r, false).await.is_ok());
        assert_eq!(r.calls.load(SeqCst), 1);
    }

    #[tokio::test]
    async fn each_layer_refuses_without_reaching_inner() {
        let r = rig(0, 10, false, true).await;
        r.ex.guard.kill.engage("user", "t").await.unwrap();
        assert_eq!(place(&r, false).await, Err(ExecError::KillSwitch));
        let r = rig(-3000, 10, false, true).await;
        assert_eq!(place(&r, false).await, Err(ExecError::BreakerTripped));
        let r = rig(0, 1, false, true).await;
        place(&r, false).await.unwrap();
        assert_eq!(place(&r, false).await, Err(ExecError::RateLimited));
        assert_eq!(r.calls.load(SeqCst), 1);
    }

    #[tokio::test]
    async fn erroring_kill_switch_repo_refuses_even_reduce_only() {
        let r = rig(0, 10, false, true).await;
        r.repo.fail_read.store(true, SeqCst);
        assert_eq!(place(&r, true).await, Err(ExecError::KillSwitch));
        assert_eq!(r.calls.load(SeqCst), 0);
    }

    #[tokio::test]
    async fn breaker_without_kill_switch_still_lets_a_reduce_only_exit_pass() {
        let r = rig(-3000, 10, false, false).await;
        assert!(place(&r, true).await.is_ok());
        assert_eq!(place(&r, false).await, Err(ExecError::BreakerTripped));
    }

    #[tokio::test]
    async fn breaker_engaging_kill_switch_follows_reduce_only_config() {
        let r = rig(-3000, 10, true, false).await;
        assert_eq!(place(&r, true).await, Err(ExecError::KillSwitch));
        assert!(r.ex.guard.kill.is_engaged().await);
        let r = rig(-3000, 10, true, true).await;
        assert!(place(&r, true).await.is_ok());
        assert_eq!(place(&r, false).await, Err(ExecError::KillSwitch));
    }

    /// AC-69, the `GuardedExecutor::place` layer alone: before the open with no price yet every
    /// entry is refused as a breaker refusal and never reaches the executor, every exit passes,
    /// nothing is latched or engaged; from the open the same book trips and engages.
    #[tokio::test]
    async fn awaiting_marks_refuses_entries_at_place_without_latching() {
        use crate::breaker::fakes::{NoMark, cal};
        for allow_reduce in [true, false] {
            let repo = Arc::new(MemRepo::default());
            let calls = Arc::new(AtomicU32::new(0));
            let words = "RELEASE KILL SWITCH".into();
            let kill = KillSwitch::new(Shared(repo.clone()), Arc::new(At), words, allow_reduce);
            let pre = At.now_ist() - chrono::Duration::hours(2); // 08:00, before the 09:00 pre-open
            let (two, three) = (2.into(), 3.into());
            let b = DailyLossBreaker::new(NoMark(0), repo.clone(), cal(), two, three, pre);
            let limiter = RateLimiter::new(100, 100, 100).unwrap();
            let g = SafetyGuard::new(kill.unwrap(), b.await.unwrap(), limiter, true);
            let ex = GuardedExecutor::new(Recording(calls.clone()), g, Arc::new(Fixed(pre)));
            let order = |side, product, reduce_only| {
                let mut i = intent(reduce_only);
                (i.side, i.product) = (side, product);
                ApprovedOrder::new(i)
            };
            for (side, product) in [
                (Side::Buy, Product::Cnc),
                (Side::Buy, Product::Mis),
                (Side::Sell, Product::Mis),
            ] {
                let got = ex.place(&order(side, product, false)).await;
                assert_eq!(got, Err(ExecError::BreakerTripped), "{side:?} {product:?}");
            }
            assert_eq!(calls.load(SeqCst), 0, "no entry reached the executor");
            for product in [Product::Cnc, Product::Mis] {
                assert!(
                    ex.place(&order(Side::Sell, product, true)).await.is_ok(),
                    "{product:?}"
                );
            }
            assert_eq!(calls.load(SeqCst), 2);
            assert!(!ex.guard.kill.is_engaged().await);
            assert!(
                repo.rows.lock().unwrap().is_empty(),
                "no trip or kill switch row"
            );
            let open = At.now_ist();
            let entry = intent(false);
            assert_eq!(
                ex.guard.check(&entry, open).await,
                Err(ExecError::KillSwitch)
            );
            assert!(ex.guard.kill.is_engaged().await);
        }
    }

    #[tokio::test]
    async fn earlier_refusal_consumes_no_rate_slot() {
        let r = rig(0, 1, false, true).await;
        r.ex.guard.kill.engage("user", "t").await.unwrap();
        for _ in 0..3 {
            assert_eq!(place(&r, false).await, Err(ExecError::KillSwitch));
        }
        r.ex.guard
            .kill
            .release("RELEASE KILL SWITCH", "user")
            .await
            .unwrap();
        assert!(place(&r, false).await.is_ok());
    }

    #[tokio::test]
    async fn pipeline_peek_then_guarded_place_counts_one_slot() {
        let r = rig(0, 2, false, true).await;
        let i = intent(false);
        for _ in 0..5 {
            r.ex.guard.peek(&i, At.now_ist()).await.unwrap();
        }
        assert!(place(&r, false).await.is_ok());
        r.ex.guard.peek(&i, At.now_ist()).await.unwrap();
        assert!(place(&r, false).await.is_ok());
        assert_eq!(place(&r, false).await, Err(ExecError::RateLimited));
        assert_eq!(r.calls.load(SeqCst), 2);
    }

    #[tokio::test]
    async fn reduce_only_exit_passes_at_the_minute_cap_and_keeps_entry_budget() {
        let r = rig(0, 1, false, true).await;
        assert!(place(&r, false).await.is_ok());
        assert_eq!(place(&r, false).await, Err(ExecError::RateLimited));
        assert!(place(&r, true).await.is_ok());
        assert_eq!(r.calls.load(SeqCst), 2);
        // A fresh rig: exits first do not use up the single entry slot.
        let r = rig(0, 1, false, true).await;
        assert!(place(&r, true).await.is_ok());
        assert!(place(&r, false).await.is_ok());
    }

    #[tokio::test]
    async fn breaker_kill_switch_is_persisted_and_seen_by_a_second_rig() {
        let r = rig(-3000, 10, true, false).await;
        assert_eq!(place(&r, false).await, Err(ExecError::KillSwitch));
        assert!(r.repo.engaged.load(SeqCst));
        let logged = r
            .repo
            .rows
            .lock()
            .unwrap()
            .iter()
            .any(|x| x.draft.kind == "kill_switch_engaged" && x.draft.actor == "breaker");
        assert!(logged);
        let kill = KillSwitch::new(
            Shared(r.repo.clone()),
            Arc::new(At),
            "RELEASE KILL SWITCH".into(),
            false,
        )
        .unwrap();
        assert!(kill.is_engaged().await);
    }

    #[tokio::test]
    async fn released_kill_switch_on_a_tripped_day_is_engaged_again_and_audited() {
        let r = rig(-3000, 10, true, false).await;
        assert_eq!(place(&r, false).await, Err(ExecError::KillSwitch));
        r.ex.guard
            .kill
            .release("RELEASE KILL SWITCH", "user")
            .await
            .unwrap();
        assert_eq!(place(&r, false).await, Err(ExecError::KillSwitch));
        assert!(r.repo.engaged.load(SeqCst));
        let n = r
            .repo
            .rows
            .lock()
            .unwrap()
            .iter()
            .filter(|x| x.draft.kind == "kill_switch_engaged")
            .count();
        assert_eq!(n, 2);
        assert_eq!(r.calls.load(SeqCst), 0);
    }

    #[tokio::test]
    async fn accessors_expose_the_same_guard_and_kill_switch() {
        let r = rig(100, 1, false, true).await;
        r.ex.guard().kill().engage("t", "x").await.unwrap();
        assert_eq!(
            r.ex.guard().peek(&intent(false), At.now_ist()).await,
            Err(ExecError::KillSwitch)
        );
        assert_eq!(r.calls.load(SeqCst), 0);
    }
}
