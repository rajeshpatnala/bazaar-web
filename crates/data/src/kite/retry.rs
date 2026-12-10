//! When a Kite call is tried again, and how long to wait. One pure function decides whether
//! (`retry_decision`); nothing else in the client may. Waits come from `data.toml [kite]`.

use std::time::Duration;

use reqwest::Method;

use super::KiteError;

/// The only place a retry is decided: a `GET` that failed in a way that may pass on its own.
/// Any other method is never retried (a repeated order could be placed twice), and neither is
/// a final answer (login, other 4xx, bad or oversize body, redirect, a refusal by this client).
pub(super) fn retry_decision(method: &Method, error: &KiteError) -> bool {
    *method == Method::GET
        && match error {
            KiteError::Timeout | KiteError::Transport | KiteError::RateLimited => true,
            KiteError::Upstream { status, .. } => matches!(status, 500 | 502..=504),
            _ => false,
        }
}

/// A fixed text for logs: never the URL, a header or a body.
pub(super) const fn category(error: &KiteError) -> &'static str {
    match error {
        KiteError::Timeout => "timeout",
        KiteError::Transport => "transport",
        KiteError::RateLimited => "rate_limited",
        KiteError::Upstream { .. } => "upstream",
        KiteError::Busy => "busy",
        _ => "other",
    }
}

/// Retry limits from config. No jitter, so the waits are the same on every run.
#[derive(Debug, Clone, Copy)]
pub(super) struct Backoff {
    pub(super) max_retries: u32,
    pub(super) base: Duration,
    pub(super) max: Duration,
}

impl Backoff {
    pub(super) fn new(max_retries: u32, base_ms: u32, max_ms: u32) -> Self {
        Self {
            max_retries,
            base: Duration::from_millis(base_ms.into()),
            max: Duration::from_millis(max_ms.into()),
        }
    }

    /// The wait before retry number `retry` (0 is the first retry): `base` doubling, capped at
    /// `max`. A server `Retry-After` replaces it when it is within `max`, but never with less
    /// than `base` (so 0 is not an instant retry); a longer one means give up now (`None`), as
    /// does having used up `max_retries`.
    pub(super) fn wait(&self, retry: u32, retry_after: Option<Duration>) -> Option<Duration> {
        if retry >= self.max_retries {
            return None;
        }
        match retry_after {
            Some(asked) if asked > self.max => None,
            Some(asked) => Some(asked.max(self.base)),
            None => {
                let doubled = self.base.saturating_mul(1_u32 << retry.min(16));
                Some(doubled.min(self.max))
            }
        }
    }
}

/// `Retry-After` in whole seconds; a date or anything else is ignored (the backoff is used).
/// A number too large for `u64` is still a number: it reads as the longest wait, so the call
/// gives up.
pub(super) fn parse_retry_after(value: &str) -> Option<Duration> {
    let digits = value.trim();
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Only digits, so the one way parsing can fail is overflow.
    Some(Duration::from_secs(digits.parse().unwrap_or(u64::MAX)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    mod unit;
}
