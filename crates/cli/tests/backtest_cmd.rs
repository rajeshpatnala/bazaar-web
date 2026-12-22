//! F9E-evidence slice 15b0, written before the code (tests first): the print-only backtest
//! command (AC-97 to AC-101, AC-105). The symbol rules (AC-82, AC-86) and the read-only open
//! are slice 15b0a's and tested there. Temp dirs, fixture candles and the real binary only;
//! nothing reads `data/`. AC-40 and AC-63 (stores of 14b/14d) only supply `MAX_LABEL_LEN`, the
//! `--strategy` cap (AC-99).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::format_push_string,
    clippy::assert_is_empty
)]

mod backtest_support;

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Output};

use backtest_support::*;
use bazaar_cli::backtest::MAX_SYMBOL_LEN;
use bazaar_core::backtest_run::MAX_LABEL_LEN;
use bazaar_core::candle::Interval;
use bazaar_core::disclaimer::DISCLAIMER;
use bazaar_core::ports::CandleSink;
use bazaar_core::testutil::fixture_path;
use sqlx::Row;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};

const BANNER: &str = "PARTIAL RUN - not stored, not evidence";
const STRATEGY: &str = "donchian_breakout";
const FROM: &str = "2026-11-23";
const TO: &str = "2026-12-04";

// ------------------------------------------------------------ the binary

fn cli(data: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_bazaar-cli"))
        .arg("--config-dir")
        .arg(repo_config())
        .arg("--data-dir")
        .arg(data)
        .args(args)
        .output()
        .unwrap()
}

fn text(o: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// Instrument master through the real `import-instruments`, then daily bars over the whole of
/// `FROM..=TO` for each symbol: adjusted ones for `adjusted`, unadjusted ones for `unadjusted`.
async fn seed(data: &Path, adjusted: &[&str], unadjusted: &[&str]) {
    let header = "instrument_token,exchange_token,tradingsymbol,name,expiry,strike,\
tick_size,lot_size,instrument_type,segment,exchange\n";
    let mut csv = header.to_owned();
    for (i, s) in adjusted.iter().chain(unadjusted).enumerate() {
        csv.push_str(&format!("{0},{0},{s},{s},,0,0.05,1,EQ,NSE,NSE\n", i + 1));
    }
    let file = data.join("instruments.csv");
    std::fs::write(&file, csv).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_bazaar-cli"))
        .arg("--config-dir")
        .arg(fixture_path("config"))
        .arg("--data-dir")
        .arg(data)
        .args(["import-instruments", "--file"])
        .arg(&file)
        .output()
        .unwrap();
    assert!(o.status.success(), "seed import failed");
    std::fs::remove_file(&file).unwrap();
    let store = bazaar_cli::compose::open_store(&data.join("bazaar.sqlite"))
        .await
        .unwrap();
    let cal = calendar(&repo_config());
    let days = trading_days(&cal, date(2026, 11, 23), date(2026, 12, 4));
    for (list, flag) in [(adjusted, true), (unadjusted, false)] {
        for s in list {
            let bars: Vec<_> = days.iter().map(|d| candle(&cal, *d, FLAT, flag)).collect();
            assert_eq!(bars[0].interval(), Interval::Day);
            store.write_candles(s, &bars).await.unwrap();
        }
    }
    // Slice 15b0b: the regimes need the market index named by `[regime] market_index`
    // (shipped value "NIFTY 50"), adjusted, on every day of the range.
    let bars: Vec<_> = days.iter().map(|d| candle(&cal, *d, FLAT, true)).collect();
    store.write_candles("NIFTY 50", &bars).await.unwrap();
}

/// Row count of every table in the store, read straight from the file.
async fn counts(data: &Path) -> BTreeMap<String, i64> {
    let opts = SqliteConnectOptions::new()
        .filename(data.join("bazaar.sqlite"))
        .read_only(true);
    let pool = SqlitePool::connect_with(opts).await.unwrap();
    let names: Vec<String> = sqlx::query(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )
    .fetch_all(&pool)
    .await
    .unwrap()
    .iter()
    .map(|r| r.get::<String, _>("name"))
    .collect();
    let mut out = BTreeMap::new();
    for n in names {
        let c: i64 = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT COUNT(*) AS c FROM \"{n}\""
        )))
        .fetch_one(&pool)
        .await
        .unwrap()
        .get("c");
        out.insert(n, c);
    }
    pool.close().await;
    assert!(out.contains_key("candles"), "fixture: no candles table");
    out
}

/// One stored run as read from the file.
struct RunRow {
    run_id: i64,
    kind: String,
    source: String,
    basis: String,
    strategy: String,
    from: String,
    to: String,
    verdict: String,
}

async fn stored_runs(data: &Path) -> Vec<RunRow> {
    let opts = SqliteConnectOptions::new()
        .filename(data.join("bazaar.sqlite"))
        .read_only(true);
    let pool = SqlitePool::connect_with(opts).await.unwrap();
    let rows = sqlx::query(
        "SELECT r.run_id, r.kind, r.universe_source, r.universe_basis, r.strategy_id, \
         r.data_from, r.data_to, v.verdict \
         FROM backtest_runs r LEFT JOIN backtest_verdicts v ON v.run_id = r.run_id \
         ORDER BY r.run_id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let out = rows
        .iter()
        .map(|r| RunRow {
            run_id: r.get("run_id"),
            kind: r.get("kind"),
            source: r.get("universe_source"),
            basis: r.get("universe_basis"),
            strategy: r.get("strategy_id"),
            from: r.get("data_from"),
            to: r.get("data_to"),
            verdict: r.get::<Option<String>, _>("verdict").unwrap_or_default(),
        })
        .collect();
    pool.close().await;
    out
}

/// Tables a stored run may touch (nothing else may change).
const RUN_TABLES: [&str; 4] = [
    "backtest_runs",
    "backtest_verdicts",
    "backtest_universe_members",
    "backtest_instrument_rows",
];

/// Every other table is unchanged; run and verdict rows grew by exactly `runs`; no folds.
fn assert_only_runs_added(
    before: &BTreeMap<String, i64>,
    after: &BTreeMap<String, i64>,
    runs: i64,
) {
    for (t, n) in before {
        if RUN_TABLES.contains(&t.as_str()) {
            continue;
        }
        assert_eq!(after.get(t), Some(n), "table {t} changed");
    }
    assert_eq!(
        after["backtest_runs"] - before["backtest_runs"],
        runs,
        "run rows"
    );
    assert_eq!(
        after["backtest_verdicts"] - before["backtest_verdicts"],
        runs,
        "verdict rows"
    );
    assert_eq!(
        after["backtest_folds"], before["backtest_folds"],
        "a plain run has no folds"
    );
}

/// The first line of a stored run says it is stored and names the run id (AC-20); the 15b0
/// PARTIAL banner is gone.
fn assert_stored_line(out: &str, run_id: i64) {
    let first = out.lines().next().unwrap_or_default();
    let low = first.to_lowercase();
    assert_ne!(first, BANNER, "the PARTIAL banner must be replaced");
    assert!(
        !low.contains("partial") && !low.contains("not stored"),
        "first line: {first}"
    );
    assert!(
        low.contains("stored"),
        "first line must say stored: {first}"
    );
    assert!(
        first.contains(&run_id.to_string()),
        "first line must name run id {run_id}: {first}"
    );
    assert!(!out.contains(BANNER), "banner still printed");
}

fn args<'a>(strategy: &'a str, from: &'a str, to: &'a str, symbols: &'a str) -> Vec<&'a str> {
    vec![
        "backtest",
        "--strategy",
        strategy,
        "--from",
        from,
        "--to",
        to,
        "--symbols",
        symbols,
    ]
}

/// AC-20, AC-64: a plain `--symbols` run prints both result sets and stores ONE record.
#[tokio::test]
async fn backtest_cmd_stores_one_not_assessed_record_and_prints_it() {
    let tmp = tempfile::tempdir().unwrap();
    seed(tmp.path(), &["TCS", "INFY"], &[]).await;
    let before = counts(tmp.path()).await;
    assert_eq!(before["backtest_runs"], 0);
    let o = cli(tmp.path(), &args(STRATEGY, FROM, TO, "TCS,INFY"));
    let (out, err) = text(&o);
    assert_eq!(o.status.code(), Some(0), "stderr: {err}");
    let runs = stored_runs(tmp.path()).await;
    assert_eq!(runs.len(), 1, "exactly one record, not one per symbol");
    let r = &runs[0];
    assert_eq!(
        (
            r.kind.as_str(),
            r.source.as_str(),
            r.basis.as_str(),
            r.strategy.as_str()
        ),
        ("plain", "ad_hoc", "current_members", STRATEGY)
    );
    assert_eq!((r.from.as_str(), r.to.as_str()), (FROM, TO));
    assert_eq!(r.verdict, "not_assessed");
    assert_stored_line(&out, r.run_id);
    let low = out.to_lowercase();
    for want in [
        "before charges",
        "after charges",
        "trades",
        "approximate charges, today's rates",
        "not assessed",
        FROM,
        TO,
    ] {
        assert!(
            low.contains(&want.to_lowercase()),
            "missing {want:?} in:\n{out}"
        );
    }
    assert!(out.contains(DISCLAIMER), "disclaimer missing");
    let after = counts(tmp.path()).await;
    assert_only_runs_added(&before, &after, 1);
    assert_eq!(
        after["backtest_universe_members"], 2,
        "one member row per symbol"
    );
}

/// Two runs are two records: the second is not folded into, or blocked by, the first.
#[tokio::test]
async fn backtest_cmd_second_run_stores_a_second_record() {
    let tmp = tempfile::tempdir().unwrap();
    seed(tmp.path(), &["TCS"], &[]).await;
    for _ in 0..2 {
        let o = cli(tmp.path(), &args(STRATEGY, FROM, TO, "TCS"));
        assert_eq!(o.status.code(), Some(0), "stderr: {}", text(&o).1);
    }
    let runs = stored_runs(tmp.path()).await;
    assert_eq!(runs.len(), 2);
    assert!(runs[0].run_id < runs[1].run_id);
}

/// AC-64: `--symbols` is `AdHoc` and `NotAssessed` whatever the list is (one stock, two, any order).
#[tokio::test]
async fn adhoc_symbol_list_run_is_not_assessed() {
    for list in ["TCS", "TCS,INFY", "INFY,TCS"] {
        let tmp = tempfile::tempdir().unwrap();
        seed(tmp.path(), &["TCS", "INFY"], &[]).await;
        let o = cli(tmp.path(), &args(STRATEGY, FROM, TO, list));
        assert_eq!(o.status.code(), Some(0), "{list}: {}", text(&o).1);
        let runs = stored_runs(tmp.path()).await;
        assert_eq!(runs.len(), 1, "{list}");
        assert_eq!(runs[0].source, "ad_hoc", "{list}: universe source");
        assert_eq!(runs[0].verdict, "not_assessed", "{list}: verdict");
    }
}

/// AC-64: an unresolvable symbol names it, exits non-zero and writes nothing, wherever it sits.
#[tokio::test]
async fn backtest_cmd_unresolvable_symbol_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    seed(tmp.path(), &["TCS", "INFY"], &[]).await;
    let before = counts(tmp.path()).await;
    for list in ["NOSUCH", "TCS,NOSUCH", "NOSUCH,TCS", "TCS,NOSUCH,INFY"] {
        let o = cli(tmp.path(), &args(STRATEGY, FROM, TO, list));
        let (out, err) = text(&o);
        assert!(!o.status.success(), "{list}: exit was 0");
        assert!(err.contains("NOSUCH"), "{list}: not named: {err}");
        assert!(
            !err.contains("TCS") && !err.contains("INFY"),
            "{list}: named a good symbol"
        );
        assert!(
            !out.to_lowercase().contains("stored"),
            "{list}: printed a stored line"
        );
        assert_eq!(counts(tmp.path()).await, before, "{list}: a table changed");
    }
}

/// AC-64: every stored run is `CurrentMembers` and the report labels it; no flag can pick
/// point-in-time (an unknown flag is refused and stores nothing).
#[tokio::test]
async fn record_carries_universe_basis_and_report_labels_it() {
    let tmp = tempfile::tempdir().unwrap();
    seed(tmp.path(), &["TCS"], &[]).await;
    let o = cli(tmp.path(), &args(STRATEGY, FROM, TO, "TCS"));
    let (out, err) = text(&o);
    assert_eq!(o.status.code(), Some(0), "stderr: {err}");
    assert_eq!(stored_runs(tmp.path()).await[0].basis, "current_members");
    let low = out.to_lowercase();
    assert!(
        low.contains("current members"),
        "report must label the basis:\n{out}"
    );
    assert!(
        !low.contains("point in time") && !low.contains("point-in-time"),
        "{out}"
    );
    for flag in ["--universe-basis", "--point-in-time", "--basis"] {
        let mut a = args(STRATEGY, FROM, TO, "TCS");
        a.extend([flag, "point_in_time"]);
        let o = cli(tmp.path(), &a);
        assert!(!o.status.success(), "{flag} was accepted");
    }
    assert_eq!(
        stored_runs(tmp.path()).await.len(),
        1,
        "a refused flag stored a run"
    );
}

/// AC-21: an error anywhere before the end (mid-run, or the final write itself) exits non-zero,
/// names the cause, prints no stored line and leaves no row.
#[cfg(unix)]
#[tokio::test]
async fn backtest_cmd_error_leaves_no_row() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    seed(tmp.path(), &["TCS", "INFY"], &["BADBARS"]).await;
    let before = counts(tmp.path()).await;

    // 1. A later symbol fails after an earlier one ran fine: still no row.
    let o = cli(tmp.path(), &args(STRATEGY, FROM, TO, "TCS,BADBARS"));
    let (out, err) = text(&o);
    assert!(!o.status.success(), "mid-run error exited 0");
    assert!(err.contains("BADBARS"), "cause not named: {err}");
    assert!(
        !out.to_lowercase().contains("stored"),
        "stored line printed: {out}"
    );
    assert_eq!(counts(tmp.path()).await, before);

    // 2. The write itself fails (store file read-only): non-zero, a cause, no stored line, no row.
    let file = tmp.path().join("bazaar.sqlite");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
    let o = cli(tmp.path(), &args(STRATEGY, FROM, TO, "TCS,INFY"));
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let (out, err) = text(&o);
    assert!(!o.status.success(), "a failed write exited 0");
    assert!(!err.trim().is_empty(), "no cause named");
    assert!(
        !out.to_lowercase().contains("stored"),
        "stored line printed: {out}"
    );
    assert_eq!(
        counts(tmp.path()).await,
        before,
        "a failed write left a row"
    );
}

/// AC-21 (one insert, last): `insert_run` is called once, after the last run and report, never
/// in a loop, with no store read after it.
#[test]
fn backtest_cmd_has_one_insert_and_it_is_last() {
    let code = command_code();
    assert_eq!(
        code.matches("insert_run(").count(),
        1,
        "exactly one insert_run call"
    );
    let at = code.find("insert_run(").unwrap();
    for earlier in ["assembly.run(", "report(", "assemble("] {
        let last = code
            .rfind(earlier)
            .unwrap_or_else(|| panic!("{earlier} not found"));
        assert!(last < at, "insert_run comes before the last {earlier}");
    }
    let after = &code[at..];
    for read in ["read_index(", "lookback(", "assemble(", ".run("] {
        assert!(!after.contains(read), "{read} after the insert");
    }
    let last_run = code.rfind("assembly.run(").unwrap();
    let between = &code[last_run..at];
    assert!(
        !between.contains("for ") && !between.contains("while "),
        "insert inside a loop"
    );
}

#[tokio::test]
async fn backtest_cmd_refuses_bad_args() {
    let tmp = tempfile::tempdir().unwrap();
    seed(tmp.path(), &["TCS"], &[]).await;
    let before = counts(tmp.path()).await;
    // (case, args, what the message must name)
    let cases: Vec<(&str, Vec<&str>, &str)> = vec![
        (
            "unknown strategy",
            args("no_such_strategy", FROM, TO, "TCS"),
            "--strategy",
        ),
        ("from after to", args(STRATEGY, TO, FROM, "TCS"), "--from"),
        (
            "range beyond candles",
            args(STRATEGY, FROM, "2027-06-30", "TCS"),
            "TCS",
        ),
        (
            "unresolvable symbol",
            args(STRATEGY, FROM, TO, "TCS,NOSUCH"),
            "NOSUCH",
        ),
    ];
    for (name, a, names) in cases {
        let o = cli(tmp.path(), &a);
        let (out, err) = text(&o);
        assert!(!o.status.success(), "{name}: exit was 0");
        assert!(
            err.contains(names),
            "{name}: stderr should name {names}: {err}"
        );
        assert!(!out.contains(BANNER), "{name}: printed a run: {out}");
        assert_eq!(counts(tmp.path()).await, before, "{name}: a table changed");
    }
}

#[tokio::test]
async fn backtest_cmd_refuses_control_chars_in_args() {
    let seeded = tempfile::tempdir().unwrap();
    seed(seeded.path(), &["TCS", "INFY"], &[]).await;
    let before = counts(seeded.path()).await;
    let bad = ["\u{7}", "\n", "\u{202E}", "\u{2028}", "\t", "\u{7f}"];
    for (flag, base) in [("--strategy", STRATEGY), ("--symbols", "TCS")] {
        let cap = if flag == "--strategy" {
            MAX_LABEL_LEN
        } else {
            MAX_SYMBOL_LEN
        };
        let mut hostile: Vec<String> = bad.iter().map(|b| format!("{base}{b}ZZMARK")).collect();
        hostile.push("A".repeat(cap + 1));
        if flag == "--symbols" {
            // A bad symbol as the second or third list item is refused too.
            hostile.push("TCS,INFY\u{202E}ZZMARK".into());
            hostile.push("TCS,INFY,X\nZZMARK".into());
            hostile.push(format!("TCS,{}", "A".repeat(MAX_SYMBOL_LEN + 1)));
        }
        for h in &hostile {
            let (strategy, symbols) = if flag == "--strategy" {
                (h.as_str(), "TCS")
            } else {
                (STRATEGY, h.as_str())
            };
            // A store-less dir: nothing may be created. A seeded one: nothing may change.
            let empty = tempfile::tempdir().unwrap();
            for dir in [empty.path(), seeded.path()] {
                let o = cli(dir, &args(strategy, FROM, TO, symbols));
                let (out, err) = text(&o);
                assert!(!o.status.success(), "{flag} {h:?} was accepted");
                assert!(err.contains(flag), "{flag} {h:?}: not named: {err}");
                assert!(
                    !out.contains("ZZMARK") && !err.contains("ZZMARK"),
                    "{flag}: text echoed"
                );
                assert!(!out.contains(BANNER));
                assert!(
                    !err.contains(&"A".repeat(cap)),
                    "{flag}: overlong text echoed"
                );
            }
            assert_eq!(std::fs::read_dir(empty.path()).unwrap().count(), 0);
        }
    }
    assert_eq!(counts(seeded.path()).await, before);
}

#[tokio::test]
async fn backtest_cmd_partial_names_symbol_without_adjusted_bars() {
    let tmp = tempfile::tempdir().unwrap();
    // INFY has bars, but not adjusted ones.
    seed(tmp.path(), &["TCS"], &["INFY"]).await;
    let before = counts(tmp.path()).await;
    for list in ["TCS,INFY", "INFY,TCS"] {
        let o = cli(tmp.path(), &args(STRATEGY, FROM, TO, list));
        let (out, err) = text(&o);
        assert!(!o.status.success(), "{list}: exit was 0");
        assert!(err.contains("INFY"), "{list}: symbol not named: {err}");
        assert!(!err.contains("TCS"), "{list}: named a fine symbol: {err}");
        assert!(
            err.to_lowercase().contains("price fetch"),
            "{list}: no next step: {err}"
        );
        assert!(!out.contains(BANNER));
        assert_eq!(counts(tmp.path()).await, before);
    }
}

#[test]
fn backtest_cmd_partial_creates_no_store() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let o = cli(&data, &args(STRATEGY, FROM, TO, "TCS"));
    assert!(!o.status.success());
    assert!(!text(&o).0.contains(BANNER));
    assert_eq!(
        std::fs::read_dir(&data).unwrap().count(),
        0,
        "a file was created"
    );
    // A data dir that does not exist is not created either.
    let missing = tmp.path().join("nope/data");
    let o = cli(&missing, &args(STRATEGY, FROM, TO, "TCS"));
    assert!(!o.status.success());
    assert!(!tmp.path().join("nope").exists(), "a directory was created");
}

#[test]
fn backtest_cmd_partial_has_no_write_path() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    // The command, plus the backtest module and its files up to their test modules.
    let mut files = vec![
        (root.join("commands/backtest.rs"), false),
        (root.join("backtest.rs"), true),
    ];
    let mut inner: Vec<_> = std::fs::read_dir(root.join("backtest"))
        .expect("cli/src/backtest/ exists")
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .collect();
    inner.sort();
    assert!(!inner.is_empty(), "no files under cli/src/backtest/");
    files.extend(inner.into_iter().map(|p| (p, true)));
    for (path, cut_tests) in files {
        let src = std::fs::read_to_string(&path).expect("source file is readable");
        let body = if cut_tests {
            src.split("#[cfg(test)]").next().unwrap_or_default()
        } else {
            &src
        };
        let code: String = body
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        let code = if path.ends_with("commands/backtest.rs") {
            // The one store write of 15b1 (AC-20): through the port, once; the trait import
            // that makes the call possible is the only other allowed name.
            code.replace("insert_run(", "")
                .replace("BacktestRunRepo", "")
        } else {
            code
        };
        assert_no_write_path(&path, &code);
    }
    // No --universe flag: an unknown flag exits non-zero.
    let tmp = tempfile::tempdir().unwrap();
    let mut a = args(STRATEGY, FROM, TO, "TCS");
    a.extend(["--universe", "NIFTY50"]);
    let o = cli(tmp.path(), &a);
    assert!(!o.status.success());
    assert!(!text(&o).0.contains(BANNER));
    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 0);
}

/// RISK-344-2: no store write, network client, order, approval or execution name in the code.
fn assert_no_write_path(path: &Path, code: &str) {
    for banned in [
        "insert_run",
        "RunRepo",
        "write_candles",
        "CandleSink",
        "reqwest",
        "hyper",
        "KiteClient",
        "OrderRepo",
        "ApprovalRepo",
        "DecisionGate",
        "KillSwitch",
        "compose::",
        "Executor",
        "Pipeline",
        "ApprovedOrder",
        "GatedIntent",
        "INSERT",
        "UPDATE ",
        "DELETE",
        "--universe",
    ] {
        assert!(
            !code.contains(banned),
            "{} mentions {banned}",
            path.display()
        );
    }
}

/// The code of `commands/backtest.rs` with comment lines dropped.
fn command_code() -> String {
    let src = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/commands/backtest.rs"),
    )
    .expect("cli/src/commands/backtest.rs exists");
    src.lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// TS-341-1 as of 15b1: every read goes through `open_read_only`; the one write opens the store
/// writable at most once, only after it, and never through the creating openers.
#[test]
fn backtest_cmd_opens_the_store_read_only() {
    let code: String = command_code().split_whitespace().collect();
    assert!(
        code.contains("SqliteStore::open_read_only("),
        "the command never calls SqliteStore::open_read_only"
    );
    for other in ["open_read_only_or_create", "open_store("] {
        assert!(
            !code.contains(other),
            "backtest.rs also opens the store with {other}"
        );
    }
    let writable = code.matches("SqliteStore::open(").count()
        + code.matches("SqliteStore::open_with(").count();
    assert!(writable <= 1, "more than one writable open");
    if writable == 1 {
        let w = code
            .find("SqliteStore::open(")
            .or_else(|| code.find("SqliteStore::open_with("))
            .unwrap();
        assert!(
            w > code.rfind("SqliteStore::open_read_only(").unwrap(),
            "writable open before a read-only one"
        );
    }
}

#[tokio::test]
async fn backtest_cmd_partial_no_longer_says_regimes_not_wired() {
    let tmp = tempfile::tempdir().unwrap();
    seed(tmp.path(), &["TCS"], &[]).await;
    let o = cli(tmp.path(), &args(STRATEGY, FROM, TO, "TCS"));
    let (out, err) = text(&o);
    assert_eq!(o.status.code(), Some(0), "stderr: {err}");
    assert!(!out.contains(BANNER), "the PARTIAL banner is gone");
    assert!(
        out.lines()
            .next()
            .unwrap_or_default()
            .to_lowercase()
            .contains("stored")
    );
    assert!(
        !out.to_lowercase().contains("not wired"),
        "the regimes-not-wired line is gone (AC-106):\n{out}"
    );
}

#[tokio::test]
async fn backtest_cmd_partial_uses_paper_cash_and_delivery() {
    let tmp = tempfile::tempdir().unwrap();
    seed(tmp.path(), &["TCS"], &[]).await;
    // The capital is whatever risk.toml says, read from the file, never a literal here.
    let risk = std::fs::read_to_string(repo_config().join("risk.toml")).unwrap();
    let cash = risk
        .lines()
        .find(|l| l.trim_start().starts_with("paper_starting_cash_inr"))
        .and_then(|l| l.split('"').nth(1))
        .expect("risk.toml has paper_starting_cash_inr")
        .to_owned();
    assert!(!cash.is_empty());
    let o = cli(tmp.path(), &args(STRATEGY, FROM, TO, "TCS"));
    let (out, err) = text(&o);
    assert_eq!(o.status.code(), Some(0), "stderr: {err}");
    let basis: Vec<&str> = out
        .lines()
        .filter(|l| l.to_lowercase().contains("capital"))
        .collect();
    assert_eq!(
        basis.len(),
        1,
        "exactly one basis line names the capital:\n{out}"
    );
    let line = basis[0].to_lowercase();
    assert!(
        line.contains(&cash),
        "capital {cash} not on the basis line: {line}"
    );
    assert!(
        line.contains("delivery"),
        "product not on the basis line: {line}"
    );
    assert!(!line.contains("intraday"), "wrong product: {line}");
}

/// A value of exactly the length cap passes the length check (cap + 1 is refused above): the
/// refusal that follows names a different rule, never the length one.
#[tokio::test]
async fn backtest_cmd_value_at_the_length_cap_passes_the_length_check() {
    let tmp = tempfile::tempdir().unwrap();
    seed(tmp.path(), &["TCS"], &[]).await;
    let before = counts(tmp.path()).await;

    let strategy = "a".repeat(MAX_LABEL_LEN);
    let o = cli(tmp.path(), &args(&strategy, FROM, TO, "TCS"));
    let (out, err) = text(&o);
    assert!(!o.status.success(), "an unknown strategy ran");
    assert!(err.contains("--strategy"), "not named: {err}");
    assert!(
        !err.contains("too long"),
        "cap-length strategy hit the length rule: {err}"
    );
    assert!(!out.contains(BANNER));

    let symbol = "Q".repeat(MAX_SYMBOL_LEN);
    let o = cli(tmp.path(), &args(STRATEGY, FROM, TO, &symbol));
    let (out, err) = text(&o);
    assert!(!o.status.success(), "an unknown symbol ran");
    assert!(
        !err.contains("within the length cap"),
        "cap-length symbol hit the allow-list rule: {err}"
    );
    assert!(
        err.contains("no adjusted daily candles"),
        "wrong rule: {err}"
    );
    assert!(!out.contains(BANNER));
    assert_eq!(counts(tmp.path()).await, before);
}

/// `--from` equal to `--to` is one day, not "from after to".
#[tokio::test]
async fn backtest_cmd_from_equal_to_is_not_refused_as_after() {
    let tmp = tempfile::tempdir().unwrap();
    seed(tmp.path(), &["TCS"], &[]).await;
    let o = cli(tmp.path(), &args(STRATEGY, FROM, FROM, "TCS"));
    let (_, err) = text(&o);
    assert!(
        !err.contains("is after --to"),
        "equal days refused as after: {err}"
    );
}

/// A bad `--strategy` with good symbols names `--strategy`, not `--symbols`.
#[tokio::test]
async fn backtest_cmd_bad_strategy_with_good_symbols_names_strategy_only() {
    let tmp = tempfile::tempdir().unwrap();
    seed(tmp.path(), &["TCS", "INFY"], &[]).await;
    let before = counts(tmp.path()).await;
    let o = cli(tmp.path(), &args("Bad-Strategy", FROM, TO, "TCS,INFY"));
    let (out, err) = text(&o);
    assert!(!o.status.success());
    assert!(err.contains("--strategy"), "not named: {err}");
    assert!(!err.contains("--symbols"), "blamed the good symbols: {err}");
    assert!(!out.contains(BANNER));
    assert_eq!(counts(tmp.path()).await, before);
}
