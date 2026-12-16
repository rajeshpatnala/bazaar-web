//! Clock-tick driver (BZ-511 S2): feeds the paper executor, expires stale approvals, raises the
//! `square_off_blocked` alarm (RISK-119-6) and supplies the breaker's P&L from the ledger.
//!
//! A blocked MIS square-off leaves a position open, so it is loud: an alarm on `GET /status` and
//! an error log (first pass, then every [`LOG_EVERY`] passes; the paper executor itself logs on
//! every tick) until a tick completes it (owner decision: no Telegram).

use std::future::Future;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bazaar_core::clock::Clock;
use bazaar_core::ports::{PaperLedgerRepo, SourceError};
use bazaar_execution::breaker::{DayPnl, PnlSource};
use bazaar_execution::pipeline::PipelineHandle;
use bazaar_paper::account::LedgerKind;
use bazaar_paper::executor::{ClockOutcome, TickOutcome};
use bazaar_paper::fill::Tick;
use bazaar_paper::line_cap::{EXIT_READ_GUARD, SESSION_BUY_CAP};
use bazaar_paper::watch::SquareOffWatch;
use bazaar_store::SqliteStore;
use rust_decimal::Decimal;
use thiserror::Error;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::Paper;
use crate::state::AlarmBoard;

/// Alarm code shown on `GET /status` while a square-off is blocked.
pub const ALARM_SQUARE_OFF: &str = "square_off_blocked";
/// Alarm code while the active paper session holds at least `SESSION_BUY_CAP` lines, or its line
/// count cannot be read (AC-51): new buys are refused until a new session starts.
pub const ALARM_SESSION_NEARLY_FULL: &str = "session_nearly_full";
const FULL_TEXT: &str = "Paper session nearly full: new buys are refused and, near the limit, \
only whole-position exits are accepted. Start a new paper session to buy again.";
const COUNT_UNREADABLE_TEXT: &str = "Paper session size cannot be read: new buys are refused \
until it can; exits still work.";
/// Alarm code while the active session is past `EXIT_READ_GUARD` (RISK-373-6): sells are refused.
pub const ALARM_SESSION_READ_BOUND: &str = "session_read_bound";
const READ_BOUND_TEXT: &str = "Paper session at its storage limit: sells are refused so the \
session can still be restored after a restart. Open positions need attention.";
/// Alarm code while restored positions have no instrument spec (AC-55).
pub const ALARM_RESTORED_WITHOUT_SPEC: &str = "restored_without_spec";
/// Alarm code while the audit anchor write is failing (ADR 0003): rows after the last good anchor
/// write could be truncated undetected until it is repaired.
const ALARM_AUDIT_ANCHOR: &str = "audit_anchor_lag";
const ANCHOR_TEXT: &str = "History checkpoint is out of date: the latest activity history is not \
protected yet. The app retries; if this stays, check free disk space and data folder permissions.";
const ALARM_TEXT: &str = "MIS square-off not done: an intraday position is still open (blocked, \
not queued yet, or carried from an earlier day) until it fills";
/// While an alarm is up, the driver's own error log repeats every this many passes.
const LOG_EVERY: u32 = 30;
/// Bound on the last pass after cancel (RISK-142-6): a hung store cannot hang shutdown.
const FINAL_PASS_TIMEOUT: Duration = Duration::from_secs(5);
/// Bound on waiting for the driver task to finish after cancel.
pub const STOP_WAIT: Duration = Duration::from_secs(10);
/// Floor on the pass interval (a zero interval would spin).
const MIN_EVERY: Duration = Duration::from_millis(100);

/// Whether any position is open (the P&L would need a mark price).
type HasOpenPositions = Arc<dyn Fn() -> bool + Send + Sync>;

/// Day P&L for the breaker, derived from the current-epoch ledger. Fail closed: with any open
/// position the P&L needs a mark price that is not available, so it is `Unavailable`; so is any
/// unreadable ledger line or a non-positive opening equity. Never a guessed zero.
/// Still wired into the runtime until the next F10 slice 4 PR swaps in [`super::LedgerPnl`].
#[derive(Clone)]
pub struct SessionPnl {
    store: SqliteStore,
    has_open: HasOpenPositions,
    clock: Arc<dyn Clock>,
}

impl std::fmt::Debug for SessionPnl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionPnl").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Driver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Driver").finish_non_exhaustive()
    }
}

impl SessionPnl {
    #[must_use]
    pub fn new(store: SqliteStore, has_open: HasOpenPositions, clock: Arc<dyn Clock>) -> Self {
        Self {
            store,
            has_open,
            clock,
        }
    }

    async fn compute(&self) -> Result<DayPnl, SourceError> {
        let today = self.clock.now_ist().date_naive().to_string();
        let lines = PaperLedgerRepo::current_epoch(&self.store)
            .await
            .map_err(|_| SourceError::Unavailable)?;
        // Checked AFTER the ledger read: a fill booked in between shows as a loss (a false trip),
        // never as a hidden one.
        if (self.has_open)() {
            return Err(SourceError::Unavailable);
        }
        let (mut base, mut pnl) = (Decimal::ZERO, Decimal::ZERO);
        for l in &lines {
            let kind = LedgerKind::parse(&l.kind).ok_or(SourceError::Unavailable)?;
            // Ledger lines are stamped with the IST clock (`+05:30`); anything else is refused.
            let day = l
                .ts_ist_rfc3339
                .strip_suffix("+05:30")
                .and_then(|t| t.get(..10))
                .ok_or(SourceError::Unavailable)?;
            let slot = if day < today.as_str() || kind == LedgerKind::Opening {
                &mut base
            } else {
                &mut pnl
            };
            *slot = slot.checked_add(l.amount).ok_or(SourceError::Unavailable)?;
        }
        if base <= Decimal::ZERO {
            return Err(SourceError::Unavailable);
        }
        Ok(DayPnl {
            pnl,
            equity_base: base,
        })
    }
}

impl PnlSource for SessionPnl {
    fn day_pnl(&self) -> impl Future<Output = Result<DayPnl, SourceError>> + Send {
        self.compute()
    }
}

/// Drives the paper executor and the approval timer. Held in an `Arc`: `run` takes one clone and
/// the quote feed slice calls [`Driver::on_tick`] on another (HARD CONDITION in the F10 record).
pub struct Driver {
    paper: Arc<Paper>,
    handle: PipelineHandle,
    alarms: AlarmBoard,
    clock: Arc<dyn Clock>,
    watch: Mutex<SquareOffWatch>,
    /// The store whose audit anchor health is watched (`None`: nothing watched).
    anchor: Option<SqliteStore>,
    /// Passes since the alarm went up (for the log rate limit).
    up_passes: AtomicU32,
}

impl Driver {
    #[must_use]
    pub fn new(
        paper: Arc<Paper>,
        handle: PipelineHandle,
        alarms: AlarmBoard,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            paper,
            handle,
            alarms,
            clock,
            watch: Mutex::new(SquareOffWatch::default()),
            anchor: None,
            up_passes: AtomicU32::new(0),
        }
    }

    /// Watch the audit anchor of `store` each timer pass: a lagging anchor raises
    /// [`ALARM_AUDIT_ANCHOR`] (after one retry) and a repaired one clears it.
    #[must_use]
    pub fn with_anchor(mut self, store: SqliteStore) -> Self {
        self.anchor = Some(store);
        self
    }

    /// Retry a lagging anchor write once, then raise or clear the alarm from the status.
    async fn check_anchor(&self) {
        let Some(store) = &self.anchor else { return };
        let mut st = store.anchor_status().await;
        if st.is_some_and(|s| s.lag) {
            if store.anchor_flush().await.is_err() {
                tracing::warn!(
                    category = "anchor_write",
                    "history checkpoint write still failing"
                );
            }
            st = store.anchor_status().await;
        }
        // No status at all means no anchor on a store that must have one: alarm, never "fine".
        if st.is_none_or(|s| s.lag) {
            self.alarms.raise(
                ALARM_AUDIT_ANCHOR,
                ANCHOR_TEXT,
                &self.clock.now_ist().to_rfc3339(),
            );
        } else {
            self.alarms.clear(ALARM_AUDIT_ANCHOR);
        }
    }

    fn refresh_alarm(&self) {
        let outstanding = self
            .watch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .outstanding();
        if outstanding > 0 {
            if self
                .up_passes
                .fetch_add(1, Ordering::Relaxed)
                .is_multiple_of(LOG_EVERY)
            {
                tracing::error!(outstanding, "MIS square-off still blocked");
            }
            self.alarms.raise(
                ALARM_SQUARE_OFF,
                ALARM_TEXT,
                &self.clock.now_ist().to_rfc3339(),
            );
        } else {
            self.up_passes.store(0, Ordering::Relaxed);
            self.alarms.clear(ALARM_SQUARE_OFF);
        }
    }

    /// AC-51: the session-size alarm, refreshed on every tick and timer pass (a `COUNT(*)`).
    async fn check_session(&self) {
        let now = self.clock.now_ist().to_rfc3339();
        let lines = self.paper.session_lines().await;
        match session_alarm(lines) {
            Some(text) => self.alarms.set(ALARM_SESSION_NEARLY_FULL, text, &now),
            None => _ = self.alarms.clear(ALARM_SESSION_NEARLY_FULL),
        }
        if read_bound_alarm(lines) {
            self.alarms
                .set(ALARM_SESSION_READ_BOUND, READ_BOUND_TEXT, &now);
        } else {
            _ = self.alarms.clear(ALARM_SESSION_READ_BOUND);
        }
    }

    /// AC-55: the no-spec alarm, on the timer pass only (CR-373-2: a spec lookup per held
    /// symbol stays off the tick path; a tick never clears or raises it).
    fn check_specs(&self) {
        let now = self.clock.now_ist().to_rfc3339();
        match self.paper.held_without_spec() {
            0 => _ = self.alarms.clear(ALARM_RESTORED_WITHOUT_SPEC),
            n => self
                .alarms
                .set(ALARM_RESTORED_WITHOUT_SPEC, &no_spec_text(n), &now),
        }
    }

    /// Feed one market tick (the quote feed calls this when one is wired).
    pub async fn on_tick(&self, tick: &Tick) {
        let out = self.paper.on_tick(tick).await;
        self.apply_tick(&out);
        self.check_session().await;
    }

    fn apply_tick(&self, out: &TickOutcome) {
        self.watch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .on_tick(out);
        self.refresh_alarm();
    }

    /// One timer pass: clock work (expiry, square-off), then stale approvals.
    pub async fn on_timer(&self) {
        let out = self.paper.on_clock().await;
        self.apply_clock(&out);
        if let Err(e) = self.handle.expire_stale().await {
            tracing::error!(error = %e, "approval expiry pass failed");
        }
        self.check_anchor().await;
        self.check_session().await;
        self.check_specs();
    }

    fn apply_clock(&self, out: &ClockOutcome) {
        self.watch
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .on_clock(out);
        self.refresh_alarm();
    }

    /// Run until `cancel`, then one last bounded pass.
    pub async fn run(self: Arc<Self>, every: Duration, cancel: CancellationToken) {
        let pass = || self.on_timer();
        if !run_loop(every, cancel, FINAL_PASS_TIMEOUT, pass).await {
            tracing::error!("final tick-driver pass did not finish in time");
        }
    }
}

/// The session-size alarm text for an active-session line count (`None`: unreadable, which
/// fails closed as full), or `None` below the cap.
fn session_alarm(lines: Option<usize>) -> Option<&'static str> {
    match lines {
        Some(n) if n < SESSION_BUY_CAP => None,
        Some(_) => Some(FULL_TEXT),
        None => Some(COUNT_UNREADABLE_TEXT),
    }
}

/// Whether the executor refuses sells for the read bound at this count (an unreadable count
/// does not: sells still pass then).
fn read_bound_alarm(lines: Option<usize>) -> bool {
    lines.is_some_and(|n| n > EXIT_READ_GUARD)
}

/// A count only, never a symbol (RG-Q4).
fn no_spec_text(n: usize) -> String {
    format!("{n} restored positions have no instrument spec and cannot be exited until it loads")
}

/// Loop `pass` every `every` until `cancel`, then run it once more bounded by `final_timeout`;
/// returns whether that last pass finished in time.
async fn run_loop<F, Fut>(
    every: Duration,
    cancel: CancellationToken,
    final_timeout: Duration,
    pass: F,
) -> bool
where
    F: Fn() -> Fut,
    Fut: Future<Output = ()>,
{
    let mut t = tokio::time::interval(every.max(MIN_EVERY));
    loop {
        tokio::select! {
            biased;
            () = cancel.cancelled() => break,
            _ = t.tick() => pass().await,
        }
    }
    tokio::time::timeout(final_timeout, pass()).await.is_ok()
}

/// The driver task ended while the server was still serving (RISK-142-1).
#[derive(Debug, Error)]
#[error("tick driver stopped before shutdown: {0}")]
pub struct DriverStopped(pub String);

/// Run `serve` while watching the driver task: if the task ends or panics first, the server
/// future is dropped (it stops serving) and the error is returned, so a dead safety loop never
/// runs silently. `task` must not be awaited again after an `Err`.
///
/// # Errors
/// [`DriverStopped`] when the task finished before `serve`.
pub async fn serve_while_driven<T>(
    serve: impl Future<Output = T>,
    task: &mut JoinHandle<()>,
) -> Result<T, DriverStopped> {
    tokio::select! {
        out = serve => Ok(out),
        done = &mut *task => Err(DriverStopped(match done {
            Ok(()) => "task returned".to_owned(),
            Err(e) if e.is_panic() => "task panicked".to_owned(),
            Err(e) => format!("task failed: {e}"),
        })),
    }
}

/// After cancel: wait up to `wait` for the task; abort it on timeout. True on a clean finish.
async fn stop(task: &mut JoinHandle<()>, wait: Duration) -> bool {
    match tokio::time::timeout(wait, &mut *task).await {
        Ok(Ok(())) => true,
        Ok(Err(_)) => false,
        Err(_) => {
            task.abort();
            false
        }
    }
}

/// Shut down after serving ended (RISK-175-1). `served` is what [`serve_while_driven`] returned.
/// The driver is cancelled and stopped only when serving ended on its own (`Ok`): on
/// `Err(DriverStopped)` the select already consumed the finished `JoinHandle`, and polling it
/// again panics ("`JoinHandle` polled after completion"). `flush` (the audit anchor flush) runs on
/// every path, after the stop, and never fails the shutdown. Returns `served` unchanged.
///
/// # Errors
/// The `DriverStopped` carried in `served`.
pub async fn shutdown<T>(
    served: Result<T, DriverStopped>,
    cancel: &CancellationToken,
    task: &mut JoinHandle<()>,
    wait: Duration,
    flush: impl Future<Output = ()>,
) -> Result<T, DriverStopped> {
    cancel.cancel();
    if served.is_ok() && !stop(task, wait).await {
        tracing::error!("tick driver did not stop cleanly");
    }
    flush.await;
    served
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::path::Path;

    use bazaar_core::calendar::MarketCalendar;
    use bazaar_core::config::{CalendarConfig, load};
    use bazaar_core::ports::LedgerEntry;
    use bazaar_core::testutil::FakeClock;
    use bazaar_execution::executor::ExecError;
    use bazaar_execution::types::{IntentId, Product};
    use bazaar_paper::fill::{FillReason, SimFill};
    use bazaar_risk::types::Side;
    use chrono::TimeZone;
    use chrono_tz::Asia::Kolkata;

    use super::*;
    use crate::runtime::{Runtime, start};

    const RISK: &str = include_str!("../../../../fixtures/config/risk.toml");

    fn clock() -> Arc<FakeClock> {
        Arc::new(FakeClock::at(
            Kolkata.with_ymd_and_hms(2026, 11, 19, 11, 0, 0).unwrap(),
        ))
    }

    async fn rt(c: &Arc<FakeClock>) -> (Runtime, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let cfg = concat!(env!("CARGO_MANIFEST_DIR"), "/../../config");
        let cal = MarketCalendar::from_config(&load::<CalendarConfig>(Path::new(cfg)).unwrap());
        let r = start(
            &dir.path().join("x.db"),
            RISK,
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config"),
            c.clone(),
            cal,
        )
        .await
        .unwrap();
        (r, dir)
    }

    fn driver(r: &Runtime, c: &Arc<FakeClock>) -> (Driver, AlarmBoard) {
        let alarms = AlarmBoard::new();
        let d = Driver::new(r.paper.clone(), r.handle.clone(), alarms.clone(), c.clone());
        (d, alarms)
    }

    fn fill(id: u128, complete: bool, c: &FakeClock) -> SimFill {
        SimFill {
            id: IntentId(id),
            symbol: "ABC".into(),
            side: Side::Sell,
            qty: 1,
            price: Decimal::from(50),
            product: Product::Mis,
            at: c.now_ist(),
            complete,
            reason: FillReason::SquareOff,
        }
    }

    fn filled(f: SimFill) -> TickOutcome {
        TickOutcome {
            fills: vec![f],
            ..TickOutcome::default()
        }
    }

    /// RISK-119-6: the alarm is up while a square-off is blocked and goes only when that order's
    /// COMPLETING fill is booked (RISK-142-3). The booking glue itself is tested in `paper`.
    #[tokio::test]
    async fn the_alarm_follows_the_watch_and_a_partial_fill_does_not_clear_it() {
        let c = clock();
        let (r, _d) = rt(&c).await;
        let (d, alarms) = driver(&r, &c);
        d.apply_tick(&TickOutcome {
            blocked_square_offs: vec![(IntentId(5), ExecError::Storage)],
            ..TickOutcome::default()
        });
        let a = alarms.snapshot();
        assert_eq!(a.len(), 1);
        assert_eq!(
            (a[0].code.as_str(), a[0].message.as_str()),
            (ALARM_SQUARE_OFF, ALARM_TEXT)
        );
        d.apply_tick(&filled(fill(5, false, &c)));
        assert_eq!(alarms.snapshot().len(), 1, "partial fill keeps the alarm");
        d.apply_tick(&filled(fill(5, true, &c)));
        assert_eq!(alarms.snapshot(), vec![]);
    }

    #[tokio::test]
    async fn a_square_off_that_cannot_be_queued_alarms_until_a_clock_call_queues_it() {
        let c = clock();
        let (r, _d) = rt(&c).await;
        let (d, alarms) = driver(&r, &c);
        let mut out = ClockOutcome::default();
        out.square_off.failed.push("ABC".into());
        d.apply_clock(&out);
        assert_eq!(alarms.snapshot()[0].code, ALARM_SQUARE_OFF);
        d.apply_clock(&ClockOutcome::default());
        assert_eq!(alarms.snapshot(), vec![]);
    }

    /// AC-51: no alarm below the buy cap, the full text at and past it, and an unreadable count
    /// fails closed with its own text (buys refused, exits work).
    #[test]
    fn session_alarm_follows_the_count_and_an_unreadable_one_alarms() {
        assert_eq!(session_alarm(Some(0)), None);
        assert_eq!(session_alarm(Some(SESSION_BUY_CAP - 1)), None);
        assert_eq!(session_alarm(Some(SESSION_BUY_CAP)), Some(FULL_TEXT));
        assert_eq!(session_alarm(Some(usize::MAX)), Some(FULL_TEXT));
        assert_eq!(session_alarm(None), Some(COUNT_UNREADABLE_TEXT));
        assert_eq!(
            no_spec_text(3),
            "3 restored positions have no instrument spec and cannot be exited until it loads"
        );
    }

    /// RISK-142-6: a pre-cancelled loop still makes the final pass, and a stalled one is cut off.
    #[tokio::test]
    async fn the_final_pass_runs_after_cancel_and_is_bounded() {
        let cancel = CancellationToken::new();
        cancel.cancel();
        let runs = AtomicU32::new(0);
        let ok = run_loop(
            Duration::from_secs(3600),
            cancel.clone(),
            Duration::from_secs(5),
            || {
                runs.fetch_add(1, Ordering::SeqCst);
                std::future::ready(())
            },
        )
        .await;
        assert!(ok);
        assert_eq!(runs.load(Ordering::SeqCst), 1, "exactly the final pass");
        let stalled = run_loop(
            Duration::from_secs(3600),
            cancel,
            Duration::from_millis(50),
            std::future::pending::<()>,
        )
        .await;
        assert!(!stalled);
    }

    /// A failing anchor write raises the alarm on a timer pass; a repaired one clears it.
    #[tokio::test]
    async fn a_lagging_audit_anchor_raises_the_alarm_and_repair_clears_it() {
        let c = clock();
        let (r, dir) = rt(&c).await;
        let alarms = AlarmBoard::new();
        let d = Driver::new(r.paper.clone(), r.handle.clone(), alarms.clone(), c.clone())
            .with_anchor(r.store.clone());
        d.on_timer().await;
        assert_eq!(alarms.snapshot(), vec![], "healthy anchor: no alarm");
        // The first audit row creates the anchor file; a second one then has to rewrite it.
        r.handle
            .set_kill_switch(true, "owner", "first")
            .await
            .unwrap();
        r.store.anchor_flush().await.unwrap();
        // A directory where the anchor file belongs makes every write fail.
        let ap = dir.path().join("x.db.anchor");
        std::fs::remove_file(&ap).unwrap();
        std::fs::create_dir(&ap).unwrap();
        r.handle
            .set_kill_switch(false, "owner", "RELEASE KILL SWITCH")
            .await
            .unwrap();
        r.store.anchor_flush().await.unwrap_err();
        d.on_timer().await;
        let a = alarms.snapshot();
        assert_eq!(a.len(), 1, "{a:?}");
        // Literals: the code is the stable machine key (API contract), the text owner wording.
        assert_eq!(
            (a[0].code.as_str(), a[0].message.as_str()),
            (
                "audit_anchor_lag",
                "History checkpoint is out of date: the latest activity history is not protected \
                 yet. The app retries; if this stays, check free disk space and data folder \
                 permissions."
            )
        );
        // Repair: the next pass retries the write, finds it good and clears the alarm.
        std::fs::remove_dir(&ap).unwrap();
        d.on_timer().await;
        assert_eq!(alarms.snapshot(), vec![]);
        assert!(!r.store.anchor_status().await.unwrap().lag);
    }

    /// A driver that watches no store never raises the anchor alarm.
    #[tokio::test]
    async fn a_driver_without_an_anchor_store_never_raises_the_anchor_alarm() {
        let c = clock();
        let (r, _d) = rt(&c).await;
        let (d, alarms) = driver(&r, &c);
        d.on_timer().await;
        assert_eq!(alarms.snapshot(), vec![]);
    }

    /// RISK-175-2: a watched store that has no anchor (opened without one) is an alarm, not a pass.
    #[tokio::test]
    async fn a_watched_store_without_an_anchor_raises_the_alarm() {
        let c = clock();
        let (r, dir) = rt(&c).await;
        let plain = SqliteStore::open(&dir.path().join("plain.db"))
            .await
            .unwrap();
        let alarms = AlarmBoard::new();
        let d = Driver::new(r.paper.clone(), r.handle.clone(), alarms.clone(), c.clone())
            .with_anchor(plain);
        d.on_timer().await;
        let a = alarms.snapshot();
        assert_eq!(a.len(), 1, "{a:?}");
        assert_eq!(a[0].code.as_str(), ALARM_AUDIT_ANCHOR);
    }

    #[tokio::test]
    async fn run_stops_on_cancel_through_the_public_entry() {
        let c = clock();
        let (r, _d) = rt(&c).await;
        let (d, _a) = driver(&r, &c);
        let cancel = CancellationToken::new();
        let mut task = tokio::spawn(Arc::new(d).run(Duration::from_millis(100), cancel.clone()));
        cancel.cancel();
        assert!(stop(&mut task, Duration::from_secs(5)).await);
    }

    /// RISK-175-1: the tokio claim behind `shutdown`: a finished `JoinHandle` polled again panics.
    #[tokio::test]
    async fn a_joinhandle_polled_after_completion_panics() {
        let mut t = tokio::spawn(async {});
        (&mut t).await.unwrap();
        let again = tokio::spawn(t);
        assert!(again.await.unwrap_err().is_panic());
    }

    /// RISK-175-1: driver died first: no second poll, the flush still runs, the error returns.
    #[tokio::test]
    async fn shutdown_after_a_dead_driver_flushes_without_polling_the_task_again() {
        let mut t = tokio::spawn(async { panic!("boom") });
        let served = serve_while_driven(std::future::pending::<()>(), &mut t).await;
        let flushed = Arc::new(AtomicU32::new(0));
        let f = flushed.clone();
        let cancel = CancellationToken::new();
        let out = tokio::spawn(async move {
            shutdown(
                served,
                &cancel,
                &mut t,
                Duration::from_secs(5),
                async move {
                    f.fetch_add(1, Ordering::SeqCst);
                },
            )
            .await
        })
        .await
        .expect("shutdown must not panic");
        assert_eq!(out.unwrap_err().0, "task panicked");
        assert_eq!(flushed.load(Ordering::SeqCst), 1);
    }

    /// RISK-175-1: serving ended on its own: the driver is cancelled and stopped, then flushed.
    #[tokio::test]
    async fn shutdown_after_clean_serving_stops_the_driver_then_flushes() {
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        let mut t = tokio::spawn(async move { c2.cancelled().await });
        let flushed = Arc::new(AtomicU32::new(0));
        let f = flushed.clone();
        let out = shutdown(Ok(7), &cancel, &mut t, Duration::from_secs(5), async move {
            f.fetch_add(1, Ordering::SeqCst);
        })
        .await;
        assert_eq!(out.unwrap(), 7);
        assert!(cancel.is_cancelled());
        assert!(t.is_finished(), "the driver was awaited to completion");
        assert_eq!(flushed.load(Ordering::SeqCst), 1);
    }

    /// RISK-142-1 / SEC-142-1: a dead driver ends serving instead of running silently.
    #[tokio::test]
    async fn a_panicking_or_returning_driver_ends_the_server_future() {
        let mut t = tokio::spawn(async { panic!("boom") });
        let e = serve_while_driven(std::future::pending::<()>(), &mut t)
            .await
            .unwrap_err();
        assert_eq!(e.0, "task panicked");
        let mut t = tokio::spawn(async {});
        let e = serve_while_driven(std::future::pending::<()>(), &mut t)
            .await
            .unwrap_err();
        assert_eq!(e.0, "task returned");
        // The server finishing first is the normal path.
        let mut t = tokio::spawn(std::future::pending::<()>());
        assert_eq!(serve_while_driven(async { 7 }, &mut t).await.unwrap(), 7);
        t.abort();
    }

    #[tokio::test]
    async fn stop_aborts_a_task_that_does_not_finish() {
        let mut t = tokio::spawn(std::future::pending::<()>());
        assert!(!stop(&mut t, Duration::from_millis(50)).await);
        assert!(t.await.unwrap_err().is_cancelled());
    }

    /// One booked fill: its charge line, then its `kind` line.
    async fn booked(r: &Runtime, kind: &str, charge: i64, amount: i64, ts: String) {
        let epoch = PaperLedgerRepo::current_epoch(&r.store).await.unwrap()[0].epoch;
        let charge = LedgerEntry {
            epoch,
            kind: "charge".into(),
            amount: Decimal::from(charge),
            ref_id: Some(1),
            ts_ist_rfc3339: ts,
            fill: None,
        };
        let (symbol, product) = ("INFY".into(), "cnc".into());
        let trade = LedgerEntry {
            kind: kind.into(),
            amount: Decimal::from(amount),
            fill: Some(bazaar_core::ports::LedgerFill {
                symbol,
                qty: 1,
                product,
            }),
            ..charge.clone()
        };
        PaperLedgerRepo::append_many(&r.store, vec![charge, trade])
            .await
            .unwrap();
    }

    fn pnl(r: &Runtime, c: &Arc<FakeClock>, open: bool) -> SessionPnl {
        SessionPnl::new(r.store.clone(), Arc::new(move || open), c.clone())
    }

    #[tokio::test]
    async fn ledger_pnl_splits_today_from_the_opening_base() {
        let c = clock();
        let (r, _d) = rt(&c).await;
        let p = pnl(&r, &c, false);
        let got = p.day_pnl().await.unwrap();
        assert_eq!(got.pnl, Decimal::ZERO);
        assert_eq!(got.equity_base, Decimal::from(250_000));
        // Yesterday's line moves the base, today's the P&L.
        booked(&r, "sell", -10, 1010, "2026-11-18T15:00:00+05:30".into()).await;
        booked(&r, "buy", -10, -20, c.now_ist().to_rfc3339()).await;
        let got = p.day_pnl().await.unwrap();
        assert_eq!(got.pnl, Decimal::from(-30));
        assert_eq!(got.equity_base, Decimal::from(251_000));
    }

    #[tokio::test]
    async fn ledger_pnl_is_unavailable_on_an_unreadable_line() {
        let c = clock();
        let (r, _d) = rt(&c).await;
        booked(&r, "buy", -1, -1, "2026-11-19T11:00:00+00:00".into()).await;
        assert_eq!(
            pnl(&r, &c, false).day_pnl().await,
            Err(SourceError::Unavailable)
        );
    }

    /// CR-142-1: the two other fail-closed branches.
    #[tokio::test]
    async fn ledger_pnl_is_unavailable_with_an_open_position_or_a_non_positive_base() {
        let c = clock();
        let (r, _d) = rt(&c).await;
        assert_eq!(
            pnl(&r, &c, true).day_pnl().await,
            Err(SourceError::Unavailable),
            "open position"
        );
        // A prior-day loss that wipes the base out.
        booked(
            &r,
            "buy",
            -1000,
            -249_000,
            "2026-11-18T15:00:00+05:30".into(),
        )
        .await;
        assert_eq!(
            pnl(&r, &c, false).day_pnl().await,
            Err(SourceError::Unavailable),
            "base is zero"
        );
    }
}
