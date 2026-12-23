//! Developer test for AC-78 (d): a refusal at a time with no nanosecond form is never written
//! with a made-up time; it raises `ALARM_LEDGER_BLOCK_UNSAVED` and the answer is unchanged.

use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::time::Duration;

use chrono::TimeZone;

use super::*;
use crate::fills::outcomes::Outcomes;
use crate::types::{OrderIntent, OrderKind};

/// Ledger whose `booked_qty` refuses as `Corrupt`.
struct Refuses;

impl FillLedger for Refuses {
    fn booked_qty(&self, _: u128) -> LedgerFut<'_, u32> {
        Box::pin(async { Err(LedgerFault::Refused(LedgerRefusal::Corrupt)) })
    }
    fn book(&self, _: FillLine) -> LedgerFut<'_, ()> {
        Box::pin(async { Ok(()) })
    }
}

/// Empty block that counts writes.
#[derive(Default)]
struct Counting(AtomicU32);

#[allow(clippy::unused_async_trait_impl)] // nothing to await
impl LedgerBlockRepo for Counting {
    async fn get(&self) -> Result<bool, RepoError> {
        Ok(false)
    }
    async fn raise(&self, _: u128, _: &str, _: i64) -> Result<(), RepoError> {
        self.0.fetch_add(1, SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn refusal_at_a_time_without_ns_is_unsaved_and_not_written() {
    // 2300 is past the last instant an i64 of nanoseconds can hold (2262).
    let now = chrono_tz::Asia::Kolkata
        .with_ymd_and_hms(2300, 1, 1, 10, 0, 0)
        .unwrap();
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
    let block = Arc::new(Counting::default());
    let io = Duration::from_millis(50);
    let mut o = Outcomes::open(Arc::new(Refuses), 4, io, block.clone()).await;
    let outcome = OrderOutcome {
        intent_id: IntentId(1),
        kind: OutcomeKind::Fill { cumulative_qty: 4 },
        symbol: "AAA".into(),
        is_buy: true,
        product: Product::Cnc,
        price: Decimal::ONE,
        synthetic_square_off: false,
        send_epoch: 1,
    };
    assert_eq!(
        o.apply(&orders, outcome, now).await,
        Err(OutcomeError::LedgerRefused {
            rule: LedgerRefusal::Corrupt
        })
    );
    assert_eq!(block.0.load(SeqCst), 0, "no event with a made-up time");
    assert_eq!(
        o.alarm_codes(),
        vec![ALARM_LEDGER_BLOCK_UNSAVED, ALARM_LEDGER_REFUSED]
    );
}
