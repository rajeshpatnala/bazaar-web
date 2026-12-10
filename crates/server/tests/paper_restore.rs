//! F10 slice 10 / 3a acceptance (AC-11, AC-24, AC-25, the P17 read bound): a restart rebuilds the
//! paper position book from the active session's ledger, or does not start at all.
//! AC-50 names: `StartError::Restore(RestoreError::{Ledger, ReadBound})` and `paper::line_cap`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod restore_common;

use bazaar_core::clock::Clock;
use bazaar_execution::executor::ExecError;
use bazaar_execution::types::Product;
use bazaar_paper::cost_pool::replay::{LineFault, ReplayError};
use bazaar_paper::cost_pool::{PaperSessionId, PoolError};
use bazaar_paper::line_cap::{RESTORE_READ_BOUND, SESSION_BUY_CAP, SESSION_EXIT_CAP};
use bazaar_paper::pnl::PnlError;
use bazaar_paper::restore::RestoreError;
use bazaar_risk::types::Side;
use bazaar_server::runtime::{ALARM_SQUARE_OFF, StartError};
use chrono::Duration;
use restore_common::{Env, FRI, MON, TUE, d, stamp};
use rust_decimal::Decimal;

const NO_POSITION: ExecError = ExecError::InvalidInput("no position to sell");

/// A database holding 10 ABC cnc in session 1, which restarts (the control of every refusal).
async fn holding() -> Env {
    let env = Env::new().await;
    env.fill(1, MON, true, "ABC", "cnc", 10, "100", "10").await;
    drop(
        env.start_ok("control: a good ledger with an open position")
            .await,
    );
    env
}

/// The AC-3 worked case: buy 10 at 100 and 10 at 80 (charge 10 each), sell 10 at 90 (charge 6).
async fn partly_sold() -> Env {
    let env = Env::new().await;
    env.fill(1, MON, true, "ABC", "cnc", 10, "100", "10").await;
    env.fill(1, MON, true, "ABC", "cnc", 10, "80", "10").await;
    env.fill(1, MON, false, "ABC", "cnc", 10, "90", "6").await;
    env
}

#[tokio::test]
async fn restart_with_flat_session_restores_empty_book_ac11() {
    let env = Env::new().await;
    let opening = env.cash().await;
    let rt = env.start_ok("opening line only").await;
    assert!(!rt.paper.has_open_positions());
    assert_eq!(rt.paper.working_count(), 0);
    assert_eq!(
        env.desk(&rt)
            .await
            .order(Side::Sell, "ABC", Product::Cnc, 1, "90")
            .await,
        Err(NO_POSITION)
    );
    drop(rt);

    env.fill(1, MON, true, "ABC", "cnc", 10, "100", "10").await;
    env.fill(1, MON, false, "ABC", "cnc", 10, "100", "10").await;
    let before = env.rows().await;
    let rt = env.start_ok("closed round trip").await;
    assert!(!rt.paper.has_open_positions());
    assert_eq!(rt.paper.position("ABC", Product::Cnc), 0);
    assert_eq!(env.cash().await, opening - d("20"));
    assert_eq!(
        env.rows().await.0,
        before.0,
        "restore writes no ledger line"
    );
}

#[tokio::test]
async fn partial_sale_restart_keeps_all_pool_fields_ac25_ac11_ac3() {
    let env = partly_sold().await;
    let before = env.rows().await;
    let rt = env.start_ok("partial sale").await;
    assert!(rt.paper.has_open_positions());
    assert_eq!(rt.paper.position("ABC", Product::Cnc), 10);
    assert_eq!(rt.paper.position("ABC", Product::Mis), 0);
    assert_eq!(rt.paper.working_count(), 0, "a CNC lot queues no order");
    assert_eq!(
        env.rows().await.0,
        before.0,
        "restore writes no ledger line"
    );
    assert_eq!(env.pool("ABC", "cnc").await, (10, d("900"), d("10")));
    let cash = env.cash().await;
    // Opening 2,50,000 - 1,000 - 10 - 800 - 10 + 900 - 6.
    assert_eq!(cash, d("249074"));

    // The restored position sells, in full.
    let mut desk = env.desk(&rt).await;
    desk.order(Side::Sell, "ABC", Product::Cnc, 10, "90")
        .await
        .expect("the restored position can be sold");
    let out = env.tick(&rt.paper, "ABC", "91", 1_000_000).await;
    assert!(out.rejected.is_empty(), "{:?}", out.rejected);
    assert_eq!(out.fills.len(), 1, "{:?}", out.fills);
    assert_eq!((out.fills[0].qty, out.fills[0].price), (10, d("90")));
    assert_eq!(rt.paper.position("ABC", Product::Cnc), 0);
    assert_eq!(
        env.pool("ABC", "cnc").await,
        (0, Decimal::ZERO, Decimal::ZERO)
    );
    let rows = env.rows().await.0;
    assert_eq!(
        rows.len(),
        before.0.len() + 2,
        "one charge and one sell line"
    );
    let charge: Decimal = rows[rows.len() - 2]
        .split('|')
        .nth(3)
        .unwrap()
        .parse()
        .unwrap();
    assert!(charge < Decimal::ZERO, "{rows:?}");
    assert_eq!(env.cash().await, cash + d("900") + charge);
    drop((desk, rt));

    let rt = env.start_ok("after the full exit").await;
    assert!(!rt.paper.has_open_positions());
}

/// A restored lot counts for inventory: never more can be sold than the ledger holds, working
/// sells included.
#[tokio::test]
async fn restored_position_counts_for_inventory_ac25() {
    let env = partly_sold().await;
    let rt = env.start_ok("partial sale").await;
    let mut desk = env.desk(&rt).await;
    let before = env.rows().await.0;
    assert_eq!(
        desk.order(Side::Sell, "ABC", Product::Cnc, 11, "90").await,
        Err(NO_POSITION)
    );
    assert_eq!(
        desk.order(Side::Sell, "ABC", Product::Cnc, 6, "90").await,
        Ok(())
    );
    assert_eq!(
        desk.order(Side::Sell, "ABC", Product::Cnc, 5, "90").await,
        Err(NO_POSITION),
        "6 of the 10 are already being sold"
    );
    assert_eq!(
        desk.order(Side::Sell, "ABC", Product::Cnc, 4, "90").await,
        Ok(())
    );
    assert_eq!(env.rows().await.0, before, "accepting books nothing");
}

#[tokio::test]
async fn restore_keeps_symbol_and_product_apart_ac25_ac11() {
    let env = Env::new().await;
    env.fill(1, TUE, true, "ABC", "cnc", 10, "100", "10").await;
    env.fill(1, TUE, true, "ABC", "mis", 5, "50", "2").await;
    env.fill(1, TUE, true, "XYZ", "cnc", 3, "20", "1").await;
    env.fill(1, TUE, true, "XYZ", "mis", 2, "20", "1").await;
    env.fill(1, TUE, false, "XYZ", "mis", 2, "20", "1").await;
    let rt = env.start_ok("three open pools and one sold out").await;
    assert_eq!(rt.paper.position("ABC", Product::Cnc), 10);
    assert_eq!(rt.paper.position("ABC", Product::Mis), 5);
    assert_eq!(rt.paper.position("XYZ", Product::Cnc), 3);
    assert_eq!(rt.paper.position("XYZ", Product::Mis), 0);
    assert_eq!(env.pool("ABC", "cnc").await, (10, d("1000"), d("10")));
    assert_eq!(env.pool("ABC", "mis").await, (5, d("250"), d("2")));
    assert_eq!(env.pool("XYZ", "cnc").await, (3, d("60"), d("1")));
    let mut desk = env.desk(&rt).await;
    assert_eq!(
        desk.order(Side::Sell, "ABC", Product::Mis, 6, "50").await,
        Err(NO_POSITION),
        "an MIS sell never uses CNC shares"
    );
}

/// An MIS lot from an earlier IST day is overdue from the moment of the restart: it alarms before
/// any tick, a tick that cannot fill leaves the alarm up, and the first usable tick sells it.
#[tokio::test]
async fn stale_mis_restored_is_due_and_alarms_ac25() {
    let env = Env::new().await;
    env.fill(1, MON, true, "ABC", "mis", 5, "100", "10").await;
    env.fill(1, MON, true, "XYZ", "cnc", 3, "20", "1").await;
    // A second restart before any tick must not lose the duty.
    drop(env.start_ok("first restart").await);
    let rt = env.start_ok("second restart").await;
    assert_eq!(rt.paper.position("ABC", Product::Mis), 5);
    let (driver, alarms) = env.driver(&rt);
    let up = || alarms.snapshot().iter().any(|a| a.code == ALARM_SQUARE_OFF);

    driver.on_timer().await;
    assert!(up(), "alarm before the first tick");
    driver.on_timer().await;
    assert!(up(), "and still on the next pass");
    assert_eq!(
        rt.paper.working_count(),
        1,
        "the first clock call, before 13:30, queues the square-off once"
    );

    // A stale tick cannot fill.
    let mut old = env.next_tick("ABC", "100", 1_000_000);
    env.clock.advance(Duration::minutes(5));
    old.at = env.clock.now_ist() - Duration::minutes(4);
    driver.on_tick(&old).await;
    driver.on_timer().await;
    assert_eq!(rt.paper.position("ABC", Product::Mis), 5);
    assert!(up(), "a tick with no usable price keeps the alarm");

    let before = env.rows().await.0.len();
    // At most 10% of 20 shares: 1 or 2 of the 5 are sold and the rest is still overdue.
    driver.on_tick(&env.next_tick("ABC", "99", 20)).await;
    driver.on_timer().await;
    let left = rt.paper.position("ABC", Product::Mis);
    assert!(
        (3..=4).contains(&left),
        "due at the first usable tick, hours before the 13:30 square-off: {left} left"
    );
    assert!(up(), "a part fill keeps the alarm");
    driver.on_tick(&env.next_tick("ABC", "99", 1_000_000)).await;
    assert_eq!(rt.paper.position("ABC", Product::Mis), 0);
    assert_eq!(env.pool("ABC", "mis").await.0, 0);
    assert_eq!(env.rows().await.0.len(), before + 4);
    driver.on_timer().await;
    assert!(!up(), "flat: the alarm clears");
    assert_eq!(
        rt.paper.position("XYZ", Product::Cnc),
        3,
        "CNC is left alone"
    );
    assert_eq!(rt.paper.working_count(), 0);
}

/// Control: an MIS lot bought today is not due before the square-off time, then it is.
#[tokio::test]
async fn restored_mis_of_today_waits_for_square_off_time_ac25() {
    let mut env = Env::new().await;
    env.fill(1, TUE, true, "ABC", "mis", 5, "100", "10").await;
    env.set_time(TUE, 11, 0);
    let rt = env.start_ok("today's MIS").await;
    let (driver, alarms) = env.driver(&rt);
    driver.on_timer().await;
    driver.on_tick(&env.next_tick("ABC", "99", 1_000_000)).await;
    assert_eq!(rt.paper.position("ABC", Product::Mis), 5);
    assert_eq!(rt.paper.working_count(), 0);
    assert_eq!(alarms.snapshot(), vec![]);

    env.clock.advance(Duration::minutes(151)); // past 13:30
    driver.on_timer().await;
    driver.on_tick(&env.next_tick("ABC", "99", 1_000_000)).await;
    assert_eq!(rt.paper.position("ABC", Product::Mis), 0);
}

/// Restarted after the square-off time on the day of the buy: queued once.
#[tokio::test]
async fn restored_mis_after_square_off_time_is_queued_once_ac25() {
    let mut env = Env::new().await;
    env.fill(1, TUE, true, "ABC", "mis", 5, "100", "10").await;
    env.set_time(TUE, 13, 35);
    let rt = env.start_ok("after 13:30").await;
    let (driver, _alarms) = env.driver(&rt);
    driver.on_timer().await;
    driver.on_timer().await;
    assert_eq!(rt.paper.working_count(), 1);
}

/// A held symbol that is no longer in the instrument master is never dropped quietly: either the
/// start is refused, or the lot is kept and an alarm is up.
#[tokio::test]
async fn restored_symbol_without_spec_is_never_silent_ac25_ac24() {
    let env = Env::new().await;
    env.fill(1, MON, true, "GONE", "mis", 5, "100", "10").await;
    let before = env.rows().await;
    match env.boot().await {
        Err(_) => assert_eq!(env.rows().await, before),
        Ok(rt) => {
            assert_eq!(rt.paper.position("GONE", Product::Mis), 5);
            let (driver, alarms) = env.driver(&rt);
            for _ in 0..2 {
                driver.on_timer().await;
                assert!(
                    alarms.snapshot().iter().any(|a| a.code == ALARM_SQUARE_OFF),
                    "{:?}",
                    alarms.snapshot()
                );
            }
        }
    }
}

/// The old refuse-if-any-trade check is replaced by restore, not kept beside it.
#[test]
fn restore_replaces_the_open_lot_refusal_ac11() {
    assert!(!include_str!("../src/runtime.rs").contains("ensure_no_open_lots"));
}

/// The replay found `want` on some line.
fn line_fault(e: &RestoreError, want: LineFault) -> bool {
    matches!(
        e,
        RestoreError::Ledger(PnlError::Replay(ReplayError { fault, .. })) if *fault == want
    )
}

/// Every case starts from a database with an open position that restarts; the one bad thing
/// added is the only reason to refuse, so the server never runs with an empty book instead.
#[tokio::test]
async fn startup_refuses_unreplayable_ledger_ac24_sell_above_held() {
    let env = holding().await;
    env.fill(1, MON, false, "ABC", "cnc", 11, "100", "1").await;
    env.assert_refused("sell above held", |e| {
        line_fault(e, LineFault::Pool(PoolError::SellAboveHeld))
    })
    .await;
}

/// P12: a trade line stored before the fill fields existed.
#[tokio::test]
async fn startup_refuses_unreplayable_ledger_ac24_trade_without_fill_fields() {
    let env = holding().await;
    env.forge_line(1, "charge", "-1", MON).await;
    env.forge_line(1, "buy", "-100", MON).await;
    env.assert_refused("no fill fields", |e| {
        line_fault(e, LineFault::MissingSymbol)
    })
    .await;
}

#[tokio::test]
async fn startup_refuses_unreplayable_ledger_ac24_bad_lines() {
    for (case, kind, amount, day, fault) in [
        (
            "charge with a credit",
            "charge",
            "5",
            MON,
            LineFault::WrongSign,
        ),
        (
            "charge with no trade",
            "charge",
            "-5",
            MON,
            LineFault::OrphanCharge,
        ),
        (
            "dated tomorrow",
            "charge",
            "-5",
            (12, 2),
            LineFault::FutureDate,
        ),
    ] {
        let env = holding().await;
        env.forge_line(1, kind, amount, day).await;
        env.assert_refused(case, |e| line_fault(e, fault)).await;
    }
}

/// Rows the store itself cannot read, or that name a product that does not exist.
#[tokio::test]
async fn startup_refuses_unreplayable_ledger_ac24_unreadable_rows() {
    let insert = |kind: &str, amount: &str, fill: &str| {
        format!(
            "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist, symbol, qty, product) \
             VALUES (1, '{kind}', '{amount}', '900001', '{}', {fill})",
            stamp(MON)
        )
    };
    let none = "NULL, NULL, NULL";
    for (case, sql, rules) in [
        (
            "unknown kind",
            insert("gift", "5", none),
            ["unknown line kind", "stored data is corrupt"],
        ),
        (
            "amount with an exponent",
            insert("charge", "-1e2", none),
            ["stored data is corrupt", "stored data is corrupt"],
        ),
        (
            "product in capitals",
            insert("buy", "-100", "'ABC', 1, 'CNC'"),
            ["unknown product", "stored data is corrupt"],
        ),
    ] {
        let env = holding().await;
        if case == "product in capitals" {
            env.forge_line(1, "charge", "-1", MON).await;
        }
        env.forge_unchecked(&sql).await;
        let before = env.rows().await;
        match env.boot().await {
            Err(e) => {
                let why = e.to_string();
                assert!(rules.iter().any(|r| why.contains(r)), "{case}: {why}");
            }
            Ok(_) => panic!("{case}: startup was not refused"),
        }
        assert_eq!(env.rows().await, before, "{case}: a refused start wrote");
    }
}

/// A refusal names the rule and the line number, never the stored text.
#[tokio::test]
async fn startup_refusal_echoes_no_row_text_ac24() {
    let evil = "'ZZSENTINEL' || char(27) || char(10)";
    let at = format!("'{}'", stamp(MON));
    for (case, kind, ref_id, ts, symbol) in [
        ("symbol", "'buy'", "'900001'", at.as_str(), evil),
        ("kind", evil, "'900001'", at.as_str(), "'ABC'"),
        ("timestamp", "'buy'", "'900001'", evil, "'ABC'"),
        ("ref_id", "'buy'", evil, at.as_str(), "'ABC'"),
    ] {
        let env = holding().await;
        env.forge_line(1, "charge", "-1", MON).await;
        env.forge_unchecked(&format!(
            "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist, symbol, qty, product) \
             VALUES (1, {kind}, '-100', {ref_id}, {ts}, {symbol}, 1, 'cnc')"
        ))
        .await;
        match env.boot().await {
            Err(e) => {
                let shown = format!("{e} {e:?}");
                assert!(!shown.contains("ZZSENTINEL"), "{case}: {shown}");
            }
            Ok(_) => panic!("{case}: startup was not refused"),
        }
    }
}

/// P17: the read has a memory guard far above any session a legitimate exit can reach.
#[tokio::test]
async fn startup_refuses_unreplayable_ledger_ac24_over_the_read_bound() {
    let env = holding().await;
    // Sessions hold an opening and pairs, so their line count is odd and the bound is even.
    env.fill_to(1, i64::try_from(RESTORE_READ_BOUND).unwrap() + 1)
        .await;
    env.assert_refused("one line over the bound", is_read_bound)
        .await;
}

fn is_read_bound(e: &RestoreError) -> bool {
    matches!(e, RestoreError::ReadBound { .. }) && e.to_string().contains("read bound")
}

/// Up to the bound every line is read; past it the start is refused, never a partial book.
#[tokio::test]
async fn restore_read_bound_never_truncates_ac50_ac24() {
    let bound = i64::try_from(RESTORE_READ_BOUND).unwrap();
    let env = holding().await;
    env.fill_to(1, bound - 3).await;
    // The last pair changes ABC, so a dropped tail would show.
    env.fill(1, TUE, true, "ABC", "cnc", 5, "100", "1").await;
    assert_eq!(env.lines_in(1).await, bound - 1);
    let rt = env.start_ok("one line under the bound").await;
    assert_eq!(rt.paper.position("ABC", Product::Cnc), 15);
    drop(rt);

    // Exactly the bound: the last line, a lone charge, is read and judged by the replay.
    env.forge_line(1, "charge", "-1", TUE).await;
    assert_eq!(env.lines_in(1).await, bound);
    env.assert_refused("exactly the bound", |e| {
        line_fault(e, LineFault::OrphanCharge)
    })
    .await;

    env.forge_line(1, "charge", "-1", TUE).await;
    env.assert_refused("bound + 1", is_read_bound).await;
}

/// The bound stays above what legitimate exits can write: the exit cap plus two lines for each of
/// 4,500 pools (the working-order term is the compile-time assertion beside the consts).
#[test]
fn read_bound_const_asserted_above_legit_maximum_ac50() {
    const { assert!(SESSION_BUY_CAP < SESSION_EXIT_CAP) };
    const { assert!(RESTORE_READ_BOUND >= SESSION_EXIT_CAP + 2 * 4_500) };
    let source = include_str!("../../paper/src/line_cap.rs");
    assert!(
        source.contains("const _: () = "),
        "no compile-time assertion"
    );
}

/// No 10,000 limit on the restore read: 10,000 + 2 x 4,500 pools is still legitimate.
#[tokio::test]
async fn restore_reads_a_session_past_the_line_cap_ac24() {
    let env = holding().await;
    env.fill_to(1, 19_001).await;
    let rt = env.start_ok("19,001 lines").await;
    assert_eq!(rt.paper.position("ABC", Product::Cnc), 10);
    assert_eq!(
        rt.paper.position("XYZ", Product::Cnc),
        1,
        "the last filler buy is the end of the list: nothing was cut off"
    );
}

/// The restore reads every session, and their total may pass 10,000 lines.
#[tokio::test]
async fn restore_reads_many_sessions_past_ten_thousand_lines_ac24() {
    let env = Env::new().await;
    env.fill_to(1, 6_001).await;
    env.forge_line(2, "opening", "100000", TUE).await;
    env.open_session_event(2).await;
    env.fill(2, TUE, true, "ABC", "cnc", 10, "100", "10").await;
    env.filler(2, 3_000).await;
    let rt = env.start_ok("6,001 + 6,003 lines").await;
    assert_eq!(rt.paper.position("ABC", Product::Cnc), 10);
}

#[tokio::test]
async fn restore_runs_session_checks_ac24_second_opening() {
    let env = holding().await;
    env.forge_line(1, "opening", "1", MON).await;
    env.assert_refused("second opening", |e| {
        matches!(e, RestoreError::Ledger(PnlError::SecondOpening { .. }))
    })
    .await;
}

#[tokio::test]
async fn restore_runs_session_checks_ac24_misplaced_opening() {
    let env = holding().await;
    // Close session 1's lot, so the only thing wrong is session 2's order of lines.
    env.fill(1, MON, false, "ABC", "cnc", 10, "100", "1").await;
    env.open_session_event(2).await;
    env.fill_forged_pair(2).await;
    env.forge_line(2, "opening", "100000", TUE).await;
    env.assert_refused("opening not first", |e| {
        matches!(e, RestoreError::Ledger(PnlError::NoOpening { .. }))
    })
    .await;
}

#[tokio::test]
async fn restore_runs_session_checks_ac24_backdated_line() {
    let env = holding().await;
    // The last line is dated Monday; this pair is dated the Friday before it.
    env.fill(1, FRI, true, "ABC", "cnc", 1, "100", "1").await;
    env.assert_refused("backdated", |e| {
        matches!(e, RestoreError::Ledger(PnlError::DateOrder { .. }))
    })
    .await;
}

#[tokio::test]
async fn restore_runs_session_checks_ac24_open_pool_in_old_session() {
    let env = holding().await;
    env.forge_line(2, "opening", "100000", TUE).await;
    env.open_session_event(2).await;
    env.assert_refused("lot left in session 1", |e| {
        let first = PaperSessionId::new(1).unwrap();
        matches!(e, RestoreError::Ledger(PnlError::OpenOutsideActive(s)) if *s == first)
    })
    .await;
}

/// The checks cover every session, not only the active one.
#[tokio::test]
async fn restore_runs_session_checks_ac24_bad_line_in_old_session() {
    let env = holding().await;
    env.fill(1, MON, false, "ABC", "cnc", 10, "100", "1").await;
    env.forge_line(2, "opening", "100000", TUE).await;
    env.open_session_event(2).await;
    drop(env.start_ok("control: flat old session").await);
    env.forge_line(1, "opening", "1", MON).await;
    env.assert_refused("old session", |e| {
        matches!(e, RestoreError::Ledger(PnlError::SecondOpening { .. }))
    })
    .await;
}

impl Env {
    /// A charge and buy pair written before its session has an opening line.
    async fn fill_forged_pair(&self, session: u32) {
        self.forge_line(session, "charge", "-1", TUE).await;
        sqlx::query(
            "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist, symbol, qty, product) \
             VALUES (?, 'buy', '-100', '900001', ?, 'ABC', 1, 'cnc')",
        )
        .bind(session)
        .bind(restore_common::stamp(TUE))
        .execute(&self.raw().await)
        .await
        .unwrap();
    }
}
