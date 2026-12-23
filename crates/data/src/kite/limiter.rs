//! Pacing for Kite calls: one slot every `1 / rate` seconds per bucket, a bounded number of
//! waiting callers, tokio time only (no wall clock). One [`Limiter`] is shared by every clone
//! of a client.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::time::Instant;

use super::KiteError;

/// Which budget a call draws on. The label is fixed text, safe to log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Bucket {
    Historical,
    Quote,
    Default,
}

impl Bucket {
    /// Historical candles and quotes each have their own budget and queue, so a quote never
    /// waits behind a bulk call; every other endpoint uses the default one.
    pub(super) fn for_path(path: &str) -> Self {
        if path.starts_with("/instruments/historical/") {
            Self::Historical
        } else if path == "/quote" || path.starts_with("/quote/") {
            Self::Quote
        } else {
            Self::Default
        }
    }

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Historical => "historical",
            Self::Quote => "quote",
            Self::Default => "default",
        }
    }
}

/// Added to every interval (which is rounded up), so no 1 s window holds more than `rate` starts.
const GUARD: Duration = Duration::from_millis(1);

#[derive(Debug)]
struct Lane {
    interval: Duration,
    /// The earliest time the next caller may send.
    next: Instant,
    waiting: usize,
}

#[derive(Debug)]
pub(super) struct Limiter {
    historical: Mutex<Lane>,
    quote: Mutex<Lane>,
    default: Mutex<Lane>,
    max_queued: usize,
}

/// Holds a waiting place; dropping it (a cancelled caller) frees the place and, when it was the
/// last slot reserved, gives the slot back so repeated cancels cannot push `next` ahead.
/// A slot in the middle of the queue stays used (a small gap in the pacing).
struct Place<'a> {
    lane: &'a Mutex<Lane>,
    slot: Instant,
    /// Set once the caller has waited out its slot (the slot is then spent, not given back).
    used: bool,
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let mut state = lock(self.lane);
        state.waiting -= 1;
        if !self.used && state.next == self.slot + state.interval {
            state.next = self.slot;
        }
    }
}

/// A poisoned lock only means another task panicked; the counters are still consistent.
fn lock(lane: &Mutex<Lane>) -> MutexGuard<'_, Lane> {
    lane.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl Limiter {
    /// Rates are calls per second and must be above zero (the loader checks).
    pub(super) fn new(
        historical_per_sec: u32,
        default_per_sec: u32,
        quote_per_sec: u32,
        max_queued: u32,
    ) -> Result<Arc<Self>, KiteError> {
        if [
            historical_per_sec,
            default_per_sec,
            quote_per_sec,
            max_queued,
        ]
        .contains(&0)
        {
            return Err(KiteError::Config("rates and queue size must be above zero"));
        }
        let now = Instant::now();
        let lane = |per_sec: u32| {
            Mutex::new(Lane {
                interval: Duration::from_nanos(1_000_000_000_u64.div_ceil(u64::from(per_sec)))
                    + GUARD,
                next: now,
                waiting: 0,
            })
        };
        Ok(Arc::new(Self {
            historical: lane(historical_per_sec),
            quote: lane(quote_per_sec),
            default: lane(default_per_sec),
            max_queued: usize::try_from(max_queued).unwrap_or(usize::MAX),
        }))
    }

    /// Wait for a slot. If `max_queued` callers already wait in this bucket, refuse at once
    /// with [`KiteError::Busy`]. Cancel-safe: a dropped caller frees its place and never sends.
    /// A cancelled caller gives its slot back when it was the last one reserved.
    pub(super) async fn acquire(&self, bucket: Bucket) -> Result<(), KiteError> {
        let lane = match bucket {
            Bucket::Historical => &self.historical,
            Bucket::Quote => &self.quote,
            Bucket::Default => &self.default,
        };
        let (slot, mut place) = {
            let mut state = lock(lane);
            let now = Instant::now();
            if state.next <= now {
                state.next = now + state.interval;
                return Ok(());
            }
            if state.waiting >= self.max_queued {
                return Err(KiteError::Busy);
            }
            let slot = state.next;
            state.next = slot + state.interval;
            state.waiting += 1;
            (
                slot,
                Place {
                    lane,
                    slot,
                    used: false,
                },
            )
        };
        tokio::time::sleep_until(slot).await;
        place.used = true;
        drop(place);
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    mod unit;
}
