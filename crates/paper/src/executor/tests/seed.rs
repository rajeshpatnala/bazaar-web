//! AC-65 (slice 3g, PR 330): a restored carry without a spec, and a carried symbol's own working
//! MIS orders when its square-off is queued on a call that is not full.

use super::{intent, restored_ledger, restored_rig, tick_at};
use crate::executor::*;
use crate::fill::tests::{at, tick};

/// RISK-330-2: an earlier-day MIS with no spec is carried but cannot be queued: every call
/// before the square-off time reports it overdue and failed, and queues nothing.
#[tokio::test]
async fn restored_stale_mis_without_spec_stays_overdue() {
    let r = restored_rig(&[("GONE", Product::Mis, 5, 1)]).await;
    for call in 0..2 {
        r.clock.set(at(10, 0, call));
        let run = r.ex.on_clock().await.square_off;
        assert!(run.overdue, "call {call}: {run:?}");
        assert_eq!(run.failed, ["GONE"], "call {call}");
        assert!(run.queued.is_empty(), "call {call}: {run:?}");
    }
    assert_eq!(r.ex.position("GONE", Product::Mis), 5);
}

/// AC-55: held symbols with no spec are counted once per symbol (CNC and MIS of one symbol are
/// one), a held symbol with a spec is not, and a flat one stops counting.
#[tokio::test]
async fn held_without_spec_counts_symbols_the_source_cannot_serve() {
    let r = restored_rig(&[
        ("GONE", Product::Cnc, 5, 1),
        ("GONE", Product::Mis, 5, 1),
        ("GONE2", Product::Cnc, 5, 1),
        ("ABC", Product::Cnc, 10, 1),
    ])
    .await;
    assert_eq!(r.ex.held_without_spec(), 2);
    lock(&r.ex.book).set_positions(&[("GONE".into(), Product::Cnc, 5)]);
    assert_eq!(r.ex.held_without_spec(), 1);
    lock(&r.ex.book).set_positions(&[]);
    assert_eq!(r.ex.held_without_spec(), 0);
}

/// CR-330-1, SEC-330-1: a reduce-only MIS sell working on a carried symbol between the seed and
/// the first clock call (not due, not a new date) is cancelled before its square-off is queued,
/// so the two cannot sell 15 of the 10 held; another symbol's order and its own CNC sell stay.
#[tokio::test]
async fn restored_carry_cancels_working_mis_before_queuing() {
    let r = restored_rig(&[("ABC", Product::Cnc, 10, 1), ("ABC", Product::Mis, 10, 1)]).await;
    tick_at(&r, "100", 1000, 0).await;
    let mut xyz = tick("100", 1000, 0);
    xyz.symbol = "XYZ".into();
    r.ex.on_tick(&xyz).await;
    let sell = OrderIntent {
        reduce_only: true,
        ..intent(1, Side::Sell, 5, OrderKind::Market, Product::Mis)
    };
    r.ex.accept(&sell).await.unwrap();
    let buy = OrderIntent {
        symbol: "XYZ".into(),
        ..intent(2, Side::Buy, 5, OrderKind::Market, Product::Mis)
    };
    r.ex.accept(&buy).await.unwrap();
    let cnc = OrderIntent {
        reduce_only: true,
        ..intent(3, Side::Sell, 5, OrderKind::Market, Product::Cnc)
    };
    r.ex.accept(&cnc).await.unwrap();
    let run = r.ex.on_clock().await.square_off;
    assert_eq!(run.cancelled, [IntentId(1)], "{run:?}");
    assert_eq!(run.queued, [(run.queued[0].0, "ABC".to_owned(), 10)]);
    let working: Vec<_> = lock(&r.ex.book).orders.iter().map(|o| o.id).collect();
    assert_eq!(working, [IntentId(2), IntentId(3), run.queued[0].0]);
}

/// TS-330-1: a refused second seed (an empty restore) keeps the first seed's carry: the
/// earlier-day MIS is still overdue and queued on the next clock call, never wiped.
#[tokio::test]
async fn refused_seed_keeps_the_seeded_carry() {
    let r = restored_rig(&[("ABC", Product::Mis, 5, 1)]).await;
    let (_, empty) = restored_ledger(&[]).await;
    let refused = Err(ExecError::InvalidInput(SEED_AFTER_START));
    assert_eq!(r.ex.seed_positions(&empty), refused);
    let run = r.ex.on_clock().await.square_off;
    assert!(run.overdue, "{run:?}");
    assert_eq!(run.queued, [(run.queued[0].0, "ABC".to_owned(), 5)]);
    assert_eq!(r.ex.position("ABC", Product::Mis), 5);
}
