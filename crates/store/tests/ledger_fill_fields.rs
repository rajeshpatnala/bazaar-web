//! F10 slice 10 / 2c acceptance (AC-18, AC-20): the fill fields of a paper ledger line.
//!
//! Each write guard is proven alone. The store's `check()` runs with the insert trigger dropped;
//! the trigger runs through a raw INSERT that never reaches `check()`. Every refusal has a
//! control: the same write with only that one value fixed is accepted.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unnecessary_wraps
)]

use bazaar_core::ports::{AuditDraft, LedgerEntry, LedgerFill, RepoError};
use bazaar_store::SqliteStore;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{AssertSqlSafe, SqlitePool};

const TS: &str = "2026-03-02T09:00:00+05:30";
const TRADE_TEXT: &str = "paper_ledger trade line fill fields invalid";
const OTHER_TEXT: &str = "paper_ledger non-trade line carries fill fields";

/// Not the production hash: these stores are opened without chain verification.
fn chain(prev: &[u8; 32], seq: u64, _: &AuditDraft) -> [u8; 32] {
    let mut h = *prev;
    h[0] = u8::try_from(seq % 251).unwrap();
    h
}

fn reset_draft(epoch: u32) -> AuditDraft {
    AuditDraft {
        ts_ist_rfc3339: TS.into(),
        actor: "tester".into(),
        kind: "paper_reset".into(),
        payload: format!("{{\"epoch\":{epoch}}}"),
    }
}

fn fill(symbol: &str, qty: u32, product: &str) -> Option<LedgerFill> {
    Some(LedgerFill {
        symbol: symbol.into(),
        qty,
        product: product.into(),
    })
}

fn good() -> Option<LedgerFill> {
    fill("INFY", 10, "cnc")
}

fn line(epoch: u32, kind: &str, ref_id: Option<u128>, f: Option<LedgerFill>) -> LedgerEntry {
    let amount = match kind {
        "opening" => 100_000,
        "sell" => 1_000,
        "buy" => -1_000,
        _ => -20,
    };
    LedgerEntry {
        epoch,
        kind: kind.into(),
        amount: Decimal::from(amount),
        ref_id,
        ts_ist_rfc3339: TS.into(),
        fill: f,
    }
}

/// The pair `account.rs` writes: the charge, then its trade.
fn pair(kind: &str, f: Option<LedgerFill>) -> [LedgerEntry; 2] {
    [line(1, "charge", Some(7), None), line(1, kind, Some(7), f)]
}

/// A raw line's amount: a sell is a credit; every other line written here is a debit.
fn signed(kind: &str) -> &'static str {
    if kind == "sell" { "1" } else { "-1" }
}

/// A temp file database with session 1 open: the store and a raw connection to it.
struct Db {
    _dir: tempfile::TempDir,
    store: SqliteStore,
    raw: SqlitePool,
}

impl Db {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let store = SqliteStore::open(&path).await.unwrap();
        let opts = SqliteConnectOptions::new().filename(&path);
        let raw = SqlitePool::connect_with(opts).await.unwrap();
        let opening = line(1, "opening", None, None);
        let opened = store
            .ledger_new_epoch(&opening, 0, &reset_draft(1), chain)
            .await;
        assert_eq!(opened, Ok(1));
        Self {
            _dir: dir,
            store,
            raw,
        }
    }

    /// Drop every insert guard on `paper_ledger`, so only the store's `check()` is left.
    async fn without_insert_triggers() -> Self {
        let db = Self::new().await;
        let names: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type = 'trigger' \
             AND tbl_name = 'paper_ledger' \
             AND name NOT IN ('paper_ledger_no_update', 'paper_ledger_no_delete')",
        )
        .fetch_all(&db.raw)
        .await
        .unwrap();
        assert!(!names.is_empty(), "0011 adds an insert trigger");
        for name in names {
            sqlx::query(AssertSqlSafe(format!("DROP TRIGGER \"{name}\"")))
                .execute(&db.raw)
                .await
                .unwrap();
        }
        db
    }

    /// (ledger lines, audit rows, session events)
    async fn counts(&self) -> (i64, i64, i64) {
        sqlx::query_as(
            "SELECT (SELECT COUNT(*) FROM paper_ledger), (SELECT COUNT(*) FROM audit_log), \
             (SELECT COUNT(*) FROM paper_session_events)",
        )
        .fetch_one(&self.raw)
        .await
        .unwrap()
    }

    async fn raw_insert(
        &self,
        kind: &str,
        symbol: Option<&str>,
        qty: Option<i64>,
        product: Option<&str>,
    ) -> Result<(), String> {
        sqlx::query(
            "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist, symbol, qty, product) \
             VALUES (1, ?, ?, '7', ?, ?, ?, ?)",
        )
        .bind(kind.to_owned())
        .bind(signed(kind))
        .bind(TS)
        .bind(symbol.map(str::to_owned))
        .bind(qty)
        .bind(product.map(str::to_owned))
        .execute(&self.raw)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    /// The raw INSERT is refused by the rule whose text is `why`, and nothing is stored.
    async fn trigger_refuses(
        &self,
        kind: &str,
        symbol: Option<&str>,
        qty: Option<i64>,
        product: Option<&str>,
        why: &str,
    ) {
        let case = format!("{kind} {symbol:?} {qty:?} {product:?}");
        let before = self.counts().await;
        let err = self.raw_insert(kind, symbol, qty, product).await;
        let err = err.expect_err(&case);
        assert!(err.contains(why), "{case}: {err}");
        assert_eq!(self.counts().await, before, "{case}");
    }

    /// The store refuses the batch with `want` and writes nothing.
    async fn store_refuses(&self, case: &str, batch: &[LedgerEntry], want: RepoError) {
        let before = self.counts().await;
        let got = self.store.ledger_append_many(batch).await;
        assert_eq!(got, Err(want), "{case}");
        assert_eq!(self.counts().await, before, "{case}");
    }

    async fn store_accepts(&self, case: &str, batch: &[LedgerEntry]) {
        let before = self.counts().await.0;
        assert_eq!(self.store.ledger_append_many(batch).await, Ok(()), "{case}");
        let added = i64::try_from(batch.len()).unwrap();
        assert_eq!(self.counts().await.0, before + added, "{case}");
    }
}

/// Fill values the store must refuse on a trade line, one thing wrong in each.
fn bad_fills() -> Vec<(&'static str, Option<LedgerFill>)> {
    vec![
        ("no fill", None),
        ("qty 0", fill("INFY", 0, "cnc")),
        ("product CNC", fill("INFY", 10, "CNC")),
        ("product Cnc", fill("INFY", 10, "Cnc")),
        ("product padded", fill("INFY", 10, "mis ")),
        ("product unknown", fill("INFY", 10, "bo")),
        ("product blank", fill("INFY", 10, "")),
        ("symbol blank", fill("", 10, "cnc")),
    ]
}

/// Symbols `safe_symbol` refuses (SEC-201-2): an uppercase ASCII allowlist of at most 64 bytes.
fn bad_symbols() -> Vec<String> {
    let mut all: Vec<String> = [
        "",
        " ",
        " INFY",
        "INFY ",
        "IN FY",
        "infy",
        "Infy",
        "A.B",
        "../X",
        "A/B",
        "A'B",
        "A\"B",
        "NSE:INFY",
        "INFY\n",
        "IN\tFY",
        "INFY\u{7f}",
        "INFY\u{e9}",
        // SQLite's `length` and `GLOB` stop at NUL.
        "INFY\0",
        "INFY\0\nX",
    ]
    .map(str::to_owned)
    .to_vec();
    all.push("A".repeat(65));
    all.push(format!("A\0{}", "B".repeat(100)));
    all
}

fn good_symbols() -> [String; 5] {
    [
        "INFY".into(),
        "M&M".into(),
        "BAJAJ-AUTO".into(),
        "A_1".into(),
        "A".repeat(64),
    ]
}

#[tokio::test]
async fn trade_line_without_fill_fields_refused_by_store_and_trigger_ac18() {
    // The store path, with no trigger behind it.
    let db = Db::without_insert_triggers().await;
    for kind in ["buy", "sell"] {
        for (case, f) in bad_fills() {
            let case = format!("{kind}: {case}");
            db.store_refuses(&case, &pair(kind, f), RepoError::Other)
                .await;
        }
        db.store_accepts(kind, &pair(kind, good())).await;
    }

    // The trigger path, with no store in front of it. NULL one at a time: it must not slip
    // through a `WHEN` comparison.
    let db = Db::new().await;
    let (s, q, p) = (Some("INFY"), Some(10), Some("cnc"));
    for kind in ["buy", "sell"] {
        for (symbol, qty, product) in [
            (None, q, p),
            (s, None, p),
            (s, q, None),
            (None, None, None),
            (s, Some(0), p),
            (s, Some(-1), p),
            (s, Some(i64::from(u32::MAX) + 1), p),
            (s, q, Some("CNC")),
            (s, q, Some("Cnc")),
            (s, q, Some("mis ")),
            (s, q, Some("bo")),
            (s, q, Some("")),
            (s, q, Some("cnc\0x")),
        ] {
            db.trigger_refuses(kind, symbol, qty, product, TRADE_TEXT)
                .await;
        }
        for product in ["cnc", "mis", "nrml"] {
            assert_eq!(db.raw_insert(kind, s, q, Some(product)).await, Ok(()));
        }
        // A fractional quantity: the trigger or the STRICT column type refuses it.
        let before = db.counts().await;
        let sql = "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist, symbol, qty, \
                   product) VALUES (1, ?, ?, '7', '', 'INFY', 1.5, 'cnc')";
        let insert = sqlx::query(sql).bind(kind).bind(signed(kind));
        let err = insert.execute(&db.raw).await;
        let err = err.expect_err("qty 1.5").to_string();
        assert!(
            err.contains(TRADE_TEXT) || err.contains("cannot store REAL"),
            "{err}"
        );
        assert_eq!(db.counts().await, before);
        let max = Some(i64::from(u32::MAX));
        assert_eq!(db.raw_insert(kind, s, max, p).await, Ok(()));
    }
}

#[tokio::test]
async fn fill_symbol_validated_on_write_ac18() {
    let checked = Db::without_insert_triggers().await;
    let triggered = Db::new().await;
    for symbol in bad_symbols() {
        let batch = pair("buy", fill(&symbol, 10, "cnc"));
        checked
            .store_refuses(&format!("{symbol:?}"), &batch, RepoError::Other)
            .await;
        triggered
            .trigger_refuses("sell", Some(&symbol), Some(10), Some("cnc"), TRADE_TEXT)
            .await;
    }
    // Accepted by both guards together: neither is stricter than the shared rule.
    let both = Db::new().await;
    for symbol in good_symbols() {
        both.store_accepts(&symbol, &pair("buy", fill(&symbol, 1, "mis")))
            .await;
        let raw = both.raw_insert("sell", Some(&symbol), Some(1), Some("mis"));
        assert_eq!(raw.await, Ok(()), "{symbol}");
    }
}

#[tokio::test]
async fn non_trade_lines_carrying_a_fill_field_are_refused_ac18() {
    let checked = Db::without_insert_triggers().await;
    for kind in ["buy", "sell"] {
        for (case, f) in [
            ("full fill", good()),
            ("symbol only", fill("INFY", 0, "")),
            ("qty only", fill("", 10, "")),
            ("product only", fill("", 0, "cnc")),
        ] {
            // The charge is the line that must carry nothing.
            let mut batch = pair(kind, good());
            batch[0].fill = f;
            let case = format!("{kind}, charge: {case}");
            checked.store_refuses(&case, &batch, RepoError::Other).await;
        }
        checked.store_accepts(kind, &pair(kind, good())).await;
    }
    // A kind that only looks like a trade gets no fill either.
    for kind in ["BUY", "Sell", "buy ", "x"] {
        checked
            .store_refuses(kind, &pair(kind, good()), RepoError::Other)
            .await;
    }

    let triggered = Db::new().await;
    for kind in ["charge", "opening"] {
        for (symbol, qty, product) in [
            (Some("INFY"), None, None),
            (None, Some(10), None),
            (None, None, Some("cnc")),
            (Some("INFY"), Some(10), Some("cnc")),
        ] {
            triggered
                .trigger_refuses(kind, symbol, qty, product, OTHER_TEXT)
                .await;
        }
    }
    // An unknown kind breaks two rules (no fill, 2e's kind list). SQLite fires the newest trigger
    // first, so the kind list (0012) refuses before the fill rule (0011): assert that exact text.
    // The exact fill rule is proven above on known kinds (charge, opening) with fill fields.
    for kind in ["BUY", "buy ", "x"] {
        for (symbol, qty, product) in [
            (Some("INFY"), None, None),
            (None, Some(10), None),
            (None, None, Some("cnc")),
            (Some("INFY"), Some(10), Some("cnc")),
        ] {
            let case = format!("{kind}: {symbol:?} {qty:?} {product:?}");
            let before = triggered.counts().await;
            let got = triggered.raw_insert(kind, symbol, qty, product).await;
            let err = got.expect_err(&case);
            assert!(
                err.contains("paper_ledger unknown kind") && !err.contains(OTHER_TEXT),
                "{case}: {err}"
            );
            assert_eq!(triggered.counts().await, before, "{case}");
        }
    }
    assert_eq!(
        triggered.raw_insert("charge", None, None, None).await,
        Ok(())
    );
}

#[tokio::test]
async fn opening_line_with_a_fill_is_refused_and_opens_nothing_ac18() {
    let db = Db::without_insert_triggers().await;
    let before = db.counts().await;
    let opening = line(2, "opening", None, good());
    let got = db
        .store
        .ledger_new_epoch(&opening, 1, &reset_draft(2), chain)
        .await;
    assert_eq!(got, Err(RepoError::Other));
    assert_eq!(db.counts().await, before, "no line, audit row or event");
    // Control: the same call without the fill opens session 2.
    let opening = line(2, "opening", None, None);
    let got = db
        .store
        .ledger_new_epoch(&opening, 1, &reset_draft(2), chain)
        .await;
    assert_eq!(got, Ok(2));
    let filled: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM paper_ledger WHERE kind = 'opening' \
         AND (symbol IS NOT NULL OR qty IS NOT NULL OR product IS NOT NULL)",
    )
    .fetch_one(&db.raw)
    .await
    .unwrap();
    assert_eq!(filled, 0);
}

/// The read side fails closed on a stored line that could only exist if a guard was bypassed.
#[tokio::test]
async fn stored_bad_fill_reads_as_corrupt_ac18() {
    let day = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    let (s, q, p) = (Some("INFY"), Some(10), Some("cnc"));
    for (kind, symbol, qty, product) in [
        ("buy", None, q, p),
        ("buy", s, None, p),
        ("buy", s, q, None),
        ("sell", s, None, None),
        ("buy", s, q, Some("CNC")),
        ("buy", s, Some(0), p),
        ("buy", s, Some(-1), p),
        ("sell", s, Some(i64::from(u32::MAX) + 1), p),
        ("buy", Some("infy"), q, p),
        ("buy", Some("INFY\0X"), q, p),
        ("charge", s, None, None),
        ("charge", None, q, None),
        ("charge", None, None, p),
        ("opening", s, q, p),
    ] {
        let db = Db::without_insert_triggers().await;
        let case = format!("{kind} {symbol:?} {qty:?} {product:?}");
        assert_eq!(db.raw_insert(kind, symbol, qty, product).await, Ok(()));
        let current = db.store.ledger_current_epoch().await;
        assert_eq!(current, Err(RepoError::Corrupt), "{case}");
        let since = db.store.ledger_lines_since(day).await.map(|l| l.lines);
        assert_eq!(since, Err(RepoError::Corrupt), "{case}");
    }
}

/// Both readers have their own column list: each must return the three fields.
#[tokio::test]
async fn fill_fields_round_trip_through_both_reads_ac19() {
    let db = Db::new().await;
    let buy = pair("buy", fill("M&M", 3, "nrml"));
    let sell = pair("sell", fill("BAJAJ-AUTO", u32::MAX, "mis"));
    db.store_accepts("buy", &buy).await;
    db.store_accepts("sell", &sell).await;
    let mut want = vec![line(1, "opening", None, None)];
    want.extend(buy);
    want.extend(sell);
    assert_eq!(db.store.ledger_current_epoch().await.unwrap(), want);
    let day = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
    let since = db.store.ledger_lines_since(day).await.unwrap();
    assert_eq!(since.lines, want);
}
