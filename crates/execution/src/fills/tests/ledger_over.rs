use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::time::Duration;

use chrono::DateTime;
use chrono_tz::Tz;

use super::*;
use crate::fills::outcomes::Outcomes;
use crate::types::{OrderIntent, OrderKind};

/// Ledger that already holds `booked` for every id and counts `book` calls.
struct Over {
    booked: u32,
    book_calls: AtomicU32,
}

impl FillLedger for Over {
    fn booked_qty(&self, _: u128) -> LedgerFut<'_, u32> {
        let booked = self.booked;
        Box::pin(async move { Ok(booked) })
    }
    fn book(&self, _: FillLine) -> LedgerFut<'_, ()> {
        self.book_calls.fetch_add(1, SeqCst);
        Box::pin(async { Ok(()) })
    }
}

/// Order 1, a buy of 10 AAA in CNC, in `state`; an engine over a ledger holding `booked`.
async fn rig(state: &str, booked: u32) -> (MemOrders, Arc<Over>, Outcomes, DateTime<Tz>) {
    let now = crate::pipeline::fakes::start();
    let orders = MemOrders::default();
    let intent = OrderIntent {
        id: IntentId(1),
        symbol: "AAA".into(),
        side: bazaar_risk::types::Side::Buy,
        qty: 10,
        kind: OrderKind::Market,
        product: Product::Cnc,
        reduce_only: false,
        created_at: now,
    };
    let rec = OrderRecord {
        intent_id: 1,
        version: 0,
        state: state.into(),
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
    let ledger = Arc::new(Over {
        booked,
        book_calls: AtomicU32::new(0),
    });
    let io = Duration::from_millis(50);
    let o = Outcomes::open(ledger.clone(), 4, io, Arc::new(EmptyBlock)).await;
    (orders, ledger, o, now)
}

fn fill(cumulative_qty: u32) -> OrderOutcome {
    OrderOutcome {
        intent_id: IntentId(1),
        kind: OutcomeKind::Fill { cumulative_qty },
        symbol: "AAA".into(),
        is_buy: true,
        product: Product::Cnc,
        price: Decimal::ONE,
        synthetic_square_off: false,
        send_epoch: 1,
    }
}

/// AC-75: a ledger already holding more than the order quantity (12 of 10) refuses a fill whose
/// own cumulative is in range as `Overfill`, before `book`; the row, version and held set stay.
#[tokio::test]
async fn ledger_above_order_qty_is_overfill_before_book() {
    let (orders, ledger, mut o, now) = rig("partially_filled", 12).await;
    assert_eq!(
        o.apply(&orders, fill(10), now).await,
        Err(OutcomeError::Overfill)
    );
    assert_eq!(o.alarm_codes(), vec![ALARM_OVERFILL_REFUSED]);
    assert_eq!((ledger.book_calls.load(SeqCst), o.held_len()), (0, 0));
    let row = orders.get(1).await.unwrap().unwrap();
    assert_eq!((row.version, row.state.as_str()), (0, "partially_filled"));
}

/// AC-75 (TS-405-3): a Sent row whose ledger already holds 8 takes a late cumulative of 4: no
/// line is booked (nothing above 8), and the row follows the ledger to `partially_filled`.
#[tokio::test]
async fn cumulative_below_booked_books_nothing_and_moves_the_row() {
    let (orders, ledger, mut o, now) = rig("sent", 8).await;
    assert_eq!(
        o.apply(&orders, fill(4), now).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!((ledger.book_calls.load(SeqCst), o.held_len()), (0, 0));
    assert!(o.alarm_codes().is_empty(), "{:?}", o.alarm_codes());
    let row = orders.get(1).await.unwrap().unwrap();
    assert_eq!((row.version, row.state.as_str()), (1, "partially_filled"));
}
