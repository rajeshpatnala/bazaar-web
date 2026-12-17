//! RISK-384-1: a held symbol with no fresh price still trips the breaker (fail closed), and the
//! trip row says "no usable mark" rather than only `pnl: null`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod pnl_rig;
mod restore_common;

use bazaar_core::clock::Clock;
use bazaar_execution::breaker::PnlSource;
use pnl_rig::*;
use restore_common::{Env, TUE};
use serde_json::json;

#[tokio::test]
async fn held_symbol_without_fresh_mark_trips_saying_no_usable_mark() {
    for stale in [false, true] {
        let env = Env::new().await;
        env.fill(1, MON, true, "ABC", "cnc", 10, "100", "1").await; // held overnight
        let (p, marks) = pnl_with(&env, "250000", max_age()).await;
        if stale {
            mark(&env, &marks, "ABC", "100");
            age(&env, i64::from(max_age()) + 2);
        }
        let (b, audit) = breaker(&env, p).await;
        assert_eq!(
            b.tripped(env.clock.now_ist()).await,
            Some(true),
            "stale {stale}"
        );
        let rows = trip_rows(&audit).await;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["reason"], json!("no usable mark"), "stale {stale}");
        assert_eq!(rows[0]["pnl"], serde_json::Value::Null);
    }
}

/// RISK-384-1 part 2: before the open (fixture pre-open 09:40-10:00) a held symbol with no
/// mark refuses (never clear) but writes no trip row, so after the open a fresh mark clears it.
#[tokio::test]
async fn pre_open_with_no_marks_does_not_latch_the_day() {
    let mut env = Env::new().await;
    env.fill(1, MON, true, "ABC", "cnc", 10, "100", "1").await; // held overnight
    env.set_time(TUE, 9, 50);
    let (p, marks) = pnl_with(&env, "250000", max_age()).await;
    let (b, audit) = breaker(&env, p).await;
    assert_eq!(b.tripped(env.clock.now_ist()).await, Some(false), "refused");
    assert!(trip_rows(&audit).await.is_empty(), "the day is not latched");
    age(&env, 11 * 60);
    mark(&env, &marks, "ABC", "100");
    assert_eq!(
        b.tripped(env.clock.now_ist()).await,
        None,
        "clear after the open"
    );
}

#[tokio::test]
async fn a_fresh_mark_clears_the_no_mark_reason() {
    let env = Env::new().await;
    env.fill(1, TUE, true, "ABC", "cnc", 10, "100", "1").await;
    let (p, marks) = pnl_with(&env, "250000", max_age()).await;
    assert!(p.day_pnl().await.is_err());
    assert_eq!(p.refusal(), Some("no usable mark"));
    mark(&env, &marks, "ABC", "100");
    assert!(p.day_pnl().await.is_ok());
    assert_eq!(p.refusal(), None);
}
