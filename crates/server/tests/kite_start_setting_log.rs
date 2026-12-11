//! SEC-331-1: a refused `[kite]` client setting is logged as a setting fault, never as a token
//! exchange (nothing is sent to Kite at start).

#![cfg(unix)]
#![allow(clippy::unwrap_used)]

mod common;
mod kite_start_rig;

use std::sync::Arc;

use bazaar_server::runtime;
use kite_start_rig::{Dir, clock, config};

#[tokio::test]
async fn server_start_bad_client_setting_is_not_logged_as_a_token_exchange() {
    let log = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(Arc::new(log.reopen().unwrap()))
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let mut config = config();
    config.request_timeout_secs = 0;

    let kite = runtime::kite_login(&Dir::new().path, &config, clock()).await;

    assert!(kite.is_none());
    let out = std::fs::read_to_string(log.path()).unwrap();
    assert!(out.contains(" WARN "), "{out}");
    assert!(out.contains("kite not configured"), "{out}");
    assert!(out.contains("timeouts must be above zero"), "{out}");
    assert!(!out.contains("token exchange"), "{out}");
}
