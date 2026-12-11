//! Replaced square-offs (PR 305 fix rounds): the watch lets go of them, and a replacement that
//! could not be queued is retried on every call until it is queued or the symbol is flat.

use super::*;
use crate::executor::{ClockOutcome, TickOutcome};
use crate::watch::SquareOffWatch;
use bazaar_execution::executor::ExecError;

/// RISK-305-4 / SEC-305-1 (`cancelled_blocked_squareoff_leaves_the_watch`) / CR-305-2: a
/// blocked square-off that the clock replaces leaves the watch; its replacement is tracked in
/// its own right and clears on its complete fill.
#[test]
fn cancelled_blocked_square_off_clears_its_watch_entry() {
    let mut w = SquareOffWatch::default();
    let blocked = |id| TickOutcome {
        blocked_square_offs: vec![(IntentId(id), ExecError::Storage)],
        ..TickOutcome::default()
    };
    w.on_tick(&blocked(1));
    let mut out = ClockOutcome::default();
    out.square_off.replaced = vec![IntentId(1)];
    out.square_off.queued = vec![(IntentId(2), "ABC".into(), 4)];
    w.on_clock(&out);
    assert_eq!(w.outstanding(), 0, "X replaced, Y not blocked yet");
    w.on_tick(&blocked(2));
    assert_eq!(w.outstanding(), 1, "Y blocked");
    let fill = SimFill {
        id: IntentId(2),
        symbol: "ABC".into(),
        side: Side::Sell,
        qty: 4,
        price: d("100"),
        product: Product::Mis,
        at: at(13, 31, 0),
        complete: true,
        reason: FillReason::SquareOff,
    };
    w.on_tick(&TickOutcome {
        fills: vec![fill],
        ..TickOutcome::default()
    });
    assert_eq!(w.outstanding(), 0, "Y filled: nothing outstanding");
}

/// A replacement that could not be queued (no spec) stays failed on every later call, also
/// after the day's run is done, until it is queued; it is never dropped while the symbol is open.
#[test]
fn failed_replacement_is_retried_on_every_call_until_queued() {
    let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
    mis_long(&mut b, 3);
    let first = so.on_clock(at(13, 30, 0), &mut b);
    mis_long(&mut b, 1);
    b.specs.clear();
    let failed = |replaced| SquareOffRun {
        replaced,
        failed: vec!["ABC".into()],
        ..SquareOffRun::default()
    };
    assert_eq!(
        so.on_clock(at(13, 31, 0), &mut b),
        failed(vec![first.queued[0].0])
    );
    assert_eq!(
        so.on_clock(at(13, 32, 0), &mut b),
        failed(vec![]),
        "retried, still no spec"
    );
    b.specs.insert("ABC".into(), spec());
    let run = so.on_clock(at(13, 33, 0), &mut b);
    assert_eq!(run.queued, vec![(run.queued[0].0, "ABC".into(), 4)]);
    assert_eq!(so.on_clock(at(13, 34, 0), &mut b), SquareOffRun::default());
}

/// TS-330-2: on a call that is not full (before the square-off time) a symbol queued again only
/// because its square-off went stale is not carried, so its user's working MIS order stays: the
/// replacement is queued for the full net and nothing is cancelled.
#[test]
fn requeued_stale_square_off_keeps_the_users_working_mis_order() {
    let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
    mis_long(&mut b, 3);
    let stale = WorkingOrder {
        product: Product::Mis,
        square_off: true,
        ..order(8, Side::Sell, 2, OrderKind::Market)
    };
    let user = WorkingOrder {
        product: Product::Mis,
        ..order(9, Side::Sell, 1, OrderKind::Limit(d("110")))
    };
    b.orders.extend([stale, user]);
    let run = so.on_clock(at(10, 1, 0), &mut b);
    assert_eq!(run.replaced, [IntentId(8)], "{run:?}");
    assert!(run.cancelled.is_empty() && !run.overdue, "{run:?}");
    assert_eq!(run.queued, [(run.queued[0].0, "ABC".to_owned(), 3)]);
    let working: Vec<_> = b.orders.iter().map(|o| o.id).collect();
    assert_eq!(working, [IntentId(9), run.queued[0].0]);
}
