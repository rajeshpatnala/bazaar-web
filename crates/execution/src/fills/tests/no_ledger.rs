use super::*;

/// CR-393-2: with no ledger wired both calls fail as retryable, so a fill is held, not lost.
#[tokio::test]
async fn no_ledger_fails_both_calls_as_unavailable() {
    let line = FillLine {
        ref_id: 1,
        symbol: "AAA".into(),
        is_buy: true,
        qty: 1,
        price: Decimal::ONE,
        product: Product::Cnc,
        epoch: 1,
    };
    let l = NoLedger;
    assert_eq!(l.booked_qty(1).await, Err(LedgerFault::Unavailable));
    assert_eq!(l.book(line).await, Err(LedgerFault::Unavailable));
}
