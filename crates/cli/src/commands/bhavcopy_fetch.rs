//! Library for the 11b `fetch-bhavcopy` command (HUMAN-ONLY once wired; no command exists yet).
//! Download the official bhavcopy zips for a date range and keep each one byte for byte at
//! `<data_dir>/bhavcopy/<yyyy>/<exchange file name>`.
//!
//! Only the 11a2 client downloads. A day already kept is read from disk, never fetched again and
//! never overwritten; a kept file that no longer checks out is reported and left alone. The
//! first failing day stops the run and names the step and the date; nothing falls back to an
//! earlier day.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use bazaar_core::calendar::MarketCalendar;
use bazaar_core::config::{self, CalendarConfig};
use bazaar_core::segment::Segment;
use bazaar_data::bhavcopy::BhavcopyClient;
use chrono::NaiveDate;

use super::ensure_data_dir;

/// Folder of kept files inside the data directory.
const KEPT_DIR: &str = "bhavcopy";

/// How many temp names `keep` tries before giving up.
const TMP_TRIES: u32 = 8;

/// What one run did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FetchReport {
    pub downloaded: Vec<NaiveDate>,
    pub from_disk: Vec<NaiveDate>,
    /// Kept files that failed the re-check: left as they are, the day counts as missing.
    pub refused_kept: Vec<PathBuf>,
}

/// A failed run: the step (`arguments`, `config`, `download`, `keep`), the day and the reason.
#[derive(Debug, thiserror::Error)]
#[error("{step} step failed{}: {reason}", date.map_or_else(String::new, |d| format!(" for {d}")))]
pub struct FetchError {
    step: &'static str,
    date: Option<NaiveDate>,
    reason: String,
}

impl FetchError {
    /// Which step failed.
    pub fn step(&self) -> &'static str {
        self.step
    }
}

#[allow(clippy::needless_pass_by_value)] // callers hand over errors and text alike
fn fail(step: &'static str, date: Option<NaiveDate>, reason: impl ToString) -> FetchError {
    FetchError {
        step,
        date,
        reason: reason.to_string(),
    }
}

/// Fetch every missing trading day in `from..=to`.
pub async fn bhavcopy_fetch(
    client: &BhavcopyClient,
    config_dir: &Path,
    data_dir: &Path,
    from: NaiveDate,
    to: NaiveDate,
) -> Result<FetchReport, FetchError> {
    if from > to {
        return Err(fail("arguments", None, "--from is after --to"));
    }
    let cfg: CalendarConfig =
        config::load(config_dir).map_err(|_| fail("config", None, "calendar unreadable"))?;
    if cfg.placeholder {
        return Err(fail("config", None, "calendar is a placeholder"));
    }
    let calendar = MarketCalendar::from_config(&cfg);
    let mut report = FetchReport::default();
    let mut day = from;
    loop {
        let trading = calendar
            .is_trading_day(day, Segment::Equity)
            .map_err(|_| fail("config", Some(day), "day outside the calendar"))?;
        if trading {
            fetch_day(client, data_dir, day, &mut report).await?;
        }
        if day >= to {
            return Ok(report);
        }
        day = day
            .succ_opt()
            .ok_or_else(|| fail("arguments", None, "date out of range"))?;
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
    // Anything at the real name (file, symlink, folder) is "kept": never replaced.
    if fs::symlink_metadata(&real).is_ok() {
        match read_kept(&real, client.max_download_bytes()) {
            Some(bytes) if client.check_zip(day, &bytes).is_ok() => report.from_disk.push(day),
            _ => report.refused_kept.push(real),
        }
        return Ok(());
    }
    // The address was refused above (host, https, login) before any folder is made.
    check_year_dir(data_dir, day)?;
    let zip = client
        .download_zip(day)
        .await
        .map_err(|e| fail("download", Some(day), e))?;
    keep(&real, &zip).map_err(|e| fail("keep", Some(day), e))?;
    report.downloaded.push(day);
    Ok(())
}

fn kept_path(data_dir: &Path, day: NaiveDate, name: &str) -> PathBuf {
    data_dir
        .join(KEPT_DIR)
        .join(day.format("%Y").to_string())
        .join(name)
}

/// The bytes of a kept regular file, or `None` when it is no file, unreadable or over `limit`
/// (the download cap `nse.max_download_bytes`).
fn read_kept(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    let mut buf = Vec::new();
    OpenOptions::new()
        .read(true)
        .open(path)
        .ok()?
        .take(limit)
        .read_to_end(&mut buf)
        .ok()?;
    Some(buf)
}

/// The year folder must be a real folder (made if missing), never a symlink: the path rule.
fn check_year_dir(data_dir: &Path, day: NaiveDate) -> Result<(), FetchError> {
    let root = data_dir.join(KEPT_DIR);
    let year = root.join(day.format("%Y").to_string());
    let plain = |dir: &Path| fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir());
    // A symlinked folder is refused before anything is created under it.
    if [&root, &year]
        .iter()
        .any(|d| fs::symlink_metadata(d).is_ok_and(|m| m.file_type().is_symlink() || !m.is_dir()))
    {
        return Err(fail(
            "keep",
            Some(day),
            "path rule: kept folder is not a plain folder",
        ));
    }
    ensure_data_dir(&year).map_err(|_| fail("keep", Some(day), "path rule: folder unavailable"))?;
    if plain(&root) && plain(&year) {
        Ok(())
    } else {
        Err(fail(
            "keep",
            Some(day),
            "path rule: kept folder is not a plain folder",
        ))
    }
}

/// Write a temp file next to `real` (`<real>.tmp`, or `<real>.1.tmp` and so on when one is
/// already there: a stray file is never overwritten or removed), then link it to the real name,
/// which fails if anything is there, and remove our temp file. No file under the real name
/// unless whole.
fn keep(real: &Path, bytes: &[u8]) -> Result<(), String> {
    let (tmp, mut file) = (0..TMP_TRIES)
        .find_map(|n| {
            let mut name = real.as_os_str().to_owned();
            if n > 0 {
                name.push(format!(".{n}"));
            }
            name.push(".tmp");
            let tmp = PathBuf::from(name);
            match OpenOptions::new().write(true).create_new(true).open(&tmp) {
                Ok(f) => Some(Ok((tmp, f))),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
                Err(_) => Some(Err(())),
            }
        })
        .and_then(Result::ok)
        .ok_or_else(|| "the temp file cannot be created".to_owned())?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let linked = written
        .map_err(|_| "the file could not be written".to_owned())
        .and_then(|()| {
            fs::hard_link(&tmp, real).map_err(|_| "the file name is already taken".to_owned())
        });
    match (linked, fs::remove_file(&tmp)) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(e), Ok(())) => Err(e),
        (Ok(()), Err(_)) => Err("the temp file could not be removed".to_owned()),
        (Err(e), Err(_)) => Err(format!("{e}; the temp file could not be removed")),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::keep;

    #[test]
    fn keep_refuses_existing_target() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("kept.zip");
        std::fs::write(&real, b"already here").unwrap();

        let err = keep(&real, b"new bytes").unwrap_err();

        assert!(err.contains("already taken"), "names the rule: {err}");
        assert_eq!(
            std::fs::read(&real).unwrap(),
            b"already here",
            "never replaced"
        );
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, ["kept.zip"], "our temp file is removed");
    }

    #[test]
    fn keep_uses_the_next_temp_name_and_gives_up_after_the_last() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("kept.zip");
        let stray = |n: u32| {
            let name = if n == 0 {
                "kept.zip.tmp".to_owned()
            } else {
                format!("kept.zip.{n}.tmp")
            };
            dir.path().join(name)
        };
        for n in 0..super::TMP_TRIES - 1 {
            std::fs::write(stray(n), b"stray").unwrap();
        }
        // One name left: it is used, then removed; the strays stay.
        keep(&real, b"new bytes").unwrap();
        assert_eq!(std::fs::read(&real).unwrap(), b"new bytes");
        std::fs::remove_file(&real).unwrap();
        // Every name taken: refused, nothing at the real name, strays untouched.
        std::fs::write(stray(super::TMP_TRIES - 1), b"stray").unwrap();
        let err = keep(&real, b"new bytes").unwrap_err();
        assert!(err.contains("temp file cannot be created"), "{err}");
        assert!(!real.exists());
        for n in 0..super::TMP_TRIES {
            assert_eq!(std::fs::read(stray(n)).unwrap(), b"stray");
        }
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            super::TMP_TRIES as usize
        );
    }

    #[test]
    fn read_kept_refuses_a_file_over_the_download_cap() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kept.zip");
        std::fs::write(&path, [0_u8; 10]).unwrap();
        assert_eq!(super::read_kept(&path, 10).unwrap().len(), 10);
        assert!(super::read_kept(&path, 9).is_none());
    }

    #[test]
    fn keep_writes_whole_file_when_name_is_free() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("kept.zip");
        keep(&real, b"new bytes").unwrap();
        assert_eq!(std::fs::read(&real).unwrap(), b"new bytes");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}
