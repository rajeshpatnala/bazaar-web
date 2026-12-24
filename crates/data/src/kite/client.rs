//! The HTTP base: allowlisted HTTPS `GET` and two fixed `POST`s (login, and the order-margins
//! calculation; neither places an order) only, no redirects, no proxy, a timeout on every call
//! and a cap on every body. Limits and hosts come from `data.toml [kite]`. Every attempt waits for a rate slot from the shared limiter; a failed
//! `GET` is retried only as `retry_decision` allows, at most `max_retries` times (the
//! reqwest-level retry stays off). A retry refused by a full queue returns the error of the
//! attempt before it, so `Busy` means nothing was sent.
//!
//! Worst case for one call: `max_retries + 1` attempts, each a queue wait (up to
//! `max_queued_requests / default_per_sec` seconds, about 6 s as shipped; historical calls use
//! `historical_per_sec`, about 21 s) plus `request_timeout_secs`, and between attempts a backoff
//! of up to `retry_max_ms`. As shipped that is about 130 s, or 190 s for a historical call.
//! Quote reads have their own lane, and `KiteQuotes` cuts each one off after
//! `request_timeout_secs`.

use std::sync::Arc;
use std::time::Duration;

use bazaar_core::config::KiteSection;
use bazaar_core::secret::Secret;
use chrono::NaiveTime;
use reqwest::header::{
    ACCEPT_ENCODING, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, RETRY_AFTER,
};
use reqwest::{Method, RequestBuilder, Url, redirect, retry};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::limiter::{Bucket, Limiter};
use super::retry::{Backoff, category, parse_retry_after, retry_decision};
use super::{ApiErrorType, KiteError};

/// The credential goes only to hosts under this domain. Not in config, so config cannot widen it.
const API_DOMAIN_SUFFIX: &str = ".kite.trade";

/// What a signed-in call sends. The caller checks token expiry. `Debug` is redacted.
#[derive(Debug, Clone, Copy)]
pub struct KiteCredentials<'a> {
    pub api_key: &'a Secret,
    pub access_token: &'a Secret,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Scheme {
    Https,
    /// Plain HTTP to a mock server on 127.0.0.1; does not exist outside this crate's tests.
    #[cfg(any(test, feature = "test-util"))]
    LoopbackHttp,
}

/// Clones share one connection pool and one rate budget.
#[derive(Debug, Clone)]
pub struct KiteClient {
    http: reqwest::Client,
    base: Url,
    allowed_hosts: Vec<String>,
    scheme: Scheme,
    max_bytes: u64,
    instruments_ready_after: NaiveTime,
    limiter: Arc<Limiter>,
    backoff: Backoff,
}

#[derive(Deserialize)]
struct Head {
    status: Option<String>,
    error_type: Option<String>,
}

#[derive(Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct Envelope<T> {
    /// A missing key is an error even for an `Option`; only an explicit `null` is `None`.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    data: T,
}

impl KiteClient {
    /// A production client for `[kite]`. HTTPS only.
    pub fn new(config: &KiteSection) -> Result<Self, KiteError> {
        Self::build(config, Scheme::Https)
    }

    /// Test door for other crates' tests (feature `test-util`, never default): plain HTTP to a
    /// mock server on 127.0.0.1.
    ///
    /// # Errors
    /// As [`Self::new`].
    #[cfg(feature = "test-util")]
    pub fn for_loopback(config: &KiteSection) -> Result<Self, KiteError> {
        Self::build(config, Scheme::LoopbackHttp)
    }

    pub(super) fn build(config: &KiteSection, scheme: Scheme) -> Result<Self, KiteError> {
        if config.connect_timeout_secs == 0 || config.request_timeout_secs == 0 {
            return Err(KiteError::Config("timeouts must be above zero"));
        }
        if config.max_response_bytes == 0 {
            return Err(KiteError::Config("max_response_bytes must be above zero"));
        }
        let version = HeaderValue::from_str(&config.api_version)
            .map_err(|_| KiteError::Config("api_version is not a header value"))?;
        let mut headers = HeaderMap::new();
        headers.insert("X-Kite-Version", version);
        let http = reqwest::Client::builder()
            .default_headers(headers)
            .timeout(Duration::from_secs(config.request_timeout_secs.into()))
            .connect_timeout(Duration::from_secs(config.connect_timeout_secs.into()))
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .no_proxy()
            .referer(false)
            .https_only(matches!(scheme, Scheme::Https))
            .build()
            .map_err(|_| KiteError::Config("http client could not be built"))?;
        let base = Url::parse(&config.api_base).map_err(|_| KiteError::DisallowedTarget)?;
        let client = Self {
            http,
            base,
            allowed_hosts: config.allowed_hosts.clone(),
            scheme,
            max_bytes: config.max_response_bytes,
            instruments_ready_after: config.instruments_ready_after_ist,
            backoff: Backoff::new(
                config.max_retries,
                config.retry_base_ms,
                config.retry_max_ms,
            ),
            limiter: Limiter::new(
                config.historical_per_sec,
                config.default_per_sec,
                config.quote_per_sec,
                config.max_queued_requests,
            )?,
        };
        client.check_target(&client.base)?;
        if client.base.path() != "/"
            || client.base.query().is_some()
            || client.base.fragment().is_some()
        {
            return Err(KiteError::Config("api_base must end at the host"));
        }
        Ok(client)
    }

    fn check_target(&self, url: &Url) -> Result<(), KiteError> {
        let host = url.host_str().unwrap_or_default();
        let transport_ok = match self.scheme {
            Scheme::Https => {
                url.scheme() == "https" && url.port().is_none() && host.ends_with(API_DOMAIN_SUFFIX)
            }
            #[cfg(any(test, feature = "test-util"))]
            Scheme::LoopbackHttp => url.scheme() == "http" && host == "127.0.0.1",
        };
        let ok = transport_ok
            && url.username().is_empty()
            && url.password().is_none()
            && self.allowed_hosts.iter().any(|h| h == host);
        ok.then_some(()).ok_or(KiteError::DisallowedTarget)
    }

    /// `path` is a plain absolute path; parameters go in `query`, which is encoded.
    fn url(&self, path: &str, query: &[(&str, &str)]) -> Result<Url, KiteError> {
        let plain = path.starts_with('/')
            && !path.contains("//")
            && !path.split('/').any(|part| part == "." || part == "..")
            && path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/-_.".contains(&b));
        if !plain {
            return Err(KiteError::InvalidRequest("path is not a plain path"));
        }
        let mut url = self.base.clone();
        url.set_path(path);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        self.check_target(&url)?;
        Ok(url)
    }

    /// `GET` the body as received (the instruments dump is gzip CSV; the caller unzips with its
    /// own size cap and checks the gzip trailer). Only a 200 is data.
    pub async fn get_bytes(
        &self,
        path: &str,
        query: &[(&str, &str)],
        credentials: KiteCredentials<'_>,
    ) -> Result<Vec<u8>, KiteError> {
        let url = self.url(path, query)?;
        let request = self
            .http
            .get(url)
            .header(AUTHORIZATION, authorization(credentials)?);
        self.send(Bucket::for_path(path), &Method::GET, request)
            .await
    }

    /// Like [`Self::get_bytes`] but asks for `Accept-Encoding: gzip` (the instruments dump); the
    /// body is returned undecoded, the caller unzips it. No other encoding is asked for.
    pub async fn get_gzip_bytes(
        &self,
        path: &str,
        credentials: KiteCredentials<'_>,
    ) -> Result<Vec<u8>, KiteError> {
        let url = self.url(path, &[])?;
        let request = self
            .http
            .get(url)
            .header(AUTHORIZATION, authorization(credentials)?)
            .header(ACCEPT_ENCODING, "gzip");
        self.send(Bucket::for_path(path), &Method::GET, request)
            .await
    }

    /// The IST time of day from which the day's instruments dump may be fetched.
    #[must_use]
    pub const fn instruments_ready_after(&self) -> NaiveTime {
        self.instruments_ready_after
    }

    /// A fixed write: trade a login's `request_token` for an access token. The path is fixed
    /// here, there is no `Authorization` header, and `retry_decision` never repeats a `POST`.
    pub(super) async fn post_session_token<T: DeserializeOwned>(
        &self,
        form: &[(&str, &str)],
    ) -> Result<T, KiteError> {
        let path = "/session/token";
        let url = self.url(path, &[])?;
        // `Url` does the form encoding; the encoded text goes in the body, never in the URL.
        let mut encoder = url.clone();
        encoder.query_pairs_mut().extend_pairs(form);
        let method = Method::POST;
        let request = self
            .http
            .request(method.clone(), url)
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(encoder.query().unwrap_or_default().to_owned());
        let body = self.send(Bucket::for_path(path), &method, request).await?;
        unwrap_envelope(&body)
    }

    /// The other fixed `POST`: the margin these orders would need. A calculation only, nothing
    /// is ordered. Never repeated, since `retry_decision` retries no `POST`.
    pub(super) async fn post_order_margins<T: DeserializeOwned>(
        &self,
        orders: &serde_json::Value,
        credentials: KiteCredentials<'_>,
    ) -> Result<T, KiteError> {
        let path = "/margins/orders";
        let url = self.url(path, &[])?;
        let method = Method::POST;
        let request = self
            .http
            .request(method.clone(), url)
            .header(AUTHORIZATION, authorization(credentials)?)
            .header(CONTENT_TYPE, "application/json")
            .body(orders.to_string());
        let body = self.send(Bucket::for_path(path), &method, request).await?;
        unwrap_envelope(&body)
    }

    /// Send with rate limiting, retrying only as `retry_decision` allows.
    async fn send(
        &self,
        bucket: Bucket,
        method: &Method,
        request: RequestBuilder,
    ) -> Result<Vec<u8>, KiteError> {
        let mut retry = 0_u32;
        // The error of the attempt before this one; `None` until something has been sent.
        let mut sent_error = None;
        loop {
            // Every attempt waits for a rate slot; a full queue is refused here, nothing is
            // sent, and a refusal is never retried.
            if let Err(busy) = self.limiter.acquire(bucket).await {
                // After a send, what went wrong upstream is the answer, not our full queue.
                let error = sent_error.unwrap_or(busy);
                tracing::warn!(
                    endpoint = bucket.label(),
                    attempt = retry + 1,
                    category = category(&error),
                    "kite call refused"
                );
                return Err(error);
            }
            let attempt = request
                .try_clone()
                .ok_or(KiteError::InvalidRequest("request cannot be repeated"))?;
            let (result, retry_after) = self.send_once(attempt).await;
            let Err(error) = result else { return result };
            if !retry_decision(method, &error) {
                return Err(error);
            }
            let Some(wait) = self.backoff.wait(retry, retry_after) else {
                return Err(error);
            };
            tracing::warn!(
                endpoint = bucket.label(),
                attempt = retry + 1,
                category = category(&error),
                wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
                "kite call will be retried"
            );
            tokio::time::sleep(wait).await;
            sent_error = Some(error);
            retry += 1;
        }
    }

    /// One attempt; also the `Retry-After` the server sent, in whole seconds.
    async fn send_once(
        &self,
        request: RequestBuilder,
    ) -> (Result<Vec<u8>, KiteError>, Option<Duration>) {
        let response = match request.send().await {
            Ok(response) => response,
            Err(e) => return (Err(transport_error(&e)), None),
        };
        let status = response.status().as_u16();
        let retry_after = response
            .headers()
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_retry_after);
        let body = self.read_capped(response).await;
        if status == 200 {
            return (body, None);
        }
        // The status decides; an unreadable error body only loses the error type.
        let head = body.ok().and_then(|b| serde_json::from_slice(&b).ok());
        let wire = head.and_then(|h: Head| h.error_type);
        let kind = ApiErrorType::from_wire(wire.as_deref());
        (Err(KiteError::from_status(status, kind)), retry_after)
    }

    /// `GET` a JSON endpoint and unwrap Kite's `{"status": "success", "data": ..}` envelope.
    pub async fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        credentials: KiteCredentials<'_>,
    ) -> Result<T, KiteError> {
        unwrap_envelope(&self.get_bytes(path, query, credentials).await?)
    }

    /// Read at most `max_bytes`, whether or not the server declares a length.
    async fn read_capped(&self, mut response: reqwest::Response) -> Result<Vec<u8>, KiteError> {
        let limit = self.max_bytes;
        let too_large = KiteError::TooLarge { limit };
        if response.content_length().is_some_and(|n| n > limit) {
            return Err(too_large);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| transport_error(&e))? {
            let total = body.len().saturating_add(chunk.len());
            if u64::try_from(total).map_or(true, |n| n > limit) {
                return Err(too_large);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}

fn authorization(credentials: KiteCredentials<'_>) -> Result<HeaderValue, KiteError> {
    let KiteCredentials {
        api_key,
        access_token,
    } = credentials;
    if api_key.is_blank() || access_token.is_blank() {
        return Err(KiteError::LoginRequired);
    }
    let text = format!("token {}:{}", api_key.expose(), access_token.expose());
    let mut value = HeaderValue::from_str(&text)
        .map_err(|_| KiteError::InvalidRequest("credential is not a header value"))?;
    value.set_sensitive(true);
    Ok(value)
}

/// `reqwest` errors carry the URL, so only the category is kept.
fn transport_error(error: &reqwest::Error) -> KiteError {
    if error.is_timeout() {
        KiteError::Timeout
    } else {
        KiteError::Transport
    }
}

/// The `data` of a 200 whose envelope says success.
fn unwrap_envelope<T: DeserializeOwned>(body: &[u8]) -> Result<T, KiteError> {
    let head: Head = decode(body)?;
    if head.status.as_deref() != Some("success") {
        return Err(KiteError::Rejected {
            status: 200,
            kind: ApiErrorType::from_wire(head.error_type.as_deref()),
        });
    }
    decode::<Envelope<T>>(body).map(|e| e.data)
}

fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<T, KiteError> {
    serde_json::from_slice(body).map_err(|e| KiteError::Decode {
        line: e.line(),
        column: e.column(),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;
