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

fn tick_for(symbol: &str, when: DateTime<Tz>) -> crate::fill::Tick {
    crate::fill::Tick {
        symbol: symbol.into(),
        at: when,
        ..crate::fill::tests::tick("100", 1_000_000, 0)
    }
}

/// A user fill of `qty` shares on ABC (MIS), booked as the account would.
fn user_fill(b: &mut WorkingBook, side: Side, qty: u32) {
    put_qty(b, side, qty, Product::Mis);
}

fn square_offs(b: &WorkingBook) -> Vec<&WorkingOrder> {
    b.orders.iter().filter(|o| o.square_off).collect()
}

/// AC-58: a queued square-off that no longer closes the MIS net never fills on a tick, whatever
/// made it stale (side flipped, unfilled qty above the net, symbol flat), also on a second tick;
/// the book (orders, positions, CNC) is unchanged; a square-off that still closes its net fills
/// (the guard is not a blanket block). Cash and charges live in the account, which only sees
/// fills: no fill, no movement.
#[test]
fn stale_square_off_never_fills_on_a_tick() {
    // (a) side flipped by a user fill: net short 3, the queued sell 3 would add to the short.
    let mut b = WorkingBook::default();
    mis_long(&mut b, 3);
    put_qty(&mut b, Side::Sell, 6, Product::Mis);
    assert_eq!(b.position("ABC", Product::Mis), -3);
    b.orders.push(sq(70, "ABC", Side::Sell, 3, Product::Mis));
    let before = b.orders.clone();
    assert!(tick_fills(&mut b, 0).is_empty(), "flipped side filled");
    assert!(tick_fills(&mut b, 1).is_empty(), "second tick filled");
    assert_eq!(b.orders, before, "no partial fill left on the order");
    assert_eq!(b.position("ABC", Product::Mis), -3, "no deeper short");

    // (b) unfilled qty above the net: sell 5 against a long 3 would open a short 2.
    let mut b = WorkingBook::default();
    mis_long(&mut b, 3);
    b.orders.push(sq(71, "ABC", Side::Sell, 5, Product::Mis));
    let before = b.orders.clone();
    assert!(tick_fills(&mut b, 0).is_empty(), "oversized filled");
    assert_eq!(b.orders, before);
    assert_eq!(b.position("ABC", Product::Mis), 3);

    // (c) MIS flat, same symbol held in CNC: nothing fills, CNC untouched, no short opened.
    let mut b = WorkingBook::default();
    b.specs.insert("ABC".into(), spec());
    put_qty(&mut b, Side::Buy, 10, Product::Cnc);
    b.orders.push(sq(72, "ABC", Side::Sell, 10, Product::Mis));
    assert!(tick_fills(&mut b, 0).is_empty(), "flat MIS filled");
    assert!(
        tick_fills(&mut b, 1).is_empty(),
        "flat MIS filled on tick 1"
    );
    assert_eq!(b.position("ABC", Product::Cnc), 10, "CNC untouched");
    assert_eq!(b.position("ABC", Product::Mis), 0, "no short opened");
    assert_eq!(b.orders.len(), 1);
    assert_eq!(b.orders[0].filled, 0);

    // (d) still closes its net: every field of the fill (slipped sell price, qty, reason).
    let mut b = WorkingBook::default();
    mis_long(&mut b, 3);
    b.orders.push(sq(73, "ABC", Side::Sell, 3, Product::Mis));
    let fills = tick_fills(&mut b, 0);
    assert_eq!(fills.len(), 1, "a valid square-off must still fill");
    let f = &fills[0];
    assert_eq!(
        (f.id, f.side, f.qty, f.reason, f.complete, f.product),
        (
            IntentId(73),
            Side::Sell,
            3,
            FillReason::SquareOff,
            true,
            Product::Mis
        )
    );
    assert_eq!(f.price, d("99.9"), "100 less 10 bps slippage");
    b.record(f);
    assert_eq!(b.position("ABC", Product::Mis), 0, "flat after the fill");
}

/// AC-58 (every class): queued by the real clock path at 13:30, then a user fill makes it stale.
/// Ticks before the next clock call never fill it (also not the second tick); the next call (same
/// `SquareOff`, its day's run already done) replaces it and queues the full net on the closing
/// side, nothing when flat. `replaced` is what the executor audits as `square_off_replaced`.
#[test]
fn stale_square_off_classes_are_replaced_with_the_full_net() {
    // (class, user fill after the queue, qty, MIS net, what the repair queues)
    let cases = [
        ("flat", Side::Sell, 10, 0, None),
        ("flipped", Side::Sell, 20, -10, Some((Side::Buy, 10))),
        ("lowered", Side::Sell, 4, 6, Some((Side::Sell, 6))),
        ("raised", Side::Buy, 5, 15, Some((Side::Sell, 15))),
    ];
    for (class, side, qty, net, want) in cases {
        let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
        mis_long(&mut b, 10);
        let first = so.on_clock(at(13, 30, 0), &mut b);
        let old = first.queued[0].0;
        assert_eq!(first.queued[0].2, 10, "{class}: setup");
        user_fill(&mut b, side, qty);
        assert_eq!(b.position("ABC", Product::Mis), net, "{class}: setup net");
        let before = b.orders.clone();
        assert!(tick_fills(&mut b, 0).is_empty(), "{class}: first tick");
        assert!(tick_fills(&mut b, 1).is_empty(), "{class}: second tick");
        assert_eq!(b.orders, before, "{class}: filled stays 0, book same");
        assert_eq!(b.position("ABC", Product::Mis), net, "{class}: net moved");
        let run = so.on_clock(at(13, 32, 0), &mut b);
        assert_eq!(run.replaced, [old], "{class}: {run:?}");
        assert!(run.cancelled.is_empty() && run.failed.is_empty(), "{class}");
        let got: Vec<_> = square_offs(&b).iter().map(|o| (o.side, o.qty)).collect();
        let want: Vec<_> = want.into_iter().collect();
        assert_eq!(got, want, "{class}: {run:?}");
        assert_eq!(run.queued.len(), got.len(), "{class}: exactly one or none");
        assert!(b.orders.iter().all(|o| o.filled == 0), "{class}");
    }
}

/// AC-58 raised class on one tick: long 10, square-off SELL 10, a user MIS buy 5 (net 15): a tick
/// before the next call gives no `SquareOff` fill, then exactly one SELL 15 replaces it.
#[test]
fn stale_square_off_never_fills_on_a_tick_when_the_net_was_raised() {
    let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
    mis_long(&mut b, 10);
    let old = so.on_clock(at(13, 30, 0), &mut b).queued[0].0;
    user_fill(&mut b, Side::Buy, 5);
    let fills = run_tick(&mut b, &tick_for("ABC", at(13, 30, 1)));
    assert!(fills.is_empty(), "{fills:?}");
    assert_eq!(b.orders.iter().find(|o| o.id == old).unwrap().filled, 0);
    assert_eq!(b.position("ABC", Product::Mis), 15);
    let run = so.on_clock(at(13, 31, 0), &mut b);
    assert_eq!(run.replaced, [old], "replaced, not cancelled: {run:?}");
    assert!(run.cancelled.is_empty(), "{run:?}");
    assert_eq!(run.queued.len(), 1, "{run:?}");
    assert_eq!(
        (b.orders[0].side, b.orders[0].qty, b.orders[0].square_off),
        (Side::Sell, 15, true)
    );
}

/// AC-58 pitfall 7: an exit is never blocked. A square-off partly filled (4 of 10, net 6) still
/// fills on the next tick. Every field that moves.
#[test]
fn partly_filled_square_off_still_fills_the_rest_on_the_next_tick() {
    let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
    mis_long(&mut b, 10);
    let id = so.on_clock(at(13, 30, 0), &mut b).queued[0].0;
    let part = SimFill {
        id,
        symbol: "ABC".into(),
        side: Side::Sell,
        qty: 4,
        price: d("99.9"),
        product: Product::Mis,
        at: at(13, 30, 30),
        complete: false,
        reason: FillReason::SquareOff,
    };
    b.orders[0].filled = 4;
    b.record(&part);
    assert_eq!(b.position("ABC", Product::Mis), 6);
    let fills = run_tick(&mut b, &tick_for("ABC", at(13, 31, 0)));
    assert_eq!(fills.len(), 1, "an exit is never blocked: {fills:?}");
    let f = &fills[0];
    assert_eq!(
        (f.id, f.side, f.qty, f.reason, f.complete),
        (id, Side::Sell, 6, FillReason::SquareOff, true)
    );
    assert_eq!(f.price, d("99.9"), "slipped sell price");
    b.record(f);
    assert_eq!(b.position("ABC", Product::Mis), 0, "closed past the part");
    assert!(b.orders.is_empty(), "complete order retired");
}

/// AC-58 per symbol: a stale ABC square-off does not stop XYZ's matching one from filling.
#[test]
fn stale_square_off_on_one_symbol_does_not_block_another() {
    let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
    mis_long(&mut b, 3);
    put(&mut b, "XYZ", Side::Buy, Product::Mis);
    let run = so.on_clock(at(13, 30, 0), &mut b);
    assert_eq!(run.queued.len(), 2, "{run:?}");
    let xyz = run.queued.iter().find(|q| q.1 == "XYZ").unwrap().0;
    user_fill(&mut b, Side::Sell, 6); // ABC long 3 -> short 3
    let stale = run_tick(&mut b, &tick_for("ABC", at(13, 31, 0)));
    assert!(stale.is_empty(), "stale square-off filled: {stale:?}");
    let fills = run_tick(&mut b, &tick_for("XYZ", at(13, 31, 0)));
    assert_eq!(fills.len(), 1, "{fills:?}");
    assert_eq!(
        (fills[0].id, fills[0].side, fills[0].qty, fills[0].reason),
        (xyz, Side::Sell, 1, FillReason::SquareOff)
    );
    assert_eq!(b.position("ABC", Product::Mis), -3, "ABC untouched");
}

/// AC-58 same tick: net 15 with a user MIS SELL 5 working ahead of a SELL 15 square-off. One tick
/// never takes the MIS net below zero (the guard keeps a running net per symbol inside the tick).
#[test]
fn one_tick_never_takes_the_mis_net_below_zero() {
    let mut b = WorkingBook::default();
    mis_long(&mut b, 15);
    let user = WorkingOrder {
        product: Product::Mis,
        accepted_at: at(13, 29, 0),
        ..order(80, Side::Sell, 5, OrderKind::Market)
    };
    b.orders.push(user);
    b.orders.push(sq(81, "ABC", Side::Sell, 15, Product::Mis));
    let fills = run_tick(&mut b, &tick_for("ABC", at(13, 31, 0)));
    assert_eq!(fills.len(), 1, "exactly one fill: {fills:?}");
    assert_eq!(
        (
            fills[0].id,
            fills[0].side,
            fills[0].qty,
            fills[0].reason,
            fills[0].complete
        ),
        (IntentId(80), Side::Sell, 5, FillReason::Market, true),
        "the user's market sell 5 fills: {fills:?}"
    );
    assert_eq!(
        b.position("ABC", Product::Mis),
        15,
        "on_tick books nothing: the executor records fills"
    );
    b.record(&fills[0]);
    assert_eq!(
        b.position("ABC", Product::Mis),
        10,
        "MIS net after the recorded fill"
    );
    let sold: i64 = fills.iter().map(|f| i64::from(f.qty)).sum();
    assert!(sold <= 15, "short opened: sold {sold} of net 15: {fills:?}");
    assert!(
        fills.iter().all(|f| f.reason != FillReason::SquareOff),
        "square-off no longer closes the net after the user's sell: {fills:?}"
    );
}

/// AC-58: the guard reads the MIS net only, never the total or CNC.
#[test]
fn stale_square_off_reads_the_mis_net_not_the_cnc_position() {
    let mut b = WorkingBook::default();
    b.specs.insert("ABC".into(), spec());
    put_qty(&mut b, Side::Buy, 10, Product::Cnc);
    b.orders.push(sq(82, "ABC", Side::Sell, 10, Product::Mis));
    assert!(tick_fills(&mut b, 0).is_empty(), "would open a 10 short");
    assert_eq!(b.position("ABC", Product::Cnc), 10);
    assert_eq!(b.position("ABC", Product::Mis), 0);
}

/// AC-59: a carried symbol goes flat and reopens in the same direction and qty between two clock
/// calls before the square-off time. A tick before the next call does not fill the old
/// square-off (AC-58 flat-count rule); at the call the carry is gone, `overdue` is false, the old
/// square-off is replaced (audited `square_off_replaced`), nothing is queued at any call before
/// the time, and at the time it is queued for the full net. No `SquareOff` fill ever.
#[test]
fn reopened_carried_symbol_drops_its_old_square_off() {
    let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
    mis_long(&mut b, 10);
    assert_eq!(so.on_clock(at(10, 0, 0), &mut b), SquareOffRun::default());
    let first = so.on_clock(day1(8, 0), &mut b);
    assert!(first.overdue, "{first:?}");
    let old = first.queued[0].0;
    user_fill(&mut b, Side::Sell, 10);
    user_fill(&mut b, Side::Buy, 10);
    assert_eq!(b.position("ABC", Product::Mis), 10);
    // A tick (in session, 10:01) between the reopen and the next call must not close today's position.
    let fills = run_tick(&mut b, &tick_for("ABC", day1(10, 1)));
    assert!(fills.is_empty(), "old square-off filled: {fills:?}");
    assert_eq!(b.position("ABC", Product::Mis), 10, "net stays 10");
    let run = so.on_clock(day1(10, 2), &mut b);
    let want = SquareOffRun {
        replaced: vec![old],
        ..SquareOffRun::default()
    };
    assert_eq!(run, want, "replaced only, not cancelled, not overdue");
    assert!(square_offs(&b).is_empty(), "none left queued");
    for (h, m) in [(10, 5), (13, 29)] {
        let r = so.on_clock(day1(h, m), &mut b);
        assert_eq!(r, SquareOffRun::default(), "{h}:{m} queues nothing");
    }
    let due = so.on_clock(day1(13, 30), &mut b);
    assert_eq!(due.queued.len(), 1, "{due:?}");
    assert!(!due.overdue, "{due:?}");
    assert_eq!(
        (b.orders[0].side, b.orders[0].qty, b.orders[0].square_off),
        (Side::Sell, 10, true)
    );
}

/// AC-59 restore path: the carry comes from `seed_mis_since` (held since an earlier IST day).
/// Flat and reopened (same side and qty) before the first clock call: the carry is gone, nothing
/// is overdue or queued until 13:30. Reopened after the first call queued its square-off: that
/// one is replaced and no tick fills it.
#[test]
fn restored_carry_reopened_same_side_drops_its_square_off() {
    let today = at(8, 0, 0).date_naive();
    let yesterday = today.pred_opt().unwrap();
    let since = [("ABC".to_owned(), yesterday)];

    // Before the first call.
    let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
    mis_long(&mut b, 10);
    so.seed_mis_since(&since, today, &b);
    user_fill(&mut b, Side::Sell, 10);
    user_fill(&mut b, Side::Buy, 10);
    assert_eq!(so.on_clock(at(10, 0, 0), &mut b), SquareOffRun::default());
    assert_eq!(so.on_clock(at(13, 29, 0), &mut b), SquareOffRun::default());
    assert_eq!(so.on_clock(at(13, 30, 0), &mut b).queued.len(), 1);

    // After the first call (its square-off is queued, overdue).
    let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
    mis_long(&mut b, 10);
    so.seed_mis_since(&since, today, &b);
    let first = so.on_clock(at(8, 0, 0), &mut b);
    assert!(first.overdue, "{first:?}");
    let old = first.queued[0].0;
    user_fill(&mut b, Side::Sell, 10);
    user_fill(&mut b, Side::Buy, 10);
    let fills = run_tick(&mut b, &tick_for("ABC", at(10, 1, 0)));
    assert!(fills.is_empty(), "old square-off filled: {fills:?}");
    assert_eq!(b.position("ABC", Product::Mis), 10);
    let run = so.on_clock(at(10, 2, 0), &mut b);
    let want = SquareOffRun {
        replaced: vec![old],
        ..SquareOffRun::default()
    };
    assert_eq!(run, want);
    assert_eq!(so.on_clock(at(13, 29, 0), &mut b), SquareOffRun::default());
    assert_eq!(so.on_clock(at(13, 30, 0), &mut b).queued.len(), 1);
}

/// AC-59 failure mode 3: a carried symbol that is never flat (partial square-off fill 4, net 6)
/// keeps its square-off at every call before the time: not replaced, not cancelled, overdue,
/// nothing queued; it fills the rest on the next tick.
#[test]
fn partly_closed_carry_keeps_its_square_off() {
    let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
    mis_long(&mut b, 10);
    so.on_clock(at(10, 0, 0), &mut b);
    let first = so.on_clock(day1(8, 0), &mut b);
    let old = first.queued[0].0;
    b.orders[0].filled = 4;
    b.record(&SimFill {
        id: old,
        symbol: "ABC".into(),
        side: Side::Sell,
        qty: 4,
        price: d("99.9"),
        product: Product::Mis,
        at: day1(8, 1),
        complete: false,
        reason: FillReason::SquareOff,
    });
    let keep = SquareOffRun {
        overdue: true,
        ..SquareOffRun::default()
    };
    for (h, m) in [(8, 5), (10, 0), (13, 29)] {
        assert_eq!(so.on_clock(day1(h, m), &mut b), keep, "{h}:{m}");
        assert_eq!(square_offs(&b).len(), 1, "{h}:{m} square-off kept");
        assert_eq!(square_offs(&b)[0].id, old);
    }
    let late = day1(13, 29) + chrono::Duration::seconds(30);
    let fills = run_tick(&mut b, &tick_for("ABC", late));
    assert_eq!(fills.len(), 1, "{fills:?}");
    assert_eq!(
        (
            fills[0].id,
            fills[0].qty,
            fills[0].reason,
            fills[0].complete
        ),
        (old, 6, FillReason::SquareOff, true)
    );
}

/// AC-59 negative (two symbols): only the symbol that went flat and reopened loses its carried
/// square-off; the one still carried keeps it and the book stays overdue. Cancelling all fails.
/// Once the other symbol goes flat too, it is replaced in turn and overdue clears.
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
    assert!(run.queued.is_empty() && run.cancelled.is_empty(), "{run:?}");
    let left: Vec<_> = square_offs(&b).iter().map(|o| o.id).collect();
    assert_eq!(left, [xyz], "XYZ keeps its square-off");
    // XYZ going flat ends its carry; overdue clears only then.
    put(&mut b, "XYZ", Side::Sell, Product::Mis);
    let run = so.on_clock(next(10), &mut b);
    assert!(!run.overdue, "no carried symbol left: {run:?}");
    assert_eq!(run.replaced, [xyz], "{run:?}");
}

/// AC-59 flip (D2): the carried symbol reopens in the OPPOSITE direction. Its carry is dropped and
/// the old square-off cancelled (`replaced`, audited `square_off_replaced`); a tick before the
/// next call does not fill it; nothing is queued before the time (13:29 call too); a symbol that
/// stays carried is not replaced; at the time the flipped net is queued.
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
    let fills = run_tick(&mut b, &tick_for("ABC", day1(10, 1)));
    assert!(fills.is_empty(), "{fills:?}");
    let run = so.on_clock(day1(10, 2), &mut b);
    assert_eq!(run.replaced, [abc], "{run:?}");
    assert!(run.queued.is_empty(), "held until the time: {run:?}");
    assert!(run.cancelled.is_empty(), "{run:?}");
    assert!(run.overdue, "XYZ still carried: {run:?}");
    let later = so.on_clock(day1(13, 29), &mut b);
    assert!(
        later.queued.is_empty() && later.replaced.is_empty(),
        "{later:?}"
    );
    let due = so.on_clock(day1(13, 30), &mut b);
    let abc_q: Vec<_> = (due.queued.iter())
        .filter(|q| q.1 == "ABC")
        .map(|q| q.2)
        .collect();
    assert_eq!(abc_q, [1], "{due:?}");
    let abc_id = due.queued.iter().find(|q| q.1 == "ABC").unwrap().0;
    let queued = b
        .orders
        .iter()
        .find(|o| o.id == abc_id)
        .expect("13:30 order in the book");
    assert_eq!(
        (queued.side, queued.qty, queued.square_off),
        (Side::Buy, 1, true),
        "flipped short 1 is closed by a square-off Buy 1: {queued:?}"
    );
}
