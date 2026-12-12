//! AC-512 (slice 10b4): start-up validates the paper square-off time on the latest day on or
//! before today that has a regular session, so a special-only day does not stop the server.
//! A special-only day has no paper fills (fail closed).
//! `runtime::start` only builds the runtime over a temp database: nothing binds and no broker or
//! feed is wired. The calendar is synthetic; the square-off time is the risk fixture's 15:15.

#![allow(clippy::unwrap_used, clippy::panic)]

mod common;

use std::path::Path;
use std::sync::Arc;

use bazaar_core::calendar::MarketCalendar;
use bazaar_core::config::{CalendarConfig, parse_str};
use bazaar_core::segment::{InstrumentKind, Segment};
use bazaar_core::testutil::FakeClock;
use bazaar_paper::fill::session_open;
use bazaar_server::runtime::{Runtime, StartError, start};
use chrono::TimeZone;
use common::{TestApp, body_json};

const RISK: &str = include_str!("../../../fixtures/config/risk.toml");

/// January 2026. Up to Thursday the 8th the regular session ends at 11:00, so validating on any
/// day before Friday the 9th refuses 15:15: only the LATEST regular day passes.
/// Sat 10, Sun 11 and Mon 12 (a holiday) are special-only; Tue 13 is a plain holiday.
const CALENDAR: &str = r#"
schema_version = 1
verified_on = "2026-01-01"
source = "synthetic"
covered_years = [2026]

[[session]]
segment = "equity"
applies_to = "cash_non_fno"
phase = "normal"
start = "09:15"
end = "11:00"
effective_from = "2020-01-01"
effective_to = "2026-01-08"
source = "synthetic"

[[session]]
segment = "equity"
applies_to = "cash_non_fno"
phase = "normal"
start = "09:15"
end = "15:30"
effective_from = "2026-01-09"
source = "synthetic"

[[holiday]]
date = "2026-01-12"
segments = ["equity"]
kind = "trading"
name = "Fictional Monday holiday"

[[holiday]]
date = "2026-01-13"
segments = ["equity"]
kind = "trading"
name = "Fictional Tuesday holiday"

[[special_session]]
date = "2026-01-10"
segments = ["equity"]
kind = "other"
start = "18:00"
end = "19:00"
live_data = true
source = "synthetic"
verified_on = "2026-01-01"

[[special_session]]
date = "2026-01-11"
segments = ["equity"]
kind = "other"
start = "11:00"
end = "12:00"
live_data = true
source = "synthetic"
verified_on = "2026-01-01"

[[special_session]]
date = "2026-01-12"
segments = ["equity"]
kind = "muhurat"
start = "18:00"
end = "19:00"
live_data = true
source = "synthetic"
verified_on = "2026-01-01"
"#;

/// Every weekday of the covered year up to today is a holiday and today is special-only.
const NO_REGULAR_DAY: &str = r#"
schema_version = 1
verified_on = "2026-01-01"
source = "synthetic"
covered_years = [2026]

[[session]]
segment = "equity"
applies_to = "cash_non_fno"
phase = "normal"
start = "09:15"
end = "15:30"
effective_from = "2020-01-01"
source = "synthetic"

[[holiday]]
date = "2026-01-01"
segments = ["equity"]
kind = "trading"
name = "Fictional Thursday holiday"

[[holiday]]
date = "2026-01-02"
segments = ["equity"]
kind = "trading"
name = "Fictional Friday holiday"

[[special_session]]
date = "2026-01-03"
segments = ["equity"]
kind = "other"
start = "18:00"
end = "19:00"
live_data = true
source = "synthetic"
verified_on = "2026-01-01"
"#;

/// The regular session ends at 15:30 up to Thursday the 8th and at 11:00 from Friday the 9th, so
/// 15:15 is refused on the latest regular day and would pass on the one before. Sat 10 is
/// special-only.
const SHORTENED_LATEST_DAY: &str = r#"
schema_version = 1
verified_on = "2026-01-01"
source = "synthetic"
covered_years = [2026]

[[session]]
segment = "equity"
applies_to = "cash_non_fno"
phase = "normal"
start = "09:15"
end = "15:30"
effective_from = "2020-01-01"
effective_to = "2026-01-08"
source = "synthetic"

[[session]]
segment = "equity"
applies_to = "cash_non_fno"
phase = "normal"
start = "09:15"
end = "11:00"
effective_from = "2026-01-09"
source = "synthetic"

[[special_session]]
date = "2026-01-10"
segments = ["equity"]
kind = "other"
start = "18:00"
end = "19:00"
live_data = true
source = "synthetic"
verified_on = "2026-01-01"
"#;

fn parse_calendar(toml: &str) -> MarketCalendar {
    MarketCalendar::from_config(&parse_str::<CalendarConfig>(toml).unwrap())
}

/// A first start on `day` January 2026 at 11:00 IST over a fresh database.
async fn boot(calendar: &str, day: u32) -> (Result<Runtime, StartError>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let config = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
    let calendar = parse_calendar(calendar);
    let now = chrono_tz::Asia::Kolkata.with_ymd_and_hms(2026, 1, day, 11, 0, 0);
    let clock = Arc::new(FakeClock::at(now.unwrap()));
    let db = dir.path().join("t.db");
    (start(&db, RISK, &config, clock, calendar).await, dir)
}

/// Start-up succeeds on `day` and the kill-switch route over that runtime answers.
async fn assert_starts_and_kill_switch_answers(day: u32) {
    let (started, _dir) = boot(CALENDAR, day).await;
    let rt = started.unwrap_or_else(|e| panic!("start on January {day}: {e}"));
    let (handle, kill_switch) = (rt.handle.clone(), rt.kill_switch.clone());
    let app = TestApp::with_state(false, |s| s.with_pipeline(handle, kill_switch));
    let cookie = app.login().await;
    let res = app.get("/api/v1/killswitch", Some(&cookie)).await;
    assert_eq!(res.status(), 200, "January {day}");
    assert_eq!(body_json(res).await["engaged"], false, "January {day}");
}

/// A Saturday, a Sunday (the day before it is special-only too) and a weekday holiday.
#[tokio::test]
async fn startup_on_special_only_day_uses_last_regular_day() {
    for day in [10, 11, 12] {
        assert_starts_and_kill_switch_answers(day).await;
    }
}

/// A holiday whose previous trading days are three special-only days in a row: one step back is
/// not enough.
#[tokio::test]
async fn startup_after_special_only_day_uses_last_regular_day() {
    assert_starts_and_kill_switch_answers(13).await;
}

/// No regular day back to the start of the covered years: start fails closed, as `Paper`, with
/// the calendar's out-of-range error (not the square-off "outside session" refusal).
#[tokio::test]
async fn startup_with_no_regular_day_in_covered_years_fails_ac512() {
    let (started, _dir) = boot(NO_REGULAR_DAY, 3).await;
    match started {
        Err(StartError::Paper(m)) => assert!(
            m.contains("2025-12-31 is outside the years covered by calendar.toml"),
            "{m}"
        ),
        other => panic!("expected StartError::Paper, got {other:?}"),
    }
}

/// "On or before today" includes today, and the pick never walks on to an older day where 15:15
/// would pass: starting on Friday the 9th (regular) or Saturday the 10th (special-only) both
/// validate on the 9th and are refused by the square-off rule. Thursday the 8th starts, which
/// shows the older day really does accept 15:15.
#[tokio::test]
async fn startup_on_regular_day_validates_today_ac512() {
    let (older, _dir) = boot(SHORTENED_LATEST_DAY, 8).await;
    assert!(older.is_ok(), "January 8: {:?}", older.err());
    for day in [9, 10] {
        let (started, _dir) = boot(SHORTENED_LATEST_DAY, day).await;
        match started {
            Err(StartError::Paper(m)) => assert!(
                m.contains("square-off time is not inside the normal session"),
                "January {day}: {m}"
            ),
            other => panic!("January {day}: expected StartError::Paper, got {other:?}"),
        }
    }
}

/// The paper fill check is closed all through a special-only day, in regular hours and inside the
/// special window: a Saturday (the 10th) and a weekday holiday (Monday the 12th).
#[test]
fn no_paper_fill_on_special_only_day_ac512() {
    let cal = parse_calendar(CALENDAR);
    let open = |day, hour, minute| {
        let at = chrono_tz::Asia::Kolkata.with_ymd_and_hms(2026, 1, day, hour, minute, 0);
        session_open(
            &cal,
            at.unwrap(),
            Segment::Equity,
            InstrumentKind::CashNonFno,
        )
    };
    assert!(open(9, 11, 0), "an ordinary Friday in regular hours");
    for day in [10, 12] {
        assert!(!open(day, 11, 0), "January {day}, regular hours");
        assert!(!open(day, 18, 30), "January {day}, special window");
    }
}
