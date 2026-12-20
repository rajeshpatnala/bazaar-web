//! RISK-384-1: a held symbol with no fresh price still trips the breaker (fail closed), and the
//! trip row says "no usable mark" rather than only `pnl: null`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod pnl_rig;
mod restore_common;

use bazaar_core::clock::Clock;
use bazaar_execution::breaker::{PnlRead, PnlSource};
use pnl_rig::*;
use restore_common::{Env, TUE};
use rust_decimal::Decimal;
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

/// AC-69: the no-mark result is typed and belongs to the read that saw it; a fresh mark makes
/// the next read a full figure. Booked P&L today is zero (only a buy): never a guessed loss.
#[tokio::test]
async fn a_fresh_mark_clears_the_no_mark_reason() {
    let env = Env::new().await;
    env.fill(1, TUE, true, "ABC", "cnc", 10, "100", "1").await;
    let (p, marks) = pnl_with(&env, "250000", max_age()).await;
    assert!(p.day_pnl().await.is_err());
    let Ok(PnlRead::NoMark { booked }) = p.read().await else {
        panic!("no mark is a typed read");
    };
    assert_eq!(booked.pnl, Decimal::ZERO);
    mark(&env, &marks, "ABC", "100");
    let figures = p.day_pnl().await.unwrap();
    assert_eq!(p.read().await, Ok(PnlRead::Figures(figures)));
}
