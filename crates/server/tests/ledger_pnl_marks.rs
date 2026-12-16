//! F10 slice 10 / 4a acceptance (tests first): AC-1 and AC-3 through the store and `LedgerPnl`,
//! AC-27 (one read of every session), AC-28 (marks fail closed). Names assumed: see `pnl_rig`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unnecessary_wraps
)]

mod pnl_rig;
mod restore_common;

use bazaar_core::clock::Clock;
use bazaar_core::ports::SourceError;
use bazaar_execution::breaker::{DayPnl, PnlSource};
use bazaar_paper::line_cap::RESTORE_READ_BOUND;
use chrono::TimeZone;
use chrono_tz::Asia::Kolkata;
use pnl_rig::*;
use restore_common::{Env, TUE, d};

async fn day(p: &bazaar_server::runtime::LedgerPnl) -> Result<DayPnl, SourceError> {
    p.day_pnl().await
}

fn figure(pnl: &str, base: &str) -> Result<DayPnl, SourceError> {
    Ok(DayPnl {
        pnl: d(pnl),
        equity_base: d(base),
    })
}

/// AC-1: buy on day 1, sell lower on day 2: the day shows the loss, not the sale proceeds.
#[tokio::test]
async fn buy_day_one_sell_lower_day_two_shows_the_loss_ac1() {
    let env = Env::new().await;
    env.fill(1, MON, true, "ABC", "cnc", 10, "100", "10").await;
    env.fill(1, TUE, false, "ABC", "cnc", 10, "90", "6").await;
    let (p, _marks) = pnl_with(&env, "250000", max_age()).await;
    // Sale 900 - 6 = 894, less the shares' cost 1,000 and their 10 of buy charge: -116. Flat, so
    // no mark is asked. Base: cash at the day start 248,990 + share cost of the lot held 1,000.
    assert_eq!(day(&p).await, figure("-116", "249990"));
    assert_ne!(day(&p).await.unwrap().pnl, d("894"));
}

/// AC-3 through the ledger: -16 on the sale, -26 at mark 90, -16 at mark 100, exact zeros after
/// the full exit (every moving field).
#[tokio::test]
async fn two_buys_partial_sale_marks_and_full_exit_ac3() {
    let env = Env::new().await;
    env.fill(1, TUE, true, "ABC", "cnc", 10, "100", "10").await;
    env.fill(1, TUE, true, "ABC", "cnc", 10, "80", "10").await;
    env.fill(1, TUE, false, "ABC", "cnc", 10, "90", "6").await;
    let (p, marks) = pnl_with(&env, "250000", max_age()).await;
    mark(&env, &marks, "ABC", "90");
    assert_eq!(day(&p).await, figure("-26", "250000"), "mark 90");
    mark(&env, &marks, "ABC", "100");
    assert_eq!(
        day(&p).await,
        figure("-16", "250000"),
        "an unsold gain never cancels the sale result"
    );
    assert_eq!(env.pool("ABC", "cnc").await, (10, d("900"), d("10")));

    env.fill(1, TUE, false, "ABC", "cnc", 10, "95", "5").await;
    assert_eq!(
        env.pool("ABC", "cnc").await,
        (0, rust_decimal::Decimal::ZERO, rust_decimal::Decimal::ZERO)
    );
    age(&env, 3_600);
    // Second sale 950 - 5 - (900 + 10) = +35; flat, so the old mark is not needed.
    assert_eq!(day(&p).await, figure("19", "250000"), "after the full exit");
}

/// AC-27: every session is read, none filtered; a session past the read bound is `Unavailable`,
/// one under it is read whole (its last line counts).
#[tokio::test]
async fn ledger_pnl_reads_all_sessions_in_one_read() {
    let env = Env::new().await;
    day_loss(&env, "90").await; // session 1: buy 10,000 + 10, sell 9,000 - 10: -1,020
    second_session(&env, 2, "250000").await;
    env.fill(2, TUE, true, "XYZ", "cnc", 10, "50", "1").await;
    env.fill(2, TUE, false, "XYZ", "cnc", 10, "40", "1").await; // -102
    second_session(&env, 3, "250000").await; // active, empty
    let (p, _m) = pnl_with(&env, "250000", max_age()).await;
    let want = oracle(&env, "250000", |_| None).await.day;
    assert_eq!(want.pnl, d("-1122"), "the oracle itself: sessions 1 and 2");
    assert_eq!(
        day(&p).await,
        figure("-1122", &want.equity_base.to_string())
    );

    let bound = i64::try_from(RESTORE_READ_BOUND).unwrap();
    let env = Env::new().await;
    // An even number of filler pairs, so the filler itself holds nothing; the ABC round trip
    // (bought 10, sold 5 + 5) is the last 6 lines: -1,010 + 888 = -122.
    env.fill_to(1, bound - 7).await;
    env.fill(1, TUE, true, "ABC", "cnc", 10, "100", "10").await;
    env.fill(1, TUE, false, "ABC", "cnc", 5, "90", "6").await;
    env.fill(1, TUE, false, "ABC", "cnc", 5, "90", "6").await;
    assert_eq!(env.lines_in(1).await, bound - 1);
    let (p, _m) = pnl_with(&env, "250000", max_age()).await;
    let want = oracle(&env, "250000", |_| None).await.day;
    let got = day(&p).await.unwrap();
    assert_eq!((got.pnl, got.equity_base), (want.pnl, want.equity_base));
    // Filler: 14,996 charge lines of -0.01 = -149.96 (its buys and sells net to nothing), plus the
    // tail -122. A read that drops the tail gives -149.96, so only the whole read passes.
    assert_eq!(
        got.pnl,
        d("-271.96"),
        "filler charges and the tail loss: {got:?}"
    );

    env.fill_to(1, bound + 1).await;
    assert_eq!(day(&p).await, Err(SourceError::Unavailable), "bound + 1");
}

/// AC-27 (L6, L10): one read path over the shared bound, no second literal, no per-session read.
#[test]
fn ledger_pnl_reads_all_sessions_in_one_read_source_scan() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![dir.join("runtime.rs")];
    files.extend(
        std::fs::read_dir(dir.join("runtime"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "rs")),
    );
    let src = files
        .iter()
        .map(|f| std::fs::read_to_string(f).unwrap())
        .find(|s| s.contains("pub struct LedgerPnl"))
        .expect("LedgerPnl source");
    let code = src.split("#[cfg(test)]").next().unwrap();
    assert!(
        code.contains("ledger_all_sessions(RESTORE_READ_BOUND)"),
        "one bounded read"
    );
    assert!(!code.contains("current_epoch("), "no per-session read kept");
    // RG-Q1: the mark snapshot (`MarkSource::snapshot`, name assumed) is taken before the ledger.
    let snap = code.find(".snapshot(").expect("a mark snapshot is taken");
    let read = code.find("ledger_all_sessions(").unwrap();
    assert!(snap < read, "prices are read before the ledger");
    assert!(
        !code.contains("30_000") && !code.contains("30000"),
        "no second bound literal"
    );
}

/// AC-28: only a fresh, same-IST-day, positive mark of every held symbol is usable; anything else
/// is `Unavailable`, never zero. The control in each case is the same book with a good mark.
#[tokio::test]
async fn stale_or_earlier_day_mark_is_unavailable() {
    let age_max = max_age();
    let held = || async {
        let env = Env::new().await;
        env.fill(1, MON, true, "ABC", "cnc", 10, "100", "10").await;
        env
    };

    // Missing.
    let env = held().await;
    let (p, marks) = pnl_with(&env, "250000", age_max).await;
    assert_eq!(day(&p).await, Err(SourceError::Unavailable), "missing");
    mark(&env, &marks, "ABC", "99");
    assert!(day(&p).await.is_ok(), "control: a fresh mark");

    // Age: at the key's bound usable, one second past it not.
    age(&env, i64::from(age_max));
    assert!(day(&p).await.is_ok(), "age exactly at the key");
    age(&env, 1);
    assert_eq!(
        day(&p).await,
        Err(SourceError::Unavailable),
        "one past the key"
    );

    // The key, not a literal: a source built with a longer age keeps the same mark usable.
    let (long, marks) = pnl_with(&env, "250000", age_max + 100).await;
    mark(&env, &marks, "ABC", "99");
    age(&env, i64::from(age_max) + 50);
    assert!(day(&long).await.is_ok(), "key + 50 s under a key of + 100");
    age(&env, 100);
    assert_eq!(
        day(&long).await,
        Err(SourceError::Unavailable),
        "past that key"
    );

    // Zero and negative.
    for bad in ["0", "-5"] {
        let env = held().await;
        let (p, marks) = pnl_with(&env, "250000", age_max).await;
        mark(&env, &marks, "ABC", bad);
        assert_eq!(day(&p).await, Err(SourceError::Unavailable), "mark {bad}");
    }

    // Two held symbols: one usable mark is not enough.
    let env = held().await;
    env.fill(1, MON, true, "XYZ", "cnc", 10, "50", "5").await;
    let (p, marks) = pnl_with(&env, "250000", age_max).await;
    mark(&env, &marks, "ABC", "99");
    assert_eq!(
        day(&p).await,
        Err(SourceError::Unavailable),
        "XYZ has no mark"
    );
    mark(&env, &marks, "XYZ", "49");
    assert!(day(&p).await.is_ok(), "both marked");

    // Earlier IST day, age well inside the key: 23:59:59 Monday against 00:00:01 Tuesday.
    let mut env = held().await;
    env.set_time(TUE, 0, 0);
    let (p, marks) = pnl_with(&env, "250000", age_max).await;
    let mon_late = Kolkata.with_ymd_and_hms(2026, 11, 30, 23, 59, 59).unwrap();
    age(&env, 1);
    mark_at(&marks, "ABC", "99", mon_late);
    assert_eq!(day(&p).await, Err(SourceError::Unavailable), "earlier day");
    mark_at(&marks, "ABC", "99", env.clock.now_ist());
    assert!(
        day(&p).await.is_ok(),
        "control: today's tick, same age class"
    );
}

/// AC-27 (risk-guardian 1): a ledger the source cannot read, replay or decode is `Unavailable`,
/// never a P&L of zero.
#[tokio::test]
async fn unreadable_ledger_is_unavailable_never_zero() {
    let control = Env::new().await;
    let (p, _m) = pnl_with(&control, "250000", max_age()).await;
    assert_eq!(day(&p).await, figure("0", "250000"), "control: flat ledger");

    // Replay error: a charge with no trade line.
    let env = Env::new().await;
    env.forge_line(1, "charge", "-1", TUE).await;
    let (p, _m) = pnl_with(&env, "250000", max_age()).await;
    assert_eq!(day(&p).await, Err(SourceError::Unavailable), "replay error");

    // A row the store cannot decode.
    let env = Env::new().await;
    env.forge_unchecked(&format!(
        "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist) \
         VALUES (1, 'charge', 'not-a-number', '900002', '{}')",
        restore_common::stamp(TUE)
    ))
    .await;
    let (p, _m) = pnl_with(&env, "250000", max_age()).await;
    assert_eq!(day(&p).await, Err(SourceError::Unavailable), "corrupt row");

    // P#1 that cannot be replayed: a second opening line; a sell above what is held.
    let env = Env::new().await;
    env.forge_line(1, "opening", "1", TUE).await;
    let (p, _m) = pnl_with(&env, "250000", max_age()).await;
    assert_eq!(
        day(&p).await,
        Err(SourceError::Unavailable),
        "second opening"
    );
    let env = Env::new().await;
    env.fill(1, TUE, true, "ABC", "cnc", 10, "100", "1").await;
    raw_line(&env, 1, "charge", "-1", 950, None).await;
    raw_line(&env, 1, "sell", "2000", 950, Some(("ABC", 20))).await;
    let (p, marks) = pnl_with(&env, "250000", max_age()).await;
    mark(&env, &marks, "ABC", "100");
    assert_eq!(
        day(&p).await,
        Err(SourceError::Unavailable),
        "sell above held"
    );

    // A row in an old session too.
    let env = Env::new().await;
    second_session(&env, 2, "250000").await;
    env.forge_line(1, "mystery", "-1", TUE).await;
    let (p, _m) = pnl_with(&env, "250000", max_age()).await;
    assert_eq!(
        day(&p).await,
        Err(SourceError::Unavailable),
        "bad row, old session"
    );
}

/// AC-27: rows of three sessions interleaved by id are summed whole and in id order.
#[tokio::test]
async fn interleaved_session_lines_are_all_read() {
    let env = Env::new().await;
    raw_line(&env, 2, "opening", "250000", 800, None).await;
    // Each charge is followed by its own trade (a fill is a pair); the pairs of the two
    // sessions alternate.
    raw_line(&env, 1, "charge", "-1", 901, None).await;
    raw_line(&env, 1, "buy", "-500", 901, Some(("XYZ", 10))).await;
    raw_line(&env, 2, "charge", "-2", 902, None).await;
    raw_line(&env, 2, "buy", "-1000", 902, Some(("ABC", 10))).await;
    raw_line(&env, 1, "charge", "-1", 903, None).await;
    raw_line(&env, 1, "sell", "400", 903, Some(("XYZ", 10))).await;
    raw_line(&env, 2, "charge", "-2", 904, None).await;
    raw_line(&env, 2, "sell", "900", 904, Some(("ABC", 10))).await;
    env.open_session_event(2).await;
    let (p, _m) = pnl_with(&env, "250000", max_age()).await;
    // Session 1: 400 - 1 - (500 + 1) = -102. Session 2: 900 - 2 - (1000 + 2) = -104.
    let got = day(&p).await.unwrap();
    assert_eq!(got.pnl, d("-206"));
    let want = oracle(&env, "250000", |_| None).await.day;
    assert_eq!((got.pnl, got.equity_base), (want.pnl, want.equity_base));
}

/// AC-28 (risk-guardian 3): a tick dated after now is not usable, so a tick an hour ahead cannot
/// keep a frozen price. Needs the tech lead's ruling: AC-28 lists no future-dated case.
#[tokio::test]
async fn future_dated_tick_is_not_a_usable_mark() {
    let env = Env::new().await;
    env.fill(1, TUE, true, "ABC", "cnc", 10, "100", "10").await;
    let (p, marks) = pnl_with(&env, "250000", max_age()).await;
    let ahead = env.clock.now_ist() + chrono::Duration::hours(1);
    mark_at(&marks, "ABC", "99", ahead);
    assert_eq!(
        day(&p).await,
        Err(SourceError::Unavailable),
        "an hour ahead"
    );
    // A stamp just ahead of now never extends the usable window past the key.
    let (p, marks) = pnl_with(&env, "250000", max_age()).await;
    mark_at(
        &marks,
        "ABC",
        "99",
        env.clock.now_ist() + chrono::Duration::seconds(2),
    );
    assert_eq!(
        day(&p).await,
        Err(SourceError::Unavailable),
        "two seconds ahead"
    );
    age(&env, 3_600 + i64::from(max_age()) + 1);
    assert_eq!(
        day(&p).await,
        Err(SourceError::Unavailable),
        "and once it is past"
    );

    // Tech lead: a future tick is a bad tick, never recorded; an earlier good price serves
    // until the age bound, then Unavailable.
    let k = i64::from(max_age());
    let env = Env::new().await;
    env.fill(1, TUE, true, "ABC", "cnc", 10, "100", "10").await;
    let (p, marks) = pnl_with(&env, "250000", max_age()).await;
    mark(&env, &marks, "ABC", "99");
    mark_at(
        &marks,
        "ABC",
        "50",
        env.clock.now_ist() + chrono::Duration::hours(1),
    );
    assert_eq!(
        day(&p).await,
        figure("-20", "250000"),
        "the earlier good price, not 50"
    );
    age(&env, k);
    assert_eq!(
        day(&p).await,
        figure("-20", "250000"),
        "age exactly at the key is usable"
    );
    age(&env, 1);
    assert_eq!(day(&p).await, Err(SourceError::Unavailable), "key + 1 s");

    // A stored price dated after now at read time (clock stepped back) is Unavailable.
    let env = Env::new().await;
    env.fill(1, TUE, true, "ABC", "cnc", 10, "100", "10").await;
    let (p, marks) = pnl_with(&env, "250000", max_age()).await;
    mark(&env, &marks, "ABC", "99");
    assert!(day(&p).await.is_ok());
    age(&env, -10);
    assert_eq!(
        day(&p).await,
        Err(SourceError::Unavailable),
        "clock stepped back"
    );
}

/// AC-28: a bad tick is never recorded; the last good mark serves until it ages past the key.
#[tokio::test]
async fn bad_tick_after_good_keeps_last_good_until_age_bound() {
    let k = i64::from(max_age());
    let env = Env::new().await;
    env.fill(1, TUE, true, "ABC", "cnc", 10, "100", "10").await;
    let (p, marks) = pnl_with(&env, "250000", max_age()).await;
    mark(&env, &marks, "ABC", "99"); // t
    mark(&env, &marks, "ABC", "0"); // t + 1, never recorded
    mark(&env, &marks, "ABC", "-5"); // t + 2, never recorded
    // Open loss at 99: 1,010 - 990 = 20.
    assert_eq!(
        day(&p).await,
        figure("-20", "250000"),
        "last good price in use"
    );
    age(&env, k - 2); // the good mark is exactly key old
    assert_eq!(
        day(&p).await,
        figure("-20", "250000"),
        "age exactly at the key is usable"
    );
    age(&env, 1);
    assert_eq!(day(&p).await, Err(SourceError::Unavailable), "key + 1 s");
}

/// AC-27 (RG-Q1): marks are read first, then the ledger. A 50,000 buy (charge 20) booked after
/// a -2,995 figure with a 3,000 limit has no mark in the snapshot: `Unavailable`, never -2,995.
/// With its mark the figure is the true -3,015 and the breaker trips.
#[tokio::test]
async fn fill_between_ledger_and_mark_reads_never_hides_loss() {
    let env = Env::with_cash("150000").await;
    env.fill(1, TUE, true, "ABC", "cnc", 100, "100", "10").await;
    env.fill(1, TUE, false, "ABC", "cnc", 100, "70.2", "5")
        .await;
    let (p, marks) = pnl_with(&env, "150000", max_age()).await;
    assert_eq!(day(&p).await, figure("-2995", "150000"), "before the fill");
    env.fill(1, TUE, true, "XYZ", "cnc", 500, "100", "20").await;
    assert_eq!(
        day(&p).await,
        Err(SourceError::Unavailable),
        "no mark for the new lot"
    );
    mark(&env, &marks, "XYZ", "100");
    assert_eq!(
        day(&p).await,
        figure("-3015", "150000"),
        "true post-fill figure"
    );
    let (b, _a) = breaker(&env, p).await;
    assert_eq!(b.tripped(env.clock.now_ist()).await, Some(true));
}
