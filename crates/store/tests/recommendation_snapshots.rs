//! LIVE slice 1 acceptance (AC-11..AC-15): the append-only `recommendation_snapshots` table and
//! `SqliteRecommendationSnapshotRepo`. Written before the code, from the acceptance criteria only.
//!
//! Names assumed (the criteria do not give them; change the consts and helpers below in ONE place
//! if a name moves): table `recommendation_snapshots` with columns `idea_id`, `strategy_id`,
//! `symbol`, `side`, `entry`, `stop`, `why`; constructor `SqliteRecommendationSnapshotRepo::new(
//! SqliteStore)` (taken by value; `SqliteStore` is `Clone`), exported from `bazaar_store`; the
//! repo is `Send + Sync` and used through the core port `RecommendationSnapshotRepo`.
//! The decimal and enum columns carry no CHECK of their own (like `backtest_runs`): the read
//! path, `RecommendationSnapshot::from_stored`, judges every row. Raw damage runs with
//! `ignore_check_constraints` on, so a row is refused by the read path, not by a CHECK.
//! The repo cannot reach the store's pool from here, so "store fault" is a dropped table and
//! "past the io timeout" is a put that waits on a write lock held by another connection.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

use std::borrow::Cow;
use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use bazaar_core::backtest_run::{CostBasis, RunId};
use bazaar_core::decision_replay::PutOutcome;
use bazaar_core::evidence::{RunEvidence, RunEvidenceInput, UniverseBasis};
use bazaar_core::ports::RepoError;
use bazaar_core::recommendation::{
    Field, IDEA_ID_LEN, IdeaId, RecommendationSnapshot, RecommendationSnapshotRepo, Regime, Side,
    SnapshotInput, UnknownReason,
};
use bazaar_store::{SqliteRecommendationSnapshotRepo, SqliteStore};
use chrono::TimeZone;
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;
use sqlx::migrate::{Migration, MigrationType, Migrator};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{AssertSqlSafe, SqlStr, SqlitePool};

const TABLE: &str = "recommendation_snapshots";
const MARKER: &str = "PLANTEDMARKER";

macro_rules! sql {
    ($file:literal) => {
        include_str!(concat!("../migrations/", $file))
    };
}

/// The shipped 0001-0014, as the build before this slice left them.
const OLD: [&str; 14] = [
    sql!("0001_instruments.sql"),
    sql!("0002_candles.sql"),
    sql!("0003_orders.sql"),
    sql!("0004_approvals.sql"),
    sql!("0005_killswitch.sql"),
    sql!("0006_audit_log.sql"),
    sql!("0007_kill_switch_events.sql"),
    sql!("0008_audit_continuity.sql"),
    sql!("0009_paper_ledger.sql"),
    sql!("0010_paper_session_events.sql"),
    sql!("0011_paper_ledger_fill_fields.sql"),
    sql!("0012_append_only_no_replace.sql"),
    sql!("0013_decision_replays.sql"),
    sql!("0014_backtest_runs.sql"),
];

fn dec(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn known(s: &str) -> Field<Decimal> {
    Field::Known(dec(s))
}

fn evidence(own: u32) -> RunEvidence {
    RunEvidence::new(RunEvidenceInput {
        run_id: RunId::from(7),
        pooled_trades: 400,
        pooled_profit_factor: Some(dec("1.45")),
        pooled_expectancy_r: Some(dec("0.21")),
        walk_forward_pass: true,
        cost_basis: CostBasis::Approximate,
        universe_size: 50,
        traded_instruments: 45,
        universe_basis: UniverseBasis::CurrentMembers,
        own_trades: own,
        own_net_after_charges: if own > 0 {
            dec("812.40")
        } else {
            Decimal::ZERO
        },
        own_expectancy_r: (own > 0).then(|| dec("0.12")),
    })
    .unwrap()
}

/// Every field Known, with trailing zeros that a float or a normalising store would lose.
fn base() -> SnapshotInput {
    SnapshotInput {
        strategy_id: "orb".into(),
        instrument_token: 738_561,
        symbol: "RELIANCE".into(),
        side: Side::Buy,
        entry: known("2500.50"),
        zone: Field::Known((dec("2495.00"), dec("2505.00"))),
        stop: known("2450.00"),
        target: known("2600.00"),
        qty: Field::Known(8),
        charges: known("47.30"),
        risk_inr: known("451.30"),
        regime: Field::Known(Regime::Up),
        why: vec![
            "Max loss Rs 451.30 including charges.".into(),
            "Second reason line.".into(),
        ],
        as_of: Kolkata.with_ymd_and_hms(2026, 12, 10, 15, 30, 0).unwrap(),
        evidence: Field::Known(evidence(42)),
        min_trades_evidence: 30,
    }
}

/// Every field that can be Unknown is Unknown, each with its own reason.
fn all_unknown() -> SnapshotInput {
    SnapshotInput {
        entry: Field::Unknown(UnknownReason::NoPrice),
        zone: Field::Unknown(UnknownReason::NoEntryZone),
        stop: Field::Unknown(UnknownReason::NoStop),
        target: Field::Unknown(UnknownReason::NoTarget),
        qty: Field::Unknown(UnknownReason::NotSized),
        charges: Field::Unknown(UnknownReason::ChargesUnavailable),
        risk_inr: Field::Unknown(UnknownReason::RiskUnavailable),
        regime: Field::Unknown(UnknownReason::RegimeUnavailable),
        evidence: Field::Unknown(UnknownReason::NoEvidence),
        ..base()
    }
}

fn with(change: impl FnOnce(&mut SnapshotInput)) -> SnapshotInput {
    let mut i = base();
    change(&mut i);
    i
}

fn snap(input: SnapshotInput) -> RecommendationSnapshot {
    RecommendationSnapshot::new(input).expect("valid snapshot")
}

struct Db {
    dir: tempfile::TempDir,
    store: SqliteStore,
    repo: Arc<SqliteRecommendationSnapshotRepo>,
    raw: SqlitePool,
}

impl Db {
    fn path(&self) -> std::path::PathBuf {
        self.dir.path().join("t.db")
    }
}

async fn raw_pool(path: &Path) -> SqlitePool {
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .pragma("ignore_check_constraints", "ON");
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .unwrap()
}

async fn db() -> Db {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let store = SqliteStore::open(&path).await.unwrap();
    let repo = Arc::new(SqliteRecommendationSnapshotRepo::new(store.clone()));
    let raw = raw_pool(&path).await;
    Db {
        dir,
        store,
        repo,
        raw,
    }
}

async fn exec(raw: &SqlitePool, sql: &str) -> Result<(), sqlx::Error> {
    sqlx::query(AssertSqlSafe(sql.to_string()))
        .execute(raw)
        .await
        .map(|_| ())
}

async fn count(raw: &SqlitePool, table: &str) -> i64 {
    sqlx::query_scalar(AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(raw)
        .await
        .unwrap()
}

async fn drop_triggers(raw: &SqlitePool) {
    let names: Vec<String> = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT name FROM sqlite_master WHERE type='trigger' AND tbl_name='{TABLE}'"
    )))
    .fetch_all(raw)
    .await
    .unwrap();
    for n in names {
        exec(raw, &format!("DROP TRIGGER {n}")).await.unwrap();
    }
}

/// The whole stored row as text, every column and its SQLite type: byte-level "unchanged".
async fn row_dump(raw: &SqlitePool, id: &str) -> Vec<String> {
    let cols: Vec<String> = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT name FROM pragma_table_info('{TABLE}') ORDER BY cid"
    )))
    .fetch_all(raw)
    .await
    .unwrap();
    let expr = cols
        .iter()
        .map(|c| format!("typeof({c}) || ':' || hex({c})"))
        .collect::<Vec<_>>()
        .join(" || '|' || ");
    sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT {expr} FROM {TABLE} WHERE idea_id = '{id}'"
    )))
    .fetch_all(raw)
    .await
    .unwrap()
}

async fn put(db: &Db, s: &RecommendationSnapshot) -> Result<PutOutcome, RepoError> {
    db.repo.put(s).await
}

async fn get(
    db: &Db,
    s: &RecommendationSnapshot,
) -> Result<Option<RecommendationSnapshot>, RepoError> {
    db.repo.get(s.idea_id()).await
}

fn id_text(s: &RecommendationSnapshot) -> String {
    s.idea_id().as_str().to_owned()
}

// ---- AC-11: the migration -----------------------------------------------------------------

#[tokio::test]
async fn snapshot_row_cannot_be_updated_ac11() {
    let db = db().await;
    let s = snap(base());
    put(&db, &s).await.unwrap();
    let id = id_text(&s);
    let before = row_dump(&db.raw, &id).await;
    assert_eq!(before.len(), 1);
    // One column, a text column and a money column: every one is refused, by the trigger.
    for sql in [
        format!("UPDATE {TABLE} SET symbol = 'TCS' WHERE idea_id = '{id}'"),
        format!("UPDATE {TABLE} SET stop = '1.00' WHERE idea_id = '{id}'"),
        format!(
            "UPDATE {TABLE} SET idea_id = '{}' WHERE idea_id = '{id}'",
            "a".repeat(IDEA_ID_LEN)
        ),
        format!("UPDATE {TABLE} SET symbol = symbol"),
    ] {
        let err = exec(&db.raw, &sql).await.expect_err(&sql);
        let text = err.to_string().to_lowercase();
        assert!(
            text.contains("snapshot") && !text.contains("no such"),
            "refused by the immutability trigger, not by a typo: {text} ({sql})"
        );
    }
    assert_eq!(row_dump(&db.raw, &id).await, before, "row byte-identical");
    assert_eq!(get(&db, &s).await, Ok(Some(s.clone())));
    // Guard proof: the same UPDATE succeeds once the triggers are gone, so it was the trigger.
    drop_triggers(&db.raw).await;
    exec(
        &db.raw,
        &format!("UPDATE {TABLE} SET symbol = 'TCS' WHERE idea_id = '{id}'"),
    )
    .await
    .expect("update works without the trigger");
}

#[tokio::test]
async fn snapshot_row_cannot_be_deleted_ac11() {
    let db = db().await;
    let a = snap(base());
    let b = snap(with(|i| i.symbol = "TCS".into()));
    put(&db, &a).await.unwrap();
    put(&db, &b).await.unwrap();
    let before = row_dump(&db.raw, &id_text(&a)).await;
    for sql in [
        format!("DELETE FROM {TABLE} WHERE idea_id = '{}'", id_text(&a)),
        format!("DELETE FROM {TABLE}"),
    ] {
        let err = exec(&db.raw, &sql).await.expect_err(&sql);
        let text = err.to_string().to_lowercase();
        assert!(
            text.contains("snapshot") && !text.contains("no such"),
            "refused by the immutability trigger: {text} ({sql})"
        );
    }
    assert_eq!(
        count(&db.raw, TABLE).await,
        2,
        "nothing vanished, not even the second row"
    );
    assert_eq!(row_dump(&db.raw, &id_text(&a)).await, before);
    // Also not through REPLACE semantics.
    assert!(
        exec(
            &db.raw,
            &format!(
                "INSERT OR REPLACE INTO {TABLE} SELECT * FROM {TABLE} WHERE idea_id = '{}'",
                id_text(&a)
            )
        )
        .await
        .is_err(),
        "INSERT OR REPLACE deletes the old row, which the delete trigger or the key refuses"
    );
    assert_eq!(count(&db.raw, TABLE).await, 2);
    drop_triggers(&db.raw).await;
    exec(&db.raw, &format!("DELETE FROM {TABLE}"))
        .await
        .expect("delete works without the trigger");
}

/// Copy a valid row under another id with raw SQL (column-agnostic besides `idea_id`).
async fn insert_copy_with_id(
    raw: &SqlitePool,
    from: &str,
    new_id: &str,
) -> Result<(), sqlx::Error> {
    exec(raw, "DROP TABLE IF EXISTS temp.snapcopy")
        .await
        .unwrap();
    exec(
        raw,
        &format!("CREATE TEMP TABLE snapcopy AS SELECT * FROM {TABLE} WHERE idea_id = '{from}'"),
    )
    .await
    .unwrap();
    exec(raw, &format!("UPDATE snapcopy SET idea_id = '{new_id}'"))
        .await
        .unwrap();
    exec(raw, &format!("INSERT INTO {TABLE} SELECT * FROM snapcopy")).await
}

#[tokio::test]
async fn snapshot_idea_id_check_ac11() {
    let db = db().await;
    let s = snap(base());
    put(&db, &s).await.unwrap();
    let id = id_text(&s);
    // The CHECK is what refuses: it must hold with ignore_check_constraints OFF.
    exec(&db.raw, "PRAGMA ignore_check_constraints = OFF")
        .await
        .unwrap();
    // Control: a different, well-formed id inserts, so the cases below fail on the id alone.
    insert_copy_with_id(&db.raw, &id, &"0123456789abcdef".repeat(4))
        .await
        .expect("well-formed id");
    assert_eq!(count(&db.raw, TABLE).await, 2);
    let bad = [
        ("empty", String::new()),
        ("63 chars", "a".repeat(IDEA_ID_LEN - 1)),
        ("65 chars", "a".repeat(IDEA_ID_LEN + 1)),
        ("uppercase", "A".repeat(IDEA_ID_LEN)),
        (
            "one uppercase among lowercase",
            format!("{}B", "a".repeat(IDEA_ID_LEN - 1)),
        ),
        ("non-hex g", format!("{}g", "a".repeat(IDEA_ID_LEN - 1))),
        (
            "trailing newline, 64 chars",
            format!("{}\n", "a".repeat(IDEA_ID_LEN - 1)),
        ),
        ("space", format!("{} ", "a".repeat(IDEA_ID_LEN - 1))),
        (
            "non-ascii digit",
            format!("{}\u{0663}", "a".repeat(IDEA_ID_LEN - 1)),
        ),
    ];
    for (name, id_bad) in bad {
        let err = insert_copy_with_id(&db.raw, &id, &id_bad)
            .await
            .expect_err(name);
        assert!(
            err.to_string().to_lowercase().contains("check"),
            "{name}: refused by a CHECK constraint, got {err}"
        );
    }
    assert_eq!(count(&db.raw, TABLE).await, 2, "no bad id got in");
    // The length in the CHECK is core's constant.
    assert_eq!(IDEA_ID_LEN, 64);
}

#[tokio::test]
async fn snapshot_money_columns_are_text_never_real_ac11() {
    let db = db().await;
    let s = snap(base());
    put(&db, &s).await.unwrap();
    let id = id_text(&s);
    let cols: Vec<(String, String)> = sqlx::query_as(AssertSqlSafe(format!(
        "SELECT name, upper(type) FROM pragma_table_info('{TABLE}')"
    )))
    .fetch_all(&db.raw)
    .await
    .unwrap();
    assert!(!cols.is_empty(), "the table exists");
    for (name, ty) in &cols {
        assert!(
            !["REAL", "FLOAT", "DOUBLE", "NUMERIC", "DECIMAL"]
                .iter()
                .any(|t| ty.contains(t)),
            "column {name} is declared {ty}"
        );
        let stored: String = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT typeof({name}) FROM {TABLE} WHERE idea_id = '{id}'"
        )))
        .fetch_one(&db.raw)
        .await
        .unwrap();
        assert_ne!(stored, "real", "column {name} holds a REAL");
    }
    // The decimal text is stored as given (scale kept), in a TEXT column, for each money field.
    for want in ["2500.50", "2450.00", "2600.00", "47.30", "451.30"] {
        let mut found = false;
        for (name, ty) in &cols {
            let hit: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
                "SELECT count(*) FROM {TABLE} WHERE idea_id = '{id}' AND typeof({name}) = 'text' \
                 AND ({name} = '{want}' OR {name} LIKE '%{want}%')"
            )))
            .fetch_one(&db.raw)
            .await
            .unwrap();
            if hit > 0 {
                assert!(
                    ty.contains("TEXT"),
                    "{name} holds {want} but is declared {ty}"
                );
                found = true;
            }
        }
        assert!(found, "{want} is stored as text with its scale");
    }
}

#[tokio::test]
async fn snapshot_migration_keeps_earlier_tables_ac11() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    // A database holding every earlier table, with rows, exactly as 0014 left it.
    let raw = raw_pool(&path).await;
    let list = OLD
        .iter()
        .zip(1..)
        .map(|(sql, v)| {
            Migration::new(
                v,
                Cow::Borrowed("old"),
                MigrationType::Simple,
                SqlStr::from_static(sql),
                false,
            )
        })
        .collect();
    Migrator::with_migrations(list).run(&raw).await.unwrap();
    for (kind, amount, ts) in [
        ("opening", "100000", "2026-03-02T09:00:00+05:30"),
        ("charge", "-12.340", "2026-03-02T09:20:00+05:30"),
    ] {
        sqlx::query("INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist) VALUES (1, ?, ?, NULL, ?)")
            .bind(kind)
            .bind(amount)
            .bind(ts)
            .execute(&raw)
            .await
            .unwrap();
    }
    let dumps = [
        "SELECT name || '|' || sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY name",
        "SELECT id || '|' || epoch || '|' || kind || '|' || amount || '|' || ts_ist FROM paper_ledger ORDER BY id",
    ];
    let mut before = Vec::new();
    for q in dumps {
        before.push(
            sqlx::query_scalar::<_, String>(AssertSqlSafe(q.to_string()))
                .fetch_all(&raw)
                .await
                .unwrap(),
        );
    }
    assert_ne!(before[1], [] as [String; 0]);
    raw.close().await;

    // First open applies 0015; the second is a no-op. Both keep everything.
    for round in 0..2 {
        let store = SqliteStore::open(&path).await.unwrap();
        drop(store);
        let raw = raw_pool(&path).await;
        let tables: Vec<String> =
            sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type = 'table'")
                .fetch_all(&raw)
                .await
                .unwrap();
        assert!(
            tables.iter().any(|t| t == TABLE),
            "round {round}: 0015 created the table"
        );
        for (i, q) in dumps.iter().enumerate() {
            let now = sqlx::query_scalar::<_, String>(AssertSqlSafe(q.to_string()))
                .fetch_all(&raw)
                .await
                .unwrap();
            let kept = if i == 0 {
                // Earlier objects unchanged (the new table and its triggers are extra).
                before[0].iter().all(|b| now.contains(b))
            } else {
                now == before[1]
            };
            assert!(kept, "round {round}: earlier data intact for {q}");
        }
        assert_eq!(count(&raw, TABLE).await, 0);
        raw.close().await;
    }
}

// ---- AC-12: put ---------------------------------------------------------------------------

#[tokio::test]
async fn put_new_id_is_stored_ac12() {
    let db = db().await;
    let a = snap(base());
    let b = snap(with(|i| i.symbol = "TCS".into()));
    assert_ne!(a.idea_id(), b.idea_id());
    assert_eq!(put(&db, &a).await, Ok(PutOutcome::Stored));
    assert_eq!(count(&db.raw, TABLE).await, 1);
    assert_eq!(get(&db, &b).await, Ok(None), "other ids are not there yet");
    assert_eq!(put(&db, &b).await, Ok(PutOutcome::Stored));
    assert_eq!(count(&db.raw, TABLE).await, 2);
    // Each reads back as itself: the second put did not touch the first.
    assert_eq!(get(&db, &a).await, Ok(Some(a.clone())));
    assert_eq!(get(&db, &b).await, Ok(Some(b.clone())));
}

#[tokio::test]
async fn put_identical_is_already_stored_ac12() {
    let db = db().await;
    for s in [snap(base()), snap(all_unknown())] {
        assert_eq!(put(&db, &s).await, Ok(PutOutcome::Stored));
        let before = row_dump(&db.raw, &id_text(&s)).await;
        // Again, and again: AlreadyStored every time, byte-identical, still one row for the id.
        for _ in 0..3 {
            assert_eq!(put(&db, &s).await, Ok(PutOutcome::AlreadyStored));
        }
        // A separately built snapshot with the same figures is identical too (not pointer or
        // Debug identity).
        let again = RecommendationSnapshot::new(s_input(&s)).unwrap();
        assert_eq!(put(&db, &again).await, Ok(PutOutcome::AlreadyStored));
        assert_eq!(row_dump(&db.raw, &id_text(&s)).await, before);
    }
    assert_eq!(
        count(&db.raw, TABLE).await,
        2,
        "one row per id, no duplicates"
    );
}

/// Rebuild the input of a snapshot from its getters.
fn s_input(s: &RecommendationSnapshot) -> SnapshotInput {
    SnapshotInput {
        strategy_id: s.strategy_id().to_owned(),
        instrument_token: s.instrument_token(),
        symbol: s.symbol().to_owned(),
        side: s.side(),
        entry: s.entry().clone(),
        zone: s.zone().clone(),
        stop: s.stop().clone(),
        target: s.target().clone(),
        qty: s.qty().clone(),
        charges: s.charges().clone(),
        risk_inr: s.risk_inr().clone(),
        regime: s.regime().clone(),
        why: s.why().to_vec(),
        as_of: s.as_of(),
        evidence: s.evidence().clone(),
        min_trades_evidence: s.min_trades_evidence(),
    }
}

/// Same id (the figures the id hashes are untouched), one other field different each time.
fn conflicting() -> Vec<(&'static str, SnapshotInput)> {
    vec![
        (
            "zone",
            with(|i| i.zone = Field::Known((dec("2490.00"), dec("2505.00")))),
        ),
        (
            "zone unknown",
            with(|i| i.zone = Field::Unknown(UnknownReason::NoEntryZone)),
        ),
        ("charges", with(|i| i.charges = known("47.31"))),
        (
            "charges scale only is the same value",
            with(|i| i.charges = known("47.3")),
        ),
        (
            "charges unknown",
            with(|i| i.charges = Field::Unknown(UnknownReason::ChargesUnavailable)),
        ),
        ("risk_inr", with(|i| i.risk_inr = known("451.31"))),
        (
            "risk unknown",
            with(|i| i.risk_inr = Field::Unknown(UnknownReason::RiskUnavailable)),
        ),
        ("regime", with(|i| i.regime = Field::Known(Regime::Down))),
        (
            "regime unknown",
            with(|i| i.regime = Field::Unknown(UnknownReason::RegimeUnavailable)),
        ),
        (
            "why text",
            with(|i| {
                i.why = vec![
                    "Max loss Rs 451.30 including charges!".into(),
                    "Second reason line.".into(),
                ];
            }),
        ),
        ("why extra line", with(|i| i.why.push("Third.".into()))),
        ("why order", with(|i| i.why.reverse())),
        (
            "evidence own n",
            with(|i| i.evidence = Field::Known(evidence(43))),
        ),
        (
            "evidence unknown",
            with(|i| i.evidence = Field::Unknown(UnknownReason::NoEvidence)),
        ),
        ("min_trades_evidence", with(|i| i.min_trades_evidence = 31)),
    ]
}

#[tokio::test]
async fn put_conflict_keeps_first_row_ac12() {
    let first = snap(base());
    for (name, input) in conflicting() {
        let other = snap(input);
        assert_eq!(
            other.idea_id(),
            first.idea_id(),
            "{name}: same id by construction"
        );
        if name == "charges scale only is the same value" {
            // 47.3 and 47.30 are one number, but the scale is part of the stored text, so the
            // real outcome is Conflict; the first row stays untouched.
            let db = db().await;
            assert_eq!(put(&db, &first).await, Ok(PutOutcome::Stored));
            let before = row_dump(&db.raw, &id_text(&first)).await;
            assert_eq!(put(&db, &other).await, Err(RepoError::Conflict), "{name}");
            assert_eq!(row_dump(&db.raw, &id_text(&first)).await, before, "{name}");
            assert_eq!(count(&db.raw, TABLE).await, 1, "{name}");
            continue;
        }
        assert_ne!(other, first, "{name}: really different content");
        let db = db().await;
        assert_eq!(put(&db, &first).await, Ok(PutOutcome::Stored));
        let before = row_dump(&db.raw, &id_text(&first)).await;
        assert_eq!(put(&db, &other).await, Err(RepoError::Conflict), "{name}");
        // Every field of the first snapshot, byte for byte; no second row.
        assert_eq!(get(&db, &first).await, Ok(Some(first.clone())), "{name}");
        assert_eq!(row_dump(&db.raw, &id_text(&first)).await, before, "{name}");
        assert_eq!(count(&db.raw, TABLE).await, 1, "{name}");
        // And the first one is still AlreadyStored, so a conflict did not poison the id.
        assert_eq!(
            put(&db, &first).await,
            Ok(PutOutcome::AlreadyStored),
            "{name}"
        );
    }
}

#[tokio::test]
async fn put_identical_decides_on_stored_form_not_debug_text_ac12() {
    // Two snapshots with equal Decimal values but a different scale: `Decimal ==` says equal,
    // the canonical stored text differs. The answer is Conflict (the scale is part of the stored text):
    // never a second row, never a changed first row, and a get returns the first figures.
    let db = db().await;
    let first = snap(base());
    let rescaled = snap(with(|i| i.charges = known("47.3")));
    assert_eq!(put(&db, &first).await, Ok(PutOutcome::Stored));
    let before = row_dump(&db.raw, &id_text(&first)).await;
    assert_eq!(
        first.charges(),
        rescaled.charges(),
        "same number, different scale"
    );
    assert_eq!(
        put(&db, &rescaled).await,
        Err(RepoError::Conflict),
        "stored text differs, so Conflict, never AlreadyStored"
    );
    assert_eq!(row_dump(&db.raw, &id_text(&first)).await, before);
    assert_eq!(count(&db.raw, TABLE).await, 1);
    let back = get(&db, &first).await.unwrap().unwrap();
    assert_eq!(
        back.charges().clone().known().map(ToString::to_string),
        Some("47.30".into())
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_puts_one_wins_ac12() {
    let db = db().await;
    for round in 0..20u32 {
        // A fresh id per round (different token), the two contents differ in a non-id field.
        let a = snap(with(|i| i.instrument_token = 1000 + u64::from(round)));
        let b = snap(SnapshotInput {
            risk_inr: known("999.99"),
            ..s_input(&a)
        });
        assert_eq!(a.idea_id(), b.idea_id());
        let (repo_a, repo_b) = (db.repo.clone(), db.repo.clone());
        let (a2, b2) = (a.clone(), b.clone());
        let ta = tokio::spawn(async move { repo_a.put(&a2).await });
        let tb = tokio::spawn(async move { repo_b.put(&b2).await });
        let (ra, rb) = (ta.await.unwrap(), tb.await.unwrap());
        let winners = [&ra, &rb]
            .iter()
            .filter(|r| matches!(r, Ok(PutOutcome::Stored)))
            .count();
        let losers = [&ra, &rb]
            .iter()
            .filter(|r| matches!(r, Err(RepoError::Conflict)))
            .count();
        assert_eq!((winners, losers), (1, 1), "round {round}: {ra:?} / {rb:?}");
        let stored = db.repo.get(a.idea_id()).await.unwrap().unwrap();
        let winner = if ra == Ok(PutOutcome::Stored) { &a } else { &b };
        assert_eq!(
            &stored, winner,
            "round {round}: the stored one is the one that was Stored"
        );
    }
    assert_eq!(count(&db.raw, TABLE).await, 20, "one row per round");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_identical_puts_one_stored_one_already_ac12() {
    let db = db().await;
    let s = snap(base());
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let (repo, s) = (db.repo.clone(), s.clone());
            tokio::spawn(async move { repo.put(&s).await })
        })
        .collect();
    let mut results = Vec::new();
    for t in tasks {
        results.push(t.await.unwrap());
    }
    assert_eq!(
        results
            .iter()
            .filter(|r| **r == Ok(PutOutcome::Stored))
            .count(),
        1
    );
    assert_eq!(
        results
            .iter()
            .filter(|r| **r == Ok(PutOutcome::AlreadyStored))
            .count(),
        7
    );
    assert_eq!(count(&db.raw, TABLE).await, 1);
}

// ---- AC-13: get ---------------------------------------------------------------------------

#[tokio::test]
async fn get_unknown_is_none_ac13() {
    let db = db().await;
    let stored = snap(base());
    put(&db, &stored).await.unwrap();
    let other = snap(with(|i| i.symbol = "TCS".into()));
    assert_eq!(get(&db, &other).await, Ok(None));
    // On an empty table too, and for an id that differs from a stored one in its last char only.
    let empty = db_empty().await;
    assert_eq!(get(&empty, &stored).await, Ok(None));
    let near = IdeaId::parse(&format!("{}{}", &id_text(&stored)[..IDEA_ID_LEN - 1], "0")).unwrap();
    if near != *stored.idea_id() {
        assert_eq!(db.repo.get(&near).await, Ok(None));
    }
}

async fn db_empty() -> Db {
    db().await
}

#[tokio::test]
async fn get_store_fault_is_unavailable_ac13() {
    let db = db().await;
    let s = snap(base());
    put(&db, &s).await.unwrap();
    // The store loses its table: not "not found", not a default snapshot.
    drop_triggers(&db.raw).await;
    exec(&db.raw, &format!("DROP TABLE {TABLE}")).await.unwrap();
    assert_eq!(get(&db, &s).await, Err(RepoError::Unavailable));
    // A failed put leaves nothing behind either.
    let fresh = snap(with(|i| i.symbol = "TCS".into()));
    assert_eq!(put(&db, &fresh).await, Err(RepoError::Unavailable));
    exec(&db.raw, &format!("CREATE TABLE {TABLE} (idea_id TEXT)"))
        .await
        .unwrap();
    assert_eq!(
        count(&db.raw, TABLE).await,
        0,
        "no half row from the failed put"
    );
}

#[tokio::test]
async fn put_blocked_by_write_lock_is_unavailable_ac13() {
    // A write lock held by another connection: a put cannot run, and past the store's io
    // timeout it is Unavailable (not Other, not a hang). The outer limit only stops a hang.
    let db = db().await;
    let held = raw_pool(&db.path()).await;
    exec(&held, "BEGIN IMMEDIATE").await.unwrap();
    let s = snap(base());
    let out = tokio::time::timeout(Duration::from_secs(60), db.repo.put(&s))
        .await
        .expect("the call must give up by itself within the store's io timeout");
    assert_eq!(out, Err(RepoError::Unavailable));
    exec(&held, "ROLLBACK").await.unwrap();
    assert_eq!(
        count(&db.raw, TABLE).await,
        0,
        "the timed-out put left no row"
    );
    // Once the lock is gone the same put works: the timeout did not poison the repo.
    assert_eq!(put(&db, &s).await, Ok(PutOutcome::Stored));
}

/// Store a good row and a second good row, damage the first with `sql` (triggers dropped,
/// checks ignored), and read both back. The damaging UPDATE must succeed: a misnamed column
/// panics here, so no test is vacuous.
async fn damaged(
    sql: impl Fn(&str) -> String,
) -> (
    RecommendationSnapshot,
    Result<Option<RecommendationSnapshot>, RepoError>,
    RecommendationSnapshot,
    Db,
) {
    let db = db().await;
    let bad = snap(base());
    let good = snap(with(|i| i.symbol = "TCS".into()));
    put(&db, &bad).await.unwrap();
    put(&db, &good).await.unwrap();
    drop_triggers(&db.raw).await;
    exec(&db.raw, &sql(&id_text(&bad)))
        .await
        .expect("the damaging statement must apply");
    let read = db.repo.get(bad.idea_id()).await;
    (bad, read, good, db)
}

/// SQL for the stored evidence text of `evidence(42)` (12 `|` fields) with the cost field
/// replaced by the SQL expression given.
fn evidence_with_cost(cost_sql: &str) -> String {
    format!("'7|400|1.45|0.21|1|' || {cost_sql} || '|50|45|current_members|42|812.40|0.12'")
}

/// Each damaged why / evidence case above has a twin that differs only by the control
/// character: it must read Ok, so the shape of the damaged text is right and only the
/// character (or the unknown cost text it makes) is what refuses the row.
#[tokio::test]
async fn get_twin_rows_without_the_control_char_read_ok_ac13() {
    let twins: Vec<(&str, String)> = vec![
        (
            "why, valid JSON, no control char",
            "UPDATE {T} SET why = '[\"a\"]' WHERE idea_id = '{id}'".into(),
        ),
        (
            "evidence, 12 fields, plain cost field",
            format!(
                "UPDATE {{T}} SET evidence = {} WHERE idea_id = '{{id}}'",
                evidence_with_cost("'approximate'")
            ),
        ),
    ];
    for (name, tpl) in twins {
        let (bad, read, _good, _db) =
            damaged(|id| tpl.replace("{T}", TABLE).replace("{id}", id)).await;
        let got = read.unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let got = got.unwrap_or_else(|| panic!("{name}: row missing"));
        assert_eq!(got.idea_id(), bad.idea_id(), "{name}");
        if name.starts_with("why") {
            assert_eq!(got.why(), ["a".to_owned()], "{name}");
        } else {
            assert_eq!(got.evidence(), bad.evidence(), "{name}");
        }
    }
}

#[tokio::test]
async fn get_unreadable_row_is_corrupt_ac13() {
    type Case = (&'static str, Box<dyn Fn(&str) -> String>);
    let cases: Vec<Case> = vec![
        (
            "id field damaged: bad decimal (entry)",
            Box::new(|id| {
                format!("UPDATE {TABLE} SET entry = 'zz{MARKER}zz' WHERE idea_id = '{id}'")
            }),
        ),
        (
            "id field damaged: bad decimal (stop, comma)",
            Box::new(|id| format!("UPDATE {TABLE} SET stop = '2,450.00' WHERE idea_id = '{id}'")),
        ),
        (
            "id field damaged: empty decimal (entry)",
            Box::new(|id| format!("UPDATE {TABLE} SET entry = '' WHERE idea_id = '{id}'")),
        ),
        (
            "id field damaged: unknown enum text (side)",
            Box::new(|id| {
                format!("UPDATE {TABLE} SET side = 'HODL{MARKER}' WHERE idea_id = '{id}'")
            }),
        ),
        (
            "id field damaged: lowercase enum text (side)",
            Box::new(|id| format!("UPDATE {TABLE} SET side = 'buy' WHERE idea_id = '{id}'")),
        ),
        (
            "id field damaged: newline in symbol",
            Box::new(|id| {
                format!(
                    "UPDATE {TABLE} SET symbol = 'REL' || char(10) || '{MARKER}' WHERE idea_id = '{id}'"
                )
            }),
        ),
        (
            "id field damaged: control char in strategy id",
            Box::new(|id| {
                format!(
                    "UPDATE {TABLE} SET strategy_id = 'or' || char(7) || '{MARKER}' WHERE idea_id = '{id}'"
                )
            }),
        ),
        (
            "bad decimal (charges)",
            Box::new(|id| {
                format!("UPDATE {TABLE} SET charges = 'zz{MARKER}zz' WHERE idea_id = '{id}'")
            }),
        ),
        (
            "bad decimal (risk_inr)",
            Box::new(|id| {
                format!("UPDATE {TABLE} SET risk_inr = '4,51.30' WHERE idea_id = '{id}'")
            }),
        ),
        (
            "bad decimal (zone)",
            Box::new(|id| {
                format!("UPDATE {TABLE} SET zone = 'zz{MARKER}zz' WHERE idea_id = '{id}'")
            }),
        ),
        (
            "unknown enum text (regime)",
            Box::new(|id| {
                format!("UPDATE {TABLE} SET regime = 'SIDEWAYS{MARKER}' WHERE idea_id = '{id}'")
            }),
        ),
        (
            "uppercase enum text (regime stores lowercase)",
            Box::new(|id| format!("UPDATE {TABLE} SET regime = 'UP' WHERE idea_id = '{id}'")),
        ),
        (
            "evidence, 12 fields kept: bell char inside the cost field",
            Box::new(|id| {
                format!(
                    "UPDATE {TABLE} SET evidence = {} WHERE idea_id = '{id}'",
                    evidence_with_cost(&format!("'approximate' || char(7) || '{MARKER}'"))
                )
            }),
        ),
        (
            "evidence, 12 fields kept: newline inside the cost field",
            Box::new(|id| {
                format!(
                    "UPDATE {TABLE} SET evidence = {} WHERE idea_id = '{id}'",
                    evidence_with_cost(&format!("'approximate' || char(10) || '{MARKER}'"))
                )
            }),
        ),
        (
            "why is valid JSON holding an escaped escape char (\\u001b)",
            Box::new(|id| {
                format!("UPDATE {TABLE} SET why = '[\"a\\u001b{MARKER}\"]' WHERE idea_id = '{id}'")
            }),
        ),
        (
            "why is valid JSON holding an escaped newline (\\n)",
            Box::new(|id| {
                format!("UPDATE {TABLE} SET why = '[\"a\\n{MARKER}\"]' WHERE idea_id = '{id}'")
            }),
        ),
        (
            "as_of with a non-IST offset (same instant in UTC)",
            Box::new(|id| {
                format!(
                    "UPDATE {TABLE} SET as_of = '2026-12-10T10:00:00+00:00' WHERE idea_id = '{id}'"
                )
            }),
        ),
        (
            "unknown: code not in the reason list (charges)",
            Box::new(|id| {
                format!("UPDATE {TABLE} SET charges = 'unknown:nope' WHERE idea_id = '{id}'")
            }),
        ),
        (
            "negative instrument token",
            Box::new(|id| {
                format!("UPDATE {TABLE} SET instrument_token = -1 WHERE idea_id = '{id}'")
            }),
        ),
        (
            "negative min_trades_evidence",
            Box::new(|id| {
                format!("UPDATE {TABLE} SET min_trades_evidence = -1 WHERE idea_id = '{id}'")
            }),
        ),
        (
            "id field damaged: stop on the wrong side (buy, stop above entry)",
            Box::new(|id| format!("UPDATE {TABLE} SET stop = '2600.00' WHERE idea_id = '{id}'")),
        ),
        (
            "id field damaged: figures no longer match the id",
            Box::new(|id| format!("UPDATE {TABLE} SET symbol = 'INFY' WHERE idea_id = '{id}'")),
        ),
        (
            "id no longer matches the figures",
            Box::new(|id| {
                format!(
                    "UPDATE {TABLE} SET idea_id = '{}' WHERE idea_id = '{id}'",
                    "c".repeat(IDEA_ID_LEN)
                )
            }),
        ),
    ];
    for (name, sql) in cases {
        let id_change = name.starts_with("id no longer");
        let (bad, read, good, db) = damaged(|id| sql(id)).await;
        let read = if id_change {
            db.repo
                .get(&IdeaId::parse(&"c".repeat(IDEA_ID_LEN)).unwrap())
                .await
        } else {
            read
        };
        assert_eq!(
            read,
            Err(RepoError::Corrupt),
            "{name}: exact variant, never None or a default"
        );
        let err = read.unwrap_err();
        for text in [
            err.to_string(),
            format!("{err:?}"),
            err.safe_reason().to_owned(),
        ] {
            assert!(
                !text.contains(MARKER),
                "{name}: row content leaked into {text}"
            );
            assert!(
                !text.contains("2500"),
                "{name}: row content leaked into {text}"
            );
        }
        // One bad row is Corrupt for its own id only: the neighbour still reads, and a retry
        // of the bad one is still Corrupt (nothing was repaired or deleted behind our back).
        assert_eq!(
            db.repo.get(good.idea_id()).await,
            Ok(Some(good.clone())),
            "{name}: neighbour"
        );
        if !id_change {
            assert_eq!(
                db.repo.get(bad.idea_id()).await,
                Err(RepoError::Corrupt),
                "{name}: retry"
            );
        }
        assert_eq!(count(&db.raw, TABLE).await, 2, "{name}: nothing deleted");
        // A put of the good original over its damaged id is not a way to hide the damage.
        if !id_change {
            let again = put(&db, &bad).await;
            assert_eq!(
                again,
                Err(RepoError::Conflict),
                "{name}: damaged row is never silently AlreadyStored"
            );
        }
    }
}

// ---- AC-14: round trip and source scan -----------------------------------------------------

#[tokio::test]
async fn snapshot_round_trips_every_field_ac14() {
    let db = db().await;
    let full = snap(base());
    let unknown = snap(all_unknown());
    let low = snap(with(|i| {
        i.symbol = "INFY".into();
        i.side = Side::Sell;
        i.entry = known("1500.00");
        i.stop = known("1530.00");
        i.target = known("1450.00");
        i.evidence = Field::Known(evidence(0));
        i.regime = Field::Known(Regime::Down);
    }));
    assert!(low.low_evidence());
    for s in [&full, &unknown, &low] {
        put(&db, s).await.unwrap();
    }
    for s in [&full, &unknown, &low] {
        let back = db.repo.get(s.idea_id()).await.unwrap().unwrap();
        assert_eq!(&back, s, "whole snapshot equal");
        assert_eq!(back.idea_id(), s.idea_id());
        assert_eq!(back.low_evidence(), s.low_evidence());
        assert_eq!(back.side(), s.side());
        assert_eq!(back.instrument_token(), s.instrument_token());
        assert_eq!(back.strategy_id(), s.strategy_id());
        assert_eq!(back.symbol(), s.symbol());
        assert_eq!(back.why(), s.why());
        assert_eq!(back.min_trades_evidence(), s.min_trades_evidence());
        // IST times unchanged: same instant, same offset text, same zone.
        assert_eq!(back.as_of().to_rfc3339(), "2026-12-10T15:30:00+05:30");
        assert_eq!(back.as_of().timezone(), Kolkata);
        // Decimal scale: `==` ignores scale, so compare the text of every Known money field.
        let text = |f: &Field<Decimal>| f.known().map(ToString::to_string);
        for (a, b) in [
            (back.entry(), s.entry()),
            (back.stop(), s.stop()),
            (back.target(), s.target()),
            (back.charges(), s.charges()),
            (back.risk_inr(), s.risk_inr()),
        ] {
            assert_eq!(text(a), text(b));
            assert_eq!(a, b, "Unknown keeps its own reason");
        }
        assert_eq!(
            back.zone()
                .known()
                .map(|(l, h)| (l.to_string(), h.to_string())),
            s.zone()
                .known()
                .map(|(l, h)| (l.to_string(), h.to_string()))
        );
        assert_eq!(back.qty(), s.qty());
        assert_eq!(back.regime(), s.regime());
        assert_eq!(back.evidence(), s.evidence());
    }
    // The known case really kept its trailing zeros; the Unknown case is Unknown, never zero.
    let back = db.repo.get(full.idea_id()).await.unwrap().unwrap();
    assert_eq!(back.charges().known().unwrap().to_string(), "47.30");
    assert_eq!(back.entry().known().unwrap().to_string(), "2500.50");
    let back = db.repo.get(unknown.idea_id()).await.unwrap().unwrap();
    assert_eq!(back.entry(), &Field::Unknown(UnknownReason::NoPrice));
    assert_eq!(back.zone(), &Field::Unknown(UnknownReason::NoEntryZone));
    assert_eq!(back.stop(), &Field::Unknown(UnknownReason::NoStop));
    assert_eq!(back.target(), &Field::Unknown(UnknownReason::NoTarget));
    assert_eq!(back.qty(), &Field::Unknown(UnknownReason::NotSized));
    assert_eq!(
        back.charges(),
        &Field::Unknown(UnknownReason::ChargesUnavailable)
    );
    assert_eq!(
        back.risk_inr(),
        &Field::Unknown(UnknownReason::RiskUnavailable)
    );
    assert_eq!(
        back.regime(),
        &Field::Unknown(UnknownReason::RegimeUnavailable)
    );
    assert_eq!(back.evidence(), &Field::Unknown(UnknownReason::NoEvidence));
    assert!(
        back.low_evidence(),
        "no evidence reads back as low evidence"
    );
    // A reopened store (a restart) returns the same thing.
    drop(db.repo);
    drop(db.store);
    db.raw.close().await;
    let again = SqliteRecommendationSnapshotRepo::new(
        SqliteStore::open(&db.dir.path().join("t.db"))
            .await
            .unwrap(),
    );
    assert_eq!(again.get(full.idea_id()).await, Ok(Some(full)));
    assert_eq!(again.put(&unknown).await, Ok(PutOutcome::AlreadyStored));
}

/// The module source before its unit tests.
fn production_source(file: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(file);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    text.split("#[cfg(test)]").next().unwrap().to_owned()
}

#[test]
fn snapshot_repo_has_no_update_delete_or_list_ac14() {
    let src = production_source("recommendation_snapshots.rs");
    let code: String = src
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    // Only put and get are public (plus the constructor).
    let mut names = Vec::new();
    for l in code.lines() {
        let t = l.trim_start();
        for pre in [
            "pub fn ",
            "pub async fn ",
            "pub(crate) fn ",
            "pub(crate) async fn ",
            "pub(super) fn ",
        ] {
            if let Some(rest) = t.strip_prefix(pre) {
                names.push(rest.split(['(', '<']).next().unwrap().to_owned());
            }
        }
    }
    for n in &names {
        assert!(
            matches!(n.as_str(), "new" | "put" | "get"),
            "unexpected public method {n} (only new, put, get)"
        );
    }
    for bad in [
        "update", "delete", "remove", "list", "all", "scan", "purge", "clear", "replace", "upsert",
        "iter",
    ] {
        assert!(
            !names.iter().any(|n| n.contains(bad)),
            "a {bad} method exists: {names:?}"
        );
    }
    // Only those two operations on the port too.
    let port = production_source("port_impls.rs");
    let at = port
        .find("RecommendationSnapshotRepo for")
        .expect("port impl in port_impls.rs");
    let block: String = port[at..].lines().take(60).collect::<Vec<_>>().join("\n");
    assert!(block.contains("fn put") && block.contains("fn get"));
    // Statements: insert and select by primary key only. Bound parameters, no string building.
    let upper = code.to_uppercase();
    for bad in [
        "UPDATE ",
        "DELETE ",
        "REPLACE",
        "ON CONFLICT",
        "DROP ",
        "TRUNCATE",
        "ALTER ",
    ] {
        assert!(!upper.contains(bad), "SQL in the repo contains {bad}");
    }
    assert!(
        !code.contains("fetch_all"),
        "every read is one row by primary key"
    );
    assert!(!upper.contains("LIMIT") && !upper.contains(" LIKE "));
    assert!(
        code.contains("idea_id = ?") || code.contains("idea_id=?"),
        "select by id with a bound parameter"
    );
    assert!(!code.contains("format!"), "no SQL built with format!");
    assert!(!code.contains("AssertSqlSafe"), "no unchecked SQL text");
    // AC-15: no rupee arithmetic, no float, no clock, no cache.
    for bad in [
        "f64",
        "f32",
        "Utc::now",
        "Local::now",
        "SystemTime",
        "Instant::now",
        "HashMap",
        "cache",
        "Cache",
    ] {
        assert!(!code.contains(bad), "the repo module mentions {bad}");
    }
    assert!(
        !code.contains(" * ")
            && !code.contains(" + ")
            && !code.contains(".checked_mul")
            && !code.contains(".checked_add"),
        "the repo computes no figure"
    );
}

#[test]
fn snapshot_migration_text_has_the_guards_ac11() {
    let sql = sql!("0015_recommendation_snapshots.sql").to_uppercase();
    assert!(sql.contains("BEFORE UPDATE") && sql.contains("BEFORE DELETE"));
    assert!(
        sql.matches("RAISE(ABORT").count() >= 2,
        "both triggers abort"
    );
    assert!(sql.contains("PRIMARY KEY"));
    assert!(sql.contains("CHECK"));
    for bad in [" REAL", " FLOAT", " DOUBLE", " NUMERIC"] {
        assert!(!sql.contains(bad), "money is TEXT, found {bad}");
    }
    assert!(
        !sql.contains("DROP TABLE") && !sql.contains("ALTER TABLE"),
        "no earlier table is touched"
    );
}

// ---- added after the first list: AC-13, AC-14, AC-15 ---------------------------------------

#[tokio::test]
async fn snapshot_returns_stored_risk_numbers_unrecomputed_ac15() {
    // Figures that do NOT agree with entry, stop and qty: (2500.50 - 2450.00) * 8 = 404.00, so
    // a repo that recomputed risk or charges would return something else. Stored is returned.
    let db = db().await;
    let s = snap(with(|i| {
        i.risk_inr = known("1.10");
        i.charges = known("0.10");
    }));
    put(&db, &s).await.unwrap();
    let before = row_dump(&db.raw, &id_text(&s)).await;
    for _ in 0..2 {
        let back = db.repo.get(s.idea_id()).await.unwrap().unwrap();
        assert_eq!(back.risk_inr().known().unwrap().to_string(), "1.10");
        assert_eq!(back.charges().known().unwrap().to_string(), "0.10");
        assert_eq!(back.qty(), &Field::Known(8));
    }
    // A read rewrites nothing, and Unknown risk stays Unknown (not computed from the levels).
    assert_eq!(row_dump(&db.raw, &id_text(&s)).await, before);
    let u = snap(with(|i| {
        // Another symbol: risk and charges are not in the id, so the id must differ.
        i.symbol = "TCS".into();
        i.risk_inr = Field::Unknown(UnknownReason::RiskUnavailable);
        i.charges = Field::Unknown(UnknownReason::ChargesUnavailable);
    }));
    put(&db, &u).await.unwrap();
    let back = db.repo.get(u.idea_id()).await.unwrap().unwrap();
    assert_eq!(
        back.risk_inr(),
        &Field::Unknown(UnknownReason::RiskUnavailable)
    );
    assert_eq!(
        back.charges(),
        &Field::Unknown(UnknownReason::ChargesUnavailable)
    );
}

#[tokio::test]
async fn snapshot_hostile_text_is_bound_not_executed_ac14() {
    let db = db().await;
    let hostile = [
        "x'); DROP TABLE recommendation_snapshots; --",
        "' OR '1'='1",
        "Robert'); DELETE FROM recommendation_snapshots; --",
        "%_\\ \"quoted\" `tick` ; PRAGMA writable_schema=1",
    ];
    let s = snap(with(|i| {
        i.why = hostile.iter().map(|t| (*t).to_owned()).collect();
    }));
    assert_eq!(put(&db, &s).await, Ok(PutOutcome::Stored));
    let other = snap(with(|i| i.symbol = "TCS".into()));
    assert_eq!(put(&db, &other).await, Ok(PutOutcome::Stored));
    assert_eq!(count(&db.raw, TABLE).await, 2, "nothing dropped or deleted");
    let back = db.repo.get(s.idea_id()).await.unwrap().unwrap();
    assert_eq!(back.why(), s.why(), "the text comes back verbatim");
    assert_eq!(back, s);
    // The same text again is the identical snapshot, not a second row.
    assert_eq!(put(&db, &s).await, Ok(PutOutcome::AlreadyStored));
    assert_eq!(count(&db.raw, TABLE).await, 2);
}

#[tokio::test]
async fn get_hostile_idea_id_is_none_ac13() {
    let db = db().await;
    let s = snap(base());
    put(&db, &s).await.unwrap();
    // Hostile text cannot become an IdeaId at all (parse refuses it), so it never reaches SQL.
    let underscores = "_".repeat(IDEA_ID_LEN);
    for text in [
        "' OR '1'='1",
        "x' OR idea_id LIKE '%",
        "%",
        underscores.as_str(),
        "a'; DROP TABLE recommendation_snapshots; --",
    ] {
        assert!(
            IdeaId::parse(text).is_err(),
            "{text:?} must be refused by parse"
        );
    }
    // Well-formed ids that are not stored: None, never the neighbour, never an error.
    for id in [
        "a".repeat(IDEA_ID_LEN),
        "0".repeat(IDEA_ID_LEN),
        "f".repeat(IDEA_ID_LEN),
    ] {
        let id = IdeaId::parse(&id).unwrap();
        assert_ne!(&id, s.idea_id());
        assert_eq!(db.repo.get(&id).await, Ok(None));
    }
    assert_eq!(count(&db.raw, TABLE).await, 1);
}

#[tokio::test]
async fn put_bad_id_is_refused_by_the_check_not_unavailable_ac11() {
    // A bad id can only reach the table by raw SQL (the core type cannot hold one). It is
    // refused by the CHECK as a database error, which is not a store outage: the repo keeps
    // working afterwards and answers Stored, not Unavailable.
    let db = db().await;
    let s = snap(base());
    put(&db, &s).await.unwrap();
    exec(&db.raw, "PRAGMA ignore_check_constraints = OFF")
        .await
        .unwrap();
    let err = insert_copy_with_id(&db.raw, &id_text(&s), &"A".repeat(IDEA_ID_LEN))
        .await
        .unwrap_err();
    assert!(
        matches!(err, sqlx::Error::Database(_)),
        "own error, not a pool or io fault: {err}"
    );
    assert!(err.to_string().to_lowercase().contains("check"));
    let next = snap(with(|i| i.symbol = "TCS".into()));
    assert_eq!(put(&db, &next).await, Ok(PutOutcome::Stored));
    assert_eq!(count(&db.raw, TABLE).await, 2);
}
