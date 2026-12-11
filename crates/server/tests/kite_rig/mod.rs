//! LIVE slice 7 rig: the real router over an in-memory fake of the server's Kite login trait
//! (tech lead, 2026-12-10). No network, never `secrets/`.
//!
//! Needs from the slice:
//! - `bazaar_server::kite::KiteAuth` (the four methods implemented below), also implemented for
//!   slice 6's `KiteLogin<S>`;
//! - `AppState::with_kite(Arc<dyn KiteAuth>)`;
//! - `bazaar-data` as a server dependency.

#![allow(dead_code, unreachable_pub, clippy::unwrap_used, clippy::expect_used)]

use std::future::Future;
use std::pin::Pin;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use axum::{body::Body, http::Response};
use bazaar_core::{clock::Clock, ports::TokenError, testutil::FakeClock};
use bazaar_data::kite::{LoginError, LoginStatus, MAX_REQUEST_TOKEN_LEN};
use bazaar_server::kite::KiteAuth;
use chrono::{DateTime, TimeZone};
use chrono_tz::{Asia::Kolkata, Tz};
use tokio::sync::Notify;

use crate::common::{TestApp, body_bytes, body_json};

pub const API_KEY: &str = "APIKEYsentinel01";
pub const API_SECRET: &str = "APISECRETsentinel02";
pub const REQUEST_TOKEN: &str = "REQTOKENsentinel03";
pub const ACCESS: &str = "ACCESSsentinel04";
pub const OLD_ACCESS: &str = "OLDACCESSsentinel05";
pub const BODY_SENTINEL: &str = "UPSTREAMbodySentinel06";

pub const CALLBACK: &str = "/api/v1/kite/callback";
pub const LOGIN_URL: &str = "/api/v1/kite/login-url";
pub const STATUS: &str = "/api/v1/kite/status";

pub fn ist(d: u32, h: u32, mi: u32, s: u32) -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(2026, 1, d, h, mi, s).unwrap()
}

/// Behaves like slice 6's `KiteLogin`: one waiting nonce that any callback uses up, one step at
/// a time, a failed exchange keeps the held token, a failed save drops it.
pub struct FakeKite {
    clock: Arc<FakeClock>,
    pending: Mutex<Option<String>>,
    busy: AtomicBool,
    started: AtomicUsize,
    /// Token value and expiry.
    pub held: Mutex<Option<(String, DateTime<Tz>)>>,
    /// Every `exchange` call as `(request_token, state)`, refused ones too.
    pub calls: Mutex<Vec<(String, String)>>,
    pub sent: AtomicUsize,
    pub saves: AtomicUsize,
    pub clears: AtomicUsize,
    /// The exchange is sent and Kite's side fails with this.
    pub fail_exchange: Mutex<Option<LoginError>>,
    pub fail_save: AtomicBool,
    /// When set, the exchange signals `exchange_entered` and waits for `release_exchange`.
    pub gate_exchange: AtomicBool,
    pub exchange_entered: Notify,
    pub release_exchange: Notify,
    /// The same for the save.
    pub gate_save: AtomicBool,
    pub save_entered: Notify,
    pub release_save: Notify,
    /// Signalled when a sent exchange has run to its end.
    pub finished: Notify,
    /// `save` moves the clock to this time: the reply "lands" after it.
    pub on_save_set_clock: Mutex<Option<DateTime<Tz>>>,
}

/// Releases the step even if the future is dropped.
struct Step<'a>(&'a AtomicBool);

impl Drop for Step<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl FakeKite {
    pub fn new(clock: Arc<FakeClock>) -> Self {
        Self {
            clock,
            pending: Mutex::default(),
            busy: AtomicBool::default(),
            started: AtomicUsize::default(),
            held: Mutex::default(),
            calls: Mutex::default(),
            sent: AtomicUsize::default(),
            saves: AtomicUsize::default(),
            clears: AtomicUsize::default(),
            fail_exchange: Mutex::default(),
            fail_save: AtomicBool::default(),
            gate_exchange: AtomicBool::default(),
            exchange_entered: Notify::new(),
            release_exchange: Notify::new(),
            gate_save: AtomicBool::default(),
            save_entered: Notify::new(),
            release_save: Notify::new(),
            finished: Notify::new(),
            on_save_set_clock: Mutex::default(),
        }
    }

    pub fn saves(&self) -> usize {
        self.saves.load(Ordering::SeqCst)
    }
    pub fn clears(&self) -> usize {
        self.clears.load(Ordering::SeqCst)
    }
    pub fn held_value(&self) -> Option<String> {
        self.held.lock().unwrap().as_ref().map(|h| h.0.clone())
    }

    /// The next 06:00 IST strictly after now (January 2026 only).
    fn next_expiry(&self) -> DateTime<Tz> {
        let now = self.clock.now_ist();
        (1..=31)
            .map(|d| ist(d, 6, 0, 0))
            .find(|cut| *cut > now)
            .unwrap()
    }

    async fn run(&self, request_token: &str, state: &str) -> Result<(), LoginError> {
        self.calls
            .lock()
            .unwrap()
            .push((request_token.to_owned(), state.to_owned()));
        let free = !self.busy.swap(true, Ordering::SeqCst);
        let pending = self.pending.lock().unwrap().take();
        if !free {
            return Err(LoginError::Busy);
        }
        let _step = Step(&self.busy);
        let pending = pending.ok_or(LoginError::NotStarted)?;
        if pending != state {
            return Err(LoginError::StateMismatch);
        }
        if !(1..=MAX_REQUEST_TOKEN_LEN).contains(&request_token.len())
            || !request_token.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return Err(LoginError::BadRequestToken);
        }
        let result = self.send().await;
        self.finished.notify_one();
        result
    }

    async fn send(&self) -> Result<(), LoginError> {
        self.sent.fetch_add(1, Ordering::SeqCst);
        let expires_at = self.next_expiry();
        if self.gate_exchange.load(Ordering::SeqCst) {
            self.exchange_entered.notify_one();
            self.release_exchange.notified().await;
        }
        let failure = *self.fail_exchange.lock().unwrap();
        if let Some(error) = failure {
            return Err(error);
        }
        self.saves.fetch_add(1, Ordering::SeqCst);
        if self.gate_save.load(Ordering::SeqCst) {
            self.save_entered.notify_one();
            self.release_save.notified().await;
        }
        let to = *self.on_save_set_clock.lock().unwrap();
        if let Some(to) = to {
            self.clock.set(to);
        }
        if self.fail_save.load(Ordering::SeqCst) {
            self.clears.fetch_add(1, Ordering::SeqCst);
            *self.held.lock().unwrap() = None;
            return Err(LoginError::Store(TokenError::Unavailable));
        }
        *self.held.lock().unwrap() = Some((ACCESS.to_owned(), expires_at));
        Ok(())
    }
}

impl KiteAuth for FakeKite {
    fn login_url(&self) -> Result<String, LoginError> {
        if self.busy.load(Ordering::SeqCst) {
            return Err(LoginError::Busy);
        }
        let n = self.started.fetch_add(1, Ordering::SeqCst);
        let nonce = format!("{:064x}", 0x00fe_edfa_ce00_u64 + n as u64);
        *self.pending.lock().unwrap() = Some(nonce.clone());
        Ok(format!(
            "https://kite.zerodha.com/connect/login?v=3&api_key={API_KEY}&redirect_params=state%3D{nonce}"
        ))
    }

    fn exchange<'a>(
        &'a self,
        request_token: &'a str,
        state: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), LoginError>> + Send + 'a>> {
        Box::pin(self.run(request_token, state))
    }

    fn status(&self) -> LoginStatus {
        let now = self.clock.now_ist();
        match &*self.held.lock().unwrap() {
            Some((_, expires_at)) if now < *expires_at => LoginStatus::LoggedIn,
            _ => LoginStatus::LoggedOut,
        }
    }

    fn expires_at(&self) -> Option<DateTime<Tz>> {
        self.held.lock().unwrap().as_ref().map(|h| h.1)
    }
}

pub struct Rig {
    pub app: TestApp,
    pub kite: Arc<FakeKite>,
    pub clock: Arc<FakeClock>,
}

impl Rig {
    /// Logged out, clock 5 Jan 2026 10:00 IST.
    pub fn new() -> Self {
        let clock = Arc::new(FakeClock::at(ist(5, 10, 0, 0)));
        let kite = Arc::new(FakeKite::new(clock.clone()));
        let (state_clock, state_kite) = (clock.clone(), kite.clone());
        let app = TestApp::with_state(false, move |mut s| {
            s.clock = state_clock;
            s.with_kite(state_kite)
        });
        Self { app, kite, clock }
    }

    /// A rig whose exchange is sent and then fails with `error`.
    pub fn failing(error: LoginError) -> Self {
        let rig = Self::new();
        *rig.kite.fail_exchange.lock().unwrap() = Some(error);
        rig
    }

    /// Hold yesterday's login, valid until the next 06:00.
    pub fn hold_old_token(&self) {
        *self.kite.held.lock().unwrap() = Some((OLD_ACCESS.to_owned(), ist(6, 6, 0, 0)));
        assert_eq!(self.kite.status(), LoginStatus::LoggedIn);
    }

    /// `GET login-url` with a session; returns the link.
    pub async fn login_link(&self) -> String {
        let cookie = self.app.login().await;
        let res = self.app.get(LOGIN_URL, Some(&cookie)).await;
        assert_eq!(res.status(), 200, "login-url");
        body_json(res).await["url"].as_str().unwrap().to_owned()
    }

    /// Start a login; returns the `state` nonce Kite would send back.
    ///
    /// `TestApp::login` uses up the one launch token, so tests that need their own cookie take
    /// it first and call [`Self::start_with`].
    pub fn start(&self) -> String {
        nonce_of(&self.kite.login_url().unwrap())
    }

    /// Start a login through the route with the caller's session cookie.
    pub async fn start_with(&self, cookie: &str) -> String {
        let res = self.app.get(LOGIN_URL, Some(cookie)).await;
        assert_eq!(res.status(), 200, "login-url");
        nonce_of(body_json(res).await["url"].as_str().unwrap())
    }

    /// The browser coming back from Kite: no cookie, no Origin.
    pub async fn callback(&self, query: &str) -> Response<Body> {
        self.app.get(&format!("{CALLBACK}?{query}"), None).await
    }

    /// Exchanges sent to Kite so far.
    pub fn exchanges(&self) -> usize {
        self.kite.sent.load(Ordering::SeqCst)
    }

    /// The status route's body.
    pub async fn status_json(&self, cookie: &str) -> serde_json::Value {
        let res = self.app.get(STATUS, Some(cookie)).await;
        assert_eq!(res.status(), 200, "status route");
        body_json(res).await
    }
}

pub fn logged_out() -> serde_json::Value {
    serde_json::json!({ "logged_in": false, "expires_at": null, "reason": "login_required" })
}

pub fn query(request_token: &str, state: &str) -> String {
    format!("request_token={request_token}&state={state}")
}

/// `redirect_params=state%3D<64 hex>` in the login link.
pub fn nonce_of(link: &str) -> String {
    let at = link.find("state%3D").expect("link carries a state") + "state%3D".len();
    let nonce: String = link[at..]
        .chars()
        .take_while(char::is_ascii_hexdigit)
        .collect();
    assert_eq!(nonce.len(), 64, "nonce");
    nonce
}

/// Status line, headers and body as one string, for "echoes nothing" checks.
pub async fn whole(res: Response<Body>) -> String {
    let head = format!("{} {:?}\n", res.status(), res.headers());
    head + &String::from_utf8_lossy(&body_bytes(res).await)
}
