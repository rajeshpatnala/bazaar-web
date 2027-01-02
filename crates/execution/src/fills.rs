//! `FillHandler` (executor reports -> order state), the order-outcome types and ledger port the
//! pipeline's outcome command uses (F10 AC-32), and the `RecordingExecutor` test double.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use bazaar_core::ports::OrderRepo;
use chrono::DateTime;
use chrono_tz::Tz;
use rust_decimal::Decimal;

use crate::approval::Track;
use crate::executor::ExecError;
use crate::state::{ExecEvent, OrderState};
use crate::types::{IntentId, Product};

mod outcomes;
pub(crate) use outcomes::Outcomes;

/// Alarm: a fill beyond the booked quantity reached a sent order already terminal; never booked.
pub const ALARM_FILL_ON_TERMINAL_ROW: &str = "fill_on_terminal_row";
/// Alarm: new buys are blocked (the paper ledger refused a fill, or an outcome did not match its
/// order); only the owner's release lowers it.
pub const ALARM_LEDGER_REFUSED: &str = "ledger_refused";
/// Alarm: a refusal's `outcome_refused` audit row was not written (failed or passed `io`); the
/// answer is unchanged and the engine never clears it.
pub const ALARM_OUTCOME_AUDIT_UNSAVED: &str = "outcome_audit_unsaved";
/// Alarm: the durable block could not be read at open (or passed `io`); the block counts as up.
pub const ALARM_LEDGER_BLOCK_UNREADABLE: &str = "ledger_block_unreadable";
/// Alarm: a refusal's block event could not be written (or passed `io`); only this engine knows.
pub const ALARM_LEDGER_BLOCK_UNSAVED: &str = "ledger_block_unsaved";
/// Alarm: outcomes are held because their row write failed or timed out.
pub const ALARM_ORDER_ROW_PENDING: &str = "order_row_pending";
/// Alarm: an unflagged outcome names an id with no order row.
pub const ALARM_OUTCOME_NO_ORDER_ROW: &str = "outcome_no_order_row";
/// Alarm: an outcome reached a row in `unknown` (or an unreadable row); left for reconciliation.
pub const ALARM_OUTCOME_ON_UNKNOWN_ROW: &str = "outcome_on_unknown_row";
/// Alarm: an outcome reached an order not yet sent.
pub const ALARM_OUTCOME_ON_UNSENT_ROW: &str = "outcome_on_unsent_row";
/// Alarm: an outcome's symbol, side or product differs from its order row; refused.
pub const ALARM_OUTCOME_UNLIKE_ROW: &str = "outcome_unlike_row";
/// Alarm: a cumulative fill above the order quantity was refused.
pub const ALARM_OVERFILL_REFUSED: &str = "overfill_refused";
/// Alarm: an outcome flagged as a paper square-off names an id that has an order row.
pub const ALARM_SYNTHETIC_ID_HAS_ROW: &str = "synthetic_id_has_row";

/// What happened to a sent order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeKind {
    /// `cumulative_qty` is the order's running filled total, never an increment.
    Fill {
        cumulative_qty: u32,
    },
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
    /// Price of the increment this report books (the quantity above what is already booked);
    /// never an average over the order's earlier fills.
    pub price: Decimal,
    /// Typed marker set by paper's square-off; never inferred from the id.
    pub synthetic_square_off: bool,
    /// Paper session the order was sent under; its fill lines carry it, never the account's.
    pub send_epoch: u32,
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
    #[error("outcome for order {id} differs from its row (symbol, side or product); refused")]
    OutcomeUnlikeRow { id: u128 },
    #[error("fill beyond the booked quantity on a {state:?} order; refused")]
    FillOnTerminalRow { state: OrderState },
    #[error("square-off outcome id {id} has an order row; refused")]
    SyntheticIdHasRow { id: u128 },
    #[error("paper ledger refused the fill ({rule:?}); never retried")]
    LedgerRefused { rule: LedgerRefusal },
    #[error("owner release of the ledger block refused ({reason:?}); the block stays up")]
    ReleaseRefused { reason: ReleaseRefusal },
}

/// Why the owner's release of the ledger-refused block was refused (AC-82); the block stays up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseRefusal {
    /// A block raise is not saved yet: the owner cannot have seen it.
    BlockUnsaved,
    /// The stored block could not be read at start: what it holds is unknown.
    BlockUnreadable,
    /// A raise newer than the owner's view, no raise, or one already released.
    StaleView,
    /// The store refused this input field (`reason`, `actor` or `audit`).
    BadInput(&'static str),
    /// The store failed or did not answer within the io timeout, or the clock time has no
    /// nanosecond form (then the store is never called). After a timeout the store may still
    /// have committed the release: the block stays up in this process and is down after a restart.
    StoreFailed,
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
    /// Paper session (epoch) the order was sent under; a line for an older session is refused.
    pub epoch: u32,
}

/// Why the ledger did not book: retry later, or a refusal that no retry can fix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LedgerFault {
    /// The store could not be read or written; the line is held and retried.
    #[error("paper ledger unavailable")]
    Unavailable,
    /// The ledger refused the line; never retried (alarm, new entries blocked).
    #[error("paper ledger refused the line: {0:?}")]
    Refused(LedgerRefusal),
}

/// The rule that refused a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedgerRefusal {
    InsufficientFunds,
    /// A sell above the held quantity (paper books no shorts).
    NoPosition,
    InvalidFill,
    /// The charge source failed or gave a bad charge.
    Charges,
    NotOpened,
    Corrupt,
    ReplayBound,
    /// The line was sent under an earlier session than the current one.
    StaleEpoch,
    MixedSides,
}

impl LedgerRefusal {
    /// The fixed code stored in the durable block for this rule (never `Debug` text).
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::InsufficientFunds => "insufficient_funds",
            Self::NoPosition => "no_position",
            Self::InvalidFill => "invalid_fill",
            Self::Charges => "charges",
            Self::NotOpened => "not_opened",
            Self::Corrupt => "corrupt",
            Self::ReplayBound => "replay_bound",
            Self::StaleEpoch => "stale_epoch",
            Self::MixedSides => "mixed_sides",
        }
    }
}

/// Boxed future returned by [`FillLedger`].
pub type LedgerFut<'a, T> = Pin<Box<dyn Future<Output = Result<T, LedgerFault>> + Send + 'a>>;

/// Where a fill's trade and charge lines are booked (paper's account implements it).
pub trait FillLedger: Send + Sync {
    /// Quantity already booked for `ref_id` in the active session (one side; both is `MixedSides`).
    fn booked_qty(&self, ref_id: u128) -> LedgerFut<'_, u32>;
    /// Book one line with its charge in one write; the held check and the write share one lock.
    fn book(&self, line: FillLine) -> LedgerFut<'_, ()>;
}

/// Default ledger until one is wired: every call fails, so fills are held, never lost.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoLedger;

impl FillLedger for NoLedger {
    fn booked_qty(&self, _: u128) -> LedgerFut<'_, u32> {
        Box::pin(async { Err(LedgerFault::Unavailable) })
    }
    fn book(&self, _: FillLine) -> LedgerFut<'_, ()> {
        Box::pin(async { Err(LedgerFault::Unavailable) })
    }
}

/// Moves an order to `PartiallyFilled` or `Filled` from a cumulative filled quantity.
#[derive(Debug)]
pub struct FillHandler<O: OrderRepo> {
    orders: Arc<O>,
}

impl<O: OrderRepo> FillHandler<O> {
    pub const fn new(orders: Arc<O>) -> Self {
        Self { orders }
    }

    /// `filled` is the cumulative quantity of `qty`; zero changes nothing.
    ///
    /// # Errors
    /// `ExecError::Storage` when the transition or its write fails.
    pub async fn apply(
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
    // Signed 5a2r file, kept as signed; each lint it trips is named.
    #[expect(clippy::assert_is_empty, reason = "signed file: empty snapshots")]
    #[expect(clippy::unused_async_trait_impl, reason = "signed file: async fakes")]
    #[expect(clippy::format_collect, reason = "signed file: source scan")]
    #[expect(clippy::similar_names, reason = "signed file: rest and ret")]
    #[expect(clippy::doc_markdown, reason = "signed file: at_ns in docs")]
    #[rustfmt::skip]
    mod ledger_block;
    mod ledger_block_dev;
    mod ledger_block_mismatch;
    // Signed 5a3c file, kept as signed; each lint it trips is named.
    #[expect(clippy::doc_markdown, reason = "signed file: through_id in docs")]
    #[rustfmt::skip]
    mod ledger_block_release;
    mod ledger_block_unsaved;
    mod ledger_over;
    mod no_ledger;
    mod outcome_audit;
    // The signed file is kept as signed (its clean-up is TS-405-2, deferred); each lint it
    // trips is named, and an expect fails once the file no longer trips it.
    #[expect(clippy::unreadable_literal, reason = "signed file: paise prices")]
    #[expect(clippy::assert_is_empty, reason = "signed file: empty snapshots")]
    #[expect(clippy::unused_async_trait_impl, reason = "signed file: async fakes")]
    #[expect(clippy::struct_excessive_bools, reason = "signed file: fault switches")]
    #[expect(clippy::many_single_char_names, reason = "signed file: short names")]
    #[expect(clippy::doc_markdown, reason = "signed file: NoOp in docs")]
    #[rustfmt::skip]
    mod outcomes;

    use super::*;
    use crate::pipeline::fakes::MemOrders;
    use crate::state::OrderState;
    use crate::types::IntentId;
    use bazaar_core::ports::{AuditDraft, LedgerBlockRepo, OrderRecord, RepoError};

    /// Block store of the signed 5a2 tests: never raised, every write accepted.
    struct EmptyBlock;

    #[allow(clippy::unused_async_trait_impl)] // nothing to await
    impl LedgerBlockRepo for EmptyBlock {
        async fn get(&self) -> Result<bool, RepoError> {
            Ok(false)
        }
        async fn raise(&self, _: u128, _: &str, _: i64) -> Result<(), RepoError> {
            Ok(())
        }
    }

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
