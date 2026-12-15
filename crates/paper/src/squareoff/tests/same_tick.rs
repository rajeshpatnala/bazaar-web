//! AC-58 on one tick: the running flat count inside `on_tick` sees a flat and a reopen that fill
//! earlier on the same tick, so the old square-off never closes the reopened position.

use super::*;

fn mis(id: u128, side: Side, square_off: bool, s: u32) -> WorkingOrder {
    WorkingOrder {
        product: Product::Mis,
        square_off,
        accepted_at: at(13, 29, s),
        ..order(id, side, 10, OrderKind::Market)
    }
}

#[test]
fn flat_and_reopen_on_one_tick_leave_the_old_square_off_unfilled() {
    let mut b = WorkingBook::default();
    mis_long(&mut b, 10);
    b.orders.push(mis(80, Side::Sell, false, 0));
    b.orders.push(mis(81, Side::Buy, false, 1));
    b.orders.push(mis(82, Side::Sell, true, 2));
    let t = crate::fill::Tick {
        at: at(13, 31, 0),
        ..crate::fill::tests::tick("100", 1_000_000, 0)
    };
    let fills = FillSimulator::new(crate::fill::tests::cfg()).on_tick(
        &t,
        t.at,
        &crate::fill::tests::cal(),
        &mut b,
    );
    let got: Vec<(IntentId, Side, u32, FillReason)> = fills
        .iter()
        .map(|f| (f.id, f.side, f.qty, f.reason))
        .collect();
    assert_eq!(
        got,
        [
            (IntentId(80), Side::Sell, 10, FillReason::Market),
            (IntentId(81), Side::Buy, 10, FillReason::Market)
        ],
        "the user's flat and reopen fill, the stale square-off does not"
    );
}
