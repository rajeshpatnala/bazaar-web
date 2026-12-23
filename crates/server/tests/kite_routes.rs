//! LIVE slice 7 acceptance tests (AC-71..AC-75): the Kite callback, login-url and status routes.
//! Written before the code.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines
)]

mod common;
mod kite_rig;

use std::sync::{Arc, atomic::Ordering};
use std::time::Duration;

use axum::{
    body::Body,
    http::{Method, Request, Response, header},
};
use bazaar_core::{
    config::{DataConfig, parse_str},
    ports::{TokenError, TokenStore},
    secret::{AccessToken, Secret},
    testutil::FakeClock,
};
use bazaar_data::kite::{
    KiteClient, KiteError, KiteLogin, LoginError, LoginStatus, MAX_REQUEST_TOKEN_LEN,
};
use bazaar_server::{
    kite::KiteAuth,
    openapi,
    security::{CSRF_HEADER, EXEMPT_PATHS},
};
use chrono::DateTime;
use chrono_tz::Tz;
use common::{HOST, ORIGIN, TestApp, body_bytes, body_json};
use kite_rig::{
    ACCESS, API_KEY, API_SECRET, BODY_SENTINEL, CALLBACK, LOGIN_URL, OLD_ACCESS, REQUEST_TOKEN,
    Rig, STATUS, ist, logged_out, nonce_of, query, whole,
};
use serde_json::{Value, json};
use tokio::sync::Notify;

/// The one code for every state or request-token refusal. Not the generic `bad_request`, so a
/// query-parse failure cannot pass for a login rule.
const REJECTED: &str = "kite_callback_rejected";

async fn assert_problem(res: Response<Body>, status: u16, code: &str, case: &str) {
    assert_eq!(res.status().as_u16(), status, "{case}");
    assert_eq!(body_json(res).await["code"], code, "{case}");
}

/// 400 [`REJECTED`], nothing sent to Kite, nothing written, login status unchanged.
async fn assert_refused(rig: &Rig, q: &str, case: &str) {
    let (sent, saves, clears) = (rig.exchanges(), rig.kite.saves(), rig.kite.clears());
    let status = rig.kite.status();
    let held = rig.kite.held_value();
    assert_problem(rig.callback(q).await, 400, REJECTED, case).await;
    assert_eq!(rig.exchanges(), sent, "{case}: exchange sent");
    assert_eq!(rig.kite.saves(), saves, "{case}: saved");
    assert_eq!(rig.kite.clears(), clears, "{case}: cleared");
    assert_eq!(rig.kite.held_value(), held, "{case}: store changed");
    assert_eq!(rig.kite.status(), status, "{case}: status changed");
}

fn request(method: Method, uri: &str, headers: &[(&str, &str)]) -> Request<Body> {
    let mut b = Request::builder().method(method).uri(uri);
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    b.body(Body::empty()).unwrap()
}

// ------------------------------------------------------------------ AC-71

async fn signalled(what: &str, signal: &Notify) {
    tokio::time::timeout(Duration::from_secs(5), signal.notified())
        .await
        .unwrap_or_else(|_| panic!("never happened: {what}"));
}

/// Send the callback, wait until it reaches `gate`, then drop the request as a closed browser
/// would.
async fn disconnect_at(rig: &Rig, q: &str, gate: &Notify) {
    let router = rig.app.router.clone();
    let req = request(Method::GET, &format!("{CALLBACK}?{q}"), &[("host", HOST)]);
    let browser = tokio::spawn(async move { tower::ServiceExt::oneshot(router, req).await });
    signalled("the exchange reaching the gate", gate).await;
    assert!(!browser.is_finished(), "answered before the disconnect");
    browser.abort();
    assert!(browser.await.unwrap_err().is_cancelled());
}

#[tokio::test]
async fn callback_disconnect_mid_exchange_still_saves_and_logs_in() {
    let rig = Rig::new();
    rig.kite.gate_exchange.store(true, Ordering::SeqCst);
    let nonce = rig.start();
    // Dropped after the exchange was sent and before Kite replied.
    disconnect_at(
        &rig,
        &query(REQUEST_TOKEN, &nonce),
        &rig.kite.exchange_entered,
    )
    .await;
    assert_eq!(rig.kite.saves(), 0, "disconnected before Kite replied");
    rig.kite.release_exchange.notify_one();
    signalled(
        "the exchange finishing after the disconnect",
        &rig.kite.finished,
    )
    .await;
    assert_eq!(rig.kite.saves(), 1);
    assert_eq!(rig.kite.held_value().as_deref(), Some(ACCESS));
    assert_eq!(rig.kite.status(), LoginStatus::LoggedIn);
    assert_eq!(rig.exchanges(), 1);
}

#[tokio::test]
async fn callback_disconnect_mid_save_ac71_still_saves_and_logs_in() {
    let rig = Rig::new();
    rig.kite.gate_save.store(true, Ordering::SeqCst);
    let nonce = rig.start();
    disconnect_at(&rig, &query(REQUEST_TOKEN, &nonce), &rig.kite.save_entered).await;
    rig.kite.release_save.notify_one();
    signalled(
        "the save finishing after the disconnect",
        &rig.kite.finished,
    )
    .await;
    assert_eq!(rig.kite.held_value().as_deref(), Some(ACCESS));
    assert_eq!(rig.kite.status(), LoginStatus::LoggedIn);
}

#[tokio::test]
async fn callback_disconnect_ac71_failed_save_still_clears_the_old_token() {
    let rig = Rig::new();
    rig.hold_old_token();
    rig.kite.gate_save.store(true, Ordering::SeqCst);
    rig.kite.fail_save.store(true, Ordering::SeqCst);
    let nonce = rig.start();
    disconnect_at(&rig, &query(REQUEST_TOKEN, &nonce), &rig.kite.save_entered).await;
    rig.kite.release_save.notify_one();
    signalled("the clear after the disconnect", &rig.kite.finished).await;
    assert_eq!(rig.kite.clears(), 1);
    assert_eq!(rig.kite.held_value(), None);
    assert_eq!(rig.kite.status(), LoginStatus::LoggedOut);
}

// ------------------------------------------------------------------ AC-72

#[tokio::test]
async fn callback_reply_after_cutoff_says_login_required() {
    let rig = Rig::new();
    let cookie = rig.app.login().await;
    rig.clock.set(ist(6, 5, 59, 59));
    *rig.kite.on_save_set_clock.lock().unwrap() = Some(ist(6, 6, 0, 1));
    let nonce = rig.start();

    let res = rig.callback(&query(REQUEST_TOKEN, &nonce)).await;
    assert_eq!(res.status(), 200);
    let answer = whole(res).await.to_lowercase();
    assert!(answer.contains("login required"), "{answer}");
    // `complete` did return Ok: the exchange ran and the token was saved.
    assert_eq!(rig.exchanges(), 1);
    assert_eq!(rig.kite.saves(), 1);
    assert_eq!(rig.status_json(&cookie).await, logged_out());
}

// ------------------------------------------------------------------ AC-73

#[tokio::test]
async fn callback_accepts_kite_extra_params() {
    let rig = Rig::new();
    let cookie = rig.app.login().await;
    let nonce = rig.start_with(&cookie).await;
    // The real redirect: no cookie, no Origin, Kite's own parameters.
    let q = format!(
        "action=login&type=login&status=success&{}",
        query(REQUEST_TOKEN, &nonce)
    );
    let res = rig.callback(&q).await;
    assert_eq!(res.status(), 200);
    let answer = whole(res).await.to_lowercase();
    assert!(!answer.contains("login required"), "{answer}");
    assert!(!answer.contains("login failed"), "{answer}");
    assert_eq!(
        *rig.kite.calls.lock().unwrap(),
        [(REQUEST_TOKEN.to_owned(), nonce)]
    );
    assert_eq!(rig.exchanges(), 1);
    assert_eq!(rig.kite.saves(), 1);
    assert_eq!(rig.kite.held_value().as_deref(), Some(ACCESS));
    assert_eq!(rig.kite.status(), LoginStatus::LoggedIn);
}

#[tokio::test]
async fn callback_without_started_login_is_400_no_side_effect() {
    let unknown = "ab".repeat(32);
    // No login was ever started, logged out and then logged in.
    let rig = Rig::new();
    assert_refused(&rig, &query(REQUEST_TOKEN, &unknown), "not started").await;
    rig.hold_old_token();
    assert_refused(
        &rig,
        &query(REQUEST_TOKEN, &unknown),
        "not started, logged in",
    )
    .await;
    assert_eq!(rig.kite.held_value().as_deref(), Some(OLD_ACCESS));

    // A login is waiting; each case has exactly one thing wrong. `{n}` is the right state.
    let t = REQUEST_TOKEN;
    let cases: [(&str, String); 12] = [
        ("no query", String::new()),
        ("missing state", format!("request_token={t}")),
        ("blank state", query(t, "")),
        ("spaces state", query(t, "%20%20")),
        ("unknown state", query(t, &unknown)),
        ("one char changed", query(t, "{changed}")),
        ("server nonce, not the login's", query(t, "{server}")),
        (
            "repeated state",
            format!("request_token={t}&state={{n}}&state={unknown}"),
        ),
        ("missing token", "state={n}".to_owned()),
        ("blank token", query("", "{n}")),
        ("spaces token", query("%20%20", "{n}")),
        (
            "kite cancel",
            "action=login&status=cancelled&state={n}".to_owned(),
        ),
    ];
    for (case, template) in cases {
        let rig = Rig::new();
        rig.hold_old_token();
        let n = rig.start();
        let last = if n.ends_with('0') { "1" } else { "0" };
        let changed = format!("{}{last}", &n[..n.len() - 1]);
        let server = rig.app.security.mint_kite_nonce().unwrap();
        let q = template
            .replace("{changed}", &changed)
            .replace("{server}", &server)
            .replace("{n}", &n);
        assert_refused(&rig, &q, case).await;
    }
}

#[tokio::test]
async fn callback_replay_is_400() {
    // After a success.
    let rig = Rig::new();
    let nonce = rig.start();
    let q = query(REQUEST_TOKEN, &nonce);
    assert_eq!(rig.callback(&q).await.status(), 200);
    assert_refused(&rig, &q, "replay after success").await;
    assert_eq!(rig.exchanges(), 1);
    assert_eq!(rig.kite.saves(), 1);
    assert_eq!(rig.kite.status(), LoginStatus::LoggedIn);

    // After a failed exchange.
    let rig = Rig::failing(LoginError::Exchange(KiteError::Timeout));
    let nonce = rig.start();
    let q = query(REQUEST_TOKEN, &nonce);
    assert_problem(rig.callback(&q).await, 502, "kite_login_failed", "first").await;
    assert_refused(&rig, &q, "replay after failure").await;
    assert_eq!(rig.exchanges(), 1);

    // After a wrong state: the nonce is used up (AC-62).
    let rig = Rig::new();
    let nonce = rig.start();
    assert_refused(&rig, &query(REQUEST_TOKEN, &"ab".repeat(32)), "wrong state").await;
    assert_refused(&rig, &query(REQUEST_TOKEN, &nonce), "right state, too late").await;

    // An older link, replaced by a newer one.
    let rig = Rig::new();
    let old = rig.start();
    let new = rig.start();
    assert_ne!(old, new);
    assert_refused(&rig, &query(REQUEST_TOKEN, &old), "replaced state").await;
}

/// While the first exchange runs: a replayed callback is refused, and login-url says busy.
#[tokio::test]
async fn callback_replay_ac73_while_the_first_is_still_running_is_400() {
    let rig = Rig::new();
    let cookie = rig.app.login().await;
    rig.kite.gate_save.store(true, Ordering::SeqCst);
    let nonce = rig.start();
    let q = query(REQUEST_TOKEN, &nonce);
    let during = async {
        rig.kite.save_entered.notified().await;
        let replay = rig.callback(&q).await;
        let link = rig.app.get(LOGIN_URL, Some(&cookie)).await;
        rig.kite.release_save.notify_one();
        (replay, link)
    };
    let (first, (replay, link)) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(rig.callback(&q), during)
    })
    .await
    .expect("neither request may wait for the exchange");
    assert_eq!(first.status(), 200);
    assert_problem(replay, 400, REJECTED, "replay while busy").await;
    assert_problem(link, 409, "kite_login_busy", "login-url while busy").await;
    assert_eq!(rig.exchanges(), 1);
    assert_eq!(rig.kite.saves(), 1);
    assert_eq!(rig.kite.status(), LoginStatus::LoggedIn);
}

#[tokio::test]
async fn callback_token_bound_is_slice6_constant() {
    let over = "a".repeat(MAX_REQUEST_TOKEN_LEN + 1);
    for (case, token) in [
        ("one over the bound", over.as_str()),
        ("empty", ""),
        ("dash", "abc-def"),
        ("ampersand", "abc%26def"),
        ("newline", "abc%0Adef"),
        ("space", "abc%20def"),
    ] {
        let rig = Rig::new();
        let nonce = rig.start();
        assert_refused(&rig, &query(token, &nonce), case).await;
    }

    let rig = Rig::new();
    let nonce = rig.start();
    let exact = "a".repeat(MAX_REQUEST_TOKEN_LEN);
    assert_eq!(rig.callback(&query(&exact, &nonce)).await.status(), 200);
    assert_eq!(rig.exchanges(), 1);

    // "never a second copy": the route does not retype the bound's value.
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/routes/kite.rs");
    let source = std::fs::read_to_string(path).unwrap();
    let production = source.split("#[cfg(test)]").next().unwrap();
    assert!(!production.contains(&MAX_REQUEST_TOKEN_LEN.to_string()));
}

#[tokio::test]
async fn callback_is_the_only_exempt_kite_path() {
    assert_eq!(EXEMPT_PATHS, ["/healthz", "/auth", CALLBACK]);
    let rig = Rig::new();
    let nonce = rig.start();
    for path in [LOGIN_URL, STATUS] {
        let res = rig.app.get(path, None).await;
        assert_problem(res, 401, "unauthenticated", path).await;
    }
    for path in ["/api/v1/kite/callback/", "/api/v1/kite/callback/x"] {
        let uri = format!("{path}?{}", query(REQUEST_TOKEN, &nonce));
        let res = rig.app.get(&uri, None).await;
        assert!(matches!(res.status().as_u16(), 401 | 404), "{path}");
    }
    assert_eq!(rig.exchanges(), 0);
    // No cookie, and the callback runs: the waiting login is still there.
    assert_eq!(
        rig.callback(&query(REQUEST_TOKEN, &nonce)).await.status(),
        200
    );
}

#[tokio::test]
async fn callback_head_and_post_have_no_side_effect() {
    let rig = Rig::new();
    let nonce = rig.start();
    let uri = format!("{CALLBACK}?{}", query(REQUEST_TOKEN, &nonce));

    let rebound = request(Method::GET, &uri, &[("host", "evil.example")]);
    let res = rig.app.send(rebound).await;
    assert_problem(res, 403, "forbidden_host", "foreign host").await;

    // axum's `get` also serves HEAD: it must not run the exchange or use up the nonce.
    let head = request(Method::HEAD, &uri, &[("host", HOST)]);
    rig.app.send(head).await;

    let post = request(Method::POST, &uri, &[("host", HOST), ("origin", ORIGIN)]);
    assert!(rig.app.send(post).await.status().is_client_error());

    // Give a spawned exchange the chance to show up.
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert_eq!(rig.exchanges(), 0);
    assert_eq!(rig.kite.saves(), 0);
    assert_eq!(rig.kite.clears(), 0);
    assert_eq!(rig.app.get(&uri, None).await.status(), 200);
}

// ------------------------------------------------------------------ AC-74

#[tokio::test]
async fn kite_routes_need_session() {
    let rig = Rig::new();
    let cookie = rig.app.login().await;
    for path in [LOGIN_URL, STATUS] {
        for bad in [None, Some("bz_session=deadbeef")] {
            let res = rig.app.get(path, bad).await;
            assert_problem(res, 401, "unauthenticated", path).await;
        }
        assert_eq!(
            rig.app.get(path, Some(&cookie)).await.status(),
            200,
            "{path}"
        );

        let foreign_host = request(
            Method::GET,
            path,
            &[("host", "evil.example"), ("cookie", &cookie)],
        );
        let res = rig.app.send(foreign_host).await;
        assert_problem(res, 403, "forbidden_host", path).await;

        let base = [("host", HOST), ("cookie", cookie.as_str())];
        for origin in [None, Some("http://evil.example")] {
            let mut headers = base.to_vec();
            headers.extend(origin.map(|o| ("origin", o)));
            let res = rig.app.send(request(Method::POST, path, &headers)).await;
            assert_problem(res, 403, "forbidden_origin", path).await;
        }
        for token in [None, Some("wrong")] {
            let mut headers = base.to_vec();
            headers.push(("origin", ORIGIN));
            headers.extend(token.map(|t| (CSRF_HEADER, t)));
            let res = rig.app.send(request(Method::POST, path, &headers)).await;
            assert_problem(res, 403, "csrf_invalid", path).await;
        }
    }
}

#[tokio::test]
async fn kite_routes_need_session_ac74_refused_login_url_starts_nothing() {
    let rig = Rig::new();
    let nonce = rig.start();
    for bad in [None, Some("bz_session=deadbeef")] {
        assert_eq!(rig.app.get(LOGIN_URL, bad).await.status(), 401);
    }
    // A refused request did not replace the waiting login.
    assert_eq!(
        rig.callback(&query(REQUEST_TOKEN, &nonce)).await.status(),
        200
    );
}

#[test]
fn kite_routes_in_openapi_match_guards() {
    let doc = openapi::document();
    assert!(doc.paths.paths.contains_key(LOGIN_URL));
    assert!(doc.paths.paths.contains_key(STATUS));
    assert!(!doc.paths.paths.contains_key(CALLBACK));
}

#[tokio::test]
async fn kite_login_url_returns_link_with_state() {
    let rig = Rig::new();
    rig.hold_old_token();
    let cookie = rig.app.login().await;
    let res = rig.app.get(LOGIN_URL, Some(&cookie)).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
    let body = body_json(res).await;
    let keys: Vec<&String> = body.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["url"]);
    let url = body["url"].as_str().unwrap();
    assert!(
        url.starts_with("https://kite.zerodha.com/connect/login?"),
        "{url}"
    );
    assert!(url.contains("v=3"), "{url}");
    assert!(url.contains(&format!("api_key={API_KEY}")), "{url}");
    assert!(!url.contains(API_SECRET) && !url.contains(OLD_ACCESS));
    assert_eq!(nonce_of(url).len(), 64);
    assert_eq!(rig.exchanges(), 0);
    // Asking for a link does not log anyone out.
    assert_eq!(rig.kite.status(), LoginStatus::LoggedIn);
}

#[tokio::test]
async fn kite_status_carries_no_token() {
    let rig = Rig::new();
    let cookie = rig.app.login().await;
    assert_eq!(rig.status_json(&cookie).await, logged_out());

    let nonce = rig.start_with(&cookie).await;
    assert_eq!(
        rig.callback(&query(REQUEST_TOKEN, &nonce)).await.status(),
        200
    );
    // The whole body, so no extra field can carry a token, checksum or upstream text.
    assert_eq!(
        rig.status_json(&cookie).await,
        json!({ "logged_in": true, "expires_at": "2026-01-06T06:00:00+05:30", "reason": null })
    );
    let res = rig.app.get(STATUS, Some(&cookie)).await;
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
    let text = whole(res).await;
    for secret in [ACCESS, API_KEY, API_SECRET, REQUEST_TOKEN, nonce.as_str()] {
        assert!(!text.contains(secret), "status carries {secret}");
    }

    // By the Clock, at every read.
    rig.clock.set(ist(6, 5, 59, 59));
    assert_eq!(
        rig.status_json(&cookie).await["logged_in"],
        Value::Bool(true)
    );
    rig.clock.set(ist(6, 6, 0, 0));
    assert_eq!(rig.status_json(&cookie).await, logged_out());
}

#[tokio::test]
async fn kite_status_carries_no_token_ac74_without_key_files_nothing_is_open() {
    // `with_kite` never called: no credentials configured.
    let app = TestApp::new(false);
    assert_eq!(app.get(LOGIN_URL, None).await.status(), 401);
    assert_eq!(app.get(STATUS, None).await.status(), 401);
    let cookie = app.login().await;
    let res = app.get(STATUS, Some(&cookie)).await;
    assert_eq!(res.status(), 200);
    assert_eq!(
        body_json(res).await,
        json!({ "logged_in": false, "expires_at": null, "reason": "not_configured" })
    );
    let res = app.get(LOGIN_URL, Some(&cookie)).await;
    assert_problem(res, 503, "kite_not_configured", "login-url").await;
    let uri = format!("{CALLBACK}?{}", query(REQUEST_TOKEN, "x"));
    let res = app.get(&uri, None).await;
    assert_problem(res, 503, "kite_not_configured", "callback").await;
}

// ------------------------------------------------------------------ adapter

/// Holds one stored token; enough for `restore`.
struct StoredToken(DateTime<Tz>);

#[allow(clippy::unused_async_trait_impl, clippy::unused_async)]
impl TokenStore for StoredToken {
    async fn load(&self) -> Result<Option<AccessToken>, TokenError> {
        Ok(Some(AccessToken::new(
            Secret::new(OLD_ACCESS.to_owned()),
            self.0,
        )))
    }
    async fn save(&self, _: &AccessToken) -> Result<(), TokenError> {
        Err(TokenError::Unavailable)
    }
    async fn clear(&self) -> Result<(), TokenError> {
        Ok(())
    }
}

/// The real `KiteLogin` behind the server's trait. Only steps that end before any HTTP call:
/// a good state with a good token is never sent from here.
#[tokio::test]
async fn kite_adapter_wires_the_real_login_without_network() {
    let config = parse_str::<DataConfig>(include_str!("../../../config/data.toml"))
        .unwrap()
        .kite
        .unwrap();
    let clock = Arc::new(FakeClock::at(ist(5, 10, 0, 0)));
    let login = Arc::new(
        KiteLogin::new(
            KiteClient::new(&config).unwrap(),
            &config,
            Secret::new(API_KEY.to_owned()),
            Secret::new(API_SECRET.to_owned()),
            StoredToken(ist(6, 6, 0, 0)),
            clock.clone(),
        )
        .unwrap(),
    );
    let auth: Arc<dyn KiteAuth> = login.clone();
    assert_eq!(auth.status(), LoginStatus::LoggedOut);
    assert_eq!(auth.expires_at(), None);
    assert_eq!(
        auth.exchange(REQUEST_TOKEN, "x").await,
        Err(LoginError::NotStarted)
    );
    login.restore().await.unwrap();
    assert_eq!(auth.status(), LoginStatus::LoggedIn);
    assert_eq!(auth.expires_at(), Some(ist(6, 6, 0, 0)));

    let state_clock = clock.clone();
    let app = TestApp::with_state(false, move |mut s| {
        s.clock = state_clock;
        s.with_kite(auth)
    });
    let cookie = app.login().await;
    let body = body_json(app.get(STATUS, Some(&cookie)).await).await;
    assert_eq!(
        body,
        json!({ "logged_in": true, "expires_at": "2026-01-06T06:00:00+05:30", "reason": null })
    );

    for case in ["wrong state", "token over the bound"] {
        let body = body_json(app.get(LOGIN_URL, Some(&cookie)).await).await;
        let url = body["url"].as_str().unwrap();
        assert!(
            url.starts_with("https://kite.zerodha.com/connect/login?"),
            "{url}"
        );
        assert!(url.contains("v=3"), "{url}");
        assert!(url.contains(&format!("api_key={API_KEY}")), "{url}");
        assert!(!url.contains(API_SECRET) && !url.contains(OLD_ACCESS));
        let q = if case == "wrong state" {
            query(REQUEST_TOKEN, &"ab".repeat(32))
        } else {
            query(&"a".repeat(MAX_REQUEST_TOKEN_LEN + 1), &nonce_of(url))
        };
        let res = app.get(&format!("{CALLBACK}?{q}"), None).await;
        assert_problem(res, 400, REJECTED, case).await;
    }

    clock.set(ist(6, 6, 0, 0));
    let body = body_json(app.get(STATUS, Some(&cookie)).await).await;
    assert_eq!(body, logged_out());
}

// ------------------------------------------------------------------ AC-75

#[tokio::test]
async fn callback_failure_echoes_nothing() {
    let exchange = |e: KiteError| Some(LoginError::Exchange(e));
    let mut problems: Vec<(&str, Vec<u8>)> = Vec::new();
    for (case, error, fail_save, was_logged_in) in [
        (
            "kite said no",
            exchange(KiteError::LoginRequired),
            false,
            false,
        ),
        ("kite timeout", exchange(KiteError::Timeout), false, false),
        (
            "error with text",
            exchange(KiteError::Config(BODY_SENTINEL)),
            false,
            false,
        ),
        (
            "no access token",
            Some(LoginError::BadResponse),
            false,
            false,
        ),
        ("save failed", None, true, false),
        ("save failed while logged in", None, true, true),
    ] {
        let rig = Rig::new();
        *rig.kite.fail_exchange.lock().unwrap() = error;
        let cookie = rig.app.login().await;
        if was_logged_in {
            rig.hold_old_token();
        }
        rig.kite.fail_save.store(fail_save, Ordering::SeqCst);
        let nonce = rig.start();
        let res = rig.callback(&query(REQUEST_TOKEN, &nonce)).await;
        assert_eq!(res.status(), 502, "{case}");
        assert_eq!(
            res.headers()[header::CONTENT_TYPE],
            "application/problem+json",
            "{case}"
        );
        let head = format!("{:?}", res.headers());
        let body = body_bytes(res).await;
        let text = head + &String::from_utf8_lossy(&body);
        for secret in [
            BODY_SENTINEL,
            "timed out",
            "kite login required",
            "without an access token",
            "could not be stored",
            REQUEST_TOKEN,
            nonce.as_str(),
            ACCESS,
            OLD_ACCESS,
            API_KEY,
            API_SECRET,
        ] {
            assert!(!text.contains(secret), "{case}: echoed {secret}");
        }
        assert_eq!(rig.exchanges(), 1, "{case}: sent once, never retried");
        assert_eq!(rig.kite.held_value(), None, "{case}");
        assert_eq!(rig.status_json(&cookie).await, logged_out(), "{case}");
        problems.push((case, body));
    }
    // One fixed Problem: the cause cannot be told from the answer.
    let first: Value = serde_json::from_slice(&problems[0].1).unwrap();
    assert_eq!(first["code"], "kite_login_failed");
    assert!(
        first
            .to_string()
            .to_lowercase()
            .contains("login failed, try again"),
        "{first}"
    );
    for (case, body) in &problems {
        assert_eq!(
            serde_json::from_slice::<Value>(body).unwrap(),
            first,
            "{case}"
        );
    }
}

/// Slice 6: a failed exchange keeps the token already held (only a failed save drops it).
#[tokio::test]
async fn callback_failure_echoes_nothing_ac75_failed_exchange_keeps_a_held_login() {
    let rig = Rig::failing(LoginError::Exchange(KiteError::LoginRequired));
    rig.hold_old_token();
    let nonce = rig.start();
    let res = rig.callback(&query(REQUEST_TOKEN, &nonce)).await;
    assert_problem(res, 502, "kite_login_failed", "exchange").await;
    assert_eq!(rig.kite.status(), LoginStatus::LoggedIn);
    assert_eq!(rig.kite.held_value().as_deref(), Some(OLD_ACCESS));
    assert_eq!(rig.kite.clears(), 0);
}

#[tokio::test]
async fn callback_failure_echoes_nothing_ac75_on_a_refusal() {
    for q in [
        query(REQUEST_TOKEN, BODY_SENTINEL),
        format!("request_token={REQUEST_TOKEN}&state={BODY_SENTINEL}&state=x"),
        format!("{BODY_SENTINEL}=%zz"),
    ] {
        let rig = Rig::new();
        rig.start();
        let res = rig.callback(&q).await;
        assert_eq!(res.status(), 400, "{q}");
        let text = whole(res).await;
        assert!(text.contains(REJECTED), "{text}");
        assert!(!text.contains(BODY_SENTINEL), "{text}");
        assert!(!text.contains(REQUEST_TOKEN), "{text}");
    }
}

#[tokio::test]
async fn callback_success_answer_echoes_nothing() {
    let rig = Rig::new();
    let nonce = rig.start();
    // Nothing from the request may steer where the browser goes next.
    let q = format!(
        "{}&redirect_uri=https://evil.test/a&next=https://evil.test/b",
        query(REQUEST_TOKEN, &nonce)
    );
    let res = rig.callback(&q).await;
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()[header::CACHE_CONTROL], "no-store");
    assert!(
        !res.headers().contains_key(header::SET_COOKIE),
        "no app session"
    );
    assert!(!res.headers().contains_key(header::LOCATION));
    let text = whole(res).await;
    for secret in [
        "evil.test",
        REQUEST_TOKEN,
        nonce.as_str(),
        ACCESS,
        API_KEY,
        API_SECRET,
    ] {
        assert!(!text.contains(secret), "echoed {secret}: {text}");
    }
}
