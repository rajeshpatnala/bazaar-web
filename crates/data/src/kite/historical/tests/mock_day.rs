//! A mock session on an ordinary trading day does not make the day a special one.

use bazaar_core::calendar::MarketCalendar;
use bazaar_core::candle::Interval;
use bazaar_core::config::{CalendarConfig, parse_str};
use bazaar_core::segment::{InstrumentKind, Segment};

use super::{CandleRequest, slots};

const CALENDAR: &str = include_str!("../../../../../../fixtures/config/calendar.toml");

#[test]
fn candle_mock_session_on_a_trading_day_keeps_its_normal_bar() {
    // 3 August 2026 is an ordinary Monday.
    let text = format!(
        "{CALENDAR}\n[[special_session]]\ndate = \"2026-08-03\"\nsegments = [\"equity\"]\n\
         kind = \"mock\"\nstart = \"18:00\"\nend = \"19:00\"\nlive_data = false\n\
         source = \"synthetic\"\nverified_on = \"2026-01-01\"\n"
    );
    let calendar = MarketCalendar::from_config(&parse_str::<CalendarConfig>(&text).unwrap());
    let date = "2026-08-03".parse().unwrap();
    let request = CandleRequest {
        instrument_token: 1,
        symbol: "TESTSYM".to_owned(),
        interval: Interval::Day,
        segment: Segment::Equity,
        kind: InstrumentKind::CashNonFno,
        from: date,
        to: date,
    };
    let bars = slots(&calendar, &request, date).unwrap();
    let closes: Vec<String> = bars.values().map(ToString::to_string).collect();
    assert_eq!(closes, ["2026-08-03 14:00:00 IST"]);
}
