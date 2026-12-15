//! `bhavcopy_fetch`: download a range of trading days into `<data_dir>/bhavcopy/<yyyy>/`.
//!
//! Days come from the config calendar, oldest first. The first failure stops the run with an
//! error naming the day; a day kept earlier stays, nothing later is asked for. Anything already at
//! a day's real name fails closed (step `keep`) until the re-check read lands in a later slice.

use std::fs;
use std::path::Path;

use bazaar_core::calendar::MarketCalendar;
use bazaar_core::config::{self, CalendarConfig};
use bazaar_core::segment::Segment;
use bazaar_data::bhavcopy::BhavcopyClient;
use chrono::NaiveDate;

use super::bhavcopy_kept::{FetchError, FetchReport, check_year_dir, fail, keep, kept_path};

const KEPT: &str = "a file is already kept under this name";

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
        fetch_day(client, data_dir, day).await?;
        report.downloaded.push(day);
    }
    Ok(report)
}

/// Fails closed unless nothing is at `real`; the reason says which case it is.
fn check_name_free(real: &Path, day: NaiveDate) -> Result<(), FetchError> {
    use std::io::ErrorKind;
    match fs::symlink_metadata(real) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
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
        Ok(_) => Err(fail("keep", Some(day), KEPT)),
    }
}

async fn fetch_day(
    client: &BhavcopyClient,
    data_dir: &Path,
    day: NaiveDate,
) -> Result<(), FetchError> {
    let name = client
        .zip_file_name(day)
        .map_err(|e| fail("download", Some(day), e))?;
    let real = kept_path(data_dir, day, &name);
    // Anything at the real name (file, folder, symlink, even a dangling one) is never read,
    // replaced or counted as done.
    check_name_free(&real, day)?;
    let bytes = client
        .download_zip(day)
        .await
        .map_err(|e| fail("download", Some(day), e))?;
    check_year_dir(data_dir, day)?;
    keep(&real, &bytes).map_err(|e| fail("keep", Some(day), e))
}

#[cfg(test)]
mod tests;
