//! Carried MIS positions: overdue from the first call of a new IST date until the MIS book is flat.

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
    assert!(so.on_clock(next(0), &mut b).overdue);
    put(&mut b, "ABC", Side::Sell, Product::Mis);
    assert!(so.on_clock(next(5), &mut b).overdue, "XYZ still open");
    put(&mut b, "XYZ", Side::Sell, Product::Mis);
    assert_eq!(so.on_clock(next(10), &mut b), SquareOffRun::default());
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
