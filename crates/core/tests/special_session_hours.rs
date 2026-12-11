//! A special session whose hours are not listed is never reported open (AC-506).

#![allow(clippy::unwrap_used)]

use bazaar_core::calendar::{CalendarError, MarketCalendar, Session};
use bazaar_core::config::{CalendarConfig, parse_str};
use bazaar_core::segment::{InstrumentKind, Segment};
use chrono::{NaiveDate, TimeDelta, TimeZone, Utc};
use chrono_tz::Asia::Kolkata;

const FIXTURE: &str = include_str!("../../../fixtures/config/calendar.toml");

#[test]
fn special_session_without_hours_is_never_open_ac506() {
    let hours = "start = \"18:00\"\nend = \"19:00\"\n";
    assert_eq!(FIXTURE.matches(hours).count(), 1);
    let config: CalendarConfig = parse_str(&FIXTURE.replacen(hours, "", 1)).unwrap();
    let calendar = MarketCalendar::from_config(&config);
    // Saturday 7 November: the muhurat is the only thing that opens it.
    let date = NaiveDate::from_ymd_opt(2026, 11, 7).unwrap();
    let (segment, kind) = (Segment::Equity, InstrumentKind::CashNonFno);
    let midnight = Kolkata
        .from_local_datetime(&date.and_hms_opt(0, 0, 0).unwrap())
        .unwrap()
        .with_timezone(&Utc);
    for minute in 0..1440 {
        let at = midnight + TimeDelta::minutes(minute);
        let session = calendar.session_at(at, segment, kind);
        assert_eq!(session, Ok(Session::Closed), "{at}");
    }
    let refused = CalendarError::NoSession {
        date,
        segment,
        kind,
    };
    assert_eq!(
        calendar.close_time(date, segment, kind),
        Err(refused.clone())
    );
    assert_eq!(calendar.special_window(date, segment, kind), Err(refused));
}

/// An unannounced special session does not close the regular trading of a weekday.
#[test]
fn special_session_without_hours_leaves_a_weekday_open_ac506() {
    let moved = FIXTURE
        .replacen("start = \"18:00\"\nend = \"19:00\"\n", "", 1)
        .replacen("date = \"2026-11-07\"", "date = \"2026-11-06\"", 1);
    let calendar = MarketCalendar::from_config(&parse_str::<CalendarConfig>(&moved).unwrap());
    let at = Kolkata
        .with_ymd_and_hms(2026, 11, 6, 11, 0, 0)
        .unwrap()
        .with_timezone(&Utc);
    assert_eq!(
        calendar.session_at(at, Segment::Equity, InstrumentKind::CashNonFno),
        Ok(Session::Normal)
    );
}
