//! The P17 active-session line count on SQLite (CR-373-1).

use bazaar_core::ports::{LedgerEntry, PaperLedgerRepo};
use rust_decimal::Decimal;

use crate::session_events_tests::{counts, opening, raw_session};
use crate::sqlite::SqliteStore;

/// CR-373-1: the P17 count is a `COUNT(*)` of the active session (the latest event's), equal to
/// `current_epoch().len()`, never of `MAX(epoch)`, which holds more lines here.
#[tokio::test]
async fn active_session_line_count_matches_current_epoch_len_on_sqlite() {
    let s = SqliteStore::open_in_memory().await.unwrap();
    let count = PaperLedgerRepo::active_session_line_count(&s).await;
    assert_eq!(count, Ok(0), "an empty ledger counts 0");
    raw_session(&s, &opening(2), "2026-03-05T09:00:00+05:30").await;
    raw_session(&s, &opening(1), "2026-03-02T09:00:00+05:30").await;
    let charge = LedgerEntry {
        amount: Decimal::NEGATIVE_ONE,
        ..opening(1)
    };
    s.ledger_append_many(&crate::ledger::tests::pair(charge))
        .await
        .unwrap();
    for _ in 0..3 {
        sqlx::query(
            "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) \
             VALUES (2, 'charge', '-1', '2026-03-05T09:15:00+05:30')",
        )
        .execute(&s.pool)
        .await
        .unwrap();
    }
    let len = s.ledger_current_epoch().await.unwrap().len();
    assert_eq!(
        (len, counts(&s).await.0),
        (3, 7),
        "active 3, session 2 holds 4"
    );
    assert_eq!(PaperLedgerRepo::active_session_line_count(&s).await, Ok(3));
    assert_eq!(
        s.ledger_active_line_count().await,
        Ok(3),
        "the override, not the default"
    );
}
