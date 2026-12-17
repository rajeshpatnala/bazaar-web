//! RISK-389-3: before the open a missing session is a plain refusal, never "no mark": an empty
//! ledger and an active session with no lines each trip and latch with "pnl unavailable".
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod pnl_rig;
mod restore_common;

use std::sync::Arc;

use bazaar_core::clock::Clock;
use bazaar_execution::breaker::Refusal;
use bazaar_server::runtime::{LedgerPnl, MarkSource};
use bazaar_store::SqliteStore;
use pnl_rig::*;
use restore_common::{Env, TUE, d};
use serde_json::json;

#[tokio::test]
async fn pre_open_missing_session_trips_not_awaiting() {
    // Empty ledger: no session at all (a fresh store), at 09:50 before the 10:00 open.
    let mut env = Env::new().await;
    env.set_time(TUE, 9, 50);
    let marks = Arc::new(MarkSource::new(env.clock.clone(), max_age()));
    let empty = SqliteStore::open_in_memory().await.unwrap();
    let p = LedgerPnl::new(empty, marks, env.clock.clone(), d("250000"));
    let (b, audit) = breaker(&env, p).await;
    trips(&env, &b, &audit, "empty ledger").await;

    // P#1 holds ABC unmarked, then P#2 is opened with no lines: the active session is missing.
    let mut env = Env::new().await;
    env.fill(1, MON, true, "ABC", "cnc", 10, "100", "1").await;
    env.open_session_event(2).await;
    env.set_time(TUE, 9, 50);
    let (p, _m) = pnl_with(&env, "250000", max_age()).await;
    let (b, audit) = breaker(&env, p).await;
    trips(&env, &b, &audit, "active session without lines").await;
}

async fn trips(
    env: &Env,
    b: &bazaar_execution::breaker::DailyLossBreaker<LedgerPnl, SqliteStore>,
    audit: &SqliteStore,
    why: &str,
) {
    let now = env.clock.now_ist();
    let trip = |newly| Some(Refusal::Tripped { newly });
    assert_eq!(b.check(now).await, trip(true), "{why}: trips");
    let rows = trip_rows(audit).await;
    assert_eq!(rows.len(), 1, "{why}: one trip row");
    assert_eq!(rows[0]["reason"], json!("pnl unavailable"), "{why}");
    assert_eq!(b.check(now).await, trip(false), "{why}: latched");
}
