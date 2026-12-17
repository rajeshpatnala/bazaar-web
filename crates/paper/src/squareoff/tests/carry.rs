//! Carried MIS positions: overdue from the first call of a new IST date until each carried symbol
//! is flat or flipped (per symbol, RISK-295-1).

use super::*;

/// AC-54: an MIS position open at the first call of a new IST date is overdue on every run
/// (queued, due, partly filled, a later date) until flat, also flat between two calls; a
/// lot of today or CNC never is.
#[test]
fn carried_mis_stays_overdue_until_flat() {
    let mut b = WorkingBook::default();
    mis_long(&mut b, 3);
    let fill = |b: &mut WorkingBook, side, qty, product, complete| {
        let id = b.orders.first().map_or(IntentId(9), |o| o.id);
        // As the simulator does before `record`: the filled part of the order it fills.
        if let Some(o) = b.orders.first_mut() {
            o.filled += qty;
        }
        let (symbol, price, at) = ("ABC".into(), d("100"), at(10, 0, 0));
        let reason = FillReason::SquareOff;
        let f = SimFill {
            id,
            symbol,
            side,
            qty,
            price,
            product,
            at,
            complete,
            reason,
        };
        b.record(&f);
    };
    fill(&mut b, Side::Buy, 2, Product::Cnc, true);
    let mut so = SquareOff::new(vt(13, 30));
    let day = |n, h, m| at(h, m, 0) + chrono::Duration::days(n);
    let overdue = SquareOffRun {
        overdue: true,
        ..SquareOffRun::default()
    };
    assert_eq!(so.on_clock(day(0, 10, 0), &mut b), SquareOffRun::default());
    let run = so.on_clock(day(1, 8, 0), &mut b);
    assert_eq!((run.queued.len(), run.overdue), (1, true));
    assert_eq!(
        so.on_clock(day(1, 8, 5), &mut b),
        overdue,
        "queued, still open"
    );
    assert_eq!(
        so.on_clock(day(1, 13, 30), &mut b),
        overdue,
        "due, still open"
    );
    fill(&mut b, Side::Sell, 1, Product::Mis, false);
    assert_eq!(
        so.on_clock(day(1, 13, 31), &mut b),
        overdue,
        "partly filled"
    );
    assert_eq!(so.on_clock(day(2, 8, 0), &mut b), overdue, "a later date");
    fill(&mut b, Side::Sell, 2, Product::Mis, true);
    assert_eq!(
        so.on_clock(day(2, 8, 5), &mut b),
        SquareOffRun::default(),
        "flat"
    );
    fill(&mut b, Side::Buy, 1, Product::Mis, true);
    assert_eq!(so.on_clock(day(2, 8, 10), &mut b), SquareOffRun::default());
    let run = so.on_clock(day(2, 13, 30), &mut b);
    assert_eq!((run.queued.len(), run.overdue), (1, false), "opened today");
    assert!(so.on_clock(day(3, 8, 0), &mut b).overdue, "carried again");
    fill(&mut b, Side::Sell, 1, Product::Mis, true);
    fill(&mut b, Side::Buy, 1, Product::Mis, true);
    assert!(
        !so.on_clock(day(3, 8, 5), &mut b).overdue,
        "flat between calls"
    );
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
    at(8, m, 0) + chrono::Duration::days(1)
}

/// TS-295-1: a carried MIS book stays overdue while any one symbol is still open.
#[test]
fn carried_mis_stays_overdue_while_any_symbol_is_open() {
    let mut b = WorkingBook::default();
    put(&mut b, "ABC", Side::Buy, Product::Mis);
    put(&mut b, "XYZ", Side::Buy, Product::Mis);
    let mut so = SquareOff::new(vt(13, 30));
    assert_eq!(so.on_clock(at(10, 0, 0), &mut b), SquareOffRun::default());
    let first = so.on_clock(next(0), &mut b);
    assert!(first.overdue);
    put(&mut b, "ABC", Side::Sell, Product::Mis);
    assert!(so.on_clock(next(5), &mut b).overdue, "XYZ still open");
    put(&mut b, "XYZ", Side::Sell, Product::Mis);
    // XYZ is flat: its square-off from the first call is cancelled (CR-305-1).
    let want = SquareOffRun {
        replaced: vec![first.queued[1].0],
        ..SquareOffRun::default()
    };
    assert_eq!(so.on_clock(next(10), &mut b), want);
}

/// TS-295-2: an MIS book that is flat at the first call of a new date was not carried.
#[test]
fn flat_mis_book_on_new_date_is_not_overdue() {
    let mut b = WorkingBook::default();
    put(&mut b, "ABC", Side::Buy, Product::Cnc);
    let mut so = SquareOff::new(vt(13, 30));
    assert_eq!(so.on_clock(at(10, 0, 0), &mut b), SquareOffRun::default());
    assert_eq!(so.on_clock(next(0), &mut b), SquareOffRun::default());
    put(&mut b, "ABC", Side::Buy, Product::Mis);
    assert!(!so.on_clock(next(5), &mut b).overdue, "opened today");
}

/// A fill of `qty` (buy when positive, sell when negative) for `symbol` and `product`.
fn trade(b: &mut WorkingBook, symbol: &str, qty: i64, product: Product) {
    b.specs.insert(symbol.into(), spec());
    let side = if qty > 0 { Side::Buy } else { Side::Sell };
    b.record(&SimFill {
        id: IntentId(9),
        symbol: symbol.into(),
        side,
        qty: u32::try_from(qty.unsigned_abs()).unwrap(),
        price: d("100"),
        product,
        at: at(10, 0, 1),
        complete: true,
        reason: FillReason::Market,
    });
}

/// Clock call `n` days after the first test day at `h:m` (the square-off time is 13:30).
fn on(n: i64, h: u32, m: u32) -> DateTime<Tz> {
    at(h, m, 0) + chrono::Duration::days(n)
}

/// (symbol, qty) of every square-off order a run queued.
fn queued(run: &SquareOffRun) -> Vec<(&str, u32)> {
    run.queued.iter().map(|q| (q.1.as_str(), q.2)).collect()
}

/// RISK-295-1 (Q222): the carry is per symbol. Another symbol's flat or a CNC fill of a carried
/// symbol never clears it; its own side flip (+2 to -1) does, while today's XYZ stays open. Each
/// clear and non-clear is seen on a same-date call before the square-off time.
#[test]
fn carried_symbol_flat_clears_overdue_while_todays_mis_open() {
    let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
    trade(&mut b, "ABC", 1, Product::Mis);
    trade(&mut b, "FLIP", 2, Product::Mis);
    assert_eq!(so.on_clock(on(0, 10, 0), &mut b), SquareOffRun::default());
    let run = so.on_clock(on(1, 8, 0), &mut b);
    assert_eq!(
        (queued(&run), run.overdue),
        (vec![("ABC", 1), ("FLIP", 2)], true)
    );
    trade(&mut b, "XYZ", 1, Product::Mis);
    trade(&mut b, "ABC", -1, Product::Mis);
    // ABC is flat: its SELL 1 from 8:00 is cancelled (it would open a short if it filled).
    let (abc_sell, flip_sell) = (run.queued[0].0, run.queued[1].0);
    let want = SquareOffRun {
        replaced: vec![abc_sell],
        overdue: true,
        ..SquareOffRun::default()
    };
    assert_eq!(so.on_clock(on(1, 8, 5), &mut b), want, "FLIP still carried");
    trade(&mut b, "FLIP", 1, Product::Cnc);
    trade(&mut b, "FLIP", -1, Product::Cnc);
    assert!(
        so.on_clock(on(1, 8, 6), &mut b).overdue,
        "a CNC flat of FLIP"
    );
    trade(&mut b, "FLIP", -3, Product::Mis);
    assert_eq!(b.position("FLIP", Product::Mis), -1, "+2 to -1");
    // FLIP's SELL 2 from 8:00 no longer closes its -1: it is cancelled (CR-305-1); the flip
    // cleared the carry, so its position is today's and waits for the time (AC-59, D2).
    let run = so.on_clock(on(1, 8, 10), &mut b);
    let want = SquareOffRun {
        replaced: vec![flip_sell],
        ..SquareOffRun::default()
    };
    assert_eq!(run, want);
    // At the square-off time FLIP's BUY 1 and today's XYZ are queued.
    let run = so.on_clock(on(1, 13, 30), &mut b);
    assert_eq!(queued(&run), [("FLIP", 1), ("XYZ", 1)], "{run:?}");
    assert!(run.replaced.is_empty() && !run.overdue, "{run:?}");
    assert_eq!(b.open_positions(Product::Mis).len(), 2);
}

/// Every new date carries every open MIS symbol with its count then (overwritten): XYZ opened on
/// day 1 is carried on day 2 though FLIP still is; ABC flat and reopened with no call in between
/// is carried on the next date. Each symbol is queued exactly once.
#[test]
fn carry_is_renewed_for_every_open_symbol_on_each_new_date() {
    let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
    trade(&mut b, "FLIP", 1, Product::Mis);
    assert_eq!(so.on_clock(on(0, 10, 0), &mut b), SquareOffRun::default());
    let run = so.on_clock(on(1, 8, 0), &mut b);
    assert_eq!((queued(&run), run.overdue), (vec![("FLIP", 1)], true));
    trade(&mut b, "XYZ", 1, Product::Mis);
    let run = so.on_clock(on(1, 13, 30), &mut b);
    let want = SquareOffRun {
        cancelled: vec![],
        replaced: vec![],
        queued: vec![(run.queued[0].0, "XYZ".into(), 1)],
        failed: vec![],
        overdue: true,
    };
    assert_eq!(run, want, "FLIP's matching order stands");
    let xyz_sell = run.queued[0].0;
    let run = so.on_clock(on(2, 8, 0), &mut b);
    assert_eq!(
        (queued(&run), run.overdue),
        (vec![], true),
        "not queued twice"
    );
    trade(&mut b, "FLIP", -1, Product::Mis);
    assert!(
        so.on_clock(on(2, 8, 5), &mut b).overdue,
        "XYZ carried since day 1"
    );
    trade(&mut b, "XYZ", -1, Product::Mis);
    let want = SquareOffRun {
        replaced: vec![xyz_sell],
        ..SquareOffRun::default()
    };
    assert_eq!(so.on_clock(on(2, 8, 10), &mut b), want, "XYZ flat");

    let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
    trade(&mut b, "ABC", 1, Product::Mis);
    assert_eq!(so.on_clock(on(0, 10, 0), &mut b), SquareOffRun::default());
    assert!(so.on_clock(on(1, 8, 0), &mut b).overdue);
    trade(&mut b, "ABC", -1, Product::Mis);
    trade(&mut b, "ABC", 1, Product::Mis);
    assert!(so.on_clock(on(2, 8, 0), &mut b).overdue, "open since day 1");
}

/// A carried short stays overdue on a partial cover or a further sell and clears on its flip
/// (-2 to +2); a carried long taken +2 to -1 and back to +1 between two calls is cleared too.
#[test]
fn carried_short_clears_only_on_its_own_flip() {
    let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
    trade(&mut b, "SHORT", -2, Product::Mis);
    trade(&mut b, "LONG", 2, Product::Mis);
    assert_eq!(so.on_clock(on(0, 10, 0), &mut b), SquareOffRun::default());
    assert!(so.on_clock(on(1, 8, 0), &mut b).overdue);
    trade(&mut b, "LONG", -3, Product::Mis);
    trade(&mut b, "LONG", 2, Product::Mis);
    assert!(
        so.on_clock(on(1, 8, 5), &mut b).overdue,
        "SHORT still carried"
    );
    trade(&mut b, "SHORT", 1, Product::Mis);
    assert!(
        so.on_clock(on(1, 8, 6), &mut b).overdue,
        "partial cover -2 to -1"
    );
    trade(&mut b, "SHORT", -1, Product::Mis);
    let run = so.on_clock(on(1, 8, 7), &mut b);
    assert!(run.overdue, "further sell");
    trade(&mut b, "SHORT", 4, Product::Mis);
    // Its BUY 2 (re-queued at 8:07) no longer closes +2: replaced (CR-305-1); the flip cleared
    // the carry, so nothing is queued before the time (AC-59, D2).
    let next = so.on_clock(on(1, 8, 8), &mut b);
    let want = SquareOffRun {
        replaced: vec![run.queued[0].0],
        ..SquareOffRun::default()
    };
    assert_eq!(next, want);
    assert_eq!(
        b.position("LONG", Product::Mis),
        1,
        "still open, but today's"
    );
}

/// CR-305-1, RISK-305-1: at the next run a queued square-off counts only while its side and
/// unfilled qty match the net. FLIP +2 to -2 (same qty, side flipped) and TOP +1 to +2 (same side,
/// qty changed) each get theirs cancelled and the opposite side queued for the full net; PART's
/// SELL 3 filled 1 of 3 (net 2, 2 left) still matches and stands.
#[test]
fn flip_with_queued_squareoff_requeues_opposite_side_for_full_net() {
    let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
    for (symbol, qty) in [("FLIP", 2), ("PART", 3), ("TOP", 1)] {
        trade(&mut b, symbol, qty, Product::Mis);
    }
    assert_eq!(so.on_clock(on(0, 10, 0), &mut b), SquareOffRun::default());
    let first = so.on_clock(on(1, 8, 0), &mut b);
    assert_eq!(queued(&first), [("FLIP", 2), ("PART", 3), ("TOP", 1)]);
    trade(&mut b, "FLIP", -4, Product::Mis);
    trade(&mut b, "TOP", 1, Product::Mis);
    b.orders[1].filled = 1;
    trade(&mut b, "PART", -1, Product::Mis);
    let run = so.on_clock(on(1, 13, 30), &mut b);
    let want = SquareOffRun {
        cancelled: vec![],
        replaced: vec![first.queued[0].0, first.queued[2].0],
        queued: vec![
            (run.queued[0].0, "FLIP".into(), 2),
            (run.queued[1].0, "TOP".into(), 2),
        ],
        failed: vec![],
        overdue: true,
    };
    assert_eq!(run, want, "TOP is still carried");
    let book: Vec<_> = (b.orders.iter())
        .map(|o| (o.symbol.as_str(), o.side, o.qty - o.filled))
        .collect();
    let want = [
        ("PART", Side::Sell, 2),
        ("FLIP", Side::Buy, 2),
        ("TOP", Side::Sell, 2),
    ];
    assert_eq!(book, want, "only square-offs that match the net are left");
}

/// CR-305-1 / AC-59 (D2): a call before the square-off time on the same date replaces a stale
/// square-off but leaves the user's working MIS orders alone (only a due or new-date call cancels
/// them). The flip dropped the carry, so today's position waits: nothing is queued before the time.
#[test]
fn stale_repair_before_time_keeps_working_mis_orders() {
    let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
    trade(&mut b, "FLIP", 2, Product::Mis);
    assert_eq!(so.on_clock(on(0, 10, 0), &mut b), SquareOffRun::default());
    let first = so.on_clock(on(1, 8, 0), &mut b);
    trade(&mut b, "FLIP", -4, Product::Mis);
    let mut working = order(5, Side::Buy, 3, OrderKind::Market);
    working.product = Product::Mis;
    b.orders.push(working);
    let run = so.on_clock(on(1, 8, 5), &mut b);
    let want = SquareOffRun {
        cancelled: vec![],
        replaced: vec![first.queued[0].0],
        queued: vec![],
        failed: vec![],
        overdue: false,
    };
    assert_eq!(
        run, want,
        "the flip cleared the carry and waits for the time; order 5 is not cancelled"
    );
    // One non-due call is not proof: the resend rule must not requeue on a later call either.
    let later = so.on_clock(on(1, 13, 29), &mut b);
    assert_eq!(later, SquareOffRun::default(), "still held: {later:?}");
    let due = so.on_clock(on(1, 13, 30), &mut b);
    assert_eq!(queued(&due), [("FLIP", 2)], "queued at the time: {due:?}");
    // The 13:30 call is due: it cancels every working MIS order, order 5 included.
    assert_eq!(due.cancelled, vec![IntentId(5)], "{due:?}");
    assert!(
        !b.orders.iter().any(|o| o.id == IntentId(5)),
        "order 5 is gone from the book"
    );
}
