//! The official NSE cash-market bhavcopy: download one trading day's zip and parse its CSV.
//!
//! The whole typed file comes back or an error does; nothing is stored or written here. Prices
//! are raw (not adjusted for corporate actions). An error carries no cell value; the only file
//! text is an unknown column's name, escaped and cut short.

mod parse;

use std::time::Duration;

use bazaar_core::config::NseSection;
use chrono::NaiveDate;
use reqwest::Url;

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
    let refuse = |reason| BhavcopyError::DisallowedUrl { reason };
    let text = config
        .bhavcopy_url_template
        .replace("{yyyymmdd}", &date.format("%Y%m%d").to_string());
    let url = Url::parse(&text).map_err(|_| refuse("not a web address"))?;
    if url.scheme() != "https" && !(loopback && url.scheme() == "http") {
        return Err(refuse("only https is allowed"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(refuse("a login in the address is not allowed"));
    }
    let host = url.host_str().ok_or_else(|| refuse("no host"))?;
    if !config
        .allowed_hosts
        .iter()
        .any(|h| h.eq_ignore_ascii_case(host))
    {
        return Err(refuse("host is not in nse.allowed_hosts"));
    }
    if url.port().is_some() && !loopback {
        return Err(refuse("a port in the address is not allowed"));
    }
    Ok(url)
}

/// Open a kept file for reading without following a symlink or waiting on a pipe (the caller
/// checks the opened handle is a regular file). Fails closed where that cannot be promised.
pub fn open_nofollow(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(flags.bits().cast_signed())
            .open(path)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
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

    /// The size a day file may have (`nse.max_download_bytes`); a kept file is held to it too.
    pub fn max_download_bytes(&self) -> u64 {
        self.config.max_download_bytes
    }

    fn build(config: &NseSection, loopback: bool) -> Result<Self, BhavcopyError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(config.request_timeout_secs.into()))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .referer(false)
            .https_only(!loopback)
            .user_agent("bazaar-data")
            .build()
            .map_err(|_| BhavcopyError::Transport {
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
        let max = self.config.max_download_bytes;
        let secs = self.config.request_timeout_secs;
        let failure = |e: &reqwest::Error| {
            if e.is_timeout() {
                BhavcopyError::Timeout { secs }
            } else {
                BhavcopyError::Transport {
                    reason: "the connection failed",
                }
            }
        };
        let mut response = self.http.get(url).send().await.map_err(|e| failure(&e))?;
        match response.status().as_u16() {
            200 => {}
            404 => return Err(BhavcopyError::NotPublished { date }),
            other => return Err(BhavcopyError::Status(other)),
        }
        let too_large = BhavcopyError::DownloadTooLarge { max };
        if response.content_length().is_some_and(|n| n > max) {
            return Err(too_large);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| failure(&e))? {
            let total = body.len().saturating_add(chunk.len());
            if u64::try_from(total).map_or(true, |n| n > max) {
                return Err(too_large);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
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
