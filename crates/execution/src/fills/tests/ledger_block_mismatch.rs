//! AC-87, engine part: a mismatched trade result (unlike its row, a fill on a terminal row, no
//! order row) also raises the ledger block through the unsaved list of AC-86; nothing else does.
//! The developer adds `mod ledger_block_mismatch;` beside `mod ledger_block_unsaved;` in the
//! `fills.rs` test module. Uses only names that exist today; real time, as there.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::SeqCst};
use std::time::Duration;

use bazaar_core::ports::{ChainFn, LEDGER_BLOCK_RELEASE_ACTOR};
use chrono::{DateTime, Duration as Span};
use chrono_tz::Tz;

use super::*;
use crate::fills::ReleaseRefusal;
use crate::fills::outcomes::Outcomes;
use crate::pipeline::fakes::{intent, start as t0};

const IO: Duration = Duration::from_millis(100);
const PRICE: Decimal = Decimal::from_parts(5025, 0, 0, false, 2);
type Raise = (u128, String, i64);
type Answer = Result<OutcomeResult, OutcomeError>;

/// Books lines; `qty_down` answers `Unavailable`, `qty_hang` never returns, `refuse` makes `book`
/// refuse `NoPosition`, `extra` is added to every booked quantity.
#[derive(Default)]
struct Led {
    lines: Mutex<Vec<FillLine>>,
    qty_down: AtomicBool,
    qty_hang: AtomicBool,
    refuse: AtomicBool,
    extra: AtomicU32,
}

impl FillLedger for Led {
    fn booked_qty(&self, id: u128) -> LedgerFut<'_, u32> {
        Box::pin(async move {
            if self.qty_hang.load(SeqCst) {
                std::future::pending::<()>().await;
            }
            if self.qty_down.load(SeqCst) {
                return Err(LedgerFault::Unavailable);
            }
            let lines = self.lines.lock().unwrap();
            let booked: u32 = lines.iter().filter(|l| l.ref_id == id).map(|l| l.qty).sum();
            Ok(booked + self.extra.load(SeqCst))
        })
    }
    fn book(&self, line: FillLine) -> LedgerFut<'_, ()> {
        if self.refuse.load(SeqCst) {
            let no = LedgerFault::Refused(LedgerRefusal::NoPosition);
            return Box::pin(async move { Err(no) });
        }
        self.lines.lock().unwrap().push(line);
        Box::pin(async { Ok(()) })
    }
}

/// Block store: `raise` errs while `down` and hangs past `io` while `hang`; logs every raise and
/// release call.
#[derive(Default)]
struct Block {
    down: AtomicBool,
    hang: AtomicBool,
    calls: Mutex<Vec<Raise>>,
    saved: Mutex<Vec<Raise>>,
    releases: Mutex<u32>,
}

#[expect(clippy::unused_async_trait_impl, reason = "nothing to await")]
impl LedgerBlockRepo for Block {
    async fn get(&self) -> Result<bool, RepoError> {
        Ok(false)
    }
    async fn raise(&self, id: u128, rule: &str, at_ns: i64) -> Result<(), RepoError> {
        let ev = (id, rule.to_owned(), at_ns);
        self.calls.lock().unwrap().push(ev.clone());
        if self.down.load(SeqCst) {
            return Err(RepoError::Unavailable);
        }
        if self.hang.load(SeqCst) {
            std::future::pending::<()>().await;
        }
        self.saved.lock().unwrap().push(ev);
        Ok(())
    }
    async fn release(
        &self,
        _: &str,
        _: &str,
        _: i64,
        _: i64,
        _: &AuditDraft,
        _: ChainFn,
    ) -> Result<(), RepoError> {
        *self.releases.lock().unwrap() += 1;
        Ok(())
    }
}

const READ_OK: u8 = 0;
const READ_ERR: u8 = 1;
const READ_HANG: u8 = 2;

/// `MemOrders` whose row read fails (`READ_ERR`) or never returns (`READ_HANG`) on switch.
#[derive(Default)]
struct Orders {
    mem: MemOrders,
    read: AtomicU8,
}

impl OrderRepo for Orders {
    async fn insert(&self, o: OrderRecord, a: AuditDraft, c: ChainFn) -> Result<(), RepoError> {
        self.mem.insert(o, a, c).await
    }
    async fn get(&self, id: u128) -> Result<Option<OrderRecord>, RepoError> {
        match self.read.load(SeqCst) {
            READ_ERR => return Err(RepoError::Unavailable),
            READ_HANG => std::future::pending::<()>().await,
            _ => {}
        }
        self.mem.get(id).await
    }
    async fn advance(
        &self,
        id: u128,
        version: u32,
        state: String,
        event: String,
        audit: AuditDraft,
        chain: ChainFn,
    ) -> Result<u32, RepoError> {
        self.mem
            .advance(id, version, state, event, audit, chain)
            .await
    }
    async fn list_in_state(&self, s: &str, limit: u32) -> Result<Vec<OrderRecord>, RepoError> {
        self.mem.list_in_state(s, limit).await
    }
}

/// Stores order `id` (a 2-share ABC MIS buy) in `state`.
async fn row(orders: &Orders, id: u128, state: &str) {
    let rec = OrderRecord {
        intent_id: id,
        version: 0,
        state: state.into(),
        payload: intent(id, false).to_payload(),
    };
    let (ts_ist_rfc3339, actor, kind, payload) = Default::default();
    let draft = AuditDraft {
        ts_ist_rfc3339,
        actor,
        kind,
        payload,
    };
    orders
        .insert(rec, draft, crate::audit::chain_hash)
        .await
        .unwrap();
}

fn fill(id: u128, cumulative_qty: u32) -> OrderOutcome {
    OrderOutcome {
        intent_id: IntentId(id),
        kind: OutcomeKind::Fill { cumulative_qty },
        symbol: "ABC".into(),
        is_buy: true,
        product: Product::Mis,
        price: PRICE,
        synthetic_square_off: false,
        send_epoch: 2,
    }
}

fn at(secs: i64) -> DateTime<Tz> {
    t0() + Span::seconds(secs)
}

fn ns(secs: i64) -> i64 {
    at(secs).timestamp_nanos_opt().unwrap()
}

/// One of the three mismatches AC-87 names: the row to store (if any), the outcome and what the
/// engine must answer, alarm and store as the block's rule.
struct Mismatch {
    name: &'static str,
    row: Option<&'static str>,
    outcome: OrderOutcome,
    answer: Answer,
    alarm: &'static str,
    rule: &'static str,
}

/// Every way into the three cases: each unlike field, each terminal state, and no row.
fn mismatches(id: u128) -> Vec<Mismatch> {
    let unlike = |name, change: fn(&mut OrderOutcome)| {
        let mut outcome = fill(id, 1);
        change(&mut outcome);
        Mismatch {
            name,
            row: Some("sent"),
            outcome,
            answer: Err(OutcomeError::OutcomeUnlikeRow { id }),
            alarm: ALARM_OUTCOME_UNLIKE_ROW,
            rule: "outcome_unlike_row",
        }
    };
    let terminal = |name, label, state| Mismatch {
        name,
        row: Some(label),
        outcome: fill(id, 1),
        answer: Err(OutcomeError::FillOnTerminalRow { state }),
        alarm: ALARM_FILL_ON_TERMINAL_ROW,
        rule: "fill_on_terminal_row",
    };
    let no_row = |name, kind| Mismatch {
        name,
        row: None,
        outcome: OrderOutcome {
            kind,
            ..fill(id, 1)
        },
        answer: Ok(OutcomeResult::NoOp),
        alarm: ALARM_OUTCOME_NO_ORDER_ROW,
        rule: "outcome_no_order_row",
    };
    vec![
        unlike("symbol", |o| o.symbol = "XYZ".into()),
        unlike("side", |o| o.is_buy = false),
        unlike("product", |o| o.product = Product::Cnc),
        unlike("non-fill", |o| {
            o.kind = OutcomeKind::Reject;
            o.symbol = "XYZ".into();
        }),
        terminal("filled", "filled", OrderState::Filled),
        terminal("rejected", "rejected", OrderState::Rejected),
        terminal("cancelled", "cancelled", OrderState::Cancelled),
        no_row("no row, fill", OutcomeKind::Fill { cumulative_qty: 1 }),
        no_row("no row, reject", OutcomeKind::Reject),
        no_row("no row, square-off cancel", OutcomeKind::SquareOffCancel),
        no_row("no row, expiry", OutcomeKind::Expiry),
    ]
}

/// The whole alarm set: `ledger_refused` plus the given codes.
fn with_refused(codes: &[&'static str]) -> Vec<&'static str> {
    let mut v: Vec<&str> = codes.to_vec();
    v.push(ALARM_LEDGER_REFUSED);
    v.sort_unstable();
    v
}

async fn engine(max: usize) -> (Orders, Arc<Led>, Arc<Block>, Outcomes) {
    let (led, block) = (Arc::<Led>::default(), Arc::<Block>::default());
    let o = Outcomes::open(led.clone(), max, IO, block.clone()).await;
    (Orders::default(), led, block, o)
}

/// `apply` raises one block for every mismatch, with its answer and own alarm unchanged, nothing
/// booked and the row not moved.
#[tokio::test]
async fn ac87_every_mismatch_raises_one_block_and_books_nothing() {
    for m in mismatches(1) {
        let (orders, led, block, mut o) = engine(4).await;
        if let Some(state) = m.row {
            row(&orders, 1, state).await;
        }
        let before = orders.get(1).await.unwrap().map(|r| (r.version, r.state));
        assert!(!o.buys_blocked(), "{}", m.name);
        assert_eq!(
            o.apply(&orders, m.outcome, at(7)).await,
            m.answer,
            "{}",
            m.name
        );
        assert_eq!(o.alarm_codes(), with_refused(&[m.alarm]), "{}", m.name);
        assert!(o.buys_blocked(), "{}", m.name);
        let want: Vec<Raise> = vec![(1, m.rule.into(), ns(7))];
        assert_eq!(*block.saved.lock().unwrap(), want, "{}", m.name);
        assert!(led.lines.lock().unwrap().is_empty(), "{}", m.name);
        let after = orders.get(1).await.unwrap().map(|r| (r.version, r.state));
        assert_eq!(after, before, "{}", m.name);
    }
}

/// The raise is not wired into `apply` only: an outcome held on a failed row read and answered by
/// `retry` raises once, with the `Clock` time of the refusal (the retry), not of the first try.
#[tokio::test]
async fn ac87_mismatch_answered_by_retry_raises_too() {
    for m in mismatches(1) {
        let (orders, _led, block, mut o) = engine(4).await;
        if let Some(state) = m.row {
            row(&orders, 1, state).await;
        }
        orders.read.store(READ_ERR, SeqCst);
        let held = o.apply(&orders, m.outcome, at(1)).await;
        assert_eq!(held, Ok(OutcomeResult::Pending), "{}", m.name);
        orders.read.store(READ_OK, SeqCst);
        let got = o.retry(&orders, at(3600)).await;
        assert_eq!(got, vec![(IntentId(1), m.answer)], "{}", m.name);
        assert_eq!(o.alarm_codes(), with_refused(&[m.alarm]), "{}", m.name);
        let want: Vec<Raise> = vec![(1, m.rule.into(), ns(3600))];
        assert_eq!(*block.calls.lock().unwrap(), want, "{}", m.name);
    }
}

/// A row read that fails or passes `io` is a hold, never "no matching order": no raise.
#[tokio::test]
async fn no_order_row_read_timeout_holds_and_does_not_block() {
    for fault in [READ_ERR, READ_HANG] {
        let (orders, _led, block, mut o) = engine(4).await;
        orders.read.store(fault, SeqCst);
        let got = o.apply(&orders, fill(9, 1), at(1)).await;
        assert_eq!(got, Ok(OutcomeResult::Pending), "fault {fault}");
        assert_eq!(o.retry(&orders, at(2)).await, [], "fault {fault}");
        assert_eq!(o.alarm_codes(), vec![ALARM_ORDER_ROW_PENDING]);
        assert!(!o.buys_blocked(), "fault {fault}");
        assert!(block.calls.lock().unwrap().is_empty(), "fault {fault}");

        // No room: one fill held on a down ledger, then the unreadable row of another order.
        let (orders, led, block, mut o) = engine(1).await;
        row(&orders, 1, "sent").await;
        led.qty_down.store(true, SeqCst);
        assert_eq!(
            o.apply(&orders, fill(1, 1), at(1)).await,
            Ok(OutcomeResult::Pending)
        );
        orders.read.store(fault, SeqCst);
        let full = o.apply(&orders, fill(9, 1), at(2)).await;
        assert_eq!(full, Err(OutcomeError::PendingFull { max: 1 }), "{fault}");
        assert!(!o.buys_blocked(), "full, fault {fault}");
        assert!(block.calls.lock().unwrap().is_empty(), "full, {fault}");
    }
}

/// The flag decides, never the id: the same id unflagged right after does block.
#[tokio::test]
async fn synthetic_square_off_without_row_does_not_block() {
    for kind in [
        OutcomeKind::Fill { cumulative_qty: 1 },
        OutcomeKind::SquareOffCancel,
    ] {
        let (orders, led, block, mut o) = engine(4).await;
        let plain = OrderOutcome { kind, ..fill(9, 1) };
        let mut square_off = plain.clone();
        square_off.synthetic_square_off = true;
        let got = o.apply(&orders, square_off, at(1)).await;
        assert_eq!(got, Ok(OutcomeResult::NoOp), "{kind:?}");
        assert!(o.alarm_codes().is_empty(), "{:?}", o.alarm_codes());
        assert!(!o.buys_blocked(), "{kind:?}");
        assert!(block.calls.lock().unwrap().is_empty(), "{kind:?}");
        assert!(led.lines.lock().unwrap().is_empty(), "{kind:?}");
        let got = o.apply(&orders, plain, at(2)).await;
        assert_eq!(got, Ok(OutcomeResult::NoOp), "{kind:?}");
        assert!(o.buys_blocked(), "{kind:?}");
    }
}

/// AC-86 for a mismatch raise: a failed or stalled block write keeps REFUSED and UNSAVED up and the release
/// refused; the re-attempt keeps order id, rule and original time although the `Clock` moved.
#[tokio::test]
async fn mismatch_block_write_failure_keeps_unsaved_up() {
    for (stall, m) in [false, true]
        .into_iter()
        .flat_map(|stall| mismatches(1).into_iter().map(move |m| (stall, m)))
    {
        let (orders, _led, block, mut o) = engine(4).await;
        if let Some(state) = m.row {
            row(&orders, 1, state).await;
        }
        let fault = if stall { &block.hang } else { &block.down };
        fault.store(true, SeqCst);
        assert_eq!(
            o.apply(&orders, m.outcome, at(7)).await,
            m.answer,
            "{}",
            m.name
        );
        let up = with_refused(&[m.alarm, ALARM_LEDGER_BLOCK_UNSAVED]);
        assert_eq!(o.alarm_codes(), up, "{}", m.name);
        assert!(o.buys_blocked(), "{}", m.name);
        let refused = Err(OutcomeError::ReleaseRefused {
            reason: ReleaseRefusal::BlockUnsaved,
        });
        assert_eq!(o.release("seen", 1, at(8)).await, refused, "{}", m.name);
        assert_eq!(*block.releases.lock().unwrap(), 0, "{}", m.name);
        assert_eq!(LEDGER_BLOCK_RELEASE_ACTOR, "owner");
        assert_eq!(o.retry(&orders, at(3600)).await, [], "{}", m.name);
        assert_eq!(o.alarm_codes(), up, "a failed re-attempt lowers nothing");
        fault.store(false, SeqCst);
        assert_eq!(o.retry(&orders, at(7200)).await, [], "{}", m.name);
        let first: Raise = (1, m.rule.into(), ns(7));
        assert_eq!(
            *block.saved.lock().unwrap(),
            vec![first.clone()],
            "{}",
            m.name
        );
        assert_eq!(*block.calls.lock().unwrap(), vec![first; 3], "{}", m.name);
        assert_eq!(o.alarm_codes(), with_refused(&[m.alarm]), "{}", m.name);
    }
}

/// Mismatch raises share AC-86's bound with each other and with ledger refusals (max 1): the
/// first is kept, the overflow slot holds the latest, each saved with its own code and time.
#[tokio::test]
async fn ac87_mismatch_raises_share_the_unsaved_bound() {
    for ledger_last in [false, true] {
        let (orders, led, block, mut o) = engine(1).await;
        row(&orders, 1, "sent").await;
        row(&orders, 2, "filled").await;
        row(&orders, 4, "sent").await;
        block.hang.store(true, SeqCst);
        let mut unlike = fill(1, 1);
        unlike.symbol = "XYZ".into();
        assert!(o.apply(&orders, unlike, at(1)).await.is_err());
        assert!(o.apply(&orders, fill(2, 1), at(2)).await.is_err());
        let got = o.apply(&orders, fill(3, 1), at(3)).await;
        assert_eq!(got, Ok(OutcomeResult::NoOp));
        let last: Raise = if ledger_last {
            led.refuse.store(true, SeqCst);
            assert!(o.apply(&orders, fill(4, 1), at(4)).await.is_err());
            (4, "no_position".into(), ns(4))
        } else {
            (3, "outcome_no_order_row".into(), ns(3))
        };
        assert!(o.alarm_codes().contains(&ALARM_LEDGER_BLOCK_UNSAVED));
        block.hang.store(false, SeqCst);
        o.retry(&orders, at(9000)).await;
        let first: Raise = (1, "outcome_unlike_row".into(), ns(1));
        assert_eq!(*block.saved.lock().unwrap(), vec![first, last]);
        assert!(!o.alarm_codes().contains(&ALARM_LEDGER_BLOCK_UNSAVED));
        assert!(o.buys_blocked());
    }
}

/// A full held set does not swallow a mismatch (the checks come before the hold); a failed row
/// read with no room is `PendingFull` and raises nothing.
#[tokio::test]
async fn ac87_full_held_set_still_raises() {
    for m in mismatches(2) {
        let (orders, led, block, mut o) = engine(1).await;
        row(&orders, 1, "sent").await;
        if let Some(state) = m.row {
            row(&orders, 2, state).await;
        }
        led.qty_down.store(true, SeqCst);
        let held = o.apply(&orders, fill(1, 1), at(1)).await;
        assert_eq!(held, Ok(OutcomeResult::Pending));
        orders.read.store(READ_ERR, SeqCst);
        let full = o.apply(&orders, fill(3, 1), at(2)).await;
        assert_eq!(
            full,
            Err(OutcomeError::PendingFull { max: 1 }),
            "{}",
            m.name
        );
        assert!(!o.buys_blocked(), "{}", m.name);
        assert!(block.calls.lock().unwrap().is_empty(), "{}", m.name);
        orders.read.store(READ_OK, SeqCst);
        // A fill on a terminal row needs the booked quantity to be judged.
        led.qty_down.store(false, SeqCst);
        let got = o.apply(&orders, m.outcome, at(3)).await;
        assert_eq!(got, m.answer, "{}", m.name);
        let want: Vec<Raise> = vec![(2, m.rule.into(), ns(3))];
        assert_eq!(*block.saved.lock().unwrap(), want, "{}", m.name);
    }
}

/// Q347 named three cases only: every other refusal, and the unknown row, leaves buys open and
/// writes no block row.
#[tokio::test]
async fn other_outcome_refusals_do_not_block_buys() {
    let synthetic = || {
        let mut o = fill(1, 1);
        o.synthetic_square_off = true;
        o
    };
    let cases: [(&str, &str, OrderOutcome, Answer, &str); 4] = [
        (
            "not sent",
            "approved",
            fill(1, 1),
            Err(OutcomeError::NotSent {
                state: OrderState::Approved,
            }),
            ALARM_OUTCOME_ON_UNSENT_ROW,
        ),
        (
            "overfill",
            "sent",
            fill(1, 3),
            Err(OutcomeError::Overfill),
            ALARM_OVERFILL_REFUSED,
        ),
        (
            "synthetic id has a row",
            "sent",
            synthetic(),
            Err(OutcomeError::SyntheticIdHasRow { id: 1 }),
            ALARM_SYNTHETIC_ID_HAS_ROW,
        ),
        (
            "unknown row",
            "unknown",
            fill(1, 1),
            Ok(OutcomeResult::NoOp),
            ALARM_OUTCOME_ON_UNKNOWN_ROW,
        ),
    ];
    for (name, state, outcome, answer, alarm) in cases {
        let (orders, _led, block, mut o) = engine(4).await;
        row(&orders, 1, state).await;
        assert_eq!(o.apply(&orders, outcome, at(1)).await, answer, "{name}");
        assert_eq!(o.alarm_codes(), vec![alarm], "{name}");
        assert!(!o.buys_blocked(), "{name}");
        assert!(block.calls.lock().unwrap().is_empty(), "{name}");
    }

    // Overfill because the ledger already holds more than the order.
    let (orders, led, block, mut o) = engine(4).await;
    row(&orders, 1, "sent").await;
    led.extra.store(5, SeqCst);
    assert_eq!(
        o.apply(&orders, fill(1, 2), at(1)).await,
        Err(OutcomeError::Overfill)
    );
    assert!(!o.buys_blocked());
    assert!(block.calls.lock().unwrap().is_empty());

    // A row whose payload cannot be read is an unknown row, not a mismatch.
    let (orders, _led, block, mut o) = engine(4).await;
    let (ts_ist_rfc3339, actor, kind, payload) = Default::default();
    let rec = OrderRecord {
        intent_id: 1,
        version: 0,
        state: "sent".into(),
        payload: "not an order".into(),
    };
    let draft = AuditDraft {
        ts_ist_rfc3339,
        actor,
        kind,
        payload,
    };
    orders
        .insert(rec, draft, crate::audit::chain_hash)
        .await
        .unwrap();
    assert_eq!(
        o.apply(&orders, fill(1, 1), at(1)).await,
        Ok(OutcomeResult::NoOp)
    );
    assert_eq!(o.alarm_codes(), vec![ALARM_OUTCOME_ON_UNKNOWN_ROW]);
    assert!(!o.buys_blocked());
    assert!(block.calls.lock().unwrap().is_empty());

    // PendingFull: max 1, one fill held on a down ledger, then another order's fill.
    let (orders, led, block, mut o) = engine(1).await;
    row(&orders, 1, "sent").await;
    row(&orders, 2, "sent").await;
    led.qty_down.store(true, SeqCst);
    assert_eq!(
        o.apply(&orders, fill(1, 1), at(1)).await,
        Ok(OutcomeResult::Pending)
    );
    assert_eq!(
        o.apply(&orders, fill(2, 1), at(2)).await,
        Err(OutcomeError::PendingFull { max: 1 })
    );
    assert!(!o.buys_blocked());
    assert!(block.calls.lock().unwrap().is_empty());
}

/// On a terminal row only a fill above what is booked is a mismatch: a duplicate fill, a late
/// reject, cancel or expiry, and a booked-quantity read that fails or stalls raise nothing.
#[tokio::test]
async fn ac87_terminal_row_noops_and_ledger_faults_do_not_block() {
    let (orders, led, block, mut o) = engine(4).await;
    row(&orders, 1, "sent").await;
    assert_eq!(
        o.apply(&orders, fill(1, 2), at(1)).await,
        Ok(OutcomeResult::Applied)
    );
    let late = |kind| OrderOutcome { kind, ..fill(1, 0) };
    for outcome in [
        fill(1, 2),
        fill(1, 1),
        late(OutcomeKind::Reject),
        late(OutcomeKind::SquareOffCancel),
        late(OutcomeKind::Expiry),
    ] {
        let got = o.apply(&orders, outcome, at(2)).await;
        assert_eq!(got, Ok(OutcomeResult::NoOp));
    }
    for hang in [false, true] {
        led.qty_down.store(!hang, SeqCst);
        led.qty_hang.store(hang, SeqCst);
        let got = o.apply(&orders, fill(1, 2), at(3)).await;
        assert_eq!(got, Ok(OutcomeResult::Pending), "hang={hang}");
        assert!(!o.buys_blocked(), "hang={hang}");
    }
    assert!(block.calls.lock().unwrap().is_empty());
}
