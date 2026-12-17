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
    let from = parse_day("--from", from)?;
    let to = match to {
        Some(t) => parse_day("--to", t)?,
        None => clock.now_ist().date_naive(),
    };
    if from > to {
        return Err(fail("arguments", None, "--from is after --to"));
    }
    let data: DataConfig = bazaar_core::config::load(config_dir)
        .map_err(|_| fail("config", None, "data.toml could not be loaded"))?;
    let nse = data
        .nse()
        .map_err(|_| fail("config", None, "data.toml has no nse section"))?;
    let client = BhavcopyClient::new(nse).map_err(|e| fail("config", None, e))?;
    let report = bhavcopy_fetch(&client, config_dir, data_dir, from, to).await?;
    refused_to_error(&client, &report, from, to)?;
    Ok(format!(
        "bhavcopy {from}..{to}: {} downloaded, {} already kept",
        report.downloaded.len(),
        report.from_disk.len()
    ))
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
    let day = from
        .iter_days()
        .take_while(|d| *d <= to)
        .find(|d| client.zip_file_name(*d).ok().as_ref() == Some(first));
    Err(fail(
        "keep",
        day,
        format!(
            "kept file(s) {} failed the re-check and were left as they are; the day is missing",
            files.join(", ")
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
