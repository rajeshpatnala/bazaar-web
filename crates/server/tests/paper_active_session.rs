//! F10 slice 10 / 2b3 acceptance (AC-47): `PaperAccount` over a real file `SqliteStore` reads
//! and books only the ACTIVE session (the one of the latest event id), never `MAX(epoch)`.
//! The lower-active case is forged as `opened` events out of epoch order, as the 2b2 store tests do.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;

use bazaar_core::ports::{AuditDraft, AuditRepo, RepoError, SourceError};
use bazaar_core::testutil::FakeClock;
use bazaar_execution::audit::chain_hash;
use bazaar_paper::account::{
    AccountError, ChargeSource, FillBooking, PaperAccount, RefuseAll, ResetReason, ResetRequest,
};
use bazaar_store::SqliteStore;
use chrono::TimeZone;
use rust_decimal::Decimal;
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;

const TS: &str = "2026-12-01T09:00:00+05:30";

struct Flat;
impl ChargeSource for Flat {
    fn charge(
        &self,
        _: &str,
        _: bool,
        _: u32,
        _: Decimal,
        _: &str,
    ) -> Result<Decimal, SourceError> {
        Ok(Decimal::from(20))
    }
}

fn rupees(n: i64) -> Decimal {
    Decimal::from(n)
}

fn account(store: SqliteStore, start: i64) -> PaperAccount<SqliteStore, Flat> {
    let now = chrono_tz::Asia::Kolkata.with_ymd_and_hms(2026, 12, 1, 10, 0, 0);
    let clock = Arc::new(FakeClock::at(now.unwrap()));
    PaperAccount::new(store, Flat, clock, rupees(start))
}

fn buy(qty: u32) -> FillBooking {
    FillBooking {
        ref_id: 7,
        symbol: "RELIANCE".into(),
        is_buy: true,
        qty,
        price: rupees(100),
        product: "MIS".into(),
        held_qty: 0,
    }
}

async fn raw(db: &Path) -> SqlitePool {
    let opts = SqliteConnectOptions::new().filename(db);
    SqlitePool::connect_with(opts).await.unwrap()
}

/// Audit row `paper_reset` for `epoch`; returns its seq.
async fn reset_audit(store: &SqliteStore, epoch: u32) -> i64 {
    let draft = AuditDraft {
        ts_ist_rfc3339: TS.into(),
        actor: "tester".into(),
        kind: "paper_reset".into(),
        payload: format!("{{\"epoch\":{epoch}}}"),
    };
    let row = AuditRepo::append(store, draft, chain_hash).await.unwrap();
    i64::try_from(row.seq).unwrap()
}

/// A session with an `opened` event linked to its audit row, by raw SQL, so event ids need not
/// follow session numbers. `opening: false` writes a charge line instead of the opening line.
async fn forge_session(
    store: &SqliteStore,
    pool: &SqlitePool,
    epoch: u32,
    cash: i64,
    opening: bool,
) {
    let seq = reset_audit(store, epoch).await;
    let (kind, amount) = if opening {
        ("opening", cash)
    } else {
        ("charge", -cash)
    };
    sqlx::query("INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) VALUES (?, ?, ?, ?)")
        .bind(epoch)
        .bind(kind)
        .bind(amount.to_string())
        .bind(TS)
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO paper_session_events (session, event, ts_ist, actor, audit_seq) \
         VALUES (?, 'opened', ?, 'a', ?)",
    )
    .bind(epoch)
    .bind(TS)
    .bind(seq)
    .execute(pool)
    .await
    .unwrap();
}

/// (ledger lines, audit rows, events)
async fn counts(pool: &SqlitePool) -> (i64, i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM paper_ledger), (SELECT COUNT(*) FROM audit_log), \
         (SELECT COUNT(*) FROM paper_session_events)",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn lines_of(pool: &SqlitePool, epoch: i64) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM paper_ledger WHERE epoch = ?")
        .bind(epoch)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// AC-47 (a): P#2 holds 1,00,000, P#1 (latest event) 40,000.
#[tokio::test]
async fn funds_check_reads_active_session_cash() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("x.db");
    let store = SqliteStore::open(&db).await.unwrap();
    let pool = raw(&db).await;
    forge_session(&store, &pool, 2, 100_000, true).await;
    forge_session(&store, &pool, 1, 40_000, true).await;
    let acct = account(store.clone(), 100_000);
    let before = counts(&pool).await;

    // 900 x 100 = 90,000 > P#1's 40,000: refused although P#2 could pay.
    let big = buy(900);
    assert_eq!(
        acct.check_funds(&big).await,
        Err(AccountError::InsufficientFunds)
    );
    assert_eq!(
        acct.apply_fill(&big).await,
        Err(AccountError::InsufficientFunds)
    );
    assert_eq!(counts(&pool).await, before);

    // 300 x 100 = 30,000 + 20 charge books into P#1 only.
    let ok = acct.apply_fill(&buy(300)).await.unwrap();
    assert_eq!(ok.epoch, Some(1));
    assert_eq!(ok.cash, rupees(40_000 - 30_000 - 20));
    assert_eq!(ok.charges_paid, rupees(20));
    assert_eq!(ok.entries, 3);
    assert_eq!(counts(&pool).await, (before.0 + 2, before.1, before.2));
    assert_eq!(lines_of(&pool, 1).await, 3);
    assert_eq!(lines_of(&pool, 2).await, 1, "P#2 must be unchanged");
}

/// AC-47 (b): AC-16 under the 2b2 rule: first open, restart, then a buy books into session 1.
#[tokio::test]
async fn fresh_install_restart_books_into_active_session() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("x.db");
    {
        let store = SqliteStore::open(&db).await.unwrap();
        let acct = account(store, 100_000);
        let req = ResetRequest {
            reason: ResetReason::Initial,
            actor: "owner".into(),
        };
        assert_eq!(acct.reset(&req, &RefuseAll).await, Ok(1));
    }
    let store = SqliteStore::open(&db).await.unwrap();
    let acct = account(store, 100_000);
    let bal = acct.balances().await.unwrap();
    assert_eq!(
        (bal.epoch, bal.cash, bal.entries),
        (Some(1), rupees(100_000), 1)
    );

    let after = acct.apply_fill(&buy(10)).await.unwrap();
    assert_eq!(after.epoch, Some(1));
    assert_eq!(after.cash, rupees(100_000 - 1_000 - 20));
    assert_eq!(after.entries, 3);
    assert_eq!(after.charges_paid, rupees(20));
    let pool = raw(&db).await;
    assert_eq!(counts(&pool).await.2, 1, "one opened event");
    assert_eq!(lines_of(&pool, 1).await, 3);
}

/// AC-47 (c): the opening-line flag is read as an integer equal to 1.
#[tokio::test]
async fn opening_flag_decoded_as_integer() {
    // A session with its opening line reads.
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("x.db");
    let store = SqliteStore::open(&db).await.unwrap();
    let pool = raw(&db).await;
    forge_session(&store, &pool, 1, 5_000, true).await;
    let acct = account(store, 100_000);
    let bal = acct.balances().await.unwrap();
    assert_eq!((bal.epoch, bal.cash), (Some(1), rupees(5_000)));

    // Lines but no opening line: Corrupt through balances(), nothing written.
    let dir2 = tempfile::tempdir().unwrap();
    let db2 = dir2.path().join("y.db");
    let store2 = SqliteStore::open(&db2).await.unwrap();
    let pool2 = raw(&db2).await;
    forge_session(&store2, &pool2, 1, 5, false).await;
    let before = counts(&pool2).await;
    let acct2 = account(store2, 100_000);
    assert_eq!(
        acct2.balances().await,
        Err(AccountError::Ledger(RepoError::Corrupt))
    );
    assert_eq!(counts(&pool2).await, before);
}
