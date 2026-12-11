//! LIVE slice 7b, AC-76 and AC-77: server start wires the Kite login from a secrets directory.

#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
mod kite_start_rig;

use std::path::Path;

use bazaar_data::kite::LoginStatus;
use bazaar_data::secrets::SECRETS_DIR;
use bazaar_server::runtime;
use serde_json::json;

use common::{TestApp, body_json};
use kite_start_rig::{
    CALLBACK, Dir, KEY, LOGIN_URL, Prepare, SECRET, STATUS, TOKEN, TOKEN_FILE, app, bad_cases,
    chmod, clock, config, ist, start,
};

async fn status_body(app: &TestApp, cookie: &str) -> serde_json::Value {
    let res = app.get(STATUS, Some(cookie)).await;
    assert_eq!(res.status(), 200);
    body_json(res).await
}

fn logged_out() -> serde_json::Value {
    json!({ "logged_in": false, "expires_at": null, "reason": "login_required" })
}

/// Configured means the login link is served, with the key from the file (newline trimmed).
async fn assert_configured(app: &TestApp, cookie: &str, case: &str) {
    let res = app.get(LOGIN_URL, Some(cookie)).await;
    assert_eq!(res.status(), 200, "{case}: login-url");
    let url = body_json(res).await["url"].as_str().unwrap().to_owned();
    assert!(url.contains(&format!("api_key={KEY}&")), "{case}: {url}");
    assert!(!url.contains(SECRET) && !url.contains(TOKEN), "{case}");
}

mod ac76 {
    use super::*;

    #[tokio::test]
    async fn server_start_wires_kite_login_when_keys_present() {
        let dir = Dir::new();
        dir.token(ist(6, 6, 0));
        let clock = clock();
        let kite = start(&dir.path, &clock).await.expect("configured");
        // Already restored when start returns, so right on the very first request.
        assert_eq!(kite.status(), LoginStatus::LoggedIn);
        assert_eq!(kite.expires_at(), Some(ist(6, 6, 0)));

        let app = app(Some(kite), &clock);
        let cookie = app.login().await;
        assert_eq!(
            status_body(&app, &cookie).await,
            json!({ "logged_in": true, "expires_at": "2026-01-06T06:00:00+05:30", "reason": null })
        );
        assert_configured(&app, &cookie, "valid token").await;

        // The login judges expiry by the clock it was given, at every read.
        clock.set(ist(6, 6, 0));
        assert_eq!(status_body(&app, &cookie).await, logged_out());
    }

    #[tokio::test]
    async fn server_start_with_no_or_expired_token_is_configured_and_logged_out() {
        for (case, expires_at) in [
            ("no token", None),
            ("expired this morning", Some(ist(5, 6, 0))),
            ("expires exactly now", Some(ist(5, 10, 0))),
            ("claims to outlive the next cutoff", Some(ist(7, 6, 0))),
        ] {
            let dir = Dir::new();
            if let Some(at) = expires_at {
                dir.token(at);
            }
            let clock = clock();
            let kite = start(&dir.path, &clock).await.expect(case);
            assert_eq!(kite.status(), LoginStatus::LoggedOut, "{case}");
            let app = app(Some(kite), &clock);
            let cookie = app.login().await;
            assert_eq!(status_body(&app, &cookie).await, logged_out(), "{case}");
            assert_configured(&app, &cookie, case).await;
        }
    }

    /// The keys are good, so a bad stored token only means "log in again".
    #[tokio::test]
    async fn server_start_with_a_bad_stored_token_is_configured_and_logged_out() {
        let cases: [(&str, Prepare); 4] = [
            ("not json", |d| d.write(TOKEN_FILE, TOKEN)),
            ("blank", |d| d.write(TOKEN_FILE, "")),
            ("too open", |d| {
                d.token(ist(6, 6, 0));
                chmod(&d.path.join(TOKEN_FILE), 0o644);
            }),
            ("unreadable", |d| {
                d.token(ist(6, 6, 0));
                chmod(&d.path.join(TOKEN_FILE), 0o000);
            }),
        ];
        for (case, broken) in cases {
            let dir = Dir::new();
            broken(&dir);
            let clock = clock();
            let kite = start(&dir.path, &clock).await.expect(case);
            let app = app(Some(kite), &clock);
            let cookie = app.login().await;
            assert_eq!(status_body(&app, &cookie).await, logged_out(), "{case}");
            assert_configured(&app, &cookie, case).await;
        }
    }

    #[tokio::test]
    async fn server_start_builds_the_login_from_the_kite_config() {
        let mut config = config();
        config.login_url = "https://other.zerodha.com/connect/login".to_owned();
        config.allowed_hosts.push("other.zerodha.com".to_owned());
        // 08:00 cutoff: a token to 07:00 tomorrow is inside it, outside the shipped 06:00.
        config.token_expiry_hour_ist = 8;
        let dir = Dir::new();
        dir.token(ist(6, 7, 0));
        let kite = runtime::kite_login(&dir.path, &config, clock())
            .await
            .expect("configured");
        assert_eq!(kite.status(), LoginStatus::LoggedIn);
        let url = kite.login_url().unwrap();
        assert!(url.starts_with("https://other.zerodha.com/connect/login?"));
    }

    #[tokio::test]
    async fn server_start_keeps_kite_routes_behind_the_session() {
        let configured = Dir::new();
        configured.token(ist(6, 6, 0));
        let absent = configured.path.join("absent");
        for (case, path) in [
            ("configured", configured.path.as_path()),
            ("not configured", absent.as_path()),
        ] {
            let clock = clock();
            let app = app(start(path, &clock).await, &clock);
            for route in [LOGIN_URL, STATUS] {
                let res = app.get(route, None).await;
                assert_eq!(res.status(), 401, "{case}: {route}");
                let body = body_json(res).await.to_string();
                assert!(!body.contains("kite_not_configured"), "{case}: {body}");
                assert!(!body.contains("logged_in"), "{case}: {body}");
            }
        }
    }

    /// The default `set-secret` writes where the server reads.
    #[test]
    fn server_start_secrets_dir_is_where_the_cli_saves_keys() {
        use clap::Parser as _;
        let cli =
            bazaar_cli::Cli::try_parse_from(["bazaar-cli", "set-secret", "kite_api_key"]).unwrap();
        let Some(bazaar_cli::Command::SetSecret { secrets_dir, .. }) = cli.command else {
            panic!("not set-secret");
        };
        assert_eq!(secrets_dir.as_path(), Path::new(SECRETS_DIR));
        assert_eq!(Path::new(SECRETS_DIR), Path::new("secrets"));
    }

    /// Source guard, like `main_starts_the_runtime_before_binding_the_listener`.
    #[test]
    fn server_start_main_wires_kite_before_the_bind_with_the_one_secrets_constant() {
        let main = include_str!("../src/main.rs");
        let call = main.find("kite_login(").expect("main calls kite_login");
        let bind = main.find("TcpListener::bind(").expect("main binds");
        assert!(call < bind, "restore must finish before the bind");
        assert!(
            main[call..bind].contains(".await"),
            "kite_login is awaited before the bind"
        );
        assert!(main.contains(".with_kite("), "main attaches the login");
        assert!(main.contains("SECRETS_DIR"), "main passes the constant");
        // Nothing outside the program chooses the directory.
        for line in main.lines().filter(|l| l.contains("env::var")) {
            assert!(!line.to_lowercase().contains("secret"), "{line}");
        }
        assert!(!main.contains("BAZAAR_SECRETS"));
    }

    /// The server and data crates spell the folder once. Test code is not counted.
    #[test]
    fn server_start_has_no_second_secrets_directory_literal() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut found = Vec::new();
        let mut todo = vec![crates.join("server/src"), crates.join("data/src")];
        while let Some(path) = todo.pop() {
            if path.is_dir() {
                if path.file_name().is_some_and(|n| n != "tests") {
                    todo.extend(std::fs::read_dir(&path).unwrap().map(|e| e.unwrap().path()));
                }
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            let code = source.split("#[cfg(test)]\nmod ").next().unwrap();
            for line in code.lines().filter(|l| !l.trim_start().starts_with("//")) {
                if ["\"secrets\"", "\"secrets/", "\"./secrets"]
                    .iter()
                    .any(|literal| line.contains(literal))
                {
                    found.push(line.trim().to_owned());
                }
            }
        }
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].starts_with("pub const SECRETS_DIR"), "{found:?}");
    }
}

mod ac77 {
    use super::*;

    #[tokio::test]
    async fn server_start_without_keys_is_not_configured() {
        for bad in bad_cases() {
            let case = bad.name;
            let dir = Dir::new();
            // A good stored token must not rescue bad keys.
            dir.token(ist(6, 6, 0));
            (bad.broken)(&dir);
            let clock = clock();
            let kite = start(&dir.path, &clock).await;
            assert!(kite.is_none(), "{case}: must not be wired");

            let app = app(kite, &clock);
            assert_eq!(app.get("/healthz", None).await.status(), 200, "{case}");
            let cookie = app.login().await;
            assert_eq!(
                status_body(&app, &cookie).await,
                json!({ "logged_in": false, "expires_at": null, "reason": "not_configured" }),
                "{case}"
            );
            for (route, session) in [(LOGIN_URL, Some(cookie.as_str())), (CALLBACK, None)] {
                let res = app.get(route, session).await;
                assert_eq!(res.status(), 503, "{case}: {route}");
                let body = body_json(res).await;
                assert_eq!(body["code"], "kite_not_configured", "{case}: {route}");
            }
        }
    }
}

/// C6: start only reads. No file or directory is created, rewritten, removed or chmod-ed.
#[tokio::test]
async fn server_start_ac76_ac77_changes_nothing_on_disk() {
    let mut cases: Vec<(&str, Dir)> = Vec::new();
    for (name, expires_at) in [
        ("valid token", Some(ist(6, 6, 0))),
        ("expired token", Some(ist(5, 6, 0))),
        ("no token", None),
    ] {
        let dir = Dir::new();
        if let Some(at) = expires_at {
            dir.token(at);
        }
        cases.push((name, dir));
    }
    let dir = Dir::new();
    dir.write(TOKEN_FILE, "not json");
    cases.push(("bad token", dir));
    for bad in bad_cases() {
        let dir = Dir::new();
        dir.token(ist(6, 6, 0));
        (bad.broken)(&dir);
        cases.push((bad.name, dir));
    }
    for (case, dir) in cases {
        let before = dir.snapshot();
        // Only the disk matters here.
        drop(start(&dir.path, &clock()).await);
        assert_eq!(dir.snapshot(), before, "{case}");
    }
}
