//! LIVE slice 7, AC-71 and AC-75: the login link and the callback query are never logged.
//! Alone in its own test binary, so the global subscriber sees every task.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;
mod kite_rig;

use std::sync::{Arc, Mutex, atomic::Ordering};

use bazaar_data::kite::{KiteError, LoginError};

use kite_rig::{ACCESS, API_KEY, API_SECRET, BODY_SENTINEL, REQUEST_TOKEN, Rig, nonce_of, query};
use tracing_subscriber::{EnvFilter, fmt::MakeWriter};

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Buf {
    type Writer = Buf;
    fn make_writer(&'a self) -> Buf {
        self.clone()
    }
}

#[tokio::test]
async fn callback_and_login_url_never_logged() {
    let buf = Buf::default();
    tracing_subscriber::fmt()
        .with_writer(buf.clone())
        .with_ansi(false)
        .with_env_filter(EnvFilter::new("trace"))
        .init();

    // login-url, a good callback and a refused one.
    let rig = Rig::new();
    let link = rig.login_link().await;
    let nonce = nonce_of(&link);
    let q = query(REQUEST_TOKEN, &nonce);
    assert_eq!(rig.callback(&q).await.status(), 200);
    assert_eq!(rig.callback(&q).await.status(), 400);
    // A failed exchange and a failed save.
    let failing = Rig::failing(LoginError::Exchange(KiteError::Config(BODY_SENTINEL)));
    let second = failing.start();
    let res = failing.callback(&query(REQUEST_TOKEN, &second)).await;
    assert_eq!(res.status(), 502);
    let unsaved = Rig::new();
    unsaved.kite.fail_save.store(true, Ordering::SeqCst);
    let third = unsaved.start();
    let res = unsaved.callback(&query(REQUEST_TOKEN, &third)).await;
    assert_eq!(res.status(), 502);

    let out = String::from_utf8_lossy(&buf.0.lock().unwrap()).into_owned();
    // The capture is live: the request span is there.
    assert!(out.contains("path=/api/v1/kite/callback"), "{out}");
    for secret in [
        link.as_str(),
        "connect/login",
        "request_token=",
        "state=",
        REQUEST_TOKEN,
        nonce.as_str(),
        second.as_str(),
        third.as_str(),
        API_KEY,
        API_SECRET,
        ACCESS,
        BODY_SENTINEL,
    ] {
        assert!(!out.contains(secret), "logged {secret}:\n{out}");
    }
}
