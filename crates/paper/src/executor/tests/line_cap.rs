//! AC-26 / AC-51 (slice 3b, P17): the line cap and the working-order limit, checked in the
//! `PaperExecutor` accept path. Lines are counted as the active session's `current_epoch` length
//! (opening line included). Refusals match the exact variant and write nothing.
//!
//! The developer adds `mod line_cap;` beside `mod seed;` in `executor.rs` (test module).

use super::{Audit, Flat, Ledger, Rig, Specs, cnt, intent, line, restored_rig, tick_at};
use crate::executor::*;
use crate::line_cap::{MAX_WORKING_ORDERS, RESTORE_READ_BOUND, SESSION_BUY_CAP, SESSION_EXIT_CAP};
use bazaar_core::ports::{LedgerEntry, LedgerFill, PaperLedgerRepo, RepoError};
use rust_decimal::Decimal;
use std::sync::atomic::{AtomicBool, Ordering};

/// Pads the active session with neutral PAD cnc fills until it holds exactly `lines` lines.
fn pad_to(r: &Rig, lines: usize) {
    let mut g = lock(&r.ledger.epochs);
    let epoch = u32::try_from(g.len()).unwrap();
    let e = g.last_mut().unwrap();
    assert!(e.len() <= lines, "already {} lines", e.len());
    let mut i = 900_000u128;
    while e.len() < lines {
        i += 1;
        let pair = lines - e.len() >= 2;
        let kind = if pair { "buy" } else { "charge" };
        let charge = LedgerEntry {
            ref_id: Some(i),
            ..line(epoch, "charge", "-0.01")
        };
        if pair {
            let fill = LedgerFill {
                symbol: "PAD".into(),
                qty: 1,
                product: "cnc".into(),
            };
            let trade = LedgerEntry {
                kind: kind.into(),
                fill: Some(fill),
                ..charge.clone()
            };
            e.extend([charge, trade]);
        } else {
            e.push(charge);
        }
    }
    assert_eq!(e.len(), lines);
}

fn exit(id: u128, qty: u32, product: Product) -> OrderIntent {
    OrderIntent {
        reduce_only: true,
        ..intent(id, Side::Sell, qty, OrderKind::Market, product)
    }
}

fn buy(id: u128) -> OrderIntent {
    intent(id, Side::Buy, 5, OrderKind::Market, Product::Cnc)
}

/// Nothing was written: ledger lines, audit rows and the working book are as before.
fn assert_untouched(r: &Rig, lines: usize, working: usize) {
    assert_eq!(cnt(r), lines, "ledger written");
    assert_eq!(r.ex.working_count(), working, "book changed");
}

#[tokio::test]
async fn ac51_buy_below_cap_is_accepted() {
    let r = restored_rig(&[]).await;
    tick_at(&r, "100", 1000, 0).await;
    pad_to(&r, SESSION_BUY_CAP - 1);
    r.ex.accept(&buy(1)).await.unwrap();
    assert_eq!(r.ex.working_count(), 1);
}

#[tokio::test]
async fn ac51_buy_at_and_past_cap_refused_session_line_cap() {
    let r = restored_rig(&[]).await;
    tick_at(&r, "100", 1000, 0).await;
    for lines in [SESSION_BUY_CAP, SESSION_BUY_CAP + 1, SESSION_EXIT_CAP + 1] {
        pad_to(&r, lines);
        let audits = lock(&r.audit.rows).len();
        assert_eq!(r.ex.accept(&buy(1)).await, Err(ExecError::SessionLineCap));
        let limit = intent(
            2,
            Side::Buy,
            5,
            OrderKind::Limit(super::d("99")),
            Product::Mis,
        );
        assert_eq!(r.ex.accept(&limit).await, Err(ExecError::SessionLineCap));
        assert_untouched(&r, lines, 0);
        assert_eq!(lock(&r.audit.rows).len(), audits, "audit written");
    }
}

/// An order already sent before the cap is still filled in full after the cap is passed.
#[tokio::test]
async fn cap_refuses_buy_allows_exit() {
    let r = restored_rig(&[("ABC", Product::Cnc, 10, 1), ("ABC", Product::Mis, 10, 1)]).await;
    tick_at(&r, "100", 1000, 0).await;
    r.ex.accept(&buy(1)).await.unwrap();
    pad_to(&r, SESSION_BUY_CAP + 500);
    assert_eq!(r.ex.accept(&buy(2)).await, Err(ExecError::SessionLineCap));
    // Below the exit cap a partial exit is allowed, and so is a full one.
    r.ex.accept(&exit(3, 5, Product::Cnc)).await.unwrap();
    r.ex.accept(&exit(4, 10, Product::Mis)).await.unwrap();
    let out = tick_at(&r, "100", 100_000, 1).await;
    assert_eq!(
        out.fills.len(),
        3,
        "the order sent earlier is booked: {out:?}"
    );
    let filled: Vec<u32> = out.fills.iter().map(|f| f.qty).collect();
    assert!(filled.contains(&5) && filled.contains(&10), "{filled:?}");
    assert_eq!(r.ex.position("ABC", Product::Mis), 0);
    assert_eq!(r.ex.position("ABC", Product::Cnc), 10 + 5 - 5);
}

#[tokio::test]
async fn ac51_partial_sell_allowed_at_exit_cap_refused_past_it() {
    let r = restored_rig(&[("ABC", Product::Cnc, 10, 1), ("ABC", Product::Mis, 10, 1)]).await;
    tick_at(&r, "100", 1000, 0).await;
    pad_to(&r, SESSION_EXIT_CAP);
    r.ex.accept(&exit(1, 5, Product::Cnc)).await.unwrap();
    pad_to(&r, SESSION_EXIT_CAP + 1);
    let before = r.ex.working_count();
    let got = r.ex.accept(&exit(2, 5, Product::Mis)).await;
    assert_eq!(got, Err(ExecError::SessionLineCapPartialExit));
    assert_untouched(&r, SESSION_EXIT_CAP + 1, before);
    // Only the order's own product pool counts: the working CNC sell does not make this whole.
    // Assumed: this sell plus the pool's working sell (5 + 5) close the whole pool of 10.
    r.ex.accept(&exit(3, 5, Product::Cnc)).await.unwrap();
}

/// A sell that closes the whole pool, alone or together with that pool's working sells, is never
/// refused for line count, at any count.
#[tokio::test]
async fn exit_near_replay_cap_never_strands_position() {
    let held = [
        ("ABC", Product::Cnc, 10, 1),
        ("ABC", Product::Mis, 10, 1),
        ("XYZ", Product::Cnc, 5, 1),
    ];
    for lines in [SESSION_EXIT_CAP + 1, SESSION_EXIT_CAP + 2_000] {
        let r = restored_rig(&held).await;
        tick_at(&r, "100", 1000, 0).await;
        let mut xyz = crate::fill::tests::tick("100", 1000, 0);
        xyz.symbol = "XYZ".into();
        r.ex.on_tick(&xyz).await;
        pad_to(&r, lines);
        let x = OrderIntent {
            symbol: "XYZ".into(),
            ..exit(3, 5, Product::Cnc)
        };
        r.ex.accept(&exit(1, 10, Product::Cnc)).await.unwrap();
        r.ex.accept(&exit(2, 10, Product::Mis)).await.unwrap();
        r.ex.accept(&x).await.unwrap();
        tick_at(&r, "100", 100_000, 1).await;
        xyz.at = crate::fill::tests::at(10, 0, 1);
        r.ex.on_tick(&xyz).await;
        for (s, p) in [
            ("ABC", Product::Cnc),
            ("ABC", Product::Mis),
            ("XYZ", Product::Cnc),
        ] {
            assert_eq!(r.ex.position(s, p), 0, "{s} {p:?} at {lines} lines");
        }
        assert!(
            cnt(&r) < RESTORE_READ_BOUND,
            "a legitimate path reached the read bound: {}",
            cnt(&r)
        );
    }
}

/// Square-off at the line cap: the MIS carry queues and fills although the session is past the
/// exit cap (a pending clock call is never refused for line count).
#[tokio::test]
async fn ac51_square_off_never_refused_for_line_count() {
    let r = restored_rig(&[("ABC", Product::Mis, 10, 1)]).await;
    tick_at(&r, "100", 1000, 0).await;
    pad_to(&r, SESSION_EXIT_CAP + 1_000);
    let run = r.ex.on_clock().await.square_off;
    assert!(run.failed.is_empty(), "{run:?}");
    assert_eq!(run.queued.len(), 1, "{run:?}");
    tick_at(&r, "100", 100_000, 1).await;
    assert_eq!(r.ex.position("ABC", Product::Mis), 0);
}

#[tokio::test]
async fn working_order_limit_refuses_new_order_not_square_off() {
    let r = restored_rig(&[("ABC", Product::Cnc, 10, 1), ("XYZ", Product::Mis, 5, 1)]).await;
    tick_at(&r, "100", 1000, 0).await;
    let low = |id: u128| {
        intent(
            id,
            Side::Buy,
            5,
            OrderKind::Limit(super::d("1")),
            Product::Cnc,
        )
    };
    let one_below = u128::try_from(MAX_WORKING_ORDERS).unwrap() - 1;
    for id in 1..=one_below {
        r.ex.accept(&low(id)).await.unwrap();
    }
    // One below the limit still accepts; the order that reaches the limit is the last.
    r.ex.accept(&low(one_below + 1)).await.unwrap();
    assert_eq!(r.ex.working_count(), MAX_WORKING_ORDERS);
    let (lines, audits) = (cnt(&r), lock(&r.audit.rows).len());
    let id = one_below + 10;
    assert_eq!(
        r.ex.accept(&low(id)).await,
        Err(ExecError::WorkingOrderLimit)
    );
    let sell = exit(id + 1, 5, Product::Cnc);
    assert_eq!(r.ex.accept(&sell).await, Err(ExecError::WorkingOrderLimit));
    assert_untouched(&r, lines, MAX_WORKING_ORDERS);
    assert_eq!(lock(&r.audit.rows).len(), audits);
    // The carried MIS is overdue: its square-off is queued at the limit.
    let run = r.ex.on_clock().await.square_off;
    assert!(run.failed.is_empty(), "{run:?}");
    assert_eq!(run.queued.len(), 1, "{run:?}");
}

#[test]
fn ac51_caps_are_in_order() {
    assert!(SESSION_BUY_CAP < SESSION_EXIT_CAP && SESSION_EXIT_CAP < RESTORE_READ_BOUND);
}

// ---- gaps raised by the reviewers (tests-first list, 2026-12-16) ----

const PARTIAL: ExecError = ExecError::SessionLineCapPartialExit;

/// (cash, charges paid, line count) of the account: what a refusal must leave as it was.
async fn money(r: &Rig) -> (Decimal, Decimal, usize) {
    let b = r.ex.account.balances().await.unwrap();
    (b.cash, b.charges_paid, b.entries)
}

/// Display strings are fixed: no symbol, no rupee text; all four distinct and stable.
#[test]
fn refusal_display_strings_are_fixed_and_carry_no_row_text() {
    let all = [
        ExecError::SessionLineCap,
        PARTIAL,
        ExecError::WorkingOrderLimit,
        ExecError::SessionLineCountUnavailable,
    ];
    let texts: Vec<String> = all.iter().map(ToString::to_string).collect();
    for (e, t) in all.iter().zip(&texts) {
        assert!(!t.is_empty(), "{e:?}");
        assert_eq!(&e.to_string(), t, "Display is stable");
        for bad in ["ABC", "XYZ", "PAD", "Rs", "\u{20b9}"] {
            assert!(!t.contains(bad), "{e:?} shows row text {bad}: {t}");
        }
    }
    for (i, a) in texts.iter().enumerate() {
        for b in &texts[i + 1..] {
            assert_ne!(a, b, "two refusals share one text");
        }
    }
}

/// The count of the ACTIVE session only: a flat lower session past the exit cap does not count.
#[tokio::test]
async fn cap_counts_active_session_only() {
    let chain: bazaar_core::ports::ChainFn = |p, _, _| *p;
    let draft = || bazaar_core::ports::AuditDraft {
        ts_ist_rfc3339: crate::fill::tests::at(10, 0, 0).to_rfc3339(),
        actor: "t".into(),
        kind: "paper_reset".into(),
        payload: "{}".into(),
    };
    // P#1 flat and past the exit cap, active P#2 near empty: a buy is accepted.
    let r = restored_rig(&[]).await;
    tick_at(&r, "100", 1000, 0).await;
    pad_to(&r, SESSION_EXIT_CAP + 1);
    let tail = lock(&r.ledger.epochs).iter().flatten().count() as u64;
    let n = r
        .ledger
        .new_epoch(line(2, "opening", "100000"), tail, draft(), chain)
        .await;
    assert_eq!(n, Ok(2));
    pad_to(&r, 3);
    r.ex.accept(&buy(1)).await.unwrap();
    // Reverse: P#1 near empty, active P#2 at the buy cap: refused by the cap rule.
    let r = restored_rig(&[]).await;
    tick_at(&r, "100", 1000, 0).await;
    pad_to(&r, 3);
    let tail = lock(&r.ledger.epochs).iter().flatten().count() as u64;
    let n = r
        .ledger
        .new_epoch(line(2, "opening", "100000"), tail, draft(), chain)
        .await;
    assert_eq!(n, Ok(2));
    pad_to(&r, SESSION_BUY_CAP);
    assert_eq!(r.ex.accept(&buy(2)).await, Err(ExecError::SessionLineCap));
    assert_eq!(r.ex.working_count(), 0);
}

/// Whole pool = held of that symbol AND product less working sells of that symbol AND product.
#[tokio::test]
async fn cap_whole_pool_counts_working_sells_per_product() {
    // CNC 20 with a working CNC sell of 10 accepted before the cap.
    let r = restored_rig(&[("ABC", Product::Cnc, 20, 1)]).await;
    tick_at(&r, "100", 1000, 0).await;
    r.ex.accept(&exit(1, 10, Product::Cnc)).await.unwrap();
    pad_to(&r, SESSION_EXIT_CAP + 1);
    assert_eq!(r.ex.accept(&exit(2, 5, Product::Cnc)).await, Err(PARTIAL));
    r.ex.accept(&exit(4, 10, Product::Cnc)).await.unwrap(); // closes the pool
    // CNC 20 and MIS 10 in one symbol: each pool is judged alone.
    let r = restored_rig(&[("ABC", Product::Cnc, 20, 1), ("ABC", Product::Mis, 10, 1)]).await;
    tick_at(&r, "100", 1000, 0).await;
    pad_to(&r, SESSION_EXIT_CAP + 1);
    let equal_to_other_pool = r.ex.accept(&exit(1, 10, Product::Cnc)).await;
    assert_eq!(
        equal_to_other_pool,
        Err(PARTIAL),
        "equal to the MIS pool is not a full CNC exit"
    );
    let minus_a_lot = r.ex.accept(&exit(2, 15, Product::Cnc)).await;
    assert_eq!(minus_a_lot, Err(PARTIAL), "whole pool minus a lot");
    r.ex.accept(&exit(3, 20, Product::Cnc)).await.unwrap();
    r.ex.accept(&exit(4, 10, Product::Mis)).await.unwrap();
    assert_eq!(r.ex.working_count(), 2);
}

/// RG-Q5: a CNC full exit is not blocked by a working MIS sell of the same symbol.
#[tokio::test]
async fn cnc_full_exit_not_blocked_by_working_mis_sell() {
    let r = restored_rig(&[("ABC", Product::Cnc, 10, 1), ("ABC", Product::Mis, 10, 1)]).await;
    tick_at(&r, "100", 1000, 0).await;
    r.ex.accept(&exit(1, 10, Product::Mis)).await.unwrap();
    r.ex.accept(&exit(2, 10, Product::Cnc))
        .await
        .expect("not 'no position to sell'");
    // The held check still holds per product: the CNC pool has nothing left to sell.
    assert_eq!(
        r.ex.accept(&exit(3, 5, Product::Cnc)).await,
        Err(ExecError::InvalidInput("no position to sell"))
    );
    let out = tick_at(&r, "100", 100_000, 1).await;
    assert_eq!(out.fills.len(), 2, "{out:?}");
    assert_eq!(r.ex.position("ABC", Product::Cnc), 0);
    assert_eq!(r.ex.position("ABC", Product::Mis), 0);
}

/// RG-Q1 (owner): past the buy cap a working buy fills only on a tick whose participation cap
/// (volume x 0.1, truncated) covers the whole remainder; never a part fill.
#[tokio::test]
async fn working_buy_past_cap_waits_for_a_tick_covering_its_remainder() {
    let r = restored_rig(&[]).await;
    tick_at(&r, "100", 1000, 0).await;
    r.ex.accept(&intent(1, Side::Buy, 100, OrderKind::Market, Product::Cnc))
        .await
        .unwrap();
    // Below the cap a thin tick part-fills it (cap 40, 50-100% of it).
    let first = tick_at(&r, "100", 400, 1).await;
    assert_eq!(first.fills.len(), 1, "{first:?}");
    let got = first.fills[0].qty;
    assert!((20..=40).contains(&got), "{got}");
    let remainder = 100 - got;
    assert_eq!(r.ex.working_count(), 1);
    pad_to(&r, SESSION_BUY_CAP + 50);
    let before = money(&r).await;
    // One share short of the remainder: no fill, the order stays working, nothing written.
    let short = u64::from(remainder) * 10 - 10; // participation cap = remainder - 1
    let o = tick_at(&r, "100", short, 2).await;
    assert!(o.fills.is_empty(), "{o:?}");
    assert_eq!(r.ex.working_count(), 1);
    assert_eq!(money(&r).await, before);
    // A tick covering the whole remainder fills it once, in full.
    let lines = cnt(&r);
    let o = tick_at(&r, "100", u64::from(remainder) * 10, 3).await;
    assert_eq!(o.fills.len(), 1, "{o:?}");
    assert_eq!(o.fills[0].qty, remainder);
    assert_eq!(r.ex.position("ABC", Product::Cnc), 100);
    assert_eq!(r.ex.working_count(), 0);
    assert_eq!(cnt(&r), lines + 2, "one charge line and one buy line");
    {
        let g = lock(&r.ledger.epochs);
        let tail = &g.last().unwrap()[lines..];
        assert_eq!(
            (tail[0].kind.as_str(), tail[0].amount),
            ("charge", super::d("-1"))
        );
        assert_eq!(tail[1].kind, "buy");
        assert_eq!(tail[1].fill.as_ref().map(|f| f.qty), Some(remainder));
        assert_eq!(tail[0].ref_id, tail[1].ref_id);
    }
    let after = money(&r).await;
    assert_eq!(
        after.1,
        before.1 + super::d("1"),
        "charges_paid moved by the one charge"
    );
    assert!(
        after.0 < before.0 - super::d("1"),
        "cash fell by cost and charge"
    );
    let o = tick_at(&r, "100", 1_000_000, 4).await;
    assert!(o.fills.is_empty(), "never filled twice: {o:?}");
}

/// RG-Q1: a working sell past the exit cap takes its whole remainder on the next tick whatever
/// the volume, so no exit is stranded.
#[tokio::test]
async fn working_sell_past_cap_fills_whole_remainder() {
    let r = restored_rig(&[("ABC", Product::Cnc, 100, 1)]).await;
    tick_at(&r, "100", 1000, 0).await;
    r.ex.accept(&exit(1, 100, Product::Cnc)).await.unwrap();
    let first = tick_at(&r, "100", 400, 1).await;
    assert_eq!(first.fills.len(), 1, "{first:?}");
    let remainder = 100 - first.fills[0].qty;
    assert!(remainder > 0);
    pad_to(&r, SESSION_EXIT_CAP + 1);
    let lines = cnt(&r);
    let o = tick_at(&r, "100", 10, 2).await; // participation cap of one share
    assert_eq!(o.fills.len(), 1, "{o:?}");
    assert_eq!(o.fills[0].qty, remainder);
    assert_eq!(r.ex.position("ABC", Product::Cnc), 0);
    assert_eq!(cnt(&r), lines + 2);
    let g = lock(&r.ledger.epochs);
    let tail = &g.last().unwrap()[lines..];
    assert_eq!(
        (tail[0].kind.as_str(), tail[1].kind.as_str()),
        ("charge", "sell")
    );
    assert_eq!(tail[1].fill.as_ref().map(|f| f.qty), Some(remainder));
}

/// A ledger whose active-session read (the line count) can be made to fail on its own.
#[derive(Clone)]
struct CountFails {
    inner: Ledger,
    fail: Arc<AtomicBool>,
}
impl PaperLedgerRepo for CountFails {
    async fn append(&self, e: LedgerEntry) -> Result<(), RepoError> {
        self.inner.append(e).await
    }
    async fn append_many(&self, es: Vec<LedgerEntry>) -> Result<(), RepoError> {
        self.inner.append_many(es).await
    }
    async fn current_epoch(&self) -> Result<Vec<LedgerEntry>, RepoError> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(RepoError::Unavailable);
        }
        self.inner.current_epoch().await
    }
    async fn lines_since(
        &self,
        d: chrono::NaiveDate,
    ) -> Result<bazaar_core::ports::LedgerSince, RepoError> {
        self.inner.lines_since(d).await
    }
    async fn new_epoch(
        &self,
        o: LedgerEntry,
        t: u64,
        a: bazaar_core::ports::AuditDraft,
        c: bazaar_core::ports::ChainFn,
    ) -> Result<u32, RepoError> {
        self.inner.new_epoch(o, t, a, c).await
    }
}

/// An unreadable line count refuses a buy with its own variant (not the cap, not `Storage`) and
/// never blocks an exit. Assumed: the count is read through `current_epoch`, before funds.
#[tokio::test]
async fn cap_unreadable_count() {
    use crate::fill::tests::{at, cal, cfg, tick};
    let ledger = Ledger::default();
    let fail = Arc::new(AtomicBool::new(false));
    let wrapped = CountFails {
        inner: ledger.clone(),
        fail: fail.clone(),
    };
    let clock = Arc::new(bazaar_core::testutil::FakeClock::at(at(10, 0, 0)));
    let acct = Arc::new(crate::account::PaperAccount::new(
        wrapped,
        Flat::default(),
        clock.clone(),
        super::d("100000"),
    ));
    let req = crate::account::ResetRequest {
        reason: crate::account::ResetReason::Initial,
        actor: "test".into(),
    };
    acct.reset(&req, &crate::account::RefuseAll).await.unwrap();
    let sq = crate::squareoff::ValidatedSquareOffTime::new(
        &cal(),
        at(10, 0, 0).date_naive(),
        chrono::NaiveTime::from_hms_opt(13, 30, 0).unwrap(),
        &[(
            bazaar_core::segment::Segment::Equity,
            bazaar_core::segment::InstrumentKind::CashNonFno,
        )],
    )
    .unwrap();
    let ex = PaperExecutor::new(
        acct,
        Audit::default(),
        Specs,
        clock.clone(),
        Arc::new(cal()),
        cfg(),
        sq,
    );
    let on = |s: u32, vol: u64, h: u32, m: u32| {
        let mut t = tick("100", vol, s);
        t.at = at(h, m, s);
        clock.set(t.at);
        t
    };
    ex.on_tick(&on(0, 1000, 10, 0)).await;
    // CNC 20 and MIS 10 are bought while the count reads fine.
    ex.accept(&intent(1, Side::Buy, 20, OrderKind::Market, Product::Cnc))
        .await
        .unwrap();
    ex.accept(&intent(2, Side::Buy, 10, OrderKind::Market, Product::Mis))
        .await
        .unwrap();
    ex.on_tick(&on(1, 1_000_000, 10, 0)).await;
    assert_eq!(ex.position("ABC", Product::Cnc), 20);
    assert_eq!(ex.position("ABC", Product::Mis), 10);
    let lines = lock(&ledger.epochs).last().unwrap().len();
    fail.store(true, Ordering::SeqCst);
    let got = ex.accept(&buy(3)).await;
    assert_eq!(got, Err(ExecError::SessionLineCountUnavailable));
    assert_eq!(
        lock(&ledger.epochs).last().unwrap().len(),
        lines,
        "nothing written"
    );
    assert_eq!(ex.working_count(), 0);
    ex.accept(&exit(4, 5, Product::Cnc)).await.unwrap(); // partial exit
    ex.accept(&exit(5, 15, Product::Cnc)).await.unwrap(); // the rest
    clock.set(at(13, 31, 0));
    let run = ex.on_clock().await.square_off;
    assert!(run.failed.is_empty() && run.queued.len() == 1, "{run:?}");
    fail.store(false, Ordering::SeqCst);
    ex.on_tick(&on(2, 1_000_000, 13, 31)).await;
    assert_eq!(ex.position("ABC", Product::Cnc), 0);
    assert_eq!(ex.position("ABC", Product::Mis), 0);
}

/// RG-Q3: through the executor directly a refused buy writes no audit row and moves no money.
#[tokio::test]
async fn refused_buy_writes_no_audit_row_and_moves_no_money() {
    let r = restored_rig(&[]).await;
    tick_at(&r, "100", 1000, 0).await;
    pad_to(&r, SESSION_BUY_CAP);
    let (audits, before) = (lock(&r.audit.rows).len(), money(&r).await);
    assert_eq!(r.ex.accept(&buy(1)).await, Err(ExecError::SessionLineCap));
    assert_eq!(lock(&r.audit.rows).len(), audits);
    assert_eq!(money(&r).await, before);
}
