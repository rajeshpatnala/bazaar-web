//! The outcome engine (F10 AC-75): checks an outcome against its order row, books a fill's
//! increment in the paper ledger first and moves the row second, and holds what failed or timed
//! out in a bounded set that `retry` replays. Only the pipeline actor owns it; each refusal it
//! answers is audited through `audit_refusal`.

use std::collections::{BTreeSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use bazaar_core::ports::LEDGER_BLOCK_RELEASE_ACTOR;
use bazaar_core::ports::{
    AuditDraft, AuditRepo, ChainFn, LEDGER_BLOCK_RELEASED_KIND, LedgerBlockRepo, OrderRepo,
    RepoError,
};
use chrono::DateTime;
use chrono_tz::Tz;
use tokio::time::timeout;

use super::{
    ALARM_FILL_ON_TERMINAL_ROW, ALARM_LEDGER_BLOCK_UNREADABLE, ALARM_LEDGER_BLOCK_UNSAVED,
    ALARM_LEDGER_REFUSED, ALARM_ORDER_ROW_PENDING, ALARM_OUTCOME_AUDIT_UNSAVED,
    ALARM_OUTCOME_NO_ORDER_ROW, ALARM_OUTCOME_ON_UNKNOWN_ROW, ALARM_OUTCOME_ON_UNSENT_ROW,
    ALARM_OUTCOME_UNLIKE_ROW, ALARM_OVERFILL_REFUSED, ALARM_SYNTHETIC_ID_HAS_ROW, FillLedger,
    FillLine, LedgerFault, OrderOutcome, OutcomeError, OutcomeKind, OutcomeResult,
    ReleaseRefusal,
};
use crate::approval::Track;
use crate::audit::chain_hash;
use crate::state::{ExecEvent, OrderState};
use crate::types::{IntentId, OrderIntent, Side};

type Answer = Result<OutcomeResult, OutcomeError>;

/// Writes one block event (order id, rule code, ns): `LedgerBlockRepo::raise` behind a box.
type RaiseFn = Box<
    dyn Fn(u128, &'static str, i64) -> Pin<Box<dyn Future<Output = Result<(), RepoError>> + Send>>
        + Send
        + Sync,
>;

/// Appends one audit row: `AuditRepo::append` (with `chain_hash`) behind a box.
type AuditFn = Box<
    dyn Fn(AuditDraft) -> Pin<Box<dyn Future<Output = Result<(), RepoError>> + Send>> + Send + Sync,
>;

/// Outcome engine. Alarms other than `ALARM_ORDER_ROW_PENDING` and a derived
/// `ALARM_LEDGER_BLOCK_UNSAVED` stay up once raised: the engine has no clear path
/// (`ALARM_LEDGER_REFUSED` is lowered only by the owner's release, once the store has saved it).
/// That alarm, and so the block on new buys, goes up with one raise for a ledger refusal and for
/// each mismatch (AC-87): an outcome unlike its row, a fill on a terminal row, no order row.
pub(crate) struct Outcomes {
    ledger: Arc<dyn FillLedger>,
    /// Held-set bound, from `execution.pending_outcomes_max`.
    max: usize,
    /// Bound of every ledger, row and block call, from the pipeline's io timeout.
    io: Duration,
    /// The durable ledger-refused block; every raise is tried here before the outcome is answered.
    raise: RaiseFn,
    /// The same block, for the owner's release only (AC-82), called only in `release`.
    block: Box<dyn BlockRelease>,
    /// Writer of `outcome_refused` rows; `None` (never set) fails closed in `audit_refusal`.
    audit: Option<AuditFn>,
    /// Held outcomes in arrival order, each with its own `send_epoch`.
    held: VecDeque<OrderOutcome>,
    /// Orders with an outcome refused `PendingFull`, each with that outcome's kind: their other
    /// outcomes answer `PendingFull` until it is re-delivered and answered (bounded by `max`).
    marks: VecDeque<(IntentId, OutcomeKind)>,
    /// Block raises not yet saved (order id, rule code, original ns), oldest first (AC-79): the
    /// first `max` plus one overflow slot holding the latest. Non-empty = `..._UNSAVED` up.
    unsaved: VecDeque<(u128, &'static str, i64)>,
    alarms: BTreeSet<&'static str>,
}

impl Outcomes {
    /// The only constructor: reads the durable block first (AC-78 b). A stored refusal raises
    /// `ALARM_LEDGER_REFUSED`; a read that fails or passes `io` fails closed with both alarms.
    pub(crate) async fn open<B: LedgerBlockRepo + 'static>(
        ledger: Arc<dyn FillLedger>,
        max: usize,
        io: Duration,
        block: Arc<B>,
    ) -> Self {
        let alarms = match timeout(io, block.get()).await {
            Ok(Ok(false)) => BTreeSet::new(),
            Ok(Ok(true)) => BTreeSet::from([ALARM_LEDGER_REFUSED]),
            _ => BTreeSet::from([ALARM_LEDGER_REFUSED, ALARM_LEDGER_BLOCK_UNREADABLE]),
        };
        let up = Arc::clone(&block);
        let raise: RaiseFn = Box::new(move |id, rule, at_ns| {
            let block = Arc::clone(&up);
            Box::pin(async move { block.raise(id, rule, at_ns).await })
        });
        Self {
            ledger,
            max,
            io,
            raise,
            block: Box::new(block),
            audit: None,
            held: VecDeque::new(),
            marks: VecDeque::new(),
            unsaved: VecDeque::new(),
            alarms,
        }
    }

    /// Sets the store `audit_refusal` writes to (a setter: `open` stays the only constructor).
    pub(crate) fn set_audit<A: AuditRepo + 'static>(&mut self, audit: Arc<A>) {
        self.audit = Some(Box::new(move |draft| {
            let audit = Arc::clone(&audit);
            Box::pin(async move { audit.append(draft, chain_hash).await.map(drop) })
        }));
    }

    /// Writes one `outcome_refused` row (order id and fixed rule code) for an `Err` answer, under
    /// `io`. No writer, a failed write or one past `io` raises `ALARM_OUTCOME_AUDIT_UNSAVED`; the
    /// answer never changes.
    pub(crate) async fn audit_refusal(&mut self, id: IntentId, answer: &Answer, now: DateTime<Tz>) {
        let Err(e) = answer else { return };
        let draft = AuditDraft {
            ts_ist_rfc3339: now.to_rfc3339(),
            actor: "pipeline".into(),
            kind: "outcome_refused".into(),
            payload: serde_json::json!({ "order_id": id.0.to_string(), "code": rule_code(e) })
                .to_string(),
        };
        let saved = match &self.audit {
            Some(write) => matches!(timeout(self.io, write(draft)).await, Ok(Ok(()))),
            None => false,
        };
        if !saved {
            self.alarms.insert(ALARM_OUTCOME_AUDIT_UNSAVED);
        }
    }

    /// Alarm codes now up: sticky ones and UNSAVED sorted, then `ALARM_ORDER_ROW_PENDING`.
    pub(crate) fn alarm_codes(&self) -> Vec<&'static str> {
        let pending =
            (!self.held.is_empty() || !self.marks.is_empty()).then_some(ALARM_ORDER_ROW_PENDING);
        let unsaved = (!self.unsaved.is_empty()).then_some(ALARM_LEDGER_BLOCK_UNSAVED);
        let all: BTreeSet<_> = self.alarms.iter().copied().chain(unsaved).collect();
        all.into_iter().chain(pending).collect()
    }

    /// AC-82: the owner's release of the ledger-refused block, through the newest raise id the
    /// owner saw. Refused before any store call while a raise is unsaved or the block was
    /// unreadable; `ALARM_LEDGER_REFUSED` is lowered only once the store saved the release and
    /// its audit row under `io`. The reason's text is never logged.
    pub(crate) async fn release(
        &mut self,
        reason: &str,
        through_id: i64,
        now: DateTime<Tz>,
    ) -> Result<(), OutcomeError> {
        let refused = |why| Err(OutcomeError::ReleaseRefused { reason: why });
        let up = self.alarm_codes();
        if up.contains(&ALARM_LEDGER_BLOCK_UNSAVED) {
            return refused(ReleaseRefusal::BlockUnsaved);
        }
        if up.contains(&ALARM_LEDGER_BLOCK_UNREADABLE) {
            return refused(ReleaseRefusal::BlockUnreadable);
        }
        let Some(at_ns) = now.timestamp_nanos_opt() else {
            return refused(ReleaseRefusal::StoreFailed);
        };
        let draft = AuditDraft {
            ts_ist_rfc3339: now.to_rfc3339(),
            actor: LEDGER_BLOCK_RELEASE_ACTOR.into(),
            kind: LEDGER_BLOCK_RELEASED_KIND.into(),
            payload: serde_json::json!({ "through_id": through_id, "reason": reason }).to_string(),
        };
        let write = self.block.release(
            LEDGER_BLOCK_RELEASE_ACTOR,
            reason.to_owned(),
            through_id,
            at_ns,
            draft,
            chain_hash,
        );
        let why = match timeout(self.io, write).await {
            Ok(Ok(())) => {
                self.alarms.remove(ALARM_LEDGER_REFUSED);
                tracing::info!(through_id, "ledger block released by the owner");
                return Ok(());
            }
            Ok(Err(RepoError::Conflict)) => ReleaseRefusal::StaleView,
            Ok(Err(RepoError::InvalidArgument(field))) => ReleaseRefusal::BadInput(field),
            Ok(Err(_)) | Err(_) => ReleaseRefusal::StoreFailed,
        };
        tracing::warn!(through_id, ?why, "ledger block release refused");
        refused(why)
    }

    /// AC-77: new buys are refused while `ALARM_LEDGER_REFUSED` is up (the only alarm read).
    pub(crate) fn buys_blocked(&self) -> bool {
        self.alarms.contains(ALARM_LEDGER_REFUSED)
    }

    /// Take one outcome, then re-attempt the unsaved block raises (AC-79).
    pub(crate) async fn apply<O: OrderRepo>(
        &mut self,
        orders: &O,
        outcome: OrderOutcome,
        now: DateTime<Tz>,
    ) -> Answer {
        let answer = self.take(orders, outcome, now).await;
        self.flush().await;
        answer
    }

    /// An outcome of an order with held entries queues behind them; one of a marked order
    /// answers `PendingFull` unless it is the refused outcome re-delivered.
    async fn take<O: OrderRepo>(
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
    /// stuck entry holds back only later entries of its own order. Then re-attempt the unsaved
    /// block raises (AC-79).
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
        self.flush().await;
        answered
    }

    /// One outcome through `check`; a ledger refusal or a mismatch (`check` itself queues the one
    /// with no order row) is queued for the block at `now` and written (`flush`) before `apply`
    /// or `retry` answers. No other refusal blocks buys (AC-87).
    async fn step<O: OrderRepo>(
        &mut self,
        orders: &O,
        o: &OrderOutcome,
        now: DateTime<Tz>,
        room: bool,
        behind: bool,
    ) -> Answer {
        let answer = self.check(orders, o, now, room, behind).await;
        let rule = match answer {
            Err(OutcomeError::LedgerRefused { rule }) => rule.code(),
            Err(OutcomeError::OutcomeUnlikeRow { .. }) => ALARM_OUTCOME_UNLIKE_ROW,
            Err(OutcomeError::FillOnTerminalRow { .. }) => ALARM_FILL_ON_TERMINAL_ROW,
            _ => return answer,
        };
        self.queue_block(o.intent_id, rule, now);
        answer
    }

    /// Blocks new buys and queues a raise (`rule`: a fixed code) with its own time. Past `max` the
    /// overflow slot keeps the latest raise; a time with no ns form can never be written, so
    /// `ALARM_LEDGER_BLOCK_UNSAVED` stays up.
    fn queue_block(&mut self, id: IntentId, rule: &'static str, now: DateTime<Tz>) {
        self.alarms.insert(ALARM_LEDGER_REFUSED);
        let Some(at_ns) = now.timestamp_nanos_opt() else {
            self.alarms.insert(ALARM_LEDGER_BLOCK_UNSAVED);
            return;
        };
        let raise = (id.0, rule, at_ns);
        let full = self.unsaved.len() > self.max;
        if let Some(last) = self.unsaved.back_mut().filter(|_| full) {
            *last = raise;
        } else {
            self.unsaved.push_back(raise);
        }
    }

    /// Writes the unsaved raises oldest first, one store call under `io` each; the first that
    /// fails or passes `io` stops the pass (one stall at most). A raise leaves only once saved.
    async fn flush(&mut self) {
        while let Some(&(id, rule, at_ns)) = self.unsaved.front() {
            let write = (self.raise)(id, rule, at_ns);
            if !matches!(timeout(self.io, write).await, Ok(Ok(()))) {
                return;
            }
            self.unsaved.pop_front();
        }
    }

    /// Checks (all before the ledger), then `book`, then the row. `room`: a hold is possible;
    /// `behind`: earlier entries of this order are held.
    async fn check<O: OrderRepo>(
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
                self.queue_block(id, ALARM_OUTCOME_NO_ORDER_ROW, now);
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

/// A refusal's audit `code`: a fixed code per error, never its `Display` or `Debug`.
///
/// | `OutcomeError` | `code` |
/// |---|---|
/// | `NotSent` | `not_sent` (its alarm is `outcome_on_unsent_row`) |
/// | `PendingFull` | `pending_full` (no alarm of its own) |
/// | `Overfill` | `overfill_refused` |
/// | `SyntheticIdHasRow` | `synthetic_id_has_row` |
/// | `OutcomeUnlikeRow` | `outcome_unlike_row` |
/// | `FillOnTerminalRow` | `fill_on_terminal_row` |
/// | `LedgerRefused { rule }` | `ledger_refused:<LedgerRefusal::code()>`, e.g. `ledger_refused:no_position` |
/// | `ReleaseRefused` | `release_refused` (an owner action, not an outcome) |
fn rule_code(e: &OutcomeError) -> String {
    let code = match e {
        OutcomeError::NotSent { .. } => "not_sent",
        OutcomeError::PendingFull { .. } => "pending_full",
        OutcomeError::Overfill => ALARM_OVERFILL_REFUSED,
        OutcomeError::SyntheticIdHasRow { .. } => ALARM_SYNTHETIC_ID_HAS_ROW,
        OutcomeError::OutcomeUnlikeRow { .. } => ALARM_OUTCOME_UNLIKE_ROW,
        OutcomeError::FillOnTerminalRow { .. } => ALARM_FILL_ON_TERMINAL_ROW,
        OutcomeError::ReleaseRefused { .. } => "release_refused",
        OutcomeError::LedgerRefused { rule } => {
            return format!("{ALARM_LEDGER_REFUSED}:{}", rule.code());
        }
    };
    code.to_owned()
}

type ReleaseFuture = Pin<Box<dyn Future<Output = Result<(), RepoError>> + Send>>;

/// `LedgerBlockRepo::release` with owned inputs, as a trait object (that trait is not
/// dyn-compatible); only `Outcomes::release` calls it.
trait BlockRelease: Send + Sync {
    fn release(
        &self,
        actor: &'static str,
        reason: String,
        through_id: i64,
        at_ns: i64,
        draft: AuditDraft,
        chain: ChainFn,
    ) -> ReleaseFuture;
}

impl<B: LedgerBlockRepo + 'static> BlockRelease for Arc<B> {
    fn release(
        &self,
        actor: &'static str,
        reason: String,
        through_id: i64,
        at_ns: i64,
        draft: AuditDraft,
        chain: ChainFn,
    ) -> ReleaseFuture {
        let block = Arc::clone(self);
        Box::pin(async move {
            LedgerBlockRepo::release(&*block, actor, &reason, through_id, at_ns, &draft, chain)
                .await
        })
    }
}

#[cfg(test)]
impl Outcomes {
    pub(crate) fn held_len(&self) -> usize {
        self.held.len()
    }
}
