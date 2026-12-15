//! F10 slice 10 / 3b: AC-51 (alarm `session_nearly_full`), AC-26 (cap through the pipeline),
//! AC-55 (restored position without a spec alarms) and AC-60 (restart on a stale master, exit
//! fills). The gate is the pass-through `desk`, so the executor's own checks decide; the gate's
//! stale-master verdicts are covered by the LIVE 9a1 tests.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod restore_common;

use bazaar_execution::executor::ExecError;
use bazaar_execution::types::Product;
use bazaar_paper::line_cap::{SESSION_BUY_CAP, SESSION_EXIT_CAP};
use bazaar_risk::types::Side;
use bazaar_server::runtime::{ALARM_SESSION_NEARLY_FULL, ALARM_SQUARE_OFF};
use restore_common::{Env, MON, TUE, d};
use rust_decimal::Decimal;

fn codes(alarms: &bazaar_server::state::AlarmBoard) -> Vec<String> {
    alarms.snapshot().into_iter().map(|a| a.code).collect()
}

fn lines(n: usize) -> i64 {
    i64::try_from(n).unwrap()
}

#[test]
fn ac51_alarm_code_is_fixed() {
    assert_eq!(ALARM_SESSION_NEARLY_FULL, "session_nearly_full");
}

/// Below the cap no alarm and a buy goes through; at or past it the alarm is on every driver
/// check (timer and tick) and a buy is refused `SessionLineCap` with nothing written.
/// (The filler adds line pairs onto the opening line, so the counts are odd: 8,999 and 9,001;
/// the exact 9,000 edge is the paper executor test
/// `ac51_buy_at_and_past_cap_refused_session_line_cap`.)
#[tokio::test]
async fn ac51_nearly_full_alarm_and_buy_refused_at_cap() {
    let below = Env::new().await;
    below.fill_to(1, lines(SESSION_BUY_CAP) - 1).await;
    let rt = below.start_ok("8,999 lines").await;
    let (driver, alarms) = below.driver(&rt);
    driver.on_timer().await;
    assert!(!codes(&alarms).contains(&ALARM_SESSION_NEARLY_FULL.to_owned()));
    let mut desk = below.desk(&rt).await;
    let ok = desk.order(Side::Buy, "ABC", Product::Cnc, 1, "100").await;
    assert_eq!(ok, Ok(()));

    let full = Env::new().await;
    full.fill_to(1, lines(SESSION_BUY_CAP) + 1).await;
    let rt = full.start_ok("9,001 lines").await;
    let (driver, alarms) = full.driver(&rt);
    let before = full.rows().await;
    for _ in 0..2 {
        driver.on_timer().await;
        assert!(codes(&alarms).contains(&ALARM_SESSION_NEARLY_FULL.to_owned()));
    }
    driver
        .on_tick(&full.next_tick("ABC", "100", 1_000_000))
        .await;
    assert!(codes(&alarms).contains(&ALARM_SESSION_NEARLY_FULL.to_owned()));
    let mut desk = full.desk(&rt).await;
    let got = desk.order(Side::Buy, "ABC", Product::Cnc, 1, "100").await;
    assert_eq!(got, Err(ExecError::SessionLineCap));
    assert_eq!(rt.paper.working_count(), 0);
    assert_eq!(full.rows().await, before, "a refused buy writes nothing");
}

/// Past the exit cap a partial sell is refused by name while the whole pool still exits.
#[tokio::test]
async fn cap_refuses_buy_allows_exit_server() {
    let env = Env::new().await;
    env.fill(1, MON, true, "ABC", "cnc", 10, "100", "1").await;
    env.fill_to(1, lines(SESSION_EXIT_CAP) + 1).await;
    let rt = env.start_ok("10,001 lines holding 10 ABC").await;
    let mut desk = env.desk(&rt).await;
    let part = desk.order(Side::Sell, "ABC", Product::Cnc, 5, "100").await;
    assert_eq!(part, Err(ExecError::SessionLineCapPartialExit));
    let full = desk.order(Side::Sell, "ABC", Product::Cnc, 10, "100").await;
    assert_eq!(full, Ok(()));
    let (driver, _) = env.driver(&rt);
    driver.on_tick(&env.next_tick("ABC", "99", 1_000_000)).await;
    assert_eq!(rt.paper.position("ABC", Product::Cnc), 0);
}

/// AC-55: a held symbol with no spec (CNC) starts, keeps the position and alarms with the count,
/// never the symbol, on every driver check. A flat history raises nothing.
#[tokio::test]
async fn restored_position_without_spec_alarms() {
    let env = Env::new().await;
    env.fill(1, MON, true, "GONE", "cnc", 5, "100", "1").await;
    env.fill(1, MON, true, "GONE2", "cnc", 5, "100", "1").await;
    let rt = env.start_ok("held CNC without a spec").await;
    assert_eq!(rt.paper.position("GONE", Product::Cnc), 5, "kept");
    let (driver, alarms) = env.driver(&rt);
    for _ in 0..2 {
        driver.on_timer().await;
        let got = alarms.snapshot();
        let a = got
            .iter()
            .find(|a| a.code != ALARM_SQUARE_OFF)
            .expect("a no-spec alarm");
        assert!(a.message.contains('2'), "count 2: {a:?}");
        assert!(!a.message.contains("GONE") && !a.code.contains("GONE"), "{a:?}");
        assert!(
            !codes(&alarms).contains(&ALARM_SQUARE_OFF.to_owned()),
            "a CNC position is not an MIS square-off"
        );
    }

    let flat = Env::new().await;
    flat.fill(1, MON, true, "GONE", "cnc", 5, "100", "1").await;
    flat.fill(1, MON, false, "GONE", "cnc", 5, "100", "1").await;
    let rt = flat.start_ok("flat history without a spec").await;
    let (driver, alarms) = flat.driver(&rt);
    driver.on_timer().await;
    assert!(alarms.snapshot().is_empty(), "{:?}", alarms.snapshot());
}

/// AC-55 (MIS): the interim square-off alarm still shows alongside the count alarm.
#[tokio::test]
async fn restored_mis_without_spec_still_raises_square_off_alarm() {
    let env = Env::new().await;
    env.fill(1, MON, true, "GONE", "mis", 5, "100", "1").await;
    let rt = env.start_ok("held MIS without a spec").await;
    let (driver, alarms) = env.driver(&rt);
    driver.on_timer().await;
    assert!(codes(&alarms).contains(&ALARM_SQUARE_OFF.to_owned()));
    assert!(alarms.snapshot().len() >= 2, "{:?}", alarms.snapshot());
}

/// AC-60: restart with an open Rs 25,000 CNC position on a master last imported yesterday; the
/// approved full exit is accepted and fills on the next tick with every figure moving as on a
/// fresh master; an entry on the same master is refused naming the stale master.
#[tokio::test]
async fn restart_with_open_position_on_stale_master_exit_fills() {
    let mut env = Env::new().await;
    env.fill(1, MON, true, "ABC", "cnc", 250, "100", "10").await;
    assert_eq!(TUE, (12, 1));
    env.set_time((12, 2), 10, 30); // the master was imported on TUE; today's was not stored
    let rt = env.start_ok("restart on a stale master").await;
    assert_eq!(rt.paper.position("ABC", Product::Cnc), 250);
    let mut desk = env.desk(&rt).await;
    let entry = desk.order(Side::Buy, "ABC", Product::Cnc, 5, "100").await;
    assert_eq!(entry, Err(ExecError::InvalidInput("stale instrument master")));
    assert_eq!(rt.paper.working_count(), 0);

    let (rows, cash) = (env.rows().await.0.len(), env.cash().await);
    assert_eq!(cash, d("100000") - d("25000") - d("10"), "setup");
    let exit = desk.order(Side::Sell, "ABC", Product::Cnc, 250, "100").await;
    assert_eq!(exit, Ok(()));
    assert_eq!(rt.paper.working_count(), 1);
    let (driver, _) = env.driver(&rt);
    driver
        .on_tick(&env.next_tick("ABC", "100", 1_000_000))
        .await;
    assert_eq!(rt.paper.position("ABC", Product::Cnc), 0);
    assert_eq!(rt.paper.working_count(), 0);
    let new = env.rows().await.0;
    assert_eq!(new.len(), rows + 2, "one charge and one sell");
    let amount = |r: &String| d(r.split('|').nth(3).unwrap());
    let (charge, sell) = (amount(&new[rows]), amount(&new[rows + 1]));
    assert!(charge < Decimal::ZERO, "charges debited: {charge}");
    assert!(sell > d("24000") && sell <= d("25000"), "proceeds {sell}");
    assert_eq!(env.cash().await, cash + charge + sell);
    assert_eq!(
        env.pool("ABC", "cnc").await,
        (0, Decimal::ZERO, Decimal::ZERO)
    );
}
