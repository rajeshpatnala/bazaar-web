//! LIVE slice 6 acceptance tests (AC-61..AC-67): `KiteLogin` against a mock server on 127.0.0.1
//! and an in-memory fake `TokenStore`. Written before the code; no real Kite, no `secrets/`.
//!
//! Round trips run on the REAL tokio clock (AC-36) inside a 30 s outer timeout. "Now" comes only
//! from the fake `Clock`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unnecessary_to_owned,
    clippy::items_after_statements,
    clippy::type_complexity,
    clippy::format_push_string,
    clippy::too_many_lines
)]

use std::future::Future;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bazaar_core::clock::Clock;
use bazaar_core::config::{DataConfig, KiteSection, parse_str};
use bazaar_core::ports::{TokenError, TokenStore};
use bazaar_core::secret::{AccessToken, Secret};
use chrono::{DateTime, TimeZone};
use chrono_tz::Asia::Kolkata;
use chrono_tz::Tz;
use reqwest::Url;
use tokio::sync::Notify;

mod guards;

use crate::kite::client::{KiteClient, Scheme};
use crate::kite::test_server::{Mock, MockServer, ResponseTemplate, raw_server};
use crate::kite::{
    ApiErrorType, KiteError, KiteLogin, LoginError, LoginStatus, MAX_REQUEST_TOKEN_LEN,
};

// Known vector (AC-63). CHECKSUM is `shasum -a 256` of the bytes
// `kitekey01reqtok9Zx7secretAB` (api key + request token + api secret, no newline), computed
// outside the code under test.
const API_KEY: &str = "kitekey01";
const REQUEST_TOKEN: &str = "reqtok9Zx7";
const API_SECRET: &str = "secretAB";
const CHECKSUM: &str = "93f20441cb2d3c36f64320868cc78d89455116622908dc43a398661ed853d437";

const ACCESS: &str = "ACCESSsentinel0042";
const OLD_ACCESS: &str = "OLDsentinel0007";
const BODY_SENTINEL: &str = "UPSTREAMbodySentinel";
const MAX_BYTES: u64 = 4096;

// ---------------------------------------------------------------- fakes

#[derive(Clone)]
struct FakeClock(Arc<Mutex<DateTime<Tz>>>);

impl FakeClock {
    fn at(now: DateTime<Tz>) -> Self {
        Self(Arc::new(Mutex::new(now)))
    }

    fn set(&self, now: DateTime<Tz>) {
        *self.0.lock().unwrap() = now;
    }
}

impl Clock for FakeClock {
    fn now_ist(&self) -> DateTime<Tz> {
        *self.0.lock().unwrap()
    }
}

#[derive(Default)]
struct StoreState {
    held: Mutex<Option<(String, DateTime<Tz>)>>,
    loads: AtomicUsize,
    saves: AtomicUsize,
    clears: AtomicUsize,
    load_error: Mutex<Option<TokenError>>,
    save_error: Mutex<Option<TokenError>>,
    clear_error: Mutex<Option<TokenError>>,
    /// When set, `save` signals `save_entered` and waits for `release_save`.
    gate_save: AtomicBool,
    save_entered: Notify,
    release_save: Notify,
}

/// The core port in memory. Clones share state, so the test keeps a handle.
#[derive(Clone, Default)]
struct FakeStore(Arc<StoreState>);

impl FakeStore {
    fn holding(token: &str, expires_at: DateTime<Tz>) -> Self {
        let store = Self::default();
        *store.0.held.lock().unwrap() = Some((token.to_owned(), expires_at));
        store
    }

    fn held(&self) -> Option<(String, DateTime<Tz>)> {
        self.0.held.lock().unwrap().clone()
    }

    fn loads(&self) -> usize {
        self.0.loads.load(Ordering::SeqCst)
    }

    fn saves(&self) -> usize {
        self.0.saves.load(Ordering::SeqCst)
    }

    fn clears(&self) -> usize {
        self.0.clears.load(Ordering::SeqCst)
    }

    fn fail_load(&self, error: TokenError) {
        *self.0.load_error.lock().unwrap() = Some(error);
    }

    fn fail_save(&self, error: TokenError) {
        *self.0.save_error.lock().unwrap() = Some(error);
    }

    fn fail_clear(&self, error: Option<TokenError>) {
        *self.0.clear_error.lock().unwrap() = error;
    }
}

#[allow(clippy::unused_async_trait_impl, clippy::unused_async)]
impl TokenStore for FakeStore {
    async fn load(&self) -> Result<Option<AccessToken>, TokenError> {
        self.0.loads.fetch_add(1, Ordering::SeqCst);
        if let Some(error) = *self.0.load_error.lock().unwrap() {
            return Err(error);
        }
        Ok(self
            .held()
            .map(|(value, expires_at)| AccessToken::new(Secret::new(value), expires_at)))
    }

    async fn save(&self, token: &AccessToken) -> Result<(), TokenError> {
        self.0.saves.fetch_add(1, Ordering::SeqCst);
        let value = (token.secret().expose().to_owned(), token.expires_at());
        if self.0.gate_save.load(Ordering::SeqCst) {
            self.0.save_entered.notify_one();
            self.0.release_save.notified().await;
        }
        if let Some(error) = *self.0.save_error.lock().unwrap() {
            return Err(error);
        }
        *self.0.held.lock().unwrap() = Some(value);
        Ok(())
    }

    async fn clear(&self) -> Result<(), TokenError> {
        self.0.clears.fetch_add(1, Ordering::SeqCst);
        if let Some(error) = *self.0.clear_error.lock().unwrap() {
            return Err(error);
        }
        *self.0.held.lock().unwrap() = None;
        Ok(())
    }
}

// ---------------------------------------------------------------- helpers

fn ist(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> DateTime<Tz> {
    Kolkata.with_ymd_and_hms(y, mo, d, h, mi, s).unwrap()
}

/// 10 Dec 2026, 09:00 IST: the next 06:00 expiry is 11 Dec.
fn morning() -> DateTime<Tz> {
    ist(2026, 12, 10, 9, 0, 0)
}

fn shipped() -> KiteSection {
    let text = include_str!("../../../../../../config/data.toml");
    parse_str::<DataConfig>(text).unwrap().kite.unwrap()
}

/// Local API server; the login page stays the shipped one (it is only built, never called).
/// Retries are ON, so "never retried" is proved and not an accident of the config.
fn cfg(base: &str) -> KiteSection {
    KiteSection {
        api_base: base.to_owned(),
        allowed_hosts: vec!["127.0.0.1".to_owned(), "kite.zerodha.com".to_owned()],
        connect_timeout_secs: 10,
        request_timeout_secs: 10,
        max_response_bytes: MAX_BYTES,
        historical_per_sec: 1000,
        default_per_sec: 1000,
        max_retries: 3,
        retry_base_ms: 50,
        retry_max_ms: 1000,
        max_queued_requests: 64,
        ..shipped()
    }
}

fn build(
    config: &KiteSection,
    store: &FakeStore,
    clock: &FakeClock,
) -> Result<KiteLogin<FakeStore>, LoginError> {
    build_with(config, store, clock, API_KEY, API_SECRET)
}

fn build_with(
    config: &KiteSection,
    store: &FakeStore,
    clock: &FakeClock,
    api_key: &str,
    api_secret: &str,
) -> Result<KiteLogin<FakeStore>, LoginError> {
    let client = KiteClient::build(config, Scheme::LoopbackHttp).unwrap();
    KiteLogin::new(
        client,
        config,
        Secret::new(api_key.to_owned()),
        Secret::new(api_secret.to_owned()),
        store.clone(),
        Arc::new(clock.clone()),
    )
}

struct Rig {
    server: MockServer,
    store: FakeStore,
    clock: FakeClock,
    login: KiteLogin<FakeStore>,
}

impl Rig {
    async fn requests(&self) -> usize {
        self.server.received_requests().await.unwrap().len()
    }

    /// `start`, returning the nonce the app put in the link.
    fn start(&self) -> String {
        state_of(&self.login.start().unwrap().to_string())
    }

    async fn complete(&self, request_token: &str, state: &str) -> Option<LoginError> {
        self.login.complete(request_token, state).await.err()
    }

    /// A whole good login.
    async fn log_in(&self) {
        let state = self.start();
        assert_eq!(self.complete(REQUEST_TOKEN, &state).await, None);
        assert_eq!(self.login.status(), LoginStatus::LoggedIn);
    }

    /// `restore` when nothing is running: never an error, and it agrees with `status`.
    async fn restore(&self) -> LoginStatus {
        let said = self.login.restore().await.unwrap();
        assert_eq!(said, self.login.status());
        said
    }

    async fn logout(&self) -> Option<LoginError> {
        self.login.logout().await.err()
    }
}

async fn rig_full(
    response: ResponseTemplate,
    config: fn(&mut KiteSection),
    store: FakeStore,
) -> Rig {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(response)
        .mount(&server)
        .await;
    let mut section = cfg(&server.uri());
    config(&mut section);
    let clock = FakeClock::at(morning());
    let login = build(&section, &store, &clock).unwrap();
    Rig {
        server,
        store,
        clock,
        login,
    }
}

async fn rig_with(response: ResponseTemplate) -> Rig {
    rig_full(response, |_| {}, FakeStore::default()).await
}

async fn rig() -> Rig {
    rig_with(ok_response()).await
}

fn success_body() -> String {
    format!(
        r#"{{"status":"success","data":{{"user_id":"AB1234","access_token":"{ACCESS}","public_token":"p"}}}}"#
    )
}

fn ok_response() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_string(success_body())
}

fn reply(status: u16, body: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_string(body)
}

fn query(url: &Url, name: &str) -> Vec<String> {
    url.query_pairs()
        .filter(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
        .collect()
}

fn state_of(link: &str) -> String {
    let url = Url::parse(link).unwrap();
    let params = query(&url, "redirect_params");
    assert_eq!(params.len(), 1, "one redirect_params");
    params[0]
        .strip_prefix("state=")
        .expect("redirect_params is state=<nonce>")
        .to_owned()
}

async fn within_30s<F: Future>(body: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(30), body)
        .await
        .expect("test body exceeded 30 s")
}

async fn wait_for_request(server: &MockServer) {
    while server.received_requests().await.unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

// ---------------------------------------------------------------- AC-61 login link

#[tokio::test]
async fn ac61_login_url_carries_version_key_and_state() {
    let rig = rig().await;
    let link = rig.login.start().unwrap().to_string();
    let url = Url::parse(&link).unwrap();
    let configured = Url::parse(&shipped().login_url).unwrap();
    assert_eq!(url.scheme(), configured.scheme());
    assert_eq!(url.host_str(), configured.host_str());
    assert_eq!(url.path(), configured.path());
    assert_eq!(query(&url, "v"), ["3"]);
    assert_eq!(query(&url, "api_key"), [API_KEY]);
    let mut names: Vec<String> = url.query_pairs().map(|(k, _)| k.into_owned()).collect();
    names.sort();
    assert_eq!(names, ["api_key", "redirect_params", "v"]);
    let state = state_of(&link);
    assert_eq!(state.len(), 64, "32 bytes, hex");
    assert!(
        state
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "lowercase hex"
    );
    assert!(
        link.contains(&format!("redirect_params=state%3D{state}")),
        "redirect_params is percent-encoded"
    );
    assert!(!link.contains(API_SECRET), "the api secret never leaves");
    assert_eq!(rig.requests().await, 0, "building the link calls nothing");
    assert_eq!(rig.login.status(), LoginStatus::LoggedOut);
}

#[tokio::test]
async fn ac61_login_url_comes_from_config() {
    let mut config = cfg("http://127.0.0.1:9");
    config.login_url = "https://kite.zerodha.com/other/login".to_owned();
    let login = build(&config, &FakeStore::default(), &FakeClock::at(morning())).unwrap();
    let link = login.start().unwrap().to_string();
    assert!(
        link.starts_with("https://kite.zerodha.com/other/login?"),
        "the link is built from [kite] login_url"
    );
}

#[tokio::test]
async fn ac61_login_url_host_off_the_allowlist_is_refused() {
    for bad in [
        "https://evil.example/connect/login",
        "https://kite.zerodha.com.evil.example/connect/login",
        "https://kite.zerodha.com@evil.example/connect/login",
        "not a url",
        "http://kite.zerodha.com/connect/login",
        "https://kite.zerodha.com:8443/connect/login",
        "https://user@kite.zerodha.com/connect/login",
        "https://user:pw@kite.zerodha.com/connect/login",
    ] {
        let mut config = cfg("http://127.0.0.1:9");
        config.login_url = bad.to_owned();
        match build(&config, &FakeStore::default(), &FakeClock::at(morning())) {
            Err(error) => assert_eq!(error, LoginError::BadLoginUrl, "{bad}"),
            Ok(login) => {
                assert_eq!(login.start().err(), Some(LoginError::BadLoginUrl), "{bad}");
                assert_eq!(
                    login.complete(REQUEST_TOKEN, &"0".repeat(64)).await.err(),
                    Some(LoginError::NotStarted),
                    "{bad}: no pending login is left"
                );
            }
        }
    }
}

#[tokio::test]
async fn ac61_each_start_makes_a_fresh_nonce() {
    let rig = rig().await;
    let states: std::collections::BTreeSet<String> = (0..20).map(|_| rig.start()).collect();
    assert_eq!(states.len(), 20);
}

#[tokio::test]
async fn ac61_new_start_replaces_pending_state() {
    within_30s(async {
        // The old state is refused, and that attempt also uses up the new one.
        let first = rig().await;
        let old = first.start();
        let new = first.start();
        assert_ne!(old, new);
        assert_eq!(
            first.complete(REQUEST_TOKEN, &old).await,
            Some(LoginError::StateMismatch)
        );
        assert_eq!(
            first.complete(REQUEST_TOKEN, &new).await,
            Some(LoginError::NotStarted)
        );
        assert_eq!(first.requests().await, 0);
        assert_eq!(first.store.saves(), 0);

        // The newest state works.
        let second = rig().await;
        let _old = second.start();
        let new = second.start();
        assert_eq!(second.complete(REQUEST_TOKEN, &new).await, None);
        assert_eq!(second.login.status(), LoginStatus::LoggedIn);
    })
    .await;
}

#[tokio::test]
async fn ac61_start_refused_while_exchanging() {
    within_30s(async {
        let rig = rig_with(ok_response().set_delay(Duration::from_millis(800))).await;
        let state = rig.start();
        let running = rig.login.complete(REQUEST_TOKEN, &state);
        tokio::pin!(running);
        tokio::select! {
            biased;
            _ = &mut running => panic!("the exchange ended before the server answered"),
            () = wait_for_request(&rig.server) => {}
        }
        assert_eq!(rig.login.start().err(), Some(LoginError::Busy));
        assert_eq!(
            rig.complete(REQUEST_TOKEN, &state).await,
            Some(LoginError::Busy)
        );
        assert_eq!(rig.login.status(), LoginStatus::LoggedOut);
        assert_clean("while exchanging", &format!("{:?}", rig.login));
        assert_eq!(running.await.err(), None, "the first exchange is unharmed");
        assert_eq!(rig.login.status(), LoginStatus::LoggedIn);
        assert_eq!(rig.requests().await, 1);
        assert_eq!(rig.store.saves(), 1);
        assert!(rig.login.start().is_ok(), "not busy once it has finished");
    })
    .await;
}

/// Also AC-65: `LoggedIn` only after `save` returned Ok.
#[tokio::test]
async fn ac65_logged_in_only_after_save_returned_and_busy_until_then() {
    within_30s(async {
        let rig = rig().await;
        rig.store.0.gate_save.store(true, Ordering::SeqCst);
        let state = rig.start();
        let running = rig.login.complete(REQUEST_TOKEN, &state);
        tokio::pin!(running);
        tokio::select! {
            biased;
            _ = &mut running => panic!("complete returned before save did"),
            () = rig.store.0.save_entered.notified() => {}
        }
        assert_eq!(rig.login.status(), LoginStatus::LoggedOut);
        assert_eq!(rig.login.start().err(), Some(LoginError::Busy));
        assert_eq!(
            rig.complete(REQUEST_TOKEN, &state).await,
            Some(LoginError::Busy)
        );
        rig.store.0.release_save.notify_one();
        assert_eq!(running.await.err(), None);
        assert_eq!(rig.login.status(), LoginStatus::LoggedIn);
        assert_eq!(rig.store.saves(), 1);
        assert_eq!(rig.requests().await, 1);
    })
    .await;
}

/// The slice 7 route drops this future when the browser disconnects.
#[tokio::test]
async fn ac65_cancelled_exchange_does_not_stick() {
    within_30s(async {
        let rig = rig_with(ok_response().set_delay(Duration::from_secs(5))).await;
        let state = rig.start();
        {
            let running = rig.login.complete(REQUEST_TOKEN, &state);
            tokio::pin!(running);
            tokio::select! {
                biased;
                _ = &mut running => panic!("the exchange ended before the server answered"),
                () = wait_for_request(&rig.server) => {}
            }
        } // dropped here, mid-exchange
        assert_eq!(rig.login.status(), LoginStatus::LoggedOut);
        assert_eq!(rig.store.saves(), 0);
        assert_eq!(
            rig.complete(REQUEST_TOKEN, &state).await,
            Some(LoginError::NotStarted)
        );
        assert!(rig.login.start().is_ok(), "never Busy for ever");
    })
    .await;
}

#[tokio::test]
async fn ac61_complete_future_is_send_for_the_server() {
    fn is_send<T: Send>(_: &T) {}
    let rig = rig().await;
    let state = rig.start();
    let future = rig.login.complete(REQUEST_TOKEN, &state);
    is_send(&future);
}

// ---------------------------------------------------------------- AC-62 refusals

#[tokio::test]
async fn ac62_complete_refusals_send_nothing() {
    within_30s(async {
        let rig = rig().await;

        assert_eq!(
            rig.complete(REQUEST_TOKEN, &"0".repeat(64)).await,
            Some(LoginError::NotStarted),
            "never started"
        );
        assert_eq!(
            rig.complete(REQUEST_TOKEN, "").await,
            Some(LoginError::NotStarted),
            "never started, empty state"
        );

        // Wrong state: same length, one character off, prefix, longer, empty, upper case.
        type Twist = fn(&str) -> String;
        let wrong_states: [(&str, Twist); 7] = [
            ("upper case", str::to_uppercase),
            ("same length", |_| "z".repeat(64)),
            ("last character differs", |s| {
                let last = if s.ends_with('0') { "1" } else { "0" };
                format!("{}{last}", &s[..63])
            }),
            ("prefix", |s| s[..63].to_owned()),
            ("longer", |s| format!("{s}0")),
            ("empty", |_| String::new()),
            ("with the parameter name", |s| format!("state={s}")),
        ];
        for (what, twist) in wrong_states {
            let state = rig.start();
            assert_eq!(
                rig.complete(REQUEST_TOKEN, &twist(&state)).await,
                Some(LoginError::StateMismatch),
                "{what}"
            );
            assert_eq!(
                rig.complete(REQUEST_TOKEN, &state).await,
                Some(LoginError::NotStarted),
                "{what}: the refused attempt used up the state"
            );
        }

        assert_eq!(MAX_REQUEST_TOKEN_LEN, 128);
        let too_long = "a".repeat(MAX_REQUEST_TOKEN_LEN + 1);
        for bad in [
            "\u{ff11}\u{ff12}",
            "",
            "   ",
            too_long.as_str(),
            "abc123\n",
            " abc123",
            "abc 123",
            "a&b=c",
            "abc-123",
            "abc_123",
            "abc%41",
            "abc\u{0}",
            "caf\u{e9}1",
            "\u{ff41}\u{ff42}\u{ff43}",
            "\u{0661}\u{0662}",
        ] {
            let state = rig.start();
            assert_eq!(
                rig.complete(bad, &state).await,
                Some(LoginError::BadRequestToken),
                "{bad:?}"
            );
            assert_eq!(
                rig.complete(REQUEST_TOKEN, &state).await,
                Some(LoginError::NotStarted),
                "{bad:?}: the refused attempt used up the state"
            );
        }

        assert_eq!(rig.requests().await, 0, "no refusal reaches the network");
        assert_eq!(rig.store.saves(), 0, "no refusal writes the store");
        assert_eq!(rig.store.clears(), 0, "no refusal clears the store");
        assert_eq!(rig.login.status(), LoginStatus::LoggedOut);
    })
    .await;
}

#[tokio::test]
async fn ac62_request_token_at_the_bounds_is_accepted() {
    within_30s(async {
        for good in ["a".to_owned(), "Z9".repeat(64)] {
            let rig = rig().await;
            let state = rig.start();
            assert_eq!(rig.complete(&good, &state).await, None, "{}", good.len());
            assert_eq!(rig.requests().await, 1);
        }
    })
    .await;
}

#[tokio::test]
async fn ac62_state_is_single_use() {
    within_30s(async {
        let rig = rig().await;
        let state = rig.start();
        assert_eq!(rig.complete(REQUEST_TOKEN, &state).await, None);
        assert_eq!(
            rig.complete(REQUEST_TOKEN, &state).await,
            Some(LoginError::NotStarted),
            "a repeated callback"
        );
        assert_eq!(rig.requests().await, 1);
        assert_eq!(rig.store.saves(), 1);
        assert_eq!(rig.login.status(), LoginStatus::LoggedIn);
    })
    .await;
}

#[tokio::test]
async fn ac62_refused_callback_keeps_the_session() {
    within_30s(async {
        let rig = rig().await;
        rig.log_in().await;
        let held = rig.store.held();

        assert_eq!(
            rig.complete(REQUEST_TOKEN, &"0".repeat(64)).await,
            Some(LoginError::NotStarted)
        );
        assert_eq!(rig.login.status(), LoginStatus::LoggedIn);
        let state = rig.start();
        assert_eq!(
            rig.complete(REQUEST_TOKEN, &"0".repeat(64)).await,
            Some(LoginError::StateMismatch)
        );
        assert_ne!(state, "0".repeat(64));
        assert_eq!(rig.login.status(), LoginStatus::LoggedIn);
        let state = rig.start();
        assert_eq!(
            rig.complete("a&b", &state).await,
            Some(LoginError::BadRequestToken)
        );
        assert_eq!(rig.login.status(), LoginStatus::LoggedIn);

        assert_eq!(rig.requests().await, 1);
        assert_eq!(rig.store.saves(), 1);
        assert_eq!(rig.store.clears(), 0);
        assert_eq!(rig.store.held(), held);
    })
    .await;
}

// ---------------------------------------------------------------- AC-63 exchange

#[tokio::test]
async fn ac63_checksum_matches_known_vector() {
    within_30s(async {
        let rig = rig().await;
        let state = rig.start();
        assert_eq!(rig.complete(REQUEST_TOKEN, &state).await, None);
        let requests = rig.server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(request.method.as_str(), "POST");
        assert_eq!(request.url.path(), "/session/token");
        assert_eq!(request.url.query(), None, "nothing secret in the URL");
        let header = |name: &str| {
            request
                .headers
                .get(name)
                .map(|v| v.to_str().unwrap().to_owned())
        };
        assert_eq!(header("x-kite-version").as_deref(), Some("3"));
        assert!(
            header("content-type")
                .unwrap()
                .starts_with("application/x-www-form-urlencoded")
        );
        assert_eq!(header("authorization"), None);

        let body = String::from_utf8(request.body.clone()).unwrap();
        let form = Url::parse(&format!("http://form.invalid/?{body}")).unwrap();
        let mut fields: Vec<(String, String)> = form.query_pairs().into_owned().collect();
        fields.sort();
        let want = [
            ("api_key", API_KEY),
            ("checksum", CHECKSUM),
            ("request_token", REQUEST_TOKEN),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()));
        assert_eq!(fields, want);
        assert_eq!(CHECKSUM.len(), 64);

        assert!(!body.contains(API_SECRET), "the api secret is never sent");
        for (_, value) in &request.headers {
            assert!(!value.to_str().unwrap_or_default().contains(API_SECRET));
        }
    })
    .await;
}

#[tokio::test]
async fn ac63_exchange_sent_once_never_retried() {
    within_30s(async {
        let upstream = |status| {
            LoginError::Exchange(KiteError::Upstream {
                status,
                kind: ApiErrorType::Missing,
            })
        };
        for (status, want) in [
            (429, LoginError::Exchange(KiteError::RateLimited)),
            (500, upstream(500)),
            (502, upstream(502)),
            (503, upstream(503)),
            (504, upstream(504)),
        ] {
            let rig =
                rig_with(ResponseTemplate::new(status).insert_header("Retry-After", "1")).await;
            let state = rig.start();
            assert_eq!(rig.complete(REQUEST_TOKEN, &state).await, Some(want));
            assert_eq!(rig.requests().await, 1, "status {status}");
        }
    })
    .await;
}

#[tokio::test]
async fn ac63_exchange_timeout_is_not_retried() {
    within_30s(async {
        let rig = rig_full(
            ok_response().set_delay(Duration::from_secs(5)),
            |c| c.request_timeout_secs = 1,
            FakeStore::default(),
        )
        .await;
        let state = rig.start();
        assert_eq!(
            rig.complete(REQUEST_TOKEN, &state).await,
            Some(LoginError::Exchange(KiteError::Timeout))
        );
        assert_eq!(rig.requests().await, 1);
        assert_eq!(rig.store.saves(), 0);
        assert_eq!(rig.login.status(), LoginStatus::LoggedOut);
        assert_eq!(
            rig.complete(REQUEST_TOKEN, &state).await,
            Some(LoginError::NotStarted)
        );
    })
    .await;
}

// ---------------------------------------------------------------- AC-64 expiry

/// Logs in with the fake clock at `now` and returns the saved expiry as RFC 3339.
async fn expiry_for(hour: u32, minute: u32, now: DateTime<Tz>) -> String {
    let server = MockServer::start().await;
    Mock::given(wiremock::matchers::any())
        .respond_with(ok_response())
        .mount(&server)
        .await;
    let mut config = cfg(&server.uri());
    config.token_expiry_hour_ist = hour;
    config.token_expiry_minute_ist = minute;
    let (store, clock) = (FakeStore::default(), FakeClock::at(now));
    let login = build(&config, &store, &clock).unwrap();
    let state = state_of(&login.start().unwrap().to_string());
    assert_eq!(login.complete(REQUEST_TOKEN, &state).await.err(), None);
    assert_eq!(login.status(), LoginStatus::LoggedIn, "never born expired");
    let (value, expires_at) = store.held().expect("saved");
    assert_eq!(value, ACCESS);
    expires_at.with_timezone(&Kolkata).to_rfc3339()
}

async fn check_expiries(hour: u32, minute: u32, cases: &[(DateTime<Tz>, &str)]) {
    for (now, want) in cases {
        assert_eq!(
            expiry_for(hour, minute, *now).await,
            *want,
            "config {hour:02}:{minute:02}, now {now}"
        );
    }
}

#[tokio::test]
async fn ac64_expiry_is_next_configured_time_ist() {
    let config = shipped();
    assert_eq!(
        (config.token_expiry_hour_ist, config.token_expiry_minute_ist),
        (6, 0)
    );
    within_30s(check_expiries(
        6,
        0,
        &[
            (ist(2026, 12, 10, 0, 0, 0), "2026-12-10T06:00:00+05:30"),
            (ist(2026, 12, 10, 5, 59, 0), "2026-12-10T06:00:00+05:30"),
            (ist(2026, 12, 10, 5, 59, 59), "2026-12-10T06:00:00+05:30"),
            (ist(2026, 12, 10, 6, 0, 0), "2026-12-11T06:00:00+05:30"),
            (ist(2026, 12, 10, 6, 0, 1), "2026-12-11T06:00:00+05:30"),
            (ist(2026, 12, 10, 6, 1, 0), "2026-12-11T06:00:00+05:30"),
            (ist(2026, 12, 10, 23, 59, 59), "2026-12-11T06:00:00+05:30"),
        ],
    ))
    .await;
}

#[tokio::test]
async fn ac64_expiry_uses_config_not_literal() {
    within_30s(async {
        check_expiries(
            7,
            30,
            &[
                (ist(2026, 12, 10, 6, 59, 0), "2026-12-10T07:30:00+05:30"),
                (ist(2026, 12, 10, 7, 15, 0), "2026-12-10T07:30:00+05:30"),
                (ist(2026, 12, 10, 7, 29, 0), "2026-12-10T07:30:00+05:30"),
                (ist(2026, 12, 10, 7, 30, 0), "2026-12-11T07:30:00+05:30"),
                (ist(2026, 12, 10, 7, 31, 0), "2026-12-11T07:30:00+05:30"),
            ],
        )
        .await;
        check_expiries(
            0,
            0,
            &[
                (ist(2026, 12, 10, 23, 59, 0), "2026-12-11T00:00:00+05:30"),
                (ist(2026, 12, 10, 0, 0, 0), "2026-12-11T00:00:00+05:30"),
            ],
        )
        .await;
    })
    .await;
}

#[tokio::test]
async fn ac64_expiry_crosses_month_and_year() {
    within_30s(check_expiries(
        6,
        0,
        &[
            (ist(2026, 12, 31, 7, 0, 0), "2027-01-01T06:00:00+05:30"),
            (ist(2028, 2, 28, 7, 0, 0), "2028-02-29T06:00:00+05:30"),
            (ist(2027, 2, 28, 7, 0, 0), "2027-03-01T06:00:00+05:30"),
            // Long past: a hidden wall-clock read cannot give this.
            (ist(2001, 3, 15, 7, 0, 0), "2001-03-16T06:00:00+05:30"),
        ],
    ))
    .await;
}

#[tokio::test]
async fn ac64_expiry_uses_ist_date_not_utc() {
    within_30s(async {
        // 23:00 UTC on the 10th is 04:30 IST on the 11th.
        let utc = chrono_tz::UTC
            .with_ymd_and_hms(2026, 12, 10, 23, 0, 0)
            .unwrap();
        check_expiries(
            6,
            0,
            &[
                (utc.with_timezone(&Kolkata), "2026-12-11T06:00:00+05:30"),
                (utc, "2026-12-11T06:00:00+05:30"),
            ],
        )
        .await;
    })
    .await;
}

#[tokio::test]
async fn ac64_expiry_read_at_exchange_not_at_start() {
    within_30s(async {
        let rig = rig().await;
        rig.clock.set(ist(2026, 12, 10, 5, 58, 0));
        let state = rig.start();
        rig.clock.set(ist(2026, 12, 10, 6, 1, 0));
        assert_eq!(rig.complete(REQUEST_TOKEN, &state).await, None);
        let (_, expires_at) = rig.store.held().unwrap();
        assert_eq!(expires_at, ist(2026, 12, 11, 6, 0, 0));
    })
    .await;
}

// ---------------------------------------------------------------- AC-65 fail closed

/// Every way the exchange can fail, with the exact error it must give.
fn failures() -> Vec<(&'static str, ResponseTemplate, fn(&LoginError) -> bool)> {
    let huge = format!(
        r#"{{"status":"success","data":{{"access_token":"{ACCESS}","pad":"{}"}}}}"#,
        "x".repeat(usize::try_from(MAX_BYTES).unwrap())
    );
    vec![
        (
            "403 TokenException",
            reply(403, r#"{"status":"error","error_type":"TokenException"}"#),
            |e| *e == LoginError::Exchange(KiteError::LoginRequired),
        ),
        (
            "400",
            reply(400, r#"{"status":"error","error_type":"InputException"}"#),
            |e| {
                *e == LoginError::Exchange(KiteError::Rejected {
                    status: 400,
                    kind: ApiErrorType::Input,
                })
            },
        ),
        (
            "503 with a token in the body",
            reply(503, &success_body()),
            |e| {
                matches!(
                    e,
                    LoginError::Exchange(KiteError::Upstream { status: 503, .. })
                )
            },
        ),
        ("body over the cap", reply(200, &huge), |e| {
            *e == LoginError::Exchange(KiteError::TooLarge { limit: MAX_BYTES })
        }),
        ("bad JSON", reply(200, "<html>nope"), |e| {
            matches!(e, LoginError::Exchange(KiteError::Decode { .. }))
        }),
        ("empty body", reply(200, ""), |e| {
            matches!(e, LoginError::Exchange(KiteError::Decode { .. }))
        }),
        (
            "status=error with a token present",
            reply(
                200,
                &format!(
                    r#"{{"status":"error","error_type":"TokenException","data":{{"access_token":"{ACCESS}"}}}}"#
                ),
            ),
            |e| {
                *e == LoginError::Exchange(KiteError::Rejected {
                    status: 200,
                    kind: ApiErrorType::Token,
                })
            },
        ),
        (
            "no access_token",
            reply(200, r#"{"status":"success","data":{"user_id":"AB1234"}}"#),
            |e| *e == LoginError::BadResponse,
        ),
        (
            "empty access_token",
            reply(200, r#"{"status":"success","data":{"access_token":""}}"#),
            |e| *e == LoginError::BadResponse,
        ),
        (
            "blank access_token",
            reply(200, r#"{"status":"success","data":{"access_token":"  "}}"#),
            |e| *e == LoginError::BadResponse,
        ),
        (
            "data null",
            reply(200, r#"{"status":"success","data":null}"#),
            unusable_token,
        ),
        (
            "access_token not a string",
            reply(200, r#"{"status":"success","data":{"access_token":12345}}"#),
            unusable_token,
        ),
    ]
}

/// Valid JSON with no usable token: either category says so.
fn unusable_token(error: &LoginError) -> bool {
    matches!(
        error,
        LoginError::BadResponse | LoginError::Exchange(KiteError::Decode { .. })
    )
}

#[tokio::test]
async fn ac65_exchange_failure_saves_nothing() {
    within_30s(async {
        for (what, response, is_expected) in failures() {
            // The store already holds an older, expired token; it must survive untouched.
            let old_expiry = ist(2026, 12, 10, 6, 0, 0);
            let rig = rig_full(response, |_| {}, FakeStore::holding(OLD_ACCESS, old_expiry)).await;
            let state = rig.start();
            let error = rig.complete(REQUEST_TOKEN, &state).await.expect(what);
            assert!(is_expected(&error), "{what}: {error:?}");
            assert_eq!(rig.login.status(), LoginStatus::LoggedOut, "{what}");
            assert_eq!(rig.store.saves(), 0, "{what}");
            assert_eq!(rig.store.clears(), 0, "{what}");
            assert_eq!(
                rig.store.held(),
                Some((OLD_ACCESS.to_owned(), old_expiry)),
                "{what}"
            );
            assert_eq!(
                rig.complete(REQUEST_TOKEN, &state).await,
                Some(LoginError::NotStarted),
                "{what}: the owner starts again"
            );
            assert_eq!(rig.requests().await, 1, "{what}");
        }
    })
    .await;
}

#[tokio::test]
async fn ac65_redirect_is_not_followed() {
    within_30s(async {
        let target = MockServer::start().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(ok_response())
            .mount(&target)
            .await;
        let location = format!("{}/session/token", target.uri());
        for status in [302, 307, 308] {
            let rig = rig_with(
                ResponseTemplate::new(status).insert_header("Location", location.as_str()),
            )
            .await;
            let state = rig.start();
            assert_eq!(
                rig.complete(REQUEST_TOKEN, &state).await,
                Some(LoginError::Exchange(KiteError::Redirect { status }))
            );
            assert!(target.received_requests().await.unwrap().is_empty());
            assert_eq!(rig.requests().await, 1);
            assert_eq!(rig.store.saves(), 0);
            assert_eq!(rig.login.status(), LoginStatus::LoggedOut);
        }
    })
    .await;
}

#[tokio::test]
async fn ac65_save_failure_stays_logged_out() {
    within_30s(async {
        for failure in [TokenError::Unavailable, TokenError::Corrupt] {
            let old_expiry = ist(2026, 12, 10, 6, 0, 0);
            let rig = rig_full(
                ok_response(),
                |_| {},
                FakeStore::holding(OLD_ACCESS, old_expiry),
            )
            .await;
            rig.store.fail_save(failure);
            let state = rig.start();
            assert_eq!(
                rig.complete(REQUEST_TOKEN, &state).await,
                Some(LoginError::Store(failure))
            );
            assert_eq!(rig.login.status(), LoginStatus::LoggedOut);
            assert_eq!(rig.store.saves(), 1, "tried once");
            // With no valid token held, clearing the expired one is allowed but not required.
            assert!(
                rig.store
                    .held()
                    .is_none_or(|held| held == (OLD_ACCESS.to_owned(), old_expiry)),
                "the new token is not stored"
            );
            assert_eq!(
                rig.complete(REQUEST_TOKEN, &state).await,
                Some(LoginError::NotStarted)
            );
            assert_eq!(rig.requests().await, 1);
            assert!(rig.login.start().is_ok(), "not left busy");
        }
    })
    .await;
}

// ---------------------------------------------------------------- AC-66 status, restore, logout

#[tokio::test]
async fn ac66_status_expires_by_clock() {
    within_30s(async {
        let rig = rig().await;
        assert_eq!(rig.login.status(), LoginStatus::LoggedOut);
        rig.log_in().await;
        let expiry = ist(2026, 12, 11, 6, 0, 0);
        let loads = rig.store.loads();
        for (now, want) in [
            (ist(2026, 12, 11, 5, 59, 59), LoginStatus::LoggedIn),
            (expiry, LoginStatus::LoggedOut),
            (ist(2026, 12, 11, 6, 0, 1), LoginStatus::LoggedOut),
            (ist(2026, 12, 12, 5, 0, 0), LoginStatus::LoggedOut),
            // Recomputed on every call, never latched.
            (ist(2026, 12, 11, 5, 59, 59), LoginStatus::LoggedIn),
        ] {
            rig.clock.set(now);
            assert_eq!(rig.login.status(), want, "{now}");
        }
        assert_eq!(rig.store.loads(), loads, "status reads no store");
        assert_eq!(rig.store.saves(), 1);
        assert_eq!(rig.store.clears(), 0);
        assert_eq!(rig.requests().await, 1, "status calls nothing");
    })
    .await;
}

#[tokio::test]
async fn ac66_restore_fails_closed() {
    within_30s(async {
        let now = morning();
        let second = chrono::Duration::seconds(1);
        let cases = [
            (
                "valid",
                FakeStore::holding(ACCESS, ist(2026, 12, 11, 6, 0, 0)),
                LoginStatus::LoggedIn,
            ),
            (
                "one second left",
                FakeStore::holding(ACCESS, now + second),
                LoginStatus::LoggedIn,
            ),
            (
                "expires now",
                FakeStore::holding(ACCESS, now),
                LoginStatus::LoggedOut,
            ),
            (
                "expired",
                FakeStore::holding(ACCESS, now - second),
                LoginStatus::LoggedOut,
            ),
            ("none", FakeStore::default(), LoginStatus::LoggedOut),
        ];
        for (what, store, want) in cases {
            let held = store.held();
            let rig = rig_full(ok_response(), |_| {}, store).await;
            assert_eq!(
                rig.login.status(),
                LoginStatus::LoggedOut,
                "{what}: before restore"
            );
            rig.restore().await;
            assert_eq!(rig.login.status(), want, "{what}");
            assert_eq!(rig.store.loads(), 1, "{what}");
            assert_eq!(rig.store.saves(), 0, "{what}");
            assert_eq!(rig.store.clears(), 0, "{what}");
            assert_eq!(rig.store.held(), held, "{what}");
            assert_eq!(rig.requests().await, 0, "{what}");
        }

        for error in [TokenError::Unavailable, TokenError::Corrupt] {
            let store = FakeStore::holding(ACCESS, ist(2026, 12, 11, 6, 0, 0));
            store.fail_load(error);
            let rig = rig_full(ok_response(), |_| {}, store).await;
            rig.restore().await;
            assert_eq!(rig.login.status(), LoginStatus::LoggedOut, "{error:?}");
            assert_eq!(rig.store.saves(), 0, "{error:?}");
            assert_eq!(
                rig.store.clears(),
                0,
                "{error:?}: never repaired or deleted"
            );
        }
    })
    .await;
}

#[tokio::test]
async fn ac66_restored_token_expires_by_clock() {
    within_30s(async {
        let expiry = ist(2026, 12, 11, 6, 0, 0);
        let rig = rig_full(ok_response(), |_| {}, FakeStore::holding(ACCESS, expiry)).await;
        rig.restore().await;
        assert_eq!(rig.login.status(), LoginStatus::LoggedIn);
        rig.clock.set(expiry);
        assert_eq!(rig.login.status(), LoginStatus::LoggedOut);
    })
    .await;
}

#[tokio::test]
async fn ac66_logout_clears_the_store_and_logs_out() {
    within_30s(async {
        let rig = rig().await;
        rig.log_in().await;
        assert_eq!(rig.logout().await, None);
        assert_eq!(rig.login.status(), LoginStatus::LoggedOut);
        assert_eq!(rig.store.clears(), 1);
        assert_eq!(rig.store.held(), None);
        rig.restore().await;
        assert_eq!(
            rig.login.status(),
            LoginStatus::LoggedOut,
            "stays out after a restore"
        );
    })
    .await;
}

#[tokio::test]
async fn ac66_logout_failure_is_an_error() {
    within_30s(async {
        let rig = rig().await;
        rig.log_in().await;
        let held = rig.store.held();
        for failure in [TokenError::Unavailable, TokenError::Corrupt] {
            rig.store.fail_clear(Some(failure));
            assert_eq!(rig.logout().await, Some(LoginError::Store(failure)));
            assert_eq!(
                rig.login.status(),
                LoginStatus::LoggedIn,
                "status unchanged"
            );
            assert_eq!(rig.store.held(), held);
        }
        assert_eq!(rig.store.clears(), 2);
        rig.store.fail_clear(None);
        assert_eq!(rig.logout().await, None, "a later logout works");
        assert_eq!(rig.login.status(), LoginStatus::LoggedOut);
    })
    .await;
}

/// Logout always asks the store, even when the app thinks it is logged out: a token may be on
/// disk (not yet restored, or expired).
#[tokio::test]
async fn ac66_logout_while_logged_out_still_clears() {
    within_30s(async {
        let expiry = ist(2026, 12, 11, 6, 0, 0);
        let rig = rig_full(ok_response(), |_| {}, FakeStore::holding(ACCESS, expiry)).await;
        assert_eq!(rig.logout().await, None);
        assert_eq!(rig.store.clears(), 1);
        assert_eq!(rig.store.held(), None);
    })
    .await;
}

// ---------------------------------------------------------------- AC-67 secrecy

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Capture {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

impl io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
    type Writer = Capture;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn assert_clean(what: &str, text: &str) {
    for (name, secret) in [
        ("api secret", API_SECRET),
        ("request token", REQUEST_TOKEN),
        ("checksum", CHECKSUM),
        ("access token", ACCESS),
        ("upstream body", BODY_SENTINEL),
        ("login URL query", "redirect_params"),
    ] {
        assert!(!text.contains(secret), "{what} leaks the {name}");
    }
}

fn shown(error: &LoginError) -> String {
    let mut text = format!("{error} {error:?} {error:#?}");
    let mut source = std::error::Error::source(error);
    while let Some(inner) = source {
        text.push_str(&format!(" {inner} {inner:?}"));
        source = inner.source();
    }
    text
}

#[tokio::test]
async fn ac67_login_never_logs_secrets() {
    let capture = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(capture.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let mut states = Vec::new();

    within_30s(async {
        let leaky_success = format!(
            r#"{{"status":"success","data":{{"access_token":"{ACCESS}","note":"{BODY_SENTINEL}"}}}}"#
        );
        let leaky_error = format!(
            r#"{{"status":"error","error_type":"{BODY_SENTINEL}","message":"{BODY_SENTINEL} {REQUEST_TOKEN} {CHECKSUM}"}}"#
        );
        let responses = [
            ("success", reply(200, &leaky_success), false),
            ("403", reply(403, &leaky_error), false),
            ("500", reply(500, &leaky_error), false),
            ("bad JSON", reply(200, &format!("{BODY_SENTINEL} {ACCESS}")), false),
            (
                "wrong type",
                reply(200, &format!(r#"{{"status":"success","data":"{BODY_SENTINEL}{ACCESS}"}}"#)),
                false,
            ),
            ("save failure", reply(200, &leaky_success), true),
            (
                "token not a string",
                reply(200, &format!(r#"{{"status":"success","data":{{"access_token":["{ACCESS}"]}}}}"#)),
                false,
            ),
            (
                "timeout",
                reply(200, &leaky_success).set_delay(Duration::from_secs(5)),
                false,
            ),
        ];
        for (what, response, save_fails) in responses {
            let rig = rig_full(response, |c| c.request_timeout_secs = 1, FakeStore::default()).await;
            if save_fails {
                rig.store.fail_save(TokenError::Unavailable);
            }
            assert_clean(what, &format!("{:?}", rig.login));
            let state = rig.start();
            states.push(state.clone());
            let pending = format!("{:?} {:#?}", rig.login, rig.login);
            assert_clean(what, &pending);
            assert!(!pending.contains(&state), "{what}: Debug shows the nonce");
            let error = rig.complete(REQUEST_TOKEN, &state).await;
            assert_eq!(error.is_none(), what == "success", "{what}");
            if let Some(error) = error {
                assert_clean(what, &shown(&error));
                assert!(!shown(&error).contains(&state), "{what}: error shows the nonce");
            }
            assert_clean(what, &format!("{:?} {:#?}", rig.login, rig.login));
            assert_clean(what, &format!("{:?}", rig.login.status()));
            rig.restore().await;
            rig.store.fail_clear(Some(TokenError::Unavailable));
            if let Some(error) = rig.logout().await {
                assert_clean(what, &shown(&error));
            }
        }

        // A transport failure: nothing listens on port 1.
        let store = FakeStore::default();
        let login = build(&cfg("http://127.0.0.1:1"), &store, &FakeClock::at(morning())).unwrap();
        let state = state_of(login.start().unwrap().as_str());
        states.push(state.clone());
        let error = login.complete(REQUEST_TOKEN, &state).await.unwrap_err();
        assert_eq!(error, LoginError::Exchange(KiteError::Transport));
        assert_clean("transport", &shown(&error));

        // Refusals that were handed a secret do not echo it.
        let rig = rig().await;
        let error = rig.complete(REQUEST_TOKEN, "nope").await.unwrap();
        assert_clean("not started", &shown(&error));
        let _state = rig.start();
        let error = rig.complete(REQUEST_TOKEN, "nope").await.unwrap();
        assert_clean("state mismatch", &shown(&error));
        let state = rig.start();
        let error = rig
            .complete(&format!("{REQUEST_TOKEN}&"), &state)
            .await
            .unwrap();
        assert_clean("bad request token", &shown(&error));
    })
    .await;

    let logs = capture.text();
    // Positive control: the capture works and the exchange path says something.
    assert!(
        logs.contains("bazaar_data::kite"),
        "no log line from the kite module was captured"
    );
    assert_clean("logs", &logs);
    for state in states {
        assert!(!logs.contains(&state), "logs show a state nonce");
    }
}

// ---------------------------------------------------------------- tech lead decisions (AC-65, AC-66)

const NEXT_CUTOFF: (i32, u32, u32) = (2026, 12, 11);

/// A rig whose store holds a still-valid token that has been restored.
async fn rig_holding_valid(response: ResponseTemplate) -> Rig {
    let (y, mo, d) = NEXT_CUTOFF;
    let store = FakeStore::holding(OLD_ACCESS, ist(y, mo, d, 6, 0, 0));
    let rig = rig_full(response, |_| {}, store).await;
    assert_eq!(rig.restore().await, LoginStatus::LoggedIn);
    rig
}

/// What a restarted app would say, over the same store and clock.
async fn fresh_restore(rig: &Rig) -> LoginStatus {
    let again = build(&cfg(&rig.server.uri()), &rig.store, &rig.clock).unwrap();
    let said = again.restore().await.unwrap();
    assert_eq!(again.status(), said);
    said
}

#[tokio::test]
async fn ac65_failed_relogin_memory_and_store_agree() {
    within_30s(async {
        // (a) The exchange fails: no new token was issued, so the old one stays everywhere.
        for (what, response, is_expected) in failures() {
            let rig = rig_holding_valid(response).await;
            let held = rig.store.held();
            let state = rig.start();
            assert_eq!(
                rig.login.status(),
                LoginStatus::LoggedIn,
                "{what}: start() never drops the held token"
            );
            let error = rig.complete(REQUEST_TOKEN, &state).await.expect(what);
            assert!(is_expected(&error), "{what}: {error:?}");
            assert_eq!(rig.login.status(), LoginStatus::LoggedIn, "{what}");
            assert_eq!(rig.store.saves(), 0, "{what}");
            assert_eq!(rig.store.clears(), 0, "{what}");
            assert_eq!(rig.store.held(), held, "{what}");
            assert_eq!(fresh_restore(&rig).await, LoginStatus::LoggedIn, "{what}");
            // Only until that token's own expiry.
            rig.clock.set(ist(2026, 12, 11, 6, 0, 0));
            assert_eq!(rig.login.status(), LoginStatus::LoggedOut, "{what}");
        }

        // (b) The save fails after a good exchange: drop the held token and clear once.
        for failure in [TokenError::Unavailable, TokenError::Corrupt] {
            let rig = rig_holding_valid(ok_response()).await;
            rig.store.fail_save(failure);
            let state = rig.start();
            assert_eq!(
                rig.complete(REQUEST_TOKEN, &state).await,
                Some(LoginError::Store(failure))
            );
            assert_eq!(rig.login.status(), LoginStatus::LoggedOut, "{failure:?}");
            assert_eq!(rig.store.saves(), 1, "{failure:?}");
            assert_eq!(rig.store.clears(), 1, "{failure:?}: clear once");
            assert_eq!(rig.store.held(), None, "{failure:?}");
            assert_eq!(
                fresh_restore(&rig).await,
                LoginStatus::LoggedOut,
                "{failure:?}: a restart agrees"
            );
        }

        // (c) The clear fails too: a Store error and LoggedOut in the running app.
        let rig = rig_holding_valid(ok_response()).await;
        rig.store.fail_save(TokenError::Unavailable);
        rig.store.fail_clear(Some(TokenError::Unavailable));
        let state = rig.start();
        assert_eq!(
            rig.complete(REQUEST_TOKEN, &state).await,
            Some(LoginError::Store(TokenError::Unavailable))
        );
        assert_eq!(rig.login.status(), LoginStatus::LoggedOut);
        assert_eq!(rig.store.clears(), 1, "tried once, not in a loop");
        assert_eq!(
            rig.complete(REQUEST_TOKEN, &state).await,
            Some(LoginError::NotStarted)
        );
        assert!(rig.login.start().is_ok(), "not left busy");
    })
    .await;
}

#[tokio::test]
async fn ac66_restore_refuses_expiry_beyond_next_cutoff() {
    within_30s(async {
        let second = chrono::Duration::seconds(1);
        let default: fn(&mut KiteSection) = |_| {};
        let half_past_seven: fn(&mut KiteSection) = |c| {
            c.token_expiry_hour_ist = 7;
            c.token_expiry_minute_ist = 30;
        };
        // (config, now, the next configured expiry strictly after now)
        let cases = [
            (default, morning(), ist(2026, 12, 11, 6, 0, 0)),
            (
                default,
                ist(2026, 12, 10, 5, 0, 0),
                ist(2026, 12, 10, 6, 0, 0),
            ),
            (
                default,
                ist(2026, 12, 10, 6, 0, 0),
                ist(2026, 12, 11, 6, 0, 0),
            ),
            (half_past_seven, morning(), ist(2026, 12, 11, 7, 30, 0)),
        ];
        for (config, now, cutoff) in cases {
            for (expires_at, want) in [
                (cutoff, LoginStatus::LoggedIn),
                (cutoff + second, LoginStatus::LoggedOut),
                (cutoff + chrono::Duration::days(1), LoginStatus::LoggedOut),
                (ist(2099, 1, 1, 6, 0, 0), LoginStatus::LoggedOut),
            ] {
                let store = FakeStore::holding(ACCESS, expires_at);
                let rig = rig_full(ok_response(), config, store).await;
                rig.clock.set(now);
                assert_eq!(rig.restore().await, want, "now {now}, stored {expires_at}");
                assert_eq!(rig.login.status(), want, "now {now}, stored {expires_at}");
                assert_eq!(rig.store.clears(), 0, "the store is not cleared");
                assert_eq!(rig.store.saves(), 0);
                assert_eq!(rig.store.held(), Some((ACCESS.to_owned(), expires_at)));
            }
        }
    })
    .await;
}

#[tokio::test]
async fn ac66_logout_refused_while_exchanging() {
    within_30s(async {
        // While the HTTP exchange is in flight, with an older valid session held.
        let rig = rig_holding_valid(ok_response().set_delay(Duration::from_millis(800))).await;
        let held = rig.store.held();
        let loads = rig.store.loads();
        let state = rig.start();
        let running = rig.login.complete(REQUEST_TOKEN, &state);
        tokio::pin!(running);
        tokio::select! {
            biased;
            _ = &mut running => panic!("the exchange ended before the server answered"),
            () = wait_for_request(&rig.server) => {}
        }
        assert_eq!(rig.logout().await, Some(LoginError::Busy));
        assert_eq!(rig.login.restore().await, Err(LoginError::Busy));
        assert_eq!(rig.store.clears(), 0, "Busy changes nothing");
        assert_eq!(rig.store.loads(), loads, "Busy changes nothing");
        assert_eq!(rig.store.held(), held);
        assert_eq!(rig.login.status(), LoginStatus::LoggedIn);
        assert_eq!(running.await.err(), None);
        assert_eq!(rig.logout().await, None, "works once the exchange ended");
        assert_eq!(rig.login.status(), LoginStatus::LoggedOut);

        // While the save is still running.
        let rig = self::rig().await;
        rig.store.0.gate_save.store(true, Ordering::SeqCst);
        let state = rig.start();
        let running = rig.login.complete(REQUEST_TOKEN, &state);
        tokio::pin!(running);
        tokio::select! {
            biased;
            _ = &mut running => panic!("complete returned before save did"),
            () = rig.store.0.save_entered.notified() => {}
        }
        assert_eq!(rig.logout().await, Some(LoginError::Busy));
        assert_eq!(rig.login.restore().await, Err(LoginError::Busy));
        assert_eq!(rig.store.clears(), 0);
        assert_eq!(rig.store.loads(), 0);
        rig.store.0.release_save.notify_one();
        assert_eq!(running.await.err(), None);
        assert_eq!(rig.login.status(), LoginStatus::LoggedIn);
    })
    .await;
}

#[tokio::test]
async fn ac66_callback_after_logout_is_not_started() {
    within_30s(async {
        let rig = rig().await;
        let state = rig.start();
        assert_eq!(rig.logout().await, None);
        assert_eq!(
            rig.complete(REQUEST_TOKEN, &state).await,
            Some(LoginError::NotStarted)
        );
        assert_eq!(rig.requests().await, 0);
        assert_eq!(rig.store.saves(), 0);
        assert_eq!(rig.login.status(), LoginStatus::LoggedOut);
    })
    .await;
}

// ---------------------------------------------------------------- security list extras

#[tokio::test]
async fn ac61_api_key_with_an_ampersand_stays_one_value() {
    let key = "ab&v=9#x";
    let login = build_with(
        &cfg("http://127.0.0.1:9"),
        &FakeStore::default(),
        &FakeClock::at(morning()),
        key,
        API_SECRET,
    )
    .unwrap();
    let url = login.start().unwrap();
    assert_eq!(query(&url, "api_key"), [key]);
    assert_eq!(query(&url, "v"), ["3"]);
    assert_eq!(url.query_pairs().count(), 3);
    assert_eq!(url.fragment(), None);
}

#[tokio::test]
async fn ac63_checksum_second_vector() {
    within_30s(async {
        let server = MockServer::start().await;
        Mock::given(wiremock::matchers::any())
            .respond_with(ok_response())
            .mount(&server)
            .await;
        let login = build_with(
            &cfg(&server.uri()),
            &FakeStore::default(),
            &FakeClock::at(morning()),
            "kitekey0001",
            "apisecret0003",
        )
        .unwrap();
        let state = state_of(login.start().unwrap().as_str());
        assert_eq!(login.complete("reqTok0002", &state).await.err(), None);
        let requests = server.received_requests().await.unwrap();
        let body = String::from_utf8(requests[0].body.clone()).unwrap();
        assert!(
            body.split('&').any(|field| field
                == "checksum=4984a5c341f67b1a7083ea8810a1f72f0db217c88f32f4cde9c81acbdb6c0dc7"),
            "api key + request token + api secret, lowercase hex"
        );
    })
    .await;
}

#[tokio::test]
async fn ac63_dropped_connection_is_not_retried() {
    within_30s(async {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let connections = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&connections);
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let Ok(mut socket) = socket else { break };
                seen.fetch_add(1, Ordering::SeqCst);
                let _read = io::Read::read(&mut socket, &mut [0; 4096]);
            } // each socket is closed here with no reply
        });
        let store = FakeStore::default();
        let login = build(&cfg(&base), &store, &FakeClock::at(morning())).unwrap();
        let state = state_of(login.start().unwrap().as_str());
        assert_eq!(
            login.complete(REQUEST_TOKEN, &state).await.err(),
            Some(LoginError::Exchange(KiteError::Transport))
        );
        // Long enough for a retry (backoff 50 ms) to have shown up.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(connections.load(Ordering::SeqCst), 1);
        assert_eq!(store.saves(), 0);
        assert_eq!(login.status(), LoginStatus::LoggedOut);
    })
    .await;
}

#[tokio::test]
async fn ac65_chunked_body_over_the_cap_is_refused() {
    within_30s(async {
        let body = format!(
            r#"{{"status":"success","data":{{"access_token":"{ACCESS}","pad":"{}"}}}}"#,
            "x".repeat(usize::try_from(MAX_BYTES).unwrap())
        );
        let reply = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
            body.len()
        );
        let base = raw_server(reply, 500);
        let store = FakeStore::default();
        let login = build(&cfg(&base), &store, &FakeClock::at(morning())).unwrap();
        let state = state_of(login.start().unwrap().as_str());
        assert_eq!(
            login.complete(REQUEST_TOKEN, &state).await.err(),
            Some(LoginError::Exchange(KiteError::TooLarge { limit: MAX_BYTES }))
        );
        assert_eq!(store.saves(), 0);
        assert_eq!(login.status(), LoginStatus::LoggedOut);
    })
    .await;
}
