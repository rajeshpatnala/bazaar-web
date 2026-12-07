//! F10 slice 10 / 2c acceptance (AC-20): the only batch `ledger_append_many` takes is
//! [charge, buy|sell] with one `ref_id` and session. Its own file, so a split to 2c2 moves it
//! whole.
//!
//! Every line here passes the per-line checks, so a refusal can only be the shape rule
//! (`Other`); a well-shaped pair for a session that is not active is `Conflict`.
#![allow(clippy::unwrap_used)]

use bazaar_core::ports::{AuditDraft, LedgerEntry, LedgerFill, RepoError};
use bazaar_store::SqliteStore;
use rust_decimal::Decimal;

const TS: &str = "2026-03-02T09:00:00+05:30";

/// Not the production hash: the store is opened without chain verification.
fn chain(prev: &[u8; 32], seq: u64, _: &AuditDraft) -> [u8; 32] {
    let mut h = *prev;
    h[0] = u8::try_from(seq % 251).unwrap();
    h
}

/// A line of `kind`; exactly `buy` and `sell` carry a fill.
fn line(kind: &str, ref_id: Option<u128>, epoch: u32) -> LedgerEntry {
    let fill = matches!(kind, "buy" | "sell").then(|| LedgerFill {
        symbol: "INFY".into(),
        qty: 10,
        product: "cnc".into(),
    });
    LedgerEntry {
        epoch,
        kind: kind.into(),
        amount: Decimal::from(if kind == "sell" { 1_000 } else { -20 }),
        ref_id,
        ts_ist_rfc3339: TS.into(),
        fill,
    }
}

async fn opened() -> SqliteStore {
    let store = SqliteStore::open_in_memory().await.unwrap();
    let mut opening = line("opening", None, 1);
    opening.amount = Decimal::from(100_000);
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

#[tokio::test]
async fn append_refuses_unpaired_charge_trade_batch_ac20() {
    let store = opened().await;
    for kind in ["buy", "sell"] {
        let c = line("charge", Some(7), 1);
        let t = line(kind, Some(7), 1);
        let charge = |ref_id, epoch| line("charge", ref_id, epoch);
        let trade = |ref_id, epoch| line(kind, ref_id, epoch);
        let other = |k: &str| line(k, Some(7), 1);
        let before = store.ledger_current_epoch().await.unwrap();
        for (case, batch) in [
            ("empty", vec![]),
            ("lone charge", vec![c.clone()]),
            ("lone trade", vec![t.clone()]),
            ("trade first", vec![t.clone(), c.clone()]),
            ("two charges", vec![c.clone(), c.clone()]),
            ("two trades", vec![t.clone(), t.clone()]),
            (
                "two charges, one trade",
                vec![c.clone(), c.clone(), t.clone()],
            ),
            (
                "one charge, two trades",
                vec![c.clone(), t.clone(), t.clone()],
            ),
            (
                "charge after the pair",
                vec![c.clone(), t.clone(), c.clone()],
            ),
            (
                "two pairs",
                vec![c.clone(), t.clone(), c.clone(), t.clone()],
            ),
            ("kind BUY", vec![c.clone(), other("BUY")]),
            ("kind Buy", vec![c.clone(), other("Buy")]),
            ("kind 'buy '", vec![c.clone(), other("buy ")]),
            ("opening as the trade", vec![c.clone(), other("opening")]),
            ("note as the charge", vec![other("note"), t.clone()]),
            ("opening as the charge", vec![other("opening"), t.clone()]),
            ("ref_id differs", vec![c.clone(), trade(Some(8), 1)]),
            ("charge without ref_id", vec![charge(None, 1), t.clone()]),
            ("trade without ref_id", vec![c.clone(), trade(None, 1)]),
            ("no ref_id", vec![charge(None, 1), trade(None, 1)]),
            (
                "charge in another session",
                vec![charge(Some(7), 2), t.clone()],
            ),
            (
                "trade in another session",
                vec![c.clone(), trade(Some(7), 2)],
            ),
        ] {
            let got = store.ledger_append_many(&batch).await;
            assert_eq!(got, Err(RepoError::Other), "{kind}: {case}");
            let now = store.ledger_current_epoch().await.unwrap();
            assert_eq!(now, before, "{kind}: {case}");
        }
        // The single-line entry point is held to the same rule.
        for lone in [&c, &t] {
            let got = store.ledger_append(lone).await;
            assert_eq!(got, Err(RepoError::Other), "{}", lone.kind);
        }
        // The session rule, not shape.
        let stale = [charge(Some(7), 2), trade(Some(7), 2)];
        let got = store.ledger_append_many(&stale).await;
        assert_eq!(got, Err(RepoError::Conflict), "{kind}");
        assert_eq!(store.ledger_current_epoch().await.unwrap(), before);

        let pair = [c, t];
        assert_eq!(store.ledger_append_many(&pair).await, Ok(()), "{kind}");
        let now = store.ledger_current_epoch().await.unwrap();
        assert_eq!(now[before.len()..], pair);
    }
}
