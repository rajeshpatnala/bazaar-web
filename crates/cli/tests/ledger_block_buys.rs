//! F10-slice10 slice 5a3b (tests first): while `ALARM_LEDGER_REFUSED` is up the pipeline refuses new
//! buys (AC-77) and an unsaved block is re-attempted until it persists (AC-79). Real compose over a
//! temp SQLite file DB; the refusal is produced by a reduce-only sell the paper ledger never bought
//! (`NoPosition`).
//!
//! Names assumed (adjust the test, not the rule):
//! - `ExecError::LedgerBlocked` (unit variant), `Display` names `ledger_refused` and nothing else.
//!   At submit and at send it is `Ok(Outcome::GuardBlocked(LedgerBlocked))` (tech lead 2026-12-20).
//! - A buy refused at send ends `blocked`; its audit row (any kind) is a JSON object payload with
//!   one string value equal to `ledger_refused` and one equal to the order id (equality).
//! - Restart test: an `approved` row is made by an UPDATE of `orders.state` (the `id` column holds
//!   the decimal id; adjust to the real schema).
//! - `ledger_block_events.rule` holds `no_position` (the `LedgerRefusal` variant, snake_case) and
//!   `at_ns` is the `Clock` instant in nanoseconds since the epoch at the moment of the raise.
//! - `ALARM_LEDGER_BLOCK_UNSAVED` is in `bazaar_execution::fills`.
//! - Not covered here (no way to fake it through compose): a block write that passes `io` (timeout);
//!   the failing-insert trigger stands for the error case, the timeout takes the same path.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unused_async,
    clippy::doc_markdown,
    clippy::too_many_lines,
    clippy::assert_is_empty,
    dead_code,
    unused_imports,
    unreachable_pub
)]

mod outcome_support;

use bazaar_core::clock::Clock;
use bazaar_core::ports::{ApprovalDecision, AuditRepo};
use bazaar_execution::approval::Outcome;
use bazaar_execution::executor::ExecError;
use bazaar_execution::fills::{
    ALARM_FILL_ON_TERMINAL_ROW, ALARM_OUTCOME_NO_ORDER_ROW, ALARM_OUTCOME_UNLIKE_ROW,
};
use bazaar_execution::fills::{
    ALARM_LEDGER_BLOCK_UNREADABLE, ALARM_LEDGER_BLOCK_UNSAVED, ALARM_LEDGER_REFUSED,
    ALARM_ORDER_ROW_PENDING, LedgerRefusal, ReleaseRefusal,
};
use bazaar_execution::pipeline::{PipelineError, PipelineHandle};
use bazaar_execution::state::OrderState;
use bazaar_execution::types::IntentId;
use bazaar_risk::types::Side;
use outcome_support::*;
use rust_decimal::Decimal;
use sqlx::ConnectOptions;
use sqlx::sqlite::SqliteConnectOptions;
use std::sync::Arc;

type Answer = Result<OutcomeResult, OutcomeError>;
type Submitted = Result<Outcome, PipelineError>;

const SELL_QTY: u32 = 10;

async fn send(h: &PipelineHandle, o: OrderOutcome) -> Answer {
    h.outcome(o).await.unwrap()
}

/// True when the answer is exactly the typed `LedgerBlocked` refusal (either carrier).
fn is_blocked(r: &Submitted) -> bool {
    matches!(r, Ok(Outcome::GuardBlocked(ExecError::LedgerBlocked)))
}

fn risk_with_max(n: u32) -> String {
    let r = RISK.replace(
        "pending_outcomes_max = 64",
        &format!("pending_outcomes_max = {n}"),
    );
    assert_ne!(r, RISK);
    r
}

/// Boots a pipeline with a held long of `ORDER_QTY` (the ledger never bought it).
async fn boot_with(env: &Env, risk: &str) -> (bazaar_store::SqliteStore, PipelineHandle) {
    let (store, mut pipe) = build_with(env, Arc::new(KnownCost), risk).await;
    pipe.reload().await.unwrap();
    (store, pipe.spawn())
}

/// Adds the held long of `ORDER_QTY` (the ledger never bought it) once per environment; call it
/// after the setup buys, right before the first reduce-only sell.
fn hold_long(env: &Env) {
    let mut held = env.held.0.lock().unwrap();
    if held.is_empty() {
        held.push(long(ORDER_QTY));
    }
}

async fn buy_sent(env: &Env, h: &PipelineHandle, id: u128) {
    h.submit(env.intent(id, Side::Buy, ORDER_QTY, false))
        .await
        .unwrap();
    env.advance(2);
    h.decide(IntentId(id), ApprovalDecision::Approve, OWNER)
        .await
        .unwrap();
    env.advance(2);
}

/// A reduce-only sell sent, then its fill refused `NoPosition`: raises ALARM_LEDGER_REFUSED and
/// the durable block. Returns the clock instant (ns) of the raise.
async fn raise_block(env: &Env, h: &PipelineHandle, id: u128) -> i64 {
    hold_long(env);
    h.submit(env.intent(id, Side::Sell, SELL_QTY, true))
        .await
        .unwrap();
    env.advance(2);
    h.decide(IntentId(id), ApprovalDecision::Approve, OWNER)
        .await
        .unwrap();
    let at = env.clock.now_ist().timestamp_nanos_opt().unwrap();
    let mut sell = fill(id, SELL_QTY, "50");
    sell.is_buy = false;
    assert_eq!(
        send(h, sell).await,
        Err(OutcomeError::LedgerRefused {
            rule: LedgerRefusal::NoPosition
        })
    );
    at
}

async fn read_conn(env: &Env) -> sqlx::sqlite::SqliteConnection {
    SqliteConnectOptions::new()
        .filename(&env.path)
        .read_only(true)
        .connect()
        .await
        .unwrap()
}

/// (order_id, rule, at_ns) of every saved block row, oldest first.
async fn block_rows(env: &Env) -> Vec<(String, String, i64)> {
    let mut c = read_conn(env).await;
    sqlx::query_as("SELECT order_id, rule, at_ns FROM ledger_block_events ORDER BY id")
        .fetch_all(&mut c)
        .await
        .unwrap()
}

async fn fail_block_writes(env: &Env) {
    sql(
        env,
        "CREATE TRIGGER fail_block BEFORE INSERT ON ledger_block_events \
         BEGIN SELECT RAISE(ABORT, 'disk'); END",
    )
    .await;
}

async fn heal_block_writes(env: &Env) {
    sql(env, "DROP TRIGGER fail_block").await;
}

async fn audit_naming(s: &bazaar_store::SqliteStore, id: u128, text: &str) -> usize {
    AuditRepo::read_all(s)
        .await
        .unwrap()
        .into_iter()
        .filter(|r| {
            let Ok(serde_json::Value::Object(o)) =
                serde_json::from_str::<serde_json::Value>(&r.draft.payload)
            else {
                return false;
            };
            let vals: Vec<String> = o
                .values()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect();
            // Blocked transition rows name the order by `IntentId`'s hex form only.
            let order = IntentId(id).to_string();
            vals.iter().any(|x| x == text) && vals.contains(&order)
        })
        .count()
}

/// The alarm snapshot as a sorted set, compared whole.
async fn alarm_set(h: &PipelineHandle) -> Vec<String> {
    let mut a = alarms(h).await;
    a.sort();
    a
}

fn set(codes: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = codes.iter().map(|c| (*c).to_string()).collect();
    v.sort();
    v
}

/// With the alarm up: a new buy is refused with the typed variant (the first and the second, so
/// a check that only trips once is caught), writing no ledger line and no block row; the Display
/// names `ledger_refused` only. Exits and the outcomes of orders already sent still go through.
#[tokio::test]
async fn ledger_refusal_blocks_new_entries() {
    let env = Env::new();
    let (store, h) = boot_with(&env, RISK).await;
    buy_sent(&env, &h, 1).await; // a buy sent before the block
    buy_sent(&env, &h, 2).await;
    assert!(!alarm_up(&h, ALARM_LEDGER_REFUSED).await);
    raise_block(&env, &h, 3).await;
    assert!(alarm_up(&h, ALARM_LEDGER_REFUSED).await);
    assert!(!alarm_up(&h, ALARM_LEDGER_BLOCK_UNSAVED).await);
    let (lines, rows) = (ledger(&store).await, block_rows(&env).await);
    assert_eq!(rows.len(), 1);

    for id in [10, 11] {
        let r = h.submit(env.intent(id, Side::Buy, ORDER_QTY, false)).await;
        assert!(is_blocked(&r), "buy {id} must be refused: {r:?}");
        env.advance(2);
    }
    let text = ExecError::LedgerBlocked.to_string();
    assert!(text.contains("ledger_refused"), "{text}");
    assert!(
        !text.contains("10") && !text.contains("unsaved") && !text.contains("unreadable"),
        "ids and other codes never appear: {text}"
    );
    assert_eq!(
        ledger(&store).await,
        lines,
        "a refused buy writes no ledger line"
    );
    assert_eq!(block_rows(&env).await, rows, "and no block row");
    assert!(!env.placed().contains(&10) && !env.placed().contains(&11));

    // Exits still pass: a reduce-only sell is queued and sent.
    let r = h
        .submit(env.intent(20, Side::Sell, SELL_QTY, true))
        .await
        .unwrap();
    assert_eq!(r, Outcome::Queued);
    env.advance(2);
    let r = h
        .decide(IntentId(20), ApprovalDecision::Approve, OWNER)
        .await;
    assert!(matches!(r, Ok(Outcome::Placed(_))), "{r:?}");
    // Outcomes of orders already sent still go through, each kind.
    assert_eq!(
        send(&h, fill(1, 50, "50")).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(
        send(&h, plain(2, OutcomeKind::SquareOffCancel)).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(state(&store, 2).await, "cancelled");
    assert_eq!(traded_qty(&ledger(&store).await, 1), 50);
    assert!(
        alarm_up(&h, ALARM_LEDGER_REFUSED).await,
        "still up after exits"
    );
}

/// A buy queued before the block rose is refused at the moment of sending: no order placed, its
/// row ends `blocked`, an audit row names the rule and the order id, no ledger line. A
/// reduce-only sell queued at the same time is still sent (each case).
#[tokio::test]
async fn buy_approved_before_block_is_refused_at_send() {
    let env = Env::new();
    let (store, h) = boot_with(&env, RISK).await;
    for id in [1, 2] {
        h.submit(env.intent(id, Side::Buy, ORDER_QTY, false))
            .await
            .unwrap();
        env.advance(2);
    }
    // Small long (covers the two sells only): a bigger open risk makes the gate refuse the
    // queued buys at send (G02) before the ledger block is reached.
    env.held.0.lock().unwrap().push(long(2 * SELL_QTY));
    h.submit(env.intent(3, Side::Sell, SELL_QTY, true))
        .await
        .unwrap();
    env.advance(2);
    raise_block(&env, &h, 4).await;
    let lines = ledger(&store).await;

    for id in [1, 2] {
        let r = h
            .decide(IntentId(id), ApprovalDecision::Approve, OWNER)
            .await;
        assert!(is_blocked(&r), "queued buy {id} refused at send: {r:?}");
        assert_eq!(state(&store, id).await, "blocked");
        assert_eq!(audit_naming(&store, id, "ledger_refused").await, 1);
        env.advance(2);
    }
    assert!(!env.placed().contains(&1) && !env.placed().contains(&2));
    assert_eq!(ledger(&store).await, lines);

    let r = h
        .decide(IntentId(3), ApprovalDecision::Approve, OWNER)
        .await;
    assert!(matches!(r, Ok(Outcome::Placed(_))), "{r:?}");
    assert_eq!(state(&store, 3).await, "sent");
    assert!(env.placed().contains(&3));
}

/// An unreadable block (AC-78 c) refuses buys the same way; sells and a sent order's outcome pass.
#[tokio::test]
async fn unreadable_block_refuses_buys() {
    let env = Env::new();
    let (store, h) = boot_with(&env, RISK).await;
    buy_sent(&env, &h, 1).await;
    drop(h);
    drop(store);
    sql(
        &env,
        "ALTER TABLE ledger_block_events RENAME TO ledger_block_gone",
    )
    .await;
    let (store, h) = boot_with(&env, RISK).await;
    assert!(alarm_up(&h, ALARM_LEDGER_BLOCK_UNREADABLE).await);
    assert!(alarm_up(&h, ALARM_LEDGER_REFUSED).await);
    let r = h.submit(env.intent(5, Side::Buy, ORDER_QTY, false)).await;
    assert!(is_blocked(&r), "{r:?}");
    hold_long(&env);
    let r = h
        .submit(env.intent(6, Side::Sell, SELL_QTY, true))
        .await
        .unwrap();
    assert_eq!(r, Outcome::Queued);
    assert_eq!(
        send(&h, fill(1, 50, "50")).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(traded_qty(&ledger(&store).await, 1), 50);
}

/// REFUSED + UNSAVED up (the block write failed): buys are refused, and the buy refusal itself
/// writes no block row.
#[tokio::test]
async fn unsaved_block_refuses_buys() {
    let env = Env::new();
    let (store, h) = boot_with(&env, RISK).await;
    buy_sent(&env, &h, 1).await;
    fail_block_writes(&env).await;
    raise_block(&env, &h, 2).await;
    assert!(alarm_up(&h, ALARM_LEDGER_REFUSED).await);
    assert!(alarm_up(&h, ALARM_LEDGER_BLOCK_UNSAVED).await);
    assert!(block_rows(&env).await.is_empty());
    let lines = ledger(&store).await;
    let r = h.submit(env.intent(5, Side::Buy, ORDER_QTY, false)).await;
    assert!(is_blocked(&r), "{r:?}");
    assert!(
        block_rows(&env).await.is_empty(),
        "the refusal saves no block row"
    );
    assert_eq!(ledger(&store).await, lines);
    // A sent order's outcome still books while unsaved.
    assert_eq!(
        send(&h, fill(1, 50, "50")).await,
        Ok(OutcomeResult::Applied)
    );
}

/// The raise is re-attempted on every retry tick and every later apply: still failing = UNSAVED
/// and REFUSED stay up and buys stay refused (several ticks, not just one); once the write works
/// the same raise (order id, rule, ORIGINAL at_ns although the clock moved) is saved once,
/// UNSAVED drops, REFUSED stays, and an engine opened on the same file has REFUSED up.
#[tokio::test]
async fn unsaved_ledger_block_is_retried_until_saved() {
    let env = Env::new();
    let (store, h) = boot_with(&env, RISK).await;
    buy_sent(&env, &h, 1).await;
    fail_block_writes(&env).await;
    let at = raise_block(&env, &h, 2).await;
    for i in 0..3u128 {
        env.advance(3600);
        h.retry_outcomes().await.unwrap();
        assert_eq!(
            alarm_set(&h).await,
            set(&[ALARM_LEDGER_REFUSED, ALARM_LEDGER_BLOCK_UNSAVED]),
            "a failed re-attempt lowers nothing"
        );
        assert!(block_rows(&env).await.is_empty());
        let r = h
            .submit(env.intent(9 + i, Side::Buy, ORDER_QTY, false))
            .await;
        assert!(is_blocked(&r), "{r:?}");
    }
    // A later apply (not a retry) also re-attempts, still failing.
    assert_eq!(
        send(&h, fill(1, 10, "50")).await,
        Ok(OutcomeResult::Applied)
    );
    assert!(alarm_up(&h, ALARM_LEDGER_BLOCK_UNSAVED).await);

    heal_block_writes(&env).await;
    h.retry_outcomes().await.unwrap();
    assert_eq!(
        alarm_set(&h).await,
        set(&[ALARM_LEDGER_REFUSED]),
        "a save lowers only UNSAVED"
    );
    assert_eq!(
        block_rows(&env).await,
        vec![("2".to_string(), "no_position".to_string(), at)]
    );
    // Saved once: more ticks add nothing.
    env.advance(60);
    h.retry_outcomes().await.unwrap();
    assert_eq!(block_rows(&env).await.len(), 1);
    // An engine opened on the same file after the save has the block up.
    drop(h);
    drop(store);
    let (_s, h2) = boot_with(&env, RISK).await;
    assert!(alarm_up(&h2, ALARM_LEDGER_REFUSED).await);
    assert!(!alarm_up(&h2, ALARM_LEDGER_BLOCK_UNSAVED).await);
    let r = h2.submit(env.intent(30, Side::Buy, ORDER_QTY, false)).await;
    assert!(is_blocked(&r), "{r:?}");
}

/// The re-attempt also runs on a later `apply` alone (no retry call): the next outcome's apply
/// saves the raise once the write works.
#[tokio::test]
async fn unsaved_block_is_saved_by_a_later_apply() {
    let env = Env::new();
    let (_store, h) = boot_with(&env, RISK).await;
    buy_sent(&env, &h, 1).await;
    fail_block_writes(&env).await;
    let at = raise_block(&env, &h, 2).await;
    heal_block_writes(&env).await;
    env.advance(500);
    assert_eq!(
        send(&h, fill(1, 10, "50")).await,
        Ok(OutcomeResult::Applied)
    );
    assert!(!alarm_up(&h, ALARM_LEDGER_BLOCK_UNSAVED).await);
    assert!(alarm_up(&h, ALARM_LEDGER_REFUSED).await);
    assert_eq!(
        block_rows(&env).await,
        vec![("2".to_string(), "no_position".to_string(), at)]
    );
}

/// Bounded by `pending_outcomes_max` (3), never dropped from the first max: max+1 failed raises,
/// each at its own clock instant; UNSAVED and REFUSED up; after the heal the first max are saved
/// in order with their original at_ns although the clock moved on.
#[tokio::test]
async fn unsaved_raises_are_bounded_and_keep_their_time() {
    let env = Env::new();
    let (store, h) = boot_with(&env, &risk_with_max(3)).await;
    fail_block_writes(&env).await;
    let mut ats = Vec::new();
    for id in 1..=5_u128 {
        env.advance(100);
        ats.push(raise_block(&env, &h, id).await);
    }
    assert_eq!(
        alarm_set(&h).await,
        set(&[ALARM_LEDGER_REFUSED, ALARM_LEDGER_BLOCK_UNSAVED])
    );
    assert!(block_rows(&env).await.is_empty());
    env.advance(10_000);
    heal_block_writes(&env).await;
    h.retry_outcomes().await.unwrap();
    let rule = || "no_position".to_string();
    assert_eq!(
        block_rows(&env).await,
        vec![
            ("1".to_string(), rule(), ats[0]),
            ("2".to_string(), rule(), ats[1]),
            ("3".to_string(), rule(), ats[2]),
            ("5".to_string(), rule(), ats[4]),
        ],
        "first max kept in order; the overflow slot holds the latest raise"
    );
    assert_eq!(alarm_set(&h).await, set(&[ALARM_LEDGER_REFUSED]));
    assert!(
        refusal_audits(&store)
            .await
            .contains(&("4".to_string(), "ledger_refused:no_position".to_string())),
        "the replaced overflow raise stays in its audit row"
    );
}

/// Exactly max+1 failed raises (max 3): the overflow slot holds the 4th, so after the heal all
/// four are saved in order, each with its original at_ns although the clock moved on; UNSAVED
/// drops only then, REFUSED stays up; before the heal both are up and nothing is dropped.
#[tokio::test]
async fn max_plus_one_unsaved_raises_are_all_saved_with_their_time() {
    let env = Env::new();
    let (_store, h) = boot_with(&env, &risk_with_max(3)).await;
    fail_block_writes(&env).await;
    let mut ats = Vec::new();
    for id in 1..=4_u128 {
        env.advance(100);
        ats.push(raise_block(&env, &h, id).await);
    }
    assert_eq!(
        alarm_set(&h).await,
        set(&[ALARM_LEDGER_REFUSED, ALARM_LEDGER_BLOCK_UNSAVED])
    );
    assert!(block_rows(&env).await.is_empty());
    env.advance(10_000);
    heal_block_writes(&env).await;
    h.retry_outcomes().await.unwrap();
    let rule = || "no_position".to_string();
    assert_eq!(
        block_rows(&env).await,
        vec![
            ("1".to_string(), rule(), ats[0]),
            ("2".to_string(), rule(), ats[1]),
            ("3".to_string(), rule(), ats[2]),
            ("4".to_string(), rule(), ats[3]),
        ],
        "all max+1 raises saved in order with their original times"
    );
    assert_eq!(alarm_set(&h).await, set(&[ALARM_LEDGER_REFUSED]));
}

/// A buy carrying reduce_only=true is still refused (the check keys on side Buy); a plain sell is
/// not refused; with the alarm down a buy is Queued (guard proof); Decline and TTL expiry of
/// queued buys still end declined / expired while blocked.
#[tokio::test]
async fn blocked_buy_rules_are_keyed_on_side_and_decline_still_works() {
    let env = Env::new();
    let (store, h) = boot_with(&env, RISK).await;
    for id in [40, 41] {
        let r = h
            .submit(env.intent(id, Side::Buy, ORDER_QTY, false))
            .await
            .unwrap();
        assert_eq!(r, Outcome::Queued, "alarm down: a buy is queued");
        env.advance(2);
    }
    raise_block(&env, &h, 3).await;
    let flagged = h.submit(env.intent(42, Side::Buy, ORDER_QTY, true)).await;
    assert!(is_blocked(&flagged), "{flagged:?}");
    let sell = h.submit(env.intent(43, Side::Sell, SELL_QTY, false)).await;
    assert!(!is_blocked(&sell), "{sell:?}");
    let r = h
        .decide(IntentId(40), ApprovalDecision::Decline, OWNER)
        .await
        .unwrap();
    assert_eq!(r, Outcome::Declined);
    assert_eq!(state(&store, 40).await, "declined");
    env.advance(86_400);
    assert!(h.expire_stale().await.unwrap() >= 1);
    assert_eq!(state(&store, 41).await, "expired");
}

/// resume_approved after a restart is a third path to the executor: an approved-but-unsent buy
/// found at reload with the durable block up is not sent; its row ends blocked with the
/// ledger_refused audit reason (built through compose, which always opens the outcome engine).
#[tokio::test]
async fn approved_buy_resumed_after_restart_is_refused_while_blocked() {
    let env = Env::new();
    let (store, h) = boot_with(&env, RISK).await;
    buy_sent(&env, &h, 1).await;
    raise_block(&env, &h, 2).await;
    drop(h);
    drop(store);
    sql(
        &env,
        "UPDATE orders SET state = 'approved' WHERE order_id = '1'",
    )
    .await;
    let placed_before = env.placed();
    let (store, mut pipe) = build(&env, Arc::new(KnownCost)).await;
    let rep = pipe.reload().await.unwrap();
    let _h = pipe.spawn();
    assert_eq!(rep.blocked, 1);
    assert_eq!(env.placed(), placed_before, "nothing sent");
    assert_eq!(state(&store, 1).await, "blocked");
    assert_eq!(audit_naming(&store, 1, "ledger_refused").await, 1);
}

/// UNSAVED is derived (tech lead 2026-12-20): never removed from the alarm set by hand, and the
/// unsaved list is not cleared wholesale (loose scan; the signed
/// ac78_alarms_have_no_lowering_path_in_outcomes stays as it is).
#[test]
fn unsaved_alarm_is_derived_not_removed() {
    for l in src("execution/src/fills/outcomes.rs").lines() {
        let l = l.trim();
        assert!(
            !(l.contains(".remove(") && l.contains("ALARM_LEDGER_BLOCK_UNSAVED")),
            "{l}"
        );
        assert!(!(l.contains("unsaved") && l.contains(".clear()")), "{l}");
    }
}

/// A re-attempt is one store call under `io`: an outcome of another order (its row write failed,
/// held) still answers in the same retry while the block write keeps failing.
#[tokio::test]
async fn unsaved_raise_does_not_block_another_orders_retry() {
    let env = Env::new();
    let (store, h) = boot_with(&env, RISK).await;
    buy_sent(&env, &h, 1).await;
    fail_block_writes(&env).await;
    raise_block(&env, &h, 2).await;
    fail_row_writes(&env).await;
    assert_eq!(
        send(&h, fill(1, 10, "50")).await,
        Ok(OutcomeResult::Pending)
    );
    assert!(alarm_up(&h, ALARM_ORDER_ROW_PENDING).await);
    heal_row_writes(&env).await;
    let landed = h.retry_outcomes().await.unwrap();
    assert_eq!(landed, vec![(IntentId(1), Ok(OutcomeResult::Applied))]);
    assert_eq!(state(&store, 1).await, "partially_filled");
    assert!(alarm_up(&h, ALARM_LEDGER_BLOCK_UNSAVED).await);
    assert!(!alarm_up(&h, ALARM_ORDER_ROW_PENDING).await);
}

// ---- AC-87 (slice 5a3c2): a mismatched trade result also stops new buys ------------------------

/// (state, version) of a row, `None` when there is no row.
async fn row_of(s: &bazaar_store::SqliteStore, id: u128) -> Option<(String, u32)> {
    bazaar_core::ports::OrderRepo::get(s, id)
        .await
        .unwrap()
        .map(|r| (r.state, r.version))
}

#[derive(Clone, Copy)]
enum Mismatch {
    UnlikeRow,
    FillOnTerminal,
    NoRow,
}

/// Before the mismatch buys pass; after it the alarm set is exactly its own alarm plus
/// `ledger_refused`, one block row holds the fixed code and the `Clock` time, nothing is booked or
/// moved, buys are refused (also after a re-open) while a sent order's fill and a reduce-only exit
/// still go through.
async fn mismatch_blocks_and_survives(case: Mismatch) {
    let env = Env::new();
    let (store, h) = boot_with(&env, RISK).await;
    buy_sent(&env, &h, 1).await;
    buy_sent(&env, &h, 2).await;
    let (id, outcome, answer, alarm, rule): (u128, _, Answer, _, _) = match case {
        Mismatch::UnlikeRow => {
            let mut o = fill(1, 50, "50");
            // Hostile text: nothing of the outcome may reach the stored rule.
            o.symbol = "EVIL\n'; DROP".into();
            (
                1,
                o,
                Err(OutcomeError::OutcomeUnlikeRow { id: 1 }),
                ALARM_OUTCOME_UNLIKE_ROW,
                "outcome_unlike_row",
            )
        }
        Mismatch::FillOnTerminal => {
            assert_eq!(
                send(&h, plain(1, OutcomeKind::Reject)).await,
                Ok(OutcomeResult::Applied)
            );
            (
                1,
                fill(1, 50, "50"),
                Err(OutcomeError::FillOnTerminalRow {
                    state: OrderState::Rejected,
                }),
                ALARM_FILL_ON_TERMINAL_ROW,
                "fill_on_terminal_row",
            )
        }
        Mismatch::NoRow => (
            99,
            fill(99, 50, "50"),
            Ok(OutcomeResult::NoOp),
            ALARM_OUTCOME_NO_ORDER_ROW,
            "outcome_no_order_row",
        ),
    };
    assert!(alarm_set(&h).await.is_empty());
    assert!(block_rows(&env).await.is_empty());
    let r = h.submit(env.intent(5, Side::Buy, ORDER_QTY, false)).await;
    assert!(matches!(r, Ok(Outcome::Queued)), "buys pass before: {r:?}");
    env.advance(2);
    let (lines, row) = (ledger(&store).await, row_of(&store, id).await);
    // Buy 5 stays queued: it is refused at send after the mismatch.

    let at = env.clock.now_ist().timestamp_nanos_opt().unwrap();
    // Only an `Err` answer writes a refusal audit row; "no order row" answers `Ok(NoOp)`.
    let audits: Vec<(String, String)> = answer
        .as_ref()
        .err()
        .map(|_| (id.to_string(), rule.to_string()))
        .into_iter()
        .collect();
    assert_eq!(send(&h, outcome).await, answer);
    assert_eq!(alarm_set(&h).await, set(&[alarm, ALARM_LEDGER_REFUSED]));
    let block = vec![(id.to_string(), rule.to_string(), at)];
    assert_eq!(block_rows(&env).await, block);
    assert_eq!(refusal_audits(&store).await, audits);
    assert_eq!(ledger(&store).await, lines, "nothing booked");
    assert_eq!(row_of(&store, id).await, row, "the row is not written");
    let r = h.submit(env.intent(10, Side::Buy, ORDER_QTY, false)).await;
    assert!(is_blocked(&r), "{r:?}");
    let r = h
        .decide(IntentId(5), ApprovalDecision::Approve, OWNER)
        .await;
    assert!(is_blocked(&r), "refused at send: {r:?}");
    assert_eq!(state(&store, 5).await, "blocked");
    assert!(
        !env.placed().contains(&5) && !env.placed().contains(&10),
        "nothing reached the executor: {:?}",
        env.placed()
    );
    // The fill of an order already sent still books and moves its row.
    let before = ledger(&store).await.len();
    assert_eq!(
        send(&h, fill(2, 50, "50")).await,
        Ok(OutcomeResult::Applied)
    );
    let all = ledger(&store).await;
    let added = &all[before..];
    assert_eq!(
        added.len(),
        2,
        "one buy line and one charge line: {added:?}"
    );
    let buy = added.iter().find(|e| e.kind == "buy").expect("a buy line");
    let charge = added
        .iter()
        .find(|e| e.kind == "charge")
        .expect("a charge line");
    assert_eq!(buy.ref_id, Some(2));
    assert_eq!(buy.amount, -(Decimal::from(50) * Decimal::from(50)));
    assert_eq!(buy.epoch, EPOCH);
    let f = buy.fill.as_ref().unwrap();
    assert_eq!(
        (f.symbol.as_str(), f.qty, f.product.as_str()),
        ("ABC", 50, "mis")
    );
    assert_eq!(charge.ref_id, Some(2));
    assert_eq!(charge.amount, -Decimal::ONE);
    assert_eq!(charge.epoch, EPOCH);
    assert_eq!(traded_qty(&all, 2), 50);
    assert_eq!(state(&store, 2).await, "partially_filled");

    drop(h);
    drop(store);
    let (_store, h) = boot_with(&env, RISK).await;
    assert_eq!(alarm_set(&h).await, set(&[ALARM_LEDGER_REFUSED]));
    assert_eq!(block_rows(&env).await, block);
    env.advance(2);
    let r = h.submit(env.intent(11, Side::Buy, ORDER_QTY, false)).await;
    assert!(is_blocked(&r), "refused after the re-open: {r:?}");
    hold_long(&env);
    let r = h
        .submit(env.intent(20, Side::Sell, SELL_QTY, true))
        .await
        .unwrap();
    assert_eq!(r, Outcome::Queued);
    env.advance(2);
    let r = h
        .decide(IntentId(20), ApprovalDecision::Approve, OWNER)
        .await;
    assert!(matches!(r, Ok(Outcome::Placed(_))), "{r:?}");
}

#[tokio::test]
async fn outcome_unlike_row_blocks_buys_and_survives_restart() {
    mismatch_blocks_and_survives(Mismatch::UnlikeRow).await;
}

#[tokio::test]
async fn fill_on_terminal_row_blocks_buys_and_survives_restart() {
    mismatch_blocks_and_survives(Mismatch::FillOnTerminal).await;
}

#[tokio::test]
async fn outcome_with_no_order_row_blocks_buys_and_survives_restart() {
    mismatch_blocks_and_survives(Mismatch::NoRow).await;
}

/// The owner's release (AC-82) is the only way down: an id older than the newest mismatch raise is
/// refused `StaleView`; through the newest one the block drops and buys pass while the mismatch's
/// own alarm stays as the record; a later mismatch raises it again.
#[tokio::test]
async fn owner_release_lowers_mismatch_block() {
    let env = Env::new();
    let (_store, h) = boot_with(&env, RISK).await;
    buy_sent(&env, &h, 1).await;
    assert_eq!(send(&h, fill(98, 50, "50")).await, Ok(OutcomeResult::NoOp));
    env.advance(2);
    let mut unlike = fill(1, 50, "50");
    unlike.symbol = "XYZ".into();
    assert_eq!(
        send(&h, unlike).await,
        Err(OutcomeError::OutcomeUnlikeRow { id: 1 })
    );
    env.advance(2);
    let mut c = read_conn(&env).await;
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM ledger_block_events ORDER BY id")
        .fetch_all(&mut c)
        .await
        .unwrap();
    assert_eq!(ids.len(), 2, "one raise per mismatch");

    assert_eq!(
        h.release_ledger_block("seen".into(), ids[0]).await.unwrap(),
        Err(OutcomeError::ReleaseRefused {
            reason: ReleaseRefusal::StaleView
        })
    );
    let r = h.submit(env.intent(10, Side::Buy, ORDER_QTY, false)).await;
    assert!(is_blocked(&r), "{r:?}");

    assert_eq!(
        h.release_ledger_block("seen".into(), ids[1]).await.unwrap(),
        Ok(())
    );
    let own = [ALARM_OUTCOME_NO_ORDER_ROW, ALARM_OUTCOME_UNLIKE_ROW];
    assert_eq!(alarm_set(&h).await, set(&own));
    env.advance(2);
    let r = h.submit(env.intent(11, Side::Buy, ORDER_QTY, false)).await;
    assert!(matches!(r, Ok(Outcome::Queued)), "{r:?}");

    env.advance(2);
    assert_eq!(send(&h, fill(97, 50, "50")).await, Ok(OutcomeResult::NoOp));
    assert_eq!(
        alarm_set(&h).await,
        set(&[own[0], own[1], ALARM_LEDGER_REFUSED])
    );
    let r = h.submit(env.intent(12, Side::Buy, ORDER_QTY, false)).await;
    assert!(is_blocked(&r), "{r:?}");
}

// ---- source scans -------------------------------------------------------------------------

fn src(rel: &str) -> String {
    std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join(rel),
    )
    .unwrap()
}

/// Every `ExecError` match the variant reaches names it (the server mapping has no catch-all), and
/// the buy check reads only the refused alarm.
#[test]
fn ledger_blocked_is_mapped_by_name() {
    assert!(src("server/src/error.rs").contains("ExecError::LedgerBlocked"));
    assert!(src("execution/src/executor.rs").contains("LedgerBlocked"));
    let pipe = src("execution/src/pipeline.rs");
    assert!(pipe.contains("LedgerBlocked"));
    assert!(src("server/src/routes/approvals.rs").contains("LedgerBlocked"));
    assert!(src("execution/src/approval.rs").contains("LedgerBlocked"));
}

/// Block up AND kill switch engaged: a reduce-only sell of a held long is still sent (the last
/// exit must never be trapped), while a buy under the same two guards is refused naming
/// `ledger_refused`.
#[tokio::test]
async fn blocked_and_killed_reduce_only_sell_is_still_sent() {
    let env = Env::new();
    let (store, h) = boot_with(&env, RISK).await;
    buy_sent(&env, &h, 1).await;
    raise_block(&env, &h, 2).await;
    assert!(alarm_up(&h, ALARM_LEDGER_REFUSED).await);
    h.set_kill_switch(true, OWNER, "test").await.unwrap();
    env.advance(2);

    let r = h.submit(env.intent(30, Side::Buy, ORDER_QTY, false)).await;
    assert!(is_blocked(&r), "buy under both guards is refused: {r:?}");
    assert_eq!(audit_naming(&store, 30, "ledger_refused").await, 1);
    assert!(!env.placed().contains(&30));

    let r = h
        .submit(env.intent(31, Side::Sell, SELL_QTY, true))
        .await
        .unwrap();
    assert_eq!(r, Outcome::Queued);
    env.advance(2);
    let r = h
        .decide(IntentId(31), ApprovalDecision::Approve, OWNER)
        .await;
    assert!(matches!(r, Ok(Outcome::Placed(_))), "{r:?}");
    assert_eq!(state(&store, 31).await, "sent");
    assert_eq!(env.placed().iter().filter(|p| **p == 31).count(), 1);
    assert!(alarm_up(&h, ALARM_LEDGER_REFUSED).await);
}

/// Fail closed by construction: every non-test `Pipeline::new(` under `crates/` is followed by
/// `.with_outcomes(` in the same statement, so no production builder skips the buy block.
#[test]
fn every_production_pipeline_wires_outcomes() {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if p.is_dir() {
                if name != "tests" && name != "target" && name != "benches" {
                    walk(&p, out);
                }
            } else if p.extension().is_some_and(|x| x == "rs") && name != "tests.rs" {
                out.push(p);
            }
        }
    }
    let mut files = Vec::new();
    walk(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".."),
        &mut files,
    );
    let mut found = 0;
    for f in files {
        let full = std::fs::read_to_string(&f).unwrap();
        let prod = full.split("#[cfg(test)]").next().unwrap_or("");
        let mut from = 0;
        while let Some(i) = prod[from..].find("Pipeline::new(") {
            let at = from + i;
            from = at + 1;
            let line_start = prod[..at].rfind('\n').map_or(0, |n| n + 1);
            if prod[line_start..at].trim_start().starts_with("//") {
                continue;
            }
            found += 1;
            let stmt = prod[at..].split(';').next().unwrap_or("");
            assert!(
                stmt.contains(".with_outcomes("),
                "{}: Pipeline::new without .with_outcomes in the same statement",
                f.display()
            );
        }
    }
    assert!(found >= 1, "scan found no production Pipeline::new(");
}

/// While blocked, a reject, an expiry and (with the kill switch engaged) a square-off cancel of
/// sent orders each answer exactly as with the block down, never refused.
#[tokio::test]
async fn sent_order_outcomes_pass_while_blocked_each_kind() {
    let env = Env::new();
    let (store, h) = boot_with(&env, RISK).await;
    for id in [1, 2, 3] {
        buy_sent(&env, &h, id).await;
    }
    raise_block(&env, &h, 4).await;
    assert_eq!(
        send(&h, plain(1, OutcomeKind::Reject)).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(state(&store, 1).await, "rejected");
    assert_eq!(
        send(&h, plain(2, OutcomeKind::Expiry)).await,
        Ok(OutcomeResult::Applied)
    );
    h.set_kill_switch(true, OWNER, "test").await.unwrap();
    assert_eq!(
        send(&h, plain(3, OutcomeKind::SquareOffCancel)).await,
        Ok(OutcomeResult::Applied)
    );
    assert_eq!(state(&store, 3).await, "cancelled");
    assert_eq!(alarm_set(&h).await, set(&[ALARM_LEDGER_REFUSED]));
}
