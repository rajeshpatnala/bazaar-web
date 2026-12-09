//! F10 slice 10 / 2e: the two raw-INSERT rules deferred from 2c by name (TL-4, TL-5). Every
//! refused row is valid apart from the one value under test, and nothing is stored.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use bazaar_store::SqliteStore;
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;

const KIND_TEXT: &str = "paper_ledger unknown kind";
const SIGN_TEXT: &str = "paper_ledger amount sign invalid";

async fn open() -> (tempfile::TempDir, SqlitePool) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    drop(SqliteStore::open(&path).await.unwrap());
    let opts = SqliteConnectOptions::new().filename(&path);
    let raw = SqlitePool::connect_with(opts).await.unwrap();
    (dir, raw)
}

/// A line of `kind`; `buy` and `sell` carry valid fill fields, every other kind none.
async fn insert(raw: &SqlitePool, kind: &str, amount: &str) -> Result<(), String> {
    let trade = matches!(kind, "buy" | "sell");
    sqlx::query(
        "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist, symbol, qty, product) \
         VALUES (1, ?, ?, '7', 't', ?, ?, ?)",
    )
    .bind(kind.to_owned())
    .bind(amount.to_owned())
    .bind(trade.then_some("INFY"))
    .bind(trade.then_some(1_i64))
    .bind(trade.then_some("cnc"))
    .execute(raw)
    .await
    .map(|_| ())
    .map_err(|e| e.to_string())
}

async fn count(raw: &SqlitePool) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM paper_ledger")
        .fetch_one(raw)
        .await
        .unwrap()
}

async fn refused(raw: &SqlitePool, kind: &str, amount: &str, why: &str) {
    let case = format!("{kind:?} {amount:?}");
    let before = count(raw).await;
    let err = insert(raw, kind, amount).await.expect_err(&case);
    assert!(err.contains(why), "{case}: {err}");
    assert_eq!(count(raw).await, before, "{case}");
}

#[tokio::test]
async fn unknown_kind_cannot_dodge_fill_rule() {
    let (_dir, raw) = open().await;
    for kind in [
        "BUY", "Buy", "buy ", " buy", "buy\0x", "SELL", "Sell", "sell ", "Charge", "charge ",
        "Opening", "opening ", "note", "k",
    ] {
        // Negative and positive, so no sign rule can be what refuses it.
        for amount in ["-1", "1"] {
            refused(&raw, kind, amount, KIND_TEXT).await;
        }
    }
    for (kind, amount) in [
        ("opening", "100000"),
        ("charge", "-1"),
        ("buy", "-10"),
        ("sell", "10"),
    ] {
        assert_eq!(insert(&raw, kind, amount).await, Ok(()), "{kind}");
    }
}

#[tokio::test]
async fn fill_amount_sign_refused_by_trigger() {
    let (_dir, raw) = open().await;
    let zeros = ["0", "0.00", "-0", "-0.00"];
    for kind in ["charge", "buy"] {
        for amount in zeros.into_iter().chain(["1", "0.01", "1000.50"]) {
            refused(&raw, kind, amount, SIGN_TEXT).await;
        }
        // Not a plain decimal: never passes on its first character alone.
        for amount in [" -1", "-1e3", "-1\0x", "--1"] {
            refused(&raw, kind, amount, SIGN_TEXT).await;
        }
        // The smallest and a large debit: text amounts, so nothing is rounded to zero.
        for amount in [
            "-1",
            "-0.01",
            "-0.0000000000000000000000000001",
            "-100000000.05",
        ] {
            assert_eq!(insert(&raw, kind, amount).await, Ok(()), "{kind} {amount}");
        }
    }
    for amount in zeros.into_iter().chain(["-1", "-0.01", "-1000.50"]) {
        refused(&raw, "sell", amount, SIGN_TEXT).await;
    }
    for amount in [" 1", "+1", "1e3", "1\0x", "abc1"] {
        refused(&raw, "sell", amount, SIGN_TEXT).await;
    }
    for amount in [
        "1",
        "0.01",
        "0.0000000000000000000000000001",
        "100000000.05",
    ] {
        assert_eq!(insert(&raw, "sell", amount).await, Ok(()), "{amount}");
    }
}
