//! AC-26 / AC-51 (slice 3b, P17): the line cap and the working-order limit, checked in the
//! `PaperExecutor` accept path. Lines are counted as the active session's `current_epoch` length
//! (opening line included). Refusals match the exact variant and write nothing.
//!
//! The developer adds `mod line_cap;` beside `mod seed;` in `executor.rs` (test module).

use super::{Rig, cnt, intent, line, restored_rig, tick_at};
use crate::executor::*;
use crate::line_cap::{MAX_WORKING_ORDERS, RESTORE_READ_BOUND, SESSION_BUY_CAP, SESSION_EXIT_CAP};
use bazaar_core::ports::{LedgerEntry, LedgerFill};

/// Pads the active session with neutral PAD cnc fills until it holds exactly `lines` lines.
fn pad_to(r: &Rig, lines: usize) {
    let mut g = lock(&r.ledger.epochs);
    let e = g.last_mut().unwrap();
    assert!(e.len() <= lines, "already {} lines", e.len());
    let mut i = 900_000u128;
    while e.len() < lines {
        i += 1;
        let pair = lines - e.len() >= 2;
        let kind = if pair { "buy" } else { "charge" };
        let charge = LedgerEntry {
            ref_id: Some(i),
            ..line(1, "charge", "-0.01")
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
        let limit = intent(2, Side::Buy, 5, OrderKind::Limit(super::d("99")), Product::Mis);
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
    assert_eq!(out.fills.len(), 3, "the order sent earlier is booked: {out:?}");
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
        for (s, p) in [("ABC", Product::Cnc), ("ABC", Product::Mis), ("XYZ", Product::Cnc)] {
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
        intent(id, Side::Buy, 5, OrderKind::Limit(super::d("1")), Product::Cnc)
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
    assert_eq!(r.ex.accept(&low(id)).await, Err(ExecError::WorkingOrderLimit));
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
