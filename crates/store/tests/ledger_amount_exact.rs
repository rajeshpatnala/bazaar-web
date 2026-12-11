//! F10 slice 10 / 2d acceptance (AC-22, SEC-201-1): stored amount text is read exactly or the
//! read is `Corrupt`. Never rounded, trimmed or forgiven.
//!
//! One planted row per fresh database, valid apart from its amount text. The controls go in
//! the same way, so the amount is the only thing that can turn a read into `Corrupt`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use bazaar_core::ports::{AuditDraft, LedgerEntry, LedgerFill, RepoError};
use bazaar_store::SqliteStore;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;

const TS: &str = "2026-03-02T09:00:00+05:30";

/// Not the production hash: these stores are opened without chain verification.
fn chain(prev: &[u8; 32], seq: u64, _: &AuditDraft) -> [u8; 32] {
    let mut h = *prev;
    h[0] = u8::try_from(seq % 251).unwrap();
    h
}

struct Db {
    _dir: tempfile::TempDir,
    store: SqliteStore,
    raw: SqlitePool,
}

impl Db {
    /// A temp file database with session 1 open.
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let store = SqliteStore::open(&path).await.unwrap();
        let raw = SqlitePool::connect_with(SqliteConnectOptions::new().filename(&path))
            .await
            .unwrap();
        let opening = LedgerEntry {
            epoch: 1,
            kind: "opening".into(),
            amount: Decimal::from(100_000),
            ref_id: None,
            ts_ist_rfc3339: TS.into(),
            fill: None,
        };
        let audit = AuditDraft {
            ts_ist_rfc3339: TS.into(),
            actor: "tester".into(),
            kind: "paper_reset".into(),
            payload: "{\"epoch\":1}".into(),
        };
        let opened = store.ledger_new_epoch(&opening, 0, &audit, chain).await;
        assert_eq!(opened, Ok(1));
        Self {
            _dir: dir,
            store,
            raw,
        }
    }

    /// A raw `charge` line holding `amount` as it is. The sign trigger is dropped, so any text
    /// gets in, as from an older build or a damaged file.
    async fn with_amount(amount: &str) -> Self {
        let db = Self::new().await;
        sqlx::query("DROP TRIGGER paper_ledger_amount_sign")
            .execute(&db.raw)
            .await
            .unwrap();
        db.plant(amount).await;
        db
    }

    async fn plant(&self, amount: &str) {
        sqlx::query(
            "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist) \
             VALUES (1, 'charge', ?, '7', ?)",
        )
        .bind(amount.to_owned())
        .bind(TS)
        .execute(&self.raw)
        .await
        .unwrap_or_else(|e| panic!("plant {amount:?}: {e}"));
    }

    /// Every stored amount, byte for byte.
    async fn stored(&self) -> Vec<Vec<u8>> {
        sqlx::query_scalar("SELECT CAST(amount AS BLOB) FROM paper_ledger ORDER BY id")
            .fetch_all(&self.raw)
            .await
            .unwrap()
    }

    /// Both readers refuse the row as `Corrupt`, `lines_since` also from a later day, where
    /// the row is one it would filter out. Nothing stored changes.
    async fn refuses(&self, case: &str) {
        let before = self.stored().await;
        assert_eq!(before.len(), 2, "{case:?}: setup");
        let current = self.store.ledger_current_epoch().await;
        assert_eq!(current, Err(RepoError::Corrupt), "current_epoch {case:?}");
        for day in [1, 9] {
            let day = NaiveDate::from_ymd_opt(2026, 3, day).unwrap();
            let since = self.store.ledger_lines_since(day).await;
            assert_eq!(since, Err(RepoError::Corrupt), "lines_since {day} {case:?}");
        }
        assert_eq!(self.stored().await, before, "{case:?}");
    }
}

async fn all_refused(cases: &[&str]) {
    for amount in cases {
        Db::with_amount(amount).await.refuses(amount).await;
    }
}

#[tokio::test]
async fn ledger_amount_text_parsed_exactly_or_refused_excess_digits_ac22() {
    all_refused(&[
        // 29 and 30 fraction digits: `from_str` rounds these.
        "-1.00000000000000000000000000001",
        "-0.00000000000000000000000000001",
        "0.123456789012345678901234567891",
        // 29 significant digits. `Decimal` happens to hold these, so an exact parse alone
        // is not enough: the limit is 28.
        "12345678901234567890123456789",
        "-1234567890123456789012345678.9",
        "79228162514264337593543950335",
        // Past what `Decimal` holds at all.
        "79228162514264337593543950336",
        "-1234567890123456789012345678.91",
    ])
    .await;
}

#[tokio::test]
async fn ledger_amount_text_parsed_exactly_or_refused_forgiven_forms_ac22() {
    all_refused(&[
        // Exponent.
        "-1e3", "5e3", "5E+3", "1E-2", "-1.5e-2",
        // Sign prefix. A single leading minus is the only sign.
        "+1", "+5000", "-+1", "--1",
        // Whitespace, and a NUL that SQLite's own text functions stop at.
        " -1", "-1 ", " 5000", "5000 ", "5000\n", "\t5000", "5000\0",
        // Separators `rust_decimal` skips over.
        "5_000", "5000_", "-1_000", // Not a number.
        "-", "NaN", // Forms the store never writes.
        ".5", "-.5", "5.", "0x10", "-1_0",
    ])
    .await;
}

/// Controls: what is exact reads back with the same value and the same scale.
#[tokio::test]
async fn ledger_amount_text_parsed_exactly_or_refused_exact_text_is_read_ac22() {
    for amount in [
        "5000",
        "404",
        "-1.25",
        "-1000.50",
        "0.0001",
        // Past `MAX_SCALE`, but trailing zeros are exact: decoding is not the bounds check.
        "100000.000000",
        // 28 significant digits, and 28 places.
        "1234567890123456789012345678",
        "-123456789012345678901234.5678",
        "0.0000000000000000000000000001",
    ] {
        let db = Db::with_amount(amount).await;
        let lines = db.store.ledger_current_epoch().await;
        let lines = lines.unwrap_or_else(|e| panic!("{amount}: {e:?}"));
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1].amount.to_string(), amount);
        let day = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap();
        let since = db.store.ledger_lines_since(day).await.unwrap();
        assert_eq!(since.lines, lines, "{amount}");
    }
}

/// With every trigger in place: the sign trigger lets a debit with too many digits through, so
/// the read is the guard.
#[tokio::test]
async fn ledger_amount_text_parsed_exactly_or_refused_past_the_triggers_ac22() {
    let db = Db::new().await;
    db.plant("-1.00000000000000000000000000001").await;
    db.refuses("with triggers").await;
}

fn line(kind: &str, amount: &str) -> LedgerEntry {
    LedgerEntry {
        epoch: 1,
        kind: kind.into(),
        amount: amount.parse().unwrap(),
        ref_id: Some(7),
        ts_ist_rfc3339: TS.into(),
        fill: (kind != "charge").then(|| LedgerFill {
            symbol: "INFY".into(),
            qty: 1,
            product: "cnc".into(),
        }),
    }
}

/// What the store writes it reads back, value and scale, so the exact parser never refuses a
/// row this code wrote.
#[tokio::test]
async fn ledger_amount_text_parsed_exactly_or_refused_round_trip_ac22() {
    let db = Db::new().await;
    let mut written = vec!["100000".to_owned()];
    for (charge, kind, amount) in [
        ("-0.0001", "buy", "-100.10"),
        ("-20.00", "sell", "404"),
        ("-15.4300", "buy", "-100000000000"),
        ("-1", "sell", "100000000000.0000"),
        ("-0.05", "buy", "-0.0001"),
    ] {
        let pair = [line("charge", charge), line(kind, amount)];
        assert_eq!(db.store.ledger_append_many(&pair).await, Ok(()), "{amount}");
        written.extend([charge.to_owned(), amount.to_owned()]);
    }
    let read = db.store.ledger_current_epoch().await.unwrap();
    let read: Vec<_> = read.iter().map(|e| e.amount.to_string()).collect();
    assert_eq!(read, written);
    let stored: Vec<_> = written.into_iter().map(String::into_bytes).collect();
    assert_eq!(db.stored().await, stored);
}

/// Deferred here from 2c (TL-5): the store itself refuses an amount of the wrong sign, which
/// replay would refuse (charge < 0, buy < 0 < sell). The trigger is dropped, so the store's
/// own check is what refuses.
#[tokio::test]
async fn fill_amount_sign_refused_before_append() {
    let db = Db::new().await;
    sqlx::query("DROP TRIGGER paper_ledger_amount_sign")
        .execute(&db.raw)
        .await
        .unwrap();
    let state = "SELECT COUNT(*), MAX(id) FROM paper_ledger";
    for (charge, kind, amount) in [
        ("5", "buy", "-100"),
        ("0", "buy", "-100"),
        ("-5", "buy", "0"),
        ("-5", "buy", "100"),
        ("-5", "sell", "0"),
        ("-5", "sell", "-100"),
        // Would show Rs 2,50,000 cash on a Rs 1,00,000 account.
        ("50000", "buy", "100000"),
    ] {
        let case = format!("charge {charge}, {kind} {amount}");
        let before: (i64, i64) = sqlx::query_as(state).fetch_one(&db.raw).await.unwrap();
        let pair = [line("charge", charge), line(kind, amount)];
        let got = db.store.ledger_append_many(&pair).await;
        assert_eq!(got, Err(RepoError::Other), "{case}");
        let after: (i64, i64) = sqlx::query_as(state).fetch_one(&db.raw).await.unwrap();
        assert_eq!(after, before, "{case}");
    }
    for (kind, amount) in [("buy", "-100"), ("sell", "100")] {
        let pair = [line("charge", "-5"), line(kind, amount)];
        assert_eq!(db.store.ledger_append_many(&pair).await, Ok(()), "{kind}");
    }
}
