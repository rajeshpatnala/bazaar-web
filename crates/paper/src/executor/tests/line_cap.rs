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
    pad_ledger(&r.ledger, lines);
}

/// `pad_to` on any rig's ledger.
fn pad_ledger(l: &Ledger, lines: usize) {
    let mut g = lock(&l.epochs);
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
    pad_to(&r, SESSION_BUY_CAP + 501);
    assert_eq!(r.ex.accept(&buy(2)).await, Err(ExecError::SessionLineCap));
    // Below the exit cap a partial exit is allowed, and so is a full one.
    r.ex.accept(&exit(3, 5, Product::Cnc)).await.unwrap();
    r.ex.accept(&exit(4, 10, Product::Mis)).await.unwrap();
    let before = money(&r).await;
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
    // TS-373-1: every figure moves by exactly these three fills (known-pitfalls 5).
    let after = money(&r).await;
    let tail: Vec<LedgerEntry> = lock(&r.ledger.epochs).last().unwrap()[before.2..].to_vec();
    assert_eq!(after.2 - before.2, 6, "a charge and a trade line per fill");
    let (mut trades, mut charges) = (Decimal::ZERO, Decimal::ZERO);
    for (pair, f) in tail.chunks(2).zip(&out.fills) {
        let gross = Decimal::from(f.qty) * f.price;
        let signed = if pair[1].kind == "buy" { -gross } else { gross };
        assert_eq!((pair[0].kind.as_str(), pair[1].amount), ("charge", signed));
        assert!(pair[0].amount < Decimal::ZERO, "charge debited: {pair:?}");
        (trades, charges) = (trades + signed, charges - pair[0].amount);
    }
    assert_eq!(after.0 - before.0, trades - charges, "cash");
    assert_eq!(after.1 - before.1, charges, "charges_paid");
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
    for lines in [SESSION_EXIT_CAP + 1, SESSION_EXIT_CAP + 2_001] {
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
    pad_to(&r, SESSION_EXIT_CAP + 1_001);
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
    const { assert!(SESSION_BUY_CAP < SESSION_EXIT_CAP && SESSION_EXIT_CAP < RESTORE_READ_BOUND) };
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
        ExecError::SessionReadBound,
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
    pad_to(&r, SESSION_BUY_CAP + 51);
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
    let fill_price = o.fills[0].price;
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
    // Exact money (known-pitfalls 5): cash fell by remainder x fill price plus the charge of 1;
    // charges_paid and the line count moved by exactly that one fill.
    let cost = Decimal::from(remainder) * fill_price;
    assert_eq!(after.0, before.0 - cost - super::d("1"), "cash");
    assert_eq!(after.1, before.1 + super::d("1"), "charges_paid");
    assert_eq!(after.2, before.2 + 2, "entries");
    {
        let g = lock(&r.ledger.epochs);
        let tail = &g.last().unwrap()[lines..];
        assert_eq!(tail[1].amount, -cost, "share cost booked for the remainder");
    }
    let o = tick_at(&r, "100", 1_000_000, 4).await;
    assert!(o.fills.is_empty(), "never filled twice: {o:?}");
}

/// RG-Q1: a working sell past the exit cap takes its whole remainder on the next tick whatever
/// the volume, so no exit is stranded. Money moves by exactly that fill, and equals the same sell
/// of a control session that never reached the cap (known-pitfalls 5).
#[tokio::test]
async fn working_sell_past_cap_fills_whole_remainder() {
    // (remainder, cash delta, charges delta, entries delta, tail lines of the last fill)
    async fn run(
        past_cap: bool,
    ) -> (
        u32,
        Decimal,
        Decimal,
        usize,
        Vec<(String, Decimal)>,
        Decimal,
    ) {
        let r = restored_rig(&[("ABC", Product::Cnc, 100, 1)]).await;
        tick_at(&r, "100", 1000, 0).await;
        r.ex.accept(&exit(1, 100, Product::Cnc)).await.unwrap();
        let first = tick_at(&r, "100", 400, 1).await;
        assert_eq!(first.fills.len(), 1, "{first:?}");
        let remainder = 100 - first.fills[0].qty;
        assert!(remainder > 0);
        if past_cap {
            pad_to(&r, SESSION_EXIT_CAP + 1);
        }
        let (lines, before) = (cnt(&r), money(&r).await);
        let o = tick_at(&r, "100", 10, 2).await; // participation cap of one share
        assert_eq!(o.fills.len(), 1, "{o:?}");
        let expect = if past_cap { remainder } else { 1 }; // below the cap: participation only (AC-26)
        assert_eq!(o.fills[0].qty, expect);
        assert_eq!(
            r.ex.position("ABC", Product::Cnc),
            i64::from(remainder - expect)
        );
        assert_eq!(cnt(&r), lines + 2);
        let after = money(&r).await;
        let g = lock(&r.ledger.epochs);
        let tail: Vec<_> = g.last().unwrap()[lines..]
            .iter()
            .map(|e| (e.kind.clone(), e.amount))
            .collect();
        assert_eq!(tail[0].0, "charge");
        assert_eq!(tail[1].0, "sell");
        assert_eq!(
            g.last().unwrap()[lines + 1].fill.as_ref().map(|f| f.qty),
            Some(expect)
        );
        (
            expect,
            after.0 - before.0,
            after.1 - before.1,
            after.2 - before.2,
            tail,
            o.fills[0].price,
        )
    }
    // Control: below the cap the same tick fills only the one-share participation cap.
    let control = run(false).await;
    assert_eq!(control.0, 1, "below the cap normal participation applies");
    let past = run(true).await;
    assert!(past.0 > control.0, "past the cap the whole remainder fills");
    let (remainder, cash, charges, entries, tail, price) = past;
    let proceeds = Decimal::from(remainder) * price;
    assert_eq!(tail[1].1, proceeds, "proceeds of the remainder");
    assert_eq!(tail[0].1, -super::d("1"), "charge of the fill");
    assert_eq!(cash, proceeds - super::d("1"), "cash");
    assert_eq!(charges, super::d("1"), "charges_paid");
    assert_eq!(entries, 2, "entries");
}

/// A ledger whose line-count read (`active_session_line_count`) can be made to fail on its own:
/// `current_epoch` (the funds and fill reads) keeps working.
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
        self.inner.current_epoch().await
    }
    async fn active_session_line_count(&self) -> Result<u64, RepoError> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(RepoError::Unavailable);
        }
        self.inner.active_session_line_count().await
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
/// never blocks an exit. The count is `PaperLedgerRepo::active_session_line_count` (RG-Q7): only it
/// fails, `current_epoch` works; it stays unreadable through accept AND the fill tick.
/// The paper executor over a ledger whose line-count read can fail alone (see `CountFails`).
struct Unreadable {
    ex: PaperExecutor<CountFails, Flat, Audit, Specs>,
    ledger: Ledger,
    fail: Arc<AtomicBool>,
    clock: Arc<bazaar_core::testutil::FakeClock>,
}
impl Unreadable {
    fn on(&self, s: u32, vol: u64, h: u32, m: u32) -> Tick {
        let mut t = crate::fill::tests::tick("100", vol, s);
        t.at = crate::fill::tests::at(h, m, s);
        self.clock.set(t.at);
        t
    }
}

async fn unreadable_rig() -> Unreadable {
    use crate::fill::tests::{at, cal, cfg};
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
    Unreadable {
        ex,
        ledger,
        fail,
        clock,
    }
}

/// Setup while the count reads fine, then the refusals and accepted exits with it unreadable.
async fn unreadable_accept_phase(u: &Unreadable) {
    use crate::fill::tests::at;
    let (ex, ledger, fail, clock) = (&u.ex, &u.ledger, &u.fail, &u.clock);
    let on = |s: u32, vol: u64, h: u32, m: u32| u.on(s, vol, h, m);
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
    // A limit buy far below the price waits through the failing tick: it never part-fills.
    ex.accept(&intent(
        7,
        Side::Buy,
        5,
        OrderKind::Limit(super::d("1")),
        Product::Cnc,
    ))
    .await
    .unwrap();
    // A market buy of 3 waits too: a tick that allows 1 share must give it nothing.
    ex.accept(&intent(8, Side::Buy, 5, OrderKind::Market, Product::Cnc))
        .await
        .unwrap();
    let lines = lock(&ledger.epochs).last().unwrap().len();
    fail.store(true, Ordering::SeqCst);
    let got = ex.accept(&buy(3)).await;
    assert_eq!(got, Err(ExecError::SessionLineCountUnavailable));
    assert_eq!(
        lock(&ledger.epochs).last().unwrap().len(),
        lines,
        "nothing written"
    );
    assert_eq!(ex.working_count(), 2, "the waiting limit and market buys");
    ex.accept(&exit(4, 5, Product::Cnc)).await.unwrap(); // partial exit
    ex.accept(&exit(5, 15, Product::Cnc)).await.unwrap(); // the rest
    clock.set(at(13, 31, 0));
    let run = ex.on_clock().await.square_off;
    assert!(run.failed.is_empty() && run.queued.len() == 1, "{run:?}");
}

/// The count stays unreadable through a 1-share tick: sells fill whole, the buy takes nothing.
async fn unreadable_one_share_tick_phase(u: &Unreadable) {
    let (ex, ledger) = (&u.ex, &u.ledger);
    let on = |s: u32, vol: u64, h: u32, m: u32| u.on(s, vol, h, m);
    // GAP (RG line 6, RG-Q7): the count stays unreadable THROUGH the fill tick (current_epoch
    // still works): every sell fills its whole remainder; a working buy fills all or nothing.
    let before = lock(&ledger.epochs).last().unwrap().len();
    // Volume 10 at 0.1 participation allows 1 share: the market buy of 3 cannot fill whole.
    let out = ex.on_tick(&on(2, 10, 13, 31)).await;
    assert!(out.rejected.is_empty(), "{out:?}");
    assert_eq!(
        out.fills.len(),
        3,
        "partial exit, the rest and the square-off: {out:?}"
    );
    assert!(
        out.fills.iter().all(|f| f.side == Side::Sell),
        "the waiting buy took no part-fill: {out:?}"
    );
    let proceeds: Decimal = out
        .fills
        .iter()
        .map(|f| Decimal::from(f.qty) * f.price)
        .sum();
    let qtys: Vec<u32> = out.fills.iter().map(|f| f.qty).collect();
    for q in [5, 15, 10] {
        assert!(qtys.contains(&q), "sell of {q} fills whole: {qtys:?}");
    }
    {
        let g = lock(&ledger.epochs);
        let tail = &g.last().unwrap()[before..];
        assert_eq!(
            tail.len(),
            6,
            "a charge and a sell line per fill, no buy line"
        );
        let sum =
            |k: &str| -> Decimal { tail.iter().filter(|e| e.kind == k).map(|e| e.amount).sum() };
        assert_eq!(sum("charge"), -super::d("3"), "charges, 1 per fill");
        assert_eq!(sum("sell"), proceeds, "proceeds of 5, 15 and 10");
        let cash: Decimal = tail.iter().map(|e| e.amount).sum();
        assert_eq!(
            cash,
            proceeds - super::d("3"),
            "cash: proceeds less charges"
        );
    }
    assert_eq!(ex.position("ABC", Product::Cnc), 0);
    assert_eq!(ex.position("ABC", Product::Mis), 0);
    assert_eq!(
        ex.working_count(),
        2,
        "the market buy took nothing from a 1-share tick"
    );
}

/// A tick that covers the buy fills it whole once, with exactly its buy and charge lines.
async fn unreadable_whole_buy_phase(u: &Unreadable) {
    let (ex, ledger) = (&u.ex, &u.ledger);
    let on = |s: u32, vol: u64, h: u32, m: u32| u.on(s, vol, h, m);
    // A tick that covers 3 shares fills that buy once and whole (the count still unreadable).
    let before_buy = lock(&ledger.epochs).last().unwrap().len();
    let out = ex.on_tick(&on(3, 1000, 13, 31)).await;
    let price = out
        .fills
        .iter()
        .find(|f| f.side == Side::Buy)
        .map(|f| f.price)
        .expect("the buy filled");
    {
        let g = lock(&ledger.epochs);
        let tail = &g.last().unwrap()[before_buy..];
        assert_eq!(tail.len(), 2, "one buy line and one charge line: {tail:?}");
        let amount = |k: &str| -> Vec<Decimal> {
            tail.iter()
                .filter(|e| e.kind == k)
                .map(|e| e.amount)
                .collect()
        };
        assert_eq!(
            amount("buy"),
            vec![-(Decimal::from(5u32) * price)],
            "buy line"
        );
        assert_eq!(amount("charge"), vec![-super::d("1")], "charge line");
        let total: Decimal = tail.iter().map(|e| e.amount).sum();
        assert_eq!(
            total,
            -(Decimal::from(5u32) * price + super::d("1")),
            "cash moved"
        );
    }
    let bought: Vec<u32> = out
        .fills
        .iter()
        .filter(|f| f.side == Side::Buy)
        .map(|f| f.qty)
        .collect();
    assert_eq!(bought, vec![5], "one whole fill of the buy: {out:?}");
    assert_eq!(ex.position("ABC", Product::Cnc), 5);
    assert_eq!(ex.working_count(), 1, "only the limit buy waits");
    // Still unreadable after the tick: the buy is still refused by the same variant.
    assert_eq!(
        ex.accept(&buy(6)).await,
        Err(ExecError::SessionLineCountUnavailable)
    );
}

/// A working buy bigger than a tick allows never part-fills; its sell fills whole.
async fn unreadable_big_buy_phase(u: &Unreadable) {
    let (ex, ledger, fail) = (&u.ex, &u.ledger, &u.fail);
    let on = |s: u32, vol: u64, h: u32, m: u32| u.on(s, vol, h, m);
    // GAP (code-reviewer): a working buy BIGGER than one tick's volume allows, with the count
    // unreadable on the fill tick: it fills all or nothing, never a part. Tick volume 1000 at
    // 0.1 participation allows 100 shares: freeze caps orders at 100, so volume 100 (cap 10) is used; both are 50.
    fail.store(false, Ordering::SeqCst);
    ex.accept(&intent(10, Side::Buy, 50, OrderKind::Market, Product::Cnc))
        .await
        .unwrap();
    ex.on_tick(&on(4, 1_000_000, 13, 31)).await;
    assert_eq!(ex.position("ABC", Product::Cnc), 55);
    ex.accept(&intent(11, Side::Buy, 50, OrderKind::Market, Product::Cnc))
        .await
        .unwrap();
    fail.store(true, Ordering::SeqCst);
    ex.accept(&intent(12, Side::Sell, 50, OrderKind::Market, Product::Cnc))
        .await
        .unwrap();
    let lines = lock(&ledger.epochs).last().unwrap().len();
    let out = ex.on_tick(&on(5, 100, 13, 31)).await;
    assert!(out.rejected.is_empty(), "{out:?}");
    let buys: Vec<_> = out.fills.iter().filter(|f| f.side == Side::Buy).collect();
    let sells: Vec<_> = out.fills.iter().filter(|f| f.side == Side::Sell).collect();
    assert!(buys.is_empty(), "no part-fill of the big buy: {out:?}");
    assert_eq!(sells.len(), 1, "{out:?}");
    assert_eq!(sells[0].qty, 50, "the sell fills in full past the tick cap");
    assert_eq!(ex.position("ABC", Product::Cnc), 5);
    assert_eq!(
        ex.working_count(),
        2,
        "the big buy and the limit buy still wait"
    );
    let g = lock(&ledger.epochs);
    let tail = &g.last().unwrap()[lines..];
    assert!(
        tail.iter().all(|e| e.kind != "buy"),
        "no buy line written: {:?}",
        tail.iter().map(|e| e.kind.clone()).collect::<Vec<_>>()
    );
}

/// An unreadable line count refuses a buy with its own variant (not the cap, not `Storage`) and
/// never blocks an exit. It stays unreadable through accept AND the fill tick (RG-Q7).
#[tokio::test]
async fn cap_unreadable_count() {
    let u = unreadable_rig().await;
    unreadable_accept_phase(&u).await;
    unreadable_one_share_tick_phase(&u).await;
    unreadable_whole_buy_phase(&u).await;
    unreadable_big_buy_phase(&u).await;
}

/// GAP (RG line 8): `MAX_WORKING_ORDERS` working orders AND past the exit cap together: the
/// square-off queues for the full net qty and a tick fills it to flat.
#[tokio::test]
async fn square_off_at_working_limit_and_past_exit_cap_fills_full_qty() {
    let r = restored_rig(&[("XYZ", Product::Mis, 5, 1)]).await;
    tick_at(&r, "100", 1000, 0).await;
    let mut xyz = crate::fill::tests::tick("100", 1000, 0);
    xyz.symbol = "XYZ".into();
    r.ex.on_tick(&xyz).await;
    for id in 1..=u128::try_from(MAX_WORKING_ORDERS).unwrap() {
        let kind = OrderKind::Limit(super::d("1"));
        r.ex.accept(&intent(id, Side::Buy, 5, kind, Product::Cnc))
            .await
            .unwrap();
    }
    assert_eq!(r.ex.working_count(), MAX_WORKING_ORDERS);
    pad_to(&r, SESSION_EXIT_CAP + 1);
    let run = r.ex.on_clock().await.square_off;
    assert!(run.failed.is_empty(), "{run:?}");
    assert_eq!(run.queued.len(), 1, "{run:?}");
    assert_eq!((run.queued[0].1.as_str(), run.queued[0].2), ("XYZ", 5));
    tick_at(&r, "100", 100_000, 1).await;
    xyz.at = crate::fill::tests::at(10, 0, 1);
    let out = r.ex.on_tick(&xyz).await;
    assert_eq!(out.fills.len(), 1, "{out:?}");
    assert_eq!(out.fills[0].qty, 5, "full net qty");
    assert_eq!(r.ex.position("XYZ", Product::Mis), 0);
}

/// Pads session `idx` (0-based) to `lines` lines, whichever session is active.
fn pad_epoch(r: &Rig, idx: usize, lines: usize) {
    let mut g = lock(&r.ledger.epochs);
    let epoch = u32::try_from(idx + 1).unwrap();
    let e = &mut g[idx];
    assert!(e.len() <= lines);
    let mut i = 800_000u128 + u128::from(epoch) * 100_000;
    while e.len() < lines {
        i += 1;
        let pair = lines - e.len() >= 2;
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
                kind: "buy".into(),
                fill: Some(fill),
                ..charge.clone()
            };
            e.extend([charge, trade]);
        } else {
            e.push(charge);
        }
    }
}

/// Forged as in `store/tests/active_session.rs`: an `opened` event for the LOWER session comes
/// last, so session 1 is active although session 2 has the higher epoch (never `MAX(epoch)`).
async fn two_sessions_lower_active() -> Rig {
    let chain: bazaar_core::ports::ChainFn = |p, _, _| *p;
    let draft = bazaar_core::ports::AuditDraft {
        ts_ist_rfc3339: crate::fill::tests::at(10, 0, 0).to_rfc3339(),
        actor: "t".into(),
        kind: "paper_reset".into(),
        payload: "{}".into(),
    };
    let r = restored_rig(&[]).await;
    tick_at(&r, "100", 1000, 0).await;
    let tail = lock(&r.ledger.epochs).iter().flatten().count() as u64;
    let n = r
        .ledger
        .new_epoch(line(2, "opening", "100000"), tail, draft, chain)
        .await;
    assert_eq!(n, Ok(2));
    r.ledger.forge_event(1);
    r
}

#[tokio::test]
async fn cap_counts_lower_active_session_not_max_epoch() {
    // Active P#1 past the buy cap, higher non-active P#2 holding 3: refused by the cap rule.
    let r = two_sessions_lower_active().await;
    pad_epoch(&r, 0, SESSION_BUY_CAP + 1);
    pad_epoch(&r, 1, 3);
    assert_eq!(r.ex.accept(&buy(1)).await, Err(ExecError::SessionLineCap));
    assert_eq!(r.ex.working_count(), 0);
    // Active P#1 holding 3, non-active P#2 past the exit cap: a buy is accepted.
    let r = two_sessions_lower_active().await;
    pad_epoch(&r, 0, 3);
    pad_epoch(&r, 1, SESSION_EXIT_CAP + 1);
    r.ex.accept(&buy(2)).await.unwrap();
    assert_eq!(r.ex.working_count(), 1);
}

/// RG-Q3: through the executor directly a refused buy writes no audit row and moves no money.
#[tokio::test]
async fn refused_buy_writes_no_audit_row_and_moves_no_money() {
    let r = restored_rig(&[]).await;
    tick_at(&r, "100", 1000, 0).await;
    pad_to(&r, SESSION_BUY_CAP);
    let audits = lock(&r.audit.rows).len();
    let before = money(&r).await;
    assert_eq!(r.ex.accept(&buy(1)).await, Err(ExecError::SessionLineCap));
    assert_eq!(lock(&r.audit.rows).len(), audits);
    assert_eq!(money(&r).await, before);
}

/// RISK-373-1: past the exit cap a pool above the freeze quantity (100 here) closes in
/// freeze-sized slices, each filled whole; a smaller first slice is still refused.
#[tokio::test]
async fn past_exit_cap_pool_above_freeze_qty_exits_in_freeze_slices() {
    let r = restored_rig(&[("ABC", Product::Cnc, 150, 1)]).await;
    tick_at(&r, "100", 1000, 0).await;
    pad_to(&r, SESSION_EXIT_CAP + 1);
    assert_eq!(r.ex.accept(&exit(1, 50, Product::Cnc)).await, Err(PARTIAL));
    assert_untouched(&r, SESSION_EXIT_CAP + 1, 0);
    let whole = r.ex.accept(&exit(2, 150, Product::Cnc)).await;
    assert_eq!(whole, Err(ExecError::InvalidInput("freeze quantity")));
    r.ex.accept(&exit(3, 100, Product::Cnc)).await.unwrap();
    r.ex.accept(&exit(4, 50, Product::Cnc)).await.unwrap();
    let before = money(&r).await;
    let out = tick_at(&r, "100", 10, 1).await; // participation cap of one share
    let filled: Vec<u32> = out.fills.iter().map(|f| f.qty).collect();
    assert_eq!(filled, [100, 50], "each slice fills whole: {out:?}");
    assert_eq!(r.ex.position("ABC", Product::Cnc), 0);
    assert_eq!(r.ex.working_count(), 0);
    let after = money(&r).await;
    let tail: Vec<(String, Decimal)> = lock(&r.ledger.epochs).last().unwrap()[before.2..]
        .iter()
        .map(|e| (e.kind.clone(), e.amount))
        .collect();
    let kinds: Vec<&str> = tail.iter().map(|t| t.0.as_str()).collect();
    assert_eq!(kinds, ["charge", "sell", "charge", "sell"]);
    let proceeds = |k: usize| Decimal::from(out.fills[k].qty) * out.fills[k].price;
    assert_eq!((tail[1].1, tail[3].1), (proceeds(0), proceeds(1)));
    let charges = -(tail[0].1 + tail[2].1);
    assert!(charges > Decimal::ZERO, "charges debited: {charges}");
    let cash = proceeds(0) + proceeds(1) - charges;
    assert_eq!(after.0 - before.0, cash, "cash");
    assert_eq!(after.1 - before.1, charges, "charges_paid");
    assert_eq!(after.2 - before.2, 4, "two charge and two sell lines");
}

/// "ABC", lot 5, tick 0.05, fresh; the test sets its freeze quantity (a freeze cut).
#[derive(Clone)]
struct CutMaster(Arc<std::sync::atomic::AtomicU32>);

impl SpecSource for CutMaster {
    fn spec(&self, s: &str) -> Option<InstrumentSpec> {
        (s == "ABC").then(|| InstrumentSpec {
            segment: bazaar_core::segment::Segment::Equity,
            kind: bazaar_core::segment::InstrumentKind::CashNonFno,
            lot_size: 5,
            tick_size: crate::fill::tests::d("0.05"),
            freeze_qty: Some(self.0.load(Ordering::SeqCst)),
            freshness: crate::fill::SpecFreshness::Fresh,
        })
    }
    fn spec_on(&self, s: &str, _: chrono::NaiveDate) -> Option<InstrumentSpec> {
        self.spec(s)
    }
}

/// RISK-373-6: a pool bought at freeze 100 and exited after a cut to 50 needs more slices than
/// the fixed-spec proof allows; past `EXIT_READ_GUARD` the next slice is refused by the
/// read-bound rule, nothing moves, and the session stays restorable (the alarm is the server
/// test `past_read_guard_sell_refused_with_alarm_on_the_real_store`).
#[tokio::test]
async fn past_exit_cap_slices_stay_within_restore_read_bound_after_freeze_cut() {
    use crate::fill::tests::{at, cal, cfg, d, tick};
    use crate::line_cap::EXIT_READ_GUARD;
    use bazaar_core::segment::{InstrumentKind, Segment};
    let (ledger, master) = (Ledger::default(), CutMaster(Arc::new(100.into())));
    let clock = Arc::new(bazaar_core::testutil::FakeClock::at(at(10, 0, 0)));
    let acct = Arc::new(PaperAccount::new(
        ledger.clone(),
        Flat::default(),
        clock.clone(),
        d("100000"),
    ));
    let reset = crate::account::ResetRequest {
        reason: crate::account::ResetReason::Initial,
        actor: "test".into(),
    };
    acct.reset(&reset, &crate::account::RefuseAll)
        .await
        .unwrap();
    let square_off = ValidatedSquareOffTime::new(
        &cal(),
        at(10, 0, 0).date_naive(),
        chrono::NaiveTime::from_hms_opt(13, 30, 0).unwrap(),
        &[(Segment::Equity, InstrumentKind::CashNonFno)],
    )
    .unwrap();
    let ex = PaperExecutor::new(
        acct,
        Audit::default(),
        master.clone(),
        clock.clone(),
        Arc::new(cal()),
        cfg(),
        square_off,
    );
    let feed = async |price: &str, s: u32| {
        let t = tick(price, 100_000, s);
        clock.set(t.at);
        ex.on_tick(&t).await
    };
    feed("100", 0).await;
    for (id, qty) in [(1, 100), (2, 50)] {
        let b = intent(id, Side::Buy, qty, OrderKind::Limit(d("100")), Product::Cnc);
        ex.accept(&b).await.unwrap();
    }
    feed("100", 1).await;
    feed("99.95", 2).await;
    assert_eq!(ex.position("ABC", Product::Cnc), 150, "setup");
    master.0.store(50, Ordering::SeqCst); // the freeze cut
    let lines = || lock(&ledger.epochs).last().unwrap().len();
    pad_ledger(&ledger, EXIT_READ_GUARD - 1);
    ex.accept(&exit(3, 50, Product::Cnc)).await.unwrap();
    let out = feed("100", 3).await;
    let filled: Vec<u32> = out.fills.iter().map(|f| f.qty).collect();
    assert_eq!(filled, [50], "the slice before the guard fills whole");
    let held = || ex.position("ABC", Product::Cnc);
    assert_eq!((lines(), held()), (EXIT_READ_GUARD + 1, 100));
    let cash = ex.account.balances().await.unwrap().cash;
    let got = ex.accept(&exit(4, 50, Product::Cnc)).await;
    assert_eq!(got, Err(ExecError::SessionReadBound), "the read-bound rule");
    assert_eq!(ex.working_count(), 0, "book changed");
    assert_eq!(
        ex.account.balances().await.unwrap().cash,
        cash,
        "cash moved"
    );
    feed("100", 4).await;
    assert_eq!(
        (lines(), held()),
        (EXIT_READ_GUARD + 1, 100),
        "nothing written"
    );
    assert!(
        lines() + 2 * MAX_WORKING_ORDERS <= RESTORE_READ_BOUND,
        "restorable"
    );
    let all = ledger.current_epoch().await.unwrap();
    let restored = crate::restore::restore(&all, 1, at(10, 0, 0).date_naive()).unwrap();
    let abc: Vec<_> = (restored.held().iter()).filter(|h| h.0 == "ABC").collect();
    assert_eq!(
        abc,
        [&("ABC".to_owned(), Product::Cnc, 100)],
        "the pool restores"
    );
}

// ---- slice 3i (AC-67, RISK-373-8): the read-bound room at sell accept -------------------------

/// A rig holding a CNC pool and the given MIS pools, with `buys` working CNC buys (limit Rs 1,
/// never filled) and the session padded to exactly `lines` lines.
async fn room_rig(mis: &[&str], buys: usize, lines: usize) -> Rig {
    let mut held = vec![("ABC", Product::Cnc, 500, 1)];
    held.extend(mis.iter().map(|s| (*s, Product::Mis, 5, 1)));
    let r = restored_rig(&held).await;
    tick_at(&r, "100", 1000, 0).await;
    for id in 1..=u128::try_from(buys).unwrap() {
        let kind = OrderKind::Limit(super::d("1"));
        r.ex.accept(&intent(id, Side::Buy, 5, kind, Product::Cnc))
            .await
            .unwrap();
    }
    pad_to(&r, lines);
    r
}

/// Read-bound guard proof: with 999 working orders and two unqueued MIS pools the sell fits at
/// exactly `RESTORE_READ_BOUND - 2 x 1,000 - 2 x 2` lines and not one over; the fitting sell
/// leaves every square-off and every fill bookable, lines stay within the bound and a restore
/// reads the pools. Fails if the reserve (working or unqueued pools) is dropped.
#[tokio::test]
async fn past_read_guard_mis_square_off_still_fits_read_bound() {
    let limit = RESTORE_READ_BOUND - 2 * MAX_WORKING_ORDERS - 2 * 2;
    let over = room_rig(&["ABC", "XYZ"], 999, limit + 1).await;
    let (n, cash) = (cnt(&over), over.ex.account.balances().await.unwrap().cash);
    let audits = lock(&over.audit.rows).len();
    let got = over.ex.accept(&exit(5_001, 100, Product::Cnc)).await;
    assert_eq!(got, Err(ExecError::SessionReadBound), "the read-bound rule");
    assert_eq!((cnt(&over), over.ex.working_count()), (n, 999), "written");
    assert_eq!(lock(&over.audit.rows).len(), audits, "audit row written");
    let after = over.ex.account.balances().await.unwrap().cash;
    assert_eq!(after, cash, "cash moved");
    assert_eq!(over.ex.position("ABC", Product::Cnc), 500, "position moved");

    let r = room_rig(&["ABC", "XYZ"], 999, limit - 1).await;
    r.ex.accept(&exit(5_001, 100, Product::Cnc)).await.unwrap();
    assert_eq!(r.ex.working_count(), MAX_WORKING_ORDERS);
    let run = r.ex.on_clock().await.square_off;
    assert!(run.failed.is_empty(), "square-offs never refused: {run:?}");
    assert_eq!(run.queued.len(), 2, "{run:?}");
    let mut xyz = crate::fill::tests::tick("100", 1_000_000, 1);
    xyz.symbol = "XYZ".into();
    r.clock.set(xyz.at);
    let mut fills = r.ex.on_tick(&xyz).await.fills.len();
    fills += tick_at(&r, "100", 1_000_000, 2).await.fills.len();
    assert!(fills >= 3, "slice sell and both square-offs book: {fills}");
    assert_eq!(r.ex.position("ABC", Product::Mis), 0);
    assert_eq!(r.ex.position("XYZ", Product::Mis), 0);
    assert_eq!(r.ex.position("ABC", Product::Cnc), 400);
    let worst = cnt(&r) + 2 * r.ex.working_count();
    assert!(worst <= RESTORE_READ_BOUND, "lines {worst} past the bound");
    let all = r.ledger.current_epoch().await.unwrap();
    let day = crate::fill::tests::at(10, 0, 0).date_naive();
    let restored = crate::restore::restore(&all, 1, day).unwrap();
    assert!(restored.held().iter().any(|h| h.0 == "ABC"), "CNC restores");
}

/// A queued square-off is already one of the working orders: counting its pool again would
/// refuse here (997 buys + 2 queued square-offs = 999 working; the exact fit is the guard).
#[tokio::test]
async fn read_room_counts_a_queued_square_off_once() {
    use crate::line_cap::EXIT_READ_GUARD;
    let r = room_rig(&["ABC", "XYZ"], 997, SESSION_EXIT_CAP + 1).await;
    let run = r.ex.on_clock().await.square_off;
    assert_eq!(run.queued.len(), 2, "{run:?}");
    assert_eq!(r.ex.working_count(), 999);
    pad_to(&r, EXIT_READ_GUARD);
    assert!(!r.ex.sell_room_short().await, "room for one more sell");
    r.ex.accept(&exit(5_001, 100, Product::Cnc)).await.unwrap();
    assert_eq!(r.ex.working_count(), MAX_WORKING_ORDERS);
}

/// The third term: a working MIS buy reserves a pair more (it may fill and need its own
/// square-off). 998 CNC buys + 1 MIS buy + one unqueued MIS pool: limit is bound - 2,000 - 2 - 2.
#[tokio::test]
async fn read_room_counts_working_mis_buys() {
    let limit = RESTORE_READ_BOUND - 2 * MAX_WORKING_ORDERS - 2 - 2;
    for (lines, fits) in [(limit, true), (limit + 1, false), (limit + 2, false)] {
        let r = room_rig(&["XYZ"], 998, 101).await;
        let kind = OrderKind::Limit(super::d("1"));
        let mis = intent(9_001, Side::Buy, 5, kind, Product::Mis);
        r.ex.accept(&mis).await.unwrap();
        pad_to(&r, lines);
        assert_eq!(r.ex.working_count(), 999);
        let got = r.ex.accept(&exit(9_002, 100, Product::Cnc)).await;
        if fits {
            assert!(got.is_ok(), "{lines}: {got:?}");
        } else {
            assert_eq!(got, Err(ExecError::SessionReadBound), "{lines}");
        }
    }
}

/// Control for the MIS-buy term: the same book with a working CNC buy in place of the MIS buy
/// reserves one pair less, so the sell that the MIS buy refuses (limit + 1) is accepted.
#[tokio::test]
async fn read_room_working_cnc_buy_costs_one_pair_less_than_a_mis_buy() {
    let mis_limit = RESTORE_READ_BOUND - 2 * MAX_WORKING_ORDERS - 2 - 2;
    let r = room_rig(&["XYZ"], 998, 101).await;
    let kind = OrderKind::Limit(super::d("1"));
    r.ex.accept(&intent(9_001, Side::Buy, 5, kind, Product::Cnc))
        .await
        .unwrap();
    pad_to(&r, mis_limit + 1);
    assert_eq!(r.ex.working_count(), 999);
    r.ex.accept(&exit(9_002, 100, Product::Cnc)).await.unwrap();
}

/// Two at once: room for exactly one more sell (two unqueued MIS pools, 998 working buys,
/// lines at the fit of the first sell); of two concurrent sells exactly one is accepted and
/// the other is refused by the read-bound rule, because it counts the first as working.
#[tokio::test]
async fn read_room_two_concurrent_sells_exactly_one_accepted() {
    let first_fit = RESTORE_READ_BOUND - 2 * 999 - 2 * 2;
    assert_eq!(
        first_fit,
        crate::line_cap::EXIT_READ_GUARD,
        "setup arithmetic"
    );
    let r = room_rig(&["ABC", "XYZ"], 998, first_fit).await;
    let (a, b) = (
        exit(7_001, 100, Product::Cnc),
        exit(7_002, 100, Product::Cnc),
    );
    let (ra, rb) = tokio::join!(r.ex.accept(&a), r.ex.accept(&b));
    let refused = |x: &Result<_, ExecError>| matches!(x, Err(ExecError::SessionReadBound));
    assert!(
        refused(&ra) || refused(&rb),
        "the rule that refused: {ra:?} {rb:?}"
    );
    assert!(
        ra.is_ok() ^ rb.is_ok(),
        "exactly one accepted: {ra:?} {rb:?}"
    );
    assert_eq!(r.ex.working_count(), 999);
}

/// An unreadable count: `sell_room_short` is false (nothing known to be short), like the
/// accept guard, which still lets sells through.
#[tokio::test]
async fn read_room_unreadable_count_is_not_short() {
    let u = unreadable_rig().await;
    u.fail.store(true, Ordering::SeqCst);
    assert!(!u.ex.sell_room_short().await);
}

/// `sell_room_short` is the same rule as the accept guard: false while a sell fits, true one
/// over the fit while still below `EXIT_READ_GUARD`; an empty book has room.
#[tokio::test]
async fn sell_room_short_matches_the_accept_guard() {
    let limit = RESTORE_READ_BOUND - 2 * MAX_WORKING_ORDERS - 2 * 2;
    assert!(
        limit < crate::line_cap::EXIT_READ_GUARD,
        "reserve must bind"
    );
    let fit = room_rig(&["ABC", "XYZ"], 999, limit).await;
    assert!(!fit.ex.sell_room_short().await, "fits");
    let past = room_rig(&["ABC", "XYZ"], 999, limit + 1).await;
    assert!(past.ex.sell_room_short().await, "one over, below the guard");
    let none = room_rig(&["ABC", "XYZ"], 0, SESSION_EXIT_CAP + 1).await;
    assert!(!none.ex.sell_room_short().await, "an empty book has room");
}

/// The pure rule at the limit and one over, per reserve term, and at `EXIT_READ_GUARD`.
#[test]
fn sell_fits_read_bound_exact_fit_accepts_and_one_pair_over_refuses() {
    use crate::line_cap::{EXIT_READ_GUARD, ReadReserve, sell_fits_read_bound};
    let rr = |working, unqueued_mis_pools, working_mis_buys| ReadReserve {
        working,
        unqueued_mis_pools,
        working_mis_buys,
    };
    let cases = [
        (rr(1_500, 0, 0), RESTORE_READ_BOUND - 2 * 1_501),
        (rr(0, 2_000, 0), RESTORE_READ_BOUND - 2 - 2 * 2_000),
        (rr(0, 0, 2_000), RESTORE_READ_BOUND - 2 - 2 * 2_000),
        (rr(700, 400, 300), RESTORE_READ_BOUND - 2 * 701 - 800 - 600),
    ];
    for (r, limit) in cases {
        assert!(limit < EXIT_READ_GUARD, "the term must bind, not the guard");
        assert!(sell_fits_read_bound(limit, r), "exact fit {r:?}");
        assert!(!sell_fits_read_bound(limit + 1, r), "one over {r:?}");
        assert!(!sell_fits_read_bound(limit + 2, r), "a pair over {r:?}");
        assert!(sell_fits_read_bound(limit - 1, r), "below {r:?}");
    }
    // each term counts on its own: one more of any moves the limit down by a pair
    let base = rr(1_000, 1_000, 1_000);
    let limit = RESTORE_READ_BOUND - 2 * 1_001 - 2 * 1_000 - 2 * 1_000;
    assert!(sell_fits_read_bound(limit, base));
    for more in [
        rr(1_001, 1_000, 1_000),
        rr(1_000, 1_001, 1_000),
        rr(1_000, 1_000, 1_001),
    ] {
        assert!(!sell_fits_read_bound(limit, more), "{more:?}");
        assert!(sell_fits_read_bound(limit - 2, more), "{more:?}");
    }
    let empty = rr(0, 0, 0);
    assert!(sell_fits_read_bound(EXIT_READ_GUARD, empty));
    assert!(!sell_fits_read_bound(EXIT_READ_GUARD + 1, empty));
    assert!(!sell_fits_read_bound(EXIT_READ_GUARD + 2, empty));
    // a hostile count never panics and never fits
    let max = usize::MAX;
    assert!(!sell_fits_read_bound(max, rr(max, max, max)));
    assert!(!sell_fits_read_bound(0, rr(max, 0, 0)));
}

/// TS-394-1 (fix round; a new test beside the signed `past_read_guard_mis_square_off_still_
/// fits_read_bound`): the read-bound refusal moves nothing else either. Charges paid, ledger
/// entries, funds reserved for working buys and the working sell qty stay; a tick books no fill.
#[tokio::test]
async fn past_read_guard_refusal_moves_no_charge_reserve_or_fill() {
    let limit = RESTORE_READ_BOUND - 2 * MAX_WORKING_ORDERS - 2 * 2;
    let r = room_rig(&["ABC", "XYZ"], 999, limit + 1).await;
    let sold = |r: &Rig| lock(&r.ex.book).working_sell_qty("ABC", Product::Cnc);
    let (before, reserved) = (money(&r).await, r.ex.reserved_for_working_buys());
    assert_eq!(sold(&r), 0, "setup");
    let got = r.ex.accept(&exit(5_001, 100, Product::Cnc)).await;
    assert_eq!(got, Err(ExecError::SessionReadBound), "the read-bound rule");
    assert_eq!(money(&r).await, before, "cash, charges_paid, entries");
    assert_eq!(r.ex.reserved_for_working_buys(), reserved, "funds reserved");
    assert_eq!(sold(&r), 0, "working_sell_qty");
    let out = tick_at(&r, "100", 1_000_000, 1).await;
    assert!(out.fills.is_empty(), "no fill: {out:?}");
    assert_eq!(money(&r).await, before, "nothing booked after the refusal");
}
