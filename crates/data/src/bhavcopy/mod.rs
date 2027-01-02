//! The official NSE cash-market bhavcopy: download one trading day's zip and parse its CSV.
//!
//! The whole typed file comes back or an error does; nothing is stored or written here. Prices
//! are raw (not adjusted for corporate actions). An error carries no cell value; the only file
//! text is an unknown column's name, escaped and cut short.

mod parse;

use bazaar_core::config::NseSection;
use chrono::NaiveDate;
use reqwest::Url;

use crate::nse_archive::{self, ArchiveError};

pub use parse::{
    BhavRow, MAX_BYTES, MAX_FIELD_LEN, MAX_PRICE_DIGITS, MAX_ROWS, MAX_UNZIPPED_BYTES,
    parse_bhavcopy, unzip_bhavcopy,
};

/// Why a day's bhavcopy was refused. `line` counts file lines, header = 1.
#[derive(Debug, thiserror::Error)]
pub enum BhavcopyError {
    #[error("bhavcopy has an unknown column: {0}")]
    UnknownColumn(String),
    #[error("bhavcopy is missing the column {0}")]
    MissingColumn(&'static str),
    #[error("bhavcopy repeats the column {0}")]
    DuplicateColumn(&'static str),
    #[error("bhavcopy line {line} is dated {found}, not {asked}")]
    DateMismatch {
        line: u64,
        asked: NaiveDate,
        found: NaiveDate,
    },
    #[error("bhavcopy line {line} has a bad value in {column}")]
    BadRow { line: u64, column: &'static str },
    #[error("bhavcopy line {line} repeats a symbol and series")]
    DuplicateRow { line: u64 },
    #[error("bhavcopy line {line} has a field longer than {MAX_FIELD_LEN} bytes")]
    FieldTooLong { line: u64 },
    #[error("bhavcopy has more than {MAX_ROWS} rows")]
    TooManyRows,
    #[error("bhavcopy is larger than {MAX_BYTES} bytes")]
    TooLarge,
    #[error("bhavcopy has no rows")]
    NoRows,
    #[error("bhavcopy address refused: {reason}")]
    DisallowedUrl { reason: &'static str },
    #[error("bhavcopy for {date} is not published (yet)")]
    NotPublished { date: NaiveDate },
    #[error("bhavcopy server answered with status {0}")]
    Status(u16),
    #[error("bhavcopy download is larger than {max} bytes")]
    DownloadTooLarge { max: u64 },
    #[error("bhavcopy download took longer than {secs} seconds")]
    Timeout { secs: u32 },
    #[error("bhavcopy download failed: {reason}")]
    Transport { reason: &'static str },
    #[error("bhavcopy zip refused: {reason}")]
    BadZip { reason: &'static str },
    #[error("bhavcopy zip holds more than {max} entry")]
    TooManyEntries { max: usize },
    #[error("bhavcopy zip entry refused: {reason}")]
    BadEntryName { reason: &'static str },
    #[error("bhavcopy unzips to more than {max} bytes")]
    UncompressedTooLarge { max: u64 },
}

/// The file's address: the `data.toml` template with the date filled in, https, no login, no
/// port, host exactly one of `nse.allowed_hosts`. Nothing else ever builds the address.
pub fn bhavcopy_url(config: &NseSection, date: NaiveDate) -> Result<Url, BhavcopyError> {
    build_url(config, date, false)
}

fn build_url(config: &NseSection, date: NaiveDate, loopback: bool) -> Result<Url, BhavcopyError> {
    let text = config
        .bhavcopy_url_template
        .replace("{yyyymmdd}", &date.format("%Y%m%d").to_string());
    nse_archive::checked_url(config, &text, loopback).map_err(|e| archive_error(&e, date))
}

/// The archive's refusals as this file's errors; a 404 is "not published" for `date`.
fn archive_error(e: &ArchiveError, date: NaiveDate) -> BhavcopyError {
    match *e {
        ArchiveError::DisallowedUrl { reason } => BhavcopyError::DisallowedUrl { reason },
        ArchiveError::NotFound => BhavcopyError::NotPublished { date },
        ArchiveError::Status(s) => BhavcopyError::Status(s),
        ArchiveError::DownloadTooLarge { max } => BhavcopyError::DownloadTooLarge { max },
        ArchiveError::Timeout { secs } => BhavcopyError::Timeout { secs },
        ArchiveError::Transport { reason } => BhavcopyError::Transport { reason },
    }
}

/// Fetches and reads one day's file: one plain request, no redirect, no retry, no disk.
#[derive(Debug)]
pub struct BhavcopyClient {
    http: reqwest::Client,
    config: NseSection,
    loopback: bool,
}

impl BhavcopyClient {
    pub fn new(config: &NseSection) -> Result<Self, BhavcopyError> {
        Self::build(config, false)
    }

    /// Test door: allows http and a port, for a mock server on 127.0.0.1.
    #[cfg(test)]
    pub(crate) fn for_loopback_test(config: &NseSection) -> Result<Self, BhavcopyError> {
        Self::build(config, true)
    }

    /// Test door for other crates' tests (feature `test-util`): http and a port allowed.
    #[cfg(feature = "test-util")]
    pub fn for_loopback(config: &NseSection) -> Result<Self, BhavcopyError> {
        Self::build(config, true)
    }

    /// The size a day file may have (`nse.max_download_bytes`); a kept file is held to it too.
    pub fn max_download_bytes(&self) -> u64 {
        self.config.max_download_bytes
    }

    fn build(config: &NseSection, loopback: bool) -> Result<Self, BhavcopyError> {
        let http =
            nse_archive::http_client(config, loopback).map_err(|_| BhavcopyError::Transport {
                reason: "http client could not be built",
            })?;
        Ok(Self {
            http,
            config: config.clone(),
            loopback,
        })
    }

    /// Every row of `date`'s file, or an error and no rows. An error never falls back to an
    /// earlier day's file: the caller sees the failure for exactly the day it asked for.
    pub async fn download(&self, date: NaiveDate) -> Result<Vec<BhavRow>, BhavcopyError> {
        Ok(self.fetch_checked(date).await?.1)
    }

    /// The same download, but the exchange's zip bytes come back (to be kept as they are), only
    /// after they unzip and parse for exactly `date`.
    pub async fn download_zip(&self, date: NaiveDate) -> Result<Vec<u8>, BhavcopyError> {
        Ok(self.fetch_checked(date).await?.0)
    }

    /// Re-check zip bytes kept earlier: they must unzip and parse for exactly `date`.
    pub fn check_zip(&self, date: NaiveDate, zip: &[u8]) -> Result<(), BhavcopyError> {
        let url = build_url(&self.config, date, self.loopback)?;
        parse_bhavcopy(&unzip_bhavcopy(zip, &entry_name(&url))?, date).map(|_| ())
    }

    /// The file name the exchange gives `date`'s zip, from the address template only.
    pub fn zip_file_name(&self, date: NaiveDate) -> Result<String, BhavcopyError> {
        let url = build_url(&self.config, date, self.loopback)?;
        let name = url.path_segments().and_then(Iterator::last).unwrap_or("");
        let plain = name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'));
        if plain && !name.is_empty() && !name.starts_with('.') {
            Ok(name.to_owned())
        } else {
            Err(BhavcopyError::DisallowedUrl {
                reason: "the file name is not plain",
            })
        }
    }

    async fn fetch_checked(
        &self,
        date: NaiveDate,
    ) -> Result<(Vec<u8>, Vec<BhavRow>), BhavcopyError> {
        let url = build_url(&self.config, date, self.loopback)?;
        let entry = entry_name(&url);
        let zip = self.fetch(url, date).await?;
        let rows = parse_bhavcopy(&unzip_bhavcopy(&zip, &entry)?, date)?;
        Ok((zip, rows))
    }

    async fn fetch(&self, url: Url, date: NaiveDate) -> Result<Vec<u8>, BhavcopyError> {
        nse_archive::fetch_bounded(&self.http, &self.config, url)
            .await
            .map_err(|e| archive_error(&e, date))
    }
}

/// The csv name inside the archive: the address's file name without `.zip`.
fn entry_name(url: &Url) -> String {
    let last = url.path_segments().and_then(Iterator::last).unwrap_or("");
    last.strip_suffix(".zip").unwrap_or(last).to_owned()
}

#[cfg(test)]
#[path = "tests/parse.rs"]
mod parse_tests;

#[cfg(test)]
#[path = "tests/download.rs"]
mod acceptance;

#[cfg(test)]
#[path = "tests/zip_keep.rs"]
mod zip_keep_tests;
