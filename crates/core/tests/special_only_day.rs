//! On a weekend or holiday whose only session is a special one, only that window is open and the
//! day closes when it ends (AC-510).
//!
//! The fixture calendar is fictional: non-F&O cash is pre-open 09:40, normal 10:00-14:00; F&O cash
//! is normal 10:00-14:00 and closing auction to 14:20; derivatives 10:00-14:30; currency
//! 09:00-16:00.

#![allow(clippy::unwrap_used)]

use bazaar_core::calendar::{CalendarError, MarketCalendar, Session};
use bazaar_core::config::{CalendarConfig, parse_str};
use bazaar_core::segment::InstrumentKind::{self, CashFno, CashNonFno, Derivative};
use bazaar_core::segment::Segment::{self, Currency, Equity, EquityDerivatives};
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use chrono_tz::Asia::Kolkata;
use std::fmt::Write as _;

const FIXTURE: &str = include_str!("../../../fixtures/config/calendar.toml");

const BOTH: &str = r#"["equity", "equity_derivatives"]"#;
const EQUITY: &str = r#"["equity"]"#;

const MARKETS: [(Segment, InstrumentKind); 3] = [
    (Equity, CashNonFno),
    (Equity, CashFno),
    (EquityDerivatives, Derivative),
];

/// Saturday, Sunday and a Thursday trading holiday, each ending before every regular close.
const SPECIAL_ONLY: [(&str, &str, &str, &str, &str); 3] = [
    ("2026-01-10", BOTH, "other", "11:00", "12:00"),
    ("2026-01-11", BOTH, "other", "11:00", "12:00"),
    ("2026-03-12", BOTH, "budget", "11:00", "12:00"),
];

/// The fixture calendar plus one special session per `(date, segments, kind, start, end)`.
fn calendar(rows: &[(&str, &str, &str, &str, &str)]) -> MarketCalendar {
    let mut toml = FIXTURE.to_owned();
    for (date, segments, kind, start, end) in rows {
        write!(
            toml,
            "\n[[special_session]]\ndate = \"{date}\"\nsegments = {segments}\nkind = \"{kind}\"\n\
             start = \"{start}\"\nend = \"{end}\"\nlive_data = {}\nsource = \"synthetic\"\n\
             verified_on = \"2026-01-01\"\n",
            *kind != "mock",
        )
        .unwrap();
    }
    MarketCalendar::from_config(&parse_str::<CalendarConfig>(&toml).unwrap())
}

fn day(date: &str) -> NaiveDate {
    date.parse().unwrap()
}

fn at(date: &str, time: &str) -> DateTime<Utc> {
    let local = day(date).and_time(format!("{time}:00").parse().unwrap());
    Kolkata
        .from_local_datetime(&local)
        .unwrap()
        .with_timezone(&Utc)
}

fn special(name: &str) -> Session {
    Session::Special(name.to_owned())
}

#[track_caller]
fn assert_phases(
    cal: &MarketCalendar,
    date: &str,
    (segment, kind): (Segment, InstrumentKind),
    expected: &[(&str, Session)],
) {
    for (time, session) in expected {
        assert_eq!(
            cal.session_at(at(date, time), segment, kind).as_ref(),
            Ok(session),
            "{date} {time} {segment:?}/{kind:?}"
        );
    }
}

#[track_caller]
fn assert_close(
    cal: &MarketCalendar,
    date: &str,
    (segment, kind): (Segment, InstrumentKind),
    time: &str,
) {
    assert_eq!(
        cal.close_time(day(date), segment, kind),
        Ok(at(date, time)),
        "{date} {segment:?}/{kind:?}"
    );
}

/// Every minute of the day is `Closed` except `start..end`, which is the special session.
#[track_caller]
fn assert_only_open_in(
    cal: &MarketCalendar,
    date: &str,
    market: (Segment, InstrumentKind),
    name: &str,
    (start, end): (&str, &str),
) {
    for minute in 0..1440 {
        let time = format!("{:02}:{:02}", minute / 60, minute % 60);
        // Zero-padded HH:MM strings order the same way as the times.
        let session = if (start..end).contains(&time.as_str()) {
            special(name)
        } else {
            Session::Closed
        };
        assert_phases(cal, date, market, &[(&time, session)]);
    }
}

/// SEC-T1: a Saturday, a Sunday and a Thursday trading holiday, for every kind of market. The
/// minute sweep covers regular pre-open, normal, closing auction and both ends of the window.
#[test]
fn special_only_day_regular_hours_are_closed() {
    let cal = calendar(&SPECIAL_ONLY);
    for (date, _, name, start, end) in SPECIAL_ONLY {
        for market in MARKETS {
            assert_only_open_in(&cal, date, market, name, (start, end));
        }
    }
    // The fixture's own Saturday evening session, after every regular close.
    for market in MARKETS {
        assert_only_open_in(&cal, "2026-11-07", market, "muhurat", ("18:00", "19:00"));
    }
}

/// SEC-T2: the window ends before the regular close (the case a "later of the two" rule gets
/// wrong), and once after it.
#[test]
fn special_only_day_close_time_is_the_special_end() {
    let cal = calendar(&SPECIAL_ONLY);
    for market in MARKETS {
        for (date, _, _, _, end) in SPECIAL_ONLY {
            assert_close(&cal, date, market, end);
            // Closed hours do not stop it being a trading day.
            assert_eq!(cal.is_trading_day(day(date), market.0), Ok(true), "{date}");
        }
        assert_close(&cal, "2026-11-07", market, "19:00");
    }
}

/// SEC-T3: a weekday, including one with only a clearing holiday, keeps its regular phases around
/// the special window, and closes at the later of the two ends.
#[test]
fn regular_day_with_special_session_unchanged() {
    let cal = calendar(&[
        ("2026-01-06", EQUITY, "other", "08:00", "09:00"),
        ("2026-04-02", EQUITY, "other", "08:00", "09:00"),
        ("2026-01-07", EQUITY, "other", "18:00", "19:00"),
    ]);
    for date in ["2026-01-06", "2026-04-02"] {
        assert_phases(
            &cal,
            date,
            (Equity, CashNonFno),
            &[
                ("08:00", special("other")),
                ("08:59", special("other")),
                ("09:00", Session::Closed),
                ("09:39", Session::Closed),
                ("09:45", Session::PreOpen),
                ("10:30", Session::Normal),
                ("14:00", Session::Closed),
            ],
        );
        assert_phases(
            &cal,
            date,
            (Equity, CashFno),
            &[
                ("08:30", special("other")),
                ("10:30", Session::Normal),
                ("14:10", Session::ClosingAuction),
                ("14:20", Session::Closed),
            ],
        );
    }
    // The special session ends first: the regular close stands.
    assert_close(&cal, "2026-01-06", (Equity, CashNonFno), "14:00");
    assert_close(&cal, "2026-01-06", (Equity, CashFno), "14:20");
    assert_close(&cal, "2026-04-02", (Equity, CashNonFno), "14:00");
    // The special session ends last: it extends the day.
    assert_phases(
        &cal,
        "2026-01-07",
        (Equity, CashNonFno),
        &[
            ("09:45", Session::PreOpen),
            ("10:30", Session::Normal),
            ("15:00", Session::Closed),
            ("18:30", special("other")),
            ("19:00", Session::Closed),
        ],
    );
    assert_phases(
        &cal,
        "2026-01-07",
        (Equity, CashFno),
        &[("14:10", Session::ClosingAuction)],
    );
    assert_close(&cal, "2026-01-07", (Equity, CashNonFno), "19:00");
    assert_close(&cal, "2026-01-07", (Equity, CashFno), "19:00");
}

/// SEC-T4: 15 June is a holiday for equity only. The special session changes equity's day and
/// leaves the currency segment's ordinary Monday alone, although it is listed for both.
#[test]
fn special_only_day_is_decided_per_segment_ac510() {
    let segments = r#"["equity", "currency"]"#;
    let cal = calendar(&[("2026-06-15", segments, "other", "17:00", "18:00")]);
    assert_only_open_in(
        &cal,
        "2026-06-15",
        (Equity, CashNonFno),
        "other",
        ("17:00", "18:00"),
    );
    assert_close(&cal, "2026-06-15", (Equity, CashNonFno), "18:00");
    assert_phases(
        &cal,
        "2026-06-15",
        (Currency, CashNonFno),
        &[
            ("09:30", Session::Normal),
            ("13:00", Session::Normal),
            ("16:00", Session::Closed),
            ("17:30", special("other")),
        ],
    );
    assert_close(&cal, "2026-06-15", (Currency, CashNonFno), "18:00");
}

/// SEC-T4: a segment the weekend session does not list stays shut.
#[test]
fn unlisted_segment_stays_closed_on_a_special_weekend_ac510() {
    let cal = calendar(&[("2026-01-10", BOTH, "other", "11:00", "12:00")]);
    assert_phases(
        &cal,
        "2026-01-10",
        (Currency, CashNonFno),
        &[("11:30", Session::Closed), ("13:00", Session::Closed)],
    );
    assert_eq!(
        cal.close_time(day("2026-01-10"), Currency, CashNonFno),
        Err(CalendarError::NotTradingDay(day("2026-01-10")))
    );
}

/// SEC-T5: a mock session neither changes a regular day nor opens a weekend.
#[test]
fn mock_session_never_decides_the_day_ac510() {
    let cal = calendar(&[("2026-01-06", EQUITY, "mock", "18:00", "19:00")]);
    assert_phases(
        &cal,
        "2026-01-06",
        (Equity, CashNonFno),
        &[
            ("09:45", Session::PreOpen),
            ("10:30", Session::Normal),
            ("15:00", Session::Closed),
            ("18:30", special("mock")),
        ],
    );
    assert_close(&cal, "2026-01-06", (Equity, CashNonFno), "14:00");
    // The fixture's Saturday mock, 11:00-12:00.
    assert_only_open_in(
        &cal,
        "2026-05-02",
        (Equity, CashNonFno),
        "mock",
        ("11:00", "12:00"),
    );
    assert_eq!(
        cal.close_time(day("2026-05-02"), Equity, CashNonFno),
        Err(CalendarError::NotTradingDay(day("2026-05-02")))
    );
}

/// SEC-T5 / C1: errors are unchanged for a year the calendar does not cover.
#[test]
fn uncovered_year_is_still_out_of_range_ac510() {
    let cal = calendar(&[]);
    let date = "2027-01-02";
    let refused = CalendarError::OutOfRange(day(date));
    assert_eq!(
        cal.session_at(at(date, "11:00"), Equity, CashNonFno),
        Err(refused.clone())
    );
    assert_eq!(cal.close_time(day(date), Equity, CashNonFno), Err(refused));
}
