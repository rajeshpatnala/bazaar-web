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
    ALARM_FILL_ON_TERMINAL_ROW, ALARM_LEDGER_REFUSED, ALARM_ORDER_ROW_PENDING,
    ALARM_OUTCOME_NO_ORDER_ROW, ALARM_OUTCOME_ON_UNKNOWN_ROW, ALARM_OUTCOME_ON_UNSENT_ROW,
    ALARM_OUTCOME_UNLIKE_ROW, ALARM_OVERFILL_REFUSED, ALARM_SYNTHETIC_ID_HAS_ROW, FillLedger,
    FillLine, LedgerFault, OrderOutcome, OutcomeError, OutcomeKind, OutcomeResult,
};
use crate::approval::Track;
use crate::state::{ExecEvent, OrderState};
use crate::types::{IntentId, OrderIntent, Side};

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
    /// Orders with an outcome refused `PendingFull`, each with that outcome's kind: their other
    /// outcomes answer `PendingFull` until it is re-delivered and answered (bounded by `max`).
    marks: VecDeque<(IntentId, OutcomeKind)>,
    alarms: BTreeSet<&'static str>,
}

impl Outcomes {
    pub(crate) fn new(ledger: Arc<dyn FillLedger>, max: usize, io: Duration) -> Self {
        Self {
            ledger,
            max,
            io,
            held: VecDeque::new(),
            marks: VecDeque::new(),
            alarms: BTreeSet::new(),
        }
    }

    /// Alarm codes now up.
    pub(crate) fn alarm_codes(&self) -> Vec<&'static str> {
        let pending =
            (!self.held.is_empty() || !self.marks.is_empty()).then_some(ALARM_ORDER_ROW_PENDING);
        self.alarms.iter().copied().chain(pending).collect()
    }

    pub(crate) fn held_len(&self) -> usize {
        self.held.len()
    }

    /// Take one outcome. An outcome of an order with held entries queues behind them; one of a
    /// marked order answers `PendingFull` unless it is the refused outcome re-delivered.
    pub(crate) async fn apply<O: OrderRepo>(
        &mut self,
        orders: &O,
        outcome: OrderOutcome,
        now: DateTime<Tz>,
    ) -> Answer {
        let id = outcome.intent_id;
        let mark = self.marks.iter().position(|m| m.0 == id);
        if mark.is_some_and(|m| self.marks[m].1 != outcome.kind) {
            return Err(OutcomeError::PendingFull { max: self.max });
        }
        let room = self.held.len() < self.max
            && self.marks.iter().filter(|m| m.0 != id).count() < self.max;
        let behind = self.held.iter().any(|h| h.intent_id == id);
        let answer = self.step(orders, &outcome, now, room, behind).await;
        let full = answer == Err(OutcomeError::PendingFull { max: self.max });
        if let Some(m) = mark.filter(|_| !full) {
            self.marks.remove(m);
        } else if mark.is_none() && full && self.marks.len() < self.max {
            self.marks.push_back((id, outcome.kind));
        }
        if answer == Ok(OutcomeResult::Pending) {
            self.held.push_back(outcome);
        }
        answer
    }

    /// Replay held entries in arrival order; an entry leaves only once it is answered, and a
    /// stuck entry holds back only later entries of its own order.
    pub(crate) async fn retry<O: OrderRepo>(
        &mut self,
        orders: &O,
        now: DateTime<Tz>,
    ) -> Vec<(IntentId, Answer)> {
        let mut answered = Vec::new();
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
                answered.push((outcome.intent_id, answer));
            }
        }
        answered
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
        let intent = OrderIntent::from_payload(id, &row.payload, now);
        let (Some(state), Some(intent)) = (state, intent) else {
            return Ok(self.unknown());
        };
        let qty = intent.qty;
        match state {
            OrderState::Unknown => return Ok(self.unknown()),
            OrderState::Sent
            | OrderState::PartiallyFilled
            | OrderState::Filled
            | OrderState::Rejected
            | OrderState::Cancelled => {}
            // Never sent: proposed, pending_approval, approved, blocked, declined, expired.
            _ => return self.refuse(ALARM_OUTCOME_ON_UNSENT_ROW, OutcomeError::NotSent { state }),
        }
        if o.symbol != intent.symbol
            || o.is_buy != (intent.side == Side::Buy)
            || o.product != intent.product
        {
            return self.refuse(
                ALARM_OUTCOME_UNLIKE_ROW,
                OutcomeError::OutcomeUnlikeRow { id: id.0 },
            );
        }
        if state.is_terminal() {
            return self.on_terminal(o, state, room).await;
        }
        if matches!(o.kind, OutcomeKind::Fill { cumulative_qty } if cumulative_qty > qty) {
            return self.refuse(ALARM_OVERFILL_REFUSED, OutcomeError::Overfill);
        }
        if behind {
            return self.hold(room);
        }
        let event = match o.kind {
            OutcomeKind::Fill { cumulative_qty } => {
                match self.book_fill(o, intent, state, cumulative_qty, room).await {
                    Ok(event) => event,
                    Err(answer) => return answer,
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

    /// Books a fill's increment above what the ledger holds, in a line taken from the row's
    /// intent; the row's next event, or the answer when there is nothing to move.
    async fn book_fill(
        &mut self,
        o: &OrderOutcome,
        intent: OrderIntent,
        state: OrderState,
        cumulative_qty: u32,
        room: bool,
    ) -> Result<ExecEvent, Answer> {
        let ledger = Arc::clone(&self.ledger);
        let booked = match self.bounded(ledger.booked_qty(o.intent_id.0)).await {
            Ok(q) if q > intent.qty => {
                return Err(self.refuse(ALARM_OVERFILL_REFUSED, OutcomeError::Overfill));
            }
            Ok(q) => q,
            Err(f) => return Err(self.fault(f, room)),
        };
        let books = cumulative_qty > booked;
        if books {
            if !room {
                return Err(self.hold(false));
            }
            let line = FillLine {
                ref_id: o.intent_id.0,
                is_buy: intent.side == Side::Buy,
                symbol: intent.symbol,
                qty: cumulative_qty - booked,
                price: o.price,
                product: intent.product,
                epoch: o.send_epoch,
            };
            if let Err(f) = self.bounded(ledger.book(line)).await {
                return Err(self.fault(f, true));
            }
        }
        // The row follows everything booked: a zero increment still moves a row left behind.
        let filled = cumulative_qty.max(booked);
        if filled >= intent.qty {
            Ok(ExecEvent::Fill)
        } else if books || (filled > 0 && state == OrderState::Sent) {
            Ok(ExecEvent::PartialFill)
        } else {
            Err(Ok(OutcomeResult::NoOp))
        }
    }

    /// A sent order already terminal: a fill beyond what is booked is refused and never booked;
    /// anything else (a duplicate or a late cancel) is a no-op.
    async fn on_terminal(&mut self, o: &OrderOutcome, state: OrderState, room: bool) -> Answer {
        let OutcomeKind::Fill { cumulative_qty } = o.kind else {
            return Ok(OutcomeResult::NoOp);
        };
        let ledger = Arc::clone(&self.ledger);
        match self.bounded(ledger.booked_qty(o.intent_id.0)).await {
            Ok(booked) if cumulative_qty > booked => self.refuse(
                ALARM_FILL_ON_TERMINAL_ROW,
                OutcomeError::FillOnTerminalRow { state },
            ),
            Ok(_) => Ok(OutcomeResult::NoOp),
            Err(f) => self.fault(f, room),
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
