//! F10 slice 10 / 3a acceptance (AC-11, AC-24, AC-25, the P17 read bound): a restart rebuilds the
//! paper position book from the active session's ledger, or does not start at all.
//! AC-50 names: `StartError::Restore(RestoreError::{Ledger, ReadBound})` and `paper::line_cap`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod restore_common;

use std::path::Path;
use std::sync::Arc;

use bazaar_core::clock::Clock;
use bazaar_core::ports::{RepoError, SourceError};
use bazaar_execution::breaker::PnlSource;
use bazaar_execution::executor::ExecError;
use bazaar_execution::types::Product;
use bazaar_paper::cost_pool::replay::{LineFault, ReplayError};
use bazaar_paper::cost_pool::{PaperSessionId, PoolError};
use bazaar_paper::line_cap::{
    MAX_WORKING_ORDERS, RESTORE_READ_BOUND, SESSION_BUY_CAP, SESSION_EXIT_CAP,
};
use bazaar_paper::pnl::PnlError;
use bazaar_paper::restore::RestoreError;
use bazaar_risk::types::Side;
use bazaar_server::runtime::{ALARM_SQUARE_OFF, LedgerPnl, Runtime, StartError};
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
    let cash = env.cash().await;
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
    let rows = env.rows().await.0;
    assert_eq!(rows.len(), before + 4);
    // Two part fills, each a charge and a sell: cash moves by exactly those four lines.
    let (mut sold, mut proceeds, mut charges) = (0, Decimal::ZERO, Decimal::ZERO);
    for row in &rows[before..] {
        let f: Vec<&str> = row.split('|').collect();
        let amount = d(f[3]);
        match f[2] {
            "sell" => {
                assert_eq!((f[6], f[8]), ("ABC", "mis"), "{row}");
                let qty: u32 = f[7].parse().unwrap();
                let price = amount / Decimal::from(qty);
                // The tick was 99; the configured slippage is a few basis points.
                assert!(price >= d("98.8") && price <= d("99"), "{row}");
                sold += qty;
                proceeds += amount;
            }
            "charge" => {
                assert!(amount < Decimal::ZERO, "{row}");
                charges += amount;
            }
            other => panic!("unexpected {other} line: {row}"),
        }
    }
    assert_eq!(sold, 5);
    assert_eq!(env.cash().await, cash + proceeds + charges);
    assert_eq!(
        env.pool("ABC", "mis").await,
        (0, Decimal::ZERO, Decimal::ZERO)
    );
    assert_eq!(env.pool("XYZ", "cnc").await, (3, d("60"), d("1")));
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

/// AC-57: with an MIS lot from yesterday and one from today both restored, only yesterday's is due
/// before the square-off time. The alarm is for it alone and clears when it is flat, while today's
/// lot waits for the square-off time. Run both ways round so neither symbol order can pass by luck.
#[tokio::test]
async fn stale_and_todays_mis_restored_only_stale_is_due_ac25() {
    for (stale, todays) in [("ABC", "XYZ"), ("XYZ", "ABC")] {
        let mut env = Env::new().await;
        env.fill(1, MON, true, stale, "mis", 5, "100", "10").await;
        env.fill(1, TUE, true, todays, "mis", 3, "20", "1").await;
        env.set_time(TUE, 11, 0);
        let rt = env.start_ok(stale).await;
        let held = |symbol| rt.paper.position(symbol, Product::Mis);
        assert_eq!((held(stale), held(todays)), (5, 3));
        let (driver, alarms) = env.driver(&rt);
        let up = || alarms.snapshot().iter().any(|a| a.code == ALARM_SQUARE_OFF);

        driver.on_timer().await;
        assert!(up(), "{stale}: yesterday's lot alarms before any tick");
        assert_eq!(rt.paper.working_count(), 1, "{stale}: one square-off only");

        // A good price for today's symbol sells nothing and does not settle the other's alarm.
        let before = env.rows().await.0;
        driver
            .on_tick(&env.next_tick(todays, "20", 1_000_000))
            .await;
        driver.on_timer().await;
        assert_eq!((held(stale), held(todays)), (5, 3), "{stale}");
        assert_eq!(env.rows().await.0, before, "{stale}");
        assert!(up(), "{stale}: still open");
        assert_eq!(rt.paper.working_count(), 1, "{stale}");

        let cash = env.cash().await;
        driver.on_tick(&env.next_tick(stale, "99", 1_000_000)).await;
        assert_eq!((held(stale), held(todays)), (0, 3), "{stale}");
        let rows = env.rows().await.0;
        assert_eq!(rows.len(), before.len() + 2, "{stale}: a charge and a sell");
        let mut moved = Decimal::ZERO;
        for row in &rows[before.len()..] {
            let f: Vec<&str> = row.split('|').collect();
            if f[2] == "sell" {
                assert_eq!((f[6], f[7], f[8]), (stale, "5", "mis"), "{row}");
            }
            moved += d(f[3]);
        }
        assert_eq!(env.cash().await, cash + moved, "{stale}");
        assert_eq!(
            env.pool(stale, "mis").await,
            (0, Decimal::ZERO, Decimal::ZERO)
        );
        assert_eq!(env.pool(todays, "mis").await, (3, d("60"), d("1")));

        for pass in 1..=2 {
            driver.on_timer().await;
            assert!(!up(), "{stale}, pass {pass}: today's lot has no alarm");
            assert_eq!(rt.paper.working_count(), 0, "{stale}, pass {pass}");
        }
        driver
            .on_tick(&env.next_tick(todays, "20", 1_000_000))
            .await;
        assert_eq!(held(todays), 3, "{stale}: not due yet");

        env.clock.advance(Duration::minutes(151)); // past 13:30
        driver.on_timer().await;
        driver
            .on_tick(&env.next_tick(todays, "20", 1_000_000))
            .await;
        assert_eq!(held(todays), 0, "{stale}: squared off at the usual time");
    }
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

/// A held symbol that is no longer in the instrument master is never dropped quietly: the server
/// starts, the lot is kept and the square-off alarm is up on every pass.
#[tokio::test]
async fn restored_symbol_without_spec_is_never_silent_ac25_ac24() {
    let env = Env::new().await;
    env.fill(1, MON, true, "GONE", "mis", 5, "100", "10").await;
    let before = env.rows().await.0;
    let rt = env.start_ok("held symbol with no spec").await;
    assert_eq!(rt.paper.position("GONE", Product::Mis), 5);
    assert!(rt.paper.has_open_positions());
    assert_eq!(env.rows().await.0, before, "restore writes no ledger line");
    let (driver, alarms) = env.driver(&rt);
    for pass in 1..=3 {
        driver.on_timer().await;
        assert!(
            alarms.snapshot().iter().any(|a| a.code == ALARM_SQUARE_OFF),
            "pass {pass}: {:?}",
            alarms.snapshot()
        );
        assert_eq!(rt.paper.position("GONE", Product::Mis), 5, "pass {pass}");
    }
}

/// The breaker's P&L source over the restarted runtime, wired as production wires it.
fn breaker_pnl(env: &Env, rt: &Runtime) -> LedgerPnl {
    let paper = rt.paper.clone();
    LedgerPnl::new(
        rt.store.clone(),
        Arc::new(move || paper.has_open_positions()),
        env.clock.clone(),
    )
}

/// A restored lot has no mark price, so the day P&L is unknown, never a cash-only figure that
/// would hide a loss on the lot from the daily limit.
#[tokio::test]
async fn restored_open_position_keeps_breaker_fail_closed_ac11_ac25() {
    for product in ["mis", "cnc"] {
        let env = Env::new().await;
        env.fill(1, TUE, true, "ABC", product, 10, "100", "10")
            .await;
        let rt = env.start_ok(product).await;
        assert!(rt.paper.has_open_positions(), "{product}");
        assert!(
            matches!(
                breaker_pnl(&env, &rt).day_pnl().await,
                Err(SourceError::Unavailable)
            ),
            "{product}: the breaker got a figure while a restored lot is open"
        );
    }

    // Control: the same wiring over a flat restart gives today's figure.
    let env = Env::new().await;
    env.fill(1, TUE, true, "ABC", "cnc", 10, "100", "10").await;
    env.fill(1, TUE, false, "ABC", "cnc", 10, "90", "6").await;
    let rt = env.start_ok("flat").await;
    assert!(!rt.paper.has_open_positions());
    let day = breaker_pnl(&env, &rt)
        .day_pnl()
        .await
        .expect("a flat book has a day P&L");
    // -1,000 - 10 + 900 - 6, all booked today.
    assert_eq!(day.pnl, d("-116"));
}

/// Source text before its inline test module.
fn production(source: &str) -> &str {
    source.split("mod tests {").next().unwrap()
}

/// `(file, count)` of every non-test call of `name` under `crates/*/src`.
fn calls_of(name: &str) -> Vec<(String, usize)> {
    fn walk(dir: &Path, name: &str, out: &mut Vec<(String, usize)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let file = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                if file != "tests" {
                    walk(&path, name, out);
                }
            } else if path.extension().is_some_and(|e| e == "rs") && file != "tests.rs" {
                let source = std::fs::read_to_string(&path).unwrap();
                let code: String = production(&source)
                    .lines()
                    .filter(|l| !l.trim_start().starts_with("//"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let count = code.matches(&format!("{name}(")).count()
                    - code.matches(&format!("fn {name}(")).count();
                if count > 0 {
                    out.push((path.to_string_lossy().into_owned(), count));
                }
            }
        }
    }
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut out = Vec::new();
    for entry in std::fs::read_dir(crates).unwrap() {
        let src = entry.unwrap().path().join("src");
        if src.is_dir() {
            walk(&src, name, &mut out);
        }
    }
    out
}

/// Only startup can put positions into the book: one non-test caller, inside `build()`, which
/// runs before `reload()` and `spawn()`, with no flag that skips it. That a second seeding never
/// doubles a quantity is the developer's unit test in `paper/executor.rs`.
#[test]
fn restore_seed_is_startup_only_and_not_additive_ac11_ac24() {
    let calls = calls_of("seed_positions");
    assert!(
        matches!(&calls[..], [(file, 1)] if file.ends_with("server/src/runtime.rs")),
        "{calls:?}"
    );
    let runtime = production(include_str!("../src/runtime.rs"));
    let build = &runtime[runtime.find("async fn build<").expect("build()")..];
    // Its body only: the `#[cfg(test)]` on the test module below it is not a skip flag.
    let build = &build[..build.find("\n}\n").expect("end of build()")];
    assert!(
        build.contains("seed_positions("),
        "the seed call is not in build()"
    );
    for skip in ["#[cfg", "cfg!(", "env::var"] {
        assert!(!build.contains(skip), "{skip} in build()");
    }
    let open = &runtime[runtime.find("async fn open_with<").expect("open_with()")..];
    let at = |what: &str| open.find(what).unwrap_or_else(|| panic!("no {what}"));
    assert!(at("build(") < at(".reload()"));
    assert!(at(".reload()") < at(".spawn()"));
    assert!(
        include_str!("../../paper/src/executor.rs")
            .contains("fn restore_seed_is_startup_only_and_not_additive"),
        "the non-additive unit test is missing"
    );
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

/// AC-50 (developer, pre-PR major): a row only the all-sessions read sees (in a session that is
/// not the active one) that the store cannot decode is `StartError::Store(Corrupt)`, never a
/// restore refusal; rows untouched.
#[tokio::test]
async fn startup_refuses_undecodable_row_outside_active_session_as_store_error_ac50() {
    let env = Env::new().await;
    env.forge_line(1, "charge", "-1e2", MON).await;
    env.forge_line(2, "opening", "100000", TUE).await;
    env.open_session_event(2).await;
    let before = env.rows().await;
    let Err(e) = env.boot().await else {
        panic!("startup was not refused")
    };
    assert!(matches!(e, StartError::Store(RepoError::Corrupt)), "{e:?}");
    assert_eq!(env.rows().await, before, "a refused start wrote");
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

/// Every `const _: () = ...;` item of `source`, each up to its closing semicolon.
fn const_assertions(source: &str) -> Vec<&str> {
    source
        .match_indices("const _: () = ")
        .map(|(start, _)| {
            let mut depth = 0_i32;
            let end = source[start..]
                .find(|c: char| {
                    match c {
                        '(' | '{' | '[' => depth += 1,
                        ')' | '}' | ']' => depth -= 1,
                        _ => {}
                    }
                    c == ';' && depth == 0
                })
                .expect("unterminated const item");
            &source[start..start + end]
        })
        .collect()
}

/// The bound stays above what legitimate exits can write: the exit cap, two lines for each of
/// 4,500 pools and two for each working order, tied together at compile time by name. The
/// executor starts enforcing `MAX_WORKING_ORDERS` in slice 3b.
#[test]
fn read_bound_const_asserted_above_legit_maximum_ac50() {
    const { assert!(SESSION_BUY_CAP < SESSION_EXIT_CAP) };
    const { assert!(MAX_WORKING_ORDERS == 1_000) };
    const { assert!(RESTORE_READ_BOUND >= SESSION_EXIT_CAP + 2 * 4_500 + 2 * MAX_WORKING_ORDERS) };
    let items = const_assertions(include_str!("../../paper/src/line_cap.rs"));
    let names = [
        "RESTORE_READ_BOUND",
        "SESSION_EXIT_CAP",
        "MAX_WORKING_ORDERS",
    ];
    assert!(
        items
            .iter()
            .any(|item| names.iter().all(|name| item.contains(name))),
        "no compile-time assertion naming all three consts: {items:?}"
    );
    for (file, source) in [
        ("runtime.rs", include_str!("../src/runtime.rs")),
        ("restore.rs", include_str!("../../paper/src/restore.rs")),
    ] {
        let code = production(source);
        assert!(
            !code.contains("30_000") && !code.contains("30000"),
            "{file} repeats the read bound as a number"
        );
    }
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

const EXIT_ONLY: ExecError = ExecError::InvalidInput("exit-only held symbol");

/// A new active session 2 funded with `cash`; session 1 stays flat.
async fn second_session(env: &Env, cash: &str) {
    env.forge_line(2, "opening", cash, TUE).await;
    env.open_session_event(2).await;
}

/// AC-62: an open Rs 25,000 CNC position in a symbol on no watchlist survives the restart, can be
/// sold in full through an approved order, and can never be bought.
#[tokio::test]
async fn held_symbol_exit_after_restart() {
    use bazaar_paper::cost_pool::replay::{ReplayLine, replay_pools};

    let env = Env::new().await;
    env.import_master(&["ABC", "XYZ", "HELD"]).await;
    second_session(&env, "100000").await;
    env.fill(2, TUE, true, "HELD", "cnc", 250, "100", "20")
        .await;
    let cash = env.cash().await;
    assert_eq!(cash, d("74980"), "1,00,000 - 25,000 - 20");
    let before = env.rows().await.0;

    let rt = env
        .start_ok("restart holding a symbol on no watchlist")
        .await;
    assert_eq!(rt.paper.position("HELD", Product::Cnc), 250);
    let mut desk = env.desk(&rt).await;
    // Refused as exit-only, never as "unknown instrument".
    assert_eq!(
        desk.order(Side::Buy, "HELD", Product::Cnc, 1, "100").await,
        Err(EXIT_ONLY)
    );
    assert_eq!(rt.paper.working_count(), 0);
    desk.order(Side::Sell, "HELD", Product::Cnc, 250, "110")
        .await
        .expect("a reduce_only sell of everything held is accepted");
    assert_eq!(env.rows().await.0, before, "nothing booked before a tick");
    assert_eq!(rt.paper.position("HELD", Product::Cnc), 250);

    let out = env.tick(&rt.paper, "HELD", "111", 1_000_000).await;
    assert!(out.rejected.is_empty(), "{:?}", out.rejected);
    assert_eq!(out.fills.len(), 1, "{:?}", out.fills);
    assert_eq!((out.fills[0].qty, out.fills[0].price), (250, d("110")));
    assert_eq!(rt.paper.position("HELD", Product::Cnc), 0);
    assert_eq!(rt.paper.working_count(), 0);
    assert!(!rt.paper.has_open_positions());

    let rows = env.rows().await.0;
    assert_eq!(rows.len(), before.len() + 2, "one charge and one sell line");
    let new: Vec<Vec<&str>> = rows[before.len()..]
        .iter()
        .map(|r| r.split('|').collect())
        .collect();
    assert_eq!((new[0][2], new[1][2]), ("charge", "sell"), "{rows:?}");
    assert_eq!((new[1][6], new[1][7], new[1][8]), ("HELD", "250", "cnc"));
    assert_eq!(d(new[1][3]), d("27500"));
    let charge = d(new[0][3]);
    // Delivery sell of Rs 27,500: STT 0.1% alone is Rs 27.50; with DP Rs 15.34 about Rs 44.
    assert!(charge < d("-27.5") && charge > d("-50"), "{charge}");
    assert_eq!(env.cash().await, cash + d("27500") + charge);
    assert_eq!(
        env.pool("HELD", "cnc").await,
        (0, Decimal::ZERO, Decimal::ZERO)
    );

    // Realised: proceeds less the sale charge, less the share cost, less the buy charge.
    let lines = bazaar_core::ports::PaperLedgerRepo::current_epoch(&env.store().await)
        .await
        .unwrap();
    let replayed = replay_pools(
        lines.iter().map(|l| ReplayLine {
            session: l.epoch,
            kind: &l.kind,
            amount: l.amount,
            ref_id: l.ref_id,
            ts_ist_rfc3339: &l.ts_ist_rfc3339,
            symbol: l.fill.as_ref().map(|f| f.symbol.as_str()),
            qty: l.fill.as_ref().map(|f| f.qty),
            product: l.fill.as_ref().map(|f| f.product.as_str()),
        }),
        env.clock.now_ist().date_naive(),
    )
    .expect("stored ledger replays");
    assert_eq!(replayed.sales.len(), 1);
    let sale = &replayed.sales[0].split;
    assert_eq!((sale.cost_out, sale.charge_out), (d("25000"), d("20")));
    assert_eq!(sale.result, d("2480") + charge);

    // Control: only the symbol off the watchlist is exit-only. A buy needs a price first.
    env.tick(&rt.paper, "ABC", "100", 1_000_000).await;
    desk.order(Side::Buy, "ABC", Product::Cnc, 1, "100")
        .await
        .expect("a watchlist symbol can still be bought");
    drop((desk, rt));
    let rt = env.start_ok("after the exit").await;
    assert!(!rt.paper.has_open_positions());
}

/// AC-63: the spec loader is given what the restored book holds: every open symbol of both
/// products gets a spec, a sold-out one does not.
#[tokio::test]
async fn held_symbols_come_from_the_restored_book() {
    let env = Env::new().await;
    env.import_master(&["ABC", "XYZ", "HELDA", "HELDB", "SOLDOUT"])
        .await;
    env.fill(1, MON, true, "HELDA", "cnc", 10, "100", "10")
        .await;
    env.fill(1, MON, true, "ABC", "cnc", 2, "100", "1").await;
    env.fill(1, MON, true, "SOLDOUT", "cnc", 4, "100", "1")
        .await;
    env.fill(1, MON, false, "SOLDOUT", "cnc", 4, "100", "1")
        .await;
    env.fill(1, TUE, true, "HELDB", "mis", 5, "100", "10").await;

    let rt = env.start_ok("two held symbols off the watchlist").await;
    let mut desk = env.desk(&rt).await;
    for (symbol, product, qty) in [("HELDA", Product::Cnc, 10_u32), ("HELDB", Product::Mis, 5)] {
        assert_eq!(
            rt.paper.position(symbol, product),
            i64::from(qty),
            "{symbol}"
        );
        assert_eq!(
            desk.order(Side::Buy, symbol, product, 1, "100").await,
            Err(EXIT_ONLY),
            "{symbol}"
        );
        desk.order(Side::Sell, symbol, product, qty, "100")
            .await
            .unwrap_or_else(|e| panic!("{symbol}: the exit was refused: {e:?}"));
    }
    assert_eq!(
        desk.order(Side::Buy, "SOLDOUT", Product::Cnc, 1, "100")
            .await,
        Err(ExecError::InvalidInput("unknown instrument")),
        "sold out is not held, so it gets no spec"
    );
    for symbol in ["ABC", "XYZ"] {
        env.tick(&rt.paper, symbol, "100", 1_000_000).await;
        desk.order(Side::Buy, symbol, Product::Cnc, 1, "100")
            .await
            .unwrap_or_else(|e| panic!("{symbol}: a watchlist buy was refused: {e:?}"));
    }
}

/// The column-0 functions of a source file as `(name, body)`, comment lines removed.
fn free_fns(source: &str) -> Vec<(String, String)> {
    let code: String = production(source)
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .map(|l| format!("{l}\n"))
        .collect();
    let mut out = Vec::new();
    let mut at = 0;
    for line in code.split_inclusive('\n') {
        let rest = ["pub(crate) ", "pub ", "async "]
            .iter()
            .fold(line, |l, p| l.strip_prefix(p).unwrap_or(l));
        if let Some(sig) = rest.strip_prefix("fn ") {
            let name = sig
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            let body = &code[at..];
            let end = body.find("\n}\n").unwrap_or(body.len());
            // The signature line is dropped, so a function does not count as calling itself.
            out.push((name, body[line.len().min(end)..end].to_owned()));
        }
        at += line.len();
    }
    out
}

/// How many times a run of `name` reads the paper ledger, following calls to other free functions.
fn ledger_reads(fns: &[(String, String)], name: &str, depth: u32) -> usize {
    assert!(depth < 8, "recursion at {name}");
    let (_, body) = fns
        .iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("no fn {name}"));
    let direct =
        body.matches(".ledger_all_sessions(").count() + body.matches("current_epoch(").count();
    let through: usize = fns
        .iter()
        .filter(|(callee, _)| callee != name)
        .map(|(callee, _)| {
            let calls = body
                .match_indices(&format!("{callee}("))
                .filter(|(i, _)| {
                    !body[..*i].ends_with(|c: char| {
                        c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == ':'
                    })
                })
                .count();
            if calls == 0 {
                0
            } else {
                calls * ledger_reads(fns, callee, depth + 1)
            }
        })
        .sum();
    direct + through
}

/// AC-63: one ledger read, one answer. Start-up reads the ledger for positions exactly once, so
/// the held symbols cannot come from a second read that answers differently.
#[test]
fn held_symbols_come_from_the_restored_book_never_a_second_read_ac63() {
    let fns = free_fns(include_str!("../src/runtime.rs"));
    assert_eq!(ledger_reads(&fns, "build", 0), 1, "reads in build()");
    assert_eq!(ledger_reads(&fns, "open_with", 0), 1, "reads in a start");
    let (_, build) = fns.iter().find(|(n, _)| n == "build").unwrap();
    assert_eq!(build.matches("load_held(").count(), 1, "held specs loaded");
}

/// AC-63: an old flat session over the read bound, with a position open in the active session:
/// the start either refuses on the read bound or allows no entry at all.
#[tokio::test]
async fn over_bound_old_session_with_open_position_serves_no_entry() {
    let env = Env::new().await;
    env.import_master(&["ABC", "XYZ", "HELD"]).await;
    let bound = i64::try_from(RESTORE_READ_BOUND).unwrap();
    // An odd count keeps session 1 flat (the opening line and whole pairs).
    env.fill_to(1, bound - 3).await;
    second_session(&env, "100000").await;
    env.fill(2, TUE, true, "HELD", "cnc", 250, "100", "20")
        .await;
    drop(
        env.start_ok("control: the old session under the bound")
            .await,
    );
    env.fill_to(1, bound + 1).await;
    let before = env.rows().await;

    match env.boot().await {
        Err(StartError::Restore(e)) => assert!(is_read_bound(&e), "another rule: {e:?}"),
        Err(e) => panic!("not a read bound refusal: {e:?}"),
        Ok(rt) => {
            let mut desk = env.desk(&rt).await;
            for symbol in ["HELD", "ABC", "XYZ"] {
                assert_eq!(
                    desk.order(Side::Buy, symbol, Product::Cnc, 1, "100").await,
                    Err(EXIT_ONLY),
                    "{symbol}: an entry was served"
                );
            }
            let switch = bazaar_server::state::KillSwitchRead::read(&*rt.kill_switch).await;
            assert!(switch.readable, "the kill switch must stay reachable");
        }
    }
    assert_eq!(env.rows().await.0, before.0, "no ledger line was written");
}
