use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::time::Duration;

use super::*;
use crate::fills::outcomes::Outcomes;
use crate::types::{OrderIntent, OrderKind};

/// Ledger that already holds 12 for every id and counts `book` calls.
#[derive(Default)]
struct Over {
    book_calls: AtomicU32,
}

impl FillLedger for Over {
    fn booked_qty(&self, _: u128) -> LedgerFut<'_, u32> {
        Box::pin(async { Ok(12) })
    }
    fn book(&self, _: FillLine) -> LedgerFut<'_, ()> {
        self.book_calls.fetch_add(1, SeqCst);
        Box::pin(async { Ok(()) })
    }
}

/// AC-75: a ledger already holding more than the order quantity (12 of 10) refuses a fill whose
/// own cumulative is in range as `Overfill`, before `book`; the row, version and held set stay.
#[tokio::test]
async fn ledger_above_order_qty_is_overfill_before_book() {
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
        state: "partially_filled".into(),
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
    let ledger = Arc::new(Over::default());
    let mut o = Outcomes::new(ledger.clone(), 4, Duration::from_millis(50));
    let outcome = OrderOutcome {
        intent_id: IntentId(1),
        kind: OutcomeKind::Fill { cumulative_qty: 10 },
        symbol: "AAA".into(),
        is_buy: true,
        product: Product::Cnc,
        price: Decimal::ONE,
        synthetic_square_off: false,
        send_epoch: 1,
    };
    assert_eq!(
        o.apply(&orders, outcome, now).await,
        Err(OutcomeError::Overfill)
    );
    assert_eq!(o.alarm_codes(), vec![ALARM_OVERFILL_REFUSED]);
    assert_eq!((ledger.book_calls.load(SeqCst), o.held_len()), (0, 0));
    let row = orders.get(1).await.unwrap().unwrap();
    assert_eq!((row.version, row.state.as_str()), (0, "partially_filled"));
}
