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

// ---- Slice 3f: stale square-off guards (AC-58, AC-59) ----

fn sq(id: u128, symbol: &str, side: Side, qty: u32, product: Product) -> WorkingOrder {
    WorkingOrder {
        symbol: symbol.into(),
        product,
        square_off: true,
        accepted_at: at(13, 30, 0),
        ..order(id, side, qty, OrderKind::Market)
    }
}

fn mis_tick(s: u32) -> crate::fill::Tick {
    crate::fill::Tick {
        at: at(13, 31, s),
        ..crate::fill::tests::tick("100", 1_000_000, 0)
    }
}

fn run_tick(b: &mut WorkingBook, t: &crate::fill::Tick) -> Vec<SimFill> {
    FillSimulator::new(crate::fill::tests::cfg()).on_tick(t, t.at, &crate::fill::tests::cal(), b)
}

fn tick_fills(b: &mut WorkingBook, s: u32) -> Vec<SimFill> {
    run_tick(b, &mis_tick(s))
}

fn put_qty(b: &mut WorkingBook, side: Side, qty: u32, product: Product) {
    b.record(&SimFill {
        id: IntentId(60),
        symbol: "ABC".into(),
        side,
        qty,
        price: d("100"),
        product,
        at: at(10, 0, 2),
        complete: true,
        reason: FillReason::Market,
    });
}

fn put(b: &mut WorkingBook, symbol: &str, side: Side, product: Product) {
    b.specs.insert(symbol.into(), spec());
    b.record(&SimFill {
        id: IntentId(9),
        symbol: symbol.into(),
        side,
        qty: 1,
        price: d("100"),
        product,
        at: at(10, 0, 1),
        complete: true,
        reason: FillReason::Market,
    });
}

fn next(m: u32) -> DateTime<Tz> {
    day1(8, m)
}

fn day1(h: u32, m: u32) -> DateTime<Tz> {
    at(h, m, 0) + chrono::Duration::days(1)
}

/// AC-58: a queued square-off that no longer closes the MIS net never fills on a tick, whatever
/// made it stale (side flipped, unfilled qty above the net, symbol flat), also on a second tick;
/// the book (orders, positions, CNC) is unchanged; the next clock call replaces it with the full
/// net; a square-off that still closes its net fills (the guard is not a blanket block).
/// Cash and charges live in the account, which only sees fills: no fill, no movement.
#[test]
fn stale_square_off_never_fills_on_a_tick() {
    // (a) side flipped by a user fill: net short 3, the queued sell 3 would add to the short.
    let mut b = WorkingBook::default();
    mis_long(&mut b, 3);
    put_qty(&mut b, Side::Sell, 6, Product::Mis);
    assert_eq!(b.position("ABC", Product::Mis), -3);
    b.orders.push(sq(70, "ABC", Side::Sell, 3, Product::Mis));
    let before = b.orders.clone();
    assert!(
        tick_fills(&mut b, 0).is_empty(),
        "flipped side must not fill"
    );
    assert!(
        tick_fills(&mut b, 1).is_empty(),
        "second tick must not fill either"
    );
    assert_eq!(b.orders, before, "no partial fill left on the order");
    assert_eq!(b.position("ABC", Product::Mis), -3, "no deeper short");
    let mut so = SquareOff::new(vt(13, 30));
    let run = so.on_clock(at(13, 32, 0), &mut b);
    assert_eq!(run.replaced, [IntentId(70)], "{run:?}");
    assert_eq!(run.queued.len(), 1, "{run:?}");
    let q = &b.orders[0];
    assert_eq!(
        (q.side, q.qty, q.filled, q.square_off),
        (Side::Buy, 3, 0, true)
    );

    // (b) unfilled qty above the net: sell 5 against a long 3 would open a short 2.
    let mut b = WorkingBook::default();
    mis_long(&mut b, 3);
    b.orders.push(sq(71, "ABC", Side::Sell, 5, Product::Mis));
    let before = b.orders.clone();
    assert!(tick_fills(&mut b, 0).is_empty(), "oversized must not fill");
    assert_eq!(b.orders, before);
    assert_eq!(b.position("ABC", Product::Mis), 3);
    let run = SquareOff::new(vt(13, 30)).on_clock(at(13, 32, 0), &mut b);
    assert_eq!(run.replaced, [IntentId(71)], "{run:?}");
    let q = &b.orders[0];
    assert_eq!((q.side, q.qty, q.filled), (Side::Sell, 3, 0), "full net");

    // (c) MIS flat, same symbol held in CNC: nothing fills, CNC untouched.
    let mut b = WorkingBook::default();
    b.specs.insert("ABC".into(), spec());
    put_qty(&mut b, Side::Buy, 4, Product::Cnc);
    b.orders.push(sq(72, "ABC", Side::Sell, 3, Product::Mis));
    assert!(tick_fills(&mut b, 0).is_empty(), "flat MIS must not fill");
    assert!(tick_fills(&mut b, 1).is_empty());
    assert_eq!(b.position("ABC", Product::Cnc), 4);
    assert_eq!(b.position("ABC", Product::Mis), 0, "no short opened");
    assert_eq!(b.orders.len(), 1);
    assert_eq!(b.orders[0].filled, 0);

    // (d) still closes its net: fills, as a sell on a long, and with part already filled.
    let mut b = WorkingBook::default();
    mis_long(&mut b, 3);
    b.orders.push(sq(73, "ABC", Side::Sell, 3, Product::Mis));
    let fills = tick_fills(&mut b, 0);
    assert!(!fills.is_empty(), "a valid square-off must still fill");
    assert!(
        fills
            .iter()
            .all(|f| f.reason == FillReason::SquareOff && f.side == Side::Sell && f.qty <= 3)
    );
    let mut b = WorkingBook::default();
    mis_long(&mut b, 1);
    let mut part = sq(74, "ABC", Side::Sell, 3, Product::Mis);
    part.filled = 2;
    b.orders.push(part);
    assert!(!tick_fills(&mut b, 0).is_empty(), "unfilled 1 closes net 1");
}

/// AC-59: a carried symbol goes flat and reopens in the same direction and qty between two clock
/// calls before the square-off time: its carry is gone, it is not overdue, the old square-off is
/// replaced (the executor audits `replaced` as `square_off_replaced`), and today's position is
/// held (no tick closes it) until the square-off time, when it is queued for the full net.
#[test]
fn reopened_carried_symbol_drops_its_old_square_off() {
    let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
    mis_long(&mut b, 3);
    assert_eq!(so.on_clock(at(10, 0, 0), &mut b), SquareOffRun::default());
    let first = so.on_clock(day1(8, 0), &mut b);
    assert!(first.overdue, "{first:?}");
    let old = first.queued[0].0;
    put_qty(&mut b, Side::Sell, 3, Product::Mis);
    put_qty(&mut b, Side::Buy, 3, Product::Mis);
    assert_eq!(b.position("ABC", Product::Mis), 3);
    let run = so.on_clock(day1(8, 5), &mut b);
    assert!(!run.overdue, "carry gone: {run:?}");
    assert_eq!(run.replaced, [old], "old square-off cancelled: {run:?}");
    assert!(run.queued.is_empty() && run.cancelled.is_empty(), "{run:?}");
    assert!(b.orders.iter().all(|o| !o.square_off), "none left queued");
    assert_eq!(b.position("ABC", Product::Mis), 3, "today's position held");
    // No tick before the time can close it.
    let mut t = mis_tick(0);
    t.at = day1(9, 0);
    let fills = run_tick(&mut b, &t);
    assert!(fills.is_empty(), "{fills:?}");
    // At the square-off time it is queued for the full net.
    let due = so.on_clock(day1(13, 30), &mut b);
    assert_eq!(due.queued.len(), 1, "{due:?}");
    assert!(!due.overdue, "{due:?}");
    assert_eq!(
        (b.orders[0].side, b.orders[0].qty, b.orders[0].square_off),
        (Side::Sell, 3, true)
    );
}

/// AC-59 negative (two symbols): only the symbol that went flat loses its square-off; the one
/// still carried keeps its queued square-off and the book stays overdue. Cancelling all fails.
#[test]
fn only_the_reopened_symbol_loses_its_carried_square_off() {
    let mut b = WorkingBook::default();
    put(&mut b, "ABC", Side::Buy, Product::Mis);
    put(&mut b, "XYZ", Side::Buy, Product::Mis);
    let mut so = SquareOff::new(vt(13, 30));
    assert_eq!(so.on_clock(at(10, 0, 0), &mut b), SquareOffRun::default());
    let first = so.on_clock(next(0), &mut b);
    let id_of = |s: &str| first.queued.iter().find(|q| q.1 == s).unwrap().0;
    let (abc, xyz) = (id_of("ABC"), id_of("XYZ"));
    put(&mut b, "ABC", Side::Sell, Product::Mis);
    put(&mut b, "ABC", Side::Buy, Product::Mis);
    let run = so.on_clock(next(5), &mut b);
    assert_eq!(run.replaced, [abc], "only ABC: {run:?}");
    assert!(run.overdue, "XYZ still carried: {run:?}");
    assert!(run.queued.is_empty(), "{run:?}");
    let left: Vec<_> = (b.orders.iter().filter(|o| o.square_off))
        .map(|o| o.id)
        .collect();
    assert_eq!(left, [xyz], "XYZ keeps its square-off");
}

/// AC-59 flip: the carried symbol reopens in the OPPOSITE direction. Its carry is dropped and the
/// old square-off cancelled (`replaced`, audited with the fixed reason `square_off_replaced`);
/// nothing is queued before the square-off time; a symbol that stays carried is not replaced.
#[test]
fn flipped_carried_symbol_drops_its_old_square_off() {
    let mut b = WorkingBook::default();
    put(&mut b, "ABC", Side::Buy, Product::Mis);
    put(&mut b, "XYZ", Side::Buy, Product::Mis);
    let mut so = SquareOff::new(vt(13, 30));
    so.on_clock(at(10, 0, 0), &mut b);
    let first = so.on_clock(next(0), &mut b);
    let abc = first.queued.iter().find(|q| q.1 == "ABC").unwrap().0;
    put(&mut b, "ABC", Side::Sell, Product::Mis);
    put(&mut b, "ABC", Side::Sell, Product::Mis); // long 1 -> short 1
    assert_eq!(b.position("ABC", Product::Mis), -1);
    let run = so.on_clock(next(5), &mut b);
    assert_eq!(run.replaced, [abc], "{run:?}");
    assert!(run.queued.is_empty(), "held until the time: {run:?}");
    assert!(run.overdue, "XYZ still carried: {run:?}");
}
