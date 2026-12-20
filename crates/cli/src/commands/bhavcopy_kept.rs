//! Store for the bhavcopy zips kept byte for byte at `<data_dir>/bhavcopy/<yyyy>/<file name>`.
//! Part of the 11b `fetch-bhavcopy` library. `newest_kept_bhavcopy_date` reads kept files back
//! and re-checks them to date the newest good day. A file at the real name is never replaced or
//! removed.

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use bazaar_data::bhavcopy::BhavcopyClient;
use chrono::NaiveDate;

use super::ensure_data_dir;

/// Folder of kept files inside the data directory.
pub const KEPT_DIR: &str = "bhavcopy";

/// How many temp names `keep` tries before giving up.
pub const TMP_TRIES: u32 = 8;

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

    /// The same error with `note` added to the reason, when it failed `step` on `day`.
    pub(crate) fn with_note(mut self, step: &str, day: NaiveDate, note: &str) -> Self {
        if self.step == step && self.date == Some(day) {
            self.reason = format!("{}; {note}", self.reason);
        }
        self
    }
}

#[allow(clippy::needless_pass_by_value)] // callers hand over errors and text alike
pub(crate) fn fail(
    step: &'static str,
    date: Option<NaiveDate>,
    reason: impl ToString,
) -> FetchError {
    FetchError {
        step,
        date,
        reason: reason.to_string(),
    }
}

pub fn kept_path(data_dir: &Path, day: NaiveDate, name: &str) -> PathBuf {
    data_dir
        .join(KEPT_DIR)
        .join(day.format("%Y").to_string())
        .join(name)
}

/// The bytes of a kept regular file, or `None` when it is no file, unreadable or over `limit`
/// (the download cap `nse.max_download_bytes`). Opened without following a symlink or waiting
/// on a pipe; the kind and size are read from the opened handle, not the path.
pub fn read_kept(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let file = bazaar_data::nofollow::open_nofollow(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    let mut buf = Vec::new();
    file.take(limit).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// Read-only path rule: `bhavcopy` and `bhavcopy/<yyyy>` must each be absent or a plain folder,
/// never a symlink or a file. Creates nothing.
pub fn check_kept_path_rule(data_dir: &Path, day: NaiveDate) -> Result<(), FetchError> {
    let root = data_dir.join(KEPT_DIR);
    let year = root.join(day.format("%Y").to_string());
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
    Ok(())
}

/// The year folder must be a real folder (made if missing), never a symlink: the path rule.
pub fn check_year_dir(data_dir: &Path, day: NaiveDate) -> Result<(), FetchError> {
    let root = data_dir.join(KEPT_DIR);
    let year = root.join(day.format("%Y").to_string());
    let plain = |dir: &Path| fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir());
    // A symlinked folder is refused before anything is created under it.
    check_kept_path_rule(data_dir, day)?;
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
pub fn keep(real: &Path, bytes: &[u8]) -> Result<(), String> {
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

/// The newest day with a good kept file. A day counts only when its file is a regular file in
/// its own plain year folder, is named exactly as the exchange names that day's zip, is not
/// after `today`, and still passes the re-check that `bhavcopy_fetch` applies (so a damaged,
/// future-dated or foreign-named file never makes prices look fresher). Year folders that are
/// symlinks or not plain 4-digit names are skipped; a folder that cannot be listed is an error.
///
/// # Errors
/// A [`FetchError`] when `bhavcopy` or a year folder cannot be listed, or `bhavcopy` is a symlink.
pub fn newest_kept_bhavcopy_date(
    data_dir: &Path,
    client: &BhavcopyClient,
    today: NaiveDate,
) -> Result<Option<NaiveDate>, FetchError> {
    let unreadable = || {
        fail(
            "keep",
            None,
            "path rule: the kept folder could not be listed",
        )
    };
    let root = data_dir.join(KEPT_DIR);
    let plain = |p: &Path| fs::symlink_metadata(p).map(|m| m.is_dir());
    match plain(&root) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(true) => {}
        _ => return Err(unreadable()),
    }
    let mut days = Vec::new();
    for year in fs::read_dir(&root).map_err(|_| unreadable())? {
        let year = year.map_err(|_| unreadable())?;
        let folder = year.file_name().to_string_lossy().into_owned();
        if folder.len() != 4 || !folder.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if !plain(&year.path()).map_err(|_| unreadable())? {
            continue;
        }
        for file in fs::read_dir(year.path()).map_err(|_| unreadable())? {
            let file = file.map_err(|_| unreadable())?;
            let name = file.file_name().to_string_lossy().into_owned();
            let regular = file.metadata().map_err(|_| unreadable())?.is_file();
            let day = name_date(&name)
                .filter(|d| d.format("%Y").to_string() == folder && *d <= today && regular);
            days.extend(day.filter(|d| client.zip_file_name(*d).is_ok_and(|n| n == name)));
        }
    }
    days.sort_unstable_by(|a, b| b.cmp(a));
    Ok(days.into_iter().find(|d| {
        client.zip_file_name(*d).is_ok_and(|name| {
            read_kept(&kept_path(data_dir, *d, &name), client.max_download_bytes())
                .is_some_and(|bytes| client.check_zip(*d, &bytes).is_ok())
        })
    }))
}

/// The `yyyymmdd` date inside a kept `.zip` name, if the name has one.
fn name_date(name: &str) -> Option<NaiveDate> {
    let stem = name.strip_suffix(".zip")?;
    let digits = stem
        .split(|c: char| !c.is_ascii_digit())
        .find(|run| run.len() == 8)?;
    NaiveDate::parse_from_str(digits, "%Y%m%d").ok()
}

#[cfg(test)]
mod tests;
