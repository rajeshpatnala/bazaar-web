//! `bazaar-cli` binary: parses the arguments and runs the offline subcommands.
#![allow(clippy::print_stdout, clippy::print_stderr)] // a CLI: stdout/stderr are its interface

use std::ffi::OsString;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;

use bazaar_cli::commands::{
    AdoptOutcome, AnchorReport, BacktestArgs, BacktestCmdError, CandleArgs, CommandError,
    audit_anchor_adopt, audit_anchor_status, backtest, check_connections, fetch_bhavcopy_cmd,
    fetch_candles_cmd, import_instruments, refresh_instruments_cmd,
};
use bazaar_cli::{AuditAnchorCommand, Cli, Command};
use bazaar_core::clock::SystemClock;
use bazaar_data::instruments::ParseLimits;
use bazaar_data::secrets::{HiddenInput, SECRETS_DIR, SecretName, SetSecretError, set_secret};
use bazaar_store::AnchorFault;
use clap::{CommandFactory, Parser};

#[tokio::main(flavor = "current_thread")]
#[allow(clippy::too_many_lines)] // one flat dispatch over the subcommands
async fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        // clap repeats a bad argument back, and here it may be the secret itself.
        Err(e) if e.use_stderr() && std::env::args_os().any(|a| a == "set-secret") => {
            eprintln!("{BAD_SECRET_ARGS}");
            return ExitCode::FAILURE;
        }
        // clap repeats an unexpected argument back: never echo what was typed to `backtest`.
        Err(e) if e.use_stderr() && typed_backtest(&std::env::args_os().collect::<Vec<_>>()) => {
            eprintln!("{}", backtest_args_text(&e));
            return ExitCode::FAILURE;
        }
        Err(e) => e.exit(),
    };
    match cli.command {
        None => ExitCode::SUCCESS,
        Some(Command::SetSecret { name, secrets_dir }) => match save_secret(&secrets_dir, &name) {
            Ok(name) => {
                println!("Saved the secrets file {}.", name.file());
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        },
        Some(Command::CheckConnections) => {
            let report = check_connections(&cli.config_dir, &cli.data_dir, &SystemClock).await;
            for line in &report.lines {
                println!("{line}");
            }
            if report.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Some(Command::ImportInstruments { file }) => {
            match import_instruments(&cli.data_dir, &file, &SystemClock, &ParseLimits::default())
                .await
            {
                Ok(s) => {
                    println!(
                        "imported {} rows ({} accepted, {} index rows skipped)",
                        s.written, s.accepted, s.index_rows
                    );
                    println!(
                        "master rows: before {}, after {}",
                        s.master_before, s.master_after
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{}", import_failure_text(e));
                    ExitCode::FAILURE
                }
            }
        }
        Some(Command::AuditAnchor(AuditAnchorCommand::Adopt { accept_rollback })) => {
            match audit_anchor_adopt(&cli.data_dir, accept_rollback).await {
                Ok(o) => {
                    for line in accept_success_lines(&o) {
                        println!("{line}");
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{}", accept_failure_text(e));
                    ExitCode::FAILURE
                }
            }
        }
        Some(Command::AuditAnchor(AuditAnchorCommand::Status)) => {
            match audit_anchor_status(&cli.data_dir).await {
                Ok(r) => {
                    println!("{}", verify_success_text(r));
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{}", verify_failure_text(e));
                    ExitCode::FAILURE
                }
            }
        }
        Some(Command::Backtest {
            strategy,
            from,
            to,
            symbols,
        }) => {
            let args = BacktestArgs {
                strategy: &strategy,
                from: &from,
                to: &to,
                symbols: &symbols,
            };
            print_backtest(backtest(&cli.config_dir, &cli.data_dir, args, &SystemClock).await)
        }
        Some(Command::FetchBhavcopy { from, to }) => {
            run_fetch_bhavcopy(&cli.config_dir, &cli.data_dir, &from, to.as_deref()).await
        }
        Some(Command::RefreshInstruments) => {
            let secrets = Path::new(SECRETS_DIR);
            let (code, text) =
                refresh_instruments_cmd(&cli.config_dir, &cli.data_dir, secrets, &SystemClock)
                    .await;
            if code == 0 {
                println!("{text}");
            } else {
                eprintln!("{text}");
            }
            ExitCode::from(code)
        }
        Some(cmd @ Command::FetchCandles { .. }) => {
            run_fetch_candles(&cli.config_dir, &cli.data_dir, &cmd).await
        }
    }
}

/// Exit 0 only when every trading day of the range is kept whole.
async fn run_fetch_bhavcopy(
    config_dir: &Path,
    data_dir: &Path,
    from: &str,
    to: Option<&str>,
) -> ExitCode {
    let (code, text) = fetch_bhavcopy_cmd(config_dir, data_dir, from, to, &SystemClock).await;
    if code == 0 {
        println!("{text}");
    } else {
        eprintln!("{text}");
    }
    ExitCode::from(code)
}

/// The exit code follows the command's result alone: 0 only for a clean, complete run.
async fn run_fetch_candles(config_dir: &Path, data_dir: &Path, cmd: &Command) -> ExitCode {
    let Command::FetchCandles {
        symbol,
        interval,
        from,
        to,
        secrets_dir,
        replace_series,
    } = cmd
    else {
        return ExitCode::FAILURE;
    };
    let args = CandleArgs {
        symbol,
        interval,
        from,
        to,
        replace_series: *replace_series,
    };
    let (code, text) = fetch_candles_cmd(config_dir, data_dir, secrets_dir, &args).await;
    if code == 0 {
        println!("{text}");
    } else {
        eprintln!("{text}");
    }
    ExitCode::from(code)
}

/// The stored run's lines on stdout, or why nothing was stored on stderr.
fn print_backtest(result: Result<Vec<String>, BacktestCmdError>) -> ExitCode {
    match result {
        Ok(lines) => match write_lines(&mut io::stdout().lock(), &lines) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("run stored, but its report was not printed: {}", e.kind());
                ExitCode::FAILURE
            }
        },
        Err(e) => {
            eprintln!("not run: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Writes each line. A reader that closed the pipe early (`| head -1`) is not an error: the run
/// is already stored.
fn write_lines(out: &mut impl Write, lines: &[String]) -> io::Result<()> {
    let written = lines.iter().try_for_each(|line| writeln!(out, "{line}"));
    match written.and_then(|()| out.flush()) {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        other => other,
    }
}

/// Whether clap reads `backtest` as the subcommand: the arguments parsed again with errors
/// ignored, so `import-instruments backtest` does not count. If even that parse fails, any
/// `backtest` argument counts (fail closed: the fixed usage line, never the typed text).
fn typed_backtest(args: &[OsString]) -> bool {
    Cli::command()
        .ignore_errors(true)
        .try_get_matches_from(args)
        .map_or_else(
            |_| args.iter().any(|a| a == "backtest"),
            |m| m.subcommand_name() == Some("backtest"),
        )
}

const BAD_BACKTEST_ARGS: &str = "not run: unknown or repeated flag. Usage: backtest --strategy \
     <id> --from <YYYY-MM-DD> --to <YYYY-MM-DD> --symbols <A,B>";

/// A missing flag is named by clap from our own flag names; any other parse error may hold
/// typed text, so it gets the fixed usage line instead.
fn backtest_args_text(e: &clap::Error) -> String {
    if e.kind() == clap::error::ErrorKind::MissingRequiredArgument {
        e.render().to_string()
    } else {
        BAD_BACKTEST_ARGS.to_owned()
    }
}

const BAD_SECRET_ARGS: &str = "not saved: missing or unexpected argument. Usage: set-secret \
     <kite_api_key|kite_api_secret>. The value is typed at the prompt, never on the command line.";

/// The real terminal: stdin must be one, and the value is read without echo.
struct Terminal(SecretName);

impl HiddenInput for Terminal {
    fn is_terminal(&self) -> bool {
        io::stdin().is_terminal()
    }

    fn read_hidden(&mut self) -> io::Result<String> {
        rpassword::prompt_password(format!("Value for {} (hidden): ", self.0.file()))
    }
}

/// The name is checked before anything is asked.
fn save_secret(dir: &Path, name: &str) -> Result<SecretName, SetSecretError> {
    let name = SecretName::parse(name)?;
    set_secret(dir, name, &mut Terminal(name))?;
    Ok(name)
}

/// Claims only what a refusal guarantees: opening the store may still migrate the database.
const NOT_CHANGED: &str = "The activity history and the history checkpoint were not changed";

/// Next step when the database cannot be found or used.
const CHECK_AND_RERUN: &str =
    "Check --data-dir, permissions, and that the server is stopped, then run again.";

/// The old checkpoint in plain words. The store reports no fault both for a checkpoint that
/// matched and for a missing one; only the former has an old entry number.
fn old_checkpoint_text(old_seq: Option<u64>, fault: Option<AnchorFault>) -> &'static str {
    match fault {
        None if old_seq.is_some() => "the old checkpoint matched",
        None | Some(AnchorFault::Missing) => "there was no checkpoint",
        Some(AnchorFault::Oversized | AnchorFault::Unparsable) => {
            "the checkpoint file was not a valid checkpoint"
        }
        Some(AnchorFault::Ahead) => {
            "the checkpoint was past the end of the history (entries may be missing)"
        }
        Some(AnchorFault::HashMismatch) => {
            "the history did not match the checkpoint (changed or replaced)"
        }
        Some(AnchorFault::Io) => "the checkpoint file could not be read",
    }
}

fn accept_success_lines(o: &AdoptOutcome) -> [String; 5] {
    let r = o.report;
    let old = r.old_seq.map_or("none".to_owned(), |s| s.to_string());
    let at = o.tail_ts.as_deref().unwrap_or("none (empty history)");
    [
        format!("Old entry number: {old}"),
        format!(
            "Old checkpoint: {}",
            old_checkpoint_text(r.old_seq, r.old_fault)
        ),
        format!("New entry number: {}", r.new_seq),
        format!("Last entry time: {at}"),
        "Check the new entry number and time against your own records.".to_owned(),
    ]
}

/// "Nothing was changed" is said only for refusals made before any write is committed.
fn import_failure_text(e: CommandError) -> String {
    use CommandError::{
        DataDir, InvalidRow, NoValidRows, Parse, RowsDroppedToday, Store, TooLarge, Unreadable,
    };
    match e {
        Store("invalid_argument") => "import failed: the store refused the file (is a later-dated \
                                      import already stored?); nothing was changed."
            .to_owned(),
        DataDir
        | Unreadable
        | TooLarge
        | Parse
        | NoValidRows
        | InvalidRow { .. }
        | RowsDroppedToday => format!("import failed: {e}; nothing was changed."),
        _ => format!("import failed: {e}"),
    }
}

/// Only a refusal raised before any write may say "Not changed": an unavailable or other store
/// error can arrive after the checkpoint was written (late write, or the read for the report).
fn accept_failure_text(e: CommandError) -> String {
    match e {
        CommandError::Store("conflict") => format!(
            "{NOT_CHANGED}: a history checkpoint already exists. Replacing it can hide missing \
             history entries. Compare the entry number and time with your own records, then run \
             again with --accept-missing-entries."
        ),
        CommandError::Store("corrupt") => format!(
            "{NOT_CHANGED}: the activity history does not pass its check. Do not trade on this \
             data; restore a backup, then run verify."
        ),
        CommandError::EmptyHistory => format!(
            "{NOT_CHANGED}: the activity history is empty but a history checkpoint exists, which \
             accept-current cannot replace (entries may be missing). Do not trade on this data; \
             restore a backup, then run verify."
        ),
        CommandError::NoDatabase => {
            format!("{NOT_CHANGED}: no database in the data directory. {CHECK_AND_RERUN}")
        }
        CommandError::Store(label) | CommandError::AfterAdopt(label) => format!(
            "accept-current did not finish: store error ({label}). Run verify to see what is \
             stored. {CHECK_AND_RERUN}"
        ),
        other => format!("accept-current did not finish: {other}. {CHECK_AND_RERUN}"),
    }
}

fn verify_success_text(r: AnchorReport) -> String {
    if r.lag {
        format!(
            "History check passed, but the history checkpoint is out of date (entry number {}). \
             Check free disk space and data folder permissions, then run verify again.",
            r.seq
        )
    } else {
        format!(
            "History check passed: history checkpoint at entry number {}.",
            r.seq
        )
    }
}

fn verify_failure_text(e: CommandError) -> String {
    match e {
        CommandError::Store("corrupt") => format!(
            "History check failed: the activity history and the history checkpoint do not agree. \
             {NOT_CHANGED}. Compare with your own records or restore a backup before you consider \
             accept-current."
        ),
        CommandError::NoDatabase => {
            format!("History check not run: no database in the data directory. {CHECK_AND_RERUN}")
        }
        CommandError::Store(label) => {
            format!("History check did not finish: store error ({label}). {CHECK_AND_RERUN}")
        }
        other => format!("History check did not finish: {other}. {CHECK_AND_RERUN}"),
    }
}

#[cfg(test)]
mod tests {
    use bazaar_store::AdoptReport;

    use super::*;

    /// Fails every write with the given kind.
    struct Broken(io::ErrorKind);

    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(self.0.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn backtest_report_ignores_a_closed_pipe_only() {
        let lines = ["stored run 1".to_owned(), "verdict".to_owned()];
        let mut out = Vec::new();
        assert!(write_lines(&mut out, &lines).is_ok());
        assert_eq!(out, b"stored run 1\nverdict\n");
        let broken = |kind| write_lines(&mut Broken(kind), &lines).map_err(|e| e.kind());
        assert_eq!(broken(io::ErrorKind::BrokenPipe), Ok(()));
        let full = io::ErrorKind::StorageFull;
        assert_eq!(broken(full), Err(full));
    }

    #[test]
    fn backtest_parse_errors_never_echo_typed_text() {
        let text = |args: &[&str]| {
            Cli::try_parse_from(args).map_or_else(|e| backtest_args_text(&e), |_| String::new())
        };
        let missing = text(&[
            "bazaar-cli",
            "backtest",
            "--strategy",
            "ZZMARK",
            "--from",
            "a",
        ]);
        assert!(
            missing.contains("--symbols") && !missing.contains("ZZMARK"),
            "{missing}"
        );
        for extra in ["ZZMARK", "--universe=ZZMARK", "--ZZMARK"] {
            let bad = text(&["bazaar-cli", "backtest", extra, "--strategy", "s"]);
            assert_eq!(bad, BAD_BACKTEST_ARGS, "{extra}");
        }
    }

    #[test]
    fn backtest_guard_matches_the_parsed_subcommand_not_any_argument() {
        let is_backtest =
            |args: &[&str]| typed_backtest(&args.iter().map(OsString::from).collect::<Vec<_>>());
        for args in [
            &["bazaar-cli", "backtest", "ZZMARK", "--strategy", "s"][..],
            &["bazaar-cli", "backtest", "--universe=ZZMARK"],
            &["bazaar-cli", "backtest", "--ZZMARK"],
            &["bazaar-cli", "backtest", "--strategy"],
            &[
                "bazaar-cli",
                "--data-dir",
                "d",
                "backtest",
                "--strategy",
                "s",
            ],
        ] {
            assert!(is_backtest(args), "{args:?}");
        }
        for args in [
            &["bazaar-cli", "import-instruments", "backtest"][..],
            &[
                "bazaar-cli",
                "import-instruments",
                "--file",
                "backtest",
                "--x",
            ],
            &[
                "bazaar-cli",
                "--data-dir",
                "backtest",
                "check-connections",
                "--x",
            ],
            &["bazaar-cli", "history-checkpoint", "backtest"],
        ] {
            assert!(!is_backtest(args), "{args:?}");
        }
    }

    #[test]
    fn every_checkpoint_fault_has_plain_words() {
        let invalid = "the checkpoint file was not a valid checkpoint";
        for (seq, fault, want) in [
            (Some(3), None, "the old checkpoint matched"),
            (None, None, "there was no checkpoint"),
            (None, Some(AnchorFault::Missing), "there was no checkpoint"),
            (None, Some(AnchorFault::Oversized), invalid),
            (None, Some(AnchorFault::Unparsable), invalid),
            (
                Some(9),
                Some(AnchorFault::Ahead),
                "the checkpoint was past the end of the history (entries may be missing)",
            ),
            (
                Some(2),
                Some(AnchorFault::HashMismatch),
                "the history did not match the checkpoint (changed or replaced)",
            ),
            (
                None,
                Some(AnchorFault::Io),
                "the checkpoint file could not be read",
            ),
        ] {
            assert_eq!(old_checkpoint_text(seq, fault), want, "{seq:?} {fault:?}");
        }
    }

    #[test]
    fn success_lists_old_and_new_then_asks_for_a_check() {
        let o = AdoptOutcome {
            report: AdoptReport {
                old_seq: Some(9),
                old_fault: Some(AnchorFault::Ahead),
                new_seq: 2,
            },
            tail_ts: Some("2026-11-25T09:15:00+05:30".to_owned()),
        };
        assert_eq!(
            accept_success_lines(&o),
            [
                "Old entry number: 9",
                "Old checkpoint: the checkpoint was past the end of the history (entries may be \
                 missing)",
                "New entry number: 2",
                "Last entry time: 2026-11-25T09:15:00+05:30",
                "Check the new entry number and time against your own records.",
            ]
        );
        let empty = AdoptOutcome {
            report: AdoptReport {
                old_seq: None,
                old_fault: None,
                new_seq: 0,
            },
            tail_ts: None,
        };
        let lines = accept_success_lines(&empty);
        assert_eq!(lines[0], "Old entry number: none");
        assert_eq!(lines[1], "Old checkpoint: there was no checkpoint");
        assert_eq!(lines[3], "Last entry time: none (empty history)");
    }

    #[test]
    fn accept_refusals_say_not_changed_and_the_next_step() {
        assert_eq!(
            accept_failure_text(CommandError::Store("conflict")),
            "The activity history and the history checkpoint were not changed: a history \
             checkpoint already exists. Replacing it can hide missing history entries. Compare the \
             entry number and time with your own records, then run again with \
             --accept-missing-entries."
        );
        assert_eq!(
            accept_failure_text(CommandError::Store("corrupt")),
            "The activity history and the history checkpoint were not changed: the activity \
             history does not pass its check. Do not trade on this data; restore a backup, then \
             run verify."
        );
        assert_eq!(
            accept_failure_text(CommandError::EmptyHistory),
            "The activity history and the history checkpoint were not changed: the activity \
             history is empty but a history checkpoint exists, which accept-current cannot \
             replace (entries may be missing). Do not trade on this data; restore a backup, then \
             run verify."
        );
        let none = accept_failure_text(CommandError::NoDatabase);
        assert!(
            none.starts_with(&format!(
                "{NOT_CHANGED}: no database in the data directory."
            )),
            "{none}"
        );
        assert!(none.ends_with(CHECK_AND_RERUN), "{none}");
    }

    /// The write may have landed, so these never claim that nothing changed.
    #[test]
    fn accept_store_errors_name_the_category_without_claiming_no_change() {
        use CommandError::{AfterAdopt, Store};
        let errors = ["unavailable", "schema", "too_large", "other"]
            .map(|l| (Store(l), l))
            .into_iter()
            .chain(["corrupt", "conflict"].map(|l| (AfterAdopt(l), l)));
        for (e, label) in errors {
            let t = accept_failure_text(e);
            assert!(t.contains(label), "{t}");
            assert!(!t.contains("not changed"), "{t}");
            assert!(t.contains("Run verify to see what is stored."), "{t}");
            assert!(t.ends_with(CHECK_AND_RERUN), "{t}");
        }
    }

    #[test]
    fn verify_failures_keep_their_category_and_say_the_next_step() {
        assert_eq!(
            verify_failure_text(CommandError::Store("corrupt")),
            "History check failed: the activity history and the history checkpoint do not agree. \
             The activity history and the history checkpoint were not changed. Compare with your \
             own records or restore a backup before you consider accept-current."
        );
        let none = verify_failure_text(CommandError::NoDatabase);
        assert!(none.contains("no database"), "{none}");
        assert!(none.ends_with(CHECK_AND_RERUN), "{none}");
        for label in ["unavailable", "schema", "other"] {
            let t = verify_failure_text(CommandError::Store(label));
            assert!(t.contains(label), "{t}");
            assert!(!t.contains("accept-current"), "{t}");
            assert!(t.ends_with(CHECK_AND_RERUN), "{t}");
        }
    }

    #[test]
    fn verify_success_reports_the_entry_number_and_a_lag_with_its_next_step() {
        assert_eq!(
            verify_success_text(AnchorReport { seq: 3, lag: false }),
            "History check passed: history checkpoint at entry number 3."
        );
        let t = verify_success_text(AnchorReport { seq: 3, lag: true });
        assert!(t.contains("out of date (entry number 3)"), "{t}");
        assert!(t.contains("then run verify again"), "{t}");
    }
}
