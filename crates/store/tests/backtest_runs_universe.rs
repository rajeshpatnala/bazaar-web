//! F9E slice 14d (tests first): universe columns, member and per-instrument child rows, skip
//! counts and worst drawdown stored and read back; `assessed_universes`. AC-62, AC-63, AC-88.
//! Every new storage name is assumed and listed in the shared test list; adjust the consts and
//! `universe_input()` in ONE place if a name moves. Read-side refusals assert
//! `RepoError::Corrupt`; argument refusals assert the exact `InvalidArgument(name)`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::panic,
    clippy::format_collect,
    clippy::doc_markdown,
    clippy::assert_is_empty
)]

use std::borrow::Cow;
use std::path::Path;
use std::str::FromStr;

use bazaar_core::backtest_run::{
    BacktestRunInput, BacktestRunRecord, BacktestRunRepo, ChargesRange, CostBasis, FoldRow,
    InstrumentBasis, InstrumentRow, MAX_UNIVERSES_LISTED, Pooled, RunInterval, RunKind,
    UniverseSource, Verdict, WorstDrawdown,
};
use bazaar_core::evidence::UniverseBasis;
use bazaar_core::ports::RepoError;
use bazaar_core::testutil::FakeClock;
use bazaar_store::SqliteStore;
use chrono::{NaiveDate, TimeZone};
use chrono_tz::Asia::Kolkata;
use rust_decimal::Decimal;
use sha2::{Digest, Sha256};
use sqlx::migrate::{Migration, MigrationType, Migrator};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{AssertSqlSafe, SqlStr, SqlitePool};

const RUNS: &str = "backtest_runs";
// Assumed child tables: (run_id, token) and (run_id, token, trades, net_after_charges, sum_r).
const MEMBERS: &str = "backtest_universe_members";
const INSTR: &str = "backtest_instrument_rows";
/// SHA-256 of the canonical member text "101,205,309" (known vector, computed outside the code).
const H_101_205_309: &str = "2c683a0e0693dd8a53eb211072d5ccefffccd603e88c07c2aeee25c4db75ef5c";
/// SHA-256 of "309,205,101": the same members in the wrong order.
const H_DESCENDING: &str = "b53b72a8ecaf50bcf99e2aa1ced3d491f97a131c1cd6601525fea7208e503881";

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}
fn dec(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}
fn sha(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn clock_at(h: u32) -> FakeClock {
    FakeClock::at(Kolkata.with_ymd_and_hms(2026, 12, 8, h, 0, 0).unwrap())
}
fn row(token: u64, trades: u32, net: &str, r: &str) -> InstrumentRow {
    InstrumentRow {
        token,
        trades,
        net_after_charges: dec(net),
        sum_r: dec(r),
    }
}
fn fold(i: u32, from: NaiveDate, to: NaiveDate) -> FoldRow {
    FoldRow {
        index: i,
        oos_from: from,
        oos_to: to,
        trades: 12,
        net_before_charges: dec("3000.00"),
        net_after_charges: dec("2400.00"),
    }
}

/// A valid walk-forward Pass over members `members` (ascending): all 24 trades sit on the first
/// member, the rest have zero rows; the stored hash is SHA-256 of the canonical member text.
fn universe_input(strategy: &str, members: &[u64]) -> BacktestRunInput {
    let text = members
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let rows = members
        .iter()
        .enumerate()
        .map(|(i, &t)| {
            if i == 0 {
                row(t, 24, "4800.00", "6.6")
            } else {
                row(t, 0, "0", "0")
            }
        })
        .collect();
    BacktestRunInput {
        strategy_id: strategy.into(),
        strategy_version: 3,
        params_text: "k=1.5;n=20".into(),
        params_sha256: sha("k=1.5;n=20"),
        kind: RunKind::WalkForward,
        interval: RunInterval::Day,
        data_from: d(2022, 1, 3),
        data_to: d(2026, 12, 4),
        universe: "nifty50".into(),
        universe_source: UniverseSource::ConfigNamed {
            name: "nifty50".into(),
        },
        universe_members: members.to_vec(),
        universe_sha256: sha(&text),
        universe_basis: UniverseBasis::CurrentMembers,
        instrument_rows: rows,
        cost_basis: CostBasis::Dated,
        instrument_basis: InstrumentBasis::AsOf,
        charges_config_sha256: "b".repeat(64),
        backtest_config_sha256: "c".repeat(64),
        charges: ChargesRange::Range {
            from: d(2026, 1, 5),
            to: d(2026, 11, 20),
        },
        trials: 6,
        folds: vec![
            fold(0, d(2024, 1, 1), d(2024, 6, 28)),
            fold(1, d(2024, 7, 1), d(2024, 12, 31)),
        ],
        pooled: Pooled {
            trades: 24,
            net_before_charges: dec("6000.00"),
            net_after_charges: dec("4800.00"),
            profit_factor: Some(dec("1.45")),
            expectancy_r: Some(dec("0.21")),
            distinct_entry_dates: 20,
            skipped: 7,
            order_cap_skips: 3,
            worst_drawdown: None,
        },
        verdict: Verdict::Pass {
            basis: CostBasis::Dated,
        },
    }
}

fn base() -> BacktestRunInput {
    universe_input("orb", &[101, 205, 309])
}

/// A plain run (NotAssessed, so `latest_assessed` never returns it) with a worst drawdown.
fn plain() -> BacktestRunInput {
    let mut i = base();
    i.kind = RunKind::Plain;
    i.folds = vec![];
    i.verdict = Verdict::NotAssessed;
    i.pooled.worst_drawdown = Some(WorstDrawdown {
        token: 101,
        max_drawdown: dec("900.00"),
        max_drawdown_pct: dec("4.5"),
    });
    i
}

fn record(i: BacktestRunInput, hour: u32) -> BacktestRunRecord {
    make_record(i, &clock_at(hour)).unwrap()
}

struct Db {
    _dir: tempfile::TempDir,
    store: SqliteStore,
    raw: SqlitePool,
}

async fn raw_pool(path: &Path) -> SqlitePool {
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true);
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
    let raw = raw_pool(&path).await;
    Db {
        _dir: dir,
        store,
        raw,
    }
}

async fn count(raw: &SqlitePool, table: &str) -> i64 {
    sqlx::query_scalar(AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(raw)
        .await
        .unwrap()
}

async fn run_text(raw: &SqlitePool, sql: &str) -> Result<(), sqlx::Error> {
    sqlx::query(AssertSqlSafe(sql.to_string()))
        .execute(raw)
        .await
        .map(|_| ())
}

async fn drop_triggers(raw: &SqlitePool, table: &str) {
    let names: Vec<String> = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT name FROM sqlite_master WHERE type='trigger' AND tbl_name='{table}'"
    )))
    .fetch_all(raw)
    .await
    .unwrap();
    for n in names {
        run_text(raw, &format!("DROP TRIGGER {n}")).await.unwrap();
    }
}

type Read = Result<Option<BacktestRunRecord>, RepoError>;

async fn read(db: &Db) -> Read {
    db.store.latest_assessed("orb", 3, &sha("k=1.5;n=20")).await
}

/// Insert one valid Pass run, damage it with `sql` (triggers of `table` dropped first; a refused
/// or misnamed damage panics, so no test is vacuous), read it back.
async fn damaged(table: &str, sql: &str) -> Read {
    let db = db().await;
    db.store.insert_run(&record(base(), 9)).await.unwrap();
    drop_triggers(&db.raw, table).await;
    run_text(&db.raw, sql)
        .await
        .unwrap_or_else(|e| panic!("damage refused or name wrong, test vacuous: {sql}: {e}"));
    read(&db).await
}

async fn assert_corrupt(table: &str, sql: &str) {
    let r = damaged(table, sql).await;
    assert!(matches!(r, Err(RepoError::Corrupt)), "{sql}: got {r:?}");
}

// ---- AC-62: written in one transaction, read back unchanged ---------------------------------

#[tokio::test]
async fn insert_run_writes_universe_and_child_rows_and_reads_them_back() {
    let db = db().await;
    db.store.insert_run(&record(base(), 9)).await.unwrap();
    assert_eq!(count(&db.raw, RUNS).await, 1);
    assert_eq!(count(&db.raw, MEMBERS).await, 3);
    assert_eq!(count(&db.raw, INSTR).await, 3);
    let got = read(&db).await.unwrap().unwrap();
    assert_eq!(
        got.universe_source(),
        &UniverseSource::ConfigNamed {
            name: "nifty50".into()
        }
    );
    assert_eq!(got.universe(), "nifty50");
    assert_eq!(got.universe_members(), &[101, 205, 309]);
    assert_eq!(got.universe_sha256(), H_101_205_309);
    assert_eq!(got.universe_basis(), UniverseBasis::CurrentMembers);
    assert_eq!(got.pooled().distinct_entry_dates, 20);
    let rows = got.instrument_rows();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0], row(101, 24, "4800.00", "6.6"));
    assert_eq!(rows[1], row(205, 0, "0", "0"));
    assert_eq!(rows[2], row(309, 0, "0", "0"));
}

#[tokio::test]
async fn adhoc_failed_run_reads_back_as_adhoc() {
    let db = db().await;
    let mut i = base();
    i.universe = "adhoc".into();
    i.universe_source = UniverseSource::AdHoc;
    i.verdict = Verdict::Fail {
        reasons: vec!["folds 2 below 4".into()],
    };
    db.store.insert_run(&record(i, 9)).await.unwrap();
    let got = read(&db).await.unwrap().unwrap();
    assert_eq!(got.universe_source(), &UniverseSource::AdHoc);
    assert_eq!(got.universe(), "adhoc");
}

#[tokio::test]
async fn universe_child_rows_are_all_or_nothing() {
    let db = db().await;
    let r1 = db.store.insert_run(&record(base(), 9)).await.unwrap();
    let before = [
        count(&db.raw, RUNS).await,
        count(&db.raw, MEMBERS).await,
        count(&db.raw, INSTR).await,
    ];
    // Fail on the 2nd member row, then on the 2nd per-instrument row: nothing may stay.
    for (table, when) in [
        (
            MEMBERS,
            format!("(SELECT count(*) FROM {MEMBERS}) >= {}", before[1] + 1),
        ),
        (
            INSTR,
            format!("(SELECT count(*) FROM {INSTR}) >= {}", before[2] + 1),
        ),
    ] {
        run_text(
            &db.raw,
            &format!(
                "CREATE TRIGGER inject_fail BEFORE INSERT ON {table} WHEN {when} \
                 BEGIN SELECT RAISE(ABORT, 'injected'); END"
            ),
        )
        .await
        .unwrap();
        let r = db.store.insert_run(&record(base(), 10)).await;
        assert!(r.is_err(), "{table}: the injected failure must surface");
        let after = [
            count(&db.raw, RUNS).await,
            count(&db.raw, MEMBERS).await,
            count(&db.raw, INSTR).await,
        ];
        assert_eq!(after, before, "{table}: a failed insert left rows");
        run_text(&db.raw, "DROP TRIGGER inject_fail").await.unwrap();
    }
    let r2 = db.store.insert_run(&record(base(), 10)).await.unwrap();
    assert!(r2 > r1);
}

// ---- AC-62: schema ---------------------------------------------------------------------------

#[tokio::test]
async fn new_child_tables_are_strict_and_append_only() {
    let db = db().await;
    db.store.insert_run(&record(base(), 9)).await.unwrap();
    for t in [MEMBERS, INSTR] {
        let strict: i64 = sqlx::query_scalar("SELECT strict FROM pragma_table_list WHERE name = ?")
            .bind(t)
            .fetch_one(&db.raw)
            .await
            .unwrap();
        assert_eq!(strict, 1, "{t} is not STRICT");
        let dump = format!("SELECT quote(run_id)||quote(token) FROM {t} ORDER BY rowid");
        let before: Vec<String> = sqlx::query_scalar(AssertSqlSafe(dump.clone()))
            .fetch_all(&db.raw)
            .await
            .unwrap();
        for sql in [
            format!("UPDATE {t} SET token = token + 1"),
            format!("DELETE FROM {t}"),
            format!("INSERT OR REPLACE INTO {t} SELECT * FROM {t}"),
        ] {
            let e = run_text(&db.raw, &sql)
                .await
                .expect_err(&sql)
                .to_string()
                .to_lowercase();
            assert!(
                e.contains("append") && e.contains(t),
                "{sql}: refused, but not by this table's append-only trigger: {e}"
            );
        }
        let after: Vec<String> = sqlx::query_scalar(AssertSqlSafe(dump))
            .fetch_all(&db.raw)
            .await
            .unwrap();
        assert_eq!(before, after, "{t} changed");
    }
    assert!(read(&db).await.unwrap().is_some());
}

// ---- AC-62: hash of the members is checked on read -------------------------------------------

#[tokio::test]
async fn stored_universe_hash_matches_members() {
    // Known vector: the stored hash of members 101,205,309 is the literal below.
    assert_eq!(sha("101,205,309"), H_101_205_309);
    assert_ne!(H_101_205_309, H_DESCENDING);
    let db = db().await;
    db.store.insert_run(&record(base(), 9)).await.unwrap();
    let stored: String =
        sqlx::query_scalar(AssertSqlSafe(format!("SELECT universe_sha256 FROM {RUNS}")))
            .fetch_one(&db.raw)
            .await
            .unwrap();
    assert_eq!(stored, H_101_205_309);

    // Another well-formed hash.
    assert_corrupt(
        RUNS,
        &format!("UPDATE {RUNS} SET universe_sha256 = '{}'", "d".repeat(64)),
    )
    .await;
    // Right members, hash of the descending order (canonical text is ascending): half right.
    assert_corrupt(
        RUNS,
        &format!("UPDATE {RUNS} SET universe_sha256 = '{H_DESCENDING}'"),
    )
    .await;
    // Hash left alone, one member changed (still ascending and distinct).
    assert_corrupt(
        MEMBERS,
        &format!("UPDATE {MEMBERS} SET token = 310 WHERE token = 309"),
    )
    .await;
    // A member row removed or added.
    assert_corrupt(MEMBERS, &format!("DELETE FROM {MEMBERS} WHERE token = 205")).await;
    assert_corrupt(
        MEMBERS,
        &format!("INSERT INTO {MEMBERS} (run_id, token) SELECT run_id, 400 FROM {RUNS}"),
    )
    .await;
}

#[tokio::test]
async fn stored_hash_check_is_over_numeric_ascending_order() {
    // 9 < 10 numerically but "10" < "9" as text: the canonical text is numeric ascending.
    let db = db().await;
    let i = universe_input("orb", &[9, 10, 100]);
    assert_eq!(i.universe_sha256, sha("9,10,100"));
    db.store.insert_run(&record(i, 9)).await.unwrap();
    let got = read(&db).await.unwrap().unwrap();
    assert_eq!(got.universe_members(), &[9, 10, 100]);
    assert_eq!(got.universe_sha256(), sha("9,10,100"));
}

// ---- AC-62: a row without a usable universe is never served ----------------------------------

#[tokio::test]
async fn stored_row_without_universe_is_corrupt() {
    for col in [
        "universe_source",
        "universe_sha256",
        "universe_basis",
        "pooled_distinct_entry_dates",
        "pooled_skipped",
        "pooled_order_cap_skips",
    ] {
        assert_corrupt(RUNS, &format!("UPDATE {RUNS} SET {col} = NULL")).await;
    }
    // Unreadable values.
    assert_corrupt(
        RUNS,
        &format!("UPDATE {RUNS} SET universe_basis = 'point_in_time_maybe'"),
    )
    .await;
    assert_corrupt(
        RUNS,
        &format!("UPDATE {RUNS} SET universe_source = 'nowhere'"),
    )
    .await;
    assert_corrupt(RUNS, &format!("UPDATE {RUNS} SET universe_sha256 = 'XYZ'")).await;
    assert_corrupt(
        RUNS,
        &format!("UPDATE {RUNS} SET universe_sha256 = upper(universe_sha256)"),
    )
    .await;
    // No member rows, no per-instrument rows, or a damaged one.
    assert_corrupt(MEMBERS, &format!("DELETE FROM {MEMBERS}")).await;
    assert_corrupt(INSTR, &format!("DELETE FROM {INSTR}")).await;
    assert_corrupt(INSTR, &format!("DELETE FROM {INSTR} WHERE token = 205")).await;
    assert_corrupt(
        INSTR,
        &format!("UPDATE {INSTR} SET net_after_charges = 'abc' WHERE token = 101"),
    )
    .await;
    assert_corrupt(
        INSTR,
        &format!("UPDATE {INSTR} SET trades = -1 WHERE token = 205"),
    )
    .await;
}

fn legacy_run_sql() -> String {
    // A row written by the 0014 schema: none of the universe columns, so they stay NULL.
    format!(
        "INSERT INTO backtest_runs (strategy_id, strategy_version, params_text, params_sha256, \
         kind, interval, data_from, data_to, universe, cost_basis, instrument_basis, \
         charges_config_sha256, backtest_config_sha256, charges_kind, charges_from, charges_to, \
         trials, pooled_trades, pooled_net_before_charges, pooled_net_after_charges, \
         pooled_profit_factor, pooled_expectancy_r, created_at) VALUES ('orb', 3, 'k=1.5;n=20', \
         '{}', 'walk_forward', 'day', '2022-01-03', '2026-12-04', 'nifty50', 'dated', 'as_of', \
         '{}', '{}', 'range', '2026-01-05', '2026-11-20', 6, 24, '6000.00', '4800.00', '1.45', \
         '0.21', '2026-12-08T09:00:00+05:30')",
        sha("k=1.5;n=20"),
        "b".repeat(64),
        "c".repeat(64)
    )
}

async fn insert_legacy(raw: &SqlitePool, run_id: i64) {
    run_text(raw, &legacy_run_sql()).await.unwrap();
    run_text(
        raw,
        &format!(
            "INSERT INTO backtest_folds (run_id, fold_index, oos_from, oos_to, trades, \
             net_before_charges, net_after_charges) VALUES \
             ({run_id}, 0, '2024-01-01', '2024-06-28', 12, '3000.00', '2400.00'), \
             ({run_id}, 1, '2024-07-01', '2024-12-31', 12, '3000.00', '2400.00')"
        ),
    )
    .await
    .unwrap();
    run_text(
        raw,
        &format!(
            "INSERT INTO backtest_verdicts (run_id, verdict, basis, reasons) \
             VALUES ({run_id}, 'pass', 'dated', NULL)"
        ),
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn legacy_0014_era_row_is_corrupt_never_served() {
    let db = db().await;
    insert_legacy(&db.raw, 1).await;
    let r = read(&db).await;
    assert!(matches!(r, Err(RepoError::Corrupt)), "{r:?}");
}

#[tokio::test]
async fn legacy_newest_row_does_not_fall_back_to_an_older_good_row() {
    let db = db().await;
    db.store.insert_run(&record(base(), 9)).await.unwrap();
    insert_legacy(&db.raw, 2).await;
    let r = read(&db).await;
    assert!(matches!(r, Err(RepoError::Corrupt)), "{r:?}");
}

#[tokio::test]
async fn ac12_upgrade_from_0014_leaves_existing_run_rows_unchanged() {
    macro_rules! sql {
        ($file:literal) => {
            include_str!(concat!("../migrations/", $file))
        };
    }
    let files: [&str; 14] = [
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
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    let raw = raw_pool(&path).await;
    let list = files
        .iter()
        .zip(1..)
        .map(|(s, v)| {
            Migration::new(
                v,
                Cow::Borrowed("old"),
                MigrationType::Simple,
                SqlStr::from_static(s),
                false,
            )
        })
        .collect();
    Migrator::with_migrations(list).run(&raw).await.unwrap();
    insert_legacy(&raw, 1).await;
    let dumps = [
        "SELECT quote(run_id)||quote(strategy_id)||quote(params_sha256)||quote(universe)||\
         quote(pooled_trades)||quote(pooled_net_after_charges)||quote(created_at) \
         FROM backtest_runs",
        "SELECT quote(run_id)||quote(fold_index)||quote(net_after_charges) FROM backtest_folds",
        "SELECT quote(run_id)||quote(verdict)||quote(basis) FROM backtest_verdicts",
    ];
    let mut before = Vec::new();
    for q in dumps {
        let rows: Vec<String> = sqlx::query_scalar(AssertSqlSafe(q.to_string()))
            .fetch_all(&raw)
            .await
            .unwrap();
        assert!(!rows.is_empty());
        before.push(rows);
    }
    raw.close().await;

    let store = SqliteStore::open(&path).await.unwrap(); // applies the new migration
    let r = store.latest_assessed("orb", 3, &sha("k=1.5;n=20")).await;
    assert!(
        matches!(r, Err(RepoError::Corrupt)),
        "an old row is still not served: {r:?}"
    );
    drop(store);
    let raw = raw_pool(&path).await;
    let mut after = Vec::new();
    for q in dumps {
        after.push(
            sqlx::query_scalar::<_, String>(AssertSqlSafe(q.to_string()))
                .fetch_all(&raw)
                .await
                .unwrap(),
        );
    }
    assert_eq!(before, after);
    assert_eq!(count(&raw, MEMBERS).await, 0);
    assert_eq!(count(&raw, INSTR).await, 0);
}

// ---- AC-62: every AC-60/61 rule runs on read -------------------------------------------------

#[tokio::test]
async fn stored_row_breaking_universe_rules_is_corrupt() {
    // Distinct entry dates above the pooled trades, and zero while trades > 0 (AC-60).
    assert_corrupt(
        RUNS,
        &format!("UPDATE {RUNS} SET pooled_distinct_entry_dates = 25"),
    )
    .await;
    assert_corrupt(
        RUNS,
        &format!("UPDATE {RUNS} SET pooled_distinct_entry_dates = 0"),
    )
    .await;
    // order_cap_skips above skipped (AC-88).
    assert_corrupt(
        RUNS,
        &format!("UPDATE {RUNS} SET pooled_order_cap_skips = 8"),
    )
    .await;
    // Per-instrument trades and net no longer sum to the pooled figures (AC-61).
    assert_corrupt(
        INSTR,
        &format!("UPDATE {INSTR} SET trades = trades + 1 WHERE token = 101"),
    )
    .await;
    assert_corrupt(
        INSTR,
        &format!("UPDATE {INSTR} SET net_after_charges = '4799.00' WHERE token = 101"),
    )
    .await;
    // A per-instrument row for a stock outside the universe (AC-61).
    assert_corrupt(
        INSTR,
        &format!("UPDATE {INSTR} SET token = 999 WHERE token = 309"),
    )
    .await;
}

#[tokio::test]
async fn stored_adhoc_pass_is_corrupt() {
    let db = db().await;
    let mut i = base();
    i.universe = "adhoc".into();
    i.universe_source = UniverseSource::AdHoc;
    i.verdict = Verdict::Fail {
        reasons: vec!["folds 2 below 4".into()],
    };
    db.store.insert_run(&record(i, 9)).await.unwrap();
    drop_triggers(&db.raw, "backtest_verdicts").await;
    run_text(
        &db.raw,
        "UPDATE backtest_verdicts SET verdict = 'pass', basis = 'dated', reasons = NULL",
    )
    .await
    .unwrap();
    let r = read(&db).await;
    assert!(matches!(r, Err(RepoError::Corrupt)), "{r:?}");
}

// ---- AC-88: skip counts and worst drawdown stored and read back unchanged --------------------

#[tokio::test]
async fn stored_run_keeps_order_cap_skips() {
    let db = db().await;
    db.store.insert_run(&record(base(), 9)).await.unwrap();
    let p = read(&db).await.unwrap().unwrap().pooled().clone();
    assert_eq!(p.skipped, 7);
    assert_eq!(p.order_cap_skips, 3);
    assert!(p.worst_drawdown.is_none(), "a walk-forward run stores none");
    // Boundaries and an unequal pair, each through its own database.
    for (skipped, cap) in [(0_u32, 0_u32), (5, 5), (u32::MAX, u32::MAX - 1)] {
        let db = self::db().await;
        let mut i = base();
        i.pooled.skipped = skipped;
        i.pooled.order_cap_skips = cap;
        db.store.insert_run(&record(i, 9)).await.unwrap();
        let p = read(&db).await.unwrap().unwrap().pooled().clone();
        assert_eq!((p.skipped, p.order_cap_skips), (skipped, cap));
    }
}

#[tokio::test]
async fn stored_plain_run_keeps_worst_drawdown_with_its_token() {
    // A plain run is NotAssessed, so the port never returns it: check the stored columns. Assumed:
    // the token, Rs and % drawdown live in three columns of `backtest_runs` whose names contain
    // "drawdown"; a walk-forward run leaves them all NULL.
    let db = db().await;
    db.store.insert_run(&record(plain(), 9)).await.unwrap();
    let cols: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('backtest_runs')")
            .fetch_all(&db.raw)
            .await
            .unwrap();
    let dd: Vec<String> = cols
        .into_iter()
        .filter(|c| c.contains("drawdown"))
        .collect();
    assert!(dd.len() >= 3, "token, Rs and % columns expected: {dd:?}");
    let expr = dd
        .iter()
        .map(|c| format!("quote({c})"))
        .collect::<Vec<_>>()
        .join("||'|'||");
    let stored: String = sqlx::query_scalar(AssertSqlSafe(format!("SELECT {expr} FROM {RUNS}")))
        .fetch_one(&db.raw)
        .await
        .unwrap();
    for needle in ["101", "900.00", "4.5"] {
        assert!(stored.contains(needle), "{needle} missing from {stored}");
    }
    let db2 = self::db().await;
    db2.store.insert_run(&record(base(), 9)).await.unwrap();
    for c in &dd {
        let non_null: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT count(*) FROM {RUNS} WHERE {c} IS NOT NULL"
        )))
        .fetch_one(&db2.raw)
        .await
        .unwrap();
        assert_eq!(non_null, 0, "{c}");
    }
}

// ---- AC-63: assessed_universes ---------------------------------------------------------------

fn is_arg<T: std::fmt::Debug>(r: &Result<T, RepoError>, name: &str) -> bool {
    matches!(r, Err(RepoError::InvalidArgument(n)) if *n == name)
}

#[tokio::test]
async fn assessed_universes_distinct_and_bounded() {
    let db = db().await;
    let u1 = [101, 205, 309];
    let u2 = [101, 205];
    let mut fail = universe_input("orb", &u2);
    fail.verdict = Verdict::Fail {
        reasons: vec!["folds 2 below 4".into()],
    };
    // A plain, NotAssessed run on a third universe: never listed.
    let mut not_assessed = plain();
    not_assessed.universe_members = vec![7, 8];
    not_assessed.universe_sha256 = sha("7,8");
    not_assessed.instrument_rows = vec![row(7, 24, "4800.00", "6.6"), row(8, 0, "0", "0")];
    not_assessed.pooled.worst_drawdown.as_mut().unwrap().token = 7;
    let mut v4 = universe_input("orb", &[3, 4]);
    v4.strategy_version = 4;
    // Run ids 1..=7: Pass U1, Fail U2, Pass U1 (repeat), NotAssessed U3, Pass U2 (repeat),
    // another strategy, another version.
    for (i, h) in [
        (universe_input("orb", &u1), 9),
        (fail, 10),
        (universe_input("orb", &u1), 11),
        (not_assessed, 12),
        (universe_input("orb", &u2), 13),
        (universe_input("other", &[1, 2]), 14),
        (v4, 15),
    ] {
        db.store.insert_run(&record(i, h)).await.unwrap();
    }
    let got = db.store.assessed_universes("orb", 3).await.unwrap();
    // Distinct, ordered by first run id, Pass or Fail only, this strategy and version only.
    assert_eq!(got, vec![sha("101,205,309"), sha("101,205")]);
    assert_eq!(
        db.store.assessed_universes("orb", 4).await.unwrap(),
        vec![sha("3,4")]
    );
    assert!(
        db.store
            .assessed_universes("orb", 9)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        db.store
            .assessed_universes("nobody", 3)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn assessed_universes_legacy_null_hash_row_is_corrupt() {
    // A 0014-era Pass row and Fail row have no universe hash (NULL, or empty): never listed as
    // "no universe", never skipped; the whole answer is Corrupt.
    let mut fail = universe_input("orb", &[101, 205]);
    fail.verdict = Verdict::Fail {
        reasons: vec!["folds 2 below 4".into()],
    };
    for input in [universe_input("orb", &[101, 205]), fail] {
        for empty in ["NULL", "''"] {
            let db = db().await;
            db.store
                .insert_run(&record(input.clone(), 9))
                .await
                .unwrap();
            assert_eq!(
                db.store.assessed_universes("orb", 3).await.unwrap().len(),
                1
            );
            drop_triggers(&db.raw, RUNS).await;
            run_text(
                &db.raw,
                &format!("UPDATE {RUNS} SET universe_sha256 = {empty}"),
            )
            .await
            .unwrap();
            let r = db.store.assessed_universes("orb", 3).await;
            assert!(matches!(r, Err(RepoError::Corrupt)), "{empty}: got {r:?}");
        }
    }
}

#[tokio::test]
async fn assessed_universes_over_the_cap_is_a_typed_error_never_truncated() {
    let db = db().await;
    let cap = u64::try_from(MAX_UNIVERSES_LISTED).unwrap();
    for n in 1..=cap {
        db.store
            .insert_run(&record(universe_input("orb", &[n, 100_000 + n]), 9))
            .await
            .unwrap();
    }
    // Exactly the cap: all of them, in first-run order.
    let got = db.store.assessed_universes("orb", 3).await.unwrap();
    assert_eq!(got.len(), MAX_UNIVERSES_LISTED);
    assert_eq!(got[0], sha("1,100001"));
    // A repeat of an existing universe does not count against the cap.
    db.store
        .insert_run(&record(universe_input("orb", &[1, 100_001]), 10))
        .await
        .unwrap();
    assert_eq!(
        db.store.assessed_universes("orb", 3).await.unwrap().len(),
        MAX_UNIVERSES_LISTED
    );
    // One more distinct universe: a typed error, never a list cut at the cap.
    db.store
        .insert_run(&record(
            universe_input("orb", &[cap + 1, 100_000 + cap + 1]),
            11,
        ))
        .await
        .unwrap();
    let r = db.store.assessed_universes("orb", 3).await;
    assert!(
        matches!(r, Err(RepoError::TooLarge)),
        "over the cap must be TooLarge, got {r:?}"
    );
    // Another strategy is unaffected.
    assert!(
        db.store
            .assessed_universes("calm", 3)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn assessed_universes_refuses_bad_strategy_id_before_any_query() {
    let db = db().await;
    for bad in [
        String::new(),
        "x".repeat(257),
        "a\nb".into(),
        "a\u{7}b".into(),
        "a\u{0}b".into(),
        "a\u{202e}b".into(),
    ] {
        let r = db.store.assessed_universes(&bad, 3).await;
        assert!(is_arg(&r, "strategy_id"), "{bad:?}: {r:?}");
    }
    // Before any query: with the table gone the refusal is still InvalidArgument.
    run_text(&db.raw, &format!("ALTER TABLE {RUNS} RENAME TO gone"))
        .await
        .unwrap();
    let r = db.store.assessed_universes("", 3).await;
    assert!(is_arg(&r, "strategy_id"), "{r:?}");
}

#[tokio::test]
async fn assessed_universes_binds_every_value() {
    let db = db().await;
    db.store.insert_run(&record(base(), 9)).await.unwrap();
    for id in [
        "x' OR '1'='1",
        "orb' --",
        "orb'; DROP TABLE backtest_runs; --",
    ] {
        let r = db.store.assessed_universes(id, 3).await;
        assert!(matches!(r, Ok(ref v) if v.is_empty()), "{id}: {r:?}");
    }
    assert_eq!(count(&db.raw, RUNS).await, 1);
}

/// 16b2 (AC-91): a walk-forward record is built only by `new_walk_forward`, a plain one by `new`.
/// Fixtures keep calling this one name; the constructor follows the input's kind.
fn make_record(
    i: bazaar_core::backtest_run::BacktestRunInput,
    clock: &dyn bazaar_core::clock::Clock,
) -> Result<bazaar_core::backtest_run::BacktestRunRecord, bazaar_core::backtest_run::RunRecordError>
{
    if i.kind == bazaar_core::backtest_run::RunKind::WalkForward {
        bazaar_core::backtest_run::BacktestRunRecord::new_walk_forward(i, clock)
    } else {
        bazaar_core::backtest_run::BacktestRunRecord::new(i, clock)
    }
}
