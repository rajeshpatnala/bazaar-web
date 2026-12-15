//! AC-59 (D2) holds only before the square-off time: once the time has passed, a carried symbol
//! that flips or goes flat and reopens has its stale square-off replaced by the full net at once,
//! so no MIS position is left open past the square-off time without one.

use super::*;

fn fill(b: &mut WorkingBook, symbol: &str, qty: i64) {
    b.specs.insert(symbol.into(), spec());
    b.record(&SimFill {
        id: IntentId(9),
        symbol: symbol.into(),
        side: if qty > 0 { Side::Buy } else { Side::Sell },
        qty: u32::try_from(qty.unsigned_abs()).unwrap(),
        price: d("100"),
        product: Product::Mis,
        at: at(10, 0, 1),
        complete: true,
        reason: FillReason::Market,
    });
}

fn day(n: i64, h: u32, m: u32) -> DateTime<Tz> {
    at(h, m, 0) + chrono::Duration::days(n)
}

#[test]
fn carried_flip_or_reopen_after_the_time_is_requeued_at_once() {
    let (mut b, mut so) = (WorkingBook::default(), SquareOff::new(vt(13, 30)));
    fill(&mut b, "FLIP", 2);
    fill(&mut b, "RE", 1);
    assert_eq!(so.on_clock(day(0, 10, 0), &mut b), SquareOffRun::default());
    let carried = so.on_clock(day(1, 8, 0), &mut b);
    assert!(carried.overdue && carried.queued.len() == 2, "{carried:?}");
    let due = so.on_clock(day(1, 13, 30), &mut b);
    assert!(due.queued.is_empty() && due.replaced.is_empty(), "{due:?}");
    fill(&mut b, "FLIP", -3); // +2 to -1
    fill(&mut b, "RE", -1); // flat ...
    fill(&mut b, "RE", 1); // ... and reopened, same side and qty
    let run = so.on_clock(day(1, 13, 31), &mut b);
    let ids: Vec<IntentId> = run.queued.iter().map(|q| q.0).collect();
    assert_eq!(ids.len(), 2, "{run:?}");
    let want = SquareOffRun {
        replaced: vec![carried.queued[0].0, carried.queued[1].0],
        queued: vec![(ids[0], "FLIP".into(), 1), (ids[1], "RE".into(), 1)],
        ..SquareOffRun::default()
    };
    assert_eq!(run, want, "nothing cancelled or failed, not overdue");
    let sides: Vec<Side> = (b.orders.iter().filter(|o| o.square_off))
        .map(|o| o.side)
        .collect();
    assert_eq!(
        sides,
        [Side::Buy, Side::Sell],
        "BUY 1 closes -1, SELL 1 closes +1"
    );
}
