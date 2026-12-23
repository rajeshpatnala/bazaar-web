//! F10 slice 10 / 3b: AC-51 (alarm `session_nearly_full`), AC-26 (cap through the pipeline),
//! AC-55 (restored position without a spec alarms) and AC-60 (restart on a stale master, exit
//! fills). Most tests use the pass-through `desk`, so the executor's own checks decide; AC-60's
//! exit goes through the real gate (`desk_real_gate`), its entry stays on the pass-through desk
//! (the real-gate entry refusal is a LIVE 9a1 test).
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
    let ok = desk.order(Side::Buy, "ABC", Product::Cnc, 20, "100").await;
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
    let got = desk.order(Side::Buy, "ABC", Product::Cnc, 20, "100").await;
    assert_eq!(got, Err(ExecError::SessionLineCap));
    assert_eq!(rt.paper.working_count(), 0);
    // RG-Q3: the pipeline records the order as Rejected (an order row and its own audit rows);
    // the ledger and the session events are untouched, no fill.
    let after = full.rows().await;
    assert_eq!(after.0, before.0, "a refused buy writes no ledger line");
    assert_eq!(after.2, before.2, "no session event");
    assert_eq!(after.3, before.3 + 1, "one order row, rejected");
}

/// Past the exit cap a partial sell is refused by name while the whole pool still exits.
#[tokio::test]
async fn cap_refuses_buy_allows_exit_server() {
    let env = Env::new().await;
    env.fill(1, MON, true, "ABC", "cnc", 100, "100", "1").await;
    env.fill_to(1, lines(SESSION_EXIT_CAP) + 1).await;
    let rt = env.start_ok("10,001 lines holding 100 ABC").await;
    let mut desk = env.desk(&rt).await;
    let part = desk.order(Side::Sell, "ABC", Product::Cnc, 50, "100").await;
    assert_eq!(part, Err(ExecError::SessionLineCapPartialExit));
    let full = desk
        .order(Side::Sell, "ABC", Product::Cnc, 100, "100")
        .await;
    assert_eq!(full, Ok(()));
    let (driver, _) = env.driver(&rt);
    driver
        .on_tick(&env.next_tick("ABC", "101", 1_000_000))
        .await;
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
        assert!(
            !a.message.contains("GONE") && !a.code.contains("GONE"),
            "{a:?}"
        );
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

/// What one full exit of the 250 ABC leaves behind: (charge, proceeds, cash after, pool).
type ExitFigures = (Decimal, Decimal, Decimal, (u32, Decimal, Decimal));

/// Restart with Rs 25,000 of CNC (250 at 100, charge 10) and exit all of it on the next tick.
/// `stale`: the master was last imported yesterday and today's was not stored.
async fn exit_on_master(stale: bool) -> ExitFigures {
    let mut env = Env::with_cash("100000").await;
    env.fill(1, MON, true, "ABC", "cnc", 250, "100", "10").await;
    assert_eq!(TUE, (12, 1));
    if stale {
        env.set_time((12, 2), 10, 30); // the master was imported on TUE; today's was not stored
    }
    let rt = env.start_ok("restart holding 250 ABC").await;
    assert_eq!(rt.paper.position("ABC", Product::Cnc), 250);
    let mut desk = env.desk(&rt).await;
    // Limit 90 against a price of 101: where the entry is accepted (fresh master) it stays working,
    // never fills on the exit tick, so both runs end with the same ledger.
    let entry = desk.order(Side::Buy, "ABC", Product::Cnc, 20, "90").await;
    let waiting = usize::from(!stale);
    if stale {
        assert_eq!(
            entry,
            Err(ExecError::InvalidInput("stale instrument master"))
        );
        assert_eq!(rt.paper.working_count(), 0);
    } else {
        assert_eq!(entry, Ok(()), "a fresh master accepts the entry");
        assert_eq!(rt.paper.working_count(), 1);
    }
    // The reduce-only flag alone is no proof: held + 1 is refused on either master.
    let over = desk
        .order(Side::Sell, "ABC", Product::Cnc, 251, "100")
        .await;
    assert_eq!(over, Err(ExecError::InvalidInput("no position to sell")));
    let (rows, cash) = (env.rows().await.0.len(), env.cash().await);
    assert_eq!(cash, d("100000") - d("25000") - d("10"), "setup");
    // The exit goes through the real DecisionGate (held 250 read from the restored book).
    let mut gated = env.desk_real_gate(&rt, "100000").await;
    let exit = gated
        .order(Side::Sell, "ABC", Product::Cnc, 250, "100")
        .await;
    assert_eq!(exit, Ok(()));
    let (driver, _) = env.driver(&rt);
    driver
        .on_tick(&env.next_tick("ABC", "101", 1_000_000))
        .await;
    assert_eq!(rt.paper.position("ABC", Product::Cnc), 0);
    assert_eq!(
        rt.paper.working_count(),
        waiting,
        "only the unfilled entry waits"
    );
    let new = env.rows().await.0;
    assert_eq!(new.len(), rows + 2, "one charge and one sell");
    let amount = |r: &String| d(r.split('|').nth(3).unwrap());
    let (charge, sell) = (amount(&new[rows]), amount(&new[rows + 1]));
    assert!(charge < Decimal::ZERO, "charges debited: {charge}");
    assert_eq!(env.cash().await, cash + charge + sell);
    // Realised P&L of the round trip: proceeds less cost, the buy charge and the sell charge.
    let realised = sell - d("25000") - d("10") + charge;
    assert_eq!(realised, env.cash().await - d("100000"), "realised P&L");
    assert_eq!(
        (charge, sell, realised),
        (d("-41.28"), d("25000"), d("-51.28"))
    );
    (charge, sell, env.cash().await, env.pool("ABC", "cnc").await)
}

/// AC-60: restart with an open Rs 25,000 CNC position on a master last imported yesterday; the
/// approved full exit is accepted and fills on the next tick with every figure (charge, proceeds,
/// cash, pool) exactly as on a fresh master; an entry on the same master is refused naming the
/// stale master; selling held + 1 is refused `no position to sell`.
#[tokio::test]
async fn restart_with_open_position_on_stale_master_exit_fills() {
    let stale = exit_on_master(true).await;
    let fresh = exit_on_master(false).await;
    assert_eq!(stale, fresh, "a stale master changes no figure of the exit");
    assert_eq!(stale.3, (0, Decimal::ZERO, Decimal::ZERO));
}

// ---- gaps raised by the reviewers (tests-first list, 2026-12-16) ----
// Assumed names: `ALARM_RESTORED_WITHOUT_SPEC` ("restored_without_spec") re-exported from
// `bazaar_server::runtime` beside `ALARM_SQUARE_OFF`; text per RG-Q4.

use bazaar_paper::line_cap::RESTORE_READ_BOUND;
use bazaar_server::runtime::ALARM_RESTORED_WITHOUT_SPEC;
use restore_common::Desk;

fn no_spec_text(n: usize) -> String {
    format!("{n} restored positions have no instrument spec and cannot be exited until it loads")
}

async fn order_states(env: &Env) -> Vec<String> {
    sqlx::query_scalar("SELECT state FROM orders ORDER BY created_ns")
        .fetch_all(&env.raw().await)
        .await
        .unwrap()
}

/// RG-Q3 / AC-26: an approved buy at the cap passes the pass-through gate and the paper executor
/// refuses it: the order ends Rejected, no ledger line, no session event, cash unchanged.
#[tokio::test]
async fn pipeline_buy_at_cap_is_rejected_and_writes_no_ledger_line() {
    let env = Env::new().await;
    env.fill_to(1, lines(SESSION_BUY_CAP) + 1).await;
    let rt = env.start_ok("9,001 lines").await;
    let (before, cash) = (env.rows().await, env.cash().await);
    let mut desk = env.desk(&rt).await;
    let got = desk.order(Side::Buy, "ABC", Product::Cnc, 20, "100").await;
    assert_eq!(got, Err(ExecError::SessionLineCap));
    let after = env.rows().await;
    assert_eq!(after.0, before.0, "no ledger line, no fill");
    assert_eq!(after.2, before.2, "no session event");
    assert_eq!(after.3, before.3 + 1, "the order row exists");
    let states = order_states(&env).await;
    assert_eq!(states.len(), 1);
    assert!(states[0].to_lowercase().contains("reject"), "{states:?}");
    assert_eq!(env.cash().await, cash);
    assert_eq!(rt.paper.working_count(), 0);
}

/// Real store, odd counts: 9,999 lines still allow a partial sell, 10,001 refuse it by name.
#[tokio::test]
async fn real_store_partial_sell_boundary() {
    let env = Env::new().await;
    env.fill(1, MON, true, "ABC", "cnc", 100, "100", "1").await;
    env.fill_to(1, lines(SESSION_EXIT_CAP) - 1).await;
    let rt = env.start_ok("9,999 lines").await;
    let mut desk = env.desk(&rt).await;
    let part = desk.order(Side::Sell, "ABC", Product::Cnc, 50, "100").await;
    assert_eq!(part, Ok(()), "a partial sell passes below the exit cap");
    drop(rt);
    let env = Env::new().await;
    env.fill(1, MON, true, "ABC", "cnc", 100, "100", "1").await;
    env.fill_to(1, lines(SESSION_EXIT_CAP) + 1).await;
    let rt = env.start_ok("10,001 lines").await;
    let mut desk = env.desk(&rt).await;
    let part = desk.order(Side::Sell, "ABC", Product::Cnc, 50, "100").await;
    assert_eq!(part, Err(ExecError::SessionLineCapPartialExit));
    assert_eq!(rt.paper.working_count(), 0);
}

/// Only the active session's lines count (lower session forged active, as in the 2b2 tests).
#[tokio::test]
async fn cap_counts_active_session_only_on_the_real_store() {
    // P#1 flat with 10,001 lines, active P#2 with 3: a buy is accepted.
    let env = Env::new().await;
    env.fill_to(1, lines(SESSION_EXIT_CAP) + 1).await;
    env.forge_line(2, "opening", "100000", TUE).await;
    env.open_session_event(2).await;
    env.fill_to(2, 3).await;
    let rt = env.start_ok("P#1 long, P#2 active and short").await;
    let mut desk = env.desk(&rt).await;
    let ok = desk.order(Side::Buy, "ABC", Product::Cnc, 20, "100").await;
    assert_eq!(ok, Ok(()));
    drop(rt);
    // Reverse: P#1 holds 5 lines, active P#2 holds the buy cap.
    let env = Env::new().await;
    env.fill_to(1, 5).await;
    env.forge_line(2, "opening", "100000", TUE).await;
    env.open_session_event(2).await;
    env.fill_to(2, lines(SESSION_BUY_CAP) + 1).await;
    let rt = env.start_ok("P#1 short, P#2 active and full").await;
    let mut desk = env.desk(&rt).await;
    let got = desk.order(Side::Buy, "ABC", Product::Cnc, 20, "100").await;
    assert_eq!(got, Err(ExecError::SessionLineCap));
}

/// The alarm stays on every check after a fill takes the session to the cap, carries no symbol
/// or amount, and is gone once a near-empty session is the active one.
#[tokio::test]
async fn session_nearly_full_alarm_lifecycle() {
    let env = Env::new().await;
    env.fill_to(1, lines(SESSION_BUY_CAP) - 1).await;
    let rt = env.start_ok("8,999 lines").await;
    let (driver, alarms) = env.driver(&rt);
    let code = ALARM_SESSION_NEARLY_FULL.to_owned();
    driver.on_timer().await;
    assert!(!codes(&alarms).contains(&code));
    env.fill_to(1, lines(SESSION_BUY_CAP) + 1).await; // the fill that reaches the cap
    for _ in 0..3 {
        driver.on_timer().await;
        let got = alarms.snapshot();
        let a = got
            .iter()
            .find(|a| a.code == code)
            .expect("alarm on every check");
        for bad in ["ABC", "XYZ", "ledger", "Rs"] {
            assert!(!a.message.contains(bad), "{a:?}");
        }
    }
    env.forge_line(2, "opening", "100000", TUE).await;
    env.open_session_event(2).await;
    env.fill_to(2, 3).await;
    driver.on_timer().await;
    assert!(
        !codes(&alarms).contains(&code),
        "absent after a switch to a near-empty session"
    );
}

/// AC-55: both positions kept, the alarm is matched by code with the exact text and the count,
/// on the first and every later check (timer and tick); it follows the specs on a restart.
#[tokio::test]
async fn restored_without_spec_alarm_code_text_and_count() {
    let env = Env::new().await;
    env.fill(1, MON, true, "GONE", "cnc", 5, "100", "1").await;
    env.fill(1, MON, true, "GONE2", "mis", 5, "100", "1").await;
    let rt = env.start_ok("two held without a spec").await;
    assert_eq!(rt.paper.position("GONE", Product::Cnc), 5);
    assert_eq!(rt.paper.position("GONE2", Product::Mis), 5);
    let (driver, alarms) = env.driver(&rt);
    let find = |alarms: &bazaar_server::state::AlarmBoard| {
        alarms
            .snapshot()
            .into_iter()
            .find(|a| a.code == ALARM_RESTORED_WITHOUT_SPEC)
    };
    assert_eq!(ALARM_RESTORED_WITHOUT_SPEC, "restored_without_spec");
    for _ in 0..2 {
        driver.on_timer().await;
        let a = find(&alarms).expect("alarm on the timer check");
        assert_eq!(a.message, no_spec_text(2));
    }
    driver.on_tick(&env.next_tick("ABC", "100", 1000)).await;
    assert_eq!(
        find(&alarms).expect("alarm on the tick check").message,
        no_spec_text(2)
    );
    drop(rt);
    // One spec loads (GONE is in the master, off every watchlist): the count is 1.
    env.import_master(&["ABC", "XYZ", "GONE"]).await;
    let rt = env.start_ok("one spec present").await;
    let (driver, alarms) = env.driver(&rt);
    driver.on_timer().await;
    assert_eq!(find(&alarms).expect("alarm stays").message, no_spec_text(1));
    drop(rt);
    // Every spec present: no such alarm.
    env.import_master(&["ABC", "XYZ", "GONE", "GONE2"]).await;
    let rt = env.start_ok("both specs present").await;
    let (driver, alarms) = env.driver(&rt);
    driver.on_timer().await;
    assert!(find(&alarms).is_none(), "{:?}", alarms.snapshot());
}

/// CR-373-2: the spec lookup runs on the timer pass only; a tick neither raises nor clears it.
#[tokio::test]
async fn no_spec_alarm_is_checked_on_the_timer_not_the_tick() {
    let env = Env::new().await;
    env.fill(1, MON, true, "GONE", "cnc", 5, "100", "1").await;
    let rt = env.start_ok("one held without a spec").await;
    let (driver, alarms) = env.driver(&rt);
    let up = |a: &bazaar_server::state::AlarmBoard| {
        codes(a).iter().any(|c| c == ALARM_RESTORED_WITHOUT_SPEC)
    };
    driver.on_tick(&env.next_tick("ABC", "100", 1000)).await;
    assert!(!up(&alarms), "{:?}", alarms.snapshot());
    driver.on_timer().await;
    assert!(up(&alarms));
}

/// AC-61 helper: the held `symbol` (100 cnc) restarts, an entry is refused as exit-only, and the
/// approved full exit fills with every figure moving.
async fn exit_only_exit_fills(env: &Env, symbol: &str) {
    let rt = env
        .start_ok("restart holding a symbol off the watchlists")
        .await;
    assert_eq!(rt.paper.position(symbol, Product::Cnc), 100);
    let mut desk: Desk = env.desk(&rt).await;
    let entry = desk.order(Side::Buy, symbol, Product::Cnc, 20, "100").await;
    assert_eq!(entry, Err(ExecError::InvalidInput("exit-only held symbol")));
    let (rows, cash) = (env.rows().await.0.len(), env.cash().await);
    let exit = desk
        .order(Side::Sell, symbol, Product::Cnc, 100, "100")
        .await;
    assert_eq!(exit, Ok(()));
    let (driver, _) = env.driver(&rt);
    driver
        .on_tick(&env.next_tick(symbol, "101", 1_000_000))
        .await;
    assert_eq!(rt.paper.position(symbol, Product::Cnc), 0);
    let new = env.rows().await.0;
    assert_eq!(new.len(), rows + 2, "one charge and one sell");
    let amount = |r: &String| d(r.split('|').nth(3).unwrap());
    let (charge, sell) = (amount(&new[rows]), amount(&new[rows + 1]));
    assert!(charge < Decimal::ZERO, "charges debited: {charge}");
    assert!(sell > Decimal::ZERO, "proceeds {sell}");
    assert_eq!(env.cash().await, cash + charge + sell);
    let zero = Decimal::ZERO;
    assert_eq!(env.pool(symbol, "cnc").await, (0, zero, zero));
    // The same exit of a symbol that IS on the watchlist books the very same figures.
    let control = Env::new().await;
    control
        .fill(1, MON, true, "ABC", "cnc", 100, "100", "1")
        .await;
    let rt = control.start_ok("restart holding a watchlist symbol").await;
    let mut desk = control.desk(&rt).await;
    let at = control.rows().await.0.len();
    let ok = desk
        .order(Side::Sell, "ABC", Product::Cnc, 100, "100")
        .await;
    assert_eq!(ok, Ok(()));
    let (driver, _) = control.driver(&rt);
    driver
        .on_tick(&control.next_tick("ABC", "101", 1_000_000))
        .await;
    let rows = control.rows().await.0;
    assert_eq!(rows.len(), at + 2);
    assert_eq!(
        (amount(&rows[at]), amount(&rows[at + 1])),
        (charge, sell),
        "charge and proceeds equal the watchlist symbol's"
    );
    assert_eq!(control.cash().await, env.cash().await, "cash equal");
}

async fn held_off_watchlists() -> Env {
    let env = Env::new().await;
    env.import_master(&["ABC", "XYZ", "QQQ"]).await;
    env.fill(1, MON, true, "QQQ", "cnc", 100, "100", "1").await;
    env
}

#[tokio::test]
async fn exit_of_held_symbol_removed_from_watchlist_after_restart() {
    let env = held_off_watchlists().await; // watchlist holds ABC and XYZ only
    exit_only_exit_fills(&env, "QQQ").await;
}

#[tokio::test]
async fn exit_of_held_symbol_with_unreadable_watchlists_after_restart() {
    let env = held_off_watchlists().await;
    env.write_watchlists("this is [not toml");
    exit_only_exit_fills(&env, "QQQ").await;
}

#[tokio::test]
async fn exit_of_held_symbol_with_more_watchlist_symbols_than_max_specs_after_restart() {
    let env = held_off_watchlists().await;
    let half = bazaar_cli::specs::MAX_SPECS / 2 + 1;
    let list = |name: &str, from: usize| {
        let symbols: Vec<String> = (from..from + half).map(|i| format!("\"S{i}\"")).collect();
        format!(
            "[[watchlist]]\nname = \"{name}\"\nsymbols = [{}]\n",
            symbols.join(",")
        )
    };
    let body = format!(
        "schema_version = 1\nverified_on = \"2026-01-05\"\nsource = \"test\"\n{}{}",
        list("a", 0),
        list("b", half)
    );
    env.write_watchlists(&body);
    exit_only_exit_fills(&env, "QQQ").await;
}

/// AC-26: past the exit cap a full exit and the MIS square-off still fill, the final count stays
/// under the read bound and a restart restores a flat book.
#[tokio::test]
async fn exit_near_replay_cap_never_strands_position_and_restores_flat() {
    let env = Env::new().await;
    env.fill(1, MON, true, "ABC", "cnc", 100, "100", "1").await;
    env.fill(1, MON, true, "XYZ", "mis", 100, "100", "1").await;
    env.fill_to(1, lines(SESSION_EXIT_CAP) + 1).await;
    let rt = env.start_ok("10,001 lines, two pools open").await;
    let mut desk = env.desk(&rt).await;
    let exit = desk
        .order(Side::Sell, "ABC", Product::Cnc, 100, "100")
        .await;
    assert_eq!(exit, Ok(()));
    let (driver, _) = env.driver(&rt);
    driver.on_timer().await; // the MIS carry is overdue: the square-off is queued
    driver
        .on_tick(&env.next_tick("ABC", "101", 1_000_000))
        .await;
    driver
        .on_tick(&env.next_tick("XYZ", "101", 1_000_000))
        .await;
    assert_eq!(rt.paper.position("ABC", Product::Cnc), 0);
    assert_eq!(rt.paper.position("XYZ", Product::Mis), 0);
    assert!(env.lines_in(1).await < i64::try_from(RESTORE_READ_BOUND).unwrap());
    drop(rt);
    let again = env.start_ok("restart after the exits").await;
    assert_eq!(again.paper.position("ABC", Product::Cnc), 0);
    assert_eq!(again.paper.position("XYZ", Product::Mis), 0);
}

/// AC-26 (RG line 11): a partial CNC sell accepted below the buy cap is still working when the
/// session passes the exit cap; the sell of the rest closes the pool and is accepted, both fill,
/// the MIS square-off fills, the count stays under the read bound and the restart is flat.
#[tokio::test]
async fn exit_near_replay_partial_sell_working_from_before_the_cap() {
    let env = Env::new().await;
    env.fill(1, MON, true, "ABC", "cnc", 100, "100", "1").await;
    env.fill(1, MON, true, "XYZ", "mis", 100, "100", "1").await;
    env.fill_to(1, lines(SESSION_BUY_CAP) - 1).await;
    let rt = env.start_ok("8,999 lines, two pools open").await;
    let mut desk = env.desk(&rt).await;
    let part = desk.order(Side::Sell, "ABC", Product::Cnc, 40, "100").await;
    assert_eq!(part, Ok(()), "a partial sell passes below the cap");
    assert_eq!(rt.paper.working_count(), 1);
    env.fill_to(1, lines(SESSION_EXIT_CAP) + 1).await; // the session passes the exit cap
    let again = desk.order(Side::Sell, "ABC", Product::Cnc, 30, "100").await;
    assert_eq!(
        again,
        Err(ExecError::SessionLineCapPartialExit),
        "a sell that does not close the pool is refused"
    );
    let rest = desk.order(Side::Sell, "ABC", Product::Cnc, 60, "100").await;
    assert_eq!(rest, Ok(()), "the rest closes the pool with the working 4");
    assert_eq!(rt.paper.working_count(), 2);
    let (driver, _) = env.driver(&rt);
    driver.on_timer().await; // the MIS carry is overdue: the square-off is queued
    driver
        .on_tick(&env.next_tick("ABC", "101", 1_000_000))
        .await;
    driver
        .on_tick(&env.next_tick("XYZ", "101", 1_000_000))
        .await;
    assert_eq!(rt.paper.position("ABC", Product::Cnc), 0);
    assert_eq!(rt.paper.position("XYZ", Product::Mis), 0);
    assert_eq!(rt.paper.working_count(), 0);
    assert!(env.lines_in(1).await < i64::try_from(RESTORE_READ_BOUND).unwrap());
    drop(rt);
    let again = env.start_ok("restart after the exits").await;
    assert_eq!(again.paper.position("ABC", Product::Cnc), 0);
    assert_eq!(again.paper.position("XYZ", Product::Mis), 0);
}

/// RISK-373-6: just below `EXIT_READ_GUARD` a whole exit passes with no read-bound alarm; past
/// it the alarm is up on every driver check (timer and tick), a sell is refused by the
/// read-bound rule with nothing written, and the session still restarts holding the pool.
#[tokio::test]
async fn past_read_guard_sell_refused_with_alarm_on_the_real_store() {
    use bazaar_paper::line_cap::EXIT_READ_GUARD;
    use bazaar_server::runtime::ALARM_SESSION_READ_BOUND;
    assert_eq!(ALARM_SESSION_READ_BOUND, "session_read_bound");
    let code = ALARM_SESSION_READ_BOUND.to_owned();
    let below = Env::new().await;
    below
        .fill(1, MON, true, "ABC", "cnc", 100, "100", "1")
        .await;
    below.fill_to(1, lines(EXIT_READ_GUARD) - 1).await;
    let rt = below.start_ok("27,997 lines").await;
    let (driver, alarms) = below.driver(&rt);
    driver.on_timer().await;
    assert!(!codes(&alarms).contains(&code));
    let mut desk = below.desk(&rt).await;
    let ok = desk
        .order(Side::Sell, "ABC", Product::Cnc, 100, "100")
        .await;
    assert_eq!(ok, Ok(()), "a whole exit passes below the guard");
    drop(rt);

    let past = Env::new().await;
    past.fill(1, MON, true, "ABC", "cnc", 100, "100", "1").await;
    past.fill_to(1, lines(EXIT_READ_GUARD) + 1).await;
    let rt = past.start_ok("27,999 lines").await;
    let (driver, alarms) = past.driver(&rt);
    driver.on_timer().await;
    assert!(codes(&alarms).contains(&code), "timer");
    driver
        .on_tick(&past.next_tick("ABC", "100", 1_000_000))
        .await;
    assert!(codes(&alarms).contains(&code), "tick");
    let (before, cash) = (past.lines_in(1).await, past.cash().await);
    let mut desk = past.desk(&rt).await;
    let got = desk
        .order(Side::Sell, "ABC", Product::Cnc, 100, "100")
        .await;
    assert_eq!(got, Err(ExecError::SessionReadBound), "the read-bound rule");
    assert_eq!(rt.paper.working_count(), 0);
    assert_eq!(rt.paper.position("ABC", Product::Cnc), 100);
    assert_eq!((past.lines_in(1).await, past.cash().await), (before, cash));
    drop(rt);
    let again = past.start_ok("restart past the guard").await;
    assert_eq!(again.paper.position("ABC", Product::Cnc), 100);
}

/// RISK-373-8 (AC-67): one rule, two callers. Two MIS pools and 999 working buys leave no room
/// for a sell one pair over `RESTORE_READ_BOUND - 2,000 - 4`, which is below `EXIT_READ_GUARD`:
/// the alarm is raised on the timer and on a tick although the static guard is not passed,
/// the sell is refused by the read-bound rule. (Recovery is not asserted: see the end.)
#[tokio::test]
async fn read_bound_alarm_raised_when_room_short_below_guard() {
    use bazaar_paper::line_cap::{EXIT_READ_GUARD, MAX_WORKING_ORDERS};
    use bazaar_server::runtime::ALARM_SESSION_READ_BOUND;
    let code = ALARM_SESSION_READ_BOUND.to_owned();
    let limit = RESTORE_READ_BOUND - 2 * MAX_WORKING_ORDERS - 2 * 2;
    assert!(
        limit < EXIT_READ_GUARD,
        "the reserve must bind, not the guard"
    );
    let env = Env::with_cash("5000000").await;
    env.fill(1, MON, true, "ABC", "cnc", 100, "100", "1").await;
    env.fill(1, MON, true, "ABC", "mis", 5, "100", "1").await;
    env.fill(1, MON, true, "XYZ", "mis", 5, "100", "1").await;
    let rt = env.start_ok("two MIS pools").await;
    let mut desk = env.desk(&rt).await;
    for _ in 0..MAX_WORKING_ORDERS - 1 {
        let got = desk
            .order(Side::Buy, "ABC", Product::Cnc, 20, "99.95")
            .await;
        assert_eq!(got, Ok(()), "setup: a working buy");
    }
    assert_eq!(rt.paper.working_count(), MAX_WORKING_ORDERS - 1);
    let (driver, alarms) = env.driver(&rt);
    env.fill_to(1, lines(limit) - 1).await;
    driver.on_timer().await;
    assert!(
        !codes(&alarms).contains(&code),
        "room for the sell: no alarm"
    );
    assert!(!rt.paper.sell_room_short().await);

    env.fill_to(1, lines(limit) + 1).await;
    driver.on_timer().await;
    assert!(codes(&alarms).contains(&code), "timer");
    assert!(rt.paper.sell_room_short().await, "same rule as the alarm");
    let got = desk
        .order(Side::Sell, "ABC", Product::Cnc, 100, "100")
        .await;
    assert_eq!(got, Err(ExecError::SessionReadBound), "the read-bound rule");

    // a tick alone raises it too (a fresh board, no timer pass)
    let (tick_driver, tick_alarms) = env.driver(&rt);
    tick_driver
        .on_tick(&env.next_tick("ABC", "100", 1_000_000))
        .await;
    assert!(codes(&tick_alarms).contains(&code), "tick");

    // Recovery is not asserted here: the day buys expire on the next IST date, but the overdue
    // MIS square-offs then fill and add ledger lines past the static EXIT_READ_GUARD (27,998),
    // which refuses sells on its own (RISK-373-6, not 3i code), so the alarm correctly stays up.
    env.clock.advance(chrono::Duration::days(1));
    driver.on_timer().await;
    assert!(
        rt.paper.working_count() <= 2,
        "day buys expired; only square-offs may remain"
    );
}

/// Developer test added after sign-off (AC-67, the alarm clears when room returns): no MIS
/// pool, 997 working CNC day buys and 2 working MIS buys, so the same `limit` as above binds
/// below `EXIT_READ_GUARD`. At the square-off time the MIS buys are cancelled (no ledger line),
/// room returns, the next pass clears the alarm and a probe sell is accepted.
#[tokio::test]
async fn read_bound_alarm_clears_when_mis_buys_are_cancelled() {
    use bazaar_paper::line_cap::{EXIT_READ_GUARD, MAX_WORKING_ORDERS};
    use bazaar_server::runtime::ALARM_SESSION_READ_BOUND;
    let code = ALARM_SESSION_READ_BOUND.to_owned();
    let limit = RESTORE_READ_BOUND - 2 * MAX_WORKING_ORDERS - 2 * 2;
    assert!(limit + 1 < EXIT_READ_GUARD, "the reserve must bind");
    let env = Env::with_cash("5000000").await;
    env.fill(1, MON, true, "ABC", "cnc", 100, "100", "1").await;
    let rt = env.start_ok("one CNC pool").await;
    let mut desk = env.desk(&rt).await;
    for _ in 0..MAX_WORKING_ORDERS - 3 {
        let got = desk.order(Side::Buy, "ABC", Product::Cnc, 20, "99.95");
        assert_eq!(got.await, Ok(()), "setup: a working CNC buy");
    }
    for _ in 0..2 {
        let got = desk.order(Side::Buy, "XYZ", Product::Mis, 20, "99.95");
        assert_eq!(got.await, Ok(()), "setup: a working MIS buy");
    }
    assert_eq!(rt.paper.working_count(), MAX_WORKING_ORDERS - 1);
    let (driver, alarms) = env.driver(&rt);
    env.fill_to(1, lines(limit) + 1).await;
    driver.on_timer().await;
    assert!(codes(&alarms).contains(&code), "raised: no room");
    let got = desk.order(Side::Sell, "ABC", Product::Cnc, 100, "100");
    assert_eq!(
        got.await,
        Err(ExecError::SessionReadBound),
        "read-bound rule"
    );

    // the fixture's square-off time is 13:30; the clock is near 10:47 after the setup orders
    env.clock.advance(chrono::Duration::hours(3));
    driver.on_timer().await;
    let left = MAX_WORKING_ORDERS - 3;
    assert_eq!(rt.paper.working_count(), left, "MIS buys cancelled");
    assert_eq!(env.lines_in(1).await, lines(limit) + 1, "no ledger line");
    assert!(!codes(&alarms).contains(&code), "cleared when room returns");
    assert!(!rt.paper.sell_room_short().await, "room is back");
    let ok = desk.order(Side::Sell, "ABC", Product::Cnc, 100, "100");
    assert_eq!(ok.await, Ok(()), "the probe sell is accepted");
}
