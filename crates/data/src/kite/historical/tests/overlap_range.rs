//! Slice 10b2a (AC-508), developer's tests: which stored bar the overlap check looks at (the
//! newest one on or before the request's end, wherever the request starts) and that an
//! unreadable overlap row is refused.

use super::*;

/// Stored 3 to 5 Aug whose closes differ from what Kite says now (101.05).
async fn old_basis_rig() -> Rig {
    old_basis_rig_for(day(8, 3), day(8, 5)).await
}

async fn old_basis_rig_for(from: NaiveDate, to: NaiveDate) -> Rig {
    let rig = rig().await;
    rig.fetch(&daily(from, to)).await.unwrap();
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
    rig
}

#[tokio::test]
async fn resume_with_a_narrower_range_checks_the_last_bar_inside_it() {
    // A run for 3 to 4 Aug checks the 4th (named in the refusal), not the 5th.
    let rig = old_basis_rig().await;
    match rig.fetch(&daily(day(8, 3), day(8, 4))).await {
        Err(CandleFetchError::BasisMismatch { date, .. }) => assert_eq!(date, day(8, 4)),
        other => panic!("expected BasisMismatch for 4 Aug, got {other:?}"),
    }
}

#[tokio::test]
async fn resume_with_a_range_after_the_stored_bars_checks_the_last_stored_bar() {
    let rig = old_basis_rig().await;
    let writes = rig.store.write_count();
    match rig.fetch(&daily(day(8, 6), day(8, 14))).await {
        Err(CandleFetchError::BasisMismatch { date, .. }) => assert_eq!(date, day(8, 5)),
        other => panic!("expected BasisMismatch for 5 Aug, got {other:?}"),
    }
    assert_eq!(rig.store.write_count(), writes, "nothing written");
}

#[tokio::test]
async fn backfill_before_stored_bars_checks_the_oldest_stored_bar() {
    // Stored 5 to 7 Aug (old basis); a backfill of 3 to 4 Aug must not sit next to them.
    let rig = old_basis_rig_for(day(8, 5), day(8, 7)).await;
    let (before, writes) = (rig.store.candles(), rig.store.write_count());
    match rig.fetch(&daily(day(8, 3), day(8, 4))).await {
        Err(CandleFetchError::BasisMismatch { date, .. }) => assert_eq!(date, day(8, 5)),
        other => panic!("expected BasisMismatch for 5 Aug, got {other:?}"),
    }
    assert_eq!(rig.store.write_count(), writes, "nothing written");
    assert_eq!(rig.store.candles(), before);
}

#[tokio::test]
async fn overlap_unreadable_time_row_is_refused() {
    let rig = old_basis_rig().await;
    let writes = rig.store.write_count();
    let row = json!(["not-a-time", 100.5, 102.0, 99.5, 101.05, 1000]);
    rig.fault(0, Fault::Reply(candles_reply(vec![row])));
    match rig.fetch(&daily(day(8, 3), day(8, 14))).await {
        Err(CandleFetchError::Chunk {
            cause: ChunkCause::BadResponse(_),
            ..
        }) => {}
        other => panic!("expected a bad-response refusal, got {other:?}"),
    }
    assert_eq!(rig.store.write_count(), writes, "nothing written");
}
