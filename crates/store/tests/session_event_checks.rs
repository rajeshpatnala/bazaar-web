//! F10 slice 10 / 2b acceptance (AC-9, AC-17, AC-42): the session event checks through the
//! store's public API. `RepoError` has one `Corrupt` category, so which rule refused is proved
//! by construction: each database has one defect and the same builder without it is accepted.
#![allow(clippy::unwrap_used)]

use std::path::Path;

use bazaar_core::ports::{AuditDraft, AuditRepo, LedgerEntry, LedgerFill, RepoError};
use bazaar_store::SqliteStore;
use chrono::NaiveDate;
use sqlx::SqlitePool;
use sqlx::migrate::Migrator;
use sqlx::sqlite::SqliteConnectOptions;

const TS: &str = "2026-03-02T09:00:00+05:30";
const O: &str = "opening";
const E: &str = "opened";
type Rows = &'static [(u32, &'static str)];

/// Not the production hash: these stores are opened without chain verification.
fn chain(prev: &[u8; 32], seq: u64, _: &AuditDraft) -> [u8; 32] {
    let mut h = *prev;
    h[0] = u8::try_from(seq % 251).unwrap();
    h
}

fn draft(kind: &str, payload: &str) -> AuditDraft {
    AuditDraft {
        ts_ist_rfc3339: TS.into(),
        actor: "tester".into(),
        kind: kind.into(),
        payload: payload.into(),
    }
}

fn payload(epoch: u32) -> String {
    format!(r#"{{"epoch":{epoch}}}"#)
}

fn entry(epoch: u32, kind: &str) -> LedgerEntry {
    LedgerEntry {
        epoch,
        kind: kind.into(),
        amount: if kind == "charge" { -1 } else { 100_000 }.into(),
        ref_id: None,
        ts_ist_rfc3339: TS.into(),
        fill: None,
    }
}

/// One fill, the only batch the store takes: a charge line then its buy.
fn pair(epoch: u32) -> [LedgerEntry; 2] {
    let charge = LedgerEntry {
        ref_id: Some(1),
        ..entry(epoch, "charge")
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

async fn raw_pool(path: &Path) -> SqlitePool {
    let opts = SqliteConnectOptions::new().filename(path);
    let opts = opts.create_if_missing(true);
    SqlitePool::connect_with(opts).await.unwrap()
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
        let raw = raw_pool(&path).await;
        Self { dir, store, raw }
    }

    async fn line(&self, epoch: u32, kind: &str) {
        sqlx::query("INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) VALUES (?, ?, ?, ?)")
            .bind(epoch)
            .bind(kind.to_owned())
            .bind(if kind == "charge" { "-1" } else { "1" })
            .bind(TS)
            .execute(&self.raw)
            .await
            .unwrap();
    }

    /// A real audit row; returns its `seq`.
    async fn audit(&self, kind: &str, payload: &str) -> i64 {
        let row = AuditRepo::append(&self.store, draft(kind, payload), chain).await;
        i64::try_from(row.unwrap().seq).unwrap()
    }

    async fn event(&self, session: u32, event: &str, actor: &str, audit_seq: i64) {
        sqlx::query("INSERT INTO paper_session_events VALUES (NULL, ?, ?, 't', ?, NULLIF(?, 0))")
            .bind(session)
            .bind(event.to_owned())
            .bind(actor.to_owned())
            .bind(audit_seq)
            .execute(&self.raw)
            .await
            .unwrap();
    }

    /// An event with its own correct `paper_reset` audit row.
    async fn linked(&self, session: u32, event: &str) {
        let seq = self.audit("paper_reset", &payload(session)).await;
        self.event(session, event, "tester", seq).await;
    }

    /// A consistent session: opening line, audit row and `opened` event.
    async fn session(&self, session: u32) {
        self.line(session, "opening").await;
        self.linked(session, "opened").await;
    }

    /// `epochs` with their opening lines and no events.
    async fn bare(epochs: &[u32]) -> Self {
        let db = Self::new().await;
        for &epoch in epochs {
            db.line(epoch, "opening").await;
        }
        db
    }

    /// Rows per table; all three are append-only by trigger.
    async fn counts(&self) -> (i64, i64, i64) {
        let sql = "SELECT (SELECT COUNT(*) FROM paper_ledger), (SELECT COUNT(*) FROM audit_log), \
                   (SELECT COUNT(*) FROM paper_session_events)";
        sqlx::query_as(sql).fetch_one(&self.raw).await.unwrap()
    }

    /// (highest ledger epoch, ledger tail id)
    async fn max_epoch_and_tail(&self) -> (u32, u32) {
        sqlx::query_as("SELECT COALESCE(MAX(epoch), 0), COALESCE(MAX(id), 0) FROM paper_ledger")
            .fetch_one(&self.raw)
            .await
            .unwrap()
    }

    /// A new epoch whose audit payload names session `named`.
    async fn reset(&self, epoch: u32, tail: u32, named: u32) -> Result<u32, RepoError> {
        let (line, audit) = (
            entry(epoch, "opening"),
            draft("paper_reset", &payload(named)),
        );
        self.store
            .ledger_new_epoch(&line, tail.into(), &audit, chain)
            .await
    }

    /// Every read and write is `Corrupt`, before any other refusal, and nothing is written.
    /// The writes are otherwise valid (current epoch, matching draft; true and stale tail).
    async fn assert_corrupt(&self, case: &str) {
        let (before, (max, tail)) = (self.counts().await, self.max_epoch_and_tail().await);
        let (s, bad) = (&self.store, Some(RepoError::Corrupt));
        assert_eq!(s.ledger_current_epoch().await.err(), bad, "{case}");
        for day in [NaiveDate::MIN, NaiveDate::MAX] {
            assert_eq!(s.ledger_lines_since(day).await.err(), bad, "{case}");
        }
        let fill = pair(max.max(1));
        assert_eq!(s.ledger_append_many(&fill).await.err(), bad, "{case}");
        for t in [tail, tail + 1] {
            let wrote = self.reset(max + 1, t, max + 1).await;
            assert_eq!(wrote.err(), bad, "{case}");
        }
        assert_eq!(self.counts().await, before, "{case}: wrote");
    }

    /// The read, an append and a new epoch all succeed.
    async fn assert_accepted(&self, case: &str) {
        let (max, _) = self.max_epoch_and_tail().await;
        let read = self.store.ledger_current_epoch().await;
        assert!(read.is_ok(), "{case}: {read:?}");
        let wrote = self.store.ledger_append_many(&pair(max)).await;
        assert_eq!(wrote, Ok(()), "{case}");
        let (_, tail) = self.max_epoch_and_tail().await;
        let wrote = self.reset(max + 1, tail, max + 1).await;
        assert_eq!(wrote, Ok(max + 1), "{case}");
    }
}

#[tokio::test]
async fn session_events_inconsistent_with_ledger_is_corrupt() {
    // The control: two consistent sessions, link seqs unlike the session and event ids.
    let good = Db::new().await;
    good.audit("order.created", "{}").await;
    good.session(1).await;
    good.session(2).await;
    good.assert_accepted("consistent").await;

    // (case, ledger lines, events in insert order), every event correctly linked.
    let cases: [(&str, Rows, Rows); 9] = [
        ("ledger, no event", &[(1, O)], &[]),
        ("event, empty ledger", &[], &[(1, E)]),
        ("above max epoch", &[(1, O)], &[(1, E), (2, E)]),
        ("no lines", &[(1, O), (3, O)], &[(1, E), (2, E), (3, E)]),
        ("no opening", &[(1, O), (2, "charge")], &[(1, E), (2, E)]),
        ("resumed first", &[(1, O)], &[(1, "resumed"), (1, E)]),
        ("newest unopened", &[(1, O), (2, O)], &[(1, E)]),
        ("older unopened", &[(1, O), (2, O)], &[(2, E)]),
        ("opened twice", &[(1, O)], &[(1, E), (1, E)]),
    ];
    for (case, lines, events) in cases {
        let db = Db::new().await;
        for &(epoch, kind) in lines {
            db.line(epoch, kind).await;
        }
        for &(session, event) in events {
            db.linked(session, event).await;
        }
        db.assert_corrupt(case).await;
    }
}

/// One read transaction. Never fails falsely; catches split reads only when they interleave.
#[tokio::test]
async fn ac17_reads_racing_new_epochs_never_see_a_half_state() {
    let db = Db::new().await;
    db.session(1).await;
    for next in 2..=60_u32 {
        let (_, tail) = db.max_epoch_and_tail().await;
        let (a, wrote, b) = tokio::join!(
            db.store.ledger_current_epoch(),
            db.reset(next, tail, next),
            db.store.ledger_current_epoch(),
        );
        assert_eq!(wrote, Ok(next));
        assert!(a.is_ok() && b.is_ok(), "{a:?} {b:?}");
    }
}

#[tokio::test]
async fn session_event_without_audit_row_is_corrupt() {
    // (audit kind, payload) linked from session 1's `opened` event.
    for (kind, body) in [
        ("approval", r#"{"epoch":1}"#),
        ("paper_reset", r#"{"epoch":2}"#),
        ("paper_reset", r#"{"epoch":12}"#),
        ("paper_reset", r#"{"epoch":"1"}"#),
        ("paper_reset", r#"{"epoch":1.0}"#),
        ("paper_reset", r#"{"session":{"epoch":1}}"#),
        ("paper_reset", r#"{"note":"\"epoch\":1"}"#),
        ("paper_reset", r#"{"epoch":1"#),
        ("paper_reset", r#"{"epoch":1}x"#),
        ("paper_reset", "{}"),
        // SEC-222-1: a repeated key (a last-wins reader would see 1), and an array.
        ("paper_reset", r#"{"epoch":2,"epoch":1}"#),
        ("paper_reset", "[1]"),
    ] {
        let db = Db::bare(&[1]).await;
        let seq = db.audit(kind, body).await;
        db.event(1, "opened", "tester", seq).await;
        db.assert_corrupt(&format!("{kind} {body}")).await;
    }
    // Parsed, not matched as text: spacing, key order and other keys do not matter.
    let db = Db::bare(&[1]).await;
    let seq = db
        .audit("paper_reset", r#"{ "a": [2], "epoch" : 1 }"#)
        .await;
    db.event(1, "opened", "tester", seq).await;
    db.assert_accepted("spaced payload").await;

    let db = Db::bare(&[1]).await;
    db.event(1, "opened", "tester", 99).await;
    db.assert_corrupt("no audit row").await;
    db.session(2).await;
    db.assert_corrupt("older event unlinked").await;

    // Matching rows exist, but each event links the other's: only the linked row counts.
    let db = Db::bare(&[1, 2]).await;
    let one = db.audit("paper_reset", &payload(1)).await;
    let two = db.audit("paper_reset", &payload(2)).await;
    db.event(1, "opened", "tester", two).await;
    db.event(2, "opened", "tester", one).await;
    db.assert_corrupt("swapped links").await;

    // Until slice 8 any `resumed` is refused, even with a matching row: after `opened`, and in
    // its place, where the one-event-per-epoch rule cannot be what refuses.
    let db = Db::new().await;
    db.session(1).await;
    db.linked(1, "resumed").await;
    db.assert_corrupt("resumed").await;
    let db = Db::bare(&[1]).await;
    db.linked(1, "resumed").await;
    db.assert_corrupt("resumed only").await;
}

/// A reset whose audit row would not pass the check stores nothing.
#[tokio::test]
async fn ac42_new_epoch_whose_audit_row_does_not_name_it_stores_nothing() {
    let db = Db::new().await;
    db.session(1).await;
    let before = db.counts().await;
    assert_eq!(db.reset(2, 1, 1).await, Err(RepoError::Corrupt));
    let (line, unnamed) = (entry(2, "opening"), draft("paper_reset", "{}"));
    let wrote = db.store.ledger_new_epoch(&line, 1, &unnamed, chain).await;
    assert_eq!(wrote, Err(RepoError::Corrupt));
    assert_eq!(db.counts().await, before);
    assert_eq!(db.reset(2, 1, 2).await, Ok(2));
}

/// Only a NULL link is exempt, never the actor. Only the backfill can store NULL (bound as 0
/// here), so the insert trigger is dropped to build such a row.
#[tokio::test]
async fn forged_migration_actor_is_not_exempt() {
    let db = Db::bare(&[1]).await;
    db.event(1, "opened", "migration_0010", 99).await;
    db.assert_corrupt("forged actor").await;

    let db = Db::bare(&[1]).await;
    let sql = "DROP TRIGGER paper_session_events_audit_link";
    sqlx::query(sql).execute(&db.raw).await.unwrap();
    db.event(1, "opened", "someone", 0).await;
    db.assert_accepted("NULL link, other actor").await;
    db.event(1, "resumed", "migration_0010", 0).await;
    db.assert_corrupt("resumed with a NULL link").await;
}

/// A two-epoch database as the 0009 build left it, then upgraded by opening the store.
async fn upgraded_two_epochs() -> Db {
    let dir = tempfile::tempdir().unwrap();
    let through_0009 = dir.path().join("through_0009");
    std::fs::create_dir(&through_0009).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for file in std::fs::read_dir(source).unwrap() {
        let file = file.unwrap();
        if file.file_name().into_string().unwrap().as_str() < "0010" {
            std::fs::copy(file.path(), through_0009.join(file.file_name())).unwrap();
        }
    }
    let old = raw_pool(&dir.path().join("t.db")).await;
    let migrator = Migrator::new(through_0009.as_path()).await.unwrap();
    migrator.run(&old).await.unwrap();
    sqlx::query(
        "INSERT INTO paper_ledger (epoch, kind, amount, ts_ist) \
         VALUES (1, 'opening', '1', 't'), (1, 'charge', '1', 't'), (2, 'opening', '1', 't')",
    )
    .execute(&old)
    .await
    .unwrap();
    old.close().await;
    Db::open(dir).await
}

/// AC-9 and RG-218-1: the backfill is accepted; the fixture's raw `resumed` row (`audit_seq` 1,
/// no such audit row) is refused.
#[tokio::test]
async fn upgrade_fixture_forged_resumed_is_corrupt() {
    let good = upgraded_two_epochs().await;
    let read = good.store.ledger_current_epoch().await.unwrap();
    assert_eq!((read.len(), read[0].epoch), (1, 2), "highest epoch active");
    good.assert_accepted("upgraded database").await;

    let db = upgraded_two_epochs().await;
    db.event(2, "resumed", "a", 1).await;
    // Reopened: the refusal is the stored state's, as at a startup.
    let again = Db::open(db.dir).await;
    again.assert_corrupt("upgrade fixture, reopened").await;
}
