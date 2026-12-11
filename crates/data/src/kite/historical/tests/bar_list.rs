//! LIVE slice 10a2 acceptance tests (AC-121): which bars the calendar says should exist, and what
//! Kite's candle reply must look like. Written before the code. Pure functions over the synthetic
//! fixture calendars: no network, no store.
//!
//! Kite stamps a bar with its START time (a daily bar 00:00); the list maps that start to the
//! CLOSE time the bar is kept under.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use bazaar_core::calendar::{CalendarError, MarketCalendar};
use bazaar_core::candle::{Candle, Interval};
use bazaar_core::config::{CalendarConfig, parse_str};
use bazaar_core::segment::{InstrumentKind, Segment};
use chrono::DateTime;
use chrono_tz::Asia::Kolkata;
use chrono_tz::Tz;
use rust_decimal::Decimal;

use super::{CandleRequest, ChunkCause, Reply, Slots, parse, slots, wire_name};

/// Fictional 10:00-14:00 session; 12 March 2026 is a holiday.
const SHORT: &str = include_str!("../../../../../../fixtures/config/calendar.toml");
/// Fictional 09:15-15:30 session, so the last 30 and 60 minute bars are cut.
const REAL_HOURS: &str = include_str!("../../../../../../fixtures/config_real_hours/calendar.toml");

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
        instrument_token: 408_065,
        symbol: "TESTSYM".to_owned(),
        interval,
        segment: Segment::Equity,
        kind: InstrumentKind::CashNonFno,
        from: from.parse().unwrap(),
        to: to.parse().unwrap(),
    }
}

fn expected(text: &str, request: &CandleRequest) -> Result<Slots, CalendarError> {
    slots(&calendar(text), request, request.to)
}

fn daily_slots(days: &[&str]) -> Slots {
    days.iter()
        .map(|d| (ist(d, "00:00"), ist(d, "14:00")))
        .collect()
}

fn day_slots(date: &str, bars: &[(&str, &str)]) -> Slots {
    bars.iter()
        .map(|(start, close)| (ist(date, start), ist(date, close)))
        .collect()
}

// ---------------------------------------------------------------- expected bars

/// 12 March is a Thursday holiday, 14 and 15 March a weekend. Both ends are included.
#[test]
fn candle_expected_daily_bars_skip_holiday_and_weekend() {
    let got = expected(SHORT, &request(Interval::Day, "2026-03-11", "2026-03-16")).unwrap();
    assert_eq!(
        got,
        daily_slots(&["2026-03-11", "2026-03-13", "2026-03-16"])
    );

    // Nothing but a weekend: no bars, and that is not an error.
    let weekend = expected(SHORT, &request(Interval::Day, "2026-03-14", "2026-03-15")).unwrap();
    assert_eq!(weekend, Slots::new());

    // Intraday skips the same days.
    let got = expected(SHORT, &request(Interval::Min60, "2026-03-12", "2026-03-15")).unwrap();
    let dates: Vec<String> = got.keys().map(|t| t.date_naive().to_string()).collect();
    assert_eq!(dates, vec!["2026-03-13"; 4]);
}

/// Only a trading holiday of the asked segment (or a weekend) drops a day.
#[test]
fn candle_expected_bars_skip_only_trading_holidays_of_the_segment_ac121() {
    // 2 April is a clearing holiday: trading is open.
    let got = expected(SHORT, &request(Interval::Day, "2026-04-02", "2026-04-02")).unwrap();
    assert_eq!(got, daily_slots(&["2026-04-02"]));

    // 15 June is a holiday for equity only.
    let mut ask = request(Interval::Day, "2026-06-15", "2026-06-15");
    assert_eq!(expected(SHORT, &ask).unwrap(), Slots::new());
    ask.segment = Segment::Currency;
    assert_eq!(
        expected(SHORT, &ask).unwrap(),
        Slots::from([(ist("2026-06-15", "00:00"), ist("2026-06-15", "16:00"))])
    );

    // 2 May is a Saturday mock session: it is not a trading day.
    let mock = expected(SHORT, &request(Interval::Day, "2026-05-02", "2026-05-02")).unwrap();
    assert_eq!(mock, Slots::new());
}

#[test]
fn candle_expected_last_intraday_bar_is_cut_at_session_close() {
    let hour = [
        ("09:15", "10:15"),
        ("10:15", "11:15"),
        ("11:15", "12:15"),
        ("12:15", "13:15"),
        ("13:15", "14:15"),
        ("14:15", "15:15"),
        ("15:15", "15:30"),
    ];
    // Two days: each is cut at its own close and no bar runs overnight.
    let mut want = day_slots("2026-08-03", &hour);
    want.extend(day_slots("2026-08-04", &hour));
    let ask = request(Interval::Min60, "2026-08-03", "2026-08-04");
    assert_eq!(expected(REAL_HOURS, &ask).unwrap(), want);

    // A session that divides evenly gets no empty extra bar, and none from the 09:40 pre-open.
    let ask = request(Interval::Min60, "2026-08-03", "2026-08-03");
    let even = [
        ("10:00", "11:00"),
        ("11:00", "12:00"),
        ("12:00", "13:00"),
        ("13:00", "14:00"),
    ];
    assert_eq!(
        expected(SHORT, &ask).unwrap(),
        day_slots("2026-08-03", &even)
    );

    // An end of 13:45 cuts the fourth bar.
    let early = SHORT.replace(r#"end = "14:00""#, r#"end = "13:45""#);
    let cut = [
        ("10:00", "11:00"),
        ("11:00", "12:00"),
        ("12:00", "13:00"),
        ("13:00", "13:45"),
    ];
    assert_eq!(
        expected(&early, &ask).unwrap(),
        day_slots("2026-08-03", &cut)
    );

    // The daily bar is stamped 00:00 and closes at the session end.
    let ask = request(Interval::Day, "2026-08-03", "2026-08-03");
    assert_eq!(
        expected(REAL_HOURS, &ask).unwrap(),
        day_slots("2026-08-03", &[("00:00", "15:30")])
    );
}

/// Every intraday interval steps by its own length over the 375 minute session.
#[test]
fn candle_expected_intraday_bar_count_follows_the_interval_ac121() {
    for (interval, count, last_start) in [
        (Interval::Min1, 375, "15:29"),
        (Interval::Min3, 125, "15:27"),
        (Interval::Min5, 75, "15:25"),
        (Interval::Min10, 38, "15:25"),
        (Interval::Min15, 25, "15:15"),
        (Interval::Min30, 13, "15:15"),
        (Interval::Min60, 7, "15:15"),
    ] {
        let ask = request(interval, "2026-08-03", "2026-08-03");
        let got = expected(REAL_HOURS, &ask).unwrap();
        assert_eq!(got.len(), count, "{interval:?}");
        assert_eq!(
            got.last_key_value(),
            Some((&ist("2026-08-03", last_start), &ist("2026-08-03", "15:30"))),
            "{interval:?}"
        );
    }
}

/// An F&O share has a closing auction after 14:00: no intraday bar is expected for it, but the
/// daily bar is not closed until the auction has set the closing price. The auction ends 14:20 up
/// to 30 June and 14:30 from 1 July.
#[test]
fn candle_expected_bars_end_with_the_normal_session_not_the_auction_ac121() {
    for (date, auction_end) in [("2026-06-30", "14:20"), ("2026-08-03", "14:30")] {
        let mut ask = request(Interval::Day, date, date);
        ask.kind = InstrumentKind::CashFno;
        assert_eq!(
            expected(SHORT, &ask).unwrap(),
            day_slots(date, &[("00:00", auction_end)])
        );
        ask.interval = Interval::Min60;
        let got = expected(SHORT, &ask).unwrap();
        assert_eq!(got.len(), 4, "{date}");
        assert_eq!(got.values().last(), Some(&ist(date, "14:00")));
    }
}

/// A daily bar must not look closed before its closing price exists (QUAN-322-1).
#[test]
fn candle_daily_bar_closes_at_calendar_close_time_incl_auction() {
    // One request across the change of auction hours: each day takes its own end.
    let mut ask = request(Interval::Day, "2026-06-30", "2026-07-01");
    ask.kind = InstrumentKind::CashFno;
    let mut want = day_slots("2026-06-30", &[("00:00", "14:20")]);
    want.extend(day_slots("2026-07-01", &[("00:00", "14:30")]));
    assert_eq!(expected(SHORT, &ask).unwrap(), want);

    // Every trading day of the fixture year, for every kind that has hours: the daily bar closes
    // when the calendar says the day closes. 7 November (muhurat) is refused, see below.
    let calendar = calendar(SHORT);
    for (segment, kind) in [
        (Segment::Equity, InstrumentKind::CashNonFno),
        (Segment::Equity, InstrumentKind::CashFno),
        (Segment::EquityDerivatives, InstrumentKind::Derivative),
        (
            Segment::EquityDerivatives,
            InstrumentKind::DerivativeExpiringIndex,
        ),
        (Segment::Currency, InstrumentKind::Derivative),
    ] {
        let mut days = 0;
        for (from, to) in [("2026-01-01", "2026-11-06"), ("2026-11-08", "2026-12-31")] {
            let mut ask = request(Interval::Day, from, to);
            (ask.segment, ask.kind) = (segment, kind);
            let want: Slots = ask
                .from
                .iter_days()
                .take_while(|d| *d <= ask.to)
                .filter(|d| calendar.is_trading_day(*d, segment).unwrap())
                .map(|d| {
                    let close = calendar.close_time(d, segment, kind).unwrap();
                    (ist(&d.to_string(), "00:00"), close.with_timezone(&Kolkata))
                })
                .collect();
            days += want.len();
            assert_eq!(
                slots(&calendar, &ask, ask.to).unwrap(),
                want,
                "{segment:?} {kind:?} {from}..{to}"
            );
        }
        assert!(days > 200, "{segment:?} {kind:?}: only {days} days checked");
    }
}

/// The fixture covers 2026 only. A range that leaves it at either end is refused, never shortened.
#[test]
fn candle_year_outside_the_calendar_is_an_error() {
    for (from, to, first_unknown) in [
        ("2025-12-31", "2026-01-02", "2025-12-31"),
        ("2026-12-31", "2027-01-04", "2027-01-01"),
        ("2027-03-01", "2027-03-02", "2027-03-01"),
    ] {
        let result = expected(SHORT, &request(Interval::Day, from, to));
        assert_eq!(
            result,
            Err(CalendarError::OutOfRange(first_unknown.parse().unwrap())),
            "{from}..{to}"
        );
    }
}

#[test]
fn candle_trading_day_without_session_hours_is_an_error() {
    let no_session = |date: &str, kind| {
        Err(CalendarError::NoSession {
            date: date.parse().unwrap(),
            segment: Segment::Equity,
            kind,
        })
    };

    // The fixture has no derivative hours in the equity segment.
    let mut ask = request(Interval::Day, "2026-08-03", "2026-08-03");
    ask.kind = InstrumentKind::Derivative;
    assert_eq!(
        expected(SHORT, &ask),
        no_session("2026-08-03", InstrumentKind::Derivative)
    );

    // Hours that stop after 3 August: the good first day does not hide the second.
    let row =
        "phase = \"normal\"\nstart = \"10:00\"\nend = \"14:00\"\neffective_from = \"2020-01-01\"";
    let ends = SHORT.replacen(row, &format!("{row}\neffective_to = \"2026-08-03\""), 1);
    assert_ne!(ends, SHORT, "the fixture row was found");
    for interval in [Interval::Day, Interval::Min60] {
        assert_eq!(
            expected(&ends, &request(interval, "2026-08-03", "2026-08-04")),
            no_session("2026-08-04", InstrumentKind::CashNonFno),
            "{interval:?}"
        );
    }
}

/// 7 November is a Saturday whose only session is the listed 18:00-19:00 muhurat. Until special
/// sessions are supported (slice 10b) it is an error: never a 10:00-14:00 bar that "closes" before
/// the session has begun, and never skipped.
#[test]
fn candle_listed_special_session_day_fails_closed_ac121() {
    for interval in [Interval::Day, Interval::Min60] {
        assert_eq!(
            expected(SHORT, &request(interval, "2026-11-06", "2026-11-09")),
            Err(CalendarError::NoSession {
                date: "2026-11-07".parse().unwrap(),
                segment: Segment::Equity,
                kind: InstrumentKind::CashNonFno,
            }),
            "{interval:?}"
        );
    }
    // A mock session is not a special trading day: its weekend stays empty, with no error.
    let mock = expected(SHORT, &request(Interval::Day, "2026-05-02", "2026-05-03")).unwrap();
    assert_eq!(mock, Slots::new());
}

// ---------------------------------------------------------------- Kite's reply

const FIRST: &str = "2026-08-03T00:00:00+0530";
const SECOND: &str = "2026-08-04T00:00:00+0530";

fn reply(rows: &[String]) -> Result<Reply, serde_json::Error> {
    serde_json::from_str(&format!(r#"{{"candles":[{}]}}"#, rows.join(",")))
}

/// Parse `rows` when the daily bars of 3 and 4 August are asked for.
fn parsed(rows: &[String]) -> Result<Vec<Candle>, ChunkCause> {
    let asked = daily_slots(&["2026-08-03", "2026-08-04"]);
    parse(reply(rows).unwrap(), asked, Interval::Day, true)
}

/// `values` is everything after the time: open, high, low, close, volume.
fn row(time: &str, values: &str) -> String {
    format!(r#"["{time}",{values}]"#)
}

fn good(time: &str) -> String {
    row(time, "100,102,99,101,10")
}

fn refusal(rows: &[String]) -> String {
    let cause = parsed(rows).expect_err(&rows.join(","));
    assert!(matches!(cause, ChunkCause::BadResponse { .. }), "{cause:?}");
    cause.to_string()
}

fn dec(text: &str) -> Decimal {
    Decimal::from_str_exact(text).unwrap()
}

/// Three prices have more digits than an `f64` holds; the volume does not fit a `u32`.
#[test]
fn candle_row_keeps_exact_prices_close_time_and_adjusted_flag() {
    const FIRST_OHLC: [&str; 4] = [
        "1234.0500000000000001",
        "123456789.123456789",
        "0.05",
        "1234.9500000000000001",
    ];
    const SECOND_OHLC: [&str; 4] = ["100.10", "102.20", "99.95", "101.05"];
    let rows = [
        row(FIRST, &format!("{},4294967306", FIRST_OHLC.join(","))),
        row(SECOND, &format!("{},0", SECOND_OHLC.join(","))),
    ];
    for adjusted in [true, false] {
        let asked = daily_slots(&["2026-08-03", "2026-08-04"]);
        let got = parse(reply(&rows).unwrap(), asked, Interval::Day, adjusted).unwrap();
        let candle = |date, ohlc: [&str; 4], volume| {
            let close = ist(date, "14:00");
            Candle::new(close, Interval::Day, ohlc.map(dec), volume, adjusted).unwrap()
        };
        assert_eq!(
            got,
            [
                candle("2026-08-03", FIRST_OHLC, 4_294_967_306),
                candle("2026-08-04", SECOND_OHLC, 0),
            ]
        );
        assert_eq!(got[0].close().to_string(), "1234.9500000000000001");
    }
}

/// From the calendar through to the candle: a row stamped 15:15 closes at 15:30, not 16:15.
#[test]
fn candle_short_last_bar_takes_its_close_time_from_the_expected_list_ac121() {
    let ask = request(Interval::Min60, "2026-08-03", "2026-08-03");
    let asked = expected(REAL_HOURS, &ask).unwrap();
    let rows = [good("2026-08-03T15:15:00+0530")];
    let got = parse(reply(&rows).unwrap(), asked, Interval::Min60, true).unwrap();
    // One row in, one candle out: the six bars not sent are not made up.
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].close_time(), ist("2026-08-03", "15:30"));
    assert_eq!(got[0].interval(), Interval::Min60);
}

#[test]
fn candle_empty_reply_makes_no_candles_ac121() {
    assert_eq!(parsed(&[]).unwrap(), []);
}

#[test]
fn candle_one_bad_row_refuses_the_whole_reply() {
    const PRICE: &str = "a price is not a positive number";
    const SHAPE: &str = "prices contradict each other";
    const TIME: &str = "unreadable bar time";
    let mut cases = Vec::new();
    // Each of the four price columns is checked.
    for column in 0..4 {
        for bad in [
            "0",
            "-99",
            "null",
            r#""101""#,
            "true",
            "1e300",
            // 30 decimal places and 30 digits: refused, never rounded.
            "100.000000000000000000000000000001",
            "100000000000000000000000000000",
        ] {
            let mut values = ["100", "102", "99", "101", "10"];
            values[column] = bad;
            cases.push((row(SECOND, &values.join(",")), PRICE));
        }
    }
    for contradiction in [
        "100,99,102,101,10",   // high below low
        "103,102,99,101,10",   // open above high
        "98,102,99,101,10",    // open below low
        "100,102,99,103,10",   // close above high
        "100,102,99,98.95,10", // close below low
    ] {
        cases.push((row(SECOND, contradiction), SHAPE));
    }
    for time in [
        "yesterday",
        "",
        "2026-08-04",
        "2026-08-04T00:00:00", // no offset: not known to be IST
    ] {
        cases.push((good(time), TIME));
    }

    assert_eq!(parsed(&[good(FIRST), good(SECOND)]).unwrap().len(), 2);
    for (bad, rule) in cases {
        let want = format!("bad response: {rule}");
        // After a good row and before one: neither order lets any of the reply through.
        assert_eq!(refusal(&[good(FIRST), bad.clone()]), want, "{bad}");
        assert_eq!(refusal(&[bad.clone(), good(FIRST)]), want, "{bad}");
    }
}

/// Each bad shape is refused for its own reason, not only refused.
#[test]
fn candle_row_with_missing_column_or_negative_volume_is_not_a_reply() {
    assert!(reply(&[good(FIRST), good(SECOND)]).is_ok());
    for (values, reason) in [
        ("100,102,99,101", "invalid length 5"), // no volume
        ("100,102,99", "invalid length 4"),     // no close either
        ("100,102,99,101,-1", "expected u64"),  // negative volume
        ("100,102,99,101,1.5", "expected u64"), // part of a share
        ("100,102,99,101,null", "expected u64"),
        (r#"100,102,99,101,"10""#, "expected u64"),
        ("100,102,99,101,1e30", "expected u64"),
        ("100,102,99,101,10,7", "trailing characters"), // a column not asked for
    ] {
        let rows = [good(FIRST), row(SECOND, values)];
        let error = reply(&rows).err().expect(values).to_string();
        assert!(error.contains(reason), "{values}: {error}");
    }
    // The list itself is missing: not an empty reply.
    for (body, reason) in [
        ("{}", "missing field `candles`"),
        (r#"{"candles":null}"#, "invalid type: null"),
    ] {
        let error = serde_json::from_str::<Reply>(body).err().expect(body);
        assert!(error.to_string().contains(reason), "{body}: {error}");
    }
}

#[test]
fn candle_unexpected_or_repeated_bar_is_refused_naming_date_and_calendar() {
    let cases = [
        // A Sunday special session the calendar does not list.
        (vec![good("2026-11-08T00:00:00+0530")], "2026-11-08"),
        // A real trading day that was not asked for, after a good row.
        (
            vec![good(FIRST), good("2026-08-05T00:00:00+0530")],
            "2026-08-05",
        ),
        // The right day, but a daily bar must be stamped 00:00.
        (vec![good("2026-08-03T14:00:00+0530")], "2026-08-03"),
        // An asked day, off the grid, after a good row.
        (
            vec![good(SECOND), good("2026-08-03T10:00:00+0530")],
            "2026-08-03",
        ),
        // Midnight in another zone is not midnight IST.
        (vec![good("2026-08-03T00:00:00+0000")], "2026-08-03"),
        // The same bar twice, side by side and apart.
        (vec![good(FIRST), good(FIRST)], "2026-08-03"),
        (vec![good(FIRST), good(SECOND), good(FIRST)], "2026-08-03"),
        // The same instant written with another offset is still the same bar.
        (
            vec![good(FIRST), good("2026-08-02T18:30:00+0000")],
            "2026-08-03",
        ),
        // The same bar with other prices: neither version is picked.
        (
            vec![good(FIRST), row(FIRST, "100,105,99,104,11")],
            "2026-08-03",
        ),
    ];
    for (rows, date) in cases {
        let message = refusal(&rows);
        assert!(
            message.contains("the calendar expects no bar at") && message.contains(date),
            "{rows:?}: {message}"
        );
    }
}

/// An intraday bar off the session's grid, or at the close itself, is not one of the asked bars.
#[test]
fn candle_off_grid_intraday_bar_is_refused_ac121() {
    let ask = request(Interval::Min60, "2026-08-03", "2026-08-03");
    // Before the open, in the pre-open, between two starts, and at the close.
    for time in ["09:00", "09:40", "10:30", "14:00"] {
        let asked = expected(SHORT, &ask).unwrap();
        let rows = [good(&format!("2026-08-03T{time}:00+0530"))];
        let cause = parse(reply(&rows).unwrap(), asked, Interval::Min60, true)
            .expect_err(time)
            .to_string();
        assert!(
            cause.contains("the calendar expects no bar at") && cause.contains(time),
            "{cause}"
        );
    }
}

/// A bar on a holiday inside the asked range is refused.
#[test]
fn candle_holiday_bar_inside_the_range_is_refused_ac121() {
    let ask = request(Interval::Day, "2026-03-11", "2026-03-13");
    let asked = expected(SHORT, &ask).unwrap();
    let rows = [
        good("2026-03-11T00:00:00+0530"),
        good("2026-03-12T00:00:00+0530"),
    ];
    let message = parse(reply(&rows).unwrap(), asked, Interval::Day, true)
        .expect_err("holiday")
        .to_string();
    assert!(
        message.contains("the calendar expects no bar at") && message.contains("2026-03-12"),
        "{message}"
    );
}

#[test]
fn candle_interval_names_match_kite() {
    for (interval, name) in [
        (Interval::Min1, "minute"),
        (Interval::Min3, "3minute"),
        (Interval::Min5, "5minute"),
        (Interval::Min10, "10minute"),
        (Interval::Min15, "15minute"),
        (Interval::Min30, "30minute"),
        (Interval::Min60, "60minute"),
        (Interval::Day, "day"),
    ] {
        assert_eq!(wire_name(interval), name, "{interval:?}");
    }
}
