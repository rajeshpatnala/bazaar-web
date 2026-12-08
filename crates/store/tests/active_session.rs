//! F10 slice 10 / 2b2 acceptance (AC-15, AC-17, AC-42, SEC-222-1): the active session is the one
//! named by the highest event id. `resumed` is refused until slice 8, so a lower active session
//! is forged as `opened` events inserted out of epoch order.
#![allow(clippy::unwrap_used)]

use bazaar_core::ports::{
    AuditDraft, AuditRepo, LedgerEntry, LedgerFill, PaperLedgerRepo, RepoError,
};
use bazaar_store::SqliteStore;
use chrono::NaiveDate;
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;

const TS: &str = "2026-03-02T09:00:00+05:30";
const EARLIER: &str = "2026-03-01T09:00:00+05:30";
const LATER: &str = "2026-03-03T09:00:00+05:30";

/// Not the production hash: these stores are opened without chain verification.
fn chain(prev: &[u8; 32], seq: u64, _: &AuditDraft) -> [u8; 32] {
    let mut h = *prev;
    h[0] = u8::try_from(seq % 251).unwrap();
    h
}

fn draft(kind: &str, payload: &str) -> AuditDraft {
    let (ts_ist_rfc3339, actor) = (TS.into(), "tester".into());
    let (kind, payload) = (kind.into(), payload.into());
    AuditDraft {
        ts_ist_rfc3339,
        actor,
        kind,
        payload,
    }
}

fn reset_draft(epoch: u32) -> AuditDraft {
    draft("paper_reset", &format!(r#"{{"epoch":{epoch}}}"#))
}

fn entry(epoch: u32, kind: &str, amount: i64) -> LedgerEntry {
    let (kind, amount, ts_ist_rfc3339) = (kind.into(), amount.into(), TS.into());
    LedgerEntry {
        epoch,
        kind,
        amount,
        ref_id: None,
        ts_ist_rfc3339,
        fill: None,
    }
}

/// One fill, the only batch the store takes: a charge line then its buy.
fn pair(epoch: u32, amount: i64) -> [LedgerEntry; 2] {
    let charge = LedgerEntry {
        ref_id: Some(1),
        ..entry(epoch, "charge", amount)
    };
    let fill = LedgerFill {
        symbol: "INFY".into(),
        qty: 1,
        product: "cnc".into(),
    };
    let trade = LedgerEntry {
        kind: "buy".into(),
        fill: Some(fill),
        ..charge.clone()
    };
    [charge, trade]
}

/// A temp file database: the store under test and a raw connection to forge rows.
struct Db {
    dir: tempfile::TempDir,
    store: SqliteStore,
    raw: SqlitePool,
}

impl Db {
    async fn new() -> Self {
        Self::open(tempfile::tempdir().unwrap()).await
    }

    async fn open(dir: tempfile::TempDir) -> Self {
        let path = dir.path().join("t.db");
        let store = SqliteStore::open(&path).await.unwrap();
        let opts = SqliteConnectOptions::new().filename(&path);
        let raw = SqlitePool::connect_with(opts).await.unwrap();
        Self { dir, store, raw }
    }

    async fn line(&self, e: &LedgerEntry) {
        sqlx::query("INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) VALUES (?, ?, ?, ?)")
            .bind(e.epoch)
            .bind(e.kind.clone())
            .bind(e.amount.to_string())
            .bind(e.ts_ist_rfc3339.clone())
            .execute(&self.raw)
            .await
            .unwrap();
    }

    async fn audit(&self, d: AuditDraft) -> i64 {
        let row = AuditRepo::append(&self.store, d, chain).await.unwrap();
        i64::try_from(row.seq).unwrap()
    }

    async fn event(&self, session: u32, event: &str, ts: &str, audit_seq: i64) {
        sqlx::query("INSERT INTO paper_session_events VALUES (NULL, ?, ?, ?, 'tester', ?)")
            .bind(session)
            .bind(event.to_owned())
            .bind(ts.to_owned())
            .bind(audit_seq)
            .execute(&self.raw)
            .await
            .unwrap();
    }

    /// P#2 holds 100,000; P#1 holds 40,000 and has the highest event id. Every other order
    /// (epoch, event time, audit seq, last ledger line) points at P#2. `link` is the audit row
    /// P#1's event points at.
    async fn p1_active_with(link: AuditDraft) -> Self {
        let db = Self::new().await;
        for e in [entry(1, "opening", 100_000), entry(1, "charge", -60_000)] {
            db.line(&e).await;
        }
        db.line(&entry(2, "opening", 100_000)).await;
        let one = db.audit(link).await;
        let two = db.audit(reset_draft(2)).await;
        db.event(2, "opened", LATER, two).await;
        db.event(1, "opened", EARLIER, one).await;
        db
    }

    async fn p1_active() -> Self {
        Self::p1_active_with(reset_draft(1)).await
    }

    /// Rows in the ledger, the audit log and the session events.
    async fn counts(&self) -> (i64, i64, i64) {
        let sql = "SELECT (SELECT COUNT(*) FROM paper_ledger), (SELECT COUNT(*) FROM audit_log), \
                   (SELECT COUNT(*) FROM paper_session_events)";
        sqlx::query_as(sql).fetch_one(&self.raw).await.unwrap()
    }

    async fn reset(&self, epoch: u32, tail: u64) -> Result<u32, RepoError> {
        let line = entry(epoch, "opening", 100_000);
        self.store
            .ledger_new_epoch(&line, tail, &reset_draft(epoch), chain)
            .await
    }

    async fn active(&self) -> Vec<LedgerEntry> {
        self.store.ledger_current_epoch().await.unwrap()
    }

    /// Reads and appends to either session are `Corrupt`; so is a new epoch. Nothing is written.
    async fn assert_corrupt(&self, case: &str) {
        let (before, bad) = (self.counts().await, Some(RepoError::Corrupt));
        let s = &self.store;
        assert_eq!(s.ledger_current_epoch().await.err(), bad, "{case}");
        assert_eq!(
            s.ledger_lines_since(NaiveDate::MIN).await.err(),
            bad,
            "{case}"
        );
        for epoch in [1, 2] {
            let wrote = s.ledger_append_many(&pair(epoch, -1)).await;
            assert_eq!(wrote.err(), bad, "{case}: append {epoch}");
        }
        assert_eq!(self.reset(3, 3).await.err(), bad, "{case}");
        assert_eq!(self.counts().await, before, "{case}: wrote");
    }
}

/// AC-15, C7: fails if `MAX(epoch)`, `ts_ist`, audit seq or the last line decides; kept on restart.
/// The funds check's read (`current_epoch`) holds 40,000, never P#2's cash.
#[tokio::test]
async fn ac15_active_session_is_latest_event_id_and_funds_check_reads_active_session_cash() {
    let db = Db::p1_active().await;
    let p1 = vec![entry(1, "opening", 100_000), entry(1, "charge", -60_000)];
    let funds = PaperLedgerRepo::current_epoch(&db.store).await;
    assert_eq!(funds, Ok(p1.clone()));
    assert_eq!(db.active().await, p1);
    // Other reads still span every session.
    let all = db.store.ledger_lines_since(NaiveDate::MIN).await.unwrap();
    assert_eq!((all.lines.len(), all.tail), (3, 3));
    let again = Db::open(db.dir).await;
    assert_eq!(again.active().await, p1, "after a restart");

    // Three sessions with the middle one active: neither the highest nor the lowest epoch.
    let db = Db::new().await;
    for epoch in [1, 2, 3] {
        db.line(&entry(epoch, "opening", i64::from(epoch))).await;
    }
    for epoch in [1, 3, 2] {
        let seq = db.audit(reset_draft(epoch)).await;
        db.event(epoch, "opened", TS, seq).await;
    }
    assert_eq!(db.active().await, vec![entry(2, "opening", 2)]);
}

/// AC-15: an append to a non-active session, even the highest, is `Conflict` and writes nothing.
#[tokio::test]
async fn ac15_append_to_non_active_session_is_conflict() {
    let db = Db::p1_active().await;
    let (before, held) = (db.counts().await, db.active().await);
    let (own, other) = (pair(1, -5), pair(2, -5));
    let refused = Err(RepoError::Conflict);
    assert_eq!(db.store.ledger_append_many(&other).await, refused);
    // Half of a fill in each session is not one fill.
    for batch in [[&own[0], &other[1]], [&other[0], &own[1]]] {
        let mixed = batch.map(Clone::clone);
        let wrote = db.store.ledger_append_many(&mixed).await;
        assert_eq!(wrote, Err(RepoError::Other));
    }
    assert_eq!(
        (db.counts().await, db.active().await),
        (before, held.clone())
    );
    assert_eq!(db.store.ledger_append_many(&own).await, Ok(()));
    assert_eq!(db.active().await, [held, own.to_vec()].concat());
}

/// AC-15: the new id is max + 1 (not active + 1) and its `opened` event makes it active.
/// A reset that fails part way leaves the old session active.
#[tokio::test]
async fn ac15_new_epoch_is_max_plus_one_and_becomes_active() {
    let db = Db::p1_active().await;
    let (before, held) = (db.counts().await, db.active().await);
    for taken_or_jumped in [1, 2, 4] {
        let wrote = db.reset(taken_or_jumped, 3).await;
        assert_eq!(wrote, Err(RepoError::Conflict), "{taken_or_jumped}");
    }
    let boom = "CREATE TRIGGER boom BEFORE INSERT ON paper_session_events \
                BEGIN SELECT RAISE(ABORT, 'x'); END";
    sqlx::query(boom).execute(&db.raw).await.unwrap();
    assert_eq!(db.reset(3, 3).await, Err(RepoError::Other));
    assert_eq!((db.counts().await, db.active().await), (before, held));
    sqlx::query("DROP TRIGGER boom")
        .execute(&db.raw)
        .await
        .unwrap();
    assert_eq!(db.reset(3, 3).await, Ok(3));
    assert_eq!(db.active().await, vec![entry(3, "opening", 100_000)]);
    for old in [1, 2] {
        let wrote = db.store.ledger_append_many(&pair(old, -1)).await;
        assert_eq!(wrote, Err(RepoError::Conflict), "{old}");
    }
    let own = db.store.ledger_append_many(&pair(3, -1)).await;
    assert_eq!(own, Ok(()));
}

/// AC-17, AC-42: a forged event that would decide the active session is `Corrupt`, never skipped
/// in favour of the next one. SEC-222-1: a duplicate `epoch` key or a top-level array is refused.
#[tokio::test]
async fn ac42_forged_deciding_event_is_corrupt() {
    for (kind, body) in [
        ("approval", r#"{"epoch":1}"#),
        ("paper_reset", r#"{"epoch":2}"#),
        ("paper_reset", r#"{"epoch":2,"epoch":1}"#),
        ("paper_reset", r#"{"epoch":1,"epoch":2}"#),
        ("paper_reset", r#"{"epoch":1,"epoch":1}"#),
        ("paper_reset", "[1]"),
    ] {
        let db = Db::p1_active_with(draft(kind, body)).await;
        db.assert_corrupt(&format!("{kind} {body}")).await;
    }
    // A `resumed` event stays refused until slice 8, even with a matching audit row.
    let db = Db::p1_active().await;
    let seq = db.audit(reset_draft(2)).await;
    db.event(2, "resumed", EARLIER, seq).await;
    db.assert_corrupt("resumed").await;
}
