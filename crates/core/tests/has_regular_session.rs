//! `MarketCalendar::has_regular_session`: a trading day that is not special-only (AC-512).
//! Start-up uses it to pick the day it validates the paper square-off time on.

#![allow(clippy::unwrap_used)]

use bazaar_core::calendar::{CalendarError, MarketCalendar};
use bazaar_core::config::{CalendarConfig, parse_str};
use bazaar_core::segment::Segment::{self, Currency, Equity};
use chrono::NaiveDate;

const FIXTURE: &str = include_str!("../../../fixtures/config/calendar.toml");

/// Extra special sessions: a Sunday, the Thursday trading holiday (12 March), an ordinary Tuesday,
/// a Saturday with no announced hours, and a weekday mock.
const EXTRA: &str = r#"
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
date = "2026-03-12"
segments = ["equity"]
kind = "budget"
start = "11:00"
end = "12:00"
live_data = true
source = "synthetic"
verified_on = "2026-01-01"

[[special_session]]
date = "2026-01-06"
segments = ["equity"]
kind = "other"
start = "18:00"
end = "19:00"
live_data = true
source = "synthetic"
verified_on = "2026-01-01"

[[special_session]]
date = "2026-01-17"
segments = ["equity"]
kind = "other"
live_data = true
source = "synthetic"
verified_on = "2026-01-01"

[[special_session]]
date = "2026-01-07"
segments = ["equity"]
kind = "mock"
start = "18:00"
end = "19:00"
live_data = false
source = "synthetic"
verified_on = "2026-01-01"
"#;

fn calendar() -> MarketCalendar {
    let toml = format!("{FIXTURE}{EXTRA}");
    MarketCalendar::from_config(&parse_str::<CalendarConfig>(&toml).unwrap())
}

#[track_caller]
fn assert_regular(date: &str, segment: Segment, expected: bool) {
    let d: NaiveDate = date.parse().unwrap();
    assert_eq!(
        calendar().has_regular_session(d, segment),
        Ok(expected),
        "{date} {segment:?}"
    );
}

#[test]
fn has_regular_session_false_on_special_only_day() {
    // Saturday (muhurat), Sunday, weekday trading holiday, Saturday with hours not announced.
    for date in ["2026-11-07", "2026-01-11", "2026-03-12", "2026-01-17"] {
        assert_regular(date, Equity, false);
    }
}

#[test]
fn has_regular_session_false_on_a_day_with_no_trading_ac512() {
    assert_regular("2026-01-10", Equity, false); // plain Saturday
    assert_regular("2026-05-02", Equity, false); // mock-only Saturday
    assert_regular("2026-06-15", Equity, false); // plain trading holiday
}

#[test]
fn has_regular_session_true_on_a_trading_weekday_ac512() {
    assert_regular("2026-01-05", Equity, true); // plain Monday
    assert_regular("2026-01-06", Equity, true); // with a special session
    assert_regular("2026-01-07", Equity, true); // with a mock
    assert_regular("2026-04-02", Equity, true); // clearing holiday only
    assert_regular("2026-06-15", Currency, true); // holiday for equity only
}

#[test]
fn has_regular_session_refuses_an_uncovered_year_ac512() {
    let d: NaiveDate = "2027-01-04".parse().unwrap();
    assert_eq!(
        calendar().has_regular_session(d, Equity),
        Err(CalendarError::OutOfRange(d))
    );
}
