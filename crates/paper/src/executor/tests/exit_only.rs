//! RISK-320-1: a held symbol on no watchlist loads exit-only after a restart ("OFF" in `Specs`).

use super::*;

/// Every entry is refused naming the rule; a `reduce_only` sell passes it and reaches the
/// position check, and nothing moves.
#[tokio::test]
async fn exit_of_held_symbol_removed_from_watchlist_after_restart() {
    let r = rig("100000").await;
    let rule = ExecError::InvalidInput("held symbol on no watchlist: exits only");
    let off = |side, reduce_only| OrderIntent {
        symbol: "OFF".into(),
        reduce_only,
        ..intent(1, side, 5, OrderKind::Limit(d("100")), Product::Cnc)
    };
    for i in [
        off(Side::Buy, false),
        off(Side::Buy, true),
        off(Side::Sell, false),
    ] {
        assert_eq!(r.ex.accept(&i).await, Err(rule.clone()), "{i:?}");
    }
    let exit = off(Side::Sell, true);
    let no_position = ExecError::InvalidInput("no position to sell");
    assert_eq!(r.ex.accept(&exit).await, Err(no_position));
    assert_eq!(
        (r.ex.working_count(), cnt(&r)),
        (0, 1),
        "only the opening line"
    );
}
