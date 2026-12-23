use super::*;
use bazaar_core::recommendation::{MAX_WHY_LEN, SnapshotError};
use chrono::TimeZone;

async fn repo() -> SqliteRecommendationSnapshotRepo {
    SqliteRecommendationSnapshotRepo::new(SqliteStore::open_in_memory().await.unwrap())
}

fn id() -> IdeaId {
    IdeaId::parse(&"a".repeat(64)).unwrap()
}

#[tokio::test]
async fn closed_pool_is_unavailable_never_none() {
    let r = repo().await;
    r.store.pool.close().await;
    assert_eq!(r.get(&id()).await, Err(RepoError::Unavailable));
}

#[tokio::test]
async fn get_past_the_timeout_is_unavailable() {
    // The only connection is held, so `get` waits; the repo's short bound makes it give up.
    let mut r = repo().await;
    r.io_timeout = Duration::from_millis(50);
    let _held = r.store.pool.acquire().await.unwrap();
    let out = tokio::time::timeout(Duration::from_secs(2), r.get(&id())).await;
    assert_eq!(out, Ok(Err(RepoError::Unavailable)));
}

/// A valid snapshot with one why line; every figure that may be Unknown is.
fn snapshot(why: String) -> Result<RecommendationSnapshot, SnapshotError> {
    RecommendationSnapshot::new(SnapshotInput {
        strategy_id: "orb".into(),
        instrument_token: 1,
        symbol: "INFY".into(),
        side: Side::Buy,
        entry: Field::Unknown(UnknownReason::NoPrice),
        zone: Field::Unknown(UnknownReason::NoEntryZone),
        stop: Field::Unknown(UnknownReason::NoStop),
        target: Field::Unknown(UnknownReason::NoTarget),
        qty: Field::Unknown(UnknownReason::NotSized),
        charges: Field::Unknown(UnknownReason::ChargesUnavailable),
        risk_inr: Field::Unknown(UnknownReason::RiskUnavailable),
        regime: Field::Unknown(UnknownReason::RegimeUnavailable),
        why: vec![why],
        as_of: Kolkata.with_ymd_and_hms(2026, 12, 10, 15, 30, 0).unwrap(),
        evidence: Field::Unknown(UnknownReason::NoEvidence),
        min_trades_evidence: 30,
    })
}

#[tokio::test]
async fn put_past_the_timeout_is_unavailable() {
    // The only connection is held in an open transaction, so `put` waits for the write;
    // the repo's short bound makes it give up.
    let mut r = repo().await;
    r.io_timeout = Duration::from_millis(50);
    let s = snapshot("why".into()).unwrap();
    let _held = r.store.pool.begin().await.unwrap();
    let out = tokio::time::timeout(Duration::from_secs(2), r.put(&s)).await;
    assert_eq!(out, Ok(Err(RepoError::Unavailable)));
}

#[tokio::test]
async fn put_rejects_oversized_why() {
    // The core constructor caps why (and the names); an over-long line never reaches `put`.
    let over = snapshot("a".repeat(MAX_WHY_LEN + 1));
    assert_eq!(over, Err(SnapshotError::BadText { field: "why" }));
    let at_cap = snapshot("a".repeat(MAX_WHY_LEN)).unwrap();
    assert_eq!(repo().await.put(&at_cap).await, Ok(PutOutcome::Stored));
}

#[test]
fn every_unknown_reason_has_a_distinct_code() {
    let mut codes: Vec<&str> = REASONS.iter().map(|(_, c)| *c).collect();
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), 9);
}
