//! `PaperExecutor`: the paper `Executor`. `place` validates like a broker (lot, tick, freeze,
//! position, funds) and puts the order in the working book; it never fills. Fills come only from
//! `on_tick` / `on_clock`, driven by the same ticks the UI sees, and are booked in the paper
//! ledger with charges. A refused order leaves the ledger untouched.
//!
//! Limits (recorded in the F10 record): MIS and NRML use full cash (no margin, no leverage) and
//! intraday short selling is refused (`InvalidInput`), because no margin source exists yet; the
//! funds check at `place` is an estimate (reference = limit price or last tick) and the real
//! check repeats at every fill, where a failure drops the order. AMO is not modelled: outside
//! the normal session nothing fills, and a DAY order expires on the next IST date.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use bazaar_core::calendar::MarketCalendar;
use bazaar_core::clock::Clock;
use bazaar_core::ports::{AuditDraft, AuditRepo, PaperLedgerRepo};
use bazaar_execution::audit::chain_hash;
use bazaar_execution::executor::{ApprovedOrder, ExecAck, ExecError, Executor};
use bazaar_execution::types::{IntentId, OrderIntent, OrderKind, Product, Side};
use chrono::{DateTime, NaiveDate};
use chrono_tz::Tz;
use rust_decimal::Decimal;

use crate::account::{AccountError, ChargeSource, FillBooking, PaperAccount};
use crate::cost_pool::PoolError;
use crate::cost_pool::replay::LineFault;
use crate::fill::{
    FillMode, FillReason, FillSimulator, InstrumentSpec, SimConfig, SimFill, Tick, WorkingBook,
    WorkingOrder,
};
use crate::line_cap::{
    MAX_WORKING_ORDERS, ReadReserve, SESSION_BUY_CAP, SESSION_EXIT_CAP, sell_fits_read_bound,
};
use crate::restore::Restored;
use crate::squareoff::{SquareOff, SquareOffRun, ValidatedSquareOffTime};

/// Refusal reason of a restore seed after startup (RISK-312-3).
pub const SEED_AFTER_START: &str = "restore seed after startup";

/// Instrument master lookup (lot, tick, freeze, segment).
pub trait SpecSource: Send + Sync {
    fn spec(&self, symbol: &str) -> Option<InstrumentSpec>;

    /// The spec as it stands on `today` (IST). No default: every source says how a date it did
    /// not check affects freshness, so none can serve a stale spec as fresh (RISK-320-3/4).
    fn spec_on(&self, symbol: &str, today: NaiveDate) -> Option<InstrumentSpec>;
}

/// What one tick did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TickOutcome {
    pub fills: Vec<SimFill>,
    /// User orders dropped because the account refused (reason attached).
    pub rejected: Vec<(IntentId, ExecError)>,
    /// Square-off fills that could not be booked (audit write failed, or the ledger or charge
    /// source refused). Fail closed: the order stays working and retries on the next tick, so a
    /// position stays open until this clears. The caller must alarm on any entry here; each one
    /// is also logged at error level on every tick.
    pub blocked_square_offs: Vec<(IntentId, ExecError)>,
}

/// What one clock call did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClockOutcome {
    pub square_off: SquareOffRun,
    pub expired: Vec<IntentId>,
    /// Cancelled or expired orders whose audit row could not be written.
    pub audit_failed: Vec<IntentId>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The read-bound reserve of the book (AC-67): a queued square-off counts once, as working.
fn read_reserve(book: &WorkingBook) -> ReadReserve {
    let mis = |o: &&WorkingOrder| o.product == Product::Mis;
    let queued = |s: &str| {
        book.orders
            .iter()
            .filter(mis)
            .any(|o| o.square_off && o.symbol == s)
    };
    ReadReserve {
        working: book.orders.len(),
        unqueued_mis_pools: (book.open_positions(Product::Mis).iter())
            .filter(|(s, _)| !queued(s))
            .count(),
        // CR-394-1: kept on purpose. A short MIS pool squares off with a buy, and that order is
        // already counted once in `working`; this term is for buys that may open a new pool.
        working_mis_buys: (book.orders.iter().filter(mis))
            .filter(|o| o.side == Side::Buy && !o.square_off)
            .count(),
    }
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// The paper executor.
pub struct PaperExecutor<R, C, A, S> {
    account: Arc<PaperAccount<R, C>>,
    audit: A,
    specs: S,
    clock: Arc<dyn Clock>,
    cal: Arc<MarketCalendar>,
    sim: Mutex<FillSimulator>,
    book: Mutex<WorkingBook>,
    square: Mutex<SquareOff>,
    /// Orders whose failure was already audited (one row per failure, not one per retry).
    failed_audited: Mutex<HashSet<IntentId>>,
    /// Serialises tick and clock handling so fills book in order.
    driver: tokio::sync::Mutex<()>,
}

impl<R, C, A, S> std::fmt::Debug for PaperExecutor<R, C, A, S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PaperExecutor").finish_non_exhaustive()
    }
}

impl<R: PaperLedgerRepo, C: ChargeSource, A: AuditRepo, S: SpecSource> PaperExecutor<R, C, A, S> {
    pub fn new(
        account: Arc<PaperAccount<R, C>>,
        audit: A,
        specs: S,
        clock: Arc<dyn Clock>,
        cal: Arc<MarketCalendar>,
        cfg: SimConfig,
        square_off_at: ValidatedSquareOffTime,
    ) -> Self {
        Self {
            account,
            audit,
            specs,
            clock,
            cal,
            sim: Mutex::new(FillSimulator::new(cfg)),
            book: Mutex::new(WorkingBook::default()),
            square: Mutex::new(SquareOff::new(square_off_at)),
            failed_audited: Mutex::new(HashSet::new()),
            driver: tokio::sync::Mutex::new(()),
        }
    }

    /// Net position for a symbol and product label, as the simulated broker holds it.
    #[must_use]
    pub fn position(&self, symbol: &str, product: Product) -> i64 {
        lock(&self.book).position(symbol, product)
    }

    /// True when any non-flat position is held (any product); used to refuse a P&L figure that
    /// would need a mark price.
    #[must_use]
    pub fn has_open_positions(&self) -> bool {
        let b = lock(&self.book);
        [Product::Mis, Product::Cnc, Product::Nrml]
            .into_iter()
            .any(|p| !b.open_positions(p).is_empty())
    }

    /// Startup only, before the pipeline runs (AC-11, AC-57): the book's positions become the
    /// restored ones (replaced, never added to) and each MIS symbol held since an earlier IST
    /// day is carried, so it is due at once and alarms until flat. A held symbol without a spec
    /// is kept; returns how many such symbols there are (the driver alarms on
    /// [`Self::held_without_spec`], AC-55).
    ///
    /// # Errors
    /// `InvalidInput(SEED_AFTER_START)`, nothing changed, once the book holds a position or a
    /// working order or the square-off has seen a clock call (RISK-312-3).
    pub fn seed_positions(&self, restored: &Restored) -> Result<usize, ExecError> {
        let today = self.clock.now_ist().date_naive();
        let mut book = lock(&self.book);
        let mut square = lock(&self.square);
        let open = [Product::Mis, Product::Cnc, Product::Nrml]
            .into_iter()
            .any(|p| !book.open_positions(p).is_empty());
        if open || !book.orders.is_empty() || square.started() {
            return Err(ExecError::InvalidInput(SEED_AFTER_START));
        }
        book.set_positions(restored.held());
        // Counted per symbol (AC-64), not per (symbol, product) holding.
        let symbols: std::collections::BTreeSet<&String> =
            restored.held().iter().map(|(s, _, _)| s).collect();
        let mut missing = 0;
        for symbol in symbols {
            if let Some(spec) = self.specs.spec_on(symbol, today) {
                book.specs.insert(symbol.clone(), spec);
            } else {
                missing += 1;
            }
        }
        square.seed_mis_since(restored.mis_since(), today, &book);
        Ok(missing)
    }

    /// Number of orders still working.
    #[must_use]
    pub fn working_count(&self) -> usize {
        lock(&self.book).orders.len()
    }

    /// Lines of the active session (P17), `None` when unreadable; the driver alarms on it.
    pub async fn session_lines(&self) -> Option<usize> {
        self.account.session_lines().await
    }

    /// Whether a sell would be refused now for read-bound room (AC-67): the accept guard's rule
    /// at the same count and book, under the same `driver` lock. An unreadable count is not short
    /// (sells pass then). The driver's `session_read_bound` alarm reads this.
    pub async fn sell_room_short(&self) -> bool {
        let _d = self.driver.lock().await;
        let lines = self.account.session_lines().await;
        lines.is_some_and(|n| !sell_fits_read_bound(n, read_reserve(&lock(&self.book))))
    }

    /// Held (non-flat, any product) symbols the spec source has no spec for today, so no exit
    /// can be accepted, counted per symbol (AC-55). A spec that loads later clears it.
    #[must_use]
    pub fn held_without_spec(&self) -> usize {
        let today = self.clock.now_ist().date_naive();
        let held: std::collections::BTreeSet<String> = {
            let b = lock(&self.book);
            [Product::Mis, Product::Cnc, Product::Nrml]
                .into_iter()
                .flat_map(|p| b.open_positions(p))
                .map(|(s, _)| s)
                .collect()
        };
        held.iter()
            .filter(|s| self.specs.spec_on(s, today).is_none())
            .count()
    }

    /// Validate and accept one order into the working book (no fill). Crate-private on purpose:
    /// the only public entry is `Executor::place(&ApprovedOrder)`, so nothing outside this crate
    /// can put an order on the paper book without the gate and the approval.
    ///
    /// # Errors
    /// `InvalidInput` (lot, tick, freeze, quantity, position, unknown instrument, stale
    /// instrument master for anything but a `reduce_only` sell, duplicate),
    /// `MarginUnavailable` (no reference price or no charge estimate), `InsufficientFunds`,
    /// `Storage`.
    pub(crate) async fn accept(&self, i: &OrderIntent) -> Result<ExecAck, ExecError> {
        // One driver at a time: validate, funds check and push are atomic against other `place`
        // calls and against ticks, so two orders cannot both pass the position or reserve check.
        let _d = self.driver.lock().await;
        let spec = self
            .specs
            .spec_on(&i.symbol, self.clock.now_ist().date_naive())
            .ok_or(ExecError::InvalidInput("unknown instrument"))?;
        // AC-97, AC-119: a stale or exit-only spec serves only an exit. Paper is long-only cash, so that is a
        // `reduce_only` SELL (the flag alone is no proof); `validate` still caps it at held less
        // working sells and re-checks lot and tick from the stored spec.
        if let Some(rule) = spec.freshness.entry_refusal()
            && !(i.reduce_only && i.side == Side::Sell)
        {
            return Err(ExecError::InvalidInput(rule));
        }
        let reference = self.validate(i, &spec)?;
        // AC-51 (P17): an unreadable count refuses a buy, never a sell; past the exit cap a sell
        // must close its whole (symbol, product) pool, alone or with that pool's working sells.
        // The driver lock held here serialises accepts, and lines are written only by fills
        // under the same lock, so the count cannot move before the push below (CR-373-3,
        // SEC-373-1). Only fills of orders already working pass a cap (`line_cap` bounds them).
        match (i.side, self.account.session_lines().await) {
            (Side::Buy, None) => return Err(ExecError::SessionLineCountUnavailable),
            (Side::Buy, Some(n)) if n >= SESSION_BUY_CAP => return Err(ExecError::SessionLineCap),
            // RISK-373-6/8: a freeze or lot cut can need more slices than the proof allows, so a
            // sell needs room for itself, every working order and every MIS square-off (AC-67).
            (Side::Sell, Some(n)) if !sell_fits_read_bound(n, read_reserve(&lock(&self.book))) => {
                return Err(ExecError::SessionReadBound);
            }
            (Side::Sell, Some(n)) if n > SESSION_EXIT_CAP => {
                let book = lock(&self.book);
                let held = book.position(&i.symbol, i.product).max(0).unsigned_abs();
                let free = held.saturating_sub(book.working_sell_qty(&i.symbol, i.product));
                // RISK-373-1: a pool above the freeze quantity closes in freeze-sized slices
                // (rounded down to a lot), each filled whole: at most held / freeze sells.
                let step = spec
                    .freeze_qty
                    .map_or(free, |f| free.min(u64::from(f - f % spec.lot_size.max(1))));
                if u64::from(i.qty) != step {
                    return Err(ExecError::SessionLineCapPartialExit);
                }
            }
            _ => {}
        }
        if i.side == Side::Buy {
            let b = FillBooking {
                ref_id: i.id.0,
                symbol: i.symbol.clone(),
                is_buy: true,
                qty: i.qty,
                price: reference,
                product: i.product.as_str().to_owned(),
                held_qty: 0,
            };
            self.account.check_funds(&b).await.map_err(map_account)?;
            // Funds already promised to other working buys are not available (a broker blocks
            // them at placement); released automatically when those orders fill or end.
            let reserved = self.reserved_for_working_buys();
            let need = reserved.checked_add(
                reference
                    .checked_mul(Decimal::from(i.qty))
                    .ok_or(ExecError::MarginUnavailable)?,
            );
            let cash = self.account.balances().await.map_err(map_account)?.cash;
            if need.is_none_or(|n| n > cash) {
                return Err(ExecError::InsufficientFunds);
            }
        }
        let now = self.clock.now_ist();
        let mut book = lock(&self.book);
        if book.orders.iter().any(|o| o.id == i.id) {
            return Err(ExecError::InvalidInput("duplicate order"));
        }
        // Square-offs are pushed by `on_clock`, never through here, so they are exempt.
        if book.orders.len() >= MAX_WORKING_ORDERS {
            return Err(ExecError::WorkingOrderLimit);
        }
        book.specs.insert(i.symbol.clone(), spec.clone());
        book.orders.push(WorkingOrder {
            id: i.id,
            symbol: i.symbol.clone(),
            side: i.side,
            qty: i.qty,
            filled: 0,
            kind: i.kind,
            product: i.product,
            spec,
            accepted_at: now,
            stale_flagged: false,
            square_off: false,
            flats: 0,
        });
        Ok(ExecAck {
            intent_id: i.id,
            external_id: format!("paper-{}", i.id),
            filled_qty: 0,
            avg_price: None,
        })
    }

    /// Notional of the unfilled part of every working buy (limit price, else the last tick).
    fn reserved_for_working_buys(&self) -> Decimal {
        let book = lock(&self.book);
        book.orders
            .iter()
            .filter(|o| o.side == Side::Buy)
            .filter_map(|o| {
                let px = match o.kind {
                    OrderKind::Limit(p) => p,
                    // A working market buy always has a last price (its spec and a reference
                    // price were required at accept), so this skip is unreachable in practice.
                    OrderKind::Market => *book.last_price.get(&o.symbol)?,
                };
                px.checked_mul(Decimal::from(o.qty - o.filled))
            })
            .fold(Decimal::ZERO, |a, n| {
                a.checked_add(n).unwrap_or(Decimal::MAX)
            })
    }

    /// Broker-style rejects; returns the reference price for the funds estimate.
    fn validate(&self, i: &OrderIntent, spec: &InstrumentSpec) -> Result<Decimal, ExecError> {
        if i.qty == 0 || spec.lot_size == 0 || !i.qty.is_multiple_of(spec.lot_size) {
            return Err(ExecError::InvalidInput("lot size"));
        }
        if spec.freeze_qty.is_some_and(|f| i.qty > f) {
            return Err(ExecError::InvalidInput("freeze quantity"));
        }
        let book = lock(&self.book);
        let reference = match i.kind {
            OrderKind::Limit(p) => {
                if p <= Decimal::ZERO
                    || spec.tick_size <= Decimal::ZERO
                    || p % spec.tick_size != Decimal::ZERO
                {
                    return Err(ExecError::InvalidInput("tick size"));
                }
                p
            }
            OrderKind::Market => book
                .last_price
                .get(&i.symbol)
                .copied()
                .ok_or(ExecError::MarginUnavailable)?,
        };
        if i.side == Side::Sell {
            let held = book.position(&i.symbol, i.product).max(0).unsigned_abs();
            if u64::from(i.qty) + book.working_sell_qty(&i.symbol, i.product) > held {
                return Err(ExecError::InvalidInput("no position to sell"));
            }
        }
        Ok(reference)
    }

    /// Feed one tick; books the fills it produces. Whether the session is open is decided here
    /// from the calendar (a calendar error is closed), never by the caller.
    pub async fn on_tick(&self, tick: &Tick) -> TickOutcome {
        let _d = self.driver.lock().await;
        let now = self.clock.now_ist();
        // AC-26: at the buy cap, or with the count unreadable, an order fills whole or waits.
        let mode = match self.account.session_lines().await {
            Some(n) if n < SESSION_BUY_CAP => FillMode::Participation,
            _ => FillMode::WholeRemainder,
        };
        let fills = {
            let mut book = lock(&self.book);
            lock(&self.sim).on_tick_with(tick, now, &self.cal, &mut book, mode)
        };
        let mut out = TickOutcome::default();
        for f in fills {
            let square_off = f.reason == FillReason::SquareOff;
            match self.book_fill(&f, now).await {
                Ok(()) => out.fills.push(f),
                Err(e) if square_off => {
                    tracing::error!(
                        id = %f.id, symbol = %f.symbol, error = ?e,
                        "MIS square-off blocked; position stays open and the fill retries"
                    );
                    out.blocked_square_offs.push((f.id, e));
                }
                Err(e) => out.rejected.push((f.id, e)),
            }
        }
        out
    }

    /// Feed the clock: DAY expiry and MIS square-off. Cancelled and expired orders are audited
    /// (after the book change: they move no money); square-off fills are audited write-ahead.
    pub async fn on_clock(&self) -> ClockOutcome {
        let _d = self.driver.lock().await;
        let now = self.clock.now_ist();
        let (expired, square_off) = {
            let mut book = lock(&self.book);
            let expired = lock(&self.sim).on_clock(now, &mut book);
            (expired, lock(&self.square).on_clock(now, &mut book))
        };
        for s in &square_off.failed {
            tracing::error!(symbol = %s, "MIS square-off could not be queued; retrying on the next clock call");
        }
        let mut audit_failed = Vec::new();
        let events = square_off
            .cancelled
            .iter()
            .map(|id| (*id, "paper_order_cancelled", "mis_square_off"))
            .chain(
                (square_off.replaced.iter())
                    .map(|id| (*id, "paper_order_cancelled", "square_off_replaced")),
            )
            .chain(
                expired
                    .iter()
                    .map(|id| (*id, "paper_order_expired", "day_validity")),
            );
        for (id, kind, reason) in events {
            let payload = format!("{{\"id\":\"{id}\",\"reason\":\"{reason}\"}}");
            if self.audit_event(kind, payload, now).await.is_err() {
                tracing::error!(id = %id, kind, "audit write failed for a paper order change");
                audit_failed.push(id);
            }
        }
        ClockOutcome {
            square_off,
            expired,
            audit_failed,
        }
    }

    async fn audit_event(
        &self,
        kind: &str,
        payload: String,
        now: DateTime<Tz>,
    ) -> Result<(), ExecError> {
        let draft = AuditDraft {
            ts_ist_rfc3339: now.to_rfc3339(),
            actor: "paper-broker".to_owned(),
            kind: kind.to_owned(),
            payload,
        };
        self.audit
            .append(draft, chain_hash)
            .await
            .map(|_| ())
            .map_err(|_| ExecError::Storage)
    }

    /// Undo the simulator's fill count so the order keeps working and retries.
    fn undo_fill(&self, f: &SimFill) {
        if let Some(o) = lock(&self.book).orders.iter_mut().find(|o| o.id == f.id) {
            o.filled = o.filled.saturating_sub(f.qty);
        }
    }

    /// Audit (square-off only, write-ahead), then ledger, then position. A square-off is never
    /// dropped: on any failure the fill is undone and retried. A user order the account refuses
    /// is dropped. The first failure per order is audited (`auto_square_off_failed` /
    /// `paper_order_dropped`). Ordinary fills are audited by the pipeline, not here.
    async fn book_fill(&self, f: &SimFill, now: DateTime<Tz>) -> Result<(), ExecError> {
        let square_off = f.reason == FillReason::SquareOff;
        if square_off {
            let payload = format!(
                "{{\"id\":\"{}\",\"price\":\"{}\",\"qty\":{},\"side\":\"{}\",\"symbol\":\"{}\"}}",
                f.id,
                f.price,
                f.qty,
                if f.side == Side::Buy { "buy" } else { "sell" },
                esc(&f.symbol)
            );
            if let Err(e) = self.audit_event("auto_square_off", payload, now).await {
                self.undo_fill(f);
                return Err(e);
            }
        }
        let held = lock(&self.book).position(&f.symbol, f.product).max(0);
        let booking = FillBooking {
            ref_id: f.id.0,
            symbol: f.symbol.clone(),
            is_buy: f.side == Side::Buy,
            qty: f.qty,
            price: f.price,
            product: f.product.as_str().to_owned(),
            held_qty: u32::try_from(held).unwrap_or(u32::MAX),
        };
        match self.account.apply_fill(&booking).await {
            Ok(_) => {
                lock(&self.failed_audited).remove(&f.id);
                lock(&self.book).record(f);
                Ok(())
            }
            Err(e) => {
                if square_off {
                    self.undo_fill(f);
                } else {
                    lock(&self.book).drop_order(f.id);
                }
                let first = lock(&self.failed_audited).insert(f.id);
                if first {
                    let kind = if square_off {
                        "auto_square_off_failed"
                    } else {
                        "paper_order_dropped"
                    };
                    // Which replay bound fired, as fixed text only (RISK-286-1).
                    let fault = match e {
                        AccountError::ReplayBound(lf) => {
                            format!("\"fault\":\"{}\",", fault_str(lf))
                        }
                        _ => String::new(),
                    };
                    let payload = format!(
                        "{{{fault}\"id\":\"{}\",\"reason\":\"{}\",\"symbol\":\"{}\"}}",
                        f.id,
                        reason_str(e),
                        esc(&f.symbol)
                    );
                    if self.audit_event(kind, payload, now).await.is_err() {
                        lock(&self.failed_audited).remove(&f.id);
                    }
                }
                Err(map_account(e))
            }
        }
    }
}

/// Stable audit reason per account error (never the wrapped repo error text).
const fn reason_str(e: AccountError) -> &'static str {
    match e {
        AccountError::InsufficientFunds => "insufficient_funds",
        AccountError::NoPosition => "no_position",
        AccountError::InvalidFill => "invalid_fill",
        AccountError::ChargesUnavailable => "charges_unavailable",
        AccountError::BadCharge => "bad_charge",
        AccountError::NotOpened => "not_opened",
        AccountError::Ledger(_) => "ledger_error",
        AccountError::ReplayBound(_) => "replay_bound",
        AccountError::ResetRefused(_) | AccountError::BadActor => "reset_refused",
    }
}

/// Stable audit label per replay fault: fixed text, never an amount, symbol or actor.
const fn fault_str(f: LineFault) -> &'static str {
    match f {
        LineFault::UnknownKind => "unknown_kind",
        LineFault::BadSession => "bad_session",
        LineFault::BadDate => "bad_date",
        LineFault::FutureDate => "future_date",
        LineFault::TooPrecise => "too_precise",
        LineFault::AmountTooLarge => "amount_too_large",
        LineFault::WrongSign => "wrong_sign",
        LineFault::MissingSymbol => "missing_symbol",
        LineFault::MissingQty => "missing_qty",
        LineFault::MissingProduct => "missing_product",
        LineFault::UnknownProduct => "unknown_product",
        LineFault::OrphanCharge => "orphan_charge",
        LineFault::TwoCharges => "two_charges",
        LineFault::MissingCharge => "missing_charge",
        LineFault::PairRefId => "pair_ref_id",
        LineFault::PairSession => "pair_session",
        LineFault::PoolTooLarge => "pool_too_large",
        LineFault::Pool(p) => match p {
            PoolError::MissingQty => "pool_missing_qty",
            PoolError::SellAboveHeld => "sell_above_held",
            PoolError::WrongSign => "pool_wrong_sign",
            PoolError::ZeroAmount => "pool_zero_amount",
            PoolError::Overflow => "pool_overflow",
            PoolError::BadMark => "pool_bad_mark",
            PoolError::MarkOutOfBounds => "pool_mark_out_of_bounds",
        },
    }
}

const fn map_account(e: AccountError) -> ExecError {
    match e {
        AccountError::InsufficientFunds | AccountError::NotOpened => ExecError::InsufficientFunds,
        AccountError::NoPosition => ExecError::InvalidInput("no position to sell"),
        AccountError::InvalidFill => ExecError::InvalidInput("invalid fill"),
        AccountError::ReplayBound(_) => ExecError::InvalidInput("over a ledger replay bound"),
        AccountError::ChargesUnavailable | AccountError::BadCharge => ExecError::MarginUnavailable,
        // Reset errors cannot come from a fill; fail closed as storage if they ever did.
        AccountError::Ledger(_) | AccountError::ResetRefused(_) | AccountError::BadActor => {
            ExecError::Storage
        }
    }
}

impl<R: PaperLedgerRepo, C: ChargeSource, A: AuditRepo, S: SpecSource> Executor
    for PaperExecutor<R, C, A, S>
{
    async fn place(&self, order: &ApprovedOrder) -> Result<ExecAck, ExecError> {
        self.accept(order.intent()).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cost_pool::PaperSessionId;
    use crate::cost_pool::replay::{PoolKey, ReplayLine, replay_pools};
    use crate::fill::tests::{at, cal, cfg, d, tick};
    use bazaar_core::ports::{AuditRow, LedgerEntry, RepoError, SourceError};
    use bazaar_core::segment::{InstrumentKind, Segment};
    use bazaar_core::testutil::FakeClock;
    use bazaar_execution::audit::verify_chain;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Epoch groups in creation order plus the session events (last = active): the rule of
    /// `SqliteStore` after 2b2, via `session_fake`.
    #[derive(Default, Clone)]
    struct Ledger {
        epochs: Arc<Mutex<Vec<Vec<LedgerEntry>>>>,
        events: Arc<Mutex<Vec<u32>>>,
        audits: Arc<Mutex<Vec<bazaar_core::ports::AuditDraft>>>,
    }
    impl Ledger {
        /// Test hook: an event for an existing session (the forged lower-active case).
        fn forge_event(&self, session: u32) {
            lock(&self.events).push(session);
        }
    }
    impl PaperLedgerRepo for Ledger {
        async fn append(&self, e: LedgerEntry) -> Result<(), RepoError> {
            self.append_many(vec![e]).await
        }
        async fn append_many(&self, es: Vec<LedgerEntry>) -> Result<(), RepoError> {
            crate::session_fake::check_append(&lock(&self.events), &es)?;
            let idx = usize::try_from(es[0].epoch - 1).map_err(|_| RepoError::Conflict)?;
            lock(&self.epochs)
                .get_mut(idx)
                .ok_or(RepoError::Conflict)?
                .extend(es);
            Ok(())
        }
        async fn current_epoch(&self) -> Result<Vec<LedgerEntry>, RepoError> {
            let g = lock(&self.epochs);
            Ok(crate::session_fake::current(
                g.iter().flatten(),
                &lock(&self.events),
            ))
        }
        async fn lines_since(
            &self,
            _: chrono::NaiveDate,
        ) -> Result<bazaar_core::ports::LedgerSince, RepoError> {
            Err(RepoError::Other)
        }
        async fn new_epoch(
            &self,
            o: LedgerEntry,
            expected_tail: u64,
            audit: bazaar_core::ports::AuditDraft,
            _: bazaar_core::ports::ChainFn,
        ) -> Result<u32, RepoError> {
            let mut g = lock(&self.epochs);
            let mut events = lock(&self.events);
            let n = crate::session_fake::next_id(g.iter().flatten(), &events);
            let tail = g.iter().flatten().count() as u64;
            if expected_tail != tail || o.epoch != n || usize::try_from(n).unwrap() != g.len() + 1 {
                return Err(RepoError::Conflict);
            }
            g.push(vec![o]);
            events.push(n);
            lock(&self.audits).push(audit);
            Ok(n)
        }
    }

    #[derive(Default, Clone)]
    struct Flat(Arc<AtomicBool>);
    impl ChargeSource for Flat {
        fn charge(
            &self,
            _: &str,
            _: bool,
            _: u32,
            _: Decimal,
            _: &str,
        ) -> Result<Decimal, SourceError> {
            if self.0.load(Ordering::SeqCst) {
                return Err(SourceError::Unavailable);
            }
            Ok(d("1"))
        }
    }

    #[derive(Default, Clone)]
    struct Audit {
        rows: Arc<Mutex<Vec<AuditRow>>>,
        fail: Arc<AtomicBool>,
    }
    impl AuditRepo for Audit {
        async fn append(
            &self,
            draft: AuditDraft,
            chain: bazaar_core::ports::ChainFn,
        ) -> Result<AuditRow, RepoError> {
            if self.fail.load(Ordering::SeqCst) {
                return Err(RepoError::Unavailable);
            }
            let mut g = lock(&self.rows);
            let prev = g.last().map_or([0; 32], |r| r.hash);
            let seq = g.len() as u64 + 1;
            let row = AuditRow {
                seq,
                prev_hash: prev,
                hash: chain(&prev, seq, &draft),
                draft,
            };
            g.push(row.clone());
            Ok(row)
        }
        async fn read_all(&self) -> Result<Vec<AuditRow>, RepoError> {
            Ok(lock(&self.rows).clone())
        }
    }

    struct Specs;
    impl SpecSource for Specs {
        fn spec(&self, s: &str) -> Option<InstrumentSpec> {
            matches!(s, "ABC" | "XYZ").then(|| InstrumentSpec {
                segment: Segment::Equity,
                kind: InstrumentKind::CashNonFno,
                lot_size: 5,
                tick_size: d("0.05"),
                freeze_qty: Some(100),
                freshness: crate::fill::SpecFreshness::Fresh,
            })
        }
        /// A fixed test master: the date does not change its freshness.
        fn spec_on(&self, s: &str, _today: NaiveDate) -> Option<InstrumentSpec> {
            self.spec(s)
        }
    }

    type Ex = PaperExecutor<Ledger, Flat, Audit, Specs>;

    struct Rig {
        ex: Ex,
        ledger: Ledger,
        audit: Audit,
        clock: Arc<FakeClock>,
        charge_fail: Arc<AtomicBool>,
    }

    async fn rig(cash: &str) -> Rig {
        let ledger = Ledger::default();
        let audit = Audit::default();
        let clock = Arc::new(FakeClock::at(at(10, 0, 0)));
        let flat = Flat::default();
        let charge_fail = flat.0.clone();
        let acct = Arc::new(PaperAccount::new(
            ledger.clone(),
            flat,
            clock.clone(),
            d(cash),
        ));
        acct.reset(
            &crate::account::ResetRequest {
                reason: crate::account::ResetReason::Initial,
                actor: "test".into(),
            },
            &crate::account::RefuseAll,
        )
        .await
        .unwrap();
        let ex = PaperExecutor::new(
            acct,
            audit.clone(),
            Specs,
            clock.clone(),
            Arc::new(cal()),
            cfg(),
            ValidatedSquareOffTime::new(
                &cal(),
                at(10, 0, 0).date_naive(),
                chrono::NaiveTime::from_hms_opt(13, 30, 0).unwrap(),
                &[(Segment::Equity, InstrumentKind::CashNonFno)],
            )
            .unwrap(),
        );
        Rig {
            ex,
            ledger,
            audit,
            clock,
            charge_fail,
        }
    }

    fn intent(id: u128, side: Side, qty: u32, kind: OrderKind, product: Product) -> OrderIntent {
        OrderIntent {
            id: IntentId(id),
            symbol: "ABC".into(),
            side,
            qty,
            kind,
            product,
            reduce_only: false,
            created_at: at(10, 0, 0),
        }
    }

    fn cnt(r: &Rig) -> usize {
        lock(&r.ledger.epochs).last().unwrap().len()
    }

    fn line(epoch: u32, kind: &str, amount: &str) -> LedgerEntry {
        LedgerEntry {
            epoch,
            kind: kind.into(),
            amount: d(amount),
            ref_id: None,
            ts_ist_rfc3339: at(10, 0, 0).to_rfc3339(),
            fill: None,
        }
    }

    fn sizes(l: &Ledger) -> (usize, usize) {
        let g = lock(&l.epochs);
        (g[0].len(), g[1].len())
    }

    /// RISK-246-4: a successful open records its `paper_reset` draft, a refused one nothing.
    #[tokio::test]
    async fn opening_a_session_records_one_reset_draft_and_a_refusal_none() {
        let r = rig("100000").await;
        {
            let a = lock(&r.ledger.audits);
            assert_eq!(a.len(), 1);
            assert_eq!(a[0].kind, "paper_reset");
        }
        let draft = AuditDraft {
            ts_ist_rfc3339: at(10, 0, 0).to_rfc3339(),
            actor: "t".into(),
            kind: "paper_reset".into(),
            payload: "{}".into(),
        };
        let chain: bazaar_core::ports::ChainFn = |p, _, _| *p;
        let refused = r
            .ledger
            .new_epoch(line(9, "opening", "1"), 1, draft, chain)
            .await;
        assert_eq!(refused, Err(RepoError::Conflict));
        assert_eq!(lock(&r.ledger.audits).len(), 1, "refusal records nothing");
        // Stale tail: the right next epoch id but a moved tail is the other Conflict branch.
        let draft = AuditDraft {
            ts_ist_rfc3339: at(10, 0, 0).to_rfc3339(),
            actor: "t".into(),
            kind: "paper_reset".into(),
            payload: "{}".into(),
        };
        let stale = r
            .ledger
            .new_epoch(line(2, "opening", "1"), 99, draft, chain)
            .await;
        assert_eq!(stale, Err(RepoError::Conflict));
        assert_eq!(
            lock(&r.ledger.audits).len(),
            1,
            "stale tail records nothing"
        );
        // Through the account: a reset its guard refuses leaves no draft either.
        let acct = PaperAccount::new(
            r.ledger.clone(),
            Flat::default(),
            r.clock.clone(),
            d("100000"),
        );
        let req = crate::account::ResetRequest {
            reason: crate::account::ResetReason::OwnerRequested,
            actor: "test".into(),
        };
        let got = acct.reset(&req, &crate::account::RefuseAll).await;
        assert_eq!(
            got,
            Err(crate::account::AccountError::ResetRefused(
                crate::account::ResetRule::GuardUnavailable
            ))
        );
        assert_eq!(
            lock(&r.ledger.audits).len(),
            1,
            "refused reset records nothing"
        );
    }

    /// AC-46 / AC-15: P#2 has the highest epoch, P#1 the latest event: reads follow P#1, an
    /// append to P#2 is `Conflict` and writes nothing, a wrong new id is `Conflict`.
    #[tokio::test]
    async fn fake_active_session_follows_latest_event() {
        let r = rig("100000").await;
        let l = &r.ledger;
        let fill = |epoch| crate::session_fake::pair(&line(epoch, "charge", "-1"));
        l.append_many(fill(1)).await.unwrap();
        let draft = AuditDraft {
            ts_ist_rfc3339: at(10, 0, 0).to_rfc3339(),
            actor: "t".into(),
            kind: "paper_reset".into(),
            payload: "{}".into(),
        };
        let chain: bazaar_core::ports::ChainFn = |p, _, _| *p;
        let moved = l
            .new_epoch(line(2, "opening", "1"), 9, draft.clone(), chain)
            .await;
        assert_eq!(moved, Err(RepoError::Conflict), "moved tail");
        let wrong = l
            .new_epoch(line(5, "opening", "100000"), 3, draft.clone(), chain)
            .await;
        assert_eq!(wrong, Err(RepoError::Conflict));
        let two = l
            .new_epoch(line(2, "opening", "100000"), 3, draft, chain)
            .await;
        assert_eq!(two, Ok(2));
        assert_eq!(l.current_epoch().await.unwrap().len(), 1, "P#2 active");
        l.forge_event(1);
        let held = l.current_epoch().await.unwrap();
        assert_eq!(held.len(), 3, "P#1 is active: opening and one fill");
        assert!(held.iter().all(|e| e.epoch == 1));
        let before = sizes(l);
        let refused = l.append_many(fill(2)).await;
        assert_eq!(refused, Err(RepoError::Conflict));
        let mixed = vec![fill(1).remove(0), fill(2).remove(1)];
        assert_eq!(l.append_many(mixed).await, Err(RepoError::Other));
        assert_eq!(sizes(l), before);
    }

    /// A rig whose session 1 also holds `buys` (symbol, product, qty, days before today), its
    /// opening line two days back, and the restore of that ledger (the book not seeded yet).
    async fn restored_ledger(buys: &[(&str, Product, u32, i64)]) -> (Rig, Restored) {
        let r = rig("100000").await;
        let ts = |ago| (at(10, 0, 0) - chrono::Duration::days(ago)).to_rfc3339();
        {
            let mut g = lock(&r.ledger.epochs);
            g[0][0].ts_ist_rfc3339 = ts(2);
            for (i, (symbol, product, qty, ago)) in (0u128..).zip(buys) {
                let charge = LedgerEntry {
                    ref_id: Some(i),
                    ts_ist_rfc3339: ts(*ago),
                    ..line(1, "charge", "-1")
                };
                let fill = bazaar_core::ports::LedgerFill {
                    symbol: (*symbol).into(),
                    qty: *qty,
                    product: product.as_str().into(),
                };
                let buy = LedgerEntry {
                    kind: "buy".into(),
                    amount: d("-100") * Decimal::from(*qty),
                    fill: Some(fill),
                    ..charge.clone()
                };
                g[0].extend([charge, buy]);
            }
        }
        let lines = r.ledger.current_epoch().await.unwrap();
        let restored = crate::restore::restore(&lines, 1, at(10, 0, 0).date_naive()).unwrap();
        (r, restored)
    }

    /// `restored_ledger` with the book seeded as startup does.
    async fn restored_rig(buys: &[(&str, Product, u32, i64)]) -> Rig {
        let (r, restored) = restored_ledger(buys).await;
        r.ex.seed_positions(&restored).unwrap();
        r
    }

    type Held = Vec<(String, &'static str, i64)>;

    fn as_held<'a>(h: impl IntoIterator<Item = (&'a str, Product, i64)>) -> Held {
        let mut v: Held = (h.into_iter())
            .map(|(s, p, q)| (s.to_owned(), p.as_str(), q))
            .collect();
        v.sort();
        v
    }

    /// Every open position of the book and its spec symbols, both sorted.
    fn book_state(r: &Rig) -> (Held, Vec<String>) {
        let b = lock(&r.ex.book);
        let mut held: Held = [Product::Mis, Product::Cnc, Product::Nrml]
            .into_iter()
            .flat_map(|p| {
                b.open_positions(p)
                    .into_iter()
                    .map(move |(s, q)| (s, p.as_str(), q))
            })
            .collect();
        held.sort();
        let mut specs: Vec<String> = b.specs.keys().cloned().collect();
        specs.sort();
        (held, specs)
    }

    /// AC-64: the positions become `Restored::held()` exactly (a symbol in two products, spec
    /// or not), a spec'd symbol gets its spec, the count is per symbol without a spec (LOST,
    /// held twice, counts once); nothing written, no order; a second seed never doubles.
    #[tokio::test]
    async fn restore_seed_is_startup_only_and_not_additive() {
        use Product::{Cnc, Mis};
        let buys = [
            ("ABC", Cnc, 10, 1),
            ("GONE", Cnc, 2, 1),
            ("LOST", Cnc, 4, 1),
            ("LOST", Mis, 3, 1),
            ("ABC", Mis, 5, 0),
        ];
        let (r, restored) = restored_ledger(&buys).await;
        let want = as_held(buys.map(|(s, p, q, _)| (s, p, i64::from(q))));
        let held = restored.held().iter();
        assert_eq!(
            as_held(held.map(|(s, p, q)| (s.as_str(), *p, i64::from(*q)))),
            want
        );
        let lines = cnt(&r);
        assert_eq!(r.ex.seed_positions(&restored), Ok(2), "GONE and LOST");
        assert_eq!(book_state(&r), (want.clone(), vec!["ABC".to_owned()]));
        assert_eq!((r.ex.working_count(), cnt(&r)), (0, lines));
        let refused = Err(ExecError::InvalidInput(SEED_AFTER_START));
        assert_eq!(r.ex.seed_positions(&restored), refused);
        assert_eq!(book_state(&r).0, want, "never doubled");
        // The seeded shares are held: a reduce-only sell of them is accepted.
        tick_at(&r, "100", 1000, 0).await;
        let sell = OrderIntent {
            reduce_only: true,
            ..intent(9, Side::Sell, 10, OrderKind::Market, Product::Cnc)
        };
        assert!(r.ex.accept(&sell).await.is_ok());
        // An empty restore leaves an empty book; it is still the one startup seed.
        let (r, empty) = restored_ledger(&[]).await;
        assert_eq!(r.ex.seed_positions(&empty), Ok(0));
        assert_eq!(book_state(&r), (vec![], vec![]));
        assert_eq!(r.ex.seed_positions(&empty), refused);
    }

    /// The seed is refused with `SEED_AFTER_START` and changes nothing: `xyz` holds an
    /// earlier-day MIS of XYZ (spec'd), so a seed that went through would show as a position,
    /// a spec and an overdue carry.
    async fn assert_seed_refused(r: &Rig, xyz: &Restored) {
        let before = (book_state(r), r.ex.working_count());
        assert_eq!(
            r.ex.seed_positions(xyz),
            Err(ExecError::InvalidInput(SEED_AFTER_START))
        );
        assert_eq!((book_state(r), r.ex.working_count()), before);
        let run = r.ex.on_clock().await.square_off;
        assert!(!run.overdue && run.queued.is_empty(), "{run:?}");
    }

    /// RISK-312-3: each blocker alone refuses a seed: a held position, a working order, a
    /// square-off clock call, an earlier seed (even of an empty restore).
    #[tokio::test]
    async fn restore_seed_after_startup_is_refused() {
        let (_, xyz) = restored_ledger(&[("XYZ", Product::Mis, 5, 1)]).await;
        assert_eq!(xyz.mis_since().len(), 1);
        let buy = intent(1, Side::Buy, 10, OrderKind::Market, Product::Cnc);
        // A held position alone: filled, no working order, no clock call.
        let r = rig("100000").await;
        tick_at(&r, "100", 1000, 0).await; // reference price only, no clock call
        r.ex.accept(&buy).await.unwrap();
        tick_at(&r, "100", 1000, 1).await;
        let held = (r.ex.working_count(), r.ex.position("ABC", Product::Cnc));
        assert_eq!(held, (0, 10));
        assert_seed_refused(&r, &xyz).await;
        // A working order alone: no position, no clock call.
        let r = rig("100000").await;
        tick_at(&r, "100", 1000, 0).await;
        r.ex.accept(&buy).await.unwrap();
        assert_seed_refused(&r, &xyz).await;
        // A clock call alone, on an empty book.
        let r = rig("100000").await;
        r.ex.on_clock().await;
        assert_seed_refused(&r, &xyz).await;
        // An earlier seed of an empty restore.
        let (r, empty) = restored_ledger(&[]).await;
        assert_eq!(r.ex.seed_positions(&empty), Ok(0));
        assert_seed_refused(&r, &xyz).await;
    }

    /// AC-64, AC-57: of two restored MIS symbols, only the one held since an earlier IST day is
    /// queued before the square-off time and overdue until flat; today's waits for the
    /// square-off time; an earlier-day CNC is never queued. Both ways round.
    #[tokio::test]
    async fn stale_mis_restored_is_due_and_alarms() {
        for (stale, todays) in [("ABC", "XYZ"), ("XYZ", "ABC")] {
            let buys = [
                (stale, Product::Mis, 5, 1),
                ("DEF", Product::Cnc, 7, 1),
                (todays, Product::Mis, 5, 0),
            ];
            let r = restored_rig(&buys).await;
            let run = r.ex.on_clock().await.square_off;
            assert_eq!(run.queued, [(run.queued[0].0, stale.to_owned(), 5)]);
            assert!(run.overdue && run.failed.is_empty(), "{run:?}");
            assert!(
                r.ex.on_clock().await.square_off.overdue,
                "{stale}: still due"
            );
            let mut t = tick("100", 1_000_000, 1);
            t.symbol = stale.into();
            r.clock.set(t.at);
            assert_eq!(r.ex.on_tick(&t).await.fills.len(), 1, "{stale}");
            assert_eq!(r.ex.position(stale, Product::Mis), 0);
            let run = r.ex.on_clock().await.square_off;
            assert!(!run.overdue && run.queued.is_empty(), "{run:?}");
            assert_eq!(r.ex.position(todays, Product::Mis), 5);
            assert_eq!(r.ex.working_count(), 0);
            r.clock.set(at(13, 30, 0));
            let run = r.ex.on_clock().await.square_off;
            assert_eq!(run.queued, [(run.queued[0].0, todays.to_owned(), 5)]);
            assert_eq!(r.ex.position("DEF", Product::Cnc), 7);
        }
    }

    /// The seed sets the last date seen: today's restored MIS waits on the seed date and is
    /// carried (queued before the square-off time, overdue) at the first clock call of the next
    /// IST date, also when that is the first call since the seed. 00:30 IST is the seed date
    /// in UTC.
    #[tokio::test]
    async fn todays_restored_mis_is_carried_on_the_next_date() {
        let next = at(0, 30, 0) + chrono::Duration::days(1);
        for same_day_call in [true, false] {
            let r = restored_rig(&[("ABC", Product::Mis, 5, 0)]).await;
            if same_day_call {
                let run = r.ex.on_clock().await.square_off;
                assert!(!run.overdue && run.queued.is_empty(), "{run:?}");
            }
            r.clock.set(next);
            let run = r.ex.on_clock().await.square_off;
            assert_eq!(run.queued, [(run.queued[0].0, "ABC".to_owned(), 5)]);
            assert!(run.overdue, "{run:?}");
        }
    }

    async fn tick_at(r: &Rig, price: &str, vol: u64, s: u32) -> TickOutcome {
        let t = tick(price, vol, s);
        r.clock.set(t.at);
        r.ex.on_tick(&t).await
    }

    #[tokio::test]
    async fn place_never_fills_and_a_later_tick_does_with_charge_and_cash() {
        let r = rig("100000").await;
        tick_at(&r, "100", 1000, 0).await; // reference price only
        let ack =
            r.ex.accept(&intent(1, Side::Buy, 10, OrderKind::Market, Product::Cnc))
                .await
                .unwrap();
        assert_eq!((ack.filled_qty, r.ex.working_count()), (0, 1));
        assert_eq!(cnt(&r), 1, "only the opening line");
        let o = tick_at(&r, "100", 1000, 1).await;
        assert_eq!(o.fills.len(), 1);
        assert_eq!(r.ex.position("ABC", Product::Cnc), 10);
        assert!(r.ex.has_open_positions());
        // 10 x 100.10 (100 * 1.001 aligned up) + charge 1
        let bal = r.ex.account.balances().await.unwrap();
        assert_eq!(bal.cash, d("100000") - d("1001.00") - d("1"));
        assert_eq!(r.ex.working_count(), 0);
    }

    #[tokio::test]
    async fn broker_style_rejects_leave_the_ledger_untouched() {
        let r = rig("100000").await;
        tick_at(&r, "100", 1000, 0).await;
        let m = |q| intent(1, Side::Buy, q, OrderKind::Market, Product::Cnc);
        assert_eq!(
            r.ex.accept(&m(7)).await,
            Err(ExecError::InvalidInput("lot size"))
        );
        assert_eq!(
            r.ex.accept(&m(0)).await,
            Err(ExecError::InvalidInput("lot size"))
        );
        assert_eq!(
            r.ex.accept(&m(105)).await,
            Err(ExecError::InvalidInput("freeze quantity"))
        );
        let l = intent(1, Side::Buy, 5, OrderKind::Limit(d("99.99")), Product::Cnc);
        assert_eq!(
            r.ex.accept(&l).await,
            Err(ExecError::InvalidInput("tick size"))
        );
        let mut other = m(5);
        other.symbol = "ZZZ".into();
        assert_eq!(
            r.ex.accept(&other).await,
            Err(ExecError::InvalidInput("unknown instrument"))
        );
        let sell = intent(2, Side::Sell, 5, OrderKind::Market, Product::Cnc);
        assert_eq!(
            r.ex.accept(&sell).await,
            Err(ExecError::InvalidInput("no position to sell"))
        );
        assert_eq!((cnt(&r), r.ex.working_count()), (1, 0));
    }

    #[tokio::test]
    async fn market_without_a_reference_price_is_margin_unavailable() {
        let r = rig("100000").await;
        let e =
            r.ex.accept(&intent(1, Side::Buy, 5, OrderKind::Market, Product::Cnc))
                .await;
        assert_eq!(e, Err(ExecError::MarginUnavailable));
    }

    #[tokio::test]
    async fn insufficient_funds_blocks_and_duplicate_is_refused() {
        let r = rig("100").await;
        let big = intent(1, Side::Buy, 5, OrderKind::Limit(d("100")), Product::Cnc);
        assert_eq!(r.ex.accept(&big).await, Err(ExecError::InsufficientFunds));
        let ok = intent(2, Side::Buy, 5, OrderKind::Limit(d("10")), Product::Cnc);
        r.ex.accept(&ok).await.unwrap();
        assert_eq!(
            r.ex.accept(&ok).await,
            Err(ExecError::InvalidInput("duplicate order"))
        );
    }

    #[tokio::test]
    async fn working_buys_reserve_funds_at_placement() {
        let r = rig("600").await;
        let a = intent(1, Side::Buy, 5, OrderKind::Limit(d("100")), Product::Cnc);
        let b = intent(2, Side::Buy, 5, OrderKind::Limit(d("100")), Product::Cnc);
        r.ex.accept(&a).await.unwrap();
        assert_eq!(r.ex.accept(&b).await, Err(ExecError::InsufficientFunds));
        assert_eq!(r.ex.working_count(), 1);
        // the reservation is released once the first order fills or ends
        tick_at(&r, "99.95", 1000, 1).await;
        let c = intent(3, Side::Buy, 5, OrderKind::Limit(d("10")), Product::Cnc);
        r.ex.accept(&c).await.unwrap();
    }

    #[tokio::test]
    async fn concurrent_placements_cannot_both_reserve_the_same_funds() {
        let rig = rig("600").await;
        let first = intent(1, Side::Buy, 5, OrderKind::Limit(d("100")), Product::Cnc);
        let second = intent(2, Side::Buy, 5, OrderKind::Limit(d("100")), Product::Cnc);
        let (one, two) = tokio::join!(rig.ex.accept(&first), rig.ex.accept(&second));
        assert_eq!(usize::from(one.is_ok()) + usize::from(two.is_ok()), 1);
        assert_eq!(rig.ex.working_count(), 1);
    }

    #[tokio::test]
    async fn fill_time_funds_failure_drops_the_order_audits_it_and_leaves_the_ledger() {
        let r = rig("501").await;
        tick_at(&r, "100", 1000, 0).await;
        // placement estimate 5 x 100 + 1 = 501 passes; the fill slips to 100.10 and is refused
        r.ex.accept(&intent(1, Side::Buy, 5, OrderKind::Market, Product::Cnc))
            .await
            .unwrap();
        let o = tick_at(&r, "100", 1000, 1).await;
        assert_eq!((o.fills.len(), o.rejected.len()), (0, 1));
        assert_eq!(o.rejected[0].1, ExecError::InsufficientFunds);
        assert_eq!(r.ex.account.balances().await.unwrap().cash, d("501"));
        assert_eq!(r.ex.working_count(), 0);
        let rows = lock(&r.audit.rows).clone();
        assert_eq!(rows[0].draft.kind, "paper_order_dropped");
        assert!(
            rows[0]
                .draft
                .payload
                .contains("\"reason\":\"insufficient_funds\"")
        );
    }

    #[tokio::test]
    async fn partial_fills_accumulate_across_ticks() {
        let r = rig("100000").await;
        let l = intent(1, Side::Buy, 50, OrderKind::Limit(d("100")), Product::Cnc);
        r.ex.accept(&l).await.unwrap();
        let mut total = 0;
        for s in 1..40 {
            total += tick_at(&r, "99.90", 100, s)
                .await
                .fills
                .iter()
                .map(|f| f.qty)
                .sum::<u32>();
        }
        assert_eq!(total, 50);
        assert_eq!(r.ex.position("ABC", Product::Cnc), 50);
    }

    /// The trade lines as (kind, qty), and the quantity their replay leaves in the pool. Each
    /// line must name the book's symbol and hold `qty x price` of its own fill.
    async fn replayed(r: &Rig, product: Product, prices: &[Decimal]) -> (Vec<(String, u32)>, u32) {
        let lines = r.ledger.current_epoch().await.unwrap();
        let mut trades = Vec::new();
        for e in &lines {
            let Some(f) = &e.fill else {
                assert!(e.kind == "opening" || e.kind == "charge", "{}", e.kind);
                continue;
            };
            assert_eq!(
                (f.symbol.as_str(), f.product.as_str()),
                ("ABC", product.as_str())
            );
            let notional = prices[trades.len()] * Decimal::from(f.qty);
            let buy = e.kind == "buy";
            assert_eq!(
                e.amount,
                if buy { -notional } else { notional },
                "{}",
                e.kind
            );
            trades.push((e.kind.clone(), f.qty));
        }
        let replayable = lines.iter().map(|e| ReplayLine {
            session: e.epoch,
            kind: &e.kind,
            amount: e.amount,
            ref_id: e.ref_id,
            ts_ist_rfc3339: &e.ts_ist_rfc3339,
            symbol: e.fill.as_ref().map(|f| f.symbol.as_str()),
            qty: e.fill.as_ref().map(|f| f.qty),
            product: e.fill.as_ref().map(|f| f.product.as_str()),
        });
        let key = PoolKey {
            session: PaperSessionId::new(1).unwrap(),
            symbol: "ABC".into(),
            product,
        };
        let held = replay_pools(replayable, at(15, 0, 0).date_naive()).unwrap();
        (trades, held.pools[&key].qty())
    }

    #[tokio::test]
    async fn partial_fills_write_increments_and_match_book() {
        let r = rig("100000").await;
        let l = intent(1, Side::Buy, 10, OrderKind::Limit(d("100")), Product::Cnc);
        r.ex.accept(&l).await.unwrap();
        let first = tick_at(&r, "99.90", 60, 1).await.fills;
        let rest = tick_at(&r, "99.90", 10_000, 2).await.fills;
        let (trades, held) = replayed(&r, Product::Cnc, &[first[0].price, rest[0].price]).await;
        let buy = |qty| ("buy".to_owned(), qty);
        assert_eq!(trades, [buy(3), buy(7)], "increments, never the order's 10");
        assert_eq!(i64::from(held), r.ex.position("ABC", Product::Cnc));

        let r = rig("100000").await;
        tick_at(&r, "100", 1000, 0).await;
        r.ex.accept(&intent(1, Side::Buy, 10, OrderKind::Market, Product::Mis))
            .await
            .unwrap();
        let bought = tick_at(&r, "100", 10_000, 1).await.fills;
        r.clock.set(at(13, 30, 0));
        r.ex.on_clock().await;
        let t = so_tick(&r, 1);
        let sold = r.ex.on_tick(&t).await.fills;
        assert_eq!(sold[0].reason, FillReason::SquareOff);
        let (trades, held) = replayed(&r, Product::Mis, &[bought[0].price, sold[0].price]).await;
        assert_eq!(trades, [buy(10), ("sell".to_owned(), 10)]);
        assert_eq!(i64::from(held), r.ex.position("ABC", Product::Mis));
    }

    #[tokio::test]
    async fn sell_cannot_exceed_position_net_of_working_sells() {
        let r = rig("100000").await;
        let b = intent(1, Side::Buy, 10, OrderKind::Limit(d("100")), Product::Cnc);
        r.ex.accept(&b).await.unwrap();
        tick_at(&r, "99.90", 10_000, 1).await;
        let s1 = intent(2, Side::Sell, 10, OrderKind::Limit(d("120")), Product::Cnc);
        r.ex.accept(&s1).await.unwrap();
        let s2 = intent(3, Side::Sell, 5, OrderKind::Limit(d("120")), Product::Cnc);
        assert_eq!(
            r.ex.accept(&s2).await,
            Err(ExecError::InvalidInput("no position to sell"))
        );
    }

    #[tokio::test]
    async fn mis_square_off_closes_position_audits_and_chain_verifies() {
        let r = rig("100000").await;
        tick_at(&r, "100", 1000, 0).await;
        r.ex.accept(&intent(1, Side::Buy, 10, OrderKind::Market, Product::Mis))
            .await
            .unwrap();
        tick_at(&r, "100", 10_000, 1).await;
        assert_eq!(r.ex.position("ABC", Product::Mis), 10);
        r.clock.set(at(13, 30, 0));
        let c = r.ex.on_clock().await;
        assert_eq!(c.square_off.queued.len(), 1);
        let mut t = tick("100", 10_000, 0);
        t.at = at(13, 30, 1);
        r.clock.set(t.at);
        let o = r.ex.on_tick(&t).await;
        assert_eq!(o.fills[0].reason, FillReason::SquareOff);
        assert_eq!(r.ex.position("ABC", Product::Mis), 0);
        assert!(!r.ex.has_open_positions());
        let rows = lock(&r.audit.rows).clone();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].draft.kind, "auto_square_off");
        verify_chain(&rows).unwrap();
    }

    /// RISK-305-5: a square-off the clock replaced (the net changed) is audited as replaced, not
    /// as an MIS cancel.
    #[tokio::test]
    async fn replaced_square_off_is_audited_as_replaced() {
        let r = rig("100000").await;
        tick_at(&r, "100", 1000, 0).await;
        r.ex.accept(&intent(1, Side::Buy, 10, OrderKind::Market, Product::Mis))
            .await
            .unwrap();
        tick_at(&r, "100", 10_000, 1).await;
        r.clock.set(at(13, 30, 0));
        let old = r.ex.on_clock().await.square_off.queued[0].0;
        lock(&r.ex.book).record(&SimFill {
            id: IntentId(9),
            symbol: "ABC".into(),
            side: Side::Sell,
            qty: 4,
            price: d("100"),
            product: Product::Mis,
            at: at(13, 30, 0),
            complete: true,
            reason: FillReason::Market,
        });
        r.clock.set(at(13, 31, 0));
        let c = r.ex.on_clock().await;
        let new = c.square_off.queued[0].0;
        assert_eq!(
            (c.square_off.replaced, c.square_off.cancelled),
            (vec![old], vec![])
        );
        assert_eq!(c.square_off.queued, vec![(new, "ABC".into(), 6)]);
        let rows = lock(&r.audit.rows).clone();
        let last = &rows[rows.len() - 1].draft;
        let want = format!("{{\"id\":\"{old}\",\"reason\":\"square_off_replaced\"}}");
        assert_eq!(
            (last.kind.as_str(), &last.payload),
            ("paper_order_cancelled", &want)
        );
    }

    #[tokio::test]
    async fn audit_failure_blocks_the_square_off_fill_and_it_retries() {
        let r = rig("100000").await;
        tick_at(&r, "100", 1000, 0).await;
        r.ex.accept(&intent(1, Side::Buy, 10, OrderKind::Market, Product::Mis))
            .await
            .unwrap();
        tick_at(&r, "100", 10_000, 1).await;
        r.clock.set(at(13, 30, 0));
        r.ex.on_clock().await;
        r.audit.fail.store(true, Ordering::SeqCst);
        let before = cnt(&r);
        let mut t = tick("100", 10_000, 0);
        t.at = at(13, 30, 1);
        r.clock.set(t.at);
        let o = r.ex.on_tick(&t).await;
        assert_eq!(
            (
                o.fills.len(),
                o.blocked_square_offs[0].1.clone(),
                o.rejected.len()
            ),
            (0, ExecError::Storage, 0)
        );
        assert_eq!((cnt(&r), r.ex.position("ABC", Product::Mis)), (before, 10));
        r.audit.fail.store(false, Ordering::SeqCst);
        t.at = at(13, 30, 2);
        r.clock.set(t.at);
        assert_eq!(r.ex.on_tick(&t).await.fills.len(), 1);
        assert_eq!(r.ex.position("ABC", Product::Mis), 0);
    }

    #[tokio::test]
    async fn stale_tick_does_not_fill() {
        let r = rig("100000").await;
        tick_at(&r, "100", 1000, 0).await;
        r.ex.accept(&intent(1, Side::Buy, 5, OrderKind::Market, Product::Cnc))
            .await
            .unwrap();
        let t = tick("100", 1000, 1);
        r.clock.set(t.at + chrono::Duration::seconds(10));
        assert_eq!(r.ex.on_tick(&t).await.fills.len(), 0);
        assert_eq!(r.ex.working_count(), 1);
    }

    #[tokio::test]
    async fn day_order_expires_on_the_next_date() {
        let r = rig("100000").await;
        r.ex.accept(&intent(
            1,
            Side::Buy,
            5,
            OrderKind::Limit(d("50")),
            Product::Cnc,
        ))
        .await
        .unwrap();
        r.clock.set(at(10, 0, 0) + chrono::Duration::days(1));
        assert_eq!(r.ex.on_clock().await.expired, vec![IntentId(1)]);
        assert_eq!(r.ex.working_count(), 0);
    }

    #[test]
    fn account_errors_map_to_exec_errors() {
        assert_eq!(
            map_account(AccountError::NoPosition),
            ExecError::InvalidInput("no position to sell")
        );
        assert_eq!(
            map_account(AccountError::BadCharge),
            ExecError::MarginUnavailable
        );
        assert_eq!(
            map_account(AccountError::Ledger(RepoError::Unavailable)),
            ExecError::Storage
        );
        assert_eq!(esc("a\"b"), "a\\\"b");
    }

    async fn open_mis_and_reach_square_off(r: &Rig) {
        tick_at(r, "100", 1000, 0).await;
        r.ex.accept(&intent(1, Side::Buy, 10, OrderKind::Market, Product::Mis))
            .await
            .unwrap();
        tick_at(r, "100", 10_000, 1).await;
        r.clock.set(at(13, 30, 0));
        r.ex.on_clock().await;
    }

    fn so_tick(r: &Rig, s: u32) -> Tick {
        let mut t = tick("100", 10_000, 0);
        t.at = at(13, 30, s);
        r.clock.set(t.at);
        t
    }

    #[tokio::test]
    async fn square_off_is_never_dropped_on_a_ledger_or_charge_error_and_retries() {
        let r = rig("100000").await;
        open_mis_and_reach_square_off(&r).await;
        r.charge_fail.store(true, Ordering::SeqCst);
        for s in 1..4 {
            let o = r.ex.on_tick(&so_tick(&r, s)).await;
            assert_eq!((o.fills.len(), o.blocked_square_offs.len()), (0, 1));
            assert_eq!(o.blocked_square_offs[0].1, ExecError::MarginUnavailable);
            assert_eq!(r.ex.position("ABC", Product::Mis), 10);
            assert_eq!(r.ex.working_count(), 1, "still working");
        }
        let kinds: Vec<String> = lock(&r.audit.rows)
            .iter()
            .map(|x| x.draft.kind.clone())
            .collect();
        assert_eq!(
            kinds
                .iter()
                .filter(|k| *k == "auto_square_off_failed")
                .count(),
            1,
            "failure audited once, not per retry"
        );
        r.charge_fail.store(false, Ordering::SeqCst);
        let o = r.ex.on_tick(&so_tick(&r, 5)).await;
        assert_eq!(o.fills.len(), 1);
        assert_eq!(r.ex.position("ABC", Product::Mis), 0);
        verify_chain(&lock(&r.audit.rows).clone()).unwrap();
    }

    #[tokio::test]
    async fn blocked_square_off_by_audit_outage_fills_once_audit_recovers() {
        let r = rig("100000").await;
        open_mis_and_reach_square_off(&r).await;
        r.audit.fail.store(true, Ordering::SeqCst);
        let o = r.ex.on_tick(&so_tick(&r, 1)).await;
        assert_eq!(o.blocked_square_offs.len(), 1);
        assert_eq!(r.ex.position("ABC", Product::Mis), 10);
        r.audit.fail.store(false, Ordering::SeqCst);
        let o = r.ex.on_tick(&so_tick(&r, 2)).await;
        assert_eq!((o.fills.len(), o.blocked_square_offs.len()), (1, 0));
        assert_eq!(r.ex.position("ABC", Product::Mis), 0);
    }

    /// RISK-142-7: the watch over a real executor with an audit outage: outstanding while the
    /// square-off is blocked, cleared when the retried fill completes.
    #[tokio::test]
    async fn watch_follows_a_real_blocked_square_off_until_it_fills() {
        let r = rig("100000").await;
        let mut w = crate::watch::SquareOffWatch::default();
        open_mis_and_reach_square_off(&r).await;
        r.audit.fail.store(true, Ordering::SeqCst);
        w.on_tick(&r.ex.on_tick(&so_tick(&r, 1)).await);
        assert_eq!(w.outstanding(), 1);
        w.on_tick(&r.ex.on_tick(&so_tick(&r, 2)).await);
        assert_eq!(w.outstanding(), 1, "still blocked on the retry");
        r.audit.fail.store(false, Ordering::SeqCst);
        w.on_tick(&r.ex.on_tick(&so_tick(&r, 3)).await);
        assert_eq!(w.outstanding(), 0);
        assert_eq!(r.ex.position("ABC", Product::Mis), 0);
    }

    /// TS-142-1: a real partial square-off fill leaves the alarm up; only the completing fill clears it.
    #[tokio::test]
    async fn watch_stays_up_through_a_real_partial_square_off_fill() {
        let r = rig("100000").await;
        let mut w = crate::watch::SquareOffWatch::default();
        open_mis_and_reach_square_off(&r).await;
        r.audit.fail.store(true, Ordering::SeqCst);
        let blocked = r.ex.on_tick(&so_tick(&r, 1)).await;
        assert_eq!(blocked.blocked_square_offs.len(), 1);
        assert_eq!(blocked.blocked_square_offs[0].1, ExecError::Storage);
        w.on_tick(&blocked);
        assert_eq!(w.outstanding(), 1);
        r.audit.fail.store(false, Ordering::SeqCst);
        let mut t = so_tick(&r, 2);
        t.volume = 20;
        let o = r.ex.on_tick(&t).await;
        assert!(
            o.fills.iter().all(|f| !f.complete),
            "expected a partial fill"
        );
        assert!(!o.fills.is_empty(), "expected some fill");
        assert!(
            o.blocked_square_offs.is_empty(),
            "alarm must stay up because of the partial, not a new block"
        );
        let filled: u32 = o.fills.iter().map(|f| f.qty).sum();
        assert!(filled > 0 && filled < 10, "partial qty {filled}");
        assert_eq!(
            r.ex.position("ABC", Product::Mis),
            i64::from(10 - filled),
            "remaining position"
        );
        assert_eq!(r.ex.working_count(), 1, "order still working");
        w.on_tick(&o);
        assert_eq!(w.outstanding(), 1, "partial fill keeps the alarm");
        assert!(r.ex.has_open_positions());
        let mut completed = false;
        for s in 3..60 {
            let o = r.ex.on_tick(&so_tick(&r, s)).await;
            w.on_tick(&o);
            completed |= o.fills.iter().any(|f| f.complete);
            let want = usize::from(!completed);
            assert_eq!(w.outstanding(), want, "tick {s}");
        }
        assert!(completed, "a completing fill was seen");
        assert_eq!(r.ex.position("ABC", Product::Mis), 0);
        assert_eq!(w.outstanding(), 0);
        assert!(!r.ex.has_open_positions());
    }

    #[test]
    fn watch_ignores_partial_fills_and_other_orders() {
        use crate::fill::{FillReason, SimFill};
        let fill = |id: u128, complete: bool| SimFill {
            id: IntentId(id),
            symbol: "ABC".into(),
            side: Side::Sell,
            qty: 1,
            price: d("50"),
            product: Product::Mis,
            at: at(13, 30, 1),
            complete,
            reason: FillReason::SquareOff,
        };
        let mut w = crate::watch::SquareOffWatch::default();
        w.on_tick(&TickOutcome {
            blocked_square_offs: vec![(IntentId(5), ExecError::Storage)],
            ..TickOutcome::default()
        });
        for f in [fill(5, false), fill(6, true)] {
            w.on_tick(&TickOutcome {
                fills: vec![f],
                ..TickOutcome::default()
            });
            assert_eq!(w.outstanding(), 1);
        }
        w.on_tick(&TickOutcome {
            fills: vec![fill(5, true)],
            ..TickOutcome::default()
        });
        assert_eq!(w.outstanding(), 0);
        let mut c = ClockOutcome::default();
        c.square_off.failed.push("ABC".into());
        w.on_clock(&c);
        assert_eq!(w.outstanding(), 1);
        w.on_clock(&ClockOutcome::default());
        assert_eq!(w.outstanding(), 0);
    }

    #[tokio::test]
    async fn out_of_session_ticks_never_fill_even_when_the_caller_is_wrong() {
        let r = rig("100000").await;
        tick_at(&r, "100", 1000, 0).await;
        r.ex.accept(&intent(1, Side::Buy, 5, OrderKind::Market, Product::Cnc))
            .await
            .unwrap();
        let mut t = tick("100", 1000, 0);
        t.at = at(20, 0, 0);
        r.clock.set(t.at);
        assert_eq!(r.ex.on_tick(&t).await.fills.len(), 0);
        assert_eq!(r.ex.working_count(), 1);
    }

    /// RISK-333-5: an exit approved on a special-only day (Saturday 7 November, muhurat only)
    /// does not fill that day. Like every paper order it is valid for one day, so the first
    /// clock pass on the next date expires it (audited) and Monday's ticks find nothing to fill.
    /// It must be approved again in the next regular session.
    #[tokio::test]
    async fn exit_on_special_only_day_expires_at_next_date_not_filled() {
        use chrono::TimeZone;
        let day = |d, h, m| {
            chrono_tz::Asia::Kolkata
                .with_ymd_and_hms(2026, 11, d, h, m, 0)
                .unwrap()
        };
        let (r, restored) = restored_ledger(&[("ABC", Product::Cnc, 10, 1)]).await;
        r.ex.seed_positions(&restored).unwrap();
        let mut reference = tick("100", 1000, 0);
        reference.at = day(7, 9, 0);
        r.clock.set(reference.at);
        r.ex.on_tick(&reference).await; // reference price only
        let sell = OrderIntent {
            reduce_only: true,
            ..intent(7, Side::Sell, 10, OrderKind::Market, Product::Cnc)
        };
        r.ex.accept(&sell).await.unwrap();
        for when in [day(7, 11, 0), day(7, 18, 30)] {
            let mut t = tick("100", 10_000, 0);
            t.at = when;
            r.clock.set(when);
            assert_eq!(r.ex.on_tick(&t).await.fills.len(), 0, "{when}");
            assert!(r.ex.on_clock().await.expired.is_empty(), "{when}");
        }
        assert_eq!(
            r.ex.working_count(),
            1,
            "still working on the special-only day"
        );
        r.clock.set(day(9, 9, 15));
        assert_eq!(r.ex.on_clock().await.expired, vec![IntentId(7)]);
        assert_eq!(r.ex.working_count(), 0);
        let mut t = tick("100", 10_000, 0);
        t.at = day(9, 10, 0);
        r.clock.set(t.at);
        assert_eq!(
            r.ex.on_tick(&t).await.fills.len(),
            0,
            "nothing left to fill"
        );
        assert_eq!(r.ex.position("ABC", Product::Cnc), 10, "still held");
        assert_eq!(audited(&r, "paper_order_expired").len(), 1);
    }

    #[tokio::test]
    async fn clock_audits_mis_cancellation_and_day_expiry() {
        let r = rig("100000").await;
        r.ex.accept(&intent(
            1,
            Side::Buy,
            5,
            OrderKind::Limit(d("50")),
            Product::Mis,
        ))
        .await
        .unwrap();
        r.ex.accept(&intent(
            2,
            Side::Buy,
            5,
            OrderKind::Limit(d("50")),
            Product::Cnc,
        ))
        .await
        .unwrap();
        r.clock.set(at(13, 30, 0));
        let c = r.ex.on_clock().await;
        assert_eq!(c.square_off.cancelled, vec![IntentId(1)]);
        r.clock.set(at(10, 0, 0) + chrono::Duration::days(1));
        let c = r.ex.on_clock().await;
        assert_eq!(c.expired, vec![IntentId(2)]);
        assert_eq!(c.audit_failed.len(), 0);
        let rows = lock(&r.audit.rows).clone();
        let kinds: Vec<&str> = rows.iter().map(|x| x.draft.kind.as_str()).collect();
        assert_eq!(kinds, vec!["paper_order_cancelled", "paper_order_expired"]);
        verify_chain(&rows).unwrap();
        r.audit.fail.store(true, Ordering::SeqCst);
        r.ex.accept(&intent(
            3,
            Side::Buy,
            5,
            OrderKind::Limit(d("50")),
            Product::Cnc,
        ))
        .await
        .unwrap();
        r.clock.set(at(10, 0, 0) + chrono::Duration::days(2));
        assert_eq!(r.ex.on_clock().await.audit_failed, vec![IntentId(3)]);
    }

    /// Seeds session 1 with a replay-valid ABC cnc pool already at `MAX_POOL_QTY`.
    fn plant_full_pool(r: &Rig) {
        let fill = bazaar_core::ports::LedgerFill {
            symbol: "ABC".into(),
            qty: crate::cost_pool::replay::MAX_POOL_QTY,
            product: "cnc".into(),
        };
        let (mut c, mut b) = (line(1, "charge", "-1"), line(1, "buy", "-1"));
        (c.ref_id, b.ref_id, b.fill) = (Some(900), Some(900), Some(fill));
        lock(&r.ledger.epochs)[0].extend([c, b]);
    }

    /// Ledger lines, cash, charges paid, entries, working orders, ABC positions (cnc, mis).
    async fn state(r: &Rig) -> (Vec<LedgerEntry>, Decimal, Decimal, usize, usize, i64, i64) {
        let b = r.ex.account.balances().await.unwrap();
        let l = lock(&r.ledger.epochs)[0].clone();
        let (cnc, mis) = (
            r.ex.position("ABC", Product::Cnc),
            r.ex.position("ABC", Product::Mis),
        );
        (
            l,
            b.cash,
            b.charges_paid,
            b.entries,
            r.ex.working_count(),
            cnc,
            mis,
        )
    }

    fn audited(r: &Rig, kind: &str) -> Vec<String> {
        let rows = lock(&r.audit.rows).clone();
        rows.into_iter()
            .filter(|x| x.draft.kind == kind)
            .map(|x| x.draft.payload)
            .collect()
    }

    /// RISK-286-1: every replay fault has its own fixed `snake_case` label.
    #[test]
    fn replay_fault_labels_are_distinct_fixed_text() {
        use LineFault as L;
        use PoolError as P;
        let all = [
            L::UnknownKind,
            L::BadSession,
            L::BadDate,
            L::FutureDate,
            L::TooPrecise,
            L::AmountTooLarge,
            L::WrongSign,
            L::MissingSymbol,
            L::MissingQty,
            L::MissingProduct,
            L::UnknownProduct,
            L::OrphanCharge,
            L::TwoCharges,
            L::MissingCharge,
            L::PairRefId,
            L::PairSession,
            L::PoolTooLarge,
            L::Pool(P::MissingQty),
            L::Pool(P::SellAboveHeld),
            L::Pool(P::WrongSign),
            L::Pool(P::ZeroAmount),
            L::Pool(P::Overflow),
            L::Pool(P::BadMark),
            L::Pool(P::MarkOutOfBounds),
        ];
        let labels: std::collections::HashSet<_> = all.iter().map(|f| fault_str(*f)).collect();
        assert_eq!(labels.len(), all.len());
        for l in labels {
            assert!(
                l.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
                "{l}"
            );
        }
    }

    #[tokio::test]
    async fn executor_maps_replay_bound_to_invalid_input_ac21() {
        let pool = AccountError::ReplayBound(LineFault::PoolTooLarge);
        assert_eq!(
            map_account(pool),
            ExecError::InvalidInput("over a ledger replay bound")
        );
        assert_eq!(reason_str(pool), "replay_bound");
        // At placement: check_funds refuses the buy; no order is accepted.
        let r = rig("100000").await;
        plant_full_pool(&r);
        tick_at(&r, "100", 1000, 0).await;
        let before = state(&r).await;
        assert_eq!(
            r.ex.accept(&intent(1, Side::Buy, 5, OrderKind::Market, Product::Cnc))
                .await,
            Err(ExecError::InvalidInput("over a ledger replay bound"))
        );
        assert_eq!(state(&r).await, before);
        // At booking (RG-5): the bound is passed between accept and fill; the order is dropped.
        let r = rig("100000").await;
        tick_at(&r, "100", 1000, 0).await;
        r.ex.accept(&intent(1, Side::Buy, 5, OrderKind::Market, Product::Cnc))
            .await
            .unwrap();
        plant_full_pool(&r);
        let (lines, cash, charges, entries, _, cnc, mis) = state(&r).await;
        let o = tick_at(&r, "100", 1000, 1).await;
        assert_eq!((o.fills.len(), o.rejected.len()), (0, 1));
        assert_eq!(
            o.rejected[0].1,
            ExecError::InvalidInput("over a ledger replay bound")
        );
        assert_eq!(
            state(&r).await,
            (lines, cash, charges, entries, 0, cnc, mis)
        );
        let dropped = audited(&r, "paper_order_dropped");
        assert_eq!(dropped.len(), 1);
        assert!(
            dropped[0].contains("\"reason\":\"replay_bound\""),
            "{}",
            dropped[0]
        );
        // RISK-286-1: the row names which bound fired, as fixed text.
        assert!(
            dropped[0].contains("\"fault\":\"pool_too_large\""),
            "{}",
            dropped[0]
        );
    }

    /// RG-11 / D2: the session's lines do not replay (a trade line with no charge and no fill),
    /// so the square-off sell is refused as a ledger error, audited once, and kept with the alarm.
    #[tokio::test]
    async fn auto_square_off_refused_when_session_does_not_replay() {
        let r = rig("100000").await;
        open_mis_and_reach_square_off(&r).await;
        lock(&r.ledger.epochs)[0].push(line(1, "buy", "-5"));
        let before = state(&r).await;
        let mut w = crate::watch::SquareOffWatch::default();
        for s in 1..3 {
            let o = r.ex.on_tick(&so_tick(&r, s)).await;
            assert_eq!((o.fills.len(), o.blocked_square_offs.len()), (0, 1));
            assert_eq!(o.blocked_square_offs[0].1, ExecError::Storage);
            w.on_tick(&o);
            assert_eq!(w.outstanding(), 1);
            assert_eq!(state(&r).await, before);
        }
        assert_eq!(before.6, 10);
        let failed = audited(&r, "auto_square_off_failed");
        assert_eq!(failed.len(), 1);
        assert!(
            failed[0].contains("\"reason\":\"ledger_error\""),
            "{}",
            failed[0]
        );
        assert!(!failed[0].contains("\"fault\""), "{}", failed[0]);
    }

    /// RG-11 / TL (3): the book holds 10 but the ledger pool only 4, so replay refuses the
    /// square-off sell (`SellAboveHeld`): refused, audited as `replay_bound`, kept with the alarm.
    #[tokio::test]
    async fn auto_square_off_refused_when_sell_passes_the_ledger_pool() {
        let r = rig("100000").await;
        open_mis_and_reach_square_off(&r).await;
        let held = |r: &Rig| {
            let g = lock(&r.ledger.epochs);
            g[0].iter()
                .filter_map(|e| e.fill.as_ref().map(|f| f.qty))
                .sum::<u32>()
        };
        assert_eq!(held(&r), 10);
        if let Some(f) = lock(&r.ledger.epochs)[0][2].fill.as_mut() {
            f.qty = 4;
        }
        assert_eq!(held(&r), 4);
        let sell = FillBooking {
            ref_id: 77,
            symbol: "ABC".into(),
            is_buy: false,
            qty: 10,
            price: d("100"),
            product: "mis".into(),
            held_qty: 10,
        };
        let fault = AccountError::ReplayBound(LineFault::Pool(PoolError::SellAboveHeld));
        assert_eq!(r.ex.account.check_funds(&sell).await, Err(fault));
        let before = state(&r).await;
        let mut w = crate::watch::SquareOffWatch::default();
        let o = r.ex.on_tick(&so_tick(&r, 1)).await;
        assert_eq!((o.fills.len(), o.blocked_square_offs.len()), (0, 1));
        assert_eq!(o.blocked_square_offs[0].1, map_account(fault));
        w.on_tick(&o);
        assert_eq!(w.outstanding(), 1);
        assert_eq!(state(&r).await, before);
        assert_eq!(before.6, 10);
        let failed = audited(&r, "auto_square_off_failed");
        assert_eq!(failed.len(), 1);
        assert!(
            failed[0].contains("\"reason\":\"replay_bound\""),
            "{}",
            failed[0]
        );
        // RISK-286-1: which bound fired, fixed text; no amount or actor in the row.
        assert!(
            failed[0].contains("\"fault\":\"sell_above_held\""),
            "{}",
            failed[0]
        );
    }

    /// AC-119: an exit-only spec serves only a reduce_only sell.
    mod exit_only;
    /// AC-26, AC-51: the P17 line cap and the working-order limit.
    mod line_cap;
    /// AC-65: restored carry without a spec; a carried symbol's working MIS orders.
    mod seed;
    /// AC-76 (a): an MIS sell with nothing held is refused naming the rule.
    mod sell_first;
    /// AC-97: a stale spec serves only a `reduce_only` sell.
    mod stale;
}
