//! Unit tests of the expected-bar list, the reply parsing and the new config key.

use bazaar_core::config::{CalendarConfig, DataConfig, parse_str};

use super::*;

const CALENDAR: &str = include_str!("../../../../../../fixtures/config/calendar.toml");
const DATA: &str = include_str!("../../../../../../config/data.toml");
const T: &str = "2026-08-03T00:00:00+0530";

fn calendar(text: &str) -> MarketCalendar {
    MarketCalendar::from_config(&parse_str::<CalendarConfig>(text).unwrap())
}

fn ist(date: &str, time: &str) -> DateTime<Tz> {
    DateTime::parse_from_str(&format!("{date}T{time}:00+0530"), "%Y-%m-%dT%H:%M:%S%z")
        .unwrap()
        .with_timezone(&Kolkata)
}

fn request(interval: Interval, from: &str, to: &str) -> CandleRequest {
    CandleRequest {
        instrument_token: 1,
        symbol: "TESTSYM".to_owned(),
        interval,
        segment: Segment::Equity,
        kind: InstrumentKind::CashNonFno,
        from: from.parse().unwrap(),
        to: to.parse().unwrap(),
    }
}

fn expected(calendar: &MarketCalendar, request: &CandleRequest) -> Result<Slots, CalendarError> {
    slots(calendar, request, request.to)
}

/// The fixture session is 10:00 to 14:00; 12 March is its holiday, 14 and 15 March a weekend.
#[test]
fn candle_expected_daily_bars_skip_holiday_and_weekend() {
    let request = request(Interval::Day, "2026-03-11", "2026-03-16");
    let want = ["2026-03-11", "2026-03-13", "2026-03-16"]
        .map(|day| (ist(day, "00:00"), ist(day, "14:00")));
    assert_eq!(
        expected(&calendar(CALENDAR), &request).unwrap(),
        Slots::from(want)
    );
}

#[test]
fn candle_expected_last_intraday_bar_is_cut_at_session_close() {
    let short = CALENDAR.replace(r#"end = "14:00""#, r#"end = "13:45""#);
    let request = request(Interval::Min60, "2026-08-03", "2026-08-03");
    let want = [
        ("10:00", "11:00"),
        ("11:00", "12:00"),
        ("12:00", "13:00"),
        ("13:00", "13:45"),
    ]
    .map(|(start, close)| (ist("2026-08-03", start), ist("2026-08-03", close)));
    assert_eq!(
        expected(&calendar(&short), &request).unwrap(),
        Slots::from(want)
    );
}

#[test]
fn candle_year_outside_the_calendar_is_an_error() {
    let request = request(Interval::Day, "2025-12-31", "2026-01-02");
    let result = expected(&calendar(CALENDAR), &request);
    assert!(
        matches!(result, Err(CalendarError::OutOfRange { .. })),
        "{result:?}"
    );
}

#[test]
fn candle_trading_day_without_session_hours_is_an_error() {
    let mut request = request(Interval::Day, "2026-08-03", "2026-08-03");
    request.kind = InstrumentKind::Derivative;
    let result = expected(&calendar(CALENDAR), &request);
    assert!(
        matches!(result, Err(CalendarError::NoSession { .. })),
        "{result:?}"
    );
}

fn reply(rows: &str) -> Result<Reply, serde_json::Error> {
    serde_json::from_str(&format!(r#"{{"candles":[{rows}]}}"#))
}

/// Two daily bars are asked for: 3 and 4 August.
fn parsed(rows: &str, adjusted: bool) -> Result<Vec<Candle>, ChunkCause> {
    let asked = ["2026-08-03", "2026-08-04"].map(|d| (ist(d, "00:00"), ist(d, "14:00")));
    let reply = reply(rows).unwrap();
    parse(reply, Slots::from(asked), Interval::Day, adjusted)
}

fn refusal(rows: &str) -> String {
    parsed(rows, true).expect_err(rows).to_string()
}

fn row(time: &str) -> String {
    format!(r#"["{time}",100,102,99,101,10]"#)
}

#[test]
fn candle_row_keeps_exact_prices_close_time_and_adjusted_flag() {
    let row = format!(r#"["{T}",1234.05,1240.10,1230.15,1234.95,10]"#);
    for adjusted in [true, false] {
        let ohlc = ["1234.05", "1240.10", "1230.15", "1234.95"].map(|p| p.parse().unwrap());
        let close = ist("2026-08-03", "14:00");
        let want = Candle::new(close, Interval::Day, ohlc, 10, adjusted).unwrap();
        assert_eq!(parsed(&row, adjusted).unwrap(), [want]);
    }
}

#[test]
fn candle_one_bad_row_refuses_the_whole_reply() {
    let next = "2026-08-04T00:00:00+0530";
    let price = "a price is not a positive number";
    let shape = "prices contradict each other";
    for (bad_row, rule) in [
        (format!(r#"["{next}",0,102,99,101,10]"#), price),
        (format!(r#"["{next}",100,102,-99,101,10]"#), price),
        (format!(r#"["{next}",100,null,99,101,10]"#), price),
        (format!(r#"["{next}",100,102,99,"101",10]"#), price),
        (format!(r#"["{next}",100,99,102,101,10]"#), shape),
        (format!(r#"["{next}",100,102,99,103,10]"#), shape),
        (row("yesterday"), "unreadable bar time"),
    ] {
        assert_eq!(
            refusal(&format!("{},{bad_row}", row(T))),
            format!("bad response: {rule}")
        );
    }
}

#[test]
fn candle_row_with_missing_column_or_negative_volume_is_not_a_reply() {
    for bad_row in [
        format!(r#"["{T}",100,102,99,101]"#),
        format!(r#"["{T}",100,102,99,101,-1]"#),
    ] {
        assert!(reply(&bad_row).is_err(), "{bad_row}");
    }
}

/// A Sunday special session the calendar does not list, and the same bar twice.
#[test]
fn candle_unexpected_or_repeated_bar_is_refused_naming_date_and_calendar() {
    assert_eq!(parsed(&row(T), true).unwrap().len(), 1);
    for (rows, date) in [
        (row("2026-11-08T00:00:00+0530"), "2026-11-08"),
        (format!("{},{}", row(T), row(T)), "2026-08-03"),
    ] {
        let message = refusal(&rows);
        assert!(
            message.contains("the calendar expects no bar at") && message.contains(date),
            "{message}"
        );
    }
}

#[test]
fn candle_interval_names_match_kite() {
    let names = [
        (Interval::Min1, "minute"),
        (Interval::Min3, "3minute"),
        (Interval::Min5, "5minute"),
        (Interval::Min10, "10minute"),
        (Interval::Min15, "15minute"),
        (Interval::Min30, "30minute"),
        (Interval::Min60, "60minute"),
        (Interval::Day, "day"),
    ];
    for (interval, name) in names {
        assert_eq!(wire_name(interval), name);
    }
}

#[test]
fn candle_adjusted_key_is_unverified_and_has_no_default() {
    const LINE: &str = "\nhistorical_adjusted = true";
    let shipped = parse_str::<DataConfig>(DATA).unwrap();
    let key = "kite.historical_adjusted";
    assert!(shipped.unverified.iter().any(|k| k == key), "until O13");
    assert!(shipped.kite.unwrap().historical_adjusted);
    assert!(DATA.contains(LINE));

    let off = DATA.replacen(LINE, "\nhistorical_adjusted = false", 1);
    let off = parse_str::<DataConfig>(&off).unwrap().kite.unwrap();
    assert!(!off.historical_adjusted);

    let missing = parse_str::<DataConfig>(&DATA.replacen(LINE, "", 1))
        .expect_err("refused")
        .to_string();
    assert!(missing.contains("historical_adjusted"), "{missing}");
}
