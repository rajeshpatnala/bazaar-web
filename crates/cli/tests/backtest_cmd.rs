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

#[tokio::test]
async fn backtest_cmd_partial_run_prints_and_writes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    seed(tmp.path(), &["TCS", "INFY"], &[]).await;
    let before = counts(tmp.path()).await;
    let o = cli(tmp.path(), &args(STRATEGY, FROM, TO, "TCS,INFY"));
    let (out, err) = text(&o);
    assert_eq!(o.status.code(), Some(0), "stderr: {err}");
    assert_eq!(out.lines().next(), Some(BANNER), "banner is the first line");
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
    assert_eq!(counts(tmp.path()).await, before, "a table changed");
}

#[tokio::test]
async fn backtest_cmd_partial_refuses_bad_args() {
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
        (
            "missing --symbols",
            vec![
                "backtest",
                "--strategy",
                STRATEGY,
                "--from",
                FROM,
                "--to",
                TO,
            ],
            "--symbols",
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
        "BacktestRunRepo",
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

/// TS-341-1: the compose guard only allows `open_read_only` in this file, but nothing else says
/// the command calls it. It must open the store through it, and through no other opener.
#[test]
fn backtest_cmd_opens_the_store_read_only() {
    let code: String = command_code().split_whitespace().collect();
    assert!(
        code.contains("SqliteStore::open_read_only("),
        "the command never calls SqliteStore::open_read_only"
    );
    for other in [
        "SqliteStore::open(",
        "SqliteStore::open_with(",
        "open_read_only_or_create",
        "open_store(",
    ] {
        assert!(
            !code.contains(other),
            "backtest.rs also opens the store with {other}"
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
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.first().copied(), Some(BANNER));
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
