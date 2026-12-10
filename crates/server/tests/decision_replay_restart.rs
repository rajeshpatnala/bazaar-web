//! Slice 27b2 (AC-2705..AC-2709): the decision route keeps its `Idempotency-Key` replies in
//! SQLite, so a retry after a restart gets the first reply and never a second order. A restart is
//! in-process: the router and pipeline are dropped and rebuilt over the same temp database.
//! Store failures are injected in SQLite itself. No broker.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unused_async_trait_impl
)]

mod common;
mod replay_rig;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering::SeqCst},
};

use bazaar_cli::compose::open_store;
use bazaar_core::{
    calendar::MarketCalendar,
    clock::Clock,
    config::{CalendarConfig, load},
    ports::{AuditDraft, OrderRecord, OrderRepo},
};
use bazaar_execution::{
    audit::chain_hash, executor::ExecError, pipeline::GateOutcome, types::IntentId,
};
use bazaar_server::runtime::Runtime;
use common::ORIGIN;
use replay_rig::*;
use rust_decimal::Decimal;

const OTHER_KEY: &str = "key-27b2-other-01";

/// The fixture config with a non-default ceiling (600 s) and approval TTL (120 s), so neither the
/// fixture's 3600, the owner's 900 nor the approval TTL passes as the retention.
fn short_ceiling() -> String {
    let toml = RISK
        .replace(
            "max_approval_ttl_secs = 3600",
            "max_approval_ttl_secs = 600",
        )
        .replace("\napproval_ttl_secs = 300", "\napproval_ttl_secs = 120");
    assert!(
        toml.contains("max_approval_ttl_secs = 600"),
        "fixture changed"
    );
    assert!(
        toml.contains("\napproval_ttl_secs = 120"),
        "fixture changed"
    );
    toml
}

fn secs(r: &Rig, n: i64) {
    r.clock.advance(chrono::Duration::seconds(n));
}

/// Cash, charges and shares bought: everything a fill moves in the paper account.
async fn position(r: &Rig) -> (Decimal, Decimal, String) {
    let (cash, charges) = r.money().await;
    let qty = r
        .rows("SELECT CAST(COALESCE(SUM(qty), 0) AS TEXT), '' FROM paper_ledger WHERE kind = 'buy'")
        .await;
    (cash, charges, qty[0].0.clone())
}

/// One 500-share fill at Rs 50 plus the Rs 1 fee.
fn one_fill(start: Decimal) -> (Decimal, Decimal, String) {
    (start - Decimal::from(25_001), Decimal::ONE, "500".into())
}

/// A retry that must not run anything: no gate, quote, decide or executor call, no new row.
fn assert_nothing_ran(after: &Moved, before: &Moved, label: &str) {
    assert_eq!(after.placed, before.placed, "{label}: executor calls");
    assert_eq!(after.gate_runs, before.gate_runs, "{label}: gate runs");
    assert_eq!(after.quote_calls, before.quote_calls, "{label}: quotes");
    assert_eq!(after.decide_calls, before.decide_calls, "{label}: decides");
    assert_eq!(after.orders, before.orders, "{label}: orders");
    assert_eq!(after.approvals, before.approvals, "{label}: approvals");
    assert_eq!(after.ledger, before.ledger, "{label}: ledger");
    assert_eq!(after.audit, before.audit, "{label}: audit");
}

/// Without a stored reply a decided order is a 409 (still in memory) or a 404 (not reloaded).
fn assert_refused_as_decided(r: &Reply, label: &str) {
    match r.status {
        409 => assert_already_decided(r, label),
        404 => assert_eq!(r.json()["code"], "not_found", "{label}"),
        s => panic!("{label}: want 409 or 404, got {s}: {}", r.json()),
    }
}

async fn seed_pending(r: &Rig, id: u128) {
    let store = open_store(&r.db).await.unwrap();
    OrderRepo::insert(
        &store,
        OrderRecord {
            intent_id: id,
            version: 0,
            state: "pending_approval".into(),
            payload: intent(id, &r.clock).to_payload(),
        },
        AuditDraft {
            ts_ist_rfc3339: r.clock.now_ist().to_rfc3339(),
            actor: "seed".into(),
            kind: "proposed".into(),
            payload: format!("{{\"intent\":\"{}\"}}", IntentId(id)),
        },
        chain_hash,
    )
    .await
    .unwrap();
}

// ---- AC-2705: replay after a restart -----------------------------------------------------------

#[tokio::test]
async fn same_key_after_restart_replays_first_reply_ac2705() {
    for c in finishing_cases() {
        let name = c.name;
        let r = rig(&[1]).await;
        (c.arrange)(&r);
        let first = r.post(1, KEY, c.body).await;
        assert_eq!(first.status, 200, "{name}: {}", first.json());
        assert_eq!(first.json()["outcome"], c.outcome, "{name}");
        assert_eq!(first.json()["detail"].as_str(), c.detail, "{name}");
        let after_first = r.moved().await;
        let money = position(&r).await;
        let stored = r.replay_rows().await;
        assert_eq!(stored.len(), 1, "{name}: {stored:?}");
        r.heal();

        let r = restart(r).await;
        // Reload may rewrite an unfinished order row, so rows are compared from here on.
        let reloaded = r.moved().await;
        assert_eq!(reloaded.placed, after_first.placed, "{name}: reload sent");
        for _ in 0..2 {
            assert_eq!(r.post(1, KEY, c.body).await, first, "{name}: byte for byte");
        }
        assert_nothing_ran(&r.moved().await, &reloaded, name);
        assert_eq!(reloaded.gate_runs, after_first.gate_runs, "{name}");
        assert_eq!(reloaded.quote_calls, after_first.quote_calls, "{name}");
        assert_eq!(r.placed(), c.placed, "{name}");
        assert_eq!(position(&r).await, money, "{name}: cash, charges, qty");
        assert_eq!(reloaded.ledger, after_first.ledger, "{name}");
        assert_eq!(reloaded.orders.len(), 1, "{name}: one order row");
        assert_eq!(r.replay_rows().await, stored, "{name}: row unchanged");
    }
}

/// The ninth finishing outcome, 500 `decision_unconfirmed`. A restart may resume an approved,
/// unsent order: that is at most one placement, and the retry adds none.
#[tokio::test]
async fn decision_unconfirmed_after_restart_never_two_orders_ac2705() {
    for c in post_pending_cases() {
        let name = c.name;
        let r = rig(&[1]).await;
        let (start, _) = r.money().await;
        (c.arrange)(&r);
        let first = r.post(1, KEY, APPROVE).await;
        assert_unconfirmed(&first, name);
        assert_eq!(r.state_of(1).await, c.state, "{name}");
        r.heal();

        let r = restart(r).await;
        // Anything the reload queued runs before this answers. A new key is never a replay.
        let probe = r.post(1, OTHER_KEY, APPROVE).await;
        assert_refused_as_decided(&probe, name);
        let settled = r.moved().await;
        for _ in 0..2 {
            assert_eq!(
                r.post(1, KEY, APPROVE).await,
                first,
                "{name}: byte for byte"
            );
        }
        assert_nothing_ran(&r.moved().await, &settled, name);
        assert!(r.placed() <= 1, "{name}: placed {} times", r.placed());
        let (cash, charges, qty) = position(&r).await;
        if cash == start {
            assert_eq!((charges, qty.as_str()), (Decimal::ZERO, "0"), "{name}");
        } else {
            assert_eq!(
                (cash, charges, qty),
                one_fill(start),
                "{name}: debited once"
            );
        }
        assert_eq!(settled.orders.len(), 1, "{name}");
    }
}

/// The second write site: the pipeline task dies after taking the decision (`ReplyLost`).
#[tokio::test]
async fn reply_lost_decision_unconfirmed_survives_restart_ac2705() {
    let r = rig(&[1, 2]).await;
    r.exec.0.panic_place.store(true, SeqCst);
    let lost = r.post(1, KEY, APPROVE).await;
    assert_unconfirmed(&lost, "reply lost");
    assert_eq!(r.placed(), 1);
    assert_eq!(r.replay_rows().await.len(), 1, "stored");

    // The pipeline is dead now: this one was never accepted, so nothing is stored.
    let closed = r.post(2, OTHER_KEY, APPROVE).await;
    assert_eq!(closed.status, 503, "{}", closed.json());
    assert_eq!(closed.json()["code"], "pipeline_closed");
    assert_eq!(
        r.replay_rows().await.len(),
        1,
        "pipeline_closed is not stored"
    );

    r.exec.0.panic_place.store(false, SeqCst);
    let r = restart(r).await;
    let money = position(&r).await;
    assert_eq!(r.post(1, KEY, APPROVE).await, lost, "byte for byte");
    assert_eq!(r.placed(), 1, "no executor call for the retry");
    assert_eq!(position(&r).await, money);
}

#[tokio::test]
async fn same_key_other_decision_after_restart_is_422_ac2705() {
    for (name, body, other) in [("placed", APPROVE, DECLINE), ("declined", DECLINE, APPROVE)] {
        let r = rig(&[1]).await;
        let first = r.post(1, KEY, body).await;
        assert_eq!(first.status, 200, "{name}: {}", first.json());
        let money = position(&r).await;
        let r = restart(r).await;
        let before = r.moved().await;
        let res = r.post(1, KEY, other).await;
        assert_eq!(res.status, 422, "{name}: {}", res.json());
        assert_eq!(res.json()["code"], "validation_error", "{name}");
        assert_eq!(
            res.json()["errors"][0]["field"],
            "Idempotency-Key",
            "{name}"
        );
        assert_nothing_ran(&r.moved().await, &before, name);
        assert_eq!(position(&r).await, money, "{name}");
        assert_eq!(
            r.post(1, KEY, body).await,
            first,
            "{name}: first reply kept"
        );
    }
}

/// Auth comes before the lookup: with a stored row, and even with the table gone, an
/// unauthenticated request is told about auth and nothing else.
#[tokio::test]
async fn restart_replay_needs_session_and_csrf_ac2705() {
    let r = rig(&[1]).await;
    let first = r.post(1, KEY, APPROVE).await;
    assert_eq!(first.json()["outcome"], "placed");
    let old_cookie = r.cookie.clone();
    let r = restart(r).await;
    let before = r.moved().await;
    for broken in [false, true] {
        if broken {
            r.sql(&["ALTER TABLE decision_replays RENAME TO decision_replays_gone"])
                .await;
        }
        let anon = r.send(1, KEY, APPROVE, false, true).await;
        assert_eq!(anon.status, 401, "{}", anon.json());
        let stale = r
            .send_as(&hex(1), KEY, APPROVE, Some(&old_cookie), ORIGIN, true)
            .await;
        assert_eq!(stale.status, 401, "{}", stale.json());
        let no_csrf = r.send(1, KEY, APPROVE, true, false).await;
        assert_eq!(no_csrf.status, 403, "{}", no_csrf.json());
        assert_eq!(no_csrf.json()["code"], "csrf_invalid");
        let foreign = r
            .send_as(
                &hex(1),
                KEY,
                APPROVE,
                Some(&r.cookie),
                "http://evil.test",
                true,
            )
            .await;
        assert_eq!(foreign.status, 403, "{}", foreign.json());
    }
    r.sql(&["ALTER TABLE decision_replays_gone RENAME TO decision_replays"])
        .await;
    assert_nothing_ran(&r.moved().await, &before, "refused");
    assert_eq!(r.post(1, KEY, APPROVE).await, first);
}

#[tokio::test]
async fn replay_is_scoped_to_actor_ac2705() {
    let r = rig(&[1]).await;
    assert_eq!(r.post(1, KEY, APPROVE).await.json()["outcome"], "placed");
    // The stored reply now belongs to somebody else.
    r.tamper_replays("actor = 'someone-else'").await;
    let theirs = r.replay_rows().await;
    let money = position(&r).await;

    let same_run = r.post(1, KEY, APPROVE).await;
    assert_already_decided(&same_run, "another actor's key, same run");
    assert_eq!(r.placed(), 1);

    let r = restart(r).await;
    let before = r.moved().await;
    for body in [APPROVE, DECLINE] {
        let res = r.post(1, KEY, body).await;
        assert_refused_as_decided(&res, "another actor's key, after restart");
    }
    assert_eq!(r.moved().await.placed, before.placed);
    assert_eq!(r.placed(), 1);
    assert_eq!(position(&r).await, money);
    assert_eq!(r.replay_rows().await, theirs, "their row is untouched");
}

/// The key is (actor, intent, key): on another pending intent it is a new, fully gated decision.
#[tokio::test]
async fn same_key_other_intent_runs_gate_fresh_ac2705() {
    let r = rig(&[1, 2, 3]).await;
    let (start, _) = r.money().await;
    let first = r.post(1, KEY, APPROVE).await;
    assert_eq!(first.json()["outcome"], "placed");
    let row_one = r.replay_rows().await;
    let r = restart(r).await;
    let before = r.moved().await;

    r.set_gate(GateOutcome::Block(BLOCK_REASON.into()));
    let two = r.post(2, KEY, APPROVE).await;
    assert_eq!(two.status, 200, "{}", two.json());
    assert_eq!(two.json()["outcome"], "blocked");
    assert_eq!(two.json()["detail"], BLOCK_REASON);
    let m = r.moved().await;
    assert_eq!(m.gate_runs, before.gate_runs + 1);
    assert_eq!(m.quote_calls, before.quote_calls + 1);
    assert_eq!(m.ledger, before.ledger);
    assert_eq!(position(&r).await, one_fill(start));
    let rows = r.replay_rows().await;
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0], row_one[0], "intent 1's row is untouched");

    // A different decision under the same key on a third intent is not a 422 either.
    r.heal();
    let three = r.post(3, KEY, DECLINE).await;
    assert_eq!(three.status, 200, "{}", three.json());
    assert_eq!(three.json()["outcome"], "declined");
    let unknown = r.post(99, KEY, APPROVE).await;
    assert_eq!(unknown.status, 404, "{}", unknown.json());
    assert_eq!(unknown.json()["code"], "not_found");
    assert_eq!(r.replay_rows().await.len(), 3);
    assert_eq!(r.placed(), 1);
}

#[tokio::test]
async fn bad_key_is_422_and_never_stored_ac2705() {
    let r = rig(&[1]).await;
    let before = r.moved().await;
    let long = "k".repeat(65);
    for key in ["short12", "has space in key", long.as_str()] {
        let res = r.post(1, key, APPROVE).await;
        assert_eq!(res.status, 422, "{key}: {}", res.json());
        assert_eq!(res.json()["errors"][0]["field"], "Idempotency-Key", "{key}");
    }
    assert_nothing_ran(&r.moved().await, &before, "bad key");
    assert_eq!(r.replay_rows().await, Vec::<String>::new());
}

/// The bounds themselves are accepted, stored and replayed: 8 and 64 bytes.
#[tokio::test]
async fn shortest_and_longest_key_are_stored_and_replayed_ac2705() {
    let r = rig(&[1, 2]).await;
    for (id, len) in [(1, 8), (2, 64)] {
        let key = "k".repeat(len);
        let first = r.post(id, &key, DECLINE).await;
        assert_eq!(first.status, 200, "{len} bytes: {}", first.json());
        let before = r.moved().await;
        assert_eq!(r.post(id, &key, DECLINE).await, first, "{len} bytes");
        assert_nothing_ran(&r.moved().await, &before, "key bound");
    }
    assert_eq!(r.replay_rows().await.len(), 2);
}

/// A gate reason the store cannot hold (over 500 bytes, or with a newline) never turns the real
/// reply into an error, and never lets the order be decided again.
#[tokio::test]
async fn unstorable_detail_never_blocks_or_leaks_ac2705_ac2706() {
    capture_logs();
    let long = format!("cap {}", "q".repeat(600));
    for reason in [long.as_str(), "line one\nsecret-marker-7q"] {
        let r = rig(&[1]).await;
        r.set_gate(GateOutcome::Block(reason.to_owned()));
        let first = r.post(1, KEY, APPROVE).await;
        assert_eq!(first.status, 200, "{}", first.json());
        assert_eq!(first.json()["outcome"], "blocked");
        r.heal();
        let r = restart(r).await;
        let before = r.moved().await;
        let again = r.post(1, KEY, APPROVE).await;
        if again != first {
            assert_refused_as_decided(&again, "unstorable detail");
        }
        assert_nothing_ran(&r.moved().await, &before, "unstorable detail");
        assert_eq!(r.placed(), 0);
    }
    for (level, line) in events() {
        if level <= tracing::Level::WARN {
            for banned in [KEY, "secret-marker-7q", "qqqqqqqqqqqqqqqqqqqq"] {
                assert!(!line.contains(banned), "log holds {banned}: {line}");
            }
        }
    }
}

// ---- AC-2706: written before sent; store failures ----------------------------------------------

/// No yield and no poll between the reply and the read: the row is there when the reply is.
#[tokio::test]
async fn reply_is_stored_before_it_is_sent_ac2706() {
    for c in finishing_cases() {
        let name = c.name;
        let r = rig(&[1]).await;
        (c.arrange)(&r);
        assert_eq!(r.post(1, KEY, c.body).await.status, 200, "{name}");
        let rows = r.replay_rows().await;
        assert_eq!(rows.len(), 1, "{name}: {rows:?}");
        assert!(
            rows[0].contains(&format!("'{}'", c.outcome)),
            "{name}: {rows:?}"
        );
        assert!(rows[0].contains(&format!("'{KEY}'")), "{name}: {rows:?}");
        // Stamped by the app's clock (the rig's), in IST.
        assert!(rows[0].contains("'2026-11-19T11:"), "{name}: {rows:?}");
    }
}

/// A write that only races the reply can win the test above; a slow insert cannot.
#[tokio::test]
async fn a_slow_reply_write_finishes_before_the_reply_ac2706() {
    let c = finishing_cases().remove(0);
    let r = rig(&[1]).await;
    (c.arrange)(&r);
    r.sql(&[
        "CREATE TRIGGER test_slow_put BEFORE INSERT ON decision_replays BEGIN \
             SELECT count(*) FROM (WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL \
             SELECT x + 1 FROM n WHERE x < 3000000) SELECT x FROM n); END",
    ])
    .await;
    assert_eq!(r.post(1, KEY, c.body).await.status, 200);
    assert_eq!(r.replay_rows().await.len(), 1);
}

#[tokio::test]
async fn dropped_request_still_persists_reply_ac2706() {
    let r = rig(&[1]).await;
    let (start, _) = r.money().await;
    r.drop_mid_send().await;
    assert_eq!(r.replay_rows().await.len(), 1);
    let r = restart(r).await;
    let before = r.moved().await;
    let retry = r.post(1, KEY, APPROVE).await;
    assert_eq!(retry.status, 200, "{}", retry.json());
    assert_eq!(retry.json()["outcome"], "placed");
    assert_nothing_ran(&r.moved().await, &before, "retry after drop");
    assert_eq!(r.placed(), 1);
    assert_eq!(position(&r).await, one_fill(start));
}

#[tokio::test]
async fn replay_write_failure_still_sends_the_real_reply_ac2706() {
    capture_logs();
    for (n, (name, body, outcome, sent)) in [
        ("placed", APPROVE, "placed", 1),
        ("declined", DECLINE, "declined", 0),
    ]
    .into_iter()
    .enumerate()
    {
        let id = 0xabc7 + n as u128;
        let r = rig(&[id]).await;
        let (start, _) = r.money().await;
        r.break_replay_writes().await;
        EVENTS.with(|e| e.borrow_mut().clear());

        let first = r.post(id, KEY, body).await;
        assert_eq!(first.status, 200, "{name}: {}", first.json());
        assert_eq!(first.json()["outcome"], outcome, "{name}");

        let seen = events();
        let intent = IntentId(id).to_string();
        let lines: Vec<&String> = seen
            .iter()
            .filter(|(level, line)| *level <= tracing::Level::WARN && line.contains(&intent))
            .map(|(_, line)| line)
            .collect();
        assert_eq!(lines.len(), 1, "{name}: one log line, got {seen:?}");
        let lower = lines[0].to_lowercase();
        assert!(
            lower.contains("unavailable") || lower.contains("storage"),
            "{name}: no error category in {lower}"
        );
        let db = r.db.display().to_string();
        let token = r.cookie.split_once('=').unwrap().1.to_owned();
        for (_, line) in &seen {
            for banned in [
                KEY,
                "forced-write-failure-text",
                db.as_str(),
                token.as_str(),
            ] {
                assert!(!line.contains(banned), "{name}: log holds {banned}: {line}");
            }
        }

        assert!(r.replay_rows().await.is_empty(), "{name}");
        r.heal_replay_writes().await;
        let money = position(&r).await;
        if sent == 1 {
            assert_eq!(money, one_fill(start), "{name}: debited once");
        } else {
            assert_eq!(money, (start, Decimal::ZERO, "0".into()), "{name}");
        }
        let before = r.moved().await;
        assert_already_decided(&r.post(id, KEY, body).await, name);
        assert_nothing_ran(&r.moved().await, &before, name);

        let r = restart(r).await;
        let before = r.moved().await;
        assert_refused_as_decided(&r.post(id, KEY, body).await, name);
        assert_nothing_ran(&r.moved().await, &before, name);
        assert_eq!(r.placed(), sent, "{name}");
        assert_eq!(position(&r).await, money, "{name}");
    }
}

/// A real 500 `decision_unconfirmed` stays that 500 when it cannot be stored: never "retry".
#[tokio::test]
async fn replay_write_failure_keeps_the_unconfirmed_reply_ac2706() {
    let r = rig(&[1]).await;
    r.break_replay_writes().await;
    r.fail_advance(Some("sent"));
    assert_unconfirmed(&r.post(1, KEY, APPROVE).await, "write failed");
    r.heal();
    r.heal_replay_writes().await;
    assert_already_decided(&r.post(1, KEY, APPROVE).await, "retry");
    assert_eq!(r.placed(), 0);
}

/// The row under test points at a STILL PENDING intent, so falling through to the pipeline would
/// place an order and fail here.
#[tokio::test]
async fn unreadable_replay_row_is_503_and_sends_nothing_ac2706() {
    for (name, damage) in [
        ("bad written_at", Some("written_at = 'garbage'")),
        ("unknown outcome code", Some("outcome = 'weird_outcome'")),
        ("unknown decision code", Some("decision = 'maybe'")),
        ("read error", None),
    ] {
        let r = rig(&[1, 2]).await;
        // A real row for intent 1, then moved to intent 2 whatever form the id is stored in.
        assert_eq!(r.post(1, KEY, DECLINE).await.status, 200, "{name}");
        r.tamper_replays(
            "decision = 'approve', intent_id = substr(intent_id, 1, length(intent_id) - 1) || '2'",
        )
        .await;
        if let Some(set) = damage {
            r.tamper_replays(set).await;
        }
        let rows = r.replay_rows().await;
        if damage.is_none() {
            r.sql(&["ALTER TABLE decision_replays RENAME TO decision_replays_gone"])
                .await;
        }
        let before = r.moved().await;
        for _ in 0..2 {
            let res = r.post(2, KEY, APPROVE).await;
            assert_eq!(res.status, 503, "{name}: {}", res.json());
            assert_eq!(res.content_type, "application/problem+json", "{name}");
            assert_eq!(res.json()["code"], "storage_unavailable", "{name}");
            let text = res.json().to_string().to_lowercase();
            for banned in ["decision_replays", "sqlite", "select ", "garbage", "t.db"] {
                assert!(
                    !text.contains(banned),
                    "{name}: body holds {banned}: {text}"
                );
            }
        }
        assert_nothing_ran(&r.moved().await, &before, name);
        assert_eq!(r.placed(), 0, "{name}");
        assert_eq!(r.state_of(2).await, "pending_approval", "{name}");
        if damage.is_none() {
            r.sql(&["ALTER TABLE decision_replays_gone RENAME TO decision_replays"])
                .await;
        }
        assert_eq!(r.replay_rows().await, rows, "{name}: row not overwritten");
    }
}

// ---- AC-2707: retention is the loaded hard ceiling ---------------------------------------------

#[tokio::test]
async fn aged_out_key_retry_is_409_not_second_order_ac2707() {
    let r = rig_with(&[1, 2, 3], &short_ceiling()).await;
    let (start, _) = r.money().await;
    let first = r.post(1, KEY, APPROVE).await;
    assert_eq!(first.json()["outcome"], "placed");

    // Exactly the ceiling old (past the 120 s approval TTL): a write purges nothing of it.
    secs(&r, 600);
    assert_eq!(r.post(2, KEY, DECLINE).await.status, 200);
    assert_eq!(r.post(1, KEY, APPROVE).await, first, "at the ceiling");
    assert_eq!(r.replay_rows().await.len(), 2);

    secs(&r, 1);
    assert_eq!(r.post(3, KEY, DECLINE).await.status, 200);
    assert_eq!(r.replay_rows().await.len(), 2, "the 601 s old row is gone");
    let before = r.moved().await;
    assert_already_decided(&r.post(1, KEY, APPROVE).await, "aged out");
    assert_nothing_ran(&r.moved().await, &before, "aged out");
    assert_eq!(r.placed(), 1);
    assert_eq!(position(&r).await, one_fill(start));
}

#[tokio::test]
async fn write_purges_aged_rows_ac2707() {
    let r = rig_with(&[1, 2, 3, 4], &short_ceiling()).await;
    assert_eq!(r.post(1, KEY, DECLINE).await.status, 200);
    secs(&r, 1);
    assert_eq!(r.post(2, KEY, DECLINE).await.status, 200);
    let both = r.replay_rows().await;
    assert_eq!(both.len(), 2);

    // Row 1 is 601 s old, row 2 exactly 600 s.
    secs(&r, 600);
    assert_eq!(r.post(3, KEY, DECLINE).await.status, 200);
    let rows = r.replay_rows().await;
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(!rows.contains(&both[0]), "aged row removed: {rows:?}");
    assert!(rows.contains(&both[1]), "row at the cutoff kept: {rows:?}");

    // A failing purge changes neither the reply nor whether the new row is kept.
    r.break_replay_purge().await;
    secs(&r, 1000);
    let reply = r.post(4, KEY, DECLINE).await;
    assert_eq!(reply.status, 200, "{}", reply.json());
    assert_eq!(r.replay_rows().await.len(), 3, "new row stored");
    assert_eq!(r.post(4, KEY, DECLINE).await, reply);
}

/// The real startup path over the same database.
async fn start_runtime(r: &Rig) -> Runtime {
    let config = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
    let calendar =
        MarketCalendar::from_config(&load::<CalendarConfig>(&config).expect("calendar config"));
    let clock: Arc<dyn Clock> = r.clock.clone();
    bazaar_server::runtime::start(&r.db, &r.risk_toml, &config, clock, calendar)
        .await
        .unwrap_or_else(|e| panic!("start failed: {e}"))
}

#[tokio::test]
async fn start_purges_aged_replies_before_serving_ac2707() {
    // Declines only: a start refuses a ledger with open paper lots.
    let r = rig_with(&[1, 2], &short_ceiling()).await;
    assert_eq!(r.post(1, KEY, DECLINE).await.status, 200);
    secs(&r, 1);
    let kept = r.post(2, KEY, DECLINE).await;
    assert_eq!(kept.status, 200);
    let both = r.replay_rows().await;
    assert_eq!(both.len(), 2, "both declines are stored");
    secs(&r, 600);

    start_runtime(&r).await;

    let rows = r.replay_rows().await;
    assert_eq!(rows, both[1..], "601 s old purged, 600 s old kept");
    let r = restart(r).await;
    assert_eq!(r.post(2, KEY, DECLINE).await, kept);
    assert_refused_as_decided(&r.post(1, KEY, DECLINE).await, "purged at start");
    assert_eq!(r.placed(), 0);
}

#[tokio::test]
async fn start_purge_failure_logs_and_starts_ac2707() {
    capture_logs();
    let r = rig_with(&[1], &short_ceiling()).await;
    let first = r.post(1, KEY, DECLINE).await;
    assert_eq!(first.status, 200);
    let old = r.replay_rows().await;
    secs(&r, 601);
    r.break_replay_purge().await;
    EVENTS.with(|e| e.borrow_mut().clear());

    start_runtime(&r).await;

    let seen = events();
    let purge_lines = seen
        .iter()
        .filter(|(level, line)| {
            *level <= tracing::Level::WARN && line.to_lowercase().contains("purge")
        })
        .count();
    assert_eq!(
        purge_lines, 1,
        "one log line for the failed purge: {seen:?}"
    );
    assert_eq!(r.replay_rows().await, old, "nothing was removed");

    seed_pending(&r, 3).await;
    let r = restart(r).await;
    assert_eq!(
        r.post(1, KEY, DECLINE).await,
        first,
        "surviving row replays"
    );
    assert_eq!(r.placed(), 0);

    r.heal_replay_purge().await;
    let next = r.post(3, KEY, DECLINE).await;
    assert_eq!(next.status, 200, "{}", next.json());
    let rows = r.replay_rows().await;
    assert_eq!(
        rows.len(),
        1,
        "the next write purged the aged row: {rows:?}"
    );
    assert_ne!(rows, old);
}

fn rust_files(dir: PathBuf, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            rust_files(p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn no_in_memory_replay_cache_left_ac2707() {
    let mut files = Vec::new();
    rust_files(
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src")),
        &mut files,
    );
    assert!(files.len() >= 8, "scanned {} files", files.len());
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        for gone in ["IdempotencyCache", "IDEMPOTENCY_CAP"] {
            assert!(!text.contains(gone), "{} still has {gone}", f.display());
        }
    }
    assert!(
        include_str!("../src/main.rs").contains("with_decision_replays("),
        "the binary must wire the stored replies"
    );
}

/// A pipeline without the stored replies must never decide: nothing would stop a second order
/// after a restart.
#[tokio::test]
async fn decision_route_without_replay_store_fails_closed_ac2706_ac2707() {
    let mut r = rig(&[1]).await;
    let (handle, clock) = (r.handle.clone(), r.clock.clone());
    r.app = common::TestApp::with_state(false, move |mut s| {
        s.clock = clock;
        s.with_pipeline(handle, Arc::new(QuietKill))
    });
    (r.cookie, r.csrf) = sign_in(&r.app).await;
    let before = r.moved().await;
    let money = position(&r).await;

    for body in [APPROVE, DECLINE] {
        let reply = r.post(1, KEY, body).await;
        assert_eq!(reply.status, 503, "{body}: {}", reply.json());
        assert_eq!(reply.json()["code"], "storage_unavailable", "{body}");
    }

    assert_nothing_ran(&r.moved().await, &before, "no replay store");
    assert_eq!(r.state_of(1).await, "pending_approval");
    assert_eq!(position(&r).await, money);
    assert_eq!(r.replay_rows().await, Vec::<String>::new());
}

/// The retention the binary uses is the loaded `[hard_limits] max_approval_ttl_secs`: the start
/// reports the value it purged with, and `main.rs` hands that to the route.
#[tokio::test]
async fn main_wires_replay_retention_from_hard_ceiling_ac2707() {
    let r = rig_with(&[], &short_ceiling()).await;
    let rt = start_runtime(&r).await;
    assert_eq!(rt.replay_retention_secs, 600);

    let main: String = include_str!("../src/main.rs").split_whitespace().collect();
    let calls: Vec<&str> = main.split("with_decision_replays(").skip(1).collect();
    assert_eq!(calls.len(), 1, "wired exactly once");
    let mut depth = 0;
    let end = calls[0]
        .find(|c| {
            match c {
                '(' => depth += 1,
                ')' if depth == 0 => return true,
                ')' => depth -= 1,
                _ => {}
            }
            false
        })
        .expect("closing paren");
    let args = calls[0][..end].trim_end_matches(',');
    let (_, retention) = args.rsplit_once(',').expect("two arguments");
    assert!(
        retention == "rt.replay_retention_secs"
            || retention.ends_with(".hard_limits.max_approval_ttl_secs"),
        "main.rs must pass the loaded hard ceiling, not `{retention}`"
    );
}

/// The riskiest key: an approve that was recorded but never sent. Once its reply has aged out,
/// the restart must have closed the order too, so the same key cannot place it.
#[tokio::test]
async fn aged_out_unconfirmed_key_never_resumes_after_restart_ac2707_ac2705() {
    let r = rig_with(&[1], &short_ceiling()).await;
    let (start, _) = r.money().await;
    r.fail_advance(Some("sent"));
    assert_unconfirmed(&r.post(1, KEY, APPROVE).await, "send write fails");
    assert_eq!(r.state_of(1).await, "approved");
    assert_eq!(r.replay_rows().await.len(), 1, "stored");
    r.heal();
    secs(&r, 601);

    let rt = start_runtime(&r).await;
    assert_eq!(rt.report.resumed, 0, "{:?}", rt.report);
    assert!(r.replay_rows().await.is_empty(), "purged at start");
    let state = r.state_of(1).await;
    assert!(state == "blocked" || state == "expired", "{state}");
    drop(rt);

    let r = restart(r).await;
    let before = r.moved().await;
    assert_refused_as_decided(&r.post(1, KEY, APPROVE).await, "aged out, unsent");
    assert_nothing_ran(&r.moved().await, &before, "aged out, unsent");
    assert_eq!(r.state_of(1).await, state);
    assert_eq!(r.placed(), 0);
    assert_eq!(position(&r).await, (start, Decimal::ZERO, "0".into()));
}

// ---- AC-2709: docs -----------------------------------------------------------------------------

#[test]
fn route_doc_and_finish_doc_say_replies_persist_ac2709() {
    let doc = serde_json::to_value(bazaar_server::openapi::document()).unwrap();
    let post = &doc["paths"]["/api/v1/approvals/{id}/decision"]["post"];
    let text = format!("{} {}", post["summary"], post["description"]).to_lowercase();
    assert!(text.contains("max_approval_ttl_secs"), "route doc: {text}");
    assert!(text.contains("restart"), "route doc: {text}");
    for stale in ["in memory", "256", "evict"] {
        assert!(
            !text.contains(stale),
            "route doc still says {stale}: {text}"
        );
    }

    let source = include_str!("../src/routes/approvals.rs");
    let at = source.find("fn finish(").expect("fn finish");
    let mut lines: Vec<&str> = source[..at]
        .lines()
        .rev()
        .skip_while(|l| !l.trim_start().starts_with("///"))
        .take_while(|l| l.trim_start().starts_with("///"))
        .collect();
    lines.reverse();
    let finish_doc = lines.join(" ").to_lowercase();
    assert!(finish_doc.contains("max_approval_ttl_secs"), "{finish_doc}");
    assert!(finish_doc.contains("restart"), "{finish_doc}");
}

#[test]
fn f10_record_says_persisted_decision_keys_done_ac2709() {
    let record = include_str!("../../../docs/features/F10-execution-pipeline.md");
    for id in ["CR-183-4", "RISK-144-7"] {
        assert!(
            record.lines().any(|l| l.contains(id)
                && l.contains("persisted decision keys done in 27b2; propose keys: slice 27b4")),
            "{id} line is not updated in the F10 record"
        );
    }
}

/// `ExecError` text never reaches a stored reply: only the fixed category does.
#[tokio::test]
async fn stored_reply_holds_no_executor_text_ac2706() {
    let r = rig(&[1]).await;
    r.fail_place(Some(ExecError::InvalidInput("raw-exec-text-7z")));
    let first = r.post(1, KEY, APPROVE).await;
    assert_eq!(first.json()["outcome"], "exec_failed", "{}", first.json());
    let rows = r.replay_rows().await;
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].contains("raw-exec-text-7z"), "{rows:?}");
}
