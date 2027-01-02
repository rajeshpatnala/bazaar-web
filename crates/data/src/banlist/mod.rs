//! The NSE F&O ban list: download one trade date's file and read it strictly.
//!
//! Nothing is stored or written here and nothing calls this yet. The whole typed list comes
//! back or an error does: a missing, stale, wrong-day or malformed list is never an empty list.
//! An error carries no cell value. The file format is unconfirmed (O13).

mod parse;

use bazaar_core::config::NseSection;
use chrono::{DateTime, Duration, NaiveDate};
use chrono_tz::{Asia::Kolkata, Tz};
use reqwest::Url;

use crate::nse_archive::{self, ArchiveError};

pub use parse::{BanListFile, MAX_FIELD_LEN, MAX_ROWS, parse_banlist};

/// Why a day's ban list was refused. `line` counts file lines, header = 1.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BanListError {
    #[error("ban list address refused: {reason}")]
    DisallowedUrl { reason: &'static str },
    #[error("ban list for {date} is not published (yet)")]
    NotPublished { date: NaiveDate },
    #[error("ban list server answered with status {0}")]
    Status(u16),
    #[error("ban list download is larger than {max} bytes")]
    DownloadTooLarge { max: u64 },
    #[error("ban list download took longer than {secs} seconds")]
    Timeout { secs: u32 },
    #[error("ban list download failed: {reason}")]
    Transport { reason: &'static str },
    #[error("ban list is for {found}, not {asked}")]
    DateMismatch { asked: NaiveDate, found: NaiveDate },
    #[error("ban list is empty")]
    EmptyBody,
    #[error("ban list header on line {line} is not the known shape")]
    BadHeader { line: u64 },
    #[error("ban list line {line} has a bad row number")]
    BadRowNumber { line: u64 },
    #[error("ban list line {line} repeats a symbol")]
    DuplicateSymbol { line: u64 },
    #[error("ban list line {line} has a bad symbol")]
    BadSymbol { line: u64 },
    #[error("ban list line {line} has a field longer than {MAX_FIELD_LEN} bytes")]
    FieldTooLong { line: u64 },
    #[error("ban list ends on line {line} without a line ending (cut short)")]
    Truncated { line: u64 },
    #[error("ban list has more than {MAX_ROWS} rows")]
    TooManyRows,
}

/// The file's address: the `data.toml` template with the date (`ddmmyyyy`) filled in, checked
/// by the shared address check.
pub fn banlist_url(config: &NseSection, date: NaiveDate) -> Result<Url, BanListError> {
    build_url(config, date, false)
}

fn build_url(config: &NseSection, date: NaiveDate, loopback: bool) -> Result<Url, BanListError> {
    let text = config
        .banlist_url_template
        .replace("{ddmmyyyy}", &date.format("%d%m%Y").to_string());
    nse_archive::checked_url(config, &text, loopback).map_err(|e| archive_error(&e, date))
}

/// The archive's refusals as this file's errors; a 404 is "not published" for `date`.
fn archive_error(e: &ArchiveError, date: NaiveDate) -> BanListError {
    match *e {
        ArchiveError::DisallowedUrl { reason } => BanListError::DisallowedUrl { reason },
        ArchiveError::NotFound => BanListError::NotPublished { date },
        ArchiveError::Status(s) => BanListError::Status(s),
        ArchiveError::DownloadTooLarge { max } => BanListError::DownloadTooLarge { max },
        ArchiveError::Timeout { secs } => BanListError::Timeout { secs },
        ArchiveError::Transport { reason } => BanListError::Transport { reason },
    }
}

/// Fetches one day's file: one plain request, no redirect, no retry, no disk.
#[derive(Debug)]
pub struct BanListClient {
    http: reqwest::Client,
    config: NseSection,
    loopback: bool,
}

impl BanListClient {
    pub fn new(config: &NseSection) -> Result<Self, BanListError> {
        Self::build(config, false)
    }

    /// Test door: allows http and a port, for a mock server on 127.0.0.1.
    #[cfg(test)]
    pub(crate) fn for_loopback_test(config: &NseSection) -> Result<Self, BanListError> {
        Self::build(config, true)
    }

    fn build(config: &NseSection, loopback: bool) -> Result<Self, BanListError> {
        let http =
            nse_archive::http_client(config, loopback).map_err(|_| BanListError::Transport {
                reason: "http client could not be built",
            })?;
        Ok(Self {
            http,
            config: config.clone(),
            loopback,
        })
    }

    /// The whole list for exactly `date`, or an error and no symbols. 404 is `NotPublished`.
    pub async fn download(&self, date: NaiveDate) -> Result<BanListFile, BanListError> {
        let url = build_url(&self.config, date, self.loopback)?;
        let body = nse_archive::fetch_bounded(&self.http, &self.config, url)
            .await
            .map_err(|e| archive_error(&e, date))?;
        parse_banlist(&body, date)
    }
}

/// Why a list may not be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BanListUnavailable {
    /// The fetch or the parse failed; the error names the rule and holds no cell value.
    Failed(BanListError),
    /// The list is for another day than today (IST).
    OtherDate { list: NaiveDate, today: NaiveDate },
    /// The fetch time is after now.
    FetchedInFuture,
    /// The fetch is older than the allowed age.
    Stale { max_age_hours: u32 },
}

/// What a consumer may rely on. An empty `Available` list is a real "nobody banned".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BanListRead {
    Available {
        trade_date: NaiveDate,
        symbols: Vec<String>,
        fetched_at: DateTime<Tz>,
    },
    Unavailable {
        reason: BanListUnavailable,
    },
}

/// Only a list for today's IST date, fetched no later than now and at most `max_age_hours`
/// ago (exactly at the limit counts), is `Available`. `now` is passed in.
pub fn ban_list_read(
    result: Result<(BanListFile, DateTime<Tz>), BanListError>,
    now: DateTime<Tz>,
    max_age_hours: u32,
) -> BanListRead {
    let unavailable = |reason| BanListRead::Unavailable { reason };
    let (file, fetched_at) = match result {
        Ok(ok) => ok,
        Err(e) => return unavailable(BanListUnavailable::Failed(e)),
    };
    let today = now.with_timezone(&Kolkata).date_naive();
    if file.trade_date != today {
        return unavailable(BanListUnavailable::OtherDate {
            list: file.trade_date,
            today,
        });
    }
    if fetched_at > now {
        return unavailable(BanListUnavailable::FetchedInFuture);
    }
    if now - fetched_at > Duration::hours(i64::from(max_age_hours)) {
        return unavailable(BanListUnavailable::Stale { max_age_hours });
    }
    BanListRead::Available {
        trade_date: file.trade_date,
        symbols: file.symbols,
        fetched_at,
    }
}

#[cfg(test)]
#[path = "tests/parse.rs"]
mod parse_tests;

#[cfg(test)]
#[path = "tests/download.rs"]
mod acceptance;

#[cfg(test)]
#[path = "tests/shape.rs"]
mod shape_tests;
