//! AC-96 through the CLI: replace, refusals and the "index rows skipped" report. Temp dirs only.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use bazaar_cli::commands::{CommandError, DB_FILE, import_instruments};
use bazaar_core::instrument::RejectReason;
use bazaar_core::testutil::{FakeClock, fixture_path};
use bazaar_data::instruments::ParseLimits;
use chrono::TimeZone;
use chrono_tz::Asia::Kolkata;
use sqlx::Row;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};

const HEADER: &str = "instrument_token,exchange_token,tradingsymbol,name,expiry,strike,\
tick_size,lot_size,instrument_type,segment,exchange\n";
const GOOD: [&str; 3] = [
    "1,1,AAA,AAA,,0,0.05,1,EQ,NSE,NSE\n",
    "2,2,BBB,BBB,,0,0.05,1,EQ,NSE,NSE\n",
    "3,3,CCC,CCC,,0,0.05,1,EQ,NSE,NSE\n",
];
const INDICES: [&str; 2] = [
    "8,8,NIFTY 50,NIFTY 50,,0,0,0,EQ,INDICES,NSE\n",
    "9,9,NIFTY BANK,NIFTY BANK,,0,0,0,EQ,INDICES,NSE\n",
];

fn clock(d: u32) -> FakeClock {
    FakeClock::at(Kolkata.with_ymd_and_hms(2026, 1, d, 10, 0, 0).unwrap())
}

fn csv(dir: &Path, name: &str, rows: &[&str]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("{HEADER}{}", rows.concat())).unwrap();
    path
}

/// The real binary's `import-instruments`, dated by the system clock.
fn run_import(data: &Path, file: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bazaar-cli"))
        .arg("--config-dir")
        .arg(fixture_path("config"))
        .arg("--data-dir")
        .arg(data)
        .args(["import-instruments", "--file"])
        .arg(file)
        .output()
        .unwrap()
}

/// What a refused run printed on stderr, without the final newline and full stop.
fn refusal(data: &Path, file: &Path) -> String {
    let out = run_import(data, file);
    assert!(!out.status.success(), "{} was accepted", file.display());
    assert!(out.stdout.is_empty(), "{}", file.display());
    let text = String::from_utf8(out.stderr).unwrap();
    text.trim_end().trim_end_matches('.').to_owned()
}

/// Master symbols, snapshot keys and the import log, read straight from the database.
async fn stored(data: &Path) -> Vec<String> {
    let opts = SqliteConnectOptions::new().filename(data.join(DB_FILE));
    let pool = SqlitePool::connect_with(opts).await.unwrap();
    let rows = sqlx::query(
        "SELECT 'master ' || tradingsymbol || ' ' || fetched_on AS r FROM instruments \
         UNION ALL SELECT 'snapshot ' || fetched_on || ' ' || tradingsymbol \
             FROM instrument_snapshots \
         UNION ALL SELECT 'import ' || fetched_on || ' ' || row_count FROM instrument_imports \
         ORDER BY r",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    pool.close().await;
    rows.iter().map(|r| r.get("r")).collect()
}

fn master(all: &[String]) -> Vec<&str> {
    all.iter()
        .filter_map(|r| r.strip_prefix("master "))
        .collect()
}

#[tokio::test]
async fn import_reports_index_rows_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let rows = [GOOD[0], INDICES[0], GOOD[1], INDICES[1], GOOD[2]];
    let file = csv(tmp.path(), "with_indices.csv", &rows);

    let s = import_instruments(&data, &file, &clock(6), &ParseLimits::default())
        .await
        .unwrap();

    assert_eq!(s.index_rows, 2);
    assert_eq!(s.accepted, 3);
    assert_eq!(s.written, 3);
    assert_eq!(
        master(&stored(&data).await),
        ["AAA 2026-01-06", "BBB 2026-01-06", "CCC 2026-01-06"]
    );

    // The printed line lives in main.rs, so run the real binary.
    let out = run_import(&tmp.path().join("binary-data"), &file);
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with("imported 3 rows"), "{text}");
    assert!(text.contains("2 index rows skipped"), "{text}");
    assert!(!text.contains("rejected"), "{text}");
    // Counts only: nothing from the file is echoed.
    for from_file in ["AAA", "NIFTY"] {
        assert!(!text.contains(from_file), "{text}");
    }
}

#[tokio::test]
async fn ac96_zero_row_and_bad_row_files_are_refused_and_keep_the_master() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let limits = ParseLimits::default();
    let first = csv(tmp.path(), "first.csv", &GOOD);
    import_instruments(&data, &first, &clock(6), &limits)
        .await
        .unwrap();
    let before = stored(&data).await;
    assert_eq!(master(&before).len(), 3);

    let empty = tmp.path().join("empty.csv");
    std::fs::write(&empty, "").unwrap();
    let bad_last = "4,4,DDD,DDD,,0,0,1,EQ,NSE,NSE\n";
    let cases = [
        (empty, CommandError::Parse),
        (
            csv(tmp.path(), "header_only.csv", &[]),
            CommandError::NoValidRows,
        ),
        (
            csv(tmp.path(), "indices_only.csv", &INDICES),
            CommandError::NoValidRows,
        ),
        (
            csv(tmp.path(), "bad_last.csv", &[GOOD[0], bad_last]),
            CommandError::InvalidRow {
                row: 2,
                reason: RejectReason::NonPositiveTick,
            },
        ),
    ];
    for (file, want) in cases {
        // The same day as the stored import, and a later one.
        for d in [6, 7] {
            let got = import_instruments(&data, &file, &clock(d), &limits).await;
            assert_eq!(got.unwrap_err(), want, "{file:?}, day {d}");
            assert_eq!(stored(&data).await, before, "{file:?}, day {d}");
        }
    }
}

#[tokio::test]
async fn ac96_cli_later_import_replaces_and_an_older_one_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let limits = ParseLimits::default();
    let all = csv(tmp.path(), "all.csv", &GOOD);
    let one = csv(tmp.path(), "one.csv", &GOOD[1..2]);
    import_instruments(&data, &all, &clock(6), &limits)
        .await
        .unwrap();

    let s = import_instruments(&data, &one, &clock(7), &limits)
        .await
        .unwrap();

    assert_eq!((s.written, s.index_rows), (1, 0));
    assert_eq!((s.master_before, s.master_after), (3, 1));
    let after = stored(&data).await;
    assert_eq!(
        after,
        [
            "import 2026-01-06 3",
            "import 2026-01-07 1",
            "master BBB 2026-01-07",
            "snapshot 2026-01-06 AAA",
            "snapshot 2026-01-06 BBB",
            "snapshot 2026-01-06 CCC",
            "snapshot 2026-01-07 BBB",
        ]
    );

    let got = import_instruments(&data, &all, &clock(5), &limits).await;
    assert_eq!(got.unwrap_err(), CommandError::Store("invalid_argument"));
    assert_eq!(stored(&data).await, after);
}

/// RISK-332-3, SEC-332-1: the owner sees a shrinking master.
#[tokio::test]
async fn import_prints_master_rows_before_and_after() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let mut five = GOOD.to_vec();
    five.extend([
        "4,4,DDD,DDD,,0,0.05,1,EQ,NSE,NSE\n",
        "5,5,EEE,EEE,,0,0.05,1,EQ,NSE,NSE\n",
    ]);
    let five = csv(tmp.path(), "five.csv", &five);
    let s = import_instruments(&data, &five, &clock(6), &ParseLimits::default())
        .await
        .unwrap();
    assert_eq!((s.master_before, s.master_after), (0, 5));

    let out = run_import(&data, &csv(tmp.path(), "three.csv", &GOOD));

    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("master rows: before 5, after 3"), "{text}");
}

/// Each refusal says why and that nothing was changed; an unknown store failure does not claim
/// that. The two same-day runs both use the binary's clock.
#[tokio::test]
async fn import_refusals_say_why_and_that_nothing_changed() {
    const UNCHANGED: &str = "nothing was changed";
    const DROPPED_TODAY: &str = "earlier import today";
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let all = csv(tmp.path(), "all.csv", &GOOD);
    assert!(run_import(&data, &all).status.success());
    let before = stored(&data).await;

    let fewer = refusal(&data, &csv(tmp.path(), "one.csv", &GOOD[..1]));
    assert!(fewer.contains(DROPPED_TODAY), "{fewer}");
    assert!(fewer.contains("tomorrow"), "no way forward: {fewer}");

    let bad_last = "4,4,DDD,DDD,,0,0,1,EQ,NSE,NSE\n";
    let bad = refusal(&data, &csv(tmp.path(), "bad.csv", &[GOOD[0], bad_last]));
    assert!(bad.contains("row 2"), "{bad}");
    let none = refusal(&data, &csv(tmp.path(), "header_only.csv", &[]));
    assert!(none.contains("no valid rows"), "{none}");
    let missing = refusal(&data, &tmp.path().join("missing.csv"));
    assert!(missing.contains("unreadable"), "{missing}");
    assert_eq!(stored(&data).await, before);

    // A store whose last import is dated after the binary's today.
    let ahead = tmp.path().join("ahead");
    let later = FakeClock::at(Kolkata.with_ymd_and_hms(2099, 1, 1, 10, 0, 0).unwrap());
    import_instruments(&ahead, &all, &later, &ParseLimits::default())
        .await
        .unwrap();
    let ahead_before = stored(&ahead).await;
    let older = refusal(&ahead, &all);
    assert!(!older.contains(DROPPED_TODAY), "{older}");
    assert!(older.contains("later-dated"), "{older}");
    assert_eq!(stored(&ahead).await, ahead_before);

    for text in [&fewer, &bad, &none, &missing, &older] {
        assert!(text.ends_with(UNCHANGED), "{text}");
        for symbol in ["AAA", "BBB", "CCC", "DDD"] {
            assert!(!text.contains(symbol), "file text echoed: {text}");
        }
    }

    // A write that fails is `Other`.
    let opts = SqliteConnectOptions::new().filename(data.join(DB_FILE));
    let pool = SqlitePool::connect_with(opts).await.unwrap();
    sqlx::query(
        "CREATE TRIGGER boom BEFORE INSERT ON instruments \
         BEGIN SELECT RAISE(ABORT, 'injected'); END",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let other = refusal(&data, &all);
    assert!(other.contains("import failed"), "{other}");
    assert!(!other.contains(UNCHANGED), "{other}");
    assert_eq!(stored(&data).await, before);
}
