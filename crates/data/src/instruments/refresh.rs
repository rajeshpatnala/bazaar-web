//! Download the Kite instrument list, check it whole, and replace the master with a dated
//! snapshot. Any doubt (bad download, bad gzip, bad row, empty file, store refusal) keeps the
//! old master: nothing is written until every check has passed.

use std::fmt;
use std::io::Read;

use bazaar_core::clock::Clock;
use bazaar_core::ports::{InstrumentRepo, RepoError, SAME_DAY_REASON};
use chrono::{NaiveDate, NaiveTime};
use flate2::bufread::GzDecoder;
use thiserror::Error;

use super::{ParseError, ParseLimits, parse_instruments};
use crate::kite::{KiteClient, KiteCredentials, KiteError};

/// What one successful refresh did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefreshReport {
    /// The IST date (from the `Clock`) the snapshot is filed under.
    pub fetched_on: NaiveDate,
    /// Rows written to the master.
    pub written: u64,
    /// `INDICES` rows left out of the master.
    pub index_rows: u64,
}

impl fmt::Display for RefreshReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} instruments saved for {}; {} index rows, not tradable",
            self.written, self.fetched_on, self.index_rows
        )
    }
}

/// Why a refresh kept the old master. No variant holds a URL, a header or file content.
#[derive(Debug, Error)]
pub enum RefreshError {
    /// The instruments for this IST day are already in (checked before and inside the write).
    #[error("already refreshed on the same day ({0})")]
    SameDay(NaiveDate),
    /// The `Clock` reads before the latest import: a snapshot is never back-dated.
    #[error("clock is before the latest import: fetched_on {today} is earlier than {latest}")]
    ClockBehind { today: NaiveDate, latest: NaiveDate },
    /// Before the configured publish time the dump may still be yesterday's: nothing is
    /// requested and the day is not used up.
    #[error("before_publish: instruments are not ready before {ready} IST (now {now})")]
    BeforePublish { ready: NaiveTime, now: NaiveTime },
    /// The file holds a contract that expired before today: an old dump, never the master.
    #[error("stale_file: {symbol} expired on {expiry}, before today ({today})")]
    StaleFile {
        symbol: String,
        expiry: NaiveDate,
        today: NaiveDate,
    },
    #[error("could not read the latest import date: {0}")]
    Store(RepoError),
    /// The connection failed, or the body was cut short.
    #[error("connection failed or download interrupted, the file may be truncated")]
    Interrupted,
    #[error("download failed: {error}{}", status_hint(.error))]
    Download { error: KiteError },
    #[error("gzip file is truncated")]
    GzipTruncated,
    #[error("gzip file is not valid")]
    GzipInvalid,
    /// Bytes remain after the gzip member ends: not the whole file we expect.
    #[error("gzip file is not valid: trailing data after its end")]
    GzipTrailingBytes,
    #[error("decompressed size exceeds {max} bytes")]
    Decompressed { max: usize },
    #[error("file refused: {0}")]
    Parse(ParseError),
    /// A valid header with no tradable row must never wipe the master.
    #[error("file is empty: no tradable rows")]
    Empty,
    /// The store refused the write; the old master stays.
    #[error("store refused the write: {0}")]
    StoreRefused(&'static str),
    #[error("store write failed: {0}")]
    StoreWrite(RepoError),
}

/// The HTTP status behind errors whose own text does not give it.
fn status_hint(e: &KiteError) -> &'static str {
    match e {
        KiteError::RateLimited => " (status 429)",
        _ => "",
    }
}

fn read_gzip(body: &[u8], max: usize) -> Result<Vec<u8>, RefreshError> {
    if body.is_empty() {
        return Err(RefreshError::GzipInvalid);
    }
    let limit = u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1);
    let mut out = Vec::new();
    // Reading to the end also checks the trailer (CRC and length).
    let mut rest = body;
    GzDecoder::new(&mut rest)
        .take(limit)
        .read_to_end(&mut out)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::UnexpectedEof => RefreshError::GzipTruncated,
            _ => RefreshError::GzipInvalid,
        })?;
    if out.len() > max {
        return Err(RefreshError::Decompressed { max });
    }
    if !rest.is_empty() {
        return Err(RefreshError::GzipTrailingBytes);
    }
    Ok(out)
}

/// Download `GET /instruments`, check the file whole, and replace the master through
/// `upsert_instruments_new_day`, filed under today's IST date.
///
/// # Errors
/// [`RefreshError`]; on any error the old master and snapshots are untouched.
pub async fn refresh_instruments(
    client: &KiteClient,
    credentials: KiteCredentials<'_>,
    repo: &impl InstrumentRepo,
    clock: &dyn Clock,
    limits: &ParseLimits,
) -> Result<RefreshReport, RefreshError> {
    let now_ist = clock.now_ist();
    let today = now_ist.date_naive();
    let (now, ready) = (now_ist.time(), client.instruments_ready_after());
    if now < ready {
        return Err(RefreshError::BeforePublish { ready, now });
    }
    match repo.last_fetched_on().await.map_err(RefreshError::Store)? {
        Some(latest) if latest > today => {
            return Err(RefreshError::ClockBehind { today, latest });
        }
        Some(latest) if latest == today => return Err(RefreshError::SameDay(today)),
        _ => {}
    }
    let body = client
        .get_gzip_bytes("/instruments", credentials)
        .await
        .map_err(|e| match e {
            KiteError::Transport => RefreshError::Interrupted,
            error => RefreshError::Download { error },
        })?;
    let csv = read_gzip(&body, limits.max_bytes)?;
    let parsed = parse_instruments(&csv, limits).map_err(RefreshError::Parse)?;
    if parsed.instruments.is_empty() {
        return Err(RefreshError::Empty);
    }
    // One expired contract means the whole file is an old dump: refuse it all. This backs up the
    // publish-time check and does not prove freshness alone: a dump with no expired contract passes.
    if let Some((i, expiry)) = parsed
        .instruments
        .iter()
        .find_map(|i| i.expiry.filter(|e| *e < today).map(|e| (i, e)))
    {
        return Err(RefreshError::StaleFile {
            symbol: i.tradingsymbol.clone(),
            expiry,
            today,
        });
    }
    let summary = repo
        .upsert_instruments_new_day(&parsed.instruments, today)
        .await
        .map_err(|e| match e {
            RepoError::InvalidArgument(SAME_DAY_REASON) => RefreshError::SameDay(today),
            RepoError::InvalidArgument(why) => RefreshError::StoreRefused(why),
            other => RefreshError::StoreWrite(other),
        })?;
    Ok(RefreshReport {
        fetched_on: today,
        written: summary.written,
        index_rows: parsed.index_rows,
    })
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::GzEncoder;

    use super::*;

    fn gz(text: &str) -> Vec<u8> {
        let mut e = GzEncoder::new(Vec::new(), Compression::default());
        e.write_all(text.as_bytes()).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn ac91_trailing_bytes_after_the_gzip_member_are_refused() {
        let whole = gz("a,b\n1,2\n");
        assert_eq!(read_gzip(&whole, 1024).unwrap(), b"a,b\n1,2\n");
        let mut junk = whole.clone();
        junk.extend_from_slice(b"junk");
        assert!(matches!(
            read_gzip(&junk, 1024),
            Err(RefreshError::GzipTrailingBytes)
        ));
        let mut second = whole;
        second.extend_from_slice(&gz("3,4\n"));
        assert!(matches!(
            read_gzip(&second, 1024),
            Err(RefreshError::GzipTrailingBytes)
        ));
    }
}
