//! `fetch-bhavcopy`: the HUMAN-ONLY command over the library download (`bhavcopy_fetch`).
//!
//! Arguments are checked before the data folder is touched. Exit 0 only when every trading day
//! of the range is kept whole; any error, and any kept file that fails its re-check, is exit 1
//! with the step and day named. Nothing is ever replaced.

use std::path::Path;

use bazaar_core::clock::Clock;
use bazaar_core::config::DataConfig;
use bazaar_data::bhavcopy::BhavcopyClient;
use chrono::NaiveDate;

use super::bhavcopy_fetch::bhavcopy_fetch;
use super::bhavcopy_kept::{FetchError, FetchReport, fail};

fn parse_day(flag: &str, text: &str) -> Result<NaiveDate, FetchError> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").map_err(|_| {
        fail(
            "arguments",
            None,
            format!("{flag} must be a date as YYYY-MM-DD"),
        )
    })
}

/// Run the command; the exit code (0 or 1) and the text for stdout or stderr.
pub async fn fetch_bhavcopy_cmd(
    config_dir: &Path,
    data_dir: &Path,
    from: &str,
    to: Option<&str>,
    clock: &dyn Clock,
) -> (u8, String) {
    match run(config_dir, data_dir, from, to, clock).await {
        Ok(text) => (0, text),
        Err(e) => (1, format!("not run to the end: {e}")),
    }
}

async fn run(
    config_dir: &Path,
    data_dir: &Path,
    from: &str,
    to: Option<&str>,
    clock: &dyn Clock,
) -> Result<String, FetchError> {
    let (from, to_day) = parse_range(from, to, clock)?;
    let data: DataConfig = bazaar_core::config::load(config_dir)
        .map_err(|_| fail("config", None, "data.toml could not be loaded"))?;
    let nse = data
        .nse()
        .map_err(|_| fail("config", None, "data.toml has no nse section"))?;
    let client = BhavcopyClient::new(nse).map_err(|e| fail("config", None, e))?;
    run_with_client(&client, config_dir, data_dir, (from, to_day), to.is_some()).await
}

fn parse_range(
    from: &str,
    to: Option<&str>,
    clock: &dyn Clock,
) -> Result<(NaiveDate, NaiveDate), FetchError> {
    let from = parse_day("--from", from)?;
    let to = match to {
        Some(t) => parse_day("--to", t)?,
        None => clock.now_ist().date_naive(),
    };
    if from > to {
        return Err(fail("arguments", None, "--from is after --to"));
    }
    Ok((from, to))
}

/// The command body over a ready client (a test passes the loopback client).
pub async fn fetch_bhavcopy_with_client(
    client: &BhavcopyClient,
    config_dir: &Path,
    data_dir: &Path,
    range: (&str, Option<&str>),
    clock: &dyn Clock,
) -> (u8, String) {
    let done = match parse_range(range.0, range.1, clock) {
        Ok(r) => run_with_client(client, config_dir, data_dir, r, range.1.is_some()).await,
        Err(e) => Err(e),
    };
    match done {
        Ok(text) => (0, text),
        Err(e) => (1, format!("not run to the end: {e}")),
    }
}

async fn run_with_client(
    client: &BhavcopyClient,
    config_dir: &Path,
    data_dir: &Path,
    (from, to): (NaiveDate, NaiveDate),
    to_given: bool,
) -> Result<String, FetchError> {
    let report = bhavcopy_fetch(client, config_dir, data_dir, from, to)
        .await
        .map_err(|e| today_note(e, to_given, to))?;
    refused_to_error(client, &report, from, to)?;
    Ok(format!(
        "bhavcopy {from}..{to}: {} downloaded, {} already kept",
        report.downloaded.len(),
        report.from_disk.len()
    ))
}

/// When the failed day is the defaulted `--to` (today), add a note that today's file may simply
/// not be published yet. The run still fails (fail closed); earlier days stay kept.
fn today_note(e: FetchError, to_given: bool, to: NaiveDate) -> FetchError {
    if to_given {
        return e;
    }
    e.with_note(
        "download",
        to,
        "today's file may not be published yet: earlier days are kept, run again later or pass --to",
    )
}

/// A kept file that failed its re-check leaves its day missing: name the day and the file.
fn refused_to_error(
    client: &BhavcopyClient,
    report: &FetchReport,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<(), FetchError> {
    let files: Vec<String> = report
        .refused_kept
        .iter()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    let Some(first) = files.first() else {
        return Ok(());
    };
    let day_of = |name: &String| {
        from.iter_days()
            .take_while(|d| *d <= to)
            .find(|d| client.zip_file_name(*d).ok().as_ref() == Some(name))
    };
    let named: Vec<String> = files
        .iter()
        .map(|f| day_of(f).map_or_else(|| f.clone(), |d| format!("{d} ({f})")))
        .collect();
    Err(fail(
        "keep",
        day_of(first),
        format!(
            "kept file(s) failed the re-check and were left as they are; the days are missing: {}",
            named.join(", ")
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bazaar_core::clock::SystemClock;

    #[tokio::test]
    async fn bad_arguments_exit_one_naming_the_arguments_step() {
        let dir = Path::new("nowhere");
        for (from, to) in [
            ("x", None),
            ("2026-03-06", Some("2026-03-02")),
            ("2026-03-05", Some("y")),
        ] {
            let (code, text) = fetch_bhavcopy_cmd(dir, dir, from, to, &SystemClock).await;
            assert_eq!(code, 1, "{from} {to:?}");
            assert!(text.contains("arguments"), "{text}");
        }
    }

    #[test]
    fn today_note_only_when_to_was_defaulted_and_today_failed_to_download() {
        let day = |d| NaiveDate::from_ymd_opt(2026, 3, d).unwrap();
        let err = || fail("download", Some(day(5)), "not published");
        assert!(
            today_note(err(), false, day(5))
                .to_string()
                .contains("be published yet")
        );
        assert!(
            !today_note(err(), true, day(5))
                .to_string()
                .contains("be published yet")
        );
        assert!(
            !today_note(err(), false, day(6))
                .to_string()
                .contains("be published yet")
        );
    }

    #[tokio::test]
    async fn missing_config_exits_one_naming_the_config_step() {
        let dir = tempfile::tempdir().unwrap();
        let (code, text) = fetch_bhavcopy_cmd(
            dir.path(),
            dir.path(),
            "2026-03-05",
            Some("2026-03-05"),
            &SystemClock,
        )
        .await;
        assert_eq!(code, 1);
        assert!(text.contains("config"), "{text}");
        assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
    }
}
