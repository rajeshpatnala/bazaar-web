//! Shared checks for anything fetched from the NSE archive: the address rules, the http client
//! and the bounded download. Moved out of `bhavcopy` unchanged; the bhavcopy client uses it.

use std::time::Duration;

use bazaar_core::config::NseSection;
use reqwest::Url;

/// Why an archive address or download was refused.
#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("address refused: {reason}")]
    DisallowedUrl { reason: &'static str },
    #[error("not found (404)")]
    NotFound,
    #[error("server answered with status {0}")]
    Status(u16),
    #[error("download is larger than {max} bytes")]
    DownloadTooLarge { max: u64 },
    #[error("download took longer than {secs} seconds")]
    Timeout { secs: u32 },
    #[error("download failed: {reason}")]
    Transport { reason: &'static str },
}

/// Parse `text` as an archive address: https, no login, no port, host exactly one of
/// `nse.allowed_hosts`. `loopback` (test doors only) also allows http and a port.
pub(crate) fn checked_url(
    config: &NseSection,
    text: &str,
    loopback: bool,
) -> Result<Url, ArchiveError> {
    let refuse = |reason| ArchiveError::DisallowedUrl { reason };
    let url = Url::parse(text).map_err(|_| refuse("not a web address"))?;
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

/// The http client: timeout, no redirect, no retry, no proxy, no referer, https only.
pub(crate) fn http_client(
    config: &NseSection,
    loopback: bool,
) -> Result<reqwest::Client, ArchiveError> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(config.request_timeout_secs.into()))
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .referer(false)
        .https_only(!loopback)
        .user_agent("bazaar-data")
        .build()
        .map_err(|_| ArchiveError::Transport {
            reason: "http client could not be built",
        })
}

/// One GET, body read in chunks and refused past `nse.max_download_bytes`.
pub(crate) async fn fetch_bounded(
    http: &reqwest::Client,
    config: &NseSection,
    url: Url,
) -> Result<Vec<u8>, ArchiveError> {
    let max = config.max_download_bytes;
    let secs = config.request_timeout_secs;
    let failure = |e: &reqwest::Error| {
        if e.is_timeout() {
            ArchiveError::Timeout { secs }
        } else {
            ArchiveError::Transport {
                reason: "the connection failed",
            }
        }
    };
    let mut response = http.get(url).send().await.map_err(|e| failure(&e))?;
    match response.status().as_u16() {
        200 => {}
        404 => return Err(ArchiveError::NotFound),
        other => return Err(ArchiveError::Status(other)),
    }
    let too_large = ArchiveError::DownloadTooLarge { max };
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
