//! `bhavcopy_fetch`: download a range of trading days into `<data_dir>/bhavcopy/<yyyy>/`.
//!
//! Days come from the config calendar, oldest first. The first failure stops the run with an
//! error naming the day; a day kept earlier stays, nothing later is asked for. A file already at a
//! day's real name is read (bounded by the download cap) and re-checked: good means `from_disk`,
//! bad means `refused_kept`; it is never replaced and the day is not fetched again.

use std::fs;
use std::path::Path;

use bazaar_core::calendar::MarketCalendar;
use bazaar_core::config::{self, CalendarConfig};
use bazaar_core::segment::Segment;
use bazaar_data::bhavcopy::BhavcopyClient;
use chrono::NaiveDate;

use super::bhavcopy_kept::{
    FetchError, FetchReport, check_kept_path_rule, check_year_dir, fail, keep, kept_path, read_kept,
};

/// Trading days of `from..=to` per `calendar.toml` in `config_dir`; a bad range, a missing or
/// placeholder calendar or a year it does not cover is refused before any request.
fn trading_days(
    config_dir: &Path,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<Vec<NaiveDate>, FetchError> {
    if from > to {
        return Err(fail("arguments", None, "from is after to"));
    }
    let cfg: CalendarConfig = config::load(config_dir)
        .map_err(|_| fail("config", None, "calendar.toml could not be loaded"))?;
    if cfg.placeholder {
        return Err(fail("config", None, "calendar.toml is a placeholder"));
    }
    let calendar = MarketCalendar::from_config(&cfg);
    let mut days = Vec::new();
    for d in from.iter_days().take_while(|d| *d <= to) {
        let open = calendar
            .is_trading_day(d, Segment::Equity)
            .map_err(|e| fail("config", Some(d), e))?;
        if open {
            days.push(d);
        }
    }
    Ok(days)
}

/// Download every trading day of `from..=to` and keep each zip as the exchange sent it.
///
/// # Errors
/// A [`FetchError`] naming the step and day of the first failure.
pub async fn bhavcopy_fetch(
    client: &BhavcopyClient,
    config_dir: &Path,
    data_dir: &Path,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<FetchReport, FetchError> {
    let days = trading_days(config_dir, from, to)?;
    let mut report = FetchReport::default();
    for day in days {
        fetch_day(client, data_dir, day, &mut report).await?;
    }
    Ok(report)
}

/// Whether anything is at `real`; a path that cannot be checked fails closed with the reason.
fn name_taken(real: &Path, day: NaiveDate) -> Result<bool, FetchError> {
    use std::io::ErrorKind;
    match fs::symlink_metadata(real) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) if e.kind() == ErrorKind::NotADirectory => Err(fail(
            "keep",
            Some(day),
            "path rule: kept folder is not a plain folder",
        )),
        Err(_) => Err(fail(
            "keep",
            Some(day),
            "path rule: the kept name could not be checked",
        )),
        Ok(_) => Ok(true),
    }
}

async fn fetch_day(
    client: &BhavcopyClient,
    data_dir: &Path,
    day: NaiveDate,
    report: &mut FetchReport,
) -> Result<(), FetchError> {
    let name = client
        .zip_file_name(day)
        .map_err(|e| fail("download", Some(day), e))?;
    let real = kept_path(data_dir, day, &name);
    // Anything at the real name (file, folder, symlink, even a dangling one) is "kept": never
    // replaced or removed; one that fails the re-check counts as missing, not done.
    // Read-only path rule first: a symlinked or non-folder `bhavcopy` or year folder is refused
    // before any kept file under it is read.
    check_kept_path_rule(data_dir, day)?;
    if name_taken(&real, day)? {
        match read_kept(&real, client.max_download_bytes()) {
            Some(bytes) if client.check_zip(day, &bytes).is_ok() => report.from_disk.push(day),
            _ => report.refused_kept.push(real),
        }
        return Ok(());
    }
    let bytes = client
        .download_zip(day)
        .await
        .map_err(|e| fail("download", Some(day), e))?;
    check_year_dir(data_dir, day)?;
    keep(&real, &bytes).map_err(|e| fail("keep", Some(day), e))?;
    report.downloaded.push(day);
    Ok(())
}

#[cfg(test)]
mod tests;
