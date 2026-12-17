//! F10 slice 10 / 4c acceptance (tests first), AC-69 (RISK-384-1): before today's open a held
//! position with no usable mark refuses entries (`Refusal::AwaitingMarks`) without latching;
//! everything else trips and latches as in AC-4/AC-28.
//!
//! Names assumed (from AC-69 and the rig): `bazaar_execution::breaker::Refusal` with variants
//! `AwaitingMarks` and `Tripped { newly: bool }`; `DailyLossBreaker::check(now) -> Option<Refusal>`
//! (`None` clear). 4c update (tech lead 2026-12-17): "no mark" is a typed variant of the same P&L
//! read, so `PnlSource::refusal()` is not used here; fakes implement `day_pnl` only (assumed: the
//! `Err` type of `day_pnl` stays `SourceError`; a plain `Unavailable` is a non-mark refusal). The "pipeline" layer is `SafetyGuard::peek`, the other `GuardedExecutor::place`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod pnl_rig;
mod restore_common;

use std::sync::Arc;

use bazaar_core::clock::Clock;
use bazaar_core::ports::{KillSwitchRepo, SourceError};
use bazaar_execution::breaker::{DailyLossBreaker, DayPnl, PnlSource, Refusal};
use bazaar_execution::executor::ExecError;
use bazaar_execution::guarded::SafetyGuard;
use bazaar_execution::killswitch::KillSwitch;
use bazaar_execution::ratelimit::RateLimiter;
use bazaar_execution::types::{IntentId, OrderIntent, OrderKind, Product};
use bazaar_risk::types::Side;
use bazaar_server::runtime::LedgerPnl;
use bazaar_store::SqliteStore;
use chrono::{Duration, TimeZone};
use chrono_tz::Asia::Kolkata;
use pnl_rig::*;
use restore_common::{Env, TUE};

const AWAITING: Option<Refusal> = Some(Refusal::AwaitingMarks);
const TRIPPED_NOW: Option<Refusal> = Some(Refusal::Tripped { newly: true });
const LATCHED: Option<Refusal> = Some(Refusal::Tripped { newly: false });
const SAT: (u32, u32) = (12, 5);
const SUN: (u32, u32) = (12, 6);

/// Tuesday 1 Dec at h:m:s IST (equity: pre-open 09:40, open 10:00, close 14:00 in the fixture;
/// the currency segment is already open from 09:00, but it is not a cash segment).
fn at(env: &mut Env, day: (u32, u32), h: u32, m: u32, s: u32) {
    env.set_time(day, h, m);
    env.clock.advance(Duration::seconds(i64::from(s)));
}

/// P#1 holds ABC overnight (bought Monday); nothing marks it.
async fn held(day: (u32, u32), h: u32, m: u32, s: u32) -> Env {
    let mut env = Env::new().await;
    env.fill(1, MON, true, "ABC", "cnc", 10, "100", "1").await;
    at(&mut env, day, h, m, s);
    env
}

async fn engaged(audit: &SqliteStore) -> bool {
    KillSwitchRepo::is_engaged(audit).await.unwrap()
}

/// Nothing was written: no trip row, no pending trip row, no kill switch.
async fn assert_nothing_latched(
    b: &DailyLossBreaker<LedgerPnl, SqliteStore>,
    audit: &SqliteStore,
    why: &str,
) {
    assert!(trip_rows(audit).await.is_empty(), "{why}: no trip row");
    assert!(!b.audit_pending(), "{why}: no trip row pending");
    assert!(!engaged(audit).await, "{why}: kill switch not engaged");
}

/// AC-69: held position, no mark, every cash segment still Closed or PreOpen: AwaitingMarks
/// (never clear), repeated checks write nothing and latch nothing.
#[tokio::test]
async fn pre_open_with_no_marks_does_not_latch_the_day() {
    // 06:00 Closed, 09:00 currency open but equity Closed, 09:40 PreOpen, 09:59:59 last instant.
    for (h, m, s) in [(6, 0, 0), (9, 0, 0), (9, 40, 0), (9, 50, 0), (9, 59, 59)] {
        let env = held(TUE, h, m, s).await;
        let (p, _marks) = pnl_with(&env, "250000", max_age()).await;
        assert_eq!(p.day_pnl().await, Err(SourceError::Unavailable));
        let (b, audit) = breaker(&env, p).await;
        for n in 0..3 {
            let now = env.clock.now_ist();
            assert_eq!(b.check(now).await, AWAITING, "{h}:{m}:{s} check {n}");
            assert_nothing_latched(&b, &audit, &format!("{h}:{m}:{s} check {n}")).await;
        }
    }
}

/// AC-69 (all, never): the no-latch path is for "no usable mark" only. A stale mark is also "no
/// usable mark"; a mixed book (one pool marked, one not) is awaiting marks; a flat book is clear.
#[tokio::test]
async fn pre_open_awaiting_covers_stale_and_mixed_books_and_flat_stays_clear() {
    // Stale mark (older than the key) with the position held.
    let mut env = held(TUE, 9, 40, 0).await;
    let (p, marks) = pnl_with(&env, "250000", max_age()).await;
    mark(&env, &marks, "ABC", "100");
    age(&env, i64::from(max_age()) + 2);
    env.clock.advance(Duration::seconds(0));
    let (b, audit) = breaker(&env, p).await;
    assert_eq!(b.check(env.clock.now_ist()).await, AWAITING, "stale mark");
    assert_nothing_latched(&b, &audit, "stale").await;

    // Mixed: ABC marked fresh and flat, XYZ held with no mark: still awaiting, not clear.
    let mut env = held(TUE, 9, 50, 0).await;
    env.fill(1, MON, true, "XYZ", "cnc", 10, "100", "1").await;
    at(&mut env, TUE, 9, 50, 0);
    let (p, marks) = pnl_with(&env, "250000", max_age()).await;
    mark(&env, &marks, "ABC", "100");
    let (b, audit) = breaker(&env, p).await;
    assert_eq!(b.check(env.clock.now_ist()).await, AWAITING, "mixed book");
    assert_nothing_latched(&b, &audit, "mixed").await;

    // Flat book: nothing held, nothing to mark: clear.
    let mut env = Env::new().await;
    at(&mut env, TUE, 9, 50, 0);
    let (p, _marks) = pnl_with(&env, "250000", max_age()).await;
    let (b, audit) = breaker(&env, p).await;
    assert_eq!(b.check(env.clock.now_ist()).await, None, "flat book");
    assert_nothing_latched(&b, &audit, "flat").await;
}

fn intent(id: u128, side: Side, product: Product, reduce_only: bool) -> OrderIntent {
    OrderIntent {
        id: IntentId(id),
        symbol: "ABC".into(),
        side,
        qty: 1,
        kind: OrderKind::Market,
        product,
        reduce_only,
        created_at: Kolkata.with_ymd_and_hms(2026, 12, 1, 9, 50, 0).unwrap(),
    }
}

/// Entries (long and short) and exits (reduce-only delivery sell, intraday square-off).
fn entries() -> Vec<OrderIntent> {
    vec![
        intent(1, Side::Buy, Product::Cnc, false),
        intent(2, Side::Buy, Product::Mis, false),
        intent(3, Side::Sell, Product::Mis, false),
    ]
}
fn exits() -> Vec<OrderIntent> {
    vec![
        intent(4, Side::Sell, Product::Cnc, true),
        intent(5, Side::Sell, Product::Mis, true),
    ]
}

type Guard = SafetyGuard<SqliteStore, LedgerPnl, SqliteStore>;

async fn guard(env: &Env, engage: bool, allow_reduce: bool) -> (Guard, Arc<SqliteStore>) {
    let (p, _marks) = pnl_with(env, "250000", max_age()).await;
    let (b, audit) = breaker(env, p).await;
    let kill = KillSwitch::new(
        env.store().await,
        env.clock.clone(),
        "RELEASE KILL SWITCH".into(),
        allow_reduce,
    )
    .unwrap();
    let g = SafetyGuard::new(kill, b, RateLimiter::new(100, 100, 100).unwrap(), engage);
    (g, audit)
}

/// AC-69: both guard layers, each alone, refuse every entry with `BreakerTripped` (never the
/// kill switch, never let through) and pass every exit; nothing latches.
#[tokio::test]
async fn pre_open_no_mark_refuses_without_latching() {
    for (engage, allow_reduce) in [(false, true), (true, true), (false, false), (true, false)] {
        let case = format!("engage {engage}, allow_reduce {allow_reduce}");

        // Layer 1: the pipeline pre-check (`peek`), alone.
        let env = held(TUE, 9, 50, 0).await;
        let (g, audit) = guard(&env, engage, allow_reduce).await;
        for i in entries() {
            assert_eq!(
                g.peek(&i, env.clock.now_ist()).await,
                Err(ExecError::BreakerTripped),
                "peek entry {}: {case}",
                i.id
            );
        }
        for i in exits() {
            assert_eq!(
                g.peek(&i, env.clock.now_ist()).await,
                Ok(()),
                "peek exit {}: {case}",
                i.id
            );
        }
        assert!(!g.kill().is_engaged().await, "peek: {case}");
        assert!(trip_rows(&audit).await.is_empty(), "peek rows: {case}");
        assert!(!engaged(&audit).await, "peek store: {case}");

        // The `GuardedExecutor::place` layer cannot be driven from here: `ApprovedOrder::new` is
        // pub(crate) by design. It is asserted alone by an in-crate unit test in `guarded.rs`
        // (developer, on the test list): same entries refused, exits passed, nothing latched.
    }
}

/// AC-69: the guard path ends at the open: the same guard, same book, first check at 10:00:00 with
/// no mark trips and latches (trip row; kill switch when the breaker engages it).
#[tokio::test]
async fn pre_open_refusal_then_open_latches_through_the_guard() {
    for engage in [false, true] {
        let mut env = held(TUE, 9, 59, 59).await;
        let (g, audit) = guard(&env, engage, true).await;
        let entry = intent(1, Side::Buy, Product::Cnc, false);
        assert_eq!(
            g.peek(&entry, env.clock.now_ist()).await,
            Err(ExecError::BreakerTripped)
        );
        assert!(trip_rows(&audit).await.is_empty());
        env.clock.advance(Duration::seconds(1)); // 10:00:00
        let want = if engage {
            ExecError::KillSwitch
        } else {
            ExecError::BreakerTripped
        };
        assert_eq!(
            g.peek(&entry, env.clock.now_ist()).await,
            Err(want),
            "engage {engage}"
        );
        assert_eq!(trip_rows(&audit).await.len(), 1, "engage {engage}");
        assert_eq!(engaged(&audit).await, engage, "engage {engage}");
        let _ = &mut env;
    }
}

/// AC-69: unreadable ledger, read over the bound, calendar error: each trips and latches before
/// the open, even with a held, unmarked position; never AwaitingMarks.
#[tokio::test]
async fn pre_open_other_refusal_still_trips() {
    // Unreadable: a row the store cannot decode, with the position held and unmarked.
    let env = held(TUE, 9, 50, 0).await;
    env.forge_unchecked(&format!(
        "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist) \
         VALUES (1, 'charge', 'not-a-number', '900002', '{}')",
        restore_common::stamp(TUE)
    ))
    .await;
    let (p, _m) = pnl_with(&env, "250000", max_age()).await;
    let (b, audit) = breaker(&env, p).await;
    assert_trips_and_latches(&env, &b, &audit, "corrupt row").await;

    // Unreadable: a replay error (a charge with no trade line) on top of the held position.
    let env = held(TUE, 9, 50, 0).await;
    env.forge_line(1, "charge", "-1", TUE).await;
    let (p, _m) = pnl_with(&env, "250000", max_age()).await;
    let (b, audit) = breaker(&env, p).await;
    assert_trips_and_latches(&env, &b, &audit, "replay error").await;

    // Read over the bound.
    let env = held(TUE, 9, 50, 0).await;
    let bound = i64::try_from(bazaar_paper::line_cap::RESTORE_READ_BOUND).unwrap();
    env.fill_to(1, bound + 1).await;
    let (p, _m) = pnl_with(&env, "250000", max_age()).await;
    let (b, audit) = breaker(&env, p).await;
    assert_trips_and_latches(&env, &b, &audit, "over the bound").await;

    // Calendar error: a check time in a year the calendar does not cover (2026 only).
    let env = held(TUE, 9, 50, 0).await;
    let (p, _m) = pnl_with(&env, "250000", max_age()).await;
    let (b, audit) = breaker(&env, p).await;
    let far = Kolkata.with_ymd_and_hms(2030, 12, 3, 9, 50, 0).unwrap();
    assert_eq!(b.check(far).await, TRIPPED_NOW, "calendar error");
    assert_eq!(trip_rows(&audit).await.len(), 1, "calendar error row");
    assert_eq!(b.check(far).await, LATCHED, "calendar error latched");
}

async fn assert_trips_and_latches(
    env: &Env,
    b: &DailyLossBreaker<LedgerPnl, SqliteStore>,
    audit: &SqliteStore,
    why: &str,
) {
    let now = env.clock.now_ist();
    assert_eq!(b.check(now).await, TRIPPED_NOW, "{why}");
    let rows = trip_rows(audit).await;
    assert_eq!(rows.len(), 1, "{why}: one trip row");
    // Not a no-mark trip: only a typed result may say that, never a reused reason text.
    assert_ne!(
        rows[0]["reason"],
        serde_json::json!("no usable mark"),
        "{why}"
    );
    assert_eq!(
        b.check(now).await,
        LATCHED,
        "{why}: latched, not re-announced"
    );
    assert_eq!(trip_rows(audit).await.len(), 1, "{why}: still one row");
}

/// AC-69: the decision is the typed no-mark result of the read, never text or a flag. Sources
/// that fail for any other reason (plain `Unavailable`, or an Ok read with a zero equity base,
/// which cannot give a P&L) trip and latch before the open, with the trip row written once.
#[tokio::test]
async fn pre_open_untyped_refusals_trip() {
    struct Fails(Result<DayPnl, SourceError>);
    impl PnlSource for Fails {
        async fn day_pnl(&self) -> Result<DayPnl, SourceError> {
            self.0.clone()
        }
    }
    let zero = DayPnl {
        pnl: rust_decimal::Decimal::ZERO,
        equity_base: rust_decimal::Decimal::ZERO,
    };
    for (name, read) in [
        ("unavailable", Err(SourceError::Unavailable)),
        ("zero equity base", Ok(zero)),
    ] {
        let mut env = Env::new().await;
        at(&mut env, TUE, 9, 50, 0);
        let audit = Arc::new(env.store().await);
        let b = DailyLossBreaker::new(
            Fails(read),
            audit.clone(),
            calendar(),
            rust_decimal::Decimal::from(2),
            rust_decimal::Decimal::from(3),
            env.clock.now_ist(),
        )
        .await
        .unwrap();
        assert_eq!(b.check(env.clock.now_ist()).await, TRIPPED_NOW, "{name}");
        assert_eq!(trip_rows(&audit).await.len(), 1, "{name}");
        assert_eq!(b.check(env.clock.now_ist()).await, LATCHED, "{name}");
    }
}

/// AC-69 (zero equity base, real ledger read): a marked position but a zero cash base gives no
/// P&L figure; that is not "no mark", so it trips and latches before the open, never AwaitingMarks.
#[tokio::test]
async fn pre_open_zero_equity_base_trips_not_awaiting() {
    let env = held(TUE, 9, 50, 0).await;
    let (p, marks) = pnl_with(&env, "0", max_age()).await;
    mark(&env, &marks, "ABC", "100");
    let (b, audit) = breaker(&env, p).await;
    assert_trips_and_latches(&env, &b, &audit, "zero base").await;
}

/// AC-69 (`no_mark_flag_comes_from_the_same_read`): read 1 is refused for no mark; the ledger
/// then becomes unreadable, so read 2 is refused for another reason. The breaker's check uses
/// read 2's own result: it trips and latches. A stale "no mark" memory from read 1 would not.
#[tokio::test]
async fn no_mark_flag_comes_from_the_same_read() {
    let env = held(TUE, 9, 50, 0).await;
    let (p, _marks) = pnl_with(&env, "250000", max_age()).await;
    assert!(p.day_pnl().await.is_err()); // read 1: no mark
    env.forge_unchecked(&format!(
        "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist) \
         VALUES (1, 'charge', 'not-a-number', '900002', '{}')",
        restore_common::stamp(TUE)
    ))
    .await;
    let (b, audit) = breaker(&env, p).await;
    assert_trips_and_latches(&env, &b, &audit, "second read unreadable").await;
}

/// AC-69 booked loss rule: before the open, today's booked realised loss alone over the limit
/// trips and latches even though another holding (ABC, held overnight) has no mark. A booked
/// loss inside the limit does not (AwaitingMarks), so the rule is not "any loss trips".
#[tokio::test]
async fn pre_open_booked_loss_over_limit_trips_despite_no_mark() {
    // Limit: 2 % of 2,50,000 = 5,000. XYZ: buy 100 at 100, sell 100 at `sell`, charge 10 each way:
    // 40 -> -6,020; 49.5 -> -5,070 (just over); 50.5 -> -4,970 (just inside).
    for (sell, want) in [
        ("40", TRIPPED_NOW),
        ("49.5", TRIPPED_NOW),
        ("50.5", AWAITING),
    ] {
        let mut env = held(TUE, 9, 50, 0).await;
        env.fill(1, TUE, true, "XYZ", "cnc", 100, "100", "10").await;
        env.fill(1, TUE, false, "XYZ", "cnc", 100, sell, "10").await;
        at(&mut env, TUE, 9, 50, 0);
        let (p, _marks) = pnl_with(&env, "250000", max_age()).await;
        let (b, audit) = breaker(&env, p).await;
        assert_eq!(b.check(env.clock.now_ist()).await, want, "sell {sell}");
        let rows = trip_rows(&audit).await;
        assert_eq!(rows.len(), usize::from(want == TRIPPED_NOW), "sell {sell}");
        if want == TRIPPED_NOW {
            assert_ne!(
                rows[0]["reason"],
                serde_json::json!("no usable mark"),
                "sell {sell}"
            );
            assert_eq!(b.check(env.clock.now_ist()).await, LATCHED, "sell {sell}");
        } else {
            assert!(!engaged(&audit).await, "sell {sell}");
        }
    }
}

/// AC-69 booked loss boundary (limit 5,000): XYZ buy 100 at 100, sell at `sell`, charge 10 each
/// way, so P&L = 100 * (sell - 100) - 20. Exactly at the limit trips (as AC-4), one unit beyond
/// trips, one unit inside is AwaitingMarks; a booked profit with an unmarked holding is
/// AwaitingMarks too (never a trip, never clear).
#[tokio::test]
async fn pre_open_booked_loss_boundary_and_profit_with_unmarked_holding() {
    for (sell, want, pnl) in [
        ("50.19", TRIPPED_NOW, Some("-5001")), // one unit beyond
        ("50.2", TRIPPED_NOW, Some("-5000")),  // exactly at the limit
        ("50.21", AWAITING, None),             // one unit inside: -4,999
        ("150", AWAITING, None),               // booked profit +4,980, ABC unmarked
    ] {
        let mut env = held(TUE, 9, 50, 0).await;
        env.fill(1, TUE, true, "XYZ", "cnc", 100, "100", "10").await;
        env.fill(1, TUE, false, "XYZ", "cnc", 100, sell, "10").await;
        at(&mut env, TUE, 9, 50, 0);
        let (p, _marks) = pnl_with(&env, "250000", max_age()).await;
        let (b, audit) = breaker(&env, p).await;
        assert_eq!(b.check(env.clock.now_ist()).await, want, "sell {sell}");
        let rows = trip_rows(&audit).await;
        match pnl {
            Some(v) => {
                assert_eq!(rows.len(), 1, "sell {sell}");
                assert_eq!(rows[0]["pnl"], serde_json::json!(v), "sell {sell}");
                assert_eq!(
                    rows[0]["reason"],
                    serde_json::json!("loss limit"),
                    "sell {sell}: a booked loss, not a no-mark trip"
                );
                assert_eq!(b.check(env.clock.now_ist()).await, LATCHED, "sell {sell}");
                assert_eq!(trip_rows(&audit).await.len(), 1, "sell {sell}: still one");
            }
            None => {
                assert!(rows.is_empty(), "sell {sell}");
                assert!(!engaged(&audit).await, "sell {sell}");
            }
        }
    }
}

/// AC-69: a day already latched earlier today stays latched before the open: `Tripped{newly:
/// false}` (never AwaitingMarks, never clear), and through the guard the kill switch is engaged
/// and entries are refused by it, with no second trip row.
#[tokio::test]
async fn day_latched_earlier_today_stays_tripped_pre_open() {
    let mut env = held(TUE, 9, 45, 0).await;
    env.fill(1, TUE, true, "XYZ", "cnc", 100, "100", "10").await;
    env.fill(1, TUE, false, "XYZ", "cnc", 100, "40", "10").await; // booked -6,020
    at(&mut env, TUE, 9, 45, 0);
    let (g, audit) = guard(&env, true, true).await;
    let entry = intent(1, Side::Buy, Product::Cnc, false);
    assert_eq!(
        g.peek(&entry, env.clock.now_ist()).await,
        Err(ExecError::KillSwitch),
        "first check trips and engages"
    );
    assert_eq!(trip_rows(&audit).await.len(), 1);
    assert!(engaged(&audit).await);
    env.clock.advance(Duration::minutes(10)); // 09:55, still pre-open, still no mark
    assert_eq!(
        g.peek(&entry, env.clock.now_ist()).await,
        Err(ExecError::KillSwitch),
        "latched day refuses entries by the kill switch, not AwaitingMarks"
    );
    assert!(g.kill().is_engaged().await);
    assert_eq!(trip_rows(&audit).await.len(), 1, "no second row");
}

/// AC-69: a holiday (fixture: equity-only Monday 2026-06-15) is a non-trading day: no mark trips
/// at a pre-open clock time. The read stays on the env's Tuesday (no mark); only the breaker's
/// check time is the holiday, so the calendar alone decides.
#[tokio::test]
async fn no_mark_on_a_holiday_trips() {
    let env = held(TUE, 9, 50, 0).await;
    let (p, _marks) = pnl_with(&env, "250000", max_age()).await;
    let (b, audit) = breaker(&env, p).await;
    let holiday = Kolkata.with_ymd_and_hms(2026, 6, 15, 9, 50, 0).unwrap();
    assert_eq!(b.check(holiday).await, TRIPPED_NOW);
    assert_eq!(trip_rows(&audit).await.len(), 1);
}

/// AC-69: once latched (trip at the open, no mark), the latch survives a clock stepped back to
/// pre-open (`Tripped{newly:false}`, not AwaitingMarks), a fresh good mark, and a restart (a new
/// breaker over the same store); the row count stays one.
#[tokio::test]
async fn latch_survives_step_back_fresh_mark_and_restart() {
    let env = held(TUE, 10, 0, 0).await;
    let (p, marks) = pnl_with(&env, "250000", max_age()).await;
    let (b, audit) = breaker(&env, p).await;
    assert_eq!(b.check(env.clock.now_ist()).await, TRIPPED_NOW);

    let back = Kolkata.with_ymd_and_hms(2026, 12, 1, 9, 50, 0).unwrap();
    assert_eq!(b.check(back).await, LATCHED, "stepped back to pre-open");

    mark(&env, &marks, "ABC", "100"); // a usable, flat mark: P&L is now readable
    assert_eq!(b.check(env.clock.now_ist()).await, LATCHED, "fresh mark");
    assert_eq!(b.check(back).await, LATCHED, "fresh mark, pre-open");

    // Restart: a new source and breaker over the same store, same day.
    let (p2, marks2) = pnl_with(&env, "250000", max_age()).await;
    let (b2, audit2) = breaker(&env, p2).await;
    assert_eq!(b2.check(back).await, LATCHED, "restart, no mark, pre-open");
    mark(&env, &marks2, "ABC", "100");
    assert_eq!(
        b2.check(env.clock.now_ist()).await,
        LATCHED,
        "restart, mark"
    );
    assert_eq!(trip_rows(&audit2).await.len(), 1, "no second row");
    assert!(trip_rows(&audit).await.len() == 1);
}

/// Breaker alone: the latched day reads `Tripped{newly:false}` on the next pre-open check.
#[tokio::test]
async fn latched_day_reads_not_newly_tripped_pre_open() {
    let mut env = held(TUE, 9, 45, 0).await;
    env.fill(1, TUE, true, "XYZ", "cnc", 100, "100", "10").await;
    env.fill(1, TUE, false, "XYZ", "cnc", 100, "40", "10").await;
    at(&mut env, TUE, 9, 45, 0);
    let (p, _marks) = pnl_with(&env, "250000", max_age()).await;
    let (b, audit) = breaker(&env, p).await;
    assert_eq!(b.check(env.clock.now_ist()).await, TRIPPED_NOW);
    env.clock.advance(Duration::minutes(10));
    assert_eq!(b.check(env.clock.now_ist()).await, LATCHED);
    assert_eq!(trip_rows(&audit).await.len(), 1);
}

/// AC-69: the first check at or after the open with no mark trips and latches; the last instant
/// before the open does not; after the close and on a non-trading day it trips too.
#[tokio::test]
async fn first_check_after_open_without_mark_trips() {
    let cases: [((u32, u32), (u32, u32, u32), Option<Refusal>); 11] = [
        (TUE, (9, 59, 59), AWAITING),
        (TUE, (10, 0, 0), TRIPPED_NOW), // the open instant itself
        (TUE, (10, 0, 1), TRIPPED_NOW),
        (TUE, (13, 59, 59), TRIPPED_NOW),
        (TUE, (14, 0, 0), TRIPPED_NOW), // after the close
        (TUE, (18, 0, 0), TRIPPED_NOW),
        (SAT, (9, 50, 0), TRIPPED_NOW), // non-trading day, pre-open clock time
        (SAT, (11, 0, 0), TRIPPED_NOW),
        (SUN, (9, 50, 0), TRIPPED_NOW),
        (TUE, (9, 40, 0), AWAITING),
        (TUE, (9, 0, 0), AWAITING),
    ];
    for (day, (h, m, s), want) in cases {
        let env = held(day, h, m, s).await;
        let (p, _marks) = pnl_with(&env, "250000", max_age()).await;
        let (b, audit) = breaker(&env, p).await;
        let got = b.check(env.clock.now_ist()).await;
        assert_eq!(got, want, "{day:?} {h}:{m}:{s}");
        let rows = trip_rows(&audit).await.len();
        assert_eq!(
            rows,
            usize::from(want == TRIPPED_NOW),
            "{day:?} {h}:{m}:{s} rows"
        );
        assert_eq!(
            engaged(&audit).await,
            false,
            "the breaker alone never engages the switch"
        );
    }
}

/// AC-69 (never half right): one breaker, one book: AwaitingMarks at 09:59:59 left no latch, so
/// the check one second later trips newly (row written) and the next is latched.
#[tokio::test]
async fn awaiting_marks_leaves_no_latch_so_the_open_trips_newly() {
    let env = held(TUE, 9, 59, 59).await;
    let (p, _marks) = pnl_with(&env, "250000", max_age()).await;
    let (b, audit) = breaker(&env, p).await;
    assert_eq!(b.check(env.clock.now_ist()).await, AWAITING);
    assert_eq!(b.check(env.clock.now_ist()).await, AWAITING);
    env.clock.advance(Duration::seconds(1));
    assert_eq!(b.check(env.clock.now_ist()).await, TRIPPED_NOW);
    assert_eq!(trip_rows(&audit).await.len(), 1);
    assert_eq!(b.check(env.clock.now_ist()).await, LATCHED);
    assert_eq!(trip_rows(&audit).await.len(), 1);
}

/// AC-69 / AC-4: a real loss over the limit trips and latches before the open (the flag never
/// masks it); a small loss before the open is clear.
#[tokio::test]
async fn pre_open_real_loss_still_trips() {
    // 2 % of 2,50,000 = 5,000. Cost 1,00,000 + 10 charge (as the AC-4 test).
    for (price, want, pnl) in [
        ("96", None, ""),
        ("95.01", TRIPPED_NOW, "-5000"),
        ("94", TRIPPED_NOW, "-6010"),
    ] {
        let mut env = Env::new().await;
        env.fill(1, TUE, true, "ABC", "cnc", 1000, "100", "10")
            .await;
        at(&mut env, TUE, 9, 50, 0);
        let (p, marks) = pnl_with(&env, "250000", max_age()).await;
        mark(&env, &marks, "ABC", price);
        let (b, audit) = breaker(&env, p).await;
        let got = b.check(env.clock.now_ist()).await;
        assert_eq!(got, want, "mark {price}");
        let rows = trip_rows(&audit).await;
        if want.is_some() {
            assert_eq!(rows.len(), 1, "mark {price}");
            assert_eq!(rows[0]["pnl"], serde_json::json!(pnl), "mark {price}");
            assert_eq!(rows[0]["reason"], serde_json::json!("loss limit"));
        } else {
            assert!(rows.is_empty(), "mark {price}");
        }
    }
}
