//! The normal-session window the bar builder (and later the candle download) asks for.

use bazaar_core::config::{CalendarConfig, parse_str};

use super::*;

/// Fictional session 10:00 to 14:00 IST; 12 March 2026 is a holiday, 14 March a Saturday.
fn window(kind: InstrumentKind, date: &str) -> Result<Option<(String, String)>, CalendarError> {
    let text = include_str!("../../../../../fixtures/config/calendar.toml");
    let calendar = MarketCalendar::from_config(&parse_str::<CalendarConfig>(text).unwrap());
    let ist = |t: DateTime<Utc>| t.with_timezone(&Kolkata).format("%F %R").to_string();
    let window = normal_window(&calendar, Segment::Equity, kind, date.parse().unwrap())?;
    Ok(window.map(|w| (ist(w.open), ist(w.end))))
}

#[test]
fn normal_window_runs_from_session_open_to_session_end() {
    assert_eq!(
        window(InstrumentKind::CashNonFno, "2026-03-11").unwrap(),
        Some(("2026-03-11 10:00".to_owned(), "2026-03-11 14:00".to_owned()))
    );
}

#[test]
fn normal_window_is_none_without_a_normal_session() {
    for (kind, date) in [
        (InstrumentKind::CashNonFno, "2026-03-12"),
        (InstrumentKind::CashNonFno, "2026-03-14"),
        (InstrumentKind::Derivative, "2026-03-11"),
    ] {
        assert_eq!(window(kind, date).unwrap(), None, "{kind:?} {date}");
    }
}

#[test]
fn normal_window_of_a_year_the_calendar_lacks_is_an_error() {
    let result = window(InstrumentKind::CashNonFno, "2025-12-31");
    assert!(
        matches!(result, Err(CalendarError::OutOfRange { .. })),
        "{result:?}"
    );
}
