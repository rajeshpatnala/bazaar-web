//! F10-slice10 slice 5a3a (tests first): the pipeline actor's outcome command over a temp SQLite
//! file DB built by `cli::compose` (AC-32, AC-81, AC-80 a). The in-memory engine rules are slice
//! 5a2's (`execution/src/fills/tests/outcomes.rs`); this file keeps what needs SQLite or the actor.
//!
//! Names assumed (adjust the test, not the rule):
//! - `Ports::ledger: Arc<dyn FillLedger>` (the paper account); `build_pipeline` opens the engine.
//! - `PipelineHandle::{outcome(OrderOutcome) -> Result<Answer, PipelineError>,
//!   retry_outcomes() -> Result<Vec<(IntentId, Answer)>, PipelineError>,
//!   outcome_alarms() -> Result<Vec<String>, PipelineError>}`, `Answer = Result<OutcomeResult,
//!   OutcomeError>`; `fills::ALARM_OUTCOME_AUDIT_UNSAVED`.
//! - Audit rule codes (tech lead): error name in snake_case (`not_sent`, `pending_full`,
//!   `synthetic_id_has_row`), `overfill_refused`, ledger refusals `ledger_refused:no_position`.
//! - A refusal audit row: kind `outcome_refused`, payload JSON with exactly `order_id` (decimal
//!   string) and `code` (the rule code; `pending_full` for `PendingFull`, which has no alarm of
//!   its own; `overfill_refused` for `Overfill`).
//! - "Refusal" = an `Err` answer. An `Ok(NoOp)` with an alarm (unknown row, no row) writes no audit
//!   row and no order_event (AC-32 a, literal); queried in the list.
//! - Fail-closed open (AC-78 c): an unreadable block read raises `ALARM_LEDGER_REFUSED` and
//!   `ALARM_LEDGER_BLOCK_UNREADABLE`; new buys are refused (5a3b) but outcomes are never gated,
//!   so a sent fill still answers `Applied` (tech lead ruling, 2026-12-20).
//! - `NoPosition` is produced by a reduce-only sell behind a held long the ledger never bought.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unused_async,
    clippy::doc_markdown,
    clippy::too_many_lines,
    clippy::assert_is_empty,
    unreachable_pub
)]

mod outcome_support;

use bazaar_core::ports::{ApprovalDecision, AuditRepo, OrderRepo};
use bazaar_execution::audit::verify_chain;
use bazaar_execution::fills::{
    ALARM_FILL_ON_TERMINAL_ROW, ALARM_LEDGER_BLOCK_UNREADABLE, ALARM_LEDGER_REFUSED,
    ALARM_ORDER_ROW_PENDING, ALARM_OUTCOME_AUDIT_UNSAVED, ALARM_OUTCOME_NO_ORDER_ROW,
    ALARM_OUTCOME_ON_UNKNOWN_ROW, ALARM_OUTCOME_ON_UNSENT_ROW, ALARM_OUTCOME_UNLIKE_ROW,
    ALARM_OVERFILL_REFUSED, ALARM_SYNTHETIC_ID_HAS_ROW, LedgerRefusal,
};
use bazaar_execution::state::OrderState;
use bazaar_execution::types::IntentId;
use bazaar_paper::cost_pool::PaperSessionId;
use bazaar_paper::cost_pool::replay::{PoolKey, replay_pools};
use bazaar_paper::fill::SYNTH_BASE;
use bazaar_risk::types::Side;
use outcome_support::*;
use rust_decimal::Decimal;

type Answer = Result<OutcomeResult, OutcomeError>;

async fn send(h: &bazaar_execution::pipeline::PipelineHandle, o: OrderOutcome) -> Answer {
    h.outcome(o).await.unwrap()
}

/// Each outcome kind moves the row to its state; a PartiallyFilled order's reject, square-off
/// cancel and expiry end Cancelled with its fills kept (never Rejected, never parked).
#[tokio::test]
async fn outcome_command_moves_order_row() {
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    let sends = env.placed().len();
    assert_eq!(
        send(&h, fill(1, 50, "50")).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(state(&store, 1).await, "partially_filled");
    assert_eq!(
        send(&h, fill(1, ORDER_QTY, "50")).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(state(&store, 1).await, "filled");
    assert_eq!(env.placed().len(), sends, "an outcome sends nothing");
    for (kind, partial, want) in [
        (OutcomeKind::Reject, false, "rejected"),
        (OutcomeKind::SquareOffCancel, false, "cancelled"),
        (OutcomeKind::Expiry, false, "cancelled"),
        (OutcomeKind::Reject, true, "cancelled"),
        (OutcomeKind::SquareOffCancel, true, "cancelled"),
        (OutcomeKind::Expiry, true, "cancelled"),
    ] {
        let env = Env::new();
        let (store, h) = sent_order(&env, 2).await;
        let sends = env.placed().len();
        if partial {
            send(&h, fill(2, 50, "50")).await.unwrap();
        }
        assert_eq!(send(&h, plain(2, kind)).await, Ok(OutcomeResult::Applied));
        assert_eq!(env.placed().len(), sends, "{kind:?}: no order sent");
        assert_eq!(state(&store, 2).await, want, "{kind:?} partial={partial}");
        assert_eq!(
            traded_qty(&ledger(&store).await, 2),
            if partial { 50 } else { 0 }
        );
        assert!(h.retry_outcomes().await.unwrap().is_empty(), "never parked");
    }
}

/// Every move is version +1 with one order_event and one audit row; a repeat is a NoOp that
/// changes none of them.
#[tokio::test]
async fn outcome_command_moves_order_row_version_event_audit_counts() {
    for (i, (kind, partial)) in [
        (OutcomeKind::Fill { cumulative_qty: 50 }, false),
        (
            OutcomeKind::Fill {
                cumulative_qty: ORDER_QTY,
            },
            false,
        ),
        (OutcomeKind::Reject, false),
        (OutcomeKind::SquareOffCancel, true),
    ]
    .into_iter()
    .enumerate()
    {
        let env = Env::new();
        let (store, h) = sent_order(&env, 1).await;
        if partial {
            send(&h, fill(1, 50, "50")).await.unwrap();
        }
        let (v0, (e0, a0)) = (version(&store, 1).await, counts(&env).await);
        assert_eq!(
            send(&h, plain(1, kind)).await,
            Ok(OutcomeResult::Applied),
            "case {i}"
        );
        assert_eq!(version(&store, 1).await, v0 + 1, "case {i}");
        assert_eq!(counts(&env).await, (e0 + 1, a0 + 1), "case {i}");
        assert_eq!(
            send(&h, plain(1, kind)).await,
            Ok(OutcomeResult::NoOp),
            "case {i} repeat"
        );
        assert_eq!(version(&store, 1).await, v0 + 1, "case {i}");
        assert_eq!(counts(&env).await, (e0 + 1, a0 + 1), "case {i}");
    }
}

/// Ledger line first, row second: with the row write failing the ledger holds the fill and the
/// row is still `sent`; the retry moves the row and writes no second line.
#[tokio::test]
async fn outcome_command_writes_ledger_line_before_the_row() {
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    let (v0, c0) = (version(&store, 1).await, counts(&env).await);
    fail_row_writes(&env).await;
    assert_eq!(
        send(&h, fill(1, 50, "50")).await,
        Ok(OutcomeResult::Pending)
    );
    assert_eq!(
        traded_qty(&ledger(&store).await, 1),
        50,
        "ledger line first"
    );
    assert_eq!(state(&store, 1).await, "sent");
    heal_row_writes(&env).await;
    assert_eq!(counts(&env).await, c0, "no event or audit row while parked");
    assert!(
        alarms(&h)
            .await
            .contains(&ALARM_ORDER_ROW_PENDING.to_string())
    );
    assert_eq!(
        h.retry_outcomes().await.unwrap(),
        vec![(IntentId(1), Ok(OutcomeResult::Applied))]
    );
    assert_eq!(state(&store, 1).await, "partially_filled");
    assert_eq!(traded_qty(&ledger(&store).await, 1), 50, "no second line");
    assert_eq!(version(&store, 1).await, v0 + 1);
    assert_eq!(counts(&env).await, (c0.0 + 1, c0.1 + 1));
    assert!(
        !alarm_up(&h, ALARM_ORDER_ROW_PENDING).await,
        "empty set, alarm down"
    );
    assert_eq!(send(&h, fill(1, 50, "50")).await, Ok(OutcomeResult::NoOp));
    assert_eq!(counts(&env).await, (c0.0 + 1, c0.1 + 1));
}

/// 50, 150, 200 cumulative book 50, 100, 50; repeats and a late lower cumulative book nothing; an
/// overfill is refused whole (exact variant, alarm by code) and the ledger sums to the order qty.
#[tokio::test]
async fn cumulative_fill_applied_once_on_retry() {
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    let (v0, c0) = (version(&store, 1).await, counts(&env).await);
    assert_eq!(
        send(&h, fill(1, 50, "50")).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(
        send(&h, fill(1, 50, "50")).await,
        Ok(OutcomeResult::NoOp),
        "retry"
    );
    assert_eq!(
        send(&h, fill(1, 150, "50")).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(
        send(&h, fill(1, 100, "50")).await,
        Ok(OutcomeResult::NoOp),
        "late"
    );
    assert_eq!(
        send(&h, fill(1, 150, "50")).await,
        Ok(OutcomeResult::NoOp),
        "dup"
    );
    let qtys: Vec<u32> = trades(&ledger(&store).await, 1)
        .iter()
        .map(|e| e.fill.as_ref().unwrap().qty)
        .collect();
    assert_eq!(qtys, vec![50, 100], "increments, never cumulative");
    assert_eq!(
        send(&h, fill(1, ORDER_QTY + 1, "50")).await,
        Err(OutcomeError::Overfill)
    );
    assert!(alarm_up(&h, ALARM_OVERFILL_REFUSED).await);
    assert_eq!(traded_qty(&ledger(&store).await, 1), 150, "exactly 150");
    assert_eq!(
        send(&h, fill(1, ORDER_QTY, "50")).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(traded_qty(&ledger(&store).await, 1), ORDER_QTY);
    assert_eq!(state(&store, 1).await, "filled");
    assert_eq!(version(&store, 1).await, v0 + 3, "three moves");
    // three events, three move audit rows, one refusal audit row; chain intact
    assert_eq!(counts(&env).await, (c0.0 + 3, c0.1 + 4));
    verify_chain(&AuditRepo::read_all(&store).await.unwrap()).unwrap();
}

/// A terminal state never changes (each kind and a further fill, both for filled and rejected),
/// and an Unknown row is never moved: unchanged row, no event, never parked, alarm by code.
#[tokio::test]
async fn terminal_state_never_changes() {
    for (first, want) in [
        (fill(1, ORDER_QTY, "50"), "filled"),
        (plain(1, OutcomeKind::Reject), "rejected"),
    ] {
        let env = Env::new();
        let (store, h) = sent_order(&env, 1).await;
        send(&h, first).await.unwrap();
        let (before, v, c) = (
            ledger(&store).await,
            version(&store, 1).await,
            counts(&env).await,
        );
        for kind in [
            OutcomeKind::Reject,
            OutcomeKind::SquareOffCancel,
            OutcomeKind::Expiry,
        ] {
            assert_eq!(
                send(&h, plain(1, kind)).await,
                Ok(OutcomeResult::NoOp),
                "{want} {kind:?}"
            );
        }
        // a duplicate fill at or below booked is a NoOp; a fill above it on a closed order is not
        let dup = if want == "filled" {
            fill(1, ORDER_QTY, "50")
        } else {
            fill(1, 0, "50")
        };
        assert_eq!(send(&h, dup).await, Ok(OutcomeResult::NoOp));
        assert_eq!(state(&store, 1).await, want);
        assert_eq!(
            (ledger(&store).await, version(&store, 1).await),
            (before, v)
        );
        assert_eq!(counts(&env).await, c);
    }
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    sql(&env, "UPDATE orders SET state='unknown' WHERE order_id='1'").await;
    let (v, c, l) = (
        version(&store, 1).await,
        counts(&env).await,
        ledger(&store).await,
    );
    for o in [
        fill(1, 50, "50"),
        plain(1, OutcomeKind::Reject),
        plain(1, OutcomeKind::Expiry),
    ] {
        assert_eq!(send(&h, o).await, Ok(OutcomeResult::NoOp));
    }
    assert_eq!(state(&store, 1).await, "unknown");
    assert_eq!(
        (
            version(&store, 1).await,
            counts(&env).await,
            ledger(&store).await
        ),
        (v, c, l)
    );
    assert!(alarm_up(&h, ALARM_OUTCOME_ON_UNKNOWN_ROW).await);
    assert!(h.retry_outcomes().await.unwrap().is_empty(), "never parked");
}

/// The held set is bounded by `pending_outcomes_max` read from config: N entries held with the
/// alarm up, the N+1st refused `PendingFull { max }` before its ledger write (and audited),
/// nothing dropped; no-op and refusal paths still answer first with the set full; once healed
/// every entry lands exactly once and the refused outcome, re-sent, applies once.
#[tokio::test]
async fn pending_set_bounded_alarms_never_drops() {
    let env = Env::new();
    // Built with a max of 3, not the committed value (the loader bound is a 5a1 test).
    let risk = RISK.replace("pending_outcomes_max = 64", "pending_outcomes_max = 3");
    assert_ne!(risk, RISK);
    let (store, mut pipe) = build_with(&env, std::sync::Arc::new(KnownCost), &risk).await;
    pipe.reload().await.unwrap();
    let h = pipe.spawn();
    let max = 3_usize;
    let n = max as u128;
    for id in 1..=n + 2 {
        h.submit(env.intent(id, Side::Buy, ORDER_QTY, false))
            .await
            .unwrap();
        h.decide(IntentId(id), ApprovalDecision::Approve, OWNER)
            .await
            .unwrap();
        env.advance(2);
    }
    send(&h, fill(n + 2, ORDER_QTY, "50")).await.unwrap(); // a filled order, for the no-op case
    fail_row_writes(&env).await;
    assert!(!alarm_up(&h, ALARM_ORDER_ROW_PENDING).await);
    for id in 1..=n {
        assert_eq!(
            send(&h, fill(id, 10, "50")).await,
            Ok(OutcomeResult::Pending)
        );
    }
    assert!(alarm_up(&h, ALARM_ORDER_ROW_PENDING).await);
    let l = ledger(&store).await;
    assert_eq!(
        send(&h, fill(n + 1, 10, "50")).await,
        Err(OutcomeError::PendingFull { max })
    );
    assert_eq!(
        ledger(&store).await,
        l,
        "pending_full_moves_no_money: no orphan ledger line"
    );
    assert_eq!(state(&store, n + 1).await, "sent");
    assert!(
        refusal_audits(&store)
            .await
            .contains(&((n + 1).to_string(), "pending_full".into()))
    );
    // full_set_does_not_block_noop_paths: each answers first and takes no slot
    assert_eq!(
        send(&h, fill(n + 2, ORDER_QTY, "50")).await,
        Ok(OutcomeResult::NoOp)
    );
    assert_eq!(
        send(&h, plain(n + 2, OutcomeKind::Reject)).await,
        Ok(OutcomeResult::NoOp)
    );
    let mut synth = plain(SYNTH_BASE | 3, OutcomeKind::SquareOffCancel);
    synth.synthetic_square_off = true;
    assert_eq!(send(&h, synth).await, Ok(OutcomeResult::NoOp));
    assert_eq!(send(&h, fill(9999, 5, "50")).await, Ok(OutcomeResult::NoOp));
    assert!(alarm_up(&h, ALARM_OUTCOME_NO_ORDER_ROW).await);
    assert_eq!(ledger(&store).await, l);
    // still failing: a retry answers none and drops none
    assert!(h.retry_outcomes().await.unwrap().is_empty());
    heal_row_writes(&env).await;
    let landed = h.retry_outcomes().await.unwrap();
    assert_eq!(landed.len(), max, "every parked entry landed, none dropped");
    assert!(landed.iter().all(|(_, a)| *a == Ok(OutcomeResult::Applied)));
    // AC-75: the alarm stays up while any mark is set (order n+1 is still marked)
    assert!(alarm_up(&h, ALARM_ORDER_ROW_PENDING).await);
    for id in 1..=n {
        assert_eq!(state(&store, id).await, "partially_filled");
        assert_eq!(
            traded_qty(&ledger(&store).await, id),
            10,
            "one line per entry"
        );
    }
    assert_eq!(
        send(&h, fill(n + 1, 10, "50")).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(
        traded_qty(&ledger(&store).await, n + 1),
        10,
        "its increment, once"
    );
    assert!(
        !alarm_up(&h, ALARM_ORDER_ROW_PENDING).await,
        "every mark cleared"
    );
}

/// Row write times out (the DB is write-locked): the fill is held, the retry lands the row once
/// (one line, version +1, one event, one audit row), a second retry and a duplicate add nothing,
/// and an overfill attempt on top leaves the ledger at the order qty at most.
#[tokio::test]
async fn timed_out_row_write_lands_once() {
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    let (v0, c0) = (version(&store, 1).await, counts(&env).await);
    let c = sqlx::sqlite::SqliteConnectOptions::new().filename(&env.path);
    let mut c = sqlx::ConnectOptions::connect(&c).await.unwrap();
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut c)
        .await
        .unwrap();
    assert_eq!(
        send(&h, fill(1, 50, "50")).await,
        Ok(OutcomeResult::Pending),
        "timed out, held"
    );
    assert!(alarm_up(&h, ALARM_ORDER_ROW_PENDING).await);
    sqlx::query("COMMIT").execute(&mut c).await.unwrap();
    assert_eq!(
        (state(&store, 1).await.as_str(), counts(&env).await),
        ("sent", c0)
    );
    let landed = h.retry_outcomes().await.unwrap();
    assert_eq!(landed, vec![(IntentId(1), Ok(OutcomeResult::Applied))]);
    assert_eq!(traded_qty(&ledger(&store).await, 1), 50);
    assert_eq!(version(&store, 1).await, v0 + 1);
    assert_eq!(counts(&env).await, (c0.0 + 1, c0.1 + 1));
    assert!(
        h.retry_outcomes().await.unwrap().is_empty(),
        "second retry: nothing"
    );
    assert_eq!(
        send(&h, fill(1, 50, "50")).await,
        Ok(OutcomeResult::NoOp),
        "duplicate"
    );
    assert_eq!(
        send(&h, fill(1, ORDER_QTY + 50, "50")).await,
        Err(OutcomeError::Overfill)
    );
    assert_eq!(traded_qty(&ledger(&store).await, 1), 50);
    assert!(!alarm_up(&h, ALARM_ORDER_ROW_PENDING).await);
}

/// A flagged square-off id writes no row and no line and raises nothing, also at and above
/// paper's `SYNTH_BASE`; an UNFLAGGED outcome whose id has no row writes nothing and raises
/// `ALARM_OUTCOME_NO_ORDER_ROW`, at any id (the id alone never marks a square-off).
#[tokio::test]
async fn synthetic_square_off_id_writes_no_row() {
    let (store, h, _) = boot(&Env::new()).await;
    let before = ledger(&store).await;
    for id in [SYNTH_BASE, SYNTH_BASE | 7, u128::MAX] {
        for kind in [
            OutcomeKind::Fill { cumulative_qty: 5 },
            OutcomeKind::SquareOffCancel,
        ] {
            let mut o = plain(id, kind);
            o.synthetic_square_off = true;
            assert_eq!(send(&h, o).await, Ok(OutcomeResult::NoOp));
        }
        assert!(OrderRepo::get(&store, id).await.unwrap().is_none());
    }
    assert!(
        !alarm_up(&h, ALARM_OUTCOME_NO_ORDER_ROW).await,
        "flagged: expected, no alarm"
    );
    for id in [SYNTH_BASE, SYNTH_BASE | 7, SYNTH_BASE - 1, 777] {
        assert_eq!(send(&h, fill(id, 5, "50")).await, Ok(OutcomeResult::NoOp));
        assert!(OrderRepo::get(&store, id).await.unwrap().is_none());
    }
    assert!(alarm_up(&h, ALARM_OUTCOME_NO_ORDER_ROW).await);
    assert!(
        h.retry_outcomes().await.unwrap().is_empty(),
        "skipped, never parked"
    );
    assert_eq!(ledger(&store).await, before);
}

/// Each refusal (NotSent for pending_approval, approved, declined; SyntheticIdHasRow; Overfill)
/// answers its exact variant, raises its alarm by code, writes no ledger line, moves no row,
/// version or order_event, is never parked, and writes exactly one audit row naming the order id
/// and the rule code only; error text and alarms carry ids and states, never price or qty.
#[tokio::test]
async fn outcome_refusal_is_audited_with_its_rule() {
    let env = Env::new();
    let (store, h, _) = boot(&env).await;
    h.submit(env.intent(1, Side::Buy, ORDER_QTY, false))
        .await
        .unwrap(); // pending_approval
    h.submit(env.intent(2, Side::Buy, ORDER_QTY, false))
        .await
        .unwrap();
    h.decide(IntentId(2), ApprovalDecision::Approve, OWNER)
        .await
        .unwrap();
    sql(
        &env,
        "UPDATE orders SET state='approved' WHERE order_id='2'",
    )
    .await;
    h.submit(env.intent(3, Side::Buy, ORDER_QTY, false))
        .await
        .unwrap();
    h.decide(IntentId(3), ApprovalDecision::Decline, OWNER)
        .await
        .unwrap();
    let (store4, h4) = (store.clone(), &h);
    h4.submit(env.intent(4, Side::Buy, ORDER_QTY, false))
        .await
        .unwrap();
    env.advance(2);
    h4.decide(IntentId(4), ApprovalDecision::Approve, OWNER)
        .await
        .unwrap();
    // 5: a sent buy; 6: a buy cancelled by square-off; 7: a reduce-only sell behind a held long
    // that the paper ledger never bought (the fake's way to a NoPosition refusal).
    for id in [5, 6] {
        h.submit(env.intent(id, Side::Buy, ORDER_QTY, false))
            .await
            .unwrap();
        env.advance(2);
        h.decide(IntentId(id), ApprovalDecision::Approve, OWNER)
            .await
            .unwrap();
    }
    send(&h, plain(6, OutcomeKind::SquareOffCancel))
        .await
        .unwrap();
    env.held.0.lock().unwrap().push(long(ORDER_QTY));
    h.submit(env.intent(7, Side::Sell, ORDER_QTY, true))
        .await
        .unwrap();
    h.decide(IntentId(7), ApprovalDecision::Approve, OWNER)
        .await
        .unwrap();
    let mut unlike = fill(5, 10, "73.31");
    unlike.is_buy = false;
    let mut sell = fill(7, 10, "73.31");
    sell.is_buy = false;
    let mut synth = fill(4, 10, "73.31");
    synth.synthetic_square_off = true;
    let unsent = |s: &str| OutcomeError::NotSent {
        state: OrderState::from_label(s).unwrap(),
    };
    let cases = [
        (
            fill(1, 137, "73.31"),
            unsent("pending_approval"),
            ALARM_OUTCOME_ON_UNSENT_ROW,
            "not_sent",
        ),
        (
            fill(2, 137, "73.31"),
            unsent("approved"),
            ALARM_OUTCOME_ON_UNSENT_ROW,
            "not_sent",
        ),
        (
            plain(3, OutcomeKind::Reject),
            unsent("declined"),
            ALARM_OUTCOME_ON_UNSENT_ROW,
            "not_sent",
        ),
        (
            synth,
            OutcomeError::SyntheticIdHasRow { id: 4 },
            ALARM_SYNTHETIC_ID_HAS_ROW,
            "synthetic_id_has_row",
        ),
        (
            fill(4, ORDER_QTY + 137, "73.31"),
            OutcomeError::Overfill,
            ALARM_OVERFILL_REFUSED,
            "overfill_refused",
        ),
        (
            unlike,
            OutcomeError::OutcomeUnlikeRow { id: 5 },
            ALARM_OUTCOME_UNLIKE_ROW,
            "outcome_unlike_row",
        ),
        (
            fill(6, 10, "73.31"),
            OutcomeError::FillOnTerminalRow {
                state: OrderState::Cancelled,
            },
            ALARM_FILL_ON_TERMINAL_ROW,
            "fill_on_terminal_row",
        ),
        (
            sell,
            OutcomeError::LedgerRefused {
                rule: LedgerRefusal::NoPosition,
            },
            ALARM_LEDGER_REFUSED,
            "ledger_refused:no_position",
        ),
    ];
    let mut audits = 0;
    for (o, err, code, rule) in cases {
        let id = o.intent_id.0;
        let (l, v, c) = (
            ledger(&store4).await,
            version(&store4, id).await,
            counts(&env).await,
        );
        assert_eq!(send(&h, o).await, Err(err), "{code}");
        assert!(alarm_up(&h, code).await, "{code} up");
        assert_eq!(
            (ledger(&store4).await, version(&store4, id).await),
            (l, v),
            "{code}"
        );
        assert_eq!(
            counts(&env).await,
            (c.0, c.1 + 1),
            "{code}: one audit row, no event"
        );
        audits += 1;
        let rows = refusal_audits(&store4).await;
        assert_eq!(rows.len(), audits);
        assert_eq!(rows.last().unwrap(), &(id.to_string(), rule.to_string()));
        assert!(!err.to_string().contains("73.31") && !err.to_string().contains("137"));
    }
    assert_eq!(state(&store4, 1).await, "pending_approval");
    assert_eq!(state(&store4, 4).await, "sent");
    assert!(h.retry_outcomes().await.unwrap().is_empty(), "never parked");
    for a in alarms(&h).await {
        assert!(
            a.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
            "code only: {a}"
        );
    }
    verify_chain(&AuditRepo::read_all(&store).await.unwrap()).unwrap();
}

/// A refusal found by `retry_outcomes` is audited with its own order id and rule: the second
/// entry (an older-session fill queued behind a held one) is refused `StaleEpoch` when the row
/// write heals; the first lands; ledger and row hold only the first.
#[tokio::test]
async fn retry_refusal_is_audited_with_its_id() {
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    fail_row_writes(&env).await;
    assert_eq!(
        send(&h, fill(1, 10, "50")).await,
        Ok(OutcomeResult::Pending)
    );
    let mut stale = fill(1, 20, "50");
    stale.send_epoch = EPOCH - 1;
    assert_eq!(send(&h, stale).await, Ok(OutcomeResult::Pending));
    heal_row_writes(&env).await;
    let landed = h.retry_outcomes().await.unwrap();
    assert_eq!(
        landed,
        vec![
            (IntentId(1), Ok(OutcomeResult::Applied)),
            (
                IntentId(1),
                Err(OutcomeError::LedgerRefused {
                    rule: LedgerRefusal::StaleEpoch
                })
            ),
        ]
    );
    assert_eq!(
        refusal_audits(&store).await,
        vec![("1".to_string(), "ledger_refused:stale_epoch".to_string())]
    );
    assert!(alarm_up(&h, ALARM_LEDGER_REFUSED).await);
    assert_eq!(traded_qty(&ledger(&store).await, 1), 10);
    assert_eq!(state(&store, 1).await, "partially_filled");
}

/// `outcome_alarms()` is the snapshot by code: empty on a fresh pipeline, exactly the raised
/// codes afterwards (no counts, no text), and it keeps a sticky code after the cause is gone.
#[tokio::test]
async fn outcome_alarms_snapshot_lists_codes_exactly() {
    let env = Env::new();
    let (_store, h, _) = boot(&env).await;
    assert_eq!(h.outcome_alarms().await.unwrap(), Vec::<String>::new());
    h.submit(env.intent(1, Side::Buy, ORDER_QTY, false))
        .await
        .unwrap();
    assert_eq!(
        send(&h, fill(1, 5, "50")).await,
        Err(OutcomeError::NotSent {
            state: OrderState::PendingApproval
        })
    );
    assert_eq!(
        h.outcome_alarms().await.unwrap(),
        vec![ALARM_OUTCOME_ON_UNSENT_ROW.to_string()]
    );
    assert_eq!(send(&h, fill(9, 5, "50")).await, Ok(OutcomeResult::NoOp));
    let mut codes = h.outcome_alarms().await.unwrap();
    codes.sort();
    assert_eq!(
        codes,
        // AC-87: a missing order row also raises the ledger block.
        vec![
            ALARM_LEDGER_REFUSED.to_string(),
            ALARM_OUTCOME_NO_ORDER_ROW.to_string(),
            ALARM_OUTCOME_ON_UNSENT_ROW.to_string()
        ]
    );
}

/// A flagged outcome whose id has a row is refused (not applied as a fill, not skipped): no
/// ledger line, row untouched, never parked.
#[tokio::test]
async fn synthetic_flag_cannot_bypass_a_real_row() {
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    let (l, v) = (ledger(&store).await, version(&store, 1).await);
    let mut o = fill(1, 50, "50");
    o.synthetic_square_off = true;
    assert_eq!(
        send(&h, o).await,
        Err(OutcomeError::SyntheticIdHasRow { id: 1 })
    );
    assert!(alarm_up(&h, ALARM_SYNTHETIC_ID_HAS_ROW).await);
    assert_eq!((ledger(&store).await, version(&store, 1).await), (l, v));
    assert_eq!(state(&store, 1).await, "sent");
    assert!(h.retry_outcomes().await.unwrap().is_empty());
}

/// An audit write that fails, and one that passes `io`, leave the answer unchanged and raise the
/// sticky `ALARM_OUTCOME_AUDIT_UNSAVED`; a later successful audit does not clear it.
#[tokio::test]
async fn refusal_audit_failure_keeps_the_answer_and_alarms() {
    let env = Env::new();
    let (store, h, _) = boot(&env).await;
    for id in 1..=3 {
        h.submit(env.intent(id, Side::Buy, ORDER_QTY, false))
            .await
            .unwrap();
    }
    let want = Err(OutcomeError::NotSent {
        state: OrderState::PendingApproval,
    });
    assert!(!alarm_up(&h, ALARM_OUTCOME_AUDIT_UNSAVED).await);
    fail_refusal_audits(&env).await;
    assert_eq!(send(&h, fill(1, 5, "50")).await, want, "write fails");
    assert!(alarm_up(&h, ALARM_OUTCOME_AUDIT_UNSAVED).await);
    assert!(refusal_audits(&store).await.is_empty());
    heal_refusal_audits(&env).await;
    let c = sqlx::sqlite::SqliteConnectOptions::new().filename(&env.path);
    let mut c = sqlx::ConnectOptions::connect(&c).await.unwrap();
    sqlx::query("BEGIN IMMEDIATE")
        .execute(&mut c)
        .await
        .unwrap();
    assert_eq!(send(&h, fill(2, 5, "50")).await, want, "write passes io");
    sqlx::query("COMMIT").execute(&mut c).await.unwrap();
    assert_eq!(send(&h, fill(3, 5, "50")).await, want, "healthy again");
    assert_eq!(
        refusal_audits(&store).await.len(),
        1,
        "only the healthy one is stored"
    );
    assert!(alarm_up(&h, ALARM_OUTCOME_AUDIT_UNSAVED).await, "sticky");
    assert_eq!(traded_qty(&ledger(&store).await, 1), 0);
}

/// A fill books every field of its line: qty (the increment), price, side, product, epoch, and
/// the amount and the charge; the replay of the stored lines gives the pool the sum.
#[tokio::test]
async fn booked_fill_round_trips_into_pool() {
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    send(&h, fill(1, 50, "50.05")).await.unwrap();
    send(&h, fill(1, 150, "51.10")).await.unwrap();
    // A reduce-only sell of 40 at 52.25 behind the 150 bought: credit exactly +2090.00, its own
    // charge line, and the side comes from the order row in SQLite.
    env.held.0.lock().unwrap().push(long(150));
    h.submit(env.intent(2, Side::Sell, 40, true)).await.unwrap();
    h.decide(IntentId(2), ApprovalDecision::Approve, OWNER)
        .await
        .unwrap();
    let row = OrderRepo::get(&store, 2).await.unwrap().unwrap();
    assert!(
        row.payload.to_lowercase().contains("sell"),
        "{}",
        row.payload
    );
    let mut sell = fill(2, 40, "52.25");
    sell.is_buy = false;
    assert_eq!(send(&h, sell).await, Ok(OutcomeResult::Applied));
    let lines = ledger(&store).await;
    let s = trades(&lines, 2);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].kind, "sell");
    assert_eq!(s[0].amount, d("2090.00"));
    assert_eq!(s[0].epoch, EPOCH);
    let f = s[0].fill.as_ref().unwrap();
    assert_eq!(
        (f.symbol.as_str(), f.qty, f.product.as_str()),
        ("ABC", 40, "mis")
    );
    let sell_charges: Vec<_> = lines
        .iter()
        .filter(|e| e.ref_id == Some(2) && e.kind == "charge")
        .collect();
    assert_eq!(sell_charges.len(), 1);
    assert_eq!(sell_charges[0].amount, -Decimal::ONE);
    let t = trades(&lines, 1);
    assert_eq!(t.len(), 2);
    for (e, qty, price) in [(t[0], 50u32, "50.05"), (t[1], 100, "51.10")] {
        let f = e.fill.as_ref().unwrap();
        assert_eq!(e.kind, "buy");
        assert_eq!(
            (f.symbol.as_str(), f.qty, f.product.as_str()),
            ("ABC", qty, "mis")
        );
        assert_eq!(e.epoch, EPOCH, "sent under the first session");
        assert_eq!(
            e.amount,
            -(d(price) * Decimal::from(qty)),
            "qty x price exactly"
        );
    }
    let charges: Vec<_> = lines
        .iter()
        .filter(|e| e.ref_id == Some(1) && e.kind == "charge")
        .collect();
    assert_eq!(charges.len(), 2);
    assert!(
        charges
            .iter()
            .all(|c| c.amount == -Decimal::ONE && c.epoch == EPOCH)
    );
    let pools = replay_pools(
        lines.iter().map(bazaar_paper::account::replay_line),
        t0().date_naive(),
    )
    .unwrap();
    let key = PoolKey {
        session: PaperSessionId::new(1).unwrap(),
        symbol: "ABC".into(),
        product: bazaar_execution::types::Product::Mis,
    };
    assert_eq!(pools.pools[&key].qty(), 110, "150 bought less 40 sold");
}

/// Fail closed means new buys are refused (AC-77, 5a3b); outcomes are never gated. A fill on an
/// already-sent order books and answers exactly `Applied` (a) after a failed block read at open,
/// with both alarms up, and (b) with the kill switch engaged.
#[tokio::test]
async fn sent_fill_books_while_buys_are_blocked() {
    // (a) the block read fails at build; the order was sent before the restart.
    let env = Env::new();
    let (store, h) = sent_order(&env, 1).await;
    drop(h);
    drop(store);
    sql(
        &env,
        "ALTER TABLE ledger_block_events RENAME TO ledger_block_gone",
    )
    .await;
    let (store, mut pipe) = build(&env, std::sync::Arc::new(KnownCost)).await;
    pipe.reload().await.unwrap();
    let h = pipe.spawn();
    let codes = alarms(&h).await;
    assert!(codes.contains(&ALARM_LEDGER_REFUSED.to_string()));
    assert!(codes.contains(&ALARM_LEDGER_BLOCK_UNREADABLE.to_string()));
    assert_eq!(
        send(&h, fill(1, 50, "50")).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(traded_qty(&ledger(&store).await, 1), 50);
    assert_eq!(state(&store, 1).await, "partially_filled");
    let codes = alarms(&h).await;
    assert!(codes.contains(&ALARM_LEDGER_REFUSED.to_string()));
    assert!(codes.contains(&ALARM_LEDGER_BLOCK_UNREADABLE.to_string()));
    // (b) the kill switch is engaged.
    let env = Env::new();
    let (store, h) = sent_order(&env, 2).await;
    h.set_kill_switch(true, OWNER, "test").await.unwrap();
    assert_eq!(
        send(&h, fill(2, 50, "50")).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(traded_qty(&ledger(&store).await, 2), 50);
    assert_eq!(state(&store, 2).await, "partially_filled");
    assert!(h.kill_switch_latched(), "still engaged after the fill");
}

// ---- source scans -------------------------------------------------------------------------

fn crate_src(rel: &str) -> String {
    std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join(rel),
    )
    .unwrap()
}

/// Production lines of a source (`cfg(test)` tail and comments dropped), spaces removed.
fn code_lines(src: &str) -> String {
    let prod = src.split("#[cfg(test)]").next().unwrap();
    prod.lines()
        .map(|l| {
            l.split("//")
                .next()
                .unwrap()
                .split_whitespace()
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `.outcome(` calls with an argument in `code_lines` text; the `row.outcome()` accessor is none.
fn outcome_call_hits(code: &str) -> usize {
    code.match_indices(".outcome(")
        .filter(|(i, m)| !code[i + m.len()..].trim_start().starts_with(')'))
        .count()
}

fn lowering_hits(src: &str) -> Vec<&'static str> {
    let code = code_lines(src);
    [
        "alarms.clear",
        "alarms.remove",
        "alarms.retain",
        "alarms.pop_",
        "alarms.take",
        "alarms.drain",
        "alarms.truncate",
        "alarms.split_off",
        "alarms.extract_if",
        "self.alarms=",
        "*self=",
        "mem::take(&mutself",
        "mem::replace(&mutself",
        "mem::swap(&mutself",
    ]
    .into_iter()
    .filter(|t| code.contains(t))
    .collect()
}

/// The one permitted lowering, as `code_lines` writes it (spaces removed).
const RELEASE_LOWERING: &str = "self.alarms.remove(ALARM_LEDGER_REFUSED)";

/// True when `code` (as `code_lines` writes it) has exactly one lowering line and it sits inside
/// `fn release`, before the next fn item.
fn lowering_position_ok(code: &str) -> bool {
    if code.matches(RELEASE_LOWERING).count() != 1 {
        return false;
    }
    let at = code.find(RELEASE_LOWERING).unwrap();
    let Some(fn_at) = code.find("fnrelease(") else {
        return false;
    };
    if fn_at >= at {
        return false;
    }
    let next = ["\npub(crate)", "\nfn", "\nasyncfn", "\npubfn"]
        .iter()
        .filter_map(|m| code[fn_at..].find(m))
        .min()
        .map_or(code.len(), |i| fn_at + i);
    at < next
}

/// RG T11: in production code of every `crates/execution/src` file, the owner constant and a block
/// `.release(` call appear only inside `fn release` of `outcomes.rs`. The actor's
/// `outcomes.release(` is exempt, and so are the kill-switch releases, by their exact 2-argument
/// shape on one line, pinned per file in `KILL_RELEASES`. `files` is `(rel path, code_lines text)`;
/// true when the rule holds and the scan saw both needles (not vacuous).
const KILL_RELEASES: [(&str, usize); 2] = [
    ("execution/src/pipeline.rs", 2),
    ("execution/src/killswitch.rs", 1),
];

/// True when the call starting at `rest` (just after `.release(`) closes on the same line with
/// exactly two arguments, like `(typed,actor)`.
fn two_arg_call(rest: &str) -> bool {
    let Some(close) = rest.find(')') else {
        return false;
    };
    let args = &rest[..close];
    !args.contains('(') && args.matches(',').count() == 1 && !args.ends_with(',')
}

fn release_needles_only_in_release(files: &[(String, String)]) -> bool {
    let (mut calls, mut consts) = (0, 0);
    for (name, code) in files {
        let span = if name.ends_with("outcomes.rs") {
            code.find("fnrelease(").map(|a| {
                let next = ["\npub(crate)", "\nfn", "\nasyncfn", "\npubfn"]
                    .iter()
                    .filter_map(|m| code[a..].find(m))
                    .min()
                    .map_or(code.len(), |i| a + i);
                (a, next)
            })
        } else {
            None
        };
        let mut kill = 0;
        let mut from = 0;
        for line in code.split('\n') {
            let at = from;
            from += line.len() + 1;
            if line.starts_with("use") || line.starts_with("pubuse") {
                continue;
            }
            for (needle, n) in [
                (".release(", &mut calls),
                ("LEDGER_BLOCK_RELEASE_ACTOR", &mut consts),
            ] {
                for (i, _) in line.match_indices(needle) {
                    if needle == ".release(" {
                        if line[..i].ends_with("outcomes") {
                            continue;
                        }
                        if two_arg_call(&line[i + needle.len()..]) {
                            kill += 1;
                            continue;
                        }
                    }
                    *n += 1;
                    if !span.is_some_and(|(a, b)| a <= at + i && at + i < b) {
                        return false;
                    }
                }
            }
        }
        let allowed = KILL_RELEASES
            .iter()
            .find(|(f, _)| name.ends_with(f))
            .map_or(0, |(_, c)| *c);
        if kill != allowed {
            return false;
        }
    }
    calls >= 1 && consts >= 1
}

/// Every production `.rs` file under `crates/execution/src` (test directories skipped).
fn execution_files() -> Vec<(String, String)> {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n != "tests") {
                    walk(&path, out);
                }
            } else if path.extension().is_some_and(|x| x == "rs") {
                out.push(path);
            }
        }
    }
    let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../execution/src");
    let mut paths = Vec::new();
    walk(&base, &mut paths);
    paths.sort();
    paths
        .iter()
        .map(|p| {
            let rel = format!(
                "execution/src/{}",
                p.strip_prefix(&base).unwrap().to_string_lossy()
            );
            (rel.clone(), code_lines(&crate_src(&rel)))
        })
        .collect()
}

#[test]
fn ac80_release_call_and_owner_constant_only_inside_fn_release() {
    let real = execution_files();
    assert!(real.len() >= 15, "walked every file: {}", real.len());
    assert!(
        release_needles_only_in_release(&real),
        "the real engine passes"
    );
    let pos = |suffix: &str| real.iter().position(|(n, _)| n.ends_with(suffix)).unwrap();
    // Planted copies must fail: a 6-argument block release in `apply`, in another module, a stray
    // owner constant outside `fn release`, a third kill-switch-shaped call in the pipeline, a
    // kill-shaped call in a module with none, and a multi-line call.
    for (suffix, plant) in [
        (
            "fills/outcomes.rs",
            "\nfnapply_x(){self.block.release(LEDGER_BLOCK_RELEASE_ACTOR,r,1,2,&d,chain_hash);}",
        ),
        ("guarded.rs", "\nfnx(){block.release(a,b,1,2,&d,c);}"),
        ("lib.rs", "\nfnx(){letw=LEDGER_BLOCK_RELEASE_ACTOR;}"),
        ("sink.rs", "\nfnx(){self.store.release(a,b,1,2,&d,c);}"),
        ("pipeline.rs", "\nfnx(){k.release(typed,actor);}"),
        ("approval.rs", "\nfnx(){k.release(typed,actor);}"),
        (
            "breaker.rs",
            "\nfnx(){self.block\n.release(\na,b,1,2,&d,c);}",
        ),
    ] {
        let mut mutated = real.clone();
        let i = pos(suffix);
        mutated[i].1.push_str(plant);
        assert!(
            !release_needles_only_in_release(&mutated),
            "planted in {suffix}"
        );
    }
    // A removed kill-switch call also fails (the count is pinned exactly).
    let mut fewer = real.clone();
    let i = pos("pipeline.rs");
    fewer[i].1 = fewer[i].1.replacen(".release(&text,&actor)", ".other()", 1);
    assert!(!release_needles_only_in_release(&fewer));
    // Removing the real call leaves nothing to scan: the check is not vacuous.
    let mut empty = real.clone();
    let i = pos("fills/outcomes.rs");
    empty[i].1 = empty[i].1.replace(".release(", ".other(");
    assert!(!release_needles_only_in_release(&empty));
}

/// AC-80 (a) narrowed by AC-82: the only lowering path of an alarm is the owner's release, which
/// removes `ALARM_LEDGER_REFUSED` inside `fn release`; any other lowering, or a second use of the
/// allowed line, fails. The scan cannot pass vacuously.
#[test]
fn ac80_alarms_lowered_only_by_release_event() {
    let src = crate_src("execution/src/fills/outcomes.rs");
    let code = code_lines(&src);
    assert!(
        code.contains("self.alarms.insert"),
        "the scan reads the engine"
    );
    assert!(
        lowering_position_ok(&code),
        "the real engine passes the scan"
    );
    // Mutated copies must fail the scan (the check is not vacuous).
    let moved = code.replacen(RELEASE_LOWERING, "ok", 1)
        + "\nfnsomething_else(){"
        + RELEASE_LOWERING
        + ";}";
    assert!(
        !lowering_position_ok(&moved),
        "the allowed remove moved into another fn must fail"
    );
    let doubled = format!("{code}\n{RELEASE_LOWERING};");
    assert!(
        !lowering_position_ok(&doubled),
        "a second identical remove must fail"
    );
    assert!(
        !lowering_position_ok(&code.replacen(RELEASE_LOWERING, "ok", 1)),
        "no remove at all must fail"
    );
    // Everything else is still a hit; the allowed line alone is not.
    assert_eq!(
        lowering_hits(&src.replace(RELEASE_LOWERING, "ok")),
        Vec::<&str>::new()
    );
    for planted in [
        "self.alarms.clear();",
        "self . alarms . retain(|_| false);",
        "self.alarms = BTreeSet::new();",
        "*self = Self::fresh();",
        "let a = std::mem::take(&mut self.alarms);",
        "self.alarms.remove(ALARM_OUTCOME_AUDIT_UNSAVED);",
        "self.alarms.remove(X);",
        "self.alarms.pop_first();",
        "self.alarms.take(X);",
        "self.alarms.drain(..);",
        "self.alarms.truncate(0);",
        "let x = self.alarms.split_off(&Y);",
        "self.alarms.extract_if(|_| true);",
    ] {
        assert!(
            !lowering_hits(&format!("fn f(){{\n{planted}\n}}")).is_empty(),
            "{planted}"
        );
    }
    assert!(lowering_hits("// self.alarms.clear();\nfn f(){}").is_empty());
    // The struct doc no longer points at a later slice; it names the owner's release.
    let head = src.split("pub(crate) struct Outcomes").next().unwrap();
    assert!(
        head.contains("release") && !head.contains("slice 5a3"),
        "the Outcomes doc names the owner's release"
    );
    // The release is reached only through the handle method, inside the actor.
    let pipeline = code_lines(&crate_src("execution/src/pipeline.rs"));
    let handle = pipeline
        .split("implPipelineHandle")
        .nth(1)
        .unwrap()
        .split("\n}\n")
        .next()
        .unwrap();
    assert!(handle.contains("release_ledger_block("), "handle method");
    assert!(!handle.contains("outcomes.release("), "handle only sends");
    assert!(pipeline.contains("outcomes.release("), "the actor calls it");
}

/// L6: only the pipeline actor calls the engine; the handle methods only send commands, no other
/// production file names `Outcomes`, the module is private, and the dead-code allowance is gone.
#[test]
fn outcome_writer_is_actor_only() {
    // RISK-411-2: the call is matched by its argument, not its receiver; planted lines test it.
    for (line, hits) in [
        ("handle.outcome(o)", 1),
        ("state.pipeline.outcome(body)", 1),
        ("p.outcome(\n    x,\n)", 1),
        ("row.outcome()", 0),
        ("let outcome = match row.outcome( ) {", 0),
    ] {
        assert_eq!(outcome_call_hits(&code_lines(line)), hits, "{line}");
    }
    let pipeline = crate_src("execution/src/pipeline.rs");
    let prod = code_lines(&pipeline);
    let handle = prod
        .split("implPipelineHandle")
        .nth(1)
        .unwrap()
        .split("\n}\n")
        .next()
        .unwrap();
    assert!(!handle.contains("outcomes.apply") && !handle.contains("outcomes.retry"));
    assert!(
        prod.contains("outcomes.apply(") && prod.contains("outcomes.retry("),
        "actor calls them"
    );
    let fills = code_lines(&crate_src("execution/src/fills.rs"));
    assert!(fills.contains("modoutcomes;") && !fills.contains("pubmodoutcomes"));
    assert!(
        !fills.contains("expect(dead_code)"),
        "AC-81 e: allowance removed"
    );
    for rel in [
        "cli/src/compose.rs",
        "server/src/runtime.rs",
        "paper/src/account.rs",
        "execution/src/executor.rs",
    ] {
        let c = code_lines(&crate_src(rel));
        assert!(
            !c.contains(".apply(outcome")
                && !c.contains("outcomes.apply")
                && !c.contains("outcomes.retry"),
            "{rel}"
        );
    }
    // apply and retry stay crate-private, and nothing in server or cli calls the handle commands
    // yet (the route and the timer arrive in later slices).
    let engine = code_lines(&crate_src("execution/src/fills/outcomes.rs"));
    assert!(
        engine.contains("pub(crate)asyncfnapply<") && engine.contains("pub(crate)asyncfnretry<")
    );
    assert!(!engine.contains("pubasyncfnapply") && !engine.contains("pubasyncfnretry"));
    for krate in ["server/src", "cli/src"] {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join(krate);
        let mut dirs = vec![root];
        while let Some(dir) = dirs.pop() {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    dirs.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let c = code_lines(&std::fs::read_to_string(&p).unwrap());
                    assert!(
                        outcome_call_hits(&c) == 0 && !c.contains("retry_outcomes("),
                        "{}: no caller yet",
                        p.display()
                    );
                }
            }
        }
    }
    // The engine is opened once while the pipeline is built, from config (no literal).
    let built = code_lines(&crate_src("cli/src/compose.rs")) + &prod;
    assert_eq!(built.matches("Outcomes::open(").count(), 1);
    assert!(built.contains(".with_outcomes(\nports.ledger,\nex.pending_outcomes_max,\n"));
}
