//! F9E slice 14b acceptance (BZ-104 store): AC-10, AC-11, AC-12, AC-13, AC-40, AC-41, AC-42.
//! Written before the code. Names assumed (see the shared test list): tables `backtest_runs`,
//! `backtest_folds`, `backtest_verdicts`; columns `run_id`, `params_text`, `params_sha256`,
//! `cost_basis`, `kind`, `universe`, `strategy_id`, `pooled_trades`, `pooled_net_after_charges`
//! (runs), `fold_index`, `oos_from`, `oos_to`, `net_after_charges` (folds);
//! `RepoError::InvalidArgument(&'static str)`. Adjust the consts/SQL in ONE place if a name moves.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::borrow::Cow;
use std::path::Path;
use std::str::FromStr;

use bazaar_core::backtest_run::{
    BacktestRunInput, BacktestRunRecord, BacktestRunRepo, ChargesRange, CostBasis, FoldRow,
    InstrumentBasis, Pooled, RunInterval, RunKind, Verdict,
};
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
const FOLDS: &str = "backtest_folds";
const VERDICTS: &str = "backtest_verdicts";
const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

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

fn fold(i: u32, from: NaiveDate, to: NaiveDate) -> FoldRow {
    FoldRow {
        index: i,
        oos_from: from,
        oos_to: to,
        trades: 12,
        net_before_charges: dec("1500.50"),
        net_after_charges: dec("1210.25"),
    }
}

/// A valid walk-forward Pass input whose hash really is SHA-256 of its text.
fn input(strategy: &str, text: &str) -> BacktestRunInput {
    BacktestRunInput {
        strategy_id: strategy.into(),
        strategy_version: 3,
        params_text: text.into(),
        params_sha256: sha(text),
        kind: RunKind::WalkForward,
        interval: RunInterval::Day,
        data_from: d(2022, 1, 3),
        data_to: d(2026, 12, 4),
        universe: "nifty50".into(),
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
        },
        verdict: Verdict::Pass {
            basis: CostBasis::Dated,
        },
    }
}

fn fail_input(strategy: &str, text: &str) -> BacktestRunInput {
    let mut i = input(strategy, text);
    i.verdict = Verdict::Fail {
        reasons: vec!["folds 3 below 4".into(), "profit factor 1.1 below 1.3".into()],
    };
    i
}

fn plain_input(strategy: &str, text: &str) -> BacktestRunInput {
    let mut i = input(strategy, text);
    i.kind = RunKind::Plain;
    i.folds = vec![];
    i.verdict = Verdict::NotAssessed;
    i
}

fn record(i: BacktestRunInput, hour: u32) -> BacktestRunRecord {
    BacktestRunRecord::new(i, &clock_at(hour)).unwrap()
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

async fn counts(raw: &SqlitePool) -> [i64; 3] {
    [
        count(raw, RUNS).await,
        count(raw, FOLDS).await,
        count(raw, VERDICTS).await,
    ]
}

async fn run_text(raw: &SqlitePool, sql: &str) -> Result<(), sqlx::Error> {
    sqlx::query(AssertSqlSafe(sql.to_string()))
        .execute(raw)
        .await
        .map(|_| ())
}

/// Drop every append-only trigger on `table` first (code-reviewer: a test must not be passing
/// only because the trigger refused its damage).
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

/// Insert one valid run, damage the stored row with `sql` (triggers dropped first), read it back.
/// `None` when the file itself refused the damage (NOT NULL / type constraint): the guard held.
async fn damaged_read(table: &str, sql: &str) -> Option<Read> {
    let db = db().await;
    db.store
        .insert_run(&record(input("orb", "k=1.5,n=20"), 9))
        .await
        .unwrap();
    drop_triggers(&db.raw, table).await;
    if run_text(&db.raw, sql).await.is_err() {
        return None;
    }
    Some(db.store.latest_assessed("orb", 3, &sha("k=1.5,n=20")).await)
}

async fn assert_corrupt(table: &str, sql: &str) {
    if let Some(r) = damaged_read(table, sql).await {
        assert!(matches!(r, Err(RepoError::Corrupt)), "{sql}: got {r:?}");
    }
}

// ---- AC-11 ------------------------------------------------------------------------------

#[tokio::test]
async fn insert_run_writes_run_folds_and_verdict() {
    let db = db().await;
    let id = db
        .store
        .insert_run(&record(input("orb", "k=1.5"), 9))
        .await
        .unwrap();
    assert!(id.get() > 0);
    assert_eq!(counts(&db.raw).await, [1, 2, 1]);
}

#[tokio::test]
async fn insert_run_is_all_or_nothing() {
    let db = db().await;
    // Run 1 (Pass) is committed; run 2 (Fail) is injected to fail, once after the first fold row,
    // once at the verdict row (the last write). Neither may leave a row or hide run 1.
    let r1 = db
        .store
        .insert_run(&record(input("orb", "k=1.5"), 9))
        .await
        .unwrap();
    let before = counts(&db.raw).await;
    for (table, when) in [
        (FOLDS, format!("(SELECT count(*) FROM {FOLDS}) >= {}", before[1] + 1)),
        (VERDICTS, "1".to_string()),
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
        let r = db
            .store
            .insert_run(&record(fail_input("orb", "k=1.5"), 10))
            .await;
        assert!(r.is_err(), "{table}: the injected failure must surface");
        assert_eq!(counts(&db.raw).await, before, "{table}: a failed insert left rows");
        run_text(&db.raw, "DROP TRIGGER inject_fail").await.unwrap();
        let got = db
            .store
            .latest_assessed("orb", 3, &sha("k=1.5"))
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(got.verdict(), Verdict::Pass { .. }), "old Pass must still be current");
    }
    // Usable afterwards, and ids keep rising.
    let r2 = db
        .store
        .insert_run(&record(fail_input("orb", "k=1.5"), 10))
        .await
        .unwrap();
    assert!(r2 > r1);
}

// ---- AC-12 ------------------------------------------------------------------------------

#[tokio::test]
async fn ac12_tables_are_strict() {
    let db = db().await;
    for t in [RUNS, FOLDS, VERDICTS] {
        let strict: i64 = sqlx::query_scalar("SELECT strict FROM pragma_table_list WHERE name = ?")
            .bind(t)
            .fetch_one(&db.raw)
            .await
            .unwrap();
        assert_eq!(strict, 1, "{t} is not STRICT");
    }
}

#[tokio::test]
async fn ac12_decimal_columns_are_text_not_real() {
    let db = db().await;
    for (t, c) in [
        (RUNS, "pooled_net_after_charges"),
        (FOLDS, "net_after_charges"),
    ] {
        let ty: String = sqlx::query_scalar(
            "SELECT type FROM pragma_table_info(?) WHERE name = ?",
        )
        .bind(t)
        .bind(c)
        .fetch_one(&db.raw)
        .await
        .unwrap();
        assert_eq!(ty.to_uppercase(), "TEXT", "{t}.{c}");
    }
}

#[tokio::test]
async fn append_only_refuses_update_delete_replace() {
    let db = db().await;
    db.store
        .insert_run(&record(input("orb", "k=1.5"), 9))
        .await
        .unwrap();
    db.store
        .insert_run(&record(fail_input("orb", "k=1.5"), 10))
        .await
        .unwrap();
    let newest = db.store.latest_assessed("orb", 3, &sha("k=1.5")).await.unwrap().unwrap();
    for (t, c) in [(RUNS, "universe"), (FOLDS, "oos_from"), (VERDICTS, "run_id")] {
        let dump = format!("SELECT quote({c}) FROM {t} ORDER BY rowid");
        let before: Vec<String> = sqlx::query_scalar(AssertSqlSafe(dump.clone()))
            .fetch_all(&db.raw)
            .await
            .unwrap();
        // REPLACE of a row by a copy of itself removes the old row without a DELETE trigger,
        // so only a BEFORE INSERT trigger can stop it.
        for sql in [
            format!("UPDATE {t} SET {c} = {c}"),
            format!("DELETE FROM {t}"),
            format!("INSERT OR REPLACE INTO {t} SELECT * FROM {t}"),
        ] {
            let e = run_text(&db.raw, &sql).await.expect_err(&sql).to_string().to_lowercase();
            assert!(
                e.contains("append") || e.contains("refus") || e.contains("immutable"),
                "{sql}: refused, but not by an append-only trigger: {e}"
            );
        }
        let after: Vec<String> = sqlx::query_scalar(AssertSqlSafe(dump)).fetch_all(&db.raw).await.unwrap();
        assert_eq!(before, after, "{t} changed");
    }
    // The newest assessed record is unchanged.
    let again = db.store.latest_assessed("orb", 3, &sha("k=1.5")).await.unwrap().unwrap();
    assert_eq!(again.verdict(), newest.verdict());
}

#[tokio::test]
async fn second_verdict_row_for_a_run_is_refused() {
    let db = db().await;
    db.store
        .insert_run(&record(fail_input("orb", "k=1.5"), 10))
        .await
        .unwrap();
    // A second verdict for the same run, copied from the first (a Pass by hand edit would be the same).
    let e = run_text(&db.raw, &format!("INSERT INTO {VERDICTS} SELECT * FROM {VERDICTS}"))
        .await
        .expect_err("a second verdict row must be refused");
    let _ = e;
    assert_eq!(count(&db.raw, VERDICTS).await, 1);
    let got = db.store.latest_assessed("orb", 3, &sha("k=1.5")).await.unwrap().unwrap();
    assert!(matches!(got.verdict(), Verdict::Fail { .. }));
}

macro_rules! sql {
    ($file:literal) => {
        include_str!(concat!("../migrations/", $file))
    };
}
const OLD: [&str; 12] = [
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
];

#[tokio::test]
async fn ac12_upgrade_from_previous_latest_leaves_existing_rows_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    let raw = raw_pool(&path).await;
    let list = OLD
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
    for (i, (kind, amt)) in [("opening", "100000"), ("charge", "-12.340")]
        .iter()
        .enumerate()
    {
        sqlx::query(
            "INSERT INTO paper_ledger (epoch, kind, amount, ref_id, ts_ist) VALUES (1, ?, ?, ?, ?)",
        )
        .bind(kind)
        .bind(amt)
        .bind(if i == 0 { None } else { Some("7") })
        .bind("2026-03-02T09:00:00+05:30")
        .execute(&raw)
        .await
        .unwrap();
    }
    let dump = "SELECT typeof(id)||hex(id)||'|'||hex(epoch)||'|'||hex(kind)||'|'||hex(amount)||'|'||\
                typeof(ref_id)||hex(ref_id)||'|'||hex(ts_ist) FROM paper_ledger ORDER BY id";
    let before: Vec<String> = sqlx::query_scalar(dump).fetch_all(&raw).await.unwrap();
    raw.close().await;

    let store = SqliteStore::open(&path).await.unwrap(); // applies the new migration
    drop(store);
    let raw = raw_pool(&path).await;
    let after: Vec<String> = sqlx::query_scalar(dump).fetch_all(&raw).await.unwrap();
    assert_eq!(before, after);
    assert_eq!(count(&raw, RUNS).await, 0, "the new table starts empty");
}

// ---- AC-10 / AC-13 ----------------------------------------------------------------------

#[tokio::test]
async fn latest_assessed_orders_by_run_id_not_time() {
    let db = db().await;
    // Run 1 Pass created 15:00, run 2 Fail created 09:00 (clock stepped back): run 2 wins.
    let mut first = input("orb", "k=1.5");
    first.trials = 11;
    let mut second = fail_input("orb", "k=1.5");
    second.trials = 22;
    let id1 = db.store.insert_run(&record(first, 15)).await.unwrap();
    let id2 = db.store.insert_run(&record(second, 9)).await.unwrap();
    assert!(id2 > id1);
    let got = db.store.latest_assessed("orb", 3, &sha("k=1.5")).await.unwrap().unwrap();
    assert_eq!(got.trials(), 22, "highest run id wins, not the latest created_at");
    // A later NotAssessed run is skipped: still run 2.
    db.store
        .insert_run(&record(plain_input("orb", "k=1.5"), 8))
        .await
        .unwrap();
    let got = db.store.latest_assessed("orb", 3, &sha("k=1.5")).await.unwrap().unwrap();
    assert_eq!(got.trials(), 22);
}

#[tokio::test]
async fn latest_assessed_newer_fail_hides_older_pass() {
    let db = db().await;
    assert!(db.store.latest_assessed("orb", 3, &sha("k=1.5")).await.unwrap().is_none());
    db.store.insert_run(&record(plain_input("orb", "k=1.5"), 8)).await.unwrap();
    assert!(
        db.store.latest_assessed("orb", 3, &sha("k=1.5")).await.unwrap().is_none(),
        "only NotAssessed rows = no evidence"
    );
    db.store.insert_run(&record(input("orb", "k=1.5"), 9)).await.unwrap();
    db.store.insert_run(&record(fail_input("orb", "k=1.5"), 10)).await.unwrap();
    let got = db.store.latest_assessed("orb", 3, &sha("k=1.5")).await.unwrap().unwrap();
    assert_eq!(
        got.verdict(),
        &Verdict::Fail {
            reasons: vec!["folds 3 below 4".into(), "profit factor 1.1 below 1.3".into()]
        },
        "a newer Fail must never be hidden by an older Pass"
    );
    // Another version or hash is never returned.
    assert!(db.store.latest_assessed("orb", 4, &sha("k=1.5")).await.unwrap().is_none());
    assert!(db.store.latest_assessed("orb", 3, &sha("k=2")).await.unwrap().is_none());
    assert!(db.store.latest_assessed("other", 3, &sha("k=1.5")).await.unwrap().is_none());
}

#[tokio::test]
async fn latest_assessed_decimals_round_trip_exactly() {
    let db = db().await;
    let mut i = input("orb", "k=1.5");
    i.folds[0].net_before_charges = dec("0.1");
    i.folds[0].net_after_charges = dec("0.2");
    i.folds[1].net_before_charges = dec("1.10");
    i.folds[1].net_after_charges = dec("12345678.9012");
    i.pooled.net_before_charges = dec("0.3");
    i.pooled.net_after_charges = dec("4800.10");
    i.pooled.profit_factor = Some(dec("1.2999999999999999999"));
    i.pooled.expectancy_r = Some(dec("0"));
    db.store.insert_run(&record(i.clone(), 9)).await.unwrap();
    let got = db.store.latest_assessed("orb", 3, &sha("k=1.5")).await.unwrap().unwrap();
    for (a, b) in got.folds().iter().zip(&i.folds) {
        assert_eq!(a.net_before_charges, b.net_before_charges);
        assert_eq!(a.net_before_charges.to_string(), b.net_before_charges.to_string());
        assert_eq!(a.net_after_charges.to_string(), b.net_after_charges.to_string());
        assert_eq!((a.index, a.oos_from, a.oos_to, a.trades), (b.index, b.oos_from, b.oos_to, b.trades));
    }
    let (p, q) = (got.pooled(), &i.pooled);
    assert_eq!(p.net_before_charges.to_string(), q.net_before_charges.to_string());
    assert_eq!(p.net_after_charges.to_string(), q.net_after_charges.to_string());
    assert_eq!(p.profit_factor.map(|x| x.to_string()), q.profit_factor.map(|x| x.to_string()));
    assert_eq!(p.expectancy_r.map(|x| x.to_string()), Some("0".to_string()));
    // None reads back None (never swapped or defaulted).
    let mut n = input("orb2", "k=2");
    n.pooled.profit_factor = None;
    n.pooled.expectancy_r = Some(dec("0.5"));
    db.store.insert_run(&record(n, 9)).await.unwrap();
    let got = db.store.latest_assessed("orb2", 3, &sha("k=2")).await.unwrap().unwrap();
    assert_eq!(got.pooled().profit_factor, None);
    assert_eq!(got.pooled().expectancy_r, Some(dec("0.5")));
}

#[tokio::test]
async fn approximate_basis_never_upgrades_on_read() {
    let db = db().await;
    let mut a = input("orb", "k=1.5");
    a.cost_basis = CostBasis::Approximate;
    a.instrument_basis = InstrumentBasis::Approximate;
    a.charges = ChargesRange::NoneLevied;
    a.pooled.trades = 0;
    a.folds = vec![fold(0, d(2024, 1, 1), d(2024, 6, 28))];
    a.folds[0].trades = 0;
    a.verdict = Verdict::Pass { basis: CostBasis::Approximate };
    db.store.insert_run(&record(a, 9)).await.unwrap();
    db.store.insert_run(&record(input("dated", "k=2"), 9)).await.unwrap();
    let a = db.store.latest_assessed("orb", 3, &sha("k=1.5")).await.unwrap().unwrap();
    assert_eq!(a.cost_basis(), CostBasis::Approximate);
    assert_eq!(a.instrument_basis(), InstrumentBasis::Approximate);
    assert_eq!(a.verdict(), &Verdict::Pass { basis: CostBasis::Approximate });
    assert_eq!(a.charges(), ChargesRange::NoneLevied);
    let b = db.store.latest_assessed("dated", 3, &sha("k=2")).await.unwrap().unwrap();
    assert_eq!(b.cost_basis(), CostBasis::Dated);
    assert_eq!(b.instrument_basis(), InstrumentBasis::AsOf);
    assert_eq!(b.verdict(), &Verdict::Pass { basis: CostBasis::Dated });
    assert_eq!(
        b.charges(),
        ChargesRange::Range { from: d(2026, 1, 5), to: d(2026, 11, 20) }
    );
    // Every other field, field for field.
    let i = input("dated", "k=2");
    assert_eq!(b.strategy_id(), "dated");
    assert_eq!(b.strategy_version(), i.strategy_version);
    assert_eq!(b.params_text(), "k=2");
    assert_eq!(b.params_sha256(), sha("k=2"));
    assert_eq!((b.kind(), b.interval()), (i.kind, i.interval));
    assert_eq!((b.data_from(), b.data_to()), (i.data_from, i.data_to));
    assert_eq!(b.universe(), i.universe);
    assert_eq!(b.charges_config_sha256(), i.charges_config_sha256);
    assert_eq!(b.backtest_config_sha256(), i.backtest_config_sha256);
    assert_eq!(b.trials(), i.trials);
    assert_eq!(b.created_at(), Kolkata.with_ymd_and_hms(2026, 12, 8, 9, 0, 0).unwrap());
    assert_eq!(b.folds().len(), 2);
}

#[tokio::test]
async fn ac13_bad_pooled_decimal_is_corrupt() {
    for bad in ["not-a-number", "1e3", "abc"] {
        assert_corrupt(RUNS, &format!("UPDATE {RUNS} SET pooled_net_after_charges = '{bad}'")).await;
    }
}

#[tokio::test]
async fn ac13_bad_fold_decimal_is_corrupt() {
    assert_corrupt(FOLDS, &format!("UPDATE {FOLDS} SET net_after_charges = '1,5'")).await;
}

#[tokio::test]
async fn ac13_unknown_enum_text_is_corrupt() {
    assert_corrupt(RUNS, &format!("UPDATE {RUNS} SET kind = 'bogus'")).await;
    assert_corrupt(RUNS, &format!("UPDATE {RUNS} SET cost_basis = upper(cost_basis)")).await;
    assert_corrupt(RUNS, &format!("UPDATE {RUNS} SET cost_basis = cost_basis || ' '")).await;
}

#[tokio::test]
async fn ac13_null_cost_basis_is_corrupt() {
    // If the schema forbids NULL the damage cannot be made at all (helper returns early): also fine.
    assert_corrupt(RUNS, &format!("UPDATE {RUNS} SET cost_basis = NULL")).await;
}

#[tokio::test]
async fn corrupt_newest_row_returns_corrupt_with_no_fallback() {
    let db = db().await;
    db.store.insert_run(&record(input("orb", "k=1.5"), 9)).await.unwrap(); // good older Pass
    let id2 = db.store.insert_run(&record(fail_input("orb", "k=1.5"), 10)).await.unwrap();
    drop_triggers(&db.raw, RUNS).await;
    if run_text(&db.raw, &format!("UPDATE {RUNS} SET kind = 'bogus' WHERE rowid = {}", id2.get()))
        .await
        .is_ok()
    {
        let r = db.store.latest_assessed("orb", 3, &sha("k=1.5")).await;
        assert!(matches!(r, Err(RepoError::Corrupt)), "no fall-back to the older Pass: {r:?}");
    }
}

#[tokio::test]
async fn run_row_without_verdict_row_is_corrupt() {
    let db = db().await;
    db.store.insert_run(&record(input("orb", "k=1.5"), 9)).await.unwrap();
    db.store.insert_run(&record(fail_input("orb", "k=1.5"), 10)).await.unwrap();
    drop_triggers(&db.raw, VERDICTS).await;
    // Remove the newest run's verdict row.
    run_text(&db.raw, &format!("DELETE FROM {VERDICTS} WHERE run_id = (SELECT max(run_id) FROM {VERDICTS})"))
        .await
        .unwrap();
    let r = db.store.latest_assessed("orb", 3, &sha("k=1.5")).await;
    assert!(matches!(r, Err(RepoError::Corrupt)), "{r:?}");
}

#[tokio::test]
async fn extra_fold_row_is_never_served() {
    let db = db().await;
    db.store.insert_run(&record(input("orb", "k=1.5"), 9)).await.unwrap();
    drop_triggers(&db.raw, FOLDS).await;
    // A third fold copied from fold 1 with a later window: the fold sum no longer equals pooled.
    let sql = format!(
        "CREATE TEMP TABLE x AS SELECT * FROM {FOLDS} WHERE fold_index = 1; \
         UPDATE x SET fold_index = 2, oos_from = '2025-01-01', oos_to = '2025-02-01'; \
         INSERT INTO {FOLDS} SELECT * FROM x;"
    );
    sqlx::raw_sql(AssertSqlSafe(sql)).execute(&db.raw).await.unwrap();
    let r = db.store.latest_assessed("orb", 3, &sha("k=1.5")).await;
    assert!(matches!(r, Err(RepoError::Corrupt)), "{r:?}");
}

// ---- AC-40 ------------------------------------------------------------------------------

fn is_arg(r: &Read, name: &str) -> bool {
    matches!(r, Err(RepoError::InvalidArgument(n)) if *n == name)
}

#[tokio::test]
async fn latest_assessed_refuses_bad_hash() {
    let db = db().await;
    db.store.insert_run(&record(input("orb", "k=1.5"), 9)).await.unwrap();
    for bad in [
        String::new(),
        "A".repeat(64),
        "a".repeat(63),
        "a".repeat(65),
        format!("{}g", "a".repeat(63)),
        format!("{}'", "a".repeat(63)),
    ] {
        let r = db.store.latest_assessed("orb", 3, &bad).await;
        assert!(is_arg(&r, "params_hash"), "{bad:?}: {r:?}");
    }
    // Before any query: even with the table gone, the refusal is still InvalidArgument.
    run_text(&db.raw, &format!("ALTER TABLE {RUNS} RENAME TO gone")).await.ok();
    let r = db.store.latest_assessed("orb", 3, &"A".repeat(64)).await;
    assert!(is_arg(&r, "params_hash"), "{r:?}");
}

#[tokio::test]
async fn latest_assessed_refuses_bad_strategy_id() {
    let db = db().await;
    let good = "a".repeat(64);
    for bad in [
        String::new(),
        "x".repeat(257),
        "a\nb".into(),
        "a\u{7}b".into(),
        "a\u{0}b".into(),
    ] {
        let r = db.store.latest_assessed(&bad, 3, &good).await;
        assert!(is_arg(&r, "strategy_id"), "{bad:?}: {r:?}");
    }
    run_text(&db.raw, &format!("ALTER TABLE {RUNS} RENAME TO gone")).await.ok();
    let r = db.store.latest_assessed("", 3, &good).await;
    assert!(is_arg(&r, "strategy_id"), "{r:?}");
}

#[tokio::test]
async fn latest_assessed_binds_every_value() {
    let db = db().await;
    db.store.insert_run(&record(input("orb", "k=1.5"), 9)).await.unwrap();
    for id in ["x' OR '1'='1", "orb' --", "orb'; DROP TABLE backtest_runs; --"] {
        let r = db.store.latest_assessed(id, 3, &sha("k=1.5")).await;
        assert!(matches!(r, Ok(None)), "{id}: {r:?}");
    }
    assert_eq!(count(&db.raw, RUNS).await, 1);
}

// ---- AC-41 ------------------------------------------------------------------------------

#[tokio::test]
async fn insert_run_refuses_hash_not_matching_params_text() {
    let db = db().await;
    let mut i = input("orb", "k=1.5");
    i.params_sha256 = "a".repeat(64); // well-formed, but not the hash of the text
    let r = db.store.insert_run(&record(i, 9)).await;
    assert!(matches!(r, Err(RepoError::InvalidArgument("params_sha256"))), "{r:?}");
    assert_eq!(counts(&db.raw).await, [0, 0, 0]);
}

#[tokio::test]
async fn stored_params_hash_is_sha256_of_params_text() {
    assert_eq!(sha("abc"), ABC, "the test's own helper must match the known vector");
    let db = db().await;
    let mut i = input("orb", "abc");
    i.params_sha256 = ABC.into();
    db.store.insert_run(&record(i, 9)).await.unwrap();
    let stored: String =
        sqlx::query_scalar(AssertSqlSafe(format!("SELECT params_sha256 FROM {RUNS}")))
            .fetch_one(&db.raw)
            .await
            .unwrap();
    assert_eq!(stored, ABC);
}

#[tokio::test]
async fn stored_hash_mismatch_reads_corrupt() {
    // Text changed under an unchanged hash: the lookup hash still equals the stored one.
    assert_corrupt(RUNS, &format!("UPDATE {RUNS} SET params_text = 'k=9'")).await;
    // Hash changed to another well-formed value, text unchanged.
    assert_corrupt(RUNS, &format!("UPDATE {RUNS} SET params_sha256 = '{}'", "d".repeat(64))).await;
}

// ---- AC-42 ------------------------------------------------------------------------------

#[tokio::test]
async fn stored_row_breaking_record_rule_is_corrupt() {
    // Pooled trades no longer the fold sum.
    assert_corrupt(RUNS, &format!("UPDATE {RUNS} SET pooled_trades = pooled_trades + 1")).await;
    // Overlapping fold windows (fold 1 starts inside fold 0).
    assert_corrupt(
        FOLDS,
        &format!("UPDATE {FOLDS} SET oos_from = '2024-01-02' WHERE oos_from > '2024-06-30'"),
    )
    .await;
    // Control character in stored text.
    assert_corrupt(RUNS, &format!("UPDATE {RUNS} SET universe = 'a' || char(10) || 'b'")).await;
    // Pass with zero or negative net after charges.
    for net in ["0", "-5.00"] {
        assert_corrupt(RUNS, &format!("UPDATE {RUNS} SET pooled_net_after_charges = '{net}'")).await;
    }
}

#[tokio::test]
async fn stored_row_breaking_record_rule_pass_basis_is_corrupt() {
    // Take the other basis' stored text from a real Approximate run, so no enum spelling is assumed.
    let db = db().await;
    let mut other = input("other", "k=2");
    other.cost_basis = CostBasis::Approximate;
    other.verdict = Verdict::Pass { basis: CostBasis::Approximate };
    db.store.insert_run(&record(other, 9)).await.unwrap();
    db.store.insert_run(&record(input("orb", "k=1.5"), 9)).await.unwrap();
    let approx: String = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT cost_basis FROM {RUNS} WHERE strategy_id = 'other'"
    )))
    .fetch_one(&db.raw)
    .await
    .unwrap();
    drop_triggers(&db.raw, RUNS).await;
    run_text(
        &db.raw,
        &format!("UPDATE {RUNS} SET cost_basis = '{approx}' WHERE strategy_id = 'orb'"),
    )
    .await
    .unwrap();
    let r = db.store.latest_assessed("orb", 3, &sha("k=1.5")).await;
    assert!(matches!(r, Err(RepoError::Corrupt)), "{r:?}");
}

#[test]
fn backtest_runs_has_no_mutating_sql_and_private_writers() {
    let src = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/backtest_runs.rs")).unwrap();
    let prod = src.split("#[cfg(test)]").next().unwrap().to_uppercase();
    for bad in ["UPDATE ", "DELETE ", "REPLACE "] {
        assert!(!prod.contains(bad), "production SQL mentions {bad}");
    }
    for line in src.lines().filter(|l| l.contains("fn ") && (l.contains("fold") || l.contains("verdict"))) {
        if line.contains("insert") || line.contains("write") {
            assert!(!line.contains("pub"), "writer must stay private: {line}");
            assert!(line.contains("Transaction") || line.contains("tx"), "writer must take the open transaction: {line}");
        }
    }
    assert!(src.contains("sha2"), "the hash check must use the workspace sha2");
}
