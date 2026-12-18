//! The outcome engine (F10 AC-75): checks an outcome against its order row, books a fill's
//! increment in the paper ledger first and moves the row second, and holds what failed or timed
//! out in a bounded set that `retry` replays. Only the pipeline actor may own it (slice 5a3).

use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use bazaar_core::ports::OrderRepo;
use chrono::DateTime;
use chrono_tz::Tz;
use tokio::time::timeout;

use super::{
    ALARM_LEDGER_REFUSED, ALARM_ORDER_ROW_PENDING, ALARM_OUTCOME_NO_ORDER_ROW,
    ALARM_OUTCOME_ON_UNKNOWN_ROW, ALARM_OUTCOME_ON_UNSENT_ROW, ALARM_OVERFILL_REFUSED,
    ALARM_SYNTHETIC_ID_HAS_ROW, FillLedger, FillLine, LedgerFault, OrderOutcome, OutcomeError,
    OutcomeKind, OutcomeResult,
};
use crate::approval::Track;
use crate::state::{ExecEvent, OrderState};
use crate::types::OrderIntent;

type Answer = Result<OutcomeResult, OutcomeError>;

/// Outcome engine. Alarms other than `ALARM_ORDER_ROW_PENDING` stay up once raised: the engine
/// has no clear path (`ALARM_LEDGER_REFUSED` is cleared only by the owner's rule, slice 5a3).
pub(crate) struct Outcomes {
    ledger: Arc<dyn FillLedger>,
    /// Held-set bound, from `execution.pending_outcomes_max`.
    max: usize,
    /// Bound of every ledger and row call, from the pipeline's io timeout.
    io: Duration,
    /// Held outcomes in arrival order, each with its own `send_epoch`.
    held: VecDeque<OrderOutcome>,
    alarms: BTreeSet<&'static str>,
}

impl Outcomes {
    pub(crate) fn new(ledger: Arc<dyn FillLedger>, max: usize, io: Duration) -> Self {
        Self {
            ledger,
            max,
            io,
            held: VecDeque::new(),
            alarms: BTreeSet::new(),
        }
    }

    /// Alarm codes now up.
    pub(crate) fn alarm_codes(&self) -> Vec<&'static str> {
        let pending = (!self.held.is_empty()).then_some(ALARM_ORDER_ROW_PENDING);
        self.alarms.iter().copied().chain(pending).collect()
    }

    pub(crate) fn held_len(&self) -> usize {
        self.held.len()
    }

    /// Take one outcome. An outcome of an order with held entries queues behind them.
    pub(crate) async fn apply<O: OrderRepo>(
        &mut self,
        orders: &O,
        outcome: OrderOutcome,
        now: DateTime<Tz>,
    ) -> Answer {
        let room = self.held.len() < self.max;
        let behind = self.held.iter().any(|h| h.intent_id == outcome.intent_id);
        let answer = self.step(orders, &outcome, now, room, behind).await;
        if answer == Ok(OutcomeResult::Pending) {
            self.held.push_back(outcome);
        }
        answer
    }

    /// Replay held entries in arrival order; an entry leaves only once it is answered, and a
    /// stuck entry holds back only later entries of its own order.
    pub(crate) async fn retry<O: OrderRepo>(&mut self, orders: &O, now: DateTime<Tz>) {
        let mut i = 0;
        while let Some(outcome) = self.held.get(i).cloned() {
            let behind = self
                .held
                .iter()
                .take(i)
                .any(|h| h.intent_id == outcome.intent_id);
            let answer = self.step(orders, &outcome, now, true, behind).await;
            if answer == Ok(OutcomeResult::Pending) {
                i += 1;
            } else {
                self.held.remove(i);
            }
        }
    }

    /// Checks (all before the ledger), then `book`, then the row. `room`: a hold is possible;
    /// `behind`: earlier entries of this order are held.
    async fn step<O: OrderRepo>(
        &mut self,
        orders: &O,
        o: &OrderOutcome,
        now: DateTime<Tz>,
        room: bool,
        behind: bool,
    ) -> Answer {
        let id = o.intent_id;
        let Ok(Ok(row)) = timeout(self.io, orders.get(id.0)).await else {
            return self.hold(room);
        };
        let Some(row) = row else {
            if !o.synthetic_square_off {
                self.alarms.insert(ALARM_OUTCOME_NO_ORDER_ROW);
            }
            return Ok(OutcomeResult::NoOp);
        };
        if o.synthetic_square_off {
            return self.refuse(
                ALARM_SYNTHETIC_ID_HAS_ROW,
                OutcomeError::SyntheticIdHasRow { id: id.0 },
            );
        }
        let state = OrderState::from_label(&row.state);
        let qty = OrderIntent::from_payload(id, &row.payload, now).map(|i| i.qty);
        let (Some(state), Some(qty)) = (state, qty) else {
            return Ok(self.unknown());
        };
        match state {
            OrderState::Unknown => return Ok(self.unknown()),
            OrderState::Proposed | OrderState::PendingApproval | OrderState::Approved => {
                return self.refuse(ALARM_OUTCOME_ON_UNSENT_ROW, OutcomeError::NotSent { state });
            }
            s if s.is_terminal() => return Ok(OutcomeResult::NoOp),
            _ => {}
        }
        if matches!(o.kind, OutcomeKind::Fill { cumulative_qty } if cumulative_qty > qty) {
            return self.refuse(ALARM_OVERFILL_REFUSED, OutcomeError::Overfill);
        }
        if behind {
            return self.hold(room);
        }
        let event = match o.kind {
            OutcomeKind::Fill { cumulative_qty } => {
                let ledger = Arc::clone(&self.ledger);
                let booked = match self.bounded(ledger.booked_qty(id.0)).await {
                    Ok(q) if q > qty => {
                        return self.refuse(ALARM_OVERFILL_REFUSED, OutcomeError::Overfill);
                    }
                    Ok(q) => q,
                    Err(f) => return self.fault(f, room),
                };
                let books = cumulative_qty > booked;
                if books {
                    if !room {
                        return self.hold(false);
                    }
                    let line = FillLine {
                        ref_id: id.0,
                        symbol: o.symbol.clone(),
                        is_buy: o.is_buy,
                        qty: cumulative_qty - booked,
                        price: o.price,
                        product: o.product,
                        epoch: o.send_epoch,
                    };
                    if let Err(f) = self.bounded(ledger.book(line)).await {
                        return self.fault(f, true);
                    }
                }
                // The row follows everything booked: a zero increment still moves a row left behind.
                let filled = cumulative_qty.max(booked);
                if filled >= qty {
                    ExecEvent::Fill
                } else if books || (filled > 0 && state == OrderState::Sent) {
                    ExecEvent::PartialFill
                } else {
                    return Ok(OutcomeResult::NoOp);
                }
            }
            OutcomeKind::Reject if state == OrderState::Sent => ExecEvent::Reject,
            _ => ExecEvent::Cancel,
        };
        if !room {
            return self.hold(false);
        }
        let mut track = Track {
            id,
            version: row.version,
            state,
        };
        match timeout(self.io, track.advance(orders, event, now)).await {
            Ok(Ok(())) => Ok(OutcomeResult::Applied),
            _ => self.hold(true),
        }
    }

    /// A ledger call bounded by `io`; passing it counts as `Unavailable`.
    async fn bounded<T>(&self, call: super::LedgerFut<'_, T>) -> Result<T, LedgerFault> {
        timeout(self.io, call)
            .await
            .unwrap_or(Err(LedgerFault::Unavailable))
    }

    /// `Refused` is named and never held; anything else is held for retry.
    fn fault(&mut self, fault: LedgerFault, room: bool) -> Answer {
        match fault {
            LedgerFault::Refused(rule) => {
                self.refuse(ALARM_LEDGER_REFUSED, OutcomeError::LedgerRefused { rule })
            }
            LedgerFault::Unavailable => self.hold(room),
        }
    }

    fn hold(&self, room: bool) -> Answer {
        if room {
            Ok(OutcomeResult::Pending)
        } else {
            Err(OutcomeError::PendingFull { max: self.max })
        }
    }

    fn refuse(&mut self, alarm: &'static str, e: OutcomeError) -> Answer {
        self.alarms.insert(alarm);
        Err(e)
    }

    fn unknown(&mut self) -> OutcomeResult {
        self.alarms.insert(ALARM_OUTCOME_ON_UNKNOWN_ROW);
        OutcomeResult::NoOp
    }
}
