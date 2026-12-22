//! LIVE slices 43a and 43b (AC-431, AC-433, AC-435): `engage_count` on GET, the actor step
//! `release_if`, the release route that takes the count, and the engage log line without the
//! reason. In-process router over a temp store and the real pipeline.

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
    ports::{AuditRepo, KillSwitchRepo},
    testutil::FakeClock,
};
use bazaar_execution::{
    audit::verify_chain,
    fills::RecordingExecutor,
    killswitch::ReleaseError,
    pipeline::{PipelineError, PipelineHandle},
};
use bazaar_server::{
    dto::ReleaseRequestDto,
    error::ApiError,
    runtime::{LedgerPnl, MarkSource, NoBaseline, ProdBase, UnavailableQuotes},
    security::SESSION_ACTOR,
    state::{KillSwitchRead, KillSwitchReading, ReadFuture},
};
use bazaar_store::SqliteStore;
use chrono::TimeZone;
use common::{HOST, ORIGIN, TestApp, body_json};
use sqlx::{ConnectOptions, sqlite::SqliteConnectOptions};

const RISK: &str = include_str!("../../../fixtures/config/risk.toml");
const PHRASE: &str = "RELEASE KILL SWITCH";
const ENGAGE: &str = "/api/v1/killswitch/engage";
const RELEASE: &str = "/api/v1/killswitch/release";
const EVENTS_SQL: &str = "SELECT COUNT(*) FROM kill_switch_events";
const RELEASED_SQL: &str = "SELECT COUNT(*) FROM audit_log WHERE kind = 'kill_switch_released'";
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
    let risk = bazaar_core::config::parse_str::<bazaar_core::config::RiskConfig>(RISK).unwrap();
    let ports = Ports {
        executor: RecordingExecutor::default(),
        pnl: LedgerPnl::new(
            store.clone(),
            Arc::new(MarkSource::new(clock.clone(), risk.data.max_quote_age_secs)),
            clock.clone(),
            risk.execution.paper_starting_cash_inr,
        ),
        quotes: UnavailableQuotes,
        base: ProdBase,
        clock: clock.clone(),
        calendar: calendar(),
        baseline: Arc::new(NoBaseline),
        cost: Arc::new(UnknownCost),
        ledger: Arc::new(bazaar_execution::fills::NoLedger),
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

/// The kill-switch needles (AC-431).
const KILL_NEEDLES: [&str; 4] = [".engage(", "release_if(", ".release(", "latch_flag("];

/// The one block release the owner's release path makes (AC-82), as rustfmt writes it.
const BLOCK_RELEASE_CALL: &str = "self.block.release(\n            LEDGER_BLOCK_RELEASE_ACTOR,";

/// Text of `outcomes.rs` before its test module, with the one pinned block release removed.
/// `None` when a pin fails: not exactly one such call, not exactly one `.release(`, or the
/// `block: Box<dyn BlockRelease>` field is gone.
fn outcomes_code_without_block_release(code: &str) -> Option<String> {
    let pinned = code.matches(BLOCK_RELEASE_CALL).count() == 1
        && code.matches(".release(").count() == 1
        && code.contains("block: Box<dyn BlockRelease>");
    pinned.then(|| code.replacen(BLOCK_RELEASE_CALL, "", 1))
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
    let needles = KILL_NEEDLES;
    // The fills test dir holds cfg(test) modules; skipped only if `fills.rs` declares no test
    // module of its own before its first `#[cfg(test)]` (so a new test dir elsewhere fails closed).
    let fills = std::fs::read_to_string(crates.join("execution/src/fills.rs")).unwrap();
    assert!(
        !fills
            .split("#[cfg(test)]")
            .next()
            .unwrap()
            .contains("mod tests"),
        "fills.rs declares `mod tests` in production code"
    );
    let mut bad = Vec::new();
    for f in files {
        if f.to_string_lossy()
            .replace('\\', "/")
            .contains("execution/src/fills/tests/")
        {
            continue;
        }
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
        // Slice 43b (AC-433): the release route is the one caller of `release_if` outside the
        // actor files; it goes through the handle, so the actor still serialises it.
        let code = if f.ends_with("backtest/src/ledger.rs") {
            code.replace("self.dp.release(token, date)", "")
        } else if f.ends_with("server/src/routes/killswitch.rs") {
            code.replacen(".release_if(", "", 1)
        } else if f.ends_with("execution/src/fills/outcomes.rs") {
            // The owner's block release (AC-82), pinned; ac80 guards where it may sit.
            match outcomes_code_without_block_release(code) {
                Some(rest) => rest,
                None => {
                    bad.push(format!("{} (block release pin)", f.display()));
                    continue;
                }
            }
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

/// The exemption is exact: the real call alone is removed, and every needle still hits the rest.
#[test]
fn block_release_exemption_is_exact() {
    let call = format!("{BLOCK_RELEASE_CALL}\n            reason,\n        )");
    let ok = format!("block: Box<dyn BlockRelease>,\nfn release() {{ {call}; }}");
    let rest = outcomes_code_without_block_release(&ok).expect("pins hold");
    assert!(!KILL_NEEDLES.iter().any(|n| rest.contains(n)), "{rest}");
    // A second call, a stray `.release(`, or a missing field breaks the pins.
    assert!(outcomes_code_without_block_release(&format!("{ok}\n{call}")).is_none());
    assert!(outcomes_code_without_block_release(&format!("{ok}\nx.release(a, b);")).is_none());
    assert!(
        outcomes_code_without_block_release(&ok.replace("block: Box<dyn BlockRelease>", ""))
            .is_none()
    );
    assert!(outcomes_code_without_block_release("fn nothing() {}").is_none());
    // Other needles planted next to the exempt call still hit after the removal.
    for planted in ["k.engage(x)", "k.release_if(a)", "latch_flag(1)"] {
        let rest = outcomes_code_without_block_release(&format!("{ok}\n{planted};")).unwrap();
        assert!(KILL_NEEDLES.iter().any(|n| rest.contains(n)), "{planted}");
    }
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

// ---- Slice 43b (AC-433): the release route takes the count the user saw. ----

impl Rig {
    async fn release(&self, phrase: &str, engage_count: &str) -> Response<Body> {
        let body = serde_json::json!({ "phrase": phrase, "engage_count": engage_count });
        self.post(RELEASE, &body.to_string()).await
    }

    /// (state-change rows, kill-switch audit rows): what a refused release must not move.
    async fn written(&self) -> (i64, i64) {
        (self.rows(EVENTS_SQL).await, self.rows(AUDIT_SQL).await)
    }

    async fn assert_still_engaged(&self, written: (i64, i64), what: &str) {
        assert_eq!(self.get().await["engaged"], true, "{what}: released");
        assert!(self.handle.kill_switch_latched(), "{what}: latch cleared");
        assert_eq!(
            self.written().await,
            written,
            "{what}: something was written"
        );
    }
}

/// Status and the problem body's `code`, with the body for further checks.
async fn refusal(res: Response<Body>) -> (u16, String, serde_json::Value) {
    let status = res.status().as_u16();
    let v = body_json(res).await;
    let code = v["code"].as_str().unwrap_or_default().to_owned();
    (status, code, v)
}

/// AC-433: the user read the state, the switch was engaged again (a repeat engage writes no row),
/// then the old Confirm arrives: 409 `kill_switch_changed`, still engaged. A fresh read releases.
#[tokio::test]
async fn ac433_late_release_after_new_engage_is_409() {
    let r = rig().await;
    r.engage("first").await;
    let seen = r.count_now().await;
    r.engage("again, while the dialog is open").await;
    r.engage("and once more").await;
    let before = r.written().await;

    let (status, code, body) = refusal(r.release(PHRASE, &seen).await).await;
    assert_eq!(
        (status, code.as_str()),
        (409, "kill_switch_changed"),
        "{body}"
    );
    r.assert_still_engaged(before, "late release").await;

    let now = r.count_now().await;
    let res = r.release(PHRASE, &now).await;
    assert_eq!(res.status(), 200);
    assert_eq!(body_json(res).await["engaged"], false);
    // An accepted release writes the same rows as before this slice.
    assert_eq!(r.written().await, (before.0 + 1, before.1 + 1));
    assert_eq!(r.rows(RELEASED_SQL).await, 1);
    assert!(!r.handle.kill_switch_latched());
}

/// AC-433: `engage_count` is required and a string: 422 naming the field, nothing released.
#[tokio::test]
async fn ac433_release_without_count_is_422() {
    let r = rig().await;
    r.engage("x").await;
    let before = r.written().await;
    let current = r.count_now().await;
    let mut bodies = vec![serde_json::json!({ "phrase": PHRASE })];
    for wrong in [
        serde_json::Value::Null,
        serde_json::json!(1),
        serde_json::json!(true),
        serde_json::json!([current]),
        serde_json::json!({ "value": current }),
    ] {
        bodies.push(serde_json::json!({ "phrase": PHRASE, "engage_count": wrong }));
    }
    // The shape is checked before the phrase: a wrong phrase with no count is the same 422.
    bodies.push(serde_json::json!({ "phrase": "WRONG PHRASE!!" }));
    for body in bodies {
        let (status, code, v) = refusal(r.post(RELEASE, &body.to_string()).await).await;
        assert_eq!(
            (status, code.as_str()),
            (422, "validation_error"),
            "{body}: {v}"
        );
        let named = v["errors"]
            .as_array()
            .is_some_and(|e| e.iter().any(|e| e["field"] == "engage_count"));
        assert!(named, "{body}: field engage_count not named: {v}");
        r.assert_still_engaged(before, &body.to_string()).await;
    }
}

/// AC-433: `deny_unknown_fields` is kept, beside a correct phrase and count, and a misspelt
/// key is not the field.
#[tokio::test]
async fn ac433_unknown_field_in_a_release_is_422() {
    let r = rig().await;
    r.engage("x").await;
    let before = r.written().await;
    let current = r.count_now().await;
    for body in [
        serde_json::json!({ "phrase": PHRASE, "engage_count": current, "force": true }),
        serde_json::json!({ "phrase": PHRASE, "engageCount": current }),
    ] {
        let (status, code, v) = refusal(r.post(RELEASE, &body.to_string()).await).await;
        assert_eq!(
            (status, code.as_str()),
            (422, "validation_error"),
            "{body}: {v}"
        );
        r.assert_still_engaged(before, &body.to_string()).await;
    }
}

/// AC-433: any string other than the current value is 409 with the NEW key, never
/// `kill_switch_engaged` (which means an order was refused).
#[tokio::test]
async fn ac433_stale_release_code_is_kill_switch_changed() {
    let r = rig().await;
    r.engage("a").await;
    let old = r.count_now().await;
    r.engage("b").await;
    let current = r.count_now().await;
    let before = r.written().await;
    for stale in [
        old,
        String::new(),
        "garbage-count-value".to_owned(),
        format!("{current} "),
        "9".repeat(500),
        format!("{current}0"),
    ] {
        let (status, code, v) = refusal(r.release(PHRASE, &stale).await).await;
        assert_ne!(code, "kill_switch_engaged", "{stale:?}");
        assert_eq!(
            (status, code.as_str()),
            (409, "kill_switch_changed"),
            "{stale:?}: {v}"
        );
        r.assert_still_engaged(before, &format!("{stale:?}")).await;
    }
}

/// AC-433: a value read before a restart is 409, even after the same number of engages.
#[tokio::test]
async fn ac433_count_from_before_a_restart_is_409() {
    let old = rig().await;
    old.engage("x").await;
    let stale = old.count_now().await;
    let new = restart(&old).await;
    new.engage("x").await;
    let before = new.written().await;
    let (status, code, v) = refusal(new.release(PHRASE, &stale).await).await;
    assert_eq!((status, code.as_str()), (409, "kill_switch_changed"), "{v}");
    new.assert_still_engaged(before, "pre-restart value").await;
}

/// AC-433: the typed phrase is checked first, whatever the count says.
#[tokio::test]
async fn ac433_wrong_phrase_is_403_before_the_count_is_compared() {
    let r = rig().await;
    r.engage("a").await;
    let stale = r.count_now().await;
    r.engage("b").await;
    let current = r.count_now().await;
    let before = r.written().await;
    let mut bodies = Vec::new();
    for count in [stale.as_str(), current.as_str(), ""] {
        let (status, code, v) = refusal(r.release("WRONG PHRASE!!", count).await).await;
        assert_eq!(
            (status, code.as_str()),
            (403, "release_phrase_mismatch"),
            "{count:?}: {v}"
        );
        r.assert_still_engaged(before, "wrong phrase").await;
        bodies.push((v["title"].clone(), v["detail"].clone(), v["errors"].clone()));
    }
    assert!(bodies.windows(2).all(|w| w[0] == w[1]), "{bodies:?}");
}

/// AC-433: an over-long count is refused by the 500-byte cap, nothing released.
#[tokio::test]
async fn ac433_over_long_count_is_422() {
    let r = rig().await;
    r.engage("x").await;
    let before = r.written().await;
    let (status, code, v) = refusal(r.release(PHRASE, &"9".repeat(501)).await).await;
    assert_eq!((status, code.as_str()), (422, "validation_error"), "{v}");
    r.assert_still_engaged(before, "501 bytes").await;
}

/// AC-433 (C5): the sent count and the phrase are neither echoed nor logged, on a stale value,
/// a wrong phrase, a wrong-type value and an accepted release.
#[tokio::test]
async fn ac433_count_and_phrase_are_never_logged_or_echoed() {
    let r = rig().await;
    r.engage("x").await;
    let current = r.count_now().await;
    let buf = Buf::default();
    let sub = tracing_subscriber::fmt()
        .with_writer(buf.clone())
        .with_ansi(false)
        .with_max_level(tracing::Level::TRACE)
        .finish();
    let _g = tracing::subscriber::set_default(sub);
    for (phrase, count, status) in [
        (PHRASE, "SENTCOUNT-stale", 409),
        ("SENTPHRASE-wrong", "SENTCOUNT-other", 403),
    ] {
        let res = r.release(phrase, count).await;
        assert_eq!(res.status(), status);
        let body = String::from_utf8(common::body_bytes(res).await).unwrap();
        assert!(
            !body.contains("SENT") && !body.contains(PHRASE),
            "echoed: {body}"
        );
        assert!(!body.contains(&current), "the body names the count: {body}");
    }
    let long = format!("token=abc123{}", "9".repeat(600));
    for (phrase, count, status) in [
        ("token=abc123", current.as_str(), 403),
        (PHRASE, "token=abc123", 409),
        (PHRASE, long.as_str(), 422),
    ] {
        let res = r.release(phrase, count).await;
        assert_eq!(res.status(), status);
        let body = String::from_utf8(common::body_bytes(res).await).unwrap();
        assert!(
            !body.contains("abc123") && !body.contains(PHRASE),
            "echoed: {body}"
        );
    }
    let wrong_type = format!(r#"{{"phrase":"{PHRASE}","engage_count":987654321}}"#);
    let res = r.post(RELEASE, &wrong_type).await;
    assert_eq!(res.status(), 422);
    let body = String::from_utf8(common::body_bytes(res).await).unwrap();
    assert!(
        !body.contains("987654321") && !body.contains(PHRASE),
        "echoed: {body}"
    );
    assert_eq!(r.release(PHRASE, &current).await.status(), 200);
    let captured = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
    assert!(
        captured.contains("kill switch released"),
        "capture is not working: {captured}"
    );
    for secret in ["SENT", "abc123", PHRASE, "987654321", current.as_str()] {
        assert!(!captured.contains(secret), "{secret} logged: {captured}");
    }
}

/// AC-433: the route calls the AC-431 actor step only, and no non-test code anywhere releases
/// without the count compare (`pipeline.rs` defines the old call, so it is left out).
#[test]
fn ac433_release_route_calls_release_if_only() {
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
    let prod = |f: &std::path::Path| -> String {
        let src = std::fs::read_to_string(f).unwrap();
        src.split("#[cfg(test)]")
            .next()
            .unwrap_or_default()
            .split_whitespace()
            .collect()
    };
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for c in std::fs::read_dir(&crates).unwrap() {
        let src = c.unwrap().path().join("src");
        if src.is_dir() {
            walk(&src, &mut files);
        }
    }
    let route = crates.join("server/src/routes/killswitch.rs");
    assert!(
        prod(&route).contains(".release_if("),
        "route does not call release_if"
    );
    let bad: Vec<_> = files
        .iter()
        .filter(|f| !f.ends_with("execution/src/pipeline.rs"))
        .filter(|f| prod(f).contains("set_kill_switch(false"))
        .collect();
    assert!(bad.is_empty(), "release without the count: {bad:?}");
}

/// AC-433, AC-432 (one PR): the published contract requires `engage_count` as a string, lists
/// the 409, and the committed web types were regenerated.
#[test]
fn ac433_openapi_requires_engage_count_and_lists_409() {
    let doc: serde_json::Value =
        serde_json::from_str(&bazaar_server::openapi::document().to_pretty_json().unwrap())
            .unwrap();
    let dto = &doc["components"]["schemas"]["ReleaseRequestDto"];
    assert_eq!(dto["properties"]["engage_count"]["type"], "string", "{dto}");
    let required = dto["required"].as_array().unwrap();
    assert!(required.iter().any(|f| f == "engage_count"), "{dto}");
    assert!(required.iter().any(|f| f == "phrase"), "{dto}");
    let responses = &doc["paths"]["/api/v1/killswitch/release"]["post"]["responses"];
    assert!(
        responses.get("409").is_some(),
        "409 not documented: {responses}"
    );

    let ts = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../web/src/api/schema.d.ts"
    ))
    .unwrap();
    let block = ts
        .split("ReleaseRequestDto: {")
        .nth(1)
        .and_then(|s| s.split("};").next())
        .expect("ReleaseRequestDto in schema.d.ts");
    assert!(
        block.contains("engage_count: string;"),
        "regenerate the types: {block}"
    );
}

/// AC-433: both `CountChanged` errors map to the new refusal, not to `internal`.
#[test]
fn ac433_count_changed_maps_to_kill_switch_changed() {
    for e in [
        PipelineError::CountChanged,
        PipelineError::Release(ReleaseError::CountChanged),
    ] {
        assert!(matches!(ApiError::from(e), ApiError::KillSwitchChanged));
    }
}

/// AC-433: an engage by the breaker (not the button) also makes the open dialog's value stale,
/// and the 409 carries nothing about the switch: no reason, count or phrase.
#[tokio::test]
async fn ac433_breaker_engage_after_the_read_is_409() {
    let r = rig().await;
    r.engage("MANUALREASON").await;
    let seen = r.count_now().await;
    r.handle
        .set_kill_switch(true, "breaker", "daily loss limit")
        .await
        .unwrap();
    let current = r.count_now().await;
    let before = r.written().await;
    let (status, code, v) = refusal(r.release(PHRASE, &seen).await).await;
    assert_eq!((status, code.as_str()), (409, "kill_switch_changed"), "{v}");
    let body = v.to_string();
    for hidden in [
        PHRASE,
        seen.as_str(),
        current.as_str(),
        "MANUALREASON",
        "daily loss limit",
    ] {
        assert!(!body.contains(hidden), "{hidden} in {body}");
    }
    r.assert_still_engaged(before, "breaker engage").await;
    assert_eq!(r.rows(RELEASED_SQL).await, 0);
}

/// AC-433: an engage whose save failed (latch only, no row) still moves the value.
#[tokio::test]
async fn ac433_failed_save_engage_after_the_read_is_409() {
    let r = rig().await;
    let mut c = SqliteConnectOptions::new()
        .filename(&r.db)
        .connect()
        .await
        .unwrap();
    sqlx::query(
        "CREATE TRIGGER fail_engage BEFORE INSERT ON kill_switch_events \
         BEGIN SELECT RAISE(ABORT, 'x'); END",
    )
    .execute(&mut c)
    .await
    .unwrap();
    assert_eq!(r.post(ENGAGE, r#"{"reason":"a"}"#).await.status(), 503);
    let seen = r.count_now().await;
    assert_eq!(r.post(ENGAGE, r#"{"reason":"b"}"#).await.status(), 503);
    let (status, code, v) = refusal(r.release(PHRASE, &seen).await).await;
    assert_eq!((status, code.as_str()), (409, "kill_switch_changed"), "{v}");
    assert!(r.handle.kill_switch_latched(), "latch cleared");
    assert_eq!(r.rows(RELEASED_SQL).await, 0);
}

/// AC-433: the request that released once, replayed after a re-engage, is refused. The accepted
/// release is stored under the session actor and the audit chain still verifies.
#[tokio::test]
async fn ac433_replayed_release_is_409_and_the_audit_chain_holds() {
    let r = rig().await;
    r.engage("a").await;
    let seen = r.count_now().await;
    assert_eq!(r.release(PHRASE, &seen).await.status(), 200);
    let by_session = format!(
        "SELECT COUNT(*) FROM audit_log WHERE kind = 'kill_switch_released' AND actor = '{SESSION_ACTOR}'"
    );
    assert_eq!(r.rows(&by_session).await, 1, "actor comes from the session");
    r.engage("b").await;
    let before = r.written().await;
    let (status, code, v) = refusal(r.release(PHRASE, &seen).await).await;
    assert_eq!((status, code.as_str()), (409, "kill_switch_changed"), "{v}");
    r.assert_still_engaged(before, "replay").await;
    let store = open_store(&r.db).await.unwrap();
    let rows = AuditRepo::read_all(&store).await.unwrap();
    assert_eq!(verify_chain(&rows), Ok(()));
}

/// AC-433 (C2): a release and an engage sent together always end engaged.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ac433_release_and_engage_together_end_engaged() {
    let r = rig().await;
    for round in 0..25 {
        r.engage("a").await;
        let seen = r.count_now().await;
        let (released, ()) = tokio::join!(r.release(PHRASE, &seen), r.engage("b"));
        let status = released.status().as_u16();
        if status != 200 {
            let v = body_json(released).await;
            assert_eq!(status, 409, "round {round}: {v}");
            assert_eq!(v["code"], "kill_switch_changed", "round {round}");
        }
        assert!(r.handle.kill_switch_latched(), "round {round}");
        assert_eq!(r.get().await["engaged"], true, "round {round}");
    }
}

/// AC-433: the request type's `Debug` prints neither field.
#[test]
fn ac433_release_request_debug_prints_no_field() {
    let dto: ReleaseRequestDto = serde_json::from_value(
        serde_json::json!({ "phrase": "SENTPHRASE", "engage_count": "SENTCOUNT" }),
    )
    .unwrap();
    let shown = format!("{dto:?}");
    assert!(!shown.contains("SENT"), "{shown}");
}
