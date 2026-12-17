//! The breaker's P&L (F10 slice 10 / 4): every paper session of the ledger, marked with prices
//! from the executor's own ticks. Fail closed: any read, replay or mark problem is `Unavailable`,
//! never a guessed zero.

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use bazaar_core::clock::Clock;
use bazaar_core::ports::SourceError;
use bazaar_execution::breaker::{DayPnl, PnlRead, PnlSource};
use bazaar_paper::account::replay_line;
use bazaar_paper::cost_pool::PaperSessionId;
use bazaar_paper::fill::Tick;
use bazaar_paper::line_cap::RESTORE_READ_BOUND;
use bazaar_paper::pnl::{Sessions, SharedFigures, WindowPnl, session_figures, shared_figures};
use bazaar_store::{AllSessions, SqliteStore};
use chrono::DateTime;
use chrono_tz::Tz;
use rust_decimal::Decimal;

/// Day and week P&L of all paper sessions together (AC-27). The week figure is produced here;
/// enforcing `max_weekly_loss_pct` (G19) is the gate wiring's job, not slice 4's.
#[derive(Clone)]
pub struct LedgerPnl {
    store: SqliteStore,
    marks: Arc<MarkSource>,
    clock: Arc<dyn Clock>,
    starting_cash: Decimal,
    /// Active session seen by the last ledger read (0: none yet), for the trip row.
    session: Arc<AtomicU32>,
}

impl std::fmt::Debug for LedgerPnl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LedgerPnl").finish_non_exhaustive()
    }
}

impl LedgerPnl {
    /// `starting_cash` is `paper_starting_cash_inr`, the cap on both loss bases.
    #[must_use]
    pub fn new(
        store: SqliteStore,
        marks: Arc<MarkSource>,
        clock: Arc<dyn Clock>,
        starting_cash: Decimal,
    ) -> Self {
        Self {
            store,
            marks,
            clock,
            starting_cash,
            session: Arc::new(AtomicU32::new(0)),
        }
    }

    /// The shared day and week figures.
    ///
    /// # Errors
    /// `Unavailable` on a store error, a session over [`RESTORE_READ_BOUND`], any replay or
    /// session-check fault, a held pool without a usable mark, or a non-positive base.
    pub async fn figures(&self) -> Result<SharedFigures, SourceError> {
        self.read_once()
            .await?
            .map_err(|_| SourceError::Unavailable)
    }

    /// One read: the figures, or `Err(booked)` (realised only) when a held pool has no mark.
    async fn read_once(&self) -> Result<Result<SharedFigures, WindowPnl>, SourceError> {
        // RG-Q1: prices first, then the ledger. A fill booked between the two reads is in the
        // ledger with its charge, and its pool either has a mark here or the figure is refused.
        // `today` is read first: across midnight the snapshot keeps only the new day's marks, so
        // an old-day mark is never used for the new day (missing mark: refused).
        let today = self.clock.now_ist().date_naive();
        let marks = self.marks.snapshot();
        let read = self.store.ledger_all_sessions(RESTORE_READ_BOUND).await;
        let Ok(AllSessions::Lines { active, lines }) = read else {
            return Err(SourceError::Unavailable);
        };
        let session = PaperSessionId::new(active).ok_or(SourceError::Unavailable)?;
        self.session.store(active, Ordering::Relaxed);
        let replay: Vec<_> = lines.iter().map(replay_line).collect();
        // A held pool with no usable mark is noted and given a stand-in price, so the replay
        // still yields every session's booked figures; its open loss is never used.
        let missing = Cell::new(false);
        let sessions = session_figures(&replay, today, session, |s| {
            let m = marks.get(s).copied();
            missing.set(missing.get() || m.is_none());
            m.or(Some(Decimal::ONE))
        })
        .map_err(|_| SourceError::Unavailable)?;
        let shared =
            shared_figures(&sessions, self.starting_cash).map_err(|_| SourceError::Unavailable)?;
        if !missing.get() {
            return Ok(Ok(shared));
        }
        // RISK-389-4, SEC-389-1: stand-in marks stay here; only realised, equity_base read.
        Ok(Err(WindowPnl {
            pnl: booked_sum(replay.iter().map(|l| l.session).collect(), &sessions)?,
            equity_base: shared.day.equity_base,
        }))
    }
}

/// Realised P&L over every replayed session; a missing or invalid one is `Unavailable` (TS-389-1).
fn booked_sum(ids: BTreeSet<u32>, sessions: &Sessions) -> Result<Decimal, SourceError> {
    ids.into_iter()
        .map(|id| PaperSessionId::new(id).and_then(|s| sessions.get(s)))
        .try_fold(Decimal::ZERO, |sum, f| sum.checked_add(f?.day.realised))
        .ok_or(SourceError::Unavailable)
}

/// The trip row keeps the figure as text: no trailing zeros ("-5000", AC-4).
fn day(w: WindowPnl) -> DayPnl {
    DayPnl {
        pnl: w.pnl.normalize(),
        equity_base: w.equity_base.normalize(),
    }
}

impl PnlSource for LedgerPnl {
    async fn day_pnl(&self) -> Result<DayPnl, SourceError> {
        Ok(day(self.figures().await?.day))
    }

    /// RISK-384-1: "no usable mark" is typed, from this one read; any other failure refuses.
    async fn read(&self) -> Result<PnlRead, SourceError> {
        Ok(match self.read_once().await? {
            Ok(f) => PnlRead::Figures(day(f.day)),
            Err(booked) => PnlRead::NoMark {
                booked: day(booked),
            },
        })
    }

    fn session(&self) -> Option<u32> {
        Some(self.session.load(Ordering::Relaxed)).filter(|s| *s > 0)
    }
}

/// Last good price per symbol from the executor's ticks (AC-28). A mark is usable only while
/// positive, dated today (IST), not after now and at most `max_quote_age_secs` old.
pub struct MarkSource {
    clock: Arc<dyn Clock>,
    max_age: chrono::Duration,
    last: Mutex<HashMap<String, (Decimal, DateTime<Tz>)>>,
}

impl std::fmt::Debug for MarkSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MarkSource").finish_non_exhaustive()
    }
}

impl MarkSource {
    /// `max_quote_age_secs` is `data.max_quote_age_secs` from `risk.toml`.
    #[must_use]
    pub fn new(clock: Arc<dyn Clock>, max_quote_age_secs: u32) -> Self {
        Self {
            clock,
            max_age: chrono::Duration::seconds(i64::from(max_quote_age_secs)),
            last: Mutex::new(HashMap::new()),
        }
    }

    /// Keeps a tick's price. A bad tick (price not positive, or stamped after now) is never
    /// kept, so the last good price serves until it ages out; an older tick never replaces a
    /// newer one.
    pub fn record(&self, tick: &Tick) {
        if tick.price <= Decimal::ZERO || tick.at > self.clock.now_ist() {
            return;
        }
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let newer = last.get(&tick.symbol).is_none_or(|(_, at)| *at <= tick.at);
        if newer {
            last.insert(tick.symbol.clone(), (tick.price, tick.at));
        }
    }

    /// The usable marks as of now: fresh, same IST day, not dated after now.
    #[must_use]
    pub fn snapshot(&self) -> HashMap<String, Decimal> {
        let now = self.clock.now_ist();
        let last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        last.iter()
            .filter(|(_, (_, at))| {
                *at <= now && at.date_naive() == now.date_naive() && now - *at <= self.max_age
            })
            .map(|(s, (p, _))| (s.clone(), *p))
            .collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use bazaar_core::testutil::FakeClock;
    use chrono::TimeZone;
    use chrono_tz::Asia::Kolkata;

    use super::*;

    mod booked;

    fn tick(price: i64, at: DateTime<Tz>) -> Tick {
        Tick {
            symbol: "INFY".into(),
            price: Decimal::from(price),
            volume: 1,
            at,
            lower_circuit: None,
            upper_circuit: None,
        }
    }

    #[test]
    fn older_tick_never_replaces_a_newer_mark() {
        let t0 = Kolkata.with_ymd_and_hms(2026, 11, 19, 11, 0, 0).unwrap();
        let clock = Arc::new(FakeClock::at(t0 + chrono::Duration::seconds(5)));
        let marks = MarkSource::new(clock, 30);
        marks.record(&tick(1_520, t0 + chrono::Duration::seconds(2)));
        marks.record(&tick(1_480, t0 + chrono::Duration::seconds(1)));
        assert_eq!(marks.snapshot().get("INFY"), Some(&Decimal::from(1_520)));
        marks.record(&tick(1_530, t0 + chrono::Duration::seconds(3)));
        assert_eq!(marks.snapshot().get("INFY"), Some(&Decimal::from(1_530)));
    }
}
