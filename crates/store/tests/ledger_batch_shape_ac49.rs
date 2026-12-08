//! F10 slice 10 / 2c2 acceptance (AC-49), the cases `ledger_batch_shape.rs` leaves open: near-miss
//! kinds in either place (TL-1, TL-4), shape decided before the session check, the port entry
//! points, and the whole ledger (every session's rows and `MAX(id)`) unchanged on refusal.
//!
//! Every line passes the per-line checks, so `Other` can only be the shape rule; the session rule
//! answers `Conflict`.
#![allow(clippy::unwrap_used)]

use bazaar_core::ports::{AuditDraft, LedgerEntry, LedgerFill, PaperLedgerRepo, RepoError};
use bazaar_store::SqliteStore;
use chrono::NaiveDate;
use rust_decimal::Decimal;

const TS: &str = "2026-03-02T09:00:00+05:30";

/// Not the production hash: the store is opened without chain verification.
fn chain(prev: &[u8; 32], seq: u64, _: &AuditDraft) -> [u8; 32] {
    let mut h = *prev;
    h[0] = u8::try_from(seq % 251).unwrap();
    h
}

/// A line of `kind` for session 1; exactly `buy` and `sell` carry a fill.
fn line(kind: &str) -> LedgerEntry {
    let fill = matches!(kind, "buy" | "sell").then(|| LedgerFill {
        symbol: "INFY".into(),
        qty: 10,
        product: "cnc".into(),
    });
    LedgerEntry {
        epoch: 1,
        kind: kind.into(),
        amount: Decimal::from(if kind == "sell" { 1_000 } else { -20 }),
        ref_id: Some(7),
        ts_ist_rfc3339: TS.into(),
        fill,
    }
}

async fn opened() -> SqliteStore {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let mut opening = line("opening");
    opening.amount = Decimal::from(100_000);
    opening.ref_id = None;
    let draft = AuditDraft {
        ts_ist_rfc3339: TS.into(),
        actor: "tester".into(),
        kind: "paper_reset".into(),
        payload: "{\"epoch\":1}".into(),
    };
    let got = store.ledger_new_epoch(&opening, 0, &draft, chain).await;
    assert_eq!(got, Ok(1));
    store
}

/// Every stored line of every session, and the highest line id.
async fn whole_ledger(store: &SqliteStore) -> (Vec<LedgerEntry>, u64) {
    let all = store.ledger_lines_since(NaiveDate::MIN).await.unwrap();
    (all.lines, all.tail)
}

#[tokio::test]
async fn append_refuses_near_miss_kinds_in_either_place_ac49() {
    let store = opened().await;
    let before = whole_ledger(&store).await;
    for trade in ["buy", "sell"] {
        for first in ["CHARGE", "Charge", "charge ", " charge", "fee"] {
            let got = store.ledger_append_many(&[line(first), line(trade)]).await;
            assert_eq!(got, Err(RepoError::Other), "[{first:?}, {trade}]");
            assert_eq!(whole_ledger(&store).await, before, "[{first:?}, {trade}]");
        }
    }
    for second in ["SELL", "Sell", "sell ", " buy", "note", "fee"] {
        let got = store
            .ledger_append_many(&[line("charge"), line(second)])
            .await;
        assert_eq!(got, Err(RepoError::Other), "[charge, {second:?}]");
        assert_eq!(whole_ledger(&store).await, before, "[charge, {second:?}]");
    }
    // Two different trades are still not [charge, trade].
    for (first, second) in [("buy", "sell"), ("sell", "buy")] {
        let got = store.ledger_append_many(&[line(first), line(second)]).await;
        assert_eq!(got, Err(RepoError::Other), "[{first}, {second}]");
        assert_eq!(whole_ledger(&store).await, before, "[{first}, {second}]");
    }
}

#[tokio::test]
async fn append_shape_is_decided_before_the_session_check_ac49() {
    // No session at all: the session rule would refuse anything with `Conflict`.
    let store = SqliteStore::open_in_memory().await.unwrap();
    let (c, t) = (line("charge"), line("buy"));
    for (case, batch) in [
        ("empty", vec![]),
        ("lone charge", vec![c.clone()]),
        ("lone trade", vec![t.clone()]),
        ("trade first", vec![t.clone(), c.clone()]),
        ("longer", vec![c.clone(), t.clone(), t.clone()]),
    ] {
        let got = store.ledger_append_many(&batch).await;
        assert_eq!(got, Err(RepoError::Other), "{case}");
    }
    let got = store.ledger_append_many(&[c, t]).await;
    assert_eq!(got, Err(RepoError::Conflict));
    assert_eq!(whole_ledger(&store).await, (vec![], 0));
}

#[tokio::test]
async fn port_append_and_append_many_refuse_unpaired_batches_ac49() {
    let store = opened().await;
    let before = whole_ledger(&store).await;
    let (c, t) = (line("charge"), line("sell"));
    for lone in [c.clone(), t.clone()] {
        let kind = lone.kind.clone();
        let got = PaperLedgerRepo::append(&store, lone).await;
        assert_eq!(got, Err(RepoError::Other), "{kind}");
        assert_eq!(whole_ledger(&store).await, before, "{kind}");
    }
    for (case, batch) in [
        ("empty", vec![]),
        ("trade first", vec![t.clone(), c.clone()]),
    ] {
        let got = PaperLedgerRepo::append_many(&store, batch).await;
        assert_eq!(got, Err(RepoError::Other), "{case}");
        assert_eq!(whole_ledger(&store).await, before, "{case}");
    }
    // Control: the pair goes through the same entry point and adds exactly its two lines.
    let got = PaperLedgerRepo::append_many(&store, vec![c.clone(), t.clone()]).await;
    assert_eq!(got, Ok(()));
    let (lines, tail) = whole_ledger(&store).await;
    assert_eq!(lines[before.0.len()..], [c, t]);
    assert_eq!(tail, before.1 + 2);
}
