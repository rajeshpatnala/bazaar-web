//! Order outcomes (fills, rejects, cancels, expiries) written by the pipeline actor: ledger line
//! first, order row second; a failed or timed-out write is held in a bounded set and retried
//! (F10 AC-32). Also `FillHandler` (send-ack fills) and the `RecordingExecutor` test double.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use bazaar_core::ports::OrderRepo;
use chrono::DateTime;
use chrono_tz::Tz;
use rust_decimal::Decimal;

use crate::approval::Track;
use crate::executor::ExecError;
use crate::state::{ExecEvent, OrderState};
use crate::types::{IntentId, OrderIntent, Product, Side};

/// Alarm: outcomes are held because their row write failed or timed out.
pub const ALARM_ORDER_ROW_PENDING: &str = "order_row_pending";
/// Alarm: an unflagged outcome names an id with no order row.
pub const ALARM_OUTCOME_NO_ORDER_ROW: &str = "outcome_no_order_row";
/// Alarm: an outcome reached a row in `unknown` (or an unreadable row); left for reconciliation.
pub const ALARM_OUTCOME_ON_UNKNOWN_ROW: &str = "outcome_on_unknown_row";
/// Alarm: an outcome reached an order not yet sent.
pub const ALARM_OUTCOME_ON_UNSENT_ROW: &str = "outcome_on_unsent_row";
/// Alarm: a cumulative fill above the order quantity was refused.
pub const ALARM_OVERFILL_REFUSED: &str = "overfill_refused";
/// Alarm: an outcome flagged as a paper square-off names an id that has an order row.
pub const ALARM_SYNTHETIC_ID_HAS_ROW: &str = "synthetic_id_has_row";

/// What happened to a sent order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeKind {
    /// `cumulative_qty` is the order's running filled total, never an increment.
    Fill { cumulative_qty: u32 },
    Reject,
    SquareOffCancel,
    Expiry,
}

/// One outcome report for an order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderOutcome {
    pub intent_id: IntentId,
    pub kind: OutcomeKind,
    pub symbol: String,
    pub is_buy: bool,
    pub product: Product,
    /// Fill price of this report (used for the increment's ledger line).
    pub price: Decimal,
    /// Typed marker set by paper's square-off; never inferred from the id.
    pub synthetic_square_off: bool,
}

/// How an outcome was taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeResult {
    Applied,
    /// Nothing to change (duplicate, late, terminal, unknown row or a square-off with no row).
    NoOp,
    /// Held for retry after a failed or timed-out write.
    Pending,
}

/// Why an outcome was refused; the text carries ids and counts only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OutcomeError {
    #[error("cumulative fill above the order quantity; refused")]
    Overfill,
    #[error("held outcome set is full ({max}); outcome refused")]
    PendingFull { max: usize },
    #[error("order not sent yet ({state:?}); outcome refused")]
    NotSent { state: OrderState },
    #[error("square-off outcome id {id} has an order row; refused")]
    SyntheticIdHasRow { id: u128 },
}

/// One trade line to book: this fill's own quantity, never the running total.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FillLine {
    pub ref_id: u128,
    pub symbol: String,
    pub is_buy: bool,
    pub qty: u32,
    pub price: Decimal,
    pub product: Product,
}

/// The ledger could not be read, refused the line, or failed to write it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("paper ledger unavailable or refused the line")]
pub struct LedgerFault;

/// Boxed future returned by [`FillLedger`].
pub type LedgerFut<'a, T> = Pin<Box<dyn Future<Output = Result<T, LedgerFault>> + Send + 'a>>;

/// Where a fill's trade and charge lines are booked (paper's account implements it).
pub trait FillLedger: Send + Sync {
    /// Quantity already booked for `ref_id` in the active session.
    fn booked_qty(&self, ref_id: u128) -> LedgerFut<'_, u32>;
    /// Book one line with its charge, in one write.
    fn book(&self, line: FillLine) -> LedgerFut<'_, ()>;
}

/// Default ledger until one is wired: every call fails, so fills are held, never lost.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoLedger;

impl FillLedger for NoLedger {
    fn booked_qty(&self, _: u128) -> LedgerFut<'_, u32> {
        Box::pin(async { Err(LedgerFault) })
    }
    fn book(&self, _: FillLine) -> LedgerFut<'_, ()> {
        Box::pin(async { Err(LedgerFault) })
    }
}

enum Step {
    Done(OutcomeResult),
    Hold,
}

/// The actor's outcome state: the held set (bounded) and the alarms raised so far.
pub(crate) struct Outcomes {
    ledger: Arc<dyn FillLedger>,
    max: usize,
    held: VecDeque<OrderOutcome>,
    alarms: BTreeMap<&'static str, String>,
}

impl Outcomes {
    pub(crate) fn new(ledger: Arc<dyn FillLedger>, max: usize) -> Self {
        Self {
            ledger,
            max,
            held: VecDeque::new(),
            alarms: BTreeMap::new(),
        }
    }

    pub(crate) fn set_ledger(&mut self, ledger: Arc<dyn FillLedger>) {
        self.ledger = ledger;
    }

    pub(crate) fn held(&self) -> usize {
        self.held.len()
    }

    /// (code, message) of every alarm up; the held-set alarm is up while the set is non-empty.
    pub(crate) fn alarms(&self) -> Vec<(String, String)> {
        let mut v: Vec<_> = self
            .alarms
            .iter()
            .map(|(c, m)| ((*c).to_owned(), m.clone()))
            .collect();
        if !self.held.is_empty() {
            let msg = format!("{} outcomes held for retry", self.held.len());
            v.push((ALARM_ORDER_ROW_PENDING.to_owned(), msg));
        }
        v
    }

    fn raise(&mut self, code: &'static str, id: u128, what: &str) {
        self.alarms.insert(code, format!("order {id}: {what}"));
    }

    fn hold(&self, room: bool) -> Result<Step, OutcomeError> {
        if room {
            Ok(Step::Hold)
        } else {
            Err(OutcomeError::PendingFull { max: self.max })
        }
    }

    /// Apply one outcome; an id that already has a held entry queues behind it.
    pub(crate) async fn apply<O: OrderRepo>(
        &mut self,
        orders: &O,
        o: OrderOutcome,
        now: DateTime<Tz>,
        io: Duration,
    ) -> Result<OutcomeResult, OutcomeError> {
        let room = self.held.len() < self.max;
        let queued = self.held.iter().any(|h| h.intent_id == o.intent_id);
        let step = if queued {
            self.hold(room)?
        } else {
            self.process(orders, &o, room, now, io).await?
        };
        match step {
            Step::Done(r) => Ok(r),
            Step::Hold => {
                self.held.push_back(o);
                Ok(OutcomeResult::Pending)
            }
        }
    }

    /// Retry the held set in order; a stuck id keeps its later entries but never blocks others.
    /// Returns how many entries were cleared.
    pub(crate) async fn retry<O: OrderRepo>(
        &mut self,
        orders: &O,
        now: DateTime<Tz>,
        io: Duration,
    ) -> usize {
        let (mut stuck, mut kept, mut cleared) = (BTreeSet::new(), VecDeque::new(), 0);
        for o in std::mem::take(&mut self.held) {
            if stuck.contains(&o.intent_id) {
                kept.push_back(o);
                continue;
            }
            match self.process(orders, &o, true, now, io).await {
                Ok(Step::Done(_)) => cleared += 1,
                Ok(Step::Hold) => {
                    stuck.insert(o.intent_id);
                    kept.push_back(o);
                }
                // Refused by its own rule on this pass; its alarm is up.
                Err(_) => {}
            }
        }
        self.held = kept;
        cleared
    }

    async fn process<O: OrderRepo>(
        &mut self,
        orders: &O,
        o: &OrderOutcome,
        room: bool,
        now: DateTime<Tz>,
        io: Duration,
    ) -> Result<Step, OutcomeError> {
        let id = o.intent_id.0;
        let Some(Ok(row)) = within(io, orders.get(id)).await else {
            return self.hold(room);
        };
        let Some(row) = row else {
            if !o.synthetic_square_off {
                self.raise(ALARM_OUTCOME_NO_ORDER_ROW, id, "outcome for an id with no order row");
            }
            return Ok(Step::Done(OutcomeResult::NoOp));
        };
        if o.synthetic_square_off {
            self.raise(ALARM_SYNTHETIC_ID_HAS_ROW, id, "square-off outcome id has an order row");
            return Err(OutcomeError::SyntheticIdHasRow { id });
        }
        let state = OrderState::from_label(&row.state);
        let intent = OrderIntent::from_payload(o.intent_id, &row.payload, now);
        let (Some(state), Some(intent)) = (state, intent) else {
            self.raise(ALARM_OUTCOME_ON_UNKNOWN_ROW, id, "order row unreadable; left as is");
            return Ok(Step::Done(OutcomeResult::NoOp));
        };
        match state {
            OrderState::Sent | OrderState::PartiallyFilled => {}
            OrderState::Unknown => {
                self.raise(ALARM_OUTCOME_ON_UNKNOWN_ROW, id, "row in unknown; left for reconciliation");
                return Ok(Step::Done(OutcomeResult::NoOp));
            }
            s if s.is_terminal() => return Ok(Step::Done(OutcomeResult::NoOp)),
            s => {
                self.raise(ALARM_OUTCOME_ON_UNSENT_ROW, id, "outcome for an order not sent yet");
                return Err(OutcomeError::NotSent { state: s });
            }
        }
        let event = match o.kind {
            OutcomeKind::Fill { cumulative_qty: c } => {
                match self.book_fill(o, &intent, state, c, room, io).await? {
                    Ok(ev) => ev,
                    Err(step) => return Ok(step),
                }
            }
            OutcomeKind::Reject if state == OrderState::Sent => ExecEvent::Reject,
            // Rejected is legal only from sent: a partly filled order is cancelled, fills kept.
            OutcomeKind::Reject | OutcomeKind::SquareOffCancel | OutcomeKind::Expiry => {
                ExecEvent::Cancel
            }
        };
        if !room {
            return self.hold(room);
        }
        let mut track = Track {
            id: o.intent_id,
            version: row.version,
            state,
        };
        match within(io, track.advance(orders, event, now)).await {
            Some(Ok(())) => Ok(Step::Done(OutcomeResult::Applied)),
            _ => Ok(Step::Hold),
        }
    }

    /// Book the increment over what the ledger already holds for this order, then name the row
    /// event; `Ok(Err(step))` ends here (a duplicate or late report is a no-op; a failed ledger
    /// read or write is held). The row move is owed when the ledger has the fill but the row not.
    async fn book_fill(
        &mut self,
        o: &OrderOutcome,
        intent: &OrderIntent,
        state: OrderState,
        cumulative: u32,
        room: bool,
        io: Duration,
    ) -> Result<Result<ExecEvent, Step>, OutcomeError> {
        let id = o.intent_id.0;
        if cumulative > intent.qty {
            self.raise(ALARM_OVERFILL_REFUSED, id, "cumulative fill above the order quantity");
            return Err(OutcomeError::Overfill);
        }
        let Some(Ok(booked)) = within(io, self.ledger.booked_qty(id)).await else {
            return self.hold(room).map(Err);
        };
        let (target, event) = if cumulative == intent.qty {
            (OrderState::Filled, ExecEvent::Fill)
        } else {
            (OrderState::PartiallyFilled, ExecEvent::PartialFill)
        };
        if cumulative == 0 || cumulative < booked || (cumulative == booked && state == target) {
            return Ok(Err(Step::Done(OutcomeResult::NoOp)));
        }
        if !room {
            return self.hold(room).map(Err);
        }
        let qty = cumulative - booked;
        if qty > 0 {
            let line = FillLine {
                ref_id: id,
                symbol: intent.symbol.clone(),
                is_buy: intent.side == Side::Buy,
                qty,
                price: o.price,
                product: intent.product,
            };
            if !matches!(within(io, self.ledger.book(line)).await, Some(Ok(()))) {
                return Ok(Err(Step::Hold));
            }
        }
        Ok(Ok(event))
    }
}

/// `None` when `f` did not finish within `io`.
async fn within<T>(io: Duration, f: impl Future<Output = T>) -> Option<T> {
    tokio::time::timeout(io, f).await.ok()
}

/// Moves an order to `PartiallyFilled` or `Filled` from a cumulative filled quantity (send ack).
#[derive(Debug)]
pub(crate) struct FillHandler<O: OrderRepo> {
    orders: Arc<O>,
}

impl<O: OrderRepo> FillHandler<O> {
    pub(crate) const fn new(orders: Arc<O>) -> Self {
        Self { orders }
    }

    /// `filled` is the cumulative quantity of `qty`; zero changes nothing.
    ///
    /// # Errors
    /// `ExecError::Storage` when the transition or its write fails.
    pub(crate) async fn apply(
        &self,
        track: &mut Track,
        qty: u32,
        filled: u32,
        now: DateTime<Tz>,
    ) -> Result<(), ExecError> {
        let event = if filled >= qty {
            ExecEvent::Fill
        } else if filled > 0 {
            ExecEvent::PartialFill
        } else {
            return Ok(());
        };
        track.advance(&*self.orders, event, now).await
    }
}

#[cfg(any(test, feature = "test-support"))]
pub use recording::RecordingExecutor;

/// Test double; compiled only for tests or the off-by-default `test-support` feature.
#[cfg(any(test, feature = "test-support"))]
mod recording {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    use std::sync::{Arc, Mutex};

    use crate::executor::{ApprovedOrder, ExecAck, ExecError, Executor};
    use crate::types::IntentId;

    /// Executor that places nothing real: records ids and fills in full. For tests of every layer.
    #[derive(Debug, Clone, Default)]
    pub struct RecordingExecutor {
        placed: Arc<Mutex<Vec<IntentId>>>,
        hang: Arc<AtomicBool>,
    }

    impl RecordingExecutor {
        /// Make `place` never return (timeout tests).
        pub fn set_hang(&self, on: bool) {
            self.hang.store(on, SeqCst);
        }

        /// Ids placed so far, in order.
        #[must_use]
        pub fn placed(&self) -> Vec<IntentId> {
            self.placed
                .lock()
                .map_or_else(|_| Vec::new(), |v| v.clone())
        }
    }

    #[allow(clippy::unused_async_trait_impl)] // nothing to await
    impl Executor for RecordingExecutor {
        async fn place(&self, order: &ApprovedOrder) -> Result<ExecAck, ExecError> {
            if self.hang.load(SeqCst) {
                std::future::pending::<()>().await;
            }
            self.placed
                .lock()
                .map_err(|_| ExecError::Storage)?
                .push(order.intent().id);
            Ok(ExecAck {
                intent_id: order.intent().id,
                external_id: "rec".into(),
                filled_qty: order.intent().qty,
                avg_price: None,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::fakes::MemOrders;
    use crate::state::OrderState;
    use crate::types::IntentId;
    use bazaar_core::ports::{AuditDraft, OrderRecord};

    async fn sent(o: &MemOrders) -> Track {
        let rec = OrderRecord {
            intent_id: 1,
            version: 0,
            state: "sent".into(),
            payload: String::new(),
        };
        let d = AuditDraft {
            ts_ist_rfc3339: String::new(),
            actor: String::new(),
            kind: String::new(),
            payload: String::new(),
        };
        o.insert(rec, d, crate::audit::chain_hash).await.unwrap();
        Track {
            id: IntentId(1),
            version: 0,
            state: OrderState::Sent,
        }
    }

    #[tokio::test]
    async fn partial_then_full_fill_and_zero_is_a_no_op() {
        let o = Arc::new(MemOrders::default());
        let mut t = sent(&o).await;
        let h = FillHandler::new(o.clone());
        let now = crate::pipeline::fakes::start();
        h.apply(&mut t, 10, 0, now).await.unwrap();
        assert_eq!(t.state, OrderState::Sent);
        h.apply(&mut t, 10, 4, now).await.unwrap();
        assert_eq!(t.state, OrderState::PartiallyFilled);
        h.apply(&mut t, 10, 10, now).await.unwrap();
        assert_eq!((t.state, t.version), (OrderState::Filled, 2));
        // Terminal: a further fill is an illegal transition, reported as storage.
        assert_eq!(h.apply(&mut t, 10, 10, now).await, Err(ExecError::Storage));
    }

    #[tokio::test]
    async fn stale_version_loses() {
        let o = Arc::new(MemOrders::default());
        let mut t = sent(&o).await;
        t.version = 5;
        let h = FillHandler::new(o);
        assert_eq!(
            h.apply(&mut t, 1, 1, crate::pipeline::fakes::start()).await,
            Err(ExecError::Storage)
        );
    }
}
