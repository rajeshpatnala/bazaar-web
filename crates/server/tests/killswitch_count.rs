//! LIVE slice 43a (AC-431, AC-435): `engage_count` on GET, the actor step `release_if`, and the
//! engage log line without the reason. In-process router over a temp store and the real pipeline.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::{
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use axum::{
    body::Body,
    http::{Request, Response, header},
};
use bazaar_cli::compose::{Ports, UnknownCost, build_pipeline, open_store};
use bazaar_core::{
    calendar::MarketCalendar,
    config::{CalendarConfig, load},
    ports::KillSwitchRepo,
    testutil::FakeClock,
};
use bazaar_execution::{
    fills::RecordingExecutor,
    killswitch::ReleaseError,
    pipeline::{PipelineError, PipelineHandle},
};
use bazaar_server::{
    runtime::{LedgerPnl, NoBaseline, ProdBase, UnavailableQuotes},
    state::{KillSwitchRead, KillSwitchReading, ReadFuture},
};
use bazaar_store::SqliteStore;
use chrono::TimeZone;
use common::{HOST, ORIGIN, TestApp, body_json};
use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};

const RISK: &str = include_str!("../../../fixtures/config/risk.toml");
const PHRASE: &str = "RELEASE KILL SWITCH";
const ENGAGE: &str = "/api/v1/killswitch/engage";
const AUDIT_SQL: &str = "SELECT COUNT(*) FROM audit_log WHERE kind LIKE 'kill_switch%'";

struct StoreRead(SqliteStore);
impl KillSwitchRead for StoreRead {
    fn read(&self) -> ReadFuture<'_> {
        Box::pin(async move {
            let engaged = self.0.is_engaged().await.unwrap_or(true);
            KillSwitchReading {
                engaged,
                reason: None,
                readable: true,
                latched: false,
            }
        })
    }
}

struct Rig {
    app: TestApp,
    handle: PipelineHandle,
    cookie: String,
    csrf: String,
    db: PathBuf,
    dir: Arc<tempfile::TempDir>,
}

fn calendar() -> MarketCalendar {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../config");
    MarketCalendar::from_config(&load::<CalendarConfig>(std::path::Path::new(dir)).unwrap())
}

/// A fresh process: new store, new pipeline, new kill switch (so a new boot id).
async fn rig() -> Rig {
    boot(Arc::new(tempfile::tempdir().unwrap())).await
}

/// "Restart": a new process (store handle, pipeline, kill switch) over the SAME database.
async fn restart(old: &Rig) -> Rig {
    boot(old.dir.clone()).await
}

async fn boot(dir: Arc<tempfile::TempDir>) -> Rig {
    let db = dir.path().join("t.db");
    let clock = Arc::new(FakeClock::at(
        chrono_tz::Asia::Kolkata
            .with_ymd_and_hms(2026, 11, 19, 11, 0, 0)
            .unwrap(),
    ));
    let store = open_store(&db).await.unwrap();
    let ports = Ports {
        executor: RecordingExecutor::default(),
        pnl: LedgerPnl::new(store.clone(), Arc::new(|| false), clock.clone()),
        quotes: UnavailableQuotes,
        base: ProdBase,
        clock: clock.clone(),
        calendar: calendar(),
        baseline: Arc::new(NoBaseline),
        cost: Arc::new(UnknownCost),
    };
    let mut pipe = build_pipeline(&store, RISK, ports).await.unwrap();
    pipe.reload().await.unwrap();
    let handle = pipe.spawn();
    let port: Arc<dyn KillSwitchRead> = Arc::new(StoreRead(store));
    let h2 = handle.clone();
    let app = TestApp::with_state(false, |s| s.with_pipeline(h2, port));
    let cookie = app.login().await;
    let me = body_json(app.get("/api/v1/auth/me", Some(&cookie)).await).await;
    let csrf = me["csrf_token"].as_str().unwrap().to_owned();
    Rig {
        app,
        handle,
        cookie,
        csrf,
        db,
        dir,
    }
}

impl Rig {
    async fn post(&self, path: &str, body: &str) -> Response<Body> {
        self.app
            .send(
                Request::post(path)
                    .header(header::HOST, HOST)
                    .header(header::ORIGIN, ORIGIN)
                    .header(header::COOKIE, &self.cookie)
                    .header("x-csrf-token", &self.csrf)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_owned()))
                    .unwrap(),
            )
            .await
    }

    async fn get(&self) -> serde_json::Value {
        body_json(self.app.get("/api/v1/killswitch", Some(&self.cookie)).await).await
    }

    async fn count_now(&self) -> String {
        self.get().await["engage_count"]
            .as_str()
            .expect("GET /api/v1/killswitch must return engage_count as a string")
            .to_owned()
    }

    async fn rows(&self, sql: &str) -> i64 {
        let mut c = SqliteConnectOptions::new()
            .filename(&self.db)
            .read_only(true)
            .connect()
            .await
            .unwrap();
        // Test-only SQL written in this file.
        let r: (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(sql.to_owned()))
            .fetch_one(&mut c)
            .await
            .unwrap();
        r.0
    }

    async fn engage(&self, reason: &str) {
        let res = self
            .post(ENGAGE, &serde_json::json!({ "reason": reason }).to_string())
            .await;
        assert_eq!(res.status(), 200);
    }
}

/// AC-431: GET returns an opaque string; every engage (also a repeat, which writes no row)
/// changes it; a plain read does not.
#[tokio::test]
async fn get_returns_engage_count_and_repeat_engage_changes_it_without_a_row() {
    let r = rig().await;
    let c0 = r.count_now().await;
    r.engage("manual stop").await;
    let c1 = r.count_now().await;
    assert_ne!(c0, c1);
    assert_eq!(c1, r.count_now().await, "a read must not change the count");
    r.engage("manual stop again").await;
    let c2 = r.count_now().await;
    assert_ne!(c1, c2, "repeat engage must change engage_count");
    assert_eq!(r.rows("SELECT COUNT(*) FROM kill_switch_events").await, 1);
}

/// AC-431: a count changed since the read releases nothing and answers `CountChanged`.
#[tokio::test]
async fn release_if_changed_count_releases_nothing() {
    let r = rig().await;
    r.engage("first").await;
    let seen = r.count_now().await;
    r.engage("second, after the read").await;
    let audit_before = r.rows(AUDIT_SQL).await;

    let res = r.handle.release_if(&seen, "session", PHRASE).await;
    assert!(
        matches!(res, Err(PipelineError::CountChanged)),
        "expected CountChanged, got {res:?}"
    );
    assert_eq!(r.get().await["engaged"], true, "must stay engaged");
    assert!(r.handle.kill_switch_latched(), "latch must stay set");
    assert_eq!(
        r.rows(AUDIT_SQL).await,
        audit_before,
        "nothing may be written"
    );

    // Two more engages after the read: still CountChanged, still latched.
    r.engage("third").await;
    r.engage("fourth").await;
    let res = r.handle.release_if(&seen, "session", PHRASE).await;
    assert!(matches!(res, Err(PipelineError::CountChanged)), "{res:?}");
    assert!(r.handle.kill_switch_latched());
    assert_eq!(r.rows(AUDIT_SQL).await, audit_before);

    // The current value releases (compare and release agree).
    let now = r.count_now().await;
    r.handle.release_if(&now, "session", PHRASE).await.unwrap();
    assert_eq!(r.get().await["engaged"], false);
}

/// AC-431: the typed phrase is still checked on a matching count (`WrongPhrase`, not `CountChanged`).
#[tokio::test]
async fn release_if_matching_count_with_wrong_phrase_is_wrong_phrase() {
    let r = rig().await;
    r.engage("x").await;
    let now = r.count_now().await;
    let res = r.handle.release_if(&now, "session", "WRONG PHRASE!!").await;
    assert!(
        matches!(res, Err(PipelineError::Release(ReleaseError::WrongPhrase))),
        "expected WrongPhrase, got {res:?}"
    );
    assert_eq!(r.get().await["engaged"], true);
}

/// AC-431: a value read from one process never matches another (restart), even with the same
/// number of engages; nothing is released.
#[tokio::test]
async fn pre_restart_count_never_matches_release_if() {
    let old = rig().await;
    old.engage("x").await;
    let stale = old.count_now().await;

    let new = restart(&old).await; // same db, store still engaged, new boot id
    assert_eq!(new.get().await["engaged"], true);
    new.engage("x").await; // its count is also 1
    assert_ne!(stale, new.count_now().await);
    let res = new.handle.release_if(&stale, "session", PHRASE).await;
    assert!(
        matches!(res, Err(PipelineError::CountChanged)),
        "expected CountChanged, got {res:?}"
    );
    assert_eq!(new.get().await["engaged"], true);
    assert!(new.handle.kill_switch_latched());
    assert_eq!(
        new.rows("SELECT COUNT(*) FROM audit_log WHERE kind = 'kill_switch_released'")
            .await,
        0,
        "no release row"
    );
}

/// AC-431: with no engage at all, two fresh processes still give different values.
#[tokio::test]
async fn fresh_processes_have_different_engage_counts() {
    let a = rig().await;
    let b = rig().await;
    assert_ne!(a.count_now().await, b.count_now().await);
}

/// AC-431: the phrase is checked before the count (stale value + wrong phrase = `WrongPhrase`);
/// an unreadable store with the current value is `Storage` and stays engaged.
#[tokio::test]
async fn release_if_phrase_checked_first() {
    let r = rig().await;
    r.engage("a").await;
    let stale = r.count_now().await;
    r.engage("b").await;
    let audit_before = r.rows(AUDIT_SQL).await;
    let res = r
        .handle
        .release_if(&stale, "session", "WRONG PHRASE!!")
        .await;
    assert!(
        matches!(res, Err(PipelineError::Release(ReleaseError::WrongPhrase))),
        "expected WrongPhrase, got {res:?}"
    );
    assert_eq!(
        r.rows(AUDIT_SQL).await,
        audit_before,
        "a wrong phrase must write no kill-switch audit row"
    );
    let cur = r.count_now().await;
    let mut c = SqliteConnectOptions::new()
        .filename(&r.db)
        .connect()
        .await
        .unwrap();
    sqlx::query("DROP TABLE kill_switch")
        .execute(&mut c)
        .await
        .unwrap();
    let res = r.handle.release_if(&cur, "session", PHRASE).await;
    assert!(
        matches!(res, Err(PipelineError::Release(ReleaseError::Storage))),
        "expected Storage, got {res:?}"
    );
    assert!(r.handle.kill_switch_latched(), "must stay engaged");
}

/// AC-431: a release never runs after a newer engage. Real threads, real clock: whichever order
/// the actor picks, the end state is engaged and latched (release first then engage, or the
/// release refused with `CountChanged`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn release_never_runs_after_newer_engage() {
    let r = rig().await;
    for i in 0..25 {
        r.engage("seed").await;
        let v = r.count_now().await;
        let (h1, h2) = (r.handle.clone(), r.handle.clone());
        let rel = tokio::spawn(async move { h1.release_if(&v, "session", PHRASE).await });
        let eng = tokio::spawn(async move { h2.set_kill_switch(true, "session", "race").await });
        let (rel, eng) = (rel.await.unwrap(), eng.await.unwrap());
        eng.unwrap();
        assert!(
            rel.is_ok() || matches!(rel, Err(PipelineError::CountChanged)),
            "round {i}: {rel:?}"
        );
        assert_eq!(
            r.get().await["engaged"],
            true,
            "round {i}: released after a newer engage"
        );
        assert!(r.handle.kill_switch_latched(), "round {i}: latch wiped");
        // Reset for the next round with the current value.
        let now = r.count_now().await;
        r.handle.release_if(&now, "session", PHRASE).await.unwrap();
    }
}

/// AC-431: every `.engage(` and `release_if(` caller in library source stays inside the pipeline
/// actor files, so the actor serialises them. A new caller elsewhere fails this test.
#[test]
fn kill_engage_callers_stay_in_actor() {
    fn walk(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for c in std::fs::read_dir(&crates).unwrap() {
        let src = c.unwrap().path().join("src");
        if src.is_dir() {
            walk(&src, &mut files);
        }
    }
    // killswitch.rs defines them; pipeline.rs is the actor; guarded.rs is reached from the actor.
    // sink.rs is not allowed: its non-test code must not engage or release.
    let allowed = ["killswitch.rs", "pipeline.rs", "guarded.rs"];
    let needles = [".engage(", "release_if(", ".release(", "latch_flag("];
    let mut bad = Vec::new();
    for f in files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let in_exec = f.components().any(|c| c.as_os_str() == "execution");
        if in_exec && allowed.contains(&name.as_str()) {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap();
        // Only the code before the test module counts.
        let code = text.split("#[cfg(test)]").next().unwrap_or("");
        // The one known false match: the backtest ledger's depositary-charge release, which is
        // not the kill switch. Exempt only that exact call; every pattern stays.
        let code = if f.ends_with("backtest/src/ledger.rs") {
            code.replace("self.dp.release(token, date)", "")
        } else {
            code.to_string()
        };
        if needles.iter().any(|n| code.contains(n)) {
            bad.push(f.display().to_string());
        }
    }
    assert!(
        bad.is_empty(),
        "engage/release_if callers outside the actor: {bad:?}"
    );
}

#[derive(Clone, Default)]
struct Buf(Arc<Mutex<Vec<u8>>>);
impl io::Write for Buf {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Buf {
    type Writer = Buf;
    fn make_writer(&'a self) -> Buf {
        self.clone()
    }
}

/// AC-435: the engage log line has actor and `already_engaged` (and a length at most), never the
/// reason; the stored row keeps the reason.
#[tokio::test]
async fn engage_log_has_no_reason() {
    let r = rig().await;
    let buf = Buf::default();
    let sub = tracing_subscriber::fmt()
        .with_writer(buf.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let _g = tracing::subscriber::set_default(sub); // current-thread runtime: covers the route
    r.engage("token=abc123").await;
    r.engage("token=abc123 again").await;
    let log = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    assert!(
        log.contains("kill switch engaged"),
        "engage line missing: {log}"
    );
    assert!(log.contains("already_engaged"), "{log}");
    assert!(
        !log.contains("abc123"),
        "reason value leaked into the log: {log}"
    );
    assert!(
        !log.contains("token="),
        "reason value leaked into the log: {log}"
    );
    assert_eq!(
        r.rows("SELECT COUNT(*) FROM kill_switch WHERE reason = 'token=abc123'")
            .await,
        1,
        "stored reason must stay"
    );
    assert_eq!(
        r.rows("SELECT COUNT(*) FROM audit_log WHERE payload LIKE '%token=abc123%'")
            .await,
        1,
        "audit payload keeps the reason"
    );
}

/// AC-435 (j): an engage whose write fails (503) logs no reason either.
#[tokio::test]
async fn engage_log_has_no_reason_when_write_fails() {
    let r = rig().await;
    let mut c = SqliteConnectOptions::new()
        .filename(&r.db)
        .connect()
        .await
        .unwrap();
    sqlx::query("DROP TABLE audit_log")
        .execute(&mut c)
        .await
        .unwrap();
    let buf = Buf::default();
    let sub = tracing_subscriber::fmt()
        .with_writer(buf.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let _g = tracing::subscriber::set_default(sub);
    let res = r
        .post(
            ENGAGE,
            &serde_json::json!({ "reason": "token=abc123" }).to_string(),
        )
        .await;
    assert_eq!(res.status(), 503);
    let log = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    assert!(
        !log.contains("abc123") && !log.contains("token="),
        "reason leaked: {log}"
    );
}

/// AC-431: only the exact current value matches; every other shape is `CountChanged`, no panic.
#[tokio::test]
async fn release_if_other_values_release_nothing() {
    let r = rig().await;
    r.engage("x").await;
    let cur = r.count_now().await;
    let audit_before = r.rows(AUDIT_SQL).await;
    let mut bad = vec![
        String::new(),
        format!("{cur} "),
        format!(" {cur}"),
        format!("{cur}0"),
        "garbage".to_owned(),
        "\u{0}".to_owned(),
    ];
    // boot id alone or count alone (split on any non-alphanumeric separator)
    bad.extend(
        cur.split(|c: char| !c.is_ascii_alphanumeric())
            .map(str::to_owned),
    );
    for v in bad.into_iter().filter(|v| *v != cur) {
        let res = r.handle.release_if(&v, "session", PHRASE).await;
        assert!(
            matches!(res, Err(PipelineError::CountChanged)),
            "value {v:?}: expected CountChanged, got {res:?}"
        );
    }
    assert_eq!(r.get().await["engaged"], true);
    assert_eq!(r.rows(AUDIT_SQL).await, audit_before);
}

/// AC-431: matching value releases once; the same value afterwards writes nothing; after a new
/// engage the old value no longer matches.
#[tokio::test]
async fn release_if_current_count_releases_once() {
    let r = rig().await;
    r.engage("x").await;
    let v = r.count_now().await;
    r.handle.release_if(&v, "session", PHRASE).await.unwrap();
    assert_eq!(r.get().await["engaged"], false);
    let audit_after = r.rows(AUDIT_SQL).await;
    assert_eq!(audit_after, 2, "one engage row and one release row");
    assert_eq!(
        r.rows("SELECT COUNT(*) FROM audit_log WHERE kind = 'kill_switch_released'")
            .await,
        1
    );
    assert!(!r.handle.kill_switch_latched(), "latch must clear");
    let _ = r.handle.release_if(&v, "session", PHRASE).await;
    assert_eq!(
        r.rows(AUDIT_SQL).await,
        audit_after,
        "second release wrote a row"
    );
    r.engage("again").await;
    let res = r.handle.release_if(&v, "session", PHRASE).await;
    assert!(matches!(res, Err(PipelineError::CountChanged)), "{res:?}");
    assert_eq!(r.get().await["engaged"], true);
}

/// AC-431: `engage_count` is behind the session (401, no count) and non-empty in both states.
#[tokio::test]
async fn engage_count_opaque_and_session_only() {
    let r = rig().await;
    let anon = r.app.get("/api/v1/killswitch", None).await;
    assert_eq!(anon.status(), 401);
    assert!(!String::from_utf8_lossy(&common::body_bytes(anon).await).contains("engage_count"));
    assert_ne!(r.count_now().await, "");
    r.engage("x").await;
    assert_ne!(r.count_now().await, "");
}

/// AC-431: the route is unchanged in 43a: the old body (phrase only) still releases.
#[tokio::test]
async fn release_route_unchanged() {
    let r = rig().await;
    r.engage("x").await;
    let res = r
        .post(
            "/api/v1/killswitch/release",
            &serde_json::json!({ "phrase": PHRASE }).to_string(),
        )
        .await;
    assert_eq!(res.status(), 200);
    assert_eq!(r.get().await["engaged"], false);
}
