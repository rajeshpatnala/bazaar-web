//! Tracks square-offs that are still blocked, so the caller can alarm (RISK-119-6).
//!
//! A blocked MIS square-off leaves a position open. The watch is fed every [`TickOutcome`] and
//! [`ClockOutcome`] and says whether any square-off is still outstanding: an order stays blocked
//! until a fill that COMPLETES it is booked (a partial fill leaves the position open, so it does
//! not clear it). `ClockOutcome` carries no fills, so clock passes never clear a blocked order.

use std::collections::HashSet;

use bazaar_execution::types::IntentId;

use crate::executor::{ClockOutcome, TickOutcome};

/// Outstanding blocked square-offs.
#[derive(Debug, Default)]
pub struct SquareOffWatch {
    blocked: HashSet<IntentId>,
    /// Clock alarm from the last clock call: a symbol that could not be queued, or an MIS
    /// position carried over from an earlier IST date.
    clock_alarm: bool,
}

impl SquareOffWatch {
    /// Apply one tick's outcome.
    pub fn on_tick(&mut self, out: &TickOutcome) {
        for f in out.fills.iter().filter(|f| f.complete) {
            self.blocked.remove(&f.id);
        }
        for (id, _) in &out.blocked_square_offs {
            self.blocked.insert(*id);
        }
    }

    /// Apply one clock call's outcome (the run is repeated until nothing fails).
    pub fn on_clock(&mut self, out: &ClockOutcome) {
        // RISK-305-4: a replaced square-off is gone from the book; its replacement is tracked
        // when it blocks, a symbol that could not be queued again raises the clock alarm.
        for id in &out.square_off.replaced {
            self.blocked.remove(id);
        }
        self.clock_alarm = !out.square_off.failed.is_empty() || out.square_off.overdue;
    }

    /// Number of square-offs still outstanding: blocked orders plus a clock alarm: a symbol that
    /// could not be queued, or an MIS position carried over from an earlier IST date.
    #[must_use]
    pub fn outstanding(&self) -> usize {
        self.blocked.len() + usize::from(self.clock_alarm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bazaar_execution::executor::ExecError;

    /// AC-54: an overdue carried MIS position keeps the alarm up until a run says it is flat.
    #[test]
    fn overdue_keeps_square_off_watch_outstanding() {
        let mut w = SquareOffWatch::default();
        let mut out = ClockOutcome::default();
        out.square_off.overdue = true;
        w.on_clock(&out);
        assert_eq!(w.outstanding(), 1);
        w.on_clock(&ClockOutcome::default());
        assert_eq!(w.outstanding(), 0);
    }

    /// RISK-305-4 / SEC-305-1 (`cancelled_blocked_squareoff_leaves_the_watch`) / CR-305-2: a
    /// blocked square-off that the clock replaces leaves the watch; its replacement is tracked in
    /// its own right and clears on its complete fill.
    #[test]
    fn cancelled_blocked_square_off_clears_its_watch_entry() {
        let mut w = SquareOffWatch::default();
        let blocked = |id| TickOutcome {
            blocked_square_offs: vec![(IntentId(id), ExecError::Storage)],
            ..TickOutcome::default()
        };
        w.on_tick(&blocked(1));
        let mut out = ClockOutcome::default();
        out.square_off.replaced = vec![IntentId(1)];
        out.square_off.queued = vec![(IntentId(2), "ABC".into(), 4)];
        w.on_clock(&out);
        assert_eq!(w.outstanding(), 0, "X replaced, Y not blocked yet");
        w.on_tick(&blocked(2));
        assert_eq!(w.outstanding(), 1, "Y blocked");
        let fill = crate::fill::SimFill {
            id: IntentId(2),
            symbol: "ABC".into(),
            side: bazaar_execution::types::Side::Sell,
            qty: 4,
            price: rust_decimal::Decimal::ONE_HUNDRED,
            product: bazaar_execution::types::Product::Mis,
            at: chrono::TimeZone::with_ymd_and_hms(
                &chrono_tz::Asia::Kolkata,
                2026,
                1,
                5,
                13,
                31,
                0,
            )
            .unwrap(),
            complete: true,
            reason: crate::fill::FillReason::SquareOff,
        };
        w.on_tick(&TickOutcome {
            fills: vec![fill],
            ..TickOutcome::default()
        });
        assert_eq!(w.outstanding(), 0, "Y filled: nothing outstanding");
    }
}
