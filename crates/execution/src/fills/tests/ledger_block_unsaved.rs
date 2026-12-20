//! Developer tests for AC-79 with a stalling block store: a raise write that passes `io` keeps
//! the block up and is re-attempted with its own time, one store call per pass, and a pending
//! re-attempt never starves another order's outcome. Real time: the workspace tokio has no
//! `test-util`, so the "one io, not N" bound is proven by the store call count.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

use chrono::DateTime;
use chrono_tz::Tz;

use super::*;
use crate::fills::outcomes::Outcomes;
use crate::types::{OrderIntent, OrderKind};

const IO: Duration = Duration::from_millis(100);
const EPOCH: u32 = 2;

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

/// Block store whose `raise` hangs past any timeout while `hang` is set; logs every call.
#[derive(Default)]
struct Stall {
    hang: AtomicBool,
    calls: Mutex<Vec<(u128, String, i64)>>,
    saved: Mutex<Vec<(u128, String, i64)>>,
}

#[allow(clippy::unused_async_trait_impl)] // `get` has nothing to await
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
        self.saved.lock().unwrap().push(ev);
        Ok(())
    }
}

async fn sent(orders: &MemOrders, id: u128) {
    let intent = OrderIntent {
        id: IntentId(id),
        symbol: "AAA".into(),
        side: bazaar_risk::types::Side::Buy,
        qty: 10,
        kind: OrderKind::Market,
        product: Product::Cnc,
        reduce_only: false,
        created_at: crate::pipeline::fakes::start(),
    };
    let rec = OrderRecord {
        intent_id: id,
        version: 0,
        state: "sent".into(),
        payload: intent.to_payload(),
    };
    let d = AuditDraft {
        ts_ist_rfc3339: String::new(),
        actor: String::new(),
        kind: String::new(),
        payload: String::new(),
    };
    orders
        .insert(rec, d, crate::audit::chain_hash)
        .await
        .unwrap();
}

fn fill(id: u128, cum: u32) -> OrderOutcome {
    OrderOutcome {
        intent_id: IntentId(id),
        kind: OutcomeKind::Fill {
            cumulative_qty: cum,
        },
        symbol: "AAA".into(),
        is_buy: true,
        product: Product::Cnc,
        price: Decimal::new(5025, 2),
        synthetic_square_off: false,
        send_epoch: EPOCH,
    }
}

/// Orders 1..=`refused` refused while the block store stalls, plus order 9 sent; the engine.
async fn rig(refused: u128) -> (MemOrders, Arc<Led>, Arc<Stall>, Outcomes, DateTime<Tz>) {
    let (orders, led) = (MemOrders::default(), Arc::new(Led::default()));
    let block = Arc::new(Stall::default());
    block.hang.store(true, SeqCst);
    let mut o = Outcomes::open(led.clone(), 4, IO, block.clone()).await;
    let t0 = crate::pipeline::fakes::start();
    sent(&orders, 9).await;
    for id in 1..=refused {
        sent(&orders, id).await;
        let at = t0 + chrono::Duration::seconds(i64::try_from(id).unwrap());
        let a = o.apply(&orders, fill(id, 10), at).await;
        assert_eq!(
            a,
            Err(OutcomeError::LedgerRefused {
                rule: LedgerRefusal::NoPosition
            })
        );
    }
    (orders, led, block, o, t0)
}

const BOTH: [&str; 2] = [ALARM_LEDGER_BLOCK_UNSAVED, ALARM_LEDGER_REFUSED];

#[tokio::test]
async fn unsaved_block_write_timeout_keeps_block_up() {
    let (orders, _led, block, mut o, t0) = rig(1).await;
    let first = (
        1,
        "no_position".to_owned(),
        ns(t0 + chrono::Duration::seconds(1)),
    );
    assert_eq!(o.alarm_codes(), BOTH);
    assert!(o.buys_blocked());
    for k in 1..=3 {
        let later = t0 + chrono::Duration::hours(k);
        assert_eq!(o.retry(&orders, later).await, []);
        assert_eq!(
            *block.calls.lock().unwrap(),
            vec![first.clone(); usize::try_from(k + 1).unwrap()],
            "one store call per pass, same raise, original time"
        );
        assert_eq!(
            o.alarm_codes(),
            BOTH,
            "a timed-out re-attempt lowers nothing"
        );
        assert!(o.buys_blocked());
    }
    block.hang.store(false, SeqCst);
    assert_eq!(o.retry(&orders, t0 + chrono::Duration::hours(9)).await, []);
    assert_eq!(*block.saved.lock().unwrap(), vec![first]);
    assert_eq!(
        o.alarm_codes(),
        [ALARM_LEDGER_REFUSED],
        "a save lowers only UNSAVED"
    );
    assert!(o.buys_blocked());
}

#[tokio::test]
async fn unsaved_reattempt_never_starves_other_outcomes() {
    let (orders, led, block, mut o, t0) = rig(3).await;
    let line = |qty| FillLine {
        ref_id: 9,
        symbol: "AAA".into(),
        is_buy: true,
        qty,
        price: Decimal::new(5025, 2),
        product: Product::Cnc,
        epoch: EPOCH,
    };
    let calls = || block.calls.lock().unwrap().len();
    // An apply of another order's fill: answered, booked, one store call (not three).
    let (before, start) = (calls(), Instant::now());
    assert_eq!(
        o.apply(&orders, fill(9, 4), t0).await,
        Ok(OutcomeResult::Applied)
    );
    assert!(
        start.elapsed() < 3 * IO,
        "one io budget, not one per unsaved raise"
    );
    assert_eq!(calls() - before, 1);
    assert_eq!(*led.lines.lock().unwrap(), vec![line(4)]);
    // A held fill of that order answered by a retry, still one store call.
    led.down.store(true, SeqCst);
    assert_eq!(
        o.apply(&orders, fill(9, 10), t0).await,
        Ok(OutcomeResult::Pending)
    );
    led.down.store(false, SeqCst);
    let (before, start) = (calls(), Instant::now());
    let got = o.retry(&orders, t0).await;
    assert!(start.elapsed() < 3 * IO);
    assert_eq!(got, vec![(IntentId(9), Ok(OutcomeResult::Applied))]);
    assert_eq!(calls() - before, 1);
    assert_eq!(*led.lines.lock().unwrap(), vec![line(4), line(6)]);
    assert_eq!(o.alarm_codes(), BOTH);
}

/// The unsaved list is shortened in one place only, right after an `Ok` raise (tech lead
/// 2026-12-20, AC-79 ruling Q1).
#[test]
fn unsaved_shrinks_only_after_an_ok_raise() {
    let src: String = include_str!("../outcomes.rs")
        .split("#[cfg(test)]")
        .next()
        .unwrap()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let shrinks = [
        "pop_front",
        "pop_back",
        "remove",
        "truncate",
        "drain",
        "retain",
        "clear",
    ]
    .iter()
    .map(|m| src.matches(&format!("self.unsaved.{m}(")).count())
    .sum::<usize>();
    assert_eq!(shrinks, 1);
    let ok_then_pop = concat!(
        "matches!(timeout(self.io,write).await,",
        "Ok(Ok(()))", // the pattern
        ")",          // closes matches!
        "{return;}self.unsaved.pop_front();"
    );
    assert!(src.contains(ok_then_pop));
}

fn ns(t: DateTime<Tz>) -> i64 {
    t.timestamp_nanos_opt().unwrap()
}
