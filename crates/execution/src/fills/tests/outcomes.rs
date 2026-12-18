//! AC-75, AC-73 (a), AC-76 (b), AC-19 and AC-32 (engine parts), slice 5a2: the outcome engine
//! (`Outcomes`) against an in-memory `OrderRepo` and a recording `FillLedger`.
//!
//! The developer adds `mod outcomes;` beside `mod no_ledger;` in the `fills.rs` test module.
//!
//! Names assumed (not written in the AC): `Outcomes::alarm_codes(&self) -> Vec<&'static str>`
//! (the alarm snapshot, asserted by code, never by count), `Outcomes::held_len(&self) -> usize`,
//! `Outcomes::apply(&mut self, &O, OrderOutcome, now)`, `Outcomes::retry(&mut self, &O, now)`
//! (result ignored here), `Outcomes::new(Arc<ledger>, usize, Duration)`.
#![allow(unused_mut)]

use super::*;
use crate::fills::outcomes::Outcomes;
use bazaar_core::ports::{AuditDraft, ChainFn, OrderRecord, RepoError};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;

const IO: Duration = Duration::from_millis(50);
const EPOCH: u32 = 3;

type Log = Arc<Mutex<Vec<String>>>;

fn lk<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap()
}

// ---- recording ledger -------------------------------------------------------------------------

#[derive(Default)]
struct LedState {
    lines: Vec<FillLine>,
    book_calls: u32,
    all_down: bool,
    down: HashSet<u128>,
    refuse: Option<LedgerRefusal>,
    epoch: u32,
    held: HashMap<(String, Product), i64>,
}

/// Books like the paper account does for the rules the engine depends on: `Unavailable` when
/// down, a scripted refusal, `StaleEpoch` for a line of another session, `NoPosition` for a sell
/// above what is held (buy-first only).
struct Led {
    st: Mutex<LedState>,
    log: Log,
}

impl FillLedger for Led {
    fn booked_qty(&self, ref_id: u128) -> LedgerFut<'_, u32> {
        Box::pin(async move {
            lk(&self.log).push("ledger.booked_qty".into());
            let s = lk(&self.st);
            if s.all_down || s.down.contains(&ref_id) {
                return Err(LedgerFault::Unavailable);
            }
            Ok(s.lines
                .iter()
                .filter(|l| l.ref_id == ref_id)
                .map(|l| l.qty)
                .sum())
        })
    }
    fn book(&self, line: FillLine) -> LedgerFut<'_, ()> {
        Box::pin(async move {
            lk(&self.log).push("ledger.book".into());
            let mut s = lk(&self.st);
            s.book_calls += 1;
            if s.all_down || s.down.contains(&line.ref_id) {
                return Err(LedgerFault::Unavailable);
            }
            if let Some(r) = s.refuse {
                return Err(LedgerFault::Refused(r));
            }
            if line.epoch != s.epoch {
                return Err(LedgerFault::Refused(LedgerRefusal::StaleEpoch));
            }
            let key = (line.symbol.clone(), line.product);
            let held = s.held.get(&key).copied().unwrap_or(0);
            let q = i64::from(line.qty);
            if line.is_buy {
                s.held.insert(key, held + q);
            } else if held < q {
                return Err(LedgerFault::Refused(LedgerRefusal::NoPosition));
            } else {
                s.held.insert(key, held - q);
            }
            s.lines.push(line);
            Ok(())
        })
    }
}

// ---- in-memory order store --------------------------------------------------------------------

struct Repo {
    rows: Mutex<HashMap<u128, (u32, String)>>,
    /// Every successful `advance`: (id, event kind).
    events: Mutex<Vec<(u128, String)>>,
    audits: Mutex<u32>,
    /// Stored intent payload per order (the engine reads the order quantity from it).
    payloads: Mutex<HashMap<u128, String>>,
    fail_advance: AtomicBool,
    hang_advance: AtomicBool,
    log: Log,
}

impl OrderRepo for Repo {
    async fn insert(&self, o: OrderRecord, _: AuditDraft, _: ChainFn) -> Result<(), RepoError> {
        let mut m = lk(&self.rows);
        if m.contains_key(&o.intent_id) {
            return Err(RepoError::Conflict);
        }
        m.insert(o.intent_id, (0, o.state));
        Ok(())
    }
    async fn get(&self, id: u128) -> Result<Option<OrderRecord>, RepoError> {
        Ok(lk(&self.rows).get(&id).map(|(v, s)| OrderRecord {
            intent_id: id,
            version: *v,
            state: s.clone(),
            payload: lk(&self.payloads).get(&id).cloned().unwrap_or_default(),
        }))
    }
    async fn advance(
        &self,
        id: u128,
        ver: u32,
        st: String,
        kind: String,
        _: AuditDraft,
        _: ChainFn,
    ) -> Result<u32, RepoError> {
        lk(&self.log).push("row.advance".into());
        if self.hang_advance.load(SeqCst) {
            std::future::pending::<()>().await;
        }
        if self.fail_advance.load(SeqCst) {
            return Err(RepoError::Unavailable);
        }
        let mut m = lk(&self.rows);
        let e = m.get_mut(&id).ok_or(RepoError::Other)?;
        if e.0 != ver {
            return Err(RepoError::Conflict);
        }
        *e = (ver + 1, st);
        lk(&self.events).push((id, kind));
        *lk(&self.audits) += 1;
        Ok(ver + 1)
    }
    async fn list_in_state(&self, _: &str, _: u32) -> Result<Vec<OrderRecord>, RepoError> {
        Ok(Vec::new())
    }
}

struct World {
    ledger: Arc<Led>,
    repo: Arc<Repo>,
    log: Log,
}

fn world() -> World {
    let log: Log = Arc::default();
    World {
        ledger: Arc::new(Led {
            st: Mutex::new(LedState {
                epoch: EPOCH,
                ..LedState::default()
            }),
            log: log.clone(),
        }),
        repo: Arc::new(Repo {
            rows: Mutex::default(),
            events: Mutex::default(),
            audits: Mutex::default(),
            payloads: Mutex::default(),
            fail_advance: AtomicBool::new(false),
            hang_advance: AtomicBool::new(false),
            log: log.clone(),
        }),
        log,
    }
}

macro_rules! eng {
    ($w:expr, $max:expr) => {
        Outcomes::new($w.ledger.clone(), $max, IO)
    };
}

impl World {
    /// An order of quantity 10 in `state` at version 0.
    fn seed(&self, id: u128, state: OrderState) {
        seed_order(self, id, state, 10);
    }
    fn row(&self, id: u128) -> Option<(u32, String)> {
        lk(&self.repo.rows).get(&id).cloned()
    }
    fn lines(&self) -> Vec<FillLine> {
        lk(&self.ledger.st).lines.clone()
    }
    fn book_calls(&self) -> u32 {
        lk(&self.ledger.st).book_calls
    }
    fn events(&self) -> usize {
        lk(&self.repo.events).len()
    }
    fn audits(&self) -> u32 {
        *lk(&self.repo.audits)
    }
    fn ledger_calls(&self) -> usize {
        lk(&self.log)
            .iter()
            .filter(|c| c.starts_with("ledger."))
            .count()
    }
    fn set_down(&self, on: bool) {
        lk(&self.ledger.st).all_down = on;
    }
    fn set_ref_down(&self, id: u128, on: bool) {
        let mut s = lk(&self.ledger.st);
        if on {
            s.down.insert(id);
        } else {
            s.down.remove(&id);
        }
    }
    /// Nothing moved: row, version, events, audits, ledger calls.
    fn untouched(&self, id: u128, was: (u32, String)) {
        assert_eq!(self.row(id), Some(was), "row");
        assert_eq!((self.events(), self.audits()), (0, 0), "events, audits");
        assert_eq!(self.ledger_calls(), 0, "ledger touched");
    }
}

fn price(paise: i64) -> Decimal {
    Decimal::new(paise, 2)
}

fn out(id: u128, kind: OutcomeKind, is_buy: bool, p: Decimal) -> OrderOutcome {
    OrderOutcome {
        intent_id: IntentId(id),
        kind,
        symbol: "AAA".into(),
        is_buy,
        product: Product::Cnc,
        price: p,
        synthetic_square_off: false,
        send_epoch: EPOCH,
    }
}

fn fill(id: u128, cum: u32, p: i64) -> OrderOutcome {
    out(id, OutcomeKind::Fill { cumulative_qty: cum }, true, price(p))
}

fn now() -> DateTime<Tz> {
    crate::pipeline::fakes::start()
}

fn line(id: u128, qty: u32, p: i64, is_buy: bool, epoch: u32) -> FillLine {
    FillLine {
        ref_id: id,
        symbol: "AAA".into(),
        is_buy,
        qty,
        price: price(p),
        product: Product::Cnc,
        epoch,
    }
}

/// An order of `qty` in `state` at version 0. Its quantity is in the stored intent payload, as
/// the pipeline stores it (`OrderIntent::to_payload`); assumed: the engine reads it from there.
fn seed_order(w: &World, id: u128, state: OrderState, qty: u32) {
    let intent = crate::types::OrderIntent {
        id: IntentId(id),
        symbol: "AAA".into(),
        side: bazaar_risk::types::Side::Buy,
        qty,
        kind: crate::types::OrderKind::Market,
        product: Product::Cnc,
        reduce_only: false,
        created_at: now(),
    };
    lk(&w.repo.rows).insert(id, (0, state.as_str().to_owned()));
    lk(&w.repo.payloads).insert(id, intent.to_payload());
}

// ---- tests ------------------------------------------------------------------------------------

/// AC-75: every check answers before any ledger call, in order, with its own result and alarm.
#[tokio::test]
async fn engine_checks_answer_before_the_ledger() {
    let id = 7;
    // No row, flagged: a paper square-off, NoOp and no alarm.
    let w = world();
    let mut o = eng!(w, 4);
    let mut flagged = out(id, OutcomeKind::SquareOffCancel, false, price(100));
    flagged.synthetic_square_off = true;
    assert_eq!(o.apply(&*w.repo, flagged, now()).await, Ok(OutcomeResult::NoOp));
    assert!(o.alarm_codes().is_empty(), "{:?}", o.alarm_codes());
    assert_eq!(w.ledger_calls(), 0);

    // No row, unflagged: NoOp + ALARM_OUTCOME_NO_ORDER_ROW, any id (also a huge one).
    for bad in [id, u128::MAX, 1 << 100] {
        let w = world();
        let mut o = eng!(w, 4);
        let r = o.apply(&*w.repo, fill(bad, 4, 100), now()).await;
        assert_eq!(r, Ok(OutcomeResult::NoOp), "{bad}");
        assert!(o.alarm_codes().contains(&ALARM_OUTCOME_NO_ORDER_ROW));
        assert_eq!((w.ledger_calls(), o.held_len()), (0, 0));
    }

    // Flagged but the id has a row: refused naming the id, nothing moves, never parked.
    let w = world();
    w.seed(id, OrderState::Sent);
    let mut o = eng!(w, 4);
    let mut f = fill(id, 4, 100);
    f.synthetic_square_off = true;
    assert_eq!(
        o.apply(&*w.repo, f, now()).await,
        Err(OutcomeError::SyntheticIdHasRow { id })
    );
    assert!(o.alarm_codes().contains(&ALARM_SYNTHETIC_ID_HAS_ROW));
    assert_eq!(o.held_len(), 0);
    w.untouched(id, (0, "sent".into()));

    // Unknown: NoOp + alarm, for every kind; row untouched, never held.
    for kind in [
        OutcomeKind::Fill { cumulative_qty: 4 },
        OutcomeKind::Reject,
        OutcomeKind::SquareOffCancel,
        OutcomeKind::Expiry,
    ] {
        let w = world();
        w.seed(id, OrderState::Unknown);
        let mut o = eng!(w, 4);
        let r = o.apply(&*w.repo, out(id, kind, true, price(100)), now()).await;
        assert_eq!(r, Ok(OutcomeResult::NoOp), "{kind:?}");
        assert!(o.alarm_codes().contains(&ALARM_OUTCOME_ON_UNKNOWN_ROW));
        assert_eq!(o.held_len(), 0);
        w.untouched(id, (0, "unknown".into()));
    }

    // Not sent yet: Err(NotSent { state }) + alarm, for every kind.
    for state in [OrderState::PendingApproval, OrderState::Approved] {
        for kind in [
            OutcomeKind::Fill { cumulative_qty: 4 },
            OutcomeKind::Reject,
            OutcomeKind::SquareOffCancel,
            OutcomeKind::Expiry,
        ] {
            let w = world();
            w.seed(id, state);
            let mut o = eng!(w, 4);
            let r = o.apply(&*w.repo, out(id, kind, true, price(100)), now()).await;
            assert_eq!(r, Err(OutcomeError::NotSent { state }), "{state:?} {kind:?}");
            assert!(o.alarm_codes().contains(&ALARM_OUTCOME_ON_UNSENT_ROW));
            assert_eq!(o.held_len(), 0);
            w.untouched(id, (0, state.as_str().into()));
        }
    }

    // Terminal: NoOp for every kind (never-sent terminals too), no alarm, no ledger call.
    for state in [
        OrderState::Blocked,
        OrderState::Declined,
        OrderState::Expired,
        OrderState::Filled,
        OrderState::Rejected,
        OrderState::Cancelled,
    ] {
        for kind in [
            OutcomeKind::Fill { cumulative_qty: 4 },
            OutcomeKind::Reject,
            OutcomeKind::SquareOffCancel,
            OutcomeKind::Expiry,
        ] {
            let w = world();
            w.seed(id, state);
            let mut o = eng!(w, 4);
            let r = o.apply(&*w.repo, out(id, kind, true, price(100)), now()).await;
            assert_eq!(r, Ok(OutcomeResult::NoOp), "{state:?} {kind:?}");
            assert!(o.alarm_codes().is_empty(), "{:?}", o.alarm_codes());
            w.untouched(id, (0, state.as_str().into()));
        }
    }
}

/// AC-75: a cumulative above the order quantity is refused with the alarm, before the ledger.
/// The order quantity is the one stored on the order row (`seed_order`).
#[tokio::test]
async fn overfill_is_refused_before_the_ledger() {
    let w = world();
    seed_order(&w, 1, OrderState::Sent, 10);
    let mut o = eng!(w, 4);
    assert_eq!(
        o.apply(&*w.repo, fill(1, 11, 100), now()).await,
        Err(OutcomeError::Overfill)
    );
    assert!(o.alarm_codes().contains(&ALARM_OVERFILL_REFUSED));
    assert_eq!(o.held_len(), 0);
    w.untouched(1, (0, "sent".into()));
    // Exactly the order quantity is not an overfill.
    assert_eq!(
        o.apply(&*w.repo, fill(1, 10, 100), now()).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(w.lines().iter().map(|l| l.qty).sum::<u32>(), 10);
}

/// AC-75, AC-19, AC-32: a fill books its increment (never the cumulative) first and moves the row
/// second; a duplicate or late cumulative is a no-op; a reject, square-off cancel or expiry of a
/// part-filled order ends `Cancelled` with its lines kept.
#[tokio::test]
async fn fill_books_increment_then_moves_row() {
    let w = world();
    seed_order(&w, 1, OrderState::Sent, 10);
    let mut o = eng!(w, 4);

    // Cumulative 4 at 100.05: one line of 4, then the row.
    assert_eq!(
        o.apply(&*w.repo, fill(1, 4, 10005), now()).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(w.lines(), vec![line(1, 4, 10005, true, EPOCH)]);
    assert_eq!(w.row(1), Some((1, "partially_filled".into())));
    let log = lk(&w.log).clone();
    let book = log.iter().position(|c| c == "ledger.book").unwrap();
    let adv = log.iter().position(|c| c == "row.advance").unwrap();
    assert!(book < adv, "ledger first, row second: {log:?}");

    // Duplicate and late (lower) cumulatives: no-op, nothing booked or moved.
    for cum in [4, 3, 1] {
        assert_eq!(
            o.apply(&*w.repo, fill(1, cum, 10005), now()).await,
            Ok(OutcomeResult::NoOp),
            "cum {cum}"
        );
    }
    assert_eq!((w.lines().len(), w.events(), w.row(1).unwrap().0), (1, 1, 1));

    // Cumulative 10 at 100.10: the line is the increment 6, at this report's price.
    assert_eq!(
        o.apply(&*w.repo, fill(1, 10, 10010), now()).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(
        w.lines(),
        vec![
            line(1, 4, 10005, true, EPOCH),
            line(1, 6, 10010, true, EPOCH)
        ]
    );
    assert_eq!(w.row(1), Some((2, "filled".into())));
    // Terminal: a repeat is a no-op.
    assert_eq!(
        o.apply(&*w.repo, fill(1, 10, 10010), now()).await,
        Ok(OutcomeResult::NoOp)
    );
    assert_eq!((w.lines().len(), w.events()), (2, 2));
    assert_eq!(o.held_len(), 0);
    assert!(o.alarm_codes().is_empty());

    // A first report that is already the full quantity goes Sent -> Filled with one line.
    seed_order(&w, 2, OrderState::Sent, 5);
    assert_eq!(
        o.apply(&*w.repo, fill(2, 5, 9900), now()).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(w.row(2), Some((1, "filled".into())));
    assert_eq!(w.lines().last(), Some(&line(2, 5, 9900, true, EPOCH)));
}

/// AC-75 (b of AC-32): a reject, square-off cancel or expiry of a `PartiallyFilled` order ends
/// `Cancelled`, never `Rejected`; its lines stay; of a `Sent` order a reject is `Rejected`.
#[tokio::test]
async fn partial_order_ends_cancelled_with_fills_kept() {
    for kind in [
        OutcomeKind::Reject,
        OutcomeKind::SquareOffCancel,
        OutcomeKind::Expiry,
    ] {
        let w = world();
        seed_order(&w, 1, OrderState::Sent, 10);
        let mut o = eng!(w, 4);
        o.apply(&*w.repo, fill(1, 4, 10000), now()).await.unwrap();
        let r = o.apply(&*w.repo, out(1, kind, true, price(10000)), now()).await;
        assert_eq!(r, Ok(OutcomeResult::Applied), "{kind:?}");
        assert_eq!(w.row(1), Some((2, "cancelled".into())), "{kind:?}");
        assert_eq!(w.lines(), vec![line(1, 4, 10000, true, EPOCH)], "{kind:?}");
        assert_eq!(o.held_len(), 0, "{kind:?}");
        assert!(o.alarm_codes().is_empty(), "{kind:?}");
    }
    // A reject of a Sent order is Rejected and books nothing.
    let w = world();
    seed_order(&w, 1, OrderState::Sent, 10);
    let mut o = eng!(w, 4);
    let r = o
        .apply(&*w.repo, out(1, OutcomeKind::Reject, true, price(10000)), now())
        .await;
    assert_eq!(r, Ok(OutcomeResult::Applied));
    assert_eq!(w.row(1), Some((1, "rejected".into())));
    assert_eq!(w.book_calls(), 0);
    // A square-off cancel of a Sent order is Cancelled.
    let w = world();
    seed_order(&w, 1, OrderState::Sent, 10);
    let mut o = eng!(w, 4);
    let r = o
        .apply(
            &*w.repo,
            out(1, OutcomeKind::SquareOffCancel, true, price(10000)),
            now(),
        )
        .await;
    assert_eq!(r, Ok(OutcomeResult::Applied));
    assert_eq!(w.row(1), Some((1, "cancelled".into())));
}

/// AC-75, AC-32: the row write fails after the line is booked; the entry is held with the alarm,
/// and the retry moves the row without booking the line again. A ledger that is down holds the
/// entry; a row write that never returns passes `io` and holds it too. Held entries replay in
/// arrival order per order, each increment recomputed from `booked_qty`.
#[tokio::test]
async fn held_entry_retries_without_rebooking() {
    // Ledger booked, row write errors.
    let w = world();
    seed_order(&w, 1, OrderState::Sent, 10);
    let mut o = eng!(w, 4);
    w.repo.fail_advance.store(true, SeqCst);
    assert_eq!(
        o.apply(&*w.repo, fill(1, 4, 10000), now()).await,
        Ok(OutcomeResult::Pending)
    );
    assert_eq!((o.held_len(), w.lines().len()), (1, 1));
    assert!(o.alarm_codes().contains(&ALARM_ORDER_ROW_PENDING));
    assert_eq!(w.row(1), Some((0, "sent".into())));
    // Still failing: retried, still held, still one line.
    o.retry(&*w.repo, now()).await;
    assert_eq!((o.held_len(), w.lines().len()), (1, 1));
    assert!(o.alarm_codes().contains(&ALARM_ORDER_ROW_PENDING));
    // Recovered: row moves, nothing is booked twice, the alarm clears.
    w.repo.fail_advance.store(false, SeqCst);
    o.retry(&*w.repo, now()).await;
    assert_eq!(w.row(1), Some((1, "partially_filled".into())));
    assert_eq!(w.lines(), vec![line(1, 4, 10000, true, EPOCH)]);
    assert_eq!(o.held_len(), 0);
    assert!(!o.alarm_codes().contains(&ALARM_ORDER_ROW_PENDING));
    // A further retry is a no-op.
    o.retry(&*w.repo, now()).await;
    assert_eq!((w.lines().len(), w.events()), (1, 1));

    // Row write passes io: held, then applied.
    let w = world();
    seed_order(&w, 1, OrderState::Sent, 10);
    let mut o = eng!(w, 4);
    w.repo.hang_advance.store(true, SeqCst);
    assert_eq!(
        o.apply(&*w.repo, fill(1, 4, 10000), now()).await,
        Ok(OutcomeResult::Pending)
    );
    assert!(o.alarm_codes().contains(&ALARM_ORDER_ROW_PENDING));
    w.repo.hang_advance.store(false, SeqCst);
    o.retry(&*w.repo, now()).await;
    assert_eq!(w.row(1), Some((1, "partially_filled".into())));
    assert_eq!(w.lines().len(), 1);

    // Ledger down: two reports held in arrival order; the retry books 4 then 6.
    let w = world();
    seed_order(&w, 1, OrderState::Sent, 10);
    let mut o = eng!(w, 4);
    w.set_down(true);
    for (cum, p) in [(4, 10000), (10, 10100)] {
        assert_eq!(
            o.apply(&*w.repo, fill(1, cum, p), now()).await,
            Ok(OutcomeResult::Pending)
        );
    }
    assert_eq!((o.held_len(), w.lines().len()), (2, 0));
    w.set_down(false);
    o.retry(&*w.repo, now()).await;
    assert_eq!(
        w.lines(),
        vec![
            line(1, 4, 10000, true, EPOCH),
            line(1, 6, 10100, true, EPOCH)
        ]
    );
    assert_eq!(w.row(1), Some((2, "filled".into())));
    assert_eq!(o.held_len(), 0);
    assert!(!o.alarm_codes().contains(&ALARM_ORDER_ROW_PENDING));
}

/// AC-75: one stuck entry never blocks another order's.
#[tokio::test]
async fn stuck_entry_never_blocks_another_order() {
    let w = world();
    seed_order(&w, 1, OrderState::Sent, 10);
    seed_order(&w, 2, OrderState::Sent, 10);
    let mut o = eng!(w, 4);
    w.set_ref_down(1, true);
    w.set_ref_down(2, true);
    for id in [1, 2] {
        assert_eq!(
            o.apply(&*w.repo, fill(id, 10, 10000), now()).await,
            Ok(OutcomeResult::Pending)
        );
    }
    assert_eq!(o.held_len(), 2);
    // Order 2 recovers, order 1 stays stuck, and 1 was held first.
    w.set_ref_down(2, false);
    o.retry(&*w.repo, now()).await;
    assert_eq!(w.row(2), Some((1, "filled".into())));
    assert_eq!(w.row(1), Some((0, "sent".into())));
    assert_eq!(o.held_len(), 1);
    assert!(o.alarm_codes().contains(&ALARM_ORDER_ROW_PENDING));
    assert_eq!(w.lines().iter().filter(|l| l.ref_id == 2).count(), 1);
    // Order 1 recovers later and still lands, once.
    w.set_ref_down(1, false);
    o.retry(&*w.repo, now()).await;
    assert_eq!(w.row(1), Some((1, "filled".into())));
    assert_eq!(w.lines().iter().filter(|l| l.ref_id == 1).count(), 1);
    assert_eq!(o.held_len(), 0);
    assert!(!o.alarm_codes().contains(&ALARM_ORDER_ROW_PENDING));
}

/// AC-75: a ledger refusal names its rule (every rule), alarms, is never held or retried, and
/// leaves the row and version alone.
#[tokio::test]
async fn ledger_refusal_is_named_and_never_retried() {
    for rule in [
        LedgerRefusal::InsufficientFunds,
        LedgerRefusal::NoPosition,
        LedgerRefusal::InvalidFill,
        LedgerRefusal::Charges,
        LedgerRefusal::NotOpened,
        LedgerRefusal::Corrupt,
        LedgerRefusal::ReplayBound,
        LedgerRefusal::StaleEpoch,
        LedgerRefusal::MixedSides,
    ] {
        let w = world();
        seed_order(&w, 1, OrderState::Sent, 10);
        let mut o = eng!(w, 4);
        lk(&w.ledger.st).refuse = Some(rule);
        assert_eq!(
            o.apply(&*w.repo, fill(1, 4, 10000), now()).await,
            Err(OutcomeError::LedgerRefused { rule }),
            "{rule:?}"
        );
        assert!(o.alarm_codes().contains(&ALARM_LEDGER_REFUSED), "{rule:?}");
        assert_eq!(o.held_len(), 0, "{rule:?}");
        assert_eq!(w.row(1), Some((0, "sent".into())), "{rule:?}");
        assert_eq!((w.events(), w.audits(), w.lines().len()), (0, 0, 0));
        // Never retried: the ledger sees no second call.
        let calls = w.book_calls();
        o.retry(&*w.repo, now()).await;
        assert_eq!(w.book_calls(), calls, "{rule:?}");
        assert_eq!(w.row(1), Some((0, "sent".into())), "{rule:?}");
    }
}

/// AC-73 (a), RISK-393-9: sent under epoch E, held after `Unavailable`; the ledger moves to E+1;
/// the retry sends a line with epoch E (never the account's), `book` refuses `StaleEpoch`, the
/// engine answers `LedgerRefused { rule: StaleEpoch }`, nothing is booked, nothing stays held.
#[tokio::test]
async fn held_outcome_retry_keeps_send_epoch() {
    let w = world();
    seed_order(&w, 1, OrderState::Sent, 10);
    let mut o = eng!(w, 4);
    w.set_down(true);
    assert_eq!(
        o.apply(&*w.repo, fill(1, 4, 10000), now()).await,
        Ok(OutcomeResult::Pending)
    );
    // A paper reset: the account is now in epoch E+1 and reachable again.
    w.set_down(false);
    lk(&w.ledger.st).epoch = EPOCH + 1;
    // Record what the retry sends.
    o.retry(&*w.repo, now()).await;
    assert_eq!(o.held_len(), 0, "a refusal is not held");
    assert!(o.alarm_codes().contains(&ALARM_LEDGER_REFUSED));
    assert!(w.lines().is_empty(), "nothing booked in the new epoch");
    assert_eq!(w.row(1), Some((0, "sent".into())));
    assert_eq!(w.book_calls(), 2, "one failed attempt, one stale retry");

    // The same through apply: sent under E, the account already at E+1.
    let w = world();
    seed_order(&w, 1, OrderState::Sent, 10);
    lk(&w.ledger.st).epoch = EPOCH + 1;
    let mut o = eng!(w, 4);
    assert_eq!(
        o.apply(&*w.repo, fill(1, 4, 10000), now()).await,
        Err(OutcomeError::LedgerRefused {
            rule: LedgerRefusal::StaleEpoch
        })
    );
    // An outcome sent under the current session books with that session's number.
    let mut cur = fill(1, 4, 10000);
    cur.send_epoch = EPOCH + 1;
    assert_eq!(o.apply(&*w.repo, cur, now()).await, Ok(OutcomeResult::Applied));
    assert_eq!(w.lines(), vec![line(1, 4, 10000, true, EPOCH + 1)]);
}

/// AC-76 (b): a sell fill with nothing held is refused naming `NoPosition`; no line, no cash
/// change, row unchanged, never held. A sell of what a buy booked goes through.
#[tokio::test]
async fn sell_first_fill_is_refused_naming_no_position() {
    let w = world();
    seed_order(&w, 1, OrderState::Sent, 10);
    let mut o = eng!(w, 4);
    let sell = out(
        1,
        OutcomeKind::Fill { cumulative_qty: 4 },
        false,
        price(10000),
    );
    assert_eq!(
        o.apply(&*w.repo, sell.clone(), now()).await,
        Err(OutcomeError::LedgerRefused {
            rule: LedgerRefusal::NoPosition
        })
    );
    assert!(o.alarm_codes().contains(&ALARM_LEDGER_REFUSED));
    assert!(w.lines().is_empty());
    assert_eq!((w.row(1), w.events(), w.audits()), (Some((0, "sent".into())), 0, 0));
    assert_eq!(o.held_len(), 0);

    // Half-right guard: after a buy of 10, a sell of 4 books and a further sell of 7 is refused.
    let w = world();
    seed_order(&w, 1, OrderState::Sent, 10);
    seed_order(&w, 2, OrderState::Sent, 11);
    let mut o = eng!(w, 4);
    o.apply(&*w.repo, fill(1, 10, 10000), now()).await.unwrap();
    let s = |id: u128, cum: u32| {
        out(
            id,
            OutcomeKind::Fill { cumulative_qty: cum },
            false,
            price(10100),
        )
    };
    assert_eq!(
        o.apply(&*w.repo, s(2, 4), now()).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(w.lines().last(), Some(&line(2, 4, 10100, false, EPOCH)));
    assert_eq!(
        o.apply(&*w.repo, s(2, 11), now()).await,
        Err(OutcomeError::LedgerRefused {
            rule: LedgerRefusal::NoPosition
        })
    );
    assert_eq!(w.lines().len(), 2);
    assert_eq!(w.row(2), Some((1, "partially_filled".into())));
}

/// AC-75 (e): with the held set full, an outcome that would write is refused `PendingFull { max }`
/// before its ledger write (no orphan line); the set never grows past `max` and never drops.
#[tokio::test]
async fn pending_full_moves_no_money() {
    let w = world();
    seed_order(&w, 1, OrderState::Sent, 10);
    seed_order(&w, 2, OrderState::Sent, 10);
    let mut o = eng!(w, 1);
    w.set_ref_down(1, true);
    assert_eq!(
        o.apply(&*w.repo, fill(1, 4, 10000), now()).await,
        Ok(OutcomeResult::Pending)
    );
    assert_eq!(o.held_len(), 1);
    let calls = w.book_calls();
    // The ledger is up for order 2: a write would succeed, so only the guard can stop it.
    assert_eq!(
        o.apply(&*w.repo, fill(2, 4, 10000), now()).await,
        Err(OutcomeError::PendingFull { max: 1 })
    );
    assert_eq!(w.book_calls(), calls, "refused before its ledger write");
    assert!(w.lines().is_empty());
    assert_eq!(w.row(2), Some((0, "sent".into())));
    // A reject that would write a row is refused too.
    assert_eq!(
        o.apply(&*w.repo, out(2, OutcomeKind::Reject, true, price(10000)), now())
            .await,
        Err(OutcomeError::PendingFull { max: 1 })
    );
    assert_eq!((o.held_len(), w.events()), (1, 0));
    // The held entry was never dropped: it lands when its ledger recovers.
    w.set_ref_down(1, false);
    o.retry(&*w.repo, now()).await;
    assert_eq!(w.row(1), Some((1, "partially_filled".into())));
    assert_eq!(o.held_len(), 0);
}

/// AC-75 (e): with the set full, every no-op or refusal path still answers as without it and
/// takes no slot.
#[tokio::test]
async fn full_set_does_not_block_noop_paths() {
    let w = world();
    seed_order(&w, 1, OrderState::Sent, 10);
    w.seed(2, OrderState::Filled);
    w.seed(3, OrderState::Unknown);
    w.seed(4, OrderState::Approved);
    w.seed(5, OrderState::Sent);
    seed_order(&w, 6, OrderState::Sent, 10);
    let mut o = eng!(w, 1);
    w.set_ref_down(1, true);
    assert_eq!(
        o.apply(&*w.repo, fill(1, 4, 10000), now()).await,
        Ok(OutcomeResult::Pending)
    );
    let k = OutcomeKind::Fill { cumulative_qty: 4 };
    let r = |id| out(id, k, true, price(10000));
    assert_eq!(o.apply(&*w.repo, r(2), now()).await, Ok(OutcomeResult::NoOp));
    assert_eq!(o.apply(&*w.repo, r(3), now()).await, Ok(OutcomeResult::NoOp));
    assert_eq!(
        o.apply(&*w.repo, r(4), now()).await,
        Err(OutcomeError::NotSent {
            state: OrderState::Approved
        })
    );
    assert_eq!(o.apply(&*w.repo, r(99), now()).await, Ok(OutcomeResult::NoOp));
    let mut flagged = r(98);
    flagged.synthetic_square_off = true;
    assert_eq!(o.apply(&*w.repo, flagged, now()).await, Ok(OutcomeResult::NoOp));
    let mut flagged_row = r(5);
    flagged_row.synthetic_square_off = true;
    assert_eq!(
        o.apply(&*w.repo, flagged_row, now()).await,
        Err(OutcomeError::SyntheticIdHasRow { id: 5 })
    );
    // Overfill answers Overfill, not PendingFull.
    assert_eq!(
        o.apply(&*w.repo, fill(6, 11, 10000), now()).await,
        Err(OutcomeError::Overfill)
    );
    assert_eq!(o.held_len(), 1);
    for code in [
        ALARM_OUTCOME_NO_ORDER_ROW,
        ALARM_OUTCOME_ON_UNKNOWN_ROW,
        ALARM_OUTCOME_ON_UNSENT_ROW,
        ALARM_SYNTHETIC_ID_HAS_ROW,
        ALARM_OVERFILL_REFUSED,
        ALARM_ORDER_ROW_PENDING,
    ] {
        assert!(o.alarm_codes().contains(&code), "{code}");
    }
}
