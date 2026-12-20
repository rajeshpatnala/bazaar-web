//! AC-79 / AC-86 at engine level, a child of `ledger_block_unsaved` (reuses its stalling store).
//! Real time, as there.

use super::*;

fn ns(secs: u128) -> i64 {
    at(secs).timestamp_nanos_opt().unwrap()
}

fn raise(id: u128) -> Raise {
    (id, "no_position".to_owned(), ns(id))
}

/// `rig` opens with max 4. Raises 1..=4 fill the list; 5 takes the overflow slot; 6 replaces 5.
#[tokio::test]
async fn unsaved_raises_are_bounded_at_engine_level() {
    for refused in [5_u128, 6] {
        let (orders, _led, block, mut o) = rig(refused).await;
        // Past the bound both alarms stay up and buys stay blocked; nothing is saved yet.
        assert_eq!(o.alarm_codes(), BOTH.to_vec(), "refused={refused}");
        assert!(o.buys_blocked());
        assert!(block.saved.lock().unwrap().is_empty());
        // Store recovers; the Clock has moved far past every raise.
        block.hang.store(false, SeqCst);
        assert_eq!(o.retry(&orders, t0() + Span::hours(9)).await, []);
        // The first 4 are intact; the overflow slot holds the latest raise, original time each.
        let want: Vec<Raise> = [1, 2, 3, 4, refused].into_iter().map(raise).collect();
        assert_eq!(*block.saved.lock().unwrap(), want, "refused={refused}");
        // A save lowers only UNSAVED.
        assert_eq!(o.alarm_codes(), vec![ALARM_LEDGER_REFUSED]);
        assert!(o.buys_blocked());
    }
}

#[tokio::test]
async fn apply_reattempts_unsaved_raise() {
    let (orders, _led, block, mut o) = rig(1).await;
    assert_eq!(o.alarm_codes(), BOTH.to_vec());
    block.hang.store(false, SeqCst);
    // An unrelated order's fill (not `retry`) re-attempts the raise.
    let applied = Ok(OutcomeResult::Applied);
    let got = o.apply(&orders, fill(9, 1), t0() + Span::hours(5)).await;
    assert_eq!(got, applied);
    assert_eq!(*block.saved.lock().unwrap(), vec![raise(1)]);
    assert_eq!(o.alarm_codes(), vec![ALARM_LEDGER_REFUSED]);
    assert!(o.buys_blocked());
}
