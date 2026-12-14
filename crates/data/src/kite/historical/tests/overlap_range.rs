//! Slice 10b2a (AC-508), developer's test: the overlap check looks at the last stored bar that
//! lies inside the requested range, not at one past its end.

use super::*;

#[tokio::test]
async fn resume_with_a_narrower_range_checks_the_last_bar_inside_it() {
    // Stored 3 to 5 Aug, then the close of every stored bar differs from what Kite says now.
    let rig = rig().await;
    rig.fetch(&daily(day(8, 3), day(8, 5))).await.unwrap();
    {
        let mut rows = rig.store.rows.lock().unwrap();
        for c in rows.values_mut() {
            let moved = [c.open(), c.high(), c.low(), "101.00".parse().unwrap()];
            *c = Candle::new(
                c.close_time(),
                c.interval(),
                moved,
                c.volume(),
                c.adjusted(),
            )
            .unwrap();
        }
    }
    // A run for 3 to 4 Aug checks the 4th (named in the refusal), not the 5th.
    match rig.fetch(&daily(day(8, 3), day(8, 4))).await {
        Err(CandleFetchError::BasisMismatch { date, .. }) => assert_eq!(date, day(8, 4)),
        other => panic!("expected BasisMismatch for 4 Aug, got {other:?}"),
    }
}
