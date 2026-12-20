//! AC-79 with a stalling block store. Real time (the workspace tokio has no `test-util`), so the
//! "one io per pass, not N" bound is proven by the store call count.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;

use chrono::{DateTime, Duration as Span};
use chrono_tz::Tz;

use super::*;
use crate::fills::outcomes::Outcomes;
use crate::pipeline::fakes::{intent, start as t0};

const IO: Duration = Duration::from_millis(100);
const BOTH: [&str; 2] = [ALARM_LEDGER_BLOCK_UNSAVED, ALARM_LEDGER_REFUSED];
const REFUSED: Result<OutcomeResult, OutcomeError> = Err(OutcomeError::LedgerRefused {
    rule: LedgerRefusal::NoPosition,
});
type Raise = (u128, String, i64);

/// Books lines; refuses `booked_qty` of ids below 9 as `NoPosition`; `down` = `Unavailable`.
#[derive(Default)]
struct Led {
    lines: Mutex<Vec<FillLine>>,
    down: AtomicBool,
}

impl FillLedger for Led {
    fn booked_qty(&self, id: u128) -> LedgerFut<'_, u32> {
        Box::pin(async move {
            match (self.down.load(SeqCst), id < 9) {
                (true, _) => Err(LedgerFault::Unavailable),
                (_, true) => Err(LedgerFault::Refused(LedgerRefusal::NoPosition)),
                _ => Ok(self.lines.lock().unwrap().iter().map(|l| l.qty).sum()),
            }
        })
    }
    fn book(&self, line: FillLine) -> LedgerFut<'_, ()> {
        self.lines.lock().unwrap().push(line);
        Box::pin(async { Ok(()) })
    }
}

/// Block store whose `raise` hangs past any timeout while `hang` is set and returns `Err` at
/// once while `fail` is set; logs every call.
#[derive(Default)]
struct Stall {
    hang: AtomicBool,
    fail: AtomicBool,
    calls: Mutex<Vec<Raise>>,
    saved: Mutex<Vec<Raise>>,
}

#[expect(clippy::unused_async_trait_impl, reason = "`get` has nothing to await")]
impl LedgerBlockRepo for Stall {
    async fn get(&self) -> Result<bool, RepoError> {
        Ok(!self.saved.lock().unwrap().is_empty())
    }
    async fn raise(&self, id: u128, rule: &str, at_ns: i64) -> Result<(), RepoError> {
        let ev = (id, rule.to_owned(), at_ns);
        self.calls.lock().unwrap().push(ev.clone());
        if self.hang.load(SeqCst) {
            std::future::pending::<()>().await;
        }
        if self.fail.load(SeqCst) {
            return Err(RepoError::Unavailable);
        }
        self.saved.lock().unwrap().push(ev);
        Ok(())
    }
}

/// Order `id` (a 2-share ABC MIS buy) stored as sent.
async fn sent(orders: &MemOrders, id: u128) {
    let payload = intent(id, false).to_payload();
    let (version, state) = (0, "sent".into());
    let rec = OrderRecord {
        intent_id: id,
        version,
        state,
        payload,
    };
    let (ts_ist_rfc3339, actor, kind, payload) = Default::default();
    let d = AuditDraft {
        ts_ist_rfc3339,
        actor,
        kind,
        payload,
    };
    orders
        .insert(rec, d, crate::audit::chain_hash)
        .await
        .unwrap();
}

fn fill(id: u128, cumulative_qty: u32) -> OrderOutcome {
    let (kind, price) = (OutcomeKind::Fill { cumulative_qty }, PRICE);
    let (intent_id, symbol, product) = (IntentId(id), "ABC".into(), Product::Mis);
    let (is_buy, synthetic_square_off, send_epoch) = (true, false, 2);
    OrderOutcome {
        intent_id,
        kind,
        symbol,
        is_buy,
        product,
        price,
        synthetic_square_off,
        send_epoch,
    }
}

const PRICE: Decimal = Decimal::from_parts(5025, 0, 0, false, 2);

/// Order 9 sent, then orders 1..=`refused` refused while the block store stalls.
async fn rig(refused: u128) -> (MemOrders, Arc<Led>, Arc<Stall>, Outcomes) {
    let (orders, led) = (MemOrders::default(), Arc::<Led>::default());
    let block = Arc::<Stall>::default();
    block.hang.store(true, SeqCst);
    let mut o = Outcomes::open(led.clone(), 4, IO, block.clone()).await;
    sent(&orders, 9).await;
    for id in 1..=refused {
        sent(&orders, id).await;
        assert_eq!(o.apply(&orders, fill(id, 2), at(id)).await, REFUSED);
    }
    (orders, led, block, o)
}

fn at(secs: u128) -> DateTime<Tz> {
    t0() + Span::seconds(i64::try_from(secs).unwrap())
}

#[tokio::test]
async fn unsaved_block_write_timeout_keeps_block_up() {
    let (orders, _led, block, mut o) = rig(1).await;
    let at_ns = at(1).timestamp_nanos_opt().unwrap();
    let first: Raise = (1, "no_position".into(), at_ns);
    let up = |o: &Outcomes| (o.alarm_codes(), o.buys_blocked());
    assert_eq!(up(&o), (BOTH.to_vec(), true));
    for k in 1..=3 {
        assert_eq!(o.retry(&orders, t0() + Span::hours(k)).await, []);
        // One call per pass: the same raise with its original time; nothing lowered.
        let calls = vec![first.clone(); usize::try_from(k + 1).unwrap()];
        assert_eq!(*block.calls.lock().unwrap(), calls);
        assert_eq!(up(&o), (BOTH.to_vec(), true));
    }
    block.hang.store(false, SeqCst);
    assert_eq!(o.retry(&orders, t0() + Span::hours(9)).await, []);
    assert_eq!(*block.saved.lock().unwrap(), vec![first]);
    // A save lowers only UNSAVED.
    assert_eq!(up(&o), (vec![ALARM_LEDGER_REFUSED], true));
}

#[tokio::test]
async fn unsaved_reattempt_never_starves_other_outcomes() {
    let (orders, led, block, mut o) = rig(3).await;
    let (symbol, product) = ("ABC".to_owned(), Product::Mis);
    let line = FillLine {
        ref_id: 9,
        symbol,
        is_buy: true,
        qty: 1,
        price: PRICE,
        product,
        epoch: 2,
    };
    let calls = || block.calls.lock().unwrap().len();
    // Another order's fill: answered, booked, one store call (not three), so one io at most.
    let before = calls();
    let applied = Ok(OutcomeResult::Applied);
    assert_eq!(o.apply(&orders, fill(9, 1), t0()).await, applied.clone());
    assert_eq!(calls() - before, 1);
    assert_eq!(*led.lines.lock().unwrap(), vec![line.clone()]);
    // A held fill of that order answered by a retry, still one store call.
    led.down.store(true, SeqCst);
    let pending = Ok(OutcomeResult::Pending);
    assert_eq!(o.apply(&orders, fill(9, 2), t0()).await, pending);
    led.down.store(false, SeqCst);
    let before = calls();
    let got = o.retry(&orders, t0()).await;
    assert_eq!(got, vec![(IntentId(9), applied)]);
    assert_eq!(calls() - before, 1);
    assert_eq!(*led.lines.lock().unwrap(), vec![line.clone(), line]);
    assert_eq!(o.alarm_codes(), BOTH);
}

/// A raise that returns `Err` fast stays queued and keeps UNSAVED up until a pass saves it.
#[tokio::test]
async fn unsaved_raise_err_keeps_block_and_retries() {
    let (orders, block) = (MemOrders::default(), Arc::<Stall>::default());
    block.fail.store(true, SeqCst);
    let mut o = Outcomes::open(Arc::<Led>::default(), 4, IO, block.clone()).await;
    sent(&orders, 1).await;
    assert_eq!(o.apply(&orders, fill(1, 2), at(1)).await, REFUSED);
    let first: Raise = (
        1,
        "no_position".into(),
        at(1).timestamp_nanos_opt().unwrap(),
    );
    let up = |o: &Outcomes| (o.alarm_codes(), o.buys_blocked());
    let calls = |n| assert_eq!(*block.calls.lock().unwrap(), vec![first.clone(); n]);
    calls(1);
    assert_eq!(up(&o), (BOTH.to_vec(), true));
    // The next pass re-tries the same raise with its original time; nothing saved or lowered.
    assert_eq!(o.retry(&orders, t0() + Span::hours(1)).await, []);
    calls(2);
    assert!(block.saved.lock().unwrap().is_empty());
    assert_eq!(up(&o), (BOTH.to_vec(), true));
    // Store back: saved once, only UNSAVED drops, and the emptied queue makes no more calls.
    block.fail.store(false, SeqCst);
    assert_eq!(o.retry(&orders, t0() + Span::hours(2)).await, []);
    assert_eq!(*block.saved.lock().unwrap(), vec![first.clone()]);
    assert_eq!(up(&o), (vec![ALARM_LEDGER_REFUSED], true));
    assert_eq!(o.retry(&orders, t0() + Span::hours(3)).await, []);
    calls(3);
}

#[path = "ledger_block_bounds.rs"]
mod bounds;
