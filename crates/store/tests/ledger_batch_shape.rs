//! F10 slice 10 / 2c2 acceptance (AC-49): the only batch `ledger_append_many` takes is
//! [charge, buy|sell] with one `ref_id` and session (test-list TL-1, TL-2, TL-4).
//!
//! Unless a test says otherwise every line passes the per-line checks, so `Other` can only be the
//! shape rule; a well-shaped pair for a session that is not active is `Conflict`. "Nothing
//! written" is `COUNT(*)` and `MAX(id)` over all sessions, read on a raw connection.
#![allow(clippy::unwrap_used)]

use bazaar_core::ports::{AuditDraft, LedgerEntry, LedgerFill, PaperLedgerRepo, RepoError};
use bazaar_store::SqliteStore;
use rust_decimal::Decimal;
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;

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

/// A temp file database: the store and a raw connection to it.
struct Db {
    _dir: tempfile::TempDir,
    store: SqliteStore,
    raw: SqlitePool,
}

impl Db {
    /// No session yet.
    async fn empty() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let store = SqliteStore::open(&path).await.unwrap();
        let opts = SqliteConnectOptions::new().filename(&path);
        let raw = SqlitePool::connect_with(opts).await.unwrap();
        Self {
            _dir: dir,
            store,
            raw,
        }
    }

    /// Session 1 open and active.
    async fn opened() -> Self {
        let db = Self::empty().await;
        let mut opening = line("opening", None, 1);
        opening.amount = Decimal::from(100_000);
        let draft = AuditDraft {
            ts_ist_rfc3339: TS.into(),
            actor: "tester".into(),
            kind: "paper_reset".into(),
            payload: "{\"epoch\":1}".into(),
        };
        let got = db.store.ledger_new_epoch(&opening, 0, &draft, chain).await;
        assert_eq!(got, Ok(1));
        db
    }

    /// (`COUNT(*)`, `MAX(id)`) of the whole ledger.
    async fn rows(&self) -> (i64, i64) {
        sqlx::query_as("SELECT COUNT(*), COALESCE(MAX(id), 0) FROM paper_ledger")
            .fetch_one(&self.raw)
            .await
            .unwrap()
    }

    async fn refused(&self, batch: &[LedgerEntry], want: RepoError, case: &str) {
        let before = self.rows().await;
        let got = self.store.ledger_append_many(batch).await;
        assert_eq!(got, Err(want), "{case}");
        assert_eq!(self.rows().await, before, "{case}");
    }
}

#[tokio::test]
async fn append_refuses_unpaired_charge_trade_batch_ac49() {
    let db = Db::opened().await;
    for kind in ["buy", "sell"] {
        let c = line("charge", Some(7), 1);
        let t = line(kind, Some(7), 1);
        let charge = |ref_id, epoch| line("charge", ref_id, epoch);
        let trade = |ref_id, epoch| line(kind, ref_id, epoch);
        let other = |k: &str| line(k, Some(7), 1);
        for (case, batch) in [
            ("empty", vec![]),
            ("lone charge", vec![c.clone()]),
            ("lone trade", vec![t.clone()]),
            ("trade first", vec![t.clone(), c.clone()]),
            ("two charges", vec![c.clone(), c.clone()]),
            ("two trades", vec![t.clone(), t.clone()]),
            ("buy then sell", vec![other("buy"), other("sell")]),
            ("sell then buy", vec![other("sell"), other("buy")]),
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
            ("kind ' buy'", vec![c.clone(), other(" buy")]),
            ("kind SELL", vec![c.clone(), other("SELL")]),
            ("kind Sell", vec![c.clone(), other("Sell")]),
            ("kind 'sell '", vec![c.clone(), other("sell ")]),
            ("note as the trade", vec![c.clone(), other("note")]),
            ("opening as the trade", vec![c.clone(), other("opening")]),
            ("kind CHARGE", vec![other("CHARGE"), t.clone()]),
            ("kind Charge", vec![other("Charge"), t.clone()]),
            ("kind 'charge '", vec![other("charge "), t.clone()]),
            ("kind ' charge'", vec![other(" charge"), t.clone()]),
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
            db.refused(&batch, RepoError::Other, &format!("{kind}: {case}"))
                .await;
        }
        // The single-line entry point is held to the same rule.
        for lone in [&c, &t] {
            let before = db.rows().await;
            let got = db.store.ledger_append(lone).await;
            assert_eq!(got, Err(RepoError::Other), "{}", lone.kind);
            assert_eq!(db.rows().await, before, "{}", lone.kind);
        }
        // The session rule, not shape.
        let stale = [charge(Some(7), 2), trade(Some(7), 2)];
        db.refused(&stale, RepoError::Conflict, kind).await;

        // Control: the pair is stored, exactly its two lines.
        let (count, max) = db.rows().await;
        let pair = [c, t];
        assert_eq!(db.store.ledger_append_many(&pair).await, Ok(()), "{kind}");
        assert_eq!(db.rows().await, (count + 2, max + 2), "{kind}");
        let now = db.store.ledger_current_epoch().await.unwrap();
        assert_eq!(now[now.len() - 2..], pair);
    }
}

#[tokio::test]
async fn append_shape_is_decided_before_the_session_check_ac49() {
    // Session 1 active, every line for session 2; then a ledger with no session at all.
    let stale = (Db::opened().await, 2);
    let fresh = (Db::empty().await, 1);
    for (db, epoch) in [stale, fresh] {
        let c = line("charge", Some(7), epoch);
        let t = line("buy", Some(7), epoch);
        for (case, batch) in [
            ("lone charge", vec![c.clone()]),
            ("lone trade", vec![t.clone()]),
            ("trade first", vec![t.clone(), c.clone()]),
            (
                "ref_id differs",
                vec![c.clone(), line("buy", Some(8), epoch)],
            ),
            (
                "two pairs",
                vec![c.clone(), t.clone(), c.clone(), t.clone()],
            ),
        ] {
            db.refused(&batch, RepoError::Other, &format!("{epoch}: {case}"))
                .await;
        }
        db.refused(&[c, t], RepoError::Conflict, "well-shaped pair")
            .await;
    }
}

/// The trait calls `PaperAccount` makes, not the inherent methods.
#[tokio::test]
async fn port_append_and_append_many_refuse_unpaired_batches_ac49() {
    let db = Db::opened().await;
    let before = db.rows().await;
    let c = line("charge", Some(7), 1);
    let t = line("buy", Some(7), 1);
    for lone in [c.clone(), t.clone()] {
        let kind = lone.kind.clone();
        let got = PaperLedgerRepo::append(&db.store, lone).await;
        assert_eq!(got, Err(RepoError::Other), "{kind}");
        assert_eq!(db.rows().await, before, "{kind}");
    }
    for (case, batch) in [
        ("empty", vec![]),
        ("lone charge", vec![c.clone()]),
        ("lone buy", vec![t.clone()]),
        ("trade first", vec![t.clone(), c.clone()]),
        (
            "two pairs",
            vec![c.clone(), t.clone(), c.clone(), t.clone()],
        ),
        ("ref_id differs", vec![c.clone(), line("buy", Some(8), 1)]),
        ("kind BUY", vec![c.clone(), line("BUY", Some(7), 1)]),
    ] {
        let got = PaperLedgerRepo::append_many(&db.store, batch).await;
        assert_eq!(got, Err(RepoError::Other), "{case}");
        assert_eq!(db.rows().await, before, "{case}");
    }
    let got = PaperLedgerRepo::append_many(&db.store, vec![c, t]).await;
    assert_eq!(got, Ok(()));
    assert_eq!(db.rows().await, (before.0 + 2, before.1 + 2));
}

/// The per-line checks still run first and still answer for themselves inside a pair.
#[tokio::test]
async fn per_line_rules_still_answer_inside_a_pair_ac49() {
    let db = Db::opened().await;
    let pair = [line("charge", Some(7), 1), line("buy", Some(7), 1)];
    for place in 0..2 {
        let mut long_ts = pair.clone();
        long_ts[place].ts_ist_rfc3339 = "x".repeat(65);
        db.refused(&long_ts, RepoError::TooLarge, "65-char ts")
            .await;
        let mut long_kind = pair.clone();
        long_kind[place].kind = "x".repeat(65);
        long_kind[place].fill = None;
        db.refused(&long_kind, RepoError::TooLarge, "65-char kind")
            .await;
    }
    // Session 0 is a line fault (`Other`), not a session `Conflict`.
    let zero = [line("charge", Some(7), 0), line("buy", Some(7), 0)];
    db.refused(&zero, RepoError::Other, "session 0").await;
    // Control: 64 characters is allowed.
    let mut at_cap = pair;
    for e in &mut at_cap {
        e.ts_ist_rfc3339 = "x".repeat(64);
    }
    assert_eq!(db.store.ledger_append_many(&at_cap).await, Ok(()));
}

#[tokio::test]
async fn failed_trade_insert_rolls_back_the_charge_ac49() {
    let db = Db::opened().await;
    sqlx::query(
        "CREATE TRIGGER test_fail_buy BEFORE INSERT ON paper_ledger WHEN NEW.kind = 'buy' \
         BEGIN SELECT RAISE(ABORT, 'test'); END",
    )
    .execute(&db.raw)
    .await
    .unwrap();
    let pair = [line("charge", Some(7), 1), line("buy", Some(7), 1)];
    db.refused(&pair, RepoError::Other, "second insert fails")
        .await;
    sqlx::query("DROP TRIGGER test_fail_buy")
        .execute(&db.raw)
        .await
        .unwrap();
    assert_eq!(db.store.ledger_append_many(&pair).await, Ok(()));
}
