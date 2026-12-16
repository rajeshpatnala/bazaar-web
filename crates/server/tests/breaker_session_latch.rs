//! F10 slice 10 / 4b acceptance (tests first): AC-4, AC-5 (slice-4 part), AC-29, AC-31, and the
//! trip row's integer `session`. Names assumed: see `pnl_rig`; the trip payload gets
//! `"session": <active session number at the trip>` as a JSON integer.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::single_match_else,
    clippy::assert_is_empty
)]

mod pnl_rig;
mod restore_common;

use bazaar_core::clock::Clock;
use bazaar_core::ports::SourceError;
use bazaar_execution::breaker::PnlSource;
use pnl_rig::*;
use restore_common::{Env, TUE, d};
use serde_json::json;

/// AC-4: an open position marked below cost past the limit trips; the row agrees with the
/// figure; no usable mark trips with a null figure, never a zero one.
#[tokio::test]
async fn open_loss_past_the_limit_trips_and_no_mark_is_unavailable_ac4() {
    // 2 % of 2,50,000 = 5,000. Cost 1,00,000 + 10 charge.
    for (price, want, pnl) in [
        ("96", None, "-4010"),
        ("95.01", Some(true), "-5000"), // exactly the limit trips
        ("94", Some(true), "-6010"),
    ] {
        let env = Env::new().await;
        env.fill(1, TUE, true, "ABC", "cnc", 1000, "100", "10")
            .await;
        let (p, marks) = pnl_with(&env, "250000", max_age()).await;
        mark(&env, &marks, "ABC", price);
        let (b, audit) = breaker(&env, p).await;
        assert_eq!(b.tripped(env.clock.now_ist()).await, want, "mark {price}");
        let rows = trip_rows(&audit).await;
        match want {
            None => assert!(rows.is_empty()),
            Some(_) => {
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0]["pnl"], json!(pnl));
                assert_eq!(rows[0]["equity_base"], json!("250000"));
                assert_eq!(rows[0]["session"], json!(1));
            }
        }
    }

    let env = Env::new().await;
    env.fill(1, TUE, true, "ABC", "cnc", 1000, "100", "10")
        .await;
    let (p, _marks) = pnl_with(&env, "250000", max_age()).await;
    assert_eq!(p.day_pnl().await, Err(SourceError::Unavailable));
    let (b, audit) = breaker(&env, p).await;
    assert_eq!(
        b.tripped(env.clock.now_ist()).await,
        Some(true),
        "fails closed"
    );
    let rows = trip_rows(&audit).await;
    assert_eq!(
        rows[0]["pnl"],
        serde_json::Value::Null,
        "never a zero figure"
    );
    assert_eq!(rows[0]["session"], json!(1));
}

/// AC-29: P#1 lost on day 1 (cash 94,984). P#2 created on day 2 before any trade: day base
/// 1,00,000 (3 % = 3,000), the week still carries the loss on a base of 1,00,000 (6 % = 6,000).
#[tokio::test]
async fn new_day_switch_fresh_day_base_week_kept() {
    let env = Env::with_cash("100000").await;
    env.fill(1, MON, true, "ABC", "cnc", 100, "100", "8").await;
    env.fill(1, MON, false, "ABC", "cnc", 100, "50", "8").await;
    assert_eq!(env.cash().await, d("94984"));
    second_session(&env, 2, "100000").await;
    let (p, _m) = pnl_with(&env, "100000", max_age()).await;
    let got = p.day_pnl().await.unwrap();
    assert_eq!((got.pnl, got.equity_base), (d("0"), d("100000")));
    assert_eq!(got.equity_base * d("3") / d("100"), d("3000"));
    let week = oracle(&env, "100000", |_| None).await.week;
    assert_eq!((week.pnl, week.equity_base), (d("-5016"), d("100000")));
    assert_eq!(week.equity_base * d("6") / d("100"), d("6000"));
}

/// AC-29: P#1 trades again on day 2 and only then P#2 is created: the day base stays P#1's
/// 94,984 (3 % = 2,849.52); the switch never raises it.
#[tokio::test]
async fn switch_after_trading_today_keeps_day_base() {
    let env = Env::with_cash("100000").await;
    env.fill(1, MON, true, "ABC", "cnc", 100, "100", "8").await;
    env.fill(1, MON, false, "ABC", "cnc", 100, "50", "8").await;
    env.fill(1, TUE, true, "ABC", "cnc", 10, "100", "1").await;
    env.fill(1, TUE, false, "ABC", "cnc", 10, "100", "1").await;
    second_session(&env, 2, "100000").await;
    let (p, _m) = pnl_with(&env, "100000", max_age()).await;
    let got = p.day_pnl().await.unwrap();
    assert_eq!((got.pnl, got.equity_base), (d("-2"), d("94984")));
    assert_eq!(got.equity_base * d("3") / d("100"), d("2849.52"));
    // The week keeps both days of P#1.
    let week = oracle(&env, "100000", |_| None).await.week;
    assert_eq!(week.pnl, d("-5018"));
}

/// AC-29: P#1 idle today, only the new P#2 trades today: the base is P#2's 1,00,000, not P#1's
/// 94,984 (P#1 has no line in the window).
#[tokio::test]
async fn switch_when_only_the_new_session_traded_today() {
    let env = Env::with_cash("100000").await;
    env.fill(1, MON, true, "ABC", "cnc", 100, "100", "8").await;
    env.fill(1, MON, false, "ABC", "cnc", 100, "50", "8").await;
    second_session(&env, 2, "100000").await;
    env.fill(2, TUE, true, "XYZ", "cnc", 10, "100", "1").await;
    env.fill(2, TUE, false, "XYZ", "cnc", 10, "100", "1").await;
    let (p, _m) = pnl_with(&env, "100000", max_age()).await;
    let got = p.day_pnl().await.unwrap();
    assert_eq!((got.pnl, got.equity_base), (d("-2"), d("100000")));
    let week = oracle(&env, "100000", |_| None).await.week;
    assert_eq!(week.pnl, d("-5018"));
}

/// AC-31: a loss with no trip row, then P#2 and a restart: the breaker re-trips from the
/// re-derived P&L, and the row names the active session. A small loss does not.
#[tokio::test]
async fn loss_without_trip_row_retrips_after_new_session_restart() {
    for (sell, trips) in [("40", true), ("95", false)] {
        let env = Env::new().await;
        day_loss(&env, sell).await; // 100 at 100 -> sell: -6,020 or -520
        second_session(&env, 2, "250000").await;
        drop(env.start_ok("restart").await);
        let rt = env.start_ok("restart again").await;
        let (p, _m) = pnl_with(&env, "250000", max_age()).await;
        let (b, audit) = breaker(&env, p).await;
        assert!(trip_rows(&audit).await.is_empty(), "no trip row before");
        let got = b.tripped(env.clock.now_ist()).await;
        let rows = trip_rows(&audit).await;
        if trips {
            assert_eq!(got, Some(true));
            assert_eq!(rows[0]["pnl"], json!("-6020"));
            assert_eq!(rows[0]["session"], json!(2));
        } else {
            assert_eq!(got, None);
            assert!(rows.is_empty());
        }
        drop(rt);
    }
}

/// AC-5 (slice-4 part): after a loss in P#1 that tripped, P#2 and a restart: the figures still
/// include the loss, the breaker stays latched (not re-announced), the engaged kill switch stays
/// engaged; the latch clears only on the next trading day.
#[tokio::test]
async fn loss_latch_and_kill_switch_survive_new_session_and_restart_ac5() {
    let mut env = Env::new().await;
    day_loss(&env, "40").await;
    {
        let (p, _m) = pnl_with(&env, "250000", max_age()).await;
        let (b, _a) = breaker(&env, p).await;
        assert_eq!(b.tripped(env.clock.now_ist()).await, Some(true));
    }
    {
        let first = env.start_ok("engage").await;
        first
            .handle
            .set_kill_switch(true, "tester", "stay")
            .await
            .unwrap();
    }
    second_session(&env, 2, "250000").await;
    let rt = env.start_ok("restart").await;
    assert!(
        rt.kill_switch.read().await.engaged,
        "kill switch stays engaged"
    );

    let (p, _m) = pnl_with(&env, "250000", max_age()).await;
    let got = p.day_pnl().await.unwrap();
    assert_eq!((got.pnl, got.equity_base), (d("-6020"), d("250000")));
    let week = oracle(&env, "250000", |_| None).await.week;
    assert_eq!(week.pnl, d("-6020"));
    let (b, audit) = breaker(&env, p).await;
    assert_eq!(
        b.tripped(env.clock.now_ist()).await,
        Some(false),
        "still latched"
    );
    assert_eq!(trip_rows(&audit).await.len(), 1, "no second row");
    drop(rt);

    env.set_time(WED, 10, 30);
    let (p, _m) = pnl_with(&env, "250000", max_age()).await;
    let (b, _a) = breaker(&env, p).await;
    assert_eq!(
        b.tripped(env.clock.now_ist()).await,
        None,
        "next trading day clears"
    );
}
